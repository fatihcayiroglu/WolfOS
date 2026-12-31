//! What every session behind an Intel VT-d unit shares (ADR-0200, ADR-0395,
//! ADR-0435): the unit's registers and fault records, the sealed state its
//! producers check, and publishing, checking and revoking the frames of one
//! device. `vtd_driver_proof` runs one driver over it, `protected_devices` several.

use crate::dma_protection::{
    DmaAccess as PolicyAccess, DmaDomain, DmaMappingLease, InvalidationCompletion,
    InvalidationEvidence, InvalidationRequest, PciDevice,
};
use crate::iommu_backend::{
    DeclaredUnit, DmaAccess, DmaPageTables, DmaTablesApplied, IommuError, IommuMmioWindow, IommuTablePage,
    IommuUnitRegisters, PciFunction, VTD_IR_TABLE_ENTRIES, VTD_REG_CAP, VTD_REG_ECAP,
    VTD_REG_FSTS, VTD_REG_VERSION, VtdCapabilities,
    VtdContextTable, VtdIotlbGranularity, VtdIrEnabled, VtdIrFrames, VtdIrPlatform, VtdRootTable,
    VtdDomainIotlbFlushed, VtdRootTableVerified, VtdUnitOwner, flush_vtd_domain_iotlb_queued,
};
#[cfg(not(protected_desktop))]
use crate::iommu_backend::{VTD_REG_GCMD, VTD_REG_GSTS, flush_vtd_domain_iotlb};
use crate::serial;
#[cfg(not(protected_desktop))]
use crate::vtd_ir_layout::{GSTS_IRES, GSTS_QIES, GSTS_TES};
#[cfg(not(protected_desktop))]
use crate::vtd_driver_proof::TAG;
#[cfg(protected_desktop)]
use crate::protected_devices::TAG;

pub(crate) const PAGE_BYTES: usize = 4096;
pub(crate) const PAGE: u64 = PAGE_BYTES as u64;
pub(crate) const MAX_POLLS: usize = 1_000_000;
pub(crate) const IOVA_WIDTH: u8 = 48;
/// Pages for one device's second-level tables: one for each level, as its
/// frames' addresses lie side by side.
pub(crate) const SECOND_LEVEL_PAGES: usize = 4;
/// What the canary frame, which no domain maps, holds.
pub(crate) const CANARY: u8 = 0x5a;
/// What a frame holds before a read that must not reach it.
pub(crate) const MARK: u8 = 0xee;

pub(crate) const GSTS_ROOT_TABLE_POINTER: u32 = 1 << 30;
const FSTS_PFO: u32 = 1;
const FSTS_PPF: u32 = 1 << 1;
const FRCD_FAULT: u64 = 1 << 63;
const FRCD_READ: u64 = 1 << 62;
/// VT-d fault reason: write to a page without write permission.
pub(crate) const REASON_WRITE: u8 = 5;

/// One device's frames: where they are, the address the device uses for
/// role 0 (the others follow, a page each) and the least access each needs.
#[derive(Clone, Copy)]
pub(crate) struct Mapped<const N: usize> {
    pub(crate) phys: [u64; N],
    pub(crate) base: u64,
    pub(crate) access: [(bool, bool); N],
}

impl<const N: usize> Mapped<N> {
    pub(crate) fn iova(&self, role: usize) -> u64 {
        self.base + role as u64 * PAGE
    }
}

pub(crate) fn policy(device: PciFunction) -> PciDevice {
    PciDevice { segment: device.segment, bus: device.bus, device: device.device, function: device.function }
}

pub(crate) fn source_id(device: PciFunction) -> u16 {
    u16::from(device.bus) << 8 | u16::from(device.device) << 3 | u16::from(device.function)
}

/// The unit's register page, plus the three PMM frames the
/// interrupt-remapping producer publishes (table, queue, status), reached
/// through the HHDM. Every IR or queue write is volatile and its cache
/// line is flushed, so no coherency capability is relied on.
pub(crate) struct Unitregs<'a> {
    pub(crate) window: IommuMmioWindow<'a>,
    pub(crate) hhdm: u64,
    pub(crate) ir: VtdIrFrames,
    pub(crate) fault_records: u64,
    pub(crate) record_count: u64,
    /// Completed IOTLB invalidations, by path; each one was proven by a
    /// sealed producer and accepted by the DMA ledger.
    pub(crate) iotlb_register: u32,
    pub(crate) iotlb_queued: u32,
    /// Global interrupt-entry invalidations queued (one, on IR enable).
    pub(crate) iec_queued: u32,
    /// IQA read back after IR is off as the queue this run programmed:
    /// QEMU 8.2.2 reads IQA from the address latched at QI enable.
    pub(crate) iqa_latched: bool,
}

fn flush_line(address: u64) {
    // SAFETY: `address` is inside a frame this proof owns and the HHDM
    // maps; CLFLUSH and MFENCE have no other effect.
    unsafe {
        core::arch::asm!("clflush [{0}]", "mfence", in(reg) address, options(nostack, preserves_flags));
    }
}

impl IommuUnitRegisters for Unitregs<'_> {
    fn register_base(&self) -> u64 {
        self.window.physical_base()
    }
    fn read32(&mut self, offset: u64) -> Result<u32, IommuError> {
        self.window.read32(offset)
    }
    fn write32(&mut self, offset: u64, value: u32) -> Result<(), IommuError> {
        self.window.write32(offset, value)
    }
    fn read64(&mut self, offset: u64) -> Result<u64, IommuError> {
        self.window.read64(offset)
    }
    fn write64(&mut self, offset: u64, value: u64) -> Result<(), IommuError> {
        self.window.write64(offset, value)
    }
}

impl VtdIrPlatform for Unitregs<'_> {
    fn ir_frames(&self) -> VtdIrFrames {
        self.ir
    }
    fn write_irte(&mut self, index: usize, entry: [u64; 2]) {
        assert!(index < VTD_IR_TABLE_ENTRIES);
        let at = self.hhdm + self.ir.table + index as u64 * 16;
        // SAFETY: index is inside the owned 4 KiB table frame.
        unsafe { (at as *mut [u64; 2]).write_volatile(entry) };
        flush_line(at);
    }
    fn read_irte(&mut self, index: usize) -> [u64; 2] {
        assert!(index < VTD_IR_TABLE_ENTRIES);
        // SAFETY: as above.
        unsafe { ((self.hhdm + self.ir.table + index as u64 * 16) as *const [u64; 2]).read_volatile() }
    }
    fn write_descriptor(&mut self, slot: u16, descriptor: [u64; 2]) {
        assert!(slot < 256);
        let at = self.hhdm + self.ir.queue + u64::from(slot) * 16;
        // SAFETY: slot is inside the owned 4 KiB queue frame.
        unsafe { (at as *mut [u64; 2]).write_volatile(descriptor) };
        flush_line(at);
    }
    fn read_descriptor(&mut self, slot: u16) -> [u64; 2] {
        assert!(slot < 256);
        // SAFETY: as above.
        unsafe { ((self.hhdm + self.ir.queue + u64::from(slot) * 16) as *const [u64; 2]).read_volatile() }
    }
    fn write_status(&mut self, value: u32) {
        let at = self.hhdm + self.ir.status;
        // SAFETY: the status word lies in its own owned frame.
        unsafe { (at as *mut u32).write_volatile(value) };
        flush_line(at);
    }
    fn read_status(&mut self) -> u32 {
        // SAFETY: as above.
        unsafe { ((self.hhdm + self.ir.status) as *const u32).read_volatile() }
    }
}

impl Unitregs<'_> {
    pub(crate) fn r32(&mut self, offset: u64) -> Result<u32, &'static str> {
        self.window.read32(offset).map_err(|_| "iommu_register_read")
    }

    pub(crate) fn r64(&mut self, offset: u64) -> Result<u64, &'static str> {
        self.window.read64(offset).map_err(|_| "iommu_register_read")
    }

    fn w32(&mut self, offset: u64, value: u32) -> Result<(), &'static str> {
        self.window.write32(offset, value).map_err(|_| "iommu_register_write")
    }

    fn w64(&mut self, offset: u64, value: u64) -> Result<(), &'static str> {
        self.window.write64(offset, value).map_err(|_| "iommu_register_write")
    }

    #[cfg(not(protected_desktop))]
    fn wait32(&mut self, offset: u64, mask: u32, set: bool) -> Result<(), &'static str> {
        for _ in 0..MAX_POLLS {
            if (self.r32(offset)? & mask != 0) == set {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("iommu_status_timeout")
    }

    /// Translation off before interrupt remapping exists (no persistent
    /// enable but TE is on then; RTPS is a one-shot status).
    #[cfg(not(protected_desktop))]
    pub(crate) fn translation_off_before_ir(&mut self) -> Result<(), &'static str> {
        if self.r32(VTD_REG_GSTS)? & (GSTS_QIES | GSTS_IRES) != 0 {
            return Err("translation_off_with_ir_on");
        }
        self.w32(VTD_REG_GCMD, 0)?;
        self.wait32(VTD_REG_GSTS, GSTS_TES, false)
    }

    /// Every fault record that is present, with nothing else pending.
    pub(crate) fn clean(&mut self) -> Result<bool, &'static str> {
        if self.r32(VTD_REG_FSTS)? & (FSTS_PPF | FSTS_PFO) != 0 {
            return Ok(false);
        }
        for index in 0..self.record_count {
            if self.r64(self.fault_records + index * 16 + 8)? & FRCD_FAULT != 0 {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The one recorded fault, then cleared. Overflow (further faults not
    /// recorded) is reported and cleared too; it does not hide the record.
    pub(crate) fn take_fault(&mut self) -> Result<Fault, &'static str> {
        let status = self.r32(VTD_REG_FSTS)?;
        if status & FSTS_PPF == 0 {
            return Err("no_fault_recorded");
        }
        let mut found = None;
        for index in 0..self.record_count {
            let at = self.fault_records + index * 16;
            let high = self.r64(at + 8)?;
            if high & FRCD_FAULT == 0 {
                continue;
            }
            if found.is_some() {
                return Err("more_than_one_fault_record");
            }
            found = Some(Fault {
                address: self.r64(at)? & !0xfff,
                source_id: high as u16,
                reason: (high >> 32) as u8,
                read: high & FRCD_READ != 0,
                overflow: status & FSTS_PFO != 0,
            });
            self.w64(at + 8, FRCD_FAULT)?;
        }
        if status & FSTS_PFO != 0 {
            self.w32(VTD_REG_FSTS, FSTS_PFO)?;
        }
        let fault = found.ok_or("fault_status_without_record")?;
        if !self.clean()? {
            return Err("fault_not_cleared");
        }
        Ok(fault)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Fault {
    pub(crate) address: u64,
    pub(crate) source_id: u16,
    pub(crate) reason: u8,
    pub(crate) read: bool,
    pub(crate) overflow: bool,
}

impl Fault {
    pub(crate) fn is_denied_write(&self, address: u64, device: PciFunction) -> bool {
        self.address == address
            && self.source_id == source_id(device)
            && self.reason == REASON_WRITE
            && !self.read
    }
}

pub(crate) fn table_page<'a>(hhdm: u64, physical: u64) -> &'a mut IommuTablePage {
    // SAFETY: the frame was allocated for this proof, is mapped by the HHDM
    // and is referenced only through the one table built over it.
    unsafe { &mut *((hhdm + physical) as *mut IommuTablePage) }
}

pub(crate) fn page_bytes(hhdm: u64, physical: u64) -> &'static mut [u8; PAGE_BYTES] {
    // SAFETY: as above, for the canary frame.
    unsafe { &mut *((hhdm + physical) as *mut [u8; PAGE_BYTES]) }
}

/// Ledger and page tables must agree on every role and both directions,
/// and both must match the role's intended access.
pub(crate) fn agrees<const N: usize>(
    domain: &DmaDomain<N>,
    tables: &DmaPageTables<'_>,
    device: PciFunction,
    frames: &Mapped<N>,
    role: usize,
    mapped: bool,
) -> Result<(), &'static str> {
    let (read, write) = if mapped {
        frames.access[role]
    } else {
        (false, false)
    };
    for (access, policy_access, want) in [
        (DmaAccess::DeviceRead, PolicyAccess::DeviceRead, read),
        (DmaAccess::DeviceWrite, PolicyAccess::DeviceWrite, write),
    ] {
        let translated = tables
            .translate(device, frames.iova(role), access)
            .map_err(|_| "translate_failed")?;
        let permitted = domain.permits_access(policy(device), frames.iova(role), PAGE, policy_access);
        let expected = want.then_some(frames.phys[role]);
        if translated != expected || permitted != want {
            return Err("ledger_and_tables_disagree");
        }
    }
    Ok(())
}

/// The owner-gated state every sealed producer checks: the unit's
/// exclusive owner, the verified root-table token with the tables it
/// names, and, once interrupt remapping is on, its token (ADR-0200).
pub(crate) struct Seal<'t, 'p> {
    pub(crate) owner: VtdUnitOwner,
    pub(crate) declared: DeclaredUnit,
    pub(crate) root: VtdRootTableVerified,
    pub(crate) root_table: &'t VtdRootTable<'p>,
    /// The context table of each bus the root table points at, with its bus.
    pub(crate) contexts: &'t mut [(u8, VtdContextTable<'p>)],
    pub(crate) ir: Option<VtdIrEnabled>,
}

/// The context table the root table points at for `bus`.
pub(crate) fn context_of<'a, 'p>(
    contexts: &'a mut [(u8, VtdContextTable<'p>)],
    bus: u8,
) -> Result<&'a mut VtdContextTable<'p>, &'static str> {
    contexts.iter_mut().find(|(of, _)| *of == bus).map(|(_, table)| table).ok_or("no_context_table_for_bus")
}

/// A sealed producer refused: say which, with its error, for the log.
pub(crate) fn refused(stage: &'static str) -> impl Fn(IommuError) -> &'static str {
    move |error| {
        serial::write_fmt(format_args!(
            "WOLFOS_{TAG}_IOMMU_PRODUCER stage={stage} error={error:?}\n"
        ));
        stage
    }
}

/// Apply one ledger request to the page tables, then have `flush` prove the
/// invalidation through a sealed producer of the unit. The ledger accepts the
/// completion only with that producer's evidence for this exact request
/// (ADR-0140); any failure records the request failed.
pub(crate) fn complete<const N: usize, E: Into<InvalidationEvidence>>(
    domain: &mut DmaDomain<N>,
    request: InvalidationRequest,
    tables: &mut DmaPageTables<'_>,
    flush: impl FnOnce(DmaTablesApplied) -> Result<E, &'static str>,
) -> Result<InvalidationCompletion, &'static str> {
    match tables.apply(request).map_err(refused("table_apply")).and_then(flush) {
        Ok(evidence) => domain
            .record_invalidation_complete(evidence)
            .map_err(|_| "ledger_rejected_completion"),
        Err(reason) => {
            let _ = domain.record_invalidation_failed(request);
            Err(reason)
        }
    }
}

/// The sealed VT-d flush for the unit's mode: the register producer before
/// interrupt remapping, the queued one after (VT-d forbids register
/// invalidation while QI is on).
pub(crate) fn flush(
    unit: &mut Unitregs<'_>,
    seal: &mut Seal<'_, '_>,
    applied: DmaTablesApplied,
) -> Result<VtdDomainIotlbFlushed, &'static str> {
    let context = &*context_of(seal.contexts, applied.request().device().bus)?;
    match &seal.ir {
        #[cfg(protected_desktop)]
        None => Err("ir_token_missing"),
        #[cfg(not(protected_desktop))]
        None => {
            let evidence = flush_vtd_domain_iotlb(
                &seal.owner,
                &seal.root,
                unit,
                seal.root_table,
                context,
                applied,
                MAX_POLLS,
            )
            .map_err(refused("iotlb_register"))?;
            unit.iotlb_register += 1;
            Ok(evidence)
        }
        Some(ir) => {
            let evidence = flush_vtd_domain_iotlb_queued(
                &mut seal.owner,
                unit,
                seal.declared,
                &seal.root,
                ir,
                seal.root_table,
                context,
                applied,
                MAX_POLLS,
            )
            .map_err(refused("iotlb_queued"))?;
            if !evidence.queued() || evidence.granularity() != VtdIotlbGranularity::Domain {
                return Err("iotlb_queued_granularity");
            }
            unit.iotlb_queued += 1;
            Ok(evidence)
        }
    }
}

pub(crate) fn revoke<const N: usize, E: Into<InvalidationEvidence>>(
    domain: &mut DmaDomain<N>,
    tables: &mut DmaPageTables<'_>,
    leases: &mut [Option<DmaMappingLease>; N],
    frames: &Mapped<N>,
    role: usize,
    flush: impl FnOnce(DmaTablesApplied) -> Result<E, &'static str>,
) -> Result<(), &'static str> {
    let lease = leases[role].take().ok_or("role_not_mapped")?;
    let request = domain.unmap(lease).map_err(|_| "ledger_unmap")?;
    let completion = complete(domain, request, tables, flush)?;
    let InvalidationCompletion::Revoked(range) = completion else {
        return Err("revocation_record_mismatch");
    };
    if range.into_physical_range() != (frames.phys[role], PAGE) {
        return Err("revocation_record_mismatch");
    }
    Ok(())
}

/// Domain identifiers in use at once: at most a device in each slot, and the
/// identifiers below them.
pub(crate) const DOMAINS: u32 = 8;

/// What a unit's own registers say of it.
pub(crate) struct Described {
    pub(crate) version: u32,
    pub(crate) cap: u64,
    pub(crate) ecap: u64,
    pub(crate) caps: VtdCapabilities,
    /// The fault records' offset, and how many there are.
    pub(crate) fault_records: u64,
    pub(crate) record_count: u64,
}

/// Read the unit through `window`; one that lays its fault or IOTLB
/// registers outside its first page is refused.
pub(crate) fn describe(window: &mut IommuMmioWindow<'_>, base: u64, width: u8) -> Result<Described, &'static str> {
    let read = "iommu_register_read";
    let version = window.read32(VTD_REG_VERSION).map_err(|_| read)?;
    let cap = window.read64(VTD_REG_CAP).map_err(|_| read)?;
    let ecap = window.read64(VTD_REG_ECAP).map_err(|_| read)?;
    // What the driver needs, named (ADR-0607); the domains are each
    // device's and one more.
    wolfos_model::unit_evidence::vtd(cap, ecap, DOMAINS)?;
    let caps = VtdCapabilities::from_snapshot(base, width, version, cap, ecap).map_err(|_| "unit_capabilities_rejected")?;
    let fault_records = (cap >> 24 & 0x3ff) * 16;
    let record_count = (cap >> 40 & 0xff) + 1;
    let iotlb = (ecap >> 8 & 0x3ff) * 16 + 8;
    if fault_records < 0x40 || fault_records + record_count * 16 > PAGE || iotlb < 0x48 || iotlb + 8 > PAGE {
        return Err("register_layout_outside_page");
    }
    Ok(Described { version, cap, ecap, caps, fault_records, record_count })
}
