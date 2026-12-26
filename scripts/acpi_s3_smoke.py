#!/usr/bin/env python3
"""Boot WolfOS on QEMU q35, suspend it to ACPI S3, wake it, and check that
it resumes where it left off and then powers off through S5.

QEMU must report the sleep as a QMP SUSPEND event; the script wakes the VM
with QMP system_wakeup only after that event, so a guest that never sleeps
cannot pass. On wake QEMU resets the machine and the firmware jumps to the
FACS waking vector; the kernel must then report that it reached its saved
stack (resumed=1), that the PCI and LPC registers it saved were written
back and read back, that the PM1 status shows WAK_STS, that the RAM page it
filled is intact, that CR0/CR3/CR4/EFER/PAT/APIC base and the descriptor
tables match their values before the sleep, and that a breakpoint is
handled through the restored IDT. Then it powers off: one SHUTDOWN with
reason guest-shutdown, no RESET, exit code 0.

A second boot turns QEMU's ICH9 S3 support off (disable_s3=1), so the
DSDT has no \\_S3: the kernel must refuse with reason no_s3 and never
write a sleep command. This is real QEMU emulation, not physical hardware.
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

WAK_STS = 1 << 15
LOW_MEMORY = 1 << 20
PAGE = 0x1000

S3_OK = re.compile(
    r"^WOLFOS_ACPI_S3_OK slp_typ_a=(\d) slp_typ_b=(\d) facs=0x([0-9a-f]+) facs_length=(\d+) "
    r"facs_version=(\d+) waking_vector=0x([0-9a-f]+) pm1a_evt=0x([0-9a-f]+)$"
)
SUSPENDING = re.compile(
    r"^WOLFOS_S3_SUSPENDING trampoline=0x([0-9a-f]+) vector=0x([0-9a-f]+) old_vector=0x([0-9a-f]+) "
    r"old_x_vector=0x([0-9a-f]+) trampoline_bytes=(\d+) temp_cr3=0x([0-9a-f]+) check=0x([0-9a-f]+) "
    r"slp_typ_a=(\d) slp_typ_b=(\d) pm1a_evt=0x([0-9a-f]+)$"
)
RESUMED = re.compile(
    r"^WOLFOS_S3_RESUMED resumed=([01]) pci_saved=(\d+) pci_restored=(\d+) bridges_left=(\d+) "
    r"lpc_pm_restored=([01]) pm1_decoded=([01]) wak_sts=([01]) pm1_status=0x([0-9a-f]{4}) "
    r"ram_check=(\d+)/(\d+) registers_restored=([01]) cr3=0x[0-9a-f]+ efer=0x[0-9a-f]+ "
    r"pat=0x[0-9a-f]+ apic_base=0x[0-9a-f]+ gdt=0x[0-9a-f]+ idt=0x[0-9a-f]+ "
    r"breakpoint_after_resume=([01]) frames_returned=([01]) facs_restored=([01])$"
)
POWEROFF = re.compile(r"^WOLFOS_ACPI_POWEROFF pm1a_before=0x[0-9a-f]{4} sci_en=1 os_enabled=[01] pm1a_write=0x[0-9a-f]{4}$")
FAIL = re.compile(r"^WOLFOS_S3_FAIL reason=(\S+)")


class Evidence(NamedTuple):
    slp_typ: int
    facs: int
    pm1a_evt: int
    trampoline: int
    pci_functions: int
    pm1_status: int
    ram_words: int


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
    s3 = one(S3_OK, lines, "S3 table")
    sus = one(SUSPENDING, lines, "suspend")
    res = one(RESUMED, lines, "resume")
    off = one(POWEROFF, lines, "power-off")
    order = [lines.index(m.string) for m in (s3, sus, res)]
    if order != sorted(order) or "WOLFOS_S3_RESUME_OK" not in lines:
        raise ValueError("S3 lines out of order or no WOLFOS_S3_RESUME_OK")
    if not (order[2] < lines.index("WOLFOS_S3_RESUME_OK") < lines.index(off.string)):
        raise ValueError("power-off came before the resume was confirmed")
    if lines[-1] != off.string:
        raise ValueError("output continued after the power-off write")
    # The boot self-test raises one breakpoint before this; the proof's own
    # must fall between the suspend and the resume report.
    resumed_breakpoints = [line for line in lines[order[1] + 1:order[2]] if line.startswith("WOLFOS_EXCEPTION_BP")]
    if len(resumed_breakpoints) != 1:
        raise ValueError("expected one breakpoint between suspend and resume report")

    typ_a, typ_b = int(s3[1]), int(s3[2])
    facs, facs_length, pm1a_evt = int(s3[3], 16), int(s3[4]), int(s3[7], 16)
    if facs_length < 64 or facs == 0 or pm1a_evt == 0:
        raise ValueError("FACS or PM1a event block missing")
    trampoline, vector, temp_cr3 = int(sus[1], 16), int(sus[2], 16), int(sus[6], 16)
    if vector != trampoline or trampoline == 0 or trampoline % PAGE or trampoline >= LOW_MEMORY:
        raise ValueError(f"waking vector {vector:#x} is not a page below 1 MiB")
    if temp_cr3 % PAGE or temp_cr3 >= 1 << 32:
        raise ValueError("wake page tables not below 4 GiB")
    if (int(sus[8]), int(sus[9]), int(sus[10], 16)) != (typ_a, typ_b, pm1a_evt):
        raise ValueError("suspend used other sleep types than the DSDT gave")

    flags = {name: int(res[i]) for name, i in (
        ("resumed", 1), ("lpc_pm_restored", 5), ("pm1_decoded", 6), ("wak_sts", 7),
        ("registers_restored", 11), ("breakpoint_after_resume", 12),
        ("frames_returned", 13), ("facs_restored", 14))}
    missing = [name for name, value in flags.items() if value != 1]
    if missing:
        raise ValueError(f"resume checks failed: {', '.join(missing)}")
    saved, restored = int(res[2]), int(res[3])
    if saved == 0 or restored != saved:
        raise ValueError(f"PCI functions restored {restored}/{saved}")
    status = int(res[8], 16)
    if status == 0xFFFF or not status & WAK_STS:
        raise ValueError(f"PM1 status {status:#06x} shows no wake")
    good, total = int(res[9]), int(res[10])
    if total == 0 or good != total:
        raise ValueError(f"RAM check {good}/{total}")

    names = [e.get("event") for e in events]
    if names.count("SUSPEND") != 1 or names.count("WAKEUP") != 1:
        raise ValueError(f"expected one SUSPEND and one WAKEUP, got {names}")
    if not names.index("SUSPEND") < names.index("WAKEUP"):
        raise ValueError("WAKEUP before SUSPEND")
    shutdowns = [e for e in events if e.get("event") == "SHUTDOWN"]
    if len(shutdowns) != 1 or names.index("SHUTDOWN") < names.index("WAKEUP"):
        raise ValueError("expected one SHUTDOWN after the wake")
    data = shutdowns[0].get("data", {})
    if data.get("reason") != "guest-shutdown" or data.get("guest") is not True:
        raise ValueError(f"VM stopped for another reason: {data}")
    if any(name in ("RESET", "GUEST_PANICKED") for name in names):
        raise ValueError("VM reset or panicked")
    if returncode != 0:
        raise ValueError(f"QEMU exited with {returncode}")
    return Evidence(typ_a, facs, pm1a_evt, trampoline, saved, status, total)


def validate_refusal(output: str, events: list[dict]) -> str:
    """Without \\_S3 the kernel must refuse before any sleep write."""
    lines = [line.strip() for line in output.splitlines() if line.strip()]
    fails = [m for m in map(FAIL.match, lines) if m]
    if len(fails) != 1 or fails[0][1] != "no_s3":
        raise ValueError(f"expected one WOLFOS_S3_FAIL reason=no_s3, got {[m.string for m in fails]}")
    if any(line.startswith(("WOLFOS_S3_SUSPENDING", "WOLFOS_ACPI_S3_OK")) for line in lines):
        raise ValueError("kernel prepared a sleep without \\_S3")
    if any(e.get("event") == "SUSPEND" for e in events):
        raise ValueError("VM suspended without \\_S3")
    return fails[0].string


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
        self.buffer = b""
        self.events: list[dict] = []
        self.closed = False
        self.next(deadline)  # greeting
        self.command("qmp_capabilities", deadline)

    def next(self, deadline: float) -> dict | None:
        while b"\n" not in self.buffer:
            if self.closed:
                return None
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("QMP timed out")
            self.sock.settimeout(remaining)
            chunk = self.sock.recv(65536)
            if not chunk:
                self.closed = True
                return None
            self.buffer += chunk
        line, self.buffer = self.buffer.split(b"\n", 1)
        message = json.loads(line)
        if "event" in message:
            self.events.append(message)
        return message

    def command(self, name: str, deadline: float) -> dict:
        self.sock.sendall((json.dumps({"execute": name}) + "\n").encode())
        while (message := self.next(deadline)) is not None:
            if "error" in message:
                raise ConnectionError(f"QMP {name}: {message['error']}")
            if "return" in message:
                return message["return"]
        raise ConnectionError(f"QMP closed during {name}")

    def until_event(self, name: str, deadline: float) -> bool:
        if any(e.get("event") == name for e in self.events):
            return True
        while (message := self.next(deadline)) is not None:
            if message.get("event") == name:
                return True
        return False

    def drain(self, deadline: float) -> None:
        while self.next(deadline) is not None:
            pass


def boot(iso: pathlib.Path, s3_enabled: bool, tmp: pathlib.Path) -> list[str]:
    command = [
        "qemu-system-x86_64", "-machine", "q35", "-m", "512M", "-smp", "1",
        "-cdrom", str(iso), "-boot", "d", "-serial", f"file:{tmp / 'serial.log'}",
        "-display", "none", "-no-reboot", "-action", "panic=shutdown",
        "-qmp", f"unix:{tmp / 'qmp.sock'},server=on,wait=on",
    ]
    command[3:3] = ["-global", f"ICH9-LPC.disable_s3={0 if s3_enabled else 1}"]
    return command


def run_resume(iso: pathlib.Path) -> Evidence:
    with tempfile.TemporaryDirectory(prefix="wolfos-acpi-s3-") as name:
        tmp = pathlib.Path(name)
        log = tmp / "serial.log"
        process = subprocess.Popen(boot(iso, True, tmp), stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        deadline = time.monotonic() + 180
        qmp = None
        try:
            qmp = Qmp(tmp / "qmp.sock", deadline)
            if not qmp.until_event("SUSPEND", deadline):
                raise ValueError("QEMU closed before the guest suspended")
            if qmp.command("query-status", deadline).get("status") != "suspended":
                raise ValueError("SUSPEND event but the VM is not suspended")
            qmp.command("system_wakeup", deadline)
            qmp.drain(deadline)
            _, stderr = process.communicate(timeout=max(1.0, deadline - time.monotonic()))
        except (TimeoutError, socket.timeout, subprocess.TimeoutExpired, ConnectionError) as error:
            process.kill()
            process.communicate()
            print(log.read_text(errors="replace") if log.exists() else "")
            raise ValueError(f"no suspend, wake and power-off within the time limit ({error})")
        output = log.read_text(errors="replace") if log.exists() else ""
        print(output)
        for event in qmp.events:
            print(f"QMP {json.dumps(event, sort_keys=True)}")
        try:
            return validate(output, qmp.events, process.returncode)
        except ValueError:
            print(stderr.decode(errors="replace"))
            raise


def run_refusal(iso: pathlib.Path) -> str:
    """The kernel halts after refusing, so stop QEMU once the line is out."""
    with tempfile.TemporaryDirectory(prefix="wolfos-acpi-s3-off-") as name:
        tmp = pathlib.Path(name)
        log = tmp / "serial.log"
        process = subprocess.Popen(boot(iso, False, tmp), stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        deadline = time.monotonic() + 120
        qmp = None
        try:
            qmp = Qmp(tmp / "qmp.sock", deadline)
            while time.monotonic() < deadline:
                text = log.read_text(errors="replace") if log.exists() else ""
                if "WOLFOS_S3_FAIL" in text or "WOLFOS_S3_SUSPENDING" in text:
                    break
                time.sleep(0.2)
            else:
                raise ValueError("no S3 verdict within the time limit")
            time.sleep(1.0)
            qmp.command("query-status", deadline)
        except (TimeoutError, socket.timeout, ConnectionError) as error:
            raise ValueError(f"refusal boot: {error}") from None
        finally:
            process.kill()
            process.communicate()
        output = log.read_text(errors="replace") if log.exists() else ""
        print(output)
        return validate_refusal(output, qmp.events if qmp else [])


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: acpi_s3_smoke.py path/to/wolfos-acpi-s3.iso")
        return 2
    iso = pathlib.Path(sys.argv[1]).resolve()
    if not iso.is_file():
        print(f"ERROR: ISO not found: {iso}")
        return 2
    try:
        evidence = run_resume(iso)
        refusal = run_refusal(iso)
    except FileNotFoundError:
        print("FAIL: qemu-system-x86_64 missing")
        return 2
    except ValueError as error:
        print(f"FAIL: {error}")
        return 1
    print(
        f"PASS (q35, QEMU emulation): ACPI S3 through \\_S3 SLP_TYP {evidence.slp_typ}, "
        f"FACS {evidence.facs:#x} waking vector {evidence.trampoline:#x}; resumed with "
        f"{evidence.pci_functions} PCI functions restored, PM1 status {evidence.pm1_status:#06x}, "
        f"{evidence.ram_words}/{evidence.ram_words} RAM words intact, registers and IDT restored; "
        f"then guest-shutdown. Without \\_S3: {refusal}"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
