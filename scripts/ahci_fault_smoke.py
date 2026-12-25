#!/usr/bin/env python3
"""Drive WolfOS's AHCI driver through injected disk faults (ADR-0397).

The validator attaches the AHCI driver proof's patterned 1 MiB SATA image
through QEMU's blkdebug layer, whose rule fails every read of sector 1024
with an I/O error, and boots the ahci-fault-smoke kernel. The kernel must:

- see the read of sector 1024 refused by the device with an error status
  and no data moved, recover the port, and read the first sector again;
- when it says so, issue a read the validator holds back in blkdebug,
  give up on it without an error, stop the command engine and wait; the
  validator then lets the read go (blkdebug must still hold it, which
  proves the driver timed out on a live command);
- reset the HBA, bring the port up, identify the disk and read it again.

The image must be unchanged afterwards: nothing here writes.
"""
from pathlib import Path
import json
import re
import select
import socket
import subprocess
import sys
import tempfile
import time

from ahci_driver_smoke import SERIAL, STS_ERR, make_image

MEDIA_LBA = 1024
# identify, the refused read, the read after it, the held read, identify
# again after the reset, then four reads.
COMMANDS = 1 + 1 + 1 + 1 + 1 + 4
HOLD = "WOLFOS_AHCI_FAULT stage=hold"
TIMED_OUT = "WOLFOS_AHCI_FAULT stage=timed_out"
FORBIDDEN = (
    "WOLFOS_AHCI_ERROR",
    "WOLFOS_AHCI_FAULT_TEST_FAILED",
    "WOLFOS_AHCI_COMMAND_REFUSED",
    "WOLFOS_SMP_TEST_FAILED",
    "WOLFOS_EXCEPTION_DE",
    "WOLFOS_EXCEPTION_UD",
    "WOLFOS_EXCEPTION_DF",
    "WOLFOS_EXCEPTION_GP",
    "WOLFOS_EXCEPTION_PF",
    "WOLFOS_PANIC",
)
OK = re.compile(
    r"(?m)^WOLFOS_AHCI_FAULT_OK media_lba=([0-9]+) media_status=(0x[0-9a-f]{2}) "
    r"media_error=(0x[0-9a-f]{2}) media_moved=0 recovered=1 timeout_is=(0x[0-9a-f]{8}) "
    r"timeout_tfd=(0x[0-9a-f]{4}) engine_stopped=([01]) late_dma=([01]) reset=1 identify_again=1 "
    r"reads_after=4 commands=([0-9]+) bus_master_left=0 frames_returned=1 unmapped=1\r?$"
)
IDENTIFY = re.compile(r'(?m)^WOLFOS_AHCI_IDENTIFY serial="([^"]*)" model="QEMU HARDDISK"')
BLKDEBUG = """[inject-error]
event = "read_aio"
errno = "5"
sector = "{sector}"
"""


def check_output(output: str, held: bool) -> str | None:
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    lines = output.splitlines()
    stages = [line.rstrip("\r") for line in lines if line.startswith("WOLFOS_AHCI_FAULT stage=")]
    if stages != [HOLD, TIMED_OUT]:
        return f"the driver stopped for {stages}, want the hold and the time-out"
    if not held:
        return "blkdebug held no read when the driver gave up, so it did not time out on a live command"
    found = list(OK.finditer(output))
    if len(found) != 1:
        return f"want exactly one WOLFOS_AHCI_FAULT_OK line, found {len(found)}"
    ok = found[0]
    identify = IDENTIFY.search(output)
    if identify is None or identify.group(1) != SERIAL:
        return "the disk was not identified as the image the host attached"
    if int(ok.group(1)) != MEDIA_LBA:
        return f"the failed read was at {ok.group(1)}, want {MEDIA_LBA}"
    if not int(ok.group(2), 16) & STS_ERR or int(ok.group(3), 16) == 0:
        return "the media error did not come back as a device error"
    if int(ok.group(4), 16) & ((1 << 30) | (1 << 29) | (1 << 28) | (1 << 27) | (1 << 26) | (1 << 24) | (1 << 23)):
        return f"the held read reported an error ({ok.group(4)}), not a time-out"
    if ok.group(6) != "1":
        return "the command engine did not stop when the driver gave up"
    if int(ok.group(8)) != COMMANDS:
        return f"{ok.group(8)} commands, want {COMMANDS}"
    order = [output.find(HOLD), output.find(TIMED_OUT), ok.start(), output.find("WOLFOS_BOOT_OK")]
    if -1 in order or order != sorted(order):
        return "lines out of order or WOLFOS_BOOT_OK missing after the proof"
    return None


class Qmp:
    def __init__(self, path: Path):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(30)
        self.sock.connect(str(path))
        self.reader = self.sock.makefile("rb")
        self.reader.readline()
        self.run("qmp_capabilities")

    def run(self, command: str, **arguments):
        message = {"execute": command, "arguments": arguments} if arguments else {"execute": command}
        self.sock.sendall((json.dumps(message) + "\n").encode())
        while True:
            reply = json.loads(self.reader.readline())
            if "error" in reply:
                raise ConnectionError(f"QMP {command}: {reply['error']}")
            if "return" in reply:
                return reply["return"]

    def io(self, command: str) -> str:
        return self.run("human-monitor-command", **{"command-line": f'qemu-io -d sata "{command}"'})


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: ahci_fault_smoke.py ISO")
        return 2
    with tempfile.TemporaryDirectory(prefix="wolfos-ahci-fault-") as tmp:
        control = Path(tmp) / "qmp.sock"
        disk = Path(tmp) / "sata.img"
        rules = Path(tmp) / "blkdebug.conf"
        before = make_image()
        disk.write_bytes(before)
        rules.write_text(BLKDEBUG.format(sector=MEDIA_LBA))
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2",
            "-vga", "std", "-cdrom", str(Path(sys.argv[1]).resolve()), "-boot", "d",
            "-serial", "stdio", "-monitor", "none", "-display", "none", "-no-reboot",
            "-qmp", f"unix:{control},server=on,wait=off",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "-blockdev", f"driver=file,filename={disk},node-name=sata-file",
            "-blockdev", f"driver=blkdebug,image=sata-file,config={rules},node-name=sata-debug",
            "-blockdev", "driver=raw,file=sata-debug,node-name=sata-disk",
            "-device", f"ide-hd,drive=sata-disk,bus=ide.0,serial={SERIAL},id=sata",
        ]
        output = bytearray()
        held = False
        qemu = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=0)
        try:
            for _ in range(100):
                if control.exists():
                    break
                time.sleep(0.1)
            qmp = Qmp(control)
            deadline = time.monotonic() + 180
            line = bytearray()
            while True:
                if not select.select([qemu.stdout], [], [], max(0.0, deadline - time.monotonic()))[0]:
                    raise TimeoutError("no exit within 180 s")
                byte = qemu.stdout.read(1)
                if not byte:
                    break
                output += byte
                if byte != b"\n":
                    line += byte
                    continue
                text = line.decode(errors="replace").rstrip("\r")
                line.clear()
                if text == HOLD:
                    if qmp.io("break read_aio held"):
                        raise ConnectionError("blkdebug refused the breakpoint")
                    qemu.stdin.write(b"H")
                elif text == TIMED_OUT:
                    # An empty answer means blkdebug had the read and let it go.
                    held = qmp.io("resume held") == ""
                    qmp.io("remove_break held")
                    qemu.stdin.write(b"L")
            code = qemu.wait(timeout=30)
        except (OSError, ValueError, TimeoutError, ConnectionError, subprocess.TimeoutExpired) as error:
            print(output.decode(errors="replace"))
            print(f"FAIL: AHCI fault run: {error}")
            return 1
        finally:
            if qemu.poll() is None:
                qemu.kill()
                qemu.wait()
        text = output.decode(errors="replace")
        print(text)
        problem = None if code == 33 else f"QEMU exit {code}, expected 33"
        problem = problem or check_output(text, held)
        if problem is None and disk.read_bytes() != before:
            problem = "the image changed, but nothing here writes"
        if problem:
            print(f"FAIL: {problem}")
            print(qemu.stderr.read().decode(errors="replace") if qemu.stderr else "")
            return 1
        print("PASS: the AHCI driver saw a media error refused with no data moved and recovered the port; "
              "it gave up on a read blkdebug held back, stopped the command engine, reset the HBA after "
              "the read was let go, identified the disk and read it again")
        return 0


if __name__ == "__main__":
    sys.exit(main())
