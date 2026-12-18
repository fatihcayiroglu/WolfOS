# ADR-0116: VT-d interrupt-remapping register definitions and evidence plan

## Status

Definitions below verified against QEMU `hw/i386/intel_iommu_internal.h`
(master, fetched 2026-12-14) and cross-checked against the Intel
references. Accepted for implementation planning; **no IR enable
writes are encoded until the field-level items marked pending are
extracted from the specification/QEMU headers and proven by
readback in QEMU CI.** This ADR supersedes the earlier empirical
guesswork (ECAP capability-word field candidates such as a
variable IRTA offset at 0xF00): those candidates are rejected.

## Verified definitions (Intel VT-d)

| Item | Definition | Source |
|---|---|---|
| IRTA register offset | fixed `0xB8` (`DMAR_IRTA_REG`; QEMU also splits `DMAR_IRTA_REG_HI` at `0xBC`) | QEMU header; Intel datasheet IRTA page (offset B8) |
| GCMD register | `0x18` (already used in-tree) | in-tree `VTD_REG_GCMD` |
| GSTS register | `0x1C` (already used in-tree) | in-tree `VTD_REG_GSTS` |
| ECAP IR capability | bit 3 (`1ULL << 3`) | QEMU `VTD_ECAP_IR`; in-tree decode |
| ECAP EIM | bit 4 | QEMU `VTD_ECAP_EIM`; in-tree decode |
| ECAP PT | bit 6 | QEMU `VTD_ECAP_PT` |
| GCMD IRE (enable) | bit 25 (`1UL << 25`) | QEMU `VTD_GCMD_IRE` |
| GCMD SIRTP (set IR table pointer) | bit 24 (`1UL << 24`) | QEMU `VTD_GCMD_SIRTP` |
| GSTS IRES (IR enabled status) | bit 25 (`1UL << 25`) | QEMU `VTD_GSTS_IRES` |
| GSTS IRTPS (IR table pointer set) | bit 24 (`1UL << 24`) | QEMU `VTD_GSTS_IRTPS` |
| IRTA address mask | `VTD_IRTA_ADDR_MASK(aw) = VTD_HAW_MASK(aw) ^ 0xfff` (address in bits above 12, within host address width) | QEMU header |
| IRTA EIME bit | bit 11 (`1ULL << 11`) | QEMU `VTD_IRTA_EIME` |
| IRTA size field mask | bits `[3:0]` (`0xf`) | QEMU `VTD_IRTA_SIZE_MASK` |

There is **no ECAP-encoded IRTA offset or size field** in the QEMU
header: IRTA is a fixed-offset register. Empirical support: QEMU
with `intremap=on` reports ECAP `0xf00f4a` in this project's CI
logs, consistent with IR bit 3 set; per the no-inference rule that
word was *not* used to derive any field above.

## References

- Intel VT-d specification: <https://cdrdv2-public.intel.com/831418/vt-directed-io-spec.pdf>
- Intel 13th Generation Core Processors Datasheet, Volume 2,
  IRTA register (VTDBAR offset B8):
  <https://edc.intel.com/content/www/us/en/design/publications/13th-generation-core-processors-datasheet-volume-2-of-2/interrupt-remapping-table-address-register-irta-reg-0-0-0-vtdbar-offset-b8_1/>
  (page located 2026-12-14; full bit-field table extraction still
  pending — see below)
- QEMU: `hw/i386/intel_iommu_internal.h` (master), fetched
  2026-12-14. Implementation must re-verify these definitions
  against the QEMU version shipped in the CI runner at
  implementation time.

## Pending field-level verification (blocks IRTE encoding)

> Update 2026-12-14: the IRTA size semantics and the IRTE layout
> are now verified from QEMU sources (master and the CI version
> v8.2.2) and encoded in ADR-0122. The AMD-Vi item below is still
> pending.

- IRTA size-field value semantics (entries per encoding) from the
  specification. QEMU provides only the `0xf` mask.
- IRTE (128-bit entry) layout: present/vector/delivery-mode/
  destination fields. Not present in
  `hw/i386/intel_iommu_internal.h`; to be taken from the VT-d
  specification and/or QEMU `include/hw/i386/intel_iommu.h`.
- AMD-Vi interrupt remapping: **not verified**. The AMD EFR value
  observed in CI (`0x29d3`, intremap=on) is recorded as data only;
  no AMD field is inferred from it. AMD definitions must come
  from the AMD IOMMU specification (48882) before any AMD IR
  encoding is written.

## Decisions

1. **No speculative register writes.** Candidate offsets/fields
   that lack a specification or patched-header source are not
   probed by writing. Read-only discovery (dumping ECAP/EFR) is
   the only empirical step allowed before verification, and it
   never defines encodings by itself.
2. **Producer contracts mirror the units producers** (ADR-0115
   chain): capability verification (ECAP.IR + DMAR flag),
   identity-bound accessors, live-pinned table ownership,
   publication readback, GCMD updates preserving existing valid
   GCMD state (read-modify-write discipline per spec where the
   register is readable; command-bit writes otherwise),
   bounded two-stable-readback polls on GSTS IRTPS/IRES, final
   verification sweep, and sealed evidence tokens feeding
   `GateCounts.int_remap_*`. No production caller until every
   gate has genuine evidence; DMA stays denied.
3. **QEMU acceptance required per stage**: capability/readback
   probe first (no writes), then publication, then enable —
   each landed only with exact-head CI evidence plus negative
   (tamper/stale/foreign) host tests.
