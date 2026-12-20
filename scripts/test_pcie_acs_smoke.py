import unittest
from unittest import mock

import pcie_acs_smoke as smoke

WITH = ("WOLFOS_PCIE_PORT bdf=00:10.0 buses=1-1 role=RootPort acs_cap=0x005f"
        " acs_ctrl=0x0000 missing=0x001d readonly=1")
WITHOUT = "WOLFOS_PCIE_PORT bdf=00:11.0 buses=2-2 role=RootPort acs=NoAcs readonly=1"
EXPRESS = ("WOLFOS_PCIE_PORT bdf=00:12.0 buses=3-3 role=RootPort acs_cap=0x005f"
           " acs_ctrl=0x0000 missing=0x001d readonly=1")
GOOD = "\n".join(["WOLFOS_BOOT_START", WITH, WITHOUT, EXPRESS, smoke.SUMMARY, ""])
PATH_WITH = ("WOLFOS_PCIE_PATH bdf=01:00.0 phantom=conventional result=refused"
             " reason=AcsControlsMissing missing=0x001d dma=0")
PATH_WITHOUT = "WOLFOS_PCIE_PATH bdf=02:00.0 phantom=conventional result=refused reason=NoAcs dma=0"
PATH_EXPRESS = ("WOLFOS_PCIE_PATH bdf=03:00.0 phantom=disabled result=refused"
                " reason=AcsControlsMissing missing=0x001d dma=0")
WITH_PATHS = GOOD + "\n".join([PATH_WITH, PATH_WITHOUT, PATH_EXPRESS, smoke.PATHS, ""])


class PortReportTests(unittest.TestCase):
    def test_the_qemu_report_passes(self):
        self.assertTrue(smoke.validate_ports(GOOD))

    def test_any_mismatch_fails(self):
        for output in (
            GOOD.replace(WITH + "\n", ""),
            GOOD.replace(WITHOUT + "\n", ""),
            GOOD.replace(EXPRESS + "\n", ""),
            GOOD + WITH + "\n",
            # Two reports for the same ACS port in place of the third.
            GOOD.replace(EXPRESS, WITH.replace("buses=1-1", "buses=3-3")),
            GOOD.replace(smoke.SUMMARY, smoke.SUMMARY.replace("acs_written=0", "acs_written=1")),
            GOOD.replace(smoke.SUMMARY, smoke.SUMMARY.replace("bridges=3", "bridges=2")),
            GOOD + smoke.SUMMARY + "\n",
            GOOD + "WOLFOS_PCIE_PORTS bridges=3 reported=2 acs_written=0\n",
            GOOD + "WOLFOS_PCIE_PORT_ERROR mapping_rollback\n",
            GOOD.replace(WITH, WITH.replace("acs_ctrl=0x0000", "acs_ctrl=0x001d")),
            GOOD.replace(EXPRESS, EXPRESS.replace("acs_ctrl=0x0000", "acs_ctrl=0x001d")),
            GOOD.replace(WITH, WITH.replace("missing=0x001d", "missing=0x0000")),
            GOOD.replace(EXPRESS, EXPRESS.replace("missing=0x001d", "missing=0x0000")),
            GOOD.replace(WITH, WITH.replace("acs_cap=0x005f", "acs_cap=0x0055")),
            GOOD.replace(WITH, WITH.replace("role=RootPort", "role=DownstreamPort")),
            GOOD.replace(WITH, WITH.replace("buses=1-1", "buses=0-0")),
            GOOD.replace(WITH, WITH.replace("buses=1-1", "buses=2-2")),
            GOOD.replace(EXPRESS, EXPRESS.replace("buses=3-3", "buses=1-1")),
            GOOD.replace(WITHOUT, WITHOUT.replace("buses=2-2", "buses=3-2")),
            GOOD.replace(WITH, WITH.replace("readonly=1", "readonly=0")),
            GOOD.replace(WITHOUT, WITHOUT.replace("acs=NoAcs", "acs=NotPcie")),
            GOOD.replace(WITH, WITH.replace(" acs_cap=0x005f acs_ctrl=0x0000 missing=0x001d", " ecam_refused=CacheableAlias")),
        ):
            with self.subTest(output=output):
                self.assertFalse(smoke.validate_ports(output))


class PathReportTests(unittest.TestCase):
    def test_the_qemu_path_report_passes(self):
        self.assertTrue(smoke.validate_paths(WITH_PATHS))

    def test_any_path_mismatch_fails(self):
        for output in (
            GOOD,
            WITH_PATHS.replace(PATH_WITH + "\n", ""),
            WITH_PATHS.replace(PATH_WITHOUT + "\n", ""),
            WITH_PATHS.replace(PATH_EXPRESS + "\n", ""),
            WITH_PATHS + PATH_WITH + "\n",
            WITH_PATHS.replace(smoke.PATHS + "\n", ""),
            WITH_PATHS + smoke.PATHS + "\n",
            WITH_PATHS.replace(smoke.PATHS, smoke.PATHS.replace("endpoints=3", "endpoints=2")),
            WITH_PATHS.replace(smoke.PATHS, smoke.PATHS.replace("isolating=0", "isolating=1")),
            WITH_PATHS.replace(smoke.PATHS, smoke.PATHS.replace("dma=0", "dma=1")),
            WITH_PATHS.replace(smoke.PATHS, smoke.PATHS.replace("windows_complete=1", "windows_complete=0")),
            WITH_PATHS.replace(PATH_WITH, PATH_WITH.replace("result=refused reason=AcsControlsMissing missing=0x001d", "result=isolating")),
            WITH_PATHS.replace(PATH_WITH, PATH_WITH.replace("missing=0x001d", "missing=0x0005")),
            WITH_PATHS.replace(PATH_WITHOUT, PATH_WITHOUT.replace("reason=NoAcs", "reason=PortUnreachable")),
            # The phantom state must come from each device's own registers.
            WITH_PATHS.replace(PATH_EXPRESS, PATH_EXPRESS.replace("phantom=disabled", "phantom=enabled")),
            WITH_PATHS.replace(PATH_EXPRESS, PATH_EXPRESS.replace("phantom=disabled", "phantom=conventional")),
            WITH_PATHS.replace(PATH_EXPRESS, PATH_EXPRESS.replace("phantom=disabled", "phantom=malformed")),
            WITH_PATHS.replace(PATH_WITH, PATH_WITH.replace("phantom=conventional", "phantom=disabled")),
            WITH_PATHS.replace(PATH_WITHOUT, PATH_WITHOUT.replace(" phantom=conventional", "")),
            WITH_PATHS.replace(PATH_WITHOUT, PATH_WITHOUT.replace("phantom=conventional", "phantom=absent")),
            # The refusals swapped between the two ports' buses.
            WITH_PATHS.replace("bdf=01:00.0", "bdf=XX").replace("bdf=02:00.0", "bdf=01:00.0").replace("bdf=XX", "bdf=02:00.0"),
            # The Express endpoint reported on the conventional EDU's bus.
            WITH_PATHS.replace("bdf=01:00.0", "bdf=XX").replace("bdf=03:00.0", "bdf=01:00.0").replace("bdf=XX", "bdf=03:00.0"),
            WITH_PATHS + "WOLFOS_PCIE_PATH_ERROR mapping_rollback\n",
        ):
            with self.subTest(output=output):
                self.assertFalse(smoke.validate_paths(output))


SLOT_LINES = [
    "WOLFOS_PCIE_SLOT bdf=00:10.0 secondary=1 presence=Empty hot_plug=1 link=Inactive hotplug_grant=0 removal=FunctionAnswers slot_written=0",
    "WOLFOS_PCIE_SLOT bdf=00:11.0 secondary=2 presence=Empty hot_plug=1 link=Inactive hotplug_grant=0 removal=FunctionAnswers slot_written=0",
    "WOLFOS_PCIE_SLOT bdf=00:12.0 secondary=3 presence=Empty hot_plug=1 link=Inactive hotplug_grant=0 removal=FunctionAnswers slot_written=0",
    "WOLFOS_PCIE_SLOTS bridges=3 reported=3 removed=0 slot_written=0",
]
FULL = GOOD + "\n".join(SLOT_LINES + [""])
EMPTY_PORTS = [WITH, WITH.replace("00:10.0", "00:11.0").replace("buses=1-1", "buses=2-5")]
EMPTY = "\n".join(["WOLFOS_BOOT_START", *EMPTY_PORTS,
                   "WOLFOS_PCIE_SLOT bdf=00:10.0 secondary=1 presence=Occupied hot_plug=1 link=Active hotplug_grant=1 removal=FunctionAnswers slot_written=0",
                   "WOLFOS_PCIE_SLOT bdf=00:11.0 secondary=2 presence=Empty hot_plug=1 link=Inactive hotplug_grant=1 removal=Removed slot_written=0",
                   "WOLFOS_PCIE_SLOTS bridges=2 reported=2 removed=1 slot_written=0", ""])


class SlotReportTests(unittest.TestCase):
    def test_the_qemu_slot_reports_pass(self):
        self.assertTrue(smoke.validate_slots(FULL, smoke.FULL_SLOTS))
        self.assertTrue(smoke.validate_slots(EMPTY, smoke.EMPTY_SLOTS))

    def test_the_machines_are_not_interchangeable(self):
        self.assertFalse(smoke.validate_slots(FULL, smoke.EMPTY_SLOTS))
        self.assertFalse(smoke.validate_slots(EMPTY, smoke.FULL_SLOTS))

    def test_any_slot_mismatch_fails(self):
        empty_line = "WOLFOS_PCIE_SLOT bdf=00:11.0 secondary=2 presence=Empty hot_plug=1 link=Inactive hotplug_grant=1 removal=Removed slot_written=0"
        empty_summary = "WOLFOS_PCIE_SLOTS bridges=2 reported=2 removed=1 slot_written=0"
        for output in (
            # Removal claimed without a grant, the grant missing where the
            # commit gave one, or the removal not counted.
            EMPTY.replace("hotplug_grant=1 removal=Removed", "hotplug_grant=0 removal=Removed"),
            EMPTY.replace("removal=Removed", "removal=Unprovable"),
            EMPTY.replace(empty_summary, empty_summary.replace("removed=1", "removed=0")),
            EMPTY.replace("Active hotplug_grant=1", "Active hotplug_grant=0"),
            # The empty slot read differently.
            EMPTY.replace("presence=Empty", "presence=Occupied"),
            EMPTY.replace("removal=Removed", "removal=SlotOccupied"),
            EMPTY.replace("removal=Removed", "removal=Unnumbered"),
            EMPTY.replace("presence=Empty", "presence=NoSlot"),
            EMPTY.replace("link=Inactive", "link=Active"),
            EMPTY.replace("link=Inactive", "link=NotReported"),
            EMPTY.replace("presence=Empty hot_plug=1", "presence=Empty hot_plug=0"),
            # The occupied slot's link read down, or not hot-plug capable.
            EMPTY.replace("link=Active", "link=Inactive"),
            EMPTY.replace("presence=Occupied hot_plug=1", "presence=Occupied hot_plug=0"),
            # The occupied slot read as empty or its device not answering.
            EMPTY.replace("presence=Occupied", "presence=Empty"),
            EMPTY.replace("removal=FunctionAnswers", "removal=Removed"),
            EMPTY.replace("removal=FunctionAnswers", "removal=Unprovable"),
            # A register written, a line lost or repeated, a wrong count.
            EMPTY.replace(empty_line, empty_line.replace("slot_written=0", "slot_written=1")),
            EMPTY.replace(empty_summary, empty_summary.replace("slot_written=0", "slot_written=1")),
            EMPTY.replace(empty_line + "\n", ""),
            EMPTY + empty_line + "\n",
            EMPTY.replace(empty_summary, empty_summary.replace("bridges=2", "bridges=3")),
            EMPTY + empty_summary + "\n",
            EMPTY.replace(empty_summary + "\n", ""),
            EMPTY + "WOLFOS_PCIE_SLOT_ERROR mapping_rollback\n",
            # The slot's secondary bus is not the one its port forwards.
            EMPTY.replace("secondary=2", "secondary=1"),
            EMPTY.replace("secondary=2", "secondary=3"),
            EMPTY.replace("secondary=1", "secondary=0").replace("buses=1-1", "buses=0-0"),
            # A port line missing or repeated.
            EMPTY.replace(EMPTY_PORTS[1] + "\n", ""),
            EMPTY + EMPTY_PORTS[0] + "\n",
            # A slot line for another bridge, or an extra one beside them.
            EMPTY.replace("bdf=00:11.0 secondary", "bdf=00:12.0 secondary"),
            EMPTY + empty_line.replace("00:11.0", "00:12.0") + "\n",
            EMPTY + "WOLFOS_PCIE_SLOT bdf=00:11.0 presence=Empty\n",
            # Trailing text after a line.
            EMPTY.replace(empty_line, empty_line + "1"),
            EMPTY.replace(empty_line, empty_line.replace("slot_written=0", "slot_written=01")),
            # A port line that only contains the report.
            EMPTY.replace(EMPTY_PORTS[1], "x" + EMPTY_PORTS[1]),
            # The subordinate bus in place of the secondary one.
            EMPTY.replace("secondary=2", "secondary=5"),
            # Two slots on one secondary bus.
            EMPTY.replace("buses=2-5", "buses=1-5").replace("secondary=2", "secondary=1"),
        ):
            with self.subTest(output=output):
                self.assertFalse(smoke.validate_slots(output, smoke.EMPTY_SLOTS))

    def test_the_second_machine_has_one_empty_root_port_with_a_slot(self):
        devices = smoke.EMPTY_SLOT_DEVICES
        ports = [devices[i + 1] for i in range(0, len(devices), 2) if devices[i + 1].startswith("pcie-root-port")]
        self.assertEqual(len(ports), 2)
        self.assertTrue(all("slot=" in port and "hotplug=off" not in port for port in ports))
        self.assertEqual([d for d in devices if d.startswith("edu")], ["edu,bus=rp0,addr=0"])
        self.assertFalse(any("bus=rp1" in d for d in devices))
        # Without this, q35's ACPI bridge hotplug takes the cold plug and
        # the EDU's slot would read empty too.
        self.assertIn("ICH9-LPC.acpi-pci-hotplug-with-bridge-support=off", devices)

    def test_main_fails_unless_both_machines_report_their_slots(self):
        def run(outputs):
            calls = iter(outputs)
            with mock.patch.object(smoke, "boot", side_effect=lambda *a: next(calls)), \
                    mock.patch.object(smoke, "validate_ecam_probe", return_value=True), \
                    mock.patch.object(smoke, "validate_mcfg_ownership", return_value=True), \
                    mock.patch.object(smoke, "validate_ports", return_value=True), \
                    mock.patch.object(smoke, "validate_paths", return_value=True), \
                    mock.patch.object(smoke, "validate_osc", return_value=True), \
                    mock.patch.object(smoke.shutil, "which", return_value="/usr/bin/qemu"), \
                    mock.patch.object(smoke.sys, "argv", ["smoke", __file__]), \
                    mock.patch("builtins.print"):
                return smoke.main()

        boot_ok = ("WOLFOS_BOOT_OK\n" + smoke.NO_NONZERO_SEGMENTS + "\n"
                   + smoke.NO_NONZERO_ISOLATION + "\n")
        self.assertEqual(run([(boot_ok + FULL, 33), (boot_ok + EMPTY, 33)]), 0)
        for outputs in (
            [(boot_ok + GOOD, 33), (boot_ok + EMPTY, 33)],
            [(boot_ok + FULL, 33), (boot_ok + FULL, 33)],
            [(boot_ok + FULL, 33), (EMPTY, 33)],
            [(boot_ok + FULL, 33), ("WOLFOS_BOOT_OK\n" + EMPTY, 33)],
            [(boot_ok + FULL, 33), (boot_ok + EMPTY, 1)],
            [(boot_ok + FULL, 1), (boot_ok + EMPTY, 33)],
            [None],
            [(boot_ok + FULL, 33), None],
        ):
            with self.subTest(outputs=outputs):
                self.assertEqual(run(outputs), 1)


class OscReportTests(unittest.TestCase):
    def test_the_qemu_osc_reports_pass(self):
        for expected in (smoke.OSC_ACPI_HOTPLUG, smoke.OSC_NATIVE):
            output = "\n".join([smoke.OSC_TABLE, expected, ""])
            self.assertTrue(smoke.validate_osc(output, expected))

    def test_any_osc_mismatch_fails(self):
        good = "\n".join([smoke.OSC_TABLE, smoke.OSC_NATIVE, ""])
        for output in (
            good.replace("native_hotplug=1", "native_hotplug=0"),
            good.replace("committed=1", "committed=0"),
            good.replace("commit_status=0x0", "commit_status=0x10"),
            good.replace("commit_granted=0x11", "commit_granted=0x10"),
            good.replace(" commit_status=0x0 commit_granted=0x11", ""),
            good.replace("granted=0x11", "granted=0x10"),
            good.replace("status=0x1 ", "status=0x11 "),
            good.replace("buses=0-255", "buses=0-127"),
            good.replace("bridges=1", "bridges=2"),
            good.replace("status=read", "status=unreadable"),
            good.replace(smoke.OSC_TABLE + "\n", ""),
            good.replace(smoke.OSC_NATIVE + "\n", ""),
            good + smoke.OSC_NATIVE + "\n",
            good + smoke.OSC_TABLE + "\n",
            good.replace("query=1", "query=0"),
        ):
            with self.subTest(output=output):
                self.assertFalse(smoke.validate_osc(output, smoke.OSC_NATIVE))
        # The machines differ: each line fails the other's check.
        acpi = "\n".join([smoke.OSC_TABLE, smoke.OSC_ACPI_HOTPLUG, ""])
        self.assertFalse(smoke.validate_osc(acpi, smoke.OSC_NATIVE))
        self.assertFalse(smoke.validate_osc(good, smoke.OSC_ACPI_HOTPLUG))

class SegmentInventoryTests(unittest.TestCase):
    def test_no_nonzero_segment_scans_are_explicit(self):
        good = smoke.NO_NONZERO_SEGMENTS + "\n" + smoke.NO_NONZERO_ISOLATION + "\n"
        self.assertTrue(smoke.validate_single_segment_inventory(good))
        for bad in (
            "",
            good + good,
            good.replace("status=none", "status=complete"),
            good.replace("probes=0", "probes=1"),
            good.replace("dma_authorized=0", "dma_authorized=1"),
            good + "WOLFOS_PCI_SEGMENT_FUNCTION bdf=0001:00:00.0\n",
            good + "WOLFOS_PCI_SEGMENT_SCAN_STOP reason=refused\n",
            smoke.NO_NONZERO_SEGMENTS + "\n",
            good.replace("classified=0", "classified=1"),
            good.replace("omitted=0", "omitted=1"),
            good.replace("permits=0", "permits=1"),
            good + "WOLFOS_DMA_SEGMENT_ISOLATION_ERROR inconsistent_inventory\n",
            good + "WOLFOS_DMA_SEGMENT_ISOLATION bdf=0001:00:00.0\n",
        ):
            with self.subTest(output=bad):
                self.assertFalse(smoke.validate_single_segment_inventory(bad))


if __name__ == "__main__":
    unittest.main()
