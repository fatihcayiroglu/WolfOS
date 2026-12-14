//! Measured isolation-group audit (ADR-0120): the producer of the
//! group-isolation gate that `dma_validator` used to take as two
//! caller-supplied counts.
//!
//! The firmware claim (an ACPI DMAR or IVRS isolation group, see
//! `acpi_tables::dmar_isolation_group` / `ivrs_isolation_group`)
//! is an assertion, not proof. This audit only counts a group when
//! that assertion is complete *and* every member is confirmed by
//! PCI configuration readbacks taken at validation time:
//!
//! - The claim must be complete (no include-all / type-0x01 claim,
//!   no sub-hierarchy, multi-hop or unenumerated entries), from the
//!   expected backend, in the target's segment, and naming the
//!   target as a member.
//! - The claiming unit must be one this OS enabled, through the
//!   sealed [`OsEnabledUnits`] token, and that token must still be
//!   current. Group evidence for a unit firmware left running, or
//!   for a unit whose ownership has since moved, binds to nothing.
//! - No member may sit behind a PCI-to-PCI or CardBus bridge
//!   anywhere in the segment. Conventional bridges forward DMA with
//!   their own requester ID (an alias the claim does not list), and
//!   PCIe switches without ACS allow peer-to-peer traffic that never
//!   reaches the IOMMU. Proving ACS along a path is not implemented
//!   yet, so every member behind any bridge refuses (fail closed;
//!   only root-bus devices qualify today).
//! - Every member must be present and a type-0 (endpoint) header:
//!   a bridge member is itself a requester-ID alias source.
//! - On a multi-function device every present sibling function must
//!   also be a member: functions of one device can reach each other
//!   without passing the IOMMU, so a sibling outside the claim would
//!   be an unlisted group member. A non-zero function on a device
//!   whose function 0 is not multi-function is inconsistent and
//!   refuses.
//! - Every member other than the target must read Bus Master Enable
//!   clear on two consecutive reads. The target is the one device
//!   the domain lease authorizes; any other member able to master
//!   the bus would share the target's translation.
//!
//! Limits (recorded, not hidden): the bus-master check is a
//! point-in-time readback. Production wiring must also hold every
//! other member quiesced (owned by the resource ledger) for the
//! life of the bundle; that ledger rule does not exist yet, which is
//! one reason `validate_*` still has no production caller and DMA
//! stays denied. The audit reads configuration space only; it
//! never writes a device register.

#[cfg(test)]
use super::acpi_tables::{
    DmarClaimKind, DmarIsolationGroup, IvrsClaimKind, IvrsIsolationGroup,
    MAX_DMAR_GROUP_DEVICES, MAX_IVRS_GROUP_DEVICES,
};
#[cfg(not(test))]
use crate::acpi_tables::{
    DmarClaimKind, DmarIsolationGroup, IvrsClaimKind, IvrsIsolationGroup,
    MAX_DMAR_GROUP_DEVICES, MAX_IVRS_GROUP_DEVICES,
};
use super::PciLocation;
#[cfg(test)]
use super::iommu_backend::{FirmwareIommuBackend, OsEnabledUnits, PciFunction};
#[cfg(not(test))]
use crate::iommu_backend::{FirmwareIommuBackend, OsEnabledUnits, PciFunction};

/// Members enumerated per group; equal to both firmware caps, so
/// normalising a firmware group never truncates it.
pub(super) const MAX_GROUP_MEMBERS: usize = 64;

const _: () = assert!(
    MAX_DMAR_GROUP_DEVICES == MAX_GROUP_MEMBERS && MAX_IVRS_GROUP_DEVICES == MAX_GROUP_MEMBERS
);

const CONFIG_ID: u8 = 0x00;
const CONFIG_COMMAND: u8 = 0x04;
const CONFIG_HEADER: u8 = 0x0c;
const CONFIG_BRIDGE_BUSES: u8 = 0x18;
const COMMAND_BUS_MASTER: u32 = 1 << 2;
const HEADER_TYPE_MASK: u32 = 0x7f;
const HEADER_MULTI_FUNCTION: u32 = 0x80;
const HEADER_TYPE_ENDPOINT: u32 = 0;
const HEADER_TYPE_PCI_BRIDGE: u32 = 1;
const HEADER_TYPE_CARDBUS_BRIDGE: u32 = 2;

/// Read-only PCI configuration access for one segment's functions.
/// Implementations return an aligned dword of the function's first
/// 256 configuration bytes, and all ones for an absent function or
/// a segment they cannot reach (which the audit treats as absent,
/// and so refuses). No write method exists on purpose.
pub(super) trait PciConfigRead {
    fn read_u32(&self, segment: u16, bus: u8, device: u8, function: u8, offset: u8) -> u32;
}

/// Why an audit refused. Every refusal maps to
/// `DriverError::IsolationUnavailable` at the validator; the
/// variants exist so tests can prove each check fires on its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum GroupAuditRefusal {
    /// The firmware claim does not enumerate the whole group.
    IncompleteClaim,
    /// Claim from the other backend, or for another segment.
    ClaimMismatch,
    /// The target is not one of the claim's members.
    TargetNotMember,
    /// The claiming unit is not covered by a current OS-enabled
    /// token of this backend.
    UnitNotOsEnabled,
    /// A member sits below a bridge (requester-ID aliasing or
    /// peer-to-peer outside the IOMMU cannot be excluded).
    BehindBridge,
    /// A member reads as absent.
    MemberAbsent,
    /// A member is not a type-0 endpoint.
    MemberNotEndpoint,
    /// A present sibling function of a member is not in the claim,
    /// or a member's device layout is inconsistent.
    SiblingOutsideGroup,
    /// A member other than the target can master the bus, or its
    /// command register did not read back stable.
    MemberCanMaster,
}

/// One firmware isolation group, normalised to requester IDs.
/// Constructed only from the ACPI resolvers' output; fields are
/// private so a caller cannot widen or complete a claim.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct FirmwareIsolationGroup {
    family: FirmwareIommuBackend,
    segment: u16,
    register_base: u64,
    members: [u16; MAX_GROUP_MEMBERS],
    member_count: usize,
    complete: bool,
}

const fn requester_id(bus: u8, device: u8, function: u8) -> Option<u16> {
    if device >= 32 || function >= 8 {
        return None;
    }
    Some(((bus as u16) << 8) | ((device as u16) << 3) | function as u16)
}

const fn split_requester_id(id: u16) -> (u8, u8, u8) {
    ((id >> 8) as u8, ((id >> 3) & 0x1f) as u8, (id & 0x7) as u8)
}

impl FirmwareIsolationGroup {
    const fn incomplete(family: FirmwareIommuBackend, segment: u16, register_base: u64) -> Self {
        Self {
            family,
            segment,
            register_base,
            members: [u16::MAX; MAX_GROUP_MEMBERS],
            member_count: 0,
            complete: false,
        }
    }

    /// Normalise a DMAR resolution. Only an endpoint claim the
    /// resolver marked complete can be complete here; an
    /// include-all claim, an over-cap count or an out-of-range
    /// device/function number yields an incomplete group.
    pub(super) fn from_dmar(group: &DmarIsolationGroup) -> Self {
        let mut normalised = Self::incomplete(
            FirmwareIommuBackend::IntelVtd,
            group.claim.segment,
            group.claim.register_base,
        );
        if group.claim.kind != DmarClaimKind::Endpoint
            || !group.group_complete
            || group.member_count == 0
            || group.member_count > MAX_GROUP_MEMBERS
        {
            return normalised;
        }
        for (index, &(bus, device, function)) in
            group.members[..group.member_count].iter().enumerate()
        {
            let Some(id) = requester_id(bus, device, function) else {
                return Self::incomplete(
                    FirmwareIommuBackend::IntelVtd,
                    group.claim.segment,
                    group.claim.register_base,
                );
            };
            normalised.members[index] = id;
        }
        normalised.member_count = group.member_count;
        normalised.complete = true;
        normalised
    }

    /// Normalise an IVRS resolution. Only a specific claim the
    /// resolver marked complete can be complete here.
    pub(super) fn from_ivrs(group: &IvrsIsolationGroup) -> Self {
        let mut normalised = Self::incomplete(
            FirmwareIommuBackend::AmdVi,
            group.claim.segment,
            group.claim.register_base,
        );
        if group.claim.kind != IvrsClaimKind::Specific
            || !group.group_complete
            || group.member_count == 0
            || group.member_count > MAX_GROUP_MEMBERS
        {
            return normalised;
        }
        normalised.members[..group.member_count]
            .copy_from_slice(&group.members[..group.member_count]);
        normalised.member_count = group.member_count;
        normalised.complete = true;
        normalised
    }

    fn members(&self) -> &[u16] {
        &self.members[..self.member_count]
    }

    fn has_member(&self, id: u16) -> bool {
        self.members().contains(&id)
    }

    /// Every member other than `target`, as ledger locations in the
    /// claim's segment.
    pub(super) fn peers_of(&self, target: PciLocation) -> impl Iterator<Item = PciLocation> + '_ {
        let segment = self.segment;
        self.members()
            .iter()
            .map(move |&id| {
                let (bus, device, function) = split_requester_id(id);
                PciLocation { segment, bus, device, function }
            })
            .filter(move |&location| location != target)
    }
}

fn present(id: u32) -> bool {
    id & 0xffff != 0xffff
}

/// Every bridge window in the segment: refuse if any member bus is
/// at or below a bridge's secondary bus. Scans function 0 of every
/// slot on every bus, and the other functions of multi-function
/// devices, reading only ID, header and bus-number dwords.
fn refuse_members_behind_bridges(
    group: &FirmwareIsolationGroup,
    config: &impl PciConfigRead,
) -> Result<(), GroupAuditRefusal> {
    let segment = group.segment;
    for bus in 0..=u8::MAX {
        for device in 0..32u8 {
            if !present(config.read_u32(segment, bus, device, 0, CONFIG_ID)) {
                continue;
            }
            let multi = config.read_u32(segment, bus, device, 0, CONFIG_HEADER) >> 16
                & HEADER_MULTI_FUNCTION
                != 0;
            let functions = if multi { 8 } else { 1 };
            for function in 0..functions {
                if function != 0
                    && !present(config.read_u32(segment, bus, device, function, CONFIG_ID))
                {
                    continue;
                }
                let header =
                    config.read_u32(segment, bus, device, function, CONFIG_HEADER) >> 16
                        & HEADER_TYPE_MASK;
                if header != HEADER_TYPE_PCI_BRIDGE && header != HEADER_TYPE_CARDBUS_BRIDGE {
                    continue;
                }
                let buses = config.read_u32(segment, bus, device, function, CONFIG_BRIDGE_BUSES);
                let secondary = ((buses >> 8) & 0xff) as u8;
                let subordinate = ((buses >> 16) & 0xff) as u8;
                if group.members().iter().any(|&id| {
                    let member_bus = split_requester_id(id).0;
                    secondary <= member_bus && member_bus <= subordinate
                }) {
                    return Err(GroupAuditRefusal::BehindBridge);
                }
            }
        }
    }
    Ok(())
}

/// Audit one firmware group for `target` and return the number of
/// members verified isolated (the whole group, or a refusal).
pub(super) fn audit_group(
    group: &FirmwareIsolationGroup,
    family: FirmwareIommuBackend,
    target: PciFunction,
    units: &OsEnabledUnits,
    config: &impl PciConfigRead,
) -> Result<u32, GroupAuditRefusal> {
    if !group.complete || group.member_count == 0 {
        return Err(GroupAuditRefusal::IncompleteClaim);
    }
    if group.family != family || group.segment != target.segment {
        return Err(GroupAuditRefusal::ClaimMismatch);
    }
    let Some(target_id) = requester_id(target.bus, target.device, target.function) else {
        return Err(GroupAuditRefusal::TargetNotMember);
    };
    if !group.has_member(target_id) {
        return Err(GroupAuditRefusal::TargetNotMember);
    }
    if units.family() != family
        || !units.covers_unit(group.segment, group.register_base)
        || !units.is_current()
    {
        return Err(GroupAuditRefusal::UnitNotOsEnabled);
    }
    for (index, &id) in group.members().iter().enumerate() {
        if group.members()[..index].contains(&id) {
            return Err(GroupAuditRefusal::IncompleteClaim);
        }
    }
    refuse_members_behind_bridges(group, config)?;

    let segment = group.segment;
    for &id in group.members() {
        let (bus, device, function) = split_requester_id(id);
        if !present(config.read_u32(segment, bus, device, function, CONFIG_ID)) {
            return Err(GroupAuditRefusal::MemberAbsent);
        }
        let header = config.read_u32(segment, bus, device, function, CONFIG_HEADER) >> 16;
        if header & HEADER_TYPE_MASK != HEADER_TYPE_ENDPOINT {
            return Err(GroupAuditRefusal::MemberNotEndpoint);
        }
        let function0_header = config.read_u32(segment, bus, device, 0, CONFIG_HEADER) >> 16;
        if function0_header & HEADER_MULTI_FUNCTION != 0 {
            for sibling in 0..8u8 {
                if sibling == function {
                    continue;
                }
                let sibling_id = requester_id(bus, device, sibling)
                    .ok_or(GroupAuditRefusal::SiblingOutsideGroup)?;
                if present(config.read_u32(segment, bus, device, sibling, CONFIG_ID))
                    && !group.has_member(sibling_id)
                {
                    return Err(GroupAuditRefusal::SiblingOutsideGroup);
                }
            }
        } else if function != 0 {
            return Err(GroupAuditRefusal::SiblingOutsideGroup);
        }
        if id == target_id {
            continue;
        }
        let first = config.read_u32(segment, bus, device, function, CONFIG_COMMAND) & 0xffff;
        let second = config.read_u32(segment, bus, device, function, CONFIG_COMMAND) & 0xffff;
        // Two equal reads with Bus Master Enable clear; equality
        // also covers the second read's bit.
        if first != second || first & COMMAND_BUS_MASTER != 0 {
            return Err(GroupAuditRefusal::MemberCanMaster);
        }
    }
    u32::try_from(group.member_count).map_err(|_| GroupAuditRefusal::IncompleteClaim)
}

#[cfg(test)]
pub(super) mod fake {
    use super::PciConfigRead;
    use core::cell::Cell;

    /// One fake function: ID dword, header dword (header type in
    /// bits 16..23), command dword, bridge bus-number dword, and an
    /// optional command value for the second and later reads.
    #[derive(Clone, Copy)]
    pub(in super::super) struct FakeFunction {
        pub segment: u16,
        pub bus: u8,
        pub device: u8,
        pub function: u8,
        pub id: u32,
        pub header: u32,
        pub command: u32,
        pub bridge_buses: u32,
        pub command_after_first: Option<u32>,
    }

    impl FakeFunction {
        pub(in super::super) const fn endpoint(segment: u16, bus: u8, device: u8, function: u8) -> Self {
            Self {
                segment,
                bus,
                device,
                function,
                id: 0x1234_8086,
                header: 0,
                command: 0,
                bridge_buses: 0,
                command_after_first: None,
            }
        }
    }

    pub(in super::super) struct FakeConfig {
        pub functions: [Option<FakeFunction>; 16],
        pub command_reads: [Cell<u32>; 16],
        pub writes: Cell<u32>,
    }

    impl FakeConfig {
        pub(in super::super) fn new(functions: &[FakeFunction]) -> Self {
            let mut slots = [None; 16];
            for (index, function) in functions.iter().enumerate() {
                slots[index] = Some(*function);
            }
            Self {
                functions: slots,
                command_reads: Default::default(),
                writes: Cell::new(0),
            }
        }
    }

    impl PciConfigRead for FakeConfig {
        fn read_u32(&self, segment: u16, bus: u8, device: u8, function: u8, offset: u8) -> u32 {
            for (index, slot) in self.functions.iter().enumerate() {
                let Some(f) = slot else { continue };
                if f.segment != segment || f.bus != bus || f.device != device || f.function != function {
                    continue;
                }
                return match offset {
                    0x00 => f.id,
                    0x04 => {
                        let reads = self.command_reads[index].get();
                        self.command_reads[index].set(reads + 1);
                        match (reads, f.command_after_first) {
                            (0, _) | (_, None) => f.command,
                            (_, Some(later)) => later,
                        }
                    }
                    0x0c => f.header,
                    0x18 => f.bridge_buses,
                    _ => 0,
                };
            }
            u32::MAX
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{FakeConfig, FakeFunction};
    use super::super::acpi_tables::{
        DmarClaim, DmarClaimKind, DmarIsolationGroup, IvrsClaim, IvrsClaimKind,
        IvrsIsolationGroup, MAX_DMAR_GROUP_DEVICES, MAX_IVRS_GROUP_DEVICES,
    };
    use super::super::iommu_backend::{FirmwareIommuBackend, OsEnabledUnits, PciFunction};
    use super::{audit_group, FirmwareIsolationGroup, GroupAuditRefusal};

    const SEGMENT: u16 = 2;
    const BASE: u64 = 0xfed9_0000;
    const TARGET: PciFunction = PciFunction {
        segment: SEGMENT,
        bus: 0,
        device: 3,
        function: 0,
    };
    const PEER: (u8, u8, u8) = (0, 4, 0);

    fn dmar(members: &[(u8, u8, u8)], kind: DmarClaimKind, complete: bool) -> DmarIsolationGroup {
        let mut list = [(0xff, 0xff, 0xff); MAX_DMAR_GROUP_DEVICES];
        list[..members.len()].copy_from_slice(members);
        DmarIsolationGroup {
            claim: DmarClaim {
                segment: SEGMENT,
                register_base: BASE,
                kind,
            },
            members: list,
            member_count: members.len(),
            group_complete: complete,
        }
    }

    fn vtd_group(members: &[(u8, u8, u8)]) -> FirmwareIsolationGroup {
        FirmwareIsolationGroup::from_dmar(&dmar(members, DmarClaimKind::Endpoint, true))
    }

    fn units(family: FirmwareIommuBackend) -> OsEnabledUnits {
        OsEnabledUnits::test_fixture(family, 1, 1, &[(SEGMENT, BASE)], false)
    }

    fn clean() -> [FakeFunction; 2] {
        [
            FakeFunction::endpoint(SEGMENT, 0, 3, 0),
            FakeFunction::endpoint(SEGMENT, 0, 4, 0),
        ]
    }

    fn audit(group: &FirmwareIsolationGroup, config: &FakeConfig) -> Result<u32, GroupAuditRefusal> {
        audit_group(
            group,
            FirmwareIommuBackend::IntelVtd,
            TARGET,
            &units(FirmwareIommuBackend::IntelVtd),
            config,
        )
    }

    #[test]
    fn complete_root_bus_group_with_quiet_peers_audits_every_member() {
        let config = FakeConfig::new(&clean());
        assert_eq!(audit(&vtd_group(&[(0, 3, 0), PEER]), &config), Ok(2));
        // The target's own bus mastering is its driver's business.
        let mut functions = clean();
        functions[0].command = 0x0006;
        let config = FakeConfig::new(&functions);
        assert_eq!(audit(&vtd_group(&[(0, 3, 0), PEER]), &config), Ok(2));
        assert_eq!(config.writes.get(), 0);
    }

    #[test]
    fn firmware_claims_that_do_not_enumerate_the_group_refuse() {
        let config = FakeConfig::new(&clean());
        let include_all =
            FirmwareIsolationGroup::from_dmar(&dmar(&[], DmarClaimKind::IncludeAll, false));
        assert_eq!(audit(&include_all, &config), Err(GroupAuditRefusal::IncompleteClaim));
        let partial =
            FirmwareIsolationGroup::from_dmar(&dmar(&[(0, 3, 0)], DmarClaimKind::Endpoint, false));
        assert_eq!(audit(&partial, &config), Err(GroupAuditRefusal::IncompleteClaim));
        let bad_slot =
            FirmwareIsolationGroup::from_dmar(&dmar(&[(0, 3, 0), (0, 40, 0)], DmarClaimKind::Endpoint, true));
        assert_eq!(audit(&bad_slot, &config), Err(GroupAuditRefusal::IncompleteClaim));
        // Completeness flags on a weaker claim kind never count: an
        // include-all claim is incomplete whatever it says.
        let include_all_flagged = FirmwareIsolationGroup::from_dmar(&dmar(
            &[(0, 3, 0), PEER],
            DmarClaimKind::IncludeAll,
            true,
        ));
        assert_eq!(audit(&include_all_flagged, &config), Err(GroupAuditRefusal::IncompleteClaim));
        let duplicated = vtd_group(&[(0, 3, 0), (0, 3, 0)]);
        assert_eq!(audit(&duplicated, &config), Err(GroupAuditRefusal::IncompleteClaim));
    }

    #[test]
    fn claim_must_match_backend_segment_target_and_an_os_enabled_unit() {
        let config = FakeConfig::new(&clean());
        let group = vtd_group(&[(0, 3, 0), PEER]);
        let amd = audit_group(
            &group,
            FirmwareIommuBackend::AmdVi,
            TARGET,
            &units(FirmwareIommuBackend::AmdVi),
            &config,
        );
        assert_eq!(amd, Err(GroupAuditRefusal::ClaimMismatch));
        let other_segment = PciFunction { segment: 0, ..TARGET };
        assert_eq!(
            audit_group(&group, FirmwareIommuBackend::IntelVtd, other_segment, &units(FirmwareIommuBackend::IntelVtd), &config),
            Err(GroupAuditRefusal::ClaimMismatch)
        );
        assert_eq!(
            audit(&vtd_group(&[PEER]), &config),
            Err(GroupAuditRefusal::TargetNotMember)
        );
        for token in [
            OsEnabledUnits::test_fixture(FirmwareIommuBackend::IntelVtd, 1, 1, &[(SEGMENT, BASE + 0x1000)], false),
            OsEnabledUnits::test_fixture(FirmwareIommuBackend::IntelVtd, 1, 1, &[(0, BASE)], false),
            OsEnabledUnits::test_fixture(FirmwareIommuBackend::IntelVtd, 1, 1, &[(SEGMENT, BASE)], true),
            OsEnabledUnits::test_fixture(FirmwareIommuBackend::AmdVi, 1, 1, &[(SEGMENT, BASE)], false),
        ] {
            assert_eq!(
                audit_group(&group, FirmwareIommuBackend::IntelVtd, TARGET, &token, &config),
                Err(GroupAuditRefusal::UnitNotOsEnabled)
            );
        }
    }

    #[test]
    fn members_behind_any_bridge_refuse() {
        // Members on bus 5, below a bridge at 00:1f.0 forwarding 5..=7.
        let mut functions = [
            FakeFunction::endpoint(SEGMENT, 5, 0, 0),
            FakeFunction::endpoint(SEGMENT, 5, 1, 0),
            FakeFunction::endpoint(SEGMENT, 0, 0x1f, 0),
        ];
        functions[2].header = 1 << 16;
        functions[2].bridge_buses = (7 << 16) | (5 << 8);
        let target = PciFunction { segment: SEGMENT, bus: 5, device: 0, function: 0 };
        let group = vtd_group(&[(5, 0, 0), (5, 1, 0)]);
        let audit_at = |config: &FakeConfig| {
            audit_group(&group, FirmwareIommuBackend::IntelVtd, target, &units(FirmwareIommuBackend::IntelVtd), config)
        };
        assert_eq!(audit_at(&FakeConfig::new(&functions)), Err(GroupAuditRefusal::BehindBridge));
        // A CardBus bridge forwarding the subordinate bus refuses too.
        functions[2].header = 2 << 16;
        assert_eq!(audit_at(&FakeConfig::new(&functions)), Err(GroupAuditRefusal::BehindBridge));
        // A bridge on a non-zero function of a multi-function device is found.
        functions[2].header = 0x80 << 16;
        let mut bridge = FakeFunction::endpoint(SEGMENT, 0, 0x1f, 3);
        bridge.header = 1 << 16;
        bridge.bridge_buses = (5 << 16) | (5 << 8);
        let with_fn3 = [functions[0], functions[1], functions[2], bridge];
        assert_eq!(audit_at(&FakeConfig::new(&with_fn3)), Err(GroupAuditRefusal::BehindBridge));
        // The window boundary is exact: a bridge forwarding 6..=7 leaves bus 5 alone.
        functions[2].header = 1 << 16;
        functions[2].bridge_buses = (7 << 16) | (6 << 8);
        assert_eq!(audit_at(&FakeConfig::new(&functions)), Ok(2));
        functions[2].bridge_buses = (4 << 16) | (3 << 8);
        assert_eq!(audit_at(&FakeConfig::new(&functions)), Ok(2));
    }

    #[test]
    fn absent_and_bridge_members_refuse() {
        let only_target = FakeConfig::new(&clean()[..1]);
        assert_eq!(
            audit(&vtd_group(&[(0, 3, 0), PEER]), &only_target),
            Err(GroupAuditRefusal::MemberAbsent)
        );
        let mut functions = clean();
        // A bridge member whose window covers no member bus still
        // refuses: it is itself an alias source.
        functions[1].header = 1 << 16;
        functions[1].bridge_buses = (9 << 16) | (9 << 8);
        assert_eq!(
            audit(&vtd_group(&[(0, 3, 0), PEER]), &FakeConfig::new(&functions)),
            Err(GroupAuditRefusal::MemberNotEndpoint)
        );
        functions[1].header = 2 << 16;
        assert_eq!(
            audit(&vtd_group(&[(0, 3, 0), PEER]), &FakeConfig::new(&functions)),
            Err(GroupAuditRefusal::MemberNotEndpoint)
        );
        functions[1].header = 0x7f << 16;
        assert_eq!(
            audit(&vtd_group(&[(0, 3, 0), PEER]), &FakeConfig::new(&functions)),
            Err(GroupAuditRefusal::MemberNotEndpoint)
        );
    }

    #[test]
    fn multi_function_siblings_must_all_be_members() {
        let mut function0 = FakeFunction::endpoint(SEGMENT, 0, 3, 0);
        function0.header = 0x80 << 16;
        let sibling = FakeFunction::endpoint(SEGMENT, 0, 3, 5);
        let config = FakeConfig::new(&[function0, sibling]);
        assert_eq!(
            audit(&vtd_group(&[(0, 3, 0)]), &config),
            Err(GroupAuditRefusal::SiblingOutsideGroup)
        );
        assert_eq!(audit(&vtd_group(&[(0, 3, 0), (0, 3, 5)]), &config), Ok(2));
        // Function 5 listed while function 0 says single-function.
        function0.header = 0;
        let inconsistent = FakeConfig::new(&[function0, sibling]);
        assert_eq!(
            audit(&vtd_group(&[(0, 3, 0), (0, 3, 5)]), &inconsistent),
            Err(GroupAuditRefusal::SiblingOutsideGroup)
        );
    }

    #[test]
    fn peers_that_can_master_or_read_unstable_refuse() {
        let mut functions = clean();
        functions[1].command = 0x0004;
        assert_eq!(
            audit(&vtd_group(&[(0, 3, 0), PEER]), &FakeConfig::new(&functions)),
            Err(GroupAuditRefusal::MemberCanMaster)
        );
        // Clear on the first read, set on the second.
        functions[1].command = 0;
        functions[1].command_after_first = Some(0x0004);
        assert_eq!(
            audit(&vtd_group(&[(0, 3, 0), PEER]), &FakeConfig::new(&functions)),
            Err(GroupAuditRefusal::MemberCanMaster)
        );
        // Bus master clear on both reads, but the word changed.
        functions[1].command_after_first = Some(0x0002);
        assert_eq!(
            audit(&vtd_group(&[(0, 3, 0), PEER]), &FakeConfig::new(&functions)),
            Err(GroupAuditRefusal::MemberCanMaster)
        );
        // Memory/IO decode alone is not mastering.
        functions[1].command = 0x0003;
        functions[1].command_after_first = None;
        assert_eq!(audit(&vtd_group(&[(0, 3, 0), PEER]), &FakeConfig::new(&functions)), Ok(2));
    }

    #[test]
    fn ivrs_groups_normalise_only_complete_specific_claims() {
        let ivrs = |kind, complete, members: &[u16]| {
            let mut list = [u16::MAX; MAX_IVRS_GROUP_DEVICES];
            list[..members.len()].copy_from_slice(members);
            IvrsIsolationGroup {
                claim: IvrsClaim { segment: SEGMENT, register_base: BASE, kind },
                members: list,
                member_count: members.len(),
                group_complete: complete,
            }
        };
        let config = FakeConfig::new(&clean());
        let amd = units(FirmwareIommuBackend::AmdVi);
        let specific = FirmwareIsolationGroup::from_ivrs(&ivrs(IvrsClaimKind::Specific, true, &[0x0018, 0x0020]));
        assert_eq!(
            audit_group(&specific, FirmwareIommuBackend::AmdVi, TARGET, &amd, &config),
            Ok(2)
        );
        for group in [
            ivrs(IvrsClaimKind::All, false, &[]),
            ivrs(IvrsClaimKind::All, true, &[0x0018, 0x0020]),
            ivrs(IvrsClaimKind::Specific, false, &[0x0018, 0x0020]),
        ] {
            assert_eq!(
                audit_group(&FirmwareIsolationGroup::from_ivrs(&group), FirmwareIommuBackend::AmdVi, TARGET, &amd, &config),
                Err(GroupAuditRefusal::IncompleteClaim)
            );
        }
        // An AMD claim never satisfies a VT-d audit.
        assert_eq!(audit(&specific, &config), Err(GroupAuditRefusal::ClaimMismatch));
    }
}
