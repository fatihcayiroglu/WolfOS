//! One native user blocks on its first INT80; the other runs three actual
//! xAPIC timer quanta. Only the BSP-authenticated completion epoch may
//! release the exact wait ticket. Both then retire on the opposite AP.
use super::*;
use super::sched_frames::{capture_valid, claim_matches, data_byte, write_byte, PROGRESS};
use core::sync::atomic::AtomicU64;
use crate::{smp_sched::{Sched, Pick, TaskWord, TaskState, SchedError}, steal_deque::StealDeque};

const TICKS: usize = 3;
static DEQUES: [StealDeque; GUESTS] = [StealDeque::new(0), StealDeque::new(1)];
static TASKS: [TaskWord; GUESTS] = [const { TaskWord::new() }; GUESTS];
struct Locals(UnsafeCell<[Option<Pick>; GUESTS]>);
// SAFETY: only the authenticated current AP touches its local slot.
unsafe impl Sync for Locals {}
static CURRENT: Locals = Locals(UnsafeCell::new([None; GUESTS]));
struct Bank(UnsafeCell<[core::mem::MaybeUninit<KernelTrapFrame>; GUESTS]>);
struct FxBank(UnsafeCell<[fx::Image; GUESTS]>);
// SAFETY: exact running claim owns the process's saved bank. The
// scheduler's release/acquire publication transfers that ownership.
unsafe impl Sync for Bank {}
unsafe impl Sync for FxBank {}
static BANK: Bank = Bank(UnsafeCell::new([const { core::mem::MaybeUninit::uninit() }; GUESTS]));
static FX: FxBank = FxBank(UnsafeCell::new([fx::Image([0; fx::BYTES]); GUESTS]));
static BLOCKED: AtomicBool = AtomicBool::new(false);
static RUNNING_ROUND: AtomicUsize = AtomicUsize::new(0);
static IDLE_CHECKED: AtomicUsize = AtomicUsize::new(0);
static PUBLISHED: AtomicUsize = AtomicUsize::new(0);
static RELEASE: AtomicUsize = AtomicUsize::new(0);
static WOKEN: AtomicBool = AtomicBool::new(false);
static ACKS: AtomicUsize = AtomicUsize::new(0);
static STARTS: AtomicUsize = AtomicUsize::new(0);
static SCRUBBED: AtomicUsize = AtomicUsize::new(0);
static STALE_WAKE: AtomicUsize = AtomicUsize::new(0);
static STALE_CLAIMS: AtomicUsize = AtomicUsize::new(0);
static BLOCK_SIG: AtomicU64 = AtomicU64::new(0);
static RIP: [AtomicU64; TICKS] = [const { AtomicU64::new(0) }; TICKS];
static FLAGS: [AtomicU64; TICKS] = [const { AtomicU64::new(0) }; TICKS];
static SIG: [AtomicU64; TICKS] = [const { AtomicU64::new(0) }; TICKS];
static FINAL_SIG: [AtomicU64; GUESTS] = [const { AtomicU64::new(0) }; GUESTS];

fn scheduler() -> Sched<'static> { Sched::new(&DEQUES, &TASKS).unwrap_or_else(|_| fail_ap(110)) }
fn set_current(cpu: usize, next: Option<Pick>) {
    unsafe { core::ptr::addr_of_mut!((*CURRENT.0.get())[cpu]).write(next); }
}
pub(crate) fn initial_claim(cpu: usize) -> bool {
    let sched = scheduler();
    if cpu >= GUESTS || sched.admit(cpu, cpu).is_err() { return false; }
    let Ok(Some(pick)) = sched.pick(cpu) else { return false; };
    if pick.task() != cpu || pick.slices() != 0 || pick.stolen || pick.migrated { return false; }
    set_current(cpu, Some(pick));
    true
}
fn save(slot: usize, frame: KernelTrapFrame, image: &fx::Image) {
    unsafe {
        core::ptr::addr_of_mut!((*BANK.0.get())[slot]).write(core::mem::MaybeUninit::new(frame));
        core::ptr::copy_nonoverlapping(image, core::ptr::addr_of_mut!((*FX.0.get())[slot]), 1);
    }
}
fn take(p: Plan, slot: usize, cs: u16, ss: u16, image: &mut fx::Image) -> KernelTrapFrame {
    let bank = unsafe { core::ptr::addr_of_mut!((*BANK.0.get())[slot]) };
    let saved = unsafe { (*bank).assume_init_read() };
    let fx_bank = unsafe { core::ptr::addr_of_mut!((*FX.0.get())[slot]) };
    let sig = if slot == 0 { BLOCK_SIG.load(Ordering::Acquire) }
        else { SIG[PUBLISHED.load(Ordering::Acquire)-1].load(Ordering::Acquire) };
    if !common_frame(p, slot, &saved, cs, ss, false)
        || !unsafe { &*fx_bank }.expected(slot) || unsafe { &*fx_bank }.signature() != sig
        || (slot == 0 && (saved.hardware.rip != p.base()+FIRST_RIP || saved.hardware.rflags != 3
            || data_byte(p, slot, PROGRESS) != Some(0)))
        || (slot == 1 && (!capture_valid(p, slot, &saved)
            || saved.hardware.rip != RIP[PUBLISHED.load(Ordering::Acquire)-1].load(Ordering::Acquire)
            || saved.hardware.rflags != FLAGS[PUBLISHED.load(Ordering::Acquire)-1].load(Ordering::Acquire)))
    { fail_ap(111); }
    unsafe {
        core::ptr::copy_nonoverlapping(fx_bank, image, 1);
        for i in 0..fx::BYTES { fx_bank.cast::<u8>().add(i).write_volatile(0); }
        for i in 0..SIZE { bank.cast::<u8>().add(i).write_volatile(0); }
        if (0..fx::BYTES).any(|i| fx_bank.cast::<u8>().add(i).read_volatile() != 0)
            || (0..SIZE).any(|i| bank.cast::<u8>().add(i).read_volatile() != 0) { fail_ap(112); }
    }
    SCRUBBED.fetch_add(1, Ordering::Release);
    saved
}
fn detach(p: Plan, slot: usize) {
    install(p.boot);
    if ACTIVE.fetch_and(!(1 << slot), Ordering::AcqRel) & (1 << slot) == 0 { fail_ap(113); }
}
fn attach(p: Plan, slot: usize) {
    install(p.guests[slot].frames[6]);
    if ACTIVE.fetch_or(1 << slot, Ordering::AcqRel) & (1 << slot) != 0 { fail_ap(114); }
}
fn start(round: usize) {
    RUNNING_ROUND.store(round, Ordering::Release);
    wait(|| IDLE_CHECKED.load(Ordering::Acquire) == round, 115);
    if !timer::start_local() { fail_ap(116); }
    STARTS.fetch_add(1, Ordering::Release);
}
fn finish_dispatch(p: Plan, cpu: usize, pick: Pick, raw: *mut KernelTrapFrame,
                   cs: u16, ss: u16, image: &mut fx::Image) -> *mut KernelTrapFrame {
    let slot = pick.task();
    let expected_slices = if slot == 0 { 1 } else { TICKS as u32 };
    if slot != cpu ^ 1 || pick.slices() != expected_slices || !pick.stolen || !pick.migrated
        || pick.last != cpu ^ 1 || !claim_matches(&scheduler(), cpu, pick)
        || cr3() != p.boot || !timer::stopped_local() { fail_ap(117); }
    let mut saved = take(p, slot, cs, ss, image);
    attach(p, slot);
    if !write_byte(p, slot, 1, 1) || !write_byte(p, slot, PROGRESS, 0) { fail_ap(118); }
    // Worker resumes from its saved IRQ; blocker returns once from its
    // waiting syscall. Both have IF enabled with all unused LVTs masked.
    saved.hardware.rflags = (saved.hardware.rflags & !(1 << 16)) | 0x200;
    set_current(cpu, Some(pick));
    unsafe { raw.write(saved); }
    raw
}
pub(super) fn dispatch(p: Plan, cpu: usize, raw: *mut KernelTrapFrame, reason: u64,
                       frame: KernelTrapFrame, cs: u16, ss: u16, image: &mut fx::Image) -> *mut KernelTrapFrame {
    let Some(pick) = (unsafe { core::ptr::addr_of!((*CURRENT.0.get())[cpu]).read() }) else { fail_ap(119); };
    let sched = scheduler();
    let slot = pick.task();
    if slot >= GUESTS || !claim_matches(&sched, cpu, pick) || cr3() != p.guests[slot].frames[6]
        || ACTIVE.load(Ordering::Acquire) & (1 << slot) == 0 || !image.expected(slot)
        || !common_frame(p, slot, &frame, cs, ss, pick.migrated) { fail_ap(120); }
    if pick.slices() == 0 && reason == 0 {
        if slot != cpu || frame.hardware.rip != p.base()+FIRST_RIP || frame.hardware.rflags != 3
            || data_byte(p, slot, 1) != Some(0) || data_byte(p, slot, PROGRESS) != Some(0)
            || !fx::arm_ok(slot, image) || PHASE[slot].compare_exchange(0,1,Ordering::AcqRel,Ordering::Acquire).is_err()
        { fail_ap(121); }
        FIRST_VALUE[slot].store(usize::from(FIRST_NONCE[slot]), Ordering::Release);
        let old = FIRST.fetch_or(1 << slot, Ordering::AcqRel);
        if old == (BOTH ^ (1 << slot)) {
            if ACTIVE.load(Ordering::Acquire) != BOTH { fail_ap(122); }
            OVERLAP.store(true, Ordering::Release);
        } else if old != 0 { fail_ap(122); }
        wait(|| OVERLAP.load(Ordering::Acquire), 123);
        if slot == 1 {
            wait(|| BLOCKED.load(Ordering::Acquire), 124);
            let mut armed = frame;
            armed.hardware.rflags = 0x203;
            unsafe { raw.write(armed); }
            start(1);
            return raw;
        }
        // This real INT80 is the blocking syscall. Do not arm a timer or
        // return to user until the exact wait is authenticated and woken.
        if !timer::prepare_stopped_local() { fail_ap(125); }
        BLOCK_SIG.store(image.signature(), Ordering::Release);
        save(0, frame, image);
        detach(p, 0);
        let Ok(ticket) = sched.block(0, &pick) else { fail_ap(126); };
        if ticket.completed_slices() != 1 || sched.block(0, &pick) != Err(SchedError::WrongState) { fail_ap(127); }
        STALE_CLAIMS.fetch_add(1, Ordering::Release);
        set_current(cpu, None);
        BLOCKED.store(true, Ordering::Release);
        for round in 1..=TICKS {
            wait(|| RUNNING_ROUND.load(Ordering::Acquire) == round, 128);
            if cr3() != p.boot || sched.state(0) != Ok(TaskState::Blocked { last: 0, slices: 1 })
                || sched.pick(0) != Ok(None) || sched.queued_on(0) != 0
                || ACTIVE.load(Ordering::Acquire) != 2 || data_byte(p, 0, PROGRESS) != Some(0)
                || data_byte(p, 0, 1) != Some(0) { fail_ap(129); }
            IDLE_CHECKED.store(round, Ordering::Release);
        }
        wait(|| RELEASE.load(Ordering::Acquire) == TICKS, 130);
        if ACKS.load(Ordering::Acquire) != TICKS || PUBLISHED.load(Ordering::Acquire) != TICKS
            || sched.state(0) != Ok(TaskState::Blocked { last: 0, slices: 1 })
            || sched.wake_blocked(0, ticket).is_err()
            || sched.wake_blocked(0, ticket) != Err(SchedError::WrongState)
            || sched.cancel_blocked(0, ticket) != Err(SchedError::WrongState)
            || sched.state(0) != Ok(TaskState::Queued { last: 0, slices: 1 })
            || sched.queued_on(0) != 1
        { fail_ap(131); }
        STALE_WAKE.store(2, Ordering::Release);
        WOKEN.store(true, Ordering::Release);
        let Ok(Some(next)) = sched.steal_from(0, 1) else { fail_ap(132); };
        return finish_dispatch(p, cpu, next, raw, cs, ss, image);
    }
    if !WOKEN.load(Ordering::Acquire) {
        let round = pick.slices() as usize + 1;
        if slot != 1 || cpu != 1 || round > TICKS || reason != 1
            || !capture_valid(p, slot, &frame) || !timer::ack_local()
            || IDLE_CHECKED.load(Ordering::Acquire) != round
            || sched.state(0) != Ok(TaskState::Blocked { last: 0, slices: 1 })
        { fail_ap(133); }
        RIP[round-1].store(frame.hardware.rip, Ordering::Relaxed);
        FLAGS[round-1].store(frame.hardware.rflags, Ordering::Relaxed);
        SIG[round-1].store(image.signature(), Ordering::Relaxed);
        ACKS.fetch_add(1, Ordering::Release);
        save(1, frame, image);
        detach(p, 1);
        if sched.preempted(1, &pick) != Ok(round as u32)
            || sched.preempted(1, &pick) != Err(SchedError::WrongState) { fail_ap(134); }
        STALE_CLAIMS.fetch_add(1, Ordering::Release);
        set_current(cpu, None);
        PUBLISHED.store(round, Ordering::Release);
        wait(|| RELEASE.load(Ordering::Acquire) >= round, 135);
        if round == TICKS {
            wait(|| WOKEN.load(Ordering::Acquire), 136);
            let Ok(Some(next)) = sched.steal_from(1, 0) else { fail_ap(137); };
            return finish_dispatch(p, cpu, next, raw, cs, ss, image);
        }
        let Ok(Some(next)) = sched.pick(1) else { fail_ap(138); };
        if next.task() != 1 || next.slices() as usize != round || next.migrated || next.stolen
            || sched.preempted(1, &pick) != Err(SchedError::WrongState) || !claim_matches(&sched,1,next)
        { fail_ap(139); }
        STALE_CLAIMS.fetch_add(1, Ordering::Release);
        let mut saved = take(p, 1, cs, ss, image);
        saved.hardware.rflags &= !(1 << 16);
        attach(p, 1);
        if !write_byte(p, 1, PROGRESS, 0) { fail_ap(140); }
        set_current(cpu, Some(next));
        unsafe { raw.write(saved); }
        start(round+1);
        return raw;
    }
    // Terminal INT80 on the other AP. Blocker's first user instruction
    // after wake and worker's previous actual timer work must be visible.
    if reason != 0 || slot != cpu ^ 1 || frame.hardware.rip != p.base()+LAST_RIP
        || frame.hardware.rflags != 0x203 || data_byte(p, slot, 1) != Some(1)
        || (slot == 0 && data_byte(p, slot, PROGRESS) != Some(1))
        || !timer::stopped_local() || PHASE[slot].compare_exchange(1,2,Ordering::AcqRel,Ordering::Acquire).is_err()
        || image.signature() != if slot == 0 { BLOCK_SIG.load(Ordering::Acquire) } else { SIG[TICKS-1].load(Ordering::Acquire) }
    { fail_ap(141); }
    FINAL_SIG[slot].store(image.signature(), Ordering::Release);
    FINAL_VALUE[slot].store(usize::from(SECOND_NONCE[slot]), Ordering::Release);
    if slot == 1 {
        HELD.store(true, Ordering::Release);
        wait(|| RELEASE_HELD.load(Ordering::Acquire), 142);
        if cr3() != p.guests[slot].frames[6] { fail_ap(143); }
    }
    detach(p,slot);
    if !fx::restore_kernel(cpu,image) || sched.retire(cpu,&pick) != Ok(if slot == 0 { 2 } else { 4 }) { fail_ap(144); }
    set_current(cpu, None);
    if DONE.fetch_or(1 << slot, Ordering::AcqRel) & (1 << slot) != 0 { fail_ap(145); }
    crate::halt_forever()
}
pub(super) fn release_rounds(p: Plan) -> bool {
    let sched = scheduler();
    for round in 1..=TICKS {
        for _ in 0..SPINS {
            if ERROR.load(Ordering::Acquire) != 0 { return false; }
            if PUBLISHED.load(Ordering::Acquire) == round { break; }
            core::hint::spin_loop();
        }
        if PUBLISHED.load(Ordering::Acquire) != round || !BLOCKED.load(Ordering::Acquire)
            || IDLE_CHECKED.load(Ordering::Acquire) != round || ACKS.load(Ordering::Acquire) != round
            || sched.state(0) != Ok(TaskState::Blocked { last: 0, slices: 1 })
            || sched.state(1) != Ok(TaskState::Queued { last: 1, slices: round as u32 })
            || sched.queued_on(0) != 0 || sched.queued_on(1) != 1
            || ACTIVE.load(Ordering::Acquire) != 0 || DONE.load(Ordering::Acquire) != 0
            || FIRST.load(Ordering::Acquire) != BOTH || !OVERLAP.load(Ordering::Acquire)
            || WOKEN.load(Ordering::Acquire) || data_byte(p,0,PROGRESS) != Some(0) || data_byte(p,0,1) != Some(0)
            || reap_allowed(p) || pmm::statistics().allocated_frames != p.before + TOTAL
        { return false; }
        if round == 1 {
            serial::write_fmt(format_args!("WOLFOS_AP_RING3_BLOCK_WAIT slot=0 cpu={} root={:#x} rsp0={:#x} sig={:#x} generation=1 syscall=1 timer=0\n",
                p.guests[0].lapic,p.guests[0].frames[6],bounds(0).1,BLOCK_SIG.load(Ordering::Acquire)));
        }
        let flags = FLAGS[round-1].load(Ordering::Acquire);
        serial::write_fmt(format_args!("WOLFOS_AP_RING3_BLOCK_TICK round={} cpu={} root={:#x} rsp0={:#x} sig={:#x} rip={:#x} irq_flags={:#x} resume_flags={:#x} progress=1 eoi=1 blocked=1 queued=1 idle_empty=1 active=0 pinned=14 reap_refused=1\n",
            round,p.guests[1].lapic,p.guests[1].frames[6],bounds(1).1,SIG[round-1].load(Ordering::Acquire),RIP[round-1].load(Ordering::Acquire),flags,flags & !(1 << 16)));
        RELEASE.store(round, Ordering::Release);
    }
    true
}
pub(super) fn verify_log(p: Plan) -> bool {
    let sched = scheduler();
    if !WOKEN.load(Ordering::Acquire) || STARTS.load(Ordering::Acquire) != TICKS
        || ACKS.load(Ordering::Acquire) != TICKS || RELEASE.load(Ordering::Acquire) != TICKS
        || SCRUBBED.load(Ordering::Acquire) != TICKS+1 || STALE_WAKE.load(Ordering::Acquire) != 2
        || STALE_CLAIMS.load(Ordering::Acquire) != 6
        || sched.state(0) != Ok(TaskState::Done { last: 1, slices: 2 })
        || sched.state(1) != Ok(TaskState::Done { last: 0, slices: 4 })
        || sched.queued_on(0) != 0 || sched.queued_on(1) != 0
        || sched.pushed_on(0) != 2 || sched.pushed_on(1) != 4
        || FINAL_SIG[0].load(Ordering::Acquire) != BLOCK_SIG.load(Ordering::Acquire)
        || SIG.iter().any(|s| s.load(Ordering::Acquire) != FINAL_SIG[1].load(Ordering::Acquire))
    { return false; }
    serial::write_fmt(format_args!("WOLFOS_AP_RING3_BLOCK_WAKE slot=0 cpu={} source={} destination={} generation=1 after_ticks=3 duplicate_denied=1 cancel_denied=1\n",
        p.guests[0].lapic,p.guests[0].lapic,p.guests[1].lapic));
    for slot in 0..2 {
        serial::write_fmt(format_args!("WOLFOS_AP_RING3_BLOCK_TERMINAL slot={} cpu={} root={:#x} rsp0={:#x} sig={:#x} gprs=15 xmm=16 x87=8 baseline=1 done=1\n",
            slot,p.guests[slot^1].lapic,p.guests[slot].frames[6],bounds(slot^1).1,FINAL_SIG[slot].load(Ordering::Acquire)));
    }
    serial::write_line("WOLFOS_AP_RING3_BLOCK_SCHED blocked=1 wakes=1 timers=3 eois=3 local_resumes=2 migrations=2 stale_claims=6 stale_wait_ops=2 slots_scrubbed=4 queue_empty=1");
    true
}
