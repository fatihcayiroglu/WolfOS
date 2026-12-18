import unittest

from hhdm_stack_alias_evidence import PAGES, STACKS, validate_hhdm_stack_alias_evidence

GOOD = "WOLFOS_HHDM_STACK_ALIAS cr0_wp=1 stacks=514 read_only_pages=3365 split_1g=1 split_2m=3 first_refusal=none"


class HhdmStackAliasEvidence(unittest.TestCase):
    def test_counts_match_the_stack_layout(self):
        self.assertEqual(STACKS, 2 + 2 * 256)
        self.assertEqual(PAGES, 3365)

    def test_complete_line_passes(self):
        self.assertIsNone(validate_hhdm_stack_alias_evidence("before\n" + GOOD + "\nafter"))
        self.assertIsNone(validate_hhdm_stack_alias_evidence(GOOD.replace("split_1g=1 split_2m=3", "split_1g=0 split_2m=0")))

    def assertRefused(self, output):
        self.assertIsNotNone(validate_hhdm_stack_alias_evidence(output))

    def test_line_is_required_exactly_once(self):
        self.assertRefused("")
        self.assertRefused(GOOD + "\n" + GOOD)

    def test_every_fixed_field_is_exact(self):
        for old, new in (
            ("cr0_wp=1", "cr0_wp=0"),
            ("stacks=514", "stacks=513"),
            ("read_only_pages=3365", "read_only_pages=3364"),
            ("first_refusal=none", "first_refusal=alias_not_mapped"),
            ("first_refusal=none", "first_refusal=write_protect_off"),
            ("split_2m=3", "split_2m=x"),
        ):
            with self.subTest(old=old, new=new):
                self.assertRefused(GOOD.replace(old, new))

    def test_trailing_text_is_refused(self):
        self.assertRefused(GOOD + " extra=1")

    def test_split_counts_are_bounded(self):
        self.assertRefused(GOOD.replace("split_1g=1 split_2m=3", "split_1g=2 split_2m=1"))
        self.assertRefused(GOOD.replace("split_2m=3", "split_2m=3366").replace("split_1g=1", "split_1g=0"))


if __name__ == "__main__":
    unittest.main()
