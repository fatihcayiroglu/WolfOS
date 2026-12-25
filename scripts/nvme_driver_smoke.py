#!/usr/bin/env python3
"""Require WolfOS's native NVMe driver core to drive QEMU's NVMe controller.

The validator writes a 1 MiB raw disk image whose first and last 4 KiB pages
hold tagged patterns and whose other bytes are 0xa5, attaches it to QEMU as
an NVMe namespace, and boots the nvme-driver-smoke kernel. The kernel must
reset and enable the controller, identify it and namespace 1, create a
polled I/O queue pair, read both patterned pages, write a pattern to the
second page, flush and read it back, complete a four-command batch, have a
read past the namespace refused as LBA Out of Range with no data moved, wrap
the I/O completion ring twice, delete the queues, shut the controller down
and give back its frames and mappings.

After QEMU exits the validator reads the image itself: the second page must
hold the kernel's pattern and every other byte must be unchanged. That
check does not depend on anything the kernel printed.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile

PAGE = 4096
IMAGE_BYTES = 1 << 20
FILL = 0xA5
SERIAL = "wolfos-nvme0"
TAG_FIRST = b"WOLFOS-NVME-HEAD"
TAG_LAST = b"WOLFOS-NVME-TAIL"
TAG_WRITE = b"WOLFOS-NVME-WROT"
BATCH = 4
RING_READS = 35
STATUS_LBA_OUT_OF_RANGE = 0x80

FORBIDDEN = (
    "WOLFOS_NVME_ERROR",
    "WOLFOS_NVME_TEST_FAILED",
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
    r"(?m)^WOLFOS_NVME_BEGIN bdf=00:([0-9a-f]{2})\.([0-7]) vendor=(0x[0-9a-f]{4}) "
    r"device=(0x[0-9a-f]{4}) bar0=(0x[0-9a-f]+) bus_master_was_on=([01])\r?$"
)
IDENTIFY = re.compile(
    r'(?m)^WOLFOS_NVME_IDENTIFY version=(0x[0-9a-f]{8}) pci_vendor=(0x[0-9a-f]{4}) '
    r'subsystem_vendor=(0x[0-9a-f]{4}) serial="([^"]*)" model="([^"]*)" '
    r'firmware="([^"]*)" namespaces=([0-9]+) mdts=([0-9]+)\r?$'
)
NAMESPACE = re.compile(
    r"(?m)^WOLFOS_NVME_NAMESPACE nsid=1 blocks=([0-9]+) block_bytes=([0-9]+) "
    r"blocks_per_page=([0-9]+)\r?$"
)
OK = re.compile(
    r"(?m)^WOLFOS_NVME_OK controller_was_enabled=([01]) read_first=1 read_last=1 "
    r"tail_lba=([0-9]+) write_lba=([0-9]+) flush=1 write_readback=1 batch_depth=([0-9]+) "
    r"out_of_range_status=(0x[0-9a-f]+) out_of_range_dma=0 ring_reads=([0-9]+) "
    r"io_wraps=([0-9]+) admin_commands=([0-9]+) io_commands=([0-9]+) shutdown=1 "
    r"disabled=1 bus_master_left=0 frames_returned=1 unmapped=1\r?$"
)


def pattern(tag: bytes, seed: int) -> bytes:
    """Same stream as wolfos_model::disk_pattern::fill."""
    out = bytearray(tag) + seed.to_bytes(8, "little")
    state = ((seed * 0x9E3779B9) & 0xFFFFFFFF) ^ 0x7F4A7C15
    state = state or 1
    while len(out) < PAGE:
        state ^= (state << 13) & 0xFFFFFFFF
        state ^= state >> 17
        state ^= (state << 5) & 0xFFFFFFFF
        out.append(state & 0xFF)
    return bytes(out)


def make_image(block_bytes: int = 512) -> bytes:
    blocks_per_page = PAGE // block_bytes
    image = bytearray([FILL]) * IMAGE_BYTES
    tail_lba = IMAGE_BYTES // block_bytes - blocks_per_page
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
    begin, problem = one(BEGIN, output, "BEGIN")
    if problem:
        return problem
    identify, problem = one(IDENTIFY, output, "IDENTIFY")
    if problem:
        return problem
    namespace, problem = one(NAMESPACE, output, "NAMESPACE")
    if problem:
        return problem
    ok, problem = one(OK, output, "OK")
    if problem:
        return problem
    if (begin.group(3), begin.group(4)) != ("0x1b36", "0x0010"):
        return "the function is not QEMU's NVMe controller (1b36:0010)"
    bar0 = int(begin.group(5), 16)
    if bar0 == 0 or bar0 % PAGE:
        return "BAR0 is not an assigned page-aligned address"
    if identify.group(2) != "0x1b36":
        return "Identify Controller reports another PCI vendor"
    if identify.group(4) != SERIAL:
        return f"serial {identify.group(4)!r}, want {SERIAL!r} from the QEMU command line"
    if not identify.group(5).startswith("QEMU NVMe"):
        return f"model {identify.group(5)!r} is not QEMU's NVMe controller"
    if int(identify.group(1), 16) < 0x0001_0000:
        return "controller reports an NVMe version before 1.0"
    if int(identify.group(7)) < 1:
        return "controller reports no namespaces"
    blocks, block_bytes, per_page = (int(namespace.group(i)) for i in (1, 2, 3))
    if block_bytes not in (512, 1024, 2048, 4096) or per_page * block_bytes != PAGE:
        return f"block size {block_bytes} with {per_page} blocks per page"
    if blocks * block_bytes != IMAGE_BYTES:
        return f"namespace holds {blocks * block_bytes} bytes, the image {IMAGE_BYTES}"
    tail_lba, write_lba = int(ok.group(2)), int(ok.group(3))
    if tail_lba != blocks - per_page or write_lba != per_page:
        return f"tail_lba={tail_lba} write_lba={write_lba} do not match the namespace"
    if int(ok.group(4)) != BATCH:
        return f"batch depth {ok.group(4)}, want {BATCH}"
    if int(ok.group(5), 16) != STATUS_LBA_OUT_OF_RANGE:
        return f"out-of-range status {ok.group(5)}, want 0x80 (LBA Out of Range)"
    if int(ok.group(6)) != RING_READS or int(ok.group(7)) < 2:
        return "the I/O completion ring did not wrap twice"
    # identify x2, create x2, delete x2.
    if int(ok.group(8)) != 6:
        return f"{ok.group(8)} admin commands, want 6"
    # first, last, write, flush, readback, batch of 4, out of range, ring.
    want_io = 5 + BATCH + 1 + RING_READS
    if int(ok.group(9)) != want_io:
        return f"{ok.group(9)} I/O commands, want {want_io}"
    order = [m.start() for m in (begin, identify, namespace, ok)]
    boot = output.find("WOLFOS_BOOT_OK")
    if order != sorted(order) or boot < order[-1]:
        return "lines out of order or WOLFOS_BOOT_OK missing after the proof"
    return None


def check_image(before: bytes, after: bytes, write_lba: int, block_bytes: int) -> str | None:
    if len(after) != len(before):
        return f"image is {len(after)} bytes, was {len(before)}"
    start = write_lba * block_bytes
    if after[start:start + PAGE] != pattern(TAG_WRITE, write_lba):
        return "the written page in the image does not hold the kernel's pattern"
    if after[:start] != before[:start] or after[start + PAGE:] != before[start + PAGE:]:
        return "bytes outside the written page changed"
    return None


def run(iso: Path) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-nvme-") as tmp:
        serial = Path(tmp) / "serial.log"
        disk = Path(tmp) / "nvme.img"
        before = make_image()
        disk.write_bytes(before)
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2",
            "-vga", "std", "-cdrom", str(iso.resolve()), "-boot", "d",
            "-serial", f"file:{serial}", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "-drive", f"file={disk},if=none,id=nvm,format=raw",
            "-device", f"nvme,serial={SERIAL},drive=nvm",
        ]
        try:
            result = subprocess.run(cmd, capture_output=True, timeout=90, check=False)
        except subprocess.TimeoutExpired:
            print("FAIL: NVMe driver smoke timed out")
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
            ok = OK.search(output)
            namespace = NAMESPACE.search(output)
            problem = check_image(before, disk.read_bytes(), int(ok.group(3)), int(namespace.group(2)))
        if problem is not None:
            print(f"FAIL: {problem}")
            print(result.stderr.decode(errors="replace"))
            return False
        print(
            "PASS: native NVMe driver reset and enabled QEMU's controller, read the first and "
            "last namespace pages, wrote and flushed a page the host then found in the image, "
            "completed a 4-command batch, had an out-of-range read refused with no DMA, wrapped "
            "the I/O ring twice and shut the controller down"
        )
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: nvme_driver_smoke.py ISO")
        return 2
    return 0 if run(Path(sys.argv[1])) else 1


if __name__ == "__main__":
    sys.exit(main())
