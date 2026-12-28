"""Evidence tests for the persistent disk smoke (ADR-0342)."""
import unittest

from qemu_desktop_disk_smoke import DISK_BYTES, FOUND, NETWORK_OFF, check_first, check_image, check_second

HELLO = ("WOLFOS_APP_EXIT name=hello pid=1 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=35 ticks=0 "
         "frames_freed=7 pmm_no_leak=1")
READY = ("WOLFOS_DESKTOP_READY width=800 height=600 at=112,84 terminal=100,116 monitor=587,52 settings=320,185 "
         "keyboard=ps2-irq1 pointer=ps2-irq12 layout=us focus=terminal")


def first():
    return [
        FOUND, "WOLFOS_DISK_NOT_MOUNTED reason=Fs(NotFormatted)",
        "WOLFOS_DESKTOP_FILES volume=wolffs storage=ram generation=8 files=4 free_kib=4092",
        "WOLFOS_DESKTOP_COMMAND name=layout_us", "WOLFOS_DESKTOP_FILES_CHANGED files=5 generation_advanced=1",
        "WOLFOS_DESKTOP_COMMAND name=net", "WOLFOS_DESKTOP_FILES_CHANGED files=6 generation_advanced=1",
        "WOLFOS_DESKTOP_COMMAND name=disk_format", "WOLFOS_DESKTOP_STORAGE storage=disk formatted=1",
        "WOLFOS_DESKTOP_FILES_CHANGED files=1 generation_advanced=0",
        "WOLFOS_DESKTOP_COMMAND name=layout_us", "WOLFOS_DESKTOP_FILES_CHANGED files=2 generation_advanced=1",
        "WOLFOS_DESKTOP_COMMAND name=install", "WOLFOS_DESKTOP_FILES_CHANGED files=3 generation_advanced=1",
        "WOLFOS_DESKTOP_COMMAND name=echo", "WOLFOS_DESKTOP_FILES_CHANGED files=4 generation_advanced=1",
        "WOLFOS_DESKTOP_COMMAND name=poweroff",
    ]


def second():
    return [
        FOUND, NETWORK_OFF, "WOLFOS_DESKTOP_FILES volume=wolffs storage=disk generation=7 files=4 free_kib=8000", READY,
        "WOLFOS_APP_FILE path=apps/hello.elf bytes=12560", "WOLFOS_APP_SPAWN name=hello pid=1 frames=7",
        "WOLFOS_DESKTOP_COMMAND name=run", HELLO, "WOLFOS_DESKTOP_COMMAND name=poweroff",
    ]


class DiskSmokeEvidenceTests(unittest.TestCase):
    def test_first_boot(self):
        self.assertIn("formatted on request", check_first(first()))
        rows = first()
        for n in (0, 1, 2, 3, 5, 7, 8, 15):
            with self.assertRaises(ValueError, msg=rows[n]):
                check_first(rows[:n] + rows[n + 1:])
        # Formatting before anyone asked fails.
        early = first()
        early.insert(1, "WOLFOS_DESKTOP_STORAGE storage=disk formatted=1")
        with self.assertRaises(ValueError):
            check_first(early)
        mounted = [r.replace("storage=ram", "storage=disk") for r in first()]
        with self.assertRaises(ValueError):
            check_first(mounted)

    def test_image(self):
        image = bytearray(DISK_BYTES)
        image[1000:1004] = b"WOLF"
        image[50000:50005] = b"kept\n"
        image[60000:60004] = b"\x7fELF"
        self.assertIn("superblock", check_image(bytes(image)))
        for start, size in ((1000, 4), (50000, 5), (60000, 4)):
            bad = bytearray(image)
            bad[start:start + size] = bytes(size)
            with self.assertRaises(ValueError):
                check_image(bytes(bad))
        with self.assertRaises(ValueError):
            check_image(bytes(image[:-512]))

    def test_second_boot(self):
        self.assertIn("ran to exit 0", check_second(second()))
        for old, new in (("storage=disk", "storage=ram"), ("files=4", "files=3"), ("network=off", "network=on"), ("layout=us", "layout=tr-q"),
                         ("exit=0", "exit=1"), ("pmm_no_leak=1", "pmm_no_leak=0"), ("apps/hello.elf", "hello.elf")):
            rows = [r.replace(old, new) for r in second()]
            with self.assertRaises(ValueError, msg=new):
                check_second(rows)
        with self.assertRaises(ValueError):
            check_second(second() + ["WOLFOS_DISK_NOT_MOUNTED reason=Fs(Io)"])


if __name__ == "__main__":
    unittest.main()
