"""Tests of `wolfos_sign.py`, and of the keys in the repository."""
from pathlib import Path
import stat
import tempfile
import unittest

import wolfos_sign as tool

KERNEL = b"\x7fELF of the signing tool's test"
#: RFC 8032's first test key: published, so never one to trust.
SEED = bytes.fromhex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")
PUBLIC = bytes.fromhex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
SIGNATURE = bytes.fromhex(
    "5753494d0103000000000000001f0000000000000018634f426c5a8f81e92511da1ac5160277b414b81219a9"
    "2d81f90631cf32a27609000000a5153bc2fd5ce0af76ebbde912cc3239220d1e24f24e638d76cfb9e10f1335"
    "7ffdb1a9d784ab348f1de9a9291a52e408fb556fd53a2afeff980a4e1eb5c6840d")


def rfc_key(folder: Path) -> Path:
    path = folder / "rfc.pem"
    der = folder / "rfc.der"
    der.write_bytes(bytes.fromhex("302e020100300506032b657004220420") + SEED)
    tool.openssl("pkey", "-inform", "DER", "-in", str(der), "-out", str(path))
    return path


class SignTests(unittest.TestCase):
    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name)

    def test_a_known_key_makes_the_known_signature(self) -> None:
        # `image/src/lib.rs` verifies the same bytes.
        key = rfc_key(self.folder)
        self.assertEqual(tool.public_key(key), PUBLIC)
        self.assertEqual(tool.sign(KERNEL, key, 9, 3).hex(), SIGNATURE.hex())
        self.assertEqual(tool.check(KERNEL, SIGNATURE, {9: PUBLIC}), 3)

    def test_what_was_changed_is_refused(self) -> None:
        for kernel, signed, keys in (
            (KERNEL + b"x", SIGNATURE, {9: PUBLIC}),
            (KERNEL, SIGNATURE, {8: PUBLIC}),
            (KERNEL, SIGNATURE, {9: bytes(31) + b"\1"}),
            (KERNEL, SIGNATURE[:-1], {9: PUBLIC}),
            (KERNEL, SIGNATURE[:-1] + b"\0", {9: PUBLIC}),
            (KERNEL, SIGNATURE[:5] + b"\4" + SIGNATURE[6:], {9: PUBLIC}),
        ):
            with self.assertRaises(tool.SignError):
                tool.check(kernel, signed, keys)
        with self.assertRaises(tool.SignError):
            tool.manifest(b"no kernel", 1, 1)
        for number, version in ((0, 1), (1, 0), (1 << 32, 1)):
            with self.assertRaises(tool.SignError):
                tool.manifest(KERNEL, number, version)

    def test_a_new_key_is_private_and_never_overwritten(self) -> None:
        key = self.folder / "private.pem"
        self.assertEqual(tool.main(["keygen", str(key)]), 0)
        self.assertEqual(stat.S_IMODE(key.stat().st_mode), 0o600)
        before = key.read_bytes()
        self.assertEqual(tool.main(["keygen", str(key)]), 1)
        self.assertEqual(key.read_bytes(), before)
        kernel, signed, keys = (self.folder / name for name in ("kernel", "kernel.sig", "keys.txt"))
        kernel.write_bytes(KERNEL)
        keys.write_text(f"# mine\n2 {tool.public_key(key).hex()}\n")
        self.assertEqual(tool.main(["sign", "--key", str(key), "--number", "2", "--version", "7", str(kernel), str(signed)]), 0)
        self.assertEqual(tool.main(["check", "--keys", str(keys), str(kernel), str(signed)]), 0)
        kernel.write_bytes(KERNEL + b"!")
        self.assertEqual(tool.main(["check", "--keys", str(keys), str(kernel), str(signed)]), 1)

    def test_no_published_key_is_trusted(self) -> None:
        keys = tool.read_keys(Path(__file__).parent.parent / "boot/image-keys.txt")
        self.assertNotIn(PUBLIC, keys.values())


if __name__ == "__main__":
    unittest.main()
