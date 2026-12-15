//! QEMU-only MSI programming for the EDU test device, used by the
//! VT-d (ADR-0124) and AMD-Vi (ADR-0178) MSI smokes. Compiled only
//! with a QEMU IOMMU smoke feature and kept out of `pci.rs`, whose
//! discovery path stays read-only. Never used on physical devices:
//! every call first checks EDU's exact 1234:11e8 identity.

use core::arch::asm;

use crate::pci::PciAddress;

const CONFIG_ADDRESS_PORT: u16 = 0xcf8;
const CONFIG_DATA_PORT: u16 = 0xcfc;
const EDU_IDENTITY: u32 = 0x11e8_1234;
const MSI_CAPABILITY_ID: u32 = 0x05;
const MSI_ENABLE: u16 = 1 << 0;
const MSI_MULTIPLE_ENABLE: u16 = 0x7 << 4;
const MSI_64_BIT: u16 = 1 << 7;
const MSI_PER_VECTOR_MASK: u16 = 1 << 8;

fn select(address: PciAddress, offset: u8) -> u32 {
    0x8000_0000
        | (u32::from(address.bus) << 16)
        | (u32::from(address.device) << 11)
        | (u32::from(address.function) << 8)
        | u32::from(offset & 0xfc)
}

fn read32(address: PciAddress, offset: u8) -> u32 {
    let value: u32;
    // SAFETY: BSP-only, interrupts disabled; mechanism #1 select and
    // data ports.
    unsafe {
        asm!("out dx, eax", in("dx") CONFIG_ADDRESS_PORT, in("eax") select(address, offset),
            options(nomem, nostack, preserves_flags));
        asm!("in eax, dx", in("dx") CONFIG_DATA_PORT, out("eax") value,
            options(nomem, nostack, preserves_flags));
    }
    value
}

/// One aligned 16-bit write: the select port names the dword, the
/// data-port offset (0 or 2) names the half-word.
fn write16(address: PciAddress, offset: u8, value: u16) {
    let port = CONFIG_DATA_PORT + u16::from(offset & 2);
    // SAFETY: as in `read32`; callers only name EDU MSI fields.
    unsafe {
        asm!("out dx, eax", in("dx") CONFIG_ADDRESS_PORT, in("eax") select(address, offset),
            options(nomem, nostack, preserves_flags));
        asm!("out dx, ax", in("dx") port, in("ax") value,
            options(nomem, nostack, preserves_flags));
    }
}

fn write32(address: PciAddress, offset: u8, value: u32) {
    // SAFETY: as in `write16`.
    unsafe {
        asm!("out dx, eax", in("dx") CONFIG_ADDRESS_PORT, in("eax") select(address, offset),
            options(nomem, nostack, preserves_flags));
        asm!("out dx, eax", in("dx") CONFIG_DATA_PORT, in("eax") value,
            options(nomem, nostack, preserves_flags));
    }
}

fn is_edu(address: PciAddress) -> bool {
    read32(address, 0x00) == EDU_IDENTITY
}

/// MSI capability of QEMU's EDU (`msi_init(pdev, 0, 1, true, false)`
/// in edu.c): one vector, 64-bit address, no per-vector masking.
/// Returns the capability offset only while MSI is disabled with zero
/// multiple-message enable.
pub(crate) fn capability(address: PciAddress) -> Result<u8, &'static str> {
    if !is_edu(address) {
        return Err("EDU identity changed");
    }
    if (read32(address, 0x04) >> 16) & (1 << 4) == 0 {
        return Err("EDU has no capability list");
    }
    let mut pointer = (read32(address, 0x34) & 0xfc) as u8;
    for _ in 0..48 {
        if pointer < 0x40 {
            break;
        }
        let header = read32(address, pointer);
        if header & 0xff == MSI_CAPABILITY_ID {
            let control = (header >> 16) as u16;
            if control & MSI_64_BIT == 0 || control & MSI_PER_VECTOR_MASK != 0 {
                return Err("EDU MSI is not 64-bit without masking");
            }
            if control & (MSI_ENABLE | MSI_MULTIPLE_ENABLE) != 0 {
                return Err("EDU MSI was already enabled");
            }
            return Ok(pointer);
        }
        pointer = ((header >> 8) & 0xfc) as u8;
    }
    Err("EDU MSI capability not found")
}

/// Program and enable EDU MSI at `cap` (enable bit written last), or
/// disable it (enable bit cleared first) and zero the message. Every
/// written field is read back.
pub(crate) fn set(address: PciAddress, cap: u8, enable: bool, message_address: u32, data: u16) -> bool {
    if !is_edu(address) || !(0x40..=0xf0).contains(&cap) {
        return false;
    }
    let control = (read32(address, cap) >> 16) as u16;
    let (message_address, data) = if enable { (message_address, data) } else { (0, 0) };
    if !enable {
        write16(address, cap + 2, control & !MSI_ENABLE);
    }
    write32(address, cap + 4, message_address);
    write32(address, cap + 8, 0);
    write16(address, cap + 12, data);
    if enable {
        write16(address, cap + 2, control | MSI_ENABLE);
    }
    let observed = (read32(address, cap) >> 16) as u16;
    read32(address, cap + 4) == message_address
        && read32(address, cap + 8) == 0
        && read32(address, cap + 12) as u16 == data
        && observed & MSI_ENABLE == u16::from(enable)
        && observed & MSI_MULTIPLE_ENABLE == 0
}
