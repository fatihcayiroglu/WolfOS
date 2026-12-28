//! Beacons and probe responses, and the security they offer. Everything here
//! comes from strangers: a length that does not fit ends the reading.

use crate::Mac;

/// The longest RSN element kept to be compared with the handshake's.
pub const RSN_BYTES: usize = 64;

/// An element's number and what it holds, one after the other.
#[derive(Clone, Copy)]
pub struct Elements<'a>(pub &'a [u8]);
impl<'a> Iterator for Elements<'a> {
    type Item = Result<(u8, &'a [u8]), Damaged>;
    fn next(&mut self) -> Option<Self::Item> {
        let (&[id, len], rest) = match self.0.split_first_chunk() {
            Some(split) => split,
            None if self.0.is_empty() => return None,
            None => { self.0 = &[]; return Some(Err(Damaged)); }
        };
        let Some((body, rest)) = rest.split_at_checked(len.into()) else {
            self.0 = &[];
            return Some(Err(Damaged));
        };
        self.0 = rest;
        Some(Ok((id, body)))
    }
}

/// Not what the standard says a frame looks like.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Damaged;

/// How a network may be joined, by the best this station speaks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Security {
    /// Anybody hears everything.
    Open,
    /// WPA2 with a password and AES-CCMP.
    Wpa2,
    /// Offers something, but nothing this station takes.
    Refused(Why),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Why {
    /// WEP, the first WPA, or TKIP for this station's own frames: broken.
    Broken,
    /// WPA3 only: its key exchange needs curve arithmetic of which no audited
    /// implementation is available here.
    Wpa3,
    /// Sign-on by user name or certificate.
    Enterprise,
    /// The network wants its management frames protected, or something else
    /// this station does not know.
    Unknown,
}

/// A network's RSN element with its two header bytes, as it was sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rsn { bytes: [u8; RSN_BYTES], len: usize }
impl Rsn {
    fn new(body: &[u8]) -> Option<Self> {
        let mut bytes = [0; RSN_BYTES];
        (bytes[0], bytes[1]) = (48, u8::try_from(body.len()).ok()?);
        bytes.get_mut(2..2 + body.len())?.copy_from_slice(body);
        Some(Self { bytes, len: 2 + body.len() })
    }
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Network {
    pub bssid: Mac,
    ssid: [u8; 32],
    ssid_len: usize,
    pub channel: Option<u8>,
    pub security: Security,
    pub rsn: Option<Rsn>,
}

const PRIVACY: u16 = 1 << 4;
const AES_CCMP: [u8; 4] = [0, 0x0f, 0xac, 4];
const TKIP: [u8; 4] = [0, 0x0f, 0xac, 2];

impl Network {
    /// `body` is a beacon's or a probe response's, after the header.
    pub fn parse(bssid: Mac, body: &[u8]) -> Result<Self, Damaged> {
        // A timestamp and the interval come first.
        let capabilities = u16::from_le_bytes(body.get(10..12).and_then(|b| b.try_into().ok()).ok_or(Damaged)?);
        let mut found = Self { bssid, ssid: [0; 32], ssid_len: 0, channel: None, security: Security::Open, rsn: None };
        let (mut named, mut old) = (false, false);
        for element in Elements(&body[12..]) {
            match element? {
                (0, name) => {
                    // Two names are two answers to one question.
                    if core::mem::replace(&mut named, true) { return Err(Damaged) }
                    found.ssid.get_mut(..name.len()).ok_or(Damaged)?.copy_from_slice(name);
                    found.ssid_len = name.len();
                }
                (3, &[channel]) => found.channel = Some(channel),
                (48, body) => {
                    if found.rsn.is_some() { return Err(Damaged) }
                    found.rsn = Some(Rsn::new(body).ok_or(Damaged)?);
                    found.security = security(body)?;
                }
                (221, [0x00, 0x50, 0xf2, 0x01, ..]) => old = true,
                _ => {}
            }
        }
        if !named { return Err(Damaged) }
        if found.rsn.is_none() && (old || capabilities & PRIVACY != 0) {
            found.security = Security::Refused(Why::Broken);
        }
        Ok(found)
    }

    /// The network's name; bytes, not always text. Empty if it hides it.
    pub fn ssid(&self) -> &[u8] {
        &self.ssid[..self.ssid_len]
    }
}

/// A list of suites: how many, then four bytes each.
fn suites<'a>(from: &mut &'a [u8]) -> Result<&'a [[u8; 4]], Damaged> {
    let (count, rest) = from.split_first_chunk::<2>().ok_or(Damaged)?;
    let (list, rest) = rest.split_at_checked(4 * usize::from(u16::from_le_bytes(*count))).ok_or(Damaged)?;
    *from = rest;
    Ok(list.as_chunks().0)
}

fn security(mut rsn: &[u8]) -> Result<Security, Damaged> {
    let (head, rest) = rsn.split_first_chunk::<6>().ok_or(Damaged)?;
    rsn = rest;
    let refused = |why| Ok(Security::Refused(why));
    if head[..2] != [1, 0] { return refused(Why::Unknown) }
    let group = [head[2], head[3], head[4], head[5]];
    let (ciphers, keys) = (suites(&mut rsn)?, suites(&mut rsn)?);
    let capabilities = match rsn.split_first_chunk::<2>() {
        Some((bits, _)) => u16::from_le_bytes(*bits),
        None if rsn.is_empty() => 0,
        None => return Err(Damaged),
    };
    let has = |kind: u8| keys.contains(&[0, 0x0f, 0xac, kind]);
    if !has(2) {
        return refused(match () {
            () if has(8) || has(24) => Why::Wpa3,
            () if has(1) || has(5) || has(12) => Why::Enterprise,
            () => Why::Unknown,
        });
    }
    // The group's frames in TKIP are an old network's compromise: what this
    // station would hear could be forged.
    if group == TKIP || !ciphers.contains(&AES_CCMP) { return refused(Why::Broken) }
    if group != AES_CCMP || capabilities & 1 << 6 != 0 { return refused(Why::Unknown) }
    Ok(Security::Wpa2)
}

/// What this station asks for: AES-CCMP for itself and the group, a password.
pub const OURS: [u8; 22] = [48, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0, 0];

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(privacy: bool, elements: &[(u8, &[u8])]) -> Vec<u8> {
        let mut body = vec![0; 12];
        body[10] = 1 | u8::from(privacy) << 4;
        for (id, bytes) in elements { body.extend([*id, bytes.len() as u8]); body.extend(*bytes); }
        body
    }
    fn rsn(group: u8, ciphers: &[u8], keys: &[u8], capabilities: u16) -> Vec<u8> {
        let mut out = vec![1, 0, 0, 0x0f, 0xac, group];
        for list in [ciphers, keys] {
            out.extend((list.len() as u16).to_le_bytes());
            for kind in list { out.extend([0, 0x0f, 0xac, *kind]); }
        }
        out.extend(capabilities.to_le_bytes());
        out
    }
    fn of(privacy: bool, elements: &[(u8, &[u8])]) -> Result<Network, Damaged> { Network::parse([2; 6], &frame(privacy, elements)) }

    #[test]
    fn a_real_beacon_is_read() {
        let network = Network::parse([0; 6], &crate::handshake::tests::hex(crate::handshake::tests::BEACON)).unwrap();
        assert_eq!((network.ssid(), network.channel, network.security), (&b"Harkonen"[..], Some(1), Security::Wpa2));
    }

    #[test]
    fn only_what_is_safe_enough_is_taken() {
        let name = (0u8, &b"home"[..]);
        let security = |element: &[u8]| of(true, &[name, (48, element)]).unwrap().security;
        assert_eq!(security(&OURS[2..]), Security::Wpa2);
        // WPA2 and WPA3 beside each other: the part this station speaks.
        assert_eq!(security(&rsn(4, &[4], &[2, 8], 1 << 7)), Security::Wpa2);
        for (element, why) in [(rsn(4, &[4], &[8], 3 << 6), Why::Wpa3), (rsn(4, &[4], &[1], 0), Why::Enterprise), (rsn(2, &[4], &[2], 0), Why::Broken),
            (rsn(4, &[2], &[2], 0), Why::Broken), (rsn(4, &[4], &[2], 1 << 6), Why::Unknown), (rsn(4, &[4], &[], 0), Why::Unknown), (rsn(9, &[4], &[2], 0), Why::Unknown)] {
            assert_eq!(security(&element), Security::Refused(why));
        }
        assert_eq!(of(false, &[name]).unwrap().security, Security::Open);
        assert_eq!(of(true, &[name]).unwrap().security, Security::Refused(Why::Broken), "WEP");
        assert_eq!(of(true, &[name, (221, &[0, 0x50, 0xf2, 1, 1, 0])]).unwrap().security, Security::Refused(Why::Broken), "WPA");
    }

    #[test]
    fn a_damaged_beacon_is_nothing() {
        let good = frame(true, &[(0, b"home"), (48, &OURS[2..])]);
        assert!(Network::parse([0; 6], &good).is_ok());
        let whole = [12 + 6, good.len()];
        for n in 0..good.len() {
            assert_eq!(Network::parse([0; 6], &good[..n]).is_ok(), whole.contains(&n), "{n}");
        }
        assert_eq!(of(false, &[(0, &[b'a'; 33])]), Err(Damaged));
        assert_eq!(of(false, &[(0, b"a"), (0, b"b")]), Err(Damaged));
        assert_eq!(of(false, &[]), Err(Damaged));
        assert_eq!(of(true, &[(0, b"a"), (48, &OURS[2..]), (48, &OURS[2..])]), Err(Damaged));
        assert_eq!(of(true, &[(0, b"a"), (48, &[1, 0, 0, 0x0f, 0xac, 4, 0xff, 0xff])]), Err(Damaged));
        // Any byte anywhere: an answer, never a panic.
        for at in 0..good.len() { for bit in 0..8 { let mut bad = good.clone(); bad[at] ^= 1 << bit; let _ = Network::parse([0; 6], &bad); } }
    }
}
