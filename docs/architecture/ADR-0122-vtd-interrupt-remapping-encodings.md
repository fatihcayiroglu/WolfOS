# ADR-0122: VT-d interrupt-remapping encodings, verified from QEMU

## Status

Accepted. Pure encodings only (`kernel/src/vtd_ir.rs`); no register
or memory is written by this change. Resolves the field-level items
that ADR-0116 left pending for Intel VT-d. AMD-Vi interrupt
remapping stays unverified and unencoded.

## Context

ADR-0116 fixed the VT-d IR register offsets and bit positions but
left three items pending: IRTA size semantics, the IRTE layout, and
AMD-Vi IR. The Intel specification PDF named by the project owner
(`cdrdv2-public.intel.com/831418`) is still refused by this
environment's network proxy. QEMU's VT-d model, the second reference
the project owner named, is reachable through
`raw.githubusercontent.com` and is the device CI boots against.

## Sources

Fetched 2026-12-14 and kept under `wolfos/refs/` in the project
files with their SHA-256 sums:

| File | Version | SHA-256 |
|---|---|---|
| `hw/i386/intel_iommu.c` | master | `a4c110ed75e4b6236d8690ecbc3f24a618c24325f267f017fc45f0c5703a3312` |
| `include/hw/i386/intel_iommu.h` | master | `946dfc5f3e877cb2713544a96fc2f8864ee471c1428416f6001ff3ddfc86c948` |
| `hw/i386/intel_iommu_internal.h` | master | `dfe8f780199822e7aeb3614277c9b87192cdd4942968b02664b666e5a2e39bd8` |
| `hw/i386/intel_iommu.c` | v8.2.2 (CI) | `e73e86a303eadcaf332122e80e8100efe13115da8338c3b01d334c0591c3fc0f` |
| `include/hw/i386/intel_iommu.h` | v8.2.2 (CI) | `bbe36c02084cf3aa19e895eac47d18e247bfc169000dc1102d9c3163082a469e` |
| `hw/i386/intel_iommu_internal.h` | v8.2.2 (CI) | `50e036ec97e259a4f10d15a303e35b18d339e7f5fab76c490efb0ae021f5fd40` |

`vtd_interrupt_remap_table_setup`, `vtd_irte_get`,
`vtd_handle_gcmd_qie` and the IRTE union are identical in both
versions. Differences that matter: master checks reserved bits in
IEC descriptors (v8.2.2 does not), and v8.2.2 asserts if a wait
descriptor sets both SW and IF. The encodings below satisfy both.

## Verified semantics

- **GCMD is interpreted against GSTS.** `vtd_handle_gcmd_write`
  computes `changed = status ^ val`. TE, QIE, IRE and CFI are levels:
  leaving one out of a write turns it off. SRTP, WBF and SIRTP are
  one-shot and act whenever written as 1. Their GSTS positions hold
  RTPS, WBFS and IRTPS, so a write that echoes GSTS would re-latch a
  table pointer. Every GCMD write is therefore built as
  `(GSTS & (TE|QIE|IRE|CFI))` plus exactly one change. CFI is never
  requested: compatibility-format interrupts bypass remapping, so a
  later runtime producer must refuse to enable IR while CFIS is set.
- **IRTA size**: the table holds `2^(S + 1)` entries
  (`s->intr_size = 1UL << ((value & VTD_IRTA_SIZE_MASK) + 1)`), 16
  bytes each. WolfOS aligns the table to its own size (at least
  4 KiB) and keeps EIME clear (xAPIC destinations only).
- **IRTE** (`union VTD_IR_TableEntry`, little-endian): low qword
  present 0, FPD 1, dest mode 2, redirection hint 3, trigger 4,
  delivery 7:5, available 11:8, reserved 14:12, IRTE mode 15,
  vector 23:16, reserved 31:24, destination 63:32 (xAPIC ID in
  destination bits 15:8 when EIME is clear); high qword source-id
  15:0, SQ 17:16, SVT 19:18, reserved 63:20. QEMU faults on index
  overflow, not-present, reserved bits and source-id mismatch.
  WolfOS writes present, FPD clear, physical, edge, fixed, remapped
  format, SVT=1/SQ=0 (all 16 requester-ID bits must match), vector
  0x20..=0xfe.
- **Remappable MSI**: address bits 31:20 = 0xFEE, index[14:0] in
  19:5, format bit 4 = 1, SHV bit 3, index[15] in bit 2. WolfOS sets
  SHV with a zero data word.
- **Queued invalidation**: IQA base aligned to the queue, DW bit 11
  clear (128-bit descriptors), QS in 2:0 with `2^(QS + 8)` entries;
  IQT/IQH carry the slot in bits 18:4. IEC descriptor type 0x4,
  bit 4 set = index-selective (QEMU passes `!granularity` as
  "global"), mask 31:27, index 47:32. Wait descriptor type 0x5 with
  SW (bit 5) only, status data 63:32, status address in the high
  qword, 4-byte aligned.
- QEMU refuses register-based context invalidation once QI is on,
  so the runtime producer must publish the root table via CCMD
  before enabling QI. Recorded for the next step; not encoded here.

## Decisions

1. `kernel/src/vtd_ir.rs` holds only constants and pure encoders
   with host tests that decode each value the way QEMU does.
   Nothing calls it at run time yet.
2. Each encoder refuses what QEMU would fault on or what WolfOS does
   not support: misaligned or out-of-width addresses, unsupported
   sizes, reserved vectors, out-of-range indices, GCMD requests that
   mix level and one-shot bits.
3. The runtime producer (QI enable, SIRTP with IRTPS polls and IRTA
   readback, IEC through the queue with a wait status, IRE with IRES
   readback, shutdown and rollback, sealed evidence replacing
   `GateCounts.int_remap_*`, QEMU acceptance and negative tests) is
   the next change and must prove every step by readback.
4. AMD-Vi interrupt remapping is still not encoded. It needs the AMD
   IOMMU specification or an equally authoritative model source;
   observed EFR values are not a source.

## Verification

- 6 new host tests, decoding every encoded value the QEMU way.
- Mutation pass: 32 hand-written mutants of `vtd_ir.rs`, all killed.
- Kernel warning counts unchanged (366 default, 298
  `qemu-amdvi-smoke`, 296 `qemu-iommu-smoke`).
