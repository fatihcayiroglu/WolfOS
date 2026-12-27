//! PS/2 scan code set 1 to USB HID keyboard usages (P5 WolfInput).
//!
//! The desktop routes keys as HID usages (page 7), so a PS/2 keyboard joins
//! the same path as a USB one: this turns the bytes the i8042 delivers into
//! key presses and releases with their HID usage, and the keyboard layout
//! (`hid_keymap`) does the rest.
//!
//! - `E0` selects the extended keys (right Ctrl and Alt, the arrows and the
//!   navigation block, keypad Enter and /, the GUI and Menu keys).
//! - The shift bytes a keyboard adds around Print Screen and the navigation
//!   keys (`E0 2A`, `E0 AA`, `E0 36`, `E0 B6`) are not keys and are dropped.
//! - Pause sends `E1 1D 45 E1 9D C5` and no release; it becomes one press and
//!   one release. A broken sequence produces nothing.
//! - Controller replies and unknown codes produce nothing and leave no state
//!   behind.
//!
//! Pure: no ports, no interrupts.

/// HID usage of the Pause key.
#[cfg(any(test, feature = "ps2-desktop-terminal-smoke", wolfos_desktop))]
pub const PAUSE: u16 = 0x48;
#[cfg(any(test, feature = "ps2-desktop-terminal-smoke", wolfos_desktop))]
const PAUSE_SEQUENCE: [u8; 5] = [0x1d, 0x45, 0xe1, 0x9d, 0xc5];

/// Keys without a prefix, by make code.
#[cfg(any(test, feature = "ps2-desktop-terminal-smoke", wolfos_desktop))]
const fn plain(code: u8) -> Option<u16> {
    Some(match code {
        0x01 => 0x29,
        // 1..9, 0
        0x02..=0x0b => 0x1e + (code - 0x02) as u16,
        0x0c => 0x2d,
        0x0d => 0x2e,
        0x0e => 0x2a,
        0x0f => 0x2b,
        0x10 => 0x14,
        0x11 => 0x1a,
        0x12 => 0x08,
        0x13 => 0x15,
        0x14 => 0x17,
        0x15 => 0x1c,
        0x16 => 0x18,
        0x17 => 0x0c,
        0x18 => 0x12,
        0x19 => 0x13,
        0x1a => 0x2f,
        0x1b => 0x30,
        0x1c => 0x28,
        0x1d => 0xe0,
        0x1e => 0x04,
        0x1f => 0x16,
        0x20 => 0x07,
        0x21 => 0x09,
        0x22 => 0x0a,
        0x23 => 0x0b,
        0x24 => 0x0d,
        0x25 => 0x0e,
        0x26 => 0x0f,
        0x27 => 0x33,
        0x28 => 0x34,
        0x29 => 0x35,
        0x2a => 0xe1,
        0x2b => 0x31,
        0x2c => 0x1d,
        0x2d => 0x1b,
        0x2e => 0x06,
        0x2f => 0x19,
        0x30 => 0x05,
        0x31 => 0x11,
        0x32 => 0x10,
        0x33 => 0x36,
        0x34 => 0x37,
        0x35 => 0x38,
        0x36 => 0xe5,
        0x37 => 0x55,
        0x38 => 0xe2,
        0x39 => 0x2c,
        0x3a => 0x39,
        // F1..F10
        0x3b..=0x44 => 0x3a + (code - 0x3b) as u16,
        0x45 => 0x53,
        0x46 => 0x47,
        0x47 => 0x5f,
        0x48 => 0x60,
        0x49 => 0x61,
        0x4a => 0x56,
        0x4b => 0x5c,
        0x4c => 0x5d,
        0x4d => 0x5e,
        0x4e => 0x57,
        0x4f => 0x59,
        0x50 => 0x5a,
        0x51 => 0x5b,
        0x52 => 0x62,
        0x53 => 0x63,
        // Print Screen with Alt held has a code of its own.
        0x54 => 0x46,
        0x56 => 0x64,
        0x57 => 0x44,
        0x58 => 0x45,
        _ => return None,
    })
}

/// Keys after an `E0` prefix, by make code.
#[cfg(any(test, feature = "ps2-desktop-terminal-smoke", wolfos_desktop))]
const fn extended(code: u8) -> Option<u16> {
    Some(match code {
        0x1c => 0x58,
        0x1d => 0xe4,
        0x35 => 0x54,
        0x37 => 0x46,
        0x38 => 0xe6,
        // Ctrl+Pause (Break) sends E0 46.
        0x46 => PAUSE,
        0x47 => 0x4a,
        0x48 => 0x52,
        0x49 => 0x4b,
        0x4b => 0x50,
        0x4d => 0x4f,
        0x4f => 0x4d,
        0x50 => 0x51,
        0x51 => 0x4e,
        0x52 => 0x49,
        0x53 => 0x4c,
        0x5b => 0xe3,
        0x5c => 0xe7,
        0x5d => 0x65,
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "ps2-desktop-terminal-smoke", wolfos_desktop))]
pub struct KeyEvent {
    pub usage: u16,
    pub down: bool,
}

/// What one byte produced: nothing, one event, or Pause's press and
/// release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "ps2-desktop-terminal-smoke", wolfos_desktop))]
pub struct Events {
    list: [KeyEvent; 2],
    len: u8,
}

#[cfg(any(test, feature = "ps2-desktop-terminal-smoke", wolfos_desktop))]
impl Events {
    #[cfg(any(test, feature = "ps2-desktop-terminal-smoke", wolfos_desktop))]
    const NONE: Self = Self {
        list: [KeyEvent {
            usage: 0,
            down: false,
        }; 2],
        len: 0,
    };

    #[cfg(any(test, feature = "ps2-desktop-terminal-smoke", wolfos_desktop))]
    fn one(usage: u16, down: bool) -> Self {
        let mut events = Self::NONE;
        events.list[0] = KeyEvent { usage, down };
        events.len = 1;
        events
    }

    #[cfg(any(test, feature = "ps2-desktop-terminal-smoke", wolfos_desktop))]
    pub fn as_slice(&self) -> &[KeyEvent] {
        &self.list[..usize::from(self.len)]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ready,
    Extended,
    /// Bytes of the Pause sequence seen after its `E1`.
    Pause(u8),
}

pub struct Set1 {
    state: State,
}

impl Default for Set1 {
    fn default() -> Self {
        Self::new()
    }
}

impl Set1 {
    pub const fn new() -> Self {
        Self {
            state: State::Ready,
        }
    }

    /// Forget a half-received sequence, as after lost input.
    #[cfg(test)]
    pub fn reset(&mut self) {
        self.state = State::Ready;
    }

    #[cfg(any(test, feature = "ps2-desktop-terminal-smoke", wolfos_desktop))]
    pub fn feed(&mut self, byte: u8) -> Events {
        match self.state {
            State::Pause(seen) => {
                if PAUSE_SEQUENCE[usize::from(seen)] != byte {
                    self.state = State::Ready;
                    return Events::NONE;
                }
                if usize::from(seen) + 1 < PAUSE_SEQUENCE.len() {
                    self.state = State::Pause(seen + 1);
                    return Events::NONE;
                }
                self.state = State::Ready;
                let mut events = Events::one(PAUSE, true);
                events.list[1] = KeyEvent {
                    usage: PAUSE,
                    down: false,
                };
                events.len = 2;
                events
            }
            State::Ready | State::Extended => {
                let was_extended = self.state == State::Extended;
                self.state = State::Ready;
                match byte {
                    0xe0 => {
                        self.state = State::Extended;
                        Events::NONE
                    }
                    0xe1 => {
                        self.state = State::Pause(0);
                        Events::NONE
                    }
                    _ => {
                        let (code, down) = (byte & 0x7f, byte & 0x80 == 0);
                        let usage = if was_extended {
                            extended(code)
                        } else {
                            plain(code)
                        };
                        match usage {
                            Some(usage) => Events::one(usage, down),
                            None => Events::NONE,
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "hid_keymap.rs"]
mod hid_keymap;

#[cfg(test)]
mod tests {
    use super::hid_keymap::{Keymap, Layout, terminal_keys::Key};
    use super::*;

    fn feed_all(decoder: &mut Set1, bytes: &[u8]) -> Vec<(u16, bool)> {
        bytes
            .iter()
            .flat_map(|&b| {
                decoder
                    .feed(b)
                    .as_slice()
                    .iter()
                    .map(|e| (e.usage, e.down))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Every key: its make bytes.
    fn every_key() -> Vec<(Vec<u8>, u16)> {
        let mut keys = Vec::new();
        for code in 0u8..0x80 {
            if let Some(usage) = plain(code) {
                keys.push((vec![code], usage));
            }
            if let Some(usage) = extended(code) {
                keys.push((vec![0xe0, code], usage));
            }
        }
        keys
    }

    #[test]
    fn every_key_presses_and_releases_with_one_usage() {
        let keys = every_key();
        assert_eq!(keys.len(), 87 + 19);
        let mut seen = std::collections::HashSet::new();
        for (make, usage) in &keys {
            // Print Screen has a second code, with Alt held.
            assert!(seen.insert(*usage) || *make == [0x54], "usage {usage:#x} twice");
            assert!((0x04..=0xe7).contains(usage));
            let mut decoder = Set1::new();
            let mut brk = make.clone();
            *brk.last_mut().unwrap() |= 0x80;
            assert_eq!(feed_all(&mut decoder, make), [(*usage, true)]);
            // Typematic repeat is more presses.
            assert_eq!(feed_all(&mut decoder, make), [(*usage, true)]);
            assert_eq!(feed_all(&mut decoder, &brk), [(*usage, false)]);
            assert_eq!(decoder.state, State::Ready);
        }
    }

    #[test]
    fn standard_positions() {
        let mut d = Set1::new();
        // a, z, q, Enter, Space, Escape, Backspace, Tab
        for (code, usage) in [
            (0x1e, 0x04),
            (0x2c, 0x1d),
            (0x10, 0x14),
            (0x1c, 0x28),
            (0x39, 0x2c),
            (0x01, 0x29),
            (0x0e, 0x2a),
            (0x0f, 0x2b),
            (0x02, 0x1e),
            (0x0b, 0x27),
            (0x3b, 0x3a),
            (0x44, 0x43),
            (0x57, 0x44),
            (0x58, 0x45),
            (0x56, 0x64),
            (0x2b, 0x31),
            (0x2a, 0xe1),
            (0x36, 0xe5),
            (0x1d, 0xe0),
            (0x38, 0xe2),
        ] {
            assert_eq!(feed_all(&mut d, &[code]), [(usage, true)], "{code:#x}");
        }
        for (code, usage) in [
            (0x38, 0xe6),
            (0x1d, 0xe4),
            (0x48, 0x52),
            (0x50, 0x51),
            (0x4b, 0x50),
            (0x4d, 0x4f),
            (0x1c, 0x58),
            (0x35, 0x54),
            (0x53, 0x4c),
            (0x5b, 0xe3),
        ] {
            assert_eq!(
                feed_all(&mut d, &[0xe0, code]),
                [(usage, true)],
                "{code:#x}"
            );
        }
        // The same make code is a different key with and without E0.
        assert_eq!(feed_all(&mut d, &[0x48]), [(0x60, true)]);
    }

    #[test]
    fn prefixes_pause_and_noise() {
        let mut d = Set1::new();
        // Print Screen with its added shift bytes: only the key itself.
        assert_eq!(
            feed_all(&mut d, &[0xe0, 0x2a, 0xe0, 0x37, 0xe0, 0xb7, 0xe0, 0xaa]),
            [(0x46, true), (0x46, false)]
        );
        assert_eq!(
            feed_all(&mut d, &[0x38, 0x54, 0xd4, 0xb8]),
            [(0xe2, true), (0x46, true), (0x46, false), (0xe2, false)]
        );
        // Shift held, then an arrow with the keyboard's shift-release added.
        assert_eq!(
            feed_all(
                &mut d,
                &[0x2a, 0xe0, 0xaa, 0xe0, 0x4b, 0xe0, 0xcb, 0xe0, 0x2a, 0xaa]
            ),
            [(0xe1, true), (0x50, true), (0x50, false), (0xe1, false)]
        );
        // Pause: one press and one release at the end.
        let pause = [0xe1, 0x1d, 0x45, 0xe1, 0x9d, 0xc5];
        for (i, &b) in pause.iter().enumerate() {
            let out = d.feed(b);
            if i + 1 < pause.len() {
                assert_eq!(out.as_slice(), [], "byte {i}");
            } else {
                assert_eq!(
                    out.as_slice(),
                    [
                        KeyEvent {
                            usage: PAUSE,
                            down: true
                        },
                        KeyEvent {
                            usage: PAUSE,
                            down: false
                        }
                    ]
                );
            }
        }
        // A broken Pause produces nothing and the next key is normal.
        assert_eq!(feed_all(&mut d, &[0xe1, 0x1d, 0x1e, 0x1e]), [(0x04, true)]);
        assert_eq!(feed_all(&mut d, &[0xe1, 0x1d, 0x45, 0xe1, 0x9d, 0x1e]), []);
        assert_eq!(d.state, State::Ready);
        // Ctrl+Pause (Break).
        assert_eq!(
            feed_all(&mut d, &[0xe0, 0x46, 0xe0, 0xc6]),
            [(PAUSE, true), (PAUSE, false)]
        );
        // Controller replies and unknown codes: nothing, no state left.
        for b in [0x00, 0xfa, 0xfe, 0xee, 0xff, 0x55, 0x59, 0x7f] {
            assert_eq!(feed_all(&mut d, &[b]), [], "{b:#x}");
            assert_eq!(d.state, State::Ready, "{b:#x}");
        }
        // An unknown extended code is dropped and does not extend the next.
        assert_eq!(feed_all(&mut d, &[0xe0, 0x10, 0x48]), [(0x60, true)]);
        // Reset forgets a half-received sequence.
        d.feed(0xe0);
        d.reset();
        assert_eq!(feed_all(&mut d, &[0x48]), [(0x60, true)]);
    }

    #[test]
    fn random_streams_never_leave_a_key_half_decoded() {
        let mut seed = 0x9e37_79b9u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let keys = every_key();
        for _ in 0..200 {
            let mut d = Set1::new();
            for _ in 0..50 {
                d.feed(next() as u8);
            }
            // After any noise, one known key is decoded exactly once its
            // bytes arrive, at most after a Pause sequence runs out.
            for _ in 0..6 {
                if let State::Pause(_) = d.state {
                    d.feed(0x00);
                }
            }
            if d.state == State::Extended {
                d.feed(0x00);
            }
            let (make, usage) = &keys[next() as usize % keys.len()];
            assert_eq!(feed_all(&mut d, make), [(*usage, true)]);
        }
    }

    #[test]
    fn a_ps2_keyboard_types_turkish_through_the_layout() {
        let mut d = Set1::new();
        let mut keys = Keymap::new(Layout::TurkishQ);
        let mut typed = String::new();
        let mut ctrl_c = false;
        let bytes = [
            // Shift + ı-key: I, then ş ı k on the US ; i k positions.
            0x2a, 0x17, 0x97, 0xaa, 0x27, 0xa7, 0x17, 0x97, 0x25, 0xa5, 0x39, 0xb9,
            // ğ ü on [ ], i on ', ö ç on , .
            0x1a, 0x9a, 0x1b, 0x9b, 0x28, 0xa8, 0x33, 0xb3, 0x34, 0xb4,
            // AltGr (right Alt, E0 38) + q is @, not Alt+q.
            0xe0, 0x38, 0x10, 0x90, 0xe0, 0xb8,
            // The ISO key left of z: <, and Shift on the right: >.
            0x56, 0xd6, 0x36, 0x56, 0xd6, 0xb6,
            // Right Ctrl (E0 1D) + c stays Ctrl+C on every layout.
            0xe0, 0x1d, 0x2e, 0xae, 0xe0, 0x9d,
        ];
        for &b in &bytes {
            for event in d.feed(b).as_slice() {
                if let Some((key, mods)) = keys.key(event.usage, event.down) {
                    match key {
                        Key::Char('c') if mods.ctrl => ctrl_c = true,
                        Key::Char(c) => {
                            assert!(!mods.alt && !mods.ctrl, "{c}");
                            typed.push(c);
                        }
                        other => panic!("{other:?}"),
                    }
                }
            }
        }
        assert_eq!(typed, "Işık ğüiöç@<>");
        assert!(ctrl_c);
        assert_eq!(keys.mods(), Default::default());
    }
}
