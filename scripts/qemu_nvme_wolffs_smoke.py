#!/usr/bin/env python3
"""Require WolfFS to survive power cuts on a disk QEMU emulates.

The validator attaches a blank 1 MiB disk (2048 blocks of 512 bytes) as an
NVMe namespace and boots the nvme-wolffs-smoke kernel fourteen times, then
a blank 32-block disk four more times for the split session (ADR-0238). Before each
boot it writes a plan into the last block: the boot number, the change at
which the power goes, the write of that change it interrupts, and what that
write leaves on the disk (nothing, its first half, its second half,
garbage, or all of it). The WolfFS volume is every block before the plan.

The kernel formats the blank volume on the first boot, checks on every
boot that each file holds exactly what the fixed list of changes says for
the generation it mounted, carries out the remaining changes, and stops at
the planned write as a power cut would. After every boot this validator
reads the disk image itself, with its own reader, and requires the exact
state it predicts: the old state for every cut, except where the
interrupted write carried the whole superblock record (all of it, or its
first half), which commits the change. Where the cut falls in the first
change of a boot, it also requires that no block of the committed state
changed. The list ends with an update by rename (ADR-0206): a new copy
under a temporary name, then a rename over the old file; the sixth boot
cuts the rename's superblock, so the temporary file is still there, and the
seventh has no cut and must end in the final state.

An eighth boot asks for a /data/ session: with the list finished, kernel
processes use the volume through the VFS /data/ mount (vfs_data.rs). One
holds readme.txt open to read while another appends to it and syncs; a
third is refused a second writer; the reader still sees its snapshot; the
file cannot be removed while open; a process that exits without closing
leaves no journal behind; photo.raw is stamped and log removed. The
validator predicts every block read, written and flushed, and reads the
resulting files from the image itself.

Three more boots run a tree session on the volume the /data/ session left
(ADR-0209): make docs, write docs/plan, make docs/old, move the file into
it, then rename docs to archive. The ninth boot cuts the first directory's
commit after its seal landed, the tenth commits a move with a torn but
whole superblock, and the eleventh finishes. After each, the validator
reads the image with a reader that knows directories, and also as a kernel
from before directories would: such a kernel must find the newest state or
nothing, never an older one.

The last three boots run a wide session on the tree the eleventh left
(ADR-0222): make wide, then write 64 empty files into it, one change each,
so the directory grows past the 64 entries a kernel from ADR-0209 to
ADR-0219 reads. The change that first does so must seal the volume with
WIDE before it commits (ADR-0220): the twelfth boot cuts that commit after
the seal landed, the thirteenth makes the change again with no second seal
and loses a later superblock, and the fourteenth finishes. After each, a
reader that skips what such a kernel skips must find the newest state while
the directory fits and nothing after, and a kernel from before directories
nothing at all.

It checks every printed count against what it predicts: blocks read,
written and flushed, the writes made before each cut, and the change's
result (io before the superblock, remount at it). This is emulator evidence
only. QEMU's NVMe device keeps no volatile write cache, so writes lost from
a cache before a flush are covered by the host tests only.
"""
from __future__ import annotations

from pathlib import Path
import re
import struct
import subprocess
import sys
import tempfile
import zlib

BLOCK = 512
BLOCKS = 2048
VOLUME_BLOCKS = BLOCKS - 1
SERIAL = "wolfos-fs0"
MAGIC = b"WOLFFS01"
PLAN_MAGIC = b"WOLFCTL1"
ENTRY = 64
MAX_FILES = 128
MAX_DIRECTORY_BLOCKS = MAX_FILES * ENTRY // BLOCK
# What kernels from before ADR-0220 read.
NARROW_FILES = 64
NARROW_DIRECTORY_BLOCKS = NARROW_FILES * ENTRY // BLOCK
# Bit 31 of the directory-length word: the slot holds directories, or seals
# the volume against kernels from before them (ADR-0209).
TREE = 1 << 31
# Bit 30: the slot seals the volume against kernels that read at most
# NARROW_FILES entries (ADR-0220).
WIDE = 1 << 30
# A file in more than one run lists the runs after its first in extent
# records (ADR-0210): entries of kind 2, each naming its file by index and
# holding up to RUNS_PER_RECORD runs. Every record of a file but its last
# is full, and a file has at most MAX_RECORDS of them.
RUNS_PER_RECORD = 3
MAX_RECORDS = 5

TEARS = ["nothing", "first_half", "second_half", "garbage", "whole"]

# (name, length, seed) for a write, (name, None, None) for a remove and
# (name, None, new name) for a rename, replacing any file already so named.
CHANGES = [
    ("readme.txt", 700, 1),
    ("notes.txt", 1500, 2),
    ("readme.txt", 2100, 3),
    ("notes.txt", None, None),
    ("log", 0, 5),
    ("readme.txt", 300, 6),
    ("photo.raw", 2560, 7),
    # An update by rename: the new copy, then a rename over the old one.
    ("readme.new", 300, 6),
    ("readme.new", None, "readme.txt"),
]

# (cut change, cut write, tear). The cut write is 0-based within the change;
# a change of n data blocks writes them, then its directory (n), then its
# superblock (n + 1).
PLANS = [
    (3, 1, "garbage"),      # format, changes 1-2, a data block of change 3
    (3, 5, "first_half"),   # change 3's directory
    (3, 6, "second_half"),  # change 3's superblock: the record never lands
    (3, 6, "whole"),        # change 3's superblock lands whole: committed
    (5, 1, "first_half"),   # change 4 whole, change 5's superblock half: committed
    (9, 1, "second_half"),  # changes 6-8, the rename's superblock: never lands
    (0, 0, "nothing"),      # finish the list
    (0, 0, "nothing"),      # the /data/ session (DATA_BOOT)
    # Tree changes from here on (TREE_BOOTS); writes as in TREE_WRITES.
    (1, 2, "second_half"),  # the first directory: sealed, its commit lost
    (4, 1, "whole"),        # changes 1-3, then the move commits whole
    (0, 0, "nothing"),      # finish the tree
    # Wide changes from here on (WIDE_BOOTS, ADR-0222).
    (60, 1, "second_half"),  # changes 1-59, the 65th entry: sealed, commit lost
    (62, 9, "garbage"),      # 60 again, unsealed; 61; 62's superblock never lands
    (0, 0, "nothing"),       # finish: 64 files in wide
]

DATA_BOOT = 8
TREE_BOOTS = (9, 10, 11)
WIDE_BOOTS = (12, 13, 14)

# The tree session's changes and, after the first n of them, the
# directories and where its one file is.
PLAN_FILE = (900, 8)  # length, seed
TREE_CHANGES = [
    ("mkdir", "docs"),
    ("write", "docs/plan"),
    ("mkdir", "docs/old"),
    ("rename", "docs/plan", "docs/old/plan"),
    ("rename", "docs", "archive"),
]
# The wide session (ADR-0222): make wide, then write wide/f00 to wide/f63
# empty, one change each, on the volume the tree session left.
WIDE_FILES = 64
WIDE_CHANGES = 1 + WIDE_FILES
TREE_STATES = [
    (set(), None),
    ({"docs"}, None),
    ({"docs"}, "docs/plan"),
    ({"docs", "docs/old"}, "docs/plan"),
    ({"docs", "docs/old"}, "docs/old/plan"),
    ({"archive", "archive/old"}, "archive/old/plan"),
]


def blocks(length: int) -> int:
    return -(-length // BLOCK)


# What the /data/ session leaves, and the blocks it alone touches: mount
# (2 slots, the directory); readme.txt read by the reader and the writer;
# its sync (data, directory, superblock); photo.raw read and stored; log's
# removal (directory, superblock); readme.txt and photo.raw read back.
DATA_APPENDED = bytes(((i * 31) + 9) & 0xFF for i in range(200))
DATA_PHOTO = b"WOLF" + bytes(((i * 31) + 7) & 0xFF for i in range(2560))[4:]
DATA_README = bytes(((i * 31) + 6) & 0xFF for i in range(300)) + DATA_APPENDED
DATA_FINAL = {"readme.txt": DATA_README, "photo.raw": DATA_PHOTO}
DATA_GENERATION = len(CHANGES) + 1 + 3
DATA_READS = 3 + 2 * blocks(300) + blocks(2560) + blocks(len(DATA_README)) + blocks(2560)
DATA_WRITES = (blocks(len(DATA_README)) + 2) + (blocks(2560) + 2) + 2
DATA_FLUSHES = 3 * 2


def pattern(length: int, seed: int) -> bytes:
    return bytes(((i * 31) + seed) & 0xFF for i in range(length))


def state_after(done: int) -> dict[str, bytes]:
    files: dict[str, bytes] = {}
    for name, length, seed in CHANGES[:done]:
        if length is None and seed is None:
            del files[name]
        elif length is None:
            files[seed] = files.pop(name)
        else:
            files[name] = pattern(length, seed)
    return files


def data_blocks(change: int) -> int:
    _, length, _ = CHANGES[change - 1]
    return 0 if length is None else -(-length // BLOCK)


def change_writes(change: int) -> int:
    return data_blocks(change) + 2


def superblock_write(change: int) -> int:
    return data_blocks(change) + 1


def plan_block(boot: int, cut_change: int, cut_write: int, tear: str) -> bytes:
    data = (1 if boot == DATA_BOOT else 2 if boot in TREE_BOOTS else 3 if boot in WIDE_BOOTS
            else 4 if boot in SPLIT_BOOTS else 0)
    head = PLAN_MAGIC + struct.pack("<5I", boot, cut_change, cut_write, TEARS.index(tear), data)
    head += struct.pack("<I", zlib.crc32(head))
    return head + bytes(BLOCK - len(head))


class Corrupt(Exception):
    pass


def read_volume(disk: bytes) -> tuple[int, int, dict[str, bytes], set[int]]:
    """(generation, slot, files, blocks in use) of the committed state."""
    generation, slot, files, used, _, _ = read_tree(disk)
    return generation, slot, files, used


def read_tree(disk: bytes, older: bool = False, narrow: bool = False):
    """(generation, slot, files by path, blocks in use, directories, TREE)
    of the committed state. With `older`, as a kernel from before
    directories reads it: slots with TREE or WIDE, or past 64 entries
    (ADR-0220), are skipped and entries must be plain root files. With
    `narrow`, as a kernel from ADR-0209 to ADR-0219 reads it: the length
    word without its TREE bit, so a slot with WIDE or past 64 entries is
    skipped. Raises Corrupt if nothing can be mounted."""
    best = None
    for slot in (0, 1):
        raw = disk[slot * BLOCK:(slot + 1) * BLOCK]
        if raw[:8] != MAGIC or struct.unpack_from("<I", raw, 48)[0] != zlib.crc32(raw[:48]):
            continue
        if any(raw[52:]):
            continue
        # Bytes 20..24: directory blocks beyond the first (ADR-0205), and
        # the TREE bit (ADR-0209).
        generation, size, word, blocks, directory, dir_crc, files = struct.unpack_from(
            "<QIIQQII", raw, 8)
        tree = bool(word & TREE)
        if older and (word & (TREE | WIDE) or word + 1 > NARROW_DIRECTORY_BLOCKS
                      or files > NARROW_FILES):
            continue
        if narrow and ((word & ~TREE) + 1 > NARROW_DIRECTORY_BLOCKS or files > NARROW_FILES):
            continue
        span = (word & ~(TREE | WIDE)) + 1
        if size != BLOCK or not 3 <= blocks <= VOLUME_BLOCKS or span > MAX_DIRECTORY_BLOCKS:
            continue
        if not 2 <= directory or directory + span > blocks or files > MAX_FILES:
            continue
        if generation == 0:
            continue
        if best is None or generation > best[0]:
            best = (generation, slot, blocks, directory, span, dir_crc, files, tree)
    if best is None:
        raise Corrupt("no valid superblock")
    generation, slot, blocks, directory, span, dir_crc, count, tree = best
    raw = disk[directory * BLOCK:(directory + span) * BLOCK]
    if zlib.crc32(raw) != dir_crc:
        raise Corrupt("directory checksum")
    last = max((at for at in range(0, len(raw), ENTRY) if any(raw[at:at + ENTRY])), default=0)
    if max(1, -(-(last + ENTRY) // BLOCK)) != span:
        raise Corrupt("directory length")
    used = {slot, *range(directory, directory + span)}
    # (name, parent, data) for a file, (name, parent, id) for a directory.
    found_files, found_dirs = [], []
    # Files as (index, name, parent, size, first, n, crc) and extent records
    # as (owner index, runs), in directory order (ADR-0210).
    plain, records = [], []
    for at in range(0, len(raw), ENTRY):
        entry = raw[at:at + ENTRY]
        if not any(entry):
            continue
        kind, reserved = entry[62], entry[63]
        if kind == 2 and not reserved:
            # Owner index, then three (first, count) runs; a zero run is
            # all zero, only zero runs follow it, and the first is not zero.
            if any(entry[2:8]) or any(entry[56:62]):
                raise Corrupt("extent record padding")
            runs = [struct.unpack_from("<QQ", entry, 8 + 16 * k) for k in range(RUNS_PER_RECORD)]
            ends = next((k for k, run in enumerate(runs) if run[1] == 0), RUNS_PER_RECORD)
            if ends == 0 or any(run != (0, 0) for run in runs[ends:]):
                raise Corrupt("extent record")
            records.append((struct.unpack_from("<H", entry, 0)[0], runs[:ends]))
            continue
        name = entry[:32].rstrip(b"\0")
        if not name or b"\0" in name or b"/" in name or any(b < 0x20 or b > 0x7E for b in name):
            raise Corrupt("entry name")
        size, first, n, crc = struct.unpack_from("<QQQI", entry, 32)
        parent, kind, reserved = struct.unpack_from("<HBB", entry, 60)
        if reserved or kind > 1 or (older and (parent or kind)):
            raise Corrupt("entry padding")
        if kind == 1:
            if size or n or crc or not 1 <= first <= 0xFFFF:
                raise Corrupt("directory entry")
            found_dirs.append((name.decode(), parent, first))
            continue
        plain.append((at // ENTRY, name.decode(), parent, size, first, n, crc))
    # A record continues a file that has a run of its own (ADR-0210).
    owners = {index for index, _, _, _, _, n, _ in plain if n}
    if any(owner not in owners for owner, _ in records):
        raise Corrupt("extent record owner")
    for index, name, parent, size, first, n, crc in plain:
        # No run means block 0 (the kernel's rule); its size the sum checks.
        if not n and first:
            raise Corrupt("extent")
        mine = [runs for owner, runs in records if owner == index]
        if len(mine) > MAX_RECORDS or any(len(runs) < RUNS_PER_RECORD for runs in mine[:-1]):
            raise Corrupt("extent records")
        runs = ([(first, n)] if n else []) + [run for runs in mine for run in runs]
        if sum(length for _, length in runs) != -(-size // BLOCK):
            raise Corrupt("extent")
        for start, length in runs:
            if not (2 <= start and start + length <= blocks):
                raise Corrupt("extent")
            extent = set(range(start, start + length))
            if extent & used:
                raise Corrupt("overlap")
            used |= extent
        data = b"".join(disk[b * BLOCK:(b + 1) * BLOCK]
                        for start, length in runs for b in range(start, start + length))[:size]
        if zlib.crc32(data) != crc:
            raise Corrupt("contents checksum")
        found_files.append((name, parent, data))
    if len(found_files) + len(found_dirs) + len(records) != count:
        raise Corrupt("file count")
    if (found_dirs or records) and not tree:
        raise Corrupt("directories or extent records without the TREE bit")
    ids = {}
    for name, parent, ident in found_dirs:
        if ident in ids:
            raise Corrupt("directory id used twice")
        ids[ident] = (name, parent)

    def path(name: str, parent: int) -> str:
        names = [name]
        while parent:
            if parent not in ids or len(names) == 8:
                raise Corrupt("parent")
            name, parent = ids[parent]
            names.append(name)
        return "/".join(reversed(names))

    files: dict[str, bytes] = {}
    dirs: set[str] = set()
    for name, parent, data in found_files:
        key = path(name, parent)
        if key in files:
            raise Corrupt("duplicate name")
        files[key] = data
    for name, parent, _ in found_dirs:
        key = path(name, parent)
        if key in files or key in dirs:
            raise Corrupt("duplicate name")
        dirs.add(key)
    return generation, slot, files, used, dirs, tree


def tree_state(files: dict[str, bytes], dirs: set[str]) -> int:
    """How many tree changes the state holds, or raise."""
    plan = pattern(*PLAN_FILE)
    for done, (want_dirs, where) in enumerate(TREE_STATES):
        want = dict(DATA_FINAL)
        if where:
            want[where] = plan
        if dirs == want_dirs and files == want:
            return done
    raise Corrupt(f"tree state {sorted(dirs)} {sorted(files)} is none the session makes")


def tree_writes(change: int, sealed: bool) -> list[str]:
    """What each write of a tree change is, in order. Flushes follow the
    seal, the last directory block and the superblock."""
    kind = TREE_CHANGES[change - 1][0]
    seal = ["seal"] if kind == "mkdir" and not sealed else []
    data = ["data"] * blocks(PLAN_FILE[0]) if kind == "write" else []
    return seal + data + ["directory", "super"]


def flushes_before(kinds: list[str], at: int) -> int:
    return sum(k in ("seal", "super") or (k == "directory" and (i + 1 == len(kinds) or kinds[i + 1] != "directory"))
               for i, k in enumerate(kinds[:at]))


def check_tree_boot(boot: int, plan, output: str, generation_before: int,
                    before: bytes, after: bytes) -> tuple[int, str]:
    """A tree boot: the generation the disk must hold after it, or raise."""
    cut_change, cut_write, tear = plan
    got = one(r"^WOLFOS_WOLFFS_PLAN (.*)$", output, "PLAN")
    want = {"boot": str(boot), "cut_change": str(cut_change),
            "cut_write": str(cut_write), "tear": tear}
    if got != want:
        raise Corrupt(f"plan echoed {got}, wrote {want}")
    mounted, mounted_slot, files, committed_blocks, dirs, sealed = read_tree(before)
    if mounted != generation_before:
        raise Corrupt(f"the disk held generation {mounted}, the last boot left {generation_before}")
    done = tree_state(files, dirs)
    got = one(r"^WOLFOS_WOLFFS_TREE_MOUNT (.*)$", output, "TREE_MOUNT")
    want = {"boot": str(boot), "generation": str(mounted), "done": str(done),
            "files": str(len(files)), "dirs": str(len(dirs)), "verified": str(len(files)),
            "verify_bad": "0"}
    if got != want:
        raise Corrupt(f"tree mount {got}, expected {want}")
    # The plan, both slots and the one directory block, the session's file
    # if it is there yet, then every file again by verify.
    reads = 1 + 3 + (blocks(PLAN_FILE[0]) if TREE_STATES[done][1] else 0)
    reads += sum(blocks(len(d)) for d in files.values())
    writes = flushes = 0
    generation = mounted
    last = cut_change if cut_change else len(TREE_CHANGES) + 1
    for change in range(done + 1, last):
        kinds = tree_writes(change, sealed)
        writes += len(kinds)
        flushes += flushes_before(kinds, len(kinds))
        generation += 1 + ("seal" in kinds)
        sealed = True
    if cut_change:
        if not done < cut_change <= len(TREE_CHANGES):
            raise Corrupt("the plan cuts outside the changes this boot makes")
        kinds = tree_writes(cut_change, sealed)
        if cut_write >= len(kinds):
            raise Corrupt("the plan cuts after the change's last write")
        kind = kinds[cut_write]
        writes += cut_write + (tear != "nothing")
        flushes += flushes_before(kinds, cut_write) + (tear != "nothing")
        reads += tear != "nothing"
        held = generation + ("seal" in kinds and cut_write > 0)
        got = one(r"^WOLFOS_WOLFFS_TREE_CUT (.*)$", output, "TREE_CUT")
        lba = int(got.pop("lba"))
        want = {"boot": str(boot), "change": str(cut_change), "write": str(cut_write),
                "tear": tear, "result": "remount" if kind in ("seal", "super") else "io",
                "held_generation": str(held), "mounted_generation": str(mounted)}
        if got != want:
            raise Corrupt(f"tree cut {got}, expected {want}")
        if kind in ("seal", "super"):
            if lba not in (0, 1):
                raise Corrupt(f"superblock cut at lba {lba}")
        elif not 2 <= lba < VOLUME_BLOCKS:
            raise Corrupt(f"cut at lba {lba}")
        lands = tear in ("first_half", "whole")
        if kind == "super" and lands:
            expected_generation, expected_done = held + 1, cut_change
        elif kind == "seal" and lands:
            expected_generation, expected_done = held + 1, cut_change - 1
        else:
            expected_generation, expected_done = held, cut_change - 1
        if cut_change == done + 1:
            # Once the seal is down, the committed state lives in the other
            # slot, and the commit may write over the slot it came from.
            held_blocks = set(committed_blocks)
            if "seal" in kinds and cut_write > 0:
                held_blocks = (held_blocks - {mounted_slot}) | {1 - mounted_slot}
            if lba in held_blocks:
                raise Corrupt(f"the cut write hit committed block {lba}")
            changed = [b for b in sorted(committed_blocks - {0, 1})
                       if before[b * BLOCK:(b + 1) * BLOCK] != after[b * BLOCK:(b + 1) * BLOCK]]
            if changed:
                raise Corrupt(f"committed blocks changed: {changed}")
    else:
        if re.search(r"^WOLFOS_WOLFFS_TREE_CUT ", output, re.M):
            raise Corrupt("a cut without a plan")
        expected_generation, expected_done = generation, len(TREE_CHANGES)
        reads += blocks(PLAN_FILE[0])
        final_dirs, where = TREE_STATES[-1]
        got = one(r"^WOLFOS_WOLFFS_TREE_OK (.*)$", output, "TREE_OK")
        want = {"boot": str(boot), "mounted_generation": str(mounted),
                "generation": str(expected_generation), "done": str(expected_done),
                "files": str(len(DATA_FINAL) + 1), "dirs": str(len(final_dirs))}
        if got != want:
            raise Corrupt(f"tree ok {got}, expected {want}")
    got = one(r"^WOLFOS_WOLFFS_DISK (.*)$", output, "DISK")
    want = {"block_bytes": str(BLOCK), "volume_blocks": str(VOLUME_BLOCKS),
            "reads": str(reads), "writes": str(writes), "flushes": str(flushes)}
    if got != want:
        raise Corrupt(f"disk {got}, expected {want}")
    for bad in ("WOLFOS_WOLFFS_TEST_FAILED", "WOLFOS_NVME_FAIL", "panicked",
                "WOLFOS_WOLFFS_OK ", "WOLFOS_WOLFFS_CUT ", "WOLFOS_VFS_DATA", "WOLFOS_WOLFFS_WIDE_"):
        if bad in output:
            raise Corrupt(f"{bad.strip()} in the output of a tree boot")
    generation, _, files_now, _, dirs_now, _ = read_tree(after)
    if generation != expected_generation:
        raise Corrupt(f"the disk holds generation {generation}, expected {expected_generation}")
    if tree_state(files_now, dirs_now) != expected_done:
        raise Corrupt("the disk's tree is not the predicted state")
    # A kernel from before directories finds the newest state or nothing.
    try:
        _, _, old_files, _, old_dirs, _ = read_tree(after, older=True)
    except Corrupt:
        old_files = None
    if old_files is not None and (old_files, old_dirs) != (files_now, dirs_now):
        raise Corrupt("a kernel from before directories would mount an older state")
    if after[VOLUME_BLOCKS * BLOCK:] != before[VOLUME_BLOCKS * BLOCK:]:
        raise Corrupt("the plan block changed")
    older = "the newest state" if old_files is not None else "nothing"
    return expected_generation, (
        f"boot {boot}: tree, generation {mounted} -> {expected_generation}, "
        f"{expected_done} of {len(TREE_CHANGES)} tree changes, {len(dirs_now)} directories; "
        f"an older kernel mounts {older}")


def directory_slots(disk: bytes, slot: int) -> tuple[set[int], int, bool]:
    """(occupied entry indices, directory blocks, WIDE) of the superblock
    in `slot`, which read_tree has accepted."""
    raw = disk[slot * BLOCK:(slot + 1) * BLOCK]
    _, _, word, _, directory, _, _ = struct.unpack_from("<QIIQQII", raw, 8)
    span = (word & ~(TREE | WIDE)) + 1
    table = disk[directory * BLOCK:(directory + span) * BLOCK]
    occupied = {at // ENTRY for at in range(0, len(table), ENTRY) if any(table[at:at + ENTRY])}
    return occupied, span, bool(word & WIDE)


def wide_base() -> dict[str, bytes]:
    """The files the tree session leaves."""
    files = dict(DATA_FINAL)
    files[TREE_STATES[-1][1]] = pattern(*PLAN_FILE)
    return files


def wide_state(files: dict[str, bytes], dirs: set[str]) -> int:
    """How many wide changes the state holds, or raise."""
    base_dirs = TREE_STATES[-1][0]
    if dirs == base_dirs and files == wide_base():
        return 0
    made = {k: v for k, v in files.items() if k.startswith("wide/")}
    want = {f"wide/f{i:02d}": b"" for i in range(len(made))}
    if (dirs == base_dirs | {"wide"} and len(made) <= WIDE_FILES and made == want
            and files == {**wide_base(), **want}):
        return 1 + len(made)
    raise Corrupt(f"wide state {sorted(dirs)} with {len(files)} files is none the session makes")


def check_wide_boot(boot: int, plan, output: str, generation_before: int,
                    before: bytes, after: bytes) -> tuple[int, str]:
    """A wide boot (ADR-0222): the generation the disk must hold after it,
    or raise. Each change takes the lowest free entry; the first whose
    directory is longer than NARROW_DIRECTORY_BLOCKS seals the volume with
    WIDE first, unless the committed state already carries WIDE or is
    longer itself."""
    cut_change, cut_write, tear = plan
    got = one(r"^WOLFOS_WOLFFS_PLAN (.*)$", output, "PLAN")
    want = {"boot": str(boot), "cut_change": str(cut_change),
            "cut_write": str(cut_write), "tear": tear}
    if got != want:
        raise Corrupt(f"plan echoed {got}, wrote {want}")
    mounted, mounted_slot, files, committed_blocks, dirs, _ = read_tree(before)
    if mounted != generation_before:
        raise Corrupt(f"the disk held generation {mounted}, the last boot left {generation_before}")
    done = wide_state(files, dirs)
    occupied, span, wide = directory_slots(before, mounted_slot)
    got = one(r"^WOLFOS_WOLFFS_WIDE_MOUNT (.*)$", output, "WIDE_MOUNT")
    want = {"boot": str(boot), "generation": str(mounted), "done": str(done),
            "files": str(len(files)), "dirs": str(len(dirs)), "verified": str(len(files)),
            "verify_bad": "0"}
    if got != want:
        raise Corrupt(f"wide mount {got}, expected {want}")
    # The plan, both slots and the directory, then every file by verify.
    reads = 1 + 2 + span + sum(blocks(len(d)) for d in files.values())
    narrow_reads = not wide and span <= NARROW_DIRECTORY_BLOCKS
    per_block = BLOCK // ENTRY

    def next_change() -> list[str]:
        nonlocal narrow_reads
        occupied.add(min(set(range(MAX_FILES)) - occupied))
        grown = max(occupied) // per_block + 1
        seal = narrow_reads and grown > NARROW_DIRECTORY_BLOCKS
        narrow_reads = grown <= NARROW_DIRECTORY_BLOCKS
        return ["seal"] * seal + ["directory"] * grown + ["super"]

    writes = flushes = seals = 0
    generation = mounted
    last = cut_change if cut_change else WIDE_CHANGES + 1
    for _ in range(done + 1, last):
        kinds = next_change()
        writes += len(kinds)
        flushes += flushes_before(kinds, len(kinds))
        generation += 1 + ("seal" in kinds)
        seals += "seal" in kinds
    if cut_change:
        if not done < cut_change <= WIDE_CHANGES:
            raise Corrupt("the plan cuts outside the changes this boot makes")
        kinds = next_change()
        if cut_write >= len(kinds):
            raise Corrupt("the plan cuts after the change's last write")
        kind = kinds[cut_write]
        seals += "seal" in kinds[:cut_write + (tear != "nothing")]
        writes += cut_write + (tear != "nothing")
        flushes += flushes_before(kinds, cut_write) + (tear != "nothing")
        reads += tear != "nothing"
        held = generation + ("seal" in kinds and cut_write > 0)
        got = one(r"^WOLFOS_WOLFFS_WIDE_CUT (.*)$", output, "WIDE_CUT")
        lba = int(got.pop("lba"))
        want = {"boot": str(boot), "change": str(cut_change), "write": str(cut_write),
                "tear": tear, "result": "remount" if kind in ("seal", "super") else "io",
                "held_generation": str(held), "mounted_generation": str(mounted)}
        if got != want:
            raise Corrupt(f"wide cut {got}, expected {want}")
        if kind in ("seal", "super"):
            if lba not in (0, 1):
                raise Corrupt(f"superblock cut at lba {lba}")
        elif not 2 <= lba < VOLUME_BLOCKS:
            raise Corrupt(f"cut at lba {lba}")
        lands = tear in ("first_half", "whole")
        if kind == "super" and lands:
            expected_generation, expected_done = held + 1, cut_change
        elif kind == "seal" and lands:
            expected_generation, expected_done = held + 1, cut_change - 1
        else:
            expected_generation, expected_done = held, cut_change - 1
        if cut_change == done + 1:
            held_blocks = set(committed_blocks)
            if "seal" in kinds and cut_write > 0:
                held_blocks = (held_blocks - {mounted_slot}) | {1 - mounted_slot}
            if lba in held_blocks:
                raise Corrupt(f"the cut write hit committed block {lba}")
            changed = [b for b in sorted(committed_blocks - {0, 1})
                       if before[b * BLOCK:(b + 1) * BLOCK] != after[b * BLOCK:(b + 1) * BLOCK]]
            if changed:
                raise Corrupt(f"committed blocks changed: {changed}")
    else:
        if re.search(r"^WOLFOS_WOLFFS_WIDE_CUT ", output, re.M):
            raise Corrupt("a cut without a plan")
        expected_generation, expected_done = generation, WIDE_CHANGES
        got = one(r"^WOLFOS_WOLFFS_WIDE_OK (.*)$", output, "WIDE_OK")
        want = {"boot": str(boot), "mounted_generation": str(mounted),
                "generation": str(expected_generation), "done": str(expected_done),
                "files": str(len(wide_base()) + WIDE_FILES),
                "dirs": str(len(TREE_STATES[-1][0]) + 1)}
        if got != want:
            raise Corrupt(f"wide ok {got}, expected {want}")
    got = one(r"^WOLFOS_WOLFFS_DISK (.*)$", output, "DISK")
    want = {"block_bytes": str(BLOCK), "volume_blocks": str(VOLUME_BLOCKS),
            "reads": str(reads), "writes": str(writes), "flushes": str(flushes)}
    if got != want:
        raise Corrupt(f"disk {got}, expected {want}")
    for bad in ("WOLFOS_WOLFFS_TEST_FAILED", "WOLFOS_NVME_FAIL", "panicked",
                "WOLFOS_WOLFFS_OK ", "WOLFOS_WOLFFS_CUT ", "WOLFOS_VFS_DATA", "WOLFOS_WOLFFS_TREE_"):
        if bad in output:
            raise Corrupt(f"{bad.strip()} in the output of a wide boot")
    generation, _, files_now, _, dirs_now, _ = read_tree(after)
    if generation != expected_generation:
        raise Corrupt(f"the disk holds generation {generation}, expected {expected_generation}")
    if wide_state(files_now, dirs_now) != expected_done:
        raise Corrupt("the disk's wide state is not the predicted one")
    # A kernel from ADR-0209 to ADR-0219 mounts the newest state or
    # nothing, never an older one. One from before directories mounts
    # nothing.
    try:
        _, _, narrow_files, _, narrow_dirs, _ = read_tree(after, narrow=True)
    except Corrupt:
        narrow_files = narrow_dirs = None
    if narrow_files is not None and (narrow_files, narrow_dirs) != (files_now, dirs_now):
        raise Corrupt("a narrow kernel would mount an older state")
    try:
        read_tree(after, older=True)
    except Corrupt:
        pass
    else:
        raise Corrupt("a kernel from before directories would mount a tree volume")
    if after[VOLUME_BLOCKS * BLOCK:] != before[VOLUME_BLOCKS * BLOCK:]:
        raise Corrupt("the plan block changed")
    narrow_mounts = "the newest state" if narrow_files is not None else "nothing"
    return expected_generation, (
        f"boot {boot}: wide, generation {mounted} -> {expected_generation}, "
        f"{expected_done} of {WIDE_CHANGES} wide changes, {len(files_now)} files, "
        f"{seals} seal(s) written; a narrow kernel mounts {narrow_mounts}")


# The split session (ADR-0238) runs on its own blank disk of
# SPLIT_DISK_BLOCKS blocks, small enough that the kernel itself leaves the
# free space in holes: it writes f00 to f22, one block each, removes f01,
# f03, ... f21, and then writes `split`, five blocks, which no free run
# holds, so WolfFS places it in several runs with an extent record
# (ADR-0210). Boot numbers go on from the last list boot.
SPLIT_DISK_BLOCKS = 32
SPLIT_VOLUME_BLOCKS = SPLIT_DISK_BLOCKS - 1
SPLIT_FILES = 23
SPLIT_REMOVES = SPLIT_FILES // 2
SPLIT_CHANGES = SPLIT_FILES + SPLIT_REMOVES + 1
SPLIT_SMALL = 500
SPLIT_LEN = 5 * BLOCK - 3
SPLIT_SEED = 9
SPLIT_FIRST_BOOT = len(PLANS) + 1
SPLIT_PLANS = [
    (9, 1, "whole"),         # format, changes 1-8; change 9 grows the directory: its seal lands
    (35, 5, "first_half"),   # changes 9-34; the split file's seal lands, its commit is lost
    (35, 8, "second_half"),  # sealed already: data, directory, a superblock that never lands
    (0, 0, "nothing"),       # finish: `split` in runs, with an extent record
]
SPLIT_BOOTS = tuple(range(SPLIT_FIRST_BOOT, SPLIT_FIRST_BOOT + len(SPLIT_PLANS)))


def split_state(done: int) -> dict[str, bytes]:
    """The files after the first `done` split changes."""
    files = {f"f{i:02d}": pattern(SPLIT_SMALL, i) for i in range(min(done, SPLIT_FILES))}
    for k in range(min(max(0, done - SPLIT_FILES), SPLIT_REMOVES)):
        del files[f"f{2 * k + 1:02d}"]
    if done == SPLIT_CHANGES:
        files["split"] = pattern(SPLIT_LEN, SPLIT_SEED)
    return files


def split_done(files: dict[str, bytes], dirs: set[str]) -> int:
    """How many split changes the state holds, or raise."""
    for done in range(SPLIT_CHANGES + 1):
        if not dirs and files == split_state(done):
            return done
    raise Corrupt(f"split state {sorted(dirs)} {sorted(files)} is none the session makes")


def split_slots(done: int) -> tuple[dict[str, int], set[int]]:
    """Each file's directory entry after the first `done` split changes,
    and every occupied entry, records included. A file takes the lowest
    free entry, and its extent records the lowest free after it."""
    slots: dict[str, int] = {}
    records: set[int] = set()

    def lowest() -> int:
        return min(set(range(MAX_FILES)) - set(slots.values()) - records)

    for number in range(1, done + 1):
        if number <= SPLIT_FILES:
            slots[f"f{number - 1:02d}"] = lowest()
        elif number <= SPLIT_FILES + SPLIT_REMOVES:
            del slots[f"f{2 * (number - SPLIT_FILES) - 1:02d}"]
        else:
            slots["split"] = lowest()
            records.add(lowest())
    return slots, set(slots.values()) | records


def split_records(disk: bytes, slot: int) -> int:
    """Extent records in the directory the superblock in `slot` names."""
    raw = disk[slot * BLOCK:(slot + 1) * BLOCK]
    _, _, word, _, directory, _, _ = struct.unpack_from("<QIIQQII", raw, 8)
    span = (word & ~(TREE | WIDE)) + 1
    table = disk[directory * BLOCK:(directory + span) * BLOCK]
    return sum(1 for at in range(0, len(table), ENTRY)
               if table[at + 62] == 2 and any(table[at:at + ENTRY]))


def check_split_boot(boot: int, plan, output: str, generation_before: int,
                     before: bytes, after: bytes) -> tuple[int, str]:
    """A split boot (ADR-0238): the generation the disk must hold after it,
    or raise. A change writes its data, then, where an older kernel reads
    the committed state but would not read the new one, a seal into the
    other slot, then the whole directory and the superblock. The split
    file's single extent record goes in the lowest free entry, which the
    removals left below the last file, so the directory keeps its length;
    the record is what makes the seal, and the image must hold it."""
    cut_change, cut_write, tear = plan
    got = one(r"^WOLFOS_WOLFFS_PLAN (.*)$", output, "PLAN")
    want = {"boot": str(boot), "cut_change": str(cut_change),
            "cut_write": str(cut_write), "tear": tear}
    if got != want:
        raise Corrupt(f"plan echoed {got}, wrote {want}")
    first = boot == SPLIT_FIRST_BOOT
    if first:
        if any(before[:SPLIT_VOLUME_BLOCKS * BLOCK]):
            raise Corrupt("the split disk was not blank before its first boot")
        mounted, mounted_slot, files, committed_blocks, dirs = 1, 0, {}, set(), set()
        span, tree = 1, False
    else:
        mounted, mounted_slot, files, committed_blocks, dirs, tree = read_tree(before)
        if mounted != generation_before:
            raise Corrupt(f"the disk held generation {mounted}, the last boot left {generation_before}")
        _, span, _ = directory_slots(before, mounted_slot)
    done = split_done(files, dirs)
    got = one(r"^WOLFOS_WOLFFS_SPLIT_MOUNT (.*)$", output, "SPLIT_MOUNT")
    want = {"boot": str(boot), "generation": str(mounted), "done": str(done),
            "files": str(len(files)), "dirs": "0", "verified": str(len(files)),
            "verify_bad": "0"}
    if got != want:
        raise Corrupt(f"split mount {got}, expected {want}")
    # The plan, both slots (twice on a blank disk, before and after the
    # format) and the directory, then every file twice: by the session's
    # own check and by verify.
    file_blocks = sum(blocks(len(d)) for d in files.values())
    reads = 1 + 2 + (3 if first else span) + 2 * file_blocks
    writes = 3 if first else 0
    flushes = 2 if first else 0
    narrow = NARROW_DIRECTORY_BLOCKS
    per_block = BLOCK // ENTRY

    def kinds_of(number: int) -> list[str]:
        """What each write of change `number` is, and the state after it."""
        nonlocal span, tree
        data = 1 if number <= SPLIT_FILES else 0 if number < SPLIT_CHANGES else blocks(SPLIT_LEN)
        _, occupied = split_slots(number)
        grown = max(occupied, default=0) // per_block + 1
        needs_tree = number == SPLIT_CHANGES
        # The directory stays within the narrow length, so this session never
        # needs WIDE (ADR-0220) and the seal is only the older kernels' one.
        assert grown <= narrow, "split session outgrew the narrow directory"
        older_reads_committed = not tree and span <= narrow
        older_reads_new = not needs_tree and grown <= narrow and (grown == 1 or span > 1)
        seal = older_reads_committed and not older_reads_new
        span, tree = grown, needs_tree
        return ["data"] * data + ["seal"] * seal + ["directory"] * grown + ["super"]

    generation = mounted
    seals = 0
    last = cut_change if cut_change else SPLIT_CHANGES + 1
    for number in range(done + 1, last):
        kinds = kinds_of(number)
        writes += len(kinds)
        flushes += flushes_before(kinds, len(kinds))
        generation += 1 + ("seal" in kinds)
        seals += "seal" in kinds
    if cut_change:
        if not done < cut_change <= SPLIT_CHANGES:
            raise Corrupt("the plan cuts outside the changes this boot makes")
        kinds = kinds_of(cut_change)
        if cut_write >= len(kinds):
            raise Corrupt("the plan cuts after the change's last write")
        kind = kinds[cut_write]
        sealed_before = "seal" in kinds[:cut_write]
        seals += "seal" in kinds[:cut_write + (tear != "nothing")]
        writes += cut_write + (tear != "nothing")
        flushes += flushes_before(kinds, cut_write) + (tear != "nothing")
        reads += tear != "nothing"
        held = generation + sealed_before
        got = one(r"^WOLFOS_WOLFFS_SPLIT_CUT (.*)$", output, "SPLIT_CUT")
        lba = int(got.pop("lba"))
        want = {"boot": str(boot), "change": str(cut_change), "write": str(cut_write),
                "tear": tear, "result": "remount" if kind in ("seal", "super") else "io",
                "held_generation": str(held), "mounted_generation": str(mounted)}
        if got != want:
            raise Corrupt(f"split cut {got}, expected {want}")
        if kind in ("seal", "super"):
            if lba not in (0, 1):
                raise Corrupt(f"superblock cut at lba {lba}")
        elif not 2 <= lba < SPLIT_VOLUME_BLOCKS:
            raise Corrupt(f"cut at lba {lba}")
        lands = tear in ("first_half", "whole")
        if kind == "super" and lands:
            expected_generation, expected_done = held + 1, cut_change
        elif kind == "seal" and lands:
            expected_generation, expected_done = held + 1, cut_change - 1
        else:
            expected_generation, expected_done = held, cut_change - 1
        if cut_change == done + 1 and not first:
            held_blocks = set(committed_blocks)
            if sealed_before:
                held_blocks = (held_blocks - {mounted_slot}) | {1 - mounted_slot}
            if lba in held_blocks:
                raise Corrupt(f"the cut write hit committed block {lba}")
            changed = [b for b in sorted(committed_blocks - {0, 1})
                       if before[b * BLOCK:(b + 1) * BLOCK] != after[b * BLOCK:(b + 1) * BLOCK]]
            if changed:
                raise Corrupt(f"committed blocks changed: {changed}")
    else:
        if re.search(r"^WOLFOS_WOLFFS_SPLIT_CUT ", output, re.M):
            raise Corrupt("a cut without a plan")
        expected_generation, expected_done = generation, SPLIT_CHANGES
        reads += sum(blocks(len(d)) for d in split_state(SPLIT_CHANGES).values())
    got = one(r"^WOLFOS_WOLFFS_DISK (.*)$", output, "DISK")
    want = {"block_bytes": str(BLOCK), "volume_blocks": str(SPLIT_VOLUME_BLOCKS),
            "reads": str(reads), "writes": str(writes), "flushes": str(flushes)}
    if got != want:
        raise Corrupt(f"disk {got}, expected {want}")
    for bad in ("WOLFOS_WOLFFS_TEST_FAILED", "WOLFOS_NVME_FAIL", "panicked",
                "WOLFOS_WOLFFS_OK ", "WOLFOS_WOLFFS_CUT ", "WOLFOS_VFS_DATA",
                "WOLFOS_WOLFFS_TREE_", "WOLFOS_WOLFFS_WIDE_"):
        if bad in output:
            raise Corrupt(f"{bad.strip()} in the output of a split boot")
    generation_now, slot_now, files_now, _, dirs_now, _ = read_tree(after)
    if generation_now != expected_generation:
        raise Corrupt(f"the disk holds generation {generation_now}, expected {expected_generation}")
    if split_done(files_now, dirs_now) != expected_done:
        raise Corrupt("the disk's split state is not the predicted one")
    records = split_records(after, slot_now)
    if expected_done < SPLIT_CHANGES and records:
        raise Corrupt("an extent record before the split file")
    if not cut_change:
        if not records:
            raise Corrupt("the split file is in one run: no extent record on the disk")
        got = one(r"^WOLFOS_WOLFFS_SPLIT_OK (.*)$", output, "SPLIT_OK")
        want = {"boot": str(boot), "mounted_generation": str(mounted),
                "generation": str(expected_generation), "done": str(expected_done),
                "files": str(len(files_now)), "dirs": "0", "records": str(records)}
        if got != want:
            raise Corrupt(f"split ok {got}, expected {want}")
    # A kernel from before directories, or from ADR-0209 to ADR-0219,
    # mounts the newest state or nothing, never an older one.
    for older, narrow_ in ((True, False), (False, True)):
        try:
            _, _, seen, _, seen_dirs, _ = read_tree(after, older=older, narrow=narrow_)
        except Corrupt:
            continue
        if (seen, seen_dirs) != (files_now, dirs_now):
            raise Corrupt("an older kernel would mount an older state")
    if after[SPLIT_VOLUME_BLOCKS * BLOCK:] != before[SPLIT_VOLUME_BLOCKS * BLOCK:]:
        raise Corrupt("the plan block changed")
    return expected_generation, (
        f"boot {boot}: split, generation {mounted} -> {expected_generation}, "
        f"{expected_done} of {SPLIT_CHANGES} split changes, {len(files_now)} files, "
        f"{records} extent record(s), {seals} seal(s) written")


def one(pattern_: str, output: str, what: str) -> dict[str, str]:
    found = re.findall(pattern_, output, re.M)
    if len(found) != 1:
        raise Corrupt(f"expected one {what} line, found {len(found)}")
    return dict(re.findall(r"(\w+)=(\S+)", found[0]))


def predicted_reads(boot: int, mounted: int, plan, end: int) -> int:
    """Blocks the kernel reads: the plan, mounts, file checks, the tear."""
    cut_change, _, tear = plan
    reads = 1
    reads += 2 + 3 if boot == 1 else 3  # a blank mount reads both slots only
    # Each mounted file is read twice: checked against the expected state,
    # then by the volume's own verify (ADR-0207).
    reads += 2 * sum(-(-len(d) // BLOCK) for d in state_after(mounted - 1).values())
    if cut_change == 0:
        reads += sum(-(-len(d) // BLOCK) for d in state_after(end).values())
    elif tear != "nothing":
        reads += 1
    return reads


def check_boot(boot: int, plan, output: str, generation_before: int,
               before: bytes, after: bytes) -> tuple[int, str]:
    """The generation the disk must hold after this boot, or raise."""
    if boot in TREE_BOOTS:
        return check_tree_boot(boot, plan, output, generation_before, before, after)
    if boot in WIDE_BOOTS:
        return check_wide_boot(boot, plan, output, generation_before, before, after)
    if boot in SPLIT_BOOTS:
        return check_split_boot(boot, plan, output, generation_before, before, after)
    cut_change, cut_write, tear = plan
    got = one(r"^WOLFOS_WOLFFS_PLAN (.*)$", output, "PLAN")
    want = {"boot": str(boot), "cut_change": str(cut_change),
            "cut_write": str(cut_write), "tear": tear}
    if got != want:
        raise Corrupt(f"plan echoed {got}, wrote {want}")
    mounted = generation_before if boot > 1 else 1
    files = state_after(mounted - 1)
    got = one(r"^WOLFOS_WOLFFS_MOUNT (.*)$", output, "MOUNT")
    want = {"boot": str(boot), "generation": str(mounted), "formatted": str(int(boot == 1)),
            "files": str(len(files)), "bytes": str(sum(map(len, files.values()))),
            "contents_ok": "1", "verified": str(len(files)), "verify_bad": "0"}
    if got != want:
        raise Corrupt(f"mount {got}, expected {want}")

    writes = 3 if boot == 1 else 0
    flushes = 2 if boot == 1 else 0
    first = mounted  # the first change this boot makes
    last = cut_change if cut_change else len(CHANGES) + 1
    for change in range(first, last):
        writes += change_writes(change)
        flushes += 2
    if cut_change:
        if not first <= cut_change <= len(CHANGES) or cut_write > superblock_write(cut_change):
            raise Corrupt("the plan cuts outside the changes this boot makes")
        writes += cut_write + (tear != "nothing")
        flushes += (cut_write == superblock_write(cut_change)) + (tear != "nothing")
        held = cut_change  # the generation before the cut change commits
        at_super = cut_write == superblock_write(cut_change)
        got = one(r"^WOLFOS_WOLFFS_CUT (.*)$", output, "CUT")
        lba = int(got.pop("lba"))
        want = {"boot": str(boot), "change": str(cut_change), "write": str(cut_write),
                "tear": tear, "result": "remount" if at_super else "io",
                "held_generation": str(held), "mounted_generation": str(mounted)}
        if got != want:
            raise Corrupt(f"cut {got}, expected {want}")
        if re.search(r"^WOLFOS_WOLFFS_OK ", output, re.M):
            raise Corrupt("OK after a cut")
        commits = at_super and tear in ("first_half", "whole")
        expected_generation = held + 1 if commits else held
        # The interrupted write went to a block the committed state does
        # not use: the other superblock slot, or a free block.
        _, committed_slot, _, committed_blocks = read_volume(before) if boot > 1 else (0, 0, {}, set())
        if at_super:
            if lba not in (0, 1):
                raise Corrupt(f"superblock cut at lba {lba}")
        elif not 2 <= lba < VOLUME_BLOCKS:
            raise Corrupt(f"cut at lba {lba}")
        if first == cut_change and boot > 1:
            if lba in committed_blocks:
                raise Corrupt(f"the cut write hit committed block {lba}")
            changed = [b for b in sorted(committed_blocks)
                       if before[b * BLOCK:(b + 1) * BLOCK] != after[b * BLOCK:(b + 1) * BLOCK]]
            if changed:
                raise Corrupt(f"committed blocks changed: {changed}")
        end = None
    else:
        if re.search(r"^WOLFOS_WOLFFS_CUT ", output, re.M):
            raise Corrupt("a cut without a plan")
        end = len(CHANGES)
        expected_generation = end + 1
        final = state_after(end)
        got = one(r"^WOLFOS_WOLFFS_OK (.*)$", output, "OK")
        want = {"boot": str(boot), "mounted_generation": str(mounted),
                "generation": str(expected_generation), "files": str(len(final)),
                "bytes": str(sum(map(len, final.values()))), "formatted": str(int(boot == 1)),
                "mounted_files": str(len(files)),
                "mounted_bytes": str(sum(map(len, files.values())))}
        if got != want:
            raise Corrupt(f"ok {got}, expected {want}")
    got = one(r"^WOLFOS_WOLFFS_DISK (.*)$", output, "DISK")
    want = {"block_bytes": str(BLOCK), "volume_blocks": str(VOLUME_BLOCKS),
            "reads": str(predicted_reads(boot, mounted, plan, end or 0)),
            "writes": str(writes), "flushes": str(flushes)}
    if got != want:
        raise Corrupt(f"disk {got}, expected {want}")
    for bad in ("WOLFOS_WOLFFS_TEST_FAILED", "WOLFOS_NVME_FAIL", "WOLFOS_VFS_DATA_FAIL", "panicked"):
        if bad in output:
            raise Corrupt(f"{bad} in the output")
    if boot == DATA_BOOT:
        got = one(r"^WOLFOS_VFS_DATA_OK (.*)$", output, "VFS_DATA_OK")
        want = {"boot": str(boot), "mounted_generation": str(expected_generation),
                "generation": str(DATA_GENERATION), "files": str(len(DATA_FINAL)),
                "bytes": str(sum(map(len, DATA_FINAL.values()))), "writer_busy": "1",
                "snapshot_ok": "1", "unlink_busy": "1", "exit_closed": "1",
                "exit_dropped": "1", "journal_absent": "1", "contents_ok": "1",
                "reads": str(DATA_READS), "writes": str(DATA_WRITES),
                "flushes": str(DATA_FLUSHES)}
        if got != want:
            raise Corrupt(f"vfs data {got}, expected {want}")
        if output.index("WOLFOS_WOLFFS_OK ") > output.index("WOLFOS_VFS_DATA_OK "):
            raise Corrupt("the /data/ session ran before the list was finished")
        generation, _, files_now, _ = read_volume(after)
        if generation != DATA_GENERATION or files_now != DATA_FINAL:
            raise Corrupt(f"after /data/ the disk holds generation {generation} "
                          f"and {sorted(files_now)}, expected {DATA_GENERATION} "
                          f"and {sorted(DATA_FINAL)}")
        if after[VOLUME_BLOCKS * BLOCK:] != before[VOLUME_BLOCKS * BLOCK:]:
            raise Corrupt("the plan block changed")
        return DATA_GENERATION, (
            f"boot {boot}: /data/ session, generation {expected_generation} -> "
            f"{DATA_GENERATION}, {len(files_now)} files on disk")
    if "WOLFOS_VFS_DATA" in output:
        raise Corrupt("a /data/ session the plan did not ask for")
    if "WOLFOS_WOLFFS_TREE" in output:
        raise Corrupt("a tree session the plan did not ask for")

    generation, _, files_now, _ = read_volume(after)
    if generation != expected_generation:
        raise Corrupt(f"the disk holds generation {generation}, expected {expected_generation}")
    if files_now != state_after(expected_generation - 1):
        raise Corrupt("the disk's files are not the predicted state")
    if after[VOLUME_BLOCKS * BLOCK:] != before[VOLUME_BLOCKS * BLOCK:]:
        raise Corrupt("the plan block changed")
    return expected_generation, (
        f"boot {boot}: generation {mounted} -> {expected_generation}, "
        f"{len(files_now)} files on disk")


def boot(iso: Path, disk: Path) -> tuple[int | None, str]:
    cmd = [
        "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2",
        "-vga", "std", "-cdrom", str(iso.resolve()), "-boot", "d",
        "-serial", "stdio", "-monitor", "none", "-display", "none", "-no-reboot",
        "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        "-drive", f"file={disk},if=none,id=nvm,format=raw",
        "-device", f"nvme,serial={SERIAL},drive=nvm",
    ]
    try:
        done = subprocess.run(cmd, stdin=subprocess.DEVNULL, capture_output=True, timeout=180)
    except FileNotFoundError:
        return None, "qemu-system-x86_64 missing"
    except subprocess.TimeoutExpired as expired:
        out = (expired.stdout or b"").decode(errors="replace")
        return None, out + "\ntimed out"
    return done.returncode, done.stdout.decode(errors="replace")


def run(iso: Path) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-wolffs-") as tmp:
        disk = Path(tmp) / "fs.img"
        disk.write_bytes(bytes(BLOCK * BLOCKS))
        generation = 0
        for number, plan in enumerate(PLANS, start=1):
            image = bytearray(disk.read_bytes())
            image[VOLUME_BLOCKS * BLOCK:] = plan_block(number, *plan)
            before = bytes(image)
            disk.write_bytes(before)
            code, output = boot(iso, disk)
            print(output)
            if code != 33:
                print(f"FAIL: boot {number}: QEMU exit {code}, expected 33")
                return False
            try:
                generation, summary = check_boot(
                    number, plan, output, generation, before, disk.read_bytes())
            except Corrupt as problem:
                print(f"FAIL: boot {number}: {problem}")
                return False
            print(f"BOOT {summary}")
        # The split session (ADR-0238), on its own blank disk.
        disk = Path(tmp) / "split.img"
        disk.write_bytes(bytes(BLOCK * SPLIT_DISK_BLOCKS))
        split_generation = 0
        for number, plan in zip(SPLIT_BOOTS, SPLIT_PLANS):
            image = bytearray(disk.read_bytes())
            image[SPLIT_VOLUME_BLOCKS * BLOCK:] = plan_block(number, *plan)
            before = bytes(image)
            disk.write_bytes(before)
            code, output = boot(iso, disk)
            print(output)
            if code != 33:
                print(f"FAIL: boot {number}: QEMU exit {code}, expected 33")
                return False
            try:
                split_generation, summary = check_boot(
                    number, plan, output, split_generation, before, disk.read_bytes())
            except Corrupt as problem:
                print(f"FAIL: boot {number}: {problem}")
                return False
            print(f"BOOT {summary}")
        print(
            "PASS: WolfFS on the native NVMe driver kept exactly the old state through power "
            "cuts in a data block, the directory and the superblock (garbage, half and whole "
            "writes), committed exactly when the whole superblock record landed, never touched "
            "a committed block during a cut change, and finished at generation "
            f"{len(CHANGES) + 1} with the "
            "predicted files; then kernel processes used the volume through the VFS /data/ "
            "mount (snapshot reader, one writer, no removal while open, nothing left by a "
            "process that exited without closing) and the host read generation "
            f"{DATA_GENERATION} with the "
            "predicted files from the disk image; then directories (ADR-0209) were made, "
            "filled, moved and renamed through a cut after the seal and a committed torn "
            "superblock, and a kernel from before directories would have mounted the newest "
            "state or nothing; then a directory grew past 64 entries (ADR-0222) through a cut "
            "after its WIDE seal and a lost superblock, sealed once, ending at generation "
            f"{generation} with the predicted files, and a kernel from ADR-0209 to ADR-0219 "
            "would have mounted the newest state while it fit and nothing after; then, on "
            f"a blank {SPLIT_DISK_BLOCKS}-block disk, the kernel left its free space in holes "
            "and wrote a file in several runs with an extent record (ADR-0210, ADR-0238), "
            "through a cut after a landed seal and a lost superblock, ending at generation "
            f"{split_generation} with the predicted files and the record on the disk"
        )
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: qemu_nvme_wolffs_smoke.py ISO")
        return 2
    return 0 if run(Path(sys.argv[1])) else 1


if __name__ == "__main__":
    sys.exit(main())
