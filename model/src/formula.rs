//! Formulas as a scientific calculator takes them (ADR-0527), and the graphs
//! of those with an x in them.
//!
//! ```text
//! sum     = product (("+" | "-") product)*
//! product = sign (("*" | "/" | "mod" | nothing) sign)*      2x, 3(1+2), 2 sin x
//! sign    = "-" sign | power
//! power   = after ("^" sign)?                               -2^2 is -4
//! after   = one ("!" | "%")*
//! one     = number | "(" sum ")" | "pi" | "e" | "x" | "ans" | function power
//! ```

use super::real;

/// Formulas inside one another.
const DEPTH: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Something is missing or out of place at this byte.
    Syntax(usize),
    /// Such as the root of -1.
    Undefined,
    TooLarge,
    TooDeep,
}

impl Error {
    pub const fn text(self) -> &'static str {
        match self {
            Self::Syntax(_) => "not a formula",
            Self::Undefined => "not defined",
            Self::TooLarge => "too large",
            Self::TooDeep => "too many parentheses",
        }
    }
}

/// What the names in a formula stand for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Given {
    pub x: f64,
    /// The answer before.
    pub answer: f64,
    /// Angles are in degrees, not in radians.
    pub degrees: bool,
}

#[derive(Clone, Copy)]
enum Name {
    Pi,
    E,
    X,
    Answer,
    Of(fn(f64) -> f64),
    /// Of an angle, and one that gives an angle.
    OfAngle(fn((f64, f64)) -> f64),
    Angle(fn(f64) -> f64),
    Mod,
}

/// The longer of two with the same beginning is first.
const NAMES: [(&[u8], Name); 27] = [
    (b"pi", Name::Pi),
    (b"exp", Name::Of(real::exp)),
    (b"e", Name::E),
    (b"x", Name::X),
    (b"ans", Name::Answer),
    (b"asin", Name::Angle(real::asin)),
    (b"acos", Name::Angle(real::acos)),
    (b"atan", Name::Angle(real::atan)),
    (b"abs", Name::Of(f64::abs)),
    (b"sinh", Name::Of(real::sinh)),
    (b"cosh", Name::Of(real::cosh)),
    (b"tanh", Name::Of(real::tanh)),
    (b"sin", Name::OfAngle(|(sin, _)| sin)),
    (b"cos", Name::OfAngle(|(_, cos)| cos)),
    (b"tan", Name::OfAngle(|(sin, cos)| if cos == 0.0 { f64::NAN } else { sin / cos })),
    (b"sqrt", Name::Of(real::sqrt)),
    (b"cbrt", Name::Of(real::cbrt)),
    (b"log2", Name::Of(real::log2)),
    (b"log", Name::Of(real::log10)),
    (b"ln", Name::Of(real::ln)),
    (b"round", Name::Of(real::round)),
    (b"floor", Name::Of(real::floor)),
    (b"ceil", Name::Of(|x| -real::floor(-x))),
    (b"fact", Name::Of(real::factorial)),
    (b"sign", Name::Of(|x| if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 })),
    (b"cot", Name::OfAngle(|(sin, cos)| if sin == 0.0 { f64::NAN } else { cos / sin })),
    (b"mod", Name::Mod),
];

struct Reader<'a> {
    text: &'a [u8],
    at: usize,
    depth: usize,
    given: Given,
}

/// Any answer that is none ends the formula.
fn sound(value: f64) -> Result<f64, Error> {
    if value.is_nan() {
        Err(Error::Undefined)
    } else if value.is_infinite() {
        Err(Error::TooLarge)
    } else {
        Ok(value)
    }
}

impl Reader<'_> {
    /// The next byte that isn't a space.
    fn peek(&mut self) -> Option<u8> {
        while self.text.get(self.at) == Some(&b' ') {
            self.at += 1;
        }
        self.text.get(self.at).map(u8::to_ascii_lowercase)
    }

    /// The name that begins here, and its length.
    fn name(&mut self) -> Option<(usize, Name)> {
        self.peek()?;
        let rest = &self.text[self.at..];
        NAMES.iter().find(|(name, _)| rest.get(..name.len()).is_some_and(|text| text.eq_ignore_ascii_case(name))).map(|&(name, what)| (name.len(), what))
    }

    fn sum(&mut self) -> Result<f64, Error> {
        let mut value = self.product()?;
        while let Some(sign @ (b'+' | b'-')) = self.peek() {
            self.at += 1;
            let next = self.product()?;
            value = sound(if sign == b'+' { value + next } else { value - next })?;
        }
        Ok(value)
    }

    fn product(&mut self) -> Result<f64, Error> {
        let mut value = self.sign()?;
        loop {
            value = sound(match self.peek() {
                Some(b'*') => {
                    self.at += 1;
                    value * self.sign()?
                }
                Some(b'/') => {
                    self.at += 1;
                    let by = self.sign()?;
                    if by == 0.0 { f64::NAN } else { value / by }
                }
                Some(b'(' | b'0'..=b'9' | b'.') => value * self.power()?,
                Some(b'a'..=b'z') => match self.name() {
                    Some((len, Name::Mod)) => {
                        self.at += len;
                        let by = self.sign()?;
                        // As people count: -1 mod 5 is 4.
                        let rest = value % by;
                        if rest != 0.0 && (rest < 0.0) != (by < 0.0) { rest + by } else { rest }
                    }
                    _ => value * self.power()?,
                },
                _ => return Ok(value),
            })?;
        }
    }

    fn sign(&mut self) -> Result<f64, Error> {
        if self.peek() != Some(b'-') {
            return self.power();
        }
        self.at += 1;
        self.deeper(|reader| Ok(-reader.sign()?))
    }

    fn deeper(&mut self, work: impl FnOnce(&mut Self) -> Result<f64, Error>) -> Result<f64, Error> {
        if self.depth == DEPTH {
            return Err(Error::TooDeep);
        }
        self.depth += 1;
        let value = work(self);
        self.depth -= 1;
        value
    }

    fn power(&mut self) -> Result<f64, Error> {
        let value = self.deeper(Self::after)?;
        if self.peek() != Some(b'^') {
            return Ok(value);
        }
        self.at += 1;
        let power = self.deeper(Self::sign)?;
        sound(real::pow(value, power))
    }

    fn after(&mut self) -> Result<f64, Error> {
        let mut value = self.one()?;
        loop {
            value = match self.peek() {
                Some(b'!') => sound(real::factorial(value))?,
                Some(b'%') => value / 100.0,
                _ => return Ok(value),
            };
            self.at += 1;
        }
    }

    fn one(&mut self) -> Result<f64, Error> {
        match self.peek() {
            Some(b'(') => {
                self.at += 1;
                let value = self.sum()?;
                if self.peek() != Some(b')') {
                    return Err(Error::Syntax(self.at));
                }
                self.at += 1;
                Ok(value)
            }
            Some(b'0'..=b'9' | b'.' | b',') => self.number(),
            _ => {
                let Some((len, name)) = self.name() else { return Err(Error::Syntax(self.at)) };
                let from = self.at;
                self.at += len;
                let Given { x, answer, degrees } = self.given;
                match name {
                    Name::Pi => Ok(real::PI),
                    Name::E => Ok(real::E),
                    Name::X => Ok(x),
                    Name::Answer => Ok(answer),
                    Name::Mod => Err(Error::Syntax(from)),
                    Name::Of(what) => sound(what(self.power()?)),
                    Name::OfAngle(what) => {
                        let angle = self.power()?;
                        sound(what(if degrees { real::sin_cos_degrees(angle) } else { real::sin_cos(angle) }))
                    }
                    Name::Angle(what) => sound(what(self.power()?)).map(|angle| if degrees { angle * (180.0 / real::PI) } else { angle }),
                }
            }
        }
    }

    /// Digits with at most one point or comma, and a power of ten after an E
    /// with a number behind it: 2e3 is 2000, 2e is twice e, and 2e+3 is three
    /// more than that.
    fn number(&mut self) -> Result<f64, Error> {
        /// As many as anyone types.
        const LONGEST: usize = 48;
        let start = self.at;
        let (mut plain, mut len, mut digits, mut point) = ([0; LONGEST], 0, 0, false);
        let mut put = |byte: u8| {
            *plain.get_mut(len).ok_or(Error::TooLarge)? = byte;
            len += 1;
            Ok(())
        };
        while let Some(&byte) = self.text.get(self.at) {
            match byte {
                b'0'..=b'9' => {
                    digits += 1;
                    put(byte)?;
                }
                b'.' | b',' if !point => {
                    point = true;
                    put(b'.')?;
                }
                _ => break,
            }
            self.at += 1;
        }
        if digits == 0 {
            return Err(Error::Syntax(start));
        }
        let rest = &self.text[self.at..];
        let sign = usize::from(rest.first() == Some(&b'E') && matches!(rest.get(1), Some(b'+' | b'-')) || rest.starts_with(b"e-"));
        if matches!(rest.first(), Some(b'e' | b'E')) && rest.get(1 + sign).is_some_and(u8::is_ascii_digit) {
            let count = rest[1 + sign..].iter().take_while(|byte| byte.is_ascii_digit()).count();
            for &byte in &rest[..1 + sign + count] {
                put(byte)?;
            }
            self.at += 1 + sign + count;
        }
        let value = core::str::from_utf8(&plain[..len]).ok().and_then(|text| text.parse().ok()).ok_or(Error::Syntax(start))?;
        sound(value)
    }
}

/// The value of `text`.
pub fn value(text: &[u8], given: Given) -> Result<f64, Error> {
    let mut reader = Reader { text, at: 0, depth: 0, given };
    let value = reader.sum()?;
    match reader.peek() {
        None => Ok(value),
        Some(_) => Err(Error::Syntax(reader.at)),
    }
}

/// The part of the plane that a graph shows: its middle, and how much of it
/// one pixel is, as much down as across.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plane {
    pub middle: (f64, f64),
    pub pixel: f64,
}

impl Plane {
    /// x at column `at` of `width`.
    pub fn x(&self, at: i32, width: i32) -> f64 {
        self.middle.0 + f64::from(at - width / 2) * self.pixel
    }

    /// Where x is, if that is anywhere near the picture.
    pub fn column(&self, x: f64, width: i32) -> Option<i32> {
        near((x - self.middle.0) / self.pixel).map(|at| at + width / 2)
    }

    pub fn row(&self, y: f64, height: i32) -> Option<i32> {
        near((self.middle.1 - y) / self.pixel).map(|at| at + height / 2)
    }

    /// Larger or smaller by `times`, with what is at `at` in a picture of
    /// `size` staying there.
    pub fn zoomed(self, times: f64, at: (i32, i32), size: (i32, i32)) -> Self {
        let pixel = self.pixel * times;
        if !(1e-9..=1e9).contains(&pixel) {
            return self;
        }
        let off = |at: i32, size: i32| f64::from(at - size / 2) * (self.pixel - pixel);
        Self { middle: (self.middle.0 + off(at.0, size.0), self.middle.1 - off(at.1, size.1)), pixel }
    }

    /// Moved by pixels, right and down.
    pub fn moved(self, by: (i32, i32)) -> Self {
        let middle = (self.middle.0 + f64::from(by.0) * self.pixel, self.middle.1 - f64::from(by.1) * self.pixel);
        if middle.0.abs() > 1e12 || middle.1.abs() > 1e12 { self } else { Self { middle, ..self } }
    }

    /// How far apart its lines are: 1, 2 or 5 times a power of ten, and at
    /// least `pixels` pixels.
    pub fn step(&self, pixels: i32) -> f64 {
        let least = self.pixel * f64::from(pixels);
        let ten = real::pow(10.0, real::floor(real::log10(least)));
        [1.0, 2.0, 5.0, 10.0].into_iter().map(|times| times * ten).find(|&step| step >= least * 0.999_999).unwrap_or(10.0 * ten)
    }
}

/// A place as a pixel, if it is not too far away to be drawn to.
fn near(at: f64) -> Option<i32> {
    (at.abs() < 8000.0).then(|| real::round(at) as i32)
}

/// Whether a curve goes on from one column's `a` to the next one's `b`: not
/// over a pole, where it leaves by one side and comes back by the other.
/// `between` is its value halfway.
pub fn goes_on(a: f64, b: f64, between: Option<f64>, height: f64) -> bool {
    let Some(between) = between else { return false };
    if (a - b).abs() <= height {
        return true;
    }
    // A steep one passes through the middle; one with a pole does not.
    between >= a.min(b) && between <= a.max(b)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::string::{String, ToString};

    fn answer(text: &str, degrees: bool) -> String {
        match value(text.as_bytes(), Given { x: 3.0, answer: 7.0, degrees }) {
            Ok(value) => real::write(value, &mut [0; real::TEXT]).to_string(),
            Err(error) => error.text().to_string(),
        }
    }

    #[test]
    fn formulas_are_read_as_people_write_them() {
        for (text, want) in [
            ("2+3*4", "14"), ("-2^2", "-4"), ("(-2)^2", "4"), ("2^-1", "0.5"), ("2^3^2", "512"), ("2pi", "6.28318530718"),
            ("2x", "6"), ("2x^2", "18"), ("x sin(pi/2)", "3"), ("xsin(pi/2)", "3"), ("2(3+4)", "14"), ("(1+1)(2+2)", "8"),
            ("sqrt 16", "4"), ("sqrt(16)+9", "13"), ("sqrt16", "4"), ("ln e", "1"), ("ln(e^2)", "2"), ("log 1000", "3"), ("log2 8", "3"),
            ("5!", "120"), ("3!!", "720"), ("50%", "0.5"), ("200*18%", "36"), ("7 mod 3", "1"), ("-1 mod 5", "4"), ("ans+1", "8"), ("2ans", "14"),
            ("2e3", "2000"), ("2e", "5.43656365692"), ("2e+3", "8.43656365692"), ("2E+3", "2000"), ("2e-3", "0.002"), ("1,5*2", "3"),
            ("abs(-3)", "3"), ("SIN(0)", "0"), ("exp(0)", "1"), ("-(2)", "-2"), ("--2", "2"), ("1/3", "0.333333333333"), ("cos pi", "-1"),
            ("sin x cos x", "-0.139707749099"), ("sin(pi)", "0"), ("4/2x", "6"), ("ceil 1.2", "2"), ("floor(-1.2)", "-2"), ("asin 1", "1.57079632679"),
            ("170!", "7.25741561531e306"),
        ] {
            assert_eq!(answer(text, false), want, "{text}");
        }
        for (text, want) in [("sin 30", "0.5"), ("cos(60)", "0.5"), ("tan 45", "1"), ("asin 0.5", "30"), ("atan 1", "45"), ("cos 90", "0"), ("tan 90", "not defined")] {
            assert_eq!(answer(text, true), want, "{text}");
        }
    }

    #[test]
    fn what_has_no_answer_says_why() {
        for (text, want) in [
            ("sqrt(-1)", "not defined"), ("1/0", "not defined"), ("0/0", "not defined"), ("ln 0", "too large"), ("10^400", "too large"), ("171!", "too large"),
            ("2+", "not a formula"), ("", "not a formula"), ("foo", "not a formula"), ("sin", "not a formula"), ("(1", "not a formula"),
            ("1)", "not a formula"), ("mod 3", "not a formula"), ("1..2", "2"), ("2 $", "not a formula"), ("1e999", "too large"), ("5 mod 0", "not defined"),
        ] {
            // Two numbers beside each other are multiplied: 1. times .2.
            let want = if text == "1..2" { "0.2" } else { want };
            assert_eq!(answer(text, false), want, "{text}");
        }
        assert_eq!(value(b"2+", Given::default()), Err(Error::Syntax(2)));
        for deep in [b'(', b'-'] {
            assert_eq!(value(&[deep; 500], Given::default()), Err(Error::TooDeep));
        }
        assert_eq!(value("sin ".repeat(200).as_bytes(), Given::default()), Err(Error::TooDeep));
        assert_eq!(value("2^".repeat(200).as_bytes(), Given::default()), Err(Error::TooDeep));
        assert_eq!(value(&[b'1'; 400], Given::default()), Err(Error::TooLarge));
        // Nothing it is given makes it stop.
        let mut state = 9u32;
        for _ in 0..20_000 {
            let text: std::vec::Vec<u8> = (0..12).map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let signs = b"0123.,+-*/^!%()exlnsicotapgmdE \xff";
                signs[(state >> 16) as usize % signs.len()]
            }).collect();
            if let Ok(value) = value(&text, Given::default()) {
                assert!(value.is_finite());
            }
        }
    }

    #[test]
    fn a_graph_knows_where_things_are() {
        let plane = Plane { middle: (0.0, 0.0), pixel: 0.1 };
        assert_eq!((plane.x(100, 200), plane.column(5.0, 200), plane.row(5.0, 100)), (0.0, Some(150), Some(0)));
        assert_eq!((plane.column(1e9, 200), plane.row(f64::NAN, 100)), (None, None));
        let near = plane.zoomed(0.5, (150, 50), (200, 100));
        assert!((near.x(150, 200) - 5.0).abs() < 1e-12 && near.pixel == 0.05);
        assert_eq!((plane.zoomed(1e-20, (0, 0), (9, 9)), plane.moved((10, -10)).middle), (plane, (1.0, 1.0)));
        assert_eq!([0.1, 0.05, 0.01, 0.003].map(|pixel| Plane { pixel, ..plane }.step(40)), [5.0, 2.0, 0.5, 0.2]);
        // 1/x goes from one side to the other at 0; x^3 only goes up fast.
        assert!(!goes_on(-1000.0, 1000.0, None, 10.0) && !goes_on(-1000.0, 1000.0, Some(5000.0), 10.0));
        assert!(goes_on(-1000.0, 1000.0, Some(3.0), 10.0) && goes_on(1.0, 2.0, Some(5.0), 10.0));
    }
}
