#!/usr/bin/env python3
import unittest

from ahci_fault_smoke import check_output

# The serial lines of a passing run under QEMU 8.2.2.
PASSING = "\r\n".join([
    "WOLFOS_AHCI_BEGIN bdf=00:1f.2 vendor=0x8086 device=0x2922 abar=0xfebd5000 bus_master_was_on=1",
    "WOLFOS_AHCI_FAULT stage=hold",
    "WOLFOS_AHCI_FAULT stage=timed_out",
    "WOLFOS_AHCI_HBA version=0x00010000 ports=6 slots=32 s64a=1 implemented=0x3f disk_port=0 atapi_ports=1",
    "WOLFOS_AHCI_IDENTIFY serial=\"wolfos-ahci0\" model=\"QEMU HARDDISK\" firmware=\"2.5+\" sectors=2048 sector_bytes=512",
    "WOLFOS_AHCI_FAULT_OK media_lba=1024 media_status=0x41 media_error=0x04 media_moved=0 recovered=1 timeout_is=0x00000000 timeout_tfd=0x0050 engine_stopped=1 late_dma=1 reset=1 identify_again=1 reads_after=4 commands=9 bus_master_left=0 frames_returned=1 unmapped=1",
    "WOLFOS_BOOT_OK",
]) + "\r\n"


class AhciFaultTest(unittest.TestCase):
    def test_a_passing_run_is_accepted(self):
        self.assertIsNone(check_output(PASSING, held=True))

    def test_the_driver_must_have_timed_out_on_a_held_read(self):
        self.assertIn("held no read", check_output(PASSING, held=False))
        self.assertIn("time-out", check_output(PASSING.replace("timeout_is=0x00000000", "timeout_is=0x40000000"), held=True))
        self.assertIn("command engine", check_output(PASSING.replace("engine_stopped=1", "engine_stopped=0"), held=True))

    def test_the_media_error_must_be_a_device_error_with_nothing_moved(self):
        self.assertIn("device error", check_output(PASSING.replace("media_status=0x41", "media_status=0x50"), held=True))
        self.assertIsNotNone(check_output(PASSING.replace("media_moved=0", "media_moved=512"), held=True))
        self.assertIn("1024", check_output(PASSING.replace("media_lba=1024", "media_lba=0"), held=True))

    def test_the_driver_must_stop_for_both_faults_and_finish(self):
        self.assertIn("stopped for", check_output(PASSING.replace("WOLFOS_AHCI_FAULT stage=hold\r\n", ""), held=True))
        self.assertIn("commands", check_output(PASSING.replace("commands=9", "commands=8"), held=True))
        self.assertIn("order", check_output(PASSING.replace("WOLFOS_BOOT_OK", ""), held=True))
        self.assertIn("forbidden", check_output(PASSING + "WOLFOS_AHCI_COMMAND_REFUSED command=0x25\r\n", held=True))


if __name__ == "__main__":
    unittest.main()
