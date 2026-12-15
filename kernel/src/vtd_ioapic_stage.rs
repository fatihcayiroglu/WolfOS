//! ADR-0190: the I/O APIC's interrupts through VT-d interrupt
//! remapping, in the QEMU smoke only.
//!
//! The EDU stage (ADR-0124) proves remapping for an MSI the device
//! sends in the remappable format. This stage, run while remapping is
//! live and after that one, does the same for the I/O APIC: it takes
//! the I/O APIC's source-id from its DMAR device scope, installs one
//! present IRTE for it, programs the pin ISA IRQ 4 (COM1) reaches in
//! the VT-d remappable format (IR format bit, index in the IR fields,
//! the pin as subhandle in the vector field), shows the UART's
//! transmit-empty interrupt delivered only on the IRTE's vector, then
//! blocked with QEMU's not-present fault for that index once the IRTE
//! is removed, and restores the entry, the UART and the LAPIC state.
//!
//! QEMU 8.2.2 sends the I/O APIC's messages with unspecified memory
//! attributes, so `vtd_mem_ir_write` passes `X86_IOMMU_SID_INVALID`
//! and `vtd_irte_get` skips source-id validation for them. The IRTE
//! carries the DMAR source-id with full-match validation as Linux
//! v6.12 `set_ioapic_sid` writes it, but this stage claims no
//! source-id check for the I/O APIC: QEMU does not perform one.

use super::*;
use crate::acpi_tables::{DmarIoApicError, DmarIoApicScopes, MadtSummary};
use crate::ioapic_rte::{
    IOAPIC_REG_VERSION, IOAPIC_RTE_DELIVERY_MODE_MASK, IOAPIC_RTE_LEVEL, IOAPIC_RTE_READ_ONLY,
    IOAPIC_RTE_VECTOR_MASK, ioapic_redirection_entries, isa_inti, vtd_remapped_rte,
    vtd_remapped_rte_index,
};
use crate::qemu_ioapic_uart::{
    COM1_ISA_IRQ, UART_IER, UART_IER_THRI, UART_LCR, UART_LCR_DLAB, UART_LSR, UART_LSR_EMPTY,
    uart_quiet,
};
use crate::vtd_ir::VTD_IRTE_NOT_PRESENT;

/// Vacant slot after the xAPIC slot for the I/O APIC page.
const IOAPIC_SLOT: u64 = LAPIC_SLOT + PAGE_BYTES;
const _: () = assert!(IOAPIC_SLOT != TEST_SLOT && IOAPIC_SLOT != EDU_TEST_SLOT);
/// IRTE the I/O APIC's entry names. Linux allocates any free index;
/// this one is apart from the EDU stage's and not equal to the pin, so
/// the decode cannot pass by reading the vector field.
const IR_IOAPIC_INDEX: u16 = 0x2a;
const _: () = assert!(IR_IOAPIC_INDEX != IR_MSI_INDEX && (IR_IOAPIC_INDEX as usize) < VTD_IR_TABLE_ENTRIES);

/// Where ISA IRQ 4 arrives and the source-id the DMAR gives its I/O
/// APIC on this unit, resolved before the stage touches anything.
#[derive(Clone, Copy, Debug)]
pub(super) struct VtdIoApicRoute {
    gsi: u32,
    flags: u16,
    io_apic_id: u8,
    base: u64,
    gsi_base: u32,
    source_id: u16,
}

impl VtdIoApicRoute {
    /// COM1's GSI and flags (an override or the ISA default), the I/O
    /// APIC that serves the GSI, and that I/O APIC's DMAR source-id,
    /// which must be on `unit_base` in `segment`. The trigger must be
    /// edge and the polarity high: the stage has no EOI path for a
    /// level-triggered entry's remote IRR.
    pub(super) fn resolve(
        madt: Option<&MadtSummary>,
        scopes: Option<&DmarIoApicScopes>,
        segment: u16,
        unit_base: u64,
    ) -> Result<Self, &'static str> {
        let madt = madt.ok_or("no_madt")?;
        let scopes = scopes.ok_or("no_dmar_ioapic_scopes")?;
        let (gsi, flags) = madt.isa_irq_route(COM1_ISA_IRQ).ok_or("isa_route_unknown")?;
        let (active_low, level) = isa_inti(flags).map_err(|_| "isa_flags")?;
        if active_low || level {
            return Err("isa_irq_not_active_high_edge");
        }
        let (_, io_apic_id, base, gsi_base) = madt.io_apic_for_gsi(gsi).ok_or("no_ioapic_for_gsi")?;
        let source = scopes.source_for(io_apic_id).map_err(|error| match error {
            DmarIoApicError::Incomplete => "dmar_ioapic_scopes_incomplete",
            DmarIoApicError::NotListed => "ioapic_not_in_dmar",
            DmarIoApicError::Duplicate => "ioapic_twice_in_dmar",
            DmarIoApicError::BridgedPath => "ioapic_scope_bridged",
        })?;
        if source.segment != segment || source.register_base != unit_base {
            return Err("ioapic_on_other_unit");
        }
        if base & 0xf != 0 {
            return Err("ioapic_base_unaligned");
        }
        Ok(Self { gsi, flags, io_apic_id, base, gsi_base, source_id: source.source_id })
    }

    fn page(&self) -> u64 {
        self.base & !(PAGE_BYTES - 1)
    }

    fn offset(&self) -> usize {
        (self.base & (PAGE_BYTES - 1)) as usize
    }
}

struct Saved {
    lapic_base: u64,
    svr: u32,
    pic_master: u8,
    pic_slave: u8,
    rte: u64,
    entries: u32,
    pin: u32,
}

fn read_rte(offset: usize, pin: u32, entries: u32) -> Option<u64> {
    crate::qemu_ioapic_uart::read_rte(IOAPIC_SLOT, offset, pin, entries)
}

fn write_rte(offset: usize, pin: u32, entries: u32, value: u64) -> bool {
    crate::qemu_ioapic_uart::write_rte(IOAPIC_SLOT, offset, pin, entries, value)
}

fn masked_pins(offset: usize, entries: u32) -> u32 {
    crate::qemu_ioapic_uart::masked_pins(IOAPIC_SLOT, offset, entries)
}

/// The LAPIC's IRR holds `vector` and nothing else.
fn lapic_irr_only(vector: u8) -> bool {
    (0..8).all(|bank| {
        let expected = if usize::from(vector / 32) == bank { 1 << (vector % 32) } else { 0 };
        lapic_read(LAPIC_IRR + bank * 0x10) == expected
    })
}

/// The MSI QEMU 8.2.2's I/O APIC sends for `entry`
/// (`ioapic_entry_parse`): address 0xfee00000 | entry bits 63:48 << 4
/// | entry bit 11 << 2; data vector | delivery mode << 8 | trigger <<
/// 15. Reported, not relied on.
const fn ioapic_msi(entry: u64) -> (u32, u32) {
    let address = 0xfee0_0000 | (((entry >> 48) & 0xffff) << 4) as u32 | (((entry >> 11) & 1) << 2) as u32;
    let data = (entry & IOAPIC_RTE_VECTOR_MASK)
        | (entry & IOAPIC_RTE_DELIVERY_MODE_MASK)
        | if entry & IOAPIC_RTE_LEVEL != 0 { 1 << 15 } else { 0 };
    (address, data as u32)
}

/// Raise COM1's transmit-empty interrupt once (IER.THRI 0 -> 1 with
/// LSR.THRE set). Expected delivered: it must latch alone at
/// IR_MSI_VECTOR with IF clear, then be taken once and EOIed. Expected
/// blocked: nothing latches or is taken. The UART interrupt is off
/// again on every path before this returns.
fn raise(delivered: bool) -> Result<(), &'static str> {
    if !(0..IR_POLLS).any(|_| port_in(UART_LSR) & UART_LSR_EMPTY == UART_LSR_EMPTY) {
        return Err("uart_not_empty");
    }
    if !uart_quiet() {
        return Err("uart_not_quiet");
    }
    let before = IR_MSI_COUNT.load(Ordering::SeqCst);
    port_out(UART_IER, UART_IER_THRI);
    let latched = (0..IR_POLLS).any(|_| !lapic_bank_empty(LAPIC_IRR));
    let alone = lapic_irr_only(IR_MSI_VECTOR);
    let mut outcome = Ok(());
    if delivered && !(latched && alone) {
        outcome = Err("ioapic_irq_not_latched_alone");
    } else if !delivered && latched {
        outcome = Err("blocked_ioapic_irq_latched");
    }
    if outcome.is_ok() {
        x86_64::instructions::interrupts::enable();
        for _ in 0..IR_POLLS {
            if IR_MSI_COUNT.load(Ordering::SeqCst) != before {
                break;
            }
            core::hint::spin_loop();
        }
        x86_64::instructions::interrupts::disable();
    }
    port_out(UART_IER, 0);
    let quiet = uart_quiet();
    outcome?;
    let taken = IR_MSI_COUNT.load(Ordering::SeqCst) - before;
    let idle = lapic_bank_empty(LAPIC_IRR) && lapic_bank_empty(LAPIC_ISR);
    if taken != u32::from(delivered)
        || !idle
        || IR_SPURIOUS_COUNT.load(Ordering::SeqCst) != 0
        || !quiet
    {
        return Err(if delivered { "ioapic_irq_delivery" } else { "blocked_ioapic_irq_delivered" });
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn body(
    platform: &mut SmokeIrPlatform<'_, '_>,
    owner: &mut VtdUnitOwner,
    unit: DeclaredUnit,
    token: &VtdIrEnabled,
    route: &VtdIoApicRoute,
    apic_id: u8,
    saved: &Saved,
    installed: &mut Option<crate::iommu_backend::VtdIrteInstalled>,
) -> Result<(), &'static str> {
    let offset = route.offset();
    if lapic_read(LAPIC_TPR) != 0 {
        return Err("lapic_tpr_nonzero");
    }
    if !lapic_bank_empty(LAPIC_IRR) || !lapic_bank_empty(LAPIC_ISR) {
        return Err("lapic_irr_or_isr_busy");
    }
    port_out(PIC_MASTER_DATA, 0xff);
    port_out(PIC_SLAVE_DATA, 0xff);
    if port_in(PIC_MASTER_DATA) != 0xff || port_in(PIC_SLAVE_DATA) != 0xff {
        return Err("pic_mask");
    }
    IR_MSI_COUNT.store(0, Ordering::SeqCst);
    IR_SPURIOUS_COUNT.store(0, Ordering::SeqCst);
    IR_LAPIC_EOI.store(LAPIC_SLOT + LAPIC_EOI as u64, Ordering::SeqCst);
    lapic_write(LAPIC_SVR, (saved.svr & !0xff) | LAPIC_SVR_ENABLE | u32::from(IR_SPURIOUS_VECTOR));
    if lapic_read(LAPIC_SVR) & (LAPIC_SVR_ENABLE | 0xff)
        != LAPIC_SVR_ENABLE | u32::from(IR_SPURIOUS_VECTOR)
    {
        return Err("lapic_svr");
    }

    // One present IRTE for the I/O APIC's DMAR source-id, invalidated
    // through the queue with a wait, before the entry is unmasked.
    let irte_installed = install_vtd_irte(
        owner, platform, unit, token, IR_IOAPIC_INDEX, IR_MSI_VECTOR, apic_id, route.source_id,
        MAX_REGISTER_POLLS,
    )
    .map_err(|_| "irte_install")?;
    let irte = irte_installed.entry();
    *installed = Some(irte_installed);
    let pin = u8::try_from(saved.pin).map_err(|_| "pin_above_subhandle")?;
    let rte = vtd_remapped_rte(IR_IOAPIC_INDEX, pin, false, false, false);
    if !write_rte(offset, saved.pin, saved.entries, rte) {
        return Err("rte_write");
    }
    let selected = read_rte(offset, saved.pin, saved.entries).and_then(vtd_remapped_rte_index);
    if selected != Some(IR_IOAPIC_INDEX) {
        return Err("rte_index_readback");
    }
    raise(true)?;
    let fault_after = read_ir_fault(platform).map_err(|_| "fault_read")?;
    if fault_after.0 & (VT_D_FSTS_PPF | VT_D_FSTS_PFO) != 0 || fault_after.2 & VT_D_FRCD_PRESENT != 0 {
        return Err("remapped_ioapic_faulted");
    }
    let (msi_address, msi_data) = ioapic_msi(rte);
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_IOMMU_IOAPIC_REMAPPED pin={} index={IR_IOAPIC_INDEX:#x} sid={:#x} irte_lo={:#x} irte_hi={:#x} rte={rte:#x} msi_addr={msi_address:#x} msi_data={msi_data:#x} vector={IR_MSI_VECTOR:#x} apic_id={apic_id} delivered=1 fsts={:#x}\n",
        saved.pin, route.source_id, irte[0], irte[1], fault_after.0,
    ));

    // Blocked: the same entry once the IRTE is not present again. The
    // fault names the index; QEMU records no requester for the I/O
    // APIC's write, so its source-id field is reported, not checked.
    let removed = installed.take().ok_or("irte_missing")?;
    remove_vtd_irte(owner, platform, unit, token, removed, MAX_REGISTER_POLLS)
        .map_err(|_| "irte_remove")?;
    raise(false)?;
    let mut record = None;
    for _ in 0..IR_POLLS {
        let fault = read_ir_fault(platform).map_err(|_| "fault_read")?;
        if fault.0 & VT_D_FSTS_PPF != 0 && fault.2 & VT_D_FRCD_PRESENT != 0 {
            record = Some(fault);
            break;
        }
        core::hint::spin_loop();
    }
    let (fsts, lo, hi) = record.ok_or("no_fault_record")?;
    let cleared = clear_ir_fault(platform);
    if fsts & VT_D_FSTS_PFO != 0
        || (hi >> VT_D_FRCD_REASON_SHIFT) as u8 != IR_FAULT_NOT_PRESENT
        || (lo >> 48) as u16 != IR_IOAPIC_INDEX
        || !cleared
    {
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_IOMMU_FAIL ioapic_blocked fsts={fsts:#x} lo={lo:#x} hi={hi:#x} cleared={}\n",
            u8::from(cleared),
        ));
        return Err("blocked_ioapic_fault_mismatch");
    }
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_IOMMU_IOAPIC_BLOCKED reason={:#x} index={:#x} fsts={fsts:#x} frcd_lo={lo:#x} frcd_hi={hi:#x} fault_sid={:#x} irr=0 delivered=0 total_delivered={} fault_cleared=1\n",
        (hi >> VT_D_FRCD_REASON_SHIFT) as u8,
        lo >> 48,
        hi as u16,
        IR_MSI_COUNT.load(Ordering::SeqCst),
    ));
    Ok(())
}

/// ADR-0190 stage, run while interrupt remapping is live after the EDU
/// stage: the I/O APIC's message remapped through a present IRTE for
/// its DMAR source-id, then blocked with a not-present fault once the
/// IRTE is removed. Restores the entry, the UART, the IRTE (not
/// present), the LAPIC SVR, the PIC masks and both temporary mappings
/// on every path.
pub(super) fn prove_vtd_ioapic_remapping(
    mapper: &mut OffsetPageTable<'_>,
    platform: &mut SmokeIrPlatform<'_, '_>,
    owner: &mut VtdUnitOwner,
    unit: DeclaredUnit,
    token: &VtdIrEnabled,
    entries: &[&Entry],
    route: &VtdIoApicRoute,
) -> bool {
    if x86_64::instructions::interrupts::are_enabled() {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL ioapic_interrupts_enabled");
        return false;
    }
    let Some((apic_id, lapic_base)) = crate::lapic_probe::current_bsp_xapic() else {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL ioapic_no_bsp_xapic");
        return false;
    };
    if !crate::lapic_mmio::safe_mmio_region(lapic_base, entries)
        || !crate::lapic_mmio::safe_mmio_region(route.page(), entries)
        || route.page() == lapic_base
    {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL ioapic_mmio_overlaps_ram");
        return false;
    }
    if port_in(UART_LCR) & UART_LCR_DLAB != 0 || !uart_quiet() {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL ioapic_uart_state");
        return false;
    }
    match read_ir_fault(platform) {
        Ok((fsts, _, hi)) if fsts & (VT_D_FSTS_PPF | VT_D_FSTS_PFO) == 0 && hi & VT_D_FRCD_PRESENT == 0 => {}
        other => {
            serial::write_fmt(format_args!("WOLFOS_QEMU_IOMMU_FAIL ioapic_initial_fault={other:?}\n"));
            return false;
        }
    }
    if platform.read_irte(usize::from(IR_IOAPIC_INDEX)) != VTD_IRTE_NOT_PRESENT {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL ioapic_irte_slot_busy");
        return false;
    }
    if !map_lapic(mapper, lapic_base) {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL ioapic_lapic_map");
        return false;
    }
    if !crate::qemu_lapic_msi::map(mapper, IOAPIC_SLOT, route.page(), &mut TableAllocator) {
        let _ = unmap_lapic(mapper, lapic_base);
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL ioapic_map");
        return false;
    }
    let offset = route.offset();
    let io_entries = ioapic_redirection_entries(crate::qemu_ioapic_uart::ioapic_read(
        IOAPIC_SLOT,
        offset,
        IOAPIC_REG_VERSION,
    ));
    let pin = route.gsi.checked_sub(route.gsi_base).filter(|&pin| pin < io_entries);
    let masked_before = masked_pins(offset, io_entries);
    let saved_rte = pin.and_then(|pin| read_rte(offset, pin, io_entries));
    let (Some(pin), Some(rte)) = (pin, saved_rte) else {
        let _ = crate::qemu_lapic_msi::unmap(mapper, IOAPIC_SLOT, route.page());
        let _ = unmap_lapic(mapper, lapic_base);
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_IOMMU_FAIL ioapic_pin gsi={} gsi_base={} entries={io_entries}\n",
            route.gsi, route.gsi_base,
        ));
        return false;
    };
    // Every entry must start masked, so no other source can send a
    // message while the stage watches the LAPIC.
    if masked_before != io_entries {
        let _ = crate::qemu_lapic_msi::unmap(mapper, IOAPIC_SLOT, route.page());
        let _ = unmap_lapic(mapper, lapic_base);
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_IOMMU_FAIL ioapic_pins_unmasked masked={masked_before} entries={io_entries}\n"
        ));
        return false;
    }
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_IOMMU_IOAPIC_ROUTE isa_irq={COM1_ISA_IRQ} gsi={} flags={:#x} ioapic_id={} base={:#x} gsi_base={} pin={pin} entries={io_entries} sid={:#x} source=dmar unit={:#x} active_low=0 level=0 pins_masked={masked_before} rte_saved={rte:#x}\n",
        route.gsi, route.flags, route.io_apic_id, route.base, route.gsi_base, route.source_id,
        unit.register_base,
    ));
    let saved = Saved {
        lapic_base,
        svr: lapic_read(LAPIC_SVR),
        pic_master: port_in(PIC_MASTER_DATA),
        pic_slave: port_in(PIC_SLAVE_DATA),
        rte,
        entries: io_entries,
        pin,
    };
    let mut installed = None;
    let result = body(platform, owner, unit, token, route, apic_id as u8, &saved, &mut installed);

    // Teardown, every path: UART off, the entry as it was (masked),
    // the IRTE not present, then the LAPIC, PIC and mappings.
    port_out(UART_IER, 0);
    let quiet = uart_quiet();
    let rte_written = write_rte(offset, pin, io_entries, saved.rte & !IOAPIC_RTE_READ_ONLY);
    let irte_removed = match installed.take() {
        Some(left) => remove_vtd_irte(owner, platform, unit, token, left, MAX_REGISTER_POLLS).is_ok(),
        None => true,
    };
    let irte_clear =
        irte_removed && platform.read_irte(usize::from(IR_IOAPIC_INDEX)) == VTD_IRTE_NOT_PRESENT;
    let masked_after = masked_pins(offset, io_entries);
    let rte_restored = read_rte(offset, pin, io_entries).unwrap_or(0);
    lapic_write(LAPIC_SVR, saved.svr);
    let svr_restored = lapic_read(LAPIC_SVR);
    let lapic_idle = lapic_bank_empty(LAPIC_IRR) && lapic_bank_empty(LAPIC_ISR);
    IR_LAPIC_EOI.store(0, Ordering::SeqCst);
    port_out(PIC_MASTER_DATA, saved.pic_master);
    port_out(PIC_SLAVE_DATA, saved.pic_slave);
    let pic = port_in(PIC_MASTER_DATA) == saved.pic_master && port_in(PIC_SLAVE_DATA) == saved.pic_slave;
    let ioapic_unmapped = crate::qemu_lapic_msi::unmap(mapper, IOAPIC_SLOT, route.page());
    let lapic_unmapped = unmap_lapic(mapper, saved.lapic_base);
    let restored = quiet
        && rte_written
        && irte_clear
        && masked_after == io_entries
        && rte_restored & !IOAPIC_RTE_READ_ONLY == saved.rte & !IOAPIC_RTE_READ_ONLY
        && svr_restored == saved.svr
        && lapic_idle
        && pic
        && ioapic_unmapped
        && lapic_unmapped;
    match result {
        Ok(()) if restored => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_IOMMU_IOAPIC_RESTORED rte={rte_restored:#x} pins_masked={masked_after} uart_ier=0 irte_present=0 svr_restored=1 pic_restored=1 lapic_unmapped=1 ioapic_unmapped=1\n",
            ));
            true
        }
        Ok(()) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_IOMMU_FAIL ioapic_restore masked={masked_after} rte={rte_restored:#x} irte_clear={}\n",
                u8::from(irte_clear),
            ));
            false
        }
        Err(error) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_IOMMU_FAIL ioapic={error} restored={}\n",
                u8::from(restored)
            ));
            false
        }
    }
}
