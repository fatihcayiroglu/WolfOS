#!/usr/bin/env python3
"""The desktop disk proof's checks refuse what they must."""
import unittest

import desktop_disk_iommu_smoke as smoke

# The third boot's lines on QEMU 8.2.2, where one write was refused.
GOOD = {
    "nvme": """WOLFOS_NVME_IOMMU_BEGIN bdf=00:02.0 unit=0xfed90000 version=0x10 cap=0xd2008c222f0686 ecap=0xf00f4a mgaw=48 scope=device domain=1 iova_base=0x4000000000 other_bus_masters_stopped=1 fault_records=1
WOLFOS_DISK_FOUND bus=nvme sectors=16384 dma=1
WOLFOS_DESKTOP_FILES volume=wolffs storage=disk generation=7 files=4 free_kib=8180
WOLFOS_DESKTOP_READY width=800 height=600 at=240,100 terminal=100,111 monitor=587,56 settings=320,185 keyboard=ps2-irq1 pointer=ps2-irq12 layout=us focus=terminal
WOLFOS_DESKTOP_COMMAND name=disk_check
WOLFOS_DESKTOP_COMMAND name=echo
WOLFOS_DESKTOP_COMMAND name=echo
WOLFOS_DESKTOP_FILES_CHANGED files=5 generation_advanced=1
WOLFOS_DESKTOP_COMMAND name=disk_check
WOLFOS_DESKTOP_COMMAND name=halt
WOLFOS_DESKTOP_HALT
WOLFOS_DISK_DESKTOP_OK reads=47 writes=3 through=1 flushes=2 refused=1 cancelled=0
WOLFOS_NVME_IOMMU_DESKTOP_OK blocks=16384 admin_commands=6 io_commands=57 shutdown=1 controller_was_enabled=1 mapped=14 read_only=5 write_only=8 read_write=1 faults_during_io=0
WOLFOS_NVME_IOMMU_OK bdf=00:02.0 sid=0x0010 canary=0x7d000 bypass_fault=1 bypass_reason=5 bypass_status=0x0 bypass_overflow=0 canary_intact=1 read_after_fault=1 revoked_iova=0x4000006000 revoke_fault=1 revoke_status=0x0 revoke_overflow=0 revoked_frame_intact=1 faults_after_shutdown=0 mappings_revoked=14 te=0 bus_master_left=0 frames_returned=1 tables_returned=1 unmapped=1
WOLFOS_NVME_IOMMU_ISOLATION bdf=00:02.0 before=000000 live=110111 live_permits=0 live_missing=interrupt_remapping_enabled gate=111111 gate_permits=1 gate_missing=none remapping_through_io=1 iotlb_queued=14 iotlb_register=14 iec_queued=1 remapping_off=1 iqa_latched=1 after=100000 after_permits=0
""",
    "ahci": """WOLFOS_AHCI_IOMMU_BEGIN bdf=00:1f.2 unit=0xfed90000 version=0x10 cap=0xd2008c222f0686 ecap=0xf00f4a mgaw=48 scope=device domain=1 iova_base=0x4000000000 other_bus_masters_stopped=0 fault_records=1
WOLFOS_DISK_FOUND bus=ahci sectors=16384 dma=1
WOLFOS_DESKTOP_FILES volume=wolffs storage=disk generation=7 files=4 free_kib=8180
WOLFOS_DESKTOP_READY width=800 height=600 at=240,100 terminal=100,111 monitor=587,56 settings=320,185 keyboard=ps2-irq1 pointer=ps2-irq12 layout=us focus=terminal
WOLFOS_DESKTOP_COMMAND name=disk_check
WOLFOS_AHCI_COMMAND_REFUSED is=0x40000000 status=0x41 error=0x04
WOLFOS_DESKTOP_COMMAND name=echo
WOLFOS_DESKTOP_COMMAND name=echo
WOLFOS_DESKTOP_FILES_CHANGED files=5 generation_advanced=1
WOLFOS_DESKTOP_COMMAND name=disk_check
WOLFOS_DESKTOP_COMMAND name=halt
WOLFOS_DESKTOP_HALT
WOLFOS_DISK_DESKTOP_OK reads=47 writes=3 through=1 flushes=2 refused=1 cancelled=0
WOLFOS_AHCI_IOMMU_DESKTOP_OK version=0x00010000 serial="WOLFDESK" s64a=1 implemented=0x3f atapi_ports=1 blocks=16384 disk_port=0 io_commands=58 stopped=1 ahci_mode_was_on=1 mapped=12 read_only=4 write_only=6 read_write=2 faults_during_io=0
WOLFOS_AHCI_IOMMU_OK bdf=00:1f.2 sid=0x00fa canary=0x7b000 bypass_fault=1 bypass_reason=5 bypass_status=0x0 bypass_overflow=0 canary_intact=1 read_after_fault=1 revoked_iova=0x4000004000 revoke_fault=1 revoke_status=0x0 revoke_overflow=0 revoked_frame_intact=1 faults_after_shutdown=0 mappings_revoked=12 te=0 bus_master_left=0 frames_returned=1 tables_returned=1 unmapped=1
WOLFOS_AHCI_IOMMU_ISOLATION bdf=00:1f.2 before=000000 live=110111 live_permits=0 live_missing=interrupt_remapping_enabled gate=111111 gate_permits=1 gate_missing=none remapping_through_io=1 iotlb_queued=12 iotlb_register=12 iec_queued=1 remapping_off=1 iqa_latched=1 after=100000 after_permits=0
""",
}


def problem(kind, output, files=4, refused=1):
    return smoke.check_mount(kind, output, files) or smoke.check_halted(kind, output, refused)


class OutputTests(unittest.TestCase):
    def test_the_real_logs(self):
        for kind, log in GOOD.items():
            self.assertIsNone(problem(kind, log))

    def test_every_change_that_matters_is_refused(self):
        for kind, log in GOOD.items():
            self.assertIsNotNone(problem(kind, log, files=5))
            self.assertIsNotNone(problem(kind, log, files=None))
            self.assertIsNotNone(problem(kind, log, refused=0))
            other = "ahci" if kind == "nvme" else "nvme"
            self.assertIsNotNone(problem(other, log))
            for old, new in (("storage=disk", "storage=ram"), ("dma=1", "dma=0"), ("sectors=16384", "sectors=16383"),
                             ("layout=us", "layout=tr-q"), ("reads=47", "reads=48"), ("flushes=2", "flushes=0"),
                             ("WOLFOS_DISK_DESKTOP_OK", "WOLFOS_DISK_DESKTOP"), ("faults_during_io=0", "faults_during_io=1"),
                             ("read_write=", "read_write=1"), ("bypass_fault=1", "bypass_fault=0"),
                             ("revoke_fault=1", "revoke_fault=0"), ("after_permits=0", "after_permits=1"),
                             ("blocks=16384", "blocks=16383")):
                with self.subTest(kind=kind, new=new):
                    self.assertIn(old, log)
                    self.assertIsNotNone(problem(kind, log.replace(old, new, 1)))
            for marker in smoke.FORBIDDEN:
                self.assertIsNotNone(problem(kind, log + marker + "\n"))

    def test_a_flush_or_a_write_through_the_cache_is_needed(self):
        log = GOOD["nvme"]
        count = log.replace("through=1 flushes=2", "through=0 flushes=0")
        self.assertIn("disk summary", problem("nvme", count))
        self.assertIn("disk summary", problem("nvme", log.replace("through=1", "through=4")))
        # Two commands fewer than the controller got, but no complaint about the flushes.
        self.assertNotIn("disk summary", problem("nvme", log.replace("flushes=2", "flushes=0")))

    def test_a_blank_disk_is_left_alone(self):
        log = GOOD["nvme"].replace("storage=disk", "storage=ram").replace("layout=us", "layout=tr-q")
        self.assertIsNotNone(smoke.check_mount("nvme", log, None))
        self.assertIsNone(smoke.check_mount("nvme", log + "WOLFOS_DISK_NOT_MOUNTED reason=Fs(NotFormatted)\n", None))


if __name__ == "__main__":
    unittest.main()
