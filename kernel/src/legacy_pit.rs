//! PIT channel 0 and 8259 mask helpers shared by the QEMU-only I/O APIC
//! delivery proofs. Port I/O only; callers own the timing and restore.

use core::arch::asm;

pub const PIC_MASTER_DATA: u16 = 0x21;
pub const PIC_SLAVE_DATA: u16 = 0xa1;
const PIT_CHANNEL0: u16 = 0x40;
const PIT_COMMAND: u16 = 0x43;
const PIT_CLOCK_HZ: u32 = 1_193_182;
/// Channel 0, low/high byte, mode 2 rate generator, binary.
pub const MODE2_RATE: u8 = 0x34;
/// Channel 0, low/high byte, mode 3 square wave, binary (firmware default).
pub const MODE3_SQUARE: u8 = 0x36;
const MAX_SPINS: u64 = 500_000_000;

pub fn outb(port: u16, value: u8) {
    // SAFETY: legacy PIT/PIC ports on the calling CPU at CPL0, used only by
    // QEMU-only proof flavors that own these devices while they run.
    unsafe {
        asm!("out dx, al", in("dx") port, in("al") value,
            options(nomem, nostack, preserves_flags));
    }
}

pub fn inb(port: u16) -> u8 {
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

fn count() -> u16 {
    // Counter-latch command for channel 0, then low and high bytes.
    outb(PIT_COMMAND, 0x00);
    let low = inb(PIT_CHANNEL0);
    let high = inb(PIT_CHANNEL0);
    u16::from_le_bytes([low, high])
}

/// Wait until channel 0 has reloaded `periods` times. False on timeout.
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

/// Both 8259 mask registers, master in the low byte.
pub fn pic_masks() -> u16 {
    u16::from(inb(PIC_MASTER_DATA)) | (u16::from(inb(PIC_SLAVE_DATA)) << 8)
}

pub fn set_pic_masks(masks: u16) {
    outb(PIC_MASTER_DATA, masks as u8);
    outb(PIC_SLAVE_DATA, (masks >> 8) as u8);
}
