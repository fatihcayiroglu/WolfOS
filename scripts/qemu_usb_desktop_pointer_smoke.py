#!/usr/bin/env python3
"""WolfOS live desktop on QEMU's USB tablet and USB keyboard, in QEMU.

QEMU gets an xHCI controller with a usb-tablet on its first USB 2 port and
a usb-kbd on its third, so the kernel enumerates the tablet first. The
tablet is configured as in the xHCI smoke, then set to report only on a
change (SET_IDLE 0) and kept, with no transfer outstanding. The keyboard
types the same line as the USB keyboard desktop smoke
(LIVE_KEYS in kernel/src/desktop_terminal_live.rs), and from then on one
MSI-X handler serves both devices' interrupt IN endpoints for good.

After the line, the tablet clicks the panel through QMP `input-send-event`
(an absolute move, a press, a release), `sendkey a` is pressed while the
panel has the keys, the tablet clicks the terminal, and `sendkey b` is
typed. The kernel prints every tablet report as it decoded and scaled it,
and the focus after it. The key on the panel must reach no program, the
key after the click back must be read, and the bytes read, the repaint
counts and the screen checksum must equal the POINTER_* constants the host
tests publish in the same file; the run ends with exit code 33.

Every click and key reaches the guest only as USB HID reports from QEMU's
usb-tablet and usb-kbd; never serial input, never a synthetic queue write.
"""
from __future__ import annotations

import json
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile
import time

from qemu_desktop_terminal_live_smoke import SOURCE, connect_monitor, published, wait_for
from qemu_desktop_terminal_smoke import fnv, rust_bytes

# The tablet first, so it is configured before the keyboard's path starts
# the desktop, which never returns.
DEVICES = (("usb-tablet", 1), ("usb-kbd", 3))
TABLET_PORT, KEYBOARD_PORT = 5, 7
FORBIDDEN = ("WOLFOS_DESKTOP_LIVE_FAIL", "WOLFOS_DESKTOP_USB_FAIL", "WOLFOS_XHCI_ERROR",
             "WOLFOS_XHCI_TEST_FAILED", "WOLFOS_PANIC", "WOLFOS_GPU_DRIVER_LOADED",
             # The keyboard-only proof's ending, the typed-line path and its
             # teardown must not run, and the kernel must not return from
             # the xHCI proof.
             "WOLFOS_DESKTOP_USB_KEEP_WAIT", "WOLFOS_DESKTOP_USB_KEPT",
             "WOLFOS_XHCI_TYPE_WAIT", "WOLFOS_XHCI_TYPED", "WOLFOS_BOOT_OK")
FIRST_KEY = "a"
WIDTH, HEIGHT = 320, 200
PANEL_ID, TERMINAL_ID = "panel", "terminal"
# Reports the typed line takes on QEMU's usb-kbd (see the keyboard desktop
# smoke), and the two keys after it, a press and a release each.
LINE_REPORTS = 28
AFTER_LINE_REPORTS = 4
POINTER_REPORTS = 6
TIMEOUT = 90
# Seconds to let a key's last report arrive (QEMU's usb-kbd reports at most
# every 8 ms) before the tablet moves.
SETTLE = 0.5

HID_WAIT = re.compile(r"WOLFOS_XHCI_HID_WAIT port=(\d+) slot=(\d+) dci=(\d+)")
READY = re.compile(r"WOLFOS_DESKTOP_USB_READY port=(\d+) slot=(\d+) dci=(\d+) "
                   r"vector=0x44 layout=tr-q focus=terminal")
POINTER_READY = re.compile(r"WOLFOS_DESKTOP_POINTER_READY port=(\d+) slot=(\d+) dci=(\d+) "
                           r"absolute=1 x_max=(0x[0-9a-f]+) y_max=(0x[0-9a-f]+) "
                           r"buttons=(\d+) outstanding=1")
WAIT = re.compile(r"WOLFOS_DESKTOP_POINTER_WAIT reports=(\d+) messages=(\d+) focus=terminal")
REPORT = re.compile(r"WOLFOS_DESKTOP_POINTER report=(\d+) buttons=(\d+) x=(\d+) y=(\d+) "
                    r"at=(\d+),(\d+) focus=(\w+)")
CLICK = re.compile(r"WOLFOS_DESKTOP_POINTER_CLICK n=(\d) focus=(\w+)")
KEY = re.compile(r"WOLFOS_DESKTOP_POINTER_KEY usage=0x04 focus=panel read=0 reads=(\d+)")
OK = re.compile(
    r"WOLFOS_DESKTOP_POINTER_OK clicks=2 pointer_reports=(?P<pointer>\d+) "
    r"key_reports=(?P<keys>\d+) after_line=(?P<after>\d+) messages=(?P<messages>\d+) "
    r"exact=(?P<exact>\d+) pointer_ring_wraps=(?P<wraps>\d+) focus=terminal panel_key_read=0 "
    r"published=1 withdrawn=0 outstanding=2")
RING_ENTRIES = 8


def pointer_values(source: str) -> dict:
    """The pointer proof's constants, read from the Rust source."""
    values = published(source)
    for name, kind in (("POINTER_FNV", "u64"), ("POINTER_WRITTEN", "u64"),
                       ("POINTER_REPAINTS", "u32"), ("POINTER_MAX", "i32")):
        found = re.findall(rf"pub const {name}: {kind} = ([0-9a-fx_]+);", source)
        if len(found) != 1:
            raise ValueError(f"{name} not published exactly once")
        values[name] = int(found[0].replace("_", ""), 0)
    for name in ("POINTER_PANEL", "POINTER_TERMINAL"):
        found = re.findall(rf"pub const {name}: \(i32, i32\) = \((\d+), (\d+)\);", source)
        if len(found) != 1:
            raise ValueError(f"{name} not published exactly once")
        values[name] = tuple(int(n) for n in found[0])
    for name in ("POINTER_PANEL_KEY", "POINTER_TERMINAL_KEY"):
        found = re.findall(rf'pub const {name}: &str = "([a-z])";', source)
        if len(found) != 1:
            raise ValueError(f"{name} not published exactly once")
        values[name] = found[0]
    found = re.findall(r'pub const POINTER_READ: &\[u8\] = "((?:[^"\\]|\\.)*)"\.as_bytes\(\);',
                       source)
    if len(found) != 1:
        raise ValueError("POINTER_READ not published exactly once")
    values["POINTER_READ"] = rust_bytes(found[0])
    if values["POINTER_PANEL_KEY"] != FIRST_KEY:
        raise ValueError("the panel key must be the key KEY checks (usage 0x04)")
    return values


def scale(value: int, maximum: int, span: int) -> int:
    """The kernel's `scale`: the device's whole range covers the desktop."""
    if not 0 <= value <= maximum:
        raise ValueError("pointer value out of range")
    return value * span // (maximum + 1)


def expected_reports(values: dict) -> list[tuple]:
    """The six tablet reports, as the kernel prints them: buttons, x, y,
    the desktop point and the focus after the report."""
    rows = []
    for at, before, after in ((values["POINTER_PANEL"], TERMINAL_ID, PANEL_ID),
                              (values["POINTER_TERMINAL"], PANEL_ID, TERMINAL_ID)):
        point = (scale(at[0], values["POINTER_MAX"], WIDTH),
                 scale(at[1], values["POINTER_MAX"], HEIGHT))
        rows += [(0, *at, *point, before), (1, *at, *point, after), (0, *at, *point, after)]
    return rows


def ok_pattern(values: dict) -> re.Pattern:
    """The desktop's success line for the pointer session."""
    read = values["POINTER_READ"]
    return re.compile(
        f"WOLFOS_DESKTOP_LIVE_OK keyboard=usb-xhci-msix layout=tr-q "
        f"reads={len(values['LIVE_KEYS']) + 1} read={len(read)} read_fnv={fnv(read):#018x} "
        r"irqs=(\d+) eois=(\d+) dropped=0 "
        f"repaints={values['POINTER_REPAINTS']} written={values['POINTER_WRITTEN']} "
        f"image_fnv={values['POINTER_FNV']:#018x} full_fnv={values['POINTER_FNV']:#018x} "
        f"scanout_fnv={values['POINTER_FNV']:#018x} match=1 restored=1 native_accel=0"
    )


def only(rows: list[str], regex: re.Pattern, prefix: str):
    """The index and match of the one row starting with `prefix`."""
    found = [(i, row) for i, row in enumerate(rows) if row.startswith(prefix)]
    if len(found) != 1:
        return None, None
    match = regex.fullmatch(found[0][1])
    return (found[0][0], match) if match else (None, None)


def validate(output: str, values: dict) -> str | None:
    """None when the evidence holds, otherwise what is wrong."""
    for flag in FORBIDDEN:
        if flag in output:
            return f"{flag} on serial"
    rows = [row.rstrip("\r") for row in output.splitlines()]
    wait_at, wait = only(rows, HID_WAIT, "WOLFOS_XHCI_HID_WAIT ")
    ready_at, ready = only(rows, READY, "WOLFOS_DESKTOP_USB_READY")
    pready_at, pready = only(rows, POINTER_READY, "WOLFOS_DESKTOP_POINTER_READY")
    if wait is None or ready is None or pready is None:
        return "keyboard wait, desktop ready or pointer ready line missing or malformed"
    if wait.groups() != ready.groups() or int(ready[1]) != KEYBOARD_PORT:
        return "desktop served another port, slot or endpoint than the keyboard"
    port, slot, dci, x_max, y_max, buttons = pready.groups()
    if int(port) != TABLET_PORT or slot == ready[2] or dci != "3":
        return "pointer ready line names another device than the tablet"
    if int(x_max, 16) != values["POINTER_MAX"] or int(y_max, 16) != values["POINTER_MAX"]:
        return "tablet range differs from the published one"
    if int(buttons) < 3:
        return f"tablet has {buttons} buttons"
    count = len(values["LIVE_KEYS"])
    typed = [(i, row) for i, row in enumerate(rows) if row.startswith("WOLFOS_DESKTOP_TYPED")]
    if [row for _, row in typed] != [f"WOLFOS_DESKTOP_TYPED reads={n}"
                                     for n in range(1, count + 2)]:
        return "reads differ from one per key and one after the click back"
    pwait_at, pwait = only(rows, WAIT, "WOLFOS_DESKTOP_POINTER_WAIT")
    if pwait is None:
        return "pointer wait line missing or malformed"
    reports = [(i, REPORT.fullmatch(row)) for i, row in enumerate(rows)
               if row.startswith("WOLFOS_DESKTOP_POINTER report=")]
    if any(match is None for _, match in reports):
        return "pointer report line malformed"
    got = [tuple(int(n) for n in m.groups()[:6]) + (m[7],) for _, m in reports]
    numbered = [(n, *row) for n, row in enumerate(expected_reports(values), 1)]
    if got != numbered:
        return f"pointer reports differ: {got}"
    clicks = [(i, CLICK.fullmatch(row)) for i, row in enumerate(rows)
              if row.startswith("WOLFOS_DESKTOP_POINTER_CLICK")]
    if [m.groups() if m else None for _, m in clicks] != [("1", PANEL_ID), ("2", TERMINAL_ID)]:
        return "clicks differ from the panel, then the terminal"
    key_at, key = only(rows, KEY, "WOLFOS_DESKTOP_POINTER_KEY")
    if key is None or int(key[1]) != count:
        return "the panel's key line is missing or the program read it"
    live = [(i, row) for i, row in enumerate(rows) if row.startswith("WOLFOS_DESKTOP_LIVE_OK")]
    if len(live) != 1:
        return "no single desktop success line"
    live_at, live_row = live[0]
    match = ok_pattern(values).fullmatch(live_row)
    if not match:
        return "desktop success line differs from the published pointer screen"
    irqs, eois = (int(n) for n in match.groups())
    ok_at, ok = only(rows, OK, "WOLFOS_DESKTOP_POINTER_OK")
    if ok is None:
        return "pointer success line missing or malformed"
    # The pointer ready line follows the keyboard's desktop ready line.
    if not (wait_at < ready_at < pready_at < typed[0][0] and typed[count - 1][0] < pwait_at
            < reports[0][0] and reports[2][0] < clicks[0][0] < key_at < reports[3][0]
            and reports[5][0] < clicks[1][0] < typed[count][0] < live_at < ok_at):
        return "evidence out of order"
    line_reports, line_messages = (int(n) for n in pwait.groups())
    if line_reports not in (LINE_REPORTS - 1, LINE_REPORTS):
        return f"line took {line_reports} reports"
    pointer, keys, after = int(ok["pointer"]), int(ok["keys"]), int(ok["after"])
    if pointer != POINTER_REPORTS or keys != LINE_REPORTS + AFTER_LINE_REPORTS \
            or after != keys - line_reports:
        return f"service took {pointer} pointer and {keys} key reports, {after} after the line"
    if irqs != eois or int(ok["messages"]) != irqs or line_messages > irqs:
        return "messages and EOIs differ"
    # One message per report, keyboard or tablet.
    if not int(ok["messages"]) == int(ok["exact"]) == pointer + keys:
        return "messages differ from one per report"
    # The tablet's ring: the idle report read while it was configured, then
    # one outstanding transfer plus one replacement per report; each lap
    # holds RING_ENTRIES - 1 of them.
    if int(ok["wraps"]) != (1 + 1 + pointer - 1) // (RING_ENTRIES - 1):
        return "tablet ring wraps differ from the report count"
    return None


class Qmp:
    """A QMP connection: greeting, capabilities, then one command at a time."""

    def __init__(self, path: Path):
        deadline = time.monotonic() + TIMEOUT
        while True:
            self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            try:
                self.sock.connect(str(path))
                break
            except (FileNotFoundError, ConnectionRefusedError):
                self.sock.close()
                if time.monotonic() > deadline:
                    raise TimeoutError("QEMU QMP socket did not appear")
                time.sleep(0.1)
        self.sock.settimeout(10)
        self.buffer = b""
        if "QMP" not in self.read():
            raise RuntimeError("no QMP greeting")
        self.command("qmp_capabilities")

    def read(self) -> dict:
        while b"\n" not in self.buffer:
            chunk = self.sock.recv(4096)
            if not chunk:
                raise RuntimeError("QMP connection closed")
            self.buffer += chunk
        line, self.buffer = self.buffer.split(b"\n", 1)
        return json.loads(line)

    def command(self, name: str, arguments: dict | None = None) -> None:
        message = {"execute": name}
        if arguments is not None:
            message["arguments"] = arguments
        self.sock.sendall(json.dumps(message).encode() + b"\n")
        while True:
            reply = self.read()
            if "return" in reply:
                return
            if "error" in reply:
                raise RuntimeError(f"QMP {name}: {reply['error']}")

    def click(self, at: tuple[int, int]) -> None:
        """An absolute move, then a left press, then its release: three
        input events, so three tablet reports."""
        self.command("input-send-event", {"events": [
            {"type": "abs", "data": {"axis": "x", "value": at[0]}},
            {"type": "abs", "data": {"axis": "y", "value": at[1]}}]})
        for down in (True, False):
            self.command("input-send-event", {"events": [
                {"type": "btn", "data": {"down": down, "button": "left"}}]})

    def close(self) -> None:
        self.sock.close()


def qemu_command(iso: Path, monitor: Path, qmp: Path) -> list[str]:
    cmd = ["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2",
           "-vga", "std", "-cdrom", str(iso.resolve()), "-boot", "d",
           "-serial", "stdio", "-monitor", f"unix:{monitor},server,nowait",
           "-qmp", f"unix:{qmp},server,nowait",
           "-display", "none", "-no-reboot",
           "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
           "-device", "qemu-xhci,id=xhci"]
    for device, port in DEVICES:
        cmd += ["-device", f"{device},bus=xhci.0,port={port}"]
    return cmd


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: qemu_usb_desktop_pointer_smoke.py ISO")
        return 2
    values = pointer_values(SOURCE.read_text())
    with tempfile.TemporaryDirectory(prefix="wolfos-usb-pointer-") as tmp:
        monitor_path = Path(tmp) / "monitor.sock"
        qmp_path = Path(tmp) / "qmp.sock"
        try:
            proc = subprocess.Popen(qemu_command(Path(sys.argv[1]), monitor_path, qmp_path),
                                    stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                    stderr=subprocess.PIPE, bufsize=0)
        except FileNotFoundError:
            print("missing qemu-system-x86_64")
            return 2
        output = bytearray()
        try:
            wait_for(proc, output, b"WOLFOS_XHCI_HID_WAIT ")
            monitor = connect_monitor(monitor_path)
            qmp = Qmp(qmp_path)
            try:
                monitor.sendall(f"sendkey {FIRST_KEY}\n".encode("ascii"))
                wait_for(proc, output, b"WOLFOS_DESKTOP_POINTER_READY ")
                wait_for(proc, output, b"outstanding=1\r\n")
                for n, key in enumerate(values["LIVE_KEYS"], 1):
                    monitor.sendall(f"sendkey {key}\n".encode("ascii"))
                    wait_for(proc, output, f"WOLFOS_DESKTOP_TYPED reads={n}\r\n".encode())
                    print(f"PASS: USB keyboard sendkey {key} read={n}")
                wait_for(proc, output, b"WOLFOS_DESKTOP_POINTER_WAIT ")
                # Let Enter's release report arrive first, so every message
                # carries one report from one device.
                time.sleep(SETTLE)
                qmp.click(values["POINTER_PANEL"])
                wait_for(proc, output, b"WOLFOS_DESKTOP_POINTER_CLICK n=1 focus=panel\r\n")
                print("PASS: USB tablet click on the panel")
                monitor.sendall(f"sendkey {values['POINTER_PANEL_KEY']}\n".encode("ascii"))
                wait_for(proc, output, b"WOLFOS_DESKTOP_POINTER_KEY ")
                print("PASS: key on the panel reached no program")
                qmp.click(values["POINTER_TERMINAL"])
                wait_for(proc, output, b"WOLFOS_DESKTOP_POINTER_CLICK n=2 focus=terminal\r\n")
                print("PASS: USB tablet click back on the terminal")
                monitor.sendall(f"sendkey {values['POINTER_TERMINAL_KEY']}\n".encode("ascii"))
                wait_for(proc, output, b"outstanding=2\r\n")
            finally:
                monitor.close()
                qmp.close()
            proc.wait(timeout=TIMEOUT)
        except (RuntimeError, TimeoutError, OSError, ValueError,
                subprocess.TimeoutExpired) as exc:
            print(f"FAIL: {exc}")
            print(bytes(output[-3000:]).decode(errors="replace"))
            return 1
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
        output.extend(proc.stdout.read() or b"")
        text = bytes(output).decode(errors="replace")
        print(text)
        if proc.returncode != 33:
            print(f"FAIL: QEMU exit {proc.returncode}, expected 33")
            return 1
        problem = validate(text, values)
        if problem is not None:
            print(f"FAIL: {problem}")
            return 1
        print("PASS: clicks on QEMU's USB tablet moved the keys from the desktop terminal to "
              "the panel and back through the same xHCI MSI-X handler as the USB keyboard; "
              "the key pressed on the panel reached no program, the key after the click back "
              "was read, and the screen matches the host checksum, reached scanout memory "
              "exactly and was restored.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
