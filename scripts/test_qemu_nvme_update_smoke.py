import unittest
from qemu_nvme_update_smoke import *


class UpdateProofTest(unittest.TestCase):
    def test_expected_transitions_never_change_old_image_or_data(self):
        before = seed_disk()
        staged = expect_phase(before, "stage")
        attempt = expect_phase(staged, "attempt")
        confirmed = expect_phase(attempt, "confirm")
        fallback = expect_phase(staged, "fallback")
        a, end = diskformat.SLOT_A
        data, _ = diskformat.DATA
        for disk in [staged, attempt, confirmed, fallback]:
            self.assertEqual(disk[a*B:(end+1)*B], before[a*B:(end+1)*B])
            self.assertEqual(disk[data*B:], before[data*B:])
        self.assertEqual(expect_phase(confirmed, "confirmed"), confirmed)
        self.assertNotEqual(staged, before)
        self.assertNotEqual(fallback, attempt)

    def test_trace_refuses_missing_duplicate_wrong_barriers_or_failure(self):
        exact = "WOLFOS_UPDATE_OK phase=stage reads=99 writes=13 flushes=3 production_keys=0 test_key=1\n"
        validate_trace(exact, 33, "stage")
        for log, exitcode in [(exact+exact,33), ("",33), (exact,1),
                              (exact.replace("flushes=3","flushes=2"),33),
                              (exact+"WOLFOS_UPDATE_TEST_FAILED\n",33),
                              (exact.replace("production_keys=0","production_keys=1"),33)]:
            with self.assertRaises(ValueError):
                validate_trace(log,exitcode,"stage")

    def test_attempt_requires_exact_single_copy_evidence(self):
        exact = "WOLFOS_UPDATE_OK phase=attempt reads=99 writes=1 flushes=1 production_keys=0 test_key=1\n"
        handoff = "WOLFOS_UPDATE_HANDOFF_OK bytes=5003 generation=3 executed=0\n"
        validate_trace(handoff + exact, 33, "attempt")
        for log in (exact, handoff * 2 + exact, handoff.replace("5003", "5002") + exact,
                    handoff.replace("executed=0", "executed=1") + exact,
                    handoff.replace("generation=3", "generation=2") + exact):
            with self.assertRaises(ValueError):
                validate_trace(log, 33, "attempt")


if __name__ == "__main__":
    unittest.main()
