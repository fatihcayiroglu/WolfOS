import struct
import unittest

from qemu_desktop_touchpad_smoke import differ, moves
from usbredir_touchpad_device import CERTIFICATE, PAD, REPORT, reports


def items(data):
    at = 0
    while at < len(data):
        size = (0, 1, 2, 4)[data[at] & 3]
        yield data[at] & 0xfc, int.from_bytes(data[at + 1:at + 1 + size], "little")
        at += 1 + size


class Touchpad(unittest.TestCase):
    def test_the_descriptor_is_as_long_as_its_reports(self):
        ident, size, count, bits, open_collections = 0, 0, 0, {}, 0
        for tag, value in items(REPORT):
            if tag == 0x84:
                ident = value
            elif tag == 0x74:
                size = value
            elif tag == 0x94:
                count = value
            elif tag in (0x80, 0xb0):
                bits[ident] = bits.get(ident, 0) + size * count
            open_collections += (tag == 0xa0) - (tag == 0xc0)
        self.assertEqual(open_collections, 0)
        self.assertEqual(bits, {1: 24, PAD: 8 * (len(reports([], False, 0)[0]) - 1), 5: 8, CERTIFICATE: 2048, 7: 16})

    def test_three_fingers_take_two_reports(self):
        first, second = reports([(0, 10, 20), (1, 30, 40), (2, None, None)], True, 5)
        self.assertEqual(first, struct.pack("<BBHHBHHHB", PAD, 3, 40, 133, 7, 120, 266, 5, 3 | 0x80))
        self.assertEqual(second, struct.pack("<BBHHBHHHB", PAD, 9, 0, 0, 0, 0, 0, 5, 0x80))
        self.assertEqual(len(reports([], False, 0)), 1)

    def test_pictures_and_moves(self):
        picture = b"P6\n2 2\n255\n" + bytes(12)
        self.assertEqual(differ(picture, picture), 0)
        self.assertEqual(differ(picture, picture[:-1] + b"\1"), 0.25)
        with self.assertRaises(ValueError):
            differ(picture, b"P6\n1 1\n255\n" + bytes(3))
        text = "WOLFOS_DESKTOP_MOVED window=7 x=1 y=48\r\nWOLFOS_DESKTOP_MOVED window=2 x=3 y=4\r\n"
        self.assertEqual(moves(text), [(1, 48)])


if __name__ == "__main__":
    unittest.main()
