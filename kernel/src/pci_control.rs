//! What a normal boot writes to PCI configuration space, apart from `pci.rs`,
//! which only reads: a function's COMMAND register, and there only to take
//! something away from it. Boot CPU only.

use crate::pci::{self, PciAddress};
use core::arch::asm;

const CONFIG_ADDRESS: u16 = 0xCF8;
const CONFIG_DATA: u16 = 0xCFC;
const COMMAND: u32 = 0x04;
const BUS_MASTER: u16 = 1 << 2;
const NO_INTX: u16 = 1 << 10;

/// Forbid a function to reach memory by itself and to interrupt: bus
/// mastering off, INTx disabled. What it answers to stays as it was. Whether
/// it took both.
pub fn silence(address: PciAddress) -> bool {
    let value = pci::command_register(address) & !BUS_MASTER | NO_INTX;
    let select = 0x8000_0000
        | u32::from(address.bus) << 16
        | u32::from(address.device) << 11
        | u32::from(address.function) << 8
        | COMMAND;
    // SAFETY: configuration mechanism #1 on the boot CPU, as for the reads.
    // 16 bits, so that no status bit beside COMMAND is written back.
    unsafe {
        asm!("out dx, eax", in("dx") CONFIG_ADDRESS, in("eax") select, options(nomem, nostack, preserves_flags));
        asm!("out dx, ax", in("dx") CONFIG_DATA, in("ax") value, options(nomem, nostack, preserves_flags));
    }
    pci::command_register(address) & (BUS_MASTER | NO_INTX) == NO_INTX
}
