//! QEMU-only proof that a PCI function's Message Signalled Interrupt
//! reaches the BSP's local APIC, using QEMU's EDU teaching device.
//!
//! This is NOT an MSI driver or allocator. It borrows the one EDU function
//! on bus 0 for a bounded experiment on the BSP, with the APs parked with
//! IF=0, the 8259 PIC fully masked and the function's legacy INTx disabled,
//! and then puts back the MSI capability, the COMMAND register, the LAPIC
//! spurious register and the PIC masks, checking each one.
//!
//! Evidence it collects:
//! - the capability is found by walking the function's own capability list
//!   (`msi_layout::find_msi`), and the programmed address/data read back;
//! - each EDU interrupt raise produces exactly one interrupt (checked after
//!   every raise, not only in total) on a vector
//!   nothing else in this flavor uses, acknowledged with one LAPIC EOI;
//! - with MSI disabled again, a raise that the device records (its status
//!   register and the PCI INTx status bit both show it) delivers nothing,
//!   because INTx is disabled; so every counted interrupt was a message;
//! - afterwards the vector is neither in service nor requested at the LAPIC.
//!
//! Bus mastering is enabled only while the proof runs, because an MSI is a
//! memory write by the function. EDU's DMA engine is never started. QEMU's
//! EDU raises its message synchronously inside the register write, which is
//! why short bounded waits suffice here; physical devices would need more.

use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};
use limine::memmap::Entry;
use x86_64::structures::idt::InterruptStackFrame;

use crate::bsp_lapic_slot::{self as lapic, read as lapic_read, write as lapic_write};
use crate::ioapic_probe::{map_device_page, unmap_device_page};
use crate::msi_layout::{MsiCapability, PCI_COMMAND_INTX_DISABLE, find_msi, xapic_message};
use crate::pci::{self, PciAddress, config_read_u32, config_snapshot};
use crate::{lapic_irq_layout, serial};

/// Not produced by either 8259 under firmware defaults (0x08..=0x0f,
/// 0x70..=0x77) or the kernel remap (0x20..=0x2f); priority class 4.
pub const VECTOR: u8 = 0x42;
pub const SPURIOUS_VECTOR: u8 = 0xff;
/// Dedicated slot for EDU's first BAR0 page; distinct from every other slot.
const EDU_SLOT: u64 = 0x0000_4000_0012_0000;
const PAGE_BYTES: u64 = 4096;
const PCI_COMMAND: u8 = 0x04;
const PCI_STATUS_INTERRUPT: u32 = 1 << (16 + 3);
const COMMAND_MEMORY: u16 = 1 << 1;
const COMMAND_BUS_MASTER: u16 = 1 << 2;
const EDU_IDENT: usize = 0x00;
const EDU_IDENT_LOW_BYTE: u32 = 0xed;
const EDU_IRQ_STATUS: usize = 0x24;
const EDU_IRQ_RAISE: usize = 0x60;
const EDU_IRQ_ACK: usize = 0x64;
const EDU_IRQ_BIT: u32 = 1;
const RAISES: u64 = 8;
const MAX_SPINS: u64 = 50_000_000;
/// IF=1 spins after the MSI-disabled raise; the enabled phase shows a
/// message lands well inside this.
const NEGATIVE_SPINS: u64 = 5_000_000;
/// IF=1 spins after each delivery before checking that the raise produced
/// exactly one message.
const SETTLE_SPINS: u64 = 500_000;
const PIC_MASTER_DATA: u16 = 0x21;
const PIC_SLAVE_DATA: u16 = 0xa1;

static MSIS: AtomicU64 = AtomicU64::new(0);
static EOIS: AtomicU64 = AtomicU64::new(0);
static SPURIOUS: AtomicU64 = AtomicU64::new(0);

/// Counts one message-signalled interrupt and acknowledges it at the LAPIC.
pub extern "x86-interrupt" fn msi(_frame: InterruptStackFrame) {
    MSIS.fetch_add(1, Ordering::Relaxed);
    let (offset, value) = lapic_irq_layout::eoi_write();
    lapic_write(offset, value);
    EOIS.fetch_add(1, Ordering::Relaxed);
}

/// Spurious LAPIC interrupts are counted and never acknowledged.
pub extern "x86-interrupt" fn spurious(_frame: InterruptStackFrame) {
    SPURIOUS.fetch_add(1, Ordering::Relaxed);
}

fn outb(port: u16, value: u8) {
    // SAFETY: legacy PIC data ports on the BSP at CPL0, QEMU-only flavor.
    unsafe {
        asm!("out dx, al", in("dx") port, in("al") value,
            options(nomem, nostack, preserves_flags));
    }
}

fn inb(port: u16) -> u8 {
    let value: u8;
    // SAFETY: as for `outb`; reading a PIC mask has no side effect.
    unsafe {
        asm!("in al, dx", in("dx") port, lateout("al") value,
            options(nomem, nostack, preserves_flags));
    }
    value
}

/// CF8/CFC configuration mechanism #1. Discovery in `pci` stays read-only;
/// the only configuration writes of this proof live here.
const CONFIG_ADDRESS: u16 = 0xcf8;
const CONFIG_DATA: u16 = 0xcfc;

fn config_select(function: PciAddress, offset: u8) -> u32 {
    0x8000_0000
        | (u32::from(function.bus) << 16)
        | (u32::from(function.device) << 11)
        | (u32::from(function.function) << 8)
        | (u32::from(offset) & 0xfc)
}

/// Write one aligned dword. Never used on COMMAND/STATUS, whose upper half
/// holds write-one-to-clear bits.
fn config_write_u32(function: PciAddress, offset: u8, value: u32) {
    let select = config_select(function, offset);
    // SAFETY: BSP with interrupts disabled owns CF8/CFC; QEMU-only flavor.
    unsafe {
        asm!("out dx, eax", in("dx") CONFIG_ADDRESS, in("eax") select,
            options(nomem, nostack, preserves_flags));
        asm!("out dx, eax", in("dx") CONFIG_DATA, in("eax") value,
            options(nomem, nostack, preserves_flags));
    }
}

/// Write one aligned word (COMMAND, MSI control or data) without touching
/// the other half of its dword.
fn config_write_u16(function: PciAddress, offset: u8, value: u16) {
    let select = config_select(function, offset);
    let port = CONFIG_DATA + u16::from(offset & 2);
    // SAFETY: as for `config_write_u32`; the access covers only that word.
    unsafe {
        asm!("out dx, eax", in("dx") CONFIG_ADDRESS, in("eax") select,
            options(nomem, nostack, preserves_flags));
        asm!("out dx, ax", in("dx") port, in("ax") value,
            options(nomem, nostack, preserves_flags));
    }
}

fn edu_read(offset: usize) -> u32 {
    // SAFETY: EDU's first BAR0 page is mapped UC at EDU_SLOT between map and
    // unmap; registers below 0x80 take 32-bit accesses.
    unsafe { ((EDU_SLOT as usize + offset) as *const u32).read_volatile() }
}

fn edu_write(offset: usize, value: u32) {
    // SAFETY: as for `edu_read`.
    unsafe { ((EDU_SLOT as usize + offset) as *mut u32).write_volatile(value) }
}

fn command(function: PciAddress) -> u16 {
    config_read_u32(function, PCI_COMMAND) as u16
}

fn intx_status(function: PciAddress) -> bool {
    config_read_u32(function, PCI_COMMAND) & PCI_STATUS_INTERRUPT != 0
}

fn control(function: PciAddress, cap: MsiCapability) -> u16 {
    let offset = cap.control_offset();
    (config_read_u32(function, offset & !3) >> (8 * u32::from(offset & 2))) as u16
}

fn data(function: PciAddress, cap: MsiCapability) -> u16 {
    let offset = cap.data_offset();
    (config_read_u32(function, offset & !3) >> (8 * u32::from(offset & 2))) as u16
}

fn fail(reason: &str) -> bool {
    serial::write_fmt(format_args!("WOLFOS_EDU_MSI_ERROR reason={}\n", reason));
    false
}

/// MSI register contents to restore.
#[derive(Clone, Copy)]
struct Saved {
    command: u16,
    control: u16,
    address_low: u32,
    address_high: Option<u32>,
    data: u16,
}

fn save(function: PciAddress, cap: MsiCapability) -> Saved {
    Saved {
        command: command(function),
        control: control(function, cap),
        address_low: config_read_u32(function, cap.address_low_offset()),
        address_high: cap
            .address_high_offset()
            .map(|offset| config_read_u32(function, offset)),
        data: data(function, cap),
    }
}

/// Disable MSI first, then put the message registers and COMMAND back.
fn restore(function: PciAddress, cap: MsiCapability, saved: Saved) -> bool {
    config_write_u16(function, cap.control_offset(), cap.disabled());
    config_write_u32(function, cap.address_low_offset(), saved.address_low);
    if let (Some(offset), Some(value)) = (cap.address_high_offset(), saved.address_high) {
        config_write_u32(function, offset, value);
    }
    config_write_u16(function, cap.data_offset(), saved.data);
    config_write_u16(function, cap.control_offset(), saved.control);
    config_write_u16(function, PCI_COMMAND, saved.command);
    save(function, cap).command == saved.command
        && control(function, cap) == saved.control
        && config_read_u32(function, cap.address_low_offset()) == saved.address_low
        && cap
            .address_high_offset()
            .map(|offset| config_read_u32(function, offset))
            == saved.address_high
        && data(function, cap) == saved.data
}

/// BSP only, after APs park with IF=0.
pub fn verify(bsp_lapic_id: u32, hhdm: u64, entries: &[&Entry]) -> bool {
    x86_64::instructions::interrupts::disable();
    let Some(function) = pci::qemu_edu_on_bus0() else {
        return fail("no_single_edu_function");
    };
    let config = config_snapshot(function);
    let cap = match find_msi(&config) {
        Ok(cap) => cap,
        Err(error) => return fail(error.reason()),
    };
    if cap.enabled() {
        return fail("msi_already_enabled");
    }
    // Mask and pending dwords are not saved or restored here.
    if cap.per_vector_masking() {
        return fail("per_vector_mask_unsupported");
    }
    let original_command = u16::from_le_bytes([config[4], config[5]]);
    if original_command & COMMAND_BUS_MASTER != 0 {
        return fail("bus_master_already_enabled");
    }
    let bar = u32::from_le_bytes([config[0x10], config[0x11], config[0x12], config[0x13]]);
    let bar0 = u64::from(bar & 0xffff_fff0);
    // A 32-bit memory BAR, assigned and page aligned.
    if bar & 0x7 != 0 || bar0 == 0 || bar0 % PAGE_BYTES != 0 {
        return fail("bar0_not_assigned_memory");
    }
    let (address_low, address_high, message) = match xapic_message(VECTOR, bsp_lapic_id) {
        Ok(message) => message,
        Err(error) => return fail(error.reason()),
    };

    let Some(mut mapper) = lapic::mapper(hhdm) else {
        return fail("invalid_cr3_or_hhdm");
    };
    let lapic_base = match lapic::map(&mut mapper, hhdm, entries, bsp_lapic_id) {
        Ok(base) => base,
        Err(reason) => return fail(reason),
    };
    let result = match map_device_page(&mut mapper, hhdm, entries, EDU_SLOT, bar0) {
        Ok(()) => {
            let saved = save(function, cap);
            let outcome = run(
                function,
                cap,
                bsp_lapic_id,
                (address_low, address_high, message),
            );
            let restored = restore(function, cap, saved);
            let unmapped = unmap_device_page(&mut mapper, EDU_SLOT, bar0);
            if !restored {
                serial::write_line("WOLFOS_EDU_MSI_ERROR reason=restore_mismatch");
            }
            if !unmapped {
                serial::write_line("WOLFOS_EDU_MSI_ERROR reason=edu_unmap_failed");
            }
            match outcome {
                Some(evidence) if restored && unmapped => {
                    report(function, cap, bsp_lapic_id, address_low, message, evidence)
                }
                _ => false,
            }
        }
        Err(reason) => fail(reason),
    };
    x86_64::instructions::interrupts::disable();
    if !lapic::unmap(&mut mapper, lapic_base) {
        return fail("lapic_unmap_failed");
    }
    result
}

struct Evidence {
    per_raise_exact: bool,
    msis: u64,
    eois: u64,
    spurious: u64,
    disabled_status: bool,
    disabled_intx: bool,
    after_disable: u64,
    lapic_idle: bool,
}

fn report(
    function: PciAddress,
    cap: MsiCapability,
    dest: u32,
    address: u32,
    message: u16,
    evidence: Evidence,
) -> bool {
    let ok = evidence.per_raise_exact
        && evidence.msis == RAISES
        && evidence.eois == evidence.msis
        && evidence.disabled_status
        && evidence.disabled_intx
        && evidence.after_disable == 0
        && evidence.lapic_idle;
    if !ok {
        serial::write_fmt(format_args!(
            "WOLFOS_EDU_MSI_ERROR reason=evidence per_raise_exact={} msis={} eoi={} spurious={} disabled_raise={} disabled_intx_status={} after_disable={} lapic_idle={} restored=1\n",
            u8::from(evidence.per_raise_exact),
            evidence.msis,
            evidence.eois,
            evidence.spurious,
            u8::from(evidence.disabled_status),
            u8::from(evidence.disabled_intx),
            evidence.after_disable,
            u8::from(evidence.lapic_idle),
        ));
        return false;
    }
    serial::write_fmt(format_args!(
        "WOLFOS_EDU_MSI_OK bdf={:02x}:{:02x}.{} cap={:#x} bits64={} per_vector_mask={} multiple_capable={} vector={:#x} dest={} address={:#x} data={:#x} raises={} per_raise_exact=1 msis={} eoi={} spurious={} disabled_raise=1 disabled_intx_status=1 after_disable=0 lapic_idle=1 restored=1\n",
        function.bus,
        function.device,
        function.function,
        cap.offset,
        u8::from(cap.is_64bit()),
        u8::from(cap.per_vector_masking()),
        cap.multiple_capable(),
        VECTOR,
        dest,
        address,
        message,
        RAISES,
        evidence.msis,
        evidence.eois,
        evidence.spurious,
    ));
    true
}

/// Returns None on a refusal or programming failure (already reported).
fn run(
    function: PciAddress,
    cap: MsiCapability,
    bsp_lapic_id: u32,
    (address_low, address_high, message): (u32, u32, u16),
) -> Option<Evidence> {
    if lapic::tpr_blocks(VECTOR) {
        fail("tpr_blocks_vector");
        return None;
    }
    // Memory decoding on, INTx off; registers become reachable.
    let original_command = command(function);
    config_write_u16(
        function,
        PCI_COMMAND,
        original_command | COMMAND_MEMORY | PCI_COMMAND_INTX_DISABLE,
    );
    if edu_read(EDU_IDENT) & 0xff != EDU_IDENT_LOW_BYTE {
        fail("edu_identity_mismatch");
        return None;
    }
    if edu_read(EDU_IRQ_STATUS) != 0 {
        fail("edu_interrupt_pending_on_entry");
        return None;
    }
    config_write_u32(function, cap.address_low_offset(), address_low);
    if let Some(offset) = cap.address_high_offset() {
        config_write_u32(function, offset, address_high);
    }
    config_write_u16(function, cap.data_offset(), message);
    let programmed = config_read_u32(function, cap.address_low_offset()) == address_low
        && cap
            .address_high_offset()
            .is_none_or(|offset| config_read_u32(function, offset) == address_high)
        && data(function, cap) == message;
    if !programmed {
        fail("message_readback_mismatch");
        return None;
    }

    let pic_masks = u16::from(inb(PIC_MASTER_DATA)) | (u16::from(inb(PIC_SLAVE_DATA)) << 8);
    outb(PIC_MASTER_DATA, 0xff);
    outb(PIC_SLAVE_DATA, 0xff);
    let svr_offset = lapic_irq_layout::SPURIOUS_VECTOR_OFFSET;
    let original_svr = lapic_read(svr_offset);
    let Ok(enabled_svr) = lapic_irq_layout::enabled_svr(original_svr, SPURIOUS_VECTOR, VECTOR)
    else {
        outb(PIC_MASTER_DATA, pic_masks as u8);
        outb(PIC_SLAVE_DATA, (pic_masks >> 8) as u8);
        let pic_restored = inb(PIC_MASTER_DATA) == pic_masks as u8
            && inb(PIC_SLAVE_DATA) == (pic_masks >> 8) as u8;
        fail(if pic_restored {
            "invalid_svr"
        } else {
            "invalid_svr_pic_not_restored"
        });
        return None;
    };
    lapic_write(svr_offset, enabled_svr);
    MSIS.store(0, Ordering::Relaxed);
    EOIS.store(0, Ordering::Relaxed);
    SPURIOUS.store(0, Ordering::Relaxed);

    // Bus mastering lets the function's message write reach the LAPIC.
    config_write_u16(
        function,
        PCI_COMMAND,
        original_command | COMMAND_MEMORY | COMMAND_BUS_MASTER | PCI_COMMAND_INTX_DISABLE,
    );
    config_write_u16(function, cap.control_offset(), cap.single_vector_enable());
    let enabled = control(function, cap) == cap.single_vector_enable();
    serial::write_fmt(format_args!(
        "WOLFOS_EDU_MSI_BEGIN bdf={:02x}:{:02x}.{} cap={:#x} vector={:#x} dest={} raises={}\n",
        function.bus, function.device, function.function, cap.offset, VECTOR, bsp_lapic_id, RAISES,
    ));

    x86_64::instructions::interrupts::enable();
    // Each raise must produce exactly one message: it arrives, and after a
    // settle period the count is still exactly the number of raises so far.
    let mut per_raise_exact = enabled;
    for raise in 1..=RAISES {
        if !per_raise_exact {
            break;
        }
        edu_write(EDU_IRQ_RAISE, EDU_IRQ_BIT);
        let mut arrived = false;
        for _ in 0..MAX_SPINS {
            if MSIS.load(Ordering::Relaxed) >= raise {
                arrived = true;
                break;
            }
            core::hint::spin_loop();
        }
        edu_write(EDU_IRQ_ACK, EDU_IRQ_BIT);
        for _ in 0..SETTLE_SPINS {
            core::hint::spin_loop();
        }
        per_raise_exact = arrived && MSIS.load(Ordering::Relaxed) == raise;
    }
    // A duplicate delivery would show up here.
    for _ in 0..NEGATIVE_SPINS {
        core::hint::spin_loop();
    }
    x86_64::instructions::interrupts::disable();
    let msis = MSIS.load(Ordering::Relaxed);

    // MSI off: the same raise must be recorded by the device and go nowhere.
    config_write_u16(function, cap.control_offset(), cap.disabled());
    let disabled = control(function, cap) == cap.disabled();
    edu_write(EDU_IRQ_RAISE, EDU_IRQ_BIT);
    x86_64::instructions::interrupts::enable();
    for _ in 0..NEGATIVE_SPINS {
        core::hint::spin_loop();
    }
    x86_64::instructions::interrupts::disable();
    let after_disable = MSIS.load(Ordering::Relaxed) - msis;
    let disabled_status = disabled && edu_read(EDU_IRQ_STATUS) & EDU_IRQ_BIT != 0;
    let disabled_intx = intx_status(function);
    edu_write(EDU_IRQ_ACK, EDU_IRQ_BIT);
    let lowered = edu_read(EDU_IRQ_STATUS) == 0 && !intx_status(function);
    let lapic_idle = lapic::vector_idle(VECTOR);

    lapic_write(svr_offset, original_svr);
    outb(PIC_MASTER_DATA, pic_masks as u8);
    outb(PIC_SLAVE_DATA, (pic_masks >> 8) as u8);
    let side_restored = lapic_read(svr_offset) == original_svr
        && inb(PIC_MASTER_DATA) == pic_masks as u8
        && inb(PIC_SLAVE_DATA) == (pic_masks >> 8) as u8;
    if !enabled || !lowered || !side_restored {
        serial::write_fmt(format_args!(
            "WOLFOS_EDU_MSI_ERROR reason=state enabled={} lowered={} svr_pic_restored={}\n",
            u8::from(enabled),
            u8::from(lowered),
            u8::from(side_restored),
        ));
        return None;
    }
    Some(Evidence {
        per_raise_exact,
        msis,
        eois: EOIS.load(Ordering::Relaxed),
        spurious: SPURIOUS.load(Ordering::Relaxed),
        disabled_status,
        disabled_intx,
        after_disable,
        lapic_idle,
    })
}
