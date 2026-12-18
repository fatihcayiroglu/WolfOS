//! QEMU proof that WolfOS's native NVMe driver core completes I/O through
//! MSI-X on an application processor, and that the I/O completion vector
//! can be moved to another CPU while masked without losing a completion.
//!
//! The BSP keeps IF=0 and submits; it never takes an NVMe interrupt. Every
//! AP enables its local APIC (done by `ap_ipi_smoke::secondary_wait`), sets
//! IF=1 and spins. MSI-X entry 0 (the admin completion queue, vector 0) is
//! aimed at the first AP on `ADMIN_VECTOR`; its handler only counts and
//! acknowledges, the BSP still polls the admin queue. Entry 1 (I/O
//! completion queue 1, created with interrupts enabled on MSI-X vector 1)
//! is aimed at a second AP on `IO_VECTOR`. That handler is the I/O
//! completion path: it reads new entries by phase tag, publishes each
//! command's status for the BSP, advances the completion head and writes
//! the head doorbell. The BSP's I/O queue never polls the completion ring.
//!
//! Phases:
//! - affinity: reads of the first and last pages, a write, a flush and a
//!   read back, and a four-command batch behind one doorbell write, all
//!   completed by the I/O home AP;
//! - migration: entry 1 is masked and one read submitted. The read's
//!   completion must leave the entry's pending bit set and reach no CPU.
//!   The entry is then re-aimed at a third CPU (another AP when there are
//!   three, otherwise the admin AP) while masked and unmasked: the pending
//!   message must reach only the new CPU, which completes the read, and
//!   the pending bit must clear;
//! - ring: enough further reads, completed on the new CPU, to wrap the
//!   16-entry completion ring at least twice in the handler;
//! - teardown: the queues are deleted, the controller shut down and
//!   disabled, both entries masked and restored, MSI-X control and COMMAND
//!   restored (with bus mastering off), and every frame returned.
//!
//! Every message is acknowledged with one EOI on the CPU that took it, and
//! afterwards neither vector is in service or requested on any AP. The
//! admin AP must see exactly one message per admin command.
//!
//! The APs reach the doorbell page through a slot the BSP mapped before it
//! started I/O; after `IO_LIVE` is cleared and the drain lock is taken no AP
//! touches it again, so the BSP unmaps it without a shootdown and this
//! flavor ends the boot. This is a proof flavor: DMA goes to kernel frames
//! without an IOMMU domain and `driver_security::native_binding_available`
//! stays false.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering, fence};
use limine::{memmap::Entry, mp::MpInfo};
use x86_64::structures::idt::InterruptStackFrame;

use crate::ioapic_probe::{map_device_page, unmap_device_page};
use crate::msi_layout::{
    MSIX_ENTRY_ADDRESS_HIGH, MSIX_ENTRY_ADDRESS_LOW, MSIX_ENTRY_DATA, MSIX_ENTRY_VECTOR_CONTROL,
    MSIX_VECTOR_MASKED, MsixCapability, find_msi, find_msix, memory_bar, msix_entry_field,
    msix_pba_window_any_bar, msix_pending_bit, msix_table_window_any_bar, xapic_message,
};
use crate::nvme_driver_smoke::{
    self as core_driver, COMMAND_BUS_MASTER, COMMAND_INTX_DISABLE, COMMAND_MEMORY, Controller,
    DATA_A, DATA_B, DATA_C, DOORBELL_SLOT, FATAL_CHECK_EVERY, Frames, IO_ENTRIES, IO_QID, IOCQ,
    IOSQ, MARK, NSID, NVME_CLASS, PCI_COMMAND, Queue, REGISTER_SLOT, Regs, WAIT_SPINS,
};
use crate::nvme_layout::{self as layout, Command, Completion, PAGE_BYTES};
use crate::pci::{self, PciAddress, config_read_u16, config_read_u32, config_snapshot};
use crate::qemu_pci_write::config_write_u16;
use crate::{ap_ipi_smoke, lapic_irq_layout, pmm, serial, smp::MAX_BOOT_CPUS};

/// Both in priority class 5 and distinct from the AP IPI (0xe1), AP timer
/// (0xe2) and spurious (0xff) vectors and both 8259 ranges.
pub const ADMIN_VECTOR: u8 = 0x55;
pub const IO_VECTOR: u8 = 0x56;
const ADMIN_ENTRY: usize = 0;
const IO_ENTRY: usize = 1;
const ENTRIES: u16 = 2;
/// The NVMe register and doorbell pages use the driver core's slots.
const TABLE_SLOT: u64 = REGISTER_SLOT + 2 * PAGE_BYTES as u64;
const PBA_SLOT: u64 = REGISTER_SLOT + 3 * PAGE_BYTES as u64;
const BATCH: usize = 4;
const AFFINITY_READS: usize = 6;
const MIGRATED_READS: usize = 4;
/// Reads that, with everything before them, wrap the ring at least twice
/// after the migration.
const RING_READS: usize = 2 * IO_ENTRIES as usize + 3;
const RESULT_SLOTS: usize = 64;
const RESULT_DONE: u64 = 1 << 63;
const TPR_OFFSET: usize = 0x80;
const ISR_BASE: usize = 0x100;
const IRR_BASE: usize = 0x200;
const NO_TARGET: usize = usize::MAX;

static ADMIN_EXPECT: AtomicUsize = AtomicUsize::new(NO_TARGET);
static IO_EXPECT: AtomicUsize = AtomicUsize::new(NO_TARGET);
static ADMIN_HITS: [AtomicU64; MAX_BOOT_CPUS] = [const { AtomicU64::new(0) }; MAX_BOOT_CPUS];
static IO_HITS: [AtomicU64; MAX_BOOT_CPUS] = [const { AtomicU64::new(0) }; MAX_BOOT_CPUS];
static IO_DRAINED: [AtomicU64; MAX_BOOT_CPUS] = [const { AtomicU64::new(0) }; MAX_BOOT_CPUS];
static EOIS: AtomicU64 = AtomicU64::new(0);
static WRONG_CPU: AtomicU64 = AtomicU64::new(0);
static UNKNOWN_CPU: AtomicU64 = AtomicU64::new(0);
/// I/O messages that found no new completion (QEMU may notify again for
/// entries a running handler already took).
static EMPTY_IO: AtomicU64 = AtomicU64::new(0);
/// I/O messages while no I/O queue was live.
static STRAY_IO: AtomicU64 = AtomicU64::new(0);
/// Two CPUs in the drain at once: must never happen.
static CONTENDED: AtomicU64 = AtomicU64::new(0);
/// Completions naming another queue or an out-of-range submission head.
static FOREIGN: AtomicU64 = AtomicU64::new(0);
static DRAINING: AtomicBool = AtomicBool::new(false);
static IO_LIVE: AtomicBool = AtomicBool::new(false);
/// The I/O completion ring as the AP handler sees it.
static CQ_BASE: AtomicU64 = AtomicU64::new(0);
static CQ_HEAD: AtomicU32 = AtomicU32::new(0);
static CQ_PHASE: AtomicBool = AtomicBool::new(true);
static CQ_WRAPS: AtomicU32 = AtomicU32::new(0);
static STRIDE: AtomicUsize = AtomicUsize::new(0);
/// Per command identifier modulo `RESULT_SLOTS`: DONE | cid << 32 |
/// status << 16 | submission head.
static RESULTS: [AtomicU64; RESULT_SLOTS] = [const { AtomicU64::new(0) }; RESULT_SLOTS];
static STOP: AtomicBool = AtomicBool::new(false);
static READY: [AtomicBool; MAX_BOOT_CPUS] = [const { AtomicBool::new(false) }; MAX_BOOT_CPUS];
static DONE: [AtomicBool; MAX_BOOT_CPUS] = [const { AtomicBool::new(false) }; MAX_BOOT_CPUS];
static FAILED: [AtomicBool; MAX_BOOT_CPUS] = [const { AtomicBool::new(false) }; MAX_BOOT_CPUS];
static IDLE: [AtomicBool; MAX_BOOT_CPUS] = [const { AtomicBool::new(false) }; MAX_BOOT_CPUS];

fn local_vector_idle(vector: u8) -> bool {
    let bank = 0x10 * usize::from(vector / 32);
    let bit = 1u32 << (vector % 32);
    // SAFETY: the shared UC xAPIC alias was mapped by `ap_ipi_smoke` before
    // any AP started; each CPU reads only its own local APIC through it.
    unsafe {
        ap_ipi_smoke::read(ISR_BASE + bank) & bit == 0
            && ap_ipi_smoke::read(IRR_BASE + bank) & bit == 0
    }
}

fn local_tpr_blocks(vector: u8) -> bool {
    // SAFETY: as for `local_vector_idle`.
    let tpr = unsafe { ap_ipi_smoke::read(TPR_OFFSET) };
    tpr & 0xf0 >= u32::from(vector & 0xf0)
}

/// Count one message on the calling AP; its slot, if it has one.
fn arrive(expect: &AtomicUsize, hits: &[AtomicU64; MAX_BOOT_CPUS]) -> Option<usize> {
    match ap_ipi_smoke::ap_slot(ap_ipi_smoke::local_id()) {
        Some(index) if index < MAX_BOOT_CPUS => {
            if expect.load(Ordering::Acquire) != index {
                WRONG_CPU.fetch_add(1, Ordering::Relaxed);
            }
            hits[index].fetch_add(1, Ordering::Release);
            Some(index)
        }
        _ => {
            UNKNOWN_CPU.fetch_add(1, Ordering::Relaxed);
            None
        }
    }
}

fn eoi() {
    let (offset, value) = lapic_irq_layout::eoi_write();
    // SAFETY: a fixed MSI-X message made this vector in service on the
    // receiving CPU; exactly one local EOI precedes the IRETQ.
    unsafe { ap_ipi_smoke::write(offset, value) };
    EOIS.fetch_add(1, Ordering::Release);
}

/// Take every new I/O completion, publish it and write the head doorbell.
/// Caller holds `DRAINING` and saw `IO_LIVE`.
fn drain() -> u64 {
    let base = CQ_BASE.load(Ordering::Acquire);
    let regs = Regs {
        stride: STRIDE.load(Ordering::Acquire),
    };
    let mut head = CQ_HEAD.load(Ordering::Relaxed) as u16;
    let mut phase = CQ_PHASE.load(Ordering::Relaxed);
    let mut drained = 0u64;
    // At most one ring's worth per message; a later message takes the rest.
    while drained < u64::from(IO_ENTRIES) {
        let entry = base + u64::from(head) * layout::CQ_ENTRY_BYTES as u64;
        // SAFETY: the entry lies in the completion frame, reached through the
        // HHDM and owned by this proof until the queue is deleted.
        let dw3 = unsafe { ((entry + 12) as *const u32).read_volatile() };
        if (dw3 & (1 << 16) != 0) != phase {
            break;
        }
        fence(Ordering::Acquire);
        let mut bytes = [0u8; layout::CQ_ENTRY_BYTES];
        for (index, chunk) in bytes.chunks_exact_mut(4).enumerate() {
            // SAFETY: as above.
            let dword = unsafe { ((entry + 4 * index as u64) as *const u32).read_volatile() };
            chunk.copy_from_slice(&dword.to_le_bytes());
        }
        let completion = Completion::parse(&bytes);
        if completion.sq_id != IO_QID || completion.sq_head >= IO_ENTRIES {
            FOREIGN.fetch_add(1, Ordering::Relaxed);
        } else {
            RESULTS[usize::from(completion.cid) % RESULT_SLOTS].store(
                RESULT_DONE
                    | (u64::from(completion.cid) << 32)
                    | (u64::from(completion.status) << 16)
                    | u64::from(completion.sq_head),
                Ordering::Release,
            );
        }
        drained += 1;
        head += 1;
        if head == IO_ENTRIES {
            head = 0;
            phase = !phase;
            CQ_WRAPS.fetch_add(1, Ordering::AcqRel);
        }
    }
    CQ_HEAD.store(u32::from(head), Ordering::Relaxed);
    CQ_PHASE.store(phase, Ordering::Relaxed);
    if drained > 0 {
        regs.ring_completion(IO_QID, head);
    }
    drained
}

pub extern "x86-interrupt" fn admin_irq(_frame: InterruptStackFrame) {
    arrive(&ADMIN_EXPECT, &ADMIN_HITS);
    eoi();
}

pub extern "x86-interrupt" fn io_irq(_frame: InterruptStackFrame) {
    let slot = arrive(&IO_EXPECT, &IO_HITS);
    if !IO_LIVE.load(Ordering::Acquire) {
        STRAY_IO.fetch_add(1, Ordering::Relaxed);
    } else if DRAINING
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        CONTENDED.fetch_add(1, Ordering::Relaxed);
    } else {
        if IO_LIVE.load(Ordering::Acquire) {
            let drained = drain();
            if drained == 0 {
                EMPTY_IO.fetch_add(1, Ordering::Relaxed);
            }
            if let Some(index) = slot {
                IO_DRAINED[index].fetch_add(drained, Ordering::Release);
            }
        } else {
            STRAY_IO.fetch_add(1, Ordering::Relaxed);
        }
        DRAINING.store(false, Ordering::Release);
    }
    eoi();
}

/// AP only, from `ap_ipi_smoke::secondary_wait` with IF=0, its timer masked
/// and its SVR software-enabled. Returns with IF=0.
pub fn secondary_run(index: usize) -> bool {
    if index >= MAX_BOOT_CPUS {
        return false;
    }
    if x86_64::instructions::interrupts::are_enabled()
        || ap_ipi_smoke::ap_slot(ap_ipi_smoke::local_id()) != Some(index)
        || local_tpr_blocks(ADMIN_VECTOR)
        || local_tpr_blocks(IO_VECTOR)
    {
        FAILED[index].store(true, Ordering::Release);
        DONE[index].store(true, Ordering::Release);
        return false;
    }
    x86_64::instructions::interrupts::enable();
    READY[index].store(true, Ordering::Release);
    // Spin rather than HLT: a STOP published between a check and HLT would
    // otherwise be lost.
    while !STOP.load(Ordering::Acquire) {
        core::hint::spin_loop();
    }
    x86_64::instructions::interrupts::disable();
    IDLE[index].store(
        local_vector_idle(ADMIN_VECTOR) && local_vector_idle(IO_VECTOR),
        Ordering::Release,
    );
    DONE[index].store(true, Ordering::Release);
    true
}

/// Name the phase about to start, so a run cut short by the host's timeout
/// still shows where it stopped. Informational only: pass criteria are the
/// final OK line and the absence of errors.
fn phase(name: &str) {
    serial::write_fmt(format_args!("WOLFOS_NVME_MSIX_PHASE name={}\n", name));
}

fn fail(reason: &str) -> bool {
    serial::write_fmt(format_args!("WOLFOS_NVME_MSIX_ERROR reason={}\n", reason));
    false
}

#[derive(Clone, Copy)]
struct Ap {
    index: usize,
    apic: u32,
}

fn ap_list(cpus: &[&MpInfo], bsp_id: u32) -> ([Ap; MAX_BOOT_CPUS], usize) {
    let mut aps = [Ap { index: 0, apic: 0 }; MAX_BOOT_CPUS];
    let mut count = 0;
    for (index, cpu) in cpus.iter().enumerate() {
        if cpu.lapic_id != bsp_id && count < MAX_BOOT_CPUS {
            aps[count] = Ap {
                index,
                apic: cpu.lapic_id,
            };
            count += 1;
        }
    }
    (aps, count)
}

fn wait_aps(aps: &[Ap]) -> Result<(), &'static str> {
    for _ in 0..WAIT_SPINS {
        if aps
            .iter()
            .any(|ap| FAILED[ap.index].load(Ordering::Acquire))
        {
            return Err("ap_refused_start");
        }
        if aps.iter().all(|ap| READY[ap.index].load(Ordering::Acquire)) {
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err("ap_not_ready")
}

fn stop_aps(aps: &[Ap]) -> bool {
    STOP.store(true, Ordering::Release);
    for _ in 0..WAIT_SPINS {
        if aps
            .iter()
            .all(|ap| DONE[ap.index].load(Ordering::Acquire) && ap_ipi_smoke::is_offline(ap.index))
        {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn total(counts: &[AtomicU64; MAX_BOOT_CPUS]) -> u64 {
    counts
        .iter()
        .map(|count| count.load(Ordering::Acquire))
        .sum()
}

fn messages() -> u64 {
    total(&ADMIN_HITS) + total(&IO_HITS)
}

/// Spins after which a teardown wait that is still not done prints once
/// what it has counted. Under TCG the full `WAIT_SPINS` bound takes longer
/// than the host's timeout, so without this a missing message or EOI shows
/// only as a timeout. The wait goes on to its full bound either way:
/// informational only, pass criteria unchanged.
const SLOW_WAIT_SPINS: u64 = WAIT_SPINS / 16;

/// One line with every count the teardown waits depend on, and the
/// admin and I/O messages each CPU took.
fn report_slow_wait(name: &str, expected: u64) {
    serial::write_fmt(format_args!(
        "WOLFOS_NVME_MSIX_SLOW_WAIT name={} expected={} admin_messages={} io_messages={} eois={} per_cpu=",
        name,
        expected,
        total(&ADMIN_HITS),
        total(&IO_HITS),
        EOIS.load(Ordering::Acquire),
    ));
    let mut any = false;
    for cpu in 0..MAX_BOOT_CPUS {
        let (admin, io) = (
            ADMIN_HITS[cpu].load(Ordering::Acquire),
            IO_HITS[cpu].load(Ordering::Acquire),
        );
        if admin != 0 || io != 0 {
            let comma = if any { "," } else { "" };
            serial::write_fmt(format_args!("{}{}:{}/{}", comma, cpu, admin, io));
            any = true;
        }
    }
    serial::write_fmt(format_args!("{}\n", if any { "" } else { "none" }));
}

/// After each admin completion, wait for that command's message. The
/// completions are polled, so without this the next command could raise a
/// second admin message while the first is still pending in the admin
/// AP's IRR; the local APIC then holds one interrupt for both (QEMU 8.2.2
/// `apic_set_irq` sets the IRR bit whether or not it is already set), and
/// the count of one message per command could never be met. Seen as a
/// host timeout after phase shut_down with 4 vCPUs, where an AP can wait
/// longest for host CPU time (runs 49646393658, 49747786085).
fn settle_admin(commands: u64) -> Result<(), &'static str> {
    if wait_admin_messages(commands) {
        Ok(())
    } else {
        Err("admin_message_missing")
    }
}

/// Wait until the admin vector has taken `expected` messages, or more
/// (an extra one is caught by the final evidence check).
fn wait_admin_messages(expected: u64) -> bool {
    for spin in 0..WAIT_SPINS {
        if total(&ADMIN_HITS) >= expected {
            return true;
        }
        if spin == SLOW_WAIT_SPINS {
            report_slow_wait("admin_messages", expected);
        }
        core::hint::spin_loop();
    }
    false
}

/// Wait until every message counted so far has been acknowledged.
fn wait_acknowledged() -> bool {
    for spin in 0..WAIT_SPINS {
        let messages = messages();
        if EOIS.load(Ordering::Acquire) == messages {
            return true;
        }
        if spin == SLOW_WAIT_SPINS {
            report_slow_wait("acknowledged", messages);
        }
        core::hint::spin_loop();
    }
    false
}

/// The function's MSI-X table and pending bits as mapped.
struct Device {
    function: PciAddress,
    cap: MsixCapability,
    table_base: u64,
    pba_base: u64,
}

const ENTRY_FIELDS: [u32; 4] = [
    MSIX_ENTRY_ADDRESS_LOW,
    MSIX_ENTRY_ADDRESS_HIGH,
    MSIX_ENTRY_DATA,
    MSIX_ENTRY_VECTOR_CONTROL,
];

impl Device {
    fn table_read(&self, entry: usize, field: u32) -> u32 {
        let address = self.table_base + u64::from(msix_entry_field(entry as u16, field));
        // SAFETY: `msix_table_window_any_bar` proved the first two entries
        // lie on the page mapped UC at TABLE_SLOT; entries take dword access.
        unsafe { (address as *const u32).read_volatile() }
    }
    fn table_write(&self, entry: usize, field: u32, value: u32) {
        let address = self.table_base + u64::from(msix_entry_field(entry as u16, field));
        // SAFETY: as for `table_read`.
        unsafe { (address as *mut u32).write_volatile(value) }
    }
    fn pending(&self, entry: usize) -> bool {
        let (offset, bit) = msix_pending_bit(entry as u16);
        // SAFETY: `msix_pba_window_any_bar` proved the pending dword lies on
        // the mapped page; PBA reads have no side effects.
        unsafe { ((self.pba_base + u64::from(offset)) as *const u32).read_volatile() & bit != 0 }
    }
    fn mask(&self, entry: usize, masked: bool) -> bool {
        let value = if masked { MSIX_VECTOR_MASKED } else { 0 };
        self.table_write(entry, MSIX_ENTRY_VECTOR_CONTROL, value);
        self.table_read(entry, MSIX_ENTRY_VECTOR_CONTROL) & MSIX_VECTOR_MASKED == value
    }
    /// Aim a masked entry at `apic` on `vector`; read back.
    fn aim(&self, entry: usize, vector: u8, apic: u32) -> bool {
        let Ok((low, high, data)) = xapic_message(vector, apic) else {
            return false;
        };
        self.table_write(entry, MSIX_ENTRY_ADDRESS_LOW, low);
        self.table_write(entry, MSIX_ENTRY_ADDRESS_HIGH, high);
        self.table_write(entry, MSIX_ENTRY_DATA, u32::from(data));
        self.table_read(entry, MSIX_ENTRY_ADDRESS_LOW) == low
            && self.table_read(entry, MSIX_ENTRY_ADDRESS_HIGH) == high
            && self.table_read(entry, MSIX_ENTRY_DATA) == u32::from(data)
    }
    fn control(&self) -> u16 {
        config_read_u16(self.function, self.cap.control_offset())
    }
    fn set_control(&self, value: u16) -> bool {
        config_write_u16(self.function, self.cap.control_offset(), value);
        self.control() == value
    }
    fn save_entries(&self) -> [[u32; 4]; ENTRIES as usize] {
        core::array::from_fn(|entry| {
            core::array::from_fn(|field| self.table_read(entry, ENTRY_FIELDS[field]))
        })
    }
    /// Put the saved entries back, each masked while its message changes.
    fn restore_entries(&self, saved: &[[u32; 4]; ENTRIES as usize]) -> bool {
        let mut restored = true;
        for (entry, fields) in saved.iter().enumerate() {
            restored &= self.mask(entry, true);
            for (field, value) in ENTRY_FIELDS.iter().zip(fields).take(3) {
                self.table_write(entry, *field, *value);
                restored &= self.table_read(entry, *field) == *value;
            }
            self.table_write(entry, MSIX_ENTRY_VECTOR_CONTROL, fields[3]);
            restored &= self.table_read(entry, MSIX_ENTRY_VECTOR_CONTROL) == fields[3];
        }
        restored
    }
}

/// Where the proof aimed the two entries.
#[derive(Clone, Copy)]
struct Homes {
    admin: Ap,
    io: Ap,
    moved: Ap,
}

/// The I/O submission side; completions come back through `RESULTS`.
struct IoQueue {
    queue: Queue,
    regs: Regs,
    completed: u64,
}

impl IoQueue {
    fn submit(&mut self, build: impl FnOnce(u16) -> Command) -> Result<u16, &'static str> {
        let cid = self.queue.cid();
        RESULTS[usize::from(cid) % RESULT_SLOTS].store(0, Ordering::Release);
        let tail = self.queue.push(build(cid))?;
        self.regs.ring_submission(IO_QID, tail);
        Ok(cid)
    }

    /// Wait for the AP handler to publish `cid`'s completion; its status.
    fn wait(&mut self, cid: u16) -> Result<u16, &'static str> {
        let slot = &RESULTS[usize::from(cid) % RESULT_SLOTS];
        for spin in 0..WAIT_SPINS {
            let value = slot.load(Ordering::Acquire);
            if value & RESULT_DONE != 0 {
                if (value >> 32) as u16 != cid {
                    return Err("completion_for_other_command");
                }
                // The handler only publishes heads inside the ring.
                self.queue.pair.sq_head = value as u16;
                self.completed += 1;
                return Ok((value >> 16) as u16);
            }
            if spin % FATAL_CHECK_EVERY == 0 && layout::fatal(Regs::csts()) {
                return Err("controller_fatal_status");
            }
            core::hint::spin_loop();
        }
        Err("interrupt_completion_timeout")
    }

    fn require(
        &mut self,
        what: &'static str,
        build: impl FnOnce(u16) -> Command,
    ) -> Result<(), &'static str> {
        let cid = self.submit(build)?;
        if self.wait(cid)? == 0 {
            Ok(())
        } else {
            Err(what)
        }
    }

    fn read_and_check(
        &mut self,
        frames: &Frames,
        role: usize,
        lba: u64,
        blocks: u32,
        tag: &[u8; 16],
        what: &'static str,
    ) -> Result<(), &'static str> {
        frames.page(role).fill(MARK);
        self.require(what, |cid| {
            layout::transfer(layout::NVM_READ, cid, NSID, frames.dma[role], lba, blocks)
        })?;
        core_driver::check_pattern(frames, role, lba, tag, what)
    }
}

struct Evidence {
    admin_commands: u64,
    io_completed: u64,
    io_before_move: u64,
    pending_seen: bool,
    tail_lba: u64,
    write_lba: u64,
}

fn io_hits(ap: Ap) -> u64 {
    IO_HITS[ap.index].load(Ordering::Acquire)
}

fn run(
    device: &Device,
    frames: &Frames,
    homes: Homes,
    controller_was_enabled: &mut bool,
) -> Result<Evidence, &'static str> {
    phase("enable");
    // MSI-X on with the function masked while both entries are aimed, then
    // the function and both entries unmasked before the controller starts.
    if !device.set_control(device.cap.enabled_function_masked()) {
        return Err("msix_enable_readback");
    }
    ADMIN_EXPECT.store(homes.admin.index, Ordering::Release);
    IO_EXPECT.store(homes.io.index, Ordering::Release);
    if !(device.mask(ADMIN_ENTRY, true)
        && device.mask(IO_ENTRY, true)
        && device.aim(ADMIN_ENTRY, ADMIN_VECTOR, homes.admin.apic)
        && device.aim(IO_ENTRY, IO_VECTOR, homes.io.apic))
    {
        return Err("msix_entry_readback");
    }
    if !(device.set_control(device.cap.enabled_unmasked())
        && device.mask(ADMIN_ENTRY, false)
        && device.mask(IO_ENTRY, false))
    {
        return Err("msix_unmask_readback");
    }

    phase("bring_up");
    let Controller {
        regs,
        mut admin,
        namespace,
        blocks,
        ..
    } = core_driver::bring_up(frames, controller_was_enabled, false, Some(settle_admin))?;

    // The handler's view of the I/O completion ring, before it exists.
    CQ_BASE.store(frames.hhdm + frames.phys[IOCQ], Ordering::Release);
    CQ_HEAD.store(0, Ordering::Release);
    CQ_PHASE.store(true, Ordering::Release);
    STRIDE.store(regs.stride, Ordering::Release);
    let (iocq, iosq) = (frames.dma[IOCQ], frames.dma[IOSQ]);
    admin.require(regs, "create_io_cq_failed", |cid| {
        layout::create_io_cq(
            cid,
            IO_QID,
            u32::from(IO_ENTRIES),
            iocq,
            true,
            IO_ENTRY as u16,
        )
    })?;
    admin.require(regs, "create_io_sq_failed", |cid| {
        layout::create_io_sq(cid, IO_QID, u32::from(IO_ENTRIES), iosq, IO_QID)
    })?;
    IO_LIVE.store(true, Ordering::Release);
    let mut io = IoQueue {
        queue: Queue::new(IO_QID, frames, IOSQ, IOCQ, IO_ENTRIES),
        regs,
        completed: 0,
    };

    phase("affinity");
    // Affinity: everything completes on the I/O home AP.
    let per_page = u64::from(blocks);
    let tail_lba = namespace.size_blocks - per_page;
    let write_lba = per_page;
    for _ in 0..AFFINITY_READS / 2 {
        io.read_and_check(
            frames,
            DATA_A,
            0,
            blocks,
            layout::TAG_FIRST,
            "first_page_mismatch",
        )?;
        io.read_and_check(
            frames,
            DATA_B,
            tail_lba,
            blocks,
            layout::TAG_LAST,
            "last_page_mismatch",
        )?;
    }
    layout::pattern(layout::TAG_WRITE, write_lba, frames.page(DATA_C));
    io.require("write_failed", |cid| {
        layout::transfer(
            layout::NVM_WRITE,
            cid,
            NSID,
            frames.dma[DATA_C],
            write_lba,
            blocks,
        )
    })?;
    io.require("flush_failed", |cid| layout::flush(cid, NSID))?;
    io.read_and_check(
        frames,
        DATA_A,
        write_lba,
        blocks,
        layout::TAG_WRITE,
        "write_readback_mismatch",
    )?;

    phase("batch");
    // Four commands behind one doorbell write.
    for role in [DATA_A, DATA_B, DATA_C] {
        frames.page(role).fill(MARK);
    }
    let mut cids = [0u16; BATCH];
    let mut tail = 0;
    for (index, cid_out) in cids.iter_mut().enumerate() {
        let cid = io.queue.cid();
        RESULTS[usize::from(cid) % RESULT_SLOTS].store(0, Ordering::Release);
        let command = match index {
            0 => layout::transfer(layout::NVM_READ, cid, NSID, frames.dma[DATA_A], 0, blocks),
            1 => layout::transfer(
                layout::NVM_READ,
                cid,
                NSID,
                frames.dma[DATA_B],
                tail_lba,
                blocks,
            ),
            2 => layout::flush(cid, NSID),
            _ => layout::transfer(
                layout::NVM_READ,
                cid,
                NSID,
                frames.dma[DATA_C],
                write_lba,
                blocks,
            ),
        };
        tail = io.queue.push(command)?;
        *cid_out = cid;
    }
    io.regs.ring_submission(IO_QID, tail);
    for cid in cids {
        if io.wait(cid)? != 0 {
            return Err("batch_command_failed");
        }
    }
    core_driver::check_pattern(
        frames,
        DATA_A,
        0,
        layout::TAG_FIRST,
        "batch_first_page_mismatch",
    )?;
    core_driver::check_pattern(
        frames,
        DATA_B,
        tail_lba,
        layout::TAG_LAST,
        "batch_last_page_mismatch",
    )?;
    core_driver::check_pattern(
        frames,
        DATA_C,
        write_lba,
        layout::TAG_WRITE,
        "batch_written_page_mismatch",
    )?;
    if !wait_acknowledged() {
        return Err("affinity_eoi_missing");
    }
    let io_before_move = io.completed;
    if io_hits(homes.io) == 0 || IO_DRAINED[homes.io.index].load(Ordering::Acquire) != io.completed
    {
        return Err("affinity_completions_not_on_home");
    }

    phase("migration");
    // Migration: a completion while masked stays pending and reaches no CPU.
    if !device.mask(IO_ENTRY, true) {
        return Err("io_mask_readback");
    }
    let hits_before = total(&IO_HITS);
    frames.page(DATA_A).fill(MARK);
    let cid = io.submit(|cid| {
        layout::transfer(layout::NVM_READ, cid, NSID, frames.dma[DATA_A], 0, blocks)
    })?;
    let mut pending_seen = false;
    for spin in 0..WAIT_SPINS {
        if device.pending(IO_ENTRY) {
            pending_seen = true;
            break;
        }
        if spin % FATAL_CHECK_EVERY == 0 && layout::fatal(Regs::csts()) {
            return Err("controller_fatal_status");
        }
        core::hint::spin_loop();
    }
    if !pending_seen {
        return Err("masked_completion_not_pending");
    }
    if total(&IO_HITS) != hits_before
        || RESULTS[usize::from(cid) % RESULT_SLOTS].load(Ordering::Acquire) != 0
    {
        return Err("masked_entry_delivered");
    }
    IO_EXPECT.store(homes.moved.index, Ordering::Release);
    if !device.aim(IO_ENTRY, IO_VECTOR, homes.moved.apic) {
        return Err("io_retarget_readback");
    }
    let old_hits = io_hits(homes.io);
    let moved_hits = io_hits(homes.moved);
    if !device.mask(IO_ENTRY, false) {
        return Err("io_unmask_readback");
    }
    if io.wait(cid)? != 0 {
        return Err("migrated_read_failed");
    }
    core_driver::check_pattern(
        frames,
        DATA_A,
        0,
        layout::TAG_FIRST,
        "migrated_page_mismatch",
    )?;
    if !wait_acknowledged() {
        return Err("migration_eoi_missing");
    }
    if io_hits(homes.moved) != moved_hits + 1 || io_hits(homes.io) != old_hits {
        return Err("migration_message_count");
    }
    if device.pending(IO_ENTRY) {
        return Err("pending_bit_not_cleared");
    }
    for _ in 0..MIGRATED_READS + RING_READS {
        io.read_and_check(
            frames,
            DATA_B,
            tail_lba,
            blocks,
            layout::TAG_LAST,
            "ring_read_mismatch",
        )?;
    }
    if !wait_acknowledged() {
        return Err("ring_eoi_missing");
    }
    if io_hits(homes.io) != old_hits {
        return Err("stale_message_after_migration");
    }
    let moved_drained = IO_DRAINED[homes.moved.index].load(Ordering::Acquire);
    let home_drained = IO_DRAINED[homes.io.index].load(Ordering::Acquire);
    if home_drained != io_before_move || moved_drained != io.completed - io_before_move {
        return Err("completions_on_wrong_cpu");
    }
    // Fewer than 16 completions precede the move, so every wrap so far
    // happened in the moved CPU's handler.
    if CQ_WRAPS.load(Ordering::Acquire) < 2 {
        return Err("io_ring_did_not_wrap");
    }

    phase("out_of_range");
    // Past the end: refused through the interrupt path, no data moved.
    frames.page(DATA_C).fill(MARK);
    let refused = io.submit(|cid| {
        layout::transfer(
            layout::NVM_READ,
            cid,
            NSID,
            frames.dma[DATA_C],
            namespace.size_blocks,
            blocks,
        )
    })?;
    if io.wait(refused)? != layout::STATUS_LBA_OUT_OF_RANGE {
        return Err("out_of_range_not_refused");
    }
    if frames.page(DATA_C).iter().any(|byte| *byte != MARK) {
        return Err("out_of_range_transferred_data");
    }

    phase("shut_down");
    core_driver::delete_io_and_shut_down(&mut admin, regs)?;
    // Each admin command already waited for its own message
    // (`settle_admin`); check the total once more before counting
    // acknowledgements, since `wait_acknowledged` alone only covers
    // messages already taken.
    // Each wait below is bounded by spins, not time; under TCG with four
    // vCPUs a bound can outlast the host's QEMU timeout. Naming each wait
    // lets a run cut short by the host show which one it was in.
    phase("admin_messages");
    if !wait_admin_messages(admin.commands) {
        return Err("teardown_admin_message_missing");
    }
    phase("acknowledged");
    if !wait_acknowledged() {
        return Err("teardown_eoi_missing");
    }
    Ok(Evidence {
        admin_commands: admin.commands,
        io_completed: io.completed,
        io_before_move,
        pending_seen,
        tail_lba,
        write_lba,
    })
}

/// Stop the handler from touching the ring or the doorbell page again.
fn close_io_path() -> bool {
    IO_LIVE.store(false, Ordering::Release);
    for _ in 0..WAIT_SPINS {
        if DRAINING
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            // Held for good: later messages find IO_LIVE clear.
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

struct Outcome {
    function: PciAddress,
    cap: MsixCapability,
    evidence: Evidence,
    controller_was_enabled: bool,
}

/// Find, map and run; always disable the controller, mask and restore
/// MSI-X, close the handler's path, return frames and unmap.
fn map_and_run(hhdm: u64, entries: &[&Entry], homes: Homes) -> Option<Outcome> {
    let Some(function) = pci::qemu_single_class_on_bus0(NVME_CLASS) else {
        fail("no_single_nvme_function");
        return None;
    };
    let config = config_snapshot(function);
    let cap = match find_msix(&config) {
        Ok(cap) => cap,
        Err(error) => {
            fail(error.reason());
            return None;
        }
    };
    if cap.enabled() {
        fail("msix_already_enabled");
        return None;
    }
    if find_msi(&config).is_ok_and(|msi| msi.enabled()) {
        fail("msi_already_enabled");
        return None;
    }
    let windows = memory_bar(&config, 0).and_then(|bar| {
        Ok((
            bar,
            msix_table_window_any_bar(&config, cap, ENTRIES)?,
            msix_pba_window_any_bar(&config, cap, ENTRIES)?,
        ))
    });
    let (bar, table, pba) = match windows {
        Ok(windows) => windows,
        Err(error) => {
            fail(error.reason());
            return None;
        }
    };
    if bar % PAGE_BYTES as u64 != 0 {
        fail("bar0_not_page_aligned");
        return None;
    }
    // The MSI-X structures must not share the register or doorbell pages.
    if [table.page, pba.page]
        .iter()
        .any(|page| *page == bar || *page == bar + PAGE_BYTES as u64)
    {
        fail("msix_overlaps_registers");
        return None;
    }
    let original_command = u16::from_le_bytes([config[4], config[5]]);
    // SAFETY: only the BSP changes the page tables, and no other mapper is
    // live. The APs use the doorbell slot only after the BSP mapped it and
    // stop before `IO_LIVE` is cleared; the BSP unmaps it only after that
    // (see the module doc).
    let Some(mut mapper) = (unsafe { crate::paging::live_mapper(hhdm) }) else {
        fail("invalid_cr3_or_hhdm");
        return None;
    };
    let pba_own_page = pba.page != table.page;
    let pages = [
        (REGISTER_SLOT, bar),
        (DOORBELL_SLOT, bar + PAGE_BYTES as u64),
        (TABLE_SLOT, table.page),
        (PBA_SLOT, pba.page),
    ];
    let mut mapped = [false; 4];
    let mut map_error = None;
    for (slot, (va, pa)) in pages.iter().enumerate() {
        if slot == 3 && !pba_own_page {
            continue;
        }
        match map_device_page(&mut mapper, hhdm, entries, *va, *pa) {
            Ok(()) => mapped[slot] = true,
            Err(reason) => {
                map_error = Some(reason);
                break;
            }
        }
    }
    let frames_before = pmm::statistics().allocated_frames;
    let mut outcome = None;
    let mut cleanup = true;
    if let Some(reason) = map_error {
        fail(reason);
    } else if let Some(mut frames) = Frames::allocate(hhdm) {
        let device = Device {
            function,
            cap,
            table_base: TABLE_SLOT + u64::from(table.offset),
            pba_base: if pba_own_page { PBA_SLOT } else { TABLE_SLOT } + u64::from(pba.offset),
        };
        let saved_entries = device.save_entries();
        let saved_control = device.control();
        serial::write_fmt(format_args!(
            "WOLFOS_NVME_MSIX_BEGIN bdf={:02x}:{:02x}.{} cap={:#x} table_size={} table_bir={} pba_bir={} admin_cpu={} io_cpu={} moved_cpu={}\n",
            function.bus,
            function.device,
            function.function,
            cap.offset,
            cap.table_size(),
            cap.table_bir(),
            cap.pba_bir(),
            homes.admin.apic,
            homes.io.apic,
            homes.moved.apic,
        ));
        let command =
            (original_command | COMMAND_MEMORY | COMMAND_BUS_MASTER) | COMMAND_INTX_DISABLE;
        config_write_u16(function, PCI_COMMAND, command);
        let mut controller_was_enabled = false;
        let result = if config_read_u32(function, PCI_COMMAND) as u16 != command {
            Err("command_readback")
        } else {
            run(&device, &frames, homes, &mut controller_was_enabled)
        };
        // Name a failed phase now: each teardown step below may itself wait
        // out its full bound, and a host timeout must not swallow the cause.
        if let Err(reason) = result {
            fail(reason);
        }
        phase("teardown");
        // Disable the controller and its bus mastering before anything it
        // could write to is given back.
        let teardown = [
            (
                core_driver::quiesce(function, original_command),
                "teardown_quiesce",
            ),
            (device.restore_entries(&saved_entries), "teardown_entries"),
            (device.set_control(saved_control), "teardown_control"),
            (wait_acknowledged(), "teardown_unacknowledged"),
            (close_io_path(), "teardown_io_path"),
        ];
        for (done, reason) in teardown {
            if !done {
                cleanup = false;
                fail(reason);
            }
        }
        cleanup &= frames.release();
        if pmm::statistics().allocated_frames != frames_before {
            cleanup = false;
            fail("frames_not_returned");
        }
        match result {
            Ok(evidence) => {
                outcome = Some(Outcome {
                    function,
                    cap,
                    evidence,
                    controller_was_enabled,
                })
            }
            // Already reported before teardown.
            Err(_) => {}
        }
    } else {
        fail("frame_allocation_failed");
    }
    for (slot, (va, pa)) in pages.iter().enumerate() {
        if mapped[slot] {
            cleanup &= unmap_device_page(&mut mapper, *va, *pa);
        }
    }
    if !cleanup {
        fail("cleanup_failed");
        return None;
    }
    outcome
}

/// BSP only, IF=0, right after `smp::boot_aps` returned. Needs two APs.
pub fn verify_bsp(bsp_id: u32, hhdm: u64, entries: &[&Entry], cpus: &[&MpInfo]) -> bool {
    if cpus.len() > MAX_BOOT_CPUS {
        return fail("cpu_set_unsupported");
    }
    let (ap_array, ap_count) = ap_list(cpus, bsp_id);
    let aps = &ap_array[..ap_count];
    if x86_64::instructions::interrupts::are_enabled() {
        let _ = stop_aps(aps);
        return fail("bsp_if_enabled");
    }
    if cpus.iter().filter(|cpu| cpu.lapic_id == bsp_id).count() != 1
        || cpus.iter().any(|cpu| cpu.lapic_id > 0xfe)
    {
        let _ = stop_aps(aps);
        return fail("cpu_set_unsupported");
    }
    if ap_count < 2 {
        let _ = stop_aps(aps);
        return fail("needs_two_aps");
    }
    if let Err(reason) = wait_aps(aps) {
        let _ = stop_aps(aps);
        return fail(reason);
    }
    if ap_ipi_smoke::local_id() != bsp_id {
        let _ = stop_aps(aps);
        return fail("bsp_identity_mismatch");
    }
    // With three APs the I/O vector moves to an AP of its own; with two it
    // moves to the admin AP.
    let homes = Homes {
        admin: aps[0],
        io: aps[1],
        moved: aps[2 % ap_count],
    };
    let outcome = map_and_run(hhdm, entries, homes);
    let stopped = stop_aps(aps);
    let Some(outcome) = outcome else {
        return false;
    };
    if !stopped {
        return fail("ap_not_parked");
    }
    let mut ap_idle = true;
    let mut ap_failed = false;
    for ap in aps {
        ap_idle &= IDLE[ap.index].load(Ordering::Acquire);
        ap_failed |= FAILED[ap.index].load(Ordering::Acquire);
    }
    let unexpected_ipi = ap_ipi_smoke::ipi_count();
    let spurious = ap_ipi_smoke::spurious_count();
    let admin_messages = total(&ADMIN_HITS);
    let admin_on_home = ADMIN_HITS[homes.admin.index].load(Ordering::Acquire);
    let io_messages = total(&IO_HITS);
    let counters = [
        WRONG_CPU.load(Ordering::Acquire),
        UNKNOWN_CPU.load(Ordering::Acquire),
        STRAY_IO.load(Ordering::Acquire),
        CONTENDED.load(Ordering::Acquire),
        FOREIGN.load(Ordering::Acquire),
    ];
    let evidence = &outcome.evidence;
    if !(ap_idle
        && !ap_failed
        && unexpected_ipi == 0
        && spurious == 0
        && counters == [0; 5]
        && admin_messages == evidence.admin_commands
        && admin_on_home == admin_messages
        && EOIS.load(Ordering::Acquire) == admin_messages + io_messages)
    {
        serial::write_fmt(format_args!(
            "WOLFOS_NVME_MSIX_ERROR reason=evidence ap_lapic_idle={} ap_failed={} unexpected_ipi={} spurious={} wrong_cpu={} unknown_cpu={} stray={} contended={} foreign={} admin_messages={} admin_on_home={} admin_commands={} eoi={} io_messages={}\n",
            u8::from(ap_idle),
            u8::from(ap_failed),
            unexpected_ipi,
            spurious,
            counters[0],
            counters[1],
            counters[2],
            counters[3],
            counters[4],
            admin_messages,
            admin_on_home,
            evidence.admin_commands,
            EOIS.load(Ordering::Acquire),
            io_messages,
        ));
        return false;
    }
    serial::write_fmt(format_args!(
        "WOLFOS_NVME_MSIX_OK bdf={:02x}:{:02x}.{} cap={:#x} cpus={} aps={} controller_was_enabled={} admin_cpu={} io_cpu={} moved_cpu={} admin_commands={} admin_messages={} io_completions={} io_before_move={} io_after_move={} io_messages={} empty_messages={} batch={} pending_seen={} migrated=1 stale_after_migrate=0 io_wraps={} tail_lba={} write_lba={} out_of_range=1 eoi={} wrong_cpu=0 unknown_cpu=0 stray=0 contended=0 foreign=0 spurious=0 unexpected_ipi=0 ap_lapic_idle=1 bsp_if=0 restored=1 bus_master_left=0 frames_returned=1 unmapped=1\n",
        outcome.function.bus,
        outcome.function.device,
        outcome.function.function,
        outcome.cap.offset,
        cpus.len(),
        ap_count,
        u8::from(outcome.controller_was_enabled),
        homes.admin.apic,
        homes.io.apic,
        homes.moved.apic,
        evidence.admin_commands,
        admin_messages,
        evidence.io_completed,
        evidence.io_before_move,
        evidence.io_completed - evidence.io_before_move,
        io_messages,
        EMPTY_IO.load(Ordering::Acquire),
        BATCH,
        u8::from(evidence.pending_seen),
        CQ_WRAPS.load(Ordering::Acquire),
        evidence.tail_lba,
        evidence.write_lba,
        EOIS.load(Ordering::Acquire),
    ));
    true
}
