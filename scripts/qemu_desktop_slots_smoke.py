#!/usr/bin/env python3
"""QEMU acceptance for WolfDeviceManager (ADR-0470).

Three machines run the normal ISO at once. In the first the firmware gives
the kernel its hot-plug slots: a disk's controller is reset, switched off and
loses its slot's power, a network card is put in and taken out with the
button, and what the machine needs is refused. In the second the firmware
keeps the slots: a card that appears is noticed and no slot is written to.
In the third a card comes to a slot without a power controller and is let go.
QEMU's ports only: this proves nothing about physical slots.
"""
import argparse
import pathlib
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

from qemu_desktop_screens_smoke import KEYS, READY, Guest

NATIVE = ["-global", "ICH9-LPC.acpi-pci-hotplug-with-bridge-support=off"]


def port(name, chassis, addr, more=""):
    return f"pcie-root-port,id={name},chassis={chassis},slot={chassis},addr={addr}{more}"


def present(guest, name):
    """Whether QEMU still lists the device."""
    def names(devices):
        for device in devices:
            yield device["qdev_id"]
            yield from names(device.get("pci_bridge", {}).get("devices", ()))
    return any(name in names(bus["devices"]) for bus in guest.qmp.run("query-pci"))


def command(guest, line, *wanted):
    start = guest.mark()
    # On the Turkish Q layout the colon is the dot with Shift.
    for c in line:
        guest.press(*(("shift", "slash") if c == ":" else ("slash",) if c == "." else (KEYS.get(c, c),)))
    guest.press("ret")
    for pattern in wanted:
        guest.wait(pattern, start, 30)
    guest.wait("WOLFOS_DESKTOP_COMMAND name=devices", start)
    return start


def native(guest):
    for bus, device in (("01", "10"), ("02", "11")):
        guest.wait(rf"WOLFOS_HOTPLUG_SLOT port=00:{device}\.0 buses={bus}-{bus} on={int(bus == '01')}")
    before = guest.mark()
    for refused in ("stop 00:00.0", "reset 00:01.0", "stop 05:00.0"):
        command(guest, f"devices {refused}")
    if "WOLFOS_PCI_FUNCTION_STOPPED" in guest.text[before:] or "WOLFOS_PCI_FUNCTION_RESET" in guest.text[before:]:
        raise ValueError("a device the machine needs was switched off")
    command(guest, "devices reset 01:00.0", r"WOLFOS_PCI_FUNCTION_STOPPED at=01:00\.0 ",
            r"WOLFOS_PCI_FUNCTION_RESET at=01:00\.0 kind=function_level bars_restored=1 bus_master=0")
    start = command(guest, "devices stop 01:00.0", r"WOLFOS_PCI_FUNCTION_STOPPED at=01:00\.0 .* bus_master=0")
    guest.wait(r"WOLFOS_HOTPLUG port=00:10\.0 report=(Removed|PoweredOff)", start)
    guest.wait(r"WOLFOS_PCI_FUNCTION_REMOVED at=01:00\.0 .* in_use=0", start)
    if present(guest, "disk0"):
        raise ValueError("QEMU still has the disk")
    start = guest.mark()
    guest.qmp.run("device_add", driver="e1000e", bus="rp1", id="card")
    guest.wait(r"WOLFOS_HOTPLUG port=00:11\.0 report=Added", start)
    guest.wait(r"WOLFOS_PCI_FUNCTION_ADDED at=02:00\.0 vendor=8086 device=10d3 ", start)
    start = guest.mark()
    guest.qmp.run("device_del", id="card")
    guest.wait(r"WOLFOS_HOTPLUG port=00:11\.0 report=RemoveRequested", start)
    guest.wait(r"WOLFOS_PCI_FUNCTION_REMOVED at=02:00\.0 .* in_use=0", start)
    if present(guest, "card"):
        raise ValueError("QEMU still has the card")
    return "a disk was reset, switched off and let go; a card came and went"


def kept(guest):
    start = guest.mark()
    guest.qmp.run("device_add", driver="e1000e", bus="rp0", id="card")
    guest.wait(r"WOLFOS_PCI_FUNCTION_ADDED at=01:00\.0 vendor=8086 device=10d3 ", start)
    command(guest, "devices stop 01:00.0", r"WOLFOS_PCI_FUNCTION_STOPPED at=01:00\.0 .* bus_master=0")
    if "WOLFOS_HOTPLUG" in guest.text or not present(guest, "card"):
        raise ValueError("a slot of the firmware's was touched")
    return "a card in a slot of the firmware's was noticed, and the slot left alone"


def surprise(guest):
    guest.wait(r"WOLFOS_HOTPLUG_SLOT port=00:10\.0 ")
    start = guest.mark()
    guest.qmp.run("device_add", driver="edu", bus="rp0", id="card")
    guest.wait(r"WOLFOS_HOTPLUG port=00:10\.0 report=Added", start)
    guest.wait(r"WOLFOS_PCI_FUNCTION_ADDED at=01:00\.0 vendor=1234 device=11e8 ", start)
    start = guest.mark()
    guest.qmp.run("device_del", id="card")
    guest.wait(r"WOLFOS_HOTPLUG port=00:10\.0 report=ReadyForRemoval", start)
    # QEMU does not pull it: nobody turned the power off.
    if not present(guest, "card") or "WOLFOS_PCI_FUNCTION_REMOVED" in guest.text:
        raise ValueError("the card is gone")
    return "a card without a power controller came, and was let go"


def machine(iso, folder, name, devices, more, steps):
    work = folder / name
    work.mkdir()
    guest = Guest(iso, ["VGA,id=one", *devices], work, more=more)
    try:
        guest.wait(READY, seconds=240)
        guest.wait("WOLFOS_PCI_WATCHED ")
        said = steps(guest)
        start = guest.mark()
        guest.type("halt")
        guest.wait("WOLFOS_DESKTOP_HALT", start)
        if "WOLFOS_DESKTOP_ERROR" in guest.text:
            raise ValueError("the desktop said an error")
        return f"PASS: {said}"
    except Exception:
        print(f"{name}:\n{guest.text[-4000:]}")
        raise
    finally:
        guest.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("iso", type=pathlib.Path)
    iso = parser.parse_args().iso
    machines = [
        ("native", [port("rp0", 1, "0x10"), "nvme,serial=wolf,bus=rp0,id=disk0", port("rp1", 2, "0x11")], NATIVE, native),
        ("kept", [port("rp0", 1, "0x10")], [], kept),
        ("surprise", [port("rp0", 1, "0x10", ",power_controller_present=off")], NATIVE, surprise),
    ]
    with tempfile.TemporaryDirectory() as folder, ThreadPoolExecutor(max_workers=2) as pool:
        for line in pool.map(lambda one: machine(iso, pathlib.Path(folder), *one), machines):
            print(line, flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
