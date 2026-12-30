//! What is typed in WolfTerminal, as a console of Windows tells of keys
//! (ADR-0551): the terminal gives bytes, a program there wants to know which key
//! it was.

use alloc::vec::Vec;

/// One key that was pressed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Press {
    /// The key's number (`VK_`) and its place on the keyboard.
    pub key: u16,
    pub scan: u16,
    /// What it writes, 0 if nothing.
    pub unit: u16,
    /// Which of Shift and its like were down (`dwControlKeyState`).
    pub held: u32,
}

const ALT: u32 = 2;
const CONTROL: u32 = 8;
const SHIFT: u32 = 0x10;
/// One of the keys between the letters and the number pad.
const ENHANCED: u32 = 0x100;

/// How a sequence ends or its number, the key, its place, if it is enhanced.
const FINALS: [(u8, u16, u16, bool); 10] = [
    (b'A', 0x26, 0x48, true), (b'B', 0x28, 0x50, true), (b'C', 0x27, 0x4d, true), (b'D', 0x25, 0x4b, true), (b'F', 0x23, 0x4f, true),
    (b'H', 0x24, 0x47, true), (b'P', 0x70, 0x3b, false), (b'Q', 0x71, 0x3c, false), (b'R', 0x72, 0x3d, false), (b'S', 0x73, 0x3e, false),
];
const NUMBERS: [(u32, u16, u16, bool); 14] = [
    (1, 0x24, 0x47, true), (2, 0x2d, 0x52, true), (3, 0x2e, 0x53, true), (4, 0x23, 0x4f, true), (5, 0x21, 0x49, true), (6, 0x22, 0x51, true),
    (15, 0x74, 0x3f, false), (17, 0x75, 0x40, false), (18, 0x76, 0x41, false), (19, 0x77, 0x42, false), (20, 0x78, 0x43, false),
    (21, 0x79, 0x44, false), (23, 0x7a, 0x57, false), (24, 0x7b, 0x58, false),
];
/// Where a letter or digit is, on a keyboard with American keys.
const ROWS: [(&[u8], u16); 4] = [(b"1234567890", 2), (b"QWERTYUIOP", 0x10), (b"ASDFGHJKL", 0x1e), (b"ZXCVBNM", 0x2c)];

fn place(key: u16) -> u16 {
    ROWS.iter().find_map(|(row, first)| row.iter().position(|&k| u16::from(k) == key).map(|at| first + at as u16)).unwrap_or(0)
}

/// The keys that `bytes` were typed with. A program that asked for sequences
/// itself (`raw`) gets them letter by letter.
pub fn presses(bytes: &[u8], raw: bool) -> Vec<Press> {
    let mut all = Vec::new();
    let mut rest = bytes;
    while let Some((&first, after)) = rest.split_first() {
        if first == 0x1b && !raw {
            if let Some((press, used)) = sequence(after) {
                all.push(press);
                rest = &after[used..];
                continue;
            }
            // Alt with a letter; Escape alone is the last byte or before another.
            if let Some(&(0x20..=0x7e)) = after.first() {
                let mut press = character(char::from(after[0]));
                press.held |= ALT;
                all.push(press);
                rest = &after[1..];
                continue;
            }
        }
        let valid = match core::str::from_utf8(rest) {
            Ok(text) => text,
            Err(error) => core::str::from_utf8(&rest[..error.valid_up_to()]).unwrap_or(""),
        };
        let letter = valid.chars().next().unwrap_or(char::REPLACEMENT_CHARACTER);
        rest = &rest[if valid.is_empty() { 1 } else { letter.len_utf8() }..];
        if letter.len_utf16() == 1 {
            all.push(character(letter));
        } else {
            // Two units are two presses, as with Windows.
            all.extend(letter.encode_utf16(&mut [0; 2]).iter().map(|&unit| Press { unit, ..Press::default() }));
        }
    }
    all
}

fn character(letter: char) -> Press {
    let is = |key: u16, scan: u16, unit: u16, held: u32| Press { key, scan, unit, held };
    match letter {
        '\r' | '\n' => is(13, 0x1c, 13, 0),
        '\t' => is(9, 0x0f, 9, 0),
        '\x1b' => is(27, 1, 27, 0),
        // Backspace here gives what Ctrl and it give there.
        '\x7f' => is(8, 0x0e, 8, 0),
        '\x08' => is(8, 0x0e, 0x7f, CONTROL),
        '\0' => is(0x32, 3, 0, CONTROL | SHIFT),
        '\x01'..='\x1a' => {
            let key = letter as u16 + 0x40;
            is(key, place(key), letter as u16, CONTROL)
        }
        ' ' => is(32, 0x39, 32, 0),
        'a'..='z' => is(letter as u16 - 32, place(letter as u16 - 32), letter as u16, 0),
        'A'..='Z' => is(letter as u16, place(letter as u16), letter as u16, SHIFT),
        '0'..='9' => is(letter as u16, place(letter as u16), letter as u16, 0),
        // Which key it is on is another on each keyboard.
        _ => is(0, 0, u16::try_from(letter as u32).unwrap_or(0), 0),
    }
}

/// What comes after Escape, if it is a key's, and how long it is.
fn sequence(after: &[u8]) -> Option<(Press, usize)> {
    let (&kind, rest) = after.split_first()?;
    if kind != b'[' && kind != b'O' {
        return None;
    }
    let end = rest.iter().position(|b| (0x40..=0x7e).contains(b))?;
    let mut numbers = rest[..end].split(|&b| b == b';').map(|n| core::str::from_utf8(n).ok()?.parse::<u32>().ok());
    let (first, held) = (numbers.next().flatten().unwrap_or(0), numbers.next().flatten().unwrap_or(1).saturating_sub(1));
    // Shift, Alt and Ctrl from bit 0 on.
    let mut held = [(1, SHIFT), (2, ALT), (4, CONTROL)].iter().filter(|k| held & k.0 != 0).fold(0, |all, k| all | k.1);
    let (key, scan, enhanced, unit) = match rest[end] {
        b'~' => NUMBERS.iter().find(|k| k.0 == first).map(|k| (k.1, k.2, k.3, 0))?,
        b'Z' => {
            held |= SHIFT;
            (9, 0x0f, false, 9)
        }
        last => FINALS.iter().find(|k| k.0 == last).map(|k| (k.1, k.2, k.3, 0))?,
    };
    if enhanced {
        held |= ENHANCED;
    }
    Some((Press { key, scan, unit, held }, end + 2))
}

impl Press {
    /// `INPUT_RECORD`: a key that goes down or up, once.
    pub fn record(&self, down: bool) -> [u8; 20] {
        let mut record = [0; 20];
        record[0] = 1;
        record[4] = down.into();
        record[8] = 1;
        for (at, word) in [(10, self.key), (12, self.scan), (14, self.unit)] {
            record[at..at + 2].copy_from_slice(&word.to_le_bytes());
        }
        record[16..].copy_from_slice(&self.held.to_le_bytes());
        record
    }

    /// What C's `_getch` says of it: a letter, or two numbers for a key without
    /// one; nothing for the others.
    pub fn code(&self) -> Option<(u16, Option<u16>)> {
        match (self.unit, self.key) {
            (0, 0x7a | 0x7b) => Some((0xe0, Some(self.scan + 0x2e))),
            (0, _) if self.held & ENHANCED != 0 => Some((0xe0, Some(self.scan))),
            (0, 0x70..=0x79) => Some((0, Some(self.scan))),
            (0, _) => None,
            (unit, _) => Some((unit, None)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(bytes: &[u8]) -> Vec<(u16, u16, u16, u32)> {
        presses(bytes, false).iter().map(|p| (p.key, p.scan, p.unit, p.held)).collect()
    }

    #[test]
    fn letters_are_keys() {
        assert_eq!(told(b"aZ5 \r\t"), [(65, 0x1e, 97, 0), (90, 0x2c, 90, SHIFT), (53, 6, 53, 0), (32, 0x39, 32, 0), (13, 0x1c, 13, 0), (9, 15, 9, 0)]);
        assert_eq!(told(b"\x03\x7f\x08"), [(67, 0x2e, 3, CONTROL), (8, 14, 8, 0), (8, 14, 0x7f, CONTROL)]);
        assert_eq!(told("ş€".as_bytes()), [(0, 0, 0x15f, 0), (0, 0, 0x20ac, 0)]);
        assert_eq!(told("🐺".as_bytes()), [(0, 0, 0xd83d, 0), (0, 0, 0xdc3a, 0)]);
        assert_eq!(told(b"\xff!"), [(0, 0, 0xfffd, 0), (0, 0, 33, 0)]);
    }

    #[test]
    fn sequences_are_keys_without_letters() {
        assert_eq!(told(b"\x1b[A\x1bOB"), [(0x26, 0x48, 0, ENHANCED), (0x28, 0x50, 0, ENHANCED)]);
        assert_eq!(told(b"\x1b[1;5C\x1b[3~\x1b[5;2~"), [(0x27, 0x4d, 0, ENHANCED | CONTROL), (0x2e, 0x53, 0, ENHANCED), (0x21, 0x49, 0, ENHANCED | SHIFT)]);
        assert_eq!(told(b"\x1bOP\x1b[24~\x1b[Z"), [(0x70, 0x3b, 0, 0), (0x7b, 0x58, 0, 0), (9, 15, 9, SHIFT)]);
        // Escape alone, with a letter, and before what is none.
        assert_eq!(told(b"\x1b"), [(27, 1, 27, 0)]);
        assert_eq!(told(b"\x1bx"), [(88, 0x2d, 120, ALT)]);
        assert_eq!(told(b"\x1b\x1b[A").len(), 2);
        assert_eq!(told(b"\x1b[99~").len(), 4);
        // Who asked for them gets them as they are.
        assert_eq!(presses(b"\x1b[A", true).iter().map(|p| p.unit).collect::<Vec<_>>(), [27, 91, 65]);
    }

    #[test]
    fn records_and_codes() {
        let up = presses(b"\x1b[A", false)[0];
        assert_eq!(up.record(true), [1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0x26, 0, 0x48, 0, 0, 0, 0, 1, 0, 0]);
        let codes = |bytes| presses(bytes, false).iter().map(|p| p.code()).collect::<Vec<_>>();
        assert_eq!(codes(b"x\x1b[A\x1bOP\x1b[23~\x03"), [Some((120, None)), Some((0xe0, Some(0x48))), Some((0, Some(0x3b))), Some((0xe0, Some(0x85))), Some((3, None))]);
    }
}
