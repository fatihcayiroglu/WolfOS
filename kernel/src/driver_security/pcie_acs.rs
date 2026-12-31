//! PCIe capability walk and ACS path policy (ADR-0126).
//!
//! The group audit (ADR-0120) refuses every device behind a bridge
//! because nothing proved that a PCIe switch keeps peer-to-peer
//! traffic away from the IOMMU. This module is the pure part of that
//! proof: it reads one function's configuration space through
//! [`ExtConfigRead`] (4 KiB, read-only) and decides whether a chain
//! of ports from a root port down to an endpoint isolates the
//! endpoint, or names why not. It writes nothing, enables nothing
//! and has no production caller yet; the extended configuration
//! space reader (ECAM, from the ACPI MCFG table) does not exist, so
//! the audit still refuses everything behind a bridge.
//!
//! Register layout (offsets, IDs, field positions and ACS bits) is
//! taken from the PCI register definitions saved under
//! `refs/pci_regs.h` with its SHA-256 sum; no code is copied.
//!
//! Policy (ours, conservative):
//! - Every hop must be a PCI Express function with a well-formed
//!   capability list (bounded walk, dword-aligned pointers, no loop).
//! - A root port or a switch downstream port must expose an ACS
//!   extended capability with Source Validation, P2P Request
//!   Redirect, P2P Completion Redirect and Upstream Forwarding both
//!   supported and enabled. Missing any one refuses.
//! - A switch upstream port is a pass-through: isolation between
//!   its downstream ports is the downstream ports' ACS.
//! - A PCIe-to-PCI/PCI-X bridge, or a PCI/PCI-X-to-PCIe bridge,
//!   refuses: devices behind it can be seen with the bridge's
//!   requester ID, an alias no single-device claim names.
//! - Any other role as a hop (an endpoint, an event collector, a
//!   legacy endpoint) is a malformed path and refuses.
//! - A group member with Phantom Functions Enable set in Device
//!   Control refuses (ADR-0133): its requests can carry function
//!   numbers no claim names. Conventional functions have none.

/// One function's configuration space: 4096 bytes addressed as
/// aligned dwords. Absent or unreachable reads return all ones,
/// which every check treats as a refusal. No write method exists.
pub(crate) trait ExtConfigRead {
    fn read_u32(&self, offset: u16) -> u32;
}

const CFG_SPACE_SIZE: u16 = 256;
const CFG_SPACE_EXP_SIZE: u16 = 4096;
const STATUS_COMMAND: u16 = 0x04;
const STATUS_CAP_LIST: u32 = 0x10 << 16;
const CAPABILITY_LIST: u16 = 0x34;
const CAP_ID_EXP: u8 = 0x10;
const EXP_FLAGS_TYPE_SHIFT: u32 = 4;
const EXT_CAP_ID_ACS: u16 = 0x0d;
/// Device Control (low half) and Device Status (high half), from
/// the start of the PCI Express capability.
const EXP_DEVCTL: u16 = 0x08;
const EXP_DEVCTL_PHANTOM: u32 = 0x0200;
/// Device Status' Transactions Pending (`PCI_EXP_DEVSTA_TRPND` 0x0020
/// at `PCI_EXP_DEVSTA` 0x0a), as the high half of the Device Control dword.
const EXP_DEVSTA_TRPND: u32 = 0x0020 << 16;
const ACS_CAP: u16 = 0x04;

/// Legacy list: at most 48 entries fit between 0x40 and 0x100.
const MAX_LEGACY_CAPS: usize = 48;
/// Extended list: at most one 4-byte header per dword from 0x100,
/// so a longer walk can only be a loop.
const MAX_EXT_CAPS: usize = ((CFG_SPACE_EXP_SIZE - CFG_SPACE_SIZE) / 4) as usize;

pub(super) const ACS_SV: u16 = 0x0001;
#[cfg(test)]
pub(super) const ACS_TB: u16 = 0x0002;
pub(super) const ACS_RR: u16 = 0x0004;
pub(super) const ACS_CR: u16 = 0x0008;
pub(super) const ACS_UF: u16 = 0x0010;
#[cfg(test)]
pub(super) const ACS_EC: u16 = 0x0020;
#[cfg(test)]
pub(super) const ACS_DT: u16 = 0x0040;

/// Controls a port above an isolated endpoint must have enabled.
pub(crate) const ACS_REQUIRED: u16 = ACS_SV | ACS_RR | ACS_CR | ACS_UF;

/// The PCI Express Capabilities register's Device/Port Type field.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PcieRole {
    Endpoint,
    LegacyEndpoint,
    RootPort,
    UpstreamPort,
    DownstreamPort,
    PcieToPciBridge,
    PciToPcieBridge,
    RootComplexEndpoint,
    RootComplexEventCollector,
    Reserved(u8),
}

impl PcieRole {
    fn from_type(value: u8) -> Self {
        match value {
            0x0 => Self::Endpoint,
            0x1 => Self::LegacyEndpoint,
            0x4 => Self::RootPort,
            0x5 => Self::UpstreamPort,
            0x6 => Self::DownstreamPort,
            0x7 => Self::PcieToPciBridge,
            0x8 => Self::PciToPcieBridge,
            0x9 => Self::RootComplexEndpoint,
            0xa => Self::RootComplexEventCollector,
            other => Self::Reserved(other),
        }
    }
}

/// Why a hop or a path refused. Each check has its own variant so
/// tests can show it fires on its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AcsRefusal {
    /// All ones at the header: absent or unreachable.
    Absent,
    /// No capability list, or no PCI Express capability on it.
    NotPcie,
    /// A pointer out of range, misaligned, or a list that does not end.
    MalformedCapabilityList,
    /// The port has no ACS extended capability.
    NoAcs,
    /// The ACS capability lacks or has not enabled these controls.
    AcsControlsMissing { missing: u16 },
    /// A bridge whose requester ID aliases the devices behind it.
    RequesterIdAlias,
    /// A function that cannot be a hop between root and endpoint.
    UnexpectedRole(PcieRole),
}

/// Find the PCI Express capability and return the function's role.
pub(crate) fn pcie_role<C: ExtConfigRead>(cfg: &C) -> Result<PcieRole, AcsRefusal> {
    express_capability(cfg).map(|(_, role)| role)
}

/// Offset of the PCI Express capability and the function's role.
fn express_capability<C: ExtConfigRead>(cfg: &C) -> Result<(u16, PcieRole), AcsRefusal> {
    if cfg.read_u32(0) == u32::MAX {
        return Err(AcsRefusal::Absent);
    }
    if cfg.read_u32(STATUS_COMMAND) & STATUS_CAP_LIST == 0 {
        return Err(AcsRefusal::NotPcie);
    }
    let mut pointer = (cfg.read_u32(CAPABILITY_LIST) & 0xff) as u16;
    for _ in 0..MAX_LEGACY_CAPS {
        if pointer == 0 {
            return Err(AcsRefusal::NotPcie);
        }
        // The pointer is one byte, so it cannot leave the 256-byte
        // header space; it must clear the standard header and be
        // dword-aligned.
        if pointer < 0x40 || pointer & 0x3 != 0 {
            return Err(AcsRefusal::MalformedCapabilityList);
        }
        let header = cfg.read_u32(pointer);
        if header as u8 == CAP_ID_EXP {
            let kind = ((header >> 16 >> EXP_FLAGS_TYPE_SHIFT) & 0xf) as u8;
            return Ok((pointer, PcieRole::from_type(kind)));
        }
        pointer = ((header >> 8) & 0xff) as u16;
    }
    Err(AcsRefusal::MalformedCapabilityList)
}

/// `PCI_EXP_FLAGS_SLOT` (0x0100) of the PCI Express Capabilities
/// register, which is the high half of the capability's first dword.
const EXP_FLAGS_SLOT: u32 = 0x0100 << 16;
/// Slot Control (`PCI_EXP_SLTCTL` 0x18, low half) and Slot Status
/// (`PCI_EXP_SLTSTA` 0x1a, high half) share one dword.
const EXP_SLTCTL: u16 = 0x18;
/// Slot Status' Presence Detect State (`PCI_EXP_SLTSTA_PDS` 0x0040).
const EXP_SLTSTA_PDS: u32 = 0x0040 << 16;

/// What a port's slot reports about the card below it (ADR-0196).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SlotPresence {
    /// Not a downstream-facing port, or one without a slot: the port
    /// says nothing about presence.
    NoSlot,
    /// Presence Detect State clear: the slot is empty.
    Empty,
    /// Presence Detect State set: a card is in the slot.
    Occupied,
}

/// Read a downstream-facing port's Presence Detect State. Slot registers
/// exist only on a Root Port, a Downstream Port or a PCI/PCI-X to PCI
/// Express bridge with "Slot implemented" set (Linux 6.12 `access.c`
/// `pcie_cap_has_sltctl` with `drivers/pci/pci.h` `pcie_downstream_port`;
/// QEMU 8.2.2 `pcie_cap_slot_init` sets the flag for its root port).
/// Uses only the first 256 bytes. Reads only; never writes Slot Control
/// or clears a Slot Status bit.
#[cfg(test)]
pub(crate) fn slot_presence<C: ExtConfigRead>(cfg: &C) -> Result<SlotPresence, AcsRefusal> {
    let (pointer, role) = express_capability(cfg)?;
    slot_presence_at(cfg, pointer, role)
}

/// [`slot_presence`] for the PCI Express capability already found at
/// `pointer` with `role`, so a caller that reads more of the capability
/// walks the list once. Checks that the capability through Slot Status
/// lies in the first 256 bytes.
fn slot_presence_at<C: ExtConfigRead>(cfg: &C, pointer: u16, role: PcieRole) -> Result<SlotPresence, AcsRefusal> {
    if !matches!(role, PcieRole::RootPort | PcieRole::DownstreamPort | PcieRole::PciToPcieBridge) {
        return Ok(SlotPresence::NoSlot);
    }
    if pointer + EXP_SLTCTL + 4 > CFG_SPACE_SIZE {
        return Err(AcsRefusal::MalformedCapabilityList);
    }
    if cfg.read_u32(pointer) & EXP_FLAGS_SLOT == 0 {
        return Ok(SlotPresence::NoSlot);
    }
    let slot = cfg.read_u32(pointer + EXP_SLTCTL);
    if slot == u32::MAX {
        return Err(AcsRefusal::Absent);
    }
    Ok(if slot & EXP_SLTSTA_PDS != 0 { SlotPresence::Occupied } else { SlotPresence::Empty })
}

/// Link Capabilities (`PCI_EXP_LNKCAP` 0x0c): Data Link Layer Link
/// Active Reporting Capable (`PCI_EXP_LNKCAP_DLLLARC` 0x00100000).
const EXP_LNKCAP: u16 = 0x0c;
const EXP_LNKCAP_DLLLARC: u32 = 0x0010_0000;
/// Link Control (`PCI_EXP_LNKCTL` 0x10, low half) and Link Status
/// (`PCI_EXP_LNKSTA` 0x12, high half) share one dword; Data Link Layer
/// Link Active is `PCI_EXP_LNKSTA_DLLLA` 0x2000.
const EXP_LNKCTL: u16 = 0x10;
const EXP_LNKSTA_DLLLA: u32 = 0x2000 << 16;
/// Slot Capabilities (`PCI_EXP_SLTCAP` 0x14): Hot-Plug Capable
/// (`PCI_EXP_SLTCAP_HPC` 0x00000040).
const EXP_SLTCAP: u16 = 0x14;
const EXP_SLTCAP_HPC: u32 = 0x0000_0040;

/// Whether a downstream port reports its link as trained, from Link
/// Status' Data Link Layer Link Active bit (ADR-0239).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LinkActivity {
    /// The port does not report Data Link Layer Link Active (DLLLARC
    /// clear), so the bit says nothing.
    NotReported,
    /// The link is up: something below the port is trained.
    Active,
    /// The link is down.
    Inactive,
}

/// Everything a downstream port's own registers say about the card
/// below it: presence, whether the slot is hot-plug capable, and the
/// link state (ADR-0239). Read in one pass, never written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SlotEvidence {
    pub(crate) presence: SlotPresence,
    pub(crate) hot_plug_capable: bool,
    pub(crate) link: LinkActivity,
}

/// Read a downstream-facing port's slot evidence: Presence Detect State
/// as [`slot_presence`] does, plus Slot Capabilities' Hot-Plug Capable
/// and Link Status' Data Link Layer Link Active where Link Capabilities
/// says it is reported. A port with no slot reports `NoSlot`, no hot-plug
/// and an unread link. Any all-ones register dword is `Absent`. Uses only
/// the first 256 bytes; reads only.
pub(crate) fn slot_evidence<C: ExtConfigRead>(cfg: &C) -> Result<SlotEvidence, AcsRefusal> {
    let no_slot =
        SlotEvidence { presence: SlotPresence::NoSlot, hot_plug_capable: false, link: LinkActivity::NotReported };
    // One walk of the capability list: the bounds that slot_presence_at
    // checks (through Slot Status at 0x1a) cover every register read here.
    let (pointer, role) = express_capability(cfg)?;
    let presence = slot_presence_at(cfg, pointer, role)?;
    if presence == SlotPresence::NoSlot {
        return Ok(no_slot);
    }
    let link_capabilities = cfg.read_u32(pointer + EXP_LNKCAP);
    let link_status = cfg.read_u32(pointer + EXP_LNKCTL);
    let slot_capabilities = cfg.read_u32(pointer + EXP_SLTCAP);
    if [link_capabilities, link_status, slot_capabilities].contains(&u32::MAX) {
        return Err(AcsRefusal::Absent);
    }
    let link = if link_capabilities & EXP_LNKCAP_DLLLARC == 0 {
        LinkActivity::NotReported
    } else if link_status & EXP_LNKSTA_DLLLA != 0 {
        LinkActivity::Active
    } else {
        LinkActivity::Inactive
    };
    Ok(SlotEvidence { presence, hot_plug_capable: slot_capabilities & EXP_SLTCAP_HPC != 0, link })
}

/// Where a port's slot registers are (ADR-0302): the offset of its PCI
/// Express capability and its Slot Capabilities, or `None` when the port
/// has no slot. Uses only the first 256 bytes; reads only.
#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
pub(crate) fn slot_capability<C: ExtConfigRead>(cfg: &C) -> Result<Option<(u16, u32)>, AcsRefusal> {
    let (pointer, role) = express_capability(cfg)?;
    if slot_presence_at(cfg, pointer, role)? == SlotPresence::NoSlot {
        return Ok(None);
    }
    let slot_capabilities = cfg.read_u32(pointer + EXP_SLTCAP);
    if slot_capabilities == u32::MAX {
        return Err(AcsRefusal::Absent);
    }
    Ok(Some((pointer, slot_capabilities)))
}

/// Whether a function can issue requests under requester IDs other
/// than its own through Phantom Functions (ADR-0133).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PhantomFunctions {
    /// No PCI Express capability: conventional PCI has no phantom
    /// functions.
    Conventional,
    /// Device Control's Phantom Functions Enable is clear.
    Disabled,
    /// Device Control's Phantom Functions Enable is set: requests
    /// may carry unclaimed function numbers of the same device.
    Enabled,
}

/// Read Phantom Functions Enable from Device Control. Uses only the
/// first 256 bytes, so it also works through legacy configuration
/// reads. Reads only; never touches Device Control.
pub(crate) fn phantom_functions<C: ExtConfigRead>(cfg: &C) -> Result<PhantomFunctions, AcsRefusal> {
    let pointer = match express_capability(cfg) {
        Ok((pointer, _)) => pointer,
        Err(AcsRefusal::NotPcie) => return Ok(PhantomFunctions::Conventional),
        Err(refusal) => return Err(refusal),
    };
    // Device Control must lie inside the 256-byte space the legacy
    // list addresses; a capability placed too high is malformed.
    if pointer + EXP_DEVCTL + 4 > CFG_SPACE_SIZE {
        return Err(AcsRefusal::MalformedCapabilityList);
    }
    let control = cfg.read_u32(pointer + EXP_DEVCTL);
    if control == u32::MAX {
        return Err(AcsRefusal::Absent);
    }
    if control & EXP_DEVCTL_PHANTOM != 0 {
        Ok(PhantomFunctions::Enabled)
    } else {
        Ok(PhantomFunctions::Disabled)
    }
}

/// Whether a function still has non-posted requests outstanding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PendingTransactions {
    /// No PCI Express capability: conventional PCI reports nothing,
    /// so only Bus Master Enable can speak for it.
    Conventional,
    /// Device Status' Transactions Pending is clear.
    Clear,
    /// Device Status' Transactions Pending is set.
    Pending,
}

/// Read Transactions Pending from Device Status (ADR-0189), the bit
/// Linux 6.12's `pci_wait_for_pending_transaction` polls before a
/// function-level reset. Uses only the first 256 bytes and never
/// writes; Device Status' write-one-to-clear bits stay untouched.
pub(crate) fn pending_transactions<C: ExtConfigRead>(cfg: &C) -> Result<PendingTransactions, AcsRefusal> {
    let pointer = match express_capability(cfg) {
        Ok((pointer, _)) => pointer,
        Err(AcsRefusal::NotPcie) => return Ok(PendingTransactions::Conventional),
        Err(refusal) => return Err(refusal),
    };
    if pointer + EXP_DEVCTL + 4 > CFG_SPACE_SIZE {
        return Err(AcsRefusal::MalformedCapabilityList);
    }
    let control_status = cfg.read_u32(pointer + EXP_DEVCTL);
    if control_status == u32::MAX {
        return Err(AcsRefusal::Absent);
    }
    if control_status & EXP_DEVSTA_TRPND != 0 {
        Ok(PendingTransactions::Pending)
    } else {
        Ok(PendingTransactions::Clear)
    }
}

/// Offset of the first extended capability with `id`, or `None`
/// when the list holds none. Call only on a PCI Express function.
pub(crate) fn find_ext_capability<C: ExtConfigRead>(cfg: &C, id: u16) -> Result<Option<u16>, AcsRefusal> {
    let mut offset = CFG_SPACE_SIZE;
    for _ in 0..MAX_EXT_CAPS {
        let header = cfg.read_u32(offset);
        if header == u32::MAX {
            return Err(AcsRefusal::Absent);
        }
        if header == 0 {
            return Ok(None);
        }
        if header as u16 == id {
            return Ok(Some(offset));
        }
        // Next pointer is bits 31:20; its low two bits are reserved.
        let next = (header >> 20) as u16;
        if next == 0 {
            return Ok(None);
        }
        // Order is not architectural, so a backward pointer is
        // allowed; the iteration bound ends any loop.
        if next < CFG_SPACE_SIZE || next & 0x3 != 0 {
            return Err(AcsRefusal::MalformedCapabilityList);
        }
        offset = next;
    }
    Err(AcsRefusal::MalformedCapabilityList)
}

/// ACS capability and control registers of one port.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AcsState {
    pub(crate) capability: u16,
    pub(crate) control: u16,
}

impl AcsState {
    /// Required controls that are not both supported and enabled.
    pub(crate) fn missing(&self, required: u16) -> u16 {
        required & !(self.capability & self.control)
    }
}

pub(crate) fn acs_state<C: ExtConfigRead>(cfg: &C) -> Result<AcsState, AcsRefusal> {
    let offset = find_ext_capability(cfg, EXT_CAP_ID_ACS)?.ok_or(AcsRefusal::NoAcs)?;
    let raw = cfg.read_u32(offset + ACS_CAP);
    Ok(AcsState { capability: raw as u16, control: (raw >> 16) as u16 })
}

/// How a root port's ACS Control is to change so that every control in
/// [`ACS_REQUIRED`] is on (ADR-0608).
#[cfg(any(test, protected_desktop))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AcsPlan {
    /// Where the 16-bit ACS Control register is in the port's space.
    pub(crate) control_offset: u16,
    pub(crate) now: AcsState,
    /// What to write there; `None` when every required control is on.
    pub(crate) write: Option<u16>,
}

/// The one change WolfOS makes to a port's ACS, for a root port above a
/// device it is to drive (ADR-0608): the controls in [`ACS_REQUIRED`] the
/// port's ACS Capability register offers (PCI Express Base, ACS Capability
/// and Control registers: bit for bit the same layout), set, and every other
/// control kept as it is. Any other kind of function, and a root port that
/// does not offer all four, is refused and nothing is written.
#[cfg(any(test, protected_desktop))]
pub(crate) fn acs_enable_plan<C: ExtConfigRead>(cfg: &C) -> Result<AcsPlan, AcsRefusal> {
    match pcie_role(cfg)? {
        PcieRole::RootPort => {}
        other => return Err(AcsRefusal::UnexpectedRole(other)),
    }
    let offset = find_ext_capability(cfg, EXT_CAP_ID_ACS)?.ok_or(AcsRefusal::NoAcs)?;
    let raw = cfg.read_u32(offset + ACS_CAP);
    if raw == u32::MAX {
        return Err(AcsRefusal::Absent);
    }
    let now = AcsState { capability: raw as u16, control: (raw >> 16) as u16 };
    let missing = ACS_REQUIRED & !now.capability;
    if missing != 0 {
        return Err(AcsRefusal::AcsControlsMissing { missing });
    }
    let write = (now.control & ACS_REQUIRED != ACS_REQUIRED).then_some(now.control | ACS_REQUIRED);
    Ok(AcsPlan { control_offset: offset + ACS_CAP + 2, now, write })
}

/// Check one port between the root complex and the endpoint.
pub(crate) fn audit_hop<C: ExtConfigRead>(cfg: &C) -> Result<PcieRole, AcsRefusal> {
    let role = pcie_role(cfg)?;
    match role {
        PcieRole::RootPort | PcieRole::DownstreamPort => {
            let missing = acs_state(cfg)?.missing(ACS_REQUIRED);
            if missing != 0 {
                return Err(AcsRefusal::AcsControlsMissing { missing });
            }
        }
        PcieRole::UpstreamPort => {}
        PcieRole::PcieToPciBridge | PcieRole::PciToPcieBridge => {
            return Err(AcsRefusal::RequesterIdAlias);
        }
        other => return Err(AcsRefusal::UnexpectedRole(other)),
    }
    Ok(role)
}

/// The order rule for a path, fed one checked hop at a time so a
/// caller that can map only one port at once (the ECAM window) can
/// still check a whole path. It must start at a root port, and an
/// upstream port must follow a downstream or root port and be
/// followed by a downstream port, so a switch is checked as a whole.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PathOrder {
    previous: Option<PcieRole>,
}

impl PathOrder {
    pub(crate) fn push(&mut self, role: PcieRole) -> Result<(), AcsRefusal> {
        let ordered = match (self.previous, role) {
            (None, PcieRole::RootPort) => true,
            (Some(PcieRole::RootPort | PcieRole::DownstreamPort), PcieRole::UpstreamPort) => true,
            (Some(PcieRole::UpstreamPort), PcieRole::DownstreamPort) => true,
            _ => false,
        };
        if !ordered {
            return Err(AcsRefusal::UnexpectedRole(role));
        }
        self.previous = Some(role);
        Ok(())
    }

    /// An empty path is a root-bus device and needs no port; any
    /// other path must end on a root or downstream port.
    pub(crate) fn finish(self) -> Result<(), AcsRefusal> {
        match self.previous {
            None | Some(PcieRole::RootPort | PcieRole::DownstreamPort) => Ok(()),
            Some(role) => Err(AcsRefusal::UnexpectedRole(role)),
        }
    }
}

/// Check a path given root-port first, every hop with [`audit_hop`]
/// and the whole with [`PathOrder`].
#[cfg(test)]
pub(super) fn audit_path<C: ExtConfigRead>(path: &[&C]) -> Result<(), AcsRefusal> {
    let mut order = PathOrder::default();
    for hop in path {
        order.push(audit_hop(*hop)?)?;
    }
    order.finish()
}

#[cfg(test)]
#[path = "pcie_acs_tests.rs"]
mod tests;
