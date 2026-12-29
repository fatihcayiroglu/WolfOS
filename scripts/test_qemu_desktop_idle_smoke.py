import unittest

from qemu_desktop_idle_smoke import check_clock, check_shares

LINE = "WOLFOS_IDLE_CLOCK naps=30 slept_past=2300 ticks=3000 ms=30010\r\n"


class Idle(unittest.TestCase):
    def test_a_clock_that_kept_time_passes(self):
        self.assertIsNone(check_clock(LINE, 24))

    def test_no_sleep_or_a_wrong_clock_fails(self):
        for old, new in (("naps=30", "naps=0"), ("past=2300", "past=300"), ("ticks=3000", "ticks=2900"),
                         ("ticks=3000", "ticks=3100"), ("ms=30010", "ms=0"), (LINE, "")):
            self.assertIsNotNone(check_clock(LINE.replace(old, new), 24), new)

    def test_shares(self):
        self.assertIsNone(check_shares([0.3, 0.0], [3.0, 99.0]))
        for alone, beside in (([100, 0], [3, 99]), ([0, 100], [3, 99]), ([1, 0], [99, 99]), ([1, 0], [3, 20]), ([1], [3, 99])):
            self.assertIsNotNone(check_shares(alone, beside))


if __name__ == "__main__":
    unittest.main()
