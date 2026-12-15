# ADR-0177: AMD-Vi device-table entries carry an interrupt table that DMA changes keep

Status: Proposed (draft PR, stacked on ADR-0176)

## Context

ADR-0175 blocks DMA from every covered device, but every entry WolfOS
writes has word 2 zero, so IV=0 and QEMU 8.2.2 `amdvi_int_remap_msi`
forwards the device's MSIs untranslated. ADR-0174 pinned the word-2
encoding; nothing could write it, and every audit (`default_deny_audit`,
`contains_translation`, `is_blocked`) required word 2 to be zero. Worse,
`install_translation` and `block_translation` zeroed word 2, so once a
table was set, attaching or detaching DMA would have silently reopened
untranslated interrupt delivery.

## Decision

1. `AmdViDeviceTable::set_interrupt_table(device, table, len_field)`
   writes word 2 = `amdvi_dte_interrupt_quad(table, len_field)` (IV=1,
   IntCtl=remap, a 128-byte aligned root inside the physical width,
   length field at most 9, pass-through and reserved bits clear). Only
   an entry this OS wrote (blocked or an installed translation) whose
   word 2 is still zero takes one; words 0, 1 and 3 are left alone.
2. `interrupt_table(device)` reads it back, and only for a canonical
   device on this segment whose whole entry is one this OS wrote.
3. `clear_interrupt_table(device, table)` zeroes word 2 only when it
   names exactly `table`. It is documented as teardown only: IV=0
   forwards MSIs untranslated.
4. `install_translation` and `block_translation` keep word 2. Linux
   v6.12 does the same: `clear_dte_entry` rewrites data[0] and data[1]
   and never touches data[2], and `set_dte_irq_entry` changes only the
   interrupt fields of data[2].
5. Every audit accepts word 2 as zero or exactly a `set_interrupt_table`
   value, and refuses anything else (pass-through or abort IntCtl, a
   pass bit, a reserved bit, IV without remap, a length past 9, an
   unaligned or out-of-width root, a root with IV clear).

## Evidence

- Linux v6.12 `drivers/iommu/amd/iommu.c`
  (8764cd09fb529ddfa5bbad4a17f52be23988b42f4eeca18bedbdb302dcd2f977):
  `set_dte_irq_entry`, `clear_dte_entry`.
- Linux v6.12 `amd_iommu_types.h`
  (9c833e88dcb87210b465fbfc9d6564b805d6ad6217b823a403ad8965c63fdb97):
  `DTE_IRQ_REMAP_ENABLE`, `DTE_IRQ_REMAP_INTCTL`, `DTE_INTTABLEN_MASK`,
  `DTE_INTTAB_ALIGNMENT`.
- QEMU 8.2.2 `hw/i386/amd_iommu.c`
  (94e36c9e11a2cc638cd053e8b42863a0a88ba32a2d84eb9aafe0a05cbb249e65):
  `amdvi_int_remap_msi` (IV=0 forwards untranslated),
  `__amdvi_int_remap_msi` (IntCtl 0 abort, 1 pass, 2 remap, 3
  reserved), `amdvi_get_irte`, `amdvi_int_remap_legacy` (RemapEn=0
  target-aborts).
- Host test `amd_vi_interrupt_table_is_written_kept_through_attach_and_detach_and_audited`:
  the exact word, readback, refusal of a second table, survival through
  attach and detach, every refused root or length, wrong segment,
  non-canonical alias, out-of-range device, a foreign entry, ten foreign
  word-2 values against every audit, and clearing. 18 targeted
  mutations are all caught.

## Limits

- Nothing writes an interrupt table at run time yet. The next step is the
  AMD-Vi smoke stage: a zeroed (all `AMDVI_IRTE_BLOCKED`) table for
  blocked devices, one valid IRTE for the EDU's remapped MSI,
  INVALIDATE_DEVTAB_ENTRY and INVALIDATE_INTERRUPT_TABLE with a
  completion wait, and requester IDs from ADR-0176 (the I/O APIC at
  00:14.0) left without a blocking table.
- No emulator or hardware evidence in this change; host tests only.
- Production DMA stays denied.
