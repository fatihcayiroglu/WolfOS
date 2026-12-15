#!/usr/bin/env python3
"""Require a QEMU EDU PCI function's MSIs to reach the BSP local APIC.

The kernel finds the function's MSI capability by walking its capability
list, programs a fixed physical-destination message to the BSP, disables
INTx and masks the 8259 PIC, then raises the EDU interrupt eight times and
counts exactly eight deliveries. With MSI disabled again, one more raise
must be recorded by the device and deliver nothing.
Runs at 1 and 4 vCPUs; with 4 the APs are parked with IF=0 throughout.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile

BDF = r"00:[0-9a-f]{2}\.0"
BEGIN = re.compile(
    rf"(?m)^WOLFOS_EDU_MSI_BEGIN bdf=({BDF}) cap=0x40 vector=0x42 dest=0 raises=8\r?$"
)
OK = re.compile(
    rf"(?m)^WOLFOS_EDU_MSI_OK bdf=({BDF}) cap=0x40 bits64=1 per_vector_mask=0 "
    r"multiple_capable=0 vector=0x42 dest=0 address=0xfee00000 data=0x42 raises=8 "
    r"per_raise_exact=1 msis=([0-9]+) eoi=([0-9]+) spurious=([0-9]+) disabled_raise=1 "
    r"disabled_intx_status=1 after_disable=0 lapic_idle=1 restored=1\r?$"
)
FORBIDDEN = (
    "WOLFOS_EDU_MSI_ERROR",
    "WOLFOS_EDU_MSI_TEST_FAILED",
    # Every exception except the deliberate boot-time int3 (#BP) self-test.
    "WOLFOS_EXCEPTION_DE",
    "WOLFOS_EXCEPTION_UD",
    "WOLFOS_EXCEPTION_DF",
    "WOLFOS_EXCEPTION_GP",
    "WOLFOS_EXCEPTION_PF",
    "WOLFOS_PANIC",
)


def check_evidence(output: str, cpus: int) -> str | None:
    """Return why the serial log is not a genuine MSI proof, or None."""
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    for name, pattern, marker in (
        ("begin", BEGIN, "WOLFOS_EDU_MSI_BEGIN"),
        ("ok", OK, "WOLFOS_EDU_MSI_OK"),
    ):
        # Count bare markers too, so an extra malformed copy cannot hide.
        if output.count(marker) != 1 or pattern.search(output) is None:
            return f"expected exactly one well-formed {name} line"
    begin = BEGIN.search(output)
    ok = OK.search(output)
    if begin.end() > ok.start():
        return "MSI evidence out of order"
    if begin.group(1) != ok.group(1):
        return "BEGIN and OK name different functions"
    msis, eoi, spurious = map(int, ok.groups()[1:])
    if msis != 8:
        return f"expected exactly 8 messages for 8 raises, got {msis}"
    if eoi != msis:
        return f"EOI count {eoi} differs from message count {msis}"
    if spurious != 0:
        return f"unexpected spurious interrupts: {spurious}"
    if output.find("WOLFOS_BOOT_OK", ok.end()) < 0:
        return "boot did not finish after the MSI proof"
    if cpus > 1:
        # The APs must be online (and so parked) before the proof begins.
        smp = output.find(f"WOLFOS_SMP_APS_OK total={cpus} ")
        if smp < 0 or smp > begin.start():
            return f"expected {cpus} CPUs online before the MSI proof"
    return None


def run_once(iso: Path, cpus: int) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-edu-msi-") as tmp:
        serial = Path(tmp) / "serial.log"
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-nodefaults", "-m", "512M",
            "-smp", str(cpus), "-vga", "std", "-device", "edu",
            "-cdrom", str(iso.resolve()), "-boot", "d",
            "-serial", f"file:{serial}", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ]
        try:
            run = subprocess.run(cmd, capture_output=True, timeout=60, check=False)
        except subprocess.TimeoutExpired:
            print(f"FAIL: EDU MSI smoke timed out at {cpus} vCPUs")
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
        print(f"PASS ({cpus} vCPUs): 8 EDU raises gave exactly 8 MSIs to the BSP; MSI off gave none")
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: edu_msi_smoke.py ISO")
        return 2
    iso = Path(sys.argv[1])
    return 0 if all([run_once(iso, 1), run_once(iso, 4)]) else 1


if __name__ == "__main__":
    sys.exit(main())
