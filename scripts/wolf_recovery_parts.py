#!/usr/bin/env python3
"""Inspect, resume or assemble ordered WolfRecovery parts; publish only a valid whole file."""
import argparse
import json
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
PATH = re.compile(r"WOLF_PART_PATH hex=([0-9a-f]{2,2046})")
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
    return (1 <= len(names) <= 32 and len(path) <= 1023 and all(1 <= len(n) <= 255 for n in names)
            and all(32 <= b <= 126 for b in path))


def part_count(size: int) -> int:
    """Empty files still have one path-bearing zero-byte frame."""
    if not 0 <= size <= U64:
        raise ValueError("invalid file size")
    return max(1, (size + PART_BYTES - 1) // PART_BYTES)


def pinned_command(identity: Identity, index: int) -> str:
    if (identity.view not in ("current", "previous") or
            not 1 <= identity.generation <= U64 or not 0 <= identity.crc <= 0xffffffff or
            (identity.size == 0 and identity.crc != 0) or
            not valid_path(identity.path) or not 0 <= index < part_count(identity.size)):
        raise ValueError("invalid pinned file identity or part index")
    prefix = "previous " if identity.view == "previous" else ""
    return (f"{prefix}export-pinned {identity.generation} {identity.size} "
            f"{identity.crc:08x} {index} {json.dumps(identity.path.decode('ascii'))}")


ABORT = "WOLF_PART_ABORT discard all provisional bytes"


@dataclass(frozen=True)
class Progress:
    identity: Identity | None
    accepted: int
    next_index: int
    discarded: int
    complete: bool

    def next_command(self) -> str | None:
        if self.complete or self.identity is None:
            return None
        return pinned_command(self.identity, self.next_index)


def possible_cut(raw: str, line: str, markers: tuple[str, ...]) -> bool:
    """Only a physical EOF without a line delimiter can be a torn marker."""
    if raw.endswith(("\r", "\n")):
        return False
    # The transport may cut inside the machine-output prefix itself.
    if raw and PREFIX.startswith(raw):
        return True
    return any(marker.startswith(line) or line.startswith(marker + " ") for marker in markers)


class PartAssembler:
    """One ordered file identity across separate serial captures.

    A part is buffered (at most 64 KiB) and released to a staging sink
    only after its complete frame and observed part CRC validate. The
    file is not accepted until all parts and the committed CRC validate.
    """

    def __init__(self, sink, expected: Identity | None = None):
        self.sink = sink
        self.expected = expected
        self.identity = None
        self.pinned_header = None
        self.index = self.total = self.whole_crc = self.discarded = 0
        self.failed = False

    def progress(self) -> Progress:
        if self.failed:
            raise ValueError("part assembler is failed; restart with verified captures")
        complete = self.identity is not None and self.index > 0 and self.total == self.identity.size
        if complete and self.whole_crc != self.identity.crc:
            raise ValueError("committed CRC32 mismatch")
        return Progress(self.identity, self.total, self.index, self.discarded, complete)

    def consume(self, lines, *, resume: bool = False):
        """Consume one capture. Resume mode can discard only ABORT or torn EOF.

        Newline-terminated malformed/CRC-mismatched frames and mixed identities
        still fail closed, even in resume mode.
        """
        if self.failed:
            raise ValueError("part assembler is failed; restart with verified captures")
        try:
            self._consume(lines, resume=resume)
        except (ValueError, OSError):
            self.failed = True
            raise

    def _consume(self, lines, *, resume: bool):
        header = None
        awaiting_path = False
        part_end = 0
        payload = bytearray()
        part_crc = 0
        iterator = iter(lines)

        def cut_at_eof(raw, line, markers):
            if not resume or not possible_cut(raw, line, markers):
                return False
            if next(iterator, None) is not None:
                raise ValueError("torn marker before end of capture")
            return True

        for raw in iterator:
            line = raw.rstrip("\r\n").removeprefix(PREFIX)
            markers = (("WOLF_PART_BEGIN",) if header is None else
                       ("WOLF_PART_PATH", "WOLF_PART_ABORT") if awaiting_path else
                       ("WOLF_PART_DATA", "WOLF_PART_END", "WOLF_PART_ABORT"))
            # A cut can leave a syntactically plausible but shortened
            # decimal/hex field. In resume mode no unterminated marker
            # is trusted, even if it happens to match the full regex.
            if cut_at_eof(raw, line, markers):
                if header is None and self.progress().complete and line.startswith("WOLF_PART"):
                    raise ValueError("extra part marker after complete file")
                break
            if not line.startswith("WOLF_PART"):
                if header is not None:
                    raise ValueError("unexpected line inside part")
                continue
            if match := BEGIN.fullmatch(line):
                if header is not None or self.progress().complete:
                    raise ValueError("duplicate or extra part")
                view, gen, size, crc, num, offset, length = match.groups()
                generation, size, num, offset, length = map(int, (gen, size, num, offset, length))
                committed = int(crc, 16)
                regular = offset < size and length == min(PART_BYTES, size - offset)
                empty = size == num == offset == length == committed == 0
                if not (1 <= generation <= U64 and 0 <= size <= U64 and
                        num == self.index and offset == self.total == num * PART_BYTES and
                        (regular or empty)):
                    raise ValueError("invalid part bounds or sequence")
                header = (view, generation, size, committed)
                if self.expected is not None and header != (
                        self.expected.view, self.expected.generation,
                        self.expected.size, self.expected.crc):
                    raise ValueError("captured file identity differs from catalog")
                if self.pinned_header is not None and header != self.pinned_header:
                    raise ValueError("file metadata changed between parts or retries")
                self.pinned_header = header
                awaiting_path = True
                part_end = offset + length
                payload.clear()
                part_crc = 0
            elif match := PATH.fullmatch(line):
                if header is None or not awaiting_path:
                    raise ValueError("unexpected path")
                path = bytes.fromhex(match[1])
                if not valid_path(path):
                    raise ValueError("invalid file path")
                new_identity = Identity(*header, path)
                if self.expected is not None and new_identity != self.expected:
                    raise ValueError("captured file identity differs from catalog")
                if self.identity is not None and new_identity != self.identity:
                    raise ValueError("file identity changed between parts or retries")
                self.identity = new_identity
                awaiting_path = False
            elif match := DATA.fullmatch(line):
                if header is None or awaiting_path:
                    raise ValueError("data before part header and path")
                chunk = bytes.fromhex(match[2])
                at = self.total + len(payload)
                if int(match[1]) != at or not chunk or len(chunk) != min(CHUNK, part_end - at):
                    raise ValueError("invalid data offset or length")
                payload.extend(chunk)
                part_crc = zlib.crc32(chunk, part_crc)
            elif match := END.fullmatch(line):
                if header is None or awaiting_path:
                    raise ValueError("end before part header and path")
                if (int(match[1]), int(match[2]), int(match[3], 16)) != (
                        self.index, part_end, part_crc) or self.total + len(payload) != part_end:
                    raise ValueError("incomplete or CRC-mismatched part")
                crc = zlib.crc32(payload, self.whole_crc)
                if part_end == self.identity.size and crc != self.identity.crc:
                    raise ValueError("committed CRC32 mismatch")
                if self.sink.write(payload) != len(payload):
                    raise OSError("short staging write")
                self.total = part_end
                self.whole_crc = crc
                self.index += 1
                header = None
                payload.clear()
            elif line == ABORT and resume and header is not None:
                self.discarded += 1
                header = None
                payload.clear()
            else:
                raise ValueError("aborted or malformed part")
        if header is not None:
            if not resume:
                raise ValueError("incomplete part")
            self.discarded += 1

    def finish(self) -> Identity:
        if not self.progress().complete:
            raise ValueError("incomplete file")
        return self.identity


def receive_parts(lines, sink) -> Identity:
    """Strict single-capture receiver; no toleration of interrupted frames."""
    assembler = PartAssembler(sink)
    assembler.consume(lines)
    return assembler.finish()


def bounded_lines(source):
    # A maximum WolfFS path in hex fits easily. Refuse unbounded lines.
    while line := source.readline(2048):
        if len(line) == 2048 and not line.endswith("\n"):
            raise ValueError("oversized serial line")
        yield line


def consume_logs(logs, sink, *, resume: bool, expected: Identity | None = None) -> PartAssembler:
    assembler = PartAssembler(sink, expected)
    for log in logs:
        with log.open(encoding="ascii", errors="strict") as source:
            assembler.consume(bounded_lines(source), resume=resume)
    return assembler


class DiscardSink:
    def write(self, data) -> int:
        return len(data)


def inspect_parts(logs) -> Progress:
    """Re-read saved captures, without creating any output or staging file."""
    return consume_logs(logs, DiscardSink(), resume=True).progress()


def _save_logs(logs, output: Path, *, resume: bool, expected: Identity | None = None) -> Identity:
    """Stage in the destination directory, then atomically create a hard link.

    Existing paths and filesystems without hard links fail closed.
    """
    temporary = None
    try:
        with tempfile.NamedTemporaryFile(mode="wb", dir=output.parent,
                                         prefix=".wolf-part-", delete=False) as stage:
            temporary = Path(stage.name)
            info = consume_logs(logs, stage, resume=resume, expected=expected).finish()
            if expected is not None and info != expected:
                raise ValueError("captured file identity differs from catalog")
            stage.flush()
            os.fsync(stage.fileno())
        # Atomic, exclusive publication; never replace another file.
        os.link(temporary, output)
        return info
    finally:
        if temporary is not None:
            temporary.unlink(missing_ok=True)


def save_parts(serial_log: Path, output: Path) -> Identity:
    return _save_logs([serial_log], output, resume=False)


def save_resumed_parts(logs, output: Path) -> Identity:
    return _save_logs(logs, output, resume=True)


def save_pinned_parts(logs, output: Path, expected: Identity) -> Identity:
    """Recover only the explicitly selected catalog identity, without overwriting."""
    return _save_logs(logs, output, resume=True, expected=expected)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("serial_log", type=Path)
    parser.add_argument("output", type=Path, nargs="?")
    parser.add_argument("--resume", action="store_true", help="accept capture cuts, require a verified whole file")
    parser.add_argument("--inspect", action="store_true", help="report accepted prefix and next command, no output")
    parser.add_argument("--log", type=Path, action="append", default=[],
                        help="additional capture in chronological order (repeatable)")
    args = parser.parse_args()
    if args.inspect:
        if args.output is not None or args.resume:
            parser.error("--inspect takes no output or --resume")
    elif args.output is None or (args.log and not args.resume):
        parser.error("an output is required; additional captures require --resume or --inspect")
    logs = [args.serial_log, *args.log]
    try:
        if args.inspect:
            progress = inspect_parts(logs)
            print(f"Accepted {progress.accepted} bytes; {progress.discarded} incomplete attempts discarded.")
            if progress.complete:
                print("Complete file matches its committed CRC32; safe to assemble from these captures.")
            elif command := progress.next_command():
                print(f"Next command: {command}")
            else:
                print("No complete path identity yet; repeat part 0 of the intended file.")
            return
        info = save_resumed_parts(logs, args.output) if args.resume else save_parts(args.serial_log, args.output)
    except (OSError, ValueError) as error:
        parser.exit(1, f"Part recovery refused: {error}\n")
    print(f"Saved {info.size} bytes from {info.view} generation {info.generation}, CRC32 {info.crc:08x}")


if __name__ == "__main__":
    main()
