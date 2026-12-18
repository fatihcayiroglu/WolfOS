# ADR-0154: An invalidation is accepted only for tables the IOMMU actually walks for the device

Status: Proposed (draft PR, stacked on ADR-0153)

## Context

ADR-0153 made both invalidation producers consume `DmaTablesApplied`,
proof that a ledger request was applied to a set of DMA page tables. The
token records the tables' root, but nothing checked that the IOMMU uses
that root for the request's device. A caller could apply the change to a
shadow copy of the tables, flush, and have the ledger record a revoke
while the tables the hardware walks still mapped the range.

## Decision

1. `invalidate_amdvi_domain` takes the `AmdViDeviceTable`. Before any
   command enters the ring it requires that the table's base-register
   value equals the device-table base in the verified `AmdViBasesVerified`
   token (which the producer already reads back from the unit), that the
   table belongs to the owner's segment, and that the entry for the
   request's device routes the request's domain to the applied tables'
   root (`AmdViDeviceTable::routes`: an exact `install_translation`
   encoding with any non-empty permission set).
2. `flush_vtd_domain_iotlb` takes the `VtdRootTable` and the
   `VtdContextTable`. Before the IOTLB write it requires that the root
   table is the one the verified `VtdRootTableVerified` token names (and
   whose RTADDR the producer reads back), that both tables belong to the
   owner's segment, that the root entry for the request's bus names this
   context table, and that the context entry for the request's
   device/function routes the request's domain to the applied tables'
   root.
3. A mismatched table address or segment refuses with
   `BasesVerificationFailed`; a missing or different route refuses with
   `MappingMismatch`. Neither writes a register or a command.
4. Both QEMU proofs pass their live structures. The VT-d proof keeps the
   root and context tables borrowed through the revocation instead of
   dropping them after setup. Serial markers are unchanged.

## Evidence

- Host tests (`driver-security-tests`, 241 pass, 2 new): five VT-d cases
  (wrong root table, other domain, other table root, bus not routed,
  other function) and five AMD-Vi cases (device table at another
  address, other domain, other table root, other function, and a
  read-only entry that still routes) each refuse with no write, or
  succeed. Existing producer tests run through helpers that build a
  matching path, so each earlier check is still tested on its own.
- Mutation check: 6 of 6 hand mutations caught.
- Kernel builds: default 357, qemu-iommu-smoke 288, qemu-amdvi-smoke
  290, qemu-tpm-tis-smoke 288 warnings, all unchanged. `make test`
  passes.
- QEMU evidence comes only from CI on this PR (emulator, not physical
  hardware).

## Limits

- The check reads the kernel's own copy of the tables; it proves the
  kernel published this path, not that the IOMMU has no stale cached
  context or DTE. Those caches are invalidated by the existing
  context-cache and INVALIDATE_DEVTAB_ENTRY steps.
- Production DMA stays denied; `DmaIsolationEvidence::denies_all()` is
  untouched.
