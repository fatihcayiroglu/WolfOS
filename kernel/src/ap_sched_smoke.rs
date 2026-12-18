//! QEMU-only proof of a preemptive SMP scheduler with work stealing.
//!
//! Six kernel tasks, each one real Rust function on its own 16 KiB stack
//! with its own x87/SSE image, never yield. Every application processor
//! runs a coordinator loop that asks `smp_sched` for its next task: its own
//! oldest queued task first (round robin), else the oldest task queued on
//! another CPU. The AP arms its own one-shot local APIC timer and enters
//! the task. The timer interrupt captures the task's full interrupt frame
//! on the task's stack, saves the task's x87/SSE image, and returns to the
//! AP's coordinator through a per-AP escape stack. The coordinator gives
//! the task back to the scheduler, which queues it on that AP. Another AP
//! that steals it restores the same image and returns into the same
//! captured frame with IRETQ, so the task continues mid-loop on a new CPU.
//! The BSP only prepares the tasks and checks the result; it runs none.
//!
//! AP 1 admits every task and runs one slice of each before the other APs
//! start, so every steal after that moves a preempted context. Each AP
//! waits after its first slice until every AP has run one, so a slow vCPU
//! still gets work. The tasks are retired after six slices each; their
//! last frame stays parked on its stack.
//! Task 0 blocks after its first timer IRQ. The seeder runs its remaining
//! slices while that input frame and task progress stay frozen. A second
//! AP wakes task 0 once and an AP other than the seeder resumes it.
//!
//! Each task checks, with interrupts off, that the scheduler names the CPU
//! it is on as its owner, that its XMM0 tag and stack cookie survived each
//! move, and publishes its iteration count and running digest; the BSP
//! recomputes the digest from the count, so a lost or repeated step shows.
//!
//! Proof boundary: CPL0 tasks only, one shared kernel CR3, no user mode,
//! FS/GS or XSAVE state, fixed stacks that live forever, and retirement by
//! the scheduler instead of task exit. QEMU evidence, not physical hardware.

use core::arch::{asm, x86_64::__cpuid};
use core::cell::UnsafeCell;
use core::mem::size_of;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use limine::mp::MpInfo;
use x86_64::instructions::segmentation::{CS, SS, Segment};

use crate::{
    ap_ipi_smoke, ap_irq_migrate_entry, context_switch,
    kernel_trap_frame::{HardwareReturnFrame, KernelTrapFrame, SavedGprs, validate_kernel_resume},
    lapic_irq_layout, lapic_timer_layout, lapic_timer_plan,
    migrating_stack_contract::{self, STACK_BYTES},
    serial,
    smp_sched::{Pick, Sched, SchedError, TaskState, TaskWord, WaitTicket},
    steal_deque::StealDeque,
};

pub const TIMER_VECTOR: u8 = 0xe4;
/// Highest vCPU count the proof accepts (the BSP and seven APs).
const MAX_CPUS: usize = 8;
const TASKS: usize = 6;
const SLICES: u32 = 6;
/// AP 1 admits the tasks and seeds their first slices.
const SEEDER: usize = 1;
const WAKER: usize = 2;
const PARK_TASK: usize = 0;
const PARK_AFTER_SLICES: u32 = 1;
const COUNT: u32 = 262_144;
const DIVISOR: u32 = 16;
const WAIT_SPINS: usize = 100_000_000;
/// The BSP's wait for every task: many short slices on up to five vCPUs
/// under TCG. The validator's QEMU timeout bounds the run as well.
const RUN_WAITS: usize = 40;
const ESCAPE_BYTES: usize = 8192;
const CANARY: u64 = 0x5343_4845_445f_4341;
const COOKIE: u64 = 0x5441_534b_5f4c_4f43;
const XMM_TAG: u64 = 0x7a3c_5e19_0b44_d200;
const XMM0_OFFSET: usize = 160;
/// Busy work per published step, with interrupts enabled.
const SPIN_PER_STEP: u32 = 32;
const CR0_MP: u64 = 1 << 1;
const CR0_EM: u64 = 1 << 2;
const CR0_TS: u64 = 1 << 3;
const CR4_OSFXSR: u64 = 1 << 9;
const CR4_OSXMMEXCPT: u64 = 1 << 10;

// Error bits, one per kind of failure.
const BAD_OWNER: u64 = 1 << 0;
const BAD_XMM: u64 = 1 << 1;
const BAD_COOKIE: u64 = 1 << 2;
const BAD_FRAME: u64 = 1 << 3;
const BAD_TIMER: u64 = 1 << 4;
const BAD_CLAIM: u64 = 1 << 5;
const BAD_RESUME: u64 = 1 << 6;
const BAD_SCHED: u64 = 1 << 7;
const BAD_ESCAPE: u64 = 1 << 8;
const BAD_FX: u64 = 1 << 9;
const BAD_WAIT: u64 = 1 << 10;
const BAD_BLOCK: u64 = 1 << 11;

#[repr(align(16))]
struct Stack<const N: usize>([u8; N]);

struct TaskStacks(UnsafeCell<[Stack<STACK_BYTES>; TASKS]>);
// SAFETY: a task's stack is used by exactly one CPU at a time: the one the
// scheduler's state word names as running it. Stacks are never freed and
// are mapped at the same address on every AP.
unsafe impl Sync for TaskStacks {}
static TASK_STACKS: TaskStacks =
    TaskStacks(UnsafeCell::new([const { Stack([0; STACK_BYTES]) }; TASKS]));

struct EscapeStacks(UnsafeCell<[Stack<ESCAPE_BYTES>; MAX_CPUS]>);
// SAFETY: each AP uses only the escape stack of its own MP index.
unsafe impl Sync for EscapeStacks {}
static ESCAPE: EscapeStacks =
    EscapeStacks(UnsafeCell::new([const { Stack([0; ESCAPE_BYTES]) }; MAX_CPUS]));

/// Saved RSP cells: coordinator and escape per CPU, written only by that
/// CPU; the initial task RSPs are written by the BSP before GO.
struct RspCells(UnsafeCell<([usize; MAX_CPUS], [usize; MAX_CPUS], [usize; TASKS])>);
// SAFETY: see above; every cell has exactly one writer at a time.
unsafe impl Sync for RspCells {}
static RSP: RspCells = RspCells(UnsafeCell::new(([0; MAX_CPUS], [0; MAX_CPUS], [0; TASKS])));

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct FxImage([u8; 512]);
/// Each task's x87/SSE image, then each CPU's own image while it runs a task.
struct FxBank(UnsafeCell<([FxImage; TASKS], [FxImage; MAX_CPUS])>);
// SAFETY: a task image is used only by the CPU running that task; a CPU
// image only by that CPU.
unsafe impl Sync for FxBank {}
static FX: FxBank = FxBank(UnsafeCell::new((
    [const { FxImage([0; 512]) }; TASKS],
    [const { FxImage([0; 512]) }; MAX_CPUS],
)));
static FX_INIT: [AtomicBool; TASKS] = [const { AtomicBool::new(false) }; TASKS];
/// Per CPU: CR0, CR4 and the timer divide register to put back.
struct Controls(UnsafeCell<[(u64, u64, u32); MAX_CPUS]>);
unsafe impl Sync for Controls {}
static CONTROLS: Controls = Controls(UnsafeCell::new([(0, 0, 0); MAX_CPUS]));

static DEQUES: [StealDeque; MAX_CPUS] = [
    StealDeque::new(0), StealDeque::new(1), StealDeque::new(2), StealDeque::new(3),
    StealDeque::new(4), StealDeque::new(5), StealDeque::new(6), StealDeque::new(7),
];
static WORDS: [TaskWord; TASKS] = [const { TaskWord::new() }; TASKS];
/// CPUs in this run, published by the BSP before GO.
static CPUS: AtomicUsize = AtomicUsize::new(0);

// Per task.
static CAPTURED: [AtomicUsize; TASKS] = [const { AtomicUsize::new(0) }; TASKS];
/// MP index + 1 of the CPU the coordinator let run the task, or 0.
static OWNER: [AtomicUsize; TASKS] = [const { AtomicUsize::new(0) }; TASKS];
static STARTS: [AtomicU64; TASKS] = [const { AtomicU64::new(0) }; TASKS];
static ITER: [AtomicU64; TASKS] = [const { AtomicU64::new(0) }; TASKS];
static ACC: [AtomicU64; TASKS] = [const { AtomicU64::new(0) }; TASKS];
/// CPU changes the task itself saw, and the CPUs it ran on (bit mask).
static HOPS: [AtomicU64; TASKS] = [const { AtomicU64::new(0) }; TASKS];
static SEEN_ON: [AtomicU64; TASKS] = [const { AtomicU64::new(0) }; TASKS];
static PREEMPTS: [AtomicU64; TASKS] = [const { AtomicU64::new(0) }; TASKS];

#[derive(Clone, Copy)]
struct ParkedSnapshot {
    address: usize,
    frame: KernelTrapFrame,
    iterations: u64,
    digest: u64,
    timer_irqs: u64,
    ticket: WaitTicket,
}

struct ParkedCell(UnsafeCell<Option<ParkedSnapshot>>);
// SAFETY: the seeder writes this once before publishing SEEDED. All
// readers acquire SEEDED and read only the immutable snapshot.
unsafe impl Sync for ParkedCell {}
static PARKED: ParkedCell = ParkedCell(UnsafeCell::new(None));
static PARKED_IRQS: AtomicU64 = AtomicU64::new(0);
static RESUMED_ON: AtomicUsize = AtomicUsize::new(0);

// Per CPU.
static CURRENT: [AtomicUsize; MAX_CPUS] = [const { AtomicUsize::new(0) }; MAX_CPUS];
static ACTIVE: [AtomicBool; MAX_CPUS] = [const { AtomicBool::new(false) }; MAX_CPUS];
static TIMER_IRQS: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
static RAN: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
static STEALS: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
static MIGRATIONS: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
static EMPTY: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
static READY: [AtomicBool; MAX_CPUS] = [const { AtomicBool::new(false) }; MAX_CPUS];
static FINISHED: [AtomicBool; MAX_CPUS] = [const { AtomicBool::new(false) }; MAX_CPUS];
static FAILED: [AtomicBool; MAX_CPUS] = [const { AtomicBool::new(false) }; MAX_CPUS];

static ERRORS: AtomicU64 = AtomicU64::new(0);
// A previous dispatch is written by its exclusive owner before it queues
// or blocks the task, then read by the CPU that claims the next dispatch.
struct PreviousPicks(UnsafeCell<[Option<Pick>; TASKS]>);
// SAFETY: the scheduler's release/acquire claim transfer serializes access
// to each cell and no reader keeps a reference after giving the task back.
unsafe impl Sync for PreviousPicks {}
static PREVIOUS: PreviousPicks = PreviousPicks(UnsafeCell::new([None; TASKS]));
static STALE_REJECTED: AtomicU64 = AtomicU64::new(0);
static RETIRED: AtomicUsize = AtomicUsize::new(0);
static SEEDED: AtomicBool = AtomicBool::new(false);
/// APs that have run their first slice after seeding.
static FIRST: AtomicUsize = AtomicUsize::new(0);
static GO: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);

fn bad(bit: u64) {
    ERRORS.fetch_or(bit, Ordering::AcqRel);
}

fn sched() -> Option<Sched<'static>> {
    let cpus = CPUS.load(Ordering::Acquire);
    if cpus == 0 || cpus > MAX_CPUS {
        return None;
    }
    Sched::new(&DEQUES[..cpus], &WORDS).ok()
}

fn stack_bottom(task: usize) -> usize {
    let raw = unsafe { core::ptr::addr_of_mut!((*TASK_STACKS.0.get())[task]) };
    raw.cast::<u8>() as usize
}
fn stack_top(task: usize) -> usize {
    stack_bottom(task) + STACK_BYTES
}
fn escape_bottom(cpu: usize) -> usize {
    let raw = unsafe { core::ptr::addr_of_mut!((*ESCAPE.0.get())[cpu]) };
    raw.cast::<u8>() as usize
}

const fn tag(task: usize) -> u64 {
    XMM_TAG ^ task as u64
}

const fn seed(task: usize) -> u64 {
    0x5eed_0000_0000_0001 ^ (task as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

const fn step(acc: u64, iter: u64) -> u64 {
    (acc ^ iter).rotate_left(13).wrapping_mul(0xbf58_476d_1ce4_e5b9)
}

fn digest(task: usize, iters: u64) -> u64 {
    let mut acc = seed(task);
    let mut i = 0;
    while i < iters {
        i += 1;
        acc = step(acc, i);
    }
    acc
}

fn this_cpu() -> Option<usize> {
    ap_ipi_smoke::ap_slot(ap_ipi_smoke::local_id()).filter(|&cpu| cpu < MAX_CPUS)
}

unsafe fn fxsave(image: *mut FxImage) {
    unsafe { asm!("fxsave64 [{}]", in(reg) image, options(nostack)); }
}
unsafe fn fxrstor(image: *const FxImage) {
    unsafe { asm!("fxrstor64 [{}]", in(reg) image, options(nostack)); }
}
fn xmm_low(image: *const FxImage) -> u64 {
    unsafe { image.cast::<u8>().add(XMM0_OFFSET).cast::<u64>().read_unaligned() }
}

/// Save this CPU's own x87/SSE state and controls, then load the task's
/// image (a copy of this CPU's state the first time the task runs).
fn fx_enter(cpu: usize, task: usize) -> bool {
    let f = __cpuid(1);
    let need = (1 << 24) | (1 << 25) | (1 << 26);
    if f.edx & need != need {
        return false;
    }
    unsafe {
        let cr0: u64;
        let cr4: u64;
        asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack));
        asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack));
        asm!("mov cr0, {}", in(reg) ((cr0 | CR0_MP) & !(CR0_EM | CR0_TS)), options(nostack));
        asm!("mov cr4, {}", in(reg) (cr4 | CR4_OSFXSR | CR4_OSXMMEXCPT), options(nostack));
        (*CONTROLS.0.get())[cpu].0 = cr0;
        (*CONTROLS.0.get())[cpu].1 = cr4;
        let bank = FX.0.get();
        let own = core::ptr::addr_of_mut!((*bank).1[cpu]);
        fxsave(own);
        let image = core::ptr::addr_of_mut!((*bank).0[task]);
        if !FX_INIT[task].load(Ordering::Acquire) {
            core::ptr::copy_nonoverlapping(own, image, 1);
            FX_INIT[task].store(true, Ordering::Release);
        }
        fxrstor(image);
    }
    true
}

fn fx_leave(cpu: usize) {
    unsafe {
        let bank = FX.0.get();
        fxrstor(core::ptr::addr_of!((*bank).1[cpu]));
        let (cr0, cr4, _) = (*CONTROLS.0.get())[cpu];
        asm!("mov cr4, {}", in(reg) cr4, options(nostack));
        asm!("mov cr0, {}", in(reg) cr0, options(nostack));
    }
}

fn stop_local_timer() -> bool {
    let lvt = unsafe { ap_ipi_smoke::read(lapic_timer_layout::LVT_TIMER_OFFSET) };
    unsafe {
        ap_ipi_smoke::write(lapic_timer_layout::LVT_TIMER_OFFSET, lvt | lapic_timer_layout::LVT_MASKED);
        ap_ipi_smoke::write(lapic_timer_layout::INITIAL_COUNT_OFFSET, 0);
        ap_ipi_smoke::read(lapic_timer_layout::INITIAL_COUNT_OFFSET) == 0
            && ap_ipi_smoke::read(lapic_timer_layout::LVT_TIMER_OFFSET) & lapic_timer_layout::LVT_MASKED != 0
    }
}

/// Entered by IRETQ onto this CPU's escape stack with IF=0; switches back
/// to the coordinator that entered the task. Never returns.
extern "C" fn escape() -> ! {
    let Some(cpu) = this_cpu() else { crate::halt_forever() };
    if x86_64::instructions::interrupts::are_enabled() {
        bad(BAD_ESCAPE);
        crate::halt_forever();
    }
    unsafe {
        let cells = RSP.0.get();
        context_switch::switch_raw(
            core::ptr::addr_of_mut!((*cells).1[cpu]),
            core::ptr::addr_of!((*cells).0[cpu]),
        );
    }
    crate::halt_forever()
}

/// A fake interrupt frame that IRETQs into `escape` on `cpu`'s stack.
fn escape_frame(cpu: usize) -> Option<usize> {
    let low = escape_bottom(cpu);
    let high = low + ESCAPE_BYTES;
    let cs = CS::get_reg().0;
    let ss = SS::get_reg().0;
    if low & 15 != 0 || cs == 0 || cs & 3 != 0 || ss == 0 || ss & 3 != 0 {
        return None;
    }
    let addr = high - 8 - size_of::<KernelTrapFrame>();
    let frame = KernelTrapFrame {
        registers: SavedGprs::default(),
        hardware: HardwareReturnFrame {
            rip: escape as *const () as usize as u64,
            cs: cs as u64,
            rflags: 0x2,
            rsp: (high - 8) as u64,
            ss: ss as u64,
        },
    };
    unsafe {
        (addr as *mut KernelTrapFrame).write(frame);
        ((high - 8) as *mut u64).write(0);
    }
    Some(addr)
}

fn frame_ok(task: usize, frame: usize) -> bool {
    let low = stack_bottom(task);
    let high = stack_top(task);
    frame >= low + 512
        && frame.checked_add(size_of::<KernelTrapFrame>()).is_some_and(|end| end <= high)
        && unsafe {
            validate_kernel_resume(
                frame as u64, low as u64, high as u64, CS::get_reg().0,
                &*(frame as *const KernelTrapFrame),
            )
            .is_ok()
        }
}

fn parked_snapshot() -> Option<ParkedSnapshot> {
    if !SEEDED.load(Ordering::Acquire) {
        return None;
    }
    // SAFETY: the acquire above observes the seeder's one write.
    unsafe { *PARKED.0.get() }
}

fn record_parked(ticket: WaitTicket) -> bool {
    let address = CAPTURED[PARK_TASK].load(Ordering::Acquire);
    if !frame_ok(PARK_TASK, address) {
        return false;
    }
    // SAFETY: the seeder validated the saved frame and has yet to publish
    // SEEDED. No other AP can claim the blocked task.
    unsafe {
        *PARKED.0.get() = Some(ParkedSnapshot {
            address,
            frame: (address as *const KernelTrapFrame).read(),
            iterations: ITER[PARK_TASK].load(Ordering::Acquire),
            digest: ACC[PARK_TASK].load(Ordering::Acquire),
            timer_irqs: TIMER_IRQS[SEEDER].load(Ordering::Acquire),
            ticket,
        });
    }
    true
}

/// The caller owns the task or is the only AP allowed to wake it.
fn matches_parked(snapshot: ParkedSnapshot) -> bool {
    let address = CAPTURED[PARK_TASK].load(Ordering::Acquire);
    if address != snapshot.address || !frame_ok(PARK_TASK, address) {
        return false;
    }
    // SAFETY: the checked frame cannot change under either caller.
    let frame = unsafe { (address as *const KernelTrapFrame).read() };
    frame == snapshot.frame
        && ITER[PARK_TASK].load(Ordering::Acquire) == snapshot.iterations
        && ACC[PARK_TASK].load(Ordering::Acquire) == snapshot.digest
        && PREEMPTS[PARK_TASK].load(Ordering::Acquire) == u64::from(PARK_AFTER_SLICES)
}

fn wake_parked(sched: &Sched<'_>) -> bool {
    let Some(snapshot) = parked_snapshot() else { return false; };
    let irqs_while_blocked = TIMER_IRQS[SEEDER].load(Ordering::Acquire).checked_sub(snapshot.timer_irqs);
    if irqs_while_blocked != Some((TASKS - 1) as u64)
        || sched.state(PARK_TASK) != Ok(TaskState::Blocked { last: SEEDER, slices: PARK_AFTER_SLICES })
        || OWNER[PARK_TASK].load(Ordering::Acquire) != 0
        || !matches_parked(snapshot)
        || sched.wake_blocked(WAKER, snapshot.ticket).is_err()
        || sched.wake_blocked(WAKER, snapshot.ticket) != Err(SchedError::WrongState)
        || sched.cancel_blocked(WAKER, snapshot.ticket) != Err(SchedError::WrongState)
    {
        return false;
    }
    PARKED_IRQS.store((TASKS - 1) as u64, Ordering::Release);
    true
}

#[repr(C)]
struct Local {
    cookie: u64,
    iter: u64,
    acc: u64,
    last_cpu: usize,
}

/// The task body. It never yields: only the local timer takes the CPU
/// away. Its task index comes from the coordinator that first entered it.
extern "C" fn worker() -> ! {
    let Some(cpu) = this_cpu() else { crate::halt_forever() };
    let Some(task) = CURRENT[cpu].load(Ordering::Acquire).checked_sub(1).filter(|&t| t < TASKS) else {
        bad(BAD_RESUME);
        crate::halt_forever();
    };
    STARTS[task].fetch_add(1, Ordering::Relaxed);
    let mut local = Local { cookie: COOKIE ^ task as u64, iter: 0, acc: seed(task), last_cpu: usize::MAX };
    let ptr = core::ptr::addr_of_mut!(local);
    unsafe { asm!("movq xmm0, {}", in(reg) tag(task), options(nostack, preserves_flags)); }
    // Entered by a plain stack switch with IF=0; every later entry is an
    // IRETQ into a frame the timer captured, with IF=1.
    x86_64::instructions::interrupts::enable();
    loop {
        let (iter, acc) = unsafe {
            (core::ptr::read_volatile(core::ptr::addr_of!((*ptr).iter)) + 1,
             core::ptr::read_volatile(core::ptr::addr_of!((*ptr).acc)))
        };
        let next = step(acc, iter);
        let mut spin = 0u32;
        while spin < SPIN_PER_STEP {
            spin = core::hint::black_box(spin + 1);
        }
        x86_64::instructions::interrupts::disable();
        // With IF=0 this CPU cannot lose the task until the next sti.
        let here = this_cpu().unwrap_or(MAX_CPUS);
        if OWNER[task].load(Ordering::Acquire) != here + 1 {
            bad(BAD_OWNER);
        }
        let last = unsafe { core::ptr::read_volatile(core::ptr::addr_of!((*ptr).last_cpu)) };
        if here != last {
            let live: u64;
            unsafe { asm!("movq {}, xmm0", out(reg) live, options(nostack, preserves_flags)); }
            if live != tag(task) {
                bad(BAD_XMM);
            }
            if unsafe { core::ptr::read_volatile(core::ptr::addr_of!((*ptr).cookie)) } != COOKIE ^ task as u64 {
                bad(BAD_COOKIE);
            }
            if last != usize::MAX {
                HOPS[task].fetch_add(1, Ordering::Relaxed);
            }
            if here < 64 {
                SEEN_ON[task].fetch_or(1 << here, Ordering::Relaxed);
            }
            unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!((*ptr).last_cpu), here); }
        }
        unsafe {
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*ptr).iter), iter);
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*ptr).acc), next);
        }
        ACC[task].store(next, Ordering::Relaxed);
        ITER[task].store(iter, Ordering::Release);
        x86_64::instructions::interrupts::enable();
    }
}

/// The AP-local timer interrupt, after the entry assembly saved all 15
/// GPRs on the task's stack. Saves the task's x87/SSE image and returns
/// into this CPU's escape frame instead of the task.
#[unsafe(no_mangle)]
pub extern "C" fn wolfos_ap_migrate_timer_irq_dispatch(frame: *const KernelTrapFrame) -> *const KernelTrapFrame {
    let Some(cpu) = this_cpu() else {
        bad(BAD_TIMER);
        unsafe { ap_ipi_smoke::write(lapic_irq_layout::EOI_OFFSET, 0); }
        return frame;
    };
    TIMER_IRQS[cpu].fetch_add(1, Ordering::Relaxed);
    let stopped = stop_local_timer();
    let mut next = frame;
    let task = CURRENT[cpu].load(Ordering::Acquire).checked_sub(1).filter(|&t| t < TASKS);
    let escape_to = unsafe { (*RSP.0.get()).1[cpu] };
    match task {
        Some(task) if ACTIVE[cpu].swap(false, Ordering::AcqRel) && stopped && escape_to != 0 => {
            if !frame_ok(task, frame as usize) {
                bad(BAD_FRAME);
            } else {
                unsafe {
                    let bank = FX.0.get();
                    let image = core::ptr::addr_of_mut!((*bank).0[task]);
                    fxsave(image);
                    if xmm_low(image) != tag(task) {
                        bad(BAD_XMM);
                    }
                    fxrstor(core::ptr::addr_of!((*bank).1[cpu]));
                }
                PREEMPTS[task].fetch_add(1, Ordering::Relaxed);
                CAPTURED[task].store(frame as usize, Ordering::Release);
                next = escape_to as *const KernelTrapFrame;
            }
        }
        _ => bad(BAD_TIMER),
    }
    unsafe { ap_ipi_smoke::write(lapic_irq_layout::EOI_OFFSET, 0); }
    // On failure `next` is the task's own frame: it keeps running, the
    // coordinator never returns and the BSP reports the error bits.
    next
}

/// Run one slice of `pick` on `cpu`, IF=0 on entry and exit.
fn run_slice(cpu: usize, pick: &Pick) -> bool {
    let task = pick.task();
    if OWNER[task].compare_exchange(0, cpu + 1, Ordering::AcqRel, Ordering::Acquire).is_err() {
        bad(BAD_CLAIM);
        return false;
    }
    let resume = if pick.slices() == 0 {
        None
    } else {
        let saved = CAPTURED[task].load(Ordering::Acquire);
        if saved == 0 || !frame_ok(task, saved) {
            bad(BAD_RESUME);
            return false;
        }
        Some(saved)
    };
    if !fx_enter(cpu, task) {
        bad(BAD_FX);
        return false;
    }
    let Some(fake) = escape_frame(cpu) else {
        fx_leave(cpu);
        bad(BAD_ESCAPE);
        return false;
    };
    let Ok(plan) = lapic_timer_plan::one_shot_timer_plan(TIMER_VECTOR, DIVISOR, COUNT) else {
        fx_leave(cpu);
        bad(BAD_TIMER);
        return false;
    };
    let irqs = TIMER_IRQS[cpu].load(Ordering::Acquire);
    let iters = ITER[task].load(Ordering::Acquire);
    CURRENT[cpu].store(task + 1, Ordering::Release);
    unsafe {
        (*RSP.0.get()).1[cpu] = fake;
        (*CONTROLS.0.get())[cpu].2 = ap_ipi_smoke::read(lapic_timer_layout::DIVIDE_CONFIG_OFFSET);
        for op in plan.preparation {
            ap_ipi_smoke::write(op.offset, op.value);
        }
        ap_ipi_smoke::write(plan.arm.offset, plan.arm.value);
    }
    ACTIVE[cpu].store(true, Ordering::Release);
    unsafe {
        ap_ipi_smoke::write(plan.start.offset, plan.start.value);
        let cells = RSP.0.get();
        match resume {
            None => context_switch::switch_raw(
                core::ptr::addr_of_mut!((*cells).0[cpu]),
                core::ptr::addr_of!((*cells).2[task]),
            ),
            Some(saved) => ap_irq_migrate_entry::resume_saved_irq(
                core::ptr::addr_of_mut!((*cells).0[cpu]),
                saved as *const KernelTrapFrame,
            ),
        }
    }
    // Back from escape(): the timer took the task away on this CPU.
    x86_64::instructions::interrupts::disable();
    let stopped = stop_local_timer();
    unsafe {
        ap_ipi_smoke::write(lapic_timer_layout::DIVIDE_CONFIG_OFFSET, (*CONTROLS.0.get())[cpu].2);
    }
    fx_leave(cpu);
    CURRENT[cpu].store(0, Ordering::Release);
    let mut good = true;
    if !stopped || ACTIVE[cpu].load(Ordering::Acquire) || TIMER_IRQS[cpu].load(Ordering::Acquire) != irqs + 1 {
        bad(BAD_TIMER);
        good = false;
    }
    if !frame_ok(task, CAPTURED[task].load(Ordering::Acquire)) {
        bad(BAD_FRAME);
        good = false;
    }
    if ITER[task].load(Ordering::Acquire) == iters {
        // The tick came before the task's first step on this CPU.
        EMPTY[cpu].fetch_add(1, Ordering::Relaxed);
    }
    if OWNER[task].compare_exchange(cpu + 1, 0, Ordering::AcqRel, Ordering::Acquire).is_err() {
        bad(BAD_CLAIM);
        good = false;
    }
    RAN[cpu].fetch_add(1, Ordering::Release);
    good
}

/// Pick, run and give back one task. Some(true) when a slice ran.
fn one_slice(cpu: usize, sched: &Sched<'_>) -> Option<bool> {
    let pick = match sched.pick(cpu) {
        Ok(Some(pick)) => pick,
        Ok(None) => return Some(false),
        Err(_) => {
            bad(BAD_SCHED);
            return None;
        }
    };
    STEALS[cpu].fetch_add(u64::from(pick.stolen), Ordering::Relaxed);
    MIGRATIONS[cpu].fetch_add(u64::from(pick.migrated), Ordering::Relaxed);
    let resuming_parked = pick.task() == PARK_TASK && pick.slices() == PARK_AFTER_SLICES;
    if resuming_parked
        && (cpu == SEEDER || !pick.migrated || pick.last != SEEDER
            || !parked_snapshot().is_some_and(matches_parked))
    {
        bad(BAD_BLOCK);
        return None;
    }
    // This CPU owns precisely this dispatch. Replaying the previous claim
    // must not release the current task even if it returned to the same AP.
    let previous = unsafe { (*PREVIOUS.0.get())[pick.task()] };
    if let Some(old) = previous {
        if pick.slices() != old.slices() + 1
            || sched.preempted(cpu, &old) != Err(SchedError::WrongState)
            || sched.block(cpu, &old) != Err(SchedError::WrongState)
            || sched.retire(cpu, &old) != Err(SchedError::WrongState)
            || sched.state(pick.task()) != Ok(TaskState::Running { cpu, slices: pick.slices() })
        {
            bad(BAD_SCHED);
            return None;
        }
        STALE_REJECTED.fetch_add(1, Ordering::Relaxed);
    } else if pick.slices() != 0 {
        bad(BAD_SCHED);
        return None;
    }
    if !run_slice(cpu, &pick) {
        return None;
    }
    // Publish the old dispatch before the next queue token becomes visible.
    unsafe { (*PREVIOUS.0.get())[pick.task()] = Some(pick); }
    if resuming_parked && RESUMED_ON.compare_exchange(0, cpu, Ordering::AcqRel, Ordering::Acquire).is_err() {
        bad(BAD_BLOCK);
        return None;
    }
    let given = if pick.task() == PARK_TASK && pick.slices() + 1 == PARK_AFTER_SLICES {
        if cpu != SEEDER {
            bad(BAD_BLOCK);
            return None;
        }
        let Ok(ticket) = sched.block(cpu, &pick) else {
            bad(BAD_BLOCK);
            return None;
        };
        // Only WAKER after SEEDED can release this wait. Its snapshot
        // includes the exact ticket produced by the live dispatch.
        if !record_parked(ticket) {
            bad(BAD_BLOCK);
            return None;
        }
        Ok(ticket.completed_slices())
    } else if pick.slices() + 1 >= SLICES {
        sched.retire(cpu, &pick).inspect(|_| {
            RETIRED.fetch_add(1, Ordering::AcqRel);
        })
    } else {
        sched.preempted(cpu, &pick)
    };
    if given != Ok(pick.slices() + 1) {
        bad(BAD_SCHED);
        return None;
    }
    Some(true)
}

fn wait(mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..WAIT_SPINS {
        if done() {
            return true;
        }
        core::hint::spin_loop();
    }
    done()
}

fn all_started() -> bool {
    let cpus = CPUS.load(Ordering::Acquire);
    // Every AP but the seeder, plus the seeder itself.
    FIRST.load(Ordering::Acquire) >= cpus.saturating_sub(1)
}

/// This AP has run its first slice: wait until every AP has one, so two
/// fast vCPUs cannot finish all the work before a slow one starts.
fn first_slice_done() -> bool {
    FIRST.fetch_add(1, Ordering::AcqRel);
    if wait(|| all_started() || STOP.load(Ordering::Acquire)) {
        true
    } else {
        bad(BAD_WAIT);
        false
    }
}

fn coordinate(cpu: usize) -> bool {
    let Some(sched) = sched() else {
        bad(BAD_SCHED);
        return false;
    };
    if cpu == SEEDER {
        for task in 0..TASKS {
            if sched.admit(cpu, task).is_err() {
                bad(BAD_SCHED);
                return false;
            }
        }
        for _ in 0..TASKS {
            if one_slice(cpu, &sched) != Some(true) {
                return false;
            }
        }
        SEEDED.store(true, Ordering::Release);
        if !first_slice_done() {
            return false;
        }
        // Let a different AP restore the parked frame before the seeder
        // starts stealing again.
        if !wait(|| RESUMED_ON.load(Ordering::Acquire) != 0 || STOP.load(Ordering::Acquire)) {
            bad(BAD_BLOCK);
            return false;
        }
    } else if !wait(|| SEEDED.load(Ordering::Acquire) || STOP.load(Ordering::Acquire)) {
        bad(BAD_WAIT);
        return false;
    }
    let mut counted = cpu == SEEDER;
    while RETIRED.load(Ordering::Acquire) < TASKS && !STOP.load(Ordering::Acquire) {
        match one_slice(cpu, &sched) {
            None => return false,
            Some(false) => core::hint::spin_loop(),
            Some(true) => {
                if !counted {
                    if cpu == WAKER && !wake_parked(&sched) {
                        bad(BAD_BLOCK);
                        return false;
                    }
                    counted = true;
                    if !first_slice_done() {
                        return false;
                    }
                }
            }
        }
    }
    true
}

/// Runs on each AP from `ap_ipi_smoke::secondary_wait`, IF=0.
pub fn secondary_run(cpu: usize) -> bool {
    let good = cpu != 0
        && cpu < MAX_CPUS
        && this_cpu() == Some(cpu)
        && !x86_64::instructions::interrupts::are_enabled();
    if !good {
        if cpu < MAX_CPUS {
            FAILED[cpu].store(true, Ordering::Release);
            FINISHED[cpu].store(true, Ordering::Release);
        }
        return false;
    }
    READY[cpu].store(true, Ordering::Release);
    let ran = wait(|| GO.load(Ordering::Acquire) || STOP.load(Ordering::Acquire))
        && !STOP.load(Ordering::Acquire)
        && coordinate(cpu);
    x86_64::instructions::interrupts::disable();
    if !ran {
        FAILED[cpu].store(true, Ordering::Release);
    }
    FINISHED[cpu].store(true, Ordering::Release);
    while !STOP.load(Ordering::Acquire) {
        core::hint::spin_loop();
    }
    ran
}

fn fail(reason: &str) -> bool {
    STOP.store(true, Ordering::Release);
    serial::write_fmt(format_args!(
        "WOLFOS_AP_SCHED_ERROR reason={} errors={:#x} retired={} first={}\n",
        reason,
        ERRORS.load(Ordering::Acquire),
        RETIRED.load(Ordering::Acquire),
        FIRST.load(Ordering::Acquire),
    ));
    false
}

fn prepare_tasks() -> bool {
    for task in 0..TASKS {
        let low = stack_bottom(task);
        let Ok(sp) = migrating_stack_contract::initial_rsp(low, stack_top(task)) else {
            return false;
        };
        unsafe {
            (low as *mut u64).write_volatile(CANARY);
            core::ptr::write_bytes(sp as *mut u8, 0, 64);
            (sp as *mut usize).add(6).write(worker as *const () as usize);
            (*RSP.0.get()).2[task] = sp;
        }
    }
    true
}

/// BSP only, IF=0. Prepares the tasks, starts the APs and checks the run.
pub fn verify_bsp(bsp: u32, cpus: &[&MpInfo]) -> bool {
    let count = cpus.len();
    if !(3..=MAX_CPUS).contains(&count) || cpus[0].lapic_id != bsp {
        return fail("needs_bsp_seeder_and_a_thief");
    }
    if x86_64::instructions::interrupts::are_enabled() {
        return fail("bsp_if_enabled");
    }
    CPUS.store(count, Ordering::Release);
    if sched().is_none() || !prepare_tasks() {
        return fail("setup");
    }
    let aps = 1..count;
    if !wait(|| aps.clone().all(|cpu| READY[cpu].load(Ordering::Acquire))) {
        return fail("ap_not_ready");
    }
    serial::write_fmt(format_args!(
        "WOLFOS_AP_SCHED_BEGIN cpus={} aps={} seeder={} thieves={} tasks={} slices={} vector={:#x}\n",
        count, count - 1, SEEDER, count - 2, TASKS, SLICES, TIMER_VECTOR,
    ));
    GO.store(true, Ordering::Release);
    let mut finished = false;
    for _ in 0..RUN_WAITS {
        // An error ends the wait early: a CPU stuck in a task after a
        // failed timer check would otherwise hold it to the end.
        if wait(|| {
            aps.clone().all(|cpu| FINISHED[cpu].load(Ordering::Acquire))
                || ERRORS.load(Ordering::Acquire) != 0
        }) {
            finished = true;
            break;
        }
    }
    STOP.store(true, Ordering::Release);
    let parked = wait(|| aps.clone().all(ap_ipi_smoke::is_offline));
    if ERRORS.load(Ordering::Acquire) != 0 {
        return fail("error_bits");
    }
    if !finished || !parked {
        return fail("ap_not_done");
    }
    if aps.clone().any(|cpu| FAILED[cpu].load(Ordering::Acquire)) {
        return fail("ap_reported_failure");
    }
    let Some(sched) = sched() else { return fail("setup") };

    let mut tasks_ok = 0;
    let mut hops = 0;
    let mut moved = 0;
    for task in 0..TASKS {
        let iters = ITER[task].load(Ordering::Acquire);
        let acc = ACC[task].load(Ordering::Acquire);
        let preempts = PREEMPTS[task].load(Ordering::Acquire);
        let task_hops = HOPS[task].load(Ordering::Acquire);
        let seen = SEEN_ON[task].load(Ordering::Acquire);
        let state = sched.state(task);
        let done = matches!(state, Ok(TaskState::Done { slices: SLICES, .. }));
        let canary = unsafe { (stack_bottom(task) as *const u64).read_volatile() } == CANARY;
        let ok = done
            && canary
            && preempts == u64::from(SLICES)
            && STARTS[task].load(Ordering::Acquire) == 1
            && iters > 0
            && acc == digest(task, iters)
            && OWNER[task].load(Ordering::Acquire) == 0
            && seen & 1 == 0;
        tasks_ok += usize::from(ok);
        hops += task_hops;
        moved += usize::from(seen.count_ones() > 1);
        serial::write_fmt(format_args!(
            "WOLFOS_AP_SCHED_TASK index={} slices={} preempts={} cpus={:#x} hops={} steps={} digest_ok={} canary={}\n",
            task,
            match state {
                Ok(TaskState::Done { slices, .. }) => slices,
                _ => 0,
            },
            preempts,
            seen,
            task_hops,
            iters,
            u8::from(acc == digest(task, iters)),
            u8::from(canary),
        ));
    }
    let mut slices = 0;
    let mut irqs = 0;
    let mut steals = 0;
    let mut migrations = 0;
    let mut empty = 0;
    let mut thieves_moved = 0;
    let mut counts_match = true;
    for cpu in aps.clone() {
        let ran = RAN[cpu].load(Ordering::Acquire);
        let ticks = TIMER_IRQS[cpu].load(Ordering::Acquire);
        let stolen = STEALS[cpu].load(Ordering::Acquire);
        let moves = MIGRATIONS[cpu].load(Ordering::Acquire);
        let blank = EMPTY[cpu].load(Ordering::Acquire);
        slices += ran;
        irqs += ticks;
        steals += stolen;
        migrations += moves;
        empty += blank;
        counts_match &= ran == ticks && ran > 0;
        let role = if cpu == SEEDER {
            "seeder"
        } else {
            thieves_moved += usize::from(stolen > 0 && moves > 0);
            "thief"
        };
        serial::write_fmt(format_args!(
            "WOLFOS_AP_SCHED_CPU index={} apic={} role={} slices={} timer_irqs={} steals={} migrations={} empty={}\n",
            cpu, cpus[cpu].lapic_id, role, ran, ticks, stolen, moves, blank,
        ));
    }
    let total = TASKS as u64 * u64::from(SLICES);
    let pushes: u64 = (0..count).map(|cpu| sched.pushed_on(cpu)).sum();
    let queues_empty = (0..count).all(|cpu| sched.queued_on(cpu) == 0) && sched.pushed_on(0) == 0;
    let errors = ERRORS.load(Ordering::Acquire);
    let unexpected_ipi = ap_ipi_smoke::ipi_count();
    let spurious = ap_ipi_smoke::spurious_count();
    let Some(parked) = parked_snapshot() else { return fail("missing_parked_task"); };
    let parked_irqs = PARKED_IRQS.load(Ordering::Acquire);
    let resume_cpu = RESUMED_ON.load(Ordering::Acquire);
    let final_steps = ITER[PARK_TASK].load(Ordering::Acquire);
    if parked_irqs != (TASKS - 1) as u64 || !(WAKER..count).contains(&resume_cpu) || final_steps <= parked.iterations {
        return fail("missing_wake_or_progress");
    }
    let good = tasks_ok == TASKS
        && STALE_REJECTED.load(Ordering::Acquire) == total - TASKS as u64
        && slices == total
        && irqs == total
        && counts_match
        && thieves_moved == count - 2
        && migrations >= (count - 2) as u64
        && hops <= migrations
        && moved >= 1
        && pushes == total
        && queues_empty
        && RETIRED.load(Ordering::Acquire) == TASKS
        && errors == 0
        && unexpected_ipi == 0
        && spurious == 0;
    if !good {
        serial::write_fmt(format_args!(
            "WOLFOS_AP_SCHED_ERROR reason=evidence tasks_ok={} slices={} timer_irqs={} counts_match={} thieves_moved={} migrations={} hops={} moved={} pushes={} queues_empty={} errors={:#x} unexpected_ipi={} spurious={}\n",
            tasks_ok, slices, irqs, u8::from(counts_match), thieves_moved, migrations, hops, moved,
            pushes, u8::from(queues_empty), errors, unexpected_ipi, spurious,
        ));
        return false;
    }
    serial::write_fmt(format_args!(
        "WOLFOS_AP_SCHED_WAKE task={} blocked_after={} blocked_cpu={} wake_cpu={} resume_cpu={} parked_timer_irqs={} frozen_steps={} final_steps={}\n",
        PARK_TASK, PARK_AFTER_SLICES, SEEDER, WAKER, resume_cpu, parked_irqs, parked.iterations, final_steps,
    ));
    serial::write_fmt(format_args!(
        "WOLFOS_AP_SCHED_STALE rejected={}\n",
        STALE_REJECTED.load(Ordering::Acquire),
    ));
    serial::write_fmt(format_args!(
        "WOLFOS_AP_SCHED_OK cpus={} aps={} thieves={} tasks={} slices={} timer_irqs={} steals={} migrations={} task_hops={} tasks_moved={} empty_slices={} pushes={} tasks_ok={} owner_conflicts=0 xmm_bad=0 cookie_bad=0 queues_empty=1 bsp_ran=0 bsp_if=0 unexpected_ipi=0 spurious=0\n",
        count, count - 1, count - 2, TASKS, slices, irqs, steals, migrations, hops, moved, empty, pushes, tasks_ok,
    ));
    true
}
