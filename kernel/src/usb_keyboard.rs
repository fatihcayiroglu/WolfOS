//! Keys from USB boot keyboard reports (HID 1.11 Appendix B.1, usage page 7).
//!
//! A boot report says which keys are down now, not which went down, so the
//! decoder keeps the previous report and turns every usage that is new in
//! this one into a key press, in report order, under this report's
//! modifiers. Caps Lock toggles on its own press. A report holding the
//! ErrorRollOver usage says the device could not tell which keys are down:
//! it produces nothing and leaves the previous state as it was, as the
//! specification asks. US layout only; no allocation.

/// Keys a boot report can hold at once.
pub const BOOT_KEYS: usize = 6;

#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
const ERROR_ROLL_OVER: u8 = 0x01;
#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
const MODIFIER_SHIFT: u8 = (1 << 1) | (1 << 5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Character(u8),
    Enter,
    Backspace,
}

/// The key presses one report produced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Presses {
    keys: [Key; BOOT_KEYS],
    len: usize,
}

impl Presses {
    #[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
    const fn none() -> Self {
        Self {
            keys: [Key::Enter; BOOT_KEYS],
            len: 0,
        }
    }

    #[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
    pub fn as_slice(&self) -> &[Key] {
        &self.keys[..self.len]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The report was decoded; its new presses (possibly none).
    Keys(Presses),
    /// ErrorRollOver: the report was ignored.
    RollOver,
}

pub struct BootKeyboardDecoder {
    previous: [u8; BOOT_KEYS],
    caps_lock: bool,
    /// Usages that went down but map to nothing here (arrows, F-keys...).
    pub unmapped: u32,
}

impl BootKeyboardDecoder {
    pub const fn new() -> Self {
        Self {
            previous: [0; BOOT_KEYS],
            caps_lock: false,
            unmapped: 0,
        }
    }

    #[cfg(test)]
    pub fn caps_lock(&self) -> bool {
        self.caps_lock
    }

    #[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
    pub fn feed(&mut self, modifiers: u8, keys: [u8; BOOT_KEYS]) -> Outcome {
        if keys.contains(&ERROR_ROLL_OVER) {
            return Outcome::RollOver;
        }
        let shift = modifiers & MODIFIER_SHIFT != 0;
        let mut presses = Presses::none();
        for (index, &usage) in keys.iter().enumerate() {
            if usage == 0 || self.previous.contains(&usage) || keys[..index].contains(&usage) {
                continue;
            }
            if usage == 0x39 {
                self.caps_lock = !self.caps_lock;
                continue;
            }
            match translate(usage, shift, self.caps_lock) {
                Some(key) => {
                    presses.keys[presses.len] = key;
                    presses.len += 1;
                }
                None => self.unmapped = self.unmapped.saturating_add(1),
            }
        }
        self.previous = keys;
        Outcome::Keys(presses)
    }
}

/// One keyboard-page usage under the US layout.
#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
pub fn translate(usage: u8, shift: bool, caps_lock: bool) -> Option<Key> {
    const DIGITS: &[u8; 10] = b"1234567890";
    const SHIFTED_DIGITS: &[u8; 10] = b"!@#$%^&*()";
    // 0x2d..=0x38, with 0x32 (non-US #) left out.
    const PUNCTUATION: &[u8; 12] = b"-=[]\\\0;'`,./";
    const SHIFTED_PUNCTUATION: &[u8; 12] = b"_+{}|\0:\"~<>?";
    let key = match usage {
        0x04..=0x1d => {
            let letter = b'a' + (usage - 0x04);
            Key::Character(if shift ^ caps_lock {
                letter.to_ascii_uppercase()
            } else {
                letter
            })
        }
        0x1e..=0x27 => {
            let at = usize::from(usage - 0x1e);
            Key::Character(if shift {
                SHIFTED_DIGITS[at]
            } else {
                DIGITS[at]
            })
        }
        0x28 | 0x58 => Key::Enter,
        0x2a => Key::Backspace,
        0x2c => Key::Character(b' '),
        0x2d..=0x38 => {
            let at = usize::from(usage - 0x2d);
            let byte = if shift {
                SHIFTED_PUNCTUATION[at]
            } else {
                PUNCTUATION[at]
            };
            if byte == 0 {
                return None;
            }
            Key::Character(byte)
        }
        _ => return None,
    };
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(decoder: &mut BootKeyboardDecoder, modifiers: u8, down: &[u8]) -> Vec<Key> {
        let mut report = [0u8; BOOT_KEYS];
        report[..down.len()].copy_from_slice(down);
        match decoder.feed(modifiers, report) {
            Outcome::Keys(presses) => presses.as_slice().to_vec(),
            Outcome::RollOver => panic!("unexpected rollover"),
        }
    }

    #[test]
    fn a_held_key_is_one_press() {
        let mut d = BootKeyboardDecoder::new();
        assert_eq!(keys(&mut d, 0, &[0x0b]), [Key::Character(b'h')]);
        assert_eq!(keys(&mut d, 0, &[0x0b]), []);
        assert_eq!(keys(&mut d, 0, &[]), []);
        assert_eq!(keys(&mut d, 0, &[0x0b]), [Key::Character(b'h')]);
    }

    #[test]
    fn overlapping_keys_press_in_report_order() {
        let mut d = BootKeyboardDecoder::new();
        assert_eq!(keys(&mut d, 0, &[0x0b]), [Key::Character(b'h')]);
        // 'e' goes down before 'h' is released: only 'e' is new.
        assert_eq!(keys(&mut d, 0, &[0x0b, 0x08]), [Key::Character(b'e')]);
        // 'h' moves out of slot 0; 'e' stays down; 'l' and 'x' are new.
        assert_eq!(
            keys(&mut d, 0, &[0x08, 0x0f, 0x1b]),
            [Key::Character(b'l'), Key::Character(b'x')]
        );
        // A usage listed twice in one report counts once.
        assert_eq!(keys(&mut d, 0, &[0x13, 0x13]), [Key::Character(b'p')]);
    }

    #[test]
    fn shift_and_caps_lock() {
        let mut d = BootKeyboardDecoder::new();
        assert_eq!(keys(&mut d, 0x02, &[0x04]), [Key::Character(b'A')]);
        assert_eq!(keys(&mut d, 0x20, &[0x1e]), [Key::Character(b'!')]);
        assert_eq!(keys(&mut d, 0x20, &[0x38]), [Key::Character(b'?')]);
        assert_eq!(keys(&mut d, 0, &[0x39]), []);
        assert!(d.caps_lock());
        assert_eq!(keys(&mut d, 0, &[]), []);
        assert_eq!(keys(&mut d, 0, &[0x05]), [Key::Character(b'B')]);
        assert_eq!(keys(&mut d, 0x02, &[0x06]), [Key::Character(b'c')]);
        // Caps Lock does not shift digits.
        assert_eq!(keys(&mut d, 0, &[0x1f]), [Key::Character(b'2')]);
        assert_eq!(keys(&mut d, 0, &[0x39]), []);
        assert!(!d.caps_lock());
    }

    #[test]
    fn control_keys_and_unmapped_usages() {
        let mut d = BootKeyboardDecoder::new();
        assert_eq!(
            keys(&mut d, 0, &[0x28, 0x2a, 0x2c, 0x58]),
            [Key::Enter, Key::Backspace, Key::Character(b' '), Key::Enter]
        );
        // Right arrow (0x4f), F1 (0x3a) and non-US # (0x32) map to nothing.
        assert_eq!(keys(&mut d, 0, &[0x4f, 0x3a, 0x32]), []);
        assert_eq!(d.unmapped, 3);
    }

    #[test]
    fn rollover_leaves_the_previous_state() {
        let mut d = BootKeyboardDecoder::new();
        assert_eq!(keys(&mut d, 0, &[0x04]), [Key::Character(b'a')]);
        assert_eq!(d.feed(0, [1, 1, 1, 1, 1, 1]), Outcome::RollOver);
        // 'a' is still down from before the phantom report: no new press.
        assert_eq!(keys(&mut d, 0, &[0x04, 0x05]), [Key::Character(b'b')]);
    }

    #[test]
    fn every_printable_us_character_is_reachable() {
        let mut seen = std::collections::BTreeSet::new();
        for usage in 0..=0xffu8 {
            for shift in [false, true] {
                if let Some(Key::Character(c)) = translate(usage, shift, false) {
                    seen.insert(c);
                }
            }
        }
        let want: std::collections::BTreeSet<u8> = (0x20..=0x7e).collect();
        assert_eq!(seen, want);
    }
}
