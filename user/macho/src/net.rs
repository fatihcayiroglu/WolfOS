//! Sockets as Darwin has them beside Linux': addresses, choices and flags; and
//! a name's question to a name server and its answer.

use alloc::{string::String, vec::Vec};
use core::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

pub const UNIX: u8 = 1;
pub const V4: u8 = 2;
pub const V6: u8 = 30;
const LINUX_V6: u16 = 10;
/// The longest address, a path's.
pub const ADDRESS: usize = 106;

pub fn family_to_linux(darwin: i32) -> Option<i32> {
    match darwin {
        0..=2 => Some(darwin),
        30 => Some(LINUX_V6.into()),
        _ => None,
    }
}

/// Darwin has the address's length in its first byte and the family in the
/// second; Linux has only the family, in both.
pub fn address_to_linux(darwin: &[u8]) -> Option<Vec<u8>> {
    let family = family_to_linux((*darwin.get(1)?).into())?;
    if darwin.len() > ADDRESS {
        return None;
    }
    let mut linux = Vec::from(darwin);
    linux[..2].copy_from_slice(&(family as u16).to_le_bytes());
    Some(linux)
}
pub fn address_from_linux(linux: &[u8]) -> Vec<u8> {
    let mut darwin = Vec::from(linux);
    if let [length, family, ..] = &mut darwin[..] {
        *family = if u16::from_le_bytes([*length, *family]) == LINUX_V6 { V6 } else { *length };
        *length = linux.len() as u8;
    }
    darwin
}
/// An address as Darwin has it.
pub fn address(of: SocketAddr) -> Vec<u8> {
    let mut out = Vec::new();
    match of {
        SocketAddr::V4(of) => {
            out.extend([16, V4]);
            out.extend(of.port().to_be_bytes());
            out.extend(of.ip().octets());
            out.extend([0; 8]);
        }
        SocketAddr::V6(of) => {
            out.extend([28, V6]);
            out.extend(of.port().to_be_bytes());
            out.extend(of.flowinfo().to_be_bytes());
            out.extend(of.ip().octets());
            out.extend(of.scope_id().to_le_bytes());
        }
    }
    out
}
/// None for one that is no machine's.
pub fn machine(darwin: &[u8]) -> Option<SocketAddr> {
    let port = u16::from_be_bytes(darwin.get(2..4)?.try_into().ok()?);
    let ip: IpAddr = match darwin[1] {
        V4 => Ipv4Addr::from(<[u8; 4]>::try_from(darwin.get(4..8)?).ok()?).into(),
        V6 => Ipv6Addr::from(<[u8; 16]>::try_from(darwin.get(8..24)?).ok()?).into(),
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

/// What a choice's value is, where not a number that is the same in both.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Value {
    Same,
    /// Seconds and microseconds.
    Time,
    /// What went wrong, by its number.
    Errno,
}
const NET: i32 = 0xffff;
/// Level and choice: Darwin's, Linux'.
const CHOICES: [((i32, i32), (i32, i32), Value); 25] = [
    ((NET, 0x2), (1, 30), Value::Same),
    ((NET, 0x4), (1, 2), Value::Same),
    ((NET, 0x8), (1, 9), Value::Same),
    ((NET, 0x20), (1, 6), Value::Same),
    ((NET, 0x80), (1, 13), Value::Same),
    ((NET, 0x1080), (1, 13), Value::Same),
    ((NET, 0x100), (1, 10), Value::Same),
    ((NET, 0x200), (1, 15), Value::Same),
    ((NET, 0x1001), (1, 7), Value::Same),
    ((NET, 0x1002), (1, 8), Value::Same),
    ((NET, 0x1005), (1, 21), Value::Time),
    ((NET, 0x1006), (1, 20), Value::Time),
    ((NET, 0x1007), (1, 4), Value::Errno),
    ((NET, 0x1008), (1, 3), Value::Same),
    ((6, 1), (6, 1), Value::Same),
    ((6, 2), (6, 2), Value::Same),
    ((6, 0x10), (6, 4), Value::Same),
    ((6, 0x101), (6, 5), Value::Same),
    ((6, 0x102), (6, 6), Value::Same),
    ((0, 3), (0, 1), Value::Same),
    ((0, 4), (0, 2), Value::Same),
    ((0, 10), (0, 33), Value::Same),
    ((0, 11), (0, 34), Value::Same),
    ((41, 4), (41, 16), Value::Same),
    ((41, 27), (41, 26), Value::Same),
];
pub fn choice(level: i32, what: i32) -> Option<(i32, i32, Value)> {
    CHOICES.iter().find(|c| c.0 == (level, what)).map(|c| (c.1.0, c.1.1, c.2))
}

/// `send`'s and `recv`'s flags: Darwin's, Linux'.
const FLAGS: [(u32, u32); 9] = [(1, 1), (2, 2), (4, 4), (8, 0x80), (0x10, 0x20), (0x20, 8), (0x40, 0x100), (0x80, 0x40), (0x8_0000, 0x4000)];
pub fn flags_to_linux(darwin: u32) -> Option<u32> {
    let known = FLAGS.iter().fold(0, |all, f| all | f.0);
    (darwin & !known == 0).then(|| FLAGS.iter().filter(|f| darwin & f.0 != 0).fold(0, |all, f| all | f.1))
}
pub fn flags_from_linux(linux: u32) -> u32 {
    FLAGS.iter().filter(|f| linux & f.1 != 0).fold(0, |all, f| all | f.0)
}

/// Which addresses are asked for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    V4 = 1,
    V6 = 28,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Answer {
    /// All there are, which may be none, and the name that has them.
    Found(Vec<IpAddr>, String),
    /// Nobody has this name.
    Nobody,
    /// The server could not say it.
    Failed,
}

/// The letter to a name server; None for what is no name.
pub fn question(id: u16, name: &str, kind: Kind) -> Option<Vec<u8>> {
    let name = name.strip_suffix('.').unwrap_or(name);
    if name.is_empty() || name.len() > 253 {
        return None;
    }
    let mut out = Vec::new();
    // One question, to be asked on by the server.
    for word in [id, 0x0100, 1, 0, 0, 0] {
        out.extend(word.to_be_bytes());
    }
    for part in name.split('.') {
        if part.is_empty() || part.len() > 63 || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return None;
        }
        out.push(part.len() as u8);
        out.extend(part.as_bytes());
    }
    out.push(0);
    out.extend((kind as u16).to_be_bytes());
    out.extend(1u16.to_be_bytes());
    Some(out)
}

/// The name at `at`, and where what follows it begins.
fn name(letter: &[u8], mut at: usize) -> Option<(String, usize)> {
    let (mut out, mut end) = (String::new(), None);
    // Each jump goes back, so it ends.
    let mut least = at;
    loop {
        match *letter.get(at)? {
            0 => return Some((out, end.unwrap_or(at + 1))),
            length @ 1..=63 => {
                if !out.is_empty() {
                    out.push('.');
                }
                let part = letter.get(at + 1..at + 1 + usize::from(length))?;
                out.extend(part.iter().map(|&b| char::from(if b.is_ascii_graphic() { b } else { b'?' })));
                at += 1 + usize::from(length);
                if out.len() > 255 {
                    return None;
                }
            }
            high @ 0xc0.. => {
                end = end.or(Some(at + 2));
                at = usize::from(high & 0x3f) << 8 | usize::from(*letter.get(at + 1)?);
                if at >= least {
                    return None;
                }
                least = at;
            }
            _ => return None,
        }
    }
}

/// What `letter` says to `question`; None if it is not the answer to it.
pub fn answer(question: &[u8], letter: &[u8]) -> Option<Answer> {
    let word = |at: usize| Some(u16::from_be_bytes(letter.get(at..at + 2)?.try_into().ok()?));
    // The same number, and the question itself is in it again.
    if letter.get(..2)? != &question[..2] || word(2)? & 0x8000 == 0 || !letter.get(12..question.len())?.eq_ignore_ascii_case(&question[12..]) {
        return None;
    }
    match word(2)? & 15 {
        0 => {}
        3 => return Some(Answer::Nobody),
        _ => return Some(Answer::Failed),
    }
    let kind = u16::from_be_bytes([question[question.len() - 4], question[question.len() - 3]]);
    let (mut wanted, _) = name(letter, 12)?;
    let (mut at, mut found) = (question.len(), Vec::new());
    for _ in 0..word(6)? {
        let (whose, behind) = name(letter, at)?;
        let (is, class, length) = (word(behind)?, word(behind + 2)?, usize::from(word(behind + 8)?));
        let data = letter.get(behind + 10..behind + 10 + length)?;
        at = behind + 10 + length;
        if class != 1 || !whose.eq_ignore_ascii_case(&wanted) {
            continue;
        }
        match (is, data.len()) {
            // It is only another name for this one.
            (5, _) => wanted = name(letter, behind + 10)?.0,
            (1, 4) if kind == 1 => found.push(Ipv4Addr::from(<[u8; 4]>::try_from(data).ok()?).into()),
            (28, 16) if kind == 28 => found.push(Ipv6Addr::from(<[u8; 16]>::try_from(data).ok()?).into()),
            _ => {}
        }
    }
    Some(Answer::Found(found, wanted))
}

/// The services a program may name instead of a port.
const SERVICES: [(&str, u16); 12] = [
    ("ftp", 21), ("ssh", 22), ("telnet", 23), ("smtp", 25), ("domain", 53), ("http", 80), ("pop3", 110), ("ntp", 123), ("imap", 143), ("https", 443),
    ("imaps", 993), ("pop3s", 995),
];
pub fn service(name: &str) -> Option<u16> {
    SERVICES.iter().find(|s| s.0 == name).map(|s| s.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;

    #[test]
    fn addresses_are_the_same_in_both() {
        for text in ["127.0.0.1:80", "[2001:db8::1]:443"] {
            let own = address(text.parse().unwrap());
            assert_eq!(usize::from(own[0]), own.len());
            let linux = address_to_linux(&own).unwrap();
            assert_eq!(linux[..2], if own[1] == V6 { [10, 0] } else { [2, 0] });
            assert_eq!(address_from_linux(&linux), own);
            assert_eq!(machine(&own), Some(text.parse().unwrap()));
        }
        assert_eq!(address_to_linux(b"\x06\x01/tmp\0"), Some(b"\x01\0/tmp\0".to_vec()));
        assert_eq!(address_to_linux(&[16, 99, 0, 0]), None);
        assert_eq!((address_to_linux(&[2]), address_from_linux(&[]), machine(&[16, V4, 0, 80, 1])), (None, vec![], None));
    }

    #[test]
    fn choices_and_flags_are_known_once() {
        assert_eq!(choice(0xffff, 0x1006), Some((1, 20, Value::Time)));
        assert_eq!(choice(0xffff, 1), None);
        assert_eq!(flags_to_linux(0x8_0082), Some(0x4042));
        assert_eq!(flags_to_linux(0x100), None);
        assert_eq!(flags_from_linux(0x28), 0x30);
        for (n, one) in CHOICES.iter().enumerate() {
            assert!(!CHOICES[..n].iter().any(|c| c.0 == one.0));
        }
    }

    fn letter() -> (Vec<u8>, Vec<u8>) {
        let asked = question(0x1234, "www.Wolf.test.", Kind::V4).unwrap();
        let mut letter = asked.clone();
        letter[2..8].copy_from_slice(&[0x81, 0x80, 0, 1, 0, 3]);
        // Another name for it, that name's address, and one nobody asked for.
        letter.extend(b"\xc0\x0c\0\x05\0\x01\0\0\0\x09\0\x05\x02at\xc0\x10");
        let other = letter.len() as u8 - 5;
        letter.extend([0xc0, other]);
        letter.extend(b"\0\x01\0\x01\0\0\0\x09\0\x04\x0a\0\0\x07");
        letter.extend(b"\xc0\x0c\0\x01\0\x01\0\0\0\x09\0\x04\x0a\0\0\x08");
        (asked, letter)
    }

    #[test]
    fn names_are_asked_and_answered() {
        let (asked, letter) = letter();
        assert_eq!(answer(&asked, &letter), Some(Answer::Found(vec![Ipv4Addr::new(10, 0, 0, 7).into()], "at.Wolf.test".into())));
        let with = |at: usize, value: u8| {
            let mut letter = letter.clone();
            letter[at] = value;
            answer(&asked, &letter)
        };
        assert_eq!((with(3, 0x83), with(3, 0x82)), (Some(Answer::Nobody), Some(Answer::Failed)));
        // Another number, no answer, another name.
        assert_eq!((with(0, 0), with(2, 1), with(14, b'x')), (None, None, None));
        for at in 0..letter.len() {
            for value in [0, 1, 0x3f, 0x40, 0xc0, 0xff] {
                let _ = with(at, value);
            }
            let _ = answer(&asked, &letter[..at]);
        }
        for bad in ["", ".", "a..b", "a b", &"x".repeat(64), &"abc.".repeat(70)] {
            assert_eq!(question(1, bad, Kind::V6), None, "{bad}");
        }
    }
}
