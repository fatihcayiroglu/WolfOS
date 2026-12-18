import unittest

import ap_stack_overflow_smoke as smoke

OK = ("WOLFOS_AP_STACK_OVERFLOW_OK cpu=1 vector=8 error=0 cr2_guard_offset=0xff8"
      " saved_rsp_bottom_offset=0x0 handler_on_ist=1")
GOOD = "\n".join(["WOLFOS_BOOT_START", smoke.GUARD, "WOLFOS_SMP_STACK_OK total=4 switched=3 stack_kib=32", OK, ""])


class OverflowTests(unittest.TestCase):
    def test_the_expected_report_passes(self):
        self.assertTrue(smoke.validate(GOOD, 33))

    def test_any_mismatch_fails(self):
        for output, code in (
            (GOOD, 1),
            (GOOD.replace(OK + "\n", ""), 33),
            (GOOD + OK + "\n", 33),
            (GOOD.replace(smoke.GUARD + "\n", ""), 33),
            (GOOD.replace("guarded=3 refused=0 first_refusal=none", "guarded=2 refused=1 first_refusal=huge_leaf"), 33),
            (GOOD.replace("cpu=1", "cpu=0"), 33),
            (GOOD.replace("cr2_guard_offset=0xff8", "cr2_guard_offset=0x1000"), 33),
            (GOOD.replace("cr2_guard_offset=0xff8", "cr2_guard_offset=0xff9"), 33),
            (GOOD.replace("saved_rsp_bottom_offset=0x0", "saved_rsp_bottom_offset=0x18"), 33),
            (GOOD.replace("handler_on_ist=1", "handler_on_ist=0"), 33),
            (GOOD.replace("vector=8 error=0", "vector=14 error=0"), 33),
            (GOOD + "WOLFOS_AP_STACK_OVERFLOW_FAIL reason=no_double_fault\n", 33),
            (GOOD + "WOLFOS_EXCEPTION_DF vector=8 error=0x0 rip=0\n", 33),
        ):
            with self.subTest(output=output, code=code):
                self.assertFalse(smoke.validate(output, code))


if __name__ == "__main__":
    unittest.main()
