# ADR-0157: The AMD-Vi QEMU proof releases its domain id only after a sealed detach

Status: Proposed (draft PR, stacked on ADR-0156)

## Context

ADR-0156 added `detach_amdvi_domain` and made `DomainIdAllocator::release`
require sealed detach evidence. The VT-d QEMU proof exercises its producer,
but the AMD-Vi proof built its allocator inside a closure, never retired
the domain and never released the id, so the AMD-Vi detach had host tests
only.

## Decision

1. The AMD-Vi proof keeps its one-id `DomainIdAllocator` for the whole run.
2. After the stale rejection and the event-log check, and before the unit
   is stopped, `release_detached_domain_id`:
   - checks the allocator is exhausted while the id is leased;
   - retires the domain, which succeeds only because the revoked mapping
     was completed with sealed invalidation evidence (ADR-0152);
   - calls `detach_amdvi_domain` for that retirement, which writes the
     V|TV blocking DTE and runs INVALIDATE_DEVTAB_ENTRY, a domain
     INVALIDATE_IOMMU_PAGES and a COMPLETION_WAIT;
   - reads back that the DTE is blocked and that the I/O page tables still
     map the observer IOVA (the proof's directly mapped alias, which the EDU
     wrote moments earlier, so its translation is likely cached);
   - puts a new key on the observer bytes and has the EDU write its buffer,
     which holds different bytes, to the observer IOVA. The key must be
     unchanged;
   - releases the id with the detach evidence and allocates it again.
3. It prints `WOLFOS_QEMU_AMDVI_DOMAIN_DETACHED` and
   `WOLFOS_QEMU_AMDVI_DOMAIN_RETIRED ... released_only_after_detach=1
   reused=1`. `scripts/qemu_amdvi_smoke.py` requires each exactly once and in
   the order stale rejection, event log, detach, release, shutdown proof.
4. A failure anywhere leaves the id leased and fails the run; the teardown
   (bus mastering off, unit stopped, frames released only on the shutdown
   proof) is unchanged.

## Sources for the encodings

No new encoding. The blocking DTE and command encodings are ADR-0156's.
QEMU 8.2.2 `hw/i386/amd_iommu.c` `amdvi_page_walk` takes a TV=1, mode-0
entry's permissions from IR/IW (both clear here), and `amdvi_do_translate`
looks up its IOTLB before reading the DTE, which is why the domain
invalidation after the DTE write matters.

## Evidence

- Script tests (`test_qemu_amdvi_smoke`): 13 pass, one new test with 20
  rejected variants (missing, duplicated, altered or out-of-order detach
  and release lines). The complete fixture now lists lines in a real run's
  order.
- Kernel builds: default 357, qemu-iommu-smoke 288, qemu-amdvi-smoke 290,
  qemu-tpm-tis-smoke 288 warnings, all unchanged. Host tests 249 pass.
  `make test` passes.
- QEMU evidence comes only from CI on this PR (Limine cannot be fetched
  locally). Emulator evidence, not physical hardware.

## Limits

- Only the write denial is observable: with the whole device blocked the
  EDU cannot write anything out, and its buffer cannot be read from the
  CPU. Read denial rests on the DTE encoding pinned by host tests.
- There is no hazard control showing that the same write would succeed
  without the invalidation, because the producer does not allow a DTE
  change without one.
- QEMU logs no event for this denial, so the event log is not checked
  again after the detach.
- No physical-hardware validation. Production DMA stays denied.
