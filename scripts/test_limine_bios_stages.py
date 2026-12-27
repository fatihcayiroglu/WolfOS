import unittest

from limine_bios_stages import stages


def header(data: bytes) -> str:
    return "const uint8_t binary_limine_hdd_bin_data[] = {\n" + ", ".join(f"0x{b:02x}" for b in data) + ",\n};\n"


class StagesTest(unittest.TestCase):
    def test_the_array_becomes_its_bytes(self):
        data = bytes(510) + b"\x55\xaa" + bytes(range(256))
        self.assertEqual(stages(header(data)), data)

    def test_anything_else_is_refused(self):
        whole = header(bytes(510) + b"\x55\xaa" + bytes(4))
        for text in ("", whole.replace("hdd", "cd"), whole.replace("0x55", "0x5"), whole.replace("0x55", "FOO"),
                     header(bytes(600)), header(bytes(510) + b"\x55\xaa")):
            with self.assertRaises(ValueError):
                stages(text)


if __name__ == "__main__":
    unittest.main()
