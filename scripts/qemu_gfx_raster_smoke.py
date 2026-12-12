#!/usr/bin/env python3
"""WolfGFX software reference rasterizer drawn in the real QEMU framebuffer.

The kernel renders the reference scene from kernel/src/gfx_raster.rs, shows
it in a 256x160 region of the scanout, reads it back and restores the
region. Its pixel counts and FNV-1a checksums must equal the constants the
host tests publish in that same file, so one source of truth decides both.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from qemu_gpu_sw_queue_smoke import validate as validate_queue

SOURCE = Path(__file__).resolve().parent.parent / "kernel" / "src" / "gfx_raster.rs"
FORBIDDEN = ("WOLFOS_GFX_RASTER_FAIL", "WOLFOS_GFX_RASTER_TEST_FAILED",
             "WOLFOS_GPU_DRIVER_LOADED", "WOLFOS_PANIC")


def published(source: str) -> dict:
    """The scene constants, read from the Rust source."""
    values = {}
    for name in ("COLOR_FNV", "DEPTH_FNV", "COVERED", "WRITTEN"):
        found = re.findall(rf"pub const {name}: u64 = ([0-9a-fx_]+);", source)
        if len(found) != 1:
            raise ValueError(f"{name} not published exactly once")
        values[name] = int(found[0].replace("_", ""), 0)
    return values


def marker(values: dict) -> str:
    return (
        "WOLFOS_GFX_RASTER_OK size=256x160 at=512,320 "
        f"covered={values['COVERED']} written={values['WRITTEN']} "
        f"color_fnv={values['COLOR_FNV']:#018x} "
        f"depth_fnv={values['DEPTH_FNV']:#018x} "
        f"scanout_fnv={values['COLOR_FNV']:#018x} "
        "match=1 restored=1 native_accel=0"
    )


def validate(output: str, exit_code: int, values: dict) -> bool:
    if not validate_queue(output, exit_code):
        return False
    if any(flag in output for flag in FORBIDDEN):
        return False
    rows = output.splitlines()
    ours = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_GFX_RASTER")]
    queue = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_GPU_SW_QUEUE_OK")]
    fb = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_FB_TEXT_OK ")]
    return (len(ours) == 1 and len(queue) == 1 and len(fb) == 1
            and rows[ours[0]] == marker(values)
            and queue[0] < ours[0] < fb[0])


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: qemu_gfx_raster_smoke.py ISO")
        return 2
    values = published(SOURCE.read_text())
    with tempfile.TemporaryDirectory(prefix="wolfos-gfx-raster-") as d:
        logfile = Path(d) / "serial.log"
        cmd = ["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "1",
               "-vga", "std", "-cdrom", str(Path(sys.argv[1]).resolve()),
               "-boot", "d", "-serial", f"file:{logfile}", "-display", "none",
               "-no-reboot", "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"]
        try:
            result = subprocess.run(cmd, capture_output=True, timeout=90, check=False)
        except (subprocess.TimeoutExpired, FileNotFoundError) as exc:
            print(f"FAIL: QEMU software rasterizer: {exc}")
            if logfile.exists():
                print(logfile.read_text(errors="replace"))
            return 1
        output = logfile.read_text(errors="replace") if logfile.exists() else ""
        print(output)
        if not validate(output, result.returncode, values):
            print(f"FAIL: QEMU software rasterizer evidence, exit={result.returncode}")
            print("expected: " + marker(values))
            print(result.stderr.decode(errors="replace"))
            return 1
        print("PASS: the reference scene rendered in the kernel matches the host "
              "checksums, reached scanout memory exactly and was restored.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
