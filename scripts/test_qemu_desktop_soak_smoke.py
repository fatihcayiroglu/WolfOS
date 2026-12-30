"""Tests for what the rounds of the soak have to show."""
import unittest

from qemu_desktop_soak_smoke import steady


def rounds(*frames, disk=70):
    return [(n, disk) for n in frames]


class SoakTest(unittest.TestCase):
    def test_what_is_made_once_is_no_leak_and_what_goes_on_is(self):
        self.assertIsNone(steady(rounds(100, 90, 90, 92, 90), [5.0] * 5))
        self.assertIn("frames are missing after rounds (round, how many): [(3, 1)]", steady(rounds(100, 90, 89), [5.0] * 3))
        self.assertIn("(5, 4)", steady(rounds(100, 90, 90, 90, 86), [5.0] * 5))
        self.assertIn("only 2", steady(rounds(100, 90), [5.0] * 2))

    def test_the_disk_counts_too(self):
        self.assertIn("KiB of the disk are missing after rounds (round, how many): [(4, 6)]",
                      steady([*rounds(9, 9, 9), *rounds(9, disk=64)], [5.0] * 4))

        self.assertIn("[(2, 6), (3, 6)]", steady([(9, 70), *rounds(9, 9, disk=64)], [5.0] * 3))

    def test_the_end_may_not_be_much_slower(self):
        self.assertIsNone(steady(rounds(*[9] * 12), [5.0] * 10 + [60.0, 6.0]))
        self.assertIn("40.0 s at the end", steady(rounds(*[9] * 12), [5.0] * 9 + [40.0] * 3))


if __name__ == "__main__":
    unittest.main()
