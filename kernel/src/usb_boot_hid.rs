//! USB boot keyboard reports to HID key presses and releases (P5 WolfInput).
//!
//! A boot keyboard report says which keys are held now: a modifier bitmap
//! (usages 0xE0..=0xE7) and up to six other usages. The desktop routes keys
//! as presses and releases of HID usages, the same events the PS/2 set-1
//! decoder produces, so this module turns each report into the changes
//! since the one before. A USB keyboard and a PS/2 keyboard pressing the
//! same keys then give the desktop the same events.
//!
//! Releases come before presses, so a report that swaps one key for another
//! never shows both held. Modifiers are pressed before, and released after,
//! the other keys of the same report, so Shift held with a letter in one
//! report still shifts it.
//!
//! A phantom report (every slot ErrorRollOver, usage 1) says nothing
//! reliable about the keys; it changes nothing and is counted. The other
//! reserved usages (2 and 3) and modifier usages inside the key array are
//! not keys and are ignored, as is a usage repeated in one report.
//! No allocation, no unsafe code.

pub const BOOT_KEYS: usize = 6;
const ROLLOVER: u8 = 0x01;
const MODIFIER_FIRST: u16 = 0xe0;
/// Every modifier and every key released, then every one pressed.
pub const MAX_CHANGES: usize = 2 * (8 + BOOT_KEYS);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub usage: u16,
    pub down: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Changes {
    list: [KeyEvent; MAX_CHANGES],
    len: u8,
}

impl Changes {
    const NONE: Self = Self {
        list: [KeyEvent {
            usage: 0,
            down: false,
        }; MAX_CHANGES],
        len: 0,
    };

    fn push(&mut self, usage: u16, down: bool) {
        // At most 8 modifiers and 6 keys change each way, so this fits.
        self.list[usize::from(self.len)] = KeyEvent { usage, down };
        self.len += 1;
    }

    pub fn as_slice(&self) -> &[KeyEvent] {
        &self.list[..usize::from(self.len)]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Changes(Changes),
    /// A phantom report: nothing changed.
    RollOver,
}

/// The keys of a report that count: real usages, each once, in order.
fn held(keys: &[u8; BOOT_KEYS]) -> ([u8; BOOT_KEYS], usize) {
    let mut out = [0u8; BOOT_KEYS];
    let mut len = 0;
    for &key in keys {
        let real = (key > 3 && u16::from(key) < MODIFIER_FIRST) || u16::from(key) > 0xe7;
        if real && !out[..len].contains(&key) {
            out[len] = key;
            len += 1;
        }
    }
    (out, len)
}

pub struct BootDiff {
    modifiers: u8,
    keys: [u8; BOOT_KEYS],
    len: usize,
    pub rollovers: u32,
}

impl Default for BootDiff {
    fn default() -> Self {
        Self::new()
    }
}

impl BootDiff {
    pub const fn new() -> Self {
        Self {
            modifiers: 0,
            keys: [0; BOOT_KEYS],
            len: 0,
            rollovers: 0,
        }
    }

    /// Nothing is held.
    #[cfg(any(test, feature = "xhci-smoke"))]
    pub fn idle(&self) -> bool {
        self.modifiers == 0 && self.len == 0
    }

    /// The presses and releases since the last report.
    pub fn feed(&mut self, modifiers: u8, keys: [u8; BOOT_KEYS]) -> Outcome {
        if keys.iter().all(|&key| key == ROLLOVER) {
            self.rollovers = self.rollovers.saturating_add(1);
            return Outcome::RollOver;
        }
        let (now, len) = held(&keys);
        let mut changes = Changes::NONE;
        for &key in &self.keys[..self.len] {
            if !now[..len].contains(&key) {
                changes.push(u16::from(key), false);
            }
        }
        for bit in 0..8u16 {
            if self.modifiers & !modifiers & (1 << bit) != 0 {
                changes.push(MODIFIER_FIRST + bit, false);
            }
        }
        for bit in 0..8u16 {
            if modifiers & !self.modifiers & (1 << bit) != 0 {
                changes.push(MODIFIER_FIRST + bit, true);
            }
        }
        for &key in &now[..len] {
            if !self.keys[..self.len].contains(&key) {
                changes.push(u16::from(key), true);
            }
        }
        self.modifiers = modifiers;
        self.keys = now;
        self.len = len;
        Outcome::Changes(changes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(outcome: Outcome) -> Vec<(u16, bool)> {
        match outcome {
            Outcome::Changes(changes) => changes.as_slice().iter().map(|e| (e.usage, e.down)).collect(),
            Outcome::RollOver => panic!("rollover"),
        }
    }

    fn keys(list: &[u8]) -> [u8; BOOT_KEYS] {
        let mut out = [0; BOOT_KEYS];
        out[..list.len()].copy_from_slice(list);
        out
    }

    #[test]
    fn a_press_and_its_release() {
        let mut diff = BootDiff::new();
        assert_eq!(events(diff.feed(0, keys(&[0x04]))), vec![(0x04, true)]);
        assert!(!diff.idle());
        assert_eq!(events(diff.feed(0, keys(&[0x04]))), vec![]);
        assert_eq!(events(diff.feed(0, keys(&[]))), vec![(0x04, false)]);
        assert!(diff.idle());
    }

    #[test]
    fn modifiers_wrap_the_keys_of_the_same_report() {
        let mut diff = BootDiff::new();
        // Left Shift and A together: Shift first.
        assert_eq!(
            events(diff.feed(0x02, keys(&[0x04]))),
            vec![(0xe1, true), (0x04, true)]
        );
        // Both released together: A first.
        assert_eq!(
            events(diff.feed(0, keys(&[]))),
            vec![(0x04, false), (0xe1, false)]
        );
        // Right Alt is bit 6.
        assert_eq!(events(diff.feed(0x40, keys(&[]))), vec![(0xe6, true)]);
    }

    #[test]
    fn a_swap_releases_before_it_presses() {
        let mut diff = BootDiff::new();
        diff.feed(0, keys(&[0x04, 0x05]));
        assert_eq!(
            events(diff.feed(0, keys(&[0x05, 0x06]))),
            vec![(0x04, false), (0x06, true)]
        );
        // Slot order alone changes nothing.
        assert_eq!(events(diff.feed(0, keys(&[0x06, 0x05]))), vec![]);
    }

    #[test]
    fn phantom_reports_change_nothing() {
        let mut diff = BootDiff::new();
        diff.feed(0x02, keys(&[0x04]));
        assert_eq!(diff.feed(0x02, [ROLLOVER; BOOT_KEYS]), Outcome::RollOver);
        assert_eq!(diff.rollovers, 1);
        // The state before the phantom report still holds.
        assert_eq!(events(diff.feed(0x02, keys(&[0x04]))), vec![]);
        // One ErrorRollOver slot among keys is not a phantom report.
        assert_eq!(events(diff.feed(0x02, keys(&[0x04, ROLLOVER]))), vec![]);
    }

    #[test]
    fn reserved_modifier_and_repeated_usages_are_ignored() {
        let mut diff = BootDiff::new();
        assert_eq!(events(diff.feed(0, keys(&[2, 3, 0xe1, 0x04, 0x04]))), vec![(0x04, true)]);
        // Usages above the modifiers are keys.
        assert_eq!(events(diff.feed(0, keys(&[0x04, 0xf0]))), vec![(0xf0, true)]);
    }

    #[test]
    fn everything_at_once_fits() {
        let mut diff = BootDiff::new();
        let all = events(diff.feed(0xff, keys(&[4, 5, 6, 7, 8, 9])));
        assert_eq!(all.len(), 14);
        let none = events(diff.feed(0, keys(&[10, 11, 12, 13, 14, 15])));
        // 6 keys and 8 modifiers up, 6 keys down.
        assert_eq!(none.len(), 20);
        assert!(none[..14].iter().all(|e| !e.1));
        assert!(none[14..].iter().all(|e| e.1));
    }
}
