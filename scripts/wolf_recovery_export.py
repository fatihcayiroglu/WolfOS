#!/usr/bin/env python3
"""Decode exactly one completed WolfRecovery serial export; never overwrite."""
import argparse
from dataclasses import dataclass
from pathlib import Path
import re
import zlib

LIMIT = 64 * 1024
CHUNK = 32
PREFIX = "WOLFOS_RECOVERY_OUT "
BEGIN = re.compile(r"WOLF_EXPORT_BEGIN view=(current|previous) generation=([0-9]{1,20}) size=([0-9]{1,5}) crc=([0-9a-f]{8})")
DATA = re.compile(r"WOLF_EXPORT_DATA offset=([0-9]{1,5}) hex=([0-9a-f]{2,64})")
END = re.compile(r"WOLF_EXPORT_END generation=([0-9]{1,20}) size=([0-9]{1,5}) crc=([0-9a-f]{8})")


@dataclass(frozen=True)
class Export:
    view: str
    generation: int
    size: int
    crc: int


def decode_export(lines):
    """Accept one frame from raw or QEMU-prefixed serial lines; fail closed."""
    info = None
    complete = False
    data = bytearray()
    for raw in lines:
        line = raw.rstrip("\r\n").removeprefix(PREFIX)
        if not line.startswith("WOLF_EXPORT"):
            if info is not None and not complete:
                raise ValueError("unexpected line inside export")
            continue
        if complete:
            raise ValueError("extra frame or marker after export")
        if match := BEGIN.fullmatch(line):
            if info is not None:
                raise ValueError("duplicate begin")
            view, generation, size, crc = match.groups()
            info = Export(view, int(generation), int(size), int(crc, 16))
            if not 0 < info.generation < 2**64 or info.size > LIMIT:
                raise ValueError("invalid generation or size")
        elif match := DATA.fullmatch(line):
            if info is None:
                raise ValueError("data before begin")
            offset, hex_bytes = match.groups()
            chunk = bytes.fromhex(hex_bytes)
            if int(offset) != len(data) or len(chunk) != min(CHUNK, info.size - len(data)) or not chunk:
                raise ValueError("bad offset or chunk length")
            data.extend(chunk)
        elif match := END.fullmatch(line):
            if info is None:
                raise ValueError("end before begin")
            generation, size, crc = match.groups()
            if (int(generation), int(size), int(crc, 16)) != (info.generation, info.size, info.crc):
                raise ValueError("mismatched end")
            if len(data) != info.size or zlib.crc32(data) != info.crc:
                raise ValueError("bad byte count or CRC32")
            complete = True
        else:
            raise ValueError("aborted or malformed export")
    if not complete:
        raise ValueError("no complete export")
    return info, bytes(data)


def save_export(serial_log: Path, output: Path) -> Export:
    with serial_log.open(encoding="ascii", errors="strict") as source:
        info, data = decode_export(source)
    # Exclusive creation, after validation; do not touch an existing file.
    with output.open("xb") as destination:
        try:
            destination.write(data)
            destination.flush()
        except OSError:
            destination.close()
            output.unlink()
            raise
    return info


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("serial_log", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    try:
        info = save_export(args.serial_log, args.output)
    except (OSError, ValueError) as e:
        parser.exit(1, f"Export refused: {e}\n")
    print(f"Saved {info.size} bytes from {info.view} generation {info.generation}, CRC32 {info.crc:08x}")


if __name__ == "__main__":
    main()
