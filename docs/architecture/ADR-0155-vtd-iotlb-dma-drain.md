# ADR-0155: VT-d domain IOTLB flushes drain pending DMA when the unit can

Status: Proposed (draft PR, stacked on ADR-0154)

## Context

`flush_vtd_domain_iotlb` (ADR-0140) wrote a domain-selective IOTLB
invalidation with no drain request. A VT-d unit that supports DMA
draining can report the invalidation complete while reads or writes it
already translated through the old entry are still pending inside it.
For a revoke, that leaves a window in which the device still reaches the
released page after the ledger records the range as revoked. This was
the open "DR/DW drain" item recorded with ADR-0140.

## Decision

1. The producer reads the Capability register once. If DRD (bit 55) is
   set it sets DR (bit 49) in the IOTLB command; if DWD (bit 54) is set
   it sets DW (bit 48). It never sets a drain bit the unit does not
   advertise.
2. `VtdDomainIotlbFlushed` records which drains were requested
   (`VtdDmaDrain { reads, writes }`), so callers and later policy can
   see whether a completed revoke also drained.
3. The VT-d QEMU proof prints `publish_drain=` and `revoke_drain=` on
   its `WOLFOS_QEMU_IOMMU_IOTLB_EVIDENCE` line. QEMU's `dma-drain`
   property defaults on and the smoke does not change it, so the script
   requires `rw` for both.

## Sources for the encodings

The bit positions are not inferred from capability values. They come
from three independent implementations that agree:

- IOTLB DR bit 49 and DW bit 48: Linux v6.12
  `drivers/iommu/intel/iommu.h` (`DMA_TLB_READ_DRAIN`,
  `DMA_TLB_WRITE_DRAIN`) and FreeBSD 14.1 `sys/x86/iommu/intel_reg.h`
  (`DMAR_IOTLB_DR`, `DMAR_IOTLB_DW`).
- CAP DRD bit 55 and DWD bit 54: the same two headers and QEMU 8.2.2
  `intel_iommu_internal.h` (`VTD_CAP_DRAIN_READ`, `VTD_CAP_DRAIN_WRITE`).

Copies with SHA-256 sums are in the project's `refs/` folder. No code was
copied from them.

## Evidence

- Host tests (`driver-security-tests`, 242 pass, 1 new): each of the four
  capability combinations produces exactly the matching command and
  evidence; the existing test still requires a plain command when the
  unit advertises no drain; the encodings are pinned to the published
  values.
- Mutation check: 7 of 7 hand mutations caught.
- Kernel builds: default 357, qemu-iommu-smoke 288, qemu-amdvi-smoke
  290, qemu-tpm-tis-smoke 288 warnings, all unchanged. `make test`
  passes.
- QEMU evidence comes only from CI on this PR. QEMU does not model
  in-flight DMA, so the emulator run shows the capability is read and
  the bits are written; it cannot show that draining happens. That needs
  physical hardware.

## Limits

- A unit without drain support still completes flushes; the evidence
  says so. Whether production policy should refuse such units is left
  to the production DMA gate, which stays closed.
- The AMD-Vi path has no equivalent bit; its COMPLETION_WAIT already
  orders prior commands.
