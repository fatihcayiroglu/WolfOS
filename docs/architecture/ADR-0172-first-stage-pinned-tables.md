# ADR-0172: The first VT-d smoke stage pins and frees its second-level frames

Status: Proposed (draft PR, stacked on ADR-0171)

## Context

ADR-0170 pinned the translation-under-IR stage's table frames for its
domain and freed them with the domain's release receipt. The first
VT-d stage, which revokes a mapping, proves a DMA fault and detaches
its device, still took its four second-level pages straight from the
PMM and never gave them back: safe, because a frame that is never
freed is never reused, but it left the main revocation path outside
the frame lifecycle ADR-0170 and ADR-0171 define.

## Decision

1. The first stage creates its domain-id allocator and `DmaDomain`
   before its tables (the unit check is unchanged and still comes
   first), takes its four second-level pages as
   `PinnedTableFrames<4>` for that domain, builds its tables with
   `DmaPageTables::pinned` and refuses to go on unless they are pinned
   for that domain.
2. `verify_mapping_revocation` receives the domain and its allocator
   instead of creating them.
3. The set leaves the stage only after its tables are gone and goes to
   `release_detached_domain_id`. That gives the frames back only with
   the `DomainIdReleased` receipt it gets after the sealed
   context-entry detach and the release of the retired id, and
   requires all four back. On any failure before that the set is
   dropped and the frames stay out of the PMM.
4. `WOLFOS_QEMU_IOMMU_DOMAIN_RETIRED` gains `table_frames_released=4`;
   the checker requires the exact line.

The order of hardware steps is unchanged: the domain object is created
earlier, but it touches no register.

## Evidence

- `make test` passes; checker tests cover the new field (wrong count
  and missing field both fail), and the checker without the field
  fails the new serial fixture.
- Host tests: 295 pass (no host-test code changed).
- Kernel warnings unchanged (354/288/290/288/326).
- QEMU: CI only (no local QEMU here). Emulator evidence, not physical
  hardware.

## Limits

- Root and context pages, and the AMD-Vi smoke's tables, are still
  taken without a pinned set and never freed.
- Production DMA stays denied: AMD-Vi has no interrupt-remapping
  producer and nothing calls the validator outside host tests.
