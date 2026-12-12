#!/usr/bin/env python3
"""Require Intel VT-d interrupt remapping to steer and refuse a PCI MSI.

QEMU provides one VT-d unit with interrupt remapping and the EDU teaching
device. The kernel turns on queued invalidation, builds and latches a
256-entry remapping table and turns remapping on, then aims EDU's MSI at a
remappable handle. The evidence must show eight remapped deliveries on one
vector, four on a second vector after the entry is retargeted, three
refused messages each recorded with the expected fault reason, index and
EDU's own requester id, one delivery after recovery, and everything turned
off and returned afterwards. Runs at 1 and 4 vCPUs; with 4 the APs are
parked with IF=0 throughout.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile

BDF = r"00:([0-9a-f]{2})\.([0-7])"
BEGIN = re.compile(
    rf"(?m)^WOLFOS_VTD_IR_BEGIN bdf=({BDF}) sid=(0x[0-9a-f]{{4}}) unit=0x[0-9a-f]+ "
    r"version=0x[0-9a-f]+ ecap=(0x[0-9a-f]+) scope=(device|include_all) dest=0 "
    r"vector_a=0x46 vector_b=0x47 table_entries=256 queue_entries=256 "
    r"fault_records=([0-9]+)\r?$"
)
OK = re.compile(
    rf"(?m)^WOLFOS_VTD_IR_OK bdf=({BDF}) sid=(0x[0-9a-f]{{4}}) vector_a=0x46 vector_b=0x47 "
    r"handle=0 remapped=8 per_raise_exact=1 wrong_vector=0 retargeted=4 "
    r"stale_after_retarget=0 sid_mismatch_refused=1 sid_mismatch_reason=0x26 "
    r"sid_mismatch_index=0 not_present_refused=1 not_present_reason=0x22 "
    r"not_present_index=1 index_over_refused=1 index_over_reason=0x21 "
    r"index_over_index=256 fault_sid_matches=1 recovered=1 delivered=13 eoi=13 "
    r"spurious=0 invalidations=([0-9]+) waits=([0-9]+) queue_errors=0 ire=0 qie=0 "
    r"lapic_idle=1 registers_restored=1 iqa_latched=[01] restored=1 frames_returned=1\r?$"
)
# Binding-gate evidence read back from the unit (order: remapping table,
# unit translating, interrupt remapping, group isolated, domain attached,
# mappings validated). This proof turns on interrupt remapping alone, so that
# must be the only property while remapping and none before or after.
ISOLATION = re.compile(
    rf"(?m)^WOLFOS_VTD_IR_ISOLATION bdf=({BDF}) before=000000 live=001000 live_permits=0 "
    r"live_missing=remapping_table_valid after=000000 after_permits=0\r?$"
)
# One global invalidation when the table is latched, one per entry update
# that keeps the source-id, two per update that changes it (the entry is
# withdrawn first), and one global drain before the queue is turned off.
EXPECTED_INVALIDATIONS = 7
ECAP_QI = 1 << 1
ECAP_IR = 1 << 3
FORBIDDEN = (
    "WOLFOS_VTD_IR_ERROR",
    "WOLFOS_VTD_IR_TEST_FAILED",
    # Every exception except the deliberate boot-time int3 (#BP) self-test.
    "WOLFOS_EXCEPTION_DE",
    "WOLFOS_EXCEPTION_UD",
    "WOLFOS_EXCEPTION_DF",
    "WOLFOS_EXCEPTION_GP",
    "WOLFOS_EXCEPTION_PF",
    "WOLFOS_PANIC",
)


def source_id(device: str, function: str) -> int:
    return int(device, 16) << 3 | int(function)


def check_evidence(output: str, cpus: int) -> str | None:
    """Return why the serial log is not a genuine remapping proof, or None."""
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    for name, pattern, marker in (
        ("begin", BEGIN, "WOLFOS_VTD_IR_BEGIN"),
        ("ok", OK, "WOLFOS_VTD_IR_OK"),
        ("isolation", ISOLATION, "WOLFOS_VTD_IR_ISOLATION"),
    ):
        # Count bare markers too, so an extra malformed copy cannot hide.
        if output.count(marker) != 1 or pattern.search(output) is None:
            return f"expected exactly one well-formed {name} line"
    begin = BEGIN.search(output)
    ok = OK.search(output)
    isolation = ISOLATION.search(output)
    if not begin.end() <= ok.start() < ok.end() <= isolation.start():
        return "remapping evidence out of order"
    if isolation.group(1) != begin.group(1):
        return "ISOLATION names a different function"
    bdf, device, function, sid = begin.group(1, 2, 3, 4)
    if (bdf, sid) != ok.group(1, 4):
        return "BEGIN and OK name different functions"
    if int(sid, 16) != source_id(device, function):
        return f"source-id {sid} is not the function {bdf}"
    ecap = int(begin.group(5), 16)
    if ecap & ECAP_QI == 0 or ecap & ECAP_IR == 0:
        return "unit does not report queued invalidation and interrupt remapping"
    if int(begin.group(7)) < 1:
        return "unit reports no fault records"
    invalidations, waits = int(ok.group(5)), int(ok.group(6))
    if invalidations != EXPECTED_INVALIDATIONS or waits != invalidations:
        return (
            f"expected {EXPECTED_INVALIDATIONS} invalidations each completed by a wait, "
            f"got {invalidations} and {waits}"
        )
    if output.find("WOLFOS_BOOT_OK", isolation.end()) < 0:
        return "boot did not finish after the remapping proof"
    if cpus > 1:
        smp = output.find(f"WOLFOS_SMP_APS_OK total={cpus} ")
        if smp < 0 or smp > begin.start():
            return f"expected {cpus} CPUs online before the remapping proof"
    return None


def qemu_command(iso: Path, serial: Path, cpus: int) -> list[str]:
    # The remapping unit must exist before the PCI function it covers.
    return [
        "qemu-system-x86_64", "-M", "q35", "-nodefaults", "-m", "512M",
        "-smp", str(cpus), "-vga", "std",
        "-device", "intel-iommu,aw-bits=48,intremap=on,caching-mode=on",
        "-device", "edu",
        "-cdrom", str(iso.resolve()), "-boot", "d",
        "-serial", f"file:{serial}", "-display", "none", "-no-reboot",
        "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
    ]


def run_once(iso: Path, cpus: int) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-vtd-ir-") as tmp:
        serial = Path(tmp) / "serial.log"
        try:
            run = subprocess.run(
                qemu_command(iso, serial, cpus), capture_output=True, timeout=90, check=False
            )
        except subprocess.TimeoutExpired:
            print(f"FAIL: VT-d interrupt remapping smoke timed out at {cpus} vCPUs")
            if serial.exists():
                print(serial.read_text(errors="replace"))
            return False
        except FileNotFoundError:
            print("FAIL: qemu-system-x86_64 missing")
            return False
        output = serial.read_text(errors="replace") if serial.exists() else ""
        print(output)
        problem = check_evidence(output, cpus)
        if problem is None and run.returncode != 33:
            problem = f"QEMU exit {run.returncode}, expected 33"
        if problem is not None:
            print(f"FAIL ({cpus} vCPUs): {problem}")
            print(run.stderr.decode(errors="replace"))
            return False
        print(
            f"PASS ({cpus} vCPUs): EDU MSIs remapped, retargeted, and refused with "
            "source-id, not-present and index faults"
        )
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: vtd_ir_smoke.py ISO")
        return 2
    iso = Path(sys.argv[1])
    return 0 if all([run_once(iso, 1), run_once(iso, 4)]) else 1


if __name__ == "__main__":
    sys.exit(main())
