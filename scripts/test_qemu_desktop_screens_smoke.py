import unittest

from qemu_desktop_screens_smoke import ADAPTER, FIRST, SECOND, SIZES, blank, whole
from qemu_desktop_viewport_smoke import BG


class DesktopScreensTests(unittest.TestCase):
    def row(self, line, pattern=FIRST):
        return pattern.search(line).groups()

    def test_lines_are_told_apart_by_screen(self):
        one = "WOLFOS_DESKTOP_SCREEN screen=1 size=1280x800 logical=1280x800 left=0 percent=100\r\n"
        two = "WOLFOS_DESKTOP_SCREEN screen=2 size=off\r\n"
        self.assertEqual(self.row(one), ("1", "1280x800", "1280", "800", "0", "100"))
        self.assertIsNone(FIRST.search(two))
        self.assertEqual(self.row(one + two, SECOND)[:3], ("2", "off", None))
        self.assertIsNone(FIRST.search(one[:-2]), "a line cut short is not one")
        adapter = "WOLFOS_DESKTOP_ADAPTER screen=2 size=1280x720 offered=0xff dma=0\n"
        self.assertEqual(ADAPTER.findall(adapter + adapter.replace("dma=0", "dma=1")), [("2", "1280x720", "ff")])
        self.assertEqual(len(set(SIZES)), 12)

    def test_a_capture_must_have_the_size_the_desktop_says(self):
        row = self.row("WOLFOS_DESKTOP_SCREEN screen=1 size=6x4 logical=6x4 left=0 percent=100\n")
        shot = (6, 4, BG * 24)
        self.assertIs(whole(shot, row), shot)
        with self.assertRaisesRegex(ValueError, "captured 4x6"):
            whole((4, 6, BG * 24), row)

    def test_blank_means_every_pixel(self):
        self.assertTrue(blank((3, 2, BG * 6)))
        self.assertFalse(blank((3, 2, BG * 5 + b"\0\0\0")))
        self.assertFalse(blank((3, 2, BG * 5)))


if __name__ == "__main__":
    unittest.main()
