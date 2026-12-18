# ADR-0190: The I/O APIC's interrupts through VT-d remapping (QEMU smoke)

Status: Proposed (draft PR, stacked on ADR-0189; QEMU emulator evidence
from CI only, not physical hardware)

## Context

ADR-0124 proved VT-d interrupt remapping for one source: the EDU's MSI,
which the device itself sends in the remappable format.
`vtd_ir_runtime.rs` names the gap that is left: nothing converts the
I/O APIC's interrupts to the remappable format. ADR-0188 closed the
same gap for AMD-Vi. This ADR does it for VT-d.

Intel's VT-d specification is not used directly. Every encoding below
is used only where QEMU v8.2.2 and Linux v6.12 agree. The sources are
in `wolfos/refs`, with SHA-256 sums recorded there:

- QEMU v8.2.2:
  - `hw/intc/ioapic.c`: `ioapic_entry_parse` sends entry bits 63:48 as
    MSI address bits 19:4, bit 11 as address bit 2, and the vector,
    delivery mode and trigger as data. `ioapic_service` writes the
    message to the machine's `ioapic_as` with unspecified attributes.
  - `hw/i386/intel_iommu.c`:
    - `x86ms->ioapic_as` is the address space of
      `Q35_PSEUDO_DEVFN_IOAPIC` on the pseudo bus.
    - `vtd_mem_ir_write` passes `X86_IOMMU_SID_INVALID` for a write
      with unspecified attributes, so `vtd_irte_get` skips source-id
      validation for the I/O APIC.
    - `vtd_interrupt_remap_msi` takes index = index_h << 15 | index_l
      in the remappable format and adds the subhandle only when SHV is
      set. The I/O APIC never sets address bit 3, so SHV is 0. With SHV
      0 it only traces a vector or trigger that differs from the
      IRTE's.
    - A non-present IRTE reports fault reason 0x22
      (`VTD_FR_IR_ENTRY_P`) with the index.
  - `hw/i386/acpi-build.c` `build_dmar_q35`: the DRHD carries an I/O
    APIC device scope (type 3, enumeration id `ACPI_BUILD_IOAPIC_ID`,
    start bus `Q35_PSEUDO_BUS_PLATFORM` 0xff, one path entry for
    `Q35_PSEUDO_DEVFN_IOAPIC` 0x00).
  - `include/hw/i386/q35.h`: those two constants.
- Linux v6.12:
  - `drivers/iommu/intel/irq_remapping.c`:
    - `ir_parse_one_ioapic_scope` takes the I/O APIC's bus and devfn
      from the scope. It walks bridges with configuration reads when
      the path has more than one entry.
    - `set_ioapic_sid` writes source validation type "verify SID-SQ"
      with all 16 bits compared and sid = bus << 8 | devfn.
    - `fill_msi_msg` sets the format bit and the index fields.
      `intel_irq_remapping_prepare_irte` gives an I/O APIC the pin as
      subhandle.
  - `arch/x86/kernel/apic/io_apic.c` `ioapic_setup_msg_from_msi`:
    - The vector field holds "DMAR/IR: 8bit subhandle (ioapic.pin)".
    - The delivery mode is 0.
    - Bit 11 holds index bit 15.
    - Bit 48 holds the IR format bit.
    - Bits 63:49 hold index bits 14:0.
  - `arch/x86/include/asm/io_apic.h`: the IR view of
    `struct IO_APIC_route_entry`.

## Decision

1. The I/O APIC's source-id comes from the DMAR, never from a constant.
   `dmar_ioapic_scopes` collects every type-3 scope of every DRHD.
   `source_for(id)` then gives the unit, segment and
   sid = start_bus << 8 | device << 3 | function for the scope whose
   enumeration id is the MADT I/O APIC id. It refuses in four cases:
   - no scope names the id;
   - two scopes name it, on one unit or on two;
   - its path crosses a bridge, which would need configuration reads;
   - more scopes existed than the 16 kept.

   A malformed scope fails the whole table.
2. `ioapic_rte::vtd_remapped_rte(index, subhandle, ...)` builds the
   remappable entry:
   - IR format bit 48;
   - index bits 14:0 in bits 63:49;
   - index bit 15 in bit 11;
   - delivery mode 0;
   - the subhandle in the vector field.

   `vtd_remapped_rte_index` decodes it back exactly as QEMU does. It
   accepts nothing else, AMD-Vi's format included. The vector field
   carries the pin, as Linux writes it. QEMU does not check it against
   the IRTE, and the CPU receives the IRTE's vector.
3. The QEMU smoke stage runs while remapping is live, after the EDU MSI
   stage and before the translation-under-IR stage.
   1. It resolves COM1's ISA IRQ 4 through the MADT (an override or the
      ISA default) to its I/O APIC and pin. It requires active-high,
      edge-triggered delivery.
   2. It requires every pin masked, then saves the entry.
   3. It installs one present IRTE at index 0x2a through the queued
      invalidation path. The IRTE has vector 0x61, the BSP as
      destination, and the DMAR source-id with full-match validation,
      as Linux writes it.
   4. It writes the remappable entry and reads back the index QEMU will
      select.
   5. It raises the UART transmit-empty interrupt. The interrupt must
      latch alone at 0x61, be taken once, and record no fault.
   6. It removes the IRTE and raises the interrupt again. Nothing may
      latch or be taken. FRCD 0 must hold reason 0x22 for index 0x2a,
      and that record is then cleared.
   7. It restores the entry (masked), the UART, the IRTE (not present),
      the LAPIC SVR, the PIC masks and both temporary mappings on every
      path.
4. The I/O APIC page access and the COM1 registers move to a shared
   module, `qemu_ioapic_uart`, used by the AMD-Vi stage and this stage.
   The AMD-Vi stage behaves exactly as before.

## What this does not prove

- No source-id check for the I/O APIC. QEMU gives its writes no
  requester id and skips the check. The IRTE carries the right sid,
  but only hardware can show it is enforced. The fault record's
  source-id field is reported, not asserted.
- Emulator evidence only. Physical VT-d hardware, and I/O APICs behind
  bridges, are not exercised.
- Level-triggered and active-low entries are refused, not tested. The
  stage has no EOI path for a level entry's remote IRR.
- The production kernel still programs no I/O APIC entry in the
  remappable format. Production DMA stays denied.

## Consequences

- `make qemu-iommu-smoke` now requires five more lines:
  - `WOLFOS_QEMU_IOMMU_DMAR_IOAPIC_SCOPES`;
  - `..._IOAPIC_ROUTE`;
  - `..._IOAPIC_REMAPPED`;
  - `..._IOAPIC_BLOCKED`;
  - `..._IOAPIC_RESTORED`.

  Each must appear once and in order, with exact fields.
- Host tests cover the DMAR scope resolver (single hop, device and
  function, segments, other scope types, duplicates, bridges, the cap,
  malformed scopes) and the remappable encoding (every field, index bit
  15, read-only bits, refusal of the AMD-Vi format, reserved bits and a
  missing format bit).
