import hashlib
import io
import struct
import subprocess
import sys
import tempfile
from pathlib import Path
import unittest
import zlib

import qemu_nvme_boot_volume_smoke as smoke
import wolf_recovery_export as receiver
import wolf_recovery_parts as parts
import wolf_recovery_catalog as catalog


def good_output() -> str:
    a = hashlib.sha256(smoke.image(7, smoke.A_LEN)).hexdigest()
    b = hashlib.sha256(smoke.image(8, smoke.B_LEN)).hexdigest()
    return "\n".join([
        "WOLFOS_BOOT_START",
        "WOLFOS_NVME_BEGIN bdf=00:03.0 vendor=0x1b36 device=0x0010 bar0=0xfebd0000 bus_master_was_on=0",
        f"WOLFOS_BOOT_VOLUME_LAYOUT block_bytes=512 blocks={smoke.BLOCKS} record=40-41 a=64-1023 b=1024-1983 data={smoke.DATA[0]}-{smoke.DATA[1]}",
        "WOLFOS_BOOT_VOLUME_RECORD generation=2 active=b floor=7 loaded_from=1 a=good:0:7 b=pending:3:8",
        f"WOLFOS_BOOT_VOLUME_SLOT slot=a len=100000 sha256={a} manifest_version=7 key_id=1",
        f"WOLFOS_BOOT_VOLUME_SLOT slot=b len=200000 sha256={b} manifest_version=8 key_id=1",
        "WOLFOS_BOOT_VOLUME_OK decision=recovery refusals=image_rejected,image_rejected unread=0 "
        f"trusted_keys=0 writes=0 reads={smoke.expected_reads()}",
        *(f"WOLFOS_RECOVERY_SAY {line}" for line in smoke.RECOVERY_WORDS),
        f"WOLFOS_RECOVERY_SAY_END lines={len(smoke.RECOVERY_WORDS)}",
        *(f"{kind} {text}" for kind, text in smoke.expected_transcript()),
        f"WOLFOS_RECOVERY_DATA reads={smoke.expected_data_reads()} writes_refused=0 "
        "volume_writes_refused=0",
        "WOLFOS_BOOT_OK",
        "",
    ])


class DiskTests(unittest.TestCase):
    def setUp(self):
        self.disk = smoke.make_disk()

    def block(self, lba: int) -> bytes:
        return self.disk[lba * smoke.BLOCK:(lba + 1) * smoke.BLOCK]

    def test_both_gpt_headers_and_arrays_carry_valid_crcs(self):
        self.assertEqual(len(self.disk), smoke.DISK_BYTES)
        self.assertEqual(self.disk[510:512], b"\x55\xaa")
        self.assertEqual(self.disk[446 + 4], 0xEE)
        for at in (1, smoke.BLOCKS - 1):
            header = bytearray(self.block(at)[:92])
            self.assertEqual(header[:8], b"EFI PART")
            stored = struct.unpack_from("<I", header, 16)[0]
            header[16:20] = bytes(4)
            self.assertEqual(zlib.crc32(bytes(header)), stored)
            self.assertEqual(struct.unpack_from("<Q", header, 24)[0], at)
            entries_lba, count, size, crc = struct.unpack_from("<QIII", header, 72)
            array = self.disk[entries_lba * smoke.BLOCK:entries_lba * smoke.BLOCK + count * size]
            self.assertEqual(zlib.crc32(array), crc)
            self.assertLess(entries_lba + len(array) // smoke.BLOCK - 1, smoke.BLOCKS)

    def test_partitions_are_the_wolfos_types_inside_the_usable_range(self):
        array = self.disk[2 * smoke.BLOCK:2 * smoke.BLOCK + 4 * 128]
        types = [array[i * 128:i * 128 + 16] for i in range(4)]
        self.assertEqual(
            types, [smoke.RECORD_TYPE, smoke.SLOT_A_TYPE, smoke.SLOT_B_TYPE, smoke.DATA_TYPE]
        )
        # Mixed-endian on disk, as boot_volume::guid stores it.
        self.assertEqual(smoke.SLOT_A_TYPE.hex(), "701e3c5a2d9b614f8e471d0c6a2b9f31")
        self.assertEqual(smoke.DATA_TYPE.hex(), "701e3c5a2d9b614f8e471d0c6a2b9f33")
        extents = (smoke.RECORD, smoke.SLOT_A, smoke.SLOT_B, smoke.DATA)
        for index, (first, last) in enumerate(extents):
            for other_first, other_last in extents[index + 1:]:
                self.assertTrue(last < other_first or other_last < first)
        for first, last in extents:
            self.assertGreaterEqual(first, smoke.FIRST_USABLE)
            self.assertLessEqual(last, smoke.LAST_USABLE)

    def test_record_copies_decode_with_their_crc(self):
        for lba, generation in ((40, 0), (41, 2)):
            copy = self.block(lba)[:128]
            self.assertEqual(copy[:4], b"WBSR")
            self.assertEqual(struct.unpack_from("<I", copy, 8)[0], generation)
            self.assertEqual(zlib.crc32(copy[:124]), struct.unpack_from("<I", copy, 124)[0])

    def test_slot_headers_hold_the_manifest_and_no_signature(self):
        for (first, _), version, length in (
            (smoke.SLOT_A, 7, smoke.A_LEN), (smoke.SLOT_B, 8, smoke.B_LEN)
        ):
            head = self.block(first)
            data = self.disk[(first + 1) * smoke.BLOCK:(first + 1) * smoke.BLOCK + length]
            self.assertEqual(head[:8], b"WSIS\x01\x00\x00\x00")
            self.assertEqual(head[8:65], smoke.manifest(version, data))
            self.assertEqual(head[65:], bytes(smoke.BLOCK - 65))
            self.assertEqual(hashlib.sha256(data).digest(), head[29:61])

    def test_the_data_partition_holds_the_wolffs_volume_the_wolffs_validator_reads(self):
        import qemu_nvme_wolffs_smoke as wolffs
        first, last = smoke.DATA
        volume = self.disk[first * smoke.BLOCK:(last + 1) * smoke.BLOCK]
        generation, slot, files, _ = wolffs.read_volume(volume)
        self.assertEqual((generation, slot), (smoke.WOLFFS_GENERATION, 1))
        self.assertEqual(files, dict(smoke.DATA_FILES))
        # Hide the newest superblock to independently decode the older
        # directory using the existing WolfFS validator.
        prior = bytearray(volume)
        prior[smoke.BLOCK:2 * smoke.BLOCK] = bytes(smoke.BLOCK)
        old_gen, old_slot, old_files, _ = wolffs.read_volume(bytes(prior))
        self.assertEqual((old_gen, old_slot), (smoke.PREVIOUS_GENERATION, 0))
        self.assertEqual(old_files, dict(smoke.PREVIOUS_FILES))
        self.assertNotIn("backup.tar", old_files)
        self.assertEqual(old_files[smoke.EXACT_PATH], smoke.EXACT_TEXT)
        self.assertEqual(len(smoke.EXACT_PATH), 263)
        self.assertGreater(len(smoke.EXACT_EXPORT_COMMAND), 500)
        _, _, _, _, directories, tree = wolffs.read_tree(volume)
        self.assertTrue(tree)
        self.assertEqual(directories, {"/".join(smoke.DIRECTORIES[:i]) for i in range(1, 8)})
        # One file to show, one that is not text, one too large to show.
        self.assertTrue(all(0x20 <= b <= 0x7e or b == 0x0a for b in smoke.NOTE))
        self.assertGreater(max(map(len, smoke.NOTE_LINES)), smoke.SHOW_WIDTH)
        self.assertFalse(all(0x20 <= b <= 0x7e for b in smoke.PHOTO))
        self.assertGreater(len(smoke.BACKUP), smoke.SHOW_MAX)

    def test_data_reads_count_four_per_mount_and_the_shown_files(self):
        # Both superblocks + two directory blocks for each of 18 valid
        # data commands. Payload reads: ordinary shows (3), current check
        # (13), previous check (3), current export (20), previous exports
        # (4), deepest exact show (1). Malformed path reads nothing.
        self.assertEqual(-(-len(smoke.BACKUP) // smoke.BLOCK), 10)
        archive_blocks = -(-len(smoke.ARCHIVE) // smoke.BLOCK)
        self.assertEqual(archive_blocks, 137)
        # New: archive checked once per generation, four mounts
        # (oversize ordinary export plus three part commands), and its
        # payload read just once across two successful parts.
        self.assertEqual(smoke.expected_data_reads(),
                         18 * 4 + 3 + 13 + 3 + 20 + 4 + 1 + 3 * archive_blocks + 4 * 4
                         + 7 * 4 + 1 + archive_blocks + 6 * 4 + 1)

    def test_expected_reads_count_the_gpt_record_and_whole_images_twice(self):
        self.assertEqual(smoke.expected_reads(), 2 * ((2 + 32) + 2 + (1 + 196) + (1 + 391)))


class EvidenceTests(unittest.TestCase):
    def test_good_output_passes(self):
        self.assertIsNone(smoke.check_evidence(good_output()))

    def replaced(self, old: str, new: str) -> str:
        text = good_output()
        self.assertIn(old, text)
        return text.replace(old, new, 1)

    def test_every_measured_value_must_match(self):
        for old, new in (
            ("len=100000", "len=99999"),
            ("sha256=41a1", "sha256=41a2"),
            ("manifest_version=8", "manifest_version=9"),
            ("key_id=1\nWOLFOS_BOOT_VOLUME_SLOT", "key_id=2\nWOLFOS_BOOT_VOLUME_SLOT"),
            ("a=64-1023", "a=64-1022"),
            (f"blocks={smoke.BLOCKS}", "blocks=4096"),
            ("generation=2", "generation=0"),
            ("loaded_from=1", "loaded_from=0"),
            ("b=pending:3:8", "b=pending:2:8"),
            (f"reads={smoke.expected_reads()}", f"reads={smoke.expected_reads() - 1}"),
        ):
            with self.subTest(old=old):
                self.assertIsNotNone(smoke.check_evidence(self.replaced(old, new)))

    def test_any_boot_write_key_or_unread_slot_fails(self):
        for old, new in (
            ("decision=recovery refusals=image_rejected,image_rejected",
             "decision=boot slot=b"),
            ("refusals=image_rejected,image_rejected", "refusals=image_rejected,empty"),
            ("writes=0", "writes=1"),
            ("trusted_keys=0", "trusted_keys=1"),
            ("unread=0", "unread=1"),
        ):
            with self.subTest(old=old):
                self.assertIsNotNone(smoke.check_evidence(self.replaced(old, new)))

    def test_a_read_error_line_in_place_of_a_measurement_fails(self):
        text = good_output().split("\n")
        text[5] = "WOLFOS_BOOT_VOLUME_SLOT slot=b read_error=io"
        self.assertIsNotNone(smoke.check_evidence("\n".join(text)))

    def test_order_duplicates_and_failure_markers(self):
        lines = good_output().split("\n")
        swapped = lines[:]
        swapped[2], swapped[3] = swapped[3], swapped[2]
        self.assertIsNotNone(smoke.check_evidence("\n".join(swapped)))
        self.assertIsNotNone(smoke.check_evidence(good_output().replace("WOLFOS_BOOT_OK", "")))
        self.assertIsNotNone(smoke.check_evidence(good_output() + lines[6] + "\n"))
        self.assertIsNotNone(smoke.check_evidence(good_output() + "WOLFOS_NVME_ERROR reason=x\n"))
        self.assertIsNotNone(
            smoke.check_evidence(good_output().replace("vendor=0x1b36", "vendor=0x8086"))
        )

    def test_recovery_must_say_exactly_the_expected_words(self):
        for old, new in (
            ("System slot B is not signed", "System slot B is signed"),
            ("WOLFOS_RECOVERY_SAY Type help to see what you can do.\n", ""),
            ("WOLFOS_RECOVERY_SAY This build has no trusted system image keys, "
             "so no system image can start.\n", ""),
            ("SAY_END lines=5", "SAY_END lines=4"),
            ("WOLFOS_RECOVERY_SAY_END lines=5\n", ""),
            ("WOLFOS_RECOVERY_SAY WolfOS", "WOLFOS_RECOVERY_SAY_ERROR reason=explain\nWOLFOS_RECOVERY_SAY WolfOS"),
        ):
            with self.subTest(old=old):
                self.assertIsNotNone(smoke.check_evidence(self.replaced(old, new)))

    def test_recovery_words_come_after_the_decision_and_in_order(self):
        lines = good_output().split("\n")
        say = [i for i, line in enumerate(lines) if line.startswith("WOLFOS_RECOVERY_SAY ")]
        swapped = lines[:]
        swapped[say[1]], swapped[say[2]] = swapped[say[2]], swapped[say[1]]
        self.assertIsNotNone(smoke.check_evidence("\n".join(swapped)))
        early = lines[:]
        moved = early.pop(say[0])
        early.insert(2, moved)
        self.assertIsNotNone(smoke.check_evidence("\n".join(early)))
        self.assertIsNotNone(smoke.check_evidence(good_output() + lines[say[0]] + "\n"))

    def test_the_console_script_and_its_transcript_agree(self):
        script = smoke.CONSOLE_INPUT
        self.assertIn(b"\x08", script)
        self.assertTrue(any(byte > 0x7f for byte in script))
        self.assertEqual(script.count(b"\r\n"), 2)
        want = smoke.expected_transcript()
        self.assertEqual(want[0], ("WOLFOS_RECOVERY_CONSOLE_READY", "input=COM1"))
        self.assertEqual(want[-1], ("WOLFOS_RECOVERY_ACT", "act=power_off"))
        self.assertEqual(sum(kind == "WOLFOS_RECOVERY_ACT" for kind, _ in want), 1)
        self.assertEqual(sum(kind == "WOLFOS_RECOVERY_IN" for kind, _ in want), 48)

    def test_every_console_answer_must_match(self):
        for old, new in (
            ("WOLFOS_RECOVERY_IN status\n", "WOLFOS_RECOVERY_IN statuzs\n"),
            ("WOLFOS_RECOVERY_IN POWER  OFF\nWOLFOS_RECOVERY_OUT Type power off again to confirm.",
             "WOLFOS_RECOVERY_IN POWER  OFF\nWOLFOS_RECOVERY_ACT act=power_off"),
            ("WOLFOS_RECOVERY_IN too_long=1", "WOLFOS_RECOVERY_IN xxxxxxxxxx"),
            ("act=power_off", "act=reboot"),
            ("WOLFOS_RECOVERY_OUT_END lines=4", "WOLFOS_RECOVERY_OUT_END lines=3"),
            ("WOLFOS_RECOVERY_OUT power off turn the machine off (type it twice)\n", ""),
            ("WOLFOS_RECOVERY_IN not_ascii=1\n", ""),
            ("WOLFOS_RECOVERY_CONSOLE_READY input=COM1\n", ""),
            ("WOLFOS_RECOVERY_ACT act=power_off\n",
             "WOLFOS_RECOVERY_CONSOLE_ERROR reason=input_timeout\n"),
            ("WOLFOS_RECOVERY_OUT " + smoke.FILES_ANSWER[-1], "WOLFOS_RECOVERY_OUT wrong file count"),
            ("WOLFOS_RECOVERY_OUT  all times please ok\n", ""),
            ("Wi-Fi: home-5g", "Wi-Fi: home-6g"),
            ("photo.png is not plain text", "photo.png is plain text"),
            ("There is no file named diary.txt.", "This disk has no WolfOS data partition."),
            ("all match their checksums.",
             "1 damaged or unreadable. Recovery changed nothing."),
            ("WOLFOS_RECOVERY_IN check\n", ""),
            ("WOLFOS_RECOVERY_OUT check     check every file against its checksum\n", ""),
        ):
            with self.subTest(old=old):
                self.assertIsNotNone(smoke.check_evidence(self.replaced(old, new)))

    def test_previous_generation_transcript_is_indispensable(self):
        for old, new in (
            ("WOLFOS_RECOVERY_OUT " + smoke.PREVIOUS_NOTICE + "\n", ""),
            (f"WOLFOS_RECOVERY_OUT Previous volume generation {smoke.PREVIOUS_GENERATION} (read-only).",
             f"WOLFOS_RECOVERY_OUT Previous volume generation {smoke.WOLFFS_GENERATION} (read-only)."),
            ("WOLFOS_RECOVERY_OUT There is no file named backup.tar.",
             "WOLFOS_RECOVERY_OUT There is no file named diary.txt."),
            ("WOLFOS_RECOVERY_OUT " + smoke.PREVIOUS_USAGE,
             "WOLFOS_RECOVERY_ACT act=reboot"),
        ):
            with self.subTest(old=old):
                self.assertIsNotNone(smoke.check_evidence(self.replaced(old, new)))

    def test_exact_path_transcript_is_indispensable(self):
        for old, new in (
            ("WOLFOS_RECOVERY_IN " + smoke.EXACT_SHOW_COMMAND, "WOLFOS_RECOVERY_IN show wrong"),
            ("WOLFOS_RECOVERY_OUT " + smoke.EXACT_SHOW[-1], "WOLFOS_RECOVERY_OUT wrong name"),
            ("WOLFOS_RECOVERY_OUT " + smoke.EXACT_QUOTED, "WOLFOS_RECOVERY_OUT wrong path"),
            ("WOLFOS_RECOVERY_OUT " + smoke.BAD_PATH[0], "WOLFOS_RECOVERY_OUT accepted bad path"),
        ):
            with self.subTest(old=old):
                self.assertIsNotNone(smoke.check_evidence(self.replaced(old, new)))

    def test_inspection_transcript_is_indispensable(self):
        for old, new in (
            ("Contents not read; metadata only.", "Contents match committed CRC32 (read-only)."),
            ("Contents match committed CRC32 (read-only).", "Contents damaged."),
            ("Export parts: 2 (64 KiB", "Export parts: 3 (64 KiB"),
            (f"Generation {smoke.WOLFFS_GENERATION} (current): {len(smoke.ARCHIVE)} bytes",
             f"Generation {smoke.PREVIOUS_GENERATION} (previous): {len(smoke.ARCHIVE)} bytes"),
        ):
            with self.subTest(old=old):
                self.assertIsNotNone(smoke.check_evidence(self.replaced(old, new)))

    def test_catalog_transcript_is_indispensable(self):
        for old, new in (
            ("WOLF_CATALOG_BEGIN view=current", "WOLF_CATALOG_BEGIN view=previous"),
            (f"WOLF_CATALOG_FILE path={smoke.EXACT_PATH.encode('ascii').hex()}", "WOLF_CATALOG_FILE path=78"),
            (f"WOLF_CATALOG_END generation={smoke.WOLFFS_GENERATION} files=6", "WOLF_CATALOG_END generation=13 files=5"),
        ):
            with self.subTest(old=old):
                self.assertIsNotNone(smoke.check_evidence(self.replaced(old, new)))

    def test_part_transcript_requires_all_read_only_evidence(self):
        for old, new in (
            ("WOLF_PART_BEGIN view=previous", "WOLF_PART_BEGIN view=current"),
            ("WOLF_PART_DATA offset=65536 ", "WOLF_PART_DATA offset=65537 "),
            ("WOLF_PART_END part=1", "WOLF_PART_ABORT part=1"),
        ):
            with self.subTest(old=old):
                self.assertIsNotNone(smoke.check_evidence(self.replaced(old, new)))

    def test_export_transcript_is_indispensable(self):
        for old, new in (
            ("WOLF_EXPORT_DATA offset=32 ", "WOLF_EXPORT_DATA offset=33 "),
            ("WOLF_EXPORT_BEGIN view=current", "WOLF_EXPORT_BEGIN view=previous"),
            (f"WOLF_EXPORT_END generation={smoke.WOLFFS_GENERATION}", f"WOLF_EXPORT_ABORT generation={smoke.WOLFFS_GENERATION}"),
        ):
            with self.subTest(old=old):
                self.assertIsNotNone(smoke.check_evidence(self.replaced(old, new)))

    def test_data_reads_and_refused_writes_must_match(self):
        line = (f"WOLFOS_RECOVERY_DATA reads={smoke.expected_data_reads()} writes_refused=0 "
                "volume_writes_refused=0\n")
        for new in (
            "",
            line.replace(f"reads={smoke.expected_data_reads()} ",
                         f"reads={smoke.expected_data_reads() - 1} "),
            line.replace("writes_refused=0 ", "writes_refused=1 "),
            line.replace("volume_writes_refused=0", "volume_writes_refused=1"),
            line + line,
        ):
            with self.subTest(new=new):
                self.assertIsNotNone(smoke.check_evidence(self.replaced(line, new)))
        early = good_output().replace(line, "").replace(
            "WOLFOS_RECOVERY_CONSOLE_READY", line + "WOLFOS_RECOVERY_CONSOLE_READY")
        self.assertIsNotNone(smoke.check_evidence(early))
        changed = good_output().replace(f"data=1984-{smoke.DATA[1]}", f"data=1984-{smoke.DATA[1] - 1}")
        self.assertIsNotNone(smoke.check_evidence(changed))
        missing = good_output().replace(f" data=1984-{smoke.DATA[1]}", " data=none")
        self.assertIsNotNone(smoke.check_evidence(missing))

    def test_a_second_act_or_console_lines_after_boot_ok_fail(self):
        self.assertIsNotNone(
            smoke.check_evidence(good_output() + "WOLFOS_RECOVERY_ACT act=power_off\n")
        )
        moved = good_output().replace("WOLFOS_BOOT_OK\n", "")
        moved = moved.replace("WOLFOS_RECOVERY_CONSOLE_READY", "WOLFOS_BOOT_OK\nWOLFOS_RECOVERY_CONSOLE_READY")
        self.assertIsNotNone(smoke.check_evidence(moved))


    def test_pump_keeps_every_byte_the_serial_stream_yields(self):
        data = b"WOLFOS_BOOT_START\r\n" + bytes(range(256)) * 40
        received = bytearray()
        smoke.pump(io.BytesIO(data), received)
        self.assertEqual(bytes(received), data)




class ExportReceiverTests(unittest.TestCase):
    def test_round_trip_binary_empty_and_limit(self):
        for view, generation in (("current", 4), ("previous", 3)):
            for payload in (b"", smoke.PHOTO, smoke.BACKUP, bytes(range(256)) * 256):
                frame = smoke.export_lines(view, generation, payload)
                for prefix in ("", receiver.PREFIX):
                    meta, data = receiver.decode_export(["console before", *(prefix + line for line in frame), "console after"])
                    self.assertEqual((meta.view, meta.generation, meta.size, meta.crc),
                                     (view, generation, len(payload), zlib.crc32(payload)))
                    self.assertEqual(data, payload)

    def test_invalid_frames_are_rejected(self):
        begin, first, second, end = smoke.export_lines("current", 4, bytes(range(64)))
        for frame in (
            (), (begin,), (first, end), (begin, first, end),
            (begin, second, first, end), (begin, first, first, end),
            (begin, first, second, end, begin), (begin, begin, first, second, end),
            (begin, first, "WOLF_EXPORT_ABORT discard all provisional bytes"),
            (begin.replace("size=64", "size=65537"), first, second, end),
            (begin.replace("generation=4", "generation=0"), first, second, end),
            (begin, first.replace("offset=0", "offset=1"), second, end),
            (begin, first[:-2], second, end),
            (begin, first[:-1] + "z", second, end),
            (begin, first[:-2] + "ff", second, end),
            (begin, first, second, end.replace("generation=4", "generation=3")),
            (begin, first, "unexpected", second, end),
        ):
            with self.subTest(frame=frame):
                with self.assertRaises(ValueError):
                    receiver.decode_export(frame)

    def test_save_only_valid_complete_export_and_never_overwrite(self):
        with tempfile.TemporaryDirectory() as tmp:
            log = Path(tmp) / "serial.txt"
            file = Path(tmp) / "recovered.bin"
            lines = smoke.export_lines("previous", 3, smoke.PHOTO)
            log.write_text("\n".join(lines[:-1]), encoding="ascii")
            with self.assertRaises(ValueError):
                receiver.save_export(log, file)
            self.assertFalse(file.exists())
            log.write_text("\n".join(lines), encoding="ascii")
            receiver.save_export(log, file)
            self.assertEqual(file.read_bytes(), smoke.PHOTO)
            with self.assertRaises(FileExistsError):
                receiver.save_export(log, file)
            self.assertEqual(file.read_bytes(), smoke.PHOTO)


class PartReceiverTests(unittest.TestCase):
    def series(self, data=smoke.ARCHIVE, view="previous", generation=12, path="archive.bin"):
        return [line for index in range(parts.part_count(len(data)))
                for line in smoke.part_lines(view, generation, path, data, index)]

    def test_complete_smoke_output_reconstructs_exact_archive(self):
        sink = io.BytesIO()
        info = parts.receive_parts(smoke.captured_parts(good_output(), (smoke.ARCHIVE_FIRST, smoke.ARCHIVE_SECOND)), sink)
        self.assertEqual(sink.getvalue(), smoke.ARCHIVE)
        self.assertEqual((info.path, info.view, info.generation),
                         (b"archive.bin", "previous", smoke.PREVIOUS_GENERATION))

    def test_split_identity_corruption_and_order_refused(self):
        data = smoke.ARCHIVE
        first = list(smoke.part_lines("previous", 12, "archive.bin", data, 0))
        second = list(smoke.part_lines("previous", 12, "archive.bin", data, 1))
        changed = bytearray(data)
        changed[-1] ^= 1
        # Even a valid recomputed part CRC cannot hide a different whole CRC.
        corrupt = list(smoke.part_lines("previous", 12, "archive.bin", bytes(changed), 1))
        corrupt[0] = second[0]
        variants = [
            first, second, second + first, first + first + second,
            first + second[:-1], first + second + second,
            first + [second[0].replace("generation=12", "generation=13"), *second[1:]],
            first + [second[0], "WOLF_PART_PATH hex=6f74686572", *second[2:]],
            first + [second[0].replace("offset=65536", "offset=65537"), *second[1:]],
            first + [second[0], second[1], second[2][:-2] + "ff", *second[3:]],
            first + corrupt,
            first + ["WOLF_PART_ABORT discard all provisional bytes"],
            first + [second[0], "WOLF_PART_PATH hex=2f", *second[2:]],
        ]
        for index, frame in enumerate(variants):
            with self.subTest(index=index), self.assertRaises(ValueError):
                parts.receive_parts(frame, io.BytesIO())

    def test_atomic_save_and_no_clobber(self):
        with tempfile.TemporaryDirectory() as tmp:
            log, file = Path(tmp) / "serial.log", Path(tmp) / "recovered.bin"
            frame = self.series()
            log.write_text("\n".join(frame[:-1]), encoding="ascii")
            with self.assertRaises(ValueError):
                parts.save_parts(log, file)
            self.assertFalse(file.exists())
            self.assertEqual(list(Path(tmp).glob(".wolf-part-*")), [])
            log.write_text("\n".join(frame), encoding="ascii")
            parts.save_parts(log, file)
            self.assertEqual(file.read_bytes(), smoke.ARCHIVE)
            with self.assertRaises(FileExistsError):
                parts.save_parts(log, file)
            self.assertEqual(file.read_bytes(), smoke.ARCHIVE)
            self.assertEqual(list(Path(tmp).glob(".wolf-part-*")), [])


class PartResumeTests(unittest.TestCase):
    def setUp(self):
        self.first = list(smoke.part_lines("previous", 12, "archive.bin", smoke.ARCHIVE, 0))
        self.second = list(smoke.part_lines("previous", 12, "archive.bin", smoke.ARCHIVE, 1))

    @staticmethod
    def capture(lines):
        return io.StringIO("\n".join(lines) + "\n")

    def test_torn_capture_and_retry_publish_from_two_logs(self):
        with tempfile.TemporaryDirectory() as tmp:
            first_log = Path(tmp) / "first.log"
            retry = Path(tmp) / "retry.log"
            output = Path(tmp) / "recovered.bin"
            # Cut during a hex-data line, without a newline.
            first_log.write_text("\n".join(self.first + self.second[:4]) + "\n" +
                                 self.second[4][:37], encoding="ascii")
            retry.write_text("\n".join(self.second) + "\n", encoding="ascii")
            progress = parts.inspect_parts([first_log])
            self.assertEqual((progress.accepted, progress.next_index, progress.discarded, progress.complete),
                             (65536, 1, 1, False))
            self.assertEqual(progress.next_command(), smoke.ARCHIVE_SECOND)
            self.assertFalse(output.exists())
            with self.assertRaises(ValueError):
                parts.save_resumed_parts([first_log], output)
            self.assertFalse(output.exists())
            self.assertEqual(list(Path(tmp).glob(".wolf-part-*")), [])
            result = parts.save_resumed_parts([first_log, retry], output)
            self.assertEqual(result, progress.identity)
            self.assertEqual(output.read_bytes(), smoke.ARCHIVE)
            self.assertTrue(parts.inspect_parts([first_log, retry]).complete)
            with self.assertRaises(FileExistsError):
                parts.save_resumed_parts([first_log, retry], output)
            self.assertEqual(output.read_bytes(), smoke.ARCHIVE)
            self.assertEqual(list(Path(tmp).glob(".wolf-part-*")), [])

    def test_abort_discards_only_uncompleted_bytes_same_capture(self):
        sink = io.BytesIO()
        state = parts.PartAssembler(sink)
        state.consume(self.capture(self.first[:3] + [parts.ABORT] + self.first), resume=True)
        self.assertEqual(sink.getvalue(), smoke.ARCHIVE[:65536])
        self.assertEqual(state.progress().discarded, 1)
        state.consume(self.capture(self.second), resume=True)
        self.assertEqual(state.finish().path, b"archive.bin")
        self.assertEqual(sink.getvalue(), smoke.ARCHIVE)

    def test_abort_and_torn_path_pin_even_before_first_complete_part(self):
        for aborted in (True, False):
            with self.subTest(aborted=aborted):
                state = parts.PartAssembler(io.BytesIO())
                capture = (self.capture(self.first[:2] + [parts.ABORT]) if aborted
                           else self.capture(self.first[:2]))
                state.consume(capture, resume=True)
                self.assertEqual(state.progress().accepted, 0)
                self.assertEqual(state.progress().next_index, 0)
                other = list(smoke.part_lines("previous", 12, "other.bin", smoke.ARCHIVE, 0))
                with self.assertRaises(ValueError):
                    state.consume(self.capture(other), resume=True)

    def test_header_only_cut_pins_metadata_before_path(self):
        state = parts.PartAssembler(io.BytesIO())
        state.consume(self.capture(self.first[:1]), resume=True)
        self.assertIsNone(state.progress().identity)
        self.assertIsNone(state.progress().next_command())
        changed = list(smoke.part_lines("current", 12, "archive.bin", smoke.ARCHIVE, 0))
        with self.assertRaises(ValueError):
            state.consume(self.capture(changed), resume=True)

    def test_retry_never_ignores_complete_bad_frames_or_duplicate_parts(self):
        broken_crc = self.second[-1][:-8] + "00000000"
        bad_offset = self.second[2].replace("offset=65536", "offset=65537")
        variants = (
            self.capture(self.second[:2] + [bad_offset]),
            self.capture(self.second[:-1] + [broken_crc]),
            self.capture(self.second[:2] + ["WOLF_PART_DATA invalid"]),
            self.capture(self.first),  # already completed
            self.capture([parts.ABORT]),  # no frame to discard
        )
        for index, log in enumerate(variants):
            with self.subTest(index=index):
                state = parts.PartAssembler(io.BytesIO())
                state.consume(self.capture(self.first), resume=True)
                with self.assertRaises(ValueError):
                    state.consume(log, resume=True)

    def test_every_marker_may_be_cut_even_if_truncated_text_looks_valid(self):
        data = bytes(range(33))
        frame = list(smoke.part_lines("current", 12, ' a"b ', data, 0))
        for index, line in enumerate(frame):
            for count in (1, len(line) - 1, len(line)):
                with self.subTest(marker=index, count=count):
                    sink = io.BytesIO()
                    state = parts.PartAssembler(sink)
                    prefix = "".join(item + "\n" for item in frame[:index])
                    state.consume(io.StringIO(prefix + line[:count]), resume=True)
                    self.assertEqual(state.progress().accepted, 0)
                    self.assertEqual(sink.getvalue(), b"")
                    self.assertFalse(state.progress().complete)
                    state.consume(self.capture(frame), resume=True)
                    self.assertEqual(state.finish().path, b' a"b ')
                    self.assertEqual(sink.getvalue(), data)

    def test_resume_checks_committed_crc_even_when_retry_part_has_valid_crc(self):
        damaged = bytearray(smoke.ARCHIVE)
        damaged[-1] ^= 1
        # Keep the original committed whole-file identity but use a valid
        # observed CRC for the damaged part, as a corrupt disk could do.
        corrupt = list(smoke.part_lines("previous", 12, "archive.bin", bytes(damaged), 1))
        corrupt[0] = self.second[0]
        sink = io.BytesIO()
        state = parts.PartAssembler(sink)
        state.consume(self.capture(self.first), resume=True)
        with self.assertRaisesRegex(ValueError, "committed CRC32"):
            state.consume(self.capture(corrupt), resume=True)
        self.assertEqual(sink.getvalue(), smoke.ARCHIVE[:65536])
        with self.assertRaises(ValueError):
            state.finish()

    def test_extra_part_marker_after_complete_file_is_refused(self):
        state = parts.PartAssembler(io.BytesIO())
        state.consume(self.capture(self.first + self.second), resume=True)
        self.assertTrue(state.progress().complete)
        with self.assertRaisesRegex(ValueError, "extra part marker"):
            state.consume(io.StringIO("WOLF_PART_BEGIN view=previous"), resume=True)
        with self.assertRaises(ValueError):
            state.finish()

    def test_failed_assembler_cannot_be_reused_or_published(self):
        state = parts.PartAssembler(io.BytesIO())
        state.consume(self.capture(self.first), resume=True)
        with self.assertRaises(ValueError):
            state.consume(self.capture(self.first), resume=True)
        with self.assertRaises(ValueError):
            state.consume(self.capture(self.second), resume=True)
        with self.assertRaises(ValueError):
            state.finish()

    def test_torn_marker_is_only_allowed_at_physical_eof(self):
        state = parts.PartAssembler(io.BytesIO())
        state.consume(self.capture(self.first), resume=True)
        with self.assertRaises(ValueError):
            state.consume([line + "\n" for line in self.second[:2]] +
                          ["WOLF_PART_DATA off", self.second[2] + "\n"], resume=True)

    def test_cli_inspect_and_resume(self):
        with tempfile.TemporaryDirectory() as tmp:
            first, retry, output = (Path(tmp) / name for name in ("first.log", "retry.log", "out.bin"))
            first.write_text("\n".join(self.first + self.second[:3]), encoding="ascii")
            retry.write_text("\n".join(self.second) + "\n", encoding="ascii")
            command = [sys.executable, str(Path(parts.__file__).resolve()), str(first)]
            info = subprocess.run(command + ["--inspect"], capture_output=True, text=True)
            self.assertEqual(info.returncode, 0, info.stderr)
            self.assertIn("Next command: " + smoke.ARCHIVE_SECOND, info.stdout)
            self.assertFalse(output.exists())
            saved = subprocess.run(command + [str(output), "--resume", "--log", str(retry)],
                                   capture_output=True, text=True)
            self.assertEqual(saved.returncode, 0, saved.stderr)
            self.assertEqual(output.read_bytes(), smoke.ARCHIVE)





class CatalogTests(unittest.TestCase):
    @staticmethod
    def lines(view="current", generation=13, rows=smoke.DATA_FILES):
        return [line + "\n" for line in smoke.catalog_lines(view, generation, rows)]

    def test_current_and_previous_catalog_and_comparison(self):
        now = catalog.read_catalog(self.lines())
        old = catalog.read_catalog(self.lines("previous", 12, smoke.PREVIOUS_FILES))
        self.assertEqual(now.get(smoke.EXACT_PATH).crc, zlib.crc32(smoke.EXACT_TEXT))
        self.assertEqual(now.get("archive.bin").part_count, 2)
        changes = {d.path: d.kind for d in catalog.compare(old, now)}
        self.assertEqual(changes[b"backup.tar"], "added")
        self.assertEqual(changes[b"archive.bin"], "unchanged")
        other = catalog.read_catalog(self.lines("previous", 12, (("notes.txt", b"old"), ("gone", b"x"))))
        changes = {d.path: d.kind for d in catalog.compare(other, now)}
        self.assertEqual(changes[b"notes.txt"], "changed")
        self.assertEqual(changes[b"gone"], "removed")
        with self.assertRaises(ValueError):
            catalog.compare(now, old)

    def test_a_full_volume_is_a_whole_catalog(self):
        # As many files as a WolfFS volume holds (ADR-0440).
        self.assertEqual(catalog.MAX_FILES, 1024)
        full = catalog.read_catalog(self.lines(rows=tuple((str(i), b"") for i in range(1024))))
        self.assertEqual(len(full.records), 1024)

    def test_catalog_is_exact_and_empty_is_supported(self):
        empty = catalog.read_catalog(self.lines(rows=()))
        self.assertEqual(empty.records, ())
        data = catalog.read_catalog(self.lines(rows=(("empty", b""), ("a /b", bytes(65537)))))
        self.assertEqual(catalog.command(data, "empty"), 'export-pinned 13 0 00000000 0 "empty"')
        self.assertEqual(catalog.command(data, "a /b", 1), f'export-pinned 13 65537 {zlib.crc32(bytes(65537)):08x} 1 "a /b"')
        for path, i in (("empty", 1), ("a /b", 2), ("a /b", -1), ("a/b", 0)):
            with self.subTest(path=path, part=i), self.assertRaises(ValueError):
                catalog.command(data, path, i)
        old = catalog.read_catalog(self.lines("previous", 12, smoke.PREVIOUS_FILES))
        self.assertEqual(catalog.command(old, smoke.EXACT_PATH), smoke.pin_command("previous", 12, smoke.EXACT_PATH, smoke.EXACT_TEXT, 0))

    def test_partial_duplicate_corrupt_and_conflicting_metadata_refused(self):
        good = self.lines()
        invalid = [
            good[:-1], good + good, good[:-1] + [good[-1].rstrip()],
            good[:1] + ["unexpected data\n"] + good[1:],
            good[:2] + good[1:], [good[0].replace("generation=13", "generation=14"), *good[1:]],
            [good[0], good[1].replace("size=", "size=9"), *good[2:]],
            good[:-1] + ["WOLF_CATALOG_ABORT discard incomplete metadata\n"],
            self.lines(rows=(("x", b"1"), ("x", b"2"))),
            self.lines(rows=(("x", b"1"), ("x/y", b"2"))),
            self.lines(rows=tuple((str(i), b"") for i in range(catalog.MAX_FILES + 1))),
            self.lines(rows=(("a//b", b"1"),)),
        ]
        for n, lines in enumerate(invalid):
            with self.subTest(case=n), self.assertRaises(ValueError):
                catalog.read_catalog(lines)

    def test_qemu_catalog_transcript_and_part_recovery_match(self):
        old = catalog.read_catalog(self.lines("previous", 12, smoke.PREVIOUS_FILES))
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            first, second = root / "first.log", root / "second.log"
            for n, file in enumerate((first, second)):
                file.write_text("\n".join(smoke.part_lines("previous", 12, "archive.bin", smoke.ARCHIVE, n)) + "\n", encoding="ascii")
            logs = [first, second]
            self.assertEqual(catalog.verify_capture(old, "archive.bin", logs), old.identity("archive.bin"))
            output = root / "archive"
            catalog.recover(old, "archive.bin", logs, output)
            self.assertEqual(output.read_bytes(), smoke.ARCHIVE)
            with self.assertRaises(FileExistsError):
                catalog.recover(old, "archive.bin", logs, output)
            with self.assertRaises(ValueError):
                catalog.recover(old, "photo.png", logs, root / "wrong")
            now = catalog.read_catalog(self.lines())
            with self.assertRaises(ValueError):
                catalog.recover(now, "archive.bin", logs, root / "wrong-generation")
            self.assertFalse((root / "wrong").exists())
            self.assertFalse((root / "wrong-generation").exists())
            self.assertFalse(list(root.glob(".wolf-part-*")))

    def test_empty_recovery_is_exclusive_and_checks_exact_identity(self):
        info = catalog.read_catalog(self.lines(rows=(("empty", b""), ("other", b""))))
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "serial"
            out = Path(directory) / "output"
            good = smoke.part_lines("current", 13, "empty", b"", 0)
            invalid = (
                smoke.export_lines("current", 13, b""),  # ordinary export lacks path
                smoke.part_lines("current", 12, "empty", b"", 0),
                smoke.part_lines("previous", 13, "empty", b"", 0),
                smoke.part_lines("current", 13, "other", b"", 0),
                good[:-1], good + good,
                (good[0].replace("crc=00000000", "crc=00000001"), *good[1:]),
                (good[0].replace("length=0", "length=1"), *good[1:]),
                (good[0], good[1], "WOLF_PART_DATA offset=0 hex=00", good[2]),
            )
            for bad in invalid:
                with self.subTest(frame=bad):
                    log.write_text("\n".join(bad) + "\n", encoding="ascii")
                    with self.assertRaises(ValueError):
                        catalog.recover(info, "empty", [log], out)
                    self.assertFalse(out.exists())
                    self.assertFalse(list(Path(directory).glob(".wolf-part-*")))
            log.write_text("\n".join(good) + "\n", encoding="ascii")
            self.assertEqual(catalog.verify_capture(info, "empty", [log]), info.identity("empty"))
            self.assertEqual(catalog.recover(info, "empty", [log], out), info.identity("empty"))
            self.assertEqual(out.read_bytes(), b"")
            with self.assertRaises(FileExistsError):
                catalog.recover(info, "empty", [log], out)

    def test_empty_part_requires_end_and_can_resume_after_a_cut(self):
        frame = smoke.part_lines("previous", 12, "empty", b"", 0)
        expected = parts.Identity("previous", 12, 0, 0, b"empty")
        for broken in (frame[:1], frame[:2], (*frame[:2], parts.ABORT)):
            state = parts.PartAssembler(io.BytesIO(), expected)
            state.consume(io.StringIO("\n".join(broken) + "\n"), resume=True)
            self.assertFalse(state.progress().complete)
            with self.assertRaises(ValueError):
                state.finish()
            state.consume(io.StringIO("\n".join(frame) + "\n"), resume=True)
            self.assertEqual(state.finish(), expected)
            self.assertTrue(state.progress().complete)
            self.assertEqual(state.progress().next_index, 1)
        state = parts.PartAssembler(io.BytesIO(), expected)
        state.consume(io.StringIO("\n".join(frame)), resume=True)
        self.assertFalse(state.progress().complete)
        self.assertEqual(state.progress().next_command(), 'previous export-pinned 12 0 00000000 0 "empty"')

    def test_catalog_resume_can_plan_before_any_path_or_payload_arrives(self):
        now = catalog.read_catalog(self.lines(rows=(("empty", b""), ("archive.bin", smoke.ARCHIVE))))
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            log = root / "serial.log"
            empty = smoke.part_lines("current", 13, "empty", b"", 0)
            log.write_text(empty[0][:30], encoding="ascii")
            progress, command = catalog.resume_plan(now, "empty", [log])
            self.assertIsNone(progress.identity)
            self.assertFalse(progress.complete)
            self.assertEqual(command, 'export-pinned 13 0 00000000 0 "empty"')
            log.write_text("\n".join(empty) + "\n", encoding="ascii")
            progress, command = catalog.resume_plan(now, "empty", [log])
            self.assertTrue(progress.complete)
            self.assertIsNone(command)
            first = smoke.part_lines("current", 13, "archive.bin", smoke.ARCHIVE, 0)
            second = smoke.part_lines("current", 13, "archive.bin", smoke.ARCHIVE, 1)
            log.write_text("\n".join(first + second[:2]) + "\n", encoding="ascii")
            progress, command = catalog.resume_plan(now, "archive.bin", [log])
            self.assertEqual(progress.accepted, parts.PART_BYTES)
            self.assertEqual(progress.discarded, 1)
            self.assertEqual(command, smoke.pin_command("current", 13, "archive.bin", smoke.ARCHIVE, 1))
            self.assertEqual(list(root.iterdir()), [log])
            with self.assertRaises(ValueError):
                catalog.resume_plan(now, "empty", [log])

    def test_pinned_receiver_refuses_before_staging_any_payload(self):
        data = smoke.PHOTO
        expected = parts.Identity("current", 13, len(data), zlib.crc32(data), b"photo.png")
        for view, generation, path, contents in (
                ("previous", 13, "photo.png", data),
                ("current", 12, "photo.png", data),
                ("current", 13, "different", data),
                ("current", 13, "photo.png", data + b"x"),
                ("current", 13, "photo.png", bytes(len(data)))):
            sink = io.BytesIO()
            state = parts.PartAssembler(sink, expected)
            frame = smoke.part_lines(view, generation, path, contents, 0)
            with self.assertRaisesRegex(ValueError, "identity differs"):
                state.consume([line + "\n" for line in frame], resume=True)
            self.assertEqual(sink.getvalue(), b"")

    def test_live_fixture_pinned_commands_require_exact_outputs(self):
        # Evidence validator must refuse missing identity, a changed pin refusal,
        # swapped path or any data attached to a zero-byte frame.
        good = good_output()
        self.assertIsNone(smoke.check_evidence(good))
        for old, new in (
                (smoke.PIN_CHANGED, "WOLF_PART_BEGIN view=current"),
                ("WOLF_PART_PATH hex=656d7074792e747874", "WOLF_PART_PATH hex=6f74686572"),
                ("WOLF_PART_END part=0 end=0 crc=00000000", "WOLF_PART_END part=0 end=1 crc=00000000"),
                ("WOLFOS_RECOVERY_IN " + smoke.EXACT_PIN, "WOLFOS_RECOVERY_IN export-part 0 wrong")):
            self.assertIn(old, good)
            self.assertIsNotNone(smoke.check_evidence(good.replace(old, new, 1)))


if __name__ == "__main__":
    unittest.main()
