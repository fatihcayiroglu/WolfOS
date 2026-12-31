"""Exact desktop VFS ls evidence must follow the built-in archive manifest."""
import unittest

from qemu_desktop_vfs_smoke import PROGRAM_SOURCE, apps_ls_calls, builtin_programs


def manifest(names, count=None):
    if count is None:
        count = len(names)
    return (f"pub static PROGRAMS: [(&str, &str); {count}] = [\n"
            + "".join(f'    ("{name}", "description"),\n' for name in names)
            + "];\n")


class ArchiveListingEvidenceTests(unittest.TestCase):
    def test_audio_app_addition_changes_exact_count(self):
        names = ["hello", "fault", "count", "spin", "reader", "note", "paint",
                 "heap", "pingd", "ping", "cinfo", "ls", "plot", "rinfo",
                 "board", "peek", "cube", "simd", "gallery"]
        self.assertEqual(apps_ls_calls(builtin_programs(manifest(names))), 258)
        self.assertEqual(apps_ls_calls(builtin_programs(manifest(names + ["audiocheck"]))), 275)
        # The live source oracle follows future manifest changes rather
        # than accepting arbitrary syscall counts from QEMU.
        actual = builtin_programs(PROGRAM_SOURCE.read_text())
        self.assertTrue({"hello", "ls", "audiocheck"}.issubset(actual))
        self.assertGreater(apps_ls_calls(actual), 0)

    def test_whole_entry_pagination_and_empty_terminator(self):
        # 32 filenames of 32 bytes + their newlines need two LIST pages
        # (31 * 33 fits in 1024); each row prints 35 bytes.
        names = [f"{i:028d}" for i in range(32)]
        self.assertEqual(apps_ls_calls(names), 14 + 32 * 35 + 20 + 2 + 1 + 1 + 1)
        # Exactly 1024 bytes fill one LIST page, not two.
        exact = [f"{i:027d}" for i in range(32)]
        self.assertEqual(apps_ls_calls(exact), 14 + 32 * 34 + 20 + 1 + 1 + 1 + 1)
        # Entry 33 spills to a second page.
        self.assertEqual(apps_ls_calls(exact + ["z" * 27]), 14 + 33 * 34 + 20 + 2 + 1 + 1 + 1)

    def test_manifest_parser_fails_closed(self):
        for bad in ("", manifest([]), manifest(["ls"], 2), manifest(["ls", "ls"]),
                    manifest(["../ls"]), manifest(["x" * 29]),
                    manifest(["ls"]) + manifest(["hello"]),
                    manifest(["ls"]).replace('("ls", "description")', "OTHER")):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                builtin_programs(bad)


if __name__ == "__main__":
    unittest.main()
