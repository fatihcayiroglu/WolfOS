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


IST = ("WOLFOS_AP_IST_GUARD slots=3 guarded=3 refused=0 first_refusal=none ist_kib=20 guard_kib=4"
       " hhdm_alias=unguarded")


class IstGuardReportTests(unittest.TestCase):
    def test_every_ap_ist_guarded_passes(self):
        self.assertTrue(smoke.validate_ist_guards("\n".join([GOOD, IST, "WOLFOS_BOOT_OK"])))

    def test_any_mismatch_fails(self):
        for output in (
            GOOD,
            IST,
            "\n".join([IST, GOOD]),
            "\n".join([GOOD, IST, IST]),
            "\n".join([GOOD, IST.replace("guarded=3", "guarded=2")]),
            "\n".join([GOOD, IST.replace("refused=0", "refused=1")]),
            "\n".join([GOOD, IST.replace("first_refusal=none", "first_refusal=readback")]),
            "\n".join([GOOD, IST.replace("ist_kib=20", "ist_kib=16")]),
            "\n".join([GOOD, IST.replace("guard_kib=4", "guard_kib=0")]),
            "\n".join([GOOD, IST.replace("hhdm_alias=unguarded", "hhdm_alias=guarded")]),
            "\n".join([GOOD, IST + " extra=1"]),
        ):
            with self.subTest(output=output):
                self.assertFalse(smoke.validate_ist_guards(output))

    def test_a_single_cpu_boot_has_no_slots(self):
        one = "\n".join([GOOD.replace("slots=3 guarded=3", "slots=0 guarded=0"),
                         IST.replace("slots=3 guarded=3", "slots=0 guarded=0")])
        self.assertTrue(smoke.validate_ist_guards(one, aps=0))
        self.assertFalse(smoke.validate_ist_guards(one))


if __name__ == "__main__":
    unittest.main()
