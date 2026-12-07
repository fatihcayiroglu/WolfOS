import unittest

from pmm_high_memory_smoke import (
    MIN_MANAGED_FRAMES,
    parse_pmm_stats,
    validate_high_memory_output,
)


def valid_output(total_frames: int) -> str:
    bitmap_bytes = (total_frames + 7) // 8
    metadata_frames = (bitmap_bytes + 4095) // 4096
    return (
        "WOLFOS_LIMINE_OK\n"
        "WOLFOS_MEMMAP_OK entries=7 usable_mib=572\n"
        f"WOLFOS_PMM_OK regions=3 total_frames={total_frames} "
        f"free_frames={total_frames - metadata_frames} "
        f"metadata_frames={metadata_frames} bitmap_bytes={bitmap_bytes}\n"
        "WOLFOS_PMM_TEST_OK iterations=10000 unique=128\n"
        "WOLFOS_PMM_DYNAMIC_OK\n"
        "WOLFOS_PMM_HIGH_FRAME_OK phys=0x1000000000\n"
        "WOLFOS_BOOT_OK\n"
    )


class PmmHighMemorySmokeTests(unittest.TestCase):
    def test_accepts_real_high_address_frame_with_sufficient_base_ram(self):
        stats = validate_high_memory_output(valid_output(MIN_MANAGED_FRAMES + 1))
        self.assertEqual(stats.total_frames, MIN_MANAGED_FRAMES + 1)

    def test_rejects_a_memory_map_that_omits_the_base_ram(self):
        with self.assertRaisesRegex(ValueError, "expected more than"):
            validate_high_memory_output(valid_output(MIN_MANAGED_FRAMES))

    def test_rejects_inconsistent_metadata_sizing(self):
        output = valid_output(MIN_MANAGED_FRAMES + 1).replace(
            "metadata_frames=5", "metadata_frames=4"
        )
        with self.assertRaisesRegex(ValueError, "metadata has"):
            validate_high_memory_output(output)

    def test_rejects_missing_allocator_self_test_evidence(self):
        output = valid_output(MIN_MANAGED_FRAMES + 1).replace(
            "WOLFOS_PMM_DYNAMIC_OK\n", ""
        )
        with self.assertRaisesRegex(ValueError, "missing boot/PMM evidence"):
            validate_high_memory_output(output)

    def test_rejects_high_frame_below_64_gib_or_misaligned(self):
        output = valid_output(MIN_MANAGED_FRAMES + 1)
        with self.assertRaisesRegex(ValueError, "invalid >64-GiB frame"):
            validate_high_memory_output(output.replace("phys=0x1000000000", "phys=0xfffff000"))
        with self.assertRaisesRegex(ValueError, "invalid >64-GiB frame"):
            validate_high_memory_output(output.replace("phys=0x1000000000", "phys=0x1000000001"))

    def test_rejects_missing_or_ambiguous_statistics(self):
        with self.assertRaisesRegex(ValueError, "found 0"):
            parse_pmm_stats("no allocator report")
        output = valid_output(MIN_MANAGED_FRAMES + 1)
        with self.assertRaisesRegex(ValueError, "found 2"):
            parse_pmm_stats(output + output)


if __name__ == "__main__":
    unittest.main()
