//! How long the disk drivers wait for an answer.
//!
//! A count of looks at a register is a second on one machine and much less on
//! another, and a disk that has to start turning may need ten. Where the
//! desktop's clock runs, a wait ends by it; before it runs, and in the flavors
//! without one, by the count alone, so no wait is without an end.

/// As long as ATA lets a disk take to be ready.
const LONGEST_MS: u64 = 31_000;

pub struct Patience {
    batch: u64,
    looks: u64,
    began: u64,
    last: u64,
}

impl Patience {
    /// Look `batch` times at least.
    pub fn new(batch: u64) -> Self {
        Self::at(batch, now_ms())
    }

    fn at(batch: u64, now: u64) -> Self {
        Self { batch, looks: 0, began: now, last: now }
    }

    /// Whether to look once more.
    #[inline]
    pub fn more(&mut self) -> bool {
        self.after(now_ms)
    }

    /// The same for a wait looked at only now and then, as long as the clock
    /// runs in between (ADR-0471).
    #[cfg(any(nvme_desktop, ahci_desktop))]
    pub fn still(&mut self) -> bool {
        self.more() && now_ms() - self.began < LONGEST_MS
    }

    #[inline]
    fn after(&mut self, now: impl FnOnce() -> u64) -> bool {
        self.looks += 1;
        if self.looks < self.batch {
            return true;
        }
        self.looks = 0;
        let now = now();
        let running = now > self.last;
        self.last = now;
        running && now - self.began < LONGEST_MS
    }
}

#[cfg(wolfos_desktop)]
fn now_ms() -> u64 {
    crate::user_app::ticks() * 1000 / u64::from(crate::user_app::TICK_HZ)
}

#[cfg(not(wolfos_desktop))]
fn now_ms() -> u64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many looks there are while each batch takes `ms`.
    fn looks(batch: u64, ms: u64, stops: u64) -> u64 {
        let (mut patience, mut count, mut clock) = (Patience::at(batch, 500), 1, 500);
        while patience.after(|| { clock = (clock + ms).min(stops); clock }) {
            count += 1;
        }
        count
    }

    #[test]
    fn a_wait_ends_by_the_clock_or_without_one_by_the_count() {
        assert_eq!(looks(1000, 0, u64::MAX), 1000);
        // Fast machine, slow machine: half a minute.
        assert_eq!(looks(1000, 10, u64::MAX), 3_100_000);
        assert_eq!(looks(1000, 1000, u64::MAX), 31_000);
        // One batch, however long it took.
        assert_eq!(looks(1000, 90_000, u64::MAX), 1000);
        // The clock stops in the middle: one more batch.
        assert_eq!(looks(1000, 100, 1500), 11_000);
        // The one the drivers call, without a clock.
        let mut patience = Patience::new(3);
        assert_eq!([patience.more(), patience.more(), patience.more()], [true, true, false]);
    }
}
