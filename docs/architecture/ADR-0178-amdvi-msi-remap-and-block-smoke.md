# ADR-0178: QEMU shows an EDU MSI remapped through an AMD-Vi IRTE and then blocked

Status: Proposed (draft PR, stacked on ADR-0177)

## Context

ADR-0175 blocks DMA from every covered device id, but those entries
have IV=0, so QEMU 8.2.2 forwards every MSI untranslated. ADR-0174
pinned the IRTE, remappable-MSI and INVALIDATE_INTERRUPT_TABLE
encodings and ADR-0177 let a DTE carry an interrupt table, but nothing
had shown at run time that an MSI is translated through that table, or
that an invalid IRTE stops it. The VT-d smoke has had that evidence
since ADR-0124.

## Decision

1. The xAPIC harness of the VT-d MSI stage (MSI and spurious vectors,
   their IDT handlers, delivery counters, PIC masks, a temporary UC
   xAPIC mapping) moves to `qemu_lapic_msi`, compiled for both QEMU
   IOMMU smokes. The VT-d stage keeps its behavior; only its slot is now
   a parameter. `qemu_edu_msi` and `current_bsp_xapic` are compiled for
   both smokes.
2. `AmdViCommandBuffer::invalidate_interrupt_table(device, head)` emits
   `amdvi_cmd_invalidate_interrupt_table` for one canonical requester on
   the ring's segment.
3. The AMD-Vi smoke takes an eleventh PMM frame for a 256-entry legacy
   interrupt table and, after the event-log check and before the EDU is
   detached, while its translation is live:
   - baseline: with word 2 zero (IV=0) a compatibility-format MSI to
     vector 0x61 reaches the BSP LAPIC untranslated;
   - remapped: IRTE 0x62 = valid, fixed, physical, destination = BSP
     xAPIC id, vector 0x61; `set_interrupt_table` publishes the table,
     then INVALIDATE_DEVTAB_ENTRY and INVALIDATE_INTERRUPT_TABLE each
     complete with a completion wait; the remappable MSI (address
     0xfee00000, data 0x62) must latch 0x61 and nothing else at IRR
     before interrupts are enabled, then be taken once. The data value
     differs from the vector, so an MSI that bypassed the table would
     latch 0x62 and fail before interrupts are enabled;
   - blocked: the IRTE is set to `AMDVI_IRTE_BLOCKED` and the table is
     invalidated with a completion wait; the same MSI must latch
     nothing and be taken zero times while interrupts are briefly on;
   - restore on every path: MSI and bus mastering off, word 2 cleared
     and both invalidations repeated, the IRTE zero, SVR, PIC masks and
     the LAPIC mapping restored.
4. The checker requires the four stage lines exactly once, in order
   between the event log and the detach, with exactly the invalidations
   above between them, and `FRAMES_OK released=11`.

The legacy 32-bit IRTE is used only after CONTROL reads GA disabled.
The I/O APIC requester (00:14.0, ADR-0176) is not touched.

## Evidence

- QEMU 8.2.2 `hw/i386/amd_iommu.c`
  (94e36c9e11a2cc638cd053e8b42863a0a88ba32a2d84eb9aafe0a05cbb249e65):
  `amdvi_mem_ir_write` (requester id from the MSI's attributes),
  `amdvi_int_remap_msi` (IV=0 forwards; `intremap=on` required; data
  bits 10:8 fixed or arbitrated are remapped), `__amdvi_int_remap_msi`
  (IntCtl remap; legacy path while GA is off), `amdvi_get_irte`
  (offset `(data & 0x7ff) << 2`), `amdvi_int_remap_legacy` (RemapEn=0
  target-aborts, no delivery), `amdvi_inval_inttable` (bits 59:16 and
  the second quadword must be zero), `amdvi_validate_dte` (reserved
  word-2 bits 0x08f0000000000000).
- QEMU 8.2.2 `amd_iommu.h`
  (52453017f13732f07381cc568d976914f2ed42d4022fad978d8ba8eb00729e67):
  `union irte`.
- QEMU 8.2.2 `hw/misc/edu.c`
  (198754be868d35d72dd7f83c91491856cbd76cf5d9fc4ad71bf950ab761d7ad6)
  and `hw/pci/msi.c`
  (fdd8a4d9beeeb7df6d4beb61cb514b8be35377cf51f5ee38598c288c0dcf9e04):
  the EDU raises its MSI through the device's bus-master address space.
- Host test `amd_vi_interrupt_table_invalidation_names_the_requester_only`
  (exact words, wrong segment, non-canonical function, full ring); four
  targeted mutations are all caught. Checker tests cover order, every
  required invalidation, and each field of the four lines.
- QEMU evidence comes only from CI (`make qemu-amdvi-smoke`); the PR
  body quotes the real lines once CI runs.

## Limits

- Emulator evidence only. QEMU logs no event for a target-aborted MSI;
  hardware may, and this stage does not claim either way.
- Only the EDU gets a table. Default-deny DTEs (ADR-0175) still have
  IV=0, so other devices' MSIs are still forwarded untranslated. The
  next step is a blocking table (every IRTE invalid) for each blocked
  device id except the I/O APIC's, and then IOAPIC remapping.
- Production DMA and production interrupt remapping stay off.
