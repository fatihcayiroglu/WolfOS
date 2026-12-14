import unittest

import topology_smoke as smoke

GOOD = "WOLFOS_AP_STACK_GUARD slots=3 guarded=3 refused=0 first_refusal=none guard_kib=4 hhdm_alias=unguarded"


class GuardReportTests(unittest.TestCase):
    def test_every_ap_slot_guarded_passes(self):
        self.assertTrue(smoke.validate_guards("WOLFOS_BOOT_START\n" + GOOD + "\nWOLFOS_BOOT_OK\n"))

    def test_any_mismatch_fails(self):
        for output in (
            "",
            GOOD + "\n" + GOOD,
            GOOD.replace("guarded=3", "guarded=2"),
            GOOD.replace("refused=0 first_refusal=none", "refused=1 first_refusal=huge_leaf"),
            GOOD.replace("refused=0", "refused=1"),
            GOOD.replace("first_refusal=none", "first_refusal=readback"),
            GOOD.replace("slots=3 guarded=3", "slots=2 guarded=2"),
            GOOD.replace("guard_kib=4", "guard_kib=0"),
            GOOD.replace(" hhdm_alias=unguarded", ""),
            GOOD.replace("hhdm_alias=unguarded", "hhdm_alias=guarded"),
            GOOD + " extra=1",
        ):
            with self.subTest(output=output):
                self.assertFalse(smoke.validate_guards(output))

    def test_a_single_cpu_boot_has_no_slots(self):
        one = GOOD.replace("slots=3 guarded=3", "slots=0 guarded=0")
        self.assertTrue(smoke.validate_guards(one, aps=0))
        self.assertFalse(smoke.validate_guards(one))


if __name__ == "__main__":
    unittest.main()
