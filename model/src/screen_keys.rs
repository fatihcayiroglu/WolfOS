//! The keyboard on the screen (ADR-0500): where its keys are and what a
//! finger or the pointer on them types.
//!
//! It types HID usages as a keyboard does, so layouts, dead keys, shortcuts
//! and input methods are the same ones. One finger can't hold two keys: a
//! modifier waits for the next key, and pressed twice it stays.
use crate::ease::{Event, Events, Sticky};

/// When it is shown.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Show {
    /// Once a finger goes where text is written, and until a real keyboard is
    /// used or it is put away.
    #[default]
    Auto,
    On,
    Off,
}

impl Show {
    const ALL: [Self; 3] = [Self::Auto, Self::On, Self::Off];

    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::On => "on",
            Self::Off => "off",
        }
    }

    pub fn find(name: &[u8]) -> Option<Self> {
        Self::ALL.into_iter().find(|show| show.name().as_bytes() == name)
    }

    /// The next one, or the one before.
    pub fn next(self, by: i8) -> Self {
        Self::ALL[(self as usize + if by < 0 { 2 } else { 1 }) % 3]
    }
}

/// The key that puts it away; no key of a keyboard.
pub const HIDE: u16 = 0;

/// Usages and widths, in quarters of a letter's key; `SIDE` in each row.
const KEYS: [&[(u16, u8)]; ROWS] = [
    &[(0x35, 4), (0x1e, 4), (0x1f, 4), (0x20, 4), (0x21, 4), (0x22, 4), (0x23, 4), (0x24, 4), (0x25, 4), (0x26, 4), (0x27, 4),
        (0x2d, 4), (0x2e, 4), (0x2a, 8)],
    &[(0x2b, 6), (0x14, 4), (0x1a, 4), (0x08, 4), (0x15, 4), (0x17, 4), (0x1c, 4), (0x18, 4), (0x0c, 4), (0x12, 4), (0x13, 4),
        (0x2f, 4), (0x30, 4), (0x31, 6)],
    &[(0x39, 7), (0x04, 4), (0x16, 4), (0x07, 4), (0x09, 4), (0x0a, 4), (0x0b, 4), (0x0d, 4), (0x0e, 4), (0x0f, 4), (0x33, 4),
        (0x34, 4), (0x28, 9)],
    &[(0xe1, 5), (0x64, 4), (0x1d, 4), (0x1b, 4), (0x06, 4), (0x19, 4), (0x05, 4), (0x11, 4), (0x10, 4), (0x36, 4), (0x37, 4),
        (0x38, 4), (0x52, 4), (0x4c, 7)],
    &[(0xe0, 5), (0xe3, 5), (0xe2, 5), (0x2c, 16), (0xe6, 5), (0x29, 4), (0x50, 4), (0x51, 4), (0x4f, 4), (HIDE, 8)],
];
const ROWS: usize = 5;
const SIDE: u32 = 60;
/// The widest a letter's key gets, and how high keys are, on a screen that
/// is not high and on others.
const WIDEST: u32 = 64;
const HIGH: (u32, u32) = (30, 40);
/// Around all, and between two keys.
const EDGE: u32 = 4;
const GAP: u32 = 3;

/// How high it is on a screen so high.
pub const fn height(screen: u32) -> u32 {
    ROWS as u32 * (if screen < 700 { HIGH.0 } else { HIGH.1 }) + 2 * EDGE
}

/// A key and its corner and size in the keyboard's window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Key {
    pub usage: u16,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// All keys of a keyboard in a window of that size, without the space around
/// each.
fn cells(width: u32, height: u32) -> impl Iterator<Item = Key> {
    let all = width.saturating_sub(2 * EDGE).min(WIDEST * SIDE / 4);
    let left = (width - all) / 2;
    let high = height.saturating_sub(2 * EDGE) / ROWS as u32;
    KEYS.iter().enumerate().flat_map(move |(row, keys)| {
        keys.iter().scan(0, move |from, &(usage, wide)| {
            let to = *from + u32::from(wide);
            let (x0, x1) = (*from * all / SIDE, to * all / SIDE);
            *from = to;
            Some(Key { usage, x: (left + x0) as i32, y: (EDGE + row as u32 * high) as i32, width: x1 - x0, height: high })
        })
    })
}

/// All keys as they are drawn.
pub fn keys(width: u32, height: u32) -> impl Iterator<Item = Key> {
    cells(width, height).map(|key| Key { width: key.width.saturating_sub(GAP), height: key.height.saturating_sub(GAP), ..key })
}

/// The key at a point; the space beside a key belongs to it.
pub fn at((x, y): (i32, i32), width: u32, height: u32) -> Option<u16> {
    cells(width, height)
        .find(|key| (key.x..key.x + key.width as i32).contains(&x) && (key.y..key.y + key.height as i32).contains(&y))
        .map(|key| key.usage)
}

/// Ticks, a hundredth of a second each, for which a real keyboard that was
/// used counts as the one in use.
const REAL: u64 = 60 * 100;
/// Events that wait to be typed: a press on it makes nine at most, and they
/// are taken before the next.
const QUEUE: usize = 24;

/// What there is to know of it from one touch to the next.
#[derive(Clone, Copy, Debug)]
pub struct Board {
    /// Shown by itself.
    called: bool,
    real: Option<u64>,
    sticky: Sticky,
    pressed: Option<u16>,
    queue: [Event; QUEUE],
    count: usize,
}

impl Board {
    pub const NEW: Self = Self { called: false, real: None, sticky: Sticky::NEW, pressed: None, queue: [(0, false); QUEUE], count: 0 };

    pub fn shown(&self, show: Show) -> bool {
        match show {
            Show::Auto => self.called,
            Show::On => true,
            Show::Off => false,
        }
    }

    /// A real keyboard was used.
    pub fn typed(&mut self, now: u64) {
        (self.real, self.called) = (Some(now), false);
    }

    /// A finger went where text is written.
    pub fn touched(&mut self, now: u64) {
        self.called |= self.real.is_none_or(|real| now.saturating_sub(real) >= REAL);
    }

    fn queue(&mut self, events: Events) {
        for &event in events.as_slice() {
            if let Some(place) = self.queue.get_mut(self.count) {
                *place = event;
                self.count += 1;
            }
        }
    }

    /// The pointer went down on a key. Whether that was the one that puts it
    /// away; then all it held is let go.
    pub fn press(&mut self, usage: u16) -> bool {
        self.release();
        if usage == HIDE {
            self.put_away();
            return true;
        }
        self.pressed = Some(usage);
        let events = self.sticky.feed(true, (usage, true));
        self.queue(events);
        false
    }

    /// The pointer was let go, wherever it is. Whether it held a key.
    pub fn release(&mut self) -> bool {
        let Some(usage) = self.pressed.take() else { return false };
        let events = self.sticky.feed(true, (usage, false));
        self.queue(events);
        true
    }

    /// It is not shown any more: nothing stays down.
    pub fn put_away(&mut self) {
        self.release();
        self.called = false;
        let (waiting, locked) = self.sticky.held();
        self.sticky = Sticky::NEW;
        for bit in 0..8 {
            if (waiting | locked) & 1 << bit != 0 && self.count < QUEUE {
                self.queue[self.count] = (0xe0 + bit, false);
                self.count += 1;
            }
        }
    }

    /// The next key event it made.
    pub fn take(&mut self) -> Option<Event> {
        if self.count == 0 {
            return None;
        }
        let first = self.queue[0];
        self.queue.copy_within(1..self.count, 0);
        self.count -= 1;
        Some(first)
    }

    /// Whether a key looks pressed, and whether it stays so.
    pub fn down(&self, usage: u16) -> (bool, bool) {
        let bit = if (0xe0..=0xe7).contains(&usage) { 1u8 << (usage - 0xe0) } else { 0 };
        let (waiting, locked) = self.sticky.held();
        (self.pressed == Some(usage) || (waiting | locked) & bit != 0, locked & bit != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIFT: u16 = 0xe1;
    const A: u16 = 4;

    fn all(board: &mut Board) -> Vec<Event> {
        core::iter::from_fn(|| board.take()).collect()
    }

    #[test]
    fn every_key_is_there_once_and_can_be_hit_on_every_screen() {
        assert!(KEYS.iter().all(|row| row.iter().map(|key| u32::from(key.1)).sum::<u32>() == SIDE));
        for (width, screen) in [(480, 640), (640, 480), (800, 600), (1280, 720), (3840, 2160)] {
            let high = height(screen);
            assert!(high * 3 < screen, "{screen}");
            let shown: Vec<Key> = keys(width, high).collect();
            let mut usages: Vec<u16> = shown.iter().map(|key| key.usage).collect();
            usages.sort_unstable();
            usages.dedup();
            assert_eq!(usages.len(), shown.len());
            for key in &shown {
                // Nine millimetres at 96 dots an inch is 34; a small screen has less.
                assert!(key.width >= if width < 800 { 28 } else { 40 } && key.height >= 27, "{key:?}");
                let (x1, y1) = (key.x + key.width as i32, key.y + key.height as i32);
                assert!(key.x >= 0 && key.y >= 0 && x1 <= width as i32 && y1 <= high as i32, "{key:?}");
                for at_key in [(key.x, key.y), (x1 - 1, y1 - 1), (x1 + 1, y1 + 1)] {
                    assert_eq!(at(at_key, width, high), Some(key.usage), "{key:?}");
                }
            }
            assert_eq!((at((-1, 5), width, high), at((5, -1), width, high), at((width as i32, 5), width, high), at((9, high as i32), width, high)), (None, None, None, None));
        }
        // Letters, digits and signs of all layouts: 0x04 to 0x38 but one, and 0x64.
        for usage in (0x04..=0x38).filter(|&usage| usage != 0x32).chain([0x64]) {
            assert!(KEYS.iter().any(|row| row.iter().any(|key| key.0 == usage)), "{usage:x}");
        }
    }

    #[test]
    fn a_modifier_waits_for_the_next_key_and_twice_it_stays() {
        let mut board = Board::NEW;
        assert!(!board.release() && board.take().is_none());
        assert!(!board.press(SHIFT) && board.release());
        assert_eq!((all(&mut board), board.down(SHIFT)), (vec![(SHIFT, true)], (true, false)));
        board.press(A);
        assert_eq!(board.down(A), (true, false));
        board.release();
        assert_eq!((all(&mut board), board.down(SHIFT), board.down(A)), (vec![(A, true), (SHIFT, false), (A, false)], (false, false), (false, false)));
        for _ in 0..2 {
            board.press(SHIFT);
            board.release();
        }
        assert_eq!((all(&mut board), board.down(SHIFT)), (vec![(SHIFT, true)], (true, true)));
        // Put away it holds nothing.
        board.press(A);
        assert!(board.press(HIDE));
        assert_eq!(all(&mut board), [(A, true), (A, false), (SHIFT, false)]);
        assert_eq!((board.down(SHIFT), board.release(), board.take()), ((false, false), false, None));
    }

    #[test]
    fn by_itself_it_comes_with_a_finger_and_goes_with_a_keyboard() {
        let mut board = Board::NEW;
        assert!(!board.shown(Show::Auto) && board.shown(Show::On) && !board.shown(Show::Off));
        board.touched(10);
        assert!(board.shown(Show::Auto) && !board.shown(Show::Off));
        board.typed(20);
        assert!(!board.shown(Show::Auto) && board.shown(Show::On));
        board.touched(20 + REAL - 1);
        assert!(!board.shown(Show::Auto));
        board.touched(20 + REAL);
        assert!(board.shown(Show::Auto));
        board.press(HIDE);
        assert!(!board.shown(Show::Auto));
    }

    #[test]
    fn it_is_chosen_by_name() {
        for show in Show::ALL {
            assert_eq!(Show::find(show.name().as_bytes()), Some(show));
            assert_eq!(show.next(1).next(-1), show);
        }
        assert_eq!((Show::find(b"yes"), Show::Auto.next(1), Show::Auto.next(-1)), (None, Show::On, Show::Off));
    }
}
