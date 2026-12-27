//! One network interface and the TCP connections over it (ADR-0431): frames
//! in, frames out. DHCP, ARP, DNS and TCP are the modules the NIC proofs run;
//! this keeps them going side by side, for as long as the machine is up.
//!
//! Pure logic: no hardware, no allocation, the caller's clock and random
//! numbers. A lost link freezes connections rather than ending them. When it
//! is back the lease is confirmed first; with the same address they go on,
//! with another, or without a lease, they end.

#[cfg(test)]
#[path = "dhcp.rs"]
mod dhcp;
#[cfg(test)]
#[path = "dns.rs"]
mod dns;
#[cfg(test)]
#[path = "net.rs"]
mod net;
#[cfg(test)]
#[path = "tcp.rs"]
mod tcp;

#[cfg(not(test))]
use crate::{dhcp, dns, net, tcp};
use dhcp::{Client, Lease, Step};
use net::{Arp, ArpOp, ETH_HEADER, ETHERTYPE_ARP, ETHERTYPE_IPV4, Handled, Host, IPV4_HEADER, Ipv4Addr, Mac, UDP_HEADER};
use tcp::{Ended, State};

/// Connections, closing ones included.
pub const SLOTS: usize = 8;
const BUFFER: usize = 4096;
/// RFC 6298's first timeout; six tries take half a minute.
const TIMING: tcp::Timing = tcp::Timing { rto_ms: 1000, max_rto_ms: 8000, retries: 5, time_wait_ms: 10_000 };
const DNS_TRIES: u8 = 3;
const DNS_WAIT_MS: u64 = 2000;
const DNS_MAX: usize = 512;
const NAME_MAX: usize = 253;
/// Between the end of one DHCP attempt and the next one from the start.
const DHCP_PAUSE_MS: u64 = 5000;
const ARP_WAIT_MS: u64 = 1000;
/// Unanswered requests after which a new connection, or an open one, fails.
const ARP_TRIES: u32 = 3;
const ARP_TRIES_OPEN: u32 = 20;
/// How long a connection its program closed may take to finish.
const LINGER_MS: u64 = 60_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    NoName,
    /// The name server could not answer.
    NoAnswer,
    Offline,
    Unreachable,
    Reset,
    TimedOut,
    /// Every slot is held.
    Busy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Connecting,
    Open,
    Finished,
}

struct Lookup {
    name: [u8; NAME_MAX],
    len: usize,
    id: u16,
    port: u16,
    /// The connection's initial sequence number, drawn with the rest.
    sequence: u32,
    server: Ipv4Addr,
    tries: u8,
    next: u64,
}

enum Stage {
    Free,
    Looking(Lookup),
    Tcp { remote: (Ipv4Addr, u16), local: u16 },
    Failed(Failure),
}

struct Slot {
    stage: Stage,
    port: u16,
    /// The program closed it at this time; it finishes on its own.
    orphan: Option<u64>,
    tcp: tcp::Connection<BUFFER, BUFFER>,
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
    to: (Ipv4Addr, u16),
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

pub struct Stack {
    mac: Mac,
    link: bool,
    /// The link came back and the lease is to be confirmed.
    confirm: bool,
    dhcp: Client,
    discover_at: u64,
    lease: Option<Lease>,
    host: Host,
    slots: [Slot; SLOTS],
    /// The slot whose turn it is to send.
    turn: usize,
    asking: [Option<Asking>; 4],
    refusals: [Option<Refusal>; SLOTS],
    identification: u16,
    pub counts: Counts,
}

/// Where a program may connect to.
fn reachable(ip: Ipv4Addr) -> bool {
    !matches!(ip.0[0], 0 | 127 | 224..)
}

/// `text` as an IPv4 address in the usual form; four plain numbers.
fn literal(text: &str) -> Option<Ipv4Addr> {
    let mut ip = [0; 4];
    let mut parts = text.split('.');
    for byte in &mut ip {
        let part = parts.next()?;
        if part.is_empty() || part.len() > 3 || part.len() > 1 && part.starts_with('0') || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *byte = part.parse().ok()?;
    }
    parts.next().is_none().then_some(Ipv4Addr(ip))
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
            slots: [const { Slot::FREE }; SLOTS],
            turn: 0,
            asking: [None; 4],
            refusals: [None; SLOTS],
            identification: 0,
            counts: Counts { received: 0, sent: 0, dropped: 0, refused: 0, leases: 0, links_lost: 0 },
        }
    }

    /// Once, before anything else: the interface's address, and a number
    /// that names its DHCP exchanges.
    pub fn start(&mut self, mac: Mac, random: u32) {
        self.mac = mac;
        self.dhcp = Client::new(mac, random);
        self.host = Host::new(mac, Ipv4Addr::UNSPECIFIED);
        self.identification = random as u16;
    }

    pub fn link(&self) -> bool {
        self.link
    }

    pub fn lease(&self) -> Option<Lease> {
        self.lease
    }

    /// The link as the device reports it now.
    pub fn set_link(&mut self, up: bool) {
        if self.link && !up {
            self.counts.links_lost += 1;
            // Whatever is plugged in next may be another network.
            self.host.neighbours = net::Neighbours::new();
            self.asking = [None; 4];
            self.refusals = [None; SLOTS];
        }
        self.confirm |= up && !self.link;
        self.link = up;
    }

    /// Connect to `host`, a name or an address. `random` must be new and
    /// unpredictable: it makes the ports, the sequence number and the query's
    /// id (RFC 6056, RFC 9293 3.4.1, RFC 5452).
    pub fn connect(&mut self, now: u64, host: &str, port: u16, random: [u32; 2]) -> Result<usize, Failure> {
        let lease = self.lease.filter(|_| self.link).ok_or(Failure::Offline)?;
        let at = self.room().ok_or(Failure::Busy)?;
        let local = self.free_port(random[1] as u16);
        if let Some(ip) = literal(host) {
            if !reachable(ip) || ip == lease.address {
                return Err(Failure::Unreachable);
            }
            self.slots[at].start(lease.address, (ip, port), local, random[0]);
        } else {
            let server = lease.dns.filter(|&ip| reachable(ip) && ip != lease.address).ok_or(Failure::NoAnswer)?;
            let mut name = [0; NAME_MAX];
            name.get_mut(..host.len()).ok_or(Failure::NoName)?.copy_from_slice(host.as_bytes());
            // Refused here, not after three unanswerable questions.
            dns::query(0, host, &mut [0; DNS_MAX]).map_err(|_| Failure::NoName)?;
            // Nothing of the slot's last connection may be read through it.
            self.slots[at].tcp.reopen((lease.address, local), (Ipv4Addr::UNSPECIFIED, port), random[0]);
            self.slots[at].stage = Stage::Looking(Lookup {
                name, len: host.len(), id: (random[1] >> 16) as u16, port: local, sequence: random[0], server, tries: 0, next: now,
            });
        }
        self.slots[at].port = port;
        self.slots[at].orphan = None;
        Ok(at)
    }

    /// A connection is held, or has not yet said goodbye.
    pub fn busy(&self) -> bool {
        self.slots.iter().any(|slot| match slot.stage {
            Stage::Free | Stage::Failed(_) => false,
            Stage::Looking(_) => true,
            Stage::Tcp { .. } => !matches!(slot.tcp.state(), State::Closed | State::TimeWait),
        })
    }

    /// A free slot; if none, that of the closed connection nearest its end.
    fn room(&self) -> Option<usize> {
        let ends = |slot: &Slot| match (&slot.stage, slot.orphan) {
            (Stage::Free, _) => 0,
            (_, None) => u64::MAX,
            _ if slot.tcp.state() == State::TimeWait => 1,
            (_, Some(since)) => since.saturating_add(2),
        };
        (0..SLOTS).min_by_key(|&at| ends(&self.slots[at])).filter(|&at| ends(&self.slots[at]) != u64::MAX)
    }

    /// An unused port of the dynamic range (RFC 6335), from `random` on.
    fn free_port(&self, random: u16) -> u16 {
        let used = |port: u16| self.slots.iter().any(|slot| match &slot.stage {
            Stage::Looking(lookup) => lookup.port == port,
            Stage::Tcp { local, .. } => *local == port,
            Stage::Free | Stage::Failed(_) => false,
        });
        (0..=SLOTS as u16).map(|n| 0xc000 | random.wrapping_add(n)).find(|&port| !used(port)).unwrap_or(0xc000)
    }

    fn owned(&self, at: usize) -> Option<&Slot> {
        self.slots.get(at).filter(|slot| slot.orphan.is_none() && !matches!(slot.stage, Stage::Free))
    }

    pub fn phase(&self, at: usize) -> Result<Phase, Failure> {
        let slot = self.owned(at).ok_or(Failure::Offline)?;
        match slot.stage {
            Stage::Free => Err(Failure::Offline),
            Stage::Failed(why) => Err(why),
            Stage::Looking(_) => Ok(Phase::Connecting),
            Stage::Tcp { .. } => match (slot.tcp.ended(), slot.tcp.state()) {
                (Some(Ended::Reset), _) => Err(Failure::Reset),
                (Some(Ended::TimedOut), _) => Err(Failure::TimedOut),
                (None, State::SynSent) => Ok(Phase::Connecting),
                (None, State::Established) => Ok(Phase::Open),
                (None, _) => Ok(Phase::Finished),
            },
        }
    }

    pub fn unsent(&self, at: usize) -> usize {
        self.owned(at).map_or(0, |slot| slot.tcp.unacknowledged())
    }

    pub fn send(&mut self, at: usize, data: &[u8]) -> Result<usize, Failure> {
        let phase = self.phase(at)?;
        if phase == Phase::Connecting { Ok(0) } else { Ok(self.slots[at].tcp.write(data)) }
    }

    /// What arrived and was not consumed; it outlives the connection's end.
    pub fn received(&self, at: usize) -> &[u8] {
        self.owned(at).map_or(&[], |slot| slot.tcp.received())
    }

    pub fn consume(&mut self, at: usize, bytes: usize) {
        if let Some(slot) = self.slots.get_mut(at) {
            slot.tcp.consume(bytes.min(slot.tcp.received().len()));
        }
    }

    pub fn close(&mut self, now: u64, at: usize) {
        let Some(slot) = self.slots.get_mut(at) else { return };
        match slot.stage {
            Stage::Tcp { .. } if !matches!(slot.tcp.state(), State::SynSent | State::Closed) => {
                slot.orphan = Some(now);
                slot.tcp.close();
                // With a full buffer the other side could not even finish.
                slot.tcp.consume(slot.tcp.received().len());
            }
            _ => slot.stage = Stage::Free,
        }
    }

    /// End a connection at once: nothing more of it is sent but a reset.
    pub fn reset(&mut self, at: usize) {
        let Some(slot) = self.slots.get_mut(at) else { return };
        if let Stage::Tcp { remote, .. } = slot.stage
            && let Some(header) = slot.tcp.abort()
        {
            self.refuse(remote, header);
        }
        (self.slots[at].stage, self.slots[at].orphan) = (Stage::Free, None);
    }

    /// Reset whatever is `busy` still.
    pub fn reset_all(&mut self) {
        for at in 0..SLOTS {
            self.reset(at);
        }
    }

    /// Resets wait to be sent.
    pub fn refusing(&self) -> bool {
        self.refusals.iter().any(Option::is_some)
    }

    /// End every connection for `why`; those nobody holds are forgotten.
    fn fail_all(&mut self, why: Failure) {
        for slot in &mut self.slots {
            if slot.orphan.take().is_some() { slot.stage = Stage::Free } else { slot.fail(why) }
        }
    }

    fn lose_address(&mut self, now: u64) {
        self.lease = None;
        self.host = Host::new(self.mac, Ipv4Addr::UNSPECIFIED);
        self.discover_at = now + DHCP_PAUSE_MS;
        self.fail_all(Failure::Offline);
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
        let step = self.dhcp.handle(now / 1000, frame, out);
        if step != Step::Ignored {
            return self.dhcp_step(now, step);
        }
        self.lease?;
        match self.host.handle(frame, out) {
            Handled::Send(length) => return Some(length),
            Handled::Dropped(_) => self.counts.dropped += 1,
            Handled::Ignored => {}
            Handled::Datagram { from, udp } if udp.source_port == dns::PORT => {
                let address = self.host.ip;
                for slot in &mut self.slots {
                    let Stage::Looking(lookup) = &slot.stage else { continue };
                    if lookup.server != from || lookup.port != udp.destination_port || lookup.tries == 0 {
                        continue;
                    }
                    let name = core::str::from_utf8(&lookup.name[..lookup.len]).unwrap_or("");
                    let (local, sequence, port) = (lookup.port, lookup.sequence, slot.port);
                    match dns::Answer::parse(lookup.id, name, udp.data) {
                        Ok(answer) => match answer.addresses[..answer.count].iter().find(|&&ip| reachable(ip) && ip != address) {
                            Some(&ip) => slot.start(address, (ip, port), local, sequence),
                            None => slot.fail(Failure::Unreachable),
                        },
                        Err(dns::Error::NoSuchName | dns::Error::NoAddress) => slot.fail(Failure::NoName),
                        // Another server's trouble; asked again when due.
                        Err(_) => self.counts.dropped += 1,
                    }
                    break;
                }
            }
            Handled::Datagram { .. } => {}
            Handled::Segment { from, bytes } => match tcp::Segment::parse(bytes, from, self.host.ip) {
                Ok(segment) => self.segment(now, from, &segment),
                Err(_) => self.counts.dropped += 1,
            },
        }
        None
    }

    /// Tell `to` that it has no connection here, unless too many are being
    /// told: then its own timeout does.
    fn refuse(&mut self, to: (Ipv4Addr, u16), header: tcp::Header) -> bool {
        let free = self.refusals.iter_mut().find(|refusal| refusal.is_none());
        free.map(|free| *free = Some(Refusal { to, header })).is_some()
    }

    fn segment(&mut self, now: u64, from: Ipv4Addr, segment: &tcp::Segment) {
        let to = (from, segment.source_port);
        let slot = self.slots.iter_mut().find(|slot| {
            matches!(slot.stage, Stage::Tcp { remote, local } if remote == to && local == segment.destination_port)
        });
        if let Some(slot) = slot
            && slot.tcp.state() != State::Closed
        {
            let _ = slot.tcp.input(from, segment, now);
            // Nobody will read what a closed connection still gets.
            if slot.orphan.is_some() {
                slot.tcp.consume(slot.tcp.received().len());
            }
            return;
        }
        if segment.flags & tcp::RST != 0 {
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
        self.counts.refused += u64::from(self.refuse(to, header));
    }

    /// Where a packet for `ip` goes next, on this network or by its router.
    fn hop(lease: &Lease, ip: Ipv4Addr) -> Option<Ipv4Addr> {
        let mask = lease.netmask.map_or(0xffff_ffff, |mask| u32::from_be_bytes(mask.0));
        let same = (u32::from_be_bytes(ip.0) ^ u32::from_be_bytes(lease.address.0)) & mask == 0;
        if same { Some(ip) } else { lease.router }
    }

    /// The Ethernet address for `ip`, or ask for it.
    fn next_mac(&mut self, now: u64, lease: &Lease, ip: Ipv4Addr) -> Option<Mac> {
        let hop = Self::hop(lease, ip)?;
        if let Some(mac) = self.host.neighbours.lookup(hop) {
            return Some(mac);
        }
        if let Some(asked) = self.asking.iter_mut().flatten().find(|asking| asking.ip == hop) {
            asked.wanted = true;
        } else if let Some(free) = self.asking.iter_mut().find(|asking| asking.is_none()) {
            *free = Some(Asking { ip: hop, tries: 0, next: now, wanted: true });
        }
        None
    }

    /// Give up on hops that did not answer, and forget questions nobody
    /// waits on.
    fn settle_asking(&mut self, lease: &Lease) {
        for entry in &mut self.asking {
            let Some(asking) = entry else { continue };
            if !core::mem::replace(&mut asking.wanted, false) || self.host.neighbours.lookup(asking.ip).is_some() {
                *entry = None;
                continue;
            }
            for slot in &mut self.slots {
                let (ip, patience) = match &slot.stage {
                    Stage::Looking(lookup) => (lookup.server, ARP_TRIES),
                    Stage::Tcp { remote, .. } if slot.tcp.state() == State::SynSent => (remote.0, ARP_TRIES),
                    Stage::Tcp { remote, .. } => (remote.0, ARP_TRIES_OPEN),
                    Stage::Free | Stage::Failed(_) => continue,
                };
                if asking.tries > patience && Self::hop(lease, ip) == Some(asking.ip) {
                    slot.fail(Failure::Unreachable);
                }
            }
        }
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
        let lease = self.lease?;
        // While the address is only being confirmed nothing else uses it.
        if matches!(self.dhcp.state(), dhcp::State::Rebooting(_)) {
            return None;
        }
        for at in 0..self.refusals.len() {
            if let Some(refusal) = self.refusals[at].take()
                && let Some(mac) = self.next_mac(now, &lease, refusal.to.0)
            {
                let to = refusal.to.0;
                self.identification = self.identification.wrapping_add(1);
                return ipv4(out, (self.mac, lease.address), (mac, to), net::PROTO_TCP, self.identification, |out| {
                    tcp::write_segment(out, &refusal.header, &[], lease.address, to).ok()
                });
            }
        }
        for _ in 0..SLOTS {
            let at = self.turn;
            self.turn = (at + 1) % SLOTS;
            if let Some(length) = self.slot_output(now, &lease, at, out) {
                return Some(length);
            }
        }
        self.settle_asking(&lease);
        let asking = self.asking.iter_mut().flatten().find(|asking| now >= asking.next)?;
        asking.next = now + ARP_WAIT_MS;
        asking.tries += 1;
        let request = Arp { op: ArpOp::Request, sender_mac: self.mac, sender_ip: lease.address, target_mac: Mac::ZERO, target_ip: asking.ip };
        let length = request.write(&mut out[ETH_HEADER..]).ok()?;
        net::write_ethernet(out, Mac::BROADCAST, self.mac, ETHERTYPE_ARP, length).ok()
    }

    fn slot_output(&mut self, now: u64, lease: &Lease, at: usize, out: &mut [u8]) -> Option<usize> {
        let slot = &mut self.slots[at];
        if slot.orphan.is_some_and(|since| slot.tcp.state() == State::Closed || now >= since + LINGER_MS) {
            (slot.stage, slot.orphan) = (Stage::Free, None);
        }
        let to = match &slot.stage {
            Stage::Free | Stage::Failed(_) => return None,
            Stage::Looking(lookup) if now < lookup.next => return None,
            Stage::Looking(lookup) if lookup.tries == DNS_TRIES => {
                slot.fail(Failure::NoAnswer);
                return None;
            }
            Stage::Looking(lookup) => lookup.server,
            Stage::Tcp { .. } if slot.tcp.state() != State::TimeWait && !slot.tcp.wants_output(now) => return None,
            Stage::Tcp { remote, .. } => remote.0,
        };
        let mac = self.next_mac(now, lease, to)?;
        self.identification = self.identification.wrapping_add(1);
        let (own, identification) = ((self.mac, lease.address), self.identification);
        let Slot { stage, tcp, .. } = &mut self.slots[at];
        if let Stage::Looking(lookup) = stage {
            lookup.tries += 1;
            lookup.next = now + DNS_WAIT_MS;
            return ipv4(out, own, (mac, to), net::PROTO_UDP, identification, |out| {
                let name = core::str::from_utf8(&lookup.name[..lookup.len]).ok()?;
                let length = dns::query(lookup.id, name, out.get_mut(UDP_HEADER..)?).ok()?;
                net::write_udp(out, lease.address, to, lookup.port, dns::PORT, length).ok()
            });
        }
        ipv4(out, own, (mac, to), net::PROTO_TCP, identification, |out| tcp.output(now, out).ok().flatten())
    }
}

/// An IPv4 packet from `own` to `to` in its frame, around what `build` writes.
fn ipv4(
    out: &mut [u8],
    own: (Mac, Ipv4Addr),
    to: (Mac, Ipv4Addr),
    protocol: u8,
    identification: u16,
    build: impl FnOnce(&mut [u8]) -> Option<usize>,
) -> Option<usize> {
    let end = out.len().min(net::ETH_MAX_FRAME);
    let length = build(&mut out[ETH_HEADER + IPV4_HEADER..end])?;
    let length = net::write_ipv4(&mut out[ETH_HEADER..], own.1, to.1, protocol, identification, length).ok()?;
    net::write_ethernet(out, to.0, own.0, ETHERTYPE_IPV4, length).ok()
}

impl Slot {
    const FREE: Self = {
        let nowhere = (Ipv4Addr::UNSPECIFIED, 0);
        Self { stage: Stage::Free, port: 0, orphan: None, tcp: tcp::Connection::open(nowhere, nowhere, 0, TIMING) }
    };

    fn start(&mut self, address: Ipv4Addr, remote: (Ipv4Addr, u16), local: u16, sequence: u32) {
        self.stage = Stage::Tcp { remote, local };
        self.tcp.reopen((address, local), remote, sequence);
    }


    /// End it, unless it already ended by itself.
    fn fail(&mut self, why: Failure) {
        match self.stage {
            Stage::Free | Stage::Failed(_) => {}
            Stage::Tcp { .. } if self.tcp.state() == State::Closed => {}
            _ => self.stage = Stage::Failed(why),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use net::{Ethernet, Ipv4, Udp};
    use std::collections::VecDeque;
    use tcp::{ACK, FIN, RST, SYN};

    const MAC: Mac = Mac([0x52, 0x54, 0, 0x12, 0x34, 0x56]);
    const ROUTER_MAC: Mac = Mac([2, 0, 0, 0, 0, 1]);
    const ROUTER: Ipv4Addr = Ipv4Addr([10, 0, 2, 2]);
    const DNS: Ipv4Addr = Ipv4Addr([10, 0, 2, 3]);
    const FAR: Ipv4Addr = Ipv4Addr([93, 184, 216, 34]);

    /// One TCP connection as its server sees it.
    #[derive(Debug)]
    struct Peer { local: (Ipv4Addr, u16), port: u16, next: u32, seq: u32, got: Vec<u8>, finished: bool, reset: bool }

    /// The network behind the wire: DHCP, a router, a name server and hosts
    /// that echo on port 7, refuse port 9 and never answer on port 10.
    struct Lan {
        stack: Stack,
        now: u64,
        address: Ipv4Addr,
        lease_seconds: u32,
        dhcp: bool,
        nak: bool,
        arp: bool,
        dns: bool,
        /// Frames for the stack, not yet delivered.
        inbox: VecDeque<Vec<u8>>,
        peers: Vec<Peer>,
        asked: Vec<Ipv4Addr>,
        queries: Vec<(u16, u16)>,
        random: u32,
    }

    impl Lan {
        fn new() -> Self {
            let mut stack = Stack::new();
            stack.start(MAC, 77);
            Self {
                stack, now: 1000, address: Ipv4Addr([10, 0, 2, 15]), lease_seconds: 86400, dhcp: true,
                nak: false, arp: true, dns: true, inbox: VecDeque::new(), peers: vec![], asked: vec![], queries: vec![], random: 1,
            }
        }
        fn online() -> Self {
            let mut lan = Self::new();
            lan.stack.set_link(true);
            lan.run(3000);
            assert_eq!(lan.stack.lease().unwrap().address, lan.address);
            lan
        }
        fn draw(&mut self) -> u32 {
            self.random = self.random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            self.random
        }
        fn run(&mut self, ms: u64) {
            let mut out = [0; net::ETH_MAX_FRAME];
            for _ in 0..ms / 10 {
                self.now += 10;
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
            let random = [self.draw(), self.draw()];
            self.stack.connect(self.now, host, port, random)
        }

        fn ip(&mut self, from: Ipv4Addr, protocol: u8, build: impl FnOnce(&mut [u8], Ipv4Addr, Ipv4Addr) -> usize) {
            let to = self.stack.lease().map_or(Ipv4Addr::BROADCAST, |l| l.address);
            self.ip_to(from, to, protocol, build);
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
        fn udp(&mut self, from: (Ipv4Addr, u16), to: (Ipv4Addr, u16), data: &[u8]) {
            self.ip_to(from.0, to.0, net::PROTO_UDP, |out, a, b| {
                out[UDP_HEADER..UDP_HEADER + data.len()].copy_from_slice(data);
                net::write_udp(out, a, b, from.1, to.1, data.len()).unwrap()
            });
        }
        fn tcp(&mut self, peer: usize, flags: u8, payload: &[u8]) {
            let p = &mut self.peers[peer];
            let header = tcp::Header {
                source_port: p.local.1, destination_port: p.port, seq: p.seq, ack: p.next, flags, window: 4096,
                mss: (flags & SYN != 0).then_some(1460),
            };
            p.seq = p.seq.wrapping_add(payload.len() as u32 + u32::from(flags & (SYN | FIN) != 0));
            let from = p.local.0;
            self.ip(from, net::PROTO_TCP, |out, a, b| tcp::write_segment(out, &header, payload, a, b).unwrap());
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
            let ip = Ipv4::parse(ethernet.payload).unwrap();
            if ip.protocol == net::PROTO_UDP {
                let udp = Udp::parse(ip.payload, ip.source, ip.destination).unwrap();
                if udp.destination_port == dhcp::SERVER_PORT { self.dhcp(udp.data) } else { self.dns(ip.source, ip.destination, &udp) }
                return;
            }
            assert_eq!((ip.protocol, ethernet.destination), (net::PROTO_TCP, ROUTER_MAC));
            let segment = tcp::Segment::parse(ip.payload, ip.source, ip.destination).unwrap();
            self.segment(ip.destination, &segment);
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

        fn dns(&mut self, guest: Ipv4Addr, to: Ipv4Addr, udp: &Udp) {
            assert_eq!((to, udp.destination_port), (DNS, dns::PORT));
            let id = u16::from_be_bytes([udp.data[0], udp.data[1]]);
            self.queries.push((id, udp.source_port));
            if !self.dns { return }
            let port = udp.source_port;
            // Off the path and too eager: neither may be believed.
            for (from, id, port) in [(ROUTER, id, port), (DNS, id ^ 1, port), (DNS, id, port ^ 1)] {
                let lie = answer(udp.data, id, 0, Some(Ipv4Addr([6, 6, 6, 6])));
                self.udp((from, dns::PORT), (guest, port), &lie);
            }
            let name = &udp.data[13..13 + usize::from(udp.data[12])];
            let reply = match name {
                b"wolfos" => answer(udp.data, id, 0, Some(FAR)),
                b"self" => answer(udp.data, id, 0, Some(Ipv4Addr([127, 0, 0, 1]))),
                b"broken" => answer(udp.data, id, 2, None),
                _ => answer(udp.data, id, 3, None),
            };
            self.udp((DNS, dns::PORT), (guest, port), &reply);
        }

        fn segment(&mut self, to: Ipv4Addr, segment: &tcp::Segment) {
            let local = (to, segment.destination_port);
            if segment.flags & SYN != 0 {
                if local.1 == 10 { return }
                let at = self.peers.iter().position(|p| p.local == local && p.port == segment.source_port);
                let at = at.unwrap_or(self.peers.len());
                self.peers.truncate(at);
                self.peers.push(Peer { local, port: segment.source_port, next: segment.seq.wrapping_add(1), seq: 5000, got: vec![], finished: false, reset: false });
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
                return self.tcp(at, FIN | ACK, &[]);
            }
            let echo = segment.payload.to_vec();
            self.tcp(at, ACK, &echo);
        }
    }

    fn free(slot: &Slot) -> bool { matches!(slot.stage, Stage::Free) }

    fn answer(query: &[u8], id: u16, code: u8, ip: Option<Ipv4Addr>) -> Vec<u8> {
        let mut out = query.to_vec();
        out[..2].copy_from_slice(&id.to_be_bytes());
        out[2..4].copy_from_slice(&[0x81, 0x80 | code]);
        out[7] = u8::from(ip.is_some());
        if let Some(ip) = ip {
            out.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
            out.extend(ip.0);
        }
        out
    }

    #[test]
    fn a_name_becomes_a_stream_through_the_router() {
        let mut lan = Lan::online();
        let at = lan.connect("wolfos.test", 7).unwrap();
        assert_eq!(lan.stack.phase(at), Ok(Phase::Connecting));
        assert_eq!(lan.stack.send(at, b"early"), Ok(0));
        lan.run(100);
        assert_eq!(lan.stack.phase(at), Ok(Phase::Open));
        assert_eq!(lan.peers[0].local.0, FAR, "no forged answer was believed");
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
        for host in ["1.2.3", "1.2.3.4.5", "01.2.3.4", "256.1.1.1", "1.2.3.+4"] { assert_eq!(literal(host), None); }
        assert_eq!(literal("10.0.2.200"), Some(Ipv4Addr([10, 0, 2, 200])));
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
        lan.stack.set_link(false);
        assert_eq!(lan.connect("93.184.216.34", 7), Err(Failure::Offline));
        assert_eq!(lan.stack.send(at, b"later"), Ok(5));
        lan.run(120_000);
        assert_eq!(lan.stack.phase(at), Ok(Phase::Open));
        lan.stack.set_link(true);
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
        lan.stack.set_link(false);
        lan.run(1000);
        (lan.nak, lan.address) = (true, Ipv4Addr([10, 0, 2, 77]));
        lan.stack.set_link(true);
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
    fn what_nobody_reads_or_holds_is_still_answered() {
        let mut lan = Lan::online();
        let at = lan.connect("93.184.216.34", 7).unwrap();
        lan.run(100);
        // One buffer full at the close and another after it: unless both are
        // thrown away the other side has no room to finish.
        assert_eq!(lan.stack.send(at, &[1; BUFFER]), Ok(BUFFER));
        lan.run(1000);
        assert_eq!(lan.stack.received(at).len(), BUFFER);
        assert_eq!(lan.stack.send(at, &[2; BUFFER]), Ok(BUFFER));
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
        lan.stack.set_link(true);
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
        lan.stack.set_link(false);
        lan.stack.set_link(true);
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
        lan.stack.set_link(false);
        lan.stack.set_link(true);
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
        lan.udp((DNS, dns::PORT), (address, 50_000), &answer(&[0; 30], 1, 0, Some(FAR)));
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
}
