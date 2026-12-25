//! WolfTerminal keyboard encoding (P5): turns a key press into the bytes a
//! program running in the terminal reads, following xterm's conventions.
//!
//! - Characters are sent as UTF-8, so a Turkish layout's ç, ğ, ı, ö, ş, ü
//!   reach the program as typed. Ctrl turns an ASCII letter or one of
//!   `@ [ \ ] ^ _ ?` (and `space 2 6 -`) into its control code.
//! - Alt (Meta) prefixes ESC.
//! - Cursor keys send `ESC [ x`, or `ESC O x` in application cursor mode;
//!   with modifiers they send `ESC [ 1 ; m x`, where m is 1 + Shift (1) +
//!   Alt (2) + Ctrl (4).
//! - Editing keys send `ESC [ n ~`, F1–F4 `ESC O P..S`, F5–F12 `ESC [ n ~`.
//!
//! Pure and allocation-free.

#[cfg(test)]
#[path = "terminal.rs"]
mod terminal;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Backspace,
    Tab,
    Escape,
    Up,
    Down,
    Right,
    Left,
    Home,
    End,
    Insert,
    Delete,
    PageUp,
    PageDown,
    /// F1 to F12.
    F(u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

impl Mods {
    fn code(self) -> u8 {
        1 + u8::from(self.shift) + 2 * u8::from(self.alt) + 4 * u8::from(self.ctrl)
    }

    fn any(self) -> bool {
        self.shift || self.alt || self.ctrl
    }
}

pub const MAX_BYTES: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Encoded {
    bytes: [u8; MAX_BYTES],
    len: usize,
}

impl Encoded {
    const EMPTY: Self = Self {
        bytes: [0; MAX_BYTES],
        len: 0,
    };

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    /// `self` followed by `next`, or `None` if both don't fit.
    pub fn then(mut self, next: &Encoded) -> Option<Self> {
        if self.len + next.len > MAX_BYTES {
            return None;
        }
        self.push_all(next.as_bytes());
        Some(self)
    }

    fn push(&mut self, byte: u8) {
        self.bytes[self.len] = byte;
        self.len += 1;
    }

    fn push_all(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.push(byte);
        }
    }

    fn number(&mut self, n: u8) {
        if n >= 10 {
            self.push(b'0' + n / 10);
        }
        self.push(b'0' + n % 10);
    }
}

/// The control code Ctrl gives an ASCII character, if any.
fn control(c: u8) -> Option<u8> {
    match c {
        b'a'..=b'z' => Some(c - b'a' + 1),
        b'@'..=b'_' => Some(c & 0x1f),
        b' ' | b'2' => Some(0),
        b'6' => Some(0x1e),
        b'-' => Some(0x1f),
        b'?' => Some(0x7f),
        _ => None,
    }
}

pub fn encode(key: Key, mods: Mods, application_cursor: bool) -> Encoded {
    let mut out = Encoded::EMPTY;
    // A final byte after `ESC [` (with modifiers) or `ESC O`/`ESC [`.
    let cursor = |out: &mut Encoded, last: u8| {
        if mods.any() {
            out.push_all(b"\x1b[1;");
            out.number(mods.code());
        } else if application_cursor {
            out.push_all(b"\x1bO");
        } else {
            out.push_all(b"\x1b[");
        }
        out.push(last);
    };
    let tilde = |out: &mut Encoded, n: u8| {
        out.push_all(b"\x1b[");
        out.number(n);
        if mods.any() {
            out.push(b';');
            out.number(mods.code());
        }
        out.push(b'~');
    };
    let meta = |out: &mut Encoded| {
        if mods.alt {
            out.push(0x1b);
        }
    };
    match key {
        Key::Char(c) => {
            if c.is_ascii() {
                let byte = c as u8;
                if byte < 0x20 || byte == 0x7f {
                    // Controls come as their own keys.
                    return out;
                }
                meta(&mut out);
                match (mods.ctrl, control(byte)) {
                    (true, Some(code)) => out.push(code),
                    _ => out.push(byte),
                }
            } else {
                meta(&mut out);
                let mut utf8 = [0u8; 4];
                out.push_all(c.encode_utf8(&mut utf8).as_bytes());
            }
        }
        Key::Enter => {
            meta(&mut out);
            out.push(b'\r');
        }
        Key::Backspace => {
            meta(&mut out);
            out.push(if mods.ctrl { 0x08 } else { 0x7f });
        }
        Key::Tab if mods.shift => out.push_all(b"\x1b[Z"),
        Key::Tab => {
            meta(&mut out);
            out.push(b'\t');
        }
        Key::Escape => {
            meta(&mut out);
            out.push(0x1b);
        }
        Key::Up => cursor(&mut out, b'A'),
        Key::Down => cursor(&mut out, b'B'),
        Key::Right => cursor(&mut out, b'C'),
        Key::Left => cursor(&mut out, b'D'),
        Key::Home => cursor(&mut out, b'H'),
        Key::End => cursor(&mut out, b'F'),
        Key::Insert => tilde(&mut out, 2),
        Key::Delete => tilde(&mut out, 3),
        Key::PageUp => tilde(&mut out, 5),
        Key::PageDown => tilde(&mut out, 6),
        Key::F(n @ 1..=4) => {
            let last = b'P' + (n - 1);
            if mods.any() {
                out.push_all(b"\x1b[1;");
                out.number(mods.code());
            } else {
                out.push_all(b"\x1bO");
            }
            out.push(last);
        }
        Key::F(n @ 5..=12) => {
            const CODES: [u8; 8] = [15, 17, 18, 19, 20, 21, 23, 24];
            tilde(&mut out, CODES[usize::from(n - 5)]);
        }
        Key::F(_) => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::terminal;
    use super::*;

    const NONE: Mods = Mods {
        shift: false,
        alt: false,
        ctrl: false,
    };
    const CTRL: Mods = Mods { ctrl: true, ..NONE };
    const ALT: Mods = Mods { alt: true, ..NONE };
    const SHIFT: Mods = Mods {
        shift: true,
        ..NONE
    };

    fn bytes(key: Key, mods: Mods) -> Vec<u8> {
        encode(key, mods, false).as_bytes().to_vec()
    }

    #[test]
    fn encodings_join_in_order_only_while_they_fit() {
        let a = encode(Key::Char('a'), NONE, false);
        let up = encode(Key::Up, NONE, false);
        assert_eq!(a.then(&up).unwrap().as_bytes(), b"a\x1b[A");
        let mut full = a;
        for _ in 1..MAX_BYTES {
            full = full.then(&a).unwrap();
        }
        assert_eq!(full.as_bytes(), [b'a'; MAX_BYTES]);
        assert_eq!(full.then(&a), None);
        assert_eq!(full.then(&Encoded::EMPTY), Some(full));
    }

    #[test]
    fn characters_are_utf8_and_turkish_letters_arrive_as_typed() {
        assert_eq!(bytes(Key::Char('a'), NONE), b"a");
        assert_eq!(
            bytes(Key::Char('A'), SHIFT),
            b"A",
            "shift is already in the character"
        );
        for (c, utf8) in [
            ('ç', "ç"),
            ('ğ', "ğ"),
            ('ı', "ı"),
            ('İ', "İ"),
            ('ö', "ö"),
            ('ş', "ş"),
            ('ü', "ü"),
            ('€', "€"),
            ('🐺', "🐺"),
        ] {
            assert_eq!(bytes(Key::Char(c), NONE), utf8.as_bytes());
            let mut alt = vec![0x1b];
            alt.extend_from_slice(utf8.as_bytes());
            assert_eq!(bytes(Key::Char(c), ALT), alt);
            // Ctrl doesn't change a letter outside ASCII.
            assert_eq!(bytes(Key::Char(c), CTRL), utf8.as_bytes());
        }
        // Control characters come as keys of their own, not as Char.
        for c in ['\0', '\n', '\x1b', '\x7f'] {
            assert_eq!(bytes(Key::Char(c), NONE), b"");
        }
    }

    #[test]
    fn ctrl_gives_control_codes() {
        assert_eq!(bytes(Key::Char('c'), CTRL), [0x03]);
        assert_eq!(bytes(Key::Char('C'), CTRL), [0x03]);
        for (c, code) in [
            ('@', 0),
            (' ', 0),
            ('2', 0),
            ('[', 0x1b),
            ('\\', 0x1c),
            (']', 0x1d),
            ('^', 0x1e),
            ('6', 0x1e),
            ('_', 0x1f),
            ('-', 0x1f),
            ('?', 0x7f),
        ] {
            assert_eq!(bytes(Key::Char(c), CTRL), [code], "{c}");
        }
        // Characters without a control code are sent as they are.
        assert_eq!(bytes(Key::Char('1'), CTRL), b"1");
        assert_eq!(
            bytes(
                Key::Char('x'),
                Mods {
                    ctrl: true,
                    alt: true,
                    ..NONE
                }
            ),
            [0x1b, 0x18]
        );
        for c in 'a'..='z' {
            assert_eq!(bytes(Key::Char(c), CTRL), [c as u8 - b'a' + 1]);
        }
    }

    #[test]
    fn editing_and_control_keys() {
        assert_eq!(bytes(Key::Enter, NONE), b"\r");
        assert_eq!(bytes(Key::Enter, ALT), b"\x1b\r");
        assert_eq!(bytes(Key::Backspace, NONE), [0x7f]);
        assert_eq!(bytes(Key::Backspace, CTRL), [0x08]);
        assert_eq!(bytes(Key::Tab, NONE), b"\t");
        assert_eq!(bytes(Key::Tab, SHIFT), b"\x1b[Z");
        assert_eq!(bytes(Key::Escape, NONE), b"\x1b");
        assert_eq!(bytes(Key::Escape, ALT), b"\x1b\x1b");
        assert_eq!(bytes(Key::Insert, NONE), b"\x1b[2~");
        assert_eq!(bytes(Key::Delete, NONE), b"\x1b[3~");
        assert_eq!(bytes(Key::PageUp, NONE), b"\x1b[5~");
        assert_eq!(bytes(Key::PageDown, CTRL), b"\x1b[6;5~");
    }

    #[test]
    fn cursor_keys_follow_the_mode_and_the_modifiers() {
        for (key, last) in [
            (Key::Up, b'A'),
            (Key::Down, b'B'),
            (Key::Right, b'C'),
            (Key::Left, b'D'),
            (Key::Home, b'H'),
            (Key::End, b'F'),
        ] {
            assert_eq!(encode(key, NONE, false).as_bytes(), [0x1b, b'[', last]);
            assert_eq!(encode(key, NONE, true).as_bytes(), [0x1b, b'O', last]);
            // With modifiers the mode doesn't matter.
            for app in [false, true] {
                assert_eq!(
                    encode(key, SHIFT, app).as_bytes(),
                    [0x1b, b'[', b'1', b';', b'2', last]
                );
                let all = Mods {
                    shift: true,
                    alt: true,
                    ctrl: true,
                };
                assert_eq!(
                    encode(key, all, app).as_bytes(),
                    [0x1b, b'[', b'1', b';', b'8', last]
                );
            }
        }
        assert_eq!(bytes(Key::Left, CTRL), b"\x1b[1;5D");
        assert_eq!(bytes(Key::Right, ALT), b"\x1b[1;3C");
    }

    #[test]
    fn function_keys() {
        let plain: Vec<Vec<u8>> = (1..=12).map(|n| bytes(Key::F(n), NONE)).collect();
        let expected: [&[u8]; 12] = [
            b"\x1bOP",
            b"\x1bOQ",
            b"\x1bOR",
            b"\x1bOS",
            b"\x1b[15~",
            b"\x1b[17~",
            b"\x1b[18~",
            b"\x1b[19~",
            b"\x1b[20~",
            b"\x1b[21~",
            b"\x1b[23~",
            b"\x1b[24~",
        ];
        assert_eq!(plain, expected.map(|e| e.to_vec()));
        assert_eq!(bytes(Key::F(1), CTRL), b"\x1b[1;5P");
        assert_eq!(
            bytes(
                Key::F(12),
                Mods {
                    shift: true,
                    alt: true,
                    ctrl: true
                }
            ),
            b"\x1b[24;8~"
        );
        assert_eq!(bytes(Key::F(0), NONE), b"");
        assert_eq!(bytes(Key::F(13), NONE), b"");
    }

    #[test]
    fn every_key_fits_and_cursor_keys_drive_the_terminal() {
        let keys = [
            Key::Enter,
            Key::Backspace,
            Key::Tab,
            Key::Escape,
            Key::Up,
            Key::Down,
            Key::Right,
            Key::Left,
            Key::Home,
            Key::End,
            Key::Insert,
            Key::Delete,
            Key::PageUp,
            Key::PageDown,
            Key::Char('z'),
            Key::Char('ğ'),
            Key::Char('🐺'),
        ];
        for key in keys.into_iter().chain((1..=12).map(Key::F)) {
            for bits in 0..8u8 {
                let mods = Mods {
                    shift: bits & 1 != 0,
                    alt: bits & 2 != 0,
                    ctrl: bits & 4 != 0,
                };
                for app in [false, true] {
                    let e = encode(key, mods, app);
                    assert!(
                        !e.as_bytes().is_empty() && e.as_bytes().len() <= MAX_BYTES,
                        "{key:?} {mods:?}"
                    );
                }
            }
        }
        // Echoed back into a terminal, the default cursor keys move its cursor.
        let mut t = terminal::Terminal::<10, 4>::new();
        t.feed(b"\x1b[3;5H");
        for key in [
            Key::Up,
            Key::Right,
            Key::Right,
            Key::Down,
            Key::Down,
            Key::Left,
        ] {
            t.feed(encode(key, NONE, false).as_bytes());
        }
        assert_eq!(t.cursor(), (3, 5));
        t.feed(encode(Key::Home, NONE, false).as_bytes());
        assert_eq!(t.cursor(), (0, 0));
    }
}
