//! Sets of places in a list, as `NSIndexSet` has them: ranges that neither meet
//! nor touch, in their order. A set of all there could be is one range.

use alloc::vec::Vec;
use core::ops::Range;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Places(Vec<Range<usize>>);

impl Places {
    pub fn of(range: Range<usize>) -> Self {
        let mut new = Self::default();
        new.add(range);
        new
    }
    pub fn ranges(&self) -> &[Range<usize>] {
        &self.0
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn count(&self) -> usize {
        self.0.iter().map(Range::len).sum()
    }
    pub fn first(&self) -> Option<usize> {
        self.0.first().map(|one| one.start)
    }
    pub fn last(&self) -> Option<usize> {
        self.0.last().map(|one| one.end - 1)
    }
    pub fn has(&self, at: usize) -> bool {
        self.0.get(self.0.partition_point(|one| one.end <= at)).is_some_and(|one| one.start <= at)
    }
    /// The first that is not before a place.
    pub fn from(&self, at: usize) -> Option<usize> {
        self.0.get(self.0.partition_point(|one| one.end <= at)).map(|one| one.start.max(at))
    }
    /// The last that is before a place.
    pub fn before(&self, at: usize) -> Option<usize> {
        self.0[..self.0.partition_point(|one| one.start < at)].last().map(|one| one.end.min(at) - 1)
    }
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        self.0.iter().cloned().flatten()
    }
    pub fn add(&mut self, new: Range<usize>) {
        if new.is_empty() {
            return;
        }
        // All it meets or touches become one with it.
        let from = self.0.partition_point(|one| one.end < new.start);
        let to = self.0.partition_point(|one| one.start <= new.end);
        let whole = self.0[from..to].iter().fold(new, |all, one| all.start.min(one.start)..all.end.max(one.end));
        self.0.splice(from..to, [whole]);
    }
    pub fn remove(&mut self, old: Range<usize>) {
        if old.is_empty() {
            return;
        }
        let from = self.0.partition_point(|one| one.end <= old.start);
        let to = self.0.partition_point(|one| one.start < old.end);
        if from >= to {
            return;
        }
        let (before, behind) = (self.0[from].start..old.start, old.end..self.0[to - 1].end);
        self.0.splice(from..to, [before, behind].into_iter().filter(|one| one.start < one.end));
    }
    /// One more comes into the list at a place: those from there on move.
    pub fn make_room(&mut self, at: usize) {
        let was = core::mem::take(&mut self.0);
        for one in was {
            if one.end <= at {
                self.add(one);
            } else if one.start >= at {
                self.add(one.start.saturating_add(1)..one.end.saturating_add(1));
            } else {
                self.add(one.start..at);
                self.add(at + 1..one.end.saturating_add(1));
            }
        }
    }
    /// The one at a place leaves the list.
    pub fn close(&mut self, at: usize) {
        self.remove(at..at + 1);
        for one in core::mem::take(&mut self.0) {
            self.add(if one.start > at { one.start - 1..one.end - 1 } else { one });
        }
    }
}

impl FromIterator<usize> for Places {
    fn from_iter<T: IntoIterator<Item = usize>>(all: T) -> Self {
        let mut new = Self::default();
        for at in all {
            new.add(at..at.saturating_add(1));
        }
        new
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn as_a_set_of_numbers() {
        // Any order of all it can do, beside a set that has each number.
        let (mut places, mut set) = (Places::default(), BTreeSet::new());
        let mut n = 7u64;
        let mut next = |most: u64| {
            n = n.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((n >> 33) % most) as usize
        };
        for _ in 0..20_000 {
            let (at, count) = (next(60), next(9));
            match next(5) {
                0 | 1 => {
                    places.add(at..at + count);
                    set.extend(at..at + count);
                }
                2 => {
                    places.remove(at..at + count);
                    set.retain(|one| !(at..at + count).contains(one));
                }
                3 => {
                    places.make_room(at);
                    set = set.into_iter().map(|one| if one >= at { one + 1 } else { one }).filter(|&one| one < 80).collect();
                    places.remove(80..usize::MAX);
                }
                _ => {
                    places.close(at);
                    set = set.into_iter().filter(|&one| one != at).map(|one| if one > at { one - 1 } else { one }).collect();
                }
            }
            assert!(places.iter().eq(set.iter().copied()), "{places:?} {set:?}");
            assert!(places.ranges().windows(2).all(|two| two[0].end < two[1].start), "{places:?}");
            assert_eq!((places.count(), places.first(), places.last()), (set.len(), set.first().copied(), set.last().copied()));
            assert_eq!(places.has(at), set.contains(&at));
            assert_eq!(places.from(at), set.range(at..).next().copied());
            assert_eq!(places.before(at), set.range(..at).next_back().copied());
        }
    }
    #[test]
    fn all_there_could_be() {
        let mut all = Places::of(0..usize::MAX);
        assert_eq!(all.count(), usize::MAX);
        all.make_room(5);
        assert!(!all.has(5) && all.has(4) && all.has(6));
        all.remove(1..usize::MAX);
        assert_eq!(all, Places::of(0..1));
    }
}
