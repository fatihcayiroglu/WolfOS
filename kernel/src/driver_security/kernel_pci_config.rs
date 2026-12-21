//! The kernel's read-only [`PciConfigRead`] (ADR-0132): legacy
//! mechanism #1 for the first 256 bytes of segment 0, and the
//! read-only ECAM window (ADR-0128) for a port's extended space.
//! Nothing here writes a device register, except the native slot
//! service's QEMU proof (ADR-0302, feature `pcie-hotplug-smoke`), which
//! writes Slot Control and Slot Status of granted hot-plug ports.
//!
//! [`report_endpoint_paths`] runs the group audit's path check over
//! every endpoint behind a bridge and prints the answer. It is boot
//! diagnostics: it takes no firmware claim, counts no group and
//! authorizes no DMA. Each line also names the endpoint's Phantom
//! Functions state as the group audit would read it (ADR-0137).

use core::cell::Cell;

use limine::memmap::Entry;

use super::group_audit::{
    audit_function_path, function_removal, phantom_state, port_slot_evidence, FunctionRemoval, PathRefusal,
    PciConfigRead,
};
use super::pcie_acs::{AcsRefusal, LinkActivity, PhantomFunctions, SlotEvidence, SlotPresence};
use super::{pci_capabilities, PciLocation};
use crate::acpi_tables::McfgSummary;
use crate::ecam_window::{self, EcamError, MappedFunction};
use crate::pci::{self, PciAddress};
use crate::serial;

/// Most endpoints one boot reports.
const MAX_REPORTED: usize = 16;
/// Most bridge windows remembered while scanning.
const MAX_WINDOWS: usize = 32;

pub(crate) struct KernelPciConfig<'a> {
    hhdm: u64,
    entries: &'a [&'a Entry],
    /// Approved ECAM allocations. Without them only segment 0's first
    /// 256 bytes are reachable, and every extended read is refused.
    mcfg: Option<&'a McfgSummary>,
    rollback: Cell<bool>,
}

impl<'a> KernelPciConfig<'a> {
    pub(crate) fn new(hhdm: u64, entries: &'a [&'a Entry], mcfg: &'a McfgSummary) -> Self {
        Self::with_optional_ecam(hhdm, entries, Some(mcfg))
    }

    /// A reader for a boot without an approved MCFG (ADR-0327): legacy
    /// segment-0 reads still work and everything else reads absent.
    pub(crate) fn with_optional_ecam(hhdm: u64, entries: &'a [&'a Entry], mcfg: Option<&'a McfgSummary>) -> Self {
        Self { hhdm, entries, mcfg, rollback: Cell::new(false) }
    }

    /// Whether an ECAM mapping failed to come down. Nothing may run
    /// after that; every later port read is refused.
    pub(crate) fn rolled_back(&self) -> bool {
        self.rollback.get()
    }
}

impl PciConfigRead for KernelPciConfig<'_> {
    type Port = MappedFunction;

    fn read_u32(&self, segment: u16, bus: u8, device: u8, function: u8, offset: u8) -> u32 {
        if device >= 32 || function >= 8 || offset & 3 != 0 {
            return u32::MAX;
        }
        // Legacy mechanism #1 reaches segment 0 only. Any other segment
        // is read through its own approved ECAM window (ADR-0327); a
        // window that cannot be opened reads as absent, which every
        // audit refuses, and one that cannot be closed stops all reads.
        if segment != 0 {
            use super::pcie_acs::ExtConfigRead;
            return self
                .with_port(segment, bus, device, function, |window| window.read_u32(u16::from(offset)))
                .unwrap_or(u32::MAX);
        }
        pci::legacy_read_u32(PciAddress { bus, device, function }, offset)
    }

    fn with_port<R>(
        &self,
        segment: u16,
        bus: u8,
        device: u8,
        function: u8,
        check: impl FnOnce(&Self::Port) -> R,
    ) -> Option<R> {
        if self.rollback.get() {
            return None;
        }
        let mcfg = self.mcfg?;
        match ecam_window::with_function(
            self.hhdm, self.entries, mcfg, segment, bus, device, function, check,
        ) {
            Ok(result) => Some(result),
            Err(EcamError::Rollback) => {
                self.rollback.set(true);
                None
            }
            Err(_) => None,
        }
    }
}

fn phantom_label(state: Result<PhantomFunctions, AcsRefusal>) -> &'static str {
    match state {
        Ok(PhantomFunctions::Conventional) => "conventional",
        Ok(PhantomFunctions::Disabled) => "disabled",
        Ok(PhantomFunctions::Enabled) => "enabled",
        Err(AcsRefusal::Absent) => "absent",
        Err(_) => "malformed",
    }
}

fn print_result(bus: u8, device: u8, function: u8, phantom: &str, result: Result<(), PathRefusal>) {
    match result {
        Ok(()) => serial::write_fmt(format_args!(
            "WOLFOS_PCIE_PATH bdf={bus:02x}:{device:02x}.{function} phantom={phantom} result=isolating dma=0\n"
        )),
        Err(PathRefusal::Port(AcsRefusal::AcsControlsMissing { missing })) => serial::write_fmt(format_args!(
            "WOLFOS_PCIE_PATH bdf={bus:02x}:{device:02x}.{function} phantom={phantom} result=refused reason=AcsControlsMissing missing={missing:#06x} dma=0\n"
        )),
        Err(PathRefusal::Port(refusal)) => serial::write_fmt(format_args!(
            "WOLFOS_PCIE_PATH bdf={bus:02x}:{device:02x}.{function} phantom={phantom} result=refused reason={refusal:?} dma=0\n"
        )),
        Err(refusal) => serial::write_fmt(format_args!(
            "WOLFOS_PCIE_PATH bdf={bus:02x}:{device:02x}.{function} phantom={phantom} result=refused reason={refusal:?} dma=0\n"
        )),
    }
}

/// Run the path check for every endpoint on a bus some bridge
/// forwards, in segment 0. Returns `false` only when an ECAM mapping
/// could not be removed, which must stop the boot.
pub(crate) fn report_endpoint_paths(hhdm: u64, entries: &[&Entry], mcfg: &McfgSummary) -> bool {
    let config = KernelPciConfig::new(hhdm, entries, mcfg);
    let mut windows = [(0u8, 0u8); MAX_WINDOWS];
    let mut window_count = 0usize;
    let mut windows_overflowed = false;
    let mut endpoints = 0usize;
    let mut reported = 0usize;
    let mut isolating = 0usize;
    // Buses ascend, and a bridge's secondary bus is above its own, so
    // every window forwarding a bus is seen before that bus.
    for bus in 0..=u8::MAX {
        for device in 0..32u8 {
            if config.read_u32(0, bus, device, 0, 0x00) == u32::MAX {
                continue;
            }
            let multi = config.read_u32(0, bus, device, 0, 0x0c) & (0x80 << 16) != 0;
            for function in 0..if multi { 8 } else { 1 } {
                if function != 0 && config.read_u32(0, bus, device, function, 0x00) == u32::MAX {
                    continue;
                }
                let kind = (config.read_u32(0, bus, device, function, 0x0c) >> 16) & 0x7f;
                if kind != 0 {
                    let buses = config.read_u32(0, bus, device, function, 0x18);
                    match windows.get_mut(window_count) {
                        Some(slot) => {
                            *slot = (((buses >> 8) & 0xff) as u8, ((buses >> 16) & 0xff) as u8);
                            window_count += 1;
                        }
                        None => windows_overflowed = true,
                    }
                    continue;
                }
                if !windows[..window_count].iter().any(|&(low, high)| (low..=high).contains(&bus)) {
                    continue;
                }
                endpoints += 1;
                if reported == MAX_REPORTED {
                    continue;
                }
                reported += 1;
                let result = audit_function_path(0, bus, device, function, &config);
                if config.rolled_back() {
                    serial::write_line("WOLFOS_PCIE_PATH_ERROR mapping_rollback");
                    return false;
                }
                isolating += usize::from(result.is_ok());
                let phantom = phantom_label(phantom_state(&config, 0, bus, device, function));
                print_result(bus, device, function, phantom, result);
            }
        }
    }
    serial::write_fmt(format_args!(
        "WOLFOS_PCIE_PATHS endpoints={endpoints} reported={reported} isolating={isolating} windows_complete={} dma=0\n",
        u8::from(!windows_overflowed),
    ));
    true
}

/// Most bridges whose slot one boot reports.
const MAX_REPORTED_SLOTS: usize = 16;

fn presence_label(evidence: Option<Result<SlotEvidence, AcsRefusal>>) -> &'static str {
    match evidence {
        Some(Ok(SlotEvidence { presence: SlotPresence::NoSlot, .. })) => "NoSlot",
        Some(Ok(SlotEvidence { presence: SlotPresence::Empty, .. })) => "Empty",
        Some(Ok(SlotEvidence { presence: SlotPresence::Occupied, .. })) => "Occupied",
        Some(Err(AcsRefusal::Absent)) => "Absent",
        Some(Err(AcsRefusal::NotPcie)) => "NotPcie",
        Some(Err(_)) => "Malformed",
        None => "Unreadable",
    }
}

fn link_label(evidence: Option<Result<SlotEvidence, AcsRefusal>>) -> &'static str {
    match evidence {
        Some(Ok(SlotEvidence { link: LinkActivity::Active, .. })) => "Active",
        Some(Ok(SlotEvidence { link: LinkActivity::Inactive, .. })) => "Inactive",
        Some(Ok(SlotEvidence { link: LinkActivity::NotReported, .. })) => "NotReported",
        _ => "Unread",
    }
}

fn removal_label(removal: FunctionRemoval) -> &'static str {
    match removal {
        FunctionRemoval::Removed => "Removed",
        FunctionRemoval::FunctionAnswers => "FunctionAnswers",
        FunctionRemoval::NoSlotAbove => "NoSlotAbove",
        FunctionRemoval::SlotOccupied => "SlotOccupied",
        FunctionRemoval::Unprovable => "Unprovable",
    }
}

/// A function's first 256 bytes through legacy configuration reads, for
/// a function ECAM cannot reach: everything from 0x100 reads all ones.
struct LegacyFunction {
    address: PciAddress,
}

impl super::pcie_acs::ExtConfigRead for LegacyFunction {
    fn read_u32(&self, offset: u16) -> u32 {
        match u8::try_from(offset) {
            Ok(offset) if offset & 3 == 0 => pci::legacy_read_u32(self.address, offset),
            _ => u32::MAX,
        }
    }
}

/// Most functions given a line of their own in the inventory.
const MAX_INVENTORY_LOGGED: usize = 32;
/// Most bridges whose PCI Express capability is remembered for the link
/// comparison below them.
const MAX_INVENTORY_BRIDGES: usize = 32;

/// One function's capabilities through ECAM where its mapping succeeds,
/// otherwise through legacy reads of the first 256 bytes (ADR-0318).
pub(super) fn function_capabilities(
    config: &KernelPciConfig<'_>,
    address: PciAddress,
) -> Result<pci_capabilities::Capabilities, pci_capabilities::CapabilityError> {
    let PciAddress { bus, device, function } = address;
    match config.with_port(0, bus, device, function, |port| pci_capabilities::inventory(port, true)) {
        Some(result) => result,
        None => pci_capabilities::inventory(&LegacyFunction { address }, false),
    }
}

/// Print one function's capabilities, link and error state (ADR-0318).
/// `upstream` is the PCI Express capability of the port above it, if
/// any, for the link comparison.
pub(super) fn print_capabilities(
    address: PciAddress,
    caps: &pci_capabilities::Capabilities,
    upstream: Option<&pci_capabilities::Express>,
) {
    use pci_capabilities::{extended_name, standard_name, MAX_KEPT};
    let PciAddress { bus, device, function } = address;
    serial::write_fmt(format_args!("WOLFOS_PCI_CAPS bdf={bus:02x}:{device:02x}.{function} caps="));
    if caps.standard_count == 0 {
        serial::write_fmt(format_args!("none"));
    }
    for (index, id) in caps.standard[..caps.standard_count.min(MAX_KEPT)].iter().enumerate() {
        serial::write_fmt(format_args!("{}{}", if index == 0 { "" } else { "," }, standard_name(*id)));
    }
    if caps.extended_unreadable {
        serial::write_fmt(format_args!(" ext=unreadable"));
    } else if caps.express.is_some() {
        serial::write_fmt(format_args!(" ext="));
        if caps.extended_count == 0 {
            serial::write_fmt(format_args!("none"));
        }
        for (index, id) in caps.extended[..caps.extended_count.min(MAX_KEPT)].iter().enumerate() {
            serial::write_fmt(format_args!("{}{}", if index == 0 { "" } else { "," }, extended_name(*id)));
        }
    }
    if let Some(express) = &caps.express {
        serial::write_fmt(format_args!(" type={}", express.port_type.label()));
        match (express.max, express.negotiated) {
            (Some(max), Some(now)) => serial::write_fmt(format_args!(
                " link=gen{}x{}/gen{}x{}",
                now.generation, now.width, max.generation, max.width,
            )),
            (Some(max), None) => serial::write_fmt(format_args!(" link=down/gen{}x{}", max.generation, max.width)),
            _ => serial::write_fmt(format_args!(" link=none")),
        }
        let degraded = upstream.is_some_and(|port| pci_capabilities::degraded_between(port, express));
        serial::write_fmt(format_args!(
            " below_max={} degraded={} devsta={:#x}",
            u8::from(express.below_own_maximum()), u8::from(degraded), express.errors_detected,
        ));
    }
    match &caps.aer {
        Some(aer) if aer.clean() => serial::write_fmt(format_args!(" aer=clean")),
        Some(aer) => serial::write_fmt(format_args!(
            " aer=fatal:{:#x},nonfatal:{:#x},correctable:{:#x}",
            aer.fatal(), aer.non_fatal(), aer.correctable_unmasked(),
        )),
        None if caps.has_extended(pci_capabilities::EXT_CAP_ID_ERR) => serial::write_fmt(format_args!(" aer=unreadable")),
        None => {}
    }
    if let Some(power) = &caps.power {
        serial::write_fmt(format_args!(" pm=D{}", power.state));
    }
    if let Some(msi) = &caps.msi {
        serial::write_fmt(format_args!(" msi={}", msi.vectors));
    }
    if let Some(msix) = &caps.msix {
        serial::write_fmt(format_args!(" msix={}", msix.vectors));
    }
    serial::write_line("");
}

/// ADR-0318: every function's capabilities, its link against the port
/// above it, and any error its Device Status or AER registers hold.
/// Reads only; no status bit is cleared. Returns `false` only when an
/// ECAM mapping could not be removed.
pub(crate) fn report_device_inventory(hhdm: u64, entries: &[&Entry], mcfg: &McfgSummary) -> bool {
    let config = KernelPciConfig::new(hhdm, entries, mcfg);
    // The PCI Express capability of each bridge, by its secondary bus.
    let mut bridges = [None::<(u8, u8, pci_capabilities::Express)>; MAX_INVENTORY_BRIDGES];
    let mut bridge_count = 0usize;
    let (mut functions, mut express_functions, mut degraded, mut aer_reporting) = (0usize, 0usize, 0usize, 0usize);
    let (mut aer_errors, mut status_errors, mut malformed, mut extended_read) = (0usize, 0usize, 0usize, 0usize);
    let mut fatal = 0usize;
    for bus in 0..=u8::MAX {
        for device in 0..32u8 {
            if config.read_u32(0, bus, device, 0, 0x00) == u32::MAX {
                continue;
            }
            let multi = config.read_u32(0, bus, device, 0, 0x0c) & (0x80 << 16) != 0;
            for function in 0..if multi { 8 } else { 1 } {
                let address = PciAddress { bus, device, function };
                let header = config.read_u32(0, bus, device, function, 0x0c);
                if config.read_u32(0, bus, device, function, 0x00) == u32::MAX || header == u32::MAX {
                    continue;
                }
                functions += 1;
                let caps = function_capabilities(&config, address);
                if config.rolled_back() {
                    serial::write_line("WOLFOS_PCI_INVENTORY_ERROR mapping_rollback");
                    return false;
                }
                let caps = match caps {
                    Ok(caps) => caps,
                    Err(error) => {
                        malformed += 1;
                        if functions <= MAX_INVENTORY_LOGGED {
                            serial::write_fmt(format_args!(
                                "WOLFOS_PCI_CAPS bdf={bus:02x}:{device:02x}.{function} refused={error:?}\n"
                            ));
                        }
                        continue;
                    }
                };
                let upstream = bridges[..bridge_count]
                    .iter()
                    .flatten()
                    .find(|(first, last, _)| (*first..=*last).contains(&bus))
                    .map(|(_, _, express)| express);
                if let Some(express) = &caps.express {
                    express_functions += 1;
                    extended_read += usize::from(!caps.extended_unreadable);
                    status_errors += usize::from(express.errors_detected & 0x7 != 0);
                    if upstream.is_some_and(|port| pci_capabilities::degraded_between(port, express)) {
                        degraded += 1;
                    }
                }
                fatal += usize::from(caps.fatal_error());
                if let Some(aer) = &caps.aer {
                    aer_reporting += 1;
                    aer_errors += usize::from(!aer.clean());
                }
                if functions <= MAX_INVENTORY_LOGGED {
                    print_capabilities(address, &caps, upstream);
                }
                // A type 1 header with a PCI Express capability is a port
                // whose links below are compared against it.
                if (header >> 16) & 0x7f == 1
                    && let Some(express) = caps.express
                    && bridge_count < MAX_INVENTORY_BRIDGES
                {
                    let numbers = config.read_u32(0, bus, device, function, 0x18);
                    let (secondary, subordinate) = (((numbers >> 8) & 0xff) as u8, ((numbers >> 16) & 0xff) as u8);
                    if secondary > bus && subordinate >= secondary {
                        bridges[bridge_count] = Some((secondary, secondary, express));
                        bridge_count += 1;
                    }
                }
            }
        }
    }
    serial::write_fmt(format_args!(
        "WOLFOS_PCI_INVENTORY functions={functions} express={express_functions} extended_read={extended_read} links_degraded={degraded} aer_reporting={aer_reporting} aer_errors={aer_errors} devsta_errors={status_errors} fatal={fatal} malformed={malformed} cleared=0\n"
    ));
    true
}

/// For every bridge in segment 0, print its slot's evidence (Presence
/// Detect State, Hot-Plug Capable, link) and what the removal check
/// (ADR-0196) decides for function 0 of device 0 on its secondary bus
/// (ADR-0239). The check gets a native hot-plug grant only for a port
/// under a host bridge whose `_OSC` was committed with native hot-plug
/// granted (ADR-0301); otherwise it cannot answer `Removed`. Boot
/// diagnostics only:
/// no driver instance is touched, nothing is torn down, and no Slot
/// Control or Slot Status bit is written (the `pcie-hotplug-smoke`
/// proof then runs the slot service, ADR-0302). Returns `false` only when an
/// ECAM mapping could not be removed, which must stop the boot.
pub(crate) fn report_slot_removals(
    hhdm: u64,
    entries: &[&Entry],
    mcfg: &McfgSummary,
    osc_bridges: &[crate::pci_osc::BridgeOutcome],
    osc_ranges_known: bool,
) -> bool {
    let config = KernelPciConfig::new(hhdm, entries, mcfg);
    // The grant of the one known host bridge whose range holds `bus` on
    // segment 0, if its `_OSC` was committed (ADR-0301). An unknown range
    // anywhere, or two bridges claiming the bus, gives no grant.
    let grant_for = |bus: u8| {
        crate::pci_osc::grant_covering(osc_bridges, osc_ranges_known, 0, bus)
            .map(|osc| super::group_audit::NativeHotplugGrant::from_committed_osc(&osc))
    };
    let mut bridges = 0usize;
    let mut reported = 0usize;
    let mut removed = 0usize;
    for bus in 0..=u8::MAX {
        for device in 0..32u8 {
            if config.read_u32(0, bus, device, 0, 0x00) == u32::MAX {
                continue;
            }
            let multi = config.read_u32(0, bus, device, 0, 0x0c) & (0x80 << 16) != 0;
            for function in 0..if multi { 8 } else { 1 } {
                if function != 0 && config.read_u32(0, bus, device, function, 0x00) == u32::MAX {
                    continue;
                }
                if (config.read_u32(0, bus, device, function, 0x0c) >> 16) & 0x7f != 1 {
                    continue;
                }
                bridges += 1;
                if reported == MAX_REPORTED_SLOTS {
                    continue;
                }
                reported += 1;
                let secondary = ((config.read_u32(0, bus, device, function, 0x18) >> 8) & 0xff) as u8;
                let evidence = port_slot_evidence(&config, 0, bus, device, function);
                // A bridge firmware left unnumbered forwards no bus of
                // its own; asking about bus 0 would ask about the root.
                let grant = grant_for(bus);
                let removal = if secondary > bus {
                    let location = PciLocation { segment: 0, bus: secondary, device: 0, function: 0 };
                    Some(function_removal(&config, location, grant.as_ref()))
                } else {
                    None
                };
                if config.rolled_back() {
                    serial::write_line("WOLFOS_PCIE_SLOT_ERROR mapping_rollback");
                    return false;
                }
                removed += usize::from(removal == Some(FunctionRemoval::Removed));
                report_windows(&config, bus, device, function, osc_bridges, osc_ranges_known);
                serial::write_fmt(format_args!(
                    "WOLFOS_PCIE_SLOT bdf={bus:02x}:{device:02x}.{function} secondary={secondary} presence={} hot_plug={} link={} hotplug_grant={} removal={} slot_written=0\n",
                    presence_label(evidence),
                    u8::from(matches!(evidence, Some(Ok(SlotEvidence { hot_plug_capable: true, .. })))),
                    link_label(evidence),
                    u8::from(grant.is_some()),
                    removal.map_or("Unnumbered", removal_label),
                ));
            }
        }
    }
    serial::write_fmt(format_args!(
        "WOLFOS_PCIE_SLOTS bridges={bridges} reported={reported} removed={removed} slot_written=0\n"
    ));
    #[cfg(feature = "pcie-hotplug-smoke")]
    let apertures_for = |bus: u8| crate::pci_osc::apertures_covering(osc_bridges, osc_ranges_known, 0, bus);
    #[cfg(feature = "pcie-hotplug-smoke")]
    if !hotplug::service_slots(&config, &grant_for, &apertures_for) {
        return false;
    }
    true
}

/// For one bridge on segment 0, whether each window it forwards lies
/// inside an aperture its host bridge's `_CRS` declares (ADR-0312):
/// `inside`, `outside` or `closed`, or `unknown` when the host bridge or
/// its apertures are not certain. Reads only.
fn report_windows(
    config: &KernelPciConfig<'_>,
    bus: u8,
    device: u8,
    function: u8,
    osc_bridges: &[crate::pci_osc::BridgeOutcome],
    osc_ranges_known: bool,
) {
    use crate::aml::{inside_apertures, ApertureKind};
    let read = |offset: u8| config.read_u32(0, bus, device, function, offset);
    let windows = super::pci_resources::bridge_windows(read(0x1c), read(0x20), read(0x24), read(0x28), read(0x2c), read(0x30));
    let apertures = crate::pci_osc::apertures_covering(osc_bridges, osc_ranges_known, 0, bus);
    let label = |window: Option<super::pci_resources::Window>, kind| match (window, apertures.as_ref()) {
        (None, _) => "closed",
        (Some(_), None) => "unknown",
        (Some(w), Some(list)) if inside_apertures(list, kind, w.base, w.limit) => "inside",
        (Some(_), Some(_)) => "outside",
    };
    serial::write_fmt(format_args!(
        "WOLFOS_PCIE_WINDOWS bdf={bus:02x}:{device:02x}.{function} memory={} prefetch={} io={}\n",
        label(windows.memory, ApertureKind::Memory),
        label(windows.prefetch, ApertureKind::Memory),
        label(windows.io, ApertureKind::Io),
    ));
}

/// The native slot service's QEMU proof (ADR-0302): every hot-plug
/// port under a committed `_OSC` grant is serviced by polling for a
/// bounded time, with slot writes through legacy mechanism #1.
#[cfg(feature = "pcie-hotplug-smoke")]
mod hotplug {
    use super::super::group_audit::{
        card_removed, port_slot_capability, port_slot_evidence, slot_functions_quiet,
        NativeHotplugGrant, PciConfigRead,
    };
    use super::super::pcie_acs::{LinkActivity, SlotEvidence};
    use super::super::pcie_hotplug::{Fault, Refusal, Slot, SlotCaps, SlotPort, SlotProbe, SlotReport};
    use super::super::{HardwareResource, PciLocation, ResourceLease, ResourceLedger, SlotHolder};
    use crate::aml::{inside_apertures, Aperture, ApertureKind, MAX_APERTURES};
    use super::KernelPciConfig;
    use crate::legacy_pit;
    use crate::pci::{self, PciAddress};
    use crate::serial;

    /// Most slots serviced.
    const MAX_SLOTS: usize = 8;
    /// Claims the proof's ledger holds.
    const LEDGER_CLAIMS: usize = 8;
    /// Address-space claims the proof's address map holds (ADR-0320):
    /// every BAR of every function of every serviced slot's card.
    const ADDRESS_CLAIMS: usize = 64;
    /// Address-space leases one card can hold: six BARs of eight functions.
    const ADDRESS_LEASES: usize = 8 * 6;
    /// Polling period, in PIT periods of one millisecond.
    const STEP_MS: u32 = 10;
    /// How long the proof services its slots: three button windows on
    /// the empty slot and two on the owned one, with room for QEMU.
    const BUDGET_MS: u64 = 90_000;
    /// The stand-in DMA domain an empty slot's former owner holds
    /// (ADR-0314). Only the proof's own ledger ever sees it.
    const STALE_DOMAIN: u16 = 0x0314;
    /// How long it keeps servicing them once a device has been added
    /// and removed, so that a late event on any slot is still seen.
    const SETTLE_MS: u64 = 1000;

    struct LegacySlot {
        port: PciAddress,
        control: u8,
        written: u32,
    }

    impl SlotPort for LegacySlot {
        fn read(&mut self) -> u32 {
            pci::legacy_read_u32(self.port, self.control)
        }
        fn write_control(&mut self, value: u16) {
            self.written += 1;
            pci::legacy_write_u16(self.port, self.control, value);
        }
        fn clear_status(&mut self, bits: u16) {
            self.written += 1;
            pci::legacy_write_u16(self.port, self.control + 2, bits);
        }
    }

    struct Below<'c, 'a> {
        config: &'c KernelPciConfig<'a>,
        ledger: &'c ResourceLedger<LEDGER_CLAIMS>,
        port: PciAddress,
        secondary: u8,
        subordinate: u8,
        grant: Option<NativeHotplugGrant>,
    }

    impl SlotProbe for Below<'_, '_> {
        fn unowned(&mut self) -> bool {
            match self.ledger.holder_below(0, self.secondary, self.subordinate) {
                None => true,
                Some(holder) => {
                    let (SlotHolder::Owner(owner) | SlotHolder::QuiescedPeer { peer: owner, .. }) = holder;
                    serial::write_fmt(format_args!(
                        "WOLFOS_PCIE_HOTPLUG bdf={:02x}:{:02x}.0 holder={:02x}:{:02x}.{} quiesced_peer={}\n",
                        self.port.bus, self.port.device, owner.bus, owner.device, owner.function,
                        u8::from(matches!(holder, SlotHolder::QuiescedPeer { .. })),
                    ));
                    false
                }
            }
        }
        fn quiet(&mut self) -> bool {
            slot_functions_quiet(self.config, 0, self.secondary, self.subordinate)
        }
        fn link_active(&mut self) -> bool {
            matches!(
                port_slot_evidence(self.config, 0, self.port.bus, self.port.device, self.port.function),
                Some(Ok(SlotEvidence { link: LinkActivity::Active, .. }))
            )
        }
        fn function_id(&mut self) -> Option<u32> {
            let id = self.config.read_u32(0, self.secondary, 0, 0, 0x00);
            let vendor = id & 0xffff;
            // All ones is nothing there; 0x0001 is a Configuration
            // Request Retry Status still being returned.
            (id != u32::MAX && !matches!(vendor, 0x0000 | 0x0001 | 0xffff)).then_some(id)
        }
        fn removed(&mut self) -> bool {
            // Every function of the card, not only function 0 (ADR-0315).
            card_removed(self.config, 0, self.secondary, self.grant.as_ref())
        }
    }

    fn label(report: SlotReport) -> &'static str {
        match report {
            SlotReport::InsertRequested => "InsertRequested",
            SlotReport::RemoveRequested => "RemoveRequested",
            SlotReport::Cancelled => "Cancelled",
            SlotReport::InsertAbandoned => "InsertAbandoned",
            SlotReport::ReadyForRemoval => "ReadyForRemoval",
            SlotReport::InsertRefused(Refusal::Owned) => "InsertRefused:Owned",
            SlotReport::InsertRefused(Refusal::Busy) => "InsertRefused:Busy",
            SlotReport::Added(_) => "Added",
            SlotReport::AddFailed => "AddFailed",
            SlotReport::RemoveRefused(Refusal::Owned) => "RemoveRefused:Owned",
            SlotReport::RemoveRefused(Refusal::Busy) => "RemoveRefused:Busy",
            SlotReport::Removed => "Removed",
            SlotReport::PoweredOff => "PoweredOff",
            SlotReport::Surprise => "Surprise",
            SlotReport::Stopped(Fault::NoResponse) => "Stopped:NoResponse",
            SlotReport::Stopped(Fault::CommandTimeout) => "Stopped:CommandTimeout",
            SlotReport::Stopped(Fault::PowerFault) => "Stopped:PowerFault",
        }
    }

    /// Service every granted hot-plug slot on segment 0 for
    /// [`BUDGET_MS`], or until one slot has had a device added and then
    /// removed and every slot has stayed settled for [`SETTLE_MS`]. False only when an ECAM
    /// mapping could not be removed.
    /// One serviced slot and the proof's stand-in ownership of it.
    struct Serviced {
        port: LegacySlot,
        secondary: u8,
        subordinate: u8,
        slot: Slot,
        /// The stand-in claim below the slot, made in place of a driver:
        /// on a slot up at boot, the function's BAR0 (ADR-0310); on an
        /// empty slot, the DMA domain a driver would still hold for a card
        /// pulled from it without warning (ADR-0314). Released only after
        /// the slot service refused a power-off or a power-on under it.
        lease: Option<ResourceLease>,
        /// The claim existed when a request was refused for ownership.
        refused_owned: bool,
        /// After that refusal and the release, the slot was removed.
        freed_removed: bool,
        /// A slot without a power controller had a card added and then
        /// released for removal (ADR-0317).
        released: bool,
        /// The address space its card's functions own (ADR-0320), held
        /// until the slot service has proved the card gone.
        addresses: [Option<ResourceLease>; ADDRESS_LEASES],
    }

    /// What [`assign`] gave one function.
    #[derive(Clone, Copy)]
    struct Assigned {
        function: u8,
        bar: usize,
        base: u64,
        size: u64,
        register: u32,
        aperture: Aperture,
    }

    /// What [`assign`] did, with the address-space leases it took, or
    /// the function it stopped at and why.
    type Assignment =
        Result<([Option<Assigned>; 8], usize, [Option<ResourceLease>; ADDRESS_LEASES]), (u8, &'static str)>;

    /// Give the functions of a hot-added card on `secondary` address
    /// space (ADR-0311), with their decoding and bus mastering found off:
    /// function 0 and, when its header says it is multi-function, every
    /// other function of device 0 that answers (ADR-0315). Size their
    /// BARs, place them inside the windows `port` forwards and clear of
    /// each other, write and read them back, and turn memory decode on.
    /// Then read each function's first memory BAR's first dword through
    /// the kernel's read-only BAR window. Refuses, with every function
    /// restored, when any other device or bus answers below the port,
    /// when a function is not an endpoint, when a BAR is malformed or
    /// does not fit, or when a read-back differs.
    ///
    /// Placement also stays clear of every range the address map
    /// already holds, and every placed BAR is then claimed in it for its
    /// function (ADR-0320). A claim the map refuses undoes the whole
    /// card: every claim taken is released and every function restored.
    fn assign(
        config: &KernelPciConfig<'_>,
        port: PciAddress,
        secondary: u8,
        subordinate: u8,
        apertures: Option<[Option<Aperture>; MAX_APERTURES]>,
        addresses: &mut ResourceLedger<ADDRESS_CLAIMS>,
    ) -> Assignment {
        use super::super::pci_resources::{bar_values, bridge_windows, place, size_bars, BarKind, Window, BARS};
        let at = |function: u8| PciAddress { bus: secondary, device: 0, function };
        let header = pci::legacy_read_u32(at(0), 0x0c);
        if pci::legacy_read_u32(at(0), 0x00) == u32::MAX || header == u32::MAX {
            return Err((0, "Gone"));
        }
        let multi = (header >> 16) & 0x80 != 0;
        let mut present = [false; 8];
        for bus in secondary..=subordinate {
            for device in 0..32u8 {
                for index in 0..8u8 {
                    let other = PciAddress { bus, device, function: index };
                    if pci::legacy_read_u32(other, 0x00) == u32::MAX {
                        continue;
                    }
                    if bus != secondary || device != 0 || (index != 0 && !multi) {
                        return Err((index, "OtherFunctions"));
                    }
                    present[usize::from(index)] = true;
                }
            }
        }
        let mut commands = [0u32; 8];
        for function in (0..8u8).filter(|f| present[usize::from(*f)]) {
            if (pci::legacy_read_u32(at(function), 0x0c) >> 16) & 0x7f != 0 {
                return Err((function, "NotEndpoint"));
            }
            // A function whose capabilities cannot be read, or that already
            // reports a fatal error, is not given address space (ADR-0318).
            match super::function_capabilities(config, at(function)) {
                Err(_) => return Err((function, "CapabilitiesMalformed")),
                Ok(caps) if caps.fatal_error() => return Err((function, "FatalError")),
                Ok(_) => {}
            }
            let command = pci::legacy_read_u32(at(function), 0x04) & 0xffff;
            if command & 0x7 != 0 {
                return Err((function, "AlreadyDecoding"));
            }
            commands[usize::from(function)] = command;
        }
        let windows = bridge_windows(
            pci::legacy_read_u32(port, 0x1c),
            pci::legacy_read_u32(port, 0x20),
            pci::legacy_read_u32(port, 0x24),
            pci::legacy_read_u32(port, 0x28),
            pci::legacy_read_u32(port, 0x2c),
            pci::legacy_read_u32(port, 0x30),
        );
        // Every window the port forwards must lie inside what the host
        // bridge's `_CRS` declares it forwards (ADR-0312); a window the
        // firmware does not back is not address space to hand out.
        let Some(apertures) = apertures else {
            return Err((0, "NoHostApertures"));
        };
        for (window, kind) in [
            (windows.memory, ApertureKind::Memory),
            (windows.prefetch, ApertureKind::Memory),
            (windows.io, ApertureKind::Io),
        ] {
            if let Some(window) = window
                && !inside_apertures(&apertures, kind, window.base, window.limit)
            {
                return Err((0, "WindowOutsideHostBridge"));
            }
        }
        // Each function's BARs as found, for putting everything back.
        let mut originals = [[0u32; BARS]; 8];
        let mut touched = [false; 8];
        let restore_all = |originals: &[[u32; BARS]; 8], touched: &[bool; 8], commands: &[u32; 8]| {
            for function in (0..8u8).filter(|f| touched[usize::from(*f)]) {
                pci::legacy_write_u16(at(function), 0x04, commands[usize::from(function)] as u16);
                for (index, low) in originals[usize::from(function)].iter().enumerate() {
                    pci::legacy_write_bar(at(function), 0x10 + 4 * index as u8, *low);
                }
            }
        };
        let fail = |function: u8, reason: &'static str, originals: &[[u32; BARS]; 8], touched: &[bool; 8]| {
            restore_all(originals, touched, &commands);
            Err((function, reason))
        };
        // Ranges already owned, from any card, and then this card's own.
        let mut used = [Window { base: 0, limit: 0 }; ADDRESS_CLAIMS + 8 * BARS];
        let mut used_count = 0usize;
        for (base, length, _) in addresses.address_ranges() {
            if used_count < ADDRESS_CLAIMS {
                used[used_count] = Window { base, limit: base + (length - 1) };
                used_count += 1;
            }
        }
        // Every BAR placed: its function, base, size and whether it is I/O.
        let mut placed = [(0u8, 0u64, 0u64, false); 8 * BARS];
        let mut placed_count = 0usize;
        let mut assigned: [Option<Assigned>; 8] = [None; 8];
        let mut count = 0usize;
        for function in (0..8u8).filter(|f| present[usize::from(*f)]) {
            let address = at(function);
            let original = &mut originals[usize::from(function)];
            let mut probed = [0u32; BARS];
            touched[usize::from(function)] = true;
            for (index, (low, mask)) in original.iter_mut().zip(probed.iter_mut()).enumerate() {
                let offset = 0x10 + 4 * index as u8;
                *low = pci::legacy_read_u32(address, offset);
                pci::legacy_write_bar(address, offset, u32::MAX);
                *mask = pci::legacy_read_u32(address, offset);
                pci::legacy_write_bar(address, offset, *low);
            }
            let Ok(bars) = size_bars(*original, probed) else {
                return fail(function, "Malformed", &originals, &touched);
            };
            let Ok(placement) = place(&bars, &windows, &used[..used_count]) else {
                return fail(function, "DoesNotFit", &originals, &touched);
            };
            let mut memory = false;
            for bar in bars.iter().flatten() {
                let Some(base) = placement.address[usize::from(bar.index)] else { continue };
                let offset = 0x10 + 4 * bar.index;
                let (low, high) = bar_values(bar, base, originals[usize::from(function)][usize::from(bar.index)]);
                pci::legacy_write_bar(address, offset, low);
                if let Some(high) = high {
                    pci::legacy_write_bar(address, offset + 4, high);
                }
                let back_high = high.map(|_| pci::legacy_read_u32(address, offset + 4));
                if pci::legacy_read_u32(address, offset) != low || back_high != high {
                    return fail(function, "ReadBackDiffers", &originals, &touched);
                }
                used[used_count] = Window { base, limit: base + (bar.size - 1) };
                used_count += 1;
                placed[placed_count] = (function, base, bar.size, bar.kind == BarKind::Io);
                placed_count += 1;
                memory |= bar.kind != BarKind::Io;
            }
            let first = bars.iter().flatten().find(|bar| bar.kind != BarKind::Io);
            let (Some(first), true) = (first, memory) else {
                return fail(function, "NoMemoryBar", &originals, &touched);
            };
            // Memory decode only: I/O decode stays off whether or not an
            // I/O BAR was placed, and bus mastering stays off.
            let command = commands[usize::from(function)];
            pci::legacy_write_u16(address, 0x04, (command as u16) | 0x2);
            if pci::legacy_read_u32(address, 0x04) & 0x7 != 0x2 {
                return fail(function, "CommandReadBackDiffers", &originals, &touched);
            }
            let base = placement.address[usize::from(first.index)].unwrap_or(0);
            let end = base + (first.size - 1);
            let Some(aperture) = apertures
                .iter()
                .flatten()
                .find(|a| a.kind == ApertureKind::Memory && a.min <= base && end <= a.max)
                .copied()
            else {
                return fail(function, "BarOutsideHostBridge", &originals, &touched);
            };
            let Ok(register) = crate::bar_window::read_u32(config.hhdm, config.entries, base) else {
                return fail(function, "BarWindow", &originals, &touched);
            };
            assigned[count] = Some(Assigned { function, bar: usize::from(first.index), base, size: first.size, register, aperture });
            count += 1;
        }
        // Claim every placed BAR for its function. Placement already kept
        // clear of what the map holds, so a refusal is a broken invariant:
        // nothing of the card is kept.
        let mut leases = [None; ADDRESS_LEASES];
        for (index, &(function, base, size, io)) in placed[..placed_count].iter().enumerate() {
            let owner = PciLocation { segment: 0, bus: secondary, device: 0, function };
            // An I/O range the 16-bit port space cannot name is not
            // claimable, and so not kept.
            let resource = match (io, u16::try_from(base), u16::try_from(size)) {
                (false, ..) => Some(HardwareResource::Memory { base, length: size }),
                (true, Ok(base), Ok(length)) => Some(HardwareResource::IoPort { base, length }),
                (true, ..) => None,
            };
            match resource.map(|resource| addresses.claim(owner, resource)) {
                Some(Ok(lease)) => leases[index] = Some(lease),
                Some(Err(_)) | None => {
                    for lease in leases.iter_mut().filter_map(Option::take) {
                        let _ = addresses.release(lease);
                    }
                    return fail(function, "AddressClaimed", &originals, &touched);
                }
            }
        }
        Ok((assigned, count, leases))
    }

    /// The resource a lease in the address map stands for.
    fn claimed_range(addresses: &ResourceLedger<ADDRESS_CLAIMS>, lease: ResourceLease) -> Option<HardwareResource> {
        addresses.memory_of(lease).map(|(base, length)| HardwareResource::Memory { base, length })
    }

    /// Report which trusted driver, if any, the registry selects for a
    /// hot-added function by its exact identity (ADR-0315).
    fn report_driver_selection(config: &KernelPciConfig<'_>, bus: u8, function: u8) {
        use super::super::{select_driver, trusted_registry, DriverSelection, PciIdentity};
        let identity = PciIdentity::from_config_words(
            config.read_u32(0, bus, 0, function, 0x00),
            config.read_u32(0, bus, 0, function, 0x08),
            config.read_u32(0, bus, 0, function, 0x2c),
        );
        let selection = match select_driver(trusted_registry(), identity) {
            DriverSelection::NoTrustedDriver => "NoTrustedDriver",
            DriverSelection::AmbiguousRegistry => "AmbiguousRegistry",
            DriverSelection::Selected { .. } => "Selected",
        };
        serial::write_fmt(format_args!(
            "WOLFOS_PCIE_DRIVER bdf={bus:02x}:00.{function} vendor={:#06x} device={:#06x} class={:#04x}{:02x}{:02x} selection={selection} bound=0\n",
            identity.vendor_id, identity.device_id, identity.class, identity.subclass, identity.programming_interface,
        ));
    }

    /// The first memory BAR's base of function 0 on `bus`, if it has one.
    fn bar0_memory(config: &KernelPciConfig<'_>, bus: u8) -> Option<u64> {
        let low = config.read_u32(0, bus, 0, 0, 0x10);
        if low == u32::MAX || low & 1 != 0 {
            return None;
        }
        let high = if low & 0x6 == 0x4 { config.read_u32(0, bus, 0, 0, 0x14) } else { 0 };
        if high == u32::MAX {
            return None;
        }
        let base = (u64::from(high) << 32) | u64::from(low & !0xf);
        (base != 0).then_some(base)
    }

    /// Service every granted hot-plug slot on segment 0 for
    /// [`BUDGET_MS`], or until one slot has had a device added and then
    /// removed, every slot that held a stand-in claim was refused under
    /// it and removed once it was released, and every slot has stayed
    /// settled for [`SETTLE_MS`]. False only when an ECAM mapping could
    /// not be removed.
    pub(super) fn service_slots(
        config: &KernelPciConfig<'_>,
        grant_for: &impl Fn(u8) -> Option<NativeHotplugGrant>,
        apertures_for: &impl Fn(u8) -> Option<[Option<Aperture>; MAX_APERTURES]>,
    ) -> bool {
        if x86_64::instructions::interrupts::are_enabled() {
            serial::write_line("WOLFOS_PCIE_HOTPLUG refused=InterruptsEnabled slot_written=0");
            return true;
        }
        let mut ledger = ResourceLedger::<LEDGER_CLAIMS>::new();
        let mut addresses = ResourceLedger::<ADDRESS_CLAIMS>::new();
        let (mut address_claimed, mut address_released) = (0usize, 0usize);
        let mut slots: [Option<Serviced>; MAX_SLOTS] = Default::default();
        let mut count = 0usize;
        // Only the first empty slot with a power controller stands in for
        // a slot a surprise removal left held (ADR-0314); any other empty
        // slot starts unowned.
        let mut stale_given = false;
        for bus in 0..=u8::MAX {
            for device in 0..32u8 {
                if config.read_u32(0, bus, device, 0, 0x00) == u32::MAX {
                    continue;
                }
                if (config.read_u32(0, bus, device, 0, 0x0c) >> 16) & 0x7f != 1 {
                    continue;
                }
                let numbers = config.read_u32(0, bus, device, 0, 0x18);
                let secondary = ((numbers >> 8) & 0xff) as u8;
                let subordinate = ((numbers >> 16) & 0xff) as u8;
                if secondary <= bus || subordinate < secondary || grant_for(bus).is_none() || count == MAX_SLOTS {
                    continue;
                }
                let Ok(Some((pointer, sltcap))) = port_slot_capability(config, 0, bus, device, 0) else {
                    continue;
                };
                let (Ok(caps), Ok(control)) = (SlotCaps::from_sltcap(sltcap), u8::try_from(pointer + 0x18)) else {
                    continue;
                };
                if control > 0xfc {
                    continue;
                }
                let mut port = LegacySlot { port: PciAddress { bus, device, function: 0 }, control, written: 0 };
                let slot = Slot::new(caps, port.read());
                // A function already up at boot gets a stand-in claim, as a
                // driver bound to it would hold. An empty slot gets the DMA
                // domain a driver would still hold for the function 0 a
                // surprise removal took from it (ADR-0314).
                let owner = PciLocation { segment: 0, bus: secondary, device: 0, function: 0 };
                let lease = if slot.is_on() {
                    bar0_memory(config, secondary)
                        .and_then(|base| ledger.claim(owner, HardwareResource::Memory { base, length: 1 }).ok())
                } else if slot.has_power_controller() && !stale_given {
                    stale_given = true;
                    ledger.claim(owner, HardwareResource::DmaDomain { segment: 0, domain: STALE_DOMAIN }).ok()
                } else {
                    None
                };
                serial::write_fmt(format_args!(
                    "WOLFOS_PCIE_HOTPLUG_SLOT bdf={bus:02x}:{device:02x}.0 secondary={secondary} subordinate={subordinate} state={} owner_claim={}\n",
                    if slot.is_on() { "On" } else { "Off" },
                    u8::from(lease.is_some()),
                ));
                slots[count] = Some(Serviced {
                    port, secondary, subordinate, slot, lease, refused_owned: false, freed_removed: false, released: false,
                    addresses: [None; ADDRESS_LEASES],
                });
                count += 1;
            }
        }
        serial::write_fmt(format_args!("WOLFOS_PCIE_HOTPLUG ready slots={count}\n"));
        if count == 0 {
            return true;
        }
        legacy_pit::set(legacy_pit::MODE2_RATE, legacy_pit::divisor(1000));
        let (mut added, mut removed, mut cycled) = (0u32, 0u32, false);
        let mut seen_added = [false; MAX_SLOTS];
        let mut now = 0u64;
        let mut clock = true;
        let mut settle_until = None;
        while now < BUDGET_MS {
            if !legacy_pit::wait_periods(STEP_MS) {
                clock = false;
                break;
            }
            now += u64::from(STEP_MS);
            for (index, entry) in slots.iter_mut().enumerate() {
                let Some(serviced) = entry else { continue };
                let (bus, device) = (serviced.port.port.bus, serviced.port.port.device);
                let mut below = Below {
                    config,
                    ledger: &ledger,
                    port: serviced.port.port,
                    secondary: serviced.secondary,
                    subordinate: serviced.subordinate,
                    grant: grant_for(bus),
                };
                let report = serviced.slot.poll(&mut serviced.port, &mut below, now);
                if config.rolled_back() {
                    serial::write_line("WOLFOS_PCIE_HOTPLUG_ERROR mapping_rollback");
                    return false;
                }
                let Some(report) = report else { continue };
                match report {
                    SlotReport::Added(id) => {
                        added += 1;
                        seen_added[index] = true;
                        serial::write_fmt(format_args!(
                            "WOLFOS_PCIE_HOTPLUG bdf={bus:02x}:{device:02x}.0 event=Added id={id:#010x} t_ms={now}\n",
                        ));
                        let secondary = serviced.secondary;
                        let apertures = apertures_for(bus);
                        match assign(config, serviced.port.port, secondary, serviced.subordinate, apertures, &mut addresses) {
                            Ok((assigned, count, leases)) => {
                                let claimed = leases.iter().flatten().count();
                                address_claimed += claimed;
                                // The map refuses the same range to anyone else
                                // while the card owns it.
                                let first = leases.iter().flatten().next().copied();
                                let stranger = PciLocation { segment: 0, bus: secondary, device: 1, function: 0 };
                                let refused = match first.and_then(|lease| claimed_range(&addresses, lease)) {
                                    Some(resource) => match addresses.claim(stranger, resource) {
                                        Err(_) => true,
                                        // Never kept: a broken map is reported,
                                        // and the stray claim given back.
                                        Ok(stray) => {
                                            let _ = addresses.release(stray);
                                            false
                                        }
                                    },
                                    None => false,
                                };
                                serviced.addresses = leases;
                                serial::write_fmt(format_args!(
                                    "WOLFOS_PCIE_ADDRESS bdf={secondary:02x}:00.0 event=Claimed claims={claimed} overlap_refused={} live={}\n",
                                    u8::from(refused),
                                    addresses.address_ranges().count(),
                                ));
                                for a in assigned[..count].iter().flatten() {
                                    serial::write_fmt(format_args!(
                                        "WOLFOS_PCIE_RESOURCES bdf={secondary:02x}:00.{} bar={} base={:#x} size={:#x} host_aperture={:#x}-{:#x} decode=mem master=0 reg0={:#010x}\n",
                                        a.function, a.bar, a.base, a.size, a.aperture.min, a.aperture.max, a.register,
                                    ));
                                }
                                serial::write_fmt(format_args!(
                                    "WOLFOS_PCIE_RESOURCES bdf={secondary:02x}:00.0 functions={count}\n",
                                ));
                                // Each function with address space is matched
                                // against the trusted registry by its exact
                                // identity (ADR-0315). Selection never binds:
                                // binding stays with the authorized driver path.
                                for a in assigned[..count].iter().flatten() {
                                    report_driver_selection(config, secondary, a.function);
                                }
                                // Each function's capabilities and link
                                // against the slot's port (ADR-0318).
                                let port_express = super::function_capabilities(config, serviced.port.port)
                                    .ok()
                                    .and_then(|caps| caps.express);
                                for a in assigned[..count].iter().flatten() {
                                    let address = PciAddress { bus: secondary, device: 0, function: a.function };
                                    match super::function_capabilities(config, address) {
                                        Ok(caps) => super::print_capabilities(address, &caps, port_express.as_ref()),
                                        Err(error) => serial::write_fmt(format_args!(
                                            "WOLFOS_PCI_CAPS bdf={secondary:02x}:00.{} refused={error:?}\n",
                                            a.function,
                                        )),
                                    }
                                }
                            }
                            Err((function, reason)) => serial::write_fmt(format_args!(
                                "WOLFOS_PCIE_RESOURCES bdf={secondary:02x}:00.{function} refused={reason}\n",
                            )),
                        }
                        continue;
                    }
                    SlotReport::ReadyForRemoval => {
                        serviced.released |= seen_added[index];
                    }
                    SlotReport::Removed => {
                        removed += 1;
                        cycled |= seen_added[index];
                        serviced.freed_removed |= serviced.refused_owned && serviced.lease.is_none();
                        // The slot service reports Removed only once every
                        // function of the card reads absent, so its address
                        // space is free to give out again (ADR-0320).
                        let mut freed = 0usize;
                        for lease in serviced.addresses.iter_mut().filter_map(Option::take) {
                            freed += usize::from(addresses.release(lease).is_ok());
                        }
                        if freed != 0 {
                            address_released += freed;
                            serial::write_fmt(format_args!(
                                "WOLFOS_PCIE_ADDRESS bdf={:02x}:00.0 event=Released claims={freed} live={}\n",
                                serviced.secondary,
                                addresses.address_ranges().count(),
                            ));
                        }
                    }
                    _ => {}
                }
                serial::write_fmt(format_args!(
                    "WOLFOS_PCIE_HOTPLUG bdf={bus:02x}:{device:02x}.0 event={} t_ms={now}\n",
                    label(report),
                ));
                // The stand-in owner lets go only after the refusal, so the
                // next request finds the slot free.
                if matches!(report, SlotReport::RemoveRefused(Refusal::Owned) | SlotReport::InsertRefused(Refusal::Owned))
                    && let Some(lease) = serviced.lease.take()
                {
                    let released = ledger.release(lease).is_ok();
                    serviced.refused_owned = true;
                    serial::write_fmt(format_args!(
                        "WOLFOS_PCIE_HOTPLUG bdf={bus:02x}:{device:02x}.0 event=OwnerReleased released={} t_ms={now}\n",
                        u8::from(released),
                    ));
                }
            }
            let owners_done = slots.iter().flatten().all(|s| s.freed_removed || (s.lease.is_none() && !s.refused_owned));
            let any_claim = slots.iter().flatten().any(|s| s.refused_owned || s.lease.is_some());
            // Every slot without a power controller has had a card added
            // and released (ADR-0317).
            let surprise_done = slots.iter().flatten().all(|s| s.slot.has_power_controller() || s.released);
            if cycled && owners_done && any_claim && surprise_done
                && slots.iter().flatten().all(|s| s.slot.is_settled())
            {
                let until = *settle_until.get_or_insert(now + SETTLE_MS);
                if now >= until {
                    break;
                }
            } else {
                settle_until = None;
            }
        }
        legacy_pit::set(legacy_pit::MODE3_SQUARE, 0);
        let written: u32 = slots.iter().flatten().map(|s| s.port.written).sum();
        let owner_cycles = slots.iter().flatten().filter(|s| s.freed_removed).count();
        let released = slots.iter().flatten().filter(|s| s.released).count();
        serial::write_fmt(format_args!(
            "WOLFOS_PCIE_HOTPLUG done slots={count} added={added} removed={removed} cycled={} owner_cycles={owner_cycles} released={released} held={} clock={} t_ms={now} slot_written={written}\n",
            u8::from(cycled), u8::from(ledger.holder_below(0, 0, u8::MAX).is_some()), u8::from(clock),
        ));
        // Address space still owned is exactly what the cards still in
        // their slots decode (ADR-0320).
        let held: usize = slots.iter().flatten().map(|s| s.addresses.iter().flatten().count()).sum();
        serial::write_fmt(format_args!(
            "WOLFOS_PCIE_ADDRESS done claimed={address_claimed} released={address_released} live={} held_by_cards={held}\n",
            addresses.address_ranges().count(),
        ));
        true
    }
}

/// Result of the conventional nonzero-segment scan, including partial status.
pub(crate) struct NonzeroInventory {
    pub status: &'static str,
    pub stats: super::pci_segment_inventory::ScanStats,
    pub regions: usize,
}

/// Scan the nonzero segments covered by validated MCFG allocations.
/// This runs only after ACPI has proved ECAM clear of known owned MMIO.
/// No legacy CF8/CFC access, resource assignment or DMA authorisation.
pub(crate) fn report_nonzero_segments(
    hhdm: u64,
    entries: &[&Entry],
    mcfg: &McfgSummary,
    mut observe: impl FnMut(PciLocation),
) -> Result<NonzeroInventory, ()> {
    use super::pci_segment_inventory::{ConfigWords, ScanStats, Stop, scan};
    use super::pcie_acs::ExtConfigRead;

    // Bound the work even when firmware declares many populated buses.
    // A bounded/refused scan must not be presented as a complete inventory.
    const MAX_PROBES: usize = 65_536;
    const MAX_LOGGED: usize = 64;
    let declared = mcfg.regions().iter().filter(|region| region.segment != 0).count();
    let mut stats = ScanStats::default();
    let mut logged = 0usize;
    let result = scan(mcfg.regions(), MAX_PROBES, &mut stats,
        |loc| ecam_window::with_function(
            hhdm, entries, mcfg, loc.segment, loc.bus, loc.device, loc.function, |window| {
                let id = window.read_u32(0x00);
                if id as u16 == u16::MAX {
                    return None;
                }
                let command_status = window.read_u32(0x04);
                let class_revision = window.read_u32(0x08);
                let header = window.read_u32(0x0c);
                let id_after = window.read_u32(0x00);
                Some(ConfigWords { id, id_after, class_revision, header, command_status })
            }
        ),
        |record| {
            // The diagnostic log cap must not cap the caller's inventory.
            // scan calls this only after the ECAM window has been unmapped.
            observe(record.location);
            if logged >= MAX_LOGGED {
                return;
            }
            let loc = record.location;
            let words = record.words;
            serial::write_fmt(format_args!(
                "WOLFOS_PCI_SEGMENT_FUNCTION bdf={:04x}:{:02x}:{:02x}.{} id={:#010x} class_rev={:#010x} header={:#04x} bus_master={} readonly=1 dma_authorized=0\n",
                loc.segment, loc.bus, loc.device, loc.function, words.id, words.class_revision,
                (words.header >> 16) & 0xff, u8::from(words.command_status & 4 != 0),
            ));
            logged += 1;
        });
    let status = match &result {
        Ok(()) if declared == 0 => "none",
        Ok(()) => "complete",
        Err(Stop::Budget(_)) => "budget_exhausted",
        Err(Stop::Read(_, _)) => "read_refused",
        Err(Stop::InvalidSnapshot(_)) => "invalid_snapshot",
    };
    if let Err(ref stop) = result {
        serial::write_fmt(format_args!("WOLFOS_PCI_SEGMENT_SCAN_STOP reason={stop:?}\n"));
    }
    serial::write_fmt(format_args!(
        "WOLFOS_PCI_SEGMENT_INVENTORY status={status} scope=conventional regions={declared} completed={} probes={} functions={} logged={logged} readonly=1 dma_authorized=0\n",
        stats.regions_completed, stats.probes, stats.functions,
    ));
    // Same fatal rollback rule as the other ECAM diagnostics.
    if matches!(result, Err(Stop::Read(_, EcamError::Rollback))) {
        Err(())
    } else {
        Ok(NonzeroInventory { status, stats, regions: declared })
    }
}
