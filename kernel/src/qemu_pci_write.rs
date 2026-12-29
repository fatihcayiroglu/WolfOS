//! QEMU-only configuration-space writes for the interrupt proof flavors
//! (EDU MSI, e1000e MSI-X), the NVMe and xHCI driver proofs and the S3
//! resume proof, which puts back what a machine reset cleared. Kept out of `pci.rs`, whose discovery path stays
//! read-only. Only the BSP with interrupts disabled may call these, and only
//! on the single QEMU test function the proof located. Never used on
//! physical devices.

use crate::pci::PciAddress;
use core::arch::asm;

const CONFIG_ADDRESS: u16 = 0xCF8;
const CONFIG_DATA: u16 = 0xCFC;

fn function_select(address: PciAddress, offset: u8) -> u32 {
    0x8000_0000
        | (u32::from(address.bus) << 16)
        | (u32::from(address.device) << 11)
        | (u32::from(address.function) << 8)
        | (u32::from(offset) & 0xfc)
}

/// QEMU-only MSI proof: write one aligned dword. Never used on
/// COMMAND/STATUS, whose upper half holds write-one-to-clear bits.
#[cfg(any(feature = "edu-msi-smoke", feature = "vtd-ir-smoke", feature = "acpi-s3-smoke", protected_desktop))]
pub(crate) fn config_write_u32(address: PciAddress, offset: u8, value: u32) {
    let select = function_select(address, offset);
    // SAFETY: the BSP with interrupts disabled owns CF8/CFC while a
    // QEMU-only proof flavor runs.
    unsafe {
        asm!("out dx, eax", in("dx") CONFIG_ADDRESS, in("eax") select,
            options(nomem, nostack, preserves_flags));
        asm!("out dx, eax", in("dx") CONFIG_DATA, in("eax") value,
            options(nomem, nostack, preserves_flags));
    }
}

/// QEMU-only interrupt proofs: write one aligned word (COMMAND, an MSI or
/// MSI-X control word, MSI data) without touching the other half of its
/// dword.
pub(crate) fn config_write_u16(address: PciAddress, offset: u8, value: u16) {
    let select = function_select(address, offset);
    let port = CONFIG_DATA + u16::from(offset & 2);
    // SAFETY: as for `config_write_u32`; the access covers only that word.
    unsafe {
        asm!("out dx, eax", in("dx") CONFIG_ADDRESS, in("eax") select,
            options(nomem, nostack, preserves_flags));
        asm!("out dx, ax", in("dx") port, in("ax") value,
            options(nomem, nostack, preserves_flags));
    }
}
