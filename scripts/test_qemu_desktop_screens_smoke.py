import unittest

import desktop_look as look
from qemu_desktop_screens_smoke import ADAPTER, FIRST, SECOND, SIZES, bare, blank, inside, part, shape, upright, whole

BG = bytes(look.NIGHT["ground"])


class DesktopScreensTests(unittest.TestCase):
    def row(self, line, pattern=FIRST):
        return pattern.search(line).groups()

    def test_lines_are_told_apart_by_screen(self):
        one = "WOLFOS_DESKTOP_SCREEN screen=1 size=1280x800 logical=1280x800 left=0 percent=100\r\n"
        two = "WOLFOS_DESKTOP_SCREEN screen=2 size=off\r\n"
        self.assertEqual(self.row(one), ("1", "1280x800", "1280", "800", "0", "100", ""))
        turned = one.replace("percent=100", "percent=100 top=-20 turn=90 inset=3x0")
        self.assertEqual(self.row(turned)[5:], ("100", " top=-20 turn=90 inset=3x0"))
        self.assertIsNone(FIRST.search(one.replace("percent=100", "percent=100 odd=1")))
        self.assertIsNone(FIRST.search(two))
        self.assertEqual(self.row(one + two, SECOND)[:3], ("2", "off", None))
        self.assertIsNone(FIRST.search(one[:-2]), "a line cut short is not one")
        adapter = "WOLFOS_DESKTOP_ADAPTER screen=2 size=1280x720 offered=0xff mm=325x203 dma=0\n"
        self.assertEqual(ADAPTER.findall(adapter + adapter.replace("dma=0", "dma=1")), [("2", "1280x720", "ff", "325", "203")])
        self.assertEqual(len(set(SIZES)), 12)

    def test_a_capture_must_have_the_size_the_desktop_says(self):
        row = self.row("WOLFOS_DESKTOP_SCREEN screen=1 size=6x4 logical=6x4 left=0 percent=100\n")
        shot = (6, 4, BG * 24)
        self.assertIs(whole(shot, row), shot)
        with self.assertRaisesRegex(ValueError, "captured 4x6"):
            whole((4, 6, BG * 24), row)

    def test_a_turned_capture_is_read_upright(self):
        # A screen turned clockwise shows the top of the picture at its right.
        a, b, c, d, e, f = (bytes([n] * 3) for n in range(6))
        picture = (3, 2, a + b + c + d + e + f)
        self.assertEqual(upright(picture, 0), picture)
        self.assertEqual(upright((2, 3, d + a + e + b + f + c), 90), picture)
        self.assertEqual(upright((3, 2, f + e + d + c + b + a), 180), picture)
        self.assertEqual(upright((2, 3, c + f + b + e + a + d), 270), picture)
        self.assertEqual(part(picture, 1, 0, 2, 2), [b + c, e + f])

    def test_a_terminal_begins_at_its_first_ground(self):
        ink = bytes(look.TERMINAL)
        row = BG * 2 + ink * 3 + BG
        self.assertEqual(inside((6, 3, BG * 6 + BG[:1] * 3 + ink + BG * 4 + row), 3), (2, 2))
        with self.assertRaises(ValueError):
            inside((6, 1, BG * 6), 3)

    def test_blank_means_every_pixel(self):
        empty = bare((640, 480, b""))
        self.assertTrue(blank(empty))
        self.assertFalse(blank((640, 480, empty[2][:-3] + b"\0\0\0")))
        self.assertFalse(blank((640, 480, empty[2][:-3])))
        self.assertFalse(blank(bare(empty, bars=True)))

    def test_a_shape_is_what_differs_from_the_ground(self):
        width, height, data = bare((640, 480, b""), bars=True)
        self.assertFalse(any(map(any, shape((width, height, data), 0, 0, 20, 10))))
        at = (5 * width + 7) * 3
        marked = shape((width, height, data[:at] + b"\xff\xa0\x40" + data[at + 3:]), 0, 0, 20, 10)
        self.assertEqual([(x, y) for y, row in enumerate(marked) for x, on in enumerate(row) if on], [(7, 5)])


if __name__ == "__main__":
    unittest.main()
