//! PIT channel 0 and 8259 mask helpers shared by the QEMU-only I/O APIC
//! delivery proofs. Port I/O only; callers own the timing and restore.

use core::arch::asm;

#[cfg(any(feature = "ioapic-irq-smoke", feature = "ioapic-ap-irq-smoke", feature = "msix-affinity-smoke"))]
const PIC_MASTER_DATA: u16 = 0x21;
#[cfg(any(feature = "ioapic-irq-smoke", feature = "ioapic-ap-irq-smoke", feature = "msix-affinity-smoke"))]
const PIC_SLAVE_DATA: u16 = 0xa1;
const PIT_CHANNEL0: u16 = 0x40;
const PIT_COMMAND: u16 = 0x43;
const PIT_CLOCK_HZ: u32 = 1_193_182;
/// Channel 0, low/high byte, mode 2 rate generator, binary.
pub const MODE2_RATE: u8 = 0x34;
/// Channel 0, low/high byte, mode 3 square wave, binary (firmware default).
#[cfg(not(wolfos_desktop))]
pub const MODE3_SQUARE: u8 = 0x36;
#[cfg(not(wolfos_desktop))]
const MAX_SPINS: u64 = 500_000_000;

fn outb(port: u16, value: u8) {
    // SAFETY: legacy PIT/PIC ports on the calling CPU at CPL0, used only by
    // QEMU-only proof flavors that own these devices while they run.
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

/// Divisor for `hz` on channel 0 (the 1.193182 MHz input clock).
pub const fn divisor(hz: u32) -> u16 {
    (PIT_CLOCK_HZ / hz) as u16
}

pub fn set(mode_command: u8, divisor: u16) {
    outb(PIT_COMMAND, mode_command);
    outb(PIT_CHANNEL0, divisor as u8);
    outb(PIT_CHANNEL0, (divisor >> 8) as u8);
}

/// Where channel 0 stands.
pub fn count() -> u16 {
    // Counter-latch command for channel 0, then low and high bytes.
    outb(PIT_COMMAND, 0x00);
    let low = inb(PIT_CHANNEL0);
    let high = inb(PIT_CHANNEL0);
    u16::from_le_bytes([low, high])
}

/// Clocks of channel 0, which runs at `hz` in mode 2, since this was made. It
/// must be asked at least once in each of its periods.
#[cfg(wolfos_desktop)]
pub struct Elapsed {
    divisor: u16,
    last: u16,
    clocks: u64,
}

#[cfg(wolfos_desktop)]
impl Elapsed {
    pub fn new(hz: u32) -> Self {
        Self { divisor: divisor(hz), last: count(), clocks: 0 }
    }
    pub fn clocks(&mut self) -> u64 {
        let now = count();
        self.clocks += u64::from(if now <= self.last { self.last - now } else { (self.divisor + self.last).saturating_sub(now) });
        self.last = now;
        self.clocks
    }
}

/// Wait until channel 0 has reloaded `periods` times. False on timeout.
#[cfg(not(wolfos_desktop))]
pub fn wait_periods(periods: u32) -> bool {
    let mut previous = count();
    let mut reloads = 0;
    for _ in 0..MAX_SPINS {
        let now = count();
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

/// Poll `ready` until it holds (true) or channel 0 has reloaded `periods`
/// times (false), so that a lost event shows up as a bounded failure.
#[cfg(feature = "msix-affinity-smoke")]
#[cfg(not(wolfos_desktop))]
pub fn wait_until(periods: u32, mut ready: impl FnMut() -> bool) -> bool {
    let mut previous = count();
    let mut reloads = 0;
    for _ in 0..MAX_SPINS {
        if ready() {
            return true;
        }
        let now = count();
        if now > previous {
            reloads += 1;
            if reloads >= periods {
                return ready();
            }
        }
        previous = now;
        core::hint::spin_loop();
    }
    ready()
}

/// Both 8259 mask registers, master in the low byte.
#[cfg(any(feature = "ioapic-irq-smoke", feature = "ioapic-ap-irq-smoke", feature = "msix-affinity-smoke"))]
pub fn pic_masks() -> u16 {
    u16::from(inb(PIC_MASTER_DATA)) | (u16::from(inb(PIC_SLAVE_DATA)) << 8)
}

#[cfg(any(feature = "ioapic-irq-smoke", feature = "ioapic-ap-irq-smoke", feature = "msix-affinity-smoke"))]
pub fn set_pic_masks(masks: u16) {
    outb(PIC_MASTER_DATA, masks as u8);
    outb(PIC_SLAVE_DATA, (masks >> 8) as u8);
}
