import unittest

from qemu_desktop_pictures_smoke import STATUS, places


def picture(width, height, seed):
    return width, height, bytes((x * 7 + y * 13 + seed * x * y) % 251 for y in range(height) for x in range(width * 3))


def screen(width, height, shown, left, top):
    w, h, data = shown
    out = bytearray(width * height * 3)
    for y in range(h):
        at = ((top + y) * width + left) * 3
        out[at:at + w * 3] = data[y * w * 3:(y + 1) * w * 3]
    return width, height, bytes(out)


class PicturesSmokeTests(unittest.TestCase):
    def test_a_picture_is_found_where_it_is(self):
        shown = picture(40, STATUS + 20, 3)
        shot = screen(100, 120, shown, 17, 9)
        self.assertEqual(places(shot, shown), [(17, 9)])
        self.assertEqual(places(shot, picture(40, STATUS + 20, 5)), [])

    def test_only_the_status_bar_may_differ(self):
        shown = picture(40, STATUS + 20, 3)
        for row, found in ((STATUS - 1, 1), (STATUS, 0), (STATUS + 19, 0)):
            width, height, data = screen(100, 120, shown, 17, 9)
            at = ((9 + row) * width + 20) * 3
            changed = width, height, data[:at] + bytes([data[at] ^ 1]) + data[at + 1:]
            self.assertEqual(len(places(changed, shown)), found, row)


if __name__ == "__main__":
    unittest.main()
