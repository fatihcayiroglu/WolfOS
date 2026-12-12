#!/usr/bin/env python3
"""WolfDisplay reference compositor writing its desktop into QEMU scanout.

The kernel composes the fixed desktop from kernel/src/compositor.rs
straight into a 320x200 region of the framebuffer, reads it back after a
full repaint and after a damage-only repaint (one window moved, another
raised), then restores the region. Every number must equal the constants
the host tests publish in that same file.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from qemu_gfx_raster_smoke import SOURCE as RASTER_SOURCE
from qemu_gfx_raster_smoke import published as raster_published
from qemu_gfx_raster_smoke import validate as validate_raster

SOURCE = Path(__file__).resolve().parent.parent / "kernel" / "src" / "compositor.rs"
NAMES = ("FIRST_FNV", "FIRST_WRITTEN", "SECOND_FNV", "SECOND_WRITTEN",
         "SECOND_DRAWN", "SECOND_SKIPPED", "SECOND_X", "SECOND_Y",
         "SECOND_W", "SECOND_H")
FORBIDDEN = ("WOLFOS_COMPOSITOR_FAIL", "WOLFOS_COMPOSITOR_TEST_FAILED",
             "WOLFOS_GPU_DRIVER_LOADED", "WOLFOS_PANIC")


def published(source: str) -> dict:
    """The desktop constants, read from the Rust source."""
    values = {}
    for name in NAMES:
        found = re.findall(rf"pub const {name}: u64 = ([0-9a-fx_]+);", source)
        if len(found) != 1:
            raise ValueError(f"{name} not published exactly once")
        values[name] = int(found[0].replace("_", ""), 0)
    return values


def marker(v: dict) -> str:
    return (
        "WOLFOS_COMPOSITOR_OK size=320x200 at=480,300 windows=4 "
        f"first_written={v['FIRST_WRITTEN']} first_fnv={v['FIRST_FNV']:#018x} "
        f"second_area={v['SECOND_X']},{v['SECOND_Y']},{v['SECOND_W']}x{v['SECOND_H']} "
        f"second_drawn={v['SECOND_DRAWN']} second_skipped={v['SECOND_SKIPPED']} "
        f"second_written={v['SECOND_WRITTEN']} second_fnv={v['SECOND_FNV']:#018x} "
        "match=1 restored=1 native_accel=0"
    )


def validate(output: str, exit_code: int, values: dict, raster_values: dict) -> bool:
    if not validate_raster(output, exit_code, raster_values):
        return False
    if any(flag in output for flag in FORBIDDEN):
        return False
    rows = output.splitlines()
    ours = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_COMPOSITOR")]
    raster = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_GFX_RASTER_OK")]
    fb = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_FB_TEXT_OK ")]
    return (len(ours) == 1 and len(raster) == 1 and len(fb) == 1
            and rows[ours[0]] == marker(values)
            and raster[0] < ours[0] < fb[0])


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: qemu_compositor_smoke.py ISO")
        return 2
    values = published(SOURCE.read_text())
    raster_values = raster_published(RASTER_SOURCE.read_text())
    with tempfile.TemporaryDirectory(prefix="wolfos-compositor-") as d:
        logfile = Path(d) / "serial.log"
        cmd = ["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "1",
               "-vga", "std", "-cdrom", str(Path(sys.argv[1]).resolve()),
               "-boot", "d", "-serial", f"file:{logfile}", "-display", "none",
               "-no-reboot", "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"]
        try:
            result = subprocess.run(cmd, capture_output=True, timeout=120, check=False)
        except (subprocess.TimeoutExpired, FileNotFoundError) as exc:
            print(f"FAIL: QEMU compositor: {exc}")
            if logfile.exists():
                print(logfile.read_text(errors="replace"))
            return 1
        output = logfile.read_text(errors="replace") if logfile.exists() else ""
        print(output)
        if not validate(output, result.returncode, values, raster_values):
            print(f"FAIL: QEMU compositor evidence, exit={result.returncode}")
            print("expected: " + marker(values))
            print(result.stderr.decode(errors="replace"))
            return 1
        print("PASS: the kernel composed the reference desktop into scanout memory; "
              "the full and damage-only repaints match the host checksums and the "
              "region was restored.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
