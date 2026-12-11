//! QEMU-only proof that a legacy ISA interrupt reaches the BSP through the
//! verified I/O APIC route instead of the 8259 PIC.
//!
//! This is NOT an interrupt-routing driver: it borrows PIT IRQ0 for one
//! bounded experiment on the BSP, with the APs parked with IF=0, and then
//! puts back the redirection entry, the LAPIC spurious register and the PIC
//! masks exactly as it found them. The PIT's earlier programming cannot be
//! read back, so it is left in mode 3 with divisor 65536 and the marker says
//! exactly that (`pit=mode3_65536`) rather than claiming a restore.
//!
//! On real hardware, writing back a software-disabled SVR also sets the LVT
//! mask bits; `restored=1` covers only the SVR, entry and PIC masks. This
//! flavor is QEMU-only, like the xAPIC timer smokes that share the pattern.
//!
//! Evidence it collects:
//! - the route comes only from the boot-time topology that passed register
//!   confirmation (`ioapic_probe::verified_topology`), so an unconfirmed
//!   platform never gets a pin written;
//! - the PIC is fully masked and the vector is not one the PIC could ever
//!   produce, so every counted interrupt came through the I/O APIC;
//! - the pin must be masked on entry and is masked again before the check
//!   that no further interrupt arrives while the PIT keeps running;
//! - each handled interrupt writes one LAPIC EOI; afterwards the vector must
//!   be neither in service nor requested at the LAPIC (`lapic_idle`), and the
//!   entry must show no pending delivery or remote IRR (`entry_idle`).

use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};
use limine::memmap::Entry;
use x86_64::VirtAddr;
use x86_64::registers::control::Cr3;
use x86_64::structures::idt::InterruptStackFrame;
use x86_64::structures::paging::{OffsetPageTable, PageTable};

use crate::ioapic_layout::{
    IOAPIC_REDIRECTION_MASKED, IOAPIC_REDIRECTION_PENDING, IOAPIC_REDIRECTION_REMOTE_IRR, isa_route,
};
use crate::ioapic_probe::{
    PROBE_VIRTUAL_ADDRESS, Window, map_device_page, unmap_device_page, verified_topology,
};
use crate::{lapic_irq_layout, lapic_mmio, lapic_probe, serial};

/// Not a vector either 8259 produces under the firmware defaults
/// (0x08..=0x0f, 0x70..=0x77) or the kernel remap (0x20..=0x2f), and
/// distinct from the APIC timer smokes' 0xe0. Its priority class is 4.
pub const VECTOR: u8 = 0x41;
pub const SPURIOUS_VECTOR: u8 = 0xff;
const ISA_IRQ: u8 = 0;
const LAPIC_SLOT: u64 = lapic_mmio::XAPIC_TEST_VIRTUAL_ADDRESS;
const LAPIC_ID_OFFSET: usize = 0x20;
const LAPIC_TPR_OFFSET: usize = 0x80;
const LAPIC_ISR_BASE: usize = 0x100;
const LAPIC_IRR_BASE: usize = 0x200;
const PAGE_BYTES: u64 = 4096;
const PIC_MASTER_DATA: u16 = 0x21;
const PIC_SLAVE_DATA: u16 = 0xa1;
const PIT_CHANNEL0: u16 = 0x40;
const PIT_COMMAND: u16 = 0x43;
const PIT_CLOCK_HZ: u32 = 1_193_182;
const FREQUENCY_HZ: u32 = 100;
const PIT_DIVISOR: u16 = (PIT_CLOCK_HZ / FREQUENCY_HZ) as u16;
const REQUIRED_IRQS: u64 = 8;
/// PIT periods the masked pin is watched for; at 100 Hz the line edges
/// four times, so an unmasked or leaking route would deliver.
const MASKED_PERIODS: u32 = 4;
const MAX_SPINS: u64 = 500_000_000;

static IRQS: AtomicU64 = AtomicU64::new(0);
static EOIS: AtomicU64 = AtomicU64::new(0);
static SPURIOUS: AtomicU64 = AtomicU64::new(0);

fn outb(port: u16, value: u8) {
    // SAFETY: legacy PIT/PIC ports on the BSP at CPL0, QEMU-only flavor.
    unsafe {
        asm!("out dx, al", in("dx") port, in("al") value,
            options(nomem, nostack, preserves_flags));
    }
}

fn inb(port: u16) -> u8 {
    let value: u8;
    // SAFETY: as for `outb`; these reads have no side effects beyond the
    // PIT latch sequence the caller drives.
    unsafe {
        asm!("in al, dx", in("dx") port, lateout("al") value,
            options(nomem, nostack, preserves_flags));
    }
    value
}

fn lapic_read(offset: usize) -> u32 {
    // SAFETY: the LAPIC page is mapped UC at LAPIC_SLOT for the whole time
    // the vector can fire; offsets are 16-byte aligned registers.
    unsafe { ((LAPIC_SLOT as usize + offset) as *const u32).read_volatile() }
}

fn lapic_write(offset: usize, value: u32) {
    // SAFETY: as for `lapic_read`.
    unsafe { ((LAPIC_SLOT as usize + offset) as *mut u32).write_volatile(value) }
}

/// Counts one I/O APIC-delivered IRQ0 and acknowledges it at the LAPIC.
pub extern "x86-interrupt" fn irq(_frame: InterruptStackFrame) {
    IRQS.fetch_add(1, Ordering::Relaxed);
    let (offset, value) = lapic_irq_layout::eoi_write();
    lapic_write(offset, value);
    EOIS.fetch_add(1, Ordering::Relaxed);
}

/// Spurious LAPIC interrupts are counted and never acknowledged.
pub extern "x86-interrupt" fn spurious(_frame: InterruptStackFrame) {
    SPURIOUS.fetch_add(1, Ordering::Relaxed);
}

/// The vector's bit in an ISR or IRR register bank (eight 32-bit registers
/// at 16-byte strides).
fn lapic_vector_bit(base: usize) -> bool {
    let register = base + 0x10 * usize::from(VECTOR / 32);
    lapic_read(register) & (1 << (VECTOR % 32)) != 0
}

fn set_pit(mode_command: u8, divisor: u16) {
    outb(PIT_COMMAND, mode_command);
    outb(PIT_CHANNEL0, divisor as u8);
    outb(PIT_CHANNEL0, (divisor >> 8) as u8);
}

fn pit_count() -> u16 {
    // Counter-latch command for channel 0, then low and high bytes.
    outb(PIT_COMMAND, 0x00);
    let low = inb(PIT_CHANNEL0);
    let high = inb(PIT_CHANNEL0);
    u16::from_le_bytes([low, high])
}

/// Wait until channel 0 has reloaded `periods` times. False on timeout.
fn wait_pit_periods(periods: u32) -> bool {
    let mut previous = pit_count();
    let mut reloads = 0;
    for _ in 0..MAX_SPINS {
        let now = pit_count();
        // Mode 2 counts down; a larger value means it reloaded.
        if now > previous {
            reloads += 1;
            if reloads >= periods {
                return true;
            }
        }
        previous = now;
        core::hint::spin_loop();
    }
    false
}

fn fail(reason: &str) -> bool {
    serial::write_fmt(format_args!("WOLFOS_IOAPIC_IRQ_ERROR reason={}\n", reason));
    false
}

/// BSP only, after APs park with IF=0 and after boot-time I/O APIC discovery.
pub fn verify(bsp_lapic_id: u32, hhdm: u64, entries: &[&Entry]) -> bool {
    x86_64::instructions::interrupts::disable();
    let Some((topology, units)) = verified_topology() else {
        return fail("topology_not_verified");
    };
    let route = match isa_route(&topology, &units, ISA_IRQ) {
        Ok(route) => route,
        Err(error) => return fail(error.reason()),
    };
    let Some(unit) = units[route.unit] else {
        return fail("unit_missing");
    };
    let Ok((masked_low, high)) = route.redirection(VECTOR, bsp_lapic_id, true) else {
        return fail("invalid_entry");
    };
    let Some(lapic_base) = lapic_probe::bsp_mmio_base(bsp_lapic_id) else {
        return fail("no_xapic");
    };
    let ioapic_address = u64::from(unit.declaration.address);
    let ioapic_page = ioapic_address & !(PAGE_BYTES - 1);

    let (cr3_frame, _) = Cr3::read();
    let (Some(pml4_va), Ok(hhdm_va)) = (
        hhdm.checked_add(cr3_frame.start_address().as_u64())
            .and_then(|address| VirtAddr::try_new(address).ok()),
        VirtAddr::try_new(hhdm),
    ) else {
        return fail("invalid_cr3_or_hhdm");
    };
    // SAFETY: CR3 is the live root reachable through the HHDM; the BSP is
    // the sole page-table writer while the APs stay parked with IF=0.
    let pml4 = unsafe { &mut *pml4_va.as_mut_ptr::<PageTable>() };
    let mut mapper = unsafe { OffsetPageTable::new(pml4, hhdm_va) };

    if let Err(reason) = map_device_page(&mut mapper, hhdm, entries, LAPIC_SLOT, lapic_base) {
        return fail(reason);
    }
    let result = match map_device_page(
        &mut mapper,
        hhdm,
        entries,
        PROBE_VIRTUAL_ADDRESS,
        ioapic_page,
    ) {
        Ok(()) => {
            // SAFETY: the unit's aperture was just mapped UC at the probe
            // slot; the parser proved IOREGSEL/IOWIN lie inside the page.
            let mut window =
                unsafe { Window::new(PROBE_VIRTUAL_ADDRESS + (ioapic_address - ioapic_page)) };
            let outcome = run(&mut window, route, bsp_lapic_id, masked_low, high);
            if !unmap_device_page(&mut mapper, PROBE_VIRTUAL_ADDRESS, ioapic_page) {
                serial::write_line("WOLFOS_IOAPIC_IRQ_ERROR reason=ioapic_unmap_failed");
                false
            } else {
                outcome
            }
        }
        Err(reason) => fail(reason),
    };
    x86_64::instructions::interrupts::disable();
    if !unmap_device_page(&mut mapper, LAPIC_SLOT, lapic_base) {
        return fail("lapic_unmap_failed");
    }
    result
}

fn run(
    window: &mut Window,
    route: crate::ioapic_layout::IsaRoute,
    bsp_lapic_id: u32,
    masked_low: u32,
    high: u32,
) -> bool {
    let lapic_id = lapic_read(LAPIC_ID_OFFSET) >> 24;
    if lapic_id != bsp_lapic_id {
        return fail("lapic_identity_mismatch");
    }
    // A task priority at or above the vector's class would block it; refuse
    // rather than report a delivery failure the route did not cause.
    if lapic_read(LAPIC_TPR_OFFSET) & 0xf0 >= u32::from(VECTOR & 0xf0) {
        return fail("tpr_blocks_vector");
    }
    let (low_register, high_register) = route.registers();
    let original_low = window.read(low_register);
    let original_high = window.read(high_register);
    if original_low & IOAPIC_REDIRECTION_MASKED == 0 {
        // Firmware left the pin live; never take over a route in use.
        return fail("pin_not_masked_on_entry");
    }

    // Program the destination first, then the masked low half, and read
    // both back before anything can be delivered.
    window.write(high_register, high);
    window.write(low_register, masked_low);
    if window.read(high_register) != high || window.read(low_register) != masked_low {
        window.write(low_register, original_low);
        window.write(high_register, original_high);
        return fail("entry_readback_mismatch");
    }

    let pic_masks = u16::from(inb(PIC_MASTER_DATA)) | (u16::from(inb(PIC_SLAVE_DATA)) << 8);
    outb(PIC_MASTER_DATA, 0xff);
    outb(PIC_SLAVE_DATA, 0xff);
    let svr_offset = lapic_irq_layout::SPURIOUS_VECTOR_OFFSET;
    let original_svr = lapic_read(svr_offset);
    let Ok(enabled_svr) = lapic_irq_layout::enabled_svr(original_svr, SPURIOUS_VECTOR, VECTOR)
    else {
        window.write(low_register, original_low);
        window.write(high_register, original_high);
        outb(PIC_MASTER_DATA, pic_masks as u8);
        outb(PIC_SLAVE_DATA, (pic_masks >> 8) as u8);
        return fail("invalid_svr");
    };
    lapic_write(svr_offset, enabled_svr);

    IRQS.store(0, Ordering::Relaxed);
    EOIS.store(0, Ordering::Relaxed);
    SPURIOUS.store(0, Ordering::Relaxed);
    // PIT channel 0, low/high byte, mode 2 rate generator, binary.
    set_pit(0x34, PIT_DIVISOR);
    serial::write_fmt(format_args!(
        "WOLFOS_IOAPIC_IRQ_BEGIN isa_irq={} gsi={} pin={} vector={:#x} dest={} hz={} required={}\n",
        route.irq, route.gsi, route.pin, VECTOR, bsp_lapic_id, FREQUENCY_HZ, REQUIRED_IRQS,
    ));

    window.write(low_register, masked_low & !IOAPIC_REDIRECTION_MASKED);
    x86_64::instructions::interrupts::enable();
    let mut delivered = false;
    for _ in 0..MAX_SPINS {
        if IRQS.load(Ordering::Relaxed) >= REQUIRED_IRQS {
            delivered = true;
            break;
        }
        core::hint::spin_loop();
    }
    x86_64::instructions::interrupts::disable();
    window.write(low_register, masked_low);
    // The read-back orders the mask write. An edge the LAPIC accepted just
    // before it is still owed to this CPU; let it arrive before the baseline.
    let _ = window.read(low_register);
    x86_64::instructions::interrupts::enable();
    for _ in 0..4096 {
        core::hint::spin_loop();
    }
    x86_64::instructions::interrupts::disable();
    let irqs = IRQS.load(Ordering::Relaxed);

    // With the pin masked and IF enabled, the still-running PIT must not
    // produce another interrupt.
    x86_64::instructions::interrupts::enable();
    let waited = wait_pit_periods(MASKED_PERIODS);
    x86_64::instructions::interrupts::disable();
    let after_mask = IRQS.load(Ordering::Relaxed) - irqs;
    let settled = window.read(low_register);
    let entry_idle = settled & (IOAPIC_REDIRECTION_PENDING | IOAPIC_REDIRECTION_REMOTE_IRR) == 0;
    let lapic_idle = !lapic_vector_bit(LAPIC_ISR_BASE) && !lapic_vector_bit(LAPIC_IRR_BASE);

    // Restore in reverse order of change.
    set_pit(0x36, 0);
    window.write(low_register, original_low);
    window.write(high_register, original_high);
    lapic_write(svr_offset, original_svr);
    outb(PIC_MASTER_DATA, pic_masks as u8);
    outb(PIC_SLAVE_DATA, (pic_masks >> 8) as u8);
    let restored = window.read(low_register) == original_low
        && window.read(high_register) == original_high
        && lapic_read(svr_offset) == original_svr
        && inb(PIC_MASTER_DATA) == pic_masks as u8
        && inb(PIC_SLAVE_DATA) == (pic_masks >> 8) as u8;

    let eois = EOIS.load(Ordering::Relaxed);
    let spurious = SPURIOUS.load(Ordering::Relaxed);
    if !(delivered
        && waited
        && after_mask == 0
        && entry_idle
        && lapic_idle
        && restored
        && eois == irqs)
    {
        serial::write_fmt(format_args!(
            "WOLFOS_IOAPIC_IRQ_ERROR reason=evidence delivered={} irqs={} eoi={} spurious={} after_mask={} masked_wait={} entry_idle={} lapic_idle={} restored={}\n",
            u8::from(delivered),
            irqs,
            eois,
            spurious,
            after_mask,
            u8::from(waited),
            u8::from(entry_idle),
            u8::from(lapic_idle),
            u8::from(restored),
        ));
        return false;
    }
    serial::write_fmt(format_args!(
        "WOLFOS_IOAPIC_IRQ_OK isa_irq={} gsi={} pin={} vector={:#x} dest={} irqs={} eoi={} spurious={} after_mask=0 entry_idle=1 lapic_idle=1 restored=1 pit=mode3_65536\n",
        route.irq, route.gsi, route.pin, VECTOR, bsp_lapic_id, irqs, eois, spurious,
    ));
    true
}
