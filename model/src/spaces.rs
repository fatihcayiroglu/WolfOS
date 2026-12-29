//! The desktops a person spreads windows over (ADR-0490): on which each window
//! is, whether it is minimised there, and which one had the keyboard. One is
//! shown on all screens, or each screen shows one of its own (ADR-0497). They
//! can be added, removed, named and put in another order. Windows are numbers
//! from 0 to `N`.

use crate::line_edit::Line;
use crate::unicode_text::acts;

/// The most desktops there can be, and how many there are at first.
pub const MOST: u8 = 8;
pub const FIRST: u8 = 4;
/// A name has this many bytes at most.
pub const NAME: usize = 24;
pub const SCREENS: usize = 2;
/// The most bytes `store` gives.
pub const STORED: usize = MOST as usize * (8 + NAME + 1);

pub type Name = Line<NAME>;

#[derive(Clone, Copy, Debug)]
pub struct Spaces<const N: usize> {
    count: u8,
    /// Empty for one that is called by its number.
    names: [Name; MOST as usize],
    /// The one each screen shows; all the same unless they are apart.
    now: [u8; SCREENS],
    apart: bool,
    of: [u8; N],
    /// The screen a window is on.
    on: [u8; N],
    minimised: [bool; N],
    /// The window that had the keyboard when a desktop was left, or `N`.
    last: [u8; MOST as usize],
    /// How often anything about the desktops themselves changed.
    changes: u32,
}

impl<const N: usize> Spaces<N> {
    /// Every window on the first desktop, which is shown.
    pub const fn new() -> Self {
        assert!(N < 256);
        Self { count: FIRST, names: [Name::EMPTY; MOST as usize], now: [0; SCREENS], apart: false, of: [0; N], on: [0; N], minimised: [false; N], last: [N as u8; MOST as usize], changes: 0 }
    }

    pub const fn count(&self) -> u8 {
        self.count
    }

    /// The desktop `screen` shows.
    pub fn now(&self, screen: u8) -> u8 {
        self.now[usize::from(screen) % SCREENS]
    }

    /// A number that differs whenever a desktop came, went, moved, was named
    /// or shown.
    pub const fn changes(&self) -> u32 {
        self.changes
    }

    /// The name given to desktop `n`, empty without one.
    pub fn name(&self, n: u8) -> &str {
        self.names.get(usize::from(n)).map_or("", Name::as_str)
    }

    /// The desktop `window` is on.
    pub fn of(&self, window: usize) -> u8 {
        self.of[window]
    }

    /// Whether `window` is on a desktop that is not shown where it is.
    pub fn away(&self, window: usize) -> bool {
        self.of[window] != self.now(self.on[window])
    }

    /// Whether `window`, if it is open, is to be seen.
    pub fn shows(&self, window: usize) -> bool {
        !self.away(window) && !self.minimised[window]
    }

    /// `window` opens: on the desktop shown on `screen`.
    pub fn open(&mut self, window: usize, screen: u8) {
        (self.on[window], self.minimised[window]) = (screen, false);
        self.of[window] = self.now(screen);
    }

    pub fn minimise(&mut self, window: usize, yes: bool) {
        self.minimised[window] = yes;
    }

    pub fn minimised(&self, window: usize) -> bool {
        self.minimised[window]
    }

    /// `window`, which is seen, stands on `screen` now: it is on what that
    /// one shows. The keyboard's place on the one it left is forgotten.
    pub fn stands(&mut self, window: usize, screen: u8) {
        if self.on[window] != screen {
            self.on[window] = screen;
            self.of[window] = self.now(screen);
        }
    }

    /// Whether each screen shows a desktop of its own from now on. Together
    /// again, all show what `screen` does. Whether that changes anything.
    pub fn set_apart(&mut self, apart: bool, screen: u8) -> bool {
        let changed = self.apart != apart;
        if changed {
            self.apart = apart;
            self.changes += 1;
            if !apart {
                self.now = [self.now(screen); SCREENS];
            }
        }
        changed
    }

    /// The desktop before or after the one shown on `screen`, if there is one.
    pub fn beside(&self, screen: u8, after: bool) -> Option<u8> {
        let now = self.now(screen);
        if after { Some(now + 1).filter(|&to| to < self.count) } else { now.checked_sub(1) }
    }

    /// Show desktop `to` on `screen`, and on the others unless they are
    /// apart. `focused` has the keyboard now, and what this gives had it when
    /// that desktop was left, if it is to be seen there still.
    pub fn go(&mut self, screen: u8, to: u8, focused: Option<usize>) -> Option<usize> {
        if to >= self.count {
            return None;
        }
        let from = self.now(screen);
        self.last[usize::from(from)] = focused.filter(|&window| self.of[window] == from && !self.away(window)).unwrap_or(N) as u8;
        if self.apart { self.now[usize::from(screen) % SCREENS] = to } else { self.now = [to; SCREENS] }
        self.changes += 1;
        Some(usize::from(self.last[usize::from(to)])).filter(|&window| window < N && self.of[window] == to && self.shows(window))
    }

    /// Move `window` to desktop `to`.
    pub fn send(&mut self, window: usize, to: u8) {
        if to < self.count {
            self.of[window] = to;
        }
    }

    /// Another desktop, after the others. None when there are as many as
    /// there can be.
    pub fn add(&mut self) -> Option<u8> {
        let new = Some(self.count).filter(|&n| n < MOST)?;
        self.names[usize::from(new)] = Name::EMPTY;
        self.last[usize::from(new)] = N as u8;
        self.count += 1;
        self.changes += 1;
        Some(new)
    }

    /// Without desktop `n`. Its windows, and a screen that showed it, go to
    /// the one before it, or after the first. The last one stays: false.
    pub fn remove(&mut self, n: u8) -> bool {
        if n >= self.count || self.count == 1 {
            return false;
        }
        let new = |at: u8| if at > n || at == n && n > 0 { at - 1 } else { at };
        self.now = self.now.map(new);
        self.of = self.of.map(new);
        let at = usize::from(n);
        // The one that takes the windows keeps its own last one.
        self.names.copy_within(at + 1.., at);
        self.last.copy_within(at + 1.., at);
        self.count -= 1;
        self.changes += 1;
        true
    }

    /// Put desktop `n` where `to` is now; those between make room. Screens
    /// go on showing what they show.
    pub fn move_to(&mut self, n: u8, to: u8) {
        if n == to || n.max(to) >= self.count {
            return;
        }
        let (low, high) = (usize::from(n.min(to)), usize::from(n.max(to)));
        if n < to {
            self.names[low..=high].rotate_left(1);
            self.last[low..=high].rotate_left(1);
        } else {
            self.names[low..=high].rotate_right(1);
            self.last[low..=high].rotate_right(1);
        }
        let new = |at: u8| match at {
            _ if at == n => to,
            _ if n < to && (n..=to).contains(&at) => at - 1,
            _ if to < n && (to..=n).contains(&at) => at + 1,
            _ => at,
        };
        self.now = self.now.map(new);
        self.of = self.of.map(new);
        self.changes += 1;
    }

    /// Call desktop `n` this, or by its number again with nothing.
    pub fn rename(&mut self, n: u8, name: &str) {
        if n < self.count {
            let name = name.trim();
            self.names[usize::from(n)] = if name.chars().any(acts) { Name::EMPTY } else { Name::of(name) };
            self.changes += 1;
        }
    }

    /// The lines that say how many desktops there are and what they are
    /// called: one each.
    pub fn store(&self, out: &mut impl FnMut(&[u8])) {
        for name in &self.names[..usize::from(self.count)] {
            for part in [&b"desktop="[..], name.as_str().as_bytes(), b"\n"] {
                out(part);
            }
        }
    }

    /// The desktops from a file with such lines; as they were if it has
    /// none. More than there can be are left out, and a name that is too
    /// long or has characters that act is none.
    pub fn load(&mut self, text: &[u8]) {
        let mut count = 0;
        for name in text.split(|&b| b == b'\n').filter_map(|line| line.strip_prefix(b"desktop=")).take(MOST.into()) {
            self.count = count + 1;
            self.rename(count, core::str::from_utf8(name).unwrap_or(""));
            count += 1;
        }
        self.now = self.now.map(|at| at.min(self.count - 1));
        self.of = self.of.map(|at| at.min(self.count - 1));
    }
}

impl<const N: usize> Default for Spaces<N> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_seen_on_its_own_desktop() {
        let mut spaces = Spaces::<3>::new();
        spaces.open(0, 0);
        assert!(spaces.shows(0) && spaces.shows(1));
        assert_eq!(spaces.go(0, 1, Some(0)), None);
        spaces.open(2, 0);
        assert_eq!((spaces.shows(0), spaces.away(0), spaces.shows(2)), (false, true, true));
        // Back: the window that had the keyboard has it again.
        assert_eq!(spaces.go(0, 0, Some(2)), Some(0));
        assert_eq!(spaces.go(0, 1, Some(0)), Some(2));
        // Unless it was minimised or sent away meanwhile.
        spaces.minimise(2, true);
        assert!(!spaces.shows(2) && !spaces.away(2));
        assert_eq!((spaces.go(0, 0, Some(2)), spaces.go(0, 1, Some(0))), (Some(0), None));
        spaces.send(0, 1);
        assert!(spaces.shows(0));
        assert_eq!(spaces.go(0, 0, Some(0)), None);
        assert_eq!(spaces.of(0), 1);
    }

    #[test]
    fn the_desktops_end_on_both_sides() {
        let mut spaces = Spaces::<1>::default();
        assert_eq!((spaces.beside(0, false), spaces.beside(0, true)), (None, Some(1)));
        spaces.go(0, FIRST - 1, None);
        assert_eq!((spaces.beside(0, false), spaces.beside(0, true)), (Some(FIRST - 2), None));
        spaces.go(0, FIRST, None);
        spaces.send(0, FIRST);
        assert_eq!((spaces.now(0), spaces.of(0)), (FIRST - 1, 0));
    }

    fn seen(spaces: &Spaces<4>) -> (Vec<String>, Vec<u8>) {
        ((0..spaces.count()).map(|n| spaces.name(n).to_string()).collect(), (0..4).map(|window| spaces.of(window)).collect())
    }

    #[test]
    fn desktops_come_go_and_change_places() {
        let mut spaces = Spaces::<4>::new();
        for (n, name) in ["a", "b", " c ", "d"].into_iter().enumerate() {
            spaces.rename(n as u8, name);
            spaces.send(n, n as u8);
        }
        assert_eq!(spaces.go(0, 2, Some(0)), None);
        assert_eq!(spaces.go(0, 1, Some(2)), None);
        // The one shown is still shown wherever it is put, with its windows.
        spaces.move_to(1, 3);
        assert_eq!(seen(&spaces), (["a", "c", "d", "b"].map(String::from).to_vec(), vec![0, 3, 1, 2]));
        assert_eq!(spaces.now(0), 3);
        spaces.move_to(3, 0);
        assert_eq!(seen(&spaces), (["b", "a", "c", "d"].map(String::from).to_vec(), vec![1, 0, 2, 3]));
        // What had the keyboard is remembered through it all.
        assert_eq!(spaces.go(0, 2, Some(1)), Some(2));
        // Removed, its windows are on the one before, or on the new first.
        assert!(spaces.remove(2));
        assert_eq!((seen(&spaces), spaces.now(0)), ((["b", "a", "d"].map(String::from).to_vec(), vec![1, 0, 1, 2]), 1));
        assert!(spaces.remove(0));
        assert_eq!((seen(&spaces), spaces.now(0)), ((["a", "d"].map(String::from).to_vec(), vec![0, 0, 0, 1]), 0));
        assert!(spaces.remove(1) && !spaces.remove(0));
        assert_eq!((spaces.count(), spaces.beside(0, true)), (1, None));
        while spaces.add().is_some() {}
        assert_eq!((spaces.count(), spaces.name(1), spaces.of(3)), (MOST, "", 0));
    }

    #[test]
    fn whatever_is_done_every_window_and_screen_has_a_desktop() {
        let mut seed = 11u32;
        let mut random = |most: u8| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) as u8 % most
        };
        let mut spaces = Spaces::<4>::new();
        for _ in 0..50_000 {
            let (window, screen, to, before) = (usize::from(random(4)), random(2), random(9), spaces.count());
            match random(9) {
                0 => _ = spaces.go(screen, to, Some(window)),
                1 => spaces.send(window, to),
                2 => assert_eq!(spaces.add().is_some(), before < MOST),
                3 => assert_eq!(spaces.remove(to), to < before && before > 1),
                4 => spaces.move_to(to, random(9)),
                5 => spaces.open(window, screen),
                6 => spaces.stands(window, screen),
                7 => _ = spaces.set_apart(to > 4, screen),
                _ => spaces.minimise(window, to > 4),
            }
            assert!((1..=MOST).contains(&spaces.count()));
            assert!((0..4).all(|window| spaces.of(window) < spaces.count()));
            assert!((0..2).all(|screen| spaces.now(screen) < spaces.count()));
            assert!(spaces.apart || spaces.now(0) == spaces.now(1));
        }
    }

    #[test]
    fn screens_show_their_own_desktops() {
        let mut spaces = Spaces::<4>::new();
        spaces.set_apart(true, 0);
        spaces.open(0, 0);
        spaces.open(1, 1);
        spaces.go(1, 2, Some(1));
        assert_eq!((spaces.now(0), spaces.now(1), spaces.away(0), spaces.away(1)), (0, 2, false, true));
        // A window carried over is on what is shown there.
        spaces.stands(0, 1);
        assert_eq!((spaces.of(0), spaces.away(0)), (2, false));
        // What is on a desktop that another screen shows is not seen twice.
        spaces.go(0, 2, None);
        assert!(!spaces.away(0));
        spaces.go(0, 1, None);
        spaces.set_apart(false, 1);
        assert_eq!((spaces.now(0), spaces.now(1)), (2, 2));
    }

    #[test]
    fn they_are_kept_and_read_again() {
        let mut spaces = Spaces::<4>::new();
        spaces.rename(0, "Çalışma");
        spaces.rename(2, "メモ=1");
        spaces.add();
        let mut text = vec![];
        spaces.store(&mut |part| text.extend_from_slice(part));
        let mut again = Spaces::<4>::new();
        again.load(&text);
        assert_eq!(seen(&again), seen(&spaces));
        // As large as it gets.
        let long = "x".repeat(NAME);
        while spaces.add().is_some() {}
        (0..MOST).for_each(|n| spaces.rename(n, &long));
        let mut most = 0;
        spaces.store(&mut |part| most += part.len());
        assert_eq!(most, STORED);
        // A file with nothing of it, too much, or what no name may have.
        again.load(b"window=1\n");
        assert_eq!(again.count(), 5);
        again.load(b"desktop=ok\ndesktop=\x1b[2J\ndesktop=\xff\ndesktop=0123456789012345678901234\n");
        assert_eq!(seen(&again).0, ["ok", "", "", ""]);
        again.load(&b"desktop=a\n".repeat(20));
        assert_eq!(again.count(), MOST);
        again.send(3, 7);
        again.go(0, 7, None);
        again.load(b"desktop=one");
        assert_eq!((again.count(), again.name(0), again.of(3), again.now(0)), (1, "one", 0, 0));
    }
}
