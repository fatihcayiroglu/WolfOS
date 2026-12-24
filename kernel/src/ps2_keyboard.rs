//! Bounded QEMU PS/2 set-1 keyboard input for an opt-in BSP polling demo.
//! No IRQ registration, controller reprogramming, heap, DMA or device writes.
//! This is NOT a production keyboard driver (USB/HID, layouts, hotplug absent).
//! The normal boot's desktop uses only the checked read of either port.

#[cfg(any(test, all(feature = "ps2-graphics-demo", not(feature = "ps2-graphics-overflow-smoke"))))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Character(u8),
    Enter,
    Backspace,
}

#[cfg(any(test, all(feature = "ps2-graphics-demo", not(feature = "ps2-graphics-overflow-smoke"))))]
const PAUSE_TAIL: [u8; 5] = [0x1d, 0x45, 0xe1, 0x9d, 0xc5];

#[cfg(any(test, all(feature = "ps2-graphics-demo", not(feature = "ps2-graphics-overflow-smoke"))))]
pub struct Set1Decoder {
    left_shift: bool,
    right_shift: bool,
    caps_lock: bool,
    caps_lock_down: bool,
    extended: bool,
    pause_offset: Option<usize>,
}

#[cfg(any(test, all(feature = "ps2-graphics-demo", not(feature = "ps2-graphics-overflow-smoke"))))]
impl Set1Decoder {
    pub const fn new() -> Self {
        Self {
            left_shift: false,
            right_shift: false,
            caps_lock: false,
            caps_lock_down: false,
            extended: false,
            pause_offset: None,
        }
    }

    /// Only report key presses. Releases, prefixes, unmapped keys and controller
    /// responses are deliberately ignored. Consume only the recognized Pause
    /// sequence so a truncated prefix cannot swallow several following keys.
    pub fn feed(&mut self, scan: u8) -> Option<Key> {
        if let Some(offset) = self.pause_offset.take() {
            if PAUSE_TAIL[offset] == scan {
                let next = offset + 1;
                self.pause_offset = (next < PAUSE_TAIL.len()).then_some(next);
                return None;
            }
            self.left_shift = false;
            self.right_shift = false;
            self.caps_lock_down = false;
            if !matches!(scan, 0xe0 | 0xe1) {
                return None;
            }
        }
        if scan == 0xe1 {
            self.extended = false;
            self.pause_offset = Some(0);
            return None;
        }
        if scan == 0xe0 {
            self.extended = true;
            return None;
        }
        if self.extended {
            self.extended = false;
            return None;
        }
        let release = scan & 0x80 != 0;
        let key = scan & 0x7f;
        if key == 0x2a {
            self.left_shift = !release;
            return None;
        }
        if key == 0x36 {
            self.right_shift = !release;
            return None;
        }
        if key == 0x3a {
            if release {
                self.caps_lock_down = false;
            } else if !self.caps_lock_down {
                self.caps_lock = !self.caps_lock;
                self.caps_lock_down = true;
            }
            return None;
        }
        if release {
            return None;
        }
        match key {
            0x1c => Some(Key::Enter),
            0x0e => Some(Key::Backspace),
            0x39 => Some(Key::Character(b' ')),
            _ => {
                let ascii = match key {
                    0x1e => b'a', 0x30 => b'b', 0x2e => b'c', 0x20 => b'd',
                    0x12 => b'e', 0x21 => b'f', 0x22 => b'g', 0x23 => b'h',
                    0x17 => b'i', 0x24 => b'j', 0x25 => b'k', 0x26 => b'l',
                    0x32 => b'm', 0x31 => b'n', 0x18 => b'o', 0x19 => b'p',
                    0x10 => b'q', 0x13 => b'r', 0x1f => b's', 0x14 => b't',
                    0x16 => b'u', 0x2f => b'v', 0x11 => b'w', 0x2d => b'x',
                    0x15 => b'y', 0x2c => b'z',
                    0x0b => b'0', 0x02 => b'1', 0x03 => b'2', 0x04 => b'3',
                    0x05 => b'4', 0x06 => b'5', 0x07 => b'6', 0x08 => b'7',
                    0x09 => b'8', 0x0a => b'9',
                    0x0c => b'-', 0x0d => b'=',
                    0x1a => b'[', 0x1b => b']',
                    0x27 => b';', 0x28 => b'\'', 0x29 => b'`',
                    0x2b => b'\\', 0x33 => b',', 0x34 => b'.', 0x35 => b'/',
                    _ => return None,
                };
                let shift = self.left_shift || self.right_shift;
                let ascii = if ascii.is_ascii_lowercase() {
                    if shift ^ self.caps_lock { ascii.to_ascii_uppercase() } else { ascii }
                } else if shift {
                    match key {
                        0x02 => b'!', 0x03 => b'@', 0x04 => b'#', 0x05 => b'$',
                        0x06 => b'%', 0x07 => b'^', 0x08 => b'&', 0x09 => b'*',
                        0x0a => b'(', 0x0b => b')', 0x0c => b'_', 0x0d => b'+',
                        0x1a => b'{', 0x1b => b'}', 0x27 => b':', 0x28 => b'"',
                        0x29 => b'~', 0x2b => b'|', 0x33 => b'<', 0x34 => b'>',
                        0x35 => b'?', _ => ascii,
                    }
                } else {
                    ascii
                };
                Some(Key::Character(ascii))
            }
        }
    }
}

#[cfg(any(test, not(wolfos_desktop)))]
/// Classify a drained i8042 byte. AUX traffic is not keyboard input; a
/// keyboard parity/timeout error is different: a make or break code may have
/// been lost, so IRQ consumers must stop decoding the entire input session.
fn classify_scancode(status: u8, byte: u8) -> Result<Option<u8>, ()> {
    if status & 0x01 == 0 || status & 0x20 != 0 {
        return Ok(None);
    }
    if status & 0xc0 != 0 {
        return Err(());
    }
    Ok(Some(byte))
}

/// Which i8042 port a byte came from.
#[cfg(any(test, wolfos_desktop))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Port {
    Keyboard,
    Aux,
}

/// Classify a drained byte for a consumer of both ports: each byte goes to
/// its own port's session, and a parity or timeout error stops only that
/// port's session, since one of its bytes may have been lost.
#[cfg(any(test, wolfos_desktop))]
fn classify_either(status: u8, byte: u8) -> Result<Option<(Port, u8)>, Port> {
    if status & 0x01 == 0 {
        return Ok(None);
    }
    let port = if status & 0x20 != 0 { Port::Aux } else { Port::Keyboard };
    if status & 0xc0 != 0 {
        return Err(port);
    }
    Ok(Some((port, byte)))
}

#[cfg(not(test))]
mod hardware {
    use core::arch::asm;

    #[inline]
    unsafe fn read_port(port: u16) -> u8 {
        let value: u8;
        // SAFETY: only QEMU-compatible PS/2 input/status ports are supplied.
        unsafe { asm!("in al, dx", in("dx") port, out("al") value,
            options(nomem, nostack, preserves_flags)); }
        value
    }

    /// Fetch at most one valid keyboard scan code from the 8042 output buffer.
    #[cfg(not(wolfos_desktop))]
    /// Even error and AUX bytes are consumed to prevent stuck output-buffer
    /// status, but never interpreted as a key.
    pub fn read_scancode_checked() -> Result<Option<u8>, ()> {
        // SAFETY: status port read is non-mutating.
        let status = unsafe { read_port(0x64) };
        if status & 0x01 == 0 {
            return Ok(None);
        }
        // SAFETY: status indicated a buffered byte, which must be drained.
        let byte = unsafe { read_port(0x60) };
        super::classify_scancode(status, byte)
    }

    /// Fetch at most one byte from either port, with the port it came
    /// from; the mouse and the keyboard share the one output buffer.
    #[cfg(wolfos_desktop)]
    pub fn read_either_checked() -> Result<Option<(super::Port, u8)>, super::Port> {
        // SAFETY: status port read is non-mutating.
        let status = unsafe { read_port(0x64) };
        if status & 0x01 == 0 {
            return Ok(None);
        }
        // SAFETY: status indicated a buffered byte, which must be drained.
        let byte = unsafe { read_port(0x60) };
        super::classify_either(status, byte)
    }

    // Preserve the original polling-demo interface; the IRQ path uses the
    // checked variant so corrupted keyboard bytes cannot be ignored.
    #[cfg(all(feature = "ps2-graphics-demo", not(feature = "ps2-graphics-irq-smoke")))]
    pub fn read_scancode() -> Option<u8> {
        read_scancode_checked().ok().flatten()
    }
}

// The polling demo reads with `read_scancode`; the IRQ paths take the
// checked read (ADR-0374).
#[cfg(all(not(test), feature = "ps2-graphics-demo", not(feature = "ps2-graphics-irq-smoke")))]
pub use hardware::read_scancode;
#[cfg(all(not(test), any(feature = "ps2-graphics-irq-smoke", feature = "ps2-desktop-terminal-smoke")))]
pub use hardware::read_scancode_checked;
#[cfg(all(not(test), wolfos_desktop))]
pub use hardware::read_either_checked;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn either_port_bytes_go_to_their_own_session() {
        assert_eq!(classify_either(0x00, 0x1e), Ok(None));
        assert_eq!(classify_either(0x01, 0x1e), Ok(Some((Port::Keyboard, 0x1e))));
        assert_eq!(classify_either(0x21, 0x09), Ok(Some((Port::Aux, 0x09))));
        // Errors stop only the port the byte came from.
        assert_eq!(classify_either(0x41, 0x1e), Err(Port::Keyboard));
        assert_eq!(classify_either(0x81, 0x1e), Err(Port::Keyboard));
        assert_eq!(classify_either(0x61, 0x09), Err(Port::Aux));
        assert_eq!(classify_either(0xa1, 0x09), Err(Port::Aux));
        // The keyboard-only reader still ignores mouse bytes.
        assert_eq!(classify_scancode(0x21, 0x09), Ok(None));
    }

    #[test]
    fn controller_error_classification_never_converts_corruption_to_keys() {
        assert_eq!(classify_scancode(0x00, 0x1c), Ok(None)); // no OBF
        assert_eq!(classify_scancode(0x01, 0x1c), Ok(Some(0x1c)));
        assert_eq!(classify_scancode(0x21, 0x1c), Ok(None)); // AUX
        assert_eq!(classify_scancode(0x61, 0x1c), Ok(None)); // errored AUX
        assert_eq!(classify_scancode(0x41, 0xaa), Err(())); // timeout, Shift break
        assert_eq!(classify_scancode(0x81, 0x9e), Err(())); // parity, A break
        assert_eq!(classify_scancode(0xc1, 0x1c), Err(())); // both, Enter
    }

    #[test]
    fn qemu_set1_make_break_enter_and_backspace() {
        let mut d = Set1Decoder::new();
        assert_eq!(d.feed(0x1e), Some(Key::Character(b'a')));
        assert_eq!(d.feed(0x9e), None);
        assert_eq!(d.feed(0x30), Some(Key::Character(b'b')));
        assert_eq!(d.feed(0xb0), None);
        assert_eq!(d.feed(0x0e), Some(Key::Backspace));
        assert_eq!(d.feed(0x8e), None);
        assert_eq!(d.feed(0x1c), Some(Key::Enter));
        assert_eq!(d.feed(0x9c), None);
    }

    #[test]
    fn handles_shift_release_and_unknown_keys_without_phantom_input() {
        let mut d = Set1Decoder::new();
        assert_eq!(d.feed(0x2a), None);
        assert_eq!(d.feed(0x1e), Some(Key::Character(b'A')));
        assert_eq!(d.feed(0x36), None);
        assert_eq!(d.feed(0xaa), None);
        assert_eq!(d.feed(0x30), Some(Key::Character(b'B')));
        assert_eq!(d.feed(0xb6), None);
        assert_eq!(d.feed(0x30), Some(Key::Character(b'b')));
        assert_eq!(d.feed(0x01), None); // Escape
        assert_eq!(d.feed(0x81), None);
    }

    #[test]
    fn maps_us_punctuation_and_shifted_number_row() {
        let mut d = Set1Decoder::new();
        let scans = [
            (0x02, b'1'), (0x03, b'2'), (0x04, b'3'), (0x05, b'4'),
            (0x06, b'5'), (0x07, b'6'), (0x08, b'7'), (0x09, b'8'),
            (0x0a, b'9'), (0x0b, b'0'), (0x0c, b'-'), (0x0d, b'='),
            (0x1a, b'['), (0x1b, b']'), (0x27, b';'), (0x28, b'\''),
            (0x29, b'`'), (0x2b, b'\\'), (0x33, b','), (0x34, b'.'),
            (0x35, b'/'),
        ];
        for (scan, character) in scans {
            assert_eq!(d.feed(scan), Some(Key::Character(character)));
        }
        assert_eq!(d.feed(0x2a), None);
        for (scan, character) in [
            (0x02, b'!'), (0x03, b'@'), (0x04, b'#'), (0x05, b'$'),
            (0x06, b'%'), (0x07, b'^'), (0x08, b'&'), (0x09, b'*'),
            (0x0a, b'('), (0x0b, b')'), (0x0c, b'_'), (0x0d, b'+'),
            (0x1a, b'{'), (0x1b, b'}'), (0x27, b':'), (0x28, b'"'),
            (0x29, b'~'), (0x2b, b'|'), (0x33, b'<'), (0x34, b'>'),
            (0x35, b'?'),
        ] {
            assert_eq!(d.feed(scan), Some(Key::Character(character)));
        }
    }

    #[test]
    fn caps_lock_toggles_once_per_press_and_xors_with_shift() {
        let mut d = Set1Decoder::new();
        assert_eq!(d.feed(0x3a), None);
        assert_eq!(d.feed(0x3a), None); // typematic make must not toggle twice
        assert_eq!(d.feed(0x1e), Some(Key::Character(b'A')));
        assert_eq!(d.feed(0x2a), None);
        assert_eq!(d.feed(0x1e), Some(Key::Character(b'a')));
        assert_eq!(d.feed(0xaa), None);
        assert_eq!(d.feed(0xba), None);
        assert_eq!(d.feed(0x3a), None);
        assert_eq!(d.feed(0x1e), Some(Key::Character(b'a')));
    }

    #[test]
    fn extended_and_pause_bytes_are_never_printable_input() {
        let mut d = Set1Decoder::new();
        assert_eq!(d.feed(0xe0), None);
        assert_eq!(d.feed(0x1c), None); // numpad Enter
        assert_eq!(d.feed(0xe0), None);
        assert_eq!(d.feed(0x9c), None);
        assert_eq!(d.feed(0xe1), None);
        for byte in [0x1d, 0x45, 0xe1, 0x9d, 0xc5] {
            assert_eq!(d.feed(byte), None);
        }
        assert_eq!(d.feed(0x20), Some(Key::Character(b'd')));
    }

    #[test]
    fn malformed_pause_resynchronizes_without_printing_its_tail_or_sticking_shift() {
        let mut d = Set1Decoder::new();
        assert_eq!(d.feed(0x2a), None);
        assert_eq!(d.feed(0xe1), None);
        assert_eq!(d.feed(0x1d), None);
        assert_eq!(d.feed(0x30), None);
        assert_eq!(d.feed(0x1e), Some(Key::Character(b'a')));
    }

    #[test]
    fn malformed_pause_preserves_the_next_extended_prefix() {
        let mut d = Set1Decoder::new();
        assert_eq!(d.feed(0xe1), None);
        assert_eq!(d.feed(0xe0), None);
        assert_eq!(d.feed(0x1c), None);
        assert_eq!(d.feed(0x1c), Some(Key::Enter));
    }
}
