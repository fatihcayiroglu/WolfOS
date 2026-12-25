#!/usr/bin/env python3
"""Require WolfOS's native AHCI driver core to drive QEMU's ICH9 AHCI (ADR-0384).

The validator writes a 1 MiB raw disk image whose first and last 4 KiB hold
tagged patterns and whose other bytes are 0xa5, attaches it to port 0 of
the q35 machine's built-in AHCI controller as a SATA disk, and boots the
ahci-driver-smoke kernel from the CD-ROM, which sits on another port of the
same controller. The kernel must reset the HBA, find the one SATA disk by
link state and signature, identify it, read both patterned pages, write a
pattern to the second page, flush and read it back, complete four reads
issued in four slots at once, have a read past the end refused by the
device with no data moved, recover the port, use every command slot it set
up twice over, stop the port and give back its frames and mapping.

After QEMU exits the validator reads the image itself: the second page must
hold the kernel's pattern and every other byte must be unchanged. That check
does not depend on anything the kernel printed.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from nvme_driver_smoke import pattern

PAGE = 4096
SECTOR = 512
IMAGE_BYTES = 1 << 20
SECTORS = IMAGE_BYTES // SECTOR
FILL = 0xA5
SERIAL = "wolfos-ahci0"
TAG_FIRST = b"WOLFOS-AHCI-HEAD"
TAG_LAST = b"WOLFOS-AHCI-TAIL"
TAG_WRITE = b"WOLFOS-AHCI-WROT"
BATCH = 4
# Tables for at most 16 slots fit in the driver's one table frame.
SLOTS_SET_UP = 16
SLOT_READS = 2 * SLOTS_SET_UP + 3
# identify, first, last, write, flush, readback, the batch, the refused
# read, then the slot reads.
COMMANDS = 6 + BATCH + 1 + SLOT_READS
STS_ERR = 0x01

FORBIDDEN = (
    "WOLFOS_AHCI_ERROR",
    "WOLFOS_AHCI_TEST_FAILED",
    "WOLFOS_SMP_TEST_FAILED",
    # Every exception except the deliberate boot-time int3 (#BP) self-test.
    "WOLFOS_EXCEPTION_DE",
    "WOLFOS_EXCEPTION_UD",
    "WOLFOS_EXCEPTION_DF",
    "WOLFOS_EXCEPTION_GP",
    "WOLFOS_EXCEPTION_PF",
    "WOLFOS_PANIC",
)
BEGIN = re.compile(
    r"(?m)^WOLFOS_AHCI_BEGIN bdf=00:([0-9a-f]{2})\.([0-7]) vendor=(0x[0-9a-f]{4}) "
    r"device=(0x[0-9a-f]{4}) abar=(0x[0-9a-f]+) bus_master_was_on=([01])\r?$"
)
HBA = re.compile(
    r"(?m)^WOLFOS_AHCI_HBA version=(0x[0-9a-f]{8}) ports=([0-9]+) slots=([0-9]+) s64a=([01]) "
    r"implemented=(0x[0-9a-f]+) disk_port=([0-9]+) atapi_ports=([0-9]+)\r?$"
)
IDENTIFY = re.compile(
    r'(?m)^WOLFOS_AHCI_IDENTIFY serial="([^"]*)" model="([^"]*)" firmware="([^"]*)" '
    r"sectors=([0-9]+) sector_bytes=([0-9]+)\r?$"
)
OK = re.compile(
    r"(?m)^WOLFOS_AHCI_OK hba_reset=1 read_first=1 read_last=1 tail_lba=([0-9]+) "
    r"write_lba=([0-9]+) flush=1 write_readback=1 batch_depth=([0-9]+) "
    r"out_of_range_status=(0x[0-9a-f]{2}) out_of_range_error=(0x[0-9a-f]{2}) out_of_range_dma=0 "
    r"recovered=1 slot_reads=([0-9]+) slots_used=([0-9]+) commands=([0-9]+) stopped=1 "
    r"bus_master_left=0 frames_returned=1 unmapped=1\r?$"
)


def make_image() -> bytes:
    image = bytearray([FILL]) * IMAGE_BYTES
    tail_lba = SECTORS - PAGE // SECTOR
    image[:PAGE] = pattern(TAG_FIRST, 0)
    image[IMAGE_BYTES - PAGE:] = pattern(TAG_LAST, tail_lba)
    return bytes(image)


def one(regex: re.Pattern, output: str, name: str):
    found = list(regex.finditer(output))
    if len(found) != 1:
        return None, f"want exactly one {name} line, found {len(found)}"
    return found[0], None


def check_evidence(output: str) -> str | None:
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    lines = {}
    for name, regex in (("BEGIN", BEGIN), ("HBA", HBA), ("IDENTIFY", IDENTIFY), ("OK", OK)):
        lines[name], problem = one(regex, output, name)
        if problem:
            return problem
    begin, hba, identify, ok = lines["BEGIN"], lines["HBA"], lines["IDENTIFY"], lines["OK"]
    if (begin.group(1), begin.group(2)) != ("1f", "2"):
        return "the AHCI function is not at 00:1f.2, where q35 puts its ICH9 AHCI"
    if (begin.group(3), begin.group(4)) != ("0x8086", "0x2922"):
        return "the function is not QEMU's ICH9 AHCI (8086:2922)"
    abar = int(begin.group(5), 16)
    if abar == 0 or abar % PAGE:
        return "ABAR is not an assigned page-aligned address"
    if int(hba.group(1), 16) < 0x0001_0000:
        return "HBA reports an AHCI version before 1.0"
    ports, slots = int(hba.group(2)), int(hba.group(3))
    implemented = int(hba.group(5), 16)
    if ports != 6 or implemented != 0x3F:
        return f"{ports} ports, implemented {implemented:#x}; ICH9 has six"
    if slots != 32:
        return f"{slots} command slots, want 32"
    if (hba.group(6), hba.group(7)) != ("0", "1"):
        return "the disk is not alone on port 0 beside the one CD-ROM"
    if identify.group(1) != SERIAL:
        return f"serial {identify.group(1)!r}, want {SERIAL!r} from the QEMU command line"
    if identify.group(2) != "QEMU HARDDISK":
        return f"model {identify.group(2)!r} is not QEMU's SATA disk"
    if int(identify.group(4)) != SECTORS or int(identify.group(5)) != SECTOR:
        return f"disk reports {identify.group(4)} sectors of {identify.group(5)} bytes"
    tail_lba, write_lba = int(ok.group(1)), int(ok.group(2))
    if tail_lba != SECTORS - PAGE // SECTOR or write_lba != PAGE // SECTOR:
        return f"tail_lba={tail_lba} write_lba={write_lba} do not match the disk"
    if int(ok.group(3)) != BATCH:
        return f"batch depth {ok.group(3)}, want {BATCH}"
    status, error = int(ok.group(4), 16), int(ok.group(5), 16)
    if not status & STS_ERR or error == 0:
        return f"the read past the end was not refused by the device (status {status:#x}, error {error:#x})"
    if int(ok.group(6)) != SLOT_READS or int(ok.group(7)) != SLOTS_SET_UP:
        return f"{ok.group(6)} slot reads over {ok.group(7)} slots, want {SLOT_READS} over {SLOTS_SET_UP}"
    if int(ok.group(8)) != COMMANDS:
        return f"{ok.group(8)} commands, want {COMMANDS}"
    order = [m.start() for m in (begin, hba, identify, ok)]
    boot = output.find("WOLFOS_BOOT_OK")
    if order[0] > min(order[1:]) or boot < max(order):
        return "lines out of order or WOLFOS_BOOT_OK missing after the proof"
    return None


def check_image(before: bytes, after: bytes, write_lba: int) -> str | None:
    if len(after) != len(before):
        return f"image is {len(after)} bytes, was {len(before)}"
    start = write_lba * SECTOR
    if after[start:start + PAGE] != pattern(TAG_WRITE, write_lba):
        return "the written page in the image does not hold the kernel's pattern"
    if after[:start] != before[:start] or after[start + PAGE:] != before[start + PAGE:]:
        return "bytes outside the written page changed"
    return None


def run(iso: Path) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-ahci-") as tmp:
        serial = Path(tmp) / "serial.log"
        disk = Path(tmp) / "sata.img"
        before = make_image()
        disk.write_bytes(before)
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2",
            "-vga", "std", "-cdrom", str(iso.resolve()), "-boot", "d",
            "-serial", f"file:{serial}", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "-drive", f"file={disk},if=none,id=sata,format=raw",
            "-device", f"ide-hd,drive=sata,bus=ide.0,serial={SERIAL}",
        ]
        try:
            result = subprocess.run(cmd, capture_output=True, timeout=90, check=False)
        except subprocess.TimeoutExpired:
            print("FAIL: AHCI driver smoke timed out")
            if serial.exists():
                print(serial.read_text(errors="replace"))
            return False
        except FileNotFoundError:
            print("FAIL: qemu-system-x86_64 missing")
            return False
        output = serial.read_text(errors="replace") if serial.exists() else ""
        print(output)
        problem = check_evidence(output)
        if problem is None and result.returncode != 33:
            problem = f"QEMU exit {result.returncode}, expected 33"
        if problem is None:
            problem = check_image(before, disk.read_bytes(), int(OK.search(output).group(2)))
        if problem is not None:
            print(f"FAIL: {problem}")
            print(result.stderr.decode(errors="replace"))
            return False
        print(
            "PASS: native AHCI driver reset QEMU's ICH9 AHCI, found the SATA disk beside the CD-ROM, "
            "read its first and last pages, wrote and flushed a page the host then found in the image, "
            "completed 4 reads issued at once, had a read past the end refused with no DMA, recovered "
            "the port and used all 16 slots twice"
        )
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: ahci_driver_smoke.py ISO")
        return 2
    return 0 if run(Path(sys.argv[1])) else 1


if __name__ == "__main__":
    sys.exit(main())
