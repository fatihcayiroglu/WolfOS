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
}
