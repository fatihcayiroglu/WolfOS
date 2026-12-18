//! QEMU proof: Intel VT-d interrupt remapping, driven through the queued
//! invalidation interface, with a PCI function's MSIs as the subject.
//!
//! ACPI discovery records the single DMAR unit and confirms that QEMU's EDU
//! function is in its scope. After the APs park, the BSP (interrupts off,
//! 8259 PIC masked, EDU INTx disabled):
//!
//! - turns on queued invalidation with a one-page queue and a status dword
//!   that every invalidation-wait descriptor writes;
//! - builds a 256-entry interrupt remapping table in xAPIC mode, latches it
//!   with SIRTP, invalidates the interrupt entry cache globally and turns
//!   interrupt remapping on;
//! - programs the EDU function's MSI capability with a remappable-format
//!   address naming handle 0, whose entry sends vector A to the BSP and
//!   accepts only the EDU function's own requester id.
//!
//! On that live setup it then shows:
//!
//! 1. eight raises arrive on vector A, exactly one per raise;
//! 2. after the entry is retargeted to vector B (update, index-selective
//!    invalidation, wait), four raises arrive on B and none on A;
//! 3. with the entry's source-id changed to another function, a raise is
//!    refused and recorded as a source-id fault naming handle 0 and EDU;
//! 4. a message naming handle 1, whose entry is not present, is refused and
//!    recorded as a not-present fault for index 1;
//! 5. a message naming handle 256, past the end of the table, is refused and
//!    recorded as an index-overflow fault for index 256;
//! 6. with handle 0 restored, one more raise arrives on vector A.
//!
//! Each refused message delivers nothing on either vector, and each fault
//! record is cleared before the next phase (QEMU folds a second fault from
//! the same requester into an uncleared record). Afterwards MSI and bus
//! mastering are off, interrupt remapping and queued invalidation are
//! turned off again, the queue and table registers hold their earlier
//! values, no fault is pending, and the three frames are returned only once
//! the unit has been shown to be off.
//!
//! QEMU reads an entry from memory for every message and keeps no interrupt
//! entry cache, so this proves the invalidation queue processes descriptors
//! and completes waits, not that a stale cached entry would otherwise have
//! been used. Compatibility-format messages are not tested: QEMU passes them
//! through regardless of the CFI bit. Proof flavor only; no production
//! interrupt path uses remapping yet, and nothing here has run on physical
//! hardware.

use core::arch::asm;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicU64, Ordering};
use limine::memmap::Entry;
use x86_64::structures::idt::InterruptStackFrame;
use x86_64::structures::paging::OffsetPageTable;

use crate::bsp_lapic_slot::{self as lapic, read as lapic_read, write as lapic_write};
use crate::driver_security::{DmaIsolationEvidence, PciLocation};
use crate::ioapic_probe::{map_device_page, unmap_device_page};
use crate::iommu_backend::{
    IommuMmioWindow, VTD_REG_CAP, VTD_REG_ECAP, VTD_REG_FSTS, VTD_REG_GCMD, VTD_REG_GSTS,
    VTD_REG_RTADDR, VTD_REG_VERSION, VtdCapabilities,
};
use crate::msi_layout::{MsiCapability, PCI_COMMAND_INTX_DISABLE, find_msi};
use crate::pci::{self, PciAddress, config_read_u16, config_read_u32, config_snapshot};
use crate::qemu_pci_write::{config_write_u16, config_write_u32};
use crate::vtd_ir_layout::{
    self as layout, Descriptor, ECAP_IR, ECAP_QI, FECTL_IM, FRCD_FAULT, FSTS_ICE, FSTS_IQE,
    FSTS_ITE, FSTS_PFO, FSTS_PPF, GCMD_IRE, GCMD_QIE, GCMD_SIRTP, GSTS_IRES, GSTS_IRTPS, GSTS_QIES,
    GSTS_TES, InterruptFault, Irte, REASON_INDEX_OVER, REASON_NOT_PRESENT, REASON_SOURCE_ID,
    REG_FECTL, REG_IQA, REG_IQH, REG_IQT, REG_IRTA, SourceCheck,
};
use crate::vtd_isolation_probe as probe;
use crate::{lapic_irq_layout, pmm, serial};

/// Not produced by either 8259 (0x08..=0x0f, 0x70..=0x77 or 0x20..=0x2f)
/// and used by no other handler in this flavor.
pub const VECTOR_A: u8 = 0x46;
pub const VECTOR_B: u8 = 0x47;
pub const SPURIOUS_VECTOR: u8 = 0xff;
/// Dedicated slots for EDU's first BAR0 page and the unit's registers.
const EDU_SLOT: u64 = 0x0000_4000_001a_0000;
const IOMMU_SLOT: u64 = 0x0000_4000_001b_0000;
const PAGE: u64 = 4096;
/// 2^(7+1) = 256 entries of 16 bytes: exactly one page.
const IRT_SIZE_FIELD: u8 = 7;
/// 2^(0+8) = 256 descriptors of 16 bytes: exactly one page.
const IQ_SIZE_FIELD: u8 = 0;
const HANDLE: u16 = 0;
const ABSENT_HANDLE: u16 = 1;
const OVERFLOW_HANDLE: u16 = 256;
const RAISES: u64 = 8;
const RETARGET_RAISES: u64 = 4;
const DELIVERED: u64 = RAISES + RETARGET_RAISES + 1;

const PCI_COMMAND: u8 = 0x04;
const COMMAND_MEMORY: u16 = 1 << 1;
const COMMAND_BUS_MASTER: u16 = 1 << 2;
const EDU_IDENT: usize = 0x00;
const EDU_IDENT_LOW_BYTE: u32 = 0xed;
const EDU_IRQ_STATUS: usize = 0x24;
const EDU_IRQ_RAISE: usize = 0x60;
const EDU_IRQ_ACK: usize = 0x64;
const EDU_IRQ_BIT: u32 = 1;
const MAX_SPINS: u64 = 50_000_000;
const NEGATIVE_SPINS: u64 = 5_000_000;
const SETTLE_SPINS: u64 = 500_000;
const MAX_POLLS: usize = 1_000_000;
const PIC_MASTER_DATA: u16 = 0x21;
const PIC_SLAVE_DATA: u16 = 0xa1;

static HITS_A: AtomicU64 = AtomicU64::new(0);
static HITS_B: AtomicU64 = AtomicU64::new(0);
static EOIS: AtomicU64 = AtomicU64::new(0);
static SPURIOUS: AtomicU64 = AtomicU64::new(0);

fn acknowledge() {
    let (offset, value) = lapic_irq_layout::eoi_write();
    lapic_write(offset, value);
    EOIS.fetch_add(1, Ordering::Relaxed);
}

/// Counts one remapped message on vector A and acknowledges it.
pub extern "x86-interrupt" fn vector_a(_frame: InterruptStackFrame) {
    HITS_A.fetch_add(1, Ordering::Relaxed);
    acknowledge();
}

/// Counts one remapped message on vector B and acknowledges it.
pub extern "x86-interrupt" fn vector_b(_frame: InterruptStackFrame) {
    HITS_B.fetch_add(1, Ordering::Relaxed);
    acknowledge();
}

/// Spurious LAPIC interrupts are counted and never acknowledged.
pub extern "x86-interrupt" fn spurious(_frame: InterruptStackFrame) {
    SPURIOUS.fetch_add(1, Ordering::Relaxed);
}

const UNIT_SET: u64 = 1 << 63;
static UNIT_BASE: AtomicU64 = AtomicU64::new(0);
/// width | segment << 8 | bus << 24 | device << 32 | function << 40 |
/// explicit scope << 48 | set << 63.
static UNIT_INFO: AtomicU64 = AtomicU64::new(0);

/// ACPI discovery: the single DMAR unit and whether the EDU function was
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
struct UnitInfo {
    base: u64,
    width: u8,
    segment: u16,
    function: PciAddress,
    explicit_scope: bool,
}

fn recorded_unit() -> Option<UnitInfo> {
    let info = UNIT_INFO.load(Ordering::Acquire);
    if info & UNIT_SET == 0 {
        return None;
    }
    Some(UnitInfo {
        base: UNIT_BASE.load(Ordering::Acquire),
        width: info as u8,
        segment: (info >> 8) as u16,
        function: PciAddress {
            bus: (info >> 24) as u8,
            device: (info >> 32) as u8,
            function: (info >> 40) as u8,
        },
        explicit_scope: (info >> 48) & 1 != 0,
    })
}

fn fail(reason: &str) -> bool {
    serial::write_fmt(format_args!("WOLFOS_VTD_IR_ERROR reason={}\n", reason));
    false
}

fn outb(port: u16, value: u8) {
    // SAFETY: legacy PIC data ports on the BSP at CPL0, QEMU-only flavor.
    unsafe {
        asm!("out dx, al", in("dx") port, in("al") value,
            options(nomem, nostack, preserves_flags));
    }
}

fn inb(port: u16) -> u8 {
    let value: u8;
    // SAFETY: as for `outb`; reading a PIC mask has no side effect.
    unsafe {
        asm!("in al, dx", in("dx") port, lateout("al") value,
            options(nomem, nostack, preserves_flags));
    }
    value
}

fn edu_read(offset: usize) -> u32 {
    // SAFETY: EDU's first BAR0 page is mapped UC at EDU_SLOT between map and
    // unmap; registers below 0x80 take 32-bit accesses.
    unsafe { ((EDU_SLOT as usize + offset) as *const u32).read_volatile() }
}

fn edu_write(offset: usize, value: u32) {
    // SAFETY: as for `edu_read`.
    unsafe { ((EDU_SLOT as usize + offset) as *mut u32).write_volatile(value) }
}

fn spin(count: u64) {
    for _ in 0..count {
        core::hint::spin_loop();
    }
}

/// The unit's registers plus the queue and table this proof owns.
struct Unit<'a> {
    window: IommuMmioWindow<'a>,
    width: u8,
    fault_records: u64,
    record_count: u64,
    hhdm: u64,
    queue: u64,
    table: u64,
    status: u64,
    tail: u32,
    sequence: u32,
    invalidations: u32,
    waits: u32,
    /// Live isolation evidence for EDU before remapping is set up, while it
    /// remaps, and after it is off.
    isolation: [Option<DmaIsolationEvidence>; 3],
}

/// Interrupt remapping is the only property this proof turns on: no DMA
/// translation, root table or domain exists, so the binding gate must see
/// exactly that one property while remapping, and none before or after.
const ISOLATION_OFF: [bool; 6] = [false; 6];
const ISOLATION_LIVE: [bool; 6] = [false, false, true, false, false, false];

impl Unit<'_> {
    /// Evidence from the unit's live registers. No DMA table page belongs
    /// to this proof, so none is read.
    fn observe(&mut self, function: PciAddress) -> Result<DmaIsolationEvidence, &'static str> {
        let gsts = self.read32(VTD_REG_GSTS)?;
        let rtaddr = self.read64(VTD_REG_RTADDR)?;
        Ok(probe::observe(
            gsts,
            rtaddr,
            self.width,
            self.hhdm,
            &[],
            // run() refuses any unit outside segment 0.
            PciLocation { segment: 0, bus: function.bus, device: function.device, function: function.function },
            None,
        ))
    }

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

    /// One GCMD write that turns `enable` on and `disable` off and keeps
    /// every other persistent state, then the status bit settling.
    fn command(&mut self, enable: u32, disable: u32, status_bit: u32) -> Result<(), &'static str> {
        let status = self.read32(VTD_REG_GSTS)?;
        self.write32(VTD_REG_GCMD, layout::command(status, enable, disable))?;
        let want = enable & status_bit != 0;
        for _ in 0..MAX_POLLS {
            if (self.read32(VTD_REG_GSTS)? & status_bit != 0) == want {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("iommu_status_timeout")
    }

    fn status_word(&self) -> u32 {
        // SAFETY: the status frame was allocated for this proof and is
        // reached through the HHDM; the unit writes it by DMA.
        unsafe { ((self.hhdm + self.status) as *const u32).read_volatile() }
    }

    fn put_descriptor(&mut self, descriptor: Descriptor) {
        let at = self.hhdm + self.queue + layout::queue_offset(self.tail);
        // SAFETY: `at` is inside the queue frame (tail < 256 entries of 16
        // bytes); the unit only reads descriptors at or after its head.
        unsafe {
            (at as *mut u64).write_volatile(descriptor[0]);
            ((at + 8) as *mut u64).write_volatile(descriptor[1]);
        }
        self.tail = (self.tail + 1) % layout::iq_entries(IQ_SIZE_FIELD);
    }

    /// Submit `descriptor` and an invalidation wait, move the tail, and wait
    /// for the status write. The queue must then be empty and error-free.
    fn invalidate(&mut self, descriptor: Descriptor) -> Result<(), &'static str> {
        if self.read32(VTD_REG_FSTS)? & (FSTS_IQE | FSTS_ICE | FSTS_ITE) != 0 {
            return Err("queue_error_before_submit");
        }
        self.sequence = self.sequence.wrapping_add(1);
        let wait = layout::wait(self.sequence, self.status, self.width).map_err(|e| e.reason())?;
        self.put_descriptor(descriptor);
        self.put_descriptor(wait);
        self.write64(REG_IQT, layout::queue_offset(self.tail))?;
        let mut done = false;
        for _ in 0..MAX_POLLS {
            if self.status_word() == self.sequence {
                done = true;
                break;
            }
            core::hint::spin_loop();
        }
        if !done {
            return Err("invalidation_wait_timeout");
        }
        if self.read32(VTD_REG_FSTS)? & (FSTS_IQE | FSTS_ICE | FSTS_ITE) != 0 {
            return Err("queue_error_after_submit");
        }
        if layout::queue_index(self.read64(REG_IQH)?) != self.tail {
            return Err("queue_head_behind_tail");
        }
        self.invalidations += 1;
        self.waits += 1;
        Ok(())
    }

    fn entry_pointer(&self, index: u16) -> u64 {
        self.hhdm + self.table + u64::from(index) * 16
    }

    fn entry(&self, index: u16) -> Irte {
        let at = self.entry_pointer(index);
        // SAFETY: index < 256, inside the table frame reached through HHDM.
        unsafe {
            Irte {
                low: (at as *const u64).read_volatile(),
                high: ((at + 8) as *const u64).read_volatile(),
            }
        }
    }

    fn write_entry(&mut self, index: u16, entry: Irte) {
        let at = self.entry_pointer(index);
        // SAFETY: as for `entry`; each half is one 64-bit store.
        unsafe {
            ((at + 8) as *mut u64).write_volatile(entry.high);
            (at as *mut u64).write_volatile(entry.low);
        }
    }

    /// Replace entry `index`, never exposing a present entry with a mix of
    /// old and new halves, then invalidate it and wait.
    fn install(&mut self, index: u16, entry: Irte) -> Result<(), &'static str> {
        if !entry.reserved_clear() {
            return Err("irte_reserved_bits");
        }
        let entry_invalidation = layout::iec_entries(index, 0).map_err(|e| e.reason())?;
        let old = self.entry(index);
        if old.present() && old.high != entry.high {
            self.write_entry(index, old.withdrawn());
            self.invalidate(entry_invalidation)?;
        }
        self.write_entry(index, entry);
        self.invalidate(entry_invalidation)
    }

    /// No fault pending, overflowed or recorded.
    fn clean(&mut self) -> Result<bool, &'static str> {
        if self.read32(VTD_REG_FSTS)? & (FSTS_PPF | FSTS_PFO | FSTS_IQE) != 0 {
            return Ok(false);
        }
        for index in 0..self.record_count {
            if self.read64(self.fault_records + index * 16 + 8)? & FRCD_FAULT != 0 {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The one recorded interrupt-remapping fault, then cleared.
    fn take_fault(&mut self) -> Result<(InterruptFault, bool), &'static str> {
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
            let low = self.read64(at)?;
            found = Some(layout::interrupt_fault(low, high).ok_or("not_an_interrupt_fault")?);
            self.write64(at + 8, FRCD_FAULT)?;
        }
        if status & FSTS_PFO != 0 {
            self.write32(VTD_REG_FSTS, FSTS_PFO)?;
        }
        let fault = found.ok_or("fault_status_without_record")?;
        if !self.clean()? {
            return Err("fault_not_cleared");
        }
        Ok((fault, status & FSTS_PFO != 0))
    }
}

#[derive(Clone, Copy)]
struct SavedMsi {
    command: u16,
    control: u16,
    address_low: u32,
    address_high: Option<u32>,
    data: u16,
}

fn save_msi(function: PciAddress, cap: MsiCapability) -> SavedMsi {
    SavedMsi {
        command: config_read_u32(function, PCI_COMMAND) as u16,
        control: config_read_u16(function, cap.control_offset()),
        address_low: config_read_u32(function, cap.address_low_offset()),
        address_high: cap
            .address_high_offset()
            .map(|offset| config_read_u32(function, offset)),
        data: config_read_u16(function, cap.data_offset()),
    }
}

/// MSI off first, then the message registers and COMMAND as they were.
fn restore_msi(function: PciAddress, cap: MsiCapability, saved: SavedMsi) -> bool {
    config_write_u16(function, cap.control_offset(), cap.disabled());
    config_write_u32(function, cap.address_low_offset(), saved.address_low);
    if let (Some(offset), Some(value)) = (cap.address_high_offset(), saved.address_high) {
        config_write_u32(function, offset, value);
    }
    config_write_u16(function, cap.data_offset(), saved.data);
    config_write_u16(function, cap.control_offset(), saved.control);
    config_write_u16(function, PCI_COMMAND, saved.command);
    let now = save_msi(function, cap);
    now.command == saved.command
        && now.control == saved.control
        && now.address_low == saved.address_low
        && now.address_high == saved.address_high
        && now.data == saved.data
}

/// Point the function's MSI at remapping handle `handle` (data 0), with MSI
/// off while the message registers change.
fn aim(function: PciAddress, cap: MsiCapability, handle: u16) -> bool {
    let address = layout::remappable_msi_address(handle);
    config_write_u16(function, cap.control_offset(), cap.disabled());
    config_write_u32(function, cap.address_low_offset(), address);
    if let Some(offset) = cap.address_high_offset() {
        config_write_u32(function, offset, 0);
    }
    config_write_u16(function, cap.data_offset(), 0);
    config_write_u16(function, cap.control_offset(), cap.single_vector_enable());
    config_read_u32(function, cap.address_low_offset()) == address
        && cap
            .address_high_offset()
            .is_none_or(|offset| config_read_u32(function, offset) == 0)
        && config_read_u16(function, cap.data_offset()) == 0
        && config_read_u16(function, cap.control_offset()) == cap.single_vector_enable()
        && layout::remappable_handle(address) == Some(handle)
}

fn hits() -> (u64, u64) {
    (
        HITS_A.load(Ordering::Relaxed),
        HITS_B.load(Ordering::Relaxed),
    )
}

/// Raise once and require exactly one more message on `counter`'s vector
/// and none on the other.
fn raise_delivered(on_a: bool) -> bool {
    let (a, b) = hits();
    x86_64::instructions::interrupts::enable();
    edu_write(EDU_IRQ_RAISE, EDU_IRQ_BIT);
    let mut arrived = false;
    for _ in 0..MAX_SPINS {
        let (now_a, now_b) = hits();
        if if on_a { now_a > a } else { now_b > b } {
            arrived = true;
            break;
        }
        core::hint::spin_loop();
    }
    edu_write(EDU_IRQ_ACK, EDU_IRQ_BIT);
    spin(SETTLE_SPINS);
    x86_64::instructions::interrupts::disable();
    let expected = if on_a { (a + 1, b) } else { (a, b + 1) };
    arrived && hits() == expected
}

/// Raise once and require that the device recorded the raise and that no
/// message arrived on either vector.
fn raise_refused() -> bool {
    let before = hits();
    edu_write(EDU_IRQ_RAISE, EDU_IRQ_BIT);
    x86_64::instructions::interrupts::enable();
    spin(NEGATIVE_SPINS);
    x86_64::instructions::interrupts::disable();
    let recorded = edu_read(EDU_IRQ_STATUS) & EDU_IRQ_BIT != 0;
    edu_write(EDU_IRQ_ACK, EDU_IRQ_BIT);
    recorded && hits() == before && edu_read(EDU_IRQ_STATUS) == 0
}

#[derive(Default)]
struct Refusal {
    refused: bool,
    reason: u8,
    index: u16,
    source_id: u16,
    overflow: bool,
}

fn refused_phase(unit: &mut Unit<'_>) -> Result<Refusal, &'static str> {
    let refused = raise_refused();
    let (fault, overflow) = unit.take_fault()?;
    Ok(Refusal {
        refused,
        reason: fault.reason,
        index: fault.index,
        source_id: fault.source_id,
        overflow,
    })
}

#[derive(Default)]
struct Evidence {
    remapped: u64,
    per_raise_exact: bool,
    wrong_vector: u64,
    retargeted: u64,
    stale_after_retarget: u64,
    sid_mismatch: Refusal,
    not_present: Refusal,
    index_over: Refusal,
    recovered: bool,
    lapic_idle: bool,
    lowered: bool,
}

/// The phases, on a unit with QI and IR on and the function's MSI enabled.
fn phases(
    unit: &mut Unit<'_>,
    function: PciAddress,
    cap: MsiCapability,
    source: u16,
    apic_id: u8,
) -> Result<Evidence, &'static str> {
    let mut evidence = Evidence::default();
    // 1: every raise arrives once on vector A.
    let mut exact = true;
    for _ in 0..RAISES {
        exact &= raise_delivered(true);
        if !exact {
            break;
        }
    }
    evidence.per_raise_exact = exact;
    evidence.remapped = HITS_A.load(Ordering::Relaxed);
    evidence.wrong_vector = HITS_B.load(Ordering::Relaxed);
    if !exact {
        return Ok(evidence);
    }

    // 2: retarget the live entry to vector B.
    unit.install(
        HANDLE,
        Irte::xapic_fixed(VECTOR_B, apic_id, SourceCheck::Exact(source)),
    )?;
    let a_before = HITS_A.load(Ordering::Relaxed);
    for _ in 0..RETARGET_RAISES {
        if !raise_delivered(false) {
            break;
        }
    }
    evidence.retargeted = HITS_B.load(Ordering::Relaxed) - evidence.wrong_vector;
    evidence.stale_after_retarget = HITS_A.load(Ordering::Relaxed) - a_before;

    // 3: the entry accepts only another requester; EDU's message is refused.
    unit.install(
        HANDLE,
        Irte::xapic_fixed(VECTOR_A, apic_id, SourceCheck::Exact(source ^ (1 << 3))),
    )?;
    evidence.sid_mismatch = refused_phase(unit)?;

    // 4: the entry restored; a message naming an absent entry is refused.
    unit.install(
        HANDLE,
        Irte::xapic_fixed(VECTOR_A, apic_id, SourceCheck::Exact(source)),
    )?;
    if unit.entry(ABSENT_HANDLE).present() {
        return Err("absent_entry_present");
    }
    if !aim(function, cap, ABSENT_HANDLE) {
        return Err("msi_aim_absent");
    }
    evidence.not_present = refused_phase(unit)?;

    // 5: a handle past the end of the table is refused.
    if u32::from(OVERFLOW_HANDLE) < layout::irt_entries(IRT_SIZE_FIELD) {
        return Err("overflow_handle_inside_table");
    }
    if !aim(function, cap, OVERFLOW_HANDLE) {
        return Err("msi_aim_overflow");
    }
    evidence.index_over = refused_phase(unit)?;

    // 6: back to handle 0, one more delivery on vector A.
    if !aim(function, cap, HANDLE) {
        return Err("msi_aim_recover");
    }
    evidence.recovered = raise_delivered(true);

    config_write_u16(function, cap.control_offset(), cap.disabled());
    evidence.lowered = edu_read(EDU_IRQ_STATUS) == 0;
    evidence.lapic_idle = lapic::vector_idle(VECTOR_A) && lapic::vector_idle(VECTOR_B);
    Ok(evidence)
}

/// Queue on, table latched, cache invalidated, remapping on, entry 0
/// installed, the function's MSI aimed at it; then the phases. `on` tracks
/// what is enabled so the caller can turn it off whatever happens.
#[allow(clippy::too_many_arguments)]
fn remapped(
    unit: &mut Unit<'_>,
    function: PciAddress,
    cap: MsiCapability,
    source: u16,
    apic_id: u8,
    original_command: u16,
    qie_on: &mut bool,
    ire_on: &mut bool,
) -> Result<Evidence, &'static str> {
    let width = unit.width;
    let iqa = layout::iqa(unit.queue, width, IQ_SIZE_FIELD).map_err(|e| e.reason())?;
    let irta = layout::irta(unit.table, width, IRT_SIZE_FIELD, false).map_err(|e| e.reason())?;
    let before = unit.observe(function)?;
    unit.isolation[0] = Some(before);
    if before.flags() != ISOLATION_OFF {
        return Err("isolation_evidence_before_setup");
    }
    unit.write64(REG_IQT, 0)?;
    unit.write64(REG_IQA, iqa)?;
    *qie_on = true;
    unit.command(GCMD_QIE, 0, GSTS_QIES)?;
    if unit.read64(REG_IQH)? != 0 {
        return Err("queue_head_not_zero");
    }
    unit.write_entry(
        HANDLE,
        Irte::xapic_fixed(VECTOR_A, apic_id, SourceCheck::Exact(source)),
    );
    unit.write64(REG_IRTA, irta)?;
    unit.command(GCMD_SIRTP, 0, GSTS_IRTPS)?;
    unit.invalidate(layout::iec_global())?;
    *ire_on = true;
    unit.command(GCMD_IRE, 0, GSTS_IRES)?;
    if !unit.clean()? {
        return Err("fault_after_enable");
    }
    let live = unit.observe(function)?;
    unit.isolation[1] = Some(live);
    if live.flags() != ISOLATION_LIVE {
        return Err("isolation_evidence_while_remapping");
    }

    if lapic::tpr_blocks(VECTOR_A) || lapic::tpr_blocks(VECTOR_B) {
        return Err("tpr_blocks_vector");
    }
    config_write_u16(
        function,
        PCI_COMMAND,
        original_command | COMMAND_MEMORY | PCI_COMMAND_INTX_DISABLE,
    );
    if edu_read(EDU_IDENT) & 0xff != EDU_IDENT_LOW_BYTE {
        return Err("edu_identity_mismatch");
    }
    if edu_read(EDU_IRQ_STATUS) != 0 {
        return Err("edu_interrupt_pending_on_entry");
    }
    config_write_u16(
        function,
        PCI_COMMAND,
        original_command | COMMAND_MEMORY | COMMAND_BUS_MASTER | PCI_COMMAND_INTX_DISABLE,
    );
    if !aim(function, cap, HANDLE) {
        return Err("msi_aim_handle");
    }
    phases(unit, function, cap, source, apic_id)
}

/// BSP only, after APs park with IF=0.
pub fn verify(bsp_lapic_id: u32, hhdm: u64, entries: &[&Entry]) -> bool {
    x86_64::instructions::interrupts::disable();
    let Some(info) = recorded_unit() else {
        return fail("no_scoped_dmar_unit");
    };
    let Some(function) = pci::qemu_edu_on_bus0() else {
        return fail("no_single_edu_function");
    };
    if info.segment != 0 || info.function != function {
        return fail("edu_function_not_the_recorded_one");
    }
    let Ok(apic_id) = u8::try_from(bsp_lapic_id) else {
        return fail("bsp_apic_id_not_xapic");
    };
    let config = config_snapshot(function);
    let cap = match find_msi(&config) {
        Ok(cap) => cap,
        Err(error) => return fail(error.reason()),
    };
    if cap.enabled() {
        return fail("msi_already_enabled");
    }
    if cap.per_vector_masking() {
        return fail("per_vector_mask_unsupported");
    }
    let original_command = u16::from_le_bytes([config[4], config[5]]);
    if original_command & COMMAND_BUS_MASTER != 0 {
        return fail("bus_master_already_enabled");
    }
    let bar = u32::from_le_bytes([config[0x10], config[0x11], config[0x12], config[0x13]]);
    let bar0 = u64::from(bar & 0xffff_fff0);
    if bar & 0x7 != 0 || bar0 == 0 || bar0 % PAGE != 0 {
        return fail("bar0_not_assigned_memory");
    }
    let source = layout::source_id(function.bus, function.device, function.function);

    // SAFETY: only the BSP changes the page tables; the APs and this CPU's
    // interrupt handlers never touch them, and no other mapper is live.
    let Some(mut mapper) = (unsafe { crate::paging::live_mapper(hhdm) }) else {
        return fail("invalid_cr3_or_hhdm");
    };
    let lapic_base = match lapic::map(&mut mapper, hhdm, entries, bsp_lapic_id) {
        Ok(base) => base,
        Err(reason) => return fail(reason),
    };
    let result = with_pages(
        &mut mapper,
        hhdm,
        entries,
        info,
        function,
        cap,
        bar0,
        source,
        apic_id,
        original_command,
    );
    x86_64::instructions::interrupts::disable();
    if !lapic::unmap(&mut mapper, lapic_base) {
        return fail("lapic_unmap_failed");
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn with_pages(
    mapper: &mut OffsetPageTable<'_>,
    hhdm: u64,
    entries: &[&Entry],
    info: UnitInfo,
    function: PciAddress,
    cap: MsiCapability,
    bar0: u64,
    source: u16,
    apic_id: u8,
    original_command: u16,
) -> bool {
    let pages = [(EDU_SLOT, bar0), (IOMMU_SLOT, info.base)];
    for (index, (slot, base)) in pages.iter().copied().enumerate() {
        if let Err(reason) = map_device_page(mapper, hhdm, entries, slot, base) {
            for (slot, base) in pages[..index].iter().copied() {
                let _ = unmap_device_page(mapper, slot, base);
            }
            return fail(reason);
        }
    }
    let result = with_unit(hhdm, info, function, cap, source, apic_id, original_command);
    let unmapped = pages.iter().rev().fold(true, |ok, (slot, base)| {
        unmap_device_page(mapper, *slot, *base) & ok
    });
    if !unmapped {
        return fail("unmap_failed");
    }
    result
}

fn with_unit(
    hhdm: u64,
    info: UnitInfo,
    function: PciAddress,
    cap: MsiCapability,
    source: u16,
    apic_id: u8,
    original_command: u16,
) -> bool {
    // SAFETY: IOMMU_SLOT now maps exactly the unit's register page, UC and
    // supervisor-only, with no other alias; the window bounds every access.
    let window = unsafe {
        IommuMmioWindow::from_mapped(
            NonNull::new_unchecked(IOMMU_SLOT as *mut u8),
            info.base,
            PAGE as usize,
        )
    };
    let Ok(mut window) = window else {
        return fail("iommu_window");
    };
    let snapshot = (|| -> Result<_, &'static str> {
        let read = |w: &mut IommuMmioWindow<'_>, o| w.read64(o).map_err(|_| "iommu_register_read");
        let version = window
            .read32(VTD_REG_VERSION)
            .map_err(|_| "iommu_register_read")?;
        let cap = read(&mut window, VTD_REG_CAP)?;
        let ecap = read(&mut window, VTD_REG_ECAP)?;
        VtdCapabilities::from_snapshot(info.base, info.width, version, cap, ecap)
            .map_err(|_| "unit_capabilities_rejected")?;
        let status = window
            .read32(VTD_REG_GSTS)
            .map_err(|_| "iommu_register_read")?;
        let faults = window
            .read32(VTD_REG_FSTS)
            .map_err(|_| "iommu_register_read")?;
        let fectl = window
            .read32(REG_FECTL)
            .map_err(|_| "iommu_register_read")?;
        let saved = (
            read(&mut window, REG_IQA)?,
            read(&mut window, REG_IRTA)?,
            read(&mut window, REG_IQT)?,
            read(&mut window, REG_IQH)?,
        );
        Ok((version, cap, ecap, status, faults, fectl, saved))
    })();
    let (
        version,
        cap_reg,
        ecap,
        status,
        faults,
        fectl,
        (saved_iqa, saved_irta, saved_iqt, saved_iqh),
    ) = match snapshot {
        Ok(snapshot) => snapshot,
        Err(reason) => return fail(reason),
    };
    if ecap & ECAP_QI == 0 {
        return fail("queued_invalidation_unsupported");
    }
    if ecap & ECAP_IR == 0 {
        return fail("interrupt_remapping_unsupported");
    }
    if status & (GSTS_TES | GSTS_QIES | GSTS_IRES) != 0 {
        return fail("unit_already_active");
    }
    if faults & (FSTS_PPF | FSTS_PFO | FSTS_IQE | FSTS_ICE | FSTS_ITE) != 0 {
        return fail("faults_pending_on_entry");
    }
    // A fault event would be a message to whatever FEADDR firmware left.
    if fectl & FECTL_IM == 0 {
        return fail("fault_event_unmasked");
    }
    if saved_iqh != 0 {
        return fail("queue_head_not_zero_on_entry");
    }
    let fault_records = (cap_reg >> 24 & 0x3ff) * 16;
    let record_count = (cap_reg >> 40 & 0xff) + 1;
    if fault_records < 0x40 || fault_records + record_count * 16 > PAGE {
        return fail("register_layout_outside_page");
    }

    let frames_before = pmm::statistics().allocated_frames;
    let mut frames = [0u64; 3];
    let mut allocated = 0;
    while allocated < frames.len() {
        let Some(frame) = pmm::allocate_frame() else {
            break;
        };
        // SAFETY: a freshly allocated frame, reached only through the HHDM.
        unsafe { core::ptr::write_bytes((hhdm + frame) as *mut u8, 0, PAGE as usize) };
        frames[allocated] = frame;
        allocated += 1;
    }
    let release = |count: usize| {
        frames[..count]
            .iter()
            .fold(true, |ok, frame| pmm::free_frame(*frame).is_ok() & ok)
    };
    if allocated < frames.len() {
        return fail(if release(allocated) {
            "frame_allocation_failed"
        } else {
            "frame_allocation_and_release_failed"
        });
    }
    let mut unit = Unit {
        window,
        width: info.width,
        fault_records,
        record_count,
        hhdm,
        queue: frames[0],
        table: frames[1],
        status: frames[2],
        tail: 0,
        sequence: 0,
        invalidations: 0,
        waits: 0,
        isolation: [None; 3],
    };
    // The IQA value the run writes before enabling QI; an address that
    // cannot be encoded matches no read-back.
    let programmed_iqa = layout::iqa(unit.queue, unit.width, IQ_SIZE_FIELD).unwrap_or(u64::MAX);

    serial::write_fmt(format_args!(
        "WOLFOS_VTD_IR_BEGIN bdf={:02x}:{:02x}.{} sid={:#06x} unit={:#x} version={:#x} ecap={:#x} scope={} dest={} vector_a={:#x} vector_b={:#x} table_entries={} queue_entries={} fault_records={}\n",
        function.bus,
        function.device,
        function.function,
        source,
        info.base,
        version,
        ecap,
        if info.explicit_scope {
            "device"
        } else {
            "include_all"
        },
        apic_id,
        VECTOR_A,
        VECTOR_B,
        layout::irt_entries(IRT_SIZE_FIELD),
        layout::iq_entries(IQ_SIZE_FIELD),
        record_count,
    ));

    // LAPIC and PIC: only the two vectors and the spurious vector can fire.
    let pic_masks = u16::from(inb(PIC_MASTER_DATA)) | (u16::from(inb(PIC_SLAVE_DATA)) << 8);
    outb(PIC_MASTER_DATA, 0xff);
    outb(PIC_SLAVE_DATA, 0xff);
    let svr_offset = lapic_irq_layout::SPURIOUS_VECTOR_OFFSET;
    let original_svr = lapic_read(svr_offset);
    let svr = lapic_irq_layout::enabled_svr(original_svr, SPURIOUS_VECTOR, VECTOR_A);
    let saved_msi = save_msi(function, cap);
    HITS_A.store(0, Ordering::Relaxed);
    HITS_B.store(0, Ordering::Relaxed);
    EOIS.store(0, Ordering::Relaxed);
    SPURIOUS.store(0, Ordering::Relaxed);

    let (mut qie_on, mut ire_on) = (false, false);
    let outcome = match svr {
        Ok(svr) => {
            lapic_write(svr_offset, svr);
            remapped(
                &mut unit,
                function,
                cap,
                source,
                apic_id,
                original_command,
                &mut qie_on,
                &mut ire_on,
            )
        }
        Err(_) => Err("invalid_svr"),
    };
    x86_64::instructions::interrupts::disable();

    // Device quiet first, then remapping and the queue off, then registers
    // back. Frames the unit might still read are kept, never freed.
    let device_quiet = restore_msi(function, cap, saved_msi)
        && config_read_u32(function, PCI_COMMAND) as u16 & COMMAND_BUS_MASTER == 0;
    let ire_off = !ire_on || unit.command(0, GCMD_IRE, GSTS_IRES).is_ok();
    let drained = !qie_on || (ire_off && unit.invalidate(layout::iec_global()).is_ok());
    let qie_off = !qie_on || (drained && unit.command(0, GCMD_QIE, GSTS_QIES).is_ok());
    let unit_off = ire_off
        && qie_off
        && unit
            .read32(VTD_REG_GSTS)
            .is_ok_and(|status| status & (GSTS_QIES | GSTS_IRES) == 0);
    // QEMU 8.2.2 reads IQA back from the address it latched when QI was
    // enabled, so the saved value written now may read back as our queue.
    // That is accepted and reported as iqa_latched=1; any other value fails.
    let iqa_state = if unit_off
        && unit.write64(REG_IQT, saved_iqt).is_ok()
        && unit.write64(REG_IQA, saved_iqa).is_ok()
        && unit.write64(REG_IRTA, saved_irta).is_ok()
    {
        unit.read64(REG_IQA)
            .map(|v| layout::iqa_readback(v, saved_iqa, programmed_iqa))
            .unwrap_or(layout::IqaReadback::Foreign)
    } else {
        layout::IqaReadback::Foreign
    };
    let iqa_latched = iqa_state == layout::IqaReadback::LatchedOurs;
    let registers_restored = iqa_state != layout::IqaReadback::Foreign
        && unit.read64(REG_IRTA).is_ok_and(|v| v == saved_irta)
        && unit.read64(REG_IQH).is_ok_and(|v| v == 0);
    let clean = unit.clean().unwrap_or(false);
    unit.isolation[2] = if unit_off {
        unit.observe(function).ok()
    } else {
        None
    };
    let isolation_off = unit.isolation[2].is_some_and(|after| after.flags() == ISOLATION_OFF);
    lapic_write(svr_offset, original_svr);
    outb(PIC_MASTER_DATA, pic_masks as u8);
    outb(PIC_SLAVE_DATA, (pic_masks >> 8) as u8);
    let side_restored = lapic_read(svr_offset) == original_svr
        && inb(PIC_MASTER_DATA) == pic_masks as u8
        && inb(PIC_SLAVE_DATA) == (pic_masks >> 8) as u8;
    let returned = device_quiet
        && unit_off
        && release(frames.len())
        && pmm::statistics().allocated_frames == frames_before;

    let evidence = match outcome {
        Ok(evidence) => evidence,
        Err(reason) => return fail(reason),
    };
    if !(device_quiet
        && unit_off
        && registers_restored
        && clean
        && side_restored
        && returned
        && isolation_off)
    {
        serial::write_fmt(format_args!(
            "WOLFOS_VTD_IR_ERROR reason=teardown device_quiet={} ire_off={} qie_off={} registers_restored={} clean={} svr_pic_restored={} frames_returned={} isolation_off={}\n",
            u8::from(device_quiet),
            u8::from(ire_off),
            u8::from(qie_off),
            u8::from(registers_restored),
            u8::from(clean),
            u8::from(side_restored),
            u8::from(returned),
            u8::from(isolation_off),
        ));
        return false;
    }
    report(function, source, &unit, &evidence, iqa_latched)
}

fn refusal_ok(refusal: &Refusal, reason: u8, index: u16, source: u16) -> bool {
    refusal.refused
        && refusal.reason == reason
        && refusal.index == index
        && refusal.source_id == source
        && !refusal.overflow
}

fn report(
    function: PciAddress,
    source: u16,
    unit: &Unit<'_>,
    evidence: &Evidence,
    iqa_latched: bool,
) -> bool {
    let (a, b) = hits();
    let eois = EOIS.load(Ordering::Relaxed);
    let spurious = SPURIOUS.load(Ordering::Relaxed);
    let sid_ok = refusal_ok(&evidence.sid_mismatch, REASON_SOURCE_ID, HANDLE, source);
    let absent_ok = refusal_ok(
        &evidence.not_present,
        REASON_NOT_PRESENT,
        ABSENT_HANDLE,
        source,
    );
    let over_ok = refusal_ok(
        &evidence.index_over,
        REASON_INDEX_OVER,
        OVERFLOW_HANDLE,
        source,
    );
    let ok = evidence.per_raise_exact
        && evidence.remapped == RAISES
        && evidence.wrong_vector == 0
        && evidence.retargeted == RETARGET_RAISES
        && evidence.stale_after_retarget == 0
        && sid_ok
        && absent_ok
        && over_ok
        && evidence.recovered
        && a + b == DELIVERED
        && eois == a + b
        && spurious == 0
        && evidence.lowered
        && evidence.lapic_idle;
    if !ok {
        serial::write_fmt(format_args!(
            "WOLFOS_VTD_IR_ERROR reason=evidence per_raise_exact={} remapped={} wrong_vector={} retargeted={} stale_after_retarget={} sid_mismatch={}/{:#x}/{}/{:#06x} not_present={}/{:#x}/{}/{:#06x} index_over={}/{:#x}/{}/{:#06x} recovered={} a={} b={} eoi={} spurious={} lowered={} lapic_idle={}\n",
            u8::from(evidence.per_raise_exact),
            evidence.remapped,
            evidence.wrong_vector,
            evidence.retargeted,
            evidence.stale_after_retarget,
            u8::from(evidence.sid_mismatch.refused),
            evidence.sid_mismatch.reason,
            evidence.sid_mismatch.index,
            evidence.sid_mismatch.source_id,
            u8::from(evidence.not_present.refused),
            evidence.not_present.reason,
            evidence.not_present.index,
            evidence.not_present.source_id,
            u8::from(evidence.index_over.refused),
            evidence.index_over.reason,
            evidence.index_over.index,
            evidence.index_over.source_id,
            u8::from(evidence.recovered),
            a,
            b,
            eois,
            spurious,
            u8::from(evidence.lowered),
            u8::from(evidence.lapic_idle),
        ));
        return false;
    }
    serial::write_fmt(format_args!(
        "WOLFOS_VTD_IR_OK bdf={:02x}:{:02x}.{} sid={:#06x} vector_a={:#x} vector_b={:#x} handle={} remapped={} per_raise_exact=1 wrong_vector=0 retargeted={} stale_after_retarget=0 sid_mismatch_refused=1 sid_mismatch_reason={:#x} sid_mismatch_index={} not_present_refused=1 not_present_reason={:#x} not_present_index={} index_over_refused=1 index_over_reason={:#x} index_over_index={} fault_sid_matches=1 recovered=1 delivered={} eoi={} spurious=0 invalidations={} waits={} queue_errors=0 ire=0 qie=0 lapic_idle=1 registers_restored=1 iqa_latched={} restored=1 frames_returned=1\n",
        function.bus,
        function.device,
        function.function,
        source,
        VECTOR_A,
        VECTOR_B,
        HANDLE,
        evidence.remapped,
        evidence.retargeted,
        REASON_SOURCE_ID,
        HANDLE,
        REASON_NOT_PRESENT,
        ABSENT_HANDLE,
        REASON_INDEX_OVER,
        OVERFLOW_HANDLE,
        a + b,
        eois,
        unit.invalidations,
        unit.waits,
        u8::from(iqa_latched),
    ));
    let [before, live, after] = unit
        .isolation
        .map(|evidence| evidence.unwrap_or(DmaIsolationEvidence::denies_all()));
    serial::write_fmt(format_args!(
        "WOLFOS_VTD_IR_ISOLATION bdf={:02x}:{:02x}.{} before={} live={} live_permits={} live_missing={} after={} after_permits={}\n",
        function.bus,
        function.device,
        function.function,
        probe::text(&probe::digits(before)),
        probe::text(&probe::digits(live)),
        u8::from(live.permits_dma()),
        live.first_missing().unwrap_or("none"),
        probe::text(&probe::digits(after)),
        u8::from(after.permits_dma()),
    ));
    true
}
