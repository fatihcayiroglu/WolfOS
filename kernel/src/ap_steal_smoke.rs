//! QEMU-only proof that idle application processors take queued work from
//! a busy one through the bounded work-stealing deque (`steal_deque`).
//!
//! One AP, the owner (MP index 1), creates every job and pushes it onto its
//! own deque, running one of its own jobs after every few pushes and
//! whenever the deque is full. Every other AP is a thief: it starts with no
//! work and takes the oldest queued job from the owner's deque whenever it
//! is idle. The owner runs nothing until every thief has taken its first
//! job, so the result does not hinge on when the host schedules each vCPU.
//! Once the owner has pushed every job it drains what is left.
//! All CPUs keep IF=0: no interrupt is involved, only shared memory.
//!
//! Each job is CPU-bound (`work`), and its result binds the job token to the
//! CPU that ran it. The BSP then checks that every job ran exactly once,
//! on an AP, with the right result; that the owner and every thief each ran
//! at least one job; that the per-CPU counts add up; that the deque is
//! empty with every push accounted for; and that a push or pop from a CPU
//! other than the owner was refused.
//!
//! This is NOT the kernel scheduler: no task is preempted or migrated with
//! its stack. It proves the placement primitive a work-stealing scheduler
//! needs, on real (emulated) concurrent CPUs.

use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use limine::mp::MpInfo;

use crate::steal_deque::{CAPACITY, DequeError, Steal, StealDeque};
use crate::{ap_ipi_smoke, serial, smp::MAX_BOOT_CPUS};

/// MP index of the AP that owns the deque and creates the work.
const OWNER: usize = 1;
const JOBS: usize = 192;
/// The owner runs one of its own jobs after this many pushes.
const PUSHES_PER_POP: usize = 4;
const WORK_ROUNDS: u64 = 4096;
/// Bounds every wait, so that a stuck CPU ends in an error line well
/// inside the validator's QEMU timeout.
const WAIT_SPINS: usize = 100_000_000;
const NOBODY: usize = usize::MAX;

static DEQUE: StealDeque = StealDeque::new(OWNER);

static TAKEN: [AtomicU8; JOBS + 1] = [const { AtomicU8::new(0) }; JOBS + 1];
static BY: [AtomicUsize; JOBS + 1] = [const { AtomicUsize::new(NOBODY) }; JOBS + 1];
static RESULT: [AtomicU64; JOBS + 1] = [const { AtomicU64::new(0) }; JOBS + 1];

static EXECUTED: [AtomicU64; MAX_BOOT_CPUS] = [const { AtomicU64::new(0) }; MAX_BOOT_CPUS];
static STEALS: [AtomicU64; MAX_BOOT_CPUS] = [const { AtomicU64::new(0) }; MAX_BOOT_CPUS];
static RETRIES: [AtomicU64; MAX_BOOT_CPUS] = [const { AtomicU64::new(0) }; MAX_BOOT_CPUS];
static REFUSED: [AtomicU64; MAX_BOOT_CPUS] = [const { AtomicU64::new(0) }; MAX_BOOT_CPUS];
static READY: [AtomicBool; MAX_BOOT_CPUS] = [const { AtomicBool::new(false) }; MAX_BOOT_CPUS];
static DONE: [AtomicBool; MAX_BOOT_CPUS] = [const { AtomicBool::new(false) }; MAX_BOOT_CPUS];
static FAILED: [AtomicBool; MAX_BOOT_CPUS] = [const { AtomicBool::new(false) }; MAX_BOOT_CPUS];
static FULL_PUSHES: AtomicU64 = AtomicU64::new(0);
/// Thieves in this run, published by the BSP before GO.
static THIEVES: AtomicUsize = AtomicUsize::new(0);
/// Thieves that have taken their first job.
static FIRST_STEALS: AtomicUsize = AtomicUsize::new(0);
static ALL_PUSHED: AtomicBool = AtomicBool::new(false);
static GO: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);

/// Nonzero token for job `job` (1..=JOBS).
const fn token(job: usize) -> u64 {
    ((job as u64) << 16) | 0x57ea
}

const fn job_of(token: u64) -> Option<usize> {
    let job = (token >> 16) as usize;
    if token & 0xffff == 0x57ea && job >= 1 && job <= JOBS {
        Some(job)
    } else {
        None
    }
}

/// CPU-bound job body; the result depends on the token and on the CPU
/// that claims to have run it.
fn work(token: u64, cpu: usize) -> u64 {
    let mut value = token ^ (cpu as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    for step in 0..WORK_ROUNDS {
        value ^= step.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = value.rotate_left(11).wrapping_mul(0x94d0_49bb_1331_11eb);
    }
    value
}

fn wait(mut predicate: impl FnMut() -> bool) -> bool {
    for _ in 0..WAIT_SPINS {
        if predicate() {
            return true;
        }
        core::hint::spin_loop();
    }
    predicate()
}

/// Run one claimed job on `cpu`. False if the token is malformed or the
/// job was already taken (a duplicate claim).
fn run(cpu: usize, token: u64) -> bool {
    let Some(job) = job_of(token) else {
        return false;
    };
    if TAKEN[job].fetch_add(1, Ordering::AcqRel) != 0 {
        return false;
    }
    BY[job].store(cpu, Ordering::Relaxed);
    RESULT[job].store(work(token, cpu), Ordering::Relaxed);
    EXECUTED[cpu].fetch_add(1, Ordering::Release);
    true
}

/// Every thief has taken one job. Until then the owner only pushes, so
/// the result cannot depend on whether the host happened to run a thief's
/// vCPU early enough: each thief is sure of at least one job.
fn first_round_done() -> bool {
    FIRST_STEALS.load(Ordering::Acquire) >= THIEVES.load(Ordering::Acquire)
}

fn owner_run(cpu: usize) -> bool {
    let mut since_pop = 0;
    let mut next = 1;
    while next <= JOBS {
        match DEQUE.push(cpu, token(next)) {
            Ok(()) => {
                next += 1;
                since_pop += 1;
                if since_pop < PUSHES_PER_POP {
                    continue;
                }
            }
            Err(DequeError::Full) if !first_round_done() => {
                if !wait(first_round_done) {
                    return false;
                }
                continue;
            }
            Err(DequeError::Full) => {
                FULL_PUSHES.fetch_add(1, Ordering::Relaxed);
            }
            Err(_) => return false,
        }
        since_pop = 0;
        if !first_round_done() {
            continue;
        }
        match DEQUE.pop(cpu) {
            Ok(Some(claimed)) => {
                if !run(cpu, claimed) {
                    return false;
                }
            }
            Ok(None) => {}
            Err(_) => return false,
        }
    }
    ALL_PUSHED.store(true, Ordering::Release);
    if !wait(first_round_done) {
        return false;
    }
    loop {
        match DEQUE.pop(cpu) {
            Ok(Some(claimed)) => {
                if !run(cpu, claimed) {
                    return false;
                }
            }
            Ok(None) => return true,
            Err(_) => return false,
        }
    }
}

fn thief_run(cpu: usize) -> bool {
    // A thief may steal but never push or pop the owner's deque.
    if DEQUE.push(cpu, token(1)) == Err(DequeError::WrongCpu) {
        REFUSED[cpu].fetch_add(1, Ordering::Relaxed);
    } else {
        return false;
    }
    if DEQUE.pop(cpu) == Err(DequeError::WrongCpu) {
        REFUSED[cpu].fetch_add(1, Ordering::Relaxed);
    } else {
        return false;
    }
    for _ in 0..WAIT_SPINS {
        match DEQUE.steal() {
            Steal::Taken(claimed) => {
                let first = STEALS[cpu].fetch_add(1, Ordering::Relaxed) == 0;
                if !run(cpu, claimed) {
                    return false;
                }
                if first {
                    // Let every other thief take its first job too.
                    FIRST_STEALS.fetch_add(1, Ordering::AcqRel);
                    if !wait(|| first_round_done() || FAILED[OWNER].load(Ordering::Acquire)) {
                        return false;
                    }
                }
            }
            Steal::Retry => {
                RETRIES[cpu].fetch_add(1, Ordering::Relaxed);
            }
            Steal::Empty => {
                // Nothing will be pushed again; the owner drains the rest.
                if ALL_PUSHED.load(Ordering::Acquire) || DONE[OWNER].load(Ordering::Acquire) {
                    return STEALS[cpu].load(Ordering::Relaxed) > 0;
                }
                core::hint::spin_loop();
            }
        }
    }
    false
}

/// Runs on each AP from `ap_ipi_smoke::secondary_wait`, IF=0.
pub fn secondary_run(cpu: usize) -> bool {
    let good = cpu != 0
        && cpu < MAX_BOOT_CPUS
        && ap_ipi_smoke::ap_slot(ap_ipi_smoke::local_id()) == Some(cpu)
        && !x86_64::instructions::interrupts::are_enabled();
    if !good {
        if cpu < MAX_BOOT_CPUS {
            FAILED[cpu].store(true, Ordering::Release);
            DONE[cpu].store(true, Ordering::Release);
        }
        return false;
    }
    READY[cpu].store(true, Ordering::Release);
    let ran = wait(|| GO.load(Ordering::Acquire) || STOP.load(Ordering::Acquire))
        && !STOP.load(Ordering::Acquire)
        && if cpu == OWNER {
            owner_run(cpu)
        } else {
            thief_run(cpu)
        };
    if !ran {
        FAILED[cpu].store(true, Ordering::Release);
    }
    DONE[cpu].store(true, Ordering::Release);
    while !STOP.load(Ordering::Acquire) {
        core::hint::spin_loop();
    }
    ran
}

fn fail(reason: &str) -> bool {
    serial::write_fmt(format_args!("WOLFOS_AP_STEAL_ERROR reason={}\n", reason));
    false
}

/// BSP only, IF=0. The BSP creates no jobs and runs none.
pub fn verify_bsp(bsp: u32, cpus: &[&MpInfo]) -> bool {
    let count = cpus.len();
    if !(3..=MAX_BOOT_CPUS).contains(&count) || cpus[0].lapic_id != bsp {
        STOP.store(true, Ordering::Release);
        return fail("needs_bsp_owner_and_a_thief");
    }
    if x86_64::instructions::interrupts::are_enabled() {
        STOP.store(true, Ordering::Release);
        return fail("bsp_if_enabled");
    }
    // The BSP is not the owner either.
    let bsp_refused = DEQUE.push(0, token(1)) == Err(DequeError::WrongCpu)
        && DEQUE.pop(0) == Err(DequeError::WrongCpu)
        && DEQUE.is_empty();
    if !bsp_refused {
        STOP.store(true, Ordering::Release);
        return fail("bsp_not_refused");
    }
    let aps = 1..count;
    if !wait(|| aps.clone().all(|cpu| READY[cpu].load(Ordering::Acquire))) {
        STOP.store(true, Ordering::Release);
        return fail("ap_not_ready");
    }
    serial::write_fmt(format_args!(
        "WOLFOS_AP_STEAL_BEGIN cpus={} aps={} owner={} thieves={} jobs={} capacity={} pushes_per_pop={}\n",
        count,
        count - 1,
        OWNER,
        count - 2,
        JOBS,
        CAPACITY,
        PUSHES_PER_POP,
    ));
    THIEVES.store(count - 2, Ordering::Release);
    GO.store(true, Ordering::Release);
    let finished = wait(|| aps.clone().all(|cpu| DONE[cpu].load(Ordering::Acquire)));
    STOP.store(true, Ordering::Release);
    let parked = wait(|| aps.clone().all(ap_ipi_smoke::is_offline));
    if !finished || !parked {
        return fail("ap_not_done");
    }
    if aps.clone().any(|cpu| FAILED[cpu].load(Ordering::Acquire)) {
        return fail("ap_reported_failure");
    }

    let mut exactly_once = 0;
    let mut results_ok = 0;
    let mut per_cpu = [0u64; MAX_BOOT_CPUS];
    for job in 1..=JOBS {
        let by = BY[job].load(Ordering::Acquire);
        if TAKEN[job].load(Ordering::Acquire) == 1 && by != NOBODY && by != 0 && by < count {
            exactly_once += 1;
            per_cpu[by] += 1;
            if RESULT[job].load(Ordering::Acquire) == work(token(job), by) {
                results_ok += 1;
            }
        }
    }
    let mut executed = 0;
    let mut stolen = 0;
    let mut retries = 0;
    // The BSP's refused push and pop above, then two per thief.
    let mut refused = 2;
    let mut thieves_working = 0;
    let mut counts_match = true;
    for cpu in aps.clone() {
        let ran = EXECUTED[cpu].load(Ordering::Acquire);
        let steals = STEALS[cpu].load(Ordering::Acquire);
        let retry = RETRIES[cpu].load(Ordering::Acquire);
        executed += ran;
        stolen += steals;
        retries += retry;
        refused += REFUSED[cpu].load(Ordering::Acquire);
        counts_match &= ran == per_cpu[cpu];
        let role = if cpu == OWNER {
            counts_match &= steals == 0 && ran > 0;
            "owner"
        } else {
            counts_match &= steals == ran;
            thieves_working += usize::from(steals > 0);
            "thief"
        };
        serial::write_fmt(format_args!(
            "WOLFOS_AP_STEAL_CPU index={} apic={} role={} executed={} steals={} retries={}\n",
            cpu, cpus[cpu].lapic_id, role, ran, steals, retry,
        ));
    }
    let owner_ran = EXECUTED[OWNER].load(Ordering::Acquire);
    let deque_empty = DEQUE.is_empty() && DEQUE.pushed() == JOBS as u64;
    let unexpected_ipi = ap_ipi_smoke::ipi_count();
    let spurious = ap_ipi_smoke::spurious_count();
    let good = exactly_once == JOBS
        && results_ok == JOBS
        && executed == JOBS as u64
        && counts_match
        && thieves_working == count - 2
        && stolen + owner_ran == JOBS as u64
        && refused == 2 + 2 * (count as u64 - 2)
        && deque_empty
        && unexpected_ipi == 0
        && spurious == 0;
    if !good {
        serial::write_fmt(format_args!(
            "WOLFOS_AP_STEAL_ERROR reason=evidence exactly_once={} results_ok={} executed={} counts_match={} thieves_working={} stolen={} owner_ran={} refused={} deque_empty={} unexpected_ipi={} spurious={}\n",
            exactly_once,
            results_ok,
            executed,
            u8::from(counts_match),
            thieves_working,
            stolen,
            owner_ran,
            refused,
            u8::from(deque_empty),
            unexpected_ipi,
            spurious,
        ));
        return false;
    }
    serial::write_fmt(format_args!(
        "WOLFOS_AP_STEAL_OK cpus={} aps={} owner={} thieves={} jobs={} capacity={} executed={} owner_ran={} stolen={} exactly_once={} results_ok={} full_pushes={} retries={} wrong_cpu_refused={} deque_empty=1 bsp_ran=0 bsp_if=0 unexpected_ipi=0 spurious=0\n",
        count,
        count - 1,
        OWNER,
        count - 2,
        JOBS,
        CAPACITY,
        executed,
        owner_ran,
        stolen,
        exactly_once,
        results_ok,
        FULL_PUSHES.load(Ordering::Acquire),
        retries,
        refused,
    ));
    true
}
