"""Strict evidence tests for the QEMU software rasterizer smoke."""
import unittest
from qemu_gfx_raster_smoke import SOURCE, marker, published, validate
from qemu_gpu_sw_queue_smoke import MARKER as QUEUE
from test_qemu_gpu_sw_queue_smoke import GOOD as BASE_GOOD

VALUES = published(SOURCE.read_text())
MARKER = marker(VALUES)
GOOD = BASE_GOOD.replace(QUEUE, QUEUE + "\n" + MARKER)


class GfxRasterEvidenceTests(unittest.TestCase):
    def test_realistic_success(self):
        self.assertNotEqual(GOOD, BASE_GOOD)
        self.assertTrue(validate(GOOD, 33, VALUES))

    def test_constants_are_published_once(self):
        self.assertEqual(set(VALUES), {"COLOR_FNV", "DEPTH_FNV", "COVERED", "WRITTEN"})
        self.assertGreater(VALUES["COVERED"], VALUES["WRITTEN"])
        with self.assertRaises(ValueError):
            published("pub const COLOR_FNV: u64 = 0x1;")

    def test_marker_required(self):
        self.assertFalse(validate(BASE_GOOD, 33, VALUES))

    def test_duplicate_marker(self):
        self.assertFalse(validate(GOOD + MARKER + "\n", 33, VALUES))

    def test_wrong_exit(self):
        self.assertFalse(validate(GOOD, 0, VALUES))

    def test_every_field_must_match(self):
        for field in ("covered=", "written=", "color_fnv=0x", "depth_fnv=0x",
                      "scanout_fnv=0x", "match=", "restored=", "at=512"):
            start = MARKER.index(field) + len(field)
            digit = MARKER[start]
            changed = MARKER[:start] + ("7" if digit != "7" else "6") + MARKER[start + 1:]
            self.assertFalse(validate(GOOD.replace(MARKER, changed), 33, VALUES), field)

    def test_scanout_must_equal_the_rendered_image(self):
        other = dict(VALUES, COLOR_FNV=VALUES["COLOR_FNV"] ^ 1)
        line = marker(VALUES).replace(
            f"scanout_fnv={VALUES['COLOR_FNV']:#018x}",
            f"scanout_fnv={other['COLOR_FNV']:#018x}")
        self.assertFalse(validate(GOOD.replace(MARKER, line), 33, VALUES))

    def test_other_published_values_are_not_accepted(self):
        other = dict(VALUES, DEPTH_FNV=VALUES["DEPTH_FNV"] + 1)
        self.assertFalse(validate(GOOD, 33, other))

    def test_native_acceleration_claim_forbidden(self):
        self.assertFalse(validate(GOOD.replace("native_accel=0", "native_accel=1"), 33, VALUES))
        self.assertFalse(validate(GOOD + "WOLFOS_GPU_DRIVER_LOADED\n", 33, VALUES))

    def test_failure_lines_invalidate_success(self):
        for line in ("WOLFOS_GFX_RASTER_FAIL stage=compare", "WOLFOS_GFX_RASTER_TEST_FAILED"):
            self.assertFalse(validate(GOOD + line + "\n", 33, VALUES), line)

    def test_order_after_queue_and_before_framebuffer_text(self):
        rows = GOOD.splitlines()
        ours = rows.index(MARKER)
        queue = rows.index(QUEUE)
        swapped = list(rows)
        swapped[ours], swapped[queue] = swapped[queue], swapped[ours]
        self.assertFalse(validate("\n".join(swapped) + "\n", 33, VALUES))
        fb = next(i for i, r in enumerate(rows) if r.startswith("WOLFOS_FB_TEXT_OK "))
        swapped = list(rows)
        swapped[ours], swapped[fb] = swapped[fb], swapped[ours]
        self.assertFalse(validate("\n".join(swapped) + "\n", 33, VALUES))

    def test_queue_proof_still_required(self):
        self.assertFalse(validate(GOOD.replace(QUEUE + "\n", ""), 33, VALUES))


if __name__ == "__main__":
    unittest.main()
