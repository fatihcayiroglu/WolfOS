import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import qemu_iommu_smoke as smoke


COMPLETE_SERIAL = """\
WOLFOS_BOOT_OK
WOLFOS_QEMU_IOMMU_CAPS_OK version=16 cap=... ecap=...
WOLFOS_DRIVER_POLICY_OK trusted=0 native_binding=0 dma=0
WOLFOS_QEMU_IOMMU_PCI_SAFE bus_master_enabled=0
WOLFOS_QEMU_IOMMU_PCI_QUIESCED 00:01.0
WOLFOS_QEMU_IOMMU_PCI_QUIESCED 00:1f.2
WOLFOS_QEMU_IOMMU_PROGRAM_OK root=... context=... device=... root_status=1 invalidation_complete=1 timeout_path=bounded_zero_budget te=0 bme=0
WOLFOS_QEMU_IOMMU_HARDWARE_STEPS root_context=1 invalidation=1 dma_isolation=1 recovery=1 setup_writes=3 te=0 bme=0 test_dma_fault=1 production_dma=0
WOLFOS_QEMU_IOMMU_REVOKE_OK domain=1 publish_iotlb=1 revoke_iotlb=1 target_released=1 bme=0 te=0
WOLFOS_QEMU_IOMMU_AUTHORIZED_COPY_OK bytes=16 read=1 write=1 data_verified=1 bme=0 te=0
WOLFOS_QEMU_IOMMU_STALE_FAULT fsts=0x2 fault_addr=0x2000 frcd=0x... reason=0x6 read_type=1
WOLFOS_QEMU_IOMMU_STALE_REJECT_OK stale_read_fault=1 stale_write_blocked=1 fault_cleared=1 bme=0 te=0
WOLFOS_QEMU_IOMMU_EDU_DMA_COMPLETE completed=1 polls=1 command=0x0
WOLFOS_QEMU_IOMMU_DMA_ISOLATION_OK edu=00:02.0 iova=0x1000 fsts=0x2 fault_addr=0x1000 frcd=0x... reason=0x6 bme_disabled=1 te_disabled=1
WOLFOS_QEMU_IOMMU_TIMEOUT_RECOVERY_OK injected=zero_budget te=0 bme=0
"""

# The exact output a pre-stale-rejection build (PR #372 era) produced:
# every prior marker is present, but the revoked-translation hardware
# rejection evidence is absent. The gate must refuse this regression.
PR372_ERA_SERIAL = COMPLETE_SERIAL.replace(
    "WOLFOS_QEMU_IOMMU_STALE_FAULT fsts=0x2 fault_addr=0x2000 frcd=0x... reason=0x6 read_type=1\n",
    "",
).replace(
    "WOLFOS_QEMU_IOMMU_STALE_REJECT_OK stale_read_fault=1 stale_write_blocked=1 fault_cleared=1 bme=0 te=0\n",
    "",
)


class TestIommuSmoke(unittest.TestCase):
    def run_with_serial(self, serial_text, returncode=33):
        """Run main() against a mocked QEMU that emits the given serial log."""
        with tempfile.TemporaryDirectory(prefix="wolfos-iommu-test-") as directory:
            iso = Path(directory) / "wolfos.iso"
            iso.touch()

            def fake_run(command, **kwargs):
                serial_argument = command[command.index("-serial") + 1]
                serial_log = Path(serial_argument[len("file:"):])
                serial_log.write_text(serial_text, encoding="utf-8")
                self.assertIn("intel-iommu,aw-bits=48,intremap=on,caching-mode=on", command)
                self.assertIn("edu", command)
                self.assertIn("isa-debug-exit", " ".join(command))
                return subprocess.CompletedProcess(command, returncode, stderr=b"")

            with patch.object(smoke.subprocess, "run", side_effect=fake_run):
                return smoke.main([str(iso)])

    def test_complete_proof_passes(self):
        self.assertEqual(self.run_with_serial(COMPLETE_SERIAL), 0)

    def test_pr372_output_without_stale_rejection_fails(self):
        self.assertEqual(self.run_with_serial(PR372_ERA_SERIAL), 1)

    def test_wrong_stale_fault_address_fails(self):
        # A write-side fault at the copy IOVA must not satisfy the
        # stale-translation read rejection evidence.
        forged = COMPLETE_SERIAL.replace("fault_addr=0x2000", "fault_addr=0x2040")
        self.assertEqual(self.run_with_serial(forged), 1)

    def test_missing_stale_summary_fails(self):
        forged = COMPLETE_SERIAL.replace(
            "WOLFOS_QEMU_IOMMU_STALE_REJECT_OK stale_read_fault=1 stale_write_blocked=1 fault_cleared=1 bme=0 te=0\n",
            "",
        )
        self.assertEqual(self.run_with_serial(forged), 1)

    def test_missing_stale_detail_fails(self):
        forged = COMPLETE_SERIAL.replace(
            "WOLFOS_QEMU_IOMMU_STALE_FAULT fsts=0x2 fault_addr=0x2000 frcd=0x... reason=0x6 read_type=1\n",
            "",
        )
        self.assertEqual(self.run_with_serial(forged), 1)

    def test_wrong_debug_exit_code_fails(self):
        self.assertEqual(self.run_with_serial(COMPLETE_SERIAL, returncode=1), 1)

    def test_missing_iso_is_usage_error(self):
        self.assertEqual(smoke.main([]), 2)
        self.assertEqual(smoke.main([sys.argv[0], "extra"]), 2)


if __name__ == "__main__":
    unittest.main()
