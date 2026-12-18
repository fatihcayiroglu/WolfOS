#!/usr/bin/env python3
"""QEMU tpm-crb TPM backed by swtpm: the CRB command transport (ADR-0163).

QEMU declares the TPM in a TPM2 table with start method 7 (CRB) and the
control area at 0xfed40040, so the kernel owns that page in its ECAM
ownership check, derives the locality-0 page 0xfed40000 from it, maps it
writable, uncached and NX, and drives the CRB protocol of Linux v6.12
drivers/char/tpm/tpm_crb.c: request locality 0, cmdReady, check
INTF_ID's interface type and that both buffers lie in the owned page,
TPM2_GetRandom(8) (TPM2_Startup(CLEAR) first only on TPM_RC_INITIALIZE),
goIdle and relinquish. A second session runs the anti-rollback NV counter
(ADR-0149) over the same transport. The VM boots twice against the same
swtpm state: the second boot must find the counter the first left and
count on from it.

Expected buffer layout comes from QEMU 8.2.2 hw/tpm/tpm_crb.c
(tpm_crb_reset: one shared buffer at base + 0x80, 0xf80 bytes), saved
under refs/tpm/. Emulator evidence only, not physical hardware.
"""
from pathlib import Path
import argparse
import re
import shutil
import sys
import tempfile

from qemu_tpm_tis_smoke import boot

TPM2 = "WOLFOS_ACPI_TPM2 status=declared interface=crb address=0xfed40040 trust=0"
# Local APIC, the one I/O APIC, QEMU's one HPET block and the CRB page.
OWNERSHIP = "WOLFOS_ACPI_MCFG_OWNERSHIP status=clear windows=4 iommu_units=0 hpet_blocks=1 tpm=crb_control"
LAYOUT = ("WOLFOS_TPM_CRB_LAYOUT base=0xfed40000 control_area=0xfed40040 interface=crb_active"
          " cmd=0x80 cmd_size=0xf80 rsp=0x80 rsp_size=0xf80 shared=1")
COMMAND = re.compile(
    r"WOLFOS_TPM_CRB_COMMAND cc=0x17b rc=0x0 requested=8 bytes=8 nonzero=1"
    r" startup=(sent|not_needed) idle=1 released=1"
)
NV_COUNTER = re.compile(
    r"WOLFOS_TPM_NV_COUNTER index=0x01010057 defined=(created|existing) before=(none|\d+)"
    r" first=(\d+) second=(\d+) older_refused=1 current_admitted=1 transport=crb released=1"
)
FAILURES = ("WOLFOS_TPM_CRB_FAIL", "WOLFOS_TPM_TIS_FAIL", "WOLFOS_PANIC", "WOLFOS_ERROR")


def only(lines: list[str], prefix: str):
    found = [i for i, line in enumerate(lines) if line.startswith(prefix)]
    return found[0] if len(found) == 1 else None


def counter_values(output: str, returncode: int):
    """(defined, before, first, second) from one good boot, else None."""
    lines = output.splitlines()
    if returncode != 33 or any(line.startswith(FAILURES) for line in lines):
        return None
    if lines.count(TPM2) != 1 or lines.count(OWNERSHIP) != 1:
        return None
    layout = only(lines, "WOLFOS_TPM_CRB_LAYOUT")
    command = only(lines, "WOLFOS_TPM_CRB_COMMAND")
    counter = only(lines, "WOLFOS_TPM_NV_COUNTER")
    if layout is None or command is None or counter is None:
        return None
    if not (max(lines.index(TPM2), lines.index(OWNERSHIP)) < layout < command < counter):
        return None
    if lines[layout] != LAYOUT or COMMAND.fullmatch(lines[command]) is None:
        return None
    match = NV_COUNTER.fullmatch(lines[counter])
    if match is None:
        return None
    defined, before_text, first_text, second_text = match.groups()
    before = None if before_text == "none" else int(before_text)
    first, second = int(first_text), int(second_text)
    if second != first + 1 or (before is not None and first != before + 1):
        return None
    return defined, before, first, second


def validate(output: str, returncode: int) -> bool:
    return counter_values(output, returncode) is not None


def validate_two_boots(first_boot, second_boot) -> bool:
    if first_boot is None or second_boot is None:
        return False
    defined1, before1, _, second1 = first_boot
    defined2, before2, _, _ = second_boot
    return (defined1 == "created" and before1 is None
            and defined2 == "existing" and before2 == second1)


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
    with tempfile.TemporaryDirectory(prefix="wolfos-tpm-crb-") as directory:
        state = Path(directory)
        boots = []
        for label in ("first", "second"):
            output, returncode = boot(args.iso, swtpm, state, label, device="tpm-crb")
            print(f"--- {label} boot (exit={returncode}) ---")
            print(output)
            values = counter_values(output, returncode)
            if values is None:
                print(f"FAIL: CRB proof not complete on the {label} boot (exit={returncode})")
                return 1
            boots.append(values)
    if not validate_two_boots(*boots):
        print(f"FAIL: NV counter did not persist across boots: {boots}")
        return 1
    print("PASS: QEMU tpm-crb declared by TPM2 with its control area page owned against ECAM, "
          "both CRB buffers checked inside that page, TPM2_GetRandom(8) answered through the CRB "
          "with goIdle and relinquish, and the anti-rollback NV counter created on the first boot, "
          "found with the same value on the second and counted on by one")
    return 0


if __name__ == "__main__":
    sys.exit(main())
