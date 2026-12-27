"""Host tests for the WolfFS NVMe power-cut validator.

A small Python model of the kernel side (WolfFS's allocation and commit
order, the plan and the cut) produces the disk image and the serial lines
each boot would, so the validator's predictions and checks can be tested
without QEMU, including that it refuses a kernel that gets them wrong.
"""
import re
import struct
import subprocess
import tempfile
import unittest
import zlib
from pathlib import Path
from unittest import mock

import qemu_nvme_wolffs_smoke as v

BLOCK = v.BLOCK


class PowerCut(Exception):
    pass


class Kernel:
    """The nvme-wolffs-smoke kernel's behaviour, block for block."""

    def __init__(self, disk: bytearray, *, same_slot=False, no_tear_read=False,
                 keep_journal=False, writer_not_refused=False, stamp=b"WOLF",
                 extra_commit=False, rename_keeps_target=False, rename_copies=False,
                 skip_verify=False, verify_bad=0, no_seal=False, seal_after=False,
                 flat_tree=False, no_wide_seal=False, wide_seal_again=False):
        self.disk = disk
        self.reads = self.writes = self.flushes = 0
        self.armed = None
        self.change_writes = 0
        self.off = False
        self.torn = None
        self.same_slot = same_slot
        self.no_tear_read = no_tear_read
        self.keep_journal = keep_journal
        self.rename_keeps_target = rename_keeps_target
        self.rename_copies = rename_copies
        self.skip_verify = skip_verify
        self.verify_bad = verify_bad
        self.writer_not_refused = writer_not_refused
        self.stamp = stamp
        self.extra_commit = extra_commit
        self.no_seal = no_seal
        self.seal_after = seal_after
        self.flat_tree = flat_tree
        self.no_wide_seal = no_wide_seal
        self.wide_seal_again = wide_seal_again
        self.lines = []

    def rd(self, lba):
        self.reads += 1
        return bytes(self.disk[lba * BLOCK:(lba + 1) * BLOCK])

    def put(self, lba, data):
        self.writes += 1
        self.disk[lba * BLOCK:(lba + 1) * BLOCK] = data

    def wr(self, lba, data):
        if self.off:
            raise PowerCut
        if self.armed is not None and self.armed[0] == self.change_writes:
            self.off, self.torn = True, lba
            tear = self.armed[1]
            if tear != "nothing":
                old = bytearray(self.rd(lba) if not self.no_tear_read else bytes(BLOCK))
                half = BLOCK // 2
                if tear == "first_half":
                    old[:half] = data[:half]
                elif tear == "second_half":
                    old[half:] = data[half:]
                elif tear == "garbage":
                    old[:] = b"\xa5" * BLOCK
                else:
                    old[:] = data
                self.put(lba, bytes(old))
                self.flushes += 1
            raise PowerCut
        self.put(lba, data)
        self.change_writes += 1

    def fl(self):
        if self.off:
            raise PowerCut
        self.flushes += 1

    # WolfFS
    def mount(self):
        best = None
        for slot in (0, 1):
            raw = self.rd(slot)
            if raw[:8] == v.MAGIC and struct.unpack_from("<I", raw, 48)[0] == zlib.crc32(raw[:48]):
                gen, _, word, _, directory, _, _ = struct.unpack_from("<QIIQQII", raw, 8)
                if best is None or gen > best[0]:
                    best = (gen, slot, directory, word)
        if best is None:
            return None
        gen, slot, directory, word = best
        tree, wide = bool(word & v.TREE), bool(word & v.WIDE)
        span = (word & ~(v.TREE | v.WIDE)) + 1
        raw = b"".join(self.rd(directory + i) for i in range(span))
        entries = []
        for at in range(0, len(raw), 64):
            e = raw[at:at + 64]
            if not any(e):
                entries.append(None)
                continue
            size, first, n, crc = struct.unpack_from("<QQQI", e, 32)
            parent, kind = struct.unpack_from("<HB", e, 60)
            entries.append((e[:32].rstrip(b"\0").decode(), size, first, n, crc, parent, kind))
        entries += [None] * (v.MAX_FILES - len(entries))
        self.vol = {"gen": gen, "slot": slot, "dir": directory, "entries": entries, "tree": tree,
                    "span": span, "wide": wide}
        return self.vol

    def format(self):
        self.wr(2, bytes(BLOCK))
        self.wr(1, bytes(BLOCK))
        self.fl()
        self.wr(0, self.superblock(1, 2, zlib.crc32(bytes(BLOCK)), 0))
        self.fl()

    @staticmethod
    def span(entries):
        """Directory blocks up to the last used entry."""
        last = max((i for i, e in enumerate(entries) if e is not None), default=0)
        return last // (BLOCK // 64) + 1

    @staticmethod
    def superblock(gen, directory, dir_crc, files, tree=False, span=1, wide=False):
        word = (span - 1) | (v.TREE if tree else 0) | (v.WIDE if wide else 0)
        head = v.MAGIC + struct.pack("<QIIQQII", gen, BLOCK, word, v.VOLUME_BLOCKS, directory, dir_crc, files)
        return head + struct.pack("<I", zlib.crc32(head)) + bytes(BLOCK - 52)

    def free(self, first, count):
        vol = self.vol
        span = vol.get("span", 1)
        if first < 2 or first + count > v.VOLUME_BLOCKS or (
                first < vol["dir"] + span and vol["dir"] < first + count):
            return False
        return all(e is None or e[3] == 0 or first + count <= e[2] or e[2] + e[3] <= first
                   for e in vol["entries"])

    def allocate(self, count, avoid=None):
        first = 2
        while first + count <= v.VOLUME_BLOCKS:
            clear = avoid is None or first + count <= avoid[0] or avoid[0] + avoid[1] <= first
            if clear and self.free(first, count):
                return first
            first += 1
        raise AssertionError("no space")

    @staticmethod
    def encode(entries):
        return b"".join(
            bytes(64) if e is None else
            e[0].encode().ljust(32, b"\0") + struct.pack("<QQQI", e[1], e[2], e[3], e[4])
            + struct.pack("<HBB", *(e[5:7] if len(e) > 5 else (0, 0)), 0)
            for e in entries)

    def seal(self, wide=False):
        """Write the committed state again, one generation on, with TREE
        (and WIDE, ADR-0220), into the other slot (ADR-0209)."""
        span = self.vol["span"]
        raw = self.encode(self.vol["entries"][:span * (BLOCK // 64)])
        other = 1 - self.vol["slot"]
        try:
            self.wr(other, self.superblock(self.vol["gen"] + 1, self.vol["dir"], zlib.crc32(raw),
                                           sum(e is not None for e in self.vol["entries"]), True,
                                           span, wide))
            self.fl()
        except PowerCut:
            return "remount"
        self.vol = dict(self.vol, gen=self.vol["gen"] + 1, slot=other, tree=True, wide=wide)
        return None

    def commit(self, entries, block):
        span = self.span(entries)
        raw = self.encode(entries[:span * (BLOCK // 64)])
        tree = any(e is not None and len(e) > 5 and e[6] for e in entries) and not self.flat_tree
        narrow = v.NARROW_DIRECTORY_BLOCKS
        narrow_reads = not self.vol.get("wide") and self.vol.get("span", 1) <= narrow
        if span > narrow and (narrow_reads or self.wide_seal_again) and not self.no_wide_seal:
            result = self.seal(wide=True)
            if result:
                return result
        try:
            for i in range(span):
                self.wr(block + i, raw[i * BLOCK:(i + 1) * BLOCK])
            self.fl()
        except PowerCut:
            return "io"
        slot = self.vol["slot"] if self.same_slot else 1 - self.vol["slot"]
        try:
            self.wr(slot, self.superblock(self.vol["gen"] + 1, block, zlib.crc32(raw),
                                          sum(e is not None for e in entries), tree, span))
            self.fl()
        except PowerCut:
            return "remount"
        self.vol = {"gen": self.vol["gen"] + 1, "slot": slot, "dir": block, "entries": entries,
                    "tree": tree, "span": span, "wide": False}
        return None

    # The tree session (ADR-0209)
    def paths(self):
        ids = {e[2]: (e[0], e[5]) for e in self.vol["entries"] if e and e[6]}

        def path(name, parent):
            names = [name]
            while parent:
                name, parent = ids[parent]
                names.append(name)
            return "/".join(reversed(names))
        return {path(e[0], e[5]): i for i, e in enumerate(self.vol["entries"]) if e}

    def lookup(self, path):
        """(index of the entry or None, parent id, last name)."""
        *dirs, name = path.split("/")
        parent = 0
        paths = self.paths()
        if dirs:
            parent = self.vol["entries"][paths["/".join(dirs)]][2]
        return paths.get(path), parent, name

    def tree_done(self):
        paths = self.paths()
        dirs = {p for p, i in paths.items() if self.vol["entries"][i][6]}
        for done, (want, where) in enumerate(v.TREE_STATES):
            if dirs == want and (where is None or where in paths):
                if where:
                    self.read_entry(self.vol["entries"][paths[where]])
                return done
        raise AssertionError("unknown tree state")

    def read_entry(self, e):
        return b"".join(self.rd(b) for b in range(e[2], e[2] + e[3]))[:e[1]]

    def tree_change(self, number):
        self.change_writes = 0
        change = v.TREE_CHANGES[number - 1]
        entries = list(self.vol["entries"])
        if change[0] == "mkdir":
            if not self.vol["tree"] and not self.no_seal and not self.seal_after:
                result = self.seal()
                if result:
                    return result
                entries = list(self.vol["entries"])
            _, parent, name = self.lookup(change[1])
            ids = {e[2] for e in entries if e and e[6]}
            ident = min(set(range(1, 70)) - ids)
            entries[entries.index(None)] = (name, 0, ident, 0, 0, parent, 1)
            sealing = not self.vol["tree"] and self.seal_after
            result = self.commit(entries, self.allocate(1))
            if result is None and sealing:
                result = self.seal()
            return result
        if change[0] == "write":
            index, parent, name = self.lookup(change[1])
            data = v.pattern(*v.PLAN_FILE)
            count = -(-len(data) // BLOCK)
            first = self.allocate(count)
            directory = self.allocate(1, (first, count))
            try:
                for i in range(count):
                    self.wr(first + i, data[i * BLOCK:(i + 1) * BLOCK].ljust(BLOCK, b"\0"))
            except PowerCut:
                return "io"
            entries[index if index is not None else entries.index(None)] = (
                name, len(data), first, count, zlib.crc32(data), parent, 0)
            return self.commit(entries, directory)
        index, _, _ = self.lookup(change[1])
        _, parent, name = self.lookup(change[2])
        entries[index] = (name,) + entries[index][1:5] + (parent, entries[index][6])
        return self.commit(entries, self.allocate(1))

    def tree_boot(self, number, plan):
        cut_change, cut_write, tear = plan
        self.rd(v.VOLUME_BLOCKS)
        self.lines.append(f"WOLFOS_WOLFFS_PLAN boot={number} cut_change={cut_change} cut_write={cut_write} tear={tear}")
        self.mount()
        mounted = self.vol["gen"]
        done = self.tree_done()
        files = [e for e in self.vol["entries"] if e and not e[6]]
        dirs = sum(1 for e in self.vol["entries"] if e and e[6])
        for e in files:
            self.read_entry(e)
        self.lines.append(f"WOLFOS_WOLFFS_TREE_MOUNT boot={number} generation={mounted} done={done} files={len(files)} dirs={dirs} verified={len(files)} verify_bad=0")
        cut = None
        for change in range(done + 1, len(v.TREE_CHANGES) + 1):
            if change == cut_change:
                self.armed = (cut_write, tear)
            result = self.tree_change(change)
            if result is not None:
                cut = (change, self.change_writes, result, self.torn, self.vol["gen"])
                break
        final = None if cut else self.tree_done()
        self.lines.append(f"WOLFOS_WOLFFS_DISK block_bytes={BLOCK} volume_blocks={v.VOLUME_BLOCKS} reads={self.reads} writes={self.writes} flushes={self.flushes}")
        if cut:
            c, w, result, lba, held = cut
            self.lines.append(f"WOLFOS_WOLFFS_TREE_CUT boot={number} change={c} write={w} lba={lba} tear={tear} result={result} held_generation={held} mounted_generation={mounted}")
        else:
            files = sum(1 for e in self.vol["entries"] if e and not e[6])
            dirs = sum(1 for e in self.vol["entries"] if e and e[6])
            self.lines.append(f"WOLFOS_WOLFFS_TREE_OK boot={number} mounted_generation={mounted} generation={self.vol['gen']} done={final} files={files} dirs={dirs}")
        return "\n".join(self.lines) + "\nWOLFOS_BOOT_OK\n"

    # The wide session (ADR-0222)
    def wide_done(self):
        paths = self.paths()
        made = sorted(p for p in paths if p.startswith("wide/"))
        if "wide" not in paths:
            return 0
        assert made == [f"wide/f{i:02d}" for i in range(len(made))], made
        return 1 + len(made)

    def wide_change(self, number):
        self.change_writes = 0
        entries = list(self.vol["entries"])
        if number == 1:
            ids = {e[2] for e in entries if e and e[6]}
            entries[entries.index(None)] = ("wide", 0, min(set(range(1, 200)) - ids), 0, 0, 0, 1)
        else:
            parent = self.vol["entries"][self.paths()["wide"]][2]
            entries[entries.index(None)] = (f"f{number - 2:02d}", 0, 0, 0, 0, parent, 0)
        return self.commit(entries, self.allocate(self.span(entries)))

    def wide_boot(self, number, plan):
        cut_change, cut_write, tear = plan
        self.rd(v.VOLUME_BLOCKS)
        self.lines.append(f"WOLFOS_WOLFFS_PLAN boot={number} cut_change={cut_change} cut_write={cut_write} tear={tear}")
        self.mount()
        mounted = self.vol["gen"]
        done = self.wide_done()
        files = [e for e in self.vol["entries"] if e and not e[6]]
        dirs = sum(1 for e in self.vol["entries"] if e and e[6])
        for e in files:
            self.read_entry(e)
        self.lines.append(f"WOLFOS_WOLFFS_WIDE_MOUNT boot={number} generation={mounted} done={done} files={len(files)} dirs={dirs} verified={len(files)} verify_bad=0")
        cut = None
        for change in range(done + 1, v.WIDE_CHANGES + 1):
            if change == cut_change:
                self.armed = (cut_write, tear)
            result = self.wide_change(change)
            if result is not None:
                cut = (change, self.change_writes, result, self.torn, self.vol["gen"])
                break
        self.lines.append(f"WOLFOS_WOLFFS_DISK block_bytes={BLOCK} volume_blocks={v.VOLUME_BLOCKS} reads={self.reads} writes={self.writes} flushes={self.flushes}")
        if cut:
            c, w, result, lba, held = cut
            self.lines.append(f"WOLFOS_WOLFFS_WIDE_CUT boot={number} change={c} write={w} lba={lba} tear={tear} result={result} held_generation={held} mounted_generation={mounted}")
        else:
            files = sum(1 for e in self.vol["entries"] if e and not e[6])
            dirs = sum(1 for e in self.vol["entries"] if e and e[6])
            self.lines.append(f"WOLFOS_WOLFFS_WIDE_OK boot={number} mounted_generation={mounted} generation={self.vol['gen']} done={self.wide_done()} files={files} dirs={dirs}")
        return "\n".join(self.lines) + "\nWOLFOS_BOOT_OK\n"

    def change(self, number):
        name, length, seed = v.CHANGES[number - 1]
        if length is None and seed is None:
            return self.remove_file(name)
        if length is None:
            return self.rename_file(name, seed)
        return self.write_file(name, v.pattern(length, seed))

    def rename_file(self, name, new):
        self.change_writes = 0
        entries = list(self.vol["entries"])
        index = next(i for i, e in enumerate(entries) if e and e[0] == name)
        target = next((i for i, e in enumerate(entries) if e and e[0] == new), None)
        if target is not None and not self.rename_keeps_target:
            entries[target] = None
        if self.rename_copies:                           # a copy, not a rename
            entries[entries.index(None)] = (new,) + entries[index][1:]
        else:
            entries[index] = (new,) + entries[index][1:]
        return self.commit(entries, self.allocate(1))

    def remove_file(self, name):
        self.change_writes = 0
        entries = list(self.vol["entries"])
        index = next(i for i, e in enumerate(entries) if e and e[0] == name)
        entries[index] = None
        return self.commit(entries, self.allocate(1))

    def write_file(self, name, data):
        self.change_writes = 0
        length = len(data)
        entries = list(self.vol["entries"])
        index = next((i for i, e in enumerate(entries) if e and e[0] == name), None)
        if index is None:
            index = entries.index(None)
        count = -(-length // BLOCK)
        first = self.allocate(count) if count else 0
        directory = self.allocate(1, (first, count) if count else None)
        try:
            for i in range(count):
                self.wr(first + i, data[i * BLOCK:(i + 1) * BLOCK].ljust(BLOCK, b"\0"))
        except PowerCut:
            return "io"
        entries[index] = (name, length, first, count, zlib.crc32(data))
        return self.commit(entries, directory)

    def read_file(self, name):
        e = next(e for e in self.vol["entries"] if e and e[0] == name)
        return b"".join(self.rd(b) for b in range(e[2], e[2] + e[3]))[:e[1]]

    def data_session(self, number):
        """The kernel's /data/ session, in the kernel's order."""
        r, w, f = self.reads, self.writes, self.flushes
        self.mount()
        mounted = self.vol["gen"]
        snapshot = self.read_file("readme.txt")          # process 1 opens to read
        copy = self.read_file("readme.txt")              # process 2 opens to write
        assert self.write_file("readme.txt", copy + v.pattern(200, 9)) is None
        journal = v.pattern(1000, 10)
        if self.keep_journal:                            # the exit wrongly stored it
            assert self.write_file("journal", journal) is None
        photo = self.read_file("photo.raw")
        assert self.write_file("photo.raw", self.stamp + photo[4:]) is None
        if self.extra_commit:
            assert self.write_file("photo.raw", self.stamp + photo[4:]) is None
        assert self.remove_file("log") is None
        readme, photo = self.read_file("readme.txt"), self.read_file("photo.raw")
        ok = (readme == v.DATA_README and photo == v.DATA_PHOTO
              and snapshot == v.pattern(300, 6))
        files = [e for e in self.vol["entries"] if e]
        busy = int(not self.writer_not_refused)
        self.lines.append(
            f"WOLFOS_VFS_DATA_OK boot={number} mounted_generation={mounted} "
            f"generation={self.vol['gen']} files={len(files)} bytes={sum(e[1] for e in files)} "
            f"writer_busy={busy} snapshot_ok=1 unlink_busy=1 exit_closed=1 exit_dropped=1 "
            f"journal_absent={int(not self.keep_journal)} contents_ok={int(ok)} "
            f"reads={self.reads - r} writes={self.writes - w} flushes={self.flushes - f}")

    def check_files(self):
        for e in self.vol["entries"]:
            if e:
                for b in range(e[2], e[2] + e[3]):
                    self.rd(b)
        files = [e for e in self.vol["entries"] if e]
        return len(files), sum(e[1] for e in files)

    def boot(self, number, plan):
        if number in v.TREE_BOOTS:
            return self.tree_boot(number, plan)
        if number in v.WIDE_BOOTS:
            return self.wide_boot(number, plan)
        cut_change, cut_write, tear = plan
        self.rd(v.VOLUME_BLOCKS)
        self.lines.append(f"WOLFOS_WOLFFS_PLAN boot={number} cut_change={cut_change} cut_write={cut_write} tear={tear}")
        formatted = 0
        if self.mount() is None:
            self.format()
            self.mount()
            formatted = 1
        mounted = self.vol["gen"]
        files, size = self.check_files()
        if not self.skip_verify:                         # verify reads every file again
            self.check_files()
        self.lines.append(f"WOLFOS_WOLFFS_MOUNT boot={number} generation={mounted} formatted={formatted} files={files} bytes={size} contents_ok=1 verified={files} verify_bad={self.verify_bad}")
        cut = None
        for change in range(mounted, len(v.CHANGES) + 1):
            if change == cut_change:
                self.armed = (cut_write, tear)
            result = self.change(change)
            if result is not None:
                cut = (change, self.change_writes, result, self.torn, self.vol["gen"])
                break
        self.lines.append(f"WOLFOS_WOLFFS_DISK block_bytes={BLOCK} volume_blocks={v.VOLUME_BLOCKS} reads={{reads}} writes={self.writes} flushes={self.flushes}")
        if cut:
            c, w, result, lba, held = cut
            self.lines.append(f"WOLFOS_WOLFFS_CUT boot={number} change={c} write={w} lba={lba} tear={tear} result={result} held_generation={held} mounted_generation={mounted}")
        else:
            f, b = self.check_files()
            self.lines.append(f"WOLFOS_WOLFFS_OK boot={number} mounted_generation={mounted} generation={self.vol['gen']} files={f} bytes={b} formatted={formatted} mounted_files={files} mounted_bytes={size}")
            reads = self.reads
            if number == v.DATA_BOOT:
                self.data_session(number)
            self.lines = [line.replace("{reads}", str(reads)) for line in self.lines]
        return "\n".join(self.lines).replace("{reads}", str(self.reads)) + "\nWOLFOS_BOOT_OK\n"


def run_all(**bugs):
    disk = bytearray(BLOCK * v.BLOCKS)
    generation = 0
    summaries = []
    for number, plan in enumerate(v.PLANS, start=1):
        disk[v.VOLUME_BLOCKS * BLOCK:] = v.plan_block(number, *plan)
        before = bytes(disk)
        output = Kernel(disk, **bugs).boot(number, plan)
        generation, summary = v.check_boot(number, plan, output, generation, before, bytes(disk))
        summaries.append(summary)
    return generation, summaries


class Validator(unittest.TestCase):
    def test_the_model_kernel_passes_every_boot(self):
        generation, summaries = run_all()
        # The first directory takes two generations: the seal, then itself;
        # so does the 65th entry (ADR-0222), once.
        self.assertEqual(generation, 85)
        self.assertEqual(summaries[11], "boot 12: wide, generation 19 -> 79, 59 of 65 wide changes, "
                                        "61 files, 1 seal(s) written; a narrow kernel mounts the newest state")
        self.assertEqual(summaries[12], "boot 13: wide, generation 79 -> 81, 61 of 65 wide changes, "
                                        "63 files, 0 seal(s) written; a narrow kernel mounts nothing")
        self.assertEqual(summaries[13], "boot 14: wide, generation 81 -> 85, 65 of 65 wide changes, "
                                        "67 files, 0 seal(s) written; a narrow kernel mounts nothing")
        self.assertEqual(summaries[8], "boot 9: tree, generation 13 -> 14, 0 of 5 tree changes, "
                                       "0 directories; an older kernel mounts the newest state")
        self.assertEqual(summaries[9], "boot 10: tree, generation 14 -> 18, 4 of 5 tree changes, "
                                       "2 directories; an older kernel mounts nothing")
        self.assertEqual(summaries[10], "boot 11: tree, generation 18 -> 19, 5 of 5 tree changes, "
                                        "2 directories; an older kernel mounts nothing")
        self.assertEqual(summaries[7], "boot 8: /data/ session, generation 10 -> 13, 2 files on disk")
        self.assertEqual(summaries[0], "boot 1: generation 1 -> 3, 2 files on disk")
        self.assertEqual(summaries[3], "boot 4: generation 3 -> 4, 2 files on disk")
        self.assertEqual(summaries[4], "boot 5: generation 4 -> 6, 2 files on disk")
        # Changes 6-8 commit; the rename's superblock is cut before it lands,
        # so readme.new is still on disk beside readme.txt.
        self.assertEqual(summaries[5], "boot 6: generation 6 -> 9, 4 files on disk")
        # The last boot renames readme.new over readme.txt: one file fewer.
        self.assertEqual(summaries[6], "boot 7: generation 9 -> 10, 3 files on disk")

    def test_a_rename_that_keeps_both_names_is_caught(self):
        # A rename that leaves the replaced file, or the source, behind
        # ends the list with one file too many.
        for bug in ("rename_keeps_target", "rename_copies"):
            with self.subTest(bug), self.assertRaises(v.Corrupt):
                run_all(**{bug: True})

    def test_a_mount_that_skips_or_fails_the_verify_is_caught(self):
        # Skipping the verify reads too few blocks; a verify that reported a
        # damaged file must not pass.
        for bugs in ({"skip_verify": True}, {"verify_bad": 1}):
            with self.subTest(bugs), self.assertRaises(v.Corrupt):
                run_all(**bugs)

    def test_the_plans_cut_where_they_say(self):
        self.assertEqual(v.superblock_write(3), 6)
        self.assertEqual(v.superblock_write(5), 1)
        self.assertEqual(v.change_writes(4), 2)
        self.assertEqual(v.state_after(7), {
            "readme.txt": v.pattern(300, 6), "log": b"", "photo.raw": v.pattern(2560, 7)})

    def test_a_superblock_written_over_the_committed_slot_is_caught(self):
        with self.assertRaises(v.Corrupt):
            run_all(same_slot=True)

    def test_a_miscounted_read_is_caught(self):
        with self.assertRaisesRegex(v.Corrupt, "disk"):
            run_all(no_tear_read=True)

    def test_wrong_lines_are_caught(self):
        disk = bytearray(BLOCK * v.BLOCKS)
        plan = v.PLANS[0]
        disk[v.VOLUME_BLOCKS * BLOCK:] = v.plan_block(1, *plan)
        before = bytes(disk)
        output = Kernel(disk).boot(1, plan)
        after = bytes(disk)
        v.check_boot(1, plan, output, 0, before, after)
        for old, new in [("result=io", "result=remount"), ("held_generation=3", "held_generation=4"),
                         ("contents_ok=1", "contents_ok=0"), ("writes=", "writes=1")]:
            with self.subTest(old), self.assertRaises(v.Corrupt):
                v.check_boot(1, plan, output.replace(old, new, 1), 0, before, after)
        with self.assertRaises(v.Corrupt):
            v.check_boot(1, plan, output + "WOLFOS_WOLFFS_TEST_FAILED\n", 0, before, after)

    def test_a_disk_that_moved_on_is_caught(self):
        disk = bytearray(BLOCK * v.BLOCKS)
        plan = v.PLANS[0]
        disk[v.VOLUME_BLOCKS * BLOCK:] = v.plan_block(1, *plan)
        before = bytes(disk)
        output = Kernel(disk).boot(1, plan)
        # The disk claims a different state than the lines say.
        broken = bytearray(disk)
        slot = max((0, 1), key=lambda s: struct.unpack_from("<Q", broken, s * BLOCK + 8)[0])
        directory = struct.unpack_from("<Q", broken, slot * BLOCK + 32)[0]
        broken[directory * BLOCK + 40] ^= 1
        with self.assertRaisesRegex(v.Corrupt, "directory checksum"):
            v.check_boot(1, plan, output, 0, before, bytes(broken))

    def test_a_cut_change_must_leave_committed_blocks_alone(self):
        disk = bytearray(BLOCK * v.BLOCKS)
        generation = 0
        for number, plan in enumerate(v.PLANS[:2], start=1):
            disk[v.VOLUME_BLOCKS * BLOCK:] = v.plan_block(number, *plan)
            before = bytes(disk)
            output = Kernel(disk).boot(number, plan)
            after = bytearray(disk)
            if number == 2:
                # Flip a byte of a committed file and fix nothing else: the
                # file checksum fails, and so does the untouched-block check.
                _, _, _, used = v.read_volume(before)
                victim = max(used)
                after[victim * BLOCK] ^= 0xFF
                with self.assertRaises(v.Corrupt):
                    v.check_boot(number, plan, output, generation, before, bytes(after))
                return
            generation, _ = v.check_boot(number, plan, output, generation, before, bytes(after))

    def data_boot(self, **bugs):
        """Boots 1-7 with the model, then boot 8's inputs and output."""
        disk = bytearray(BLOCK * v.BLOCKS)
        generation = 0
        for number, plan in enumerate(v.PLANS, start=1):
            disk[v.VOLUME_BLOCKS * BLOCK:] = v.plan_block(number, *plan)
            before = bytes(disk)
            output = Kernel(disk, **(bugs if number == v.DATA_BOOT else {})).boot(number, plan)
            if number == v.DATA_BOOT:
                return plan, output, generation, before, bytes(disk)
            generation, _ = v.check_boot(number, plan, output, generation, before, bytes(disk))
        raise AssertionError("no data boot")

    def test_the_data_session_counts_and_files(self):
        self.assertEqual((v.DATA_READS, v.DATA_WRITES, v.DATA_FLUSHES), (16, 12, 6))
        self.assertEqual(v.DATA_GENERATION, 13)
        self.assertEqual(sum(map(len, v.DATA_FINAL.values())), 3060)
        self.assertEqual(v.DATA_README[:300], v.pattern(300, 6))
        self.assertEqual(v.DATA_PHOTO[4:], v.pattern(2560, 7)[4:])
        self.assertEqual(struct.unpack_from("<I", v.plan_block(8, 0, 0, "nothing"), 24)[0], 1)
        self.assertEqual(struct.unpack_from("<I", v.plan_block(7, 0, 0, "nothing"), 24)[0], 0)

    def test_a_kept_journal_or_a_second_writer_is_caught(self):
        for bug in ("keep_journal", "writer_not_refused"):
            plan, output, generation, before, after = self.data_boot(**{bug: True})
            with self.subTest(bug), self.assertRaises(v.Corrupt):
                v.check_boot(v.DATA_BOOT, plan, output, generation, before, after)

    def test_wrong_data_lines_and_disks_are_caught(self):
        plan, output, generation, before, after = self.data_boot()
        v.check_boot(v.DATA_BOOT, plan, output, generation, before, after)
        for old, new in [("snapshot_ok=1", "snapshot_ok=0"), ("unlink_busy=1", "unlink_busy=0"),
                         ("exit_dropped=1", "exit_dropped=0"), ("contents_ok=1", "contents_ok=0"),
                         (" reads=16", " reads=17"), ("writes=12", "writes=11"),
                         ("generation=13", "generation=12"), ("WOLFOS_VFS_DATA_OK", "WOLFOS_VFS_DATA_FAIL"),
                         ("journal_absent=1", "journal_absent=0"), ("writer_busy=1", "writer_busy=0")]:
            with self.subTest(old), self.assertRaises(v.Corrupt):
                v.check_boot(v.DATA_BOOT, plan, output.replace(old, new, 1), generation, before, after)
        lines = output.splitlines()
        data = next(l for l in lines if l.startswith("WOLFOS_VFS_DATA_OK"))
        moved = "\n".join([data] + [l for l in lines if l != data])
        with self.assertRaisesRegex(v.Corrupt, "before the list"):
            v.check_boot(v.DATA_BOOT, plan, moved, generation, before, after)
        with self.assertRaisesRegex(v.Corrupt, "after /data/"):
            v.check_boot(v.DATA_BOOT, plan, output, generation, before, before)
        with self.assertRaisesRegex(v.Corrupt, "VFS_DATA_FAIL"):
            v.check_boot(v.DATA_BOOT, plan, output + "WOLFOS_VFS_DATA_FAIL stage=x\n",
                         generation, before, after)
        # A disk that differs only in its files, or only in its generation,
        # behind lines that claim the right session.
        for bug in ({"stamp": b"WOLX"}, {"extra_commit": True}):
            _, _, _, _, wrong = self.data_boot(**bug)
            with self.subTest(bug), self.assertRaisesRegex(v.Corrupt, "after /data/"):
                v.check_boot(v.DATA_BOOT, plan, output, generation, before, wrong)
        # Boot 6 must not run a session.
        disk = bytearray(BLOCK * v.BLOCKS)
        generation = 0
        for number, plan in enumerate(v.PLANS[:6], start=1):
            disk[v.VOLUME_BLOCKS * BLOCK:] = v.plan_block(number, *plan)
            before = bytes(disk)
            output6 = Kernel(disk).boot(number, plan)
            if number == 6:
                with self.assertRaisesRegex(v.Corrupt, "did not ask"):
                    v.check_boot(6, plan, output6 + data + "\n", generation, before, bytes(disk))
            generation, _ = v.check_boot(number, plan, output6, generation, before, bytes(disk))

    def test_the_reader_takes_a_directory_of_several_blocks(self):
        # Nine empty files need two 512-byte directory blocks (ADR-0205).
        disk = bytearray(BLOCK * v.BLOCKS)
        directory = 2
        raw = bytearray(2 * BLOCK)
        for n in range(9):
            raw[n * v.ENTRY:n * v.ENTRY + 2] = f"f{n}".encode()
        disk[directory * BLOCK:(directory + 2) * BLOCK] = raw

        def superblock(extra, files=9, crc=None):
            head = v.MAGIC + struct.pack("<QIIQQII", 2, BLOCK, extra, v.VOLUME_BLOCKS,
                                         directory, zlib.crc32(raw) if crc is None else crc,
                                         files)
            return head + struct.pack("<I", zlib.crc32(head)) + bytes(BLOCK - 52)

        disk[:BLOCK] = superblock(1)
        generation, _, files, used = v.read_volume(bytes(disk))
        self.assertEqual(generation, 2)
        self.assertEqual(sorted(files), [f"f{n}" for n in range(9)])
        self.assertTrue({2, 3} <= used)
        # One block too few: the checksum covers both and no slot is valid.
        disk[:BLOCK] = superblock(0, crc=zlib.crc32(raw[:BLOCK]))
        with self.assertRaises(v.Corrupt):
            v.read_volume(bytes(disk))
        # One block too many: a commit never writes that.
        disk[:BLOCK] = superblock(2, crc=zlib.crc32(bytes(raw) + bytes(BLOCK)))
        with self.assertRaises(v.Corrupt):
            v.read_volume(bytes(disk))
        # More blocks than MAX_FILES entries need is not a superblock at all.
        disk[:BLOCK] = superblock(v.MAX_DIRECTORY_BLOCKS)
        with self.assertRaises(v.Corrupt):
            v.read_volume(bytes(disk))

    def test_a_tree_without_its_seal_or_its_bit_is_caught(self):
        # No seal, the seal after the commit (ADR-0205's old order), or
        # directories under a superblock without TREE.
        for bug in ("no_seal", "seal_after", "flat_tree"):
            with self.subTest(bug), self.assertRaises(v.Corrupt):
                run_all(**{bug: True})

    def tree_boot(self, number):
        """Boots before `number` with the model, then its inputs and output."""
        disk = bytearray(BLOCK * v.BLOCKS)
        generation = 0
        for n, plan in enumerate(v.PLANS[:number], start=1):
            disk[v.VOLUME_BLOCKS * BLOCK:] = v.plan_block(n, *plan)
            before = bytes(disk)
            output = Kernel(disk).boot(n, plan)
            if n == number:
                return plan, output, generation, before, bytes(disk)
            generation, _ = v.check_boot(n, plan, output, generation, before, bytes(disk))
        raise AssertionError("no such boot")

    def test_wrong_tree_lines_and_disks_are_caught(self):
        for number in v.TREE_BOOTS:
            plan, output, generation, before, after = self.tree_boot(number)
            v.check_boot(number, plan, output, generation, before, after)
            for old, new in [("done=", "done=9"), ("dirs=", "dirs=9"), (" reads=", " reads=1"),
                             ("writes=", "writes=1"), ("flushes=", "flushes=1"),
                             ("verify_bad=0", "verify_bad=1"), ("held_generation=", "held_generation=1"),
                             ("result=", "result=x"), ("generation=1", "generation=2")]:
                if old not in output:
                    continue
                with self.subTest(number=number, old=old), self.assertRaises(v.Corrupt):
                    v.check_boot(number, plan, output.replace(old, new, 1), generation, before, after)
            with self.subTest(number=number), self.assertRaises(v.Corrupt):
                v.check_boot(number, plan, output + "WOLFOS_WOLFFS_OK boot=1\n", generation, before, after)
            # A disk the tree boot never touched.
            with self.subTest(number=number), self.assertRaises(v.Corrupt):
                v.check_boot(number, plan, output, generation, before, before)

    def test_an_older_kernel_that_would_mount_an_old_state_is_caught(self):
        # After boot 9 the unsealed slot is the /data/ state, which is also
        # the newest state. Make that slot name an older directory: the
        # newest state is unchanged, but an older kernel would see another.
        plan, output, generation, before, after = self.tree_boot(9)
        v.check_boot(9, plan, output, generation, before, after)
        broken = bytearray(after)
        for slot in (0, 1):
            raw = broken[slot * BLOCK:(slot + 1) * BLOCK]
            if not struct.unpack_from("<I", raw, 20)[0] & v.TREE:
                old = bytes(BLOCK)
                block = 1500
                broken[block * BLOCK:(block + 1) * BLOCK] = old
                head = bytearray(raw[:48])
                struct.pack_into("<QII", head, 32, block, zlib.crc32(old), 0)
                broken[slot * BLOCK:slot * BLOCK + 52] = bytes(head) + struct.pack("<I", zlib.crc32(bytes(head)))
        with self.assertRaisesRegex(v.Corrupt, "older state"):
            v.check_boot(9, plan, output, generation, before, bytes(broken))

    def test_the_reader_follows_directories(self):
        _, _, _, _, after = self.tree_boot(11)
        generation, _, files, _, dirs, tree = v.read_tree(after)
        self.assertTrue(tree)
        self.assertEqual(dirs, {"archive", "archive/old"})
        self.assertEqual(files["archive/old/plan"], v.pattern(*v.PLAN_FILE))
        self.assertEqual(v.tree_state(files, dirs), 5)
        with self.assertRaises(v.Corrupt):
            v.read_tree(after, older=True)
        self.assertEqual(v.tree_writes(1, False), ["seal", "directory", "super"])
        self.assertEqual(v.tree_writes(1, True), ["directory", "super"])
        self.assertEqual(v.tree_writes(2, True), ["data", "data", "directory", "super"])
        self.assertEqual(v.flushes_before(["seal", "directory", "super"], 3), 3)
        self.assertEqual(v.flushes_before(["data", "data", "directory", "super"], 2), 0)
        self.assertEqual(struct.unpack_from("<I", v.plan_block(9, 0, 0, "nothing"), 24)[0], 2)

    def test_the_reader_takes_a_wide_seal_and_an_older_kernel_does_not(self):
        # ADR-0220: WIDE in the newest slot seals the volume against
        # kernels that read at most 64 entries; this kernel masks it off.
        _, _, _, _, after = self.tree_boot(11)
        generation, slot, files, _, dirs, _ = v.read_tree(after)
        wide = bytearray(after)
        raw = wide[slot * BLOCK:(slot + 1) * BLOCK]
        head = bytearray(raw[:48])
        word = struct.unpack_from("<I", head, 20)[0]
        struct.pack_into("<I", head, 20, word | v.WIDE)
        wide[slot * BLOCK:slot * BLOCK + 52] = bytes(head) + struct.pack("<I", zlib.crc32(bytes(head)))
        self.assertEqual(v.read_tree(bytes(wide))[:5], (generation, slot, files, v.read_tree(after)[3], dirs))
        self.assertEqual(v.MAX_FILES, 128)
        self.assertEqual(v.MAX_DIRECTORY_BLOCKS, 16)
        # A flat volume's newest slot, readable by an older kernel until it
        # carries WIDE or names more than 64 entries.
        _, _, _, _, flat = self.tree_boot(9)
        generation, slot, files, _, _, _ = v.read_tree(flat, older=True)
        for edit in (lambda h: struct.pack_into("<I", h, 20, struct.unpack_from("<I", h, 20)[0] | v.WIDE),
                     lambda h: struct.pack_into("<I", h, 44, 65)):
            sealed = bytearray(flat)
            for at in (0, 1):
                head = bytearray(sealed[at * BLOCK:at * BLOCK + 48])
                edit(head)
                sealed[at * BLOCK:at * BLOCK + 52] = bytes(head) + struct.pack("<I", zlib.crc32(bytes(head)))
            with self.assertRaisesRegex(v.Corrupt, "no valid superblock"):
                v.read_tree(bytes(sealed), older=True)

    def test_a_missing_or_second_wide_seal_is_caught(self):
        # The 65th entry committed with no WIDE seal before it, or a seal
        # again on the boot after the cut, where the volume already has one.
        for bug in ("no_wide_seal", "wide_seal_again"):
            with self.subTest(bug), self.assertRaises(v.Corrupt):
                run_all(**{bug: True})

    def test_wrong_wide_lines_and_disks_are_caught(self):
        for number in v.WIDE_BOOTS:
            plan, output, generation, before, after = self.tree_boot(number)
            v.check_boot(number, plan, output, generation, before, after)
            for old, new in [("done=", "done=9"), ("dirs=", "dirs=9"), (" reads=", " reads=1"),
                             ("writes=", "writes=1"), ("flushes=", "flushes=1"), ("files=", "files=1"),
                             ("verify_bad=0", "verify_bad=1"), ("held_generation=", "held_generation=1"),
                             ("result=", "result=x"), ("generation=", "generation=1"),
                             ("WIDE_MOUNT", "TREE_MOUNT"), ("change=", "change=1"),
                             ("write=", "write=7"), ("tear=", "tear=x")]:
                if old not in output:
                    continue
                with self.subTest(number=number, old=old), self.assertRaises(v.Corrupt):
                    v.check_boot(number, plan, output.replace(old, new, 1), generation, before, after)
            if "lba=" in output:
                # A directory cut named at a slot, a superblock cut at a block.
                lba = "1" if plan[1] < 9 else "5"
                with self.subTest(number=number, old="lba"), self.assertRaises(v.Corrupt):
                    v.check_boot(number, plan, re.sub(r"lba=\d+", "lba=" + lba, output), generation, before, after)
            with self.subTest(number=number), self.assertRaises(v.Corrupt):
                v.check_boot(number, plan, output + "WOLFOS_WOLFFS_TREE_OK boot=1\n", generation, before, after)
            with self.subTest(number=number), self.assertRaises(v.Corrupt):
                v.check_boot(number, plan, output, generation, before, before)

    def test_a_narrow_kernel_that_would_mount_an_old_state_is_caught(self):
        # After boot 12 the slot without WIDE holds the newest state. Make it
        # name the tree's directory instead: the newest state is unchanged,
        # but a narrow kernel would find another.
        _, _, _, tree_before, _ = self.tree_boot(12)
        _, tree_slot, _, _, _, _ = v.read_tree(tree_before)
        old_super = tree_before[tree_slot * BLOCK:(tree_slot + 1) * BLOCK]
        directory = struct.unpack_from("<Q", old_super, 32)[0]
        old_directory = tree_before[directory * BLOCK:(directory + 1) * BLOCK]

        def plant(image, at):
            broken = bytearray(image)
            block = 1900
            broken[block * BLOCK:(block + 1) * BLOCK] = old_directory
            head = bytearray(old_super[:48])
            struct.pack_into("<Q", head, 8, 1)  # an old generation
            struct.pack_into("<Q", head, 32, block)
            broken[at * BLOCK:(at + 1) * BLOCK] = bytes(head) + struct.pack("<I", zlib.crc32(bytes(head))) + bytes(BLOCK - 52)
            return bytes(broken)

        plan, output, generation, before, after = self.tree_boot(12)
        newest_slot = v.read_tree(after)[1]
        with self.assertRaisesRegex(v.Corrupt, "narrow kernel would mount an older state"):
            v.check_boot(12, plan, output, generation, before, plant(after, 1 - newest_slot))
        # After boot 14 neither slot fits a narrow kernel; one that did
        # would give it an older state.
        plan, output, generation, before, after = self.tree_boot(14)
        newest_slot = v.read_tree(after)[1]
        with self.assertRaisesRegex(v.Corrupt, "narrow kernel would mount an older state"):
            v.check_boot(14, plan, output, generation, before, plant(after, 1 - newest_slot))

    def test_every_cut_through_the_sealing_change_checks(self):
        # Boot 12 cut at each write of change 60 (the seal, 9 directory
        # blocks, the superblock) with each tear, and at the changes either
        # side of it; the validator's prediction must hold for all.
        seal = v.NARROW_FILES + 1 - (len(v.DATA_FINAL) + 3)
        writes = {seal - 1: 9, seal: 11, seal + 1: 10}
        for change, count in writes.items():
            for write in range(count):
                for tear in v.TEARS:
                    plans = list(v.PLANS[:11]) + [(change, write, tear)]
                    disk = bytearray(BLOCK * v.BLOCKS)
                    generation = 0
                    with self.subTest(change=change, write=write, tear=tear):
                        for n, plan in enumerate(plans, start=1):
                            disk[v.VOLUME_BLOCKS * BLOCK:] = v.plan_block(n, *plan)
                            before = bytes(disk)
                            output = Kernel(disk).boot(n, plan)
                            generation, _ = v.check_boot(n, plan, output, generation, before, bytes(disk))

    def test_the_narrow_reader_and_the_wide_state(self):
        _, _, _, _, after = self.tree_boot(14)
        generation, slot, files, _, dirs, _ = v.read_tree(after)
        self.assertEqual(v.wide_state(files, dirs), v.WIDE_CHANGES)
        self.assertEqual(dirs, {"archive", "archive/old", "wide"})
        self.assertEqual(files["wide/f63"], b"")
        occupied, span, wide = v.directory_slots(after, slot)
        self.assertEqual((len(occupied), span, wide), (70, 9, False))
        with self.assertRaisesRegex(v.Corrupt, "no valid superblock"):
            v.read_tree(after, narrow=True)
        # The tree volume: the narrow reader masks TREE and reads it.
        _, _, _, _, tree = self.tree_boot(11)
        self.assertEqual(v.read_tree(tree, narrow=True)[2:5:2], v.read_tree(tree)[2:5:2])
        self.assertEqual(v.wide_state(*v.read_tree(tree)[2:5:2]), 0)
        # After boot 12: the newest slot is the WIDE seal, and the narrow
        # reader takes the other one, one generation older, same state.
        _, _, _, sealed, _ = self.tree_boot(13)
        generation, slot, files, _, dirs, _ = v.read_tree(sealed)
        self.assertTrue(v.directory_slots(sealed, slot)[2])
        narrow = v.read_tree(sealed, narrow=True)
        self.assertEqual((narrow[0], narrow[1], narrow[2], narrow[4]), (generation - 1, 1 - slot, files, dirs))
        with self.assertRaises(v.Corrupt):
            v.wide_state(dict(files, **{"wide/f99": b""}), dirs)
        self.assertEqual(struct.unpack_from("<I", v.plan_block(12, 0, 0, "nothing"), 24)[0], 3)

    def test_the_reader_refuses_bad_volumes(self):
        with self.assertRaisesRegex(v.Corrupt, "no valid superblock"):
            v.read_volume(bytes(BLOCK * v.BLOCKS))

    def test_the_plan_block_layout(self):
        block = v.plan_block(2, 3, 5, "first_half")
        self.assertEqual(len(block), BLOCK)
        self.assertEqual(block[:8], b"WOLFCTL1")
        self.assertEqual(struct.unpack_from("<6I", block, 8)[:5], (2, 3, 5, 1, 0))
        self.assertEqual(struct.unpack_from("<I", block, 28)[0], zlib.crc32(block[:28]))
        self.assertFalse(any(block[32:]))


class ExtentRecords(unittest.TestCase):
    """The reader follows a file split into runs by extent records
    (ADR-0210), and refuses what the kernel's own checks refuse. The
    byte layout is the kernel's `Entry::encode`: a record is kind 2, the
    owner's entry index at byte 0 and three (first, count) runs from
    byte 8. Each bad volume below is otherwise whole, its file's size and
    checksum matching the blocks its runs name, so only the check named
    in the test can refuse it."""

    DIRECTORY = 2
    # Runs with gaps between them, as an allocator leaves them.
    RUNS = [(10, 2), (14, 1), (17, 3), (22, 1), (25, 2), (30, 1)]

    @staticmethod
    def file(name, size, first, n, crc, parent=0):
        entry = bytearray(v.ENTRY)
        entry[:len(name)] = name.encode()
        struct.pack_into("<QQQIH", entry, 32, size, first, n, crc, parent)
        return bytes(entry)

    @staticmethod
    def record(owner, runs):
        entry = bytearray(v.ENTRY)
        struct.pack_into("<H", entry, 0, owner)
        for k, (first, count) in enumerate(runs):
            struct.pack_into("<QQ", entry, 8 + 16 * k, first, count)
        entry[62] = 2
        return bytes(entry)

    @staticmethod
    def records(owner, runs):
        """Records for `runs`, full but the last, as the kernel writes them."""
        return [ExtentRecords.record(owner, runs[k:k + 3]) for k in range(0, len(runs), 3)]

    def volume(self, runs, records=None, extra=(), tree=True, files=None, flip=None, size=None,
               before=(), first=None):
        """A volume holding `before` entries, then the file "split" in
        `runs` (its contents whatever those blocks hold after a pattern
        that differs in every block is written to blocks 10 to 199), then
        `records` (by default the kernel's own for the runs after the
        first) and `extra` entries. `size` and `first` override the file's
        size and first block. Returns (disk, contents)."""
        disk = bytearray(BLOCK * v.BLOCKS)
        disk[10 * BLOCK:200 * BLOCK] = bytes((i * 13 + 5 + i // BLOCK * 101) & 0xFF
                                             for i in range(190 * BLOCK))
        if flip is not None:
            disk[flip] ^= 1
        blocks = sum(n for _, n in runs)
        size = max(0, blocks * BLOCK - 7) if size is None else size
        contents = b"".join(disk[b * BLOCK:(b + 1) * BLOCK]
                            for first, n in runs for b in range(first, first + n))[:size]
        if flip is not None:
            disk[flip] ^= 1  # the checksum is of the contents before the flip
        start, n = runs[0] if runs else (0, 0)
        start = start if first is None else first
        owner = len(before)
        entries = list(before) + [self.file("split", size, start, n, zlib.crc32(contents))]
        entries += self.records(owner, runs[1:]) if records is None else records
        entries += list(extra)
        raw = b"".join(entries)
        span = max(1, -(-len(raw.rstrip(b"\0")) // BLOCK))
        raw = raw.ljust(span * BLOCK, b"\0")
        disk[self.DIRECTORY * BLOCK:(self.DIRECTORY + span) * BLOCK] = raw
        word = (span - 1) | (v.TREE if tree else 0)
        count = sum(1 for e in entries if any(e)) if files is None else files
        head = v.MAGIC + struct.pack("<QIIQQII", 5, BLOCK, word, v.VOLUME_BLOCKS,
                                     self.DIRECTORY, zlib.crc32(raw), count)
        disk[:BLOCK] = head + struct.pack("<I", zlib.crc32(head)) + bytes(BLOCK - 52)
        return bytes(disk), contents

    def refuses(self, disk, reason):
        with self.assertRaises(v.Corrupt) as caught:
            v.read_tree(disk)
        self.assertEqual(str(caught.exception), reason)

    def test_a_split_file_reads_back_in_run_order(self):
        disk, want = self.volume(self.RUNS)
        _, _, files, used, _, tree = v.read_tree(disk)
        self.assertTrue(tree)
        self.assertEqual(files, {"split": want})
        self.assertEqual(len(want), 10 * BLOCK - 7)
        for first, n in self.RUNS:
            self.assertTrue(set(range(first, first + n)) <= used)

    def test_an_older_kernel_does_not_read_a_record(self):
        disk, _ = self.volume(self.RUNS)
        with self.assertRaises(v.Corrupt):
            v.read_tree(disk, older=True)

    def test_records_need_the_tree_bit_and_count_as_entries(self):
        self.refuses(self.volume(self.RUNS, tree=False)[0],
                     "directories or extent records without the TREE bit")
        self.refuses(self.volume(self.RUNS, files=1)[0], "file count")

    def test_a_malformed_record_is_refused(self):
        runs = self.RUNS[:4]  # the first run and one full record
        good = self.records(0, runs[1:])[0]
        for at, what in ((3, "owner padding"), (60, "tail padding")):
            bad = bytearray(good)
            bad[at] = 1
            with self.subTest(what):
                self.refuses(self.volume(runs, records=[bytes(bad)])[0], "extent record padding")
        bad = bytearray(good)
        bad[63] = 1
        with self.subTest("reserved byte"), self.assertRaises(v.Corrupt):
            v.read_tree(self.volume(runs, records=[bytes(bad)])[0])
        # A record with no run after a full one, and a zero-length run that
        # is not all zero: both leave the file's blocks as they are.
        with self.subTest("no runs"):
            self.refuses(self.volume(runs, extra=[self.record(0, [])])[0], "extent record")
        with self.subTest("a zero run that is not all zero"):
            self.refuses(self.volume(runs[:2], records=[self.record(0, [(14, 1), (40, 0)])])[0],
                         "extent record")

    def test_a_record_must_continue_a_file(self):
        directory = bytearray(v.ENTRY)
        directory[:1] = b"d"
        struct.pack_into("<Q", directory, 40, 1)
        directory[62] = 1
        cases = {
            "owner out of range": [self.record(200, [(40, 1)])],
            "owner is a record": [self.record(1, [(40, 1)])],
            "owner is a directory": [bytes(directory), self.record(3, [(40, 1)])],
        }
        for what, extra in cases.items():
            with self.subTest(what):
                self.refuses(self.volume(self.RUNS, extra=extra)[0], "extent record owner")
        with self.subTest("owner is a free slot"):
            self.refuses(self.volume(self.RUNS, extra=[bytes(v.ENTRY), self.record(3, [(40, 1)]),
                                                       self.file("x", 0, 0, 0, zlib.crc32(b""))])[0],
                         "extent record owner")
        # A file whose entry holds no run has no blocks, whatever its size
        # says, and no records: the kernel refuses both.
        for size in (0, BLOCK):
            with self.subTest("owner has no run", size=size):
                self.refuses(self.volume([], size=size, records=[self.record(0, [(40, 1)])])[0],
                             "extent record owner")
        self.refuses(self.volume([], size=BLOCK)[0], "extent")
        self.refuses(self.volume([], first=7)[0], "extent")

    def test_a_record_may_stand_before_its_file(self):
        # The kernel finds a file's records by owner index, wherever they
        # are in the directory; their order among themselves is the order
        # of the runs.
        runs = self.RUNS
        records = self.records(1, runs[1:])
        disk, want = self.volume(runs, before=records[:1], records=records[1:])
        self.assertEqual(v.read_tree(disk)[2], {"split": want})
        swapped, _ = self.volume(runs, before=records[1:], records=records[:1])
        self.refuses(swapped, "extent records")

    def test_the_older_and_narrow_readers(self):
        disk, want = self.volume(self.RUNS)
        self.assertEqual(v.read_tree(disk, narrow=True)[2], {"split": want})
        with self.assertRaises(v.Corrupt):
            v.read_tree(disk, older=True)
        self.refuses(self.volume(self.RUNS, tree=False)[0],
                     "directories or extent records without the TREE bit")
        with self.assertRaises(v.Corrupt):
            v.read_tree(self.volume(self.RUNS, tree=False)[0], older=True)

    def test_records_are_full_but_the_last_and_at_most_five(self):
        runs = self.RUNS
        short_first = [self.record(0, runs[1:3]), self.record(0, runs[3:])]
        self.refuses(self.volume(runs, records=short_first)[0], "extent records")
        # Sixteen runs is the most (one in the entry, five records of
        # three); a seventeenth needs a sixth record.
        runs = [(10 + 2 * k, 1) for k in range(1 + v.MAX_RECORDS * v.RUNS_PER_RECORD)]
        disk, want = self.volume(runs)
        self.assertEqual(v.read_tree(disk)[2], {"split": want})
        runs.append((10 + 2 * len(runs), 1))
        self.refuses(self.volume(runs)[0], "extent records")

    def test_runs_must_add_up_stay_inside_and_not_overlap(self):
        # A size one block short of the runs, the checksum still of what
        # that size covers.
        self.refuses(self.volume(self.RUNS, size=9 * BLOCK)[0], "extent")
        cases = {
            "overlaps the file's first run": self.RUNS[:-1] + [(11, 1)],
            "overlaps the directory": self.RUNS[:-1] + [(2, 1)],
        }
        for what, runs in cases.items():
            with self.subTest(what):
                self.refuses(self.volume(runs)[0], "overlap")
        # Another file holding block 30, the last run of the split file.
        other = bytearray(BLOCK * v.BLOCKS)
        other[10 * BLOCK:200 * BLOCK] = self.volume(self.RUNS)[0][10 * BLOCK:200 * BLOCK]
        piece = bytes(other[30 * BLOCK:31 * BLOCK])
        neighbour = self.file("other", BLOCK, 30, 1, zlib.crc32(piece))
        with self.subTest("overlaps another file's run"):
            self.refuses(self.volume(self.RUNS, extra=[neighbour])[0], "overlap")
        cases = {
            "in the other superblock slot": self.RUNS[:-1] + [(1, 1)],
            "past the volume": self.RUNS[:-1] + [(v.VOLUME_BLOCKS, 1)],
        }
        for what, runs in cases.items():
            with self.subTest(what):
                self.refuses(self.volume(runs)[0], "extent")

    def test_the_contents_checksum_covers_every_run(self):
        self.refuses(self.volume(self.RUNS, flip=30 * BLOCK)[0], "contents checksum")


class SplitSession(unittest.TestCase):
    """The split session's checks (ADR-0238) against real WolfFS: the
    host stand-in `wolffs_split_host.rs` runs the session's changes with
    the kernel's own `wolffs.rs` on an image file, as the kernel does on
    the NVMe namespace, and prints the same lines."""

    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory(prefix="wolffs-split-")
        cls.host = Path(cls.tmp.name) / "host"
        source = Path(__file__).with_name("wolffs_split_host.rs")
        # WolfFS is built as the WolfFS smoke builds it, as the library the
        # stand-in uses.
        wolffs = Path(__file__).parent.parent / "kernel" / "src" / "wolffs.rs"
        library = Path(cls.tmp.name) / "libwolffs.rlib"
        # The model holds what a file may be named.
        subprocess.run(["rustc", "--edition=2024", "-O", "--crate-type", "lib", "--crate-name", "wolfos_model",
                        str(wolffs.parents[2] / "model" / "src" / "lib.rs"), "-o", str(Path(cls.tmp.name) / "libwolfos_model.rlib")],
                       check=True)
        subprocess.run(["rustc", "--edition=2024", "-O", "--crate-type", "lib", "--crate-name", "wolffs",
                        "--cfg", 'feature="nvme-wolffs-smoke"', "--cfg", "wolffs_writer", "-L", cls.tmp.name, "--extern", "wolfos_model",
                        str(wolffs), "-o", str(library)],
                       check=True)
        subprocess.run(["rustc", "--edition=2024", "-O", "-L", cls.tmp.name, "--extern", f"wolffs={library}", str(source),
                        "-o", str(cls.host)],
                       check=True)

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    def boot(self, image: bytes, number: int, plan) -> tuple[bytes, bytes, str]:
        """(before, after, output) of one split boot."""
        before = bytearray(image)
        before[v.SPLIT_VOLUME_BLOCKS * BLOCK:] = v.plan_block(number, *plan)
        path = Path(self.tmp.name) / "split.img"
        path.write_bytes(before)
        done = subprocess.run([str(self.host), str(path)], capture_output=True, text=True, check=True)
        return bytes(before), path.read_bytes(), done.stdout

    def session(self, plans=None):
        """Every boot of the session, each checked: [(before, after, output, generation)]."""
        image, generation, boots = bytes(BLOCK * v.SPLIT_DISK_BLOCKS), 0, []
        for number, plan in zip(v.SPLIT_BOOTS, plans or v.SPLIT_PLANS):
            before, image, output = self.boot(image, number, plan)
            generation_before = generation
            generation, _ = v.check_boot(number, plan, output, generation, before, image)
            boots.append((before, image, output, generation_before))
        return boots

    def test_the_session_ends_with_the_split_file_in_runs(self):
        boots = self.session()
        _, after, output, _ = boots[-1]
        generation, slot, files, _, dirs, tree = v.read_tree(after)
        self.assertEqual(files, v.split_state(v.SPLIT_CHANGES))
        self.assertEqual(dirs, set())
        self.assertTrue(tree)
        self.assertEqual(v.split_records(after, slot), 1)
        self.assertIn(" records=1\n", output)
        # The plans cut where they say: a landed seal, the split file's
        # seal, and its superblock once the volume is sealed.
        self.assertIn("change=9 write=1 ", boots[0][2])
        self.assertIn("change=35 write=5 ", boots[1][2])
        self.assertIn("change=35 write=8 ", boots[2][2])

    def test_other_cuts_are_predicted_too(self):
        # Cuts the default plans do not make: a data block and a directory
        # block (garbage), nothing written, and a seal that lands.
        plan_sets = [
            [(9, 0, "nothing"), (9, 3, "whole"), (35, 0, "garbage"), (0, 0, "nothing")],
            [(1, 1, "garbage"), (35, 7, "first_half"), (0, 0, "nothing"), (0, 0, "nothing")],
        ]
        for plans in plan_sets:
            with self.subTest(plans=plans):
                boots = self.session(plans)
                self.assertIn("result=io", "".join(output for _, _, output, _ in boots))
                _, after, _, _ = boots[-1]
                _, slot, files, _, _, _ = v.read_tree(after)
                self.assertEqual(files, v.split_state(v.SPLIT_CHANGES))
                self.assertEqual(v.split_records(after, slot), 1)

    def test_wrong_lines_are_caught(self):
        boots = self.session()
        cases = [
            (3, "records=1", "records=2"),
            (3, "done=35", "done=34"),
            (0, "held_generation=9", "held_generation=10"),
            (1, "result=remount", "result=io"),
            (2, " reads=", " reads=1"),
            (2, " writes=9 ", " writes=10 "),
            (0, "volume_blocks=31", "volume_blocks=2047"),
            (1, "verify_bad=0", "verify_bad=1"),
        ]
        for index, old, new in cases:
            before, after, output, generation = boots[index]
            self.assertIn(old, output)
            number, plan = v.SPLIT_BOOTS[index], v.SPLIT_PLANS[index]
            with self.subTest(old), self.assertRaises(v.Corrupt):
                v.check_boot(number, plan, output.replace(old, new, 1), generation, before, after)

    def test_a_disk_without_the_record_or_out_of_step_is_caught(self):
        boots = self.session()
        before, after, output, generation = boots[-1]
        number, plan = v.SPLIT_BOOTS[-1], v.SPLIT_PLANS[-1]
        with mock.patch.object(v, "split_records", return_value=0), \
                self.assertRaisesRegex(v.Corrupt, "no extent record"):
            v.check_boot(number, plan, output, generation, before, after)
        # The disk left as it was: the generation is not the predicted one.
        with self.assertRaises(v.Corrupt):
            v.check_boot(number, plan, output, generation, before, before)
        # A first boot on a disk that was not blank.
        first_before, first_after, first_output, _ = boots[0]
        with self.assertRaisesRegex(v.Corrupt, "not blank"):
            v.check_boot(v.SPLIT_BOOTS[0], v.SPLIT_PLANS[0], first_output, 0, after, first_after)

    def test_the_kernel_the_stand_in_and_the_validator_agree_on_the_session(self):
        root = Path(__file__).resolve().parent.parent
        kernel = (root / "kernel/src/nvme_wolffs_smoke.rs").read_text()
        host = Path(__file__).with_name("wolffs_split_host.rs").read_text()
        for text in (kernel, host):
            for line in (f"const SPLIT_FIRST_BOOT: u32 = {v.SPLIT_FIRST_BOOT};",
                         f"const SPLIT_FILES: usize = {v.SPLIT_FILES};",
                         "const SPLIT_REMOVES: usize = SPLIT_FILES / 2;",
                         f"const SPLIT_SMALL: usize = {v.SPLIT_SMALL};",
                         "const SPLIT_LEN: usize = 5 * 512 - 3;",
                         "const SPLIT_CHANGES: usize = SPLIT_FILES + SPLIT_REMOVES + 1;",
                         "const MAX_FILE: usize = 2560;",
                         f"const SPLIT_SEED: u8 = {v.SPLIT_SEED};"):
                with self.subTest(line):
                    self.assertIn(line, text)
        # The same contents everywhere: the kernel's pattern, the stand-in's
        # and the validator's.
        self.assertIn("(index as u8).wrapping_mul(31).wrapping_add(seed)", kernel)
        self.assertIn("(i as u8).wrapping_mul(31).wrapping_add(seed)", host)
        self.assertEqual(v.pattern(300, 7), bytes((i * 31 + 7) & 0xFF for i in range(300)))
        self.assertEqual(v.SPLIT_CHANGES, v.SPLIT_FILES + v.SPLIT_REMOVES + 1)
        self.assertEqual(v.SPLIT_LEN, 5 * 512 - 3)
        self.assertEqual(v.SPLIT_REMOVES, v.SPLIT_FILES // 2)
        self.assertEqual(v.SPLIT_BOOTS[0], len(v.PLANS) + 1)
        self.assertIn("split: u32_at(block, 24) == 4", kernel)
        self.assertEqual(struct.unpack_from("<I", v.plan_block(15, 0, 0, "nothing"), 24)[0], 4)

    def test_split_state_and_slots(self):
        self.assertEqual(v.split_state(0), {})
        self.assertEqual(len(v.split_state(v.SPLIT_FILES)), v.SPLIT_FILES)
        self.assertEqual(sorted(v.split_state(v.SPLIT_FILES + v.SPLIT_REMOVES)),
                         [f"f{i:02d}" for i in range(0, v.SPLIT_FILES, 2)])
        slots, occupied = v.split_slots(v.SPLIT_CHANGES)
        self.assertEqual(slots["split"], 1)
        self.assertEqual(max(occupied), 22)
        for done in (0, 9, 30, v.SPLIT_CHANGES):
            self.assertEqual(v.split_done(v.split_state(done), set()), done)
        with self.assertRaises(v.Corrupt):
            v.split_done({"f01": v.pattern(v.SPLIT_SMALL, 1)}, set())


if __name__ == "__main__":
    unittest.main()
