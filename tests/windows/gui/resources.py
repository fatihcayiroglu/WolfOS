#!/usr/bin/env python3
"""The resources of gui.exe, as a resource compiler would write them (.res)."""
from __future__ import annotations

from pathlib import Path
import struct
import sys

CURSOR, BITMAP, ICON, MENU, DIALOG, STRING, ACCELERATOR, GROUP_ICON, VERSION = 1, 2, 3, 4, 5, 6, 9, 14, 16
ENGLISH = 0x409


def aligned(data: bytes) -> bytes:
    return data + bytes(-len(data) % 4)


def text(words: str) -> bytes:
    return words.encode("utf-16-le") + b"\0\0"


def entry(kind: int, name: int, data: bytes) -> bytes:
    head = struct.pack("<HHHHIHHII", 0xFFFF, kind, 0xFFFF, name, 0, 0x30, ENGLISH, 0, 0)
    return aligned(struct.pack("<II", len(data), 8 + len(head)) + head + data)


def menu() -> bytes:
    """File: Say, Checked, a line, More: Deeper; Exit. Help: About."""
    grayed, checked, popup, end = 1, 8, 0x10, 0x80
    out = struct.pack("<HH", 0, 0)
    out += struct.pack("<H", popup) + text("&File")
    out += struct.pack("<HH", 0, 100) + text("&Say\tCtrl+S")
    out += struct.pack("<HH", checked, 101) + text("&Checked")
    out += struct.pack("<HH", grayed, 102) + text("Not now")
    out += struct.pack("<HH", 0, 0) + text("")
    out += struct.pack("<H", popup) + text("&More")
    out += struct.pack("<HH", end, 103) + text("&Deeper")
    out += struct.pack("<HH", end, 104) + text("E&xit")
    out += struct.pack("<H", popup | end) + text("&Help")
    out += struct.pack("<HH", end, 105) + text("&About")
    return out


def dialog() -> bytes:
    """A label, a field, a check box, two radio buttons, a list, OK, Cancel."""
    child, tab, group, border = 0x5000_0000, 0x1_0000, 0x2_0000, 0x80_0000
    items = [
        (child | group, 0, 7, 9, 40, 8, 200, 0x82, "&Name:"),
        (child | tab | border | 0x80, 0, 50, 7, 100, 12, 201, 0x81, ""),
        (child | tab | 3, 0, 7, 25, 80, 10, 202, 0x80, "&Loud"),
        (child | tab | group | 9, 0, 7, 40, 60, 10, 203, 0x80, "&Red"),
        (child | 9, 0, 70, 40, 60, 10, 204, 0x80, "&Green"),
        (child | tab | group | border | 1, 0, 7, 55, 70, 40, 205, 0x83, ""),
        (child | tab | group | 3, 0, 85, 55, 65, 60, 206, 0x85, ""),
        (child | tab | group | 1, 0, 45, 100, 50, 14, 1, 0x80, "OK"),
        (child | tab, 0, 100, 100, 50, 14, 2, 0x80, "Cancel"),
    ]
    # WS_POPUP, CAPTION, SYSMENU, DS_MODALFRAME, DS_SETFONT
    out = struct.pack("<IIHhhhhHH", 0x80C8_00C0, 0, len(items), 10, 10, 157, 120, 0, 0)
    out += text("Asking") + struct.pack("<H", 8) + text("MS Shell Dlg")
    for style, ex, x, y, w, h, number, kind, words in items:
        out = aligned(out) + struct.pack("<IIhhhhHHH", style, ex, x, y, w, h, number, 0xFFFF, kind)
        out += text(words) + struct.pack("<H", 0)
    return out


def strings() -> bytes:
    """Numbers 16 to 31: 17 and 18 are there."""
    words = {17: "Seventeen", 18: "Grüße, İstanbul"}
    return b"".join(struct.pack("<H", len(words.get(n, ""))) + words.get(n, "").encode("utf-16-le") for n in range(16, 32))


def bitmap() -> bytes:
    """Four by two, of sixteen colours: the upper row red to white."""
    head = struct.pack("<IiiHHIIiiII", 40, 4, 2, 1, 4, 0, 8, 0, 0, 16, 0)
    colours = [0, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFFFF] + [0x808080] * 11
    return head + b"".join(struct.pack("<I", c) for c in colours) + bytes([0x43, 0x21, 0, 0]) + bytes([0x12, 0x34, 0, 0])


def icon() -> bytes:
    """Sixteen by sixteen: a blue square in nothing, its first pixel clear."""
    head = struct.pack("<IiiHHIIiiII", 40, 16, 32, 1, 32, 0, 0, 0, 0, 0, 0)
    inside = lambda x, y: 4 <= x < 12 and 4 <= y < 12
    pixels = b"".join(struct.pack("<I", 0xFF2040C0 if inside(x, y) else 0) for y in range(15, -1, -1) for x in range(16))
    mask = b"".join(int("".join("0" if inside(x, y) else "1" for x in range(16)), 2).to_bytes(2, "big") + bytes(2) for y in range(15, -1, -1))
    return head + pixels + mask


def version() -> bytes:
    """3.5.7.9 in numbers, and its name in English."""
    def block(key: str, value: bytes, is_text: int, *inner: bytes) -> bytes:
        head = aligned(bytes(6) + text(key))
        body = aligned(head + value) if inner else head + value
        for one in inner:
            body = aligned(body) + one
        count = len(value) // 2 if is_text else len(value)
        return struct.pack("<HHH", len(body), count, is_text) + body[6:]

    numbers = struct.pack("<13I", 0xFEEF04BD, 0x10000, 3 << 16 | 5, 7 << 16 | 9, 3 << 16 | 5, 7 << 16 | 9, 0x3F, 0, 0x40004, 1, 0, 0, 0)
    names = block("StringFileInfo", b"", 1, block("040904b0", b"", 1, block("ProductName", text("WolfBridge"), 1)))
    return block("VS_VERSION_INFO", numbers, 0, names, block("VarFileInfo", b"", 1, block("Translation", struct.pack("<HH", 0x409, 1200), 0)))


def main() -> int:
    if len(sys.argv) != 2:
        print(f"usage: {sys.argv[0]} OUT", file=sys.stderr)
        return 2
    one = icon()
    # Ctrl+S, Ctrl+O and F5.
    keys = struct.pack("<HHHH", 1 | 8, ord("S"), 100, 0) + struct.pack("<HHHH", 1 | 8, ord("O"), 106, 0) + struct.pack("<HHHH", 1 | 0x80, 0x74, 105, 0)
    parts = [
        entry(BITMAP, 10, bitmap()),
        entry(ICON, 1, one),
        entry(GROUP_ICON, 11, struct.pack("<HHH", 0, 1, 1) + struct.pack("<BBBBHHIH", 16, 16, 0, 0, 1, 32, len(one), 1)),
        entry(MENU, 12, menu()),
        entry(DIALOG, 13, dialog()),
        entry(STRING, 2, strings()),
        entry(ACCELERATOR, 14, keys),
        entry(VERSION, 1, version()),
    ]
    empty = struct.pack("<IIHHHHIHHII", 0, 32, 0xFFFF, 0, 0xFFFF, 0, 0, 0, 0, 0, 0)
    Path(sys.argv[1]).write_bytes(empty + b"".join(parts))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
