//! I/O APIC redirection-entry encodings for AMD-Vi (ADR-0188) and
//! VT-d (ADR-0190) interrupt remapping. Pure functions only: nothing here touches a
//! register. A producer that writes these values must read each one
//! back.
//!
//! Every field is used only where two independent implementations
//! agree, read from the project reference set (`wolfos/refs`, SHA-256
//! sums recorded there):
//!
//! - QEMU v8.2.2, the emulator CI runs: `hw/intc/ioapic_internal.h`
//!   (`IOAPIC_IOREGSEL`, `IOAPIC_IOWIN`, `IOAPIC_REG_VER`,
//!   `IOAPIC_REG_REDTBL_BASE`, `IOAPIC_VER_ENTRIES_SHIFT`,
//!   `IOAPIC_LVT_*`, `IOAPIC_RO_BITS`) and `hw/intc/ioapic.c`
//!   (`ioapic_entry_parse`, `ioapic_service`, `ioapic_set_irq`,
//!   `ioapic_mem_read`, `ioapic_mem_write`);
//! - Linux v6.12, a production kernel:
//!   `arch/x86/include/asm/io_apic.h` (`struct IO_APIC_route_entry`)
//!   and `arch/x86/kernel/apic/io_apic.c` (`struct io_apic`,
//!   `__ioapic_read_entry`, `ioapic_setup_msg_from_msi`), with
//!   `drivers/iommu/amd/iommu.c` (`irq_remapping_alloc` gives an I/O
//!   APIC pin the IRTE index of the pin, `fill_msi_msg` sets the MSI
//!   data to the index and the address to the base);
//! - the MPS INTI flags of a MADT interrupt source override: Linux
//!   v6.12 `include/acpi/actbl2.h` (`ACPI_MADT_POLARITY_*`,
//!   `ACPI_MADT_TRIGGER_*`).
//!
//! The AMD-Vi format: Linux composes the I/O APIC's MSI as data =
//! IRTE index, address = 0xfee00000, and copies data bits 7:0 into the
//! entry's vector field and data bits 10:8 into its delivery mode, with
//! destination mode, IR format and IR index all zero
//! (`ioapic_setup_msg_from_msi`, "AMD/IR: 8bit IRTE index"). QEMU's
//! I/O APIC turns the entry back into MSI data = vector | delivery
//! mode << 8 | trigger << 15 (`ioapic_entry_parse`), and AMD-Vi
//! selects the IRTE at data bits 10:0 for fixed or arbitrated
//! delivery (`__amdvi_int_remap_msi`). So the entry's vector field is
//! the IRTE index, not the vector the CPU receives. WolfOS uses only
//! indices below 256, so the delivery mode stays fixed (0).

/// Register select and data window offsets in the I/O APIC page
/// (QEMU `IOAPIC_IOREGSEL` 0x00 / `IOAPIC_IOWIN` 0x10; Linux
/// `struct io_apic`: `index` at 0x00, `data` after three unused words).
/// These three are for the kernel's own register access, which the host
/// checks do not build.
#[cfg(not(test))]
pub const IOAPIC_IOREGSEL: usize = 0x00;
#[cfg(not(test))]
pub const IOAPIC_IOWIN: usize = 0x10;
/// Version register index (QEMU `IOAPIC_REG_VER`; Linux `reg_01`).
#[cfg(not(test))]
pub const IOAPIC_REG_VERSION: u32 = 0x01;
#[path = "ioapic_register_geometry.rs"]
mod register_geometry;
pub use self::register_geometry::{
    IOAPIC_REG_REDIRECTION_BASE, ioapic_redirection_entries,
};
use self::register_geometry::IOAPIC_MAX_REDIRECTION_ENTRIES;
#[path = "ioapic_inti_flags.rs"]
mod inti_flags;

/// Entry bits (QEMU `IOAPIC_LVT_*_SHIFT`; Linux
/// `struct IO_APIC_route_entry`): vector 7:0, delivery mode 10:8,
/// logical destination 11, delivery status 12, active low 13,
/// remote IRR 14, level 15, masked 16, destination 63:56.
pub const IOAPIC_RTE_VECTOR_MASK: u64 = 0xff;
pub const IOAPIC_RTE_DELIVERY_MODE_MASK: u64 = 0x7 << 8;
// Never set; the tests use it to show a logical entry is not decoded.
#[cfg(test)]
pub const IOAPIC_RTE_DEST_LOGICAL: u64 = 1 << 11;
pub const IOAPIC_RTE_DELIVERY_STATUS: u64 = 1 << 12;
pub const IOAPIC_RTE_ACTIVE_LOW: u64 = 1 << 13;
pub const IOAPIC_RTE_REMOTE_IRR: u64 = 1 << 14;
pub const IOAPIC_RTE_LEVEL: u64 = 1 << 15;
pub const IOAPIC_RTE_MASKED: u64 = 1 << 16;
/// Bits the I/O APIC owns: a write leaves them as they were (QEMU
/// `IOAPIC_RO_BITS`; Linux `delivery_status`, `irr`).
pub const IOAPIC_RTE_READ_ONLY: u64 = IOAPIC_RTE_DELIVERY_STATUS | IOAPIC_RTE_REMOTE_IRR;
/// IRTE indices an entry can name with fixed delivery.
#[cfg(any(test, feature = "qemu-amdvi-smoke"))]
pub const IOAPIC_RTE_INDEX_LIMIT: u32 = 256;

/// The (low, high) register indices of `pin`'s redirection entry.
/// Refuse an out-of-range pin or a reported table too large for IOREGSEL.
pub const fn ioapic_rte_registers(pin: u32, entries: u32) -> Option<(u32, u32)> {
    if pin >= entries || entries > IOAPIC_MAX_REDIRECTION_ENTRIES as u32 {
        return None;
    }
    let low = IOAPIC_REG_REDIRECTION_BASE + 2 * pin;
    Some((low, low + 1))
}

/// Why an encoding was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IoApicRteError {
    /// The index needs delivery-mode bits (256 or above). Only the AMD-Vi
    /// remapped encoder can refuse an index.
    #[cfg(any(test, feature = "qemu-amdvi-smoke"))]
    InvalidIndex,
    /// The MPS INTI flags use a reserved value or reserved bits.
    InvalidFlags,
}

/// Polarity and trigger of an ISA interrupt from its MPS INTI flags as
/// `(active_low, level)`: bits 1:0 polarity (0 conforms to the bus,
/// 1 active high, 3 active low), bits 3:2 trigger (0 conforms, 1 edge,
/// 3 level), ACPI `ACPI_MADT_POLARITY_*` / `ACPI_MADT_TRIGGER_*`. An
/// ISA interrupt that conforms is active high and edge. The reserved
/// value 2 in either field and any bit above 3 are refused.
pub const fn isa_inti(flags: u16) -> Result<(bool, bool), IoApicRteError> {
    match inti_flags::decode(flags) {
        Ok((polarity, trigger)) => Ok((
            matches!(polarity, inti_flags::Polarity::Low),
            matches!(trigger, inti_flags::Trigger::Level),
        )),
        Err(_) => Err(IoApicRteError::InvalidFlags),
    }
}

/// The entry that sends `pin`'s interrupt through AMD-Vi IRTE `index`
/// of the I/O APIC's requester id: vector field = index, fixed
/// delivery, physical destination 0, no IR format, the given polarity,
/// trigger and mask (Linux `ioapic_setup_msg_from_msi` from
/// `fill_msi_msg`).
#[cfg(any(test, feature = "qemu-amdvi-smoke"))]
pub const fn amdvi_remapped_rte(
    index: u32,
    active_low: bool,
    level: bool,
    masked: bool,
) -> Result<u64, IoApicRteError> {
    if index >= IOAPIC_RTE_INDEX_LIMIT {
        return Err(IoApicRteError::InvalidIndex);
    }
    let mut entry = index as u64;
    if active_low {
        entry |= IOAPIC_RTE_ACTIVE_LOW;
    }
    if level {
        entry |= IOAPIC_RTE_LEVEL;
    }
    if masked {
        entry |= IOAPIC_RTE_MASKED;
    }
    Ok(entry)
}

/// The MSI data QEMU 8.2.2's I/O APIC sends for `entry`
/// (`ioapic_entry_parse`: vector | delivery mode << 8 | trigger << 15)
/// and the IRTE index AMD-Vi selects from it (data bits 10:0,
/// `__amdvi_int_remap_msi`), for an entry in the AMD-Vi format only:
/// `None` unless the read-write bits are exactly an
/// [`amdvi_remapped_rte`] value. The read-only bits are ignored.
#[cfg(any(test, feature = "qemu-amdvi-smoke"))]
pub const fn amdvi_remapped_rte_index(entry: u64) -> Option<u32> {
    let index = (entry & IOAPIC_RTE_VECTOR_MASK) as u32;
    let rw = entry & !IOAPIC_RTE_READ_ONLY;
    let expected = match amdvi_remapped_rte(
        index,
        rw & IOAPIC_RTE_ACTIVE_LOW != 0,
        rw & IOAPIC_RTE_LEVEL != 0,
        rw & IOAPIC_RTE_MASKED != 0,
    ) {
        Ok(expected) => expected,
        Err(_) => return None,
    };
    if rw != expected {
        return None;
    }
    let data = (entry & IOAPIC_RTE_VECTOR_MASK) | (entry & IOAPIC_RTE_DELIVERY_MODE_MASK);
    Some((data & 0x7ff) as u32)
}

/// The VT-d remappable entry (ADR-0190) for IRTE `index`: IR format
/// (bit 48) set, index bits 14:0 in bits 63:49 and index bit 15 in bit
/// 11, fixed delivery (0), and `subhandle` in the vector field (Linux
/// v6.12 `struct IO_APIC_route_entry` IR view and
/// `ioapic_setup_msg_from_msi`: "DMAR/IR: 8bit subhandle (ioapic.pin)",
/// "Delivery mode (for DMAR/IR all 0)", "DMAR/IR index bit 15",
/// "DMAR/IR: 1"). QEMU v8.2.2 `ioapic_entry_parse` sends entry bits
/// 63:48 as MSI address bits 19:4 and bit 11 as address bit 2, and the
/// vector, delivery mode and trigger as data. The I/O APIC never sets
/// address bit 3 (SHV), so `vtd_interrupt_remap_msi` selects the IRTE
/// at index_h << 15 | index_l and does not add the subhandle; it only
/// traces a vector that differs from the IRTE's. The CPU receives the
/// IRTE's vector.
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub const fn vtd_remapped_rte(index: u16, subhandle: u8, active_low: bool, level: bool, masked: bool) -> u64 {
    let mut entry = subhandle as u64
        | VTD_RTE_IR_FORMAT
        | (((index & 0x7fff) as u64) << VTD_RTE_INDEX_LOW_SHIFT);
    if index & 0x8000 != 0 {
        entry |= VTD_RTE_INDEX_15;
    }
    if active_low {
        entry |= IOAPIC_RTE_ACTIVE_LOW;
    }
    if level {
        entry |= IOAPIC_RTE_LEVEL;
    }
    if masked {
        entry |= IOAPIC_RTE_MASKED;
    }
    entry
}

/// IR format bit and index fields of a VT-d remappable entry.
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
const VTD_RTE_IR_FORMAT: u64 = 1 << 48;
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
const VTD_RTE_INDEX_LOW_SHIFT: u32 = 49;
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
const VTD_RTE_INDEX_15: u64 = 1 << 11;

/// The IRTE index QEMU 8.2.2's VT-d unit selects for `entry`, for an
/// entry in the VT-d remappable format only: `None` unless the
/// read-write bits are exactly a [`vtd_remapped_rte`] value. The
/// read-only bits are ignored.
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub const fn vtd_remapped_rte_index(entry: u64) -> Option<u16> {
    let rw = entry & !IOAPIC_RTE_READ_ONLY;
    let index = ((rw >> VTD_RTE_INDEX_LOW_SHIFT) & 0x7fff) as u16
        | if rw & VTD_RTE_INDEX_15 != 0 { 0x8000 } else { 0 };
    let expected = vtd_remapped_rte(
        index,
        (rw & IOAPIC_RTE_VECTOR_MASK) as u8,
        rw & IOAPIC_RTE_ACTIVE_LOW != 0,
        rw & IOAPIC_RTE_LEVEL != 0,
        rw & IOAPIC_RTE_MASKED != 0,
    );
    if rw != expected {
        return None;
    }
    // QEMU: address bits 19:4 = entry bits 63:48, bit 2 = entry bit
    // 11; index_l = address bits 19:5, index_h = address bit 2.
    let address = ((entry >> 48) & 0xffff) << 4 | ((entry >> 11) & 1) << 2;
    Some((((address >> 2) & 1) << 15 | (address >> 5) & 0x7fff) as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_and_entries_follow_the_version_register() {
        // QEMU: 24 pins, version 0x20 or 0x11, entries field 23.
        assert_eq!(ioapic_redirection_entries(0x0017_0020), 24);
        assert_eq!(ioapic_redirection_entries(0x0017_0011), 24);
        assert_eq!(ioapic_redirection_entries(0xff00_0000 | 0x0017_0011), 24);
        assert_eq!(ioapic_redirection_entries(0x00ff_0000), 256);
        assert_eq!(ioapic_redirection_entries(0), 1);
        assert_eq!(ioapic_rte_registers(0, 24), Some((0x10, 0x11)));
        assert_eq!(ioapic_rte_registers(4, 24), Some((0x18, 0x19)));
        assert_eq!(ioapic_rte_registers(23, 24), Some((0x3e, 0x3f)));
        assert_eq!(ioapic_rte_registers(24, 24), None);
        assert_eq!(ioapic_rte_registers(0, 0), None);
        assert_eq!(ioapic_rte_registers(119, 120), Some((0xfe, 0xff)));
        assert_eq!(ioapic_rte_registers(120, 120), None);
        assert_eq!(ioapic_rte_registers(0, 121), None);
        assert_eq!(ioapic_rte_registers(120, 121), None);
        assert_eq!(ioapic_rte_registers(255, 256), None);
        assert_eq!(ioapic_rte_registers(0, 257), None);
    }

    #[test]
    fn every_reported_entry_count_respects_the_eight_bit_selector() {
        // Independently derive the expected indices from the register
        // layout, not the shared limit being tested.
        for entries in 0u32..=256 {
            for pin in 0u32..=256 {
                let low = 0x10 + 2 * pin;
                let expected = if entries <= 120 && pin < entries {
                    Some((low, low + 1))
                } else {
                    None
                };
                let actual = ioapic_rte_registers(pin, entries);
                assert_eq!(actual, expected, "entries={entries} pin={pin}");
                if let Some((lo, hi)) = actual {
                    assert!(lo >= 0x10 && hi <= 0xff);
                }
            }
        }
        assert_eq!(ioapic_rte_registers(u32::MAX, u32::MAX), None);
        assert_eq!(ioapic_rte_registers(0, u32::MAX), None);
    }

    #[test]
    fn isa_flags_conform_to_active_high_edge_and_refuse_reserved_values() {
        assert_eq!(isa_inti(0), Ok((false, false)));
        assert_eq!(isa_inti(0x5), Ok((false, false)));
        assert_eq!(isa_inti(0xd), Ok((false, true)));
        assert_eq!(isa_inti(0x3), Ok((true, false)));
        assert_eq!(isa_inti(0xf), Ok((true, true)));
        assert_eq!(isa_inti(0x1), Ok((false, false)));
        assert_eq!(isa_inti(0x4), Ok((false, false)));
        assert_eq!(isa_inti(0xc), Ok((false, true)));
        for reserved in [0x2, 0x8, 0xa, 0x6, 0xe, 0x10, 0x8000] {
            assert_eq!(isa_inti(reserved), Err(IoApicRteError::InvalidFlags), "{reserved:#x}");
        }
    }

    #[test]
    fn isa_inti_exhaustively_accepts_only_the_nine_defined_encodings() {
        // Independent whitelist rather than deriving expected values from
        // the shared decoder. Bus-conforming ISA fields are high/edge.
        for flags in 0..=u16::MAX {
            let expected = match flags {
                0 | 1 | 4 | 5 => Ok((false, false)),
                3 | 7 => Ok((true, false)),
                12 | 13 => Ok((false, true)),
                15 => Ok((true, true)),
                _ => Err(IoApicRteError::InvalidFlags),
            };
            assert_eq!(isa_inti(flags), expected, "flags={flags:#06x}");
        }
    }

    #[test]
    fn vtd_entry_carries_the_index_in_the_ir_fields_and_the_pin_as_vector() {
        // Index 0x2a, subhandle (pin) 4, edge, active high: IR format
        // bit 48, index << 49, vector 4, delivery 0.
        assert_eq!(vtd_remapped_rte(0x2a, 4, false, false, false), 0x0055_0000_0000_0004);
        assert_eq!(vtd_remapped_rte(0x2a, 4, false, false, true), 0x0055_0000_0001_0004);
        assert_eq!(vtd_remapped_rte(0, 0, false, false, false), 1 << 48);
        assert_eq!(vtd_remapped_rte(0x7fff, 0, false, false, false), 0xffff_0000_0000_0000);
        assert_eq!(vtd_remapped_rte(0x8000, 0, false, false, false), (1 << 48) | (1 << 11));
        assert_eq!(vtd_remapped_rte(0xffff, 0xff, true, true, true), 0xffff_0000_0001_a8ff);
        for (index, pin, low, level, masked) in
            [(0x2a, 4, false, false, false), (0, 0, true, false, true), (0x8001, 23, false, true, false), (0xffff, 0xff, true, true, true)]
        {
            let entry = vtd_remapped_rte(index, pin, low, level, masked);
            assert_eq!(vtd_remapped_rte_index(entry), Some(index), "{entry:#x}");
            assert_eq!(vtd_remapped_rte_index(entry | IOAPIC_RTE_READ_ONLY), Some(index));
            // Not the AMD-Vi format, and the AMD-Vi entry is not this one.
            assert_eq!(amdvi_remapped_rte_index(entry), None);
        }
        assert_eq!(vtd_remapped_rte_index(amdvi_remapped_rte(4, false, false, false).unwrap()), None);
        // A delivery mode, a reserved bit or a missing IR format bit is
        // not decoded.
        let base = vtd_remapped_rte(0x2a, 4, false, false, false);
        for extra in [1 << 8, 1 << 9, 1 << 10, 1 << 17, 1 << 31, 1 << 32, 1 << 47] {
            assert_eq!(vtd_remapped_rte_index(base | extra), None, "{extra:#x}");
        }
        assert_eq!(vtd_remapped_rte_index(base & !(1 << 48)), None);
    }

    #[test]
    fn remapped_entry_names_the_irte_index_in_the_vector_field_only() {
        assert_eq!(amdvi_remapped_rte(4, false, false, false), Ok(0x4));
        assert_eq!(amdvi_remapped_rte(4, false, false, true), Ok(0x1_0004));
        assert_eq!(amdvi_remapped_rte(9, false, true, false), Ok(0x8009));
        assert_eq!(amdvi_remapped_rte(0xff, true, true, true), Ok(0x1_a0ff));
        assert_eq!(amdvi_remapped_rte(0, false, false, false), Ok(0));
        assert_eq!(amdvi_remapped_rte(256, false, false, false), Err(IoApicRteError::InvalidIndex));
        assert_eq!(amdvi_remapped_rte(0x7ff, false, false, false), Err(IoApicRteError::InvalidIndex));
        // QEMU's MSI data for the entry selects the same index, the
        // trigger bit (data bit 15) is outside the index field.
        for (index, low, level, masked) in [(4, false, false, false), (9, false, true, true), (0xff, true, true, false)] {
            let entry = amdvi_remapped_rte(index, low, level, masked).unwrap();
            assert_eq!(amdvi_remapped_rte_index(entry), Some(index));
            // The read-only bits the I/O APIC sets do not change it.
            assert_eq!(amdvi_remapped_rte_index(entry | IOAPIC_RTE_READ_ONLY), Some(index));
        }
        // Anything outside the AMD-Vi format is not decoded: a delivery
        // mode, a logical destination, a destination or IR index.
        for extra in [1 << 8, 1 << 10, IOAPIC_RTE_DEST_LOGICAL, 1 << 48, 1 << 56, 1 << 17, 1 << 47] {
            assert_eq!(amdvi_remapped_rte_index(0x4 | extra), None, "{extra:#x}");
        }
    }
}
