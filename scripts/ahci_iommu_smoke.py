#!/usr/bin/env python3
"""Require WolfOS's AHCI driver core to work behind an Intel VT-d domain (ADR-0395).

The validator attaches the same 1 MiB patterned SATA image as
ahci_driver_smoke.py to port 0 of q35's ICH9 AHCI, adds QEMU's emulated
Intel IOMMU, and boots the ahci-iommu-smoke kernel. Through the VT-d proof
it shares with the NVMe driver, the kernel maps each of the driver's six
frames at its own I/O virtual address above 256 GiB with the least access
its role needs, brings interrupt remapping and translation up through the
sealed producers, and runs the whole AHCI driver proof on those addresses
with no fault recorded. On the started port it then aims a read at the
physical address of a canary frame the domain does not map, and at the
address of a buffer it has just revoked: both must be refused by the
remapping unit with the AHCI function's source-id, that address and a write
reason, and neither frame may change. Everything is shut down and returned.

After QEMU exits the validator checks the image itself: the written page
holds the kernel's pattern and nothing else changed.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from ahci_driver_smoke import BATCH, COMMANDS, SECTOR, SECTORS, SERIAL, SLOT_READS, SLOTS_SET_UP, STS_ERR, check_image, make_image

PAGE = 4096
RAM_BYTES = 512 << 20
IOVA_BASE = 0x40_0000_0000
FRAMES = 6
DATA_B = 4
# The driver proof's commands, then the read at the canary, the read showing
# the port still works and the read at the revoked address.
IOMMU_COMMANDS = COMMANDS + 3
REASON_WRITE = 5
# q35 puts its ICH9 AHCI at 00:1f.2.
AHCI_SOURCE_ID = (0x1F << 3) | 2

FORBIDDEN = (
    "WOLFOS_AHCI_IOMMU_ERROR",
    "WOLFOS_AHCI_IOMMU_TEST_FAILED",
    "WOLFOS_AHCI_IOMMU_FAULT_MISMATCH",
    "WOLFOS_AHCI_COMMAND_REFUSED",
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
    r"(?m)^WOLFOS_AHCI_IOMMU_BEGIN bdf=00:1f\.2 unit=(0x[0-9a-f]+) "
    r"version=(0x[0-9a-f]+) cap=(0x[0-9a-f]+) ecap=(0x[0-9a-f]+) mgaw=([0-9]+) "
    r"scope=(device|include_all) domain=1 iova_base=(0x[0-9a-f]+) "
    r"other_bus_masters_stopped=([0-9]+) fault_records=([0-9]+)\r?$"
)
DRIVER = re.compile(
    r'(?m)^WOLFOS_AHCI_IOMMU_DRIVER_OK version=(0x[0-9a-f]{8}) serial="([^"]*)" sectors=([0-9]+) '
    r"s64a=1 disk_port=0 implemented=0x3f atapi_ports=1 tail_lba=([0-9]+) write_lba=([0-9]+) "
    r"flush=1 write_readback=1 batch_depth=([0-9]+) out_of_range_status=(0x[0-9a-f]{2}) "
    r"out_of_range_error=(0x[0-9a-f]{2}) recovered=1 slot_reads=([0-9]+) slots_used=([0-9]+) "
    r"commands=([0-9]+) stopped=1 ahci_mode_was_on=[01] mapped=([0-9]+) read_only=([0-9]+) "
    r"write_only=([0-9]+) read_write=([0-9]+) faults_during_io=0\r?$"
)
OK = re.compile(
    r"(?m)^WOLFOS_AHCI_IOMMU_OK bdf=00:1f\.2 sid=(0x[0-9a-f]{4}) "
    r"canary=(0x[0-9a-f]+) bypass_fault=1 bypass_reason=([0-9]+) bypass_status=0x0 "
    r"bypass_overflow=([01]) canary_intact=1 read_after_fault=1 revoked_iova=(0x[0-9a-f]+) "
    r"revoke_fault=1 revoke_status=0x0 revoke_overflow=([01]) "
    r"revoked_frame_intact=1 faults_after_shutdown=0 mappings_revoked=([0-9]+) te=0 "
    r"bus_master_left=0 frames_returned=1 tables_returned=1 unmapped=1\r?$"
)
# The binding gate, as for NVMe (nvme_iommu_smoke.py): interrupt remapping
# the one property missing while translating before it is on, every property
# at the gate. Each of the six frames is published through the register
# producer before remapping exists; every revocation afterwards is queued.
ISOLATION = re.compile(
    r"(?m)^WOLFOS_AHCI_IOMMU_ISOLATION bdf=00:1f\.2 before=000000 "
    r"live=110111 live_permits=0 live_missing=interrupt_remapping_enabled "
    r"gate=111111 gate_permits=1 gate_missing=none remapping_through_io=1 "
    r"iotlb_queued=6 iotlb_register=6 iec_queued=1 remapping_off=1 "
    r"iqa_latched=[01] after=[01]00000 after_permits=0\r?$"
)


def one(regex: re.Pattern, output: str, name: str):
    found = list(regex.finditer(output))
    if len(found) != 1:
        return None, f"want exactly one {name} line, found {len(found)}"
    return found[0], None


def check_driver(driver: re.Match) -> str | None:
    """The AHCI driver proof's own line, whatever unit translates it."""
    if driver.group(2) != SERIAL:
        return f"identify serial {driver.group(2)!r}, want {SERIAL!r}"
    if int(driver.group(3)) != SECTORS:
        return f"disk reports {driver.group(3)} sectors, want {SECTORS}"
    per_page = PAGE // SECTOR
    if int(driver.group(4)) != SECTORS - per_page or int(driver.group(5)) != per_page:
        return "tail or write LBA does not match the disk"
    if int(driver.group(6)) != BATCH:
        return f"batch depth {driver.group(6)}, want {BATCH}"
    status, error = int(driver.group(7), 16), int(driver.group(8), 16)
    if not status & STS_ERR or error == 0:
        return f"the read past the end was not refused by the device (status {status:#x}, error {error:#x})"
    if int(driver.group(9)) != SLOT_READS or int(driver.group(10)) != SLOTS_SET_UP:
        return f"{driver.group(9)} slot reads over {driver.group(10)} slots, want {SLOT_READS} over {SLOTS_SET_UP}"
    if int(driver.group(11)) != IOMMU_COMMANDS:
        return f"{driver.group(11)} commands, want {IOMMU_COMMANDS}"
    mapped, read_only, write_only, read_write = (int(driver.group(i)) for i in (12, 13, 14, 15))
    if (mapped, read_only, write_only, read_write) != (FRAMES, 1, 3, 2):
        return "want 6 frames: the tables read-only, three write-only, the list and the write source both"
    return None


def check_evidence(output: str) -> str | None:
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    lines = []
    for name, regex in (("BEGIN", BEGIN), ("DRIVER_OK", DRIVER), ("OK", OK), ("ISOLATION", ISOLATION)):
        found, problem = one(regex, output, name)
        if problem:
            return problem
        lines.append(found)
    begin, driver, ok, isolation = lines
    if int(begin.group(5)) < 48:
        return "the unit must translate 48-bit addresses"
    if int(begin.group(7), 16) != IOVA_BASE:
        return f"I/O addresses start at {begin.group(7)}, want {IOVA_BASE:#x}"
    if int(begin.group(9)) < 1:
        return "the unit reports no fault-recording registers"
    if int(ok.group(1), 16) != AHCI_SOURCE_ID:
        return f"source-id {ok.group(1)} is not 00:1f.2"

    problem = check_driver(driver)
    if problem:
        return problem
    canary = int(ok.group(2), 16)
    if not 0 < canary < RAM_BYTES or canary % PAGE:
        return f"canary {canary:#x} is not a page of the guest's RAM"
    if int(ok.group(3)) != REASON_WRITE:
        return f"bypass fault reason {ok.group(3)}, want {REASON_WRITE} (write denied)"
    if int(ok.group(5), 16) != IOVA_BASE + DATA_B * PAGE:
        return f"revoked address {ok.group(5)}, want the scratch buffer's"
    if int(ok.group(7)) != FRAMES:
        return f"{ok.group(7)} mappings revoked at the end, want {FRAMES}"

    order = [m.start() for m in lines]
    boot = output.find("WOLFOS_BOOT_OK")
    if order != sorted(order) or boot < order[-1]:
        return "lines out of order or WOLFOS_BOOT_OK missing after the proof"
    return None


def run(iso: Path) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-ahci-iommu-") as tmp:
        serial = Path(tmp) / "serial.log"
        disk = Path(tmp) / "sata.img"
        before = make_image()
        disk.write_bytes(before)
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2",
            # The remapping unit must exist before the devices it translates.
            "-device", "intel-iommu,aw-bits=48,intremap=on,caching-mode=on",
            "-vga", "std", "-cdrom", str(iso.resolve()), "-boot", "d",
            "-serial", f"file:{serial}", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "-drive", f"file={disk},if=none,id=sata,format=raw",
            "-device", f"ide-hd,drive=sata,bus=ide.0,serial={SERIAL}",
        ]
        try:
            result = subprocess.run(cmd, capture_output=True, timeout=120, check=False)
        except subprocess.TimeoutExpired:
            print("FAIL: AHCI IOMMU smoke timed out")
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
            problem = check_image(before, disk.read_bytes(), int(DRIVER.search(output).group(5)))
        if problem is not None:
            print(f"FAIL: {problem}")
            print(result.stderr.decode(errors="replace"))
            return False
        print(
            "PASS: the AHCI driver ran entirely on translated addresses with least-privilege "
            "mappings and no fault; a read aimed at unmapped physical RAM and a read at a "
            "revoked buffer were both refused by the VT-d unit with the HBA's source-id, "
            "leaving both frames untouched; the host found the written page in the image"
        )
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: ahci_iommu_smoke.py ISO")
        return 2
    return 0 if run(Path(sys.argv[1])) else 1


if __name__ == "__main__":
    sys.exit(main())
