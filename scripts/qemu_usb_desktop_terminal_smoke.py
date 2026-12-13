#!/usr/bin/env python3
"""WolfOS desktop terminal typed on QEMU's USB keyboard, kept served.

QEMU gets the xHCI controller and USB keyboard of the xHCI driver smoke
(scripts/xhci_smoke.py). The kernel enumerates the keyboard as there, takes
the first key press and release by polling, then serves the keyboard from
its MSI-X handler for good: each boot report goes whole to the desktop,
which turns it into HID presses and releases and types into the focused
terminal window on the Turkish Q layout. The keys are the same HMP
`sendkey` entries as the PS/2 live desktop smoke (LIVE_KEYS in
kernel/src/desktop_terminal_live.rs), and the bytes read, the repaint
counts and the screen checksum must equal the same published constants:
the USB and PS/2 keyboards give the same screen.

After the line the keyboard service is never withdrawn or re-armed. One more
`sendkey a` must reach the kernel through the same service before the run
ends with exit code 33. Every key reaches the guest only as USB HID reports
from QEMU's usb-kbd; never serial input, never a synthetic queue write.
"""
from __future__ import annotations

from pathlib import Path
import re
import subprocess
import sys
import tempfile

from qemu_desktop_terminal_live_smoke import (SOURCE, connect_monitor, pattern, published,
                                              wait_for)
from xhci_smoke import DEVICES

FORBIDDEN = ("WOLFOS_DESKTOP_LIVE_FAIL", "WOLFOS_DESKTOP_USB_FAIL", "WOLFOS_XHCI_ERROR",
             "WOLFOS_XHCI_TEST_FAILED", "WOLFOS_PANIC", "WOLFOS_GPU_DRIVER_LOADED",
             # The typed-line path and its teardown must not run, and the
             # kernel must not return from the xHCI proof.
             "WOLFOS_XHCI_TYPE_WAIT", "WOLFOS_XHCI_TYPED", "WOLFOS_BOOT_OK")
FIRST_KEY = "a"
KEPT_KEY = "a"
# Reports the typed line takes: QEMU's usb-kbd turns each key into set-1
# bytes and sends one report per byte. Right Alt carries a prefix byte on
# its press and its release.
LINE_REPORTS = 28
# The kept key: its press and its release.
KEPT_REPORTS = 2
TIMEOUT = 90

HID_WAIT = re.compile(r"WOLFOS_XHCI_HID_WAIT port=(\d+) slot=(\d+) dci=(\d+)")
READY = re.compile(r"WOLFOS_DESKTOP_USB_READY port=(\d+) slot=(\d+) dci=(\d+) "
                   r"vector=0x44 layout=tr-q focus=terminal")
KEEP_WAIT = re.compile(r"WOLFOS_DESKTOP_USB_KEEP_WAIT reports=(\d+) messages=(\d+)")
KEPT = re.compile(
    r"WOLFOS_DESKTOP_USB_KEPT usage=0x04 reports=(?P<reports>\d+) after_line=(?P<after>\d+) "
    r"messages=(?P<messages>\d+) exact=(?P<exact>\d+) rollovers=0 ring_wraps=(?P<wraps>\d+) "
    r"published=1 withdrawn=0 outstanding=1")
RING_ENTRIES = 8


def only(rows: list[str], regex: re.Pattern, prefix: str):
    """The one row starting with `prefix`, fully matching `regex`."""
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
    if wait is None or ready is None:
        return "keyboard wait or desktop ready line missing or malformed"
    if wait.groups() != ready.groups():
        return "desktop served another port, slot or endpoint than the keyboard"
    count = len(values["LIVE_KEYS"])
    typed = [(i, row) for i, row in enumerate(rows) if row.startswith("WOLFOS_DESKTOP_TYPED")]
    if [row for _, row in typed] != [f"WOLFOS_DESKTOP_TYPED reads={n}" for n in range(1, count + 1)]:
        return "reads differ from one per key"
    ok = [(i, row) for i, row in enumerate(rows) if row.startswith("WOLFOS_DESKTOP_LIVE_OK")]
    if len(ok) != 1:
        return "no single desktop success line"
    ok_at, ok_row = ok[0]
    match = pattern(values, "usb-xhci-msix").fullmatch(ok_row)
    if not match:
        return "desktop success line differs from the published screen"
    irqs, eois = (int(n) for n in match.groups())
    keep_at, keep = only(rows, KEEP_WAIT, "WOLFOS_DESKTOP_USB_KEEP_WAIT")
    kept_at, kept = only(rows, KEPT, "WOLFOS_DESKTOP_USB_KEPT")
    if keep is None or kept is None:
        return "kept-key lines missing or malformed"
    if not (wait_at < ready_at < typed[0][0] and typed[-1][0] < ok_at < keep_at < kept_at):
        return "evidence out of order"
    line_reports, line_messages = (int(n) for n in keep.groups())
    if irqs != eois or line_messages != irqs:
        return "messages and EOIs differ"
    # Enter's release may arrive before or after the line is done.
    if line_reports not in (LINE_REPORTS - 1, LINE_REPORTS):
        return f"line took {line_reports} reports"
    reports, after = int(kept["reports"]), int(kept["after"])
    if reports != LINE_REPORTS + KEPT_REPORTS or after != reports - line_reports:
        return f"service took {reports} reports, {after} after the line"
    # One message per report, as in the xHCI smoke.
    if not int(kept["messages"]) == int(kept["exact"]) == reports:
        return "messages differ from one per report"
    # Transfers queued on the ring: the polled press and release, then one
    # outstanding transfer plus one replacement per report. Each lap holds
    # RING_ENTRIES - 1 of them; the last entry is the Link TRB.
    if int(kept["wraps"]) != (2 + 1 + reports - 1) // (RING_ENTRIES - 1):
        return "transfer ring wraps differ from the report count"
    return None


def qemu_command(iso: Path, monitor: Path) -> list[str]:
    cmd = ["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2",
           "-vga", "std", "-cdrom", str(iso.resolve()), "-boot", "d",
           "-serial", "stdio", "-monitor", f"unix:{monitor},server,nowait",
           "-display", "none", "-no-reboot",
           "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
           "-device", "qemu-xhci,id=xhci"]
    for device, port in DEVICES:
        cmd += ["-device", f"{device},bus=xhci.0,port={port}"]
    return cmd


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: qemu_usb_desktop_terminal_smoke.py ISO")
        return 2
    values = published(SOURCE.read_text())
    with tempfile.TemporaryDirectory(prefix="wolfos-usb-desktop-") as tmp:
        monitor_path = Path(tmp) / "monitor.sock"
        try:
            proc = subprocess.Popen(qemu_command(Path(sys.argv[1]), monitor_path),
                                    stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                    stderr=subprocess.PIPE, bufsize=0)
        except FileNotFoundError:
            print("missing qemu-system-x86_64")
            return 2
        output = bytearray()
        try:
            wait_for(proc, output, b"WOLFOS_XHCI_HID_WAIT ")
            monitor = connect_monitor(monitor_path)
            try:
                monitor.sendall(f"sendkey {FIRST_KEY}\n".encode("ascii"))
                wait_for(proc, output, b"focus=terminal\r\n")
                for n, key in enumerate(values["LIVE_KEYS"], 1):
                    monitor.sendall(f"sendkey {key}\n".encode("ascii"))
                    wait_for(proc, output, f"WOLFOS_DESKTOP_TYPED reads={n}\r\n".encode())
                    print(f"PASS: USB keyboard sendkey {key} read={n}")
                wait_for(proc, output, b"WOLFOS_DESKTOP_USB_KEEP_WAIT ")
                monitor.sendall(f"sendkey {KEPT_KEY}\n".encode("ascii"))
                wait_for(proc, output, b"outstanding=1\r\n")
            finally:
                monitor.close()
            proc.wait(timeout=TIMEOUT)
        except (RuntimeError, TimeoutError, OSError, subprocess.TimeoutExpired) as exc:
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
        print("PASS: keys pressed on QEMU's USB keyboard reached the desktop terminal through "
              "the xHCI MSI-X handler on Turkish Q; the screen matches the PS/2 run's host "
              "checksum, reached scanout memory exactly and was restored; after the line the "
              "same keyboard service, never withdrawn or re-armed, delivered one more key.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
