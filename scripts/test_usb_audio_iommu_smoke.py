import unittest

import usb_audio_iommu_smoke as smoke

GOOD = """WOLFOS_USB_AUDIO_IOMMU_BEGIN bdf=00:02.0 unit=0xfed90000 version=0x10 cap=0xd2008c222f0686 ecap=0xf00f4a mgaw=48 scope=device domain=1 iova_base=0x4000000000 other_bus_masters_stopped=1 fault_records=1
WOLFOS_USB_AUDIO_OK programs=2
WOLFOS_USB_AUDIO_IOMMU_DRIVER_OK controller_was_enabled=0 mapped=42 read_only=26 write_only=8 read_write=8 faults_during_io=0
WOLFOS_USB_AUDIO_IOMMU_OK bdf=00:02.0 sid=0x0010 canary=0x9b000 bypass_fault=1 bypass_reason=5 bypass_status=0x0 bypass_overflow=0 canary_intact=1 read_after_fault=1 revoked_iova=0x4000029000 revoke_fault=1 revoke_status=0x0 revoke_overflow=0 revoked_frame_intact=1 faults_after_shutdown=0 mappings_revoked=42 te=0 bus_master_left=0 frames_returned=1 tables_returned=1 unmapped=1
WOLFOS_USB_AUDIO_IOMMU_ISOLATION bdf=00:02.0 before=000000 live=110111 live_permits=0 live_missing=interrupt_remapping_enabled gate=111111 gate_permits=1 gate_missing=none remapping_through_io=1 iotlb_queued=42 iotlb_register=42 iec_queued=1 remapping_off=1 iqa_latched=1 after=100000 after_permits=0
"""


class Vtd(unittest.TestCase):
    def test_a_whole_run_passes(self):
        self.assertIsNone(smoke.check_vtd(GOOD))
        self.assertIsNone(smoke.check_vtd(GOOD.replace("\n", "\r\n")))

    def test_every_line_once_and_in_order(self):
        rows = GOOD.splitlines()
        for i in range(len(rows)):
            self.assertIsNotNone(smoke.check_vtd("\n".join(rows[:i] + rows[i + 1:])), rows[i])
            self.assertIsNotNone(smoke.check_vtd("\n".join(rows + [rows[i]])), rows[i])
        self.assertIsNotNone(smoke.check_vtd("\n".join(rows[1:] + rows[:1])))

    def test_wrong_evidence_is_refused(self):
        for old, new in (
            ("sid=0x0010", "sid=0x0011"), ("canary=0x9b000", "canary=0x9b001"), ("canary=0x9b000", "canary=0x40000000"),
            ("canary_intact=1", "canary_intact=0"), ("bypass_fault=1", "bypass_fault=0"),
            ("revoked_iova=0x4000029000", "revoked_iova=0x4000028000"), ("mappings_revoked=42", "mappings_revoked=41"),
            ("iova_base=0x4000000000", "iova_base=0x0"), ("mgaw=48", "mgaw=39"), ("read_write=8", "read_write=34"),
            ("faults_during_io=0", "faults_during_io=1"), ("gate_permits=1", "gate_permits=0"),
            ("bus_master_left=0", "bus_master_left=1"), ("IOMMU_OK bdf=00:02.0", "IOMMU_OK bdf=00:03.0"),
            ("WOLFOS_USB_AUDIO_OK ", "WOLFOS_USB_AUDIO_IOMMU_ERROR reason=x\nWOLFOS_USB_AUDIO_OK "),
        ):
            self.assertIn(old, GOOD)
            self.assertIsNotNone(smoke.check_vtd(GOOD.replace(old, new)), new)


class Amdvi(unittest.TestCase):
    def test_needs_the_unit_that_the_edu_proof_shut_down(self):
        self.assertIsNotNone(smoke.check_amdvi(GOOD))

    def test_the_least_access_is_exact(self):
        line = smoke.DRIVER.search(GOOD)
        self.assertIsNone(smoke.check_driver(line))
        self.assertIsNotNone(smoke.check_driver(smoke.DRIVER.search(GOOD.replace("read_only=26", "read_only=27"))))


if __name__ == "__main__":
    unittest.main()
