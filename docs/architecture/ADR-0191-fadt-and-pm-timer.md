# ADR-0191: The FADT's PM timer, checked read-only (WolfPower)

Status: proposed (draft PR, awaiting human review)

## Context

WolfPower needs a platform timer it can check against firmware's claims.
The ACPI PM timer is the one every non-hardware-reduced x86 PC declares in
the FADT. The PM1 control blocks, the reset register and the DSDT are
already decoded by `acpi_power` on `feat/acpi-s5-poweroff` (#461) and
`feat/acpi-reset` (#462). Those branches sit on `integration/p0-backlog`,
not on this chain, so this ADR adds only the PM timer and repeats none of
that work.

## Decision

- `acpi_tables::fadt` (`kernel/src/acpi_fadt.rs`) reads only the PM timer
  from a checksummed FACP. It uses the ACPICA `struct acpi_table_fadt`
  layout (`refs/linux-v6.12/actbl.h`, packed): `PM_TMR_BLK` at 76,
  `PM_TMR_LEN` at 91, `flags` at 112 and `X_PM_TMR_BLK` at 208. A table
  shorter than 116 bytes is refused, and fields past the table's length
  count as absent.
- The 32-bit port field and the extended GAS must agree on the address,
  the GAS bit width must equal the length, the bit offset must be zero and
  the space must be system I/O or system memory. `PM_TMR_LEN` must be 4.
  Otherwise the timer is refused with a reason; WolfOS does not guess.
  The width is 32 bits with `ACPI_FADT_32BIT_TIMER`, else 24. A
  hardware-reduced FADT has no PM timer.
- `acpi_pm_timer` reads a four-byte system I/O timer: three samples, each
  taken once the masked value changes, at most a million reads each. Both
  steps must be non-zero, under half the range, and add up modulo the
  width. A stopped or backward timer stops the boot. A timer in memory is
  reported and not read. Nothing is written.
- The boot walk prints `WOLFOS_ACPI_FADT_OK ... pm_timer=io:0x.../4
  timer_bits=24` and `WOLFOS_ACPI_PM_TIMER_OK ... rate=unverified writes=0`.
  A missing, invalid or duplicated FADT is reported and does not stop the
  boot.
- `scripts/acpi_fadt_evidence.py` (used by `smoke.py`, tested in
  `make test`) requires the q35 values from QEMU 8.2.2: revision 3,
  244 bytes, flags 0x84a5, and a 24-bit, 4-byte timer at a 128-byte-aligned
  PM base + 8. The base itself comes from firmware, so it is not pinned.

## Evidence sources

- QEMU 8.2.2: `build_fadt` (`aml-build.c`), `init_common_fadt_data`
  (`acpi-build.c`), `acpi_pm_tmr_*` (`core.c`), ICH9 PM I/O (`ich9.h`,
  `ich9.c`, `lpc_ich9.c`) and the flag bits (`acpi-defs.h`).
- Linux 6.12: `actbl.h`, `actypes.h`, `acpi_pmtmr.h` and
  `drivers/clocksource/acpi_pm.c`.
- All saved under `/mnt/project-files/wolfos/refs` with SHA256SUMS.

## Not claimed

- The 3.579545 MHz rate, which needs a calibrated reference clock.
- Physical hardware. The QEMU result is emulator evidence only.
- Reading a memory-space PM timer.
- Anything #461/#462 own. When both land, these PM timer fields should
  fold into `acpi_power::Fadt` so that there is one FADT decoder.
