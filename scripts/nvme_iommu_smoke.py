#!/usr/bin/env python3
"""Require WolfOS's NVMe driver core to work behind an Intel VT-d domain.

The validator attaches the same 1 MiB patterned image as nvme_driver_smoke.py
to QEMU's NVMe controller, adds QEMU's emulated Intel IOMMU, and boots the
nvme-iommu-smoke kernel. With translation on, the kernel maps each of the
driver's eight frames at its own I/O virtual address above 256 GiB with the
least access its role needs, and runs the whole driver proof on those
addresses with no fault recorded. On the live queue it then aims a read at
the physical address of a canary frame the domain does not map, and at the
address of a read buffer it has just revoked: both must be refused by the
remapping unit with the NVMe source-id, that address and a write reason,
and neither frame may change. Everything is shut down and returned.

After QEMU exits the validator checks the image itself: the written page
holds the kernel's pattern and nothing else changed.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from nvme_driver_smoke import IMAGE_BYTES, PAGE, SERIAL, check_image, make_image

BLOCK_BYTES = 512
RAM_BYTES = 512 << 20
IOVA_BASE = 0x40_0000_0000
FRAMES = 8
DATA_B = 6
ADMIN_COMMANDS = 6
# The polled proof's 45 commands, then the read at the canary, the read
# showing the controller still works and the read at the revoked address.
IO_COMMANDS = 45 + 3
RING_ENTRIES = 16
REASON_WRITE = 5
STATUS_LBA_OUT_OF_RANGE = 0x80

FORBIDDEN = (
    "WOLFOS_NVME_IOMMU_ERROR",
    "WOLFOS_NVME_IOMMU_TEST_FAILED",
    "WOLFOS_NVME_IOMMU_FAULT_MISMATCH",
    "WOLFOS_SMP_TEST_FAILED",
    "WOLFOS_ACPI_TOPOLOGY_TEST_FAILED",
    "WOLFOS_EXCEPTION_DE",
    "WOLFOS_EXCEPTION_UD",
    "WOLFOS_EXCEPTION_DF",
    "WOLFOS_EXCEPTION_GP",
    "WOLFOS_EXCEPTION_PF",
    "WOLFOS_PANIC",
)
BEGIN = re.compile(
    r"(?m)^WOLFOS_NVME_IOMMU_BEGIN bdf=00:([0-9a-f]{2})\.([0-7]) unit=(0x[0-9a-f]+) "
    r"version=(0x[0-9a-f]+) cap=(0x[0-9a-f]+) ecap=(0x[0-9a-f]+) mgaw=([0-9]+) "
    r"scope=(device|include_all) domain=1 iova_base=(0x[0-9a-f]+) "
    r"other_bus_masters_stopped=([0-9]+) fault_records=([0-9]+)\r?$"
)
DRIVER = re.compile(
    r'(?m)^WOLFOS_NVME_IOMMU_DRIVER_OK version=(0x[0-9a-f]{8}) serial="([^"]*)" '
    r"blocks=([0-9]+) block_bytes=([0-9]+) tail_lba=([0-9]+) write_lba=([0-9]+) "
    r"out_of_range_status=(0x[0-9a-f]+) io_wraps=([0-9]+) admin_commands=([0-9]+) "
    r"io_commands=([0-9]+) shutdown=1 controller_was_enabled=([01]) mapped=([0-9]+) "
    r"read_only=([0-9]+) write_only=([0-9]+) read_write=([0-9]+) faults_during_io=0\r?$"
)
OK = re.compile(
    r"(?m)^WOLFOS_NVME_IOMMU_OK bdf=00:([0-9a-f]{2})\.([0-7]) sid=(0x[0-9a-f]{4}) "
    r"canary=(0x[0-9a-f]+) bypass_fault=1 bypass_reason=([0-9]+) bypass_status=(0x[0-9a-f]+) "
    r"bypass_overflow=([01]) canary_intact=1 read_after_fault=1 revoked_iova=(0x[0-9a-f]+) "
    r"revoke_fault=1 revoke_status=(0x[0-9a-f]+) revoke_overflow=([01]) "
    r"revoked_frame_intact=1 faults_after_shutdown=0 mappings_revoked=([0-9]+) te=0 "
    r"bus_master_left=0 frames_returned=1 tables_returned=1 unmapped=1\r?$"
)

# Binding-gate evidence read back from the unit and the tables it walks, in
# the order: remapping table, unit translating, interrupt remapping, group
# isolated, domain attached, mappings validated. While translating with
# interrupt remapping off, that must be the one property missing; with
# interrupt remapping on as well (an empty table) every property must hold
# and the gate must permit DMA. Remapping stays on through the I/O run.
# Every invalidation goes through the sealed producers (ADR-0200). Each of
# the eight frames is published through the register producer before
# interrupt remapping exists (translation goes on with the first), so eight
# register IOTLB invalidations and none queued then. Remapping then comes on
# with one global interrupt-entry invalidation, which turns queued
# invalidation on; from there every revocation is queued: the second read
# buffer mid-run, then the other seven. Turning remapping off drains the
# queue with a wait descriptor, not a second interrupt-entry invalidation.
# Afterwards the root table may still be latched but nothing else may hold.
ISOLATION = re.compile(
    r"(?m)^WOLFOS_NVME_IOMMU_ISOLATION bdf=00:([0-9a-f]{2})\.([0-7]) before=000000 "
    r"live=110111 live_permits=0 live_missing=interrupt_remapping_enabled "
    r"gate=111111 gate_permits=1 gate_missing=none remapping_through_io=1 "
    r"iotlb_queued=8 iotlb_register=8 iec_queued=1 remapping_off=1 "
    r"iqa_latched=[01] after=[01]00000 after_permits=0\r?$"
)

def one(regex: re.Pattern, output: str, name: str):
    found = list(regex.finditer(output))
    if len(found) != 1:
        return None, f"want exactly one {name} line, found {len(found)}"
    return found[0], None


def check_driver(driver: re.Match) -> str | None:
    """The NVMe driver proof's own line, whatever unit translates it."""
    if driver.group(2) != SERIAL:
        return f"identify serial {driver.group(2)!r}, want {SERIAL!r}"
    blocks, block_bytes = int(driver.group(3)), int(driver.group(4))
    if (blocks, block_bytes) != (IMAGE_BYTES // BLOCK_BYTES, BLOCK_BYTES):
        return f"namespace {blocks} x {block_bytes}, want the 1 MiB image in 512-byte blocks"
    per_page = PAGE // block_bytes
    if int(driver.group(5)) != blocks - per_page or int(driver.group(6)) != per_page:
        return "tail or write LBA does not match the namespace"
    if int(driver.group(7), 16) != STATUS_LBA_OUT_OF_RANGE:
        return f"out-of-range read status {driver.group(7)}, want LBA Out of Range"
    admin, io = int(driver.group(9)), int(driver.group(10))
    if (admin, io) != (ADMIN_COMMANDS, IO_COMMANDS):
        return f"{admin} admin and {io} I/O commands, want {ADMIN_COMMANDS} and {IO_COMMANDS}"
    if int(driver.group(8)) != io // RING_ENTRIES:
        return f"io_wraps={driver.group(8)}, want {io // RING_ENTRIES}"
    mapped, read_only, write_only, read_write = (int(driver.group(i)) for i in (12, 13, 14, 15))
    if (mapped, read_only, write_only, read_write) != (FRAMES, 2, 5, 1):
        return "want 8 frames: two submission queues read-only, five write-only, one both"
    return None


def check_evidence(output: str) -> str | None:
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    begin, problem = one(BEGIN, output, "BEGIN")
    if problem:
        return problem
    driver, problem = one(DRIVER, output, "DRIVER_OK")
    if problem:
        return problem
    ok, problem = one(OK, output, "OK")
    if problem:
        return problem
    isolation, problem = one(ISOLATION, output, "ISOLATION")
    if problem:
        return problem
    if begin.group(1, 2) != ok.group(1, 2) or isolation.group(1, 2) != ok.group(1, 2):
        return "BEGIN, OK and ISOLATION name different functions"
    if int(begin.group(7)) < 48:
        return "the unit must translate 48-bit addresses"
    if int(begin.group(9), 16) != IOVA_BASE:
        return f"I/O addresses start at {begin.group(9)}, want {IOVA_BASE:#x}"
    if int(begin.group(11)) < 1:
        return "the unit reports no fault-recording registers"
    device, function = int(ok.group(1), 16), int(ok.group(2))
    if int(ok.group(3), 16) != (device << 3) | function:
        return f"source-id {ok.group(3)} is not bus 0 function {device:02x}.{function}"

    problem = check_driver(driver)
    if problem:
        return problem

    canary = int(ok.group(4), 16)
    if not 0 < canary < RAM_BYTES or canary % PAGE:
        return f"canary {canary:#x} is not a page of the guest's RAM"
    if int(ok.group(5)) != REASON_WRITE:
        return f"bypass fault reason {ok.group(5)}, want {REASON_WRITE} (write denied)"
    if int(ok.group(8), 16) != IOVA_BASE + DATA_B * PAGE:
        return f"revoked address {ok.group(8)}, want the second read buffer's"
    if int(ok.group(11)) != FRAMES:
        return f"{ok.group(11)} mappings revoked at the end, want {FRAMES}"

    order = [m.start() for m in (begin, driver, ok, isolation)]
    boot = output.find("WOLFOS_BOOT_OK")
    if order != sorted(order) or boot < order[-1]:
        return "lines out of order or WOLFOS_BOOT_OK missing after the proof"
    return None


def run(iso: Path) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-nvme-iommu-") as tmp:
        serial = Path(tmp) / "serial.log"
        disk = Path(tmp) / "nvme.img"
        before = make_image()
        disk.write_bytes(before)
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-nodefaults", "-m", "512M", "-smp", "2",
            # The remapping unit must exist before the devices it translates.
            "-device", "intel-iommu,aw-bits=48,intremap=on,caching-mode=on",
            "-vga", "std", "-cdrom", str(iso.resolve()), "-boot", "d",
            "-serial", f"file:{serial}", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "-drive", f"file={disk},if=none,id=nvm,format=raw",
            "-device", f"nvme,serial={SERIAL},drive=nvm",
        ]
        try:
            result = subprocess.run(cmd, capture_output=True, timeout=120, check=False)
        except subprocess.TimeoutExpired:
            print("FAIL: NVMe IOMMU smoke timed out")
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
            write_lba = int(DRIVER.search(output).group(6))
            problem = check_image(before, disk.read_bytes(), write_lba, BLOCK_BYTES)
        if problem is not None:
            print(f"FAIL: {problem}")
            print(result.stderr.decode(errors="replace"))
            return False
        print(
            "PASS: the NVMe driver ran entirely on translated addresses with least-privilege "
            "mappings and no fault; a read aimed at unmapped physical RAM and a read at a "
            "revoked buffer were both refused by the VT-d unit with the controller's source-id, "
            "leaving both frames untouched; the host found the written page in the image"
        )
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: nvme_iommu_smoke.py ISO")
        return 2
    return 0 if run(Path(sys.argv[1])) else 1


if __name__ == "__main__":
    sys.exit(main())
