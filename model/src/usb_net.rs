//! Networks over USB (ADR-0548): Ethernet adapters and telephones that share
//! their connection. Which of a device's interfaces are one, and how Ethernet
//! frames are put into transfers and found in them again.
//!
//! - CDC ECM (USB CDC Subclass for Ethernet 1.2): a transfer is a frame.
//! - CDC NCM (1.0): a transfer is a block with a table of frames.
//! - RNDIS (MS-RNDIS), which Android uses: each frame has a header, and the
//!   device is asked and told in messages.
//!
//! What the device says is not trusted: a place outside a transfer is refused.

use core::ops::Range;

/// The largest frame, without its checksum.
pub const FRAME: usize = 1514;
/// The transfer each buffer takes, and what a device is told to keep to.
pub const TRANSFER: usize = 4096;
/// The most that `pack` puts before and behind a frame.
pub const AROUND: usize = 96;
/// Frames taken from one transfer at most: a table may name itself.
const FRAMES: u8 = 64;

const INTERFACE: u8 = 4;
const ENDPOINT: u8 = 5;
const COMPANION: u8 = 0x30;
const FUNCTIONAL: u8 = 0x24;
const UNION: u8 = 6;
const ETHERNET: u8 = 0x0f;
const DATA: u8 = 0x0a;

#[derive(Clone, Copy, Debug, Eq, PartialEq, PartialOrd, Ord)]
pub enum Protocol {
    Rndis,
    Ecm,
    Ncm,
}

impl Protocol {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Rndis => "rndis",
            Self::Ecm => "ecm",
            Self::Ncm => "ncm",
        }
    }

    const fn of(class: (u8, u8, u8)) -> Option<Self> {
        match class {
            (2, 6, _) => Some(Self::Ecm),
            (2, 0x0d, _) => Some(Self::Ncm),
            // Microsoft's, Android's, and the one of the class "miscellaneous".
            (2, 2, 0xff) | (0xe0, 1, 3) | (0xef, 4, 1) => Some(Self::Rndis),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Endpoint {
    pub address: u8,
    pub max_packet: u16,
    pub burst: u8,
    pub interval: u8,
}

/// The network of one of a device's configurations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Function {
    pub protocol: Protocol,
    pub configuration: u8,
    pub control: u8,
    pub data: u8,
    /// The setting of `data` that has the endpoints.
    pub alternate: u8,
    pub input: Endpoint,
    pub output: Endpoint,
    /// Where it tells of its cable.
    pub notices: Option<Endpoint>,
    /// The string that is its address; 0 for RNDIS, which is asked.
    pub address: u8,
}

fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at.checked_add(2)?)?.try_into().ok()?))
}
fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// A configuration's descriptors, one after the other; ends at one that does
/// not fit.
fn descriptors(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = bytes;
    core::iter::from_fn(move || {
        let length = usize::from(*rest.first()?);
        let one = rest.get(..length).filter(|one| one.len() >= 2)?;
        rest = &rest[length..];
        Some(one)
    })
}

/// The first network in a configuration, if there is one that can be used.
pub fn parse(configuration: &[u8]) -> Option<Function> {
    let value = *configuration.get(5)?;
    let mut at = 0;
    for one in descriptors(configuration) {
        if one[1] == INTERFACE && one.len() >= 9
            && let Some(protocol) = Protocol::of((one[5], one[6], one[7]))
            && let Some(function) = function(protocol, value, one[2], &configuration[at..])
        {
            return Some(function);
        }
        at += one.len();
    }
    None
}

/// The one whose control interface `rest` begins with.
fn function(protocol: Protocol, configuration: u8, control: u8, rest: &[u8]) -> Option<Function> {
    // Without a union the data are in the next interface.
    let (mut data, mut address, mut notices) = (control.checked_add(1)?, 0, None);
    let mut setting = None;
    let (mut input, mut output, mut newest): (Option<Endpoint>, Option<Endpoint>, _) = (None, None, None);
    for one in descriptors(rest) {
        match one[1] {
            INTERFACE if one.len() >= 9 => {
                // The setting before this one had both.
                if input.is_some() && output.is_some() {
                    break;
                }
                (input, output, newest) = (None, None, None);
                setting = Some((one[2], one[3], one[5]));
            }
            FUNCTIONAL if matches!(setting, Some((interface, 0, _)) if interface == control) => match one.get(2) {
                Some(&UNION) if one.len() >= 5 => data = one[4],
                Some(&ETHERNET) if one.len() >= 13 => address = one[3],
                _ => {}
            },
            ENDPOINT if one.len() >= 7 => {
                let endpoint = Endpoint { address: one[2], max_packet: le16(one, 4)? & 0x7ff, burst: 0, interval: one[6] };
                newest = None;
                match (setting, one[3] & 3) {
                    (Some((interface, 0, _)), 3) if interface == control && endpoint.address & 0x80 != 0 => {
                        notices = notices.or(Some(endpoint));
                    }
                    (Some((interface, _, DATA)), 2) if interface == data && endpoint.max_packet != 0 => {
                        let inbound = endpoint.address & 0x80 != 0;
                        let place = if inbound { &mut input } else { &mut output };
                        *place = Some(endpoint);
                        newest = Some(inbound);
                    }
                    _ => {}
                }
            }
            COMPANION if one.len() >= 6 => {
                let endpoint = match newest.take() {
                    Some(true) => input.as_mut(),
                    Some(false) => output.as_mut(),
                    None => None,
                };
                if let Some(endpoint) = endpoint {
                    endpoint.burst = one[2].min(15);
                }
            }
            _ => {}
        }
    }
    let (interface, alternate, _) = setting?;
    // The loop may have ended with the interface after it.
    let alternate = if interface == data { alternate } else { settings_of(rest, data)? };
    let function = Function { protocol, configuration, control, data, alternate, input: input?, output: output?, notices, address };
    // Only RNDIS says its address when it is asked.
    (protocol == Protocol::Rndis || address != 0).then_some(function)
}

/// The first setting of `interface` with two endpoints.
fn settings_of(rest: &[u8], interface: u8) -> Option<u8> {
    descriptors(rest).find(|one| one[1] == INTERFACE && one.len() >= 9 && one[2] == interface && one[4] >= 2).map(|one| one[3])
}

/// The address a string descriptor spells: twelve hexadecimal digits.
pub fn address(string: &[u8]) -> Option<[u8; 6]> {
    let digits = string.get(2..26)?;
    let mut address = [0; 6];
    for (n, unit) in digits.chunks_exact(2).enumerate() {
        let digit = char::from_u32(u32::from(u16::from_le_bytes([unit[0], unit[1]])))?.to_digit(16)?;
        address[n / 2] = address[n / 2] << 4 | digit as u8;
    }
    own(address)
}

/// An address one machine can have.
fn own(address: [u8; 6]) -> Option<[u8; 6]> {
    (address[0] & 1 == 0 && address != [0; 6]).then_some(address)
}

/// What a notice says of the cable (CDC 1.2, 6.3), if that is what it is about.
pub fn cable(notice: &[u8]) -> Option<bool> {
    match notice {
        [0xa1, 0, value, 0, ..] if notice.len() >= 8 => Some(*value != 0),
        _ => None,
    }
}

/// Where `next` goes on in a transfer.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Cursor {
    /// The table, or the message.
    at: usize,
    entry: usize,
    taken: u8,
}

/// The next frame in a transfer. None at its end, or where it is wrong.
pub fn next(protocol: Protocol, transfer: &[u8], cursor: &mut Cursor) -> Option<Range<usize>> {
    if cursor.taken == FRAMES {
        return None;
    }
    let found = match protocol {
        Protocol::Ecm => (cursor.taken == 0).then_some(0..transfer.len()),
        Protocol::Ncm => next_of_block(transfer, cursor),
        Protocol::Rndis => next_message(transfer, cursor),
    };
    cursor.taken = if found.is_some() { cursor.taken + 1 } else { FRAMES };
    // Shorter than its own header, longer than any: nothing of it is used.
    let frame = found?;
    if (14..=FRAME).contains(&frame.len()) { Some(frame) } else { next(protocol, transfer, cursor) }
}

/// NCM 1.0, 3: the block's header, then tables of 16-bit places and lengths.
fn next_of_block(block: &[u8], cursor: &mut Cursor) -> Option<Range<usize>> {
    if cursor.at == 0 {
        if block.get(..4)? != b"NCMH" || le16(block, 4)? != 12 {
            return None;
        }
        cursor.at = le16(block, 10)?.into();
    }
    // A length of 0 stands for "up to the transfer's end".
    let block = match usize::from(le16(block, 8)?) {
        0 => block,
        length => block.get(..length)?,
    };
    loop {
        let table = block.get(cursor.at..).filter(|_| cursor.at >= 12)?;
        let length = usize::from(le16(table, 4)?);
        if table.get(..4)? != b"NCM0" || length < 16 {
            return None;
        }
        let table = table.get(..length)?;
        let entry = 8 + 4 * cursor.entry;
        cursor.entry += 1;
        match (le16(table, entry), le16(table, entry + 2)) {
            (Some(at @ 1..), Some(length @ 1..)) => {
                let frame = usize::from(at)..usize::from(at) + usize::from(length);
                return block.get(frame.clone()).map(|_| frame);
            }
            // This table is over; the next, which has to be behind it.
            _ => {
                let next = usize::from(le16(table, 6)?);
                if next <= cursor.at {
                    return None;
                }
                (cursor.at, cursor.entry) = (next, 0);
            }
        }
    }
}

const PACKET: u32 = 1;
const PACKET_HEADER: usize = 44;

fn next_message(transfer: &[u8], cursor: &mut Cursor) -> Option<Range<usize>> {
    let message = transfer.get(cursor.at..)?;
    let length = le32(message, 4)? as usize;
    if le32(message, 0)? != PACKET || length < PACKET_HEADER {
        return None;
    }
    let message = message.get(..length)?;
    // Counted from behind the first two words.
    let from = (le32(message, 8)? as usize).checked_add(8)?;
    let to = from.checked_add(le32(message, 12)? as usize)?;
    message.get(from..to)?;
    let begin = cursor.at;
    cursor.at += length;
    Some(begin + from..begin + to)
}

/// How a device wants the blocks it is sent (NCM 1.0, 6.2.1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Blocks {
    /// The most it takes in one.
    most: u32,
    divisor: u16,
    remainder: u16,
    alignment: u16,
    /// Whether it also has blocks of 32 bits, and has to be told.
    pub wide: bool,
}

impl Blocks {
    pub const BYTES: u16 = 28;

    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let formats = le16(bytes, 2)?;
        let blocks = Self {
            most: le32(bytes, 16)?, divisor: le16(bytes, 20)?.max(1), remainder: le16(bytes, 22)?,
            alignment: le16(bytes, 24)?.max(4), wide: formats & 2 != 0,
        };
        let fits = formats & 1 != 0 && blocks.most >= 2048 && blocks.alignment.is_power_of_two()
            && blocks.alignment <= 64 && blocks.divisor <= 64 && blocks.remainder < blocks.divisor;
        fits.then_some(blocks)
    }
}

/// How frames go out to a device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Packing {
    Ecm,
    Ncm(Blocks),
    /// Its messages' length is a multiple of this.
    Rndis { alignment: usize },
}

/// Put `frame` into `out` as one transfer; how long that is. Never a multiple
/// of the endpoint's packets, so that a short one always ends it.
pub fn pack(packing: Packing, max_packet: u16, sequence: u16, frame: &[u8], out: &mut [u8]) -> Option<usize> {
    let put16 = |out: &mut [u8], at: usize, value: usize| out[at..at + 2].copy_from_slice(&(value as u16).to_le_bytes());
    let put32 = |out: &mut [u8], at: usize, value: usize| out[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
    if !(14..=FRAME).contains(&frame.len()) || max_packet == 0 {
        return None;
    }
    // A byte behind a frame is as what fills short ones up: no one looks at it.
    let odd = |length: usize| length + usize::from(length.is_multiple_of(max_packet.into()));
    let out = out.get_mut(..TRANSFER)?;
    let (at, length) = match packing {
        Packing::Ecm => (0, odd(frame.len())),
        Packing::Ncm(blocks) => {
            let (divisor, remainder) = (usize::from(blocks.divisor), usize::from(blocks.remainder));
            let table = 12usize.next_multiple_of(blocks.alignment.into());
            let behind = table + 16;
            let at = behind + (remainder + divisor - behind % divisor) % divisor;
            let length = odd(at + frame.len());
            if length > blocks.most as usize {
                return None;
            }
            out[..at].fill(0);
            out[..4].copy_from_slice(b"NCMH");
            put16(out, 4, 12);
            put16(out, 6, sequence.into());
            put16(out, 8, length);
            put16(out, 10, table);
            out[table..table + 4].copy_from_slice(b"NCM0");
            put16(out, table + 4, 16);
            put16(out, table + 8, at);
            put16(out, table + 10, frame.len());
            (at, length)
        }
        Packing::Rndis { alignment } => {
            let whole = (PACKET_HEADER + frame.len()).next_multiple_of(alignment.clamp(1, 64));
            out[..PACKET_HEADER].fill(0);
            put32(out, 0, PACKET as usize);
            put32(out, 4, whole);
            put32(out, 8, PACKET_HEADER - 8);
            put32(out, 12, frame.len());
            (PACKET_HEADER, odd(whole))
        }
    };
    out[at..at + frame.len()].copy_from_slice(frame);
    out[at + frame.len()..length].fill(0);
    Some(length)
}

/// The messages RNDIS is asked and told in.
pub mod rndis {
    use super::{TRANSFER, le32, own};

    const INITIALIZE: u32 = 2;
    const QUERY: u32 = 4;
    const SET: u32 = 5;
    const INDICATE: u32 = 7;
    const KEEP_ALIVE: u32 = 8;
    const DONE: u32 = 0x8000_0000;
    /// 802_3_PERMANENT_ADDRESS and GEN_CURRENT_PACKET_FILTER.
    const ADDRESS: u32 = 0x0101_0101;
    const FILTER: u32 = 0x0001_010e;
    /// Frames for it, for all, and for groups.
    const WANTED: u32 = 0xf;

    /// The most a request or an answer takes here.
    pub const BYTES: usize = 256;

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Ask {
        Begin,
        Address,
        Listen,
        /// The answer to the device's own question whether anybody is there.
        Here(u32),
    }

    fn words<const N: usize>(words: [u32; N], out: &mut [u8; BYTES]) -> usize {
        for (n, word) in words.into_iter().enumerate() {
            out[4 * n..4 * n + 4].copy_from_slice(&word.to_le_bytes());
        }
        4 * N
    }

    /// Write a request with this number; its length.
    pub fn ask(what: Ask, number: u32, out: &mut [u8; BYTES]) -> usize {
        match what {
            Ask::Begin => words([INITIALIZE, 24, number, 1, 0, TRANSFER as u32], out),
            // Some devices want room for the answer in the question.
            Ask::Address => words([QUERY, 76, number, ADDRESS, 48, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], out),
            Ask::Listen => words([SET, 32, number, FILTER, 4, 20, 0, WANTED], out),
            Ask::Here(theirs) => words([DONE | KEEP_ALIVE, 16, theirs, 0], out),
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Heard {
        /// What a message's length has to be a multiple of.
        Began { alignment: usize },
        Address([u8; 6]),
        Listens,
        Cable(bool),
        Asks(u32),
        /// Nothing yet, or something else.
        Nothing,
        Refused,
    }

    /// What an answer says to `asked`, number `number`.
    pub fn heard(asked: Option<(Ask, u32)>, answer: &[u8]) -> Heard {
        parse(asked, answer).unwrap_or(Heard::Nothing)
    }

    fn parse(asked: Option<(Ask, u32)>, answer: &[u8]) -> Option<Heard> {
        let (kind, length) = (le32(answer, 0)?, le32(answer, 4)? as usize);
        let answer = answer.get(..length)?;
        match kind {
            INDICATE => {
                return match le32(answer, 8)? {
                    0x4001_000b => Some(Heard::Cable(true)),
                    0x4001_000c => Some(Heard::Cable(false)),
                    _ => None,
                };
            }
            KEEP_ALIVE => return Some(Heard::Asks(le32(answer, 8)?)),
            _ => {}
        }
        let (asked, number) = asked?;
        let expected = match asked {
            Ask::Begin => INITIALIZE,
            Ask::Address => QUERY,
            Ask::Listen => SET,
            Ask::Here(_) => return None,
        };
        // An old answer is none to this.
        if kind != DONE | expected || le32(answer, 8)? != number {
            return None;
        }
        if le32(answer, 12)? != 0 {
            return Some(Heard::Refused);
        }
        Some(match asked {
            Ask::Begin => {
                // Two to the power of what it says; more than 64 is nobody's.
                let power = le32(answer, 40)?;
                let ethernet = le32(answer, 28)? == 0;
                if ethernet && power <= 6 { Heard::Began { alignment: 1 << power } } else { Heard::Refused }
            }
            Ask::Address => {
                let at = (le32(answer, 20)? as usize).checked_add(8)?;
                let address = answer.get(at..at.checked_add(6)?).filter(|_| le32(answer, 16) == Some(6));
                address.and_then(|address| own(address.try_into().ok()?)).map_or(Heard::Refused, Heard::Address)
            }
            _ => Heard::Listens,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{rndis::{Ask, BYTES, Heard, ask, heard}, *};
    use std::{vec, vec::Vec};

    fn interface(number: u8, alternate: u8, endpoints: u8, class: [u8; 3]) -> Vec<u8> {
        [&[9, 4, number, alternate, endpoints][..], &class, &[0]].concat()
    }
    fn endpoint(address: u8, kind: u8, packet: u16) -> Vec<u8> {
        vec![7, 5, address, kind, packet as u8, (packet >> 8) as u8, 9]
    }
    fn configuration(value: u8, parts: &[Vec<u8>]) -> Vec<u8> {
        let body = parts.concat();
        let total = (body.len() + 9) as u16;
        [&[9, 2, total as u8, (total >> 8) as u8, 2, value, 0, 0x80, 50][..], &body].concat()
    }
    fn functional(control: u8, data: u8, string: u8) -> Vec<u8> {
        [&[5, 0x24, 0, 0x10, 1, 5, 0x24, 6, control, data, 13, 0x24, 0x0f, string][..], &[0, 0, 0, 0, 0xea, 5, 0, 0, 0]].concat()
    }

    /// As QEMU's `usb-net` says it in its two configurations.
    fn ecm() -> Vec<u8> {
        configuration(1, &[
            interface(0, 0, 1, [2, 6, 0]), functional(0, 1, 9), endpoint(0x81, 3, 16),
            interface(1, 0, 0, [10, 0, 0]), interface(1, 1, 2, [10, 0, 0]), endpoint(0x82, 2, 64), endpoint(2, 2, 64),
        ])
    }
    fn microsoft() -> Vec<u8> {
        configuration(2, &[
            interface(0, 0, 1, [2, 2, 0xff]), vec![5, 0x24, 0, 0x10, 1, 5, 0x24, 1, 0, 1, 4, 0x24, 2, 0, 5, 0x24, 6, 0, 1], endpoint(0x81, 3, 16),
            interface(1, 0, 2, [10, 0, 0]), endpoint(0x82, 2, 64), endpoint(2, 2, 64),
        ])
    }

    #[test]
    fn the_network_among_a_devices_interfaces_is_found() {
        let found = parse(&ecm()).unwrap();
        assert_eq!((found.protocol, found.configuration, found.control, found.data, found.alternate, found.address), (Protocol::Ecm, 1, 0, 1, 1, 9));
        assert_eq!((found.input.address, found.output.address, found.notices.unwrap().address, found.input.max_packet), (0x82, 2, 0x81, 64));
        let found = parse(&microsoft()).unwrap();
        assert_eq!((found.protocol, found.configuration, found.data, found.alternate, found.address), (Protocol::Rndis, 2, 1, 0, 0));
        // A telephone: something else first, SuperSpeed, and its debugger behind it.
        let phone = |class| configuration(1, &[
            interface(0, 0, 1, [6, 1, 1]), endpoint(0x81, 2, 512),
            vec![8, 11, 1, 2, 0xe0, 1, 3, 0], interface(1, 0, 1, class), functional(1, 2, 7), endpoint(0x83, 3, 16),
            interface(2, 0, 0, [10, 0, 1]), interface(2, 1, 2, [10, 0, 1]), endpoint(0x84, 2, 1024), vec![6, 0x30, 3, 0, 0, 0],
            endpoint(4, 2, 1024), vec![6, 0x30, 40, 0, 0, 0],
            interface(3, 0, 2, [0xff, 0x42, 1]), endpoint(5, 2, 1024), endpoint(0x85, 2, 1024),
        ]);
        let found = parse(&phone([2, 13, 0])).unwrap();
        assert_eq!((found.protocol, found.control, found.data, found.alternate), (Protocol::Ncm, 1, 2, 1));
        assert_eq!((found.input.address, found.input.burst, found.output.address, found.output.burst), (0x84, 3, 4, 15));
        assert_eq!(parse(&phone([0xe0, 1, 3])).unwrap().protocol, Protocol::Rndis);
        assert_eq!(parse(&phone([2, 2, 1])), None, "a modem");
        assert!(Protocol::Ncm > Protocol::Ecm && Protocol::Ecm > Protocol::Rndis);
    }

    #[test]
    fn a_configuration_that_is_cut_or_lies_is_no_network() {
        for whole in [ecm(), microsoft()] {
            for length in 0..whole.len() {
                assert!(parse(&whole[..length]).is_none(), "{length}");
                for wrong in [0, 1, 0xff] {
                    let mut other = whole.clone();
                    other[length] = wrong;
                    if let Some(found) = parse(&other) {
                        assert!(found.input.address & 0x80 != 0 && found.output.address & 0x80 == 0);
                    }
                }
            }
        }
        // An address nobody can ask for.
        let mut nameless = ecm();
        let at = nameless.windows(4).position(|part| part == [13, 0x24, 0x0f, 9]).unwrap();
        nameless[at + 3] = 0;
        assert_eq!(parse(&nameless), None);
    }

    #[test]
    fn an_address_is_twelve_digits_and_one_machines() {
        let string = |text: &str| [&[2 + 2 * text.len() as u8, 3][..], &text.bytes().flat_map(|b| [b, 0]).collect::<Vec<_>>()].concat();
        assert_eq!(address(&string("525400aBcD01")), Some([0x52, 0x54, 0, 0xab, 0xcd, 1]));
        for wrong in ["525400aBcD0", "525400aBcD0g", "010000000000", "000000000000", ""] {
            assert_eq!(address(&string(wrong)), None, "{wrong}");
        }
    }

    #[test]
    fn a_notice_tells_of_the_cable() {
        assert_eq!([cable(&[0xa1, 0, 1, 0, 0, 0, 0, 0]), cable(&[0xa1, 0, 0, 0, 0, 0, 0, 0])], [Some(true), Some(false)]);
        assert_eq!([cable(&[0xa1, 0x2a, 0, 0, 0, 0, 8, 0]), cable(&[1, 0, 0, 0, 0, 0, 0, 0]), cable(&[0xa1, 0, 1]), cable(&[])], [None; 4]);
    }

    fn parameters(most: u32, divisor: u16, remainder: u16, alignment: u16, formats: u16) -> [u8; 28] {
        let mut bytes = [0; 28];
        bytes[..4].copy_from_slice(&[28, 0, formats as u8, 0]);
        bytes[16..20].copy_from_slice(&most.to_le_bytes());
        for (at, value) in [(20, divisor), (22, remainder), (24, alignment)] {
            bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
        }
        bytes
    }
    fn all(protocol: Protocol, transfer: &[u8]) -> Vec<Vec<u8>> {
        let mut cursor = Cursor::default();
        core::iter::from_fn(|| next(protocol, transfer, &mut cursor)).map(|range| transfer[range].to_vec()).collect()
    }

    #[test]
    fn what_is_packed_is_found_again_and_ends_with_a_short_packet() {
        let blocks = |divisor, remainder, alignment| Packing::Ncm(Blocks::parse(&parameters(16384, divisor, remainder, alignment, 3)).unwrap());
        for (protocol, packing) in [
            (Protocol::Ecm, Packing::Ecm), (Protocol::Ncm, blocks(4, 0, 4)), (Protocol::Ncm, blocks(4, 2, 4)), (Protocol::Ncm, blocks(1, 0, 16)),
            (Protocol::Ncm, blocks(64, 14, 64)), (Protocol::Rndis, Packing::Rndis { alignment: 1 }), (Protocol::Rndis, Packing::Rndis { alignment: 8 }),
        ] {
            for packet in [64, 512, 1024] {
                for length in 14..=FRAME {
                    let frame: Vec<u8> = (0..length).map(|n| (n * 7 + length) as u8).collect();
                    let mut out = [0xaa; TRANSFER];
                    let whole = pack(packing, packet, 5, &frame, &mut out).unwrap();
                    assert!(whole % usize::from(packet) != 0 && whole <= length + AROUND + 64, "{packing:?} {length}");
                    let found = all(protocol, &out[..whole]);
                    assert!(found.len() == 1 && found[0][..length] == frame && found[0].len() <= length + 1, "{packing:?} {packet} {length}");
                }
            }
        }
        let mut out = [0; TRANSFER];
        assert_eq!([0, 13, 1515].map(|length| pack(Packing::Ecm, 64, 0, &vec![0; length], &mut out)), [None; 3]);
        assert_eq!(pack(Packing::Ecm, 64, 0, &[0; 60], &mut out[..100]), None);
    }

    #[test]
    fn blocks_a_device_cannot_mean_are_refused() {
        assert!(Blocks::parse(&parameters(2048, 4, 0, 4, 1)).is_some_and(|blocks| !blocks.wide));
        assert!(Blocks::parse(&parameters(65536, 0, 0, 0, 3)).is_some_and(|blocks| blocks.wide));
        for wrong in [parameters(2047, 4, 0, 4, 1), parameters(9000, 4, 4, 4, 1), parameters(9000, 4, 0, 12, 1), parameters(9000, 4, 0, 128, 1), parameters(9000, 4, 0, 4, 2), parameters(9000, 65, 0, 4, 1)] {
            assert_eq!(Blocks::parse(&wrong), None);
        }
        assert_eq!(Blocks::parse(&parameters(9000, 4, 0, 4, 1)[..25]), None);
    }

    /// Two tables, the first with two frames.
    fn block() -> Vec<u8> {
        let mut block = vec![0; 400];
        let mut put = |at: usize, words: &[u16]| for (n, word) in words.iter().enumerate() {
            block[at + 2 * n..at + 2 * n + 2].copy_from_slice(&word.to_le_bytes());
        };
        put(0, &[u16::from_le_bytes(*b"NC"), u16::from_le_bytes(*b"MH"), 12, 0, 400, 12]);
        put(12, &[u16::from_le_bytes(*b"NC"), u16::from_le_bytes(*b"M0"), 20, 32, 100, 60, 160, 14]);
        put(32, &[u16::from_le_bytes(*b"NC"), u16::from_le_bytes(*b"M0"), 16, 0, 200, 200, 0, 0]);
        for (n, byte) in block[100..].iter_mut().enumerate() {
            *byte = n as u8;
        }
        block
    }

    #[test]
    fn a_block_has_several_frames_in_several_tables() {
        let whole = block();
        let lengths = |block: &[u8]| all(Protocol::Ncm, block).iter().map(Vec::len).collect::<Vec<_>>();
        assert_eq!(lengths(&whole), [60, 14, 200]);
        // A length of 0, and one longer than what came.
        let changed = |at: usize, value: u16| {
            let mut block = whole.clone();
            block[at..at + 2].copy_from_slice(&value.to_le_bytes());
            block
        };
        assert_eq!(lengths(&changed(8, 0)), [60, 14, 200]);
        assert_eq!(lengths(&changed(8, 401)), [0; 0]);
        // A frame too short is left out, one outside ends it, a table that names itself too.
        assert_eq!(lengths(&changed(22, 13)), [14, 200]);
        assert_eq!(lengths(&changed(42, 201)), [60, 14]);
        assert_eq!(lengths(&changed(18, 12)), [60, 14]);
        assert_eq!(lengths(&changed(10, 0)), [0; 0]);
        for at in 0..whole.len() {
            for value in [0, 1, 11, 399, 0x7fff, 0xffff] {
                if at + 2 <= whole.len() {
                    assert!(lengths(&changed(at, value)).len() <= 64);
                }
            }
            lengths(&whole[..at]);
        }
    }

    #[test]
    fn several_messages_in_a_transfer_are_several_frames() {
        let (mut out, mut transfer) = ([0; TRANSFER], Vec::new());
        for length in [60, 300, 1514] {
            let whole = pack(Packing::Rndis { alignment: 4 }, 1023, 0, &vec![length as u8; length], &mut out).unwrap();
            transfer.extend(&out[..whole]);
        }
        assert_eq!(all(Protocol::Rndis, &transfer).iter().map(Vec::len).collect::<Vec<_>>(), [60, 300, 1514]);
        assert_eq!(all(Protocol::Rndis, &transfer[..transfer.len() - 1]).len(), 2);
        for at in 0..60 {
            for value in [0, 0xff] {
                let mut other = transfer.clone();
                other[at] = value;
                assert!(all(Protocol::Rndis, &other).len() <= 3);
            }
        }
    }

    fn answer(words: &[u32], more: &[u8]) -> Vec<u8> {
        let mut answer: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).chain(more.iter().copied()).collect();
        let length = answer.len() as u32;
        answer[4..8].copy_from_slice(&length.to_le_bytes());
        answer.resize(BYTES, 0);
        answer
    }

    #[test]
    fn rndis_is_begun_asked_for_its_address_and_listened_to() {
        let mut out = [0; BYTES];
        assert_eq!((ask(Ask::Begin, 1, &mut out), &out[..12]), (24, &[2, 0, 0, 0, 24, 0, 0, 0, 1, 0, 0, 0][..]));
        assert_eq!((ask(Ask::Address, 2, &mut out), &out[12..16]), (76, &[1, 1, 1, 1][..]));
        assert_eq!((ask(Ask::Listen, 3, &mut out), &out[12..16], out[28]), (32, &[0x0e, 1, 1, 0][..], 15));
        assert_eq!((ask(Ask::Here(77), 0, &mut out), &out[..12]), (16, &[8, 0, 0, 0x80, 16, 0, 0, 0, 77, 0, 0, 0][..]));

        let begun = answer(&[0x8000_0002, 0, 1, 0, 1, 0, 1, 0, 1, 1580, 3, 0, 0], &[]);
        assert_eq!(heard(Some((Ask::Begin, 1)), &begun), Heard::Began { alignment: 8 });
        assert_eq!(heard(Some((Ask::Begin, 2)), &begun), Heard::Nothing, "an old one");
        assert_eq!(heard(Some((Ask::Listen, 1)), &begun), Heard::Nothing);
        assert_eq!(heard(None, &begun), Heard::Nothing);
        assert_eq!(heard(Some((Ask::Begin, 1)), &answer(&[0x8000_0002, 0, 1, 0, 1, 0, 1, 0, 1, 1580, 7, 0, 0], &[])), Heard::Refused);
        assert_eq!(heard(Some((Ask::Begin, 1)), &answer(&[0x8000_0002, 0, 1, 0xc000_0001], &[])), Heard::Refused);
        let mine = [2, 0, 0, 1, 2, 3];
        assert_eq!(heard(Some((Ask::Address, 2)), &answer(&[0x8000_0004, 0, 2, 0, 6, 16], &mine)), Heard::Address(mine));
        assert_eq!(heard(Some((Ask::Address, 2)), &answer(&[0x8000_0004, 0, 2, 0, 6, 17], &mine)), Heard::Refused);
        assert_eq!(heard(Some((Ask::Address, 2)), &answer(&[0x8000_0004, 0, 2, 0, 6, u32::MAX], &mine)), Heard::Refused);
        assert_eq!(heard(Some((Ask::Listen, 3)), &answer(&[0x8000_0005, 0, 3, 0], &[])), Heard::Listens);
        // What it says unasked.
        assert_eq!(heard(Some((Ask::Listen, 3)), &answer(&[7, 0, 0x4001_000c, 0, 0], &[])), Heard::Cable(false));
        assert_eq!(heard(None, &answer(&[7, 0, 0x4001_000b, 0, 0], &[])), Heard::Cable(true));
        assert_eq!(heard(None, &answer(&[8, 0, 9], &[])), Heard::Asks(9));
        assert_eq!([&[][..], &[0; 256], &[0xff; 256]].map(|answer| heard(Some((Ask::Begin, 1)), answer)), [Heard::Nothing; 3]);
    }
}
