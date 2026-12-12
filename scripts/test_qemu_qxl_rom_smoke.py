#!/usr/bin/env python3
"""Host-side mutations for the QXL ROM BAR evidence validator."""
import unittest

from qemu_qxl_rom_smoke import validate

GOOD = (
    "WOLFOS_GPU_DETECTED vendor=1b36 device=0100 bus=00 slot=01\n"
    "WOLFOS_GPU_MODEL vendor=1b36 device=0100 model=qemu-qxl\n"
    "WOLFOS_GPU_DRIVER_POLICY vendor=1b36 device=0100 family=qemu native=none cfg_write=0\n"
    "WOLFOS_GPU_IDENTITY vendor=1b36 device=0100 subsystem_vendor=1b36 subsystem_device=0100 "
    "revision=00 class=03 subclass=00 prog_if=00 index=0 stored=1 cfg_write=0\n"
    "WOLFOS_QXL_ROM_BAR_OK kind=mem32 bytes=4096 command_writes=2 bar_writes=2 "
    "restored=1 decode_stopped=1 mmio=0 dma=0\n"
    "WOLFOS_PCI_TEST_OK\n"
    "WOLFOS_QXL_ROM_MODES_OK channel=0 modes=6 current_index=0 bbox=1920x1080 ro=1 uc=1 pages=1 writes=0 dma=0\n"
    "WOLFOS_QXL_ROM_TEST_OK\n"
    "WOLFOS_FRAMEBUFFER_OK 1024x768\n"
    "WOLFOS_BOOT_OK\n"
)

class QxlRomSmokeTest(unittest.TestCase):
    def test_good_log_passes(self):
        self.assertTrue(validate(GOOD, 33))

    def test_wrong_exit_code_fails(self):
        self.assertFalse(validate(GOOD, 0))

    def test_missing_rom_proof_fails(self):
        bad = GOOD.replace("WOLFOS_QXL_ROM_BAR_OK kind=mem32 bytes=4096",
                           "WOLFOS_QXL_ROM_BAR_MISSING")
        self.assertFalse(validate(bad, 33))

    def test_unrestored_probe_fails(self):
        self.assertFalse(validate(GOOD.replace("restored=1", "restored=0"), 33))

    def test_mmio_claim_fails(self):
        self.assertFalse(validate(GOOD.replace("mmio=0", "mmio=1"), 33))

    def test_non_power_of_two_aperture_fails(self):
        self.assertFalse(validate(GOOD.replace("bytes=4096", "bytes=5000"), 33))

    def test_mem64_rom_bar_fails(self):
        # QEMU registers the ROM as 32-bit memory; a mem64 BAR is not it.
        good64 = GOOD.replace("kind=mem32 bytes=4096", "kind=mem64 bytes=8192") \
                     .replace("bar_writes=2", "bar_writes=4")
        self.assertFalse(validate(good64, 33))

    def test_aperture_above_rom_cap_fails(self):
        self.assertFalse(validate(GOOD.replace("bytes=4096", "bytes=16384"), 33))
        self.assertFalse(validate(GOOD.replace("bytes=4096", "bytes=2048"), 33))

    def test_missing_modes_line_fails(self):
        line = [s for s in GOOD.splitlines()
                if s.startswith("WOLFOS_QXL_ROM_MODES_OK")][0]
        self.assertFalse(validate(GOOD.replace(line + "\n", ""), 33))

    def test_modes_pages_mismatch_fails(self):
        self.assertFalse(validate(GOOD.replace("pages=1", "pages=2"), 33))

    def test_current_index_out_of_range_fails(self):
        self.assertFalse(validate(
            GOOD.replace("current_index=0", "current_index=6"), 33))

    def test_two_page_rom_passes(self):
        good2p = GOOD.replace("bytes=4096", "bytes=8192") \
                     .replace("pages=1", "pages=2")
        self.assertTrue(validate(good2p, 33))

    def test_modes_above_kernel_cap_fails(self):
        self.assertFalse(validate(GOOD.replace("modes=6", "modes=161"), 33))

    def test_producer_scale_mode_count_passes(self):
        # QEMU's default 16 MiB VRAM enumerates ~120 modes (cap 160).
        self.assertTrue(validate(GOOD.replace("modes=6", "modes=120"), 33))

    def test_duplicate_modes_line_fails(self):
        line = [s for s in GOOD.splitlines()
                if s.startswith("WOLFOS_QXL_ROM_MODES_OK")][0]
        self.assertFalse(validate(GOOD + line + "\n", 33))

    def test_missing_rom_test_line_fails(self):
        self.assertFalse(validate(GOOD.replace("WOLFOS_QXL_ROM_TEST_OK\n", ""), 33))

    def test_duplicate_model_fails(self):
        line = GOOD.splitlines()[1]
        self.assertFalse(validate(GOOD + line + "\n", 33))

    def test_failure_token_fails(self):
        self.assertFalse(validate(GOOD + "WOLFOS_QXL_ROM_BAR_FAIL bad_window\n", 33))

    def test_duplicate_rom_proof_fails(self):
        line = [s for s in GOOD.splitlines()
                if s.startswith("WOLFOS_QXL_ROM_BAR_OK")][0]
        self.assertFalse(validate(GOOD + line + "\n", 33))

    def test_out_of_order_fails(self):
        lines = GOOD.splitlines()
        lines[4], lines[5] = lines[5], lines[4]
        self.assertFalse(validate("\n".join(lines) + "\n", 33))

if __name__ == "__main__":
    unittest.main()
