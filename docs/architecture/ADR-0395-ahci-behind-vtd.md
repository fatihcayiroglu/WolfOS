# ADR-0395: AHCI behind VT-d, through one translation proof for every storage driver

## Context

The NVMe driver has run behind an Intel VT-d domain since ADR-0200: the
sealed lifecycle (unit claim, verified root table, pinned second-level
tables, the binding gate's isolation evidence, interrupt remapping, queued
invalidation, revocation with completion evidence, detach and release)
lived inside `nvme_iommu_smoke.rs`, and the AHCI driver handed the HBA
physical addresses only. Copying 900 lines of lifecycle for AHCI would
leave two copies of security-critical code to keep in step.

## Decision

1. **One proof, one driver per flavor.** The lifecycle moved unchanged to
   `vtd_driver_proof.rs`, built under the `vtd_driver_proof` cfg that
   `build.rs` sets for `nvme-iommu-smoke` or `ahci-iommu-smoke`. Each
   flavor's driver module provides the same small set of items: its PCI
   class, its frames (physical and device addresses), the least access each
   frame role needs, its register pages, its driver proof with a hook for
   the probes, the one read the probes issue and its report line. Exactly
   one flavor may be built at a time (`compile_error!`), so the shared code
   names `driver::` and needs no generics. Serial lines keep their
   per-driver prefix (`WOLFOS_NVME_IOMMU_*`, `WOLFOS_AHCI_IOMMU_*`); the
   NVMe lines are unchanged and its validator passes untouched.
2. **The AHCI driver gives the HBA device addresses.** `Frames` carries a
   `dma` address per frame, equal to the physical one unless an IOMMU
   domain maps it; the command list base, received-FIS base, command table
   bases and every PRD use it.
3. **Least access for AHCI.** Six frames: the command list frame (headers
   the HBA reads and writes back, and the FIS area it writes) read-write;
   the command tables read-only; identify and two read buffers write-only;
   the write source read-write. QEMU maps the command list and FIS area
   for writing and the tables for reading, so these are what the HBA uses.
4. **`ahci-iommu-smoke`.** The whole AHCI driver proof (ADR-0384) runs on
   translated addresses with no fault: HBA reset, identify, both patterned
   pages, a written, flushed and read-back page the host later finds in the
   image, four reads issued at once, a read past the end refused and the
   port recovered, every slot used twice. On the started port, a read aimed
   at an unmapped canary frame and a read at a buffer just revoked are both
   faulted by the unit with the HBA's source-id (00:1f.2), the address and
   a write reason, and neither frame changes. 49 commands in all. The
   binding gate sees every isolation property before bus mastering, six
   register and six queued IOTLB invalidations prove the mappings and their
   revocations, and all frames and tables are returned. A new P0 step runs
   it; eight host tests check the validator on the real log.

Production DMA stays off: `native_binding_available` is still false, and
these are proof flavors.

## Not covered

AMD-Vi behind a storage controller (the AMD-Vi proof uses QEMU's EDU
device); a real chipset's DMAR tables and units.
