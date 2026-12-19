"""Tests for the native slot service proof's validator (ADR-0302)."""
import unittest

import pcie_hotplug_smoke as smoke

GOOD = "\n".join([
    smoke.OSC_NATIVE,
    "WOLFOS_PCIE_HOTPLUG_SLOT bdf=00:10.0 secondary=1 state=On",
    "WOLFOS_PCIE_HOTPLUG_SLOT bdf=00:11.0 secondary=2 state=Off",
    "WOLFOS_PCIE_HOTPLUG ready slots=2",
    "WOLFOS_PCIE_HOTPLUG bdf=00:11.0 event=InsertRequested t_ms=1200",
    "WOLFOS_PCIE_HOTPLUG bdf=00:11.0 event=Added id=0x11e81234 t_ms=6230",
    "WOLFOS_PCIE_HOTPLUG bdf=00:11.0 event=RemoveRequested t_ms=6900",
    "WOLFOS_PCIE_HOTPLUG bdf=00:11.0 event=Removed t_ms=11930",
    "WOLFOS_PCIE_HOTPLUG done slots=2 added=1 removed=1 cycled=1 clock=1 t_ms=11930 slot_written=12",
    "WOLFOS_BOOT_OK",
])
DELETED = [{"event": "DEVICE_DELETED", "data": {"device": "hp0", "path": "/machine/peripheral/hp0"}}]


class ValidateTests(unittest.TestCase):
    def test_the_full_cycle_passes(self):
        self.assertEqual(smoke.validate(GOOD, DELETED, 33), [])

    def check_fails(self, output, events=DELETED, code=33):
        self.assertNotEqual(smoke.validate(output, events, code), [], output)

    def test_each_mutation_fails(self):
        for old, new in [
            ("committed=1", "committed=0"),
            ("state=Off", "state=On"),
            ("ready slots=2", "ready slots=1"),
            ("event=Added id=0x11e81234", "event=Added id=0x12345678"),
            ("t_ms=6230", "t_ms=5000"),
            ("event=Removed t_ms=11930", "event=Removed t_ms=7000"),
            ("event=Removed", "event=PoweredOff"),
            ("event=RemoveRequested", "event=RemoveRefused"),
            ("cycled=1", "cycled=0"),
            ("clock=1", "clock=0"),
            ("slot_written=12", "slot_written=0"),
            ("WOLFOS_BOOT_OK", ""),
        ]:
            self.assertIn(old, GOOD)
            self.check_fails(GOOD.replace(old, new, 1))

    def test_events_must_be_complete_and_ordered(self):
        lines = GOOD.splitlines()
        self.check_fails("\n".join(line for line in lines if "event=Added" not in line))
        swapped = lines[:]
        swapped[5], swapped[6] = swapped[6], swapped[5]
        self.check_fails("\n".join(swapped))

    def test_no_other_slot_may_change_and_no_fault_may_appear(self):
        self.check_fails(GOOD + "\nWOLFOS_PCIE_HOTPLUG bdf=00:10.0 event=RemoveRequested t_ms=9000")
        self.check_fails(GOOD + "\nWOLFOS_PCIE_HOTPLUG bdf=00:11.0 event=Stopped:CommandTimeout t_ms=9000")
        self.check_fails(GOOD + "\nWOLFOS_PCIE_HOTPLUG bdf=00:11.0 event=Odd-Thing t_ms=9000")
        self.check_fails(GOOD + "\nWOLFOS_PCIE_HOTPLUG_ERROR mapping_rollback")
        self.check_fails(GOOD + "\nWOLFOS_PCIE_HOTPLUG refused=InterruptsEnabled slot_written=0")

    def test_qemu_must_delete_the_device_and_exit_cleanly(self):
        self.check_fails(GOOD, events=[])
        self.check_fails(GOOD, events=[{"event": "DEVICE_DELETED", "data": {"device": "boot0"}}])
        self.check_fails(GOOD, code=1)

    def test_query_pci_must_have_answered_without_the_device(self):
        self.assertNotEqual(smoke.validate(GOOD, DELETED, 33, None), [])
        self.assertNotEqual(smoke.validate(GOOD, DELETED, 33, True), [])

    def test_device_listed_walks_bridges(self):
        pci = [{"bus": 0, "devices": [
            {"qdev_id": "", "pci_bridge": {"devices": [{"qdev_id": "boot0"}]}},
            {"qdev_id": "", "pci_bridge": {"devices": []}},
        ]}]
        self.assertTrue(smoke.device_listed(pci, "boot0"))
        self.assertFalse(smoke.device_listed(pci, "hp0"))
        pci[0]["devices"][1]["pci_bridge"]["devices"].append({"qdev_id": "hp0"})
        self.assertTrue(smoke.device_listed(pci, "hp0"))


if __name__ == "__main__":
    unittest.main()
