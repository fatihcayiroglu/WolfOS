#!/usr/bin/env python3
"""Type `poweroff` and `reboot` into the WolfOS COM1 shell and check what
QEMU reports over QMP.

The serial-shell kernel reads the FADT and \\_S5 at boot. `poweroff` must
end in one SHUTDOWN with reason "guest-shutdown". `reboot` runs under
-no-reboot, so a reset ends QEMU with SHUTDOWN reason "guest-reset"; a
triple fault would too, so QEMU logs CPU resets (-d cpu_reset) and the log
must not say "Triple fault". The pc machine's FADT (revision 1) has no
reset register: there `reboot` must say so, leave the shell running, and a
following `poweroff` must still work.
"""
from __future__ import annotations

import json
import pathlib
import re
import select
import socket
import subprocess
import sys
import tempfile
import threading
import time
from typing import NamedTuple

TIMEOUT = 90.0
FADT = re.compile(r"WOLFOS_ACPI_FADT_OK revision=(\d+) .*reset_space=(\d+) reset_address=0x([0-9a-f]+) reset_value=0x([0-9a-f]+)")
RESET = re.compile(r"WOLFOS_ACPI_RESET revision=(\d+) space=([12]) address=0x([0-9a-f]+) value=0x([0-9a-f]+)\r?$", re.M)
POWEROFF = re.compile(r"WOLFOS_ACPI_POWEROFF pm1a_before=0x[0-9a-f]{4} sci_en=1 os_enabled=[01] pm1a_write=0x([0-9a-f]{4})")


class Case(NamedTuple):
    machine: str
    typed: tuple[bytes, ...]
    stop: str  # the QMP SHUTDOWN reason that must end the run


CASES = (
    Case("q35", (b"poweroff",), "guest-shutdown"),
    Case("q35", (b"reboot",), "guest-reset"),
    Case("pc", (b"poweroff",), "guest-shutdown"),
    Case("pc", (b"reboot", b"poweroff"), "guest-shutdown"),
)


def count(text: str, marker: str) -> int:
    return sum(1 for line in text.splitlines() if line.split()[:1] == [marker])


def validate(case: Case, output: str, events: list[dict], returncode: int, cpu_log: str) -> str:
    """Check one run; return a one-line summary."""
    if "WOLFOS_SHELL_READY" not in output:
        raise ValueError("shell never became ready")
    for bad in ("PANIC", "WOLFOS_ACPI_POWER_UNAVAILABLE", "WOLFOS_SHELL_POWEROFF_FAIL", "Triple fault"):
        if bad in output:
            raise ValueError(f"unexpected {bad}")
    if "triple fault" in cpu_log.lower():
        raise ValueError("QEMU logged a triple fault")
    fadt = FADT.search(output)
    if not fadt:
        raise ValueError("no FADT line at boot")
    if count(output, "WOLFOS_ACPI_S5_OK") != 1:
        raise ValueError("expected one S5 line at boot")
    # The power path's own FADT line, not the PM timer report (ADR-0191),
    # which shares its prefix and is printed earlier on every boot.
    if fadt.start() > output.index("WOLFOS_SHELL_READY"):
        raise ValueError("FADT read after the shell started")
    shutdowns = [e for e in events if e.get("event") == "SHUTDOWN"]
    if len(shutdowns) != 1:
        raise ValueError(f"expected one QMP SHUTDOWN, got {len(shutdowns)}")
    data = shutdowns[0].get("data", {})
    if data.get("guest") is not True or data.get("reason") != case.stop:
        raise ValueError(f"VM stopped for another reason: {data}")
    if any(e.get("event") in ("RESET", "GUEST_PANICKED") for e in events):
        raise ValueError("VM reset in place or panicked")
    if returncode != 0:
        raise ValueError(f"QEMU exited with {returncode}")

    revision, space = int(fadt[1]), int(fadt[2])
    address, value = int(fadt[3], 16), int(fadt[4], 16)
    last = case.typed[-1]
    if b"reboot" in case.typed:
        if count(output, "WOLFOS_SHELL_REBOOT") != 1:
            raise ValueError("expected one reboot command")
        resets = RESET.findall(output)
        if space in (1, 2):
            if last != b"reboot" or count(output, "WOLFOS_SHELL_REBOOT_FAIL") != 0:
                raise ValueError("reset register present but the reboot did not end the run")
            if resets != [(str(revision), str(space), f"{address:x}", f"{value:x}")]:
                raise ValueError(f"reset write {resets} is not the FADT's register")
        else:
            if resets:
                raise ValueError("reset written without a reset register")
            if "WOLFOS_SHELL_REBOOT_FAIL reason=reset_register" not in output:
                raise ValueError("missing reboot refusal without a reset register")
            after = output.split("WOLFOS_SHELL_REBOOT_FAIL", 1)[1]
            if "wolfos> " not in after:
                raise ValueError("shell did not return to the prompt after the refusal")
    if last == b"poweroff":
        if count(output, "WOLFOS_SHELL_POWEROFF") != 1 or len(POWEROFF.findall(output)) != 1:
            raise ValueError("expected one poweroff command and one PM1 write")
        if not output.rstrip().splitlines()[-1].strip().startswith("WOLFOS_ACPI_POWEROFF "):
            raise ValueError("output continued after the PM1 write")
        return f"poweroff through PM1a write 0x{POWEROFF.search(output)[1]}, QEMU guest-shutdown"
    if not output.rstrip().splitlines()[-1].strip().startswith("WOLFOS_ACPI_RESET "):
        raise ValueError("output continued after the reset write")
    kind = "I/O port" if space == 1 else "PCI config"
    return f"reboot through FADT {kind} {address:#x} value {value:#x}, QEMU guest-reset, no triple fault"


def collect(path: pathlib.Path, events: list[dict], errors: list[BaseException], deadline: float) -> None:
    try:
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
        with sock:
            sock.settimeout(max(1.0, deadline - time.monotonic()))
            stream = sock.makefile("rwb")
            json.loads(stream.readline())
            stream.write(b'{"execute": "qmp_capabilities"}\n')
            stream.flush()
            while line := stream.readline():
                message = json.loads(line)
                if "event" in message:
                    events.append(message)
    except BaseException as error:  # reported by the caller
        errors.append(error)


def read_until(proc: subprocess.Popen[bytes], output: bytearray, marker: bytes, start: int, deadline: float) -> int:
    while (found := output.find(marker, start)) < 0:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError(f"missing {marker!r}")
        ready, _, _ = select.select([proc.stdout], [], [], min(remaining, 0.5))
        if ready:
            chunk = proc.stdout.read(4096)
            if not chunk:
                raise RuntimeError(f"serial closed before {marker!r}")
            output.extend(chunk)
    return found + len(marker)


def run_case(iso: pathlib.Path, case: Case) -> str:
    with tempfile.TemporaryDirectory(prefix="wolfos-shell-power-") as tmp:
        qmp = pathlib.Path(tmp) / "qmp.sock"
        cpu_log = pathlib.Path(tmp) / "cpu-reset.log"
        command = [
            "qemu-system-x86_64", "-machine", case.machine, "-m", "512M",
            "-cdrom", str(iso), "-boot", "d", "-serial", "stdio", "-monitor", "none",
            "-display", "none", "-no-reboot", "-action", "panic=shutdown",
            "-d", "cpu_reset", "-D", str(cpu_log),
            "-qmp", f"unix:{qmp},server=on,wait=on",
        ]
        proc = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=0)
        deadline = time.monotonic() + TIMEOUT
        events: list[dict] = []
        errors: list[BaseException] = []
        thread = threading.Thread(target=collect, args=(qmp, events, errors, deadline), daemon=True)
        thread.start()
        output = bytearray()
        try:
            at = read_until(proc, output, b"WOLFOS_SHELL_READY", 0, deadline)
            for typed in case.typed:
                at = read_until(proc, output, b"wolfos> ", at, deadline)
                proc.stdin.write(typed + b"\r")
                proc.stdin.flush()
            while proc.poll() is None and time.monotonic() < deadline:
                ready, _, _ = select.select([proc.stdout], [], [], 0.5)
                if ready and (chunk := proc.stdout.read(4096)):
                    output.extend(chunk)
            if proc.poll() is None:
                raise TimeoutError("QEMU still running")
            output.extend(proc.stdout.read())
        except (TimeoutError, RuntimeError, BrokenPipeError) as error:
            proc.kill()
            proc.communicate()
            print(output.decode(errors="replace"))
            raise ValueError(f"{case.machine} {b' then '.join(case.typed).decode()}: {error}") from None
        thread.join(timeout=5)
        stderr = proc.stderr.read().decode(errors="replace")
        text = output.decode(errors="replace").replace("\r\n", "\n")
        print(text)
        for event in events:
            print(f"QMP {json.dumps(event, sort_keys=True)}")
        log = cpu_log.read_text(errors="replace") if cpu_log.exists() else ""
        try:
            if errors:
                raise ValueError(f"QMP: {errors[0]}")
            return validate(case, text, events, proc.returncode, log)
        except ValueError as error:
            print(stderr)
            raise ValueError(f"{case.machine} {b' then '.join(case.typed).decode()}: {error}") from None


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: shell_power_smoke.py path/to/wolfos-serial-shell.iso")
        return 2
    iso = pathlib.Path(sys.argv[1]).resolve()
    if not iso.is_file():
        print(f"ERROR: ISO not found: {iso}")
        return 2
    for case in CASES:
        try:
            summary = run_case(iso, case)
        except FileNotFoundError:
            print("FAIL: qemu-system-x86_64 missing")
            return 2
        except ValueError as error:
            print(f"FAIL: {error}")
            return 1
        print(f"PASS ({case.machine}, typed {' then '.join(t.decode() for t in case.typed)}): {summary}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
