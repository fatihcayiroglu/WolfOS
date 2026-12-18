# ADR-0201: One decoder for the ACPI HPET table

Status: proposed (draft PR, awaiting human review)

## Context
The integration candidate (#549) carried two readers of the same 56-byte
ACPI HPET table, each slicing the bytes itself:

- `parse_hpet` (EVREN / ECAM fencing): returns the block base so its
  1 KiB register window is kept clear of other mappings.
- `parse_hpet_timer_block` (#443 HPET AP timer proof): returns the whole
  `HpetTable` for programming the comparators.

Two byte-level readers of one layout can drift: a fix to an offset or a
length check in one would silently miss the other.

## Decision
`decode_hpet` is now the only code that reads HPET table bytes. It checks
the signature and that at least `HPET_TABLE_LEN` bytes exist, and returns
the address space and an `HpetTable`. It judges nothing else.

The two policies stay separate and unchanged:

- fencing (`parse_hpet`): system memory, non-zero base, 1 KiB window below 2^64;
- programming (`parse_hpet_timer_block`): system memory, non-zero,
  page-aligned, below 2^52, and a block ID naming a vendor and a revision.

Layout source is unchanged: `refs/linux-v6.12/actbl1.h`
(`struct acpi_table_hpet`). No encodings were inferred.

## Evidence
- Existing tests for both readers pass unmodified.
- New test `every_programmable_hpet_block_is_also_fenced_at_the_same_base`
  sweeps lengths, address spaces, bases and block IDs and asserts that any
  block accepted for programming is also fenced at the same base, and that
  short tables fail both readers.
- Host tests only; emulator validation comes from the existing
  hpet-ap-timer and ECAM/HPET aliasing smokes in CI. No hardware claim.
