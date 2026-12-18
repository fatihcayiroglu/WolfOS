"""ADR-0191: the FADT PM timer lines a q35 smoke boot must print.

Expected values come from QEMU 8.2.2 (refs/qemu-v8.2.2): build_fadt in
aml-build.c writes a revision 3, 244-byte FACP; init_common_fadt_data in
acpi-build.c puts the 24-bit PM timer (4 bytes) at the PM I/O base + 8; the
flags are WBINVD | PROC_C1 | SLP_BUTTON | RTC_S4 | RESET_REG_SUP |
USE_PLATFORM_CLOCK (bit numbers from acpi-defs.h) = 0x84a5 with at most
eight CPUs. The PM I/O base itself is programmed by firmware, so only its
ICH9 alignment (ICH9_PMIO_SIZE = 128, ich9.h) is checked, through the timer
at base + 8.
"""
from __future__ import annotations

import re

FADT_OK = re.compile(
    r"WOLFOS_ACPI_FADT_OK revision=3 length=244 flags=0x84a5 hw_reduced=0 "
    r"pm_timer=io:0x([0-9a-f]{1,4})/4 timer_bits=24"
)
PM_TIMER_OK = re.compile(
    r"WOLFOS_ACPI_PM_TIMER_OK port=0x([0-9a-f]{1,4}) bits=24 advanced=1 forward=1 "
    r"reads=(\d+) rate=unverified writes=0"
)
FORBIDDEN = ("WOLFOS_ACPI_FADT status=", "WOLFOS_ACPI_PM_TIMER status=", "WOLFOS_ACPI_PM_TIMER_ERROR")
PMIO_SIZE = 128


def validate_fadt_evidence(output: str) -> str | None:
    """None when the FADT evidence is complete, else why it is not."""
    lines = [line.strip() for line in output.splitlines()]
    for marker in FORBIDDEN:
        if any(line.startswith(marker) for line in lines):
            return f"unexpected {marker!r} line"

    def only(prefix: str) -> tuple[int, str] | None:
        found = [(i, line) for i, line in enumerate(lines) if line.startswith(prefix)]
        return found[0] if len(found) == 1 else None

    fadt = only("WOLFOS_ACPI_FADT_OK ")
    timer = only("WOLFOS_ACPI_PM_TIMER_OK ")
    madt = only("WOLFOS_ACPI_MADT_OK ")
    if None in (fadt, timer, madt):
        return "each FADT, PM timer and MADT line must appear exactly once"
    if not madt[0] < fadt[0] < timer[0]:
        return "FADT lines out of order"
    fadt_match = FADT_OK.fullmatch(fadt[1])
    if fadt_match is None:
        return f"FADT line differs from QEMU q35: {fadt[1]!r}"
    pm_timer = int(fadt_match.group(1), 16)
    base = pm_timer - 8
    if base <= 0 or base % PMIO_SIZE != 0:
        return f"PM timer {pm_timer:#x} is not at a 128-byte aligned ICH9 PM base + 8"
    timer_match = PM_TIMER_OK.fullmatch(timer[1])
    if timer_match is None:
        return f"PM timer line invalid: {timer[1]!r}"
    if int(timer_match.group(1), 16) != pm_timer:
        return "PM timer read at a port other than the FADT's"
    if not 2 <= int(timer_match.group(2)) <= 2_000_000:
        return "PM timer read count outside 2..2000000"
    return None
