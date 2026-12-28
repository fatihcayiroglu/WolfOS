//! When an application processor (AP) of the desktop may sleep, when it
//! must be rung, and when one that stays quiet is given up (ADR-0461).
//!
//! No hardware here: `ap_desktop` halts the AP and sends the interrupts,
//! `user_app` keeps one `Watch` per AP.

use core::sync::atomic::{AtomicBool, Ordering};

/// The agreement between an AP about to sleep and the BSP giving it work.
///
/// The AP says it sleeps and then looks for work; the BSP publishes work
/// and then looks whether the AP sleeps. All four accesses are SeqCst, so
/// at least one of the two sees the other: either the AP stays awake or
/// the BSP rings. The AP looks with interrupts off and lets them in only
/// as it halts, so a ring in between ends the halt at once.
pub struct Rest {
    asleep: AtomicBool,
}

impl Rest {
    pub const fn new() -> Self {
        Self { asleep: AtomicBool::new(false) }
    }

    /// The AP, interrupts off: run `halt` unless there is `work`, which
    /// must read what the BSP publishes with SeqCst. `halt` returns after
    /// any interrupt, a ring or not: look for work again.
    pub fn sleep(&self, work: impl FnOnce() -> bool, halt: impl FnOnce()) {
        self.asleep.store(true, Ordering::SeqCst);
        if !work() {
            halt();
        }
        self.asleep.store(false, Ordering::SeqCst);
    }

    /// The BSP, after it published work with SeqCst: whether to ring. True
    /// for an AP that is just waking costs one interrupt and nothing else.
    pub fn must_ring(&self) -> bool {
        self.asleep.load(Ordering::SeqCst)
    }
}

/// Ticks an AP that runs no program may be quiet before it is asked for a
/// sign of life: a sleeping one gives none by itself.
pub const ASK_TICKS: u64 = 100;
/// Ticks a heartbeat may stand still while a program runs before the slice
/// is called back, and ticks an AP has to answer that or being asked: far
/// longer than any slice (2 ticks) or handover, so that an emulated CPU
/// the host was slow to run is not mistaken for a dead one.
pub const STALL_TICKS: u64 = 300;

/// What the BSP is to do about an AP now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// Ring it: a live AP wakes and counts a beat.
    Ask,
    /// Call the slice it runs back.
    Recall,
    /// It never answered: take it out of use.
    GiveUp,
}

/// One AP's heartbeat as the BSP last saw it.
#[derive(Clone, Copy, Debug)]
pub struct Watch {
    beat: u64,
    since: u64,
    /// When it was first asked or called back, and last, since it beat.
    asked: Option<(u64, u64)>,
}

impl Watch {
    pub const fn new() -> Self {
        Self { beat: 0, since: 0, asked: None }
    }

    /// The BSP sees `beat` at tick `now`; `running`: a program's slice runs
    /// there. An AP is given up only `STALL_TICKS` after it was asked, so
    /// time the BSP spent elsewhere never counts against a sleeping one.
    pub fn look(&mut self, beat: u64, running: bool, now: u64) -> Step {
        if beat != self.beat {
            *self = Self { beat, since: now, asked: None };
            return Step::Nothing;
        }
        match self.asked {
            Some((first, _)) if now.saturating_sub(first) >= STALL_TICKS => Step::GiveUp,
            // Again at most once a tick, in case a ring could not be sent.
            Some((first, last)) if !running && now > last => {
                self.asked = Some((first, now));
                Step::Ask
            }
            Some(_) => Step::Nothing,
            None => {
                let quiet = now.saturating_sub(self.since);
                if quiet < if running { STALL_TICKS } else { ASK_TICKS } {
                    return Step::Nothing;
                }
                self.asked = Some((now, now));
                if running { Step::Recall } else { Step::Ask }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{
            Arc,
            atomic::{AtomicU64, AtomicUsize},
        },
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn work_already_there_keeps_the_core_awake() {
        let rest = Rest::new();
        rest.sleep(|| true, || panic!("halted with work waiting"));
        assert!(!rest.must_ring());
    }

    #[test]
    fn a_core_is_rung_from_before_it_looks_until_it_is_back() {
        let rest = Rest::new();
        assert!(!rest.must_ring());
        let halted = AtomicUsize::new(0);
        rest.sleep(
            || {
                // Work published after this look finds the core asleep.
                assert!(rest.must_ring());
                false
            },
            || {
                assert!(rest.must_ring());
                halted.fetch_add(1, Ordering::Relaxed);
            },
        );
        assert_eq!(halted.load(Ordering::Relaxed), 1);
        assert!(!rest.must_ring());
    }

    /// Two threads as BSP and AP. `park` is `sti; hlt`: an `unpark` that
    /// comes first ends it at once, as a pending interrupt does. No ring
    /// but the BSP's comes, so one lost wakeup stops the run.
    #[test]
    fn no_wakeup_is_lost_between_two_threads() {
        const ORDERS: u64 = 200_000;
        let shared = Arc::new((Rest::new(), AtomicU64::new(0), AtomicU64::new(0)));
        let ap = {
            let shared = Arc::clone(&shared);
            thread::spawn(move || {
                let (rest, ordered, done) = &*shared;
                let mut served = 0;
                while served < ORDERS {
                    if ordered.load(Ordering::SeqCst) > served {
                        served += 1;
                        done.store(served, Ordering::SeqCst);
                    } else {
                        rest.sleep(|| ordered.load(Ordering::SeqCst) > served, thread::park);
                    }
                }
            })
        };
        let (rest, ordered, done) = &*shared;
        for order in 1..=ORDERS {
            ordered.store(order, Ordering::SeqCst);
            if rest.must_ring() {
                ap.thread().unpark();
            }
            let start = Instant::now();
            while done.load(Ordering::SeqCst) < order {
                assert!(start.elapsed() < Duration::from_secs(20), "order {order} never seen");
                core::hint::spin_loop();
            }
        }
        ap.join().unwrap();
    }

    #[test]
    fn a_sleeping_core_that_answers_is_never_given_up() {
        let mut watch = Watch::new();
        let (mut beat, mut asks) = (1, 0);
        for now in 0..100_000 {
            match watch.look(beat, false, now) {
                Step::Nothing => {}
                Step::Ask => {
                    asks += 1;
                    beat += 1;
                }
                step => panic!("{step:?} at {now}"),
            }
        }
        // About once a second, no more: it sleeps in between.
        assert!((900..=1000).contains(&asks), "{asks} asks");
    }

    #[test]
    fn time_the_bsp_spent_elsewhere_does_not_count_against_a_sleeping_core() {
        let mut watch = Watch::new();
        assert_eq!(watch.look(7, false, 10), Step::Nothing);
        assert_eq!(watch.look(7, false, 5000), Step::Ask);
        assert_eq!(watch.look(8, false, 9000), Step::Nothing);
        assert_eq!(watch.look(8, false, 9001), Step::Nothing);
    }

    #[test]
    fn a_core_that_never_answers_is_given_up() {
        let mut watch = Watch::new();
        assert_eq!(watch.look(7, false, 10), Step::Nothing);
        assert_eq!(watch.look(7, false, 10 + ASK_TICKS - 1), Step::Nothing);
        let asked = 10 + ASK_TICKS;
        assert_eq!(watch.look(7, false, asked), Step::Ask);
        assert_eq!(watch.look(7, false, asked), Step::Nothing, "once a tick");
        assert_eq!(watch.look(7, false, asked + 1), Step::Ask);
        assert_eq!(watch.look(7, false, asked + STALL_TICKS), Step::GiveUp);
    }

    #[test]
    fn a_running_slice_is_called_back_once_and_then_given_up() {
        let mut watch = Watch::new();
        assert_eq!(watch.look(7, true, 10), Step::Nothing);
        assert_eq!(watch.look(7, true, 10 + STALL_TICKS - 1), Step::Nothing);
        let called = 10 + STALL_TICKS;
        assert_eq!(watch.look(7, true, called), Step::Recall);
        assert_eq!(watch.look(7, true, called + STALL_TICKS - 1), Step::Nothing);
        assert_eq!(watch.look(7, true, called + STALL_TICKS), Step::GiveUp);
        assert_eq!(watch.look(8, true, called + STALL_TICKS), Step::Nothing);
    }
}
