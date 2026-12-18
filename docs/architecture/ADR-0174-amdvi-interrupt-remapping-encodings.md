# ADR-0174: AMD-Vi interrupt-remapping encodings from two cross-checked sources

Status: Proposed (draft PR, stacked on ADR-0173)

## Context

AMD-Vi interrupt remapping was deferred (ADR-0116, checkpoint 89)
because AMD's IOMMU specification (publication 48882) cannot be
fetched here: the proxy refuses www.amd.com. VT-d interrupt remapping
was unblocked (ADR-0122) by reading QEMU's model, the emulator CI
runs, instead of the Intel PDF. The project reference set already
holds the AMD equivalents, so the same standard can be applied, made
stricter: a field is used only where two independent implementations
agree.

Sources (`wolfos/refs`, SHA-256 in its SHA256SUMS):

- QEMU v8.2.2 `hw/i386/amd_iommu.h`
  `52453017f13732f07381cc568d976914f2ed42d4022fad978d8ba8eb00729e67`
- QEMU v8.2.2 `hw/i386/amd_iommu.c`
  `94e36c9e11a2cc638cd053e8b42863a0a88ba32a2d84eb9aafe0a05cbb249e65`
- Linux v6.12 `drivers/iommu/amd/amd_iommu_types.h`
  `9c833e88dcb87210b465fbfc9d6564b805d6ad6217b823a403ad8965c63fdb97`
- Linux v6.12 `drivers/iommu/amd/iommu.c`
  `8764cd09fb529ddfa5bbad4a17f52be23988b42f4eeca18bedbdb302dcd2f977`

No code was copied; only field positions and values.

## Decision

New `kernel/src/amdvi_ir.rs`, pure `const fn`s, legacy 32-bit IRTE
format only (guest virtual APIC off):

1. DTE quadword 2 (`amdvi_dte_interrupt_quad`): IV bit 0, table length
   `n` at 4:1 (`2^n` entries), table root, IntCtl 2 (remap) at 61:60.
   `n` is at most 9 (Linux: hardware supports 512 IRTEs). The root must
   be non-zero, 128-byte aligned (Linux allocation; QEMU needs 64) and
   below bit 51: Linux masks 51:6 but QEMU reads only 50:6, so bit 51
   is refused. `amdvi_dte_interrupt_readback` accepts only the exact
   value WolfOS would write.
2. IRTE (`amdvi_irte`): valid, fixed delivery, no suppress-fault, no
   request EOI, physical destination mode, destination 15:8, vector
   23:16 (0x20..=0xfe). Bit 7 stays clear: Linux reserves it, QEMU
   reads it as guest mode and refuses it. `AMDVI_IRTE_BLOCKED` (0) is
   Linux `irte_deactivate`; QEMU target-aborts it.
3. MSI (`amdvi_remappable_msi`): address 0xfee00000, data = index
   (Linux `fill_msi_msg`; QEMU reads data 10:0 as the index). QEMU also
   reads data 10:8 as delivery mode and remaps only fixed or
   arbitrated, so WolfOS uses indices below 256 (fixed) and inside the
   table.
4. INVALIDATE_INTERRUPT_TABLE (`amdvi_cmd_invalidate_interrupt_table`):
   opcode 5 at 63:60, device id at 15:0, everything else zero.
5. Pass-through bits (INIT, ExtInt, NMI, LINT0, LINT1) stay clear and
   quadword 3 stays zero. The sources disagree on where they live
   (Linux quadword 2 bits 56–58, 62–63; QEMU quadword 3) and QEMU
   refuses any nonzero quadword 3, so clear is the only value both
   read the same way: no pass-through.
6. `AMDVI_CONTROL_GA_ENABLE` (bit 17) is named so a producer can
   require it clear; the legacy format is only valid then.

## Finding recorded for the next step

Both sources treat IV = 0 as "forward interrupts untranslated" (QEMU
`amdvi_int_remap_msi` copies the message). WolfOS's blocked DTE today
sets only V and TV, so a blocked device's DMA is stopped but its MSI
writes are not remapped. A device's interrupts are only contained once
its DTE also carries IV = 1, IntCtl = remap and a table whose entries
are all `AMDVI_IRTE_BLOCKED`. That runtime producer (with readback,
INVALIDATE_INTERRUPT_TABLE and completion wait) is the next step; this
ADR only fixes the encodings it will use.

## Evidence

- Host tests: 305 pass (8 new). Literal DTE, IRTE, MSI and command
  values; decoding as QEMU does it and composition as Linux does it;
  every refusal (zero, unaligned, bit 51, length 10, reserved vectors,
  index outside the table or at 256); readback refuses every flipped
  bit that matters.
- Mutations: 25 of 25 caught.
- `make test` passes. Kernel and host-test warnings unchanged
  (354/288/290/288/326; host 5).
- No QEMU stage yet: nothing writes these values.

## Limits

- Not checked against AMD's specification, which this environment
  cannot reach. Agreement of QEMU and Linux is the evidence; physical
  AMD hardware is unverified.
- QEMU does not read the table length; an index beyond `2^n` is
  refused here but its hardware behavior is unverified.
- Guest virtual APIC (128-bit IRTE) and x2APIC destinations are not
  encoded.
- Production DMA stays denied: there is still no AMD-Vi interrupt
  remapping producer and no production validator caller.
