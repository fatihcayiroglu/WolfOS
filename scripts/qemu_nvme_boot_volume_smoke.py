#!/usr/bin/env python3
"""Require the A/B boot decision to run on a disk QEMU emulates.

The validator writes a GPT disk with the three WolfOS partitions:
the slot record (two copies, A confirmed at version 7, B staged at version
8 and active), slot A with a 100000-byte image and slot B with a
200000-byte image. Each slot header carries the image's manifest and 64
zero bytes in place of a signature: no signing key exists, and none is
used. It boots the nvme-boot-volume-smoke kernel with the disk attached as
an NVMe namespace.

The kernel must find the partitions, load the newer record copy, measure
both images (length and SHA-256), and, with no provisioned keys, refuse
both images and decide Recovery without writing anything. The validator
compares every printed value with what it wrote, checks that the number
of blocks read is exactly what reading the GPT, the record and both whole
images twice takes, and after QEMU exits checks that the disk image did
not change. This is emulator evidence only, and it is not a signed boot.

Recovery must then explain the refusal in the exact expected words and run
its console on COM1: once the kernel prints WOLFOS_RECOVERY_CONSOLE_READY,
the validator types a fixed script (help, a status with a backspace, an
unknown word, a non-ASCII line, an overlong line between two "power off"
lines, then "poweroff") and requires the exact transcript, including that
an interrupted confirmation does not act and that the final line returns
the power-off act.

The disk also carries the optional data partition with a WolfFS volume the
validator writes: a text note, a small binary file and a file larger than
Recovery shows. The typed script lists the files and asks to show each of
them and a missing one; the console must print the note whole (its long
line cut at 72 characters), refuse the binary and the large file and name
the missing one, read exactly the blocks that takes, and try no write.
A distinct previous commit excludes backup.tar; explicit previous commands
read only that generation, then a regular list returns to the newest.
Quoted paths also round-trip a literal name with spaces, quotes and backslashes
through commands longer than the former console limit.
Binary export proves byte-exact current and previous reads with two passes.
"""
from pathlib import Path
import hashlib
import io
import json
import re
import struct
import subprocess
import sys
import tempfile
import threading
import time
import zlib

import wolf_recovery_parts as parts

BLOCK = 512
BLOCKS = 2304
DISK_BYTES = BLOCK * BLOCKS
ENTRIES = 128
ENTRY_BYTES = 128
ARRAY_BLOCKS = ENTRIES * ENTRY_BYTES // BLOCK
FIRST_USABLE = 2 + ARRAY_BLOCKS
LAST_USABLE = BLOCKS - 2 - ARRAY_BLOCKS
SERIAL = "wolfos-boot0"

RECORD = (40, 41)
SLOT_A = (64, 1023)
SLOT_B = (1024, 1983)
DATA = (1984, LAST_USABLE)
A_VERSION, A_LEN = 7, 100_000
B_VERSION, B_LEN = 8, 200_000
KEY_ID = 1


def guid(a: int, b: int, c: int, d: bytes) -> bytes:
    return struct.pack("<IHH", a, b, c) + d


RECORD_TYPE = guid(0x5A3C1E70, 0x9B2D, 0x4F61, bytes.fromhex("8e471d0c6a2b9f30"))
SLOT_A_TYPE = guid(0x5A3C1E70, 0x9B2D, 0x4F61, bytes.fromhex("8e471d0c6a2b9f31"))
SLOT_B_TYPE = guid(0x5A3C1E70, 0x9B2D, 0x4F61, bytes.fromhex("8e471d0c6a2b9f32"))
DATA_TYPE = guid(0x5A3C1E70, 0x9B2D, 0x4F61, bytes.fromhex("8e471d0c6a2b9f33"))

# The WolfFS volume on the data partition (kernel/src/wolffs.rs layout).
WOLFFS_MAGIC = b"WOLFFS01"
WOLFFS_GENERATION = 13
PREVIOUS_GENERATION = WOLFFS_GENERATION - 1
SHOW_MAX = 4096
EXPORT_MAX = 65536
SHOW_WIDTH = 72
MAX_LINE = 2 * 1023 + 112
NOTE_LINES = (
    "WolfOS notes",
    "",
    "Wi-Fi: home-5g, router in the hall cupboard.",
    "Backup disk: blue USB drive, labelled 2026; keep it away from the cat at all times please ok",
)
NOTE = ("\n".join(NOTE_LINES) + "\n").encode()
PHOTO = bytes([0x89]) + b"PNG\r\n\x1a\n" + bytes(range(56))
BACKUP = bytes((i * 7 + 3) & 0xFF for i in range(5000))
ARCHIVE = bytes((i * 17 + (i >> 8)) & 0xFF for i in range(70003))
EXACT_NAME = " " + '\\"' * 15 + " "
EXACT_TEXT = b"exact path\n"
DIRECTORIES = ('\\"' * 16,) * 7
EXACT_PATH = "/".join((*DIRECTORIES, EXACT_NAME))
EXACT_QUOTED = json.dumps(EXACT_PATH)
assert len(EXACT_NAME) == 32 and len(EXACT_PATH) == 263
DATA_FILES = (("notes.txt", NOTE), ("photo.png", PHOTO), (EXACT_PATH, EXACT_TEXT), ("archive.bin", ARCHIVE), ("empty.txt", b""), ("backup.tar", BACKUP))
PREVIOUS_FILES = DATA_FILES[:-1]

FORBIDDEN = (
    "WOLFOS_NVME_ERROR",
    "WOLFOS_BOOT_VOLUME_TEST_FAILED",
    "WOLFOS_SMP_TEST_FAILED",
    "WOLFOS_EXCEPTION_DE",
    "WOLFOS_EXCEPTION_UD",
    "WOLFOS_EXCEPTION_DF",
    "WOLFOS_EXCEPTION_GP",
    "WOLFOS_EXCEPTION_PF",
    "WOLFOS_PANIC",
    "WOLFOS_RECOVERY_SAY_ERROR",
    "WOLFOS_RECOVERY_CONSOLE_ERROR",
)
BEGIN = re.compile(r"(?m)^WOLFOS_NVME_BEGIN bdf=00:[0-9a-f]{2}\.[0-7] vendor=0x1b36 device=0x0010 ")
LAYOUT = re.compile(
    r"(?m)^WOLFOS_BOOT_VOLUME_LAYOUT block_bytes=([0-9]+) blocks=([0-9]+) "
    r"record=([0-9]+)-([0-9]+) a=([0-9]+)-([0-9]+) b=([0-9]+)-([0-9]+) "
    r"data=([0-9]+)-([0-9]+)\r?$"
)
RECORD_LINE = re.compile(
    r"(?m)^WOLFOS_BOOT_VOLUME_RECORD generation=([0-9]+) active=([ab]) floor=([0-9]+) "
    r"loaded_from=([01]) a=([a-z]+):([0-9]+):([0-9]+) b=([a-z]+):([0-9]+):([0-9]+)\r?$"
)
SLOT = re.compile(
    r"(?m)^WOLFOS_BOOT_VOLUME_SLOT slot=([ab]) len=([0-9]+) sha256=([0-9a-f]{64}) "
    r"manifest_version=([0-9]+) key_id=([0-9]+)\r?$"
)
SLOT_ANY = re.compile(r"(?m)^WOLFOS_BOOT_VOLUME_SLOT ")
OK = re.compile(
    r"(?m)^WOLFOS_BOOT_VOLUME_OK decision=([a-z]+) (.*?)\r?$"
)
# The exact words Recovery shows a person for this disk: no keys are
# provisioned, so both readable images are refused.
RECOVERY_WORDS = (
    "WolfOS Recovery: no system was started.",
    "System slot A is not signed by a trusted key or does not match its boot record.",
    "System slot B is not signed by a trusted key or does not match its boot record.",
    "This build has no trusted system image keys, so no system image can start.",
    "Type help to see what you can do.",
)
SAY = re.compile(r"(?m)^WOLFOS_RECOVERY_SAY (.*?)\r?$")
SAY_END = re.compile(r"(?m)^WOLFOS_RECOVERY_SAY_END lines=([0-9]+)\r?$")
HELP = (
    "status    say again why no system started",
    "retry     check the disk and the system slots again",
    "reboot    restart the machine (type it twice)",
    "power off turn the machine off (type it twice)",
    "files     list your files on the data partition",
    "show NAME print a small text file (read only)",
    "check     check every file against its checksum",
    "previous files     list files in the previous generation",
    "previous show NAME print an older text file (read only)",
    "previous check     check files in the previous generation",
    "export NAME copy a checked file over the console",
    "previous export NAME copy an older checked file",
    "paths     list exact quoted paths and sizes",
    'show-path "PATH" print an exact path from paths',
    'export-path "PATH" copy an exact path from paths',
    "previous paths / show-path / export-path select the older generation",
    'export-part INDEX "PATH" copy a 64 KiB provisional part (index starts at 0)',
    'previous export-part INDEX "PATH" copy an older provisional part',
    'export-pinned GEN SIZE CRC INDEX "PATH" require catalog metadata before reading',
    'previous export-pinned GEN SIZE CRC INDEX "PATH" pin the older generation',
    'inspect-path "PATH" report committed size, CRC32 and parts without reading contents',
    'verify-path "PATH" read one entire file and compare with its committed CRC32',
    "previous inspect-path / verify-path select the older generation",
    "catalog   export a metadata-only file catalog",
    "previous catalog   export an older metadata-only catalog",
)


def shown(lines: tuple[str, ...]) -> tuple[str, ...]:
    """A shown text file: each line, cut into SHOW_WIDTH pieces."""
    out = []
    for line in lines:
        if not line:
            out.append("")
        out.extend(line[i:i + SHOW_WIDTH] for i in range(0, len(line), SHOW_WIDTH))
    return tuple(out)


FILES_ANSWER = (
    *(f"{name}  {len(data)} bytes" for name, data in DATA_FILES),
    f"{len(DATA_FILES)} files, {sum(len(data) for _, data in DATA_FILES)} bytes, "
    f"volume generation {WOLFFS_GENERATION}.",
)
SHOW_NOTE = (*shown(NOTE_LINES), f"(end of notes.txt, {len(NOTE)} bytes)")
SHOW_PHOTO = (f"photo.png is not plain text ({len(PHOTO)} bytes), so it is not shown.",)
SHOW_BACKUP = (
    f"backup.tar has {len(BACKUP)} bytes; Recovery shows files of at most {SHOW_MAX} bytes.",
)
SHOW_MISSING = ("There is no file named diary.txt.",)
CHECK_ANSWER = (
    f"Checked {len(DATA_FILES)} files, {sum(len(data) for _, data in DATA_FILES)} bytes, "
    f"volume generation {WOLFFS_GENERATION}: all match their checksums.",
)
PREVIOUS_NOTICE = "Requested previous generation only (read-only; may be out of date)."
PREVIOUS_LIST = (
    PREVIOUS_NOTICE,
    *(f"{name}  {len(data)} bytes" for name, data in PREVIOUS_FILES),
    f"{len(PREVIOUS_FILES)} files, {sum(len(data) for _, data in PREVIOUS_FILES)} bytes, "
    f"volume generation {PREVIOUS_GENERATION}.",
)
PREVIOUS_CHECK = (
    PREVIOUS_NOTICE,
    f"Checked {len(PREVIOUS_FILES)} files, {sum(len(data) for _, data in PREVIOUS_FILES)} bytes, "
    f"volume generation {PREVIOUS_GENERATION}: all match their checksums.",
)
PREVIOUS_NOTE = (PREVIOUS_NOTICE, f"Previous volume generation {PREVIOUS_GENERATION} (read-only).", *SHOW_NOTE)
PREVIOUS_MISSING = (PREVIOUS_NOTICE, "There is no file named backup.tar.")
PREVIOUS_USAGE = 'Type previous files, previous paths, previous check, previous catalog, previous show NAME, previous export NAME, previous show-path "PATH", previous export-path "PATH", previous export-part INDEX "PATH", previous export-pinned GEN SIZE CRC INDEX "PATH", previous inspect-path "PATH", or previous verify-path "PATH".'
PATHS_ANSWER = (
    *(f"{json.dumps(name)}  {len(data)} bytes" for name, data in DATA_FILES),
    FILES_ANSWER[-1],
)
PREVIOUS_PATHS = (
    PREVIOUS_NOTICE,
    *(f"{json.dumps(name)}  {len(data)} bytes" for name, data in PREVIOUS_FILES),
    PREVIOUS_LIST[-1],
)
EXACT_SHOW_COMMAND = f"show-path {EXACT_QUOTED}"
EXACT_EXPORT_COMMAND = f"previous export-path {EXACT_QUOTED}"
EXACT_VERIFY_COMMAND = f"verify-path {EXACT_QUOTED}"
PREVIOUS_EXACT_INSPECT_COMMAND = f"previous inspect-path {EXACT_QUOTED}"
BAD_VERIFY_COMMAND = 'verify-path "bad\\q"'
assert len(PREVIOUS_EXACT_INSPECT_COMMAND) <= MAX_LINE
assert len(EXACT_SHOW_COMMAND) > 160 and len(EXACT_EXPORT_COMMAND) <= MAX_LINE
EXACT_SHOW = ("exact path", f"(end of {EXACT_PATH}, {len(EXACT_TEXT)} bytes)")
BAD_PATH_COMMAND = 'show-path "bad\\q"'
BAD_PATH = ("Use a quoted path from paths (escape quotes and backslashes).",)



def inspection_lines(view: str, generation: int, path: str, data: bytes, verified: bool) -> tuple[str, ...]:
    return (
        f"File: {json.dumps(path)}",
        f"Generation {generation} ({view}): {len(data)} bytes, committed CRC32 {zlib.crc32(data):08x}.",
        f"Export parts: {max(1, -(-len(data)//EXPORT_MAX))} (64 KiB maximum per part; use export-path for small files).",
        "Contents match committed CRC32 (read-only)." if verified else "Contents not read; metadata only.",
    )


def catalog_lines(view: str, generation: int, files) -> tuple[str, ...]:
    crc = zlib.crc32(struct.pack("<BQ", view == "previous", generation))
    lines = [f"WOLF_CATALOG_BEGIN view={view} generation={generation}"]
    for name, data in files:
        path = name.encode("ascii")
        committed = zlib.crc32(data)
        crc = zlib.crc32(struct.pack("<H", len(path)) + path + struct.pack("<QI", len(data), committed), crc)
        lines.append(f"WOLF_CATALOG_FILE path={path.hex()} size={len(data)} crc={committed:08x}")
    lines.append(f"WOLF_CATALOG_END generation={generation} files={len(files)} bytes={sum(len(data) for _, data in files)} crc={crc:08x}")
    return tuple(lines)


def export_lines(view: str, generation: int, data: bytes) -> tuple[str, ...]:
    crc = zlib.crc32(data)
    return (
        f"WOLF_EXPORT_BEGIN view={view} generation={generation} size={len(data)} crc={crc:08x}",
        *(f"WOLF_EXPORT_DATA offset={at} hex={data[at:at+32].hex()}" for at in range(0, len(data), 32)),
        f"WOLF_EXPORT_END generation={generation} size={len(data)} crc={crc:08x}",
    )


def part_lines(view: str, generation: int, path: str, data: bytes, index: int) -> tuple[str, ...]:
    offset = index * EXPORT_MAX
    part = data[offset:offset + EXPORT_MAX]
    assert part or (not data and index == 0)
    return (
        f"WOLF_PART_BEGIN view={view} generation={generation} size={len(data)} crc={zlib.crc32(data):08x} part={index} offset={offset} length={len(part)}",
        f"WOLF_PART_PATH hex={path.encode('ascii').hex()}",
        *(f"WOLF_PART_DATA offset={offset+at} hex={part[at:at+32].hex()}" for at in range(0, len(part), 32)),
        f"WOLF_PART_END part={index} end={offset+len(part)} crc={zlib.crc32(part):08x}",
    )


def pin_command(view: str, generation: int, path: str, data: bytes, index: int) -> str:
    prefix = "previous " if view == "previous" else ""
    return f"{prefix}export-pinned {generation} {len(data)} {zlib.crc32(data):08x} {index} {json.dumps(path)}"


ARCHIVE_FIRST = 'previous export-part 0 "archive.bin"'
ARCHIVE_SECOND = pin_command("previous", PREVIOUS_GENERATION, "archive.bin", ARCHIVE, 1)
EMPTY_CURRENT = pin_command("current", WOLFFS_GENERATION, "empty.txt", b"", 0)
EMPTY_PREVIOUS = pin_command("previous", PREVIOUS_GENERATION, "empty.txt", b"", 0)
EXACT_PIN = pin_command("current", WOLFFS_GENERATION, EXACT_PATH, EXACT_TEXT, 0)
PIN_CHANGED = "Pinned file metadata differs; no export started."
PIN_USAGE = 'Use export-pinned GEN SIZE CRC INDEX "PATH" (eight lowercase hex CRC digits).'
BAD_PINS = (
    pin_command("current", PREVIOUS_GENERATION, "archive.bin", ARCHIVE, 0),
    f'export-pinned {WOLFFS_GENERATION} {len(ARCHIVE)+1} {zlib.crc32(ARCHIVE):08x} 0 "archive.bin"',
    f'export-pinned {WOLFFS_GENERATION} {len(ARCHIVE)} {zlib.crc32(ARCHIVE)^1:08x} 0 "archive.bin"',
)
assert len(EXACT_PIN) <= MAX_LINE
UNKNOWN = "Unknown command. Type help to see the commands."
CONFIRM = "Type power off again to confirm."
TOO_LONG = "That line is too long. Type help to see the commands."
# What the validator types, and the exact console transcript it requires.
CONSOLE_SCRIPT = (
    (b"help\r\n", "help", HELP),
    (b"files\r", "files", FILES_ANSWER),
    (b"paths\r", "paths", PATHS_ANSWER),
    ((EXACT_SHOW_COMMAND + "\r").encode(), EXACT_SHOW_COMMAND, EXACT_SHOW),
    ((BAD_PATH_COMMAND + "\r").encode(), BAD_PATH_COMMAND, BAD_PATH),
    (b"show notes.txt\r", "show notes.txt", SHOW_NOTE),
    (b"show photo.png\r", "show photo.png", SHOW_PHOTO),
    (b"show backup.tar\r", "show backup.tar", SHOW_BACKUP),
    (b"show diary.txt\r", "show diary.txt", SHOW_MISSING),
    (b"check\r", "check", CHECK_ANSWER),
    (b"export backup.tar\r", "export backup.tar", export_lines("current", WOLFFS_GENERATION, BACKUP)),
    (b"export archive.bin\r", "export archive.bin",
     (f"archive.bin has {len(ARCHIVE)} bytes; export limit is {EXPORT_MAX} bytes.",)),
    (b"previous files\r", "previous files", PREVIOUS_LIST),
    (b"previous paths\r", "previous paths", PREVIOUS_PATHS),
    ((EXACT_EXPORT_COMMAND + "\r").encode(), EXACT_EXPORT_COMMAND,
     (PREVIOUS_NOTICE, *export_lines("previous", PREVIOUS_GENERATION, EXACT_TEXT))),
    (b"previous show notes.txt\r", "previous show notes.txt", PREVIOUS_NOTE),
    (b"previous show backup.tar\r", "previous show backup.tar", PREVIOUS_MISSING),
    (b"previous check\r", "previous check", PREVIOUS_CHECK),
    (b"previous export photo.png\r", "previous export photo.png",
     (PREVIOUS_NOTICE, *export_lines("previous", PREVIOUS_GENERATION, PHOTO))),
    (b"previous export backup.tar\r", "previous export backup.tar", PREVIOUS_MISSING),
    (b'previous export-part 0 "archive.bin"\r', 'previous export-part 0 "archive.bin"',
     (PREVIOUS_NOTICE, *part_lines("previous", PREVIOUS_GENERATION, "archive.bin", ARCHIVE, 0))),
    ((ARCHIVE_SECOND + "\r").encode(), ARCHIVE_SECOND,
     (PREVIOUS_NOTICE, *part_lines("previous", PREVIOUS_GENERATION, "archive.bin", ARCHIVE, 1))),
    (b'previous export-part 2 "archive.bin"\r', 'previous export-part 2 "archive.bin"',
     (PREVIOUS_NOTICE, "No such export part; parts start at 0.")),
    (b'export-part +1 "archive.bin"\r', 'export-part +1 "archive.bin"',
     ('Use export-part INDEX "PATH" (zero-based index, quoted path).',)),
    (b'inspect-path "archive.bin"\r', 'inspect-path "archive.bin"',
     inspection_lines("current", WOLFFS_GENERATION, "archive.bin", ARCHIVE, False)),
    ((EXACT_VERIFY_COMMAND + "\r").encode(), EXACT_VERIFY_COMMAND,
     inspection_lines("current", WOLFFS_GENERATION, EXACT_PATH, EXACT_TEXT, True)),
    ((PREVIOUS_EXACT_INSPECT_COMMAND + "\r").encode(), PREVIOUS_EXACT_INSPECT_COMMAND,
     (PREVIOUS_NOTICE, *inspection_lines("previous", PREVIOUS_GENERATION, EXACT_PATH, EXACT_TEXT, False))),
    (b'previous verify-path "archive.bin"\r', 'previous verify-path "archive.bin"',
     (PREVIOUS_NOTICE, *inspection_lines("previous", PREVIOUS_GENERATION, "archive.bin", ARCHIVE, True))),
    (b'previous verify-path "backup.tar"\r', 'previous verify-path "backup.tar"', PREVIOUS_MISSING),
    ((BAD_VERIFY_COMMAND + "\r").encode(), BAD_VERIFY_COMMAND, BAD_PATH),
    (b"catalog\r", "catalog", catalog_lines("current", WOLFFS_GENERATION, DATA_FILES)),
    (b"previous catalog\r", "previous catalog",
     (PREVIOUS_NOTICE, *catalog_lines("previous", PREVIOUS_GENERATION, PREVIOUS_FILES))),
    *((cmd.encode() + b"\r", cmd, (PIN_CHANGED,)) for cmd in BAD_PINS),
    ((EMPTY_CURRENT + "\r").encode(), EMPTY_CURRENT,
     part_lines("current", WOLFFS_GENERATION, "empty.txt", b"", 0)),
    ((EMPTY_PREVIOUS + "\r").encode(), EMPTY_PREVIOUS,
     (PREVIOUS_NOTICE, *part_lines("previous", PREVIOUS_GENERATION, "empty.txt", b"", 0))),
    ((EXACT_PIN + "\r").encode(), EXACT_PIN,
     part_lines("current", WOLFFS_GENERATION, EXACT_PATH, EXACT_TEXT, 0)),
    (b'export-pinned 13 0 00000000 1 "empty.txt"\r', 'export-pinned 13 0 00000000 1 "empty.txt"', (PIN_USAGE,)),
    (b"previous reboot\r", "previous reboot", (PREVIOUS_USAGE,)),
    (b"files\r", "files", FILES_ANSWER),
    (b"statuz\x08s\r", "status", RECOVERY_WORDS),
    (b"Frobnicate\n", "Frobnicate", (UNKNOWN,)),
    ("\u00e7\r".encode(), "not_ascii=1", (UNKNOWN,)),
    (b"power off\r\n", "power off", (CONFIRM,)),
    (b"x" * (MAX_LINE + 2) + b"\r", "too_long=1", (TOO_LONG,)),
    (b"POWER  OFF\r", "POWER  OFF", (CONFIRM,)),
    (b"poweroff\r", "poweroff", None),
)
CONSOLE_INPUT = b"".join(typed for typed, _, _ in CONSOLE_SCRIPT)
READY = "WOLFOS_RECOVERY_CONSOLE_READY input=COM1"
CONSOLE_LINE = re.compile(
    r"(?m)^(WOLFOS_RECOVERY_(?:IN|OUT_END|OUT|ACT|CONSOLE_READY)) (.*?)\r?$"
)


def expected_transcript() -> list[tuple[str, str]]:
    want = [("WOLFOS_RECOVERY_CONSOLE_READY", "input=COM1")]
    for _, echoed, answer in CONSOLE_SCRIPT:
        want.append(("WOLFOS_RECOVERY_IN", echoed))
        if answer is None:
            want.append(("WOLFOS_RECOVERY_ACT", "act=power_off"))
        else:
            want.extend(("WOLFOS_RECOVERY_OUT", line) for line in answer)
            want.append(("WOLFOS_RECOVERY_OUT_END", f"lines={len(answer)}"))
    return want


DATA_LINE = re.compile(
    r"(?m)^WOLFOS_RECOVERY_DATA reads=([0-9]+) writes_refused=([0-9]+) "
    r"volume_writes_refused=([0-9]+)\r?$"
)


def expected_data_reads() -> int:
    """Each data command mounts afresh: both superblock slots and the
    two-block directory. show then reads a file's blocks only if it fits SHOW_MAX
    and exists; check reads every file's blocks, whatever its size."""
    mount = 4
    reads = 0
    for _, echoed, _ in CONSOLE_SCRIPT:
        previous = echoed.startswith("previous ")
        files = PREVIOUS_FILES if previous else DATA_FILES
        cmd = echoed.removeprefix("previous ") if previous else echoed
        if cmd in ("files", "paths", "catalog"):
            reads += mount
        elif cmd == "check":
            reads += mount + sum(-(-len(data) // BLOCK) for _, data in files)
        elif cmd.startswith("export-part "):
            _, index, quoted = cmd.split(" ", 2)
            if not index.isdigit():
                continue
            reads += mount
            data = dict(files).get(json.loads(quoted))
            if data is not None:
                offset = int(index) * EXPORT_MAX
                if offset < len(data):
                    reads += -(-min(EXPORT_MAX, len(data) - offset) // BLOCK)
        elif cmd.startswith("export-pinned "):
            _, gen, count, crc, index, quoted = cmd.split(" ", 5)
            gen, count, index = int(gen), int(count), int(index)
            if not 0 <= index < max(1, -(-count // EXPORT_MAX)):
                continue
            reads += mount
            data = dict(files).get(json.loads(quoted))
            generation = PREVIOUS_GENERATION if previous else WOLFFS_GENERATION
            if data is not None and (gen, count, int(crc, 16)) == (generation, len(data), zlib.crc32(data)):
                reads += -(-min(EXPORT_MAX, len(data) - index * EXPORT_MAX) // BLOCK)
        elif cmd.startswith(("inspect-path ", "verify-path ")):
            try:
                path = json.loads(cmd.split(" ", 1)[1])
            except json.JSONDecodeError:
                continue
            reads += mount
            data = dict(files).get(path)
            if cmd.startswith("verify-path ") and data is not None:
                reads += -(-len(data) // BLOCK)
        elif cmd.startswith(("show-path ", "export-path ")):
            # Exact-path commands emitted by the fixed script; malformed
            # escape syntax must not touch the disk.
            try:
                path = json.loads(cmd.split(" ", 1)[1])
            except json.JSONDecodeError:
                continue
            reads += mount
            data = dict(files).get(path)
            if data is not None:
                reads += (2 if cmd.startswith("export-path ") else 1) * -(-len(data) // BLOCK)
        elif cmd.startswith("show "):
            reads += mount
            data = dict(files).get(cmd[5:])
            if data is not None and len(data) <= SHOW_MAX:
                reads += -(-len(data) // BLOCK)
        elif cmd.startswith("export "):
            reads += mount
            data = dict(files).get(cmd[7:])
            if data is not None and len(data) <= EXPORT_MAX:
                reads += 2 * -(-len(data) // BLOCK)
    return reads


def wolffs_volume(blocks: int) -> bytes:
    """Two valid commits: slot 0 before backup.tar was added, slot 1
    newest. Their directories are disjoint; unchanged files share runs."""
    volume = bytearray(blocks * BLOCK)
    directory = bytearray(2 * BLOCK)
    # Seven directory entries followed by files, in directory order.
    # Both commits have the deepest possible path; only the current one
    # includes backup.tar. TREE=1 and length word=1 (two blocks).
    for index, name in enumerate(DIRECTORIES):
        entry_bytes = name.encode().ljust(32, b"\0") + struct.pack(
            "<QQQIHBB", 0, index + 1, 0, 0, index, 1, 0)
        directory[index * 64:(index + 1) * 64] = entry_bytes
    lba = 4
    for index, (path, data) in enumerate(DATA_FILES, start=len(DIRECTORIES)):
        name = path.rsplit("/", 1)[-1]
        parent = len(DIRECTORIES) if path == EXACT_PATH else 0
        count = -(-len(data) // BLOCK)
        entry_bytes = name.encode().ljust(32, b"\0") + struct.pack(
            "<QQQIHBB", len(data), lba if count else 0, count, zlib.crc32(data), parent, 0, 0)
        directory[index * 64:(index + 1) * 64] = entry_bytes
        volume[lba * BLOCK:lba * BLOCK + len(data)] = data
        lba += count
    assert lba + 2 <= blocks
    older_count = len(DIRECTORIES) + len(PREVIOUS_FILES)
    older_directory = bytearray(2 * BLOCK)
    older_directory[:older_count * 64] = directory[:older_count * 64]
    volume[lba * BLOCK:(lba + 2) * BLOCK] = older_directory
    tree_word = (1 << 31) | 1
    older_head = WOLFFS_MAGIC + struct.pack(
        "<QIIQQII", PREVIOUS_GENERATION, BLOCK, tree_word, blocks, lba,
        zlib.crc32(older_directory), older_count)
    assert len(older_head) == 48
    older_head += struct.pack("<I", zlib.crc32(older_head))
    volume[:len(older_head)] = older_head
    volume[2 * BLOCK:4 * BLOCK] = directory
    head = WOLFFS_MAGIC + struct.pack(
        "<QIIQQII", WOLFFS_GENERATION, BLOCK, tree_word, blocks, 2, zlib.crc32(directory),
        len(DIRECTORIES) + len(DATA_FILES))
    assert len(head) == 48
    head += struct.pack("<I", zlib.crc32(head))
    volume[BLOCK:BLOCK + len(head)] = head
    return bytes(volume)


OK_RECOVERY = re.compile(
    r"^refusals=image_rejected,image_rejected unread=0 trusted_keys=0 writes=0 reads=([0-9]+)$"
)


def image(version: int, length: int) -> bytes:
    """Same stream for both sides of the check; any bytes would do."""
    out = bytearray(length)
    state = 0x9E3779B9 ^ version
    for i in range(length):
        state ^= (state << 13) & 0xFFFFFFFF
        state ^= state >> 17
        state ^= (state << 5) & 0xFFFFFFFF
        out[i] = state & 0xFF
    return bytes(out)


def manifest(version: int, data: bytes) -> bytes:
    """boot_image_check::SystemImageManifest::canonical_bytes."""
    return (
        b"WSIM" + bytes([1]) + struct.pack("<QQ", version, len(data))
        + hashlib.sha256(data).digest() + struct.pack("<I", KEY_ID)
    )


def slot_header(version: int, data: bytes) -> bytes:
    """boot_volume slot block 0: magic, format, padding, manifest, signature."""
    head = b"WSIS" + bytes([1, 0, 0, 0]) + manifest(version, data) + bytes(64)
    assert len(head) == 8 + 57 + 64
    return head + bytes(BLOCK - len(head))


def record(generation: int, active: int, floor: int, slots) -> bytes:
    """boot_slots::encode. slots: (state, tries, version, digest) each."""
    out = bytearray(128)
    out[0:4] = b"WBSR"
    out[4] = 1
    out[5] = active
    out[8:12] = struct.pack("<I", generation)
    out[12:20] = struct.pack("<Q", floor)
    for index, (state, tries, version, digest) in enumerate(slots):
        at = 20 + 42 * index
        out[at] = state
        out[at + 1] = tries
        out[at + 2:at + 10] = struct.pack("<Q", version)
        out[at + 10:at + 42] = digest
    out[124:128] = struct.pack("<I", zlib.crc32(bytes(out[:124])))
    return bytes(out)


def entry(type_guid: bytes, unique: int, first: int, last: int, name: str) -> bytes:
    unique_guid = guid(0x77F0_0000 + unique, 0x2026, 0x4C12, bytes.fromhex("a1b2c3d4e5f60718"))
    out = type_guid + unique_guid + struct.pack("<QQQ", first, last, 0)
    label = name.encode("utf-16-le")
    return out + label + bytes(72 - len(label))


def header(at: int, alternate: int, entries_lba: int, entries_crc: int) -> bytes:
    disk_guid = guid(0x2C1E_0FA5, 0x1234, 0x4ABC, bytes.fromhex("9a8b7c6d5e4f3021"))
    fields = (
        b"EFI PART" + struct.pack("<IIII", 0x0001_0000, 92, 0, 0)
        + struct.pack("<QQQQ", at, alternate, FIRST_USABLE, LAST_USABLE)
        + disk_guid + struct.pack("<QIII", entries_lba, ENTRIES, ENTRY_BYTES, entries_crc)
    )
    assert len(fields) == 92
    crc = zlib.crc32(fields)
    fields = fields[:16] + struct.pack("<I", crc) + fields[20:]
    return fields + bytes(BLOCK - 92)


def make_disk() -> bytes:
    disk = bytearray(DISK_BYTES)
    mbr = bytearray(BLOCK)
    mbr[446 + 4] = 0xEE
    mbr[446 + 8:446 + 16] = struct.pack("<II", 1, BLOCKS - 1)
    mbr[510:512] = b"\x55\xaa"
    disk[0:BLOCK] = mbr
    array = b"".join([
        entry(RECORD_TYPE, 0, *RECORD, "wolfos-record"),
        entry(SLOT_A_TYPE, 1, *SLOT_A, "wolfos-a"),
        entry(SLOT_B_TYPE, 2, *SLOT_B, "wolfos-b"),
        entry(DATA_TYPE, 3, *DATA, "wolfos-data"),
    ])
    array += bytes(ENTRIES * ENTRY_BYTES - len(array))
    crc = zlib.crc32(array)
    disk[2 * BLOCK:2 * BLOCK + len(array)] = array
    disk[BLOCK:2 * BLOCK] = header(1, BLOCKS - 1, 2, crc)
    backup_array = LAST_USABLE + 1
    disk[backup_array * BLOCK:backup_array * BLOCK + len(array)] = array
    disk[(BLOCKS - 1) * BLOCK:] = header(BLOCKS - 1, 1, backup_array, crc)

    a, b = image(A_VERSION, A_LEN), image(B_VERSION, B_LEN)
    for (first, _), version, data in ((SLOT_A, A_VERSION, a), (SLOT_B, B_VERSION, b)):
        disk[first * BLOCK:(first + 1) * BLOCK] = slot_header(version, data)
        disk[(first + 1) * BLOCK:(first + 1) * BLOCK + len(data)] = data
    a_digest, b_digest = hashlib.sha256(a).digest(), hashlib.sha256(b).digest()
    # As boot_slots leaves them: install (gen 0), clear B (gen 1), stage B
    # (gen 2) with 3 tries. Copy 0 keeps the install, copy 1 the staged one.
    installed = record(0, 0, A_VERSION, [(2, 0, A_VERSION, a_digest), (0, 0, 0, bytes(32))])
    staged = record(2, 1, A_VERSION, [(2, 0, A_VERSION, a_digest), (1, 3, B_VERSION, b_digest)])
    disk[RECORD[0] * BLOCK:RECORD[0] * BLOCK + 128] = installed
    disk[RECORD[1] * BLOCK:RECORD[1] * BLOCK + 128] = staged
    data_blocks = DATA[1] - DATA[0] + 1
    disk[DATA[0] * BLOCK:(DATA[1] + 1) * BLOCK] = wolffs_volume(data_blocks)
    return bytes(disk)


def expected_reads() -> int:
    """find_layout (MBR, header, array) + both record copies, then both
    slots (header + image blocks), each done once by the proof and once
    by prepare_boot."""
    gpt = 1 + 1 + ARRAY_BLOCKS
    slots = sum(1 + -(-length // BLOCK) for length in (A_LEN, B_LEN))
    return 2 * (gpt + 2 + slots)


def one(regex: re.Pattern, output: str, name: str):
    found = list(regex.finditer(output))
    if len(found) != 1:
        return None, f"want exactly one {name} line, found {len(found)}"
    return found[0], None


def captured_parts(output: str, commands: tuple[str, ...]) -> list[str]:
    """Select actual response records from the named command(s), never another file."""
    result = []
    command = None
    for match in CONSOLE_LINE.finditer(output):
        kind, line = match.groups()
        if kind == "WOLFOS_RECOVERY_IN":
            command = line
        elif kind == "WOLFOS_RECOVERY_OUT_END" or kind == "WOLFOS_RECOVERY_ACT":
            command = None
        elif kind == "WOLFOS_RECOVERY_OUT" and command in commands and line.startswith("WOLF_PART_"):
            result.append(line + "\n")
    return result


def check_evidence(output: str) -> str | None:
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    begin, problem = one(BEGIN, output, "NVMe BEGIN (QEMU 1b36:0010)")
    if problem:
        return problem
    layout, problem = one(LAYOUT, output, "LAYOUT")
    if problem:
        return problem
    rec, problem = one(RECORD_LINE, output, "RECORD")
    if problem:
        return problem
    ok, problem = one(OK, output, "OK")
    if problem:
        return problem
    if len(SLOT_ANY.findall(output)) != 2:
        return "want exactly two SLOT lines, each with a measurement"
    slots = {m.group(1): m for m in SLOT.finditer(output)}
    if set(slots) != {"a", "b"}:
        return "a slot was not measured"

    got = tuple(int(layout.group(i)) for i in range(1, 11))
    want = (BLOCK, BLOCKS, *RECORD, *SLOT_A, *SLOT_B, *DATA)
    if got != want:
        return f"layout {got}, wrote {want}"
    got = (int(rec.group(1)), rec.group(2), int(rec.group(3)), int(rec.group(4)),
           rec.group(5), int(rec.group(6)), int(rec.group(7)),
           rec.group(8), int(rec.group(9)), int(rec.group(10)))
    want = (2, "b", A_VERSION, 1, "good", 0, A_VERSION, "pending", 3, B_VERSION)
    if got != want:
        return f"record {got}, wrote {want}"
    for name, version, length in (("a", A_VERSION, A_LEN), ("b", B_VERSION, B_LEN)):
        m = slots[name]
        digest = hashlib.sha256(image(version, length)).hexdigest()
        if int(m.group(2)) != length:
            return f"slot {name} measured {m.group(2)} bytes, wrote {length}"
        if m.group(3) != digest:
            return f"slot {name} SHA-256 {m.group(3)}, host computed {digest}"
        if (int(m.group(4)), int(m.group(5))) != (version, KEY_ID):
            return f"slot {name} manifest version/key {m.group(4)}/{m.group(5)}"
    if ok.group(1) != "recovery":
        return f"decision {ok.group(1)}: with no provisioned keys every image must be refused"
    tail = OK_RECOVERY.match(ok.group(2))
    if tail is None:
        return f"OK line {ok.group(2)!r} is not two image refusals with nothing written"
    if int(tail.group(1)) != expected_reads():
        return f"{tail.group(1)} blocks read, want {expected_reads()}"
    said = list(SAY.finditer(output))
    if [m.group(1) for m in said] != list(RECOVERY_WORDS):
        return f"Recovery said {[m.group(1) for m in said]!r}, want {list(RECOVERY_WORDS)!r}"
    end, problem = one(SAY_END, output, "RECOVERY_SAY_END")
    if problem:
        return problem
    if int(end.group(1)) != len(RECOVERY_WORDS):
        return f"Recovery counted {end.group(1)} lines, want {len(RECOVERY_WORDS)}"
    console = list(CONSOLE_LINE.finditer(output))
    got = [(m.group(1), m.group(2)) for m in console]
    want_transcript = expected_transcript()
    if got != want_transcript:
        # A multi-part export has thousands of lines; report the first
        # mismatch instead of copying the complete payload into a failure.
        for index, (actual, wanted) in enumerate(zip(got, want_transcript)):
            if actual != wanted:
                return f"console line {index}: {actual!r}, want {wanted!r}"
        return f"console transcript length {len(got)}, want {len(want_transcript)}"
    staged = io.BytesIO()
    try:
        part_records = captured_parts(output, (ARCHIVE_FIRST, ARCHIVE_SECOND))
        recovered = parts.receive_parts(part_records, staged)
        for command, view, generation, path, expected in (
                (EMPTY_CURRENT, "current", WOLFFS_GENERATION, "empty.txt", b""),
                (EMPTY_PREVIOUS, "previous", PREVIOUS_GENERATION, "empty.txt", b""),
                (EXACT_PIN, "current", WOLFFS_GENERATION, EXACT_PATH, EXACT_TEXT)):
            sink = io.BytesIO()
            identity = parts.receive_parts(captured_parts(output, (command,)), sink)
            if identity != parts.Identity(view, generation, len(expected), zlib.crc32(expected), path.encode("ascii")) or sink.getvalue() != expected:
                return "pinned receiver reconstructed the wrong file identity or contents"
    except (ValueError, OSError) as error:
        return f"part receiver refused serial evidence: {error}"
    if (staged.getvalue() != ARCHIVE or recovered.path != b"archive.bin" or
            recovered.view != "previous" or recovered.generation != PREVIOUS_GENERATION):
        return "part receiver reconstructed the wrong file identity or bytes"
    # Use the actual captured QEMU frames to simulate a host capture
    # interruption during part 1, followed by a new capture of that part.
    # This tests receiver resume, not a physical UART disconnect.
    boundary = next((i + 1 for i, line in enumerate(part_records)
                     if line.startswith("WOLF_PART_END part=0 ")), None)
    if boundary is None or len(part_records) < boundary + 5:
        return "missing two-part resume evidence"
    interrupted = "".join(part_records[:boundary + 3]) + part_records[boundary + 3][:45]
    retry = "".join(part_records[boundary:])
    resumed = io.BytesIO()
    assembler = parts.PartAssembler(resumed)
    try:
        assembler.consume(io.StringIO(interrupted), resume=True)
        progress = assembler.progress()
        if (progress.accepted != EXPORT_MAX or progress.discarded != 1 or progress.complete or
                progress.next_command() != ARCHIVE_SECOND):
            return "incorrect resume progress after simulated capture cut"
        assembler.consume(io.StringIO(retry), resume=True)
        if assembler.finish() != recovered or resumed.getvalue() != ARCHIVE:
            return "resume reconstructed the wrong file identity or bytes"
    except (ValueError, OSError) as error:
        return f"part receiver resume refused serial evidence: {error}"
    data, problem = one(DATA_LINE, output, "RECOVERY_DATA")
    if problem:
        return problem
    got = tuple(int(data.group(i)) for i in range(1, 4))
    if got != (expected_data_reads(), 0, 0):
        return f"data reads/writes refused {got}, want ({expected_data_reads()}, 0, 0)"
    order = [m.start() for m in (begin, layout, rec, slots["a"], slots["b"], ok, *said, end,
                                 *console, data)]
    boot = output.find("WOLFOS_BOOT_OK")
    if order != sorted(order) or boot < order[-1]:
        return "lines out of order or WOLFOS_BOOT_OK missing after the proof"
    return None


def pump(stream, into: bytearray) -> None:
    """Append everything `stream` yields to `into` until it closes."""
    for chunk in iter(lambda: stream.read(4096), b""):
        into.extend(chunk)


def run(iso: Path) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-boot-volume-") as tmp:
        disk = Path(tmp) / "boot.img"
        before = make_disk()
        disk.write_bytes(before)
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2",
            "-vga", "std", "-cdrom", str(iso.resolve()), "-boot", "d",
            "-serial", "stdio", "-monitor", "none", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "-drive", f"file={disk},if=none,id=nvm,format=raw",
            "-device", f"nvme,serial={SERIAL},drive=nvm",
        ]
        try:
            proc = subprocess.Popen(
                cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                stderr=subprocess.PIPE, bufsize=0,
            )
        except FileNotFoundError:
            print("FAIL: qemu-system-x86_64 missing")
            return False
        received = bytearray()
        reader = threading.Thread(target=pump, args=(proc.stdout, received), daemon=True)
        reader.start()
        deadline = time.monotonic() + 120
        typed = False
        try:
            while proc.poll() is None and time.monotonic() < deadline:
                if not typed and READY.encode() in received:
                    # Type only once the console polls COM1, so firmware and
                    # the bootloader never see these bytes.
                    proc.stdin.write(CONSOLE_INPUT)
                    proc.stdin.flush()
                    typed = True
                time.sleep(0.05)
        except BrokenPipeError:
            pass
        if proc.poll() is None:
            proc.kill()
            proc.wait()
            reader.join(5)
            print(received.decode(errors="replace"))
            print("FAIL: boot volume smoke timed out" + ("" if typed else " before the console was ready"))
            return False
        reader.join(5)
        stderr = proc.stderr.read().decode(errors="replace")
        output = received.decode(errors="replace")
        print(output)
        problem = check_evidence(output)
        if problem is None and proc.returncode != 33:
            problem = f"QEMU exit {proc.returncode}, expected 33"
        if problem is None and disk.read_bytes() != before:
            problem = "the disk image changed"
        if problem is not None:
            print(f"FAIL: {problem}")
            print(stderr)
            return False
        print(
            "PASS: the native NVMe driver read the GPT boot volume; the kernel found the "
            "WolfOS partitions, loaded the staged record, measured both images to the host's "
            "SHA-256 and length, refused both with no provisioned keys and chose Recovery, "
            "the disk is unchanged, Recovery explained it in the exact expected words, and "
            "its COM1 console answered the typed script exactly, listing and showing the "
            "WolfFS data partition read-only, reconstructed the complete 70003-byte archive, "
            "and acted only on a confirmed power off"
        )
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: qemu_nvme_boot_volume_smoke.py ISO")
        return 2
    return 0 if run(Path(sys.argv[1])) else 1


if __name__ == "__main__":
    sys.exit(main())
