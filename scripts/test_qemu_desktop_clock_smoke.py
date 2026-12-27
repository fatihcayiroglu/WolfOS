import unittest
from datetime import datetime

from qemu_desktop_clock_smoke import check_times, keys, said


class ClockTests(unittest.TestCase):
    def test_one_true_date_is_read(self):
        first, second = b"\0Friday 2027-01-01 05:44:50\n\0", b"Thursday 2026-12-31 14:30:20\n"
        known = set()
        self.assertEqual(said(first * 2, known), datetime(2027, 1, 1, 5, 44, 50))
        self.assertEqual(said(first + second, known), datetime(2026, 12, 31, 14, 30, 20))
        with self.assertRaisesRegex(ValueError, "one new"):
            said(first + second, known)
        for bad in (first + second, b"", b"Monday 2027-01-01 05:44:50", b"Friday 2027-02-30 05:44:50"):
            with self.assertRaises(ValueError):
                said(bad, set())

    def test_times_follow_the_zone_and_only_go_forward(self):
        good = [datetime(2026, 12, 31, 23, 59, 45), datetime(2027, 1, 1, 5, 44, 50), datetime(2026, 12, 31, 14, 30, 20)]
        self.assertEqual(check_times(good, (0, 345, -570), 50), [10, 15, 45])
        for times, zones, spent in ((good, (0, 330, -570), 50), (good, (0, 345, -570), 30), (good[::-1], (-570, 345, 0), 50),
                                    ([datetime(2026, 12, 31, 23, 59, 30)], (0,), 50)):
            with self.assertRaises(ValueError):
                check_times(times, zones, spent)

    def test_keys(self):
        self.assertEqual(keys("a +1:"), ("a", "spc", "shift-equal", "1", "shift-semicolon", "ret"))


if __name__ == "__main__":
    unittest.main()
