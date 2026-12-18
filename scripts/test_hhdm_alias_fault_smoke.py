import unittest

from hhdm_alias_fault_smoke import BEGIN, OK, validate

ALIAS = "WOLFOS_HHDM_STACK_ALIAS cr0_wp=1 stacks=514 read_only_pages=3365 split_1g=0 split_2m=8 first_refusal=none"
PF = "WOLFOS_EXCEPTION_PF vector=14 address=Ok(VirtAddr(0xffff800000123000)) flags=PROTECTION_VIOLATION | CAUSED_BY_WRITE rip=VirtAddr(0xffffffff80012345)"
GOOD = "\n".join(("WOLFOS_PMM_OK", ALIAS, BEGIN, PF, OK, ""))


class HhdmAliasFaultSmoke(unittest.TestCase):
    def test_a_complete_run_passes(self):
        self.assertIsNone(validate(GOOD, 33))

    def test_qemu_must_exit_through_the_handler(self):
        self.assertIsNotNone(validate(GOOD, 1))

    def test_every_line_is_required(self):
        for line in (ALIAS, BEGIN, PF, OK):
            with self.subTest(line=line[:30]):
                self.assertIsNotNone(validate(GOOD.replace(line + "\n", ""), 33))

    def test_unprotected_aliases_fail(self):
        self.assertIsNotNone(validate(GOOD.replace("first_refusal=none", "first_refusal=alias_not_mapped"), 33))

    def test_a_kernel_failure_line_fails(self):
        self.assertIsNotNone(validate(GOOD + "WOLFOS_HHDM_ALIAS_FAULT_FAIL reason=frame_changed\n", 33))

    def test_order_and_counts_are_checked(self):
        self.assertIsNotNone(validate("\n".join(("WOLFOS_PMM_OK", ALIAS, PF, BEGIN, OK)), 33))
        self.assertIsNotNone(validate("\n".join(("WOLFOS_PMM_OK", ALIAS, BEGIN, PF, PF, OK)), 33))
        self.assertIsNotNone(validate("\n".join(("WOLFOS_PMM_OK", ALIAS, BEGIN, PF, OK, OK)), 33))

    def test_output_after_ok_fails(self):
        self.assertIsNotNone(validate(GOOD + "WOLFOS_BOOT_OK\n", 33))


if __name__ == "__main__":
    unittest.main()
