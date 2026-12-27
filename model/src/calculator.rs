//! What the calculator program computes (ADR-0444): decimal numbers with
//! nine places after the point, exact where a binary fraction would not
//! be, so 0.1 + 0.2 is 0.3. `user/apps/calc.rs` includes this file.
//!
//! ```text
//! sum     = product (("+" | "-") product)*
//! product = part (("*" | "/") part)*
//! part    = "-" part | (number | "(" sum ")") "%"*
//! ```

/// Digits kept after the point.
const PLACES: usize = 9;
const ONE: i128 = 1_000_000_000;
/// The largest number shown: eighteen digits before the point.
const LIMIT: i128 = 1_000_000_000_000_000_000 * ONE;
/// Signs and parentheses inside one another.
const DEPTH: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Something is missing or out of place at this byte.
    Syntax(usize),
    DividedByZero,
    TooLarge,
    TooDeep,
}

impl Error {
    pub const fn text(self) -> &'static str {
        match self {
            Self::Syntax(_) => "not a sum",
            Self::DividedByZero => "divided by zero",
            Self::TooLarge => "too large",
            Self::TooDeep => "too many parentheses",
        }
    }
}

struct Reader<'a> {
    text: &'a [u8],
    at: usize,
    depth: usize,
}

fn bounded(value: i128) -> Result<i128, Error> {
    if value.abs() < LIMIT { Ok(value) } else { Err(Error::TooLarge) }
}

/// `a / b`, rounded to the nearest, halves away from zero.
fn divided(a: i128, b: i128) -> i128 {
    let (quotient, rest) = (a / b, a % b);
    if rest.unsigned_abs() >= b.unsigned_abs().div_ceil(2) {
        quotient + if (a < 0) == (b < 0) { 1 } else { -1 }
    } else {
        quotient
    }
}

impl Reader<'_> {
    /// The next byte that isn't a space.
    fn peek(&mut self) -> Option<u8> {
        while self.text.get(self.at) == Some(&b' ') {
            self.at += 1;
        }
        self.text.get(self.at).copied()
    }

    fn sum(&mut self) -> Result<i128, Error> {
        let mut value = self.product()?;
        while let Some(sign @ (b'+' | b'-')) = self.peek() {
            self.at += 1;
            let next = self.product()?;
            value = bounded(if sign == b'+' { value + next } else { value - next })?;
        }
        Ok(value)
    }

    fn product(&mut self) -> Result<i128, Error> {
        let mut value = self.part()?;
        while let Some(sign @ (b'*' | b'/')) = self.peek() {
            self.at += 1;
            let next = self.part()?;
            value = if sign == b'*' {
                divided(value.checked_mul(next).ok_or(Error::TooLarge)?, ONE)
            } else if next == 0 {
                return Err(Error::DividedByZero);
            } else {
                // Under LIMIT, 1e27, this is at most 1e36.
                divided(value * ONE, next)
            };
            value = bounded(value)?;
        }
        Ok(value)
    }

    fn part(&mut self) -> Result<i128, Error> {
        if self.depth == DEPTH {
            return Err(Error::TooDeep);
        }
        self.depth += 1;
        let mut value = match self.peek() {
            Some(b'-') => {
                self.at += 1;
                -self.part()?
            }
            Some(b'(') => {
                self.at += 1;
                let value = self.sum()?;
                if self.peek() != Some(b')') {
                    return Err(Error::Syntax(self.at));
                }
                self.at += 1;
                value
            }
            _ => self.number()?,
        };
        while self.peek() == Some(b'%') {
            self.at += 1;
            value = divided(value, 100);
        }
        self.depth -= 1;
        Ok(value)
    }

    /// Digits with at most one point or comma; places past the ninth are
    /// rounded away.
    fn number(&mut self) -> Result<i128, Error> {
        let (start, mut value, mut digits) = (self.at, 0i128, 0);
        let (mut places, mut round) = (None, false);
        while let Some(&byte) = self.text.get(self.at) {
            match byte {
                b'0'..=b'9' => {
                    digits += 1;
                    match &mut places {
                        Some(PLACES) => round |= byte >= b'5',
                        Some(n) if *n > PLACES => {}
                        _ => value = bounded(value * 10 + i128::from(byte - b'0'))?,
                    }
                    if let Some(n) = &mut places {
                        *n += 1;
                    }
                }
                b'.' | b',' if places.is_none() => places = Some(0),
                _ => break,
            }
            self.at += 1;
        }
        if digits == 0 {
            return Err(Error::Syntax(start));
        }
        for _ in places.unwrap_or(0).min(PLACES)..PLACES {
            value *= 10;
        }
        bounded(value + i128::from(round))
    }
}

/// The value of `text`, in billionths.
pub fn value(text: &[u8]) -> Result<i128, Error> {
    let mut reader = Reader { text, at: 0, depth: 0 };
    let value = reader.sum()?;
    match reader.peek() {
        None => Ok(value),
        Some(_) => Err(Error::Syntax(reader.at)),
    }
}

/// The longest a number is written: a sign, 18 digits, a point and nine.
pub const TEXT: usize = 1 + 18 + 1 + PLACES;

/// Write a value from [`value`] without needless zeros.
pub fn write(value: i128, out: &mut [u8; TEXT]) -> &str {
    let mut digits = value.unsigned_abs();
    let mut at = out.len();
    let mut put = |byte: u8| {
        at -= 1;
        out[at] = byte;
    };
    let mut shown = false;
    for place in 0..PLACES {
        let digit = (digits % 10) as u8;
        digits /= 10;
        shown |= digit != 0;
        if shown {
            put(b'0' + digit);
            if place == PLACES - 1 {
                put(b'.');
            }
        }
    }
    loop {
        put(b'0' + (digits % 10) as u8);
        digits /= 10;
        if digits == 0 {
            break;
        }
    }
    if value < 0 {
        put(b'-');
    }
    core::str::from_utf8(&out[at..]).unwrap_or("?")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(text: &str) -> String {
        match value(text.as_bytes()) {
            Ok(value) => write(value, &mut [0; TEXT]).into(),
            Err(error) => error.text().into(),
        }
    }

    #[test]
    fn sums_are_exact_decimals() {
        for (text, want) in [
            ("0.1 + 0.2", "0.3"), ("2+3*4", "14"), ("(2+3)*4", "20"), ("10-4-3", "3"), ("100/8/2", "6.25"),
            ("1/3", "0.333333333"), ("2/3", "0.666666667"), ("-2/3", "-0.666666667"), ("2/-3", "-0.666666667"),
            ("--5", "5"), ("-(1,5+1)", "-2.5"), ("50%", "0.5"), ("200*18%", "36"), (".5+5.", "5.5"),
            ("0.0000000005", "0.000000001"), ("0.00000000049", "0"), ("1-1", "0"), ("7", "7"), ("-0", "0"),
            ("1000000*1000000", "1000000000000"), ("0.5*0.000000001", "0.000000001"),
            ("999999999999999999", "999999999999999999"), ("-999999999999999999.999999999", "-999999999999999999.999999999"),
        ] {
            assert_eq!(answer(text), want, "{text}");
        }
    }

    #[test]
    fn what_is_not_a_sum_says_why() {
        assert_eq!(value(b"2+"), Err(Error::Syntax(2)));
        assert_eq!(value(b""), Err(Error::Syntax(0)));
        assert_eq!(value(b"."), Err(Error::Syntax(0)));
        assert_eq!(value(b"1.2.3"), Err(Error::Syntax(3)));
        assert_eq!(value(b"(1+2"), Err(Error::Syntax(4)));
        assert_eq!(value(b"1 2"), Err(Error::Syntax(2)));
        assert_eq!(value(b"1/(2-2)"), Err(Error::DividedByZero));
        assert_eq!(value(b"1000000000000000000"), Err(Error::TooLarge));
        assert_eq!(value(b"99999999999*99999999999"), Err(Error::TooLarge));
        assert_eq!(value(b"999999999999999999*999999999999999999"), Err(Error::TooLarge));
        assert_eq!(value(b"1/0.000000001*1000000000"), Err(Error::TooLarge));
        assert_eq!(value(&[b'('; 40]), Err(Error::TooDeep));
        assert_eq!(value(&[b'-'; 40]), Err(Error::TooDeep));
        assert_eq!(value(&[b'9'; 400]), Err(Error::TooLarge));
    }
}
