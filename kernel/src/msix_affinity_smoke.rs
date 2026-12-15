//! QEMU-only proof that MSI-X steers each interrupt vector of one PCI
//! function to the CPU chosen for it (round-robin over the APs, so with
//! four or more APs every vector has a CPU of its own), that those CPUs
//! handle their vectors at the same time, and that a vector moved to
//! another CPU while masked loses nothing and reaches only the new CPU.
//!
//! This is NOT an MSI-X driver or allocator and not an e1000e driver. It
//! borrows QEMU's e1000e (8086:10d3) for one bounded experiment, because
//! that model raises its four queue interrupt causes from a plain write to
//! its Interrupt Cause Set register: no descriptor rings, no DMA and no
//! network traffic are involved. Every AP enables its own local APIC (done
//! by `ap_ipi_smoke::secondary_wait`), sets IF=1 and waits. The BSP keeps
//! IF=0 throughout, with its local APIC software-enabled so that a message
//! that reached it would be latched in its IRR.
//!
//! Setup: MSI-X enabled with the function mask held; entries 0..=3 written
//! masked with fixed, physical-destination messages to vectors 0x51..=0x54,
//! entry `e` aimed at AP `e % aps` (`msix_affinity_plan::home`); IVAR sends
//! RXQ0, RXQ1, TXQ0 and TXQ1 to entries 0..=3; only those four causes are
//! enabled in IMS; each entry's EITR is set to its slowest interval
//! (`msix_affinity_plan::EITR_SLOWEST`). Legacy INTx is disabled and MSI
//! stays off.
//!
//! Phases and the evidence each collects:
//! - affinity: each entry alone is unmasked and its cause raised
//!   `RAISES` times. Every raise must produce the same number of messages
//!   (one, or two on QEMU 8.2, whose EITR throttle timer re-sends each
//!   immediate message once; `msix_affinity_plan::consistent_per_raise`),
//!   all on that entry's home AP, which identifies itself by reading its
//!   own xAPIC ID in the handler;
//! - concurrency: all four entries are unmasked and all four causes raised
//!   by one register write, `ROUNDS` times. Each CPU's first handler of a
//!   round waits, bounded, until as many CPUs are inside a handler at once
//!   as there are distinct home APs, and every round must reach that
//!   number. Later handlers on a CPU that hosts two entries do not wait:
//!   the other CPUs may already have left theirs;
//! - migration: entry 0, masked, has its cause raised. Nothing may arrive
//!   and the entry's Pending Bit Array bit must be set. Its message is then
//!   rewritten to another AP while still masked and the entry unmasked:
//!   exactly one message must reach the new AP, none the old one, and the
//!   pending bit must clear;
//! - live migration: entry 0, unmasked, is raised and at once moved to
//!   the next AP while its message may still be on its way, `2 * aps`
//!   times so every AP is both source and target. Each move follows
//!   `irq_affinity`: the route names the new AP current and the old one
//!   draining, the entry is masked and re-aimed with read-back, the old AP
//!   confirms through its cleanup slot that the vector is neither
//!   requested nor in service at its local APIC, the route releases it,
//!   and the entry is unmasked. Every raise must deliver exactly as many
//!   messages as in the affinity phase, only on the old or the new AP, and
//!   no message may reach an AP after its release (`stray=0`);
//! - CI runs 3, 4 and 5 vCPUs: two APs sharing entries, three APs, and four
//!   APs with one entry each;
//! - with every entry masked again, nothing may arrive for a further
//!   settle period; every message is acknowledged with one EOI on the
//!   receiving CPU, and afterwards no proof vector is in service or
//!   requested on any CPU;
//! - totals: per entry and per CPU, the counts must equal exactly what the
//!   three phases imply.
//!
//! Afterwards any pending bit is drained with bus mastering off, and MSI-X
//! control, the four table entries, EITR, IVAR, IMS, the queue causes,
//! COMMAND, the BSP SVR and the PIC masks are put back and read back. The PIT, used only as a clock for settle periods (its IRQ0 reaches
//! no CPU: the PIC is fully masked and this flavor never touches the I/O
//! APIC), is left in mode 3 with divisor 65536 (`pit=mode3_65536`), as the
//! I/O APIC flavors document.

use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use limine::{memmap::Entry, mp::MpInfo};
use x86_64::VirtAddr;
use x86_64::registers::control::Cr3;
use x86_64::structures::idt::InterruptStackFrame;
use x86_64::structures::paging::{OffsetPageTable, PageTable};

use crate::ioapic_probe::{map_device_page, unmap_device_page};
use crate::legacy_pit as pit;
use crate::msi_layout::{
    MSIX_ENTRY_ADDRESS_HIGH, MSIX_ENTRY_ADDRESS_LOW, MSIX_ENTRY_DATA, MSIX_ENTRY_VECTOR_CONTROL,
    MSIX_VECTOR_MASKED, MsixCapability, PCI_COMMAND_INTX_DISABLE, find_msi, find_msix,
    memory_bar32, msix_entry_field, msix_pba_window, msix_pending_bit, msix_table_window,
    xapic_message,
};
use crate::irq_affinity::{self, Accept, Cleanup, Route};
use crate::msix_affinity_plan::{
    self as plan, ALL_CAUSES, CAUSES, EITR_SLOWEST, QUEUES, REG_ICR, REG_ICS, REG_IMC, REG_IMS,
    REG_IVAR,
};
use crate::pci::{self, PciAddress, config_read_u16, config_read_u32, config_snapshot};
use crate::qemu_pci_write::config_write_u16;
use crate::{ap_ipi_smoke, ipi_layout, lapic_irq_layout, serial, smp::MAX_BOOT_CPUS};

/// One vector per MSI-X entry. Outside both 8259 ranges (firmware
/// 0x08..=0x0f/0x70..=0x77, kernel remap 0x20..=0x2f) and distinct from the
/// AP IPI (0xe1), AP timer (0xe2) and spurious (0xff) vectors; all in
/// priority class 5, so a CPU takes one of them at a time.
pub const VECTORS: [u8; QUEUES] = [0x51, 0x52, 0x53, 0x54];
/// Dedicated slots for the register page, the table page and the PBA page;
/// distinct from the IOMMU, I/O APIC and EDU slots.
const REGS_SLOT: u64 = 0x0000_4000_0013_0000;
const TABLE_SLOT: u64 = 0x0000_4000_0014_0000;
const PBA_SLOT: u64 = 0x0000_4000_0015_0000;
const PAGE_BYTES: u64 = 4096;
const PCI_COMMAND: u8 = 0x04;
const COMMAND_MEMORY: u16 = 1 << 1;
const COMMAND_BUS_MASTER: u16 = 1 << 2;
/// The registers this proof touches (the last is entry 3's EITR) all lie
/// in BAR0's first page.
const REGS_SPAN: usize = plan::reg_eitr(QUEUES - 1) + 4;
const RAISES: usize = 4;
const ROUNDS: usize = 4;
/// PIT channel 0 as a 1 kHz clock. A settle period of 25 ms outlasts the
/// slowest EITR interval (`EITR_SLOWEST`, about 16.8 ms), so a throttled
/// re-send always lands inside the settle period of the raise it belongs to.
const CLOCK_HZ: u32 = 1000;
const CLOCK_DIVISOR: u16 = pit::divisor(CLOCK_HZ);
const SETTLE_PERIODS: u32 = 25;
/// How long to wait for an expected message before reporting it missing.
const ARRIVAL_PERIODS: u32 = 200;
const WAIT_SPINS: usize = 200_000_000;
/// Bound on how long a handler waits for the other CPUs to join it.
const HOLD_SPINS: u64 = 100_000_000;
const TPR_OFFSET: usize = 0x80;
const ISR_BASE: usize = 0x100;
const IRR_BASE: usize = 0x200;
const NO_TARGET: usize = usize::MAX;

static EXPECT: [AtomicUsize; QUEUES] = [const { AtomicUsize::new(NO_TARGET) }; QUEUES];
static HITS: [[AtomicU64; MAX_BOOT_CPUS]; QUEUES] =
    [const { [const { AtomicU64::new(0) }; MAX_BOOT_CPUS] }; QUEUES];
static EOIS: [AtomicU64; QUEUES] = [const { AtomicU64::new(0) }; QUEUES];
static WRONG_CPU: AtomicU64 = AtomicU64::new(0);
static UNKNOWN_CPU: AtomicU64 = AtomicU64::new(0);
static INSIDE: AtomicUsize = AtomicUsize::new(0);
static ROUND_MAX: AtomicUsize = AtomicUsize::new(0);
static HOLD: AtomicBool = AtomicBool::new(false);
static HOLD_TARGET: AtomicUsize = AtomicUsize::new(0);
/// Concurrency round in progress, from 1; 0 outside the concurrency phase.
static HOLD_ROUND: AtomicU64 = AtomicU64::new(0);
/// Last round in which each CPU's handler held. A CPU holds only in its
/// first handler of a round: when entries share an AP, its later handlers
/// in that round must not wait for CPUs that have already left theirs.
static HELD_ROUND: [AtomicU64; MAX_BOOT_CPUS] = [const { AtomicU64::new(0) }; MAX_BOOT_CPUS];
/// CPUs that have entered their first handler of the current round. A
/// holding handler waits on this count, which only grows within a round,
/// rather than on `INSIDE`: a CPU that arrives last does not hold, so it
/// can enter and leave before a holder samples `INSIDE` at the target.
static ROUND_ARRIVED: AtomicUsize = AtomicUsize::new(0);
static STOP: AtomicBool = AtomicBool::new(false);
static READY: [AtomicBool; MAX_BOOT_CPUS] = [const { AtomicBool::new(false) }; MAX_BOOT_CPUS];
static DONE: [AtomicBool; MAX_BOOT_CPUS] = [const { AtomicBool::new(false) }; MAX_BOOT_CPUS];
static FAILED: [AtomicBool; MAX_BOOT_CPUS] = [const { AtomicBool::new(false) }; MAX_BOOT_CPUS];
static IDLE: [AtomicBool; MAX_BOOT_CPUS] = [const { AtomicBool::new(false) }; MAX_BOOT_CPUS];
/// Live migration phase: entry 0's handler classifies each arrival
/// through `ROUTES[0]` instead of `EXPECT[0]`; in the balance phase every
/// entry does.
static LIVE: [AtomicBool; QUEUES] = [const { AtomicBool::new(false) }; QUEUES];
static ROUTES: [Route; QUEUES] = [const { Route::new() }; QUEUES];
static LIVE_DRAINING: AtomicU64 = AtomicU64::new(0);
static LIVE_STRAY: AtomicU64 = AtomicU64::new(0);
/// Each AP's cleanup slot, polled from its wait loop.
static CLEANUP: [Cleanup; MAX_BOOT_CPUS] = [const { Cleanup::new() }; MAX_BOOT_CPUS];
/// Live moves: 2 * aps, so every AP is both a source and a target.
const LIVE_ROUNDS_PER_AP: usize = 2;
/// Balance phase: raises per entry in each epoch, an uneven load that all
/// starts on one AP, and the most epochs allowed before it must settle.
const BALANCE_WEIGHTS: [usize; QUEUES] = [4, 3, 2, 1];
const BALANCE_EPOCHS: usize = 8;
/// Each entry's per-CPU message counts when the balance phase started and
/// ended. Kept in statics: with `MAX_BOOT_CPUS` = 256 one snapshot is
/// 8 KiB, and copies of it on the BSP's 64 KiB boot stack overflowed it.
static BALANCE_START: [[AtomicU64; MAX_BOOT_CPUS]; QUEUES] =
    [const { [const { AtomicU64::new(0) }; MAX_BOOT_CPUS] }; QUEUES];
static BALANCE_END: [[AtomicU64; MAX_BOOT_CPUS]; QUEUES] =
    [const { [const { AtomicU64::new(0) }; MAX_BOOT_CPUS] }; QUEUES];

/// Neither in service nor requested at the calling CPU's own local APIC.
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

fn local_vectors_idle() -> bool {
    VECTORS.iter().all(|vector| local_vector_idle(*vector))
}

fn local_tpr_blocks(vector: u8) -> bool {
    // SAFETY: as for `local_vector_idle`.
    let tpr = unsafe { ap_ipi_smoke::read(TPR_OFFSET) };
    tpr & 0xf0 >= u32::from(vector & 0xf0)
}

/// Shared body of the four entry handlers, on an AP through its private
/// IDT with IF=0 (interrupt gate).
fn on_message(entry: usize) {
    let mut first_in_round = false;
    let slot = match ap_ipi_smoke::ap_slot(ap_ipi_smoke::local_id()) {
        Some(index) if index < MAX_BOOT_CPUS => {
            if LIVE[entry].load(Ordering::Acquire) {
                match ROUTES[entry].accept(index) {
                    Accept::Current => {}
                    Accept::Draining => {
                        LIVE_DRAINING.fetch_add(1, Ordering::Relaxed);
                    }
                    Accept::Stray => {
                        LIVE_STRAY.fetch_add(1, Ordering::Relaxed);
                    }
                }
            } else if EXPECT[entry].load(Ordering::Acquire) != index {
                WRONG_CPU.fetch_add(1, Ordering::Relaxed);
            }
            let round = HOLD_ROUND.load(Ordering::Acquire);
            first_in_round = round != 0 && HELD_ROUND[index].swap(round, Ordering::AcqRel) != round;
            Some(index)
        }
        _ => {
            UNKNOWN_CPU.fetch_add(1, Ordering::Relaxed);
            None
        }
    };
    // Interrupt gates clear IF and nothing here re-enables it, so a CPU
    // is inside at most one handler: INSIDE counts CPUs.
    let inside = INSIDE.fetch_add(1, Ordering::AcqRel) + 1;
    ROUND_MAX.fetch_max(inside, Ordering::AcqRel);
    // Counted after INSIDE, so a holder that sees the target knows every
    // other first handler has already been counted inside with it.
    if first_in_round {
        ROUND_ARRIVED.fetch_add(1, Ordering::AcqRel);
    }
    // The hit is counted last. The BSP ends the hold once every watched
    // entry has a hit, so counting it before INSIDE let the BSP release
    // the holders while the last CPU was between its hit and INSIDE: one
    // run on 5 vCPUs measured overlap=3 for want=4 that way.
    if let Some(index) = slot {
        HITS[entry][index].fetch_add(1, Ordering::Release);
    }
    if first_in_round && HOLD.load(Ordering::Acquire) {
        let target = HOLD_TARGET.load(Ordering::Acquire);
        for _ in 0..HOLD_SPINS {
            if ROUND_ARRIVED.load(Ordering::Acquire) >= target || !HOLD.load(Ordering::Acquire) {
                break;
            }
            core::hint::spin_loop();
        }
    }
    INSIDE.fetch_sub(1, Ordering::AcqRel);
    let (offset, value) = lapic_irq_layout::eoi_write();
    // SAFETY: a fixed MSI-X message made this vector in service on the
    // receiving CPU; exactly one local EOI precedes the IRETQ.
    unsafe { ap_ipi_smoke::write(offset, value) };
    EOIS[entry].fetch_add(1, Ordering::Release);
}

pub extern "x86-interrupt" fn entry0(_frame: InterruptStackFrame) {
    on_message(0);
}
pub extern "x86-interrupt" fn entry1(_frame: InterruptStackFrame) {
    on_message(1);
}
pub extern "x86-interrupt" fn entry2(_frame: InterruptStackFrame) {
    on_message(2);
}
pub extern "x86-interrupt" fn entry3(_frame: InterruptStackFrame) {
    on_message(3);
}

/// Installed by `interrupts::initialize_secondary` at `VECTORS[e]`.
pub const HANDLERS: [extern "x86-interrupt" fn(InterruptStackFrame); QUEUES] =
    [entry0, entry1, entry2, entry3];

/// AP only, from `ap_ipi_smoke::secondary_wait` with IF=0, its timer masked
/// and its SVR software-enabled. Returns with IF=0; the caller restores the
/// SVR and timer and publishes OFFLINE.
pub fn secondary_run(index: usize) -> bool {
    if index >= MAX_BOOT_CPUS {
        return false;
    }
    if x86_64::instructions::interrupts::are_enabled()
        || ap_ipi_smoke::ap_slot(ap_ipi_smoke::local_id()) != Some(index)
        || VECTORS.iter().any(|vector| local_tpr_blocks(*vector))
    {
        // Publish the refusal so the BSP fails fast with a reason.
        FAILED[index].store(true, Ordering::Release);
        DONE[index].store(true, Ordering::Release);
        return false;
    }
    x86_64::instructions::interrupts::enable();
    READY[index].store(true, Ordering::Release);
    // Spin rather than HLT: a STOP published between a check and HLT would
    // otherwise be lost, as no wake-up interrupt follows it.
    while !STOP.load(Ordering::Acquire) {
        // Answer a cleanup request only with IF=0, after the local APIC
        // shows the vector neither requested nor in service: a message
        // that is still requested is taken as soon as IF is back on, and
        // the next pass answers.
        x86_64::instructions::interrupts::disable();
        let _ = CLEANUP[index].poll(local_vector_idle);
        x86_64::instructions::interrupts::enable();
        core::hint::spin_loop();
    }
    x86_64::instructions::interrupts::disable();
    IDLE[index].store(local_vectors_idle(), Ordering::Release);
    DONE[index].store(true, Ordering::Release);
    true
}

fn fail(reason: &str) -> bool {
    serial::write_fmt(format_args!(
        "WOLFOS_MSIX_AFFINITY_ERROR reason={}\n",
        reason
    ));
    false
}

/// The live page tables. The BSP is the only page-table writer; the APs
/// are spinning in `secondary_run` and never touch the device slots.
fn mapper(hhdm: u64) -> Option<OffsetPageTable<'static>> {
    let (cr3_frame, _) = Cr3::read();
    let pml4_va = hhdm
        .checked_add(cr3_frame.start_address().as_u64())
        .and_then(|address| VirtAddr::try_new(address).ok())?;
    let hhdm_va = VirtAddr::try_new(hhdm).ok()?;
    // SAFETY: CR3 is the live root reachable through the HHDM, and only the
    // BSP edits page tables while this proof runs.
    let pml4 = unsafe { &mut *pml4_va.as_mut_ptr::<PageTable>() };
    Some(unsafe { OffsetPageTable::new(pml4, hhdm_va) })
}

/// (position in `cpus`, xAPIC ID) of each application processor.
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum ApStart {
    Ready,
    /// An AP refused to start (identity, IF or TPR check) and published it.
    Failed,
    TimedOut,
}

fn wait_aps(aps: &[Ap]) -> ApStart {
    for _ in 0..WAIT_SPINS {
        if aps
            .iter()
            .any(|ap| FAILED[ap.index].load(Ordering::Acquire))
        {
            return ApStart::Failed;
        }
        if aps.iter().all(|ap| READY[ap.index].load(Ordering::Acquire)) {
            return ApStart::Ready;
        }
        core::hint::spin_loop();
    }
    ApStart::TimedOut
}

/// Release the APs and wait until each has parked again with IF=0.
fn stop_aps(aps: &[Ap]) -> bool {
    HOLD.store(false, Ordering::Release);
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

fn entry_hits(entry: usize) -> u64 {
    HITS[entry]
        .iter()
        .map(|count| count.load(Ordering::Acquire))
        .sum()
}

fn all_hits() -> u64 {
    (0..QUEUES).map(entry_hits).sum()
}

/// BSP only, IF=0, right after `smp::boot_aps` returned and before any
/// other AP test. Needs at least two APs; the QEMU step runs 3 and 4 vCPUs.
pub fn verify_bsp(bsp_id: u32, hhdm: u64, entries: &[&Entry], cpus: &[&MpInfo]) -> bool {
    if cpus.len() > MAX_BOOT_CPUS {
        // Unreachable after `smp::boot_aps`; the per-CPU arrays cannot index
        // this set, so do not even release the APs through them.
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
    let ready = wait_aps(aps);
    if ready != ApStart::Ready {
        let _ = stop_aps(aps);
        return fail(if ready == ApStart::Failed {
            "ap_refused_start"
        } else {
            "ap_not_ready"
        });
    }
    let outcome = map_and_run(bsp_id, hhdm, entries, aps);
    let stopped = stop_aps(aps);
    let Some(summary) = outcome else {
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
    if !(ap_idle && !ap_failed && unexpected_ipi == 0 && spurious == 0) {
        serial::write_fmt(format_args!(
            "WOLFOS_MSIX_AFFINITY_ERROR reason=ap_evidence ap_lapic_idle={} ap_failed={} unexpected_ipi={} spurious={}\n",
            u8::from(ap_idle),
            u8::from(ap_failed),
            unexpected_ipi,
            spurious,
        ));
        return false;
    }
    serial::write_fmt(format_args!(
        "WOLFOS_MSIX_AFFINITY_OK bdf={:02x}:{:02x}.{} cap={:#x} table_bir={} pba_bir={} cpus={} aps={} entries={} distinct_cpus={} per_raise={} raises={} rounds={} messages={} eoi={} concurrent_min={} migrated=1 pending_seen=1 stale_after_migrate=0 after_mask=0 wrong_cpu=0 unknown_cpu=0 spurious=0 unexpected_ipi=0 bsp_if=0 bsp_lapic_idle=1 ap_lapic_idle=1 restored=1 pit=mode3_65536 live_moves={} live_stray=0 balance_moves={}\n",
        summary.function.bus,
        summary.function.device,
        summary.function.function,
        summary.cap.offset,
        summary.cap.table_bir(),
        summary.cap.pba_bir(),
        cpus.len(),
        ap_count,
        QUEUES,
        plan::distinct_homes(ap_count),
        summary.per_raise,
        RAISES,
        ROUNDS,
        summary.messages,
        summary.eois,
        summary.concurrent_min,
        summary.live_moves,
        summary.balance_moves,
    ));
    true
}

/// What a successful run proved, for the final line.
struct Summary {
    function: PciAddress,
    cap: MsixCapability,
    per_raise: u64,
    messages: u64,
    eois: u64,
    concurrent_min: usize,
    live_moves: usize,
    balance_moves: usize,
}

/// Find and check the function, map its three pages, run, unmap.
fn map_and_run(bsp_id: u32, hhdm: u64, entries: &[&Entry], aps: &[Ap]) -> Option<Summary> {
    if ap_ipi_smoke::local_id() != bsp_id {
        fail("bsp_identity_mismatch");
        return None;
    }
    let Some(function) = pci::qemu_single_function_on_bus0(plan::E1000E_IDENTITY) else {
        fail("no_single_e1000e_function");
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
    let command = u16::from_le_bytes([config[4], config[5]]);
    if command & COMMAND_BUS_MASTER != 0 {
        // A function already mastering the bus is in use; never borrow it.
        fail("bus_master_already_enabled");
        return None;
    }
    let windows = memory_bar32(&config, 0).and_then(|regs| {
        Ok((
            regs,
            msix_table_window(&config, cap, QUEUES as u16)?,
            msix_pba_window(&config, cap, QUEUES as u16)?,
        ))
    });
    let (regs, table, pba) = match windows {
        Ok(windows) => windows,
        Err(error) => {
            fail(error.reason());
            return None;
        }
    };
    if regs % PAGE_BYTES != 0 {
        fail("bar0_not_page_aligned");
        return None;
    }
    let Some(mut mapper) = mapper(hhdm) else {
        fail("invalid_cr3_or_hhdm");
        return None;
    };
    // The PBA may share the table's page; then it is reached through it.
    let pba_own_page = pba.page != table.page;
    let mut mapped = [false; 3];
    let pages = [
        (REGS_SLOT, regs),
        (TABLE_SLOT, table.page),
        (PBA_SLOT, pba.page),
    ];
    let mut map_error = None;
    for (slot, (va, pa)) in pages.iter().enumerate() {
        if slot == 2 && !pba_own_page {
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
    let outcome = match map_error {
        Some(reason) => {
            fail(reason);
            None
        }
        None => {
            let device = Device {
                function,
                cap,
                table_base: TABLE_SLOT + u64::from(table.offset),
                pba_base: if pba_own_page { PBA_SLOT } else { TABLE_SLOT } + u64::from(pba.offset),
            };
            run(&device, aps)
        }
    };
    let mut unmapped = true;
    for (slot, (va, pa)) in pages.iter().enumerate() {
        if mapped[slot] {
            unmapped &= unmap_device_page(&mut mapper, *va, *pa);
        }
    }
    if !unmapped {
        fail("device_unmap_failed");
        return None;
    }
    outcome
}

/// The borrowed function and where its MSI-X structures are mapped.
struct Device {
    function: PciAddress,
    cap: MsixCapability,
    table_base: u64,
    pba_base: u64,
}

impl Device {
    fn reg_read(&self, offset: usize) -> u32 {
        debug_assert!(offset + 4 <= REGS_SPAN);
        // SAFETY: BAR0's first page is mapped UC at REGS_SLOT between map and
        // unmap; e1000e registers take aligned 32-bit accesses.
        unsafe { ((REGS_SLOT as usize + offset) as *const u32).read_volatile() }
    }
    fn reg_write(&self, offset: usize, value: u32) {
        debug_assert!(offset + 4 <= REGS_SPAN);
        // SAFETY: as for `reg_read`.
        unsafe { ((REGS_SLOT as usize + offset) as *mut u32).write_volatile(value) }
    }
    fn table_read(&self, entry: usize, field: u32) -> u32 {
        let address = self.table_base + u64::from(msix_entry_field(entry as u16, field));
        // SAFETY: `msix_table_window` proved the first QUEUES entries lie on
        // the page mapped UC at TABLE_SLOT; MSI-X entries take dword access.
        unsafe { (address as *const u32).read_volatile() }
    }
    fn table_write(&self, entry: usize, field: u32, value: u32) {
        let address = self.table_base + u64::from(msix_entry_field(entry as u16, field));
        // SAFETY: as for `table_read`.
        unsafe { (address as *mut u32).write_volatile(value) }
    }
    fn pending(&self, entry: usize) -> bool {
        let (offset, bit) = msix_pending_bit(entry as u16);
        // SAFETY: `msix_pba_window` proved the pending dword lies on the
        // mapped page; PBA reads have no side effects.
        unsafe { ((self.pba_base + u64::from(offset)) as *const u32).read_volatile() & bit != 0 }
    }
    fn mask(&self, entry: usize, masked: bool) -> bool {
        let value = if masked { MSIX_VECTOR_MASKED } else { 0 };
        self.table_write(entry, MSIX_ENTRY_VECTOR_CONTROL, value);
        self.table_read(entry, MSIX_ENTRY_VECTOR_CONTROL) & MSIX_VECTOR_MASKED == value
    }
    /// Aim a masked entry at `apic` on its own vector; read back.
    fn aim(&self, entry: usize, apic: u32) -> bool {
        let Ok((low, high, data)) = xapic_message(VECTORS[entry], apic) else {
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
    fn command(&self) -> u16 {
        config_read_u32(self.function, PCI_COMMAND) as u16
    }
    fn set_command(&self, value: u16) -> bool {
        config_write_u16(self.function, PCI_COMMAND, value);
        self.command() == value
    }
    /// The queue causes latched in ICR, read through ICS, which mirrors ICR
    /// without ICR's clear-on-read side effect.
    fn latched_causes(&self) -> u32 {
        self.reg_read(REG_ICS) & ALL_CAUSES
    }
}

/// Everything changed by the run, to put back.
struct Saved {
    command: u16,
    control: u16,
    ivar: u32,
    ims: u32,
    eitr: [u32; QUEUES],
    entries: [[u32; 4]; QUEUES],
}

const ENTRY_FIELDS: [u32; 4] = [
    MSIX_ENTRY_ADDRESS_LOW,
    MSIX_ENTRY_ADDRESS_HIGH,
    MSIX_ENTRY_DATA,
    MSIX_ENTRY_VECTOR_CONTROL,
];

fn save_entries(device: &Device) -> [[u32; 4]; QUEUES] {
    core::array::from_fn(|entry| {
        core::array::from_fn(|field| device.table_read(entry, ENTRY_FIELDS[field]))
    })
}

/// Raise `causes`, wait for each listed entry's first new message, then a
/// settle period, and return each entry's new message count. The causes
/// are cleared from ICR (write one to clear) afterwards so that the next
/// raise is new to the device. None on a timeout.
fn raise_and_count(device: &Device, causes: u32, watch: &[usize]) -> Option<[u64; QUEUES]> {
    let before: [u64; QUEUES] = core::array::from_fn(entry_hits);
    device.reg_write(REG_ICS, causes);
    let arrived = pit::wait_until(ARRIVAL_PERIODS, || {
        watch
            .iter()
            .all(|entry| entry_hits(*entry) > before[*entry])
    });
    HOLD.store(false, Ordering::Release);
    let settled = pit::wait_periods(SETTLE_PERIODS);
    device.reg_write(REG_ICR, causes);
    if !arrived || !settled {
        return None;
    }
    Some(core::array::from_fn(|entry| {
        entry_hits(entry) - before[entry]
    }))
}

struct Evidence {
    per_raise: u64,
    concurrent_min: usize,
    live: Live,
    balance: Balance,
}

/// What the balance phase measured; per-CPU counts are in
/// `BALANCE_START` and `BALANCE_END`.
struct Balance {
    moves: usize,
}

/// Entry `entry`'s messages on `cpu` during the balance phase.
fn balance_delta(entry: usize, cpu: usize) -> u64 {
    BALANCE_END[entry][cpu].load(Ordering::Acquire)
        - BALANCE_START[entry][cpu].load(Ordering::Acquire)
}

/// What the live migration phase measured.
struct Live {
    moves: usize,
    /// Entry 0's messages per CPU during the phase.
    per_cpu: [u64; MAX_BOOT_CPUS],
}

/// Program, run the three phases, restore. None after a failure line.
fn run(device: &Device, aps: &[Ap]) -> Option<Summary> {
    let function = device.function;
    let cap = device.cap;
    let ap_count = aps.len();
    let saved_command = device.command();
    // Memory decoding on, INTx off: the registers and table are reachable
    // and the function cannot assert a legacy interrupt.
    if !device.set_command(saved_command | COMMAND_MEMORY | PCI_COMMAND_INTX_DISABLE) {
        device.set_command(saved_command);
        fail("command_readback_mismatch");
        return None;
    }
    let saved = Saved {
        command: saved_command,
        control: device.control(),
        ivar: device.reg_read(REG_IVAR),
        ims: device.reg_read(REG_IMS),
        eitr: core::array::from_fn(|entry| device.reg_read(plan::reg_eitr(entry))),
        entries: save_entries(device),
    };
    let entry_state_ok = saved.ims & ALL_CAUSES == 0
        && device.latched_causes() == 0
        && (0..QUEUES).all(|entry| !device.pending(entry));
    if !entry_state_ok {
        // Queue interrupts already enabled, latched or pending mean the
        // function is in use or in an unknown state; leave it alone.
        device.set_command(saved_command);
        fail("queue_interrupts_not_idle_on_entry");
        return None;
    }

    // Program with every vector held: function mask, then each entry
    // masked before its message is written.
    let mut programmed = device.set_control(cap.enabled_function_masked());
    for (entry, home) in (0..QUEUES).map(|entry| (entry, plan::home(entry, ap_count))) {
        let Some(home) = home else {
            programmed = false;
            break;
        };
        programmed &= device.mask(entry, true) && device.aim(entry, aps[home].apic);
        EXPECT[entry].store(aps[home].index, Ordering::Release);
    }
    for entry in 0..QUEUES {
        device.reg_write(plan::reg_eitr(entry), EITR_SLOWEST);
        programmed &= device.reg_read(plan::reg_eitr(entry)) == EITR_SLOWEST;
    }
    let ivar = plan::ivar_queue_entries(saved.ivar);
    device.reg_write(REG_IVAR, ivar);
    programmed &= device.reg_read(REG_IVAR) == ivar
        && (0..QUEUES).all(|cause| plan::ivar_entry(ivar, cause) == Some(cause as u8));
    device.reg_write(REG_IMS, ALL_CAUSES);
    programmed &= device.reg_read(REG_IMS) & ALL_CAUSES == ALL_CAUSES;

    let pic_masks = pit::pic_masks();
    pit::set_pic_masks(0xffff);
    programmed &= pit::pic_masks() == 0xffff;
    // Software-enable the BSP's local APIC so that a message that reached
    // it would be latched in its IRR; IF stays 0, so it is never serviced.
    let svr_offset = lapic_irq_layout::SPURIOUS_VECTOR_OFFSET;
    // SAFETY: the BSP reads and writes only its own LAPIC through the
    // shared UC alias installed before the APs started.
    let original_svr = unsafe { ap_ipi_smoke::read(svr_offset) };
    let enabled_svr =
        lapic_irq_layout::enabled_svr(original_svr, ipi_layout::SPURIOUS_VECTOR, VECTORS[0]);
    if let Ok(svr) = enabled_svr {
        // SAFETY: as above; the BSP writes only its own SVR, with IF=0.
        unsafe { ap_ipi_smoke::write(svr_offset, svr) };
        // SAFETY: as above.
        programmed &= unsafe { ap_ipi_smoke::read(svr_offset) } == svr;
    } else {
        programmed = false;
    }
    programmed &= local_vectors_idle();
    pit::set(pit::MODE2_RATE, CLOCK_DIVISOR);
    // Bus mastering lets the function's message writes reach the APICs;
    // then the function mask is lifted (every entry is still masked).
    programmed &= device.set_command(
        saved_command | COMMAND_MEMORY | COMMAND_BUS_MASTER | PCI_COMMAND_INTX_DISABLE,
    ) && device.set_control(cap.enabled_unmasked());

    serial::write_fmt(format_args!(
        "WOLFOS_MSIX_AFFINITY_BEGIN bdf={:02x}:{:02x}.{} cap={:#x} table_size={} vectors={:#x},{:#x},{:#x},{:#x} cpus={} aps={} ivar={:#x} hz={} raises={} rounds={}\n",
        function.bus,
        function.device,
        function.function,
        cap.offset,
        cap.table_size(),
        VECTORS[0],
        VECTORS[1],
        VECTORS[2],
        VECTORS[3],
        ap_count + 1,
        ap_count,
        ivar,
        CLOCK_HZ,
        RAISES,
        ROUNDS,
    ));

    let evidence = if programmed {
        phases(device, aps)
    } else {
        fail("programming_readback_mismatch");
        None
    };
    let bsp_idle = local_vectors_idle();

    // Restore in reverse order of change. Hold every vector first, then
    // clear the queue causes and their enables, then stop mastering.
    HOLD.store(false, Ordering::Release);
    let _ = device.set_control(cap.enabled_function_masked());
    for entry in 0..QUEUES {
        let _ = device.mask(entry, true);
    }
    device.reg_write(REG_IMC, ALL_CAUSES & !saved.ims);
    device.reg_write(REG_ICR, ALL_CAUSES);
    // A throttled re-send still due lands as a pending bit on its masked
    // entry; let every EITR interval run out first (the PIT is still the
    // 1 kHz clock here).
    let throttle_done = pit::wait_periods(SETTLE_PERIODS);
    // Drain any pending bit with bus mastering off: unmasking a pending
    // entry clears its bit and sends its message, which the function cannot
    // put on the bus. The APs are still listening, so a message that did
    // get through would be counted here.
    let before_drain = all_hits();
    let master_off = device.set_command(saved.command | COMMAND_MEMORY | PCI_COMMAND_INTX_DISABLE)
        && device.set_control(cap.enabled_unmasked());
    let mut drained = master_off;
    for entry in 0..QUEUES {
        if device.pending(entry) {
            drained &= device.mask(entry, false) && device.mask(entry, true);
        }
    }
    drained &= device.set_control(cap.enabled_function_masked())
        && pit::wait_periods(SETTLE_PERIODS)
        && all_hits() == before_drain
        && (0..QUEUES).all(|entry| !device.pending(entry));
    let quiet = throttle_done
        && drained
        && device.latched_causes() == 0
        && device.reg_read(REG_IMS) & ALL_CAUSES == saved.ims & ALL_CAUSES;
    for (entry, eitr) in saved.eitr.iter().enumerate() {
        device.reg_write(plan::reg_eitr(entry), *eitr);
    }
    let eitr_restored =
        (0..QUEUES).all(|entry| device.reg_read(plan::reg_eitr(entry)) == saved.eitr[entry]);
    device.reg_write(REG_IVAR, saved.ivar);
    for (entry, fields) in saved.entries.iter().enumerate() {
        for (field, value) in ENTRY_FIELDS.iter().zip(fields) {
            device.table_write(entry, *field, *value);
        }
    }
    let table_restored = save_entries(device) == saved.entries;
    let ivar_restored = device.reg_read(REG_IVAR) == saved.ivar;
    let control_restored = device.set_control(saved.control);
    let command_restored = device.set_command(saved.command);
    pit::set(pit::MODE3_SQUARE, 0);
    // SAFETY: as above; restores the BSP's own SVR read at the start.
    unsafe { ap_ipi_smoke::write(svr_offset, original_svr) };
    pit::set_pic_masks(pic_masks);
    // SAFETY: as above.
    let side_restored =
        unsafe { ap_ipi_smoke::read(svr_offset) } == original_svr && pit::pic_masks() == pic_masks;
    for expect in &EXPECT {
        expect.store(NO_TARGET, Ordering::Release);
    }
    let restored = quiet
        && eitr_restored
        && table_restored
        && ivar_restored
        && control_restored
        && command_restored
        && side_restored;
    if !restored || !bsp_idle {
        serial::write_fmt(format_args!(
            "WOLFOS_MSIX_AFFINITY_ERROR reason=restore causes_quiet={} eitr={} table={} ivar={} control={} command={} svr_pic={} bsp_lapic_idle={}\n",
            u8::from(quiet),
            u8::from(eitr_restored),
            u8::from(table_restored),
            u8::from(ivar_restored),
            u8::from(control_restored),
            u8::from(command_restored),
            u8::from(side_restored),
            u8::from(bsp_idle),
        ));
        return None;
    }
    let evidence = evidence?;
    check_totals(aps, &evidence).map(|(messages, eois)| Summary {
        function,
        cap,
        per_raise: evidence.per_raise,
        messages,
        eois,
        concurrent_min: evidence.concurrent_min,
        live_moves: evidence.live.moves,
        balance_moves: evidence.balance.moves,
    })
}

/// Per entry and per CPU, the counts must be exactly what the phases imply.
fn check_totals(aps: &[Ap], evidence: &Evidence) -> Option<(u64, u64)> {
    let ap_count = aps.len();
    let per_raise = evidence.per_raise;
    let mut messages = 0;
    let mut eois = 0;
    let mut exact = true;
    for entry in 0..QUEUES {
        let home = aps[plan::home(entry, ap_count)?].index;
        let mut expected = [0u64; MAX_BOOT_CPUS];
        expected[home] = (RAISES + ROUNDS) as u64 * per_raise;
        if entry == 0 {
            expected[aps[plan::migration_target(0, ap_count)?].index] += 1;
            for (cpu, count) in evidence.live.per_cpu.iter().enumerate() {
                expected[cpu] += count;
            }
        }
        for (cpu, count) in expected.iter_mut().enumerate() {
            *count += balance_delta(entry, cpu);
        }
        for (cpu, count) in HITS[entry].iter().enumerate() {
            exact &= count.load(Ordering::Acquire) == expected[cpu];
        }
        let hits = entry_hits(entry);
        let acknowledged = EOIS[entry].load(Ordering::Acquire);
        serial::write_fmt(format_args!(
            "WOLFOS_MSIX_AFFINITY_ENTRY entry={} vector={:#x} home={} dest={} messages={} eoi={}\n",
            entry,
            VECTORS[entry],
            home,
            aps[plan::home(entry, ap_count)?].apic,
            hits,
            acknowledged,
        ));
        exact &= acknowledged == hits;
        messages += hits;
        eois += acknowledged;
    }
    let wrong = WRONG_CPU.load(Ordering::Acquire);
    let unknown = UNKNOWN_CPU.load(Ordering::Acquire);
    if !exact || wrong != 0 || unknown != 0 {
        serial::write_fmt(format_args!(
            "WOLFOS_MSIX_AFFINITY_ERROR reason=totals exact={} messages={} eoi={} wrong_cpu={} unknown_cpu={}\n",
            u8::from(exact),
            messages,
            eois,
            wrong,
            unknown,
        ));
        return None;
    }
    Some((messages, eois))
}

/// The three phases on a programmed function with every entry masked.
fn phases(device: &Device, aps: &[Ap]) -> Option<Evidence> {
    let ap_count = aps.len();
    let mut deltas = [0u64; QUEUES * (RAISES + ROUNDS)];
    let mut recorded = 0;

    // Affinity: one entry at a time, all its messages on its home AP.
    for entry in 0..QUEUES {
        if !device.mask(entry, false) {
            fail("unmask_readback_mismatch");
            return None;
        }
        for _ in 0..RAISES {
            let Some(counts) = raise_and_count(device, CAUSES[entry], &[entry]) else {
                fail("affinity_message_missing");
                return None;
            };
            if counts
                .iter()
                .enumerate()
                .any(|(other, count)| other != entry && *count != 0)
            {
                fail("affinity_other_entry_fired");
                return None;
            }
            deltas[recorded] = counts[entry];
            recorded += 1;
        }
        if !device.mask(entry, true) {
            fail("mask_readback_mismatch");
            return None;
        }
        serial::write_fmt(format_args!(
            "WOLFOS_MSIX_AFFINITY_PLACED entry={} vector={:#x} dest={} raises={} messages={}\n",
            entry,
            VECTORS[entry],
            aps[plan::home(entry, ap_count)?].apic,
            RAISES,
            entry_hits(entry),
        ));
    }

    // Concurrency: all four at once; each round must have as many CPUs
    // inside a handler together as there are distinct home APs.
    let distinct = plan::distinct_homes(ap_count);
    HOLD_TARGET.store(distinct, Ordering::Release);
    for entry in 0..QUEUES {
        if !device.mask(entry, false) {
            fail("unmask_readback_mismatch");
            return None;
        }
    }
    let watch: [usize; QUEUES] = core::array::from_fn(|entry| entry);
    let mut concurrent_min = usize::MAX;
    for round in 0..ROUNDS {
        ROUND_MAX.store(0, Ordering::Release);
        ROUND_ARRIVED.store(0, Ordering::Release);
        HOLD_ROUND.store(round as u64 + 1, Ordering::Release);
        HOLD.store(true, Ordering::Release);
        let Some(counts) = raise_and_count(device, ALL_CAUSES, &watch) else {
            fail("concurrent_message_missing");
            return None;
        };
        let overlap = ROUND_MAX.load(Ordering::Acquire);
        concurrent_min = concurrent_min.min(overlap);
        serial::write_fmt(format_args!(
            "WOLFOS_MSIX_AFFINITY_ROUND round={} messages={},{},{},{} overlap={} want={}\n",
            round, counts[0], counts[1], counts[2], counts[3], overlap, distinct,
        ));
        for count in counts {
            deltas[recorded] = count;
            recorded += 1;
        }
    }
    HOLD_ROUND.store(0, Ordering::Release);
    for entry in 0..QUEUES {
        if !device.mask(entry, true) {
            fail("mask_readback_mismatch");
            return None;
        }
    }
    let Some(per_raise) = plan::consistent_per_raise(&deltas[..recorded]) else {
        fail("inconsistent_messages_per_raise");
        return None;
    };
    if concurrent_min != distinct {
        serial::write_fmt(format_args!(
            "WOLFOS_MSIX_AFFINITY_ERROR reason=no_concurrency concurrent_min={} want={}\n",
            concurrent_min, distinct,
        ));
        return None;
    }

    // Migration: raise entry 0 while masked, move it, unmask.
    let old = aps[plan::home(0, ap_count)?];
    let new = aps[plan::migration_target(0, ap_count)?];
    let before_all = all_hits();
    let before_entry = entry_hits(0);
    let before_old = HITS[0][old.index].load(Ordering::Acquire);
    let before_new = HITS[0][new.index].load(Ordering::Acquire);
    device.reg_write(REG_ICS, CAUSES[0]);
    let settled = pit::wait_periods(SETTLE_PERIODS);
    let masked_quiet = settled && all_hits() == before_all;
    let pending_seen = device.pending(0);
    EXPECT[0].store(new.index, Ordering::Release);
    if !device.aim(0, new.apic) {
        fail("migration_readback_mismatch");
        return None;
    }
    if !device.mask(0, false) {
        fail("unmask_readback_mismatch");
        return None;
    }
    let arrived = pit::wait_until(ARRIVAL_PERIODS, || entry_hits(0) > before_entry);
    let settled = pit::wait_periods(SETTLE_PERIODS) && arrived;
    let migrated = HITS[0][new.index].load(Ordering::Acquire) - before_new;
    let stale = HITS[0][old.index].load(Ordering::Acquire) - before_old;
    let pending_cleared = !device.pending(0);
    device.reg_write(REG_ICR, CAUSES[0]);
    let remasked = device.mask(0, true);

    // Everything masked: nothing more may arrive.
    let baseline = all_hits();
    let quiet_wait = pit::wait_periods(SETTLE_PERIODS);
    let after_mask = all_hits() - baseline;

    serial::write_fmt(format_args!(
        "WOLFOS_MSIX_AFFINITY_MIGRATE entry=0 vector={:#x} from={} to={} masked_quiet={} pending_seen={} migrated={} stale={} pending_cleared={} after_mask={}\n",
        VECTORS[0],
        old.apic,
        new.apic,
        u8::from(masked_quiet),
        u8::from(pending_seen),
        migrated,
        stale,
        u8::from(pending_cleared),
        after_mask,
    ));
    let good = masked_quiet
        && pending_seen
        && migrated == 1
        && stale == 0
        && pending_cleared
        && after_mask == 0
        && settled
        && remasked
        && quiet_wait;
    if !good {
        fail("migration_evidence");
        return None;
    }
    let live = live_phase(device, aps, per_raise)?;
    let balance = balance_phase(device, aps)?;
    Some(Evidence {
        per_raise,
        concurrent_min,
        live,
        balance,
    })
}

fn snapshot0() -> [u64; MAX_BOOT_CPUS] {
    core::array::from_fn(|cpu| HITS[0][cpu].load(Ordering::Acquire))
}

/// Leave the live phase: entry 0 masked, routing back to `EXPECT`.
fn end_live(device: &Device, last: usize) -> bool {
    let masked = device.mask(0, true);
    EXPECT[0].store(last, Ordering::Release);
    LIVE[0].store(false, Ordering::Release);
    let _ = ROUTES[0].unroute();
    masked
}

fn live_fail(device: &Device, last: usize, reason: &str) -> Option<Live> {
    let _ = end_live(device, last);
    fail(reason);
    None
}

/// Steps 1-5 of `irq_affinity` for `entry`, from AP `from` to AP `to`.
fn move_entry(device: &Device, entry: usize, from: Ap, to: Ap) -> Result<(), &'static str> {
    let moving = ROUTES[entry]
        .begin_move(to.index)
        .map_err(|_| "live_begin_refused")?;
    if moving.from != from.index {
        return Err("live_route_out_of_step");
    }
    if !(device.mask(entry, true) && device.aim(entry, to.apic)) {
        return Err("live_reaim_readback_mismatch");
    }
    let ticket = moving.cleanup_ticket(VECTORS[entry]);
    let slot = &CLEANUP[from.index];
    if !slot.request(ticket) {
        return Err("live_cleanup_busy");
    }
    if !pit::wait_until(ARRIVAL_PERIODS, || slot.completed(ticket)) {
        let _ = slot.withdraw(ticket);
        return Err("live_cleanup_timeout");
    }
    ROUTES[entry]
        .release(moving)
        .map_err(|_| "live_release_refused")?;
    if !device.mask(entry, false) {
        return Err("unmask_readback_mismatch");
    }
    Ok(())
}

/// Raise entry 0 while it is unmasked and move it at once, round the APs.
fn live_phase(device: &Device, aps: &[Ap], per_raise: u64) -> Option<Live> {
    let ap_count = aps.len();
    let mut position = plan::migration_target(0, ap_count)?;
    let moves = LIVE_ROUNDS_PER_AP * ap_count;
    let start = snapshot0();
    LIVE_DRAINING.store(0, Ordering::Release);
    LIVE_STRAY.store(0, Ordering::Release);
    // Entry 0 is masked and aimed at this AP since the migration phase.
    if ROUTES[0].route(aps[position].index).is_err() {
        fail("live_route_refused");
        return None;
    }
    LIVE[0].store(true, Ordering::Release);
    if !device.mask(0, false) {
        return live_fail(device, aps[position].index, "unmask_readback_mismatch");
    }
    let mut on_old = 0;
    let mut on_new = 0;
    for step in 0..moves {
        let from = aps[position];
        let next = (position + 1) % ap_count;
        let to = aps[next];
        let before = snapshot0();
        let draining_before = LIVE_DRAINING.load(Ordering::Acquire);
        let before_total: u64 = before.iter().sum();
        device.reg_write(REG_ICS, CAUSES[0]);
        if let Err(reason) = move_entry(device, 0, from, to) {
            device.reg_write(REG_ICR, CAUSES[0]);
            return live_fail(device, to.index, reason);
        }
        let arrived = pit::wait_until(ARRIVAL_PERIODS, || entry_hits(0) > before_total);
        let settled = pit::wait_periods(SETTLE_PERIODS);
        device.reg_write(REG_ICR, CAUSES[0]);
        let after = snapshot0();
        let old = after[from.index] - before[from.index];
        let new = after[to.index] - before[to.index];
        let total: u64 = after.iter().sum::<u64>() - before_total;
        let draining = LIVE_DRAINING.load(Ordering::Acquire) - draining_before;
        serial::write_fmt(format_args!(
            "WOLFOS_MSIX_LIVE_MOVE move={} from={} to={} on_old={} on_new={} draining={} cleanup=1\n",
            step, from.apic, to.apic, old, new, draining,
        ));
        if !arrived || !settled || total != old + new || total != per_raise {
            return live_fail(device, to.index, "live_move_evidence");
        }
        on_old += old;
        on_new += new;
        position = next;
    }
    let last = aps[position].index;
    // Masked: nothing more may arrive anywhere.
    let remasked = end_live(device, last);
    let baseline = all_hits();
    let quiet = pit::wait_periods(SETTLE_PERIODS) && all_hits() == baseline && remasked;
    let end = snapshot0();
    let per_cpu: [u64; MAX_BOOT_CPUS] = core::array::from_fn(|cpu| end[cpu] - start[cpu]);
    let messages: u64 = per_cpu.iter().sum();
    let draining = LIVE_DRAINING.load(Ordering::Acquire);
    let stray = LIVE_STRAY.load(Ordering::Acquire);
    if !quiet || stray != 0 || messages != on_old + on_new || messages != moves as u64 * per_raise
    {
        serial::write_fmt(format_args!(
            "WOLFOS_MSIX_AFFINITY_ERROR reason=live_evidence quiet={} stray={} messages={} on_old={} on_new={}\n",
            u8::from(quiet),
            stray,
            messages,
            on_old,
            on_new,
        ));
        return None;
    }
    serial::write_fmt(format_args!(
        "WOLFOS_MSIX_LIVE_OK entry=0 vector={:#x} moves={} per_raise={} messages={} on_old={} on_new={} draining={} stray=0 cleanups={} after_mask=0\n",
        VECTORS[0], moves, per_raise, messages, on_old, on_new, draining, moves,
    ));
    Some(Live { moves, per_cpu })
}

fn snapshot_all(into: &[[AtomicU64; MAX_BOOT_CPUS]; QUEUES]) {
    for (entry, row) in into.iter().enumerate() {
        for (cpu, slot) in row.iter().enumerate() {
            slot.store(HITS[entry][cpu].load(Ordering::Acquire), Ordering::Release);
        }
    }
}

/// Leave the balance phase: every entry masked and unrouted.
fn end_balance(device: &Device, aps: &[Ap], positions: &[usize; QUEUES]) -> bool {
    let mut masked = true;
    for entry in 0..QUEUES {
        masked &= device.mask(entry, true);
        EXPECT[entry].store(aps[positions[entry]].index, Ordering::Release);
        LIVE[entry].store(false, Ordering::Release);
        let _ = ROUTES[entry].unroute();
    }
    masked
}

fn balance_fail(
    device: &Device,
    aps: &[Ap],
    positions: &[usize; QUEUES],
    reason: &str,
) -> Option<Balance> {
    let _ = end_balance(device, aps, positions);
    fail(reason);
    None
}

/// All four entries start on the first AP with uneven load. Each epoch
/// raises entry `e` `BALANCE_WEIGHTS[e]` times, measures what each entry
/// delivered, and asks `irq_affinity::plan_rebalance` for one move, which
/// is made live with the cleanup handshake. Ends when the planner finds
/// nothing to improve; it must within `BALANCE_EPOCHS`.
fn balance_phase(device: &Device, aps: &[Ap]) -> Option<Balance> {
    let ap_count = aps.len();
    let mut positions = [0usize; QUEUES];
    snapshot_all(&BALANCE_START);
    let stray_before = LIVE_STRAY.load(Ordering::Acquire);
    for entry in 0..QUEUES {
        if !device.aim(entry, aps[0].apic) {
            return balance_fail(device, aps, &positions, "balance_aim_readback_mismatch");
        }
        if ROUTES[entry].route(aps[0].index).is_err() {
            return balance_fail(device, aps, &positions, "balance_route_refused");
        }
        LIVE[entry].store(true, Ordering::Release);
    }
    for entry in 0..QUEUES {
        if !device.mask(entry, false) {
            return balance_fail(device, aps, &positions, "unmask_readback_mismatch");
        }
    }
    let mut moves = 0;
    let mut first_peak = 0;
    let mut last_peak = 0;
    let mut settled = false;
    let mut epochs = 0;
    while epochs < BALANCE_EPOCHS {
        let mut counts = [0u64; QUEUES];
        for entry in 0..QUEUES {
            for _ in 0..BALANCE_WEIGHTS[entry] {
                let Some(delta) = raise_and_count(device, CAUSES[entry], &[entry]) else {
                    return balance_fail(device, aps, &positions, "balance_message_missing");
                };
                if delta.iter().enumerate().any(|(other, n)| other != entry && *n != 0) {
                    return balance_fail(device, aps, &positions, "balance_other_entry_fired");
                }
                counts[entry] += delta[entry];
            }
        }
        let mut loads = [0u64; MAX_BOOT_CPUS];
        irq_affinity::cpu_loads(&counts, &positions, &mut loads[..ap_count]);
        let peak = loads[..ap_count].iter().copied().max().unwrap_or(0);
        if epochs == 0 {
            first_peak = peak;
        }
        last_peak = peak;
        let plan = irq_affinity::plan_rebalance(&counts, &positions, &loads[..ap_count]);
        serial::write_fmt(format_args!(
            "WOLFOS_MSIX_BALANCE_EPOCH epoch={} counts={},{},{},{} loads=",
            epochs, counts[0], counts[1], counts[2], counts[3],
        ));
        for (position, load) in loads[..ap_count].iter().enumerate() {
            let separator = if position + 1 == ap_count { "" } else { "," };
            serial::write_fmt(format_args!("{}{}", load, separator));
        }
        epochs += 1;
        let Some((entry, to)) = plan else {
            serial::write_fmt(format_args!(" peak={} move=none\n", peak));
            settled = true;
            break;
        };
        let from = aps[positions[entry]];
        serial::write_fmt(format_args!(
            " peak={} move={}:{}->{}\n",
            peak, entry, from.apic, aps[to].apic,
        ));
        if let Err(reason) = move_entry(device, entry, from, aps[to]) {
            return balance_fail(device, aps, &positions, reason);
        }
        positions[entry] = to;
        moves += 1;
    }
    if !settled {
        return balance_fail(device, aps, &positions, "balance_not_settled");
    }
    let remasked = end_balance(device, aps, &positions);
    let baseline = all_hits();
    let quiet = pit::wait_periods(SETTLE_PERIODS) && all_hits() == baseline && remasked;
    snapshot_all(&BALANCE_END);
    let stray = LIVE_STRAY.load(Ordering::Acquire) - stray_before;
    if !quiet || stray != 0 || moves == 0 || last_peak >= first_peak {
        serial::write_fmt(format_args!(
            "WOLFOS_MSIX_AFFINITY_ERROR reason=balance_evidence quiet={} stray={} moves={} first_peak={} last_peak={}\n",
            u8::from(quiet),
            stray,
            moves,
            first_peak,
            last_peak,
        ));
        return None;
    }
    serial::write_fmt(format_args!(
        "WOLFOS_MSIX_BALANCE_OK epochs={} moves={} first_peak={} last_peak={} stray=0 after_mask=0\n",
        epochs, moves, first_peak, last_peak,
    ));
    Some(Balance { moves })
}
