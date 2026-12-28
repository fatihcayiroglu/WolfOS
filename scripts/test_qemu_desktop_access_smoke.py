import random
import unittest

from qemu_desktop_access_smoke import CALC, CALC_KEYS, EQUALS, extent, fine_places, key_place, window_corner

GROUND, INK = b"\x10\x18\x20", b"\xf0\xf0\xf0"


def picture(width, height, ink):
    """`ink` pixels, by place, on the ground."""
    return width, height, b"".join(ink.get((x, y), GROUND) for y in range(height) for x in range(width))


class Access(unittest.TestCase):
    def test_a_key_is_inside_the_calculator_and_alone_there(self):
        places = [key_place(key) for key in CALC_KEYS]
        self.assertEqual(len(set(places)), 20)
        self.assertTrue(all(0 < x < CALC[0] and 76 < y < CALC[1] for x, y in places))
        # As in `user/apps/calc.rs::place`.
        self.assertEqual((key_place("C"), key_place("=")), ((31, 103), (199, 299)))

    def test_the_window_is_found_by_its_key_at_every_scale(self):
        for percent in (75, 100, 125, 200, 400):
            x, y = key_place("=")
            left, top = 40, 30
            box = [round(at * percent / 100) for at in (left + x - 25, top + y - 21, left + x + 25, top + y + 21)]
            ink = {(px, py): EQUALS for px in range(box[0], box[2]) for py in (box[1], box[3] - 1)}
            shot = picture(box[2] + 3, box[3] + 3, ink)
            found = window_corner(shot, percent)
            self.assertTrue(abs(found[0] - left) <= 1 and abs(found[1] - top) <= 1, (percent, found))
        with self.assertRaisesRegex(ValueError, "no pixel"):
            extent(picture(8, 8, {}), EQUALS)

    def test_a_magnified_part_has_to_be_there_once_and_exactly(self):
        at = random.Random(1)
        fine = picture(64, 48, {(at.randrange(64), at.randrange(48)): INK for _ in range(300)})
        part = (20, 16, b"".join(fine[2][(y * 64 + 9) * 3:(y * 64 + 29) * 3] for y in range(12, 28)))
        self.assertEqual(fine_places(fine, part), (9, 12))
        with self.assertRaisesRegex(ValueError, "is at \\[\\]"):
            fine_places(fine, (20, 16, part[2][:-3] + INK))
        with self.assertRaisesRegex(ValueError, "of the finer desktop"):
            fine_places(picture(64, 48, {}), picture(20, 16, {}))


if __name__ == "__main__":
    unittest.main()
