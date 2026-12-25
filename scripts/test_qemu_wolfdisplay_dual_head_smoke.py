#!/usr/bin/env python3
import unittest

from qemu_wolfdisplay_dual_head_smoke import check_dual

# The lines QEMU 8.2 gave with a 1280x800 first head and the second asked
# for at 1024x768.
REAL = [
    "WOLFOS_VIRTIO_GPU_SCANOUTS_OK enabled=2 total=16",
    "WOLFOS_VIRTIO_GPU_DISPLAY_INFO_OK req=256 resp=4353 used_idx=1 used_head=0 used_len=408 scanout0_enabled=1 width=1280 height=800 notify_writes=1 driver_ok=15 reset=0 queue_disabled=1 frames_allocated=5 frames_released=5 response_dma_verified=1 pmm_leak=0 qemu_only=1",
    "WOLFOS_VIRTIO_GPU_EDID_LIVE_OK scanout=0 edid_size=1024 modes=7 preferred_width=1280 preferred_height=800 refresh_millihz=74994 gpu_timing_proof_required=1 mode_writes=0 used_idx=2 used_head=0 used_len=1056 fence_verified=1 negotiated_edid=1 notify_writes=3 driver_ok=15 reset=0 queue_disabled=1 frames_allocated=5 frames_released=5 pmm_leak=0 qemu_only=1",
    "WOLFOS_WOLFDISPLAY_HEAD scanout=1 device_scanouts=2 enabled=1 width=1024 height=768 edid_size=1024 modes=7 preferred_width=1024 preferred_height=768 refresh_millihz=74993 manufacturer=RHT product=1234 used_idx=3 used_len=1056 mode_writes=0",
    "WOLFOS_WOLFDISPLAY_LAYOUT outputs=2 primary=0 extended0=0,0,1280x800 extended1=1280,0,1024x768 extended_bounds=2304x800 mirrored_bounds=1024x768 pointer_to=1:4,10 drawn=0",
    "WOLFOS_VIRTIO_GPU_DISPLAY_INFO_TEST_OK",
    "WOLFOS_VIRTIO_GPU_EDID_LIVE_TEST_OK",
]


def log(change=None, drop=None):
    lines = list(REAL)
    if change:
        old, new = change
        lines = [line.replace(old, new) for line in lines]
    if drop:
        lines = [line for line in lines if not line.startswith(drop)]
    return "\n".join(lines) + "\n"


class DualHeadTests(unittest.TestCase):
    def test_the_real_log(self):
        self.assertIsNone(check_dual(log()))

    def test_the_second_head_must_be_what_qemu_was_asked_for(self):
        for change in (("device_scanouts=2", "device_scanouts=1"),
                       ("scanout=1 device_scanouts=2 enabled=1", "scanout=1 device_scanouts=2 enabled=0"),
                       ("width=1024 height=768 edid", "width=800 height=600 edid"),
                       ("preferred_width=1024", "preferred_width=1280"),
                       ("manufacturer=RHT product=1234 used_idx=3", "manufacturer=XYZ product=1234 used_idx=3"),
                       ("enabled=2 total=16", "enabled=1 total=16"),
                       ("notify_writes=3", "notify_writes=2")):
            self.assertIsNotNone(check_dual(log(change)), msg=change)

    def test_the_layout_must_follow_from_both_heads(self):
        for change in (("extended1=1280,0", "extended1=1024,0"),
                       ("extended_bounds=2304x800", "extended_bounds=2304x768"),
                       ("mirrored_bounds=1024x768", "mirrored_bounds=1280x800"),
                       ("pointer_to=1:4,10", "pointer_to=0:1279,10"),
                       ("primary=0", "primary=1"),
                       ("drawn=0", "drawn=1")):
            self.assertIsNotNone(check_dual(log(change)), msg=change)

    def test_missing_failed_or_out_of_order(self):
        for prefix in ("WOLFOS_WOLFDISPLAY_HEAD", "WOLFOS_WOLFDISPLAY_LAYOUT", "WOLFOS_VIRTIO_GPU_EDID_LIVE_TEST_OK"):
            self.assertIsNotNone(check_dual(log(drop=prefix)), msg=prefix)
        self.assertIsNotNone(check_dual(log() + "WOLFOS_WOLFDISPLAY_DUAL_HEAD_FAIL stage=one_scanout\n"))
        swapped = list(REAL)
        h = next(i for i, l in enumerate(swapped) if l.startswith("WOLFOS_WOLFDISPLAY_HEAD"))
        swapped[h], swapped[h + 1] = swapped[h + 1], swapped[h]
        self.assertIsNotNone(check_dual("\n".join(swapped) + "\n"))


if __name__ == "__main__":
    unittest.main()
