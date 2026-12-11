#!/usr/bin/env python3
"""Adversarial checks: the AP-targeted I/O APIC proof must never be fake-green."""
import unittest

from ioapic_ap_irq_smoke import check_evidence

TOPOLOGY = (
    "WOLFOS_IOAPIC_TOPOLOGY declared=1 verified=1 rejected=0 gsis=24 masked=24 "
    "firmware_unmasked=0 overrides=5 legacy_routed=15 legacy_aliased=1 ready=1 "
    "reason=ok routing=0"
)


def smp(cpus=4):
    return f"WOLFOS_SMP_APS_OK total={cpus} bsp_lapic=0 ap_acks={cpus - 1}"


def begin(cpus=4):
    return (
        f"WOLFOS_IOAPIC_AP_IRQ_BEGIN isa_irq=0 gsi=2 pin=2 vector=0x41 bsp=0 "
        f"cpus={cpus} hz=100 required=8"
    )


def target(index, dest=None, hits=8, eoi=None, delivered=1, after_mask=0,
           masked_wait=1, entry_idle=1):
    dest = index if dest is None else dest
    eoi = hits if eoi is None else eoi
    return (
        f"WOLFOS_IOAPIC_AP_IRQ_TARGET index={index} dest={dest} hits={hits} "
        f"eoi={eoi} delivered={delivered} after_mask={after_mask} "
        f"masked_wait={masked_wait} entry_idle={entry_idle}"
    )


def ok(cpus=4, targets=3, irqs=25, eoi=25, wrong=0, bsp_idle=1, restored=1):
    return (
        f"WOLFOS_IOAPIC_AP_IRQ_OK cpus={cpus} targets={targets} per_target=8 "
        f"irqs={irqs} eoi={eoi} wrong_cpu={wrong} spurious=0 unexpected_ipi=0 "
        f"bsp_if=0 bsp_lapic_idle={bsp_idle} ap_lapic_idle=1 restored={restored} "
        "pit=mode3_65536"
    )


def log(*lines):
    return "\n".join(lines) + "\n"


TARGETS = [target(1, hits=8), target(2, hits=9), target(3, hits=8)]
GOOD = log("WOLFOS_EXCEPTION_BP vector=3", TOPOLOGY, smp(), begin(), *TARGETS, ok(),
           "WOLFOS_BOOT_OK")
GOOD_TWO = log(TOPOLOGY, smp(2), begin(2), target(1, hits=10),
               ok(cpus=2, targets=1, irqs=10, eoi=10), "WOLFOS_BOOT_OK")


class IoApicApIrqEvidenceTests(unittest.TestCase):
    def test_genuine_four_cpu_evidence_is_accepted(self):
        self.assertIsNone(check_evidence(GOOD, 4))

    def test_genuine_two_cpu_evidence_is_accepted(self):
        self.assertIsNone(check_evidence(GOOD_TWO, 2))

    def test_single_cpu_cannot_prove_ap_delivery(self):
        self.assertIsNotNone(check_evidence(GOOD, 1))

    def test_cpu_count_must_match_qemu(self):
        self.assertIsNotNone(check_evidence(GOOD, 2))
        self.assertIsNotNone(check_evidence(GOOD_TWO, 4))

    def test_missing_lines_are_rejected(self):
        for line in (TOPOLOGY, smp(), begin(), ok(), "WOLFOS_BOOT_OK", *TARGETS):
            self.assertIsNotNone(check_evidence(GOOD.replace(line + "\n", ""), 4), line)

    def test_bsp_or_repeated_target_is_rejected(self):
        for bad in (
            [target(1), target(2), target(0, hits=9)],
            [target(1), target(2), target(2, dest=2, hits=9)],
            [target(1), target(1, dest=2), target(3, hits=9)],
        ):
            text = log(TOPOLOGY, smp(), begin(), *bad, ok(), "WOLFOS_BOOT_OK")
            self.assertIsNotNone(check_evidence(text, 4))

    def test_every_ap_must_be_targeted(self):
        text = log(TOPOLOGY, smp(), begin(), target(1), target(2, hits=9),
                   target(4, hits=8), ok(), "WOLFOS_BOOT_OK")
        self.assertIsNotNone(check_evidence(text, 4))

    def test_weak_or_inconsistent_counts_are_rejected(self):
        for bad in (
            [target(1, hits=7), target(2, hits=10), target(3)],
            [target(1, eoi=7), target(2, hits=9), target(3)],
        ):
            text = log(TOPOLOGY, smp(), begin(), *bad, ok(), "WOLFOS_BOOT_OK")
            self.assertIsNotNone(check_evidence(text, 4))
        for summary in (ok(irqs=24, eoi=24), ok(eoi=24), ok(targets=2), ok(cpus=3)):
            self.assertIsNotNone(check_evidence(GOOD.replace(ok(), summary), 4))

    def test_failed_phase_or_leak_is_rejected(self):
        for field in ("delivered", "masked_wait", "entry_idle"):
            bad = target(2, hits=9, **{field: 0})
            self.assertIsNotNone(check_evidence(GOOD.replace(TARGETS[1], bad), 4), field)
        leak = target(2, hits=9, after_mask=1)
        self.assertIsNotNone(check_evidence(GOOD.replace(TARGETS[1], leak), 4))

    def test_wrong_cpu_bsp_delivery_or_failed_restore_is_rejected(self):
        for summary in (ok(wrong=1), ok(bsp_idle=0), ok(restored=0)):
            self.assertIsNotNone(check_evidence(GOOD.replace(ok(), summary), 4))

    def test_out_of_order_evidence_is_rejected(self):
        swapped = log(TOPOLOGY, begin(), smp(), *TARGETS, ok(), "WOLFOS_BOOT_OK")
        self.assertIsNotNone(check_evidence(swapped, 4))
        late = log(TOPOLOGY, smp(), begin(), *TARGETS[:2], ok(), TARGETS[2],
                   "WOLFOS_BOOT_OK")
        self.assertIsNotNone(check_evidence(late, 4))
        early_boot = log(TOPOLOGY, smp(), begin(), *TARGETS, "WOLFOS_BOOT_OK", ok())
        self.assertIsNotNone(check_evidence(early_boot, 4))

    def test_index_must_name_the_destination(self):
        for bad in (target(2, dest=1), target(0, dest=2), target(4, dest=2)):
            text = GOOD.replace(TARGETS[1], bad)
            self.assertIsNotNone(check_evidence(text, 4), bad)

    def test_ap_boot_line_must_be_unique_and_precede_the_proof(self):
        self.assertIsNotNone(check_evidence(GOOD + smp() + "\n", 4))
        late = log(TOPOLOGY, begin(), *TARGETS, ok(), smp(), "WOLFOS_BOOT_OK")
        self.assertIsNotNone(check_evidence(late, 4))

    def test_duplicate_or_truncated_markers_are_rejected(self):
        self.assertIsNotNone(check_evidence(GOOD + ok() + "\n", 4))
        self.assertIsNotNone(check_evidence(GOOD + "WOLFOS_IOAPIC_AP_IRQ_OK\n", 4))
        self.assertIsNotNone(
            check_evidence(GOOD + "WOLFOS_IOAPIC_AP_IRQ_TARGET index=1\n", 4))
        self.assertIsNotNone(check_evidence(GOOD.replace(begin(), begin() + " extra"), 4))

    def test_other_route_or_vector_is_rejected(self):
        for old, new in (("pin=2", "pin=3"), ("vector=0x41", "vector=0x21"),
                         ("bsp=0", "bsp=1")):
            self.assertIsNotNone(check_evidence(GOOD.replace(old, new, 1), 4), new)

    def test_forbidden_markers_are_rejected(self):
        for marker in ("WOLFOS_IOAPIC_AP_IRQ_ERROR reason=target_evidence",
                       "WOLFOS_IOAPIC_AP_IRQ_TEST_FAILED", "WOLFOS_EXCEPTION_GP",
                       "WOLFOS_AP_IPI_ERROR cannot_prepare_xapic", "WOLFOS_PANIC"):
            self.assertIsNotNone(check_evidence(GOOD + marker + "\n", 4), marker)


if __name__ == "__main__":
    unittest.main()
