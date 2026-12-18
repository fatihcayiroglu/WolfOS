import unittest

import bsp_ist_overflow_smoke as smoke

OK = ("WOLFOS_BSP_IST_OVERFLOW_OK vector=8 error=0 cr2_ist_guard_offset=0xff8"
      " saved_rsp_ist_bottom_offset=0x0 handler_on_fresh_ist=1 double_faults=2")
GOOD = "\n".join(["WOLFOS: Rust kernel entered", "WOLFOS_IDT_OK", smoke.IST_GUARD, smoke.STACK_GUARD, OK, ""])


class BspIstOverflowTests(unittest.TestCase):
    def test_the_expected_report_passes(self):
        self.assertTrue(smoke.validate(GOOD, 33))

    def test_any_mismatch_fails(self):
        for output, code in (
            (GOOD, 1),
            (GOOD.replace(OK + "\n", ""), 33),
            (GOOD + OK + "\n", 33),
            (GOOD.replace(smoke.IST_GUARD + "\n", ""), 33),
            (GOOD.replace(smoke.STACK_GUARD + "\n", ""), 33),
            (GOOD.replace(smoke.IST_GUARD + "\n" + smoke.STACK_GUARD,
                          smoke.STACK_GUARD + "\n" + smoke.IST_GUARD), 33),
            (GOOD.replace(smoke.STACK_GUARD + "\n" + OK, OK + "\n" + smoke.STACK_GUARD), 33),
            (GOOD.replace("WOLFOS_BSP_IST_GUARD guarded=1 first_refusal=none",
                          "WOLFOS_BSP_IST_GUARD guarded=0 first_refusal=huge_leaf"), 33),
            (GOOD.replace("ist_kib=20", "ist_kib=16"), 33),
            (GOOD.replace("cr2_ist_guard_offset=0xff8", "cr2_ist_guard_offset=0x1000"), 33),
            (GOOD.replace("cr2_ist_guard_offset=0xff8", "cr2_ist_guard_offset=0xff9"), 33),
            (GOOD.replace("saved_rsp_ist_bottom_offset=0x0", "saved_rsp_ist_bottom_offset=0x18"), 33),
            (GOOD.replace("handler_on_fresh_ist=1", "handler_on_fresh_ist=0"), 33),
            (GOOD.replace("double_faults=2", "double_faults=1"), 33),
            (GOOD.replace("vector=8 error=0", "vector=14 error=0"), 33),
            (GOOD + "WOLFOS_BSP_IST_OVERFLOW_FAIL reason=cr2_outside_ist_guard\n", 33),
            (GOOD + "WOLFOS_BSP_STACK_OVERFLOW_OK vector=8 error=0\n", 33),
            (GOOD + "WOLFOS_EXCEPTION_DF vector=8 error=0x0 rip=0\n", 33),
        ):
            with self.subTest(output=output, code=code):
                self.assertFalse(smoke.validate(output, code))


if __name__ == "__main__":
    unittest.main()
