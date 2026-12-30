//! The local APIC's x2APIC interface: which MSR holds each register, and
//! how an interrupt command is written. Pure, host-tested (ADR-0601).
//!
//! From the Intel 64 and IA-32 Architectures Software Developer's Manual,
//! Volume 3A, section 11.12.1.2 "x2APIC Register Address Space" and its
//! table "Local APIC Register Address Map Supported by x2APIC": the
//! register at xAPIC MMIO offset `X` is MSR `0x800 + X / 16`, except that
//! some xAPIC registers have no MSR (the destination format, the
//! arbitration and remote read registers, and the command's upper half,
//! for the command is one 64-bit MSR with the destination in bits 63:32).
//! In x2APIC mode the APIC ID register holds the whole 32-bit ID, and the
//! command has no delivery status bit to wait on.

/// The first MSR of the x2APIC range.
const BASE: u32 = 0x800;
/// The interrupt command, at the xAPIC command's lower word's place.
pub const COMMAND: u32 = BASE + 0x300 / 16;

/// Whether `offset` is an xAPIC register the x2APIC interface keeps, and
/// whether it may be written there.
const fn kind(offset: usize) -> Option<bool> {
    match offset {
        // ID, version, processor priority, logical destination, ISR, TMR,
        // IRR, current count: read only.
        0x20 | 0x30 | 0xa0 | 0xd0 | 0x100..=0x270 | 0x390 => Some(false),
        // Task priority, EOI, spurious vector, error status, LVT CMCI, the
        // command, the local vectors, initial count, divide, self IPI.
        0x80 | 0xb0 | 0xf0 | 0x280 | 0x2f0 | 0x300 | 0x320..=0x370 | 0x380 | 0x3e0 | 0x3f0 => Some(true),
        _ => None,
    }
}

/// The MSR that holds the register at xAPIC `offset`, if there is one.
pub const fn msr(offset: usize) -> Option<u32> {
    if offset % 16 != 0 || kind(offset).is_none() {
        return None;
    }
    Some(BASE + (offset / 16) as u32)
}

/// The MSR to write for the register at xAPIC `offset`, if it is writable.
pub const fn writable(offset: usize) -> Option<u32> {
    match kind(offset) {
        Some(true) => msr(offset),
        _ => None,
    }
}

/// The interrupt command for `destination`, with the xAPIC command's lower
/// word `low` (vector, delivery mode, level, shorthand).
pub const fn command(destination: u32, low: u32) -> u64 {
    (destination as u64) << 32 | low as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_are_where_the_manual_puts_them() {
        assert_eq!(msr(0x20), Some(0x802));
        assert_eq!(msr(0x30), Some(0x803));
        assert_eq!(msr(0x80), Some(0x808));
        assert_eq!(writable(0xb0), Some(0x80b));
        assert_eq!(writable(0xf0), Some(0x80f));
        assert_eq!(msr(0x100), Some(0x810));
        assert_eq!(msr(0x270), Some(0x827));
        assert_eq!(writable(0x300), Some(0x830));
        assert_eq!(COMMAND, 0x830);
        assert_eq!(writable(0x320), Some(0x832));
        assert_eq!(writable(0x370), Some(0x837));
        assert_eq!(writable(0x380), Some(0x838));
        assert_eq!(msr(0x390), Some(0x839));
        assert_eq!(writable(0x3e0), Some(0x83e));
        assert_eq!(writable(0x3f0), Some(0x83f));
    }

    #[test]
    fn registers_x2apic_drops_have_no_msr() {
        // Arbitration priority, remote read, destination format, the
        // command's upper half, and offsets between registers.
        for offset in [0x90, 0xc0, 0xe0, 0x310, 0x3a0, 0x24, 0x1000] {
            assert_eq!(msr(offset), None, "{offset:#x}");
        }
    }

    #[test]
    fn read_only_registers_are_not_written() {
        for offset in [0x20, 0x30, 0xa0, 0xd0, 0x100, 0x200, 0x390] {
            assert!(msr(offset).is_some());
            assert_eq!(writable(offset), None, "{offset:#x}");
        }
    }

    #[test]
    fn the_command_carries_the_whole_destination() {
        assert_eq!(command(0x1_0002, 0x4500), 0x0001_0002_0000_4500);
        assert_eq!(command(0, 0xe8), 0xe8);
    }
}
