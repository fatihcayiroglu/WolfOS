#!/usr/bin/env python3
"""What a Bluetooth device pairs with, in plain Python: AES-128 (FIPS 197),
its CMAC (RFC 4493), the P-256 curve (FIPS 186-4) and the functions of LE
Secure Connections (Bluetooth Core, volume 3 part H, 2.2).

It is for the software devices of the tests alone, and shares nothing with
what the kernel uses. Values are as they are sent: lowest byte first."""

P = 2 ** 256 - 2 ** 224 + 2 ** 192 + 2 ** 96 - 1
B = 0x5AC635D8AA3A93E7B3EBBD55769886BC651D06B0CC53B0F63BCE3C3E27D2604B
G = (0x6B17D1F2E12C4247F8BCE6E563A440F277037D812DEB33A0F4A13945D898C296,
     0x4FE342E2FE1A7F9B8EE7EB4A7C0F9E162BCE33576B315ECECBB6406837BF51F5)
SALT = bytes.fromhex("6c888391aaf5a53860370bdb5a6083be")[::-1]


def add(one, other):
    if one is None or other is None:
        return one or other
    (x1, y1), (x2, y2) = one, other
    if x1 == x2:
        if (y1 + y2) % P == 0:
            return None
        slope = 3 * (x1 * x1 - 1) * pow(2 * y1, -1, P)
    else:
        slope = (y2 - y1) * pow(x2 - x1, -1, P)
    x = (slope * slope - x1 - x2) % P
    return x, (slope * (x1 - x) - y1) % P


def multiply(number, point=G):
    result = None
    while number:
        if number & 1:
            result = add(result, point)
        point = add(point, point)
        number >>= 1
    return result


def packed(point):
    return b"".join(value.to_bytes(32, "little") for value in point)


def secret(number, key):
    x, y = (int.from_bytes(key[at:at + 32], "little") for at in (0, 32))
    if x >= P or y >= P or (y * y - x * x * x + 3 * x - B) % P:
        raise ValueError("a public key that is not on the curve")
    return multiply(number, (x, y))[0].to_bytes(32, "little")


def times(a, b):
    product = 0
    while b:
        product ^= a * (b & 1)
        a = a << 1 ^ (0x11B if a & 0x80 else 0)
        b >>= 1
    return product


def substitute(x):
    inverse = next((y for y in range(256) if times(x, y) == 1), 0)
    turned = inverse | inverse << 8
    return 0x63 ^ (turned ^ turned >> 7 ^ turned >> 6 ^ turned >> 5 ^ turned >> 4) & 0xFF


SBOX = [substitute(x) for x in range(256)]


def aes(key, block):
    key, constant = list(key), 1
    state = [a ^ b for a, b in zip(block, key)]
    for turn in range(1, 11):
        moved = [SBOX[state[(n + 4 * (n % 4)) % 16]] for n in range(16)]
        state = moved if turn == 10 else [
            times(moved[n], 2) ^ times(moved[n // 4 * 4 + (n + 1) % 4], 3) ^ moved[n // 4 * 4 + (n + 2) % 4] ^ moved[n // 4 * 4 + (n + 3) % 4]
            for n in range(16)]
        for n in range(16):
            key[n] ^= SBOX[key[12 + (n + 1) % 4]] ^ (constant if n == 0 else 0) if n < 4 else key[n - 4]
        constant = times(constant, 2)
        state = [a ^ b for a, b in zip(state, key)]
    return bytes(state)


def cmac(key, message):
    def double(value):
        return value << 1 & (1 << 128) - 1 ^ (0x87 if value >> 127 else 0)
    subkey = double(int.from_bytes(aes(key, bytes(16)), "big"))
    blocks = [message[at:at + 16] for at in range(0, len(message), 16)] or [b""]
    if len(blocks[-1]) < 16:
        blocks[-1] = (blocks[-1] + b"\x80").ljust(16, b"\0")
        subkey = double(subkey)
    state = 0
    for block in blocks[:-1]:
        state = int.from_bytes(aes(key, (state ^ int.from_bytes(block, "big")).to_bytes(16, "big")), "big")
    return aes(key, (state ^ subkey ^ int.from_bytes(blocks[-1], "big")).to_bytes(16, "big"))


def coded(key, *parts):
    """The specification writes numbers highest byte first."""
    return cmac(key[::-1], b"".join(part[::-1] for part in parts))[::-1]


def f4(u, v, x, z):
    return coded(x, u, v, bytes([z]))


def f5(shared, n1, n2, a1, a2):
    """Addresses are six bytes and then their type."""
    t = coded(SALT, shared)
    return tuple(coded(t, bytes([counter]), b"eltb", n1, n2, a1, a2, b"\0\1") for counter in (0, 1))


def f6(w, n1, n2, r, io, a1, a2):
    return coded(w, n1, n2, r, io, a1, a2)
