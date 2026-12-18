#!/usr/bin/env python3
"""WolfOS desktop terminal typed on the emulated PS/2 keyboard, in QEMU.

QEMU's HMP `sendkey` presses real i8042 keys, one `sendkey` per entry of
LIVE_KEYS in kernel/src/desktop_terminal_live.rs. The kernel takes each
byte from its IRQ1 queue, turns scan code set 1 into USB HID usages, routes
them through the desktop to the focused terminal window on the Turkish Q
layout and a program that echoes them, and shows every repaint in the
framebuffer. After Enter it reads the region back and restores it. The
bytes read, the repaint counts and the FNV-1a checksum of the screen must
equal the constants the host tests publish in that same file. Never serial
input, never a synthetic queue write.
"""
from __future__ import annotations

import os
from pathlib import Path
import re
import select
import socket
import subprocess
import sys
import tempfile
import time

from qemu_desktop_terminal_smoke import fnv, rust_bytes

SOURCE = Path(__file__).resolve().parent.parent / "kernel" / "src" / "desktop_terminal_live.rs"
FORBIDDEN = ("WOLFOS_DESKTOP_LIVE_FAIL", "WOLFOS_GPU_DRIVER_LOADED", "WOLFOS_PANIC")
READY = "WOLFOS_DESKTOP_LIVE_READY vector=33 layout=tr-q focus=terminal"
TIMEOUT = 60


def published(source: str) -> dict:
    """The live session constants, read from the Rust source."""
    values = {}
    for name, kind in (("LIVE_FNV", "u64"), ("LIVE_WRITTEN", "u64"), ("LIVE_REPAINTS", "u32")):
        found = re.findall(rf"pub const {name}: {kind} = ([0-9a-fx_]+);", source)
        if len(found) != 1:
            raise ValueError(f"{name} not published exactly once")
        values[name] = int(found[0].replace("_", ""), 0)
    found = re.findall(r'pub const LIVE_READ: &\[u8\] = "((?:[^"\\]|\\.)*)"\.as_bytes\(\);', source)
    if len(found) != 1:
        raise ValueError("LIVE_READ not published exactly once")
    values["LIVE_READ"] = rust_bytes(found[0])
    found = re.findall(r"pub const LIVE_KEYS: \[&str; (\d+)\] = \[([^\]]*)\];", source)
    if len(found) != 1:
        raise ValueError("LIVE_KEYS not published exactly once")
    count, body = found[0]
    keys = re.findall(r'"([a-z0-9_-]+)"', body)
    if len(keys) != int(count) or not keys:
        raise ValueError("LIVE_KEYS malformed")
    values["LIVE_KEYS"] = tuple(keys)
    return values


def pattern(values: dict, keyboard: str = "ps2-irq1") -> re.Pattern:
    """The success line; only the IRQ and EOI counts are left open."""
    read = values["LIVE_READ"]
    return re.compile(
        f"WOLFOS_DESKTOP_LIVE_OK keyboard={keyboard} layout=tr-q "
        f"reads={len(values['LIVE_KEYS'])} read={len(read)} read_fnv={fnv(read):#018x} "
        r"irqs=(\d+) eois=(\d+) dropped=0 "
        f"repaints={values['LIVE_REPAINTS']} written={values['LIVE_WRITTEN']} "
        f"image_fnv={values['LIVE_FNV']:#018x} full_fnv={values['LIVE_FNV']:#018x} "
        f"scanout_fnv={values['LIVE_FNV']:#018x} match=1 restored=1 native_accel=0"
    )


def validate(output: str, values: dict) -> bool:
    if any(flag in output for flag in FORBIDDEN):
        return False
    rows = [row.rstrip("\r") for row in output.splitlines()]
    boot = [i for i, row in enumerate(rows) if row == "WOLFOS_BOOT_OK"]
    ready = [i for i, row in enumerate(rows) if row == READY]
    typed = [(i, row) for i, row in enumerate(rows) if row.startswith("WOLFOS_DESKTOP_TYPED")]
    ok = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_DESKTOP_LIVE_OK")]
    if len(boot) != 1 or len(ready) != 1 or len(ok) != 1:
        return False
    count = len(values["LIVE_KEYS"])
    if [row for _, row in typed] != [f"WOLFOS_DESKTOP_TYPED reads={n}" for n in range(1, count + 1)]:
        return False
    if not boot[0] < ready[0] < typed[0][0] or typed[-1][0] > ok[0]:
        return False
    match = pattern(values).fullmatch(rows[ok[0]])
    if not match:
        return False
    irqs, eois = (int(n) for n in match.groups())
    # Every key is at least a make and a break byte, one IRQ1 each.
    return irqs == eois and irqs >= 2 * count


def wait_for(proc: subprocess.Popen, output: bytearray, marker: bytes) -> None:
    deadline = time.monotonic() + TIMEOUT
    while marker not in output:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError(f"missing {marker!r}; tail={bytes(output[-1200:])!r}")
        ready, _, _ = select.select([proc.stdout], [], [], min(remaining, 0.2))
        if ready:
            chunk = os.read(proc.stdout.fileno(), 4096)
            if not chunk:
                raise RuntimeError(f"QEMU serial EOF before {marker!r}")
            output.extend(chunk)
        elif proc.poll() is not None:
            raise RuntimeError(f"QEMU exited {proc.returncode} before {marker!r}")
        if any(flag.encode() in output for flag in FORBIDDEN):
            raise RuntimeError("failure line on serial")


def connect_monitor(path: Path) -> socket.socket:
    deadline = time.monotonic() + TIMEOUT
    while time.monotonic() < deadline:
        monitor = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            monitor.connect(str(path))
            monitor.settimeout(3)
            return monitor
        except (FileNotFoundError, ConnectionRefusedError):
            monitor.close()
            time.sleep(0.1)
    raise TimeoutError("QEMU HMP monitor did not appear")


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: qemu_desktop_terminal_live_smoke.py ISO")
        return 2
    values = published(SOURCE.read_text())
    with tempfile.TemporaryDirectory(prefix="wolfos-desktop-live-") as tmp:
        monitor_path = Path(tmp) / "monitor.sock"
        cmd = ["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "1",
               "-vga", "std", "-cdrom", str(Path(sys.argv[1]).resolve()), "-boot", "d",
               "-serial", "stdio", "-monitor", f"unix:{monitor_path},server,nowait",
               "-display", "none", "-no-reboot"]
        try:
            proc = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                    stderr=subprocess.PIPE, bufsize=0)
        except FileNotFoundError:
            print("missing qemu-system-x86_64")
            return 2
        output = bytearray()
        try:
            wait_for(proc, output, b"WOLFOS_BOOT_OK")
            wait_for(proc, output, READY.encode())
            monitor = connect_monitor(monitor_path)
            try:
                for n, key in enumerate(values["LIVE_KEYS"], 1):
                    monitor.sendall(f"sendkey {key}\n".encode("ascii"))
                    wait_for(proc, output, f"WOLFOS_DESKTOP_TYPED reads={n}\r\n".encode())
                    print(f"PASS: emulated keyboard sendkey {key} read={n}")
                wait_for(proc, output, b"WOLFOS_DESKTOP_LIVE_OK ")
                wait_for(proc, output, b"native_accel=0\r\n")
            finally:
                monitor.close()
        except (RuntimeError, TimeoutError, OSError) as exc:
            print(f"FAIL: {exc}")
            print(bytes(output[-3000:]).decode(errors="replace"))
            return 1
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    proc.kill()
        text = bytes(output).decode(errors="replace")
        print(text)
        if not validate(text, values):
            print("FAIL: live desktop terminal evidence")
            return 1
        print("PASS: keys pressed on QEMU's PS/2 keyboard reached the desktop terminal through "
              "IRQ1 on Turkish Q; the screen matches the host checksum, agrees with a full "
              "repaint, reached scanout memory exactly and was restored.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
