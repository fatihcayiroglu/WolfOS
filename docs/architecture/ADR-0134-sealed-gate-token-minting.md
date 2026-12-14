# ADR-0134: Mint DMA gate tokens only from sealed producers

## Status

Accepted. This tightens the code that mints DMA evidence and adds no
new runtime path. `validate_*` still has no production caller, AMD-Vi
still has no interrupt-remapping producer, and production DMA stays
denied.

## Context

`dma_proof`'s five gate tokens (tables, unit enable, interrupt
remapping, isolation group, mappings) had one constructor each:
`validate(done, required)`, taking bare counts. `dma_validator` fed
those counts from sealed evidence (`OsEnabledUnits`,
`OsRemappedInterrupts`, `audit_group`'s count). However, any code in
the `driver_security` subtree could still mint a complete token from
two equal numbers. The guarantee was a convention among callers. The
type system did not enforce it.

## Decision

- The count constructors (`validate`) are compiled only for host
  tests. The kernel build has no way to mint a gate token from bare
  counts. That this holds is shown by the kernel builds (default,
  qemu-iommu-smoke and qemu-amdvi-smoke) compiling with it removed.
- `UnitEnableProof::from_units(&OsEnabledUnits)` and
  `InterruptRemapProof::from_remap(&OsRemappedInterrupts)` read the
  counts out of the sealed tokens and refuse a token that is no longer
  current.
- `audit_group` now returns an `AuditedGroup` (segment and member
  count, private fields, built only by the audit) instead of a `u32`.
  `GroupIsolationProof::from_audit` is the only kernel constructor, so
  the group gate's segment and count both come from a passed audit.
- Tables and mappings keep a count (`from_audited`), because they are
  measured by `contains_*` readbacks inside `dma_validator` and no
  token type carries them yet. This residual is recorded here and in
  the code.

## Consequences

- Three of the five gates can no longer be minted from caller counts
  in a kernel build. The other two are minted from counts measured in
  one file.
- Mutation: 5 of 5 mutants killed (currency checks dropped, enabled or
  remapped replaced by declared, a zero tables count accepted).
- Next: seal the tables and mappings counts behind audit tokens from
  `iommu_backend`, and give `validate_*` a production caller only when
  every gate has a real producer.
