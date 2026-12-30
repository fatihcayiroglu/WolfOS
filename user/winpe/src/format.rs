//! `printf` and its many sisters, as Microsoft's C library writes, and as those
//! of Unix do (ADR-0544).

use alloc::{format, string::String, vec::Vec};

/// Where the arguments come from.
pub trait Arguments {
    /// The next word.
    fn next(&mut self) -> u64;
    /// The next eight bytes, which are two words where a word has four. A
    /// floating point number is its bits.
    fn long(&mut self) -> u64 {
        self.next()
    }
    /// The next floating point number; `long` if it is a `long double`.
    fn real(&mut self, _long: bool) -> f64 {
        f64::from_bits(self.long())
    }
    /// The text at an address, up to its zero or `most` characters: as UTF-8.
    fn text(&mut self, at: u64, wide: bool, most: Option<usize>) -> Vec<u8>;
}

/// The bytes of an address, in the programs this is made for.
const WORD: usize = size_of::<usize>();

#[derive(Clone, Copy, Debug, Default)]
pub struct Style {
    /// The format is wide, and so is `%s`.
    pub wide: bool,
    /// As before 2015: three digits for an exponent, and `1.#INF`.
    pub old: bool,
    /// As on Unix: `long` has eight bytes, and an address begins with 0x.
    pub unix: bool,
}

#[derive(Clone, Copy, Default)]
struct Flags {
    left: bool,
    plus: bool,
    space: bool,
    other: bool,
    zero: bool,
}

/// What a number begins with, and its digits, filled to `width`.
fn number(out: &mut Vec<u8>, flags: Flags, width: usize, sign: &str, digits: &str, zeros: bool) {
    let fill = width.saturating_sub(sign.len() + digits.len());
    let pad = |out: &mut Vec<u8>, byte| out.resize(out.len() + fill, byte);
    if !flags.left && !zeros {
        pad(out, b' ');
    }
    out.extend(sign.as_bytes());
    if !flags.left && zeros {
        pad(out, b'0');
    }
    out.extend(digits.as_bytes());
    if flags.left {
        pad(out, b' ');
    }
}

/// `1.5e5` as C writes it.
fn exponent(text: &str, style: Style, large: bool) -> String {
    let (digits, power) = text.split_once('e').unwrap_or((text, "0"));
    let power: i32 = power.parse().unwrap_or(0);
    let digits_of_power = if style.old { 3 } else { 2 };
    let letter = if large { 'E' } else { 'e' };
    format!("{digits}{letter}{}{:0digits_of_power$}", if power < 0 { '-' } else { '+' }, power.unsigned_abs())
}

/// The digits of a number that is not negative, as `kind` (small) says.
fn digits(value: f64, kind: u8, precision: Option<usize>, other: bool, style: Style, large: bool) -> String {
    let places = precision.unwrap_or(6);
    let point = |text: String| if other && !text.contains('.') { text + "." } else { text };
    match kind {
        b'f' => point(format!("{value:.places$}")),
        b'e' => {
            let text = format!("{value:.places$e}");
            let (digits, power) = text.split_once('e').unwrap_or((&text, "0"));
            exponent(&format!("{}e{power}", point(String::from(digits))), style, large)
        }
        b'g' => {
            let places = places.max(1);
            let text = format!("{value:.0$e}", places - 1);
            let (digits, power) = text.split_once('e').unwrap_or((&text, "0"));
            let power: i32 = power.parse().unwrap_or(0);
            let trim = |text: &str| match text.contains('.') && !other {
                true => String::from(text.trim_end_matches('0').trim_end_matches('.')),
                false => String::from(text),
            };
            if (-4..places as i32).contains(&power) {
                let after = (places as i32 - 1 - power) as usize;
                point(trim(&format!("{value:.after$}")))
            } else {
                exponent(&format!("{}e{power}", point(trim(digits))), style, large)
            }
        }
        _ => hexadecimal(value, precision, other),
    }
}

/// `%a`, without its `0x`.
fn hexadecimal(value: f64, precision: Option<usize>, other: bool) -> String {
    let bits = value.to_bits();
    let (mut mantissa, mut power) = (bits & ((1 << 52) - 1), (bits >> 52 & 0x7ff) as i32 - 1023);
    if power == -1023 {
        power = if mantissa == 0 { 0 } else { -1022 };
    } else {
        mantissa |= 1 << 52;
    }
    let shown = precision.unwrap_or(13);
    if shown < 13 {
        let cut = (13 - shown) * 4;
        let (half, rest) = (1u64 << (cut - 1), mantissa & ((1 << cut) - 1));
        mantissa >>= cut;
        if rest > half || rest == half && mantissa & 1 != 0 {
            mantissa += 1;
        }
        mantissa <<= cut;
    }
    let mut after = format!("{:013x}", mantissa & ((1 << 52) - 1));
    after.truncate(shown);
    after.extend(core::iter::repeat_n('0', shown - after.len()));
    let dot = if shown != 0 || other { "." } else { "" };
    format!("{}{dot}{after}p{power:+}", mantissa >> 52)
}

fn integer(value: u64, base: u8, large: bool) -> String {
    match (base, large) {
        (8, _) => format!("{value:o}"),
        (16, false) => format!("{value:x}"),
        (16, true) => format!("{value:X}"),
        _ => format!("{value}"),
    }
}

/// Write `text` with its arguments. None for a format this can't do, such as
/// `%n`, which writes into the program and Windows refuses too.
pub fn format(text: &[u8], style: Style, arguments: &mut dyn Arguments) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.iter().position(|&b| b == b'%') {
        out.extend(&rest[..at]);
        rest = &rest[at + 1..];
        let mut flags = Flags::default();
        while let Some((&flag, after)) = rest.split_first() {
            match flag {
                b'-' => flags.left = true,
                b'+' => flags.plus = true,
                b' ' => flags.space = true,
                b'#' => flags.other = true,
                b'0' => flags.zero = true,
                _ => break,
            }
            rest = after;
        }
        let count = |rest: &mut &[u8], arguments: &mut dyn Arguments| {
            if let Some(after) = rest.strip_prefix(b"*") {
                *rest = after;
                return Some(i64::from(arguments.next() as i32));
            }
            let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
            let value = core::str::from_utf8(&rest[..digits]).ok()?.parse().ok();
            *rest = &rest[digits..];
            value
        };
        let width = count(&mut rest, arguments).unwrap_or(0);
        flags.left |= width < 0;
        // More than anybody means.
        let width = usize::try_from(width.unsigned_abs()).ok().filter(|&w| w < 1 << 20)?;
        let mut precision = None;
        if let Some(after) = rest.strip_prefix(b".") {
            rest = after;
            // A negative one is none.
            precision = usize::try_from(count(&mut rest, arguments).unwrap_or(0)).ok();
            if precision.is_some_and(|p| p >= 1 << 20) {
                return None;
            }
        }
        // How many bytes an integer has; what kind of text.
        let (mut bytes, mut wide, mut long) = (4, None, false);
        loop {
            let (skip, size, is) = match rest {
                [b'I', b'6', b'4', ..] => (3, 8, None),
                [b'I', b'3', b'2', ..] => (3, 4, None),
                [b'I', b'd' | b'i' | b'u' | b'x' | b'X' | b'o', ..] => (1, WORD, None),
                [b'h', b'h', ..] => (2, 1, Some(false)),
                [b'h', ..] => (1, 2, Some(false)),
                [b'l', b'l', ..] => (2, 8, Some(true)),
                [b'l', ..] => (1, if style.unix { 8 } else { 4 }, Some(true)),
                [b'w', ..] => (1, 4, Some(true)),
                [b'z' | b't', ..] => (1, WORD, None),
                [b'j' | b'L', ..] => (1, 8, None),
                _ => break,
            };
            (bytes, wide, long) = (size, is.or(wide), rest[0] == b'L');
            rest = &rest[skip..];
        }
        let (&kind, after) = rest.split_first()?;
        rest = after;
        match kind {
            b'%' => out.push(b'%'),
            b'd' | b'i' => {
                let value = if bytes == 8 { arguments.long() } else { arguments.next() } as i64;
                let value = match bytes {
                    1 => i64::from(value as i8),
                    2 => i64::from(value as i16),
                    4 => i64::from(value as i32),
                    _ => value,
                };
                let sign = if value < 0 { "-" } else if flags.plus { "+" } else if flags.space { " " } else { "" };
                whole(&mut out, flags, width, precision, sign, integer(value.unsigned_abs(), 10, false));
            }
            b'u' | b'x' | b'X' | b'o' => {
                let value = if bytes == 8 { arguments.long() } else { arguments.next() & ((1 << (bytes * 8)) - 1) };
                let (base, large) = match kind {
                    b'u' => (10, false),
                    b'o' => (8, false),
                    _ => (16, kind == b'X'),
                };
                let sign = match (flags.other && value != 0, kind) {
                    (true, b'x') => "0x",
                    (true, b'X') => "0X",
                    (true, b'o') => "0",
                    _ => "",
                };
                whole(&mut out, flags, width, precision, sign, integer(value, base, large));
            }
            b'p' if style.unix => number(&mut out, flags, width, "", &format!("{:#x}", arguments.next()), false),
            b'p' => number(&mut out, flags, width, "", &format!("{:01$X}", arguments.next(), 2 * WORD), false),
            b'c' | b'C' => {
                let value = arguments.next();
                let wide = wide.unwrap_or(style.wide != (kind == b'C'));
                let mut place = [0; 4];
                let text: &[u8] = if wide {
                    char::from_u32(u32::from(value as u16)).unwrap_or('\u{fffd}').encode_utf8(&mut place).as_bytes()
                } else {
                    place[0] = value as u8;
                    &place[..1]
                };
                padded(&mut out, flags, width, text, 1);
            }
            b's' | b'S' => {
                let at = arguments.next();
                let wide = wide.unwrap_or(style.wide != (kind == b'S'));
                let text = if at == 0 { b"(null)"[..precision.unwrap_or(6).min(6)].to_vec() } else { arguments.text(at, wide, precision) };
                let characters = if wide || style.wide { String::from_utf8_lossy(&text).encode_utf16().count() } else { text.len() };
                padded(&mut out, flags, width, &text, characters);
            }
            b'e' | b'E' | b'f' | b'F' | b'g' | b'G' | b'a' | b'A' => {
                let value = arguments.real(long);
                let large = kind.is_ascii_uppercase();
                let sign = if value.is_sign_negative() { "-" } else if flags.plus { "+" } else if flags.space { " " } else { "" };
                if !value.is_finite() {
                    let sign = if style.unix && value.is_nan() { "" } else { sign };
                    let word = match (style.old, value.is_nan(), large) {
                        (true, true, _) => "1.#QNAN",
                        (true, false, _) => "1.#INF",
                        (_, true, false) => "nan",
                        (_, true, true) => "NAN",
                        (_, false, false) => "inf",
                        (_, false, true) => "INF",
                    };
                    number(&mut out, flags, width, sign, word, false);
                    continue;
                }
                let small = kind.to_ascii_lowercase();
                let mut text = digits(value.abs(), small, precision, flags.other, style, large);
                let mut sign = String::from(sign);
                if small == b'a' {
                    if style.unix && precision.is_none()
                        && let Some((shown, power)) = text.split_once('p')
                        && shown.contains('.')
                    {
                        text = format!("{}p{power}", shown.trim_end_matches('0').trim_end_matches('.'));
                    }
                    sign += if large { "0X" } else { "0x" };
                    if large {
                        text.make_ascii_uppercase();
                    }
                }
                number(&mut out, flags, width, &sign, &text, flags.zero);
            }
            _ => return None,
        }
    }
    out.extend(rest);
    Some(out)
}

/// An integer: its precision is the fewest digits, and none are written for 0
/// with a precision of 0.
fn whole(out: &mut Vec<u8>, flags: Flags, width: usize, precision: Option<usize>, sign: &str, mut digits: String) {
    if let Some(least) = precision {
        if least == 0 && digits == "0" {
            digits.clear();
        }
        let more = least.saturating_sub(digits.len());
        digits.insert_str(0, &"0".repeat(more));
    }
    number(out, flags, width, sign, &digits, flags.zero && precision.is_none());
}

fn padded(out: &mut Vec<u8>, flags: Flags, width: usize, text: &[u8], characters: usize) {
    let fill = width.saturating_sub(characters);
    if !flags.left {
        out.resize(out.len() + fill, if flags.zero { b'0' } else { b' ' });
    }
    out.extend(text);
    if flags.left {
        out.resize(out.len() + fill, b' ');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::collections::VecDeque;

    pub enum A {
        W(u64),
        F(f64),
        T(&'static str),
    }
    use A::{F, T, W};
    struct List(VecDeque<A>, Vec<&'static str>);
    impl Arguments for List {
        fn next(&mut self) -> u64 {
            match self.0.pop_front().expect("an argument") {
                W(word) => word,
                F(value) => value.to_bits(),
                T(text) => {
                    self.1.push(text);
                    self.1.len() as u64
                }
            }
        }
        fn text(&mut self, at: u64, _wide: bool, most: Option<usize>) -> Vec<u8> {
            self.1[at as usize - 1].chars().take(most.unwrap_or(usize::MAX)).collect::<String>().into_bytes()
        }
    }
    fn said(text: &str, old: bool, arguments: Vec<A>) -> String {
        let mut list = List(arguments.into(), Vec::new());
        let out = format(text.as_bytes(), Style { old, ..Style::default() }, &mut list).expect("a format");
        assert!(list.0.is_empty(), "{text}");
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn integers_as_c_writes_them() {
        for (text, value, want) in [
            ("%d", -5i64 as u64, "-5"), ("[%5d]", 42, "[   42]"), ("[%-5d]", 42, "[42   ]"), ("%05d", -42i64 as u64, "-0042"),
            ("%+d", 7, "+7"), ("% d", 7, " 7"), ("%.4d", 7, "0007"), ("[%8.4d]", 7, "[    0007]"), ("[%08.4d]", 7, "[    0007]"),
            ("[%.0d]", 0, "[]"), ("%u", u64::MAX, "4294967295"), ("%llu", u64::MAX, "18446744073709551615"),
            ("%I64d", i64::MIN as u64, "-9223372036854775808"), ("%hhd", 0x1ff, "-1"), ("%hu", 0x1_0001, "1"), ("%#x", 255, "0xff"),
            ("%#X", 255, "0XFF"), ("%#x", 0, "0"), ("%#o", 8, "010"), ("%08X", 0xbeef, "0000BEEF"), ("%#06x", 1, "0x0001"),
            ("%zu", 1 << 40, "1099511627776"), ("%ld", 0xffff_ffff, "-1"), ("%p", 0xabc, "0000000000000ABC"), ("%c", 65, "A"),
            ("[%3c]", 65, "[  A]"), ("%i%%", 9, "9%"),
        ] {
            assert_eq!(said(text, false, vec![W(value)]), want, "{text}");
        }
    }

    #[test]
    fn numbers_with_a_point() {
        for (text, value, want, old) in [
            ("%f", 1.5, "1.500000", "1.500000"), ("%.0f", 2.5, "2", "2"), ("%#.0f", 2.0, "2.", "2."), ("%.2f", -0.005, "-0.01", "-0.01"),
            ("%e", 12345.678, "1.234568e+04", "1.234568e+004"), ("%.0E", 1e100, "1E+100", "1E+100"), ("%g", 0.0001, "0.0001", "0.0001"),
            ("%g", 0.00001, "1e-05", "1e-005"), ("%g", 1e6, "1e+06", "1e+006"), ("%g", 123456.0, "123456", "123456"),
            ("%.3g", 1234.0, "1.23e+03", "1.23e+003"), ("%#g", 1.0, "1.00000", "1.00000"), ("%g", 0.0, "0", "0"), ("%G", 1e-10, "1E-10", "1E-010"),
            ("%09.2f", -3.14159, "-00003.14", "-00003.14"), ("%+.1f", 0.25, "+0.2", "+0.2"), ("%f", f64::INFINITY, "inf", "1.#INF"),
            ("[%6F]", f64::NEG_INFINITY, "[  -INF]", "[-1.#INF]"), ("%a", 1.0, "0x1.0000000000000p+0", "0x1.0000000000000p+0"),
            ("%.2a", 1.999, "0x2.00p+0", "0x2.00p+0"), ("%.1a", 0.5, "0x1.0p-1", "0x1.0p-1"), ("%.17g", 0.1, "0.10000000000000001", "0.10000000000000001"),
        ] {
            assert_eq!(said(text, false, vec![F(value)]), want, "{text} {value}");
            assert_eq!(said(text, true, vec![F(value)]), old, "{text} {value}, old");
        }
    }

    #[test]
    fn as_unix_writes_them() {
        for (text, value, want) in [
            ("%ld", W(-5i64 as u64), "-5"), ("%lu", W(1 << 40), "1099511627776"), ("%d", W(1 << 40 | 7), "7"), ("[%6p]", W(0xabc), "[ 0xabc]"),
            ("%p", W(0), "0x0"), ("%a", F(1.0), "0x1p+0"), ("%a", F(-1.5), "-0x1.8p+0"), ("%.2a", F(1.0), "0x1.00p+0"), ("%f", F(-f64::NAN), "nan"),
            ("%5.1Lf", F(2.25), "  2.2"),
        ] {
            let mut list = List([value].into(), Vec::new());
            let out = format(text.as_bytes(), Style { unix: true, ..Style::default() }, &mut list).expect("a format");
            assert_eq!(String::from_utf8(out).unwrap(), want, "{text}");
        }
    }

    #[test]
    fn text_and_stars() {
        assert_eq!(said("[%s|%5s|%-5s|%.2s]", false, vec![T("a"), T("bc"), T("de"), T("fgh")]), "[a|   bc|de   |fg]");
        assert_eq!(said("%*d|%-*d|%.*f", false, vec![W(4), W(1), W(3), W(2), W(1), F(0.25)]), "   1|2  |0.2");
        assert_eq!(said("%*d|", false, vec![W(-3i32 as u32 as u64), W(1)]), "1  |");
        assert_eq!(said("%s", false, vec![W(0)]), "(null)");
        assert_eq!(said("no arguments", false, vec![]), "no arguments");
    }

    #[test]
    fn a_format_that_is_none_is_refused() {
        for text in ["%", "%n", "%5", "%y", "%99999999d", "%.99999999f", "%l"] {
            let mut list = List(vec![W(1), W(2)].into(), Vec::new());
            assert_eq!(format(text.as_bytes(), Style::default(), &mut list), None, "{text}");
        }
    }
}
