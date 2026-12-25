#!/usr/bin/env python3
"""The xHCI proof with its USB stick unplugged and plugged in again
(ADR-0393).

The kernel runs the USB storage proof, then says it is ready for the stick
to go. This script unplugs it through QMP (`device_del`) and, once QEMU
confirms the device is gone and the kernel says it saw the port
disconnect, plugs the same disk back in (`device_add`). The kernel must
see the port connect again, address and configure the stick again,
and read and write it again. The host then checks the disk image
as the storage proof does.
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

from xhci_storage_smoke import BLOCK, BLOCKS, LATER_COMMANDS, ROOT_PORT, STORAGE, USB_PORT, check_evidence, check_image, make_image

DETACH = f"WOLFOS_XHCI_HOTPLUG stage=detach port={ROOT_PORT}"
ATTACH = f"WOLFOS_XHCI_HOTPLUG stage=attach port={ROOT_PORT}"
HOTPLUG_OK = re.compile(
    rf"WOLFOS_XHCI_HOTPLUG_OK port={ROOT_PORT} detached=1 attached=1 speed=super first_slot=([0-9]+) "
    r"slot=([0-9]+) reenumerated=1 storage=1"
)


def check_hotplug(output: str) -> str | None:
    """None when the stick was seen to go, come back and work again."""
    rows = [row.rstrip("\r") for row in output.splitlines()]
    if rows.count(DETACH) != 1 or rows.count(ATTACH) != 1:
        return "the kernel did not wait once for the unplug and once for the plug"
    attach = rows.index(ATTACH)
    if not rows.index(DETACH) < attach:
        return "the plug came before the unplug"
    oks = [(i, HOTPLUG_OK.fullmatch(row)) for i, row in enumerate(rows) if row.startswith("WOLFOS_XHCI_HOTPLUG_OK ")]
    if len(oks) != 1 or oks[0][1] is None:
        return "the hotplug summary is missing or wrong"
    at, ok = oks[0]
    # The stick plugged in again is reported just before the summary; the
    # boot proof's own lines follow, as the storage proof prints them.
    again = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_XHCI_STORAGE ") and attach < i < at]
    if len(again) != 1:
        return "the stick was not configured again once after the plug"
    rest = [row for i, row in enumerate(rows) if i != again[0] and not row.startswith("WOLFOS_XHCI_HOTPLUG")]
    problem = check_evidence("\n".join(rest) + "\n")
    if problem:
        return f"the boot proof: {problem}"
    disk = STORAGE.search(rows[again[0]])
    if disk is None:
        return "the second storage line is malformed"
    if int(disk.group(1)) != ROOT_PORT or int(disk.group(2)) != int(ok.group(2)):
        return "the second storage line names another port or slot"
    if int(ok.group(1)) == 0 or int(ok.group(2)) == 0:
        return "a slot of 0"
    if (disk.group(7), disk.group(8), int(disk.group(11)), int(disk.group(12))) != ("QEMU", "QEMU HARDDISK", BLOCKS, BLOCK):
        return "the stick plugged in again is not the same disk"
    tries = int(disk.group(13))
    if not 1 <= tries <= 3 or int(disk.group(17)) != tries + (tries - 1) + LATER_COMMANDS:
        return f"{disk.group(17)} commands for {tries} TEST UNIT READY tries after the plug"
    end = next((i for i, row in enumerate(rows) if row == "WOLFOS_BOOT_OK"), -1)
    if end < at:
        return "WOLFOS_BOOT_OK missing after the hotplug proof"
    return None


class Qmp:
    def __init__(self, path: Path):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(30)
        self.sock.connect(str(path))
        self.reader = self.sock.makefile("rb")
        self.reader.readline()
        self.events = []
        self.run("qmp_capabilities")

    def run(self, command: str, **arguments) -> None:
        message = {"execute": command, "arguments": arguments} if arguments else {"execute": command}
        self.sock.sendall((json.dumps(message) + "\n").encode())
        while True:
            reply = self.read()
            if "error" in reply:
                raise ConnectionError(f"QMP {command}: {reply['error']}")
            if "return" in reply:
                return

    def read(self) -> dict:
        line = self.reader.readline()
        if not line:
            raise ConnectionError("QMP closed")
        reply = json.loads(line)
        if "event" in reply:
            self.events.append(reply)
        return reply

    def await_event(self, name: str) -> None:
        while not any(event["event"] == name for event in self.events):
            self.read()


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: xhci_hotplug_smoke.py ISO")
        return 2
    with tempfile.TemporaryDirectory(prefix="wolfos-usb-hotplug-") as tmp:
        control = Path(tmp) / "qmp.sock"
        disk = Path(tmp) / "stick.img"
        before = make_image()
        disk.write_bytes(before)
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2",
            "-vga", "std", "-cdrom", str(Path(sys.argv[1]).resolve()), "-boot", "d",
            "-serial", "stdio", "-monitor", "none", "-display", "none", "-no-reboot",
            "-qmp", f"unix:{control},server=on,wait=off",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "-device", "qemu-xhci,id=xhci",
            # A blockdev outlives the device that uses it, so the same disk
            # can be plugged in again.
            "-blockdev", f"driver=file,filename={disk},node-name=stick-file",
            "-blockdev", "driver=raw,file=stick-file,node-name=stick",
            "-device", f"usb-storage,bus=xhci.0,port={USB_PORT},drive=stick,id=stick",
        ]
        output = bytearray()
        qemu = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=0)
        try:
            for _ in range(100):
                if control.exists():
                    break
                time.sleep(0.1)
            qmp = Qmp(control)
            deadline = time.monotonic() + 120
            line = bytearray()
            while True:
                # A kernel that stops must not hold the script: wait with a
                # timeout for each byte.
                if not select.select([qemu.stdout], [], [], max(0.0, deadline - time.monotonic()))[0]:
                    raise TimeoutError("no exit within 120 s")
                byte = qemu.stdout.read(1)
                if not byte:
                    break
                output += byte
                if byte != b"\n":
                    line += byte
                    continue
                text = line.decode(errors="replace").rstrip("\r")
                line.clear()
                if text == DETACH:
                    qmp.run("device_del", id="stick")
                    qmp.await_event("DEVICE_DELETED")
                elif text == ATTACH:
                    qmp.run("device_add", driver="usb-storage", bus="xhci.0", port=str(USB_PORT), drive="stick", id="stick")
            code = qemu.wait(timeout=30)
        except (OSError, TimeoutError, subprocess.TimeoutExpired) as error:
            print(output.decode(errors="replace"))
            print(f"FAIL: USB hotplug run: {error}")
            return 1
        finally:
            if qemu.poll() is None:
                qemu.kill()
                qemu.wait()
        text = output.decode(errors="replace")
        print(text)
        problem = None if code == 33 else f"QEMU exit {code}, expected 33"
        problem = problem or check_hotplug(text) or check_image(before, disk.read_bytes())
        if problem:
            print(f"FAIL: {problem}")
            return 1
        print("PASS: the xHCI driver saw QEMU's USB stick unplugged and plugged in again, addressed and configured "
              "it again and read and wrote it again; the host found the write in the image")
        return 0


if __name__ == "__main__":
    sys.exit(main())
