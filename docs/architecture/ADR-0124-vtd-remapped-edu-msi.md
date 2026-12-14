# ADR-0124: One present VT-d IRTE delivers a remapped EDU MSI

## Status

Accepted for the QEMU acceptance path only. Adds the first producer
that writes a present interrupt-remapping table entry
(`install_vtd_irte` / `remove_vtd_irte` in
`kernel/src/vtd_ir_runtime.rs`) and the QEMU proof that a device
MSI in remappable format reaches the BSP local APIC only through
that entry. No production caller: the kernel does not yet route its
own I/O APIC or MSI sources through IR, and production DMA stays
denied.

## Context

ADR-0123 enables and shuts down VT-d IR with an empty table. Bedo's
P1 direction asks for IRTE encoding, source-id checking, IEC
invalidation, MSI/MSI-X and negative tests. The encodings are
ADR-0122's (`vtd_irte`, `vtd_remapped_msi`, `vtd_iec_indexed`),
checked against QEMU v8.2.2 (the CI device). No new IOMMU register
is touched: IRTE slots live in the table frame, IEC goes through the
invalidation queue from ADR-0123, and the fault record is FRCD 0 at
0x220/0x228, which `CAP.FRO` (0x22 in the CI capability
0xd2008c222f0686) names and which the DMA-fault stage already reads.

QEMU behaviour this relies on (v8.2.2 source, saved under
`refs/qemu-v8.2.2/` with SHA-256 sums):

- `hw/pci/msi.c`/`pci.c`: an MSI is a 32-bit write through the
  device's bus-master address space, tagged with its requester-id
  (EDU at 00:02.0 is 0x0010). Bus mastering must be on.
- With translation off the no-DMAR address space still contains the
  IR region at 0xFEE00000, so the MSI goes through
  `vtd_interrupt_remap_msi` even with TE clear.
- A remappable MSI has address bit 4 set; the index is bits 19:5
  plus bit 2, plus the data sub-handle when SHV (bit 3) is set; data
  bits 31:16 must be zero.
- `vtd_irte_get` faults with 0x22 for a not-present entry and 0x26
  when SVT=1 and the requester-id does not match under the SQ mask;
  `vtd_report_ir_fault` records the index in FRCD low bits 63:48 and
  F, reason and SID in the high qword.
- `hw/intc/apic.c`: `apic_set_irq` latches IRR even with the CPU's
  IF clear; the CPU is interrupted only when SVR software-enables the
  APIC and the vector class is above PPR.
- `hw/misc/edu.c`: writing 0x60 raises the interrupt (one MSI per
  raise while MSI is enabled), 0x64 lowers it, 0x24 reads status.

## Decision

`install_vtd_irte(owner, platform, unit, token, index, vector,
apic_id, requester_id, max_polls)`:

- encodes the entry first (an invalid vector is refused before any
  access), refuses a zero poll budget or an index past the
  256-entry table, then re-checks the `VtdIrEnabled` token against
  the owner and live registers;
- requires the slot to read not-present, writes it, reads it back
  exactly, and invalidates that index through the queue with a wait
  descriptor before returning;
- returns a `VtdIrteInstalled` handle (not `Clone`) bound to the
  unit, owner epoch and IR generation.

`remove_vtd_irte` takes that handle by value, refuses one from
another unit, owner or generation, requires the slot to still hold
exactly the installed entry, writes not-present, reads it back and
invalidates the index.

The QEMU smoke (`verify_remapped_msi`, run while IR is live and
before the verified disable), with interrupts off throughout except
one bounded window:

1. Checks the BSP is in xAPIC mode, the LAPIC page is not RAM, EDU's
   MSI capability is the expected one (64-bit, no masking,
   disabled), and no fault is recorded.
2. Maps the LAPIC page UC into a vacant slot through the caller's
   page-table mapper, requires TPR 0 and empty IRR/ISR, masks the
   8259 pair, and software-enables the LAPIC with spurious vector
   0xFF.
3. Installs IRTE 7 (vector 0x61, fixed, physical, edge, destination
   the BSP's APIC id, SVT=1/SQ=0 for EDU's requester-id), programs
   EDU MSI with the remappable address for index 7 and data 0, and
   turns on bus mastering.
4. Positive: raises EDU once, sees IRR latch vector 0x61 with IF
   clear and no fault, then opens IF until the handler has run once
   and EOIed; IRR/ISR end clear, no spurious interrupt.
5. Not present: removes the entry, raises again, and requires a
   recorded fault with reason 0x22, index 7 and SID 0x10, nothing
   latched, nothing delivered; clears the record.
6. Wrong source: installs index 7 for requester-id 0x11, raises,
   and requires reason 0x26 with nothing delivered; removes it.
7. Restores MSI off, the EDU command word, SVR, the PIC masks and
   unmaps the LAPIC page, reading each back, on every path.

The MSI config writes live in `kernel/src/qemu_edu_msi.rs`, compiled
only with `qemu-iommu-smoke` and checked against EDU's exact
identity, so `pci.rs` discovery stays read-only; a contract test
guards that.

## Evidence

- Host: `vtd_ir_runtime_tests` adds install/remove tests against a
  fake that resolves interrupts like `vtd_irte_get` (present, SID,
  reserved bits, IR off); 162/162, 16/16 mutants of the new code
  killed.
- QEMU: `scripts/qemu_iommu_smoke.py` requires, once each and in
  order between `IR_REENABLE_REFUSED` and `IR_DISABLE_VERIFIED`,
  `IR_MSI_REMAPPED`, `IR_MSI_BLOCKED` (0x22), `IR_MSI_SID_BLOCKED`
  (0x26) and `IR_MSI_RESTORED`, with exact fields.
  `IR_MSI_RESTORED` reports the SVR it saved and the SVR it read
  back after restoring, and the validator requires them equal. It
  does not require the APIC to have been software-disabled before
  the stage: CI's first QEMU run read SVR 0x1ff at that point.

## Not done

- No production caller; I/O APIC RTE and MSI-X conversion to
  remappable format is later work.
- x2APIC destinations (EIME) are not exercised: QEMU 8.2.2 TCG does
  not expose x2APIC.
- Physical VT-d hardware: not validated.
- AMD-Vi IR: still no verified encoding source.
