//! QEMU-only I/O APIC and COM1 helpers shared by the AMD-Vi (ADR-0188)
//! and VT-d (ADR-0190) I/O APIC remapping smokes. The I/O APIC page
//! is reached through a caller-mapped UC slot; every entry write is
//! read back. Compiled only with a QEMU IOMMU smoke feature.

use crate::ioapic_rte::{
    IOAPIC_IOREGSEL, IOAPIC_IOWIN, IOAPIC_RTE_MASKED, IOAPIC_RTE_READ_ONLY, ioapic_rte_registers,
};
use crate::qemu_lapic_msi::port_in;

/// COM1 and the 16550 registers the stages use (Linux v6.12
/// `serial_reg.h`, QEMU 8.2.2 `serial.c`): IER (THRI bit 1), IIR (bit
/// 0 set when no interrupt is pending), LCR (DLAB bit 7), LSR (THRE
/// 0x20, TEMT 0x40).
pub(crate) const COM1: u16 = 0x3f8;
pub(crate) const UART_IER: u16 = COM1 + 1;
pub(crate) const UART_IIR: u16 = COM1 + 2;
pub(crate) const UART_LCR: u16 = COM1 + 3;
pub(crate) const UART_LSR: u16 = COM1 + 5;
pub(crate) const UART_IER_THRI: u8 = 0x02;
pub(crate) const UART_IIR_NO_INT: u8 = 0x01;
pub(crate) const UART_LCR_DLAB: u8 = 0x80;
pub(crate) const UART_LSR_EMPTY: u8 = 0x60;
/// The ISA IRQ the stages raise: COM1's.
pub(crate) const COM1_ISA_IRQ: u8 = 4;

/// Read I/O APIC register `register` through the page mapped at
/// `slot`, the I/O APIC's registers at `offset` inside it.
pub(crate) fn ioapic_read(slot: u64, offset: usize, register: u32) -> u32 {
    crate::qemu_lapic_msi::write(slot, offset + IOAPIC_IOREGSEL, register);
    crate::qemu_lapic_msi::read(slot, offset + IOAPIC_IOWIN)
}

pub(crate) fn ioapic_write(slot: u64, offset: usize, register: u32, value: u32) {
    crate::qemu_lapic_msi::write(slot, offset + IOAPIC_IOREGSEL, register);
    crate::qemu_lapic_msi::write(slot, offset + IOAPIC_IOWIN, value);
}

pub(crate) fn read_rte(slot: u64, offset: usize, pin: u32, entries: u32) -> Option<u64> {
    let (low, high) = ioapic_rte_registers(pin, entries)?;
    Some(
        u64::from(ioapic_read(slot, offset, low))
            | (u64::from(ioapic_read(slot, offset, high)) << 32),
    )
}

/// Write `pin`'s entry. When the new entry is masked, the low half
/// (which holds the mask) goes first; otherwise the high half does, so
/// the entry is never unmasked with a stale destination or index.
pub(crate) fn write_rte(slot: u64, offset: usize, pin: u32, entries: u32, value: u64) -> bool {
    let Some((low, high)) = ioapic_rte_registers(pin, entries) else {
        return false;
    };
    if value & IOAPIC_RTE_MASKED != 0 {
        ioapic_write(slot, offset, low, value as u32);
        ioapic_write(slot, offset, high, (value >> 32) as u32);
    } else {
        ioapic_write(slot, offset, high, (value >> 32) as u32);
        ioapic_write(slot, offset, low, value as u32);
    }
    read_rte(slot, offset, pin, entries)
        .is_some_and(|read| read & !IOAPIC_RTE_READ_ONLY == value & !IOAPIC_RTE_READ_ONLY)
}

/// How many of the I/O APIC's entries read back masked.
pub(crate) fn masked_pins(slot: u64, offset: usize, entries: u32) -> u32 {
    (0..entries)
        .filter(|&pin| {
            read_rte(slot, offset, pin, entries).is_some_and(|rte| rte & IOAPIC_RTE_MASKED != 0)
        })
        .count() as u32
}

/// COM1 has its interrupts off and none pending.
pub(crate) fn uart_quiet() -> bool {
    port_in(UART_IER) == 0 && port_in(UART_IIR) & UART_IIR_NO_INT != 0
}
