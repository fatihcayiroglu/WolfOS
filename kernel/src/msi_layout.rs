//! Pure PCI MSI and MSI-X capability decoding and xAPIC message encoding.
//!
//! No port or MMIO access happens here: callers pass a snapshot of a
//! function's 256-byte legacy configuration header and receive offsets and
//! values to program. Host tests run with `rustc --test`.

pub const PCI_STATUS: usize = 0x06;
pub const PCI_STATUS_CAPABILITIES: u16 = 1 << 4;
pub const PCI_CAPABILITIES_POINTER: usize = 0x34;
#[cfg(any(test, feature = "edu-msi-smoke", feature = "msix-affinity-smoke", feature = "vtd-ir-smoke", protected_desktop))]
#[cfg(any(test, not(protected_desktop)))]
pub const PCI_COMMAND_INTX_DISABLE: u16 = 1 << 10;
pub const CAP_ID_MSI: u8 = 0x05;
#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
pub const CAP_ID_MSIX: u8 = 0x11;
/// The capability list may hold at most this many entries in 256 bytes
/// (each is at least 4 bytes and lies at 0x40 or above); more means a loop.
const MAX_CAPABILITIES: usize = 48;

const CONTROL_ENABLE: u16 = 1 << 0;
#[cfg(any(test, feature = "edu-msi-smoke"))]
const CONTROL_MULTIPLE_CAPABLE_SHIFT: u16 = 1;
#[cfg(any(test, feature = "edu-msi-smoke", feature = "vtd-ir-smoke", protected_desktop))]
const CONTROL_MULTIPLE_ENABLE_MASK: u16 = 0b111 << 4;
const CONTROL_64BIT: u16 = 1 << 7;
#[cfg(any(test, feature = "edu-msi-smoke", feature = "vtd-ir-smoke", protected_desktop))]
const CONTROL_PER_VECTOR_MASK: u16 = 1 << 8;

#[cfg(test)]
#[path = "msi_address.rs"]
mod msi_address;
// The VT-d flavor builds this library for its capability decoder only.
#[cfg(all(
    not(test),
    any(
        feature = "edu-msi-smoke",
        feature = "msix-affinity-smoke",
        feature = "nvme-msix-ap-smoke",
        feature = "virtio-net-msix-smoke",
        feature = "xhci-smoke",
    ),
))]
use crate::msi_address;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MsiError {
    NoCapabilityList,
    BadCapabilityPointer,
    CapabilityLoop,
    NoMsiCapability,
    // The message encoder refuses these; the VT-d proof only finds the capability.
    #[cfg(any(test, feature = "edu-msi-smoke", feature = "msix-affinity-smoke", feature = "nvme-msix-ap-smoke", feature = "virtio-net-msix-smoke", feature = "xhci-smoke"))]
    InvalidVector,
    #[cfg(any(test, feature = "edu-msi-smoke", feature = "msix-affinity-smoke", feature = "nvme-msix-ap-smoke", feature = "virtio-net-msix-smoke", feature = "xhci-smoke"))]
    InvalidDestination,
    // Only the MSI-X placement code returns these.
    #[cfg(any(test, feature = "msix-affinity-smoke", feature = "nvme-msix-ap-smoke", feature = "virtio-net-msix-smoke", feature = "xhci-smoke", protected_desktop))]
    NoMsixCapability,
    #[cfg(any(test, feature = "msix-affinity-smoke", feature = "nvme-msix-ap-smoke", feature = "virtio-net-msix-smoke", feature = "xhci-smoke", protected_desktop))]
    BadBarIndicator,
    // Only the 32-bit BAR reader, used by the affinity proof, refuses one.
    #[cfg(any(test, feature = "msix-affinity-smoke"))]
    BarNotMemory32,
    // The affinity proof reads its 32-bit BAR another way.
    #[cfg(any(test, feature = "nvme-msix-ap-smoke", feature = "virtio-net-msix-smoke", feature = "xhci-smoke", protected_desktop))]
    BarNotMemory,
    #[cfg(any(test, feature = "msix-affinity-smoke", feature = "nvme-msix-ap-smoke", feature = "virtio-net-msix-smoke", feature = "xhci-smoke", protected_desktop))]
    BarUnassigned,
    #[cfg(any(test, feature = "msix-affinity-smoke", feature = "nvme-msix-ap-smoke", feature = "virtio-net-msix-smoke", feature = "xhci-smoke", protected_desktop))]
    TableTooSmall,
    #[cfg(any(test, feature = "msix-affinity-smoke", feature = "nvme-msix-ap-smoke", feature = "virtio-net-msix-smoke", feature = "xhci-smoke", protected_desktop))]
    StructureCrossesPage,
    #[cfg(any(test, feature = "msix-affinity-smoke", feature = "nvme-msix-ap-smoke", feature = "virtio-net-msix-smoke", feature = "xhci-smoke", protected_desktop))]
    AddressOverflow,
}

impl MsiError {
    pub const fn reason(self) -> &'static str {
        match self {
            Self::NoCapabilityList => "no_capability_list",
            Self::BadCapabilityPointer => "bad_capability_pointer",
            Self::CapabilityLoop => "capability_loop",
            Self::NoMsiCapability => "no_msi_capability",
            #[cfg(any(test, feature = "edu-msi-smoke", feature = "msix-affinity-smoke", feature = "nvme-msix-ap-smoke", feature = "virtio-net-msix-smoke", feature = "xhci-smoke"))]
            Self::InvalidVector => "invalid_vector",
            #[cfg(any(test, feature = "edu-msi-smoke", feature = "msix-affinity-smoke", feature = "nvme-msix-ap-smoke", feature = "virtio-net-msix-smoke", feature = "xhci-smoke"))]
            Self::InvalidDestination => "invalid_destination",
            #[cfg(any(test, feature = "msix-affinity-smoke", feature = "nvme-msix-ap-smoke", feature = "virtio-net-msix-smoke", feature = "xhci-smoke", protected_desktop))]
            Self::NoMsixCapability => "no_msix_capability",
            #[cfg(any(test, feature = "msix-affinity-smoke", feature = "nvme-msix-ap-smoke", feature = "virtio-net-msix-smoke", feature = "xhci-smoke", protected_desktop))]
            Self::BadBarIndicator => "bad_bar_indicator",
            #[cfg(any(test, feature = "msix-affinity-smoke"))]
            Self::BarNotMemory32 => "bar_not_memory32",
            #[cfg(any(test, feature = "nvme-msix-ap-smoke", feature = "virtio-net-msix-smoke", feature = "xhci-smoke", protected_desktop))]
            Self::BarNotMemory => "bar_not_memory",
            #[cfg(any(test, feature = "msix-affinity-smoke", feature = "nvme-msix-ap-smoke", feature = "virtio-net-msix-smoke", feature = "xhci-smoke", protected_desktop))]
            Self::BarUnassigned => "bar_unassigned",
            #[cfg(any(test, feature = "msix-affinity-smoke", feature = "nvme-msix-ap-smoke", feature = "virtio-net-msix-smoke", feature = "xhci-smoke", protected_desktop))]
            Self::TableTooSmall => "msix_table_too_small",
            #[cfg(any(test, feature = "msix-affinity-smoke", feature = "nvme-msix-ap-smoke", feature = "virtio-net-msix-smoke", feature = "xhci-smoke", protected_desktop))]
            Self::StructureCrossesPage => "msix_structure_crosses_page",
            #[cfg(any(test, feature = "msix-affinity-smoke", feature = "nvme-msix-ap-smoke", feature = "virtio-net-msix-smoke", feature = "xhci-smoke", protected_desktop))]
            Self::AddressOverflow => "msix_address_overflow",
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
    // The MSI-X proofs program the MSI-X control word instead.
    #[cfg(any(test, feature = "edu-msi-smoke", feature = "vtd-ir-smoke", protected_desktop))]
    pub const fn control_offset(&self) -> u8 {
        self.offset + 2
    }
    #[cfg(any(test, feature = "edu-msi-smoke", feature = "vtd-ir-smoke", protected_desktop))]
    pub const fn address_low_offset(&self) -> u8 {
        self.offset + 4
    }
    /// Present only for 64-bit capable functions.
    #[cfg(any(test, feature = "edu-msi-smoke", feature = "vtd-ir-smoke", protected_desktop))]
    pub const fn address_high_offset(&self) -> Option<u8> {
        if self.is_64bit() {
            Some(self.offset + 8)
        } else {
            None
        }
    }
    #[cfg(any(test, feature = "edu-msi-smoke", feature = "vtd-ir-smoke", protected_desktop))]
    pub const fn data_offset(&self) -> u8 {
        if self.is_64bit() {
            self.offset + 0x0c
        } else {
            self.offset + 0x08
        }
    }
    #[cfg(any(test, feature = "edu-msi-smoke", feature = "vtd-ir-smoke", protected_desktop))]
    pub const fn is_64bit(&self) -> bool {
        self.control & CONTROL_64BIT != 0
    }
    #[cfg(any(test, feature = "edu-msi-smoke", feature = "vtd-ir-smoke", protected_desktop))]
    pub const fn per_vector_masking(&self) -> bool {
        self.control & CONTROL_PER_VECTOR_MASK != 0
    }
    pub const fn enabled(&self) -> bool {
        self.control & CONTROL_ENABLE != 0
    }
    /// log2 of the number of vectors the function requests.
    #[cfg(any(test, feature = "edu-msi-smoke"))]
    pub const fn multiple_capable(&self) -> u16 {
        (self.control >> CONTROL_MULTIPLE_CAPABLE_SHIFT) & 0b111
    }
    /// Control value enabling exactly one vector, other bits preserved.
    #[cfg(any(test, feature = "edu-msi-smoke", feature = "vtd-ir-smoke", protected_desktop))]
    pub const fn single_vector_enable(&self) -> u16 {
        (self.control & !CONTROL_MULTIPLE_ENABLE_MASK) | CONTROL_ENABLE
    }
    /// Control value with MSI disabled and one vector, other bits preserved.
    #[cfg(any(test, feature = "edu-msi-smoke", feature = "vtd-ir-smoke", protected_desktop))]
    pub const fn disabled(&self) -> u16 {
        self.control & !(CONTROL_MULTIPLE_ENABLE_MASK | CONTROL_ENABLE)
    }
}

fn read_u16(config: &[u8; 256], offset: usize) -> u16 {
    u16::from_le_bytes([config[offset], config[offset + 1]])
}

/// Walk the standard capability list of a 256-byte header to the first
/// entry with `id`. Only the 4-byte capability header is range checked;
/// callers check their own body span. Absence is `NoMsiCapability`.
pub fn find_capability(config: &[u8; 256], id: u8) -> Result<u8, MsiError> {
    if read_u16(config, PCI_STATUS) & PCI_STATUS_CAPABILITIES == 0 {
        return Err(MsiError::NoCapabilityList);
    }
    let mut pointer = config[PCI_CAPABILITIES_POINTER] & 0xfc;
    for _ in 0..MAX_CAPABILITIES {
        if pointer == 0 {
            return Err(MsiError::NoMsiCapability);
        }
        // Capabilities live after the 64-byte header and need at least their
        // 4-byte header in range.
        if pointer < 0x40 || usize::from(pointer) + 4 > config.len() {
            return Err(MsiError::BadCapabilityPointer);
        }
        let at = usize::from(pointer);
        if config[at] == id {
            return Ok(pointer);
        }
        pointer = config[at + 1] & 0xfc;
    }
    Err(MsiError::CapabilityLoop)
}

/// Walk the standard capability list of a 256-byte header to the MSI entry.
pub fn find_msi(config: &[u8; 256]) -> Result<MsiCapability, MsiError> {
    let pointer = find_capability(config, CAP_ID_MSI)?;
    let at = usize::from(pointer);
    let control = read_u16(config, at + 2);
    let span = if control & CONTROL_64BIT != 0 {
        0x0e
    } else {
        0x0a
    };
    if at + span > config.len() {
        return Err(MsiError::BadCapabilityPointer);
    }
    Ok(MsiCapability {
        offset: pointer,
        control,
    })
}

#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
const MSIX_CONTROL_TABLE_SIZE_MASK: u16 = 0x07ff;
#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
const MSIX_CONTROL_FUNCTION_MASK: u16 = 1 << 14;
#[cfg(any(test, feature = "msix-affinity-smoke", feature = "nvme-msix-ap-smoke", feature = "virtio-net-msix-smoke", feature = "xhci-smoke", protected_desktop))]
const MSIX_CONTROL_ENABLE: u16 = 1 << 15;
#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
const MSIX_BIR_MASK: u32 = 0x7;
/// One MSI-X table entry: address low, address high, data, vector control.
#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
pub const MSIX_ENTRY_BYTES: u32 = 16;
#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
pub const MSIX_ENTRY_ADDRESS_LOW: u32 = 0x0;
#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
pub const MSIX_ENTRY_ADDRESS_HIGH: u32 = 0x4;
#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
pub const MSIX_ENTRY_DATA: u32 = 0x8;
#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
pub const MSIX_ENTRY_VECTOR_CONTROL: u32 = 0xc;
#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
pub const MSIX_VECTOR_MASKED: u32 = 1;
#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
const PAGE_BYTES: u64 = 4096;
#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
const BAR0: usize = 0x10;
#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
const BAR_COUNT: u8 = 6;
#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
const BAR_IO_SPACE: u32 = 1;
#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
const BAR_MEMORY_TYPE_MASK: u32 = 0b110;
#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
const BAR_MEMORY_ADDRESS_MASK: u32 = !0xf;

/// Where one function's MSI-X capability lives and what it declares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
pub struct MsixCapability {
    pub offset: u8,
    pub control: u16,
    /// Table offset/BIR dword (capability + 4).
    pub table: u32,
    /// PBA offset/BIR dword (capability + 8).
    pub pba: u32,
}

#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
impl MsixCapability {
    pub const fn control_offset(&self) -> u8 {
        self.offset + 2
    }
    #[cfg(any(
        test,
        feature = "msix-affinity-smoke",
        feature = "nvme-msix-ap-smoke",
        feature = "virtio-net-msix-smoke",
        feature = "xhci-smoke",
        protected_desktop,
    ))]
    pub const fn table_size(&self) -> u16 {
        (self.control & MSIX_CONTROL_TABLE_SIZE_MASK) + 1
    }
    pub const fn enabled(&self) -> bool {
        self.control & MSIX_CONTROL_ENABLE != 0
    }
    #[cfg(test)]
    pub const fn function_masked(&self) -> bool {
        self.control & MSIX_CONTROL_FUNCTION_MASK != 0
    }
    #[cfg(any(
        test,
        feature = "msix-affinity-smoke",
        feature = "nvme-msix-ap-smoke",
        feature = "virtio-net-msix-smoke",
        feature = "xhci-smoke",
        protected_desktop,
    ))]
    pub const fn table_bir(&self) -> u8 {
        (self.table & MSIX_BIR_MASK) as u8
    }
    #[cfg(any(
        test,
        feature = "msix-affinity-smoke",
        feature = "nvme-msix-ap-smoke",
        feature = "virtio-net-msix-smoke",
        feature = "xhci-smoke",
        protected_desktop,
    ))]
    pub const fn table_offset(&self) -> u32 {
        self.table & !MSIX_BIR_MASK
    }
    #[cfg(any(
        test,
        feature = "msix-affinity-smoke",
        feature = "nvme-msix-ap-smoke",
        feature = "virtio-net-msix-smoke",
        feature = "xhci-smoke",
    ))]
    pub const fn pba_bir(&self) -> u8 {
        (self.pba & MSIX_BIR_MASK) as u8
    }
    #[cfg(any(
        test,
        feature = "msix-affinity-smoke",
        feature = "nvme-msix-ap-smoke",
        feature = "virtio-net-msix-smoke",
        feature = "xhci-smoke",
    ))]
    pub const fn pba_offset(&self) -> u32 {
        self.pba & !MSIX_BIR_MASK
    }
    /// MSI-X on with every vector held by the function mask; other bits
    /// (the read-only table size) preserved.
    #[cfg(any(test, feature = "msix-affinity-smoke", feature = "nvme-msix-ap-smoke", protected_desktop))]
    pub const fn enabled_function_masked(&self) -> u16 {
        self.control | MSIX_CONTROL_ENABLE | MSIX_CONTROL_FUNCTION_MASK
    }
    /// MSI-X on and the function mask off; per-vector masks still apply.
    #[cfg(any(
        test,
        feature = "msix-affinity-smoke",
        feature = "nvme-msix-ap-smoke",
        feature = "virtio-net-msix-smoke",
        feature = "xhci-smoke",
        protected_desktop,
    ))]
    pub const fn enabled_unmasked(&self) -> u16 {
        (self.control | MSIX_CONTROL_ENABLE) & !MSIX_CONTROL_FUNCTION_MASK
    }
    /// MSI-X off, other bits preserved.
    #[cfg(any(test, protected_desktop))]
    pub const fn disabled(&self) -> u16 {
        self.control & !MSIX_CONTROL_ENABLE
    }
}

/// Walk the capability list of a 256-byte header to the MSI-X entry.
#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
pub fn find_msix(config: &[u8; 256]) -> Result<MsixCapability, MsiError> {
    let pointer = match find_capability(config, CAP_ID_MSIX) {
        Err(MsiError::NoMsiCapability) => return Err(MsiError::NoMsixCapability),
        other => other?,
    };
    let at = usize::from(pointer);
    // Header, control, table dword and PBA dword: 12 bytes.
    if at + 12 > config.len() {
        return Err(MsiError::BadCapabilityPointer);
    }
    Ok(MsixCapability {
        offset: pointer,
        control: read_u16(config, at + 2),
        table: read_u32(config, at + 4),
        pba: read_u32(config, at + 8),
    })
}

#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
fn read_u32(config: &[u8; 256], offset: usize) -> u32 {
    u32::from_le_bytes([
        config[offset],
        config[offset + 1],
        config[offset + 2],
        config[offset + 3],
    ])
}

/// Read a BAR's low dword only at a genuine BAR start. A 64-bit
/// memory BAR consumes two consecutive slots; its upper address word
/// is not another BAR, regardless of the low bits of that word.
#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
fn bar_low(config: &[u8; 256], bir: u8) -> Result<u32, MsiError> {
    if bir >= BAR_COUNT {
        return Err(MsiError::BadBarIndicator);
    }
    let mut index = 0u8;
    while index < bir {
        let raw = read_u32(config, BAR0 + 4 * usize::from(index));
        if raw & BAR_IO_SPACE == 0 && raw & BAR_MEMORY_TYPE_MASK == BAR_MEMORY_TYPE_64 {
            index += 2;
        } else {
            index += 1;
        }
    }
    if index != bir {
        return Err(MsiError::BadBarIndicator);
    }
    Ok(read_u32(config, BAR0 + 4 * usize::from(bir)))
}

/// Base of the 32-bit, assigned memory BAR `bir` as the header records it.
/// 64-bit and I/O BARs are refused rather than half decoded.
#[cfg(any(test, feature = "msix-affinity-smoke"))]
pub fn memory_bar32(config: &[u8; 256], bir: u8) -> Result<u64, MsiError> {
    let raw = bar_low(config, bir)?;
    if raw & BAR_IO_SPACE != 0 || raw & BAR_MEMORY_TYPE_MASK != 0 {
        return Err(MsiError::BarNotMemory32);
    }
    let base = u64::from(raw & BAR_MEMORY_ADDRESS_MASK);
    if base == 0 {
        return Err(MsiError::BarUnassigned);
    }
    Ok(base)
}

#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
const BAR_MEMORY_TYPE_64: u32 = 0b100;

/// Base of the assigned memory BAR `bir`, 32-bit or 64-bit, as the header
/// records it. A 64-bit BAR takes the next register as its high dword, so
/// it may not start in the last register; I/O BARs and the reserved memory
/// type are refused.
#[cfg(any(
    test,
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
pub fn memory_bar(config: &[u8; 256], bir: u8) -> Result<u64, MsiError> {
    let raw = bar_low(config, bir)?;
    if raw & BAR_IO_SPACE != 0 {
        return Err(MsiError::BarNotMemory);
    }
    let low = u64::from(raw & BAR_MEMORY_ADDRESS_MASK);
    let base = match raw & BAR_MEMORY_TYPE_MASK {
        0 => low,
        BAR_MEMORY_TYPE_64 => {
            if bir + 1 >= BAR_COUNT {
                return Err(MsiError::BadBarIndicator);
            }
            let high = read_u32(config, BAR0 + 4 * usize::from(bir + 1));
            low | (u64::from(high) << 32)
        }
        _ => return Err(MsiError::BarNotMemory),
    };
    if base == 0 {
        return Err(MsiError::BarUnassigned);
    }
    Ok(base)
}

/// One MSI-X structure placed on a single physical page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
pub struct MsixWindow {
    /// Page-aligned physical address of the page that holds it.
    pub page: u64,
    /// Byte offset of the structure inside that page.
    pub offset: u32,
}

#[cfg(any(test, feature = "msix-affinity-smoke"))]
fn window(config: &[u8; 256], bir: u8, offset: u32, bytes: u32) -> Result<MsixWindow, MsiError> {
    place(memory_bar32(config, bir)?, offset, bytes)
}

#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
fn place(base: u64, offset: u32, bytes: u32) -> Result<MsixWindow, MsiError> {
    let start = base.checked_add(u64::from(offset)).ok_or(MsiError::AddressOverflow)?;
    // Check the last byte as well as the first. An overflowing address
    // must never be rounded down into an unrelated physical page.
    if bytes != 0 {
        start.checked_add(u64::from(bytes - 1)).ok_or(MsiError::AddressOverflow)?;
    }
    let page = start & !(PAGE_BYTES - 1);
    let in_page = (start - page) as u32;
    if u64::from(in_page) + u64::from(bytes) > PAGE_BYTES {
        return Err(MsiError::StructureCrossesPage);
    }
    Ok(MsixWindow {
        page,
        offset: in_page,
    })
}

/// The first `entries` table entries, which must exist and share one page.
#[cfg(any(test, feature = "msix-affinity-smoke"))]
pub fn msix_table_window(
    config: &[u8; 256],
    cap: MsixCapability,
    entries: u16,
) -> Result<MsixWindow, MsiError> {
    if entries == 0 || entries > cap.table_size() {
        return Err(MsiError::TableTooSmall);
    }
    window(
        config,
        cap.table_bir(),
        cap.table_offset(),
        u32::from(entries) * MSIX_ENTRY_BYTES,
    )
}

/// The pending-bit dwords covering the first `entries` vectors, on one page.
#[cfg(any(test, feature = "msix-affinity-smoke"))]
pub fn msix_pba_window(
    config: &[u8; 256],
    cap: MsixCapability,
    entries: u16,
) -> Result<MsixWindow, MsiError> {
    if entries == 0 || entries > cap.table_size() {
        return Err(MsiError::TableTooSmall);
    }
    window(
        config,
        cap.pba_bir(),
        cap.pba_offset(),
        4 * u32::from(entries).div_ceil(32),
    )
}

/// Like `msix_table_window`, for a function whose table BAR may be 64-bit
/// (`memory_bar`), as NVMe controllers' BAR0 is.
#[cfg(any(
    test,
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
pub fn msix_table_window_any_bar(
    config: &[u8; 256],
    cap: MsixCapability,
    entries: u16,
) -> Result<MsixWindow, MsiError> {
    if entries == 0 || entries > cap.table_size() {
        return Err(MsiError::TableTooSmall);
    }
    place(
        memory_bar(config, cap.table_bir())?,
        cap.table_offset(),
        u32::from(entries) * MSIX_ENTRY_BYTES,
    )
}

/// Like `msix_pba_window`, for a function whose PBA BAR may be 64-bit.
#[cfg(any(
    test,
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
))]
pub fn msix_pba_window_any_bar(
    config: &[u8; 256],
    cap: MsixCapability,
    entries: u16,
) -> Result<MsixWindow, MsiError> {
    if entries == 0 || entries > cap.table_size() {
        return Err(MsiError::TableTooSmall);
    }
    place(
        memory_bar(config, cap.pba_bir())?,
        cap.pba_offset(),
        4 * u32::from(entries).div_ceil(32),
    )
}

/// Byte offset of `field` of table entry `entry`, from the table start.
#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
    protected_desktop,
))]
pub const fn msix_entry_field(entry: u16, field: u32) -> u32 {
    entry as u32 * MSIX_ENTRY_BYTES + field
}

/// (byte offset from the PBA start, bit) of `entry`'s pending bit, read as
/// a dword.
#[cfg(any(
    test,
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
))]
pub const fn msix_pending_bit(entry: u16) -> (u32, u32) {
    ((entry as u32 / 32) * 4, 1 << (entry % 32))
}

/// Encode a fixed, edge-triggered message to one xAPIC in physical
/// destination mode: (address low, address high, data).
#[cfg(any(
    test,
    feature = "edu-msi-smoke",
    feature = "msix-affinity-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "virtio-net-msix-smoke",
    feature = "xhci-smoke",
))]
pub fn xapic_message(vector: u8, destination_apic_id: u32) -> Result<(u32, u32, u16), MsiError> {
    match msi_address::fixed_physical(vector, destination_apic_id) {
        Ok((address, vector)) => Ok((address, 0, u16::from(vector))),
        Err(msi_address::MessageError::InvalidVector) => Err(MsiError::InvalidVector),
        Err(msi_address::MessageError::InvalidDestination) => Err(MsiError::InvalidDestination),
    }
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

    /// A header shaped like QEMU's e1000e: BAR0 32-bit memory, BAR2 I/O,
    /// BAR3 32-bit memory; capability list 0xc8 (PM) -> 0xd0 (MSI) ->
    /// 0xe0 (PCIe) -> 0xa0 (MSI-X: 5 vectors, table BAR3+0, PBA BAR3+0x2000).
    fn e1000e_header() -> [u8; 256] {
        let mut config = [0u8; 256];
        config[0..4].copy_from_slice(&[0x86, 0x80, 0xd3, 0x10]);
        config[PCI_STATUS] = 0x10;
        config[PCI_CAPABILITIES_POINTER] = 0xc8;
        config[0x10..0x14].copy_from_slice(&0xfeb8_0000u32.to_le_bytes());
        config[0x18..0x1c].copy_from_slice(&0x0000_c081u32.to_le_bytes());
        config[0x1c..0x20].copy_from_slice(&0xfebd_0000u32.to_le_bytes());
        config[0xc8] = 0x01;
        config[0xc9] = 0xd0;
        config[0xd0] = CAP_ID_MSI;
        config[0xd1] = 0xe0;
        config[0xd2..0xd4].copy_from_slice(&0x0080u16.to_le_bytes());
        config[0xe0] = 0x10;
        config[0xe1] = 0xa0;
        config[0xa0] = CAP_ID_MSIX;
        config[0xa1] = 0x00;
        config[0xa2..0xa4].copy_from_slice(&0x0004u16.to_le_bytes());
        config[0xa4..0xa8].copy_from_slice(&0x0000_0003u32.to_le_bytes());
        config[0xa8..0xac].copy_from_slice(&0x0000_2003u32.to_le_bytes());
        config
    }

    #[test]
    fn finds_e1000e_msix_capability_behind_other_capabilities() {
        let config = e1000e_header();
        let cap = find_msix(&config).unwrap();
        assert_eq!(cap.offset, 0xa0);
        assert_eq!(cap.control_offset(), 0xa2);
        assert_eq!(cap.table_size(), 5);
        assert!(!cap.enabled() && !cap.function_masked());
        assert_eq!((cap.table_bir(), cap.table_offset()), (3, 0));
        assert_eq!((cap.pba_bir(), cap.pba_offset()), (3, 0x2000));
        assert_eq!(cap.enabled_function_masked(), 0xc004);
        assert_eq!(cap.enabled_unmasked(), 0x8004);
        assert_eq!(MsixCapability { control: 0xc004, ..cap }.disabled(), 0x4004);
        // The MSI capability on the same list is still found.
        assert_eq!(find_msi(&config).unwrap().offset, 0xd0);
        assert_eq!(find_capability(&config, 0x10), Ok(0xe0));
    }

    #[test]
    fn msix_control_helpers_preserve_table_size_and_clear_function_mask() {
        let cap = MsixCapability {
            offset: 0x40,
            control: 0x47ff,
            table: 0,
            pba: 0,
        };
        assert_eq!(cap.table_size(), 2048);
        assert!(cap.function_masked() && !cap.enabled());
        assert_eq!(cap.enabled_function_masked(), 0xc7ff);
        assert_eq!(cap.enabled_unmasked(), 0x87ff);
    }

    #[test]
    fn places_table_and_pba_windows_on_single_pages() {
        let config = e1000e_header();
        let cap = find_msix(&config).unwrap();
        assert_eq!(
            msix_table_window(&config, cap, 4),
            Ok(MsixWindow {
                page: 0xfebd_0000,
                offset: 0
            })
        );
        assert_eq!(
            msix_pba_window(&config, cap, 4),
            Ok(MsixWindow {
                page: 0xfebd_2000,
                offset: 0
            })
        );
        assert_eq!(msix_table_window(&config, cap, 5).unwrap().offset, 0);
        for entries in [0, 6] {
            assert_eq!(
                msix_table_window(&config, cap, entries),
                Err(MsiError::TableTooSmall)
            );
            assert_eq!(
                msix_pba_window(&config, cap, entries),
                Err(MsiError::TableTooSmall)
            );
        }
        // A table that starts 32 bytes before a page end cannot hold 4 entries.
        let shifted = MsixCapability {
            table: 0x0fe0 | 3,
            ..cap
        };
        assert_eq!(
            msix_table_window(&config, shifted, 4),
            Err(MsiError::StructureCrossesPage)
        );
        assert_eq!(
            msix_table_window(&config, shifted, 2).unwrap().offset,
            0xfe0
        );
        // A PBA at the last qword of a page fits (offsets are 8-aligned).
        let pba_end = MsixCapability {
            pba: 0x2ff8 | 3,
            ..cap
        };
        assert_eq!(msix_pba_window(&config, pba_end, 4).unwrap().offset, 0xff8);
    }

    #[test]
    fn refuses_bars_that_are_not_assigned_32bit_memory() {
        let config = e1000e_header();
        assert_eq!(memory_bar32(&config, 0), Ok(0xfeb8_0000));
        assert_eq!(memory_bar32(&config, 3), Ok(0xfebd_0000));
        assert_eq!(memory_bar32(&config, 2), Err(MsiError::BarNotMemory32));
        assert_eq!(memory_bar32(&config, 1), Err(MsiError::BarUnassigned));
        assert_eq!(memory_bar32(&config, 6), Err(MsiError::BadBarIndicator));
        let mut wide = config;
        wide[0x1c] = 0x04; // 64-bit memory type
        assert_eq!(memory_bar32(&wide, 3), Err(MsiError::BarNotMemory32));
        let cap = find_msix(&config).unwrap();
        let bad_bir = MsixCapability { table: 7, ..cap };
        assert_eq!(
            msix_table_window(&config, bad_bir, 4),
            Err(MsiError::BadBarIndicator)
        );
    }

    #[test]
    fn decodes_32bit_and_64bit_memory_bars() {
        let config = e1000e_header();
        assert_eq!(memory_bar(&config, 0), Ok(0xfeb8_0000));
        assert_eq!(memory_bar(&config, 2), Err(MsiError::BarNotMemory));
        assert_eq!(memory_bar(&config, 1), Err(MsiError::BarUnassigned));
        assert_eq!(memory_bar(&config, 6), Err(MsiError::BadBarIndicator));
        let mut wide = config;
        wide[0x10..0x14].copy_from_slice(&0xfeb8_0004u32.to_le_bytes());
        wide[0x14..0x18].copy_from_slice(&0x0000_0008u32.to_le_bytes());
        assert_eq!(memory_bar(&wide, 0), Ok(0x8_feb8_0000));
        // The 32-bit decoder still refuses it rather than half decoding.
        assert_eq!(memory_bar32(&wide, 0), Err(MsiError::BarNotMemory32));
        // Low dword zero and high dword set is still assigned.
        wide[0x10..0x14].copy_from_slice(&0x0000_0004u32.to_le_bytes());
        assert_eq!(memory_bar(&wide, 0), Ok(0x8_0000_0000));
        wide[0x14..0x18].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(memory_bar(&wide, 0), Err(MsiError::BarUnassigned));
        // A 64-bit BAR cannot start in the last register.
        wide[0x24..0x28].copy_from_slice(&0xfec0_0004u32.to_le_bytes());
        assert_eq!(memory_bar(&wide, 5), Err(MsiError::BadBarIndicator));
        // Reserved memory type 0b01.
        wide[0x18..0x1c].copy_from_slice(&0xfec0_0002u32.to_le_bytes());
        assert_eq!(memory_bar(&wide, 2), Err(MsiError::BarNotMemory));
    }

    #[test]
    fn rejects_high_dword_as_bir_in_both_bar_readers() {
        // Exercise each possible adjacent pair, including a high word
        // that itself looks exactly like an assigned 32-bit BAR.
        for first in 0u8..5 {
            let mut config = [0u8; 256];
            let low = BAR0 + 4 * usize::from(first);
            config[low..low + 4].copy_from_slice(&0xfeb8_0004u32.to_le_bytes());
            config[low + 4..low + 8].copy_from_slice(&0x1234_0000u32.to_le_bytes());
            assert_eq!(memory_bar(&config, first), Ok(0x1234_0000_feb8_0000));
            assert_eq!(memory_bar32(&config, first), Err(MsiError::BarNotMemory32));
            assert_eq!(memory_bar(&config, first + 1), Err(MsiError::BadBarIndicator));
            assert_eq!(memory_bar32(&config, first + 1), Err(MsiError::BadBarIndicator));
            let cap = MsixCapability { offset: 0x40, control: 0, table: u32::from(first + 1), pba: u32::from(first + 1) };
            assert_eq!(msix_table_window(&config, cap, 1), Err(MsiError::BadBarIndicator));
            assert_eq!(msix_pba_window(&config, cap, 1), Err(MsiError::BadBarIndicator));
            assert_eq!(msix_table_window_any_bar(&config, cap, 1), Err(MsiError::BadBarIndicator));
            assert_eq!(msix_pba_window_any_bar(&config, cap, 1), Err(MsiError::BadBarIndicator));

            // A high word with bits resembling a 64-bit BAR must not
            // consume the next genuine BAR start.
            config[low + 4..low + 8].copy_from_slice(&0x1234_0004u32.to_le_bytes());
            if first + 2 < BAR_COUNT {
                config[low + 8..low + 12].copy_from_slice(&0xfec0_0000u32.to_le_bytes());
                assert_eq!(memory_bar(&config, first + 2), Ok(0xfec0_0000));
                assert_eq!(memory_bar32(&config, first + 2), Ok(0xfec0_0000));
            }
        }
    }

    #[test]
    fn msix_windows_refuse_address_wrap() {
        let mut config = [0u8; 256];
        config[0x10..0x14].copy_from_slice(&0xffff_fff4u32.to_le_bytes());
        config[0x14..0x18].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(memory_bar(&config, 0), Ok(u64::MAX - 15));
        let cap = MsixCapability { offset: 0x40, control: 1, table: 0x10, pba: 0x10 };
        assert_eq!(msix_table_window_any_bar(&config, cap, 1), Err(MsiError::AddressOverflow));
        assert_eq!(msix_pba_window_any_bar(&config, cap, 1), Err(MsiError::AddressOverflow));
        let at_base = MsixCapability { table: 0, pba: 0, ..cap };
        assert_eq!(msix_table_window_any_bar(&config, at_base, 1),
            Ok(MsixWindow { page: u64::MAX & !0xfff, offset: 0xff0 }));
        assert_eq!(msix_table_window_any_bar(&config, at_base, 2), Err(MsiError::AddressOverflow));
        let near_end = MsixCapability { table: 8, ..cap };
        assert_eq!(msix_table_window_any_bar(&config, near_end, 1), Err(MsiError::AddressOverflow));
    }

    #[test]
    fn places_msix_structures_behind_a_64bit_bar() {
        let mut config = e1000e_header();
        let cap = find_msix(&config).unwrap();
        // Table and PBA both in BAR0, as QEMU's NVMe lays them out.
        let cap = MsixCapability {
            table: 0x2000,
            pba: 0x3000,
            ..cap
        };
        config[0x10..0x14].copy_from_slice(&0xfeb8_0004u32.to_le_bytes());
        config[0x14..0x18].copy_from_slice(&0x0000_0001u32.to_le_bytes());
        let table = msix_table_window_any_bar(&config, cap, 2).unwrap();
        assert_eq!((table.page, table.offset), (0x1_feb8_2000, 0));
        let pba = msix_pba_window_any_bar(&config, cap, 2).unwrap();
        assert_eq!((pba.page, pba.offset), (0x1_feb8_3000, 0));
        // The 32-bit window helpers keep refusing the same function.
        assert_eq!(
            msix_table_window(&config, cap, 2),
            Err(MsiError::BarNotMemory32)
        );
        assert_eq!(
            msix_table_window_any_bar(&config, cap, 0),
            Err(MsiError::TableTooSmall)
        );
    }

    #[test]
    fn rejects_missing_or_truncated_msix_capabilities() {
        assert_eq!(find_msix(&edu_header()), Err(MsiError::NoMsixCapability));
        let mut config = e1000e_header();
        config[PCI_STATUS] = 0;
        assert_eq!(find_msix(&config), Err(MsiError::NoCapabilityList));
        let mut config = e1000e_header();
        config[0xe1] = 0xf8;
        config[0xf8] = CAP_ID_MSIX; // 12-byte body would run past 256
        assert_eq!(find_msix(&config), Err(MsiError::BadCapabilityPointer));
        let mut config = e1000e_header();
        config[0xe1] = 0xc8; // loop back to the first capability
        assert_eq!(find_msix(&config), Err(MsiError::CapabilityLoop));
    }

    #[test]
    fn computes_entry_fields_and_pending_bits() {
        assert_eq!(msix_entry_field(0, MSIX_ENTRY_ADDRESS_LOW), 0);
        assert_eq!(msix_entry_field(3, MSIX_ENTRY_DATA), 0x38);
        assert_eq!(msix_entry_field(4, MSIX_ENTRY_VECTOR_CONTROL), 0x4c);
        assert_eq!(msix_pending_bit(0), (0, 1));
        assert_eq!(msix_pending_bit(3), (0, 8));
        assert_eq!(msix_pending_bit(31), (0, 1 << 31));
        assert_eq!(msix_pending_bit(32), (4, 1));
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
