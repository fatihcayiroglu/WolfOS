//! IPv6 on one Ethernet interface (ADR-0463): packets, neighbours, routers
//! and the addresses this host gives itself.
//!
//! Like `net`, it reads and writes caller-owned buffers, touches no hardware
//! and allocates nothing. Packets follow RFC 8200, ICMPv6 RFC 4443, neighbour
//! discovery RFC 4861, addresses RFC 4862, name servers from routers RFC 8106
//! and group membership MLDv2 (RFC 3810). An address's lower half is random
//! and drawn anew on each network, so nobody can follow a machine by it
//! (RFC 8981).
//!
//! It never forwards, takes no redirect and no source route, and reassembles
//! no fragments. Whatever a router or neighbour says is believed only with a
//! hop limit of 255, which no packet from another network can have, and
//! every table is of fixed size: a flood fills it, and nothing more.

#[cfg(test)]
#[path = "net.rs"]
mod net;

use crate::net::{ETH_HEADER, ETH_MAX_FRAME, Error, Ethernet, IpAddr, Ipv6Addr, Mac, PROTO_TCP, PROTO_UDP, Udp, checksum, pseudo_header, write_ethernet};

pub const ETHERTYPE_IPV6: u16 = 0x86dd;
/// The fixed header.
pub const HEADER: usize = 40;
const PROTO_ICMPV6: u8 = 58;
/// Extension headers.
const HOP_BY_HOP: u8 = 0;
const ROUTING: u8 = 43;
const FRAGMENT: u8 = 44;
const DESTINATION: u8 = 60;
/// Extension headers read before a packet is dropped as nonsense.
const MAX_EXTENSIONS: usize = 6;

const PACKET_TOO_BIG: u8 = 2;
const ECHO_REQUEST: u8 = 128;
const ECHO_REPLY: u8 = 129;
const ROUTER_SOLICITATION: u8 = 133;
const ROUTER_ADVERTISEMENT: u8 = 134;
const NEIGHBOUR_SOLICITATION: u8 = 135;
const NEIGHBOUR_ADVERTISEMENT: u8 = 136;
const LISTENER_REPORT: u8 = 143;

const SOURCE_LINK: u8 = 1;
const TARGET_LINK: u8 = 2;
const PREFIX: u8 = 3;
const MTU: u8 = 5;
const NAME_SERVERS: u8 = 25;

const ALL_NODES: Ipv6Addr = Ipv6Addr([0xff, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
const ALL_ROUTERS: Ipv6Addr = Ipv6Addr([0xff, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2]);
const ALL_REPORTS: Ipv6Addr = Ipv6Addr([0xff, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x16]);

/// The link-local address and those from routers or DHCPv6.
pub const ADDRESSES: usize = 5;
const PREFIXES: usize = 4;
const ROUTERS: usize = 3;
const NEIGHBOURS: usize = 16;
pub const SERVERS: usize = 3;
/// Questions a router or neighbour is asked, a second or four apart.
const TRIES: u8 = 3;
const NEIGHBOUR_WAIT_MS: u64 = 1000;
const ROUTER_WAIT_MS: u64 = 4000;
/// How long an answer from a neighbour is good for.
const REACHABLE_MS: u64 = 30_000;
/// After the link came back, how long a router has to confirm the network.
const CONFIRM_MS: u64 = 5000;
const FOREVER: u64 = u64::MAX;
/// The largest packet Ethernet takes, and the one every network must.
const FULL_MTU: u16 = 1500;
const LEAST_MTU: u16 = 1280;
/// How long a narrow way somewhere is remembered (RFC 8201 section 4).
const NARROW_MS: u64 = 600_000;

/// The group everybody asks who looks for `ip` (RFC 4291 section 2.7.1).
fn solicited(ip: Ipv6Addr) -> Ipv6Addr {
    let mut group = [0xff, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0xff, 0, 0, 0];
    group[13..].copy_from_slice(&ip.0[13..]);
    Ipv6Addr(group)
}

/// The Ethernet address a group is sent to (RFC 2464 section 7).
fn group_mac(ip: Ipv6Addr) -> Mac {
    Mac([0x33, 0x33, ip.0[12], ip.0[13], ip.0[14], ip.0[15]])
}

fn same_prefix(a: Ipv6Addr, b: Ipv6Addr, bits: u8) -> bool {
    let differ = u128::from_be_bytes(a.0) ^ u128::from_be_bytes(b.0);
    bits == 0 || differ >> (128 - u32::from(bits.min(128))) == 0
}

/// A received packet, behind whatever extension headers it had.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Packet<'a> {
    pub source: Ipv6Addr,
    pub destination: Ipv6Addr,
    pub protocol: u8,
    pub hop_limit: u8,
    pub payload: &'a [u8],
}

fn address(bytes: &[u8], at: usize) -> Ipv6Addr {
    let mut ip = [0; 16];
    ip.copy_from_slice(&bytes[at..at + 16]);
    Ipv6Addr(ip)
}

impl<'a> Packet<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() < HEADER {
            return Err(Error::Truncated);
        }
        if bytes[0] >> 4 != 6 {
            return Err(Error::Unsupported);
        }
        let length = usize::from(u16::from_be_bytes([bytes[4], bytes[5]]));
        let mut payload = bytes[HEADER..].get(..length).ok_or(Error::Truncated)?;
        let mut protocol = bytes[6];
        for step in 0..=MAX_EXTENSIONS {
            match protocol {
                // Only the first header may be for every hop.
                HOP_BY_HOP if step != 0 => return Err(Error::Unsupported),
                HOP_BY_HOP | DESTINATION | ROUTING => {}
                FRAGMENT => return Err(Error::Fragment),
                _ => {
                    return Ok(Self { source: address(bytes, 8), destination: address(bytes, 24), protocol, hop_limit: bytes[7], payload });
                }
            }
            let size = 8 * (usize::from(*payload.get(1).ok_or(Error::Truncated)?) + 1);
            let header = payload.get(..size).ok_or(Error::Truncated)?;
            if protocol == ROUTING {
                // Still to be sent on by us: not this host's trade.
                if header[3] != 0 {
                    return Err(Error::Unsupported);
                }
            } else {
                options(&header[2..])?;
            }
            (protocol, payload) = (header[0], &payload[size..]);
        }
        Err(Error::Unsupported)
    }
}

/// Options this host does not know say themselves whether they may be
/// skipped (RFC 8200 section 4.2).
fn options(mut bytes: &[u8]) -> Result<(), Error> {
    while let [kind, rest @ ..] = bytes {
        if *kind == 0 {
            bytes = rest;
            continue;
        }
        let length = usize::from(*rest.first().ok_or(Error::Truncated)?);
        if kind >> 6 != 0 {
            return Err(Error::Unsupported);
        }
        bytes = rest.get(1 + length..).ok_or(Error::Truncated)?;
    }
    Ok(())
}

/// Writes a header for the `length` bytes already at `out[HEADER..]`.
pub fn write_packet(out: &mut [u8], source: Ipv6Addr, destination: Ipv6Addr, protocol: u8, hop_limit: u8, length: usize) -> Result<usize, Error> {
    let size = u16::try_from(length).map_err(|_| Error::BadLength)?;
    if out.len() < HEADER + length {
        return Err(Error::NoRoom);
    }
    out[..4].copy_from_slice(&[0x60, 0, 0, 0]);
    out[4..6].copy_from_slice(&size.to_be_bytes());
    (out[6], out[7]) = (protocol, hop_limit);
    out[8..24].copy_from_slice(&source.0);
    out[24..40].copy_from_slice(&destination.0);
    Ok(HEADER + length)
}

/// Who gave an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Own,
    Router,
    Dhcp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Address {
    ip: Ipv6Addr,
    origin: Origin,
    /// Until then new connections use it; until then it is this host's.
    preferred: u64,
    valid: u64,
    /// Nobody else answered for it.
    checked: bool,
    /// Asked about so often, and when next.
    tries: u8,
    next: u64,
    /// This network is the one it was given on.
    confirmed: bool,
}

#[derive(Clone, Copy)]
struct Prefix {
    ip: Ipv6Addr,
    bits: u8,
    until: u64,
}

#[derive(Clone, Copy)]
struct Router {
    ip: Ipv6Addr,
    until: u64,
}

#[derive(Clone, Copy)]
struct Neighbour {
    ip: Ipv6Addr,
    mac: Option<Mac>,
    /// When it last proved to be there, and was last needed.
    seen: u64,
    used: u64,
    tries: u8,
    next: u64,
}

/// How a packet gets to where it goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    To(Mac),
    /// Being asked for.
    Wait,
    /// No router, or nobody answered.
    Lost,
}

/// What a frame was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handled<'a> {
    Ignored,
    Dropped(Error),
    /// A frame of this length in `out` must be sent.
    Send(usize),
    Datagram { from: Ipv6Addr, to: Ipv6Addr, udp: Udp<'a> },
    Segment { from: Ipv6Addr, to: Ipv6Addr, bytes: &'a [u8] },
}

/// What the routers say about DHCPv6.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hints {
    /// Addresses come from it, or only name servers do.
    pub managed: bool,
    pub other: bool,
}

pub struct Interface {
    mac: Mac,
    up: bool,
    addresses: [Option<Address>; ADDRESSES],
    prefixes: [Option<Prefix>; PREFIXES],
    routers: [Option<Router>; ROUTERS],
    neighbours: [Option<Neighbour>; NEIGHBOURS],
    servers: [Option<(Ipv6Addr, u64)>; SERVERS],
    hints: Option<Hints>,
    /// The largest packet the routers name, and one for a narrower way.
    link_mtu: u16,
    narrow: Option<(u16, u64)>,
    /// Routers still to be asked for, so often, and when next.
    asks: u8,
    ask_at: u64,
    confirm_until: Option<u64>,
    /// The groups are to be told of, so often, and when next.
    reports: u8,
    report_at: u64,
    /// Random lower halves, each used once.
    halves: [u64; 8],
    left: usize,
}

impl Interface {
    pub const fn new() -> Self {
        Self {
            mac: Mac::ZERO, up: false, addresses: [None; ADDRESSES], prefixes: [None; PREFIXES], routers: [None; ROUTERS],
            neighbours: [None; NEIGHBOURS], servers: [None; SERVERS], hints: None, link_mtu: FULL_MTU, narrow: None, asks: 0, ask_at: 0, confirm_until: None,
            reports: 0, report_at: 0, halves: [0; 8], left: 0,
        }
    }

    pub fn start(&mut self, mac: Mac) {
        *self = Self::new();
        self.mac = mac;
    }

    /// Random lower halves are running out.
    pub fn wants_random(&self) -> bool {
        self.left < 4
    }

    pub fn give_random(&mut self, halves: [u64; 8]) {
        (self.halves, self.left) = (halves, 8);
    }

    /// An address in `prefix`, whose upper 64 bits count.
    fn draw(&mut self, prefix: Ipv6Addr) -> Option<Ipv6Addr> {
        while self.left != 0 {
            self.left -= 1;
            let half = core::mem::take(&mut self.halves[self.left]);
            // Not the routers' anycast address and not the reserved ones
            // (RFC 5453).
            if half != 0 && half >> 8 != 0xfd_ffff_ffff_ffff && half >> 24 != 0x02_005e_ff && half >> 24 != 0x02_005e_fe {
                let mut ip = prefix.0;
                ip[8..].copy_from_slice(&half.to_be_bytes());
                return Some(Ipv6Addr(ip));
            }
        }
        None
    }

    /// The link came or went. The network behind a new link may be another:
    /// what was learned is asked for again, and what a router does not
    /// confirm in time is gone.
    pub fn set_link(&mut self, now: u64, up: bool) {
        if up == self.up {
            return;
        }
        self.up = up;
        (self.routers, self.neighbours, self.prefixes) = ([None; ROUTERS], [None; NEIGHBOURS], [None; PREFIXES]);
        (self.servers, self.hints) = ([None; SERVERS], None);
        (self.link_mtu, self.narrow) = (FULL_MTU, None);
        if !up {
            return;
        }
        for address in self.addresses.iter_mut().flatten() {
            (address.checked, address.tries, address.next) = (false, 0, now);
            address.confirmed = address.origin == Origin::Own;
        }
        self.confirm_until = Some(now + CONFIRM_MS);
        (self.asks, self.ask_at) = (TRIES, now);
        (self.reports, self.report_at) = (2, now);
    }

    fn own_link(&self) -> Option<&Address> {
        self.addresses.iter().flatten().find(|address| address.origin == Origin::Own)
    }

    fn usable(&self) -> impl Iterator<Item = &Address> {
        self.addresses.iter().flatten().filter(|address| address.checked && address.confirmed)
    }

    /// This host has the address, or will again once it is confirmed.
    pub fn holds(&self, ip: Ipv6Addr) -> bool {
        self.addresses.iter().flatten().any(|address| address.ip == ip)
    }

    /// Packets may come from `ip` now.
    pub fn ready(&self, ip: Ipv6Addr) -> bool {
        self.usable().any(|address| address.ip == ip)
    }

    /// The address to reach other networks from.
    pub fn global(&self) -> Option<Ipv6Addr> {
        self.usable().find(|address| address.origin != Origin::Own && address.preferred != 0).map(|address| address.ip)
    }

    /// The link's own address, once nobody else claimed it.
    pub fn link_local(&self) -> Option<Ipv6Addr> {
        self.own_link().filter(|address| address.checked).map(|address| address.ip)
    }

    /// The largest packet to send. One narrow way counts for all: it costs
    /// little, and nobody can press it below what every network takes.
    pub fn mtu(&self) -> u16 {
        self.narrow.map_or(self.link_mtu, |(mtu, _)| mtu.min(self.link_mtu))
    }

    pub fn router(&self) -> Option<Ipv6Addr> {
        self.routers.iter().flatten().next().map(|router| router.ip)
    }

    pub fn hints(&self) -> Option<Hints> {
        self.hints
    }

    pub fn servers(&self) -> impl Iterator<Item = Ipv6Addr> {
        self.servers.iter().flatten().map(|server| server.0)
    }

    /// Whether `to` can be reached, and from which address (a short form of
    /// RFC 6724: the same scope, then the same network, then any).
    pub fn source(&self, to: Ipv6Addr) -> Option<Ipv6Addr> {
        if !to.is_unicast() || self.holds(to) {
            return None;
        }
        if to.is_link_local() {
            return self.link_local();
        }
        if !self.on_link(to) && self.router().is_none() {
            return None;
        }
        let good = || self.usable().filter(|address| address.origin != Origin::Own);
        good().find(|address| same_prefix(address.ip, to, 64)).or_else(|| good().find(|address| address.preferred != 0))
            .or_else(|| good().next()).map(|address| address.ip)
    }

    /// The address is on this network, not behind a router.
    pub fn on_link(&self, to: Ipv6Addr) -> bool {
        to.is_link_local() || self.prefixes.iter().flatten().any(|prefix| same_prefix(prefix.ip, to, prefix.bits))
    }

    /// Take an address from DHCPv6, or its new times; lifetimes in seconds.
    pub fn assign(&mut self, now: u64, ip: Ipv6Addr, preferred: u32, valid: u32) {
        if ip.is_unicast() && !ip.is_link_local() {
            self.hold(now, ip, Origin::Dhcp, preferred, valid);
        }
    }

    /// DHCPv6 took its address back.
    pub fn withdraw(&mut self) {
        for slot in &mut self.addresses {
            slot.take_if(|address| address.origin == Origin::Dhcp);
        }
    }

    pub fn name_server(&mut self, now: u64, ip: Ipv6Addr, seconds: u32) {
        let until = until(now, seconds);
        if let Some(known) = self.servers.iter_mut().flatten().find(|server| server.0 == ip) {
            known.1 = until;
        } else if seconds != 0
            && ip.is_unicast()
            && let Some(free) = self.servers.iter_mut().find(|server| server.is_none())
        {
            *free = Some((ip, until));
        }
    }

    fn hold(&mut self, now: u64, ip: Ipv6Addr, origin: Origin, preferred: u32, valid: u32) {
        let times = (if preferred == 0 { 0 } else { until(now, preferred) }, until(now, valid));
        if let Some(known) = self.addresses.iter_mut().flatten().find(|address| address.ip == ip) {
            (known.preferred, known.valid, known.confirmed) = (times.0, times.1, true);
        } else if valid != 0
            && let Some(free) = self.addresses.iter_mut().find(|address| address.is_none())
        {
            *free = Some(Address { ip, origin, preferred: times.0, valid: times.1, checked: false, tries: 0, next: now, confirmed: true });
            (self.reports, self.report_at) = (2, now);
        }
    }

    /// Forget what is over.
    pub fn advance(&mut self, now: u64) {
        let late = self.confirm_until.take_if(|until| now >= *until).is_some();
        for slot in &mut self.addresses {
            slot.take_if(|address| now >= address.valid || late && !address.confirmed);
            if let Some(address) = slot
                && now >= address.preferred
            {
                address.preferred = 0;
            }
        }
        self.narrow.take_if(|narrow| now >= narrow.1);
        for slot in &mut self.prefixes { slot.take_if(|prefix| now >= prefix.until); }
        for slot in &mut self.routers { slot.take_if(|router| now >= router.until); }
        for slot in &mut self.servers { slot.take_if(|server| now >= server.1); }
    }

    /// How to get a packet to `to`. Asks for what is not known.
    pub fn way(&mut self, now: u64, to: Ipv6Addr) -> Way {
        if to.is_multicast() {
            return Way::To(group_mac(to));
        }
        if self.on_link(to) {
            return self.neighbour(now, to);
        }
        // A router that does not answer makes room for the next.
        let mut wait = Way::Lost;
        for at in 0..ROUTERS {
            let Some(router) = self.routers[at] else { continue };
            match self.neighbour(now, router.ip) {
                Way::To(mac) => return Way::To(mac),
                Way::Wait => wait = Way::Wait,
                Way::Lost => {}
            }
        }
        wait
    }

    fn neighbour(&mut self, now: u64, ip: Ipv6Addr) -> Way {
        if let Some(known) = self.neighbours.iter_mut().flatten().find(|known| known.ip == ip) {
            // One that was only asked for long ago is asked for afresh.
            if known.mac.is_none() && now >= known.next + 10_000 {
                (known.tries, known.next) = (0, now);
            }
            known.used = now;
            return match known.mac {
                Some(mac) => Way::To(mac),
                None if known.tries > TRIES => Way::Lost,
                None => Way::Wait,
            };
        }
        self.remember(Neighbour { ip, mac: None, seen: 0, used: now, tries: 0, next: now });
        Way::Wait
    }

    /// In a free place, or that of the one not needed for longest.
    fn remember(&mut self, neighbour: Neighbour) {
        if let Some(slot) = self.neighbours.iter_mut().min_by_key(|slot| slot.map_or((0, 0), |known| (1, known.used))) {
            *slot = Some(neighbour);
        }
    }

    /// `ip` says that its Ethernet address is `mac`.
    fn told(&mut self, now: u64, ip: Ipv6Addr, mac: Mac, proven: bool, replace: bool) {
        let Some(known) = self.neighbours.iter_mut().flatten().find(|known| known.ip == ip) else { return };
        if known.mac != Some(mac) {
            if known.mac.is_some() && !replace {
                return;
            }
            // Believed, but it has to answer for it soon.
            (known.mac, known.seen) = (Some(mac), now.saturating_sub(REACHABLE_MS));
            (known.tries, known.next) = (0, now + NEIGHBOUR_WAIT_MS);
        }
        if proven {
            (known.seen, known.tries) = (now, 0);
        }
    }

    /// Read one received frame, whose EtherType is IPv6.
    pub fn handle<'f>(&mut self, now: u64, ethernet: &Ethernet<'f>, out: &mut [u8]) -> Handled<'f> {
        if ethernet.source.is_group() || ethernet.source == Mac::ZERO {
            return Handled::Ignored;
        }
        let packet = match Packet::parse(ethernet.payload) {
            Ok(packet) => packet,
            Err(why) => return Handled::Dropped(why),
        };
        let to = packet.destination;
        let mine = self.holds(to);
        let group = to == ALL_NODES || self.addresses.iter().flatten().any(|address| solicited(address.ip) == to);
        let wanted = if to.is_multicast() { group_mac(to) } else { self.mac };
        if !mine && !group || ethernet.destination != wanted || packet.source.is_multicast() || packet.source.is_mapped() {
            return Handled::Ignored;
        }
        if packet.protocol == PROTO_ICMPV6 {
            return self.icmp(now, ethernet.source, &packet, out);
        }
        // Nobody may speak in this host's own name, or in nobody's.
        if !mine || !packet.source.is_unicast() || self.holds(packet.source) || !self.usable().any(|address| address.ip == to) {
            return Handled::Ignored;
        }
        match packet.protocol {
            PROTO_UDP => match Udp::parse(packet.payload, packet.source, to) {
                Ok(udp) => Handled::Datagram { from: packet.source, to, udp },
                Err(why) => Handled::Dropped(why),
            },
            PROTO_TCP => Handled::Segment { from: packet.source, to, bytes: packet.payload },
            _ => Handled::Ignored,
        }
    }

    fn icmp(&mut self, now: u64, from: Mac, packet: &Packet<'_>, out: &mut [u8]) -> Handled<'static> {
        let bytes = packet.payload;
        if bytes.len() < 8 {
            return Handled::Dropped(Error::Truncated);
        }
        let pseudo = pseudo_header(packet.source.into(), packet.destination.into(), PROTO_ICMPV6, bytes.len());
        if checksum(&[pseudo.bytes(), bytes]) != 0 {
            return Handled::Dropped(Error::BadChecksum);
        }
        if bytes[0] == ECHO_REQUEST && bytes[1] == 0 {
            let to = packet.destination;
            if !packet.source.is_unicast() || !self.usable().any(|address| address.ip == to) {
                return Handled::Ignored;
            }
            return self.frame(out, to, (from, packet.source), PROTO_ICMPV6, 64, |out| {
                let out = out.get_mut(..bytes.len())?;
                out.copy_from_slice(bytes);
                out[0] = ECHO_REPLY;
                seal(out, to, packet.source);
                Some(bytes.len())
            }).map_or(Handled::Ignored, Handled::Send);
        }
        if bytes[0] == PACKET_TOO_BIG && bytes.len() >= 8 + HEADER && bytes[8] >> 4 == 6 {
            // It quotes the packet that was too big, which must be ours.
            if self.holds(address(bytes, 16)) {
                let mtu = be32(bytes, 4).clamp(LEAST_MTU.into(), FULL_MTU.into()) as u16;
                if mtu < self.mtu() { self.narrow = Some((mtu, now + NARROW_MS)) }
            }
            return Handled::Ignored;
        }
        if !(ROUTER_ADVERTISEMENT..=NEIGHBOUR_ADVERTISEMENT).contains(&bytes[0]) {
            return Handled::Ignored;
        }
        if packet.hop_limit != 255 || bytes[1] != 0 {
            return Handled::Dropped(Error::Unsupported);
        }
        let result = match bytes[0] {
            ROUTER_ADVERTISEMENT => self.router_speaks(now, packet).map(|()| None),
            NEIGHBOUR_SOLICITATION => self.asked(now, from, packet, out),
            _ => self.answered(now, packet).map(|()| None),
        };
        match result {
            Ok(Some(length)) => Handled::Send(length),
            Ok(None) => Handled::Ignored,
            Err(why) => Handled::Dropped(why),
        }
    }

    /// RFC 4861 section 6.3.4 and RFC 4862 section 5.5.3.
    fn router_speaks(&mut self, now: u64, packet: &Packet<'_>) -> Result<(), Error> {
        let bytes = packet.payload;
        if bytes.len() < 16 || !packet.source.is_link_local() {
            return Err(Error::Truncated);
        }
        // Read whole before anything is believed.
        for option in Options(&bytes[16..]) { option?; }
        self.asks = 0;
        let flags = bytes[5];
        self.hints = Some(Hints { managed: flags & 0x80 != 0, other: flags & 0x40 != 0 });
        let seconds = u32::from(u16::from_be_bytes([bytes[6], bytes[7]]));
        let known = self.routers.iter().position(|router| router.is_some_and(|router| router.ip == packet.source));
        if let Some(at) = known.or_else(|| self.routers.iter().position(Option::is_none)) {
            self.routers[at] = (seconds != 0).then_some(Router { ip: packet.source, until: until(now, seconds) });
        }
        for (kind, option) in Options(&bytes[16..]).flatten() {
            match kind {
                SOURCE_LINK if option.len() == 8 && seconds != 0 => {
                    let mac = mac(option);
                    if self.neighbour(now, packet.source) != Way::Lost && !mac.is_group() {
                        self.told(now, packet.source, mac, false, true);
                    }
                }
                MTU if option.len() == 8 => {
                    if let Ok(mtu) = u16::try_from(be32(option, 4))
                        && (LEAST_MTU..=FULL_MTU).contains(&mtu)
                    {
                        self.link_mtu = mtu;
                    }
                }
                PREFIX if option.len() == 32 => self.prefix(now, option),
                NAME_SERVERS if option.len() >= 24 && option.len() % 16 == 8 => {
                    for server in option[8..].chunks_exact(16) {
                        self.name_server(now, address(server, 0), be32(option, 4));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn prefix(&mut self, now: u64, option: &[u8]) {
        let (bits, flags, valid, preferred, ip) = (option[2], option[3], be32(option, 4), be32(option, 8), address(option, 16));
        if ip.is_link_local() || ip.is_multicast() || bits > 128 || preferred > valid {
            return;
        }
        if flags & 0x80 != 0 {
            let same = self.prefixes.iter().position(|known| known.is_some_and(|known| known.bits == bits && same_prefix(known.ip, ip, bits)));
            if let Some(at) = same.or_else(|| self.prefixes.iter().position(Option::is_none)) {
                self.prefixes[at] = (valid != 0).then_some(Prefix { ip, bits, until: until(now, valid) });
            }
        }
        if flags & 0x40 == 0 || bits != 64 {
            return;
        }
        let known = self.addresses.iter().flatten()
            .find(|address| address.origin == Origin::Router && same_prefix(address.ip, ip, 64)).map(|address| (address.ip, address.valid));
        match known {
            Some((own, had)) => {
                // Nobody can end an address in less than two hours by a
                // forged word (RFC 4862 section 5.5.3 e).
                let left = if had == FOREVER { u32::MAX } else { u32::try_from(had.saturating_sub(now) / 1000).unwrap_or(u32::MAX) };
                let valid = if valid > 7200 || valid > left { valid } else { left.min(7200) };
                self.hold(now, own, Origin::Router, preferred, valid);
            }
            None if valid != 0 => {
                if self.addresses.iter().any(Option::is_none)
                    && let Some(own) = self.draw(ip)
                {
                    self.hold(now, own, Origin::Router, preferred, valid);
                }
            }
            None => {}
        }
    }

    /// Somebody looks for a neighbour (RFC 4861 section 7.2.3).
    fn asked(&mut self, now: u64, from: Mac, packet: &Packet<'_>, out: &mut [u8]) -> Result<Option<usize>, Error> {
        let bytes = packet.payload;
        if bytes.len() < 24 {
            return Err(Error::Truncated);
        }
        let mut link = None;
        for option in Options(&bytes[24..]) {
            if let (SOURCE_LINK, option) = option? && option.len() == 8 { link = Some(mac(option)) }
        }
        let target = address(bytes, 8);
        let checking = packet.source == Ipv6Addr::UNSPECIFIED;
        let Some(at) = self.addresses.iter().position(|address| address.is_some_and(|address| address.ip == target)) else { return Ok(None) };
        if self.addresses[at].is_some_and(|address| !address.checked) {
            // Another host wants the same address at the same time.
            if checking { self.taken(now, at) }
            return Ok(None);
        }
        let (mac, to, flags) = if checking {
            (group_mac(ALL_NODES), ALL_NODES, 0x20)
        } else {
            if !packet.source.is_unicast() {
                return Err(Error::Unsupported);
            }
            if let Some(link) = link.filter(|link| !link.is_group()) {
                self.told(now, packet.source, link, false, true);
            }
            (link.filter(|link| !link.is_group()).unwrap_or(from), packet.source, 0x60)
        };
        let own = self.mac;
        Ok(self.frame(out, target, (mac, to), PROTO_ICMPV6, 255, |out| {
            let out = out.get_mut(..32)?;
            out.fill(0);
            (out[0], out[4]) = (NEIGHBOUR_ADVERTISEMENT, flags);
            out[8..24].copy_from_slice(&target.0);
            (out[24], out[25]) = (TARGET_LINK, 1);
            out[26..32].copy_from_slice(&own.0);
            seal(out, target, to);
            Some(32)
        }))
    }

    /// A neighbour answers, or tells of itself (RFC 4861 section 7.2.5).
    fn answered(&mut self, now: u64, packet: &Packet<'_>) -> Result<(), Error> {
        let bytes = packet.payload;
        if bytes.len() < 24 {
            return Err(Error::Truncated);
        }
        let mut link = None;
        for option in Options(&bytes[24..]) {
            if let (TARGET_LINK, option) = option? && option.len() == 8 { link = Some(mac(option)) }
        }
        let (target, flags) = (address(bytes, 8), bytes[4]);
        if let Some(at) = self.addresses.iter().position(|address| address.is_some_and(|address| address.ip == target)) {
            if self.addresses[at].is_some_and(|address| !address.checked) { self.taken(now, at) }
            return Ok(());
        }
        let (solicited, replace) = (flags & 0x40 != 0 && !packet.destination.is_multicast(), flags & 0x20 != 0);
        if let Some(link) = link.filter(|link| !link.is_group()) {
            self.told(now, target, link, solicited, replace);
        }
        Ok(())
    }

    /// The address at `at` is somebody else's: another is drawn, unless a
    /// server gave it.
    fn taken(&mut self, now: u64, at: usize) {
        if let Some(address) = self.addresses[at].take()
            && address.origin != Origin::Dhcp
            && let Some(ip) = self.draw(address.ip)
        {
            self.addresses[at] = Some(Address { ip, tries: 0, next: now, ..address });
            (self.reports, self.report_at) = (2, now);
        }
    }

    /// A packet from `source` in its frame, around what `build` writes.
    pub fn frame(&self, out: &mut [u8], source: Ipv6Addr, to: (Mac, Ipv6Addr), protocol: u8, hop_limit: u8,
        build: impl FnOnce(&mut [u8]) -> Option<usize>) -> Option<usize>
    {
        let end = out.len().min(ETH_MAX_FRAME);
        let length = build(&mut out[ETH_HEADER + HEADER..end])?;
        let length = write_packet(&mut out[ETH_HEADER..], source, to.1, protocol, hop_limit, length).ok()?;
        write_ethernet(out, to.0, self.mac, ETHERTYPE_IPV6, length).ok()
    }

    fn solicit(&self, out: &mut [u8], source: Ipv6Addr, target: Ipv6Addr, to: (Mac, Ipv6Addr)) -> Option<usize> {
        self.frame(out, source, to, PROTO_ICMPV6, 255, |out| {
            // Who only checks an address does not say who asks.
            let length = if source == Ipv6Addr::UNSPECIFIED { 24 } else { 32 };
            let out = out.get_mut(..length)?;
            out.fill(0);
            out[0] = NEIGHBOUR_SOLICITATION;
            out[8..24].copy_from_slice(&target.0);
            if length == 32 {
                (out[24], out[25]) = (SOURCE_LINK, 1);
                out[26..32].copy_from_slice(&self.mac.0);
            }
            seal(out, source, to.1);
            Some(length)
        })
    }

    /// The next frame this protocol itself must send.
    pub fn output(&mut self, now: u64, out: &mut [u8]) -> Option<usize> {
        if !self.up {
            return None;
        }
        self.advance(now);
        if self.own_link().is_none()
            && self.addresses.iter().any(Option::is_none)
            && let Some(ip) = self.draw(Ipv6Addr([0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]))
        {
            self.hold(now, ip, Origin::Own, u32::MAX, u32::MAX);
        }
        if self.reports != 0 && now >= self.report_at {
            self.reports -= 1;
            self.report_at = now + 1000;
            if let Some(length) = self.report(out) { return Some(length) }
        }
        for at in 0..ADDRESSES {
            let Some(address) = &mut self.addresses[at] else { continue };
            if address.checked || now < address.next { continue }
            if address.tries == 1 {
                // A second passed and nobody objected.
                address.checked = true;
                continue;
            }
            (address.tries, address.next) = (1, now + NEIGHBOUR_WAIT_MS);
            let ip = address.ip;
            return self.solicit(out, Ipv6Addr::UNSPECIFIED, ip, (group_mac(solicited(ip)), solicited(ip)));
        }
        let source = self.link_local()?;
        if self.asks != 0 && now >= self.ask_at {
            self.asks -= 1;
            self.ask_at = now + ROUTER_WAIT_MS;
            return self.frame(out, source, (group_mac(ALL_ROUTERS), ALL_ROUTERS), PROTO_ICMPV6, 255, |out| {
                let out = out.get_mut(..16)?;
                out.fill(0);
                (out[0], out[8], out[9]) = (ROUTER_SOLICITATION, SOURCE_LINK, 1);
                out[10..16].copy_from_slice(&self.mac.0);
                seal(out, source, ALL_ROUTERS);
                Some(16)
            });
        }
        for at in 0..NEIGHBOURS {
            let Some(known) = &mut self.neighbours[at] else { continue };
            // Only one that is needed now is asked whether it is still there.
            let stale = known.mac.is_none() || now >= known.seen + REACHABLE_MS;
            if !stale || now < known.next || now >= known.used + 5000 { continue }
            if known.tries == TRIES {
                known.tries += 1;
                // One that moved may be found again by asking everybody.
                if known.mac.take().is_some() { (known.tries, known.next) = (0, now) }
                continue;
            }
            if known.tries > TRIES { continue }
            known.tries += 1;
            known.next = now + NEIGHBOUR_WAIT_MS;
            let (ip, mac) = (known.ip, known.mac);
            let source = if ip.is_link_local() { source } else { self.global().unwrap_or(source) };
            let to = mac.map_or((group_mac(solicited(ip)), solicited(ip)), |mac| (mac, ip));
            return self.solicit(out, source, ip, to);
        }
        None
    }

    /// The groups this host listens to, so that switches let them through.
    fn report(&self, out: &mut [u8]) -> Option<usize> {
        let source = self.link_local().unwrap_or(Ipv6Addr::UNSPECIFIED);
        let count = self.addresses.iter().flatten().count();
        self.frame(out, source, (group_mac(ALL_REPORTS), ALL_REPORTS), HOP_BY_HOP, 1, |out| {
            let length = 8 + 8 + 20 * count;
            let out = out.get_mut(..length)?;
            out.fill(0);
            // Router alert (RFC 2711) and padding to eight bytes.
            out[..8].copy_from_slice(&[PROTO_ICMPV6, 0, 5, 2, 0, 0, 1, 0]);
            let message = &mut out[8..];
            (message[0], message[7]) = (LISTENER_REPORT, count as u8);
            for (record, address) in message[8..].chunks_exact_mut(20).zip(self.addresses.iter().flatten()) {
                // Listening to this group, from whomever.
                record[0] = 4;
                record[4..].copy_from_slice(&solicited(address.ip).0);
            }
            seal(message, source, ALL_REPORTS);
            Some(length)
        })
    }
}

/// ICMPv6's checksum, over a message that has zeros for it.
fn seal(message: &mut [u8], source: Ipv6Addr, destination: Ipv6Addr) {
    message[2..4].fill(0);
    let pseudo = pseudo_header(IpAddr::V6(source), IpAddr::V6(destination), PROTO_ICMPV6, message.len());
    let sum = checksum(&[pseudo.bytes(), message]);
    message[2..4].copy_from_slice(&sum.to_be_bytes());
}

fn be32(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// The Ethernet address in a link-layer address option.
fn mac(option: &[u8]) -> Mac {
    let mut mac = [0; 6];
    mac.copy_from_slice(&option[2..8]);
    Mac(mac)
}

/// All ones are for ever.
fn until(now: u64, seconds: u32) -> u64 {
    if seconds == u32::MAX { FOREVER } else { now + u64::from(seconds) * 1000 }
}

/// Neighbour discovery options: each one's kind, and it as a whole.
struct Options<'a>(&'a [u8]);
impl<'a> Iterator for Options<'a> {
    type Item = Result<(u8, &'a [u8]), Error>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.0.is_empty() {
            return None;
        }
        let size = self.0.get(1).map_or(0, |units| usize::from(*units) * 8);
        if size == 0 || size > self.0.len() {
            self.0 = &[];
            return Some(Err(Error::BadLength));
        }
        let (option, rest) = self.0.split_at(size);
        self.0 = rest;
        Some(Ok((option[0], option)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: Mac = Mac([0x52, 0x54, 0, 0x12, 0x34, 0x56]);
    const ROUTER_MAC: Mac = Mac([2, 0, 0, 0, 0, 1]);

    fn ip(text: &str) -> Ipv6Addr { Ipv6Addr::parse(text).unwrap() }

    fn icmp(source: Ipv6Addr, to: Ipv6Addr, hops: u8, message: &[u8]) -> Vec<u8> {
        let mut message = message.to_vec();
        seal(&mut message, source, to);
        packet(source, to, PROTO_ICMPV6, hops, &message)
    }
    fn packet(source: Ipv6Addr, to: Ipv6Addr, protocol: u8, hops: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![0; HEADER];
        out.extend(payload);
        write_packet(&mut out, source, to, protocol, hops, payload.len()).unwrap();
        out
    }

    fn advert(seconds: u16, flags: u8, options: &[&[u8]]) -> Vec<u8> {
        let mut out = vec![ROUTER_ADVERTISEMENT, 0, 0, 0, 64, flags];
        out.extend(seconds.to_be_bytes());
        out.extend([0; 8]);
        for option in options { out.extend(*option) }
        out
    }
    fn prefix(net: &str, flags: u8, valid: u32, preferred: u32) -> Vec<u8> {
        let mut out = vec![PREFIX, 4, 64, flags];
        out.extend(valid.to_be_bytes());
        out.extend(preferred.to_be_bytes());
        out.extend([0; 4]);
        out.extend(ip(net).0);
        out
    }
    fn servers(seconds: u32, list: &[&str]) -> Vec<u8> {
        let mut out = vec![NAME_SERVERS, 1 + 2 * list.len() as u8, 0, 0];
        out.extend(seconds.to_be_bytes());
        for one in list { out.extend(ip(one).0) }
        out
    }
    fn link(kind: u8, mac: Mac) -> Vec<u8> { [&[kind, 1][..], &mac.0].concat() }

    struct Lan { host: Interface, now: u64, sent: Vec<(Mac, Vec<u8>)>, answer: Vec<(Ipv6Addr, Mac)> }

    impl Lan {
        fn new() -> Self {
            let mut host = Interface::new();
            host.start(MAC);
            host.give_random([0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]);
            Self { host, now: 1000, sent: vec![], answer: vec![(ip("fe80::1"), ROUTER_MAC)] }
        }
        fn up() -> Self {
            let mut lan = Self::new();
            lan.host.set_link(1000, true);
            lan.run(1500);
            assert_eq!(lan.host.link_local(), Some(ip("fe80::88")));
            lan
        }
        fn deliver(&mut self, to: Mac, bytes: &[u8]) -> Option<Vec<u8>> {
            let mut out = [0; 1600];
            let ethernet = Ethernet { destination: to, source: ROUTER_MAC, ethertype: ETHERTYPE_IPV6, payload: bytes };
            match self.host.handle(self.now, &ethernet, &mut out) {
                Handled::Send(n) => Some(out[..n].to_vec()),
                _ => None,
            }
        }
        fn router(&mut self, message: &[u8]) {
            assert_eq!(self.deliver(group_mac(ALL_NODES), &icmp(ip("fe80::1"), ALL_NODES, 255, message)), None);
        }
        fn run(&mut self, ms: u64) {
            for _ in 0..ms / 10 {
                self.now += 10;
                let mut out = [0; 1600];
                while let Some(n) = self.host.output(self.now, &mut out) {
                    let frame = Ethernet::parse(&out[..n]).unwrap();
                    assert_eq!((frame.source, frame.ethertype), (MAC, ETHERTYPE_IPV6));
                    let packet = Packet::parse(frame.payload).unwrap();
                    let pseudo = pseudo_header(packet.source.into(), packet.destination.into(), PROTO_ICMPV6, packet.payload.len());
                    assert_eq!((packet.protocol, checksum(&[pseudo.bytes(), packet.payload])), (PROTO_ICMPV6, 0));
                    if packet.destination.is_multicast() { assert_eq!(frame.destination, group_mac(packet.destination)) }
                    self.sent.push((frame.destination, packet.payload.to_vec()));
                    if packet.payload[0] == NEIGHBOUR_SOLICITATION && packet.source.is_unicast() {
                        let target = address(packet.payload, 8);
                        if let Some((_, mac)) = self.answer.iter().find(|a| a.0 == target).copied() {
                            self.told(target, mac, packet.source, 0x60);
                        }
                    }
                }
            }
        }
        /// `target` tells of its address.
        fn told(&mut self, target: Ipv6Addr, mac: Mac, to: Ipv6Addr, flags: u8) {
            let mut message = vec![NEIGHBOUR_ADVERTISEMENT, 0, 0, 0, flags, 0, 0, 0];
            message.extend(target.0);
            message.extend(link(TARGET_LINK, mac));
            let frame = if to.is_multicast() { group_mac(to) } else { MAC };
            assert_eq!(self.deliver(frame, &icmp(target, to, 255, &message)), None);
        }
        fn kinds(&mut self) -> Vec<u8> { std::mem::take(&mut self.sent).iter().map(|s| s.1[0]).collect() }
        fn way(&mut self, to: &str) -> Way { let now = self.now; self.host.way(now, ip(to)) }
        /// A network with one prefix, joined.
        fn online() -> Self {
            let mut lan = Self::up();
            lan.router(&advert(1800, 0, &[&link(SOURCE_LINK, ROUTER_MAC), &prefix("2001:db8:1::", 0xc0, 86400, 14400), &servers(600, &["2001:db8:1::53"])]));
            lan.run(1500);
            assert_eq!(lan.host.global(), Some(ip("2001:db8:1::77")));
            lan
        }
    }

    #[test]
    fn packets_are_read_through_their_extensions_and_no_further() {
        let (a, b) = (ip("2001:db8::1"), ip("2001:db8::2"));
        let read = |first, payload: &[u8]| Packet::parse(&packet(a, b, first, 9, payload)).map(|p| (p.protocol, p.payload.to_vec()));
        assert_eq!(read(17, b"abc"), Ok((17, b"abc".to_vec())));
        // Hop by hop with padding and a known-skippable option, then destination.
        assert_eq!(read(0, &[60, 0, 0, 5, 2, 0, 0, 0, 6, 0, 1, 4, 0, 0, 0, 0, 7]), Ok((6, vec![7])));
        assert_eq!(read(43, &[6, 0, 0, 0, 0, 0, 0, 0, 7]), Ok((6, vec![7])));
        assert_eq!(read(43, &[6, 0, 0, 1, 0, 0, 0, 0, 7]), Err(Error::Unsupported), "a source route");
        assert_eq!(read(60, &[6, 0, 0xc2, 4, 0, 0, 0, 0, 7]), Err(Error::Unsupported), "an option that forbids it");
        assert_eq!(read(60, &[0, 0, 1, 4, 0, 0, 0, 0, 6, 0, 1, 4, 0, 0, 0, 0]), Err(Error::Unsupported), "for every hop, but not first");
        assert_eq!(read(44, &[6, 0, 0, 0, 0, 0, 0, 0]), Err(Error::Fragment));
        assert_eq!(read(60, &[6, 1, 1, 4, 0, 0, 0, 0]), Err(Error::Truncated));
        assert_eq!(read(60, &[6, 0, 1, 5, 0, 0, 0, 0]), Err(Error::Truncated));
        assert_eq!(read(60, &[60, 0, 1, 4, 0, 0, 0, 0].repeat(9)), Err(Error::Unsupported), "too many");
        let mut whole = packet(a, b, 17, 9, b"abc");
        whole.extend([0; 8]);
        assert_eq!(Packet::parse(&whole).unwrap().payload, b"abc", "without the padding of the frame");
        assert_eq!(Packet::parse(&whole[..42]), Err(Error::Truncated));
        assert_eq!(Packet::parse(&whole[..39]), Err(Error::Truncated));
        whole[0] = 0x45;
        assert_eq!(Packet::parse(&whole), Err(Error::Unsupported));
    }

    #[test]
    fn a_router_gives_the_network_an_address_a_way_and_a_name_server() {
        let mut lan = Lan::up();
        // Its groups, the check of its own address, then the routers.
        assert_eq!(lan.kinds(), [LISTENER_REPORT, NEIGHBOUR_SOLICITATION, LISTENER_REPORT, ROUTER_SOLICITATION]);
        assert_eq!((lan.host.source(ip("2001:db8::9")), lan.way("2001:db8::9")), (None, Way::Lost));
        lan.run(20_000);
        assert_eq!(lan.kinds(), [ROUTER_SOLICITATION; 2], "asked three times in all");
        let mut lan = Lan::online();
        assert_eq!(lan.host.router(), Some(ip("fe80::1")));
        assert_eq!(lan.host.servers().collect::<Vec<_>>(), [ip("2001:db8:1::53")]);
        assert_eq!(lan.host.hints(), Some(Hints::default()));
        // Far away: by the router. The same network: straight there.
        assert_eq!(lan.way("2a00::1"), Way::To(ROUTER_MAC));
        assert_eq!(lan.way("2001:db8:1::5"), Way::Wait);
        let mac = Mac([2, 0, 0, 0, 0, 5]);
        lan.answer.push((ip("2001:db8:1::5"), mac));
        lan.run(10);
        assert_eq!(lan.way("2001:db8:1::5"), Way::To(mac));
        assert_eq!(lan.host.source(ip("2a00::1")), Some(ip("2001:db8:1::77")));
        assert_eq!(lan.host.source(ip("fe80::1")), Some(ip("fe80::88")));
        for bad in ["::", "::1", "ff02::1", "::ffff:102:304", "2001:db8:1::77"] { assert_eq!(lan.host.source(ip(bad)), None, "{bad}"); }
        // Everything has its time.
        lan.now += 601_000;
        lan.run(10);
        assert_eq!(lan.host.servers().count(), 0);
        lan.now += 1_200_000;
        lan.run(10);
        assert_eq!((lan.host.router(), lan.host.source(ip("2a00::1"))), (None, None));
        lan.now += 86_400_000;
        lan.run(10);
        assert!(!lan.host.holds(ip("2001:db8:1::77")));
    }

    #[test]
    fn nothing_from_outside_the_network_is_believed() {
        let message = advert(1800, 0, &[&prefix("2001:db8:1::", 0xc0, 86400, 14400)]);
        let router = ip("fe80::1");
        let mut lan = Lan::up();
        for (source, hops, kind) in [(router, 64, 0), (router, 254, 0), (ip("2001:db8::1"), 255, 0), (router, 255, 1)] {
            let mut message = message.clone();
            message[1] = kind;
            lan.deliver(group_mac(ALL_NODES), &icmp(source, ALL_NODES, hops, &message));
        }
        let mut wrong = icmp(router, ALL_NODES, 255, &message);
        *wrong.last_mut().unwrap() ^= 1;
        lan.deliver(group_mac(ALL_NODES), &wrong);
        // One bad option spoils all of it.
        for tail in [&[1, 0, 0, 0, 0, 0, 0, 0][..], &[1, 2, 0, 0, 0, 0, 0, 0], &[1]] {
            lan.router(&[&message[..], tail].concat());
        }
        // Prefixes nobody may give.
        for bad in [prefix("fe80::", 0xc0, 9, 9), prefix("ff00::", 0xc0, 9, 9), prefix("2001:db8::", 0xc0, 9, 10)] { lan.host.prefix(1, &bad); }
        assert_eq!((lan.host.router(), lan.host.hints()), (None, None));
        assert!(lan.host.prefixes.iter().all(Option::is_none) && lan.host.addresses.iter().flatten().count() == 1);
        // A flood of routers, prefixes and neighbours fills the tables only.
        for n in 0..200u8 {
            let mut from = router;
            from.0[14] = n;
            let mut net = ip("2001:db8::");
            net.0[7] = n;
            let bytes = icmp(from, ALL_NODES, 255, &advert(1800, 0, &[&prefix(&net.to_string(), 0xc0, 86400, 14400)]));
            lan.deliver(group_mac(ALL_NODES), &bytes);
            lan.host.give_random([u64::from(n) + 1000; 8]);
            lan.way(&format!("fe80::{n:x}"));
        }
        lan.run(3000);
        assert!(lan.host.link_local().is_some());
    }

    #[test]
    fn an_address_somebody_has_is_not_used() {
        let mut lan = Lan::new();
        lan.host.set_link(1000, true);
        lan.run(20);
        assert_eq!(lan.host.link_local(), None);
        lan.told(ip("fe80::88"), ROUTER_MAC, ALL_NODES, 0x20);
        lan.run(1500);
        assert_eq!(lan.host.link_local(), Some(ip("fe80::77")));
        // Two that check the same one at once both leave it.
        lan.router(&advert(1800, 0, &[&prefix("2001:db8:1::", 0xc0, 86400, 14400)]));
        let own = ip("2001:db8:1::66");
        let mut ask = vec![NEIGHBOUR_SOLICITATION, 0, 0, 0, 0, 0, 0, 0];
        ask.extend(own.0);
        lan.deliver(group_mac(solicited(own)), &icmp(Ipv6Addr::UNSPECIFIED, solicited(own), 255, &ask));
        lan.run(1500);
        assert_eq!(lan.host.global(), Some(ip("2001:db8:1::55")));
        // Afterwards it is defended, and the claim changes nothing.
        let own = ip("2001:db8:1::55");
        ask[8..24].copy_from_slice(&own.0);
        let reply = lan.deliver(group_mac(solicited(own)), &icmp(Ipv6Addr::UNSPECIFIED, solicited(own), 255, &ask)).unwrap();
        let packet = Packet::parse(Ethernet::parse(&reply).unwrap().payload).unwrap();
        assert_eq!((packet.source, packet.destination, packet.hop_limit), (own, ALL_NODES, 255));
        assert_eq!((packet.payload[0], packet.payload[4], mac(&packet.payload[24..])), (NEIGHBOUR_ADVERTISEMENT, 0x20, MAC));
        lan.told(own, ROUTER_MAC, ALL_NODES, 0x20);
        assert_eq!(lan.host.global(), Some(own));
    }

    #[test]
    fn neighbours_are_answered_and_pings_too() {
        let mut lan = Lan::online();
        let (own, other) = (ip("2001:db8:1::77"), ip("2001:db8:1::9"));
        let mut ask = vec![NEIGHBOUR_SOLICITATION, 0, 0, 0, 0, 0, 0, 0];
        ask.extend(own.0);
        ask.extend(link(SOURCE_LINK, Mac([2, 0, 0, 0, 0, 9])));
        let reply = lan.deliver(group_mac(solicited(own)), &icmp(other, solicited(own), 255, &ask)).unwrap();
        let frame = Ethernet::parse(&reply).unwrap();
        let packet = Packet::parse(frame.payload).unwrap();
        assert_eq!((frame.destination, packet.destination, packet.payload[4]), (Mac([2, 0, 0, 0, 0, 9]), other, 0x60));
        let ping = [ECHO_REQUEST, 0, 0, 0, 1, 2, 3, 4, b'h', b'i'];
        let reply = lan.deliver(MAC, &icmp(other, own, 64, &ping)).unwrap();
        let packet = Packet::parse(Ethernet::parse(&reply).unwrap().payload).unwrap();
        assert_eq!((packet.source, packet.payload[0], &packet.payload[4..]), (own, ECHO_REPLY, &ping[4..]));
        for (to, source, own) in [(ROUTER_MAC, other, own), (MAC, Ipv6Addr::UNSPECIFIED, own), (MAC, ALL_NODES, own), (MAC, other, ip("2001:db8:1::78"))] {
            assert_eq!(lan.deliver(to, &icmp(source, own, 64, &ping)), None);
        }
        // Nobody speaks in our name, nor without a checksum over IPv6.
        let mut out = [0; 100];
        for (source, result) in [(own, Handled::Ignored), (other, Handled::Dropped(Error::BadChecksum))] {
            let bytes = packet_of(source, own);
            let ethernet = Ethernet { destination: MAC, source: ROUTER_MAC, ethertype: ETHERTYPE_IPV6, payload: &bytes };
            assert_eq!(lan.host.handle(1, &ethernet, &mut out), result);
        }
    }
    fn packet_of(source: Ipv6Addr, to: Ipv6Addr) -> Vec<u8> { packet(source, to, PROTO_UDP, 64, &[0, 1, 0, 2, 0, 8, 0, 0]) }

    #[test]
    fn a_neighbour_is_asked_again_while_needed_and_given_up_when_silent() {
        let mut lan = Lan::online();
        assert_eq!(lan.way("2a00::1"), Way::To(ROUTER_MAC));
        lan.run(1500);
        lan.kinds();
        lan.run(60_000);
        assert!(!lan.kinds().contains(&NEIGHBOUR_SOLICITATION), "nobody needs it");
        lan.way("2a00::1");
        lan.run(100);
        assert_eq!(lan.kinds(), [NEIGHBOUR_SOLICITATION]);
        // The router's card was changed.
        lan.answer.clear();
        for _ in 0..40 { lan.way("2a00::1"); lan.run(1000); }
        assert_eq!(lan.way("2a00::1"), Way::Lost);
        lan.told(ip("fe80::1"), Mac([2, 0, 0, 0, 0, 2]), ALL_NODES, 0x20);
        assert_eq!(lan.way("2a00::1"), Way::To(Mac([2, 0, 0, 0, 0, 2])));
        // Without "replace", an address is not taken over.
        lan.told(ip("fe80::1"), ROUTER_MAC, ALL_NODES, 0);
        assert_eq!(lan.way("2a00::1"), Way::To(Mac([2, 0, 0, 0, 0, 2])));
    }

    #[test]
    fn a_new_link_keeps_what_the_router_confirms() {
        let mut lan = Lan::online();
        let own = ip("2001:db8:1::77");
        let message = advert(1800, 0, &[&prefix("2001:db8:1::", 0xc0, 86400, 14400)]);
        for (same, message) in [(true, message), (false, advert(1800, 0xc0, &[&prefix("2001:db8:2::", 0xc0, 86400, 14400)]))] {
            lan.host.set_link(lan.now, false);
            lan.run(100);
            lan.host.set_link(lan.now, true);
            assert_eq!((lan.host.global(), lan.host.holds(own)), (None, true), "not before it is confirmed");
            lan.run(1100);
            lan.router(&message);
            lan.run(1100);
            assert_eq!(lan.host.global() == Some(own), same);
            lan.run(5000);
            assert_eq!(lan.host.holds(own), same);
        }
        assert_eq!(lan.host.hints(), Some(Hints { managed: true, other: true }));
        // An address from DHCPv6 lasts as long as it was given.
        let given = ip("2001:db8:2::99");
        lan.host.assign(lan.now, given, 10, 20);
        lan.run(1500);
        assert!(lan.host.usable().any(|address| address.ip == given));
        lan.run(20_000);
        assert!(!lan.host.holds(given));
    }

    #[test]
    fn a_forged_word_ends_no_address_and_narrows_no_way_below_the_least() {
        let mut lan = Lan::online();
        let own = ip("2001:db8:1::77");
        lan.router(&advert(1800, 0, &[&prefix("2001:db8:1::", 0xc0, 1, 1)]));
        lan.now += 7_000_000;
        lan.run(10);
        assert!(lan.host.holds(own));
        lan.now += 300_000;
        lan.run(10);
        assert!(!lan.host.holds(own));
        let mut lan = Lan::online();
        let big = |mtu: u32, quoted: Ipv6Addr| {
            let mut message = vec![PACKET_TOO_BIG, 0, 0, 0];
            message.extend(mtu.to_be_bytes());
            message.extend(packet(quoted, ip("2a00::1"), PROTO_TCP, 64, &[0; 20]));
            icmp(ip("2a00::9"), own, 60, &message)
        };
        lan.deliver(MAC, &big(1400, ip("2a00::2")));
        assert_eq!(lan.host.mtu(), 1500);
        lan.deliver(MAC, &big(1400, own));
        assert_eq!(lan.host.mtu(), 1400);
        lan.deliver(MAC, &big(9, own));
        assert_eq!(lan.host.mtu(), 1280);
        lan.now += NARROW_MS;
        lan.run(10);
        assert_eq!(lan.host.mtu(), 1500);
        for (mtu, is) in [(1492u32, 1492), (9000, 1492), (1000, 1492)] {
            lan.router(&advert(1800, 0, &[&[&[MTU, 1, 0, 0][..], &mtu.to_be_bytes()].concat()]));
            assert_eq!(lan.host.mtu(), is);
        }
    }

    #[test]
    fn whatever_arrives_is_survived() {
        let mut state = 7u32;
        let mut draw = || { state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (state >> 8) as usize };
        let mut lan = Lan::online();
        for round in 0..40_000 {
            let mut message = vec![133 + (draw() % 5) as u8, 0];
            message.extend((0..draw() % 90).map(|_| [0, 1, 2, 3, 4, 5, 25, 64, 255][draw() % 9]));
            let to = [ip("2001:db8:1::77"), ALL_NODES][draw() % 2];
            let mut bytes = icmp(ip("fe80::1"), to, 255, &[message, vec![0; 4]].concat());
            if round % 3 == 0 { let at = draw() % bytes.len(); bytes[at] = draw() as u8; }
            if round % 5 == 0 { bytes.truncate(draw() % 100); }
            lan.deliver(if to == ALL_NODES { group_mac(to) } else { MAC }, &bytes);
            if round % 500 == 0 { lan.host.give_random([round + 1000; 8]); lan.run(500); }
        }
    }
}
