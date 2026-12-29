#!/usr/bin/env python3
"""The software keyboard and mouse against a host of their own kind."""
import os
import struct
import unittest

import pairing_functions as pairing
from qemu_desktop_bluetooth_smoke import CELL, DIGITS, Reader, find
from test_qemu_desktop_touchpad_smoke import items
from usbredir_bluetooth_input_device import KEYBOARD_MAP, KEYBOARD_ONLY, MOUSE_MAP, NO_INPUT, Input

HOST = bytes([1, 2, 3, 4, 5, 0xC6])


def pair(device, types):
    """A host by the book; True once the device took it."""
    number = 0x1234
    key = pairing.packed(pairing.multiply(number))
    asked = bytes([1, 0, 0x0D])
    device.pair(b"\1" + asked + bytes([16, 0, 0]))
    theirs, *promise = device.pair(b"\x0c" + key)
    shared, passkey = pairing.secret(number, theirs[1:]), 90210
    rounds = 1 if device.io == NO_INPUT else 20
    for turn in range(rounds):
        nonce, z = os.urandom(16), 0x80 | passkey >> turn & 1
        if device.io != NO_INPUT:
            device.typed = types(passkey)
            promise = device.pair(b"\3" + pairing.f4(key[:32], theirs[1:33], nonce, z))
        answer = device.pair(b"\4" + nonce)[0]
        if answer[0] == 5:
            return False
        z = z if device.io != NO_INPUT else 0
        assert promise[0][1:] == pairing.f4(theirs[1:33], key[:32], answer[1:], z)
    a, b = HOST + b"\1", device.address + b"\1"
    check, link = pairing.f5(shared, nonce, answer[1:], a, b)
    r = (passkey if device.io != NO_INPUT else 0).to_bytes(16, "little")
    done = device.pair(b"\x0d" + pairing.f6(check, nonce, answer[1:], r, asked, a, b))[0]
    assert done[1:] == pairing.f6(check, answer[1:], nonce, r, device.answered, b, a)
    return device.bonds == {HOST: link}


class Devices(unittest.TestCase):
    def test_pairing(self):
        for io, wrong, paired in ((KEYBOARD_ONLY, 0, True), (KEYBOARD_ONLY, 1 << 16, False), (NO_INPUT, 0, True)):
            device = Input(1, "one", io, KEYBOARD_MAP, (1,))
            device.connected(HOST)
            self.assertEqual(pair(device, lambda passkey: passkey ^ wrong), paired)
            self.assertEqual(len(device.bonds), paired)

    def test_nothing_is_told_over_an_open_link(self):
        device = Input(1, "one", KEYBOARD_ONLY, KEYBOARD_MAP, (1, 2))
        device.connected(HOST)
        read = struct.pack("<BH", 10, 12)
        with self.assertRaises(ValueError):
            device.ask(read)
        device.encrypted = True
        self.assertEqual(device.ask(read), b"\x0b" + KEYBOARD_MAP)

    def test_its_handles_do_not_overlap(self):
        device = Input(1, "one", KEYBOARD_ONLY, KEYBOARD_MAP, (1, 2))
        device.connected(HOST)
        device.encrypted = True
        taken, start = [], 1
        while (answer := device.ask(struct.pack("<BHHH", 8, start, 0xFFFF, 0x2803)))[0] == 9:
            for at in range(2, len(answer), 7):
                handle, _, value, _ = struct.unpack_from("<HBHH", answer, at)
                taken += [handle, value]
                start = handle + 1
        for first in device.reports.values():
            parts = struct.unpack("<HHHH", device.ask(struct.pack("<BHH", 4, first + 1, 0xFFFF))[2:])
            taken += parts[::2]
        self.assertEqual(len(set(taken)), len(taken))

    def test_the_maps_are_as_long_as_the_reports(self):
        for data, want in ((KEYBOARD_MAP, {1: 64, 2: 16}), (MOUSE_MAP, {3: 40})):
            ident, size, count, bits, depth = 0, 0, 0, {}, 0
            for tag, value in items(data):
                ident = value if tag == 0x84 else ident
                size = value if tag == 0x74 else size
                count = value if tag == 0x94 else count
                if tag == 0x80:
                    bits[ident] = bits.get(ident, 0) + size * count
                depth += (tag == 0xA0) - (tag == 0xC0)
            self.assertEqual((bits, depth), (want, 0))


class Screen(unittest.TestCase):
    def test_only_six_digits_are_a_passkey(self):
        w, h = CELL
        reader = Reader.__new__(Reader)
        # Each digit a row of its own that is light.
        reader.shapes = [[bytes([0] + [y == n] * (w - 2) + [0]) for y in range(h)] for n in range(10)]
        blank = [bytes(w)] * h

        def screen(text):
            cells = [reader.shapes[DIGITS.index(c)] if c in DIGITS else blank for c in text]
            return [b"".join(cell[y] for cell in cells) for y in range(h)]

        for text, want in ((" 012345 ", {"012345"}), (" 1234567 ", set()), (" 12345 ", set()), (" 111111 999999 ", {"111111", "999999"})):
            reader.picture = lambda text=text: screen(text)
            self.assertEqual(reader.passkeys(), want, text)
        self.assertEqual(find(screen(" 7 7"), reader.shapes[7]), [(w, 0), (3 * w, 0)])


if __name__ == "__main__":
    unittest.main()
