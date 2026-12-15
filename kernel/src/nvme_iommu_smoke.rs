//! QEMU proof: the native NVMe driver core running behind an Intel VT-d
//! domain, with every controller access translated and checked.
//!
//! ACPI discovery records the single DMAR remapping unit and confirms that
//! the NVMe function is in its scope. After the APs park, the BSP (interrupts
//! off) stops every bus master on bus 0, builds a legacy-mode root table, a
//! context entry for the NVMe function only, and four-level second-level
//! tables for domain 1. Each of the driver's eight frames is mapped at its
//! own I/O virtual address far above RAM, with the least access its role
//! needs: submission queues read-only, completion queues and the identify
//! page write-only, the read targets write-only and the write source both.
//! The kernel's DMA policy ledger (`dma_protection::DmaDomain`) holds the
//! same mappings, and every translation is checked against it.
//!
//! Before the controller may master the bus, the driver binding gate reads
//! its isolation evidence back from the unit (`vtd_isolation_probe`): with
//! translation alone, interrupt remapping must be the one missing property;
//! then interrupt remapping goes on (an empty table, so every remappable
//! interrupt is refused), every property must hold and `permits_dma` must be
//! true. Remapping stays on for the whole run. Queued invalidation is on
//! from just after the context cache is flushed until translation is off,
//! so every IOTLB invalidation, including each revocation, is queued and
//! completed by a wait: VT-d forbids register-based invalidation then.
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

use core::ptr::NonNull;
use core::sync::atomic::{AtomicU64, Ordering};
use limine::memmap::Entry;
use x86_64::structures::paging::OffsetPageTable;

use crate::dma_protection::{
    DmaAccess as PolicyAccess, DmaDomain, DmaMappingLease, DmaPermissions as PolicyPermissions,
    InvalidationCompletion, InvalidationRequest, PciDevice,
};
use crate::driver_security::DmaIsolationEvidence;
use crate::driver_security::vtd_isolation::KernelDomain;
use crate::ioapic_probe::{map_device_page, unmap_device_page};
use crate::iommu_backend::{
    DmaAccess, DmaPageTables, DmaPermissions, IommuMmioWindow, IommuTablePage, PciFunction,
    VTD_REG_CAP, VTD_REG_CCMD, VTD_REG_ECAP, VTD_REG_FSTS, VTD_REG_GCMD, VTD_REG_GSTS,
    VTD_REG_RTADDR, VTD_REG_VERSION, VtdCapabilities, VtdContextTable, VtdRootTable,
};
use crate::nvme_driver_smoke::{
    self as driver, ACQ, ASQ, COMMAND_BUS_MASTER, COMMAND_INTX_DISABLE, COMMAND_MEMORY, DATA_A,
    DATA_B, DATA_C, DOORBELL_SLOT, FRAMES, Frames, IDENTIFY, IOCQ, IOSQ, MARK, NSID, NVME_CLASS,
    PCI_COMMAND, Queue, REGISTER_SLOT, Regs,
};
use crate::nvme_layout::{self as layout, PAGE_BYTES};
use crate::pci::{self, PciAddress, config_read_u32, config_snapshot};
use crate::qemu_pci_write::config_write_u16;
use crate::vtd_ir_layout::{
    self as ir, Descriptor, FSTS_ICE, FSTS_IQE, FSTS_ITE, GCMD_IRE, GCMD_QIE, GCMD_SIRTP, GCMD_TE,
    GSTS_IRES, GSTS_IRTPS, GSTS_QIES, GSTS_TES, REG_IQA, REG_IQH, REG_IQT, REG_IRTA,
};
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

const GCMD_SET_ROOT_TABLE: u32 = 1 << 30;
const GSTS_ROOT_TABLE_POINTER: u32 = 1 << 30;
const CCMD_INVALIDATE: u64 = 1 << 63;
const CCMD_GLOBAL: u64 = 1 << 61;
const IOTLB_INVALIDATE: u64 = 1 << 63;
const IOTLB_DOMAIN_REQUEST: u64 = 2 << 60;
const IOTLB_GRANULARITY: u64 = 3 << 57;
const IOTLB_DOMAIN_DONE: u64 = 2 << 57;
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

struct Unitregs<'a> {
    window: IommuMmioWindow<'a>,
    fault_records: u64,
    record_count: u64,
    iotlb: u64,
    queue: Option<InvQueue>,
    /// Completed invalidations, by path.
    iotlb_register: u32,
    iotlb_queued: u32,
    iec_queued: u32,
    /// IQA read back as the queue this run programmed, not the saved value:
    /// QEMU 8.2.2 reads IQA from the address latched at QI enable.
    iqa_latched: bool,
}

impl Unitregs<'_> {
    fn read32(&mut self, offset: u64) -> Result<u32, &'static str> {
        self.window
            .read32(offset)
            .map_err(|_| "iommu_register_read")
    }

    fn read64(&mut self, offset: u64) -> Result<u64, &'static str> {
        self.window
            .read64(offset)
            .map_err(|_| "iommu_register_read")
    }

    fn write32(&mut self, offset: u64, value: u32) -> Result<(), &'static str> {
        self.window
            .write32(offset, value)
            .map_err(|_| "iommu_register_write")
    }

    fn write64(&mut self, offset: u64, value: u64) -> Result<(), &'static str> {
        self.window
            .write64(offset, value)
            .map_err(|_| "iommu_register_write")
    }

    fn wait32(&mut self, offset: u64, mask: u32, set: bool) -> Result<(), &'static str> {
        for _ in 0..MAX_POLLS {
            if (self.read32(offset)? & mask != 0) == set {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("iommu_status_timeout")
    }

    fn wait64(&mut self, offset: u64, mask: u64, set: bool) -> Result<(), &'static str> {
        for _ in 0..MAX_POLLS {
            if (self.read64(offset)? & mask != 0) == set {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("iommu_command_timeout")
    }

    /// Domain-selective IOTLB invalidation, completed at domain granularity:
    /// through the queue while it is on, through the register otherwise.
    fn invalidate_domain(&mut self) -> Result<(), &'static str> {
        if self.queue.is_some() {
            let descriptor = ir::iotlb_domain(DOMAIN).map_err(|e| e.reason())?;
            self.submit(descriptor)?;
            self.iotlb_queued += 1;
            return Ok(());
        }
        if self.read32(VTD_REG_GSTS)? & GSTS_QIES != 0 {
            return Err("register_invalidation_with_queue_on");
        }
        if self.read64(self.iotlb)? & IOTLB_INVALIDATE != 0 {
            return Err("iotlb_busy");
        }
        self.write64(
            self.iotlb,
            IOTLB_INVALIDATE | IOTLB_DOMAIN_REQUEST | u64::from(DOMAIN) << 32,
        )?;
        self.wait64(self.iotlb, IOTLB_INVALIDATE, false)?;
        if self.read64(self.iotlb)? & IOTLB_GRANULARITY != IOTLB_DOMAIN_DONE {
            return Err("iotlb_granularity");
        }
        self.iotlb_register += 1;
        Ok(())
    }

    /// Submit `descriptor` and a wait, move the tail and wait for the status
    /// write. The queue must then be empty and error-free.
    fn submit(&mut self, descriptor: Descriptor) -> Result<(), &'static str> {
        let Some(mut queue) = self.queue else {
            return Err("queue_off");
        };
        let errors = FSTS_IQE | FSTS_ICE | FSTS_ITE;
        if self.read32(VTD_REG_FSTS)? & errors != 0 {
            return Err("queue_error_before_submit");
        }
        queue.sequence = queue.sequence.wrapping_add(1);
        let wait = ir::wait(queue.sequence, queue.status, queue.width).map_err(|e| e.reason())?;
        queue.put(descriptor);
        queue.put(wait);
        self.queue = Some(queue);
        self.write64(REG_IQT, ir::queue_offset(queue.tail))?;
        let mut done = false;
        for _ in 0..MAX_POLLS {
            if queue.status_word() == queue.sequence {
                done = true;
                break;
            }
            core::hint::spin_loop();
        }
        if !done {
            return Err("queue_wait_timeout");
        }
        if self.read32(VTD_REG_FSTS)? & errors != 0 {
            return Err("queue_error_after_wait");
        }
        if self.read64(REG_IQH)? != ir::queue_offset(queue.tail) {
            return Err("queue_not_drained");
        }
        Ok(())
    }

    /// Queued invalidation on; register-based invalidation is over.
    fn queue_on(&mut self, mut queue: InvQueue) -> Result<(), &'static str> {
        let iqa = ir::iqa(queue.queue, queue.width, IQ_SIZE_FIELD).map_err(|e| e.reason())?;
        queue.saved_iqa = self.read64(REG_IQA)?;
        queue.saved_irta = self.read64(REG_IRTA)?;
        queue.tail = 0;
        self.queue = Some(queue);
        self.write64(REG_IQT, 0)?;
        self.write64(REG_IQA, iqa)?;
        self.command(GCMD_QIE, 0, GSTS_QIES)?;
        if self.read64(REG_IQH)? != 0 {
            return Err("queue_head_not_zero");
        }
        Ok(())
    }

    /// Interrupt remapping on with the empty table: every remappable
    /// interrupt is refused.
    fn remapping_on(&mut self) -> Result<(), &'static str> {
        let Some(queue) = self.queue else {
            return Err("queue_off");
        };
        let irta =
            ir::irta(queue.table, queue.width, IRT_SIZE_FIELD, false).map_err(|e| e.reason())?;
        self.write64(REG_IRTA, irta)?;
        self.command(GCMD_SIRTP, 0, GSTS_IRTPS)?;
        self.submit(ir::iec_global())?;
        self.iec_queued += 1;
        self.command(GCMD_IRE, 0, GSTS_IRES)?;
        if !self.clean()? {
            return Err("fault_after_remapping_enable");
        }
        Ok(())
    }

    /// Remapping off, the queue drained and off, the registers as they were.
    fn queue_off(&mut self) -> Result<(), &'static str> {
        let Some(queue) = self.queue else {
            return Err("queue_off");
        };
        let status = self.read32(VTD_REG_GSTS)?;
        if status & GSTS_IRES != 0 {
            self.command(0, GCMD_IRE, GSTS_IRES)?;
        }
        if status & GSTS_QIES != 0 {
            self.submit(ir::iec_global())?;
            self.iec_queued += 1;
            self.command(0, GCMD_QIE, GSTS_QIES)?;
        }
        if self.read32(VTD_REG_GSTS)? & (GSTS_QIES | GSTS_IRES) != 0 {
            return Err("remapping_still_on");
        }
        self.queue = None;
        self.write64(REG_IQT, 0)?;
        self.write64(REG_IQA, queue.saved_iqa)?;
        self.write64(REG_IRTA, queue.saved_irta)?;
        // QEMU 8.2.2 reads IQA back from the address it latched when QI was
        // enabled, so the saved value may read back as this run's queue
        // (reported as iqa_latched=1). Any other value fails.
        let programmed =
            ir::iqa(queue.queue, queue.width, IQ_SIZE_FIELD).map_err(|e| e.reason())?;
        let readback = ir::iqa_readback(self.read64(REG_IQA)?, queue.saved_iqa, programmed);
        if readback == ir::IqaReadback::Foreign
            || self.read64(REG_IRTA)? != queue.saved_irta
            || self.read64(REG_IQH)? != 0
        {
            return Err("remapping_registers_not_restored");
        }
        self.iqa_latched = readback == ir::IqaReadback::LatchedOurs;
        Ok(())
    }

    /// One GCMD write that keeps every persistent enable the unit reports,
    /// so switching one feature never switches another off.
    fn command(&mut self, enable: u32, disable: u32, status_bit: u32) -> Result<(), &'static str> {
        let status = self.read32(VTD_REG_GSTS)?;
        self.write32(VTD_REG_GCMD, ir::command(status, enable, disable))?;
        self.wait32(VTD_REG_GSTS, status_bit, enable & status_bit != 0)
    }

    fn set_translation(&mut self, on: bool) -> Result<(), &'static str> {
        if on {
            self.command(GCMD_TE, 0, GSTS_TES)
        } else {
            self.command(0, GCMD_TE, GSTS_TES)
        }
    }

    /// Every fault record that is present, with nothing else pending.
    fn clean(&mut self) -> Result<bool, &'static str> {
        if self.read32(VTD_REG_FSTS)? & (FSTS_PPF | FSTS_PFO) != 0 {
            return Ok(false);
        }
        for index in 0..self.record_count {
            if self.read64(self.fault_records + index * 16 + 8)? & FRCD_FAULT != 0 {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The one recorded fault, then cleared. Overflow (further faults not
    /// recorded) is reported and cleared too; it does not hide the record.
    fn take_fault(&mut self) -> Result<Fault, &'static str> {
        let status = self.read32(VTD_REG_FSTS)?;
        if status & FSTS_PPF == 0 {
            return Err("no_fault_recorded");
        }
        let mut found = None;
        for index in 0..self.record_count {
            let at = self.fault_records + index * 16;
            let high = self.read64(at + 8)?;
            if high & FRCD_FAULT == 0 {
                continue;
            }
            if found.is_some() {
                return Err("more_than_one_fault_record");
            }
            found = Some(Fault {
                address: self.read64(at)? & !0xfff,
                source_id: high as u16,
                reason: (high >> 32) as u8,
                read: high & FRCD_READ != 0,
                overflow: status & FSTS_PFO != 0,
            });
            self.write64(at + 8, FRCD_FAULT)?;
        }
        if status & FSTS_PFO != 0 {
            self.write32(VTD_REG_FSTS, FSTS_PFO)?;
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
/// The interrupt remapping table: 256 entries, one page, all not present,
/// so every remappable interrupt is refused. The invalidation queue: 256
/// descriptors, one page.
const IRT_SIZE_FIELD: u8 = 7;
const IQ_SIZE_FIELD: u8 = 0;

/// Queued invalidation, on from just after the context cache is flushed
/// until translation is off. While it is on VT-d forbids the register-based
/// CCMD and IOTLB invalidations, so every IOTLB invalidation (enabling
/// translation and each revocation) and every interrupt-entry invalidation
/// goes through this queue and is completed by a wait descriptor.
#[derive(Clone, Copy)]
struct InvQueue {
    hhdm: u64,
    width: u8,
    queue: u64,
    table: u64,
    status: u64,
    tail: u32,
    sequence: u32,
    saved_iqa: u64,
    saved_irta: u64,
}

impl InvQueue {
    fn status_word(&self) -> u32 {
        // SAFETY: the status frame was allocated for this proof and is
        // reached through the HHDM; the unit writes it by DMA.
        unsafe { ((self.hhdm + self.status) as *const u32).read_volatile() }
    }

    fn put(&mut self, descriptor: Descriptor) {
        let at = self.hhdm + self.queue + ir::queue_offset(self.tail);
        // SAFETY: `at` is inside the queue frame (tail < 256 entries of 16
        // bytes); the unit only reads descriptors at or after its head.
        unsafe {
            (at as *mut u64).write_volatile(descriptor[0]);
            ((at + 8) as *mut u64).write_volatile(descriptor[1]);
        }
        self.tail = (self.tail + 1) % ir::iq_entries(IQ_SIZE_FIELD);
    }
}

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

fn complete(
    domain: &mut DmaDomain<FRAMES>,
    request: InvalidationRequest,
    hardware: impl FnOnce() -> Result<(), &'static str>,
) -> Result<InvalidationCompletion, &'static str> {
    if let Err(reason) = hardware() {
        let _ = domain.record_invalidation_failed(request);
        return Err(reason);
    }
    domain
        .record_invalidation_complete(request)
        .map_err(|_| "ledger_rejected_completion")
}

#[allow(clippy::too_many_arguments)]
fn revoke(
    domain: &mut DmaDomain<FRAMES>,
    tables: &mut DmaPageTables<'_>,
    unit: &mut Unitregs<'_>,
    leases: &mut [Option<DmaMappingLease>; FRAMES],
    device: PciFunction,
    frames: &Frames,
    role: usize,
) -> Result<(), &'static str> {
    let lease = leases[role].take().ok_or("role_not_mapped")?;
    let request = domain.unmap(lease).map_err(|_| "ledger_unmap")?;
    let (hardware, _) = permissions(role);
    let completion = complete(domain, request, || {
        tables
            .unmap_page(device, iova(role), frames.phys[role], hardware)
            .map_err(|_| "page_table_unmap")?;
        unit.invalidate_domain()
    })?;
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

/// Translation on, driver proof, probes, revocation, translation off.
/// `te_on` and `bme_on` stay true only while that may still be the case.
#[allow(clippy::too_many_arguments)]
fn translated(
    hhdm: u64,
    unit_info: Unit,
    unit: &mut Unitregs<'_>,
    function: PciAddress,
    original_command: u16,
    frames: &mut Frames,
    tables_phys: &[u64; 2 + SECOND_LEVEL_PAGES],
    remap_phys: [u64; 3],
    canary: u64,
    te_on: &mut bool,
    bme_on: &mut bool,
    controller_was_enabled: &mut bool,
) -> Result<(driver::Evidence, Probes), &'static str> {
    let device = unit_info.device;
    let policy = PciDevice {
        segment: device.segment,
        bus: device.bus,
        device: device.device,
        function: device.function,
    };
    let [root_phys, context_phys, sl @ ..] = *tables_phys;
    let mut sl_pages: [&mut IommuTablePage; SECOND_LEVEL_PAGES] =
        sl.map(|physical| table_page(hhdm, physical));
    let mut tables = DmaPageTables::new(device, &mut sl_pages[..], &sl, unit_info.width)
        .map_err(|_| "page_tables_new")?;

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
    if !root.contains_context_table(device.bus, context_phys) {
        return Err("root_entry_readback");
    }

    let status = unit.read32(VTD_REG_GSTS)?;
    if status & (GSTS_TES | GSTS_ROOT_TABLE_POINTER | GSTS_QIES | GSTS_IRES) != 0 {
        return Err("unit_already_active");
    }
    let mut isolation = [None; 4];
    let observe = |unit: &mut Unitregs<'_>, kernel| -> Result<_, &'static str> {
        Ok(Some(probe::observe(
            unit.read32(VTD_REG_GSTS)?,
            unit.read64(VTD_REG_RTADDR)?,
            unit_info.width,
            hhdm,
            tables_phys,
            (device.bus, device.device, device.function),
            kernel,
        )))
    };
    isolation[0] = observe(unit, None)?;
    if isolation[0].map(DmaIsolationEvidence::flags) != Some(ISOLATION_BEFORE) {
        return Err("isolation_evidence_before_setup");
    }
    if !unit.clean()? {
        return Err("fault_pending_before_setup");
    }
    unit.write64(VTD_REG_RTADDR, root_phys)?;
    unit.write32(VTD_REG_GCMD, GCMD_SET_ROOT_TABLE)?;
    unit.wait32(VTD_REG_GSTS, GSTS_ROOT_TABLE_POINTER, true)?;
    if unit.read64(VTD_REG_RTADDR)? != root_phys {
        return Err("root_pointer_readback");
    }
    unit.write64(VTD_REG_CCMD, CCMD_INVALIDATE | CCMD_GLOBAL)?;
    unit.wait64(VTD_REG_CCMD, CCMD_INVALIDATE, false)?;

    // From here every invalidation is queued.
    let [queue, table, status] = remap_phys;
    unit.queue_on(InvQueue {
        hhdm,
        width: unit_info.width,
        queue,
        table,
        status,
        tail: 0,
        sequence: 0,
        saved_iqa: 0,
        saved_irta: 0,
    })?;

    // Publish every frame: ledger first, then the page table, then one
    // domain invalidation once translation is on covers them all.
    let mut domain =
        DmaDomain::<FRAMES>::new(policy, DOMAIN, IOVA_WIDTH).map_err(|_| "ledger_new")?;
    let mut leases = [None; FRAMES];
    let mut publishes = [None; FRAMES];
    for role in 0..FRAMES {
        let (hardware, ledger) = permissions(role);
        let (lease, publish) = domain
            .map(iova(role), frames.phys[role], PAGE, ledger)
            .map_err(|_| "ledger_map")?;
        leases[role] = Some(lease);
        publishes[role] = Some(publish);
        tables
            .map_page(device, iova(role), frames.phys[role], hardware)
            .map_err(|_| "page_table_map")?;
    }
    *te_on = true;
    let enabled = unit
        .set_translation(true)
        .and_then(|()| unit.invalidate_domain());
    for publish in publishes.into_iter().flatten() {
        let outcome = complete(&mut domain, publish, || enabled)?;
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

    // Every mapping agreed with the ledger above, so the kernel vouches for
    // its own domain; the evidence must come from what the unit walks.
    isolation[1] = observe(
        unit,
        Some(KernelDomain {
            domain_id: DOMAIN,
            root: tables.root_address(),
            address_width_code: 2,
            mappings_validated: true,
        }),
    )?;
    if isolation[1].map(DmaIsolationEvidence::flags) != Some(ISOLATION_LIVE) {
        return Err("isolation_evidence_while_translating");
    }

    // The point a loader would bind: translation live and interrupts
    // remapped. Every property must now hold, read from the unit, and
    // remapping stays on for the whole run.
    unit.remapping_on()?;
    isolation[2] = observe(
        unit,
        Some(KernelDomain {
            domain_id: DOMAIN,
            root: tables.root_address(),
            address_width_code: 2,
            mappings_validated: true,
        }),
    )?;
    if isolation[2].map(DmaIsolationEvidence::flags) != Some(ISOLATION_GATE)
        || !isolation[2].is_some_and(DmaIsolationEvidence::permits_dma)
    {
        return Err("isolation_evidence_at_the_gate");
    }

    *bme_on = true;
    config_write_u16(
        function,
        PCI_COMMAND,
        original_command | COMMAND_MEMORY | COMMAND_BUS_MASTER | COMMAND_INTX_DISABLE,
    );
    let mut probes = Probes {
        isolation,
        ..Probes::default()
    };
    let evidence = driver::run_with(
        &*frames,
        controller_was_enabled,
        |io, regs, frames, blocks| {
            if !unit.clean()? {
                return Err("fault_during_translated_io");
            }
            if unit.read32(VTD_REG_GSTS)? & (GSTS_TES | GSTS_QIES | GSTS_IRES)
                != GSTS_TES | GSTS_QIES | GSTS_IRES
            {
                return Err("remapping_not_on_during_io");
            }

            // A read aimed straight at physical RAM, as a driver or device
            // ignoring the domain would: the unit must refuse the write.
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

            // Revoke one read target; its old address must stop working.
            revoke(
                &mut domain,
                &mut tables,
                unit,
                &mut leases,
                device,
                frames,
                DATA_B,
            )?;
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
    *bme_on = false;
    if !unit.clean()? {
        return Err("fault_during_shutdown");
    }
    for role in 0..FRAMES {
        if leases[role].is_some() {
            revoke(
                &mut domain,
                &mut tables,
                unit,
                &mut leases,
                device,
                frames,
                role,
            )?;
        }
        agrees(&domain, &tables, policy, device, frames, role, false)?;
        frames.dma[role] = frames.phys[role];
    }
    unit.set_translation(false)?;
    *te_on = false;
    unit.queue_off()?;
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
    Ok((evidence, probes))
}

/// BSP only, interrupts disabled, after the APs park.
pub fn verify(hhdm: u64, entries: &[&Entry]) -> bool {
    x86_64::instructions::interrupts::disable();
    let Some(unit_info) = recorded_unit() else {
        return fail("no_scoped_dmar_unit");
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
    let Some(mut mapper) = driver::mapper(hhdm) else {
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
    let mut unit = Unitregs {
        window,
        fault_records,
        record_count,
        iotlb,
        queue: None,
        iotlb_register: 0,
        iotlb_queued: 0,
        iec_queued: 0,
        iqa_latched: false,
    };

    let frames_before = pmm::statistics().allocated_frames;
    let Some(mut frames) = Frames::allocate(hhdm) else {
        unmap_all(&mut mapper);
        return fail("frame_allocation_failed");
    };
    let mut extra = [0u64; 6 + SECOND_LEVEL_PAGES];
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
    let canary = extra[0];
    let tables_phys: [u64; 2 + SECOND_LEVEL_PAGES] = core::array::from_fn(|index| extra[index + 1]);
    let remap_phys: [u64; 3] = core::array::from_fn(|index| extra[index + 3 + SECOND_LEVEL_PAGES]);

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

    let (mut te_on, mut bme_on, mut controller_was_enabled) = (false, false, false);
    let outcome = translated(
        hhdm,
        unit_info,
        &mut unit,
        function,
        original_command,
        &mut frames,
        &tables_phys,
        remap_phys,
        canary,
        &mut te_on,
        &mut bme_on,
        &mut controller_was_enabled,
    );

    // Whatever happened: device quiet first, then translation off. Memory
    // the device or the unit might still reach is kept, never freed.
    let device_quiet = !bme_on || driver::quiesce(function, original_command);
    let unit_off = (!te_on || unit.set_translation(false).is_ok())
        && (unit.queue.is_none() || unit.queue_off().is_ok());
    let restored = device_quiet
        && unit_off
        && unit
            .read32(VTD_REG_GSTS)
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
