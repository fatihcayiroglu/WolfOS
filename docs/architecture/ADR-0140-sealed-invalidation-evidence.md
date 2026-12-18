# ADR-0140: DMA invalidation completion needs sealed flush evidence

## Status

Accepted. Host tests cover the producer and the policy ledger; the
VT-d QEMU smoke (`make qemu-iommu-smoke`, q35 + intel-iommu) is the
emulator evidence. Not physical hardware. AMD-Vi has no producer yet.

## Context

`DmaDomain::record_invalidation_complete` took an `InvalidationRequest`
and believed it. The module said so itself: it did not "prove that a
caller actually completed a flush". Any code holding a pending publish
could mark it active, and any code holding a pending revoke could
release the physical range, without a single IOTLB command. The VT-d
smoke did flush, but in smoke-local code the ledger never saw.

## Decision

- `iommu_backend::flush_vtd_domain_iotlb(owner, root, regs, request,
  max_polls)` is the only producer of `VtdDomainIotlbFlushed`. Its
  fields are private, it is neither `Clone` nor `Copy`, and it carries
  the exact `InvalidationRequest` it was minted for.
- Before any write it requires: a non-zero poll budget; a live
  `VtdUnitOwner`; an accessor for that owner's unit; a current root
  token for that owner; GSTS with TES and RTPS set and QIES clear (no
  register-based invalidation while queued invalidation is on); RTADDR
  equal to the token's root table; CAP.ND not reserved and the domain
  id inside `2^(4+2*ND)`; an ECAP.IRO that does not put the IOTLB
  register over the VERSION..FSTS block; IVT clear.
- It writes IVT | domain-selective IIRG | DID once at ECAP.IRO*16+8,
  polls for IVT to clear within the budget, and accepts IAIG domain or
  global. IAIG 00 (not performed) and 11 (page-selective) are refused.
  Encodings were cross-checked against QEMU 8.2.2
  `intel_iommu_internal.h` and `vtd_iotlb_flush`, kept in the project
  reference set; no encoding was inferred from a capability value.
- `record_invalidation_complete` now takes the evidence by value. The
  request inside must be this domain's current pending request (same
  domain id, instance, slot, generation and attempt), so evidence for
  another domain, another instance reusing the id, or an older attempt
  is refused and changes nothing. One flush completes one request.
- Host tests use a `#[cfg(test)]` fixture constructor; it is not in the
  kernel build. The backend's own tests drive the real producer over a
  register model, including a mutation set (accept IAIG 00, skip QIES,
  skip the unit check, ignore timeout, wrong DID) that each fail a test.
- The VT-d smoke completes both the publish and the revoke through the
  producer and prints
  `WOLFOS_QEMU_IOMMU_IOTLB_EVIDENCE domain=1 publish=… revoke=… sealed=1 caller_asserted=0`
  before the stale-translation fault proof; the validator requires it
  exactly once and in that order.

## Consequences

- No caller can complete a DMA publish or revoke on its own word: the
  ledger now moves only on a flush this OS issued after the request
  existed and hardware reported complete.
- Not yet proven: that the page-table change happened before the flush
  (the ledger does not own the tables), drain of in-flight DMA (DR/DW
  are not requested), that the flushed unit is the one serving the
  device (the domain does not record its unit), queued-invalidation
  units (refused, not supported), and AMD-Vi (`INVALIDATE_IOMMU_PAGES`
  + `COMPLETION_WAIT` producer still to come). Production DMA stays
  denied.
