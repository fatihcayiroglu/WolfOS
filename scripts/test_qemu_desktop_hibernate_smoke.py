import tempfile
import unittest
from pathlib import Path

import desktop_look as look
from qemu_desktop_hibernate_smoke import MAGIC, check_back, check_gone, check_void, headers, read_key

ATTACHED = ("WOLFOS_DEVICE_ATTACHED name=nvme bdf=00:02.0 sid=0x0010 domain=1 iova_base=0x4000000000 mapped=8 read_only=2 "
            "write_only=5 read_write=1 isolation=111111 permits=1")
GONE = """WOLFOS_SLEEPING state=disk pci=6 processors_stopped=1 vector=0x76000 trampoline_bytes=115
WOLFOS_HIBERNATED frames=300 stored=200 passphrase=0
"""
BACK = """WOLFOS_DEVICE_CLOSED name=nvme domain=1 mappings_revoked=8 detached=1 bus_master_left=0
WOLFOS_LEAP frames=300 tables=6 code=89
WOLFOS_AWAKE pci_restored=6/6 pm_restored=1 pm1_status=0x0001
WOLFOS_WOKEN by_button=0 processors_lost=0
""" + ATTACHED + """
WOLFOS_DESKTOP_AWAKE slept=1 programs=1 screens=1 keyboard=1 mouse=1 disk_same=1
"""
VOID = """WOLFOS_HIBERNATION_VOID reason=damaged
WOLFOS_DESKTOP_READY width=1280
"""


class Hibernate(unittest.TestCase):
    def test_whole_evidence_passes(self):
        self.assertEqual(check_gone(GONE, 2), 300)
        self.assertIsNone(check_back(BACK, 300, 1, ("nvme",)))
        self.assertIsNone(check_void(VOID, "damaged"))

    def test_anything_missing_or_other_fails(self):
        for old, new in (("processors_stopped=1", "processors_stopped=0"), ("stored=200", "stored=0"), ("stored=200", "stored=300"),
                         ("WOLFOS_HIBERNATED", "WOLFOS_HIBERNATION_ERROR\nWOLFOS_HIBERNATED"), ("state=disk", "state=s3")):
            self.assertIsInstance(check_gone(GONE.replace(old, new), 2), str, new)
        for old, new in (("frames=300", "frames=299"), ("=6/6", "=5/6"), ("processors_lost=0", "processors_lost=1"),
                         ("slept=1", "slept=0"), ("programs=1", "programs=0"), ("disk_same=1", "disk_same=0"),
                         ("CLOSED name=nvme", "CLOSED name=hda"), (ATTACHED + "\n", ""),
                         ("WOLFOS_LEAP", "WOLFOS_DESKTOP_READY \nWOLFOS_LEAP"), ("WOLFOS_LEAP", "WOLFOS_DEVICE_LEFT_OUT \nWOLFOS_LEAP")):
            self.assertIsNotNone(check_back(BACK.replace(old, new), 300, 1, ("nvme",)), new)
        self.assertIsNotNone(check_void(VOID, "files_changed"))
        self.assertIsNotNone(check_void(VOID + "WOLFOS_LEAP\n", "damaged"))
        self.assertIsNotNone(check_void(VOID.splitlines()[0], "damaged"))

    def test_a_state_begins_at_a_block(self):
        with tempfile.TemporaryDirectory() as folder:
            image = Path(folder) / "disk.img"
            image.write_bytes(b"x" * 100 + MAGIC + bytes(1024 - 116) + MAGIC + bytes(496))
            self.assertEqual(headers(image), [1024])

    def test_the_recovery_key_is_read_off_the_screen(self):
        def screen(*lines):
            rows = [bytearray(bytes(look.NIGHT["surface"]) * 1280) for _ in range(800)]
            for n, line in enumerate(look.lines(416, 250, list(lines))):
                for y in range(37):
                    rows[380 + 37 * n + y][432 * 3:848 * 3] = line[y * 416 * 3:(y + 1) * 416 * 3]
            return b"P6\n1280 800\n255\n" + b"".join(rows)

        groups = [f"{11 * n:06}" for n in (1, 9090, 12345, 0, 0xFFFF, 7, 4321, 33333 // 2)]
        lines = " ".join(groups[:4]), " ".join(groups[4:])
        self.assertEqual(read_key(screen(*lines)), " ".join(groups))
        for wrong in ((lines[0], lines[1][:-1] + "0"), (lines[0], lines[1][:-1] + "x"), (lines[0], "")):
            with self.assertRaises(ValueError):
                read_key(screen(*wrong))


if __name__ == "__main__":
    unittest.main()
