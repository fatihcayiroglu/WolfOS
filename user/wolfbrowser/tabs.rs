//! The tabs of one window (ADR-0552): their order, which is shown, and which
//! have to give their page back when there is no room for all. What a tab holds
//! is the browser's; it says how much that is.
extern crate alloc;

use alloc::vec::Vec;

pub const MOST_TABS: usize = 16;

struct Entry<T> {
    held: T,
    /// Its own number, and that of the tab it was opened from.
    id: u64,
    from: u64,
    /// When it was last shown.
    seen: u64,
}

/// Never empty: the last tab closes the window.
pub struct Tabs<T> {
    all: Vec<Entry<T>>,
    at: usize,
    /// Counts what was shown and opened.
    clock: u64,
}

impl<T> Tabs<T> {
    pub fn new(first: T) -> Self {
        Self { all: Vec::from([Entry { held: first, id: 0, from: 0, seen: 0 }]), at: 0, clock: 0 }
    }
    pub fn len(&self) -> usize {
        self.all.len()
    }
    /// Which is shown.
    pub fn at(&self) -> usize {
        self.at
    }
    pub fn get(&self, n: usize) -> Option<&T> {
        self.all.get(n).map(|entry| &entry.held)
    }
    pub fn now(&mut self) -> &mut T {
        &mut self.all[self.at].held
    }

    /// A new one: beside the shown one, after those that it opened before.
    /// None if there are too many.
    pub fn add(&mut self, held: T) -> Option<usize> {
        if self.all.len() == MOST_TABS {
            return None;
        }
        let from = self.all[self.at].id;
        let at = self.at + 1 + self.all[self.at + 1..].iter().take_while(|entry| entry.from == from).count();
        self.clock += 1;
        self.all.insert(at, Entry { held, id: self.clock, from, seen: 0 });
        Some(at)
    }

    /// Show another; false if there is none.
    pub fn show(&mut self, n: usize) -> bool {
        if n >= self.all.len() {
            return false;
        }
        self.clock += 1;
        self.all[self.at].seen = self.clock;
        self.at = n;
        true
    }

    /// The next one, or the one before, around the end.
    pub fn beside(&self, back: bool) -> usize {
        (self.at + if back { self.all.len() - 1 } else { 1 }) % self.all.len()
    }

    /// Take tab `n` out: what it held, unless it is the only one. If it was
    /// shown, the one that then stands in its place is, or the last.
    pub fn close(&mut self, n: usize) -> Option<T> {
        if self.all.len() == 1 || n >= self.all.len() {
            return None;
        }
        let gone = self.all.remove(n);
        if self.at > n || self.at == self.all.len() {
            self.at -= 1;
        }
        Some(gone.held)
    }

    /// Have those that are not shown give back what is over `most` together:
    /// first those `keeps` says nothing is lost with, and of these the ones that
    /// were shown longest ago.
    pub fn make_room(&mut self, most: usize, weight: impl Fn(&T) -> usize, keeps: impl Fn(&T) -> bool, mut give: impl FnMut(&mut T)) {
        loop {
            let others = || self.all.iter().enumerate().filter(|(n, entry)| *n != self.at && weight(&entry.held) != 0);
            if others().map(|(_, entry)| weight(&entry.held)).sum::<usize>() <= most {
                return;
            }
            let Some(n) = others().min_by_key(|(_, entry)| (keeps(&entry.held), entry.seen)).map(|(n, _)| n) else { return };
            give(&mut self.all[n].held);
            if weight(&self.all[n].held) != 0 {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(tabs: &Tabs<char>) -> String {
        (0..tabs.len()).map(|n| *tabs.get(n).unwrap()).collect()
    }

    #[test]
    fn new_tabs_stand_beside_the_one_they_come_from() {
        let mut tabs = Tabs::new('a');
        assert_eq!((tabs.add('b'), tabs.add('c')), (Some(1), Some(2)));
        assert!(tabs.show(1));
        // b's own come before c.
        assert_eq!((tabs.add('d'), all(&tabs)), (Some(2), "abdc".into()));
        assert!(tabs.show(0));
        assert_eq!((tabs.add('e'), all(&tabs), *tabs.now()), (Some(2), "abedc".into(), 'a'));
        assert!(!tabs.show(5));
        assert_eq!((tabs.beside(true), tabs.beside(false)), (4, 1));
    }

    #[test]
    fn closing_shows_the_next() {
        let mut tabs = Tabs::new('a');
        tabs.add('b');
        tabs.add('c');
        tabs.show(1);
        assert_eq!((tabs.close(1), *tabs.now()), (Some('b'), 'c'));
        assert_eq!((tabs.close(1), *tabs.now()), (Some('c'), 'a'));
        assert_eq!((tabs.close(0), tabs.close(7), all(&tabs)), (None, None, "a".into()));
        tabs.add('d');
        tabs.show(1);
        assert_eq!((tabs.close(0), *tabs.now(), tabs.at()), (Some('a'), 'd', 0));
    }

    #[test]
    fn there_is_an_end_to_them() {
        let mut tabs = Tabs::new(0);
        assert!((1..MOST_TABS).all(|n| tabs.add(n) == Some(n)));
        assert_eq!((tabs.add(99), tabs.len()), (None, MOST_TABS));
    }

    #[test]
    fn who_was_not_looked_at_longest_gives_its_page_back() {
        let mut tabs = Tabs::new((4, false));
        for held in [(5, false), (6, true), (7, false)] {
            tabs.add(held);
        }
        for n in [1, 3, 2, 0] {
            tabs.show(n);
        }
        let weights = |tabs: &Tabs<(usize, bool)>| (0..4).map(|n| tabs.get(n).unwrap().0).collect::<Vec<_>>();
        let room = |tabs: &mut Tabs<(usize, bool)>, most| tabs.make_room(most, |held| held.0, |held| held.1, |held| held.0 = 0);
        room(&mut tabs, 18);
        assert_eq!(weights(&tabs), [4, 5, 6, 7]);
        room(&mut tabs, 17);
        assert_eq!(weights(&tabs), [4, 0, 6, 7]);
        // One that something was written in goes last; the shown one never.
        room(&mut tabs, 6);
        assert_eq!(weights(&tabs), [4, 0, 6, 0]);
        room(&mut tabs, 0);
        assert_eq!(weights(&tabs), [4, 0, 0, 0]);
    }
}
