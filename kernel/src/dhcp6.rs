//! DHCPv6 client (RFC 8415, ADR-0463): one address, or only name servers,
//! where the network's routers say that they come from here.
//!
//! Writes and reads the messages alone; UDP and the time are the caller's.
//! The first server that offers an address is taken. Prefix delegation,
//! temporary addresses, relays and reconfiguration are not here.

#[cfg(test)]
#[path = "net.rs"]
mod net;

use crate::net::{Ipv6Addr, Mac};

pub const CLIENT_PORT: u16 = 546;
pub const SERVER_PORT: u16 = 547;
/// All servers and relays of this network.
pub const SERVERS: Ipv6Addr = Ipv6Addr([0xff, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 2]);
/// The longest message the client writes.
pub const MAX_MESSAGE: usize = 256;

const SOLICIT: u8 = 1;
const ADVERTISE: u8 = 2;
const REQUEST: u8 = 3;
const RENEW: u8 = 5;
const REBIND: u8 = 6;
const REPLY: u8 = 7;
const DECLINE: u8 = 9;
const INFORMATION: u8 = 11;

const CLIENT_ID: u16 = 1;
const SERVER_ID: u16 = 2;
const IA_NA: u16 = 3;
const IA_ADDRESS: u16 = 5;
const WANTED: u16 = 6;
const ELAPSED: u16 = 8;
const STATUS: u16 = 13;
const NAME_SERVERS: u16 = 23;

/// RFC 8415 section 11.1: a server's name for itself.
const MAX_SERVER_ID: usize = 130;
const NAMES: usize = 3;
/// Requests to one server before all are asked again.
const REQUEST_TRIES: u32 = 10;
/// How long name servers alone are good for (section 21.23).
const REFRESH_MS: u64 = 86_400_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Off,
    Soliciting,
    Requesting,
    Bound,
    Renewing,
    Rebinding,
    Declining,
    Informing,
    Informed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Nothing,
    /// This address is given, or given on, for so many seconds.
    Address { ip: Ipv6Addr, preferred: u32, valid: u32 },
    /// The address may not be used any longer.
    Lost,
    /// Only name servers came.
    Servers,
}

pub struct Client {
    mac: Mac,
    state: State,
    /// The exchange's number, 24 bits.
    exchange: u32,
    server: [u8; MAX_SERVER_ID],
    server_len: usize,
    ip: Ipv6Addr,
    preferred: u32,
    valid: u32,
    /// When to renew, when to ask anybody, and when it is over.
    renew_at: u64,
    rebind_at: u64,
    over_at: u64,
    tries: u32,
    began: u64,
    next: u64,
    wait: u64,
    names: [Ipv6Addr; NAMES],
    named: usize,
}

fn be16(bytes: &[u8]) -> u16 {
    u16::from_be_bytes([bytes[0], bytes[1]])
}
fn be32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}
fn address(bytes: &[u8]) -> Ipv6Addr {
    let mut ip = [0; 16];
    ip.copy_from_slice(&bytes[..16]);
    Ipv6Addr(ip)
}

/// Options one after another; a broken one ends them with an error.
struct Options<'a>(&'a [u8]);
impl<'a> Iterator for Options<'a> {
    type Item = Result<(u16, &'a [u8]), ()>;
    fn next(&mut self) -> Option<Self::Item> {
        let bytes = core::mem::take(&mut self.0);
        if bytes.is_empty() {
            return None;
        }
        let split = bytes.get(..4).and_then(|head| bytes[4..].split_at_checked(be16(&head[2..]).into()));
        Some(split.map(|(data, rest)| {
            self.0 = rest;
            (be16(bytes), data)
        }).ok_or(()))
    }
}

struct Writer<'a> { out: &'a mut [u8], length: usize }
impl Writer<'_> {
    fn put(&mut self, bytes: &[u8]) -> Option<()> {
        self.out.get_mut(self.length..self.length + bytes.len())?.copy_from_slice(bytes);
        self.length += bytes.len();
        Some(())
    }
    fn option(&mut self, code: u16, parts: &[&[u8]]) -> Option<()> {
        let length: usize = parts.iter().map(|part| part.len()).sum();
        self.put(&code.to_be_bytes())?;
        self.put(&(length as u16).to_be_bytes())?;
        parts.iter().try_for_each(|part| self.put(part))
    }
}

/// What a server's message says that matters here.
struct Said<'a> {
    server: &'a [u8],
    /// Address, preferred, valid, and the two times to renew.
    lease: Option<(Ipv6Addr, u32, u32, u32, u32)>,
    refused: bool,
    names: &'a [u8],
}

impl Client {
    pub const fn new(mac: Mac) -> Self {
        Self {
            mac, state: State::Off, exchange: 0, server: [0; MAX_SERVER_ID], server_len: 0, ip: Ipv6Addr::UNSPECIFIED,
            preferred: 0, valid: 0, renew_at: 0, rebind_at: 0, over_at: 0, tries: 0, began: 0, next: 0, wait: 0,
            names: [Ipv6Addr::UNSPECIFIED; NAMES], named: 0,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn names(&self) -> &[Ipv6Addr] {
        &self.names[..self.named]
    }

    /// Ask for an address, or only for name servers.
    pub fn start(&mut self, now: u64, address: bool) {
        self.enter(now, if address { State::Soliciting } else { State::Informing });
    }

    pub fn stop(&mut self) {
        (self.state, self.named) = (State::Off, 0);
    }

    /// The address given is somebody else's (section 18.2.8).
    pub fn decline(&mut self, now: u64) {
        if matches!(self.state, State::Bound | State::Renewing | State::Rebinding) {
            self.enter(now, State::Declining);
        }
    }

    fn enter(&mut self, now: u64, state: State) {
        (self.state, self.tries, self.began, self.next) = (state, 0, now, now);
    }

    /// The first wait and the longest, for the message of this state.
    fn waits(&self) -> (u64, u64) {
        match self.state {
            State::Renewing | State::Rebinding => (10_000, 600_000),
            State::Requesting => (1000, 30_000),
            State::Declining => (1000, 8000),
            _ => (1000, 3_600_000),
        }
    }

    /// The next message to send, if one is due; and what the time itself
    /// brought. `random` numbers the exchange and spreads the retries.
    pub fn output(&mut self, now: u64, random: u32, out: &mut [u8]) -> (Option<usize>, Event) {
        let mut event = Event::Nothing;
        match self.state {
            State::Off => return (None, event),
            State::Bound if now >= self.renew_at => self.enter(now, State::Renewing),
            State::Informed if now >= self.renew_at => self.enter(now, State::Informing),
            State::Bound | State::Informed => return (None, event),
            State::Renewing if now >= self.rebind_at => self.enter(now, State::Rebinding),
            State::Rebinding if now >= self.over_at => {
                self.enter(now, State::Soliciting);
                event = Event::Lost;
            }
            State::Requesting if self.tries == REQUEST_TRIES && now >= self.next => self.enter(now, State::Soliciting),
            State::Declining if self.tries == 3 && now >= self.next => {
                self.enter(now, State::Soliciting);
                // Not the same one again at once.
                self.next = now + 10_000;
            }
            _ => {}
        }
        if now < self.next {
            return (None, event);
        }
        if self.tries == 0 {
            self.exchange = random >> 8;
            self.wait = self.waits().0;
        } else {
            self.wait = (self.wait * 2).min(self.waits().1);
        }
        self.tries += 1;
        // A tenth more or less, so that a whole network does not ask at once.
        self.next = now + self.wait * (900 + u64::from(random & 0xff)) / 1000;
        (self.message(now, out), event)
    }

    fn message(&self, now: u64, out: &mut [u8]) -> Option<usize> {
        let kind = match self.state {
            State::Soliciting => SOLICIT,
            State::Requesting => REQUEST,
            State::Renewing => RENEW,
            State::Rebinding => REBIND,
            State::Declining => DECLINE,
            State::Informing => INFORMATION,
            State::Off | State::Bound | State::Informed => return None,
        };
        let mut to = Writer { out, length: 0 };
        let [_, a, b, c] = self.exchange.to_be_bytes();
        to.put(&[kind, a, b, c])?;
        // Named by its Ethernet address (section 11.4).
        to.option(CLIENT_ID, &[&[0, 3, 0, 1], &self.mac.0])?;
        if matches!(kind, REQUEST | RENEW | DECLINE) {
            to.option(SERVER_ID, &[&self.server[..self.server_len]])?;
        }
        let elapsed = if self.tries <= 1 { 0 } else { ((now - self.began) / 10).min(0xffff) as u16 };
        to.option(ELAPSED, &[&elapsed.to_be_bytes()])?;
        let head = [&self.mac.0[2..], &[0; 8]];
        if kind == SOLICIT {
            to.option(IA_NA, &head)?;
        } else if kind != INFORMATION {
            let mut one = [0; 28];
            one[..4].copy_from_slice(&[0, IA_ADDRESS as u8, 0, 24]);
            one[4..20].copy_from_slice(&self.ip.0);
            to.option(IA_NA, &[head[0], head[1], &one])?;
        }
        if kind != DECLINE {
            to.option(WANTED, &[&NAME_SERVERS.to_be_bytes()])?;
        }
        Some(to.length)
    }

    fn read<'a>(&self, options: &'a [u8]) -> Result<Said<'a>, ()> {
        let mut said = Said { server: &[], lease: None, refused: false, names: &[] };
        let mut mine = false;
        for option in Options(options) {
            let (code, data) = option?;
            match code {
                CLIENT_ID => mine = data.strip_prefix(&[0, 3, 0, 1]) == Some(&self.mac.0),
                SERVER_ID if said.server.is_empty() && (3..=MAX_SERVER_ID).contains(&data.len()) => said.server = data,
                STATUS => said.refused |= data.len() < 2 || be16(data) != 0,
                NAME_SERVERS if data.len() % 16 == 0 => said.names = data,
                IA_NA if data.len() >= 12 && data[..4] == self.mac.0[2..] => {
                    let (renew, rebind) = (be32(&data[4..]), be32(&data[8..]));
                    for option in Options(&data[12..]) {
                        let (code, data) = option?;
                        if code == STATUS {
                            said.refused |= data.len() < 2 || be16(data) != 0;
                        } else if code == IA_ADDRESS && data.len() >= 24 && said.lease.is_none() {
                            let (ip, preferred, valid) = (address(data), be32(&data[16..]), be32(&data[20..]));
                            if preferred <= valid && valid != 0 && ip.is_unicast() && !ip.is_link_local() && renew <= rebind {
                                said.lease = Some((ip, preferred, valid, renew, rebind));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if mine && !said.server.is_empty() { Ok(said) } else { Err(()) }
    }

    /// Take a message from a server; None if it is not an answer to ours.
    pub fn input(&mut self, now: u64, message: &[u8]) -> Option<Event> {
        let (head, options) = message.split_at_checked(4)?;
        if be32(&[0, head[1], head[2], head[3]]) != self.exchange || self.tries == 0 {
            return None;
        }
        let said = self.read(options).ok()?;
        match (head[0], self.state) {
            (ADVERTISE, State::Soliciting) => {
                let (ip, ..) = said.lease.filter(|_| !said.refused)?;
                self.server[..said.server.len()].copy_from_slice(said.server);
                (self.server_len, self.ip) = (said.server.len(), ip);
                self.enter(now, State::Requesting);
            }
            (REPLY, State::Informing) if !said.refused => {
                self.take_names(said.names);
                self.enter(now, State::Informed);
                self.renew_at = now + REFRESH_MS;
                return Some(Event::Servers);
            }
            (REPLY, State::Declining) => {
                self.enter(now, State::Soliciting);
                self.next = now + 10_000;
            }
            (REPLY, State::Requesting | State::Renewing | State::Rebinding) => {
                if self.state != State::Rebinding && said.server != &self.server[..self.server_len] {
                    return None;
                }
                let had = self.state != State::Requesting;
                let Some((ip, preferred, valid, renew, rebind)) = said.lease.filter(|lease| !said.refused && (!had || lease.0 == self.ip)) else {
                    // It gives the address no longer, or never did.
                    self.enter(now, State::Soliciting);
                    self.next = now + 1000;
                    return Some(if had { Event::Lost } else { Event::Nothing });
                };
                self.server[..said.server.len()].copy_from_slice(said.server);
                (self.server_len, self.ip, self.preferred, self.valid) = (said.server.len(), ip, preferred, valid);
                self.take_names(said.names);
                self.enter(now, State::Bound);
                // Without times of its own: half and four fifths (section
                // 14.2), and never so early that it asks all the time.
                let after = |seconds: u32, tenths: u64| {
                    let ms = if seconds == 0 { u64::from(preferred) * 100 * tenths } else { u64::from(seconds) * 1000 };
                    now + ms.max(10_000)
                };
                (self.renew_at, self.rebind_at) = (after(renew, 5), after(rebind, 8));
                self.over_at = now + u64::from(valid) * 1000;
                return Some(Event::Address { ip, preferred, valid });
            }
            _ => return None,
        }
        Some(Event::Nothing)
    }

    fn take_names(&mut self, names: &[u8]) {
        self.named = 0;
        for name in names.chunks_exact(16).map(address).filter(|name| name.is_unicast()).take(NAMES) {
            self.names[self.named] = name;
            self.named += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: Mac = Mac([0x52, 0x54, 0, 0x12, 0x34, 0x56]);

    fn ip(text: &str) -> Ipv6Addr { Ipv6Addr::parse(text).unwrap() }
    fn option(code: u16, data: &[u8]) -> Vec<u8> {
        [&code.to_be_bytes()[..], &(data.len() as u16).to_be_bytes(), data].concat()
    }
    fn lease(address: &str, preferred: u32, valid: u32, renew: u32, rebind: u32) -> Vec<u8> {
        let one = option(5, &[&ip(address).0[..], &preferred.to_be_bytes(), &valid.to_be_bytes()].concat());
        option(3, &[&MAC.0[2..], &renew.to_be_bytes(), &rebind.to_be_bytes(), &one].concat())
    }
    fn client_id() -> Vec<u8> { option(1, &[&[0, 3, 0, 1][..], &MAC.0].concat()) }
    fn answer(kind: u8, asked: &[u8], server: &[u8], rest: &[&[u8]]) -> Vec<u8> {
        [&[kind, asked[1], asked[2], asked[3]][..], &client_id(), &option(2, server), &rest.concat()].concat()
    }
    fn sent(c: &mut Client, now: u64) -> Vec<u8> {
        let mut out = [0; MAX_MESSAGE];
        let (length, _) = c.output(now, 0xabcdef80, &mut out);
        out[..length.expect("nothing to send")].to_vec()
    }
    fn quiet(c: &mut Client, now: u64) { assert_eq!(c.output(now, 1, &mut [0; MAX_MESSAGE]), (None, Event::Nothing)); }
    fn bound() -> Client {
        let mut c = Client::new(MAC);
        c.start(0, true);
        let asked = sent(&mut c, 0);
        let given = lease("2001:db8::5", 3000, 4000, 1000, 2000);
        assert_eq!(c.input(5, &answer(ADVERTISE, &asked, b"srv", &[&given])), Some(Event::Nothing));
        let asked = sent(&mut c, 5);
        assert_eq!(asked[0], REQUEST);
        let names = option(23, &[ip("2001:db8::53").0, ip("ff02::1").0].concat());
        assert_eq!(c.input(9, &answer(REPLY, &asked, b"srv", &[&given, &names])),
            Some(Event::Address { ip: ip("2001:db8::5"), preferred: 3000, valid: 4000 }));
        assert_eq!((c.state(), c.names()), (State::Bound, &[ip("2001:db8::53")][..]));
        c
    }

    #[test]
    fn an_address_is_asked_for_and_kept() {
        let mut c = Client::new(MAC);
        quiet(&mut c, 0);
        c.start(0, true);
        let first = sent(&mut c, 0);
        let mut want = vec![SOLICIT, 0xab, 0xcd, 0xef];
        want.extend(client_id());
        want.extend(option(8, &[0, 0]));
        want.extend(option(3, &[&MAC.0[2..], &[0; 8]].concat()));
        want.extend(option(6, &[0, 23]));
        assert_eq!(first, want);
        quiet(&mut c, 500);
        let again = sent(&mut c, 1100);
        assert_eq!((again[1..4].to_vec(), &again[18..24]), (first[1..4].to_vec(), &[0, 8, 0, 2, 0, 110][..]), "the time since the first");
        quiet(&mut c, 2500);

        let mut c = bound();
        quiet(&mut c, 1_000_000);
        assert_eq!(sent(&mut c, 1_000_009)[0], RENEW);
        quiet(&mut c, 1_008_000);
        let asked = sent(&mut c, 1_011_000);
        let given = lease("2001:db8::5", 3000, 4000, 0, 0);
        assert_eq!(c.input(1_011_005, &answer(REPLY, &asked, b"other", &[&given])), None, "not the server asked");
        assert!(matches!(c.input(1_011_005, &answer(REPLY, &asked, b"srv", &[&given])), Some(Event::Address { .. })));
        quiet(&mut c, 1_011_005 + 1_499_999);
        assert_eq!(sent(&mut c, 1_011_005 + 1_500_000)[0], RENEW, "at half its time, if none is said");
        assert_eq!(sent(&mut c, 1_011_005 + 2_400_000)[0], REBIND);
        let (length, event) = c.output(1_011_005 + 4_000_000, 0, &mut [0; MAX_MESSAGE]);
        assert!(length.is_some());
        assert_eq!((event, c.state()), (Event::Lost, State::Soliciting));
    }

    #[test]
    fn any_server_may_go_on_with_an_address_and_a_refusal_ends_it() {
        let given = lease("2001:db8::5", 3000, 4000, 1000, 2000);
        let mut c = bound();
        sent(&mut c, 2_000_009);
        let asked = sent(&mut c, 2_000_009);
        assert_eq!(asked[0], REBIND);
        assert!(matches!(c.input(2_000_010, &answer(REPLY, &asked, b"other", &[&given])), Some(Event::Address { .. })));
        assert_eq!(c.server[..c.server_len], *b"other");
        for refusal in [option(13, &[0, 3]), option(3, &[&MAC.0[2..], &[0; 8], &option(13, &[0, 2, b'n'])].concat()), lease("2001:db8::6", 9, 9, 0, 0)] {
            let mut c = bound();
            let asked = sent(&mut c, 1_000_009);
            assert_eq!(c.input(1_000_010, &answer(REPLY, &asked, b"srv", &[&refusal])), Some(Event::Lost));
            assert_eq!(c.state(), State::Soliciting);
        }
    }

    #[test]
    fn an_address_in_use_is_given_back() {
        let mut c = bound();
        c.decline(20);
        let asked = sent(&mut c, 20);
        assert_eq!(asked[0], DECLINE);
        assert!(asked.windows(16).any(|w| w == ip("2001:db8::5").0) && asked.windows(3).any(|w| w == b"srv"));
        assert_eq!(c.input(30, &answer(REPLY, &asked, b"srv", &[&option(13, &[0, 0])])), Some(Event::Nothing));
        quiet(&mut c, 9000);
        assert_eq!(sent(&mut c, 10_030)[0], SOLICIT);
        // And if nobody hears it, too.
        let mut c = bound();
        c.decline(0);
        let kinds: Vec<u8> = (0..30_000).step_by(100).filter_map(|now| {
            let mut out = [0; MAX_MESSAGE];
            c.output(now, 0x80, &mut out).0.map(|_| out[0])
        }).collect();
        assert_eq!(kinds, [DECLINE, DECLINE, DECLINE, SOLICIT, SOLICIT, SOLICIT, SOLICIT]);
    }

    #[test]
    fn only_name_servers_when_that_is_all_there_is() {
        let mut c = Client::new(MAC);
        c.start(0, false);
        let asked = sent(&mut c, 0);
        assert_eq!(asked[0], INFORMATION);
        assert!(!asked.windows(4).any(|w| w == [0, 3, 0, 12]), "no address is asked for");
        let names = option(23, &ip("2001:db8::53").0);
        assert_eq!(c.input(9, &answer(REPLY, &asked, b"srv", &[&names])), Some(Event::Servers));
        assert_eq!((c.names(), c.state()), (&[ip("2001:db8::53")][..], State::Informed));
        quiet(&mut c, REFRESH_MS);
        assert_eq!(sent(&mut c, REFRESH_MS + 9)[0], INFORMATION);
        c.stop();
        quiet(&mut c, REFRESH_MS * 3);
        assert!(c.names().is_empty());
    }

    #[test]
    fn what_is_not_an_answer_changes_nothing() {
        let given = lease("2001:db8::5", 3000, 4000, 1000, 2000);
        let mut c = Client::new(MAC);
        c.start(0, true);
        let mut early = vec![ADVERTISE, 0, 0, 0];
        early.extend(client_id());
        early.extend(option(2, b"srv"));
        early.extend(&given);
        assert_eq!(c.input(0, &early), None, "nothing was asked yet");
        let asked = sent(&mut c, 0);
        let good = answer(ADVERTISE, &asked, b"srv", &[&given]);
        let mut other = good.clone();
        other[3] ^= 1;
        let not_ours = [&good[..4], &option(1, &[0, 3, 0, 1, 1, 2, 3, 4, 5, 6]), &option(2, b"srv"), &given].concat();
        let nameless = [&good[..4], &client_id()[..], &given].concat();
        for bad in [other, not_ours, nameless, answer(REPLY, &asked, b"srv", &[&given]), answer(ADVERTISE, &asked, &[7; 131], &[&given]),
            answer(ADVERTISE, &asked, b"srv", &[]), answer(ADVERTISE, &asked, b"srv", &[&given, &option(13, &[0, 2])]),
            answer(ADVERTISE, &asked, b"srv", &[&lease("fe80::5", 1, 2, 0, 0)]), answer(ADVERTISE, &asked, b"srv", &[&lease("ff02::5", 1, 2, 0, 0)]),
            answer(ADVERTISE, &asked, b"srv", &[&lease("2001:db8::5", 3, 2, 0, 0)]), answer(ADVERTISE, &asked, b"srv", &[&lease("2001:db8::5", 0, 0, 0, 0)])] {
            assert_eq!(c.input(1, &bad), None);
        }
        for cut in 0..good.len() { assert_eq!(c.input(1, &good[..cut]), None, "{cut}"); }
        assert_eq!(c.state(), State::Soliciting);
        let mut state = 3u32;
        for _ in 0..50_000 {
            let mut bad = good.clone();
            for _ in 0..3 {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = (state >> 8) as usize % bad.len();
                bad[at] = state as u8;
            }
            c.input(1, &bad);
            c.output(1, 7, &mut [0; MAX_MESSAGE]);
            if c.state() != State::Soliciting { c.start(1, true); c.output(1, 0xabcdef80, &mut [0; MAX_MESSAGE]); }
        }
        // The server it asks says nothing more: everybody is asked again.
        let mut c = Client::new(MAC);
        c.start(0, true);
        let asked = sent(&mut c, 0);
        c.input(1, &answer(ADVERTISE, &asked, b"srv", &[&given]));
        for now in (0..400_000).step_by(500) { c.output(now, 0x80, &mut [0; MAX_MESSAGE]); }
        assert_eq!(c.state(), State::Soliciting);
    }
}
