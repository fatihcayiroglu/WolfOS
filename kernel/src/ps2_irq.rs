//! Real IRQ1 (and, for the desktop, IRQ12) i8042 → bounded SPSC queues.
//! PIC IRQ0 stays masked except on the desktop, whose time-slice clock it
//! is, and every slave IRQ but the desktop's IRQ12.
//! Handlers never render/decode,
//! logs, allocates, locks, changes device config or calls shell commands.
//! Experimental BSP-only legacy PC; not a production PS/2/USB driver.

#[cfg(any(
    test,
    all(
        any(
            feature = "ps2-desktop-terminal-smoke",
            feature = "ps2-graphics-irq-smoke",
            wolfos_desktop,
        ),
        not(feature = "ps2-graphics-ioapic-smoke"),
    ),
))]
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
#[cfg(any(
    test,
    all(
        any(
            feature = "ps2-desktop-terminal-smoke",
            feature = "ps2-graphics-irq-smoke",
            wolfos_desktop,
        ),
        not(feature = "ps2-graphics-ioapic-smoke"),
    ),
))]
const MASTER_COMMAND: u16 = 0x20;
#[cfg(any(
    test,
    all(
        any(
            feature = "ps2-desktop-terminal-smoke",
            feature = "ps2-graphics-irq-smoke",
            wolfos_desktop,
        ),
        not(feature = "ps2-graphics-ioapic-smoke"),
    ),
))]
const MASTER_DATA: u16 = 0x21;
#[cfg(any(
    test,
    all(
        any(
            feature = "ps2-desktop-terminal-smoke",
            feature = "ps2-graphics-irq-smoke",
            wolfos_desktop,
        ),
        not(feature = "ps2-graphics-ioapic-smoke"),
    ),
))]
const SLAVE_COMMAND: u16 = 0xa0;
#[cfg(any(
    test,
    all(
        any(
            feature = "ps2-desktop-terminal-smoke",
            feature = "ps2-graphics-irq-smoke",
            wolfos_desktop,
        ),
        not(feature = "ps2-graphics-ioapic-smoke"),
    ),
))]
const SLAVE_DATA: u16 = 0xa1;

// The adversarial QEMU flavor alone uses eight slots to force backpressure.
#[cfg(feature = "ps2-graphics-overflow-smoke")]
static SCANCODES: ScancodeQueue<8> = ScancodeQueue::new();
#[cfg(not(any(feature = "ps2-graphics-overflow-smoke", wolfos_desktop)))]
static SCANCODES: ScancodeQueue<64> = ScancodeQueue::new();
// The desktop composes whole windows between reads, so it keeps more.
#[cfg(wolfos_desktop)]
static SCANCODES: ScancodeQueue<256> = ScancodeQueue::new();
static IRQS: AtomicUsize = AtomicUsize::new(0);
static EOIS: AtomicUsize = AtomicUsize::new(0);

/// The mouse's IRQ12 arrives through the slave PIC, remapped at 0x28.
#[cfg(wolfos_desktop)]
pub const AUX_VECTOR: u8 = 0x2c;
#[cfg(wolfos_desktop)]
static AUX: ScancodeQueue<512> = ScancodeQueue::new();
#[cfg(wolfos_desktop)]
static AUX_IRQS: AtomicUsize = AtomicUsize::new(0);
#[cfg(wolfos_desktop)]
static AUX_EOIS: AtomicUsize = AtomicUsize::new(0);

#[inline]
#[cfg(any(
    test,
    all(
        any(
            feature = "ps2-desktop-terminal-smoke",
            feature = "ps2-graphics-irq-smoke",
            wolfos_desktop,
        ),
        not(feature = "ps2-graphics-ioapic-smoke"),
    ),
))]
fn outb(port: u16, value: u8) {
    // SAFETY: only isolated QEMU legacy PIC command/data ports.
    unsafe { asm!("out dx, al", in("dx") port, in("al") value,
        options(nomem, nostack, preserves_flags)); }
}
#[cfg(any(
    test,
    all(
        any(
            feature = "ps2-desktop-terminal-smoke",
            feature = "ps2-graphics-irq-smoke",
            wolfos_desktop,
        ),
        not(feature = "ps2-graphics-ioapic-smoke"),
    ),
))]
fn wait_io() { outb(0x80, 0); }

/// The desktop drains bytes from either port into that port's queue, so
/// a mouse byte found by the keyboard's IRQ is kept, not thrown away.
#[cfg(wolfos_desktop)]
fn drain_either() {
    use crate::ps2_keyboard::{Port, read_either_checked};
    match read_either_checked() {
        Ok(Some((Port::Keyboard, scan))) => {
            SCANCODES.push(scan);
        }
        Ok(Some((Port::Aux, byte))) => {
            AUX.push(byte);
        }
        Ok(None) => {}
        Err(Port::Keyboard) => SCANCODES.poison(),
        Err(Port::Aux) => AUX.poison(),
    }
}

pub extern "x86-interrupt" fn irq1(_frame: InterruptStackFrame) {
    IRQS.fetch_add(1, Ordering::Relaxed);
    #[cfg(wolfos_desktop)]
    drain_either();
    #[cfg(not(wolfos_desktop))]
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

/// The mouse's IRQ12: the slave PIC's line 4, acknowledged on both PICs.
#[cfg(wolfos_desktop)]
pub extern "x86-interrupt" fn irq12(_frame: InterruptStackFrame) {
    AUX_IRQS.fetch_add(1, Ordering::Relaxed);
    drain_either();
    outb(SLAVE_COMMAND, 0x20);
    outb(MASTER_COMMAND, 0x20);
    AUX_EOIS.fetch_add(1, Ordering::Release);
}

/// Called once on BSP after its IDT already contains our IRQ1 vector.
#[cfg(not(any(wolfos_desktop, feature = "ps2-graphics-ioapic-smoke")))]
pub fn start() {
    // Master IRQ1 only (bit 1 cleared); the slave stays fully masked.
    program_pics(0xfd, 0xff);
}

/// As `start`, and the mouse too: master IRQ1 and the IRQ2 cascade,
/// slave IRQ12. The IDT must already hold `AUX_VECTOR`.
/// The desktop also takes IRQ0, its time-slice clock (ADR-0341).
#[cfg(wolfos_desktop)]
pub fn start_with_aux() {
    program_pics(0xf8, 0xef);
}

/// The desktop without a mouse: IRQ0 and IRQ1.
#[cfg(wolfos_desktop)]
pub fn start_with_clock() {
    program_pics(0xfc, 0xff);
}

#[cfg(not(feature = "ps2-graphics-ioapic-smoke"))]
fn program_pics(master_mask: u8, slave_mask: u8) {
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
    outb(SLAVE_DATA, slave_mask);
    outb(MASTER_DATA, master_mask);
    x86_64::instructions::interrupts::enable();
}

/// Read by foreground only; no PS/2 0x60/0x64 polling outside the handler.
pub fn take() -> Result<Option<u8>, ()> {
    SCANCODES.pop()
}

/// The mouse's bytes, as `take` gives the keyboard's.
#[cfg(wolfos_desktop)]
pub fn take_aux() -> Result<Option<u8>, ()> {
    AUX.pop()
}

/// IRQ12 count, its acknowledgements, bytes the full queue refused and
/// whether a lost byte stopped the mouse.
#[cfg(wolfos_desktop)]
pub fn aux_evidence() -> (usize, usize, usize, bool) {
    (
        AUX_IRQS.load(Ordering::Acquire),
        AUX_EOIS.load(Ordering::Acquire),
        AUX.dropped(),
        AUX.poisoned(),
    )
}

pub fn evidence() -> (usize, usize, usize, bool) {
    (
        IRQS.load(Ordering::Acquire),
        EOIS.load(Ordering::Acquire),
        SCANCODES.dropped(),
        SCANCODES.poisoned(),
    )
}
