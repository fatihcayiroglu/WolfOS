//! How long the first processor may sleep, and how many ticks of the clock
//! passed meanwhile (ADR-0507).
//!
//! The clock is a counter that runs down from `divisor` 100 times a second
//! and tells of each end with an interrupt. While the processor sleeps that
//! interrupt is held off, and the controller remembers one of them. A second
//! timer wakes it. Afterwards the ticks missed are counted by both: the second
//! timer says roughly how many, and where the counter stands says exactly.

/// Less than this is not worth the way in and out.
pub const LEAST_TICKS: u64 = 3;
/// The longest sleep, in ticks: whoever watches the other processors looks at
/// least so often.
pub const MOST_TICKS: u64 = 100;
/// How many times as long as the second timer was measured for it is trusted.
/// Then a measurement may be off by 5 percent, and what is counted is still off
/// by less than half a tick.
const TRUST: u64 = 10;
/// Clocks of the counter the second timer wakes late: half a millisecond. By then
/// the last tick is over and its interrupt has come, also from a virtual
/// machine's counter, which tells of it after it reads so.
const LATE: u64 = 600;

/// Clocks of the counter since its last tick, when it stands at `count`.
fn phase(count: u16, divisor: u16) -> u64 {
    u64::from(divisor.saturating_sub(count))
}

/// The second timer against the counter: its counts for `clocks` clocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rate {
    counts: u64,
    clocks: u64,
}

impl Rate {
    /// None if one of them did not move, or as fast as no such timer is.
    pub fn new(counts: u32, clocks: u64) -> Option<Self> {
        let counts = u64::from(counts);
        (clocks >= 1000 && counts >= clocks / 64 && counts <= clocks.saturating_mul(4096)).then_some(Self { counts, clocks })
    }
    fn counts(&self, clocks: u64) -> u64 {
        clocks.saturating_mul(self.counts) / self.clocks
    }
    fn clocks(&self, counts: u64) -> u64 {
        counts.saturating_mul(self.clocks) / self.counts
    }

    /// What to start the second timer with, for a sleep until the counter,
    /// which stands at `count`, told of `ticks` more ticks. None if that is
    /// not worth it, or more than the timer holds.
    pub fn alarm(&self, ticks: u64, count: u16, divisor: u16) -> Option<u32> {
        if ticks < LEAST_TICKS || count == 0 || count > divisor {
            return None;
        }
        // A timer that holds less, or is less well known, is asked for less.
        let most = self.clocks(u64::from(u32::MAX)).min(self.clocks * TRUST) / u64::from(divisor);
        let ticks = ticks.min(MOST_TICKS).min(most);
        if ticks < LEAST_TICKS {
            return None;
        }
        u32::try_from(self.counts(ticks * u64::from(divisor) - phase(count, divisor) + LATE)).ok().filter(|&counts| counts > 0)
    }

    /// What a sleep of `counts` in which the counter ended `ticks` ticks says
    /// of the second timer, if that is more than was known: the longer it is
    /// measured the less it matters when exactly the two were read.
    pub fn refine(&mut self, counts: u32, ticks: u64, before: u16, after: u16, divisor: u16) {
        let clocks = (ticks * u64::from(divisor) + phase(after, divisor)).saturating_sub(phase(before, divisor));
        if clocks > self.clocks && let Some(better) = Self::new(counts, clocks) {
            *self = better;
        }
    }

    /// Ticks the counter ended while the second timer ran `counts` counts and
    /// it went from `before` to `after`.
    pub fn passed(&self, counts: u32, before: u16, after: u16, divisor: u16) -> u64 {
        let divisor64 = u64::from(divisor.max(1));
        let slept = self.clocks(u64::from(counts)) + phase(before, divisor);
        // `slept` is about `ticks * divisor + phase(after)`: the nearest whole
        // number of ticks, for the two timers don't run quite alike.
        (slept + divisor64 / 2).saturating_sub(phase(after, divisor)) / divisor64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIVISOR: u16 = 11_931;

    /// Where the counter stands `clocks` after a tick.
    fn stands(clocks: u64) -> u16 {
        DIVISOR - (clocks % u64::from(DIVISOR)) as u16
    }

    #[test]
    fn a_whole_sleep_ends_just_after_its_last_tick() {
        for (counts, clocks) in [(6_204_000u32, 119_310u64), (6_285_000, 120_000), (100_000, 119_310), (2000, 120_000)] {
            let rate = Rate::new(counts, clocks).unwrap();
            for start in [0, 1, 5000, 11_900] {
                for ticks in [3, 17, 100] {
                    let Some(alarm) = rate.alarm(ticks, stands(start), DIVISOR) else { panic!("{counts} {start} {ticks}") };
                    let end = start + rate.clocks(u64::from(alarm));
                    let told = end / u64::from(DIVISOR);
                    assert!(told == ticks || counts == 2000 && told + 1 >= ticks, "{told} of {ticks} at {counts}/{clocks}");
                    assert_eq!(rate.passed(alarm, stands(start), stands(end), DIVISOR), told);
                }
            }
        }
    }

    #[test]
    fn ticks_are_counted_exactly_though_the_timers_run_apart() {
        let rate = Rate::new(6_240_000, 120_000).unwrap();
        for start in (0..11_931).step_by(977) {
            for slept in (0..1_190_000u64).step_by(7919) {
                let told = (start + slept) / u64::from(DIVISOR);
                // The second timer is off by up to 0.3 percent, which after a
                // second is a third of a tick.
                for off in [997, 1000, 1003] {
                    let counts = (slept * 52 * off / 1000) as u32;
                    assert_eq!(rate.passed(counts, stands(start), stands(start + slept), DIVISOR), told, "{start} {slept} {off}");
                }
            }
        }
    }

    #[test]
    fn a_rough_measurement_gets_better_with_every_sleep_and_loses_no_tick() {
        // The timer runs at 52 counts a clock; reading the two is off by up to
        // 250 clocks, a fifth of a millisecond, as beside a busy host.
        for off in [-250i64, -90, 0, 133, 250] {
            let mut rate = Rate::new(((5966 + off) * 52) as u32, 5966).unwrap();
            let (mut now, mut counted) = (4000u64, 0);
            for nap in 0..40u64 {
                let before = stands(now);
                let alarm = rate.alarm(100, before, DIVISOR).unwrap();
                let slept = u64::from(alarm) / 52 + nap * 311 % 9000;
                // Each time off the other way.
                let read = (slept as i64 + if nap % 2 == 0 { off } else { -off }) * 52;
                let real = (now + slept) / u64::from(DIVISOR);
                now += slept;
                let ticks = rate.passed(read as u32, before, stands(now), DIVISOR);
                rate.refine(read as u32, ticks, before, stands(now), DIVISOR);
                counted += ticks;
                assert_eq!(counted, real, "{off} {nap}");
            }
            assert!(rate.clocks > 90 * u64::from(DIVISOR), "{off}");
        }
    }

    #[test]
    fn what_is_too_short_or_makes_no_sense_is_not_slept() {
        let rate = Rate::new(6_240_000, 120_000).unwrap();
        assert_eq!(rate.alarm(2, 100, DIVISOR), None);
        assert_eq!(rate.alarm(50, 0, DIVISOR), None);
        assert_eq!(rate.alarm(50, DIVISOR + 1, DIVISOR), None);
        assert_eq!(rate.alarm(5000, 100, DIVISOR), rate.alarm(MOST_TICKS, 100, DIVISOR));
        for (counts, clocks) in [(0, 1000), (5, 1000), (u32::MAX, 1000), (52_000, 999)] {
            assert_eq!(Rate::new(counts, clocks), None);
        }
        // A fast timer that holds only a few ticks: as many as it holds.
        let fast = Rate::new(480_000_000, 120_000).unwrap();
        let alarm = fast.alarm(100, DIVISOR, DIVISOR);
        assert!(alarm.is_none() || fast.clocks(u64::from(alarm.unwrap())) < 1_100_000);
    }
}
