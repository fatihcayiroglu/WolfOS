# ADR-0150: Firmware records can only come from their parsers

Status: Proposed (draft PR, stacked on ADR-0149)

## Context

The DMA admission path decides from records that describe firmware
tables: `Sdt` (an ACPI system description table), `DmarUnit` (a VT-d
remapping unit from DMAR) and `IvrsHardwareBlock` (an AMD-Vi IVHD block
from IVRS). Their fields were `pub`, so any kernel code could build one
with a struct literal: a remapping unit at an arbitrary register base,
an IVHD block that claims `INCLUDE_ALL`, or an `Sdt` whose signature and
bytes never passed the checksum. That is caller-asserted evidence: the
isolation decision could rest on values no firmware table ever held.

## Decision

1. The fields of `Sdt`, `DmarUnit` and `IvrsHardwareBlock` are private.
   Outside `acpi_tables.rs`, the only way to obtain one is through the
   parsers (`parse_sdt`, the DMAR unit iterator and the IVRS hardware
   iterator), which validate length, checksum and structure first.
2. Each record gets `const fn` getters with the old field names, so the
   boot walk reads the same values as before. `Sdt` exposes only
   `signature()`; no caller needs the raw bytes outside the module.
3. The host tests include `acpi_tables.rs` as a child module and still
   read fields directly; the getter impl blocks carry
   `#[cfg_attr(test, allow(dead_code))]` for that reason only.

## Evidence

- A struct literal for `IvrsHardwareBlock` placed in `acpi_walk.rs`
  fails to compile with `E0451` (private fields). A compile-fail check
  cannot live in the host test binary, so this was run by hand and the
  probe removed; reviewers can repeat it.
- Kernel builds: default, `qemu-iommu-smoke`, `qemu-amdvi-smoke` and
  `qemu-tpm-tis-smoke` produce the same warning counts as before.
- 231 host tests pass; `make test` passes. No test was changed.
- No serial marker changes, so every existing QEMU smoke validator
  applies unchanged; CI on this branch is the emulator evidence.

## Consequences

- Records that other records are derived from (`DmarClaim`,
  `IvrsClaim`, the isolation groups) still have public fields. They are
  only produced by functions that take a sealed record, but a later step
  should seal them too, so the whole chain from firmware bytes to an
  isolation group is parser-only.
- Production DMA stays denied: this removes one way to forge evidence,
  it does not add any.
