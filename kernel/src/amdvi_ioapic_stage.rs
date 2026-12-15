//! ADR-0188: the I/O APIC's interrupts through AMD-Vi remapping, in
//! the QEMU smoke only.
//!
//! ADR-0179 left the southbridge I/O APIC's requester id (00:14.0) at
//! IV=0, so its messages reach the LAPIC untranslated. This stage,
//! run while the unit is enabled, gives that id its own interrupt table
//! with one valid IRTE, programs the pin that ISA IRQ 4 (COM1) reaches
//! with the AMD-Vi entry format (vector field = IRTE index), shows the
//! UART's transmit-empty interrupt delivered only on the IRTE's vector,
//! then blocked once the IRTE is invalid, and restores the entry, the
//! UART, the device-table entry (back to IV=0) and the LAPIC state.

use super::*;
use crate::ioapic_rte::{
    IOAPIC_IOREGSEL, IOAPIC_IOWIN, IOAPIC_REG_VERSION, IOAPIC_RTE_MASKED, IOAPIC_RTE_READ_ONLY,
    amdvi_remapped_rte, amdvi_remapped_rte_index, ioapic_redirection_entries,
    ioapic_rte_registers,
};

/// Vacant slot after the xAPIC slot for the I/O APIC page.
const IOAPIC_SLOT: u64 = MSI_LAPIC_SLOT + PAGE_BYTES;
/// 2^8 legacy IRTEs; the I/O APIC selects index = pin (< 256).
const IOAPIC_IRT_LEN_FIELD: u8 = 8;
/// COM1 and the 16550 registers the stage uses (Linux
/// `serial_reg.h`, QEMU `serial.c`): IER (THRI bit 1), IIR (bit 0 set
/// when no interrupt is pending), LCR (DLAB bit 7), LSR (THRE 0x20,
/// TEMT 0x40).
const COM1: u16 = 0x3f8;
const UART_IER: u16 = COM1 + 1;
const UART_IIR: u16 = COM1 + 2;
const UART_LCR: u16 = COM1 + 3;
const UART_LSR: u16 = COM1 + 5;
const UART_IER_THRI: u8 = 0x02;
const UART_IIR_NO_INT: u8 = 0x01;
const UART_LCR_DLAB: u8 = 0x80;
const UART_LSR_EMPTY: u8 = 0x60;
/// The ISA IRQ the stage raises: COM1's.
pub(super) const COM1_ISA_IRQ: u8 = 4;
const _: () = assert!(IOAPIC_SLOT != MSI_LAPIC_SLOT && IOAPIC_SLOT != EDU_TEST_SLOT);

/// Where ISA IRQ 4 arrives, resolved from the MADT and IVRS before the
/// unit is touched.
#[derive(Clone, Copy, Debug)]
pub(super) struct IoApicRoute {
    pub(super) gsi: u32,
    pub(super) flags: u16,
    pub(super) io_apic_id: u8,
    pub(super) base: u64,
    pub(super) gsi_base: u32,
    pub(super) device_id: u16,
}

impl IoApicRoute {
    /// Resolve COM1's IRQ: its GSI and flags (an override or the ISA
    /// default), the I/O APIC that serves the GSI, and that I/O APIC's
    /// IVRS requester id on this unit, which must be one of the exempt
    /// ids. The trigger must be edge: the stage cannot clear a
    /// level-triggered remote IRR without an EOI path.
    pub(super) fn resolve(
        madt: Option<&crate::acpi_tables::MadtSummary>,
        specials: &IvrsSpecialDevices,
        segment: u16,
        unit_base: u64,
        exempt: &[u16],
    ) -> Result<Self, &'static str> {
        let madt = madt.ok_or("no_madt")?;
        let (gsi, flags) = madt.isa_irq_route(COM1_ISA_IRQ).ok_or("isa_route_unknown")?;
        let (active_low, level) = crate::ioapic_rte::isa_inti(flags).map_err(|_| "isa_flags")?;
        if active_low || level {
            return Err("isa_irq_not_active_high_edge");
        }
        let (_, io_apic_id, base, gsi_base) = madt.io_apic_for_gsi(gsi).ok_or("no_ioapic_for_gsi")?;
        let mut sources = specials.iter().filter(|special| {
            special.variety() == IvrsSpecialVariety::IoApic && special.handle() == io_apic_id
        });
        let source = sources.next().ok_or("ioapic_not_in_ivrs")?;
        if sources.next().is_some() {
            return Err("ioapic_twice_in_ivrs");
        }
        if source.segment() != segment || source.unit_base() != unit_base {
            return Err("ioapic_on_other_unit");
        }
        if !exempt.contains(&source.device_id()) {
            return Err("ioapic_not_exempt");
        }
        if base & 0xf != 0 {
            return Err("ioapic_base_unaligned");
        }
        Ok(Self { gsi, flags, io_apic_id, base, gsi_base, device_id: source.device_id() })
    }

    fn function(&self, segment: u16) -> PciFunction {
        PciFunction {
            segment,
            bus: (self.device_id >> 8) as u8,
            device: ((self.device_id >> 3) & 0x1f) as u8,
            function: (self.device_id & 7) as u8,
        }
    }

    fn page(&self) -> u64 {
        self.base & !(PAGE_BYTES - 1)
    }

    fn offset(&self) -> usize {
        (self.base & (PAGE_BYTES - 1)) as usize
    }
}

/// Everything the I/O APIC stage needs from the DMA proof, borrowed.
pub(super) struct IoApicStage<'s, 'w, 'c, 'd> {
    pub(super) window: &'s mut IommuMmioWindow<'w>,
    pub(super) commands: &'s mut AmdViCommandBuffer<'c>,
    pub(super) device_table: &'s mut AmdViDeviceTable<'d>,
    pub(super) completion: *mut u64,
    pub(super) completion_phys: u64,
    pub(super) segment: u16,
    pub(super) route: IoApicRoute,
    pub(super) irt: *mut u32,
    pub(super) irt_phys: u64,
    pub(super) blocking_irt: &'s [u32],
    pub(super) blocking_irt_phys: u64,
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

fn ioapic_read(offset: usize, register: u32) -> u32 {
    crate::qemu_lapic_msi::write(IOAPIC_SLOT, offset + IOAPIC_IOREGSEL, register);
    crate::qemu_lapic_msi::read(IOAPIC_SLOT, offset + IOAPIC_IOWIN)
}

fn ioapic_write(offset: usize, register: u32, value: u32) {
    crate::qemu_lapic_msi::write(IOAPIC_SLOT, offset + IOAPIC_IOREGSEL, register);
    crate::qemu_lapic_msi::write(IOAPIC_SLOT, offset + IOAPIC_IOWIN, value);
}

fn read_rte(offset: usize, pin: u32, entries: u32) -> Option<u64> {
    let (low, high) = ioapic_rte_registers(pin, entries)?;
    Some(u64::from(ioapic_read(offset, low)) | (u64::from(ioapic_read(offset, high)) << 32))
}

/// Write `pin`'s entry. When the new entry is masked, the low half
/// (which holds the mask) goes first; otherwise the high half does, so
/// the entry is never unmasked with a stale destination.
fn write_rte(offset: usize, pin: u32, entries: u32, value: u64) -> bool {
    let Some((low, high)) = ioapic_rte_registers(pin, entries) else {
        return false;
    };
    if value & IOAPIC_RTE_MASKED != 0 {
        ioapic_write(offset, low, value as u32);
        ioapic_write(offset, high, (value >> 32) as u32);
    } else {
        ioapic_write(offset, high, (value >> 32) as u32);
        ioapic_write(offset, low, value as u32);
    }
    read_rte(offset, pin, entries)
        .is_some_and(|read| read & !IOAPIC_RTE_READ_ONLY == value & !IOAPIC_RTE_READ_ONLY)
}

/// How many of the I/O APIC's entries read back masked.
fn masked_pins(offset: usize, entries: u32) -> u32 {
    (0..entries)
        .filter(|&pin| read_rte(offset, pin, entries).is_some_and(|rte| rte & IOAPIC_RTE_MASKED != 0))
        .count() as u32
}

fn uart_quiet() -> bool {
    port_in(UART_IER) == 0 && port_in(UART_IIR) & UART_IIR_NO_INT != 0
}

impl IoApicStage<'_, '_, '_, '_> {
    fn device(&self) -> PciFunction {
        self.route.function(self.segment)
    }

    fn write_irte(&self, index: u32, value: u32) {
        // SAFETY: `irt` is the stage's PMM-owned, HHDM-mapped table
        // frame and `index` (a pin below 256) lies inside its 2^8
        // entries.
        unsafe { self.irt.add(index as usize).write_volatile(value) };
        fence(Ordering::SeqCst);
    }

    fn read_irte(&self, index: u32) -> u32 {
        // SAFETY: as in `write_irte`.
        unsafe { self.irt.add(index as usize).read_volatile() }
    }

    fn submit(
        &mut self,
        name: &str,
        command: impl FnOnce(&mut AmdViCommandBuffer<'_>, u16) -> Result<u16, IommuError>,
    ) -> bool {
        submit_with_completion(
            self.window,
            self.commands,
            self.completion,
            self.completion_phys,
            COMPLETION_MARKER,
            name,
            command,
        )
    }

    fn invalidate_dte_and_irt(&mut self) -> bool {
        let device = self.device();
        self.submit("invalidate_device_table", |commands, head| {
            commands.invalidate_device_table_entry(device, head)
        }) && self.submit("invalidate_interrupt_table", |commands, head| {
            commands.invalidate_interrupt_table(device, head)
        })
    }

    /// Raise COM1's transmit-empty interrupt once (IER.THRI 0 -> 1
    /// with LSR.THRE set: QEMU `serial_ioport_write` raises the line,
    /// and the edge-triggered, unmasked entry sends one message).
    /// Expected delivered: it must latch alone at IR_MSI_VECTOR with IF
    /// clear, then be taken once and EOIed. Expected blocked: nothing
    /// latches or is taken. The UART interrupt is disabled again on
    /// every path before this returns.
    fn raise(&self, delivered: bool) -> Result<(), &'static str> {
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
        // IER = 0 lowers the line (QEMU `serial_update_irq`); reading
        // IIR then shows nothing pending.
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

    fn body(&mut self, apic_id: u8, saved: &Saved) -> Result<(), &'static str> {
        let offset = self.route.offset();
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
        IR_LAPIC_EOI.store(MSI_LAPIC_SLOT + LAPIC_EOI as u64, Ordering::SeqCst);
        lapic_write(LAPIC_SVR, (saved.svr & !0xff) | LAPIC_SVR_ENABLE | u32::from(IR_SPURIOUS_VECTOR));
        if lapic_read(LAPIC_SVR) & (LAPIC_SVR_ENABLE | 0xff)
            != LAPIC_SVR_ENABLE | u32::from(IR_SPURIOUS_VECTOR)
        {
            return Err("lapic_svr");
        }

        // The I/O APIC's entry starts at IV=0 (ADR-0179 exemption).
        let device = self.device();
        if !self.device_table.interrupts_untranslated(device) {
            return Err("ioapic_dte_not_untranslated");
        }
        // One valid IRTE at index = pin, every other entry zero; the
        // table published in DTE word 2 and both caches invalidated
        // with completion waits before the entry is unmasked.
        let index = saved.pin;
        let irte = crate::amdvi_ir::amdvi_irte(IR_MSI_VECTOR, apic_id).map_err(|_| "irte_encode")?;
        self.write_irte(index, irte);
        self.device_table
            .set_interrupt_table(device, self.irt_phys, IOAPIC_IRT_LEN_FIELD)
            .map_err(|_| "dte_set_interrupt_table")?;
        if self.device_table.interrupt_table(device) != Some((self.irt_phys, IOAPIC_IRT_LEN_FIELD)) {
            return Err("dte_interrupt_table_readback");
        }
        if !self.invalidate_dte_and_irt() {
            return Err("invalidate_remap");
        }
        let rte = amdvi_remapped_rte(index, false, false, false).map_err(|_| "rte_encode")?;
        if !write_rte(offset, saved.pin, saved.entries, rte) {
            return Err("rte_write");
        }
        let selected = read_rte(offset, saved.pin, saved.entries).and_then(amdvi_remapped_rte_index);
        if selected != Some(index) {
            return Err("rte_index_readback");
        }
        self.raise(true)?;
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_AMDVI_IOAPIC_REMAPPED iv=1 intctl=remap table={:#x} len_field={IOAPIC_IRT_LEN_FIELD} pin={} index={index:#x} irte={irte:#x} rte={rte:#x} msi_data={index:#x} vector={IR_MSI_VECTOR:#x} apic_id={apic_id} delivered=1 completion_wait=1\n",
            self.irt_phys, saved.pin,
        ));

        // Blocked: the same entry after the IRTE is made invalid and
        // the table invalidated with a completion wait.
        self.write_irte(index, crate::amdvi_ir::AMDVI_IRTE_BLOCKED);
        let device = self.device();
        if !self.submit("invalidate_interrupt_table", |commands, head| {
            commands.invalidate_interrupt_table(device, head)
        }) {
            return Err("invalidate_block");
        }
        self.raise(false)?;
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_AMDVI_IOAPIC_BLOCKED pin={} index={index:#x} irte={:#x} completion_wait=1 irr=0 delivered=0 total_delivered={}\n",
            saved.pin,
            self.read_irte(index),
            IR_MSI_COUNT.load(Ordering::SeqCst),
        ));
        Ok(())
    }

    /// Undo the stage: UART interrupt off, the entry back to what it
    /// was (it must read masked), the I/O APIC's device-table entry back
    /// to IV=0 with the DTE and table invalidated, the IRTE zero.
    fn teardown(&mut self, saved: &Saved) -> bool {
        let offset = self.route.offset();
        port_out(UART_IER, 0);
        let quiet = uart_quiet();
        let rte = write_rte(offset, saved.pin, saved.entries, saved.rte & !IOAPIC_RTE_READ_ONLY);
        let device = self.device();
        let table = match self.device_table.interrupt_table(device) {
            None => self.device_table.interrupts_untranslated(device),
            Some((table, _)) => {
                self.device_table.clear_interrupt_table(device, table).is_ok()
                    && self.invalidate_dte_and_irt()
            }
        };
        self.write_irte(saved.pin, 0);
        quiet
            && rte
            && table
            && self.device_table.interrupts_untranslated(device)
            && self.read_irte(saved.pin) == 0
            && amdvi_blocking_irt_ok(self.blocking_irt)
    }
}

/// ADR-0188 stage, run while the unit is enabled after the EDU MSI
/// stage: the I/O APIC's messages remapped through a valid IRTE of the
/// I/O APIC requester id's own table, then blocked once that IRTE is
/// invalid. Restores the entry, the UART, the DTE word 2 (IV=0), the
/// LAPIC SVR, the PIC masks and both temporary mappings on every path.
pub(super) fn prove_ioapic_remapping(
    mapper: &mut OffsetPageTable<'_>,
    entries: &[&Entry],
    stage: &mut IoApicStage<'_, '_, '_, '_>,
) -> bool {
    if x86_64::instructions::interrupts::are_enabled() {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL ioapic_interrupts_enabled");
        return false;
    }
    if !matches!(stage.window.read64(AMDVI_REG_CONTROL),
        Ok(control) if control & crate::amdvi_ir::AMDVI_CONTROL_GA_ENABLE == 0)
    {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL ioapic_ga_mode");
        return false;
    }
    let Some((apic_id, lapic_base)) = crate::lapic_probe::current_bsp_xapic() else {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL ioapic_no_bsp_xapic");
        return false;
    };
    let route = stage.route;
    if !crate::lapic_mmio::safe_mmio_region(lapic_base, entries)
        || !crate::lapic_mmio::safe_mmio_region(route.page(), entries)
        || route.page() == lapic_base
    {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL ioapic_mmio_overlaps_ram");
        return false;
    }
    if port_in(UART_LCR) & UART_LCR_DLAB != 0 || !uart_quiet() {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL ioapic_uart_state");
        return false;
    }
    if !crate::qemu_lapic_msi::map(mapper, MSI_LAPIC_SLOT, lapic_base, &mut PmmFrames) {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL ioapic_lapic_map");
        return false;
    }
    if !crate::qemu_lapic_msi::map(mapper, IOAPIC_SLOT, route.page(), &mut PmmFrames) {
        let _ = crate::qemu_lapic_msi::unmap(mapper, MSI_LAPIC_SLOT, lapic_base);
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL ioapic_map");
        return false;
    }
    let offset = route.offset();
    let io_entries = ioapic_redirection_entries(ioapic_read(offset, IOAPIC_REG_VERSION));
    let pin = route.gsi.checked_sub(route.gsi_base).filter(|&pin| pin < io_entries);
    let masked_before = masked_pins(offset, io_entries);
    let saved_rte = pin.and_then(|pin| read_rte(offset, pin, io_entries));
    let (Some(pin), Some(rte)) = (pin, saved_rte) else {
        let _ = crate::qemu_lapic_msi::unmap(mapper, IOAPIC_SLOT, route.page());
        let _ = crate::qemu_lapic_msi::unmap(mapper, MSI_LAPIC_SLOT, lapic_base);
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_AMDVI_FAIL ioapic_pin gsi={} gsi_base={} entries={io_entries}\n",
            route.gsi, route.gsi_base,
        ));
        return false;
    };
    // Every entry must start masked, so no other source can send a
    // message while the stage watches the LAPIC.
    if masked_before != io_entries {
        let _ = crate::qemu_lapic_msi::unmap(mapper, IOAPIC_SLOT, route.page());
        let _ = crate::qemu_lapic_msi::unmap(mapper, MSI_LAPIC_SLOT, lapic_base);
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_AMDVI_FAIL ioapic_pins_unmasked masked={masked_before} entries={io_entries}\n"
        ));
        return false;
    }
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_AMDVI_IOAPIC_ROUTE isa_irq={COM1_ISA_IRQ} gsi={} flags={:#x} ioapic_id={} base={:#x} gsi_base={} pin={pin} entries={io_entries} device_id={:#x} active_low=0 level=0 pins_masked={masked_before} rte_saved={rte:#x}\n",
        route.gsi, route.flags, route.io_apic_id, route.base, route.gsi_base, route.device_id,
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
    let result = stage.body(apic_id as u8, &saved);
    let torn_down = stage.teardown(&saved);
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
    let lapic_unmapped = crate::qemu_lapic_msi::unmap(mapper, MSI_LAPIC_SLOT, saved.lapic_base);
    let audit = stage.device_table.interrupt_audit(stage.blocking_irt_phys);
    let restored = torn_down
        && masked_after == io_entries
        && rte_restored & !IOAPIC_RTE_READ_ONLY == saved.rte & !IOAPIC_RTE_READ_ONLY
        && svr_restored == saved.svr
        && lapic_idle
        && pic
        && ioapic_unmapped
        && lapic_unmapped;
    match (result, audit) {
        (Ok(()), Some(audit)) if restored && audit.own == 0 => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_AMDVI_IOAPIC_RESTORED rte={rte_restored:#x} pins_masked={masked_after} uart_ier=0 dte_interrupt_table=untranslated irte=0 audit_blocking={} audit_own=0 audit_untranslated={} svr_restored={} pic_restored=1 lapic_unmapped=1 ioapic_unmapped=1\n",
                audit.blocking, audit.untranslated, u8::from(svr_restored == saved.svr),
            ));
            true
        }
        (Ok(()), audit) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_AMDVI_FAIL ioapic_restore audit={audit:?} masked={masked_after} rte={rte_restored:#x}\n"
            ));
            false
        }
        (Err(error), _) => {
            serial::write_fmt(format_args!(
                "WOLFOS_QEMU_AMDVI_FAIL ioapic={error} restored={}\n",
                u8::from(restored)
            ));
            false
        }
    }
}
