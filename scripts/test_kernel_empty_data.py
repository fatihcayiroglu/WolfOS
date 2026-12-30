"""Tests for the check that no static of zeros is stored in the kernel."""
import unittest

from kernel_empty_data import LARGE, empty, room

SECTIONS = """
  [ 1] .text             PROGBITS        ffffffff80000000 000000 000100 00  AX  0   0 16
  [ 2] .data             PROGBITS        ffffffff80001000 000100 140000 00  WA  0   0 16
  [ 3] .bss              NOBITS          ffffffff80200000 030100 900000 00  WA  0   0 16
"""
SYMBOLS = """
     1: ffffffff80001000 524288 OBJECT  LOCAL  DEFAULT    2 MARKED
     2: ffffffff80081000 524288 OBJECT  LOCAL  DEFAULT    2 TABLE
     3: ffffffff80101000  4096 OBJECT  LOCAL  DEFAULT    2 SMALL
     4: ffffffff80200000 0x900000 OBJECT  LOCAL  DEFAULT    3 ZEROS
     5: ffffffff80000000 65536 FUNC    LOCAL  DEFAULT    1 code
"""


class Tests(unittest.TestCase):
    def test_only_a_large_stored_static_of_zeros_is_found(self):
        image = bytearray(0x100 + 0x140000)
        image[0x100 + 7] = 2
        image[0x100 + LARGE:0x100 + 2 * LARGE] = b"\x01" * LARGE
        self.assertEqual(empty(bytes(image), SECTIONS, SYMBOLS), [(LARGE, 1, "MARKED")])

    def test_the_room_on_a_disk_is_read_from_its_layout(self):
        self.assertEqual(room("const OTHER: u32 = 1;\nconst KERNEL_OWN: u32 = 20_480;\n"), 10 << 20)


if __name__ == "__main__":
    unittest.main()
