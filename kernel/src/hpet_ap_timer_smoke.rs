//! QEMU-only proof that an HPET comparator, found through the firmware's
//! ACPI HPET table, delivers its interrupt as an FSB (MSI) message to the
//! application processor chosen for it, never before its deadline, can be
//! moved to another AP while armed without the old AP seeing it, and runs
//! periodically on one AP until it is stopped.
//!
//! This is NOT a clock-event driver or a timer wheel. It borrows one HPET
//! comparator for a bounded experiment and puts it back. The block's
//! register window comes from the ACPI HPET table (`record_acpi`), not from
//! a fixed address, and the ID register must match what the table copied.
//! Every AP enables its own local APIC (done by
//! `ap_ipi_smoke::secondary_wait`), sets IF=1 and waits. The BSP keeps IF=0
//! throughout, with its local APIC software-enabled so that a message that
//! reached it would be latched in its IRR.
//!
//! Setup: the first comparator from 2 up that can send FSB messages, count
//! 64-bit deadlines and run periodically is picked
//! (`hpet_timer_plan::pick_fsb_timer`); comparators 0 and 1 are left alone
//! because legacy replacement routing can claim them, and the proof refuses
//! to run if that routing is on or the picked comparator is already
//! enabled. Its FSB route is a fixed, edge, physical-destination message to
//! vector 0x61. The main counter is started if the firmware left it
//! stopped. QEMU 8.2 only accepts 32-bit HPET accesses, so every access is
//! 32 bits wide (see `hpet_timer_plan`).
//!
//! Phases and the evidence each collects. Each handler reads the main
//! counter on arrival and identifies its CPU by its own xAPIC ID:
//! - one-shot: for every AP in turn, the comparator is aimed at it and
//!   armed `ONE_SHOT_US` ahead. Exactly one message must arrive, on that
//!   AP, at or after the deadline and within `LATE_LIMIT_US` of it;
//! - retarget: the comparator is armed `RETARGET_US` ahead for the first
//!   AP, then, still before the deadline, its interrupt is disabled, its
//!   route rewritten to the last AP and its interrupt enabled again. The
//!   counter must still be short of the deadline afterwards; exactly one
//!   message must reach the last AP, at or after the deadline, and none the
//!   first;
//! - periodic: the comparator is armed for the second AP with a period of
//!   `PERIOD_US`. The k-th message (from 0) must not arrive before the first
//!   deadline plus k periods (`hpet_timer_plan::periodic_not_early`), all
//!   on that AP; after `TICKS` messages the interrupt is disabled, and once
//!   anything already sent has landed, no further message may arrive;
//! - CI runs 3 and 4 vCPUs (two and three APs);
//! - every message is acknowledged with one EOI on the receiving CPU, and
//!   afterwards vector 0x61 is neither in service nor requested on any CPU,
//!   the BSP included.
//!
//! Afterwards the comparator, its FSB route, its configuration, the general
//! configuration and the BSP SVR are put back and read back; the
//! write-only period is cleared to its reset value, 0. The HPET page
//! stays mapped at its dedicated slot (`mapping_kept=1`), as `hpet_clock`
//! keeps its own: the APs read the counter through it, and unmapping it
//! would need a TLB shootdown this proof does not perform.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use limine::{memmap::Entry, mp::MpInfo};
use x86_64::VirtAddr;
use x86_64::registers::control::Cr3;
use x86_64::structures::idt::InterruptStackFrame;
use x86_64::structures::paging::{OffsetPageTable, PageTable};

use crate::acpi_tables::{Sdt, parse_hpet_timer_block};
use crate::hpet_clock::decode_capabilities;
use crate::hpet_timer_plan::{
    self as plan, CONFIG_ENABLE, CONFIG_LEGACY, MAX_TIMERS, REG_CONFIG, REG_COUNTER_HIGH,
    REG_COUNTER_LOW, REG_ID, REG_PERIOD, TN_ENABLE, TimerCaps,
};
use crate::ioapic_probe::map_device_page;
use crate::{ap_ipi_smoke, ipi_layout, lapic_irq_layout, serial, smp::MAX_BOOT_CPUS};

/// Outside both 8259 ranges and distinct from the AP IPI (0xe1), AP timer
/// (0xe2), spurious (0xff) and the I/O APIC and MSI proof vectors.
pub const VECTOR: u8 = 0x61;
/// Dedicated slot for the HPET page; distinct from the IOMMU, I/O APIC,
/// EDU and MSI-X slots and from `hpet_clock`'s.
const HPET_SLOT: u64 = 0x0000_4000_0016_0000;
const ONE_SHOT_US: u64 = 2_000;
const RETARGET_US: u64 = 200_000;
const PERIOD_US: u64 = 1_000;
/// Lead time before the first periodic deadline.
const PERIODIC_LEAD_US: u64 = 50_000;
const TICKS: usize = 8;
/// Long enough for a message already sent to be taken by its AP.
const SETTLE_US: u64 = 5_000;
/// How late after its deadline a message may arrive before it is reported
/// missing. Generous: the vCPUs are threads on a shared CI host.
const LATE_LIMIT_US: u64 = 200_000;
const LOG_SLOTS: usize = 512;
const WAIT_SPINS: usize = 200_000_000;
/// Upper bound on spins for any wait timed by the HPET counter, so a
/// counter that stops cannot hang the proof.
const COUNTER_SPINS: usize = 400_000_000;
const TPR_OFFSET: usize = 0x80;
const ISR_BASE: usize = 0x100;
const IRR_BASE: usize = 0x200;
const NO_TARGET: usize = usize::MAX;

static ACPI_TABLES: AtomicUsize = AtomicUsize::new(0);
static ACPI_BASE: AtomicU64 = AtomicU64::new(0);
static ACPI_BLOCK_ID: AtomicU32 = AtomicU32::new(0);

/// Virtual address of the mapped block, published before any comparator is
/// armed so that every handler can read the counter.
static HPET_VA: AtomicU64 = AtomicU64::new(0);
static EXPECT: AtomicUsize = AtomicUsize::new(NO_TARGET);
/// Set once a failure reason has been printed, so an unexplained early exit
/// still names itself.
static REPORTED: AtomicBool = AtomicBool::new(false);
static HITS: [AtomicU64; MAX_BOOT_CPUS] = [const { AtomicU64::new(0) }; MAX_BOOT_CPUS];
static LOG: [AtomicU64; LOG_SLOTS] = [const { AtomicU64::new(0) }; LOG_SLOTS];
static CLAIMED: AtomicUsize = AtomicUsize::new(0);
static ARRIVED: AtomicUsize = AtomicUsize::new(0);
static EOIS: AtomicU64 = AtomicU64::new(0);
static WRONG_CPU: AtomicU64 = AtomicU64::new(0);
static UNKNOWN_CPU: AtomicU64 = AtomicU64::new(0);
static BAD_READ: AtomicU64 = AtomicU64::new(0);
static STOP: AtomicBool = AtomicBool::new(false);
static READY: [AtomicBool; MAX_BOOT_CPUS] = [const { AtomicBool::new(false) }; MAX_BOOT_CPUS];
static DONE: [AtomicBool; MAX_BOOT_CPUS] = [const { AtomicBool::new(false) }; MAX_BOOT_CPUS];
static FAILED: [AtomicBool; MAX_BOOT_CPUS] = [const { AtomicBool::new(false) }; MAX_BOOT_CPUS];
static IDLE: [AtomicBool; MAX_BOOT_CPUS] = [const { AtomicBool::new(false) }; MAX_BOOT_CPUS];

/// Called by `acpi_walk` for each table signed "HPET", before the APs
/// start. A second table is refused: which block to borrow would then be a
/// guess.
pub fn record_acpi(table: &Sdt<'_>) -> bool {
    if ACPI_TABLES.fetch_add(1, Ordering::AcqRel) != 0 {
        return fail("duplicate_hpet_table");
    }
    let hpet = match parse_hpet_timer_block(table) {
        Ok(hpet) => hpet,
        Err(error) => {
            serial::write_fmt(format_args!(
                "WOLFOS_HPET_AP_TIMER_ERROR reason=invalid_hpet_table error={error:?}\n"
            ));
            return false;
        }
    };
    ACPI_BLOCK_ID.store(hpet.block_id, Ordering::Relaxed);
    ACPI_BASE.store(hpet.base, Ordering::Release);
    serial::write_fmt(format_args!(
        "WOLFOS_HPET_ACPI_OK base={:#x} block_id={:#010x} comparators={} vendor={:#06x} sequence={} min_tick={}\n",
        hpet.base,
        hpet.block_id,
        hpet.comparators(),
        hpet.vendor(),
        hpet.sequence,
        hpet.minimum_tick,
    ));
    true
}

fn fail(reason: &str) -> bool {
    REPORTED.store(true, Ordering::Release);
    serial::write_fmt(format_args!(
        "WOLFOS_HPET_AP_TIMER_ERROR reason={}\n",
        reason
    ));
    false
}

/// 32-bit accesses to the mapped register window.
#[derive(Clone, Copy)]
struct Hpet {
    va: u64,
}

impl Hpet {
    fn read(self, offset: usize) -> u32 {
        // SAFETY: `va` is the dedicated uncached mapping of the block's
        // page, and every offset used is an aligned register inside the
        // 1 KiB window (`hpet_timer_plan::timer_in_window`).
        unsafe { ((self.va + offset as u64) as *const u32).read_volatile() }
    }

    fn write(self, offset: usize, value: u32) {
        // SAFETY: as for `read`; only the BSP writes, with IF=0.
        unsafe { ((self.va + offset as u64) as *mut u32).write_volatile(value) }
    }

    fn counter(self) -> Option<u64> {
        for _ in 0..4 {
            let high = self.read(REG_COUNTER_HIGH);
            let low = self.read(REG_COUNTER_LOW);
            if let Some(value) = plan::join_counter(high, low, self.read(REG_COUNTER_HIGH)) {
                return Some(value);
            }
        }
        None
    }

    fn comparator(self, timer: usize) -> u64 {
        let high = self.read(plan::timer_comparator_high(timer));
        let low = self.read(plan::timer_comparator_low(timer));
        (u64::from(high) << 32) | u64::from(low)
    }

    /// High half first: with the interrupt disabled, no half-written value
    /// can raise one.
    fn set_comparator(self, timer: usize, value: u64) {
        self.write(plan::timer_comparator_high(timer), plan::high_half(value));
        self.write(plan::timer_comparator_low(timer), plan::low_half(value));
    }

    fn route(self, timer: usize) -> (u32, u32) {
        (
            self.read(plan::timer_fsb_address(timer)),
            self.read(plan::timer_fsb_data(timer)),
        )
    }

    fn set_route(self, timer: usize, (address, data): (u32, u32)) -> bool {
        self.write(plan::timer_fsb_address(timer), address);
        self.write(plan::timer_fsb_data(timer), data);
        self.route(timer) == (address, data)
    }

    fn set_config(self, timer: usize, config: u32) -> bool {
        self.write(plan::timer_config(timer), config);
        self.read(plan::timer_config(timer)) == config
    }
}

/// Neither in service nor requested at the calling CPU's own local APIC.
fn local_vector_idle() -> bool {
    let bank = 0x10 * usize::from(VECTOR / 32);
    let bit = 1u32 << (VECTOR % 32);
    // SAFETY: the shared UC xAPIC alias was mapped by `ap_ipi_smoke` before
    // any AP started; each CPU reads only its own local APIC through it.
    unsafe {
        ap_ipi_smoke::read(ISR_BASE + bank) & bit == 0
            && ap_ipi_smoke::read(IRR_BASE + bank) & bit == 0
    }
}

fn local_tpr_blocks() -> bool {
    // SAFETY: as for `local_vector_idle`.
    let tpr = unsafe { ap_ipi_smoke::read(TPR_OFFSET) };
    tpr & 0xf0 >= u32::from(VECTOR & 0xf0)
}

/// Installed by `interrupts::initialize_secondary` at `VECTOR`; runs on an
/// AP through its private IDT with IF=0 (interrupt gate).
pub extern "x86-interrupt" fn irq(_frame: InterruptStackFrame) {
    let va = HPET_VA.load(Ordering::Acquire);
    let now = if va == 0 { None } else { Hpet { va }.counter() };
    if now.is_none() {
        BAD_READ.fetch_add(1, Ordering::Relaxed);
    }
    match ap_ipi_smoke::ap_slot(ap_ipi_smoke::local_id()) {
        Some(index) if index < MAX_BOOT_CPUS => {
            if EXPECT.load(Ordering::Acquire) != index {
                WRONG_CPU.fetch_add(1, Ordering::Relaxed);
            }
            HITS[index].fetch_add(1, Ordering::Relaxed);
        }
        _ => {
            UNKNOWN_CPU.fetch_add(1, Ordering::Relaxed);
        }
    }
    let slot = CLAIMED.fetch_add(1, Ordering::AcqRel);
    if slot < LOG_SLOTS {
        LOG[slot].store(now.unwrap_or(0), Ordering::Relaxed);
    }
    // Publishes the hit and the log entry above to the BSP.
    ARRIVED.fetch_add(1, Ordering::Release);
    let (offset, value) = lapic_irq_layout::eoi_write();
    // SAFETY: a fixed FSB message made this vector in service on the
    // receiving CPU; exactly one local EOI precedes the IRETQ.
    unsafe { ap_ipi_smoke::write(offset, value) };
    EOIS.fetch_add(1, Ordering::Release);
}

/// AP only, from `ap_ipi_smoke::secondary_wait` with IF=0, its timer masked
/// and its SVR software-enabled. Returns with IF=0; the caller restores the
/// SVR and timer and publishes OFFLINE.
pub fn secondary_run(index: usize) -> bool {
    if index >= MAX_BOOT_CPUS {
        return false;
    }
    if x86_64::instructions::interrupts::are_enabled()
        || ap_ipi_smoke::ap_slot(ap_ipi_smoke::local_id()) != Some(index)
        || local_tpr_blocks()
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
        core::hint::spin_loop();
    }
    x86_64::instructions::interrupts::disable();
    IDLE[index].store(local_vector_idle(), Ordering::Release);
    DONE[index].store(true, Ordering::Release);
    true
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

fn mapper(hhdm: u64) -> Option<OffsetPageTable<'static>> {
    let (cr3_frame, _) = Cr3::read();
    let pml4_va = hhdm
        .checked_add(cr3_frame.start_address().as_u64())
        .and_then(|address| VirtAddr::try_new(address).ok())?;
    let hhdm_va = VirtAddr::try_new(hhdm).ok()?;
    // SAFETY: the active PML4 is permanently mapped by the HHDM; only the
    // BSP edits page tables while this proof runs.
    let pml4 = unsafe { &mut *pml4_va.as_mut_ptr::<PageTable>() };
    Some(unsafe { OffsetPageTable::new(pml4, hhdm_va) })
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
            "WOLFOS_HPET_AP_TIMER_ERROR reason=ap_evidence ap_lapic_idle={} ap_failed={} unexpected_ipi={} spurious={}\n",
            u8::from(ap_idle),
            u8::from(ap_failed),
            unexpected_ipi,
            spurious,
        ));
        return false;
    }
    for ap in aps {
        serial::write_fmt(format_args!(
            "WOLFOS_HPET_AP_TIMER_CPU index={} apic={} messages={}\n",
            ap.index,
            ap.apic,
            HITS[ap.index].load(Ordering::Acquire),
        ));
    }
    serial::write_fmt(format_args!(
        "WOLFOS_HPET_AP_TIMER_OK base={:#x} timer={} period_fs={} cpus={} aps={} vector={:#x} one_shot={} one_shot_max_late_us={} retarget_from={} retarget_to={} retarget_stale=0 periodic_cpu={} periodic_ticks={} periodic_early=0 after_stop=0 messages={} eoi={} early=0 wrong_cpu=0 unknown_cpu=0 bad_counter_read=0 spurious=0 unexpected_ipi=0 bsp_if=0 bsp_lapic_idle=1 ap_lapic_idle=1 restored=1 mapping_kept=1\n",
        summary.base,
        summary.timer,
        summary.period_fs,
        cpus.len(),
        ap_count,
        VECTOR,
        ap_count,
        summary.one_shot_max_late_us,
        summary.retarget_from,
        summary.retarget_to,
        summary.periodic_cpu,
        summary.periodic_ticks,
        summary.messages,
        summary.eois,
    ));
    true
}

/// What a successful run proved, for the final line.
struct Summary {
    base: u64,
    timer: usize,
    period_fs: u32,
    one_shot_max_late_us: u64,
    retarget_from: usize,
    retarget_to: usize,
    periodic_cpu: usize,
    periodic_ticks: usize,
    messages: usize,
    eois: u64,
}

/// What the proof found in the device and must put back.
struct Saved {
    general: u32,
    config: u32,
    comparator: u64,
    route: (u32, u32),
    svr: u32,
}

fn map_and_run(bsp_id: u32, hhdm: u64, entries: &[&Entry], aps: &[Ap]) -> Option<Summary> {
    if ap_ipi_smoke::local_id() != bsp_id {
        fail("bsp_identity_mismatch");
        return None;
    }
    if ACPI_TABLES.load(Ordering::Acquire) != 1 {
        fail("no_acpi_hpet_table");
        return None;
    }
    let base = ACPI_BASE.load(Ordering::Acquire);
    let Some(mut mapper) = mapper(hhdm) else {
        fail("invalid_cr3_or_hhdm");
        return None;
    };
    if let Err(reason) = map_device_page(&mut mapper, hhdm, entries, HPET_SLOT, base) {
        fail(reason);
        return None;
    }
    let hpet = Hpet { va: HPET_SLOT };
    let id = hpet.read(REG_ID);
    let period = hpet.read(REG_PERIOD);
    let caps = match decode_capabilities((u64::from(period) << 32) | u64::from(id)) {
        Ok(caps) => caps,
        Err(error) => {
            fail(error.label());
            return None;
        }
    };
    if id != ACPI_BLOCK_ID.load(Ordering::Relaxed) {
        fail("acpi_block_id_mismatch");
        return None;
    }
    let general = hpet.read(REG_CONFIG);
    if general & CONFIG_LEGACY != 0 {
        fail("legacy_replacement_active");
        return None;
    }
    let comparators = usize::from(caps.timers).min(MAX_TIMERS);
    let mut timer_caps = [TimerCaps {
        fsb: false,
        periodic: false,
        wide: false,
    }; MAX_TIMERS];
    for (timer, slot) in timer_caps.iter_mut().enumerate().take(comparators) {
        if plan::timer_in_window(timer) {
            *slot = plan::timer_caps(hpet.read(plan::timer_config(timer)));
        }
    }
    let timer = match plan::pick_fsb_timer(&timer_caps[..comparators]) {
        Ok(timer) => timer,
        Err(error) => {
            fail(error.reason());
            return None;
        }
    };
    let config = hpet.read(plan::timer_config(timer));
    if config & TN_ENABLE != 0 {
        fail("timer_in_use");
        return None;
    }
    let svr_offset = lapic_irq_layout::SPURIOUS_VECTOR_OFFSET;
    // SAFETY: the BSP reads only its own LAPIC through the shared UC alias
    // installed before the APs started.
    let svr = unsafe { ap_ipi_smoke::read(svr_offset) };
    let saved = Saved {
        general,
        config,
        comparator: hpet.comparator(timer),
        route: hpet.route(timer),
        svr,
    };
    HPET_VA.store(HPET_SLOT, Ordering::Release);

    // Software-enable the BSP's local APIC so that a message that reached
    // it would be latched in its IRR; IF stays 0, so it is never serviced.
    let mut programmed =
        match lapic_irq_layout::enabled_svr(saved.svr, ipi_layout::SPURIOUS_VECTOR, VECTOR) {
            Ok(enabled) => {
                // SAFETY: as above; the BSP writes only its own SVR, IF=0.
                unsafe { ap_ipi_smoke::write(svr_offset, enabled) };
                // SAFETY: as above.
                unsafe { ap_ipi_smoke::read(svr_offset) == enabled }
            }
            Err(_) => false,
        };
    programmed &= local_vector_idle();
    programmed &= hpet.set_config(timer, plan::one_shot_config(saved.config));
    if general & CONFIG_ENABLE == 0 {
        hpet.write(REG_CONFIG, general | CONFIG_ENABLE);
        programmed &= hpet.read(REG_CONFIG) == general | CONFIG_ENABLE;
    }
    programmed &= counter_runs(hpet);

    serial::write_fmt(format_args!(
        "WOLFOS_HPET_AP_TIMER_BEGIN base={:#x} timer={} comparators={} period_fs={} counter_was_running={} vector={:#x} cpus={} aps={} one_shot_us={} retarget_us={} period_us={} ticks={}\n",
        base,
        timer,
        comparators,
        caps.period_fs,
        u8::from(general & CONFIG_ENABLE != 0),
        VECTOR,
        aps.len() + 1,
        aps.len(),
        ONE_SHOT_US,
        RETARGET_US,
        PERIOD_US,
        TICKS,
    ));

    let evidence = if programmed {
        let evidence = phases(hpet, timer, &saved, caps.period_fs, aps);
        if evidence.is_none() && !REPORTED.load(Ordering::Acquire) {
            fail("step_failed_without_reason");
        }
        evidence
    } else {
        fail("programming_readback_mismatch");
        None
    };
    let bsp_idle = local_vector_idle();
    let restored = restore(hpet, timer, &saved);
    let evidence = evidence?;
    if !bsp_idle {
        fail("bsp_lapic_not_idle");
        return None;
    }
    if !restored {
        return None;
    }
    Some(Summary {
        base,
        timer,
        period_fs: caps.period_fs,
        one_shot_max_late_us: evidence.one_shot_max_late_us,
        retarget_from: evidence.retarget_from,
        retarget_to: evidence.retarget_to,
        periodic_cpu: evidence.periodic_cpu,
        periodic_ticks: evidence.periodic_ticks,
        messages: evidence.messages,
        eois: evidence.eois,
    })
}

fn counter_runs(hpet: Hpet) -> bool {
    let Some(first) = hpet.counter() else {
        return false;
    };
    for _ in 0..1_000_000u32 {
        match hpet.counter() {
            Some(now) if now != first => return true,
            Some(_) => core::hint::spin_loop(),
            None => return false,
        }
    }
    false
}

/// Put everything back and read it back. The period register cannot be
/// read, so it is cleared to 0, its reset value: in periodic mode without
/// `TN_SET_VALUE` a comparator write sets the period alone. The comparator
/// is then restored in one-shot mode, where a comparator write sets the
/// comparator and nothing else; the saved configuration comes last.
fn restore(hpet: Hpet, timer: usize, saved: &Saved) -> bool {
    let mut ok = hpet.set_config(timer, plan::periodic_rate_config(saved.config));
    hpet.set_comparator(timer, 0);
    ok &= hpet.set_config(timer, plan::one_shot_config(saved.config));
    hpet.set_comparator(timer, saved.comparator);
    ok &= hpet.comparator(timer) == saved.comparator;
    ok &= hpet.set_route(timer, saved.route);
    ok &= hpet.set_config(timer, saved.config);
    hpet.write(REG_CONFIG, saved.general);
    ok &= hpet.read(REG_CONFIG) == saved.general;
    let svr_offset = lapic_irq_layout::SPURIOUS_VECTOR_OFFSET;
    // SAFETY: the BSP writes only its own SVR, with IF=0.
    unsafe { ap_ipi_smoke::write(svr_offset, saved.svr) };
    // SAFETY: as above.
    ok &= unsafe { ap_ipi_smoke::read(svr_offset) } == saved.svr;
    if !ok {
        fail("restore_readback_mismatch");
    }
    ok
}

/// What the phases proved.
struct Evidence {
    one_shot_max_late_us: u64,
    retarget_from: usize,
    retarget_to: usize,
    periodic_cpu: usize,
    periodic_ticks: usize,
    messages: usize,
    eois: u64,
}

/// Wait until the counter reaches `deadline` or `ready` holds. `None` when
/// the counter cannot be read or stops advancing.
fn wait_until(hpet: Hpet, deadline: u64, mut ready: impl FnMut() -> bool) -> Option<bool> {
    for _ in 0..COUNTER_SPINS {
        if ready() {
            return Some(true);
        }
        if plan::at_or_after(hpet.counter()?, deadline) {
            return Some(ready());
        }
        core::hint::spin_loop();
    }
    None
}

fn settle(hpet: Hpet, ticks: u64) -> bool {
    let Some(now) = hpet.counter() else {
        return false;
    };
    wait_until(hpet, now.wrapping_add(ticks), || false).is_some()
}

fn arrived() -> usize {
    ARRIVED.load(Ordering::Acquire)
}

fn hits(ap: Ap) -> u64 {
    HITS[ap.index].load(Ordering::Acquire)
}

fn logged(slot: usize) -> Option<u64> {
    (slot < LOG_SLOTS).then(|| LOG[slot].load(Ordering::Relaxed))
}

/// Aim the comparator at `ap` and arm it `ticks` from now. Returns the
/// deadline.
fn arm_one_shot(hpet: Hpet, timer: usize, saved: &Saved, ap: Ap, ticks: u64) -> Option<u64> {
    let route = plan::fsb_message(ap.apic, VECTOR).ok()?;
    if !hpet.set_config(timer, plan::one_shot_config(saved.config)) || !hpet.set_route(timer, route)
    {
        return None;
    }
    EXPECT.store(ap.index, Ordering::Release);
    let deadline = hpet.counter()?.wrapping_add(ticks);
    hpet.set_comparator(timer, deadline);
    if hpet.comparator(timer) != deadline {
        return None;
    }
    hpet.set_config(timer, plan::enabled(plan::one_shot_config(saved.config)))
        .then_some(deadline)
}

fn disarm(hpet: Hpet, timer: usize, saved: &Saved) -> bool {
    hpet.set_config(timer, plan::one_shot_config(saved.config))
}

fn phases(hpet: Hpet, timer: usize, saved: &Saved, period_fs: u32, aps: &[Ap]) -> Option<Evidence> {
    let ticks = |microseconds| plan::ticks_for_us(microseconds, period_fs).ok();
    let late_limit = ticks(LATE_LIMIT_US)?;
    let settle_ticks = ticks(SETTLE_US)?;
    let mut max_late = 0;

    // One-shot: each AP in turn gets exactly one message, never early.
    for ap in aps {
        let before = arrived();
        let before_hits = hits(*ap);
        let Some(deadline) = arm_one_shot(hpet, timer, saved, *ap, ticks(ONE_SHOT_US)?) else {
            fail("one_shot_programming_failed");
            return None;
        };
        let landed = wait_until(hpet, deadline.wrapping_add(late_limit), || {
            arrived() > before
        });
        let stopped = settle(hpet, settle_ticks) && disarm(hpet, timer, saved);
        if landed != Some(true) {
            fail("one_shot_missing");
            return None;
        }
        if !stopped || arrived() != before + 1 || hits(*ap) != before_hits + 1 {
            fail("one_shot_not_exactly_once");
            return None;
        }
        let Some(arrival) = logged(before) else {
            fail("log_full");
            return None;
        };
        if !plan::at_or_after(arrival, deadline) {
            fail("one_shot_early");
            return None;
        }
        let late = arrival.wrapping_sub(deadline);
        if late > late_limit {
            fail("one_shot_late");
            return None;
        }
        max_late = max_late.max(plan::ticks_to_us(late, period_fs));
    }

    // Retarget: armed for the first AP, moved to the last before the
    // deadline; only the last AP may see it.
    let from = aps[0];
    let to = aps[aps.len() - 1];
    let before = arrived();
    let (from_hits, to_hits) = (hits(from), hits(to));
    let Some(deadline) = arm_one_shot(hpet, timer, saved, from, ticks(RETARGET_US)?) else {
        fail("retarget_programming_failed");
        return None;
    };
    let moved = disarm(hpet, timer, saved)
        && hpet.set_route(timer, plan::fsb_message(to.apic, VECTOR).ok()?)
        && {
            EXPECT.store(to.index, Ordering::Release);
            hpet.set_config(timer, plan::enabled(plan::one_shot_config(saved.config)))
        };
    let Some(after_move) = hpet.counter() else {
        fail("counter_unreadable");
        return None;
    };
    if !moved {
        fail("retarget_programming_failed");
        return None;
    }
    if plan::at_or_after(after_move, deadline) || arrived() != before {
        let _ = disarm(hpet, timer, saved);
        fail("retarget_slower_than_deadline");
        return None;
    }
    let landed = wait_until(hpet, deadline.wrapping_add(late_limit), || {
        arrived() > before
    });
    let stopped = settle(hpet, settle_ticks) && disarm(hpet, timer, saved);
    if landed != Some(true) {
        fail("retarget_missing");
        return None;
    }
    if !stopped || arrived() != before + 1 || hits(to) != to_hits + 1 || hits(from) != from_hits {
        fail("retarget_not_exactly_once_on_new_cpu");
        return None;
    }
    match logged(before) {
        Some(arrival) if plan::at_or_after(arrival, deadline) => {}
        Some(_) => {
            fail("retarget_early");
            return None;
        }
        None => {
            fail("log_full");
            return None;
        }
    }

    // Periodic on the second AP: first deadline written in one-shot mode,
    // then the period written in periodic mode without TN_SET_VALUE.
    let target = aps[1];
    let period = ticks(PERIOD_US)?;
    let before = arrived();
    let target_hits = hits(target);
    let route = plan::fsb_message(target.apic, VECTOR).ok()?;
    let mut armed =
        hpet.set_config(timer, plan::one_shot_config(saved.config)) && hpet.set_route(timer, route);
    EXPECT.store(target.index, Ordering::Release);
    let first = hpet.counter()?.wrapping_add(ticks(PERIODIC_LEAD_US)?);
    hpet.set_comparator(timer, first);
    armed &= hpet.comparator(timer) == first;
    armed &= hpet.set_config(timer, plan::periodic_rate_config(saved.config));
    hpet.set_comparator(timer, period);
    // The period write must not have moved the armed first deadline.
    armed &= hpet.comparator(timer) == first;
    armed &= hpet.set_config(
        timer,
        plan::enabled(plan::periodic_rate_config(saved.config)),
    );
    if !armed {
        let _ = disarm(hpet, timer, saved);
        fail("periodic_programming_failed");
        return None;
    }
    let horizon = first
        .wrapping_add(period.wrapping_mul(TICKS as u64))
        .wrapping_add(late_limit);
    let landed = wait_until(hpet, horizon, || arrived() >= before + TICKS);
    let stopped = disarm(hpet, timer, saved);
    if landed != Some(true) {
        fail("periodic_ticks_missing");
        return None;
    }
    // Anything sent before the disable lands within the settle period;
    // after that the count must not move.
    let settled = settle(hpet, settle_ticks);
    let after_stop = arrived();
    let quiet = settled && settle(hpet, settle_ticks + period.wrapping_mul(4));
    if !stopped || !quiet || arrived() != after_stop {
        fail("periodic_did_not_stop");
        return None;
    }
    let periodic_ticks = after_stop - before;
    if hits(target) != target_hits + periodic_ticks as u64 {
        fail("periodic_wrong_cpu");
        return None;
    }
    for k in 0..periodic_ticks.min(LOG_SLOTS.saturating_sub(before)) {
        let arrival = logged(before + k)?;
        if !plan::periodic_not_early(arrival, k as u64, first, period) {
            fail("periodic_early");
            return None;
        }
    }

    // Totals: every message landed on its expected CPU, was logged with a
    // readable counter, and was acknowledged exactly once.
    let messages = arrived();
    let eois = EOIS.load(Ordering::Acquire);
    let total_hits: u64 = HITS.iter().map(|count| count.load(Ordering::Acquire)).sum();
    if messages > LOG_SLOTS {
        fail("log_full");
        return None;
    }
    if WRONG_CPU.load(Ordering::Acquire) != 0
        || UNKNOWN_CPU.load(Ordering::Acquire) != 0
        || BAD_READ.load(Ordering::Acquire) != 0
        || total_hits != messages as u64
        || eois != messages as u64
    {
        serial::write_fmt(format_args!(
            "WOLFOS_HPET_AP_TIMER_ERROR reason=totals messages={} hits={} eoi={} wrong_cpu={} unknown_cpu={} bad_counter_read={}\n",
            messages,
            total_hits,
            eois,
            WRONG_CPU.load(Ordering::Acquire),
            UNKNOWN_CPU.load(Ordering::Acquire),
            BAD_READ.load(Ordering::Acquire),
        ));
        return None;
    }
    Some(Evidence {
        one_shot_max_late_us: max_late,
        retarget_from: from.index,
        retarget_to: to.index,
        periodic_cpu: target.index,
        periodic_ticks,
        messages,
        eois,
    })
}
