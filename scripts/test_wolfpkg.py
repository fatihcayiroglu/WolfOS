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


if __name__ == "__main__":
    unittest.main()
