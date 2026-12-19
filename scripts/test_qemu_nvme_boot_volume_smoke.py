import hashlib
import io
import struct
import tempfile
from pathlib import Path
import unittest
import zlib

import qemu_nvme_boot_volume_smoke as smoke
import wolf_recovery_export as receiver


def good_output() -> str:
    a = hashlib.sha256(smoke.image(7, smoke.A_LEN)).hexdigest()
    b = hashlib.sha256(smoke.image(8, smoke.B_LEN)).hexdigest()
    return "\n".join([
        "WOLFOS_BOOT_START",
        "WOLFOS_NVME_BEGIN bdf=00:03.0 vendor=0x1b36 device=0x0010 bar0=0xfebd0000 bus_master_was_on=0",
        "WOLFOS_BOOT_VOLUME_LAYOUT block_bytes=512 blocks=2048 record=40-41 a=64-1023 b=1024-1983 data=1984-2014",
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
        self.assertEqual(smoke.expected_data_reads(), 18 * 4 + 3 + 13 + 3 + 20 + 4 + 1)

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
            ("blocks=2048", "blocks=4096"),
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
        self.assertEqual(sum(kind == "WOLFOS_RECOVERY_IN" for kind, _ in want), 28)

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
        changed = good_output().replace("data=1984-2014", "data=1984-2013")
        self.assertIsNotNone(smoke.check_evidence(changed))
        missing = good_output().replace(" data=1984-2014", " data=none")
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


if __name__ == "__main__":
    unittest.main()
