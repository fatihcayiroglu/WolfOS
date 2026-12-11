#!/usr/bin/env python3
"""Require PIT IRQ0 to reach the BSP through the verified I/O APIC route.

The kernel masks the 8259 PIC, programs only the pin that boot-time
discovery confirmed, counts interrupts on a vector the PIC cannot raise,
then masks the pin and proves the still-running PIT delivers nothing more.
Runs at 1 and 4 vCPUs; with 4 the APs are parked with IF=0 throughout.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile

TOPOLOGY = re.compile(
    r"(?m)^WOLFOS_IOAPIC_TOPOLOGY declared=1 verified=1 rejected=0 gsis=24 "
    r"masked=24 firmware_unmasked=0 overrides=5 legacy_routed=15 "
    r"legacy_aliased=1 ready=1 reason=ok routing=0\r?$"
)
BEGIN = re.compile(
    r"(?m)^WOLFOS_IOAPIC_IRQ_BEGIN isa_irq=0 gsi=2 pin=2 vector=0x41 dest=0 "
    r"hz=100 required=8\r?$"
)
OK = re.compile(
    r"(?m)^WOLFOS_IOAPIC_IRQ_OK isa_irq=0 gsi=2 pin=2 vector=0x41 dest=0 "
    r"irqs=([0-9]+) eoi=([0-9]+) spurious=([0-9]+) after_mask=0 entry_idle=1 "
    r"lapic_idle=1 restored=1 pit=mode3_65536\r?$"
)
FORBIDDEN = (
    "WOLFOS_IOAPIC_IRQ_ERROR",
    "WOLFOS_IOAPIC_IRQ_TEST_FAILED",
    "WOLFOS_IOAPIC_UNIT_REJECT",
    "WOLFOS_IOAPIC_ERROR",
    # Every exception except the deliberate boot-time int3 (#BP) self-test.
    "WOLFOS_EXCEPTION_DE",
    "WOLFOS_EXCEPTION_UD",
    "WOLFOS_EXCEPTION_DF",
    "WOLFOS_EXCEPTION_GP",
    "WOLFOS_EXCEPTION_PF",
    "WOLFOS_PANIC",
)


def check_evidence(output: str, cpus: int) -> str | None:
    """Return why the serial log is not a genuine routing proof, or None."""
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    for name, pattern, marker in (
        ("topology", TOPOLOGY, "WOLFOS_IOAPIC_TOPOLOGY"),
        ("begin", BEGIN, "WOLFOS_IOAPIC_IRQ_BEGIN"),
        ("ok", OK, "WOLFOS_IOAPIC_IRQ_OK"),
    ):
        # Count bare markers too, so an extra malformed copy cannot hide.
        if output.count(marker) != 1 or pattern.search(output) is None:
            return f"expected exactly one well-formed {name} line"
    topology = TOPOLOGY.search(output)
    begin = BEGIN.search(output)
    ok = OK.search(output)
    if not topology.end() <= begin.start() < begin.end() <= ok.start():
        return "routing evidence out of order"
    irqs, eoi, spurious = map(int, ok.groups())
    if irqs < 8:
        return f"too few routed interrupts: {irqs}"
    if eoi != irqs:
        return f"EOI count {eoi} differs from interrupt count {irqs}"
    if spurious != 0:
        return f"unexpected spurious interrupts: {spurious}"
    boot = output.find("WOLFOS_BOOT_OK", ok.end())
    if boot < 0:
        return "boot did not finish after the routing proof"
    if cpus > 1:
        # The APs must be online (and so parked) before the proof begins.
        smp = output.find(f"WOLFOS_SMP_APS_OK total={cpus} ")
        if smp < 0 or smp > begin.start():
            return f"expected {cpus} CPUs online before the routing proof"
    return None


def run_once(iso: Path, cpus: int) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-ioapic-irq-") as tmp:
        serial = Path(tmp) / "serial.log"
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M",
            "-smp", str(cpus), "-vga", "std", "-cdrom", str(iso.resolve()),
            "-boot", "d", "-serial", f"file:{serial}", "-display", "none",
            "-no-reboot", "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ]
        try:
            run = subprocess.run(cmd, capture_output=True, timeout=60, check=False)
        except subprocess.TimeoutExpired:
            print(f"FAIL: I/O APIC IRQ smoke timed out at {cpus} vCPUs")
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
        print(f"PASS ({cpus} vCPUs): PIT IRQ0 reached the BSP via I/O APIC pin 2 with the PIC masked")
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: ioapic_irq_smoke.py ISO")
        return 2
    iso = Path(sys.argv[1])
    return 0 if all([run_once(iso, 1), run_once(iso, 4)]) else 1


if __name__ == "__main__":
    sys.exit(main())
