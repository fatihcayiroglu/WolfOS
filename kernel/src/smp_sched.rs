//! Per-CPU time-slice run queues with work stealing, for preempted tasks.
//!
//! Each CPU owns one bounded work-stealing deque (`steal_deque`) and takes
//! its own oldest task first, so the tasks queued on a CPU share it round
//! robin. A CPU whose own queue is empty takes the oldest task queued on
//! another CPU. A task preempted on one CPU and picked up by another has
//! migrated with its saved context; the scheduler reports it.
//!
//! Who may run a task is decided by one state word per task, not by the
//! deque alone. A task is Queued in exactly one deque, Running on exactly
//! one CPU, Blocked without a queue token, or Done. Taking a token claims
//! the task with a compare-and-swap from Queued to Running. Only the CPU that
//! holds the claim can give the task back, block it or retire it. A
//! token from an earlier slice, a stale running claim, a task given back
//! by a CPU that does not run it, or
//! a deque push that does not fit all fail closed with an error instead of
//! letting two CPUs share one task.
//!
//! The state is published before the token is pushed, and a CPU reads it
//! with acquire ordering after taking the token, so everything the giving
//! CPU wrote before `preempted` (the saved frame, the saved x87/SSE image)
//! is visible to the CPU that claims the task next.
//! Waking a blocked task publishes one token on the waking CPU's deque.
//! A queue token names both the task and its completed-slice count.
//! The running claim retains that count and the claiming CPU. An old
//! claim cannot preempt, block or retire a later slice, even on the
//! same CPU. A wait ticket identifies one blocked wait; duplicate or
//! late wake/cancellation cannot affect another wait by the task.
//! Slots are admitted once and not recycled in this scheduler.
//!
//! No interrupts, locks or allocation. A deque holds at most one token per
//! task, so `new` refuses more tasks than a deque's capacity and a push can
//! never find its deque full. Host tests: `rustc --edition=2024 --test`.


use core::sync::atomic::{AtomicU64, Ordering};

#[cfg(test)]
#[path = "steal_deque.rs"]
mod steal_deque;
#[cfg(not(test))]
use crate::steal_deque;

use steal_deque::{CAPACITY, DequeError, Steal, StealDeque};

/// No CPU yet: the task has never run.
pub const NO_CPU: usize = 0xffff;
/// A steal that loses a race is retried this many times per deque before
/// the CPU moves on to the next one.
const STEAL_RETRIES: usize = 8;

const UNUSED: u64 = 0;
const QUEUED: u64 = 1;
const RUNNING: u64 = 2;
const DONE: u64 = 3;
const BLOCKED: u64 = 4;

/// One task's state: kind (8 bits), CPU (16 bits: the CPU running it, or
/// the CPU it last ran on), completed slices (32 bits).
pub struct TaskWord(AtomicU64);

impl TaskWord {
    pub const fn new() -> Self {
        Self(AtomicU64::new(UNUSED))
    }
}

const fn pack(kind: u64, cpu: usize, slices: u32) -> u64 {
    kind | ((cpu as u64 & 0xffff) << 8) | ((slices as u64) << 24)
}

const fn kind(word: u64) -> u64 {
    word & 0xff
}

const fn cpu_of(word: u64) -> usize {
    ((word >> 8) & 0xffff) as usize
}

const fn slices_of(word: u64) -> u32 {
    (word >> 24) as u32
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskState {
    Unused,
    /// Waiting in a deque; `last` is the CPU it last ran on, or NO_CPU.
    Queued { last: usize, slices: u32 },
    Running { cpu: usize, slices: u32 },
    Blocked { last: usize, slices: u32 },
    Done { last: usize, slices: u32 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SchedError {
    /// A deque is not owned by the CPU of its index, or there are more
    /// tasks than a deque can hold, or more CPUs than a state word names.
    BadLayout,
    NoSuchCpu,
    NoSuchTask,
    /// A token that does not name a task.
    BadToken,
    /// The task is not in the state the call needs: admitted twice, taken
    /// from a deque while not Queued, or given back by a CPU that does not
    /// run it.
    WrongState,
    Deque(DequeError),
}

/// A task this CPU now runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Pick {
    task: usize,
    /// Taken from another CPU's queue.
    pub stolen: bool,
    /// Last ran on another CPU: its saved context moves to this one.
    pub migrated: bool,
    /// The CPU it last ran on, or NO_CPU.
    pub last: usize,
    /// Slices it had completed before this one.
    slices: u32,
    cpu: usize,
}

impl Pick {
    pub fn task(&self) -> usize { self.task }
    pub fn slices(&self) -> u32 { self.slices }
}

/// Identifies one blocked wait. The caller must still authenticate the
/// event or cancellation request before acting on it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, any(feature = "ap-ring3-blocking-scheduler-smoke", feature = "ap-sched-smoke")))]
pub struct WaitTicket {
    task: usize,
    slices: u32,
}

#[cfg(any(test, any(feature = "ap-ring3-blocking-scheduler-smoke", feature = "ap-sched-smoke")))]
impl WaitTicket {
    #[cfg(any(test, any(feature = "ap-ring3-blocking-scheduler-smoke", feature = "ap-sched-smoke")))]
    pub fn completed_slices(&self) -> u32 { self.slices }
}

pub struct Sched<'a> {
    deques: &'a [StealDeque],
    tasks: &'a [TaskWord],
}

// The low word is a nonzero task index; the high word identifies the
// exact queue publication. CAPACITY is far below u32::MAX.
const fn token(task: usize, slices: u32) -> u64 {
    ((slices as u64) << 32) | (task as u64 + 1)
}

impl<'a> Sched<'a> {
    /// `deques[i]` must be owned by CPU `i`.
    pub fn new(deques: &'a [StealDeque], tasks: &'a [TaskWord]) -> Result<Self, SchedError> {
        let layout_ok = !deques.is_empty()
            && deques.len() < NO_CPU
            && tasks.len() <= CAPACITY
            && deques.iter().enumerate().all(|(cpu, deque)| deque.owner() == cpu);
        if layout_ok {
            Ok(Self { deques, tasks })
        } else {
            Err(SchedError::BadLayout)
        }
    }

    #[cfg(test)]
    pub fn cpus(&self) -> usize {
        self.deques.len()
    }

    fn word(&self, task: usize) -> Result<&TaskWord, SchedError> {
        self.tasks.get(task).ok_or(SchedError::NoSuchTask)
    }

    fn check_cpu(&self, cpu: usize) -> Result<(), SchedError> {
        if cpu < self.deques.len() { Ok(()) } else { Err(SchedError::NoSuchCpu) }
    }

    pub fn state(&self, task: usize) -> Result<TaskState, SchedError> {
        let word = self.word(task)?.0.load(Ordering::Acquire);
        Ok(match kind(word) {
            QUEUED => TaskState::Queued { last: cpu_of(word), slices: slices_of(word) },
            RUNNING => TaskState::Running { cpu: cpu_of(word), slices: slices_of(word) },
            BLOCKED => TaskState::Blocked { last: cpu_of(word), slices: slices_of(word) },
            DONE => TaskState::Done { last: cpu_of(word), slices: slices_of(word) },
            _ => TaskState::Unused,
        })
    }

    /// Queue a new task on `cpu`, which must be the calling CPU.
    pub fn admit(&self, cpu: usize, task: usize) -> Result<(), SchedError> {
        self.check_cpu(cpu)?;
        self.publish(cpu, task, UNUSED, pack(QUEUED, NO_CPU, 0))
    }

    fn publish(&self, cpu: usize, task: usize, previous: u64, next: u64) -> Result<(), SchedError> {
        let word = self.word(task)?;
        word.0.compare_exchange(previous, next, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| SchedError::WrongState)?;
        if kind(next) == QUEUED {
            if let Err(error) = self.deques[cpu].push(cpu, token(task, slices_of(next))) {
                // A failed push never publishes a token, so no picker
                // can have claimed the task from this QUEUED state.
                word.0.store(previous, Ordering::Release);
                return Err(SchedError::Deque(error));
            }
        }
        Ok(())
    }

    /// The next task for `cpu` (the calling CPU): its own oldest queued
    /// task, else the oldest one queued on another CPU, else None.
    pub fn pick(&self, cpu: usize) -> Result<Option<Pick>, SchedError> {
        self.check_cpu(cpu)?;
        let count = self.deques.len();
        for offset in 0..count {
            let from = (cpu + offset) % count;
            for _ in 0..STEAL_RETRIES {
                match self.deques[from].steal() {
                    Steal::Taken(taken) => return self.claim(cpu, taken, from != cpu).map(Some),
                    Steal::Retry => continue,
                    Steal::Empty => break,
                }
            }
        }
        Ok(None)
    }

    /// Explicit remote-queue dispatch for a caller-selected placement
    /// policy. The victim queue is consumed with the same exact-token
    /// claim as ordinary local-first picking. Does not bypass admission,
    /// generation, capacity or the caller's CPU ownership contract.
    #[cfg(any(test, feature = "ap-ring3-repeated-scheduler-smoke"))]
    pub fn steal_from(&self, cpu: usize, source: usize) -> Result<Option<Pick>, SchedError> {
        self.check_cpu(cpu)?;
        self.check_cpu(source)?;
        if cpu == source { return Err(SchedError::BadLayout); }
        for _ in 0..STEAL_RETRIES {
            match self.deques[source].steal() {
                Steal::Taken(taken) => return self.claim(cpu, taken, true).map(Some),
                Steal::Retry => continue,
                Steal::Empty => break,
            }
        }
        Ok(None)
    }

    fn claim(&self, cpu: usize, taken: u64, stolen: bool) -> Result<Pick, SchedError> {
        let task = (taken as u32).checked_sub(1).ok_or(SchedError::BadToken)? as usize;
        let word = self.word(task).map_err(|_| SchedError::BadToken)?;
        let seen = word.0.load(Ordering::Acquire);
        if kind(seen) != QUEUED || slices_of(seen) != (taken >> 32) as u32 {
            return Err(SchedError::WrongState);
        }
        let last = cpu_of(seen);
        let slices = slices_of(seen);
        word.0
            .compare_exchange(seen, pack(RUNNING, cpu, slices), Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| SchedError::WrongState)?;
        Ok(Pick { task, stolen, migrated: last != NO_CPU && last != cpu, last, slices, cpu })
    }

    fn give_back(&self, cpu: usize, pick: &Pick, next: u64) -> Result<u32, SchedError> {
        self.check_cpu(cpu)?;
        let word = self.word(pick.task)?;
        // The CPU must own precisely this dispatch, not just this slot.
        let seen = pack(RUNNING, cpu, pick.slices);
        if pick.cpu != cpu || word.0.load(Ordering::Acquire) != seen {
            return Err(SchedError::WrongState);
        }
        let slices = pick.slices.checked_add(1).ok_or(SchedError::WrongState)?;
        self.publish(cpu, pick.task, seen, pack(next, cpu, slices))?;
        Ok(slices)
    }

    /// The caller has stopped this exact dispatch and saved its context.
    pub fn preempted(&self, cpu: usize, pick: &Pick) -> Result<u32, SchedError> {
        self.give_back(cpu, pick, QUEUED)
    }

    /// Park this exact dispatch after the caller has stopped the task
    /// and saved its context. The ticket names the resulting wait.
    #[cfg(any(test, any(feature = "ap-ring3-blocking-scheduler-smoke", feature = "ap-sched-smoke")))]
    pub fn block(&self, cpu: usize, pick: &Pick) -> Result<WaitTicket, SchedError> {
        let slices = self.give_back(cpu, pick, BLOCKED)?;
        Ok(WaitTicket { task: pick.task, slices })
    }

    /// Wake this exact blocked wait. The calling CPU owns its deque.
    #[cfg(any(test, any(feature = "ap-ring3-blocking-scheduler-smoke", feature = "ap-sched-smoke")))]
    pub fn wake_blocked(&self, cpu: usize, ticket: WaitTicket) -> Result<(), SchedError> {
        self.finish_wait(cpu, ticket, QUEUED)
    }

    /// Retire this exact blocked wait without requeuing it. A cancellation
    /// is not another timer slice. The caller must arrange resource cleanup
    /// separately, after proving that every CPU/device reference is gone.
    #[cfg(any(test, any(feature = "ap-ring3-blocking-scheduler-smoke", feature = "ap-sched-smoke")))]
    pub fn cancel_blocked(&self, cpu: usize, ticket: WaitTicket) -> Result<(), SchedError> {
        self.finish_wait(cpu, ticket, DONE)
    }

    #[cfg(any(test, any(feature = "ap-ring3-blocking-scheduler-smoke", feature = "ap-sched-smoke")))]
    fn finish_wait(&self, cpu: usize, ticket: WaitTicket, next: u64) -> Result<(), SchedError> {
        self.check_cpu(cpu)?;
        let seen = self.word(ticket.task)?.0.load(Ordering::Acquire);
        if kind(seen) != BLOCKED || slices_of(seen) != ticket.slices {
            return Err(SchedError::WrongState);
        }
        self.publish(cpu, ticket.task, seen, pack(next, cpu_of(seen), ticket.slices))
    }

    /// The caller has stopped this exact dispatch for the final time.
    pub fn retire(&self, cpu: usize, pick: &Pick) -> Result<u32, SchedError> {
        self.give_back(cpu, pick, DONE)
    }

    /// Tokens queued on `cpu`'s deque, exact only when nothing runs.
    pub fn queued_on(&self, cpu: usize) -> usize {
        self.deques.get(cpu).map_or(0, StealDeque::len)
    }

    /// Tokens ever pushed onto `cpu`'s deque.
    pub fn pushed_on(&self, cpu: usize) -> u64 {
        self.deques.get(cpu).map_or(0, StealDeque::pushed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::thread;

    fn deques(n: usize) -> Vec<StealDeque> {
        (0..n).map(StealDeque::new).collect()
    }

    fn words(n: usize) -> Vec<TaskWord> {
        (0..n).map(|_| TaskWord::new()).collect()
    }

    #[test]
    fn layout_is_checked() {
        let wrong = vec![StealDeque::new(0), StealDeque::new(0)];
        let tasks = words(2);
        assert_eq!(Sched::new(&wrong, &tasks).err(), Some(SchedError::BadLayout));
        let empty: Vec<StealDeque> = Vec::new();
        assert_eq!(Sched::new(&empty, &tasks).err(), Some(SchedError::BadLayout));
        let ok = deques(2);
        let too_many = words(CAPACITY + 1);
        assert_eq!(Sched::new(&ok, &too_many).err(), Some(SchedError::BadLayout));
        let most = words(CAPACITY);
        assert!(Sched::new(&ok, &most).is_ok());
    }

    #[test]
    fn own_queue_is_round_robin() {
        let d = deques(2);
        let t = words(3);
        let s = Sched::new(&d, &t).unwrap();
        for task in 0..3 {
            s.admit(0, task).unwrap();
        }
        let mut order = Vec::new();
        for _ in 0..7 {
            let pick = s.pick(0).unwrap().unwrap();
            assert!(!pick.stolen && !pick.migrated);
            order.push(pick.task);
            s.preempted(0, &pick).unwrap();
        }
        assert_eq!(order, vec![0, 1, 2, 0, 1, 2, 0]);
        assert_eq!(s.state(0).unwrap(), TaskState::Queued { last: 0, slices: 3 });
        assert_eq!(s.state(1).unwrap(), TaskState::Queued { last: 0, slices: 2 });
    }

    #[test]
    fn idle_cpu_steals_and_a_preempted_task_migrates() {
        let d = deques(3);
        let t = words(2);
        let s = Sched::new(&d, &t).unwrap();
        s.admit(1, 0).unwrap();
        s.admit(1, 1).unwrap();
        // A task that never ran moves without migrating a context.
        let first = s.pick(2).unwrap().unwrap();
        assert_eq!(first, Pick { task: 0, stolen: true, migrated: false, last: NO_CPU, slices: 0, cpu: 2 });
        s.preempted(2, &first).unwrap();
        // CPU 1 takes its own task, then CPU 0 steals task 0 from CPU 2.
        let own = s.pick(1).unwrap().unwrap();
        assert_eq!((own.task, own.stolen), (1, false));
        let moved = s.pick(0).unwrap().unwrap();
        assert_eq!(moved, Pick { task: 0, stolen: true, migrated: true, last: 2, slices: 1, cpu: 0 });
        assert_eq!(s.state(0).unwrap(), TaskState::Running { cpu: 0, slices: 1 });
        // A CPU that took a task back from its own queue did not migrate it.
        s.preempted(0, &moved).unwrap();
        let again = s.pick(0).unwrap().unwrap();
        assert_eq!((again.task, again.stolen, again.migrated), (0, false, false));
    }

    #[test]
    fn explicit_peer_claim_preserves_own_queue_and_exact_generation() {
        let d = deques(2);
        let t = words(2);
        let s = Sched::new(&d, &t).unwrap();
        assert_eq!(s.steal_from(0, 0), Err(SchedError::BadLayout));
        assert_eq!(s.steal_from(0, 2), Err(SchedError::NoSuchCpu));
        assert_eq!(s.steal_from(0, 1), Ok(None));
        s.admit(0, 0).unwrap();
        s.admit(1, 1).unwrap();
        let first = [s.pick(0).unwrap().unwrap(), s.pick(1).unwrap().unwrap()];
        let mut current = first;
        for round in 1..=5 {
            for cpu in 0..2 {
                assert_eq!(s.preempted(cpu, &current[cpu]), Ok(round));
                assert_eq!(s.preempted(cpu, &current[cpu]), Err(SchedError::WrongState));
            }
            assert_eq!(s.queued_on(0), 1);
            assert_eq!(s.queued_on(1), 1);
            let next0 = s.steal_from(0, 1).unwrap().unwrap();
            assert_eq!(s.queued_on(0), 1);
            assert_eq!(s.steal_from(0, 1), Ok(None));
            let next1 = s.steal_from(1, 0).unwrap().unwrap();
            current = [next0, next1];
            for cpu in 0..2 {
                assert_eq!(current[cpu].task(), cpu ^ (round as usize & 1));
                assert_eq!(current[cpu].slices(), round);
                assert!(current[cpu].stolen && current[cpu].migrated);
                if round > 1 {
                    assert_eq!(s.preempted(cpu, &first[cpu]), Err(SchedError::WrongState));
                }
            }
        }
        for cpu in 0..2 {
            assert_eq!(s.retire(cpu, &current[cpu]), Ok(6));
            assert_eq!(s.queued_on(cpu), 0);
        }
    }

    #[test]
    fn steals_look_at_the_next_cpus_in_turn() {
        let d = deques(4);
        let t = words(2);
        let s = Sched::new(&d, &t).unwrap();
        s.admit(1, 0).unwrap();
        s.admit(3, 1).unwrap();
        // CPU 2 looks at itself, then 3, then 0, then 1.
        assert_eq!(s.pick(2).unwrap().unwrap().task, 1);
        assert_eq!(s.pick(2).unwrap().unwrap().task, 0);
        assert_eq!(s.pick(2).unwrap(), None);
    }

    #[test]
    fn only_the_exact_running_claim_can_give_a_task_back() {
        let d = deques(2);
        let t = words(1);
        let s = Sched::new(&d, &t).unwrap();
        s.admit(0, 0).unwrap();
        assert_eq!(s.admit(0, 0), Err(SchedError::WrongState));
        let first = s.pick(1).unwrap().unwrap();
        assert_eq!(s.preempted(0, &first), Err(SchedError::WrongState));
        assert_eq!(s.retire(0, &first), Err(SchedError::WrongState));
        assert_eq!(s.preempted(1, &first), Ok(1));
        assert_eq!(s.preempted(1, &first), Err(SchedError::WrongState));
        let second = s.pick(1).unwrap().unwrap();
        assert_eq!(second.slices(), 1);
        assert_eq!(s.preempted(1, &first), Err(SchedError::WrongState));
        assert_eq!(s.block(1, &first), Err(SchedError::WrongState));
        assert_eq!(s.retire(1, &first), Err(SchedError::WrongState));
        assert_eq!(s.state(0), Ok(TaskState::Running { cpu: 1, slices: 1 }));
        assert_eq!(s.retire(1, &second), Ok(2));
        assert_eq!(s.state(0), Ok(TaskState::Done { last: 1, slices: 2 }));
        assert_eq!(s.retire(1, &second), Err(SchedError::WrongState));
        assert_eq!(s.pick(0), Ok(None));
        assert_eq!(s.pick(1), Ok(None));
    }

    #[test]
    fn blocked_tasks_stay_off_queues_until_the_matching_wait_is_woken() {
        let d = deques(2);
        let t = words(1);
        let s = Sched::new(&d, &t).unwrap();
        s.admit(0, 0).unwrap();
        let first = s.pick(0).unwrap().unwrap();
        assert_eq!(s.block(1, &first), Err(SchedError::WrongState));
        let first_wait = s.block(0, &first).unwrap();
        assert_eq!(first_wait.completed_slices(), 1);
        assert_eq!(s.state(0), Ok(TaskState::Blocked { last: 0, slices: 1 }));
        assert_eq!(s.retire(0, &first), Err(SchedError::WrongState));
        assert_eq!(s.pick(0), Ok(None));
        assert_eq!(s.pick(1), Ok(None));
        s.wake_blocked(1, first_wait).unwrap();
        assert_eq!(s.wake_blocked(0, first_wait), Err(SchedError::WrongState));
        let second = s.pick(1).unwrap().unwrap();
        assert_eq!((second.task(), second.slices(), second.migrated), (0, 1, true));
        let second_wait = s.block(1, &second).unwrap();
        assert_eq!(second_wait.completed_slices(), 2);
        assert_eq!(s.wake_blocked(0, first_wait), Err(SchedError::WrongState));
        assert_eq!(s.cancel_blocked(0, first_wait), Err(SchedError::WrongState));
        assert_eq!(s.state(0), Ok(TaskState::Blocked { last: 1, slices: 2 }));
        s.wake_blocked(0, second_wait).unwrap();
        let third = s.pick(0).unwrap().unwrap();
        assert_eq!((third.task(), third.slices(), third.migrated), (0, 2, true));
        assert_eq!(s.retire(0, &third), Ok(3));
        assert_eq!(s.wake_blocked(1, second_wait), Err(SchedError::WrongState));
    }

    #[test]
    fn concurrent_wakers_publish_only_one_token() {
        let d = deques(3);
        let t = words(1);
        let s = Sched::new(&d, &t).unwrap();
        s.admit(0, 0).unwrap();
        let pick = s.pick(0).unwrap().unwrap();
        let ticket = s.block(0, &pick).unwrap();
        let start = std::sync::Barrier::new(2);
        let (first, second) = thread::scope(|scope| {
            let first = scope.spawn(|| {
                start.wait();
                s.wake_blocked(1, ticket)
            });
            let second = scope.spawn(|| {
                start.wait();
                s.wake_blocked(2, ticket)
            });
            (first.join().unwrap(), second.join().unwrap())
        });
        assert!(matches!((first, second), (Ok(()), Err(SchedError::WrongState)) | (Err(SchedError::WrongState), Ok(()))));
        assert_eq!(s.pushed_on(1) + s.pushed_on(2), 1);
        assert_eq!(s.pick(0).unwrap().unwrap().slices(), ticket.completed_slices());
        assert_eq!(s.pick(1), Ok(None));
        assert_eq!(s.pick(2), Ok(None));
    }

    #[test]
    fn wake_racing_cancel_has_one_winner() {
        for _ in 0..128 {
            let d = deques(3);
            let t = words(1);
            let s = Sched::new(&d, &t).unwrap();
            s.admit(0, 0).unwrap();
            let pick = s.pick(0).unwrap().unwrap();
            let ticket = s.block(0, &pick).unwrap();
            let barrier = std::sync::Barrier::new(2);
            let (wake, cancel) = thread::scope(|scope| {
                let wake = scope.spawn(|| { barrier.wait(); s.wake_blocked(1, ticket) });
                let cancel = scope.spawn(|| { barrier.wait(); s.cancel_blocked(2, ticket) });
                (wake.join().unwrap(), cancel.join().unwrap())
            });
            match (wake, cancel) {
                (Ok(()), Err(SchedError::WrongState)) => {
                    let resumed = s.pick(2).unwrap().unwrap();
                    assert_eq!(resumed.slices(), 1);
                    assert_eq!(s.retire(2, &resumed), Ok(2));
                    assert_eq!(s.pushed_on(1), 1);
                }
                (Err(SchedError::WrongState), Ok(())) => {
                    assert_eq!(s.state(0), Ok(TaskState::Done { last: 0, slices: 1 }));
                    assert_eq!(s.pushed_on(1), 0);
                }
                other => panic!("two winners or no winner: {other:?}"),
            }
            assert_eq!(s.wake_blocked(0, ticket), Err(SchedError::WrongState));
            assert_eq!(s.cancel_blocked(0, ticket), Err(SchedError::WrongState));
            assert_eq!(s.pick(0), Ok(None));
        }
    }

    #[test]
    fn failed_wake_publication_leaves_the_wait_retryable() {
        let d = deques(2);
        let t = words(1);
        let s = Sched::new(&d, &t).unwrap();
        s.admit(0, 0).unwrap();
        let pick = s.pick(0).unwrap().unwrap();
        let ticket = s.block(0, &pick).unwrap();
        for _ in 0..CAPACITY {
            d[1].push(1, 99).unwrap();
        }
        assert_eq!(s.wake_blocked(1, ticket), Err(SchedError::Deque(DequeError::Full)));
        assert_eq!(s.state(0), Ok(TaskState::Blocked { last: 0, slices: 1 }));
        assert_eq!(d[1].steal(), Steal::Taken(99));
        assert_eq!(s.wake_blocked(1, ticket), Ok(()));
        assert_eq!(s.state(0), Ok(TaskState::Queued { last: 0, slices: 1 }));
    }

    #[test]
    fn stale_token_cannot_claim_a_newer_queue_publication() {
        let d = deques(2);
        let t = words(1);
        let s = Sched::new(&d, &t).unwrap();
        s.admit(0, 0).unwrap();
        let first = s.pick(0).unwrap().unwrap();
        d[1].push(1, token(0, 0)).unwrap();
        assert_eq!(s.preempted(0, &first), Ok(1));
        assert_eq!(s.pick(1), Err(SchedError::WrongState));
        assert_eq!(s.state(0), Ok(TaskState::Queued { last: 0, slices: 1 }));
        let current = s.pick(1).unwrap().unwrap();
        assert_eq!(current.slices(), 1);
        assert_eq!(s.retire(1, &current), Ok(2));
        assert_eq!(s.pick(0), Ok(None));
    }

    #[test]
    fn bad_indices_are_refused() {
        let d = deques(2);
        let t = words(1);
        let s = Sched::new(&d, &t).unwrap();
        assert_eq!(s.admit(2, 0), Err(SchedError::NoSuchCpu));
        assert_eq!(s.admit(0, 1), Err(SchedError::NoSuchTask));
        assert_eq!(s.pick(2), Err(SchedError::NoSuchCpu));
        assert_eq!(s.state(1), Err(SchedError::NoSuchTask));
        // Nothing was queued by the refused calls.
        assert_eq!(s.pick(0).unwrap(), None);
        assert_eq!(s.state(0).unwrap(), TaskState::Unused);
    }

    #[test]
    fn a_token_seen_twice_is_refused() {
        let d = deques(2);
        let t = words(1);
        let s = Sched::new(&d, &t).unwrap();
        s.admit(0, 0).unwrap();
        // Forge a second token for the same task on CPU 1's deque.
        d[1].push(1, token(0, 0)).unwrap();
        assert_eq!(s.pick(0).unwrap().unwrap().task, 0);
        // CPU 1 takes the stray token while task 0 runs on CPU 0.
        assert_eq!(s.pick(1), Err(SchedError::WrongState));
        assert_eq!(s.state(0).unwrap(), TaskState::Running { cpu: 0, slices: 0 });
        // A token that names no task.
        d[1].push(1, 7).unwrap();
        assert_eq!(s.pick(1), Err(SchedError::BadToken));
    }

    #[test]
    fn slices_and_last_cpu_survive_requeues() {
        let d = deques(2);
        let t = words(1);
        let s = Sched::new(&d, &t).unwrap();
        s.admit(0, 0).unwrap();
        for slice in 0..10u32 {
            let cpu = (slice % 2) as usize;
            let pick = s.pick(cpu).unwrap().unwrap();
            assert_eq!(pick.slices, slice);
            assert_eq!(pick.migrated, slice > 0);
            assert_eq!(s.preempted(cpu, &pick), Ok(slice + 1));
        }
        assert_eq!(s.pushed_on(0) + s.pushed_on(1), 11);
        assert_eq!(s.queued_on(0) + s.queued_on(1), 1);
    }

    /// Four threads stand for four CPUs. CPU 0 admits every task and runs
    /// one slice of each, then the others start and must steal. Every
    /// slice checks that no other thread is inside the same task.
    #[test]
    fn concurrent_cpus_never_share_a_task_and_finish_every_slice() {
        const CPUS: usize = 4;
        const TASKS: usize = 24;
        const SLICES: u32 = 40;
        let d: &'static [StealDeque] = Vec::leak(deques(CPUS));
        let t: &'static [TaskWord] = Vec::leak(words(TASKS));
        let inside: Arc<Vec<AtomicBool>> = Arc::new((0..TASKS).map(|_| AtomicBool::new(false)).collect());
        let work: Arc<Vec<AtomicUsize>> = Arc::new((0..TASKS).map(|_| AtomicUsize::new(0)).collect());
        let done = Arc::new(AtomicUsize::new(0));
        let go = Arc::new(AtomicBool::new(false));
        let first = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for cpu in 0..CPUS {
            let (inside, work, done, go, first) =
                (inside.clone(), work.clone(), done.clone(), go.clone(), first.clone());
            handles.push(thread::spawn(move || {
                let s = Sched::new(d, t).unwrap();
                let (mut picks, mut migrations, mut steals) = (0u64, 0u64, 0u64);
                let run = |pick: Pick| {
                    assert!(!inside[pick.task].swap(true, Ordering::AcqRel), "task shared");
                    for _ in 0..50 {
                        work[pick.task].fetch_add(1, Ordering::Relaxed);
                    }
                    inside[pick.task].store(false, Ordering::Release);
                };
                if cpu == 0 {
                    for task in 0..TASKS {
                        s.admit(0, task).unwrap();
                    }
                    for _ in 0..TASKS {
                        let pick = s.pick(0).unwrap().unwrap();
                        run(pick);
                        s.preempted(0, &pick).unwrap();
                        picks += 1;
                    }
                    go.store(true, Ordering::Release);
                    while first.load(Ordering::Acquire) < CPUS - 1 {
                        std::hint::spin_loop();
                    }
                } else {
                    while !go.load(Ordering::Acquire) {
                        std::hint::spin_loop();
                    }
                }
                let mut counted = cpu == 0;
                while done.load(Ordering::Acquire) < TASKS {
                    let Some(pick) = s.pick(cpu).unwrap() else {
                        std::hint::spin_loop();
                        continue;
                    };
                    picks += 1;
                    migrations += u64::from(pick.migrated);
                    steals += u64::from(pick.stolen);
                    run(pick);
                    if pick.slices + 1 == SLICES {
                        assert_eq!(s.retire(cpu, &pick), Ok(SLICES));
                        done.fetch_add(1, Ordering::AcqRel);
                    } else {
                        assert_eq!(s.preempted(cpu, &pick), Ok(pick.slices + 1));
                    }
                    if !counted {
                        // Hold on until every CPU has run a slice, so two
                        // fast CPUs cannot finish the work before a slow
                        // one starts.
                        counted = true;
                        first.fetch_add(1, Ordering::AcqRel);
                        while first.load(Ordering::Acquire) < CPUS - 1 {
                            std::hint::spin_loop();
                        }
                    }
                }
                (cpu, picks, migrations, steals)
            }));
        }
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let s = Sched::new(d, t).unwrap();
        let total: u64 = results.iter().map(|r| r.1).sum();
        assert_eq!(total, TASKS as u64 * SLICES as u64);
        for task in 0..TASKS {
            assert!(matches!(s.state(task).unwrap(), TaskState::Done { slices: SLICES, .. }));
            assert_eq!(work[task].load(Ordering::Relaxed), 50 * SLICES as usize);
        }
        // Every thread but CPU 0 began with a stolen, already preempted task.
        for &(cpu, picks, migrations, steals) in &results[1..] {
            assert!(picks > 0 && steals > 0 && migrations > 0, "cpu {cpu}");
        }
        for cpu in 0..CPUS {
            assert_eq!(s.queued_on(cpu), 0);
        }
        let pushes: u64 = (0..CPUS).map(|cpu| s.pushed_on(cpu)).sum();
        // One admit per task plus one requeue per slice that did not retire it.
        assert_eq!(pushes, TASKS as u64 * SLICES as u64);
    }
}
