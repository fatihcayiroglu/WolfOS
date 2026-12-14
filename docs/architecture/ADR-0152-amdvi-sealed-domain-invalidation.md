# ADR-0152: AMD-Vi domain invalidation completes the DMA ledger only with sealed, family-bound evidence

Status: Proposed (draft PR, stacked on ADR-0151)

## Context

ADR-0140 made `DmaDomain::record_invalidation_complete` accept only
sealed evidence, `VtdDomainIotlbFlushed`, minted by the VT-d register
invalidation path after the hardware reported completion. AMD-Vi had no
equivalent producer, so an AMD-Vi domain could not complete a publish or
revoke through the ledger at all, and the AMD-Vi QEMU proof submitted
`INVALIDATE_IOMMU_PAGES` / `INVALIDATE_IOMMU_DOMAIN` outside the ledger.
The ledger also did not record which IOMMU family a domain belongs to, so
nothing stopped VT-d evidence from completing a request for an AMD-Vi
endpoint that happened to share a register base value.

## Decision

1. `invalidate_amdvi_domain` in `iommu_backend.rs` is the only producer
   of `AmdViDomainInvalidated`. It refuses before writing anything unless
   the unit owner is live, the register window, the request and the
   owner name the same unit, the domain id is nonzero, the
   `AmdViBasesVerified` token is bound to this owner, the command ring is
   the one the token verified and its base registers read back as the
   token says, the unit is responsive with IommuEn, CmdBufEn and
   CmdBufRun set, the ring is drained (HEAD == TAIL == ring tail), and
   the completion address is nonzero, 8-byte aligned and inside the
   unit's physical width. It then clears the completion word, queues
   `INVALIDATE_IOMMU_PAGES` for the whole domain followed by
   `COMPLETION_WAIT` with a store, publishes TAIL, and mints evidence only
   when HEAD reaches the new tail and the completion word holds the
   marker within a bounded poll budget. A timeout returns
   `EnableTimeout` and no evidence.
2. The command encodings are the ones already cross-checked in this
   file against QEMU 8.2.2 and covered by host encoding tests. No new
   register or command encoding is introduced, and nothing is inferred
   from capability values.
3. `AmdViDomainInvalidated` is `#[must_use]`, not `Clone`, has private
   fields and no constructor outside the producer, except a
   `#[cfg(test)]` host fixture.
4. `DmaDomain` records its `IommuFamily` from the endpoint's firmware
   claim (DMAR claims are Intel VT-d, IVRS claims are AMD-Vi).
   `record_invalidation_complete` takes `impl Into<InvalidationEvidence>`
   and refuses evidence from the other family, in addition to the
   existing request and register-base checks.
5. The AMD-Vi QEMU proof threads the IVRS-resolved `TranslatedEndpoint`
   into `prove_dma_revocation`, builds a one-mapping `DmaDomain` with a
   domain id leased from the unit, and completes the publish and the
   revoke only through `invalidate_amdvi_domain`. The revoke is started
   in the ledger (`unmap`) before the page-table leaf is cleared, and the
   proof requires the released range to be the target frame and the
   policy to deny both read and write afterwards.
   `scripts/qemu_amdvi_smoke.py` requires exactly one sealed publish,
   one sealed revoke and one ledger summary, ordered publish, stale
   hazard, revoke, ledger, stale rejection.

## Evidence

- Host tests (`driver-security-tests`, 235 pass): evidence completes
  exactly its request; evidence never crosses families; 15 refusal cases
  write nothing to the unit; stalled ring, lost completion store and
  stuck HEAD time out without evidence.
- Mutation check: 20 of 20 hand mutations of the producer and the family
  check were caught.
- All four kernel flavours build with unchanged warning counts.
- QEMU evidence comes only from CI on this PR; no local QEMU run was
  possible (Limine download blocked by the sandbox proxy). This is
  emulator evidence, not physical hardware evidence.

## Consequences

- Production DMA stays denied. This ADR adds a ledger path for AMD-Vi
  units the kernel owns; it does not satisfy the other gates in
  `DmaIsolationEvidence::denies_all()`.
- The observer IOVA in the QEMU proof deliberately aliases the revoked
  frame and stays outside the ledger, because the ledger refuses
  physical aliases.
- Per-page AMD-Vi invalidation through the ledger is not added; the
  producer always flushes the whole domain, which is the conservative
  choice.
