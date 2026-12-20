"""Host mutations of the serial status verifier; actual CI still boots QEMU."""
import unittest

from serial_shell_smoke import validate_status

BOOT = b"""WOLFOS_PMM_OK regions=3 total_frames=10000 free_frames=9996 metadata_frames=4 bitmap_bytes=4096
WOLFOS_PCI_OK devices=10 displays=1 networks=1 storage=1
WOLFOS_FRAMEBUFFER_OK 1024x768
WOLFOS_SMP_APS_OK total=2 bsp_lapic=0 ap_acks=1
WOLFOS_BOOT_OK
"""
STATUS = (b"WOLFOS_SHELL_STATUS cpus=2 width=1024 height=768 devices=10 displays=1 networks=1 storage=1 "
          b"total_frames=10000 metadata_frames=4 allocated_frames=96 free_frames=9900 mode=diagnostic")
RESPONSE = b"wolfos> status\r\n" + STATUS + b"\r\nwolfos> "


class StatusVerifierTests(unittest.TestCase):
    def test_valid_snapshot(self):
        self.assertTrue(validate_status(BOOT, RESPONSE))

    def test_missing_repeated_or_failed_status(self):
        for response in (b"", BOOT, RESPONSE + b"\n" + STATUS,
                         RESPONSE + b"\nWOLFOS_SHELL_STATUS_FAIL"):
            self.assertFalse(validate_status(BOOT, response))

    def test_no_false_boot_facts(self):
        for old, new in ((b"cpus=2", b"cpus=3"), (b"width=1024", b"width=800"),
                         (b"height=768", b"height=0"), (b"devices=10", b"devices=11"),
                         (b"networks=1", b"networks=2"), (b"storage=1", b"storage=0"),
                         (b"total_frames=10000", b"total_frames=10001"),
                         (b"metadata_frames=4", b"metadata_frames=5")):
            with self.subTest(old=old):
                self.assertFalse(validate_status(BOOT, RESPONSE.replace(old, new)))

    def test_allocator_conservation(self):
        for new in (b"free_frames=9899", b"free_frames=0", b"free_frames=-1",
                    b"free_frames=" + b"9" * 5000):
            self.assertFalse(validate_status(BOOT, RESPONSE.replace(b"free_frames=9900", new)))
        # Allocation can legitimately change after the earlier boot report.
        changed = RESPONSE.replace(b"allocated_frames=96", b"allocated_frames=97")
        self.assertTrue(validate_status(BOOT, changed.replace(b"free_frames=9900", b"free_frames=9899")))

    def test_boot_records_must_be_unique_and_consistent(self):
        for prefix in (b"WOLFOS_PMM_OK ", b"WOLFOS_PCI_OK ",
                       b"WOLFOS_FRAMEBUFFER_OK ", b"WOLFOS_SMP_APS_OK "):
            record = next(line for line in BOOT.splitlines() if line.startswith(prefix))
            self.assertFalse(validate_status(BOOT.replace(record, b""), RESPONSE))
            self.assertFalse(validate_status(BOOT + record + b"\n", RESPONSE))
        self.assertFalse(validate_status(BOOT.replace(b"ap_acks=1", b"ap_acks=0"), RESPONSE))
        self.assertFalse(validate_status(BOOT.replace(b"free_frames=9996", b"free_frames=9997"), RESPONSE))

    def test_explicit_diagnostic_mode(self):
        self.assertFalse(validate_status(BOOT, RESPONSE.replace(b"mode=diagnostic", b"mode=user")))


if __name__ == "__main__":
    unittest.main()
