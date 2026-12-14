# ADR-0153: An IOMMU invalidation can only follow the page-table change it publishes or revokes

Status: Proposed (draft PR, stacked on ADR-0152)

## Context

ADR-0140 and ADR-0152 made the DMA ledger accept a publish or revoke only
with sealed evidence that the hardware finished a domain invalidation.
Nothing tied that invalidation to the page tables. A caller could flush
first and clear the leaf afterwards, or never clear it at all, and the
ledger would still record the range as revoked while the device kept a
valid translation that the next table walk would reload. This was the
open "PTE-before-flush ordering" item recorded with ADR-0140.

## Decision

1. `DmaPageTables::apply(request)` is the only producer of the sealed
   `DmaTablesApplied` token. It refuses, before changing any entry, a
   request for another device, a request whose IOMMU family does not
   match the table encoding (VT-d second level for Intel, AMD-Vi mode 4
   for AMD), an empty or unaligned range, and a revoke unless every
   4-KiB leaf of the range is exactly the published one. A publish maps
   every page; if the tables run out part way, it removes the leaves it
   wrote. Both kinds read the walk back before minting the token.
2. `InvalidationRequest` now carries the `IommuFamily` of the domain that
   issued it.
3. `flush_vtd_domain_iotlb` and `invalidate_amdvi_domain` take
   `DmaTablesApplied` instead of a bare request, and refuse a token made
   from the other family's table encoding before any register write. So
   the type system orders the work: ledger request, table change,
   invalidation, ledger completion.
4. Both QEMU proofs now publish and revoke their ledgered mapping through
   `apply`. In the AMD-Vi proof the stale-translation hazard is produced
   by applying the revoke, so the leaf that is cleared is the one the
   ledger revoked. Serial markers are unchanged.

## Evidence

- Host tests (`driver-security-tests`, 239 pass, 4 new): publish then
  revoke of a two-page range leaves an unrelated mapping untouched;
  device, family and leaf mismatches refuse with no entry changed; a
  publish that runs out of tables removes its own leaf; both producers
  refuse the other family's tables with no write.
- Mutation check: 7 of 8 hand mutations caught. The survivor removes
  `apply`'s own device check, which `map_page` and `contains_mapping`
  repeat, so the refusal still happens.
- Kernel builds: default 357, qemu-iommu-smoke 288, qemu-amdvi-smoke
  290, qemu-tpm-tis-smoke 288 warnings, all unchanged. `make test`
  passes.
- QEMU evidence comes only from CI on this PR (emulator, not physical
  hardware).

## Limits

- The token records the table root, but the producers do not yet check
  that the live VT-d context entry or AMD-Vi DTE points at that root.
  That binding is the next step.
- Production DMA stays denied; `DmaIsolationEvidence::denies_all()` is
  untouched.
