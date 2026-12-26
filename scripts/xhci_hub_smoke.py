#!/usr/bin/env python3
"""Require WolfOS's xHCI driver to find a keyboard behind a USB hub (ADR-0398).

QEMU gets one qemu-xhci controller with its usb-hub on the first USB 2 port,
QEMU's USB keyboard on that hub's first port and the USB tablet on the
controller's third port, and boots the xhci-smoke kernel. The kernel must
enumerate the hub, read its hub descriptor, configure its status-change
interrupt endpoint with the slot marked as a hub, set its configuration,
power its ports, take the status-change report naming the keyboard's port,
reset and enable that port, and then address the keyboard by its route
string and run the same keyboard proof as on a root port: one key pressed
through QEMU's monitor, then a typed line read back as "help", taken by
interrupt. The tablet beside the hub must still work.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

from xhci_smoke import EXPECTED_TYPED, FORBIDDEN, KEY, KEYBOARD, TYPED, press_key_when_waiting

# QEMU's usb-hub: eight ports, full speed.
HUB_PORTS = 8
HUB_QEMU_PORT = 1
KEYBOARD_HUB_PORT = 1
# The hub sits on the xHCI's first USB 2 root port, the tablet on its third.
ROOT_PORT = 5
TABLET_PORT = 7
HUB = re.compile(
    r"(?m)^WOLFOS_XHCI_HUB slot=(?P<slot>[0-9]+) root_port=(?P<root>[0-9]+) ports=(?P<ports>[0-9]+) "
    r"power_on_ms=(?P<power>[0-9]+) dci=(?P<dci>[0-9]+) changed=(?P<changed>0x[0-9a-f]{4}) "
    r"connected=(?P<connected>[0-9]+) configured=1\r?$"
)
HUB_PORT = re.compile(
    r"(?m)^WOLFOS_XHCI_HUB_PORT hub_slot=(?P<slot>[0-9]+) port=(?P<port>[0-9]+) "
    r"status_before=(?P<before>0x[0-9a-f]{4}) status_after=(?P<after>0x[0-9a-f]{4}) "
    r"speed=(?P<speed>[a-z]+) route=(?P<route>0x[0-9a-f]+)\r?$"
)
ROUTED = re.compile(
    r"(?m)^WOLFOS_XHCI_ROUTED slot=(?P<slot>[0-9]+) root_port=(?P<root>[0-9]+) "
    r"route=(?P<route>0x[0-9a-f]+) speed=(?P<speed>[a-z]+)\r?$"
)
DEVICE = re.compile(r"(?m)^WOLFOS_XHCI_DEVICE port=(?P<port>[0-9]+) slot=(?P<slot>[0-9]+) .* if_class=(?P<class>0x[0-9a-f]{2}) ")
HID_IDLE = re.compile(r"(?m)^WOLFOS_XHCI_HID_IDLE port=([0-9]+) idle_ms=([0-9]+) length=6 ")
OK = re.compile(r"(?m)^WOLFOS_XHCI_OK ports_connected=2 .*bus_master_left=0 frames_returned=1 unmapped=1\r?$")


def one(regex, output, name):
    found = list(regex.finditer(output))
    return (found[0], None) if len(found) == 1 else (None, f"want exactly one {name} line, found {len(found)}")


def check_hub(output: str) -> str | None:
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    lines = {}
    for name, regex in (("HUB", HUB), ("HUB_PORT", HUB_PORT), ("ROUTED", ROUTED), ("KEYBOARD", KEYBOARD),
                        ("TYPED", TYPED), ("OK", OK)):
        lines[name], problem = one(regex, output, name)
        if problem:
            return problem
    hub, port, routed, keyboard, typed = (lines[n] for n in ("HUB", "HUB_PORT", "ROUTED", "KEYBOARD", "TYPED"))
    devices = {int(m.group("slot")): m for m in DEVICE.finditer(output)}
    if len(devices) != 3:
        return f"{len(devices)} devices enumerated, want the hub, the keyboard behind it and the tablet"
    if devices.get(int(hub.group("slot"))) is None or devices[int(hub.group("slot"))].group("class") != "0x09":
        return "the hub's slot is not a hub-class device"
    if int(hub.group("root")) != ROOT_PORT or int(hub.group("ports")) != HUB_PORTS:
        return f"the hub is on root port {hub.group('root')} with {hub.group('ports')} ports"
    if int(hub.group("connected")) != 1 or int(hub.group("changed"), 16) & (1 << KEYBOARD_HUB_PORT) == 0:
        return "the hub's status-change report did not name the keyboard's port as the one connected"
    if port.group("slot") != hub.group("slot") or int(port.group("port")) != KEYBOARD_HUB_PORT:
        return "the keyboard was not found on the hub's first port"
    after = int(port.group("after"), 16)
    if after & 0x3 != 0x3 or after & (1 << 4) or port.group("speed") != "full":
        return f"the hub port is {port.group('after')}, not connected, enabled and out of reset at full speed"
    if int(port.group("route"), 16) != KEYBOARD_HUB_PORT or int(routed.group("route"), 16) != KEYBOARD_HUB_PORT:
        return "the keyboard's route string is not the hub port"
    if int(routed.group("root")) != ROOT_PORT or routed.group("speed") != "full":
        return "the keyboard is not addressed through the hub's root port at full speed"
    keyboard_slot = int(routed.group("slot"))
    if devices.get(keyboard_slot) is None or devices[keyboard_slot].group("class") != "0x03":
        return "the routed device is not the keyboard"
    if keyboard.group("letters") != KEY:
        return f"the keyboard reported {keyboard.group('letters')!r} for the key pressed"
    for field, value in EXPECTED_TYPED.items():
        if typed.group(field) != value:
            return f"typed {field}={typed.group(field)}, want {value}"
    tablet = [int(m.group(1)) for m in HID_IDLE.finditer(output)]
    if tablet != [TABLET_PORT]:
        return "the tablet beside the hub did not return its report"
    return None


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: xhci_hub_smoke.py ISO")
        return 2
    with tempfile.TemporaryDirectory(prefix="wolfos-xhci-hub-") as tmp:
        serial = Path(tmp) / "serial.log"
        monitor = Path(tmp) / "monitor.sock"
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2",
            "-vga", "std", "-cdrom", str(Path(sys.argv[1]).resolve()), "-boot", "d",
            "-serial", f"file:{serial}", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "-device", "qemu-xhci,id=xhci",
            "-device", f"usb-hub,bus=xhci.0,port={HUB_QEMU_PORT},id=hub",
            "-device", f"usb-kbd,bus=xhci.0,port={HUB_QEMU_PORT}.{KEYBOARD_HUB_PORT}",
            "-device", "usb-tablet,bus=xhci.0,port=3",
            "-monitor", f"unix:{monitor},server,nowait",
        ]
        deadline = time.monotonic() + 120
        try:
            proc = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        except FileNotFoundError:
            print("FAIL: qemu-system-x86_64 missing")
            return 1
        key_problem = press_key_when_waiting(proc, serial, monitor, deadline)
        try:
            _, stderr = proc.communicate(timeout=max(1.0, deadline - time.monotonic()))
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.communicate()
            print(serial.read_text(errors="replace") if serial.exists() else "")
            print("FAIL: xHCI hub smoke timed out")
            return 1
        output = serial.read_text(errors="replace") if serial.exists() else ""
        print(output)
        problem = None if proc.returncode == 33 else f"QEMU exit {proc.returncode}, expected 33"
        problem = problem or key_problem or check_hub(output)
        if problem:
            print(f"FAIL: {problem}")
            print(stderr.decode(errors="replace"))
            return 1
        print("PASS: the xHCI driver configured QEMU's USB hub, powered its ports, took its status-change report, "
              "reset the keyboard's port and drove the keyboard by its route string: a key and a typed line came "
              "through; the tablet beside the hub still worked")
        return 0


if __name__ == "__main__":
    sys.exit(main())
