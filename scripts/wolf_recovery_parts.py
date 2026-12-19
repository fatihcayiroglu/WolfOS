#!/usr/bin/env python3
"""Assemble ordered WolfRecovery part frames, and publish only a valid whole file."""
import argparse
from dataclasses import dataclass
import os
from pathlib import Path
import re
import tempfile
import zlib

PART_BYTES = 64 * 1024
CHUNK = 32
PREFIX = "WOLFOS_RECOVERY_OUT "
U64 = 2**64 - 1
BEGIN = re.compile(
    r"WOLF_PART_BEGIN view=(current|previous) generation=([0-9]{1,20}) "
    r"size=([0-9]{1,20}) crc=([0-9a-f]{8}) part=([0-9]{1,20}) "
    r"offset=([0-9]{1,20}) length=([0-9]{1,5})"
)
PATH = re.compile(r"WOLF_PART_PATH hex=([0-9a-f]{2,526})")
DATA = re.compile(r"WOLF_PART_DATA offset=([0-9]{1,20}) hex=([0-9a-f]{2,64})")
END = re.compile(r"WOLF_PART_END part=([0-9]{1,20}) end=([0-9]{1,20}) crc=([0-9a-f]{8})")


@dataclass(frozen=True)
class Identity:
    view: str
    generation: int
    size: int
    crc: int
    path: bytes


def valid_path(path: bytes) -> bool:
    names = path.split(b"/")
    return (1 <= len(names) <= 8 and all(1 <= len(n) <= 32 for n in names)
            and all(32 <= b <= 126 for b in path))


def receive_parts(lines, sink) -> Identity:
    """Stream provisional bytes to a staging sink; success verifies the whole file.

    The sink is NOT an accepted output until this function returns.
    """
    identity = None
    header = None
    awaiting_path = False
    index = total = whole_crc = part_crc = 0
    part_end = 0
    for raw in lines:
        line = raw.rstrip("\r\n").removeprefix(PREFIX)
        if not line.startswith("WOLF_PART"):
            if header is not None:
                raise ValueError("unexpected line inside part")
            continue
        if match := BEGIN.fullmatch(line):
            if header is not None or (identity is not None and total == identity.size):
                raise ValueError("duplicate or extra part")
            view, gen, size, crc, num, offset, length = match.groups()
            generation, size, num, offset, length = map(int, (gen, size, num, offset, length))
            if not (1 <= generation <= U64 and 1 <= size <= U64 and
                    num == index and offset == total == num * PART_BYTES and offset < size and
                    length == min(PART_BYTES, size - offset)):
                raise ValueError("invalid part bounds or sequence")
            header = (view, generation, size, int(crc, 16))
            awaiting_path = True
            part_end = offset + length
            part_crc = 0
        elif match := PATH.fullmatch(line):
            if header is None or not awaiting_path:
                raise ValueError("unexpected path")
            path = bytes.fromhex(match[1])
            if not valid_path(path):
                raise ValueError("invalid file path")
            new_identity = Identity(*header, path)
            if identity is not None and new_identity != identity:
                raise ValueError("file identity changed between parts")
            identity = new_identity
            awaiting_path = False
        elif match := DATA.fullmatch(line):
            if header is None or awaiting_path:
                raise ValueError("data before part header and path")
            chunk = bytes.fromhex(match[2])
            if int(match[1]) != total or not chunk or len(chunk) != min(CHUNK, part_end - total):
                raise ValueError("invalid data offset or length")
            if sink.write(chunk) != len(chunk):
                raise OSError("short staging write")
            total += len(chunk)
            part_crc = zlib.crc32(chunk, part_crc)
            whole_crc = zlib.crc32(chunk, whole_crc)
        elif match := END.fullmatch(line):
            if header is None or awaiting_path:
                raise ValueError("end before part header and path")
            if (int(match[1]), int(match[2]), int(match[3], 16)) != (index, part_end, part_crc) or total != part_end:
                raise ValueError("incomplete or CRC-mismatched part")
            header = None
            index += 1
        else:
            raise ValueError("aborted or malformed part")
    if header is not None or identity is None or total != identity.size or whole_crc != identity.crc:
        raise ValueError("incomplete file or committed CRC32 mismatch")
    return identity


def bounded_lines(source):
    # A maximum WolfFS path in hex fits easily. Refuse unbounded lines.
    while line := source.readline(2048):
        if len(line) == 2048 and not line.endswith("\n"):
            raise ValueError("oversized serial line")
        yield line


def save_parts(serial_log: Path, output: Path) -> Identity:
    """Stage in the destination directory, then atomically create a hard link.

    Existing paths and filesystems without hard links fail closed.
    """
    temporary = None
    try:
        with serial_log.open(encoding="ascii", errors="strict") as source:
            with tempfile.NamedTemporaryFile(mode="wb", dir=output.parent,
                                             prefix=".wolf-part-", delete=False) as stage:
                temporary = Path(stage.name)
                info = receive_parts(bounded_lines(source), stage)
                stage.flush()
                os.fsync(stage.fileno())
        # Atomic, exclusive publication; never replace another file.
        os.link(temporary, output)
        return info
    finally:
        if temporary is not None:
            temporary.unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("serial_log", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    try:
        info = save_parts(args.serial_log, args.output)
    except (OSError, ValueError) as error:
        parser.exit(1, f"Part recovery refused: {error}\n")
    print(f"Saved {info.size} bytes from {info.view} generation {info.generation}, CRC32 {info.crc:08x}")


if __name__ == "__main__":
    main()
