//! Pure ACPI SDT/RSDT/XSDT/MADT parsing; no_std and host-testable.
//! Firmware-provided lengths, alignment and checksums are never trusted.

pub const SDT_HEADER_LEN: usize = 36;
pub const MADT_FIXED_LEN: usize = SDT_HEADER_LEN + 8;
pub const IOMMU_TABLE_FIXED_LEN: usize = 48;
pub const MAX_SDT_LENGTH: usize = 1024 * 1024;
pub const MAX_ROOT_ENTRIES: usize = 256;
pub const MAX_MADT_PROCESSORS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableError {
    TooShort,
    InvalidLength,
    BadChecksum,
    WrongSignature,
    InvalidRootEntries,
    RootEntryLimit,
    DuplicateRootEntry,
    InvalidMadtEntry,
    InvalidDmar,
    AmbiguousDmarClaim,
    /// No remapping unit claims the queried device (ADR-0143).
    UnclaimedDevice,
    InvalidIvrs,
    AmbiguousIvrsClaim,
    DuplicateProcessorId,
    TooManyProcessors,
    InvalidTpm2,
    InvalidMcfg,
    InvalidHpet,
    /// A FACP table shorter than the ACPI 1.0 layout (ADR-0191).
    InvalidFadt,
}

/// The FADT's PM timer (ADR-0191). A child module so it reads `Sdt` the way
/// the other parsers here do.
#[path = "acpi_fadt.rs"]
pub mod fadt;

/// A checksummed ACPI table. Only `parse_sdt` builds one, so holding an
/// `Sdt` means its length and checksum were checked (ADR-0150).
pub struct Sdt<'a> {
    signature: [u8; 4],
    bytes: &'a [u8],
}

// Read by the boot walk, which the host checks do not build; they read
// the fields directly.
#[cfg(not(test))]
impl<'a> Sdt<'a> {
    pub const fn signature(&self) -> [u8; 4] {
        self.signature
    }

    /// The whole checksummed table, header included.
    pub const fn bytes(&self) -> &'a [u8] {
        self.bytes
    }
}

pub fn sdt_length(header: &[u8]) -> Result<usize, TableError> {
    if header.len() < SDT_HEADER_LEN {
        return Err(TableError::TooShort);
    }
    let length = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
    if !(SDT_HEADER_LEN..=MAX_SDT_LENGTH).contains(&length) {
        return Err(TableError::InvalidLength);
    }
    Ok(length)
}

pub fn parse_sdt(bytes: &[u8]) -> Result<Sdt<'_>, TableError> {
    let length = sdt_length(bytes)?;
    if bytes.len() < length {
        return Err(TableError::TooShort);
    }
    let bytes = &bytes[..length];
    if !crate_checksum(bytes) {
        return Err(TableError::BadChecksum);
    }
    Ok(Sdt {
        signature: bytes[0..4].try_into().unwrap(),
        bytes,
    })
}

fn crate_checksum(bytes: &[u8]) -> bool {
    bytes.iter().fold(0_u8, |a, &b| a.wrapping_add(b)) == 0
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tpm2Interface {
    Fifo { base: Option<u64> },
    Crb { control_area: u64 },
    Unsupported { start_method: u32 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tpm2Discovery {
    Absent,
    Declared(Tpm2Interface),
    Invalid,
    Ambiguous,
}

impl Tpm2Discovery {
    pub fn observe(&mut self, table: &Sdt<'_>) {
        *self = match *self {
            Self::Absent => match parse_tpm2(table) {
                Ok(interface) => Self::Declared(interface),
                Err(_) => Self::Invalid,
            },
            _ => Self::Ambiguous,
        };
    }
}

/// Parse the declared TPM 2.0 transport. A firmware address is descriptive
/// and confers no authority to map registers or trust persistent state.
pub fn parse_tpm2(table: &Sdt<'_>) -> Result<Tpm2Interface, TableError> {
    if table.signature != *b"TPM2" {
        return Err(TableError::WrongSignature);
    }
    let bytes = table.bytes;
    let prefix = bytes.get(..52).ok_or(TableError::TooShort)?;
    // TCG ACPI Table 7. Revision 4 uses a 12-byte parameter block when
    // supplied, while revisions 5 and 6 use 16 bytes before the event log.
    let log_offset = match prefix[8] {
        4 => 64,
        5 | 6 => 68,
        _ => return Err(TableError::InvalidTpm2),
    };
    if u16::from_le_bytes(prefix[36..38].try_into().unwrap()) > 1
        || prefix[38..40] != [0, 0]
    {
        return Err(TableError::InvalidTpm2);
    }
    let address = u64::from_le_bytes(prefix[40..48].try_into().unwrap());
    let start_method = u32::from_le_bytes(prefix[48..52].try_into().unwrap());
    if start_method == 0 {
        return Err(TableError::InvalidTpm2);
    }
    if !matches!(start_method, 6 | 7) {
        return Ok(Tpm2Interface::Unsupported { start_method });
    }
    match bytes.len() {
        52 => {}
        length if length == log_offset => {}
        length if length == log_offset + 12 => {
            let size = u32::from_le_bytes(bytes[log_offset..log_offset + 4].try_into().unwrap());
            let base = u64::from_le_bytes(bytes[log_offset + 4..].try_into().unwrap());
            if (size == 0) != (base == 0) || base.checked_add(u64::from(size)).is_none() {
                return Err(TableError::InvalidTpm2);
            }
        }
        _ => return Err(TableError::InvalidTpm2),
    }
    match start_method {
        6 if address == 0 => Ok(Tpm2Interface::Fifo { base: None }),
        6 if address % 4096 == 0 && address.checked_add(5 * 4096).is_some() => {
            Ok(Tpm2Interface::Fifo { base: Some(address) })
        }
        7 if address >= 4096 && address % 4 == 0 && address.checked_add(48).is_some() => {
            Ok(Tpm2Interface::Crb { control_area: address })
        }
        _ => Err(TableError::InvalidTpm2),
    }
}

/// Fixed length of the ACPI HPET description table (IA-PC HPET 1.0a, 3.2.4).
pub const HPET_TABLE_LEN: usize = 56;

/// One event timer block as the firmware declares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HpetTable {
    /// Physical base of the block's 1 KiB register window.
    pub base: u64,
    /// The block's general capabilities and ID register, low half, as the
    /// firmware copied it: 0:7 revision, 8:12 comparators minus one,
    /// 13 64-bit counter, 15 legacy replacement capable, 16:31 vendor.
    pub block_id: u32,
    pub sequence: u8,
    pub minimum_tick: u16,
}

#[cfg(any(test, feature = "hpet-ap-timer-smoke"))]
impl HpetTable {
    pub fn comparators(&self) -> u8 {
        ((self.block_id >> 8) & 0x1f) as u8 + 1
    }
    pub fn vendor(&self) -> u16 {
        (self.block_id >> 16) as u16
    }
}

/// The fields of an ACPI HPET table, decoded once for both readers.
/// Layout from the ACPI table definitions saved as
/// `refs/linux-v6.12/actbl1.h` (`struct acpi_table_hpet`, packed):
/// ID at 36, a Generic Address Structure at 40 (address space at 40,
/// 64-bit address at 44), sequence at 52, minimum tick at 53, flags
/// at 55; [`HPET_TABLE_LEN`] bytes. Decoding judges nothing beyond the
/// signature and the length; each reader applies its own policy.
struct HpetFields {
    address_space: u8,
    block: HpetTable,
}

/// The only place the HPET table's bytes are read.
fn decode_hpet(table: &Sdt<'_>) -> Result<HpetFields, TableError> {
    if table.signature != *b"HPET" {
        return Err(TableError::WrongSignature);
    }
    let bytes = table.bytes.get(..HPET_TABLE_LEN).ok_or(TableError::InvalidHpet)?;
    Ok(HpetFields {
        address_space: bytes[40],
        block: HpetTable {
            base: u64::from_le_bytes(bytes[44..52].try_into().unwrap()),
            block_id: u32::from_le_bytes(bytes[36..40].try_into().unwrap()),
            sequence: bytes[52],
            minimum_tick: u16::from_le_bytes(bytes[53..55].try_into().unwrap()),
        },
    })
}

/// Address space ID of system memory in a Generic Address Structure.
const GAS_SYSTEM_MEMORY: u8 = 0;

#[cfg(any(test, feature = "hpet-ap-timer-smoke"))]
/// Parse the HPET table. The register window must be in system memory
/// space (an HPET is never in I/O space), non-zero, page aligned so it can
/// be mapped alone, and inside the 52-bit physical address space; the block
/// ID must name a vendor and a revision.
///
/// Stricter than [`parse_hpet`], which only records a declared block's base
/// so its MMIO window can be fenced; this one is for programming the block.
/// Both read the table through [`decode_hpet`].
pub fn parse_hpet_timer_block(table: &Sdt<'_>) -> Result<HpetTable, TableError> {
    let HpetFields { address_space, block } = decode_hpet(table)?;
    let base = block.base;
    // x86-64 physical addresses are at most 52 bits wide.
    if address_space != GAS_SYSTEM_MEMORY || base == 0 || base % 4096 != 0 || base >= 1 << 52 {
        return Err(TableError::InvalidHpet);
    }
    let id = block.block_id;
    if id & 0xff == 0 || id >> 16 == 0 || id >> 16 == 0xffff {
        return Err(TableError::InvalidHpet);
    }
    Ok(block)
}

pub struct RootTable<'a> {
    bytes: &'a [u8],
    stride: usize,
}
impl<'a> RootTable<'a> {
    pub fn parse(table: &'a Sdt<'a>) -> Result<Self, TableError> {
        let stride = match &table.signature {
            b"XSDT" => 8,
            b"RSDT" => 4,
            _ => return Err(TableError::WrongSignature),
        };
        if (table.bytes.len() - SDT_HEADER_LEN) % stride != 0 {
            return Err(TableError::InvalidRootEntries);
        }
        let root = Self {
            bytes: &table.bytes[SDT_HEADER_LEN..],
            stride,
        };
        if root.len() > MAX_ROOT_ENTRIES {
            return Err(TableError::RootEntryLimit);
        }
        for index in 0..root.len() {
            let physical = root.physical_at(index).ok_or(TableError::InvalidRootEntries)?;
            if (0..index).any(|previous| root.physical_at(previous) == Some(physical)) {
                return Err(TableError::DuplicateRootEntry);
            }
        }
        Ok(root)
    }
    pub fn len(&self) -> usize {
        self.bytes.len() / self.stride
    }
    pub fn physical_at(&self, index: usize) -> Option<u64> {
        let start = index.checked_mul(self.stride)?;
        let end = start.checked_add(self.stride)?;
        let entry = self.bytes.get(start..end)?;
        Some(if self.stride == 8 {
            u64::from_le_bytes(entry.try_into().ok()?)
        } else {
            u32::from_le_bytes(entry.try_into().ok()?) as u64
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MadtSummary {
    pub local_apic_phys: u64,
    pub flags: u32,
    pub enabled_lapic: usize,
    pub enabled_x2apic: usize,
    pub online_capable: usize,
    pub io_apics: usize,
    pub entries: usize,
    /// Register addresses of the first [`MAX_RECORDED_IO_APICS`] I/O
    /// APICs, in table order.
    io_apic_bases: [u64; MAX_RECORDED_IO_APICS],
    /// Their I/O APIC IDs (byte 2 of the type-1 entry: Linux v6.12
    /// `struct acpi_madt_io_apic.id`, QEMU 8.2.2 `build_ioapic`).
    io_apic_ids: [u8; MAX_RECORDED_IO_APICS],
    /// Their first global system interrupt (bytes 8..12 of the type-1
    /// entry: Linux v6.12 `global_irq_base`, QEMU 8.2.2 `build_ioapic`
    /// "System Vector Base").
    io_apic_gsi_bases: [u32; MAX_RECORDED_IO_APICS],
    /// ISA interrupt source overrides (type 2, bus 0) as (source, GSI,
    /// MPS INTI flags), in table order (ADR-0188).
    isa_overrides: [(u8, u32, u16); MAX_ISA_OVERRIDES],
    isa_override_count: usize,
    /// An override this summary could not keep: more than
    /// [`MAX_ISA_OVERRIDES`], or one on a bus other than ISA (0).
    isa_overrides_incomplete: bool,
}

/// ISA interrupt source overrides kept; an ISA bus has 16 IRQs.
pub const MAX_ISA_OVERRIDES: usize = 16;

/// I/O APIC addresses kept for MMIO ownership checks.
pub const MAX_RECORDED_IO_APICS: usize = 16;

impl MadtSummary {
    /// Every I/O APIC's register address, or `None` when the table
    /// listed more than could be kept, so no check can be complete.
    pub fn io_apic_bases(&self) -> Option<&[u64]> {
        self.io_apic_bases.get(..self.io_apics)
    }

    /// Every I/O APIC's ID, in table order, or `None` when the table
    /// listed more than could be kept.
    pub fn io_apic_ids(&self) -> Option<&[u8]> {
        self.io_apic_ids.get(..self.io_apics)
    }

    /// The global system interrupt and MPS INTI flags that ISA `irq`
    /// arrives on (ADR-0188): the GSI of its one bus-0 interrupt source
    /// override, or `irq` itself with flags 0 (conforms to the ISA bus)
    /// when there is none, as Linux v6.12 assumes for an ISA IRQ the
    /// MADT does not override. `None` when the summary lost an override
    /// or lists two for `irq`, so the route cannot be known.
    // Read by the AMD-Vi (ADR-0188) and VT-d (ADR-0190) smokes and the
    // host tests.
    #[cfg(any(test, feature = "qemu-amdvi-smoke", feature = "qemu-iommu-smoke"))]
    pub fn isa_irq_route(&self, irq: u8) -> Option<(u32, u16)> {
        if self.isa_overrides_incomplete || irq >= 16 {
            return None;
        }
        let mut found = None;
        for &(source, gsi, flags) in &self.isa_overrides[..self.isa_override_count] {
            if source == irq {
                if found.is_some() {
                    return None;
                }
                found = Some((gsi, flags));
            }
        }
        Some(found.unwrap_or((u32::from(irq), 0)))
    }

    /// The I/O APIC that serves global system interrupt `gsi` as
    /// (table index, ID, register address, first GSI): the one with
    /// the highest first GSI at or below `gsi` (ADR-0188). Whether
    /// `gsi` is inside its redirection table is read from the I/O
    /// APIC's version register, not from the MADT. `None` when the
    /// MADT listed more I/O APICs than were kept, none starts at or
    /// below `gsi`, or two start at the same GSI.
    // Read by the AMD-Vi (ADR-0188) and VT-d (ADR-0190) smokes and the
    // host tests.
    #[cfg(any(test, feature = "qemu-amdvi-smoke", feature = "qemu-iommu-smoke"))]
    pub fn io_apic_for_gsi(&self, gsi: u32) -> Option<(usize, u8, u64, u32)> {
        let bases = self.io_apic_bases()?;
        let firsts = &self.io_apic_gsi_bases[..bases.len()];
        let first = firsts.iter().copied().filter(|&first| first <= gsi).max()?;
        let mut serving = firsts.iter().enumerate().filter(|&(_, &base)| base == first);
        let (index, _) = serving.next()?;
        if serving.next().is_some() {
            return None;
        }
        Some((index, self.io_apic_ids[index], bases[index], first))
    }
}

pub fn parse_madt(table: &Sdt<'_>) -> Result<MadtSummary, TableError> {
    if table.signature != *b"APIC" {
        return Err(TableError::WrongSignature);
    }
    let bytes = table.bytes;
    if bytes.len() < MADT_FIXED_LEN {
        return Err(TableError::TooShort);
    }
    let mut summary = MadtSummary {
        local_apic_phys: u64::from(u32::from_le_bytes(bytes[36..40].try_into().unwrap())),
        flags: u32::from_le_bytes(bytes[40..44].try_into().unwrap()),
        enabled_lapic: 0,
        enabled_x2apic: 0,
        online_capable: 0,
        io_apics: 0,
        entries: 0,
        io_apic_bases: [0; MAX_RECORDED_IO_APICS],
        io_apic_ids: [0; MAX_RECORDED_IO_APICS],
        io_apic_gsi_bases: [0; MAX_RECORDED_IO_APICS],
        isa_overrides: [(0, 0, 0); MAX_ISA_OVERRIDES],
        isa_override_count: 0,
        isa_overrides_incomplete: false,
    };
    let mut seen_address_override = false;
    let mut cursor = MADT_FIXED_LEN;
    let mut processor_ids = [0u32; MAX_MADT_PROCESSORS];
    let mut processor_id_count = 0;
    while cursor < bytes.len() {
        if bytes.len() - cursor < 2 {
            return Err(TableError::InvalidMadtEntry);
        }
        let kind = bytes[cursor];
        let length = bytes[cursor + 1] as usize;
        if length < 2 || length > bytes.len() - cursor {
            return Err(TableError::InvalidMadtEntry);
        }
        let entry = &bytes[cursor..cursor + length];
        match kind {
            0 => {
                if length < 8 {
                    return Err(TableError::InvalidMadtEntry);
                }
                let flags = u32::from_le_bytes(entry[4..8].try_into().unwrap());
                if flags & 1 != 0 {
                    register_processor_id(
                        &mut processor_ids,
                        &mut processor_id_count,
                        u32::from(entry[3]),
                    )?;
                    summary.enabled_lapic += 1;
                } else if flags & 2 != 0 {
                    summary.online_capable += 1;
                }
            }
            1 => {
                if length < 12 {
                    return Err(TableError::InvalidMadtEntry);
                }
                if let Some(slot) = summary.io_apic_bases.get_mut(summary.io_apics) {
                    *slot = u64::from(u32::from_le_bytes(entry[4..8].try_into().unwrap()));
                    summary.io_apic_ids[summary.io_apics] = entry[2];
                    summary.io_apic_gsi_bases[summary.io_apics] =
                        u32::from_le_bytes(entry[8..12].try_into().unwrap());
                }
                summary.io_apics += 1;
            }
            2 => {
                // Interrupt source override (Linux v6.12
                // `struct acpi_madt_interrupt_override`: bus, source,
                // global_irq, inti_flags; 10 bytes).
                if length < 10 {
                    return Err(TableError::InvalidMadtEntry);
                }
                let override_entry = (
                    entry[3],
                    u32::from_le_bytes(entry[4..8].try_into().unwrap()),
                    u16::from_le_bytes(entry[8..10].try_into().unwrap()),
                );
                match summary.isa_overrides.get_mut(summary.isa_override_count) {
                    Some(slot) if entry[2] == 0 => {
                        *slot = override_entry;
                        summary.isa_override_count += 1;
                    }
                    _ => summary.isa_overrides_incomplete = true,
                }
            }
            5 => {
                if length < 12 || entry[2..4] != [0, 0] || seen_address_override {
                    return Err(TableError::InvalidMadtEntry);
                }
                let address = u64::from_le_bytes(entry[4..12].try_into().unwrap());
                if address == 0 || address & 0xfff != 0 {
                    return Err(TableError::InvalidMadtEntry);
                }
                summary.local_apic_phys = address;
                seen_address_override = true;
            }
            9 => {
                if length < 16 {
                    return Err(TableError::InvalidMadtEntry);
                }
                let flags = u32::from_le_bytes(entry[8..12].try_into().unwrap());
                if flags & 1 != 0 {
                    register_processor_id(
                        &mut processor_ids,
                        &mut processor_id_count,
                        u32::from_le_bytes(entry[4..8].try_into().unwrap()),
                    )?;
                    summary.enabled_x2apic += 1;
                } else if flags & 2 != 0 {
                    summary.online_capable += 1;
                }
            }
            _ => {} // Unknown ACPI subtable types are forward-compatible.
        }
        summary.entries += 1;
        cursor += length;
    }
    if summary.local_apic_phys == 0 || summary.local_apic_phys & 0xfff != 0 {
        return Err(TableError::InvalidMadtEntry);
    }
    Ok(summary)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmarSummary {
    pub host_address_width: u8,
    pub interrupt_remapping_supported: bool,
    pub structures: usize,
    pub remapping_units: usize,
    pub reserved_regions: usize,
    pub device_scopes: usize,
}

pub const MAX_DMAR_PATH_DEPTH: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmarPathEntry {
    pub device: u8,
    pub function: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmarDeviceScope {
    pub scope_type: u8,
    pub enumeration_id: u8,
    pub start_bus: u8,
    pub path: [DmarPathEntry; MAX_DMAR_PATH_DEPTH],
    pub path_length: usize,
}

pub struct DmarScopeIter<'a> {
    bytes: &'a [u8],
    cursor: usize,
}

impl Iterator for DmarScopeIter<'_> {
    type Item = Result<DmarDeviceScope, TableError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.cursor == self.bytes.len() {
            return None;
        }
        let remaining = self.bytes.len() - self.cursor;
        if remaining < 8 {
            self.cursor = self.bytes.len();
            return Some(Err(TableError::InvalidDmar));
        }
        let scope = &self.bytes[self.cursor..];
        let length = usize::from(scope[1]);
        if !(8..=remaining).contains(&length)
            || (length - 6) % 2 != 0
            || !(1..=5).contains(&scope[0])
            || scope[2..4] != [0, 0]
        {
            self.cursor = self.bytes.len();
            return Some(Err(TableError::InvalidDmar));
        }
        let path_length = (length - 6) / 2;
        if path_length > MAX_DMAR_PATH_DEPTH {
            self.cursor = self.bytes.len();
            return Some(Err(TableError::InvalidDmar));
        }
        let mut path = [DmarPathEntry {
            device: 0,
            function: 0,
        }; MAX_DMAR_PATH_DEPTH];
        for (index, entry) in scope[6..length].chunks_exact(2).enumerate() {
            let device = entry[0];
            let function = entry[1];
            if device >= 32 || function >= 8 {
                self.cursor = self.bytes.len();
                return Some(Err(TableError::InvalidDmar));
            }
            path[index] = DmarPathEntry { device, function };
        }
        self.cursor += length;
        Some(Ok(DmarDeviceScope {
            scope_type: scope[0],
            enumeration_id: scope[4],
            start_bus: scope[5],
            path,
            path_length,
        }))
    }
}

#[derive(Clone, Copy)]
pub struct DmarUnit<'a> {
    segment: u16,
    register_base: u64,
    include_all_pci_devices: bool,
    scope_bytes: &'a [u8],
}

// Read by the boot walk; the host tests read the fields directly.
impl DmarUnit<'_> {
    pub const fn segment(&self) -> u16 {
        self.segment
    }

    pub const fn register_base(&self) -> u64 {
        self.register_base
    }

    // Only the boot walk asks; the host checks read the field.
    #[cfg(not(test))]
    pub const fn include_all_pci_devices(&self) -> bool {
        self.include_all_pci_devices
    }

    pub fn scopes(&self) -> DmarScopeIter<'_> {
        DmarScopeIter {
            bytes: self.scope_bytes,
            cursor: 0,
        }
    }
}

/// How a DMAR remapping unit claims one PCI function. Read by the
/// boot DMA isolation map (ADR-0319). An ACPI claim is a firmware
/// assertion, not isolation proof — see `dmar_isolation_group`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DmarClaimKind {
    /// A single-hop endpoint scope (type 1, path length 1) on the
    /// device's segment and start bus naming this exact
    /// device/function. Multi-hop endpoint scopes describe
    /// devices behind bridges and cannot be matched to a BDF
    /// without PCI bridge ancestry, so they never claim here.
    Endpoint,
    /// The unit's include-all flag claims every PCI device no
    /// scope lists (ACPI DMAR DRHD flag semantics).
    IncludeAll,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DmarClaim {
    segment: u16,
    register_base: u64,
    kind: DmarClaimKind,
}

/// Maximum endpoint-claimed devices enumerated for one unit.
/// Larger firmware groups fail closed (`InvalidDmar`) rather
/// than truncating isolation evidence.
pub const MAX_DMAR_GROUP_DEVICES: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DmarIsolationGroup {
    claim: DmarClaim,
    /// Single-hop endpoint-claimed `(bus, device, function)`
    /// triples of the claiming unit, in firmware scope order,
    /// deduplicated. Only `members[..member_count]` are valid;
    /// the rest is 0xFF padding (never a real BDF). For an
    /// `IncludeAll` claim this is empty: the queried device is
    /// unscoped, so its true group is every unscoped device in
    /// the segment — not enumerable here.
    members: [(u8, u8, u8); MAX_DMAR_GROUP_DEVICES],
    member_count: usize,
    /// True only when `members` enumerates the complete
    /// isolation group: an `Endpoint` claim whose unit carries
    /// no sub-hierarchy scope, no multi-hop endpoint scope, no
    /// other-scope-type devices, and no include-all flag (each
    /// would add unenumerated group members). `member_count`
    /// must never be consumed as `group_checked` unless this is
    /// true and every member was also hardware-audited.
    group_complete: bool,
}

// Read by the boot walk and the DMA validators; built only by the
// resolvers in this module (ADR-0151). Host tests in sibling
// modules build fixtures through the cfg(test) constructors.
impl DmarClaim {
    pub const fn segment(&self) -> u16 {
        self.segment
    }

    pub const fn register_base(&self) -> u64 {
        self.register_base
    }

    pub const fn kind(&self) -> DmarClaimKind {
        self.kind
    }

    #[cfg(test)]
    pub(crate) const fn for_test(segment: u16, register_base: u64, kind: DmarClaimKind) -> Self {
        Self { segment, register_base, kind }
    }
}

// Read by the boot walk and the DMA validators; built only by the
// resolvers in this module (ADR-0151). Host tests in sibling
// modules build fixtures through the cfg(test) constructors.
impl DmarIsolationGroup {
    pub const fn claim(&self) -> DmarClaim {
        self.claim
    }

    pub const fn members(&self) -> &[(u8, u8, u8); MAX_DMAR_GROUP_DEVICES] {
        &self.members
    }

    pub const fn member_count(&self) -> usize {
        self.member_count
    }

    pub const fn group_complete(&self) -> bool {
        self.group_complete
    }

    #[cfg(test)]
    pub(crate) const fn for_test(
        claim: DmarClaim,
        members: [(u8, u8, u8); MAX_DMAR_GROUP_DEVICES],
        member_count: usize,
        group_complete: bool,
    ) -> Self {
        Self { claim, members, member_count, group_complete }
    }
}

/// Resolve the DMAR remapping unit claiming one PCI function in
/// `segment` and enumerate that unit's endpoint-claimed group.
///
/// Matching is deliberately narrow — an ACPI claim is a firmware
/// assertion, not isolation proof, and a future `GateCounts`
/// producer must still verify PCI bridge topology and per-member
/// hardware state before counting anything:
///
/// - Only single-hop endpoint scopes (type 1, path length 1) in
///   the queried segment on the start bus claim a device, by
///   exact device/function. Multi-hop endpoint scopes name
///   devices behind bridges whose downstream buses ACPI alone
///   cannot resolve; they never claim here and add no members.
/// - Sub-hierarchy scopes (type 2) are *unresolvable* from ACPI
///   alone (membership below the bridge needs PCI topology).
///   Their presence on the queried bus in the queried segment
///   blocks every weaker outcome (include-all or unclaimed)
///   with `AmbiguousDmarClaim`, and makes an endpoint winner's
///   group enumeration incomplete. An explicit endpoint claim
///   still wins over sub-hierarchy presence.
/// - Include-all units claim whatever no endpoint scope claims,
///   per DRHD flag semantics.
///
/// Two same-segment units endpoint-claiming one device, or two
/// include-all units, return `AmbiguousDmarClaim`. Malformed
/// units/scopes fail the resolution closed (an earlier ambiguity
/// decision may return first — both outcomes are errors, never
/// claims). Unclaimed devices return `Ok(None)`.
pub fn dmar_isolation_group<'a>(
    units: impl Iterator<Item = Result<DmarUnit<'a>, TableError>>,
    segment: u16,
    bus: u8,
    device: u8,
    function: u8,
) -> Result<Option<DmarIsolationGroup>, TableError> {
    if device >= 32 || function >= 8 {
        return Err(TableError::InvalidDmar);
    }
    let mut winner: Option<DmarIsolationGroup> = None;
    let mut winner_overflow = false;
    let mut saw_subhierarchy_same_bus = false;
    for unit in units {
        let unit = unit?;
        // Every scope is parse-validated (malformed firmware fails
        // the whole resolution), but only same-segment units can
        // claim or contribute members.
        let same_segment = unit.segment == segment;
        let mut members = [(u8::MAX, u8::MAX, u8::MAX); MAX_DMAR_GROUP_DEVICES];
        let mut member_count = 0usize;
        let mut overflow = false;
        let mut endpoint_claim = false;
        // Anything in this unit that could add group members the
        // single-hop enumeration cannot list: sub-hierarchy
        // scopes, multi-hop endpoint scopes, other scope types,
        // or the include-all flag (unscoped devices join too).
        let mut enumeration_incomplete = unit.include_all_pci_devices;
        for scope in unit.scopes() {
            let scope = scope?;
            match scope.scope_type {
                2 => {
                    if scope.path_length == 0 {
                        return Err(TableError::InvalidDmar);
                    }
                    enumeration_incomplete = true;
                    if same_segment && scope.start_bus == bus {
                        saw_subhierarchy_same_bus = true;
                    }
                }
                1 => {
                    if scope.path_length == 0 {
                        return Err(TableError::InvalidDmar);
                    }
                    // Only single-hop endpoint scopes name a full
                    // BDF resolvable from ACPI alone; multi-hop
                    // scopes describe devices behind bridges and
                    // make this unit's enumeration incomplete.
                    if scope.path_length != 1 {
                        enumeration_incomplete = true;
                        continue;
                    }
                    if !same_segment {
                        continue;
                    }
                    let only = scope.path[0];
                    let member = (scope.start_bus, only.device, only.function);
                    if !members[..member_count].contains(&member) {
                        if member_count == MAX_DMAR_GROUP_DEVICES {
                            overflow = true;
                        } else {
                            members[member_count] = member;
                            member_count += 1;
                        }
                    }
                    if scope.start_bus == bus
                        && only.device == device
                        && only.function == function
                    {
                        endpoint_claim = true;
                    }
                }
                // IOAPIC/HPET/ACPI-namespace scopes (types 3-5)
                // and any future types: parse-validated above, but
                // their devices are not enumerable here.
                _ => {
                    enumeration_incomplete = true;
                }
            }
        }
        if !same_segment {
            continue;
        }
        let (kind, group) = if endpoint_claim {
            (
                DmarClaimKind::Endpoint,
                DmarIsolationGroup {
                    claim: DmarClaim {
                        segment: unit.segment,
                        register_base: unit.register_base,
                        kind: DmarClaimKind::Endpoint,
                    },
                    members,
                    member_count,
                    group_complete: !enumeration_incomplete,
                },
            )
        } else if unit.include_all_pci_devices {
            (
                DmarClaimKind::IncludeAll,
                DmarIsolationGroup {
                    claim: DmarClaim {
                        segment: unit.segment,
                        register_base: unit.register_base,
                        kind: DmarClaimKind::IncludeAll,
                    },
                    members: [(u8::MAX, u8::MAX, u8::MAX); MAX_DMAR_GROUP_DEVICES],
                    member_count: 0,
                    group_complete: false,
                },
            )
        } else {
            continue;
        };
        match &winner {
            None => {
                winner = Some(group);
                winner_overflow = overflow;
            }
            Some(existing) => {
                let existing_strong =
                    existing.claim.kind == DmarClaimKind::Endpoint;
                let new_strong = kind == DmarClaimKind::Endpoint;
                if existing_strong && new_strong {
                    return Err(TableError::AmbiguousDmarClaim);
                }
                if existing_strong {
                    // Include-all yields to endpoint claims.
                    continue;
                }
                if new_strong {
                    winner = Some(group);
                    winner_overflow = overflow;
                } else {
                    // Two include-all units both claim everything.
                    return Err(TableError::AmbiguousDmarClaim);
                }
            }
        }
    }
    // The enumeration cap binds the winning group only; losing
    // units with oversized scope lists do not poison resolution.
    if winner_overflow
        && winner
            .as_ref()
            .is_some_and(|g| g.claim.kind == DmarClaimKind::Endpoint)
    {
        return Err(TableError::InvalidDmar);
    }
    // Unresolved sub-hierarchy presence blocks include-all and
    // unclaimed outcomes; an explicit endpoint claim still wins.
    match winner {
        Some(group) if group.claim.kind == DmarClaimKind::Endpoint => Ok(Some(group)),
        _ if saw_subhierarchy_same_bus => Err(TableError::AmbiguousDmarClaim),
        other => Ok(other),
    }
}

/// How the firmware tables tie an endpoint to its translating unit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TranslationClaim {
    /// A DMAR single-hop endpoint scope names the device.
    DmarEndpoint,
    /// No endpoint scope names it; the segment's include-all unit
    /// translates it.
    DmarIncludeAll,
    /// A PCI sub-hierarchy scope names the bridge above it (ADR-0608).
    #[cfg(any(test, protected_desktop))]
    DmarSubHierarchy,
    /// An IVHD select, range, alias or special entry names the
    /// requester ID.
    IvrsSpecific,
    /// Only an IVHD type-0x01 (all devices) entry covers it.
    IvrsAll,
}

/// One PCI function and the IOMMU unit that translates it, as resolved
/// by [`dmar_translated_endpoint`] or [`ivrs_translated_endpoint`] from
/// the firmware tables (ADR-0143, ADR-0144).
/// Fields are private: a DMA domain is bound to a unit only through
/// this resolution, never through a base address a caller names.
/// Resolution is not isolation proof (see [`dmar_isolation_group`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TranslatedEndpoint {
    segment: u16,
    bus: u8,
    device: u8,
    function: u8,
    unit_base: u64,
    claim: TranslationClaim,
    // Firmware enumeration only; never a hardware group audit or DMA proof.
    firmware_group: (bool, usize),
}

impl TranslatedEndpoint {
    pub const fn segment(&self) -> u16 {
        self.segment
    }

    pub const fn bus(&self) -> u8 {
        self.bus
    }

    pub const fn device(&self) -> u8 {
        self.device
    }

    pub const fn function(&self) -> u8 {
        self.function
    }

    pub const fn unit_base(&self) -> u64 {
        self.unit_base
    }

    /// Read by the boot DMA isolation map (ADR-0319), the QEMU VT-d
    /// smoke (endpoint claims only) and the host tests; production has
    /// no DMA-domain caller yet.
    pub const fn claim(&self) -> TranslationClaim {
        self.claim
    }

    /// Whether firmware enumerated the whole claimed group and its member
    /// count. This is diagnostic metadata, not hardware isolation evidence.
    pub const fn firmware_group(&self) -> (bool, usize) {
        self.firmware_group
    }

    /// Host-test fixture for the DMA policy state machine.
    #[cfg(test)]
    pub(crate) fn host_test_fixture(
        segment: u16,
        bus: u8,
        device: u8,
        function: u8,
        unit_base: u64,
    ) -> Self {
        Self { segment, bus, device, function, unit_base, claim: TranslationClaim::DmarEndpoint,
            firmware_group: (false, 0) }
    }

    /// Host-test fixture for an endpoint an IVHD entry names (AMD-Vi).
    #[cfg(test)]
    pub(crate) fn host_test_fixture_amdvi(
        segment: u16,
        bus: u8,
        device: u8,
        function: u8,
        unit_base: u64,
    ) -> Self {
        Self { segment, bus, device, function, unit_base, claim: TranslationClaim::IvrsSpecific,
            firmware_group: (false, 0) }
    }
}

/// Resolve the VT-d unit that translates one PCI function, with the
/// same narrow, fail-closed rules as [`dmar_isolation_group`]: an
/// ambiguous or malformed claim is an error, and an unclaimed device is
/// [`TableError::UnclaimedDevice`].
pub fn dmar_translated_endpoint<'a>(
    units: impl Iterator<Item = Result<DmarUnit<'a>, TableError>>,
    segment: u16,
    bus: u8,
    device: u8,
    function: u8,
) -> Result<TranslatedEndpoint, TableError> {
    let group = dmar_isolation_group(units, segment, bus, device, function)?
        .ok_or(TableError::UnclaimedDevice)?;
    let claim = group.claim();
    if claim.segment() != segment
        || claim.register_base() == 0
        || claim.register_base() & 0xfff != 0
    {
        return Err(TableError::InvalidDmar);
    }
    Ok(TranslatedEndpoint {
        segment,
        bus,
        device,
        function,
        unit_base: claim.register_base(),
        firmware_group: (group.group_complete(), group.member_count()),
        claim: match claim.kind() {
            DmarClaimKind::Endpoint => TranslationClaim::DmarEndpoint,
            DmarClaimKind::IncludeAll => TranslationClaim::DmarIncludeAll,
        },
    })
}

/// Resolve the VT-d unit that translates a function below a bridge through
/// a PCI sub-hierarchy scope (VT-d specification, DMA Remapping Hardware
/// Unit Definition, scope type 2: the bridge and every device below it).
/// `below(bus, device, function)` gives the secondary and subordinate bus of
/// the bridge there, if one answers. Fail-closed: only scopes of one hop
/// resolve; a longer one in the segment, or two units whose bridges reach the
/// function's bus, is [`TableError::AmbiguousDmarClaim`]; none is
/// [`TableError::UnclaimedDevice`]. An endpoint scope naming the function
/// itself is [`dmar_translated_endpoint`]'s, and wins over this.
#[cfg(any(test, protected_desktop))]
pub fn dmar_subhierarchy_endpoint<'a>(
    units: impl Iterator<Item = Result<DmarUnit<'a>, TableError>>,
    segment: u16,
    (bus, device, function): (u8, u8, u8),
    below: impl Fn(u8, u8, u8) -> Option<(u8, u8)>,
) -> Result<TranslatedEndpoint, TableError> {
    if device >= 32 || function >= 8 {
        return Err(TableError::InvalidDmar);
    }
    let mut claimed = None;
    for unit in units {
        let unit = unit?;
        for scope in unit.scopes() {
            let scope = scope?;
            if unit.segment != segment || scope.scope_type != 2 {
                continue;
            }
            if scope.path_length != 1 {
                return Err(TableError::AmbiguousDmarClaim);
            }
            let hop = scope.path[0];
            let reaches = below(scope.start_bus, hop.device, hop.function)
                .is_some_and(|(secondary, subordinate)| secondary <= bus && bus <= subordinate);
            if reaches {
                if claimed.is_some_and(|base| base != unit.register_base) {
                    return Err(TableError::AmbiguousDmarClaim);
                }
                claimed = Some(unit.register_base);
            }
        }
    }
    let unit_base = claimed.ok_or(TableError::UnclaimedDevice)?;
    if unit_base == 0 || unit_base & 0xfff != 0 {
        return Err(TableError::InvalidDmar);
    }
    Ok(TranslatedEndpoint {
        segment,
        bus,
        device,
        function,
        unit_base,
        firmware_group: (false, 0),
        claim: TranslationClaim::DmarSubHierarchy,
    })
}

/// Resolve the AMD-Vi unit that translates one PCI function from the
/// IVRS hardware blocks, with the fail-closed rules of
/// [`ivrs_isolation_group`] (ADR-0144). An unclaimed requester is
/// [`TableError::UnclaimedDevice`].
pub fn ivrs_translated_endpoint<'a>(
    blocks: impl Iterator<Item = Result<IvrsHardwareBlock<'a>, TableError>>,
    segment: u16,
    bus: u8,
    device: u8,
    function: u8,
) -> Result<TranslatedEndpoint, TableError> {
    if device >= 32 || function >= 8 {
        return Err(TableError::InvalidIvrs);
    }
    let requester = (u16::from(bus) << 8) | (u16::from(device) << 3) | u16::from(function);
    let group = ivrs_isolation_group(blocks, segment, requester)?
        .ok_or(TableError::UnclaimedDevice)?;
    let claim = group.claim();
    if claim.segment() != segment
        || claim.register_base() == 0
        || claim.register_base() & 0xfff != 0
    {
        return Err(TableError::InvalidIvrs);
    }
    Ok(TranslatedEndpoint {
        segment,
        bus,
        device,
        function,
        unit_base: claim.register_base(),
        firmware_group: (group.group_complete(), group.member_count()),
        claim: match claim.kind() {
            IvrsClaimKind::Specific => TranslationClaim::IvrsSpecific,
            IvrsClaimKind::All => TranslationClaim::IvrsAll,
        },
    })
}

pub struct DmarUnitIter<'a> {
    bytes: &'a [u8],
    cursor: usize,
}

impl<'a> Iterator for DmarUnitIter<'a> {
    type Item = Result<DmarUnit<'a>, TableError>;

    fn next(&mut self) -> Option<Self::Item> {
        while self.cursor < self.bytes.len() {
            let remaining = self.bytes.len() - self.cursor;
            if remaining < 4 {
                self.cursor = self.bytes.len();
                return Some(Err(TableError::InvalidDmar));
            }
            let structure = &self.bytes[self.cursor..];
            let kind = u16::from_le_bytes([structure[0], structure[1]]);
            let length = usize::from(u16::from_le_bytes([structure[2], structure[3]]));
            if length < 4 || length > remaining {
                self.cursor = self.bytes.len();
                return Some(Err(TableError::InvalidDmar));
            }
            self.cursor += length;
            if kind != 0 {
                continue;
            }
            if length < 16 || structure[4] & !1 != 0 || structure[5] != 0 {
                self.cursor = self.bytes.len();
                return Some(Err(TableError::InvalidDmar));
            }
            let scope_bytes = &structure[16..length];
            if count_dmar_scopes(scope_bytes, 0).is_err() {
                self.cursor = self.bytes.len();
                return Some(Err(TableError::InvalidDmar));
            }
            return Some(Ok(DmarUnit {
                segment: u16::from_le_bytes([structure[6], structure[7]]),
                register_base: u64::from_le_bytes(structure[8..16].try_into().unwrap()),
                include_all_pci_devices: structure[4] & 1 != 0,
                scope_bytes,
            }));
        }
        None
    }
}

pub fn dmar_units<'a>(table: &Sdt<'a>) -> Result<DmarUnitIter<'a>, TableError> {
    parse_dmar(table)?;
    Ok(DmarUnitIter {
        bytes: &table.bytes[IOMMU_TABLE_FIXED_LEN..],
        cursor: 0,
    })
}

/// Memory the firmware keeps for devices' own DMA (a DMAR RMRR: VT-d
/// specification 8.4), and which devices use it (ADR-0603).
#[derive(Clone, Copy)]
pub struct DmarReserved<'a> {
    pub segment: u16,
    pub base: u64,
    /// The last byte.
    pub end: u64,
    scope_bytes: &'a [u8],
}

impl DmarReserved<'_> {
    pub fn scopes(&self) -> DmarScopeIter<'_> {
        DmarScopeIter { bytes: self.scope_bytes, cursor: 0 }
    }
}

pub struct DmarReservedIter<'a> {
    bytes: &'a [u8],
    cursor: usize,
}

impl<'a> Iterator for DmarReservedIter<'a> {
    type Item = DmarReserved<'a>;

    /// The table was read whole by `parse_dmar` first: every structure's
    /// bounds and scopes are known to hold.
    fn next(&mut self) -> Option<Self::Item> {
        while self.cursor + 4 <= self.bytes.len() {
            let structure = &self.bytes[self.cursor..];
            let kind = u16::from_le_bytes([structure[0], structure[1]]);
            let length = usize::from(u16::from_le_bytes([structure[2], structure[3]]));
            if length < 4 || length > structure.len() {
                return None;
            }
            self.cursor += length;
            if kind != 1 || length < 24 {
                continue;
            }
            return Some(DmarReserved {
                segment: u16::from_le_bytes([structure[6], structure[7]]),
                base: u64::from_le_bytes(structure[8..16].try_into().unwrap()),
                end: u64::from_le_bytes(structure[16..24].try_into().unwrap()),
                scope_bytes: &structure[24..length],
            });
        }
        None
    }
}

/// The reserved memory regions of one DMAR, after the whole table is read.
pub fn dmar_reserved<'a>(table: &Sdt<'a>) -> Result<DmarReservedIter<'a>, TableError> {
    parse_dmar(table)?;
    Ok(DmarReservedIter { bytes: &table.bytes[IOMMU_TABLE_FIXED_LEN..], cursor: 0 })
}

/// I/O APIC device scopes kept from one DMAR.
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub const MAX_DMAR_IOAPIC_SCOPES: usize = 16;

/// Where a DMAR places one I/O APIC (ADR-0190): the remapping unit
/// that serves it and the source-id its interrupt requests carry
/// (bus << 8 | device << 3 | function), as Linux v6.12
/// `ir_parse_one_ioapic_scope` and `set_ioapic_sid` read it.
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmarIoApicSource {
    pub segment: u16,
    pub register_base: u64,
    pub source_id: u16,
}

/// Why no source-id could be given for an I/O APIC.
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmarIoApicError {
    /// The DMAR listed more I/O APIC scopes than were kept, so a
    /// second scope for the same I/O APIC could be among those lost.
    Incomplete,
    /// No I/O APIC scope names this enumeration id.
    NotListed,
    /// Two scopes name it, on one unit or on two.
    Duplicate,
    /// Its path crosses a bridge. Linux reads each bridge's secondary
    /// bus number from configuration space to find the final bus;
    /// this table-only resolver does not, and refuses instead.
    BridgedPath,
}

#[cfg(any(test, feature = "qemu-iommu-smoke"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DmarIoApicScope {
    enumeration_id: u8,
    source: DmarIoApicSource,
    bridged: bool,
}

/// Every I/O APIC device scope (type 3) of a DMAR, in table order.
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmarIoApicScopes {
    scopes: [Option<DmarIoApicScope>; MAX_DMAR_IOAPIC_SCOPES],
    count: usize,
    incomplete: bool,
}

/// ACPI DMAR device scope type 3 (Linux v6.12 `actbl1.h`
/// `ACPI_DMAR_SCOPE_TYPE_IOAPIC`).
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
const DMAR_SCOPE_TYPE_IOAPIC: u8 = 3;

/// Collect the I/O APIC scopes of every DRHD (ADR-0190). The scope's
/// enumeration id is the I/O APIC's MADT id; a single-entry path gives
/// the source-id directly from the scope's start bus and that entry
/// (QEMU 8.2.2 `build_dmar_q35`: bus 0xff, device 0, function 0 for
/// `Q35_PSEUDO_DEVFN_IOAPIC`). A malformed scope fails the whole table.
// Read by the VT-d smoke (ADR-0190) and the host tests.
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub fn dmar_ioapic_scopes(units: DmarUnitIter<'_>) -> Result<DmarIoApicScopes, TableError> {
    let mut found = DmarIoApicScopes {
        scopes: [None; MAX_DMAR_IOAPIC_SCOPES],
        count: 0,
        incomplete: false,
    };
    for unit in units {
        let unit = unit?;
        for scope in unit.scopes() {
            let scope = scope?;
            if scope.scope_type != DMAR_SCOPE_TYPE_IOAPIC {
                continue;
            }
            let Some(&last) = scope.path_length.checked_sub(1).and_then(|index| scope.path.get(index))
            else {
                return Err(TableError::InvalidDmar);
            };
            let entry = DmarIoApicScope {
                enumeration_id: scope.enumeration_id,
                source: DmarIoApicSource {
                    segment: unit.segment(),
                    register_base: unit.register_base(),
                    source_id: (u16::from(scope.start_bus) << 8)
                        | (u16::from(last.device) << 3)
                        | u16::from(last.function),
                },
                bridged: scope.path_length != 1,
            };
            match found.scopes.get_mut(found.count) {
                Some(slot) => {
                    *slot = Some(entry);
                    found.count += 1;
                }
                None => found.incomplete = true,
            }
        }
    }
    Ok(found)
}

#[cfg(any(test, feature = "qemu-iommu-smoke"))]
impl DmarIoApicScopes {
    /// The unit and source-id of the I/O APIC whose MADT id is
    /// `ioapic_id`: exactly one scope must name it, with a one-entry
    /// path, and none may have been lost.
    pub fn source_for(&self, ioapic_id: u8) -> Result<DmarIoApicSource, DmarIoApicError> {
        if self.incomplete {
            return Err(DmarIoApicError::Incomplete);
        }
        let mut named = self.scopes[..self.count]
            .iter()
            .flatten()
            .filter(|scope| scope.enumeration_id == ioapic_id);
        let scope = named.next().ok_or(DmarIoApicError::NotListed)?;
        if named.next().is_some() {
            return Err(DmarIoApicError::Duplicate);
        }
        if scope.bridged {
            return Err(DmarIoApicError::BridgedPath);
        }
        Ok(scope.source)
    }

    /// I/O APIC scopes kept.
    pub const fn len(&self) -> usize {
        self.count
    }
}

fn count_dmar_scopes(bytes: &[u8], mut cursor: usize) -> Result<usize, TableError> {
    let mut count = 0;
    while cursor < bytes.len() {
        if bytes.len() - cursor < 2 {
            return Err(TableError::InvalidDmar);
        }
        let length = usize::from(bytes[cursor + 1]);
        if length < 8 || length > bytes.len() - cursor || (length - 6) % 2 != 0 {
            return Err(TableError::InvalidDmar);
        }
        cursor += length;
        count += 1;
    }
    Ok(count)
}

/// Regions kept from one MCFG table.
pub const MAX_ECAM_REGIONS: usize = 8;
const MCFG_FIXED_LEN: usize = SDT_HEADER_LEN + 8;
const MCFG_ENTRY_LEN: usize = 16;
/// Each bus takes 1 MiB of enhanced configuration space: bus number
/// at bit 20, device/function at bit 12, a 4 KiB function window
/// (QEMU v8.2.2 `pcie_host.h`, `PCIE_MMCFG_*`).
const ECAM_BUS_SHIFT: u32 = 20;
const ECAM_DEVFN_SHIFT: u32 = 12;
/// Highest physical address bit the parser accepts (x86-64 MAXPHYADDR
/// is at most 52).
const ECAM_ADDRESS_LIMIT: u64 = 1 << 52;

/// One MCFG allocation: enhanced configuration space for buses
/// `start_bus..=end_bus` of `segment`, at `base` for bus 0.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EcamRegion {
    pub base: u64,
    pub segment: u16,
    pub start_bus: u8,
    pub end_bus: u8,
}

impl EcamRegion {
    const EMPTY: Self = Self { base: 0, segment: 0, start_bus: 0, end_bus: 0 };

    /// Physical span covering `start_bus..=end_bus`.
    pub fn span(&self) -> (u64, u64) {
        let start = self.base + (u64::from(self.start_bus) << ECAM_BUS_SHIFT);
        let end = self.base + ((u64::from(self.end_bus) + 1) << ECAM_BUS_SHIFT);
        (start, end)
    }

    /// Physical address of a dword in one function's 4 KiB window,
    /// or `None` outside this region or for a bad device, function or
    /// offset.
    pub fn config_address(&self, segment: u16, bus: u8, device: u8, function: u8, offset: u16) -> Option<u64> {
        if segment != self.segment
            || bus < self.start_bus
            || bus > self.end_bus
            || device > 31
            || function > 7
            || offset > 0xffc
            || offset & 3 != 0
        {
            return None;
        }
        let devfn = (u64::from(device) << 3) | u64::from(function);
        Some(self.base + (u64::from(bus) << ECAM_BUS_SHIFT) + (devfn << ECAM_DEVFN_SHIFT) + u64::from(offset))
    }
}

/// MCFG allocations, in table order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct McfgSummary {
    regions: [EcamRegion; MAX_ECAM_REGIONS],
    count: usize,
}

impl McfgSummary {
    pub fn regions(&self) -> &[EcamRegion] {
        &self.regions[..self.count]
    }

    /// The one region that covers `segment`/`bus`, if any.
    pub fn region_for(&self, segment: u16, bus: u8) -> Option<EcamRegion> {
        self.regions()
            .iter()
            .copied()
            .find(|region| region.segment == segment && (region.start_bus..=region.end_bus).contains(&bus))
    }
}

/// A register window some other owner holds (an IOMMU unit, a local
/// or I/O APIC). ECAM must not alias one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MmioWindow {
    pub base: u64,
    pub length: u64,
}

impl MmioWindow {
    /// The 4 KiB-aligned page range holding `length` bytes at `base`,
    /// so a window and an ECAM function page are compared page-wise.
    pub fn pages(base: u64, length: u64) -> Self {
        let start = base & !0xfff;
        let end = base.saturating_add(length.max(1)).saturating_add(0xfff) & !0xfff;
        Self { base: start, length: end - start }
    }
}

/// HPET event timer blocks kept from firmware; more refuses ECAM.
pub const MAX_HPET_BLOCKS: usize = 8;

/// One HPET event timer block's register space (IA-PC HPET: 1 KiB).
pub const HPET_REGISTER_BLOCK: u64 = 0x400;

/// TCG PC Client FIFO (TIS) localities 0-4 at their fixed platform
/// address, used when the TPM2 table declares the FIFO interface with a
/// zero address (QEMU 8.2.2 `include/hw/acpi/tpm.h` `TPM_TIS_ADDR_BASE`
/// and `TPM_TIS_ADDR_SIZE`; Linux v6.12 `tpm_tis_core.h` `TIS_MEM_LEN`;
/// saved under `refs/tpm/`).
pub const TPM_FIFO_DEFAULT_BASE: u64 = 0xfed4_0000;
pub const TPM_FIFO_WINDOW: u64 = 0x5000;
/// A CRB TPM's control area; its command and response buffers are only
/// named inside that area and are not owned yet.
pub const TPM_CRB_CONTROL_AREA: u64 = 0x1000;

/// Upper bound on owned register windows: one local APIC, the
/// recorded I/O APICs, up to 32 IOMMU units (DMAR plus IVRS), the
/// firmware HPET blocks, the HPET block the kernel maps itself, and one
/// TPM window.
pub const MAX_OWNED_WINDOWS: usize = 1 + MAX_RECORDED_IO_APICS + 32 + MAX_HPET_BLOCKS + 1 + 1;

/// How much of the TPM's MMIO the ECAM ownership check covers (ADR-0147).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TpmOwnership {
    /// No TPM2 table.
    None,
    /// All five FIFO localities.
    Fifo,
    /// Only the CRB control area page.
    CrbControl,
    /// A start method whose MMIO the kernel cannot list.
    Unlisted,
}

impl TpmOwnership {
    /// The boot walk's report word; the host checks compare the values.
    #[cfg(not(test))]
    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Fifo => "fifo",
            Self::CrbControl => "crb_control",
            Self::Unlisted => "unlisted",
        }
    }
}

/// The FIFO interface's locality 0 base, if the TPM2 table declares the
/// FIFO interface: the declared address, or the fixed platform address.
pub fn tpm_fifo_base(interface: Tpm2Interface) -> Option<u64> {
    match interface {
        Tpm2Interface::Fifo { base } => Some(base.unwrap_or(TPM_FIFO_DEFAULT_BASE)),
        _ => None,
    }
}

/// Parse an HPET table and return its event timer block's base, for
/// fencing its register window. Accepts any system-memory block whose
/// 1 KiB window fits below 2^64, so even a block the timer code would
/// refuse to program is still kept clear of other mappings.
pub fn parse_hpet(table: &Sdt<'_>) -> Result<u64, TableError> {
    let HpetFields { address_space, block } = decode_hpet(table)?;
    let base = block.base;
    if address_space != GAS_SYSTEM_MEMORY || base == 0 || base.checked_add(HPET_REGISTER_BLOCK).is_none() {
        return Err(TableError::InvalidHpet);
    }
    Ok(base)
}

/// Every HPET block the firmware declared, or a record that one
/// could not be kept or read.
pub struct HpetBlocks {
    bases: [u64; MAX_HPET_BLOCKS],
    count: usize,
    unrecorded: bool,
}

impl HpetBlocks {
    pub const fn new() -> Self {
        Self { bases: [0; MAX_HPET_BLOCKS], count: 0, unrecorded: false }
    }

    pub fn observe(&mut self, table: &Sdt<'_>) {
        match (parse_hpet(table), self.bases.get_mut(self.count)) {
            (Ok(base), Some(slot)) => {
                *slot = base;
                self.count += 1;
            }
            _ => self.unrecorded = true,
        }
    }

    /// The declared bases, or `None` when one was malformed or did
    /// not fit.
    pub fn bases(&self) -> Option<&[u64]> {
        if self.unrecorded {
            None
        } else {
            Some(&self.bases[..self.count])
        }
    }
}

/// Length assumed for one IOMMU unit's register set. VT-d declares at
/// least one 4 KiB page and AMD-Vi more than one; 64 KiB is larger
/// than either needs, so an overlap is only ever over-reported.
pub const IOMMU_WINDOW_ASSUMED: u64 = 0x1_0000;

/// The register windows ECAM must stay clear of, or a record that the
/// set is not known in full. An incomplete set is never checked.
pub struct OwnedWindows {
    windows: [MmioWindow; MAX_OWNED_WINDOWS],
    count: usize,
    incomplete: bool,
}

impl OwnedWindows {
    /// The local APIC page and every I/O APIC page from the MADT.
    pub fn from_madt(madt: &MadtSummary) -> Self {
        let mut owned = Self {
            windows: [MmioWindow { base: 0, length: 0 }; MAX_OWNED_WINDOWS],
            count: 0,
            incomplete: false,
        };
        owned.push(MmioWindow::pages(madt.local_apic_phys, 0x1000));
        match madt.io_apic_bases() {
            Some(bases) => {
                for &base in bases {
                    owned.push(MmioWindow::pages(base, 0x1000));
                }
            }
            None => owned.incomplete = true,
        }
        owned
    }

    /// One declared IOMMU unit's register set.
    pub fn add_iommu(&mut self, register_base: u64) {
        self.push(MmioWindow::pages(register_base, IOMMU_WINDOW_ASSUMED));
    }

    /// One HPET event timer block.
    pub fn add_hpet(&mut self, base: u64) {
        self.push(MmioWindow::pages(base, HPET_REGISTER_BLOCK));
    }

    /// The TPM's MMIO as far as the TPM2 table names it (ADR-0147). A
    /// malformed or duplicated TPM2 table leaves the set incomplete.
    pub fn add_tpm(&mut self, tpm: Tpm2Discovery) -> TpmOwnership {
        match tpm {
            Tpm2Discovery::Absent => TpmOwnership::None,
            Tpm2Discovery::Invalid | Tpm2Discovery::Ambiguous => {
                self.incomplete = true;
                TpmOwnership::Unlisted
            }
            Tpm2Discovery::Declared(interface) => match interface {
                Tpm2Interface::Fifo { .. } => {
                    let base = tpm_fifo_base(interface).unwrap_or(TPM_FIFO_DEFAULT_BASE);
                    self.push(MmioWindow::pages(base, TPM_FIFO_WINDOW));
                    TpmOwnership::Fifo
                }
                Tpm2Interface::Crb { control_area } => {
                    self.push(MmioWindow::pages(control_area, TPM_CRB_CONTROL_AREA));
                    TpmOwnership::CrbControl
                }
                Tpm2Interface::Unsupported { .. } => TpmOwnership::Unlisted,
            },
        }
    }

    /// Some owner could not be listed (for example a firmware table
    /// declared more IOMMU units than were kept).
    pub fn mark_incomplete(&mut self) {
        self.incomplete = true;
    }

    /// Every owned window, or `None` when the set is incomplete.
    pub fn windows(&self) -> Option<&[MmioWindow]> {
        if self.incomplete {
            None
        } else {
            Some(&self.windows[..self.count])
        }
    }

    fn push(&mut self, window: MmioWindow) {
        match self.windows.get_mut(self.count) {
            Some(slot) => {
                *slot = window;
                self.count += 1;
            }
            None => self.incomplete = true,
        }
    }
}

/// The first ECAM region that overlaps an owned register window, or
/// `None` when every region is clear of all of them. A table whose
/// enhanced configuration space aliases interrupt or IOMMU registers
/// cannot be trusted for any configuration read.
pub fn ecam_mmio_conflict(mcfg: &McfgSummary, owned: &[MmioWindow]) -> Option<(EcamRegion, MmioWindow)> {
    for region in mcfg.regions() {
        let (start, end) = region.span();
        for window in owned {
            let window_end = window.base.saturating_add(window.length);
            if start < window_end && window.base < end {
                return Some((*region, *window));
            }
        }
    }
    None
}

/// Parse the MCFG table (PCI Firmware Specification 3.0, 4.1.2, as
/// QEMU v8.2.2 `hw/acpi/pci.c` builds it): 8 reserved bytes after
/// the header, then 16-byte entries of base (8), segment (2), start
/// bus (1), end bus (1) and 4 reserved bytes. Read-only discovery:
/// nothing is mapped or accessed.
///
/// Refuses (conservatively): reserved bytes not zero, no entries or
/// more than [`MAX_ECAM_REGIONS`], a base not 1 MiB aligned, a bus
/// range ending before it starts, a span at or above 2^52 or that
/// overflows, a start bus other than 0 (the only form verified
/// against a source; how firmware places the base for a non-zero
/// start bus is not checked), and two entries that overlap in
/// segment/bus or in physical address.
pub fn parse_mcfg(table: &Sdt<'_>) -> Result<McfgSummary, TableError> {
    if table.signature != *b"MCFG" {
        return Err(TableError::WrongSignature);
    }
    let bytes = table.bytes;
    if bytes.len() < MCFG_FIXED_LEN + MCFG_ENTRY_LEN
        || (bytes.len() - MCFG_FIXED_LEN) % MCFG_ENTRY_LEN != 0
        || bytes[SDT_HEADER_LEN..MCFG_FIXED_LEN].iter().any(|b| *b != 0)
    {
        return Err(TableError::InvalidMcfg);
    }
    let count = (bytes.len() - MCFG_FIXED_LEN) / MCFG_ENTRY_LEN;
    if count > MAX_ECAM_REGIONS {
        return Err(TableError::InvalidMcfg);
    }
    let mut summary = McfgSummary { regions: [EcamRegion::EMPTY; MAX_ECAM_REGIONS], count: 0 };
    for index in 0..count {
        let entry = &bytes[MCFG_FIXED_LEN + index * MCFG_ENTRY_LEN..][..MCFG_ENTRY_LEN];
        let region = EcamRegion {
            base: u64::from_le_bytes(entry[0..8].try_into().unwrap()),
            segment: u16::from_le_bytes(entry[8..10].try_into().unwrap()),
            start_bus: entry[10],
            end_bus: entry[11],
        };
        if entry[12..16].iter().any(|b| *b != 0)
            || region.base & ((1 << ECAM_BUS_SHIFT) - 1) != 0
            || region.start_bus != 0
            || region.base >= ECAM_ADDRESS_LIMIT - (1 << 28)
        {
            return Err(TableError::InvalidMcfg);
        }
        let (start, end) = region.span();
        for other in summary.regions() {
            let (other_start, other_end) = other.span();
            let same_buses = other.segment == region.segment
                && region.start_bus <= other.end_bus
                && other.start_bus <= region.end_bus;
            if same_buses || (start < other_end && other_start < end) {
                return Err(TableError::InvalidMcfg);
            }
        }
        summary.regions[index] = region;
        summary.count = index + 1;
    }
    Ok(summary)
}

/// Parse Intel DMAR structure boundaries only. This discovers firmware's
/// remapping description; it does not enable translation or authorize DMA.
pub fn parse_dmar(table: &Sdt<'_>) -> Result<DmarSummary, TableError> {
    if table.signature != *b"DMAR" {
        return Err(TableError::WrongSignature);
    }
    let bytes = table.bytes;
    if bytes.len() < IOMMU_TABLE_FIXED_LEN {
        return Err(TableError::InvalidDmar);
    }
    let host_address_width = bytes[36];
    let flags = bytes[37];
    if host_address_width > 63 || flags & !0x07 != 0 || bytes[38..48].iter().any(|b| *b != 0) {
        return Err(TableError::InvalidDmar);
    }
    let mut summary = DmarSummary {
        host_address_width,
        interrupt_remapping_supported: flags & 1 != 0,
        structures: 0,
        remapping_units: 0,
        reserved_regions: 0,
        device_scopes: 0,
    };
    let mut cursor = IOMMU_TABLE_FIXED_LEN;
    while cursor < bytes.len() {
        if bytes.len() - cursor < 4 {
            return Err(TableError::InvalidDmar);
        }
        let kind = u16::from_le_bytes(bytes[cursor..cursor + 2].try_into().unwrap());
        let length = usize::from(u16::from_le_bytes(
            bytes[cursor + 2..cursor + 4].try_into().unwrap(),
        ));
        if length < 4 || length > bytes.len() - cursor {
            return Err(TableError::InvalidDmar);
        }
        let structure = &bytes[cursor..cursor + length];
        match kind {
            0 => {
                if length < 16 {
                    return Err(TableError::InvalidDmar);
                }
                let base = u64::from_le_bytes(structure[8..16].try_into().unwrap());
                if base == 0 || base & 0xfff != 0 {
                    return Err(TableError::InvalidDmar);
                }
                summary.remapping_units += 1;
                summary.device_scopes += count_dmar_scopes(structure, 16)?;
            }
            1 => {
                if length < 24 {
                    return Err(TableError::InvalidDmar);
                }
                let base = u64::from_le_bytes(structure[8..16].try_into().unwrap());
                let end = u64::from_le_bytes(structure[16..24].try_into().unwrap());
                if base > end {
                    return Err(TableError::InvalidDmar);
                }
                summary.reserved_regions += 1;
                summary.device_scopes += count_dmar_scopes(structure, 24)?;
            }
            2 => {
                if length < 8 {
                    return Err(TableError::InvalidDmar);
                }
                summary.device_scopes += count_dmar_scopes(structure, 8)?;
            }
            3 if length < 20 => return Err(TableError::InvalidDmar),
            4 if length < 7 || structure[length - 1] != 0 => {
                return Err(TableError::InvalidDmar);
            }
            5 if length < 8 => return Err(TableError::InvalidDmar),
            _ => {}
        }
        summary.structures += 1;
        cursor += length;
    }
    Ok(summary)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IvrsSummary {
    pub structures: usize,
    pub hardware_blocks: usize,
}

/// Parse AMD IVRS structure boundaries and count IVHD-family declarations.
/// Device-entry interpretation and IOMMU programming are intentionally absent.
pub fn parse_ivrs(table: &Sdt<'_>) -> Result<IvrsSummary, TableError> {
    if table.signature != *b"IVRS" {
        return Err(TableError::WrongSignature);
    }
    let bytes = table.bytes;
    if bytes.len() < IOMMU_TABLE_FIXED_LEN || bytes[40..48].iter().any(|b| *b != 0) {
        return Err(TableError::InvalidIvrs);
    }
    let mut summary = IvrsSummary {
        structures: 0,
        hardware_blocks: 0,
    };
    let mut cursor = IOMMU_TABLE_FIXED_LEN;
    while cursor < bytes.len() {
        if bytes.len() - cursor < 4 {
            return Err(TableError::InvalidIvrs);
        }
        let kind = bytes[cursor];
        let length = usize::from(u16::from_le_bytes(
            bytes[cursor + 2..cursor + 4].try_into().unwrap(),
        ));
        if length < 4 || length > bytes.len() - cursor {
            return Err(TableError::InvalidIvrs);
        }
        if matches!(kind, 0x10 | 0x11 | 0x40) {
            let fixed_length = match kind {
                0x10 => 24,
                0x11 => 40,
                0x40 => 32,
                _ => unreachable!(),
            };
            if length < fixed_length {
                return Err(TableError::InvalidIvrs);
            }
            let base = u64::from_le_bytes(bytes[cursor + 8..cursor + 16].try_into().unwrap());
            if base == 0 || base & 0xfff != 0 {
                return Err(TableError::InvalidIvrs);
            }
            summary.hardware_blocks += 1;
        }
        summary.structures += 1;
        cursor += length;
    }
    Ok(summary)
}

/// Fixed IVHD header fields needed to identify an AMD IOMMU register block.
/// Device-table entries remain opaque until their format is fully decoded.
#[derive(Clone, Copy)]
pub struct IvrsHardwareBlock<'a> {
    kind: u8,
    flags: u8,
    device_id: u16,
    capability_offset: u16,
    register_base: u64,
    segment: u16,
    device_entries: &'a [u8],
}

/// How an IVHD block claims one requester ID. Read by the boot DMA
/// isolation map (ADR-0319); see `ivrs_isolation_group`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IvrsClaimKind {
    /// A specific/range/alias/special entry names this requester.
    Specific,
    /// A type-0x01 entry claims every requester ID.
    All,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IvrsClaim {
    segment: u16,
    register_base: u64,
    kind: IvrsClaimKind,
}

/// Maximum requester IDs enumerated for one IVHD block's group.
/// Larger winners fail closed (`InvalidIvrs`).
pub const MAX_IVRS_GROUP_DEVICES: usize = 64;

/// IVHD device entry type for a special device (`IVHD_DEV_SPECIAL`).
const IVHD_SPECIAL_DEVICE: u8 = 0x48;
/// Special devices kept from all IVHD blocks; more refuses.
pub const MAX_IVRS_SPECIAL_DEVICES: usize = 16;
/// Requester ID of the southbridge I/O APIC, 00:14.0 (Linux v6.12
/// and QEMU 8.2.2 `IOAPIC_SB_DEVID`).
pub const IVRS_SOUTHBRIDGE_IOAPIC_DEVICE_ID: u16 = 0x14 << 3;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IvrsSpecialVariety {
    IoApic,
    Hpet,
}

/// One IVHD special device: an I/O APIC or HPET whose interrupt
/// messages carry `device_id` and reach the unit at `unit_base`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IvrsSpecialDevice {
    variety: IvrsSpecialVariety,
    handle: u8,
    segment: u16,
    device_id: u16,
    unit_base: u64,
}

// Read by the boot walk; the host tests read the fields directly.
impl IvrsSpecialDevice {
    pub const fn variety(&self) -> IvrsSpecialVariety {
        self.variety
    }

    pub const fn handle(&self) -> u8 {
        self.handle
    }

    pub const fn segment(&self) -> u16 {
        self.segment
    }

    pub const fn device_id(&self) -> u16 {
        self.device_id
    }

    pub const fn unit_base(&self) -> u64 {
        self.unit_base
    }
}

/// Every IVHD special device seen so far, across blocks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IvrsSpecialDevices {
    devices: [Option<IvrsSpecialDevice>; MAX_IVRS_SPECIAL_DEVICES],
    count: usize,
}

/// Why the I/O APICs cannot all be tied to an IVRS requester ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IoApicSourceError {
    /// The MADT listed more I/O APICs than were kept.
    MadtIncomplete,
    /// No I/O APIC at all.
    NoIoApic,
    /// This MADT I/O APIC ID has no IVRS special entry (Linux v6.12
    /// `check_ioapic_information`: "IOAPIC[id] not in IVRS table").
    NotInIvrs(u8),
    /// No I/O APIC uses the southbridge requester ID 00:14.0 on
    /// segment 0 (Linux: "No southbridge IOAPIC found").
    NoSouthbridgeIoApic,
}

// Read by the boot walk; the host tests read the fields directly.
impl IvrsSpecialDevices {
    pub const fn empty() -> Self {
        Self {
            devices: [None; MAX_IVRS_SPECIAL_DEVICES],
            count: 0,
        }
    }

    fn push(&mut self, device: IvrsSpecialDevice) -> Result<(), TableError> {
        if self
            .iter()
            .any(|known| known.variety == device.variety && known.handle == device.handle)
        {
            return Err(TableError::InvalidIvrs);
        }
        let slot = self.devices.get_mut(self.count).ok_or(TableError::InvalidIvrs)?;
        *slot = Some(device);
        self.count += 1;
        Ok(())
    }

    /// Add another block's special devices; a (variety, handle) seen
    /// in an earlier block, or overflow, refuses.
    pub fn merge(&mut self, other: &IvrsSpecialDevices) -> Result<(), TableError> {
        for device in other.iter() {
            self.push(device)?;
        }
        Ok(())
    }

    pub fn iter(&self) -> impl Iterator<Item = IvrsSpecialDevice> + '_ {
        self.devices[..self.count].iter().flatten().copied()
    }

    pub const fn len(&self) -> usize {
        self.count
    }

    /// Tie every MADT I/O APIC to its IVRS special entry, as Linux
    /// v6.12 `check_ioapic_information` does before it enables
    /// interrupt remapping: each ID must be listed, and one I/O APIC
    /// must use the southbridge requester ID on segment 0. Returns
    /// how many were tied. Only then can a remapping table for that
    /// requester ID carry the I/O APIC's interrupts.
    pub fn ioapic_sources(&self, madt: &MadtSummary) -> Result<usize, IoApicSourceError> {
        let ids = madt.io_apic_ids().ok_or(IoApicSourceError::MadtIncomplete)?;
        if ids.is_empty() {
            return Err(IoApicSourceError::NoIoApic);
        }
        let mut southbridge = false;
        for &id in ids {
            let source = self
                .iter()
                .find(|device| device.variety == IvrsSpecialVariety::IoApic && device.handle == id)
                .ok_or(IoApicSourceError::NotInIvrs(id))?;
            southbridge |=
                source.segment == 0 && source.device_id == IVRS_SOUTHBRIDGE_IOAPIC_DEVICE_ID;
        }
        if !southbridge {
            return Err(IoApicSourceError::NoSouthbridgeIoApic);
        }
        Ok(ids.len())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IvrsIsolationGroup {
    claim: IvrsClaim,
    /// Specifically listed requester IDs of the claiming block
    /// (specific entries, expanded ranges and alias ranges,
    /// special pairs), in firmware order, deduplicated. Only
    /// `members[..member_count]` are valid; the rest is 0xFFFF
    /// padding. For an `All` claim the true group is every
    /// requester in the segment, which is not enumerable here.
    members: [u16; MAX_IVRS_GROUP_DEVICES],
    member_count: usize,
    /// True only for a `Specific` claim whose unit carries no
    /// type-0x01 entry, no enumeration overflow, and no
    /// unenumerated entry kinds (0x05/0x46/0x47/0x48) in *any*
    /// same-segment block (an alias pair elsewhere could name
    /// this device). `member_count` must never be consumed as
    /// `group_checked` unless this is true and every member was
    /// also hardware-audited.
    group_complete: bool,
}

// Read by the boot walk and the DMA validators; built only by the
// resolvers in this module (ADR-0151). Host tests in sibling
// modules build fixtures through the cfg(test) constructors.
impl IvrsClaim {
    pub const fn segment(&self) -> u16 {
        self.segment
    }

    pub const fn register_base(&self) -> u64 {
        self.register_base
    }

    pub const fn kind(&self) -> IvrsClaimKind {
        self.kind
    }

    #[cfg(test)]
    pub(crate) const fn for_test(segment: u16, register_base: u64, kind: IvrsClaimKind) -> Self {
        Self { segment, register_base, kind }
    }
}

// Read by the boot walk and the DMA validators; built only by the
// resolvers in this module (ADR-0151). Host tests in sibling
// modules build fixtures through the cfg(test) constructors.
impl IvrsIsolationGroup {
    pub const fn claim(&self) -> IvrsClaim {
        self.claim
    }

    pub const fn members(&self) -> &[u16; MAX_IVRS_GROUP_DEVICES] {
        &self.members
    }

    pub const fn member_count(&self) -> usize {
        self.member_count
    }

    pub const fn group_complete(&self) -> bool {
        self.group_complete
    }

    #[cfg(test)]
    pub(crate) const fn for_test(
        claim: IvrsClaim,
        members: [u16; MAX_IVRS_GROUP_DEVICES],
        member_count: usize,
        group_complete: bool,
    ) -> Self {
        Self { claim, members, member_count, group_complete }
    }
}

#[derive(Clone, Copy)]
struct IvrsScan {
    matched: Option<IvrsClaimKind>,
    members: [u16; MAX_IVRS_GROUP_DEVICES],
    member_count: usize,
    overflow: bool,
    saw_all: bool,
    saw_unenumerated: bool,
}

fn ivrs_push_member(
    members: &mut [u16; MAX_IVRS_GROUP_DEVICES],
    member_count: &mut usize,
    overflow: &mut bool,
    device_id: u16,
) {
    // Once overflowed the enumeration state is frozen; skipping
    // keeps huge firmware ranges O(cap) instead of O(range × cap).
    if *overflow {
        return;
    }
    if !members[..*member_count].contains(&device_id) {
        if *member_count == MAX_IVRS_GROUP_DEVICES {
            *overflow = true;
        } else {
            members[*member_count] = device_id;
            *member_count += 1;
        }
    }
}

// The accessors are read by the boot walk, which the host checks do not
// build; they read the fields directly.
impl IvrsHardwareBlock<'_> {
    #[cfg(not(test))]
    pub const fn kind(&self) -> u8 {
        self.kind
    }

    #[cfg(not(test))]
    pub const fn flags(&self) -> u8 {
        self.flags
    }

    #[cfg(not(test))]
    pub const fn device_id(&self) -> u16 {
        self.device_id
    }

    #[cfg(not(test))]
    pub const fn capability_offset(&self) -> u16 {
        self.capability_offset
    }

    #[cfg(not(test))]
    pub const fn register_base(&self) -> u64 {
        self.register_base
    }

    #[cfg(not(test))]
    pub const fn segment(&self) -> u16 {
        self.segment
    }

    /// The IVHD special-device entries (type 0x48, Linux v6.12
    /// `IVHD_DEV_SPECIAL` / ACPICA `acpi_ivrs_device8c`) of this block,
    /// after validating the whole entry list. Byte 4 is the handle
    /// (the I/O APIC or HPET ID), bytes 5..7 the requester ID, byte 7
    /// the variety (1 I/O APIC, 2 HPET); QEMU 8.2.2 `build_amd_iommu`
    /// writes the same layout. Any other variety refuses (Linux
    /// `add_special_device` returns -EINVAL), as does the same
    /// (variety, handle) twice or more entries than fit.
    pub fn special_devices(&self) -> Result<IvrsSpecialDevices, TableError> {
        self.scan(None, false)?;
        let mut specials = IvrsSpecialDevices::empty();
        let mut cursor = 0;
        while cursor < self.device_entries.len() {
            let entry = &self.device_entries[cursor..];
            if entry[0] == 0x00 {
                break;
            }
            if entry[0] == IVHD_SPECIAL_DEVICE {
                let variety = match entry[7] {
                    1 => IvrsSpecialVariety::IoApic,
                    2 => IvrsSpecialVariety::Hpet,
                    _ => return Err(TableError::InvalidIvrs),
                };
                specials.push(IvrsSpecialDevice {
                    variety,
                    handle: entry[4],
                    segment: self.segment,
                    device_id: u16::from_le_bytes([entry[5], entry[6]]),
                    unit_base: self.register_base,
                })?;
            }
            // scan() accepted every kind: bit 6 marks the 8-byte ones.
            cursor += if entry[0] & 0x40 != 0 { 8 } else { 4 };
        }
        Ok(specials)
    }

    /// Validate the complete device-entry list and check whether it covers
    /// this requester ID. Unknown, malformed, or unclosed ranges fail closed.
    pub fn contains_device(&self, device_id: u16) -> Result<bool, TableError> {
        // Validation-only walk: never enumerate ranges here, so
        // the per-boot iterator validation stays O(entries).
        Ok(self.scan(Some(device_id), false)?.matched.is_some())
    }

    /// One validation walk over the complete entry list: match
    /// classification for `device_id` (when given) plus, only when
    /// `enumerate` is set, enumeration of every specifically
    /// listed requester ID. Any malformed or unclosed entry fails
    /// the whole scan closed.
    fn scan(&self, device_id: Option<u16>, enumerate: bool) -> Result<IvrsScan, TableError> {
        let mut scan = IvrsScan {
            matched: None,
            members: [u16::MAX; MAX_IVRS_GROUP_DEVICES],
            member_count: 0,
            overflow: false,
            saw_all: false,
            saw_unenumerated: false,
        };
        let mut found_specific = false;
        let mut cursor = 0;
        let mut range_start: Option<(u16, Option<u16>)> = None;
        while cursor < self.device_entries.len() {
            let remaining = self.device_entries.len() - cursor;
            let entry = &self.device_entries[cursor..];
            let kind = entry[0];
            let entry_bytes = match kind {
                0x00 | 0x01 | 0x02 | 0x03 | 0x04 => 4,
                0x05 | 0x42 | 0x43 | 0x46 | 0x47 | 0x48 => 8,
                _ => return Err(TableError::InvalidIvrs),
            };
            if remaining < entry_bytes {
                return Err(TableError::InvalidIvrs);
            }
            // 0x00 is the End entry: anything after it is padding,
            // never a live claim. An open range here still fails
            // the unclosed-range check after the loop.
            if kind == 0x00 {
                break;
            }
            if matches!(kind, 0x03 | 0x43) {
                if range_start.is_some() {
                    return Err(TableError::InvalidIvrs);
                }
                let alias_start = (kind == 0x43)
                    .then(|| u16::from_le_bytes([entry[4], entry[5]]));
                range_start = Some((
                    u16::from_le_bytes([entry[1], entry[2]]),
                    alias_start,
                ));
            } else if kind == 0x04 {
                let Some((start, alias_start)) = range_start.take() else {
                    return Err(TableError::InvalidIvrs);
                };
                let end = u16::from_le_bytes([entry[1], entry[2]]);
                if start > end {
                    return Err(TableError::InvalidIvrs);
                }
                if let Some(wanted) = device_id {
                    found_specific |= (start..=end).contains(&wanted);
                }
                if enumerate {
                    for id in start..=end {
                        if scan.overflow {
                            break;
                        }
                        ivrs_push_member(
                            &mut scan.members,
                            &mut scan.member_count,
                            &mut scan.overflow,
                            id,
                        );
                    }
                }
                if let Some(alias_start) = alias_start {
                    let Some(alias_end) = alias_start.checked_add(end - start) else {
                        return Err(TableError::InvalidIvrs);
                    };
                    if let Some(wanted) = device_id {
                        found_specific |= (alias_start..=alias_end).contains(&wanted);
                    }
                    if enumerate {
                        for id in alias_start..=alias_end {
                            if scan.overflow {
                                break;
                            }
                            ivrs_push_member(
                                &mut scan.members,
                                &mut scan.member_count,
                                &mut scan.overflow,
                                id,
                            );
                        }
                    }
                }
            } else {
                match kind {
                    0x01 => scan.saw_all = true,
                    0x02 => {
                        let id = u16::from_le_bytes([entry[1], entry[2]]);
                        if device_id == Some(id) {
                            found_specific = true;
                        }
                        if enumerate {
                            ivrs_push_member(
                                &mut scan.members,
                                &mut scan.member_count,
                                &mut scan.overflow,
                                id,
                            );
                        }
                    }
                    0x42 => {
                        let source = u16::from_le_bytes([entry[1], entry[2]]);
                        let alias = u16::from_le_bytes([entry[4], entry[5]]);
                        if device_id == Some(source) || device_id == Some(alias) {
                            found_specific = true;
                        }
                        if enumerate {
                            ivrs_push_member(
                                &mut scan.members,
                                &mut scan.member_count,
                                &mut scan.overflow,
                                source,
                            );
                            ivrs_push_member(
                                &mut scan.members,
                                &mut scan.member_count,
                                &mut scan.overflow,
                                alias,
                            );
                        }
                    }
                    // 0x05/0x46/0x47/0x48 carry requesters this
                    // resolver does not enumerate (0x46/0x47 are the
                    // extended select/range, 0x48 a special I/O APIC
                    // or HPET read by `special_devices`). They never
                    // match and always taint completeness.
                    0x05 | 0x46 | 0x47 | 0x48 => scan.saw_unenumerated = true,
                    _ => {}
                }
            }
            cursor += entry_bytes;
        }
        if range_start.is_some() {
            return Err(TableError::InvalidIvrs);
        }
        scan.matched = if found_specific {
            Some(IvrsClaimKind::Specific)
        } else if scan.saw_all {
            Some(IvrsClaimKind::All)
        } else {
            None
        };
        Ok(scan)
    }
}

/// Resolve the IVHD unit claiming one requester ID
/// (`bus << 8 | device << 3 | function`) in `segment` and
/// enumerate that unit's specifically listed group.
///
/// An IVRS claim is a firmware assertion, not isolation proof:
/// a future `GateCounts` producer must still verify segment,
/// topology, and per-member hardware state before counting
/// anything, and must never consume `member_count` as
/// `group_checked` unless `group_complete` holds.
///
/// Precedence, fail-closed: a `Specific` claim beats an `All`
/// claim. Two same-segment units with specific claims, or two
/// with `All` entries matching, return `AmbiguousIvrsClaim`.
/// Blocks sharing `(segment, register_base)` are one physical
/// unit split across IVHD headers: their scans merge (members,
/// overflow, taints) before resolution. Entry kinds this
/// resolver does not enumerate (0x05, the extended select and
/// range 0x46/0x47, and the special devices 0x48 that
/// [`IvrsHardwareBlock::special_devices`] reads) taint
/// completeness in their own unit; the same kinds
/// in *any* same-segment unit block `All`/unclaimed outcomes
/// as `AmbiguousIvrsClaim`, since an alias pair there could
/// name the queried device. Every block is parse-validated
/// (foreign segments included); malformed firmware fails the
/// resolution closed (an ambiguity decision may return before
/// later blocks are scanned — both outcomes are errors, never
/// claims), as does a winning specific enumeration over the
/// device cap. Unclaimed requesters return `Ok(None)`.
pub fn ivrs_isolation_group<'a>(
    blocks: impl Iterator<Item = Result<IvrsHardwareBlock<'a>, TableError>>,
    segment: u16,
    device_id: u16,
) -> Result<Option<IvrsIsolationGroup>, TableError> {
    const MAX_IVRS_UNITS: usize = 16;
    let mut units: [Option<(u64, IvrsScan)>; MAX_IVRS_UNITS] = [None; MAX_IVRS_UNITS];
    let mut saw_unenumerated_same_segment = false;
    for block in blocks {
        let block = block?;
        let scan = block.scan(Some(device_id), true)?;
        if block.segment != segment {
            continue;
        }
        if scan.saw_unenumerated {
            saw_unenumerated_same_segment = true;
        }
        let existing = units.iter_mut().find_map(|slot| match slot {
            Some((base, merged)) if *base == block.register_base => Some(merged),
            _ => None,
        });
        if let Some(merged) = existing {
            for index in 0..scan.member_count {
                let id = scan.members[index];
                ivrs_push_member(
                    &mut merged.members,
                    &mut merged.member_count,
                    &mut merged.overflow,
                    id,
                );
            }
            merged.overflow |= scan.overflow;
            merged.saw_all |= scan.saw_all;
            merged.saw_unenumerated |= scan.saw_unenumerated;
            merged.matched = match (merged.matched, scan.matched) {
                (Some(IvrsClaimKind::Specific), _)
                | (_, Some(IvrsClaimKind::Specific)) => Some(IvrsClaimKind::Specific),
                (Some(IvrsClaimKind::All), _) | (_, Some(IvrsClaimKind::All)) => {
                    Some(IvrsClaimKind::All)
                }
                _ => None,
            };
        } else if let Some(empty) = units.iter_mut().find(|slot| slot.is_none()) {
            *empty = Some((block.register_base, scan));
        } else {
            return Err(TableError::InvalidIvrs);
        }
    }

    let mut winner: Option<IvrsIsolationGroup> = None;
    let mut winner_overflow = false;
    for unit in units.into_iter().flatten() {
        let (register_base, scan) = unit;
        let Some(kind) = scan.matched else {
            continue;
        };
        // An All winner's true group is every requester in the
        // segment; listing only its specifically named subset
        // would invite subset-as-group misuse, so members stay
        // empty (mirrors the DMAR include-all arm).
        let (members, member_count) = if kind == IvrsClaimKind::Specific {
            (scan.members, scan.member_count)
        } else {
            ([u16::MAX; MAX_IVRS_GROUP_DEVICES], 0)
        };
        let group = IvrsIsolationGroup {
            claim: IvrsClaim {
                segment,
                register_base,
                kind,
            },
            members,
            member_count,
            group_complete: kind == IvrsClaimKind::Specific
                && !scan.saw_all
                && !scan.saw_unenumerated,
        };
        match &winner {
            None => {
                winner = Some(group);
                winner_overflow = scan.overflow;
            }
            Some(existing) => {
                let existing_strong = existing.claim.kind == IvrsClaimKind::Specific;
                let new_strong = kind == IvrsClaimKind::Specific;
                if existing_strong && new_strong {
                    return Err(TableError::AmbiguousIvrsClaim);
                }
                if existing_strong {
                    continue;
                }
                if new_strong {
                    winner = Some(group);
                    winner_overflow = scan.overflow;
                } else {
                    return Err(TableError::AmbiguousIvrsClaim);
                }
            }
        }
    }
    if winner_overflow
        && winner
            .as_ref()
            .is_some_and(|g| g.claim.kind == IvrsClaimKind::Specific)
    {
        return Err(TableError::InvalidIvrs);
    }
    // Cross-unit unenumerated taint: an alias pair in any other
    // same-segment unit could name this device, so segment-wide
    // unenumerated presence voids completeness — and blocks
    // weaker (All/unclaimed) outcomes outright.
    if let Some(group) = &mut winner {
        if group.claim.kind == IvrsClaimKind::Specific && saw_unenumerated_same_segment {
            group.group_complete = false;
        }
    }
    match winner {
        Some(group) if group.claim.kind == IvrsClaimKind::Specific => Ok(Some(group)),
        _ if saw_unenumerated_same_segment => Err(TableError::AmbiguousIvrsClaim),
        other => Ok(other),
    }
}

pub struct IvrsHardwareIter<'a> {
    bytes: &'a [u8],
    cursor: usize,
}

impl<'a> Iterator for IvrsHardwareIter<'a> {
    type Item = Result<IvrsHardwareBlock<'a>, TableError>;

    fn next(&mut self) -> Option<Self::Item> {
        while self.cursor < self.bytes.len() {
            let remaining = self.bytes.len() - self.cursor;
            if remaining < 4 {
                self.cursor = self.bytes.len();
                return Some(Err(TableError::InvalidIvrs));
            }
            let structure = &self.bytes[self.cursor..];
            let kind = structure[0];
            let length = usize::from(u16::from_le_bytes([structure[2], structure[3]]));
            if length < 4 || length > remaining {
                self.cursor = self.bytes.len();
                return Some(Err(TableError::InvalidIvrs));
            }
            self.cursor += length;
            if !matches!(kind, 0x10 | 0x11 | 0x40) {
                continue;
            }
            let fixed_length = match kind {
                0x10 => 24,
                0x11 => 40,
                0x40 => 32,
                _ => return Some(Err(TableError::InvalidIvrs)),
            };
            if length < fixed_length {
                return Some(Err(TableError::InvalidIvrs));
            }
            let register_base = u64::from_le_bytes(structure[8..16].try_into().unwrap());
            if register_base == 0 || register_base & 0xfff != 0 {
                return Some(Err(TableError::InvalidIvrs));
            }
            let device_entries = &structure[fixed_length..length];
            let block = IvrsHardwareBlock {
                kind,
                flags: structure[1],
                device_id: u16::from_le_bytes([structure[4], structure[5]]),
                capability_offset: u16::from_le_bytes([structure[6], structure[7]]),
                register_base,
                segment: u16::from_le_bytes([structure[16], structure[17]]),
                device_entries,
            };
            if block.contains_device(u16::MAX).is_err() {
                return Some(Err(TableError::InvalidIvrs));
            }
            return Some(Ok(block));
        }
        None
    }
}

pub fn ivrs_hardware_blocks<'a>(table: &Sdt<'a>) -> Result<IvrsHardwareIter<'a>, TableError> {
    parse_ivrs(table)?;
    Ok(IvrsHardwareIter {
        bytes: &table.bytes[IOMMU_TABLE_FIXED_LEN..],
        cursor: 0,
    })
}

fn register_processor_id(
    ids: &mut [u32; MAX_MADT_PROCESSORS],
    count: &mut usize,
    id: u32,
) -> Result<(), TableError> {
    if ids[..*count].contains(&id) {
        return Err(TableError::DuplicateProcessorId);
    }
    if *count == ids.len() {
        return Err(TableError::TooManyProcessors);
    }
    ids[*count] = id;
    *count += 1;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn checksum(table: &mut [u8]) {
        table[9] = 0;
        let sum = table.iter().fold(0_u8, |a, &b| a.wrapping_add(b));
        table[9] = 0_u8.wrapping_sub(sum);
    }
    fn sdt(signature: &[u8; 4], length: usize) -> [u8; 128] {
        let mut bytes = [0_u8; 128];
        bytes[0..4].copy_from_slice(signature);
        bytes[4..8].copy_from_slice(&(length as u32).to_le_bytes());
        checksum(&mut bytes[..length]);
        bytes
    }

    fn mcfg(entries: &[(u64, u16, u8, u8)]) -> [u8; 128] {
        let length = 44 + 16 * entries.len();
        let mut bytes = sdt(b"MCFG", length);
        bytes[8] = 1;
        for (index, &(base, segment, start, end)) in entries.iter().enumerate() {
            let at = 44 + 16 * index;
            bytes[at..at + 8].copy_from_slice(&base.to_le_bytes());
            bytes[at + 8..at + 10].copy_from_slice(&segment.to_le_bytes());
            bytes[at + 10] = start;
            bytes[at + 11] = end;
        }
        checksum(&mut bytes[..length]);
        bytes
    }

    fn parse_mcfg_bytes(bytes: &[u8], length: usize) -> Result<McfgSummary, TableError> {
        parse_mcfg(&Sdt { signature: *b"MCFG", bytes: &bytes[..length] })
    }

    #[test]
    fn mcfg_as_qemu_builds_it_maps_bus_device_function_offset() {
        // QEMU q35: one entry, segment 0, buses 0..=255 at 0xb0000000.
        let bytes = mcfg(&[(0xb000_0000, 0, 0, 255)]);
        let summary = parse_mcfg_bytes(&bytes, 60).unwrap();
        assert_eq!(summary.regions(), &[EcamRegion { base: 0xb000_0000, segment: 0, start_bus: 0, end_bus: 255 }]);
        let region = summary.region_for(0, 0x40).unwrap();
        assert_eq!(region.span(), (0xb000_0000, 0xc000_0000));
        assert_eq!(region.config_address(0, 0, 2, 0, 0), Some(0xb001_0000));
        assert_eq!(region.config_address(0, 0x40, 3, 1, 0x100), Some(0xb400_0000 + (0x19 << 12) + 0x100));
        assert_eq!(region.config_address(0, 255, 31, 7, 0xffc), Some(0xbfff_fffc));
        for (segment, bus, device, function, offset) in
            [(1, 0, 0, 0, 0), (0, 0, 32, 0, 0), (0, 0, 0, 8, 0), (0, 0, 0, 0, 0x1000), (0, 0, 0, 0, 2)]
        {
            assert_eq!(region.config_address(segment, bus, device, function, offset), None);
        }
        assert_eq!(summary.region_for(1, 0), None);
        // Two segments, each with its own window.
        let two = mcfg(&[(0xb000_0000, 0, 0, 127), (0xe000_0000, 1, 0, 3)]);
        let summary = parse_mcfg_bytes(&two, 76).unwrap();
        assert_eq!(summary.region_for(0, 128), None);
        assert_eq!(summary.region_for(1, 3).unwrap().base, 0xe000_0000);
        assert_eq!(summary.region_for(0, 127).unwrap().config_address(0, 128, 0, 0, 0), None);
    }

    #[test]
    fn mcfg_refuses_malformed_unverified_or_overlapping_entries() {
        let good = mcfg(&[(0xb000_0000, 0, 0, 255)]);
        assert!(parse_mcfg(&Sdt { signature: *b"DMAR", bytes: &good[..60] }).is_err());
        // No entries, or a partial entry.
        assert_eq!(parse_mcfg_bytes(&mcfg(&[]), 44), Err(TableError::InvalidMcfg));
        assert_eq!(parse_mcfg_bytes(&good, 59), Err(TableError::InvalidMcfg));
        // Reserved bytes in the header or the entry.
        for at in [36, 43, 56, 59] {
            let mut bad = good;
            bad[at] = 1;
            assert_eq!(parse_mcfg_bytes(&bad, 60), Err(TableError::InvalidMcfg), "{at}");
        }
        for entries in [
            &[(0xb008_0000, 0, 0, 255)][..],          // not 1 MiB aligned
            &[(0xb000_0000, 0, 1, 255)][..],          // start bus not 0
            &[(0xb000_0000, 0, 0, 255), (0xd000_0000, 0, 0, 3)][..], // same buses
            &[(0xb000_0000, 0, 0, 255), (0xbff0_0000, 1, 0, 0)][..], // address overlap
            &[((1 << 52) - (1 << 20), 0, 0, 0)][..],  // at the address limit
            &[(u64::MAX & !0xf_ffff, 0, 0, 255)][..], // would overflow
        ] {
            let bytes = mcfg(entries);
            assert_eq!(parse_mcfg_bytes(&bytes, 44 + 16 * entries.len()), Err(TableError::InvalidMcfg), "{entries:x?}");
        }
        // A trailing partial entry.
        let mut partial = good;
        partial[4] = 61;
        assert_eq!(parse_mcfg_bytes(&partial, 61), Err(TableError::InvalidMcfg));
        // More regions than kept: eight distinct ones parse, nine refuse.
        let mut bytes = [0u8; 44 + 16 * 9];
        bytes[..44].copy_from_slice(&mcfg(&[])[..44]);
        for index in 0..9 {
            let at = 44 + 16 * index;
            bytes[at..at + 8].copy_from_slice(&(0x1_0000_0000u64 * (index as u64 + 1)).to_le_bytes());
            bytes[at + 8..at + 10].copy_from_slice(&(index as u16).to_le_bytes());
        }
        assert_eq!(parse_mcfg(&Sdt { signature: *b"MCFG", bytes: &bytes[..44 + 16 * 8] }).unwrap().regions().len(), 8);
        assert_eq!(
            parse_mcfg(&Sdt { signature: *b"MCFG", bytes: &bytes }),
            Err(TableError::InvalidMcfg)
        );
        // Adjacent windows in different segments are fine.
        let adjacent = mcfg(&[(0xb000_0000, 0, 0, 255), (0xc000_0000, 1, 0, 0)]);
        assert!(parse_mcfg_bytes(&adjacent, 76).is_ok());
    }

    fn tpm2(revision: u8, length: usize, method: u32, address: u64) -> [u8; 128] {
        let mut bytes = sdt(b"TPM2", length);
        bytes[8] = revision;
        bytes[40..48].copy_from_slice(&address.to_le_bytes());
        bytes[48..52].copy_from_slice(&method.to_le_bytes());
        checksum(&mut bytes[..length]);
        bytes
    }

    fn hpet_timer(length: usize, space: u8, base: u64, block_id: u32) -> [u8; 128] {
        let mut bytes = sdt(b"HPET", length);
        bytes[36..40].copy_from_slice(&block_id.to_le_bytes());
        bytes[40] = space;
        bytes[44..52].copy_from_slice(&base.to_le_bytes());
        bytes[52] = 0;
        bytes[53..55].copy_from_slice(&0x80_u16.to_le_bytes());
        checksum(&mut bytes[..length]);
        bytes
    }

    #[test]
    fn hpet_table_gives_the_block_base_and_comparators() {
        // QEMU q35: vendor 0x8086, three comparators, 64-bit counter,
        // legacy replacement capable, revision 1.
        let bytes = hpet_timer(56, 0, 0xfed0_0000, 0x8086_a201);
        let table = parse_hpet_timer_block(&parse_sdt(&bytes).unwrap()).unwrap();
        assert_eq!(table.base, 0xfed0_0000);
        assert_eq!(table.comparators(), 3);
        assert_eq!(table.vendor(), 0x8086);
        assert_eq!(table.minimum_tick, 0x80);
    }

    #[test]
    fn hpet_table_rejects_io_space_unaligned_zero_and_short_declarations() {
        for bytes in [
            hpet_timer(56, 1, 0xfed0_0000, 0x8086_a201),
            hpet_timer(56, 0, 0, 0x8086_a201),
            hpet_timer(56, 0, 0xfed0_0400, 0x8086_a201),
            hpet_timer(56, 0, u64::MAX & !0xfff, 0x8086_a201),
            hpet_timer(56, 0, 0xfed0_0000, 0x8086_a200),
            hpet_timer(56, 0, 0xfed0_0000, 0x0000_a201),
            hpet_timer(56, 0, 0xfed0_0000, 0xffff_a201),
            hpet_timer(52, 0, 0xfed0_0000, 0x8086_a201),
        ] {
            assert_eq!(parse_hpet_timer_block(&parse_sdt(&bytes).unwrap()), Err(TableError::InvalidHpet));
        }
        let wrong = sdt(b"APIC", 56);
        assert_eq!(parse_hpet_timer_block(&parse_sdt(&wrong).unwrap()), Err(TableError::WrongSignature));
    }

    #[test]
    fn tpm2_accepts_legacy_fifo_and_current_crb_declarations() {
        for (revision, length) in [(4, 76), (5, 80), (6, 80)] {
            let mut bytes = tpm2(revision, length, 6, 0);
            bytes[length - 12..length - 8].copy_from_slice(&65_536_u32.to_le_bytes());
            bytes[length - 8..length].copy_from_slice(&0x123_0000_u64.to_le_bytes());
            checksum(&mut bytes[..length]);
            assert_eq!(parse_tpm2(&parse_sdt(&bytes).unwrap()), Ok(Tpm2Interface::Fifo { base: None }));
        }
        let bytes = tpm2(6, 52, 7, 0xfed4_0040);
        assert_eq!(
            parse_tpm2(&parse_sdt(&bytes).unwrap()),
            Ok(Tpm2Interface::Crb { control_area: 0xfed4_0040 }),
        );
    }

    #[test]
    fn tpm2_rejects_invalid_control_windows_and_partial_log_descriptors() {
        for bytes in [
            tpm2(6, 52, 7, 0), tpm2(6, 52, 7, 0xfed4_0041),
            tpm2(6, 52, 7, u64::MAX - 3), tpm2(6, 52, 6, 0xfed4_0001),
            tpm2(6, 76, 6, 0), tpm2(4, 73, 7, 0xfed4_0040),
            tpm2(7, 52, 6, 0), tpm2(6, 52, 0, 0),
        ] {
            assert_eq!(parse_tpm2(&parse_sdt(&bytes).unwrap()), Err(TableError::InvalidTpm2));
        }
        let mut bytes = tpm2(6, 80, 6, 0);
        bytes[68..72].copy_from_slice(&4096_u32.to_le_bytes());
        checksum(&mut bytes[..80]);
        assert_eq!(parse_tpm2(&parse_sdt(&bytes).unwrap()), Err(TableError::InvalidTpm2));
    }

    #[test]
    fn tpm2_discovery_keeps_duplicate_firmware_declarations_ambiguous() {
        let valid = tpm2(4, 52, 6, 0);
        let unsupported = tpm2(6, 52, 8, 0);
        let invalid = tpm2(6, 52, 7, 0);
        let valid = parse_sdt(&valid).unwrap();
        let unsupported = parse_sdt(&unsupported).unwrap();
        let invalid = parse_sdt(&invalid).unwrap();
        assert_eq!(
            parse_tpm2(&unsupported),
            Ok(Tpm2Interface::Unsupported { start_method: 8 }),
        );
        for first in [&valid, &unsupported, &invalid] {
            let mut discovery = Tpm2Discovery::Absent;
            discovery.observe(first);
            assert_ne!(discovery, Tpm2Discovery::Ambiguous);
            discovery.observe(&valid);
            assert_eq!(discovery, Tpm2Discovery::Ambiguous);
        }
    }
    #[test]
    fn rsdt_and_xsdt_root_entries() {
        let mut x = sdt(b"XSDT", 52);
        x[36..44].copy_from_slice(&0x1_0000_9000u64.to_le_bytes());
        x[44..52].copy_from_slice(&0x00f0_0000u64.to_le_bytes());
        checksum(&mut x[..52]);
        let table = parse_sdt(&x).unwrap();
        let root = RootTable::parse(&table).unwrap();
        assert_eq!(root.len(), 2);
        assert_eq!(root.physical_at(0), Some(0x1_0000_9000));
        assert_eq!(root.physical_at(1), Some(0xf0_0000));
        assert_eq!(root.physical_at(2), None);
        let mut r = sdt(b"RSDT", 40);
        r[36..40].copy_from_slice(&0xabcd_4000u32.to_le_bytes());
        checksum(&mut r[..40]);
        let t = parse_sdt(&r).unwrap();
        assert_eq!(
            RootTable::parse(&t).unwrap().physical_at(0),
            Some(0xabcd_4000)
        );
    }
    #[test]
    fn root_directory_rejects_duplicate_and_excess_entries() {
        let mut duplicate = sdt(b"XSDT", 52);
        duplicate[36..44].copy_from_slice(&0x1000u64.to_le_bytes());
        duplicate[44..52].copy_from_slice(&0x1000u64.to_le_bytes());
        checksum(&mut duplicate[..52]);
        let table = parse_sdt(&duplicate).unwrap();
        assert_eq!(RootTable::parse(&table).err(), Some(TableError::DuplicateRootEntry));

        let length = SDT_HEADER_LEN + (MAX_ROOT_ENTRIES + 1) * 8;
        let mut oversized = vec![0u8; length];
        oversized[..4].copy_from_slice(b"XSDT");
        oversized[4..8].copy_from_slice(&(length as u32).to_le_bytes());
        for index in 0..=MAX_ROOT_ENTRIES {
            let offset = SDT_HEADER_LEN + index * 8;
            oversized[offset..offset + 8].copy_from_slice(&((index as u64 + 1) * 4096).to_le_bytes());
        }
        checksum(&mut oversized);
        let table = parse_sdt(&oversized).unwrap();
        assert_eq!(RootTable::parse(&table).err(), Some(TableError::RootEntryLimit));
    }
    #[test]
    fn madt_counts_enabled_cpu_and_io_apic() {
        let mut m = sdt(b"APIC", 44 + 8 + 12 + 16);
        m[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
        m[44..52].copy_from_slice(&[0, 8, 0, 1, 1, 0, 0, 0]);
        m[52..64].copy_from_slice(&[1, 12, 2, 0, 0, 0, 0xc0, 0xfe, 0, 0, 0, 0]);
        m[64..80].copy_from_slice(&[9, 16, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0]);
        checksum(&mut m[..80]);
        let table = parse_sdt(&m).unwrap();
        let info = parse_madt(&table).unwrap();
        assert_eq!(info.enabled_lapic, 1);
        assert_eq!(info.enabled_x2apic, 1);
        assert_eq!(info.io_apics, 1);
        assert_eq!(info.entries, 3);
        assert_eq!(info.io_apic_bases(), Some(&[0xfec0_0000u64][..]));
        assert_eq!(info.io_apic_ids(), Some(&[2u8][..]));
    }

    /// A MADT with one processor, the given I/O APICs as (id, base,
    /// first GSI) and the given 10-byte override entries as (bus,
    /// source, GSI, flags).
    fn madt_with_routes(io_apics: &[(u8, u32, u32)], overrides: &[(u8, u8, u32, u16)]) -> MadtSummary {
        let mut m = [0u8; 44 + 8 + 12 * 4 + 10 * 20];
        m[0..4].copy_from_slice(b"APIC");
        m[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
        m[44..52].copy_from_slice(&[0, 8, 0, 1, 1, 0, 0, 0]);
        let mut cursor = 52;
        for &(id, base, gsi) in io_apics {
            m[cursor..cursor + 4].copy_from_slice(&[1, 12, id, 0]);
            m[cursor + 4..cursor + 8].copy_from_slice(&base.to_le_bytes());
            m[cursor + 8..cursor + 12].copy_from_slice(&gsi.to_le_bytes());
            cursor += 12;
        }
        for &(bus, source, gsi, flags) in overrides {
            m[cursor..cursor + 4].copy_from_slice(&[2, 10, bus, source]);
            m[cursor + 4..cursor + 8].copy_from_slice(&gsi.to_le_bytes());
            m[cursor + 8..cursor + 10].copy_from_slice(&flags.to_le_bytes());
            cursor += 10;
        }
        m[4..8].copy_from_slice(&(cursor as u32).to_le_bytes());
        checksum(&mut m[..cursor]);
        parse_madt(&parse_sdt(&m[..cursor]).unwrap()).unwrap()
    }

    #[test]
    fn madt_routes_isa_irqs_through_their_overrides_to_one_io_apic() {
        // QEMU 8.2.2 `acpi_build_madt`: one I/O APIC at 0xfec00000 from
        // GSI 0, IRQ 0 overridden to GSI 2 (flags 0) and the PCI IRQs
        // 5, 9, 10, 11 to themselves, active high and level (0xd).
        let qemu = madt_with_routes(
            &[(0, 0xfec0_0000, 0)],
            &[(0, 0, 2, 0), (0, 5, 5, 0xd), (0, 9, 9, 0xd), (0, 10, 10, 0xd), (0, 11, 11, 0xd)],
        );
        assert_eq!(qemu.entries, 7);
        assert_eq!(qemu.isa_irq_route(4), Some((4, 0)));
        assert_eq!(qemu.isa_irq_route(0), Some((2, 0)));
        assert_eq!(qemu.isa_irq_route(9), Some((9, 0xd)));
        assert_eq!(qemu.isa_irq_route(15), Some((15, 0)));
        assert_eq!(qemu.isa_irq_route(16), None);
        assert_eq!(qemu.io_apic_for_gsi(4), Some((0, 0, 0xfec0_0000, 0)));
        assert_eq!(qemu.io_apic_for_gsi(1000), Some((0, 0, 0xfec0_0000, 0)));
        // An override can name any GSI, and a second I/O APIC serves the
        // GSIs from its own first one.
        let two = madt_with_routes(
            &[(3, 0xfec0_1000, 24), (2, 0xfec0_0000, 0)],
            &[(0, 4, 30, 0xf)],
        );
        assert_eq!(two.isa_irq_route(4), Some((30, 0xf)));
        assert_eq!(two.io_apic_for_gsi(30), Some((0, 3, 0xfec0_1000, 24)));
        assert_eq!(two.io_apic_for_gsi(24), Some((0, 3, 0xfec0_1000, 24)));
        assert_eq!(two.io_apic_for_gsi(23), Some((1, 2, 0xfec0_0000, 0)));
        // No I/O APIC at or below the GSI, or two starting at one GSI.
        let high = madt_with_routes(&[(1, 0xfec0_0000, 8)], &[]);
        assert_eq!(high.io_apic_for_gsi(7), None);
        assert_eq!(high.io_apic_for_gsi(8), Some((0, 1, 0xfec0_0000, 8)));
        let twins = madt_with_routes(&[(1, 0xfec0_0000, 0), (2, 0xfec0_1000, 0)], &[]);
        assert_eq!(twins.io_apic_for_gsi(4), None);
        let three = madt_with_routes(
            &[(1, 0xfec0_0000, 0), (2, 0xfec0_1000, 24), (3, 0xfec0_2000, 24)],
            &[],
        );
        assert_eq!(three.io_apic_for_gsi(4), Some((0, 1, 0xfec0_0000, 0)));
        assert_eq!(three.io_apic_for_gsi(30), None);
    }

    #[test]
    fn madt_isa_route_is_unknown_when_an_override_is_lost_or_doubled() {
        // Two overrides for one source.
        let doubled = madt_with_routes(&[(0, 0xfec0_0000, 0)], &[(0, 4, 4, 0), (0, 4, 20, 0)]);
        assert_eq!(doubled.isa_irq_route(4), None);
        assert_eq!(doubled.isa_irq_route(3), Some((3, 0)));
        // An override on a bus other than ISA cannot be kept.
        let other_bus = madt_with_routes(&[(0, 0xfec0_0000, 0)], &[(1, 7, 7, 0)]);
        assert_eq!(other_bus.isa_irq_route(4), None);
        // More overrides than are kept.
        let many: [(u8, u8, u32, u16); MAX_ISA_OVERRIDES + 1] =
            core::array::from_fn(|index| (0, index as u8 % 16, 100 + index as u32, 0));
        assert_eq!(madt_with_routes(&[], &many).isa_irq_route(4), None);
        let kept: [(u8, u8, u32, u16); MAX_ISA_OVERRIDES] =
            core::array::from_fn(|index| (0, index as u8, 100 + index as u32, 0));
        let all = madt_with_routes(&[], &kept);
        assert_eq!(all.isa_irq_route(4), Some((104, 0)));
        assert_eq!(all.isa_irq_route(15), Some((115, 0)));
        // More I/O APICs than are kept: no GSI can be placed.
        let mut lost = madt_with_routes(&[(0, 0xfec0_0000, 0)], &[]);
        lost.io_apics = MAX_RECORDED_IO_APICS + 1;
        assert_eq!(lost.io_apic_for_gsi(4), None);
        // A short override entry is malformed.
        let mut m = [0u8; 44 + 8 + 9];
        m[0..4].copy_from_slice(b"APIC");
        m[4..8].copy_from_slice(&(44u32 + 8 + 9).to_le_bytes());
        m[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
        m[44..52].copy_from_slice(&[0, 8, 0, 1, 1, 0, 0, 0]);
        m[52..61].copy_from_slice(&[2, 9, 0, 4, 4, 0, 0, 0, 0]);
        checksum(&mut m);
        assert_eq!(parse_madt(&parse_sdt(&m).unwrap()), Err(TableError::InvalidMadtEntry));
    }

    #[test]
    fn madt_keeps_io_apic_addresses_and_admits_when_it_cannot() {
        let build = |count: usize| {
            let len = 44 + 8 + 12 * count;
            let mut m = [0u8; 44 + 8 + 12 * (MAX_RECORDED_IO_APICS + 1)];
            m[0..4].copy_from_slice(b"APIC");
            m[4..8].copy_from_slice(&(len as u32).to_le_bytes());
            m[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
            m[44..52].copy_from_slice(&[0, 8, 0, 1, 1, 0, 0, 0]);
            for index in 0..count {
                let offset = 52 + 12 * index;
                let address = 0xfec0_0000u32 + 0x1000 * index as u32;
                m[offset..offset + 4].copy_from_slice(&[1, 12, index as u8, 0]);
                m[offset + 4..offset + 8].copy_from_slice(&address.to_le_bytes());
            }
            checksum(&mut m[..len]);
            parse_madt(&parse_sdt(&m[..len]).unwrap()).unwrap()
        };
        let kept = build(MAX_RECORDED_IO_APICS);
        let bases = kept.io_apic_bases().unwrap();
        assert_eq!(bases.len(), MAX_RECORDED_IO_APICS);
        assert_eq!(bases[0], 0xfec0_0000);
        assert_eq!(bases[MAX_RECORDED_IO_APICS - 1], 0xfec0_0000 + 0x1000 * (MAX_RECORDED_IO_APICS as u64 - 1));
        let over = build(MAX_RECORDED_IO_APICS + 1);
        assert_eq!(over.io_apics, MAX_RECORDED_IO_APICS + 1);
        assert_eq!(over.io_apic_bases(), None);
        assert_eq!(over.io_apic_ids(), None);
        let ids = kept.io_apic_ids().unwrap();
        assert!(ids.iter().enumerate().all(|(index, &id)| id == index as u8));
        assert_eq!(ids.len(), MAX_RECORDED_IO_APICS);
    }

    /// An HPET table as QEMU 8.2.2 `build_hpet` writes it: block ID
    /// 0x8086a201, a system-memory GAS at 0xfed00000, then zeros.
    fn hpet(space: u8, base: u64, length: usize) -> [u8; 128] {
        let mut bytes = sdt(b"HPET", length);
        bytes[8] = 1;
        bytes[36..40].copy_from_slice(&0x8086_a201_u32.to_le_bytes());
        bytes[40] = space;
        bytes[44..52].copy_from_slice(&base.to_le_bytes());
        checksum(&mut bytes[..length]);
        bytes
    }

    fn hpet_table(bytes: &[u8], length: usize) -> Sdt<'_> {
        Sdt { signature: *b"HPET", bytes: &bytes[..length] }
    }

    #[test]
    fn hpet_as_qemu_builds_it_names_one_system_memory_block() {
        let bytes = hpet(0, 0xfed0_0000, 56);
        assert_eq!(parse_hpet(&hpet_table(&bytes, 56)), Ok(0xfed0_0000));
        assert_eq!(
            parse_hpet(&Sdt { signature: *b"HPEU", bytes: &bytes[..56] }),
            Err(TableError::WrongSignature)
        );
        assert_eq!(parse_hpet(&hpet_table(&bytes, 55)), Err(TableError::InvalidHpet));
        // I/O space, a zero base, or a block running off the top.
        for (space, base) in [(1, 0xfed0_0000), (0, 0), (0, u64::MAX - 0x3ff)] {
            let bad = hpet(space, base, 56);
            assert_eq!(parse_hpet(&hpet_table(&bad, 56)), Err(TableError::InvalidHpet), "{space} {base:#x}");
        }
        assert_eq!(parse_hpet(&hpet_table(&hpet(0, u64::MAX - 0x400, 56), 56)), Ok(u64::MAX - 0x400));
    }

    #[test]
    fn every_programmable_hpet_block_is_also_fenced_at_the_same_base() {
        // The timer reader is a strict subset of the fencing reader: a
        // block that may be programmed must never escape the fence.
        let spaces = [0u8, 1, 2, 0x7f];
        let bases = [0, 0x1000, 0xfed0_0000, 0xfed0_0400, (1 << 52) - 0x1000, 1 << 52, u64::MAX - 0x3ff, u64::MAX & !0xfff];
        let ids = [0x8086_a201, 0x8086_a200, 0x0000_a201, 0xffff_a201, 0x1022_0001];
        for length in [55, 56, 64] {
            for &space in &spaces {
                for &base in &bases {
                    for &id in &ids {
                        let bytes = hpet_timer(length, space, base, id);
                        let table = parse_sdt(&bytes[..length]).unwrap();
                        let strict = parse_hpet_timer_block(&table);
                        let fenced = parse_hpet(&table);
                        if let Ok(block) = strict {
                            assert_eq!(fenced, Ok(block.base), "{length} {space} {base:#x} {id:#x}");
                        }
                        if length < HPET_TABLE_LEN {
                            assert_eq!(strict, Err(TableError::InvalidHpet));
                            assert_eq!(fenced, Err(TableError::InvalidHpet));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn hpet_blocks_are_kept_or_the_set_is_unknown() {
        let good = hpet(0, 0xfed0_0000, 56);
        let mut blocks = HpetBlocks::new();
        assert_eq!(blocks.bases(), Some(&[][..]));
        blocks.observe(&hpet_table(&good, 56));
        assert_eq!(blocks.bases(), Some(&[0xfed0_0000][..]));
        let bad = hpet(1, 0xfed0_0000, 56);
        blocks.observe(&hpet_table(&bad, 56));
        assert_eq!(blocks.bases(), None);

        let mut full = HpetBlocks::new();
        for _ in 0..MAX_HPET_BLOCKS {
            full.observe(&hpet_table(&good, 56));
        }
        assert_eq!(full.bases().map(<[u64]>::len), Some(MAX_HPET_BLOCKS));
        full.observe(&hpet_table(&good, 56));
        assert_eq!(full.bases(), None);
    }

    #[test]
    fn ecam_must_not_alias_an_hpet_block() {
        let madt = MadtSummary {
            local_apic_phys: 0xfee0_0000,
            flags: 0,
            enabled_lapic: 1,
            enabled_x2apic: 0,
            online_capable: 0,
            io_apics: 0,
            entries: 1,
            io_apic_bases: [0; MAX_RECORDED_IO_APICS],
            io_apic_ids: [0; MAX_RECORDED_IO_APICS],
            io_apic_gsi_bases: [0; MAX_RECORDED_IO_APICS],
            isa_overrides: [(0, 0, 0); MAX_ISA_OVERRIDES],
            isa_override_count: 0,
            isa_overrides_incomplete: false,
        };
        let mut owned = OwnedWindows::from_madt(&madt);
        owned.add_hpet(0xfed0_0000);
        assert_eq!(
            owned.windows().unwrap()[1],
            MmioWindow { base: 0xfed0_0000, length: 0x1000 }
        );
        // A block that straddles a page boundary owns both pages.
        owned.add_hpet(0xfed1_0e00);
        assert_eq!(
            owned.windows().unwrap()[2],
            MmioWindow { base: 0xfed1_0000, length: 0x2000 }
        );
        let clear = mcfg(&[(0xb000_0000, 0, 0, 255)]);
        let clear = parse_mcfg_bytes(&clear, 60).unwrap();
        assert_eq!(ecam_mmio_conflict(&clear, owned.windows().unwrap()), None);
        // One bus of ECAM is 1 MiB: bus 0 at 0xfed00000 covers the block.
        let alias = mcfg(&[(0xfed0_0000, 0, 0, 0)]);
        let alias = parse_mcfg_bytes(&alias, 60).unwrap();
        assert_eq!(
            ecam_mmio_conflict(&alias, owned.windows().unwrap()).map(|(_, window)| window.base),
            Some(0xfed0_0000)
        );
    }

    #[test]
    fn tpm_windows_join_the_ecam_ownership_check() {
        let madt = MadtSummary {
            local_apic_phys: 0xfee0_0000,
            flags: 0,
            enabled_lapic: 1,
            enabled_x2apic: 0,
            online_capable: 0,
            io_apics: 0,
            entries: 1,
            io_apic_bases: [0; MAX_RECORDED_IO_APICS],
            io_apic_ids: [0; MAX_RECORDED_IO_APICS],
            io_apic_gsi_bases: [0; MAX_RECORDED_IO_APICS],
            isa_overrides: [(0, 0, 0); MAX_ISA_OVERRIDES],
            isa_override_count: 0,
            isa_overrides_incomplete: false,
        };
        // QEMU's tpm-tis: TPM2 start method 6 with a zero address.
        let fifo = parse_tpm2(&parse_sdt(&tpm2(4, 76, 6, 0)).unwrap()).unwrap();
        assert_eq!(tpm_fifo_base(fifo), Some(TPM_FIFO_DEFAULT_BASE));
        let mut owned = OwnedWindows::from_madt(&madt);
        assert_eq!(owned.add_tpm(Tpm2Discovery::Declared(fifo)), TpmOwnership::Fifo);
        assert_eq!(
            owned.windows().unwrap()[1],
            MmioWindow { base: 0xfed4_0000, length: 0x5000 }
        );
        // ECAM bus 0 at 0xfed00000 spans 1 MiB and covers every locality.
        let alias = mcfg(&[(0xfed0_0000, 0, 0, 0)]);
        let alias = parse_mcfg_bytes(&alias, 60).unwrap();
        assert_eq!(
            ecam_mmio_conflict(&alias, owned.windows().unwrap()).map(|(_, window)| window.base),
            Some(0xfed4_0000)
        );
        // A declared FIFO address is used as given.
        assert_eq!(tpm_fifo_base(Tpm2Interface::Fifo { base: Some(0xfed5_0000) }), Some(0xfed5_0000));
        assert_eq!(tpm_fifo_base(Tpm2Interface::Crb { control_area: 0xfed4_0040 }), None);

        let mut crb = OwnedWindows::from_madt(&madt);
        assert_eq!(
            crb.add_tpm(Tpm2Discovery::Declared(Tpm2Interface::Crb { control_area: 0xfed4_0040 })),
            TpmOwnership::CrbControl
        );
        // The control area at 0x40 is assumed to span a page, so it owns two.
        assert_eq!(crb.windows().unwrap()[1], MmioWindow { base: 0xfed4_0000, length: 0x2000 });

        let mut none = OwnedWindows::from_madt(&madt);
        assert_eq!(none.add_tpm(Tpm2Discovery::Absent), TpmOwnership::None);
        assert_eq!(none.windows().unwrap().len(), 1);
        let mut other = OwnedWindows::from_madt(&madt);
        assert_eq!(
            other.add_tpm(Tpm2Discovery::Declared(Tpm2Interface::Unsupported { start_method: 2 })),
            TpmOwnership::Unlisted
        );
        assert_eq!(other.windows().unwrap().len(), 1);
        for broken in [Tpm2Discovery::Invalid, Tpm2Discovery::Ambiguous] {
            let mut owned = OwnedWindows::from_madt(&madt);
            assert_eq!(owned.add_tpm(broken), TpmOwnership::Unlisted);
            assert!(owned.windows().is_none());
        }
    }

    #[test]
    fn owned_windows_cover_apics_and_iommus_and_refuse_when_incomplete() {
        let mut madt = MadtSummary {
            local_apic_phys: 0xfee0_0000,
            flags: 0,
            enabled_lapic: 1,
            enabled_x2apic: 0,
            online_capable: 0,
            io_apics: 1,
            entries: 2,
            io_apic_bases: [0; MAX_RECORDED_IO_APICS],
            io_apic_ids: [0; MAX_RECORDED_IO_APICS],
            io_apic_gsi_bases: [0; MAX_RECORDED_IO_APICS],
            isa_overrides: [(0, 0, 0); MAX_ISA_OVERRIDES],
            isa_override_count: 0,
            isa_overrides_incomplete: false,
        };
        madt.io_apic_bases[0] = 0xfec0_0000;
        let mut owned = OwnedWindows::from_madt(&madt);
        owned.add_iommu(0xfed9_0000);
        assert_eq!(
            owned.windows().unwrap(),
            &[
                MmioWindow { base: 0xfee0_0000, length: 0x1000 },
                MmioWindow { base: 0xfec0_0000, length: 0x1000 },
                MmioWindow { base: 0xfed9_0000, length: IOMMU_WINDOW_ASSUMED },
            ][..]
        );
        owned.mark_incomplete();
        assert_eq!(owned.windows(), None);

        // An I/O APIC the summary could not keep leaves the set unknown.
        madt.io_apics = MAX_RECORDED_IO_APICS + 1;
        assert_eq!(OwnedWindows::from_madt(&madt).windows(), None);

        // Filling every slot is fine; one window more is not.
        madt.io_apics = MAX_RECORDED_IO_APICS;
        let mut full = OwnedWindows::from_madt(&madt);
        for unit in 0..MAX_OWNED_WINDOWS - 1 - MAX_RECORDED_IO_APICS {
            full.add_iommu(0x1_0000_0000 + 0x1_0000 * unit as u64);
        }
        assert_eq!(full.windows().map(<[MmioWindow]>::len), Some(MAX_OWNED_WINDOWS));
        full.add_iommu(0x2_0000_0000);
        assert_eq!(full.windows(), None);
    }

    #[test]
    fn ecam_must_not_alias_owned_register_windows() {
        let summary = parse_mcfg_bytes(&mcfg(&[(0xb000_0000, 0, 0, 255)]), 60).unwrap();
        let region = summary.regions()[0];
        // QEMU q35: VT-d, I/O APIC and local APIC are all clear of ECAM.
        let clear = [
            MmioWindow::pages(0xfed9_0000, 0x1000),
            MmioWindow::pages(0xfec0_0000, 0x20),
            MmioWindow::pages(0xfee0_0000, 0x1000),
        ];
        assert_eq!(ecam_mmio_conflict(&summary, &clear), None);
        // Inside, at the first page and at the last page of the span.
        for base in [0xb123_4000u64, 0xb000_0000, 0xbfff_f000] {
            let owned = [clear[0], MmioWindow::pages(base, 0x20)];
            assert_eq!(ecam_mmio_conflict(&summary, &owned), Some((region, owned[1])));
        }
        // Just outside either end does not conflict.
        for base in [0xafff_f000u64, 0xc000_0000] {
            assert_eq!(ecam_mmio_conflict(&summary, &[MmioWindow::pages(base, 0x1000)]), None);
        }
        // A window straddling the start of the span conflicts.
        let straddle = MmioWindow::pages(0xafff_f000, 0x2000);
        assert_eq!(ecam_mmio_conflict(&summary, &[straddle]), Some((region, straddle)));
        // A second region is checked too.
        let two = parse_mcfg_bytes(&mcfg(&[(0xb000_0000, 0, 0, 127), (0xe000_0000, 1, 0, 3)]), 76).unwrap();
        let in_second = MmioWindow::pages(0xe03f_f000, 0x1000);
        assert_eq!(ecam_mmio_conflict(&two, &[in_second]), Some((two.regions()[1], in_second)));
        assert_eq!(ecam_mmio_conflict(&two, &[MmioWindow::pages(0xe040_0000, 0x1000)]), None);
        // Page rounding: an unaligned register block covers whole pages.
        assert_eq!(MmioWindow::pages(0xfec0_0010, 0x20), MmioWindow { base: 0xfec0_0000, length: 0x1000 });
        assert_eq!(MmioWindow::pages(0xfec0_0ff0, 0x20), MmioWindow { base: 0xfec0_0000, length: 0x2000 });
        assert_eq!(MmioWindow::pages(0xfec0_0000, 0), MmioWindow { base: 0xfec0_0000, length: 0x1000 });
    }
    #[test]
    fn rejects_duplicate_enabled_apic_ids_within_and_across_record_types() {
        let lapic = [0, 8, 0, 7, 1, 0, 0, 0];
        let duplicate_lapic = [0, 8, 1, 7, 1, 0, 0, 0];
        let x2apic = [9, 16, 0, 0, 7, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0];
        for records in [
            [&lapic[..], &duplicate_lapic[..]],
            [&lapic[..], &x2apic[..]],
        ] {
            let mut bytes = sdt(b"APIC", MADT_FIXED_LEN + records.iter().map(|r| r.len()).sum::<usize>());
            bytes[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
            let mut offset = MADT_FIXED_LEN;
            for record in records {
                bytes[offset..offset + record.len()].copy_from_slice(record);
                offset += record.len();
            }
            checksum(&mut bytes[..offset]);
            let table = parse_sdt(&bytes).unwrap();
            assert_eq!(parse_madt(&table), Err(TableError::DuplicateProcessorId));
        }
    }
    #[test]
    fn enabled_processor_count_is_bounded_to_kernel_boot_capacity() {
        let length = MADT_FIXED_LEN + MAX_MADT_PROCESSORS * 8 + 16;
        let mut bytes = vec![0u8; length];
        bytes[..4].copy_from_slice(b"APIC");
        bytes[4..8].copy_from_slice(&(length as u32).to_le_bytes());
        bytes[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
        for id in 0..MAX_MADT_PROCESSORS {
            let offset = MADT_FIXED_LEN + id * 8;
            bytes[offset..offset + 8].copy_from_slice(&[
                0, 8, id as u8, id as u8, 1, 0, 0, 0,
            ]);
        }
        let x2apic_offset = MADT_FIXED_LEN + MAX_MADT_PROCESSORS * 8;
        bytes[x2apic_offset..x2apic_offset + 16]
            .copy_from_slice(&[9, 16, 0, 0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0]);
        checksum(&mut bytes);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(parse_madt(&table), Err(TableError::TooManyProcessors));
    }
    #[test]
    fn madt_uses_page_aligned_64_bit_local_apic_address_override() {
        let address = 0x1_0000_0000u64;
        let mut m = sdt(b"APIC", 56);
        m[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
        m[44..48].copy_from_slice(&[5, 12, 0, 0]);
        m[48..56].copy_from_slice(&address.to_le_bytes());
        checksum(&mut m[..56]);
        let table = parse_sdt(&m).unwrap();
        assert_eq!(parse_madt(&table).unwrap().local_apic_phys, address);
    }
    #[test]
    fn madt_rejects_malformed_or_ambiguous_local_apic_overrides() {
        let mut short = sdt(b"APIC", 55);
        short[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
        short[44..55].copy_from_slice(&[5, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        checksum(&mut short[..55]);
        assert_eq!(parse_madt(&parse_sdt(&short).unwrap()), Err(TableError::InvalidMadtEntry));

        let mut duplicate = sdt(b"APIC", 68);
        duplicate[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
        duplicate[44..56].copy_from_slice(&[5, 12, 0, 0, 0, 0xf0, 0xe0, 0xfe, 0, 0, 0, 0]);
        duplicate[56..68].copy_from_slice(&[5, 12, 0, 0, 0, 0xf0, 0xe0, 0xfe, 0, 0, 0, 0]);
        checksum(&mut duplicate[..68]);
        assert_eq!(parse_madt(&parse_sdt(&duplicate).unwrap()), Err(TableError::InvalidMadtEntry));
    }
    #[test]
    fn madt_rejects_zero_or_unaligned_lapic_address() {
        let mut m = sdt(b"APIC", 44);
        assert_eq!(parse_madt(&parse_sdt(&m).unwrap()), Err(TableError::InvalidMadtEntry));
        m[36..40].copy_from_slice(&0xfee0_0001u32.to_le_bytes());
        checksum(&mut m[..44]);
        assert_eq!(parse_madt(&parse_sdt(&m).unwrap()), Err(TableError::InvalidMadtEntry));
    }
    #[test]
    fn madt_rejects_zero_unaligned_or_reserved_address_overrides() {
        for (reserved, address) in [
            (0u16, 0u64),
            (0u16, 0xfee0_0001),
            (1u16, 0xfee0_0000),
        ] {
            let mut m = sdt(b"APIC", 56);
            m[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
            m[44..46].copy_from_slice(&[5, 12]);
            m[46..48].copy_from_slice(&reserved.to_le_bytes());
            m[48..56].copy_from_slice(&address.to_le_bytes());
            checksum(&mut m[..56]);
            assert_eq!(parse_madt(&parse_sdt(&m).unwrap()), Err(TableError::InvalidMadtEntry));
        }
    }
    #[test]
    fn madt_combines_valid_override_with_unique_processor_validation() {
        let mut m = sdt(b"APIC", 44 + 8 + 12 + 16);
        m[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
        m[44..52].copy_from_slice(&[0, 8, 0, 7, 1, 0, 0, 0]);
        m[52..56].copy_from_slice(&[5, 12, 0, 0]);
        m[56..64].copy_from_slice(&0x1_0000_0000u64.to_le_bytes());
        m[64..80].copy_from_slice(&[9, 16, 0, 0, 8, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0]);
        checksum(&mut m[..80]);
        let info = parse_madt(&parse_sdt(&m).unwrap()).unwrap();
        assert_eq!(info.local_apic_phys, 0x1_0000_0000);
        assert_eq!((info.enabled_lapic, info.enabled_x2apic), (1, 1));
        m[68] = 7;
        checksum(&mut m[..80]);
        assert_eq!(parse_madt(&parse_sdt(&m).unwrap()), Err(TableError::DuplicateProcessorId));
    }
    #[test]
    fn rejects_corruption_and_zero_length_records() {
        let mut x = sdt(b"XSDT", 44);
        x[36] = 7;
        assert_eq!(parse_sdt(&x).err(), Some(TableError::BadChecksum));
        let invalid_root = sdt(b"XSDT", 41);
        let table = parse_sdt(&invalid_root).unwrap();
        assert!(matches!(
            RootTable::parse(&table),
            Err(TableError::InvalidRootEntries)
        ));
        let mut m = sdt(b"APIC", 46);
        m[44..46].copy_from_slice(&[0, 0]);
        checksum(&mut m[..46]);
        let table = parse_sdt(&m).unwrap();
        assert_eq!(parse_madt(&table), Err(TableError::InvalidMadtEntry));
        assert_eq!(sdt_length(&[0; 8]), Err(TableError::TooShort));
    }

    #[test]
    fn dmar_counts_only_bounded_remapping_structures() {
        let mut bytes = sdt(b"DMAR", 48 + 16 + 8);
        bytes[36] = 39;
        bytes[37] = 1;
        bytes[48..50].copy_from_slice(&0u16.to_le_bytes());
        bytes[50..52].copy_from_slice(&16u16.to_le_bytes());
        bytes[56..64].copy_from_slice(&0xfed9_0000u64.to_le_bytes());
        bytes[64..66].copy_from_slice(&2u16.to_le_bytes());
        bytes[66..68].copy_from_slice(&8u16.to_le_bytes());
        checksum(&mut bytes[..72]);
        let table = parse_sdt(&bytes[..72]).unwrap();
        assert_eq!(
            parse_dmar(&table),
            Ok(DmarSummary {
                host_address_width: 39,
                interrupt_remapping_supported: true,
                structures: 2,
                remapping_units: 1,
                reserved_regions: 0,
                device_scopes: 0,
            }),
        );
    }

    #[test]
    fn dmar_unit_iterator_exposes_register_base_and_exact_pci_scope_path() {
        let mut bytes = sdt(b"DMAR", 48 + 16 + 8);
        bytes[36] = 39;
        bytes[48..50].copy_from_slice(&0u16.to_le_bytes());
        bytes[50..52].copy_from_slice(&24u16.to_le_bytes());
        bytes[54..56].copy_from_slice(&0x1234u16.to_le_bytes());
        bytes[56..64].copy_from_slice(&0xfed9_0000u64.to_le_bytes());
        bytes[64..72].copy_from_slice(&[1, 8, 0, 0, 7, 0x40, 3, 1]);
        checksum(&mut bytes[..72]);
        let table = parse_sdt(&bytes[..72]).unwrap();
        let mut units = dmar_units(&table).unwrap();
        let unit = units.next().unwrap().unwrap();
        assert_eq!(unit.segment, 0x1234);
        assert_eq!(unit.register_base, 0xfed9_0000);
        assert!(!unit.include_all_pci_devices);
        let scope = unit.scopes().next().unwrap().unwrap();
        assert_eq!(scope.scope_type, 1);
        assert_eq!(scope.enumeration_id, 7);
        assert_eq!(scope.start_bus, 0x40);
        assert_eq!(scope.path_length, 1);
        assert_eq!(
            scope.path[0],
            DmarPathEntry {
                device: 3,
                function: 1
            }
        );
        assert!(units.next().is_none());
    }

    #[test]
    fn dmar_reserved_regions_say_where_and_for_which_devices() {
        // A unit, then two RMRRs: one for a USB controller at 00:14.0, one
        // for the graphics device at 00:02.0 and another endpoint.
        let mut bytes = vec![0_u8; 48 + 16 + 32 + 40];
        bytes[0..4].copy_from_slice(b"DMAR");
        bytes[4..8].copy_from_slice(&136_u32.to_le_bytes());
        bytes[36] = 38;
        bytes[48..50].copy_from_slice(&0u16.to_le_bytes());
        bytes[50..52].copy_from_slice(&16u16.to_le_bytes());
        bytes[52] = 1;
        bytes[56..64].copy_from_slice(&0xfed9_1000u64.to_le_bytes());
        let first = 64;
        bytes[first..first + 2].copy_from_slice(&1u16.to_le_bytes());
        bytes[first + 2..first + 4].copy_from_slice(&32u16.to_le_bytes());
        bytes[first + 8..first + 16].copy_from_slice(&0x3c00_0000u64.to_le_bytes());
        bytes[first + 16..first + 24].copy_from_slice(&0x3c01_ffffu64.to_le_bytes());
        bytes[first + 24..first + 32].copy_from_slice(&[1, 8, 0, 0, 0, 0, 0x14, 0]);
        let second = 96;
        bytes[second..second + 2].copy_from_slice(&1u16.to_le_bytes());
        bytes[second + 2..second + 4].copy_from_slice(&40u16.to_le_bytes());
        bytes[second + 6..second + 8].copy_from_slice(&0u16.to_le_bytes());
        bytes[second + 8..second + 16].copy_from_slice(&0x7b80_0000u64.to_le_bytes());
        bytes[second + 16..second + 24].copy_from_slice(&0x7fff_ffffu64.to_le_bytes());
        bytes[second + 24..second + 32].copy_from_slice(&[1, 8, 0, 0, 0, 0, 2, 0]);
        bytes[second + 32..second + 40].copy_from_slice(&[1, 8, 0, 0, 0, 0, 0x1f, 3]);
        checksum(&mut bytes);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(parse_dmar(&table).unwrap().reserved_regions, 2);
        let regions: Vec<_> = dmar_reserved(&table).unwrap().collect();
        assert_eq!(regions.len(), 2);
        assert_eq!((regions[0].segment, regions[0].base, regions[0].end), (0, 0x3c00_0000, 0x3c01_ffff));
        let usb: Vec<_> = regions[0].scopes().map(|scope| scope.unwrap().path[0]).collect();
        assert_eq!(usb, [DmarPathEntry { device: 0x14, function: 0 }]);
        let graphics: Vec<_> = regions[1].scopes().map(|scope| scope.unwrap().path[0]).collect();
        assert_eq!(graphics, [DmarPathEntry { device: 2, function: 0 }, DmarPathEntry { device: 0x1f, function: 3 }]);
        // The unit is not a region.
        assert_eq!(dmar_units(&table).unwrap().count(), 1);
    }

    fn dmar_bytes(units: &[(u16, u64, bool, &[(u8, u8, &[(u8, u8)])])]) -> Vec<u8> {
        let body: usize = units
            .iter()
            .map(|u| 16 + u.3.iter().map(|s| 6 + 2 * s.2.len()).sum::<usize>())
            .sum();
        let total = 48 + body;
        let mut bytes = vec![0u8; total];
        bytes[0..4].copy_from_slice(b"DMAR");
        bytes[4..8].copy_from_slice(&(total as u32).to_le_bytes());
        bytes[36] = 39;
        let mut off = 48;
        for (segment, base, include_all, scopes) in units {
            let len = 16 + scopes.iter().map(|s| 6 + 2 * s.2.len()).sum::<usize>();
            bytes[off..off + 2].copy_from_slice(&0u16.to_le_bytes());
            bytes[off + 2..off + 4].copy_from_slice(&(len as u16).to_le_bytes());
            bytes[off + 4] = if *include_all { 1 } else { 0 };
            bytes[off + 6..off + 8].copy_from_slice(&segment.to_le_bytes());
            bytes[off + 8..off + 16].copy_from_slice(&base.to_le_bytes());
            let mut cur = off + 16;
            for (kind, bus, path) in *scopes {
                bytes[cur] = *kind;
                bytes[cur + 1] = (6 + 2 * path.len()) as u8;
                bytes[cur + 5] = *bus;
                for (index, (dev, fun)) in path.iter().enumerate() {
                    bytes[cur + 6 + 2 * index] = *dev;
                    bytes[cur + 7 + 2 * index] = *fun;
                }
                cur += 6 + 2 * path.len();
            }
            off += len;
        }
        checksum(&mut bytes);
        bytes
    }

    #[test]
    fn dmar_group_resolves_endpoint_and_include_all_claims() {
        // Endpoint claim with deduplicated group enumeration.
        let bytes = dmar_bytes(&[(
            0,
            0xfed9_0000,
            false,
            &[
                (1, 0x40, &[(3, 1)][..]),
                (1, 0x40, &[(3, 2)][..]),
                (1, 0x40, &[(3, 1)][..]),
                (1, 0x41, &[(1, 0)][..]),
            ],
        )]);
        let table = parse_sdt(&bytes).unwrap();
        let group = dmar_isolation_group(dmar_units(&table).unwrap(), 0, 0x40, 3, 1)
            .unwrap()
            .unwrap();
        assert_eq!(
            group.claim,
            DmarClaim {
                segment: 0,
                register_base: 0xfed9_0000,
                kind: DmarClaimKind::Endpoint,
            }
        );
        assert_eq!(group.member_count, 3);
        assert_eq!(
            group.members[..3],
            [(0x40, 3, 1), (0x40, 3, 2), (0x41, 1, 0)]
        );
        assert!(group.group_complete);
        assert_eq!(group.members[3], (u8::MAX, u8::MAX, u8::MAX));
        // Wrong bus and wrong segment are not claimed by this unit.
        assert_eq!(
            dmar_isolation_group(dmar_units(&table).unwrap(), 0, 0x42, 3, 1).unwrap(),
            None
        );
        assert_eq!(
            dmar_isolation_group(dmar_units(&table).unwrap(), 1, 0x40, 3, 1).unwrap(),
            None
        );

        // Multi-hop endpoint scopes never claim a root-bus device
        // and contribute no fabricated members.
        let bytes = dmar_bytes(&[(
            0,
            0x1000,
            false,
            &[(1, 0x40, &[(5, 0), (3, 1)][..]), (1, 0x40, &[(3, 2)][..])],
        )]);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(
            dmar_isolation_group(dmar_units(&table).unwrap(), 0, 0x40, 3, 1).unwrap(),
            None
        );
        let group = dmar_isolation_group(dmar_units(&table).unwrap(), 0, 0x40, 3, 2)
            .unwrap()
            .unwrap();
        assert_eq!(group.member_count, 1);
        assert_eq!(group.members[0], (0x40, 3, 2));
        // The multi-hop device is in the unit's group but not
        // enumerable, so the enumeration is incomplete.
        assert!(!group.group_complete);

        // Include-all yields to a same-segment endpoint claim and
        // claims everything else in its segment with an empty,
        // explicitly incomplete member list. The segment-1
        // endpoint scope claims only in segment 1.
        let bytes = dmar_bytes(&[
            (0, 0x1000, true, &[]),
            (0, 0x2000, false, &[(1, 0x40, &[(3, 1)][..])]),
            (1, 0x3000, false, &[(1, 0x40, &[(3, 1)][..])]),
        ]);
        let table = parse_sdt(&bytes).unwrap();
        let group = dmar_isolation_group(dmar_units(&table).unwrap(), 0, 0x40, 3, 1)
            .unwrap()
            .unwrap();
        assert_eq!(group.claim.kind, DmarClaimKind::Endpoint);
        assert_eq!(group.claim.register_base, 0x2000);
        let group = dmar_isolation_group(dmar_units(&table).unwrap(), 0, 0x40, 7, 0)
            .unwrap()
            .unwrap();
        assert_eq!(group.claim.kind, DmarClaimKind::IncludeAll);
        assert_eq!(group.claim.register_base, 0x1000);
        assert_eq!(group.member_count, 0);
        assert!(!group.group_complete);
        let group = dmar_isolation_group(dmar_units(&table).unwrap(), 1, 0x40, 3, 1)
            .unwrap()
            .unwrap();
        assert_eq!(group.claim.register_base, 0x3000);
    }

    #[test]
    fn a_sub_hierarchy_scope_takes_what_is_below_its_bridge() {
        // QEMU 8.2's q35 table: endpoints and its root port 00:02.0 as a
        // sub-hierarchy, no include-all; the port forwards bus 1.
        let bytes = dmar_bytes(&[(0, 0xfed9_0000, false, &[(1, 0, &[(3, 0)][..]), (2, 0, &[(2, 0)][..])])]);
        let table = parse_sdt(&bytes).unwrap();
        let port = |bus: u8, device: u8, function: u8| ((bus, device, function) == (0, 2, 0)).then_some((1, 1));
        let ep = dmar_subhierarchy_endpoint(dmar_units(&table).unwrap(), 0, (1, 0, 0), port).unwrap();
        assert_eq!((ep.bus(), ep.unit_base(), ep.claim()), (1, 0xfed9_0000, TranslationClaim::DmarSubHierarchy));
        assert_eq!(ep.firmware_group(), (false, 0));
        // Not below the bridge, or the bridge gone: unclaimed.
        assert_eq!(dmar_subhierarchy_endpoint(dmar_units(&table).unwrap(), 0, (2, 0, 0), port), Err(TableError::UnclaimedDevice));
        assert_eq!(dmar_subhierarchy_endpoint(dmar_units(&table).unwrap(), 0, (1, 0, 0), |_, _, _| None), Err(TableError::UnclaimedDevice));
        // Another segment's scope claims nothing here.
        assert_eq!(dmar_subhierarchy_endpoint(dmar_units(&table).unwrap(), 1, (1, 0, 0), port), Err(TableError::UnclaimedDevice));
        // Two units reaching the bus, or a scope of more than one hop: refused.
        let two = dmar_bytes(&[(0, 0x1000, false, &[(2, 0, &[(2, 0)][..])]), (0, 0x2000, false, &[(2, 0, &[(2, 0)][..])])]);
        let table = parse_sdt(&two).unwrap();
        assert_eq!(dmar_subhierarchy_endpoint(dmar_units(&table).unwrap(), 0, (1, 0, 0), port), Err(TableError::AmbiguousDmarClaim));
        let deep = dmar_bytes(&[(0, 0x1000, false, &[(2, 0, &[(2, 0), (0, 0)][..])])]);
        let table = parse_sdt(&deep).unwrap();
        assert_eq!(dmar_subhierarchy_endpoint(dmar_units(&table).unwrap(), 0, (1, 0, 0), port), Err(TableError::AmbiguousDmarClaim));
        assert_eq!(dmar_subhierarchy_endpoint(dmar_units(&table).unwrap(), 0, (1, 32, 0), port), Err(TableError::InvalidDmar));
    }

    #[test]
    fn translated_endpoint_carries_only_the_firmware_resolved_unit() {
        let bytes = dmar_bytes(&[
            (0, 0x1000, true, &[]),
            (0, 0x2000, false, &[(1, 0x40, &[(3, 1)][..])]),
            (1, 0x3000, false, &[(1, 0x40, &[(3, 1)][..])]),
        ]);
        let table = parse_sdt(&bytes).unwrap();
        let ep = dmar_translated_endpoint(dmar_units(&table).unwrap(), 0, 0x40, 3, 1).unwrap();
        assert_eq!(
            (ep.segment(), ep.bus(), ep.device(), ep.function(), ep.unit_base()),
            (0, 0x40, 3, 1, 0x2000)
        );
        assert_eq!(ep.claim(), TranslationClaim::DmarEndpoint);
        assert_eq!(ep.firmware_group(), (true, 1));
        let ep = dmar_translated_endpoint(dmar_units(&table).unwrap(), 0, 0x40, 7, 0).unwrap();
        assert_eq!(ep.unit_base(), 0x1000);
        assert_eq!(ep.claim(), TranslationClaim::DmarIncludeAll);
        assert_eq!(ep.firmware_group(), (false, 0));
        let ep = dmar_translated_endpoint(dmar_units(&table).unwrap(), 1, 0x40, 3, 1).unwrap();
        assert_eq!((ep.segment(), ep.unit_base()), (1, 0x3000));
        assert_eq!(ep.firmware_group(), (true, 1));

        // No include-all unit in segment 1: an unscoped device there
        // is unclaimed, not silently given some other unit.
        assert_eq!(
            dmar_translated_endpoint(dmar_units(&table).unwrap(), 1, 0x40, 7, 0),
            Err(TableError::UnclaimedDevice)
        );
        // Ambiguous claims and bad BDFs stay errors.
        let bytes = dmar_bytes(&[
            (0, 0x1000, false, &[(1, 0x40, &[(3, 1)][..])]),
            (0, 0x2000, false, &[(1, 0x40, &[(3, 1)][..])]),
        ]);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(
            dmar_translated_endpoint(dmar_units(&table).unwrap(), 0, 0x40, 3, 1),
            Err(TableError::AmbiguousDmarClaim)
        );
        assert_eq!(
            dmar_translated_endpoint(dmar_units(&table).unwrap(), 0, 0x40, 32, 0),
            Err(TableError::InvalidDmar)
        );
        // The parser already refuses an unusable register base; the
        // resolver refuses one again for units that did not come from
        // it, rather than binding a domain to it.
        for base in [0u64, 0x2004] {
            let bytes = dmar_bytes(&[(0, base, false, &[(1, 0x40, &[(3, 1)][..])])]);
            assert_eq!(dmar_units(&parse_sdt(&bytes).unwrap()).err(), Some(TableError::InvalidDmar));
            let unit = DmarUnit {
                segment: 0,
                register_base: base,
                include_all_pci_devices: true,
                scope_bytes: &[],
            };
            assert_eq!(
                dmar_translated_endpoint([Ok(unit)].into_iter(), 0, 0x40, 3, 1),
                Err(TableError::InvalidDmar)
            );
        }
    }

    #[test]
    fn dmar_group_refuses_ambiguous_invalid_and_unresolved_claims() {
        // Two same-segment units endpoint-claiming one device
        // contradict; the segment-1 claimant is unaffected.
        let bytes = dmar_bytes(&[
            (0, 0x1000, false, &[(1, 0x40, &[(3, 1)][..])]),
            (0, 0x2000, false, &[(1, 0x40, &[(3, 1)][..])]),
            (1, 0x3000, false, &[(1, 0x40, &[(3, 1)][..])]),
        ]);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(
            dmar_isolation_group(dmar_units(&table).unwrap(), 0, 0x40, 3, 1),
            Err(TableError::AmbiguousDmarClaim)
        );
        let group = dmar_isolation_group(dmar_units(&table).unwrap(), 1, 0x40, 3, 1)
            .unwrap()
            .unwrap();
        assert_eq!(group.claim.register_base, 0x3000);

        // Sub-hierarchy presence blocks include-all/unclaimed
        // outcomes: membership below the bridge is unresolvable
        // from ACPI alone.
        let bytes = dmar_bytes(&[
            (0, 0x1000, true, &[]),
            (0, 0x2000, false, &[(2, 0x40, &[(5, 0)][..])]),
        ]);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(
            dmar_isolation_group(dmar_units(&table).unwrap(), 0, 0x40, 9, 0),
            Err(TableError::AmbiguousDmarClaim)
        );
        // ...but an explicit endpoint claim still wins, and the
        // other unit's sub-hierarchy scope does not taint the
        // winning unit's (complete) enumeration.
        let bytes = dmar_bytes(&[
            (0, 0x2000, false, &[(2, 0x40, &[(5, 0)][..])]),
            (0, 0x1000, false, &[(1, 0x40, &[(3, 1)][..])]),
        ]);
        let table = parse_sdt(&bytes).unwrap();
        let group = dmar_isolation_group(dmar_units(&table).unwrap(), 0, 0x40, 3, 1)
            .unwrap()
            .unwrap();
        assert_eq!(group.claim.kind, DmarClaimKind::Endpoint);
        assert!(group.group_complete);

        // Sub-hierarchy scope in the winning unit itself makes
        // its enumeration incomplete (subtree siblings missing).
        let bytes = dmar_bytes(&[(
            0,
            0x1000,
            false,
            &[(1, 0x40, &[(3, 1)][..]), (2, 0x40, &[(5, 0)][..])],
        )]);
        let table = parse_sdt(&bytes).unwrap();
        let group = dmar_isolation_group(dmar_units(&table).unwrap(), 0, 0x40, 3, 1)
            .unwrap()
            .unwrap();
        assert_eq!(group.claim.kind, DmarClaimKind::Endpoint);
        assert!(!group.group_complete);

        // Two include-all units in one segment contradict; in
        // different segments each claims only its own.
        let bytes = dmar_bytes(&[(0, 0x1000, true, &[]), (0, 0x2000, true, &[])]);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(
            dmar_isolation_group(dmar_units(&table).unwrap(), 0, 0x40, 3, 1),
            Err(TableError::AmbiguousDmarClaim)
        );
        let bytes = dmar_bytes(&[(0, 0x1000, true, &[]), (1, 0x2000, true, &[])]);
        let table = parse_sdt(&bytes).unwrap();
        let group = dmar_isolation_group(dmar_units(&table).unwrap(), 1, 0x40, 3, 1)
            .unwrap()
            .unwrap();
        assert_eq!(group.claim.register_base, 0x2000);

        // Out-of-range device/function refuses before any matching.
        assert_eq!(
            dmar_isolation_group(dmar_units(&table).unwrap(), 0, 0x40, 32, 0),
            Err(TableError::InvalidDmar)
        );
        assert_eq!(
            dmar_isolation_group(dmar_units(&table).unwrap(), 0, 0x40, 3, 8),
            Err(TableError::InvalidDmar)
        );

        // Endpoint established first: a later include-all yields.
        let bytes = dmar_bytes(&[
            (0, 0x2000, false, &[(1, 0x40, &[(3, 1)][..])]),
            (0, 0x1000, true, &[]),
        ]);
        let table = parse_sdt(&bytes).unwrap();
        let group = dmar_isolation_group(dmar_units(&table).unwrap(), 0, 0x40, 3, 1)
            .unwrap()
            .unwrap();
        assert_eq!(group.claim.register_base, 0x2000);

        // Sub-hierarchy alone blocks resolution entirely.
        let bytes = dmar_bytes(&[(0, 0x1000, false, &[(2, 0x40, &[(5, 0)][..])])]);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(
            dmar_isolation_group(dmar_units(&table).unwrap(), 0, 0x40, 9, 0),
            Err(TableError::AmbiguousDmarClaim)
        );

        // Sub-hierarchy on another bus does not block this bus.
        let bytes = dmar_bytes(&[
            (0, 0x1000, true, &[]),
            (0, 0x2000, false, &[(2, 0x41, &[(5, 0)][..])]),
        ]);
        let table = parse_sdt(&bytes).unwrap();
        let group = dmar_isolation_group(dmar_units(&table).unwrap(), 0, 0x40, 9, 0)
            .unwrap()
            .unwrap();
        assert_eq!(group.claim.kind, DmarClaimKind::IncludeAll);

        // A malformed later unit fails the whole resolution closed
        // even after a valid endpoint winner exists.
        let bytes = dmar_bytes(&[
            (0, 0x1000, false, &[(1, 0x40, &[(3, 1)][..])]),
            (0, 0x2000, false, &[(1, 0x40, &[(32, 0)][..])]),
        ]);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(
            dmar_isolation_group(dmar_units(&table).unwrap(), 0, 0x40, 3, 1),
            Err(TableError::InvalidDmar)
        );
    }

    #[test]
    fn dmar_group_cap_binds_only_the_winning_unit() {
        let paths: Vec<[(u8, u8); 1]> = (0..65u8).map(|i| [(i / 8, i % 8)]).collect();
        let scopes: Vec<(u8, u8, &[(u8, u8)])> =
            paths.iter().map(|p| (1, 0x40, &p[..])).collect();
        // Winning unit with >64 endpoint scopes: fail closed.
        let bytes = dmar_bytes(&[(0, 0x1000, false, &scopes[..])]);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(
            dmar_isolation_group(dmar_units(&table).unwrap(), 0, 0x40, 0, 0),
            Err(TableError::InvalidDmar)
        );
        // A losing unit with >64 scopes does not poison resolution:
        // (31, 7) is outside the generated paths, claimed cleanly
        // by the second unit.
        let bytes = dmar_bytes(&[
            (0, 0x1000, false, &scopes[..]),
            (0, 0x2000, false, &[(1, 0x40, &[(31, 7)][..])]),
        ]);
        let table = parse_sdt(&bytes).unwrap();
        let group = dmar_isolation_group(dmar_units(&table).unwrap(), 0, 0x40, 31, 7)
            .unwrap()
            .unwrap();
        assert_eq!(group.claim.register_base, 0x2000);
        assert_eq!(group.member_count, 1);

        // Exactly at the cap: succeeds with a complete group.
        let paths64: Vec<[(u8, u8); 1]> = (0..64u8).map(|i| [(i / 8, i % 8)]).collect();
        let scopes64: Vec<(u8, u8, &[(u8, u8)])> =
            paths64.iter().map(|p| (1, 0x40, &p[..])).collect();
        let bytes = dmar_bytes(&[(0, 0x1000, false, &scopes64[..])]);
        let table = parse_sdt(&bytes).unwrap();
        let group = dmar_isolation_group(dmar_units(&table).unwrap(), 0, 0x40, 0, 0)
            .unwrap()
            .unwrap();
        assert_eq!(group.member_count, 64);
        assert!(group.group_complete);
    }

    /// Set the enumeration id of every device scope, in table order.
    fn set_scope_ids(bytes: &mut [u8], ids: &[u8]) {
        let mut ids = ids.iter();
        let mut off = 48;
        while off < bytes.len() {
            let len = usize::from(u16::from_le_bytes([bytes[off + 2], bytes[off + 3]]));
            let mut cur = off + 16;
            while cur < off + len {
                bytes[cur + 4] = *ids.next().unwrap();
                cur += usize::from(bytes[cur + 1]);
            }
            off += len;
        }
        assert!(ids.next().is_none());
        checksum(bytes);
    }

    fn ioapic_scopes(units: &[(u16, u64, bool, &[(u8, u8, &[(u8, u8)])])], ids: &[u8]) -> DmarIoApicScopes {
        let mut bytes = dmar_bytes(units);
        set_scope_ids(&mut bytes, ids);
        let table = parse_sdt(&bytes).unwrap();
        dmar_ioapic_scopes(dmar_units(&table).unwrap()).unwrap()
    }

    #[test]
    fn dmar_ioapic_source_id_comes_from_one_single_hop_scope() {
        // QEMU 8.2.2 `build_dmar_q35`: the EDU endpoint, then the I/O
        // APIC scope (type 3, id 0, start bus 0xff, path 00.0), giving
        // Linux's sid 0xff00.
        let units: &[(u16, u64, bool, &[(u8, u8, &[(u8, u8)])])] =
            &[(0, 0xfed9_0000, true, &[(1, 0, &[(2, 0)][..]), (3, 0xff, &[(0, 0)][..])])];
        let scopes = ioapic_scopes(units, &[0, 0]);
        assert_eq!(scopes.len(), 1);
        assert_eq!(
            scopes.source_for(0),
            Ok(DmarIoApicSource { segment: 0, register_base: 0xfed9_0000, source_id: 0xff00 }),
        );
        // The endpoint scope with the same enumeration id is not one.
        assert_eq!(scopes.source_for(1), Err(DmarIoApicError::NotListed));

        // Device and function both reach the source-id, on the unit
        // and segment that list the scope.
        let units: &[(u16, u64, bool, &[(u8, u8, &[(u8, u8)])])] = &[
            (0, 0x1000, false, &[(3, 0x00, &[(0x1e, 0x7)][..])]),
            (2, 0x2000, false, &[(3, 0xf0, &[(0x1f, 0x5)][..])]),
        ];
        let scopes = ioapic_scopes(units, &[8, 9]);
        assert_eq!(
            scopes.source_for(8),
            Ok(DmarIoApicSource { segment: 0, register_base: 0x1000, source_id: 0x00f7 }),
        );
        assert_eq!(
            scopes.source_for(9),
            Ok(DmarIoApicSource { segment: 2, register_base: 0x2000, source_id: 0xf0fd }),
        );
        // HPET (type 4) and namespace (type 5) scopes are not I/O APICs.
        let units: &[(u16, u64, bool, &[(u8, u8, &[(u8, u8)])])] =
            &[(0, 0x1000, false, &[(4, 0, &[(0x1f, 0)][..]), (5, 0, &[(0, 0)][..])])];
        let scopes = ioapic_scopes(units, &[0, 0]);
        assert_eq!(scopes.len(), 0);
        assert_eq!(scopes.source_for(0), Err(DmarIoApicError::NotListed));
    }

    #[test]
    fn dmar_ioapic_source_refuses_duplicates_bridges_and_lost_scopes() {
        // Two scopes for one id, on one unit or on two.
        let units: &[(u16, u64, bool, &[(u8, u8, &[(u8, u8)])])] =
            &[(0, 0x1000, false, &[(3, 0xff, &[(0, 0)][..]), (3, 0xfe, &[(0, 0)][..])])];
        assert_eq!(ioapic_scopes(units, &[0, 0]).source_for(0), Err(DmarIoApicError::Duplicate));
        let units: &[(u16, u64, bool, &[(u8, u8, &[(u8, u8)])])] = &[
            (0, 0x1000, false, &[(3, 0xff, &[(0, 0)][..])]),
            (0, 0x2000, false, &[(3, 0xff, &[(0, 0)][..])]),
        ];
        let scopes = ioapic_scopes(units, &[5, 5]);
        assert_eq!(scopes.source_for(5), Err(DmarIoApicError::Duplicate));
        // A duplicate of another id does not hide this one.
        let units: &[(u16, u64, bool, &[(u8, u8, &[(u8, u8)])])] = &[(
            0,
            0x1000,
            false,
            &[(3, 0xff, &[(0, 0)][..]), (3, 0xff, &[(0, 1)][..]), (3, 0xff, &[(0, 2)][..])],
        )];
        let scopes = ioapic_scopes(units, &[1, 1, 2]);
        assert_eq!(scopes.source_for(1), Err(DmarIoApicError::Duplicate));
        assert_eq!(scopes.source_for(2).map(|s| s.source_id), Ok(0xff02));

        // A path through a bridge needs configuration reads; refused.
        let units: &[(u16, u64, bool, &[(u8, u8, &[(u8, u8)])])] =
            &[(0, 0x1000, false, &[(3, 0, &[(0x1c, 0), (0, 0)][..])])];
        assert_eq!(ioapic_scopes(units, &[0]).source_for(0), Err(DmarIoApicError::BridgedPath));

        // Exactly the cap is complete; one more is not, for every id.
        let paths: Vec<[(u8, u8); 1]> = (0..17u8).map(|i| [(i, 0)]).collect();
        let all: Vec<(u8, u8, &[(u8, u8)])> = paths.iter().map(|p| (3, 0xff, &p[..])).collect();
        let ids: Vec<u8> = (0..17u8).collect();
        let units: &[(u16, u64, bool, &[(u8, u8, &[(u8, u8)])])] = &[(0, 0x1000, false, &all[..16])];
        let scopes = ioapic_scopes(units, &ids[..16]);
        assert_eq!(scopes.len(), MAX_DMAR_IOAPIC_SCOPES);
        assert_eq!(scopes.source_for(15).map(|s| s.source_id), Ok(0xff78));
        let units: &[(u16, u64, bool, &[(u8, u8, &[(u8, u8)])])] = &[(0, 0x1000, false, &all[..])];
        let scopes = ioapic_scopes(units, &ids);
        assert_eq!(scopes.source_for(0), Err(DmarIoApicError::Incomplete));
        assert_eq!(scopes.source_for(16), Err(DmarIoApicError::Incomplete));

        // A malformed scope fails the whole table.
        let mut bytes = dmar_bytes(&[(0, 0x1000, false, &[(3, 0xff, &[(0, 0)][..])])]);
        bytes[64 + 6] = 32;
        checksum(&mut bytes);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(dmar_ioapic_scopes(dmar_units(&table).unwrap()), Err(TableError::InvalidDmar));
    }

    #[test]
    fn dmar_scope_iterator_rejects_invalid_device_paths_and_reserved_flags() {
        let mut bad_path = sdt(b"DMAR", 48 + 16 + 8);
        bad_path[36] = 39;
        bad_path[48..50].copy_from_slice(&0u16.to_le_bytes());
        bad_path[50..52].copy_from_slice(&24u16.to_le_bytes());
        bad_path[56..64].copy_from_slice(&0xfed9_0000u64.to_le_bytes());
        bad_path[64..72].copy_from_slice(&[1, 8, 0, 0, 0, 0, 32, 0]);
        checksum(&mut bad_path[..72]);
        let table = parse_sdt(&bad_path[..72]).unwrap();
        let unit = dmar_units(&table).unwrap().next().unwrap().unwrap();
        assert_eq!(unit.scopes().next(), Some(Err(TableError::InvalidDmar)));

        let mut bad_flags = sdt(b"DMAR", 48 + 16);
        bad_flags[36] = 39;
        bad_flags[48..50].copy_from_slice(&0u16.to_le_bytes());
        bad_flags[50..52].copy_from_slice(&16u16.to_le_bytes());
        bad_flags[52] = 0x80;
        bad_flags[56..64].copy_from_slice(&0xfed9_0000u64.to_le_bytes());
        checksum(&mut bad_flags[..64]);
        let table = parse_sdt(&bad_flags[..64]).unwrap();
        assert!(matches!(
            dmar_units(&table).unwrap().next(),
            Some(Err(TableError::InvalidDmar)),
        ));
    }

    #[test]
    fn dmar_rejects_bad_headers_ranges_and_structure_lengths() {
        let mut bad_width = sdt(b"DMAR", 48);
        bad_width[36] = 64;
        checksum(&mut bad_width[..48]);
        assert_eq!(
            parse_dmar(&parse_sdt(&bad_width[..48]).unwrap()),
            Err(TableError::InvalidDmar),
        );

        let mut bad_unit = sdt(b"DMAR", 64);
        bad_unit[48..50].copy_from_slice(&0u16.to_le_bytes());
        bad_unit[50..52].copy_from_slice(&16u16.to_le_bytes());
        bad_unit[56..64].copy_from_slice(&0xfed9_0001u64.to_le_bytes());
        checksum(&mut bad_unit[..64]);
        assert_eq!(
            parse_dmar(&parse_sdt(&bad_unit[..64]).unwrap()),
            Err(TableError::InvalidDmar),
        );

        let mut truncated = sdt(b"DMAR", 52);
        truncated[48..50].copy_from_slice(&0u16.to_le_bytes());
        truncated[50..52].copy_from_slice(&16u16.to_le_bytes());
        checksum(&mut truncated[..52]);
        assert_eq!(
            parse_dmar(&parse_sdt(&truncated[..52]).unwrap()),
            Err(TableError::InvalidDmar),
        );

        let mut bad_scope = sdt(b"DMAR", 48 + 24);
        bad_scope[48..50].copy_from_slice(&0u16.to_le_bytes());
        bad_scope[50..52].copy_from_slice(&24u16.to_le_bytes());
        bad_scope[56..64].copy_from_slice(&0xfed9_0000u64.to_le_bytes());
        bad_scope[64] = 1;
        bad_scope[65] = 7;
        checksum(&mut bad_scope[..72]);
        assert_eq!(
            parse_dmar(&parse_sdt(&bad_scope[..72]).unwrap()),
            Err(TableError::InvalidDmar),
        );
    }

    #[test]
    fn ivrs_counts_known_hardware_blocks_and_rejects_malformed_records() {
        let mut bytes = sdt(b"IVRS", 48 + 24);
        bytes[48] = 0x10;
        bytes[49] = 0x5a;
        bytes[50..52].copy_from_slice(&24u16.to_le_bytes());
        bytes[52..54].copy_from_slice(&0x4321u16.to_le_bytes());
        bytes[54..56].copy_from_slice(&0x80u16.to_le_bytes());
        bytes[56..64].copy_from_slice(&0xfed9_0000u64.to_le_bytes());
        bytes[64..66].copy_from_slice(&0x1234u16.to_le_bytes());
        checksum(&mut bytes[..72]);
        let table = parse_sdt(&bytes[..72]).unwrap();
        assert_eq!(
            parse_ivrs(&table),
            Ok(IvrsSummary {
                structures: 1,
                hardware_blocks: 1
            }),
        );
        let block = ivrs_hardware_blocks(&table)
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        assert_eq!(block.kind, 0x10);
        assert_eq!(block.flags, 0x5a);
        assert_eq!(block.device_id, 0x4321);
        assert_eq!(block.capability_offset, 0x80);
        assert_eq!(block.register_base, 0xfed9_0000);
        assert_eq!(block.segment, 0x1234);

        let mut truncated = sdt(b"IVRS", 68);
        truncated[48] = 0x10;
        truncated[50..52].copy_from_slice(&20u16.to_le_bytes());
        checksum(&mut truncated[..68]);
        assert_eq!(
            parse_ivrs(&parse_sdt(&truncated[..68]).unwrap()),
            Err(TableError::InvalidIvrs),
        );
    }

    #[test]
    fn ivrs_hardware_block_matches_device_select_ranges_and_aliases() {
        let mut bytes = sdt(b"IVRS", 48 + 24 + 4 + 8 + 4 + 4 + 8 + 4);
        bytes[48] = 0x10;
        bytes[50..52].copy_from_slice(&56u16.to_le_bytes());
        bytes[56..64].copy_from_slice(&0xfed9_0000u64.to_le_bytes());
        let entries = 72;
        bytes[entries..entries + 4].copy_from_slice(&[0x02, 0x34, 0x12, 0]);
        bytes[entries + 4..entries + 12].copy_from_slice(&[0x42, 0x78, 0x56, 0, 0xbc, 0x9a, 0, 0]);
        bytes[entries + 12..entries + 16].copy_from_slice(&[0x03, 0x00, 0x20, 0]);
        bytes[entries + 16..entries + 20].copy_from_slice(&[0x04, 0xff, 0x20, 0]);
        bytes[entries + 20..entries + 28]
            .copy_from_slice(&[0x43, 0x00, 0x30, 0, 0x00, 0x40, 0, 0]);
        bytes[entries + 28..entries + 32].copy_from_slice(&[0x04, 1, 0x30, 0]);
        checksum(&mut bytes[..104]);
        let table = parse_sdt(&bytes[..104]).unwrap();
        let unit = ivrs_hardware_blocks(&table)
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        assert_eq!(unit.contains_device(0x1234), Ok(true));
        assert_eq!(unit.contains_device(0x5678), Ok(true));
        assert_eq!(unit.contains_device(0x9abc), Ok(true));
        assert_eq!(unit.contains_device(0x2000), Ok(true));
        assert_eq!(unit.contains_device(0x20ff), Ok(true));
        assert_eq!(unit.contains_device(0x2100), Ok(false));
        assert_eq!(unit.contains_device(0x3001), Ok(true));
        assert_eq!(unit.contains_device(0x4001), Ok(true));
        assert_eq!(unit.contains_device(0x4002), Ok(false));
    }

    #[test]
    fn the_fixtures_other_modules_test_with_are_what_the_parsers_make() {
        let bytes = dmar_bytes(&[(0, 0xfed9_0000, false, &[(1, 0x40, &[(3, 1)][..]), (1, 0x40, &[(3, 2)][..])])]);
        let table = parse_sdt(&bytes).unwrap();
        let mut members = [(u8::MAX, u8::MAX, u8::MAX); MAX_DMAR_GROUP_DEVICES];
        members[..2].copy_from_slice(&[(0x40, 3, 1), (0x40, 3, 2)]);
        assert_eq!(
            dmar_isolation_group(dmar_units(&table).unwrap(), 0, 0x40, 3, 1).unwrap(),
            Some(DmarIsolationGroup::for_test(
                DmarClaim::for_test(0, 0xfed9_0000, DmarClaimKind::Endpoint), members, 2, true)),
        );
        // The endpoint fixtures leave out only the diagnostic group count.
        let endpoint = dmar_translated_endpoint(dmar_units(&table).unwrap(), 0, 0x40, 3, 1).unwrap();
        assert_eq!(
            TranslatedEndpoint { firmware_group: (false, 0), ..endpoint },
            TranslatedEndpoint::host_test_fixture(0, 0x40, 3, 1, 0xfed9_0000),
        );

        let bytes = ivrs_bytes(&[(0, 0x2000, &[0x02, 0x34, 0x12, 0])]);
        let table = parse_sdt(&bytes).unwrap();
        let mut members = [u16::MAX; MAX_IVRS_GROUP_DEVICES];
        members[0] = 0x1234;
        assert_eq!(
            ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 0, 0x1234).unwrap(),
            Some(IvrsIsolationGroup::for_test(
                IvrsClaim::for_test(0, 0x2000, IvrsClaimKind::Specific), members, 1, true)),
        );
        let endpoint = ivrs_translated_endpoint(ivrs_hardware_blocks(&table).unwrap(), 0, 0x12, 6, 4).unwrap();
        assert_eq!(
            TranslatedEndpoint { firmware_group: (false, 0), ..endpoint },
            TranslatedEndpoint::host_test_fixture_amdvi(0, 0x12, 6, 4, 0x2000),
        );
    }

    fn ivrs_bytes(blocks: &[(u16, u64, &[u8])]) -> Vec<u8> {
        let total = 48 + blocks.iter().map(|b| 24 + b.2.len()).sum::<usize>();
        let mut bytes = vec![0u8; total];
        bytes[0..4].copy_from_slice(b"IVRS");
        bytes[4..8].copy_from_slice(&(total as u32).to_le_bytes());
        let mut off = 48;
        for (segment, base, entries) in blocks {
            let len = 24 + entries.len();
            bytes[off] = 0x10;
            bytes[off + 2..off + 4].copy_from_slice(&(len as u16).to_le_bytes());
            bytes[off + 8..off + 16].copy_from_slice(&base.to_le_bytes());
            bytes[off + 16..off + 18].copy_from_slice(&segment.to_le_bytes());
            bytes[off + 24..off + len].copy_from_slice(entries);
            off += len;
        }
        checksum(&mut bytes);
        bytes
    }

    #[test]
    fn ivrs_group_resolves_specific_claim_with_full_enumeration() {
        let specific_entries: &[u8] = &[
            0x02, 0x34, 0x12, 0, //
            0x42, 0x78, 0x56, 0, 0xbc, 0x9a, 0, 0,  //
            0x03, 0x00, 0x20, 0, 0x04, 0x02, 0x20, 0, //
            0x43, 0x00, 0x30, 0, 0x00, 0x40, 0, 0, 0x04, 0x01, 0x30, 0,
        ];
        let all_entries: &[u8] = &[0x01, 0, 0, 0];
        for blocks in [
            &[(0, 0x2000, specific_entries), (0, 0x3000, all_entries)][..],
            &[(0, 0x3000, all_entries), (0, 0x2000, specific_entries)][..],
        ] {
            let bytes = ivrs_bytes(blocks);
            let table = parse_sdt(&bytes).unwrap();
            let group =
                ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 0, 0x2001)
                    .unwrap()
                    .unwrap();
            assert_eq!(
                group.claim,
                IvrsClaim {
                    segment: 0,
                    register_base: 0x2000,
                    kind: IvrsClaimKind::Specific,
                }
            );
            assert_eq!(
                group.members[..group.member_count],
                [0x1234, 0x5678, 0x9abc, 0x2000, 0x2001, 0x2002, 0x3000, 0x3001, 0x4000, 0x4001]
            );
            assert!(group.group_complete);
            assert_eq!(group.members[group.member_count], u16::MAX);
            // Unlisted requester falls to the All block: incomplete,
            // and its (empty) specific list is not the group.
            let group =
                ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 0, 0x9999)
                    .unwrap()
                    .unwrap();
            assert_eq!(group.claim.kind, IvrsClaimKind::All);
            assert_eq!(group.claim.register_base, 0x3000);
            assert_eq!(group.member_count, 0);
            assert!(!group.group_complete);
        }
    }

    #[test]
    fn ivrs_translated_endpoint_carries_only_the_firmware_resolved_unit() {
        let specific: &[u8] = &[0x02, 0x34, 0x12, 0];
        let all: &[u8] = &[0x01, 0, 0, 0];
        let bytes = ivrs_bytes(&[(0, 0x2000, specific), (0, 0x3000, all)]);
        let table = parse_sdt(&bytes).unwrap();
        // 0x1234 is 12:06.4.
        let ep = ivrs_translated_endpoint(ivrs_hardware_blocks(&table).unwrap(), 0, 0x12, 6, 4)
            .unwrap();
        assert_eq!(
            (ep.segment(), ep.bus(), ep.device(), ep.function(), ep.unit_base(), ep.claim()),
            (0, 0x12, 6, 4, 0x2000, TranslationClaim::IvrsSpecific)
        );
        assert_eq!(ep.firmware_group(), (true, 1));
        let ep = ivrs_translated_endpoint(ivrs_hardware_blocks(&table).unwrap(), 0, 0x12, 6, 5)
            .unwrap();
        assert_eq!((ep.unit_base(), ep.claim()), (0x3000, TranslationClaim::IvrsAll));
        assert_eq!(ep.firmware_group(), (false, 0));

        let bytes = ivrs_bytes(&[(0, 0x2000, specific)]);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(
            ivrs_translated_endpoint(ivrs_hardware_blocks(&table).unwrap(), 0, 0x12, 6, 5),
            Err(TableError::UnclaimedDevice)
        );
        assert_eq!(
            ivrs_translated_endpoint(ivrs_hardware_blocks(&table).unwrap(), 1, 0x12, 6, 4),
            Err(TableError::UnclaimedDevice)
        );
        for (device, function) in [(32, 0), (6, 8)] {
            assert_eq!(
                ivrs_translated_endpoint(ivrs_hardware_blocks(&table).unwrap(), 0, 0x12, device, function),
                Err(TableError::InvalidIvrs)
            );
        }
        let bytes = ivrs_bytes(&[(0, 0x2000, specific), (0, 0x3000, specific)]);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(
            ivrs_translated_endpoint(ivrs_hardware_blocks(&table).unwrap(), 0, 0x12, 6, 4),
            Err(TableError::AmbiguousIvrsClaim)
        );
        for base in [0u64, 0x2004] {
            let block = IvrsHardwareBlock {
                kind: 0x10,
                flags: 0,
                device_id: 0x10,
                capability_offset: 0x40,
                register_base: base,
                segment: 0,
                device_entries: specific,
            };
            assert_eq!(
                ivrs_translated_endpoint([Ok(block)].into_iter(), 0, 0x12, 6, 4),
                Err(TableError::InvalidIvrs)
            );
        }
    }

    #[test]
    fn ivrs_group_refuses_ambiguous_malformed_and_overflow_winners() {
        let specific: &[u8] = &[0x02, 0x34, 0x12, 0];
        let all: &[u8] = &[0x01, 0, 0, 0];

        // Two specific claimants in one segment contradict; the
        // other segment's claimant is unaffected.
        let bytes = ivrs_bytes(&[
            (0, 0x2000, specific),
            (0, 0x3000, specific),
            (1, 0x4000, specific),
        ]);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(
            ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 0, 0x1234),
            Err(TableError::AmbiguousIvrsClaim)
        );
        let group =
            ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 1, 0x1234)
                .unwrap()
                .unwrap();
        assert_eq!(group.claim.register_base, 0x4000);

        // Two All blocks in one segment contradict.
        let bytes = ivrs_bytes(&[(0, 0x2000, all), (0, 0x3000, all)]);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(
            ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 0, 0x1234),
            Err(TableError::AmbiguousIvrsClaim)
        );

        // Segment isolation: a segment-1 specific claim does not
        // displace the segment-0 All claim, and vice versa.
        let bytes = ivrs_bytes(&[(1, 0x4000, specific), (0, 0x3000, all)]);
        let table = parse_sdt(&bytes).unwrap();
        let group =
            ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 0, 0x1234)
                .unwrap()
                .unwrap();
        assert_eq!(group.claim.kind, IvrsClaimKind::All);
        let group =
            ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 1, 0x1234)
                .unwrap()
                .unwrap();
        assert_eq!(group.claim.kind, IvrsClaimKind::Specific);

        // Malformed later block fails closed after a winner exists.
        let bytes = ivrs_bytes(&[(0, 0x2000, specific), (0, 0x3000, &[0xff, 0, 0, 0][..])]);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(
            ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 0, 0x1234),
            Err(TableError::InvalidIvrs)
        );

        // An unenumerated entry kind in the winning block makes
        // the enumeration incomplete (not an error).
        let with_unenumerated: &[u8] = &[0x02, 0x34, 0x12, 0, 0x05, 0, 0, 0, 0, 0, 0, 0];
        let bytes = ivrs_bytes(&[(0, 0x2000, with_unenumerated)]);
        let table = parse_sdt(&bytes).unwrap();
        let group =
            ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 0, 0x1234)
                .unwrap()
                .unwrap();
        assert_eq!(group.claim.kind, IvrsClaimKind::Specific);
        assert!(!group.group_complete);

        // Winning enumeration over the cap fails closed; a losing
        // block's oversized range does not poison resolution.
        let huge_range: &[u8] = &[0x03, 0x00, 0x00, 0, 0x04, 0xff, 0x00, 0];
        let bytes = ivrs_bytes(&[(0, 0x2000, huge_range)]);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(
            ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 0, 0x0080),
            Err(TableError::InvalidIvrs)
        );
        let bytes = ivrs_bytes(&[(0, 0x2000, huge_range), (0, 0x3000, specific)]);
        let table = parse_sdt(&bytes).unwrap();
        let group =
            ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 0, 0x1234)
                .unwrap()
                .unwrap();
        assert_eq!(group.claim.register_base, 0x3000);
    }

    /// An IVHD special entry: type 0x48, then handle, requester ID and
    /// variety in the extended dword.
    fn special(handle: u8, device_id: u16, variety: u8) -> [u8; 8] {
        let id = device_id.to_le_bytes();
        [0x48, 0, 0, 0, handle, id[0], id[1], variety]
    }

    fn madt_with_io_apics(ids: &[u8]) -> MadtSummary {
        let mut madt = MadtSummary {
            local_apic_phys: 0xfee0_0000,
            flags: 0,
            enabled_lapic: 1,
            enabled_x2apic: 0,
            online_capable: 0,
            io_apics: ids.len(),
            entries: 1 + ids.len(),
            io_apic_bases: [0; MAX_RECORDED_IO_APICS],
            io_apic_ids: [0; MAX_RECORDED_IO_APICS],
            io_apic_gsi_bases: [0; MAX_RECORDED_IO_APICS],
            isa_overrides: [(0, 0, 0); MAX_ISA_OVERRIDES],
            isa_override_count: 0,
            isa_overrides_incomplete: false,
        };
        for (slot, &id) in madt.io_apic_ids.iter_mut().zip(ids) {
            *slot = id;
        }
        madt
    }

    fn specials_of(bytes: &[u8]) -> Result<IvrsSpecialDevices, TableError> {
        let table = parse_sdt(bytes).unwrap();
        let mut all = IvrsSpecialDevices::empty();
        for block in ivrs_hardware_blocks(&table).unwrap() {
            all.merge(&block?.special_devices()?)?;
        }
        Ok(all)
    }

    #[test]
    fn ivrs_special_entry_reads_qemu_southbridge_ioapic() {
        // QEMU 8.2.2 build_amd_iommu with intremap=on:
        // (1 << 56) | (IOAPIC_SB_DEVID << 40) | 0x48, little endian.
        let qemu = ((1u64 << 56) | ((0x14u64 << 3) << 40) | 0x48).to_le_bytes();
        assert_eq!(qemu, special(0, 0x00a0, 1));
        let mut entries = vec![0x01, 0, 0, 0];
        entries.extend_from_slice(&qemu);
        entries.extend_from_slice(&special(7, 0x00a8, 2));
        let specials = specials_of(&ivrs_bytes(&[(0, 0xfed8_0000, &entries)])).unwrap();
        assert_eq!(specials.len(), 2);
        let devices: Vec<_> = specials.iter().collect();
        assert_eq!(devices[0].variety(), IvrsSpecialVariety::IoApic);
        assert_eq!(devices[0].handle(), 0);
        assert_eq!(devices[0].device_id(), IVRS_SOUTHBRIDGE_IOAPIC_DEVICE_ID);
        assert_eq!(devices[0].segment(), 0);
        assert_eq!(devices[0].unit_base(), 0xfed8_0000);
        assert_eq!(devices[1].variety(), IvrsSpecialVariety::Hpet);
        assert_eq!(devices[1].handle(), 7);
        assert_eq!(devices[1].device_id(), 0x00a8);
        // The QEMU table's one I/O APIC (MADT ID 0) is tied.
        assert_eq!(specials.ioapic_sources(&madt_with_io_apics(&[0])), Ok(1));

        // An entry after End is padding, not a special device.
        let mut padded = vec![0x00, 0, 0, 0];
        padded.extend_from_slice(&special(0, 0x00a0, 1));
        assert_eq!(specials_of(&ivrs_bytes(&[(0, 0x1000, &padded)])).unwrap().len(), 0);
        // A special entry on another segment keeps that segment.
        let other = specials_of(&ivrs_bytes(&[(3, 0x1000, &special(0, 0x00a0, 1))])).unwrap();
        assert_eq!(other.iter().next().unwrap().segment(), 3);
    }

    #[test]
    fn ivrs_special_entries_refuse_unknown_duplicate_or_too_many() {
        for variety in [0u8, 3, 0xff] {
            assert_eq!(
                specials_of(&ivrs_bytes(&[(0, 0x1000, &special(0, 0x00a0, variety))])),
                Err(TableError::InvalidIvrs)
            );
        }
        // The same I/O APIC twice, in one block or across two.
        let mut twice = special(0, 0x00a0, 1).to_vec();
        twice.extend_from_slice(&special(0, 0x00a8, 1));
        assert_eq!(specials_of(&ivrs_bytes(&[(0, 0x1000, &twice)])), Err(TableError::InvalidIvrs));
        let one = special(0, 0x00a0, 1);
        assert_eq!(
            specials_of(&ivrs_bytes(&[(0, 0x1000, &one), (0, 0x2000, &one)])),
            Err(TableError::InvalidIvrs)
        );
        // The same handle as I/O APIC and HPET is two devices.
        let mut both = special(0, 0x00a0, 1).to_vec();
        both.extend_from_slice(&special(0, 0x00a8, 2));
        assert_eq!(specials_of(&ivrs_bytes(&[(0, 0x1000, &both)])).unwrap().len(), 2);
        // One more than fits refuses; exactly the limit is kept.
        let many = |count: usize| {
            let mut entries = Vec::new();
            for handle in 0..count {
                entries.extend_from_slice(&special(handle as u8, 0x00a0, 1));
            }
            entries
        };
        let full = many(MAX_IVRS_SPECIAL_DEVICES);
        assert_eq!(
            specials_of(&ivrs_bytes(&[(0, 0x1000, &full)])).unwrap().len(),
            MAX_IVRS_SPECIAL_DEVICES
        );
        let over = many(MAX_IVRS_SPECIAL_DEVICES + 1);
        assert_eq!(specials_of(&ivrs_bytes(&[(0, 0x1000, &over)])), Err(TableError::InvalidIvrs));
        // A malformed list refuses before any special entry is read.
        let mut broken = special(0, 0x00a0, 1).to_vec();
        broken.extend_from_slice(&[0x03, 0, 0x20, 0]);
        assert_eq!(specials_of(&ivrs_bytes(&[(0, 0x1000, &broken)])), Err(TableError::InvalidIvrs));
        let mut truncated = special(0, 0x00a0, 1).to_vec();
        truncated.extend_from_slice(&[0x48, 0, 0, 0]);
        assert_eq!(specials_of(&ivrs_bytes(&[(0, 0x1000, &truncated)])), Err(TableError::InvalidIvrs));
    }

    #[test]
    fn every_madt_ioapic_must_have_an_ivrs_source_and_one_the_southbridge() {
        let sb = IVRS_SOUTHBRIDGE_IOAPIC_DEVICE_ID;
        let build = |entries: &[[u8; 8]]| {
            let flat: Vec<u8> = entries.iter().flatten().copied().collect();
            specials_of(&ivrs_bytes(&[(0, 0x1000, &flat)])).unwrap()
        };
        let two = build(&[special(0, sb, 1), special(1, 0x00a1, 1)]);
        assert_eq!(two.ioapic_sources(&madt_with_io_apics(&[0, 1])), Ok(2));
        assert_eq!(two.ioapic_sources(&madt_with_io_apics(&[1, 0])), Ok(2));
        assert_eq!(two.ioapic_sources(&madt_with_io_apics(&[0])), Ok(1));
        assert_eq!(
            two.ioapic_sources(&madt_with_io_apics(&[0, 2])),
            Err(IoApicSourceError::NotInIvrs(2))
        );
        assert_eq!(
            two.ioapic_sources(&madt_with_io_apics(&[1])),
            Err(IoApicSourceError::NoSouthbridgeIoApic)
        );
        assert_eq!(two.ioapic_sources(&madt_with_io_apics(&[])), Err(IoApicSourceError::NoIoApic));
        // An HPET with the I/O APIC's ID does not stand in for it.
        let hpet = build(&[special(0, sb, 2)]);
        assert_eq!(
            hpet.ioapic_sources(&madt_with_io_apics(&[0])),
            Err(IoApicSourceError::NotInIvrs(0))
        );
        // The southbridge ID on another segment is not the southbridge.
        let flat = special(0, sb, 1);
        let far = specials_of(&ivrs_bytes(&[(1, 0x1000, &flat)])).unwrap();
        assert_eq!(
            far.ioapic_sources(&madt_with_io_apics(&[0])),
            Err(IoApicSourceError::NoSouthbridgeIoApic)
        );
        // Nothing listed at all.
        assert_eq!(
            IvrsSpecialDevices::empty().ioapic_sources(&madt_with_io_apics(&[0])),
            Err(IoApicSourceError::NotInIvrs(0))
        );
        // More I/O APICs than the MADT summary kept.
        let mut overflowing = madt_with_io_apics(&[0]);
        overflowing.io_apics = MAX_RECORDED_IO_APICS + 1;
        assert_eq!(two.ioapic_sources(&overflowing), Err(IoApicSourceError::MadtIncomplete));
    }

    #[test]
    fn ivrs_group_taints_unenumerated_entries_and_merges_duplicate_bases() {
        // Extended select/range and a special entry (0x46/0x47/0x48):
        // never matched by the group resolver,
        // never enumerated — completeness is tainted, and with no
        // other claimant the outcome is blocked as ambiguous.
        let variable: &[u8] = &[
            0x46, 0x00, 0x20, 0, 0, 0, 0, 0, //
            0x47, 0x03, 0x20, 0, 0, 0, 0, 0, //
            0x48, 0, 0, 0, 0, 0, 0, 0,
        ];
        let bytes = ivrs_bytes(&[(0, 0x2000, variable)]);
        let table = parse_sdt(&bytes).unwrap();
        let block = ivrs_hardware_blocks(&table).unwrap().next().unwrap().unwrap();
        assert_eq!(block.contains_device(0x2000), Ok(false));
        assert_eq!(
            ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 0, 0x2000),
            Err(TableError::AmbiguousIvrsClaim)
        );

        // A specific winner loses completeness when another
        // same-segment unit carries unenumerated entries (an
        // alias pair there could name this device).
        let specific: &[u8] = &[0x02, 0x34, 0x12, 0];
        let bytes = ivrs_bytes(&[(0, 0x2000, specific), (0, 0x3000, variable)]);
        let table = parse_sdt(&bytes).unwrap();
        let group = ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 0, 0x1234)
            .unwrap()
            .unwrap();
        assert_eq!(group.claim.kind, IvrsClaimKind::Specific);
        assert!(!group.group_complete);

        // 0x00 terminates the entry list: entries after it are
        // padding, never live claims or members.
        let terminated: &[u8] = &[0x02, 0x34, 0x12, 0, 0x00, 0, 0, 0, 0x02, 0x78, 0x56, 0];
        let bytes = ivrs_bytes(&[(0, 0x2000, terminated)]);
        let table = parse_sdt(&bytes).unwrap();
        let block = ivrs_hardware_blocks(&table).unwrap().next().unwrap().unwrap();
        assert_eq!(block.contains_device(0x1234), Ok(true));
        assert_eq!(block.contains_device(0x5678), Ok(false));
        let group = ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 0, 0x1234)
            .unwrap()
            .unwrap();
        assert_eq!(group.members[..group.member_count], [0x1234]);

        // Duplicate (segment, register_base) headers merge into
        // one unit's group.
        let bytes = ivrs_bytes(&[
            (0, 0x2000, &[0x02, 0x34, 0x12, 0, 0x02, 0x78, 0x56, 0][..]),
            (0, 0x2000, &[0x02, 0xbc, 0x9a, 0][..]),
        ]);
        let table = parse_sdt(&bytes).unwrap();
        let group = ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 0, 0x1234)
            .unwrap()
            .unwrap();
        assert_eq!(group.member_count, 3);
        assert_eq!(
            group.members[..group.member_count],
            [0x1234, 0x5678, 0x9abc]
        );
        assert!(group.group_complete);
    }

    #[test]
    fn ivrs_group_overflow_pairing_and_boundaries() {
        let specific: &[u8] = &[0x02, 0x34, 0x12, 0];
        let all_with_range: &[u8] = &[0x01, 0, 0, 0, 0x03, 0x00, 0x00, 0, 0x04, 0xff, 0x00, 0];
        let all: &[u8] = &[0x01, 0, 0, 0];

        // All claimant whose specific enumeration overflowed,
        // displaced by a clean Specific claimant: overflow state
        // resets with the winner, resolution succeeds.
        let bytes = ivrs_bytes(&[(0, 0x2000, all_with_range), (0, 0x3000, specific)]);
        let table = parse_sdt(&bytes).unwrap();
        let group = ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 0, 0x1234)
            .unwrap()
            .unwrap();
        assert_eq!(group.claim.register_base, 0x3000);
        assert!(group.group_complete);

        // Overflowed Specific winner retained against a later
        // All claimant: still fails closed.
        let big_range: &[u8] = &[0x03, 0x00, 0x00, 0, 0x04, 0xff, 0x00, 0];
        let bytes = ivrs_bytes(&[(0, 0x2000, big_range), (0, 0x3000, all)]);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(
            ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 0, 0x0080),
            Err(TableError::InvalidIvrs)
        );

        // Exactly at the cap succeeds complete; one past fails.
        let range64: &[u8] = &[0x03, 0x00, 0x00, 0, 0x04, 0x3f, 0x00, 0];
        let bytes = ivrs_bytes(&[(0, 0x2000, range64)]);
        let table = parse_sdt(&bytes).unwrap();
        let group = ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 0, 0x0020)
            .unwrap()
            .unwrap();
        assert_eq!(group.member_count, 64);
        assert!(group.group_complete);
        let range65: &[u8] = &[0x03, 0x00, 0x00, 0, 0x04, 0x40, 0x00, 0];
        let bytes = ivrs_bytes(&[(0, 0x2000, range65)]);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(
            ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 0, 0x0020),
            Err(TableError::InvalidIvrs)
        );

        // Duplicates at the cap never set overflow.
        let mut dup_entries = Vec::new();
        for _ in 0..70 {
            dup_entries.extend_from_slice(&[0x02, 0x34, 0x12, 0]);
        }
        let bytes = ivrs_bytes(&[(0, 0x2000, &dup_entries[..])]);
        let table = parse_sdt(&bytes).unwrap();
        let group = ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 0, 0x1234)
            .unwrap()
            .unwrap();
        assert_eq!(group.member_count, 1);
        assert!(group.group_complete);

        // Same-block Specific + All: specific wins the claim but
        // the group is incomplete (the All entry covers peers).
        let both: &[u8] = &[0x01, 0, 0, 0, 0x02, 0x34, 0x12, 0];
        let bytes = ivrs_bytes(&[(0, 0x2000, both)]);
        let table = parse_sdt(&bytes).unwrap();
        let group = ivrs_isolation_group(ivrs_hardware_blocks(&table).unwrap(), 0, 0x1234)
            .unwrap()
            .unwrap();
        assert_eq!(group.claim.kind, IvrsClaimKind::Specific);
        assert!(!group.group_complete);

        // contains_device locks: All-only matches anything; a
        // standalone 0x46 never matches.
        let bytes = ivrs_bytes(&[(0, 0x2000, all)]);
        let table = parse_sdt(&bytes).unwrap();
        let block = ivrs_hardware_blocks(&table).unwrap().next().unwrap().unwrap();
        assert_eq!(block.contains_device(0x7777), Ok(true));
        let variable_one: &[u8] = &[0x46, 0x34, 0x12, 0, 0, 0, 0, 0];
        let bytes = ivrs_bytes(&[(0, 0x2000, variable_one)]);
        let table = parse_sdt(&bytes).unwrap();
        let block = ivrs_hardware_blocks(&table).unwrap().next().unwrap().unwrap();
        assert_eq!(block.contains_device(0x1234), Ok(false));
    }

    #[test]
    fn ivrs_hardware_block_rejects_malformed_and_unsupported_device_entries() {
        for entries in [
            &[0x03, 0x20, 0, 0][..],
            &[0x03, 0x20, 0, 0, 0x04, 0x10, 0, 0],
            &[0x43, 0xfe, 0xff, 0, 0xff, 0xff, 0, 0, 0x04, 0xff, 0xff, 0],
            &[0x04, 0x20, 0, 0],
            &[0x02, 0, 0],
            &[0xff, 0, 0, 0],
        ] {
            let length = 48 + 24 + entries.len();
            let mut bytes = sdt(b"IVRS", length);
            bytes[48] = 0x10;
            bytes[50..52].copy_from_slice(&(24u16 + entries.len() as u16).to_le_bytes());
            bytes[56..64].copy_from_slice(&0xfed9_0000u64.to_le_bytes());
            bytes[72..length].copy_from_slice(entries);
            checksum(&mut bytes[..length]);
            let table = parse_sdt(&bytes[..length]).unwrap();
            assert!(matches!(
                ivrs_hardware_blocks(&table).unwrap().next(),
                Some(Err(TableError::InvalidIvrs))
            ));
        }
    }

    #[test]
    fn ivrs_extended_hardware_header_bounds_the_device_scope_list() {
        let mut bytes = sdt(b"IVRS", 48 + 40 + 4);
        bytes[48] = 0x11;
        bytes[50..52].copy_from_slice(&44u16.to_le_bytes());
        bytes[56..64].copy_from_slice(&0xfed9_0000u64.to_le_bytes());
        bytes[88..92].copy_from_slice(&[0x02, 0x34, 0x12, 0]);
        checksum(&mut bytes[..92]);
        let table = parse_sdt(&bytes[..92]).unwrap();
        let unit = ivrs_hardware_blocks(&table)
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        assert_eq!(unit.contains_device(0x1234), Ok(true));
        assert_eq!(unit.contains_device(0x5678), Ok(false));

        let mut short = sdt(b"IVRS", 48 + 24);
        short[48] = 0x11;
        short[50..52].copy_from_slice(&24u16.to_le_bytes());
        short[56..64].copy_from_slice(&0xfed9_0000u64.to_le_bytes());
        checksum(&mut short[..72]);
        assert_eq!(
            parse_ivrs(&parse_sdt(&short[..72]).unwrap()),
            Err(TableError::InvalidIvrs),
        );
    }
}
