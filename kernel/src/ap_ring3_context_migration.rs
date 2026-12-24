//! Trusted, syscall-triggered two-way user-context migration fixture.
//! No copied kernel call chain or source CPU RSP0 pointer survives the
//! transfer: only the 15 GPRs and architectural CPL3 IRET words move.
//! Both source APs physically depart their roots before either claims the
//! peer. BSP attempts reclamation in that zero-active, still-live gap.
use super::*;
use core::arch::global_asm;
use crate::kernel_trap_frame::{KernelTrapFrame, SavedGprs, TOTAL_FRAME_BYTES};

const FIRST_RIP: u64 = CODE + if cfg!(feature = "ap-ring3-fx-migration-smoke") { 0x129 } else { 0x62 };
const LAST_RIP: u64 = if cfg!(feature = "ap-ring3-repeated-scheduler-smoke") { FIRST_RIP + 0x1c }
    else if cfg!(feature = "ap-ring3-timer-migration-smoke") { FIRST_RIP + 0x15 } else { FIRST_RIP + 9 };
#[cfg(feature = "ap-ring3-repeated-scheduler-smoke")]
#[path = "ap_ring3_sched_frames.rs"]
mod sched_frames;
#[cfg(all(feature = "ap-ring3-repeated-scheduler-smoke", not(feature = "ap-ring3-blocking-scheduler-smoke")))]
#[path = "ap_ring3_repeated_scheduler.rs"]
mod repeated;
#[cfg(all(feature = "ap-ring3-repeated-scheduler-smoke", not(feature = "ap-ring3-blocking-scheduler-smoke")))]
pub(super) use repeated::initial_claim;
#[cfg(feature = "ap-ring3-blocking-scheduler-smoke")]
#[path = "ap_ring3_blocking_scheduler.rs"]
mod blocking;
#[cfg(feature = "ap-ring3-blocking-scheduler-smoke")]
pub(super) use blocking::initial_claim;
#[cfg(feature = "ap-ring3-fx-migration-smoke")]
#[path = "ap_ring3_fx_migration.rs"]
mod fx;
#[cfg(feature = "ap-ring3-fx-migration-smoke")]
pub(super) use fx::prepare_fx_cpu;
#[cfg(feature = "ap-ring3-timer-migration-smoke")]
#[path = "ap_ring3_timer_migration.rs"]
mod timer;
#[cfg(feature = "ap-ring3-timer-migration-smoke")]
pub(crate) use timer::{prepare_timer_bsp, timer_spurious, TIMER_VECTOR};
#[cfg(not(feature = "ap-ring3-timer-migration-smoke"))]
const FLAGS: u64 = 3; // reserved bit + CF; IF stays clear
const SIZE: usize = core::mem::size_of::<KernelTrapFrame>();
const _: () = assert!(SIZE == TOTAL_FRAME_BYTES && SIZE == 160);

global_asm!(
    ".section .text",
    ".global wolfos_ap_user_migration_int80",
    ".type wolfos_ap_user_migration_int80,@function",
    "wolfos_ap_user_migration_int80:",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi",
    "push rdi", "push rbp", "push r8", "push r9", "push r10",
    "push r11", "push r12", "push r13", "push r14", "push r15",
    "mov rdi, rsp", "xor esi, esi",
    "jmp .Lwolfos_user_migration_common",
    ".size wolfos_ap_user_migration_int80, .-wolfos_ap_user_migration_int80",
    ".global wolfos_ap_user_migration_timer",
    ".type wolfos_ap_user_migration_timer,@function",
    "wolfos_ap_user_migration_timer:",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi",
    "push rdi", "push rbp", "push r8", "push r9", "push r10",
    "push r11", "push r12", "push r13", "push r14", "push r15",
    "mov rdi, rsp", "mov esi, 1",
    ".Lwolfos_user_migration_common:",
    "and rsp, -16", "cld",
    ".if {fx_enabled}",
    // Aligned, fully initialized local scratch. Save before Rust can
    // touch any extended state. GPRs/flags have already been captured.
    "sub rsp, 512", "mov rdi, rsp", "xor eax, eax", "mov ecx, 64", "rep stosq",
    "mov rdx, rsp", "fxsave64 [rdx]", "lea rdi, [rsp + 512]",
    ".else", "xor edx, edx", ".endif",
    "call wolfos_ap_user_migration_dispatch",
    ".if {fx_enabled}",
    // Rust has replaced this local image with the claimed peer image.
    // Restore and scrub without any Rust call before IRET.
    "fxrstor64 [rsp]", "mov r11, rax", "mov rdi, rsp", "xor eax, eax", "mov ecx, 64",
    "rep stosq", "mov rax, r11",
    ".endif",
    "mov rsp, rax",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10",
    "pop r9", "pop r8", "pop rbp", "pop rdi", "pop rsi", "pop rdx",
    "pop rcx", "pop rbx", "pop rax", "iretq",
    ".size wolfos_ap_user_migration_timer, .-wolfos_ap_user_migration_timer",
    fx_enabled = const cfg!(feature = "ap-ring3-fx-migration-smoke") as u8,
);
unsafe extern "C" {
    fn wolfos_ap_user_migration_int80();
    #[cfg(feature = "ap-ring3-timer-migration-smoke")]
    fn wolfos_ap_user_migration_timer();
}
#[cfg(feature = "ap-ring3-timer-migration-smoke")]
pub(crate) fn timer_address() -> VirtAddr {
    VirtAddr::new(wolfos_ap_user_migration_timer as *const () as usize as u64)
}
pub(crate) fn migration_address() -> VirtAddr {
    VirtAddr::new(wolfos_ap_user_migration_int80 as *const () as usize as u64)
}
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-context-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
struct Saved(UnsafeCell<[core::mem::MaybeUninit<KernelTrapFrame>; GUESTS]>);
// SAFETY: each source owns exactly one slot until DETACHED release.
// No further writes; each destination reads its peer after acquire.
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-context-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
unsafe impl Sync for Saved {}
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-context-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
static SAVED: Saved = Saved(UnsafeCell::new([const { core::mem::MaybeUninit::uninit() }; GUESTS]));
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-context-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
static DETACHED: AtomicUsize = AtomicUsize::new(0);
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-context-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
static CLAIMED: AtomicUsize = AtomicUsize::new(0);
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-context-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
static ARRIVED: AtomicUsize = AtomicUsize::new(0);
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-context-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
static GAP_RELEASE: AtomicBool = AtomicBool::new(false);
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-context-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
static FINAL_CPU: [AtomicUsize; GUESTS] = [const { AtomicUsize::new(usize::MAX) }; GUESTS];
fn tag(slot: usize) -> u64 { 0x5100_0000 + u64::from(FIRST_NONCE[slot]) * 256 }
fn expected(slot: usize) -> SavedGprs {
    let t = tag(slot);
    SavedGprs { rax:t+1, rbx:t+2, rcx:t+3, rdx:t+4, rsi:t+5, rdi:t+6,
        rbp:t+7, r8:t+8, r9:t+9, r10:t+10, r11:t+11, r12:t+12,
        r13:t+13, r14:t+14, r15:t+15 }
}
pub(super) fn stack_ok(p: Plan, slot: usize) -> bool {
    ptr(p.hhdm, p.guests[slot].frames[5]).is_some_and(|page| unsafe {
        page.add(PAGE as usize - 8).cast::<u64>().read_volatile() == tag(slot) + 16
    })
}
fn common_frame(p: Plan, slot: usize, raw: &KernelTrapFrame, cs: u16, ss: u16, terminal: bool) -> bool {
    raw.hardware.cs == u64::from(cs) && raw.hardware.ss == u64::from(ss)
        && raw.hardware.rsp == p.base() + STACK + PAGE - 8
        && raw.registers == expected(slot) && stack_ok(p, slot)
        && nonce(p, slot) == Some(if terminal { SECOND_NONCE[slot] } else { FIRST_NONCE[slot] })
}
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-context-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
fn valid_frame(p: Plan, slot: usize, raw: &KernelTrapFrame, cs: u16, ss: u16, terminal: bool) -> bool {
    if !common_frame(p, slot, raw, cs, ss, terminal) { return false; }
    #[cfg(feature = "ap-ring3-timer-migration-smoke")]
    { if terminal {
        raw.hardware.rip == p.base() + LAST_RIP && raw.hardware.rflags == 0x203
            && timer::terminal_ok(p, slot)
    } else { timer::capture_valid(p, slot, raw) } }
    #[cfg(not(feature = "ap-ring3-timer-migration-smoke"))]
    { raw.hardware.rip == p.base() + if terminal { LAST_RIP } else { FIRST_RIP }
        && raw.hardware.rflags == FLAGS }
}
fn wait(pred: impl Fn() -> bool, stage: usize) {
    for _ in 0..SPINS {
        if pred() { return; }
        if ERROR.load(Ordering::Acquire) != 0 { fail_ap(stage); }
        core::hint::spin_loop();
    }
    fail_ap(stage)
}
fn install(root: u64) {
    // SAFETY: selected private root or permanent boot root was audited
    // and is pinned. PCID disabled, no global private user leaves.
    unsafe { asm!("mov cr3, {}", in(reg) root, options(nostack, preserves_flags)); }
    if cr3() != root { fail_ap(30); }
}

#[unsafe(no_mangle)]
extern "C" fn wolfos_ap_user_migration_dispatch(raw: *mut KernelTrapFrame, reason: u64, scratch: *mut u8) -> *mut KernelTrapFrame {
    let Some(p) = plan() else { fail_ap(31); };
    let Some(cpu) = p.guests.iter().position(|g| g.lapic == lapic()) else { fail_ap(32); };
    let Some((cs, ss, rsp0)) = interrupts::ap_ring3_cpu_state(p.guests[cpu].index) else { fail_ap(33); };
    if !local_ok() || !guard_ok(cpu) || CS::get_reg().0 != 8
        || raw as u64 != rsp0 - SIZE as u64 || (raw as usize) & 15 != 0
    { fail_ap(34); }
    // SAFETY: exact current CPU's validated RSP0 hardware+assembly frame.
    // Copy by value; no reference into source RSP0 stack ever escapes.
    let frame = unsafe { raw.read() };
    #[cfg(feature = "ap-ring3-fx-migration-smoke")]
    let fx_image = {
        let ptr = scratch.cast::<fx::Image>();
        if !fx::valid_pointer(raw, ptr) || (ptr as u64) < bounds(cpu).0 + 512 {
            fail_ap(71);
        }
        // SAFETY: assembly allocated, aligned and initialized this
        // exact disjoint scratch on the current AP's validated stack.
        unsafe { &mut *ptr }
    };
    #[cfg(not(feature = "ap-ring3-fx-migration-smoke"))]
    if !scratch.is_null() { fail_ap(71); }
    #[cfg(feature = "ap-ring3-blocking-scheduler-smoke")]
    return blocking::dispatch(p, cpu, raw, reason, frame, cs, ss, fx_image);
    #[cfg(all(feature = "ap-ring3-repeated-scheduler-smoke", not(feature = "ap-ring3-blocking-scheduler-smoke")))]
    return repeated::dispatch(p, cpu, raw, reason, frame, cs, ss, fx_image);

    #[cfg(not(feature = "ap-ring3-repeated-scheduler-smoke"))]
    {
    let peer = cpu ^ 1;
    let terminal = CLAIMED.load(Ordering::Acquire) & (1 << peer) != 0;
    let slot = if terminal { peer } else { cpu };
    let bit = 1 << slot;
    if cr3() != p.guests[slot].frames[6] || ACTIVE.load(Ordering::Acquire) & bit == 0
        || PHASE[slot].load(Ordering::Acquire) != usize::from(terminal)
    { fail_ap(35); }
    #[cfg(feature = "ap-ring3-timer-migration-smoke")]
    {
        if !terminal && reason == 0 {
            // Setup syscall only authorizes the timer and changes IF.
            // It does not publish, detach, claim or resume a peer.
            if !common_frame(p, slot, &frame, cs, ss, false) || FIRST.load(Ordering::Acquire) & bit != 0
                || !timer::arm(p, slot, &frame) { fail_ap(61); }
            #[cfg(feature = "ap-ring3-fx-migration-smoke")]
            if !fx::arm_ok(slot, fx_image) { fail_ap(72); }
            let mut armed = frame;
            armed.hardware.rflags = 0x203;
            unsafe { raw.write(armed); }
            return raw;
        }
        if reason != u64::from(!terminal) { fail_ap(62); }
        if !terminal && !timer::capture(p, slot, &frame) { fail_ap(63); }
    }
    #[cfg(not(feature = "ap-ring3-timer-migration-smoke"))]
    if reason != 0 { fail_ap(62); }
    if !valid_frame(p, slot, &frame, cs, ss, terminal) { fail_ap(35); }
    if !terminal {
        #[cfg(feature = "ap-ring3-fx-migration-smoke")]
        if !fx::capture(slot, fx_image) { fail_ap(73); }
        FIRST_VALUE[slot].store(usize::from(FIRST_NONCE[slot]), Ordering::Release);
        if PHASE[slot].compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire).is_err() { fail_ap(36); }
        let prior = FIRST.fetch_or(bit, Ordering::AcqRel);
        if prior & bit != 0 { fail_ap(37); }
        // Only the last arrival can release the initial overlap barrier.
        if prior == (BOTH ^ bit) {
            if ACTIVE.load(Ordering::Acquire) != BOTH || nonce(p, 0) != Some(FIRST_NONCE[0])
                || nonce(p, 1) != Some(FIRST_NONCE[1]) { fail_ap(52); }
            OVERLAP.store(true, Ordering::Release);
        }
        wait(|| OVERLAP.load(Ordering::Acquire), 38);
        unsafe { (*SAVED.0.get())[slot].write(frame); }
        install(p.boot);
        if ACTIVE.fetch_and(!bit, Ordering::AcqRel) & bit == 0 { fail_ap(39); }
        if DETACHED.fetch_or(bit, Ordering::AcqRel) & bit != 0 { fail_ap(40); }
        // Do not enter a peer until BSP attested the zero-active gap.
        wait(|| GAP_RELEASE.load(Ordering::Acquire), 41);
        if DETACHED.load(Ordering::Acquire) != BOTH || cr3() != p.boot { fail_ap(42); }
        let peer_bit = 1 << peer;
        if CLAIMED.fetch_or(peer_bit, Ordering::AcqRel) & peer_bit != 0 { fail_ap(43); }
        // Acquire of DETACHED establishes the peer's immutable frame.
        let saved = unsafe { (*SAVED.0.get())[peer].assume_init_read() };
        if !valid_frame(p, peer, &saved, cs, ss, false)
            || PHASE[peer].load(Ordering::Acquire) != 1
        { fail_ap(44); }
        install(p.guests[peer].frames[6]);
        if ACTIVE.fetch_or(peer_bit, Ordering::AcqRel) & peer_bit != 0 { fail_ap(45); }
        // Only the timer flavor rewrites the frame before release.
        #[cfg(feature = "ap-ring3-timer-migration-smoke")]
        let mut saved = saved;
        #[cfg(feature = "ap-ring3-timer-migration-smoke")]
        if !timer::release_peer(p, peer, &mut saved) { fail_ap(64); }
        #[cfg(feature = "ap-ring3-fx-migration-smoke")]
        if !fx::restore(peer, fx_image) { fail_ap(74); }
        // The destination has its own stack and loaded TSS. Only the
        // architectural user frame is restored; the local Rust call
        // chain returns normally to the assembly entry on this CPU.
        unsafe { raw.write(saved); }
        if ARRIVED.fetch_or(peer_bit, Ordering::AcqRel) & peer_bit != 0 { fail_ap(46); }
        return raw;
    }
    // Actual next syscall has same registers, flags, user stack word
    // and post-IRET RIP on the OTHER AP. No source could have resumed.
    if !GAP_RELEASE.load(Ordering::Acquire) || ARRIVED.load(Ordering::Acquire) & bit == 0
        || PHASE[slot].compare_exchange(1, 2, Ordering::AcqRel, Ordering::Acquire).is_err()
    { fail_ap(47); }
    #[cfg(feature = "ap-ring3-fx-migration-smoke")]
    if !fx::terminal(slot, fx_image) { fail_ap(75); }
    FINAL_CPU[slot].store(cpu, Ordering::Release);
    FINAL_VALUE[slot].store(usize::from(SECOND_NONCE[slot]), Ordering::Release);
    if slot == 1 {
        HELD.store(true, Ordering::Release);
        wait(|| RELEASE_HELD.load(Ordering::Acquire), 48);
        if cr3() != p.guests[slot].frames[6] { fail_ap(49); }
    }
    install(p.boot);
    if ACTIVE.fetch_and(!bit, Ordering::AcqRel) & bit == 0 { fail_ap(50); }
    #[cfg(feature = "ap-ring3-fx-migration-smoke")]
    if !fx::restore_kernel(cpu, fx_image) { fail_ap(76); }
    if DONE.fetch_or(bit, Ordering::AcqRel) & bit != 0 { fail_ap(51); }
    crate::halt_forever()
    }
}

#[cfg(feature = "ap-ring3-blocking-scheduler-smoke")]
pub(super) fn release_gap(p: Plan) -> bool { blocking::release_rounds(p) }
#[cfg(all(feature = "ap-ring3-repeated-scheduler-smoke", not(feature = "ap-ring3-blocking-scheduler-smoke")))]
pub(super) fn release_gap(p: Plan) -> bool { repeated::release_rounds(p) }
#[cfg(not(feature = "ap-ring3-repeated-scheduler-smoke"))]
pub(super) fn release_gap(p: Plan) -> bool {
    for _ in 0..SPINS {
        if ERROR.load(Ordering::Acquire) != 0 { return false; }
        if DETACHED.load(Ordering::Acquire) == BOTH { break; }
        core::hint::spin_loop();
    }
    if DETACHED.load(Ordering::Acquire) != BOTH || ACTIVE.load(Ordering::Acquire) != 0
        || DONE.load(Ordering::Acquire) != 0 || CLAIMED.load(Ordering::Acquire) != 0
        || FIRST.load(Ordering::Acquire) != BOTH || !OVERLAP.load(Ordering::Acquire)
        || PHASE.iter().any(|x| x.load(Ordering::Acquire) != 1)
        || reap_allowed(p) || pmm::statistics().allocated_frames != p.before + TOTAL
    { return false; }
    #[cfg(feature = "ap-ring3-timer-migration-smoke")]
    {
        if !timer::gap_ok() { return false; }
        #[cfg(feature = "ap-ring3-fx-migration-smoke")]
        if !fx::gap_ok() { return false; }
        serial::write_line("WOLFOS_AP_RING3_TIMER_MIGRATE_IRQS armed=2 irq=2 eoi=2 stopped=2 voluntary_migrations=0");
    }
    serial::write_line("WOLFOS_AP_RING3_MIGRATE_GAP detached=2 active=0 claimed=0 done=0 pinned=14 reap_refused=1");
    GAP_RELEASE.store(true, Ordering::Release);
    true
}
#[cfg(feature = "ap-ring3-blocking-scheduler-smoke")]
pub(super) fn verify_and_log(p: Plan) -> bool { blocking::verify_log(p) }
#[cfg(all(feature = "ap-ring3-repeated-scheduler-smoke", not(feature = "ap-ring3-blocking-scheduler-smoke")))]
pub(super) fn verify_and_log(p: Plan) -> bool { repeated::verify_log(p) }
#[cfg(not(feature = "ap-ring3-repeated-scheduler-smoke"))]
pub(super) fn verify_and_log(p: Plan) -> bool {
    if !GAP_RELEASE.load(Ordering::Acquire) || DETACHED.load(Ordering::Acquire) != BOTH
        || CLAIMED.load(Ordering::Acquire) != BOTH || ARRIVED.load(Ordering::Acquire) != BOTH
        || (0..GUESTS).any(|s| FINAL_CPU[s].load(Ordering::Acquire) != (s ^ 1))
    { return false; }
    #[cfg(feature = "ap-ring3-fx-migration-smoke")]
    if !fx::verify_log() { return false; }
    for s in 0..GUESTS {
        let dst = FINAL_CPU[s].load(Ordering::Acquire);
        #[cfg(feature = "ap-ring3-timer-migration-smoke")]
        {
            let (rip, flags) = timer::evidence(s);
            serial::write_fmt(format_args!(
                "WOLFOS_AP_RING3_TIMER_MIGRATE_CONTEXT slot={} src={} dst={} root={:#x} src_rsp0={:#x} dst_rsp0={:#x} gprs=15 irq_flags={:#x} resume_flags={:#x} final_flags=0x203 stack_word={:#x} saved_rip={:#x} final_rip={:#x} user_rsp={:#x} claims=1 resumed=1\n",
                s,p.guests[s].lapic,p.guests[dst].lapic,p.guests[s].frames[6],bounds(s).1,bounds(dst).1,
                flags,flags & !(1 << 16),tag(s)+16,rip,p.base()+LAST_RIP,p.base()+STACK+PAGE-8));
        }
        #[cfg(not(feature = "ap-ring3-timer-migration-smoke"))]
        serial::write_fmt(format_args!(
            "WOLFOS_AP_RING3_MIGRATE_CONTEXT slot={} src={} dst={} root={:#x} src_rsp0={:#x} dst_rsp0={:#x} gprs=15 flags=0x3 stack_word={:#x} saved_rip={:#x} final_rip={:#x} user_rsp={:#x} claims=1 resumed=1\n",
            s,p.guests[s].lapic,p.guests[dst].lapic,p.guests[s].frames[6],bounds(s).1,bounds(dst).1,
            tag(s)+16,p.base()+FIRST_RIP,p.base()+LAST_RIP,p.base()+STACK+PAGE-8));
    }
    true
}
