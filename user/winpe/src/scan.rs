//! `scanf` and `strtol`, `strtod`: numbers and words out of text.

use alloc::{string::String, vec::Vec};

/// Text that is read byte by byte, one of which can be looked at first.
pub trait Input {
    fn peek(&mut self) -> Option<u8>;
    fn skip(&mut self);
}

impl Input for &[u8] {
    fn peek(&mut self) -> Option<u8> {
        self.first().copied()
    }
    fn skip(&mut self) {
        *self = self.get(1..).unwrap_or(&[]);
    }
}

/// What is stored for the program.
#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    /// A whole number and how many bytes it has.
    Whole(u64, usize),
    Point(f64),
    /// A `float`.
    Short(f32),
    /// Characters: wide or not, and with a zero after them or not.
    Text { bytes: Vec<u8>, wide: bool, ended: bool },
}

fn space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t'..=b'\r')
}

/// A whole number as `strtol` takes one: its size, whether it is negative,
/// whether it was too large, and how many bytes it took (0 for none).
pub fn whole(text: &[u8], base: u32) -> (u64, bool, bool, usize) {
    let mut at = text.iter().take_while(|&&b| space(b)).count();
    let negative = text.get(at) == Some(&b'-');
    at += usize::from(matches!(text.get(at), Some(b'-' | b'+')));
    let mut base = base;
    let digit = |at: usize, base: u32| text.get(at).and_then(|&b| char::from(b).to_digit(36)).filter(|&d| d < base);
    if (base == 0 || base == 16) && matches!(text.get(at..at + 2), Some(b"0x" | b"0X")) && digit(at + 2, 16).is_some() {
        (at, base) = (at + 2, 16);
    }
    if base == 0 {
        base = if text.get(at) == Some(&b'0') { 8 } else { 10 };
    }
    let (start, mut value, mut over) = (at, 0u64, false);
    while let Some(digit) = digit(at, base) {
        match value.checked_mul(base.into()).and_then(|v| v.checked_add(digit.into())) {
            Some(next) => value = next,
            None => over = true,
        }
        at += 1;
    }
    if at == start { (0, false, false, 0) } else { (value, negative, over, at) }
}

/// A number with a point as `strtod` takes one, and how many bytes it took.
pub fn point(text: &[u8]) -> (f64, usize) {
    let start = text.iter().take_while(|&&b| space(b)).count();
    let mut at = start + usize::from(matches!(text.get(start), Some(b'-' | b'+')));
    let word = |at: usize, word: &str| text.get(at..at + word.len()).is_some_and(|t| t.eq_ignore_ascii_case(word.as_bytes()));
    let negative = text.get(start) == Some(&b'-');
    let signed = |value: f64| if negative { -value } else { value };
    for (name, value) in [("infinity", f64::INFINITY), ("inf", f64::INFINITY), ("nan", f64::NAN)] {
        if word(at, name) {
            return (signed(value), at + name.len());
        }
    }
    let digits = |at: usize| text[at.min(text.len())..].iter().take_while(|b| b.is_ascii_digit()).count();
    let before = digits(at);
    at += before;
    let mut after = 0;
    if text.get(at) == Some(&b'.') {
        after = digits(at + 1);
        if before + after != 0 {
            at += 1 + after;
        }
    }
    if before + after == 0 {
        return (0.0, 0);
    }
    if matches!(text.get(at), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(text.get(at + 1), Some(b'-' | b'+')));
        let power = digits(at + 1 + sign);
        if power != 0 {
            at += 1 + sign + power;
        }
    }
    let value = core::str::from_utf8(&text[start..at]).ok().and_then(|t| t.parse().ok()).unwrap_or(0.0);
    (value, at)
}

/// Whether `byte` is in the set `[...]` says.
fn holds(set: &[u8], byte: u8) -> bool {
    let (set, not) = match set.strip_prefix(b"^") {
        Some(rest) => (rest, true),
        None => (set, false),
    };
    let mut at = 0;
    let mut found = false;
    while at < set.len() {
        if set.get(at + 1) == Some(&b'-') && at + 2 < set.len() {
            found |= (set[at]..=set[at + 2]).contains(&byte);
            at += 3;
        } else {
            found |= set[at] == byte;
            at += 1;
        }
    }
    found != not
}

/// Read as `format` says, and hand over each thing found in turn: how many were
/// stored, or -1 if the text ended before the first. `store` says false when
/// there is no room. `long` is how many bytes a `long` has.
pub fn scan(input: &mut dyn Input, format: &[u8], wide_format: bool, long: usize, store: &mut dyn FnMut(Found) -> bool) -> i32 {
    let (mut stored, mut taken) = (0, 0u64);
    let mut rest = format;
    let mut early = true;
    fn blanks(input: &mut dyn Input, taken: &mut u64) {
        while input.peek().is_some_and(space) {
            input.skip();
            *taken += 1;
        }
    }
    while let Some((&c, after)) = rest.split_first() {
        rest = after;
        if space(c) {
            blanks(input, &mut taken);
            continue;
        }
        if c != b'%' || rest.first() == Some(&b'%') {
            if c == b'%' {
                rest = &rest[1..];
                blanks(input, &mut taken);
            }
            match input.peek() {
                Some(byte) if byte == c => input.skip(),
                Some(_) => return stored,
                None => break,
            }
            taken += 1;
            continue;
        }
        let keep = rest.first() != Some(&b'*');
        rest = rest.strip_prefix(b"*").unwrap_or(rest);
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        let width = core::str::from_utf8(&rest[..digits]).ok().and_then(|t| t.parse().ok()).unwrap_or(usize::MAX);
        rest = &rest[digits..];
        let (mut bytes, mut wide) = (4, None);
        loop {
            let (skip, size, is) = match rest {
                [b'I', b'6', b'4', ..] => (3, 8, None),
                [b'I', b'3', b'2', ..] => (3, 4, None),
                [b'h', b'h', ..] => (2, 1, Some(false)),
                [b'h', ..] => (1, 2, Some(false)),
                [b'l', b'l', ..] => (2, 8, Some(true)),
                [b'l' | b'w', ..] => (1, long, Some(true)),
                [b'z' | b't', ..] => (1, size_of::<usize>(), None),
                [b'j' | b'L', ..] => (1, 8, None),
                _ => break,
            };
            (bytes, wide) = (size, is);
            rest = &rest[skip..];
        }
        // Without a size a number with a point is a `float`.
        let double = wide == Some(true) || bytes == 8;
        let Some((&kind, after)) = rest.split_first() else { return stored };
        rest = after;
        if kind == b'n' {
            if !store(Found::Whole(taken, bytes)) {
                return stored;
            }
            continue;
        }
        if !matches!(kind, b'c' | b'C' | b'[') {
            blanks(input, &mut taken);
        }
        if input.peek().is_none() {
            break;
        }
        early = false;
        let mut text = Vec::new();
        let mut gather = |most: usize, takes: &mut dyn FnMut(&[u8], u8) -> bool| {
            let mut text = Vec::new();
            while text.len() < most {
                let Some(byte) = input.peek().filter(|&byte| takes(&text, byte)) else { break };
                input.skip();
                text.push(byte);
            }
            taken += text.len() as u64;
            text
        };
        let found = match kind {
            b'd' | b'i' | b'u' | b'x' | b'X' | b'o' | b'p' => {
                let base = match kind {
                    b'd' | b'u' => 10,
                    b'o' => 8,
                    b'i' => 0,
                    _ => 16,
                };
                let text = gather(width, &mut |text, byte| {
                    let digits = text.strip_prefix(b"-").or(text.strip_prefix(b"+")).unwrap_or(text);
                    let hexadecimal = base == 16 || base == 0 && matches!(digits, [b'0', b'x' | b'X', ..]);
                    match byte {
                        b'-' | b'+' => text.is_empty(),
                        b'x' | b'X' => (base == 16 || base == 0) && digits == b"0",
                        _ => char::from(byte).is_digit(if hexadecimal { 16 } else if base == 8 { 8 } else { 10 }),
                    }
                });
                let (value, negative, _, used) = whole(&text, base);
                if used == 0 {
                    return stored;
                }
                Found::Whole(if negative { value.wrapping_neg() } else { value }, if kind == b'p' { size_of::<usize>() } else { bytes })
            }
            b'e' | b'E' | b'f' | b'F' | b'g' | b'G' | b'a' | b'A' => {
                let text = gather(width, &mut |text, byte| match byte {
                    b'0'..=b'9' => true,
                    b'-' | b'+' => matches!(text.last(), None | Some(b'e' | b'E')),
                    b'.' => !text.iter().any(|b| matches!(b, b'.' | b'e' | b'E')),
                    b'e' | b'E' => text.iter().any(u8::is_ascii_digit) && !text.iter().any(|b| matches!(b, b'e' | b'E')),
                    _ => false,
                });
                let (value, used) = point(&text);
                if used == 0 {
                    return stored;
                }
                if double { Found::Point(value) } else { Found::Short(value as f32) }
            }
            b'c' | b'C' => {
                let most = if width == usize::MAX { 1 } else { width };
                text.extend(gather(most, &mut |_, _| true));
                if text.len() < most {
                    return stored;
                }
                Found::Text { bytes: text, wide: wide.unwrap_or(wide_format != (kind == b'C')), ended: false }
            }
            b's' | b'S' => {
                text.extend(gather(width, &mut |_, byte| !space(byte)));
                Found::Text { bytes: text, wide: wide.unwrap_or(wide_format != (kind == b'S')), ended: true }
            }
            b'[' => {
                // A `]` that comes first belongs to the set.
                let first = usize::from(rest.first() == Some(&b'^'));
                let first = first + usize::from(rest.get(first) == Some(&b']'));
                let Some(length) = rest.iter().skip(first).position(|&b| b == b']').map(|n| n + first) else { return stored };
                let set = &rest[..length];
                rest = &rest[length + 1..];
                text.extend(gather(width, &mut |_, byte| holds(set, byte)));
                if text.is_empty() {
                    return stored;
                }
                Found::Text { bytes: text, wide: wide.unwrap_or(wide_format), ended: true }
            }
            _ => return stored,
        };
        if keep {
            if !store(found) {
                return stored;
            }
            stored += 1;
        }
    }
    if stored == 0 && early && !format.is_empty() && input.peek().is_none() && rest_needs(format) { -1 } else { stored }
}

/// Whether a format asks for anything but blanks and `%n`.
fn rest_needs(format: &[u8]) -> bool {
    let text = String::from_utf8_lossy(format).replace("%n", "");
    !text.trim().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(text: &str, format: &str) -> (i32, Vec<Found>) {
        let mut found = Vec::new();
        let mut input = text.as_bytes();
        let count = scan(&mut input, format.as_bytes(), false, 4, &mut |f| {
            found.push(f);
            true
        });
        (count, found)
    }
    fn text(text: &str) -> Found {
        Found::Text { bytes: text.into(), wide: false, ended: true }
    }

    #[test]
    fn numbers_words_and_sets() {
        use Found::*;
        assert_eq!(all(" 12 -7 ff", "%d%d %x"), (3, vec![Whole(12, 4), Whole((-7i64) as u64, 4), Whole(255, 4)]));
        assert_eq!(all("0x1f 017 9", "%i %i %lld"), (3, vec![Whole(31, 4), Whole(15, 4), Whole(9, 8)]));
        assert_eq!(all("3.5e2x", "%lf%c"), (2, vec![Point(350.0), Text { bytes: b"x".to_vec(), wide: false, ended: false }]));
        assert_eq!(all("1.25", "%f"), (1, vec![Short(1.25)]));
        assert_eq!(all("key = value", "%[a-z] = %s"), (2, vec![text("key"), text("value")]));
        assert_eq!(all("a]b", "%[]a]%n"), (1, vec![text("a]"), Whole(2, 4)]));
        assert_eq!(all("one two", "%*s %3s"), (1, vec![text("two")]));
        assert_eq!(all("12345", "%2d%3d"), (2, vec![Whole(12, 4), Whole(345, 4)]));
        assert_eq!(all("50%", "%d%%"), (1, vec![Whole(50, 4)]));
    }

    #[test]
    fn it_stops_where_the_text_does_not_fit() {
        assert_eq!(all("", "%d").0, -1);
        assert_eq!(all("  ", "%s").0, -1);
        assert_eq!(all("abc", "%d").0, 0);
        assert_eq!(all("1,x", "%d,%d").0, 1);
        assert_eq!(all("1;2", "%d,%d").0, 1);
        assert_eq!(all("7", "%d %d").0, 1);
        assert_eq!(all("x", "%[").0, 0);
    }

    #[test]
    fn whole_numbers_as_strtol_takes_them() {
        for (text, base, want) in [
            ("42abc", 10, (42, false, false, 2)), (" -0x10", 0, (16, true, false, 6)), ("0x", 16, (0, false, false, 1)), ("", 10, (0, false, false, 0)),
            ("zz", 36, (35 * 36 + 35, false, false, 2)), ("-", 10, (0, false, false, 0)), ("08", 0, (0, false, false, 1)),
        ] {
            assert_eq!(whole(text.as_bytes(), base), want, "{text}");
        }
        assert!(whole(b"99999999999999999999", 10).2);
    }

    #[test]
    fn numbers_with_a_point_as_strtod_takes_them() {
        for (text, want) in [("1.5e3z", (1500.0, 5)), (".5", (0.5, 2)), ("-2.", (-2.0, 3)), ("1e", (1.0, 1)), ("e5", (0.0, 0)), (" +7", (7.0, 3)), ("-inf", (f64::NEG_INFINITY, 4)), ("1e999", (f64::INFINITY, 5))] {
            assert_eq!(point(text.as_bytes()), want, "{text}");
        }
        assert!(point(b"nan").0.is_nan());
    }
}
