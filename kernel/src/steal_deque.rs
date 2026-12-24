//! Bounded work-stealing deque: one owner CPU pushes and pops at the
//! bottom (newest first), any other CPU steals from the top (oldest first).
//!
//! This is the fixed-capacity form of the Chase-Lev deque, with the memory
//! orderings of Lê, Pop, Cohen and Zappa Nardelli, "Correct and Efficient
//! Work-Stealing for Weak Memory Models" (PPoPP 2013), without the growable
//! buffer: a push onto a full deque fails instead of reallocating, so the
//! kernel needs no heap here. Jobs are nonzero `u64` tokens held in atomic
//! slots, so a thief that loses a race reads a whole (possibly newer) token
//! and then fails its claim; it never sees a torn value.
//!
//! Every slot is claimed by exactly one compare-and-swap on `top` or, for
//! the owner's last element, by the owner's pop: each pushed token is taken
//! at most once and, once the deque reports empty to the owner with no
//! thief in flight, at least once. The owner check makes a push or pop from
//! another CPU fail closed instead of corrupting `bottom`.
//!
//! No interrupts, locks or allocation. Host tests run with `rustc --test`
//! and include a threaded stress test with concurrent thieves.

use core::sync::atomic::{AtomicI64, AtomicU64, Ordering, fence};

/// Slots per deque. A power of two, so a slot index is a mask.
pub const CAPACITY: usize = 64;
const MASK: i64 = CAPACITY as i64 - 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DequeError {
    /// Push or pop from a CPU that does not own the deque.
    WrongCpu,
    /// Push with every slot occupied.
    Full,
    /// Zero is reserved for "no job".
    ZeroToken,
}

/// What a steal found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Steal {
    Empty,
    /// Another CPU claimed the same element first; try again.
    Retry,
    Taken(u64),
}

pub struct StealDeque {
    owner: usize,
    top: AtomicI64,
    bottom: AtomicI64,
    /// Pushes accepted. `bottom` cannot serve: a pop lowers it for good.
    pushes: AtomicU64,
    slots: [AtomicU64; CAPACITY],
}

impl StealDeque {
    pub const fn new(owner: usize) -> Self {
        Self {
            owner,
            top: AtomicI64::new(0),
            bottom: AtomicI64::new(0),
            pushes: AtomicU64::new(0),
            slots: [const { AtomicU64::new(0) }; CAPACITY],
        }
    }

    /// The CPU that may push and pop.
    #[cfg(any(test, any(feature = "ap-ring3-repeated-scheduler-smoke", feature = "ap-sched-smoke")))]
    pub const fn owner(&self) -> usize {
        self.owner
    }

    /// Owner only: add a job at the bottom.
    pub fn push(&self, cpu: usize, token: u64) -> Result<(), DequeError> {
        if cpu != self.owner {
            return Err(DequeError::WrongCpu);
        }
        if token == 0 {
            return Err(DequeError::ZeroToken);
        }
        let bottom = self.bottom.load(Ordering::Relaxed);
        let top = self.top.load(Ordering::Acquire);
        // `top` only grows, so a stale value can only overstate the length.
        if bottom - top >= CAPACITY as i64 {
            return Err(DequeError::Full);
        }
        self.slots[(bottom & MASK) as usize].store(token, Ordering::Relaxed);
        fence(Ordering::Release);
        self.bottom.store(bottom + 1, Ordering::Relaxed);
        self.pushes.fetch_add(1, Ordering::Release);
        Ok(())
    }

    /// Owner only: take the newest job, or None when empty.
    #[cfg(any(test, feature = "ap-steal-smoke"))]
    pub fn pop(&self, cpu: usize) -> Result<Option<u64>, DequeError> {
        if cpu != self.owner {
            return Err(DequeError::WrongCpu);
        }
        let bottom = self.bottom.load(Ordering::Relaxed) - 1;
        self.bottom.store(bottom, Ordering::Relaxed);
        fence(Ordering::SeqCst);
        let top = self.top.load(Ordering::Relaxed);
        if top > bottom {
            // Empty: undo the reservation.
            self.bottom.store(bottom + 1, Ordering::Relaxed);
            return Ok(None);
        }
        let token = self.slots[(bottom & MASK) as usize].load(Ordering::Relaxed);
        if top < bottom {
            // More than one element: thieves cannot reach this one.
            return Ok(Some(token));
        }
        // The last element: race the thieves for it through `top`.
        let won = self
            .top
            .compare_exchange(top, top + 1, Ordering::SeqCst, Ordering::Relaxed)
            .is_ok();
        self.bottom.store(bottom + 1, Ordering::Relaxed);
        Ok(won.then_some(token))
    }

    /// Any CPU other than the owner: take the oldest job.
    pub fn steal(&self) -> Steal {
        let top = self.top.load(Ordering::Acquire);
        fence(Ordering::SeqCst);
        let bottom = self.bottom.load(Ordering::Acquire);
        if top >= bottom {
            return Steal::Empty;
        }
        let token = self.slots[(top & MASK) as usize].load(Ordering::Relaxed);
        if self
            .top
            .compare_exchange(top, top + 1, Ordering::SeqCst, Ordering::Relaxed)
            .is_err()
        {
            return Steal::Retry;
        }
        Steal::Taken(token)
    }

    /// Jobs currently queued as far as this CPU can see; exact only when no
    /// other CPU is using the deque.
    pub fn len(&self) -> usize {
        let top = self.top.load(Ordering::Acquire);
        let bottom = self.bottom.load(Ordering::Acquire);
        (bottom - top).max(0) as usize
    }

    #[cfg(any(test, feature = "ap-steal-smoke"))]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Total pushes ever accepted.
    pub fn pushed(&self) -> u64 {
        self.pushes.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize};
    use std::thread;

    #[test]
    fn owner_pops_newest_and_thieves_steal_oldest() {
        let deque = StealDeque::new(1);
        for token in 1..=4 {
            deque.push(1, token).unwrap();
        }
        assert_eq!(deque.len(), 4);
        assert_eq!(deque.steal(), Steal::Taken(1));
        assert_eq!(deque.pop(1), Ok(Some(4)));
        assert_eq!(deque.steal(), Steal::Taken(2));
        assert_eq!(deque.pop(1), Ok(Some(3)));
        assert_eq!(deque.pop(1), Ok(None));
        assert_eq!(deque.steal(), Steal::Empty);
        assert!(deque.is_empty());
        // The empty pop left bottom where it was.
        deque.push(1, 9).unwrap();
        assert_eq!(deque.steal(), Steal::Taken(9));
        // Pops do not reduce the count of accepted pushes.
        assert_eq!(deque.pushed(), 5);
    }

    #[test]
    fn other_cpus_cannot_push_or_pop_and_zero_is_refused() {
        let deque = StealDeque::new(2);
        assert_eq!(deque.push(1, 5), Err(DequeError::WrongCpu));
        assert_eq!(deque.pop(3), Err(DequeError::WrongCpu));
        assert_eq!(deque.push(2, 0), Err(DequeError::ZeroToken));
        assert!(deque.is_empty());
    }

    #[test]
    fn full_deque_refuses_and_wraps_after_draining() {
        let deque = StealDeque::new(0);
        for round in 0..3u64 {
            for slot in 0..CAPACITY as u64 {
                deque.push(0, round * 1000 + slot + 1).unwrap();
            }
            assert_eq!(deque.push(0, 99_999), Err(DequeError::Full));
            for slot in 0..CAPACITY as u64 {
                assert_eq!(deque.steal(), Steal::Taken(round * 1000 + slot + 1));
            }
            assert_eq!(deque.steal(), Steal::Empty);
        }
        assert_eq!(deque.pushed(), 3 * CAPACITY as u64);
    }

    #[test]
    fn single_element_goes_to_exactly_one_side() {
        let deque = StealDeque::new(0);
        deque.push(0, 7).unwrap();
        assert_eq!(deque.steal(), Steal::Taken(7));
        assert_eq!(deque.pop(0), Ok(None));
        deque.push(0, 8).unwrap();
        assert_eq!(deque.pop(0), Ok(Some(8)));
        assert_eq!(deque.steal(), Steal::Empty);
    }

    /// The owner pushes and pops while three thieves steal; every token
    /// must be taken exactly once, by someone.
    #[test]
    fn concurrent_thieves_take_every_job_exactly_once() {
        const JOBS: usize = 20_000;
        let mut total_stolen = 0;
        for _ in 0..20 {
            let deque = Arc::new(StealDeque::new(0));
            let taken: Arc<Vec<AtomicU8>> =
                Arc::new((0..=JOBS).map(|_| AtomicU8::new(0)).collect());
            let done = Arc::new(AtomicBool::new(false));
            let stolen = Arc::new(AtomicUsize::new(0));
            let thieves: Vec<_> = (0..3)
                .map(|_| {
                    let (deque, taken, done, stolen) =
                        (deque.clone(), taken.clone(), done.clone(), stolen.clone());
                    thread::spawn(move || {
                        loop {
                            match deque.steal() {
                                Steal::Taken(token) => {
                                    taken[token as usize].fetch_add(1, Ordering::Relaxed);
                                    stolen.fetch_add(1, Ordering::Relaxed);
                                }
                                Steal::Retry => {}
                                Steal::Empty if done.load(Ordering::Acquire) => break,
                                Steal::Empty => thread::yield_now(),
                            }
                        }
                    })
                })
                .collect();
            let mut next = 1usize;
            let mut popped = 0usize;
            while next <= JOBS {
                // Push a burst, then pop a little: both ends stay busy.
                for _ in 0..7 {
                    if next > JOBS {
                        break;
                    }
                    match deque.push(0, next as u64) {
                        Ok(()) => next += 1,
                        Err(DequeError::Full) => break,
                        Err(error) => panic!("{error:?}"),
                    }
                }
                for _ in 0..2 {
                    if let Some(token) = deque.pop(0).unwrap() {
                        taken[token as usize].fetch_add(1, Ordering::Relaxed);
                        popped += 1;
                    }
                }
            }
            while let Some(token) = deque.pop(0).unwrap() {
                taken[token as usize].fetch_add(1, Ordering::Relaxed);
                popped += 1;
            }
            done.store(true, Ordering::Release);
            for thief in thieves {
                thief.join().unwrap();
            }
            assert!(deque.is_empty());
            assert_eq!(deque.pushed(), JOBS as u64);
            assert_eq!(popped + stolen.load(Ordering::Relaxed), JOBS);
            total_stolen += stolen.load(Ordering::Relaxed);
            for token in 1..=JOBS {
                assert_eq!(taken[token].load(Ordering::Relaxed), 1, "token {token}");
            }
        }
        // The thieves really did run concurrently with the owner.
        assert!(total_stolen > 0);
    }
}
