#!/usr/bin/env python3
"""QEMU tpm-tis TPM backed by swtpm: identity (ADR-0147) and one command (ADR-0148).

QEMU declares the TPM in a TPM2 table with start method 6 and a zero
address, so the kernel owns the five FIFO localities at the fixed TCG PC
Client address in its ECAM ownership check, maps locality 0 read-only and
uncached, reads ACCESS, STS, INTF_CAPABILITY, INTERFACE_ID, DID_VID and
RID, unmaps it and exits. It requests no locality and writes no TPM
register. Expected values come from QEMU 8.2.2 hw/tpm/tpm_tis_common.c and
include/hw/acpi/tpm.h (saved under refs/tpm/).

It then maps locality 0 writable (still uncached and NX), takes the
locality, sends TPM2_GetRandom(8) through the FIFO, sends
TPM2_Startup(CLEAR) first only if the TPM answers TPM_RC_INITIALIZE, and
releases the locality. Encodings are Linux v6.12's (include/linux/tpm.h,
drivers/char/tpm/tpm2-cmd.c).

Then (ADR-0149) it defines or finds the WolfOS anti-rollback NV counter,
reads it and increments it twice. The VM boots twice against the same
swtpm state directory: the second boot must find the same index and the
value the first boot left, and count on from it. Emulator evidence only.
"""
from pathlib import Path
import argparse
import re
import shutil
import subprocess
import sys
import tempfile
import time

TPM2 = "WOLFOS_ACPI_TPM2 status=declared interface=fifo address=0x0 trust=0"
# Local APIC, the one I/O APIC, QEMU's one HPET block and the TPM FIFO.
OWNERSHIP = "WOLFOS_ACPI_MCFG_OWNERSHIP status=clear windows=4 iommu_units=0 hpet_blocks=1 tpm=fifo"
IDENTITY = re.compile(
    r"WOLFOS_TPM_TIS_IDENTITY base=0xfed40000 access=0x([0-9a-f]{2}) sts=0x([0-9a-f]{8})"
    r" intf_caps=0x([0-9a-f]{8}) interface_id=0x([0-9a-f]{8}) did_vid=0x([0-9a-f]{8})"
    r" rid=0x([0-9a-f]{2}) locality_requested=0 writes=0"
)
# QEMU: (TPM_TIS_TPM_DID << 16) | TPM_TIS_TPM_VID (IBM 0x1014), RID 1.
DID_VID = 0x0001_1014
RID = 0x01
# TPM_TIS_CAPABILITIES_SUPPORTED2_0: low-level interrupt, dynamic burst,
# 64-byte transfer, interface 1.3 for TPM 2.0, the four interrupts.
INTF_CAPS_2_0 = 0x3000_0697
ACCESS_VALID = 0x80
COMMAND = re.compile(
    r"WOLFOS_TPM_TIS_COMMAND cc=0x17b rc=0x0 requested=8 bytes=8 nonzero=1"
    r" locality=(already_active|requested) startup=(sent|not_needed) released=1"
)
NV_COUNTER = re.compile(
    r"WOLFOS_TPM_NV_COUNTER index=0x01010057 defined=(created|existing) before=(none|\d+)"
    r" first=(\d+) second=(\d+) older_refused=1 current_admitted=1 released=1"
)
IFACE_FIFO_FLAGS = 0x2100  # 5 localities | TIS supported
STS_FAMILY_2_0 = 1


def validate(output: str, returncode: int) -> bool:
    return counter_values(output, returncode) is not None


def counter_values(output: str, returncode: int):
    """(defined, before, first, second) from one good boot, else None."""
    lines = output.splitlines()
    if returncode != 33 or any(line.startswith(("WOLFOS_TPM_TIS_FAIL", "WOLFOS_PANIC", "WOLFOS_ERROR"))
                               for line in lines):
        return None
    if lines.count(TPM2) != 1 or lines.count(OWNERSHIP) != 1:
        return None
    found = [i for i, line in enumerate(lines) if line.startswith("WOLFOS_TPM_TIS_IDENTITY")]
    if len(found) != 1 or found[0] < lines.index(TPM2) or found[0] < lines.index(OWNERSHIP):
        return None
    match = IDENTITY.fullmatch(lines[found[0]])
    if match is None:
        return None
    commands = [i for i, line in enumerate(lines) if line.startswith("WOLFOS_TPM_TIS_COMMAND")]
    if len(commands) != 1 or commands[0] < found[0] or COMMAND.fullmatch(lines[commands[0]]) is None:
        return None
    counters = [i for i, line in enumerate(lines) if line.startswith("WOLFOS_TPM_NV_COUNTER")]
    if len(counters) != 1 or counters[0] < commands[0]:
        return None
    counter = NV_COUNTER.fullmatch(lines[counters[0]])
    if counter is None:
        return None
    defined, before_text, first_text, second_text = counter.groups()
    before = None if before_text == "none" else int(before_text)
    first, second = int(first_text), int(second_text)
    if second != first + 1 or (before is not None and first != before + 1):
        return None
    access, sts, caps, iface, did_vid, rid = (int(group, 16) for group in match.groups())
    # STS reads all ones unless locality 0 is active; when it is active
    # its family field must say TPM 2.0.
    sts_ok = sts == 0xFFFF_FFFF or (sts >> 26) & 0x3 == STS_FAMILY_2_0
    identity_ok = (did_vid == DID_VID and rid == RID and caps == INTF_CAPS_2_0
                   and access & ACCESS_VALID != 0 and iface & 0xF == 0
                   and iface & IFACE_FIFO_FLAGS == IFACE_FIFO_FLAGS and sts_ok)
    return (defined, before, first, second) if identity_ok else None


def validate_two_boots(first_boot, second_boot) -> bool:
    """The first boot creates the counter; the second finds it with the
    value the first left and counts on from it."""
    if first_boot is None or second_boot is None:
        return False
    defined1, before1, _, second1 = first_boot
    defined2, before2, _, _ = second_boot
    return (defined1 == "created" and before1 is None
            and defined2 == "existing" and before2 == second1)


def boot(iso: Path, swtpm: str, state: Path, label: str, device: str = "tpm-tis"):
    """One VM boot against the swtpm state in `state`; (serial, exit code).
    `device` is the QEMU TPM front end (the CRB smoke passes tpm-crb)."""
    socket = state / "swtpm.sock"
    serial_log = state / f"serial-{label}.log"
    serial_log.write_bytes(b"")
    emulator = subprocess.Popen(
        [swtpm, "socket", "--tpm2", "--tpmstate", f"dir={state}",
         "--ctrl", f"type=unixio,path={socket}", "--terminate"],
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
    )
    try:
        for _ in range(100):
            if socket.exists() or emulator.poll() is not None:
                break
            time.sleep(0.05)
        if not socket.exists():
            return f"swtpm did not create its control socket ({label})", 1
        command = [
            "qemu-system-x86_64", "-M", "q35", "-nodefaults", "-m", "512M", "-smp", "1",
            "-vga", "std",
            "-chardev", f"socket,id=chrtpm,path={socket}",
            "-tpmdev", "emulator,id=tpm0,chardev=chrtpm",
            "-device", f"{device},tpmdev=tpm0",
            "-cdrom", str(iso.resolve()), "-boot", "d",
            "-serial", f"file:{serial_log}", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ]
        try:
            result = subprocess.run(command, capture_output=True, timeout=90, check=False, text=True)
        except (FileNotFoundError, subprocess.TimeoutExpired) as error:
            return f"QEMU TPM probe ({label}): {error}\n" + serial_log.read_text(errors="replace"), 1
        if result.stderr:
            print(result.stderr, file=sys.stderr)
    finally:
        if emulator.poll() is None:
            emulator.terminate()
            try:
                emulator.wait(timeout=10)
            except subprocess.TimeoutExpired:
                emulator.kill()
        socket.unlink(missing_ok=True)
    return serial_log.read_text(errors="replace"), result.returncode


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso", type=Path)
    args = parser.parse_args(argv)
    if not args.iso.is_file():
        parser.error(f"ISO is not a file: {args.iso}")
    swtpm = shutil.which("swtpm")
    if swtpm is None:
        print("FAIL: swtpm is not installed; the TPM smoke cannot run")
        return 1
    with tempfile.TemporaryDirectory(prefix="wolfos-tpm-") as directory:
        state = Path(directory)
        boots = []
        for label in ("first", "second"):
            output, returncode = boot(args.iso, swtpm, state, label)
            print(f"--- {label} boot (exit={returncode}) ---")
            print(output)
            values = counter_values(output, returncode)
            if values is None:
                print(f"FAIL: TPM proof not complete on the {label} boot (exit={returncode})")
                return 1
            boots.append(values)
    if not validate_two_boots(*boots):
        print(f"FAIL: NV counter did not persist across boots: {boots}")
        return 1
    print("PASS: QEMU tpm-tis declared by TPM2, its five FIFO localities owned against ECAM, "
          "locality 0 identity read through a read-only uncached window, TPM2_GetRandom(8) "
          "answered through the TIS FIFO, and the anti-rollback NV counter created on the first "
          "boot, found with the same value on the second and counted on by one")
    return 0


if __name__ == "__main__":
    sys.exit(main())
