#!/usr/bin/env python3
"""QEMU acceptance for the device profile (ADR-0469).

The normal ISO starts several times. QEMU is given SMBIOS chassis
structures and an SSDT with a battery and a lid, and hides its hypervisor
bit where another kind than a virtual machine is wanted. This proves how
WolfOS reads such tables, not that any real machine describes itself well.
"""
import argparse
import pathlib
import re
import struct
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

from qemu_desktop_screens_smoke import READY, Guest

LINE = re.compile(r"WOLFOS_MACHINE_PROFILE kind=(\S+) source=(\S+) smbios=(\S+) structures=(\d+) chassis=(\S+) "
                  r"power_profile=(\d+) battery=(\S+) lid=(\S+) hypervisor=([01])\r?\n")
BARE = ["-cpu", "qemu64,hypervisor=off"]


def chassis(kind):
    """A type 3 structure of version 2.7: the case, locked."""
    body = struct.pack("<BBH9BI5B", 3, 22, 0x300, 1, 0x80 | kind, 0, 0, 0, 3, 3, 3, 3, 0, 0, 1, 0, 0, 0)
    assert len(body) == 22
    return body + b"Wolf Works\0\0"


def package(body):
    length = len(body) + 2
    assert length < 0x1000
    return bytes([0x40 | length & 0xf, length >> 4]) + body


def eisa(name):
    letters = [ord(c) - 0x40 for c in name[:3]]
    return struct.pack(">I", letters[0] << 26 | letters[1] << 21 | letters[2] << 16 | int(name[3:], 16))


def portable_parts():
    """`Scope (\\_SB) { Device (BAT0) {..} Device (LID0) {..} }`"""
    devices = b""
    for name, hid in ((b"BAT0", "PNP0C0A"), (b"LID0", "PNP0C0D")):
        devices += b"\x5b\x82" + package(name + b"\x08_HID\x0c" + eisa(hid))
    return b"\x10" + package(b"\\_SB_" + devices)


def machine(iso, folder, more):
    guest = Guest(iso, ["VGA,id=one"], folder, more=more)
    guest.wait(READY, seconds=240)
    return guest, guest.wait(LINE.pattern).groups()


def one(iso, base, name, more, want):
    folder = base / name
    folder.mkdir()
    guest, got = machine(iso, folder, more)
    try:
        fields = dict(zip(("kind", "source", "smbios", "structures", "chassis", "power", "battery", "lid", "hypervisor"), got))
        wrong = {key: fields[key] for key, value in want.items() if fields[key] != value}
        if wrong or fields["smbios"] != "ok" or int(fields["structures"]) < 5:
            raise ValueError(f"{name}: {fields}")
        if name == "laptop":
            # The user's choice, kept, and back.
            for line in ("device tablet", "device auto"):
                start = guest.mark()
                guest.type(line)
                guest.wait("WOLFOS_DESKTOP_COMMAND name=device", start)
                guest.wait("WOLFOS_DESKTOP_SETTINGS_SAVED ", start)
        return f"PASS: {name}: {fields['kind']} by {fields['source']}, {fields['structures']} SMBIOS structures"
    except Exception:
        print(guest.text[-4000:])
        raise
    finally:
        guest.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("iso", type=pathlib.Path)
    iso = parser.parse_args().iso
    with tempfile.TemporaryDirectory() as folder:
        base = pathlib.Path(folder)
        ssdt = base / "parts.aml"
        ssdt.write_bytes(portable_parts())
        parts = ["-acpitable", f"sig=SSDT,rev=2,oem_id=WOLFOS,oem_table_id=PORTABLE,data={ssdt}"]

        def case(kind):
            path = base / f"chassis-{kind}.bin"
            path.write_bytes(chassis(kind))
            return ["-smbios", f"file={path}"]

        boots = [
            ("virtual", case(0x0a), {"kind": "virtual", "source": "hypervisor", "chassis": "0x0a", "hypervisor": "1"}),
            ("laptop", BARE + case(0x0a) + parts, {"kind": "laptop", "source": "chassis", "chassis": "0x0a", "battery": "1", "lid": "1", "hypervisor": "0"}),
            ("server", BARE + case(0x17) + ["-machine", "smbios-entry-point-type=64"], {"kind": "server", "source": "chassis", "chassis": "0x17"}),
            ("minipc", BARE + case(0x23), {"kind": "minipc", "source": "chassis", "chassis": "0x23"}),
            ("aio", BARE + case(0x0d), {"kind": "aio", "source": "chassis", "chassis": "0x0d"}),
            ("2in1", BARE + case(0x1f) + parts, {"kind": "2in1", "source": "chassis", "chassis": "0x1f"}),
            ("mislabelled", BARE + case(0x03) + parts, {"kind": "laptop", "source": "battery", "chassis": "0x03"}),
            # QEMU's own case is "other".
            ("unnamed", BARE, {"kind": "unknown", "source": "fallback", "chassis": "0x01", "hypervisor": "0"}),
        ]
        with ThreadPoolExecutor(max_workers=3) as pool:
            for line in pool.map(lambda boot: one(iso, base, *boot), boots):
                print(line, flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
