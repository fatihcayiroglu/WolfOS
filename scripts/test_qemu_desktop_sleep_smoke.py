import unittest

from qemu_desktop_sleep_smoke import check_cores, check_sleeps

ATTACHED = ("WOLFOS_DEVICE_ATTACHED name=nvme bdf=00:02.0 sid=0x0010 domain=1 iova_base=0x4000000000 mapped=8 read_only=2 "
            "write_only=5 read_write=1 isolation=111111 permits=1")
ONE = """WOLFOS_DEVICE_CLOSED name=nvme domain=1 mappings_revoked=8 detached=1 bus_master_left=0
WOLFOS_DEVICES_RETURNED frames=1 unit_unmapped=1 page_tables_kept=1
WOLFOS_SLEEPING state=s3 pci=6 processors_stopped=1 vector=0x76000 trampoline_bytes=115
WOLFOS_AWAKE pci_restored=6/6 pm_restored=1 pm1_status=0x8101
WOLFOS_WOKEN by_button=1 processors_lost=0
""" + ATTACHED + """
WOLFOS_DESKTOP_AWAKE slept=1 programs=1 screens=1 keyboard=1 mouse=1 disk_same=1
"""


class Sleep(unittest.TestCase):
    def test_whole_evidence_passes(self):
        self.assertIsNone(check_sleeps(ONE * 2, 2, 2, 1, ("nvme",)))

    def test_anything_missing_or_other_fails(self):
        for old, new in (("processors_stopped=1", "processors_stopped=0"), ("=6/6", "=5/6"), ("pm_restored=1", "pm_restored=0"),
                         ("processors_lost=0", "processors_lost=1"), ("slept=1", "slept=0"), ("programs=1", "programs=0"),
                         ("screens=1", "screens=0"), ("keyboard=1", "keyboard=0"), ("disk_same=1", "disk_same=0"),
                         ("unit_unmapped=1", "unit_unmapped=0"), ("CLOSED name=nvme", "CLOSED name=hda"),
                         (ATTACHED + "\n", ""), ("WOLFOS_AWAKE", "WOLFOS_DEVICE_FAULT\nWOLFOS_AWAKE")):
            self.assertIsNotNone(check_sleeps(ONE.replace(old, new), 1, 2, 1, ("nvme",)), new)
        self.assertIsNotNone(check_sleeps(ONE, 2, 2, 1, ("nvme",)))

    def test_a_disk_that_was_changed_is_given_up(self):
        changed = ONE.replace("disk_same=1", "disk_same=0") + "WOLFOS_DISK_FAILED reason=changed_or_gone_while_asleep\n"
        self.assertIsNone(check_sleeps(changed, 1, 2, 1, ("nvme",), same=0))
        self.assertIsNotNone(check_sleeps(changed, 1, 2, 1, ("nvme",)))

    def test_every_processor_has_to_work(self):
        rows = ["WOLFOS_SMP_CORE cpu=0 state=boot queue=0 busy=3 waiting=0", "WOLFOS_SMP_CORE cpu=1 state=online queue=1 busy=99 waiting=0"]
        self.assertIsNone(check_cores(rows, 2))
        self.assertIsNotNone(check_cores(rows, 3))
        self.assertIsNotNone(check_cores([rows[0], rows[1].replace("busy=99", "busy=0")], 2))
        self.assertIsNotNone(check_cores([rows[0], rows[1].replace("online", "fault")], 2))
        self.assertIsNotNone(check_cores([rows[0], rows[1].replace("queue=1", "queue=0")], 2))


if __name__ == "__main__":
    unittest.main()
