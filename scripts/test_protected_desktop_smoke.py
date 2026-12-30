"""The protected desktop's validators against real logs and changed ones."""
import unittest

import protected_desktop_smoke as smoke

WHOLE = """\
WOLFOS_DEVICES_BEGIN unit=0xfed90000 version=0x10 cap=0xd2008c222f0686 ecap=0xf00f4a mgaw=48 fault_records=1 bus_masters_stopped=2 attached=0 te=1 ir=1
WOLFOS_DEVICE_ATTACHED name=nvme bdf=00:02.0 sid=0x0010 domain=1 iova_base=0x4000000000 mapped=14 read_only=5 write_only=8 read_write=1 isolation=111111 permits=1
WOLFOS_DEVICE_ATTACHED name=e1000e bdf=00:03.0 sid=0x0018 domain=2 iova_base=0x4040000000 mapped=14 read_only=2 write_only=10 read_write=2 isolation=111111 permits=1
WOLFOS_DEVICE_ATTACHED name=hda bdf=00:04.0 sid=0x0020 domain=3 iova_base=0x4080000000 mapped=15 read_only=8 write_only=7 read_write=0 isolation=111111 permits=1
WOLFOS_DESKTOP_READY width=800 height=600 at=240,100 terminal=100,111 monitor=587,56 settings=320,185 keyboard=ps2-irq1 pointer=ps2-irq12 layout=tr-q focus=terminal
WOLFOS_APP_EXIT name=record pid=2 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=299 ticks=1 frames_freed=9 pmm_no_leak=1
WOLFOS_APP_EXIT name=fetch pid=3 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=245 ticks=0 frames_freed=8 pmm_no_leak=1
WOLFOS_APP_EXIT name=play pid=1 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=1319 ticks=1 frames_freed=16 pmm_no_leak=1
WOLFOS_DESKTOP_STACK deepest_kib=130 of=256
WOLFOS_DESKTOP_HALT
WOLFOS_DEVICE_OK name=hda domain=3 unmapped_denied=1 neighbour_denied=1 revoked_denied=1 overflow=0 read_after_fault=1 mappings_revoked=15 detached=1 bus_master_left=0 records=3
WOLFOS_DEVICE_OK name=e1000e domain=2 unmapped_denied=1 neighbour_denied=1 revoked_denied=1 overflow=0 read_after_fault=1 mappings_revoked=14 detached=1 bus_master_left=0 records=3
WOLFOS_DEVICE_OK name=nvme domain=1 unmapped_denied=1 neighbour_denied=0 revoked_denied=1 overflow=0 read_after_fault=1 mappings_revoked=14 detached=1 bus_master_left=0 records=2
WOLFOS_DEVICES_OK served=3 iotlb_queued=86 iotlb_register=0 iec_queued=1 iqa_latched=1 canary_intact=1 te=0 ir=0
WOLFOS_DEVICES_RETURNED frames=1 unit_unmapped=1 page_tables_kept=1
"""
AMD = """\
WOLFOS_DEVICES_BEGIN unit=0xfed80000 family=amdvi efr=0x29d3 covered=256 blocked=256 bus_masters_stopped=3 attached=0 te=1 ir=1
WOLFOS_DEVICE_ATTACHED name=xhci bdf=00:03.0 sid=0x0018 domain=1 iova_base=0x4000000000 mapped=133 read_only=41 write_only=84 read_write=8 isolation=111111 permits=1
WOLFOS_DEVICE_ATTACHED name=nvme bdf=00:04.0 sid=0x0020 domain=2 iova_base=0x4040000000 mapped=14 read_only=5 write_only=8 read_write=1 isolation=111111 permits=1
WOLFOS_DEVICE_ATTACHED name=e1000e bdf=00:05.0 sid=0x0028 domain=3 iova_base=0x4080000000 mapped=14 read_only=2 write_only=10 read_write=2 isolation=111111 permits=1
WOLFOS_DEVICE_ATTACHED name=hda bdf=00:06.0 sid=0x0030 domain=4 iova_base=0x40c0000000 mapped=15 read_only=8 write_only=7 read_write=0 isolation=111111 permits=1
WOLFOS_DESKTOP_READY width=1280 height=800 at=0,0 terminal=340,211 monitor=1067,56 settings=560,235 keyboard=ps2-irq1 pointer=ps2-irq12 layout=tr-q focus=terminal
WOLFOS_APP_EXIT name=fetch pid=1 exit=0 cpl3=1 own_cr3=1 preemptive=1 syscalls=158 ticks=0 frames_freed=9 pmm_no_leak=1
WOLFOS_DESKTOP_STACK deepest_kib=130 of=256
WOLFOS_DESKTOP_HALT
WOLFOS_DEVICE_OK name=hda domain=4 unmapped_denied=1 neighbour_denied=1 revoked_denied=1 overflow=0 read_after_fault=1 mappings_revoked=15 detached=1 bus_master_left=0 records=0
WOLFOS_DEVICE_OK name=e1000e domain=3 unmapped_denied=1 neighbour_denied=1 revoked_denied=1 overflow=0 read_after_fault=1 mappings_revoked=14 detached=1 bus_master_left=0 records=0
WOLFOS_DEVICE_OK name=nvme domain=2 unmapped_denied=1 neighbour_denied=1 revoked_denied=1 overflow=0 read_after_fault=1 mappings_revoked=14 detached=1 bus_master_left=0 records=0
WOLFOS_DEVICE_OK name=xhci domain=1 unmapped_denied=1 neighbour_denied=0 revoked_denied=1 overflow=0 read_after_fault=1 mappings_revoked=133 detached=1 bus_master_left=0 records=0
WOLFOS_DEVICES_OK served=4 family=amdvi domain_flushes=352 canary_intact=1 te=0 ir=0
WOLFOS_DEVICES_RETURNED frames=1 unit_unmapped=1 page_tables_kept=1
"""
LEFT_OUT = """\
WOLFOS_DEVICES_BEGIN unit=0xfed90000 version=0x10 cap=0xd2008c222f0686 ecap=0xf00f4a mgaw=48 fault_records=1 bus_masters_stopped=1 attached=0 te=1 ir=1
WOLFOS_DEVICE_ATTACHED name=ahci bdf=00:1f.2 sid=0x00fa domain=1 iova_base=0x4000000000 mapped=12 read_only=4 write_only=6 read_write=2 isolation=111111 permits=1
WOLFOS_DEVICE_LEFT_OUT name=ahci reason=no_sata_disk
WOLFOS_DEVICE_ATTACHED name=hda bdf=00:02.0 sid=0x0010 domain=1 iova_base=0x4000000000 mapped=15 read_only=8 write_only=7 read_write=0 isolation=111111 permits=1
WOLFOS_DEVICE_LEFT_OUT name=hda reason=not_synthetic_capture_codec
WOLFOS_DESKTOP_READY width=800 height=600 at=240,100 terminal=100,111 monitor=587,56 settings=320,185 keyboard=ps2-irq1 pointer=ps2-irq12 layout=tr-q focus=terminal
WOLFOS_DESKTOP_STACK deepest_kib=130 of=256
WOLFOS_DESKTOP_HALT
WOLFOS_DEVICES_OK served=0 iotlb_queued=54 iotlb_register=0 iec_queued=1 iqa_latched=1 canary_intact=1 te=0 ir=0
WOLFOS_DEVICES_RETURNED frames=1 unit_unmapped=1 page_tables_kept=1
"""
UNPROTECTED = """\
WOLFOS_DEVICES_NOT_USED reason=no_single_remapping_unit
WOLFOS_DESKTOP_READY width=800 height=600 at=240,100 terminal=100,111 monitor=587,56 settings=320,185 keyboard=ps2-irq1 pointer=ps2-irq12 layout=tr-q focus=terminal
WOLFOS_DESKTOP_STACK deepest_kib=130 of=256
WOLFOS_DESKTOP_HALT
WOLFOS_DEVICES_NONE
"""
DEVICES = ("nvme", "e1000e", "hda")
REASONS = {"ahci": "no_sata_disk", "hda": "not_synthetic_capture_codec"}


class OutputTests(unittest.TestCase):
    def changed(self, check, log, changes):
        for old, new in changes:
            with self.subTest(old=old, new=new):
                self.assertIn(old, log)
                self.assertIsNotNone(check(log.replace(old, new, 1)))

    def test_the_real_logs(self):
        self.assertIsNone(smoke.check_output(WHOLE, DEVICES))
        self.assertIsNone(smoke.check_left_out(LEFT_OUT, REASONS))
        self.assertIsNone(smoke.check_unprotected(UNPROTECTED))

    def test_every_device_must_be_apart_and_probed(self):
        check = lambda log: smoke.check_output(log, DEVICES)
        self.assertIsNotNone(smoke.check_output(WHOLE, DEVICES[:2]))
        self.assertIsNotNone(smoke.check_output(WHOLE, ("nvme", "hda", "e1000e")))
        self.changed(check, WHOLE, (
            ("domain=2 iova", "domain=1 iova"), ("iova_base=0x4080000000", "iova_base=0x4040000000"),
            ("sid=0x0018", "sid=0x0010"), ("isolation=111111", "isolation=110111"), ("permits=1", "permits=0"),
            ("read_only=8 write_only=7", "read_only=7 write_only=8"), ("unmapped_denied=1", "unmapped_denied=0"),
            ("neighbour_denied=1", "neighbour_denied=0"), ("revoked_denied=1", "revoked_denied=0"),
            ("mappings_revoked=14", "mappings_revoked=13"), ("detached=1", "detached=0"),
            ("bus_master_left=0", "bus_master_left=1"), ("records=3", "records=2"), ("served=3", "served=2"), ("iotlb_queued=86", "iotlb_queued=73"),
            ("te=0 ir=0", "te=1 ir=0"), ("frames=1", "frames=0"), ("attached=0 te=1 ir=1", "attached=0 te=1 ir=0"),
            ("WOLFOS_DESKTOP_HALT\n", ""), ("pmm_no_leak=1", "pmm_no_leak=0"), ("deepest_kib=130", "deepest_kib=161"),
            ("WOLFOS_DESKTOP_STACK deepest_kib=130 of=256\n", ""),
        ))

    def test_an_amd_unit_is_known_by_its_own_lines(self):
        devices = ("xhci", "nvme", "e1000e", "hda")
        self.assertIsNone(smoke.check_output(AMD, devices, amd=True))
        self.assertIsNotNone(smoke.check_output(AMD, devices))
        self.assertIsNotNone(smoke.check_output(WHOLE, DEVICES, amd=True))
        self.changed(lambda log: smoke.check_output(log, devices, amd=True), AMD, (
            ("blocked=256", "blocked=255"), ("isolation=111111", "isolation=110111"), ("te=0 ir=0", "te=1 ir=0"),
            ("domain_flushes=352", "domain_flushes=351"), ("neighbour_denied=1", "neighbour_denied=0"),
            ("revoked_denied=1", "revoked_denied=0"), ("records=0", "records=3"), ("canary_intact=1", "canary_intact=0"),
        ))

    def test_the_desktop_runs_inside_every_domain(self):
        ready = next(line for line in WHOLE.splitlines() if line.startswith("WOLFOS_DESKTOP_READY "))
        early = ready + "\n" + WHOLE.replace(ready + "\n", "")
        self.assertIsNotNone(smoke.check_output(early, DEVICES))

    def test_forbidden_lines(self):
        for marker in smoke.FORBIDDEN:
            with self.subTest(marker=marker):
                self.assertIsNotNone(smoke.check_output(WHOLE + marker + "\n", DEVICES))
                self.assertIsNotNone(smoke.check_left_out(LEFT_OUT + marker + "\n", REASONS))

    def test_a_device_left_out_says_why(self):
        self.assertIsNotNone(smoke.check_left_out(LEFT_OUT, {**REASONS, "ahci": "no_link"}))
        self.changed(lambda log: smoke.check_left_out(log, REASONS), LEFT_OUT, (
            ("served=0", "served=1"), ("iotlb_queued=54", "iotlb_queued=52"), ("WOLFOS_DESKTOP_HALT\n", ""),
            ("WOLFOS_DEVICE_LEFT_OUT name=hda", "WOLFOS_DEVICE_LEFT_OUT name=nvme"),
        ))
        self.assertIsNotNone(smoke.check_output(LEFT_OUT, ("ahci", "hda")))

    def test_nothing_is_used_without_a_unit(self):
        self.changed(smoke.check_unprotected, UNPROTECTED, (
            ("WOLFOS_DEVICES_NONE", ""), ("no_single_remapping_unit", "unit_already_active"),
        ))
        for marker in ("WOLFOS_DEVICE_ATTACHED name=nvme", "WOLFOS_DISK_FOUND bus=nvme", "WOLFOS_NET_ONLINE address="):
            self.assertIsNotNone(smoke.check_unprotected(UNPROTECTED + marker + "\n"))


if __name__ == "__main__":
    unittest.main()
