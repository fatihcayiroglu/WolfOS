//! One function's PCI capabilities, read-only (ADR-0318).
//!
//! [`inventory`] walks the standard capability list from 0x34 and the
//! PCI Express extended list from 0x100, and decodes the parts the kernel
//! acts on or reports:
//!
//! - **PCI Express:** device/port type, and the link's maximum and
//!   negotiated speed and width. A link that trained below what both of
//!   its ends could reach is reported as degraded.
//! - **Advanced Error Reporting:** uncorrectable and correctable status,
//!   with the uncorrectable mask and severity, so a fatal unmasked error
//!   is told apart from a masked or non-fatal one. Nothing is cleared:
//!   the kernel does not own AER unless `_OSC` grants it, and it does not
//!   ask for that.
//! - **Device Status:** the four error-detected bits of the PCI Express
//!   capability, which a function sets even without AER.
//! - **Power management:** the current D-state and which of D1, D2 the
//!   function supports.
//! - **MSI and MSI-X:** vector counts, 64-bit addressing and per-vector
//!   masking.
//!
//! Every walk is bounded and refuses a malformed list (a pointer into the
//! header, an unaligned pointer, a loop, an all-ones read) instead of
//! guessing. Register encodings are Linux 6.12's
//! `include/uapi/linux/pci_regs.h` (`wolfos/refs/pci_regs.h`).

use super::pcie_acs::ExtConfigRead;

const STATUS_COMMAND: u16 = 0x04;
const STATUS_CAP_LIST: u32 = 0x10 << 16;
const CAPABILITY_LIST: u16 = 0x34;
const EXTENDED_START: u16 = 0x100;
const EXTENDED_END: u16 = 0x1000;
/// At most this many standard capabilities fit in 0x40..0x100.
const MAX_STANDARD: usize = 48;
/// At most this many extended capabilities fit in 0x100..0x1000.
const MAX_EXTENDED: usize = 960;

pub(crate) const CAP_ID_PM: u8 = 0x01;
pub(crate) const CAP_ID_MSI: u8 = 0x05;
pub(crate) const CAP_ID_VNDR: u8 = 0x09;
pub(crate) const CAP_ID_EXP: u8 = 0x10;
pub(crate) const CAP_ID_MSIX: u8 = 0x11;

pub(crate) const EXT_CAP_ID_ERR: u16 = 0x01;
pub(crate) const EXT_CAP_ID_DSN: u16 = 0x03;
pub(crate) const EXT_CAP_ID_ACS: u16 = 0x0d;
pub(crate) const EXT_CAP_ID_ARI: u16 = 0x0e;
pub(crate) const EXT_CAP_ID_ATS: u16 = 0x0f;
pub(crate) const EXT_CAP_ID_SRIOV: u16 = 0x10;
pub(crate) const EXT_CAP_ID_REBAR: u16 = 0x15;
pub(crate) const EXT_CAP_ID_LTR: u16 = 0x18;
pub(crate) const EXT_CAP_ID_SECPCI: u16 = 0x19;
pub(crate) const EXT_CAP_ID_PASID: u16 = 0x1b;
pub(crate) const EXT_CAP_ID_DPC: u16 = 0x1d;
pub(crate) const EXT_CAP_ID_L1SS: u16 = 0x1e;
pub(crate) const EXT_CAP_ID_PTM: u16 = 0x1f;

const EXP_FLAGS: u16 = 0x02;
const EXP_DEVSTA: u16 = 0x0a;
const EXP_LNKCAP: u16 = 0x0c;
const EXP_LNKSTA: u16 = 0x12;
const EXP_LNKSTA_DLLLA: u16 = 0x2000;

const ERR_UNCOR_STATUS: u16 = 0x04;
const ERR_UNCOR_MASK: u16 = 0x08;
const ERR_UNCOR_SEVER: u16 = 0x0c;
const ERR_COR_STATUS: u16 = 0x10;
const ERR_COR_MASK: u16 = 0x14;

const PM_PMC: u16 = 0x02;
const PM_CTRL: u16 = 0x04;
const PM_CAP_D1: u16 = 0x0200;
const PM_CAP_D2: u16 = 0x0400;

const MSI_FLAGS: u16 = 0x02;
const MSI_FLAGS_QMASK: u16 = 0x000e;
const MSI_FLAGS_64BIT: u16 = 0x0080;
const MSI_FLAGS_MASKBIT: u16 = 0x0100;
const MSIX_FLAGS_QSIZE: u16 = 0x07ff;

/// Why a capability list could not be read whole.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CapabilityError {
    /// The function reads all ones.
    Absent,
    /// A standard pointer into the header or unaligned, or a list that
    /// does not end within the space it must fit in.
    StandardMalformed,
    /// The same for the extended list.
    ExtendedMalformed,
    /// More entries than fit, so a loop.
    Loop,
}

/// The PCI Express Device/Port Type (`PCI_EXP_FLAGS_TYPE`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PortType {
    Endpoint,
    LegacyEndpoint,
    RootPort,
    Upstream,
    Downstream,
    PcieToPci,
    PciToPcie,
    RootComplexEndpoint,
    RootComplexEventCollector,
    Reserved(u8),
}

impl PortType {
    const fn from_flags(flags: u16) -> Self {
        match ((flags >> 4) & 0xf) as u8 {
            0x0 => Self::Endpoint,
            0x1 => Self::LegacyEndpoint,
            0x4 => Self::RootPort,
            0x5 => Self::Upstream,
            0x6 => Self::Downstream,
            0x7 => Self::PcieToPci,
            0x8 => Self::PciToPcie,
            0x9 => Self::RootComplexEndpoint,
            0xa => Self::RootComplexEventCollector,
            other => Self::Reserved(other),
        }
    }

    /// The boot report's word for the port, from the kernel's PCI reader.
    #[cfg(not(test))]
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Endpoint => "endpoint",
            Self::LegacyEndpoint => "legacy_endpoint",
            Self::RootPort => "root_port",
            Self::Upstream => "upstream",
            Self::Downstream => "downstream",
            Self::PcieToPci => "pcie_to_pci",
            Self::PciToPcie => "pci_to_pcie",
            Self::RootComplexEndpoint => "rc_endpoint",
            Self::RootComplexEventCollector => "rc_event_collector",
            Self::Reserved(_) => "reserved",
        }
    }

    /// Whether this function has a link of its own. Root complex
    /// integrated functions have none.
    const fn has_link(self) -> bool {
        !matches!(self, Self::RootComplexEndpoint | Self::RootComplexEventCollector)
    }
}

/// A link's speed generation (1 = 2.5 GT/s ... 6 = 64 GT/s) and width.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct LinkRate {
    pub generation: u8,
    pub width: u8,
}

/// What the PCI Express capability says about the function and its link.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Express {
    pub offset: u8,
    pub port_type: PortType,
    /// Maximum speed and width (`LNKCAP`); `None` without a link or with
    /// an encoding outside the specification.
    pub max: Option<LinkRate>,
    /// Negotiated speed and width (`LNKSTA`); `None` while the link is
    /// down or with an encoding outside the specification.
    pub negotiated: Option<LinkRate>,
    /// Data Link Layer Link Active, where the port reports it.
    pub link_active: bool,
    /// Device Status error bits: correctable, non-fatal, fatal,
    /// unsupported request (`PCI_EXP_DEVSTA_CED..URD`).
    pub errors_detected: u8,
}

impl Express {
    /// The negotiated link is slower or narrower than this function can
    /// reach. Whether the far end could do better is the far end's
    /// business; [`degraded_between`] compares the two ends.
    pub(crate) fn below_own_maximum(&self) -> bool {
        match (self.max, self.negotiated) {
            (Some(max), Some(now)) => now.generation < max.generation || now.width < max.width,
            _ => false,
        }
    }
}

/// Whether a link trained below what both of its ends support: a speed
/// or width under the lower of the two maxima, which points at a bad
/// slot, riser or cable rather than a slower part.
pub(crate) fn degraded_between(port: &Express, device: &Express) -> bool {
    let (Some(port_max), Some(device_max), Some(now)) = (port.max, device.max, device.negotiated) else {
        return false;
    };
    let generation = port_max.generation.min(device_max.generation);
    let width = port_max.width.min(device_max.width);
    now.generation < generation || now.width < width
}

/// Advanced Error Reporting status, as read; nothing is cleared.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct AerStatus {
    pub offset: u16,
    pub uncorrectable: u32,
    pub uncorrectable_mask: u32,
    pub severity: u32,
    pub correctable: u32,
    pub correctable_mask: u32,
}

impl AerStatus {
    /// Unmasked uncorrectable errors the severity register makes fatal.
    pub(crate) const fn fatal(&self) -> u32 {
        self.uncorrectable & !self.uncorrectable_mask & self.severity
    }

    /// Unmasked uncorrectable errors that are not fatal.
    pub(crate) const fn non_fatal(&self) -> u32 {
        self.uncorrectable & !self.uncorrectable_mask & !self.severity
    }

    /// Unmasked correctable errors.
    pub(crate) const fn correctable_unmasked(&self) -> u32 {
        self.correctable & !self.correctable_mask
    }

    pub(crate) const fn clean(&self) -> bool {
        self.fatal() == 0 && self.non_fatal() == 0 && self.correctable_unmasked() == 0
    }
}

/// Power management capability.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PowerManagement {
    pub offset: u8,
    /// Current D-state, 0 to 3.
    pub state: u8,
    pub d1: bool,
    pub d2: bool,
}

/// MSI capability.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Msi {
    pub offset: u8,
    /// Vectors the function can request: 1, 2, 4, 8, 16 or 32.
    pub vectors: u8,
    pub address_64: bool,
    pub per_vector_mask: bool,
}

/// MSI-X capability.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MsiX {
    pub offset: u8,
    /// Table entries, 1 to 2048.
    pub vectors: u16,
}

/// Most entries kept from each list.
pub(crate) const MAX_KEPT: usize = 16;

/// Everything [`inventory`] found for one function.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Capabilities {
    /// Standard capability IDs in list order, the first [`MAX_KEPT`].
    pub standard: [u8; MAX_KEPT],
    pub standard_count: usize,
    /// Extended capability IDs in list order, the first [`MAX_KEPT`].
    pub extended: [u16; MAX_KEPT],
    pub extended_count: usize,
    pub express: Option<Express>,
    pub aer: Option<AerStatus>,
    pub power: Option<PowerManagement>,
    pub msi: Option<Msi>,
    pub msix: Option<MsiX>,
    /// The extended list could not be read (no ECAM, or a conventional
    /// function), as opposed to read and found empty.
    pub extended_unreadable: bool,
}

impl Capabilities {
    /// The function reports a fatal error: Device Status' Fatal Error
    /// Detected, or an unmasked uncorrectable error AER makes fatal.
    pub(crate) fn fatal_error(&self) -> bool {
        self.express.is_some_and(|express| express.errors_detected & 0x4 != 0)
            || self.aer.is_some_and(|aer| aer.fatal() != 0)
    }

    pub(crate) fn has_extended(&self, id: u16) -> bool {
        self.extended[..self.extended_count.min(MAX_KEPT)].contains(&id)
    }
}

fn read_u16(config: &impl ExtConfigRead, offset: u16) -> u16 {
    let dword = config.read_u32(offset & !3);
    (dword >> (8 * (offset & 2))) as u16
}

const fn link_rate(speed: u32, width: u32) -> Option<LinkRate> {
    if speed == 0 || speed > 6 || width == 0 || width > 32 {
        return None;
    }
    Some(LinkRate { generation: speed as u8, width: width as u8 })
}

/// The standard list's `(id, offset)` pairs, calling `visit` for each.
fn walk_standard(config: &impl ExtConfigRead, mut visit: impl FnMut(u8, u8)) -> Result<(), CapabilityError> {
    let status = config.read_u32(STATUS_COMMAND);
    if status == u32::MAX {
        return Err(CapabilityError::Absent);
    }
    if status & STATUS_CAP_LIST == 0 {
        return Ok(());
    }
    let mut pointer = (config.read_u32(CAPABILITY_LIST) & 0xff) as u8;
    let mut seen = 0usize;
    while pointer != 0 {
        if pointer < 0x40 || pointer & 3 != 0 {
            return Err(CapabilityError::StandardMalformed);
        }
        seen += 1;
        if seen > MAX_STANDARD {
            return Err(CapabilityError::Loop);
        }
        let header = config.read_u32(u16::from(pointer));
        if header == u32::MAX {
            return Err(CapabilityError::StandardMalformed);
        }
        visit(header as u8, pointer);
        pointer = (header >> 8) as u8 & !3;
    }
    Ok(())
}

/// The extended list's `(id, offset)` pairs. An empty list reads a zero
/// header at 0x100.
fn walk_extended(config: &impl ExtConfigRead, mut visit: impl FnMut(u16, u16)) -> Result<(), CapabilityError> {
    let mut offset = EXTENDED_START;
    let mut seen = 0usize;
    loop {
        let header = config.read_u32(offset);
        if header == u32::MAX {
            return Err(CapabilityError::ExtendedMalformed);
        }
        if header == 0 {
            return Ok(());
        }
        seen += 1;
        if seen > MAX_EXTENDED {
            return Err(CapabilityError::Loop);
        }
        visit(header as u16, offset);
        let next = ((header >> 20) & 0xffc) as u16;
        if next == 0 {
            return Ok(());
        }
        if next < EXTENDED_START || next >= EXTENDED_END {
            return Err(CapabilityError::ExtendedMalformed);
        }
        offset = next;
    }
}

fn express(config: &impl ExtConfigRead, offset: u8) -> Express {
    let base = u16::from(offset);
    let flags = read_u16(config, base + EXP_FLAGS);
    let port_type = PortType::from_flags(flags);
    let devsta = read_u16(config, base + EXP_DEVSTA);
    let (max, negotiated, link_active) = if port_type.has_link() {
        let lnkcap = config.read_u32(base + EXP_LNKCAP);
        let lnksta = read_u16(config, base + EXP_LNKSTA);
        let max = if lnkcap == u32::MAX { None } else { link_rate(lnkcap & 0xf, (lnkcap >> 4) & 0x3f) };
        let negotiated = if lnksta == u16::MAX {
            None
        } else {
            link_rate(u32::from(lnksta & 0xf), u32::from((lnksta >> 4) & 0x3f))
        };
        (max, negotiated, lnksta != u16::MAX && lnksta & EXP_LNKSTA_DLLLA != 0)
    } else {
        (None, None, false)
    };
    Express { offset, port_type, max, negotiated, link_active, errors_detected: (devsta & 0xf) as u8 }
}

fn aer(config: &impl ExtConfigRead, offset: u16) -> Option<AerStatus> {
    let read = |register: u16| config.read_u32(offset + register);
    let status = AerStatus {
        offset,
        uncorrectable: read(ERR_UNCOR_STATUS),
        uncorrectable_mask: read(ERR_UNCOR_MASK),
        severity: read(ERR_UNCOR_SEVER),
        correctable: read(ERR_COR_STATUS),
        correctable_mask: read(ERR_COR_MASK),
    };
    // A register that reads all ones is a failed read, not every error.
    let reads = [status.uncorrectable, status.uncorrectable_mask, status.severity, status.correctable, status.correctable_mask];
    (!reads.contains(&u32::MAX)).then_some(status)
}

/// Read one function's capabilities. `extended` says whether `config`
/// reaches offsets from 0x100 at all; a function without a PCI Express
/// capability has no extended list to read.
pub(crate) fn inventory(config: &impl ExtConfigRead, extended: bool) -> Result<Capabilities, CapabilityError> {
    let mut caps = Capabilities {
        standard: [0; MAX_KEPT],
        standard_count: 0,
        extended: [0; MAX_KEPT],
        extended_count: 0,
        express: None,
        aer: None,
        power: None,
        msi: None,
        msix: None,
        extended_unreadable: false,
    };
    let mut duplicate = false;
    walk_standard(config, |id, offset| {
        if caps.standard_count < MAX_KEPT {
            caps.standard[caps.standard_count] = id;
        }
        caps.standard_count += 1;
        let base = u16::from(offset);
        match id {
            CAP_ID_EXP => {
                duplicate |= caps.express.is_some();
                caps.express = Some(express(config, offset));
            }
            CAP_ID_PM => {
                let pmc = read_u16(config, base + PM_PMC);
                let ctrl = read_u16(config, base + PM_CTRL);
                caps.power = Some(PowerManagement {
                    offset,
                    state: (ctrl & 3) as u8,
                    d1: pmc & PM_CAP_D1 != 0,
                    d2: pmc & PM_CAP_D2 != 0,
                });
            }
            CAP_ID_MSI => {
                let flags = read_u16(config, base + MSI_FLAGS);
                let exponent = (flags & MSI_FLAGS_QMASK) >> 1;
                caps.msi = Some(Msi {
                    offset,
                    vectors: if exponent <= 5 { 1 << exponent } else { 0 },
                    address_64: flags & MSI_FLAGS_64BIT != 0,
                    per_vector_mask: flags & MSI_FLAGS_MASKBIT != 0,
                });
            }
            CAP_ID_MSIX => {
                let flags = read_u16(config, base + MSI_FLAGS);
                caps.msix = Some(MsiX { offset, vectors: (flags & MSIX_FLAGS_QSIZE) + 1 });
            }
            _ => {}
        }
    })?;
    // Two PCI Express capabilities leave its fields uncertain.
    if duplicate {
        return Err(CapabilityError::StandardMalformed);
    }
    if caps.express.is_none() || !extended {
        caps.extended_unreadable = caps.express.is_some();
        return Ok(caps);
    }
    let mut aer_offset = None;
    walk_extended(config, |id, offset| {
        if caps.extended_count < MAX_KEPT {
            caps.extended[caps.extended_count] = id;
        }
        caps.extended_count += 1;
        if id == EXT_CAP_ID_ERR && aer_offset.is_none() {
            aer_offset = Some(offset);
        }
    })?;
    caps.aer = aer_offset.and_then(|offset| aer(config, offset));
    Ok(caps)
}

/// A short name for a standard capability ID.
pub(crate) const fn standard_name(id: u8) -> &'static str {
    match id {
        0x01 => "pm",
        0x02 => "agp",
        0x03 => "vpd",
        0x04 => "slotid",
        CAP_ID_MSI => "msi",
        0x06 => "hotswap",
        0x07 => "pcix",
        0x08 => "ht",
        CAP_ID_VNDR => "vendor",
        0x0a => "debug",
        0x0c => "shpc",
        0x0d => "ssvid",
        CAP_ID_EXP => "exp",
        CAP_ID_MSIX => "msix",
        0x12 => "sata",
        0x13 => "af",
        0x14 => "ea",
        _ => "other",
    }
}

/// A short name for an extended capability ID.
pub(crate) const fn extended_name(id: u16) -> &'static str {
    match id {
        EXT_CAP_ID_ERR => "aer",
        0x02 | 0x09 => "vc",
        EXT_CAP_ID_DSN => "dsn",
        0x04 => "pwr",
        0x0b => "vendor",
        EXT_CAP_ID_ACS => "acs",
        EXT_CAP_ID_ARI => "ari",
        EXT_CAP_ID_ATS => "ats",
        EXT_CAP_ID_SRIOV => "sriov",
        0x13 => "pri",
        EXT_CAP_ID_REBAR => "rebar",
        0x17 => "tph",
        EXT_CAP_ID_LTR => "ltr",
        EXT_CAP_ID_SECPCI => "secpci",
        EXT_CAP_ID_PASID => "pasid",
        EXT_CAP_ID_DPC => "dpc",
        EXT_CAP_ID_L1SS => "l1ss",
        EXT_CAP_ID_PTM => "ptm",
        0x23 => "dvsec",
        0x25 => "dlf",
        0x26 => "pl16",
        0x2e => "doe",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A function's 4 KiB configuration space.
    struct Space {
        dwords: RefCell<Vec<u32>>,
    }

    impl Space {
        fn new() -> Self {
            let mut dwords = vec![0u32; 1024];
            dwords[0] = 0x11e8_1234;
            Self { dwords: RefCell::new(dwords) }
        }
        fn set(&self, offset: u16, value: u32) {
            self.dwords.borrow_mut()[usize::from(offset) / 4] = value;
        }
        fn get(&self, offset: u16) -> u32 {
            self.dwords.borrow()[usize::from(offset) / 4]
        }
        /// Chain standard capabilities: `(offset, id, extra bits 16..31)`.
        fn standard(&self, caps: &[(u8, u8, u16)]) {
            self.set(STATUS_COMMAND, STATUS_CAP_LIST);
            self.set(CAPABILITY_LIST, caps.first().map_or(0, |c| u32::from(c.0)));
            for (index, &(offset, id, high)) in caps.iter().enumerate() {
                let next = caps.get(index + 1).map_or(0, |c| c.0);
                self.set(u16::from(offset), u32::from(id) | u32::from(next) << 8 | u32::from(high) << 16);
            }
        }
        /// Chain extended capabilities: `(offset, id)`.
        fn extended(&self, caps: &[(u16, u16)]) {
            for (index, &(offset, id)) in caps.iter().enumerate() {
                let next = caps.get(index + 1).map_or(0, |c| c.0);
                self.set(offset, u32::from(id) | 1 << 16 | u32::from(next) << 20);
            }
        }
    }

    impl ExtConfigRead for Space {
        fn read_u32(&self, offset: u16) -> u32 {
            if offset >= 0x1000 { u32::MAX } else { self.get(offset & !3) }
        }
    }

    /// QEMU's PCIe root port shape: PCI Express (root port, 2.5 GT/s x1),
    /// MSI-X, PM, then AER and ACS.
    fn root_port() -> Space {
        let space = Space::new();
        space.standard(&[(0x40, CAP_ID_EXP, 0x0042), (0x7c, CAP_ID_MSIX, 0x0000), (0x88, CAP_ID_PM, 0x0003)]);
        space.set(0x40 + EXP_LNKCAP, 0x0000_0011);
        space.set(0x40 + 0x10, 0x2011 << 16);
        space.extended(&[(0x100, EXT_CAP_ID_ERR), (0x148, EXT_CAP_ID_ACS)]);
        space
    }

    #[test]
    fn a_root_port_lists_and_decodes_its_capabilities() {
        let caps = inventory(&root_port(), true).unwrap();
        assert_eq!(&caps.standard[..caps.standard_count], &[CAP_ID_EXP, CAP_ID_MSIX, CAP_ID_PM]);
        assert_eq!(&caps.extended[..caps.extended_count], &[EXT_CAP_ID_ERR, EXT_CAP_ID_ACS]);
        let express = caps.express.unwrap();
        assert_eq!(express.port_type, PortType::RootPort);
        assert_eq!(express.max, Some(LinkRate { generation: 1, width: 1 }));
        assert_eq!(express.negotiated, Some(LinkRate { generation: 1, width: 1 }));
        assert!(express.link_active);
        assert!(!express.below_own_maximum());
        assert_eq!(caps.msix, Some(MsiX { offset: 0x7c, vectors: 1 }));
        assert_eq!(caps.power.map(|p| p.state), Some(0));
        assert!(caps.aer.unwrap().clean());
        assert!(caps.has_extended(EXT_CAP_ID_ACS) && !caps.has_extended(EXT_CAP_ID_DPC));
    }

    #[test]
    fn link_speed_and_width_are_compared_with_both_ends() {
        let port = root_port();
        // Gen4 x16 capable port; a Gen4 x16 device trained at Gen3 x8.
        port.set(0x40 + EXP_LNKCAP, 0x0000_0104);
        let device = Space::new();
        device.standard(&[(0x40, CAP_ID_EXP, 0x0002)]);
        device.set(0x40 + EXP_LNKCAP, 0x0000_0104);
        device.set(0x40 + 0x10, 0x0083 << 16);
        let port = inventory(&port, false).unwrap().express.unwrap();
        let device = inventory(&device, false).unwrap().express.unwrap();
        assert_eq!(device.negotiated, Some(LinkRate { generation: 3, width: 8 }));
        assert!(device.below_own_maximum());
        assert!(degraded_between(&port, &device));
        // A Gen3 x8 port: the same link is as good as it can be.
        let slower = Space::new();
        slower.standard(&[(0x40, CAP_ID_EXP, 0x0042)]);
        slower.set(0x40 + EXP_LNKCAP, 0x0000_0083);
        let slower = inventory(&slower, false).unwrap().express.unwrap();
        assert!(!degraded_between(&slower, &device));
        // A down link or an undefined encoding says nothing.
        let down = Space::new();
        down.standard(&[(0x40, CAP_ID_EXP, 0x0002)]);
        down.set(0x40 + EXP_LNKCAP, 0x0000_0107);
        assert_eq!(inventory(&down, false).unwrap().express.unwrap().max, None);
    }

    #[test]
    fn aer_tells_fatal_from_non_fatal_from_masked() {
        let space = root_port();
        // Completion timeout (non-fatal by severity), malformed TLP (fatal),
        // unsupported request (masked); one unmasked correctable error.
        space.set(0x100 + ERR_UNCOR_STATUS, 0x0000_4000 | 0x0004_0000 | 0x0010_0000);
        space.set(0x100 + ERR_UNCOR_MASK, 0x0010_0000);
        space.set(0x100 + ERR_UNCOR_SEVER, 0x0004_0000);
        space.set(0x100 + ERR_COR_STATUS, 0x0000_0041);
        space.set(0x100 + ERR_COR_MASK, 0x0000_0040);
        let aer = inventory(&space, true).unwrap().aer.unwrap();
        assert_eq!(aer.fatal(), 0x0004_0000);
        assert_eq!(aer.non_fatal(), 0x0000_4000);
        assert_eq!(aer.correctable_unmasked(), 0x0000_0001);
        assert!(!aer.clean());
        assert!(inventory(&space, true).unwrap().fatal_error());
        // Masked, it is not fatal.
        space.set(0x100 + ERR_UNCOR_MASK, 0x0014_0000);
        assert!(!inventory(&space, true).unwrap().fatal_error());
        space.set(0x100 + ERR_UNCOR_MASK, 0x0010_0000);
        // A status register that reads all ones is a failed read.
        space.set(0x100 + ERR_COR_STATUS, u32::MAX);
        assert_eq!(inventory(&space, true).unwrap().aer, None);
    }

    #[test]
    fn device_status_errors_and_power_and_msi_are_decoded() {
        let space = Space::new();
        space.standard(&[(0x40, CAP_ID_PM, 0x0603), (0x50, CAP_ID_MSI, 0x0187), (0x60, CAP_ID_EXP, 0x0002)]);
        space.set(0x40 + PM_CTRL, 0x0000_0003);
        space.set(0x60 + 0x08, 0x0005 << 16);
        let caps = inventory(&space, false).unwrap();
        assert_eq!(caps.power, Some(PowerManagement { offset: 0x40, state: 3, d1: true, d2: true }));
        assert_eq!(caps.msi, Some(Msi { offset: 0x50, vectors: 8, address_64: true, per_vector_mask: true }));
        assert_eq!(caps.express.unwrap().errors_detected, 0x5);
        assert!(caps.fatal_error(), "Fatal Error Detected in Device Status");
        assert!(caps.extended_unreadable, "no ECAM: the extended list was not read");
    }

    #[test]
    fn malformed_lists_are_refused_not_guessed() {
        // A pointer into the header.
        let space = Space::new();
        space.standard(&[(0x20, CAP_ID_PM, 0)]);
        assert_eq!(inventory(&space, false), Err(CapabilityError::StandardMalformed));
        // An unaligned pointer.
        let space = Space::new();
        space.standard(&[(0x41, CAP_ID_PM, 0)]);
        assert_eq!(inventory(&space, false), Err(CapabilityError::StandardMalformed));
        // A loop.
        let space = Space::new();
        space.standard(&[(0x40, CAP_ID_PM, 0)]);
        space.set(0x40, u32::from(CAP_ID_PM) | 0x40 << 8);
        assert_eq!(inventory(&space, false), Err(CapabilityError::Loop));
        // Two PCI Express capabilities.
        let space = Space::new();
        space.standard(&[(0x40, CAP_ID_EXP, 0x0002), (0x60, CAP_ID_EXP, 0x0002)]);
        assert_eq!(inventory(&space, false), Err(CapabilityError::StandardMalformed));
        // An extended pointer below 0x100, and an extended loop.
        let space = root_port();
        space.set(0x148, u32::from(EXT_CAP_ID_ACS) | 1 << 16 | 0x80 << 20);
        assert_eq!(inventory(&space, true), Err(CapabilityError::ExtendedMalformed));
        space.set(0x148, u32::from(EXT_CAP_ID_ACS) | 1 << 16 | 0x100 << 20);
        assert_eq!(inventory(&space, true), Err(CapabilityError::Loop));
        // An absent function.
        let absent = Space::new();
        absent.set(STATUS_COMMAND, u32::MAX);
        assert_eq!(inventory(&absent, true), Err(CapabilityError::Absent));
    }

    #[test]
    fn a_conventional_function_has_no_extended_list_and_no_capabilities_is_fine() {
        let space = Space::new();
        assert_eq!(inventory(&space, true).unwrap().standard_count, 0);
        // QEMU's EDU: MSI only, conventional.
        let edu = Space::new();
        edu.standard(&[(0x40, CAP_ID_MSI, 0x0080)]);
        edu.set(0x100, u32::MAX);
        let caps = inventory(&edu, true).unwrap();
        assert!(caps.express.is_none() && caps.extended_count == 0 && !caps.extended_unreadable);
        assert_eq!(caps.msi.unwrap().vectors, 1);
    }

    #[test]
    fn names_cover_the_common_capabilities() {
        assert_eq!(standard_name(CAP_ID_EXP), "exp");
        assert_eq!(standard_name(0xee), "other");
        assert_eq!(extended_name(EXT_CAP_ID_DPC), "dpc");
        assert_eq!(extended_name(0x3ff), "other");
    }
}
