#!/usr/bin/env python3
"""Write the boot sector and second stage that `limine bios-install` puts on
a disk as a file of their own (ADR-0437).

Limine ships them only as a C array, limine-bios-hdd.h. WolfOS brings them on
its start-up medium and writes them itself when it installs.
"""
import re
import sys
from pathlib import Path


def stages(header: str) -> bytes:
    body = re.fullmatch(r"\s*const uint8_t binary_limine_hdd_bin_data\[\] = \{(.*)\};\s*", header, re.DOTALL)
    if not body:
        raise ValueError("not limine-bios-hdd.h")
    words = body.group(1).replace(",", " ").split()
    if not all(re.fullmatch(r"0x[0-9a-f]{2}", word) for word in words):
        raise ValueError("something other than bytes in the array")
    data = bytes(int(word, 16) for word in words)
    if len(data) <= 512 or data[510:512] != b"\x55\xaa":
        raise ValueError("no boot sector and second stage")
    return data


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("Usage: limine_bios_stages.py LIMINE_BIOS_HDD_H OUT")
    Path(sys.argv[2]).write_bytes(stages(Path(sys.argv[1]).read_text()))
