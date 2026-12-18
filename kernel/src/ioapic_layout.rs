//! Pure I/O APIC topology validation from the MADT and register snapshots.
//!
//! No MMIO access, no_std and independently host-testable. The kernel probe
//! (`ioapic_probe.rs`) reads each declared unit's identification, version and
//! redirection-entry mask bits and hands the raw values here. Nothing in this
//! module routes, unmasks or programs an interrupt.

/// Register-select and data-window offsets inside one I/O APIC aperture.
pub const IOAPIC_REGSEL: usize = 0x00;
pub const IOAPIC_WINDOW: usize = 0x10;
/// Bytes that must lie inside the mapped page: IOREGSEL through IOWIN.
pub const IOAPIC_APERTURE_BYTES: u64 = 0x14;
pub const IOAPIC_REG_ID: u32 = 0x00;
pub const IOAPIC_REG_VERSION: u32 = 0x01;
#[path = "ioapic_register_geometry.rs"]
mod register_geometry;
pub use self::register_geometry::{
    IOAPIC_MAX_REDIRECTION_ENTRIES, IOAPIC_REG_REDIRECTION_BASE,
};
use self::register_geometry::ioapic_redirection_entries;
/// Delivery mask bit in the low dword of a redirection entry.
pub const IOAPIC_REDIRECTION_MASKED: u32 = 1 << 16;

pub const MAX_IO_APICS: usize = 16;
pub const MAX_SOURCE_OVERRIDES: usize = 16;
pub const ISA_IRQS: u8 = 16;

const MADT_IO_APIC: u8 = 1;
const MADT_SOURCE_OVERRIDE: u8 = 2;
const MADT_IO_APIC_LEN: usize = 12;
const MADT_SOURCE_OVERRIDE_LEN: usize = 10;
const PAGE_BYTES: u64 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopologyError {
    InvalidEntry,
    TooManyIoApics,
    TooManyOverrides,
    InvalidIoApicAddress,
    DuplicateIoApicId,
    DuplicateIoApicAddress,
    InvalidOverrideBus,
    InvalidOverrideSource,
    DuplicateOverrideSource,
    DuplicateOverrideGsi,
    ReservedPolarity,
    ReservedTrigger,
}

impl TopologyError {
    pub const fn reason(self) -> &'static str {
        match self {
            Self::InvalidEntry => "invalid_madt_entry",
            Self::TooManyIoApics => "too_many_ioapics",
            Self::TooManyOverrides => "too_many_overrides",
            Self::InvalidIoApicAddress => "invalid_ioapic_address",
            Self::DuplicateIoApicId => "duplicate_ioapic_id",
            Self::DuplicateIoApicAddress => "duplicate_ioapic_address",
            Self::InvalidOverrideBus => "invalid_override_bus",
            Self::InvalidOverrideSource => "invalid_override_source",
            Self::DuplicateOverrideSource => "duplicate_override_source",
            Self::DuplicateOverrideGsi => "duplicate_override_gsi",
            Self::ReservedPolarity => "reserved_polarity",
            Self::ReservedTrigger => "reserved_trigger",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IoApicDeclaration {
    pub id: u8,
    pub address: u32,
    pub gsi_base: u32,
}

#[path = "ioapic_inti_flags.rs"]
mod inti_flags;
pub use self::inti_flags::{Polarity, Trigger};

impl Polarity {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Bus => "bus",
            Self::High => "high",
            Self::Low => "low",
        }
    }
}

impl Trigger {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Bus => "bus",
            Self::Edge => "edge",
            Self::Level => "level",
        }
    }
}

/// Decode MPS INTI flags without ignoring reserved high bits.
pub fn decode_inti_flags(flags: u16) -> Result<(Polarity, Trigger), TopologyError> {
    inti_flags::decode(flags).map_err(|error| match error {
        inti_flags::IntiError::ReservedBits => TopologyError::InvalidEntry,
        inti_flags::IntiError::ReservedPolarity => TopologyError::ReservedPolarity,
        inti_flags::IntiError::ReservedTrigger => TopologyError::ReservedTrigger,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceOverride {
    pub source: u8,
    pub gsi: u32,
    pub polarity: Polarity,
    pub trigger: Trigger,
}

/// The I/O APICs and ISA source overrides declared by one MADT.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InterruptTopology {
    io_apics: [Option<IoApicDeclaration>; MAX_IO_APICS],
    io_apic_count: usize,
    overrides: [Option<SourceOverride>; MAX_SOURCE_OVERRIDES],
    override_count: usize,
    declaration_error: Option<TopologyError>,
}

impl InterruptTopology {
    /// Parse the MADT interrupt-controller structures that follow the
    /// 44-byte fixed header. Other structure types are skipped, but every
    /// length is still checked. A malformed structure length fails the whole
    /// parse; a well-formed but invalid declaration is recorded and parsing
    /// continues, so the remaining units can still be reported.
    pub fn from_madt_entries(entries: &[u8]) -> Result<Self, TopologyError> {
        let mut topology = Self {
            io_apics: [None; MAX_IO_APICS],
            io_apic_count: 0,
            overrides: [None; MAX_SOURCE_OVERRIDES],
            override_count: 0,
            declaration_error: None,
        };
        let mut cursor = 0;
        while cursor < entries.len() {
            let header = entries
                .get(cursor..cursor + 2)
                .ok_or(TopologyError::InvalidEntry)?;
            let length = usize::from(header[1]);
            if length < 2 {
                return Err(TopologyError::InvalidEntry);
            }
            let entry = entries
                .get(cursor..cursor + length)
                .ok_or(TopologyError::InvalidEntry)?;
            let declared = match header[0] {
                MADT_IO_APIC if entry.len() < MADT_IO_APIC_LEN => {
                    return Err(TopologyError::InvalidEntry);
                }
                MADT_SOURCE_OVERRIDE if entry.len() < MADT_SOURCE_OVERRIDE_LEN => {
                    return Err(TopologyError::InvalidEntry);
                }
                MADT_IO_APIC => topology.add_io_apic(entry),
                MADT_SOURCE_OVERRIDE => topology.add_override(entry),
                _ => Ok(()),
            };
            if let Err(error) = declared {
                topology.declaration_error.get_or_insert(error);
            }
            cursor += length;
        }
        Ok(topology)
    }

    fn add_io_apic(&mut self, entry: &[u8]) -> Result<(), TopologyError> {
        let declaration = IoApicDeclaration {
            id: entry[2],
            address: u32::from_le_bytes(entry[4..8].try_into().unwrap()),
            gsi_base: u32::from_le_bytes(entry[8..12].try_into().unwrap()),
        };
        let address = u64::from(declaration.address);
        // IOREGSEL and IOWIN are dword registers that must share one page.
        if address == 0
            || address % 4 != 0
            || address % PAGE_BYTES + IOAPIC_APERTURE_BYTES > PAGE_BYTES
        {
            return Err(TopologyError::InvalidIoApicAddress);
        }
        for existing in self.io_apics() {
            if existing.id == declaration.id {
                return Err(TopologyError::DuplicateIoApicId);
            }
            if existing.address == declaration.address {
                return Err(TopologyError::DuplicateIoApicAddress);
            }
        }
        let slot = self
            .io_apics
            .get_mut(self.io_apic_count)
            .ok_or(TopologyError::TooManyIoApics)?;
        *slot = Some(declaration);
        self.io_apic_count += 1;
        Ok(())
    }

    fn add_override(&mut self, entry: &[u8]) -> Result<(), TopologyError> {
        // ACPI defines bus 0 (ISA) as the only valid source bus.
        if entry[2] != 0 {
            return Err(TopologyError::InvalidOverrideBus);
        }
        let source = entry[3];
        if source >= ISA_IRQS {
            return Err(TopologyError::InvalidOverrideSource);
        }
        let gsi = u32::from_le_bytes(entry[4..8].try_into().unwrap());
        let (polarity, trigger) =
            decode_inti_flags(u16::from_le_bytes(entry[8..10].try_into().unwrap()))?;
        for existing in self.overrides() {
            if existing.source == source {
                return Err(TopologyError::DuplicateOverrideSource);
            }
            if existing.gsi == gsi {
                return Err(TopologyError::DuplicateOverrideGsi);
            }
        }
        let slot = self
            .overrides
            .get_mut(self.override_count)
            .ok_or(TopologyError::TooManyOverrides)?;
        *slot = Some(SourceOverride {
            source,
            gsi,
            polarity,
            trigger,
        });
        self.override_count += 1;
        Ok(())
    }

    pub fn io_apic_count(&self) -> usize {
        self.io_apic_count
    }

    pub fn override_count(&self) -> usize {
        self.override_count
    }

    pub fn io_apics(&self) -> impl Iterator<Item = IoApicDeclaration> + '_ {
        self.io_apics[..self.io_apic_count]
            .iter()
            .flatten()
            .copied()
    }

    pub fn overrides(&self) -> impl Iterator<Item = SourceOverride> + '_ {
        self.overrides[..self.override_count]
            .iter()
            .flatten()
            .copied()
    }

    /// First invalid I/O APIC or override declaration, if any.
    pub fn declaration_error(&self) -> Option<TopologyError> {
        self.declaration_error
    }

    /// Global system interrupt for an ISA IRQ: its override, else identity.
    /// `None` when another IRQ's override has taken the identity pin, as
    /// IRQ0 -> GSI 2 does to the cascade IRQ 2 on PC platforms.
    pub fn isa_gsi(&self, irq: u8) -> Option<u32> {
        if let Some(entry) = self.overrides().find(|entry| entry.source == irq) {
            return Some(entry.gsi);
        }
        let identity = u32::from(irq);
        (!self.overrides().any(|entry| entry.gsi == identity)).then_some(identity)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitError {
    Unresponsive,
    UnsupportedVersion,
    TooManyEntries,
    RangeOverflow,
}

impl UnitError {
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Unresponsive => "unresponsive_registers",
            Self::UnsupportedVersion => "unsupported_version",
            Self::TooManyEntries => "too_many_redirection_entries",
            Self::RangeOverflow => "gsi_range_overflow",
        }
    }
}

/// One I/O APIC whose registers were read and found plausible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VerifiedIoApic {
    pub declaration: IoApicDeclaration,
    pub register_id: u8,
    pub version: u8,
    pub entries: u16,
    pub masked: u16,
}

impl VerifiedIoApic {
    /// Validate the raw ID and version registers. `masked` counts the
    /// redirection entries whose mask bit was set when read.
    pub fn from_registers(
        declaration: IoApicDeclaration,
        id_register: u32,
        version_register: u32,
        masked: u16,
    ) -> Result<Self, UnitError> {
        if id_register == u32::MAX || version_register == u32::MAX {
            return Err(UnitError::Unresponsive);
        }
        let version = (version_register & 0xff) as u8;
        // 0x1X is the I/O APIC family; 0x2X is the PCI-era revision. 0x0X
        // is the discrete 82489DX local APIC, never an I/O APIC.
        if !(0x10..=0x2f).contains(&version) {
            return Err(UnitError::UnsupportedVersion);
        }
        let entries = ioapic_redirection_entries(version_register) as u16;
        if entries > IOAPIC_MAX_REDIRECTION_ENTRIES {
            return Err(UnitError::TooManyEntries);
        }
        if declaration
            .gsi_base
            .checked_add(u32::from(entries) - 1)
            .is_none()
        {
            return Err(UnitError::RangeOverflow);
        }
        Ok(Self {
            declaration,
            // Bits 27:24; bits 31:28 are reserved.
            register_id: ((id_register >> 24) & 0x0f) as u8,
            version,
            entries,
            masked: masked.min(entries),
        })
    }

    pub fn gsi_end(&self) -> u32 {
        self.declaration.gsi_base + u32::from(self.entries) - 1
    }

    pub fn covers(&self, gsi: u32) -> bool {
        (self.declaration.gsi_base..=self.gsi_end()).contains(&gsi)
    }
}

/// Outcome of the whole interrupt topology. `ready` means every declared
/// I/O APIC answered, GSI ranges are disjoint and every ISA source override
/// lands on a declared pin. Routing is still never enabled here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TopologyVerdict {
    pub declared: usize,
    pub verified: usize,
    pub rejected: usize,
    pub gsis: u32,
    pub masked: u32,
    pub overrides: usize,
    pub legacy_routed: u8,
    pub legacy_aliased: u8,
    pub reason: &'static str,
}

impl TopologyVerdict {
    /// Ready implies every non-aliased ISA IRQ has a pin; it never means
    /// that anything has been routed or unmasked.
    pub fn ready(&self) -> bool {
        self.reason == "ok"
    }

    /// Pins firmware left unmasked; WolfOS itself unmasks none.
    pub fn unmasked(&self) -> u32 {
        self.gsis - self.masked
    }

    /// Topology parsing failed before any register was read.
    pub fn invalid(error: TopologyError) -> Self {
        Self {
            declared: 0,
            verified: 0,
            rejected: 0,
            gsis: 0,
            masked: 0,
            overrides: 0,
            legacy_routed: 0,
            legacy_aliased: 0,
            reason: error.reason(),
        }
    }

    pub fn evaluate(topology: &InterruptTopology, units: &[Option<VerifiedIoApic>]) -> Self {
        let declared = topology.io_apic_count();
        let verified_units = || units.iter().take(declared).flatten();
        let verified = verified_units().count();
        let rejected = declared - verified;
        let gsis = verified_units().map(|unit| u32::from(unit.entries)).sum();
        let masked = verified_units().map(|unit| u32::from(unit.masked)).sum();
        let legacy_aliased = (0..ISA_IRQS)
            .filter(|&irq| topology.isa_gsi(irq).is_none())
            .count() as u8;
        let legacy_routed = (0..ISA_IRQS)
            .filter_map(|irq| topology.isa_gsi(irq))
            .filter(|&gsi| verified_units().any(|unit| unit.covers(gsi)))
            .count() as u8;
        let overlapping = verified_units().enumerate().any(|(index, unit)| {
            verified_units().skip(index + 1).any(|other| {
                unit.declaration.gsi_base <= other.gsi_end()
                    && other.declaration.gsi_base <= unit.gsi_end()
            })
        });
        let unrouted_override = topology
            .overrides()
            .any(|entry| !verified_units().any(|unit| unit.covers(entry.gsi)));
        let reason = if let Some(error) = topology.declaration_error() {
            error.reason()
        } else if declared == 0 {
            "no_ioapics"
        } else if units.len() < declared {
            "unit_unprobed"
        } else if rejected != 0 {
            "unit_rejected"
        } else if overlapping {
            "overlapping_gsi_ranges"
        } else if unrouted_override {
            "override_gsi_unrouted"
        } else if legacy_routed + legacy_aliased != ISA_IRQS {
            "isa_irqs_unrouted"
        } else {
            "ok"
        };
        Self {
            declared,
            verified,
            rejected,
            gsis,
            masked,
            overrides: topology.override_count(),
            legacy_routed,
            legacy_aliased,
            reason,
        }
    }
}

/// Delivery-status (send pending) and remote-IRR bits of a redirection low dword.
#[cfg_attr(not(any(feature = "ioapic-irq-smoke", feature = "ps2-graphics-ioapic-smoke", feature = "ioapic-ap-irq-smoke")), allow(dead_code))]
pub const IOAPIC_REDIRECTION_PENDING: u32 = 1 << 12;
#[cfg_attr(not(any(feature = "ioapic-irq-smoke", feature = "ps2-graphics-ioapic-smoke", feature = "ioapic-ap-irq-smoke")), allow(dead_code))]
pub const IOAPIC_REDIRECTION_REMOTE_IRR: u32 = 1 << 14;
#[cfg_attr(not(any(feature = "ioapic-irq-smoke", feature = "ps2-graphics-ioapic-smoke", feature = "ioapic-ap-irq-smoke")), allow(dead_code))]
const REDIRECTION_ACTIVE_LOW: u32 = 1 << 13;
#[cfg_attr(not(any(feature = "ioapic-irq-smoke", feature = "ps2-graphics-ioapic-smoke", feature = "ioapic-ap-irq-smoke")), allow(dead_code))]
const REDIRECTION_LEVEL: u32 = 1 << 15;

#[cfg_attr(not(any(feature = "ioapic-irq-smoke", feature = "ps2-graphics-ioapic-smoke", feature = "ioapic-ap-irq-smoke")), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteError {
    TopologyNotReady,
    NotIsaIrq,
    AliasedIrq,
    NoPin,
    InvalidVector,
    InvalidDestination,
}

#[cfg_attr(not(any(feature = "ioapic-irq-smoke", feature = "ps2-graphics-ioapic-smoke", feature = "ioapic-ap-irq-smoke")), allow(dead_code))]
impl RouteError {
    pub const fn reason(self) -> &'static str {
        match self {
            Self::TopologyNotReady => "topology_not_ready",
            Self::NotIsaIrq => "not_isa_irq",
            Self::AliasedIrq => "aliased_irq",
            Self::NoPin => "no_pin",
            Self::InvalidVector => "invalid_vector",
            Self::InvalidDestination => "invalid_destination",
        }
    }
}

/// Where one ISA IRQ lands: which verified unit, which pin, and the
/// electrical mode. ISA "conforms to bus" means active-high, edge-triggered.
#[cfg_attr(not(any(feature = "ioapic-irq-smoke", feature = "ps2-graphics-ioapic-smoke", feature = "ioapic-ap-irq-smoke")), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IsaRoute {
    pub irq: u8,
    pub unit: usize,
    pub pin: u8,
    pub gsi: u32,
    pub active_low: bool,
    pub level: bool,
}

#[cfg_attr(not(any(feature = "ioapic-irq-smoke", feature = "ps2-graphics-ioapic-smoke", feature = "ioapic-ap-irq-smoke")), allow(dead_code))]
impl IsaRoute {
    /// IOREGSEL indices of the pin's redirection entry (low, high).
    pub fn registers(&self) -> (u32, u32) {
        let low = IOAPIC_REG_REDIRECTION_BASE + 2 * u32::from(self.pin);
        (low, low + 1)
    }

    /// Encode a fixed, physical-destination redirection entry. Vectors below
    /// 0x20 are exceptions and 0xff is reserved for the spurious vector. An
    /// xAPIC physical destination is 8 bits, and 0xff there means broadcast,
    /// so only 0..=0xfe names one CPU.
    pub fn redirection(
        &self,
        vector: u8,
        destination_apic_id: u32,
        masked: bool,
    ) -> Result<(u32, u32), RouteError> {
        if !(0x20..=0xfe).contains(&vector) {
            return Err(RouteError::InvalidVector);
        }
        if destination_apic_id > 0xfe {
            return Err(RouteError::InvalidDestination);
        }
        let mut low = u32::from(vector);
        if self.active_low {
            low |= REDIRECTION_ACTIVE_LOW;
        }
        if self.level {
            low |= REDIRECTION_LEVEL;
        }
        if masked {
            low |= IOAPIC_REDIRECTION_MASKED;
        }
        Ok((low, destination_apic_id << 24))
    }
}

/// Resolve an ISA IRQ through a ready topology to one I/O APIC pin.
#[cfg_attr(not(any(feature = "ioapic-irq-smoke", feature = "ps2-graphics-ioapic-smoke", feature = "ioapic-ap-irq-smoke")), allow(dead_code))]
pub fn isa_route(
    topology: &InterruptTopology,
    units: &[Option<VerifiedIoApic>],
    irq: u8,
) -> Result<IsaRoute, RouteError> {
    if !TopologyVerdict::evaluate(topology, units).ready() {
        return Err(RouteError::TopologyNotReady);
    }
    if irq >= ISA_IRQS {
        return Err(RouteError::NotIsaIrq);
    }
    let gsi = topology.isa_gsi(irq).ok_or(RouteError::AliasedIrq)?;
    let (unit, verified) = units
        .iter()
        .take(topology.io_apic_count())
        .enumerate()
        .find_map(|(index, unit)| {
            unit.filter(|unit| unit.covers(gsi))
                .map(|unit| (index, unit))
        })
        .ok_or(RouteError::NoPin)?;
    let (polarity, trigger) = topology
        .overrides()
        .find(|entry| entry.source == irq)
        .map_or((Polarity::Bus, Trigger::Bus), |entry| {
            (entry.polarity, entry.trigger)
        });
    Ok(IsaRoute {
        irq,
        unit,
        pin: (gsi - verified.declaration.gsi_base) as u8,
        gsi,
        active_low: polarity == Polarity::Low,
        level: trigger == Trigger::Level,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn io_apic(id: u8, address: u32, gsi_base: u32) -> [u8; 12] {
        let mut entry = [0u8; 12];
        entry[0] = 1;
        entry[1] = 12;
        entry[2] = id;
        entry[4..8].copy_from_slice(&address.to_le_bytes());
        entry[8..12].copy_from_slice(&gsi_base.to_le_bytes());
        entry
    }

    fn source_override(source: u8, gsi: u32, flags: u16) -> [u8; 10] {
        let mut entry = [0u8; 10];
        entry[0] = 2;
        entry[1] = 10;
        entry[3] = source;
        entry[4..8].copy_from_slice(&gsi.to_le_bytes());
        entry[8..10].copy_from_slice(&flags.to_le_bytes());
        entry
    }

    fn local_apic(processor: u8, apic: u8) -> [u8; 8] {
        [0, 8, processor, apic, 1, 0, 0, 0]
    }

    /// The MADT QEMU builds for `pc` and `q35`: one LAPIC, one I/O APIC at
    /// the default address, IRQ0 on GSI 2 and level-triggered PCI IRQs.
    fn qemu_entries() -> [u8; 8 + 12 + 50 + 6] {
        let mut bytes = [0u8; 8 + 12 + 50 + 6];
        let mut cursor = 0;
        let mut push = |part: &[u8]| {
            bytes[cursor..cursor + part.len()].copy_from_slice(part);
            cursor += part.len();
        };
        push(&local_apic(0, 0));
        push(&io_apic(0, 0xfec0_0000, 0));
        push(&source_override(0, 2, 0));
        for irq in [5, 9, 10, 11] {
            push(&source_override(irq, u32::from(irq), 0xd));
        }
        push(&[4, 6, 0xff, 0, 0, 1]);
        bytes
    }

    fn qemu_unit(topology: &InterruptTopology) -> VerifiedIoApic {
        let declaration = topology.io_apics().next().unwrap();
        VerifiedIoApic::from_registers(declaration, 0, 0x0017_0020, 24).unwrap()
    }

    #[test]
    fn parses_the_qemu_madt_interrupt_topology() {
        let topology = InterruptTopology::from_madt_entries(&qemu_entries()).unwrap();
        assert_eq!(topology.io_apic_count(), 1);
        assert_eq!(
            topology.io_apics().next(),
            Some(IoApicDeclaration {
                id: 0,
                address: 0xfec0_0000,
                gsi_base: 0,
            })
        );
        assert_eq!(topology.override_count(), 5);
        let timer = topology.overrides().next().unwrap();
        assert_eq!((timer.source, timer.gsi), (0, 2));
        assert_eq!(
            (timer.polarity, timer.trigger),
            (Polarity::Bus, Trigger::Bus)
        );
        let sci = topology.overrides().nth(2).unwrap();
        assert_eq!(
            (sci.source, sci.polarity, sci.trigger),
            (9, Polarity::High, Trigger::Level)
        );
        assert_eq!(topology.declaration_error(), None);
        assert_eq!(topology.isa_gsi(0), Some(2));
        assert_eq!(topology.isa_gsi(1), Some(1));
        assert_eq!(topology.isa_gsi(2), None, "IRQ0 owns the cascade pin");
        assert_eq!(topology.isa_gsi(9), Some(9));
    }

    #[test]
    fn qemu_topology_is_ready_with_every_isa_irq_routed() {
        let topology = InterruptTopology::from_madt_entries(&qemu_entries()).unwrap();
        let unit = qemu_unit(&topology);
        assert_eq!((unit.version, unit.entries, unit.masked), (0x20, 24, 24));
        assert_eq!(unit.gsi_end(), 23);
        let verdict = TopologyVerdict::evaluate(&topology, &[Some(unit)]);
        assert!(verdict.ready());
        assert_eq!(
            verdict,
            TopologyVerdict {
                declared: 1,
                verified: 1,
                rejected: 0,
                gsis: 24,
                masked: 24,
                overrides: 5,
                legacy_routed: 15,
                legacy_aliased: 1,
                reason: "ok",
            }
        );
        assert_eq!(verdict.unmasked(), 0);
    }

    fn declaration_error(bytes: &[u8]) -> Option<TopologyError> {
        InterruptTopology::from_madt_entries(bytes)
            .unwrap()
            .declaration_error()
    }

    #[test]
    fn inti_flags_reject_reserved_encodings() {
        assert_eq!(decode_inti_flags(0), Ok((Polarity::Bus, Trigger::Bus)));
        assert_eq!(decode_inti_flags(0xf), Ok((Polarity::Low, Trigger::Level)));
        assert_eq!(decode_inti_flags(0x5), Ok((Polarity::High, Trigger::Edge)));
        assert_eq!(decode_inti_flags(0x2), Err(TopologyError::ReservedPolarity));
        assert_eq!(decode_inti_flags(0x8), Err(TopologyError::ReservedTrigger));
    }

    #[test]
    fn inti_flags_validate_all_sixteen_bits() {
        for flags in 0..=u16::MAX {
            let expected = if flags > 15 {
                Err(TopologyError::InvalidEntry)
            } else if flags % 4 == 2 {
                Err(TopologyError::ReservedPolarity)
            } else if flags / 4 == 2 {
                Err(TopologyError::ReservedTrigger)
            } else {
                let polarity = match flags % 4 {
                    0 => Polarity::Bus,
                    1 => Polarity::High,
                    3 => Polarity::Low,
                    _ => unreachable!(),
                };
                let trigger = match flags / 4 {
                    0 => Trigger::Bus,
                    1 => Trigger::Edge,
                    3 => Trigger::Level,
                    _ => unreachable!(),
                };
                Ok((polarity, trigger))
            };
            assert_eq!(decode_inti_flags(flags), expected, "flags={flags:#06x}");
        }
    }

    #[test]
    fn reserved_override_bits_block_topology_readiness() {
        let mut bytes = [0u8; 22];
        bytes[..12].copy_from_slice(&io_apic(0, 0xfec0_0000, 0));
        bytes[12..].copy_from_slice(&source_override(9, 9, 0x8005));
        let topology = InterruptTopology::from_madt_entries(&bytes).unwrap();
        assert_eq!(topology.io_apic_count(), 1);
        assert_eq!(topology.override_count(), 0);
        assert_eq!(topology.declaration_error(), Some(TopologyError::InvalidEntry));
    }

    #[test]
    fn rejects_malformed_and_conflicting_declarations() {
        let short = [1u8, 8, 0, 0, 0, 0, 0xc0, 0xfe];
        assert_eq!(
            InterruptTopology::from_madt_entries(&short),
            Err(TopologyError::InvalidEntry)
        );
        let truncated = [1u8, 12, 0, 0];
        assert_eq!(
            InterruptTopology::from_madt_entries(&truncated),
            Err(TopologyError::InvalidEntry)
        );
        assert_eq!(
            InterruptTopology::from_madt_entries(&[1, 1]),
            Err(TopologyError::InvalidEntry)
        );
        assert_eq!(
            InterruptTopology::from_madt_entries(&[2, 8, 0, 0, 2, 0, 0, 0]),
            Err(TopologyError::InvalidEntry),
            "a source override shorter than 10 bytes"
        );
        for address in [0, 0xfec0_0002, 0xfec0_0ff0] {
            assert_eq!(
                declaration_error(&io_apic(0, address, 0)),
                Some(TopologyError::InvalidIoApicAddress),
                "{address:#x}"
            );
        }
        let mut twice = [0u8; 24];
        twice[..12].copy_from_slice(&io_apic(1, 0xfec0_0000, 0));
        twice[12..].copy_from_slice(&io_apic(1, 0xfec0_1000, 24));
        let duplicate = InterruptTopology::from_madt_entries(&twice).unwrap();
        assert_eq!(
            duplicate.declaration_error(),
            Some(TopologyError::DuplicateIoApicId)
        );
        assert_eq!(duplicate.io_apic_count(), 1, "the first unit is kept");
        twice[12..].copy_from_slice(&io_apic(2, 0xfec0_0000, 24));
        assert_eq!(
            declaration_error(&twice),
            Some(TopologyError::DuplicateIoApicAddress)
        );
    }

    #[test]
    fn rejects_invalid_source_overrides() {
        let mut bus = source_override(0, 2, 0);
        bus[2] = 1;
        assert_eq!(
            declaration_error(&bus),
            Some(TopologyError::InvalidOverrideBus)
        );
        assert_eq!(
            declaration_error(&source_override(16, 16, 0)),
            Some(TopologyError::InvalidOverrideSource)
        );
        assert_eq!(
            declaration_error(&source_override(9, 9, 0x2)),
            Some(TopologyError::ReservedPolarity)
        );
        assert_eq!(
            declaration_error(&source_override(9, 9, 0x9)),
            Some(TopologyError::ReservedTrigger)
        );
        let mut pair = [0u8; 20];
        pair[..10].copy_from_slice(&source_override(0, 2, 0));
        pair[10..].copy_from_slice(&source_override(0, 3, 0));
        assert_eq!(
            declaration_error(&pair),
            Some(TopologyError::DuplicateOverrideSource)
        );
        pair[10..].copy_from_slice(&source_override(1, 2, 0));
        assert_eq!(
            declaration_error(&pair),
            Some(TopologyError::DuplicateOverrideGsi)
        );
    }

    #[test]
    fn a_bad_override_keeps_the_declared_units_but_blocks_readiness() {
        let mut bytes = [0u8; 12 + 10];
        bytes[..12].copy_from_slice(&io_apic(0, 0xfec0_0000, 0));
        let mut bus = source_override(0, 2, 0);
        bus[2] = 3;
        bytes[12..].copy_from_slice(&bus);
        let topology = InterruptTopology::from_madt_entries(&bytes).unwrap();
        assert_eq!(topology.io_apic_count(), 1);
        assert_eq!(topology.override_count(), 0);
        let unit = qemu_unit(&topology);
        let verdict = TopologyVerdict::evaluate(&topology, &[Some(unit)]);
        assert_eq!(
            (verdict.reason, verdict.declared, verdict.verified),
            ("invalid_override_bus", 1, 1)
        );
        assert!(!verdict.ready());
    }

    #[test]
    fn isa_irqs_without_a_pin_block_readiness() {
        let topology = InterruptTopology::from_madt_entries(&io_apic(0, 0xfec0_0000, 24)).unwrap();
        let declaration = topology.io_apics().next().unwrap();
        let unit = VerifiedIoApic::from_registers(declaration, 0, 0x0017_0020, 20).unwrap();
        let verdict = TopologyVerdict::evaluate(&topology, &[Some(unit)]);
        assert_eq!(
            (
                verdict.reason,
                verdict.legacy_routed,
                verdict.legacy_aliased
            ),
            ("isa_irqs_unrouted", 0, 0)
        );
        assert_eq!(verdict.unmasked(), 4);
    }

    #[test]
    fn enforces_fixed_capacity_without_truncation() {
        let mut bytes = [0u8; 12 * (MAX_IO_APICS + 1)];
        for index in 0..=MAX_IO_APICS {
            let entry = io_apic(index as u8, 0xfec0_0000 + (index as u32) * 0x1000, 0);
            bytes[index * 12..index * 12 + 12].copy_from_slice(&entry);
        }
        assert_eq!(
            InterruptTopology::from_madt_entries(&bytes[..12 * MAX_IO_APICS])
                .unwrap()
                .io_apic_count(),
            MAX_IO_APICS
        );
        let full = InterruptTopology::from_madt_entries(&bytes).unwrap();
        assert_eq!(
            full.declaration_error(),
            Some(TopologyError::TooManyIoApics)
        );
        assert_eq!(full.io_apic_count(), MAX_IO_APICS);
    }

    #[test]
    fn version_register_is_validated() {
        let declaration = IoApicDeclaration {
            id: 2,
            address: 0xfec0_0000,
            gsi_base: 24,
        };
        let unit =
            VerifiedIoApic::from_registers(declaration, 0xf200_0000, 0x0017_8011, 99).unwrap();
        assert_eq!(
            (unit.register_id, unit.version, unit.entries),
            (2, 0x11, 24)
        );
        assert_eq!(unit.masked, 24, "mask count is clamped to the pin count");
        // Reserved ID bits 31:28 are ignored.
        assert_eq!(unit.register_id, 2);
        assert_eq!((unit.declaration.gsi_base, unit.gsi_end()), (24, 47));
        assert!(unit.covers(24) && unit.covers(47) && !unit.covers(48) && !unit.covers(23));
        assert_eq!(
            VerifiedIoApic::from_registers(declaration, u32::MAX, 0x0017_0020, 0),
            Err(UnitError::Unresponsive)
        );
        assert_eq!(
            VerifiedIoApic::from_registers(declaration, 0, u32::MAX, 0),
            Err(UnitError::Unresponsive)
        );
        for version in [0x00, 0x0f, 0x30, 0xff] {
            assert_eq!(
                VerifiedIoApic::from_registers(declaration, 0, 0x0017_0000 | version, 0),
                Err(UnitError::UnsupportedVersion),
                "{version:#x}"
            );
        }
        assert_eq!(
            VerifiedIoApic::from_registers(declaration, 0, 0x0077_0020, 0).map(|unit| unit.entries),
            Ok(120)
        );
        assert_eq!(
            VerifiedIoApic::from_registers(declaration, 0, 0x0078_0020, 0),
            Err(UnitError::TooManyEntries)
        );
        let high = IoApicDeclaration {
            gsi_base: u32::MAX - 10,
            ..declaration
        };
        assert_eq!(
            VerifiedIoApic::from_registers(high, 0, 0x0017_0020, 0),
            Err(UnitError::RangeOverflow)
        );
    }

    #[test]
    fn verdict_requires_every_unit_disjoint_ranges_and_routed_overrides() {
        let mut bytes = [0u8; 12 + 12 + 10];
        bytes[..12].copy_from_slice(&io_apic(0, 0xfec0_0000, 0));
        bytes[12..24].copy_from_slice(&io_apic(1, 0xfec0_1000, 24));
        bytes[24..].copy_from_slice(&source_override(0, 2, 0));
        let topology = InterruptTopology::from_madt_entries(&bytes).unwrap();
        let mut declarations = topology.io_apics();
        let first = declarations.next().unwrap();
        let second = declarations.next().unwrap();
        let unit =
            |declaration, version| VerifiedIoApic::from_registers(declaration, 0, version, 0).ok();

        let ready = TopologyVerdict::evaluate(
            &topology,
            &[unit(first, 0x0017_0020), unit(second, 0x0017_0020)],
        );
        assert_eq!((ready.reason, ready.gsis, ready.masked), ("ok", 48, 0));

        let rejected = TopologyVerdict::evaluate(&topology, &[unit(first, 0x0017_0020), None]);
        assert_eq!(
            (rejected.reason, rejected.verified, rejected.rejected),
            ("unit_rejected", 1, 1)
        );

        let unprobed = TopologyVerdict::evaluate(&topology, &[unit(first, 0x0017_0020)]);
        assert_eq!(unprobed.reason, "unit_unprobed");

        // A 32-pin first unit reaches GSI 31 and collides with the second.
        let overlap = TopologyVerdict::evaluate(
            &topology,
            &[unit(first, 0x001f_0020), unit(second, 0x0017_0020)],
        );
        assert_eq!(overlap.reason, "overlapping_gsi_ranges");

        let mut far = bytes;
        far[24..].copy_from_slice(&source_override(0, 200, 0));
        let far = InterruptTopology::from_madt_entries(&far).unwrap();
        let unrouted =
            TopologyVerdict::evaluate(&far, &[unit(first, 0x0017_0020), unit(second, 0x0017_0020)]);
        assert_eq!(
            (unrouted.reason, unrouted.legacy_routed),
            ("override_gsi_unrouted", 15)
        );

        let empty = InterruptTopology::from_madt_entries(&local_apic(0, 0)).unwrap();
        let none = TopologyVerdict::evaluate(&empty, &[]);
        assert_eq!(
            (none.reason, none.declared, none.legacy_routed),
            ("no_ioapics", 0, 0)
        );
        assert!(!none.ready());

        let invalid = TopologyVerdict::invalid(TopologyError::DuplicateIoApicId);
        assert_eq!(invalid.reason, "duplicate_ioapic_id");
        assert!(!invalid.ready());
    }
    #[test]
    fn routes_qemu_isa_irqs_to_their_pins() {
        let topology = InterruptTopology::from_madt_entries(&qemu_entries()).unwrap();
        let units = [Some(qemu_unit(&topology))];
        let timer = isa_route(&topology, &units, 0).unwrap();
        assert_eq!(
            timer,
            IsaRoute {
                irq: 0,
                unit: 0,
                pin: 2,
                gsi: 2,
                active_low: false,
                level: false,
            }
        );
        assert_eq!(timer.registers(), (0x14, 0x15));
        assert_eq!(timer.redirection(0x41, 0, true), Ok((0x0001_0041, 0)));
        assert_eq!(timer.redirection(0x41, 3, false), Ok((0x41, 0x0300_0000)));
        let keyboard = isa_route(&topology, &units, 1).unwrap();
        assert_eq!((keyboard.pin, keyboard.level), (1, false));
        let sci = isa_route(&topology, &units, 9).unwrap();
        assert_eq!((sci.pin, sci.active_low, sci.level), (9, false, true));
        assert_eq!(sci.redirection(0x50, 0, true), Ok((0x0001_8050, 0)));
        assert_eq!(isa_route(&topology, &units, 2), Err(RouteError::AliasedIrq));
        assert_eq!(isa_route(&topology, &units, 16), Err(RouteError::NotIsaIrq));
    }

    #[test]
    fn routing_requires_a_ready_topology_and_valid_entry_fields() {
        let topology = InterruptTopology::from_madt_entries(&qemu_entries()).unwrap();
        assert_eq!(
            isa_route(&topology, &[None], 0),
            Err(RouteError::TopologyNotReady)
        );
        let mut low = qemu_entries();
        // Make IRQ 9 active-low level, as many PC firmwares declare the SCI.
        let override_offset = 8 + 12 + 2 * 10;
        low[override_offset + 8] = 0x0f;
        let low = InterruptTopology::from_madt_entries(&low).unwrap();
        let units = [Some(qemu_unit(&low))];
        let sci = isa_route(&low, &units, 9).unwrap();
        assert_eq!((sci.active_low, sci.level), (true, true));
        assert_eq!(sci.redirection(0x50, 1, false), Ok((0xa050, 0x0100_0000)));
        let route = isa_route(&low, &units, 0).unwrap();
        for vector in [0x00, 0x1f, 0xff] {
            assert_eq!(
                route.redirection(vector, 0, true),
                Err(RouteError::InvalidVector)
            );
        }
        for destination in [0xff, 0x100] {
            assert_eq!(
                route.redirection(0x41, destination, true),
                Err(RouteError::InvalidDestination)
            );
        }
        assert_eq!(
            route.redirection(0x41, 0xfe, true),
            Ok((0x0001_0041, 0xfe00_0000))
        );
    }
}
