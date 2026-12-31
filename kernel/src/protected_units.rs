//! The remapping units the desktop's devices can stand behind: Intel VT-d
//! (ADR-0435) and AMD-Vi (ADR-0475). `protected_devices` attaches, probes and
//! detaches devices through `Remapper` and never asks which one it is.
//!
//! Each unit starts with nothing attached: every DMA and, but for what the
//! processor's own interrupt controllers raise, every interrupt of a device
//! is refused. Every step goes through the sealed producers of
//! `iommu_backend`, and a unit is left only by its proven shutdown.

use core::sync::atomic::{AtomicBool, Ordering};

use crate::amdvi_ir::{
    AMDVI_BLOCKING_IRT_ENTRIES, AMDVI_IRT_MAX_LEN_FIELD, AMDVI_IRTE_BLOCKED, amdvi_blocking_irt_ok, amdvi_irte,
    amdvi_remappable_msi,
};
use crate::amdvi_isolation_probe as amd_probe;
use crate::amdvi_unit::{
    CONTROL_COMMAND_BUFFER_ENABLE, DEVICE_TABLE_PAGES, EVENT_LOG_RECORDS, MAX_REGISTER_POLLS, StopFailure,
    UnitRegisters, stop_unit,
};
use crate::dma_protection::{DetachEvidence, DetachTarget, InvalidationEvidence};
use crate::driver_security::amdvi_isolation::FOUR_LEVELS;
use crate::driver_security::vtd_isolation::KernelDomain;
use crate::driver_security::{DmaIsolationEvidence, PciLocation};
use crate::iommu_backend::{
    AMDVI_CONTROL_EVENT_LOG_ENABLE, AMDVI_REG_CONTROL,
    AMDVI_REG_DEVICE_TABLE_BASE, AMDVI_REG_STATUS, AMDVI_STATUS_COMMAND_BUFFER_RUNNING, AMDVI_STATUS_EVENT_LOG_RUNNING,
    AmdViBasesVerified, AmdViCommandBuffer, AmdViCommandPage, AmdViCompletionWord, AmdViDeviceTable, AmdViEventLog,
    AmdViEventPage, AmdViUnitOwner, DeclaredUnit, DmaAccess, DmaTableFormat, DmaTablesApplied, IommuMmioWindow,
    IommuTablePage, PciFunction, VTD_REG_GSTS, VTD_REG_RTADDR, VtdContextTable, VtdIrFrames, VtdIrteInstalled, VtdRootTable,
    attach_amdvi_domain, attach_vtd_domain_queued, claim_amdvi_unit, claim_vtd_unit, detach_amdvi_domain,
    detach_vtd_domain_queued, disable_vtd_interrupt_remapping, disable_vtd_translation_under_ir,
    drain_amdvi_dma_faults, enable_amdvi_unit_os_after_bases_verified, enable_vtd_interrupt_remapping,
    enable_vtd_translation_under_ir, forget_amdvi_devices, install_vtd_irte, invalidate_amdvi_domain, publish_and_verify_amdvi_bases,
    publish_and_verify_vtd_root_table, remove_vtd_irte, revoke_amdvi_bases_verified, route_amdvi_interrupts,
    verify_vtd_unit_shutdown,
};
use crate::protected_devices::{Outcome, SLOTS, Setup};
use crate::serial;
use crate::vtd_ir::vtd_remapped_msi;
use crate::vtd_ir_layout::{GSTS_IRES, GSTS_QIES, GSTS_TES, REG_IQA};
use crate::vtd_isolation_probe as vtd_probe;
use crate::vtd_unit::{
    CANARY, Described, Fault, GSTS_ROOT_TABLE_POINTER, MAX_POLLS, PAGE, REASON_WRITE, SECOND_LEVEL_PAGES, Seal,
    Unitregs, context_of, describe, flush, page_bytes, refused, source_id, table_page,
};

/// What the session needs of a unit once it translates.
pub(crate) trait Remapper {
    fn format(&self) -> DmaTableFormat;
    /// Whether the unit is known to record every access it refuses. Where it
    /// is not, only memory left as it was shows the refusal.
    fn records_refusals(&self) -> bool;
    fn attach(&mut self, device: PciFunction, target: DetachTarget, root: u64) -> Outcome;
    fn flush(&mut self, applied: DmaTablesApplied) -> Result<InvalidationEvidence, &'static str>;
    /// The binding gate's evidence, read back from the unit and its tables.
    fn observe(&mut self, device: PciFunction, id: u16, tables: &[u64; SECOND_LEVEL_PAGES])
    -> Result<DmaIsolationEvidence, &'static str>;
    /// Nothing refused or gone wrong since the last fault was taken.
    fn clean(&mut self) -> Result<bool, &'static str>;
    fn take_fault(&mut self) -> Result<Fault, &'static str>;
    fn detach(&mut self, target: DetachTarget, root: u64) -> Result<DetachEvidence, &'static str>;
    /// Let an attached device interrupt processor `cpu` with `vector`, by one
    /// message and no other: its address and data (ADR-0508). `place` is the
    /// device's own among those attached.
    fn let_ring(&mut self, device: PciFunction, place: usize, vector: u8, cpu: u8) -> Result<(u32, u32), &'static str>;
    /// Take that back, once the device sends no more.
    fn hush(&mut self, device: PciFunction, place: usize) -> Outcome;
}

fn location(device: PciFunction) -> PciLocation {
    PciLocation { segment: device.segment, bus: device.bus, device: device.device, function: device.function }
}

struct Vtd<'u, 't, 'p> {
    unit: Unitregs<'u>,
    seal: Seal<'t, 'p>,
    root: u64,
    /// The one entry of each attached device that has one.
    bells: [Option<VtdIrteInstalled>; SLOTS],
}

impl Remapper for Vtd<'_, '_, '_> {
    fn format(&self) -> DmaTableFormat {
        DmaTableFormat::VtdSecondLevel
    }

    fn records_refusals(&self) -> bool {
        true
    }

    fn attach(&mut self, device: PciFunction, target: DetachTarget, root: u64) -> Outcome {
        let seal = &mut self.seal;
        let Some(ir) = &seal.ir else { return Err("ir_token_missing") };
        let context = context_of(seal.contexts, device.bus)?;
        let attached = attach_vtd_domain_queued(
            &mut seal.owner, &mut self.unit, seal.declared, &seal.root, ir, seal.root_table, context, device,
            target.domain_id(), root, MAX_POLLS,
        )
        .map_err(refused("attach"))?;
        if attached.domain_id() != target.domain_id() || attached.second_level_root() != root {
            return Err("attach_record_mismatch");
        }
        Ok(())
    }

    fn flush(&mut self, applied: DmaTablesApplied) -> Result<InvalidationEvidence, &'static str> {
        flush(&mut self.unit, &mut self.seal, applied).map(Into::into)
    }

    fn observe(
        &mut self,
        device: PciFunction,
        id: u16,
        tables: &[u64; SECOND_LEVEL_PAGES],
    ) -> Result<DmaIsolationEvidence, &'static str> {
        // Every context table is the kernel's: a root entry pointing at any
        // other page could not be ruled out as a sharer.
        context_of(self.seal.contexts, device.bus)?;
        let contexts = &*self.seal.contexts;
        let owned: [u64; 1 + CONTEXTS + SECOND_LEVEL_PAGES] = core::array::from_fn(|index| match index {
            0 => self.root,
            index if index <= CONTEXTS => contexts.get(index - 1).map_or(0, |(_, table)| table.physical_address()),
            _ => tables[index - 1 - CONTEXTS],
        });
        Ok(vtd_probe::observe(
            self.unit.r32(VTD_REG_GSTS)?,
            self.unit.r64(VTD_REG_RTADDR)?,
            self.seal.declared.physical_address_width,
            self.unit.hhdm,
            &owned,
            location(device),
            Some(KernelDomain { domain_id: id, root: tables[0], address_width_code: 2, mappings_validated: true }),
        ))
    }

    fn clean(&mut self) -> Result<bool, &'static str> {
        self.unit.clean()
    }

    fn take_fault(&mut self) -> Result<Fault, &'static str> {
        self.unit.take_fault()
    }

    fn detach(&mut self, target: DetachTarget, root: u64) -> Result<DetachEvidence, &'static str> {
        let seal = &mut self.seal;
        let Some(ir) = &seal.ir else { return Err("ir_token_missing") };
        let device = target.device();
        let device =
            PciFunction { segment: device.segment, bus: device.bus, device: device.device, function: device.function };
        let context = context_of(seal.contexts, device.bus)?;
        let detached = detach_vtd_domain_queued(
            &mut seal.owner, &mut self.unit, seal.declared, &seal.root, ir, seal.root_table, context, target,
            root, MAX_POLLS,
        )
        .map_err(refused("detach"))?;
        if !detached.queued() || !context.is_absent(device) {
            return Err("detach_not_proven");
        }
        Ok(detached.into())
    }

    fn let_ring(&mut self, device: PciFunction, place: usize, vector: u8, cpu: u8) -> Result<(u32, u32), &'static str> {
        let seal = &mut self.seal;
        let Some(ir) = &seal.ir else { return Err("ir_token_missing") };
        let bell = self.bells.get_mut(place).filter(|bell| bell.is_none()).ok_or("interrupt_table_in_use")?;
        // The unit takes the entry from this device's requests only.
        let installed = install_vtd_irte(
            &mut seal.owner, &mut self.unit, seal.declared, ir, place as u16, vector, cpu, source_id(device), MAX_POLLS,
        )
        .map_err(refused("interrupt_entry"))?;
        let message = vtd_remapped_msi(installed.index());
        *bell = Some(installed);
        Ok(message)
    }

    fn hush(&mut self, _: PciFunction, place: usize) -> Outcome {
        let seal = &mut self.seal;
        let Some(ir) = &seal.ir else { return Err("ir_token_missing") };
        let installed = self.bells.get_mut(place).and_then(Option::take).ok_or("no_interrupt_table")?;
        remove_vtd_irte(&mut seal.owner, &mut self.unit, seal.declared, ir, installed, MAX_POLLS)
            .map(|_| ())
            .map_err(refused("interrupt_entry_removal"))
    }
}

/// Pages of the unit's registers, and frames the kernel keeps for it: the
/// canary, root table, bus 0's context table, then the interrupt remapping
/// table, the invalidation queue and its status, and last a context table for
/// each other bus a recorded device may sit on.
pub(crate) const VTD_PAGES: usize = 1;
pub(crate) const VTD_FRAMES: usize = 6 + OTHER_BUSES;
/// Buses other than 0 the desktop's devices may sit on, one for each kind.
const OTHER_BUSES: usize = crate::protected_devices::KINDS_COUNT;
/// Context tables at most: bus 0's and the others'.
const CONTEXTS: usize = 1 + OTHER_BUSES;

/// This kernel, or the one that brought it back from the disk, opened the
/// VT-d unit before and proved its shutdown.
static SHUT: AtomicBool = AtomicBool::new(false);
/// GSTS.IRTPS: the interrupt table's pointer was set.
const GSTS_INTERRUPT_TABLE_POINTER: u32 = crate::vtd_ir::VTD_GSTS_IRTPS;

/// The desktop behind a VT-d unit, whose registers `window` reaches. `quiet`
/// says on return that the unit no longer holds any of `frames`.
pub(crate) fn vtd(setup: &Setup<'_>, mut window: IommuMmioWindow<'_>, frames: &[u64; VTD_FRAMES], quiet: &mut bool) -> Outcome {
    let [canary, root_phys, context_phys, table, queue, status, other @ ..] = *frames;
    let (hhdm, declared) = (setup.hhdm, setup.declared);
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
    let status = unit.r32(VTD_REG_GSTS)?;
    // As the last round left it, if nothing reset it since: its two pointers
    // stay set. Nothing else opens the unit.
    let shut = SHUT.load(Ordering::Relaxed) && status == GSTS_ROOT_TABLE_POINTER | GSTS_INTERRUPT_TABLE_POINTER;
    if status & (GSTS_TES | GSTS_ROOT_TABLE_POINTER | GSTS_QIES | GSTS_IRES) != 0 && !shut {
        return Err("unit_already_active");
    }
    if !unit.clean()? {
        return Err("fault_pending_before_setup");
    }
    // Bus 0's table, then one for each other bus a recorded device sits on.
    let (others, buses) = setup.buses();
    let table_of = |phys: u64| {
        VtdContextTable::new(table_page(hhdm, phys), phys, declared.segment, width).map_err(|_| "context_table_new")
    };
    let [a, b, c, d, e] = other;
    let mut contexts = [
        (0, table_of(context_phys)?),
        (others[0], table_of(a)?),
        (others[1], table_of(b)?),
        (others[2], table_of(c)?),
        (others[3], table_of(d)?),
        (others[4], table_of(e)?),
    ];
    let contexts = &mut contexts[..=buses];
    let mut root = VtdRootTable::new(table_page(hhdm, root_phys), root_phys, declared.segment, width)
        .map_err(|_| "root_table_new")?;
    for (bus, context) in contexts.iter() {
        root.install_context_table(*bus, context).map_err(|_| "root_entry")?;
    }

    // From here the unit may hold our tables: only its proven shutdown gives
    // them back.
    *quiet = false;
    let mut owner = claim_vtd_unit(declared).map_err(refused("claim_unit"))?;
    if shut {
        owner.expect_latched();
    }
    let token = publish_and_verify_vtd_root_table(&mut owner, &mut unit, declared, root_phys, MAX_POLLS)
        .map_err(refused("root_publish"))?;
    let mut live = Vtd {
        unit,
        seal: Seal { owner, declared, root: token, root_table: &root, contexts, ir: None },
        root: root_phys,
        bells: [const { None }; SLOTS],
    };
    let entered = (|| {
        let Vtd { unit, seal, .. } = &mut live;
        let ir = enable_vtd_interrupt_remapping(&mut seal.owner, unit, declared, MAX_POLLS)
            .map_err(refused("ir_enable"))?;
        unit.iec_queued += 1;
        let translating = enable_vtd_translation_under_ir(&mut seal.owner, unit, declared, &seal.root, &ir, MAX_POLLS)
            .map_err(refused("translation_on_under_ir"));
        seal.ir = Some(ir);
        translating?;
        if unit.clean()? { Ok(()) } else { Err("fault_after_enable") }
    })();
    let mut served = 0;
    if entered.is_ok() {
        serial::write_fmt(format_args!(
            "WOLFOS_DEVICES_BEGIN unit={:#x} version={version:#x} cap={cap:#x} ecap={ecap:#x} mgaw={} fault_records={record_count} bus_masters_stopped={} attached=0 te=1 ir=1\n",
            declared.register_base, caps.maximum_guest_address_width, setup.stopped,
        ));
        // With a device not proven quiet the unit stays on: translation is
        // all that holds it back.
        served = setup.desktop(canary, &mut live)?;
    }
    let Vtd { mut unit, mut seal, .. } = live;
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
    SHUT.store(true, Ordering::Relaxed);
    *quiet = true;
    entered?;
    ended(clean, hhdm, canary)?;
    serial::write_fmt(format_args!(
        "WOLFOS_DEVICES_OK served={served} iotlb_queued={} iotlb_register={} iec_queued={} iqa_latched={} canary_intact=1 te=0 ir=0\n",
        unit.iotlb_queued, unit.iotlb_register, unit.iec_queued, u8::from(unit.iqa_latched),
    ));
    Ok(())
}

/// Nothing was refused outside a probe, and the canary was never written.
fn ended(clean: Result<bool, &'static str>, hhdm: u64, canary: u64) -> Outcome {
    if !clean? {
        return Err("fault_after_the_last_device");
    }
    if page_bytes(hhdm, canary).iter().any(|byte| *byte != CANARY) {
        return Err("canary_written");
    }
    Ok(())
}

struct AmdVi<'u, 'p> {
    window: IommuMmioWindow<'u>,
    hhdm: u64,
    declared: DeclaredUnit,
    owner: AmdViUnitOwner,
    bases: AmdViBasesVerified,
    commands: AmdViCommandBuffer<'p>,
    completion: &'p AmdViCompletionWord,
    completion_phys: u64,
    device_table: AmdViDeviceTable<'p>,
    log: AmdViEventLog<'p>,
    /// The table of 512 empty interrupt entries every device points at but
    /// those in `bells`, whose own have one entry that is not.
    interrupts: u64,
    own_interrupts: [u64; OWN_TABLES],
    bells: [Option<(PciFunction, u32)>; SLOTS],
    fault: Option<Fault>,
    /// The log held something that is not a refused DMA, or lost a record:
    /// what the unit saw is not known any more.
    unknown: bool,
    flushes: u32,
}

impl AmdVi<'_, '_> {
    fn entries(&self, table: u64) -> &[u32] {
        // SAFETY: the frame is the kernel's and only the unit reads it too;
        // 512 four-byte entries fill half of it. `let_entry` is not called
        // while the slice is in use.
        unsafe { core::slice::from_raw_parts((self.hhdm + table) as *const u32, AMDVI_BLOCKING_IRT_ENTRIES) }
    }

    fn blocking_table(&self) -> Option<u64> {
        amdvi_blocking_irt_ok(self.entries(self.interrupts)).then_some(self.interrupts)
    }

    /// The table of the device attached at `place`.
    fn own_table(&self, place: usize) -> u64 {
        self.own_interrupts[place / 2] + (place % 2) as u64 * PAGE / 2
    }

    /// Its first entry, the only one that is ever written.
    fn let_entry(&mut self, place: usize, entry: u32) {
        // SAFETY: the frame is the kernel's; the unit reads an entry whole.
        unsafe { ((self.hhdm + self.own_table(place)) as *mut u32).write_volatile(entry) };
    }

    /// The table `device`'s interrupts go through, if it lets none through but
    /// the one that `device` may send.
    fn table_of(&self, device: PciFunction) -> Option<u64> {
        let place = self.bells.iter().position(|bell| bell.is_some_and(|(of, _)| of == device));
        let Some(place) = place else { return self.blocking_table() };
        let (_, entry) = self.bells[place]?;
        let table = self.entries(self.own_table(place));
        (table[0] == entry && table[1..].iter().all(|other| *other == AMDVI_IRTE_BLOCKED)).then(|| self.own_table(place))
    }

    fn route(&mut self, device: PciFunction, tables: (u64, u64)) -> Outcome {
        route_amdvi_interrupts(
            &self.owner, &self.bases, &mut self.window, &mut self.commands, self.completion, self.completion_phys,
            &mut self.device_table, device, tables, MAX_REGISTER_POLLS,
        )
        .map_err(refused("interrupt_route"))
    }

    /// Take what the unit logged since the last time.
    fn drain(&mut self) -> Outcome {
        let (taken, ours) = (&mut self.fault, self.owner.register_base());
        let mut foreign = false;
        let drained = drain_amdvi_dma_faults(
            &self.owner, &self.bases, &mut self.window, &mut self.log, EVENT_LOG_RECORDS,
            |logged| {
                foreign |= logged.register_base() != ours;
                let fault = logged.fault();
                if let Some(first) = taken {
                    first.overflow = true;
                    return;
                }
                let write = fault.access == Some(DmaAccess::DeviceWrite);
                *taken = Some(Fault {
                    address: fault.address & !(PAGE - 1),
                    source_id: source_id(fault.requester),
                    reason: if write { REASON_WRITE } else { 0 },
                    read: !write,
                    overflow: false,
                });
            },
        )
        .map_err(refused("event_log"))?;
        self.unknown |= foreign || drained.other != 0 || drained.overflowed || drained.truncated;
        Ok(())
    }
}

impl Remapper for AmdVi<'_, '_> {
    fn format(&self) -> DmaTableFormat {
        DmaTableFormat::AmdViMode4
    }

    // QEMU 8.2.2 logs nothing for an address without a leaf (ADR-0181).
    fn records_refusals(&self) -> bool {
        false
    }

    fn attach(&mut self, device: PciFunction, target: DetachTarget, root: u64) -> Outcome {
        attach_amdvi_domain(
            &self.owner, &self.bases, &mut self.window, &mut self.commands, self.completion, self.completion_phys,
            &mut self.device_table, target, root, MAX_REGISTER_POLLS,
        )
        .map_err(refused("attach"))?;
        if !self.device_table.routes(device, target.domain_id(), root) {
            return Err("attach_record_mismatch");
        }
        Ok(())
    }

    fn flush(&mut self, applied: DmaTablesApplied) -> Result<InvalidationEvidence, &'static str> {
        let evidence = invalidate_amdvi_domain(
            &self.owner, &self.bases, &mut self.window, &mut self.commands, self.completion, self.completion_phys,
            &self.device_table, applied, MAX_REGISTER_POLLS,
        )
        .map_err(refused("domain_flush"))?;
        self.flushes += 1;
        Ok(evidence.into())
    }

    fn observe(
        &mut self,
        device: PciFunction,
        id: u16,
        tables: &[u64; SECOND_LEVEL_PAGES],
    ) -> Result<DmaIsolationEvidence, &'static str> {
        let read = "iommu_register_read";
        let table = self.device_table.register_value() & !(PAGE - 1);
        Ok(amd_probe::observe(
            self.window.read64(AMDVI_REG_CONTROL).map_err(|_| read)?,
            self.window.read64(AMDVI_REG_DEVICE_TABLE_BASE).map_err(|_| read)?,
            self.declared.physical_address_width,
            self.hhdm,
            (table, DEVICE_TABLE_PAGES),
            self.table_of(device),
            location(device),
            Some(KernelDomain {
                domain_id: id, root: tables[0], address_width_code: FOUR_LEVELS, mappings_validated: true,
            }),
        ))
    }

    fn clean(&mut self) -> Result<bool, &'static str> {
        self.drain()?;
        Ok(self.fault.is_none() && !self.unknown)
    }

    fn take_fault(&mut self) -> Result<Fault, &'static str> {
        self.drain()?;
        if self.unknown {
            return Err("event_log_incomplete");
        }
        self.fault.take().ok_or("no_fault_recorded")
    }

    fn detach(&mut self, target: DetachTarget, root: u64) -> Result<DetachEvidence, &'static str> {
        detach_amdvi_domain(
            &self.owner, &self.bases, &mut self.window, &mut self.commands, self.completion, self.completion_phys,
            &mut self.device_table, target, root, MAX_REGISTER_POLLS,
        )
        .map(Into::into)
        .map_err(refused("detach"))
    }

    fn let_ring(&mut self, device: PciFunction, place: usize, vector: u8, cpu: u8) -> Result<(u32, u32), &'static str> {
        if self.bells.get(place).is_none_or(Option::is_some) || !amdvi_blocking_irt_ok(self.entries(self.own_table(place))) {
            return Err("interrupt_table_in_use");
        }
        let entry = amdvi_irte(vector, cpu).map_err(|_| "interrupt_entry")?;
        let (address, data) = amdvi_remappable_msi(0, AMDVI_IRT_MAX_LEN_FIELD).map_err(|_| "interrupt_message")?;
        let address = u32::try_from(address).map_err(|_| "interrupt_message")?;
        // Nothing looks at the table yet.
        self.let_entry(place, entry);
        if let Err(why) = self.route(device, (self.interrupts, self.own_table(place))) {
            self.let_entry(place, AMDVI_IRTE_BLOCKED);
            return Err(why);
        }
        self.bells[place] = Some((device, entry));
        Ok((address, data))
    }

    fn hush(&mut self, device: PciFunction, place: usize) -> Outcome {
        if self.bells.get(place).copied().flatten().is_none_or(|(of, _)| of != device) {
            return Err("no_interrupt_table");
        }
        self.route(device, (self.own_table(place), self.interrupts))?;
        self.let_entry(place, AMDVI_IRTE_BLOCKED);
        self.bells[place] = None;
        Ok(())
    }
}

/// As `VTD_PAGES` and `VTD_FRAMES`: the device table, whose two frames lie
/// side by side, the canary, the command ring, its completion word, the event
/// log and the interrupt table that lets nothing through.
pub(crate) const AMDVI_PAGES: usize = crate::amdvi_unit::REGISTER_BYTES / PAGE as usize;
/// Last the tables of the devices that may interrupt, two in a frame.
pub(crate) const AMDVI_FRAMES: usize = 7 + OWN_TABLES;
const OWN_TABLES: usize = SLOTS.div_ceil(2);
const _: () = assert!(DEVICE_TABLE_PAGES == 2);

/// No entry lets its device through, and each points its interrupts at the
/// table at `interrupts`.
fn blocks_everything(table: &AmdViDeviceTable<'_>, interrupts: u64) -> bool {
    table.default_deny_audit() == Some(0)
        && table.interrupt_audit(interrupts).is_some_and(|audit| {
            audit.blocking == table.covered_device_ids() && audit.own == 0 && audit.untranslated == 0
        })
}

/// As `vtd`, behind an AMD-Vi unit.
pub(crate) fn amdvi(
    setup: &Setup<'_>,
    mut window: IommuMmioWindow<'_>,
    frames: &[u64; AMDVI_FRAMES],
    quiet: &mut bool,
) -> Outcome {
    let [table, table_next, canary, ring, completion_phys, events, interrupts, own_interrupts @ ..] = *frames;
    let (hhdm, declared) = (setup.hhdm, setup.declared);
    let width = declared.physical_address_width;
    let original = UnitRegisters::read(&mut window).ok_or("iommu_register_read")?;
    if !original.idle() {
        return Err("unit_already_active");
    }
    // SAFETY: the two frames lie side by side, so the HHDM maps them so too;
    // every frame here is aligned, zeroed and the kernel's, and each is
    // reached through the one view made of it.
    let pages =
        unsafe { core::slice::from_raw_parts_mut((hhdm + table) as *mut IommuTablePage, DEVICE_TABLE_PAGES) };
    let table_frames = [table, table_next];
    let mut device_table =
        AmdViDeviceTable::new(pages, &table_frames, declared.segment, width).map_err(refused("device_table_new"))?;
    let covered = device_table.covered_device_ids();
    // No device is let through, and none may raise an interrupt.
    let blocked = device_table.block_interrupts(interrupts, &[]).map_err(refused("interrupt_block"))?;
    if blocked != covered || !blocks_everything(&device_table, interrupts) {
        return Err("device_table_not_blocking");
    }
    // SAFETY: as above.
    let ring_page = unsafe { &mut *((hhdm + ring) as *mut AmdViCommandPage) };
    let commands =
        AmdViCommandBuffer::new(ring_page, ring, declared.segment, width, 0).map_err(refused("command_buffer_new"))?;
    // SAFETY: as above.
    let event_page = unsafe { &mut *((hhdm + events) as *mut AmdViEventPage) };
    let log = AmdViEventLog::new(event_page, events, declared.segment, width).map_err(refused("event_log_new"))?;
    // SAFETY: as above; the unit stores into the word, which is only ever
    // read and written volatile.
    let completion = unsafe { &*((hhdm + completion_phys) as *const AmdViCompletionWord) };

    // As in `vtd`: from here only the proven shutdown gives the frames back.
    *quiet = false;
    let mut owner = claim_amdvi_unit(declared).map_err(refused("claim_unit"))?;
    let bases = publish_and_verify_amdvi_bases(
        &mut owner, &mut window, declared, device_table.register_value(), commands.register_value(),
        log.register_value(),
    )
    .map_err(refused("bases_publish"))?;
    let enabled = enable_amdvi_unit_os_after_bases_verified(
        &mut owner, &mut window, declared, CONTROL_COMMAND_BUFFER_ENABLE | AMDVI_CONTROL_EVENT_LOG_ENABLE,
        MAX_REGISTER_POLLS, bases,
    );
    let mut live = AmdVi {
        window, hhdm, declared, owner, bases, commands, completion, completion_phys, device_table, log, interrupts,
        own_interrupts, bells: [None; SLOTS],
        fault: None, unknown: false, flushes: 0,
    };
    let entered = (|| {
        enabled.map_err(refused("unit_enable"))?;
        let running = live.window.read64(AMDVI_REG_STATUS).map_err(|_| "iommu_register_read")?;
        if running & AMDVI_STATUS_COMMAND_BUFFER_RUNNING == 0 || running & AMDVI_STATUS_EVENT_LOG_RUNNING == 0 {
            return Err("unit_not_running");
        }
        let forgotten = forget_amdvi_devices(
            &live.owner, &live.bases, &mut live.window, &mut live.commands, live.completion, completion_phys,
            &live.device_table, MAX_REGISTER_POLLS,
        )
        .map_err(refused("device_table_flush"))?;
        if forgotten != covered {
            return Err("device_table_flush");
        }
        if live.clean()? { Ok(()) } else { Err("fault_after_enable") }
    })();
    let mut served = 0;
    if entered.is_ok() {
        serial::write_fmt(format_args!(
            "WOLFOS_DEVICES_BEGIN unit={:#x} family=amdvi efr={:#x} covered={covered} blocked={blocked} bus_masters_stopped={} attached=0 te=1 ir=1\n",
            declared.register_base, original.extended_features, setup.stopped,
        ));
        served = setup.desktop(canary, &mut live)?;
    }
    let clean = live.clean();
    let still_blocked = blocks_everything(&live.device_table, interrupts) && live.blocking_table().is_some()
        && (0..SLOTS).all(|place| amdvi_blocking_irt_ok(live.entries(live.own_table(place))));
    let AmdVi { mut window, mut owner, flushes, .. } = live;
    revoke_amdvi_bases_verified(&mut owner);
    match stop_unit(&mut owner, &mut window, declared, original.snapshot) {
        Ok(base) if base == declared.register_base => {}
        Ok(_) => return Err("shutdown_of_another_unit"),
        Err(StopFailure::Restore) => return Err("unit_not_restored"),
        Err(StopFailure::Shutdown(error)) => return Err(refused("unit_shutdown")(error)),
    }
    *quiet = true;
    entered?;
    ended(clean, hhdm, canary)?;
    if !still_blocked {
        return Err("device_table_not_blocking");
    }
    serial::write_fmt(format_args!(
        "WOLFOS_DEVICES_OK served={served} family=amdvi domain_flushes={flushes} canary_intact=1 te=0 ir=0\n",
    ));
    Ok(())
}
