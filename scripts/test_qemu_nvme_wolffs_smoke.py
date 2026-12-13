"""Host tests for the WolfFS NVMe power-cut validator.

A small Python model of the kernel side (WolfFS's allocation and commit
order, the plan and the cut) produces the disk image and the serial lines
each boot would, so the validator's predictions and checks can be tested
without QEMU, including that it refuses a kernel that gets them wrong.
"""
import struct
import unittest
import zlib

import qemu_nvme_wolffs_smoke as v

BLOCK = v.BLOCK


class PowerCut(Exception):
    pass


class Kernel:
    """The nvme-wolffs-smoke kernel's behaviour, block for block."""

    def __init__(self, disk: bytearray, *, same_slot=False, no_tear_read=False):
        self.disk = disk
        self.reads = self.writes = self.flushes = 0
        self.armed = None
        self.change_writes = 0
        self.off = False
        self.torn = None
        self.same_slot = same_slot
        self.no_tear_read = no_tear_read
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
                gen, _, _, _, directory, _, _ = struct.unpack_from("<QIIQQII", raw, 8)
                if best is None or gen > best[0]:
                    best = (gen, slot, directory)
        if best is None:
            return None
        gen, slot, directory = best
        raw = self.rd(directory)
        entries = []
        for at in range(0, BLOCK, 64):
            e = raw[at:at + 64]
            if not any(e):
                entries.append(None)
                continue
            size, first, n, crc = struct.unpack_from("<QQQI", e, 32)
            entries.append((e[:32].rstrip(b"\0").decode(), size, first, n, crc))
        self.vol = {"gen": gen, "slot": slot, "dir": directory, "entries": entries}
        return self.vol

    def format(self):
        self.wr(2, bytes(BLOCK))
        self.wr(1, bytes(BLOCK))
        self.fl()
        self.wr(0, self.superblock(1, 2, zlib.crc32(bytes(BLOCK)), 0))
        self.fl()

    @staticmethod
    def superblock(gen, directory, dir_crc, files):
        head = v.MAGIC + struct.pack("<QIIQQII", gen, BLOCK, 0, v.VOLUME_BLOCKS, directory, dir_crc, files)
        return head + struct.pack("<I", zlib.crc32(head)) + bytes(BLOCK - 52)

    def free(self, first, count):
        vol = self.vol
        if first < 2 or first + count > v.VOLUME_BLOCKS or first <= vol["dir"] < first + count:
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

    def commit(self, entries, block):
        raw = b"".join(
            bytes(64) if e is None else
            e[0].encode().ljust(32, b"\0") + struct.pack("<QQQI", e[1], e[2], e[3], e[4]) + bytes(4)
            for e in entries)
        try:
            self.wr(block, raw)
            self.fl()
        except PowerCut:
            return "io"
        slot = self.vol["slot"] if self.same_slot else 1 - self.vol["slot"]
        try:
            self.wr(slot, self.superblock(self.vol["gen"] + 1, block, zlib.crc32(raw),
                                          sum(e is not None for e in entries)))
            self.fl()
        except PowerCut:
            return "remount"
        self.vol = {"gen": self.vol["gen"] + 1, "slot": slot, "dir": block, "entries": entries}
        return None

    def change(self, number):
        name, length, seed = v.CHANGES[number - 1]
        self.change_writes = 0
        entries = list(self.vol["entries"])
        index = next((i for i, e in enumerate(entries) if e and e[0] == name), None)
        if length is None:
            entries[index] = None
            return self.commit(entries, self.allocate(1))
        if index is None:
            index = entries.index(None)
        data = v.pattern(length, seed)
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

    def check_files(self):
        for e in self.vol["entries"]:
            if e:
                for b in range(e[2], e[2] + e[3]):
                    self.rd(b)
        files = [e for e in self.vol["entries"] if e]
        return len(files), sum(e[1] for e in files)

    def boot(self, number, plan):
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
        self.lines.append(f"WOLFOS_WOLFFS_MOUNT boot={number} generation={mounted} formatted={formatted} files={files} bytes={size} contents_ok=1")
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
        self.assertEqual(generation, 8)
        self.assertEqual(summaries[0], "boot 1: generation 1 -> 3, 2 files on disk")
        self.assertEqual(summaries[3], "boot 4: generation 3 -> 4, 2 files on disk")
        self.assertEqual(summaries[4], "boot 5: generation 4 -> 6, 2 files on disk")
        self.assertEqual(summaries[5], "boot 6: generation 6 -> 8, 3 files on disk")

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


if __name__ == "__main__":
    unittest.main()
