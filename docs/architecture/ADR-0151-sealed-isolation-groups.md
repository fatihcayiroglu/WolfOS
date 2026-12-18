# ADR-0151: Isolation groups can only come from the firmware resolvers

Status: Proposed (draft PR, stacked on ADR-0150)

## Context

ADR-0150 sealed the parsed firmware records (`Sdt`, `DmarUnit`,
`IvrsHardwareBlock`) and recorded the gap that the records derived from
them were still public: `DmarClaim`, `IvrsClaim`, `DmarIsolationGroup`
and `IvrsIsolationGroup`. Those are what the DMA validators consume
(`FirmwareIsolationGroup::from_dmar` / `from_ivrs`). With public fields,
kernel code could hand the validators a group marked `group_complete`
with any member list, which is caller-asserted isolation evidence.

## Decision

1. The fields of the four types are private. In kernel builds they are
   produced only by the resolvers in `acpi_tables.rs`
   (`dmar_isolation_group`, `ivrs_isolation_group`), which walk sealed
   records.
2. `const fn` getters with the old field names replace the reads in
   `group_audit.rs`. `members()` returns the whole fixed array by
   reference, so the existing `[..member_count()]` bounds checks are
   unchanged.
3. Host tests in sibling modules (`dma_validator.rs`, `group_audit.rs`)
   build fixtures through `#[cfg(test)] pub(crate) fn for_test`
   constructors. These do not exist in any kernel build, so production
   code has no constructor outside the resolvers.

## Evidence

- A `DmarClaim` struct literal in `acpi_walk.rs` fails a
  `qemu-iommu-smoke` kernel build with E0451; the probe was run by hand
  and removed.
- Kernel warning counts unchanged: default 357, `qemu-iommu-smoke` 288,
  `qemu-amdvi-smoke` 290, `qemu-tpm-tis-smoke` 288.
- 231 host tests pass and `make test` passes. The five fixture sites
  were rewritten to the test constructors with the same values; no
  assertion changed.
- No serial marker changes; CI on this branch is the emulator evidence.

## Consequences

The chain from firmware bytes to a `FirmwareIsolationGroup` is now
parser-only in kernel builds. Production DMA stays denied; this closes a
way to forge evidence and adds none.
