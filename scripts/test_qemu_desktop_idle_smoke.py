import unittest

from qemu_desktop_idle_smoke import check_bells, check_clock, check_shares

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

    def test_bells(self):
        text = ("WOLFOS_DEVICE_BELL name=xhci by=msix vector=0xd0 cpu=0 permits=1\r\n"
                "WOLFOS_DEVICE_BELL name=e1000e by=msi vector=0xd1 cpu=0 permits=1\r\n"
                "WOLFOS_DEVICE_CLOSED name=e1000e domain=2 mappings_revoked=14 detached=1 bus_master_left=0\r\n"
                "WOLFOS_DEVICE_CLOSED name=xhci domain=1 mappings_revoked=95 detached=1 bus_master_left=0\r\n")
        self.assertIsNone(check_bells(text, [0.08, 0.1]))
        self.assertIsNotNone(check_bells(text, [0.08, 0.9]))
        self.assertIsNotNone(check_bells(text, []))
        for old, new in (("name=xhci by", "name=nvme by"), ("0xd1", "0xd0"), ("permits=1", "permits=0"),
                         ("WOLFOS_DEVICE_CLOSED name=xhci", ""), ("\r\n", "\r\nWOLFOS_DEVICE_BELL_SILENT vector=0xd0 rings=1\r\n")):
            self.assertIsNotNone(check_bells(text.replace(old, new, 1), [0.08]), new)


if __name__ == "__main__":
    unittest.main()
