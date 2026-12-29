#!/usr/bin/env python3
"""A USB Bluetooth controller and the Low Energy host (ADR-0430).

The kernel meets `usbredir_bluetooth_device.py`, a controller with a sensor,
a keyboard, a device that breaks the protocol and a crowd of beacons on its
air. It scans; reads the sensor's services, battery and name; is refused by
the keyboard, whose link it cannot encrypt; leaves the one that breaks the
rules; gives up a connection nobody answers; and loses the controller under
a live link, gets it back and scans again. The host then checks every
command and question that reached the controller.

All of it runs on translated addresses, behind Intel VT-d and AMD-Vi, with
the probes of ADR-0395 and ADR-0399 at the end.
"""
from pathlib import Path
import re
import socket
import struct
import sys
import tempfile

import amdvi_driver_proof as amdvi
import usbredir_bluetooth_device as air
import vtd_driver_proof as vtd
from usb_audio_iommu_smoke import MACHINES
from usb_audio_smoke import drive, side_by_side
from xhci_smoke import FORBIDDEN

FRAMES, REVOKED = 34, 33
# Read-only, write-only and read-write frames.
ACCESS = (21, 5, 8)
DRIVER = re.compile(
    r"(?m)^WOLFOS_BLUETOOTH_IOMMU_DRIVER_OK controller_was_enabled=[01] mapped=(\d+) read_only=(\d+) "
    r"write_only=(\d+) read_write=(\d+) faults_during_io=0\r?$"
)
DETACH = re.compile(r"WOLFOS_BLUETOOTH stage=detach port=\d+")
ATTACH = re.compile(r"WOLFOS_BLUETOOTH stage=attach port=\d+")
FOUND_MAX = 16


def address(raw):
    return ":".join(f"{byte:02x}" for byte in reversed(raw))


def found(raw, rssi, connectable, keys, name):
    return f'WOLFOS_BLUETOOTH_FOUND address={address(raw)} random=1 rssi={rssi} connectable={connectable} input={keys} name="{name}"'


SAID = [
    f"WOLFOS_BLUETOOTH_CONTROLLER address={address(air.ADDRESS)} hci=12 manufacturer=65535 "
    f"acl_length={air.ACL_LENGTH} acl_packets={air.ACL_PACKETS}",
    found(air.SENSOR, -40, 1, 0, air.SENSOR_NAME),
    found(air.KEYBOARD, -52, 1, 1, "Wolf Keyboard"),
    found(air.LIAR, -70, 1, 0, "Wolf Liar"),
    # The escape sequence and the line break cannot reach the terminal.
    found(air.NOISE, 127, 1, 0, "?[2J??WOLFOS_SPOOF"),
    *(found(bytes([n, 0, 0, 0, 0, 0xC1]), -52, 0, 0, "") for n in range(FOUND_MAX - 4)),
    f'WOLFOS_BLUETOOTH_READ address={address(air.SENSOR)} services=1800,180f battery={air.BATTERY} name="{air.SENSOR_NAME}"',
    f"WOLFOS_BLUETOOTH_KEYBOARD address={address(air.KEYBOARD)} services=1800,180f,1812 needs_pairing=1 used=0",
    DETACH,
    ATTACH,
    f"WOLFOS_BLUETOOTH_OK found={FOUND_MAX} overlooked={air.DEVICES - FOUND_MAX} refused_peer=services_out_of_order cancelled=1 "
    f"unplugged=1 replugged=1 found_again={FOUND_MAX} purged=1",
]


def check_output(output):
    for marker in (*FORBIDDEN, "WOLFOS_XHCI_ERROR", "\x1b[2J"):
        if marker in output:
            return f"forbidden marker {marker!r}"
    said = [row.rstrip("\r") for row in output.splitlines()
            if row.startswith("WOLFOS_BLUETOOTH") and not row.startswith(("WOLFOS_BLUETOOTH_IOMMU", "WOLFOS_BLUETOOTH_AMDVI"))]
    for row, want in zip(said, SAID):
        if not (want.fullmatch(row) if isinstance(want, re.Pattern) else want == row):
            return f"said {row!r}, want {want!r}"
    if len(said) != len(SAID):
        return f"{len(said)} lines, want {len(SAID)}"
    return None


SETUP = [
    (air.RESET, b""), (air.VERSION, b""), (air.FEATURES, b""), (air.BD_ADDR, b""),
    (air.EVENT_MASK, struct.pack("<Q", 1 << 4 | 1 << 7 | 1 << 15 | 1 << 61)),
    (air.LE_EVENT_MASK, struct.pack("<Q", 1 << 0 | 1 << 1 | 1 << 7 | 1 << 8)),
    (air.LE_BUFFERS, b""), (air.BUFFERS, b""), (air.LE_ADDRESS, None), (air.SCAN_PARAMETERS, bytes([1, 0x60, 0, 0x30, 0, 1, 0])),
    (air.SCAN, b"\1\1"), (air.SCAN, b"\0\0"),
]
LEAVE = (air.DISCONNECT, struct.pack("<HB", air.HANDLE, 0x13))


def connect(to):
    return (air.CONNECT, struct.pack("<HHBB6sBHHHHHH", 0x60, 0x30, 0, 1, to, 1, 24, 40, 0, 400, 0, 0))


COMMANDS = [
    SETUP + [connect(air.SENSOR), LEAVE, connect(air.KEYBOARD), LEAVE, connect(air.LIAR), LEAVE,
             connect(bytes([1, 0, 0, 0, 0, 0xC0])), (air.CANCEL_CONNECT, b""), connect(air.SENSOR)],
    SETUP,
]


def services(*starts):
    return [struct.pack("<BHHH", 0x10, start, 0xFFFF, 0x2800) for start in starts]


def read(uuid):
    return struct.pack("<BHHH", 8, 1, 0xFFFF, uuid)


MTU = struct.pack("<BH", 2, 128)
BATTERY = [MTU, *services(1, 6, 10), read(0x2A19)]
ASKED = [
    [*BATTERY, read(0x2A00), MTU, *services(1, 6, 10, 41), read(0x2A4A), MTU, *services(1), *BATTERY],
    [],
]


def check_controller(controller):
    """What the controller was told and the devices were asked, exactly."""
    own = []
    if len(controller.commands) != len(COMMANDS):
        return f"plugged in {len(controller.commands)} times"
    for got, want in zip(controller.commands, COMMANDS):
        for i, ((opcode, body), (expected, value)) in enumerate(zip(got, want)):
            if opcode != expected or value is not None and body != value:
                return f"command {i} is {opcode:#06x} {body.hex()}, want {expected:#06x} {value and value.hex()}"
        if len(got) != len(want):
            return f"{len(got)} commands, want {len(want)}"
        own.append(dict(got)[air.LE_ADDRESS])
    # Non-resolvable private addresses, never the controller's own.
    if any(a[5] >> 6 for a in own) or own[0] == own[1] or air.ADDRESS in own:
        return f"on air as {[address(a) for a in own]}"
    return None if controller.asked == ASKED else f"asked {[[q.hex() for q in asked] for asked in controller.asked]}"


def check_driver(line):
    want = (FRAMES, *ACCESS)
    return None if tuple(map(int, line.groups())) == want else f"mapped frames {line.groups()}, want {want}"


DRIVER_PROOF = amdvi.Driver("BLUETOOTH", "xhci", FRAMES, REVOKED, DRIVER, check_driver)


def check_vtd(output):
    problem = vtd.check_evidence(DRIVER_PROOF, output)
    if problem:
        return problem
    # The whole session ran on the translated addresses.
    begin, ok = output.index("WOLFOS_BLUETOOTH_IOMMU_BEGIN"), output.find("WOLFOS_BLUETOOTH_OK ")
    return None if begin < ok < DRIVER.search(output).start() else "VT-d evidence out of order"


def check_amdvi(output):
    return amdvi.check_evidence(DRIVER_PROOF, output)


CHECKS = {"vtd": check_vtd, "amdvi": check_amdvi}


def run(iso: Path, backend: str) -> str:
    with tempfile.TemporaryDirectory(prefix="wolfos-bluetooth-") as tmp:
        root = Path(tmp)
        control = root / "qmp.sock"
        listener = socket.socket(socket.AF_UNIX)
        listener.bind(str(root / "usb.sock"))
        listener.listen(1)
        controller = air.Controller(listener)
        controller.start()
        text = drive(
            ["qemu-system-x86_64", "-M", "q35", "-m", "512M", *MACHINES[backend],
             "-cpu", "qemu64,+rdrand,+rdseed,enforce", "-vga", "std", "-nic", "none",
             "-cdrom", str(iso.resolve()), "-boot", "d", "-serial", "stdio", "-monitor", "none", "-display", "none",
             "-no-reboot", "-qmp", f"unix:{control},server=on,wait=off",
             "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04", "-device", "qemu-xhci,id=xhci",
             "-chardev", f"socket,id=usb,path={root / 'usb.sock'}",
             "-device", "usb-redir,chardev=usb,bus=xhci.0,port=1,id=bluetooth"],
            control, {DETACH: lambda qmp: controller.unplug(), ATTACH: lambda qmp: controller.plug()}, controller,
        )
        problem = check_output(text) or check_controller(controller) or CHECKS[backend](text)
        if problem:
            raise ValueError(problem)
        return f"{sum(map(len, controller.commands))} commands and {len(controller.asked[0])} questions, all as expected"


def main() -> int:
    isos = dict(zip(("vtd", "amdvi"), map(Path, sys.argv[1:])))
    if len(sys.argv) != 3 or not all(iso.is_file() for iso in isos.values()):
        print("Usage: bluetooth_smoke.py VTD_ISO AMDVI_ISO")
        return 2
    return side_by_side([(f"{backend}: Bluetooth", lambda backend=backend: run(isos[backend], backend)) for backend in isos])


if __name__ == "__main__":
    sys.exit(main())
