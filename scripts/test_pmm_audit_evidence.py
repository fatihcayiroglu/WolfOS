import unittest

from pmm_audit_evidence import validate_pmm_audit

INITIAL = "WOLFOS_PMM_OK regions=3 total_frames=65537 free_frames=65534 metadata_frames=3 bitmap_bytes=8193"
AUDIT = ("WOLFOS_PMM_AUDIT_OK total_frames=65537 metadata_frames=3 "
         "allocated_frames=34 free_frames=65500 marked_frames=37 bitmap_bytes=8193")
VALID = "\n".join((INITIAL, "WOLFOS_PAGING_MAP_OK", AUDIT, "WOLFOS_BOOT_OK"))


class PmmAuditTests(unittest.TestCase):
    def test_valid_live_layout_and_bitmap_reconciliation(self):
        self.assertIsNone(validate_pmm_audit(VALID))
        self.assertIsNone(validate_pmm_audit(VALID.replace("\n", "\r\n")))

    def test_requires_unique_exact_records_in_order(self):
        for text in (VALID.replace(AUDIT, ""), VALID + "\n" + AUDIT,
                     VALID + "\n" + INITIAL, VALID + "\nWOLFOS_BOOT_OK",
                     VALID.replace(AUDIT, "log " + AUDIT),
                     VALID.replace(AUDIT, AUDIT + " extra"),
                     "\n".join((AUDIT, INITIAL, "WOLFOS_BOOT_OK")),
                     "\n".join((INITIAL, "WOLFOS_BOOT_OK", AUDIT))):
            with self.subTest(text=text):
                self.assertIsNotNone(validate_pmm_audit(text))

    def test_detects_counter_or_population_mismatch(self):
        for old, new in (("allocated_frames=34", "allocated_frames=35"),
                         ("free_frames=65500", "free_frames=65501"),
                         ("marked_frames=37", "marked_frames=36"),
                         ("metadata_frames=3", "metadata_frames=2"),
                         ("bitmap_bytes=8193", "bitmap_bytes=8192"),
                         ("total_frames=65537", "total_frames=65538")):
            self.assertIsNotNone(validate_pmm_audit(VALID.replace(AUDIT, AUDIT.replace(old, new))))

    def test_initial_layout_is_independent(self):
        for old, new in (("regions=3", "regions=0"), ("regions=3", "regions=257"),
                         ("free_frames=65534", "free_frames=65535"),
                         ("bitmap_bytes=8193", "bitmap_bytes=8192")):
            self.assertIsNotNone(validate_pmm_audit(VALID.replace(INITIAL, INITIAL.replace(old, new))))

    def test_rejects_malformed_or_overflowing_numbers_and_failure(self):
        for new in ("marked_frames=-1", "marked_frames=" + "9" * 5000,
                    "marked_frames=18446744073709551616"):
            self.assertIsNotNone(validate_pmm_audit(VALID.replace("marked_frames=37", new)))
        self.assertIsNotNone(validate_pmm_audit(VALID + "\nWOLFOS_PMM_AUDIT_FAIL reason=CountMismatch"))

    def test_all_frames_reserved_or_allocated_is_valid(self):
        self.assertIsNone(validate_pmm_audit(
            VALID.replace("allocated_frames=34 free_frames=65500 marked_frames=37",
                          "allocated_frames=65534 free_frames=0 marked_frames=65537")))


if __name__ == "__main__":
    unittest.main()
