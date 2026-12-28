//! WolfDesktop with a USB controller (ADR-0468), a disk, an Ethernet
//! controller and a sound device at once, each behind Intel VT-d in a domain of its own (ADR-0435). This is how
//! a normal boot ends (ADR-0467). A machine that is not one of those the
//! drivers were tried on, or has no such unit, keeps every device as the
//! firmware left it.
//!
//! `vtd_driver_proof` runs one driver behind the unit. Here every bus master
//! on bus 0 is stopped, the unit is claimed once and set up with nothing
//! attached: every device's DMA is refused and, with an empty remapping
//! table, every interrupt. Then each device found is taken in turn, one
//! inside the other: a domain id and second-level tables of its own, its
//! frames mapped at addresses no other domain uses with the least access
//! each needs, the driver binding gate's evidence read back from the unit,
//! and only then bus mastering. Inside the last of them the desktop runs.
//!
//! In the proof's flavor, on the way out, each device, still running, is aimed at RAM no domain
//! maps, at an address of the device outside it, whose domain is still live,
//! and at a buffer just revoked. The unit must refuse and record each. Then,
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
use wolfos_model::{audio_service, net_service};

use crate::acpi_tables::TranslatedEndpoint;
use crate::desktop_disk;
use crate::dma_protection::{DmaDomain, DmaMappingLease, DmaPermissions, DomainIdAllocator, InvalidationCompletion};
use crate::driver_security::vtd_isolation::KernelDomain;
use crate::driver_security::{DmaIsolationEvidence, PciLocation};
use crate::ioapic_probe::{map_device_page, unmap_device_page};
use crate::iommu_backend::{
    DeclaredUnit, DmaAccess, DmaPageTables, DmaTableFormat, IommuMmioWindow, PciFunction, PinnedTableFrames,
    VTD_REG_GSTS, VTD_REG_RTADDR, VtdContextTable, VtdIrFrames, VtdRootTable, attach_vtd_domain_queued,
    claim_vtd_unit, detach_vtd_domain_queued, disable_vtd_interrupt_remapping, disable_vtd_translation_under_ir,
    enable_vtd_interrupt_remapping, enable_vtd_translation_under_ir, publish_and_verify_vtd_root_table,
    verify_vtd_unit_shutdown,
};
use crate::pci::{self, PciAddress, config_snapshot};
use crate::qemu_pci_write::config_write_u16;
use crate::vtd_ir_layout::{GSTS_IRES, GSTS_QIES, GSTS_TES, REG_IQA};
use crate::vtd_isolation_probe as probe;
use crate::vtd_unit::{
    CANARY, Described, Fault, GSTS_ROOT_TABLE_POINTER, IOVA_WIDTH, MARK, MAX_POLLS, Mapped, PAGE, PAGE_BYTES,
    SECOND_LEVEL_PAGES, Seal, Unitregs, agrees, complete, describe, page_bytes, refused, revoke, source_id,
    table_page,
};
use crate::{ahci_iommu_smoke as ahci, e1000e_smoke as nic, nvme_iommu_smoke as nvme};
use crate::{desktop_session, pmm, serial, usb_host, wolffs};
use crate::wolfaudio_hda_smoke::translated as hda;

pub(crate) const TAG: &str = "DEVICES";
/// The unit's register page, apart from every driver's own slots.
const IOMMU_SLOT: u64 = 0x0000_4000_0058_0000;
/// 256 GiB: above any RAM QEMU gives this flavor, so an address used by
/// mistake as physical could never alias a frame. Each device's addresses
/// start a GiB after the one's before it.
const IOVA_BASE: u64 = 0x0000_0040_0000_0000;
const IOVA_STEP: u64 = 1 << 30;
/// Devices attached at once.
const SLOTS: usize = 4;

/// What firmware says of the unit and the functions behind it, recorded on
/// the boot CPU during ACPI discovery and read there once.
struct Firmware {
    unit: Result<(u64, u8), &'static str>,
    endpoints: [Option<TranslatedEndpoint>; KINDS.len()],
}
static mut FIRMWARE: Firmware = Firmware { unit: Err("no_single_remapping_unit"), endpoints: [None; KINDS.len()] };
const KINDS: [(&str, u32); 5] = [
    (Usb::NAME, Usb::CLASS),
    (Nvme::NAME, Nvme::CLASS),
    (Ahci::NAME, Ahci::CLASS),
    (Ethernet::NAME, Ethernet::CLASS),
    (Sound::NAME, Sound::CLASS),
];

/// Whose DMAR table is that of a machine these drivers and the unit's were
/// tried on: QEMU's, by its firmware tables' maker.
const TRIED: [u8; 6] = *b"BOCHS ";
/// Each device, before it is let go, has to be refused what is not its own.
const REFUSALS: bool = cfg!(feature = "protected-desktop-smoke");

/// ACPI discovery: the one DMAR unit of this machine, by the table that
/// `maker` made. Memory reserved for a device's DMA by the firmware is not
/// mapped by any driver here, so a machine that has some is left alone.
pub(crate) fn record_unit(base: u64, width: u8, maker: Option<&[u8]>, reserved: usize) {
    let unit = if maker != Some(&TRIED) {
        Err("untried_hardware")
    } else if reserved != 0 {
        Err("firmware_reserves_dma_memory")
    } else {
        Ok((base, width))
    };
    // SAFETY: boot CPU only, before `run`; no reference is held.
    unsafe { (*(&raw mut FIRMWARE)).unit = unit };
}

/// Whether a device is attached now: it has to be let go before the machine
/// stops or starts again.
pub(crate) fn attached() -> bool {
    ATTACHED.load(Ordering::Relaxed) != 0
}
static ATTACHED: AtomicUsize = AtomicUsize::new(0);

/// Whether this function is one of them.
pub(crate) fn in_use(function: (u8, u8, u8)) -> bool {
    let attached = &FUNCTIONS[..ATTACHED.load(Ordering::Relaxed)];
    attached.iter().any(|one| one.load(Ordering::Relaxed) == number(function))
}
static FUNCTIONS: [AtomicUsize; SLOTS] = [const { AtomicUsize::new(0) }; SLOTS];
const fn number((bus, device, function): (u8, u8, u8)) -> usize {
    (bus as usize) << 8 | (device as usize) << 3 | function as usize
}

/// ACPI discovery: for each device there is a driver for, the endpoint
/// `resolve` finds the unit translates.
pub(crate) fn record_endpoints(resolve: impl Fn(PciAddress) -> Option<TranslatedEndpoint>) {
    for (index, (name, class)) in KINDS.into_iter().enumerate() {
        let Some(function) = pci::qemu_single_class_on_bus0(class) else { continue };
        let endpoint = resolve(function);
        if endpoint.is_none() {
            serial::write_fmt(format_args!("WOLFOS_DEVICE_LEFT_OUT name={name} reason=not_behind_the_unit\n"));
        }
        // SAFETY: as in `record_unit`.
        unsafe { (*(&raw mut FIRMWARE)).endpoints[index] = endpoint };
    }
}

/// Have the live device write to one address; 0 when it says it did.
type Aim<'a> = &'a mut dyn FnMut(u64) -> Result<u16, &'static str>;
type Outcome = Result<(), &'static str>;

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
struct Live<'u, 't, 'p> {
    unit: Unitregs<'u>,
    seal: Seal<'t, 'p>,
    ids: DomainIdAllocator<SLOTS>,
}

struct Host<'a, 'u, 't, 'p> {
    hhdm: u64,
    entries: &'a [&'a Entry],
    declared: DeclaredUnit,
    root: u64,
    context: u64,
    canary: u64,
    tables: &'a Cell<usize>,
    endpoints: &'a [Option<TranslatedEndpoint>; KINDS.len()],
    live: RefCell<Live<'u, 't, 'p>>,
    /// Devices attached now, and in all.
    attached: Cell<usize>,
    served: Cell<usize>,
    /// An address of the innermost attached device.
    neighbour: Cell<Option<u64>>,
    /// Something could not be proven quiet.
    stuck: Cell<bool>,
}

/// The denied writes of one device, for its line.
#[derive(Default)]
struct Denied {
    neighbour: bool,
    overflow: bool,
}

/// How many frames the device may only read, only write, or both.
fn kinds(access: &[(bool, bool)]) -> (usize, usize, usize) {
    let count = |kind: (bool, bool)| access.iter().filter(|&&frame| frame == kind).count();
    (count((true, false)), count((false, true)), count((true, true)))
}

impl Host<'_, '_, '_, '_> {
    fn endpoint(&self, name: &str) -> Option<TranslatedEndpoint> {
        let index = KINDS.iter().position(|(kind, _)| *kind == name)?;
        self.endpoints[index]
    }

    /// Aim `aim`'s device at `target`: the unit must refuse the write and
    /// record it against `device`.
    fn denied(&self, aim: Aim<'_>, target: u64, device: PciFunction, denied: &mut Denied, probe: &str) -> Outcome {
        aim(target)?;
        let fault: Fault = self.live.borrow_mut().unit.take_fault()?;
        denied.overflow |= fault.overflow;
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
        let endpoint = self.endpoint(D::NAME).ok_or("not_present")?;
        if self.stuck.get() {
            return Err("another_device_not_quiet");
        }
        let function = pci::qemu_single_class_on_bus0(D::CLASS).ok_or("not_present")?;
        if endpoint.unit_base() != self.declared.register_base
            || (endpoint.segment(), endpoint.bus(), endpoint.device(), endpoint.function())
                != (self.declared.segment, function.bus, function.device, function.function)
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
        let (outcome, quiet) = self.domain::<D, N>(&endpoint, function, command, &mut frames, serve);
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

    /// The device's whole time in its domain. The second value says that
    /// nothing of it is left: no bus mastering, no mapping, no context entry.
    fn domain<D: Driver<N>, const N: usize>(
        &self,
        endpoint: &TranslatedEndpoint,
        function: PciAddress,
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
        let made = (|| {
            let lease = self.live.borrow_mut().ids.allocate().map_err(|_| "domain_id_lease")?;
            let domain = DmaDomain::<N>::new(endpoint, lease, IOVA_WIDTH).map_err(|_| "ledger_new")?;
            let tables =
                PinnedTableFrames::<SECOND_LEVEL_PAGES>::acquire(&mut pmm::KernelFrames, domain.detach_target())
                    .map_err(|_| "second_level_frames")?;
            Ok((domain, tables))
        })();
        let (domain, mut second_level) = match made {
            Ok(made) => made,
            Err(why) => return (Err(why), true),
        };
        let id = domain.detach_target().domain_id();
        let level = *second_level.physical();
        let owned: [u64; 2 + SECOND_LEVEL_PAGES] = core::array::from_fn(|index| match index {
            0 => self.root,
            1 => self.context,
            _ => level[index - 2],
        });
        let mut pages = second_level.pages_mut();
        let width = self.declared.physical_address_width;
        let tables = match DmaPageTables::pinned(DmaTableFormat::VtdSecondLevel, device, &mut pages, width) {
            Ok(tables) if tables.pinned_for() == Some(domain.detach_target()) => tables,
            _ => return (Err("page_tables_new"), true),
        };
        let root = tables.root_address();
        // The probes run inside `serve`, between the steps before and after.
        let state = RefCell::new((domain, tables, [None::<DmaMappingLease>; N]));
        let denied = RefCell::new(Denied::default());

        let entered = (|| {
            let (domain, tables, leases) = &mut *state.borrow_mut();
            let live = &mut *self.live.borrow_mut();
            let Some(ir) = &live.seal.ir else { return Err("ir_token_missing") };
            let attached = attach_vtd_domain_queued(
                &mut live.seal.owner, &mut live.unit, self.declared, &live.seal.root, ir, live.seal.root_table,
                live.seal.context, device, id, root, MAX_POLLS,
            )
            .map_err(refused("attach"))?;
            if attached.domain_id() != id || attached.second_level_root() != root {
                return Err("attach_record_mismatch");
            }
            for role in 0..N {
                let (device_read, device_write) = mapped.access[role];
                let (lease, publish) = domain
                    .map(mapped.iova(role), mapped.phys[role], PAGE, DmaPermissions { device_read, device_write })
                    .map_err(|_| "ledger_map")?;
                leases[role] = Some(lease);
                let done = complete(domain, publish, tables, &mut live.unit, &mut live.seal, |_, _| Ok(()))?;
                if done != InvalidationCompletion::Published {
                    return Err("publish_record_mismatch");
                }
            }
            for role in 0..N {
                agrees(domain, tables, device, &mapped, role, true)?;
            }
            // Neither RAM nor another device's address means anything here.
            for address in [Some(self.canary), self.neighbour.get()].into_iter().flatten() {
                for access in [DmaAccess::DeviceRead, DmaAccess::DeviceWrite] {
                    if tables.translate(device, address, access).map_err(|_| "translate_failed")?.is_some() {
                        return Err("foreign_address_translatable");
                    }
                }
            }
            // The point a loader would bind: every property read from the unit.
            let evidence = probe::observe(
                live.unit.r32(VTD_REG_GSTS)?,
                live.unit.r64(VTD_REG_RTADDR)?,
                width,
                self.hhdm,
                &owned,
                PciLocation {
                    segment: device.segment, bus: device.bus, device: device.device, function: device.function,
                },
                Some(KernelDomain { domain_id: id, root, address_width_code: 2, mappings_validated: true }),
            );
            if !evidence.permits_dma() {
                serial::write_fmt(format_args!(
                    "WOLFOS_DEVICE_NOT_ISOLATED name={} isolation={} missing={}\n",
                    D::NAME, probe::text(&probe::digits(evidence)), evidence.first_missing().unwrap_or("none"),
                ));
                return Err("isolation_evidence");
            }
            Ok(evidence)
        })();

        let outcome = entered.and_then(|evidence: DmaIsolationEvidence| {
            D::set_dma(frames, core::array::from_fn(|role| mapped.iova(role)));
            let (read_only, write_only, read_write) = kinds(&mapped.access);
            serial::write_fmt(format_args!(
                "WOLFOS_DEVICE_ATTACHED name={} bdf={:02x}:{:02x}.{} sid={:#06x} domain={id} iova_base={:#x} mapped={N} read_only={read_only} write_only={write_only} read_write={read_write} isolation={} permits=1\n",
                D::NAME, function.bus, function.device, function.function, source_id(device), mapped.base,
                probe::text(&probe::digits(evidence)),
            ));
            let outside = self.neighbour.replace(Some(mapped.iova(D::REVOKED)));
            self.attached.set(slot + 1);
            FUNCTIONS[slot].store(number((function.bus, function.device, function.function)), Ordering::Relaxed);
            ATTACHED.store(slot + 1, Ordering::Relaxed);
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
                if let Some(address) = outside {
                    self.denied(aim, address, device, &mut denied, "neighbour")?;
                    denied.neighbour = true;
                }
                D::page(frames, D::READ_TARGET).fill(MARK);
                if aim(mapped.iova(D::READ_TARGET))? != 0 {
                    return Err("device_failed_after_fault");
                }
                D::check_read(frames, D::READ_TARGET).map_err(|_| "read_after_fault_mismatch")?;
                {
                    let (domain, tables, leases) = &mut *state.borrow_mut();
                    let live = &mut *self.live.borrow_mut();
                    revoke(domain, tables, &mut live.unit, &mut live.seal, leases, &mapped, D::REVOKED)?;
                    agrees(domain, tables, device, &mapped, D::REVOKED, false)?;
                }
                D::page(frames, D::REVOKED).fill(MARK);
                self.denied(aim, mapped.iova(D::REVOKED), device, &mut denied, "revoked")?;
                if D::page(frames, D::REVOKED).iter().any(|byte| *byte != MARK) {
                    return Err("revoked_frame_written");
                }
                Ok(())
            };
            let served = serve(frames, &probes);
            self.neighbour.set(outside);
            self.attached.set(slot);
            ATTACHED.store(slot, Ordering::Relaxed);
            served
        });

        // Whatever happened, the device stops before its translations go.
        let stopped = D::quiesce(function, command);
        let (mut domain, mut tables, mut leases) = state.into_inner();
        let left = (|| {
            if !stopped {
                return Err("device_not_stopped");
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
            for role in 0..N {
                if leases[role].is_some() {
                    revoke(&mut domain, &mut tables, &mut live.unit, &mut live.seal, &mut leases, &mapped, role)?;
                }
                agrees(&domain, &tables, device, &mapped, role, false)?;
            }
            let retired = domain.retire().map_err(|_| "ledger_retire")?;
            let Some(ir) = &live.seal.ir else { return Err("ir_token_missing") };
            let detached = detach_vtd_domain_queued(
                &mut live.seal.owner, &mut live.unit, self.declared, &live.seal.root, ir, live.seal.root_table,
                live.seal.context, retired.detach_target(), root, MAX_POLLS,
            )
            .map_err(refused("detach"))?;
            if !detached.queued() || !live.seal.context.is_absent(device) {
                return Err("detach_not_proven");
            }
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
            "WOLFOS_DEVICE_OK name={} domain={id} unmapped_denied=1 neighbour_denied={} revoked_denied=1 overflow={} read_after_fault=1 mappings_revoked={N} detached=1 bus_master_left=0\n",
            D::NAME, u8::from(denied.neighbour), u8::from(denied.overflow),
        ));
        (Ok(()), true)
    }

    /// One device's end: said, and no more than that. What ran inside it has
    /// long ended.
    fn said(&self, name: &str, outcome: Outcome) {
        if let Err(why) = outcome {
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
        if self.endpoint(Ethernet::NAME).is_some() {
            let outcome = self.attach::<Ethernet, { nic::FRAMES }>(|frames, probes| {
                let run = |link: &mut dyn net_service::Backend| desktop.take().ok_or("desktop_over")?(link);
                let evidence =
                    nic::serve(frames, &mut enabled, run, |io, _| probes(&mut |target| io.read(target)))?;
                nic::report(&evidence, enabled, kinds(&nic::ROLE_ACCESS));
                Ok(())
            });
            self.said(Ethernet::NAME, outcome);
        }
        if let Some(desktop) = desktop {
            self.said("desktop", desktop(&mut net_service::NoDevice));
        }
    }

    /// `desktop` with the sound device behind its mixer.
    fn with_sound(&self, desktop: impl FnOnce(&mut dyn audio_service::Backend) -> Outcome) {
        let mut desktop = Some(desktop);
        let mut enabled = false;
        if self.endpoint(Sound::NAME).is_some() {
            let outcome = self.attach::<Sound, { hda::FRAMES }>(|frames, probes| {
                let run = |device: &mut dyn audio_service::Backend| desktop.take().ok_or("desktop_over")?(device);
                hda::serve(frames, &mut enabled, run, |io, _| probes(&mut |target| io.read(target)))
            });
            self.said(Sound::NAME, outcome);
        }
        if let Some(desktop) = desktop {
            self.said("desktop", desktop(&mut audio_service::NoDevice));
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
    // SAFETY: boot CPU only; ACPI discovery is over and nothing writes it.
    let firmware = unsafe { &*(&raw const FIRMWARE) };
    let unit = firmware.unit.and_then(|unit| if pci::bridge_on_bus0() { Err("pci_bridge_present") } else { Ok(unit) });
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

fn session(hhdm: u64, entries: &[&Entry], firmware: &Firmware, (base, width): (u64, u8)) -> Outcome {
    // Firmware may have left any of them mastering the bus.
    let stopped = pci::qemu_quiesce_bus_masters()?;
    let declared = DeclaredUnit { segment: 0, register_base: base, physical_address_width: width };
    let tables = Cell::new(0);
    let before = pmm::statistics().allocated_frames;
    // Canary, root table, context table, then the interrupt remapping
    // table, the invalidation queue and its status.
    let mut own = [0u64; 6];
    for index in 0..own.len() {
        let Some(frame) = pmm::allocate_frame() else {
            for &frame in &own[..index] {
                let _ = pmm::free_frame(frame);
            }
            return Err("table_allocation_failed");
        };
        page_bytes(hhdm, frame).fill(0);
        own[index] = frame;
    }
    let mut quiet = true;
    let mut outcome = map_page(hhdm, entries, IOMMU_SLOT, base, &tables);
    if outcome.is_ok() {
        // SAFETY: IOMMU_SLOT now maps exactly the unit's register page,
        // uncached, with no other alias; the window bounds every access.
        let window =
            unsafe { IommuMmioWindow::from_mapped(NonNull::new_unchecked(IOMMU_SLOT as *mut u8), base, PAGE_BYTES) };
        outcome = match window {
            Ok(window) => with_unit(hhdm, entries, declared, firmware, window, own, stopped, &tables, &mut quiet),
            Err(_) => Err("iommu_window"),
        };
        // A unit that may still be live keeps its page too.
        if quiet && !unmap_page(hhdm, IOMMU_SLOT, base) {
            outcome = outcome.and(Err("unmap_failed"));
        }
    }
    if !quiet {
        return outcome.and(Err("unit_not_quiet"));
    }
    let freed = own.iter().fold(true, |ok, &frame| pmm::free_frame(frame).is_ok() & ok);
    outcome?;
    if !freed || pmm::statistics().allocated_frames != before + tables.get() {
        return Err("frames_not_returned");
    }
    serial::write_fmt(format_args!("WOLFOS_DEVICES_RETURNED frames=1 unit_unmapped=1 page_tables_kept={}\n", tables.get()));
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn with_unit(
    hhdm: u64,
    entries: &[&Entry],
    declared: DeclaredUnit,
    firmware: &Firmware,
    mut window: IommuMmioWindow<'_>,
    [canary, root_phys, context_phys, table, queue, status]: [u64; 6],
    stopped: usize,
    tables: &Cell<usize>,
    quiet: &mut bool,
) -> Outcome {
    let width = declared.physical_address_width;
    let Described { version, cap, ecap, caps, fault_records, record_count } =
        describe(&mut window, declared.register_base, width)?;
    let mut unit = Unitregs {
        window,
        hhdm,
        ir: VtdIrFrames { table, queue, status },
        fault_records,
        record_count,
        iotlb_register: 0,
        iotlb_queued: 0,
        iec_queued: 0,
        iqa_latched: false,
    };
    let active = GSTS_TES | GSTS_ROOT_TABLE_POINTER | GSTS_QIES | GSTS_IRES;
    if unit.r32(VTD_REG_GSTS)? & active != 0 {
        return Err("unit_already_active");
    }
    if !unit.clean()? {
        return Err("fault_pending_before_setup");
    }
    page_bytes(hhdm, canary).fill(CANARY);
    let mut context = VtdContextTable::new(table_page(hhdm, context_phys), context_phys, declared.segment, width)
        .map_err(|_| "context_table_new")?;
    let mut root = VtdRootTable::new(table_page(hhdm, root_phys), root_phys, declared.segment, width)
        .map_err(|_| "root_table_new")?;
    root.install_context_table(0, &context).map_err(|_| "root_entry")?;
    let ids = DomainIdAllocator::new(declared.register_base, 1).map_err(|_| "domain_ids_new")?;

    // From here the unit may hold our tables: only its proven shutdown gives
    // them back.
    *quiet = false;
    let mut owner = claim_vtd_unit(declared).map_err(refused("claim_unit"))?;
    let token = publish_and_verify_vtd_root_table(&mut owner, &mut unit, declared, root_phys, MAX_POLLS)
        .map_err(refused("root_publish"))?;
    let mut live = Live {
        unit,
        seal: Seal { owner, declared, root: token, root_table: &root, context: &mut context, ir: None },
        ids,
    };
    let entered = (|| {
        let Live { unit, seal, .. } = &mut live;
        let ir = enable_vtd_interrupt_remapping(&mut seal.owner, unit, declared, MAX_POLLS)
            .map_err(refused("ir_enable"))?;
        unit.iec_queued += 1;
        let translating = enable_vtd_translation_under_ir(&mut seal.owner, unit, declared, &seal.root, &ir, MAX_POLLS)
            .map_err(refused("translation_on_under_ir"));
        seal.ir = Some(ir);
        translating?;
        if unit.clean()? { Ok(()) } else { Err("fault_after_enable") }
    })();
    let host = Host {
        hhdm,
        entries,
        declared,
        root: root_phys,
        context: context_phys,
        canary,
        tables,
        endpoints: &firmware.endpoints,
        live: RefCell::new(live),
        attached: Cell::new(0),
        served: Cell::new(0),
        neighbour: Cell::new(None),
        stuck: Cell::new(false),
    };
    if entered.is_ok() {
        serial::write_fmt(format_args!(
            "WOLFOS_DEVICES_BEGIN unit={:#x} version={version:#x} cap={cap:#x} ecap={ecap:#x} mgaw={} fault_records={record_count} bus_masters_stopped={stopped} attached=0 te=1 ir=1\n",
            declared.register_base, caps.maximum_guest_address_width,
        ));
        host.with_usb(|| {
            host.with_disk(|disk| {
                host.with_network(|link| {
                    host.with_sound(|device| desktop_session::run_prepared(device, link, disk));
                    Ok(())
                });
                Ok(())
            });
        });
    }
    let (served, stuck) = (host.served.get(), host.stuck.get());
    let Live { mut unit, mut seal, .. } = host.live.into_inner();
    // With a device not proven quiet the unit stays on: translation is all
    // that holds it back.
    if stuck {
        return Err("device_not_quiet");
    }
    let clean = unit.clean();
    let mut queue = None;
    if let Some(ir) = seal.ir.take() {
        queue = Some(ir.iqa());
        disable_vtd_translation_under_ir(&mut seal.owner, &mut unit, declared, &seal.root, &ir, MAX_POLLS)
            .map_err(refused("translation_off_under_ir"))?;
    }
    disable_vtd_interrupt_remapping(&mut seal.owner, &mut unit, declared, MAX_POLLS).map_err(refused("ir_disable"))?;
    unit.iqa_latched = Some(unit.r64(REG_IQA)?) == queue;
    verify_vtd_unit_shutdown(&mut seal.owner, &mut unit, declared, MAX_POLLS).map_err(refused("root_shutdown"))?;
    if seal.owner.root_may_be_live() || unit.r32(VTD_REG_GSTS)? & (GSTS_TES | GSTS_QIES | GSTS_IRES) != 0 {
        return Err("unit_still_live");
    }
    *quiet = true;
    entered?;
    if !clean? {
        return Err("fault_after_the_last_device");
    }
    if page_bytes(hhdm, canary).iter().any(|byte| *byte != CANARY) {
        return Err("canary_written");
    }
    serial::write_fmt(format_args!(
        "WOLFOS_DEVICES_OK served={served} iotlb_queued={} iotlb_register={} iec_queued={} iqa_latched={} canary_intact=1 te=0 ir=0\n",
        unit.iotlb_queued, unit.iotlb_register, unit.iec_queued, u8::from(unit.iqa_latched),
    ));
    Ok(())
}
