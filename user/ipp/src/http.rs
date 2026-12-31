//! As much of HTTP/1.1 (RFC 9112) as printing needs: heads, and what follows them in one
//! piece or in several.

use alloc::{borrow::ToOwned, string::String, vec::Vec};

use crate::message::Broken;

/// The most that is read of a head.
const MOST: usize = 16 * 1024;

/// The first line and what stands below it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    pub first: String,
    all: Vec<(String, String)>,
}

impl Head {
    /// Take one from the front of `input`; None if it goes on.
    pub fn take(input: &mut Vec<u8>) -> Result<Option<Self>, Broken> {
        let Some(end) = input.windows(4).position(|four| four == b"\r\n\r\n") else {
            return if input.len() > MOST { Err(Broken) } else { Ok(None) };
        };
        let text = core::str::from_utf8(&input[..end]).map_err(|_| Broken)?;
        let mut lines = text.split("\r\n");
        let first = lines.next().unwrap_or("").to_owned();
        let mut all = Vec::new();
        for line in lines {
            let (name, value) = line.split_once(':').ok_or(Broken)?;
            // A name with a space before the sign is how others are deceived about where it ends.
            if name.is_empty() || name.bytes().any(|byte| byte <= b' ') {
                return Err(Broken);
            }
            all.push((name.to_ascii_lowercase(), value.trim().to_owned()));
        }
        input.drain(..end + 4);
        Ok(Some(Self { first, all }))
    }
    pub fn get(&self, name: &str) -> Option<&str> {
        self.all.iter().find(|one| one.0 == name).map(|one| one.1.as_str())
    }
    /// The number of an answer.
    pub fn status(&self) -> Option<u16> {
        let rest = self.first.strip_prefix("HTTP/1.")?;
        rest.get(2..5)?.parse().ok()
    }
    /// What follows it. An answer that does not say how much ends with the connection.
    pub fn body(&self, is_answer: bool) -> Result<Body, Broken> {
        if let Some(how) = self.get("transfer-encoding") {
            return if how.eq_ignore_ascii_case("chunked") && self.get("content-length").is_none() { Ok(Body::Chunks { left: 0, begun: false, last: false }) } else { Err(Broken) };
        }
        let mut lengths = self.all.iter().filter(|one| one.0 == "content-length");
        match (lengths.next(), lengths.next()) {
            (Some(length), None) if length.1.bytes().all(|byte| byte.is_ascii_digit()) => Ok(Body::Length(length.1.parse().map_err(|_| Broken)?)),
            (None, None) => Ok(if is_answer { Body::Whole } else { Body::Length(0) }),
            _ => Err(Broken),
        }
    }
}

/// What is still to come after a head.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Body {
    Length(u64),
    /// How many of this piece are to come; whether there was one before, whose line has to
    /// end; and whether it was the last.
    Chunks { left: u64, begun: bool, last: bool },
    /// Until the connection ends.
    Whole,
}

impl Body {
    /// Move what is there of it from `input` to `out`. True: that was all of it.
    pub fn take(&mut self, input: &mut Vec<u8>, out: &mut Vec<u8>) -> Result<bool, Broken> {
        match self {
            Self::Whole => {
                out.append(input);
                Ok(false)
            }
            Self::Length(left) => {
                let count = input.len().min(usize::try_from(*left).unwrap_or(usize::MAX));
                out.extend(input.drain(..count));
                *left -= count as u64;
                Ok(*left == 0)
            }
            Self::Chunks { left, begun, last } => loop {
                if *left != 0 {
                    let count = input.len().min(usize::try_from(*left).unwrap_or(usize::MAX));
                    out.extend(input.drain(..count));
                    *left -= count as u64;
                    if *left != 0 {
                        return Ok(false);
                    }
                }
                let Some(end) = input.windows(2).position(|two| two == b"\r\n") else {
                    return if input.len() > 256 { Err(Broken) } else { Ok(false) };
                };
                let line: Vec<u8> = input.drain(..end + 2).take(end).collect();
                if *last {
                    // What may follow the last one ends with an empty line.
                    if line.is_empty() {
                        return Ok(true);
                    }
                    continue;
                }
                if core::mem::take(begun) {
                    if !line.is_empty() {
                        return Err(Broken);
                    }
                    continue;
                }
                let digits = line.split(|&byte| byte == b';').next().unwrap_or(&[]).trim_ascii();
                if digits.is_empty() || digits.len() > 15 || !digits.iter().all(u8::is_ascii_hexdigit) {
                    return Err(Broken);
                }
                *left = digits.iter().fold(0, |sum, &digit| sum * 16 + u64::from((digit as char).to_digit(16).unwrap_or(0)));
                (*begun, *last) = (*left != 0, *left == 0);
            },
        }
    }
}

/// One piece of what is sent without knowing how much it will be.
pub fn chunk(out: &mut Vec<u8>, bytes: &[u8]) {
    if !bytes.is_empty() {
        out.extend_from_slice(alloc::format!("{:x}\r\n", bytes.len()).as_bytes());
        out.extend_from_slice(bytes);
        out.extend_from_slice(b"\r\n");
    }
}
pub const LAST: &[u8] = b"0\r\n\r\n";
