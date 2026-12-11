#!/usr/bin/env python3
"""Require PIT IRQ0 to reach each application processor in turn through
the verified I/O APIC route, and never the BSP.

The kernel masks the 8259 PIC, then for every AP points the confirmed pin
at that AP's xAPIC ID, counts interrupts the AP itself takes and EOIs on its
own local APIC, masks the pin and proves the still-running PIT delivers
nothing more anywhere. The BSP keeps IF=0 with its local APIC enabled, so a
misrouted delivery would stay requested there. Runs at 2 and 4 vCPUs.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile

REQUIRED = 8
BSP = 0
TOPOLOGY = re.compile(
    r"(?m)^WOLFOS_IOAPIC_TOPOLOGY declared=1 verified=1 rejected=0 gsis=24 "
    r"masked=24 firmware_unmasked=0 overrides=5 legacy_routed=15 "
    r"legacy_aliased=1 ready=1 reason=ok routing=0\r?$"
)
BEGIN = re.compile(
    r"(?m)^WOLFOS_IOAPIC_AP_IRQ_BEGIN isa_irq=0 gsi=2 pin=2 vector=0x41 bsp=0 "
    r"cpus=([0-9]+) hz=100 required=8\r?$"
)
TARGET = re.compile(
    r"(?m)^WOLFOS_IOAPIC_AP_IRQ_TARGET index=([0-9]+) dest=([0-9]+) "
    r"hits=([0-9]+) eoi=([0-9]+) delivered=1 after_mask=0 masked_wait=1 "
    r"entry_idle=1\r?$"
)
OK = re.compile(
    r"(?m)^WOLFOS_IOAPIC_AP_IRQ_OK cpus=([0-9]+) targets=([0-9]+) per_target=8 "
    r"irqs=([0-9]+) eoi=([0-9]+) wrong_cpu=0 spurious=0 unexpected_ipi=0 "
    r"bsp_if=0 bsp_lapic_idle=1 ap_lapic_idle=1 restored=1 pit=mode3_65536\r?$"
)
FORBIDDEN = (
    "WOLFOS_IOAPIC_AP_IRQ_ERROR",
    "WOLFOS_IOAPIC_AP_IRQ_TEST_FAILED",
    "WOLFOS_IOAPIC_UNIT_REJECT",
    "WOLFOS_IOAPIC_ERROR",
    "WOLFOS_AP_IPI_ERROR",
    "WOLFOS_SMP_TEST_FAILED",
    # Every exception except the deliberate boot-time int3 (#BP) self-test.
    "WOLFOS_EXCEPTION_DE",
    "WOLFOS_EXCEPTION_UD",
    "WOLFOS_EXCEPTION_DF",
    "WOLFOS_EXCEPTION_GP",
    "WOLFOS_EXCEPTION_PF",
    "WOLFOS_PANIC",
)


def check_evidence(output: str, cpus: int) -> str | None:
    """Return why the serial log is not a genuine AP routing proof, or None."""
    if cpus < 2:
        return "the AP routing proof needs at least two CPUs"
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    for name, pattern, marker in (
        ("topology", TOPOLOGY, "WOLFOS_IOAPIC_TOPOLOGY"),
        ("begin", BEGIN, "WOLFOS_IOAPIC_AP_IRQ_BEGIN"),
        ("ok", OK, "WOLFOS_IOAPIC_AP_IRQ_OK"),
    ):
        # Count bare markers too, so an extra malformed copy cannot hide.
        if output.count(marker) != 1 or pattern.search(output) is None:
            return f"expected exactly one well-formed {name} line"
    targets = list(TARGET.finditer(output))
    if output.count("WOLFOS_IOAPIC_AP_IRQ_TARGET") != len(targets):
        return "malformed or failed target line"
    if len(targets) != cpus - 1:
        return f"expected {cpus - 1} target lines, found {len(targets)}"
    topology = TOPOLOGY.search(output)
    begin = BEGIN.search(output)
    ok = OK.search(output)
    smp_marker = f"WOLFOS_SMP_APS_OK total={cpus} bsp_lapic={BSP} "
    if output.count("WOLFOS_SMP_APS_OK") != 1 or output.count(smp_marker) != 1:
        return f"expected exactly one AP boot line for {cpus} CPUs with BSP {BSP}"
    smp = output.find(smp_marker)
    if not topology.end() <= smp < begin.start():
        return "routing evidence out of order"
    if any(not begin.end() <= t.start() < ok.start() for t in targets):
        return "target lines outside the proof"
    if int(begin.group(1)) != cpus:
        return f"proof ran with {begin.group(1)} CPUs, QEMU had {cpus}"
    indices, dests = set(), set()
    total_hits = total_eoi = 0
    for target in targets:
        index, dest, hits, eoi = map(int, target.groups())
        if dest == BSP:
            return "a target phase pointed the pin at the BSP"
        # On QEMU q35 the CPU list index equals the xAPIC ID.
        if index != dest or not 1 <= index < cpus:
            return f"target index {index} does not name AP destination {dest}"
        if index in indices or dest in dests:
            return f"AP index {index} or destination {dest} targeted twice"
        indices.add(index)
        dests.add(dest)
        if hits < REQUIRED:
            return f"AP {dest} took only {hits} interrupts"
        if eoi != hits:
            return f"AP {dest} EOI count {eoi} differs from interrupts {hits}"
        total_hits += hits
        total_eoi += eoi
    if dests != set(range(1, cpus)):
        return f"targets {sorted(dests)} are not every AP 1..{cpus - 1}"
    ok_cpus, ok_targets, irqs, eoi = map(int, ok.groups())
    if ok_cpus != cpus or ok_targets != cpus - 1:
        return "summary CPU or target count mismatch"
    if irqs != total_hits or eoi != total_eoi:
        return "summary totals differ from the per-target lines"
    boot = output.find("WOLFOS_BOOT_OK", ok.end())
    if boot < 0:
        return "boot did not finish after the routing proof"
    return None


def run_once(iso: Path, cpus: int) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-ioapic-ap-irq-") as tmp:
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
            print(f"FAIL: I/O APIC AP IRQ smoke timed out at {cpus} vCPUs")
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
            f"PASS ({cpus} vCPUs): PIT IRQ0 reached each of {cpus - 1} APs in turn "
            "via I/O APIC pin 2, never the BSP, PIC masked"
        )
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: ioapic_ap_irq_smoke.py ISO")
        return 2
    iso = Path(sys.argv[1])
    return 0 if all([run_once(iso, 2), run_once(iso, 4)]) else 1


if __name__ == "__main__":
    sys.exit(main())
