import unittest

from pictures import read_png, write_png
from qemu_desktop_pictures_smoke import LARGE, ROOM, STATUS, crop, large, places
from wolffs_image import ROOT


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

    def test_a_saved_picture_must_be_whole(self):
        shown = picture(23, 9, 3)
        file = write_png(*shown)
        self.assertEqual(read_png(file), shown)
        # Every filter, as another program writes them.
        self.assertEqual(read_png((ROOT / "model/src/testdata/colour.png").read_bytes())[:2], (43, 27))
        for bad in (file[:-1], file + b"x", file[:60] + bytes([file[60] ^ 1]) + file[61:], b"BM" + file):
            self.assertRaises((ValueError, KeyError), read_png, bad)

    def test_the_large_picture_is_the_small_one_four_times(self):
        big, small = large()
        self.assertEqual((big[:2], small[:2]), (LARGE, ROOM))
        self.assertEqual(crop(big, 4 * 700, 4 * 500, 4, 4)[2], crop(small, 700, 500, 1, 1)[2] * 16)


if __name__ == "__main__":
    unittest.main()
