#!/usr/bin/env python3
"""Adversarial checks: the I/O APIC routing proof must never be fake-green."""
import unittest

from ioapic_irq_smoke import check_evidence

TOPOLOGY = (
    "WOLFOS_IOAPIC_TOPOLOGY declared=1 verified=1 rejected=0 gsis=24 masked=24 "
    "firmware_unmasked=0 overrides=5 legacy_routed=15 legacy_aliased=1 ready=1 "
    "reason=ok routing=0"
)
BEGIN = (
    "WOLFOS_IOAPIC_IRQ_BEGIN isa_irq=0 gsi=2 pin=2 vector=0x41 dest=0 hz=100 required=8"
)


def ok(irqs=9, eoi=9, spurious=0, after_mask=0, entry_idle=1, lapic_idle=1, restored=1):
    return (
        f"WOLFOS_IOAPIC_IRQ_OK isa_irq=0 gsi=2 pin=2 vector=0x41 dest=0 irqs={irqs} "
        f"eoi={eoi} spurious={spurious} after_mask={after_mask} entry_idle={entry_idle} "
        f"lapic_idle={lapic_idle} restored={restored} pit=mode3_65536"
    )


def log(*lines):
    return "\n".join(lines) + "\n"


GOOD = log("WOLFOS_EXCEPTION_BP vector=3", TOPOLOGY, BEGIN, ok(), "WOLFOS_BOOT_OK")
SMP = "WOLFOS_SMP_APS_OK total=4 bsp_lapic=0 ap_acks=3"


class IoApicIrqEvidenceTests(unittest.TestCase):
    def test_genuine_single_cpu_evidence_is_accepted(self):
        self.assertIsNone(check_evidence(GOOD, 1))

    def test_genuine_four_cpu_evidence_is_accepted(self):
        self.assertIsNone(check_evidence(log(SMP) + GOOD, 4))

    def test_four_cpus_require_aps_online(self):
        self.assertIsNotNone(check_evidence(GOOD, 4))

    def test_aps_must_be_online_before_the_proof(self):
        self.assertIsNotNone(check_evidence(GOOD + SMP + "\n", 4))
        self.assertIsNotNone(check_evidence(GOOD.replace("WOLFOS_BOOT_OK", SMP + "\nWOLFOS_BOOT_OK"), 4))

    def test_missing_lines_are_rejected(self):
        for dropped in (TOPOLOGY, BEGIN, ok(), "WOLFOS_BOOT_OK"):
            lines = [line for line in (TOPOLOGY, BEGIN, ok(), "WOLFOS_BOOT_OK") if line != dropped]
            self.assertIsNotNone(check_evidence(log(*lines), 1), dropped)

    def test_unready_topology_is_rejected(self):
        bad = TOPOLOGY.replace("ready=1 reason=ok", "ready=0 reason=unit_rejected")
        self.assertIsNotNone(check_evidence(log(bad, BEGIN, ok(), "WOLFOS_BOOT_OK"), 1))

    def test_out_of_order_evidence_is_rejected(self):
        self.assertIsNotNone(check_evidence(log(BEGIN, TOPOLOGY, ok(), "WOLFOS_BOOT_OK"), 1))
        self.assertIsNotNone(check_evidence(log(TOPOLOGY, ok(), BEGIN, "WOLFOS_BOOT_OK"), 1))
        self.assertIsNotNone(check_evidence(log(TOPOLOGY, BEGIN, "WOLFOS_BOOT_OK", ok()), 1))

    def test_duplicate_or_truncated_markers_are_rejected(self):
        self.assertIsNotNone(check_evidence(GOOD + ok() + "\n", 1))
        self.assertIsNotNone(check_evidence(GOOD + "x WOLFOS_IOAPIC_IRQ_OK\n", 1))
        self.assertIsNotNone(check_evidence(log(BEGIN) + GOOD, 1))

    def test_weak_or_inconsistent_counts_are_rejected(self):
        for line in (ok(irqs=7, eoi=7), ok(eoi=8), ok(spurious=1)):
            self.assertIsNotNone(
                check_evidence(log(TOPOLOGY, BEGIN, line, "WOLFOS_BOOT_OK"), 1), line
            )

    def test_leak_after_mask_or_failed_restore_is_rejected(self):
        for line in (ok(after_mask=1), ok(entry_idle=0), ok(lapic_idle=0), ok(restored=0)):
            self.assertIsNotNone(
                check_evidence(log(TOPOLOGY, BEGIN, line, "WOLFOS_BOOT_OK"), 1), line
            )

    def test_other_route_or_vector_is_rejected(self):
        for old, new in (("pin=2", "pin=0"), ("gsi=2", "gsi=0"), ("vector=0x41", "vector=0x20"),
                         ("dest=0", "dest=1")):
            self.assertIsNotNone(check_evidence(GOOD.replace(old, new), 1), new)

    def test_forbidden_markers_are_rejected(self):
        for marker in ("WOLFOS_IOAPIC_IRQ_ERROR reason=x", "WOLFOS_IOAPIC_UNIT_REJECT index=0",
                       "WOLFOS_EXCEPTION_GP", "WOLFOS_EXCEPTION_DF", "WOLFOS_PANIC: x"):
            self.assertIsNotNone(check_evidence(GOOD + marker + "\n", 1), marker)


if __name__ == "__main__":
    unittest.main()
