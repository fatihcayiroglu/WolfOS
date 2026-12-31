//! The addresses a program set aside with `VirtualAlloc` (ADR-0574): where they
//! are, and which of their pages are there to be used, and how.
//!
//! A region may be thousands of times as large as what is used of it, so what
//! is kept is not each page but where it changes how they are.

use alloc::{collections::BTreeMap, vec::Vec};

pub const PAGE: u64 = 4096;
/// Regions begin at multiples of this.
pub const STEP: u64 = 0x1_0000;

/// ERROR_INVALID_PARAMETER, ERROR_INVALID_ADDRESS, ERROR_NOT_ENOUGH_MEMORY
const INVALID_PARAMETER: u32 = 87;
const INVALID_ADDRESS: u32 = 487;
const NOT_ENOUGH_MEMORY: u32 = 8;

/// A page that is only set aside. All others have Windows' PAGE_* numbers.
pub const RESERVED: u32 = 0;

struct Region {
    end: u64,
    /// How the region was asked for.
    asked: u32,
    /// How the pages from each address on are, up to the next one. The first is
    /// the region's own.
    runs: BTreeMap<u64, u32>,
}
impl Region {
    fn how(&self, at: u64) -> u32 {
        self.runs.range(..=at).next_back().map_or(RESERVED, |(_, &how)| how)
    }
    /// The parts of `from..to` that are alike.
    fn parts(&self, from: u64, to: u64) -> Vec<(u64, u64, u32)> {
        let mut parts = Vec::new();
        let mut at = from;
        while at < to {
            let end = self.runs.range(at + 1..).next().map_or(self.end, |(&next, _)| next).min(to);
            parts.push((at, end, self.how(at)));
            at = end;
        }
        parts
    }
}

/// What `VirtualQuery` says of an address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct About {
    pub base: u64,
    pub asked: u32,
    pub how: u32,
    /// Where the pages end that are like it.
    pub end: u64,
}

#[derive(Default)]
pub struct Regions {
    all: BTreeMap<u64, Region>,
    /// How many pages are there to be used.
    used: u64,
}

/// The pages that `bytes` from `at` touch.
pub fn whole(at: u64, bytes: u64) -> Result<(u64, u64), u32> {
    let end = at.checked_add(bytes).and_then(|end| end.checked_next_multiple_of(PAGE)).ok_or(INVALID_PARAMETER)?;
    Ok((at & !(PAGE - 1), end))
}

impl Regions {
    pub const fn new() -> Self {
        Self { all: BTreeMap::new(), used: 0 }
    }
    pub fn used(&self) -> u64 {
        self.used
    }
    fn at(&self, at: u64) -> Option<(u64, &Region)> {
        self.all.range(..=at).next_back().filter(|(_, r)| at < r.end).map(|(&base, r)| (base, r))
    }
    pub fn is_free(&self, from: u64, to: u64) -> bool {
        self.all.range(..to).next_back().is_none_or(|(_, r)| r.end <= from)
    }

    /// The first room for `bytes` in `from..to`, with a free step behind each
    /// region: who runs over an end is stopped.
    pub fn room(&self, from: u64, to: u64, bytes: u64) -> Result<u64, u32> {
        let mut at = from.next_multiple_of(STEP);
        let fits = |at: u64, end: u64| at.checked_add(bytes).and_then(|e| e.checked_add(PAGE)).is_some_and(|e| e <= end);
        for (&base, region) in self.all.range(..to) {
            if fits(at, base) {
                break;
            }
            at = at.max((region.end + PAGE).next_multiple_of(STEP));
        }
        if fits(at, to) { Ok(at) } else { Err(NOT_ENOUGH_MEMORY) }
    }

    /// Set `from..to` aside, which is free.
    pub fn add(&mut self, from: u64, to: u64, asked: u32) {
        self.all.insert(from, Region { end: to, asked, runs: BTreeMap::from([(from, RESERVED)]) });
    }

    /// The parts of `from..to`, all in one region, that are alike.
    pub fn parts(&self, from: u64, to: u64) -> Result<Vec<(u64, u64, u32)>, u32> {
        let (_, region) = self.at(from).filter(|(_, r)| from < to && to <= r.end).ok_or(INVALID_ADDRESS)?;
        Ok(region.parts(from, to))
    }

    /// The pages of `from..to`, all in one region, are so from now on.
    pub fn set(&mut self, from: u64, to: u64, how: u32) -> Result<(), u32> {
        let before = self.parts(from, to)?;
        let (_, region) = self.all.range_mut(..=from).next_back().ok_or(INVALID_ADDRESS)?;
        for (a, b, was) in before {
            let pages = (b - a) / PAGE;
            match (was == RESERVED, how == RESERVED) {
                (true, false) => self.used += pages,
                (false, true) => self.used -= pages,
                _ => {}
            }
        }
        let behind = region.how(to);
        let gone: Vec<u64> = region.runs.range(from..to).map(|(&at, _)| at).collect();
        for at in gone {
            region.runs.remove(&at);
        }
        region.runs.insert(from, how);
        if to < region.end {
            region.runs.entry(to).or_insert(behind);
        }
        // Neighbours that are alike are one.
        for at in [to, from] {
            let is_same = region.runs.get(&at).is_some_and(|how| region.runs.range(..at).next_back().is_some_and(|(_, before)| before == how));
            if is_same {
                region.runs.remove(&at);
            }
        }
        Ok(())
    }

    /// A region that begins at `at` goes: where it ends, and its parts that were
    /// there to be used.
    #[allow(clippy::type_complexity, reason = "the end and a list of ranges, taken apart at once")]
    pub fn remove(&mut self, at: u64) -> Result<(u64, Vec<(u64, u64)>), u32> {
        let region = self.all.remove(&at).ok_or(INVALID_ADDRESS)?;
        let parts: Vec<(u64, u64)> = region.parts(at, region.end).into_iter().filter(|p| p.2 != RESERVED).map(|(a, b, _)| (a, b)).collect();
        self.used -= parts.iter().map(|(a, b)| (b - a) / PAGE).sum::<u64>();
        Ok((region.end, parts))
    }

    pub fn about(&self, at: u64) -> Option<About> {
        let (base, region) = self.at(at)?;
        let end = region.runs.range(at + 1..).next().map_or(region.end, |(&next, _)| next);
        Some(About { base, asked: region.asked, how: region.how(at), end })
    }
    /// Where the free addresses around `at` end.
    pub fn free_until(&self, at: u64, to: u64) -> u64 {
        self.all.range(at..).next().map_or(to, |(&next, _)| next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const FROM: u64 = 0x100_0000_0000;
    const TO: u64 = FROM + (1 << 39);

    #[test]
    fn what_is_set_aside_is_not_used_yet() {
        let mut all = Regions::new();
        let at = all.room(FROM, TO, 64 << 20).unwrap();
        assert_eq!(at, FROM);
        all.add(at, at + (64 << 20), 4);
        assert_eq!(all.used(), 0);
        assert_eq!(all.about(at + 5 * PAGE), Some(About { base: at, asked: 4, how: RESERVED, end: at + (64 << 20) }));
        all.set(at + PAGE, at + 3 * PAGE, 4).unwrap();
        all.set(at + 2 * PAGE, at + 5 * PAGE, 2).unwrap();
        assert_eq!(all.used(), 4);
        assert_eq!(
            all.parts(at, at + 6 * PAGE).unwrap(),
            [(at, at + PAGE, 0), (at + PAGE, at + 2 * PAGE, 4), (at + 2 * PAGE, at + 5 * PAGE, 2), (at + 5 * PAGE, at + 6 * PAGE, 0)]
        );
        assert_eq!(all.remove(at + PAGE), Err(INVALID_ADDRESS), "only where it begins");
        assert_eq!(all.remove(at), Ok((at + (64 << 20), [(at + PAGE, at + 2 * PAGE), (at + 2 * PAGE, at + 5 * PAGE)].into())));
        assert_eq!((all.used(), all.about(at)), (0, None));
    }

    #[test]
    fn regions_begin_at_steps_and_have_a_free_page_behind_them() {
        let mut all = Regions::new();
        let mut take = |bytes: u64| {
            let at = all.room(FROM, FROM + 16 * STEP, bytes)?;
            all.add(at, at + bytes, 1);
            Ok(at)
        };
        assert_eq!(take(PAGE), Ok(FROM));
        assert_eq!(take(STEP), Ok(FROM + STEP));
        // A whole step has its free page in the next.
        assert_eq!(take(PAGE), Ok(FROM + 3 * STEP));
        assert_eq!(take(13 * STEP), Err(NOT_ENOUGH_MEMORY));
        assert_eq!(take(12 * STEP - PAGE), Ok(FROM + 4 * STEP));
        assert_eq!(take(PAGE), Err(NOT_ENOUGH_MEMORY));
        assert_eq!(take(u64::MAX - 10), Err(NOT_ENOUGH_MEMORY));
        // What goes is found again.
        all.remove(FROM + STEP).unwrap();
        assert_eq!(all.room(FROM, TO, 2 * PAGE), Ok(FROM + STEP));
        assert!(all.is_free(FROM + STEP, FROM + 3 * STEP) && !all.is_free(FROM + STEP, FROM + 3 * STEP + 1));
        assert!(!all.is_free(FROM, FROM + 1) && all.is_free(FROM + PAGE, FROM + STEP));
        assert_eq!(all.free_until(FROM + STEP, TO), FROM + 3 * STEP);
    }

    #[test]
    fn a_call_is_for_pages_of_one_region() {
        let mut all = Regions::new();
        all.add(FROM, FROM + STEP, 4);
        all.add(FROM + STEP, FROM + 2 * STEP, 4);
        for (from, to) in [(FROM, FROM + STEP + PAGE), (FROM - PAGE, FROM + PAGE), (FROM + 2 * STEP, FROM + 3 * STEP), (FROM, FROM)] {
            assert_eq!(all.set(from, to, 4), Err(INVALID_ADDRESS));
        }
        assert_eq!(whole(FROM + 5, PAGE), Ok((FROM, FROM + 2 * PAGE)));
        assert_eq!(whole(u64::MAX - 5, 3), Err(INVALID_PARAMETER));
    }

    #[test]
    fn it_is_what_a_list_of_every_page_says() {
        const PAGES: u64 = 40;
        let mut all = Regions::new();
        all.add(FROM, FROM + PAGES * PAGE, 4);
        let mut plain = [0u32; PAGES as usize];
        let mut seed = 3u64;
        let mut random = |most: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) % most
        };
        for _ in 0..5000 {
            let a = random(PAGES);
            let b = a + 1 + random(PAGES - a);
            let how = [0, 2, 4][random(3) as usize];
            all.set(FROM + a * PAGE, FROM + b * PAGE, how).unwrap();
            plain[a as usize..b as usize].fill(how);
            assert_eq!(all.used(), plain.iter().filter(|&&p| p != 0).count() as u64);
            for (n, &how) in plain.iter().enumerate() {
                let alike = plain[n..].iter().take_while(|&&p| p == how).count() as u64;
                let about = all.about(FROM + n as u64 * PAGE).unwrap();
                assert_eq!((about.how, about.end), (how, FROM + (n as u64 + alike) * PAGE));
            }
        }
    }
}
