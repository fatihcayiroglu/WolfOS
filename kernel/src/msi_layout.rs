//! Pure PCI MSI capability decoding and xAPIC message encoding.
//!
//! No port or MMIO access happens here: callers pass a snapshot of a
//! function's 256-byte legacy configuration header and receive offsets and
//! values to program. Host tests run with `rustc --test`.

pub const PCI_STATUS: usize = 0x06;
pub const PCI_STATUS_CAPABILITIES: u16 = 1 << 4;
pub const PCI_CAPABILITIES_POINTER: usize = 0x34;
pub const PCI_COMMAND_INTX_DISABLE: u16 = 1 << 10;
pub const CAP_ID_MSI: u8 = 0x05;
/// The capability list may hold at most this many entries in 256 bytes
/// (each is at least 4 bytes and lies at 0x40 or above); more means a loop.
const MAX_CAPABILITIES: usize = 48;

const CONTROL_ENABLE: u16 = 1 << 0;
const CONTROL_MULTIPLE_CAPABLE_SHIFT: u16 = 1;
const CONTROL_MULTIPLE_ENABLE_MASK: u16 = 0b111 << 4;
const CONTROL_64BIT: u16 = 1 << 7;
const CONTROL_PER_VECTOR_MASK: u16 = 1 << 8;

/// xAPIC message address window and fields (Intel SDM 10.11.1).
pub const MSI_ADDRESS_BASE: u32 = 0xfee0_0000;
const MSI_DESTINATION_SHIFT: u32 = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MsiError {
    NoCapabilityList,
    BadCapabilityPointer,
    CapabilityLoop,
    NoMsiCapability,
    InvalidVector,
    InvalidDestination,
}

impl MsiError {
    pub const fn reason(self) -> &'static str {
        match self {
            Self::NoCapabilityList => "no_capability_list",
            Self::BadCapabilityPointer => "bad_capability_pointer",
            Self::CapabilityLoop => "capability_loop",
            Self::NoMsiCapability => "no_msi_capability",
            Self::InvalidVector => "invalid_vector",
            Self::InvalidDestination => "invalid_destination",
        }
    }
}

/// Where one function's MSI capability registers live and what it supports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MsiCapability {
    pub offset: u8,
    pub control: u16,
}

impl MsiCapability {
    pub const fn control_offset(&self) -> u8 {
        self.offset + 2
    }
    pub const fn address_low_offset(&self) -> u8 {
        self.offset + 4
    }
    /// Present only for 64-bit capable functions.
    pub const fn address_high_offset(&self) -> Option<u8> {
        if self.is_64bit() {
            Some(self.offset + 8)
        } else {
            None
        }
    }
    pub const fn data_offset(&self) -> u8 {
        if self.is_64bit() {
            self.offset + 0x0c
        } else {
            self.offset + 0x08
        }
    }
    pub const fn is_64bit(&self) -> bool {
        self.control & CONTROL_64BIT != 0
    }
    pub const fn per_vector_masking(&self) -> bool {
        self.control & CONTROL_PER_VECTOR_MASK != 0
    }
    pub const fn enabled(&self) -> bool {
        self.control & CONTROL_ENABLE != 0
    }
    /// log2 of the number of vectors the function requests.
    pub const fn multiple_capable(&self) -> u16 {
        (self.control >> CONTROL_MULTIPLE_CAPABLE_SHIFT) & 0b111
    }
    /// Control value enabling exactly one vector, other bits preserved.
    pub const fn single_vector_enable(&self) -> u16 {
        (self.control & !CONTROL_MULTIPLE_ENABLE_MASK) | CONTROL_ENABLE
    }
    /// Control value with MSI disabled and one vector, other bits preserved.
    pub const fn disabled(&self) -> u16 {
        self.control & !(CONTROL_MULTIPLE_ENABLE_MASK | CONTROL_ENABLE)
    }
}

fn read_u16(config: &[u8; 256], offset: usize) -> u16 {
    u16::from_le_bytes([config[offset], config[offset + 1]])
}

/// Walk the standard capability list of a 256-byte header to the MSI entry.
pub fn find_msi(config: &[u8; 256]) -> Result<MsiCapability, MsiError> {
    if read_u16(config, PCI_STATUS) & PCI_STATUS_CAPABILITIES == 0 {
        return Err(MsiError::NoCapabilityList);
    }
    let mut pointer = config[PCI_CAPABILITIES_POINTER] & 0xfc;
    for _ in 0..MAX_CAPABILITIES {
        if pointer == 0 {
            return Err(MsiError::NoMsiCapability);
        }
        // Capabilities live after the 64-byte header and need at least their
        // 4-byte header in range; the MSI body span is checked below.
        if pointer < 0x40 || usize::from(pointer) + 4 > config.len() {
            return Err(MsiError::BadCapabilityPointer);
        }
        let at = usize::from(pointer);
        if config[at] == CAP_ID_MSI {
            let control = read_u16(config, at + 2);
            let span = if control & CONTROL_64BIT != 0 {
                0x0e
            } else {
                0x0a
            };
            if at + span > config.len() {
                return Err(MsiError::BadCapabilityPointer);
            }
            return Ok(MsiCapability {
                offset: pointer,
                control,
            });
        }
        pointer = config[at + 1] & 0xfc;
    }
    Err(MsiError::CapabilityLoop)
}

/// Encode a fixed, edge-triggered message to one xAPIC in physical
/// destination mode: (address low, address high, data).
pub fn xapic_message(vector: u8, destination_apic_id: u32) -> Result<(u32, u32, u16), MsiError> {
    if !(0x20..=0xfe).contains(&vector) {
        return Err(MsiError::InvalidVector);
    }
    // 0xff is broadcast in physical mode; only 0..=0xfe names one CPU.
    if destination_apic_id > 0xfe {
        return Err(MsiError::InvalidDestination);
    }
    Ok((
        MSI_ADDRESS_BASE | (destination_apic_id << MSI_DESTINATION_SHIFT),
        0,
        u16::from(vector),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header shaped like QEMU's EDU device: status advertises a list,
    /// pointer 0x40 -> MSI with 64-bit addressing and one vector.
    fn edu_header() -> [u8; 256] {
        let mut config = [0u8; 256];
        config[0..4].copy_from_slice(&[0x34, 0x12, 0xe8, 0x11]);
        config[PCI_STATUS] = 0x10;
        config[PCI_CAPABILITIES_POINTER] = 0x40;
        config[0x40] = CAP_ID_MSI;
        config[0x41] = 0x00;
        config[0x42..0x44].copy_from_slice(&0x0080u16.to_le_bytes());
        config
    }

    #[test]
    fn finds_edu_msi_capability_and_register_layout() {
        let cap = find_msi(&edu_header()).unwrap();
        assert_eq!(cap.offset, 0x40);
        assert!(cap.is_64bit() && !cap.per_vector_masking() && !cap.enabled());
        assert_eq!(cap.multiple_capable(), 0);
        assert_eq!(cap.control_offset(), 0x42);
        assert_eq!(cap.address_low_offset(), 0x44);
        assert_eq!(cap.address_high_offset(), Some(0x48));
        assert_eq!(cap.data_offset(), 0x4c);
        assert_eq!(cap.single_vector_enable(), 0x0081);
        assert_eq!(cap.disabled(), 0x0080);
    }

    #[test]
    fn follows_the_list_past_other_capabilities_and_handles_32bit() {
        let mut config = edu_header();
        config[PCI_CAPABILITIES_POINTER] = 0x50;
        config[0x50] = 0x01; // power management
        config[0x51] = 0x60;
        config[0x60] = CAP_ID_MSI;
        config[0x62..0x64].copy_from_slice(&0x0076u16.to_le_bytes()); // 32-bit, MME=7, MMC=3
        config[0x40] = 0;
        let cap = find_msi(&config).unwrap();
        assert_eq!(cap.offset, 0x60);
        assert!(!cap.is_64bit());
        assert_eq!(cap.address_high_offset(), None);
        assert_eq!(cap.data_offset(), 0x68);
        assert_eq!(cap.multiple_capable(), 3);
        assert_eq!(cap.single_vector_enable(), 0x0007);
        assert_eq!(cap.disabled(), 0x0006);
    }

    #[test]
    fn rejects_malformed_lists() {
        let mut config = edu_header();
        config[PCI_STATUS] = 0;
        assert_eq!(find_msi(&config), Err(MsiError::NoCapabilityList));

        let mut config = edu_header();
        config[PCI_CAPABILITIES_POINTER] = 0x20;
        assert_eq!(find_msi(&config), Err(MsiError::BadCapabilityPointer));

        let mut config = edu_header();
        config[0x40] = 0x09; // vendor specific, next -> itself
        config[0x41] = 0x40;
        assert_eq!(find_msi(&config), Err(MsiError::CapabilityLoop));

        let mut config = edu_header();
        config[0x40] = 0x09;
        assert_eq!(find_msi(&config), Err(MsiError::NoMsiCapability));

        let mut config = edu_header();
        config[PCI_CAPABILITIES_POINTER] = 0xf8; // 64-bit body would run past 256
        config[0xf8] = CAP_ID_MSI;
        config[0xfa] = 0x80;
        assert_eq!(find_msi(&config), Err(MsiError::BadCapabilityPointer));
    }

    #[test]
    fn encodes_physical_fixed_edge_messages() {
        assert_eq!(xapic_message(0x42, 0), Ok((0xfee0_0000, 0, 0x42)));
        assert_eq!(xapic_message(0x42, 3), Ok((0xfee0_3000, 0, 0x42)));
        assert_eq!(xapic_message(0x42, 0xfe), Ok((0xfeef_e000, 0, 0x42)));
        for vector in [0x00, 0x1f, 0xff] {
            assert_eq!(xapic_message(vector, 0), Err(MsiError::InvalidVector));
        }
        for destination in [0xff, 0x100] {
            assert_eq!(
                xapic_message(0x42, destination),
                Err(MsiError::InvalidDestination)
            );
        }
    }
}
