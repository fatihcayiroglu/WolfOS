#!/usr/bin/env python3
import unittest

from nvme_fault_smoke import check_output

# The serial lines of a passing run under QEMU 8.2.2.
PASSING = "\r\n".join([
    "WOLFOS_NVME_BEGIN bdf=00:03.0 vendor=0x1b36 device=0x0010 bar0=0xfebd4000 bus_master_was_on=1",
    "WOLFOS_NVME_FAULT stage=hold",
    "WOLFOS_NVME_FAULT stage=timed_out",
    "WOLFOS_NVME_FAULT_OK namespace_blocks=2048 media_lba=1024 media_status=0x281 media_dma=0 recovered=1 timed_out=1 late_completion=1 late_dma=1 reset=1 reads_after=4 io_commands=7 shutdown=1 bus_master_left=0 frames_returned=1 unmapped=1",
    "WOLFOS_BOOT_OK",
]) + "\r\n"


class NvmeFaultTest(unittest.TestCase):
    def test_a_passing_run_is_accepted(self):
        self.assertIsNone(check_output(PASSING, held=True))

    def test_the_driver_must_have_timed_out_on_a_held_read(self):
        self.assertIn("held no read", check_output(PASSING, held=False))
        self.assertIn("completion", check_output(PASSING.replace("late_completion=1", "late_completion=0"), held=True))

    def test_the_media_error_must_be_a_media_error_with_nothing_moved(self):
        self.assertIn("media error", check_output(PASSING.replace("media_status=0x281", "media_status=0x006"), held=True))
        self.assertIsNotNone(check_output(PASSING.replace("media_dma=0", "media_dma=1"), held=True))
        self.assertIn("1024", check_output(PASSING.replace("media_lba=1024", "media_lba=0"), held=True))

    def test_the_driver_must_stop_for_both_faults_and_finish(self):
        self.assertIn("stopped for", check_output(PASSING.replace("WOLFOS_NVME_FAULT stage=timed_out\r\n", ""), held=True))
        self.assertIn("I/O commands", check_output(PASSING.replace("io_commands=7", "io_commands=6"), held=True))
        self.assertIsNotNone(check_output(PASSING.replace("shutdown=1", "shutdown=0"), held=True))
        self.assertIn("order", check_output(PASSING.replace("WOLFOS_BOOT_OK", ""), held=True))


if __name__ == "__main__":
    unittest.main()
