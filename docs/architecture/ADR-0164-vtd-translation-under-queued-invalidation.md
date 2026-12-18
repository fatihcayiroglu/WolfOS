# ADR-0164: VT-d translation under interrupt remapping, flushed through the queue

Status: Proposed (draft PR, stacked on ADR-0163)

## Context

Interrupt remapping (ADR-0123) needs queued invalidation (QIE). Once
QIE is on, QEMU's `vtd_handle_iotlb_write` and `vtd_handle_ccmd_write`
ignore register-based invalidation (`if (s->qi_enabled)`), so the
register IOTLB flush (`flush_vtd_domain_iotlb`, ADR-0140/0155) refuses
any unit with GSTS.QIES set. Two gaps followed:

1. No producer could turn translation on with IR live:
   `enable_vtd_unit_os_after_root_verified` requires GSTS to show RTPS
   only, and IR enable requires TE clear. A unit could translate or
   remap interrupts, never both.
2. On such a unit there was no way to mint `VtdDomainIotlbFlushed`, so
   no DMA domain change could be completed there.

## Decision

1. `vtd_ir::vtd_iotlb_domain(domain, drain_reads, drain_writes)` encodes
   a domain-selective IOTLB invalidation descriptor. Domain 0 is refused.
2. `enable_vtd_translation_under_ir` takes the root token and the IR
   token of the same owner. It refuses before any access on a zero
   budget, an unbound owner or accessor, or a stale or foreign token.
   GSTS must then read exactly RTPS, QIES, IRTPS and IRES, and RTADDR,
   IRTA and IQA must read back the tokens' values. It writes GCMD once
   with TE, QIE and IRE (`vtd_gcmd_level`, so QIE and IRE stay on), needs
   TE on two consecutive polls with RTPS held (`poll_vtd_enabled`), and
   the final GSTS must be the starting value plus TES.
3. `flush_vtd_domain_iotlb_queued` mints `VtdDomainIotlbFlushed` with
   `queued() == true`. It shares the register path's pre-access checks
   (`vtd_flush_preflight`: budget, VT-d table format, live owner, unit
   match, root token, root and context path to the applied tables) and
   adds the IR token. GSTS must read exactly TES, RTPS, QIES, IRTPS and
   IRES; RTADDR, IRTA and IQA must read back; CAP.ND must bound the
   domain (`vtd_cap_bounds_domain`, split from `vtd_iotlb_ready`). One
   IOTLB descriptor (DR and DW as CAP.DRD and CAP.DWD allow, as in
   ADR-0155) and a status-write wait go through the existing
   `submit_and_wait`: wait status seen, IQH caught up, FSTS.IQE clear.
   GSTS must read the same afterwards.
4. The queue reports no actual granularity, so the evidence records the
   requested one (domain). The register flush is unchanged and still
   refuses a QI unit.

## Sources for the encodings

- QEMU v8.2.2 `hw/i386/intel_iommu_internal.h` (project reference set):
  `VTD_INV_DESC_IOTLB` 0x2, `VTD_INV_DESC_IOTLB_G` 3<<4,
  `VTD_INV_DESC_IOTLB_DOMAIN` 2<<4, `VTD_INV_DESC_IOTLB_DID` bits 31:16,
  `VTD_INV_DESC_IOTLB_RSVD_LO` 0xffffffff0000f100,
  `VTD_INV_DESC_IOTLB_RSVD_HI` 0xf80. Semantics: `vtd_process_iotlb_desc`
  (reserved bits and granularity 0 refused).
- Linux v6.12 `drivers/iommu/intel/iommu.h` (reference set):
  `QI_IOTLB_TYPE` 0x2, `QI_IOTLB_DID(did) << 16`, `QI_IOTLB_DR(dr) << 7`,
  `QI_IOTLB_DW(dw) << 6`, `QI_IOTLB_GRAN(DMA_TLB_DSI_FLUSH)` = 2<<4.
  QEMU does not decode DR/DW but leaves bits 7 and 6 outside its
  reserved mask.
- GCMD level handling and the QIE-on register-invalidation refusal:
  QEMU `vtd_handle_gcmd_write`, `vtd_handle_iotlb_write`,
  `vtd_handle_ccmd_write`.

Nothing was inferred from capability values observed at run time.

## Evidence

- Host tests: 274 pass (6 new). The fake VT-d unit follows QEMU 8.2.2
  for GCMD (`status ^ val`), the queue, the wait descriptor and, new
  here, `vtd_process_iotlb_desc`, RTADDR, CAP and CCMD (ignored while QI
  is on). The end-to-end test publishes the root table, enables IR,
  enables translation under IR, shows the register flush refused, runs a
  queued flush whose evidence completes the DMA domain's pending request
  and grants the mapped access, and checks the descriptor and wait in
  the queue. Taking IR down keeps TE and kills the IR token before any
  access.
- Refusal tests: 9 bad inputs with zero register accesses, 12 unit
  states refused before IQT moves, 4 failures after queueing, and 12 for
  the translation enable (3 before access, 6 before the write, 3 after),
  plus the root-only enable still refusing an IR-live unit unwritten.
- Mutations caught: 18 of 18, covering every check above, the drain bits, the
  descriptor encoding constants and the `queued` flag.
- Kernel builds: default 357, qemu-iommu-smoke 288, qemu-amdvi-smoke
  290, qemu-tpm-tis-smoke 288, qemu-tpm-crb-smoke 326 warnings, all
  unchanged. `make test` passes.
- Host-test evidence only. No QEMU run and no physical hardware run
  exercises either producer yet.

## Limits

- No kernel caller: the VT-d smoke does not yet enable IR and
  translation together. A QEMU run of this sequence is the next step.
- Shutdown order is the caller's: IR down (keeps TE), then TE off, then
  `verify_vtd_unit_shutdown`. No combined teardown producer exists.
- Domain detach (ADR-0156) still uses register context-cache
  invalidation and so still refuses a QI unit.
- Production DMA stays denied.
