//! Isolated real IRQ1 i8042 → bounded SPSC queue acceptance path for QEMU.
//! PIC IRQ0 and all slave IRQs stay masked. Handler never renders/decodes,
//! logs, allocates, locks, changes device config or calls shell commands.
//! Experimental BSP-only legacy PC; not a production PS/2/USB driver.

use core::arch::asm;
use core::sync::atomic::{AtomicUsize, Ordering};
use x86_64::structures::idt::InterruptStackFrame;
use crate::ps2_scancode_queue::ScancodeQueue;

/// The PIC flavors use the kernel's IRQ1 remap vector. The I/O APIC flavor
/// uses a vector no 8259 produces (firmware 0x08..=0x0f, 0x70..=0x77; remap
/// 0x20..=0x2f), so the vector itself shows the route; priority class 4.
#[cfg(not(feature = "ps2-graphics-ioapic-smoke"))]
pub const VECTOR: u8 = 0x21;
#[cfg(feature = "ps2-graphics-ioapic-smoke")]
pub const VECTOR: u8 = 0x41;
#[cfg_attr(feature = "ps2-graphics-ioapic-smoke", allow(dead_code))]
const MASTER_COMMAND: u16 = 0x20;
#[cfg_attr(feature = "ps2-graphics-ioapic-smoke", allow(dead_code))]
const MASTER_DATA: u16 = 0x21;
#[cfg_attr(feature = "ps2-graphics-ioapic-smoke", allow(dead_code))]
const SLAVE_COMMAND: u16 = 0xa0;
#[cfg_attr(feature = "ps2-graphics-ioapic-smoke", allow(dead_code))]
const SLAVE_DATA: u16 = 0xa1;

// The adversarial QEMU flavor alone uses eight slots to force backpressure.
#[cfg(feature = "ps2-graphics-overflow-smoke")]
static SCANCODES: ScancodeQueue<8> = ScancodeQueue::new();
#[cfg(not(feature = "ps2-graphics-overflow-smoke"))]
static SCANCODES: ScancodeQueue<64> = ScancodeQueue::new();
static IRQS: AtomicUsize = AtomicUsize::new(0);
static EOIS: AtomicUsize = AtomicUsize::new(0);

#[cfg_attr(feature = "ps2-graphics-ioapic-smoke", allow(dead_code))]
#[inline]
fn outb(port: u16, value: u8) {
    // SAFETY: only isolated QEMU legacy PIC command/data ports.
    unsafe { asm!("out dx, al", in("dx") port, in("al") value,
        options(nomem, nostack, preserves_flags)); }
}
#[cfg_attr(feature = "ps2-graphics-ioapic-smoke", allow(dead_code))]
fn wait_io() { outb(0x80, 0); }

pub extern "x86-interrupt" fn irq1(_frame: InterruptStackFrame) {
    IRQS.fetch_add(1, Ordering::Relaxed);
    match crate::ps2_keyboard::read_scancode_checked() {
        Ok(Some(scan)) => {
            // Losing even a break code can corrupt modifier state. The queue
            // poisons the foreground session instead of silently dropping it.
            SCANCODES.push(scan);
        }
        Ok(None) => {} // no data or unrelated AUX controller traffic
        Err(()) => SCANCODES.poison(), // keyboard parity/timeout: lost byte
    }
    // Acknowledge even if OBF is empty or the queue is full; otherwise the
    // IRQ line could remain blocked indefinitely. The I/O APIC flavor takes
    // IRQ1 through the local APIC, so its EOI goes there instead.
    #[cfg(feature = "ps2-graphics-ioapic-smoke")]
    crate::ps2_ioapic_route::eoi();
    #[cfg(not(feature = "ps2-graphics-ioapic-smoke"))]
    outb(MASTER_COMMAND, 0x20);
    EOIS.fetch_add(1, Ordering::Release);
}

/// Called once on BSP after its IDT already contains our IRQ1 vector.
/// In the I/O APIC flavor the PIC stays fully masked and the verified
/// I/O APIC pin for ISA IRQ1, installed earlier, is unmasked instead.
#[cfg(feature = "ps2-graphics-ioapic-smoke")]
pub fn start() {
    x86_64::instructions::interrupts::disable();
    if !crate::ps2_ioapic_route::unmask() {
        serial_fail_and_halt();
    }
    x86_64::instructions::interrupts::enable();
}

#[cfg(feature = "ps2-graphics-ioapic-smoke")]
fn serial_fail_and_halt() -> ! {
    crate::serial::write_line("WOLFOS_PS2_IOAPIC_TEST_FAILED stage=unmask");
    crate::halt_forever();
}

/// Called once on BSP after its IDT already contains our IRQ1 vector.
#[cfg(not(feature = "ps2-graphics-ioapic-smoke"))]
pub fn start() {
    x86_64::instructions::interrupts::disable();
    // Reinitialize legacy PICs while masked. Use existing QEMU timer-smoke
    // remap (master 0x20, slave 0x28) but unmask IRQ1 ONLY.
    outb(MASTER_DATA, 0xff);
    outb(SLAVE_DATA, 0xff);
    outb(MASTER_COMMAND, 0x11); wait_io();
    outb(SLAVE_COMMAND, 0x11); wait_io();
    outb(MASTER_DATA, 0x20); wait_io();
    outb(SLAVE_DATA, 0x28); wait_io();
    outb(MASTER_DATA, 0x04); wait_io();
    outb(SLAVE_DATA, 0x02); wait_io();
    outb(MASTER_DATA, 0x01); wait_io();
    outb(SLAVE_DATA, 0x01); wait_io();
    outb(SLAVE_DATA, 0xff);
    outb(MASTER_DATA, 0xfd); // master IRQ1 only (bit 1 cleared)
    x86_64::instructions::interrupts::enable();
}

/// Read by foreground only; no PS/2 0x60/0x64 polling outside the handler.
pub fn take() -> Result<Option<u8>, ()> {
    SCANCODES.pop()
}

pub fn evidence() -> (usize, usize, usize, bool) {
    (
        IRQS.load(Ordering::Acquire),
        EOIS.load(Ordering::Acquire),
        SCANCODES.dropped(),
        SCANCODES.poisoned(),
    )
}
