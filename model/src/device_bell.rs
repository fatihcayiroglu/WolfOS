//! Whether a device's interrupts can be relied on to end the processor's
//! sleep (ADR-0508).
//!
//! The interrupt says only that there may be something: whoever looks after
//! the device finds out what, as if it had come to look by itself. Until the
//! first one came, and once something was there that none told of, the device
//! is looked after at each tick of the clock, as one without interrupts.

/// Ticks an interrupt may come after what it tells of was found.
const GRACE: u64 = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bell {
    /// It was set up.
    armed: bool,
    /// Rings counted at the last look.
    seen: u64,
    /// One came since it was set up.
    rung: bool,
    /// Something was found at this tick that no ring had told of yet.
    unsure: Option<u64>,
    deaf: bool,
}

impl Bell {
    /// One that is set up, when so many rings were counted, or is not.
    pub const fn new(armed: bool, rings: u64) -> Self {
        Self { armed, seen: rings, rung: false, unsure: None, deaf: false }
    }

    /// The device was looked at on tick `now`, before which `rings` had been
    /// counted, and something was `found` or not. True if the bell has just
    /// proven of no use.
    pub fn looked(&mut self, now: u64, rings: u64, found: bool) -> bool {
        if !self.armed || self.deaf {
            return false;
        }
        if rings != self.seen {
            (self.seen, self.rung, self.unsure) = (rings, true, None);
            return false;
        }
        match self.unsure {
            Some(since) if now >= since.saturating_add(GRACE) => self.deaf = true,
            None if found => self.unsure = Some(now),
            _ => {}
        }
        self.deaf
    }

    /// Whether the device can be left alone until it rings, or for a second.
    pub fn trusted(&self) -> bool {
        self.rung && !self.deaf && self.unsure.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_trusted_from_the_first_ring_on() {
        let mut bell = Bell::new(true, 7);
        assert!(!bell.trusted());
        assert!(!bell.looked(1, 7, false) && !bell.trusted());
        assert!(!bell.looked(2, 8, true) && bell.trusted());
        assert!(!bell.looked(500, 8, false) && bell.trusted());
        assert!(!bell.looked(501, 9, false) && bell.trusted());
    }

    #[test]
    fn a_ring_may_come_a_little_after_what_it_tells_of() {
        let mut bell = Bell::new(true, 0);
        bell.looked(0, 1, true);
        assert!(!bell.looked(10, 1, true) && !bell.trusted());
        assert!(!bell.looked(11, 1, true) && !bell.trusted());
        assert!(!bell.looked(11, 2, false) && bell.trusted());
    }

    #[test]
    fn one_that_did_not_tell_is_never_trusted_again() {
        let mut bell = Bell::new(true, 0);
        bell.looked(0, 1, true);
        bell.looked(10, 1, true);
        assert!(bell.looked(12, 1, false) && !bell.trusted());
        assert!(!bell.looked(13, 2, true) && !bell.trusted());
    }

    #[test]
    fn one_that_is_not_set_up_changes_nothing() {
        let mut bell = Bell::new(false, 0);
        assert!(!bell.looked(0, 5, true) && !bell.looked(9, 5, true) && !bell.trusted());
        assert_eq!(bell, Bell::new(false, 0));
        assert!(!Bell::default().trusted());
    }
}
