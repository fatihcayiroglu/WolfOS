#!/usr/bin/env python3
"""Adversarial checks: the VT-d interrupt-remapping proof must never be fake-green."""
from pathlib import Path
import unittest

from vtd_ir_smoke import check_evidence, qemu_command

SMP = "WOLFOS_SMP_APS_OK total=4 bsp_lapic=0 ap_acks=3"


def begin(bdf="00:03.0", sid="0x0018", ecap="0xf00f4a", records=1, dest=0):
    return (
        f"WOLFOS_VTD_IR_BEGIN bdf={bdf} sid={sid} unit=0xfed90000 version=0x10 ecap={ecap} "
        f"scope=include_all dest={dest} vector_a=0x46 vector_b=0x47 table_entries=256 "
        f"queue_entries=256 fault_records={records}"
    )


def ok(bdf="00:03.0", sid="0x0018", remapped=8, retargeted=4, stale=0, sid_reason="0x26",
       absent_reason="0x22", absent_index=1, over_index=256, delivered=13, eoi=13,
       invalidations=7, waits=7, ire=0, frames=1, latched=1):
    return (
        f"WOLFOS_VTD_IR_OK bdf={bdf} sid={sid} vector_a=0x46 vector_b=0x47 handle=0 "
        f"remapped={remapped} per_raise_exact=1 wrong_vector=0 retargeted={retargeted} "
        f"stale_after_retarget={stale} sid_mismatch_refused=1 sid_mismatch_reason={sid_reason} "
        f"sid_mismatch_index=0 not_present_refused=1 not_present_reason={absent_reason} "
        f"not_present_index={absent_index} index_over_refused=1 index_over_reason=0x21 "
        f"index_over_index={over_index} fault_sid_matches=1 recovered=1 delivered={delivered} "
        f"eoi={eoi} spurious=0 invalidations={invalidations} waits={waits} queue_errors=0 "
        f"ire={ire} qie=0 lapic_idle=1 registers_restored=1 iqa_latched={latched} restored=1 frames_returned={frames}"
    )


def isolation(bdf="00:03.0", before="000000", live="001000", permits=0,
              missing="remapping_table_valid", after="000000"):
    return (
        f"WOLFOS_VTD_IR_ISOLATION bdf={bdf} before={before} live={live} live_permits={permits} "
        f"live_missing={missing} after={after} after_permits=0"
    )


def log(*lines):
    return "\n".join(lines) + "\n"


GOOD = log("WOLFOS_EXCEPTION_BP vector=3", begin(), ok(), isolation(), "WOLFOS_BOOT_OK")


class VtdIrEvidenceTests(unittest.TestCase):
    def test_genuine_evidence_is_accepted(self):
        self.assertIsNone(check_evidence(GOOD, 1))
        self.assertIsNone(check_evidence(log(SMP) + GOOD, 4))
        # A unit that reads IQA back exactly, not from a latch, also passes.
        exact = GOOD.replace("iqa_latched=1", "iqa_latched=0")
        self.assertNotEqual(exact, GOOD)
        self.assertIsNone(check_evidence(exact, 1))

    def test_aps_must_be_online_before_the_proof(self):
        self.assertIsNotNone(check_evidence(GOOD, 4))
        self.assertIsNotNone(check_evidence(GOOD + SMP + "\n", 4))

    def test_missing_duplicate_or_misordered_lines_are_rejected(self):
        self.assertIsNotNone(check_evidence(log(ok(), isolation(), "WOLFOS_BOOT_OK"), 1))
        self.assertIsNotNone(check_evidence(log(begin(), "WOLFOS_BOOT_OK"), 1))
        self.assertIsNotNone(check_evidence(log(begin(), ok()), 1))
        self.assertIsNotNone(check_evidence(log(ok(), begin(), "WOLFOS_BOOT_OK"), 1))
        self.assertIsNotNone(check_evidence(GOOD + ok() + "\n", 1))
        self.assertIsNotNone(check_evidence(GOOD + "WOLFOS_VTD_IR_OK bdf=00:03.0\n", 1))

    def test_wrong_counts_or_fault_details_are_rejected(self):
        for bad in (
            ok(remapped=7),
            ok(retargeted=3),
            ok(stale=1),
            ok(sid_reason="0x22"),
            ok(absent_reason="0x26"),
            ok(absent_index=0),
            ok(over_index=255),
            ok(delivered=12),
            ok(eoi=12),
            ok(ire=1),
            ok(frames=0),
            ok(latched=2),
        ):
            self.assertIsNotNone(check_evidence(log(begin(), bad, isolation(), "WOLFOS_BOOT_OK"), 1), bad)

    def test_every_invalidation_must_be_completed_by_a_wait(self):
        self.assertIsNotNone(check_evidence(log(begin(), ok(waits=6), isolation(), "WOLFOS_BOOT_OK"), 1))
        self.assertIsNotNone(
            check_evidence(log(begin(), ok(invalidations=5, waits=5), isolation(), "WOLFOS_BOOT_OK"), 1)
        )

    def test_source_id_must_be_the_functions_own(self):
        self.assertIsNotNone(
            check_evidence(log(begin(sid="0x0010"), ok(sid="0x0010"), isolation(), "WOLFOS_BOOT_OK"), 1)
        )
        self.assertIsNotNone(check_evidence(log(begin(), ok(sid="0x0010"), isolation(), "WOLFOS_BOOT_OK"), 1))
        self.assertIsNotNone(
            check_evidence(log(begin(), ok(bdf="00:04.0", sid="0x0020"), isolation(), "WOLFOS_BOOT_OK"), 1)
        )

    def test_unit_must_report_queued_invalidation_and_remapping(self):
        self.assertIsNotNone(check_evidence(log(begin(ecap="0xf00f40"), ok(), isolation(), "WOLFOS_BOOT_OK"), 1))
        self.assertIsNotNone(check_evidence(log(begin(ecap="0xf00f42"), ok(), isolation(), "WOLFOS_BOOT_OK"), 1))
        self.assertIsNotNone(check_evidence(log(begin(records=0), ok(), isolation(), "WOLFOS_BOOT_OK"), 1))

    def test_errors_and_faults_are_rejected(self):
        for marker in (
            "WOLFOS_VTD_IR_ERROR reason=x",
            "WOLFOS_VTD_IR_TEST_FAILED",
            "WOLFOS_EXCEPTION_GP vector=13",
            "WOLFOS_PANIC",
        ):
            self.assertIsNotNone(check_evidence(GOOD + marker + "\n", 1))

    def test_isolation_evidence_must_show_remapping_alone(self):
        def with_isolation(line):
            return log(begin(), ok(), line, "WOLFOS_BOOT_OK")

        self.assertIsNone(check_evidence(with_isolation(isolation()), 1))
        self.assertIsNotNone(check_evidence(log(begin(), ok(), "WOLFOS_BOOT_OK"), 1))
        for bad in (
            isolation(bdf="00:04.0"),
            isolation(before="001000"),
            isolation(live="000000"),
            isolation(live="011000"),
            isolation(live="101000"),
            isolation(permits=1),
            isolation(missing="none"),
            isolation(after="001000"),
        ):
            self.assertIsNotNone(check_evidence(with_isolation(bad), 1), bad)
        self.assertIsNotNone(
            check_evidence(log(begin(), isolation(), ok(), "WOLFOS_BOOT_OK"), 1)
        )
        self.assertIsNotNone(check_evidence(GOOD + isolation() + "\n", 1))

    def test_boot_must_finish_after_the_proof(self):
        self.assertIsNotNone(check_evidence(log("WOLFOS_BOOT_OK", begin(), ok()), 1))

    def test_unit_is_created_before_the_device_it_covers(self):
        command = qemu_command(Path("w.iso"), Path("s.log"), 4)
        unit = command.index("intel-iommu,aw-bits=48,intremap=on,caching-mode=on")
        self.assertLess(unit, command.index("edu"))
        self.assertIn("isa-debug-exit,iobase=0xf4,iosize=0x04", command)
        self.assertEqual(command[command.index("-smp") + 1], "4")


if __name__ == "__main__":
    unittest.main()
