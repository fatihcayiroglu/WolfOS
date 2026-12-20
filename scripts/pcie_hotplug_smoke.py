#!/usr/bin/env python3
"""QEMU proof of the native PCI Express slot service (ADR-0302) and its
driver-ownership gates (ADR-0310 for power-off, ADR-0314 for power-on).

The machine has q35's ACPI bridge hot-plug off, so its DSDT `_OSC`
grants native hot-plug and the kernel commits it (ADR-0301). Two root
ports have slots: 00:10.0 with an EDU at boot (`boot0`), 00:11.0 empty.
The kernel's proof flavor holds a stand-in ownership claim on the boot
EDU in its resource ledger, as a bound driver would. Below the empty
slot it holds a stand-in DMA domain claim for function 02:00.0, as a
driver would still hold one for a card that a surprise removal took
(ADR-0314). QEMU cannot pull a powered card without warning, so the
surprise removal itself is covered by host tests only.

0. QMP `device_add` puts an EDU (`hp0`) into the empty slot. QEMU
   announces it with Presence Detect Changed and an attention-button
   press. When the five-second window ends the kernel must refuse to
   power the slot on, because the ledger still holds 02:00.0, and turn
   the blinking power indicator off. The stand-in owner then releases
   its claim. QEMU 8.2.2 detaches the devices of a populated slot whose
   power and indicator the guest has just turned both off
   (`pcie_cap_slot_write_config`), so it removes `hp0` by itself; on
   real hardware the card would stay in. The kernel must prove the
   removal, and QMP `query-pci` must no longer list `hp0`.
1. QMP `device_add` puts a two-function card into the empty slot:
   function 1 (`hp0f1`) and then function 0 (`hp0`, multi-function).
   The kernel must wait out the window, power the slot, and read
   function 0's ID. It must then size both functions' BARs, place them
   apart in the window the root port forwards, turn memory decode on,
   and read each EDU's identification register (0x010000ed) through
   them (ADR-0311, ADR-0315). QMP `query-pci` must report the same BAR
   address and size for each.
2. QMP `device_del hp0` presses the button again. The kernel must wait
   out the window, find the EDU unowned and unable to master the bus,
   and power the slot off. It must then prove the removal once QEMU has
   detached the device.
3. QMP `device_del boot0`. When the window ends the kernel must refuse
   the power-off because the ledger holds the EDU. QMP `query-pci` must
   still list `boot0` after the refusal. The proof's stand-in owner then
   releases its claim.
4. QMP `device_del boot0` again. Now the kernel must power the slot off
   and prove the removal.

QEMU's DEVICE_DELETED must name `hp0` twice and `hp0f1` and `boot0`
once each, and `query-pci`, asked
while the kernel is still servicing its slots, must list neither at the
end.

This is emulator evidence only. It says nothing about any physical
hot-plug controller.
"""
from __future__ import annotations

import json
import pathlib
import re
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time

EDU_ID = "0x11e81234"
ADD_SLOT = "00:11.0"
OWNED_SLOT = "00:10.0"
OSC_NATIVE = (
    "WOLFOS_ACPI_OSC bridge=\\_SB_.PCI0 seg=0 buses=0-255 query=1 support=0x11 requested=0x11"
    " status=0x1 granted=0x11 native_hotplug=1 commit_status=0x0 commit_granted=0x11 committed=1"
)
SLOTS = {"00:10.0": ("1", "1", "On", "1"), "00:11.0": ("2", "2", "Off", "1"), "00:12.0": ("3", "3", "Off", "0")}
# ADR-0317: 00:12.0 has no power controller (QEMU's power_controller_present=off),
# so its card is configured once it settles and released, never powered.
SURPRISE_SLOT = "00:12.0"
SURPRISE_ORDER = ["InsertRequested", "Added", "RemoveRequested", "ReadyForRemoval"]
SETTLE_MS = 1000
EVENT = re.compile(
    r"^WOLFOS_PCIE_HOTPLUG bdf=([0-9a-f:.]+) event=([\w:]+)(?: id=(0x[0-9a-f]+))?(?: released=([01]))? t_ms=(\d+)$"
)
SLOT = re.compile(
    r"^WOLFOS_PCIE_HOTPLUG_SLOT bdf=([0-9a-f:.]+) secondary=(\d+) subordinate=(\d+) state=(On|Off) owner_claim=([01])$"
)
HOLDER = "WOLFOS_PCIE_HOTPLUG bdf=00:10.0 holder=01:00.0 quiesced_peer=0"
STALE_HOLDER = "WOLFOS_PCIE_HOTPLUG bdf=00:11.0 holder=02:00.0 quiesced_peer=0"
RESOURCES = re.compile(
    r"^WOLFOS_PCIE_RESOURCES bdf=(0[23]:00\.[01]) bar=0 base=(0x[0-9a-f]+) size=0x100000"
    r" host_aperture=(0x[0-9a-f]+)-(0x[0-9a-f]+) decode=mem master=0 reg0=0x010000ed$"
)
# ADR-0313: QEMU 8.2.2's q35 _OSC keeps its dwords in Local0, so no Name of
# PCI0's scope is copied into its evaluation.
OSC_NAMES = "WOLFOS_ACPI_OSC_NAMES bridge=\\_SB_.PCI0 count=0"
# ADR-0316: every SSDT is walked with the DSDT before any bridge is used.
OSC_SSDTS = "WOLFOS_ACPI_OSC_SSDTS walked=1"
# QEMU q35 has no SSDT of its own. The proof adds one with `-acpitable`
# declaring a second host bridge, PCI1, for buses 0xf0-0xff with no _OSC.
# The kernel must walk it, find PCI1, and refuse it, while PCI0's grant
# for the slots' buses stands (ADR-0316).
OSC_TABLE = "WOLFOS_ACPI_OSC_TABLE status=read revision=1 bridges=2"
OSC_SSDT_BRIDGE = "WOLFOS_ACPI_OSC bridge=\\_SB_.PCI1 refused=NoOsc native_hotplug=0 committed=0"
APERTURES = re.compile(r"^WOLFOS_ACPI_HOST_APERTURES bridge=\\_SB_\.PCI0 count=(\d+)((?: (?:mem|io)=0x[0-9a-f]+-0x[0-9a-f]+)*)$")
WINDOWS = re.compile(r"^WOLFOS_PCIE_WINDOWS bdf=(00:1[012]\.0) memory=(\w+) prefetch=(\w+) io=(\w+)$")
EDU_BAR_SIZE = 0x100000
# ADR-0318: the boot inventory reads every function's capabilities and
# clears nothing; the three root ports are PCI Express with AER, and each
# hot-added function's capabilities are reported after it is configured.
INVENTORY = re.compile(
    r"^WOLFOS_PCI_INVENTORY functions=(\d+) express=(\d+) extended_read=(\d+) links_degraded=0"
    r" aer_reporting=(\d+) aer_errors=\d+ devsta_errors=\d+ fatal=0 malformed=0 cleared=0$"
)
CAPS = re.compile(r"^WOLFOS_PCI_CAPS bdf=([0-9a-f]{2}:[0-9a-f]{2}\.\d) caps=(\S+)(.*)$")
# ADR-0320: every BAR given to a hot-added function is claimed for it in
# the address map, refused to anyone else while held, and given back only
# once the slot service has proved the card gone. hp2 stays in its slot,
# so its BAR stays claimed.
ADDRESS = [
    "WOLFOS_PCIE_ADDRESS bdf=03:00.0 event=Claimed claims=1 overlap_refused=1 live=1",
    "WOLFOS_PCIE_ADDRESS bdf=02:00.0 event=Claimed claims=2 overlap_refused=1 live=3",
    "WOLFOS_PCIE_ADDRESS bdf=02:00.0 event=Released claims=2 live=1",
    "WOLFOS_PCIE_ADDRESS done claimed=3 released=2 live=1 held_by_cards=1",
]
# ADR-0319: with no IOMMU, every function is mapped unclaimed and nothing
# is permitted.
ISOLATION_ENTRY = re.compile(
    r"^WOLFOS_DMA_ISOLATION bdf=0000:[0-9a-f]{2}:[0-9a-f]{2}\.[0-7] claim=unclaimed unit=0x0 group_complete=0"
    r" members=0 unit_verified=0 translating=0 ir=0 evidence=000000 first_missing=remapping_table_valid permits=0$"
)
ISOLATION_MAP = re.compile(
    r"^WOLFOS_DMA_ISOLATION_MAP backend=unavailable source=ecam segments=1 functions=(\d+) named=0 catch_all=0 unclaimed=(\d+)"
    r" refused=0 group_complete=0 unit_unverified=0 translating=0 ir=0 attached=0 permits=0 dma=0$"
)
ISOLATION_LINES = 24
# ADR-0321: segment 0 walked through ECAM finds exactly what legacy access
# finds, with the same identities; the three root ports are its bridges and
# every bus they forward is inside the MCFG region. q35 has one segment,
# so no function is left for the other-segment admission pass.
SEGMENT = re.compile(
    r"^WOLFOS_PCI_SEGMENT segment=0 buses=256 functions=(\d+) endpoints=(\d+) bridges=3 bridges_outside=0"
    r" retrying=0 unreadable=0 other_headers=0$"
)
SEGMENTS = re.compile(
    r"^WOLFOS_PCI_SEGMENTS segments=1 functions=(\d+) segment0_ecam=(\d+) segment0_legacy=(\d+) mismatched=0"
    r" beyond_admission=0 readonly=1$"
)
SEGMENT_ADMISSION = ("WOLFOS_DRIVER_ADMISSION_SEGMENTS status=ok functions=0 admitted=0 refused=0 command_changed=0"
                     " command_unreadable=0 native_binding=0")
FUNCTIONS = ["WOLFOS_PCIE_RESOURCES bdf=03:00.0 functions=1", "WOLFOS_PCIE_RESOURCES bdf=02:00.0 functions=2"]
# The second insert is one card with two functions (ADR-0315): QEMU raises
# the slot event when function 0 goes in, after function 1.
CARD = {"02:00.0": "hp0", "02:00.1": "hp0f1", "03:00.0": "hp2"}
# Each function with address space is matched against the trusted registry
# (ADR-0315). The registry holds no signed driver, so none is selected and
# nothing is bound.
DRIVER = re.compile(
    r"^WOLFOS_PCIE_DRIVER bdf=(0[23]:00\.[01]) vendor=0x1234 device=0x11e8 class=0x[0-9a-f]{6}"
    r" selection=NoTrustedDriver bound=0$"
)
DONE = re.compile(
    r"^WOLFOS_PCIE_HOTPLUG done slots=(\d+) added=(\d+) removed=(\d+) cycled=([01]) owner_cycles=(\d+)"
    r" released=(\d+) held=([01]) clock=([01]) t_ms=(\d+) slot_written=(\d+)$"
)
FAULTS = {"AddFailed", "RemoveRefused:Busy", "InsertRefused:Busy", "Surprise", "InsertAbandoned", "Cancelled",
          "PoweredOff"}
ADD_ORDER = ["InsertRequested", "InsertRefused:Owned", "OwnerReleased", "Removed",
             "InsertRequested", "Added", "RemoveRequested", "Removed"]
OWNED_ORDER = ["RemoveRequested", "RemoveRefused:Owned", "OwnerReleased", "RemoveRequested", "Removed"]
WINDOW_MS = 5000
DEVICES = [
    "-global", "ICH9-LPC.acpi-pci-hotplug-with-bridge-support=off",
    "-device", "pcie-root-port,id=rp0,chassis=1,slot=1,addr=0x10",
    "-device", "edu,bus=rp0,addr=0,id=boot0",
    "-device", "pcie-root-port,id=rp1,chassis=2,slot=2,addr=0x11,mem-reserve=2M",
    "-device", "pcie-root-port,id=rp2,chassis=3,slot=3,addr=0x12,mem-reserve=2M,power_controller_present=off",
]


def _pkg(body: bytes) -> bytes:
    length = len(body) + 2
    assert length < 0x1000
    return bytes([0x40 | (length & 0x0F), length >> 4]) + body

def eisa_id(text: str) -> int:
    c = [ord(ch) - 0x40 for ch in text[:3]]
    value = (c[0] << 26) | (c[1] << 21) | (c[2] << 16) | int(text[3:], 16)
    return struct.unpack("<I", struct.pack(">I", value))[0]

def host_bridge_ssdt(name: str, first_bus: int, last_bus: int) -> bytes:
    """An SSDT declaring one PCI Express host bridge under \\_SB with a _HID
    and a _CRS holding only its bus range, and no _OSC (ADR-0316)."""
    word_bus = bytes([0x88, 0x0D, 0x00, 0x02, 0x0C, 0x00]) + struct.pack(
        "<5H", 0, first_bus, last_bus, 0, last_bus - first_bus + 1)
    template = word_bus + bytes([0x79, 0x00])
    crs = b"\x08_CRS" + b"\x11" + _pkg(bytes([0x0A, len(template)]) + template)
    hid = b"\x08_HID" + b"\x0C" + struct.pack("<I", eisa_id("PNP0A08"))
    device = b"\x5B\x82" + _pkg(name.encode() + hid + crs)
    body = b"\x10" + _pkg(b"\\_SB_" + device)
    header = bytearray(b"SSDT" + struct.pack("<I", 36 + len(body)) + bytes([2, 0]) + b"WOLFOS" + b"HOTPLUG " +
                       struct.pack("<I", 1) + b"WOLF" + struct.pack("<I", 1))
    table = bytearray(header + body)
    table[9] = (-sum(table)) & 0xFF
    return bytes(table)


def device_regions(pci: list, qdev_id: str) -> list | None:
    """The regions QMP query-pci reports for a device, or None."""
    def walk(devices: list) -> list | None:
        for device in devices:
            if device.get("qdev_id") == qdev_id:
                return device.get("regions", [])
            found = walk(device.get("pci_bridge", {}).get("devices", []))
            if found is not None:
                return found
        return None
    for bus in pci:
        found = walk(bus.get("devices", []))
        if found is not None:
            return found
    return None


def device_listed(pci: list, qdev_id: str) -> bool:
    """Whether QMP query-pci still lists a device with this id."""
    def walk(devices: list) -> bool:
        for device in devices:
            if device.get("qdev_id") == qdev_id:
                return True
            bridge = device.get("pci_bridge", {})
            if walk(bridge.get("devices", [])):
                return True
        return False
    return any(walk(bus.get("devices", [])) for bus in pci)


def validate(output: str, events: list[dict], code: int, listed: dict | None = None) -> list[str]:
    """Every check that failed, by name; empty when the proof holds.
    `listed` holds what query-pci said: whether boot0 was still listed
    after the refusal, and whether boot0 or hp0 was listed at the end."""
    listed = listed or {}
    lines = [line.strip() for line in output.splitlines()]
    failed = []
    if "WOLFOS_BOOT_OK" not in output:
        failed.append("boot")
    if OSC_NATIVE not in lines:
        failed.append("osc_committed")
    slots = {m.group(1): m.groups()[1:] for m in map(SLOT.match, lines) if m}
    if slots != SLOTS:
        failed.append(f"slots={slots}")
    if "WOLFOS_PCIE_HOTPLUG ready slots=3" not in lines:
        failed.append("ready")
    unparsed = [line for line in lines if line.startswith("WOLFOS_PCIE_HOTPLUG bdf=")
                and not EVENT.match(line) and line not in (HOLDER, STALE_HOLDER)]
    if unparsed or any(line.startswith(("WOLFOS_PCIE_HOTPLUG_ERROR", "WOLFOS_PCIE_HOTPLUG refused")) for line in lines):
        failed.append(f"unexpected={unparsed}")
    if lines.count(HOLDER) != 1:
        failed.append("holder")
    if lines.count(STALE_HOLDER) != 1:
        failed.append("stale_holder")
    seen = [m.groups() for m in map(EVENT.match, lines) if m]
    if any(event in FAULTS or event.startswith("Stopped") for _, event, _, _, _ in seen):
        failed.append(f"fault_events={seen}")
    if any(bdf not in (ADD_SLOT, OWNED_SLOT, SURPRISE_SLOT) for bdf, _, _, _, _ in seen):
        failed.append("other_slot_touched")
    for slot, expected in ((ADD_SLOT, ADD_ORDER), (OWNED_SLOT, OWNED_ORDER), (SURPRISE_SLOT, SURPRISE_ORDER)):
        on_slot = [(event, ident, released, int(t)) for bdf, event, ident, released, t in seen if bdf == slot]
        order = [event for event, _, _, _ in on_slot]
        if order != expected:
            failed.append(f"order {slot}={order}")
            continue
        times = [t for _, _, _, t in on_slot]
        if slot == ADD_SLOT:
            if on_slot[2][2] != "1":
                failed.append("stale_released")
            if on_slot[5][1] != EDU_ID:
                failed.append("added_id")
            if any(times[end] - times[start] < WINDOW_MS for start, end in ((0, 1), (4, 5), (6, 7))):
                failed.append("add_slot_windows")
        elif slot == SURPRISE_SLOT:
            if on_slot[1][1] != EDU_ID:
                failed.append("surprise_added_id")
            if times[1] - times[0] < SETTLE_MS or times[3] - times[2] < WINDOW_MS:
                failed.append("surprise_slot_windows")
        else:
            if on_slot[2][2] != "1":
                failed.append("owner_released")
            if times[1] - times[0] < WINDOW_MS or times[4] - times[3] < WINDOW_MS:
                failed.append("owned_slot_windows")
    done = [m.groups() for m in map(DONE.match, lines) if m]
    if len(done) != 1:
        failed.append("done")
    else:
        counts, written = done[0][:8], done[0][9]
        if counts != ("3", "2", "3", "1", "2", "1", "0", "1") or int(written) == 0:
            failed.append(f"done={done[0]}")
    # QEMU waits for the guest to power a slot off before it detaches a
    # card, which a slot without a power controller cannot do: hp2 stays.
    for device, times in (("hp0", 2), ("hp0f1", 1), ("boot0", 1), ("hp2", 0)):
        deleted = [e for e in events
                   if e.get("event") == "DEVICE_DELETED" and e.get("data", {}).get("device") == device]
        if len(deleted) != times:
            failed.append(f"device_deleted_{device}")
    if [line for line in lines if line.startswith("WOLFOS_ACPI_OSC_NAMES ")] != [OSC_NAMES]:
        failed.append("osc_names")
    ssdts = [line for line in lines if line.startswith("WOLFOS_ACPI_OSC_SSDTS ")]
    if ssdts != [OSC_SSDTS]:
        failed.append(f"osc_ssdts={ssdts}")
    if [line for line in lines if line.startswith("WOLFOS_ACPI_OSC_TABLE ")] != [OSC_TABLE]:
        failed.append("osc_table")
    if lines.count(OSC_SSDT_BRIDGE) != 1:
        failed.append("osc_ssdt_bridge")
    apertures = [m.groups() for m in map(APERTURES.match, lines) if m]
    declared = set()
    if len(apertures) != 1:
        failed.append(f"host_apertures={apertures}")
    else:
        declared = {tuple(item.split("=")) for item in apertures[0][1].split()}
        if int(apertures[0][0]) != len(declared) or not any(kind == "mem" for kind, _ in declared):
            failed.append("host_aperture_count")
    windows = {m.group(1): m.groups()[1:] for m in map(WINDOWS.match, lines) if m}
    if set(windows) != {"00:10.0", "00:11.0", "00:12.0"} or any(
        memory != "inside" or prefetch not in ("inside", "closed") or io not in ("inside", "closed")
        for memory, prefetch, io in windows.values()
    ):
        failed.append(f"windows={windows}")
    resources = [m.groups() for m in map(RESOURCES.match, lines) if m]
    if (sorted(function for function, *_ in resources) != sorted(CARD)
            or [line for line in lines if line in FUNCTIONS] != FUNCTIONS
            or any(line.startswith("WOLFOS_PCIE_RESOURCES") and not RESOURCES.match(line) and line not in FUNCTIONS
                   for line in lines)):
        failed.append(f"resources={resources}")
    else:
        bases = {}
        for function, *values in resources:
            base, low, high = (int(value, 16) for value in values)
            bases[function] = base
            if base % EDU_BAR_SIZE != 0:
                failed.append(f"resources_alignment_{function}")
            if not (low <= base and base + EDU_BAR_SIZE - 1 <= high) or ("mem", f"{low:#x}-{high:#x}") not in declared:
                failed.append(f"resources_host_aperture_{function}")
            if listed.get(f"{CARD[function]}_bar0") != [base, EDU_BAR_SIZE]:
                failed.append(f"query_pci_bar0_{function}={listed.get(CARD[function] + '_bar0')}")
        if abs(bases["02:00.0"] - bases["02:00.1"]) < EDU_BAR_SIZE:
            failed.append("resources_overlap")
    if [line for line in lines if line.startswith("WOLFOS_PCIE_ADDRESS")] != ADDRESS:
        failed.append("address_map")
    else:
        claimed = [lines.index(line) for line in ADDRESS[:3]]
        functions = [lines.index(line) if line in lines else -1 for line in FUNCTIONS]
        removals = [i for i, line in enumerate(lines) if line.startswith(f"WOLFOS_PCIE_HOTPLUG bdf={ADD_SLOT} event=Removed")]
        # Each card's claims are reported before its resources, and the
        # release just before the Removed event that proved it gone.
        if not (removals and -1 not in functions
                and claimed[0] < functions[0] < claimed[1] < functions[1]
                and claimed[2] + 1 == removals[-1]):
            failed.append("address_map_order")
    maps = [m.groups() for m in map(ISOLATION_MAP.match, lines) if m]
    entries = [line for line in lines if line.startswith("WOLFOS_DMA_ISOLATION ")]
    if (len(maps) != 1 or maps[0][0] != maps[0][1] or int(maps[0][0]) < 6
            or len(entries) != min(int(maps[0][0]), ISOLATION_LINES)
            or not all(ISOLATION_ENTRY.match(line) for line in entries)
            or any(line.startswith("WOLFOS_DMA_ISOLATION_") and not ISOLATION_MAP.match(line) for line in lines)):
        failed.append(f"isolation_map={maps}")
    segment = [m.groups() for m in map(SEGMENT.match, lines) if m]
    segments = [m.groups() for m in map(SEGMENTS.match, lines) if m]
    if (len(segment) != 1 or len(segments) != 1 or len(set(segments[0])) != 1
            or segment[0][0] != segments[0][0] or int(segment[0][1]) + 3 != int(segment[0][0])
            or (maps and maps[0][0] != segments[0][0])
            or lines.count(SEGMENT_ADMISSION) != 1
            or any(line.startswith(("WOLFOS_PCI_SEGMENT ", "WOLFOS_PCI_SEGMENTS"))
                   and not (SEGMENT.match(line) or SEGMENTS.match(line)) for line in lines)
            or any(line.startswith("WOLFOS_PCI_SEGMENT_MISMATCH") for line in lines)):
        failed.append(f"segments={segment}{segments}")
    drivers = [m.group(1) for m in map(DRIVER.match, lines) if m]
    if sorted(drivers) != sorted(CARD) or any(line.startswith("WOLFOS_PCIE_DRIVER") and not DRIVER.match(line) for line in lines):
        failed.append(f"drivers={drivers}")
    inventory = [m.groups() for m in map(INVENTORY.match, lines) if m]
    if (len(inventory) != 1 or any(line.startswith("WOLFOS_PCI_INVENTORY") and not INVENTORY.match(line) for line in lines)
            or any(int(value) < 3 for value in inventory[0][1:])):
        failed.append(f"inventory={inventory}")
    caps = {}
    for match in map(CAPS.match, lines):
        if match:
            caps.setdefault(match.group(1), []).append(match.group(2) + match.group(3))
    for port in ("00:10.0", "00:11.0", "00:12.0"):
        if not any(" type=root_port " in f" {line} "
                   and "aer" in (re.search(r" ext=([a-z0-9,]+)", line) or re.match("()", "")).group(1).split(",")
                   for line in caps.get(port, [])):
            failed.append(f"caps_{port}")
    for function in CARD:
        if not caps.get(function):
            failed.append(f"caps_{function}")
    if any(line.startswith("WOLFOS_PCI_CAPS") and " refused=" in line for line in lines):
        failed.append("caps_refused")
    rest = {key: value for key, value in listed.items() if not key.endswith("_bar0")}
    expected_listed = {"hp0_after_refusal": False, "boot0_after_refusal": True, "boot0_at_end": False,
                       "hp0_at_end": False, "hp0f1_at_end": False, "hp2_at_end": True}
    if rest != expected_listed:
        failed.append(f"query_pci={rest}")
    if code != 33:
        failed.append(f"exit={code}")
    return failed


class Qmp:
    def __init__(self, path: pathlib.Path, deadline: float):
        while True:
            try:
                self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                self.sock.connect(str(path))
                break
            except (FileNotFoundError, ConnectionRefusedError):
                self.sock.close()
                if time.monotonic() > deadline:
                    raise TimeoutError("QMP socket never appeared")
                time.sleep(0.05)
        self.sock.settimeout(5)
        self.stream = self.sock.makefile("rwb")
        self.events: list[dict] = []
        json.loads(self.stream.readline())
        self.execute("qmp_capabilities")

    def execute(self, command: str, arguments: dict | None = None) -> dict:
        message = {"execute": command}
        if arguments:
            message["arguments"] = arguments
        self.stream.write(json.dumps(message).encode() + b"\n")
        self.stream.flush()
        while True:
            reply = json.loads(self.stream.readline())
            if "event" in reply:
                self.events.append(reply)
                continue
            if "error" in reply:
                raise RuntimeError(f"QMP {command}: {reply['error']}")
            return reply

    def drain(self, deadline: float) -> None:
        """Collect events until QEMU closes the socket or the deadline."""
        self.sock.settimeout(max(1.0, deadline - time.monotonic()))
        try:
            while line := self.stream.readline():
                reply = json.loads(line)
                if "event" in reply:
                    self.events.append(reply)
        except (OSError, socket.timeout, ValueError):
            pass


def wait_for(log: pathlib.Path, text: str | tuple, deadline: float, times: int = 1) -> bool:
    """Whether `text` (or, for a tuple, a refusal line starting with its
    second item, or its first item) appears `times` times by `deadline`."""
    while time.monotonic() < deadline:
        if not log.exists():
            time.sleep(0.1)
            continue
        seen = log.read_text(errors="replace")
        if isinstance(text, tuple):
            done, prefix = text
            if done in seen or any(line.startswith(prefix) and " refused=" in line for line in seen.splitlines()):
                return True
        elif seen.count(text) >= times:
            return True
        time.sleep(0.1)
    return False


def delete_again(qmp: Qmp, qdev_id: str, deadline: float) -> None:
    """device_del once QEMU no longer counts an earlier request for the
    same device as in progress (it lets one expire after five seconds)."""
    while True:
        try:
            qmp.execute("device_del", {"id": qdev_id})
            return
        except RuntimeError as error:
            if "already in the process of unplug" not in str(error) or time.monotonic() > deadline:
                raise
            time.sleep(0.5)


def drive(qmp: Qmp, log: pathlib.Path, deadline: float, listed: dict) -> str | None:
    """Run the five steps; the first one that did not happen, if any."""
    if not wait_for(log, "WOLFOS_PCIE_HOTPLUG ready slots=", deadline):
        return "the kernel never reported its slots ready"
    qmp.execute("device_add", {"driver": "edu", "bus": "rp2", "id": "hp2"})
    if not wait_for(log, "WOLFOS_PCIE_RESOURCES bdf=03:00.0 functions=", deadline):
        return "the card in the slot without a power controller was never configured"
    regions = device_regions(qmp.execute("query-pci")["return"], "hp2") or []
    listed["hp2_bar0"] = next(([r.get("address"), r.get("size")] for r in regions if r.get("bar") == 0), None)
    qmp.execute("device_del", {"id": "hp2"})
    if not wait_for(log, f"bdf={SURPRISE_SLOT} event=ReadyForRemoval", deadline):
        return "the card in the slot without a power controller was never released"
    qmp.execute("device_add", {"driver": "edu", "bus": "rp1", "id": "hp0"})
    if not wait_for(log, f"bdf={ADD_SLOT} event=OwnerReleased", deadline):
        return "the insert under a held bus range was never refused and released"
    if not wait_for(log, f"bdf={ADD_SLOT} event=Removed", deadline):
        return "the refused EDU was never proven removed"
    listed["hp0_after_refusal"] = device_listed(qmp.execute("query-pci")["return"], "hp0")
    qmp.execute("device_add", {"driver": "edu", "bus": "rp1", "addr": "0.1", "id": "hp0f1"})
    qmp.execute("device_add", {"driver": "edu", "bus": "rp1", "addr": "0.0", "multifunction": "on", "id": "hp0"})
    if not wait_for(log, f"bdf={ADD_SLOT} event=Added", deadline):
        return "the hot-added card was never reported"
    if not wait_for(log, ("WOLFOS_PCIE_RESOURCES bdf=02:00.0 functions=", "WOLFOS_PCIE_RESOURCES bdf=02:00."), deadline):
        return "the hot-added card's resources were never reported"
    pci = qmp.execute("query-pci")["return"]
    for qdev_id in CARD.values():
        regions = device_regions(pci, qdev_id) or []
        listed[f"{qdev_id}_bar0"] = next(([r.get("address"), r.get("size")] for r in regions if r.get("bar") == 0), None)
    qmp.execute("device_del", {"id": "hp0"})
    if not wait_for(log, f"bdf={ADD_SLOT} event=Removed", deadline, times=2):
        return "the hot-added EDU was never removed"
    qmp.execute("device_del", {"id": "boot0"})
    if not wait_for(log, f"bdf={OWNED_SLOT} event=OwnerReleased", deadline):
        return "the owned EDU's removal was never refused and released"
    listed["boot0_after_refusal"] = device_listed(qmp.execute("query-pci")["return"], "boot0")
    delete_again(qmp, "boot0", deadline)
    if not wait_for(log, f"bdf={OWNED_SLOT} event=Removed", deadline):
        return "the released EDU was never removed"
    pci = qmp.execute("query-pci")["return"]
    listed["boot0_at_end"] = device_listed(pci, "boot0")
    listed["hp0_at_end"] = device_listed(pci, "hp0")
    listed["hp0f1_at_end"] = device_listed(pci, "hp0f1")
    listed["hp2_at_end"] = device_listed(pci, "hp2")
    return None


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: pcie_hotplug_smoke.py path/to/wolfos-pcie-hotplug.iso")
        return 2
    iso = pathlib.Path(sys.argv[1]).resolve()
    if not iso.is_file():
        print(f"ERROR: ISO not found: {iso}")
        return 2
    if shutil.which("qemu-system-x86_64") is None:
        print("FAIL: qemu-system-x86_64 missing")
        return 2
    with tempfile.TemporaryDirectory(prefix="wolfos-pcie-hotplug-") as tmp:
        log = pathlib.Path(tmp) / "serial.log"
        qmp_path = pathlib.Path(tmp) / "qmp.sock"
        ssdt = pathlib.Path(tmp) / "pci1-ssdt.aml"
        ssdt.write_bytes(host_bridge_ssdt("PCI1", 0xF0, 0xFF))
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-vga", "std", *DEVICES,
            "-cdrom", str(iso), "-boot", "d", "-serial", f"file:{log}", "-display", "none",
            "-no-reboot", "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "-qmp", f"unix:{qmp_path},server=on,wait=on", "-acpitable", f"file={ssdt}",
        ]
        process = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        deadline = time.monotonic() + 150
        problem = None
        qmp = None
        listed: dict = {}
        try:
            qmp = Qmp(qmp_path, deadline)
            problem = drive(qmp, log, deadline, listed)
            qmp.drain(deadline)
            _, stderr = process.communicate(timeout=max(1.0, deadline - time.monotonic()))
        except (TimeoutError, socket.timeout, subprocess.TimeoutExpired, RuntimeError, OSError) as error:
            problem = f"{problem or ''} {error}".strip()
            process.kill()
            _, stderr = process.communicate()
        output = log.read_text(errors="replace") if log.exists() else ""
        print(output)
        events = qmp.events if qmp else []
        for event in events:
            print(f"QMP {json.dumps(event, sort_keys=True)}")
        print(f"QUERY_PCI {json.dumps(listed, sort_keys=True)}")
        failed = validate(output, events, process.returncode, listed)
        if problem:
            failed.insert(0, problem)
        if failed:
            print(stderr.decode(errors="replace"))
            print(f"FAIL: {failed}")
            return 1
    print("PASS: under the committed _OSC grant the kernel serviced q35's native slots: a hot-added EDU"
          " was powered on and identified after the five-second cancel window, given its BAR inside the port's window"
          " (QEMU reports the same address) and read through it, and powered off after the window,"
          " with removal proven once QEMU detached it; a removal request for an EDU the kernel's resource"
          " ledger held was refused after the window with QEMU still listing it, and once the claim was"
          " released a second request powered the slot off and proved the removal"
          " (QEMU only; no physical hot-plug hardware).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
