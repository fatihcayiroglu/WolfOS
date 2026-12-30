//! What JavaScript calls a string: units of 16 bits, which need not be whole
//! characters; and how numbers are written and read.
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Text(Rc<[u16]>);

impl Text {
    pub fn units(&self) -> &[u16] {
        &self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn string(&self) -> String {
        String::from_utf16_lossy(&self.0)
    }

    /// How many hold on to it.
    pub fn holders(&self) -> usize {
        Rc::strong_count(&self.0)
    }

    pub fn is(&self, other: &str) -> bool {
        self.0.iter().copied().eq(other.encode_utf16())
    }

    pub fn join(&self, other: &Self) -> Self {
        if self.is_empty() {
            return other.clone();
        }
        if other.is_empty() {
            return self.clone();
        }
        let mut all = Vec::with_capacity(self.len() + other.len());
        all.extend_from_slice(self.units());
        all.extend_from_slice(other.units());
        Self(all.into())
    }

    /// The place of `wanted` at or after `from`.
    pub fn find(&self, wanted: &[u16], from: usize) -> Option<usize> {
        find(&self.0, wanted, from)
    }

    /// The number it is, as `Number(text)` says.
    pub fn number(&self) -> f64 {
        let text = self.string();
        let text = text.trim_matches(is_blank);
        if text.is_empty() {
            return 0.0;
        }
        let bytes = text.as_bytes();
        if bytes.len() > 2 && bytes[0] == b'0' {
            let base = match bytes[1] | 0x20 {
                b'x' => 16,
                b'o' => 8,
                b'b' => 2,
                _ => 0,
            };
            if base != 0 {
                return digits(&text[2..], base).filter(|(_, read)| *read == text.len() - 2).map_or(f64::NAN, |(value, _)| value);
            }
        }
        decimal(text).filter(|(_, read)| *read == text.len()).map_or(f64::NAN, |(value, _)| value)
    }
}

pub fn find(all: &[u16], wanted: &[u16], from: usize) -> Option<usize> {
    if wanted.is_empty() {
        return (from <= all.len()).then_some(from);
    }
    let last = all.len().checked_sub(wanted.len())?;
    (from..=last).find(|&at| all[at] == wanted[0] && all[at..at + wanted.len()] == *wanted)
}

impl From<&str> for Text {
    fn from(text: &str) -> Self {
        Self(text.encode_utf16().collect::<Vec<_>>().into())
    }
}

impl From<String> for Text {
    fn from(text: String) -> Self {
        Self::from(&*text)
    }
}

impl From<&[u16]> for Text {
    fn from(units: &[u16]) -> Self {
        Self(units.into())
    }
}

impl From<Vec<u16>> for Text {
    fn from(units: Vec<u16>) -> Self {
        Self(units.into())
    }
}

impl core::fmt::Debug for Text {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{:?}", self.string())
    }
}

/// What JavaScript takes for a blank or the end of a line.
pub fn is_blank(c: char) -> bool {
    c.is_whitespace() && c != '\u{85}' || c == '\u{feff}'
}

pub fn is_blank_unit(unit: u16) -> bool {
    char::from_u32(unit.into()).is_some_and(is_blank)
}

/// Whole digits of a base at the start of `text`, and how many there are.
pub fn digits(text: &str, base: u32) -> Option<(f64, usize)> {
    let (mut value, mut read) = (0.0f64, 0);
    for c in text.chars() {
        let Some(digit) = c.to_digit(base) else { break };
        value = value * f64::from(base) + f64::from(digit);
        read += 1;
    }
    // Over 53 bits that would round more than once.
    if base == 10 && read > 15 {
        value = text[..read].parse().ok()?;
    }
    (read > 0).then_some((value, read))
}

/// A decimal number at the start of `text`, and how long it is.
pub fn decimal(text: &str) -> Option<(f64, usize)> {
    let bytes = text.as_bytes();
    let mut at = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    if text[at..].starts_with("Infinity") {
        return Some((if bytes[0] == b'-' { f64::NEG_INFINITY } else { f64::INFINITY }, at + 8));
    }
    let run = |mut at: usize| {
        let from = at;
        while bytes.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        (at, at - from)
    };
    let (after, whole) = run(at);
    at = after;
    let mut part = 0;
    if bytes.get(at) == Some(&b'.') {
        let (after, count) = run(at + 1);
        part = count;
        if whole + part > 0 {
            at = after;
        }
    }
    if whole + part == 0 {
        return None;
    }
    if matches!(bytes.get(at), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(at + 1), Some(b'+' | b'-')));
        let (after, count) = run(at + 1 + sign);
        if count > 0 {
            at = after;
        }
    }
    Some((text[..at].parse().ok()?, at))
}

/// The shortest digits that mean `value`, and how many are before the point.
fn shortest(value: f64) -> (String, i32) {
    let text = format!("{value:e}");
    let (digits, power) = text.split_once('e').unwrap_or((&text, "0"));
    (digits.chars().filter(|c| *c != '.').collect(), power.parse::<i32>().unwrap_or(0) + 1)
}

/// A number as JavaScript writes it.
pub fn written(value: f64) -> String {
    if value.is_nan() {
        return "NaN".into();
    }
    if value == 0.0 {
        return "0".into();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    if value == libm::trunc(value) && value.abs() < 1e15 {
        return format!("{}", value as i64);
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let (digits, point) = shortest(value.abs());
    let count = digits.len() as i32;
    if count <= point && point <= 21 {
        format!("{sign}{digits}{}", "0".repeat((point - count) as usize))
    } else if 0 < point && point <= 21 {
        format!("{sign}{}.{}", &digits[..point as usize], &digits[point as usize..])
    } else if -6 < point && point <= 0 {
        format!("{sign}0.{}{digits}", "0".repeat(-point as usize))
    } else {
        power(sign, &digits, point - 1)
    }
}

fn power(sign: &str, digits: &str, power: i32) -> String {
    let (first, rest) = digits.split_at(1);
    let point = if rest.is_empty() { "" } else { "." };
    format!("{sign}{first}{point}{rest}e{}{}", if power < 0 { '-' } else { '+' }, power.abs())
}

/// `value`, which is not negative, times ten to `places`, to the nearest whole
/// number, halves up; as digits.
fn rounded(value: f64, places: usize) -> String {
    // All of a double's digits are 1074 behind the point at most.
    let exact = format!("{value:.1100}");
    let (whole, part) = exact.split_once('.').unwrap_or((&exact, ""));
    let mut digits: Vec<u8> = whole.bytes().chain(part.bytes().take(places)).collect();
    if part.as_bytes().get(places).is_some_and(|next| *next >= b'5') {
        let mut at = digits.len();
        loop {
            if at == 0 {
                digits.insert(0, b'1');
                break;
            }
            at -= 1;
            if digits[at] < b'9' {
                digits[at] += 1;
                break;
            }
            digits[at] = b'0';
        }
    }
    String::from_utf8(digits).unwrap_or_default()
}

/// `toFixed`, for up to 100 places.
pub fn fixed(value: f64, places: usize) -> String {
    if !value.is_finite() || value.abs() >= 1e21 {
        return written(value);
    }
    let digits = rounded(value.abs(), places);
    let sign = if value < 0.0 { "-" } else { "" };
    let (whole, part) = digits.split_at(digits.len() - places);
    if places == 0 { format!("{sign}{whole}") } else { format!("{sign}{whole}.{part}") }
}

/// `value` to `count` digits: these, and how many are before the point.
fn significant(value: f64, count: usize) -> (String, i32) {
    if value == 0.0 {
        return ("0".repeat(count), 1);
    }
    let exact = format!("{value:.1100}");
    let (whole, part) = exact.split_once('.').unwrap_or((&exact, ""));
    let point = if whole == "0" { -(part.bytes().take_while(|digit| *digit == b'0').count() as i32) } else { whole.len() as i32 };
    let mut digits: Vec<u8> = whole.bytes().chain(part.bytes()).skip_while(|digit| *digit == b'0').collect();
    let up = digits.get(count).is_some_and(|next| *next >= b'5');
    digits.resize(count, b'0');
    if up {
        for at in (0..count).rev() {
            if digits[at] < b'9' {
                digits[at] += 1;
                return (String::from_utf8(digits).unwrap_or_default(), point);
            }
            digits[at] = b'0';
        }
        digits[0] = b'1';
        return (String::from_utf8(digits).unwrap_or_default(), point + 1);
    }
    (String::from_utf8(digits).unwrap_or_default(), point)
}

/// `toPrecision`, for 1 to 100 digits.
pub fn precise(value: f64, count: usize) -> String {
    if !value.is_finite() {
        return written(value);
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let (digits, point) = significant(value.abs(), count);
    if point < -5 || point > count as i32 {
        power(sign, &digits, point - 1)
    } else if point == count as i32 {
        format!("{sign}{digits}")
    } else if point > 0 {
        format!("{sign}{}.{}", &digits[..point as usize], &digits[point as usize..])
    } else {
        format!("{sign}0.{}{digits}", "0".repeat(-point as usize))
    }
}

/// `toExponential`, with this many digits behind the point.
pub fn exponential(value: f64, places: Option<usize>) -> String {
    if !value.is_finite() {
        return written(value);
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let (digits, point) = match places {
        Some(places) => significant(value.abs(), places + 1),
        None if value == 0.0 => ("0".into(), 1),
        None => shortest(value.abs()),
    };
    power(sign, &digits, point - 1)
}

/// A number to another base, 2 to 36.
pub fn based(value: f64, base: u32) -> String {
    if base == 10 || !value.is_finite() {
        return written(value);
    }
    let digit = |digit: u32| char::from_digit(digit, base).unwrap_or('0');
    let (mut whole, mut part) = (libm::trunc(value.abs()), value.abs() - libm::trunc(value.abs()));
    let mut out: Vec<char> = Vec::new();
    let step = f64::from(base);
    while whole >= 1.0 {
        out.push(digit(libm::fmod(whole, step) as u32));
        whole = libm::trunc(whole / step);
    }
    if out.is_empty() {
        out.push('0');
    }
    if value < 0.0 {
        out.push('-');
    }
    out.reverse();
    if part > 0.0 {
        out.push('.');
        for _ in 0..52 {
            part *= step;
            out.push(digit(part as u32));
            part -= libm::trunc(part);
            if part == 0.0 {
                break;
            }
        }
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_as_javascript_does() {
        for (value, text) in [(0.0, "0"), (-0.0, "0"), (1.0, "1"), (-1.5, "-1.5"), (0.1, "0.1"), (1e21, "1e+21"), (1e20, "100000000000000000000"), (123456789012345680000.0, "123456789012345680000"),
            (1e-6, "0.000001"), (1e-7, "1e-7"), (1.5e-9, "1.5e-9"), (0.1 + 0.2, "0.30000000000000004"), (f64::MAX, "1.7976931348623157e+308"), (5e-324, "5e-324"), (f64::NAN, "NaN"),
            (f64::NEG_INFINITY, "-Infinity"), (4294967296.5, "4294967296.5")] {
            assert_eq!(written(value), text);
        }
    }

    #[test]
    fn numbers_are_read() {
        for (text, value) in [("", 0.0), ("  12 ", 12.0), ("0x1F", 31.0), ("0b101", 5.0), ("0o17", 15.0), ("1e3", 1000.0), (".5", 0.5), ("5.", 5.0), ("-Infinity", f64::NEG_INFINITY), ("+3", 3.0)] {
            assert_eq!(Text::from(text).number(), value, "{text}");
        }
        for text in ["1a", "0x", "e5", ".", "1 2", "infinity", "inf", "nan", "--1", "-0x1"] {
            assert!(Text::from(text).number().is_nan(), "{text}");
        }
    }

    #[test]
    fn numbers_with_so_many_places() {
        assert_eq!(fixed(2.5, 0), "3");
        assert_eq!(fixed(1.005, 2), "1.00");
        assert_eq!(fixed(-1.45, 1), "-1.4");
        assert_eq!(fixed(-0.0001, 2), "-0.00");
        assert_eq!(fixed(999.995, 1), "1000.0");
        assert_eq!(fixed(0.5, 3), "0.500");
        assert_eq!(precise(123.456, 4), "123.5");
        assert_eq!(precise(0.000123, 2), "0.00012");
        assert_eq!(precise(123456.0, 2), "1.2e+5");
        assert_eq!(precise(9.99, 2), "10");
        assert_eq!(exponential(12345.0, Some(2)), "1.23e+4");
        assert_eq!(exponential(0.5, None), "5e-1");
        assert_eq!(based(255.0, 16), "ff");
        assert_eq!(based(-0.5, 2), "-0.1");
        assert_eq!(based(35.0, 36), "z");
    }
}
