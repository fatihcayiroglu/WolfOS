import unittest

from qemu_desktop_screens_smoke import ADAPTER, FIRST, SECOND, SIZES, blank, inside
from qemu_desktop_viewport_smoke import BG


class DesktopScreensTests(unittest.TestCase):
    def row(self, line, pattern=FIRST):
        return pattern.search(line).groups()

    def test_lines_are_told_apart_by_screen(self):
        one = "WOLFOS_DESKTOP_SCREEN screen=1 size=1280x800 logical=800x600 left=0 physical=240,100:800x600\r\n"
        two = "WOLFOS_DESKTOP_SCREEN screen=2 size=off\r\n"
        self.assertEqual(self.row(one), ("1", "1280x800", "800", "600", "0", "240", "100", "800", "600"))
        self.assertIsNone(FIRST.search(two))
        self.assertEqual(self.row(one + two, SECOND)[:3], ("2", "off", None))
        self.assertIsNone(FIRST.search(one[:-10]), "a line cut short is not one")
        adapter = "WOLFOS_DESKTOP_ADAPTER screen=2 size=1280x720 offered=0xff dma=0\n"
        self.assertEqual(ADAPTER.findall(adapter + adapter.replace("dma=0", "dma=1")), [("2", "1280x720", "ff")])
        self.assertEqual(len(set(SIZES)), 9)

    def test_the_border_is_cut_off_only_if_it_is_background(self):
        line = "WOLFOS_DESKTOP_SCREEN screen=1 size=6x4 logical=2x2 left=0 physical=2,1:2x2\n"
        inner = bytes(range(12))
        side = BG * 2
        data = BG * 6 + side + inner[:6] + side + side + inner[6:] + side + BG * 6
        self.assertEqual(inside((6, 4, data), self.row(line)), (2, 2, inner))
        for at in (0, 6 * 3, 11 * 3, len(data) - 1):
            bad = bytearray(data)
            bad[at] ^= 1
            with self.assertRaisesRegex(ValueError, "not background"):
                inside((6, 4, bytes(bad)), self.row(line))
        with self.assertRaisesRegex(ValueError, "captured"):
            inside((4, 6, data), self.row(line))
        whole = self.row(line.replace("2,1:2x2", "0,0:6x4"))
        self.assertEqual(inside((6, 4, data), whole), (6, 4, data))

    def test_blank_means_every_pixel(self):
        self.assertTrue(blank((3, 2, BG * 6)))
        self.assertFalse(blank((3, 2, BG * 5 + b"\0\0\0")))
        self.assertFalse(blank((3, 2, BG * 5)))


if __name__ == "__main__":
    unittest.main()
