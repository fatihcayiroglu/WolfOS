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
pub const IOAPIC_REG_REDIRECTION_BASE: u32 = 0x10;
/// Delivery mask bit in the low dword of a redirection entry.
pub const IOAPIC_REDIRECTION_MASKED: u32 = 1 << 16;
/// IOREGSEL is an 8-bit index, so entry 119's high dword (0xff) is the last
/// redirection register it can address.
pub const IOAPIC_MAX_REDIRECTION_ENTRIES: u16 = 120;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Polarity {
    Bus,
    High,
    Low,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Bus,
    Edge,
    Level,
}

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

/// Decode the MPS INTI flags. The value 2 in either field is reserved.
pub fn decode_inti_flags(flags: u16) -> Result<(Polarity, Trigger), TopologyError> {
    let polarity = match flags & 0b11 {
        0 => Polarity::Bus,
        1 => Polarity::High,
        3 => Polarity::Low,
        _ => return Err(TopologyError::ReservedPolarity),
    };
    let trigger = match (flags >> 2) & 0b11 {
        0 => Trigger::Bus,
        1 => Trigger::Edge,
        3 => Trigger::Level,
        _ => return Err(TopologyError::ReservedTrigger),
    };
    Ok((polarity, trigger))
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
}

impl InterruptTopology {
    /// Parse the MADT interrupt-controller structures that follow the
    /// 44-byte fixed header. Other structure types are skipped, but every
    /// length is still checked.
    pub fn from_madt_entries(entries: &[u8]) -> Result<Self, TopologyError> {
        let mut topology = Self {
            io_apics: [None; MAX_IO_APICS],
            io_apic_count: 0,
            overrides: [None; MAX_SOURCE_OVERRIDES],
            override_count: 0,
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
            match header[0] {
                MADT_IO_APIC => topology.add_io_apic(entry)?,
                MADT_SOURCE_OVERRIDE => topology.add_override(entry)?,
                _ => {}
            }
            cursor += length;
        }
        Ok(topology)
    }

    fn add_io_apic(&mut self, entry: &[u8]) -> Result<(), TopologyError> {
        if entry.len() < MADT_IO_APIC_LEN {
            return Err(TopologyError::InvalidEntry);
        }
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
        if entry.len() < MADT_SOURCE_OVERRIDE_LEN {
            return Err(TopologyError::InvalidEntry);
        }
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

    /// Global system interrupt for an ISA IRQ: its override, else identity.
    pub fn isa_gsi(&self, irq: u8) -> u32 {
        self.overrides()
            .find(|entry| entry.source == irq)
            .map_or(u32::from(irq), |entry| entry.gsi)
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
        let entries = ((version_register >> 16) & 0xff) as u16 + 1;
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
            register_id: (id_register >> 24) as u8,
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
    pub reason: &'static str,
}

impl TopologyVerdict {
    pub fn ready(&self) -> bool {
        self.reason == "ok"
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
        let legacy_routed = (0..ISA_IRQS)
            .filter(|&irq| {
                let gsi = topology.isa_gsi(irq);
                verified_units().any(|unit| unit.covers(gsi))
            })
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
        let reason = if declared == 0 {
            "no_ioapics"
        } else if units.len() < declared {
            "unit_unprobed"
        } else if rejected != 0 {
            "unit_rejected"
        } else if overlapping {
            "overlapping_gsi_ranges"
        } else if unrouted_override {
            "override_gsi_unrouted"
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
            reason,
        }
    }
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
        assert_eq!(topology.isa_gsi(0), 2);
        assert_eq!(topology.isa_gsi(1), 1);
        assert_eq!(topology.isa_gsi(9), 9);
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
                legacy_routed: 16,
                reason: "ok",
            }
        );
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
        for address in [0, 0xfec0_0002, 0xfec0_0ff0] {
            assert_eq!(
                InterruptTopology::from_madt_entries(&io_apic(0, address, 0)),
                Err(TopologyError::InvalidIoApicAddress),
                "{address:#x}"
            );
        }
        let mut twice = [0u8; 24];
        twice[..12].copy_from_slice(&io_apic(1, 0xfec0_0000, 0));
        twice[12..].copy_from_slice(&io_apic(1, 0xfec0_1000, 24));
        assert_eq!(
            InterruptTopology::from_madt_entries(&twice),
            Err(TopologyError::DuplicateIoApicId)
        );
        twice[12..].copy_from_slice(&io_apic(2, 0xfec0_0000, 24));
        assert_eq!(
            InterruptTopology::from_madt_entries(&twice),
            Err(TopologyError::DuplicateIoApicAddress)
        );
    }

    #[test]
    fn rejects_invalid_source_overrides() {
        let mut bus = source_override(0, 2, 0);
        bus[2] = 1;
        assert_eq!(
            InterruptTopology::from_madt_entries(&bus),
            Err(TopologyError::InvalidOverrideBus)
        );
        assert_eq!(
            InterruptTopology::from_madt_entries(&source_override(16, 16, 0)),
            Err(TopologyError::InvalidOverrideSource)
        );
        assert_eq!(
            InterruptTopology::from_madt_entries(&source_override(9, 9, 0x2)),
            Err(TopologyError::ReservedPolarity)
        );
        let mut pair = [0u8; 20];
        pair[..10].copy_from_slice(&source_override(0, 2, 0));
        pair[10..].copy_from_slice(&source_override(0, 3, 0));
        assert_eq!(
            InterruptTopology::from_madt_entries(&pair),
            Err(TopologyError::DuplicateOverrideSource)
        );
        pair[10..].copy_from_slice(&source_override(1, 2, 0));
        assert_eq!(
            InterruptTopology::from_madt_entries(&pair),
            Err(TopologyError::DuplicateOverrideGsi)
        );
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
        assert_eq!(
            InterruptTopology::from_madt_entries(&bytes),
            Err(TopologyError::TooManyIoApics)
        );
    }

    #[test]
    fn version_register_is_validated() {
        let declaration = IoApicDeclaration {
            id: 2,
            address: 0xfec0_0000,
            gsi_base: 24,
        };
        let unit =
            VerifiedIoApic::from_registers(declaration, 0x0200_0000, 0x0017_8011, 99).unwrap();
        assert_eq!(
            (unit.register_id, unit.version, unit.entries),
            (2, 0x11, 24)
        );
        assert_eq!(unit.masked, 24, "mask count is clamped to the pin count");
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
}
