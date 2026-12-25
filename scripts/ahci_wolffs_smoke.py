#!/usr/bin/env python3
"""Require WolfFS to run on a SATA disk through the native AHCI driver (ADR-0385).

The validator attaches one blank 1 MiB raw image to port 0 of the q35
machine's ICH9 AHCI and boots the ahci-wolffs-smoke kernel three times on
it. The first boot must format a WolfFS volume and write three files, the
second must find them byte for byte, remove one, write another, write the
first again with new contents, make a directory and move a file into it,
and the third must find exactly what the second left and write nothing.

After every boot the validator reads the image itself: a WolfFS superblock
is on it, every file that boot left is on it in whole 512-byte blocks, and
the third boot changed no byte.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from ahci_driver_smoke import BEGIN, FORBIDDEN, HBA, IDENTIFY, SECTOR, SECTORS, SERIAL, one
from nvme_driver_smoke import pattern

IMAGE_BYTES = SECTORS * SECTOR
TAG = b"WOLFOS-AHCI-FILE"
MAGIC = b"WOLFFS01"
FIRST = (("a", 100, 1), ("b", 1500, 2), ("c", 2000, 3))
SECOND = (("a", 700, 5), ("docs/c", 2000, 3), ("d", 1900, 4))
FORBIDDEN_HERE = FORBIDDEN + ("WOLFOS_AHCI_WOLFFS_TEST_FAILED", "WOLFOS_AHCI_COMMAND_REFUSED")
WOLFFS = re.compile(
    r"(?m)^WOLFOS_AHCI_WOLFFS boot=([0-9]+) generation=([0-9]+) files=([0-9]+) checked=([0-9]+) "
    r"reads=([0-9]+) writes=([0-9]+) flushes=([0-9]+) commands=([0-9]+) stopped=1\r?$"
)


def contents(bytes_: int, seed: int) -> bytes:
    return pattern(TAG, seed)[:bytes_]


def check_boot(output: str, boot: int, last_generation: int) -> tuple[int | None, str | None]:
    """The boot's lines; the generation it left, or why it failed."""
    for marker in FORBIDDEN_HERE:
        if marker in output:
            return None, f"forbidden marker {marker}"
    lines = {}
    for name, regex in (("BEGIN", BEGIN), ("HBA", HBA), ("IDENTIFY", IDENTIFY), ("WOLFFS", WOLFFS)):
        lines[name], problem = one(regex, output, name)
        if problem:
            return None, problem
    begin, hba, identify, wolffs = (lines[n] for n in ("BEGIN", "HBA", "IDENTIFY", "WOLFFS"))
    if (begin.group(3), begin.group(4)) != ("0x8086", "0x2922"):
        return None, "the function is not QEMU's ICH9 AHCI (8086:2922)"
    if (hba.group(6), hba.group(7)) != ("0", "1"):
        return None, "the disk is not alone on port 0 beside the one CD-ROM"
    if identify.group(1) != SERIAL or int(identify.group(4)) != SECTORS:
        return None, "the disk is not the validator's"
    seen, generation, files, checked = (int(wolffs.group(i)) for i in (1, 2, 3, 4))
    reads, writes, flushes, commands = (int(wolffs.group(i)) for i in (5, 6, 7, 8))
    if seen != boot:
        return None, f"boot {boot} reported itself as boot {seen}"
    if files != 3 or checked != (0, 3, 3)[boot - 1]:
        return None, f"boot {boot} left {files} files and checked {checked}"
    if generation <= last_generation if boot < 3 else generation != last_generation:
        return None, f"generation {generation} after {last_generation} on boot {boot}"
    if boot == 3 and (writes or flushes):
        return None, "the third boot wrote to the disk"
    if boot < 3 and (writes == 0 or flushes == 0):
        return None, f"boot {boot} changed the volume without writing and flushing"
    # IDENTIFY, then one command per block read, written and flushed.
    if commands != 1 + reads + writes + flushes:
        return None, f"{commands} commands for {reads} reads, {writes} writes and {flushes} flushes"
    if output.find("WOLFOS_BOOT_OK") < wolffs.start():
        return None, "WOLFOS_BOOT_OK missing after the proof"
    return generation, None


def check_image(image: bytes, files) -> str | None:
    if len(image) != IMAGE_BYTES:
        return f"image is {len(image)} bytes"
    if not (image[:len(MAGIC)] == MAGIC or image[SECTOR:SECTOR + len(MAGIC)] == MAGIC):
        return "no WolfFS superblock in the first two blocks"
    blocks = {image[at:at + SECTOR] for at in range(0, IMAGE_BYTES, SECTOR)}
    for name, bytes_, seed in files:
        data = contents(bytes_, seed)
        for at in range(0, bytes_, SECTOR):
            piece = data[at:at + SECTOR]
            if len(piece) == SECTOR:
                if piece not in blocks:
                    return f"{name}: block {at // SECTOR} is not on the disk"
            elif not any(block.startswith(piece) for block in blocks):
                return f"{name}: its last block is not on the disk"
    return None


def boot(iso: Path, disk: Path, serial: Path) -> tuple[str, int | None]:
    cmd = [
        "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2",
        "-vga", "std", "-cdrom", str(iso.resolve()), "-boot", "d",
        "-serial", f"file:{serial}", "-display", "none", "-no-reboot",
        "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        "-drive", f"file={disk},if=none,id=sata,format=raw",
        "-device", f"ide-hd,drive=sata,bus=ide.0,serial={SERIAL}",
    ]
    try:
        result = subprocess.run(cmd, capture_output=True, timeout=120, check=False)
    except subprocess.TimeoutExpired:
        return (serial.read_text(errors="replace") if serial.exists() else ""), None
    return (serial.read_text(errors="replace") if serial.exists() else ""), result.returncode


def run(iso: Path) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-ahci-wolffs-") as tmp:
        disk = Path(tmp) / "sata.img"
        disk.write_bytes(bytes(IMAGE_BYTES))
        generation, after_second = 0, b""
        for n in (1, 2, 3):
            serial = Path(tmp) / f"serial-{n}.log"
            output, code = boot(iso, disk, serial)
            print(output)
            generation, problem = check_boot(output, n, generation)
            if problem is None and code != 33:
                problem = f"QEMU exit {code}, expected 33"
            image = disk.read_bytes()
            if problem is None:
                problem = check_image(image, FIRST if n == 1 else SECOND)
            if problem is None and n == 3 and image != after_second:
                problem = "the third boot changed the image"
            if problem is not None:
                print(f"FAIL: boot {n}: {problem}")
                return False
            after_second = image
            print(f"PASS: boot {n}")
        print("PASS: WolfFS formatted, changed and remounted on a SATA disk through the native AHCI driver "
              "across three boots; the image holds every file, and the last boot wrote nothing")
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: ahci_wolffs_smoke.py ISO")
        return 2
    return 0 if run(Path(sys.argv[1])) else 1


if __name__ == "__main__":
    sys.exit(main())
