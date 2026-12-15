# ADR-0156: A domain id returns only after its device is detached and the unit's caches are flushed

Status: Proposed (draft PR, stacked on ADR-0155)

## Context

ADR-0142 lets a domain id go back to its allocator once the domain
retires with no mapping outstanding. Every revoke was flushed, so the
IOTLB holds no translation for the id. The device's context entry (VT-d)
or device-table entry (AMD-Vi) was left as it was, still naming the id
and the old tables, and the unit may hold a cached copy of it. ADR-0142
listed "context-cache invalidation on reuse of an id" as open.

If the id is then leased to a second device, both devices carry the same
id. The IOTLB is tagged by id, so translations filled for one device can
be used for the other. On QEMU's AMD-Vi model a device whose entry has
V=0 is not translated at all and may read and write anything.

## Decision

1. `RetiredDomainId` now records the retired domain's device, IOMMU
   family and instance. `detach_target()` gives a `DetachTarget` naming
   exactly that retirement; nothing else can build one.
2. `DomainIdAllocator::release(retired, detached)` takes sealed
   `DetachEvidence`. It refuses with `DomainNotDetached`, and leaves the
   id leased, unless the evidence was minted for that very retirement
   (same allocator, instance, unit, family, device and id) on the same
   unit by the right family's producer. Evidence for an earlier
   retirement of the same id and device does not release a later one.
3. VT-d producer `detach_vtd_domain`: with the unit translating through
   its verified root table and register-based invalidation, and the root
   and context tables proven to route the device to the id and tables,
   it clears the context entry (present bit first), reads it back all
   zero, runs a global context-cache invalidation and requires global
   actual granularity, then a domain-selective IOTLB invalidation for the
   id (with the ADR-0155 drain). Everything it can check is checked
   before the first write.
4. AMD-Vi producer `detach_amdvi_domain`: with the same checks as
   `invalidate_amdvi_domain` and the device-table entry proven to route
   the device to the id and tables, it writes the blocking entry (word 0
   V=1, TV=1, mode 0, IR=IW=0; the domain-id word cleared after it),
   reads it back, then submits INVALIDATE_DEVTAB_ENTRY for the device,
   INVALIDATE_IOMMU_PAGES for every page of the id, and a COMPLETION_WAIT
   whose marker must arrive. V=0 is never used.
5. A failure after the entry was cleared leaves the device blocked and
   returns no evidence, so the id stays leased. That is fail closed.
6. The VT-d QEMU proof retires the test domain after the revocation, but
   releases its id only after the later isolation stage that still uses
   the device's context entry. It then enables translation, detaches
   through the producer, and has the EDU read the IOVA it was once
   allowed to read. The unit must record a context-not-present fault
   (reason 2) for the EDU at that IOVA; a cached copy of the old entry
   would give a read-permission fault from the revoked tables instead.
   It prints `WOLFOS_QEMU_IOMMU_DOMAIN_DETACHED`, then the
   `DOMAIN_RETIRED` line with `released_only_after_detach=1`. The script
   requires both, once each, in the order stale fault, isolation, detach,
   release, shutdown.

## Sources for the encodings

No new register bit is inferred from capability values.

- VT-d CCMD ICC bit 63 and CIRG global (01b at 62:61) were already used
  by root publication. CAIG at 60:59 with global = 01b: QEMU 8.2.2
  `intel_iommu_internal.h` (`VTD_CCMD_CAIG_MASK`,
  `VTD_CCMD_GLOBAL_INVL_A`) and FreeBSD 14.1 `intel_reg.h`
  (`DMAR_CCMD_CAIG`, `DMAR_CCMD_CAIG_GLOB`).
- VT-d fault reason 2 (context entry not present): QEMU 8.2.2
  `intel_iommu_internal.h` (`VTD_FR_CONTEXT_ENTRY_P`). It is only read
  from the fault record.
- AMD-Vi blocking entry: Linux v6.12 `drivers/iommu/amd/iommu.c`
  `clear_dte_entry` writes `DTE_FLAG_V | DTE_FLAG_TV` with nothing else
  in word 0 (`amd_iommu_types.h`: V bit 0, TV bit 1, IR 61, IW 62). QEMU
  8.2.2 `hw/i386/amd_iommu.c` `amdvi_page_walk` takes the permissions of
  a TV=1, mode-0 entry from IR/IW, and `amdvi_do_translate` passes a V=0
  device through with read and write allowed.
- AMD-Vi INVALIDATE_DEVTAB_ENTRY, INVALIDATE_IOMMU_PAGES and
  COMPLETION_WAIT are the encodings the AMD-Vi code and QEMU proof
  already use.

The AMD datasheet (publication 48882) could not be fetched from this
environment, so the AMD-Vi blocking entry rests on Linux and QEMU agreeing,
not on the specification text. Copies with SHA-256 sums are in the
project's `refs/` folder. No code was copied from them.

## Evidence

- Host tests (`driver-security-tests`, 249 pass, 7 new): the allocator
  refuses another retirement's, the other family's, another unit's and
  an earlier retirement's evidence; each producer writes exactly the
  pinned encodings in order, refuses every precondition before any
  write, and leaves the device blocked without evidence when a later
  step fails.
- Mutation check: 12 of 12 hand mutations caught.
- `scripts/test_qemu_iommu_smoke.py`: 24 tests pass (1 new) covering a
  missing, duplicated, altered or out-of-order detach line.
- Kernel builds: default 357, qemu-iommu-smoke 288, qemu-amdvi-smoke 290,
  qemu-tpm-tis-smoke 288 warnings, all unchanged. `make test` passes.
- QEMU evidence for VT-d comes only from CI on this PR (Limine cannot be
  fetched locally). The AMD-Vi producer has host tests only; the AMD-Vi
  QEMU proof does not use the domain-id allocator yet.

## Limits

- No physical-hardware validation.
- VT-d uses a global context-cache invalidation; a device-selective one
  would disturb less but needs the source-id and function-mask encoding,
  which is left for later.
- Queued-invalidation units are still refused (ADR-0140).
- The AMD-Vi detach is not exercised in QEMU yet.
- Production DMA stays denied.
