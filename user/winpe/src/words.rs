//! Texts as people read them: names in the order of the numbers in them,
//! numbers in groups of three, and what kind of value a text is (ADR-0576).

use alloc::{format, string::String, vec::Vec};
use core::cmp::Ordering;

/// `StrCmpLogicalW`: "page 9" is before "page 10", capitals mean nothing.
pub fn logical(a: &str, b: &str) -> Ordering {
    let small = |text: &str| -> Vec<char> { text.chars().flat_map(char::to_lowercase).collect() };
    let (a, b) = (small(a), small(b));
    let (mut a, mut b) = (&a[..], &b[..]);
    loop {
        match (a.first(), b.first()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let number = |text: &[char]| {
                    let nothing = text.iter().take_while(|c| **c == '0').count();
                    let long = text[nothing..].iter().take_while(|c| c.is_ascii_digit()).count();
                    (nothing, nothing + long)
                };
                let (x, y) = (number(a), number(b));
                let (left, right) = (&a[x.0..x.1], &b[y.0..y.1]);
                // Of the same value the one with more zeros is first.
                let order = left.len().cmp(&right.len()).then_with(|| left.cmp(right)).then(y.0.cmp(&x.0));
                if order != Ordering::Equal {
                    return order;
                }
                (a, b) = (&a[x.1..], &b[y.1..]);
            }
            (Some(x), Some(y)) if x != y => return x.cmp(y),
            _ => (a, b) = (&a[1..], &b[1..]),
        }
    }
}

/// How `GetNumberFormat` writes: digits after the point, digits in a group, the
/// marks between, and how what is below zero looks (0 `(1)`, 1 `-1`, 2 `- 1`,
/// 3 `1-`, 4 `1 -`).
pub struct Style<'a> {
    pub digits: usize,
    pub leading: bool,
    pub group: usize,
    pub point: &'a str,
    pub between: &'a str,
    pub negative: u32,
}
/// A number written as `-1234.5`; none if it is no such.
pub fn grouped(text: &str, style: &Style<'_>) -> Option<String> {
    let (negative, text) = text.strip_prefix('-').map_or((false, text), |rest| (true, rest));
    let (whole, part) = text.split_once('.').unwrap_or((text, ""));
    if whole.is_empty() && part.is_empty() || !whole.bytes().chain(part.bytes()).all(|b| b.is_ascii_digit()) {
        return None;
    }
    // All digits as one number, rounded where they end.
    let mut digits: Vec<u8> = whole.bytes().chain((0..style.digits).map(|n| part.as_bytes().get(n).copied().unwrap_or(b'0'))).collect();
    let mut over = part.as_bytes().get(style.digits).is_some_and(|d| *d >= b'5');
    for digit in digits.iter_mut().rev() {
        if !over {
            break;
        }
        over = *digit == b'9';
        *digit = if over { b'0' } else { *digit + 1 };
    }
    if over {
        digits.insert(0, b'1');
    }
    let zero = digits.iter().all(|d| *d == b'0');
    let split = digits.len() - style.digits;
    let whole: String = digits[..split].iter().map(|d| char::from(*d)).skip_while(|c| *c == '0').collect();
    let mut out = String::new();
    for (n, digit) in whole.chars().enumerate() {
        if n != 0 && style.group != 0 && (whole.len() - n).is_multiple_of(style.group) {
            out += style.between;
        }
        out.push(digit);
    }
    if out.is_empty() && (style.leading || style.digits == 0) {
        out.push('0');
    }
    if style.digits != 0 {
        out += style.point;
        out.extend(digits[split..].iter().map(|d| char::from(*d)));
    }
    Some(match style.negative {
        _ if !negative || zero => out,
        0 => format!("({out})"),
        2 => format!("- {out}"),
        3 => format!("{out}-"),
        4 => format!("{out} -"),
        _ => format!("-{out}"),
    })
}

/// A file's path out of its address on the web; none if it is not of a file.
pub fn path_of_url(url: &str) -> Option<String> {
    let rest = url.get(..5).filter(|kind| kind.eq_ignore_ascii_case("file:")).map(|_| &url[5..])?;
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    // file:///C:/a and file://server/a
    let path = match rest.strip_prefix("//") {
        Some(rest) => match rest.strip_prefix('/') {
            Some(local) => String::from(local),
            None => format!("//{}", rest.strip_prefix("localhost/").unwrap_or(rest)),
        },
        None => String::from(rest),
    };
    let mut out = Vec::new();
    let mut bytes = path.bytes();
    while let Some(byte) = bytes.next() {
        let code = (byte == b'%').then(|| bytes.two()).flatten();
        out.push(code.unwrap_or(if byte == b'/' { b'\\' } else { byte }));
        if code.is_some() {
            bytes.nth(1);
        }
    }
    String::from_utf8(out).ok()
}
/// The next two letters as a number of base 16.
trait Two {
    fn two(&self) -> Option<u8>;
}
impl Two for core::str::Bytes<'_> {
    fn two(&self) -> Option<u8> {
        let mut next = self.clone();
        let digit = |b: Option<u8>| char::from(b?).to_digit(16);
        Some((digit(next.next())? * 16 + digit(next.next())?) as u8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_in_the_order_of_their_numbers() {
        let mut names = ["page 10", "Page 9", "page 010", "page", "pagf", "page 9a", "page 1000000000000000000000"];
        names.sort_by(|a, b| logical(a, b));
        assert_eq!(names, ["page", "Page 9", "page 9a", "page 010", "page 10", "page 1000000000000000000000", "pagf"]);
        assert_eq!(logical("A1b", "a1B"), Ordering::Equal);
    }

    #[test]
    fn numbers_are_in_groups() {
        let english = Style { digits: 2, leading: true, group: 3, point: ".", between: ",", negative: 1 };
        let of = |text: &str| grouped(text, &english);
        assert_eq!(of("1234567.891").as_deref(), Some("1,234,567.89"));
        assert_eq!(of("999.996").as_deref(), Some("1,000.00"));
        assert_eq!(of("-0.5").as_deref(), Some("-0.50"));
        assert_eq!(of("-0.001").as_deref(), Some("0.00"));
        assert_eq!(of("12x"), None);
        assert_eq!(of("-"), None);
        let plain = Style { digits: 0, leading: false, negative: 0, ..english };
        assert_eq!(grouped("-1234", &plain).as_deref(), Some("(1,234)"));
        assert_eq!(grouped("0", &plain).as_deref(), Some("0"));
        assert_eq!(grouped(".25", &Style { digits: 1, ..plain }).as_deref(), Some(".3"));
    }

    #[test]
    fn a_files_address_is_its_path() {
        assert_eq!(path_of_url("file:///C:/a%20b/%C3%A7.txt#top").as_deref(), Some("C:\\a b\\ç.txt"));
        assert_eq!(path_of_url("FILE://server/share/x").as_deref(), Some("\\\\server\\share\\x"));
        assert_eq!(path_of_url("file:///C:/100%").as_deref(), Some("C:\\100%"));
        assert_eq!(path_of_url("http://a/b"), None);
    }
}
