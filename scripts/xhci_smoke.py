#!/usr/bin/env python3
"""Require WolfOS's native xHCI driver core to drive QEMU's USB host controller.

QEMU gets one qemu-xhci controller with a USB keyboard on its first USB 2
port and a USB tablet on its third. The kernel must decode the capability
registers, group the root hub ports by Supported Protocol, halt and reset
the controller, build its context array, command ring and event ring in
kernel frames, run it, complete 20 No-Op commands, Enable Slot and Disable
Slot, have Disable Slot for a never-enabled slot refused as Slot Not
Enabled, wrap the command ring three times and the event ring once, then
reset both connected USB 2 ports, see a Port Status Change event for each
and find each enabled in U0. It then addresses each device in a slot of
its own, reads its device descriptor (first eight bytes, then all of it)
and its whole configuration descriptor over endpoint 0. Each HID device is
then configured: Configure Endpoint for its interrupt IN endpoint must leave
the slot Configured and the endpoint Running, and SET_CONFIGURATION must
complete, and the interface's report descriptor is read and parsed: the
keyboard's must describe the boot report (modifiers, a reserved byte, six
key slots), the tablet's an absolute pointer whose layout, applied by this
script to the tablet's own report, gives the values the kernel decoded.
The boot keyboard goes to boot protocol with idle 0 and its first
report must hold the one key this script presses through QEMU's monitor
(`sendkey a`, after the kernel says it is waiting), its second all keys up.
Then, after a second wait line, the script types h, e, l, x, Backspace, p,
Enter; the kernel decodes every report into key presses, feeds them to the
console's line editor and must read back "help", parsed as the shell's help
command, with the 8-entry interrupt ring wrapped through its Link TRB.
Those reports are taken by the interrupt handler itself: the wait line
names the vector MSI-X entry 0 is aimed at on the BSP, and the handler
must have served one message per report, each carrying exactly that one
event, acknowledged each once, found IMAN.IP already clear on every
message (xHCI 4.17.5), and the kernel must have put the MSI-X entry,
interrupter, SVR and 8259 masks back.
The tablet gets a 4 ms idle period and must return its 6-byte report. Each
slot stays enabled until every device is done; then the slots are disabled.
Finally it stops and resets the controller,
checks that the reset cleared its ring and array pointers, turns bus
mastering off and gives back its frames and mappings.

The expected port numbers, capability values and protocol ranges come from
QEMU 8.2.2's hcd-xhci model, and the descriptors from its dev-hid and desc
models (high-speed descriptors, msos-desc on, so bcdUSB reads 0x0200), not from anything
the kernel prints.
"""
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile
import time

PAGE = 4096
NOOPS = 20
COMMAND_ENTRIES = 8
EVENT_ENTRIES = 16
# 20 No-Ops, Enable Slot, Disable Slot, refused Disable Slot.
COMMANDS = NOOPS + 3
# QEMU: usb3 ports 1-4 come first, so USB 2 port n is root hub port 4 + n.
DEVICES = (("usb-kbd", 1), ("usb-tablet", 3))
# Per device, in port order: slot (QEMU hands out the lowest free slot and
# the address it sets is the slot number), and interface class, subclass
# and protocol (HID boot keyboard; HID tablet, no boot protocol).
# slot, address, interface class/subclass/protocol and bInterval per port:
# the boot keyboard polls every 2^(7-1) microframes, the tablet every 2^(4-1).
EXPECTED_DEVICES = {
    5: ("1", "1", "0x03", "0x01", "0x01", "7"),
    7: ("2", "2", "0x03", "0x00", "0x00", "4"),
}
# Shared by both QEMU HID devices, which QEMU attaches at high speed with its
# high-speed descriptors (CI run 48944697174 reported speed=high).
EXPECTED_DESCRIPTOR = {
    "speed": "high", "max_packet0": "64", "usb": "0x0200", "class": "0x00",
    "vendor": "0x0627", "product": "0x0001", "release": "0x0000", "configurations": "1",
    "config": "1", "interfaces": "1", "total": "34", "hid": "1", "endpoint": "0x81",
    "type": "interrupt", "ep_max_packet": "8", "transfers": "4",
}
EXPECTED_PORTS = tuple(4 + usb2_port for _, usb2_port in DEVICES)
# Endpoint 0x81 is DCI 3; the Interval field is bInterval - 1 at high speed.
# Requests: SET_CONFIGURATION, then SET_PROTOCOL and SET_IDLE for the
# keyboard, SET_IDLE alone for the tablet.
EXPECTED_CONFIGURED = {
    5: ("1", "3", "3", "6", "1", "3"),
    7: ("2", "3", "3", "3", "1", "2"),
}
KEYBOARD_PORT = 5
TABLET_PORT = 7
# HMP sendkey a: usage 0x04 down, then every key up.
KEY = "a"
# Then a line typed key by key, with a typo fixed by Backspace; decoded
# into the console's line editor it must read "help" and parse as the
# shell's help command.
TYPE_KEYS = ("h", "e", "l", "x", "backspace", "p", "ret")
TYPE_GAP_SECONDS = 0.3
EXPECTED_TYPED = {"text": "help", "command": "help", "presses": "7", "backspaces": "1",
                  "rollovers": "0", "unmapped": "0", "ring_entries": "8"}
TYPED_MAX_REPORTS = 48
# The typed line's reports arrive by interrupt: interrupter 0 signals MSI-X
# entry 0, aimed at the BSP on this vector, once per report.
MSIX_VECTOR = "0x44"
EXPECTED_KEYBOARD = {
    "modifiers": "0x00", "keys": "04", "letters": "a", "press_length": "8",
    "release_empty": "1", "release_length": "8",
}
# QEMU's tablet report: buttons, x and y (16 bits each), wheel; nothing has
# moved the pointer, so it reads all zero.
EXPECTED_IDLE = ("4", "6", "000000000000")
# The report descriptors QEMU's devices hand out: each starts with its
# Generic Desktop application collection (keyboard, mouse).
DESCRIPTOR_PREFIX = {5: "05010906a101", 7: "05010902a101"}
REPORT_DESCRIPTOR_MAX = 256
CC_SUCCESS = 1
CC_SLOT_NOT_ENABLED = 11

FORBIDDEN = (
    "WOLFOS_XHCI_ERROR",
    "WOLFOS_XHCI_TEST_FAILED",
    "WOLFOS_SMP_TEST_FAILED",
    # Every exception except the deliberate boot-time int3 (#BP) self-test.
    "WOLFOS_EXCEPTION_DE",
    "WOLFOS_EXCEPTION_UD",
    "WOLFOS_EXCEPTION_DF",
    "WOLFOS_EXCEPTION_GP",
    "WOLFOS_EXCEPTION_PF",
    "WOLFOS_PANIC",
)
BEGIN = re.compile(
    r"(?m)^WOLFOS_XHCI_BEGIN bdf=00:([0-9a-f]{2})\.([0-7]) vendor=(0x[0-9a-f]{4}) "
    r"device=(0x[0-9a-f]{4}) bar0=(0x[0-9a-f]+) bus_master_was_on=([01])\r?$"
)
CAPS = re.compile(
    r"(?m)^WOLFOS_XHCI_CAPS version=(0x[0-9a-f]{4}) caplength=(0x[0-9a-f]+) slots=([0-9]+) "
    r"interrupters=([0-9]+) ports=([0-9]+) erst_max=([0-9]+) scratchpad=([0-9]+) ac64=([01]) "
    r"context_bytes=([0-9]+) runtime=(0x[0-9a-f]+) doorbell=(0x[0-9a-f]+)\r?$"
)
PROTOCOLS = re.compile(
    r"(?m)^WOLFOS_XHCI_PROTOCOLS usb3=([0-9]+-[0-9]+|none) usb2=([0-9]+-[0-9]+|none) "
    r"legacy_support=([01]) bios_handoff=([01])\r?$"
)
RESET = re.compile(
    r"(?m)^WOLFOS_XHCI_RESET was_running=([01]) halted=1 reset=1 cnr=0 pagesize=([0-9]+) "
    r"max_slots_enabled=([0-9]+)\r?$"
)
COMMANDS_LINE = re.compile(
    r"(?m)^WOLFOS_XHCI_COMMANDS noop=([0-9]+) command_ring_entries=([0-9]+) "
    r"command_wraps=([0-9]+) event_ring_entries=([0-9]+) event_wraps=([0-9]+) "
    r"enabled_slot=([0-9]+) enable_slot_cc=([0-9]+) disable_slot_cc=([0-9]+) "
    r"not_enabled_slot=([0-9]+) not_enabled_cc=([0-9]+)\r?$"
)
PORT = re.compile(
    r"(?m)^WOLFOS_XHCI_PORT port=([0-9]+) protocol=usb([23]) speed=([a-z]+) "
    r"enabled_before=([01]) reset=([01]) event_port=([0-9]+) enabled_after=([01]) "
    r"link_after=([0-9]+)\r?$"
)
DEVICE = re.compile(
    r"(?m)^WOLFOS_XHCI_DEVICE port=(?P<port>[0-9]+) slot=(?P<slot>[0-9]+) "
    r"address=(?P<address>[0-9]+) slot_state=addressed ep0=running speed=(?P<speed>[a-z]+) "
    r"max_packet0=(?P<max_packet0>[0-9]+) usb=(?P<usb>0x[0-9a-f]{4}) "
    r"class=(?P<class>0x[0-9a-f]{2}) vendor=(?P<vendor>0x[0-9a-f]{4}) "
    r"product=(?P<product>0x[0-9a-f]{4}) release=(?P<release>0x[0-9a-f]{4}) "
    r"configurations=(?P<configurations>[0-9]+) config=(?P<config>[0-9]+) "
    r"interfaces=(?P<interfaces>[0-9]+) total=(?P<total>[0-9]+) "
    r"if_class=(?P<if_class>0x[0-9a-f]{2}) if_subclass=(?P<if_subclass>0x[0-9a-f]{2}) "
    r"if_protocol=(?P<if_protocol>0x[0-9a-f]{2}) hid=(?P<hid>[0-9]+) "
    r"endpoint=(?P<endpoint>0x[0-9a-f]{2}) type=(?P<type>[a-z]+) "
    r"ep_max_packet=(?P<ep_max_packet>[0-9]+) interval=(?P<interval>[0-9]+) "
    r"transfers=(?P<transfers>[0-9]+) disabled=1\r?$"
)
HID_WAIT = re.compile(
    r"(?m)^WOLFOS_XHCI_HID_WAIT port=([0-9]+) slot=([0-9]+) dci=([0-9]+)\r?$"
)
CONFIGURED = re.compile(
    r"(?m)^WOLFOS_XHCI_CONFIGURED port=(?P<port>[0-9]+) slot=(?P<slot>[0-9]+) "
    r"slot_state=configured context_entries=(?P<entries>[0-9]+) dci=(?P<dci>[0-9]+) "
    r"ep_state=running interval_field=(?P<interval>[0-9]+) "
    r"set_configuration=(?P<config>[0-9]+) requests=(?P<requests>[0-9]+)\r?$"
)
KEYBOARD = re.compile(
    r"(?m)^WOLFOS_XHCI_KEYBOARD port=(?P<port>[0-9]+) protocol=boot idle=0 "
    r"press_modifiers=(?P<modifiers>0x[0-9a-f]{2}) press_keys=(?P<keys>[0-9a-f,]+) "
    r"press_letters=(?P<letters>[a-z?]+) press_length=(?P<press_length>[0-9]+) "
    r"release_empty=(?P<release_empty>[01]) release_length=(?P<release_length>[0-9]+)\r?$"
)
HID_IDLE = re.compile(
    r"(?m)^WOLFOS_XHCI_HID_IDLE port=([0-9]+) idle_ms=([0-9]+) length=([0-9]+) "
    r"report=([0-9a-f]*)\r?$"
)
TYPE_WAIT = re.compile(
    r"(?m)^WOLFOS_XHCI_TYPE_WAIT port=([0-9]+) slot=([0-9]+) dci=([0-9]+) "
    r"vector=(0x[0-9a-f]+)\r?$"
)
TYPED = re.compile(
    r"(?m)^WOLFOS_XHCI_TYPED port=(?P<port>[0-9]+) reports=(?P<reports>[0-9]+) "
    r"rollovers=(?P<rollovers>[0-9]+) presses=(?P<presses>[0-9]+) "
    r"backspaces=(?P<backspaces>[0-9]+) unmapped=(?P<unmapped>[0-9]+) "
    r"ring_entries=(?P<ring_entries>[0-9]+) ring_trbs=(?P<ring_trbs>[0-9]+) "
    r"ring_wraps=(?P<ring_wraps>[0-9]+) text=(?P<text>[ -~]*) command=(?P<command>[a-z_]+)\r?$"
)
MSIX = re.compile(
    r"(?m)^WOLFOS_XHCI_MSIX port=(?P<port>[0-9]+) entry=(?P<entry>[0-9]+) "
    r"table_size=(?P<table_size>[0-9]+) vector=(?P<vector>0x[0-9a-f]+) dest=(?P<dest>[0-9]+) "
    r"reports=(?P<reports>[0-9]+) waits=(?P<waits>[0-9]+) exact=(?P<exact>[0-9]+) "
    r"interrupts=(?P<interrupts>[0-9]+) eoi=(?P<eoi>[0-9]+) spurious=(?P<spurious>[0-9]+) "
    r"ip_on_wake=(?P<ip_on_wake>[0-9]+) pending_after=(?P<pending_after>[01]) "
    r"lapic_idle=(?P<lapic_idle>[01]) imod=(?P<imod>[0-9]+) restored=(?P<restored>[01])\r?$"
)
REPORT_DESCRIPTOR = re.compile(
    r"(?m)^WOLFOS_XHCI_REPORT_DESCRIPTOR port=(?P<port>[0-9]+) length=(?P<length>[0-9]+) "
    r"fields=(?P<fields>[0-9]+) input_bits=(?P<input_bits>[0-9]+) "
    r"output_bits=(?P<output_bits>[0-9]+) collections=(?P<collections>[0-9]+) "
    r"report_ids=(?P<report_ids>[01]) kind=(?P<kind>boot_keyboard|pointer) "
    r"(?P<rest>(?:[a-z_]+=-?[0-9a-z]+ )*)bytes=(?P<bytes>[0-9a-f]+)\r?$"
)
OK = re.compile(
    r"(?m)^WOLFOS_XHCI_OK ports_connected=([0-9]+) events=([0-9]+) stopped=1 "
    r"registers_cleared=1 bus_master_left=0 frames_returned=1 unmapped=1\r?$"
)


def one(regex: re.Pattern, output: str, name: str):
    found = list(regex.finditer(output))
    if len(found) != 1:
        return None, f"want exactly one {name} line, found {len(found)}"
    return found[0], None


def check_evidence(output: str) -> str | None:
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    lines = {}
    for name, regex in (
        ("BEGIN", BEGIN), ("CAPS", CAPS), ("PROTOCOLS", PROTOCOLS), ("RESET", RESET),
        ("COMMANDS", COMMANDS_LINE), ("OK", OK),
    ):
        lines[name], problem = one(regex, output, name)
        if problem:
            return problem
    begin, caps, protocols = lines["BEGIN"], lines["CAPS"], lines["PROTOCOLS"]
    reset, commands, ok = lines["RESET"], lines["COMMANDS"], lines["OK"]
    if (begin.group(3), begin.group(4)) != ("0x1b36", "0x000d"):
        return "the function is not QEMU's xHCI controller (1b36:000d)"
    bar0 = int(begin.group(5), 16)
    if bar0 == 0 or bar0 % PAGE:
        return "BAR0 is not an assigned page-aligned address"
    want_caps = ("0x0100", "0x40", "64", "16", "8", "1", "0", "1", "32", "0x1000", "0x2000")
    if caps.groups() != want_caps:
        return f"capabilities {caps.groups()} differ from QEMU's model {want_caps}"
    if protocols.groups() != ("1-4", "5-8", "0", "0"):
        return f"protocol ranges {protocols.groups()}, want usb3=1-4 usb2=5-8 and no legacy support"
    if reset.group(2) != "4096":
        return f"page size {reset.group(2)}, want 4096"
    if reset.group(3) != "8":
        return f"MaxSlotsEn {reset.group(3)}, want 8"
    noop, cmd_entries, cmd_wraps, ev_entries, ev_wraps = (int(commands.group(i)) for i in range(1, 6))
    if noop != NOOPS or cmd_entries != COMMAND_ENTRIES or ev_entries != EVENT_ENTRIES:
        return "No-Op count or ring sizes differ from the proof's"
    # A ring of n entries holds n-1 commands per lap before its Link TRB.
    want_cmd_wraps = (COMMANDS - 1) // (COMMAND_ENTRIES - 1)
    if cmd_wraps != want_cmd_wraps:
        return f"command ring wrapped {cmd_wraps} times, want {want_cmd_wraps}"
    events = int(ok.group(2))
    want_events = COMMANDS + len(DEVICES)
    if events != want_events:
        return f"{events} events consumed, want {want_events}"
    if ev_wraps != events // EVENT_ENTRIES or ev_wraps < 1:
        return f"event ring wrapped {ev_wraps} times for {events} events"
    if commands.group(6) != "1":
        return f"Enable Slot gave slot {commands.group(6)}, want 1 after reset"
    if int(commands.group(7)) != CC_SUCCESS or int(commands.group(8)) != CC_SUCCESS:
        return "Enable Slot or Disable Slot did not succeed"
    if commands.group(9) != "2" or int(commands.group(10)) != CC_SLOT_NOT_ENABLED:
        return "Disable Slot for a never-enabled slot was not refused as Slot Not Enabled"
    ports = list(PORT.finditer(output))
    if len(ports) != len(DEVICES) or int(ok.group(1)) != len(DEVICES):
        return f"{len(ports)} PORT lines and ports_connected={ok.group(1)}, want {len(DEVICES)}"
    seen = []
    for port in ports:
        number = int(port.group(1))
        seen.append(number)
        # QEMU's usb-kbd and usb-tablet carry high-speed descriptors, so the
        # xHCI USB 2 ports attach them at high speed (CI run 48944697174).
        if port.group(2) != "2" or port.group(3) != "high":
            return f"port {number} reported as usb{port.group(2)} {port.group(3)}-speed"
        if port.group(4) != "0":
            return f"port {number} was enabled before its reset"
        if port.group(5) != "1" or int(port.group(6)) != number:
            return f"port {number} reset without its own Port Status Change event"
        if port.group(7) != "1" or port.group(8) != "0":
            return f"port {number} not enabled in U0 after reset"
    if tuple(seen) != EXPECTED_PORTS:
        return f"connected ports {seen}, want {list(EXPECTED_PORTS)}"
    devices = list(DEVICE.finditer(output))
    if len(devices) != len(DEVICES) or output.count("WOLFOS_XHCI_DEVICE") != len(DEVICES):
        return f"{len(devices)} well-formed DEVICE lines, want {len(DEVICES)}"
    addressed = []
    for found in devices:
        port = int(found["port"])
        addressed.append(port)
        want = EXPECTED_DEVICES.get(port)
        if want is None:
            return f"device addressed on unexpected port {port}"
        got = (found["slot"], found["address"], found["if_class"], found["if_subclass"],
               found["if_protocol"], found["interval"])
        if got != want:
            return f"port {port} slot/address/interface/interval {got}, want {want}"
        for field, value in EXPECTED_DESCRIPTOR.items():
            if found[field] != value:
                return f"port {port} {field}={found[field]}, want {value}"
    if tuple(addressed) != EXPECTED_PORTS:
        return f"devices addressed on ports {addressed}, want {list(EXPECTED_PORTS)}"
    problem = check_hid(output, begin, caps, devices, ok)
    if problem is not None:
        return problem
    order = [m.start() for m in (begin, caps, protocols, reset, commands, ports[0], ports[-1],
                                 devices[0], devices[-1], ok)]
    boot = output.find("WOLFOS_BOOT_OK")
    if order != sorted(order) or boot < order[-1]:
        return "lines out of order or WOLFOS_BOOT_OK missing after the proof"
    return None


def check_hid(output: str, begin, caps, devices, ok) -> str | None:
    """The HID lines: one wait line printed live, then per device its
    CONFIGURED line and its report line, between its DEVICE line and the
    next device's (or OK)."""
    wait, problem = one(HID_WAIT, output, "WOLFOS_XHCI_HID_WAIT")
    if problem:
        return problem
    if output.count("WOLFOS_XHCI_HID_WAIT") != 1:
        return "the keyboard wait line appears more than once"
    if wait.groups() != (str(KEYBOARD_PORT), "1", "3"):
        return f"keyboard wait line names {wait.groups()}"
    if not begin.start() < wait.start() < caps.start():
        return "the keyboard wait line was not printed live, before the summary"
    configured = list(CONFIGURED.finditer(output))
    if len(configured) != len(DEVICES) or output.count("WOLFOS_XHCI_CONFIGURED") != len(DEVICES):
        return f"{len(configured)} well-formed CONFIGURED lines, want {len(DEVICES)}"
    keyboard, problem = one(KEYBOARD, output, "WOLFOS_XHCI_KEYBOARD")
    if problem:
        return problem
    if output.count("WOLFOS_XHCI_KEYBOARD") != 1:
        return "more than one keyboard line"
    idle, problem = one(HID_IDLE, output, "WOLFOS_XHCI_HID_IDLE")
    if problem:
        return problem
    if output.count("WOLFOS_XHCI_HID_IDLE") != 1:
        return "more than one idle report line"
    descriptors = list(REPORT_DESCRIPTOR.finditer(output))
    if (len(descriptors) != len(DEVICES)
            or output.count("WOLFOS_XHCI_REPORT_DESCRIPTOR") != len(DEVICES)):
        return f"{len(descriptors)} well-formed REPORT_DESCRIPTOR lines, want {len(DEVICES)}"
    ends = [found.start() for found in devices[1:]] + [ok.start()]
    reports = {KEYBOARD_PORT: keyboard, TABLET_PORT: idle}
    for found, end in zip(devices, ends):
        port = int(found["port"])
        line = next((c for c in configured if int(c["port"]) == port), None)
        if line is None:
            return f"port {port} has no CONFIGURED line"
        got = (line["slot"], line["entries"], line["dci"], line["interval"], line["config"],
               line["requests"])
        if got != EXPECTED_CONFIGURED[port]:
            return (f"port {port} slot/entries/dci/interval/config/requests {got}, "
                    f"want {EXPECTED_CONFIGURED[port]}")
        report = reports[port]
        layout = next((d for d in descriptors if int(d["port"]) == port), None)
        if layout is None:
            return f"port {port} has no REPORT_DESCRIPTOR line"
        if not found.start() < line.start() < layout.start() < report.start() < end:
            return f"port {port} configuration, report descriptor or report out of order"
    if int(keyboard["port"]) != KEYBOARD_PORT:
        return f"keyboard line for port {keyboard['port']}"
    for field, value in EXPECTED_KEYBOARD.items():
        if keyboard[field] != value:
            return f"keyboard {field}={keyboard[field]}, want {value}"
    if int(idle.group(1)) != TABLET_PORT or idle.groups()[1:] != EXPECTED_IDLE:
        return f"tablet idle report {idle.groups()}, want port {TABLET_PORT} {EXPECTED_IDLE}"
    for layout in descriptors:
        problem = check_report_descriptor(layout, keyboard, idle)
        if problem:
            return problem
    keyboard_end = next(end for found, end in zip(devices, ends)
                        if int(found["port"]) == KEYBOARD_PORT)
    return check_typed(output, wait, keyboard, caps, keyboard_end)


def bits(report: bytes, offset: int, width: int, signed: bool = False) -> int:
    value = (int.from_bytes(report, "little") >> offset) & ((1 << width) - 1)
    if signed and value >> (width - 1):
        value -= 1 << width
    return value


def check_typed(output: str, wait, keyboard, caps, end) -> str | None:
    """The typed line: its wait line printed live after the key wait, and
    its result after the keyboard line, before the next device."""
    type_wait, problem = one(TYPE_WAIT, output, "WOLFOS_XHCI_TYPE_WAIT")
    if problem:
        return problem
    if output.count("WOLFOS_XHCI_TYPE_WAIT") != 1:
        return "the typing wait line appears more than once"
    if type_wait.groups() != (str(KEYBOARD_PORT), "1", "3", MSIX_VECTOR):
        return f"typing wait line names {type_wait.groups()}"
    if not wait.start() < type_wait.start() < caps.start():
        return "the typing wait line was not printed live, after the key wait"
    typed, problem = one(TYPED, output, "WOLFOS_XHCI_TYPED")
    if problem:
        return problem
    if output.count("WOLFOS_XHCI_TYPED") != 1:
        return "more than one typed line"
    if int(typed["port"]) != KEYBOARD_PORT or not keyboard.start() < typed.start() < end:
        return "typed line out of place"
    for field, value in EXPECTED_TYPED.items():
        if typed[field] != value:
            return f"typed {field}={typed[field]}, want {value}"
    reports = int(typed["reports"])
    if not int(typed["presses"]) <= reports <= TYPED_MAX_REPORTS:
        return f"{reports} keyboard reports for {typed['presses']} presses"
    trbs = int(typed["ring_trbs"])
    entries = int(typed["ring_entries"])
    if trbs != 2 + reports:
        return f"interrupt ring carried {trbs} TRBs, want {2 + reports}"
    if int(typed["ring_wraps"]) != (trbs - 1) // (entries - 1) or int(typed["ring_wraps"]) < 1:
        return f"interrupt ring wrapped {typed['ring_wraps']} times for {trbs} TRBs"
    return check_msix(output, typed, caps, end)


def check_msix(output: str, typed, caps, end) -> str | None:
    """Every report of the typed line came after its own MSI-X message on
    the BSP: one message per report, each acknowledged once, IMAN.IP
    already clear on wakeup (xHCI 4.17.5), nothing spurious, pending or in
    service afterwards, and the entry, MSI-X control, SVR and 8259 masks
    put back."""
    msix, problem = one(MSIX, output, "WOLFOS_XHCI_MSIX")
    if problem:
        return problem
    if output.count("WOLFOS_XHCI_MSIX") != 1:
        return "more than one MSI-X line"
    if not typed.start() < msix.start() < end:
        return "MSI-X line out of place"
    reports = typed["reports"]
    expected = {
        "port": str(KEYBOARD_PORT), "entry": "0", "table_size": caps.group(4),
        "vector": MSIX_VECTOR, "reports": reports, "waits": reports, "exact": reports,
        "interrupts": reports, "eoi": reports, "spurious": "0", "ip_on_wake": "0",
        "pending_after": "0", "lapic_idle": "1", "imod": "0", "restored": "1",
    }
    for field, value in expected.items():
        if msix[field] != value:
            return f"MSI-X {field}={msix[field]}, want {value}"
    return None


def check_report_descriptor(line, keyboard, idle) -> str | None:
    """One device's report descriptor line: the bytes as read, and the
    layout the kernel parsed from them, checked against the boot report
    for the keyboard and against the idle report for the tablet."""
    port = int(line["port"])
    length = int(line["length"])
    raw = line["bytes"]
    if not 0 < length <= REPORT_DESCRIPTOR_MAX or len(raw) != 2 * length:
        return f"port {port} report descriptor length {length} with {len(raw) // 2} bytes"
    if not raw.startswith(DESCRIPTOR_PREFIX[port]):
        return f"port {port} report descriptor starts {raw[:12]}"
    if line["report_ids"] != "0":
        return f"port {port} report descriptor uses report IDs"
    try:
        rest = dict(pair.split("=", 1) for pair in line["rest"].split())
    except ValueError:
        return f"port {port} report descriptor fields malformed"
    if port == KEYBOARD_PORT:
        want = {"modifiers_offset": "0", "keys_offset": "16", "key_slots": "6",
                "input_bytes": "8"}
        if line["kind"] != "boot_keyboard" or line["input_bits"] != "64":
            return f"keyboard layout {line['kind']} with {line['input_bits']} input bits"
        if set(rest) != set(want) | {"key_usage_max", "led_bits"}:
            return f"keyboard layout fields {sorted(rest)}"
        for field, value in want.items():
            if rest[field] != value:
                return f"keyboard layout {field}={rest[field]}, want {value}"
        if int(rest["key_usage_max"], 16) < 0x65 or int(rest["led_bits"]) < 5:
            return "keyboard layout covers too few keys or LEDs"
        if keyboard["press_length"] != rest["input_bytes"]:
            return "keyboard report length differs from its descriptor"
        return None
    if line["kind"] != "pointer":
        return f"tablet layout is {line['kind']}"
    fields = ("report_id absolute buttons buttons_offset x_offset x_bits x_min x_max y_offset "
              "y_bits y_max wheel wheel_offset wheel_bits idle_buttons idle_x idle_y "
              "idle_wheel").split()
    if list(rest) != fields:
        return f"tablet layout fields {list(rest)}"
    try:
        n = {k: int(v) for k, v in rest.items() if k != "wheel"}
    except ValueError:
        return "tablet layout values malformed"
    if (n["report_id"], n["absolute"], n["x_bits"], n["y_bits"], n["x_min"], n["x_max"],
            n["y_max"], rest["wheel"]) != (0, 1, 16, 16, 0, 0x7FFF, 0x7FFF, "relative"):
        return f"tablet layout {rest}"
    if n["buttons"] < 3:
        return f"tablet has {n['buttons']} buttons"
    report = bytes.fromhex(idle.group(4))
    if int(line["input_bits"]) != 8 * len(report):
        return f"tablet descriptor says {line['input_bits']} bits, its report has {len(report)} bytes"
    decoded = (
        bits(report, n["buttons_offset"], n["buttons"]),
        bits(report, n["x_offset"], n["x_bits"]),
        bits(report, n["y_offset"], n["y_bits"]),
        bits(report, n["wheel_offset"], n["wheel_bits"], signed=True),
    )
    if decoded != (n["idle_buttons"], n["idle_x"], n["idle_y"], n["idle_wheel"]):
        return f"kernel decoded the tablet report as {rest}, the report itself gives {decoded}"
    return None


def qemu_command(iso: Path, serial: Path, monitor: Path | None = None) -> list[str]:
    cmd = [
        "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2",
        "-vga", "std", "-cdrom", str(iso.resolve()), "-boot", "d",
        "-serial", f"file:{serial}", "-display", "none", "-no-reboot",
        "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        "-device", "qemu-xhci,id=xhci",
    ]
    for device, port in DEVICES:
        cmd += ["-device", f"{device},bus=xhci.0,port={port}"]
    if monitor is not None:
        cmd += ["-monitor", f"unix:{monitor},server,nowait"]
    return cmd


def wait_for_line(proc: subprocess.Popen, serial: Path, marker: bytes,
                  deadline: float) -> str | None:
    while time.monotonic() < deadline:
        if serial.exists() and marker in serial.read_bytes():
            return None
        if proc.poll() is not None:
            return f"QEMU exited before {marker.decode().strip()}"
        time.sleep(0.05)
    return f"{marker.decode().strip()} never appeared"


def press_key_when_waiting(proc: subprocess.Popen, serial: Path, monitor: Path,
                           deadline: float) -> str | None:
    """Wait for the kernel's keyboard wait line, press KEY once through
    QEMU's human monitor, then wait for the typing wait line and type
    TYPE_KEYS one by one. Every key reaches the guest only as USB HID
    reports from QEMU's usb-kbd."""
    problem = wait_for_line(proc, serial, b"WOLFOS_XHCI_HID_WAIT ", deadline)
    if problem:
        return problem
    while time.monotonic() < deadline:
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            sock.connect(str(monitor))
        except (FileNotFoundError, ConnectionRefusedError):
            sock.close()
            time.sleep(0.05)
            continue
        with sock:
            sock.settimeout(3)
            sock.sendall(f"sendkey {KEY}\n".encode("ascii"))
            time.sleep(0.5)
            problem = wait_for_line(proc, serial, b"WOLFOS_XHCI_TYPE_WAIT ", deadline)
            if problem:
                return problem
            for key in TYPE_KEYS:
                sock.sendall(f"sendkey {key}\n".encode("ascii"))
                time.sleep(TYPE_GAP_SECONDS)
        return None
    return "QEMU monitor never accepted a connection"


def run(iso: Path) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-xhci-") as tmp:
        serial = Path(tmp) / "serial.log"
        monitor = Path(tmp) / "monitor.sock"
        deadline = time.monotonic() + 90
        try:
            proc = subprocess.Popen(qemu_command(iso, serial, monitor), stdin=subprocess.DEVNULL,
                                    stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        except FileNotFoundError:
            print("FAIL: qemu-system-x86_64 missing")
            return False
        key_problem = press_key_when_waiting(proc, serial, monitor, deadline)
        try:
            _, stderr = proc.communicate(timeout=max(1.0, deadline - time.monotonic()))
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.communicate()
            print("FAIL: xHCI driver smoke timed out")
            if serial.exists():
                print(serial.read_text(errors="replace"))
            return False
        output = serial.read_text(errors="replace") if serial.exists() else ""
        print(output)
        problem = check_evidence(output)
        if problem is None and key_problem is not None:
            problem = key_problem
        if problem is None and proc.returncode != 33:
            problem = f"QEMU exit {proc.returncode}, expected 33"
        if problem is not None:
            print(f"FAIL: {problem}")
            print(stderr.decode(errors="replace"))
            return False
        print(
            "PASS: native xHCI driver reset QEMU's controller, ran its command and event rings "
            "through three and one wraps, enabled and disabled a slot, had a never-enabled slot "
            "refused, reset both connected USB 2 ports with a Port Status Change event each, "
            "addressed the keyboard and the tablet and read their device and configuration "
            "descriptors over endpoint 0, configured both, read the pressed key and its "
            "release from the keyboard, decoded a typed line with a corrected typo into the "
            "console's line editor as the help command, read an idle report from the tablet "
            "and decoded it through its own report descriptor, and stopped the "
            "controller with its pointers cleared"
        )
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: xhci_smoke.py ISO")
        return 2
    return 0 if run(Path(sys.argv[1])) else 1


if __name__ == "__main__":
    sys.exit(main())
