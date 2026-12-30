#!/usr/bin/env python3
"""Fail when a kernel image stores a large static that is nearly all zeros, or
is larger than an installed disk has room for.

Statics that are all zeros take no room in the file (.bss). One byte that
isn't, such as an enum's or an Option's mark for "nothing", puts all of a
static's zeros in the file and makes every boot read them.

A disk WolfOS is installed on has a fixed place for each kernel
(model/src/system_disk.rs); a larger one could be neither installed nor updated to.
"""
from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

LARGE = 512 * 1024
SECTION = re.compile(r"\]\s+\.\S+\s+PROGBITS\s+([0-9a-f]+)\s+([0-9a-f]+)\s+([0-9a-f]+)")
OBJECT = re.compile(r"^\s*\d+:\s+([0-9a-f]+)\s+(\d+|0x[0-9a-f]+)\s+OBJECT\s+\S+\s+\S+\s+\S+\s+(.+)$", re.M)


def empty(image: bytes, sections: str, symbols: str) -> list[tuple[int, int, str]]:
    """The large stored statics with less than one byte in a hundred set:
    size, bytes set and name."""
    places = [tuple(int(part, 16) for part in match.groups()) for match in SECTION.finditer(sections)]
    found = []
    for match in OBJECT.finditer(symbols):
        at, size = int(match[1], 16), int(match[2], 0)
        if size < LARGE:
            continue
        for start, offset, length in places:
            if start <= at and at + size <= start + length:
                data = image[offset + at - start:][:size]
                used = size - data.count(0)
                if used * 100 < size:
                    found.append((size, used, match[3].strip()))
    return sorted(found, reverse=True)


def room(source: str) -> int:
    """How many bytes a kernel's place on a disk has."""
    return int(re.search(r"^const KERNEL_OWN: u32 = ([\d_]+);", source, re.M)[1]) * 512


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: kernel_empty_data.py IMAGE")
        return 2
    image = Path(sys.argv[1]).read_bytes()
    read = [subprocess.run(["readelf", flag, sys.argv[1]], check=True, capture_output=True, text=True).stdout for flag in ("-SW", "-sW")]
    if not SECTION.search(read[0]) or not OBJECT.search(read[1]):
        print("FAIL: no statics found")
        return 1
    bad = empty(image, *read)
    for size, used, name in bad:
        print(f"FAIL: {name} stores {size} bytes for {used} that are not zero")
    most = room((Path(__file__).resolve().parent.parent / "model/src/system_disk.rs").read_text())
    if len(image) > most:
        print(f"FAIL: the image has {len(image)} bytes, and an installed disk room for {most}")
        return 1
    if not bad:
        print(f"PASS: no large static of zeros is stored; the image has {len(image)} bytes of at most {most}")
    return int(bool(bad))


if __name__ == "__main__":
    sys.exit(main())
