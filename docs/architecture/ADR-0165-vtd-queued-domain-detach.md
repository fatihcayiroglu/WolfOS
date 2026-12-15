# ADR-0165: Detach a retired VT-d domain through the invalidation queue

Status: Proposed (draft PR, stacked on ADR-0164)

## Context

ADR-0156 detaches a retired domain's device: clear the context entry,
invalidate the context cache globally through CCMD, then the domain's
IOTLB through the IOTLB register, and only then hand the allocator
`VtdDomainDetached` so it can free the id. QEMU ignores both registers
while queued invalidation is on (`vtd_handle_ccmd_write`,
`vtd_handle_iotlb_write`), so `detach_vtd_domain` refuses such a unit.
ADR-0164 made translation possible with IR (and so QI) live, which left
the domain lifecycle without a way to end there: an id could be leased
but never freed.

## Decision

1. `vtd_ir::vtd_cc_global()` encodes a global context-cache
   invalidation descriptor.
2. The register detach's pre-access checks move into
   `vtd_detach_preflight` (budget, VT-d target, live owner, accessor and
   target on the owned unit, root token, verified root and context path
   whose entry routes the device to the target id and table root).
   `detach_vtd_domain` behaves as before.
3. `detach_vtd_domain_queued` runs the same preflight, binds the owner
   to `unit`, and checks the IR token. Before touching the entry it needs
   GSTS exactly TES, RTPS, QIES, IRTPS and IRES; RTADDR, IRTA and IQA
   reading back the tokens; CAP.ND bounding the id; and FSTS.IQE clear.
   Then it clears the entry and reads it back absent, queues the global
   context-cache invalidation with a status-write wait and waits for it,
   then queues the domain IOTLB invalidation (DR/DW as CAP allows) with
   its own wait. GSTS must read the same afterwards.
4. The two invalidations are separate submissions, so the context cache
   is known clean before the IOTLB flush, the same order the register
   detach keeps.
5. `VtdDomainDetached` gains `queued()`. Any refusal after the entry was
   cleared returns no evidence: the device stays blocked and the id stays
   leased.

## Sources for the encodings

- QEMU v8.2.2 `hw/i386/intel_iommu_internal.h` (project reference set):
  `VTD_INV_DESC_CC` 0x1, `VTD_INV_DESC_CC_G` 3<<4,
  `VTD_INV_DESC_CC_GLOBAL` 1<<4, `VTD_INV_DESC_CC_RSVD`
  0xfffc00000000ffc0. Semantics: `vtd_process_context_cache_desc`
  (reserved bits or a non-zero high quadword refused, granularity 0
  refused).
- Linux v6.12 `drivers/iommu/intel/iommu.h` (reference set):
  `QI_CC_TYPE` 0x1, `QI_CC_GRAN(DMA_CCMD_GLOBAL_INVL)` =
  (1<<61) >> (61-4) = 1<<4.
- The IOTLB descriptor is ADR-0164's.

## Evidence

- Host tests: 279 pass (5 new). The QEMU-following fake gains
  `vtd_process_context_cache_desc` and records the order of processed
  descriptors. The end-to-end test shows the register detach refused
  with the entry kept, then the queued detach clearing the entry and
  queuing CC, wait, IOTLB, wait in that order.
- Refusals: 9 bad inputs with zero register accesses and the entry kept;
  11 unit states refused with the entry kept and IQT unmoved; 6 failures
  after the clear, each leaving the entry cleared and returning no
  evidence.
- New register-detach case: an accessor for another unit is refused
  before any write. Removing that check had survived mutation before
  this change.
- Mutations: 10 of 11 caught. Survivor: the absent readback after
  `remove_second_level`, unreachable in tests as in the register path.
  The preflight accessor check is also enforced by `vtd_owner_binds` in
  the queued path; the register-path test now catches its removal.
- Kernel builds: 357 / 288 / 290 / 288 / 326 warnings, all unchanged.
  `make test` passes.
- Host-test evidence only. No QEMU or physical-hardware run.

## Limits

- Global context-cache invalidation; device-selective is a performance
  refinement.
- No kernel caller yet; the VT-d QEMU smoke does not run this sequence.
- Production DMA stays denied.
