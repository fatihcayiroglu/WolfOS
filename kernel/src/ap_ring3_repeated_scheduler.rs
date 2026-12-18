//! Reuse the real SMP queue/one-use dispatch contract for user contexts.
//! Five hardware time slices per process; explicit peer placement policy
//! at each BSP-verified zero-active epoch. No reusing a CPU's kernel stack.
use super::*;
use core::sync::atomic::AtomicU64;
use crate::{smp_sched::{Sched, Pick, TaskWord, TaskState, SchedError}, steal_deque::StealDeque};

const ROUNDS: usize = 5;
const PROGRESS: usize = 0x158;
static DEQUES: [StealDeque; GUESTS] = [StealDeque::new(0), StealDeque::new(1)];
static TASKS: [TaskWord; GUESTS] = [const { TaskWord::new() }; GUESTS];
#[derive(Clone, Copy)]
struct Local { current: Option<Pick>, prior: [Option<Pick>; GUESTS] }
struct Locals(UnsafeCell<[Local; GUESTS]>);
// SAFETY: only each unique executing AP touches its Local slot.
unsafe impl Sync for Locals {}
static LOCAL: Locals = Locals(UnsafeCell::new([Local { current: None, prior: [None; GUESTS] }; GUESTS]));
struct SaveBank(UnsafeCell<[core::mem::MaybeUninit<KernelTrapFrame>; GUESTS]>);
struct FxBank(UnsafeCell<[fx::Image; GUESTS]>);
// SAFETY: a running claim exclusively owns its process slots. Capture is
// complete before preempted() Release, destination claims with Acquire,
// consumes and zeros both slots before the next user return.
unsafe impl Sync for SaveBank {}
unsafe impl Sync for FxBank {}
static FRAMES_SAVED: SaveBank = SaveBank(UnsafeCell::new([const { core::mem::MaybeUninit::uninit() }; GUESTS]));
static IMAGES: FxBank = FxBank(UnsafeCell::new([fx::Image([0; fx::BYTES]); GUESTS]));
static ARMED_ONCE: AtomicUsize = AtomicUsize::new(0);
static CAPTURES: AtomicUsize = AtomicUsize::new(0);
static OVERLAP_ROUND: AtomicUsize = AtomicUsize::new(0);
static RELEASE_ROUND: AtomicUsize = AtomicUsize::new(0);
static PUBLISHED: [AtomicUsize; GUESTS] = [const { AtomicUsize::new(0) }; GUESTS];
static RECEIVED: [AtomicUsize; GUESTS] = [const { AtomicUsize::new(0) }; GUESTS];
static TIMER_STARTS: [AtomicUsize; GUESTS] = [const { AtomicUsize::new(0) }; GUESTS];
static ACKS: [AtomicUsize; GUESTS] = [const { AtomicUsize::new(0) }; GUESTS];
static STALE_QUEUED: AtomicUsize = AtomicUsize::new(0);
static STALE_RUNNING: AtomicUsize = AtomicUsize::new(0);
static SCRUB_COUNT: AtomicUsize = AtomicUsize::new(0);
static FINAL_CPU: [AtomicUsize; GUESTS] = [const { AtomicUsize::new(usize::MAX) }; GUESTS];
static FINAL_SIG: [AtomicU64; GUESTS] = [const { AtomicU64::new(0) }; GUESTS];
struct Record {
    src: AtomicUsize, dst: AtomicUsize, rip: AtomicU64, flags: AtomicU64, sig: AtomicU64,
}
impl Record { const fn new() -> Self { Self { src: AtomicUsize::new(usize::MAX), dst: AtomicUsize::new(usize::MAX),
    rip: AtomicU64::new(0), flags: AtomicU64::new(0), sig: AtomicU64::new(0) } } }
static HISTORY: [[Record; GUESTS]; ROUNDS] = [const { [const { Record::new() }; GUESTS] }; ROUNDS];

fn scheduler() -> Sched<'static> { Sched::new(&DEQUES, &TASKS).unwrap_or_else(|_| fail_ap(81)) }
fn data_byte(p: Plan, slot: usize, at: usize) -> Option<u8> {
    ptr(p.hhdm, p.guests[slot].frames[4]).map(|ptr| unsafe { ptr.add(at).read_volatile() })
}
fn write_byte(p: Plan, slot: usize, at: usize, value: u8) -> bool {
    let Some(data) = ptr(p.hhdm, p.guests[slot].frames[4]) else { return false; };
    unsafe { data.add(at).write_volatile(value); }
    data_byte(p, slot, at) == Some(value)
}
pub(crate) fn initial_claim(cpu: usize) -> bool {
    let sched = scheduler();
    if cpu >= GUESTS || sched.admit(cpu, cpu).is_err() { return false; }
    let Ok(Some(pick)) = sched.pick(cpu) else { return false; };
    if pick.task() != cpu || pick.slices() != 0 || pick.migrated || pick.stolen { return false; }
    // SAFETY: initial AP entry exclusively owns this slot.
    unsafe { core::ptr::addr_of_mut!((*LOCAL.0.get())[cpu].current).write(Some(pick)); }
    true
}
fn capture_valid(p: Plan, slot: usize, frame: &KernelTrapFrame) -> bool {
    let flags = frame.hardware.rflags & !(1 << 16);
    let rip = frame.hardware.rip.checked_sub(p.base());
    let flags_ok = match rip {
        Some(v) if v == FIRST_RIP || v == FIRST_RIP+7 || v == FIRST_RIP+9 =>
            flags == 0x203 || flags == 0x246,
        Some(v) if v == FIRST_RIP+16 => flags == 0x246,
        _ => false,
    };
    flags_ok && data_byte(p, slot, 1) == Some(0) && data_byte(p, slot, PROGRESS) == Some(1)
}
fn claim_matches(sched: &Sched<'_>, cpu: usize, pick: Pick) -> bool {
    sched.state(pick.task()) == Ok(TaskState::Running { cpu, slices: pick.slices() })
}
fn start(cpu: usize) {
    if !timer::start_local() { fail_ap(82); }
    TIMER_STARTS[cpu].fetch_add(1, Ordering::Release);
}

pub(super) fn dispatch(p: Plan, cpu: usize, raw: *mut KernelTrapFrame, reason: u64,
                       frame: KernelTrapFrame, cs: u16, ss: u16, image: &mut fx::Image) -> *mut KernelTrapFrame {
    // SAFETY: dispatch validated CPU/GDT/TSS/raw stack; one live handler
    // per AP (IF=0). No peer ever dereferences the Local entry.
    let local = unsafe { &mut *core::ptr::addr_of_mut!((*LOCAL.0.get())[cpu]) };
    let Some(pick) = local.current else { fail_ap(83); };
    let sched = scheduler();
    let slot = pick.task();
    let completed = pick.slices() as usize;
    let bit = 1 << slot;
    if slot >= GUESTS || completed > ROUNDS || !claim_matches(&sched, cpu, pick)
        || cr3() != p.guests[slot].frames[6] || ACTIVE.load(Ordering::Acquire) & bit == 0
        || !image.expected(slot) || !common_frame(p, slot, &frame, cs, ss, completed == ROUNDS)
    { fail_ap(84); }
    if completed == 0 && reason == 0 {
        if frame.hardware.rip != p.base()+FIRST_RIP || frame.hardware.rflags != 3
            || data_byte(p, slot, 1) != Some(0) || data_byte(p, slot, PROGRESS) != Some(0)
            || ARMED_ONCE.fetch_or(bit, Ordering::AcqRel) & bit != 0
            || !fx::arm_ok(slot, image) { fail_ap(85); }
        start(cpu);
        let mut armed = frame;
        armed.hardware.rflags = 0x203;
        unsafe { raw.write(armed); }
        return raw;
    }
    if completed < ROUNDS {
        if reason != 1 || ARMED_ONCE.load(Ordering::Acquire) & bit == 0
            || !capture_valid(p, slot, &frame) || !timer::ack_local() { fail_ap(86); }
        ACKS[cpu].fetch_add(1, Ordering::Release);
        let round = completed + 1;
        let record = &HISTORY[completed][slot];
        if record.src.compare_exchange(usize::MAX, cpu, Ordering::AcqRel, Ordering::Acquire).is_err() {
            fail_ap(87);
        }
        record.rip.store(frame.hardware.rip, Ordering::Relaxed);
        record.flags.store(frame.hardware.rflags, Ordering::Relaxed);
        record.sig.store(image.signature(), Ordering::Relaxed);
        if completed == 0 {
            FIRST_VALUE[slot].store(usize::from(FIRST_NONCE[slot]), Ordering::Release);
            if PHASE[slot].compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire).is_err()
                || FIRST.fetch_or(bit, Ordering::AcqRel) & bit != 0 { fail_ap(88); }
        } else if PHASE[slot].load(Ordering::Acquire) != 1 { fail_ap(88); }
        // Both captures must happen before either source can leave.
        let seen = CAPTURES.fetch_add(1, Ordering::AcqRel);
        if seen == 2*round-1 {
            if ACTIVE.load(Ordering::Acquire) != BOTH || DONE.load(Ordering::Acquire) != 0 { fail_ap(89); }
            OVERLAP.store(true, Ordering::Release);
            OVERLAP_ROUND.store(round, Ordering::Release);
        } else if seen != 2*round-2 { fail_ap(89); }
        wait(|| OVERLAP_ROUND.load(Ordering::Acquire) >= round, 90);
        // Save before publication. All subsequent access follows the
        // dispatcher claim, not an unsynchronized process pointer.
        unsafe {
            core::ptr::addr_of_mut!((*FRAMES_SAVED.0.get())[slot]).write(core::mem::MaybeUninit::new(frame));
            core::ptr::copy_nonoverlapping(image, core::ptr::addr_of_mut!((*IMAGES.0.get())[slot]), 1);
        }
        install(p.boot);
        if ACTIVE.fetch_and(!bit, Ordering::AcqRel) & bit == 0
            || sched.preempted(cpu, &pick) != Ok(round as u32) { fail_ap(91); }
        local.current = None;
        local.prior[slot] = Some(pick);
        if sched.preempted(cpu, &pick) != Err(SchedError::WrongState) { fail_ap(92); }
        STALE_QUEUED.fetch_add(1, Ordering::Release);
        PUBLISHED[slot].store(round, Ordering::Release);
        wait(|| RELEASE_ROUND.load(Ordering::Acquire) >= round, 93);
        if cr3() != p.boot { fail_ap(94); }
        let Ok(Some(next)) = sched.steal_from(cpu, cpu ^ 1) else { fail_ap(95); };
        let peer = next.task();
        if peer != (slot ^ 1) || next.slices() as usize != round || !next.migrated || !next.stolen
            || next.last != cpu ^ 1 || !claim_matches(&sched, cpu, next) { fail_ap(96); }
        if let Some(stale) = local.prior[peer] {
            if sched.preempted(cpu, &stale) != Err(SchedError::WrongState) || !claim_matches(&sched, cpu, next) {
                fail_ap(97);
            }
            STALE_RUNNING.fetch_add(1, Ordering::Release);
        } else if round != 1 { fail_ap(97); }
        let peer_record = &HISTORY[completed][peer];
        if peer_record.src.load(Ordering::Acquire) != (cpu ^ 1)
            || peer_record.dst.compare_exchange(usize::MAX, cpu, Ordering::AcqRel, Ordering::Acquire).is_err()
        { fail_ap(98); }
        // SAFETY: preempted Release and exact-token claim Acquire protect
        // both by-value saved images until this sole owner consumes them.
        let bank = unsafe { core::ptr::addr_of_mut!((*FRAMES_SAVED.0.get())[peer]) };
        let mut saved = unsafe { (*bank).assume_init_read() };
        let fx_bank = unsafe { core::ptr::addr_of_mut!((*IMAGES.0.get())[peer]) };
        if !common_frame(p, peer, &saved, cs, ss, false) || !capture_valid(p, peer, &saved)
            || saved.hardware.rip != peer_record.rip.load(Ordering::Acquire)
            || saved.hardware.rflags != peer_record.flags.load(Ordering::Acquire)
            || !unsafe { &*fx_bank }.expected(peer)
            || unsafe { &*fx_bank }.signature() != peer_record.sig.load(Ordering::Acquire)
        { fail_ap(99); }
        unsafe {
            core::ptr::copy_nonoverlapping(fx_bank, image, 1);
            for i in 0..fx::BYTES { fx_bank.cast::<u8>().add(i).write_volatile(0); }
            for i in 0..SIZE { bank.cast::<u8>().add(i).write_volatile(0); }
            if (0..fx::BYTES).any(|i| fx_bank.cast::<u8>().add(i).read_volatile() != 0)
                || (0..SIZE).any(|i| bank.cast::<u8>().add(i).read_volatile() != 0) { fail_ap(100); }
        }
        SCRUB_COUNT.fetch_add(1, Ordering::Release);
        install(p.guests[peer].frames[6]);
        if ACTIVE.fetch_or(1 << peer, Ordering::AcqRel) & (1 << peer) != 0 { fail_ap(101); }
        saved.hardware.rflags &= !(1 << 16);
        if round == ROUNDS {
            if !timer::stopped_local() || !write_byte(p, peer, 1, 1) { fail_ap(102); }
        } else {
            // New quantum must prove fresh user work before the next IRQ.
            if !write_byte(p, peer, PROGRESS, 0) { fail_ap(103); }
        }
        local.current = Some(next);
        RECEIVED[peer].store(round, Ordering::Release);
        unsafe { raw.write(saved); }
        if round != ROUNDS { start(cpu); }
        return raw;
    }
    // Final syscall cannot be accepted before all five actual IRQ slices.
    if reason != 0 || RECEIVED[slot].load(Ordering::Acquire) != ROUNDS
        || frame.hardware.rip != p.base()+LAST_RIP || frame.hardware.rflags != 0x203
        || data_byte(p, slot, 1) != Some(1) || !timer::stopped_local()
        || image.signature() != HISTORY[ROUNDS-1][slot].sig.load(Ordering::Acquire)
        || PHASE[slot].compare_exchange(1, 2, Ordering::AcqRel, Ordering::Acquire).is_err() { fail_ap(104); }
    FINAL_CPU[slot].store(cpu, Ordering::Release);
    FINAL_SIG[slot].store(image.signature(), Ordering::Release);
    FINAL_VALUE[slot].store(usize::from(SECOND_NONCE[slot]), Ordering::Release);
    if slot == 1 {
        HELD.store(true, Ordering::Release);
        wait(|| RELEASE_HELD.load(Ordering::Acquire), 105);
        if cr3() != p.guests[slot].frames[6] { fail_ap(106); }
    }
    install(p.boot);
    if ACTIVE.fetch_and(!bit, Ordering::AcqRel) & bit == 0
        || !fx::restore_kernel(cpu, image) || sched.retire(cpu, &pick) != Ok((ROUNDS+1) as u32)
    { fail_ap(107); }
    local.current = None;
    if DONE.fetch_or(bit, Ordering::AcqRel) & bit != 0 { fail_ap(108); }
    crate::halt_forever()
}

pub(super) fn release_rounds(p: Plan) -> bool {
    let sched = scheduler();
    for round in 1..=ROUNDS {
        for _ in 0..SPINS {
            if ERROR.load(Ordering::Acquire) != 0 { return false; }
            if PUBLISHED.iter().all(|v| v.load(Ordering::Acquire) == round) { break; }
            core::hint::spin_loop();
        }
        if PUBLISHED.iter().any(|v| v.load(Ordering::Acquire) != round) || ACTIVE.load(Ordering::Acquire) != 0
            || FIRST.load(Ordering::Acquire) != BOTH || OVERLAP_ROUND.load(Ordering::Acquire) != round
            || DONE.load(Ordering::Acquire) != 0 || reap_allowed(p)
            || PHASE.iter().any(|x| x.load(Ordering::Acquire) != 1)
            || pmm::statistics().allocated_frames != p.before + TOTAL
            || (0..GUESTS).any(|s| sched.state(s) != Ok(TaskState::Queued { last: s ^ ((round-1)&1), slices: round as u32 })
                || sched.queued_on(s) != 1 || RECEIVED[s].load(Ordering::Acquire) != round-1)
        { return false; }
        serial::write_fmt(format_args!("WOLFOS_AP_RING3_REPEAT_GAP round={} queued=2 active=0 done=0 pinned=14 reap_refused=1\n", round));
        RELEASE_ROUND.store(round, Ordering::Release);
    }
    true
}

pub(super) fn verify_log(p: Plan) -> bool {
    let sched = scheduler();
    if RELEASE_ROUND.load(Ordering::Acquire) != ROUNDS
        || CAPTURES.load(Ordering::Acquire) != ROUNDS*GUESTS
        || STALE_QUEUED.load(Ordering::Acquire) != ROUNDS*GUESTS
        || STALE_RUNNING.load(Ordering::Acquire) != (ROUNDS-1)*GUESTS
        || SCRUB_COUNT.load(Ordering::Acquire) != ROUNDS*GUESTS
        || (0..GUESTS).any(|s| sched.state(s) != Ok(TaskState::Done { last: s^(ROUNDS&1), slices: (ROUNDS+1) as u32 })
            || sched.queued_on(s) != 0 || sched.pushed_on(s) != (ROUNDS+1) as u64
            || FINAL_CPU[s].load(Ordering::Acquire) != s^(ROUNDS&1)
            || ACKS[s].load(Ordering::Acquire) != ROUNDS || TIMER_STARTS[s].load(Ordering::Acquire) != ROUNDS
            || RECEIVED[s].load(Ordering::Acquire) != ROUNDS || FINAL_SIG[s].load(Ordering::Acquire) == 0)
    { return false; }
    for (i, row) in HISTORY.iter().enumerate() {
        for (s, r) in row.iter().enumerate() {
            let src = r.src.load(Ordering::Acquire);
            let dst = r.dst.load(Ordering::Acquire);
            let sig = r.sig.load(Ordering::Acquire);
            if src != s^(i&1) || dst != src^1 || sig != FINAL_SIG[s].load(Ordering::Acquire) { return false; }
            let flags = r.flags.load(Ordering::Acquire);
            serial::write_fmt(format_args!(
                "WOLFOS_AP_RING3_REPEAT_SLICE round={} slot={} src={} dst={} root={:#x} src_rsp0={:#x} dst_rsp0={:#x} sig={:#x} rip={:#x} irq_flags={:#x} resume_flags={:#x} progress=1 eoi=1 claim=1 scrubbed=1\n",
                i+1,s,p.guests[src].lapic,p.guests[dst].lapic,p.guests[s].frames[6],bounds(src).1,bounds(dst).1,sig,
                r.rip.load(Ordering::Acquire),flags,flags & !(1 << 16)));
        }
    }
    for s in 0..GUESTS {
        serial::write_fmt(format_args!("WOLFOS_AP_RING3_REPEAT_TERMINAL slot={} cpu={} sig={:#x} slices=5 gprs=15 xmm=16 x87=8 baseline=1 done=1\n",
            s,p.guests[FINAL_CPU[s].load(Ordering::Acquire)].lapic,FINAL_SIG[s].load(Ordering::Acquire)));
    }
    serial::write_line("WOLFOS_AP_RING3_REPEAT_SCHED rounds=5 timers=10 eois=10 migrations=10 voluntary=0 stale_queued=10 stale_running=8 slots_scrubbed=10 queue_empty=1");
    true
}
