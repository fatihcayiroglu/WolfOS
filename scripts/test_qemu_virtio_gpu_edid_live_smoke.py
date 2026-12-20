#!/usr/bin/env python3
"""Offline mutations of strict live EDID proof. No fake green in real CI."""
import unittest
from qemu_virtio_gpu_edid_live_smoke import (
    expected_scale, validate_edid_marker, validate_scale_preview,
)

DISPLAY = (
    "WOLFOS_VIRTIO_GPU_DISPLAY_INFO_OK req=256 resp=4353 "
    "used_idx=1 used_head=0 used_len=408 scanout0_enabled=1 "
    "width=1920 height=1080 notify_writes=1 driver_ok=15 "
    "reset=0 queue_disabled=1 frames_allocated=5 frames_released=5 "
    "response_dma_verified=1 pmm_leak=0 qemu_only=1"
)
EDID = (
    "WOLFOS_VIRTIO_GPU_EDID_LIVE_OK scanout=0 edid_size=128 modes=1 "
    "preferred_width=1920 preferred_height=1080 refresh_millihz=60000 "
    "gpu_timing_proof_required=1 mode_writes=0 "
    "used_idx=2 used_head=0 used_len=1056 fence_verified=1 "
    "negotiated_edid=1 notify_writes=2 driver_ok=15 reset=0 "
    "queue_disabled=1 frames_allocated=5 frames_released=5 "
    "pmm_leak=0 qemu_only=1"
)
OK = "WOLFOS_VIRTIO_GPU_EDID_LIVE_TEST_OK"
TEXT = "\n".join((DISPLAY,EDID,
                 "WOLFOS_VIRTIO_GPU_DISPLAY_INFO_TEST_OK",OK))

class TestLiveEdidProof(unittest.TestCase):
    def test_positive_marker_only_does_not_replace_real_qemu(self):
        self.assertTrue(validate_edid_marker(TEXT))
    def test_no_edid_or_no_test_ok(self):
        self.assertFalse(validate_edid_marker(TEXT.replace(EDID,"")))
        self.assertFalse(validate_edid_marker(TEXT.replace(OK,"")))
    def test_no_duplicate_proofs(self):
        self.assertFalse(validate_edid_marker(TEXT+"\n"+EDID))
        self.assertFalse(validate_edid_marker(TEXT+"\n"+OK))
    def test_bad_second_used_ring(self):
        for old,new in [
            ("used_idx=2","used_idx=1"),
            ("used_head=0 used_len=1056","used_head=1 used_len=1056"),
            ("used_len=1056","used_len=408"),
        ]:
            with self.subTest(old=old):
                self.assertFalse(validate_edid_marker(TEXT.replace(old,new)))
    def test_no_feature_or_fence_or_reset(self):
        for old,new in [
            ("negotiated_edid=1","negotiated_edid=0"),
            ("fence_verified=1","fence_verified=0"),
            ("notify_writes=2","notify_writes=1"),
            ("gpu_timing_proof_required=1","gpu_timing_proof_required=0"),
            ("mode_writes=0","mode_writes=1"),
            ("reset=0","reset=15"),
            ("pmm_leak=0","pmm_leak=1"),
            ("frames_released=5","frames_released=0"),
        ]:
            with self.subTest(old=old):
                self.assertFalse(validate_edid_marker(TEXT.replace(EDID,EDID.replace(old,new))))
    def test_invalid_edid_sizes_and_mhz(self):
        for old,new in [
            ("edid_size=128","edid_size=0"),
            ("edid_size=128","edid_size=129"),
            ("edid_size=128","edid_size=1152"),
            ("modes=1","modes=0"),
            ("preferred_width=1920","preferred_width=0"),
            ("refresh_millihz=60000","refresh_millihz=0"),
        ]:
            with self.subTest(old=old):
                self.assertFalse(validate_edid_marker(TEXT.replace(EDID,EDID.replace(old,new))))
    def test_unbounded_wire_numbers_rejected(self):
        for value in ("edid_size=128", "modes=1", "preferred_width=1920",
                      "preferred_height=1080", "refresh_millihz=60000"):
            forged = EDID.replace(value, value.split("=")[0] + "=" + "9"*5000)
            self.assertNotEqual(forged, EDID)
            self.assertFalse(validate_edid_marker(TEXT.replace(EDID, forged)))

    def test_reordered_acks_or_missing_display(self):
        self.assertFalse(validate_edid_marker(TEXT.replace(DISPLAY,"")))
        self.assertFalse(validate_edid_marker("\n".join((EDID,DISPLAY,
                "WOLFOS_VIRTIO_GPU_DISPLAY_INFO_TEST_OK",OK))))
    def test_first_failure_is_not_success(self):
        self.assertFalse(validate_edid_marker(TEXT+"\nWOLFOS_VIRTIO_GPU_EDID_LIVE_FAIL stage=decode"))

def base_edid(detailed=(530, 300), base=(53, 30), clock=14850):
    data = bytearray(128)
    data[:8] = bytes.fromhex("00ffffffffffff00")
    data[18:20] = bytes((1, 4))
    data[21:23] = bytes(base)
    data[54:56] = clock.to_bytes(2, "little")
    w, h = detailed
    data[66:69] = bytes((w & 255, h & 255, ((w >> 8) << 4) | (h >> 8)))
    data[-1] = -sum(data) % 256
    return bytes(data)


SCALE_EDID = "WOLFOS_DISPLAY_SCALE_EDID scanout=0 base=" + base_edid().hex()
# Independent fixed fixture: 1920x1080 active geometry, 530x300 mm panel.
SCALE_PREVIEW = (
    "WOLFOS_DISPLAY_SCALE_PREVIEW scanout=0 width=1920 height=1080 source=detailed "
    "mm_width=530 mm_height=300 basis=Measured form=Desktop quarters=4 "
    "dpi_milli=91875 diagonal_centi_inch=2397 logical_width=1920 "
    "logical_height=1080 limited=0 applied=0"
)
SCALE_TEXT = TEXT.replace(EDID, "\n".join((SCALE_EDID, SCALE_PREVIEW, EDID)))


class TestDisplayScalePreview(unittest.TestCase):
    def test_checked_fixture(self):
        self.assertEqual(expected_scale(base_edid(), 1, 1920, 1080), SCALE_PREVIEW)
        self.assertTrue(validate_scale_preview(SCALE_TEXT))

    def test_active_mode_not_edid_preferred_mode(self):
        # The preferred timing remains 1920x1080; actual scanout is 1280x720.
        display = DISPLAY.replace("width=1920 height=1080", "width=1280 height=720")
        preview = expected_scale(base_edid(), 1, 1280, 720)
        changed = SCALE_TEXT.replace(DISPLAY, display)
        self.assertFalse(validate_scale_preview(changed))
        self.assertTrue(validate_scale_preview(changed.replace(SCALE_PREVIEW, preview)))

    def test_missing_duplicate_or_reordered_records(self):
        for line in (SCALE_EDID, SCALE_PREVIEW):
            self.assertFalse(validate_scale_preview(SCALE_TEXT.replace(line, "")))
            self.assertFalse(validate_scale_preview(SCALE_TEXT + "\n" + line))
        moved = SCALE_TEXT.replace(SCALE_EDID + "\n", "").replace(
            EDID, SCALE_EDID + "\n" + EDID)
        self.assertFalse(validate_scale_preview(moved))

    def test_tampered_output(self):
        for old, new in (
            ("source=detailed", "source=base"),
            ("mm_width=530", "mm_width=531"),
            ("basis=Measured", "basis=Resolution"),
            ("quarters=4", "quarters=5"),
            ("dpi_milli=91875", "dpi_milli=91876"),
            ("logical_width=1920", "logical_width=1919"),
            ("limited=0", "limited=1"),
            ("applied=0", "applied=1"),
        ):
            with self.subTest(old=old):
                self.assertFalse(validate_scale_preview(
                    SCALE_TEXT.replace(SCALE_PREVIEW, SCALE_PREVIEW.replace(old, new))))

    def test_unsupported_or_damaged_edid(self):
        for offset in (0, 36, 127):
            data = bytearray(base_edid())
            data[offset] ^= 1
            self.assertFalse(validate_scale_preview(
                SCALE_TEXT.replace(SCALE_EDID, SCALE_EDID[:-256] + data.hex())))
        self.assertIsNone(expected_scale(b"", 1, 1920, 1080))

    def test_size_precedence_and_safe_fallback(self):
        self.assertIn("source=base mm_width=530 mm_height=300",
                      expected_scale(base_edid(detailed=(0, 300)), 1, 1920, 1080))
        unknown = expected_scale(base_edid(detailed=(0, 0), base=(53, 0)), 1, 3840, 2160)
        self.assertIn("source=none mm_width=0 mm_height=0 basis=Resolution", unknown)
        self.assertIn("quarters=8", unknown)
        # Both dimensions tiny but syntactically valid: implausible density.
        self.assertIn("basis=Resolution", expected_scale(base_edid((1, 1)), 1, 3840, 2160))

    def test_disabled_and_invalid_geometry(self):
        for enabled, width, height, reason in ((0, 1920, 1080, "disabled"),
                                                (1, 0, 1080, "invalid_mode")):
            with self.subTest(reason=reason):
                preview = expected_scale(base_edid(), enabled, width, height)
                self.assertEqual(preview, "WOLFOS_DISPLAY_SCALE_UNAVAILABLE scanout=0 "
                                 f"reason={reason} applied=0")
                display = DISPLAY.replace("scanout0_enabled=1", f"scanout0_enabled={enabled}")
                display = display.replace("width=1920 height=1080", f"width={width} height={height}")
                self.assertTrue(validate_scale_preview(SCALE_TEXT.replace(DISPLAY, display)
                                                       .replace(SCALE_PREVIEW, preview)))

if __name__=="__main__":
    unittest.main()
