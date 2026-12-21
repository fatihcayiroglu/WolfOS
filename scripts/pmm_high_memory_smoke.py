#!/usr/bin/env python3
"""Boot WolfOS with sparse 65-GiB RAM and validate the live PMM report."""
from __future__ import annotations

import pathlib
import re
import subprocess
import sys
import tempfile
from typing import NamedTuple

from pmm_audit_evidence import validate_pmm_audit

PAGE_SIZE = 4096
MIN_FRAMES_ABOVE_64_GIB = (64 * 1024**3) // PAGE_SIZE
PMM_PATTERN = re.compile(
    r"WOLFOS_PMM_OK regions=(\d+) total_frames=(\d+) free_frames=(\d+) "
    r"metadata_frames=(\d+) bitmap_bytes=(\d+)"
)
HIGH_FRAME_PATTERN = re.compile(r"WOLFOS_PMM_HIGH_FRAME_OK phys=0x([0-9a-f]+)")
EVIDENCE_ORDER = (
    re.compile(r"WOLFOS_LIMINE_OK"),
    re.compile(r"WOLFOS_MEMMAP_OK entries=\d+ usable_mib=\d+"),
    PMM_PATTERN,
    re.compile(r"WOLFOS_PMM_TEST_OK iterations=10000 unique=128"),
    re.compile(r"WOLFOS_PMM_DYNAMIC_OK"),
    HIGH_FRAME_PATTERN,
    re.compile(r"WOLFOS_BOOT_OK"),
)


class PmmStats(NamedTuple):
    regions: int
    total_frames: int
    free_frames: int
    metadata_frames: int
    bitmap_bytes: int


def parse_pmm_stats(output: str) -> PmmStats:
    matches = [match for line in output.splitlines() if (match := PMM_PATTERN.fullmatch(line))]
    if len(matches) != 1:
        raise ValueError(f"expected exactly one PMM statistics record, found {len(matches)}")
    return PmmStats(*(int(value) for value in matches[0].groups()))


def validate_high_memory_output(output: str) -> PmmStats:
    lines = output.splitlines()
    if any(line.startswith(("WOLFOS_PMM_HIGH_FRAME_FAILED", "WOLFOS_PMM_HIGH_FRAME_ERROR"))
           for line in lines):
        raise ValueError("kernel reported a high-frame failure")
    positions = []
    for evidence in EVIDENCE_ORDER:
        indices = [i for i, line in enumerate(lines) if evidence.fullmatch(line)]
        if len(indices) != 1:
            raise ValueError(f"missing boot/PMM evidence or duplicate record: {evidence.pattern}")
        positions.append(indices[0])
    if positions != sorted(positions):
        raise ValueError("boot/PMM evidence is out of order")

    stats = parse_pmm_stats(output)
    if stats.regions == 0:
        raise ValueError("PMM reported no usable regions")
    if stats.total_frames <= MIN_FRAMES_ABOVE_64_GIB:
        raise ValueError(
            f"PMM managed {stats.total_frames} frames; expected more than "
            f"{MIN_FRAMES_ABOVE_64_GIB} (>64 GiB)"
        )

    expected_bitmap_bytes = (stats.total_frames + 7) // 8
    expected_metadata_frames = (expected_bitmap_bytes + PAGE_SIZE - 1) // PAGE_SIZE
    if stats.bitmap_bytes != expected_bitmap_bytes:
        raise ValueError(
            f"bitmap has {stats.bitmap_bytes} bytes; expected {expected_bitmap_bytes}"
        )
    if stats.metadata_frames != expected_metadata_frames:
        raise ValueError(
            f"metadata has {stats.metadata_frames} frames; expected {expected_metadata_frames}"
        )
    if stats.free_frames > stats.total_frames - stats.metadata_frames:
        raise ValueError("PMM free-frame count exceeds memory remaining after metadata")
    high_frame = int(HIGH_FRAME_PATTERN.fullmatch(lines[positions[-2]]).group(1), 16)
    if high_frame < 64 * 1024**3 or high_frame >= 1 << 64 or high_frame % PAGE_SIZE:
        raise ValueError(f"PMM returned invalid >64-GiB frame address 0x{high_frame:x}")
    audit_error = validate_pmm_audit(output)
    if audit_error is not None:
        raise ValueError(f"high-memory bitmap audit: {audit_error}")
    audit_index = next(i for i, line in enumerate(lines) if line.startswith("WOLFOS_PMM_AUDIT_OK "))
    if audit_index <= positions[-2]:
        raise ValueError("high-memory bitmap audit precedes high-frame allocation")
    return stats


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: pmm_high_memory_smoke.py path/to/wolfos-smoke.iso")
        return 2
    iso = pathlib.Path(sys.argv[1]).resolve()
    if not iso.is_file():
        print(f"ERROR: ISO not found: {iso}")
        return 2

    with tempfile.TemporaryDirectory(prefix="wolfos-pmm-high-memory-") as tmp:
        log = pathlib.Path(tmp) / "serial.log"
        ram_backing = pathlib.Path(tmp) / "ram.img"
        with ram_backing.open("wb") as backing:
            backing.truncate(65 * 1024**3)
        command = [
            "qemu-system-x86_64",
            "-object",
            f"memory-backend-file,id=ram,size=65G,mem-path={ram_backing},share=on,prealloc=off",
            "-machine", "q35,memory-backend=ram", "-vga", "std",
            "-cdrom", str(iso), "-boot", "d", "-serial", f"file:{log}",
            "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ]
        try:
            run = subprocess.run(
                command, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                timeout=120, check=False,
            )
        except subprocess.TimeoutExpired:
            print("FAIL: QEMU high-address PMM boot timed out")
            if log.exists():
                print(log.read_text(errors="replace"))
            return 1
        except FileNotFoundError:
            print("FAIL: qemu-system-x86_64 missing")
            return 2

        output = log.read_text(errors="replace") if log.exists() else ""
        print(output)
        try:
            stats = validate_high_memory_output(output)
        except ValueError as error:
            print(f"FAIL: {error}")
            print(run.stderr.decode(errors="replace"))
            return 1
        if run.returncode != 33:
            print(f"FAIL: expected QEMU debug-exit 33, got {run.returncode}")
            print(run.stderr.decode(errors="replace"))
            return 1

        print(
            "PASS: QEMU PMM high-address allocation "
            f"regions={stats.regions} frames={stats.total_frames} "
            f"bitmap_bytes={stats.bitmap_bytes}"
        )
        return 0


if __name__ == "__main__":
    sys.exit(main())
