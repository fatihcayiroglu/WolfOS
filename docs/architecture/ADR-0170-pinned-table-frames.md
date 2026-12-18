# ADR-0170: Pin a domain's table frames until its id is released

Status: Proposed (draft PR, stacked on ADR-0169)

## Context

ADR-0169 proves that each audited table page is the frame its physical
address names and that the frame allocator holds it now. It does not
stop the frame's owner from giving it back while the IOMMU can still
walk it. A freed second-level page reused for anything else would let
a device's translation follow whatever the new owner writes there.

The domain lifecycle already has the moment the frames stop being
reachable. A domain id goes back to its allocator only with detach
evidence (ADR-0156): the device's context entry (VT-d) or device-table
entry (AMD-Vi) is gone and the unit's context and translation caches
were flushed afterwards. The allocator's `DomainIdReleased` receipt
(ADR-0158) names exactly that retirement.

## Decision

1. `TablePageSource` (an `unsafe` trait) hands out table pages with
   the physical frame behind each, and takes frames back, refusing a
   frame it does not hold as allocated. The kernel's source is
   `pmm::KernelFrames`: a fresh PMM frame reached at the PMM's HHDM
   offset, given back with `free_frame`.
2. `PinnedTableFrames<N>` takes `N` zeroed pages for one domain, named
   by its `DetachTarget`. All or nothing: a short source gets the pages
   already taken back (they were never published); a source that
   repeats a frame or a page object, or hands out an address that is
   not a page, has the earlier pages given back and the bad one kept
   out, since giving it back could free a frame another page still is.
3. `pages_mut` lends the pages for building tables; while any table
   borrows them, the set cannot be released or moved.
4. `release` gives the frames back only for a `DomainIdReleased`
   receipt naming the same target (allocator, instance, unit, family,
   device and id). Any other receipt returns the set unchanged. A set
   dropped without its receipt keeps its frames out of the allocator
   for good: a frame the IOMMU might still reach is never reused.
5. The VT-d QEMU smoke's translation-under-IR stage now creates its
   domain first, takes its four second-level frames as
   `PinnedTableFrames` for that domain, and releases them with the
   receipt it gets once the domain is detached and its id released.
   `WOLFOS_QEMU_IOMMU_QI_DOMAIN_RETIRED` gains
   `table_frames_released=4`, which the checker requires.

No register is read or written that was not already; no encoding is
new.

## Evidence

- Host tests: 294 pass (3 new). The set gives its pages zeroed, tables
  build over them, a receipt for another id, device or unit frees
  nothing, its own receipt frees every frame once, a dropped set frees
  nothing, and acquire is all or nothing (short source, zero pages,
  repeated frame, misaligned or zero address, one page object under
  two frames).
- Mutations: 11 of 11 caught.
- `make test` passes; the checker test for the under-IR stage covers
  the new field.
- Kernel builds: qemu-iommu-smoke 288, qemu-amdvi-smoke 290,
  qemu-tpm-tis-smoke 288, qemu-tpm-crb-smoke 326, unchanged. The default
  build drops from 357 to 354: the PMM source makes `free_frame`,
  `FrameState::free` and `FreeError` live code there.
- QEMU: CI only (no local QEMU here). Emulator evidence, not physical
  hardware.

## Limits

- The validator does not yet require that the tables it audits sit in
  a pinned set; that binding is the next step.
- The first VT-d stage and the AMD-Vi smoke still allocate table pages
  directly and never free them (pinned for the boot, by leak).
- Root and context pages outlive every domain and are not covered;
  they are released only by the unit's shutdown proof, which does not
  free them today.
- Production DMA stays denied: AMD-Vi has no interrupt-remapping
  producer, and nothing calls the validator outside host tests.
