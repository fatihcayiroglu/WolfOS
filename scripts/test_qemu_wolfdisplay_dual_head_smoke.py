#!/usr/bin/env python3
import tempfile
import unittest
from pathlib import Path

from qemu_wolfdisplay_dual_head_smoke import check_capture, check_dual, connected_loopback, expected_head, ppm, scene

# The lines QEMU 8.2 gave with both heads at 1024x768.
REAL = [
    "WOLFOS_VIRTIO_GPU_SCANOUTS_OK enabled=2 total=16",
    "WOLFOS_WOLFDISPLAY_CAPTURE stage=extended",
    "WOLFOS_WOLFDISPLAY_CAPTURE stage=mirrored",
    "WOLFOS_WOLFDISPLAY_HOTPLUG stage=resize",
    "WOLFOS_WOLFDISPLAY_RECONFIGURED stage=resized events=1 generation=2 scanout1=800x600 enabled=1 edid_preferred=800x600 refresh_millihz=74999 extended1=1024,0,800x600 bounds=1824x768 shown=1",
    "WOLFOS_WOLFDISPLAY_CAPTURE stage=resized",
    "WOLFOS_WOLFDISPLAY_HOTPLUG stage=grow",
    "WOLFOS_WOLFDISPLAY_RECONFIGURED stage=grown events=1 generation=3 scanout1=1600x900 enabled=1 edid_preferred=1600x900 refresh_millihz=74999 extended1=1024,0,1600x900 bounds=2624x900 shown=1",
    "WOLFOS_WOLFDISPLAY_CAPTURE stage=grown",
    "WOLFOS_WOLFDISPLAY_HOTPLUG stage=restore",
    "WOLFOS_WOLFDISPLAY_RECONFIGURED stage=restored events=1 generation=4 scanout1=1024x768 enabled=1 edid_preferred=1024x768 refresh_millihz=74993 extended1=1024,0,1024x768 bounds=2048x768 shown=1",
    "WOLFOS_WOLFDISPLAY_CAPTURE stage=restored",
    "WOLFOS_VIRTIO_GPU_DISPLAY_INFO_OK req=256 resp=4353 used_idx=1 used_head=0 used_len=408 scanout0_enabled=1 width=1024 height=768 notify_writes=1 driver_ok=15 reset=0 queue_disabled=1 frames_allocated=2798 frames_released=2798 response_dma_verified=1 pmm_leak=0 qemu_only=1",
    "WOLFOS_VIRTIO_GPU_EDID_LIVE_OK scanout=0 edid_size=1024 modes=7 preferred_width=1024 preferred_height=768 refresh_millihz=74993 gpu_timing_proof_required=1 mode_writes=0 used_idx=2 used_head=0 used_len=1056 fence_verified=1 negotiated_edid=1 notify_writes=3 driver_ok=15 reset=0 queue_disabled=1 frames_allocated=2798 frames_released=2798 pmm_leak=0 qemu_only=1",
    "WOLFOS_WOLFDISPLAY_HEAD scanout=1 device_scanouts=2 enabled=1 width=1024 height=768 edid_size=1024 modes=7 preferred_width=1024 preferred_height=768 refresh_millihz=74993 manufacturer=RHT product=1234 used_idx=3 used_len=1056 mode_writes=0",
    "WOLFOS_WOLFDISPLAY_LAYOUT outputs=2 primary=0 extended0=0,0,1024x768 extended1=1024,0,1024x768 extended_bounds=2048x768 mirrored_bounds=1024x768 pointer_to=1:4,10 drawn=1",
    "WOLFOS_WOLFDISPLAY_DRAWN heads=2 resources=5 width=1024 height=768 pixels=4279296 commands=81 captures=5 extended=1 mirrored=1 display_changes=3 generation=4 scanouts_disabled=2 resources_released=5 frames_allocated=2798 frames_released=2798",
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

    def test_high_resolution_requires_exact_large_backing_reclamation(self):
        # Construct a high-resolution transcript for the validator, not
        # evidence of an actual emulator run.
        grow = (3840, 2160)
        pages = (grow[0] * grow[1] * 4 + 4095) // 4096
        pixels = 4279296 - 1600 * 900 + grow[0] * grow[1]
        lines = [
            line.replace("1600x900", "3840x2160")
                .replace("bounds=2624x900", "bounds=4864x2160")
                .replace("pixels=4279296", f"pixels={pixels}")
            for line in REAL
        ]
        index = next(i for i, line in enumerate(lines) if line.startswith("WOLFOS_WOLFDISPLAY_DRAWN "))
        proof = f"WOLFOS_WOLFDISPLAY_LARGE_BACKING frames_allocated={pages} frames_released={pages} reset=1"
        lines.insert(index, proof)
        high = "\n".join(lines) + "\n"
        self.assertIsNone(check_dual(high, grow))
        self.assertIsNotNone(check_dual(high, (2560, 1440)))
        for incorrect in ("", proof.replace("reset=1", "reset=0"),
                          proof.replace(f"frames_released={pages}", f"frames_released={pages - 1}"),
                          proof + "\n" + proof):
            self.assertIsNotNone(check_dual(high.replace(proof, incorrect), grow))

    def test_connected_qmp_has_two_connected_endpoints(self):
        host, guest = connected_loopback()
        with host, guest:
            host.sendall(b"qmp")
            self.assertEqual(guest.recv(3), b"qmp")
            guest.sendall(b"ok")
            self.assertEqual(host.recv(2), b"ok")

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
        for change in (("extended1=1024,0", "extended1=1280,0"),
                       ("extended_bounds=2048x768", "extended_bounds=2048x800"),
                       ("mirrored_bounds=1024x768", "mirrored_bounds=2048x768"),
                       ("pointer_to=1:4,10", "pointer_to=0:1023,10"),
                       ("primary=0", "primary=1"),
                       ("drawn=1", "drawn=0")):
            self.assertIsNotNone(check_dual(log(change)), msg=change)

    def test_the_drawing_must_be_whole(self):
        for change in (("commands=81", "commands=80"), ("captures=5 extended", "captures=4 extended"),
                       ("display_changes=3 generation=4", "display_changes=2 generation=3"),
                       ("pixels=4279296", "pixels=2839296"), ("resources_released=5", "resources_released=4"),
                       ("resources=5 width", "resources=4 width"),
                       ("stage=mirrored", "stage=extended")):
            self.assertIsNotNone(check_dual(log(change)), msg=change)
        self.assertIsNotNone(check_dual(log(drop="WOLFOS_WOLFDISPLAY_DRAWN")))
        self.assertIsNotNone(check_dual(log() + "WOLFOS_WOLFDISPLAY_DRAW_FAIL stage=timeout commands=3\n"))

    def test_each_display_change_must_be_read_and_laid_out(self):
        for change in (("generation=2 scanout1=800x600", "generation=1 scanout1=800x600"),
                       ("edid_preferred=800x600", "edid_preferred=1024x768"),
                       ("scanout1=800x600 enabled=1", "scanout1=640x480 enabled=1"),
                       ("bounds=1824x768", "bounds=2048x768"),
                       ("bounds=1824x768 shown=1", "bounds=1824x768 shown=0"),
                       ("bounds=2048x768 shown=1", "bounds=2048x768 shown=0"),
                       ("HOTPLUG stage=restore", "HOTPLUG stage=resize"),
                       ("events=1 generation=3", "events=0 generation=3"),
                       ("scanout1=1600x900 enabled=1", "scanout1=1280x720 enabled=1"),
                       ("bounds=2624x900", "bounds=2624x768"),
                       ("HOTPLUG stage=grow", "HOTPLUG stage=restore")):
            self.assertIsNotNone(check_dual(log(change)), msg=change)
        self.assertIsNotNone(check_dual(log(drop="WOLFOS_WOLFDISPLAY_RECONFIGURED stage=restored")))

    def test_screendumps_must_show_each_heads_part(self):
        first, second = expected_head(0, 1024, 768), expected_head(1024, 1024, 768)
        shot = lambda pixels: (1024, 768, pixels)
        self.assertIsNone(check_capture("extended", [shot(first), shot(second)]))
        self.assertIsNotNone(check_capture("extended", [shot(first)]))
        self.assertIsNotNone(check_capture("extended", [shot(first), shot(second), shot(second)]))
        self.assertIsNone(check_capture("mirrored", [shot(first), shot(first)]))
        self.assertIsNotNone(check_capture("extended", [shot(first), shot(first)]))
        self.assertIsNotNone(check_capture("mirrored", [shot(first), shot(second)]))
        self.assertIsNotNone(check_capture("extended", [shot(second), shot(second)]))
        one_off = bytearray(second)
        one_off[-1] ^= 1
        self.assertIsNotNone(check_capture("extended", [shot(first), shot(bytes(one_off))]))
        self.assertIsNotNone(check_capture("extended", [(800, 600, first), shot(second)]))
        # After the resize the second head is drawn again at 800x600, at its
        # place in the new layout; a head left off or showing its old
        # picture fails.
        resized = (800, 600, expected_head(1024, 800, 600))
        self.assertIsNone(check_capture("resized", [shot(first), resized]))
        vga = (640, 480, expected_head(1024, 640, 480))
        self.assertIsNone(check_capture("resized", [shot(first), vga], resize=(640, 480)))
        self.assertIsNotNone(check_capture("resized", [shot(first), (640, 480, bytes(640 * 480 * 3))]))
        self.assertIsNotNone(check_capture("resized", [shot(first), shot(second)]))
        self.assertIsNotNone(check_capture("resized", [shot(first), (800, 600, expected_head(0, 800, 600))]))
        # Larger than the first resource after the grow.
        self.assertIsNone(check_capture("grown", [shot(first), (1600, 900, expected_head(1024, 1600, 900))]))
        self.assertIsNotNone(check_capture("grown", [shot(first), shot(second)]))
        self.assertIsNone(check_capture("restored", [shot(first), shot(second)]))
        self.assertEqual(scene(1024, 0)[0], 128)

    def test_a_first_pixel_that_looks_like_a_blank_is_a_pixel(self):
        with tempfile.TemporaryDirectory() as work:
            path = Path(work) / "screen.ppm"
            for first in (0x20, 0x0a, 0x0b, 0x0c, 0x41):
                pixels = bytes([first] * 3 + [1, 2, 3])
                path.write_bytes(b"P6\n2 1\n255\n" + pixels)
                self.assertEqual(ppm(path), (2, 1, pixels))
            path.write_bytes(b"P6\n2 1\n255\n" + pixels[1:])
            self.assertRaisesRegex(ValueError, "short", ppm, path)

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
