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
//! - A member behind a bridge qualifies only through a PCI Express
//!   path proven isolating (ADR-0129). Conventional and CardBus
//!   bridges forward DMA with their own requester ID (an alias the
//!   claim does not list), and PCIe switches without ACS allow
//!   peer-to-peer traffic that never reaches the IOMMU, so the bridges
//!   whose windows hold the member's bus must form one unbroken chain
//!   from a root bus, each hop a root, upstream or downstream port
//!   with the required ACS controls enabled (`pcie_acs`), and every
//!   present function on the member's own bus must also be a member.
//!   Anything else refuses as `BehindBridge`.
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
use super::pcie_acs::{
    AcsRefusal, ExtConfigRead, LinkActivity, PathOrder, PendingTransactions, PhantomFunctions,
    SlotPresence, audit_hop, pending_transactions, phantom_functions, slot_evidence,
};
#[cfg(test)]
use super::iommu_backend::{FirmwareIommuBackend, OsEnabledUnits, PciFunction};
#[cfg(not(test))]
use crate::iommu_backend::FirmwareIommuBackend;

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
pub(crate) trait PciConfigRead {
    /// One function's whole 4 KiB configuration space, reachable
    /// only inside [`PciConfigRead::with_port`].
    type Port: ExtConfigRead;

    fn read_u32(&self, segment: u16, bus: u8, device: u8, function: u8, offset: u8) -> u32;

    /// Run `check` on one function's extended configuration space,
    /// or return `None` when it cannot be reached (no ECAM region,
    /// a refused or failed mapping). `None` refuses the path.
    fn with_port<R>(
        &self,
        segment: u16,
        bus: u8,
        device: u8,
        function: u8,
        check: impl FnOnce(&Self::Port) -> R,
    ) -> Option<R>;
}

/// Why an audit refused. Every refusal maps to
/// `DriverError::IsolationUnavailable` at the validator; the
/// variants exist so tests can prove each check fires on its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum GroupAuditRefusal {
    /// The firmware claim does not enumerate the whole group.
    IncompleteClaim,
    /// Claim from the other backend, or for another segment.
    #[cfg(test)]
    ClaimMismatch,
    /// The target is not one of the claim's members.
    TargetNotMember,
    /// The claiming unit is not covered by a current OS-enabled
    /// token of this backend.
    #[cfg(test)]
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
    /// A member has Phantom Functions enabled, so its requests can
    /// carry requester IDs the claim does not name (ADR-0133).
    PhantomFunctionsEnabled,
    /// A member's capability list could not be walked to rule
    /// phantom functions out.
    CapabilityListMalformed,
}

impl GroupAuditRefusal {
    /// The refusal as the boot report names it.
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::IncompleteClaim => "incomplete_claim",
            #[cfg(test)]
            Self::ClaimMismatch => "claim_mismatch",
            Self::TargetNotMember => "target_not_member",
            #[cfg(test)]
            Self::UnitNotOsEnabled => "unit_not_os_enabled",
            Self::BehindBridge => "behind_bridge",
            Self::MemberAbsent => "member_absent",
            Self::MemberNotEndpoint => "member_not_endpoint",
            Self::SiblingOutsideGroup => "sibling_outside_group",
            Self::MemberCanMaster => "member_can_master",
            Self::PhantomFunctionsEnabled => "phantom_functions",
            Self::CapabilityListMalformed => "capability_list_malformed",
        }
    }
}

/// One function's first 256 bytes through legacy configuration
/// reads, for the checks that need nothing above 0x100. Offsets at
/// or above 0x100 read as all ones (a refusal).
struct LegacyHeader<'a, C: PciConfigRead> {
    config: &'a C,
    segment: u16,
    bus: u8,
    device: u8,
    function: u8,
}

impl<C: PciConfigRead> ExtConfigRead for LegacyHeader<'_, C> {
    fn read_u32(&self, offset: u16) -> u32 {
        match u8::try_from(offset) {
            Ok(offset) => self.config.read_u32(self.segment, self.bus, self.device, self.function, offset),
            Err(_) => u32::MAX,
        }
    }
}

/// One function's Phantom Functions state through legacy reads, as
/// the group audit sees it; also printed by the boot path report
/// (ADR-0137). Read-only.
pub(super) fn phantom_state(
    config: &impl PciConfigRead,
    segment: u16,
    bus: u8,
    device: u8,
    function: u8,
) -> Result<PhantomFunctions, AcsRefusal> {
    phantom_functions(&LegacyHeader { config, segment, bus, device, function })
}

/// Refuse a member whose requests can use requester IDs other than
/// its own. Read-only: Device Control is never written.
fn audit_requester_aliases(
    config: &impl PciConfigRead,
    segment: u16,
    bus: u8,
    device: u8,
    function: u8,
) -> Result<(), GroupAuditRefusal> {
    match phantom_state(config, segment, bus, device, function) {
        Ok(PhantomFunctions::Conventional | PhantomFunctions::Disabled) => Ok(()),
        Ok(PhantomFunctions::Enabled) => Err(GroupAuditRefusal::PhantomFunctionsEnabled),
        Err(AcsRefusal::Absent) => Err(GroupAuditRefusal::MemberAbsent),
        Err(_) => Err(GroupAuditRefusal::CapabilityListMalformed),
    }
}

/// A group that passed [`audit_group`]: its segment and member
/// count. Only the audit constructs one, so the DMA proof's group
/// gate cannot be minted from counts a caller argues for (ADR-0134).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub(super) struct AuditedGroup {
    segment: u16,
    register_base: u64,
    members: u32,
}

#[cfg(test)]
impl AuditedGroup {
    pub(super) const fn segment(&self) -> u16 {
        self.segment
    }

    /// The OS-enabled unit that translates every member (ADR-0161).
    pub(super) const fn register_base(&self) -> u64 {
        self.register_base
    }

    pub(super) const fn members(&self) -> u32 {
        self.members
    }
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
            group.claim().segment(),
            group.claim().register_base(),
        );
        if group.claim().kind() != DmarClaimKind::Endpoint
            || !group.group_complete()
            || group.member_count() == 0
            || group.member_count() > MAX_GROUP_MEMBERS
        {
            return normalised;
        }
        for (index, &(bus, device, function)) in
            group.members()[..group.member_count()].iter().enumerate()
        {
            let Some(id) = requester_id(bus, device, function) else {
                return Self::incomplete(
                    FirmwareIommuBackend::IntelVtd,
                    group.claim().segment(),
                    group.claim().register_base(),
                );
            };
            normalised.members[index] = id;
        }
        normalised.member_count = group.member_count();
        normalised.complete = true;
        normalised
    }

    /// Normalise an IVRS resolution. Only a specific claim the
    /// resolver marked complete can be complete here.
    pub(super) fn from_ivrs(group: &IvrsIsolationGroup) -> Self {
        let mut normalised = Self::incomplete(
            FirmwareIommuBackend::AmdVi,
            group.claim().segment(),
            group.claim().register_base(),
        );
        if group.claim().kind() != IvrsClaimKind::Specific
            || !group.group_complete()
            || group.member_count() == 0
            || group.member_count() > MAX_GROUP_MEMBERS
        {
            return normalised;
        }
        normalised.members[..group.member_count()]
            .copy_from_slice(&group.members()[..group.member_count()]);
        normalised.member_count = group.member_count();
        normalised.complete = true;
        normalised
    }

    fn members(&self) -> &[u16] {
        &self.members[..self.member_count]
    }

    fn has_member(&self, id: u16) -> bool {
        self.members().contains(&id)
    }

    /// Whether `location` is the group's first member, so a pass over
    /// every function audits each complete group exactly once.
    fn led_by(&self, location: PciLocation) -> bool {
        self.complete
            && self.segment == location.segment
            && self.members().first().copied()
                == requester_id(location.bus, location.device, location.function)
    }

    /// Every member other than `target`, as ledger locations in the
    /// claim's segment.
    #[cfg(test)]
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

/// Bridges recorded per segment scan; more fails closed.
const MAX_BRIDGES: usize = 128;
/// Ports between a root bus and a member; deeper fails closed.
pub(super) const MAX_PATH_DEPTH: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Bridge {
    bus: u8,
    device: u8,
    function: u8,
    cardbus: bool,
    secondary: u8,
    subordinate: u8,
}

impl Bridge {
    const fn forwards(&self, bus: u8) -> bool {
        self.secondary <= bus && bus <= self.subordinate
    }
}

/// Why a member's path was not proven isolating. The group audit
/// reports every one of these as `BehindBridge`; the variants exist
/// so tests can prove each check fires on its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PathRefusal {
    /// More bridges in the segment than the scan records.
    TooManyBridges,
    /// More ports above the member than [`MAX_PATH_DEPTH`].
    TooDeep,
    /// A CardBus bridge forwards the member's bus.
    CardBus,
    /// Bus numbers that do not form one nested chain from a root bus.
    Malformed,
    /// A port's extended configuration space could not be read.
    PortUnreachable,
    /// A port failed the ACS policy or broke the path order.
    Port(AcsRefusal),
    /// A present function on the member's bus is not a member.
    PeerOutsideGroup,
}

/// Function 0 of every slot on every bus, and the other functions of
/// multi-function devices, reading only ID and header dwords; `visit`
/// sees each present function with its header dword's upper half.
fn for_each_function(
    config: &impl PciConfigRead,
    segment: u16,
    buses: core::ops::RangeInclusive<u8>,
    mut visit: impl FnMut(u8, u8, u8, u32) -> Result<(), PathRefusal>,
) -> Result<(), PathRefusal> {
    for bus in buses {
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
                let header = config.read_u32(segment, bus, device, function, CONFIG_HEADER) >> 16;
                visit(bus, device, function, header)?;
            }
        }
    }
    Ok(())
}

/// Every PCI-to-PCI and CardBus bridge in the segment.
fn scan_bridges(
    config: &impl PciConfigRead,
    segment: u16,
    bridges: &mut [Bridge; MAX_BRIDGES],
) -> Result<usize, PathRefusal> {
    let mut count = 0usize;
    for_each_function(config, segment, 0..=u8::MAX, |bus, device, function, header| {
        let kind = header & HEADER_TYPE_MASK;
        if kind != HEADER_TYPE_PCI_BRIDGE && kind != HEADER_TYPE_CARDBUS_BRIDGE {
            return Ok(());
        }
        let buses = config.read_u32(segment, bus, device, function, CONFIG_BRIDGE_BUSES);
        let slot = bridges.get_mut(count).ok_or(PathRefusal::TooManyBridges)?;
        *slot = Bridge {
            bus,
            device,
            function,
            cardbus: kind == HEADER_TYPE_CARDBUS_BRIDGE,
            secondary: ((buses >> 8) & 0xff) as u8,
            subordinate: ((buses >> 16) & 0xff) as u8,
        };
        count += 1;
        Ok(())
    })?;
    Ok(count)
}

/// Prove the path above one member bus. A bus no bridge forwards is a
/// root bus and needs no port (the pre-ADR-0129 behaviour). Otherwise
/// the forwarding bridges, outermost first, must link bus to
/// secondary bus down to the member's bus, sit inside each other's
/// windows, start on a bus no bridge forwards, and pass the ACS hop
/// and order checks one port at a time.
fn audit_member_bus(
    segment: u16,
    members: &[u16],
    config: &impl PciConfigRead,
    bridges: &[Bridge],
    member_bus: u8,
) -> Result<(), PathRefusal> {
    let mut chain = [None::<Bridge>; MAX_PATH_DEPTH];
    let mut depth = 0usize;
    for bridge in bridges.iter().filter(|bridge| bridge.forwards(member_bus)) {
        if bridge.cardbus {
            return Err(PathRefusal::CardBus);
        }
        *chain.get_mut(depth).ok_or(PathRefusal::TooDeep)? = Some(*bridge);
        depth += 1;
    }
    if depth == 0 {
        return Ok(());
    }
    // The scan visits buses in ascending order, and a valid link puts
    // each port on its parent's secondary bus, above the parent's own
    // bus, so scan order is already outermost first; any other order
    // fails the link checks below.
    let chain = chain[..depth].iter().flatten().copied();
    let mut parent: Option<Bridge> = None;
    for bridge in chain.clone() {
        // A window with secondary above subordinate forwards nothing,
        // so it never reaches a chain.
        if bridge.secondary <= bridge.bus {
            return Err(PathRefusal::Malformed);
        }
        match parent {
            None => {
                if bridges.iter().any(|other| other.forwards(bridge.bus)) {
                    return Err(PathRefusal::Malformed);
                }
            }
            Some(parent) => {
                // With `secondary > bus` above, linking bus to the
                // parent's secondary also makes the secondaries rise.
                if bridge.bus != parent.secondary || bridge.subordinate > parent.subordinate
                {
                    return Err(PathRefusal::Malformed);
                }
            }
        }
        parent = Some(bridge);
    }
    if parent.map(|bridge| bridge.secondary) != Some(member_bus) {
        return Err(PathRefusal::Malformed);
    }
    let mut order = PathOrder::default();
    for bridge in chain {
        let role = config
            .with_port(segment, bridge.bus, bridge.device, bridge.function, |port| audit_hop(port))
            .ok_or(PathRefusal::PortUnreachable)?
            .map_err(PathRefusal::Port)?;
        order.push(role).map_err(PathRefusal::Port)?;
    }
    order.finish().map_err(PathRefusal::Port)?;
    // Below a port, everything on the member's bus shares its link
    // and could reach it without the IOMMU: all of it must be claimed.
    for_each_function(config, segment, member_bus..=member_bus, |bus, device, function, _| {
        match requester_id(bus, device, function) {
            Some(id) if members.contains(&id) => Ok(()),
            _ => Err(PathRefusal::PeerOutsideGroup),
        }
    })
}

/// Every member bus's path (see [`audit_member_bus`]).
pub(super) fn audit_member_paths(
    group: &FirmwareIsolationGroup,
    config: &impl PciConfigRead,
) -> Result<(), PathRefusal> {
    audit_paths(group.segment, group.members(), config)
}

/// The path check for one function alone, as boot diagnostics
/// (ADR-0132). It counts nothing and takes no firmware claim, so it
/// can never stand in for [`audit_group`] or feed a validator.
pub(super) fn audit_function_path(
    segment: u16,
    bus: u8,
    device: u8,
    function: u8,
    config: &impl PciConfigRead,
) -> Result<(), PathRefusal> {
    let id = requester_id(bus, device, function).ok_or(PathRefusal::Malformed)?;
    audit_paths(segment, &[id], config)
}

fn audit_paths(
    segment: u16,
    members: &[u16],
    config: &impl PciConfigRead,
) -> Result<(), PathRefusal> {
    let mut bridges = [Bridge {
        bus: 0,
        device: 0,
        function: 0,
        cardbus: false,
        secondary: 0,
        subordinate: 0,
    }; MAX_BRIDGES];
    let count = scan_bridges(config, segment, &mut bridges)?;
    let bridges = &bridges[..count];
    for (index, &id) in members.iter().enumerate() {
        let bus = split_requester_id(id).0;
        if members[..index].iter().any(|&earlier| split_requester_id(earlier).0 == bus) {
            continue;
        }
        audit_member_bus(segment, members, config, bridges, bus)?;
    }
    Ok(())
}

/// The hardware check for a function below a root port that the desktop
/// is to drive alone (ADR-0608): every port above it passes the ACS hop and
/// order checks, nothing else answers on its bus, and it is a type-0
/// endpoint whose requests carry no other requester ID. Reads only; the
/// unit's claim on the function is the caller's to prove.
#[cfg(any(test, protected_desktop))]
pub(crate) fn audit_alone_below_port(config: &impl PciConfigRead, location: PciLocation) -> Result<(), &'static str> {
    let PciLocation { segment, bus, device, function } = location;
    audit_function_path(segment, bus, device, function, config).map_err(|refusal| match refusal {
        PathRefusal::PeerOutsideGroup => "another_function_on_its_bus",
        PathRefusal::Port(_) => "port_without_acs",
        PathRefusal::PortUnreachable => "port_unreachable",
        PathRefusal::TooManyBridges | PathRefusal::TooDeep | PathRefusal::CardBus | PathRefusal::Malformed => {
            "path_malformed"
        }
    })?;
    let header = config.read_u32(segment, bus, device, function, CONFIG_HEADER) >> 16;
    if header == 0xffff || header & HEADER_TYPE_MASK != HEADER_TYPE_ENDPOINT {
        return Err("not_an_endpoint");
    }
    audit_requester_aliases(config, segment, bus, device, function).map_err(|_| "requester_id_aliases")
}

/// Audit one firmware group for `target` and return the number of
/// members verified isolated (the whole group, or a refusal).
#[cfg(test)]
pub(super) fn audit_group(
    group: &FirmwareIsolationGroup,
    family: FirmwareIommuBackend,
    target: PciFunction,
    units: &OsEnabledUnits,
    config: &impl PciConfigRead,
) -> Result<AuditedGroup, GroupAuditRefusal> {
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
    audit_group_hardware(group, target_id, config)?;
    let members = u32::try_from(group.member_count).map_err(|_| GroupAuditRefusal::IncompleteClaim)?;
    Ok(AuditedGroup { segment: group.segment, register_base: group.register_base, members })
}

/// The hardware half of [`audit_group`] (ADR-0327): every member is
/// distinct, reached with no bridge in between, present, a type-0
/// endpoint with no sibling outside the group, unable to master the bus
/// unless it is `target_id`, and free of requester-ID aliases. It reads
/// configuration space only and says nothing about the claiming unit,
/// so a pass is a hardware measurement, never group evidence: only
/// [`audit_group`], under a current OS-enabled token, mints that.
pub(super) fn audit_group_hardware(
    group: &FirmwareIsolationGroup,
    target_id: u16,
    config: &impl PciConfigRead,
) -> Result<(), GroupAuditRefusal> {
    if !group.complete || group.member_count == 0 {
        return Err(GroupAuditRefusal::IncompleteClaim);
    }
    if !group.has_member(target_id) {
        return Err(GroupAuditRefusal::TargetNotMember);
    }
    for (index, &id) in group.members().iter().enumerate() {
        if group.members()[..index].contains(&id) {
            return Err(GroupAuditRefusal::IncompleteClaim);
        }
    }
    audit_member_paths(group, config).map_err(|_| GroupAuditRefusal::BehindBridge)?;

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
        if id != target_id {
            let first = config.read_u32(segment, bus, device, function, CONFIG_COMMAND) & 0xffff;
            let second = config.read_u32(segment, bus, device, function, CONFIG_COMMAND) & 0xffff;
            // Two equal reads with Bus Master Enable clear; equality
            // also covers the second read's bit.
            if first != second || first & COMMAND_BUS_MASTER != 0 {
                return Err(GroupAuditRefusal::MemberCanMaster);
            }
        }
        // Every member, the target included: a phantom function of
        // the target is a requester ID the claim does not name.
        audit_requester_aliases(config, segment, bus, device, function)?;
    }
    Ok(())
}

/// Bus Master Enable as one function's own command register reports
/// it (ADR-0185). The driver supervisor reads this itself after the
/// caller says it set or cleared the bit; it is never a caller's word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum BusMasterState {
    Enabled,
    Disabled,
    /// Absent function, out-of-range address, an all-ones command
    /// word, or two command reads that disagree. Proves nothing.
    Unreadable,
}

/// Reads one function's Bus Master Enable (command register bit 2,
/// PCI_COMMAND_MASTER in QEMU and Linux): the ID dword must show a
/// present function and two command reads must agree.
/// Whether a function is proven removed (ADR-0196).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FunctionRemoval {
    /// The function does not answer and the slot of the port directly
    /// above its bus reports no card, on reads before and after.
    Removed,
    /// The function answers configuration reads.
    FunctionAnswers,
    /// No port forwards the function's bus as its secondary bus (a root
    /// bus), or that port has no slot: nothing reports presence.
    NoSlotAbove,
    /// The port's slot reports a card: the function may only be
    /// unreachable (a link down, a reset), not gone.
    SlotOccupied,
    /// The address is malformed, the bridges cannot be scanned, more
    /// than one bridge claims the bus, or the port cannot be read.
    Unprovable,
}

/// Proof that this kernel, not platform firmware, controls native PCI
/// Express hot-plug, so that a port's Presence Detect State reflects the
/// slot rather than a firmware or hypervisor hot-plug model (ADR-0239).
///
/// The platform grants native hot-plug control per host bridge (ACPI
/// `_OSC`), so a grant names one segment and the bus range below that
/// host bridge, and covers only ports on those buses.
///
/// The kernel mints one only from a committed `_OSC` in which the
/// bridge's firmware granted native hot-plug (ADR-0301), and only for
/// that bridge's segment and `_CRS` bus range. Without one, every removal
/// check fails closed. Host tests build one to exercise the rest of the
/// check.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct NativeHotplugGrant {
    segment: u16,
    first_bus: u8,
    last_bus: u8,
}

impl NativeHotplugGrant {
    /// The grant a committed `_OSC` proves, for exactly its host bridge.
    #[cfg(not(test))]
    pub(crate) fn from_committed_osc(osc: &crate::pci_osc::CommittedOsc) -> Self {
        let (first_bus, last_bus) = osc.buses();
        Self { segment: osc.segment(), first_bus, last_bus }
    }

    /// A grant for every bus of segment 0.
    #[cfg(test)]
    pub(crate) const fn host_test_fixture() -> Self {
        Self::host_test_covering(0, 0, u8::MAX)
    }

    #[cfg(test)]
    pub(crate) const fn host_test_covering(segment: u16, first_bus: u8, last_bus: u8) -> Self {
        Self { segment, first_bus, last_bus }
    }

    /// Whether the port at `bus` of `segment` is below the host bridge
    /// this grant was given for.
    fn covers(&self, segment: u16, bus: u8) -> bool {
        self.segment == segment && (self.first_bus..=self.last_bus).contains(&bus)
    }
}

/// Decide from the supervisor's own reads whether the function at
/// `location` is removed (ADR-0196, made fail-closed by ADR-0239). Every
/// one of these must hold, or the answer is not `Removed`:
/// - the function's whole ID dword reads all ones;
/// - exactly one bridge has the function's bus as its secondary bus, and
///   it is a downstream-facing PCI Express port with a slot;
/// - that slot's Presence Detect State is clear (set is `SlotOccupied`);
/// - the slot is Hot-Plug Capable, the port reports Data Link Layer Link
///   Active, and the link is down: a second register agrees that nothing
///   is attached;
/// - the caller holds a [`NativeHotplugGrant`] for the host bridge the
///   port is under, so the presence bit is the slot's own and not a
///   hot-plug model's;
/// - after all that, the function still reads all ones, and the port's
///   evidence reads back the same.
///
/// Anything else that does not prove the function answers or the slot is
/// occupied is `Unprovable`. Reads only.
pub(super) fn function_removal(
    config: &impl PciConfigRead,
    location: PciLocation,
    grant: Option<&NativeHotplugGrant>,
) -> FunctionRemoval {
    let PciLocation { segment, bus, device, function } = location;
    if requester_id(bus, device, function).is_none() {
        return FunctionRemoval::Unprovable;
    }
    // A vendor-id sentinel alone is sufficient for enumeration to skip
    // a function, but not to prove physical removal. Require the full
    // all-ones ID dword at both observation points (ADR-0196).
    let id = config.read_u32(segment, bus, device, function, CONFIG_ID);
    if id != u32::MAX {
        return if present(id) {
            FunctionRemoval::FunctionAnswers
        } else {
            FunctionRemoval::Unprovable
        };
    }
    let mut bridges = [Bridge { bus: 0, device: 0, function: 0, cardbus: false, secondary: 0, subordinate: 0 };
        MAX_BRIDGES];
    let Ok(count) = scan_bridges(config, segment, &mut bridges) else {
        return FunctionRemoval::Unprovable;
    };
    let mut above = bridges[..count].iter().filter(|bridge| bridge.secondary == bus && bridge.forwards(bus));
    let port = match (above.next(), above.next()) {
        (None, _) => return FunctionRemoval::NoSlotAbove,
        (Some(port), None) => *port,
        (Some(_), Some(_)) => return FunctionRemoval::Unprovable,
    };
    if port.cardbus {
        return FunctionRemoval::NoSlotAbove;
    }
    let read_port = || config.with_port(segment, port.bus, port.device, port.function, |port| slot_evidence(port));
    let evidence = match read_port() {
        Some(Ok(evidence)) => evidence,
        None | Some(Err(_)) => return FunctionRemoval::Unprovable,
    };
    match evidence.presence {
        SlotPresence::Empty => {}
        SlotPresence::NoSlot => return FunctionRemoval::NoSlotAbove,
        SlotPresence::Occupied => return FunctionRemoval::SlotOccupied,
    }
    // An empty-looking slot alone is not removal: a hot-plug model may
    // report it empty with a card present (ADR-0239). The slot must be
    // hot-plug capable, its link must be reported and down, and this
    // kernel must own native hot-plug.
    let granted = grant.is_some_and(|grant| grant.covers(segment, port.bus));
    if !evidence.hot_plug_capable || evidence.link != LinkActivity::Inactive || !granted {
        return FunctionRemoval::Unprovable;
    }
    // A vendor-id sentinel alone is sufficient for enumeration to skip
    // a function, but not to prove physical removal. Require the full
    // all-ones ID dword at both observation points (ADR-0196).
    let id = config.read_u32(segment, bus, device, function, CONFIG_ID);
    if id != u32::MAX {
        return if present(id) {
            FunctionRemoval::FunctionAnswers
        } else {
            FunctionRemoval::Unprovable
        };
    }
    // The port must still say the same after the function's second read.
    if read_port() != Some(Ok(evidence)) {
        return FunctionRemoval::Unprovable;
    }
    FunctionRemoval::Removed
}

/// What the removal check would read at a port, for boot diagnostics.
/// Only the kernel's PCI reader, which the host checks do not build, asks.
#[cfg(not(test))]
pub(super) fn port_slot_evidence(
    config: &impl PciConfigRead,
    segment: u16,
    bus: u8,
    device: u8,
    function: u8,
) -> Option<Result<super::pcie_acs::SlotEvidence, AcsRefusal>> {
    config.with_port(segment, bus, device, function, |port| slot_evidence(port))
}

pub(super) fn bus_master_state(
    config: &impl PciConfigRead,
    segment: u16,
    bus: u8,
    device: u8,
    function: u8,
) -> BusMasterState {
    if requester_id(bus, device, function).is_none()
        || !present(config.read_u32(segment, bus, device, function, CONFIG_ID))
    {
        return BusMasterState::Unreadable;
    }
    let first = config.read_u32(segment, bus, device, function, CONFIG_COMMAND) & 0xffff;
    let second = config.read_u32(segment, bus, device, function, CONFIG_COMMAND) & 0xffff;
    if first != second || first == 0xffff {
        return BusMasterState::Unreadable;
    }
    if first & COMMAND_BUS_MASTER != 0 {
        BusMasterState::Enabled
    } else {
        BusMasterState::Disabled
    }
}

/// Whether one function can raise an interrupt, as its own
/// configuration space reports it (ADR-0186).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum InterruptMaskState {
    /// INTx disabled, every MSI capability disabled and every MSI-X
    /// capability disabled or function-masked.
    Masked,
    /// At least one of those sources can signal.
    Unmasked,
    /// Absent function, out-of-range address, an all-ones word, a
    /// command word that changed during the read, or a capability
    /// list that cannot be walked. Proves nothing.
    Unreadable,
}

const COMMAND_INTX_DISABLE: u32 = 0x0400;
const STATUS_CAP_LIST: u32 = 0x10 << 16;
const CONFIG_CAPABILITY_LIST: u8 = 0x34;
const CAP_ID_MSI: u32 = 0x05;
const CAP_ID_MSIX: u32 = 0x11;
/// Message Control is the high half of each capability's first dword.
const MSI_FLAGS_ENABLE: u32 = 0x0001;
const MSIX_FLAGS_MASKALL: u32 = 0x4000;
const MSIX_FLAGS_ENABLE: u32 = 0x8000;
/// At most 48 legacy capabilities fit between 0x40 and 0x100.
const MAX_LEGACY_CAPABILITIES: usize = 48;

/// Reads one function's interrupt sources without writing anything:
/// INTx Disable (`PCI_COMMAND_INTX_DISABLE` 0x400), MSI Enable
/// (`PCI_MSI_FLAGS_ENABLE` 0x1 in capability 0x05) and MSI-X Enable /
/// Function Mask (`PCI_MSIX_FLAGS_ENABLE` 0x8000 /
/// `PCI_MSIX_FLAGS_MASKALL` 0x4000 in capability 0x11), as both
/// QEMU 8.2.2 and Linux 6.12 define them. The command word is read
/// before and after the walk and must not change.
pub(super) fn interrupt_mask_state(
    config: &impl PciConfigRead,
    segment: u16,
    bus: u8,
    device: u8,
    function: u8,
) -> InterruptMaskState {
    if requester_id(bus, device, function).is_none()
        || !present(config.read_u32(segment, bus, device, function, CONFIG_ID))
    {
        return InterruptMaskState::Unreadable;
    }
    let status_command = config.read_u32(segment, bus, device, function, CONFIG_COMMAND);
    if status_command == u32::MAX || status_command & 0xffff == 0xffff {
        return InterruptMaskState::Unreadable;
    }
    let mut unmasked = status_command & COMMAND_INTX_DISABLE == 0;
    if status_command & STATUS_CAP_LIST != 0 {
        let mut pointer = config.read_u32(segment, bus, device, function, CONFIG_CAPABILITY_LIST) & 0xff;
        let mut walked = 0;
        while pointer != 0 {
            if walked == MAX_LEGACY_CAPABILITIES || pointer < 0x40 || pointer & 0x3 != 0 {
                return InterruptMaskState::Unreadable;
            }
            walked += 1;
            let header = config.read_u32(segment, bus, device, function, pointer as u8);
            if header == u32::MAX {
                return InterruptMaskState::Unreadable;
            }
            let control = header >> 16;
            match header & 0xff {
                CAP_ID_MSI if control & MSI_FLAGS_ENABLE != 0 => unmasked = true,
                CAP_ID_MSIX if control & (MSIX_FLAGS_ENABLE | MSIX_FLAGS_MASKALL) == MSIX_FLAGS_ENABLE => {
                    unmasked = true
                }
                _ => {}
            }
            pointer = (header >> 8) & 0xff;
        }
    }
    let again = config.read_u32(segment, bus, device, function, CONFIG_COMMAND);
    if again & 0xffff != status_command & 0xffff {
        return InterruptMaskState::Unreadable;
    }
    if unmasked {
        InterruptMaskState::Unmasked
    } else {
        InterruptMaskState::Masked
    }
}

/// Whether one function is quiet as its own configuration space can
/// show it (ADR-0189): it cannot master the bus, cannot interrupt, and,
/// on PCI Express, has no non-posted request outstanding. Engine state
/// behind a device's own registers is not readable generically, so
/// this is the part of "quiesced" every function can be held to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum QuiesceState {
    Quiesced,
    /// Bus Master Enable reads set.
    BusMasterEnabled,
    /// INTx, an MSI or an MSI-X capability can signal (ADR-0186).
    InterruptsUnmasked,
    /// Device Status' Transactions Pending reads set.
    TransactionsPending,
    /// Any of the reads proves nothing, or Bus Master Enable changed
    /// between the first and the last read.
    Unreadable,
}

/// Reads one function's quiet state without writing anything. Bus
/// Master Enable is read first and last and must read clear both
/// times, so a clear Transactions Pending is not taken from a function
/// that started mastering again during the walk.
pub(super) fn quiesce_state(
    config: &impl PciConfigRead,
    segment: u16,
    bus: u8,
    device: u8,
    function: u8,
) -> QuiesceState {
    match bus_master_state(config, segment, bus, device, function) {
        BusMasterState::Disabled => {}
        BusMasterState::Enabled => return QuiesceState::BusMasterEnabled,
        BusMasterState::Unreadable => return QuiesceState::Unreadable,
    }
    match pending_transactions(&LegacyHeader { config, segment, bus, device, function }) {
        Ok(PendingTransactions::Conventional | PendingTransactions::Clear) => {}
        Ok(PendingTransactions::Pending) => return QuiesceState::TransactionsPending,
        Err(_) => return QuiesceState::Unreadable,
    }
    match interrupt_mask_state(config, segment, bus, device, function) {
        InterruptMaskState::Masked => {}
        InterruptMaskState::Unmasked => return QuiesceState::InterruptsUnmasked,
        InterruptMaskState::Unreadable => return QuiesceState::Unreadable,
    }
    match bus_master_state(config, segment, bus, device, function) {
        BusMasterState::Disabled => QuiesceState::Quiesced,
        BusMasterState::Enabled | BusMasterState::Unreadable => QuiesceState::Unreadable,
    }
}

/// A firmware isolation group as the boot walk resolved it, before
/// normalisation (ADR-0327).
#[derive(Clone, Copy)]
pub(crate) enum FirmwareGroupRef<'a> {
    Dmar(&'a DmarIsolationGroup),
    Ivrs(&'a IvrsIsolationGroup),
}

/// The hardware audit of one complete firmware group at boot
/// (ADR-0327). `refusal` is `None` when every member measured
/// isolating; that is a measurement, not group evidence, since no unit
/// is OS-enabled at boot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct GroupReadiness {
    pub segment: u16,
    pub register_base: u64,
    pub lead: PciLocation,
    pub members: usize,
    pub refusal: Option<&'static str>,
}

/// Audit the hardware of the complete group `location` leads: `None`
/// when the group is incomplete or another member leads it, so a walk
/// over every function audits each complete group once. Reads only.
pub(crate) fn audit_led_group(
    config: &impl PciConfigRead,
    group: FirmwareGroupRef<'_>,
    location: PciLocation,
) -> Option<GroupReadiness> {
    let group = match group {
        FirmwareGroupRef::Dmar(group) => FirmwareIsolationGroup::from_dmar(group),
        FirmwareGroupRef::Ivrs(group) => FirmwareIsolationGroup::from_ivrs(group),
    };
    if !group.led_by(location) {
        return None;
    }
    let target = requester_id(location.bus, location.device, location.function)?;
    Some(GroupReadiness {
        segment: group.segment,
        register_base: group.register_base,
        lead: location,
        members: group.member_count,
        refusal: audit_group_hardware(&group, target, config).err().map(GroupAuditRefusal::name),
    })
}

/// What the boot pass measured over every function it visited
/// (ADR-0327): each function's quiet state and requester aliasing, and
/// each complete firmware group's hardware audit. Nothing here grants
/// DMA: production holds no OS-enabled unit, so no group evidence and
/// no proof bundle can exist.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct ReadinessTally {
    pub functions: u32,
    pub quiesced: u32,
    pub bus_master: u32,
    pub interrupts_unmasked: u32,
    pub pending: u32,
    pub unreadable: u32,
    pub phantom: u32,
    pub aliases_unreadable: u32,
    pub groups_complete: u32,
    pub groups_isolating: u32,
    pub groups_refused: u32,
}

impl ReadinessTally {
    /// Read one present function's quiet state and requester aliasing.
    pub(crate) fn record_function(&mut self, config: &impl PciConfigRead, location: PciLocation) {
        let PciLocation { segment, bus, device, function } = location;
        self.functions = self.functions.saturating_add(1);
        let slot = match quiesce_state(config, segment, bus, device, function) {
            QuiesceState::Quiesced => &mut self.quiesced,
            QuiesceState::BusMasterEnabled => &mut self.bus_master,
            QuiesceState::InterruptsUnmasked => &mut self.interrupts_unmasked,
            QuiesceState::TransactionsPending => &mut self.pending,
            QuiesceState::Unreadable => &mut self.unreadable,
        };
        *slot = slot.saturating_add(1);
        match audit_requester_aliases(config, segment, bus, device, function) {
            Ok(()) => {}
            Err(GroupAuditRefusal::PhantomFunctionsEnabled) => self.phantom = self.phantom.saturating_add(1),
            Err(_) => self.aliases_unreadable = self.aliases_unreadable.saturating_add(1),
        }
    }

    pub(crate) fn record_group(&mut self, group: &GroupReadiness) {
        self.groups_complete = self.groups_complete.saturating_add(1);
        let slot = if group.refusal.is_none() { &mut self.groups_isolating } else { &mut self.groups_refused };
        *slot = slot.saturating_add(1);
    }

    /// Every function landed in exactly one quiet state, and every
    /// audited group in exactly one outcome.
    pub(crate) const fn consistent(&self) -> bool {
        let quiet = self.quiesced as u64
            + self.bus_master as u64
            + self.interrupts_unmasked as u64
            + self.pending as u64
            + self.unreadable as u64;
        quiet == self.functions as u64
            && self.phantom as u64 + self.aliases_unreadable as u64 <= self.functions as u64
            && self.groups_isolating as u64 + self.groups_refused as u64 == self.groups_complete as u64
            && self.groups_complete <= self.functions
    }
}

/// Whether removal of every function of device 0 on `bus` is proven
/// (ADR-0239), not only function 0's (ADR-0315): a multi-function card
/// is gone only when no function of it answers and the slot above says
/// so. Reads only.
#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
pub(super) fn card_removed(config: &impl PciConfigRead, segment: u16, bus: u8, grant: Option<&NativeHotplugGrant>) -> bool {
    (0..8u8).all(|function| {
        function_removal(config, PciLocation { segment, bus, device: 0, function }, grant) == FunctionRemoval::Removed
    })
}

/// Whether every function on a bus from `first_bus` to `last_bus` that
/// answers can no longer master the bus (ADR-0302, ADR-0310): Bus Master
/// Enable reads clear before and after Device Status' Transactions
/// Pending, which must be clear or absent. A card in a slot may carry a
/// bridge or a switch, so every bus the port forwards is read, not only
/// the first. A function that answers with a malformed ID, or any read
/// that proves nothing, makes the answer false. Interrupt sources are
/// not required off: a slot that is powered off raises none. Reads only.
#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
pub(super) fn slot_functions_quiet(config: &impl PciConfigRead, segment: u16, first_bus: u8, last_bus: u8) -> bool {
    if first_bus > last_bus {
        return false;
    }
    for bus in first_bus..=last_bus {
        for device in 0..32u8 {
            let id = config.read_u32(segment, bus, device, 0, CONFIG_ID);
            if id == u32::MAX {
                continue;
            }
            let header = config.read_u32(segment, bus, device, 0, CONFIG_HEADER);
            if header == u32::MAX {
                return false;
            }
            let functions = if (header >> 16) & HEADER_MULTI_FUNCTION != 0 { 8 } else { 1 };
            for function in 0..functions {
                if !function_quiet(config, segment, bus, device, function) {
                    return false;
                }
            }
        }
    }
    true
}

#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
fn function_quiet(config: &impl PciConfigRead, segment: u16, bus: u8, device: u8, function: u8) -> bool {
    let id = config.read_u32(segment, bus, device, function, CONFIG_ID);
    if id == u32::MAX && function != 0 {
        return true;
    }
    if bus_master_state(config, segment, bus, device, function) != BusMasterState::Disabled {
        return false;
    }
    match pending_transactions(&LegacyHeader { config, segment, bus, device, function }) {
        Ok(PendingTransactions::Conventional | PendingTransactions::Clear) => {}
        Ok(PendingTransactions::Pending) | Err(_) => return false,
    }
    bus_master_state(config, segment, bus, device, function) == BusMasterState::Disabled
}

/// A port's slot registers as [`slot_capability`] finds them, for the
/// hot-plug smoke's PCI reader.
#[cfg(feature = "pcie-hotplug-smoke")]
pub(super) fn port_slot_capability(
    config: &impl PciConfigRead,
    segment: u16,
    bus: u8,
    device: u8,
    function: u8,
) -> Result<Option<(u16, u32)>, AcsRefusal> {
    super::pcie_acs::slot_capability(&LegacyHeader { config, segment, bus, device, function })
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
        /// The command read (counted from 0) from which
        /// `command_after_first` is served; 1 unless a test moves it.
        pub command_change_at: u32,
        /// PCI Express Device/Port Type and optional ACS
        /// (capability, control); `None` is a conventional function.
        pub express: Option<(u8, Option<(u16, u16)>)>,
        /// PCI Express Device Control dword (control low, status
        /// high), served at capability + 0x08.
        pub device_control: u32,
        /// Dwords (offset, value) written over the layout last, for
        /// capability lists a test builds by hand.
        pub overrides: &'static [(u16, u32)],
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
                command_change_at: 1,
                express: None,
                device_control: 0,
                overrides: &[],
            }
        }

        /// A PCI-to-PCI bridge forwarding `secondary..=subordinate`.
        pub(in super::super) const fn bridge(
            segment: u16,
            bus: u8,
            device: u8,
            function: u8,
            secondary: u8,
            subordinate: u8,
            express: Option<(u8, Option<(u16, u16)>)>,
        ) -> Self {
            let mut bridge = Self::endpoint(segment, bus, device, function);
            bridge.header = 1 << 16;
            bridge.bridge_buses = ((subordinate as u32) << 16) | ((secondary as u32) << 8) | bus as u32;
            bridge.express = express;
            bridge
        }
    }

    impl FakeFunction {
        /// A PCI Express root port forwarding only `secondary`, with a
        /// slot implemented whose Presence Detect State reads `occupied`
        /// (ADR-0196).
        pub(in super::super) const fn root_port_with_slot(
            segment: u16,
            bus: u8,
            device: u8,
            function: u8,
            secondary: u8,
            occupied: bool,
        ) -> Self {
            // A hot-plug capable slot (Slot Capabilities at 0x64) on a port
            // that reports Data Link Layer Link Active (Link Capabilities at
            // 0x5c), whose link is up exactly when a card is present (Link
            // Status, the high half of 0x60), as a native hot-plug slot is.
            const FLAGS: u32 = 0x10 | (4 << 20) | (0x2 << 16) | (0x0100 << 16);
            const LNKCAP: (u16, u32) = (0x5c, 0x0010_0000);
            const SLTCAP: (u16, u32) = (0x64, 0x0000_0040);
            let mut port = Self::bridge(segment, bus, device, function, secondary, secondary, Some((4, None)));
            port.overrides = if occupied {
                &[(0x50, FLAGS), LNKCAP, (0x60, 0x2000 << 16), SLTCAP, (0x68, 0x0040 << 16)]
            } else {
                &[(0x50, FLAGS), LNKCAP, (0x60, 0), SLTCAP, (0x68, 0)]
            };
            port
        }
    }

    /// A function's 4 KiB space as `pcie_acs` reads it: the PCI
    /// Express capability at 0x50 behind an MSI capability at 0x40,
    /// and ACS at 0x148 behind an AER header at 0x100.
    pub(in super::super) struct FakePort {
        dwords: [u32; 1024],
    }

    impl FakePort {
        fn of(function: Option<&FakeFunction>) -> Self {
            let mut dwords = [0u32; 1024];
            let Some(function) = function else {
                return Self { dwords: [u32::MAX; 1024] };
            };
            dwords[0] = function.id;
            dwords[0x0c / 4] = function.header;
            dwords[0x18 / 4] = function.bridge_buses;
            if let Some((kind, acs)) = function.express {
                dwords[1] = 0x10 << 16;
                dwords[0x34 / 4] = 0x40;
                dwords[0x40 / 4] = 0x05 | (0x50 << 8);
                dwords[0x50 / 4] = 0x10 | (u32::from(kind) << 20) | (0x2 << 16);
                dwords[0x58 / 4] = function.device_control;
                if let Some((capability, control)) = acs {
                    dwords[0x100 / 4] = 0x0001 | (1 << 16) | (0x148 << 20);
                    dwords[0x148 / 4] = 0x000d | (1 << 16);
                    dwords[0x14c / 4] = u32::from(capability) | (u32::from(control) << 16);
                }
            }
            for (offset, value) in function.overrides {
                dwords[usize::from(*offset / 4)] = *value;
            }
            Self { dwords }
        }
    }

    impl super::ExtConfigRead for FakePort {
        fn read_u32(&self, offset: u16) -> u32 {
            assert_eq!(offset & 3, 0, "unaligned read");
            self.dwords.get(usize::from(offset / 4)).copied().unwrap_or(u32::MAX)
        }
    }

    pub(in super::super) struct FakeConfig {
        pub functions: [Option<FakeFunction>; 16],
        pub command_reads: [Cell<u32>; 16],
        pub writes: Cell<u32>,
        /// Whether `with_port` can reach extended configuration.
        pub extended: bool,
        /// How many ports `with_port` opened.
        pub ports_opened: Cell<u32>,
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
                extended: true,
                ports_opened: Cell::new(0),
            }
        }
    }

    impl PciConfigRead for FakeConfig {
        type Port = FakePort;

        fn with_port<R>(
            &self,
            segment: u16,
            bus: u8,
            device: u8,
            function: u8,
            check: impl FnOnce(&FakePort) -> R,
        ) -> Option<R> {
            if !self.extended {
                return None;
            }
            self.ports_opened.set(self.ports_opened.get() + 1);
            let found = self.functions.iter().flatten().find(|f| {
                f.segment == segment && f.bus == bus && f.device == device && f.function == function
            });
            Some(check(&FakePort::of(found)))
        }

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
                        let command = match f.command_after_first {
                            Some(later) if reads >= f.command_change_at => later,
                            _ => f.command,
                        };
                        // Status (high half) as the port serves it,
                        // so the capability list is reachable.
                        (command & 0xffff) | (FakePort::of(Some(f)).dwords[1] & 0xffff_0000)
                    }
                    0x0c => f.header,
                    other => FakePort::of(Some(f)).dwords[usize::from(other / 4)],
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
    use super::{
        audit_function_path, audit_group, audit_member_paths, bus_master_state, interrupt_mask_state,
        phantom_state, quiesce_state, slot_functions_quiet, BusMasterState, InterruptMaskState, QuiesceState,
        FirmwareIsolationGroup, GroupAuditRefusal,
        PathRefusal, MAX_PATH_DEPTH,
    };
    use super::super::pcie_acs::{AcsRefusal, PcieRole, PhantomFunctions, ACS_REQUIRED, ACS_UF};
    use super::{audit_alone_below_port, card_removed, function_removal, FunctionRemoval, NativeHotplugGrant, PciConfigRead};
    use super::super::PciLocation;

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
        DmarIsolationGroup::for_test(
            DmarClaim::for_test(SEGMENT, BASE, kind),
            list,
            members.len(),
            complete,
        )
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
        ).map(|a| a.members())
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
        // The audit names the unit that translates the group (ADR-0161).
        let audited = audit_group(
            &vtd_group(&[(0, 3, 0), PEER]),
            FirmwareIommuBackend::IntelVtd,
            TARGET,
            &units(FirmwareIommuBackend::IntelVtd),
            &config,
        )
        .unwrap();
        assert_eq!((audited.segment(), audited.register_base()), (SEGMENT, BASE));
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
        ).map(|a| a.members());
        assert_eq!(amd, Err(GroupAuditRefusal::ClaimMismatch));
        let other_segment = PciFunction { segment: 0, ..TARGET };
        assert_eq!(
            audit_group(&group, FirmwareIommuBackend::IntelVtd, other_segment, &units(FirmwareIommuBackend::IntelVtd), &config).map(|a| a.members()),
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
                audit_group(&group, FirmwareIommuBackend::IntelVtd, TARGET, &token, &config).map(|a| a.members()),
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
            audit_group(&group, FirmwareIommuBackend::IntelVtd, target, &units(FirmwareIommuBackend::IntelVtd), config).map(|a| a.members())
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

    const ROOT: u8 = 0x4;
    const UP: u8 = 0x5;
    const DOWN: u8 = 0x6;
    const FULL: Option<(u16, u16)> = Some((0x7f, ACS_REQUIRED));

    fn member_at(bus: u8) -> FakeFunction {
        FakeFunction::endpoint(SEGMENT, bus, 0, 0)
    }

    fn paths(members: &[(u8, u8, u8)], functions: &[FakeFunction]) -> Result<(), PathRefusal> {
        audit_member_paths(&vtd_group(members), &FakeConfig::new(functions))
    }

    #[test]
    fn a_member_below_an_isolating_root_port_audits() {
        let functions = [
            FakeFunction::bridge(SEGMENT, 0, 0x1c, 0, 5, 5, Some((ROOT, FULL))),
            member_at(5),
        ];
        let target = PciFunction { segment: SEGMENT, bus: 5, device: 0, function: 0 };
        let config = FakeConfig::new(&functions);
        let units = units(FirmwareIommuBackend::IntelVtd);
        assert_eq!(
            audit_group(&vtd_group(&[(5, 0, 0)]), FirmwareIommuBackend::IntelVtd, target, &units, &config).map(|a| a.members()),
            Ok(1)
        );
        assert_eq!(config.ports_opened.get(), 1);
        // The same port without the required controls enabled refuses.
        let mut weak = functions;
        weak[0].express = Some((ROOT, Some((0x7f, ACS_REQUIRED & !ACS_UF))));
        let config = FakeConfig::new(&weak);
        assert_eq!(
            audit_group(&vtd_group(&[(5, 0, 0)]), FirmwareIommuBackend::IntelVtd, target, &units, &config).map(|a| a.members()),
            Err(GroupAuditRefusal::BehindBridge)
        );
    }

    #[test]
    fn every_member_bus_is_checked_not_only_the_first() {
        let functions = [
            FakeFunction::bridge(SEGMENT, 0, 0x1c, 0, 5, 5, Some((ROOT, FULL))),
            FakeFunction::bridge(SEGMENT, 0, 0x1d, 0, 6, 6, Some((ROOT, None))),
            member_at(5),
            member_at(6),
        ];
        assert_eq!(paths(&[(5, 0, 0)], &functions), Ok(()));
        assert_eq!(paths(&[(5, 0, 0), (6, 0, 0)], &functions), Err(PathRefusal::Port(AcsRefusal::NoAcs)));
        assert_eq!(paths(&[(6, 0, 0), (5, 0, 0)], &functions), Err(PathRefusal::Port(AcsRefusal::NoAcs)));
    }

    #[test]
    fn one_function_path_matches_the_group_path_audit() {
        // The QEMU smoke's shape: one endpoint per root port, one port
        // with the controls supported but off, one with no ACS at all.
        let functions = [
            FakeFunction::bridge(SEGMENT, 0, 0x10, 0, 1, 1, Some((ROOT, Some((0x5f, 0))))),
            FakeFunction::bridge(SEGMENT, 0, 0x11, 0, 2, 2, Some((ROOT, None))),
            member_at(1),
            member_at(2),
        ];
        let config = FakeConfig::new(&functions);
        assert_eq!(
            audit_function_path(SEGMENT, 1, 0, 0, &config),
            Err(PathRefusal::Port(AcsRefusal::AcsControlsMissing { missing: ACS_REQUIRED }))
        );
        assert_eq!(
            audit_function_path(SEGMENT, 2, 0, 0, &config),
            Err(PathRefusal::Port(AcsRefusal::NoAcs))
        );
        // A root-bus function needs no port; an isolating port passes.
        assert_eq!(audit_function_path(SEGMENT, 0, 0x10, 0, &config), Ok(()));
        let mut isolating = functions;
        isolating[0].express = Some((ROOT, FULL));
        assert_eq!(audit_function_path(SEGMENT, 1, 0, 0, &FakeConfig::new(&isolating)), Ok(()));
        // The same answers as a one-member group, by construction.
        assert_eq!(paths(&[(1, 0, 0)], &isolating), Ok(()));
        assert_eq!(
            paths(&[(2, 0, 0)], &functions),
            audit_function_path(SEGMENT, 2, 0, 0, &config)
        );
        // A second function on the bus is a peer outside a one-function check.
        let mut peer = member_at(1);
        peer.device = 1;
        let crowded = [isolating[0], isolating[1], isolating[2], isolating[3], peer];
        assert_eq!(
            audit_function_path(SEGMENT, 1, 0, 0, &FakeConfig::new(&crowded)),
            Err(PathRefusal::PeerOutsideGroup)
        );
        assert_eq!(audit_function_path(SEGMENT, 1, 32, 0, &config), Err(PathRefusal::Malformed));
    }

    #[test]
    fn a_function_alone_below_a_root_port_needs_its_controls_on_and_no_peer() {
        let functions = [
            FakeFunction::bridge(SEGMENT, 0, 0x10, 0, 1, 1, Some((ROOT, Some((0x5f, 0))))),
            FakeFunction::bridge(SEGMENT, 0, 0x11, 0, 2, 2, Some((ROOT, None))),
            member_at(1),
            member_at(2),
        ];
        let at = |bus| PciLocation { segment: SEGMENT, bus, device: 0, function: 0 };
        // The controls offered but off, as QEMU's root port leaves them.
        assert_eq!(audit_alone_below_port(&FakeConfig::new(&functions), at(1)), Err("port_without_acs"));
        assert_eq!(audit_alone_below_port(&FakeConfig::new(&functions), at(2)), Err("port_without_acs"));
        let mut isolating = functions;
        isolating[0].express = Some((ROOT, FULL));
        assert_eq!(audit_alone_below_port(&FakeConfig::new(&isolating), at(1)), Ok(()));
        let mut peer = member_at(1);
        peer.device = 1;
        let crowded = [isolating[0], isolating[1], isolating[2], isolating[3], peer];
        assert_eq!(audit_alone_below_port(&FakeConfig::new(&crowded), at(1)), Err("another_function_on_its_bus"));
        // A bridge is not driven, even alone below a port.
        let below = [isolating[0], FakeFunction::bridge(SEGMENT, 1, 0, 0, 2, 2, Some((UP, None)))];
        assert_eq!(audit_alone_below_port(&FakeConfig::new(&below), at(1)), Err("not_an_endpoint"));
    }

    #[test]
    fn a_whole_switch_below_a_root_port_audits() {
        let switch = [
            FakeFunction::bridge(SEGMENT, 0, 0x1c, 0, 1, 3, Some((ROOT, FULL))),
            FakeFunction::bridge(SEGMENT, 1, 0, 0, 2, 3, Some((UP, None))),
            FakeFunction::bridge(SEGMENT, 2, 0, 0, 3, 3, Some((DOWN, FULL))),
            member_at(3),
        ];
        assert_eq!(paths(&[(3, 0, 0)], &switch), Ok(()));
        // Two members on one bus open each port once.
        let mut sibling = member_at(3);
        sibling.function = 1;
        let mut both = [switch[0], switch[1], switch[2], switch[3], sibling];
        both[3].header = 0x80 << 16;
        let config = FakeConfig::new(&both);
        assert_eq!(audit_member_paths(&vtd_group(&[(3, 0, 0), (3, 0, 1)]), &config), Ok(()));
        assert_eq!(config.ports_opened.get(), 3);
        // A member on the switch's internal bus has no downstream port.
        let mut on_internal = switch;
        on_internal[3] = member_at(2);
        on_internal[2] = FakeFunction::endpoint(SEGMENT, 9, 0, 0);
        assert_eq!(
            paths(&[(2, 0, 0)], &on_internal),
            Err(PathRefusal::Port(AcsRefusal::UnexpectedRole(PcieRole::UpstreamPort)))
        );
        // A downstream port without ACS refuses.
        let mut weak = switch;
        weak[2].express = Some((DOWN, None));
        assert_eq!(paths(&[(3, 0, 0)], &weak), Err(PathRefusal::Port(AcsRefusal::NoAcs)));
        // A switch hanging off nothing (downstream port first) refuses.
        let headless = [
            FakeFunction::bridge(SEGMENT, 0, 0x1c, 0, 3, 3, Some((DOWN, FULL))),
            member_at(3),
        ];
        assert_eq!(
            paths(&[(3, 0, 0)], &headless),
            Err(PathRefusal::Port(AcsRefusal::UnexpectedRole(PcieRole::DownstreamPort)))
        );
    }

    #[test]
    fn aliasing_conventional_and_unreadable_ports_refuse() {
        let bridge = |express| [FakeFunction::bridge(SEGMENT, 0, 0x1e, 0, 5, 5, express), member_at(5)];
        assert_eq!(paths(&[(5, 0, 0)], &bridge(None)), Err(PathRefusal::Port(AcsRefusal::NotPcie)));
        assert_eq!(
            paths(&[(5, 0, 0)], &bridge(Some((0x7, FULL)))),
            Err(PathRefusal::Port(AcsRefusal::RequesterIdAlias))
        );
        let mut unreachable = FakeConfig::new(&bridge(Some((ROOT, FULL))));
        unreachable.extended = false;
        assert_eq!(
            audit_member_paths(&vtd_group(&[(5, 0, 0)]), &unreachable),
            Err(PathRefusal::PortUnreachable)
        );
        let mut cardbus = bridge(Some((ROOT, FULL)));
        cardbus[0].header = 2 << 16;
        assert_eq!(paths(&[(5, 0, 0)], &cardbus), Err(PathRefusal::CardBus));
    }

    #[test]
    fn bus_numbers_must_form_one_nested_chain_from_a_root_bus() {
        let root = |secondary, subordinate| {
            FakeFunction::bridge(SEGMENT, 0, 0x1c, 0, secondary, subordinate, Some((ROOT, FULL)))
        };
        // The last port's secondary bus must be the member's bus.
        assert_eq!(paths(&[(5, 0, 0)], &[root(4, 5), member_at(5)]), Err(PathRefusal::Malformed));
        // Two ports on bus 0 forwarding the same bus do not link.
        let twins = [
            root(5, 5),
            FakeFunction::bridge(SEGMENT, 0, 0x1d, 0, 5, 6, Some((ROOT, FULL))),
            member_at(5),
        ];
        assert_eq!(paths(&[(5, 0, 0)], &twins), Err(PathRefusal::Malformed));
        // A bridge whose secondary bus is not below its own bus.
        let looped = [FakeFunction::bridge(SEGMENT, 5, 0, 0, 5, 5, Some((ROOT, FULL))), member_at(5)];
        assert_eq!(paths(&[(5, 0, 0)], &looped), Err(PathRefusal::Malformed));
        // A child window that escapes its parent's.
        let escaping = [
            root(1, 5),
            FakeFunction::bridge(SEGMENT, 1, 0, 0, 2, 9, Some((UP, None))),
            FakeFunction::bridge(SEGMENT, 2, 0, 0, 5, 5, Some((DOWN, FULL))),
            member_at(5),
        ];
        assert_eq!(paths(&[(5, 0, 0)], &escaping), Err(PathRefusal::Malformed));
        let mut nested = escaping;
        nested[1].bridge_buses = (5 << 16) | (2 << 8) | 1;
        assert_eq!(paths(&[(5, 0, 0)], &nested), Ok(()));
        // A port must sit on its parent's secondary bus.
        let skipped = [
            root(1, 5),
            FakeFunction::bridge(SEGMENT, 3, 0, 0, 4, 5, Some((UP, None))),
            FakeFunction::bridge(SEGMENT, 4, 0, 0, 5, 5, Some((DOWN, FULL))),
            member_at(5),
        ];
        assert_eq!(paths(&[(5, 0, 0)], &skipped), Err(PathRefusal::Malformed));
        // Ports that each forward their own bus are not a chain, even
        // when every link and role would otherwise line up.
        let self_forwarding = [
            root(5, 5),
            FakeFunction::bridge(SEGMENT, 5, 1, 0, 5, 5, Some((UP, None))),
            FakeFunction::bridge(SEGMENT, 5, 2, 0, 5, 5, Some((DOWN, FULL))),
            member_at(5),
        ];
        assert_eq!(paths(&[(5, 0, 0)], &self_forwarding), Err(PathRefusal::Malformed));
        // The fake's listing order does not matter: the scan walks buses.
        let mut reversed = nested;
        reversed.reverse();
        assert_eq!(paths(&[(5, 0, 0)], &reversed), Ok(()));
        // The first port must sit on a bus no bridge forwards.
        let floating = [
            FakeFunction::bridge(SEGMENT, 0, 0x1d, 0, 3, 3, Some((ROOT, FULL))),
            FakeFunction::bridge(SEGMENT, 3, 0, 0, 5, 5, Some((ROOT, FULL))),
            member_at(5),
        ];
        assert_eq!(paths(&[(5, 0, 0)], &floating), Err(PathRefusal::Malformed));
        // A path deeper than the bound refuses before any port is read.
        let mut deep = [member_at(9); 10];
        for depth in 0..MAX_PATH_DEPTH as u8 + 1 {
            deep[usize::from(depth)] = FakeFunction::bridge(
                SEGMENT, depth, 0, 0, depth + 1, MAX_PATH_DEPTH as u8 + 1, Some((ROOT, FULL)),
            );
        }
        let config = FakeConfig::new(&deep);
        assert_eq!(
            audit_member_paths(&vtd_group(&[(9, 0, 0)]), &config),
            Err(PathRefusal::TooDeep)
        );
        assert_eq!(config.ports_opened.get(), 0);
    }

    #[test]
    fn everything_on_a_member_bus_below_a_port_must_be_a_member() {
        let functions = [
            FakeFunction::bridge(SEGMENT, 0, 0x1c, 0, 5, 5, Some((ROOT, FULL))),
            member_at(5),
            FakeFunction::endpoint(SEGMENT, 5, 1, 0),
        ];
        assert_eq!(paths(&[(5, 0, 0)], &functions), Err(PathRefusal::PeerOutsideGroup));
        assert_eq!(paths(&[(5, 0, 0), (5, 1, 0)], &functions), Ok(()));
        // A root-bus member keeps the pre-path rule: peers are checked
        // by the bus-master audit, not refused here.
        let root_bus = [FakeFunction::endpoint(SEGMENT, 0, 3, 0), FakeFunction::endpoint(SEGMENT, 0, 4, 0)];
        assert_eq!(paths(&[(0, 3, 0)], &root_bus), Ok(()));
    }

    /// Every function of bus 0 is a bridge: more than the scan holds.
    struct AllBridges;

    impl super::PciConfigRead for AllBridges {
        type Port = super::fake::FakePort;
        fn read_u32(&self, _: u16, bus: u8, _: u8, _: u8, offset: u8) -> u32 {
            match (bus, offset) {
                (0, 0x00) => 0x1234_8086,
                (0, 0x0c) => (0x80 | 1) << 16,
                (0, 0x18) => 0x0000_0100,
                _ => u32::MAX,
            }
        }
        fn with_port<R>(&self, _: u16, _: u8, _: u8, _: u8, _: impl FnOnce(&Self::Port) -> R) -> Option<R> {
            None
        }
    }

    #[test]
    fn more_bridges_than_the_scan_holds_refuse() {
        assert_eq!(
            audit_member_paths(&vtd_group(&[(0, 3, 0)]), &AllBridges),
            Err(PathRefusal::TooManyBridges)
        );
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

    fn express(device_control: u32) -> [FakeFunction; 2] {
        let mut functions = clean();
        for function in &mut functions {
            function.express = Some((0x0, None));
            function.device_control = 0x0010_2810;
        }
        functions[1].device_control = device_control;
        functions
    }

    #[test]
    fn express_members_without_phantom_functions_audit() {
        let config = FakeConfig::new(&express(0x0000_2810));
        assert_eq!(audit(&vtd_group(&[(0, 3, 0), PEER]), &config), Ok(2));
        // Every other Device Control bit and a busy status.
        let config = FakeConfig::new(&express(0x003f_fdff));
        assert_eq!(audit(&vtd_group(&[(0, 3, 0), PEER]), &config), Ok(2));
        assert_eq!(config.writes.get(), 0);
    }

    #[test]
    fn phantom_functions_on_any_member_refuse() {
        let config = FakeConfig::new(&express(0x0000_0200));
        assert_eq!(
            audit(&vtd_group(&[(0, 3, 0), PEER]), &config),
            Err(GroupAuditRefusal::PhantomFunctionsEnabled)
        );
        // The target too: its phantom functions are requester IDs
        // the claim does not name.
        let mut functions = express(0);
        functions[0].device_control = 0x0000_0200;
        assert_eq!(
            audit(&vtd_group(&[(0, 3, 0), PEER]), &FakeConfig::new(&functions)),
            Err(GroupAuditRefusal::PhantomFunctionsEnabled)
        );
        // A one-member group is checked as well.
        assert_eq!(
            audit(&vtd_group(&[(0, 3, 0)]), &FakeConfig::new(&functions[..1])),
            Err(GroupAuditRefusal::PhantomFunctionsEnabled)
        );
        // A conventional member has no phantom functions, whatever
        // sits where a Device Control would be.
        let mut functions = clean();
        functions[1].device_control = 0x0000_0200;
        assert_eq!(audit(&vtd_group(&[(0, 3, 0), PEER]), &FakeConfig::new(&functions)), Ok(2));
    }

    #[test]
    fn phantom_state_is_what_the_boot_report_prints() {
        // The function the path report reads is the one the audit
        // reads: each answer matches that member's own registers.
        let mut functions = express(0x0000_0200);
        assert_eq!(
            phantom_state(&FakeConfig::new(&functions), SEGMENT, 0, 3, 0),
            Ok(PhantomFunctions::Disabled)
        );
        assert_eq!(
            phantom_state(&FakeConfig::new(&functions), SEGMENT, 0, 4, 0),
            Ok(PhantomFunctions::Enabled)
        );
        functions[0].express = None;
        assert_eq!(
            phantom_state(&FakeConfig::new(&functions), SEGMENT, 0, 3, 0),
            Ok(PhantomFunctions::Conventional)
        );
        functions[1].device_control = u32::MAX;
        assert_eq!(
            phantom_state(&FakeConfig::new(&functions), SEGMENT, 0, 4, 0),
            Err(AcsRefusal::Absent)
        );
        // A function that is not there is absent, not conventional.
        assert_eq!(
            phantom_state(&FakeConfig::new(&functions), SEGMENT, 0, 5, 0),
            Err(AcsRefusal::Absent)
        );
    }

    #[test]
    fn unreadable_device_control_refuses() {
        assert_eq!(
            audit(&vtd_group(&[(0, 3, 0), PEER]), &FakeConfig::new(&express(u32::MAX))),
            Err(GroupAuditRefusal::MemberAbsent)
        );
    }

    #[test]
    fn ivrs_groups_normalise_only_complete_specific_claims() {
        let ivrs = |kind, complete, members: &[u16]| {
            let mut list = [u16::MAX; MAX_IVRS_GROUP_DEVICES];
            list[..members.len()].copy_from_slice(members);
            IvrsIsolationGroup::for_test(
                IvrsClaim::for_test(SEGMENT, BASE, kind),
                list,
                members.len(),
                complete,
            )
        };
        let config = FakeConfig::new(&clean());
        let amd = units(FirmwareIommuBackend::AmdVi);
        let specific = FirmwareIsolationGroup::from_ivrs(&ivrs(IvrsClaimKind::Specific, true, &[0x0018, 0x0020]));
        assert_eq!(
            audit_group(&specific, FirmwareIommuBackend::AmdVi, TARGET, &amd, &config).map(|a| a.members()),
            Ok(2)
        );
        for group in [
            ivrs(IvrsClaimKind::All, false, &[]),
            ivrs(IvrsClaimKind::All, true, &[0x0018, 0x0020]),
            ivrs(IvrsClaimKind::Specific, false, &[0x0018, 0x0020]),
        ] {
            assert_eq!(
                audit_group(&FirmwareIsolationGroup::from_ivrs(&group), FirmwareIommuBackend::AmdVi, TARGET, &amd, &config).map(|a| a.members()),
                Err(GroupAuditRefusal::IncompleteClaim)
            );
        }
        // An AMD claim never satisfies a VT-d audit.
        assert_eq!(audit(&specific, &config), Err(GroupAuditRefusal::ClaimMismatch));
    }

    #[test]
    fn bus_master_state_reads_bit_two_of_a_present_function_only() {
        let mut function = FakeFunction::endpoint(SEGMENT, 0, 3, 0);
        for (command, state) in [
            (0x0004, BusMasterState::Enabled),
            (0x0007, BusMasterState::Enabled),
            (0x0003, BusMasterState::Disabled),
            (0xfffb, BusMasterState::Disabled),
            (0xffff, BusMasterState::Unreadable),
        ] {
            function.command = command;
            assert_eq!(bus_master_state(&FakeConfig::new(&[function]), SEGMENT, 0, 3, 0), state, "{command:#x}");
        }
        // Out-of-range addresses are refused even where a reader would answer.
        for (device, func) in [(32, 0), (3, 8)] {
            let mut odd = FakeFunction::endpoint(SEGMENT, 0, device, func);
            odd.command = 0x4;
            assert_eq!(bus_master_state(&FakeConfig::new(&[odd]), SEGMENT, 0, device, func), BusMasterState::Unreadable);
        }
        function.command = 0x4;
        function.id = 0x1234_ffff;
        assert_eq!(bus_master_state(&FakeConfig::new(&[function]), SEGMENT, 0, 3, 0), BusMasterState::Unreadable);
        function.id = 0xffff_8086;
        assert_eq!(bus_master_state(&FakeConfig::new(&[function]), SEGMENT, 0, 3, 0), BusMasterState::Enabled);
        let config = FakeConfig::new(&[function]);
        assert_eq!(bus_master_state(&config, SEGMENT, 0, 3, 0), BusMasterState::Enabled);
        assert_eq!(config.writes.get(), 0);
    }

    #[test]
    fn slot_functions_are_quiet_only_when_none_can_master() {
        let quiet = |functions: &[FakeFunction], first: u8, last: u8| {
            let config = FakeConfig::new(functions);
            let answer = slot_functions_quiet(&config, SEGMENT, first, last);
            assert_eq!(config.writes.get(), 0);
            answer
        };
        assert!(quiet(&[], 4, 4), "an empty bus has nothing to master");
        assert!(!quiet(&[], 5, 4), "a reversed range proves nothing");
        let mut zero = FakeFunction::endpoint(SEGMENT, 4, 0, 0);
        zero.command = 0x0003;
        zero.header |= 0x80 << 16;
        let mut one = FakeFunction::endpoint(SEGMENT, 4, 0, 1);
        one.command = 0x0000;
        assert!(quiet(&[zero, one], 4, 4));
        one.command = 0x0004;
        assert!(!quiet(&[zero, one], 4, 4), "any function mastering refuses");
        one.command = 0xffff;
        assert!(!quiet(&[zero, one], 4, 4), "an unreadable command refuses");
        one.command = 0;
        one.id = 0x1234_ffff;
        assert!(!quiet(&[zero, one], 4, 4), "a malformed ID refuses");
        one.id = zero.id;
        // Functions past 0 are read only on a multi-function device.
        let mut single = zero;
        single.header &= !(0x80 << 16);
        let mut hidden = one;
        hidden.command = 0x0004;
        assert!(quiet(&[single, hidden], 4, 4));
        // Every device and every bus of the range is below the slot: a
        // card may carry a bridge or a switch.
        let mut other = FakeFunction::endpoint(SEGMENT, 4, 1, 0);
        other.command = 0x0004;
        assert!(!quiet(&[zero, other], 4, 4));
        let mut deeper = FakeFunction::endpoint(SEGMENT, 6, 3, 0);
        deeper.command = 0x0004;
        assert!(!quiet(&[zero, deeper], 4, 6));
        assert!(quiet(&[zero, deeper], 4, 5), "a bus past the range is not below the slot");
        deeper.command = 0;
        assert!(quiet(&[zero, deeper], 4, 6));
    }

    fn quiet_of(function: FakeFunction) -> QuiesceState {
        let config = FakeConfig::new(&[function]);
        let state = quiesce_state(&config, SEGMENT, 0, 3, 0);
        assert_eq!(config.writes.get(), 0);
        state
    }

    #[test]
    fn quiesce_state_needs_no_mastering_no_interrupts_and_nothing_pending() {
        use QuiesceState::{BusMasterEnabled, InterruptsUnmasked, Quiesced, TransactionsPending, Unreadable};
        // Conventional: Bus Master Enable and the interrupt sources decide.
        let mut function = FakeFunction::endpoint(SEGMENT, 0, 3, 0);
        for (command, state) in [
            (0x0400, Quiesced),
            (0x0403, Quiesced),
            (0x0404, BusMasterEnabled),
            (0x0000, InterruptsUnmasked),
            (0x0004, BusMasterEnabled),
            (0xffff, Unreadable),
        ] {
            function.command = command;
            assert_eq!(quiet_of(function), state, "{command:#x}");
        }
        // PCI Express: Transactions Pending (Device Status bit 5, the
        // high half of the dword at capability + 0x08) must be clear.
        let mut express = FakeFunction::endpoint(SEGMENT, 0, 3, 0);
        express.express = Some((0, None));
        express.command = 0x400;
        for (control_status, state) in [
            (0x0000_0000, Quiesced),
            (0x0020_0000, TransactionsPending),
            (0x0027_2810, TransactionsPending),
            // Other status and control bits do not matter.
            (0x00df_ffff, Quiesced),
            (0x0000_0020, Quiesced),
            (0xffff_ffff, Unreadable),
        ] {
            express.device_control = control_status;
            assert_eq!(quiet_of(express), state, "{control_status:#x}");
        }
        express.device_control = 0x0020_0000;
        express.command = 0x404;
        assert_eq!(quiet_of(express), BusMasterEnabled);
        express.device_control = 0;
        express.command = 0x400;
        express.overrides = &[(0x40, 0x05 | (0x50 << 8) | (0x0001 << 16))];
        assert_eq!(quiet_of(express), InterruptsUnmasked);
        // A capability list that cannot be walked proves nothing, also
        // when it breaks only after the PCI Express capability.
        express.overrides = &[(0x34, 0x3c)];
        assert_eq!(quiet_of(express), Unreadable);
        express.overrides = &[(0x50, 0x10 | (0x62 << 8) | (0x2 << 16))];
        assert_eq!(quiet_of(express), Unreadable);
        // The PCI Express capability must leave room for Device Status
        // inside the first 256 bytes.
        express.overrides = &[(0x40, 0x05 | (0xf8 << 8)), (0xf8, 0x10 | (0x2 << 16))];
        assert_eq!(quiet_of(express), Unreadable);
        express.overrides = &[(0x40, 0x05 | (0xf4 << 8)), (0xf4, 0x10 | (0x2 << 16)), (0xfc, 0x0020_0000)];
        assert_eq!(quiet_of(express), TransactionsPending);
        // Bus Master Enable set again at any later read proves nothing.
        for change_at in 1..=6 {
            function.command = 0x400;
            function.command_after_first = Some(0x404);
            function.command_change_at = change_at;
            assert_ne!(quiet_of(function), Quiesced, "{change_at}");
            express.overrides = &[];
            express.command_after_first = Some(0x404);
            express.command_change_at = change_at;
            assert_ne!(quiet_of(express), Quiesced, "express {change_at}");
        }
        function.command_change_at = 7;
        assert_eq!(quiet_of(function), Quiesced);
        express.command_change_at = 7;
        assert_eq!(quiet_of(express), Quiesced);
        // Absent or out-of-range functions prove nothing.
        function.command_after_first = None;
        function.id = 0x1234_ffff;
        assert_eq!(quiet_of(function), Unreadable);
        for (device, func) in [(32, 0), (3, 8)] {
            let mut odd = FakeFunction::endpoint(SEGMENT, 0, device, func);
            odd.command = 0x400;
            assert_eq!(quiesce_state(&FakeConfig::new(&[odd]), SEGMENT, 0, device, func), Unreadable);
        }
    }

    fn mask_of(function: FakeFunction) -> InterruptMaskState {
        let config = FakeConfig::new(&[function]);
        let state = interrupt_mask_state(&config, SEGMENT, 0, 3, 0);
        assert_eq!(config.writes.get(), 0);
        state
    }

    /// A conventional function whose capability list is built by hand:
    /// status advertises a list starting at `first`.
    fn with_caps(command: u32, overrides: &'static [(u16, u32)]) -> FakeFunction {
        let mut function = FakeFunction::endpoint(SEGMENT, 0, 3, 0);
        function.command = command;
        function.overrides = overrides;
        function
    }

    #[test]
    fn interrupt_mask_state_needs_intx_off_and_every_msi_source_off() {
        use InterruptMaskState::{Masked, Unmasked, Unreadable};
        let mut function = FakeFunction::endpoint(SEGMENT, 0, 3, 0);
        for (command, state) in [(0x0400, Masked), (0x0406, Masked), (0x0000, Unmasked), (0x0006, Unmasked), (0xffff, Unreadable)] {
            function.command = command;
            assert_eq!(mask_of(function), state, "{command:#x}");
        }
        // The default PCI Express fake has MSI at 0x40 with MSI Enable clear.
        let mut express = FakeFunction::endpoint(SEGMENT, 0, 3, 0);
        express.express = Some((0, None));
        express.command = 0x400;
        assert_eq!(mask_of(express), Masked);
        express.overrides = &[(0x40, 0x05 | (0x50 << 8) | (0x0001 << 16))];
        assert_eq!(mask_of(express), Unmasked);
        express.command = 0;
        express.overrides = &[];
        assert_eq!(mask_of(express), Unmasked);

        // MSI-X: enabled and not function-masked is the only open state.
        for (overrides, state) in [
            (&[(0x04, 0x10 << 16), (0x34, 0x60), (0x60, 0x11 | (0x8000 << 16))][..], Unmasked),
            (&[(0x04, 0x10 << 16), (0x34, 0x60), (0x60, 0x11 | (0xc000 << 16))][..], Masked),
            (&[(0x04, 0x10 << 16), (0x34, 0x60), (0x60, 0x11 | (0x4000 << 16))][..], Masked),
            (&[(0x04, 0x10 << 16), (0x34, 0x60), (0x60, 0x11 | (0x7fff << 16))][..], Masked),
            // A second capability is reached through the first's pointer.
            (&[(0x04, 0x10 << 16), (0x34, 0x60), (0x60, 0x05 | (0x70 << 8)), (0x70, 0x11 | (0x8000 << 16))][..], Unmasked),
            (&[(0x04, 0x10 << 16), (0x34, 0x60), (0x60, 0x05 | (0x70 << 8)), (0x70, 0x05 | (0x0001 << 16))][..], Unmasked),
            (&[(0x04, 0x10 << 16), (0x34, 0x60), (0x60, 0x09 | (0x70 << 8) | (0x8001 << 16)), (0x70, 0x11)][..], Masked),
            // Without the status bit the list is not walked.
            (&[(0x34, 0x60), (0x60, 0x11 | (0x8000 << 16))][..], Masked),
            // A list that cannot be walked proves nothing.
            (&[(0x04, 0x10 << 16), (0x34, 0x3c)][..], Unreadable),
            (&[(0x04, 0x10 << 16), (0x34, 0x62)][..], Unreadable),
            (&[(0x04, 0x10 << 16), (0x34, 0x60), (0x60, 0x05 | (0x60 << 8))][..], Unreadable),
            (&[(0x04, 0x10 << 16), (0x34, 0x60), (0x60, 0xffff_ffff)][..], Unreadable),
        ] {
            assert_eq!(mask_of(with_caps(0x400, overrides)), state, "{overrides:x?}");
        }
        // A chain of 48 capabilities is walked; a 49th is a loop.
        static CHAIN_48: [(u16, u32); 50] = {
            let mut list = [(0x04, 0x10 << 16); 50];
            list[1] = (0x34, 0x40);
            let mut index = 0;
            while index < 48 {
                let at = 0x40 + 4 * index as u16;
                let next = if index == 47 { 0 } else { at + 4 };
                list[2 + index] = (at, 0x09 | ((next as u32) << 8));
                index += 1;
            }
            list
        };
        assert_eq!(mask_of(with_caps(0x400, &CHAIN_48)), Masked);
        static CHAIN_49: [(u16, u32); 50] = {
            let mut list = CHAIN_48;
            list[49] = (0xfc, 0x09 | (0x40 << 8));
            list
        };
        assert_eq!(mask_of(with_caps(0x400, &CHAIN_49)), Unreadable);

        // A command word that changes during the walk proves nothing.
        function.command = 0x400;
        function.command_after_first = Some(0x000);
        assert_eq!(mask_of(function), Unreadable);
        function.command_after_first = Some(0x404);
        assert_eq!(mask_of(function), Unreadable);
        function.command_after_first = None;
        function.id = 0x1234_ffff;
        assert_eq!(mask_of(function), Unreadable);
        for (device, func) in [(32, 0), (3, 8)] {
            let mut odd = FakeFunction::endpoint(SEGMENT, 0, device, func);
            odd.command = 0x400;
            assert_eq!(
                interrupt_mask_state(&FakeConfig::new(&[odd]), SEGMENT, 0, device, func),
                Unreadable,
            );
        }
    }

    /// The root port at 0:1c.0 above bus 3, with a slot.
    const fn slot_port(occupied: bool) -> FakeFunction {
        FakeFunction::root_port_with_slot(0, 0, 0x1c, 0, 3, occupied)
    }

    const REMOVED: PciLocation = PciLocation { segment: 0, bus: 3, device: 0, function: 0 };
    const GRANT: NativeHotplugGrant = NativeHotplugGrant::host_test_fixture();

    /// `slot_port(false)` with one dword of its port replaced.
    fn empty_slot_with(offset: u16, value: u32) -> FakeFunction {
        let mut port = slot_port(false);
        let mut overrides = port.overrides.to_vec();
        match overrides.iter_mut().find(|(at, _)| *at == offset) {
            Some(entry) => entry.1 = value,
            None => overrides.push((offset, value)),
        }
        port.overrides = Box::leak(overrides.into_boxed_slice());
        port
    }

    #[test]
    fn a_card_is_removed_only_when_every_function_is() {
        assert!(card_removed(&FakeConfig::new(&[slot_port(false)]), 0, 3, Some(&GRANT)));
        // Function 1 still answers: not removed, though function 0 is gone.
        let left = FakeConfig::new(&[slot_port(false), FakeFunction::endpoint(0, 3, 0, 1)]);
        assert_eq!(function_removal(&left, REMOVED, Some(&GRANT)), FunctionRemoval::Removed);
        assert!(!card_removed(&left, 0, 3, Some(&GRANT)));
        assert!(!card_removed(&FakeConfig::new(&[slot_port(false)]), 0, 3, None));
        assert!(!card_removed(&FakeConfig::new(&[slot_port(true)]), 0, 3, Some(&GRANT)));
    }

    #[test]
    fn an_empty_looking_slot_alone_never_proves_removal() {
        // The trusted case first: everything agrees, with the grant.
        let trusted = FakeConfig::new(&[slot_port(false)]);
        assert_eq!(function_removal(&trusted, REMOVED, Some(&GRANT)), FunctionRemoval::Removed);
        assert_eq!(trusted.ports_opened.get(), 2);
        assert_eq!(trusted.writes.get(), 0);
        // Without native hot-plug control the presence bit may be a
        // hot-plug model's, as QEMU q35's ACPI hot-plug shows: fail closed.
        let ungranted = FakeConfig::new(&[slot_port(false)]);
        assert_eq!(function_removal(&ungranted, REMOVED, None), FunctionRemoval::Unprovable);
        assert_eq!(ungranted.writes.get(), 0);
        // A grant for another host bridge does not cover the port, which
        // is on bus 0 of segment 0.
        for (segment, first, last) in [(1, 0, 255), (0, 1, 255), (0, 0x80, 0xff)] {
            let elsewhere = NativeHotplugGrant::host_test_covering(segment, first, last);
            let config = FakeConfig::new(&[slot_port(false)]);
            assert_eq!(
                function_removal(&config, REMOVED, Some(&elsewhere)),
                FunctionRemoval::Unprovable,
                "{segment} {first}-{last}",
            );
        }
        let exact = NativeHotplugGrant::host_test_covering(0, 0, 0);
        assert_eq!(function_removal(&FakeConfig::new(&[slot_port(false)]), REMOVED, Some(&exact)), FunctionRemoval::Removed);
        for (offset, value, why) in [
            // Not hot-plug capable: a fixed slot's card cannot leave.
            (0x64, 0, "no Hot-Plug Capable"),
            // The port does not report its link: nothing corroborates.
            (0x5c, 0, "no DLLLA reporting"),
            // The link is up below an "empty" slot: the two disagree.
            (0x60, 0x2000 << 16, "link active"),
            // A register that reads all ones is not evidence.
            (0x5c, u32::MAX, "Link Capabilities unreadable"),
            (0x60, u32::MAX, "Link Status unreadable"),
            (0x64, u32::MAX, "Slot Capabilities unreadable"),
        ] {
            let config = FakeConfig::new(&[empty_slot_with(offset, value)]);
            assert_eq!(function_removal(&config, REMOVED, Some(&GRANT)), FunctionRemoval::Unprovable, "{why}");
            assert_eq!(config.writes.get(), 0, "{why}");
        }
        // Other bits around the ones read change nothing.
        let noisy = FakeConfig::new(&[empty_slot_with(0x60, !(0x2000u32 << 16) & !0xffff)]);
        assert_eq!(function_removal(&noisy, REMOVED, Some(&GRANT)), FunctionRemoval::Removed);
        let hpc_only = FakeConfig::new(&[empty_slot_with(0x64, 0x40)]);
        assert_eq!(function_removal(&hpc_only, REMOVED, Some(&GRANT)), FunctionRemoval::Removed);
        // An occupied slot is still reported as such, granted or not.
        let occupied = FakeConfig::new(&[slot_port(true)]);
        assert_eq!(function_removal(&occupied, REMOVED, None), FunctionRemoval::SlotOccupied);
    }

    /// Serves the port's link status as down on the first port read and
    /// up on the second: a card that trains during the check.
    struct Training {
        inner: FakeConfig,
        up: FakeConfig,
        opened: core::cell::Cell<u32>,
    }

    impl PciConfigRead for Training {
        type Port = <FakeConfig as PciConfigRead>::Port;

        fn read_u32(&self, segment: u16, bus: u8, device: u8, function: u8, offset: u8) -> u32 {
            self.inner.read_u32(segment, bus, device, function, offset)
        }

        fn with_port<R>(
            &self,
            segment: u16,
            bus: u8,
            device: u8,
            function: u8,
            check: impl FnOnce(&Self::Port) -> R,
        ) -> Option<R> {
            let opened = self.opened.get();
            self.opened.set(opened + 1);
            let source = if opened == 0 { &self.inner } else { &self.up };
            source.with_port(segment, bus, device, function, check)
        }
    }

    #[test]
    fn a_port_that_changes_during_the_check_proves_nothing() {
        let unreachable = {
            let mut config = FakeConfig::new(&[slot_port(false)]);
            config.extended = false;
            config
        };
        let laters = [
            FakeConfig::new(&[empty_slot_with(0x60, 0x2000 << 16)]),
            FakeConfig::new(&[slot_port(true)]),
            FakeConfig::new(&[empty_slot_with(0x64, 0)]),
            // The second read fails: the port is gone (all ones), or its
            // extended space cannot be mapped.
            FakeConfig::new(&[]),
            unreachable,
        ];
        for later in laters {
            let training = Training {
                inner: FakeConfig::new(&[slot_port(false)]),
                up: later,
                opened: core::cell::Cell::new(0),
            };
            assert_eq!(function_removal(&training, REMOVED, Some(&GRANT)), FunctionRemoval::Unprovable);
            assert_eq!(training.opened.get(), 2);
        }
        // The same port twice is removal, so the cases above fail only on
        // the second read.
        let steady = Training {
            inner: FakeConfig::new(&[slot_port(false)]),
            up: FakeConfig::new(&[slot_port(false)]),
            opened: core::cell::Cell::new(0),
        };
        assert_eq!(function_removal(&steady, REMOVED, Some(&GRANT)), FunctionRemoval::Removed);
    }

    #[test]
    fn a_function_is_removed_only_when_the_slot_above_it_reports_no_card() {
        let config = FakeConfig::new(&[slot_port(false)]);
        assert_eq!(function_removal(&config, REMOVED, Some(&GRANT)), FunctionRemoval::Removed);
        assert_eq!(config.writes.get(), 0);

        let occupied = FakeConfig::new(&[slot_port(true)]);
        assert_eq!(function_removal(&occupied, REMOVED, Some(&GRANT)), FunctionRemoval::SlotOccupied);

        let answering = FakeConfig::new(&[slot_port(false), FakeFunction::endpoint(0, 3, 0, 0)]);
        assert_eq!(function_removal(&answering, REMOVED, Some(&GRANT)), FunctionRemoval::FunctionAnswers);
    }

    #[test]
    fn without_a_slot_or_a_readable_port_nothing_proves_removal() {
        // Root bus: no bridge forwards bus 0.
        let root = FakeConfig::new(&[slot_port(false)]);
        let on_root = PciLocation { segment: 0, bus: 0, device: 5, function: 0 };
        assert_eq!(function_removal(&root, on_root, Some(&GRANT)), FunctionRemoval::NoSlotAbove);

        // A port with no slot implemented.
        let no_slot = FakeConfig::new(&[FakeFunction::bridge(0, 0, 0x1c, 0, 3, 3, Some((4, None)))]);
        assert_eq!(function_removal(&no_slot, REMOVED, Some(&GRANT)), FunctionRemoval::NoSlotAbove);

        // A port whose empty slot leads to bus 2, with bus 3 further
        // down, is not the port directly above bus 3.
        let mut upstream = FakeFunction::root_port_with_slot(0, 0, 0x1c, 0, 2, false);
        upstream.bridge_buses = (3 << 16) | (2 << 8);
        let deeper = FakeConfig::new(&[upstream]);
        assert_eq!(function_removal(&deeper, REMOVED, Some(&GRANT)), FunctionRemoval::NoSlotAbove);

        // Extended configuration unreachable.
        let mut unreachable = FakeConfig::new(&[slot_port(false)]);
        unreachable.extended = false;
        assert_eq!(function_removal(&unreachable, REMOVED, Some(&GRANT)), FunctionRemoval::Unprovable);

        // Two ports claim the same secondary bus.
        let mut twin = slot_port(false);
        twin.device = 0x1d;
        let ambiguous = FakeConfig::new(&[slot_port(false), twin]);
        assert_eq!(function_removal(&ambiguous, REMOVED, Some(&GRANT)), FunctionRemoval::Unprovable);

        // An address outside the bus.
        let outside = PciLocation { segment: 0, bus: 3, device: 32, function: 0 };
        assert_eq!(function_removal(&root, outside, Some(&GRANT)), FunctionRemoval::Unprovable);

        // A CardBus bridge has no PCI Express slot, whatever it serves.
        let mut cardbus = slot_port(false);
        cardbus.header = 2 << 16;
        assert_eq!(function_removal(&FakeConfig::new(&[cardbus]), REMOVED, Some(&GRANT)), FunctionRemoval::NoSlotAbove);
    }

    /// Serves all ones for the first `absent_reads` identity reads of
    /// `REMOVED`, then the function: one that arrives during the check.
    struct Arriving {
        inner: FakeConfig,
        absent_reads: u32,
        id_reads: core::cell::Cell<u32>,
    }

    impl PciConfigRead for Arriving {
        type Port = <FakeConfig as PciConfigRead>::Port;

        fn read_u32(&self, segment: u16, bus: u8, device: u8, function: u8, offset: u8) -> u32 {
            let target = PciLocation { segment, bus, device, function } == REMOVED;
            if target && offset == 0 {
                let reads = self.id_reads.get();
                self.id_reads.set(reads + 1);
                if reads < self.absent_reads {
                    return u32::MAX;
                }
            }
            self.inner.read_u32(segment, bus, device, function, offset)
        }

        fn with_port<R>(
            &self,
            segment: u16,
            bus: u8,
            device: u8,
            function: u8,
            check: impl FnOnce(&Self::Port) -> R,
        ) -> Option<R> {
            self.inner.with_port(segment, bus, device, function, check)
        }
    }

    #[test]
    fn partial_absence_id_is_not_removal_evidence() {
        // A vendor-id sentinel can make enumeration skip the function,
        // but a mixed ID dword does not establish a full absence read.
        let mut partial = FakeFunction::endpoint(0, 3, 0, 0);
        partial.id = 0x1234_ffff;
        let config = FakeConfig::new(&[slot_port(false), partial]);
        assert_eq!(function_removal(&config, REMOVED, Some(&GRANT)), FunctionRemoval::Unprovable);
        assert_eq!(config.ports_opened.get(), 0);
        assert_eq!(config.writes.get(), 0);

        // The initial observation and the bridge scan see all ones.
        // The final read after the empty-slot observation sees a mixed
        // dword. The final gate must reject it independently.
        let changing = Arriving {
            inner: FakeConfig::new(&[slot_port(false), partial]),
            absent_reads: 2,
            id_reads: core::cell::Cell::new(0),
        };
        assert_eq!(function_removal(&changing, REMOVED, Some(&GRANT)), FunctionRemoval::Unprovable);
        assert_eq!(changing.id_reads.get(), 3);
        assert_eq!(changing.inner.ports_opened.get(), 1);
        assert_eq!(changing.inner.writes.get(), 0);
    }

    #[test]
    fn a_function_that_answers_on_either_read_is_not_removed() {
        // Answering at once, with no slot above: the answer decides.
        let on_root = FakeConfig::new(&[FakeFunction::endpoint(0, 0, 5, 0)]);
        let location = PciLocation { segment: 0, bus: 0, device: 5, function: 0 };
        assert_eq!(function_removal(&on_root, location, Some(&GRANT)), FunctionRemoval::FunctionAnswers);

        // Arriving after the first read, behind an empty slot.
        let arriving = Arriving {
            inner: FakeConfig::new(&[slot_port(false), FakeFunction::endpoint(0, 3, 0, 0)]),
            absent_reads: 1,
            id_reads: core::cell::Cell::new(0),
        };
        assert_eq!(function_removal(&arriving, REMOVED, Some(&GRANT)), FunctionRemoval::FunctionAnswers);
    }

    fn location(bus: u8, device: u8, function: u8) -> PciLocation {
        PciLocation { segment: SEGMENT, bus, device, function }
    }

    #[test]
    fn boot_group_audit_runs_once_per_complete_group_from_its_first_member() {
        use super::{audit_led_group, FirmwareGroupRef};
        let config = FakeConfig::new(&clean());
        let group = dmar(&[(0, 3, 0), PEER], DmarClaimKind::Endpoint, true);
        let led = audit_led_group(&config, FirmwareGroupRef::Dmar(&group), location(0, 3, 0))
            .expect("the first member leads");
        assert_eq!((led.segment, led.register_base, led.members, led.refusal), (SEGMENT, BASE, 2, None));
        assert_eq!(led.lead, location(0, 3, 0));
        // The peer does not lead, so the walk does not audit twice.
        assert_eq!(audit_led_group(&config, FirmwareGroupRef::Dmar(&group), location(0, 4, 0)), None);
        // A function of another segment never leads.
        let foreign = PciLocation { segment: SEGMENT + 1, ..location(0, 3, 0) };
        assert_eq!(audit_led_group(&config, FirmwareGroupRef::Dmar(&group), foreign), None);
        assert_eq!(config.writes.get(), 0);
    }

    #[test]
    fn boot_group_audit_skips_every_incomplete_claim() {
        use super::{audit_led_group, FirmwareGroupRef};
        let config = FakeConfig::new(&clean());
        for group in [
            dmar(&[(0, 3, 0), PEER], DmarClaimKind::Endpoint, false),
            dmar(&[(0, 3, 0), PEER], DmarClaimKind::IncludeAll, true),
            dmar(&[], DmarClaimKind::Endpoint, true),
        ] {
            assert_eq!(audit_led_group(&config, FirmwareGroupRef::Dmar(&group), location(0, 3, 0)), None);
        }
        let mut list = [u16::MAX; MAX_IVRS_GROUP_DEVICES];
        list[..2].copy_from_slice(&[3 << 3, 4 << 3]);
        let ivrs = |kind, complete| {
            IvrsIsolationGroup::for_test(IvrsClaim::for_test(SEGMENT, BASE, kind), list, 2, complete)
        };
        let incomplete = ivrs(IvrsClaimKind::Specific, false);
        assert_eq!(audit_led_group(&config, FirmwareGroupRef::Ivrs(&incomplete), location(0, 3, 0)), None);
        let complete = ivrs(IvrsClaimKind::Specific, true);
        let led = audit_led_group(&config, FirmwareGroupRef::Ivrs(&complete), location(0, 3, 0)).unwrap();
        assert_eq!((led.members, led.refusal), (2, None));
    }

    #[test]
    fn boot_group_audit_names_the_hardware_refusal_and_ignores_the_unit() {
        use super::{audit_led_group, FirmwareGroupRef};
        // A peer that masters the bus: the boot audit refuses exactly as
        // the binding gate's hardware half would.
        let mut functions = clean();
        functions[1].command = 0x0004;
        let config = FakeConfig::new(&functions);
        let group = dmar(&[(0, 3, 0), PEER], DmarClaimKind::Endpoint, true);
        let led = audit_led_group(&config, FirmwareGroupRef::Dmar(&group), location(0, 3, 0)).unwrap();
        assert_eq!(led.refusal, Some("member_can_master"));
        // A member missing from the bus.
        let config = FakeConfig::new(&clean()[..1]);
        let led = audit_led_group(&config, FirmwareGroupRef::Dmar(&group), location(0, 3, 0)).unwrap();
        assert_eq!(led.refusal, Some("member_absent"));
        // The same clean hardware passes the boot audit yet still fails
        // the binding gate, which needs a current OS-enabled unit.
        let config = FakeConfig::new(&clean());
        assert_eq!(audit_led_group(&config, FirmwareGroupRef::Dmar(&group), location(0, 3, 0)).unwrap().refusal, None);
        let stale = OsEnabledUnits::test_fixture(FirmwareIommuBackend::IntelVtd, 1, 1, &[(SEGMENT, BASE)], true);
        assert_eq!(
            audit_group(&FirmwareIsolationGroup::from_dmar(&group), FirmwareIommuBackend::IntelVtd, TARGET, &stale, &config)
                .map(|a| a.members()),
            Err(GroupAuditRefusal::UnitNotOsEnabled)
        );
        assert_eq!(config.writes.get(), 0);
    }

    #[test]
    fn readiness_tally_counts_each_function_once_and_stays_consistent() {
        use super::{GroupReadiness, ReadinessTally};
        let mut quiet = FakeFunction::endpoint(SEGMENT, 0, 3, 0);
        quiet.command = 0x0400;
        let mut mastering = FakeFunction::endpoint(SEGMENT, 0, 4, 0);
        mastering.command = 0x0406;
        let mut unmasked = FakeFunction::endpoint(SEGMENT, 0, 5, 0);
        unmasked.command = 0x0000;
        let mut pending = FakeFunction::endpoint(SEGMENT, 0, 6, 0);
        pending.express = Some((0, None));
        pending.command = 0x0400;
        pending.device_control = 0x0020_0200;
        let config = FakeConfig::new(&[quiet, mastering, unmasked, pending]);
        let mut tally = ReadinessTally::default();
        for device in 3..=7 {
            tally.record_function(&config, location(0, device, 0));
        }
        assert_eq!(
            (tally.functions, tally.quiesced, tally.bus_master, tally.interrupts_unmasked, tally.pending, tally.unreadable),
            (5, 1, 1, 1, 1, 1)
        );
        // The pending function also has Phantom Functions enabled; the
        // absent one cannot be read for aliases at all.
        assert_eq!((tally.phantom, tally.aliases_unreadable), (1, 1));
        assert!(tally.consistent());
        let group = |refusal| GroupReadiness { segment: SEGMENT, register_base: BASE, lead: location(0, 3, 0), members: 2, refusal };
        tally.record_group(&group(None));
        tally.record_group(&group(Some("behind_bridge")));
        assert_eq!((tally.groups_complete, tally.groups_isolating, tally.groups_refused), (2, 1, 1));
        assert!(tally.consistent());
        let mut broken = tally;
        broken.quiesced += 1;
        assert!(!broken.consistent());
        let mut broken = tally;
        broken.groups_isolating += 1;
        assert!(!broken.consistent());
        assert_eq!(config.writes.get(), 0);
    }
}
