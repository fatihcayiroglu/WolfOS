//! QEMU proof: the native NVMe driver core running behind an Intel VT-d
//! domain, with every controller access translated and checked.
//!
//! ACPI discovery records the single DMAR remapping unit, confirms that
//! the NVMe function is in its scope and records the DMAR resolution of that
//! function (`acpi_tables::TranslatedEndpoint`). After the APs park, the BSP
//! (interrupts off) stops every bus master on bus 0 and builds, all through
//! the sealed API (ADR-0200): a domain id leased from a `DomainIdAllocator`,
//! a `DmaDomain` bound to the resolved endpoint, second-level tables over
//! `PinnedTableFrames` pinned for that domain, a context entry for the NVMe
//! function only and a legacy-mode root table. Each of the driver's eight
//! frames is mapped at its own I/O virtual address far above RAM, with the
//! least access its role needs: submission queues read-only, completion
//! queues and the identify page write-only, the read targets write-only and
//! the write source both. The ledger (`dma_protection::DmaDomain`) records a
//! mapping only on invalidation evidence produced by the unit, never on the
//! smoke's own word, and every translation is checked against it.
//!
//! The unit is claimed once (`claim_vtd_unit`); its root table is published
//! and read back (`publish_and_verify_vtd_root_table`), and translation goes
//! on only with that token. Before interrupt remapping exists, each frame is
//! published through the register IOTLB producer. Before the controller may
//! master the bus, the driver binding gate reads its isolation evidence back
//! from the unit (`vtd_isolation_probe`): with translation alone, interrupt
//! remapping must be the one missing property. Translation then goes off,
//! interrupt remapping comes on through `enable_vtd_interrupt_remapping`
//! (an empty table, so every remappable interrupt is refused; queued
//! invalidation on), translation comes back under it, every property must
//! hold and `permits_dma` must be true. Remapping stays on for the whole
//! run, and from then on every IOTLB invalidation, including each
//! revocation and the domain detach, is queued and completed by a wait:
//! VT-d forbids register-based invalidation then.
//!
//! With translation on, the unchanged driver proof runs on those addresses:
//! reset, identify, polled I/O queue, reads, a write the host later finds in
//! the disk image, flush, a batch, an out-of-range read and two completion
//! ring wraps. No fault may be recorded. Then, on the same live queue:
//!
//! - a read aimed at the physical address of a canary frame the domain does
//!   not map is faulted by the remapping unit with the NVMe source-id, that
//!   address and a write reason, and the canary is untouched; the controller
//!   still completes a normal read afterwards;
//! - one read target is revoked (policy unmap, page-table unmap, domain
//!   IOTLB invalidation), and a read to its old address faults the same way
//!   while the frame keeps its marker bytes.
//!
//! The queues are deleted, the controller shut down and disabled, bus
//! mastering cleared, every mapping revoked and invalidated, translation
//! turned off, and all frames and table pages returned before success is
//! reported. Frames are kept, not freed, whenever the device or the unit
//! could not be proven quiet.
//!
//! Proof flavor only: `driver_security::native_binding_available` stays
//! false and no production DMA path is enabled.

use core::cell::UnsafeCell;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use limine::memmap::Entry;
use x86_64::structures::paging::OffsetPageTable;

use crate::acpi_tables::TranslatedEndpoint;
use crate::dma_protection::{
    DmaAccess as PolicyAccess, DmaDomain, DmaMappingLease, DmaPermissions as PolicyPermissions,
    DomainIdAllocator, InvalidationCompletion, InvalidationRequest, PciDevice,
};
use crate::driver_security::{DmaIsolationEvidence, PciLocation};
use crate::driver_security::vtd_isolation::KernelDomain;
use crate::ioapic_probe::{map_device_page, unmap_device_page};
use crate::iommu_backend::{
    DeclaredUnit, DmaAccess, DmaPageTables, DmaPermissions, DmaTableFormat, IommuError,
    IommuMmioWindow, IommuTablePage, IommuUnitRegisters, PciFunction, PinnedTableFrames,
    VTD_IR_TABLE_ENTRIES, VTD_REG_CAP, VTD_REG_ECAP, VTD_REG_FSTS, VTD_REG_GCMD, VTD_REG_GSTS,
    VTD_REG_RTADDR, VTD_REG_VERSION, VtdCapabilities, VtdContextTable, VtdIotlbGranularity,
    VtdIrEnabled, VtdIrFrames, VtdIrPlatform, VtdRootTable, VtdRootTableVerified, VtdUnitOwner,
    claim_vtd_unit, detach_vtd_domain_queued, disable_vtd_interrupt_remapping,
    disable_vtd_translation_under_ir, enable_vtd_interrupt_remapping,
    enable_vtd_translation_under_ir, enable_vtd_unit_os_after_root_verified,
    flush_vtd_domain_iotlb, flush_vtd_domain_iotlb_queued, publish_and_verify_vtd_root_table,
    verify_vtd_unit_shutdown,
};
use crate::nvme_driver_smoke::{
    self as driver, ACQ, ASQ, COMMAND_BUS_MASTER, COMMAND_INTX_DISABLE, COMMAND_MEMORY, DATA_A,
    DATA_B, DATA_C, DOORBELL_SLOT, FRAMES, Frames, IDENTIFY, IOCQ, IOSQ, MARK, NSID, NVME_CLASS,
    PCI_COMMAND, Queue, REGISTER_SLOT, Regs,
};
use crate::nvme_layout::{self as layout, PAGE_BYTES};
use crate::pci::{self, PciAddress, config_read_u32, config_snapshot};
use crate::qemu_pci_write::config_write_u16;
use crate::vtd_ir_layout::{GSTS_IRES, GSTS_QIES, GSTS_TES, REG_IQA};
use crate::vtd_isolation_probe as probe;
use crate::{pmm, serial};

const PAGE: u64 = PAGE_BYTES as u64;
/// The remapping unit's register page, after the NVMe proofs' four slots.
const IOMMU_SLOT: u64 = REGISTER_SLOT + 4 * PAGE;
const DOMAIN: u16 = 1;
/// 256 GiB: above any RAM QEMU gives this proof, so an address the driver
/// used by mistake as physical could never alias a frame.
const IOVA_BASE: u64 = 0x0000_0040_0000_0000;
const IOVA_WIDTH: u8 = 48;
const SECOND_LEVEL_PAGES: usize = 4;
const CANARY: u8 = 0x5a;
const MAX_POLLS: usize = 1_000_000;

const GSTS_ROOT_TABLE_POINTER: u32 = 1 << 30;
const FSTS_PFO: u32 = 1;
const FSTS_PPF: u32 = 1 << 1;
const FRCD_FAULT: u64 = 1 << 63;
const FRCD_READ: u64 = 1 << 62;
/// VT-d fault reason: write to a page without write permission.
const REASON_WRITE: u8 = 5;

const PCI_CLASS_BRIDGE: u32 = 0x06_04;

/// Least access each frame role needs: (device reads, device writes).
const ROLE_ACCESS: [(bool, bool); FRAMES] = {
    let mut access = [(false, false); FRAMES];
    access[ASQ] = (true, false);
    access[ACQ] = (false, true);
    access[IOSQ] = (true, false);
    access[IOCQ] = (false, true);
    access[IDENTIFY] = (false, true);
    access[DATA_A] = (false, true);
    access[DATA_B] = (false, true);
    access[DATA_C] = (true, true);
    access
};

const UNIT_SET: u64 = 1 << 63;
static UNIT_BASE: AtomicU64 = AtomicU64::new(0);
/// width | segment << 8 | bus << 24 | device << 32 | function << 40 |
/// explicit scope << 48 | set << 63.
static UNIT_INFO: AtomicU64 = AtomicU64::new(0);

/// ACPI discovery: the single DMAR unit and whether the NVMe function was
/// named in its device scope (otherwise the unit includes all devices).
pub fn record_unit(
    register_base: u64,
    physical_width: u8,
    segment: u16,
    function: PciAddress,
    explicit_scope: bool,
) {
    UNIT_BASE.store(register_base, Ordering::Release);
    UNIT_INFO.store(
        UNIT_SET
            | u64::from(physical_width)
            | u64::from(segment) << 8
            | u64::from(function.bus) << 24
            | u64::from(function.device) << 32
            | u64::from(function.function) << 40
            | u64::from(explicit_scope) << 48,
        Ordering::Release,
    );
}

/// The DMAR resolution of the NVMe function (ADR-0143), recorded once on
/// the BSP during ACPI discovery, before any AP runs, and read once on the
/// BSP by [`verify`].
struct EndpointSlot(UnsafeCell<Option<TranslatedEndpoint>>);
// SAFETY: written once and read once, both on the BSP, ordered by
// ENDPOINT_SET (Release store after the write, Acquire load before the
// read); no other access exists.
unsafe impl Sync for EndpointSlot {}
static ENDPOINT: EndpointSlot = EndpointSlot(UnsafeCell::new(None));
static ENDPOINT_SET: AtomicBool = AtomicBool::new(false);

/// ACPI discovery: the endpoint the DMAR resolution assigns to the NVMe
/// function. Only the first record counts.
pub fn record_endpoint(endpoint: TranslatedEndpoint) {
    if ENDPOINT_SET.load(Ordering::Acquire) {
        return;
    }
    // SAFETY: see EndpointSlot; not yet published, so nothing reads it.
    unsafe { *ENDPOINT.0.get() = Some(endpoint) };
    ENDPOINT_SET.store(true, Ordering::Release);
}

fn recorded_endpoint() -> Option<TranslatedEndpoint> {
    if !ENDPOINT_SET.load(Ordering::Acquire) {
        return None;
    }
    // SAFETY: see EndpointSlot; published, and never written again.
    unsafe { *ENDPOINT.0.get() }
}

#[derive(Clone, Copy)]
struct Unit {
    base: u64,
    width: u8,
    device: PciFunction,
    explicit_scope: bool,
}

fn recorded_unit() -> Option<Unit> {
    let info = UNIT_INFO.load(Ordering::Acquire);
    if info & UNIT_SET == 0 {
        return None;
    }
    Some(Unit {
        base: UNIT_BASE.load(Ordering::Acquire),
        width: info as u8,
        device: PciFunction {
            segment: (info >> 8) as u16,
            bus: (info >> 24) as u8,
            device: (info >> 32) as u8,
            function: (info >> 40) as u8,
        },
        explicit_scope: (info >> 48) & 1 != 0,
    })
}

fn fail(reason: &str) -> bool {
    serial::write_fmt(format_args!("WOLFOS_NVME_IOMMU_ERROR reason={}\n", reason));
    false
}

fn iova(role: usize) -> u64 {
    IOVA_BASE + role as u64 * PAGE
}

fn source_id(device: PciFunction) -> u16 {
    u16::from(device.bus) << 8 | u16::from(device.device) << 3 | u16::from(device.function)
}

/// Clear bus mastering on every bus-0 function except `keep`. Returns how
/// many had it on. Bridges would put functions out of reach of this scan,
/// so one is refused rather than skipped.
fn quiesce_other_bus_masters(keep: PciAddress) -> Result<usize, &'static str> {
    let mut cleared = 0;
    for device in 0..32u8 {
        let multi = config_read_u32(
            PciAddress {
                bus: 0,
                device,
                function: 0,
            },
            0x0c,
        ) >> 16
            & 0x80
            != 0;
        for function in 0..if multi { 8u8 } else { 1 } {
            let address = PciAddress {
                bus: 0,
                device,
                function,
            };
            if config_read_u32(address, 0x00) == u32::MAX {
                continue;
            }
            if config_read_u32(address, 0x08) >> 16 == PCI_CLASS_BRIDGE {
                return Err("pci_bridge_present");
            }
            if address == keep {
                continue;
            }
            let command = config_read_u32(address, 0x04) as u16;
            if command & COMMAND_BUS_MASTER != 0 {
                config_write_u16(address, PCI_COMMAND, command & !COMMAND_BUS_MASTER);
                if config_read_u32(address, 0x04) as u16 & COMMAND_BUS_MASTER != 0 {
                    return Err("bus_master_stuck_on");
                }
                cleared += 1;
            }
        }
    }
    Ok(cleared)
}

/// The unit's register page, plus the three PMM frames the
/// interrupt-remapping producer publishes (table, queue, status), reached
/// through the HHDM. Every IR or queue write is volatile and its cache
/// line is flushed, so no coherency capability is relied on.
struct Unitregs<'a> {
    window: IommuMmioWindow<'a>,
    hhdm: u64,
    ir: VtdIrFrames,
    fault_records: u64,
    record_count: u64,
    /// Completed IOTLB invalidations, by path; each one was proven by a
    /// sealed producer and accepted by the DMA ledger.
    iotlb_register: u32,
    iotlb_queued: u32,
    /// Global interrupt-entry invalidations queued (one, on IR enable).
    iec_queued: u32,
    /// IQA read back after IR is off as the queue this run programmed:
    /// QEMU 8.2.2 reads IQA from the address latched at QI enable.
    iqa_latched: bool,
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
    fn r32(&mut self, offset: u64) -> Result<u32, &'static str> {
        self.window.read32(offset).map_err(|_| "iommu_register_read")
    }

    fn r64(&mut self, offset: u64) -> Result<u64, &'static str> {
        self.window.read64(offset).map_err(|_| "iommu_register_read")
    }

    fn w32(&mut self, offset: u64, value: u32) -> Result<(), &'static str> {
        self.window.write32(offset, value).map_err(|_| "iommu_register_write")
    }

    fn w64(&mut self, offset: u64, value: u64) -> Result<(), &'static str> {
        self.window.write64(offset, value).map_err(|_| "iommu_register_write")
    }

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
    fn translation_off_before_ir(&mut self) -> Result<(), &'static str> {
        if self.r32(VTD_REG_GSTS)? & (GSTS_QIES | GSTS_IRES) != 0 {
            return Err("translation_off_with_ir_on");
        }
        self.w32(VTD_REG_GCMD, 0)?;
        self.wait32(VTD_REG_GSTS, GSTS_TES, false)
    }

    /// Every fault record that is present, with nothing else pending.
    fn clean(&mut self) -> Result<bool, &'static str> {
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
    fn take_fault(&mut self) -> Result<Fault, &'static str> {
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
struct Fault {
    address: u64,
    source_id: u16,
    reason: u8,
    read: bool,
    overflow: bool,
}

impl Fault {
    fn is_denied_write(&self, address: u64, device: PciFunction) -> bool {
        self.address == address
            && self.source_id == source_id(device)
            && self.reason == REASON_WRITE
            && !self.read
    }
}

/// What the faults on the live queue showed.
#[derive(Default)]
struct Probes {
    bypass_status: u16,
    bypass_overflow: bool,
    revoke_status: u16,
    revoke_overflow: bool,
    /// Live isolation evidence before the unit is set up, while the
    /// domain is attached and translating, and after translation is off.
    isolation: [Option<DmaIsolationEvidence>; 4],
}

/// What the binding gate must see at each point: nothing before; table,
/// unit, group, domain and mappings while translating, with interrupt
/// remapping the one missing property; every property once interrupt
/// remapping is on as well; and neither a translating unit, interrupt
/// remapping nor an attached domain after.
const ISOLATION_BEFORE: [bool; 6] = [false; 6];
const ISOLATION_LIVE: [bool; 6] = [true, true, false, true, true, true];
const ISOLATION_GATE: [bool; 6] = [true; 6];
fn table_page<'a>(hhdm: u64, physical: u64) -> &'a mut IommuTablePage {
    // SAFETY: the frame was allocated for this proof, is mapped by the HHDM
    // and is referenced only through the one table built over it.
    unsafe { &mut *((hhdm + physical) as *mut IommuTablePage) }
}

fn page_bytes(hhdm: u64, physical: u64) -> &'static mut [u8; PAGE_BYTES] {
    // SAFETY: as above, for the canary frame.
    unsafe { &mut *((hhdm + physical) as *mut [u8; PAGE_BYTES]) }
}

fn permissions(role: usize) -> (DmaPermissions, PolicyPermissions) {
    let (device_read, device_write) = ROLE_ACCESS[role];
    (
        DmaPermissions {
            device_read,
            device_write,
        },
        PolicyPermissions {
            device_read,
            device_write,
        },
    )
}

/// Ledger and page tables must agree on every role and both directions,
/// and both must match the role's intended access.
fn agrees(
    domain: &DmaDomain<FRAMES>,
    tables: &DmaPageTables<'_>,
    policy: PciDevice,
    device: PciFunction,
    frames: &Frames,
    role: usize,
    mapped: bool,
) -> Result<(), &'static str> {
    let (read, write) = if mapped {
        ROLE_ACCESS[role]
    } else {
        (false, false)
    };
    for (access, policy_access, want) in [
        (DmaAccess::DeviceRead, PolicyAccess::DeviceRead, read),
        (DmaAccess::DeviceWrite, PolicyAccess::DeviceWrite, write),
    ] {
        let translated = tables
            .translate(device, iova(role), access)
            .map_err(|_| "translate_failed")?;
        let permitted = domain.permits_access(policy, iova(role), PAGE, policy_access);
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
struct Seal<'t, 'p> {
    owner: VtdUnitOwner,
    declared: DeclaredUnit,
    root: VtdRootTableVerified,
    root_table: &'t VtdRootTable<'p>,
    context: &'t mut VtdContextTable<'p>,
    ir: Option<VtdIrEnabled>,
}

/// A sealed producer refused: say which, with its error, for the log.
fn refused(stage: &'static str) -> impl Fn(IommuError) -> &'static str {
    move |error| {
        serial::write_fmt(format_args!(
            "WOLFOS_NVME_IOMMU_PRODUCER stage={stage} error={error:?}\n"
        ));
        stage
    }
}

/// Apply one ledger request to the page tables, run `before` (TE on for
/// the first publish), then prove the invalidation through the sealed
/// producer for the unit's mode: the register producer before interrupt
/// remapping, the queued one after (VT-d forbids register invalidation
/// while QI is on). The ledger accepts the completion only with that
/// producer's evidence for this exact request (ADR-0140); any failure
/// records the request failed.
fn complete(
    domain: &mut DmaDomain<FRAMES>,
    request: InvalidationRequest,
    tables: &mut DmaPageTables<'_>,
    unit: &mut Unitregs<'_>,
    seal: &mut Seal<'_, '_>,
    before: impl FnOnce(&mut Unitregs<'_>, &mut Seal<'_, '_>) -> Result<(), &'static str>,
) -> Result<InvalidationCompletion, &'static str> {
    let flushed = tables
        .apply(request)
        .map_err(refused("table_apply"))
        .and_then(|applied| {
            before(unit, seal)?;
            match &seal.ir {
                None => {
                    let evidence = flush_vtd_domain_iotlb(
                        &seal.owner,
                        &seal.root,
                        unit,
                        seal.root_table,
                        &*seal.context,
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
                        &*seal.context,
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
        });
    match flushed {
        Ok(evidence) => domain
            .record_invalidation_complete(evidence)
            .map_err(|_| "ledger_rejected_completion"),
        Err(reason) => {
            let _ = domain.record_invalidation_failed(request);
            Err(reason)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn revoke(
    domain: &mut DmaDomain<FRAMES>,
    tables: &mut DmaPageTables<'_>,
    unit: &mut Unitregs<'_>,
    seal: &mut Seal<'_, '_>,
    leases: &mut [Option<DmaMappingLease>; FRAMES],
    frames: &Frames,
    role: usize,
) -> Result<(), &'static str> {
    let lease = leases[role].take().ok_or("role_not_mapped")?;
    let request = domain.unmap(lease).map_err(|_| "ledger_unmap")?;
    let completion = complete(domain, request, tables, unit, seal, |_, _| Ok(()))?;
    let InvalidationCompletion::Revoked(range) = completion else {
        return Err("revocation_record_mismatch");
    };
    if range.into_physical_range() != (frames.phys[role], PAGE) {
        return Err("revocation_record_mismatch");
    }
    Ok(())
}

/// Read one page at LBA 0 into the device address `target`.
fn read_lba0(io: &mut Queue, regs: Regs, target: u64, blocks: u32) -> Result<u16, &'static str> {
    Ok(io
        .execute(regs, |cid| {
            layout::transfer(layout::NVM_READ, cid, NSID, target, 0, blocks)
        })?
        .status)
}

/// What may still be live if the proof stops early.
#[derive(Default)]
struct Live {
    te_on: bool,
    bme_on: bool,
    ir_on: bool,
    controller_was_enabled: bool,
}

/// The sealed lifecycle (ADR-0200), with the driver proof inside it:
/// claim the unit, publish the root table, map and publish each frame
/// through the register producer with translation on (interrupt
/// remapping the one missing property), translation off, interrupt
/// remapping on, translation on under it (every property holds), the
/// driver proof and probes with revocations through the queued producer,
/// then revoke the rest, retire and detach the domain, release its id,
/// translation and remapping off, and the second-level frames returned
/// only with the release receipt.
#[allow(clippy::too_many_arguments)]
fn translated(
    hhdm: u64,
    unit_info: Unit,
    endpoint: TranslatedEndpoint,
    unit: &mut Unitregs<'_>,
    function: PciAddress,
    original_command: u16,
    frames: &mut Frames,
    root_phys: u64,
    context_phys: u64,
    canary: u64,
    live: &mut Live,
) -> Result<(driver::Evidence, Probes), &'static str> {
    let device = unit_info.device;
    let policy = PciDevice {
        segment: device.segment,
        bus: device.bus,
        device: device.device,
        function: device.function,
    };
    if endpoint.unit_base() != unit_info.base
        || (endpoint.segment(), endpoint.bus(), endpoint.device(), endpoint.function())
            != (device.segment, device.bus, device.device, device.function)
    {
        return Err("endpoint_not_the_recorded_unit");
    }
    let declared = DeclaredUnit {
        segment: device.segment,
        register_base: unit_info.base,
        physical_address_width: unit_info.width,
    };

    // ADR-0141/0143/0172: the domain is bound to the unit the DMAR
    // resolution assigns to the NVMe function, and exists before its
    // tables, whose frames are pinned for it.
    let mut ids =
        DomainIdAllocator::<1>::new(unit_info.base, DOMAIN).map_err(|_| "domain_ids_new")?;
    let lease = ids.allocate().map_err(|_| "domain_id_lease")?;
    let mut domain =
        DmaDomain::<FRAMES>::new(&endpoint, lease, IOVA_WIDTH).map_err(|_| "ledger_new")?;
    let mut second_level =
        PinnedTableFrames::<SECOND_LEVEL_PAGES>::acquire(&mut pmm::KernelFrames, domain.detach_target())
            .map_err(|_| "second_level_frames")?;
    let sl = *second_level.physical();
    let tables_phys: [u64; 2 + SECOND_LEVEL_PAGES] =
        core::array::from_fn(|index| match index {
            0 => root_phys,
            1 => context_phys,
            _ => sl[index - 2],
        });
    let mut pages = second_level.pages_mut();
    let mut tables =
        DmaPageTables::pinned(DmaTableFormat::VtdSecondLevel, device, &mut pages, unit_info.width)
            .map_err(|_| "page_tables_new")?;
    if tables.pinned_for() != Some(domain.detach_target()) {
        return Err("page_tables_not_pinned_for_domain");
    }
    let mut context = VtdContextTable::new(
        table_page(hhdm, context_phys),
        context_phys,
        device.segment,
        unit_info.width,
    )
    .map_err(|_| "context_table_new")?;
    context
        .install_second_level(device, DOMAIN, tables.root_address())
        .map_err(|_| "context_entry")?;
    let mut root = VtdRootTable::new(
        table_page(hhdm, root_phys),
        root_phys,
        device.segment,
        unit_info.width,
    )
    .map_err(|_| "root_table_new")?;
    root.install_context_table(device.bus, &context)
        .map_err(|_| "root_entry")?;
    if !root.contains_context_table(device.bus, context_phys)
        || !context.contains_second_level(device, DOMAIN, tables.root_address())
    {
        return Err("table_readback");
    }

    let status = unit.r32(VTD_REG_GSTS)?;
    if status & (GSTS_TES | GSTS_ROOT_TABLE_POINTER | GSTS_QIES | GSTS_IRES) != 0 {
        return Err("unit_already_active");
    }
    let observe = |unit: &mut Unitregs<'_>, kernel| -> Result<_, &'static str> {
        Ok(Some(probe::observe(
            unit.r32(VTD_REG_GSTS)?,
            unit.r64(VTD_REG_RTADDR)?,
            unit_info.width,
            hhdm,
            &tables_phys,
            PciLocation {
                segment: device.segment,
                bus: device.bus,
                device: device.device,
                function: device.function,
            },
            kernel,
        )))
    };
    let kernel_domain = KernelDomain {
        domain_id: DOMAIN,
        root: tables.root_address(),
        address_width_code: 2,
        mappings_validated: true,
    };
    let mut probes = Probes::default();
    probes.isolation[0] = observe(unit, None)?;
    if probes.isolation[0].map(DmaIsolationEvidence::flags) != Some(ISOLATION_BEFORE) {
        return Err("isolation_evidence_before_setup");
    }
    if !unit.clean()? {
        return Err("fault_pending_before_setup");
    }

    // Exclusive owner for the whole proof; if the proof stops with the
    // root possibly live, dropping it poisons the unit (never
    // re-claimable). Sealed publication: RTADDR, SRTP, RTPS, readback and
    // a global context-cache invalidation to completion.
    let mut owner = claim_vtd_unit(declared).map_err(refused("claim_unit"))?;
    let root_token = publish_and_verify_vtd_root_table(&mut owner, unit, declared, root_phys, MAX_POLLS)
        .map_err(refused("root_publish"))?;
    let mut seal = Seal {
        owner,
        declared,
        root: root_token,
        root_table: &root,
        context: &mut context,
        ir: None,
    };
    let mut leases = [None; FRAMES];

    let attempt = (|| {
        // Publish every frame: ledger first, then its page-table entry,
        // then the register producer's flush. Translation goes on with the
        // first publish, before its flush.
        for role in 0..FRAMES {
            let (_, ledger) = permissions(role);
            let (lease, publish) = domain
                .map(iova(role), frames.phys[role], PAGE, ledger)
                .map_err(|_| "ledger_map")?;
            leases[role] = Some(lease);
            let te_on = &mut live.te_on;
            let outcome = complete(&mut domain, publish, &mut tables, unit, &mut seal, |unit, seal| {
                if role == 0 {
                    *te_on = true;
                    enable_vtd_unit_os_after_root_verified(
                        &mut seal.owner,
                        unit,
                        seal.declared,
                        MAX_POLLS,
                        seal.root,
                    )
                    .map_err(refused("translation_on"))?;
                }
                Ok(())
            })?;
            if outcome != InvalidationCompletion::Published {
                return Err("publish_record_mismatch");
            }
        }
        for role in 0..FRAMES {
            agrees(&domain, &tables, policy, device, frames, role, true)?;
            frames.dma[role] = iova(role);
        }
        // The canary is real RAM the domain never maps.
        for access in [DmaAccess::DeviceRead, DmaAccess::DeviceWrite] {
            if tables
                .translate(device, canary, access)
                .map_err(|_| "translate_failed")?
                .is_some()
            {
                return Err("canary_translatable");
            }
        }
        page_bytes(hhdm, canary).fill(CANARY);

        // Every mapping agreed with the ledger above, so the kernel vouches
        // for its own domain; the evidence must come from what the unit
        // walks. Interrupt remapping is the one missing property.
        probes.isolation[1] = observe(unit, Some(kernel_domain))?;
        if probes.isolation[1].map(DmaIsolationEvidence::flags) != Some(ISOLATION_LIVE) {
            return Err("isolation_evidence_while_translating");
        }

        // The sealed IR producer enables only with translation off, so
        // translation goes off, interrupt remapping goes on (an empty
        // table: every remappable interrupt is refused, one global
        // interrupt-entry invalidation queued), and translation goes back
        // on under it. The published mappings are unchanged throughout.
        unit.translation_off_before_ir()?;
        live.te_on = false;
        let ir = enable_vtd_interrupt_remapping(&mut seal.owner, unit, declared, MAX_POLLS)
            .map_err(refused("ir_enable"))?;
        live.ir_on = true;
        unit.iec_queued += 1;
        live.te_on = true;
        enable_vtd_translation_under_ir(&mut seal.owner, unit, declared, &seal.root, &ir, MAX_POLLS)
            .map_err(refused("translation_on_under_ir"))?;
        seal.ir = Some(ir);
        if !unit.clean()? {
            return Err("fault_after_remapping_enable");
        }

        // The point a loader would bind: translation live and interrupts
        // remapped. Every property must now hold, read from the unit.
        probes.isolation[2] = observe(unit, Some(kernel_domain))?;
        if probes.isolation[2].map(DmaIsolationEvidence::flags) != Some(ISOLATION_GATE)
            || !probes.isolation[2].is_some_and(DmaIsolationEvidence::permits_dma)
        {
            return Err("isolation_evidence_at_the_gate");
        }

        live.bme_on = true;
        config_write_u16(
            function,
            PCI_COMMAND,
            original_command | COMMAND_MEMORY | COMMAND_BUS_MASTER | COMMAND_INTX_DISABLE,
        );
        let evidence = driver::run_with(
            &*frames,
            &mut live.controller_was_enabled,
            |io, regs, frames, blocks| {
                if !unit.clean()? {
                    return Err("fault_during_translated_io");
                }
                if unit.r32(VTD_REG_GSTS)? & (GSTS_TES | GSTS_QIES | GSTS_IRES)
                    != GSTS_TES | GSTS_QIES | GSTS_IRES
                {
                    return Err("remapping_not_on_during_io");
                }

                // A read aimed straight at physical RAM, as a driver or
                // device ignoring the domain would: the unit must refuse
                // the write.
                probes.bypass_status = read_lba0(io, regs, canary, blocks)?;
                let fault = unit.take_fault()?;
                if !fault.is_denied_write(canary, device) {
                    serial::write_fmt(format_args!(
                        "WOLFOS_NVME_IOMMU_FAULT_MISMATCH probe=bypass address={:#x} sid={:#x} reason={} read={}\n",
                        fault.address,
                        fault.source_id,
                        fault.reason,
                        u8::from(fault.read),
                    ));
                    return Err("bypass_fault_mismatch");
                }
                probes.bypass_overflow = fault.overflow;
                if page_bytes(hhdm, canary).iter().any(|byte| *byte != CANARY) {
                    return Err("canary_written");
                }
                frames.page(DATA_A).fill(MARK);
                if read_lba0(io, regs, frames.dma[DATA_A], blocks)? != 0 {
                    return Err("controller_failed_after_fault");
                }
                driver::check_pattern(
                    frames,
                    DATA_A,
                    0,
                    layout::TAG_FIRST,
                    "read_after_fault_mismatch",
                )?;

                // Revoke one read target through the queued producer; its
                // old address must stop working.
                revoke(&mut domain, &mut tables, unit, &mut seal, &mut leases, frames, DATA_B)?;
                agrees(&domain, &tables, policy, device, frames, DATA_B, false)?;
                frames.page(DATA_B).fill(MARK);
                probes.revoke_status = read_lba0(io, regs, iova(DATA_B), blocks)?;
                let fault = unit.take_fault()?;
                if !fault.is_denied_write(iova(DATA_B), device) {
                    serial::write_fmt(format_args!(
                        "WOLFOS_NVME_IOMMU_FAULT_MISMATCH probe=revoked address={:#x} sid={:#x} reason={} read={}\n",
                        fault.address,
                        fault.source_id,
                        fault.reason,
                        u8::from(fault.read),
                    ));
                    return Err("revoked_fault_mismatch");
                }
                probes.revoke_overflow = fault.overflow;
                if frames.page(DATA_B).iter().any(|byte| *byte != MARK) {
                    return Err("revoked_frame_written");
                }
                Ok(())
            },
        )?;

        // Stop the device before tearing down its translations.
        if !driver::quiesce(function, original_command) {
            return Err("controller_not_quiesced");
        }
        live.bme_on = false;
        if !unit.clean()? {
            return Err("fault_during_shutdown");
        }
        for role in 0..FRAMES {
            if leases[role].is_some() {
                revoke(&mut domain, &mut tables, unit, &mut seal, &mut leases, frames, role)?;
            }
            agrees(&domain, &tables, policy, device, frames, role, false)?;
            frames.dma[role] = frames.phys[role];
        }

        // ADR-0156: the id goes back only with the detach evidence.
        let Some(ir) = seal.ir else {
            return Err("ir_token_missing");
        };
        let retired = domain.retire().map_err(|_| "ledger_retire")?;
        let detached = detach_vtd_domain_queued(
            &mut seal.owner,
            unit,
            declared,
            &seal.root,
            &ir,
            seal.root_table,
            seal.context,
            retired.detach_target(),
            tables.root_address(),
            MAX_POLLS,
        )
        .map_err(refused("detach"))?;
        if !detached.queued() || !seal.context.is_absent(device) {
            return Err("detach_not_proven");
        }
        let receipt = ids.release(retired, detached).map_err(|_| "domain_id_release")?;

        live.te_on = false;
        disable_vtd_translation_under_ir(&mut seal.owner, unit, declared, &seal.root, &ir, MAX_POLLS)
            .map_err(refused("translation_off_under_ir"))?;
        disable_vtd_interrupt_remapping(&mut seal.owner, unit, declared, MAX_POLLS)
            .map_err(refused("ir_disable"))?;
        live.ir_on = false;
        seal.ir = None;
        unit.iqa_latched = unit.r64(REG_IQA)? == ir.iqa();
        if !unit.clean()? {
            return Err("fault_after_remapping_disable");
        }
        probes.isolation[3] = observe(unit, None)?;
        if probes.isolation[3].is_none_or(|after| {
            let [_, unit_on, ir, group, attached, mappings] = after.flags();
            unit_on || ir || group || attached || mappings || after.permits_dma()
        }) {
            return Err("isolation_evidence_after_teardown");
        }
        verify_vtd_unit_shutdown(&mut seal.owner, unit, declared, MAX_POLLS)
            .map_err(refused("root_shutdown"))?;
        if seal.owner.root_may_be_live() {
            return Err("root_still_live");
        }

        Ok((evidence, receipt))
    })();

    // Recovery, whatever happened: the device stops mastering first, then
    // translation and remapping go off through the owner. Memory the device
    // or the unit might still reach is kept by the caller, never freed.
    if live.bme_on && driver::quiesce(function, original_command) {
        live.bme_on = false;
    }
    if !live.bme_on {
        if let Some(ir) = seal.ir.take() {
            if live.te_on
                && disable_vtd_translation_under_ir(&mut seal.owner, unit, declared, &seal.root, &ir, MAX_POLLS)
                    .is_ok()
            {
                live.te_on = false;
            }
            if !live.te_on && disable_vtd_interrupt_remapping(&mut seal.owner, unit, declared, MAX_POLLS).is_ok() {
                live.ir_on = false;
            }
        } else if live.te_on && !live.ir_on && unit.translation_off_before_ir().is_ok() {
            live.te_on = false;
        }
    }
    let (evidence, receipt) = attempt?;
    // Only now, with the unit shut down and the domain detached, can the
    // unit no longer reach the second-level frames.
    let released = second_level
        .release(&mut pmm::KernelFrames, &receipt)
        .map_err(|_| "table_frames_not_released")?;
    if released != SECOND_LEVEL_PAGES {
        return Err("table_frames_not_released");
    }
    Ok((evidence, probes))
}

/// BSP only, interrupts disabled, after the APs park.
pub fn verify(hhdm: u64, entries: &[&Entry]) -> bool {
    x86_64::instructions::interrupts::disable();
    let Some(unit_info) = recorded_unit() else {
        return fail("no_scoped_dmar_unit");
    };
    let Some(endpoint) = recorded_endpoint() else {
        return fail("no_resolved_endpoint");
    };
    let Some(function) = pci::qemu_single_class_on_bus0(NVME_CLASS) else {
        return fail("no_single_nvme_function");
    };
    if unit_info.device.segment != 0
        || (function.bus, function.device, function.function)
            != (
                unit_info.device.bus,
                unit_info.device.device,
                unit_info.device.function,
            )
    {
        return fail("nvme_function_not_the_recorded_one");
    }
    let config = config_snapshot(function);
    let dword = |at: usize| {
        u32::from_le_bytes([config[at], config[at + 1], config[at + 2], config[at + 3]])
    };
    let original_command = dword(4) as u16;
    // Firmware may have left the controller mastering the bus; stop it and
    // every other bus master before the remapping unit is touched.
    config_write_u16(
        function,
        PCI_COMMAND,
        original_command & !COMMAND_BUS_MASTER,
    );
    let others = match quiesce_other_bus_masters(function) {
        Ok(count) => count,
        Err(reason) => return fail(reason),
    };
    let bar_low = dword(0x10);
    if bar_low & 0x7 != 0b100 {
        return fail("bar0_not_64bit_memory");
    }
    let bar0 = u64::from(bar_low & !0xf) | u64::from(dword(0x14)) << 32;
    if bar0 == 0 || bar0 % PAGE != 0 {
        return fail("bar0_not_assigned");
    }
    // SAFETY: only the BSP changes the page tables; the APs and this CPU's
    // interrupt handlers never touch them, and no other mapper is live.
    let Some(mut mapper) = (unsafe { crate::paging::live_mapper(hhdm) }) else {
        return fail("invalid_cr3_or_hhdm");
    };
    let pages = [
        (REGISTER_SLOT, bar0),
        (DOORBELL_SLOT, bar0 + PAGE),
        (IOMMU_SLOT, unit_info.base),
    ];
    for (index, (slot, base)) in pages.iter().copied().enumerate() {
        if let Err(reason) = map_device_page(&mut mapper, hhdm, entries, slot, base) {
            for (slot, base) in pages[..index].iter().copied() {
                let _ = unmap_device_page(&mut mapper, slot, base);
            }
            return fail(reason);
        }
    }
    let unmap_all = |mapper: &mut OffsetPageTable<'_>| {
        pages.iter().rev().fold(true, |ok, (slot, base)| {
            unmap_device_page(mapper, *slot, *base) & ok
        })
    };

    // SAFETY: IOMMU_SLOT now maps exactly the unit's register page, UC and
    // supervisor-only, with no other alias; the window bounds every access.
    let window = unsafe {
        IommuMmioWindow::from_mapped(
            NonNull::new_unchecked(IOMMU_SLOT as *mut u8),
            unit_info.base,
            PAGE_BYTES,
        )
    };
    let Ok(mut window) = window else {
        unmap_all(&mut mapper);
        return fail("iommu_window");
    };
    let snapshot = (|| -> Result<_, &'static str> {
        let version = window
            .read32(VTD_REG_VERSION)
            .map_err(|_| "iommu_register_read")?;
        let cap = window
            .read64(VTD_REG_CAP)
            .map_err(|_| "iommu_register_read")?;
        let ecap = window
            .read64(VTD_REG_ECAP)
            .map_err(|_| "iommu_register_read")?;
        let caps =
            VtdCapabilities::from_snapshot(unit_info.base, unit_info.width, version, cap, ecap)
                .map_err(|_| "unit_capabilities_rejected")?;
        Ok((version, cap, ecap, caps))
    })();
    let (version, cap, ecap, caps) = match snapshot {
        Ok(snapshot) => snapshot,
        Err(reason) => {
            unmap_all(&mut mapper);
            return fail(reason);
        }
    };
    let fault_records = (cap >> 24 & 0x3ff) * 16;
    let record_count = (cap >> 40 & 0xff) + 1;
    let iotlb = (ecap >> 8 & 0x3ff) * 16 + 8;
    if fault_records < 0x40
        || fault_records + record_count * 16 > PAGE
        || iotlb < 0x48
        || iotlb + 8 > PAGE
    {
        unmap_all(&mut mapper);
        return fail("register_layout_outside_page");
    }
    let _ = iotlb;

    let frames_before = pmm::statistics().allocated_frames;
    let Some(mut frames) = Frames::allocate(hhdm) else {
        unmap_all(&mut mapper);
        return fail("frame_allocation_failed");
    };
    // Canary, root table, context table, then the IR table, queue and
    // status frames. The second-level pages are pinned for the domain.
    let mut extra = [0u64; 6];
    let mut allocated = 0;
    while allocated < extra.len() {
        let Some(frame) = pmm::allocate_frame() else {
            break;
        };
        page_bytes(hhdm, frame).fill(0);
        extra[allocated] = frame;
        allocated += 1;
    }
    let release_extra = |count: usize| {
        extra[..count]
            .iter()
            .fold(true, |ok, frame| pmm::free_frame(*frame).is_ok() & ok)
    };
    if allocated < extra.len() {
        let released = frames.release() & release_extra(allocated);
        unmap_all(&mut mapper);
        return fail(if released {
            "table_allocation_failed"
        } else {
            "table_allocation_and_release_failed"
        });
    }
    let [canary, root_phys, context_phys, ir_table, ir_queue, ir_status] = extra;
    let mut unit = Unitregs {
        window,
        hhdm,
        ir: VtdIrFrames {
            table: ir_table,
            queue: ir_queue,
            status: ir_status,
        },
        fault_records,
        record_count,
        iotlb_register: 0,
        iotlb_queued: 0,
        iec_queued: 0,
        iqa_latched: false,
    };

    serial::write_fmt(format_args!(
        "WOLFOS_NVME_IOMMU_BEGIN bdf={:02x}:{:02x}.{} unit={:#x} version={:#x} cap={:#x} ecap={:#x} mgaw={} scope={} domain={} iova_base={:#x} other_bus_masters_stopped={} fault_records={}\n",
        function.bus,
        function.device,
        function.function,
        unit_info.base,
        version,
        cap,
        ecap,
        caps.maximum_guest_address_width,
        if unit_info.explicit_scope {
            "device"
        } else {
            "include_all"
        },
        DOMAIN,
        IOVA_BASE,
        others,
        record_count,
    ));

    let mut live = Live::default();
    let outcome = translated(
        hhdm,
        unit_info,
        endpoint,
        &mut unit,
        function,
        original_command,
        &mut frames,
        root_phys,
        context_phys,
        canary,
        &mut live,
    );
    let controller_was_enabled = live.controller_was_enabled;

    // translated() already stopped the device and switched translation and
    // remapping off through the owner where it could. Memory the device or
    // the unit might still reach is kept, never freed.
    let restored = !live.bme_on
        && !live.te_on
        && !live.ir_on
        && unit
            .r32(VTD_REG_GSTS)
            .is_ok_and(|status| status & (GSTS_TES | GSTS_QIES | GSTS_IRES) == 0);
    let returned = restored
        && frames.release()
        && release_extra(extra.len())
        && pmm::statistics().allocated_frames == frames_before;
    let unmapped = unmap_all(&mut mapper);

    let (evidence, probes) = match outcome {
        Ok(result) => result,
        Err(reason) => return fail(reason),
    };
    if !restored {
        return fail("device_or_unit_not_quiet");
    }
    if !returned {
        return fail("frames_not_returned");
    }
    if !unmapped {
        return fail("unmap_failed");
    }
    let (read_only, write_only, read_write) =
        ROLE_ACCESS
            .iter()
            .fold((0, 0, 0), |(r, w, rw), access| match access {
                (true, false) => (r + 1, w, rw),
                (false, true) => (r, w + 1, rw),
                _ => (r, w, rw + 1),
            });
    serial::write_fmt(format_args!(
        "WOLFOS_NVME_IOMMU_DRIVER_OK version={:#010x} serial=\"{}\" blocks={} block_bytes={} tail_lba={} write_lba={} out_of_range_status={:#x} io_wraps={} admin_commands={} io_commands={} shutdown={} controller_was_enabled={} mapped={} read_only={} write_only={} read_write={} faults_during_io=0\n",
        evidence.version,
        driver::text(&evidence.controller.serial, &mut [0u8; 40]),
        evidence.namespace.size_blocks,
        evidence.namespace.block_bytes,
        evidence.tail_lba,
        evidence.write_lba,
        evidence.out_of_range_status,
        evidence.io_wraps,
        evidence.admin_commands,
        evidence.io_commands,
        u8::from(evidence.shutdown),
        u8::from(controller_was_enabled),
        FRAMES,
        read_only,
        write_only,
        read_write,
    ));
    serial::write_fmt(format_args!(
        "WOLFOS_NVME_IOMMU_OK bdf={:02x}:{:02x}.{} sid={:#06x} canary={:#x} bypass_fault=1 bypass_reason={} bypass_status={:#x} bypass_overflow={} canary_intact=1 read_after_fault=1 revoked_iova={:#x} revoke_fault=1 revoke_status={:#x} revoke_overflow={} revoked_frame_intact=1 faults_after_shutdown=0 mappings_revoked={} te=0 bus_master_left=0 frames_returned=1 tables_returned=1 unmapped=1\n",
        function.bus,
        function.device,
        function.function,
        source_id(unit_info.device),
        canary,
        REASON_WRITE,
        probes.bypass_status,
        u8::from(probes.bypass_overflow),
        iova(DATA_B),
        probes.revoke_status,
        u8::from(probes.revoke_overflow),
        FRAMES,
    ));
    let [before, live, gate, after] = probes
        .isolation
        .map(|evidence| evidence.unwrap_or(DmaIsolationEvidence::denies_all()));
    serial::write_fmt(format_args!(
        "WOLFOS_NVME_IOMMU_ISOLATION bdf={:02x}:{:02x}.{} before={} live={} live_permits={} live_missing={} gate={} gate_permits={} gate_missing={} remapping_through_io=1 iotlb_queued={} iotlb_register={} iec_queued={} remapping_off=1 iqa_latched={} after={} after_permits={}\n",
        function.bus,
        function.device,
        function.function,
        probe::text(&probe::digits(before)),
        probe::text(&probe::digits(live)),
        u8::from(live.permits_dma()),
        live.first_missing().unwrap_or("none"),
        probe::text(&probe::digits(gate)),
        u8::from(gate.permits_dma()),
        gate.first_missing().unwrap_or("none"),
        unit.iotlb_queued,
        unit.iotlb_register,
        unit.iec_queued,
        u8::from(unit.iqa_latched),
        probe::text(&probe::digits(after)),
        u8::from(after.permits_dma()),
    ));
    true
}
