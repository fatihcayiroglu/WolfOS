import re
import unittest

from qemu_desktop_sensors_smoke import TABLE, said


class Sensors(unittest.TestCase):
    def test_the_table_is_whole_and_its_checksum_right(self):
        for name in ("laptop", "operators"):
            table = bytes.fromhex(TABLE.with_name(f"{name}.aml.hex").read_text())
            self.assertEqual(int.from_bytes(table[4:8], "little"), len(table))
            self.assertEqual(sum(table) % 256, 0)
        self.assertEqual(table[:4], b"DSDT")

    def test_a_reading_is_matched_whole(self):
        line = ("WOLFOS_SENSORS_READ charge=Some((57, Discharging, Some(136), false)) adapter=Some(false) lid_open=Some(true) "
                "warmest=Some(410) fan=Some(2300) warm=0 too_hot=0")
        self.assertTrue(re.fullmatch(said("(57, Discharging, Some(136), false)", "false", "true", 410, 2300), line))
        self.assertFalse(re.search(said("(57, Discharging, Some(136), false)", "false", "true", 410, 2301), line))
        self.assertTrue(re.search(said(None, "false", "true", 410, 2300), line.replace("Some((57, Discharging, Some(136), false))", "None")))


if __name__ == "__main__":
    unittest.main()
