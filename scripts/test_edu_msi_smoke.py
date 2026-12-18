#!/usr/bin/env python3
"""Adversarial checks: the EDU MSI delivery proof must never be fake-green."""
import unittest

from edu_msi_smoke import check_evidence

BEGIN = "WOLFOS_EDU_MSI_BEGIN bdf=00:02.0 cap=0x40 vector=0x42 dest=0 raises=8"
SMP = "WOLFOS_SMP_APS_OK total=4 bsp_lapic=0 ap_acks=3"


def ok(msis=8, eoi=8, spurious=0, after_disable=0, disabled_raise=1, intx=1, idle=1,
       restored=1, bdf="00:02.0", exact=1):
    return (
        f"WOLFOS_EDU_MSI_OK bdf={bdf} cap=0x40 bits64=1 per_vector_mask=0 multiple_capable=0 "
        f"vector=0x42 dest=0 address=0xfee00000 data=0x42 raises=8 per_raise_exact={exact} msis={msis} eoi={eoi} "
        f"spurious={spurious} disabled_raise={disabled_raise} disabled_intx_status={intx} "
        f"after_disable={after_disable} lapic_idle={idle} restored={restored}"
    )


def log(*lines):
    return "\n".join(lines) + "\n"


GOOD = log("WOLFOS_EXCEPTION_BP vector=3", BEGIN, ok(), "WOLFOS_BOOT_OK")


class EduMsiEvidenceTests(unittest.TestCase):
    def test_genuine_evidence_is_accepted(self):
        self.assertIsNone(check_evidence(GOOD, 1))
        self.assertIsNone(check_evidence(log(SMP) + GOOD, 4))

    def test_aps_must_be_online_before_the_proof(self):
        self.assertIsNotNone(check_evidence(GOOD, 4))
        self.assertIsNotNone(check_evidence(GOOD + SMP + "\n", 4))

    def test_missing_or_misordered_lines_are_rejected(self):
        self.assertIsNotNone(check_evidence(log(ok(), "WOLFOS_BOOT_OK"), 1))
        self.assertIsNotNone(check_evidence(log(BEGIN, "WOLFOS_BOOT_OK"), 1))
        self.assertIsNotNone(check_evidence(log(BEGIN, ok()), 1))
        self.assertIsNotNone(check_evidence(log(ok(), BEGIN, "WOLFOS_BOOT_OK"), 1))
        self.assertIsNotNone(check_evidence(log(BEGIN, "WOLFOS_BOOT_OK", ok()), 1))

    def test_duplicate_or_truncated_markers_are_rejected(self):
        self.assertIsNotNone(check_evidence(GOOD + ok() + "\n", 1))
        self.assertIsNotNone(check_evidence(GOOD + "x WOLFOS_EDU_MSI_OK\n", 1))
        self.assertIsNotNone(check_evidence(log(BEGIN) + GOOD, 1))

    def test_wrong_counts_are_rejected(self):
        for line in (ok(msis=7, eoi=7), ok(msis=9, eoi=9), ok(eoi=7), ok(spurious=1)):
            self.assertIsNotNone(check_evidence(log(BEGIN, line, "WOLFOS_BOOT_OK"), 1), line)

    def test_weak_negative_or_restore_evidence_is_rejected(self):
        for line in (ok(after_disable=1), ok(disabled_raise=0), ok(intx=0), ok(idle=0),
                     ok(restored=0), ok(exact=0)):
            self.assertIsNotNone(check_evidence(log(BEGIN, line, "WOLFOS_BOOT_OK"), 1), line)

    def test_mismatched_function_or_message_is_rejected(self):
        self.assertIsNotNone(
            check_evidence(log(BEGIN, ok(bdf="00:03.0"), "WOLFOS_BOOT_OK"), 1)
        )
        for old, new in (("address=0xfee00000", "address=0xfee01000"), ("data=0x42", "data=0x41"),
                         ("dest=0", "dest=1"), ("bdf=00:02.0", "bdf=01:00.0"),
                         ("cap=0x40", "cap=0x50")):
            self.assertIsNotNone(check_evidence(GOOD.replace(old, new), 1), new)

    def test_forbidden_markers_are_rejected(self):
        for marker in ("WOLFOS_EDU_MSI_ERROR reason=x", "WOLFOS_EXCEPTION_GP",
                       "WOLFOS_EXCEPTION_DF", "WOLFOS_PANIC: x"):
            self.assertIsNotNone(check_evidence(GOOD + marker + "\n", 1), marker)


if __name__ == "__main__":
    unittest.main()
