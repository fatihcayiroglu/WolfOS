#!/usr/bin/env python3
"""QEMU acceptance for a persistent WolfFS volume on ATA PIO (ADR-0342).

The normal ISO boots twice on QEMU's q35 with a `piix3-ide` controller
whose primary master is one raw disk image, all zeros at first:

1. First boot: the kernel finds the disk through PCI (IDE in
   compatibility mode) and ATA IDENTIFY, finds no WolfFS volume and leaves
   it alone, on the RAM disk. Typed in WolfTerminal: `layout us`,
   `net off` (network.conf, which the disk takes along, ADR-0464),
   `disk format` (the blank disk becomes the volume), `layout us` again
   (settings.conf is written to the disk), `install hello` (apps/hello.elf)
   and `echo kept > keep.txt`, then `poweroff`.
2. On the host, the image now holds the WolfFS superblock and the bytes
   of keep.txt.
3. Second boot: the kernel mounts that volume at once (storage=disk, four
   files), shows the desktop with the US layout it saved, keeps the network
   switched off, and
   `run apps/hello.elf` loads the program from the disk, checks it with
   the ELF loader's audits, and runs it at CPL3 to exit 0.

No DMA: the driver uses port I/O only and never enables bus mastering.
This is emulator evidence only, not a physical disk.
"""
from __future__ import annotations

import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

from qemu_desktop_session_smoke import Qmp, wait_for

DISK_BYTES = 8 * 1024 * 1024
SECTORS = DISK_BYTES // 512
FOUND = f"WOLFOS_DISK_FOUND bus=ata_pio sectors={SECTORS} dma=0"
FILES = re.compile(r"WOLFOS_DESKTOP_FILES volume=wolffs storage=(ram|disk) generation=(\d+) files=(\d+) free_kib=(\d+)")
READY_LAYOUT = re.compile(r"WOLFOS_DESKTOP_READY .* layout=(tr-q|us|de) focus=terminal")
APP_EXIT = re.compile(
    r"WOLFOS_APP_EXIT name=hello pid=1 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=35 ticks=\d+ "
    r"frames_freed=7 pmm_no_leak=1"
)
FIRST = (
    ("l", "a", "y", "o", "u", "t", "spc", "u", "s", "ret"),
    ("n", "e", "t", "spc", "o", "f", "f", "ret"),
    ("d", "i", "s", "k", "spc", "f", "o", "r", "m", "a", "t", "ret"),
    ("l", "a", "y", "o", "u", "t", "spc", "u", "s", "ret"),
    ("i", "n", "s", "t", "a", "l", "l", "spc", "h", "e", "l", "l", "o", "ret"),
    ("e", "c", "h", "o", "spc", "k", "e", "p", "t", "spc", "shift-dot", "spc",
     "k", "e", "e", "p", "dot", "t", "x", "t", "ret"),
)
SECOND = (
    ("r", "u", "n", "spc", "a", "p", "p", "s", "slash", "h", "e", "l", "l", "o", "dot", "e", "l", "f", "ret"),
)
NETWORK_OFF = "WOLFOS_NET_POLICY network=off apps=0 rules=0 readable=1"
POWEROFF = ("p", "o", "w", "e", "r", "o", "f", "f", "ret")


def rows_of(output: bytes) -> list[str]:
    return [row.rstrip("\r") for row in output.decode(errors="replace").splitlines()]


def check_first(rows: list[str]) -> str:
    """A blank disk is found, not mounted, formatted only on `disk format`."""
    if rows.count(FOUND) != 1:
        raise ValueError(f"expected one {FOUND!r}")
    files = [FILES.fullmatch(row) for row in rows if row.startswith("WOLFOS_DESKTOP_FILES ")]
    if len(files) != 1 or not files[0] or files[0].group(1) != "ram":
        raise ValueError(f"first boot must start on the RAM disk: {files}")
    if not any(row.startswith("WOLFOS_DISK_NOT_MOUNTED reason=Fs(") for row in rows):
        raise ValueError("a blank disk must be reported as not mounted")
    commands = [row for row in rows if row.startswith("WOLFOS_DESKTOP_COMMAND ")]
    want = [f"WOLFOS_DESKTOP_COMMAND name={name}"
            for name in ("layout_us", "net", "disk_format", "layout_us", "install", "echo", "poweroff")]
    if commands != want:
        raise ValueError(f"first boot commands {commands} != {want}")
    storage = [i for i, row in enumerate(rows) if row == "WOLFOS_DESKTOP_STORAGE storage=disk formatted=1"]
    formatted = rows.index("WOLFOS_DESKTOP_COMMAND name=disk_format")
    if len(storage) != 1 or storage[0] < formatted:
        raise ValueError("the switch to the disk must follow disk format, once")
    changes = [row for row in rows[storage[0]:] if row.startswith("WOLFOS_DESKTOP_FILES_CHANGED ")]
    # Files only, as WolfFS counts them: network.conf, settings.conf,
    # apps/hello.elf and keep.txt (the apps folder is not one).
    if not changes or changes[-1] != "WOLFOS_DESKTOP_FILES_CHANGED files=4 generation_advanced=1":
        raise ValueError(f"the disk volume must end with four files: {changes}")
    return "blank disk found, left alone, formatted on request, four files written"


def check_image(image: bytes) -> str:
    """WolfFS wrote the volume and the file to the disk image itself."""
    if len(image) != DISK_BYTES:
        raise ValueError("disk image changed size")
    if not any(image[:64 * 512]):
        raise ValueError("no superblock written to the disk")
    if image.count(b"kept\n") < 1:
        raise ValueError("keep.txt's bytes are not on the disk")
    if image.count(b"\x7fELF") < 1:
        raise ValueError("apps/hello.elf is not on the disk")
    return "superblock, keep.txt and hello.elf are on the image"


def check_second(rows: list[str]) -> str:
    """The volume mounts from the disk, with the saved layout, and the
    program written there runs."""
    if rows.count(FOUND) != 1:
        raise ValueError(f"expected one {FOUND!r}")
    if any(row.startswith("WOLFOS_DISK_NOT_MOUNTED") for row in rows):
        raise ValueError("the formatted disk did not mount")
    files = [FILES.fullmatch(row) for row in rows if row.startswith("WOLFOS_DESKTOP_FILES ")]
    if len(files) != 1 or not files[0] or files[0].group(1) != "disk" or files[0].group(3) != "4":
        raise ValueError(f"second boot must mount the disk with its four files: {files}")
    ready = [READY_LAYOUT.fullmatch(row) for row in rows if row.startswith("WOLFOS_DESKTOP_READY ")]
    if len(ready) != 1 or not ready[0] or ready[0].group(1) != "us":
        raise ValueError(f"the saved US layout was not restored: {ready}")
    if rows.count(NETWORK_OFF) != 1:
        raise ValueError("the network the user switched off came back on")
    loaded = [row for row in rows if row.startswith("WOLFOS_APP_FILE ")]
    if len(loaded) != 1 or not re.fullmatch(r"WOLFOS_APP_FILE path=apps/hello\.elf bytes=\d+", loaded[0]):
        raise ValueError(f"hello.elf was not loaded from the disk: {loaded}")
    if sum(1 for row in rows if APP_EXIT.fullmatch(row)) != 1:
        raise ValueError("hello from the disk did not exit 0 with its frames freed")
    return "mounted from disk, layout us restored, network still off, apps/hello.elf ran to exit 0"


def boot(iso: Path, disk: Path, keys: tuple, until: bytes, label: str) -> bytes:
    with tempfile.TemporaryDirectory(prefix="wolfos-disk-qmp-") as tmp:
        qmp_path = Path(tmp) / "qmp.sock"
        cmd = ["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2", "-vga", "std",
               "-cdrom", str(iso), "-boot", "d",
               "-device", "piix3-ide,id=ide",
               "-drive", f"if=none,id=disk0,file={disk},format=raw",
               "-device", "ide-hd,drive=disk0,bus=ide.0",
               "-serial", "stdio", "-monitor", "none", "-display", "none", "-no-reboot",
               "-action", "panic=shutdown", "-qmp", f"unix:{qmp_path},server=on,wait=off"]
        proc = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE, bufsize=0)
        output = bytearray()
        deadline = time.monotonic() + 240
        try:
            wait_for(proc, output, b"WOLFOS_DESKTOP_READY ", deadline)
            qmp = Qmp(qmp_path, deadline)
            time.sleep(0.5)
            for line in keys:
                begin = len(output)
                qmp.keys(*line)
                wait_for(proc, output, until, deadline, start=begin)
            qmp.keys(*POWEROFF)
            wait_for(proc, output, b"WOLFOS_DESKTOP_COMMAND name=poweroff\r\n", deadline)
            qmp.drain()
            proc.wait(timeout=max(1.0, deadline - time.monotonic()))
            output.extend(proc.stdout.read())
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
        print(f"--- {label} ---")
        print(bytes(output).decode(errors="replace"))
        if proc.returncode != 0:
            raise RuntimeError(f"QEMU exited {proc.returncode}: {proc.stderr.read().decode(errors='replace')}")
        return bytes(output)


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: qemu_desktop_disk_smoke.py NORMAL_ISO")
        return 2
    iso = Path(sys.argv[1]).resolve()
    with tempfile.TemporaryDirectory(prefix="wolfos-disk-") as tmp:
        disk = Path(tmp) / "wolfos-disk.img"
        disk.write_bytes(bytes(DISK_BYTES))
        try:
            first = boot(iso, disk, FIRST, b"WOLFOS_DESKTOP_COMMAND name=", "first boot")
            print("PASS: " + check_first(rows_of(first)))
            print("PASS: " + check_image(disk.read_bytes()))
            second = boot(iso, disk, SECOND, b"WOLFOS_APP_EXIT name=hello ", "second boot")
            print("PASS: " + check_second(rows_of(second)))
        except (RuntimeError, TimeoutError, OSError, ValueError, subprocess.TimeoutExpired) as exc:
            print(f"FAIL: {exc}")
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
