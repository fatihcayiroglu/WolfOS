# ADR-0182: VT-d fault records drive the same DMA-fault attribution

Status: Accepted (draft PR; host tests, QEMU drain line in CI; no physical hardware)

## Context

ADR-0181 made a DMA fault stop a driver only when the IOMMU's own record
names it, but only for AMD-Vi. A driver attached through an Intel VT-d
domain could not be stopped for a DMA fault at all: the bare report is
refused and there was no VT-d record to give instead. The VT-d smoke
already reads real primary fault records from QEMU (the stale-read and
context-not-present proofs), but it reads FRCD by hand and nothing ties
those records to the unit owner or to a driver.

## Register layout (authoritative sources only)

Every field below is one where QEMU 8.2.2 (`hw/i386/intel_iommu.c`,
`intel_iommu_internal.h`) and Linux 6.12 (`drivers/iommu/intel/dmar.c`,
`include/linux/intel-iommu.h`) agree; nothing is inferred from values
read at runtime.

- CAP.FRO (bits 33:24) times 16 is the offset of the first record;
  CAP.NFR (bits 47:40) plus 1 is the record count (Linux
  `cap_fault_reg_offset`, `cap_num_fault_regs`; QEMU `VTD_CAP_FRO`).
- FSTS: PFO bit 0 (write one to clear), PPF bit 1 (read only, set while
  any record holds a fault), FRI bits 15:8 (first record to read).
- Each record is 16 bytes. High qword: F bit 63, T bit 62 (set for a
  read), FR bits 39:32, PP bit 31 (PASID present), SID bits 15:0. Low
  qword: the faulting page address.
- A record is consumed by a 32-bit write of bit 31 at record + 12, as
  Linux does (`DMA_FRCD_F`); QEMU's write-one-to-clear mask for that
  dword is bit 31 and it then recomputes PPF.
- A VT-d record carries no domain id.

## Decision

- **Producer.** `drain_vtd_dma_faults(owner, root, regs, max, sink)`
  refuses, with no register write, unless the `VtdUnitOwner` is live, the
  accessor is that unit's, the `VtdRootTableVerified` token is the
  owner's current one, and RTADDR still reads back the token's root table.
  It refuses an all-ones CAP or FSTS, a fault-recording layout that starts
  inside the architectural register block or runs past the 4 KiB page, and
  an FRI past the record count. Only when PPF is set does it read records,
  starting at FRI and wrapping, stopping at the first record whose F bit
  is clear. Each record is read before it is cleared. A PASID record is
  counted in `other` and never blamed on a driver. Every other record goes
  to `sink` as a sealed `VtdLoggedFault` (private fields, not `Clone`,
  requester segment taken from the owned unit because the SID has none).
  `overflowed` reports PFO, which is cleared after the drain; `truncated`
  reports a faulting record left when `max` ran out.
- **One record type for supervision.** `LoggedDmaFault` is either an
  `AmdViLoggedFault` or a `VtdLoggedFault`. `DriverInstance::dma_fault`
  and `attribute_dma_fault` take either. An instance owns a record when
  its attached domain is of the record's IOMMU family, on the record's
  unit, the record's requester is exactly the instance's PCI function,
  and, when the record names a domain (AMD-Vi), that domain id matches.
  For VT-d the requester's context entry on that unit is the attached
  domain while the instance records it attached (ADR-0156 detaches the
  context entry before the domain is released), so unit plus function is
  the binding.
- **QEMU evidence.** The VT-d smoke still reports and checks the raw
  stale-read record (`WOLFOS_QEMU_IOMMU_STALE_FAULT`), then consumes it
  through `drain_vtd_dma_faults` instead of a hand-written FRCD clear and
  prints `WOLFOS_QEMU_IOMMU_FAULT_DRAIN`. The kernel fails the smoke
  unless exactly one fault was minted, for the programmed EDU function, on
  the detected unit, at the revoked IOVA, as a read with reason 6, naming
  no domain, with no overflow, truncation or PASID record. The checker
  requires the same line once, between the raw record and the
  stale-rejection summary, with the raw record's SID and the detected unit.

## Consequences

- A VT-d-attached driver can now be stopped for a DMA fault, and only by
  a record its unit's owner read from hardware.
- The other hand-written FRCD reads in the VT-d smoke (context-not-present
  and the queued-invalidation stages) are unchanged; they check specific
  fault reasons for their own proofs.
- Nothing here enables production DMA. `native_binding_available()` stays
  false and the production admit still requires
  `DmaIsolationEvidence::denies_all()`.
- Fault reporting by interrupt (FECTL/FEDATA) is not used; the drain is
  polled by the owner.

## Evidence

- Host tests: the producer (wrap from FRI, PASID record, budget
  truncation, overflow clear, every refusal before any write, no record
  read while PPF is clear) and supervision (a VT-d record stops only the
  instance on that unit with that function; another family is foreign).
  Mutation checks on the producer, the ownership test and the checker
  were all caught.
- QEMU: CI only (no local QEMU here). Emulator evidence, not physical
  hardware.
