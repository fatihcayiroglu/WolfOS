#!/usr/bin/env python3
"""QEMU acceptance for WolfOS on a disk of its own (ADR-0437).

One blank disk on an emulated IDE controller, and the normal ISO:

1. From the CD, `disk install` is typed, then a file is written to the new
   volume.
2. Without the CD the machine starts from the disk, finds the file and the
   saved layout, refuses `disk update` from itself and checks its kernel.

Then, each on a copy of that disk:

- Update: a CD with another kernel mounts the same files and runs
  `disk update`, once; the disk starts the new kernel from the other slot,
  `disk rollback` is typed there, and the next start is the old one again.
- Damage: one byte of the updated kernel is changed on the image. Limine
  refuses it, and the previous version is started from its menu by keyboard.

With `--bios FILE` (an OVMF image) the disk is also started through UEFI.

The disk is read and written by port I/O; no DMA is enabled. This is emulator
evidence only: no physical disk or firmware was tried.
"""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time

from qemu_desktop_session_smoke import Qmp, wait_for

DISK_BYTES = 96 * 1024 * 1024
#: Where `model/src/system_disk.rs` puts the kernel of slot b on the disk.
SLOT_B = (4096 + 32 + 2 * 1024 + 36_864 - 2) * 512
SYSTEM = re.compile(r"WOLFOS_SYSTEM_DISK active=([ab]) previous=([01]) started_from=(a|b|medium)")
FILES = re.compile(r"WOLFOS_DESKTOP_FILES volume=wolffs storage=(ram|disk) generation=\d+ files=(\d+) free_kib=\d+")
COMMAND = "WOLFOS_DESKTOP_COMMAND name="


def keys(text: str) -> list[str]:
    """`text` on a US keyboard, with Enter after it."""
    special = {" ": "spc", ".": "dot", ">": "shift-dot", "/": "slash"}
    return [special.get(letter, letter) for letter in text] + ["ret"]


def rows_of(output: bytes) -> list[str]:
    return [row.rstrip("\r") for row in output.decode(errors="replace").splitlines()]


def commands_of(rows: list[str]) -> list[str]:
    return [row.removeprefix(COMMAND) for row in rows if row.startswith(COMMAND)]


def check(rows: list[str], commands: list[str], system: tuple[str, str, str] | None, files: int | None) -> None:
    """The commands ran in this order with these outcomes; the disk was found
    to start `system` (slot, previous, where this kernel came from); and the
    volume holds `files` files."""
    if commands_of(rows) != commands:
        raise ValueError(f"commands {commands_of(rows)} != {commands}")
    found = [match.groups() for row in rows if (match := SYSTEM.fullmatch(row))]
    if found != ([system] if system else []):
        raise ValueError(f"system disk {found} != {system}")
    volumes = [match.groups() for row in rows if (match := FILES.fullmatch(row))]
    want = ("ram", None) if files is None else ("disk", str(files))
    if len(volumes) != 1 or volumes[0][0] != want[0] or want[1] not in (None, volumes[0][1]):
        raise ValueError(f"volume {volumes} != {want}")
    for word in ("PANIC", "WOLFOS_ERROR"):
        if any(word in row for row in rows):
            raise ValueError(f"{word} in the log")


def boot(disk: Path | None, commands: list[str], cd: Path | None = None, bios: Path | None = None,
         menu: tuple[str, ...] = (), before_poweroff: str = "",
         after: dict[str, str] | None = None) -> list[str]:
    """Start, type each command once the one before it has run, and power off,
    after `before_poweroff` was logged. After a command that starts with a word
    of `after`, wait for its line too."""
    with tempfile.TemporaryDirectory(prefix="wolfos-install-qmp-") as tmp:
        qmp_path = Path(tmp) / "qmp.sock"
        cmd = ["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2", "-vga", "std",
               "-device", "piix3-ide,id=ide",
               "-serial", "stdio", "-monitor", "none", "-display", "none", "-no-reboot",
               "-action", "panic=shutdown", "-qmp", f"unix:{qmp_path},server=on,wait=off"]
        if disk:
            cmd += ["-drive", f"if=none,id=disk0,file={disk},format=raw",
                    "-device", "ide-hd,drive=disk0,bus=ide.0,bootindex=1"]
        if cd:
            cmd += ["-drive", f"if=none,id=cd0,file={cd},format=raw,media=cdrom,readonly=on",
                    "-device", "ide-cd,drive=cd0,bus=ide.1,bootindex=0"]
        if bios:
            cmd += ["-bios", str(bios)]
        proc = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE, bufsize=0)
        output = bytearray()
        deadline = time.monotonic() + 240
        try:
            qmp = Qmp(qmp_path, deadline)
            if menu:
                # Limine draws no line on the serial port: give it time to
                # refuse the damaged kernel, and see that nothing started.
                time.sleep(12)
                for name in menu:
                    qmp.keys(name)
                    time.sleep(1)
            wait_for(proc, output, b"WOLFOS_DESKTOP_READY ", deadline)
            time.sleep(0.5)
            for text in [*commands, "poweroff"]:
                if text == "poweroff" and before_poweroff:
                    wait_for(proc, output, before_poweroff.encode(), deadline)
                    time.sleep(0.5)
                begin = len(output)
                qmp.keys(*keys(text))
                wait_for(proc, output, COMMAND.encode(), deadline, start=begin)
                if line := (after or {}).get(text.split()[0]):
                    wait_for(proc, output, line.encode(), deadline, start=begin)
                    time.sleep(0.5)
            qmp.drain()
            proc.wait(timeout=max(1.0, deadline - time.monotonic()))
            output.extend(proc.stdout.read())
        except (RuntimeError, TimeoutError) as error:
            raise RuntimeError(f"{error}\n{bytes(output).decode(errors='replace')[-3000:]}") from error
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
        if proc.returncode != 0:
            raise RuntimeError(f"QEMU exited {proc.returncode}: {proc.stderr.read().decode(errors='replace')}")
        return rows_of(bytes(output))


def newer_iso(iso_root: Path, folder: Path) -> Path:
    """The same ISO with a kernel of other bytes: more of them at the end of
    the file, which no program header names."""
    root = folder / "newer-root"
    shutil.copytree(iso_root, root)
    with (root / "boot/wolfos-kernel").open("ab") as kernel:
        kernel.write(b"a newer WolfOS" * 100)
    iso = folder / "newer.iso"
    subprocess.run(["xorriso", "-as", "mkisofs", "-b", "boot/limine/limine-bios-cd.bin", "-no-emul-boot",
                    "-boot-load-size", "4", "-boot-info-table", "--efi-boot", "boot/limine/limine-uefi-cd.bin",
                    "-efi-boot-part", "--efi-boot-image", "--protective-msdos-label", "-o", str(iso), str(root)],
                   check=True, capture_output=True)
    return iso


def install(iso: Path, disk: Path) -> None:
    rows = boot(disk, ["layout us", "disk install", "layout us", "echo kept > keep.txt"], cd=iso)
    check(rows, ["layout_us", "disk_install", "layout_us", "echo", "poweroff"], None, None)
    print("PASS: installed on a blank disk from the CD", flush=True)
    rows = boot(disk, ["disk update", "cat keep.txt", "disk check"])
    check(rows, ["disk_update_refused", "cat", "disk_check", "poweroff"], ("a", "0", "a"), 2)
    if not any(row.startswith("WOLFOS_DESKTOP_READY ") and " layout=us " in row for row in rows):
        raise ValueError("the layout saved on the disk was not used")
    print("PASS: started from the disk alone, with its files and a whole kernel", flush=True)


def update(newer: Path, disk: Path) -> None:
    rows = boot(disk, ["disk update", "disk update", "disk check"], cd=newer)
    check(rows, ["disk_update", "disk_update_refused", "disk_check", "poweroff"], ("a", "0", "medium"), 2)
    rows = boot(disk, ["disk rollback"])
    check(rows, ["disk_rollback", "poweroff"], ("b", "1", "b"), 2)
    rows = boot(disk, ["cat keep.txt"])
    check(rows, ["cat", "poweroff"], ("a", "1", "a"), 2)
    print("PASS: updated from a newer CD, started the new kernel, rolled back to the old one", flush=True)


def damage(newer: Path, disk: Path) -> None:
    rows = boot(disk, ["disk update"], cd=newer)
    check(rows, ["disk_update", "poweroff"], ("a", "0", "medium"), 2)
    with disk.open("r+b") as image:
        image.seek(SLOT_B)
        if image.read(4) != b"\x7fELF":
            raise ValueError("no kernel in slot b")
        image.seek(SLOT_B + 1_000_000)
        byte = image.read(1)[0]
        image.seek(SLOT_B + 1_000_000)
        image.write(bytes([byte ^ 1]))
    # Any key leaves Limine's message; the second entry is the previous one.
    rows = boot(disk, ["disk check"], menu=("spc", "down", "ret"))
    check(rows, ["disk_check_damaged", "poweroff"], ("b", "1", "a"), 2)
    print("PASS: a damaged kernel was refused and the previous one started from the menu", flush=True)


def uefi(bios: Path, disk: Path) -> None:
    rows = boot(disk, ["cat keep.txt"], bios=bios)
    check(rows, ["cat", "poweroff"], ("a", "0", "a"), 2)
    print("PASS: the same disk started through UEFI", flush=True)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("iso", type=Path)
    parser.add_argument("--iso-root", type=Path, required=True)
    parser.add_argument("--bios", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="wolfos-install-") as tmp:
        folder = Path(tmp)
        disk = folder / "disk.img"
        with disk.open("wb") as image:
            image.truncate(DISK_BYTES)
        try:
            newer = newer_iso(args.iso_root, folder)
            install(args.iso.resolve(), disk)
            jobs = [(update, newer), (damage, newer)]
            if args.bios:
                jobs.append((uefi, args.bios.resolve()))
            with ThreadPoolExecutor(2) as pool:
                results = []
                for number, (job, source) in enumerate(jobs):
                    copy = folder / f"disk{number}.img"
                    shutil.copyfile(disk, copy)
                    results.append(pool.submit(job, source, copy))
                for result in results:
                    result.result()
        except (RuntimeError, TimeoutError, OSError, ValueError, subprocess.SubprocessError) as exc:
            print(f"FAIL: {exc}")
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
