//! Bounded DNS A/IN wire codec (RFC 1035 sections 4.1 and 4.2).
//! No allocation, socket, cache or resolver service. The caller must bind
//! the response to the queried server address, UDP ports and live transaction;
//! matching an ID and name is not authentication. No CNAME following, EDNS,
//! TCP fallback or DNSSEC. Unknown RDATA is opaque, never used as an answer.
#![cfg_attr(not(test), allow(dead_code))]

pub const MAX_MESSAGE: usize = 512;
const HEADER: usize = 12;
const MAX_NAME: usize = 255;
const A: u16 = 1;
const IN: u16 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    BadName,
    NoRoom,
    Truncated,
    TooLarge,
    BadHeader,
    Mismatch,
    BadPointer,
    BadRecord,
    ResponseCode(u8),
    NoAddress,
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Name {
    wire: [u8; MAX_NAME],
    len: usize,
}

impl Name {
    fn empty() -> Self {
        Self { wire: [0; MAX_NAME], len: 0 }
    }

    fn push(&mut self, label: &[u8]) -> Result<(), Error> {
        if label.len() > 63 || self.len + 1 + label.len() > MAX_NAME {
            return Err(Error::BadName);
        }
        self.wire[self.len] = label.len() as u8;
        self.len += 1;
        for &byte in label {
            self.wire[self.len] = byte.to_ascii_lowercase();
            self.len += 1;
        }
        Ok(())
    }

    fn hostname(input: &str) -> Result<Self, Error> {
        let input = input.strip_suffix('.').unwrap_or(input);
        let mut name = Self::empty();
        for label in input.split('.') {
            let bytes = label.as_bytes();
            if bytes.is_empty() || bytes.len() > 63
                || bytes.first() == Some(&b'-') || bytes.last() == Some(&b'-')
                || !bytes.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'-')
            {
                return Err(Error::BadName);
            }
            name.push(bytes)?;
        }
        name.push(&[])?;
        Ok(name)
    }
}

fn word(data: &[u8], at: usize) -> Result<u16, Error> {
    let b = data.get(at..at + 2).ok_or(Error::Truncated)?;
    Ok(u16::from_be_bytes([b[0], b[1]]))
}

/// A compression pointer must point backwards to a previously traversed
/// label boundary. Unknown RDATA is not traversed, so pointers into it are
/// deliberately unsupported. A per-name visited bitmap also rejects cycles.
fn read_name(data: &[u8], cursor: &mut usize, known: &mut [bool; MAX_MESSAGE]) -> Result<Name, Error> {
    let mut name = Name::empty();
    let mut visited = [false; MAX_MESSAGE];
    let mut at = *cursor;
    let mut jumped = false;
    loop {
        let tag = *data.get(at).ok_or(Error::Truncated)?;
        if visited[at] {
            return Err(Error::BadPointer);
        }
        visited[at] = true;
        match tag & 0xc0 {
            0xc0 => {
                let low = *data.get(at + 1).ok_or(Error::Truncated)?;
                let target = (usize::from(tag & 0x3f) << 8) | usize::from(low);
                if target < HEADER || target >= at || !known[target] {
                    return Err(Error::BadPointer);
                }
                known[at] = true;
                if !jumped {
                    *cursor = at + 2;
                    jumped = true;
                }
                at = target;
            }
            0 => {
                let end = at + 1 + usize::from(tag);
                let label = data.get(at + 1..end).ok_or(Error::Truncated)?;
                name.push(label)?;
                known[at] = true;
                if !jumped {
                    *cursor = end;
                }
                if tag == 0 {
                    return Ok(name);
                }
                at = end;
            }
            _ => return Err(Error::BadName),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Answer {
    pub address: [u8; 4],
    pub ttl: u32,
}

pub struct Query {
    id: u16,
    name: Name,
}

impl Query {
    /// The caller supplies a fresh unpredictable transaction ID and port.
    pub fn new(id: u16, hostname: &str) -> Result<Self, Error> {
        Ok(Self { id, name: Name::hostname(hostname)? })
    }

    /// Write one recursive A/IN question, leaving output unchanged on error.
    pub fn write(&self, out: &mut [u8]) -> Result<usize, Error> {
        let len = HEADER + self.name.len + 4;
        let out = out.get_mut(..len).ok_or(Error::NoRoom)?;
        out.fill(0);
        out[..2].copy_from_slice(&self.id.to_be_bytes());
        out[2] = 1; // RD
        out[5] = 1; // QDCOUNT
        let end = HEADER + self.name.len;
        out[HEADER..end].copy_from_slice(&self.name.wire[..self.name.len]);
        out[end..end + 2].copy_from_slice(&A.to_be_bytes());
        out[end + 2..end + 4].copy_from_slice(&IN.to_be_bytes());
        Ok(len)
    }

    /// Return the first direct A/IN answer owned by the queried name.
    /// Validate all RR envelopes before returning it; never use glue or
    /// unrelated answers. Truncated replies are not partial successes.
    pub fn parse_response(&self, data: &[u8]) -> Result<Answer, Error> {
        if data.len() < HEADER {
            return Err(Error::Truncated);
        }
        if data.len() > MAX_MESSAGE {
            return Err(Error::TooLarge);
        }
        if word(data, 0)? != self.id {
            return Err(Error::Mismatch);
        }
        let flags = word(data, 2)?;
        if flags & 0x8000 == 0 || flags & 0x7840 != 0 || word(data, 4)? != 1 {
            return Err(Error::BadHeader);
        }
        if flags & 0x0200 != 0 {
            return Err(Error::Truncated);
        }
        let rcode = (flags & 0xf) as u8;
        let answers = usize::from(word(data, 6)?);
        let records = answers + usize::from(word(data, 8)?) + usize::from(word(data, 10)?);
        let mut known = [false; MAX_MESSAGE];
        let mut at = HEADER;
        if read_name(data, &mut at, &mut known)? != self.name
            || word(data, at)? != A || word(data, at + 2)? != IN
        {
            return Err(Error::Mismatch);
        }
        at += 4;
        let mut result = None;
        let mut alias = false;
        for index in 0..records {
            let owner = read_name(data, &mut at, &mut known)?;
            let kind = word(data, at)?;
            let class = word(data, at + 2)?;
            let h = data.get(at + 4..at + 10).ok_or(Error::Truncated)?;
            let ttl = u32::from_be_bytes([h[0], h[1], h[2], h[3]]);
            let len = usize::from(u16::from_be_bytes([h[4], h[5]]));
            at += 10;
            let bytes = data.get(at..at + len).ok_or(Error::Truncated)?;
            at += len;
            if kind == A && class == IN && len != 4 {
                return Err(Error::BadRecord);
            }
            if index < answers && class == IN && owner == self.name {
                if kind == 5 {
                    alias = true;
                } else if kind == A && result.is_none() {
                    result = Some(Answer { address: [bytes[0], bytes[1], bytes[2], bytes[3]], ttl });
                }
            }
        }
        if at != data.len() {
            return Err(Error::BadRecord);
        }
        if rcode != 0 {
            return Err(Error::ResponseCode(rcode));
        }
        if alias {
            return Err(Error::Unsupported);
        }
        result.ok_or(Error::NoAddress)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query() -> Query { Query::new(0x1234, "Example.COM.").unwrap() }

    fn response() -> Vec<u8> {
        let mut bytes = [0; MAX_MESSAGE];
        let n = query().write(&mut bytes).unwrap();
        let mut data = bytes[..n].to_vec();
        data[2..4].copy_from_slice(&[0x81, 0x80]);
        data[7] = 1;
        data.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 192, 0, 2, 5]);
        data
    }

    #[test]
    fn writes_exact_question_and_checks_output_capacity() {
        let mut bytes = [0xa5; MAX_MESSAGE];
        let n = query().write(&mut bytes).unwrap();
        assert_eq!(&bytes[..12], &[0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(&bytes[12..n], b"\x07example\x03com\x00\x00\x01\x00\x01");
        assert_eq!(bytes[n], 0xa5);
        let mut short = [0xa5; 12];
        assert_eq!(query().write(&mut short), Err(Error::NoRoom));
        assert_eq!(short, [0xa5; 12]);
    }

    #[test]
    fn hostname_bounds() {
        for input in ["", ".", "a..b", "-a", "a-", "a b", "é.com", "a.."] {
            assert!(matches!(Query::new(1, input), Err(Error::BadName)), "{input}");
        }
        assert!(Query::new(1, &"a".repeat(64)).is_err());
        let longest = format!("{}.{}.{}.{}", "a".repeat(63), "b".repeat(63), "c".repeat(63), "d".repeat(61));
        assert_eq!(Query::new(1, &longest).unwrap().name.len, 255);
        assert!(Query::new(1, &(longest + "e")).is_err());
    }

    #[test]
    fn accepts_compressed_answer_and_case_insensitive_question() {
        let mut data = response();
        data[13] = b'E';
        assert_eq!(query().parse_response(&data), Ok(Answer { address: [192, 0, 2, 5], ttl: 60 }));
    }

    #[test]
    fn refuses_every_truncated_prefix_and_trailing_bytes() {
        let data = response();
        for n in 0..data.len() {
            assert!(query().parse_response(&data[..n]).is_err(), "prefix {n}");
        }
        let mut trailing = data.clone();
        trailing.push(0);
        assert_eq!(query().parse_response(&trailing), Err(Error::BadRecord));
        assert_eq!(query().parse_response(&[0; MAX_MESSAGE + 1]), Err(Error::TooLarge));
    }

    #[test]
    fn checks_header_and_question_binding() {
        let data = response();
        for (at, value, expected) in [
            (1, 0, Error::Mismatch),
            (2, 1, Error::BadHeader),
            (2, 0x89, Error::BadHeader),
            (2, 0x83, Error::Truncated),
            (3, 0xc0, Error::BadHeader),
            (5, 2, Error::BadHeader),
            (13, b'x', Error::Mismatch),
            (26, 2, Error::Mismatch),
            (3, 0x83, Error::ResponseCode(3)),
        ] {
            let mut bad = data.clone();
            bad[at] = value;
            assert_eq!(query().parse_response(&bad), Err(expected), "byte {at}");
        }
    }

    #[test]
    fn refuses_unproven_and_cyclic_pointers() {
        let data = response();
        let at = data.len() - 16;
        for target in [0, 13, at, at + 1, 511] {
            let mut bad = data.clone();
            bad[at] = 0xc0 | ((target >> 8) as u8);
            bad[at + 1] = target as u8;
            assert_eq!(query().parse_response(&bad), Err(Error::BadPointer), "target {target}");
        }
        let mut cycle = data.clone();
        // First question label, then a pointer back to that label.
        cycle[20] = 0xc0;
        cycle[21] = 12;
        assert_eq!(query().parse_response(&cycle), Err(Error::BadPointer));
    }

    #[test]
    fn ignores_glue_and_unrelated_answers_and_refuses_aliases() {
        let data = response();
        let at = data.len() - 16;
        let mut glue = data.clone();
        glue[7] = 0;
        glue[11] = 1;
        assert_eq!(query().parse_response(&glue), Err(Error::NoAddress));
        let mut unrelated = data.clone();
        unrelated[at + 1] = 20; // com suffix, not example.com
        assert_eq!(query().parse_response(&unrelated), Err(Error::NoAddress));
        let mut alias = data.clone();
        alias[at + 3] = 5;
        assert_eq!(query().parse_response(&alias), Err(Error::Unsupported));
        let mut bad_len = data.clone();
        bad_len[at + 11] = 3;
        assert_eq!(query().parse_response(&bad_len), Err(Error::BadRecord));
    }

    #[test]
    fn validates_later_record_envelopes_before_returning_address() {
        let mut data = response();
        data[7] = 2;
        assert_eq!(query().parse_response(&data), Err(Error::Truncated));
        data.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 1, 0, 4, 192, 0, 2, 6]);
        assert_eq!(query().parse_response(&data), Ok(Answer { address: [192, 0, 2, 5], ttl: 60 }));
        data.pop();
        assert_eq!(query().parse_response(&data), Err(Error::Truncated));
    }
}
