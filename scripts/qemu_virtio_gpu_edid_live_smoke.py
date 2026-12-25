#!/usr/bin/env python3
"""Require *genuine* QEMU VirtIO GPU GET_DISPLAY_INFO + GET_EDID responses.
No physical GPU, no disks, no synthetic response injected by this script.
"""
from math import isqrt
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from qemu_virtio_gpu_pci_smoke import DUAL_HEAD_FRAMES, display_info_pattern, validate as validate_gpu

EDID = re.compile(
    r"WOLFOS_VIRTIO_GPU_EDID_LIVE_OK scanout=0 edid_size=([0-9]{1,4}) "
    r"modes=([0-9]{1,2}) preferred_width=([0-9]{1,4}) preferred_height=([0-9]{1,4}) "
    r"refresh_millihz=([0-9]{1,7}) gpu_timing_proof_required=1 mode_writes=0 "
    r"used_idx=2 used_head=0 used_len=1056 "
    r"fence_verified=1 negotiated_edid=1 notify_writes=2 driver_ok=15 "
    r"reset=0 queue_disabled=1 frames_allocated=5 frames_released=5 "
    r"pmm_leak=0 qemu_only=1"
)
EDID_NINE = re.compile(EDID.pattern.replace(
    "frames_allocated=5", "frames_allocated=9"
).replace("frames_released=5", "frames_released=9"))
TEST_OK = "WOLFOS_VIRTIO_GPU_EDID_LIVE_TEST_OK"
MONITOR_ID = "WOLFOS_VIRTIO_GPU_MONITOR_ID scanout=0 manufacturer=RHT product=1234"
MONITOR_NAME = "WOLFOS_VIRTIO_GPU_MONITOR_NAME scanout=0 name=QEMU Monitor"

def validate_edid_marker(output: str, frame_count: int = 5, notify_writes: int = 2) -> bool:
    """`notify_writes` is 3 where a second scanout's GET_EDID follows."""
    if frame_count not in (5,9,DUAL_HEAD_FRAMES) or notify_writes not in (2,3):
        return False
    pattern = EDID if frame_count == 5 else EDID_NINE if frame_count == 9 else re.compile(
        EDID.pattern.replace("frames_allocated=5", f"frames_allocated={frame_count}")
        .replace("frames_released=5", f"frames_released={frame_count}"))
    if notify_writes != 2:
        pattern = re.compile(pattern.pattern.replace("notify_writes=2", f"notify_writes={notify_writes}"))
    lines = output.splitlines()
    if any("WOLFOS_VIRTIO_GPU_EDID_LIVE_FAIL" in line for line in lines):
        return False
    matches = [(i, pattern.fullmatch(line)) for i, line in enumerate(lines)
               if line.startswith("WOLFOS_VIRTIO_GPU_EDID_LIVE_OK ")]
    if len(matches) != 1 or matches[0][1] is None:
        return False
    if lines.count(TEST_OK) != 1:
        return False
    index, match = matches[0]
    size, count, width, height, mhz = map(int, match.groups())
    if size < 128 or size > 1024 or size % 128 != 0:
        return False
    if not 1 <= count <= 16 or not 1 <= width <= 8192 or not 1 <= height <= 8192:
        return False
    if not 1000 <= mhz <= 1_000_000:
        return False
    # Prior command must genuinely complete first, and both proofs must
    # precede the kernel's test acknowledgements.
    display_indices = [i for i,line in enumerate(lines)
                       if line.startswith("WOLFOS_VIRTIO_GPU_DISPLAY_INFO_OK ")]
    display_ok_indices = [i for i,line in enumerate(lines)
                          if line == "WOLFOS_VIRTIO_GPU_DISPLAY_INFO_TEST_OK"]
    test_index = lines.index(TEST_OK)
    return (len(display_indices) == len(display_ok_indices) == 1
            and display_indices[0] < index < display_ok_indices[0] < test_index)

# The raw response base block is emitted after DMA completion/reset.
# Recompute the policy independently instead of trusting a self-reported OK.
SCALE_EDID = re.compile(r"WOLFOS_DISPLAY_SCALE_EDID scanout=0 base=([0-9a-f]{256})")
SCALE_PREVIEW_PREFIX = "WOLFOS_DISPLAY_SCALE_PREVIEW "
SCALE_UNAVAILABLE_PREFIX = "WOLFOS_DISPLAY_SCALE_UNAVAILABLE "


def expected_scale(base: bytes, enabled: int, width: int, height: int) -> str | None:
    if (len(base) != 128 or base[:8] != bytes.fromhex("00ffffffffffff00")
            or sum(base) % 256 != 0):
        return None
    if not enabled:
        return SCALE_UNAVAILABLE_PREFIX + "scanout=0 reason=disabled applied=0"
    if not (1 <= width <= 65536 and 1 <= height <= 65536):
        return SCALE_UNAVAILABLE_PREFIX + "scanout=0 reason=invalid_mode applied=0"

    d = base[54:72]
    mm_width = d[12] + (d[14] >> 4) * 256
    mm_height = d[13] + (d[14] & 15) * 256
    if int.from_bytes(d[:2], "little") and mm_width and mm_height:
        source = "detailed"
    elif base[21] and base[22]:
        mm_width, mm_height = base[21] * 10, base[22] * 10
        source = "base"
    else:
        mm_width = mm_height = 0
        source = "none"

    dpi = diagonal = 0
    form, basis = "Desktop", "Resolution"
    if mm_width and mm_height:
        mm2 = mm_width**2 + mm_height**2
        candidate = isqrt((width**2 + height**2) * 25400**2 // mm2)
        if 40000 <= candidate <= 1200000:
            dpi = candidate
            diagonal = isqrt(mm2 * 1000000 // 64516)
            basis = "Measured"
            if diagonal < 750:
                form = "Phone"
            elif diagonal >= 3900:
                form = "Large"
    short = min(width, height)
    if basis == "Measured":
        reference = {"Phone": 160000, "Desktop": 96000, "Large": 48000}[form]
        wanted = (4 * dpi + reference // 2) // reference
    else:
        wanted = (4 * short + 540) // 1080
    wanted = min(16, max(4, wanted))
    quarters = wanted
    while quarters > 4 and short * 4 // quarters < 320:
        quarters -= 1
    return (
        SCALE_PREVIEW_PREFIX
        + f"scanout=0 width={width} height={height} source={source} "
        f"mm_width={mm_width} mm_height={mm_height} basis={basis} form={form} "
        f"quarters={quarters} dpi_milli={dpi} diagonal_centi_inch={diagonal} "
        f"logical_width={width * 4 // quarters} logical_height={height * 4 // quarters} "
        f"limited={int(quarters != wanted)} applied=0"
    )


def validate_scale_preview(output: str, frame_count: int = 5, notify_writes: int = 2) -> bool:
    if not validate_edid_marker(output, frame_count, notify_writes):
        return False
    lines = output.splitlines()
    display_pattern = display_info_pattern(frame_count)
    displays = [(i, display_pattern.fullmatch(line))
                for i, line in enumerate(lines)
                if line.startswith("WOLFOS_VIRTIO_GPU_DISPLAY_INFO_OK ")]
    raw = [(i, SCALE_EDID.fullmatch(line)) for i, line in enumerate(lines)
           if line.startswith("WOLFOS_DISPLAY_SCALE_EDID ")]
    previews = [(i, line) for i, line in enumerate(lines)
                if line.startswith((SCALE_PREVIEW_PREFIX, SCALE_UNAVAILABLE_PREFIX))]
    if len(displays) != 1 or len(raw) != 1 or len(previews) != 1:
        return False
    di, display = displays[0]
    ri, edid = raw[0]
    pi, preview = previews[0]
    if display is None or edid is None:
        return False
    ei = next(i for i, line in enumerate(lines)
              if line.startswith("WOLFOS_VIRTIO_GPU_EDID_LIVE_OK "))
    if not di < ri < pi < ei:
        return False
    enabled, width, height = map(int, display.groups())
    expected = expected_scale(bytes.fromhex(edid.group(1)), enabled, width, height)
    return expected is not None and preview == expected


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: qemu_virtio_gpu_edid_live_smoke.py ISO")
        return 2
    with tempfile.TemporaryDirectory(prefix="wolfos-virtio-gpu-edid-") as work:
        serial = Path(work) / "serial.log"
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "1",
            "-vga", "none", "-device", "virtio-vga",
            "-cdrom", str(Path(sys.argv[1]).resolve()), "-boot", "d",
            "-serial", f"file:{serial}", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ]
        try:
            result = subprocess.run(cmd,capture_output=True,timeout=90,check=False)
        except (FileNotFoundError, subprocess.TimeoutExpired) as error:
            print(f"FAIL: genuine QEMU GET_EDID run: {error}")
            print(serial.read_text(errors="replace") if serial.exists() else "")
            return 1
        output = serial.read_text(errors="replace") if serial.exists() else ""
        print(output)
        if not validate_gpu(output,result.returncode,require_display_info=True):
            print("FAIL: prerequisite real QEMU GPU/GET_DISPLAY_INFO proof missing")
            return 1
        if not validate_edid_marker(output):
            print("FAIL: strict second GET_EDID DMA/EDID/reset proof missing")
            return 1
        if not validate_scale_preview(output):
            print("FAIL: read-only EDID display-scale preview missing or inconsistent")
            return 1
        monitor_lines = [line for line in output.splitlines()
                         if line.startswith(("WOLFOS_VIRTIO_GPU_MONITOR_ID ",
                                             "WOLFOS_VIRTIO_GPU_MONITOR_NAME "))]
        if monitor_lines != [MONITOR_ID, MONITOR_NAME]:
            print("FAIL: QEMU monitor identification proof missing")
            return 1
        print("PASS: two real QEMU GPU responses, EDID timings and scale preview validated, reset-before-free")
        return 0

if __name__=="__main__":
    sys.exit(main())
