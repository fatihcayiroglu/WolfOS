#!/usr/bin/env python3
"""Require WolfOS's xHCI driver core to read and write a USB stick (ADR-0388).

QEMU gets one qemu-xhci controller with a usb-storage device, which QEMU
attaches at SuperSpeed to the first USB 3 root port, backed by a 1 MiB raw image whose first and last 512-byte
blocks hold tagged patterns and whose other bytes are 0xa5. The xhci-smoke
kernel brings the controller up as the xHCI proof does, addresses the
device and reads its descriptors; it must then find one Bulk-Only SCSI
interface, add its bulk IN and bulk OUT endpoints with Configure Endpoint,
set the configuration and, in command and status wrappers, get the unit
ready, read INQUIRY and READ CAPACITY (10), read the first and the last
block and match the patterns, write the second block and read it back.

After QEMU exits the validator reads the image itself: the second block
holds the kernel's pattern and nothing else changed. The expected INQUIRY
strings and geometry come from QEMU's scsi-disk model and the image, not
from anything the kernel prints.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from nvme_driver_smoke import pattern
from xhci_smoke import FORBIDDEN

BLOCK = 512
IMAGE_BYTES = 1 << 20
BLOCKS = IMAGE_BYTES // BLOCK
FILL = 0xA5
TAG_FIRST = b"WOLFOS-USB-HEAD."
TAG_LAST = b"WOLFOS-USB-TAIL."
TAG_WRITE = b"WOLFOS-USB-WROT."
# QEMU: usb-storage offers SuperSpeed, so `port=1` puts it on root hub port
# 1, the first USB 3 port; USB 3 ports 1-4 come first.
USB_PORT = 1
ROOT_PORT = 1
# TEST UNIT READY (with a REQUEST SENSE for each failed try), INQUIRY, READ
# CAPACITY, two reads, the write and its read back.
LATER_COMMANDS = 6

DEVICE = re.compile(
    r"(?m)^WOLFOS_XHCI_DEVICE port=([0-9]+) slot=([0-9]+) address=([0-9]+) slot_state=addressed ep0=running "
    r"speed=(\w+) .* if_class=(0x[0-9a-f]{2}) if_subclass=(0x[0-9a-f]{2}) if_protocol=(0x[0-9a-f]{2}) .*disabled=1\r?$"
)
STORAGE = re.compile(
    r'(?m)^WOLFOS_XHCI_STORAGE port=([0-9]+) slot=([0-9]+) protocol=bulk-only ep0_evaluated=([01]) dci_in=([0-9]+) dci_out=([0-9]+) '
    r'max_packet=([0-9]+) vendor="([^"]*)" product="([^"]*)" revision="([^"]*)" removable=([01]) '
    r"blocks=([0-9]+) block_bytes=([0-9]+) unit_ready_tries=([0-9]+) sense=(0x[0-9a-f]{2})/(0x[0-9a-f]{2})/(0x[0-9a-f]{2}) "
    r"read_first=1 read_last=1 write_lba=1 write_readback=1 commands=([0-9]+) in_ring_wraps=([0-9]+)\r?$"
)
OK = re.compile(
    r"(?m)^WOLFOS_XHCI_OK ports_connected=1 events=([0-9]+) stopped=1 registers_cleared=1 bus_master_left=0 "
    r"frames_returned=1 unmapped=1\r?$"
)


def block_pattern(tag: bytes, lba: int) -> bytes:
    return pattern(tag, lba)[:BLOCK]


def make_image() -> bytes:
    image = bytearray([FILL]) * IMAGE_BYTES
    image[:BLOCK] = block_pattern(TAG_FIRST, 0)
    image[-BLOCK:] = block_pattern(TAG_LAST, BLOCKS - 1)
    return bytes(image)


def one(regex, output, name):
    found = list(regex.finditer(output))
    if len(found) != 1:
        return None, f"want exactly one {name} line, found {len(found)}"
    return found[0], None


def check_evidence(output: str) -> str | None:
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    lines = {}
    for name, regex in (("DEVICE", DEVICE), ("STORAGE", STORAGE), ("OK", OK)):
        lines[name], problem = one(regex, output, name)
        if problem:
            return problem
    device, disk, ok = lines["DEVICE"], lines["STORAGE"], lines["OK"]
    if device.group(4) != "super":
        return f"the stick runs at {device.group(4)} speed, not SuperSpeed"
    if int(device.group(1)) != ROOT_PORT or (device.group(5), device.group(6), device.group(7)) != ("0x08", "0x06", "0x50"):
        return "the device is not a Bulk-Only SCSI mass storage interface on the stick's port"
    if (disk.group(1), disk.group(2)) != (device.group(1), device.group(2)):
        return "the storage line names another port or slot than the device"
    # A full-speed stick's endpoint 0 takes 64 bytes, not the default 8.
    if disk.group(3) != ("1" if device.group(4) == "full" else "0"):
        return f"ep0_evaluated={disk.group(3)} at {device.group(4)} speed"
    dci_in, dci_out = int(disk.group(4)), int(disk.group(5))
    if dci_in % 2 != 1 or dci_out % 2 != 0 or dci_in < 3 or dci_out < 2:
        return f"DCI {dci_in} is not an IN endpoint's or {dci_out} not an OUT endpoint's"
    if int(disk.group(6)) != {"super": 1024, "high": 512, "full": 64}[device.group(4)]:
        return f"bulk max packet {disk.group(6)} at {device.group(4)} speed"
    if (disk.group(7), disk.group(8)) != ("QEMU", "QEMU HARDDISK") or disk.group(10) != "0":
        return f"INQUIRY says {disk.group(7)!r} {disk.group(8)!r} removable={disk.group(10)}, not QEMU's fixed disk"
    if (int(disk.group(11)), int(disk.group(12))) != (BLOCKS, BLOCK):
        return f"READ CAPACITY says {disk.group(11)} blocks of {disk.group(12)}, the image has {BLOCKS} of {BLOCK}"
    tries = int(disk.group(13))
    if not 1 <= tries <= 3:
        return f"{tries} TEST UNIT READY tries"
    if tries == 1 and (disk.group(14), disk.group(15), disk.group(16)) != ("0x00", "0x00", "0x00"):
        return "sense data without a failed TEST UNIT READY"
    if int(disk.group(17)) != tries + (tries - 1) + LATER_COMMANDS:
        return f"{disk.group(17)} commands for {tries} TEST UNIT READY tries"
    if int(disk.group(18)) < 1:
        return "the bulk IN ring did not wrap through its Link TRB"
    order = [m.start() for m in (device, disk, ok)]
    if order != sorted(order) or output.find("WOLFOS_BOOT_OK") < order[-1]:
        return "lines out of order or WOLFOS_BOOT_OK missing after the proof"
    return None


def check_image(before: bytes, after: bytes) -> str | None:
    if len(after) != len(before):
        return f"image is {len(after)} bytes, was {len(before)}"
    if after[BLOCK:2 * BLOCK] != block_pattern(TAG_WRITE, 1):
        return "the second block does not hold the kernel's pattern"
    if after[:BLOCK] != before[:BLOCK] or after[2 * BLOCK:] != before[2 * BLOCK:]:
        return "bytes outside the written block changed"
    return None


def run(iso: Path) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-usb-storage-") as tmp:
        serial = Path(tmp) / "serial.log"
        disk = Path(tmp) / "stick.img"
        before = make_image()
        disk.write_bytes(before)
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2",
            "-vga", "std", "-cdrom", str(iso.resolve()), "-boot", "d",
            "-serial", f"file:{serial}", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "-device", "qemu-xhci,id=xhci",
            "-drive", f"file={disk},if=none,id=stick,format=raw",
            "-device", f"usb-storage,bus=xhci.0,port={USB_PORT},drive=stick",
        ]
        try:
            result = subprocess.run(cmd, capture_output=True, timeout=120, check=False)
        except subprocess.TimeoutExpired:
            print("FAIL: USB storage smoke timed out")
            if serial.exists():
                print(serial.read_text(errors="replace"))
            return False
        output = serial.read_text(errors="replace") if serial.exists() else ""
        print(output)
        problem = check_evidence(output)
        if problem is None and result.returncode != 33:
            problem = f"QEMU exit {result.returncode}, expected 33"
        if problem is None:
            problem = check_image(before, disk.read_bytes())
        if problem is not None:
            print(f"FAIL: {problem}")
            print(result.stderr.decode(errors="replace"))
            return False
        print("PASS: the xHCI driver configured QEMU's USB stick's bulk endpoints, read its INQUIRY and capacity, "
              "read its first and last blocks and wrote a block the host then found in the image")
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: xhci_storage_smoke.py ISO")
        return 2
    return 0 if run(Path(sys.argv[1])) else 1


if __name__ == "__main__":
    sys.exit(main())
