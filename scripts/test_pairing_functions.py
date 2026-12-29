#!/usr/bin/env python3
"""The standards' own examples."""
import unittest

import pairing_functions as pairing


def number(text):
    return bytes.fromhex(text)[::-1]


N1, N2 = number("d5cb8454d177733effffb2ec712baeab"), number("a6e8e7cc25a75f6e216583f7ff3dc4cf")
A1, A2 = number("0056123737bfce"), number("00a713702dcfc1")
SHARED = "ec0234a357c8ad05341010a60a397d9b99796b13b4f866f1868d34f373bfa698"


class PairingFunctions(unittest.TestCase):
    def test_aes_and_its_code(self):
        key = bytes.fromhex("2b7e151628aed2a6abf7158809cf4f3c")
        block = bytes.fromhex("6bc1bee22e409f96e93d7e117393172a")
        self.assertEqual(pairing.aes(key, block).hex(), "3ad77bb40d7a3660a89ecaf32466ef97")
        for message, code in ((b"", "bb1d6929e95937287fa37d129b756746"), (block, "070a16b46b4d4144f79bdd9dd04a287c")):
            self.assertEqual(pairing.cmac(key, message).hex(), code)

    def test_the_curve(self):
        """Volume 2 part G, 7.1.2."""
        a = int("3f49f6d4a3c55f3874c9b3e3d2103f504aff607beb40b7995899b8a6cd3c1abd", 16)
        b = int("55188b3d32f6bb9a900afcfbeed4e72a59cb9ac2f19d7cfb6b4fdd49f47fc5fd", 16)
        ours, theirs = (pairing.packed(pairing.multiply(value)) for value in (a, b))
        self.assertEqual(ours[31::-1].hex(), "20b003d2f297be2c5e2c83a7e9f9a5b9eff49111acf4fddbcc0301480e359de6")
        self.assertEqual(theirs[31::-1].hex(), "1ea1f0f01faf1d9609592284f19e4c0047b58afd8615a69f559077b22faaa190")
        self.assertEqual(pairing.secret(a, theirs), number(SHARED))
        self.assertEqual(pairing.secret(b, ours), number(SHARED))
        with self.assertRaises(ValueError):
            pairing.secret(a, bytes(63) + b"\1")

    def test_the_functions(self):
        """Volume 3 part H, appendix D."""
        u = number("20b003d2f297be2c5e2c83a7e9f9a5b9eff49111acf4fddbcc0301480e359de6")
        v = number("55188b3d32f6bb9a900afcfbeed4e72a59cb9ac2f19d7cfb6b4fdd49f47fc5fd")
        self.assertEqual(pairing.f4(u, v, N1, 0), number("f2c916f107a9bd1cf1eda1bea974872d"))
        check, key = pairing.f5(number(SHARED), N1, N2, A1, A2)
        self.assertEqual(check, number("2965f176a1084a02fd3f6a20ce636e20"))
        self.assertEqual(key, number("6986791169d7cd23980522b594750a38"))
        self.assertEqual(pairing.f6(check, N1, N2, number("12a3343bb453bb5408da42d20c2d0fc8"), number("010102"), A1, A2),
                         number("e3c473989cd0e8c5d26c0b09da958f61"))


if __name__ == "__main__":
    unittest.main()
