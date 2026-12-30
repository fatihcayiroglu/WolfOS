//! One network interface and everything that goes over it (ADR-0431,
//! ADR-0463): frames in, frames out. DHCP, ARP, IPv6, DNS and TCP are modules
//! of their own; this keeps them going side by side, for as long as the
//! machine is up.
//!
//! Pure logic: no hardware, no allocation, the caller's clock and random
//! numbers. A lost link freezes connections rather than ending them. When it
//! is back the addresses are confirmed first; what kept its address goes on,
//! the rest ends.
//!
//! A name is asked for in both kinds of address at once, IPv6 is tried first,
//! and an address that does not answer makes way for the next (RFC 8305,
//! one after the other). Nothing from outside reaches a program that did not
//! ask for it: a datagram socket hears only whom it speaks to, and a listener
//! only this network, unless it was opened wide.

#[cfg(test)]
#[path = "dhcp.rs"]
mod dhcp;
#[cfg(test)]
#[path = "dhcp6.rs"]
mod dhcp6;
#[cfg(test)]
#[path = "dns.rs"]
mod dns;
#[cfg(test)]
#[path = "net.rs"]
mod net;
#[cfg(test)]
#[path = "net6.rs"]
mod net6;
#[cfg(test)]
#[path = "tcp.rs"]
mod tcp;

#[cfg(not(test))]
use crate::{dhcp, dhcp6, dns, net, net6, tcp};
use dhcp::{Client, Lease, Step};
use net::{Arp, ArpOp, ETH_HEADER, ETHERTYPE_ARP, ETHERTYPE_IPV4, Ethernet, Handled, Host, IPV4_HEADER, IpAddr, Ipv4Addr, Ipv6Addr, Mac, PROTO_TCP, PROTO_UDP, UDP_HEADER, Udp};
use net6::{Interface, Way};
use wolfos_model::net_policy::{Filter, Mask, RULES, permits};
use tcp::{Ended, State};

/// Connections, listeners and datagram sockets, closing ones included.
pub const SLOTS: usize = 16;
/// Slots a listener's callers may not take.
const RESERVED: usize = 4;
const SEND: usize = 16 * 1024;
const RECEIVE: usize = 32 * 1024;
/// RFC 6298's first timeout; seven more tries take three quarters of a minute.
const TIMING: tcp::Timing = tcp::Timing { rto_ms: 1000, min_rto_ms: 200, max_rto_ms: 8000, retries: 7, time_wait_ms: 10_000 };
const DNS_TRIES: u8 = 3;
const DNS_WAIT_MS: u64 = 2000;
/// Once one kind of address is known, how long the other is waited for.
const DNS_OTHER_MS: u64 = 50;
const DNS_MAX: usize = 512;
const NAME_MAX: usize = 253;
/// Names whose addresses are remembered, how long at least and at most, and
/// the longest such name.
const REMEMBERED: usize = 16;
const REMEMBER_SECONDS: (u32, u32) = (1, 3600);
const REMEMBERED_NAME: usize = 64;
/// How long one address has to answer while there is another to try.
const ATTEMPT_MS: u64 = 3000;
/// Between the end of one DHCP attempt and the next one from the start.
const DHCP_PAUSE_MS: u64 = 5000;
const ARP_WAIT_MS: u64 = 1000;
/// Unanswered requests after which a new connection, or an open one, fails.
const ARP_TRIES: u32 = 3;
const ARP_TRIES_OPEN: u32 = 20;
/// How long a connection its program closed may take to finish.
const LINGER_MS: u64 = 60_000;
/// Callers of one listener that wait to be taken.
const BACKLOG: usize = 4;
/// Datagram sockets, and the datagrams each holds on their way in and out.
pub const POSTS: usize = 4;
const LETTERS_IN: usize = 8;
const LETTERS_OUT: usize = 4;
/// The largest datagram's data: it fits the smallest IPv6 packet every
/// network takes.
pub const MAX_LETTER: usize = 1232;

pub type End = (IpAddr, u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    NoName,
    /// The name server could not answer.
    NoAnswer,
    Offline,
    Unreachable,
    Reset,
    TimedOut,
    /// Every slot is held, or the port is.
    Busy,
    /// The firewall refuses it.
    Blocked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Connecting,
    Open,
    Finished,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Stream,
    Datagram,
}

/// Addresses of a name, the best first.
#[derive(Clone, Copy)]
struct Found {
    list: [IpAddr; 2 * dns::MAX_ADDRESSES],
    count: usize,
}

impl Found {
    const NONE: Self = Self { list: [IpAddr::V4(Ipv4Addr::UNSPECIFIED); 2 * dns::MAX_ADDRESSES], count: 0 };

    fn add(&mut self, ip: IpAddr) {
        if self.count < self.list.len() && !self.list[..self.count].contains(&ip) {
            self.list[self.count] = ip;
            self.count += 1;
        }
    }

    fn pop(&mut self) -> Option<IpAddr> {
        if self.count == 0 {
            return None;
        }
        let first = self.list[0];
        self.list.copy_within(1..self.count, 0);
        self.count -= 1;
        Some(first)
    }

    /// One kind after the other in turn, IPv6 first (RFC 8305 section 4).
    fn mixed(&self) -> Self {
        let mut out = Self::NONE;
        let known = &self.list[..self.count];
        let mut six = known.iter().filter(|ip| matches!(ip, IpAddr::V6(_)));
        let mut four = known.iter().filter(|ip| matches!(ip, IpAddr::V4(_)));
        for _ in 0..self.count {
            if let Some(ip) = six.next() { out.add(*ip) }
            if let Some(ip) = four.next() { out.add(*ip) }
        }
        out
    }
}

/// The two questions about a name.
const KINDS: [u16; 2] = [dns::TYPE_AAAA, dns::TYPE_A];

struct Lookup {
    name: [u8; NAME_MAX],
    len: usize,
    ids: [u16; 2],
    /// Questions without an answer yet.
    open: [bool; 2],
    /// Those sent in this round.
    asked: [bool; 2],
    port: u16,
    tries: u8,
    next: u64,
    found: Found,
    /// The shortest time an answer is good for.
    seconds: u32,
    /// The name exists, but not all its addresses may be used.
    settle_at: Option<u64>,
    /// An answer was too long for a datagram: the slot's connection asks.
    stream: bool,
    /// Bytes of answers read from it.
    read: usize,
}

impl Lookup {
    fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.len]).unwrap_or("")
    }
}

enum Stage {
    Free,
    Looking(Lookup),
    Tcp,
    Listening { port: u16, wide: bool },
    /// A datagram socket; one without a partner speaks to everybody.
    Post { post: usize, port: u16, partner: Option<End>, wide: bool },
    Failed(Failure),
}

type Tcp = tcp::Connection<&'static mut [u8], &'static mut [u8]>;

struct Slot {
    stage: Stage,
    kind: Kind,
    port: u16,
    /// The program closed it at this time; it finishes on its own.
    orphan: Option<u64>,
    /// The listener that has not handed it out yet.
    parent: Option<usize>,
    /// The firewall's rules about the program it belongs to, and whether the
    /// other side called.
    mask: Mask,
    inward: bool,
    /// Addresses to try after this one, and until when this one has time.
    others: Found,
    patience: Option<u64>,
    tcp: Tcp,
}

/// Memory for the connections, too much for the `Stack` to be made of.
pub struct Buffers {
    send: [[u8; SEND]; SLOTS],
    receive: [[u8; RECEIVE]; SLOTS],
}
impl Buffers {
    pub const fn new() -> Self {
        Self { send: [[0; SEND]; SLOTS], receive: [[0; RECEIVE]; SLOTS] }
    }
}

struct Letter {
    end: End,
    length: usize,
    data: [u8; MAX_LETTER],
}

/// Datagrams that wait, the oldest at `first`.
struct Letters<const N: usize> {
    ring: [Letter; N],
    first: usize,
    count: usize,
}

impl<const N: usize> Letters<N> {
    const EMPTY: Self = Self {
        ring: [const { Letter { end: (IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0), length: 0, data: [0; MAX_LETTER] } }; N], first: 0, count: 0,
    };

    fn push(&mut self, end: End, data: &[u8]) -> bool {
        let letter = &mut self.ring[(self.first + self.count) % N];
        let Some(room) = letter.data.get_mut(..data.len()).filter(|_| self.count < N) else { return false };
        room.copy_from_slice(data);
        (letter.end, letter.length) = (end, data.len());
        self.count += 1;
        true
    }

    fn front(&self) -> Option<(End, &[u8])> {
        let letter = &self.ring[self.first];
        (self.count != 0).then(|| (letter.end, &letter.data[..letter.length]))
    }

    fn pop(&mut self) {
        if self.count != 0 {
            (self.first, self.count) = ((self.first + 1) % N, self.count - 1);
        }
    }
}

struct Post {
    used: bool,
    received: Letters<LETTERS_IN>,
    sending: Letters<LETTERS_OUT>,
}

/// A name's addresses, for as long as its server said.
#[derive(Clone, Copy)]
struct Remembered {
    name: [u8; REMEMBERED_NAME],
    len: usize,
    found: Found,
    until: u64,
}

/// An address whose Ethernet address is being asked for.
#[derive(Clone, Copy)]
struct Asking {
    ip: Ipv4Addr,
    tries: u32,
    next: u64,
    /// Still wanted in this round of `output`.
    wanted: bool,
}

/// A segment for no connection: its sender is told so (RFC 9293 3.10.7.1).
#[derive(Clone, Copy)]
struct Refusal {
    from: IpAddr,
    to: IpAddr,
    header: tcp::Header,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub received: u64,
    pub sent: u64,
    pub dropped: u64,
    pub refused: u64,
    /// Leases granted for a new address, and times the link was lost.
    pub leases: u32,
    pub links_lost: u32,
}

/// Random numbers the caller gives, each used once.
const RANDOM: usize = 32;

pub struct Stack {
    mac: Mac,
    link: bool,
    /// The link came back and the lease is to be confirmed.
    confirm: bool,
    dhcp: Client,
    discover_at: u64,
    lease: Option<Lease>,
    host: Host,
    six: Interface,
    dhcp6: dhcp6::Client,
    /// The address DHCPv6 gave, and the one new connections used last.
    given: Option<Ipv6Addr>,
    global: Option<Ipv6Addr>,
    slots: [Slot; SLOTS],
    posts: [Post; POSTS],
    /// The slot whose turn it is to send.
    turn: usize,
    asking: [Option<Asking>; 4],
    refusals: [Option<Refusal>; 8],
    remembered: [Option<Remembered>; REMEMBERED],
    random: [u64; RANDOM],
    left: usize,
    identification: u16,
    filters: [Option<Filter>; RULES],
    pub counts: Counts,
}

/// Where a program may connect to.
fn reachable(ip: Ipv4Addr) -> bool {
    !matches!(ip.0[0], 0 | 127 | 224..)
}

/// `text` as an IPv4 address in the usual form, four plain numbers, or as
/// an IPv6 address.
fn literal(text: &str) -> Option<IpAddr> {
    if text.contains(':') {
        return Ipv6Addr::parse(text).map(IpAddr::V6);
    }
    let mut ip = [0; 4];
    let mut parts = text.split('.');
    for byte in &mut ip {
        let part = parts.next()?;
        if part.is_empty() || part.len() > 3 || part.len() > 1 && part.starts_with('0') || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *byte = part.parse().ok()?;
    }
    parts.next().is_none().then_some(IpAddr::V4(Ipv4Addr(ip)))
}

/// Where a packet for `ip` goes next, on this network or by its router.
fn hop(lease: &Lease, ip: Ipv4Addr) -> Option<Ipv4Addr> {
    if near(lease, ip) { Some(ip) } else { lease.router }
}

fn near(lease: &Lease, ip: Ipv4Addr) -> bool {
    let mask = lease.netmask.map_or(0xffff_ffff, |mask| u32::from_be_bytes(mask.0));
    (u32::from_be_bytes(ip.0) ^ u32::from_be_bytes(lease.address.0)) & mask == 0
}

impl Stack {
    /// Too large for a kernel stack: made where it stays, then `start`ed.
    pub const fn new() -> Self {
        Self {
            mac: Mac::ZERO,
            link: false,
            confirm: false,
            dhcp: Client::new(Mac::ZERO, 0),
            discover_at: 0,
            lease: None,
            host: Host::new(Mac::ZERO, Ipv4Addr::UNSPECIFIED),
            six: Interface::new(),
            dhcp6: dhcp6::Client::new(Mac::ZERO),
            given: None,
            global: None,
            slots: [const { Slot::FREE }; SLOTS],
            posts: [const { Post { used: false, received: Letters::EMPTY, sending: Letters::EMPTY } }; POSTS],
            turn: 0,
            asking: [None; 4],
            refusals: [None; 8],
            remembered: [None; REMEMBERED],
            random: [0; RANDOM],
            left: 0,
            identification: 0,
            filters: [None; RULES],
            counts: Counts { received: 0, sent: 0, dropped: 0, refused: 0, leases: 0, links_lost: 0 },
        }
    }

    /// Once, before anything else: the interface's address, and a number
    /// that names its DHCP exchanges.
    pub fn start(&mut self, mac: Mac, random: u32, buffers: &'static mut Buffers) {
        self.begin(mac, random);
        for ((slot, send), receive) in self.slots.iter_mut().zip(&mut buffers.send).zip(&mut buffers.receive) {
            slot.tcp.give(send, receive);
        }
    }

    fn begin(&mut self, mac: Mac, random: u32) {
        self.mac = mac;
        self.dhcp = Client::new(mac, random);
        self.dhcp6 = dhcp6::Client::new(mac);
        self.host = Host::new(mac, Ipv4Addr::UNSPECIFIED);
        self.six.start(mac);
        self.identification = random as u16;
    }

    /// The device was closed and opened again, as for the machine to sleep:
    /// it is as if the cable had been out. Another device has no address yet.
    #[cfg(any(test, protected_desktop))]
    pub fn reopen(&mut self, now: u64, mac: Mac, random: u32) {
        self.set_link(now, false);
        if mac != self.mac {
            (self.lease, self.given, self.global, self.discover_at) = (None, None, None, 0);
            self.begin(mac, random);
        }
    }

    #[cfg(protected_desktop)]
    pub fn mac(&self) -> Mac {
        self.mac
    }

    /// How many random numbers `give_random` takes now. They must be new and
    /// unpredictable: they make the ports, the sequence numbers, the queries'
    /// ids and the addresses (RFC 6056, RFC 9293 3.4.1, RFC 5452, RFC 8981).
    /// Without them nothing new is begun.
    pub fn wants_random(&self) -> usize {
        RANDOM - self.left
    }

    pub fn give_random(&mut self, random: u64) {
        if let Some(place) = self.random.get_mut(self.left) {
            *place = random;
            self.left += 1;
        }
    }

    fn draw(&mut self) -> Option<u64> {
        self.left = self.left.checked_sub(1)?;
        Some(core::mem::take(&mut self.random[self.left]))
    }

    pub fn link(&self) -> bool {
        self.link
    }

    pub fn lease(&self) -> Option<Lease> {
        self.lease
    }

    /// The IPv6 side: its addresses, router and name servers.
    pub fn six(&self) -> &Interface {
        &self.six
    }

    /// The name servers, in the order they are asked.
    pub fn servers(&self) -> impl Iterator<Item = IpAddr> {
        let own = self.lease.map(|lease| lease.address);
        let four = self.lease.and_then(|lease| lease.dns).filter(move |&ip| reachable(ip) && Some(ip) != own);
        let six = self.six.servers().chain(self.dhcp6.names().iter().copied());
        four.map(IpAddr::V4).into_iter().chain(six.filter(|ip| self.six.source(*ip).is_some()).map(IpAddr::V6))
    }

    /// The link as the device reports it now.
    pub fn set_link(&mut self, now: u64, up: bool) {
        if self.link && !up {
            self.counts.links_lost += 1;
            // Whatever is plugged in next may be another network.
            self.host.neighbours = net::Neighbours::new();
            (self.asking, self.refusals, self.remembered) = ([None; 4], [None; 8], [None; REMEMBERED]);
        }
        if self.link != up {
            self.six.set_link(now, up);
            self.dhcp6.stop();
        }
        self.confirm |= up && !self.link;
        self.link = up;
    }

    /// The address this host reaches `ip` from.
    fn source(&self, ip: IpAddr) -> Option<IpAddr> {
        match ip {
            IpAddr::V4(ip) => self.lease.filter(|lease| reachable(ip) && ip != lease.address).map(|lease| IpAddr::V4(lease.address)),
            IpAddr::V6(ip) => self.six.source(ip).map(IpAddr::V6),
        }
    }

    /// Whether `ip` is on this network, not behind a router.
    fn local(&self, ip: IpAddr) -> bool {
        match ip {
            IpAddr::V4(ip) => self.lease.is_some_and(|lease| near(&lease, ip)),
            IpAddr::V6(ip) => self.six.on_link(ip),
        }
    }

    /// The firewall's rules from now on. What they refuse ends at once.
    pub fn set_filters(&mut self, filters: [Option<Filter>; RULES], masks: impl Fn(usize) -> Option<Mask>) {
        self.filters = filters;
        for at in 0..SLOTS {
            // One its program closed, or has not taken, keeps to the rules
            // about everybody: whose it was is no longer known.
            let every = self.slots[at].parent.unwrap_or(at);
            self.slots[at].mask = masks(every).unwrap_or(Mask::MAX);
        }
        for at in 0..SLOTS {
            let slot = &self.slots[at];
            let ends = match slot.stage {
                Stage::Tcp if slot.tcp.state() != State::Closed => { let ((_, own), (ip, port)) = slot.tcp.ends(); Some((ip, if slot.inward { own } else { port })) }
                Stage::Post { partner, .. } => partner,
                _ => None,
            };
            let Some((ip, port)) = ends else { continue };
            if self.permits(at, slot.inward, ip, port) { continue }
            self.hang_up(at);
            let slot = &self.slots[at];
            if slot.orphan.is_some() || slot.parent.is_some() { self.reset(at) } else { self.block(at) }
        }
    }

    fn permits(&self, at: usize, inward: bool, ip: IpAddr, port: u16) -> bool {
        let ip = match ip {
            IpAddr::V4(ip) => core::net::IpAddr::from(ip.0),
            IpAddr::V6(ip) => core::net::IpAddr::from(ip.0),
        };
        permits(&self.filters, self.slots[at].mask, inward, ip, port)
    }

    /// The slot's program learns that the firewall ended it.
    fn block(&mut self, at: usize) {
        if let Stage::Post { post, .. } = self.slots[at].stage { self.posts[post].used = false }
        (self.slots[at].stage, self.slots[at].patience) = (Stage::Failed(Failure::Blocked), None);
    }

    /// Connect to `host`, a name or an address: a stream, or datagrams to
    /// and from it alone. `mask` is of the firewall's rules about whoever
    /// asks.
    pub fn connect(&mut self, now: u64, mask: Mask, kind: Kind, host: &str, port: u16) -> Result<usize, Failure> {
        if !self.link || self.lease.is_none() && self.six.link_local().is_none() {
            return Err(Failure::Offline);
        }
        let at = self.room().ok_or(Failure::Busy)?;
        if kind == Kind::Datagram && self.posts.iter().all(|post| post.used) {
            return Err(Failure::Busy);
        }
        if let Some(ip) = literal(host) {
            self.source(ip).ok_or(Failure::Unreachable)?;
            let mut found = Found::NONE;
            found.add(ip);
            self.prepare(at, mask, kind, port, found);
            return self.attempt(now, at).map(|()| at);
        }
        let mut name = [0; NAME_MAX];
        name.get_mut(..host.len()).ok_or(Failure::NoName)?.copy_from_slice(host.as_bytes());
        name.make_ascii_lowercase();
        // Refused here, not after three unanswerable questions.
        dns::query(0, host, dns::TYPE_A, &mut [0; DNS_MAX]).map_err(|_| Failure::NoName)?;
        let open = [self.six.global().is_some(), self.lease.is_some()];
        if open == [false; 2] {
            return Err(Failure::Offline);
        }
        if let Some(known) = self.remembered.iter().flatten().find(|known| now < known.until && known.name[..known.len] == name[..host.len()]) {
            let found = known.found;
            self.prepare(at, mask, kind, port, found);
            return self.attempt(now, at).map(|()| at);
        }
        self.servers().next().ok_or(Failure::NoAnswer)?;
        let random = self.draw().ok_or(Failure::Busy)?;
        let local = self.free_port(random as u16);
        self.prepare(at, mask, kind, port, Found::NONE);
        self.slots[at].stage = Stage::Looking(Lookup {
            name, len: host.len(), ids: [(random >> 16) as u16, (random >> 32) as u16], open, asked: [false; 2], port: local, tries: 0,
            next: now, found: Found::NONE, seconds: REMEMBER_SECONDS.1, settle_at: None, stream: false, read: 0,
        });
        Ok(at)
    }

    /// Nothing of the slot's last connection may be read through it.
    fn prepare(&mut self, at: usize, mask: Mask, kind: Kind, port: u16, others: Found) {
        let nowhere = (IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);
        let slot = &mut self.slots[at];
        slot.tcp.reopen(nowhere, nowhere, 0);
        (slot.mask, slot.inward, slot.kind, slot.port, slot.others) = (mask, false, kind, port, others);
        (slot.stage, slot.orphan, slot.parent, slot.patience) = (Stage::Free, None, None, None);
    }

    /// Begin with the next address of `at` that can be reached.
    fn attempt(&mut self, now: u64, at: usize) -> Result<(), Failure> {
        let mut why = Failure::Unreachable;
        while let Some(ip) = self.slots[at].others.pop() {
            let Some(own) = self.source(ip) else { continue };
            if !self.permits(at, false, ip, self.slots[at].port) {
                why = Failure::Blocked;
                continue;
            }
            let Some(random) = self.draw() else {
                why = Failure::Busy;
                break;
            };
            let local = self.free_port((random >> 32) as u16);
            let slot = &mut self.slots[at];
            slot.patience = (slot.others.count != 0).then_some(now + ATTEMPT_MS);
            if slot.kind == Kind::Stream {
                slot.tcp.reopen((own, local), (ip, slot.port), random as u32);
                slot.stage = Stage::Tcp;
                return Ok(());
            }
            let partner = Some((ip, slot.port));
            return self.open_post(at, local, partner, false);
        }
        self.slots[at].stage = Stage::Failed(why);
        Err(why)
    }

    fn open_post(&mut self, at: usize, port: u16, partner: Option<End>, wide: bool) -> Result<(), Failure> {
        let Some(post) = self.posts.iter().position(|post| !post.used) else {
            self.slots[at].stage = Stage::Failed(Failure::Busy);
            return Err(Failure::Busy);
        };
        let free = &mut self.posts[post];
        (free.used, free.received.count, free.sending.count) = (true, 0, 0);
        self.slots[at].stage = Stage::Post { post, port, partner, wide };
        Ok(())
    }

    /// Wait for callers on `port`: those of this network, or all if `wide`.
    /// It needs no network yet.
    pub fn listen(&mut self, mask: Mask, kind: Kind, port: u16, wide: bool) -> Result<usize, Failure> {
        let taken = self.slots.iter().any(|slot| match slot.stage {
            Stage::Listening { port: other, .. } => kind == Kind::Stream && other == port,
            Stage::Post { port: other, .. } => kind == Kind::Datagram && other == port,
            _ => false,
        });
        let at = self.room().filter(|_| !taken).ok_or(Failure::Busy)?;
        self.prepare(at, mask, kind, port, Found::NONE);
        match kind {
            Kind::Stream => self.slots[at].stage = Stage::Listening { port, wide },
            Kind::Datagram => {
                if let Err(why) = self.open_post(at, port, None, wide) {
                    self.slots[at].stage = Stage::Free;
                    return Err(why);
                }
            }
        }
        Ok(at)
    }

    /// The next caller of the listener `at`, once its connection stands.
    pub fn accept(&mut self, at: usize) -> Result<Option<usize>, Failure> {
        match self.owned(at).ok_or(Failure::Offline)?.stage {
            Stage::Listening { .. } => {}
            Stage::Failed(why) => return Err(why),
            _ => return Err(Failure::Unreachable),
        }
        let ready = |slot: &Slot| slot.parent == Some(at) && !matches!(slot.tcp.state(), State::SynReceived | State::Closed);
        let caller = self.slots.iter().position(ready);
        if let Some(caller) = caller {
            self.slots[caller].parent = None;
        }
        Ok(caller)
    }

    /// The other end of a connection.
    pub fn partner(&self, at: usize) -> Option<End> {
        match self.owned(at)?.stage {
            Stage::Tcp => Some(self.slots[at].tcp.ends().1),
            Stage::Post { partner, .. } => partner,
            _ => None,
        }
    }

    /// The addresses of the other end: the one in use, then those its name has
    /// besides.
    pub fn known_as(&self, at: usize, n: usize) -> Option<End> {
        let partner = self.partner(at)?;
        let Some(n) = n.checked_sub(1) else { return Some(partner) };
        let others = &self.slots[at].others;
        others.list[..others.count].get(n).map(|ip| (*ip, partner.1))
    }

    /// This end of a connection; of one for everybody only the port.
    pub fn own(&self, at: usize) -> Option<End> {
        match self.owned(at)?.stage {
            Stage::Tcp => Some(self.slots[at].tcp.ends().0),
            Stage::Post { port, partner, .. } => match partner {
                Some((ip, _)) => Some((self.source(ip)?, port)),
                None => Some((IpAddr::V4(Ipv4Addr::UNSPECIFIED), port)),
            },
            Stage::Listening { port, .. } => Some((IpAddr::V4(Ipv4Addr::UNSPECIFIED), port)),
            _ => None,
        }
    }

    /// A connection is held, or has not yet said goodbye.
    pub fn busy(&self) -> bool {
        self.slots.iter().any(|slot| match slot.stage {
            Stage::Free | Stage::Failed(_) | Stage::Listening { .. } => false,
            Stage::Looking(_) => true,
            Stage::Tcp => !matches!(slot.tcp.state(), State::Closed | State::TimeWait),
            Stage::Post { post, .. } => self.posts[post].sending.count != 0,
        })
    }

    /// A free slot; if none, that of the closed connection nearest its end.
    fn room(&self) -> Option<usize> {
        let ends = |slot: &Slot| match (&slot.stage, slot.orphan) {
            (Stage::Free, _) => 0,
            (Stage::Post { .. }, _) | (_, None) => u64::MAX,
            _ if slot.tcp.state() == State::TimeWait => 1,
            (_, Some(since)) => since.saturating_add(2),
        };
        (0..SLOTS).min_by_key(|&at| ends(&self.slots[at])).filter(|&at| ends(&self.slots[at]) != u64::MAX)
    }

    /// An unused port of the dynamic range (RFC 6335), from `random` on.
    fn free_port(&self, random: u16) -> u16 {
        let used = |used: u16| self.slots.iter().any(|slot| match slot.stage {
            Stage::Looking(ref lookup) => lookup.port == used || lookup.stream && slot.tcp.ends().0.1 == used,
            Stage::Tcp => slot.tcp.ends().0.1 == used,
            Stage::Listening { port, .. } | Stage::Post { port, .. } => port == used,
            Stage::Free | Stage::Failed(_) => false,
        });
        (0..=2 * SLOTS as u16).map(|n| 0xc000 | random.wrapping_add(n)).find(|&port| !used(port)).unwrap_or(0xc000)
    }

    fn owned(&self, at: usize) -> Option<&Slot> {
        self.slots.get(at).filter(|slot| slot.orphan.is_none() && slot.parent.is_none() && !matches!(slot.stage, Stage::Free))
    }

    pub fn phase(&self, at: usize) -> Result<Phase, Failure> {
        let slot = self.owned(at).ok_or(Failure::Offline)?;
        match slot.stage {
            Stage::Free => Err(Failure::Offline),
            Stage::Failed(why) => Err(why),
            Stage::Looking(_) => Ok(Phase::Connecting),
            Stage::Listening { .. } | Stage::Post { .. } => Ok(Phase::Open),
            Stage::Tcp => match (slot.tcp.ended(), slot.tcp.state()) {
                // The next address has its turn.
                (Some(_), _) if slot.patience.is_some() => Ok(Phase::Connecting),
                (Some(Ended::Reset), _) => Err(Failure::Reset),
                (Some(Ended::TimedOut), _) => Err(Failure::TimedOut),
                (None, State::SynSent) => Ok(Phase::Connecting),
                // This side may be done while the other is not.
                (None, State::Established | State::FinWait1 | State::FinWait2) => Ok(Phase::Open),
                (None, _) => Ok(Phase::Finished),
            },
        }
    }

    /// This side of a stream sends nothing after what it has written; what the
    /// other still sends is heard.
    pub fn finish(&mut self, at: usize) {
        if let Some(slot) = self.slots.get_mut(at).filter(|slot| matches!(slot.stage, Stage::Tcp)) {
            slot.tcp.close();
        }
    }

    pub fn unsent(&self, at: usize) -> usize {
        let Some(slot) = self.owned(at) else { return 0 };
        match slot.stage {
            Stage::Tcp => slot.tcp.unacknowledged(),
            Stage::Post { post, .. } => {
                let sending = &self.posts[post].sending;
                (0..sending.count).map(|n| sending.ring[(sending.first + n) % LETTERS_OUT].length).sum()
            }
            _ => 0,
        }
    }

    /// Queue as much of `data` as there is room for, or one whole datagram.
    pub fn send(&mut self, at: usize, data: &[u8]) -> Result<usize, Failure> {
        let phase = self.phase(at)?;
        match self.slots[at].stage {
            Stage::Tcp if phase != Phase::Connecting => Ok(self.slots[at].tcp.write(data)),
            Stage::Post { partner: Some(partner), .. } => self.send_to(at, partner, data),
            _ => Ok(0),
        }
    }

    /// Queue a datagram to `to`; 0 if there is no room now.
    pub fn send_to(&mut self, at: usize, to: End, data: &[u8]) -> Result<usize, Failure> {
        self.phase(at)?;
        let Stage::Post { post, port, partner, wide } = self.slots[at].stage else { return Err(Failure::Unreachable) };
        // One that may hear only this network cannot speak beyond it.
        if partner.is_some_and(|partner| partner != to) || partner.is_none() && !wide && !self.local(to.0) || self.source(to.0).is_none() {
            return Err(Failure::Unreachable);
        }
        // Who may not call is not answered either.
        if partner.is_none() && !self.permits(at, true, to.0, port) {
            return Err(Failure::Blocked);
        }
        Ok(if self.posts[post].sending.push(to, data) { data.len() } else { 0 })
    }

    /// What arrived and was not consumed, as far as it lies side by side; it
    /// outlives the connection's end. Of datagrams, the first.
    pub fn received(&self, at: usize) -> &[u8] {
        let Some(slot) = self.owned(at) else { return &[] };
        match slot.stage {
            Stage::Post { .. } => self.letter(at).map_or(&[], |(_, data)| data),
            Stage::Looking(_) => &[],
            _ => slot.tcp.received(),
        }
    }

    /// The first datagram that arrived, and who sent it.
    pub fn letter(&self, at: usize) -> Option<(End, &[u8])> {
        match self.owned(at)?.stage {
            Stage::Post { post, .. } => self.posts[post].received.front(),
            _ => None,
        }
    }

    /// Give up received bytes, or the first datagram whole.
    pub fn consume(&mut self, at: usize, bytes: usize) {
        let Some(slot) = self.slots.get_mut(at) else { return };
        match slot.stage {
            Stage::Post { post, .. } => self.posts[post].received.pop(),
            Stage::Looking(_) => {}
            _ => slot.tcp.consume(bytes.min(slot.tcp.waiting())),
        }
    }

    pub fn close(&mut self, now: u64, at: usize) {
        let Some(slot) = self.slots.get_mut(at) else { return };
        match slot.stage {
            Stage::Tcp if !matches!(slot.tcp.state(), State::SynSent | State::Closed) => {
                slot.orphan = Some(now);
                slot.tcp.close();
                // With a full buffer the other side could not even finish.
                slot.tcp.consume(slot.tcp.waiting());
            }
            Stage::Post { post, .. } if self.posts[post].sending.count != 0 => {
                slot.orphan = Some(now);
                self.posts[post].received.count = 0;
            }
            _ => self.reset(at),
        }
    }

    /// End a connection at once: nothing more of it is sent but a reset. A
    /// listener's callers that wait go with it.
    pub fn reset(&mut self, at: usize) {
        if at >= SLOTS {
            return;
        }
        self.hang_up(at);
        match self.slots[at].stage {
            Stage::Post { post, .. } => self.posts[post].used = false,
            Stage::Listening { .. } => {
                for child in 0..SLOTS {
                    if self.slots[child].parent == Some(at) { self.reset(child) }
                }
            }
            _ => {}
        }
        (self.slots[at].stage, self.slots[at].orphan, self.slots[at].parent) = (Stage::Free, None, None);
    }

    /// Give up the slot's TCP connection, if it has one.
    fn hang_up(&mut self, at: usize) {
        let slot = &mut self.slots[at];
        if slot.wired()
            && let Some(header) = slot.tcp.abort()
        {
            let ((from, _), (to, _)) = slot.tcp.ends();
            self.refuse(Refusal { from, to, header });
        }
    }

    /// Reset whatever is `busy` still.
    pub fn reset_all(&mut self) {
        for at in 0..SLOTS {
            self.reset(at);
        }
    }

    /// The user switched the network off: connections end, listeners wait for
    /// it to come back. A slot some program still names is not given away.
    pub fn hush(&mut self) {
        for at in 0..SLOTS {
            if !matches!(self.slots[at].stage, Stage::Tcp | Stage::Looking(_)) { continue }
            if self.slots[at].orphan.is_some() || self.slots[at].parent.is_some() {
                self.reset(at);
            } else {
                self.hang_up(at);
                (self.slots[at].stage, self.slots[at].patience) = (Stage::Failed(Failure::Offline), None);
            }
        }
    }

    /// Whether something may be due within less than the second that `output`
    /// can otherwise be left alone for, but for what a frame brings.
    pub fn hurries(&self, now: u64) -> bool {
        self.link
            && (self.confirm
                || self.refusing()
                || self.asking.iter().any(Option::is_some)
                || self.slots.iter().any(|slot| match slot.stage {
                    Stage::Free | Stage::Failed(_) | Stage::Listening { .. } => false,
                    Stage::Looking(_) => true,
                    Stage::Post { post, .. } => slot.orphan.is_some() || self.posts[post].sending.front().is_some(),
                    Stage::Tcp => slot.tcp.waits(now),
                }))
    }

    /// Resets wait to be sent.
    pub fn refusing(&self) -> bool {
        self.refusals.iter().any(Option::is_some)
    }

    /// End everything made from an address `lost` names, for want of it.
    fn lose(&mut self, lost: impl Fn(IpAddr) -> bool) {
        for slot in &mut self.slots {
            if !slot.wired() || !lost(slot.tcp.ends().0.0) { continue }
            if slot.orphan.take().is_some() || slot.parent.take().is_some() { slot.stage = Stage::Free } else { slot.fail(Failure::Offline) }
        }
        self.remembered = [None; REMEMBERED];
    }

    fn lose_address(&mut self, now: u64) {
        self.lease = None;
        self.host = Host::new(self.mac, Ipv4Addr::UNSPECIFIED);
        self.discover_at = now + DHCP_PAUSE_MS;
        self.lose(|ip| matches!(ip, IpAddr::V4(_)));
        if self.six.global().is_none() {
            for slot in &mut self.slots {
                if matches!(slot.stage, Stage::Looking(_)) { slot.fail(Failure::Offline) }
            }
        }
    }

    fn dhcp_step(&mut self, now: u64, step: Step) -> Option<usize> {
        match step {
            Step::Send(length) => return Some(length),
            Step::Bound(lease) => {
                // The client takes another address only after `Refused` or
                // `Expired`, which ended the connections made from this one.
                if self.lease.is_none() {
                    self.host = Host::new(self.mac, lease.address);
                    self.counts.leases += 1;
                }
                self.lease = Some(lease);
            }
            Step::Refused | Step::Expired => self.lose_address(now),
            Step::Dropped(_) => self.counts.dropped += 1,
            Step::Ignored => {}
        }
        None
    }

    /// Take one received frame. The length of the answer in `out`, if one
    /// must be sent at once.
    pub fn input(&mut self, now: u64, frame: &[u8], out: &mut [u8]) -> Option<usize> {
        self.counts.received += 1;
        self.host.neighbours.advance(now);
        if let Ok(ethernet) = Ethernet::parse(frame)
            && ethernet.ethertype == net6::ETHERTYPE_IPV6
        {
            match self.six.handle(now, &ethernet, out) {
                net6::Handled::Send(length) => return Some(length),
                net6::Handled::Dropped(_) => self.counts.dropped += 1,
                net6::Handled::Ignored => {}
                net6::Handled::Datagram { from, udp, .. } => self.datagram(now, IpAddr::V6(from), &udp),
                net6::Handled::Segment { from, to, bytes } => self.segment(now, IpAddr::V6(from), IpAddr::V6(to), bytes),
            }
            return None;
        }
        let step = self.dhcp.handle(now / 1000, frame, out);
        if step != Step::Ignored {
            return self.dhcp_step(now, step);
        }
        self.lease?;
        match self.host.handle(frame, out) {
            Handled::Send(length) => return Some(length),
            Handled::Dropped(_) => self.counts.dropped += 1,
            Handled::Ignored => {}
            Handled::Datagram { from, udp } => self.datagram(now, IpAddr::V4(from), &udp),
            Handled::Segment { from, bytes } => self.segment(now, IpAddr::V4(from), IpAddr::V4(self.host.ip), bytes),
        }
        None
    }

    fn datagram(&mut self, now: u64, from: IpAddr, udp: &Udp<'_>) {
        if udp.source_port == dhcp6::SERVER_PORT && udp.destination_port == dhcp6::CLIENT_PORT && matches!(from, IpAddr::V6(_)) {
            if let Some(event) = self.dhcp6.input(now, udp.data) { self.dhcp6_event(now, event) }
            return;
        }
        let end = (from, udp.source_port);
        if udp.source_port == dns::PORT {
            let mut servers = self.servers();
            let known = servers.any(|server| server == from);
            drop(servers);
            for slot in &mut self.slots {
                let Stage::Looking(lookup) = &mut slot.stage else { continue };
                if lookup.port != udp.destination_port || lookup.stream { continue }
                if known && !lookup.answer(now, udp.data) { self.counts.dropped += 1 }
                return;
            }
        }
        let near = self.local(from);
        for at in 0..SLOTS {
            let slot = &self.slots[at];
            let Stage::Post { post, port, partner, wide } = slot.stage else { continue };
            if port != udp.destination_port { continue }
            let welcome = match partner {
                Some(partner) => partner == end && !udp.data.is_empty(),
                None => (wide || near) && self.permits(at, true, from, port),
            };
            if !welcome || slot.orphan.is_some() || !self.posts[post].received.push(end, udp.data) { self.counts.dropped += 1 }
            return;
        }
    }

    /// Tell `to` that it has no connection here, unless too many are being
    /// told: then its own timeout does.
    fn refuse(&mut self, refusal: Refusal) -> bool {
        let free = self.refusals.iter_mut().find(|refusal| refusal.is_none());
        free.map(|free| *free = Some(refusal)).is_some()
    }

    fn segment(&mut self, now: u64, from: IpAddr, own: IpAddr, bytes: &[u8]) {
        let Ok(segment) = tcp::Segment::parse(bytes, from, own) else {
            self.counts.dropped += 1;
            return;
        };
        let ends = ((own, segment.destination_port), (from, segment.source_port));
        let slot = self.slots.iter_mut().find(|slot| slot.wired() && slot.tcp.ends() == ends);
        if let Some(slot) = slot
            && slot.tcp.state() != State::Closed
        {
            let _ = slot.tcp.input(from, &segment, now);
            // Nobody will read what a closed connection still gets.
            if slot.orphan.is_some() {
                slot.tcp.consume(slot.tcp.waiting());
            }
            return;
        }
        if segment.flags & tcp::RST != 0 {
            return;
        }
        if segment.flags & (tcp::SYN | tcp::ACK | tcp::FIN) == tcp::SYN && self.called(ends, &segment) {
            return;
        }
        let ends = |flag| u32::from(segment.flags & flag != 0);
        let (flags, seq, ack) = if segment.flags & tcp::ACK != 0 {
            (tcp::RST, segment.ack, 0)
        } else {
            let length = segment.payload.len() as u32 + ends(tcp::SYN) + ends(tcp::FIN);
            (tcp::RST | tcp::ACK, 0, segment.seq.wrapping_add(length))
        };
        let header = tcp::Header {
            source_port: segment.destination_port, destination_port: segment.source_port, seq, ack, flags, window: 0, mss: None,
        };
        self.counts.refused += u64::from(self.refuse(Refusal { from: own, to: from, header }));
    }

    /// Somebody calls: whether a listener is there for them. One with no
    /// room says nothing, and they try again.
    fn called(&mut self, (local, remote): (End, End), syn: &tcp::Segment) -> bool {
        let near = self.local(remote.0);
        let listener = (0..SLOTS).find(|&at| {
            let slot = &self.slots[at];
            matches!(slot.stage, Stage::Listening { port, wide } if port == local.1 && (wide || near)) && slot.orphan.is_none()
                && self.permits(at, true, remote.0, local.1)
        });
        let Some(listener) = listener else { return false };
        let waiting = |slot: &Slot| slot.parent == Some(listener);
        let free = self.slots.iter().filter(|slot| matches!(slot.stage, Stage::Free) || slot.orphan.is_some()).count();
        let at = if self.slots.iter().filter(|slot| waiting(slot)).count() < BACKLOG && free > RESERVED {
            self.room()
        } else {
            // A caller that never confirms gives way to a new one, so that a
            // flood of them keeps nobody out for long.
            self.slots.iter().position(|slot| waiting(slot) && slot.tcp.state() == State::SynReceived)
        };
        if let Some(at) = at
            && let Some(random) = self.draw()
        {
            self.prepare(at, self.slots[listener].mask, Kind::Stream, remote.1, Found::NONE);
            let slot = &mut self.slots[at];
            slot.inward = true;
            slot.tcp.answer(local, remote, random as u32, syn);
            (slot.stage, slot.parent) = (Stage::Tcp, Some(listener));
        }
        true
    }

    /// The Ethernet address for `ip`, or ask for it.
    fn way(&mut self, now: u64, ip: IpAddr) -> Way {
        let (ip, lease) = match (ip, self.lease) {
            (IpAddr::V6(ip), _) => return self.six.way(now, ip),
            (IpAddr::V4(ip), Some(lease)) => (ip, lease),
            _ => return Way::Lost,
        };
        let Some(hop) = hop(&lease, ip) else { return Way::Lost };
        if let Some(mac) = self.host.neighbours.lookup(hop) {
            return Way::To(mac);
        }
        if let Some(asked) = self.asking.iter_mut().flatten().find(|asking| asking.ip == hop) {
            asked.wanted = true;
        } else if let Some(free) = self.asking.iter_mut().find(|asking| asking.is_none()) {
            *free = Some(Asking { ip: hop, tries: 0, next: now, wanted: true });
        }
        Way::Wait
    }

    /// Give up on hops that did not answer, and forget questions nobody
    /// waits on.
    fn settle_asking(&mut self, now: u64) {
        let Some(lease) = self.lease else { return };
        for entry in 0..self.asking.len() {
            let Some(asking) = &mut self.asking[entry] else { continue };
            if !core::mem::replace(&mut asking.wanted, false) || self.host.neighbours.lookup(asking.ip).is_some() {
                self.asking[entry] = None;
                continue;
            }
            let asking = *asking;
            for at in 0..SLOTS {
                let slot = &self.slots[at];
                let patience = if slot.wired() && slot.tcp.state() != State::SynSent { ARP_TRIES_OPEN } else { ARP_TRIES };
                let IpAddr::V4(ip) = (match &slot.stage {
                    Stage::Tcp => slot.tcp.ends().1.0,
                    Stage::Looking(lookup) if lookup.stream => slot.tcp.ends().1.0,
                    // Its next question goes to the next server.
                    Stage::Looking(_) if self.servers().count() > 1 => continue,
                    Stage::Looking(_) => match self.servers().next() { Some(ip) => ip, None => continue },
                    _ => continue,
                }) else { continue };
                if asking.tries > patience && hop(&lease, ip) == Some(asking.ip) {
                    self.unreachable(now, at);
                }
            }
        }
    }

    /// There is no way to where `at` goes: the next address, or the end.
    fn unreachable(&mut self, now: u64, at: usize) {
        if self.slots[at].patience.is_some() {
            let _ = self.attempt(now, at);
        } else {
            self.slots[at].fail(Failure::Unreachable);
        }
    }

    fn dhcp6_event(&mut self, now: u64, event: dhcp6::Event) {
        match event {
            dhcp6::Event::Address { ip, preferred, valid } => {
                if self.given.is_some_and(|given| given != ip) { self.six.withdraw() }
                self.six.assign(now, ip, preferred, valid);
                self.given = Some(ip);
            }
            dhcp6::Event::Lost => {
                self.six.withdraw();
                self.given = None;
            }
            dhcp6::Event::Servers | dhcp6::Event::Nothing => {}
        }
    }

    /// The next frame of IPv6's own protocols.
    fn six_frame(&mut self, now: u64, random: u32, out: &mut [u8]) -> Option<usize> {
        if self.six.wants_random() && self.left >= 8 {
            let mut halves = [0; 8];
            for half in &mut halves { *half = self.draw()?; }
            self.six.give_random(halves);
        }
        if let Some(length) = self.six.output(now, out) {
            return Some(length);
        }
        if self.global != self.six.global() {
            // A name may have other addresses that can be reached now.
            self.global = self.six.global();
            self.remembered = [None; REMEMBERED];
        }
        let mut lost = [false; SLOTS];
        for (lost, slot) in lost.iter_mut().zip(&self.slots) {
            *lost = slot.wired() && matches!(slot.tcp.ends().0.0, IpAddr::V6(ip) if !self.six.holds(ip));
        }
        for at in (0..SLOTS).filter(|&at| lost[at]) {
            let slot = &mut self.slots[at];
            if slot.orphan.take().is_some() || slot.parent.take().is_some() { slot.stage = Stage::Free } else { slot.fail(Failure::Offline) }
        }
        if let Some(given) = self.given
            && !self.six.holds(given)
        {
            // Somebody else has it, or its time is over.
            self.dhcp6.decline(now);
            self.given = None;
        }
        let hints = self.six.hints().unwrap_or_default();
        if self.dhcp6.state() == dhcp6::State::Off && (hints.managed || hints.other) {
            self.dhcp6.start(now, hints.managed);
        }
        let source = self.six.link_local()?;
        let mut message = [0; dhcp6::MAX_MESSAGE];
        let (length, event) = self.dhcp6.output(now, random, &mut message);
        self.dhcp6_event(now, event);
        let message = &message[..length?];
        let Way::To(mac) = self.six.way(now, dhcp6::SERVERS) else { return None };
        self.six.frame(out, source, (mac, dhcp6::SERVERS), PROTO_UDP, 1, |out| {
            write_letter(out, IpAddr::V6(source), (IpAddr::V6(dhcp6::SERVERS), dhcp6::SERVER_PORT), dhcp6::CLIENT_PORT, message)
        })
    }

    /// Write the next frame to send to `out`; its length, or None when there
    /// is nothing to send now. `random` spreads DHCP's retries.
    pub fn output(&mut self, now: u64, random: u32, out: &mut [u8]) -> Option<usize> {
        self.host.neighbours.advance(now);
        if !self.link {
            return None;
        }
        let length = self.next_frame(now, random, out);
        self.counts.sent += u64::from(length.is_some());
        length
    }

    fn next_frame(&mut self, now: u64, random: u32, out: &mut [u8]) -> Option<usize> {
        let seconds = now / 1000;
        if core::mem::replace(&mut self.confirm, false) && self.lease.is_some() {
            return self.dhcp.link_restored(seconds, out).ok();
        }
        if matches!(self.dhcp.state(), dhcp::State::Idle | dhcp::State::Refused) {
            if now >= self.discover_at {
                return self.dhcp.discover(seconds, out).ok();
            }
        } else {
            let step = self.dhcp.poll(seconds, random, out);
            if let Some(length) = self.dhcp_step(now, step) {
                return Some(length);
            }
        }
        if let Some(length) = self.six_frame(now, random, out) {
            return Some(length);
        }
        for at in 0..self.refusals.len() {
            if let Some(refusal) = self.refusals[at].take()
                && self.usable(refusal.from)
                && let Way::To(mac) = self.way(now, refusal.to)
            {
                let Refusal { from, to, header } = refusal;
                return self.packet(out, from, (mac, to), PROTO_TCP, |out| tcp::write_segment(out, &header, &[], from, to).ok());
            }
        }
        for _ in 0..SLOTS {
            let at = self.turn;
            self.turn = (at + 1) % SLOTS;
            if let Some(length) = self.slot_output(now, at, out) {
                return Some(length);
            }
        }
        self.settle_asking(now);
        let lease = self.lease?;
        let asking = self.asking.iter_mut().flatten().find(|asking| now >= asking.next)?;
        asking.next = now + ARP_WAIT_MS;
        asking.tries += 1;
        let request = Arp { op: ArpOp::Request, sender_mac: self.mac, sender_ip: lease.address, target_mac: Mac::ZERO, target_ip: asking.ip };
        let length = request.write(&mut out[ETH_HEADER..]).ok()?;
        net::write_ethernet(out, Mac::BROADCAST, self.mac, ETHERTYPE_ARP, length).ok()
    }

    /// Whether packets may come from `own` now: while an address is only
    /// being confirmed nothing uses it.
    fn usable(&self, own: IpAddr) -> bool {
        match own {
            IpAddr::V4(own) => self.lease.is_some_and(|lease| lease.address == own) && !matches!(self.dhcp.state(), dhcp::State::Rebooting(_)),
            IpAddr::V6(own) => self.six.ready(own),
        }
    }

    /// A packet from `own` to `to` in its frame, around what `build` writes.
    fn packet(&mut self, out: &mut [u8], own: IpAddr, to: (Mac, IpAddr), protocol: u8, build: impl FnOnce(&mut [u8]) -> Option<usize>) -> Option<usize> {
        match (own, to.1) {
            (IpAddr::V4(own), IpAddr::V4(ip)) => {
                self.identification = self.identification.wrapping_add(1);
                let end = out.len().min(net::ETH_MAX_FRAME);
                let length = build(&mut out[ETH_HEADER + IPV4_HEADER..end])?;
                let length = net::write_ipv4(&mut out[ETH_HEADER..], own, ip, protocol, self.identification, length).ok()?;
                net::write_ethernet(out, to.0, self.mac, ETHERTYPE_IPV4, length).ok()
            }
            (IpAddr::V6(own), IpAddr::V6(ip)) => self.six.frame(out, own, (to.0, ip), protocol, 64, build),
            _ => None,
        }
    }

    /// The name of `at` is looked up: take what was found, or fail.
    fn settle_lookup(&mut self, now: u64, at: usize) {
        let Stage::Looking(lookup) = &self.slots[at].stage else { return };
        let done = lookup.open == [false; 2];
        if !done && lookup.settle_at.is_none_or(|settle| now < settle) {
            return;
        }
        let found = lookup.found.mixed();
        if done && lookup.len <= REMEMBERED_NAME && found.count != 0 {
            let mut name = [0; REMEMBERED_NAME];
            name[..lookup.len].copy_from_slice(&lookup.name[..lookup.len]);
            let entry = Remembered { name, len: lookup.len, found, until: now + u64::from(lookup.seconds.max(REMEMBER_SECONDS.0)) * 1000 };
            if let Some(place) = self.remembered.iter_mut().min_by_key(|place| place.map_or(0, |known| known.until)) {
                *place = Some(entry);
            }
        }
        self.hang_up(at);
        if found.count == 0 {
            self.slots[at].stage = Stage::Failed(Failure::NoName);
            return;
        }
        self.slots[at].others = found;
        let _ = self.attempt(now, at);
    }

    fn slot_output(&mut self, now: u64, at: usize, out: &mut [u8]) -> Option<usize> {
        if let Stage::Looking(_) = self.slots[at].stage {
            self.settle_lookup(now, at);
        }
        let slot = &mut self.slots[at];
        let gone = slot.wired() && slot.tcp.state() == State::Closed;
        if slot.parent.is_some() && gone || slot.orphan.is_some_and(|since| gone || now >= since + LINGER_MS) {
            self.reset(at);
            return None;
        }
        match slot.stage {
            Stage::Free | Stage::Failed(_) | Stage::Listening { .. } => return None,
            Stage::Looking(_) => return self.ask(now, at, out),
            Stage::Post { .. } => return self.post_output(now, at, out),
            Stage::Tcp => {}
        }
        if slot.tcp.state() == State::Established {
            slot.patience = None;
        }
        if slot.patience.is_some_and(|until| gone || now >= until) {
            let _ = self.attempt(now, at);
            if !matches!(self.slots[at].stage, Stage::Tcp) { return None }
        }
        self.tcp_output(now, at, out)
    }

    fn tcp_output(&mut self, now: u64, at: usize, out: &mut [u8]) -> Option<usize> {
        let slot = &mut self.slots[at];
        if slot.tcp.state() != State::TimeWait && !slot.tcp.wants_output(now) {
            return None;
        }
        let ((own, _), (to, _)) = slot.tcp.ends();
        if !self.usable(own) {
            return None;
        }
        let mac = match self.way(now, to) {
            Way::To(mac) => mac,
            Way::Wait => return None,
            Way::Lost => {
                if self.slots[at].tcp.state() == State::SynSent { self.unreachable(now, at) }
                return None;
            }
        };
        let six = matches!(to, IpAddr::V6(_));
        let mtu = self.six.mtu();
        // Taken out while the frame is built around it; no memory moves.
        let slot = &mut self.slots[at];
        if six { slot.tcp.limit(mtu - 60) }
        let mut segment = [0; net::ETH_MAX_FRAME];
        let length = slot.tcp.output(now, &mut segment).ok()??;
        self.packet(out, own, (mac, to), PROTO_TCP, |out| {
            out.get_mut(..length)?.copy_from_slice(&segment[..length]);
            Some(length)
        })
    }

    /// Ask a name server, by datagram or over the slot's connection.
    fn ask(&mut self, now: u64, at: usize, out: &mut [u8]) -> Option<usize> {
        let count = self.servers().count();
        let slot = &mut self.slots[at];
        let Stage::Looking(lookup) = &mut slot.stage else { return None };
        if lookup.stream {
            return self.ask_stream(now, at, out);
        }
        if now >= lookup.next {
            // Every server has its turn, and each at least one.
            if lookup.tries >= DNS_TRIES.max(count as u8) || count == 0 {
                if lookup.found.count != 0 {
                    lookup.settle_at = Some(now);
                } else {
                    slot.fail(Failure::NoAnswer);
                }
                return None;
            }
            lookup.tries += 1;
            lookup.next = now + DNS_WAIT_MS;
            lookup.asked = [false; 2];
        }
        let which = (0..2).find(|&n| lookup.open[n] && !lookup.asked[n])?;
        let turn = usize::from(lookup.tries.max(1) - 1) % count.max(1);
        let (port, id) = (lookup.port, lookup.ids[which]);
        let mut question = [0; DNS_MAX];
        let length = dns::query(id, lookup.name(), KINDS[which], &mut question).ok()?;
        let server = self.servers().nth(turn)?;
        let own = self.source(server).filter(|own| self.usable(*own))?;
        let way = self.way(now, server);
        let Stage::Looking(lookup) = &mut self.slots[at].stage else { return None };
        let mac = match way {
            Way::To(mac) => mac,
            Way::Wait => {
                // The time to find the server is not the server's.
                if count == 1 { lookup.next = now + DNS_WAIT_MS }
                return None;
            }
            Way::Lost => {
                lookup.next = now;
                return None;
            }
        };
        lookup.asked[which] = true;
        self.packet(out, own, (mac, server), PROTO_UDP, |out| write_letter(out, own, (server, dns::PORT), port, &question[..length]))
    }

    /// The same questions over TCP (RFC 7766), for answers too long for a
    /// datagram.
    fn ask_stream(&mut self, now: u64, at: usize, out: &mut [u8]) -> Option<usize> {
        let slot = &mut self.slots[at];
        let Stage::Looking(lookup) = &mut slot.stage else { return None };
        let fresh = slot.tcp.ends().1.1 == 0;
        if fresh {
            let server = self.servers().next();
            let own = server.and_then(|server| self.source(server));
            let (Some(server), Some(own), Some(random)) = (server, own, self.draw()) else {
                self.slots[at].fail(Failure::NoAnswer);
                return None;
            };
            let local = self.free_port((random >> 32) as u16);
            let slot = &mut self.slots[at];
            slot.tcp.reopen((own, local), (server, dns::PORT), random as u32);
            let Stage::Looking(lookup) = &mut slot.stage else { return None };
            for which in 0..2 {
                let mut question = [0; DNS_MAX + 2];
                if !lookup.open[which] { continue }
                let length = dns::query(lookup.ids[which], lookup.name(), KINDS[which], &mut question[2..]).ok()?;
                question[..2].copy_from_slice(&(length as u16).to_be_bytes());
                slot.tcp.write(&question[..length + 2]);
            }
            lookup.next = now + DNS_WAIT_MS * u64::from(DNS_TRIES);
            return self.tcp_output(now, at, out);
        }
        // Whole answers, each behind its length. They stay where they are,
        // side by side, for the ring is new.
        let mut bad = false;
        while let Some(rest) = slot.tcp.received().get(lookup.read..)
            && let Some((head, rest)) = rest.split_at_checked(2)
            && let Some(message) = rest.get(..usize::from(u16::from_be_bytes([head[0], head[1]])))
        {
            lookup.read += 2 + message.len();
            bad |= !lookup.answer(now, message);
        }
        let over = bad || now >= lookup.next || slot.tcp.ended().is_some() || slot.tcp.state() == State::CloseWait;
        if over && lookup.open != [false; 2] {
            self.hang_up(at);
            let Stage::Looking(lookup) = &mut self.slots[at].stage else { return None };
            if lookup.found.count != 0 {
                lookup.settle_at = Some(now);
            } else {
                self.slots[at].stage = Stage::Failed(Failure::NoAnswer);
            }
            return None;
        }
        self.tcp_output(now, at, out)
    }

    fn post_output(&mut self, now: u64, at: usize, out: &mut [u8]) -> Option<usize> {
        let Stage::Post { post, port, .. } = self.slots[at].stage else { return None };
        let Some((to, _)) = self.posts[post].sending.front() else {
            if self.slots[at].orphan.is_some() { self.reset(at) }
            return None;
        };
        let way = match self.source(to.0) {
            Some(own) if self.usable(own) => Some((own, self.way(now, to.0))),
            Some(_) => return None,
            None => None,
        };
        let (own, mac) = match way {
            Some((own, Way::To(mac))) => (own, mac),
            Some((_, Way::Wait)) => {
                // Not for ever: datagrams may be lost.
                let hop = self.asking.iter().flatten().any(|asking| asking.wanted && asking.tries > ARP_TRIES);
                if hop && matches!(to.0, IpAddr::V4(_)) { self.posts[post].sending.pop() }
                return None;
            }
            _ => {
                self.posts[post].sending.pop();
                return None;
            }
        };
        let mut data = [0; MAX_LETTER];
        let (_, letter) = self.posts[post].sending.front()?;
        let length = letter.len();
        data[..length].copy_from_slice(letter);
        self.posts[post].sending.pop();
        self.packet(out, own, (mac, to.0), PROTO_UDP, |out| write_letter(out, own, to, port, &data[..length]))
    }
}

/// A UDP datagram with `data` from `own`'s `port`.
fn write_letter(out: &mut [u8], own: IpAddr, to: End, port: u16, data: &[u8]) -> Option<usize> {
    out.get_mut(UDP_HEADER..UDP_HEADER + data.len())?.copy_from_slice(data);
    net::write_udp(out, own, to.0, port, to.1, data.len()).ok()
}

impl Lookup {
    /// Take a server's message; false if it is no answer to either question.
    fn answer(&mut self, now: u64, message: &[u8]) -> bool {
        for which in 0..2 {
            if !self.open[which] || self.tries == 0 { continue }
            match dns::Answer::parse(self.ids[which], self.name(), KINDS[which], message) {
                Ok(answer) => {
                    for ip in &answer.addresses[..answer.count] { self.found.add(*ip) }
                    self.seconds = self.seconds.min(answer.ttl);
                    self.settle_at.get_or_insert(now + DNS_OTHER_MS);
                }
                // There is no such name in either kind.
                Err(dns::Error::NoSuchName) => self.open = [false; 2],
                Err(dns::Error::NoAddress) => {}
                Err(dns::Error::TruncatedResponse) if !self.stream => {
                    self.stream = true;
                    return true;
                }
                Err(_) => continue,
            }
            self.open[which] = false;
            return true;
        }
        false
    }
}

impl Slot {
    const FREE: Self = {
        let nowhere = (IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);
        Self {
            stage: Stage::Free, kind: Kind::Stream, port: 0, orphan: None, parent: None, mask: Mask::MAX, inward: false, others: Found::NONE, patience: None,
            tcp: tcp::Connection::open(nowhere, nowhere, 0, TIMING, &mut [], &mut []),
        }
    };

    /// Its TCP connection is, or was, on the wire.
    fn wired(&self) -> bool {
        match &self.stage {
            Stage::Tcp => true,
            Stage::Looking(lookup) => lookup.stream && self.tcp.ends().1.1 != 0,
            _ => false,
        }
    }

    /// End it, unless it already ended by itself.
    fn fail(&mut self, why: Failure) {
        match self.stage {
            Stage::Free | Stage::Failed(_) => {}
            Stage::Tcp if self.tcp.state() == State::Closed && self.patience.is_none() => {}
            _ => self.stage = Stage::Failed(why),
        }
        self.patience = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use net::Ipv4;
    use std::collections::VecDeque;
    use tcp::{ACK, FIN, RST, SYN};

    const MAC: Mac = Mac([0x52, 0x54, 0, 0x12, 0x34, 0x56]);
    const ROUTER_MAC: Mac = Mac([2, 0, 0, 0, 0, 1]);
    const ROUTER: Ipv4Addr = Ipv4Addr([10, 0, 2, 2]);
    const DNS: Ipv4Addr = Ipv4Addr([10, 0, 2, 3]);
    const FAR: Ipv4Addr = Ipv4Addr([93, 184, 216, 34]);
    const DNS6: Ipv6Addr = Ipv6Addr([0x20, 1, 0xd, 0xb8, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x53]);
    const FAR6: Ipv6Addr = Ipv6Addr([0x2a, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9]);

    /// One TCP connection as its server sees it.
    #[derive(Debug)]
    struct Peer { local: End, guest: IpAddr, port: u16, next: u32, seq: u32, got: Vec<u8>, finished: bool, reset: bool }

    /// The network behind the wire: DHCP, a router, a name server and hosts
    /// that echo on port 7, refuse port 9 and never answer on port 10.
    struct Lan {
        stack: Stack,
        now: u64,
        address: Ipv4Addr,
        /// A router speaks IPv6 as well; it may send to DHCPv6.
        six: bool,
        managed: bool,
        /// Hosts reached by IPv6 do not answer.
        six_dead: bool,
        lease_seconds: u32,
        dhcp: bool,
        nak: bool,
        arp: bool,
        dns: bool,
        /// Frames for the stack, not yet delivered.
        inbox: VecDeque<Vec<u8>>,
        peers: Vec<Peer>,
        asked: Vec<Ipv4Addr>,
        /// Whom a query went to, its id, port and kind.
        queries: Vec<(IpAddr, u16, u16, u16)>,
        letters: Vec<(IpAddr, u16, Vec<u8>)>,
        random: u32,
    }

    impl Lan {
        fn new() -> Self {
            let mut stack = Stack::new();
            stack.start(MAC, 77, Box::leak(Box::new(Buffers::new())));
            Self {
                stack, now: 1000, address: Ipv4Addr([10, 0, 2, 15]), six: false, managed: false, six_dead: false, lease_seconds: 86400, dhcp: true,
                nak: false, arp: true, dns: true, inbox: VecDeque::new(), peers: vec![], asked: vec![], queries: vec![], letters: vec![], random: 1,
            }
        }
        fn online() -> Self {
            let mut lan = Self::new();
            lan.link(true);
            lan.run(3000);
            assert_eq!(lan.stack.lease().unwrap().address, lan.address);
            lan
        }
        /// The same with IPv6, or with nothing else.
        fn both(four: bool, managed: bool) -> Self {
            let mut lan = Self::new();
            (lan.six, lan.managed, lan.dhcp) = (true, managed, four);
            lan.link(true);
            lan.run(6000);
            assert_eq!((lan.stack.lease().is_some(), lan.stack.six().global().is_some()), (four, true));
            lan
        }
        fn link(&mut self, up: bool) { self.stack.set_link(self.now, up) }
        fn draw(&mut self) -> u32 {
            self.random = self.random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            self.random
        }
        fn fill(&mut self) {
            while self.stack.wants_random() != 0 {
                let random = u64::from(self.draw()) << 32 | u64::from(self.draw());
                self.stack.give_random(random ^ random >> 40);
            }
        }
        fn run(&mut self, ms: u64) {
            let mut out = [0; net::ETH_MAX_FRAME];
            for _ in 0..ms / 10 {
                self.now += 10;
                self.fill();
                for _ in 0..100 {
                    if let Some(frame) = self.inbox.pop_front() {
                        if self.stack.link()
                            && let Some(n) = self.stack.input(self.now, &frame, &mut out)
                        {
                            self.wire(&out[..n].to_vec());
                        }
                        continue;
                    }
                    let random = self.draw();
                    let Some(n) = self.stack.output(self.now, random, &mut out) else { break };
                    self.wire(&out[..n].to_vec());
                }
            }
        }
        fn connect(&mut self, host: &str, port: u16) -> Result<usize, Failure> {
            self.fill();
            self.stack.connect(self.now, Mask::MAX, Kind::Stream, host, port)
        }

        fn ip6_to(&mut self, from: Ipv6Addr, to: Ipv6Addr, protocol: u8, hops: u8, build: impl FnOnce(&mut [u8]) -> usize) {
            let mut out = vec![0; net::ETH_MAX_FRAME];
            let n = build(&mut out[ETH_HEADER + net6::HEADER..]);
            let n = net6::write_packet(&mut out[ETH_HEADER..], from, to, protocol, hops, n).unwrap();
            let mac = if to.is_multicast() { Mac([0x33, 0x33, to.0[12], to.0[13], to.0[14], to.0[15]]) } else { MAC };
            let n = net::write_ethernet(&mut out, mac, ROUTER_MAC, net6::ETHERTYPE_IPV6, n).unwrap();
            out.truncate(n);
            self.inbox.push_back(out);
        }
        fn send_ip(&mut self, from: IpAddr, to: IpAddr, protocol: u8, build: impl FnOnce(&mut [u8]) -> usize) {
            match (from, to) {
                (IpAddr::V4(from), IpAddr::V4(to)) => self.ip_to(from, to, protocol, |out, _, _| build(out)),
                (IpAddr::V6(from), IpAddr::V6(to)) => self.ip6_to(from, to, protocol, 64, build),
                _ => panic!(),
            }
        }
        fn ip_to(&mut self, from: Ipv4Addr, to: Ipv4Addr, protocol: u8, build: impl FnOnce(&mut [u8], Ipv4Addr, Ipv4Addr) -> usize) {
            let mut out = vec![0; net::ETH_MAX_FRAME];
            let n = build(&mut out[ETH_HEADER + IPV4_HEADER..], from, to);
            let n = net::write_ipv4(&mut out[ETH_HEADER..], from, to, protocol, 1, n).unwrap();
            let mac = if to == Ipv4Addr::BROADCAST { Mac::BROADCAST } else { MAC };
            let n = net::write_ethernet(&mut out, mac, ROUTER_MAC, ETHERTYPE_IPV4, n).unwrap();
            out.truncate(n);
            self.inbox.push_back(out);
        }
        fn udp(&mut self, from: (impl Into<IpAddr>, u16), to: (impl Into<IpAddr>, u16), data: &[u8]) {
            let (a, b) = (from.0.into(), to.0.into());
            self.send_ip(a, b, PROTO_UDP, |out| write_letter(out, a, (b, to.1), from.1, data).unwrap());
        }
        fn tcp(&mut self, peer: usize, flags: u8, payload: &[u8]) {
            let p = &mut self.peers[peer];
            let header = tcp::Header {
                source_port: p.local.1, destination_port: p.port, seq: p.seq, ack: p.next, flags, window: 4096,
                mss: (flags & SYN != 0).then_some(1460),
            };
            p.seq = p.seq.wrapping_add(payload.len() as u32 + u32::from(flags & (SYN | FIN) != 0));
            let (from, to) = (p.local.0, p.guest);
            self.send_ip(from, to, PROTO_TCP, |out| tcp::write_segment(out, &header, payload, from, to).unwrap());
        }

        /// A frame the stack sent.
        fn wire(&mut self, frame: &[u8]) {
            assert!(self.stack.link(), "sent without a link");
            let ethernet = Ethernet::parse(frame).unwrap();
            assert_eq!(ethernet.source, MAC);
            if ethernet.ethertype == ETHERTYPE_ARP {
                let arp = Arp::parse(ethernet.payload).unwrap();
                self.asked.push(arp.target_ip);
                if self.arp && arp.op == ArpOp::Request && [ROUTER, DNS].contains(&arp.target_ip) {
                    let mut out = vec![0; 60];
                    let reply = Arp { op: ArpOp::Reply, sender_mac: ROUTER_MAC, sender_ip: arp.target_ip, target_mac: MAC, target_ip: arp.sender_ip };
                    let n = reply.write(&mut out[ETH_HEADER..]).unwrap();
                    net::write_ethernet(&mut out, MAC, ROUTER_MAC, ETHERTYPE_ARP, n).unwrap();
                    self.inbox.push_back(out);
                }
                return;
            }
            let (source, destination, protocol, payload) = if ethernet.ethertype == net6::ETHERTYPE_IPV6 {
                let ip = net6::Packet::parse(ethernet.payload).unwrap();
                if ip.protocol == 58 { if self.six { self.icmp6(&ip) } return }
                (IpAddr::V6(ip.source), IpAddr::V6(ip.destination), ip.protocol, ip.payload)
            } else {
                let ip = Ipv4::parse(ethernet.payload).unwrap();
                (IpAddr::V4(ip.source), IpAddr::V4(ip.destination), ip.protocol, ip.payload)
            };
            if protocol == PROTO_UDP {
                let udp = Udp::parse(payload, source, destination).unwrap();
                match udp.destination_port {
                    dhcp::SERVER_PORT => self.dhcp(udp.data),
                    dhcp6::SERVER_PORT => self.dhcp6(source, &udp),
                    dns::PORT => self.dns(source, destination, &udp),
                    port => {
                        self.letters.push((destination, port, udp.data.to_vec()));
                        if port == 7 { self.udp((destination, 7), (source, udp.source_port), &udp.data.to_vec()) }
                    }
                }
                return;
            }
            assert_eq!((protocol, ethernet.destination), (PROTO_TCP, ROUTER_MAC));
            let segment = tcp::Segment::parse(payload, source, destination).unwrap();
            self.segment(source, destination, &segment);
        }

        /// The router and every neighbour: it answers for all of them.
        fn icmp6(&mut self, ip: &net6::Packet) {
            let router = six("fe80::1");
            let mut message = match ip.payload[0] {
                133 => {
                    let mut out = vec![134, 0, 0, 0, 64, if self.managed { 0x80 } else { 0 }, 7, 8, 0, 0, 0, 0, 0, 0, 0, 0];
                    out.extend([1, 1]);
                    out.extend(ROUTER_MAC.0);
                    out.extend([3, 4, 64, if self.managed { 0x80 } else { 0xc0 }, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
                    out.extend(six("2001:db8:1::").0);
                    if !self.managed { out.extend([25, 3, 0, 0, 0, 0, 7, 8]); out.extend(DNS6.0) }
                    out
                }
                135 if ip.source != Ipv6Addr::UNSPECIFIED => {
                    let mut out = vec![136, 0, 0, 0, 0x60, 0, 0, 0];
                    out.extend(&ip.payload[8..24]);
                    out.extend([2, 1]);
                    out.extend(ROUTER_MAC.0);
                    out
                }
                _ => return,
            };
            let from = if message[0] == 134 { router } else { let mut ip6 = [0; 16]; ip6.copy_from_slice(&message[8..24]); Ipv6Addr(ip6) };
            let to = if message[0] == 134 { six("ff02::1") } else { ip.source };
            let pseudo = net::pseudo_header(from.into(), to.into(), 58, message.len());
            let sum = net::checksum(&[pseudo.bytes(), &message]);
            message[2..4].copy_from_slice(&sum.to_be_bytes());
            self.ip6_to(from, to, 58, 255, |out| { out[..message.len()].copy_from_slice(&message); message.len() });
        }

        fn dhcp6(&mut self, guest: IpAddr, udp: &Udp) {
            assert!(self.managed);
            let mut reply = vec![if udp.data[0] == 1 { 2 } else { 7 }];
            reply.extend(&udp.data[1..18]);
            reply.extend([0, 2, 0, 4, 1, 2, 3, 4]);
            reply.extend([0, 3, 0, 40]);
            reply.extend(&MAC.0[2..]);
            reply.extend([0; 8]);
            reply.extend([0, 5, 0, 24]);
            reply.extend(six("2001:db8:1::d").0);
            reply.extend([0, 0, 14, 16, 0, 0, 28, 32, 0, 23, 0, 16]);
            reply.extend(DNS6.0);
            self.udp((six("fe80::1"), dhcp6::SERVER_PORT), (guest, dhcp6::CLIENT_PORT), &reply);
        }

        fn dhcp(&mut self, data: &[u8]) {
            if !self.dhcp { return }
            // The message type is always the first option.
            let kind = match (data[242], self.nak) { (1, _) => 2, (_, true) => 6, _ => 5 };
            let mut reply = vec![0; 236];
            reply[..3].copy_from_slice(&[2, 1, 6]);
            reply[4..8].copy_from_slice(&data[4..8]);
            if kind != 6 { reply[16..20].copy_from_slice(&self.address.0); }
            reply[28..34].copy_from_slice(&MAC.0);
            reply.extend(dhcp::COOKIE);
            reply.extend([53, 1, kind, 54, 4]);
            reply.extend(ROUTER.0);
            if kind != 6 {
                reply.extend([1, 4, 255, 255, 255, 0, 3, 4]);
                reply.extend(ROUTER.0);
                reply.extend([6, 4]);
                reply.extend(DNS.0);
                reply.extend([51, 4]);
                reply.extend(self.lease_seconds.to_be_bytes());
            }
            reply.push(255);
            self.udp((ROUTER, dhcp::SERVER_PORT), (Ipv4Addr::BROADCAST, dhcp::CLIENT_PORT), &reply);
        }

        fn dns(&mut self, guest: IpAddr, to: IpAddr, udp: &Udp) {
            assert!([DNS.into(), DNS6.into()].contains(&to));
            let id = u16::from_be_bytes([udp.data[0], udp.data[1]]);
            let kind = u16::from_be_bytes([udp.data[udp.data.len() - 4], udp.data[udp.data.len() - 3]]);
            self.queries.push((to, id, udp.source_port, kind));
            if !self.dns { return }
            let port = udp.source_port;
            // Off the path and too eager: neither may be believed.
            let router = if matches!(to, IpAddr::V4(_)) { ROUTER.into() } else { six("fe80::1").into() };
            for (from, id, port) in [(router, id, port), (to, id ^ 1, port), (to, id, port ^ 1)] {
                let lie = answer(udp.data, id, 0, Some([6, 6, 6, 6]));
                self.udp((from, dns::PORT), (guest, port), &lie);
            }
            let reply = Self::resolve(udp.data, false);
            self.udp((to, dns::PORT), (guest, port), &reply);
        }

        fn resolve(query: &[u8], stream: bool) -> Vec<u8> {
            let id = u16::from_be_bytes([query[0], query[1]]);
            let aaaa = query[query.len() - 3] == 28;
            match &query[13..13 + usize::from(query[12])] {
                b"long" if !stream => { let mut out = answer(query, id, 0, None); out[2] |= 2; out }
                b"long" if aaaa => answer(query, id, 0, None),
                b"broken" => answer(query, id, 2, None),
                b"wolfos" | b"self" | b"long" if aaaa => answer(query, id, 0, None),
                b"both" | b"six" if aaaa => answer6(query, id, FAR6),
                b"six" => answer(query, id, 0, None),
                b"wolfos" | b"both" | b"long" => answer(query, id, 0, Some(FAR.0)),
                b"self" => answer(query, id, 0, Some([127, 0, 0, 1])),
                _ => answer(query, id, 3, None),
            }
        }

        /// Call the guest's `port` from `from`.
        fn call(&mut self, from: IpAddr, port: u16) -> usize {
            let guest = self.stack.source(from).unwrap();
            self.random += 1;
            let local = (from, 20_000 + self.random as u16 % 10_000);
            self.peers.push(Peer { local, guest, port, next: 0, seq: 9000, got: vec![], finished: false, reset: false });
            let at = self.peers.len() - 1;
            self.tcp(at, SYN, &[]);
            at
        }

        fn segment(&mut self, guest: IpAddr, to: IpAddr, segment: &tcp::Segment) {
            let local = (to, segment.destination_port);
            if self.six_dead && matches!(to, IpAddr::V6(_)) { return }
            if segment.flags & (SYN | ACK) == SYN | ACK {
                let Some(at) = self.peers.iter().position(|p| p.local == local && p.port == segment.source_port) else { return };
                assert_eq!(segment.ack, self.peers[at].seq);
                self.peers[at].next = segment.seq.wrapping_add(1);
                return self.tcp(at, ACK, &[]);
            }
            if segment.flags & SYN != 0 {
                if local.1 == 10 { return }
                let at = self.peers.iter().position(|p| p.local == local && p.port == segment.source_port);
                let at = at.unwrap_or(self.peers.len());
                self.peers.truncate(at);
                self.peers.push(Peer { local, guest, port: segment.source_port, next: segment.seq.wrapping_add(1), seq: 5000, got: vec![], finished: false, reset: false });
                return self.tcp(at, if local.1 == 9 { RST | ACK } else { SYN | ACK }, &[]);
            }
            let Some(at) = self.peers.iter().position(|p| p.local == local && p.port == segment.source_port) else { return };
            let p = &mut self.peers[at];
            if segment.flags & RST != 0 { p.reset |= segment.seq == p.next; return }
            if segment.seq != p.next || segment.payload.is_empty() && segment.flags & FIN == 0 { return }
            p.next = p.next.wrapping_add(segment.payload.len() as u32);
            p.got.extend(segment.payload);
            if segment.flags & FIN != 0 {
                p.next = p.next.wrapping_add(1);
                p.finished = true;
                // One that says something after hearing the end, later more.
                if local.1 == 11 { return self.tcp(at, ACK, b"the rest") }
                return self.tcp(at, FIN | ACK, &[]);
            }
            let echo = segment.payload.to_vec();
            if local.1 == dns::PORT {
                let mut questions = &echo[..];
                while let [a, b, rest @ ..] = questions {
                    let (question, rest) = rest.split_at(usize::from(*a) << 8 | usize::from(*b));
                    let reply = Self::resolve(question, true);
                    // In two pieces, the length alone first.
                    self.tcp(at, ACK, &(reply.len() as u16).to_be_bytes());
                    self.tcp(at, ACK, &reply);
                    questions = rest;
                }
                return;
            }
            self.tcp(at, ACK, &echo);
        }
    }

    fn free(slot: &Slot) -> bool { matches!(slot.stage, Stage::Free) }

    fn answer(query: &[u8], id: u16, code: u8, ip: Option<[u8; 4]>) -> Vec<u8> {
        let mut out = query.to_vec();
        out[..2].copy_from_slice(&id.to_be_bytes());
        out[2..4].copy_from_slice(&[0x81, 0x80 | code]);
        out[7] = u8::from(ip.is_some());
        if let Some(ip) = ip {
            out.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
            out.extend(ip);
        }
        out
    }
    fn answer6(query: &[u8], id: u16, ip: Ipv6Addr) -> Vec<u8> {
        let mut out = answer(query, id, 0, None);
        out[7] = 1;
        out.extend([0xc0, 12, 0, 28, 0, 1, 0, 0, 0, 60, 0, 16]);
        out.extend(ip.0);
        out
    }
    fn six(text: &str) -> Ipv6Addr { Ipv6Addr::parse(text).unwrap() }

    #[test]
    fn a_device_that_was_closed_asks_for_its_address_again_and_another_for_a_new_one() {
        let mut lan = Lan::online();
        let (mac, lease) = (lan.stack.mac, lan.stack.lease());
        lan.stack.reopen(lan.now, mac, 7);
        assert!(!lan.stack.link() && lan.stack.lease() == lease);
        let before = lan.stack.counts.sent;
        lan.link(true);
        lan.run(3000);
        assert!(lan.stack.counts.sent > before);
        assert_eq!(lan.stack.lease().map(|lease| lease.address), lease.map(|lease| lease.address));
        lan.stack.reopen(lan.now, Mac([2, 0, 0, 0, 0, 9]), 8);
        assert!(lan.stack.lease().is_none() && !lan.stack.link());
    }

    #[test]
    fn a_name_becomes_a_stream_through_the_router() {
        let mut lan = Lan::online();
        let at = lan.connect("wolfos.test", 7).unwrap();
        assert_eq!(lan.stack.phase(at), Ok(Phase::Connecting));
        assert_eq!(lan.stack.send(at, b"early"), Ok(0));
        lan.run(100);
        assert_eq!(lan.stack.phase(at), Ok(Phase::Open));
        assert_eq!(lan.peers[0].local.0, FAR.into(), "no forged answer was believed");
        assert!(!lan.asked.contains(&FAR), "another network is reached by the router");
        let data: Vec<u8> = (0..9000u32).map(|n| (n * 7) as u8).collect();
        let (mut sent, mut back) = (0, vec![]);
        for _ in 0..1000 {
            sent += lan.stack.send(at, &data[sent..]).unwrap();
            lan.run(10);
            let n = lan.stack.received(at).len();
            back.extend(lan.stack.received(at));
            lan.stack.consume(at, n);
        }
        assert_eq!((back, lan.stack.unsent(at)), (data.clone(), 0));
        lan.stack.close(lan.now, at);
        assert_eq!(lan.stack.phase(at), Err(Failure::Offline), "not its program's any more");
        lan.run(12_000);
        assert!(lan.peers[0].finished && free(&lan.stack.slots[at]));
        assert_eq!(lan.peers[0].got, data);
    }

    #[test]
    fn one_side_may_be_done_while_the_other_goes_on() {
        let mut lan = Lan::online();
        let at = lan.connect("wolfos.test", 11).unwrap();
        lan.run(100);
        lan.stack.send(at, b"question").unwrap();
        lan.stack.finish(at);
        lan.run(100);
        assert!(lan.peers[0].finished);
        assert_eq!((lan.stack.phase(at), lan.stack.received(at).ends_with(b"the rest")), (Ok(Phase::Open), true));
        assert_eq!(lan.stack.send(at, b"more"), Ok(0), "it said that there is none");
        // As long as the other side takes.
        lan.run(60_000);
        assert_eq!(lan.stack.phase(at), Ok(Phase::Open));
        lan.tcp(0, FIN | ACK, &[]);
        lan.run(100);
        assert_eq!((lan.stack.phase(at), lan.stack.received(at).ends_with(b"the rest")), (Ok(Phase::Finished), true));
        lan.stack.close(lan.now, at);
        lan.run(100);
        assert!(!lan.peers[0].reset);
    }

    #[test]
    fn every_way_to_fail_has_its_reason() {
        let mut lan = Lan::online();
        for (host, port, why) in [
            ("no.such.name", 7, Failure::NoName),
            ("broken.test", 7, Failure::NoAnswer),
            ("self.test", 7, Failure::Unreachable),
            ("10.0.2.9", 7, Failure::Unreachable),
            ("93.184.216.34", 9, Failure::Reset),
            ("93.184.216.34", 10, Failure::TimedOut),
        ] {
            let at = lan.connect(host, port).unwrap();
            lan.run(60_000);
            assert_eq!(lan.stack.phase(at), Err(why), "{host}:{port}");
            assert_eq!(lan.stack.send(at, b"x"), Err(why));
            lan.stack.close(lan.now, at);
            assert!(free(&lan.stack.slots[at]));
        }
        for host in ["127.0.0.1", "0.0.0.0", "224.0.0.1", "255.255.255.255", "10.0.2.15"] {
            assert_eq!(lan.connect(host, 7), Err(Failure::Unreachable), "{host}");
        }
        for host in ["", "a..b", "-a.b", &"a".repeat(64), &"a.".repeat(127)] {
            assert_eq!(lan.connect(host, 7), Err(Failure::NoName), "{host}");
        }
        // Not addresses, whatever else reads them so.
        for host in ["1:2", "1.2.3", "1.2.3.4.5", "01.2.3.4", "256.1.1.1", "1.2.3.+4"] { assert_eq!(literal(host), None); }
        assert_eq!(literal("10.0.2.200"), Some(Ipv4Addr([10, 0, 2, 200]).into()));
        lan.dns = false;
        lan.queries.clear();
        let at = lan.connect("wolfos.test", 7).unwrap();
        lan.run(20_000);
        assert_eq!((lan.stack.phase(at), lan.queries.len()), (Err(Failure::NoAnswer), 3));
    }

    #[test]
    fn a_lost_link_freezes_streams_and_a_kept_address_revives_them() {
        let mut lan = Lan::online();
        let at = lan.connect("93.184.216.34", 7).unwrap();
        lan.run(100);
        lan.link(false);
        assert_eq!(lan.connect("93.184.216.34", 7), Err(Failure::Offline));
        assert_eq!(lan.stack.send(at, b"later"), Ok(5));
        lan.run(120_000);
        assert_eq!(lan.stack.phase(at), Ok(Phase::Open));
        lan.link(true);
        lan.run(9000);
        assert_eq!(lan.stack.received(at), b"later");
        assert_eq!((lan.stack.counts.leases, lan.stack.counts.links_lost), (1, 1));
    }

    #[test]
    fn another_network_ends_streams_and_works_at_once() {
        let mut lan = Lan::online();
        let refused = lan.connect("93.184.216.34", 9).unwrap();
        let at = lan.connect("93.184.216.34", 7).unwrap();
        lan.run(100);
        lan.link(false);
        lan.run(1000);
        (lan.nak, lan.address) = (true, Ipv4Addr([10, 0, 2, 77]));
        lan.link(true);
        lan.run(1000);
        assert_eq!(lan.stack.phase(at), Err(Failure::Offline));
        assert_eq!(lan.stack.phase(refused), Err(Failure::Reset), "the first reason stays");
        assert_eq!(lan.stack.lease(), None);
        lan.nak = false;
        lan.run(12_000);
        assert_eq!(lan.stack.lease().unwrap().address, lan.address);
        let at = lan.connect("wolfos.test", 7).unwrap();
        lan.run(1000);
        assert_eq!(lan.stack.phase(at), Ok(Phase::Open));
    }

    #[test]
    fn only_what_cannot_wait_for_a_frame_hurries() {
        let mut lan = Lan::online();
        lan.run(10_000);
        assert!(!lan.stack.hurries(lan.now));
        let at = lan.connect("wolfos.test", 7).unwrap();
        assert!(lan.stack.hurries(lan.now), "a name is looked up");
        lan.run(1000);
        assert_eq!(lan.stack.phase(at), Ok(Phase::Open));
        assert!(!lan.stack.hurries(lan.now), "a stream nobody speaks on");
        assert_eq!(lan.stack.send(at, b"hello"), Ok(5));
        assert!(lan.stack.hurries(lan.now));
        lan.run(1000);
        assert_eq!(lan.stack.received(at), b"hello");
        assert!(!lan.stack.hurries(lan.now), "said and answered");
        // Whoever does not answer is asked again.
        lan.arp = false;
        lan.connect("10.0.2.77", 7).unwrap();
        lan.run(500);
        assert!(lan.stack.hurries(lan.now));
        lan.stack.set_link(lan.now, false);
        assert!(!lan.stack.hurries(lan.now), "nothing can be sent");
        lan.stack.set_link(lan.now, true);
        assert!(lan.stack.hurries(lan.now));
    }

    #[test]
    fn what_nobody_reads_or_holds_is_still_answered() {
        let mut lan = Lan::online();
        let at = lan.connect("93.184.216.34", 7).unwrap();
        lan.run(100);
        // One buffer full at the close and another after it: unless both are
        // thrown away the other side has no room to finish.
        for _ in 0..2 {
            assert_eq!(lan.stack.send(at, &[1; SEND]), Ok(SEND));
            lan.run(1000);
        }
        assert_eq!(lan.stack.received(at).len(), RECEIVE);
        assert_eq!(lan.stack.send(at, &[2; SEND]), Ok(SEND));
        lan.stack.close(lan.now, at);
        lan.tcp(0, ACK, &[3; 1000]);
        lan.run(3000);
        assert!(lan.peers[0].finished);
        assert!(!free(&lan.stack.slots[at]) && lan.stack.slots[at].tcp.state() == State::TimeWait);
        // The other side goes on after a reset: it is told once more.
        let at = lan.connect("93.184.216.34", 7).unwrap();
        lan.run(100);
        let peer = lan.peers.len() - 1;
        lan.tcp(peer, RST | ACK, &[]);
        lan.run(100);
        assert_eq!(lan.stack.phase(at), Err(Failure::Reset));
        lan.tcp(peer, ACK, b"hello?");
        lan.run(100);
        assert!(lan.peers[peer].reset);
    }

    #[test]
    fn without_a_server_it_keeps_asking_and_an_ended_lease_ends_everything() {
        let mut lan = Lan::new();
        lan.run(1000);
        assert_eq!(lan.stack.counts.sent, 0, "nothing is sent without a link");
        lan.dhcp = false;
        lan.link(true);
        lan.run(300_000);
        assert!((3..60).contains(&lan.stack.counts.sent), "{}", lan.stack.counts.sent);
        assert_eq!(lan.connect("wolfos.test", 7), Err(Failure::Offline));
        (lan.dhcp, lan.lease_seconds) = (true, 60);
        lan.run(70_000);
        let at = lan.connect("wolfos.test", 7).unwrap();
        lan.run(200_000);
        assert_eq!(lan.stack.phase(at), Ok(Phase::Open), "renewed several times");
        assert_eq!(lan.stack.counts.leases, 1);
        lan.dhcp = false;
        lan.run(70_000);
        assert_eq!((lan.stack.phase(at), lan.stack.lease()), (Err(Failure::Offline), None));
    }

    #[test]
    fn a_program_may_leave_at_any_moment() {
        let mut lan = Lan::online();
        for wait in [0, 10, 20, 30, 50, 500] {
            for host in ["wolfos.test", "93.184.216.34"] {
                let at = lan.connect(host, 7).unwrap();
                lan.run(wait);
                let _ = lan.stack.send(at, b"bye");
                lan.stack.close(lan.now, at);
            }
        }
        assert!(lan.stack.busy());
        lan.run(80_000);
        assert!(!lan.stack.busy());
        assert!(lan.stack.slots.iter().all(free));
        assert!(lan.peers.iter().all(|p| p.finished || p.reset), "{:?}", lan.peers);
        // Closing connections make way for new ones; held ones do not.
        for _ in 0..SLOTS {
            let at = lan.connect("93.184.216.34", 7).unwrap();
            lan.run(50);
            lan.stack.close(lan.now, at);
        }
        let held: Vec<_> = (0..SLOTS).map(|_| lan.connect("93.184.216.34", 7).unwrap()).collect();
        assert_eq!(lan.connect("93.184.216.34", 7), Err(Failure::Busy));
        lan.run(1000);
        for at in held { assert_eq!(lan.stack.phase(at), Ok(Phase::Open)); }
    }

    #[test]
    fn a_reset_sends_nothing_queued_and_the_other_side_knows() {
        let mut lan = Lan::online();
        let at = lan.connect("93.184.216.34", 7).unwrap();
        let connecting = lan.connect("93.184.216.34", 10).unwrap();
        lan.run(100);
        lan.stack.send(at, b"never").unwrap();
        lan.stack.reset_all();
        assert!(!lan.stack.busy() && lan.stack.refusing());
        assert_eq!((lan.stack.phase(at), lan.stack.phase(connecting)), (Err(Failure::Offline), Err(Failure::Offline)));
        lan.run(100);
        assert!(lan.peers[0].reset && lan.peers[0].got.is_empty() && !lan.stack.refusing());
    }

    #[test]
    fn a_slot_taken_over_shows_nothing_of_the_last_program() {
        let mut lan = Lan::online();
        let old = lan.connect("93.184.216.34", 7).unwrap();
        lan.run(100);
        lan.stack.send(old, b"secret").unwrap();
        lan.run(100);
        assert_eq!(lan.stack.received(old), b"secret");
        lan.nak = true;
        lan.link(false);
        lan.link(true);
        lan.run(1000);
        assert_eq!(lan.stack.phase(old), Err(Failure::Offline));
        lan.stack.close(lan.now, old);
        lan.nak = false;
        lan.run(12_000);
        for host in ["no.such.name", "wolfos.test"] {
            let new = lan.connect(host, 10).unwrap();
            assert_eq!(new, old);
            for _ in 0..50 {
                assert_eq!((lan.stack.received(new), lan.stack.unsent(new)), (&[][..], 0));
                lan.run(100);
            }
            lan.stack.close(lan.now, new);
        }
    }

    #[test]
    fn a_silent_network_and_noise_do_no_harm() {
        let mut lan = Lan::online();
        lan.arp = false;
        lan.link(false);
        lan.link(true);
        lan.run(100);
        let at = lan.connect("wolfos.test", 7).unwrap();
        lan.run(10_000);
        assert_eq!(lan.stack.phase(at), Err(Failure::Unreachable));
        lan.arp = true;
        let at = lan.connect("wolfos.test", 7).unwrap();
        lan.run(1000);
        // Real frames with one to four bytes changed, and plain noise.
        let mut samples = vec![];
        let address = lan.address;
        lan.tcp(0, ACK, b"noise");
        lan.udp((DNS, dns::PORT), (address, 50_000), &answer(&[0; 30], 1, 0, Some(FAR.0)));
        samples.extend(lan.inbox.drain(..));
        let mut out = [0; net::ETH_MAX_FRAME];
        for round in 0..60_000 {
            let mut frame = samples[round % samples.len()].clone();
            for _ in 0..1 + lan.draw() % 4 {
                let at = lan.draw() as usize % frame.len();
                frame[at] = lan.draw() as u8;
            }
            if round % 5 == 0 { let n = lan.draw() as usize % 1514; frame = (0..n).map(|_| lan.draw() as u8).collect(); }
            let now = lan.now;
            let _ = lan.stack.input(now, &frame, &mut out);
        }
        assert_eq!(lan.stack.phase(at), Ok(Phase::Open));
        lan.run(1000);
        lan.stack.consume(at, usize::MAX);
        lan.stack.send(at, b"still here").unwrap();
        lan.run(3000);
        assert!(lan.stack.received(at).ends_with(b"still here"));
    }

    #[test]
    fn both_kinds_of_address_are_asked_for_and_ipv6_goes_first() {
        for managed in [false, true] {
            let mut lan = Lan::both(true, managed);
            if managed { assert_eq!(lan.stack.six().global(), Some(six("2001:db8:1::d"))) }
            assert_eq!(lan.stack.servers().collect::<Vec<_>>(), [IpAddr::V4(DNS), DNS6.into()]);
            let at = lan.connect("both.test", 7).unwrap();
            lan.run(200);
            assert_eq!((lan.stack.phase(at), lan.peers[0].local.0), (Ok(Phase::Open), FAR6.into()));
            assert_eq!(lan.queries.iter().map(|q| q.3).collect::<Vec<_>>(), [28, 1]);
            lan.stack.send(at, &[5; 6000]).unwrap();
            lan.run(200);
            assert_eq!(lan.stack.received(at), [5; 6000]);
            // Known now, in any spelling, for as long as its server said.
            let again = lan.connect("BOTH.test", 7).unwrap();
            lan.run(100);
            assert_eq!((lan.stack.phase(again), lan.queries.len()), (Ok(Phase::Open), 2));
            lan.run(61_000);
            lan.connect("both.test", 7).unwrap();
            lan.run(100);
            assert_eq!(lan.queries.len(), 4);
        }
        // A network with nothing but IPv6 is a network.
        let mut lan = Lan::both(false, false);
        let at = lan.connect("six.test", 7).unwrap();
        let old = lan.connect("93.184.216.34", 7);
        lan.run(200);
        assert_eq!((lan.stack.phase(at), old), (Ok(Phase::Open), Err(Failure::Unreachable)));
        let at = lan.connect("2a00::9", 9).unwrap();
        lan.run(200);
        assert_eq!(lan.stack.phase(at), Err(Failure::Reset));
        for host in ["::1", "ff02::1", "::", "::ffff:102:304"] { assert_eq!(lan.connect(host, 7), Err(Failure::Unreachable)); }
    }

    #[test]
    fn an_address_that_fails_makes_way_for_the_next() {
        // IPv6 leads nowhere, silently: after a while the old way is taken.
        let mut lan = Lan::both(true, false);
        lan.six_dead = true;
        let at = lan.connect("both.test", 7).unwrap();
        lan.run(1000);
        assert_eq!(lan.stack.phase(at), Ok(Phase::Connecting));
        lan.run(3000);
        assert_eq!((lan.stack.phase(at), lan.peers[0].local.0), (Ok(Phase::Open), FAR.into()));
        // Refused by both: at once, and once.
        lan.six_dead = false;
        let at = lan.connect("both.test", 9).unwrap();
        lan.run(100);
        assert_eq!(lan.stack.phase(at), Err(Failure::Reset));
        // One name server is silent, the other is asked.
        lan.queries.clear();
        lan.dns = false;
        let at = lan.connect("wolfos.test", 7).unwrap();
        lan.run(3000);
        lan.dns = true;
        lan.run(2000);
        assert_eq!(lan.stack.phase(at), Ok(Phase::Open));
        let asked: Vec<_> = lan.queries.iter().map(|q| q.0).collect();
        assert_eq!(asked, [DNS.into(), DNS.into(), DNS6.into(), DNS6.into(), DNS.into(), DNS.into()]);
    }

    #[test]
    fn an_answer_too_long_for_a_datagram_comes_over_a_stream() {
        let mut lan = Lan::both(true, false);
        let at = lan.connect("long.test", 7).unwrap();
        lan.run(300);
        assert_eq!(lan.stack.phase(at), Ok(Phase::Open));
        assert_eq!(lan.peers.iter().map(|p| p.local.1).collect::<Vec<_>>(), [53, 7]);
        assert!(lan.peers[0].reset, "the server's stream was ended");
        assert_eq!(lan.stack.received(at), b"", "none of it reaches the program");
    }

    #[test]
    fn datagrams_go_to_one_partner_and_only_it_is_heard() {
        let mut lan = Lan::both(true, false);
        lan.fill();
        let at = lan.stack.connect(lan.now, Mask::MAX, Kind::Datagram, "both.test", 7).unwrap();
        lan.run(200);
        assert_eq!((lan.stack.phase(at), lan.stack.partner(at)), (Ok(Phase::Open), Some((FAR6.into(), 7))));
        assert_eq!((lan.stack.send(at, b"one"), lan.stack.send(at, &[2; MAX_LETTER])), (Ok(3), Ok(MAX_LETTER)));
        assert_eq!((lan.stack.send(at, &[2; MAX_LETTER + 1]), lan.stack.unsent(at)), (Ok(0), MAX_LETTER + 3));
        let Stage::Post { port, .. } = lan.stack.slots[at].stage else { panic!() };
        let guest = lan.stack.source(FAR6.into()).unwrap();
        assert_eq!((lan.stack.known_as(at, 0), lan.stack.own(at)), (lan.stack.partner(at), Some((guest, port))));
        assert_eq!((lan.stack.known_as(at, 1), lan.stack.known_as(at, 2)), (Some((FAR.into(), 7)), None), "it has an older address too");
        for from in [(FAR6, 8), (six("2a00::8"), 7), (DNS6, 53)] { lan.udp(from, (guest, port), b"forged"); }
        lan.udp((FAR6, 7), (guest, port ^ 1), b"another port");
        lan.run(100);
        assert_eq!(lan.stack.received(at), b"one");
        lan.stack.consume(at, 1);
        assert_eq!(lan.stack.received(at), [2; MAX_LETTER], "each is whole");
        lan.stack.consume(at, 1);
        assert_eq!(lan.stack.received(at), b"");
        // More than there is room for is lost, not queued without end.
        for n in 0..20 { lan.udp((FAR6, 7), (guest, port), &[n]); }
        lan.run(10);
        assert_eq!((0..20).filter(|_| { let some = !lan.stack.received(at).is_empty(); lan.stack.consume(at, 1); some }).count(), LETTERS_IN);
        lan.stack.send(at, b"last").unwrap();
        lan.stack.close(lan.now, at);
        lan.run(100);
        assert_eq!(lan.letters.last().unwrap().2, b"last");
        assert!(free(&lan.stack.slots[at]) && lan.stack.posts.iter().all(|post| !post.used));
    }

    #[test]
    fn a_listener_takes_callers_of_this_network_only_unless_opened_wide() {
        let mut lan = Lan::both(true, false);
        let near = [IpAddr::V4(Ipv4Addr([10, 0, 2, 9])), six("2001:db8:1::9").into()];
        assert_eq!(lan.stack.listen(Mask::MAX, Kind::Stream, 80, false), Ok(0));
        assert_eq!(lan.stack.listen(Mask::MAX, Kind::Stream, 80, true), Err(Failure::Busy));
        for far in [IpAddr::V4(FAR), FAR6.into()] {
            let peer = lan.call(far, 80);
            lan.run(100);
            assert!(lan.peers[peer].next == 0 && lan.stack.accept(0) == Ok(None), "{far}");
        }
        lan.arp = true;
        for from in near {
            if let IpAddr::V4(ip) = from {
                let reply = Arp { op: ArpOp::Request, sender_mac: ROUTER_MAC, sender_ip: ip, target_mac: MAC, target_ip: lan.address };
                let mut out = vec![0; 60];
                let n = reply.write(&mut out[ETH_HEADER..]).unwrap();
                net::write_ethernet(&mut out, MAC, ROUTER_MAC, ETHERTYPE_ARP, n).unwrap();
                lan.inbox.push_back(out);
            }
            let peer = lan.call(from, 80);
            lan.run(100);
            let at = lan.stack.accept(0).unwrap().expect("a caller");
            assert_eq!(lan.stack.partner(at).unwrap().0, from);
            assert_eq!(lan.stack.accept(0), Ok(None));
            lan.tcp(peer, ACK, b"GET");
            lan.run(50);
            assert_eq!(lan.stack.received(at), b"GET");
            lan.stack.send(at, b"answer").unwrap();
            lan.stack.close(lan.now, at);
            lan.run(100);
            assert_eq!((&lan.peers[peer].got[..], lan.peers[peer].finished), (&b"answer"[..], true));
        }
        lan.stack.close(lan.now, 0);
        let peer = lan.call(near[1], 80);
        lan.run(100);
        assert_eq!(lan.peers[peer].next, 0, "nobody is there any more");
        let wide = lan.stack.listen(Mask::MAX, Kind::Stream, 80, true).unwrap();
        lan.call(FAR6.into(), 80);
        lan.run(100);
        assert!(lan.stack.accept(wide).unwrap().is_some());
        assert_eq!(lan.stack.accept(9), Err(Failure::Offline));
    }

    #[test]
    fn a_flood_of_callers_keeps_neither_programs_nor_callers_out() {
        let mut lan = Lan::both(true, false);
        let listener = lan.stack.listen(Mask::MAX, Kind::Stream, 80, true).unwrap();
        for n in 0..300u32 {
            // They never confirm, as forged ones cannot.
            let from = IpAddr::V6(Ipv6Addr((0x2a00u128 << 112 | u128::from(n)).to_be_bytes()));
            let guest = lan.stack.source(from).unwrap();
            let header = tcp::Header { source_port: 5, destination_port: 80, seq: n, ack: 0, flags: SYN, window: 9, mss: None };
            lan.send_ip(from, guest, PROTO_TCP, |out| tcp::write_segment(out, &header, &[], from, guest).unwrap());
            if n % 20 == 0 { lan.run(10); }
        }
        assert!(lan.stack.slots.iter().filter(|slot| slot.parent.is_some()).count() <= BACKLOG);
        let peer = lan.call(six("2a00:1::1").into(), 80);
        lan.run(100);
        assert!(lan.stack.accept(listener).unwrap().is_some() && !lan.peers[peer].reset);
        // Callers that wait are told when the listener goes.
        let waiting = lan.call(six("2a00:1::2").into(), 80);
        lan.run(100);
        lan.stack.close(lan.now, listener);
        lan.run(100);
        assert!(lan.peers[waiting].reset);
        // Even with every caller welcome, programs find a slot.
        let listeners: Vec<_> = (81..86).map(|port| lan.stack.listen(Mask::MAX, Kind::Stream, port, true).unwrap()).collect();
        for port in 81..86 { for _ in 0..4 { lan.call(six("2a00:1::3").into(), port); lan.run(20); } }
        assert_eq!(listeners.len(), 5);
        let at = lan.connect("both.test", 7).unwrap();
        lan.run(200);
        assert_eq!(lan.stack.phase(at), Ok(Phase::Open));
    }

    #[test]
    fn a_datagram_server_hears_its_network_and_answers() {
        let mut lan = Lan::both(true, false);
        let at = lan.stack.listen(Mask::MAX, Kind::Datagram, 5353, false).unwrap();
        assert_eq!(lan.stack.listen(Mask::MAX, Kind::Datagram, 5353, false), Err(Failure::Busy));
        let (near, guest) = (six("2001:db8:1::9"), lan.stack.source(FAR6.into()).unwrap());
        lan.udp((FAR6, 9), (guest, 5353), b"from outside");
        lan.udp((near, 9), (guest, 5353), b"");
        lan.udp((near, 9), (guest, 5353), b"hi");
        lan.run(20);
        assert_eq!(lan.stack.letter(at), Some(((near.into(), 9), &b""[..])));
        lan.stack.consume(at, 0);
        assert_eq!(lan.stack.letter(at), Some(((near.into(), 9), &b"hi"[..])));
        assert_eq!(lan.stack.send_to(at, (near.into(), 9), b"hello"), Ok(5));
        assert_eq!(lan.stack.send_to(at, (FAR6.into(), 9), b"hello"), Err(Failure::Unreachable));
        assert_eq!(lan.stack.send(at, b"to whom?"), Ok(0));
        lan.run(100);
        assert_eq!(lan.letters, [(near.into(), 9, b"hello".to_vec())]);
    }

    fn rules(text: &str) -> [Option<Filter>; RULES] {
        wolfos_model::net_policy::Policy::parse(text).unwrap().filters()
    }

    #[test]
    fn the_firewall_refuses_before_a_packet_goes_out_and_tries_the_next_address() {
        let mut lan = Lan::both(true, false);
        lan.stack.set_filters(rules("rule block out 93.184.216.0/24\nrule block out any 9\n"), |_| None);
        assert_eq!(lan.connect("93.184.216.34", 7), Err(Failure::Blocked));
        assert_eq!(lan.stack.connect(lan.now, Mask::MAX, Kind::Datagram, "2a00::9", 9), Err(Failure::Blocked));
        // A rule about somebody else is not this one's.
        let at = lan.stack.connect(lan.now, 2, Kind::Stream, "93.184.216.34", 7).unwrap();
        lan.run(200);
        assert_eq!(lan.stack.phase(at), Ok(Phase::Open));
        // Of a name's addresses, the one that may be reached.
        lan.stack.set_filters(rules("rule block out ::/0\n"), |_| None);
        assert_eq!(lan.stack.phase(at), Ok(Phase::Open), "nothing is said about it");
        let both = lan.connect("both.test", 7).unwrap();
        lan.run(300);
        assert_eq!(lan.stack.phase(both), Ok(Phase::Open));
        assert!(matches!(lan.stack.partner(both), Some((IpAddr::V4(_), 7))));
        let six = lan.connect("six.test", 7).unwrap();
        lan.run(300);
        assert_eq!(lan.stack.phase(six), Err(Failure::Blocked));
    }

    #[test]
    fn a_new_rule_ends_what_it_refuses_and_nothing_else() {
        let mut lan = Lan::both(true, false);
        let four = lan.connect("93.184.216.34", 7).unwrap();
        let own = lan.connect("2a00::9", 7).unwrap();
        let listener = lan.stack.listen(Mask::MAX, Kind::Stream, 80, true).unwrap();
        let (taken, waiting) = (lan.call(FAR6.into(), 80), lan.call(six("2a00:1::1").into(), 80));
        lan.run(200);
        let caller = lan.stack.accept(listener).unwrap().unwrap();
        lan.stack.set_filters(rules("rule block out 2a00::/16 7\nrule block in any 80\n"), |_| Some(3));
        assert_eq!(lan.stack.phase(four), Ok(Phase::Open));
        assert_eq!([own, caller].map(|at| lan.stack.phase(at)), [Err(Failure::Blocked); 2]);
        lan.run(200);
        assert!(lan.peers[taken].reset && lan.peers[waiting].reset, "both are told");
        assert_eq!(lan.stack.accept(listener), Ok(None));
        // Nobody new comes in; an outward rule would not have said so.
        let late = lan.call(six("2a00:1::2").into(), 80);
        lan.run(200);
        assert!(lan.peers[late].reset && lan.stack.accept(listener) == Ok(None));
    }

    #[test]
    fn a_network_switched_off_ends_connections_but_gives_no_slot_away() {
        let mut lan = Lan::both(true, false);
        let listener = lan.stack.listen(Mask::MAX, Kind::Stream, 80, true).unwrap();
        let open = lan.connect("93.184.216.34", 7).unwrap();
        lan.run(200);
        let looking = lan.connect("wolfos.test", 7).unwrap();
        lan.stack.hush();
        lan.run(20);
        assert!(lan.peers[0].reset, "the other side is told");
        lan.link(false);
        lan.link(true);
        lan.run(3000);
        let next = lan.connect("93.184.216.34", 7).unwrap();
        assert!(![listener, open, looking].contains(&next));
        assert_eq!([open, looking].map(|at| lan.stack.phase(at)), [Err(Failure::Offline); 2]);
        lan.call(FAR6.into(), 80);
        lan.run(200);
        assert!(lan.stack.accept(listener).unwrap().is_some());
    }

    #[test]
    fn datagrams_of_the_refused_are_neither_heard_nor_answered() {
        let mut lan = Lan::both(true, false);
        let at = lan.stack.listen(Mask::MAX, Kind::Datagram, 5353, true).unwrap();
        lan.stack.set_filters(rules("rule block in 2001:db8:1::9\n"), |_| None);
        let guest = lan.stack.source(FAR6.into()).unwrap();
        let (near, other) = (six("2001:db8:1::9"), six("2001:db8:1::a"));
        lan.udp((near, 9), (guest, 5353), b"hi");
        lan.udp((other, 9), (guest, 5353), b"ho");
        lan.run(20);
        assert_eq!(lan.stack.letter(at), Some(((other.into(), 9), &b"ho"[..])));
        assert_eq!(lan.stack.send_to(at, (near.into(), 9), b"x"), Err(Failure::Blocked));
        assert_eq!(lan.stack.send_to(at, (other.into(), 9), b"x"), Ok(1));
    }

    #[test]
    fn ipv6_streams_live_as_long_as_their_address() {
        let mut lan = Lan::both(true, false);
        let at = lan.connect("2a00::9", 7).unwrap();
        let four = lan.connect("93.184.216.34", 7).unwrap();
        lan.run(200);
        lan.link(false);
        lan.run(5000);
        lan.link(true);
        lan.stack.send(at, b"later").unwrap();
        lan.run(3000);
        assert_eq!(lan.stack.received(at), b"later");
        // Another network: neither address is there.
        lan.link(false);
        (lan.six, lan.nak) = (false, true);
        lan.link(true);
        lan.run(8000);
        assert_eq!((lan.stack.phase(at), lan.stack.phase(four)), (Err(Failure::Offline), Err(Failure::Offline)));
    }
}
