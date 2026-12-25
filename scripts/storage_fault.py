#!/usr/bin/env python3
"""Boot a storage fault proof with a disk behind QEMU's blkdebug (ADR-0397).

Shared by ahci_fault_smoke.py and nvme_fault_smoke.py. The disk image sits
under a blkdebug node whose rule fails every read of one sector with EIO.
When the kernel prints `<prefix> stage=hold`, a breakpoint is set so the
next read is held back, and the kernel is told to go on; when it prints
`<prefix> stage=timed_out`, the held read is let go (blkdebug must still
have it) and the kernel is told to go on again.
"""
from pathlib import Path
import json
import select
import socket
import subprocess
import tempfile
import time

BLKDEBUG = """[inject-error]
event = "read_aio"
errno = "5"
sector = "{sector}"
"""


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

    def io(self, device: str, command: str) -> str:
        return self.run("human-monitor-command", **{"command-line": f'qemu-io -d {device} "{command}"'})


def run(iso: Path, image: bytes, sector: int, device: list[str], device_id: str, prefix: str):
    """(QEMU's exit code, the serial output, whether blkdebug held the read,
    the image afterwards). `device` attaches the disk node `disk`."""
    with tempfile.TemporaryDirectory(prefix="wolfos-storage-fault-") as tmp:
        control = Path(tmp) / "qmp.sock"
        disk = Path(tmp) / "disk.img"
        rules = Path(tmp) / "blkdebug.conf"
        disk.write_bytes(image)
        rules.write_text(BLKDEBUG.format(sector=sector))
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2",
            "-vga", "std", "-cdrom", str(iso.resolve()), "-boot", "d",
            "-serial", "stdio", "-monitor", "none", "-display", "none", "-no-reboot",
            "-qmp", f"unix:{control},server=on,wait=off",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "-blockdev", f"driver=file,filename={disk},node-name=disk-file",
            "-blockdev", f"driver=blkdebug,image=disk-file,config={rules},node-name=disk-debug",
            "-blockdev", "driver=raw,file=disk-debug,node-name=disk",
            *device,
        ]
        hold, timed_out = f"{prefix} stage=hold", f"{prefix} stage=timed_out"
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
                # A kernel that stops must not hold the script.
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
                if text == hold:
                    if qmp.io(device_id, "break read_aio held"):
                        raise ConnectionError("blkdebug refused the breakpoint")
                    qemu.stdin.write(b"H")
                elif text == timed_out:
                    # An empty answer means blkdebug had the read and let it go.
                    held = qmp.io(device_id, "resume held") == ""
                    qmp.io(device_id, "remove_break held")
                    qemu.stdin.write(b"L")
            code = qemu.wait(timeout=30)
        finally:
            if qemu.poll() is None:
                qemu.kill()
                qemu.wait()
        return code, output.decode(errors="replace"), held, disk.read_bytes()
