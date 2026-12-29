//! The desktops a person spreads windows over, one of them shown at a time
//! (ADR-0490): on which each window is, whether it is minimised there, and
//! which one had the keyboard. Windows are numbers from 0 to `N`.

/// How many desktops there are.
pub const SPACES: u8 = 4;

#[derive(Clone, Copy, Debug)]
pub struct Spaces<const N: usize> {
    now: u8,
    of: [u8; N],
    minimised: [bool; N],
    /// The window that had the keyboard when its desktop was left, or `N`.
    last: [u8; SPACES as usize],
}

impl<const N: usize> Spaces<N> {
    /// Every window on the first desktop, which is shown.
    pub const fn new() -> Self {
        assert!(N < 256);
        Self { now: 0, of: [0; N], minimised: [false; N], last: [N as u8; SPACES as usize] }
    }

    pub const fn now(&self) -> u8 {
        self.now
    }

    /// The desktop `window` is on.
    pub fn of(&self, window: usize) -> u8 {
        self.of[window]
    }

    /// Whether `window` is on a desktop that is not shown.
    pub fn away(&self, window: usize) -> bool {
        self.of[window] != self.now
    }

    /// Whether `window`, if it is open, is to be seen.
    pub fn shows(&self, window: usize) -> bool {
        !self.away(window) && !self.minimised[window]
    }

    /// `window` opens: on the desktop shown.
    pub fn open(&mut self, window: usize) {
        (self.of[window], self.minimised[window]) = (self.now, false);
    }

    pub fn minimise(&mut self, window: usize, yes: bool) {
        self.minimised[window] = yes;
    }

    /// The desktop before or after the one shown, if there is one.
    pub fn beside(&self, after: bool) -> Option<u8> {
        if after { Some(self.now + 1).filter(|&to| to < SPACES) } else { self.now.checked_sub(1) }
    }

    /// Show desktop `to`. `focused` has the keyboard now, and what this gives
    /// had it when that desktop was left, if it is to be seen there still.
    pub fn go(&mut self, to: u8, focused: Option<usize>) -> Option<usize> {
        if to >= SPACES {
            return None;
        }
        self.last[usize::from(self.now)] = focused.filter(|&window| !self.away(window)).unwrap_or(N) as u8;
        self.now = to;
        Some(usize::from(self.last[usize::from(to)])).filter(|&window| window < N && self.shows(window))
    }

    /// Move `window` to desktop `to`.
    pub fn send(&mut self, window: usize, to: u8) {
        if to < SPACES {
            self.of[window] = to;
        }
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
        spaces.open(0);
        assert!(spaces.shows(0) && spaces.shows(1));
        assert_eq!(spaces.go(1, Some(0)), None);
        spaces.open(2);
        assert_eq!((spaces.shows(0), spaces.away(0), spaces.shows(2)), (false, true, true));
        // Back: the window that had the keyboard has it again.
        assert_eq!(spaces.go(0, Some(2)), Some(0));
        assert_eq!(spaces.go(1, Some(0)), Some(2));
        // Unless it was minimised or sent away meanwhile.
        spaces.minimise(2, true);
        assert!(!spaces.shows(2) && !spaces.away(2));
        assert_eq!((spaces.go(0, Some(2)), spaces.go(1, Some(0))), (Some(0), None));
        spaces.send(0, 1);
        assert!(spaces.shows(0));
        assert_eq!(spaces.go(0, Some(0)), None);
        assert_eq!(spaces.of(0), 1);
    }

    #[test]
    fn the_desktops_end_on_both_sides() {
        let mut spaces = Spaces::<1>::default();
        assert_eq!((spaces.beside(false), spaces.beside(true)), (None, Some(1)));
        spaces.go(SPACES - 1, None);
        assert_eq!((spaces.beside(false), spaces.beside(true)), (Some(SPACES - 2), None));
        spaces.go(SPACES, None);
        spaces.send(0, SPACES);
        assert_eq!((spaces.now(), spaces.of(0)), (SPACES - 1, 0));
    }
}
