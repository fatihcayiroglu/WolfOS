#!/usr/bin/env python3
import unittest

from nvme_iommu_smoke import check_evidence


def log(bdf="02.0", ok_bdf=None, sid="0x0010", mgaw=48, iova_base="0x4000000000",
        serial="wolfos-nvme0", blocks=2048, tail=2040, write=8, oor="0x80", wraps=3,
        admin=6, io=48, mapped=8, ro=2, wo=5, rw=1, canary="0x1234000", reason=5,
        revoked="0x4000006000", revoked_count=8, extra="", boot=True, iso_bdf=None,
        before="000000", live="110111", permits=0,
        missing="interrupt_remapping_enabled", gate="111111", gate_permits=1,
        gate_missing="none", through=1, iotlb_queued=8, iotlb_register=8, iec=1,
        after="100000", isolation=True, latched=1):
    ok_bdf = ok_bdf or bdf
    lines = [
        f"WOLFOS_NVME_IOMMU_BEGIN bdf=00:{bdf} unit=0xfed90000 version=0x10 cap=0xd2008c22260462 "
        f"ecap=0xf00f5a mgaw={mgaw} scope=device domain=1 iova_base={iova_base} "
        "other_bus_masters_stopped=2 fault_records=1",
        f'WOLFOS_NVME_IOMMU_DRIVER_OK version=0x00010400 serial="{serial}" blocks={blocks} '
        f"block_bytes=512 tail_lba={tail} write_lba={write} out_of_range_status={oor} "
        f"io_wraps={wraps} admin_commands={admin} io_commands={io} shutdown=1 "
        f"controller_was_enabled=1 mapped={mapped} read_only={ro} write_only={wo} "
        f"read_write={rw} faults_during_io=0",
        f"WOLFOS_NVME_IOMMU_OK bdf=00:{ok_bdf} sid={sid} canary={canary} bypass_fault=1 "
        f"bypass_reason={reason} bypass_status=0x0 bypass_overflow=0 canary_intact=1 "
        f"read_after_fault=1 revoked_iova={revoked} revoke_fault=1 revoke_status=0x0 "
        f"revoke_overflow=1 revoked_frame_intact=1 faults_after_shutdown=0 "
        f"mappings_revoked={revoked_count} te=0 bus_master_left=0 frames_returned=1 "
        "tables_returned=1 unmapped=1",
    ]
    if isolation:
        lines.append(
            f"WOLFOS_NVME_IOMMU_ISOLATION bdf=00:{iso_bdf or bdf} before={before} live={live} "
            f"live_permits={permits} live_missing={missing} gate={gate} "
            f"gate_permits={gate_permits} gate_missing={gate_missing} "
            f"remapping_through_io={through} iotlb_queued={iotlb_queued} "
            f"iotlb_register={iotlb_register} iec_queued={iec} remapping_off=1 "
            f"iqa_latched={latched} after={after} after_permits=0"
        )
    if extra:
        lines.append(extra)
    if boot:
        lines.append("WOLFOS_BOOT_OK")
    return "\n".join(lines) + "\n"


class EvidenceTests(unittest.TestCase):
    def rejected(self, output):
        self.assertIsNotNone(check_evidence(output))

    def test_good_log(self):
        self.assertIsNone(check_evidence(log()))
        self.assertIsNone(check_evidence(log(bdf="03.0", sid="0x0018")))

    def test_isolation_evidence_must_match_the_live_unit(self):
        self.assertIsNone(check_evidence(log(after="000000")))
        self.assertIsNone(check_evidence(log(latched=0)))
        self.rejected(log(isolation=False))
        self.rejected(log(iso_bdf="03.0"))
        self.rejected(log(before="100000"))
        for live in ("111111", "010111", "110011", "110101", "110110"):
            self.rejected(log(live=live))
        self.rejected(log(permits=1))
        self.rejected(log(missing="none"))
        for gate in ("110111", "011111", "111011", "111110", "111101", "111111x"):
            self.rejected(log(gate=gate))
        self.rejected(log(gate_permits=0))
        self.rejected(log(gate_missing="interrupt_remapping_enabled"))
        self.rejected(log(through=0))
        self.rejected(log(iotlb_queued=7))
        self.rejected(log(iotlb_queued=9))
        self.rejected(log(iotlb_register=7))
        self.rejected(log(iotlb_register=0))
        self.rejected(log(iotlb_queued=9, iotlb_register=7))
        self.rejected(log(iotlb_queued=16, iotlb_register=0))
        self.rejected(log(iec=0))
        self.rejected(log(iec=2))
        self.rejected(log(latched=2))
        self.rejected(log(after="110000"))
        self.rejected(log(after="101000"))
        self.rejected(log(after="100100"))
        self.rejected(log(extra=log().splitlines()[3]))

    def test_rejects_failures_and_missing_boot(self):
        self.rejected(log(extra="WOLFOS_NVME_IOMMU_ERROR reason=bypass_fault_mismatch"))
        self.rejected(log(extra="WOLFOS_NVME_IOMMU_FAULT_MISMATCH probe=bypass"))
        self.rejected(log(extra="WOLFOS_EXCEPTION_PF"))
        self.rejected(log(boot=False))
        self.rejected(log() + log())

    def test_rejects_wrong_device_or_source_id(self):
        self.rejected(log(ok_bdf="03.0"))
        self.rejected(log(sid="0x0018"))

    def test_rejects_unit_and_address_space(self):
        self.rejected(log(mgaw=39))
        self.rejected(log(iova_base="0x1000"))
        self.rejected(log(revoked="0x4000005000"))

    def test_rejects_driver_mismatches(self):
        self.rejected(log(serial="other"))
        self.rejected(log(blocks=4096))
        self.rejected(log(tail=2032))
        self.rejected(log(oor="0x0"))
        self.rejected(log(io=45))
        self.rejected(log(admin=5))
        self.rejected(log(wraps=2))

    def test_rejects_wider_mappings(self):
        self.rejected(log(ro=0, wo=0, rw=8))
        self.rejected(log(mapped=9))
        self.rejected(log(revoked_count=7))

    def test_rejects_wrong_fault_or_canary(self):
        self.rejected(log(reason=6))
        self.rejected(log(canary="0x40000000"))
        self.rejected(log(canary="0x1234800"))


if __name__ == "__main__":
    unittest.main()
