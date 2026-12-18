# ADR-0188: The I/O APIC's interrupts through AMD-Vi remapping (QEMU smoke)

Status: Proposed (draft PR, stacked on ADR-0187; QEMU emulator evidence
from CI only, not physical hardware)

## Context

ADR-0179 put every covered device id on the shared all-invalid
interrupt table before the AMD-Vi unit is enabled, except the I/O APIC
requester ids that the unit's IVRS special entries name. On QEMU that
is 00:14.0 (`AMDVI_IOAPIC_SB_DEVID`, devid 0xa0). Its entry stays at
IV=0, so every I/O APIC message reaches the LAPIC untranslated. ADR-0179
recorded "I/O APIC remapping is not done" as an open item.

AMD's IOMMU specification (publication 48882) cannot be fetched from
this environment. Every encoding below is used only where QEMU v8.2.2
and Linux v6.12 agree. The sources are in `wolfos/refs`, with SHA-256
sums recorded there:

- QEMU v8.2.2:
  - `hw/intc/ioapic.c`: `ioapic_entry_parse`, `ioapic_service`,
    `ioapic_set_irq`, `ioapic_mem_read`, `ioapic_mem_write`.
  - `hw/intc/ioapic_internal.h`.
  - `hw/char/serial.c`: `serial_update_irq` and the IER write.
  - `hw/i386/amd_iommu.c`: `amdvi_mem_ir_write`,
    `amdvi_int_remap_msi`, `amdvi_get_irte`,
    `amdvi_int_remap_legacy`. The I/O APIC address space is the one
    for devid 0xa0.
  - `hw/i386/acpi-common.c`: `acpi_build_madt`, `build_ioapic`,
    `build_xrupt_override`.
- Linux v6.12:
  - `arch/x86/kernel/apic/io_apic.c`: `struct io_apic`,
    `__ioapic_read_entry`, `ioapic_setup_msg_from_msi`.
  - `arch/x86/include/asm/io_apic.h`: `struct IO_APIC_route_entry`.
  - `drivers/iommu/amd/iommu.c`: `irq_remapping_alloc` gives an I/O
    APIC pin the IRTE index of the pin; `fill_msi_msg` sets MSI data to
    the index.
  - `include/acpi/actbl2.h`: MADT interrupt source override and the
    MPS INTI flags.
  - `include/uapi/linux/serial_reg.h`.

Both sources agree on the AMD-Vi format of an I/O APIC entry:

- Linux sets the entry's vector field to data bits 7:0 and its delivery
  mode to data bits 10:8. Destination mode, IR format and IR index are
  zero.
- QEMU's I/O APIC rebuilds data from the entry as
  `vector | delivery mode << 8 | trigger << 15`.
- AMD-Vi picks the IRTE at data bits 10:0 for fixed or arbitrated
  delivery.

So the entry's vector field is the IRTE index, not the vector the CPU
receives.

## Decision

1. `acpi_tables::MadtSummary` now also keeps:
   - each I/O APIC's first GSI;
   - up to 16 bus-0 interrupt source overrides.

   Two new methods:
   - `isa_irq_route(irq)` gives the override's GSI and flags, or the
     IRQ itself with flags 0 when there is none. It gives `None` when an
     override was lost (more than 16, or a bus other than ISA) or two
     name the same IRQ.
   - `io_apic_for_gsi(gsi)` picks the I/O APIC with the highest first
     GSI at or below `gsi`. It gives `None` when two I/O APICs start at
     that GSI, or when the MADT listed more I/O APICs than were kept.
2. A new pure module, `ioapic_rte`, holds:
   - the register offsets (IOREGSEL 0x00, IOWIN 0x10, version register
     1, redirection registers `0x10 + 2 * pin` and `+ 1`);
   - the entry bits;
   - `isa_inti(flags)`. "Conforms" on an ISA IRQ means active high and
     edge. The reserved value 2 and any upper bit are refused.
   - `amdvi_remapped_rte(index, ...)`, for indices below 256 only, so
     the delivery mode stays fixed;
   - `amdvi_remapped_rte_index(entry)`, which decodes only an entry
     that is exactly in that format.
3. Before the AMD-Vi smoke touches the unit, it resolves COM1's ISA
   IRQ 4:
   - its GSI and flags, which must mean active high and edge;
   - the I/O APIC that serves the GSI;
   - that I/O APIC's single IVRS special entry. It must be on this unit
     and be one of the exempt ids.
   - The I/O APIC page must not be RAM.
4. A new stage runs after the EDU MSI stage (ADR-0178/0179), with the
   unit still enabled. It uses a thirteenth PMM frame as the I/O APIC
   id's own 256-entry table.
   - It requires:
     - every one of the I/O APIC's entries reads masked;
     - the UART has IER 0 and no interrupt pending;
     - the device-table entry is at IV=0.
   - It writes IRTE `pin` (vector 0x61 to the BSP) and moves the entry
     from IV=0 to that table. Then it invalidates the DTE and the table,
     each with a completion wait.
   - It writes the pin's entry as `amdvi_remapped_rte(pin)` and reads it
     back. The vector field is 4; the CPU vector is 0x61.
   - It raises COM1's transmit-empty interrupt once (IER.THRI 0 to 1
     with LSR.THRE set). That interrupt must latch alone at 0x61 with IF
     clear, then be taken once and EOIed.
   - It makes the IRTE invalid, invalidates the table with a completion
     wait, and raises the interrupt again. Nothing may latch or be
     taken.
   - Teardown restores all of the following on every path:
     - UART IER 0;
     - the saved, masked entry;
     - DTE word 2 back to IV=0, with both invalidations;
     - the IRTE zero;
     - the SVR and the PIC masks;
     - both temporary mappings.

     The restored line carries the interrupt audit, which must again
     read 255 blocking, 0 own and 1 untranslated.
5. The checker requires these four lines, in order, after the EDU MSI
   stage's restored line and before the detach:
   - `WOLFOS_QEMU_AMDVI_IOAPIC_ROUTE`
   - `..._REMAPPED`
   - `..._BLOCKED`
   - `..._RESTORED`

   It also requires:
   - exactly the invalidations above between them, and none before the
     route line;
   - an I/O APIC table that is neither the blocking table nor the EDU's
     table;
   - a saved entry that was masked and is restored exactly.

   The frame count in the released line is now 13.

## Consequences

- On QEMU, the I/O APIC's requester id is shown to be remapped by the
  same AMD-Vi table format as an endpoint's MSI. An entry whose IRTE is
  invalid is dropped.
- The steady state is unchanged: after the stage, 00:14.0 is back at
  IV=0 and its pins are masked as before. Running the platform's legacy
  interrupts through remapping all the time needs an I/O APIC driver
  that programs every entry in this format. That driver is not built
  yet.
- Level-triggered pins are refused by this stage. A remote IRR needs an
  EOI path that this smoke does not exercise.
- HPET special entries remain on the blocking table (ADR-0179).
- Production DMA stays denied. No physical hardware was used. The UART
  and I/O APIC behaviour relied on is QEMU 8.2.2's. The checker's exact
  values (I/O APIC id 0 at 0xfec00000, 24 pins, devid 0xa0) are QEMU's.
