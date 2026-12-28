import unittest

from qemu_desktop_writing_smoke import EDITED, NAMES, arrow_rows, keys


class DesktopWritingTests(unittest.TestCase):
    def test_words_that_name_a_key_are_one(self):
        self.assertEqual(keys("ni spc ret"), ["n", "i", "spc", "ret"])
        self.assertEqual(keys("backspace n"), ["backspace", "n"])

    def test_the_pointer_is_measured_from_its_tip(self):
        pixels = bytearray(3 * 80 * 80)
        for y in range(12, 40):
            pixels[3 * (y * 80 + 11):3 * (y * 80 + 11) + 3] = b"\xff" * 3
        self.assertEqual(arrow_rows(pixels, 80, (10, 10)), 30)
        self.assertEqual(arrow_rows(bytes(3 * 80 * 80), 80, (10, 10)), 0)

    def test_every_name_is_also_edited_and_fits_a_folder(self):
        for _, _, name in NAMES:
            self.assertIn(name, EDITED)
            self.assertLessEqual(len(name.encode()), 32)


if __name__ == "__main__":
    unittest.main()
