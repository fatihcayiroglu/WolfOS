//! Numbers as people write them: up to 38 digits and a power of ten, `NSDecimal` (ADR-0584).

use alloc::{format, string::String, vec::Vec};
use core::cmp::Ordering;

/// As it is in a program's memory.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Raw {
    /// The power in 8 bits, then 4 with how many parts there are, the sign, and whether it is
    /// as short as it can be.
    about: u32,
    parts: [u16; 8],
}
/// None of these is not a number.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Decimal {
    pub minus: bool,
    pub digits: u128,
    pub power: i32,
}
/// What is done with what there is no room for: 0 to the nearest, 1 down, 2 up, 3 to the
/// nearest and in the middle to an even one.
pub type Round = usize;
/// What a calculation says: 0 nothing, 1 not exact, 2 too small, 3 too big, 4 divided by zero.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Said {
    Fine = 0,
    NotExact = 1,
    TooSmall = 2,
    TooBig = 3,
    ByZero = 4,
}
type Done = (Option<Decimal>, Said);

/// Twice as wide, for what comes in between.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
struct Wide(u128, u128);
impl Wide {
    fn times(a: u128, b: u128) -> Self {
        let half = |n: u128| (n >> 64, n & u128::from(u64::MAX));
        let ((a1, a0), (b1, b0)) = (half(a), half(b));
        let low = a0 * b0;
        let middle = a1 * b0 + (low >> 64);
        let (middle, more) = middle.overflowing_add(a0 * b1);
        Self(a1 * b1 + (middle >> 64) + if more { 1 << 64 } else { 0 }, middle << 64 | low & u128::from(u64::MAX))
    }
    fn plus(self, other: Self) -> Self {
        let (low, more) = self.1.overflowing_add(other.1);
        Self(self.0 + other.0 + u128::from(more), low)
    }
    fn minus(self, other: Self) -> Self {
        let (low, less) = self.1.overflowing_sub(other.1);
        Self(self.0 - other.0 - u128::from(less), low)
    }
    /// A tenth of it, and the digit that is left.
    fn tenth(self) -> (Self, u8) {
        let mut rest = 0;
        let mut out = [0u64; 4];
        for (n, part) in [self.0 >> 64, self.0 & u128::from(u64::MAX), self.1 >> 64, self.1 & u128::from(u64::MAX)].into_iter().enumerate() {
            let all = rest << 64 | part;
            out[n] = (all / 10) as u64;
            rest = all % 10;
        }
        let two = |a: u64, b: u64| u128::from(a) << 64 | u128::from(b);
        (Self(two(out[0], out[1]), two(out[2], out[3])), rest as u8)
    }
}

/// Cut to what fits: `lost` is the digit after it, and `more` whether anything comes after that.
fn is_up(minus: bool, last: u8, lost: u8, more: bool, how: Round) -> bool {
    if lost == 0 && !more {
        return false;
    }
    match how {
        1 => minus,
        2 => !minus,
        3 => lost > 5 || lost == 5 && (more || last % 2 == 1),
        _ => lost >= 5,
    }
}
fn made(minus: bool, mut all: Wide, mut power: i32, mut more: bool, how: Round) -> Done {
    let (mut lost, mut any) = (0, more);
    while all.0 != 0 {
        more |= lost != 0;
        (all, lost) = all.tenth();
        any |= lost != 0;
        power += 1;
    }
    let mut digits = all.1;
    if is_up(minus, (digits % 10) as u8, lost, more, how) {
        digits = digits.checked_add(1).unwrap_or_else(|| {
            power += 1;
            u128::MAX / 10 + 1
        });
    }
    let (new, said) = Decimal { minus, digits, power }.short();
    (new, if said == Said::Fine && any { Said::NotExact } else { said })
}
impl Decimal {
    pub fn whole(value: i128) -> Self {
        Self { minus: value < 0, digits: value.unsigned_abs(), power: 0 }.short().0.unwrap_or_default()
    }
    /// Without zeros at its end, and with a power that there is room for.
    fn short(mut self) -> Done {
        if self.digits == 0 {
            return (Some(Self::default()), Said::Fine);
        }
        while self.digits.is_multiple_of(10) && self.power < 127 {
            self.digits /= 10;
            self.power += 1;
        }
        while self.power > 127 {
            let Some(digits) = self.digits.checked_mul(10) else { return (None, Said::TooBig) };
            (self.digits, self.power) = (digits, self.power - 1);
        }
        if self.power < -128 {
            let mut lost = false;
            while self.power < -128 && self.digits != 0 {
                lost |= !self.digits.is_multiple_of(10);
                (self.digits, self.power) = (self.digits / 10, self.power + 1);
            }
            if self.digits == 0 {
                return (None, Said::TooSmall);
            }
            return (Some(self), if lost { Said::NotExact } else { Said::Fine });
        }
        (Some(self), Said::Fine)
    }
    pub fn negated(self) -> Self {
        Self { minus: !self.minus && self.digits != 0, ..self }
    }
    pub fn plus(self, other: Self, how: Round) -> Done {
        if self.digits == 0 || other.digits == 0 {
            return (Some(if self.digits == 0 { other } else { self }), Said::Fine);
        }
        let (big, small) = if self.power >= other.power { (self, other) } else { (other, self) };
        // The one with the higher power gets as many zeros as there is room for, and what the
        // other has below that is lost.
        let (mut a, mut power) = (Wide(0, big.digits), big.power);
        while power > small.power && a.0 < u128::MAX / 100 {
            let twice = a.plus(a);
            a = twice.plus(twice).plus(twice).plus(twice).plus(twice);
            power -= 1;
        }
        let (mut b, mut below, mut more) = (Wide(0, small.digits), small.power, false);
        while below < power {
            let (next, lost) = b.tenth();
            (b, below, more) = (next, below + 1, more || lost != 0);
        }
        if big.minus == small.minus {
            return made(big.minus, a.plus(b), power, more, how);
        }
        match a.partial_cmp(&b) {
            Some(Ordering::Equal) if !more => (Some(Self::default()), Said::Fine),
            Some(Ordering::Less) => made(small.minus, b.minus(a), power, more, how),
            _ => made(big.minus, if more { a.minus(b).minus(Wide(0, 1)) } else { a.minus(b) }, power, more, how),
        }
    }
    pub fn times(self, other: Self, how: Round) -> Done {
        made(self.minus != other.minus, Wide::times(self.digits, other.digits), self.power + other.power, false, how)
    }
    pub fn by(self, other: Self, how: Round) -> Done {
        if other.digits == 0 {
            return (None, Said::ByZero);
        }
        if self.digits == 0 {
            return (Some(Self::default()), Said::Fine);
        }
        // Digit after digit, as on paper, until there are more than there is room for.
        let of = Wide(0, other.digits);
        let (mut left, mut power) = (Wide(0, self.digits % other.digits), self.power - other.power);
        let mut all = Wide(0, self.digits / other.digits);
        while left != Wide(0, 0) && all.0 < 1 << 8 {
            let twice = left.plus(left);
            left = twice.plus(twice).plus(twice).plus(twice).plus(twice);
            let mut digit = 0;
            while left >= of {
                left = left.minus(of);
                digit += 1;
            }
            let twice = all.plus(all);
            all = twice.plus(twice).plus(twice).plus(twice).plus(twice).plus(Wide(0, digit));
            power -= 1;
        }
        made(self.minus != other.minus, all, power, left != Wide(0, 0), how)
    }
    pub fn raised(self, mut to: usize, how: Round) -> Done {
        let (mut out, mut said) = (Self::whole(1), Said::Fine);
        let mut base = self;
        while to > 0 {
            if to & 1 == 1 {
                match out.times(base, how) {
                    (Some(new), this) => (out, said) = (new, if this == Said::Fine { said } else { this }),
                    wrong => return wrong,
                }
            }
            to >>= 1;
            if to > 0 {
                match base.times(base, how) {
                    (Some(new), this) => (base, said) = (new, if this == Said::Fine { said } else { this }),
                    wrong => return wrong,
                }
            }
        }
        (Some(out), said)
    }
    pub fn shifted(self, by: i32) -> Done {
        Self { power: self.power.saturating_add(by), ..self }.short()
    }
    /// With at most so many digits after the point; fewer than none are before it.
    pub fn rounded(self, places: i32, how: Round) -> Self {
        if self.power >= places.saturating_neg() || self.digits == 0 {
            return self;
        }
        let (mut digits, mut lost, mut more) = (self.digits, 0, false);
        for _ in self.power..places.saturating_neg() {
            more |= lost != 0;
            lost = (digits % 10) as u8;
            digits /= 10;
        }
        digits += u128::from(is_up(self.minus, (digits % 10) as u8, lost, more, how));
        Self { digits, power: -places, ..self }.short().0.unwrap_or_default()
    }
    pub fn cmp(self, other: Self) -> Ordering {
        // The difference may have no room for all of its digits, but it has a sign.
        match self.plus(other.negated(), 0).0 {
            Some(left) if left.digits == 0 => Ordering::Equal,
            Some(left) if left.minus => Ordering::Less,
            Some(_) => Ordering::Greater,
            // Only one far above all others, or too near to it to tell.
            None => self.about().partial_cmp(&other.about()).unwrap_or(Ordering::Equal),
        }
    }
    fn about(self) -> f64 {
        self.shown(".").parse().unwrap_or(0.0)
    }
    pub fn real(self) -> f64 {
        self.about()
    }
    /// One that fits in as many digits as tell it apart from its neighbours.
    pub fn of_real(value: f64) -> Option<Self> {
        value.is_finite().then(|| Self::read(&format!("{value:e}"), ".").map(|all| all.0)).flatten()
    }
    /// The number at the begin of a text, and how long it is.
    pub fn read(text: &str, point: &str) -> Option<(Self, usize)> {
        let bytes = text.as_bytes();
        let mut at = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
        let (mut digits, mut power, mut any, mut after, mut full) = (0u128, 0i32, false, false, false);
        while at < bytes.len() {
            if bytes[at].is_ascii_digit() {
                any = true;
                let next = digits.checked_mul(10).and_then(|n| n.checked_add(u128::from(bytes[at] - b'0')));
                match next.filter(|_| !full) {
                    Some(next) => {
                        digits = next;
                        power -= i32::from(after);
                    }
                    // There is no room for more digits, but they say how big it is.
                    None => {
                        full = true;
                        power += i32::from(!after);
                    }
                }
                at += 1;
            } else if !after && text[at..].starts_with(point) {
                after = true;
                at += point.len();
            } else {
                break;
            }
        }
        if !any {
            return None;
        }
        if matches!(bytes.get(at), Some(b'e' | b'E')) {
            let sign = usize::from(matches!(bytes.get(at + 1), Some(b'+' | b'-')));
            let count = bytes[at + 1 + sign..].iter().take_while(|byte| byte.is_ascii_digit()).count();
            if count != 0 {
                let more: i32 = text[at + 1 + sign..at + 1 + sign + count].parse().unwrap_or(9999);
                power = power.saturating_add(if bytes[at + 1] == b'-' { -more } else { more });
                at += 1 + sign + count;
            }
        }
        Self { minus: bytes[0] == b'-', digits, power }.short().0.map(|new| (new, at))
    }
    pub fn shown(self, point: &str) -> String {
        let mut digits: Vec<u8> = format!("{}", self.digits).into_bytes();
        let sign = if self.minus { "-" } else { "" };
        if self.power >= 0 {
            digits.resize(digits.len() + if self.digits == 0 { 0 } else { self.power as usize }, b'0');
            return format!("{sign}{}", String::from_utf8_lossy(&digits));
        }
        let after = self.power.unsigned_abs() as usize;
        if digits.len() <= after {
            digits.splice(0..0, core::iter::repeat_n(b'0', after + 1 - digits.len()));
        }
        let (whole, rest) = digits.split_at(digits.len() - after);
        format!("{sign}{}{point}{}", String::from_utf8_lossy(whole), String::from_utf8_lossy(rest))
    }
}
impl Raw {
    pub fn read(&self) -> Option<Decimal> {
        let (count, minus) = ((self.about >> 8 & 15).min(8) as usize, self.about >> 12 & 1 == 1);
        if count == 0 && minus {
            return None;
        }
        let digits = self.parts[..count].iter().rev().fold(0, |all, &part| all << 16 | u128::from(part));
        Some(Decimal { minus, digits, power: i32::from(self.about as u8 as i8) })
    }
    pub fn of(value: Option<Decimal>) -> Self {
        let Some(value) = value else { return Self { about: 1 << 12, parts: [0; 8] } };
        let count = 8 - value.digits.leading_zeros() / 16;
        let mut parts = [0; 8];
        for (n, part) in parts.iter_mut().enumerate() {
            *part = (value.digits >> (16 * n)) as u16;
        }
        Self { about: u32::from(value.power as i8 as u8) | count << 8 | u32::from(value.minus && count != 0) << 12 | 1 << 13, parts }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(text: &str) -> Decimal {
        let (value, count) = Decimal::read(text, ".").unwrap();
        assert_eq!(count, text.len());
        value
    }
    fn said(done: Done) -> (String, Said) {
        (done.0.map_or("NaN".into(), |value| value.shown(".")), done.1)
    }

    #[test]
    fn numbers_are_read_and_written() {
        for text in ["0", "1", "-12.5", "0.001", "1200000", "340282366920938463463374607431768211455", "-0.00000000000000000000000000000000000001"] {
            assert_eq!(n(text).shown("."), text);
            assert_eq!(Raw::of(Some(n(text))).read(), Some(n(text)));
        }
        assert_eq!((n("1.50e3").shown("."), n("12e-1").shown(","), n(".5").shown(".")), ("1500".into(), "1,2".into(), "0.5".into()));
        assert_eq!((Decimal::read("12,5x", ",").map(|all| all.1), Decimal::read("x", "."), Raw::of(None).read()), (Some(4), None, None));
        assert_eq!(n("3402823669209384634633746074317682114569").shown("."), "3402823669209384634633746074317682114500");
        assert_eq!((Decimal::of_real(0.1), Decimal::of_real(-1e21), Decimal::of_real(f64::NAN)), (Some(n("0.1")), Some(n("-1e21")), None));
        assert_eq!(n("0.1").real(), 0.1);
        assert_eq!(size_of::<Raw>(), 20);
    }
    #[test]
    fn sums_are_as_on_paper() {
        assert_eq!(said(n("0.1").plus(n("0.2"), 0)), ("0.3".into(), Said::Fine));
        assert_eq!(said(n("1").plus(n("-1.0"), 0)), ("0".into(), Said::Fine));
        assert_eq!(said(n("-5").plus(n("3.25"), 0)), ("-1.75".into(), Said::Fine));
        assert_eq!(said(n("1e30").plus(n("1e-30"), 0)), ("1000000000000000000000000000000".into(), Said::NotExact));
        assert_eq!(said(n("1e30").plus(n("-1e-30"), 1)), ("999999999999999999999999999999.99999999".into(), Said::NotExact));
        assert_eq!(said(n("340282366920938463463374607431768211455").plus(n("1"), 0)), ("340282366920938463463374607431768211460".into(), Said::NotExact));
        assert_eq!(said(n("1.1").times(n("-1.1"), 0)), ("-1.21".into(), Said::Fine));
        assert_eq!(said(n("99999999999999999999999999999").times(n("99999999999999999999999999999"), 0)), ("9999999999999999999999999999800000000000000000000000000000".into(), Said::NotExact));
        assert_eq!(said(n("1").by(n("3"), 0)), ("0.333333333333333333333333333333333333333".into(), Said::NotExact));
        assert_eq!(said(n("2").by(n("3"), 2)), ("0.66666666666666666666666666666666666667".into(), Said::NotExact));
        assert_eq!((said(n("1").by(n("8"), 0)), said(n("7").by(n("0"), 0))), (("0.125".into(), Said::Fine), ("NaN".into(), Said::ByZero)));
        assert_eq!(said(n("1").by(n("340282366920938463463374607431768211455"), 0)).0, "0.00000000000000000000000000000000000000293873587705571876992184134305561419456");
        assert_eq!(said(n("1.5").raised(3, 0)), ("3.375".into(), Said::Fine));
        assert_eq!((said(n("10").raised(200, 0)).1, n("1e-120").times(n("1e-120"), 0).1), (Said::TooBig, Said::TooSmall));
    }
    #[test]
    fn they_are_cut_as_asked() {
        for (text, places, all) in [("2.5", 0, ["3", "2", "3", "2"]), ("-2.5", 0, ["-3", "-3", "-2", "-2"]), ("1.235", 2, ["1.24", "1.23", "1.24", "1.24"]), ("1250", -2, ["1300", "1200", "1300", "1200"]), ("1.2", 5, ["1.2"; 4]), ("0.04", 1, ["0", "0", "0.1", "0"])] {
            for (how, wanted) in all.iter().enumerate() {
                assert_eq!(n(text).rounded(places, how).shown("."), *wanted, "{text} {how}");
            }
        }
        assert_eq!(n("1.10").cmp(n("1.1")), Ordering::Equal);
        assert_eq!((n("1e100").cmp(n("2")), n("-3").cmp(n("2")), n("0.1").cmp(n("0.11"))), (Ordering::Greater, Ordering::Less, Ordering::Less));
    }
}
