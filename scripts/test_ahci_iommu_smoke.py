#!/usr/bin/env python3
import unittest

from ahci_iommu_smoke import check_evidence

# The serial lines of a passing run under QEMU 8.2.2.
PASSING = "\r\n".join([
    "WOLFOS_AHCI_IOMMU_BEGIN bdf=00:1f.2 unit=0xfed90000 version=0x10 cap=0xd2008c222f0686 ecap=0xf00f4a mgaw=48 scope=device domain=1 iova_base=0x4000000000 other_bus_masters_stopped=0 fault_records=1",
    "WOLFOS_AHCI_IOMMU_DRIVER_OK version=0x00010000 serial=\"wolfos-ahci0\" sectors=2048 s64a=1 disk_port=0 implemented=0x3f atapi_ports=1 tail_lba=2040 write_lba=8 flush=1 write_readback=1 batch_depth=4 out_of_range_status=0x41 out_of_range_error=0x04 recovered=1 slot_reads=35 slots_used=16 commands=49 stopped=1 ahci_mode_was_on=1 mapped=6 read_only=1 write_only=3 read_write=2 faults_during_io=0",
    "WOLFOS_AHCI_IOMMU_OK bdf=00:1f.2 sid=0x00fa canary=0x77000 bypass_fault=1 bypass_reason=5 bypass_status=0x0 bypass_overflow=0 canary_intact=1 read_after_fault=1 revoked_iova=0x4000004000 revoke_fault=1 revoke_status=0x0 revoke_overflow=0 revoked_frame_intact=1 faults_after_shutdown=0 mappings_revoked=6 te=0 bus_master_left=0 frames_returned=1 tables_returned=1 unmapped=1",
    "WOLFOS_AHCI_IOMMU_ISOLATION bdf=00:1f.2 before=000000 live=110111 live_permits=0 live_missing=interrupt_remapping_enabled gate=111111 gate_permits=1 gate_missing=none remapping_through_io=1 iotlb_queued=6 iotlb_register=6 iec_queued=1 remapping_off=1 iqa_latched=1 after=100000 after_permits=0",
    "WOLFOS_BOOT_OK",
]) + "\r\n"


class AhciIommuEvidenceTest(unittest.TestCase):
    def test_a_passing_run_is_accepted(self):
        self.assertIsNone(check_evidence(PASSING))

    def test_a_fault_during_the_driver_proof_or_a_refused_command_fails(self):
        self.assertIn("forbidden", check_evidence(PASSING + "WOLFOS_AHCI_IOMMU_ERROR reason=fault_during_translated_io\r\n"))
        self.assertIn("forbidden", check_evidence(PASSING + "WOLFOS_AHCI_COMMAND_REFUSED command=0x25\r\n"))

    def test_the_bypass_probe_must_be_a_denied_write_by_the_hba(self):
        self.assertIn("reason", check_evidence(PASSING.replace("bypass_reason=5", "bypass_reason=6")))
        self.assertIn("source-id", check_evidence(PASSING.replace("sid=0x00fa", "sid=0x0010")))

    def test_the_revoked_address_must_be_the_scratch_buffers(self):
        self.assertIn("revoked address", check_evidence(PASSING.replace("revoked_iova=0x4000004000", "revoked_iova=0x4000003000")))

    def test_every_frame_needs_least_access_and_a_revocation(self):
        self.assertIn("6 frames", check_evidence(PASSING.replace("read_only=1 write_only=3 read_write=2", "read_only=0 write_only=3 read_write=3")))
        self.assertIn("mappings revoked", check_evidence(PASSING.replace("mappings_revoked=6", "mappings_revoked=5")))

    def test_the_gate_must_hold_every_property(self):
        self.assertIn("ISOLATION", check_evidence(PASSING.replace("gate=111111 gate_permits=1", "gate=111110 gate_permits=0")))
        self.assertIn("ISOLATION", check_evidence(PASSING.replace("iotlb_queued=6", "iotlb_queued=5")))

    def test_every_driver_command_is_counted(self):
        self.assertIn("commands", check_evidence(PASSING.replace("commands=49", "commands=48")))

    def test_boot_must_finish_after_the_proof(self):
        self.assertIn("order", check_evidence(PASSING.replace("WOLFOS_BOOT_OK", "")))


if __name__ == "__main__":
    unittest.main()
