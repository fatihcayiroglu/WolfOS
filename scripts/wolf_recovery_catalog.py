#!/usr/bin/env python3
"""Inspect a WolfRecovery catalog, compare generations, and recover a selected file."""
import argparse
from dataclasses import dataclass
import json
from pathlib import Path
import re
import struct
import zlib

import wolf_recovery_parts as parts
import wolf_recovery_export as whole

MAX_FILES = 128
BEGIN = re.compile(r"WOLF_CATALOG_BEGIN view=(current|previous) generation=([0-9]{1,20})")
FILE = re.compile(r"WOLF_CATALOG_FILE path=([0-9a-f]{2,526}) size=([0-9]{1,20}) crc=([0-9a-f]{8})")
END = re.compile(r"WOLF_CATALOG_END generation=([0-9]{1,20}) files=([0-9]{1,3}) bytes=([0-9]{1,20}) crc=([0-9a-f]{8})")


@dataclass(frozen=True)
class Record:
    path: bytes
    size: int
    crc: int

    @property
    def part_count(self) -> int:
        return (self.size + parts.PART_BYTES - 1) // parts.PART_BYTES


@dataclass(frozen=True)
class Catalog:
    view: str
    generation: int
    records: tuple[Record, ...]

    def get(self, path: str) -> Record:
        try:
            raw = path.encode("ascii")
        except UnicodeError as error:
            raise ValueError("path must use exact catalog ASCII bytes") from error
        record = next((r for r in self.records if r.path == raw), None)
        if record is None:
            raise ValueError(f"catalog has no exact path {path!r}")
        return record

    def identity(self, path: str) -> parts.Identity:
        record = self.get(path)
        return parts.Identity(self.view, self.generation, record.size, record.crc, record.path)


def record_crc(crc: int, record: Record) -> int:
    return zlib.crc32(struct.pack("<H", len(record.path)) + record.path
                     + struct.pack("<QI", record.size, record.crc), crc)


def read_catalog(lines) -> Catalog:
    """One complete metadata frame only. No filesystem writes or path expansion."""
    view = None
    generation = 0
    rows = []
    names = set()
    total = crc = 0
    complete = False
    for raw in lines:
        line = raw.rstrip("\r\n").removeprefix(parts.PREFIX)
        if not line.startswith("WOLF_CATALOG"):
            if view is not None and not complete:
                raise ValueError("unexpected line inside catalog")
            continue
        if complete or not raw.endswith("\n"):
            raise ValueError("extra catalog marker or incomplete line")
        if match := BEGIN.fullmatch(line):
            if view is not None:
                raise ValueError("duplicate catalog begin")
            view, gen = match.groups()
            generation = int(gen)
            if not 1 <= generation <= parts.U64:
                raise ValueError("invalid catalog generation")
            crc = zlib.crc32(struct.pack("<BQ", view == "previous", generation))
        elif match := FILE.fullmatch(line):
            if view is None or len(rows) == MAX_FILES:
                raise ValueError("file before catalog or catalog capacity exceeded")
            raw_path, size, expected = match.groups()
            path = bytes.fromhex(raw_path)
            size, expected = int(size), int(expected, 16)
            if not parts.valid_path(path) or path in names or size > parts.U64 or (size == 0 and expected != 0):
                raise ValueError("invalid or duplicate catalog entry")
            # A file cannot itself be a directory ancestor of another file.
            if any(path.startswith(name + b"/") or name.startswith(path + b"/") for name in names):
                raise ValueError("catalog file/directory collision")
            total += size
            if total > parts.U64:
                raise ValueError("catalog total overflows")
            rec = Record(path, size, expected)
            names.add(path)
            rows.append(rec)
            crc = record_crc(crc, rec)
        elif match := END.fullmatch(line):
            if view is None or (int(match[1]), int(match[2]), int(match[3]), int(match[4], 16)) != (
                    generation, len(rows), total, crc):
                raise ValueError("catalog trailer or CRC mismatch")
            complete = True
        else:
            raise ValueError("aborted or malformed catalog")
    if not complete:
        raise ValueError("no complete catalog")
    return Catalog(view, generation, tuple(rows))


def load_catalog(log: Path) -> Catalog:
    with log.open(encoding="ascii", errors="strict") as source:
        return read_catalog(parts.bounded_lines(source))


@dataclass(frozen=True)
class Difference:
    kind: str
    path: bytes
    before: Record | None
    after: Record | None


def compare(previous: Catalog, current: Catalog) -> tuple[Difference, ...]:
    """Compare committed metadata only; equality does not imply authentic content."""
    if (previous.view != "previous" or current.view != "current"
            or previous.generation >= current.generation):
        raise ValueError("expected older previous and newer current catalog")
    left = {r.path: r for r in previous.records}
    right = {r.path: r for r in current.records}
    result = []
    for path in sorted(left.keys() | right.keys()):
        a, b = left.get(path), right.get(path)
        kind = "added" if a is None else "removed" if b is None else "unchanged" if a == b else "changed"
        result.append(Difference(kind, path, a, b))
    return tuple(result)


def command(catalog: Catalog, path: str, index: int = 0) -> str:
    record = catalog.get(path)
    prefix = "previous " if catalog.view == "previous" else ""
    quoted = json.dumps(record.path.decode("ascii"))
    if record.size == 0:
        if index != 0:
            raise ValueError("empty file has no parts")
        return f"{prefix}export-path {quoted}"
    if not 0 <= index < record.part_count:
        raise ValueError("part index out of range")
    return f"{prefix}export-part {index} {quoted}"


def verify_capture(catalog: Catalog, path: str, logs) -> parts.Identity:
    """Validate a complete captured file against one selected catalog identity."""
    expected = catalog.identity(path)
    if expected.size == 0:
        _empty_capture(logs, expected)
    else:
        got = parts.consume_logs(logs, parts.DiscardSink(), resume=True).finish()
        if got != expected:
            raise ValueError("captured file identity differs from catalog")
    return expected


def _empty_capture(logs, expected: parts.Identity):
    if len(logs) != 1:
        raise ValueError("empty-file export requires one complete capture")
    def complete_lines(source):
        for line in parts.bounded_lines(source):
            if line.removeprefix(parts.PREFIX).startswith("WOLF_EXPORT") and not line.endswith("\n"):
                raise ValueError("incomplete empty export marker")
            yield line

    with logs[0].open(encoding="ascii", errors="strict") as source:
        info, data = whole.decode_export(complete_lines(source))
    if data or info != whole.Export(expected.view, expected.generation, 0, 0):
        raise ValueError("empty export differs from selected catalog metadata")


def recover(catalog: Catalog, path: str, logs, output: Path) -> parts.Identity:
    """Use an explicit destination; never interpret a WolfFS name as a host path."""
    expected = catalog.identity(path)
    if expected.size == 0:
        # An ordinary empty export carries no path. Its known byte content
        # is uniquely empty; do not claim that the capture identified its name.
        _empty_capture(logs, expected)
        with output.open("xb"):
            pass
    else:
        parts.save_pinned_parts(logs, output, expected)
    return expected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    listing = sub.add_parser("list", help="show committed catalog metadata")
    listing.add_argument("catalog", type=Path)
    diff = sub.add_parser("compare", help="compare an older and current catalog")
    diff.add_argument("previous", type=Path)
    diff.add_argument("current", type=Path)
    plan = sub.add_parser("plan", help="print an exact command for a selected path and part")
    plan.add_argument("catalog", type=Path)
    plan.add_argument("path")
    plan.add_argument("--part", type=int, default=0)
    for action in ("verify", "recover"):
        p = sub.add_parser(action, help=f"{action} a capture pinned to catalog metadata")
        p.add_argument("catalog", type=Path)
        p.add_argument("path")
        p.add_argument("logs", nargs="+", type=Path)
        if action == "recover":
            p.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        if args.action == "compare":
            for delta in compare(load_catalog(args.previous), load_catalog(args.current)):
                print(f"{delta.kind}: {json.dumps(delta.path.decode('ascii'))}")
            print("Compared committed metadata; contents not verified.")
            return
        catalog = load_catalog(args.catalog)
        if args.action == "list":
            print(f"{catalog.view} generation {catalog.generation}; {len(catalog.records)} files")
            for r in catalog.records:
                print(f"{json.dumps(r.path.decode('ascii'))} {r.size} bytes CRC32 {r.crc:08x} {r.part_count} parts")
            print("Committed metadata only; contents not verified.")
        elif args.action == "plan":
            r = catalog.get(args.path)
            print(f"{r.size} bytes; {r.part_count} parts; committed CRC32 {r.crc:08x}")
            print(command(catalog, args.path, args.part))
        else:
            info = (recover(catalog, args.path, args.logs, args.output) if args.action == "recover"
                    else verify_capture(catalog, args.path, args.logs))
            print(f"{'Saved' if args.action == 'recover' else 'Verified'} {info.size} bytes "
                  f"against {info.view} generation {info.generation}, CRC32 {info.crc:08x}.")
            if info.size == 0:
                print("Empty contents verified; the ordinary export does not identify a path.")
    except (OSError, ValueError) as error:
        parser.exit(1, f"Catalog recovery refused: {error}\n")


if __name__ == "__main__":
    main()
