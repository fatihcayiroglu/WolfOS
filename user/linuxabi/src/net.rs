//! Addresses of sockets as Linux' calls take them, and the questions for names
//! that C libraries send to port 53 (RFC 1035, RFC 3596). WolfOS looks names up
//! for its programs, so the answers are written here.

use alloc::{string::String, vec::Vec};
use core::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use crate::errno::*;

pub const UNIX: u16 = 1;
pub const V4: u16 = 2;
pub const V6: u16 = 10;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Address {
    /// `AF_UNSPEC`: forget the partner.
    Nobody,
    Net(SocketAddr),
    /// A path, or a name without a file behind a zero.
    Unix(Vec<u8>),
}

/// What a `struct sockaddr` says.
pub fn address(bytes: &[u8]) -> Result<Address, u64> {
    let two = |at: usize| Some([*bytes.get(at)?, *bytes.get(at + 1)?]);
    let family = u16::from_le_bytes(two(0).ok_or(EINVAL)?);
    let port = two(2).map(u16::from_be_bytes);
    match family {
        0 => Ok(Address::Nobody),
        UNIX => {
            let name = &bytes[2..];
            // A path ends at its zero; the other kind has its length only.
            let end = if name.first() == Some(&0) { name.len() } else { name.iter().position(|&b| b == 0).unwrap_or(name.len()) };
            if name.len() > 108 { Err(EINVAL) } else { Ok(Address::Unix(name[..end].into())) }
        }
        V4 if bytes.len() >= 16 => {
            let ip = Ipv4Addr::new(bytes[4], bytes[5], bytes[6], bytes[7]);
            Ok(Address::Net(SocketAddr::new(ip.into(), port.ok_or(EINVAL)?)))
        }
        V6 if bytes.len() >= 24 => {
            let ip = Ipv6Addr::from(*bytes[8..].first_chunk::<16>().ok_or(EINVAL)?);
            // An IPv4 host is one, however it is written.
            Ok(Address::Net(SocketAddr::new(ip.to_canonical(), port.ok_or(EINVAL)?)))
        }
        V4 | V6 => Err(EINVAL),
        _ => Err(EAFNOSUPPORT),
    }
}

/// The `struct sockaddr` a socket of IPv6, if `six`, or IPv4 tells.
pub fn told(address: &Address, six: bool) -> Vec<u8> {
    let mut out = Vec::new();
    match address {
        Address::Nobody => out.extend(UNIX.to_le_bytes()),
        Address::Unix(name) => {
            out.extend(UNIX.to_le_bytes());
            out.extend(name);
            if name.first().is_some_and(|&b| b != 0) {
                out.push(0);
            }
        }
        Address::Net(at) => {
            let ip = match at.ip() {
                IpAddr::V4(ip) if six && ip.is_unspecified() => Ipv6Addr::UNSPECIFIED.into(),
                IpAddr::V4(ip) if six => ip.to_ipv6_mapped().into(),
                ip => ip,
            };
            out.extend(if ip.is_ipv4() { V4 } else { V6 }.to_le_bytes());
            out.extend(at.port().to_be_bytes());
            match ip {
                IpAddr::V4(ip) => {
                    out.extend(ip.octets());
                    out.extend([0; 8]);
                }
                IpAddr::V6(ip) => {
                    out.extend([0; 4]);
                    out.extend(ip.octets());
                    out.extend([0; 4]);
                }
            }
        }
    }
    out
}

/// What is asked about a name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum About {
    V4,
    V6,
    /// The name of an address: WolfOS doesn't look that up.
    Name,
    Other,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Question {
    pub name: String,
    pub about: About,
    /// Where it ends in the letter.
    end: usize,
}

impl Question {
    /// Whether WolfOS has to look for it.
    pub fn is_for_wolfos(&self) -> bool {
        matches!(self.about, About::V4 | About::V6) && !self.name.is_empty() && !self.name.eq_ignore_ascii_case("localhost")
    }
}

/// The one question in a letter; None if it is something else.
pub fn question(letter: &[u8]) -> Option<Question> {
    // A question, not an answer, of the usual kind, and one of them.
    if letter.len() < 12 || letter[2] & 0xf8 != 0 || letter[4..6] != [0, 1] {
        return None;
    }
    let (mut at, mut name) = (12, String::new());
    loop {
        let length = *letter.get(at)? as usize;
        at += 1;
        if length == 0 {
            break;
        }
        // Longer ones point elsewhere, which no question has to.
        let part = letter.get(at..at + length).filter(|_| length < 64)?;
        if !part.iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) {
            return None;
        }
        if !name.is_empty() {
            name.push('.');
        }
        name.extend(part.iter().map(|&b| b as char));
        at += length;
    }
    let rest = letter.get(at..at + 4)?;
    let about = match rest {
        [0, 1, 0, 1] => About::V4,
        [0, 28, 0, 1] => About::V6,
        [0, 12, 0, 1] => About::Name,
        _ => About::Other,
    };
    (name.len() <= 253).then_some(Question { name, about, end: at + 4 })
}

/// How the search for a name ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Found<'a> {
    There(&'a [IpAddr]),
    Nothing,
    /// It could not be asked.
    Failed,
}

/// The most an answer has without more being agreed on.
const MOST: usize = 512;

/// The answer to `question` in `letter`.
pub fn answer(letter: &[u8], question: &Question, found: Found<'_>) -> Vec<u8> {
    let wanted = |ip: &&IpAddr| match question.about {
        About::V4 => ip.is_ipv4(),
        About::V6 => ip.is_ipv6(),
        _ => false,
    };
    let (code, all) = match found {
        Found::There(all) => (0, all),
        Found::Nothing => (3, &[][..]),
        Found::Failed => (2, &[][..]),
    };
    let mut out: Vec<u8> = letter[..question.end].into();
    // An answer; asked for recursion, which is there.
    out[2] = 0x80 | letter[2] & 1;
    out[3] = 0x80 | code;
    out[6..12].fill(0);
    let mut count = 0u16;
    for ip in all.iter().filter(wanted) {
        let mut one = Vec::from([0xc0, 12, 0, if ip.is_ipv4() { 1 } else { 28 }, 0, 1, 0, 0, 0, 60, 0]);
        match ip {
            IpAddr::V4(ip) => {
                one.push(4);
                one.extend(ip.octets());
            }
            IpAddr::V6(ip) => {
                one.push(16);
                one.extend(ip.octets());
            }
        }
        if out.len() + one.len() > MOST {
            break;
        }
        out.extend(one);
        count += 1;
    }
    out[6..8].copy_from_slice(&count.to_be_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_read_and_told() {
        let net = |text: &str| Address::Net(text.parse().unwrap());
        let four = [2, 0, 0x1f, 0x90, 10, 0, 2, 2, 0, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(address(&four), Ok(net("10.0.2.2:8080")));
        assert_eq!(told(&net("10.0.2.2:8080"), false), four);
        let six = told(&net("[fe80::1]:443"), true);
        assert_eq!((six.len(), address(&six)), (28, Ok(net("[fe80::1]:443"))));
        // One of IPv4 as a socket of IPv6 has it, and back.
        let mapped = told(&net("10.0.2.2:8080"), true);
        assert_eq!((mapped.len(), &mapped[18..24], address(&mapped)), (28, &[0xff, 0xff, 10, 0, 2, 2][..], Ok(net("10.0.2.2:8080"))));
        assert_eq!(told(&net("0.0.0.0:7"), true), told(&net("[::]:7"), true));
        assert_eq!(address(b"\x01\0/tmp/x\0rest"), Ok(Address::Unix(b"/tmp/x".to_vec())));
        assert_eq!(address(b"\x01\0\0a\0b"), Ok(Address::Unix(b"\0a\0b".to_vec())));
        assert_eq!(told(&Address::Unix(b"/x".to_vec()), false), b"\x01\0/x\0");
        assert_eq!(told(&Address::Unix(Vec::new()), false), b"\x01\0");
        assert_eq!(address(&[0; 16]), Ok(Address::Nobody));
        for (bytes, errno) in [(&four[..15], EINVAL), (&six[..23], EINVAL), (&[1u8][..], EINVAL), (&[][..], EINVAL), (&[16, 0, 0, 0][..], EAFNOSUPPORT)] {
            assert_eq!(address(bytes), Err(errno));
        }
        assert_eq!(address(&[&[1, 0][..], &[b'a'; 109]].concat()), Err(EINVAL));
    }

    /// What the GNU C library asks for `wolf.example`.
    fn asked(kind: u8) -> Vec<u8> {
        [b"\x12\x34\x01\0\0\x01\0\0\0\0\0\0\x04wolf\x07example\0\0".as_slice(), &[kind, 0, 1]].concat()
    }

    #[test]
    fn a_name_is_asked_for_and_told() {
        let letter = asked(1);
        let q = question(&letter).unwrap();
        assert_eq!((q.name.as_str(), q.about, q.is_for_wolfos()), ("wolf.example", About::V4, true));
        assert!(!Question { name: "LocalHost".into(), ..q.clone() }.is_for_wolfos() && !Question { about: About::Name, ..q.clone() }.is_for_wolfos());
        let all: [IpAddr; 3] = ["10.0.2.2".parse().unwrap(), "fe80::2".parse().unwrap(), "10.0.2.3".parse().unwrap()];
        let four = answer(&letter, &q, Found::There(&all));
        assert_eq!(four[..12], *b"\x12\x34\x81\x80\0\x01\0\x02\0\0\0\0");
        assert_eq!(four[letter.len()..letter.len() + 16], [0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 10, 0, 2, 2]);
        assert_eq!(four.len(), letter.len() + 32);
        let letter = asked(28);
        let q = question(&letter).unwrap();
        let six = answer(&letter, &q, Found::There(&all));
        assert_eq!((six[7], six.len()), (1, letter.len() + 28));
        assert_eq!(answer(&letter, &q, Found::Nothing)[3], 0x83);
        assert_eq!(answer(&letter, &q, Found::Failed)[3], 0x82);
        // As many as there is room for.
        let much = answer(&letter, &q, Found::There(&[all[1]; 40]));
        assert!(much.len() <= MOST && much.len() == letter.len() + 28 * much[7] as usize && much[7] == 17);
        // What comes after the question is not in the answer.
        let more = [&asked(1)[..], b"\0\0\x29\x05\0\0\0\0\0\0\0"].concat();
        assert_eq!(answer(&more, &question(&more).unwrap(), Found::Nothing).len(), asked(1).len());
    }

    #[test]
    fn what_is_no_question_is_none() {
        let good = asked(1);
        for length in 0..good.len() {
            assert_eq!(question(&good[..length]), None, "{length}");
        }
        let with = |at: usize, byte: u8| {
            let mut bad = good.clone();
            bad[at] = byte;
            question(&bad)
        };
        // An answer, two questions, a pointer, and a name that is none.
        assert_eq!([with(2, 0x81), with(5, 2), with(12, 0xc0), with(13, b'/'), with(13, 0)], [const { None }; 5]);
        assert_eq!([asked(12), asked(15)].map(|letter| question(&letter).unwrap().about), [About::Name, About::Other]);
        let long: Vec<u8> = [&good[..12], &[&[50][..], &[b'a'; 50]].concat().repeat(5), &[0, 0, 1, 0, 1]].concat();
        assert_eq!(question(&long), None);
    }
}
