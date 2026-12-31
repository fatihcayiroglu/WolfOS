#!/usr/bin/env python3
"""The normal ISO, written as is to a USB stick, starts the desktop and
leaves every disk as it found it (ADR-0600).

The machine has a USB stick holding a byte-for-byte copy of the ISO, which
is how a live USB is made (`dd` or any image writer), and two disks that
belong to another operating system: one on SATA, one on NVMe, each with a
GPT and an NTFS boot sector at its first partition. The firmware starts the
stick; the desktop must come up, the terminal must answer `layout us`, and
`poweroff` must switch the machine off. Afterwards the stick and both disks
must hash as before: a live start writes nowhere, not even to itself.

Machines: BIOS (SeaBIOS) and UEFI (OVMF) on q35 without a remapping unit,
where WolfOS uses no disk controller at all, and UEFI with a VT-d unit,
where the desktop does drive the NVMe controller and the USB host the
stick is on. This is
QEMU, not a physical machine: real firmware, sticks and disks are not
tested here.

With `--live` the ISO is the live-usb flavor (ADR-0604), which must also
say that it took no disk, and two more machines are started with a disk on
the legacy IDE channel that the normal desktop would use: one holding a
WolfFS volume, which it would mount and write, and a blank one, which
`disk format` would format. Neither may change.
"""
from __future__ import annotations

import hashlib
import random
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from qemu_desktop_session_smoke import Qmp, wait_for
from wolffs_image import Volume
from qemu_wolfdisplay_dual_head_smoke import connected_loopback

OVMF_CODE = Path("/usr/share/OVMF/OVMF_CODE_4M.fd")
OVMF_VARS = Path("/usr/share/OVMF/OVMF_VARS_4M.fd")
DISK_BYTES = 80 << 20
SECTOR = 512
VTD = ["-device", "intel-iommu,aw-bits=48,intremap=on,caching-mode=on"]
MACHINES = {
    "bios": ([], False),
    "uefi": ([], True),
    "uefi-vtd": (VTD, True),
}


def foreign_disk(seed: int) -> bytes:
    """A disk another system uses: a protective MBR, a GPT header and one
    partition entry, an NTFS boot sector at 1 MiB, and data after it."""
    rng = random.Random(seed)
    disk = bytearray(rng.randbytes(DISK_BYTES))
    disk[0:SECTOR] = bytes(SECTOR)
    # Protective MBR: one 0xEE partition over the disk.
    disk[446:462] = bytes([0, 0, 2, 0, 0xEE, 0xFF, 0xFF, 0xFF]) + struct.pack("<II", 1, DISK_BYTES // SECTOR - 1)
    disk[510:512] = b"\x55\xaa"
    header = bytearray(SECTOR)
    header[0:8] = b"EFI PART"
    header[8:12] = struct.pack("<I", 0x00010000)
    disk[SECTOR:2 * SECTOR] = header
    ntfs = bytearray(rng.randbytes(SECTOR))
    ntfs[0:11] = b"\xebR\x90NTFS    "
    ntfs[510:512] = b"\x55\xaa"
    disk[1 << 20:(1 << 20) + SECTOR] = ntfs
    return bytes(disk)


def attached(serial: str) -> set[str]:
    return set(re.findall(r"(?m)^WOLFOS_DEVICE_ATTACHED name=(\w+) ", serial))


def controllers_wrong(with_unit: bool, serial: str) -> str | None:
    """What is wrong with the controllers the desktop used, if anything.
    With the unit it drives the NVMe disk and the USB host the stick is on
    (the SATA disk is a second disk and left alone); without one, none."""
    used = attached(serial)
    if with_unit:
        if not {"nvme", "xhci"} <= used:
            return f"controllers attached {sorted(used)}"
    elif used or "WOLFOS_DEVICES_NOT_USED" not in serial:
        return "a controller was used without a remapping unit"
    return None


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def keys(text: str) -> tuple[str, ...]:
    symbols = {" ": "spc"}
    return tuple(symbols.get(c, c) for c in text) + ("ret",)


def legacy_ide(iso: Path, blank: bool, work: Path) -> str:
    """The live ISO on a PIIX machine whose primary IDE master is a disk the
    normal desktop would use: a WolfFS volume, or a blank disk that the
    person then asks to format."""
    stick, disk = work / "stick.img", work / "ide.img"
    shutil.copyfile(iso, stick)
    with disk.open("wb") as file:
        file.truncate(64 << 20)
    if not blank:
        Volume(disk, work).format()
    before = {path.name: digest(path) for path in (stick, disk)}
    host, guest = connected_loopback()
    command = [
        "qemu-system-x86_64", "-M", "pc", "-m", "1024M", "-smp", "2", "-vga", "std",
        "-display", "none", "-serial", "stdio", "-monitor", "none", "-no-reboot", "-nic", "none",
        "-drive", f"if=ide,index=0,format=raw,file={disk}",
        "-drive", f"if=none,id=stick,format=raw,file={stick}",
        "-device", "qemu-xhci,id=usb", "-device", "usb-storage,bus=usb.0,drive=stick,bootindex=0",
        "-chardev", f"socket,id=wolfqmp,fd={guest.fileno()}", "-mon", "chardev=wolfqmp,mode=control",
    ]
    out = bytearray()
    proc = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, pass_fds=(guest.fileno(),))
    guest.close()
    try:
        deadline = time.monotonic() + 240
        qmp = Qmp(host, deadline)
        wait_for(proc, out, b"focus=terminal\r\n", deadline)
        start = len(out)
        qmp.keys(*keys("layout us"))
        wait_for(proc, out, b"WOLFOS_DESKTOP_COMMAND name=layout_us\r\n", deadline, start)
        if blank:
            qmp.keys(*keys("disk format"))
            wait_for(proc, out, b"WOLFOS_DESKTOP_COMMAND name=disk_format\r\n", deadline, start)
        qmp.keys(*keys("poweroff"))
        wait_for(proc, out, b"WOLFOS_ACPI_POWEROFF ", deadline, start)
        proc.wait(timeout=max(1, deadline - time.monotonic()))
    finally:
        if proc.poll() is None:
            proc.kill()
        proc.communicate()
        host.close()
    serial = out.decode(errors="replace")
    name = "ide-blank" if blank else "ide-wolffs"
    if any(before[path.name] != digest(path) for path in (stick, disk)):
        raise ValueError(f"{name}: a disk changed")
    if "WOLFOS_LIVE_NO_DISK offered=0" not in serial or "WOLFOS_DISK_FOUND" in serial:
        raise ValueError(f"{name}: the live desktop looked at the disk")
    if proc.returncode != 0:
        raise ValueError(f"{name}: QEMU exited with {proc.returncode}")
    return serial


def boot(iso: Path, machine: str, work: Path) -> str:
    extra, uefi = MACHINES[machine]
    stick, sata, nvme = work / "stick.img", work / "sata.img", work / "nvme.img"
    shutil.copyfile(iso, stick)
    sata.write_bytes(foreign_disk(1))
    nvme.write_bytes(foreign_disk(2))
    before = {path.name: digest(path) for path in (stick, sata, nvme)}
    firmware = []
    if uefi:
        variables = work / "vars.fd"
        shutil.copyfile(OVMF_VARS, variables)
        firmware = ["-drive", f"if=pflash,format=raw,readonly=on,file={OVMF_CODE}",
                    "-drive", f"if=pflash,format=raw,file={variables}"]
    host, guest = connected_loopback()
    command = [
        "qemu-system-x86_64", "-M", "q35", "-m", "1024M", "-smp", "2", "-vga", "std",
        "-display", "none", "-serial", "stdio", "-monitor", "none", "-no-reboot", "-nic", "none",
        *firmware, *extra,
        "-drive", f"if=none,id=stick,format=raw,file={stick}",
        "-device", "qemu-xhci,id=usb", "-device", "usb-storage,bus=usb.0,drive=stick,bootindex=0",
        "-drive", f"if=none,id=sata,format=raw,file={sata}", "-device", "ide-hd,drive=sata,bus=ide.0",
        "-drive", f"if=none,id=nvme,format=raw,file={nvme}", "-device", "nvme,drive=nvme,serial=foreign",
        "-chardev", f"socket,id=wolfqmp,fd={guest.fileno()}", "-mon", "chardev=wolfqmp,mode=control",
    ]
    out = bytearray()
    proc = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, pass_fds=(guest.fileno(),))
    guest.close()
    try:
        deadline = time.monotonic() + 240
        qmp = Qmp(host, deadline)
        wait_for(proc, out, b"focus=terminal\r\n", deadline)
        start = len(out)
        qmp.keys(*keys("layout us"))
        wait_for(proc, out, b"WOLFOS_DESKTOP_COMMAND name=layout_us\r\n", deadline, start)
        qmp.keys(*keys("poweroff"))
        wait_for(proc, out, b"WOLFOS_ACPI_POWEROFF ", deadline, start)
        proc.wait(timeout=max(1, deadline - time.monotonic()))
    finally:
        if proc.poll() is None:
            proc.kill()
        proc.communicate()
        host.close()
    serial = out.decode(errors="replace")
    after = {path.name: digest(path) for path in (stick, sata, nvme)}
    changed = [name for name in before if before[name] != after[name]]
    if changed:
        raise ValueError(f"{machine}: {', '.join(changed)} changed")
    if "WOLFOS_PANIC" in serial or "WOLFOS_DESKTOP_UNAVAILABLE" in serial:
        raise ValueError(f"{machine}: the desktop failed")
    if proc.returncode != 0:
        raise ValueError(f"{machine}: QEMU exited with {proc.returncode}")
    wrong = controllers_wrong(bool(extra), serial)
    if wrong:
        raise ValueError(f"{machine}: {wrong}")
    return serial


def main() -> int:
    if len(sys.argv) < 2:
        print("usage: live_usb_smoke.py ISO [--live] [MACHINE...]")
        return 2
    iso = Path(sys.argv[1]).resolve()
    live = "--live" in sys.argv[2:]
    chosen = [m for m in sys.argv[2:] if m != "--live"] or list(MACHINES)
    if any(MACHINES[m][1] for m in chosen) and not OVMF_CODE.is_file():
        print(f"FAIL: OVMF missing at {OVMF_CODE}")
        return 2
    for machine in chosen:
        with tempfile.TemporaryDirectory(prefix="wolfos-live-usb-") as work:
            try:
                serial = boot(iso, machine, Path(work))
                if live and "WOLFOS_LIVE_NO_DISK offered=" not in serial:
                    raise ValueError(f"{machine}: the live desktop did not say it took no disk")
            except (OSError, ValueError, RuntimeError, TimeoutError, subprocess.TimeoutExpired) as error:
                print(f"FAIL: {error}")
                return 1
        driven = ", ".join(sorted(attached(serial))) or "none"
        print(f"PASS ({machine}, QEMU): the live USB started the desktop and powered off; "
              f"the stick and both foreign disks are unchanged (controllers driven: {driven})", flush=True)
    for blank in ([False, True] if live else []):
        with tempfile.TemporaryDirectory(prefix="wolfos-live-usb-") as work:
            try:
                legacy_ide(iso, blank, Path(work))
            except (OSError, ValueError, RuntimeError, TimeoutError, subprocess.TimeoutExpired) as error:
                print(f"FAIL: {error}")
                return 1
        what = "a blank IDE disk, after disk format," if blank else "an IDE disk holding a WolfFS volume"
        print(f"PASS (live, QEMU): {what} was not touched", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
