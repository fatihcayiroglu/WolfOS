# ADR-0179: Every default-deny AMD-Vi DTE blocks interrupts too

Status: Proposed (draft PR, stacked on ADR-0178)

## Context

ADR-0175 gives every covered device id the blocking DMA entry, but
word 2 stays zero there. With IV=0, QEMU 8.2.2 `amdvi_int_remap_msi`
copies the MSI through untranslated, so any device that is not the
EDU could still write an arbitrary vector to any LAPIC once the unit
is enabled. ADR-0178 showed this with the EDU itself: with IV=0 its
compatibility-format MSI reached the BSP.

The only interrupt-table encoding WolfOS may use is the one QEMU 8.2.2
and Linux v6.12 agree on (ADR-0174): IV=1, IntCtl=remap, a length
field of at most 9 (512 entries), pass-through bits clear. IntCtl=abort
would also stop MSIs in QEMU, but Linux never writes it, so it is not
used.

## Decision

1. `amdvi_ir::AMDVI_BLOCKING_IRT_ENTRIES` is 512 (length field 9) and
   `amdvi_blocking_irt_ok` accepts only 512 IRTEs that are all zero
   (RemapEn=0, Linux `irte_deactivate`). That covers every index a
   remappable MSI can select: QEMU reads the delivery mode from data
   bits 10:8 and remaps only fixed (0) and arbitrated (1), so the index
   is at most 0x1ff, and it reads the IRTE at `(data & 0x7ff) << 2`
   without checking IntTabLen. Every other delivery mode is refused
   once IV=1 (SMI and the reserved modes always; NMI, INIT and ExtInt
   because word 3's pass bits are zero).
2. `AmdViDeviceTable::block_interrupts(table, exempt)` writes word 2 =
   IV, remap, `table`, length 9 into every covered entry except the
   exempt device ids. It refuses, writing nothing, when any entry is
   not one this OS wrote, any entry already has a table, an exempt id
   is not covered, the root is not a valid table root, or the table
   lies inside the device table itself. It runs before the unit is
   enabled, so no device-table cache can hold the old word 2.
3. `replace_interrupt_table(device, old, new, len)` moves one entry
   between tables in a single store of word 2, so the entry never
   passes through IV=0. `interrupt_audit(blocking)` counts entries on
   the blocking table, on their own table, and at IV=0, and fails on
   any entry this OS did not write or on the blocking root with another
   length. `interrupts_untranslated(device)` reads back an exempt entry.
4. The exempt ids are the I/O APIC requester ids that this unit's IVRS
   special entries name (ADR-0176). QEMU's I/O APIC interrupts carry
   requester id 00:14.0 (`AMDVI_IOAPIC_SB_DEVID`); putting it on the
   blocking table before I/O APIC remapping exists would drop the
   platform's legacy interrupts. Without such an entry the smoke fails.
5. The AMD-Vi smoke takes a twelfth PMM frame for the blocking table,
   checks it is all zero, installs it after the default-deny audit and
   before the rings are published, and prints
   `WOLFOS_QEMU_AMDVI_INTERRUPT_DEFAULT_BLOCK` (255 blocking, 0 own, 1
   untranslated, the EDU on the blocking table) and one
   `WOLFOS_QEMU_AMDVI_INTERRUPT_EXEMPT device_id=0xa0` line.
6. The ADR-0178 stage now starts from the blocking table: the EDU's
   compatibility-format MSI (data 0x61, so IRTE 0x61 of the blocking
   table) must not latch or be taken
   (`WOLFOS_QEMU_AMDVI_MSI_DEFAULT_BLOCKED`). The EDU then moves to its
   own table by `replace_interrupt_table`, is delivered, and is blocked
   by an invalid IRTE as before. Teardown moves it back to the blocking
   table (with DTE and interrupt-table invalidations) instead of
   clearing word 2, and the restored line carries the audit
   (255/0/1). The checker requires all of this in order, and that the
   EDU's own table is not the blocking table.

## Consequences

- Once the unit is enabled, no covered device but the I/O APIC can
  deliver an MSI untranslated. The untranslated-delivery baseline from
  ADR-0178 is gone; the remapped stage is the positive control that
  the EDU's MSI path works.
- I/O APIC remapping is not done: 00:14.0 stays at IV=0. HPET special
  entries are not exempt, so an HPET MSI would be dropped; WolfOS does
  not use HPET MSIs. The IOMMU's own MSI is not used.
- Production DMA stays denied. This is QEMU emulator evidence from CI
  only, not physical-hardware evidence, and register and table
  encodings still come only from QEMU 8.2.2 and Linux v6.12 where they
  agree (the AMD IOMMU specification was not reachable).
