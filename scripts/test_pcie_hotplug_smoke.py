"""Tests for the native slot service proof's validator (ADR-0302, ADR-0310)."""
import unittest

import pcie_hotplug_smoke as smoke

GOOD = "\n".join([
    "WOLFOS_ACPI_HOST_APERTURES bridge=\\_SB_.PCI0 count=4 io=0x0-0xcf7 io=0xd00-0xffff"
    " mem=0xa0000-0xbffff mem=0x80000000-0xfebfffff",
    smoke.OSC_NAMES,
    smoke.OSC_NATIVE,
    "WOLFOS_PCIE_WINDOWS bdf=00:10.0 memory=inside prefetch=inside io=inside",
    "WOLFOS_PCIE_WINDOWS bdf=00:11.0 memory=inside prefetch=closed io=closed",
    "WOLFOS_PCIE_HOTPLUG_SLOT bdf=00:10.0 secondary=1 subordinate=1 state=On owner_claim=1",
    "WOLFOS_PCIE_HOTPLUG_SLOT bdf=00:11.0 secondary=2 subordinate=2 state=Off owner_claim=0",
    "WOLFOS_PCIE_HOTPLUG ready slots=2",
    "WOLFOS_PCIE_HOTPLUG bdf=00:11.0 event=InsertRequested t_ms=40",
    "WOLFOS_PCIE_HOTPLUG bdf=00:11.0 event=Added id=0x11e81234 t_ms=5060",
    "WOLFOS_PCIE_RESOURCES bdf=02:00.0 bar=0 base=0xfe800000 size=0x100000 host_aperture=0x80000000-0xfebfffff decode=mem master=0 reg0=0x010000ed",
    "WOLFOS_PCIE_HOTPLUG bdf=00:11.0 event=RemoveRequested t_ms=5100",
    "WOLFOS_PCIE_HOTPLUG bdf=00:11.0 event=Removed t_ms=10120",
    "WOLFOS_PCIE_HOTPLUG bdf=00:10.0 event=RemoveRequested t_ms=10300",
    "WOLFOS_PCIE_HOTPLUG bdf=00:10.0 holder=01:00.0 quiesced_peer=0",
    "WOLFOS_PCIE_HOTPLUG bdf=00:10.0 event=RemoveRefused:Owned t_ms=15310",
    "WOLFOS_PCIE_HOTPLUG bdf=00:10.0 event=OwnerReleased released=1 t_ms=15310",
    "WOLFOS_PCIE_HOTPLUG bdf=00:10.0 event=RemoveRequested t_ms=15600",
    "WOLFOS_PCIE_HOTPLUG bdf=00:10.0 event=Removed t_ms=20620",
    "WOLFOS_PCIE_HOTPLUG done slots=2 added=1 removed=2 cycled=1 owner_cycles=1 held=0 clock=1"
    " t_ms=21620 slot_written=24",
    "WOLFOS_BOOT_OK",
])
DELETED = [
    {"event": "DEVICE_DELETED", "data": {"device": "hp0", "path": "/machine/peripheral/hp0"}},
    {"event": "DEVICE_DELETED", "data": {"device": "boot0", "path": "/machine/peripheral/boot0"}},
]
LISTED = {"boot0_after_refusal": True, "boot0_at_end": False, "hp0_at_end": False, "hp0_bar0": [0xfe800000, 0x100000]}


class ValidateTests(unittest.TestCase):
    def check(self, output=GOOD, events=DELETED, code=33, listed=None):
        return smoke.validate(output, events, code, dict(LISTED) if listed is None else listed)

    def check_fails(self, output=GOOD, events=DELETED, code=33, listed=None):
        self.assertNotEqual(self.check(output, events, code, listed), [], output)

    def test_both_cycles_pass(self):
        self.assertEqual(self.check(), [])

    def test_each_mutation_fails(self):
        for old, new in [
            ("committed=1", "committed=0"),
            ("PCI0 count=0", "PCI0 count=1 name=SUPP"),
            ("state=Off owner_claim=0", "state=On owner_claim=0"),
            ("state=On owner_claim=1", "state=On owner_claim=0"),
            ("subordinate=2", "subordinate=3"),
            ("ready slots=2", "ready slots=1"),
            ("event=Added id=0x11e81234", "event=Added id=0x12345678"),
            ("t_ms=5060", "t_ms=4000"),
            ("RemoveRefused:Owned t_ms=15310", "RemoveRefused:Owned t_ms=12000"),
            ("event=Removed t_ms=20620", "event=Removed t_ms=16000"),
            ("event=RemoveRefused:Owned", "event=RemoveRefused:Busy"),
            ("released=1", "released=0"),
            ("holder=01:00.0", "holder=02:00.0"),
            ("quiesced_peer=0", "quiesced_peer=1"),
            ("owner_cycles=1", "owner_cycles=0"),
            ("held=0", "held=1"),
            ("removed=2", "removed=1"),
            ("cycled=1", "cycled=0"),
            ("clock=1", "clock=0"),
            ("slot_written=24", "slot_written=0"),
            ("WOLFOS_BOOT_OK", ""),
            ("reg0=0x010000ed", "reg0=0xffffffff"),
            ("base=0xfe800000", "base=0xfe880000"),
            ("size=0x100000", "size=0x1000"),
            ("decode=mem", "decode=none"),
            ("master=0", "master=1"),
            ("host_aperture=0x80000000-0xfebfffff", "host_aperture=0x80000000-0xfe8fffff"),
            ("host_aperture=0x80000000-0xfebfffff", "host_aperture=0xa0000-0xbffff"),
            ("00:11.0 memory=inside", "00:11.0 memory=outside"),
            ("00:10.0 memory=inside", "00:10.0 memory=unknown"),
            ("prefetch=closed", "prefetch=outside"),
            ("count=4", "count=5"),
        ]:
            self.assertIn(old, GOOD)
            self.check_fails(GOOD.replace(old, new, 1))

    def test_the_osc_names_line_must_appear_once(self):
        self.assertIn("osc_names", self.check(GOOD.replace(smoke.OSC_NAMES + "\n", "")))
        self.assertIn("osc_names", self.check(GOOD.replace(smoke.OSC_NAMES, smoke.OSC_NAMES + "\n" + smoke.OSC_NAMES)))

    def test_the_owned_slot_must_be_refused_before_it_is_removed(self):
        lines = GOOD.splitlines()
        # Powered off at the first request: no refusal, no release.
        skipped = [line for line in lines
                   if "RemoveRefused" not in line and "OwnerReleased" not in line and "holder=" not in line
                   and "t_ms=15600" not in line]
        self.check_fails("\n".join(skipped))
        self.check_fails("\n".join(line for line in lines if "holder=" not in line))
        self.check_fails(GOOD + "\nWOLFOS_PCIE_HOTPLUG bdf=00:10.0 holder=01:00.0 quiesced_peer=0")

    def test_events_must_be_complete_and_ordered(self):
        lines = GOOD.splitlines()
        self.check_fails("\n".join(line for line in lines if "event=Added" not in line))
        swapped = lines[:]
        added = next(i for i, line in enumerate(lines) if "event=Added" in line)
        request = next(i for i, line in enumerate(lines) if "00:11.0 event=RemoveRequested" in line)
        swapped[added], swapped[request] = swapped[request], swapped[added]
        self.check_fails("\n".join(swapped))

    def test_no_other_slot_may_change_and_no_fault_may_appear(self):
        self.check_fails(GOOD + "\nWOLFOS_PCIE_HOTPLUG bdf=00:12.0 event=RemoveRequested t_ms=9000")
        self.check_fails(GOOD + "\nWOLFOS_PCIE_HOTPLUG bdf=00:11.0 event=Stopped:CommandTimeout t_ms=9000")
        self.check_fails(GOOD + "\nWOLFOS_PCIE_HOTPLUG bdf=00:11.0 event=Odd-Thing t_ms=9000")
        self.check_fails(GOOD + "\nWOLFOS_PCIE_HOTPLUG_ERROR mapping_rollback")
        self.check_fails(GOOD + "\nWOLFOS_PCIE_HOTPLUG refused=InterruptsEnabled slot_written=0")

    def test_qemu_must_delete_each_device_once_and_exit_cleanly(self):
        self.check_fails(events=[])
        self.check_fails(events=DELETED[:1])
        self.check_fails(events=DELETED + DELETED[1:])
        self.check_fails(code=1)

    def test_query_pci_must_agree(self):
        for key in ("boot0_after_refusal", "boot0_at_end", "hp0_at_end"):
            listed = dict(LISTED)
            listed[key] = not listed[key]
            self.check_fails(listed=listed)
        self.check_fails(listed={})
        for bar0 in (None, [0xfe900000, 0x100000], [0xfe800000, 0x1000]):
            self.check_fails(listed={**LISTED, "hp0_bar0": bar0})

    def test_resources_must_be_reported_once_or_refusal_fails(self):
        self.check_fails(GOOD.replace(
            "WOLFOS_PCIE_RESOURCES bdf=02:00.0 bar=0 base=0xfe800000 size=0x100000 host_aperture=0x80000000-0xfebfffff decode=mem master=0 reg0=0x010000ed",
            "WOLFOS_PCIE_RESOURCES bdf=02:00.0 refused=DoesNotFit"))
        self.check_fails(GOOD + "\nWOLFOS_PCIE_RESOURCES bdf=02:00.0 refused=DoesNotFit")

    def test_device_regions_walks_bridges(self):
        pci = [{"bus": 0, "devices": [{"qdev_id": "", "pci_bridge": {"devices": [
            {"qdev_id": "hp0", "regions": [{"bar": 0, "address": 0xfe800000, "size": 0x100000}]}]}}]}]
        self.assertEqual(smoke.device_regions(pci, "hp0")[0]["address"], 0xfe800000)
        self.assertIsNone(smoke.device_regions(pci, "boot0"))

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
