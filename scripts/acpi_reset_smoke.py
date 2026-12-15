#!/usr/bin/env python3
"""Boot WolfOS and check that it resets the VM through the ACPI reset
register, comes back, and then powers off through ACPI S5.

First boot: the kernel reads the reset register (RESET_REG, RESET_VALUE)
from the FADT, sets a two-byte mark in CMOS RAM and writes the reset value.
QEMU must report a QMP RESET event with reason "guest-reset". SeaBIOS then
finds its shadowed image already used and makes one hard reboot of its own
before it boots again, so one or two guest-reset events are expected. Second
boot: the kernel finds the mark, clears it and runs the S5 smoke, which
must end in one SHUTDOWN with reason "guest-shutdown".

A triple fault also resets with "guest-reset", so QEMU logs CPU resets
(-d cpu_reset) and the log must not say "Triple fault". A reset loop is
cut off after a few RESET events and fails. Runs on q35 only: the pc
machine's FADT is revision 1 and has no reset register.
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

import acpi_poweroff_smoke as s5

MACHINES = ("q35",)
MAX_RESETS = 3  # ours, plus at most one hard reboot by SeaBIOS
SPACE_IO, SPACE_PCI_CONFIG = 1, 2

RESET = re.compile(
    r"^WOLFOS_ACPI_RESET revision=(\d+) space=([12]) address=0x([0-9a-f]+) "
    r"value=0x([0-9a-f]+) mark=1$"
)
RETURNED = re.compile(r"^WOLFOS_ACPI_RESET_RETURNED mark_cleared=([01])$")


class Evidence(NamedTuple):
    revision: int
    space: int
    address: int
    value: int
    resets: int
    poweroff: s5.Evidence


def boots(lines: list[str]) -> list[int]:
    return [i for i, line in enumerate(lines) if line.startswith("WOLFOS_LIMINE_OK")]


def validate(output: str, events: list[dict], returncode: int, cpu_log: str) -> Evidence:
    lines = [line.strip() for line in output.splitlines() if line.strip()]
    for line in lines:
        if "FAIL" in line or "PANIC" in line or "ERROR" in line:
            raise ValueError(f"failure line: {line}")
    if "triple fault" in cpu_log.lower():
        raise ValueError("QEMU logged a triple fault")
    starts = boots(lines)
    if len(starts) != 2:
        raise ValueError(f"expected exactly two boots, found {len(starts)}")
    first, second = lines[: starts[1]], lines[starts[1]:]
    # The kernel's entry banner comes just before WOLFOS_LIMINE_OK.
    while first and first[-1] == "WOLFOS: Rust kernel entered":
        first.pop()

    resets = [m for m in map(RESET.match, lines) if m]
    if len(resets) != 1 or not any(RESET.match(line) for line in first):
        raise ValueError("expected exactly one reset line, in the first boot")
    if not RESET.match(first[-1]):
        raise ValueError("first boot continued after the reset write")
    returned = [m for m in map(RETURNED.match, lines) if m]
    if len(returned) != 1 or not any(RETURNED.match(line) for line in second):
        raise ValueError("expected exactly one reset-returned line, in the second boot")
    if returned[0][1] != "1":
        raise ValueError("CMOS reset mark was not cleared")
    # The power-off path's own lines (ADR-0191's PM timer report shares the
    # WOLFOS_ACPI_FADT_OK prefix but is printed on every boot, before the
    # reset, so the prefix alone can't tell the two apart).
    power_off_path = (s5.FADT, s5.S5, s5.POWEROFF)
    if any(regex.match(line) for line in first for regex in power_off_path):
        raise ValueError("first boot reached the power-off path")

    reset = resets[0]
    revision, space = int(reset[1]), int(reset[2])
    address, value = int(reset[3], 16), int(reset[4], 16)
    if revision < 2:
        raise ValueError(f"FADT revision {revision} has no reset register")

    kinds = [e.get("event") for e in events]
    reset_events = [e for e in events if e.get("event") == "RESET"]
    if not 1 <= len(reset_events) < MAX_RESETS:
        raise ValueError(f"expected one or two QMP RESET events, got {len(reset_events)}")
    for event in reset_events:
        data = event.get("data", {})
        if data.get("reason") != "guest-reset" or data.get("guest") is not True:
            raise ValueError(f"VM reset for another reason: {data}")
    if "SHUTDOWN" in kinds and len(kinds) - 1 - kinds[::-1].index("RESET") > kinds.index("SHUTDOWN"):
        raise ValueError("RESET came after SHUTDOWN")

    # The second boot is the S5 smoke, checked by its own validator.
    rest = [e for e in events if e.get("event") != "RESET"]
    poweroff = s5.validate("\n".join(second), rest, returncode)
    if (poweroff.reset_space, poweroff.reset_address, poweroff.reset_value) != (
        space, address, value
    ):
        raise ValueError("second boot's FADT names another reset register")
    return Evidence(revision, space, address, value, len(reset_events), poweroff)


def qmp_events(path: pathlib.Path, deadline: float) -> list[dict]:
    """Like the S5 smoke's collector, but stop once a reset loop shows."""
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
                if sum(e.get("event") == "RESET" for e in events) >= MAX_RESETS:
                    break
    return events


def run_machine(iso: pathlib.Path, machine: str) -> Evidence:
    with tempfile.TemporaryDirectory(prefix="wolfos-acpi-reset-") as tmp:
        log = pathlib.Path(tmp) / "serial.log"
        cpu_log = pathlib.Path(tmp) / "qemu-cpu-reset.log"
        qmp = pathlib.Path(tmp) / "qmp.sock"
        command = [
            "qemu-system-x86_64", "-machine", machine, "-m", "256M",
            "-cdrom", str(iso), "-boot", "d", "-serial", f"file:{log}",
            "-display", "none", "-action", "panic=shutdown",
            "-d", "cpu_reset", "-D", str(cpu_log),
            "-qmp", f"unix:{qmp},server=on,wait=on",
        ]
        process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        deadline = time.monotonic() + 180
        try:
            events = qmp_events(qmp, deadline)
            if sum(e.get("event") == "RESET" for e in events) >= MAX_RESETS:
                process.kill()
            _, stderr = process.communicate(timeout=max(1.0, deadline - time.monotonic()))
        except (TimeoutError, socket.timeout, subprocess.TimeoutExpired) as error:
            process.kill()
            process.communicate()
            output = log.read_text(errors="replace") if log.exists() else ""
            print(output)
            raise ValueError(f"{machine}: no reset and power-off within the time limit ({error})")
        output = log.read_text(errors="replace") if log.exists() else ""
        resets_logged = cpu_log.read_text(errors="replace") if cpu_log.exists() else ""
        print(output)
        for event in events:
            print(f"QMP {json.dumps(event, sort_keys=True)}")
        print(f"QEMU cpu_reset log: {resets_logged.count('CPU Reset')} CPU reset dumps")
        try:
            return validate(output, events, process.returncode, resets_logged)
        except ValueError as error:
            print(stderr.decode(errors="replace"))
            raise ValueError(f"{machine}: {error}") from None


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: acpi_reset_smoke.py path/to/wolfos-acpi-reset.iso")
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
        kind = "I/O port" if evidence.space == SPACE_IO else "PCI config"
        print(
            f"PASS ({machine}): ACPI reset through FADT {kind} {evidence.address:#x} "
            f"value {evidence.value:#x}; QEMU reported {evidence.resets} guest-reset event(s), the kernel booted "
            f"again, cleared its CMOS mark and powered off through S5 (guest-shutdown)"
        )
    return 0


if __name__ == "__main__":
    sys.exit(main())
