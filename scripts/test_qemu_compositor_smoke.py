"""Strict evidence tests for the QEMU compositor smoke."""
import unittest
from qemu_compositor_smoke import SOURCE, marker, published, validate
from qemu_gfx_raster_smoke import SOURCE as RASTER_SOURCE
from qemu_gfx_raster_smoke import marker as raster_marker
from qemu_gfx_raster_smoke import published as raster_published
from test_qemu_gfx_raster_smoke import GOOD as BASE_GOOD

VALUES = published(SOURCE.read_text())
RASTER = raster_published(RASTER_SOURCE.read_text())
MARKER = marker(VALUES)
RASTER_LINE = raster_marker(RASTER)
GOOD = BASE_GOOD.replace(RASTER_LINE, RASTER_LINE + "\n" + MARKER)


class CompositorEvidenceTests(unittest.TestCase):
    def check(self, output, code=33, values=VALUES):
        return validate(output, code, values, RASTER)

    def test_realistic_success(self):
        self.assertNotEqual(GOOD, BASE_GOOD)
        self.assertTrue(self.check(GOOD))

    def test_constants_are_published_once(self):
        self.assertEqual(len(VALUES), 10)
        self.assertGreater(VALUES["FIRST_WRITTEN"], VALUES["SECOND_WRITTEN"])
        with self.assertRaises(ValueError):
            published("pub const FIRST_FNV: u64 = 0x1;")

    def test_marker_required(self):
        self.assertFalse(self.check(BASE_GOOD))

    def test_duplicate_marker(self):
        self.assertFalse(self.check(GOOD + MARKER + "\n"))

    def test_wrong_exit(self):
        self.assertFalse(self.check(GOOD, 0))

    def test_every_field_must_match(self):
        for field in ("windows=", "first_written=", "first_fnv=0x", "second_area=",
                      "second_drawn=", "second_skipped=", "second_written=",
                      "second_fnv=0x", "match=", "restored=", "at=480"):
            start = MARKER.index(field) + len(field)
            digit = MARKER[start]
            changed = MARKER[:start] + ("7" if digit != "7" else "6") + MARKER[start + 1:]
            self.assertFalse(self.check(GOOD.replace(MARKER, changed)), field)

    def test_other_published_values_are_not_accepted(self):
        self.assertFalse(self.check(GOOD, values=dict(VALUES, SECOND_FNV=VALUES["SECOND_FNV"] ^ 1)))

    def test_native_acceleration_claim_forbidden(self):
        self.assertFalse(self.check(GOOD.replace(MARKER, MARKER.replace("native_accel=0", "native_accel=1"))))
        self.assertFalse(self.check(GOOD + "WOLFOS_GPU_DRIVER_LOADED\n"))

    def test_failure_lines_invalidate_success(self):
        for line in ("WOLFOS_COMPOSITOR_FAIL stage=compare", "WOLFOS_COMPOSITOR_TEST_FAILED"):
            self.assertFalse(self.check(GOOD + line + "\n"), line)

    def test_order_after_rasterizer_and_before_framebuffer_text(self):
        rows = GOOD.splitlines()
        ours = rows.index(MARKER)
        raster = rows.index(RASTER_LINE)
        swapped = list(rows)
        swapped[ours], swapped[raster] = swapped[raster], swapped[ours]
        self.assertFalse(self.check("\n".join(swapped) + "\n"))
        fb = next(i for i, r in enumerate(rows) if r.startswith("WOLFOS_FB_TEXT_OK "))
        swapped = list(rows)
        swapped[ours], swapped[fb] = swapped[fb], swapped[ours]
        self.assertFalse(self.check("\n".join(swapped) + "\n"))

    def test_rasterizer_proof_still_required(self):
        self.assertFalse(self.check(GOOD.replace(RASTER_LINE + "\n", "")))


if __name__ == "__main__":
    unittest.main()
