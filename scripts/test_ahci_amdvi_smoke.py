#!/usr/bin/env python3
import unittest

from ahci_amdvi_smoke import check_evidence

# The serial lines of a passing run under QEMU 8.2.2, from the EDU proof's
# verified shutdown to the end of boot.
PASSING = "\r\n".join([
    'WOLFOS_QEMU_AMDVI_SHUTDOWN_VERIFIED base=0xfed80000 tokens_revoked=1 live_frames=0',
    'WOLFOS_QEMU_AMDVI_MMIO_OK ivrs_scope=1 volatile=1 uc_nx=1 mapping_rollback=1 commands=1 invalidation=1 completion=1 authorized_dma=1 revoked_dma_denied=1 event_log_clean=1 control_restore=1 iommu_enabled=0 command_buffer_enabled=0 event_log_enabled=0 bus_master=0',
    'WOLFOS_AHCI_AMDVI_BEGIN bdf=00:1f.2 unit=0xfed80000 efr=0x29d3 control=0x0 status=0x0 idle=1 iova_base=0x4000000000 other_bus_masters_stopped=0',
    'WOLFOS_QEMU_AMDVI_DEFAULT_DENY covered=256 blocked=255 installed=1 untranslated=0',
    'WOLFOS_QEMU_AMDVI_INTERRUPT_DEFAULT_BLOCK table=0x7f000 len_field=9 entries=512 zeroed=1 covered=256 blocking=255 own=0 untranslated=1 ahci_on_blocking=1 before_enable=1',
    'WOLFOS_QEMU_AMDVI_INTERRUPT_EXEMPT device_id=0xa0 source=ivrs_ioapic iv=0',
    'WOLFOS_AHCI_AMDVI_UNIT base=0xfed80000 device_table=0x76000 root=0x78000 domain=1 reclaimed=1 enabled=1',
    'WOLFOS_QEMU_AMDVI_SUBMIT command=driver_invalidate_device_table completion_wait=1 tail=0x20',
    'WOLFOS_QEMU_AMDVI_DOMAIN_INVALIDATED request=driver_publish domain=1 sealed=1 recorded=1',
    'WOLFOS_QEMU_AMDVI_DOMAIN_INVALIDATED request=driver_publish domain=1 sealed=1 recorded=1',
    'WOLFOS_QEMU_AMDVI_DOMAIN_INVALIDATED request=driver_publish domain=1 sealed=1 recorded=1',
    'WOLFOS_QEMU_AMDVI_DOMAIN_INVALIDATED request=driver_publish domain=1 sealed=1 recorded=1',
    'WOLFOS_QEMU_AMDVI_DOMAIN_INVALIDATED request=driver_publish domain=1 sealed=1 recorded=1',
    'WOLFOS_QEMU_AMDVI_DOMAIN_INVALIDATED request=driver_publish domain=1 sealed=1 recorded=1',
    'WOLFOS_QEMU_AMDVI_DOMAIN_INVALIDATED request=driver_revoke domain=1 sealed=1 recorded=1',
    'WOLFOS_QEMU_AMDVI_DOMAIN_INVALIDATED request=driver_revoke domain=1 sealed=1 recorded=1',
    'WOLFOS_QEMU_AMDVI_DOMAIN_INVALIDATED request=driver_revoke domain=1 sealed=1 recorded=1',
    'WOLFOS_QEMU_AMDVI_DOMAIN_INVALIDATED request=driver_revoke domain=1 sealed=1 recorded=1',
    'WOLFOS_QEMU_AMDVI_DOMAIN_INVALIDATED request=driver_revoke domain=1 sealed=1 recorded=1',
    'WOLFOS_QEMU_AMDVI_DOMAIN_INVALIDATED request=driver_revoke domain=1 sealed=1 recorded=1',
    'WOLFOS_AHCI_IOMMU_DRIVER_OK version=0x00010000 serial="wolfos-ahci0" sectors=2048 s64a=1 disk_port=0 implemented=0x3f atapi_ports=1 tail_lba=2040 write_lba=8 flush=1 write_readback=1 batch_depth=4 out_of_range_status=0x41 out_of_range_error=0x04 recovered=1 slot_reads=35 slots_used=16 commands=49 stopped=1 ahci_mode_was_on=1 mapped=6 read_only=1 write_only=3 read_write=2 faults_during_io=0',
    'WOLFOS_AHCI_AMDVI_OK bdf=00:1f.2 unit=0xfed80000 domain=1 canary=0x80000 bypass_status=0x0 bypass_events=0 canary_intact=1 read_after_bypass=1 revoked_iova=0x4000004000 revoke_status=0x0 revoke_events=0 revoked_frame_intact=1 sealed_publishes=6 sealed_revocations=6 detached=1 id_released=1 unit_shutdown_verified=1 bus_master_left=0 frames_returned=1 unmapped=1',
    'WOLFOS_PMM_AUDIT_OK total_frames=124064 metadata_frames=4 allocated_frames=12 free_frames=124048 marked_frames=16 bitmap_bytes=15508',
    'WOLFOS_BOOT_OK',
]) + "\r\n"


class AhciAmdViEvidenceTest(unittest.TestCase):
    def test_a_passing_run_is_accepted(self):
        self.assertIsNone(check_evidence(PASSING))

    def test_an_error_or_kept_frames_fail(self):
        self.assertIn("forbidden", check_evidence(PASSING + "WOLFOS_AHCI_AMDVI_ERROR reason=event_during_translated_io\r\n"))
        self.assertIn("forbidden", check_evidence(PASSING + "WOLFOS_AHCI_AMDVI_FRAMES_KEPT driver=6 unit=11 bus_master_left=0\r\n"))

    def test_the_proof_must_follow_the_edu_proof_on_the_same_unit(self):
        self.assertIn("EDU", check_evidence(PASSING.replace("WOLFOS_QEMU_AMDVI_MMIO_OK", "WOLFOS_QEMU_AMDVI_MMIO")))
        self.assertIn("claim the unit", check_evidence(PASSING.replace("UNIT base=0xfed80000", "UNIT base=0xfed90000")))

    def test_every_frame_needs_a_sealed_publish_and_revocation(self):
        once = PASSING.replace("request=driver_publish domain=1 sealed=1 recorded=1\r\n", "", 1)
        self.assertIn("sealed", check_evidence(once))
        self.assertIn("revocations", check_evidence(PASSING.replace("sealed_revocations=6", "sealed_revocations=5")))

    def test_the_device_table_must_name_this_controller(self):
        self.assertIn("audited", check_evidence(PASSING.replace("ahci_on_blocking=1", "nvme_on_blocking=1")))

    def test_the_driver_line_is_checked_as_behind_vtd(self):
        self.assertIn("commands", check_evidence(PASSING.replace("commands=49", "commands=48")))
        self.assertIn("6 frames", check_evidence(PASSING.replace("read_only=1 write_only=3 read_write=2", "read_only=0 write_only=3 read_write=3")))

    def test_the_revoked_address_must_be_the_scratch_buffers(self):
        self.assertIn("revoked address", check_evidence(PASSING.replace("revoked_iova=0x4000004000", "revoked_iova=0x4000003000")))

    def test_boot_must_finish_after_the_proof(self):
        self.assertIn("BOOT_OK", check_evidence(PASSING.replace("WOLFOS_BOOT_OK", "")))


if __name__ == "__main__":
    unittest.main()
