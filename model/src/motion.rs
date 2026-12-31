//! An outline that goes from one place to another (ADR-0501), such as from a
//! window to its button when it is minimised. Where it is depends on the time
//! alone, so a slow machine shows fewer places and is done as soon.

/// Corner and size.
pub type Area = (i32, i32, u32, u32);

/// How long it takes, in ticks of 10 ms.
pub const TICKS: u64 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Glide {
    from: Area,
    to: Area,
    began: u64,
    /// When it was shown last.
    shown: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// It is where it was.
    Rest,
    At(Area),
    Over,
}

impl Glide {
    pub const fn new(from: Area, to: Area, now: u64) -> Self {
        Self { from, to, began: now, shown: now }
    }

    pub fn step(&mut self, now: u64) -> Step {
        if now == self.shown {
            return Step::Rest;
        }
        self.shown = now;
        let gone = now.saturating_sub(self.began);
        if gone >= TICKS {
            return Step::Over;
        }
        // Fast at first, slow at the end: 1 - (1 - t)^2, in 1024ths.
        let left = ((TICKS - gone) * 32 / TICKS) as i64;
        let part = 1024 - left * left;
        let between = |a: i64, b: i64| a + (b - a) * part / 1024;
        let long = |a: u32, b: u32| between(a.into(), b.into()).max(1) as u32;
        let ((x, y, w, h), (tx, ty, tw, th)) = (self.from, self.to);
        Step::At((between(x.into(), tx.into()) as i32, between(y.into(), ty.into()) as i32, long(w, tw), long(h, th)))
    }
}

/// How far aside something that comes in from a side still is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slip {
    from: i32,
    began: u64,
    shown: u64,
    pub by: i32,
}

impl Slip {
    pub const fn new(from: i32, now: u64) -> Self {
        Self { from, began: now, shown: now, by: from }
    }

    /// Whether it is still aside at `now`; None if it is where it was.
    pub fn step(&mut self, now: u64) -> Option<bool> {
        if now == self.shown {
            return None;
        }
        self.shown = now;
        let left = TICKS.saturating_sub(now.saturating_sub(self.began)) as i32;
        self.by = self.from * left * left / (TICKS * TICKS) as i32;
        Some(self.by != 0)
    }
}

/// How much moves on this machine (ADR-0625): a card with a window's sign, an
/// outline, or nothing. Fewer places than these in the time there is, twice
/// one after the other, and it is one less.
const FEW: u8 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pace {
    level: u8,
    slow: u8,
    places: u8,
    /// Somebody shows the steps.
    followed: bool,
    /// The window that a card stands for now.
    pub card: Option<u32>,
}

impl Pace {
    pub const NEW: Self = Self { level: 2, slow: 0, places: 0, followed: false, card: None };

    /// The steps are shown from now on.
    pub fn follow(&mut self) {
        self.followed = true;
    }

    pub const fn cards(&self) -> bool {
        self.level == 2 && self.followed
    }

    pub const fn carded(&self) -> bool {
        self.card.is_some()
    }

    pub const fn still(&self) -> bool {
        self.level == 0
    }

    /// How much moves: 2 all, 1 outlines, 0 nothing.
    pub const fn level(&self) -> u8 {
        self.level
    }

    /// Something begins to move. Whether as a card.
    pub fn begin(&mut self, app: u32) -> bool {
        self.places = 0;
        self.card = self.cards().then_some(app);
        self.card.is_some()
    }

    /// It was seen in one more place.
    pub fn seen(&mut self) {
        self.places = self.places.saturating_add(1);
    }

    /// It is there.
    pub fn over(&mut self) {
        self.card = None;
        self.slow = if self.places < FEW { self.slow + 1 } else { 0 };
        self.places = 0;
        if self.slow == 2 {
            (self.level, self.slow) = (self.level.saturating_sub(1), 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_goes_all_the_way_and_ends_in_time() {
        let (from, to) = ((100, 50, 800, 600), (4, 700, 90, 22));
        let mut glide = Glide::new(from, to, 1000);
        assert_eq!(glide.step(1000), Step::Rest);
        let mut last = from;
        for now in 1001..1000 + TICKS {
            let Step::At(at) = glide.step(now) else { panic!("{now}") };
            assert_eq!(glide.step(now), Step::Rest);
            assert!(at.0 <= last.0 && at.1 >= last.1 && at.2 <= last.2 && at.3 <= last.3 && at != last, "{at:?} after {last:?}");
            last = at;
        }
        assert!((last.0 - to.0).abs() < 8 && (last.1 - to.1).abs() < 8 && last.2 - to.2 < 8, "{last:?}");
        assert_eq!(glide.step(1000 + TICKS), Step::Over);
        // Far too late, or a clock that stood still for long.
        assert_eq!(Glide::new(from, to, 0).step(u64::MAX), Step::Over);
    }

    #[test]
    fn what_comes_in_is_there_in_time() {
        for from in [-240, 240] {
            let mut slip = Slip::new(from, 50);
            let mut last = (from + from.signum()).abs();
            for now in 51..=50 + TICKS {
                let more = slip.step(now).unwrap();
                assert!(slip.by.abs() < last && slip.by * from >= 0 && more == (slip.by != 0), "{slip:?}");
                assert_eq!(slip.step(now), None);
                last = slip.by.abs().max(1);
                if !more { break; }
            }
            assert_eq!(slip.by, 0);
        }
        assert_eq!(Slip::new(500, 0).step(u64::MAX), Some(false));
    }

    #[test]
    fn a_slow_machine_moves_less() {
        let mut pace = Pace::NEW;
        assert!(!pace.begin(3) && !pace.cards(), "nobody shows the steps");
        pace.follow();
        let mut run = |places: u8| {
            let card = pace.begin(3);
            assert_eq!(card, pace.carded());
            (0..places).for_each(|_| pace.seen());
            pace.over();
            (card, pace.level())
        };
        assert_eq!([run(15), run(2), run(9), run(2), run(3)], [(true, 2), (true, 2), (true, 2), (true, 2), (true, 1)]);
        assert_eq!([run(1), run(1), run(1)], [(false, 1), (false, 0), (false, 0)]);
        assert!(pace.still());
    }
}
