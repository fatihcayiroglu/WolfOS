//! QEMU-only: deliver the i8042 keyboard's ISA IRQ1 through the verified
//! I/O APIC route to the BSP's local APIC, with the 8259 PIC fully masked.
//!
//! This flavor replaces the PIC IRQ1 path of the PS/2 IRQ experiment and
//! nothing else: the same handler reads the same port and fills the same
//! bounded queue; only where the interrupt comes from and where its EOI goes
//! change. It is NOT an interrupt-routing driver. The BSP keeps the LAPIC
//! page and the I/O APIC page mapped at their test slots for the rest of
//! the boot, because the PS/2 demo never returns.
//!
//! Evidence it collects:
//! - the route comes only from the boot-time topology that passed register
//!   confirmation (`ioapic_probe::verified_topology`);
//! - the pin must be masked on entry and is programmed masked and read back
//!   before it is unmasked;
//! - both PIC masks are 0xff before the pin is unmasked and still 0xff when
//!   the keyboard proof finishes, so no counted interrupt came from the PIC;
//! - every handled interrupt writes one LAPIC EOI, no spurious interrupt
//!   arrives, and afterwards the vector is neither in service nor requested
//!   at the LAPIC and the entry shows no pending delivery or remote IRR.

use core::arch::asm;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use limine::memmap::Entry;
use x86_64::structures::idt::InterruptStackFrame;

use crate::bsp_lapic_slot::{self as lapic, read as lapic_read, write as lapic_write};
use crate::ioapic_layout::{
    IOAPIC_REDIRECTION_MASKED, IOAPIC_REDIRECTION_PENDING, IOAPIC_REDIRECTION_REMOTE_IRR, isa_route,
};
use crate::ioapic_probe::{PROBE_VIRTUAL_ADDRESS, Window, map_device_page, verified_topology};
use crate::{lapic_irq_layout, serial};

pub const SPURIOUS_VECTOR: u8 = 0xff;
const ISA_IRQ: u8 = 1;
const PAGE_BYTES: u64 = 4096;
const PIC_MASTER_DATA: u16 = 0x21;
const PIC_SLAVE_DATA: u16 = 0xa1;
const I8042_STATUS: u16 = 0x64;
const I8042_OUTPUT_FULL: u8 = 1;
/// IF=1 spins after the pin is masked, so an edge the LAPIC accepted just
/// before is handled (and counted) before the idle checks.
const DRAIN_SPINS: u64 = 1_000_000;

struct Route {
    window: Window,
    low_register: u32,
    masked_low: u32,
}

/// Written once by `install` on the BSP with IF=0, before `READY` is set;
/// afterwards read only on the BSP.
struct RouteCell(UnsafeCell<Option<Route>>);
// SAFETY: see `RouteCell`; BSP-only, written before publication.
unsafe impl Sync for RouteCell {}

static ROUTE: RouteCell = RouteCell(UnsafeCell::new(None));
static READY: AtomicBool = AtomicBool::new(false);
static SPURIOUS: AtomicU64 = AtomicU64::new(0);

fn outb(port: u16, value: u8) {
    // SAFETY: legacy PIC data ports on the BSP at CPL0, QEMU-only flavor.
    unsafe {
        asm!("out dx, al", in("dx") port, in("al") value,
            options(nomem, nostack, preserves_flags));
    }
}

fn inb(port: u16) -> u8 {
    let value: u8;
    // SAFETY: reading the PIC mask registers has no side effects.
    unsafe {
        asm!("in al, dx", in("dx") port, lateout("al") value,
            options(nomem, nostack, preserves_flags));
    }
    value
}

fn fail(reason: &str) -> bool {
    serial::write_fmt(format_args!("WOLFOS_PS2_IOAPIC_ERROR reason={reason}\n"));
    false
}

fn with_route<R>(f: impl FnOnce(&mut Route) -> R) -> Option<R> {
    if !READY.load(Ordering::Acquire) {
        return None;
    }
    // SAFETY: published with Release after the only write. Only `unmask`
    // and `finish` call this, on the BSP, one at a time; the IRQ1 handler
    // never touches the route, so the borrow is unique for `f`.
    unsafe { (*ROUTE.0.get()).as_mut().map(f) }
}

fn pic_fully_masked() -> bool {
    inb(PIC_MASTER_DATA) == 0xff && inb(PIC_SLAVE_DATA) == 0xff
}

/// Spurious LAPIC interrupts are counted and never acknowledged.
pub extern "x86-interrupt" fn spurious(_frame: InterruptStackFrame) {
    SPURIOUS.fetch_add(1, Ordering::Relaxed);
}

/// The IRQ1 handler's acknowledgement: one LAPIC EOI.
pub fn eoi() {
    let (offset, value) = lapic_irq_layout::eoi_write();
    lapic_write(offset, value);
}

/// Map the BSP LAPIC and the I/O APIC that owns ISA IRQ1, mask the PIC,
/// enable the LAPIC and program the pin masked with `vector`. BSP only,
/// IF=0, after the IDT holds the IRQ1 and spurious handlers.
pub fn install(bsp_lapic_id: u32, hhdm: u64, entries: &[&Entry], vector: u8) -> bool {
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
    let Ok((masked_low, high)) = route.redirection(vector, bsp_lapic_id, true) else {
        return fail("invalid_entry");
    };
    let ioapic_address = u64::from(unit.declaration.address);
    let ioapic_page = ioapic_address & !(PAGE_BYTES - 1);

    // SAFETY: only the BSP changes the page tables; the APs and this CPU's
    // interrupt handlers never touch them, and no other mapper is live.
    let Some(mut mapper) = (unsafe { crate::paging::live_mapper(hhdm) }) else {
        return fail("invalid_cr3_or_hhdm");
    };
    if let Err(reason) = lapic::map(&mut mapper, hhdm, entries, bsp_lapic_id) {
        return fail(reason);
    }
    if lapic::tpr_blocks(vector) {
        return fail("tpr_blocks_vector");
    }
    if let Err(reason) = map_device_page(
        &mut mapper,
        hhdm,
        entries,
        PROBE_VIRTUAL_ADDRESS,
        ioapic_page,
    ) {
        return fail(reason);
    }
    // SAFETY: the unit's aperture was just mapped UC at the probe slot and
    // stays mapped for the rest of the boot; the parser proved IOREGSEL and
    // IOWIN lie inside the page.
    let mut window = unsafe { Window::new(PROBE_VIRTUAL_ADDRESS + (ioapic_address - ioapic_page)) };
    let (low_register, high_register) = route.registers();
    if window.read(low_register) & IOAPIC_REDIRECTION_MASKED == 0 {
        // Firmware left the pin live; never take over a route in use.
        return fail("pin_not_masked_on_entry");
    }
    window.write(high_register, high);
    window.write(low_register, masked_low);
    if window.read(high_register) != high || window.read(low_register) != masked_low {
        window.write(low_register, masked_low | IOAPIC_REDIRECTION_MASKED);
        return fail("entry_readback_mismatch");
    }

    outb(PIC_MASTER_DATA, 0xff);
    outb(PIC_SLAVE_DATA, 0xff);
    if !pic_fully_masked() {
        return fail("pic_mask_readback_mismatch");
    }
    let svr_offset = lapic_irq_layout::SPURIOUS_VECTOR_OFFSET;
    let Ok(enabled_svr) =
        lapic_irq_layout::enabled_svr(lapic_read(svr_offset), SPURIOUS_VECTOR, vector)
    else {
        return fail("invalid_svr");
    };
    lapic_write(svr_offset, enabled_svr);
    if lapic_read(svr_offset) != enabled_svr {
        return fail("svr_readback_mismatch");
    }
    SPURIOUS.store(0, Ordering::Relaxed);

    // SAFETY: the only write, before publication, on the BSP with IF=0.
    unsafe {
        *ROUTE.0.get() = Some(Route {
            window,
            low_register,
            masked_low,
        });
    }
    READY.store(true, Ordering::Release);
    serial::write_fmt(format_args!(
        "WOLFOS_PS2_IOAPIC_ROUTE_OK isa_irq={} gsi={} pin={} vector={:#x} dest={} pic=masked\n",
        route.irq, route.gsi, route.pin, vector, bsp_lapic_id,
    ));
    true
}

/// Unmask the programmed pin. Called with IF=0 by the PS/2 IRQ start path
/// in place of the PIC setup.
pub fn unmask() -> bool {
    if !pic_fully_masked() {
        return fail("pic_not_masked");
    }
    // The pin is edge-triggered: a byte already waiting would hold the line
    // high and no new edge would ever arrive. Refuse rather than hang.
    if inb(I8042_STATUS) & I8042_OUTPUT_FULL != 0 {
        return fail("i8042_output_full_before_unmask");
    }
    with_route(|route| {
        let live = route.masked_low & !IOAPIC_REDIRECTION_MASKED;
        route.window.write(route.low_register, live);
        route.window.read(route.low_register) == live
    })
    .map_or_else(
        || fail("route_not_installed"),
        |ok| ok || fail("unmask_readback_mismatch"),
    )
}

/// Called with IF=0 at the end of the keyboard proof, and returns with
/// IF=0: mask the pin again, let an edge already owed to this CPU arrive,
/// then check that the PIC stayed masked, nothing spurious arrived and both
/// the LAPIC and the entry are idle. Returns (pic_masked, spurious,
/// lapic_idle, entry_idle).
pub fn finish(vector: u8) -> (bool, u64, bool, bool) {
    // The read-back orders the mask write before the drain.
    let Some(low) = with_route(|route| {
        route.window.write(route.low_register, route.masked_low);
        route.window.read(route.low_register)
    }) else {
        return (false, u64::MAX, false, false);
    };
    x86_64::instructions::interrupts::enable();
    for _ in 0..DRAIN_SPINS {
        core::hint::spin_loop();
    }
    x86_64::instructions::interrupts::disable();
    let entry_idle = low & IOAPIC_REDIRECTION_MASKED != 0
        && low & (IOAPIC_REDIRECTION_PENDING | IOAPIC_REDIRECTION_REMOTE_IRR) == 0;
    (
        pic_fully_masked(),
        SPURIOUS.load(Ordering::Relaxed),
        lapic::vector_idle(vector),
        entry_idle,
    )
}
