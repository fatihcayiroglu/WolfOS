//! The kernel's read-only [`PciConfigRead`] (ADR-0132): legacy
//! mechanism #1 for the first 256 bytes of segment 0, and the
//! read-only ECAM window (ADR-0128) for a port's extended space.
//! Nothing here writes a device register.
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
use super::PciLocation;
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
    mcfg: &'a McfgSummary,
    rollback: Cell<bool>,
}

impl<'a> KernelPciConfig<'a> {
    pub(crate) fn new(hhdm: u64, entries: &'a [&'a Entry], mcfg: &'a McfgSummary) -> Self {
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
        // Legacy mechanism #1 reaches segment 0 only; anything else
        // reads as absent, which the audit refuses.
        if segment != 0 || device >= 32 || function >= 8 || offset & 3 != 0 {
            return u32::MAX;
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
        match ecam_window::with_function(
            self.hhdm, self.entries, self.mcfg, segment, bus, device, function, check,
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

/// For every bridge in segment 0, print its slot's evidence (Presence
/// Detect State, Hot-Plug Capable, link) and what the removal check
/// (ADR-0196) decides for function 0 of device 0 on its secondary bus
/// (ADR-0239). The check gets a native hot-plug grant only for a port
/// under a host bridge whose `_OSC` was committed with native hot-plug
/// granted (ADR-0301); otherwise it cannot answer `Removed`. Boot
/// diagnostics only:
/// no driver instance is touched, nothing is torn down, and no Slot
/// Control or Slot Status bit is written. Returns `false` only when an
/// ECAM mapping could not be removed, which must stop the boot.
pub(crate) fn report_slot_removals(
    hhdm: u64,
    entries: &[&Entry],
    mcfg: &McfgSummary,
    committed: &[Option<crate::pci_osc::CommittedOsc>],
) -> bool {
    let config = KernelPciConfig::new(hhdm, entries, mcfg);
    // The grant of the one host bridge whose bus range holds `bus` on
    // segment 0, from a committed `_OSC` (ADR-0301). Two bridges claiming
    // the bus is ambiguous, so no grant.
    let grant_for = |bus: u8| {
        let mut covering = committed
            .iter()
            .flatten()
            .filter(|osc| osc.segment() == 0 && (osc.buses().0..=osc.buses().1).contains(&bus));
        match (covering.next(), covering.next()) {
            (Some(osc), None) => Some(super::group_audit::NativeHotplugGrant::from_committed_osc(osc)),
            _ => None,
        }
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
    true
}
