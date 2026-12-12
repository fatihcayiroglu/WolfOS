#!/usr/bin/env python3
"""WolfOS desktop with a terminal window, played in the real QEMU framebuffer.

The kernel plays the fixed desktop session from kernel/src/terminal_window.rs:
a click to a panel and back, then a line typed on the Turkish Q layout into
a program that echoes it and answers, each step repainted by damage only.
It shows the 320x200 result in a region of the scanout, reads it back and
restores the region. The bytes the program read, the repaint counts and the
FNV-1a checksum of the screen must equal the constants the host tests
publish in that same file, so one source of truth decides both. The key
events are scripted USB HID usages, not a live keyboard.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import qemu_terminal_smoke as terminal

SOURCE = Path(__file__).resolve().parent.parent / "kernel" / "src" / "terminal_window.rs"
FORBIDDEN = ("WOLFOS_DESKTOP_TERMINAL_FAIL", "WOLFOS_DESKTOP_TERMINAL_TEST_FAILED",
             "WOLFOS_GPU_DRIVER_LOADED", "WOLFOS_PANIC")


def fnv(data: bytes) -> int:
    value = 0xcbf29ce484222325
    for byte in data:
        value = ((value ^ byte) * 0x100000001b3) & 0xFFFFFFFFFFFFFFFF
    return value


def rust_bytes(literal: str) -> bytes:
    """A Rust string literal's UTF-8 bytes; only the escapes used here."""
    out = bytearray()
    i = 0
    while i < len(literal):
        char = literal[i]
        if char != "\\":
            out += char.encode("utf-8")
            i += 1
            continue
        escape = literal[i + 1]
        if escape == "x":
            out.append(int(literal[i + 2:i + 4], 16))
            i += 4
            continue
        simple = {"r": 13, "n": 10, "t": 9, "\\": 92, '"': 34, "0": 0}
        if escape not in simple:
            raise ValueError(f"unsupported escape \\{escape}")
        out.append(simple[escape])
        i += 2
    return bytes(out)


def published(source: str) -> dict:
    """The session constants, read from the Rust source."""
    values = {}
    for name, kind in (("FNV", "u64"), ("WRITTEN", "u64"), ("REPAINTS", "u32")):
        found = re.findall(rf"pub const {name}: {kind} = ([0-9a-fx_]+);", source)
        if len(found) != 1:
            raise ValueError(f"{name} not published exactly once")
        values[name] = int(found[0].replace("_", ""), 0)
    found = re.findall(r'pub const READ: &\[u8\] = "((?:[^"\\]|\\.)*)"\.as_bytes\(\);', source)
    if len(found) != 1:
        raise ValueError("READ not published exactly once")
    values["READ"] = rust_bytes(found[0])
    return values


def marker(values: dict) -> str:
    return (
        "WOLFOS_DESKTOP_TERMINAL_OK screen=320x200 at=640,96 layout=tr-q "
        f"read={len(values['READ'])} read_fnv={fnv(values['READ']):#018x} "
        f"repaints={values['REPAINTS']} written={values['WRITTEN']} "
        f"image_fnv={values['FNV']:#018x} full_fnv={values['FNV']:#018x} "
        f"scanout_fnv={values['FNV']:#018x} match=1 restored=1 native_accel=0"
    )


def validate(output: str, exit_code: int, values: dict, terminal_values: dict) -> bool:
    if not terminal.validate(output, exit_code, terminal_values):
        return False
    if any(flag in output for flag in FORBIDDEN):
        return False
    rows = output.splitlines()
    ours = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_DESKTOP_TERMINAL")]
    term = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_TERMINAL_OK ")]
    fb = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_FB_TEXT_OK ")]
    return (len(ours) == 1 and len(term) == 1 and len(fb) == 1
            and rows[ours[0]] == marker(values)
            and term[0] < ours[0] < fb[0])


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: qemu_desktop_terminal_smoke.py ISO")
        return 2
    values = published(SOURCE.read_text())
    terminal_values = terminal.published(terminal.SOURCE.read_text())
    with tempfile.TemporaryDirectory(prefix="wolfos-desktop-terminal-") as d:
        logfile = Path(d) / "serial.log"
        cmd = ["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "1",
               "-vga", "std", "-cdrom", str(Path(sys.argv[1]).resolve()),
               "-boot", "d", "-serial", f"file:{logfile}", "-display", "none",
               "-no-reboot", "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"]
        try:
            result = subprocess.run(cmd, capture_output=True, timeout=90, check=False)
        except (subprocess.TimeoutExpired, FileNotFoundError) as exc:
            print(f"FAIL: QEMU desktop terminal: {exc}")
            if logfile.exists():
                print(logfile.read_text(errors="replace"))
            return 1
        output = logfile.read_text(errors="replace") if logfile.exists() else ""
        print(output)
        if not validate(output, result.returncode, values, terminal_values):
            print(f"FAIL: QEMU desktop terminal evidence, exit={result.returncode}")
            print("expected: " + marker(values))
            print(result.stderr.decode(errors="replace"))
            return 1
        print("PASS: the desktop terminal session played in the kernel matches the host "
              "checksum, agrees with a full repaint, reached scanout memory exactly and "
              "was restored.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
