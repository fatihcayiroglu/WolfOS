#!/usr/bin/env python3
"""QEMU acceptance for WolfOS on a disk of its own (ADR-0437).

One blank disk on an emulated IDE controller, and the normal ISO:

1. From the CD, `disk install` is typed, then a file is written to the new
   volume.
2. Without the CD the machine starts from the disk, finds the file and the
   saved layout, refuses `disk update` from itself and checks its kernel.

Then, each on a copy of that disk, through WolfStart (ADR-0459):

- Update: a CD with another kernel mounts the same files and runs
  `disk update`, once; the disk starts the new kernel on trial from the other
  slot, `disk rollback` is typed there, and the next start is the old one.
  Started once more it is confirmed after half a minute.
- Damage: one byte of the updated kernel is changed on the image. WolfStart
  refuses it and starts the previous one by itself.
- Crash: the updated kernel is made one that stops at its first instruction.
  The machine restarts three times, then the previous version starts.
- Fault: the updated kernel faults where its desktop begins, with its
  exception handlers in place: each trial restarts the machine itself.
- No writes: the disk is behind a controller WolfStart cannot write through,
  so the update is not tried; and the menu's second entry starts the previous
  version. Behind AHCI and NVMe controllers it writes (ADR-0540): the tries
  are counted there and run out.
- Signed: a key made for this run signs the newer kernel. The disk takes that
  kernel and then a WolfStart with the key; from then on it refuses an
  unsigned update, and a kernel changed together with its record.

With `--bios FILE` (an OVMF image) the disk is also started through UEFI.

The desktop reads and writes the disk by port I/O, without DMA. This is emulator
evidence only: no physical disk or firmware was tried.
"""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import re
import hashlib
import os
import shutil
import subprocess
import sys
import tempfile
import time

from qemu_desktop_session_smoke import Qmp, wait_for
import qemu_nvme_boot_volume_smoke as bootrecord
import wolfos_sign

DISK_BYTES = 96 * 1024 * 1024
#: Where `model/src/system_disk.rs` puts the kernel of slot b on the disk.
SLOT_B = (4096 + 32 + 2 * 1024 + 36_864 - 2) * 512
#: And its record: two copies, a sector each, in the volume's cluster 12.
RECORD = (4096 + 32 + 2 * 1024 + 12 - 2) * 512
SYSTEM = re.compile(r"WOLFOS_SYSTEM_DISK active=([ab]) previous=([01]) started_from=(a|b|medium) trial=([01]) gave_up=([01])")
START = re.compile(r"WOLFOS_START slot=([ab]) trial=([01]) keys=(\d+) asked=(active|previous) refused=(.+)")
KEYS_MAGIC = b"WolfStart keys 1"
PROVEN = "WOLFOS_SYSTEM_PROVEN"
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


def check(rows: list[str], commands: list[str], system: tuple[str, ...] | None, files: int | None) -> None:
    """The commands ran in this order with these outcomes; the disk was found
    to start `system` (slot, previous, where this kernel came from, on trial,
    the other one given up); and the volume holds `files` files."""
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


def started(rows: list[str], *want: tuple[str, str, str, str, str]) -> None:
    """What WolfStart said at each start: slot, on trial, how many keys, what
    was asked for, and why not the active one."""
    found = [match.groups() for row in rows if (match := START.fullmatch(row))]
    if found != list(want):
        raise ValueError(f"WolfStart said {found}, not {list(want)}")


def boot(disk: Path | None, commands: list[str], cd: Path | None = None, bios: Path | None = None,
         menu: bool = False, before_poweroff: str = "",
         after: dict[str, str] | None = None, restarts: bool = False, legacy: bool = True,
         until: str = "", drive: str = "ide-hd,drive=disk0,bus=ide.0") -> list[str]:
    """Start, type each command once the one before it has run, and power off,
    after `before_poweroff` was logged. After a command that starts with a word
    of `after`, wait for its line too. With `menu`, choose Limine's second
    entry. With `until`, end at that line in place of the desktop."""
    with tempfile.TemporaryDirectory(prefix="wolfos-install-qmp-") as tmp:
        qmp_path = Path(tmp) / "qmp.sock"
        cmd = ["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2", "-vga", "std",
               *(["-device", "piix3-ide,id=ide"] if legacy else []),
               "-serial", "stdio", "-monitor", "none", "-display", "none", *([] if restarts else ["-no-reboot"]),
               "-action", "panic=shutdown", "-qmp", f"unix:{qmp_path},server=on,wait=off"]
        if disk:
            cmd += ["-drive", f"if=none,id=disk0,file={disk},format=raw",
                    "-device", f"{drive},bootindex=1"]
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
                # Limine draws no line on the serial port. The first key stops
                # its countdown, and the last entry stays the last.
                for _ in range(16):
                    qmp.keys("down")
                    time.sleep(0.25)
                qmp.keys("ret")
            if until:
                wait_for(proc, output, until.encode(), deadline)
                time.sleep(0.5)
                proc.kill()
                proc.wait()
                output.extend(proc.stdout.read())
                return rows_of(bytes(output))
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


def newer_iso(iso_root: Path, folder: Path, name: str = "newer", start: bytes | None = None,
              key: Path | None = None) -> Path:
    """The same ISO with a kernel of other bytes: more of them at the end of
    the file, which no program header names. With `start` it has that
    WolfStart, and with `key` the kernel is signed."""
    root = folder / f"{name}-root"
    shutil.copytree(iso_root, root)
    kernel = root / "boot/wolfos-kernel"
    with kernel.open("ab") as file:
        file.write(name.encode() * 100)
    if start:
        (root / "boot/wolfos-start").write_bytes(start)
    if key:
        (root / "boot/wolfos-kernel.sig").write_bytes(wolfos_sign.sign(kernel.read_bytes(), key, 1, 2))
    iso = folder / f"{name}.iso"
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
    check(rows, ["disk_update_refused", "cat", "disk_check", "poweroff"], ("a", "0", "a", "0", "0"), 2)
    started(rows, ("a", "0", "0", "active", "None"))
    if not any(row.startswith("WOLFOS_DESKTOP_READY ") and " layout=us " in row for row in rows):
        raise ValueError("the layout saved on the disk was not used")
    print("PASS: started from the disk alone, with its files and a whole kernel", flush=True)


def update_disk(newer: Path, disk: Path) -> None:
    rows = boot(disk, ["disk update", "disk update", "disk check"], cd=newer)
    check(rows, ["disk_update", "disk_update_refused", "disk_check", "poweroff"], ("a", "0", "medium", "0", "0"), 2)


def update(newer: Path, disk: Path) -> None:
    update_disk(newer, disk)
    rows = boot(disk, ["disk rollback"])
    check(rows, ["disk_rollback", "poweroff"], ("b", "1", "b", "1", "0"), 2)
    started(rows, ("b", "1", "0", "active", "None"))
    if PROVEN in rows:
        raise ValueError("a kernel that was rolled back was confirmed")
    rows = boot(disk, ["cat keep.txt", "disk rollback"])
    check(rows, ["cat", "disk_rollback", "poweroff"], ("a", "1", "a", "0", "0"), 2)
    print("PASS: updated from a newer CD, started the new kernel, rolled back to the old one", flush=True)
    rows = boot(disk, [], before_poweroff=PROVEN)
    check(rows, ["poweroff"], ("b", "1", "b", "1", "0"), 2)
    rows = boot(disk, [])
    check(rows, ["poweroff"], ("b", "1", "b", "0", "0"), 2)
    started(rows, ("b", "0", "0", "active", "None"))
    print("PASS: the new kernel was on trial until it had run for half a minute", flush=True)


def replace_kernel(disk: Path, change, whole_record: bool) -> None:
    """Change the kernel in slot b on the image, and with `whole_record` its
    digest in the record too, as someone with the disk in hand could."""
    with disk.open("r+b") as image:
        image.seek(RECORD)
        copies = [image.read(512)[:128] for _ in range(2)]
        which = max((0, 1), key=lambda copy: int.from_bytes(copies[copy][8:12], "little") if copies[copy][:4] == b"WBSR" else -1)
        old = copies[which]
        image.seek(SLOT_B)
        # The fonts of the slot may go on behind the kernel's own place.
        kernel = bytearray(image.read(20_480 * 512))
        if kernel[:4] != b"\x7fELF":
            raise ValueError("no kernel in slot b")
        digest = old[20 + 42 + 10:20 + 84]
        size = next((size for size in kernel_sizes(kernel) if hashlib.sha256(kernel[:size]).digest() == digest), None)
        if size is None:
            raise ValueError("the record does not name the kernel in slot b")
        change(kernel)
        image.seek(SLOT_B)
        image.write(kernel)
        if whole_record:
            slots = [(old[at], old[at + 1], int.from_bytes(old[at + 2:at + 10], "little"), old[at + 10:at + 42]) for at in (20, 62)]
            slots[1] = (*slots[1][:3], hashlib.sha256(kernel[:size]).digest())
            image.seek(RECORD + 512 * which)
            image.write(bootrecord.record(int.from_bytes(old[8:12], "little"), old[5], int.from_bytes(old[12:20], "little"), slots))


def kernel_sizes(kernel: bytearray):
    """Where the file may end in its zeroed last sector and the clear ones
    after it."""
    end = len(bytes(kernel).rstrip(b"\0"))
    return range(end, min(end + 512, len(kernel)))


def damage(newer: Path, disk: Path) -> None:
    update_disk(newer, disk)

    def flip(kernel: bytearray) -> None:
        kernel[1_000_000] ^= 1

    replace_kernel(disk, flip, whole_record=False)
    rows = boot(disk, ["disk check"])
    check(rows, ["disk_check", "poweroff"], ("a", "0", "a", "0", "1"), 2)
    started(rows, ("a", "0", "0", "active", "Some(ImageRejected)"))
    if "WOLFOS_START_REFUSED slot=b reason=DigestMismatch" not in rows:
        raise ValueError("the damage was not named")
    print("PASS: a damaged kernel was refused and the previous one started by itself", flush=True)


def stop_at(address_of) -> object:
    """A change to a kernel: an instruction there is none of, at an address."""
    def change(kernel: bytearray) -> None:
        entry, table = address_of(kernel), int.from_bytes(kernel[32:40], "little")
        for at in range(table, table + 56 * int.from_bytes(kernel[56:58], "little"), 56):
            offset, address = (int.from_bytes(kernel[at + field:at + field + 8], "little") for field in (8, 16))
            if address <= entry < address + int.from_bytes(kernel[at + 32:at + 40], "little"):
                kernel[offset + entry - address:offset + entry - address + 2] = b"\x0f\x0b"
                return
        raise ValueError("no code there")
    return change


def crash(newer: Path, disk: Path) -> None:
    update_disk(newer, disk)
    replace_kernel(disk, stop_at(lambda kernel: int.from_bytes(kernel[24:32], "little")), whole_record=True)
    rows = boot(disk, ["cat keep.txt"], restarts=True)
    check(rows, ["cat", "poweroff"], ("a", "0", "a", "0", "1"), 2)
    started(rows, *[("b", "1", "0", "active", "None")] * 3, ("a", "0", "0", "active", "Some(OutOfTries)"))
    print("PASS: a kernel that crashes was tried three times, then the previous one started", flush=True)


def fault(source: tuple[Path, Path], disk: Path) -> None:
    newer, kernel = source
    update_disk(newer, disk)
    symbols = subprocess.run(["nm", str(kernel)], check=True, capture_output=True, text=True).stdout.split("\n")
    desktop = [int(line.split()[0], 16) for line in symbols if line.endswith("15desktop_session7desktop")]
    if len(desktop) != 1:
        raise ValueError("the desktop's beginning is not named in the kernel")
    replace_kernel(disk, stop_at(lambda _: desktop[0]), whole_record=True)
    rows = boot(disk, [], restarts=True)
    check(rows, ["poweroff"], ("a", "0", "a", "0", "1"), 2)
    started(rows, *[("b", "1", "0", "active", "None")] * 3, ("a", "0", "0", "active", "Some(OutOfTries)"))
    if rows.count("WOLFOS_TRIAL_FAILED restarting=1") != 3:
        raise ValueError("a kernel on trial that faulted did not restart the machine")
    print("PASS: a kernel on trial that faults restarts the machine itself", flush=True)


def no_writes(newer: Path, disk: Path) -> None:
    update_disk(newer, disk)
    # WolfStart has no driver for this one.
    rows = boot(disk, [], legacy=False, drive="virtio-blk-pci,drive=disk0")
    started(rows, ("a", "0", "0", "active", "Some(NotSaved)"))
    if "WOLFOS_START_NOT_SAVED reason=no_disk_controller" not in rows:
        raise ValueError("WolfStart did not say why the update was not started")
    print("PASS: without a way to count its tries the update was not started", flush=True)
    rows = boot(disk, [], menu=True)
    check(rows, ["poweroff"], ("b", "1", "a", "0", "0"), 2)
    started(rows, ("a", "0", "0", "previous", "None"))
    print("PASS: the previous version started from the menu, once", flush=True)
    # No desktop here can say that the kernel works: its tries run out.
    sata, nvme = "ide-hd,drive=disk0,bus=ide.0", "nvme,drive=disk0,serial=WOLFDISK"
    tried, given_up = ("b", "1", "0", "active", "None"), ("a", "0", "0", "active", "Some(OutOfTries)")
    for drive, want in ((sata, tried), (nvme, tried), (sata, tried), (nvme, given_up)):
        started(boot(disk, [], legacy=False, drive=drive), want)
    print("PASS: on a SATA and an NVMe disk, without legacy ports, three tries were counted and the previous version came back", flush=True)


def signed(isos: tuple[Path, Path], disk: Path) -> None:
    keyed, unsigned = isos
    rows = boot(disk, ["disk trust", "disk update"], cd=keyed)
    check(rows, ["disk_trust_refused", "disk_update", "poweroff"], ("a", "0", "medium", "0", "0"), 2)
    rows = boot(disk, [])
    started(rows, ("b", "1", "0", "active", "None"))
    if PROVEN not in rows:
        raise ValueError("a desktop that was used and switched off was not confirmed")
    rows = boot(disk, ["disk trust", "disk trust"], cd=keyed)
    check(rows, ["disk_trust", "disk_trust_refused", "poweroff"], ("b", "1", "medium", "0", "0"), 2)
    rows = boot(disk, ["disk update"], cd=unsigned)
    check(rows, ["disk_update_refused", "poweroff"], ("b", "1", "medium", "0", "0"), 2)
    rows = boot(disk, ["cat keep.txt"])
    check(rows, ["cat", "poweroff"], ("b", "1", "b", "0", "0"), 2)
    started(rows, ("b", "0", "1", "active", "None"))
    print("PASS: a disk with a key started the kernel it signed and refused an unsigned update", flush=True)

    def flip(kernel: bytearray) -> None:
        kernel[1_000_000] ^= 1

    replace_kernel(disk, flip, whole_record=True)
    rows = boot(disk, [], until="WOLFOS_START_STOPPED ")
    started(rows)
    if "WOLFOS_START_REFUSED slot=b reason=DigestMismatch" not in rows:
        raise ValueError("a kernel that nobody signed was not refused")
    print("PASS: a kernel changed together with its record was not started", flush=True)


def keyed_start(folder: Path) -> tuple[bytes, Path]:
    """WolfStart built to trust a key made for this run, and the key."""
    key, keys = folder / "private.pem", folder / "keys.txt"
    wolfos_sign.keygen(key, passphrase=False)
    keys.write_text(f"# for this run only\n1 {wolfos_sign.public_key(key).hex()}\n")
    # Beside the one `make iso` built, which stays as it is.
    target = Path("out/start-with-key")
    subprocess.run(["cargo", "build", "--release", "--target", "x86_64-unknown-none", "--target-dir", str(target),
                    "-p", "wolfos-start", "--bin", "wolfos-start"],
                   check=True, capture_output=True, env={**os.environ, "WOLFOS_IMAGE_KEYS": str(keys)})
    start = (target / "x86_64-unknown-none/release/wolfos-start").read_bytes()
    if wolfos_sign.public_key(key) not in start or KEYS_MAGIC not in start:
        raise ValueError("WolfStart was built without the key")
    return start, key


def uefi(bios: Path, disk: Path) -> None:
    rows = boot(disk, ["cat keep.txt"], bios=bios)
    check(rows, ["cat", "poweroff"], ("a", "0", "a", "0", "0"), 2)
    started(rows, ("a", "0", "0", "active", "None"))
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
            keyed = newer_iso(args.iso_root, folder, "keyed", *keyed_start(folder))
            jobs = [(update, newer), (signed, (keyed, newer)), (damage, newer), (crash, newer), (fault, (newer, args.iso_root / "boot/wolfos-kernel")), (no_writes, newer)]
            if args.bios:
                jobs.append((uefi, args.bios.resolve()))
            with ThreadPoolExecutor(3) as pool:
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
