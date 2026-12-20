"""Tests for the native slot service proof's validator (ADR-0302, ADR-0310, ADR-0314)."""
import unittest

import pcie_hotplug_smoke as smoke

GOOD = "\n".join([
    "WOLFOS_ACPI_HOST_APERTURES bridge=\\_SB_.PCI0 count=4 io=0x0-0xcf7 io=0xd00-0xffff"
    " mem=0xa0000-0xbffff mem=0x80000000-0xfebfffff",
    smoke.OSC_NAMES,
    smoke.OSC_TABLE,
    smoke.OSC_SSDTS,
    smoke.OSC_SSDT_BRIDGE,
    smoke.OSC_NATIVE,
    "WOLFOS_PCI_CAPS bdf=00:10.0 caps=exp,msix,pm ext=aer,acs type=root_port link=gen1x1/gen1x1 below_max=0 degraded=0 devsta=0x0 aer=clean pm=D0 msix=1",
    "WOLFOS_PCI_CAPS bdf=00:11.0 caps=exp,msix,pm ext=aer,acs type=root_port link=down/gen1x1 below_max=0 degraded=0 devsta=0x0 aer=clean pm=D0 msix=1",
    "WOLFOS_PCI_CAPS bdf=00:12.0 caps=exp,msix,pm ext=aer,acs type=root_port link=down/gen1x1 below_max=0 degraded=0 devsta=0x0 aer=clean pm=D0 msix=1",
    "WOLFOS_PCI_CAPS bdf=01:00.0 caps=msi msi=1",
    *[f"WOLFOS_DMA_ISOLATION bdf=0000:00:{device:02x}.0 claim=unclaimed unit=0x0 group_complete=0 members=0"
      " unit_verified=0 translating=0 ir=0 evidence=000000 first_missing=remapping_table_valid permits=0"
      for device in range(7)],
    "WOLFOS_PCI_SEGMENT segment=0 buses=256 functions=7 endpoints=4 bridges=3 bridges_outside=0 retrying=0"
    " unreadable=0 other_headers=0",
    "WOLFOS_PCI_SEGMENTS segments=1 functions=7 segment0_ecam=7 segment0_legacy=7 mismatched=0 beyond_admission=0"
    " readonly=1",
    smoke.SEGMENT_ADMISSION,
    "WOLFOS_DMA_ISOLATION_MAP backend=unavailable source=ecam segments=1 functions=7 named=0 catch_all=0 unclaimed=7 refused=0"
    " group_complete=0 unit_unverified=0 translating=0 ir=0 attached=0 permits=0 dma=0",
    "WOLFOS_PCI_INVENTORY functions=12 express=3 extended_read=3 links_degraded=0 aer_reporting=3 aer_errors=0 devsta_errors=0 fatal=0 malformed=0 cleared=0",
    "WOLFOS_PCIE_WINDOWS bdf=00:10.0 memory=inside prefetch=inside io=inside",
    "WOLFOS_PCIE_WINDOWS bdf=00:11.0 memory=inside prefetch=closed io=closed",
    "WOLFOS_PCIE_WINDOWS bdf=00:12.0 memory=inside prefetch=closed io=closed",
    "WOLFOS_PCIE_HOTPLUG_SLOT bdf=00:10.0 secondary=1 subordinate=1 state=On owner_claim=1",
    "WOLFOS_PCIE_HOTPLUG_SLOT bdf=00:11.0 secondary=2 subordinate=2 state=Off owner_claim=1",
    "WOLFOS_PCIE_HOTPLUG_SLOT bdf=00:12.0 secondary=3 subordinate=3 state=Off owner_claim=0",
    "WOLFOS_PCIE_HOTPLUG ready slots=3",
    "WOLFOS_PCIE_HOTPLUG bdf=00:12.0 event=InsertRequested t_ms=20",
    "WOLFOS_PCIE_HOTPLUG bdf=00:12.0 event=Added id=0x11e81234 t_ms=1040",
    smoke.ADDRESS[0],
    "WOLFOS_PCIE_RESOURCES bdf=03:00.0 bar=0 base=0xfe500000 size=0x100000 host_aperture=0x80000000-0xfebfffff decode=mem master=0 reg0=0x010000ed",
    "WOLFOS_PCIE_RESOURCES bdf=03:00.0 functions=1",
    "WOLFOS_PCIE_DRIVER bdf=03:00.0 vendor=0x1234 device=0x11e8 class=0x00ff00 selection=NoTrustedDriver bound=0",
    "WOLFOS_PCI_CAPS bdf=03:00.0 caps=msi msi=1",
    "WOLFOS_PCIE_HOTPLUG bdf=00:12.0 event=RemoveRequested t_ms=1100",
    "WOLFOS_PCIE_HOTPLUG bdf=00:12.0 event=ReadyForRemoval t_ms=6110",
    "WOLFOS_PCIE_HOTPLUG bdf=00:11.0 event=InsertRequested t_ms=40",
    "WOLFOS_PCIE_HOTPLUG bdf=00:11.0 holder=02:00.0 quiesced_peer=0",
    "WOLFOS_PCIE_HOTPLUG bdf=00:11.0 event=InsertRefused:Owned t_ms=5050",
    "WOLFOS_PCIE_HOTPLUG bdf=00:11.0 event=OwnerReleased released=1 t_ms=5050",
    "WOLFOS_PCIE_HOTPLUG bdf=00:11.0 event=Removed t_ms=5300",
    "WOLFOS_PCIE_HOTPLUG bdf=00:11.0 event=InsertRequested t_ms=5400",
    "WOLFOS_PCIE_HOTPLUG bdf=00:11.0 event=Added id=0x11e81234 t_ms=10420",
    smoke.ADDRESS[1],
    "WOLFOS_PCIE_RESOURCES bdf=02:00.0 bar=0 base=0xfe800000 size=0x100000 host_aperture=0x80000000-0xfebfffff decode=mem master=0 reg0=0x010000ed",
    "WOLFOS_PCIE_RESOURCES bdf=02:00.1 bar=0 base=0xfe900000 size=0x100000 host_aperture=0x80000000-0xfebfffff decode=mem master=0 reg0=0x010000ed",
    smoke.FUNCTIONS[1],
    "WOLFOS_PCIE_DRIVER bdf=02:00.0 vendor=0x1234 device=0x11e8 class=0x00ff00 selection=NoTrustedDriver bound=0",
    "WOLFOS_PCIE_DRIVER bdf=02:00.1 vendor=0x1234 device=0x11e8 class=0x00ff00 selection=NoTrustedDriver bound=0",
    "WOLFOS_PCI_CAPS bdf=02:00.0 caps=msi msi=1",
    "WOLFOS_PCI_CAPS bdf=02:00.1 caps=msi msi=1",
    "WOLFOS_PCIE_HOTPLUG bdf=00:11.0 event=RemoveRequested t_ms=10500",
    smoke.ADDRESS[2],
    "WOLFOS_PCIE_HOTPLUG bdf=00:11.0 event=Removed t_ms=15520",
    "WOLFOS_PCIE_HOTPLUG bdf=00:10.0 event=RemoveRequested t_ms=15700",
    "WOLFOS_PCIE_HOTPLUG bdf=00:10.0 holder=01:00.0 quiesced_peer=0",
    "WOLFOS_PCIE_HOTPLUG bdf=00:10.0 event=RemoveRefused:Owned t_ms=20710",
    "WOLFOS_PCIE_HOTPLUG bdf=00:10.0 event=OwnerReleased released=1 t_ms=20710",
    "WOLFOS_PCIE_HOTPLUG bdf=00:10.0 event=RemoveRequested t_ms=21000",
    "WOLFOS_PCIE_HOTPLUG bdf=00:10.0 event=Removed t_ms=26020",
    "WOLFOS_PCIE_HOTPLUG done slots=3 added=2 removed=3 cycled=1 owner_cycles=2 released=1 held=0 clock=1"
    " t_ms=27020 slot_written=30",
    smoke.ADDRESS[3],
    "WOLFOS_BOOT_OK",
])
DELETED = [
    {"event": "DEVICE_DELETED", "data": {"device": "hp0", "path": "/machine/peripheral/hp0"}},
    {"event": "DEVICE_DELETED", "data": {"device": "hp0", "path": "/machine/peripheral/hp0"}},
    {"event": "DEVICE_DELETED", "data": {"device": "hp0f1", "path": "/machine/peripheral/hp0f1"}},
    {"event": "DEVICE_DELETED", "data": {"device": "boot0", "path": "/machine/peripheral/boot0"}},
]
LISTED = {"hp0_after_refusal": False, "boot0_after_refusal": True, "boot0_at_end": False, "hp0_at_end": False, "hp0f1_at_end": False,
          "hp0_bar0": [0xfe800000, 0x100000], "hp0f1_bar0": [0xfe900000, 0x100000],
          "hp2_at_end": True, "hp2_bar0": [0xfe500000, 0x100000]}


class ValidateTests(unittest.TestCase):
    def check(self, output=GOOD, events=DELETED, code=33, listed=None):
        return smoke.validate(output, events, code, dict(LISTED) if listed is None else listed)

    def check_fails(self, output=GOOD, events=DELETED, code=33, listed=None):
        self.assertNotEqual(self.check(output, events, code, listed), [], output)

    def test_address_space_is_released_only_after_removal(self):
        lines = GOOD.split("\n")
        released = lines.index(smoke.ADDRESS[2])
        early = [*lines]
        early.insert(lines.index(smoke.FUNCTIONS[1]) + 1, early.pop(released))
        self.check_fails("\n".join(early))
        self.check_fails(GOOD.replace(smoke.ADDRESS[2] + "\n", ""))
        self.check_fails(GOOD + "\n" + smoke.ADDRESS[0])

    def test_both_cycles_pass(self):
        self.assertEqual(self.check(), [])

    def test_each_mutation_fails(self):
        for old, new in [
            ("committed=1", "committed=0"),
            ("PCI0 count=0", "PCI0 count=1 name=SUPP"),
            ("WOLFOS_ACPI_OSC_SSDTS walked=1", "WOLFOS_ACPI_OSC_SSDTS walked=0"),
            ("WOLFOS_ACPI_OSC_SSDTS walked=1", ""),
            ("bridges=2", "bridges=1"),
            ("PCI1 refused=NoOsc", "PCI1 refused=Duplicate"),
            ("state=Off owner_claim=1", "state=On owner_claim=1"),
            ("state=On owner_claim=1", "state=On owner_claim=0"),
            ("subordinate=2", "subordinate=3"),
            ("event=Added id=0x11e81234", "event=Added id=0x12345678"),
            ("t_ms=10420", "t_ms=9000"),
            ("InsertRefused:Owned t_ms=5050", "InsertRefused:Owned t_ms=3000"),
            ("InsertRefused:Owned", "InsertRefused:Busy"),
            ("state=Off owner_claim=1", "state=Off owner_claim=0"),
            ("holder=02:00.0", "holder=03:00.0"),
            ("released=1 t_ms=5050", "released=0 t_ms=5050"),
            ("RemoveRefused:Owned t_ms=20710", "RemoveRefused:Owned t_ms=17000"),
            ("event=Removed t_ms=26020", "event=Removed t_ms=22000"),
            ("event=RemoveRefused:Owned", "event=RemoveRefused:Busy"),
            ("released=1", "released=0"),
            ("holder=01:00.0", "holder=02:00.0"),
            ("quiesced_peer=0", "quiesced_peer=1"),
            ("owner_cycles=2", "owner_cycles=1"),
            ("held=0", "held=1"),
            ("removed=3", "removed=2"),
            ("cycled=1", "cycled=0"),
            ("clock=1", "clock=0"),
            ("slot_written=30", "slot_written=0"),
            ("WOLFOS_BOOT_OK", ""),
            ("reg0=0x010000ed", "reg0=0xffffffff"),
            ("base=0xfe800000", "base=0xfe880000"),
            ("base=0xfe900000", "base=0xfe800000"),
            ("bdf=02:00.1 bar=0", "bdf=02:00.2 bar=0"),
            ("functions=2", "functions=1"),
            ("malformed=0 cleared=0", "malformed=1 cleared=0"),
            ("cleared=0", "cleared=1"),
            ("links_degraded=0", "links_degraded=1"),
            ("fatal=0", "fatal=1"),
            ("aer_reporting=3", "aer_reporting=2"),
            ("bdf=00:12.0 caps=exp,msix,pm ext=aer,acs type=root_port", "bdf=00:12.0 caps=exp,msix,pm ext=acs type=root_port"),
            ("WOLFOS_PCI_CAPS bdf=03:00.0 caps=msi msi=1", "WOLFOS_PCI_CAPS bdf=03:00.0 refused=Loop"),
            ("ready slots=3", "ready slots=2"),
            ("00:12.0 secondary=3 subordinate=3 state=Off owner_claim=0", "00:12.0 secondary=3 subordinate=3 state=Off owner_claim=1"),
            ("event=ReadyForRemoval t_ms=6110", "event=ReadyForRemoval t_ms=2000"),
            ("event=Added id=0x11e81234 t_ms=1040", "event=Added id=0x11e81234 t_ms=500"),
            ("event=ReadyForRemoval", "event=PoweredOff"),
            ("released=1", "released=0"),
            ("bdf=03:00.0 functions=1", "bdf=03:00.0 functions=2"),
            ("selection=NoTrustedDriver bound=0", "selection=Selected bound=0"),
            ("NoTrustedDriver bound=0", "NoTrustedDriver bound=1"),
            ("02:00.1 vendor=", "02:00.2 vendor="),
            ("size=0x100000", "size=0x1000"),
            ("decode=mem", "decode=none"),
            ("master=0", "master=1"),
            ("host_aperture=0x80000000-0xfebfffff", "host_aperture=0x80000000-0xfe8fffff"),
            ("host_aperture=0x80000000-0xfebfffff", "host_aperture=0xa0000-0xbffff"),
            ("00:11.0 memory=inside", "00:11.0 memory=outside"),
            ("00:10.0 memory=inside", "00:10.0 memory=unknown"),
            ("prefetch=closed", "prefetch=outside"),
            ("count=4", "count=5"),
            ("claims=1 overlap_refused=1", "claims=1 overlap_refused=0"),
            ("event=Claimed claims=2", "event=Claimed claims=1"),
            ("event=Released claims=2 live=1", "event=Released claims=1 live=2"),
            ("released=2 live=1 held_by_cards=1", "released=2 live=0 held_by_cards=0"),
            ("functions=7 named=0", "functions=8 named=0"),
            ("unclaimed=7", "unclaimed=6"),
            ("permits=0 dma=0", "permits=1 dma=0"),
            ("bdf=0000:00:03.0 claim=unclaimed", "bdf=0000:00:03.0 claim=endpoint"),
            ("segment0_legacy=7", "segment0_legacy=8"),
            ("mismatched=0 beyond", "mismatched=1 beyond"),
            ("bridges=3 bridges_outside=0", "bridges=3 bridges_outside=1"),
            ("unreadable=0 other_headers=0", "unreadable=1 other_headers=0"),
            ("status=ok functions=0", "status=failed functions=0"),
            ("source=ecam segments=1", "source=legacy segments=1"),
            ("translating=0 ir=0 evidence=000000", "translating=1 ir=0 evidence=000000"),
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
                   if "RemoveRefused" not in line and "00:10.0 event=OwnerReleased" not in line
                   and "holder=01" not in line and "t_ms=21000" not in line]
        self.check_fails("\n".join(skipped))
        self.check_fails("\n".join(line for line in lines if "holder=01" not in line))

    def test_the_held_empty_slot_must_refuse_the_insert_before_it_is_powered(self):
        lines = GOOD.splitlines()
        # Powered on at the first press: no refusal, no release, no removal
        # of the refused card.
        skipped = [line for line in lines
                   if "InsertRefused" not in line and "00:11.0 event=OwnerReleased" not in line
                   and "holder=02" not in line and "t_ms=5300" not in line and "t_ms=5400" not in line]
        self.check_fails("\n".join(skipped))
        self.check_fails("\n".join(line for line in lines if "holder=02" not in line))
        self.check_fails(GOOD + "\n" + smoke.STALE_HOLDER)
        # Added before the release.
        swapped = lines[:]
        added = next(i for i, line in enumerate(lines) if "event=Added" in line)
        refused = next(i for i, line in enumerate(lines) if "event=InsertRefused" in line)
        swapped[added], swapped[refused] = swapped[refused], swapped[added]
        self.check_fails("\n".join(swapped))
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
        self.check_fails(events=DELETED[1:])
        self.check_fails(events=DELETED + DELETED[3:])
        self.check_fails(events=[e for e in DELETED if e["data"]["device"] != "hp0f1"])
        self.check_fails(code=1)

    def test_query_pci_must_agree(self):
        for key in ("hp0_after_refusal", "boot0_after_refusal", "boot0_at_end", "hp0_at_end", "hp0f1_at_end",
                    "hp2_at_end"):
            listed = dict(LISTED)
            listed[key] = not listed[key]
            self.check_fails(listed=listed)
        self.check_fails(listed={})
        for bar0 in (None, [0xfe900000, 0x100000], [0xfe800000, 0x1000]):
            self.check_fails(listed={**LISTED, "hp0_bar0": bar0})
        for bar0 in (None, [0xfe800000, 0x100000], [0xfe900000, 0x1000]):
            self.check_fails(listed={**LISTED, "hp0f1_bar0": bar0})

    def test_resources_must_be_reported_once_or_refusal_fails(self):
        self.check_fails(GOOD.replace(
            "WOLFOS_PCIE_RESOURCES bdf=02:00.0 bar=0 base=0xfe800000 size=0x100000 host_aperture=0x80000000-0xfebfffff decode=mem master=0 reg0=0x010000ed",
            "WOLFOS_PCIE_RESOURCES bdf=02:00.0 refused=DoesNotFit"))
        self.check_fails(GOOD + "\nWOLFOS_PCIE_RESOURCES bdf=02:00.0 refused=DoesNotFit")
        # Only one function given address space, or both at one address.
        self.check_fails("\n".join(line for line in GOOD.splitlines() if "02:00.1" not in line))
        self.check_fails(GOOD.replace("base=0xfe900000", "base=0xfe800000"))

    def test_the_ssdt_is_a_valid_table_declaring_one_host_bridge(self):
        table = smoke.host_bridge_ssdt("PCI1", 0xF0, 0xFF)
        self.assertEqual(table[:4], b"SSDT")
        self.assertEqual(int.from_bytes(table[4:8], "little"), len(table))
        self.assertEqual(sum(table) & 0xFF, 0)
        # QEMU's aml_eisaid encoding of PNP0A08, as the kernel's tests use.
        self.assertEqual(smoke.eisa_id("PNP0A08"), 0x080AD041)
        self.assertIn(b"\\_SB_", table)
        self.assertIn(b"PCI1", table)
        # A WordBusNumber descriptor for 0xf0-0xff, then the end tag.
        self.assertIn(bytes([0x88, 0x0D, 0x00, 0x02, 0x0C, 0x00, 0, 0, 0xF0, 0, 0xFF, 0, 0, 0, 0x10, 0, 0x79, 0]), table)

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
