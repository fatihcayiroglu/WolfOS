import unittest

from qemu_desktop_install_smoke import check, keys, started

FILES = "WOLFOS_DESKTOP_FILES volume=wolffs storage=%s generation=4 files=2 free_kib=100"
GOOD = [
    "WOLFOS_SYSTEM_DISK active=b previous=1 started_from=b trial=0 gave_up=0",
    FILES % "disk",
    "WOLFOS_DESKTOP_COMMAND name=disk_rollback",
    "WOLFOS_DESKTOP_COMMAND name=poweroff",
]


class InstallSmokeTest(unittest.TestCase):
    def test_a_start_is_judged_by_its_slot_files_and_commands(self):
        want = (["disk_rollback", "poweroff"], ("b", "1", "b", "0", "0"), 2)
        check(GOOD, *want)
        for wrong in (
            GOOD[1:],
            GOOD + GOOD[:1],
            [GOOD[0].replace("from=b", "from=a"), *GOOD[1:]],
            [GOOD[0].replace("trial=0", "trial=1"), *GOOD[1:]],
            [GOOD[0], FILES % "ram", *GOOD[2:]],
            [GOOD[0], GOOD[1].replace("files=2", "files=3"), *GOOD[2:]],
            [*GOOD[:2], GOOD[2] + "_refused", GOOD[3]],
            GOOD[:3],
            ["WOLFOS_KERNEL_PANIC", *GOOD],
        ):
            with self.assertRaises(ValueError):
                check(wrong, *want)

    def test_every_start_of_wolfstart_is_counted(self):
        row = "WOLFOS_START slot=b trial=1 keys=0 asked=active refused=None"
        want = ("b", "1", "0", "active", "None")
        started([row, "other", row], want, want)
        for rows in ([], [row], [row] * 3, [row, row.replace("trial=1", "trial=0")]):
            with self.assertRaises(ValueError):
                started(rows, want, want)

    def test_a_first_start_has_no_system_disk(self):
        rows = [FILES % "ram", GOOD[3]]
        check(rows, ["poweroff"], None, None)
        with self.assertRaises(ValueError):
            check([GOOD[0], *rows], ["poweroff"], None, None)

    def test_text_becomes_keys(self):
        self.assertEqual(keys("a > b.c"), ["a", "spc", "shift-dot", "spc", "b", "dot", "c", "ret"])


if __name__ == "__main__":
    unittest.main()
