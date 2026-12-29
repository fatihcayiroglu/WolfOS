//! The x86 message-signalled interrupt address window and the two address
//! formats WolfOS writes into it. One source for every MSI, MSI-X, HPET FSB
//! and VT-d remapped message, so the field positions cannot drift apart.
//!
//! Compatibility format (Intel SDM Vol. 3, 10.11.1): 0xFEE in bits 31:20,
//! the physical destination APIC ID in 19:12, redirection hint and
//! destination mode clear (fixed, physical); data carries the vector with
//! fixed delivery and edge trigger.
//!
//! Remappable format (Intel VT-d 5.1.5.2, QEMU 8.2.2 `VTD_IR_MSIAddress`):
//! 0xFEE in 31:20, handle[14:0] in 19:5, interrupt format 1 in bit 4,
//! sub-handle valid in bit 3, handle[15] in bit 2. With SHV set the data
//! word is a sub-handle added to the handle; WolfOS keeps it 0.
//!
//! Pure and dependency-free: modules that are also compiled alone for host
//! tests include it with `#[path]`.

/// Base of the interrupt address window.
pub const MSI_ADDRESS_BASE: u32 = 0xfee0_0000;
/// Bits that must equal [`MSI_ADDRESS_BASE`] for an address to be an
/// interrupt message at all.
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const MSI_WINDOW_MASK: u32 = 0xfff0_0000;

#[cfg(any(
    test,
    feature = "edu-msi-smoke",
    feature = "hpet-ap-timer-smoke",
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "qemu-amdvi-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
))]
const DESTINATION_SHIFT: u32 = 12;
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "vtd-ir-smoke", protected_desktop))]
const INTERRUPT_FORMAT_REMAPPABLE: u32 = 1 << 4;
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "vtd-ir-smoke", protected_desktop))]
const SUBHANDLE_VALID: u32 = 1 << 3;

/// Why a fixed physical message was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(
    test,
    feature = "edu-msi-smoke",
    feature = "hpet-ap-timer-smoke",
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "qemu-amdvi-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
))]
pub enum MessageError {
    /// Vectors 0..=0x1f are exceptions and 0xff is spurious.
    InvalidVector,
    /// 0xff is broadcast in physical mode; only 0..=0xfe names one CPU.
    InvalidDestination,
}

/// A fixed, edge, physical-destination message to one xAPIC ID:
/// (address, vector).
#[cfg(any(
    test,
    feature = "edu-msi-smoke",
    feature = "hpet-ap-timer-smoke",
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "qemu-amdvi-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
))]
pub const fn fixed_physical(vector: u8, destination_apic_id: u32) -> Result<(u32, u8), MessageError> {
    if vector < 0x20 || vector > 0xfe {
        return Err(MessageError::InvalidVector);
    }
    if destination_apic_id > 0xfe {
        return Err(MessageError::InvalidDestination);
    }
    Ok((MSI_ADDRESS_BASE | destination_apic_id << DESTINATION_SHIFT, vector))
}

/// Remappable-format address naming interrupt remapping table entry
/// `handle`, with the sub-handle-valid bit set (send data 0).
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "vtd-ir-smoke", protected_desktop))]
pub const fn remappable(handle: u16) -> u32 {
    let handle = handle as u32;
    MSI_ADDRESS_BASE
        | (handle & 0x7fff) << 5
        | INTERRUPT_FORMAT_REMAPPABLE
        | SUBHANDLE_VALID
        | (handle >> 15) << 2
}

/// The handle a remappable-format address names; `None` for a
/// compatibility-format address or one outside the window.
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const fn remappable_handle(address: u32) -> Option<u16> {
    if address & MSI_WINDOW_MASK != MSI_ADDRESS_BASE || address & INTERRUPT_FORMAT_REMAPPABLE == 0 {
        return None;
    }
    Some(((address >> 5) & 0x7fff) as u16 | (((address >> 2) & 1) as u16) << 15)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_physical_names_one_cpu_and_a_real_vector() {
        assert_eq!(fixed_physical(0x42, 0), Ok((0xfee0_0000, 0x42)));
        assert_eq!(fixed_physical(0x61, 1), Ok((0xfee0_1000, 0x61)));
        assert_eq!(fixed_physical(0x61, 0xfe), Ok((0xfeef_e000, 0x61)));
        assert_eq!(fixed_physical(0x20, 0), Ok((0xfee0_0000, 0x20)));
        assert_eq!(fixed_physical(0xfe, 0), Ok((0xfee0_0000, 0xfe)));
        assert_eq!(fixed_physical(0x61, 0xff), Err(MessageError::InvalidDestination));
        assert_eq!(fixed_physical(0x61, u32::MAX), Err(MessageError::InvalidDestination));
        assert_eq!(fixed_physical(0x1f, 1), Err(MessageError::InvalidVector));
        assert_eq!(fixed_physical(0xff, 1), Err(MessageError::InvalidVector));
    }

    #[test]
    fn fixed_physical_addresses_are_never_remappable() {
        for vector in 0x20..=0xfe_u8 {
            for apic in [0, 1, 0x7f, 0xfe] {
                let (address, _) = fixed_physical(vector, apic).unwrap();
                assert_eq!(address & MSI_WINDOW_MASK, MSI_ADDRESS_BASE);
                assert_eq!(remappable_handle(address), None);
            }
        }
    }

    #[test]
    fn remappable_addresses_round_trip_every_handle() {
        assert_eq!(remappable(0), 0xfee0_0018);
        assert_eq!(remappable(1), 0xfee0_0038);
        assert_eq!(remappable(256), 0xfee0_2018);
        assert_eq!(remappable(0x8000), 0xfee0_001c);
        for handle in 0..=u16::MAX {
            assert_eq!(remappable_handle(remappable(handle)), Some(handle));
        }
        assert_eq!(remappable_handle(0xfed0_0018), None);
        assert_eq!(remappable_handle(0xfee0_0000), None);
    }
}
