#!/usr/bin/env python3
"""Boot WolfOS and check that it powers the VM off through ACPI S5.

The kernel reads PM1 control from the FADT and the S5 sleep type from the
DSDT, then writes SLP_TYP|SLP_EN. QEMU must report the stop over QMP as a
SHUTDOWN event with reason "guest-shutdown". A triple fault or a reset
gives "guest-reset" under -no-reboot, and a hang times out, so neither can
pass. Runs on q35 (ICH9 PM) and pc (PIIX4 PM).
"""
from __future__ import annotations

import json
import pathlib
import re
import socket
import subprocess
import sys
import tempfile
import time
from typing import NamedTuple

SCI_EN = 1 << 0
SLP_EN = 1 << 13
MACHINES = ("q35", "pc")

FADT = re.compile(
    r"^WOLFOS_ACPI_FADT_OK revision=(\d+) pm1a_cnt=0x([0-9a-f]+) pm1b_cnt=0x([0-9a-f]+) "
    r"smi_cmd=0x([0-9a-f]+) acpi_enable=0x([0-9a-f]+) dsdt=0x([0-9a-f]+) "
    r"reset_space=(\d+) reset_address=0x([0-9a-f]+) reset_value=0x([0-9a-f]+)$"
)
S5 = re.compile(r"^WOLFOS_ACPI_S5_OK dsdt_bytes=(\d+) slp_typ_a=(\d) slp_typ_b=(\d)$")
POWEROFF = re.compile(
    r"^WOLFOS_ACPI_POWEROFF pm1a_before=0x([0-9a-f]{4}) sci_en=([01]) "
    r"os_enabled=([01]) pm1a_write=0x([0-9a-f]{4})$"
)


class Evidence(NamedTuple):
    revision: int
    pm1a_cnt: int
    pm1b_cnt: int
    reset_space: int
    reset_address: int
    reset_value: int
    dsdt_bytes: int
    slp_typ_a: int
    slp_typ_b: int
    pm1a_before: int
    os_enabled: int
    pm1a_write: int


def sleep_command(current: int, slp_typ: int) -> int:
    """The kernel's PM1 control word for a sleep type (acpi_power.rs)."""
    return (current & ~((0b111 << 10) | SLP_EN)) | ((slp_typ & 7) << 10) | SLP_EN


def one(pattern: re.Pattern[str], lines: list[str], name: str) -> re.Match[str]:
    found = [m for m in map(pattern.match, lines) if m]
    if len(found) != 1:
        raise ValueError(f"expected exactly one well-formed {name} line, found {len(found)}")
    return found[0]


def validate(output: str, events: list[dict], returncode: int) -> Evidence:
    lines = [line.strip() for line in output.splitlines() if line.strip()]
    for line in lines:
        if "FAIL" in line or "PANIC" in line or "ERROR" in line:
            raise ValueError(f"failure line: {line}")
    for marker in ("WOLFOS_LIMINE_OK", "WOLFOS_ACPI_ROOT_OK", "WOLFOS_ACPI_MADT_OK"):
        if not any(line.startswith(marker) for line in lines):
            raise ValueError(f"missing {marker}")
    fadt = one(FADT, lines, "FADT")
    s5 = one(S5, lines, "S5")
    off = one(POWEROFF, lines, "power-off")
    if not lines or not POWEROFF.match(lines[-1]):
        raise ValueError("output continued after the power-off write")
    if lines.index(fadt.string) > lines.index(s5.string):
        raise ValueError("S5 read before the FADT")

    revision, pm1a, pm1b = int(fadt[1]), int(fadt[2], 16), int(fadt[3], 16)
    reset = (int(fadt[7]), int(fadt[8], 16), int(fadt[9], 16))
    typ_a, typ_b = int(s5[2]), int(s5[3])
    before, sci_en, os_enabled, write = int(off[1], 16), int(off[2]), int(off[3]), int(off[4], 16)
    if pm1a == 0:
        raise ValueError("FADT has no PM1a control block")
    if int(s5[1]) <= 36:
        raise ValueError("DSDT has no AML")
    if sci_en != 1:
        raise ValueError("SCI_EN was not set before the sleep write")
    if os_enabled and before & SCI_EN:
        raise ValueError("ACPI enable written although SCI_EN was already set")
    if not os_enabled and not before & SCI_EN:
        raise ValueError("SCI_EN clear before, but no ACPI enable was written")
    current = before | SCI_EN
    if write != sleep_command(current, typ_a):
        raise ValueError(
            f"PM1a write {write:#06x} is not SLP_TYP={typ_a}|SLP_EN over {current:#06x}"
        )

    shutdowns = [e for e in events if e.get("event") == "SHUTDOWN"]
    if len(shutdowns) != 1:
        raise ValueError(f"expected one QMP SHUTDOWN event, got {len(shutdowns)}")
    data = shutdowns[0].get("data", {})
    if data.get("reason") != "guest-shutdown" or data.get("guest") is not True:
        raise ValueError(f"VM stopped for another reason: {data}")
    if any(e.get("event") in ("RESET", "GUEST_PANICKED") for e in events):
        raise ValueError("VM reset or panicked")
    if returncode != 0:
        raise ValueError(f"QEMU exited with {returncode}")
    return Evidence(
        revision, pm1a, pm1b, *reset, int(s5[1]), typ_a, typ_b, before, os_enabled, write
    )


def qmp_events(path: pathlib.Path, deadline: float) -> list[dict]:
    """Connect to QEMU's QMP socket (QEMU waits for us), enable it, and
    collect events until QEMU closes the socket."""
    while True:
        try:
            sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            sock.connect(str(path))
            break
        except (FileNotFoundError, ConnectionRefusedError):
            sock.close()
            if time.monotonic() > deadline:
                raise TimeoutError("QMP socket never appeared")
            time.sleep(0.05)
    events: list[dict] = []
    with sock:
        sock.settimeout(max(1.0, deadline - time.monotonic()))
        stream = sock.makefile("rwb")
        json.loads(stream.readline())  # greeting
        stream.write(b'{"execute": "qmp_capabilities"}\n')
        stream.flush()
        while line := stream.readline():
            message = json.loads(line)
            if "event" in message:
                events.append(message)
    return events


def run_machine(iso: pathlib.Path, machine: str) -> Evidence:
    with tempfile.TemporaryDirectory(prefix="wolfos-acpi-poweroff-") as tmp:
        log = pathlib.Path(tmp) / "serial.log"
        qmp = pathlib.Path(tmp) / "qmp.sock"
        command = [
            "qemu-system-x86_64", "-machine", machine, "-m", "256M",
            "-cdrom", str(iso), "-boot", "d", "-serial", f"file:{log}",
            "-display", "none", "-no-reboot", "-action", "panic=shutdown",
            "-qmp", f"unix:{qmp},server=on,wait=on",
        ]
        process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        deadline = time.monotonic() + 120
        try:
            events = qmp_events(qmp, deadline)
            _, stderr = process.communicate(timeout=max(1.0, deadline - time.monotonic()))
        except (TimeoutError, socket.timeout, subprocess.TimeoutExpired) as error:
            process.kill()
            process.communicate()
            output = log.read_text(errors="replace") if log.exists() else ""
            print(output)
            raise ValueError(f"{machine}: no power-off within the time limit ({error})")
        output = log.read_text(errors="replace") if log.exists() else ""
        print(output)
        for event in events:
            print(f"QMP {json.dumps(event, sort_keys=True)}")
        try:
            return validate(output, events, process.returncode)
        except ValueError as error:
            print(stderr.decode(errors="replace"))
            raise ValueError(f"{machine}: {error}") from None


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: acpi_poweroff_smoke.py path/to/wolfos-acpi-poweroff.iso")
        return 2
    iso = pathlib.Path(sys.argv[1]).resolve()
    if not iso.is_file():
        print(f"ERROR: ISO not found: {iso}")
        return 2
    for machine in MACHINES:
        try:
            evidence = run_machine(iso, machine)
        except FileNotFoundError:
            print("FAIL: qemu-system-x86_64 missing")
            return 2
        except ValueError as error:
            print(f"FAIL: {error}")
            return 1
        print(
            f"PASS ({machine}): ACPI S5 power-off through FADT PM1a {evidence.pm1a_cnt:#x} "
            f"with DSDT \\_S5 SLP_TYP {evidence.slp_typ_a}; QEMU reported guest-shutdown"
        )
    return 0


if __name__ == "__main__":
    sys.exit(main())
