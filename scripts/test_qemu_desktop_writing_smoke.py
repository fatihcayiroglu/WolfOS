import unittest

from qemu_desktop_writing_smoke import EDITED, NAMES, keys


class DesktopWritingTests(unittest.TestCase):
    def test_words_that_name_a_key_are_one(self):
        self.assertEqual(keys("ni spc ret"), ["n", "i", "spc", "ret"])
        self.assertEqual(keys("backspace n"), ["backspace", "n"])

    def test_every_name_is_also_edited_and_fits_a_folder(self):
        for _, _, name in NAMES:
            self.assertIn(name, EDITED)
            self.assertLessEqual(len(name.encode()), 32)


if __name__ == "__main__":
    unittest.main()
