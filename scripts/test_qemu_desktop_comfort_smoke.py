import unittest

from qemu_desktop_comfort_smoke import CLOSE, STATUS, apart, below, coloured, pixels


def picture(width, height, *dots):
    data = bytearray(b"\x20" * (width * height * 3))
    for x, y, colour in dots:
        data[(y * width + x) * 3:(y * width + x) * 3 + 3] = colour
    return width, height, bytes(data)


class DesktopComfortTests(unittest.TestCase):
    def test_only_what_is_no_grey_has_a_colour(self):
        self.assertEqual(coloured(picture(8, 8)), 0)
        self.assertEqual(coloured(picture(8, 8, (1, 1, b"\x40\x40\x40"), (2, 5, CLOSE), (3, 5, b"\x20\x20\x21"))), 2)

    def test_pixels_are_counted_whole(self):
        # The same three bytes across two pixels are no pixel of the colour.
        across = picture(8, 8, (1, 1, bytes((0, CLOSE[0], CLOSE[1]))), (2, 1, bytes((CLOSE[2], 0, 0))))
        self.assertEqual(pixels(across, CLOSE), 0)
        self.assertEqual(pixels(picture(8, 8, (1, 1, CLOSE), (7, 7, CLOSE)), CLOSE), 2)

    def test_where_two_pictures_differ(self):
        self.assertIsNone(apart(picture(9, 7), picture(9, 7)))
        self.assertEqual(apart(picture(9, 7), picture(9, 7, (3, 2, CLOSE), (5, 6, CLOSE))), (3, 2, 6, 7))

    def test_the_status_bar_is_left_out(self):
        clock, window = (4, STATUS - 1, CLOSE), (4, STATUS, CLOSE)
        self.assertEqual(below(picture(9, STATUS + 5, clock)), below(picture(9, STATUS + 5)))
        self.assertEqual(pixels(below(picture(9, STATUS + 5, clock, window)), CLOSE), 1)


if __name__ == "__main__":
    unittest.main()
