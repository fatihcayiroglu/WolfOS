//! What makes the desktop easier to see and to use (ADR-0458): colours far
//! apart, a larger pointer, and modifier keys that wait for the next key.

use crate::comfort::{Alert, Edges, Filter, Ink};
use crate::lens::Look;
use crate::screen_keys::Show;
use crate::speech::Language;
use crate::theme::{Accent, Style, Theme, Wall};

/// The pointer's sizes, in percent.
pub const POINTERS: [u16; 3] = [100, 150, 200];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ease {
    /// Dark on light, where the contrast is not high (ADR-0496).
    pub light: bool,
    /// The colour of what is chosen or on (ADR-0620).
    pub accent: Accent,
    /// What is behind the windows (ADR-0627).
    pub wall: Wall,
    /// No shadows, nothing seen through, a plain ground.
    pub plain: bool,
    /// High contrast.
    pub contrast: bool,
    /// Ctrl, Shift, Alt and AltGr wait for the next key.
    pub sticky: bool,
    /// The pointer's size: one of `POINTERS`.
    pub pointer: u16,
    /// The magnifier: one of `lens::ZOOMS`; 100 is off (ADR-0460).
    pub zoom: u16,
    /// Where the magnifier shows it.
    pub look: Look,
    /// The screen reader says what has the keyboard.
    pub reader: bool,
    /// Its voice: the language where the words don't tell, the speed, one of
    /// `speech::RATES`, and how loud, in percent.
    pub language: Language,
    pub rate: u16,
    pub loud: u8,
    /// The number pad moves the pointer.
    pub keys: bool,
    /// How long a key is held until it counts, and how soon after itself it
    /// does not count again: of `comfort::PAUSES` (ADR-0500).
    pub slow: u16,
    pub bounce: u16,
    /// The pointer's colour.
    pub ink: Ink,
    /// What is done to the screens' colours.
    pub filter: Filter,
    /// What tells that a notice came.
    pub alert: Alert,
    /// Nothing moves by itself (ADR-0501).
    pub calm: bool,
    /// How letters are smoothed.
    pub edges: Edges,
    /// The keyboard on the screen (ADR-0512).
    pub board: Show,
}

impl Ease {
    pub const PLAIN: Self = Self { light: false, accent: Accent::Amber, wall: Wall::Mountains, plain: false, contrast: false, sticky: false, pointer: 100, zoom: 100, look: Look::Screen, reader: false,
        language: Language::English, rate: 100, loud: 100, keys: false, slow: 0, bounce: 0, ink: Ink::White, filter: Filter::Plain, alert: Alert::Line, calm: false, edges: Edges::Grey, board: Show::Auto };

    /// How the desktop is drawn.
    pub const fn style(&self) -> Style {
        Style { theme: self.theme(), accent: self.accent, wall: self.wall, plain: self.plain }
    }

    pub const fn theme(&self) -> Theme {
        match (self.contrast, self.light) {
            (true, _) => Theme::Strong,
            (false, true) => Theme::Light,
            (false, false) => Theme::Dark,
        }
    }
}

/// A colour channel's light, of 65535: sRGB's curve.
fn light(channel: u32) -> u32 {
    // The curve at every sixteenth value, straight between them.
    const CURVE: [u32; 17] = [0, 340, 947, 1937, 3360, 5257, 7666, 10619, 14146, 18277, 23038, 28452, 34544, 41337, 48850, 57105, 66121];
    let (at, part) = ((channel >> 4) as usize, channel & 15);
    CURVE[at] + (CURVE[at + 1] - CURVE[at]) * part / 16
}

fn luminance(colour: u32) -> u32 {
    let [_, r, g, b] = colour.to_be_bytes().map(u32::from);
    (light(r) * 213 + light(g) * 715 + light(b) * 72) / 1000
}

/// How far two colours are apart, in tenths: 10 to 210.
pub fn contrast(a: u32, b: u32) -> u32 {
    let (a, b) = (luminance(a), luminance(b));
    let flare = 65_535 / 20;
    (a.max(b) + flare) * 10 / (a.min(b) + flare)
}

/// `colour` moved no further towards white or black than it takes to be read
/// on `ground`, with a contrast of `least` where black or white have that.
pub fn readable(colour: u32, ground: u32, least: u32) -> u32 {
    if contrast(colour, ground) >= least {
        return colour;
    }
    let towards = if contrast(0xffff_ffff, ground) >= contrast(0xff00_0000, ground) { 255 } else { 0 };
    let [alpha, rgb @ ..] = colour.to_be_bytes();
    (1..=8)
        .map(|step| {
            let [r, g, b] = rgb.map(|channel| ((u32::from(channel) * (8 - step) + towards * step) / 8) as u8);
            u32::from_be_bytes([alpha, r, g, b])
        })
        .find(|&moved| contrast(moved, ground) >= least)
        .unwrap_or(0xff00_0000 | towards * 0x01_0101)
}

/// HID usages of the first and the last modifier.
const FIRST: u16 = 0xe0;
const LAST: u16 = 0xe7;
/// Left and right GUI: a tap has a meaning of its own.
const GUI: u8 = 1 << 3 | 1 << 7;

/// A press (true) or release of a key.
pub type Event = (u16, bool);

/// The events one makes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Events {
    events: [Event; 9],
    count: usize,
}

impl Events {
    fn put(&mut self, event: Event) {
        self.events[self.count] = event;
        self.count += 1;
    }

    pub fn as_slice(&self) -> &[Event] {
        &self.events[..self.count]
    }
}

/// Sticky keys: a modifier pressed and let go alone stays down until the next
/// key has been pressed. Pressed twice it stays until it is pressed once more.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sticky {
    /// Down on the keyboard.
    down: u8,
    /// Of those, the ones since when no other key was pressed.
    alone: u8,
    /// Not let go for the desktop though it is on the keyboard.
    waiting: u8,
    locked: u8,
    /// Down on the keyboard after it was locked: the release ends it.
    ending: u8,
}

impl Sticky {
    pub const NEW: Self = Self { down: 0, alone: 0, waiting: 0, locked: 0, ending: 0 };

    /// The modifiers that wait for a key, a bit each from left Ctrl, and
    /// those that stay.
    pub fn held(&self) -> (u8, u8) {
        (self.waiting, self.locked)
    }

    /// What the desktop is to be told of an event of the keyboard.
    pub fn feed(&mut self, on: bool, (usage, down): Event) -> Events {
        let mut out = Events::default();
        if !on {
            // What waited ends with the setting.
            self.release((self.waiting | self.locked) & !self.down, &mut out);
            *self = Self::NEW;
            out.put((usage, down));
            return out;
        }
        let bit = if (FIRST..=LAST).contains(&usage) { 1u8 << (usage - FIRST) } else { 0 };
        if bit & !GUI == 0 {
            out.put((usage, down));
            if down {
                self.alone = 0;
                if bit == 0 {
                    // One held as well ends when it is let go.
                    self.release(self.waiting & !self.down, &mut out);
                    self.waiting = 0;
                }
            }
            return out;
        }
        if down {
            if self.down & bit != 0 {
                // A keyboard repeats a key that is held.
                return out;
            }
            self.down |= bit;
            self.alone |= bit;
            if self.locked & bit != 0 {
                self.ending |= bit;
            } else if self.waiting & bit == 0 {
                out.put((usage, true));
            }
            return out;
        }
        let tapped = self.alone & bit != 0;
        self.alone &= !bit;
        self.down &= !bit;
        if self.ending & bit != 0 || !tapped {
            self.locked &= !bit;
            self.waiting &= !bit;
            self.ending &= !bit;
            out.put((usage, false));
        } else if self.waiting & bit != 0 {
            self.waiting &= !bit;
            self.locked |= bit;
        } else {
            self.waiting |= bit;
        }
        out
    }

    /// Let go of `these`.
    fn release(&self, these: u8, out: &mut Events) {
        for usage in FIRST..=LAST {
            if these & 1 << (usage - FIRST) != 0 {
                out.put((usage, false));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: u16 = 0xe0;
    const SHIFT: u16 = 0xe1;
    const A: u16 = 4;

    fn told(sticky: &mut Sticky, events: &[Event]) -> Vec<Event> {
        events.iter().flat_map(|&event| sticky.feed(true, event).as_slice().to_vec()).collect()
    }

    fn tap(usage: u16) -> [Event; 2] {
        [(usage, true), (usage, false)]
    }

    #[test]
    fn a_tapped_modifier_goes_with_the_next_key_only() {
        let mut s = Sticky::NEW;
        assert_eq!(told(&mut s, &tap(SHIFT)), [(SHIFT, true)]);
        assert_eq!(s.held(), (2, 0));
        assert_eq!(told(&mut s, &tap(A)), [(A, true), (SHIFT, false), (A, false)]);
        assert_eq!(told(&mut s, &tap(A)), tap(A));
        assert_eq!(s, Sticky::NEW);
        // Two of them, one after the other or together.
        for taps in [[(CTRL, true), (CTRL, false), (SHIFT, true), (SHIFT, false)], [(CTRL, true), (SHIFT, true), (CTRL, false), (SHIFT, false)]] {
            assert_eq!(told(&mut s, &taps), [(CTRL, true), (SHIFT, true)]);
            assert_eq!(told(&mut s, &tap(A)), [(A, true), (CTRL, false), (SHIFT, false), (A, false)]);
        }
    }

    #[test]
    fn twice_it_stays_and_a_third_time_ends_it() {
        let mut s = Sticky::NEW;
        assert_eq!(told(&mut s, &[tap(SHIFT), tap(SHIFT)].concat()), [(SHIFT, true)]);
        assert_eq!(s.held(), (0, 2));
        assert_eq!(told(&mut s, &[tap(A), tap(A)].concat()), [tap(A), tap(A)].concat());
        assert_eq!(told(&mut s, &tap(SHIFT)), [(SHIFT, false)]);
        assert_eq!(s, Sticky::NEW);
    }

    #[test]
    fn held_with_a_key_it_is_as_ever() {
        let mut s = Sticky::NEW;
        let held = [(SHIFT, true), (A, true), (A, false), (SHIFT, false)];
        assert_eq!(told(&mut s, &held), held);
        // The keyboard repeats the modifier before the key comes.
        assert_eq!(told(&mut s, &[(SHIFT, true), (SHIFT, true), (SHIFT, true), (A, true), (A, false), (SHIFT, false)]), held);
        // Left GUI's tap is the launcher's, and it does not take a waiting key.
        assert_eq!(told(&mut s, &[tap(SHIFT), tap(0xe3)].concat()), [(SHIFT, true), (0xe3, true), (0xe3, false)]);
        assert_eq!(s.held(), (2, 0));
    }

    #[test]
    fn whatever_is_typed_nothing_stays_down_at_the_end() {
        // Every sequence of seven presses and releases of three keys: what
        // the desktop has down is what the keyboard has, waits or stays, and
        // switched off nothing is left.
        let keys = [CTRL, SHIFT, A];
        for sequence in 0..6u32.pow(7) {
            let (mut s, mut n) = (Sticky::NEW, sequence);
            let (mut board, mut desk) = ([false; 3], [false; 3]);
            let follow = |desk: &mut [bool; 3], events: Events| {
                for &(usage, down) in events.as_slice() {
                    let at = keys.iter().position(|&key| key == usage).unwrap();
                    assert_ne!(desk[at], down, "{sequence}: told twice");
                    desk[at] = down;
                }
            };
            for _ in 0..7 {
                let (at, down) = ((n % 3) as usize, n % 6 >= 3);
                n /= 6;
                if board[at] == down {
                    continue;
                }
                board[at] = down;
                let events = s.feed(true, (keys[at], down));
                follow(&mut desk, events);
                let (waiting, locked) = s.held();
                for at in 0..3 {
                    let kept = at < 2 && (waiting | locked) & 1 << at != 0;
                    assert!(desk[at] == (board[at] || kept), "{sequence}: {at} {board:?} {desk:?} {s:?}");
                }
            }
            for at in 0..3 {
                if board[at] {
                    let events = s.feed(false, (keys[at], false));
                    follow(&mut desk, events);
                    board[at] = false;
                }
            }
            if s != Sticky::NEW {
                let events = s.feed(false, (A, true));
                follow(&mut desk, events);
                desk[2] = false;
            }
            assert_eq!(desk, [false; 3], "{sequence}");
        }
    }

    #[test]
    fn every_colour_can_be_read_on_every_ground() {
        assert_eq!(contrast(0xff00_0000, 0xffff_ffff), 210);
        // Known values of WCAG's formula, to a tenth or two.
        for (a, b, want) in [(0xffff_0000, 0xffff_ffff, 40), (0xff76_7676, 0xffff_ffff, 45), (0xffaa_aaaa, 0xff00_0000, 90), (0xffaa_0000, 0xff00_0000, 27)] {
            assert!(contrast(a, b).abs_diff(want) <= 2, "{a:x} {b:x}: {}", contrast(a, b));
        }
        let steps = (0..=255u32).step_by(51);
        let colours: Vec<u32> = steps.clone().flat_map(|r| (0..=255u32).step_by(51).flat_map(move |g| (0..=255u32).step_by(51).map(move |b| 0xff00_0000 | r << 16 | g << 8 | b))).collect();
        for &ground in &colours {
            // Some grounds are too grey for even black and white.
            let best = contrast(0xffff_ffff, ground).max(contrast(0xff00_0000, ground));
            for &colour in &colours {
                for least in Theme::ALL.map(Theme::least) {
                    let read = readable(colour, ground, least);
                    assert!(contrast(read, ground) >= least.min(best), "{colour:x} on {ground:x}: {read:x}");
                }
            }
        }
        // Red stays red, and what can be read stays as it is.
        let red = readable(0xffaa_0000, 0xff00_0000, 70).to_be_bytes();
        assert!(red[1] > red[2] + 40 && red[2] == red[3], "{red:x?}");
        assert_eq!(readable(0xffaa_aaaa, 0xff00_0000, 70), 0xffaa_aaaa);
    }
}
