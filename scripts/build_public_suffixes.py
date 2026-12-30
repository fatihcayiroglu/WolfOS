#!/usr/bin/env python3
"""Make user/web/src/suffixes.bin from the Public Suffix List (ADR-0552).

    python3 scripts/build_public_suffixes.py public_suffix_list.dat OUT

The list says under which names anybody can have one: `co.uk`, `github.io`. No
cookie may be for all of those. Only the rules' 32-bit FNV-1a hashes are kept,
sorted, in little-endian order: `user/web/src/cookies.rs` looks names up. Two
names with one hash only make a cookie stay with fewer servers.
"""
from pathlib import Path
import struct
import sys


def rules(text: str) -> list[str]:
    """Each rule in the letters names have on the network."""
    found = []
    for line in text.splitlines():
        rule = line.split()[0] if line.split() else ""
        if not rule or rule.startswith("//"):
            continue
        mark = rule[:1] if rule[:1] == "!" else "*." if rule.startswith("*.") else ""
        name = rule[len(mark):].lower()
        if "*" in name or not name:
            raise ValueError(f"a rule of a new kind: {rule}")
        found.append(mark + ".".join(part if part.isascii() else "xn--" + part.encode("punycode").decode() for part in name.split(".")))
    return found


def fnv(name: str) -> int:
    value = 0x811C9DC5
    for byte in name.encode():
        value = (value ^ byte) * 0x01000193 & 0xFFFFFFFF
    return value


def main() -> int:
    if len(sys.argv) != 3:
        print(__doc__.splitlines()[2].strip())
        return 2
    found = rules(Path(sys.argv[1]).read_text(encoding="utf-8"))
    if len(found) < 9000 or not {"com", "co.uk", "*.ck", "!www.ck", "github.io"} <= set(found):
        raise ValueError("not the whole list")
    hashes = sorted({fnv(name) for name in found})
    Path(sys.argv[2]).write_bytes(struct.pack(f"<{len(hashes)}I", *hashes))
    print(f"{len(found)} rules, {len(hashes)} hashes")
    return 0


if __name__ == "__main__":
    sys.exit(main())
