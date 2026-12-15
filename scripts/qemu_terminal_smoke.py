#!/usr/bin/env python3
"""WolfTerminal session drawn in the real QEMU framebuffer.

The kernel plays the fixed session from kernel/src/terminal_render.rs
frame by frame, shows the 240x120 result in a region of the scanout, reads
it back and restores the region. Its frame and cell counts and its FNV-1a
checksum must equal the constants the host tests publish in that same
file, so one source of truth decides both.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from qemu_gpu_sw_queue_smoke import validate as validate_queue

SOURCE = Path(__file__).resolve().parent.parent / "kernel" / "src" / "terminal_render.rs"
FORBIDDEN = ("WOLFOS_TERMINAL_FAIL", "WOLFOS_TERMINAL_TEST_FAILED",
             "WOLFOS_GPU_DRIVER_LOADED", "WOLFOS_PANIC")


def published(source: str) -> dict:
    """The session constants, read from the Rust source."""
    values = {}
    for name, kind in (("FNV", "u64"), ("FRAMES", "u32"), ("CELLS", "u32")):
        found = re.findall(rf"pub const {name}: {kind} = ([0-9a-fx_]+);", source)
        if len(found) != 1:
            raise ValueError(f"{name} not published exactly once")
        values[name] = int(found[0].replace("_", ""), 0)
    return values


def marker(values: dict) -> str:
    return (
        "WOLFOS_TERMINAL_OK grid=40x12 size=240x120 at=992,640 "
        f"frames={values['FRAMES']} cells={values['CELLS']} "
        f"image_fnv={values['FNV']:#018x} scanout_fnv={values['FNV']:#018x} "
        "match=1 restored=1 native_accel=0"
    )


def validate(output: str, exit_code: int, values: dict) -> bool:
    if not validate_queue(output, exit_code):
        return False
    if any(flag in output for flag in FORBIDDEN):
        return False
    rows = output.splitlines()
    ours = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_TERMINAL")]
    queue = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_GPU_SW_QUEUE_OK")]
    fb = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_FB_TEXT_OK ")]
    return (len(ours) == 1 and len(queue) == 1 and len(fb) == 1
            and rows[ours[0]] == marker(values)
            and queue[0] < ours[0] < fb[0])


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: qemu_terminal_smoke.py ISO")
        return 2
    values = published(SOURCE.read_text())
    with tempfile.TemporaryDirectory(prefix="wolfos-terminal-") as d:
        logfile = Path(d) / "serial.log"
        cmd = ["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "1",
               "-vga", "std", "-cdrom", str(Path(sys.argv[1]).resolve()),
               "-boot", "d", "-serial", f"file:{logfile}", "-display", "none",
               "-no-reboot", "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"]
        try:
            result = subprocess.run(cmd, capture_output=True, timeout=90, check=False)
        except (subprocess.TimeoutExpired, FileNotFoundError) as exc:
            print(f"FAIL: QEMU terminal: {exc}")
            if logfile.exists():
                print(logfile.read_text(errors="replace"))
            return 1
        output = logfile.read_text(errors="replace") if logfile.exists() else ""
        print(output)
        if not validate(output, result.returncode, values):
            print(f"FAIL: QEMU terminal evidence, exit={result.returncode}")
            print("expected: " + marker(values))
            print(result.stderr.decode(errors="replace"))
            return 1
        print("PASS: the terminal session rendered in the kernel matches the host "
              "checksum, reached scanout memory exactly and was restored.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
