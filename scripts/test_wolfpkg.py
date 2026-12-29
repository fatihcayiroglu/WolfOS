from pathlib import Path
import tempfile
import unittest

import wolfos_sign
import wolfpkg
from wolfos_sign import SignError

PROGRAM = b"\x7fELF a program"


class Packages(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.folder = tempfile.TemporaryDirectory()
        cls.key = Path(cls.folder.name) / "key.pem"
        wolfos_sign.keygen(cls.key, False)

    @classmethod
    def tearDownClass(cls):
        cls.folder.cleanup()

    def test_a_package_tells_what_was_packed(self):
        package = wolfpkg.pack(PROGRAM, "plot", "1.20.3", ["network", "files"], self.key)
        self.assertEqual(len(package), 168 + len(PROGRAM))
        self.assertEqual(package[24:32], bytes([3, 20, 1, 0, 3, 0, 0, 0]))
        told = wolfpkg.show(package)
        self.assertEqual((told["name"], told["version"], told["allow"]), ("plot", "1.20.3", ["files", "network"]))
        self.assertEqual(told["key"], wolfos_sign.public_key(self.key).hex())

    def test_nothing_in_it_can_be_changed(self):
        package = wolfpkg.pack(PROGRAM, "plot", "1.0.0", [], self.key)
        for at in (8, 24, 28, 41, 73, 105, 167, len(package) - 1):
            changed = bytearray(package)
            changed[at] ^= 1
            with self.assertRaises(SignError, msg=str(at)):
                wolfpkg.show(bytes(changed))
        for cut in (package[:-1], package + b"x", package[:100], b""):
            with self.assertRaises(SignError):
                wolfpkg.show(cut)

    def test_what_the_kernel_would_refuse_is_not_made(self):
        for name, version in (("Plot", "1.0.0"), ("", "1.0.0"), ("a" * 17, "1.0.0"), ("plot", "1.0"), ("plot", "0.0.0"),
                              ("plot", "1.256.0"), ("plot", "65536.0.0")):
            with self.assertRaises(SignError, msg=(name, version)):
                wolfpkg.pack(PROGRAM, name, version, [], self.key)
        with self.assertRaises(SignError):
            wolfpkg.pack(b"#!/bin/sh", "plot", "1.0.0", [], self.key)

    def test_a_publisher_is_one_line(self):
        key = wolfos_sign.public_key(self.key).hex()
        self.assertEqual(wolfpkg.publisher(self.key, "ada"), f"{key} ada\n".encode())
        self.assertEqual(wolfpkg.publisher(self.key, "ada", "https://ada.example/a"), f"{key} ada https://ada.example/a\n".encode())
        for name, address in (("Ada", ""), ("ada", "a b"), ("ada", "a" * 101), ("ada", "\n")):
            with self.assertRaises(SignError):
                wolfpkg.publisher(self.key, name, address)

    def test_a_catalog_offers_the_newest_of_each(self):
        with tempfile.TemporaryDirectory() as name:
            folder = Path(name)
            for program, version in (("plot", "1.9.0"), ("plot", "1.10.0"), ("quiet", "1.0.0")):
                (folder / f"{program}-{version}.wpkg").write_bytes(wolfpkg.pack(PROGRAM, program, version, ["camera"], self.key))
            (folder / "plot.txt").write_text("Draws graphs\nGrafik çizer\n", encoding="utf-8")
            (folder / "quiet.txt").write_text("Does nothing\n", encoding="utf-8")
            whole = wolfpkg.catalog(folder, 3, self.key)
            text, _, last = whole[:-1].rpartition(b"\n")
            wolfpkg.verify(wolfpkg.CATALOG + text + b"\n", bytes.fromhex(last.decode().removeprefix("signature ")),
                           wolfos_sign.public_key(self.key))
            lines = text.decode().splitlines()
            self.assertEqual(lines[:2], ["wolfpkg-catalog 1", "serial 3"])
            self.assertTrue(lines[2].startswith(f"plot 1.10.0 0x8 {168 + len(PROGRAM)} ") and lines[2].endswith(" Draws graphs"))
            self.assertEqual((lines[3], lines[4].split()[:2], len(lines)), ("tr Grafik çizer", ["quiet", "1.0.0"], 5))
            for serial in (0, 1 << 64):
                with self.assertRaises(SignError):
                    wolfpkg.catalog(folder, serial, self.key)
            (folder / "quiet.txt").write_text("Does \x1b[31mnothing\n")
            with self.assertRaises(SignError):
                wolfpkg.catalog(folder, 4, self.key)
            (folder / "quiet.txt").write_text("Does nothing\n")
            (folder / "quiet-1.0.0.wpkg").rename(folder / "quiet.wpkg")
            with self.assertRaises(SignError):
                wolfpkg.catalog(folder, 4, self.key)


if __name__ == "__main__":
    unittest.main()
