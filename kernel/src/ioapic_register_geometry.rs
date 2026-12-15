//! Shared I/O APIC redirection-register geometry. Pure arithmetic only.
//! IOREGSEL has an eight-bit selector. Each redirection entry occupies
//! two selectors starting at 0x10; 0xff is the last addressable index.
//! Keep the raw version-field decoder separate from the access limit:
//! malformed firmware/device reports must not extend the selector range.

pub const IOAPIC_REG_REDIRECTION_BASE: u32 = 0x10;
pub const IOAPIC_MAX_REDIRECTION_ENTRIES: u16 =
    ((0x100 - IOAPIC_REG_REDIRECTION_BASE) / 2) as u16;

pub const fn ioapic_redirection_entries(version: u32) -> u32 {
    ((version >> 16) & 0xff) + 1
}
