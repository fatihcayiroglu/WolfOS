//! Sums of whole numbers as a machine has them (ADR-0527), for the
//! calculator's programmer: 8, 16, 32 or 64 bits that wrap around, in four
//! number systems, with the operators of C and `>>>`, which brings in zeros.
//!
//! From the loosest: `|`, `^`, `&`, `<< >> >>>`, `+ -`, `* / %`, `- ~`.

const DEPTH: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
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
            Self::TooLarge => "too large for the word",
            Self::TooDeep => "too many parentheses",
        }
    }
}

/// How numbers are read, and how wide they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Word {
    /// 2, 8, 10 or 16; a number with 0x, 0o or 0b in front has its own.
    pub base: u32,
    /// 8, 16, 32 or 64.
    pub bits: u32,
}

impl Word {
    /// The value that a word with these bits has, its highest one the sign.
    fn wrapped(self, value: i64) -> i64 {
        let spare = 64 - self.bits;
        value << spare >> spare
    }

    /// The bits of a value from [`value`].
    pub fn plain(self, value: i64) -> u64 {
        value as u64 & u64::MAX >> (64 - self.bits)
    }
}

struct Reader<'a> {
    text: &'a [u8],
    at: usize,
    depth: usize,
    word: Word,
}

const LEVELS: usize = 6;

impl Reader<'_> {
    fn peek(&mut self) -> Option<u8> {
        while self.text.get(self.at) == Some(&b' ') {
            self.at += 1;
        }
        self.text.get(self.at).copied()
    }

    /// The operator that comes next, if it is one of `level`.
    fn operator(&mut self, level: usize) -> Option<&'static [u8]> {
        const OF: [&[&[u8]]; LEVELS] = [&[b"|"], &[b"^"], &[b"&"], &[b"<<", b">>>", b">>"], &[b"+", b"-"], &[b"*", b"/", b"%"]];
        self.peek()?;
        let found = OF[level].iter().find(|text| self.text[self.at..].starts_with(text)).copied()?;
        self.at += found.len();
        Some(found)
    }

    fn at_level(&mut self, level: usize) -> Result<i64, Error> {
        if level == LEVELS {
            return self.one();
        }
        let mut a = self.at_level(level + 1)?;
        while let Some(operator) = self.operator(level) {
            let b = self.at_level(level + 1)?;
            // So far, or everything out, whatever the sign.
            let by = u32::try_from(b).ok().filter(|&by| by < self.word.bits);
            a = self.word.wrapped(match operator {
                b"|" => a | b,
                b"^" => a ^ b,
                b"&" => a & b,
                b"<<" => by.map_or(0, |by| a << by),
                b">>" => a >> by.unwrap_or(63),
                b">>>" => by.map_or(0, |by| (self.word.plain(a) >> by) as i64),
                b"+" => a.wrapping_add(b),
                b"-" => a.wrapping_sub(b),
                b"*" => a.wrapping_mul(b),
                _ if b == 0 => return Err(Error::DividedByZero),
                b"/" => a.wrapping_div(b),
                _ => a.wrapping_rem(b),
            });
        }
        Ok(a)
    }

    fn one(&mut self) -> Result<i64, Error> {
        if self.depth == DEPTH {
            return Err(Error::TooDeep);
        }
        self.depth += 1;
        let value = match self.peek() {
            Some(sign @ (b'-' | b'~')) => {
                self.at += 1;
                let value = self.one()?;
                self.word.wrapped(if sign == b'-' { value.wrapping_neg() } else { !value })
            }
            Some(b'(') => {
                self.at += 1;
                let value = self.at_level(0)?;
                if self.peek() != Some(b')') {
                    return Err(Error::Syntax(self.at));
                }
                self.at += 1;
                value
            }
            _ => self.number()?,
        };
        self.depth -= 1;
        Ok(value)
    }

    fn number(&mut self) -> Result<i64, Error> {
        let mut base = self.word.base;
        for (mark, of) in [(b"0x", 16), (b"0o", 8), (b"0b", 2)] {
            let rest = &self.text[self.at..];
            // In hexadecimal, 0b1 is a number like any other.
            if rest.get(..2).is_some_and(|text| text.eq_ignore_ascii_case(mark)) && !(base == 16 && of == 2) {
                (self.at, base) = (self.at + 2, of);
                break;
            }
        }
        let (start, mut value) = (self.at, 0u64);
        while let Some(&byte) = self.text.get(self.at) {
            match char::from(byte).to_digit(base) {
                Some(digit) => value = value.checked_mul(base.into()).and_then(|value| value.checked_add(digit.into())).ok_or(Error::TooLarge)?,
                None if byte == b'_' && self.at > start => {}
                None => break,
            }
            self.at += 1;
        }
        if self.at == start {
            return Err(Error::Syntax(start));
        }
        if value > u64::MAX >> (64 - self.word.bits) {
            return Err(Error::TooLarge);
        }
        Ok(self.word.wrapped(value as i64))
    }
}

/// The value of `text` in a machine word.
pub fn value(text: &[u8], word: Word) -> Result<i64, Error> {
    let mut reader = Reader { text, at: 0, depth: 0, word };
    let value = reader.at_level(0)?;
    match reader.peek() {
        None => Ok(value),
        Some(_) => Err(Error::Syntax(reader.at)),
    }
}

/// The longest: 64 bits.
pub const TEXT: usize = 64;

/// Write a value of `word` in `base`: with a sign in decimal, and as it lies
/// in the machine in any other.
pub fn write(value: i64, word: Word, base: u32, out: &mut [u8; TEXT]) -> &str {
    let mut left = if base == 10 { value.unsigned_abs() } else { word.plain(value) };
    let mut at = out.len();
    loop {
        at -= 1;
        out[at] = b"0123456789ABCDEF"[(left % u64::from(base)) as usize % 16];
        left /= u64::from(base);
        if left == 0 {
            break;
        }
    }
    if base == 10 && value < 0 {
        at -= 1;
        out[at] = b'-';
    }
    core::str::from_utf8(&out[at..]).unwrap_or("?")
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::string::{String, ToString};

    fn answer(text: &str, base: u32, bits: u32, shown: u32) -> String {
        let word = Word { base, bits };
        match value(text.as_bytes(), word) {
            Ok(value) => write(value, word, shown, &mut [0; TEXT]).to_string(),
            Err(error) => error.text().to_string(),
        }
    }

    #[test]
    fn words_wrap_as_the_machine_s_do() {
        for (text, base, bits, shown, want) in [
            ("127+1", 10, 8, 10, "-128"), ("FF", 16, 8, 10, "-1"), ("255", 10, 8, 16, "FF"), ("-1", 10, 16, 16, "FFFF"), ("-1", 10, 64, 2, &"1".repeat(64)),
            ("1<<31", 10, 32, 10, "-2147483648"), ("1<<32", 10, 32, 10, "0"), ("1<<64", 10, 64, 10, "0"), ("-8>>1", 10, 32, 10, "-4"), ("-8>>99", 10, 32, 10, "-1"),
            ("-8>>>1", 10, 32, 16, "7FFFFFFC"), ("0xF0|0b1111", 10, 32, 16, "FF"), ("0b1", 16, 32, 10, "177"), ("0o17", 10, 32, 10, "15"),
            ("1|2^3&4+1", 10, 32, 10, "3"), ("~0", 10, 8, 2, "11111111"), ("7/2*2+7%2", 10, 32, 10, "7"), ("-7/2", 10, 32, 10, "-3"),
            ("dead_beef", 16, 32, 16, "DEADBEEF"), ("777", 8, 16, 10, "511"), ("(1+2)*3", 10, 64, 10, "9"), ("-128/-1", 10, 8, 10, "-128"),
            ("9223372036854775808", 10, 64, 10, "-9223372036854775808"), ("9223372036854775808/-1", 10, 64, 10, "-9223372036854775808"),
            ("256", 10, 8, 10, "too large for the word"), ("99999999999999999999", 10, 64, 10, "too large for the word"), ("1/0", 10, 8, 10, "divided by zero"),
            ("12", 2, 8, 10, "not a sum"), ("0x", 10, 8, 10, "not a sum"), ("1+", 10, 8, 10, "not a sum"), ("_1", 10, 8, 10, "not a sum"), ("1>2", 10, 8, 10, "not a sum"),
        ] {
            assert_eq!(answer(text, base, bits, shown), want, "{text}");
        }
        assert_eq!(value(&[b'~'; 99], Word { base: 10, bits: 8 }), Err(Error::TooDeep));
    }

    #[test]
    fn every_word_reads_what_it_writes() {
        for bits in [8, 16, 32, 64] {
            for base in [2, 8, 10, 16] {
                let word = Word { base, bits };
                for seed in 0..200u64 {
                    let number = word.wrapped(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) as i64);
                    let mut out = [0; TEXT];
                    assert_eq!(value(write(number, word, base, &mut out).as_bytes(), word), Ok(number));
                }
            }
        }
    }
}
