import unittest

from qemu_desktop_device_smoke import LINE, chassis, eisa, portable_parts


class Tables(unittest.TestCase):
    def test_the_case_is_a_whole_structure(self):
        table = chassis(0x0a)
        self.assertEqual((table[0], table[1], table[5]), (3, 22, 0x8a))
        self.assertTrue(table[22:].endswith(b"\0\0"))

    def test_ids_are_written_as_acpi_does(self):
        self.assertEqual(eisa("PNP0C0A"), bytes([0x41, 0xD0, 0x0C, 0x0A]))
        self.assertIn(eisa("PNP0C0D"), portable_parts())

    def test_the_line_ends_either_way(self):
        line = ("WOLFOS_MACHINE_PROFILE kind=laptop source=chassis smbios=ok structures=9 chassis=0x0a "
                "power_profile=0 battery=1 lid=unknown hypervisor=0")
        for end in ("\n", "\r\n"):
            self.assertEqual(LINE.search(line + end)[1], "laptop")
        self.assertIsNone(LINE.search(line))


if __name__ == "__main__":
    unittest.main()
