import unittest

from pmm_high_memory_smoke import (
    MIN_FRAMES_ABOVE_64_GIB,
    parse_pmm_stats,
    validate_high_memory_output,
)


def valid_output(total_frames: int) -> str:
    bitmap_bytes = (total_frames + 7) // 8
    metadata_frames = (bitmap_bytes + 4095) // 4096
    return (
        "WOLFOS_LIMINE_OK\n"
        "WOLFOS_MEMMAP_OK entries=7 usable_mib=66560\n"
        f"WOLFOS_PMM_OK regions=3 total_frames={total_frames} "
        f"free_frames={total_frames - metadata_frames} "
        f"metadata_frames={metadata_frames} bitmap_bytes={bitmap_bytes}\n"
        "WOLFOS_PMM_TEST_OK iterations=10000 unique=128\n"
        "WOLFOS_PMM_DYNAMIC_OK\n"
        "WOLFOS_PMM_HIGH_FRAME_OK phys=0x1000000000\n"
        f"WOLFOS_PMM_AUDIT_OK total_frames={total_frames} metadata_frames={metadata_frames} "
        f"allocated_frames=5 free_frames={total_frames - metadata_frames - 5} "
        f"marked_frames={metadata_frames + 5} bitmap_bytes={bitmap_bytes}\n"
        "WOLFOS_BOOT_OK\n"
    )


class PmmHighMemorySmokeTests(unittest.TestCase):
    def test_accepts_a_live_allocator_report_above_64_gib(self):
        stats = validate_high_memory_output(valid_output(MIN_FRAMES_ABOVE_64_GIB + 1))
        self.assertEqual(stats.total_frames, MIN_FRAMES_ABOVE_64_GIB + 1)

    def test_rejects_exactly_64_gib(self):
        with self.assertRaisesRegex(ValueError, "expected more than"):
            validate_high_memory_output(valid_output(MIN_FRAMES_ABOVE_64_GIB))

    def test_rejects_inconsistent_metadata_sizing(self):
        output = valid_output(MIN_FRAMES_ABOVE_64_GIB + 1).replace(
            "metadata_frames=513", "metadata_frames=512"
        )
        with self.assertRaisesRegex(ValueError, "metadata has"):
            validate_high_memory_output(output)

    def test_rejects_missing_allocator_self_test_evidence(self):
        output = valid_output(MIN_FRAMES_ABOVE_64_GIB + 1).replace(
            "WOLFOS_PMM_DYNAMIC_OK\n", ""
        )
        with self.assertRaisesRegex(ValueError, "missing boot/PMM evidence"):
            validate_high_memory_output(output)

    def test_rejects_high_frame_below_64_gib_or_misaligned(self):
        output = valid_output(MIN_FRAMES_ABOVE_64_GIB + 1)
        with self.assertRaisesRegex(ValueError, "invalid >64-GiB frame"):
            validate_high_memory_output(output.replace("phys=0x1000000000", "phys=0xfffff000"))
        with self.assertRaisesRegex(ValueError, "invalid >64-GiB frame"):
            validate_high_memory_output(output.replace("phys=0x1000000000", "phys=0x1000000001"))

    def test_rejects_missing_or_ambiguous_statistics(self):
        with self.assertRaisesRegex(ValueError, "found 0"):
            parse_pmm_stats("no allocator report")
        output = valid_output(MIN_FRAMES_ABOVE_64_GIB + 1)
        with self.assertRaisesRegex(ValueError, "found 2"):
            parse_pmm_stats(output + output)

    def test_requires_unique_standalone_evidence_in_boot_order(self):
        output = valid_output(MIN_FRAMES_ABOVE_64_GIB + 1)
        high_frame = "WOLFOS_PMM_HIGH_FRAME_OK phys=0x1000000000"
        for edited in [
            output.replace(high_frame, "diagnostic " + high_frame),
            output.replace(high_frame, high_frame + " trailing"),
            output + high_frame + "\n",
        ]:
            with self.assertRaisesRegex(ValueError, "missing boot/PMM evidence"):
                validate_high_memory_output(edited)
        with self.assertRaisesRegex(ValueError, "out of order"):
            validate_high_memory_output(output.replace(high_frame + "\n", "") + high_frame + "\n")
        with self.assertRaisesRegex(ValueError, "kernel reported"):
            validate_high_memory_output(output + "WOLFOS_PMM_HIGH_FRAME_FAILED\n")


if __name__ == "__main__":
    unittest.main()
