#!/usr/bin/env python3
"""Require WolfFS to survive power cuts on a disk QEMU emulates.

The validator attaches a blank 1 MiB disk (2048 blocks of 512 bytes) as an
NVMe namespace and boots the nvme-wolffs-smoke kernel seven times. Before each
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
MAX_FILES = 64
MAX_DIRECTORY_BLOCKS = MAX_FILES * ENTRY // BLOCK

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
]

DATA_BOOT = 8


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
    data = int(boot == DATA_BOOT)
    head = PLAN_MAGIC + struct.pack("<5I", boot, cut_change, cut_write, TEARS.index(tear), data)
    head += struct.pack("<I", zlib.crc32(head))
    return head + bytes(BLOCK - len(head))


class Corrupt(Exception):
    pass


def read_volume(disk: bytes) -> tuple[int, int, dict[str, bytes], set[int]]:
    """(generation, slot, files, blocks in use) of the committed state."""
    best = None
    for slot in (0, 1):
        raw = disk[slot * BLOCK:(slot + 1) * BLOCK]
        if raw[:8] != MAGIC or struct.unpack_from("<I", raw, 48)[0] != zlib.crc32(raw[:48]):
            continue
        if any(raw[52:]):
            continue
        # Bytes 20..24: directory blocks beyond the first (ADR-0205).
        generation, size, extra, blocks, directory, dir_crc, files = struct.unpack_from(
            "<QIIQQII", raw, 8)
        span = extra + 1
        if size != BLOCK or not 3 <= blocks <= VOLUME_BLOCKS or span > MAX_DIRECTORY_BLOCKS:
            continue
        if not 2 <= directory or directory + span > blocks or files > MAX_FILES:
            continue
        if generation == 0:
            continue
        if best is None or generation > best[0]:
            best = (generation, slot, blocks, directory, span, dir_crc, files)
    if best is None:
        raise Corrupt("no valid superblock")
    generation, slot, blocks, directory, span, dir_crc, count = best
    raw = disk[directory * BLOCK:(directory + span) * BLOCK]
    if zlib.crc32(raw) != dir_crc:
        raise Corrupt("directory checksum")
    last = max((at for at in range(0, len(raw), ENTRY) if any(raw[at:at + ENTRY])), default=0)
    if max(1, -(-(last + ENTRY) // BLOCK)) != span:
        raise Corrupt("directory length")
    files: dict[str, bytes] = {}
    used = {slot, *range(directory, directory + span)}
    for at in range(0, len(raw), ENTRY):
        entry = raw[at:at + ENTRY]
        if not any(entry):
            continue
        name = entry[:32].rstrip(b"\0")
        if not name or b"\0" in name or b"/" in name or any(b < 0x20 or b > 0x7E for b in name):
            raise Corrupt("entry name")
        size, first, n, crc = struct.unpack_from("<QQQI", entry, 32)
        if entry[60:] != bytes(4):
            raise Corrupt("entry padding")
        if n != -(-size // BLOCK) or (n and not (2 <= first and first + n <= blocks)):
            raise Corrupt("extent")
        extent = set(range(first, first + n))
        if extent & used:
            raise Corrupt("overlap")
        used |= extent
        data = b"".join(disk[b * BLOCK:(b + 1) * BLOCK] for b in range(first, first + n))[:size]
        if zlib.crc32(data) != crc:
            raise Corrupt("contents checksum")
        key = name.decode()
        if key in files:
            raise Corrupt("duplicate name")
        files[key] = data
    if len(files) != count:
        raise Corrupt("file count")
    return generation, slot, files, used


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
            "predicted files from the disk image"
        )
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: qemu_nvme_wolffs_smoke.py ISO")
        return 2
    return 0 if run(Path(sys.argv[1])) else 1


if __name__ == "__main__":
    sys.exit(main())
