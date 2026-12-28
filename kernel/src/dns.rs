//! DNS stub resolver messages: one query for a name's addresses, and its
//! answer (ADR-0217, ADR-0463).
//!
//! `query` writes a recursive query for one name's IPv4 or IPv6 addresses, and
//! `Answer::parse` reads the server's response to it. Like `net`, this
//! module reads and writes caller-owned buffers, touches no hardware and
//! allocates nothing; sending the query over UDP is the caller's job.
//!
//! The header flags, the size limits and the type, class and response-code
//! numbers follow FreeBSD 14.1's `arpa/nameser.h` and `ns_parse.c`
//! (`refs/freebsd-14.1/arpa-nameser.h`, `libc-nameser-ns_parse.c`); no code
//! is copied from them.
//!
//! Names are written only as letters, digits and inner hyphens, at most 63
//! bytes a label and 255 bytes on the wire. A response is refused rather
//! than guessed at: one with another id, that is not a standard-query
//! response, that was truncated, whose question is not the one asked, whose
//! records run past the message, or whose names use a label type other
//! than plain labels and pointers is an error. Every compression pointer
//! must point before every place the name has already been read from, so
//! a name is read in a bounded number of steps whatever the message holds.
//! An answer section is followed from the name asked through at most
//! `MAX_ALIASES` CNAME records; addresses of any other name are ignored.
//! The authority and additional sections are not read. Asking again, asking
//! over TCP and remembering answers are `net_stack`'s; DNSSEC is not checked.


#[cfg(test)]
#[path = "net.rs"]
mod net;

#[cfg(any(test, net_stack))]
use crate::net::Ipv6Addr;
use crate::net::{IpAddr, Ipv4Addr};

/// The fixed header (`NS_HFIXEDSZ`).
pub const HEADER: usize = 12;
/// Longest name on the wire (`NS_MAXCDNAME`).
pub const MAX_NAME: usize = 255;
/// Longest label (`NS_MAXLABEL`).
pub const MAX_LABEL: usize = 63;
/// The server port (`NS_DEFAULTPORT`).
#[cfg(any(test, net_stack))]
pub const PORT: u16 = 53;
pub const TYPE_A: u16 = 1;
pub const TYPE_CNAME: u16 = 5;
#[cfg(any(test, net_stack))]
pub const TYPE_AAAA: u16 = 28;
pub const CLASS_IN: u16 = 1;
/// Addresses an answer keeps.
pub const MAX_ADDRESSES: usize = 4;
/// CNAME records followed before the answer is refused.
pub const MAX_ALIASES: usize = 8;

const FLAG_QR: u16 = 0x8000;
const FLAG_OPCODE: u16 = 0x7800;
const FLAG_TC: u16 = 0x0200;
const FLAG_RD: u16 = 0x0100;
const FLAG_RCODE: u16 = 0x000f;
const RCODE_NXDOMAIN: u16 = 3;
/// The two high bits of a length byte that mark a pointer (`NS_CMPRSFLGS`).
const POINTER: u8 = 0xc0;
/// Type, class, TTL and data length after a record's name
/// (`NS_RRFIXEDSZ`).
const RECORD_FIXED: usize = 10;
/// Type and class after the question's name (`NS_QFIXEDSZ`).
const QUESTION_FIXED: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// A name that cannot be asked for.
    BadName,
    /// The output buffer is too small.
    NoRoom,
    /// Another query's id: not an answer to this one.
    OtherId,
    /// Not a standard-query response, or a question other than the one
    /// asked.
    NotAnswer,
    /// The server set the truncation flag; the answer needs TCP.
    TruncatedResponse,
    /// The message ends inside its header, a name or a record.
    Truncated,
    /// A compression pointer that does not point before every place the
    /// name was read from, a label type other than plain or pointer, or a
    /// name longer than `MAX_NAME`.
    BadPointer,
    /// An address of the wrong length, a CNAME whose data is not
    /// exactly one name, or more than `MAX_ALIASES` CNAMEs.
    BadRecord,
    /// The name does not exist (NXDOMAIN).
    NoSuchName,
    /// Any other response code from the server.
    ServerFailure(u8),
    /// A good response with no such address for the name asked.
    NoAddress,
}

fn be16(bytes: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([bytes[at], bytes[at + 1]])
}

fn put16(bytes: &mut [u8], at: usize, value: u16) {
    bytes[at..at + 2].copy_from_slice(&value.to_be_bytes());
}

/// A name in wire form, lowercased: labels with their length bytes and the
/// final zero.
#[derive(Clone, Copy)]
struct Name {
    bytes: [u8; MAX_NAME],
    len: usize,
}

impl PartialEq for Name {
    fn eq(&self, other: &Self) -> bool {
        self.bytes[..self.len] == other.bytes[..other.len]
    }
}

impl Name {
    /// `text` (letters, digits, inner hyphens; one trailing dot allowed).
    fn from_text(text: &str) -> Result<Self, Error> {
        let text = text.strip_suffix('.').unwrap_or(text);
        if text.is_empty() {
            return Err(Error::BadName);
        }
        let mut name = Name { bytes: [0; MAX_NAME], len: 0 };
        for label in text.split('.') {
            let bytes = label.as_bytes();
            let plain = bytes.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'-');
            if bytes.is_empty()
                || bytes.len() > MAX_LABEL
                || !plain
                || bytes[0] == b'-'
                || bytes[bytes.len() - 1] == b'-'
            {
                return Err(Error::BadName);
            }
            // The label, its length byte and the final zero must fit.
            if name.len + 1 + bytes.len() + 1 > MAX_NAME {
                return Err(Error::BadName);
            }
            name.bytes[name.len] = bytes.len() as u8;
            for (slot, byte) in name.bytes[name.len + 1..].iter_mut().zip(bytes) {
                *slot = byte.to_ascii_lowercase();
            }
            name.len += 1 + bytes.len();
        }
        name.len += 1;
        Ok(name)
    }

    /// Reads the name at `at` in `message`, following pointers. Returns it
    /// and the offset just after it where it starts.
    fn read(message: &[u8], at: usize) -> Result<(Self, usize), Error> {
        let mut name = Name { bytes: [0; MAX_NAME], len: 0 };
        let mut position = at;
        // Every pointer must point below this: it falls with each jump, so
        // the walk ends.
        let mut floor = at;
        let mut after = None;
        loop {
            let length = *message.get(position).ok_or(Error::Truncated)?;
            if length & POINTER == POINTER {
                let low = *message.get(position + 1).ok_or(Error::Truncated)?;
                let target = usize::from(length & !POINTER) << 8 | usize::from(low);
                if target >= floor {
                    return Err(Error::BadPointer);
                }
                after.get_or_insert(position + 2);
                floor = target;
                position = target;
                continue;
            }
            if length & POINTER != 0 {
                return Err(Error::BadPointer);
            }
            let length = usize::from(length);
            if name.len + 1 + length > MAX_NAME {
                return Err(Error::BadPointer);
            }
            if length == 0 {
                name.len += 1;
                return Ok((name, after.unwrap_or(position + 1)));
            }
            let label = message.get(position + 1..position + 1 + length).ok_or(Error::Truncated)?;
            name.bytes[name.len] = length as u8;
            for (slot, byte) in name.bytes[name.len + 1..].iter_mut().zip(label) {
                *slot = byte.to_ascii_lowercase();
            }
            name.len += 1 + length;
            position += 1 + length;
        }
    }
}

/// Writes a recursive query with id `id` for the addresses of `name`, whose
/// record type is `kind`.
/// Returns its length.
pub fn query(id: u16, name: &str, kind: u16, out: &mut [u8]) -> Result<usize, Error> {
    let name = Name::from_text(name)?;
    let length = HEADER + name.len + QUESTION_FIXED;
    if out.len() < length {
        return Err(Error::NoRoom);
    }
    out[..HEADER].fill(0);
    put16(out, 0, id);
    put16(out, 2, FLAG_RD);
    put16(out, 4, 1);
    out[HEADER..HEADER + name.len].copy_from_slice(&name.bytes[..name.len]);
    let at = HEADER + name.len;
    put16(out, at, kind);
    put16(out, at + 2, CLASS_IN);
    Ok(length)
}

/// The addresses a response gives for the name asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Answer {
    pub addresses: [IpAddr; MAX_ADDRESSES],
    pub count: usize,
    /// More addresses than `MAX_ADDRESSES` matched; the rest were dropped.
    pub more: bool,
    /// CNAME records followed.
    pub aliases: usize,
    /// The smallest TTL of the records used, in seconds.
    pub ttl: u32,
}

impl Answer {
    /// Reads the response to the query `id` for `name` and `asked_kind`.
    pub fn parse(id: u16, name: &str, asked_kind: u16, message: &[u8]) -> Result<Self, Error> {
        let asked = Name::from_text(name)?;
        if message.len() < HEADER {
            return Err(Error::Truncated);
        }
        if be16(message, 0) != id {
            return Err(Error::OtherId);
        }
        let flags = be16(message, 2);
        if flags & FLAG_QR == 0 || flags & FLAG_OPCODE != 0 {
            return Err(Error::NotAnswer);
        }
        if flags & FLAG_TC != 0 {
            return Err(Error::TruncatedResponse);
        }
        match flags & FLAG_RCODE {
            0 => {}
            RCODE_NXDOMAIN => return Err(Error::NoSuchName),
            code => return Err(Error::ServerFailure(code as u8)),
        }
        if be16(message, 4) != 1 {
            return Err(Error::NotAnswer);
        }
        let records = be16(message, 6);
        let (question, mut at) = Name::read(message, HEADER)?;
        let fixed = message.get(at..at + QUESTION_FIXED).ok_or(Error::Truncated)?;
        if question != asked || be16(fixed, 0) != asked_kind || be16(fixed, 2) != CLASS_IN {
            return Err(Error::NotAnswer);
        }
        at += QUESTION_FIXED;

        let mut answer =
            Answer { addresses: [IpAddr::V4(Ipv4Addr::UNSPECIFIED); MAX_ADDRESSES], count: 0, more: false, aliases: 0, ttl: u32::MAX };
        let mut current = asked;
        for _ in 0..records {
            let (owner, after) = Name::read(message, at)?;
            let fixed = message.get(after..after + RECORD_FIXED).ok_or(Error::Truncated)?;
            let kind = be16(fixed, 0);
            let class = be16(fixed, 2);
            let ttl = u32::from_be_bytes([fixed[4], fixed[5], fixed[6], fixed[7]]);
            let data_at = after + RECORD_FIXED;
            let data_end = data_at + usize::from(be16(fixed, 8));
            let data = message.get(data_at..data_end).ok_or(Error::Truncated)?;
            at = data_end;
            if class != CLASS_IN || owner != current {
                continue;
            }
            match kind {
                TYPE_CNAME => {
                    let (target, end) = Name::read(message, data_at)?;
                    if end != data_end || answer.count != 0 {
                        return Err(Error::BadRecord);
                    }
                    if answer.aliases == MAX_ALIASES {
                        return Err(Error::BadRecord);
                    }
                    answer.aliases += 1;
                    answer.ttl = answer.ttl.min(ttl);
                    current = target;
                }
                _ if kind == asked_kind => {
                    let address = match kind {
                        #[cfg(any(test, net_stack))]
                        TYPE_AAAA => IpAddr::V6(Ipv6Addr(data.try_into().map_err(|_| Error::BadRecord)?)),
                        _ => IpAddr::V4(Ipv4Addr(data.try_into().map_err(|_| Error::BadRecord)?)),
                    };
                    if answer.count == MAX_ADDRESSES {
                        answer.more = true;
                        continue;
                    }
                    answer.addresses[answer.count] = address;
                    answer.count += 1;
                    answer.ttl = answer.ttl.min(ttl);
                }
                _ => {}
            }
        }
        if answer.count == 0 {
            return Err(Error::NoAddress);
        }
        Ok(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: u16 = 0x574f;

    /// A response header with `answers` records and flags `flags`.
    fn header(id: u16, flags: u16, questions: u16, answers: u16) -> Vec<u8> {
        let mut out = vec![0u8; HEADER];
        put16(&mut out, 0, id);
        put16(&mut out, 2, flags);
        put16(&mut out, 4, questions);
        put16(&mut out, 6, answers);
        out
    }

    fn wire(text: &str) -> Vec<u8> {
        let name = Name::from_text(text).unwrap();
        name.bytes[..name.len].to_vec()
    }

    fn record(owner: &[u8], kind: u16, ttl: u32, data: &[u8]) -> Vec<u8> {
        let mut out = owner.to_vec();
        out.extend_from_slice(&kind.to_be_bytes());
        out.extend_from_slice(&CLASS_IN.to_be_bytes());
        out.extend_from_slice(&ttl.to_be_bytes());
        out.extend_from_slice(&(data.len() as u16).to_be_bytes());
        out.extend_from_slice(data);
        out
    }

    /// A response to `wolfos.test`: the question, then `records`.
    fn response(answers: u16, records: &[Vec<u8>]) -> Vec<u8> {
        let mut out = header(ID, 0x8180, 1, answers);
        out.extend_from_slice(&wire("wolfos.test"));
        out.extend_from_slice(&[0, 1, 0, 1]);
        for record in records {
            out.extend_from_slice(record);
        }
        out
    }

    /// A pointer to the question's name.
    const QNAME: [u8; 2] = [0xc0, 12];

    #[test]
    fn query_is_one_recursive_question_for_a() {
        let mut out = [0xaau8; 64];
        let length = query(ID, "WolfOS.Test.", TYPE_A, &mut out).unwrap();
        let mut want = vec![0x57, 0x4f, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0];
        want.extend_from_slice(b"\x06wolfos\x04test\x00");
        want.extend_from_slice(&[0, 1, 0, 1]);
        assert_eq!(&out[..length], &want[..]);
        let mut short = [0u8; 28];
        assert_eq!(query(ID, "wolfos.test", TYPE_A, &mut short), Err(Error::NoRoom));
        assert_eq!(query(ID, "wolfos.test", TYPE_A, &mut out[..29]), Ok(29));
    }

    #[test]
    fn names_that_cannot_be_asked_are_refused() {
        let mut out = [0u8; 600];
        let long_label = "a".repeat(MAX_LABEL + 1);
        let label = "a".repeat(MAX_LABEL);
        // 4 labels of 63: 4 * 64 + 1 = 257 bytes on the wire.
        let too_long = [label.as_str(); 4].join(".");
        // 3 labels of 63 and one of 61: 3 * 64 + 62 + 1 = 255.
        let longest = format!("{label}.{label}.{label}.{}", "b".repeat(61));
        let one_over = format!("{label}.{label}.{label}.{}", "b".repeat(62));
        for bad in ["", ".", "a..b", ".a", "a b", "a_b", "-a", "a-", "é.test", &long_label, &too_long, &one_over] {
            assert_eq!(query(ID, bad, TYPE_A, &mut out), Err(Error::BadName), "{bad:?}");
        }
        assert_eq!(query(ID, &longest, TYPE_A, &mut out), Ok(HEADER + MAX_NAME + 4));
        assert_eq!(query(ID, &label, TYPE_A, &mut out), Ok(HEADER + 65 + 4));
        assert!(query(ID, "a-1.b2", TYPE_A, &mut out).is_ok());
    }

    #[test]
    fn a_plain_answer() {
        let message = response(1, &[record(&QNAME, TYPE_A, 300, &[192, 0, 2, 1])]);
        let answer = Answer::parse(ID, "wolfos.test", TYPE_A, &message).unwrap();
        assert_eq!(answer.count, 1);
        assert_eq!(answer.addresses[0], Ipv4Addr([192, 0, 2, 1]).into());
        assert_eq!((answer.more, answer.aliases, answer.ttl), (false, 0, 300));
        // Case does not matter on either side.
        assert!(Answer::parse(ID, "WOLFOS.test.", TYPE_A, &message).is_ok());
    }

    #[test]
    fn ipv6_addresses_are_asked_for_and_read() {
        let mut out = [0; 64];
        let length = query(ID, "wolfos.test", TYPE_AAAA, &mut out).unwrap();
        assert_eq!(out[length - 4..length], [0, 28, 0, 1]);
        let ip: [u8; 16] = core::array::from_fn(|n| n as u8 + 1);
        let mut message = response(2, &[record(&QNAME, TYPE_A, 300, &[192, 0, 2, 1]), record(&QNAME, TYPE_AAAA, 60, &ip)]);
        assert_eq!(Answer::parse(ID, "wolfos.test", TYPE_AAAA, &message), Err(Error::NotAnswer), "to another question");
        let kind = HEADER + wire("wolfos.test").len();
        put16(&mut message, kind, TYPE_AAAA);
        let answer = Answer::parse(ID, "wolfos.test", TYPE_AAAA, &message).unwrap();
        assert_eq!((answer.count, answer.addresses[0], answer.ttl), (1, Ipv6Addr(ip).into(), 60));
        let mut short = response(1, &[record(&QNAME, TYPE_AAAA, 60, &ip[..15])]);
        put16(&mut short, kind, TYPE_AAAA);
        assert_eq!(Answer::parse(ID, "wolfos.test", TYPE_AAAA, &short), Err(Error::BadRecord));
    }

    #[test]
    fn an_alias_chain_with_compression() {
        // wolfos.test CNAME host.wolfos.test (label + pointer to the
        // question), host.wolfos.test A twice, with a record for another
        // name between them.
        let mut target = b"\x04host".to_vec();
        target.extend_from_slice(&QNAME);
        let alias_at = HEADER + wire("wolfos.test").len() + 4 + QNAME.len() + RECORD_FIXED;
        let to_alias = [0xc0, alias_at as u8];
        let message = response(
            4,
            &[
                record(&QNAME, TYPE_CNAME, 100, &target),
                record(&to_alias, TYPE_A, 300, &[192, 0, 2, 10]),
                record(&wire("other.test"), TYPE_A, 5, &[198, 51, 100, 1]),
                record(&to_alias, TYPE_A, 400, &[192, 0, 2, 11]),
            ],
        );
        let answer = Answer::parse(ID, "wolfos.test", TYPE_A, &message).unwrap();
        assert_eq!(answer.count, 2);
        assert_eq!(&answer.addresses[..2], &[Ipv4Addr([192, 0, 2, 10]).into(), Ipv4Addr([192, 0, 2, 11]).into()]);
        assert_eq!((answer.aliases, answer.ttl), (1, 100));
        // An A for the name asked, after it was found to be an alias, is
        // not the canonical name's.
        let message = response(
            2,
            &[record(&QNAME, TYPE_CNAME, 600, &target), record(&QNAME, TYPE_A, 300, &[192, 0, 2, 1])],
        );
        assert_eq!(Answer::parse(ID, "wolfos.test", TYPE_A, &message), Err(Error::NoAddress));
    }

    #[test]
    fn extra_addresses_are_counted_not_kept() {
        let records: Vec<_> = (1..=6).map(|n| record(&QNAME, TYPE_A, 60, &[192, 0, 2, n])).collect();
        let answer = Answer::parse(ID, "wolfos.test", TYPE_A, &response(6, &records)).unwrap();
        assert_eq!(answer.count, MAX_ADDRESSES);
        assert!(answer.more);
        assert_eq!(answer.addresses[3], Ipv4Addr([192, 0, 2, 4]).into());
    }

    #[test]
    fn header_and_question_must_match_the_query() {
        let good = response(1, &[record(&QNAME, TYPE_A, 300, &[192, 0, 2, 1])]);
        let parse = |message: &[u8]| Answer::parse(ID, "wolfos.test", TYPE_A, message);
        let with = |at: usize, value: u16| {
            let mut message = good.clone();
            put16(&mut message, at, value);
            message
        };
        assert_eq!(parse(&with(0, ID + 1)), Err(Error::OtherId));
        assert_eq!(parse(&with(2, 0x0180)), Err(Error::NotAnswer));
        assert_eq!(parse(&with(2, 0x8980)), Err(Error::NotAnswer));
        assert_eq!(parse(&with(2, 0x8380)), Err(Error::TruncatedResponse));
        assert_eq!(parse(&with(2, 0x8183)), Err(Error::NoSuchName));
        assert_eq!(parse(&with(2, 0x8182)), Err(Error::ServerFailure(2)));
        assert_eq!(parse(&with(2, 0x8185)), Err(Error::ServerFailure(5)));
        assert_eq!(parse(&with(4, 0)), Err(Error::NotAnswer));
        assert_eq!(parse(&with(4, 2)), Err(Error::NotAnswer));
        let question_end = HEADER + wire("wolfos.test").len();
        assert_eq!(parse(&with(question_end, TYPE_CNAME)), Err(Error::NotAnswer));
        assert_eq!(parse(&with(question_end + 2, 3)), Err(Error::NotAnswer));
        assert_eq!(Answer::parse(ID, "wolfos.tesu", TYPE_A, &good), Err(Error::NotAnswer));
        assert_eq!(Answer::parse(ID, "olfos.test", TYPE_A, &good), Err(Error::NotAnswer));
        assert_eq!(Answer::parse(ID, "", TYPE_A, &good), Err(Error::BadName));
        // No answer records at all.
        assert_eq!(parse(&response(0, &[])), Err(Error::NoAddress));
    }

    #[test]
    fn every_cut_is_an_error_not_a_panic() {
        let mut target = b"\x04host".to_vec();
        target.extend_from_slice(&QNAME);
        let message = response(
            2,
            &[record(&QNAME, TYPE_CNAME, 600, &target), record(&target, TYPE_A, 300, &[192, 0, 2, 10])],
        );
        assert!(Answer::parse(ID, "wolfos.test", TYPE_A, &message).is_ok());
        for cut in 0..message.len() {
            assert_eq!(Answer::parse(ID, "wolfos.test", TYPE_A, &message[..cut]), Err(Error::Truncated), "cut {cut}");
        }
    }

    #[test]
    fn pointers_must_point_backwards_past_everything_read() {
        let parse = |message: &[u8]| Answer::parse(ID, "wolfos.test", TYPE_A, message);
        // A pointer to itself, forwards, and out of the message.
        for pointer in [[0xc0, 29], [0xc0, 40], [0xc0, 0xff], [0xff, 0xff]] {
            let message = response(1, &[record(&pointer, TYPE_A, 1, &[1, 2, 3, 4])]);
            assert_eq!(parse(&message), Err(Error::BadPointer), "{pointer:?}");
        }
        // A loop: a label, then a pointer back to that label.
        let mut message = response(1, &[]);
        let at = message.len();
        message.extend_from_slice(&[1, b'x', 0xc0, at as u8]);
        message.extend_from_slice(&record(&[], TYPE_A, 1, &[1, 2, 3, 4])[..]);
        assert_eq!(parse(&message), Err(Error::BadPointer));
        // Two pointers bouncing between each other.
        let mut message = response(1, &[]);
        let at = message.len();
        message.extend_from_slice(&[0xc0, (at + 2) as u8, 0xc0, at as u8]);
        assert_eq!(parse(&message), Err(Error::BadPointer));
        // Two pointers bouncing between each other, both before the owner:
        // each jump must go below the last, not only below the start.
        // The pointers sit in a skipped record's data; the next record's
        // owner points at the first.
        let data_at = HEADER + wire("wolfos.test").len() + 4 + QNAME.len() + RECORD_FIXED;
        let bounce = [0xc0, (data_at + 2) as u8, 0xc0, data_at as u8];
        let message = response(
            2,
            &[record(&QNAME, 16, 1, &bounce), record(&[0xc0, data_at as u8], TYPE_A, 1, &[1, 2, 3, 4])],
        );
        assert_eq!(parse(&message), Err(Error::BadPointer));
        // Extended label types (0x40, 0x80) are refused.
        for kind in [0x41u8, 0x80] {
            let message = response(1, &[record(&[kind, 0], TYPE_A, 1, &[1, 2, 3, 4])]);
            assert_eq!(parse(&message), Err(Error::BadPointer), "{kind:#x}");
        }
        // A question name in the header refers to nothing before it.
        let mut message = header(ID, 0x8180, 1, 0);
        message.extend_from_slice(&[0xc0, 0]);
        assert_eq!(parse(&message), Err(Error::BadPointer));
    }

    #[test]
    fn a_name_longer_than_the_limit_is_refused() {
        // Labels of 63 chained by pointers to make 64 + 64 + 64 + 64 + 1.
        let label = [&[63u8][..], &[b'a'; 63][..]].concat();
        let mut message = response(1, &[]);
        let first = message.len();
        message.extend_from_slice(&label);
        message.push(0);
        let second = message.len();
        message.extend_from_slice(&label);
        message.extend_from_slice(&[0xc0, first as u8]);
        let third = message.len();
        message.extend_from_slice(&label);
        message.extend_from_slice(&[0xc0, second as u8]);
        let fourth = message.len();
        message.extend_from_slice(&label);
        message.extend_from_slice(&[0xc0, third as u8]);
        let owner_at = message.len();
        // Counting from the owner: four labels and the end are 257 bytes.
        message.extend_from_slice(&[0xc0, fourth as u8]);
        message.extend_from_slice(&record(&[], TYPE_A, 1, &[1, 2, 3, 4])[..]);
        put16(&mut message, 6, 0);
        // Answer count 0 skips the record; read the name directly instead.
        assert_eq!(Name::read(&message, owner_at).err(), Some(Error::BadPointer));
        // Three labels reached through pointers are fine: 193 + 1 bytes.
        let (name, end) = Name::read(&message, third).unwrap();
        assert_eq!((name.len, end), (3 * 64 + 1, third + 66));
    }

    #[test]
    fn bad_records_are_refused() {
        let parse = |message: &[u8]| Answer::parse(ID, "wolfos.test", TYPE_A, message);
        let short_a = response(1, &[record(&QNAME, TYPE_A, 1, &[1, 2, 3])]);
        assert_eq!(parse(&short_a), Err(Error::BadRecord));
        let long_a = response(1, &[record(&QNAME, TYPE_A, 1, &[1, 2, 3, 4, 5])]);
        assert_eq!(parse(&long_a), Err(Error::BadRecord));
        // A CNAME with bytes after its name.
        let mut target = wire("host.test");
        target.push(0);
        assert_eq!(parse(&response(1, &[record(&QNAME, TYPE_CNAME, 1, &target)])), Err(Error::BadRecord));
        // A CNAME after an address for the same name.
        let message = response(
            2,
            &[record(&QNAME, TYPE_A, 1, &[1, 2, 3, 4]), record(&QNAME, TYPE_CNAME, 1, &wire("host.test"))],
        );
        assert_eq!(parse(&message), Err(Error::BadRecord));
        // Records of another class, or another type, are skipped.
        let mut other_class = record(&QNAME, TYPE_A, 1, &[9, 9, 9, 9]);
        other_class[QNAME.len() + 3] = 3;
        let skipped = response(
            3,
            &[other_class, record(&QNAME, 16, 1, b"\x02hi"), record(&QNAME, TYPE_A, 7, &[1, 2, 3, 4])],
        );
        let answer = parse(&skipped).unwrap();
        assert_eq!((answer.count, answer.addresses[0], answer.ttl), (1, Ipv4Addr([1, 2, 3, 4]).into(), 7));
    }

    #[test]
    fn alias_chains_are_bounded() {
        // a0.test -> a1.test -> ... ; MAX_ALIASES links are followed, one
        // more is refused.
        let chain = |links: usize| {
            let mut out = header(ID, 0x8180, 1, links as u16 + 1);
            out.extend_from_slice(&wire("a0.test"));
            out.extend_from_slice(&[0, 1, 0, 1]);
            for n in 0..links {
                out.extend_from_slice(&record(&wire(&format!("a{n}.test")), TYPE_CNAME, 1, &wire(&format!("a{}.test", n + 1))));
            }
            out.extend_from_slice(&record(&wire(&format!("a{links}.test")), TYPE_A, 1, &[1, 2, 3, 4]));
            out
        };
        let answer = Answer::parse(ID, "a0.test", TYPE_A, &chain(MAX_ALIASES)).unwrap();
        assert_eq!(answer.aliases, MAX_ALIASES);
        assert_eq!(Answer::parse(ID, "a0.test", TYPE_A, &chain(MAX_ALIASES + 1)), Err(Error::BadRecord));
    }

    #[test]
    fn random_messages_never_panic() {
        let base = response(1, &[record(&QNAME, TYPE_A, 300, &[192, 0, 2, 1])]);
        let mut seed: u64 = 0x5746_4f53;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize
        };
        for _ in 0..20_000 {
            let mut message = base.clone();
            for _ in 0..1 + next() % 4 {
                let at = next() % message.len();
                message[at] = next() as u8;
            }
            let _ = Answer::parse(ID, "wolfos.test", TYPE_A, &message);
            let cut = next() % (message.len() + 1);
            let _ = Answer::parse(ID, "wolfos.test", TYPE_A, &message[..cut]);
        }
    }
}
