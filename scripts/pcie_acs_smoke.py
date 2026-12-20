#!/usr/bin/env python3
"""Boot the smoke ISO on q35 with two PCIe root ports and check the
read-only port report (ADR-0130).

QEMU 8.2.2 (hw/pci/pcie.c pcie_acs_init/pcie_acs_reset, saved under
refs/qemu-v8.2.2/) gives a root port an ACS capability with SV, TB,
RR, CR, UF and DT supported and every control cleared at reset; the
`disable-acs=on` port has no ACS capability at all. WolfOS never
enables ACS, so the honest result is that both ports fail the
group-audit hop check: one for controls that are off, one for having
no ACS. This proves the ECAM read path and the policy inputs against
QEMU's emulation, not isolation on any physical machine.

One EDU device sits behind each of the first two ports (ADR-0132), and
the kernel's own configuration reader runs the group audit's path check
for each: the first must refuse for exactly the missing controls, the
second for having no ACS. Neither may be called isolating, and nothing
is authorized for DMA.

A third root port (ACS, like the first) holds a virtio-rng-pci device.
Modern virtio on a PCIe root port gets a PCI Express endpoint
capability (hw/virtio/virtio-pci.c, saved under refs/qemu-v8.2.2/),
and QEMU never sets Phantom Functions, so the kernel must read its
Device Control as `phantom=disabled`. The EDUs are conventional PCI
and must read as `phantom=conventional` (ADR-0137).

Each boot also reports every bridge's slot evidence and what the
removal check (ADR-0196) decides for device 0 on its secondary bus
(ADR-0239). The check is fail-closed: without proof that the kernel owns
native hot-plug (which nothing in WolfOS can give yet) it never answers
`Removed`, and every line says `hotplug_grant=0`.

QEMU 8.2.2 gives its root port a hot-plug capable slot (`rp_realize`
calls `pcie_cap_slot_init`) and, at its default 16 GT/s, a port that
reports Data Link Layer Link Active (`pcie_cap_fill_slot_lnk`). Presence
Detect State and Link Active are set for a device present at machine
creation only in `pcie_cap_slot_plug_cb`. q35's default ACPI PCI hotplug
(ich9.c `use_acpi_hotplug_bridge`) makes the ICH9 LPC the handler of
every cold-plugged root port's bus, so `acpi_pcihp_device_plug_cb` takes
the plug and both bits stay clear. On the first, default machine every
slot therefore looks empty with its link down while its device answers:
the case that makes an empty-looking slot no proof of removal. A second
machine turns ACPI bridge hotplug off, so the root port's own handler
sets both bits: its EDU port must read `Occupied` with the link up, and
its empty port `Empty` with the link down, which the check must still
call `Unprovable`. Nothing writes Slot Control or Slot Status.
"""
from __future__ import annotations
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile

from qemu_iommu_smoke import validate_ecam_probe, validate_mcfg_ownership

ACS_REQUIRED = 0x01 | 0x04 | 0x08 | 0x10
PORT_WITH_ACS = re.compile(
    r"WOLFOS_PCIE_PORT bdf=00:(10|12)\.0 buses=(\d+)-(\d+) role=RootPort"
    r" acs_cap=0x([0-9a-f]{4}) acs_ctrl=0x([0-9a-f]{4}) missing=0x([0-9a-f]{4}) readonly=1"
)
PORT_WITHOUT_ACS = re.compile(
    r"WOLFOS_PCIE_PORT bdf=00:11\.0 buses=(\d+)-(\d+) role=RootPort acs=NoAcs readonly=1"
)
SUMMARY = "WOLFOS_PCIE_PORTS bridges=3 reported=3 acs_written=0"
PATHS = "WOLFOS_PCIE_PATHS endpoints=3 reported=3 isolating=0 windows_complete=1 dma=0"


def _buses_ok(match: re.Match[str], first: int = 1) -> bool:
    secondary, subordinate = int(match.group(first)), int(match.group(first + 1))
    return 1 <= secondary <= subordinate <= 255


def _with_acs(ports: list[str]) -> dict[str, re.Match[str]]:
    """Ports with ACS by device number, or {} if one repeats."""
    found: dict[str, re.Match[str]] = {}
    for match in map(PORT_WITH_ACS.fullmatch, ports):
        if match:
            if match.group(1) in found:
                return {}
            found[match.group(1)] = match
    return found


def validate_ports(output: str) -> bool:
    lines = output.splitlines()
    ports = [line for line in lines if line.startswith("WOLFOS_PCIE_PORT ")]
    if len(ports) != 3 or lines.count(SUMMARY) != 1:
        return False
    if any(line.startswith("WOLFOS_PCIE_PORT_ERROR") or
           (line.startswith("WOLFOS_PCIE_PORTS ") and line != SUMMARY) for line in lines):
        return False
    with_acs = _with_acs(ports)
    without_acs = [m for m in map(PORT_WITHOUT_ACS.fullmatch, ports) if m]
    if set(with_acs) != {"10", "12"} or len(without_acs) != 1:
        return False
    secondaries = {int(port.group(2)) for port in with_acs.values()} | {int(without_acs[0].group(1))}
    if len(secondaries) != 3 or not _buses_ok(without_acs[0]):
        return False
    for port in with_acs.values():
        capability, control, missing = (int(port.group(i), 16) for i in (4, 5, 6))
        # Supported but not enabled: exactly the required set is
        # missing, and the reported value agrees with capability and
        # control.
        if not (_buses_ok(port, 2)
                and capability & ACS_REQUIRED == ACS_REQUIRED and control == 0
                and missing == ACS_REQUIRED & ~(capability & control) == ACS_REQUIRED):
            return False
    return True


def validate_paths(output: str) -> bool:
    """Each endpoint, on its port's secondary bus, is refused by the
    path check for the reason its own port gives, with the Phantom
    Functions state its kind has, and nothing else is reported."""
    lines = output.splitlines()
    ports = [line for line in lines if line.startswith("WOLFOS_PCIE_PORT ")]
    with_acs = _with_acs(ports)
    without_acs = [m for m in map(PORT_WITHOUT_ACS.fullmatch, ports) if m]
    if set(with_acs) != {"10", "12"} or len(without_acs) != 1:
        return False
    missing = f"reason=AcsControlsMissing missing=0x{ACS_REQUIRED:04x} dma=0"
    expected = {
        f"WOLFOS_PCIE_PATH bdf={int(with_acs['10'].group(2)):02x}:00.0 phantom=conventional"
        f" result=refused {missing}",
        f"WOLFOS_PCIE_PATH bdf={int(without_acs[0].group(1)):02x}:00.0 phantom=conventional"
        " result=refused reason=NoAcs dma=0",
        f"WOLFOS_PCIE_PATH bdf={int(with_acs['12'].group(2)):02x}:00.0 phantom=disabled"
        f" result=refused {missing}",
    }
    paths = [line for line in lines if line.startswith("WOLFOS_PCIE_PATH ")]
    summaries = [line for line in lines if line.startswith("WOLFOS_PCIE_PATHS ")]
    return (len(paths) == 3 and set(paths) == expected and summaries == [PATHS]
            and not any(line.startswith("WOLFOS_PCIE_PATH_ERROR") for line in lines))


SLOT = re.compile(
    r"WOLFOS_PCIE_SLOT bdf=00:(1[0-2])\.0 secondary=(\d+) presence=(\w+) hot_plug=([01])"
    r" link=(\w+) hotplug_grant=([01]) removal=(\w+) slot_written=0"
)


def validate_slots(output: str, expected: dict[str, tuple[str, str, str, str, str]]) -> bool:
    """One slot line per bridge, by device number: its presence and the
    removal check's answer as expected, on the secondary bus its port
    line reports, and a summary that counts the removed functions."""
    lines = output.splitlines()
    ports = {}
    for line in lines:
        match = re.fullmatch(r"WOLFOS_PCIE_PORT bdf=00:(1[0-2])\.0 buses=(\d+)-(\d+) .*", line)
        if match:
            if match.group(1) in ports:
                return False
            ports[match.group(1)] = int(match.group(2))
    slots = [line for line in lines if line.startswith("WOLFOS_PCIE_SLOT ")]
    found = {}
    for match in map(SLOT.fullmatch, slots):
        if not match or match.group(1) in found:
            return False
        found[match.group(1)] = (int(match.group(2)), match.groups()[2:])
    if set(found) != set(expected) or set(ports) != set(expected):
        return False
    for device, fields in expected.items():
        secondary, got = found[device]
        if not 1 <= secondary == ports[device] or got != fields:
            return False
    if len({secondary for secondary, _ in found.values()}) != len(found):
        return False
    removed = sum(fields[4] == "Removed" for fields in expected.values())
    summary = (f"WOLFOS_PCIE_SLOTS bridges={len(expected)} reported={len(expected)}"
               f" removed={removed} slot_written=0")
    return ([line for line in lines if line.startswith("WOLFOS_PCIE_SLOTS ")] == [summary]
            and not any(line.startswith("WOLFOS_PCIE_SLOT_ERROR") for line in lines))


OSC_TABLE = "WOLFOS_ACPI_OSC_TABLE status=read revision=1 bridges=1"
OSC_PREFIX = ("WOLFOS_ACPI_OSC bridge=\\_SB_.PCI0 seg=0 buses=0-255 query=1 support=0x11"
              " requested=0x11")
# QEMU 8.2.2's q35 `_OSC` (`build_q35_osc_method`) grants everything asked
# but native hot-plug while ACPI bridge hot-plug is on, and sets the
# capabilities-masked bit; then nothing is committed. With it off, the
# query offers both controls and the commit (no query flag) grants both
# with no status bit (ADR-0301).
OSC_ACPI_HOTPLUG = OSC_PREFIX + " status=0x11 granted=0x10 native_hotplug=0 committed=0"
OSC_NATIVE = (OSC_PREFIX + " status=0x1 granted=0x11 native_hotplug=1"
              " commit_status=0x0 commit_granted=0x11 committed=1")


def validate_osc(output: str, expected: str) -> bool:
    """The DSDT was read, its one host bridge was found, and its `_OSC`
    query, and commit where the query offered native hot-plug, answered
    as expected."""
    lines = output.splitlines()
    tables = [line for line in lines if line.startswith("WOLFOS_ACPI_OSC_TABLE ")]
    bridges = [line for line in lines if line.startswith("WOLFOS_ACPI_OSC ")]
    return tables == [OSC_TABLE] and bridges == [expected]



# Both existing q35 fixtures expose only segment zero. This checks that
# the new inventory was actually reached, without claiming positive ECAM
# discovery on a nonzero segment.
NO_NONZERO_SEGMENTS = (
    "WOLFOS_PCI_SEGMENT_INVENTORY status=none scope=conventional regions=0"
    " completed=0 probes=0 functions=0 logged=0 readonly=1 dma_authorized=0"
)
NO_NONZERO_ISOLATION = (
    "WOLFOS_DMA_SEGMENT_ISOLATION_MAP backend=unavailable status=none"
    " inventory_status=none scope=conventional regions=0 completed=0 observed=0"
    " classified=0 omitted=0 named=0 catch_all=0 unclaimed=0 refused=0"
    " group_complete=0 unit_unverified=0 translating=0 ir=0 attached=0 permits=0 dma=0"
)


def validate_single_segment_inventory(output: str) -> bool:
    lines = [line for line in output.splitlines()
             if line.startswith(("WOLFOS_PCI_SEGMENT_INVENTORY ",
                                 "WOLFOS_PCI_SEGMENT_FUNCTION ",
                                 "WOLFOS_PCI_SEGMENT_SCAN_STOP ",
                                 "WOLFOS_DMA_SEGMENT_ISOLATION ",
                                 "WOLFOS_DMA_SEGMENT_ISOLATION_MAP ",
                                 "WOLFOS_DMA_SEGMENT_ISOLATION_ERROR "))]
    return lines == [NO_NONZERO_SEGMENTS, NO_NONZERO_ISOLATION]

# (presence, hot_plug, link, hotplug_grant, removal) per root port.
# The first machine: every port holds a device, but q35's ACPI bridge
# hotplug leaves each slot looking empty with its link down, and its
# firmware keeps hot-plug, so there is no grant.
FULL_SLOTS = {"10": ("Empty", "1", "Inactive", "0", "FunctionAnswers"),
              "11": ("Empty", "1", "Inactive", "0", "FunctionAnswers"),
              "12": ("Empty", "1", "Inactive", "0", "FunctionAnswers")}
# The second machine: native slot handling, an EDU behind 00:10.0 and
# nothing behind 00:11.0.
EMPTY_SLOT_DEVICES = [
    "-global", "ICH9-LPC.acpi-pci-hotplug-with-bridge-support=off",
    "-device", "pcie-root-port,id=rp0,chassis=1,slot=1,addr=0x10",
    "-device", "edu,bus=rp0,addr=0",
    "-device", "pcie-root-port,id=rp1,chassis=2,slot=2,addr=0x11",
]
# The committed `_OSC` grants native hot-plug for PCI0's buses, every
# register agrees that 00:11.0 is empty, and its bus's function is proven
# removed; the occupied slot's device answers.
EMPTY_SLOTS = {"10": ("Occupied", "1", "Active", "1", "FunctionAnswers"),
               "11": ("Empty", "1", "Inactive", "1", "Removed")}


def boot(iso: pathlib.Path, devices: list[str], tmp: str, name: str) -> tuple[str, int] | None:
    """Boot one machine; its serial output and exit code, or None on a
    timeout (after printing what it wrote)."""
    log = pathlib.Path(tmp) / f"{name}.log"
    cmd = [
        "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-vga", "std",
        *devices,
        "-cdrom", str(iso), "-boot", "d",
        "-serial", f"file:{log}", "-display", "none", "-no-reboot",
        "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
    ]
    try:
        run = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=45, check=False)
    except subprocess.TimeoutExpired:
        print(f"FAIL: QEMU ({name}) did not reach smoke-exit in 45 seconds")
        if log.exists():
            print(log.read_text(errors="replace"))
        return None
    output = log.read_text(errors="replace") if log.exists() else ""
    print(output)
    if run.returncode != 33:
        print(run.stderr.decode(errors="replace"))
    return output, run.returncode


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: pcie_acs_smoke.py path/to/wolfos-smoke.iso")
        return 2
    iso = pathlib.Path(sys.argv[1]).resolve()
    if not iso.is_file():
        print(f"ERROR: ISO not found: {iso}")
        return 2
    if shutil.which("qemu-system-x86_64") is None:
        print("FAIL: qemu-system-x86_64 missing")
        return 2
    with tempfile.TemporaryDirectory(prefix="wolfos-pcie-acs-") as tmp:
        devices = [
            "-device", "pcie-root-port,id=rp0,chassis=1,slot=1,addr=0x10",
            "-device", "pcie-root-port,id=rp1,chassis=2,slot=2,addr=0x11,disable-acs=on",
            "-device", "edu,bus=rp0,addr=0",
            "-device", "edu,bus=rp1,addr=0",
            "-device", "pcie-root-port,id=rp2,chassis=3,slot=3,addr=0x12",
            "-device", "virtio-rng-pci,bus=rp2,addr=0",
        ]
        first = boot(iso, devices, tmp, "serial")
        if first is None:
            return 1
        output, code = first
        checks = {
            "boot": "WOLFOS_BOOT_OK" in output,
            "ecam_probe": validate_ecam_probe(output),
            "mcfg_ownership": validate_mcfg_ownership(output, 0),
            "segment_inventory": validate_single_segment_inventory(output),
            "ports": validate_ports(output),
            "paths": validate_paths(output),
            "slots": validate_slots(output, FULL_SLOTS),
            "osc": validate_osc(output, OSC_ACPI_HOTPLUG),
            "exit": code == 33,
        }
        second = boot(iso, EMPTY_SLOT_DEVICES, tmp, "empty-slot")
        if second is None:
            return 1
        output, code = second
        checks.update({
            "empty_slot_boot": "WOLFOS_BOOT_OK" in output,
            "empty_slot": validate_slots(output, EMPTY_SLOTS),
            "empty_slot_osc": validate_osc(output, OSC_NATIVE),
            "empty_slot_segment_inventory": validate_single_segment_inventory(output),
            "empty_slot_exit": code == 33,
        })
        failed = [name for name, ok in checks.items() if not ok]
        if failed:
            print(f"FAIL: {failed}")
            return 1
        print("PASS: ECAM port report matches QEMU's root-port ACS emulation (no ACS written);"
              " the kernel path check refuses every bridged endpoint for its port's reason,"
              " and reads phantom functions disabled on the PCI Express endpoint;"
              " under q35's ACPI bridge hotplug every slot looks empty with its link down while"
              " its device answers, the DSDT's _OSC withholds native hot-plug and nothing is"
              " committed or granted; on a second machine with native slots the _OSC commit"
              " grants native hot-plug, the EDU slot reads Occupied with its link up, and the"
              " empty slot, link down, proves its bus's function removed (no slot register"
              " written)")
        return 0


if __name__ == "__main__":
    sys.exit(main())
