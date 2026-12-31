//! WolfDesktop with a USB controller (ADR-0474), a disk, an Ethernet
//! controller and a sound device at once, each behind Intel VT-d or AMD-Vi
//! (ADR-0475) in a domain of its own (ADR-0435). This is how a normal boot
//! ends (ADR-0473). A machine without such a unit, or whose unit's own
//! registers or firmware tables leave something the drivers need unmet
//! (ADR-0607), keeps every device as the firmware left it.
//!
//! `vtd_driver_proof` runs one driver behind the unit. Here every bus master
//! on bus 0 is stopped, the unit is claimed once and set up with nothing
//! attached (`protected_units`): every device's DMA is refused and, with an
//! empty remapping table, every interrupt. Then each device found is taken in turn, one
//! inside the other: a domain id and second-level tables of its own, its
//! frames mapped at addresses no other domain uses with the least access
//! each needs, the driver binding gate's evidence read back from the unit,
//! and only then bus mastering. Inside the last of them the desktop runs.
//!
//! In the proof's flavor, on the way out, each device, still running, is aimed at RAM no domain
//! maps, at an address of the device outside it, whose domain is still live,
//! and at a buffer just revoked. The unit must refuse each, which the memory
//! aimed at shows, and where the unit is known to record what it refuses, a
//! record of just that. Then,
//! in both, the device is stopped, its mappings revoked, its domain detached and its
//! frames returned; last the unit itself is shut down.
//!
//! A device that is absent, that firmware does not put behind the unit, or
//! that its driver refuses is left out and the desktop runs without it. What
//! could not be proven quiet keeps its frames, and nothing is attached after
//! it.

use core::cell::{Cell, RefCell};
use core::ptr::NonNull;
use core::sync::atomic::{AtomicUsize, Ordering};
use limine::memmap::Entry;
use wolfos_model::{audio_route::Route, audio_service, machine_check, net_service};

use crate::acpi_tables::{McfgSummary, TranslatedEndpoint};
use crate::driver_security::kernel_pci_config::KernelPciConfig;
use crate::driver_security::{PciLocation, audit_alone_below_port};
use crate::ecam_window::{self, AcsEnabled, EcamError};
use crate::desktop_disk;
use crate::device_bell;
use crate::dma_protection::{
    DetachTarget, DmaDomain, DmaMappingLease, DmaPermissions, DomainIdAllocator, InvalidationCompletion, RetiredDomainId,
};
use crate::driver_security::DmaIsolationEvidence;
use crate::ioapic_probe::{map_device_page, unmap_device_page};
use crate::iommu_backend::{DeclaredUnit, DmaAccess, DmaPageTables, IommuMmioWindow, PciFunction, PinnedTableFrames};
use crate::pci::{self, PciAddress, config_snapshot};
use crate::qemu_pci_write::config_write_u16;
use crate::protected_units::{self as units, Remapper};
use crate::vtd_isolation_probe as probe;
use crate::vtd_unit::{
    CANARY, IOVA_WIDTH, MARK, Mapped, PAGE, PAGE_BYTES, SECOND_LEVEL_PAGES, agrees, complete, page_bytes, revoke,
    source_id,
};
use crate::{ahci_iommu_smoke as ahci, e1000e_smoke as nic, nvme_iommu_smoke as nvme};
use crate::{desktop_session, entropy_seed, net_device, net_route, pmm, serial, usb_host, wolffs};
use crate::wolfaudio_hda_smoke::translated as hda;

pub(crate) const TAG: &str = "DEVICES";
/// The unit's register pages, apart from every driver's own slots.
const IOMMU_SLOT: u64 = 0x0000_4000_0058_0000;
/// 256 GiB: above any RAM QEMU gives this flavor, so an address used by
/// mistake as physical could never alias a frame. Each device's addresses
/// start a GiB after the one's before it.
const IOVA_BASE: u64 = 0x0000_0040_0000_0000;
const IOVA_STEP: u64 = 1 << 30;
/// Devices attached at once.
pub(crate) const SLOTS: usize = 4;

/// Whose remapping unit it is.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Family {
    Vtd,
    AmdVi,
}

/// What firmware says of the unit and the functions behind it, recorded on
/// the boot CPU during ACPI discovery and read there once.
struct Firmware {
    unit: Result<(Family, u64, u8), &'static str>,
    endpoints: [Option<TranslatedEndpoint>; KINDS.len()],
    /// For each endpoint below a bridge, the root port above it, once
    /// `prove_paths` has turned its ACS controls on and audited the path
    /// (ADR-0608). An endpoint below a bridge without one is not used.
    ports: [Option<PciAddress>; KINDS.len()],
    /// The bus-0 functions that unit translates, a bit for each function of
    /// each device (ADR-0607).
    covered: [u8; 32],
}
static mut FIRMWARE: Firmware = Firmware {
    unit: Err("no_single_remapping_unit"),
    endpoints: [None; KINDS.len()],
    ports: [None; KINDS.len()],
    covered: [0; 32],
};

/// Display adapters whose picture comes from their own memory, so that the
/// unit refusing them every DMA leaves the screen as it is: QEMU's Bochs
/// display (1234:1111), the one tried. Any other display the unit translates
/// may fetch its picture by DMA, as an integrated GPU does, and would go dark.
const DISPLAYS_WITHOUT_DMA: [u32; 1] = [0x1111_1234];
/// How many kinds of device the desktop drives.
pub(crate) const KINDS_COUNT: usize = KINDS.len();
const KINDS: [(&str, u32); 5] = [
    (Usb::NAME, Usb::CLASS),
    (Nvme::NAME, Nvme::CLASS),
    (Ahci::NAME, Ahci::CLASS),
    (Ethernet::NAME, Ethernet::CLASS),
    (Sound::NAME, Sound::CLASS),
];

/// Each device, before it is let go, has to be refused what is not its own.
const REFUSALS: bool = cfg!(feature = "protected-desktop-smoke");

/// ACPI discovery: the remapping unit of this machine the desktop is to use.
/// Whoever made the machine, the unit's own registers decide later whether
/// it is (ADR-0607). Memory the firmware reserves for the DMA of a device it
/// translates is not mapped by any driver here, so such a unit is left alone.
pub(crate) fn record_unit(family: Family, base: u64, width: u8, reserved: usize) {
    // SAFETY: boot CPU only, before `run`; no reference is held.
    let known = unsafe { (*(&raw const FIRMWARE)).unit };
    let unit = if known.is_ok_and(|(other, ..)| other != family) {
        Err("units_of_two_makers")
    } else if reserved != 0 {
        Err("firmware_reserves_dma_memory")
    } else {
        Ok((family, base, width))
    };
    // SAFETY: as above.
    unsafe { (*(&raw mut FIRMWARE)).unit = unit };
}

/// ACPI discovery: no unit of this machine is used, and why (ADR-0607).
pub(crate) fn refuse_unit(why: &'static str) {
    // SAFETY: as in `record_unit`.
    unsafe { (*(&raw mut FIRMWARE)).unit = Err(why) };
}

/// The unit counts of the DMAR and IVRS tables, `None` for a table that is
/// not there (ADR-0600).
static mut TABLES: (Option<usize>, Option<usize>) = (None, None);
/// What the desktop tells about the unit, once `round` has decided.
static mut STATUS: Option<(machine_check::Facts, machine_check::Status)> = None;

/// ACPI discovery: how many units each kind of table declares.
pub(crate) fn record_tables(dmar: Option<usize>, ivrs: Option<usize>) {
    // SAFETY: boot CPU only, during ACPI discovery.
    unsafe { TABLES = (dmar, ivrs) };
}

/// Whether the machine's devices are behind a unit WolfOS drives, and if
/// not why, as `round` found it.
pub(crate) fn status() -> Option<(machine_check::Facts, machine_check::Status)> {
    // SAFETY: boot CPU only; written before the desktop starts.
    unsafe { STATUS }
}

/// The facts the status is decided from.
fn facts(refusal: Option<&'static str>) -> machine_check::Facts {
    use core::arch::x86_64::__cpuid;
    let leaf0 = __cpuid(0);
    let mut vendor = [0u8; 12];
    vendor[..4].copy_from_slice(&leaf0.ebx.to_le_bytes());
    vendor[4..8].copy_from_slice(&leaf0.edx.to_le_bytes());
    vendor[8..].copy_from_slice(&leaf0.ecx.to_le_bytes());
    let cpu = machine_check::CpuMaker::of(&vendor);
    let leaf1 = __cpuid(1);
    let extended = (__cpuid(0x8000_0000).eax >= 0x8000_0001).then(|| __cpuid(0x8000_0001).ecx);
    // VMX is leaf 1 ECX bit 5; SVM is leaf 0x80000001 ECX bit 2.
    let virtualization = match cpu {
        machine_check::CpuMaker::Intel => leaf1.ecx & (1 << 5) != 0,
        machine_check::CpuMaker::Amd => extended.is_some_and(|ecx| ecx & (1 << 2) != 0),
        machine_check::CpuMaker::Other => false,
    };
    let hypervisor = (leaf1.ecx & (1 << 31) != 0).then(|| {
        let leaf = __cpuid(0x4000_0000);
        let mut signature = [0u8; 12];
        signature[..4].copy_from_slice(&leaf.ebx.to_le_bytes());
        signature[4..8].copy_from_slice(&leaf.ecx.to_le_bytes());
        signature[8..].copy_from_slice(&leaf.edx.to_le_bytes());
        machine_check::Hypervisor::of(&signature)
    });
    // SAFETY: boot CPU only; ACPI discovery is over.
    let (dmar_units, ivrs_units) = unsafe { TABLES };
    machine_check::Facts { cpu, virtualization, hypervisor, dmar_units, ivrs_units, refusal }
}

/// Decide and log the unit's status.
fn decide(refusal: Option<&'static str>, usable: bool) {
    let facts = facts(refusal);
    let status = machine_check::classify(&facts, usable);
    serial::write_fmt(format_args!(
        "WOLFOS_IOMMU_STATUS kind={} detail={} cpu={} virtualization={} hypervisor={} dmar_units={} ivrs_units={}\n",
        status.kind.code(),
        status.detail,
        facts.cpu.name(),
        u8::from(facts.virtualization),
        facts.hypervisor.map_or("none", machine_check::Hypervisor::name),
        facts.dmar_units.map_or(-1, |n| n as i64),
        facts.ivrs_units.map_or(-1, |n| n as i64),
    ));
    // SAFETY: boot CPU only, before the desktop starts.
    unsafe { STATUS = Some((facts, status)) };
}

/// Whether a device is attached now: it has to be let go before the machine
/// stops or starts again.
pub(crate) fn attached() -> bool {
    ATTACHED.load(Ordering::Relaxed) != 0
}
static ATTACHED: AtomicUsize = AtomicUsize::new(0);

/// ACPI discovery: for each device there is a driver for, the endpoint
/// `resolve` finds the unit translates.
pub(crate) fn record_covered(covered: impl Fn(PciAddress) -> bool) {
    let mut bits = [0u8; 32];
    pci::for_each_on_bus0(|address, _, _| {
        if covered(address) {
            bits[usize::from(address.device)] |= 1 << address.function;
        }
    });
    // SAFETY: as in `record_unit`.
    unsafe { (*(&raw mut FIRMWARE)).covered = bits };
}

/// Whether the recorded unit translates a bus-0 function.
fn covers(firmware: &Firmware, address: PciAddress) -> bool {
    address.bus == 0 && firmware.covered[usize::from(address.device) & 31] & 1 << (address.function & 7) != 0
}

/// A display the unit would cut off from its picture, if there is one.
fn dark_display(firmware: &Firmware) -> bool {
    let mut dark = false;
    pci::for_each_on_bus0(|address, identity, class| {
        dark |= class >> 16 == 0x03 && covers(firmware, address) && !DISPLAYS_WITHOUT_DMA.contains(&identity);
    });
    dark
}

/// ACPI discovery: the one function of each kind on any bus, and the unit's
/// claim on it. One below a bridge is used only once `prove_paths` has
/// proven its path (ADR-0608).
pub(crate) fn record_endpoints(resolve: impl Fn(PciAddress) -> Option<TranslatedEndpoint>) {
    let mut found = [(None, 0usize); KINDS.len()];
    pci::for_each_function(|address| {
        let class = pci::config_read_u32(address, 0x08) >> 8;
        if let Some(index) = KINDS.iter().position(|(_, kind)| *kind == class) {
            found[index] = (Some(address), found[index].1 + 1);
        }
    });
    for (index, (name, _)) in KINDS.into_iter().enumerate() {
        let function = match found[index] {
            (Some(function), 1) => function,
            (None, _) => continue,
            _ => {
                serial::write_fmt(format_args!("WOLFOS_DEVICE_LEFT_OUT name={name} reason=several_of_this_kind\n"));
                continue;
            }
        };
        let endpoint = resolve(function);
        if endpoint.is_none() {
            crate::device_watch::note(wolfos_model::usb_ledger::What::Driver(name), "not_behind_the_unit");
            serial::write_fmt(format_args!("WOLFOS_DEVICE_LEFT_OUT name={name} reason=not_behind_the_unit\n"));
        }
        // SAFETY: as in `record_unit`.
        unsafe { (*(&raw mut FIRMWARE)).endpoints[index] = endpoint };
    }
}

/// After MCFG is approved, on the boot CPU with interrupts off: each
/// recorded device below a bridge is kept only if it sits alone right below
/// a bus-0 root port, whose ACS controls WolfOS turns on and reads back,
/// and the path audit then passes (ADR-0608). False only when an ECAM
/// mapping could not be taken down, which must stop the boot.
pub(crate) fn prove_paths(hhdm: u64, entries: &[&Entry], mcfg: Option<&McfgSummary>) -> bool {
    // SAFETY: as in `record_unit`.
    if unsafe { (*(&raw const FIRMWARE)).unit.is_err() } {
        // No device is driven: no port is touched.
        return true;
    }
    for (index, (name, _)) in KINDS.into_iter().enumerate() {
        // SAFETY: as in `record_unit`.
        let recorded = unsafe { (*(&raw const FIRMWARE)).endpoints[index] };
        let Some(endpoint) = recorded.filter(|endpoint| endpoint.bus() != 0) else { continue };
        let at = PciAddress { bus: endpoint.bus(), device: endpoint.device(), function: endpoint.function() };
        let why = match below_port(hhdm, entries, mcfg, at) {
            Ok((port, enabled)) => {
                serial::write_fmt(format_args!(
                    "WOLFOS_DEVICE_BELOW_PORT name={name} bdf={:02x}:{:02x}.{} port={:02x}:{:02x}.{} acs={}\n",
                    at.bus, at.device, at.function, port.bus, port.device, port.function,
                    if enabled == AcsEnabled::Written { "turned_on" } else { "already_on" },
                ));
                // SAFETY: as in `record_unit`.
                unsafe { (*(&raw mut FIRMWARE)).ports[index] = Some(port) };
                continue;
            }
            Err(Stop::Rollback) => return false,
            Err(Stop::Refused(why)) => why,
        };
        // SAFETY: as in `record_unit`.
        unsafe { (*(&raw mut FIRMWARE)).endpoints[index] = None };
        crate::device_watch::note(wolfos_model::usb_ledger::What::Driver(name), why);
        serial::write_fmt(format_args!("WOLFOS_DEVICE_LEFT_OUT name={name} reason={why}\n"));
    }
    true
}

enum Stop {
    Refused(&'static str),
    Rollback,
}

/// The bus-0 root port right above `at`, with its ACS controls on, and the
/// path below it audited.
fn below_port(
    hhdm: u64,
    entries: &[&Entry],
    mcfg: Option<&McfgSummary>,
    at: PciAddress,
) -> Result<(PciAddress, AcsEnabled), Stop> {
    let mcfg = mcfg.ok_or(Stop::Refused("no_ecam"))?;
    let (mut above, mut forwarding) = (None, 0);
    pci::for_each_on_bus0(|address, _, class| {
        if class >> 8 != 0x06_04 {
            return;
        }
        let buses = pci::legacy_read_u32(address, 0x18);
        let (secondary, subordinate) = ((buses >> 8) as u8, (buses >> 16) as u8);
        if (secondary..=subordinate).contains(&at.bus) {
            above = Some((address, secondary == at.bus && subordinate == at.bus));
            forwarding += 1;
        }
    });
    let port = match (above, forwarding) {
        (Some((port, true)), 1) => port,
        (Some((_, false)), 1) => return Err(Stop::Refused("behind_a_switch")),
        (None, _) => return Err(Stop::Refused("no_bus0_bridge_above")),
        _ => return Err(Stop::Refused("bridges_overlap")),
    };
    let ecam = |error| if error == EcamError::Rollback { Stop::Rollback } else { Stop::Refused("ecam_refused") };
    let enabled = ecam_window::enable_root_port_acs(hhdm, entries, mcfg, port.bus, port.device, port.function)
        .map_err(ecam)?
        .map_err(Stop::Refused)?;
    let config = KernelPciConfig::new(hhdm, entries, mcfg);
    let location = PciLocation { segment: 0, bus: at.bus, device: at.device, function: at.function };
    let audited = audit_alone_below_port(&config, location);
    if config.rolled_back() {
        return Err(Stop::Rollback);
    }
    audited.map_err(Stop::Refused)?;
    Ok((port, enabled))
}

/// Have the live device write to one address; 0 when it says it did.
type Aim<'a> = &'a mut dyn FnMut(u64) -> Result<u16, &'static str>;
pub(crate) type Outcome = Result<(), &'static str>;

/// What the session needs of one driver besides running it.
trait Driver<const N: usize> {
    const NAME: &'static str;
    const CLASS: u32;
    /// The command register, and its bits for an enabled device.
    const COMMAND: (u8, u16);
    const ACCESS: [(bool, bool); N];
    /// The frames a good read and the revoked read land in.
    const READ_TARGET: usize;
    const REVOKED: usize;
    type Frames;
    fn allocate(hhdm: u64) -> Option<Self::Frames>;
    fn release(frames: &mut Self::Frames) -> bool;
    fn phys(frames: &Self::Frames) -> [u64; N];
    fn set_dma(frames: &mut Self::Frames, addresses: [u64; N]);
    fn page(frames: &Self::Frames, role: usize) -> &'static mut [u8; PAGE_BYTES];
    fn register_pages(config: &[u8; 256]) -> Result<([(u64, u64); 4], usize), &'static str>;
    fn check_read(frames: &Self::Frames, role: usize) -> Outcome;
    fn quiesce(function: PciAddress, original_command: u16) -> bool;
}

macro_rules! driver {
    ($name:ident, $module:ident) => {
        struct $name;
        // The kind's list above needs these where no frame count is known.
        impl $name {
            const NAME: &'static str = $module::NAME;
            const CLASS: u32 = $module::CLASS;
        }
        impl Driver<{ $module::FRAMES }> for $name {
            const NAME: &'static str = $module::NAME;
            const CLASS: u32 = $module::CLASS;
            const COMMAND: (u8, u16) = (
                $module::PCI_COMMAND,
                $module::COMMAND_MEMORY | $module::COMMAND_BUS_MASTER | $module::COMMAND_INTX_DISABLE,
            );
            const ACCESS: [(bool, bool); $module::FRAMES] = $module::ROLE_ACCESS;
            const READ_TARGET: usize = $module::READ_TARGET;
            const REVOKED: usize = $module::REVOKED;
            type Frames = $module::Frames;
            fn allocate(hhdm: u64) -> Option<Self::Frames> {
                $module::Frames::allocate(hhdm)
            }
            fn release(frames: &mut Self::Frames) -> bool {
                frames.release()
            }
            fn phys(frames: &Self::Frames) -> [u64; $module::FRAMES] {
                frames.phys
            }
            fn set_dma(frames: &mut Self::Frames, addresses: [u64; $module::FRAMES]) {
                frames.dma = addresses;
            }
            fn page(frames: &Self::Frames, role: usize) -> &'static mut [u8; PAGE_BYTES] {
                frames.page(role)
            }
            fn register_pages(config: &[u8; 256]) -> Result<([(u64, u64); 4], usize), &'static str> {
                $module::register_pages(config)
            }
            fn check_read(frames: &Self::Frames, role: usize) -> Outcome {
                $module::check_read(frames, role)
            }
            fn quiesce(function: PciAddress, original_command: u16) -> bool {
                $module::quiesce(function, original_command)
            }
        }
    };
}
driver!(Usb, usb_host);
driver!(Nvme, nvme);
driver!(Ahci, ahci);
driver!(Ethernet, nic);
driver!(Sound, hda);

/// The unit and what its producers check, lent for one step at a time: the
/// desktop and the other devices run between a device's steps.
struct Live<'a> {
    unit: &'a mut dyn Remapper,
    ids: DomainIdAllocator<SLOTS>,
}

struct Host<'a> {
    hhdm: u64,
    entries: &'a [&'a Entry],
    declared: DeclaredUnit,
    canary: u64,
    tables: &'a Cell<usize>,
    endpoints: &'a [Option<TranslatedEndpoint>; KINDS.len()],
    ports: &'a [Option<PciAddress>; KINDS.len()],
    live: RefCell<Live<'a>>,
    /// Devices attached now, and in all.
    attached: Cell<usize>,
    served: Cell<usize>,
    /// An address of the innermost attached device, and the frame there.
    neighbour: Cell<Option<(u64, u64)>>,
    /// Something could not be proven quiet.
    stuck: Cell<bool>,
}

/// A device's one interrupt message (ADR-0508).
#[derive(Clone, Copy)]
struct Bell {
    which: device_bell::Of,
    way: device_bell::Way,
}

/// The denied writes of one device, for its line.
#[derive(Default)]
struct Denied {
    neighbour: bool,
    overflow: bool,
    /// How many of them the unit recorded.
    records: usize,
}

/// End the ledger; its large copies are gone again on return.
#[inline(never)]
fn retire<const N: usize>(domain: &mut Option<DmaDomain<N>>) -> Result<RetiredDomainId, &'static str> {
    domain.take().ok_or("ledger_new")?.retire().map_err(|_| "ledger_retire")
}

/// How many frames the device may only read, only write, or both.
fn kinds(access: &[(bool, bool)]) -> (usize, usize, usize) {
    let count = |kind: (bool, bool)| access.iter().filter(|&&frame| frame == kind).count();
    (count((true, false)), count((false, true)), count((true, true)))
}

impl Host<'_> {
    /// The recorded device of a kind, and the root port above it if it
    /// sits below one. One below a bridge with no proven port is not there.
    fn endpoint(&self, name: &str) -> Option<(TranslatedEndpoint, Option<PciAddress>)> {
        let index = KINDS.iter().position(|(kind, _)| *kind == name)?;
        let endpoint = self.endpoints[index]?;
        let port = self.ports[index];
        (endpoint.bus() == 0 || port.is_some()).then_some((endpoint, port))
    }

    /// Aim `aim`'s device at `target`: the unit must refuse the write and,
    /// if it is one that records what it refuses, record it against `device`.
    /// The caller sees to the memory that was aimed at.
    fn denied(&self, aim: Aim<'_>, target: u64, device: PciFunction, denied: &mut Denied, probe: &str) -> Outcome {
        aim(target)?;
        let live = &mut *self.live.borrow_mut();
        if !live.unit.records_refusals() && live.unit.clean()? {
            return Ok(());
        }
        let fault = live.unit.take_fault()?;
        denied.overflow |= fault.overflow;
        denied.records += 1;
        if fault.is_denied_write(target, device) {
            return Ok(());
        }
        serial::write_fmt(format_args!(
            "WOLFOS_DEVICE_FAULT_MISMATCH probe={probe} address={:#x} sid={:#x} reason={} read={}\n",
            fault.address, fault.source_id, fault.reason, u8::from(fault.read),
        ));
        Err("fault_mismatch")
    }

    /// `serve` with the one `D` on bus 0 attached: it is given the driver's
    /// frames and, once the desktop is over, runs the probes it is passed.
    fn attach<D: Driver<N>, const N: usize>(
        &self,
        serve: impl FnOnce(&D::Frames, &dyn Fn(Aim<'_>) -> Outcome) -> Outcome,
    ) -> Outcome {
        let (endpoint, port) = self.endpoint(D::NAME).ok_or("not_present")?;
        if self.stuck.get() {
            return Err("another_device_not_quiet");
        }
        let function = PciAddress { bus: endpoint.bus(), device: endpoint.device(), function: endpoint.function() };
        if endpoint.unit_base() != self.declared.register_base
            || endpoint.segment() != self.declared.segment
            || pci::config_read_u32(function, 0x08) >> 8 != D::CLASS
        {
            return Err("not_the_recorded_function");
        }
        let config = config_snapshot(function);
        let command = u16::from_le_bytes([config[4], config[5]]);
        if command & nvme::COMMAND_BUS_MASTER != 0 {
            return Err("bus_master_came_back");
        }
        let (registers, count) = D::register_pages(&config)?;
        let registers = &registers[..count];
        for (index, &(slot, base)) in registers.iter().enumerate() {
            if let Err(why) = map_page(self.hhdm, self.entries, slot, base, self.tables) {
                let _ = self.unmap(&registers[..index]);
                return Err(why);
            }
        }
        let Some(mut frames) = D::allocate(self.hhdm) else {
            let _ = self.unmap(registers);
            return Err("frame_allocation_failed");
        };
        crate::device_watch::claim(function, D::NAME, true);
        let (outcome, quiet) = self.domain::<D, N>(&endpoint, (function, port), command, &mut frames, serve);
        if quiet {
            crate::device_watch::release(function);
        }
        // Memory the device might still reach is kept, never freed, and its
        // registers stay mapped with it.
        if !quiet {
            self.stuck.set(true);
            return outcome.and(Err("device_not_quiet"));
        }
        let returned = D::release(&mut frames);
        let unmapped = self.unmap(registers);
        outcome?;
        if !returned {
            return Err("frames_not_returned");
        }
        if !unmapped { Err("unmap_failed") } else { Ok(()) }
    }

    fn unmap(&self, registers: &[(u64, u64)]) -> bool {
        registers.iter().rev().fold(true, |ok, &(slot, base)| unmap_page(self.hhdm, slot, base) & ok)
    }

    /// Write a new ledger to `at`; what its tables are to be pinned for.
    #[inline(never)]
    fn new_domain<const N: usize>(
        &self,
        endpoint: &TranslatedEndpoint,
        at: &mut Option<DmaDomain<N>>,
    ) -> Result<DetachTarget, &'static str> {
        let lease = self.live.borrow_mut().ids.allocate().map_err(|_| "domain_id_lease")?;
        let domain = DmaDomain::<N>::new(endpoint, lease, IOVA_WIDTH).map_err(|_| "ledger_new")?;
        Ok(at.insert(domain).detach_target())
    }

    /// The device's whole time in its domain. The second value says that
    /// nothing of it is left: no bus mastering, no mapping, no context entry.
    fn domain<D: Driver<N>, const N: usize>(
        &self,
        endpoint: &TranslatedEndpoint,
        (function, port): (PciAddress, Option<PciAddress>),
        command: u16,
        frames: &mut D::Frames,
        serve: impl FnOnce(&D::Frames, &dyn Fn(Aim<'_>) -> Outcome) -> Outcome,
    ) -> (Outcome, bool) {
        let device = PciFunction {
            segment: self.declared.segment,
            bus: function.bus,
            device: function.device,
            function: function.function,
        };
        let slot = self.attached.get();
        let mapped = Mapped { phys: D::phys(frames), base: IOVA_BASE + slot as u64 * IOVA_STEP, access: D::ACCESS };

        // Nothing is published yet: a refusal here leaves nothing behind but
        // a domain id, which only a detached domain may return.
        // The ledger is large, so it is written where it stays: this frame
        // is there for as long as the desktop runs.
        let ledger = RefCell::new((None::<DmaDomain<N>>, [None::<DmaMappingLease>; N]));
        let made = self.new_domain(endpoint, &mut ledger.borrow_mut().0).and_then(|target| {
            let tables = PinnedTableFrames::<SECOND_LEVEL_PAGES>::acquire(&mut pmm::KernelFrames, target)
                .map_err(|_| "second_level_frames")?;
            Ok((target, tables))
        });
        let (target, mut second_level) = match made {
            Ok(made) => made,
            Err(why) => return (Err(why), true),
        };
        let id = target.domain_id();
        let level = *second_level.physical();
        let mut pages = second_level.pages_mut();
        let width = self.declared.physical_address_width;
        let format = self.live.borrow().unit.format();
        let tables = match DmaPageTables::pinned(format, device, &mut pages, width) {
            Ok(tables) if tables.pinned_for() == Some(target) => tables,
            _ => return (Err("page_tables_new"), true),
        };
        let root = tables.root_address();
        // The probes run inside `serve`, between the steps before and after.
        let tables = RefCell::new(tables);
        let denied = RefCell::new(Denied::default());

        let entered = (|| {
            let (domain, leases) = &mut *ledger.borrow_mut();
            let domain = domain.as_mut().ok_or("ledger_new")?;
            let tables = &mut *tables.borrow_mut();
            let live = &mut *self.live.borrow_mut();
            live.unit.attach(device, target, root)?;
            for role in 0..N {
                let (device_read, device_write) = mapped.access[role];
                let (lease, publish) = domain
                    .map(mapped.iova(role), mapped.phys[role], PAGE, DmaPermissions { device_read, device_write })
                    .map_err(|_| "ledger_map")?;
                leases[role] = Some(lease);
                let done = complete(domain, publish, tables, |applied| live.unit.flush(applied))?;
                if done != InvalidationCompletion::Published {
                    return Err("publish_record_mismatch");
                }
            }
            for role in 0..N {
                agrees(domain, tables, device, &mapped, role, true)?;
            }
            // Neither RAM nor another device's address means anything here.
            for address in [Some(self.canary), self.neighbour.get().map(|(address, _)| address)].into_iter().flatten() {
                for access in [DmaAccess::DeviceRead, DmaAccess::DeviceWrite] {
                    if tables.translate(device, address, access).map_err(|_| "translate_failed")?.is_some() {
                        return Err("foreign_address_translatable");
                    }
                }
            }
            // The point a loader would bind: every property read from the unit.
            if root != level[0] {
                return Err("page_tables_root_mismatch");
            }
            let evidence = live.unit.observe(device, id, &level)?;
            if !evidence.permits_dma() {
                serial::write_fmt(format_args!(
                    "WOLFOS_DEVICE_NOT_ISOLATED name={} isolation={} missing={}\n",
                    D::NAME, probe::text(&probe::digits(evidence)), evidence.first_missing().unwrap_or("none"),
                ));
                return Err("isolation_evidence");
            }
            Ok(evidence)
        })();

        let mut bell = None;
        let outcome = entered.and_then(|evidence: DmaIsolationEvidence| {
            D::set_dma(frames, core::array::from_fn(|role| mapped.iova(role)));
            let (read_only, write_only, read_write) = kinds(&mapped.access);
            serial::write_fmt(format_args!(
                "WOLFOS_DEVICE_ATTACHED name={} bdf={:02x}:{:02x}.{} sid={:#06x} domain={id} iova_base={:#x} mapped={N} read_only={read_only} write_only={write_only} read_write={read_write} isolation={} permits=1\n",
                D::NAME, function.bus, function.device, function.function, source_id(device), mapped.base,
                probe::text(&probe::digits(evidence)),
            ));
            let outside = self.neighbour.replace(Some((mapped.iova(D::REVOKED), mapped.phys[D::REVOKED])));
            self.attached.set(slot + 1);
            ATTACHED.store(slot + 1, Ordering::Relaxed);
            // The root port above passes the device's requests on to the
            // unit only now, and only for as long as it is driven (ADR-0608).
            if let Some(port) = port {
                pci::bridge_forwarding(port, true)?;
            }
            let (register, on) = D::COMMAND;
            config_write_u16(function, register, command | on);
            let frames = &*frames;
            let probes = |aim: Aim<'_>| {
                if !self.live.borrow_mut().unit.clean()? {
                    return Err("fault_during_the_desktop");
                }
                if !REFUSALS {
                    return Ok(());
                }
                let mut denied = denied.borrow_mut();
                self.denied(aim, self.canary, device, &mut denied, "unmapped")?;
                if page_bytes(self.hhdm, self.canary).iter().any(|byte| *byte != CANARY) {
                    return Err("canary_written");
                }
                // That device is idle by now, and the frame is there for this.
                if let Some((address, frame)) = outside {
                    page_bytes(self.hhdm, frame).fill(MARK);
                    self.denied(aim, address, device, &mut denied, "neighbour")?;
                    if page_bytes(self.hhdm, frame).iter().any(|byte| *byte != MARK) {
                        return Err("neighbour_written");
                    }
                    denied.neighbour = true;
                }
                D::page(frames, D::READ_TARGET).fill(MARK);
                if aim(mapped.iova(D::READ_TARGET))? != 0 {
                    return Err("device_failed_after_fault");
                }
                D::check_read(frames, D::READ_TARGET).map_err(|_| "read_after_fault_mismatch")?;
                {
                    let (domain, leases) = &mut *ledger.borrow_mut();
                    let domain = domain.as_mut().ok_or("ledger_new")?;
                    let tables = &mut *tables.borrow_mut();
                    let live = &mut *self.live.borrow_mut();
                    revoke(domain, tables, leases, &mapped, D::REVOKED, |applied| live.unit.flush(applied))?;
                    agrees(domain, tables, device, &mapped, D::REVOKED, false)?;
                }
                D::page(frames, D::REVOKED).fill(MARK);
                self.denied(aim, mapped.iova(D::REVOKED), device, &mut denied, "revoked")?;
                if D::page(frames, D::REVOKED).iter().any(|byte| *byte != MARK) {
                    return Err("revoked_frame_written");
                }
                Ok(())
            };
            // Before the driver starts, which then has the device send it. The
            // one without looks after its device at each tick instead.
            self.let_ring::<D, N>(device, function, slot, (id, &level), &mut bell)?;
            let served = serve(frames, &probes);
            self.neighbour.set(outside);
            self.attached.set(slot);
            ATTACHED.store(slot, Ordering::Relaxed);
            served
        });

        // Whatever happened, the device stops before its translations go.
        let stopped = D::quiesce(function, command) && port.is_none_or(|port| pci::bridge_forwarding(port, false).is_ok());
        let mut tables = tables.into_inner();
        let left = (|| {
            if !stopped {
                return Err("device_not_stopped");
            }
            if let Some(bell) = bell {
                self.hush(bell, device, function, slot)?;
            }
            let live = &mut *self.live.borrow_mut();
            // A failed driver may have left a fault; it must not be taken
            // for another device's.
            let clean = live.unit.clean()?;
            if !clean {
                let fault = live.unit.take_fault()?;
                serial::write_fmt(format_args!(
                    "WOLFOS_DEVICE_FAULT name={} address={:#x} sid={:#x} reason={} read={}\n",
                    D::NAME, fault.address, fault.source_id, fault.reason, u8::from(fault.read),
                ));
            }
            let (domain, leases) = &mut *ledger.borrow_mut();
            {
                let domain = domain.as_mut().ok_or("ledger_new")?;
                for role in 0..N {
                    if leases[role].is_some() {
                        revoke(domain, &mut tables, leases, &mapped, role, |applied| live.unit.flush(applied))?;
                    }
                    agrees(domain, &tables, device, &mapped, role, false)?;
                }
            }
            let retired = retire(domain)?;
            let detached = live.unit.detach(retired.detach_target(), root)?;
            Ok((live.ids.release(retired, detached).map_err(|_| "domain_id_release")?, clean))
        })();
        let (receipt, clean) = match left {
            Ok(left) => left,
            Err(why) => return (outcome.and(Err(why)), false),
        };
        if second_level.release(&mut pmm::KernelFrames, &receipt).ok() != Some(SECOND_LEVEL_PAGES) {
            return (outcome.and(Err("table_frames_not_released")), true);
        }
        if let Err(why) = outcome {
            return (Err(why), true);
        }
        if !clean {
            return (Err("fault_during_shutdown"), true);
        }
        let denied = denied.into_inner();
        self.served.set(self.served.get() + 1);
        if !REFUSALS {
            serial::write_fmt(format_args!(
                "WOLFOS_DEVICE_CLOSED name={} domain={id} mappings_revoked={N} detached=1 bus_master_left=0\n", D::NAME,
            ));
            return (Ok(()), true);
        }
        serial::write_fmt(format_args!(
            "WOLFOS_DEVICE_OK name={} domain={id} unmapped_denied=1 neighbour_denied={} revoked_denied=1 overflow={} read_after_fault=1 mappings_revoked={N} detached=1 bus_master_left=0 records={}\n",
            D::NAME, u8::from(denied.neighbour), u8::from(denied.overflow), denied.records,
        ));
        (Ok(()), true)
    }

    /// Have the unit let the device's one message through, if the driver uses
    /// one, and set it up there; `bell` is what to take back at the end. A
    /// device that cannot have one goes on without. An error says that what
    /// was proven of its domain does not hold any more.
    #[inline(never)]
    fn let_ring<D: Driver<N>, const N: usize>(
        &self,
        device: PciFunction,
        function: PciAddress,
        place: usize,
        (id, level): (u16, &[u64; SECOND_LEVEL_PAGES]),
        bell: &mut Option<Bell>,
    ) -> Outcome {
        let Some(which) = device_bell::Of::driver(D::NAME) else { return Ok(()) };
        let none = |why: &str| serial::write_fmt(format_args!("WOLFOS_DEVICE_BELL_NONE name={} reason={why}\n", D::NAME));
        let Some(cpu) = crate::ap_desktop::boot_cpu() else { return Ok(none("no_local_apic")) };
        let way = match device_bell::way(&config_snapshot(function)) {
            Ok(way) => way,
            Err(why) => return Ok(none(why)),
        };
        if let Some(page) = way.page()
            && let Err(why) = map_page(self.hhdm, self.entries, device_bell::TABLE_SLOT, page, self.tables)
        {
            return Ok(none(why));
        }
        let live = &mut *self.live.borrow_mut();
        let (address, data) = match live.unit.let_ring(device, place, which.vector(), cpu) {
            Ok(message) => message,
            Err(why) => {
                none(why);
                return if self.unmap_table(&way) { Ok(()) } else { Err("unmap_failed") };
            }
        };
        *bell = Some(Bell { which, way });
        if !live.unit.observe(device, id, level)?.permits_dma() {
            return Err("isolation_evidence");
        }
        if let Err(why) = way.set(which, function, address, data) {
            return Ok(none(why));
        }
        serial::write_fmt(format_args!(
            "WOLFOS_DEVICE_BELL name={} by={} vector={:#x} cpu={cpu} permits=1\n", D::NAME, way.name(), which.vector(),
        ));
        Ok(())
    }

    /// Take the message of a device that has stopped from it and the unit.
    fn hush(&self, Bell { which, way }: Bell, device: PciFunction, function: PciAddress, place: usize) -> Outcome {
        let cleared = way.clear(which, function);
        let hushed = self.live.borrow_mut().unit.hush(device, place);
        let unmapped = self.unmap_table(&way);
        hushed?;
        if !cleared {
            return Err("message_not_taken_back");
        }
        if unmapped { Ok(()) } else { Err("unmap_failed") }
    }

    fn unmap_table(&self, way: &device_bell::Way) -> bool {
        way.page().is_none_or(|page| unmap_page(self.hhdm, device_bell::TABLE_SLOT, page))
    }

    /// One device's end: said, and no more than that. What ran inside it has
    /// long ended.
    fn said(&self, name: &'static str, outcome: Outcome) {
        if let Err(why) = outcome {
            crate::device_watch::note(wolfos_model::usb_ledger::What::Driver(name), why);
            serial::write_fmt(format_args!("WOLFOS_DEVICE_LEFT_OUT name={name} reason={why}\n"));
        }
    }

    /// `desktop` with what is plugged into the USB controller.
    fn with_usb(&self, desktop: impl FnOnce()) {
        let mut desktop = Some(desktop);
        if self.endpoint(Usb::NAME).is_some() {
            let outcome = self.attach::<Usb, { usb_host::FRAMES }>(|frames, probes| {
                let run = || {
                    desktop.take().ok_or("desktop_over")?();
                    Ok(())
                };
                usb_host::serve(frames, run, |io| probes(&mut |target| io.read(target)))
            });
            self.said(Usb::NAME, outcome);
        }
        if let Some(desktop) = desktop {
            desktop();
        }
    }

    /// `desktop` with the NVMe disk or, without one, the SATA disk or, without
    /// that, the USB disk.
    fn with_disk(&self, desktop: impl FnOnce(Option<&'static mut dyn wolffs::Disk>) -> Outcome) {
        let mut desktop = Some(desktop);
        let mut enabled = false;
        if self.endpoint(Nvme::NAME).is_some() {
            let outcome = self.attach::<Nvme, { nvme::FRAMES }>(|frames, probes| {
                let run = |drive: &mut dyn desktop_disk::Drive| {
                    desktop_disk::run(nvme::NAME, drive, |disk| desktop.take().ok_or("desktop_over")?(Some(disk)))
                };
                let evidence =
                    nvme::serve(frames, &mut enabled, run, |io, _| probes(&mut |target| io.read(target)))?;
                nvme::report(&evidence, enabled, kinds(&nvme::ROLE_ACCESS));
                Ok(())
            });
            self.said(Nvme::NAME, outcome);
        }
        if desktop.is_some() && self.endpoint(Ahci::NAME).is_some() {
            let outcome = self.attach::<Ahci, { ahci::FRAMES }>(|frames, probes| {
                let run = |drive: &mut dyn desktop_disk::Drive| {
                    desktop_disk::run(ahci::NAME, drive, |disk| desktop.take().ok_or("desktop_over")?(Some(disk)))
                };
                let evidence =
                    ahci::serve(frames, &mut enabled, run, |io, _| probes(&mut |target| io.read(target)))?;
                ahci::report(&evidence, enabled, kinds(&ahci::ROLE_ACCESS));
                Ok(())
            });
            self.said(Ahci::NAME, outcome);
        }
        if desktop.is_some() && let Some(mut stick) = usb_host::stick() {
            let outcome = desktop_disk::run("usb", &mut stick, |disk| desktop.take().ok_or("desktop_over")?(Some(disk)));
            self.said("usb_disk", outcome);
        }
        if let Some(desktop) = desktop {
            self.said("desktop", desktop(None));
        }
    }

    /// `desktop` with the Ethernet controller behind its network service.
    fn with_network(&self, desktop: impl FnOnce(&mut dyn net_service::Backend) -> Outcome) {
        let mut desktop = Some(desktop);
        let mut enabled = false;
        // Without the clock its waits need no network device is started.
        let clock = crate::hpet_clock::counter().is_some();
        if clock && self.endpoint(Ethernet::NAME).is_some() {
            let outcome = self.attach::<Ethernet, { nic::FRAMES }>(|frames, probes| {
                let run = |link: &mut dyn net_service::Backend| desktop.take().ok_or("desktop_over")?(link);
                let evidence =
                    nic::serve(frames, &mut enabled, run, |io, _| probes(&mut |target| io.read(target)))?;
                nic::report(&evidence, enabled, kinds(&nic::ROLE_ACCESS));
                Ok(())
            });
            self.said(Ethernet::NAME, outcome);
        }
        // One may be plugged in at any time.
        if clock && desktop.is_some() && self.endpoint(Usb::NAME).is_some() && let Ok(mut random) = entropy_seed::seed() {
            let run = |link: &mut dyn net_service::Backend| desktop.take().ok_or("desktop_over")?(link);
            let outcome = net_device::run(&mut net_route::Route::new(&mut net_route::Nothing, None), None, &mut random, run);
            self.said("network", outcome);
        }
        if let Some(desktop) = desktop {
            self.said("desktop", desktop(&mut net_service::NoDevice));
        }
    }

    /// `desktop` with the sound device behind its mixer, and with the USB one
    /// before it for as long as one is plugged in (ADR-0476).
    fn with_sound(&self, desktop: impl FnOnce(&mut dyn audio_service::Backend) -> Outcome) {
        let mut desktop = Some(desktop);
        let mut enabled = false;
        if self.endpoint(Sound::NAME).is_some() {
            let outcome = self.attach::<Sound, { hda::FRAMES }>(|frames, probes| {
                let run = |device: &mut dyn audio_service::Backend| {
                    desktop.take().ok_or("desktop_over")?(&mut Route::new([&mut usb_host::Sound, device]))
                };
                hda::serve(frames, &mut enabled, run, |io, _| probes(&mut |target| io.read(target)))
            });
            self.said(Sound::NAME, outcome);
        }
        if let Some(desktop) = desktop {
            self.said("desktop", desktop(&mut Route::new([&mut usb_host::Sound, &mut audio_service::NoDevice])));
        }
    }
}

/// Map one register page, counting in `tables` the kernel's own page-table
/// frames that takes: they stay for the slot's next use.
fn map_page(hhdm: u64, entries: &[&Entry], slot: u64, base: u64, tables: &Cell<usize>) -> Outcome {
    let before = pmm::statistics().allocated_frames;
    // SAFETY: boot CPU only, and the APs never change page tables; the
    // mapper lives for this one call.
    let mut mapper = unsafe { crate::paging::live_mapper(hhdm) }.ok_or("invalid_cr3_or_hhdm")?;
    let mapped = map_device_page(&mut mapper, hhdm, entries, slot, base);
    tables.set(tables.get() + (pmm::statistics().allocated_frames - before) as usize);
    mapped
}

fn unmap_page(hhdm: u64, slot: u64, base: u64) -> bool {
    // SAFETY: as in `map_page`.
    unsafe { crate::paging::live_mapper(hhdm) }.is_some_and(|mut mapper| unmap_device_page(&mut mapper, slot, base))
}

/// The desktop until `halt`, with every device this machine lets be
/// protected. Boot CPU only, interrupts disabled, after the APs park and
/// `desktop_session::prepare`.
pub(crate) fn run(hhdm: u64, entries: &[&Entry]) {
    x86_64::instructions::interrupts::disable();
    loop {
        round(hhdm, entries);
        if !crate::desktop_sleep::asleep() {
            return;
        }
        // Every device was let go of, and is opened anew once it is over.
        crate::desktop_sleep::sleep();
    }
}

/// The desktop until it ends or the machine is to sleep.
#[inline(never)]
fn round(hhdm: u64, entries: &[&Entry]) {
    // SAFETY: boot CPU only; ACPI discovery is over and nothing writes it.
    let firmware = unsafe { &*(&raw const FIRMWARE) };
    // A bridge on bus 0 is closed below with the rest, and the devices behind
    // it with it (ADR-0607).
    let unit = firmware.unit.and_then(|unit| if dark_display(firmware) { Err("display_behind_the_unit") } else { Ok(unit) });
    // Before anything is written: the unit's own registers say whether it has
    // all the driver needs, whoever made the machine.
    let unit = unit.and_then(|unit| registers_allow(hhdm, entries, unit).map(|()| unit));
    // A device's interrupt names its processor in the xAPIC format the
    // remapping tables are kept in; in x2APIC mode that needs the unit's
    // extended interrupt mode, which is not used yet (ADR-0601).
    let unit = unit.and_then(|unit| if crate::lapic_probe::this_cpu_x2apic() { Err("local_apic_in_x2apic_mode") } else { Ok(unit) });
    // The default refusal only says that no unit was recorded.
    decide(unit.err().filter(|&why| why != "no_single_remapping_unit"), unit.is_ok());
    let session = match unit {
        // Nothing was touched.
        Err(why) => {
            serial::write_fmt(format_args!("WOLFOS_DEVICES_NOT_USED reason={why}\n"));
            Ok(())
        }
        Ok(unit) => session(hhdm, entries, firmware, unit),
    };
    if let Err(why) = session {
        serial::write_fmt(format_args!("WOLFOS_DEVICES_ERROR reason={why}\n"));
    }
    // Without the unit nothing was attached and the desktop has not run yet.
    let alone = desktop_session::run_prepared(&mut audio_service::NoDevice, &mut net_service::NoDevice, None);
    if alone.is_ok() {
        serial::write_line("WOLFOS_DEVICES_NONE");
    }
}

/// Read a VT-d unit's version and capabilities, and nothing else, and decide
/// from them (ADR-0607). An AMD-Vi unit's are checked as it is set up.
fn registers_allow(hhdm: u64, entries: &[&Entry], (family, base, _): (Family, u64, u8)) -> Result<(), &'static str> {
    if family != Family::Vtd {
        return Ok(());
    }
    let tables = Cell::new(0);
    map_page(hhdm, entries, IOMMU_SLOT, base, &tables)?;
    // SAFETY: IOMMU_SLOT maps the unit's first register page, uncached, with
    // no other alias, until it is unmapped below; only reads go through it.
    let window = unsafe { IommuMmioWindow::from_mapped(NonNull::new_unchecked(IOMMU_SLOT as *mut u8), base, PAGE_BYTES) };
    let read = window.map_err(|_| "iommu_window").and_then(|mut window| {
        let fail = |_| "iommu_register_read";
        Ok((
            window.read32(crate::iommu_backend::VTD_REG_VERSION).map_err(fail)?,
            window.read64(crate::iommu_backend::VTD_REG_CAP).map_err(fail)?,
            window.read64(crate::iommu_backend::VTD_REG_ECAP).map_err(fail)?,
        ))
    });
    if !unmap_page(hhdm, IOMMU_SLOT, base) {
        return Err("unmap_failed");
    }
    let (version, cap, ecap) = read?;
    serial::write_fmt(format_args!("WOLFOS_IOMMU_REGISTERS unit={base:#x} version={version:#x} cap={cap:#x} ecap={ecap:#x}\n"));
    // VER.MAX, bits 7:4, is 1 or more on every unit; all ones or zeros
    // read where nothing decodes the address.
    if version == u32::MAX || version >> 4 & 0xf == 0 {
        return Err("unit_not_answering");
    }
    wolfos_model::unit_evidence::vtd(cap, ecap, crate::vtd_unit::DOMAINS)
}

/// What a unit's session is given besides its registers and frames.
pub(crate) struct Setup<'a> {
    pub(crate) hhdm: u64,
    pub(crate) declared: DeclaredUnit,
    /// Bus masters firmware had left on.
    pub(crate) stopped: usize,
    entries: &'a [&'a Entry],
    endpoints: &'a [Option<TranslatedEndpoint>; KINDS.len()],
    ports: &'a [Option<PciAddress>; KINDS.len()],
    tables: &'a Cell<usize>,
}

impl Setup<'_> {
    /// The buses other than 0 that recorded devices sit on, each once, and
    /// how many there are.
    pub(crate) fn buses(&self) -> ([u8; KINDS.len()], usize) {
        let mut buses = [0; KINDS.len()];
        let mut count = 0;
        for (endpoint, port) in self.endpoints.iter().zip(self.ports) {
            let Some(endpoint) = endpoint.filter(|_| port.is_some()) else { continue };
            let bus = endpoint.bus();
            if bus != 0 && !buses[..count].contains(&bus) {
                buses[count] = bus;
                count += 1;
            }
        }
        (buses, count)
    }
}

fn session(hhdm: u64, entries: &[&Entry], firmware: &Firmware, (family, base, width): (Family, u64, u8)) -> Outcome {
    // Firmware may have left any of them mastering the bus. An endpoint the
    // unit does not translate is left to the unit that does; every bridge
    // is closed, for nothing behind one is used.
    let (stopped, bridges) = pci::quiesce_bus0(|address, class| covers(firmware, address) || class >> 8 == 0x06_04)?;
    // A device below a proven root port is stopped too: nothing of it gets
    // past its closed port, but its driver starts it from stopped.
    let mut stopped = stopped;
    for (endpoint, _) in firmware.endpoints.iter().zip(&firmware.ports).filter(|(_, port)| port.is_some()) {
        let Some(endpoint) = endpoint else { continue };
        let address = PciAddress { bus: endpoint.bus(), device: endpoint.device(), function: endpoint.function() };
        stopped += usize::from(pci::stop_bus_master(address)?);
    }
    serial::write_fmt(format_args!("WOLFOS_DEVICES_QUIET bus_masters_stopped={stopped} bridges_closed={bridges}\n"));
    let setup = Setup {
        hhdm,
        declared: DeclaredUnit { segment: 0, register_base: base, physical_address_width: width },
        stopped,
        entries,
        endpoints: &firmware.endpoints,
        ports: &firmware.ports,
        tables: &Cell::new(0),
    };
    match family {
        Family::Vtd => setup.with_frames::<{ units::VTD_FRAMES }>(units::VTD_PAGES, units::vtd),
        Family::AmdVi => setup.with_frames::<{ units::AMDVI_FRAMES }>(units::AMDVI_PAGES, units::amdvi),
    }
}

/// A unit's part: its registers, its frames, and whether it let go of them.
type Unit<const N: usize> = fn(&Setup<'_>, IommuMmioWindow<'_>, &[u64; N], &mut bool) -> Outcome;

/// `N` zeroed frames, the first two of them side by side.
fn unit_frames<const N: usize>(hhdm: u64) -> Option<[u64; N]> {
    const TRIES: usize = 64;
    let mut taken = [0; TRIES];
    let mut count = 0;
    let mut pair = None;
    while pair.is_none() && count < TRIES {
        let Some(frame) = pmm::allocate_frame() else { break };
        taken[count] = frame;
        count += 1;
        pair = taken[..count].iter().find_map(|&other| {
            (other + PAGE == frame).then_some((other, frame)).or((frame + PAGE == other).then_some((frame, other)))
        });
    }
    let (low, high) = pair.unwrap_or_default();
    for &frame in taken[..count].iter().filter(|&&frame| pair.is_none() || frame != low && frame != high) {
        let _ = pmm::free_frame(frame);
    }
    pair?;
    let mut own = [low; N];
    own[1] = high;
    for index in 2..N {
        let Some(frame) = pmm::allocate_frame() else {
            for &frame in &own[..index] {
                let _ = pmm::free_frame(frame);
            }
            return None;
        };
        own[index] = frame;
    }
    for &frame in &own {
        page_bytes(hhdm, frame).fill(0);
    }
    Some(own)
}

impl Setup<'_> {
    /// `unit` with its `pages` of registers mapped and its frames, which are
    /// freed only once it has let go of them.
    fn with_frames<const N: usize>(&self, pages: usize, unit: Unit<N>) -> Outcome {
        let base = self.declared.register_base;
        let before = pmm::statistics().allocated_frames;
        let own = unit_frames::<N>(self.hhdm).ok_or("table_allocation_failed")?;
        let mut quiet = true;
        let mut mapped = 0;
        let mut outcome = Ok(());
        while mapped < pages && outcome.is_ok() {
            let at = (mapped * PAGE_BYTES) as u64;
            outcome = map_page(self.hhdm, self.entries, IOMMU_SLOT + at, base + at, self.tables);
            mapped += usize::from(outcome.is_ok());
        }
        if outcome.is_ok() {
            // SAFETY: IOMMU_SLOT now maps exactly the unit's register pages,
            // uncached, with no other alias; the window bounds every access.
            let window = unsafe {
                IommuMmioWindow::from_mapped(
                    NonNull::new_unchecked(IOMMU_SLOT as *mut u8), base, pages * PAGE_BYTES,
                )
            };
            outcome = match window {
                Ok(window) => unit(self, window, &own, &mut quiet),
                Err(_) => Err("iommu_window"),
            };
        }
        // A unit that may still be live keeps its pages too.
        if !quiet {
            return outcome.and(Err("unit_not_quiet"));
        }
        let unmapped = (0..mapped).rev().fold(true, |ok, page| {
            let at = (page * PAGE_BYTES) as u64;
            unmap_page(self.hhdm, IOMMU_SLOT + at, base + at) & ok
        });
        let freed = own.iter().fold(true, |ok, &frame| pmm::free_frame(frame).is_ok() & ok);
        outcome?;
        if !unmapped {
            return Err("unmap_failed");
        }
        let expected = (before + self.tables.get()) as i64 + crate::desktop_sleep::frames_kept();
        if !freed || pmm::statistics().allocated_frames as i64 != expected {
            return Err("frames_not_returned");
        }
        serial::write_fmt(format_args!(
            "WOLFOS_DEVICES_RETURNED frames=1 unit_unmapped=1 page_tables_kept={}\n", self.tables.get(),
        ));
        Ok(())
    }

    /// The desktop with every device `unit`, which translates with nothing
    /// attached, can be asked to let through; how many were served. An error
    /// says that one of them may still be running.
    pub(crate) fn desktop(&self, canary: u64, unit: &mut dyn Remapper) -> Result<usize, &'static str> {
        let ids = DomainIdAllocator::new(self.declared.register_base, 1).map_err(|_| "domain_ids_new")?;
        page_bytes(self.hhdm, canary).fill(CANARY);
        let host = Host {
            hhdm: self.hhdm,
            entries: self.entries,
            declared: self.declared,
            canary,
            tables: self.tables,
            endpoints: self.endpoints,
            ports: self.ports,
            live: RefCell::new(Live { unit, ids }),
            attached: Cell::new(0),
            served: Cell::new(0),
            neighbour: Cell::new(None),
            stuck: Cell::new(false),
        };
        host.with_usb(|| {
            host.with_disk(|disk| {
                host.with_network(|link| {
                    host.with_sound(|device| desktop_session::run_prepared(device, link, disk));
                    Ok(())
                });
                Ok(())
            });
        });
        if host.stuck.get() { Err("device_not_quiet") } else { Ok(host.served.get()) }
    }
}
