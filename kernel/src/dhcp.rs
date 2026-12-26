//! DHCP client: one IPv4 lease on one Ethernet interface (ADR-0216).
//!
//! The client runs the four-message exchange: it broadcasts DHCPDISCOVER,
//! takes the first acceptable DHCPOFFER, broadcasts DHCPREQUEST for that
//! address naming that server, and is bound once that server answers with
//! DHCPACK for the same address. DHCPNAK from that server ends the attempt.
//! Like `net`, it reads and writes frames in caller-owned buffers, touches
//! no hardware and allocates nothing.
//!
//! The message layout (a 236-byte fixed part, the four-byte magic cookie,
//! then options) and the option and message-type numbers follow
//! `refs/libslirp-v4.7.0/bootp.h` and the Linux v6.12 client in
//! `refs/linux-v6.12/net-ipv4-ipconfig.c`; no code is copied from them.
//! Requests are padded to 300 bytes, the fixed part plus the 64-byte BOOTP
//! vendor area (`BOOTP_VENDOR_LEN` in `bootp.h`).
//!
//! A reply is refused rather than guessed at: a reply shorter than the fixed
//! part and cookie, without the cookie, whose options run past its end or
//! lack the end option, that repeats an option this client reads, gives a
//! read option the wrong length, or asks the client to look for options in
//! the file or server-name fields (option overload) is an error. Replies for
//! another transaction or another hardware address are ignored, and so is
//! every reply not sent by the server's own address from port 67 to port 68:
//! relay agents are not supported. Renewal, rebinding, lease expiry,
//! address-conflict checks and retransmission timing are left to the caller
//! and to later work.


#[cfg(test)]
#[path = "net.rs"]
mod net;

use crate::net::{
    Ethernet, Ipv4, Ipv4Addr, Mac, Udp, ETHERTYPE_IPV4, ETH_HEADER, IPV4_HEADER, PROTO_UDP, UDP_HEADER,
    write_ethernet, write_ipv4, write_udp,
};

/// The server's UDP port (`BOOTP_SERVER`).
pub const SERVER_PORT: u16 = 67;
/// The client's UDP port (`BOOTP_CLIENT`).
pub const CLIENT_PORT: u16 = 68;
/// `op` of a message from a client.
const OP_REQUEST: u8 = 1;
/// `op` of a message from a server.
const OP_REPLY: u8 = 2;
/// Hardware type of Ethernet.
const HTYPE_ETHERNET: u8 = 1;
/// The fixed part, from `op` to the end of `file`.
pub const FIXED_BYTES: usize = 236;
/// Marks the options as DHCP options (`RFC1533_COOKIE`).
pub const COOKIE: [u8; 4] = [99, 130, 83, 99];
/// The length of every message this client sends.
pub const MESSAGE_BYTES: usize = FIXED_BYTES + 64;
/// The length of every frame this client sends.
pub const FRAME_BYTES: usize = ETH_HEADER + IPV4_HEADER + UDP_HEADER + MESSAGE_BYTES;

const XID: usize = 4;
const CIADDR: usize = 12;
const YIADDR: usize = 16;
const CHADDR: usize = 28;
const OPTIONS: usize = FIXED_BYTES + COOKIE.len();

const OPT_PAD: u8 = 0;
const OPT_SUBNET_MASK: u8 = 1;
const OPT_ROUTER: u8 = 3;
const OPT_DNS: u8 = 6;
const OPT_REQUESTED_ADDRESS: u8 = 50;
const OPT_LEASE_TIME: u8 = 51;
const OPT_OVERLOAD: u8 = 52;
const OPT_MESSAGE_TYPE: u8 = 53;
const OPT_SERVER_ID: u8 = 54;
const OPT_PARAMETER_LIST: u8 = 55;
const OPT_RENEWAL_TIME: u8 = 58;
const OPT_REBINDING_TIME: u8 = 59;
const OPT_END: u8 = 255;

/// The options this client asks the server for.
const PARAMETERS: [u8; 4] = [OPT_SUBNET_MASK, OPT_ROUTER, OPT_DNS, OPT_LEASE_TIME];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Discover,
    Offer,
    Request,
    Ack,
    Nak,
}

impl Kind {
    const fn code(self) -> u8 {
        match self {
            Kind::Discover => 1,
            Kind::Offer => 2,
            Kind::Request => 3,
            Kind::Ack => 5,
            Kind::Nak => 6,
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            1 => Kind::Discover,
            2 => Kind::Offer,
            3 => Kind::Request,
            5 => Kind::Ack,
            6 => Kind::Nak,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Shorter than the fixed part and cookie, or options that run past
    /// the end or never reach the end option.
    Truncated,
    /// Not a server's message for Ethernet, a message type this client does
    /// not read, or option overload.
    Unsupported,
    /// The magic cookie is missing.
    BadCookie,
    /// A read option repeated or of the wrong length, or a message without
    /// a type.
    BadOption,
    /// An offer or acknowledgement without what the client needs from it:
    /// a server identifier, or a lease time in an acknowledgement.
    Incomplete,
    /// The output buffer is too small.
    NoRoom,
    /// Nothing to send in the client's present state: `resend` with no
    /// exchange under way, or `link_restored` with no lease held.
    #[cfg(any(test, feature = "virtio-net-link-smoke"))]
    NotWaiting,
}

/// A server's message, as far as this client reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply {
    pub kind: Kind,
    pub xid: u32,
    pub client: Mac,
    pub your: Ipv4Addr,
    pub server: Option<Ipv4Addr>,
    pub netmask: Option<Ipv4Addr>,
    pub router: Option<Ipv4Addr>,
    pub dns: Option<Ipv4Addr>,
    pub lease_seconds: Option<u32>,
    /// T1 and T2, when the server names them.
    pub renewal_seconds: Option<u32>,
    pub rebind_seconds: Option<u32>,
}

fn ip_at(bytes: &[u8], at: usize) -> Ipv4Addr {
    Ipv4Addr([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// Stores `value` in `slot`, refusing a second copy of the same option.
fn once<T>(slot: &mut Option<T>, value: T) -> Result<(), Error> {
    if slot.is_some() {
        return Err(Error::BadOption);
    }
    *slot = Some(value);
    Ok(())
}

/// Reads a four-byte address option; a router or DNS list (`list`) may hold
/// several, of which the first is kept.
fn address(value: &[u8], list: bool) -> Result<Ipv4Addr, Error> {
    let fits = if list { !value.is_empty() && value.len() % 4 == 0 } else { value.len() == 4 };
    if !fits {
        return Err(Error::BadOption);
    }
    Ok(ip_at(value, 0))
}

/// Reads a four-byte time option.
fn seconds(value: &[u8]) -> Result<u32, Error> {
    let bytes: [u8; 4] = value.try_into().map_err(|_| Error::BadOption)?;
    Ok(u32::from_be_bytes(bytes))
}

impl Reply {
    /// Reads a server's message carried in a UDP datagram.
    pub fn parse(data: &[u8]) -> Result<Self, Error> {
        if data.len() < OPTIONS {
            return Err(Error::Truncated);
        }
        if data[0] != OP_REPLY || data[1] != HTYPE_ETHERNET || usize::from(data[2]) != net_mac_bytes() {
            return Err(Error::Unsupported);
        }
        if data[FIXED_BYTES..OPTIONS] != COOKIE {
            return Err(Error::BadCookie);
        }
        let mut kind = None;
        let mut server = None;
        let mut netmask = None;
        let mut router = None;
        let mut dns = None;
        let mut lease_seconds = None;
        let mut renewal_seconds = None;
        let mut rebind_seconds = None;
        let mut at = OPTIONS;
        loop {
            let Some(&tag) = data.get(at) else {
                return Err(Error::Truncated);
            };
            if tag == OPT_PAD {
                at += 1;
                continue;
            }
            if tag == OPT_END {
                break;
            }
            let Some(&length) = data.get(at + 1) else {
                return Err(Error::Truncated);
            };
            let start = at + 2;
            let end = start + usize::from(length);
            let Some(value) = data.get(start..end) else {
                return Err(Error::Truncated);
            };
            match tag {
                OPT_MESSAGE_TYPE => {
                    if value.len() != 1 {
                        return Err(Error::BadOption);
                    }
                    let found = Kind::from_code(value[0]).ok_or(Error::Unsupported)?;
                    once(&mut kind, found)?;
                }
                OPT_SERVER_ID => once(&mut server, address(value, false)?)?,
                OPT_SUBNET_MASK => once(&mut netmask, address(value, false)?)?,
                OPT_ROUTER => once(&mut router, address(value, true)?)?,
                OPT_DNS => once(&mut dns, address(value, true)?)?,
                OPT_LEASE_TIME => once(&mut lease_seconds, seconds(value)?)?,
                OPT_RENEWAL_TIME => once(&mut renewal_seconds, seconds(value)?)?,
                OPT_REBINDING_TIME => once(&mut rebind_seconds, seconds(value)?)?,
                OPT_OVERLOAD => return Err(Error::Unsupported),
                _ => {}
            }
            at = end;
        }
        let mut client = [0u8; 6];
        client.copy_from_slice(&data[CHADDR..CHADDR + 6]);
        Ok(Self {
            kind: kind.ok_or(Error::BadOption)?,
            xid: u32::from_be_bytes([data[XID], data[XID + 1], data[XID + 2], data[XID + 3]]),
            client: Mac(client),
            your: ip_at(data, YIADDR),
            server,
            netmask,
            router,
            dns,
            lease_seconds,
            renewal_seconds,
            rebind_seconds,
        })
    }
}

const fn net_mac_bytes() -> usize {
    crate::net::MAC_BYTES
}

/// An address a host may own or a server may send from.
fn unicast(ip: Ipv4Addr) -> bool {
    ip != Ipv4Addr::UNSPECIFIED && ip != Ipv4Addr::BROADCAST && !ip.is_multicast()
}

/// Lease timing, in seconds, with the defaults of FreeBSD 14.1's dhclient
/// (`refs/freebsd-14.1/sbin-dhclient-clparse.c`, `top_level_config`).
/// The first wait for an answer.
pub const INITIAL_INTERVAL: u64 = 3;
/// The longest wait before it is drawn again (see `backoff`).
pub const BACKOFF_CUTOFF: u64 = 15;
/// How long a DHCPREQUEST for an offer is resent before starting again
/// with DHCPDISCOVER (`reboot_timeout`).
pub const REQUEST_TIMEOUT: u64 = 10;
/// Shorter leases are taken as this long (`dhclient.c`, `dhcpack`).
pub const MIN_LEASE: u32 = 60;

/// The next wait after a send that waited `interval`: the first is
/// `INITIAL_INTERVAL`, each later one adds up to twice the last, and one
/// past the cutoff is drawn again from `BACKOFF_CUTOFF / 2` up to
/// `BACKOFF_CUTOFF * 3 / 2` (`dhclient.c`, `send_discover`; `send_request`
/// draws that last one modulo the grown wait instead, which is unbounded).
/// `random` is any value the caller cannot predict; it only spreads clients
/// out, so a weak source is enough.
pub fn backoff(interval: u64, random: u32) -> u64 {
    let random = u64::from(random >> 2);
    let next = if interval == 0 { INITIAL_INTERVAL } else { interval + random % (2 * interval) };
    if next > BACKOFF_CUTOFF { BACKOFF_CUTOFF / 2 + random % BACKOFF_CUTOFF } else { next }
}

/// What the server granted. `seconds`, `renew_seconds` and `rebind_seconds`
/// count from the acknowledgement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lease {
    pub address: Ipv4Addr,
    pub server: Ipv4Addr,
    pub netmask: Option<Ipv4Addr>,
    pub router: Option<Ipv4Addr>,
    pub dns: Option<Ipv4Addr>,
    pub seconds: u32,
    /// T1: when to ask the granting server to extend the lease.
    pub renew_seconds: u32,
    /// T2: when to ask any server.
    pub rebind_seconds: u32,
}

impl Lease {
    /// The lease an acknowledgement grants, its times bounded as FreeBSD's
    /// dhclient bounds them (`dhclient.c`, `dhcpack`): the lease at least
    /// `MIN_LEASE`, T1 at most half of it, T2 at most `T1 / 4 * 7`; a time
    /// the server does not name is that bound.
    fn granted(reply: &Reply, address: Ipv4Addr, server: Ipv4Addr, seconds: u32) -> Self {
        let seconds = seconds.max(MIN_LEASE);
        let renew_limit = seconds / 2;
        let renew_seconds = reply.renewal_seconds.map_or(renew_limit, |t1| t1.min(renew_limit));
        let rebind_limit = renew_seconds / 4 * 7;
        let rebind_seconds = reply.rebind_seconds.map_or(rebind_limit, |t2| t2.min(rebind_limit));
        Self {
            address,
            server,
            netmask: reply.netmask,
            router: reply.router,
            dns: reply.dns,
            seconds,
            renew_seconds,
            rebind_seconds,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Nothing sent yet, or a lease expired.
    Idle,
    /// DHCPDISCOVER sent; waiting for an offer.
    Selecting,
    /// DHCPREQUEST sent for `offered` from `server`; waiting for its answer.
    Requesting { offered: Ipv4Addr, server: Ipv4Addr },
    Bound(Lease),
    /// Past T1: asking the granting server, by unicast, to extend the lease.
    /// The address is still the client's.
    Renewing(Lease),
    /// Past T2: asking any server, by broadcast. The address is still the
    /// client's until the lease ends.
    Rebinding(Lease),
    /// The link came back: asking any server, by broadcast, whether the
    /// address held is still right for this network (INIT-REBOOT, RFC 2131
    /// 3.2). It stays the client's until the lease ends.
    #[cfg(any(test, feature = "virtio-net-link-smoke"))]
    Rebooting(Lease),
    /// A server refused with DHCPNAK; any address held is no longer the
    /// client's.
    Refused,
}

/// What `Client::handle` or `Client::poll` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Not a reply to this client, not one it is waiting for, or nothing
    /// due yet.
    Ignored,
    /// A malformed reply, or an offer or acknowledgement it cannot use.
    Dropped(Error),
    /// A frame of this length was written to `out`, to be sent.
    Send(usize),
    /// A lease was granted or extended.
    Bound(Lease),
    Refused,
    /// The lease ran out unrenewed: the address is no longer the client's.
    Expired,
}

/// One message the client sends.
#[derive(Clone, Copy)]
enum Message {
    Discover,
    /// DHCPREQUEST for an offer: from 0.0.0.0, broadcast, naming the
    /// offered address and the server.
    Select { offered: Ipv4Addr, server: Ipv4Addr },
    /// DHCPREQUEST from a client that owns `address` (in `ciaddr`), sent by
    /// unicast to the granting server, or broadcast when `server` is `None`.
    Extend { address: Ipv4Addr, server: Option<(Ipv4Addr, Mac)> },
    /// DHCPREQUEST in INIT-REBOOT: from 0.0.0.0, broadcast, `ciaddr` empty,
    /// naming the address held and no server (RFC 2131 4.3.2).
    #[cfg(any(test, feature = "virtio-net-link-smoke"))]
    Confirm { address: Ipv4Addr },
}

pub struct Client {
    mac: Mac,
    xid: u32,
    state: State,
    identification: u16,
    /// The time of the last `poll`, in seconds; replies are taken as
    /// arriving then.
    now: u64,
    /// When the current exchange's first message went out.
    started: u64,
    /// The wait after the last send, and when the next send is due.
    interval: u64,
    next: u64,
    /// When the lease held was granted or last extended.
    bound_at: u64,
    /// The granting server's Ethernet address, for unicast renewal.
    server_mac: Mac,
}

impl Client {
    /// A client for the interface with address `mac`. `xid` names the
    /// exchange; a caller should pick one another client is unlikely to use.
    pub const fn new(mac: Mac, xid: u32) -> Self {
        Self {
            mac,
            xid,
            state: State::Idle,
            identification: 0,
            now: 0,
            started: 0,
            interval: 0,
            next: 0,
            bound_at: 0,
            server_mac: Mac::ZERO,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// When the lease held was granted or last extended.
    pub fn bound_at(&self) -> u64 {
        self.bound_at
    }

    /// The time at which `poll` next has something to do, if any: the next
    /// send, or T1 while bound. Polling earlier is harmless.
    #[cfg(test)]
    pub fn deadline(&self) -> Option<u64> {
        match self.state {
            State::Idle | State::Refused => None,
            State::Bound(lease) => Some(self.bound_at.saturating_add(u64::from(lease.renew_seconds))),
            State::Selecting | State::Requesting { .. } | State::Renewing(_) | State::Rebinding(_) => Some(self.next),
            State::Rebooting(_) => Some(self.next),
        }
    }

    /// Starts an exchange from the beginning at time `now` (see `poll`):
    /// writes DHCPDISCOVER to `out` and waits for an offer. Returns the
    /// frame length.
    pub fn discover(&mut self, now: u64, out: &mut [u8]) -> Result<usize, Error> {
        self.advance(now);
        let length = self.write(out, Message::Discover)?;
        self.state = State::Selecting;
        self.start();
        Ok(length)
    }

    /// The link went down and came back up: the network may be another
    /// one, so a lease still held is confirmed before it is trusted again
    /// (RFC 2131 3.2). Returns the DHCPREQUEST to send, or `NotWaiting`
    /// when no lease is held.
    #[cfg(any(test, feature = "virtio-net-link-smoke"))]
    pub fn link_restored(&mut self, now: u64, out: &mut [u8]) -> Result<usize, Error> {
        self.advance(now);
        let lease = match self.state {
            State::Bound(lease) | State::Renewing(lease) | State::Rebinding(lease) | State::Rebooting(lease) => lease,
            _ => return Err(Error::NotWaiting),
        };
        let length = self.write(out, Message::Confirm { address: lease.address })?;
        self.state = State::Rebooting(lease);
        self.start();
        Ok(length)
    }

    /// Writes the message the client is waiting on an answer to again.
    #[cfg(test)]
    pub fn resend(&mut self, out: &mut [u8]) -> Result<usize, Error> {
        let message = self.waiting_on().ok_or(Error::NotWaiting)?;
        self.write(out, message)
    }

    /// Moves the client's clock forward; an earlier time is taken as no time
    /// passing.
    fn advance(&mut self, now: u64) {
        self.now = self.now.max(now);
    }

    /// Moves the client's clock to `now` (seconds, never going back) and
    /// writes to `out` whatever is due: a resend after its wait, DHCPDISCOVER
    /// again once a request has gone unanswered for more than
    /// `REQUEST_TIMEOUT`, the renewal at T1, the rebinding after T2. A lease
    /// past its end is dropped. `random` spreads resends out (see `backoff`).
    /// An exchange's first wait is `INITIAL_INTERVAL`, and a renewal's waits
    /// never run past the lease's end.
    pub fn poll(&mut self, now: u64, random: u32, out: &mut [u8]) -> Step {
        self.advance(now);
        let now = self.now;
        let message = match self.state {
            State::Idle | State::Refused => return Step::Ignored,
            #[cfg(any(test, feature = "virtio-net-link-smoke"))]
            State::Rebooting(lease) => {
                if now > self.bound_at.saturating_add(u64::from(lease.seconds)) {
                    self.state = State::Idle;
                    return Step::Expired;
                }
                if now < self.next {
                    return Step::Ignored;
                }
                Message::Confirm { address: lease.address }
            }
            State::Bound(lease) | State::Renewing(lease) | State::Rebinding(lease) => {
                let bound_at = self.bound_at;
                let at = |seconds: u32| bound_at.saturating_add(u64::from(seconds));
                if now > at(lease.seconds) {
                    self.state = State::Idle;
                    return Step::Expired;
                }
                let (state, fresh) = match self.state {
                    // Nothing happens before T1, even when a server named
                    // an earlier T2; past T2 the request is broadcast.
                    State::Bound(_) if now < at(lease.renew_seconds) => return Step::Ignored,
                    State::Bound(_) | State::Renewing(_) if now > at(lease.rebind_seconds) => {
                        (State::Rebinding(lease), true)
                    }
                    State::Bound(_) => (State::Renewing(lease), true),
                    other => (other, false),
                };
                if !fresh && now < self.next {
                    return Step::Ignored;
                }
                let message = match state {
                    State::Renewing(_) => {
                        Message::Extend { address: lease.address, server: Some((lease.server, self.server_mac)) }
                    }
                    _ => Message::Extend { address: lease.address, server: None },
                };
                let length = match self.write(out, message) {
                    Ok(length) => length,
                    Err(error) => return Step::Dropped(error),
                };
                if fresh {
                    self.state = state;
                    self.start();
                } else {
                    self.interval = backoff(self.interval, random);
                }
                // Never wait past the lease's end (`send_request`).
                self.interval = self.interval.min((at(lease.seconds) - now).saturating_add(1));
                self.next = now.saturating_add(self.interval);
                return Step::Send(length);
            }
            State::Requesting { .. } if now - self.started > REQUEST_TIMEOUT => {
                return match self.discover(now, out) {
                    Ok(length) => Step::Send(length),
                    Err(error) => Step::Dropped(error),
                };
            }
            State::Selecting | State::Requesting { .. } => {
                if now < self.next {
                    return Step::Ignored;
                }
                self.waiting_on().unwrap_or(Message::Discover)
            }
        };
        match self.write(out, message) {
            Ok(length) => {
                self.interval = backoff(self.interval, random);
                self.next = now.saturating_add(self.interval);
                Step::Send(length)
            }
            Err(error) => Step::Dropped(error),
        }
    }

    /// Reads one frame received at time `now` (see `poll`). An acceptable
    /// offer while selecting is answered with DHCPREQUEST written to `out`.
    pub fn handle(&mut self, now: u64, frame: &[u8], out: &mut [u8]) -> Step {
        self.advance(now);
        let (reply, sender) = match self.reply(frame) {
            Ok(Some(reply)) => reply,
            Ok(None) => return Step::Ignored,
            Err(error) => return Step::Dropped(error),
        };
        match (self.state, reply.kind) {
            (State::Selecting, Kind::Offer) => {
                let Some(server) = reply.server else {
                    return Step::Dropped(Error::Incomplete);
                };
                // `reply` already checked that the server identifier is the
                // packet's unicast source address.
                if !unicast(reply.your) {
                    return Step::Dropped(Error::Incomplete);
                }
                match self.write(out, Message::Select { offered: reply.your, server }) {
                    Ok(length) => {
                        self.state = State::Requesting { offered: reply.your, server };
                        self.start();
                        Step::Send(length)
                    }
                    Err(error) => Step::Dropped(error),
                }
            }
            (State::Requesting { offered, server }, Kind::Ack) => {
                if reply.server != Some(server) || reply.your != offered {
                    return Step::Ignored;
                }
                self.bind(&reply, offered, server, sender)
            }
            (State::Renewing(lease) | State::Rebinding(lease), Kind::Ack) => {
                let renewing = matches!(self.state, State::Renewing(_));
                let Some(server) = reply.server else {
                    return Step::Dropped(Error::Incomplete);
                };
                if (renewing && server != lease.server) || reply.your != lease.address {
                    return Step::Ignored;
                }
                self.bind(&reply, lease.address, server, sender)
            }
            #[cfg(any(test, feature = "virtio-net-link-smoke"))]
            (State::Rebooting(lease), Kind::Ack) => {
                let Some(server) = reply.server else {
                    return Step::Dropped(Error::Incomplete);
                };
                if reply.your != lease.address {
                    return Step::Ignored;
                }
                self.bind(&reply, lease.address, server, sender)
            }
            #[cfg(any(test, feature = "virtio-net-link-smoke"))]
            (State::Rebooting(_), Kind::Nak) => {
                self.state = State::Refused;
                Step::Refused
            }
            (State::Requesting { server, .. }, Kind::Nak) => {
                if reply.server != Some(server) {
                    return Step::Ignored;
                }
                self.state = State::Refused;
                Step::Refused
            }
            (State::Renewing(lease) | State::Rebinding(lease), Kind::Nak) => {
                if matches!(self.state, State::Renewing(_)) && reply.server != Some(lease.server) {
                    return Step::Ignored;
                }
                self.state = State::Refused;
                Step::Refused
            }
            _ => Step::Ignored,
        }
    }

    /// Records the lease an acknowledgement grants.
    fn bind(&mut self, reply: &Reply, address: Ipv4Addr, server: Ipv4Addr, sender: Mac) -> Step {
        let Some(seconds) = reply.lease_seconds else {
            return Step::Dropped(Error::Incomplete);
        };
        let lease = Lease::granted(reply, address, server, seconds);
        self.state = State::Bound(lease);
        self.bound_at = self.now;
        self.server_mac = sender;
        Step::Bound(lease)
    }

    /// Starts the waits for a new exchange at the present time.
    fn start(&mut self) {
        self.started = self.now;
        self.interval = INITIAL_INTERVAL;
        self.next = self.now.saturating_add(INITIAL_INTERVAL);
    }

    /// The message an answer is awaited to, if any.
    fn waiting_on(&self) -> Option<Message> {
        match self.state {
            State::Selecting => Some(Message::Discover),
            State::Requesting { offered, server } => Some(Message::Select { offered, server }),
            State::Renewing(lease) => {
                Some(Message::Extend { address: lease.address, server: Some((lease.server, self.server_mac)) })
            }
            State::Rebinding(lease) => Some(Message::Extend { address: lease.address, server: None }),
            #[cfg(any(test, feature = "virtio-net-link-smoke"))]
            State::Rebooting(lease) => Some(Message::Confirm { address: lease.address }),
            State::Idle | State::Bound(_) | State::Refused => None,
        }
    }

    /// The server's message in `frame` and the Ethernet address it came
    /// from, `None` when the frame is not one sent to this client.
    fn reply(&self, frame: &[u8]) -> Result<Option<(Reply, Mac)>, Error> {
        let Ok(ethernet) = Ethernet::parse(frame) else {
            return Ok(None);
        };
        if ethernet.destination != self.mac && ethernet.destination != Mac::BROADCAST {
            return Ok(None);
        }
        if ethernet.source.is_group() || ethernet.ethertype != ETHERTYPE_IPV4 {
            return Ok(None);
        }
        let Ok(ip) = Ipv4::parse(ethernet.payload) else {
            return Ok(None);
        };
        if ip.protocol != PROTO_UDP || !unicast(ip.source) {
            return Ok(None);
        }
        let Ok(udp) = Udp::parse(ip.payload, ip.source, ip.destination) else {
            return Ok(None);
        };
        if udp.source_port != SERVER_PORT || udp.destination_port != CLIENT_PORT {
            return Ok(None);
        }
        let reply = Reply::parse(udp.data)?;
        if reply.xid != self.xid || reply.client != self.mac {
            return Ok(None);
        }
        // Only the server itself, not a relay agent, and only to the
        // broadcast address or the address it hands out.
        if reply.server.is_some_and(|server| server != ip.source) {
            return Ok(None);
        }
        if ip.destination != Ipv4Addr::BROADCAST && ip.destination != reply.your {
            return Ok(None);
        }
        Ok(Some((reply, ethernet.source)))
    }

    /// Writes one of the client's messages as a whole frame.
    fn write(&mut self, out: &mut [u8], kind: Message) -> Result<usize, Error> {
        if out.len() < FRAME_BYTES {
            return Err(Error::NoRoom);
        }
        let ip_at = ETH_HEADER;
        let udp_at = ip_at + IPV4_HEADER;
        let message_at = udp_at + UDP_HEADER;
        let message = &mut out[message_at..message_at + MESSAGE_BYTES];
        message.fill(0);
        message[0] = OP_REQUEST;
        message[1] = HTYPE_ETHERNET;
        message[2] = net_mac_bytes() as u8;
        message[XID..XID + 4].copy_from_slice(&self.xid.to_be_bytes());
        // `ciaddr` holds an address only when the client owns it.
        let (source, destination, mac) = match kind {
            Message::Discover | Message::Select { .. } => (Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST, Mac::BROADCAST),
            #[cfg(any(test, feature = "virtio-net-link-smoke"))]
            Message::Confirm { .. } => (Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST, Mac::BROADCAST),
            Message::Extend { address, server } => {
                message[CIADDR..CIADDR + 4].copy_from_slice(&address.0);
                match server {
                    Some((server, mac)) => (address, server, mac),
                    None => (address, Ipv4Addr::BROADCAST, Mac::BROADCAST),
                }
            }
        };
        message[CHADDR..CHADDR + 6].copy_from_slice(&self.mac.0);
        message[FIXED_BYTES..OPTIONS].copy_from_slice(&COOKIE);
        let mut at = OPTIONS;
        let mut put = |bytes: &[u8]| {
            message[at..at + bytes.len()].copy_from_slice(bytes);
            at += bytes.len();
        };
        let code = match kind {
            Message::Discover => Kind::Discover,
            _ => Kind::Request,
        };
        put(&[OPT_MESSAGE_TYPE, 1, code.code()]);
        if let Message::Select { offered, server } = kind {
            put(&[OPT_REQUESTED_ADDRESS, 4]);
            put(&offered.0);
            put(&[OPT_SERVER_ID, 4]);
            put(&server.0);
        }
        #[cfg(any(test, feature = "virtio-net-link-smoke"))]
        if let Message::Confirm { address } = kind {
            put(&[OPT_REQUESTED_ADDRESS, 4]);
            put(&address.0);
        }
        put(&[OPT_PARAMETER_LIST, PARAMETERS.len() as u8]);
        put(&PARAMETERS);
        put(&[OPT_END]);
        let map = |_| Error::NoRoom;
        let udp = write_udp(&mut out[udp_at..], source, destination, CLIENT_PORT, SERVER_PORT, MESSAGE_BYTES)
            .map_err(map)?;
        self.identification = self.identification.wrapping_add(1);
        let packet =
            write_ipv4(&mut out[ip_at..], source, destination, PROTO_UDP, self.identification, udp).map_err(map)?;
        write_ethernet(out, mac, self.mac, ETHERTYPE_IPV4, packet).map_err(map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: Mac = Mac([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);
    const SERVER_MAC: Mac = Mac([0x52, 0x55, 0x0a, 0x00, 0x02, 0x02]);
    const SERVER: Ipv4Addr = Ipv4Addr([10, 0, 2, 2]);
    const OFFERED: Ipv4Addr = Ipv4Addr([10, 0, 2, 15]);
    const XID_VALUE: u32 = 0x5746_0001;

    /// A server message with `options` after the cookie, as raw bytes.
    fn message(op: u8, xid: u32, client: Mac, your: Ipv4Addr, options: &[u8]) -> Vec<u8> {
        let mut data = vec![0u8; OPTIONS];
        data[0] = op;
        data[1] = HTYPE_ETHERNET;
        data[2] = 6;
        data[XID..XID + 4].copy_from_slice(&xid.to_be_bytes());
        data[YIADDR..YIADDR + 4].copy_from_slice(&your.0);
        data[CHADDR..CHADDR + 6].copy_from_slice(&client.0);
        data[FIXED_BYTES..OPTIONS].copy_from_slice(&COOKIE);
        data.extend_from_slice(options);
        data
    }

    fn standard(kind: Kind, server: Ipv4Addr) -> Vec<u8> {
        let mut options = vec![OPT_MESSAGE_TYPE, 1, kind.code(), OPT_SERVER_ID, 4];
        options.extend_from_slice(&server.0);
        options.extend_from_slice(&[OPT_SUBNET_MASK, 4, 255, 255, 255, 0]);
        options.extend_from_slice(&[OPT_ROUTER, 4, 10, 0, 2, 2]);
        options.extend_from_slice(&[OPT_DNS, 4, 10, 0, 2, 3]);
        options.extend_from_slice(&[OPT_LEASE_TIME, 4, 0, 1, 0x51, 0x80]);
        options.push(OPT_END);
        options
    }

    /// A frame from `source` (MAC `SERVER_MAC`) to `destination`, ports
    /// `ports`, carrying `data`.
    fn frame(source: Ipv4Addr, destination: Ipv4Addr, ports: (u16, u16), data: &[u8]) -> Vec<u8> {
        frame_by(SERVER_MAC, source, destination, ports, data)
    }

    fn frame_by(mac: Mac, source: Ipv4Addr, destination: Ipv4Addr, ports: (u16, u16), data: &[u8]) -> Vec<u8> {
        let mut out = vec![0u8; ETH_HEADER + IPV4_HEADER + UDP_HEADER + data.len() + 64];
        let udp_at = ETH_HEADER + IPV4_HEADER;
        out[udp_at + UDP_HEADER..udp_at + UDP_HEADER + data.len()].copy_from_slice(data);
        let udp = write_udp(&mut out[udp_at..], source, destination, ports.0, ports.1, data.len()).unwrap();
        let ip = write_ipv4(&mut out[ETH_HEADER..], source, destination, PROTO_UDP, 7, udp).unwrap();
        let length = write_ethernet(&mut out, Mac::BROADCAST, mac, ETHERTYPE_IPV4, ip).unwrap();
        out.truncate(length);
        out
    }

    fn server_frame(kind: Kind, xid: u32, your: Ipv4Addr) -> Vec<u8> {
        let data = message(OP_REPLY, xid, MAC, your, &standard(kind, SERVER));
        frame(SERVER, Ipv4Addr::BROADCAST, (SERVER_PORT, CLIENT_PORT), &data)
    }

    /// The options of a frame this client sent, checked down to the cookie.
    fn sent_options(frame: &[u8]) -> Vec<(u8, Vec<u8>)> {
        let ethernet = Ethernet::parse(frame).unwrap();
        assert_eq!(ethernet.destination, Mac::BROADCAST);
        assert_eq!(ethernet.source, MAC);
        assert_eq!(ethernet.ethertype, ETHERTYPE_IPV4);
        let ip = Ipv4::parse(ethernet.payload).unwrap();
        assert_eq!(ip.source, Ipv4Addr::UNSPECIFIED);
        assert_eq!(ip.destination, Ipv4Addr::BROADCAST);
        assert_eq!(ip.protocol, PROTO_UDP);
        let udp = Udp::parse(ip.payload, ip.source, ip.destination).unwrap();
        assert_eq!((udp.source_port, udp.destination_port), (CLIENT_PORT, SERVER_PORT));
        let data = udp.data;
        assert_eq!(data.len(), MESSAGE_BYTES);
        assert_eq!(&data[..4], &[OP_REQUEST, HTYPE_ETHERNET, 6, 0]);
        assert_eq!(data[XID..XID + 4], XID_VALUE.to_be_bytes());
        assert_eq!(&data[8..CHADDR], &[0u8; CHADDR - 8]);
        assert_eq!(data[CHADDR..CHADDR + 6], MAC.0);
        assert!(data[CHADDR + 6..FIXED_BYTES].iter().all(|&b| b == 0));
        assert_eq!(data[FIXED_BYTES..OPTIONS], COOKIE);
        let mut options = Vec::new();
        let mut at = OPTIONS;
        while data[at] != OPT_END {
            let length = usize::from(data[at + 1]);
            options.push((data[at], data[at + 2..at + 2 + length].to_vec()));
            at += 2 + length;
        }
        assert!(data[at + 1..].iter().all(|&b| b == 0));
        options
    }

    #[test]
    fn discover_is_a_broadcast_bootp_request() {
        let mut client = Client::new(MAC, XID_VALUE);
        // A buffer full of old bytes: every byte of the message is written.
        let mut out = [0xaau8; 600];
        let length = client.discover(0, &mut out).unwrap();
        assert_eq!(length, FRAME_BYTES);
        assert_eq!(client.state(), State::Selecting);
        assert_eq!(
            sent_options(&out[..length]),
            vec![(OPT_MESSAGE_TYPE, vec![1]), (OPT_PARAMETER_LIST, PARAMETERS.to_vec())]
        );
    }

    #[test]
    fn full_exchange_binds_the_offered_address() {
        let mut client = Client::new(MAC, XID_VALUE);
        let mut out = [0u8; 600];
        client.discover(0, &mut out).unwrap();
        let Step::Send(length) = client.handle(0, &server_frame(Kind::Offer, XID_VALUE, OFFERED), &mut out) else {
            panic!("offer not answered");
        };
        assert_eq!(client.state(), State::Requesting { offered: OFFERED, server: SERVER });
        assert_eq!(
            sent_options(&out[..length]),
            vec![
                (OPT_MESSAGE_TYPE, vec![3]),
                (OPT_REQUESTED_ADDRESS, OFFERED.0.to_vec()),
                (OPT_SERVER_ID, SERVER.0.to_vec()),
                (OPT_PARAMETER_LIST, PARAMETERS.to_vec()),
            ]
        );
        let lease = Lease {
            address: OFFERED,
            server: SERVER,
            netmask: Some(Ipv4Addr([255, 255, 255, 0])),
            router: Some(SERVER),
            dns: Some(Ipv4Addr([10, 0, 2, 3])),
            seconds: 86_400,
            renew_seconds: 43_200,
            rebind_seconds: 75_600,
        };
        assert_eq!(client.handle(0, &server_frame(Kind::Ack, XID_VALUE, OFFERED), &mut out), Step::Bound(lease));
        assert_eq!(client.state(), State::Bound(lease));
        // Bound: later replies change nothing and nothing is resent.
        assert_eq!(client.handle(0, &server_frame(Kind::Nak, XID_VALUE, OFFERED), &mut out), Step::Ignored);
        assert_eq!(client.resend(&mut out), Err(Error::NotWaiting));
    }

    #[test]
    fn nak_from_the_server_refuses_and_discover_starts_again() {
        let mut client = Client::new(MAC, XID_VALUE);
        let mut out = [0u8; 600];
        client.discover(0, &mut out).unwrap();
        client.handle(0, &server_frame(Kind::Offer, XID_VALUE, OFFERED), &mut out);
        let nak = message(OP_REPLY, XID_VALUE, MAC, Ipv4Addr::UNSPECIFIED, &standard(Kind::Nak, SERVER));
        let nak = frame(SERVER, Ipv4Addr::BROADCAST, (SERVER_PORT, CLIENT_PORT), &nak);
        assert_eq!(client.handle(0, &nak, &mut out), Step::Refused);
        assert_eq!(client.state(), State::Refused);
        assert_eq!(client.resend(&mut out), Err(Error::NotWaiting));
        client.discover(0, &mut out).unwrap();
        assert_eq!(client.state(), State::Selecting);
    }

    #[test]
    fn resend_repeats_the_message_being_answered() {
        let mut client = Client::new(MAC, XID_VALUE);
        let mut out = [0u8; 600];
        assert_eq!(client.resend(&mut out), Err(Error::NotWaiting));
        client.discover(0, &mut out).unwrap();
        let length = client.resend(&mut out).unwrap();
        assert_eq!(sent_options(&out[..length])[0], (OPT_MESSAGE_TYPE, vec![1]));
        client.handle(0, &server_frame(Kind::Offer, XID_VALUE, OFFERED), &mut out);
        let length = client.resend(&mut out).unwrap();
        let options = sent_options(&out[..length]);
        assert_eq!(options[0], (OPT_MESSAGE_TYPE, vec![3]));
        assert_eq!(options[1], (OPT_REQUESTED_ADDRESS, OFFERED.0.to_vec()));
    }

    #[test]
    fn replies_for_someone_else_are_ignored() {
        let mut client = Client::new(MAC, XID_VALUE);
        let mut out = [0u8; 600];
        client.discover(0, &mut out).unwrap();
        let options = standard(Kind::Offer, SERVER);
        let other_xid = frame(
            SERVER,
            Ipv4Addr::BROADCAST,
            (SERVER_PORT, CLIENT_PORT),
            &message(OP_REPLY, XID_VALUE + 1, MAC, OFFERED, &options),
        );
        let other_mac = frame(
            SERVER,
            Ipv4Addr::BROADCAST,
            (SERVER_PORT, CLIENT_PORT),
            &message(OP_REPLY, XID_VALUE, Mac([2, 0, 0, 0, 0, 1]), OFFERED, &options),
        );
        let data = message(OP_REPLY, XID_VALUE, MAC, OFFERED, &options);
        let wrong_ports = frame(SERVER, Ipv4Addr::BROADCAST, (SERVER_PORT, 69), &data);
        let wrong_source_port = frame(SERVER, Ipv4Addr::BROADCAST, (1067, CLIENT_PORT), &data);
        // A relay agent's address, not the server identifier, as source.
        let relayed = frame(Ipv4Addr([10, 0, 2, 9]), Ipv4Addr::BROADCAST, (SERVER_PORT, CLIENT_PORT), &data);
        let to_another = frame(SERVER, Ipv4Addr([10, 0, 2, 16]), (SERVER_PORT, CLIENT_PORT), &data);
        let to_offered = frame(SERVER, OFFERED, (SERVER_PORT, CLIENT_PORT), &data);
        let mut unicast_mac = to_offered.clone();
        unicast_mac[0..6].copy_from_slice(&[2, 0, 0, 0, 0, 2]);
        let mut group_source = to_offered.clone();
        group_source[6] |= 1;
        // A broadcast source naming itself as the server.
        let broadcast_server = frame(
            Ipv4Addr::BROADCAST,
            Ipv4Addr::BROADCAST,
            (SERVER_PORT, CLIENT_PORT),
            &message(OP_REPLY, XID_VALUE, MAC, OFFERED, &standard(Kind::Offer, Ipv4Addr::BROADCAST)),
        );
        for (name, frame) in [
            ("xid", other_xid),
            ("mac", other_mac),
            ("port", wrong_ports),
            ("source port", wrong_source_port),
            ("relay", relayed),
            ("destination", to_another),
            ("ethernet destination", unicast_mac),
            ("group source", group_source),
            ("broadcast server", broadcast_server),
        ] {
            assert_eq!(client.handle(0, &frame, &mut out), Step::Ignored, "{name}");
            assert_eq!(client.state(), State::Selecting, "{name}");
        }
        assert!(matches!(client.handle(0, &to_offered, &mut out), Step::Send(_)));
    }

    #[test]
    fn replies_out_of_turn_are_ignored() {
        let mut client = Client::new(MAC, XID_VALUE);
        let mut out = [0u8; 600];
        assert_eq!(client.handle(0, &server_frame(Kind::Offer, XID_VALUE, OFFERED), &mut out), Step::Ignored);
        assert_eq!(client.state(), State::Idle);
        client.discover(0, &mut out).unwrap();
        assert_eq!(client.handle(0, &server_frame(Kind::Ack, XID_VALUE, OFFERED), &mut out), Step::Ignored);
        assert_eq!(client.handle(0, &server_frame(Kind::Nak, XID_VALUE, OFFERED), &mut out), Step::Ignored);
        client.handle(0, &server_frame(Kind::Offer, XID_VALUE, OFFERED), &mut out);
        // A second offer, an ack for another address, or one from another
        // server, changes nothing.
        let requesting = client.state();
        let other = Ipv4Addr([10, 0, 2, 4]);
        let from_other = frame(
            other,
            Ipv4Addr::BROADCAST,
            (SERVER_PORT, CLIENT_PORT),
            &message(OP_REPLY, XID_VALUE, MAC, OFFERED, &standard(Kind::Ack, other)),
        );
        let nak_from_other = frame(
            other,
            Ipv4Addr::BROADCAST,
            (SERVER_PORT, CLIENT_PORT),
            &message(OP_REPLY, XID_VALUE, MAC, OFFERED, &standard(Kind::Nak, other)),
        );
        for frame in [
            server_frame(Kind::Offer, XID_VALUE, Ipv4Addr([10, 0, 2, 16])),
            server_frame(Kind::Ack, XID_VALUE, Ipv4Addr([10, 0, 2, 16])),
            from_other,
            nak_from_other,
        ] {
            assert_eq!(client.handle(0, &frame, &mut out), Step::Ignored);
            assert_eq!(client.state(), requesting);
        }
    }

    #[test]
    fn unusable_offers_and_acks_are_dropped() {
        let mut out = [0u8; 600];
        let mut client = Client::new(MAC, XID_VALUE);
        client.discover(0, &mut out).unwrap();
        let mut no_server = vec![OPT_MESSAGE_TYPE, 1, Kind::Offer.code(), OPT_END];
        let data = message(OP_REPLY, XID_VALUE, MAC, OFFERED, &no_server);
        let frame_without_server = frame(SERVER, Ipv4Addr::BROADCAST, (SERVER_PORT, CLIENT_PORT), &data);
        assert_eq!(client.handle(0, &frame_without_server, &mut out), Step::Dropped(Error::Incomplete));
        for your in [Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST, Ipv4Addr([224, 0, 0, 1])] {
            no_server = standard(Kind::Offer, SERVER);
            let data = message(OP_REPLY, XID_VALUE, MAC, your, &no_server);
            let frame = frame(SERVER, Ipv4Addr::BROADCAST, (SERVER_PORT, CLIENT_PORT), &data);
            assert_eq!(client.handle(0, &frame, &mut out), Step::Dropped(Error::Incomplete), "{your:?}");
        }
        assert_eq!(client.state(), State::Selecting);
        let mut short = [0u8; FRAME_BYTES - 1];
        assert_eq!(
            client.handle(0, &server_frame(Kind::Offer, XID_VALUE, OFFERED), &mut short),
            Step::Dropped(Error::NoRoom)
        );
        assert_eq!(client.state(), State::Selecting);
        client.handle(0, &server_frame(Kind::Offer, XID_VALUE, OFFERED), &mut out);
        let mut no_lease = vec![OPT_MESSAGE_TYPE, 1, Kind::Ack.code(), OPT_SERVER_ID, 4];
        no_lease.extend_from_slice(&SERVER.0);
        no_lease.push(OPT_END);
        let data = message(OP_REPLY, XID_VALUE, MAC, OFFERED, &no_lease);
        let ack = frame(SERVER, Ipv4Addr::BROADCAST, (SERVER_PORT, CLIENT_PORT), &data);
        assert_eq!(client.handle(0, &ack, &mut out), Step::Dropped(Error::Incomplete));
        assert_eq!(client.state(), State::Requesting { offered: OFFERED, server: SERVER });
    }

    #[test]
    fn parse_reads_the_options_it_uses() {
        let mut options = vec![OPT_PAD, OPT_PAD, OPT_MESSAGE_TYPE, 1, 2, 12, 3, b'w', b'o', b'l', 254, 1, 0];
        options.extend_from_slice(&[OPT_ROUTER, 8, 10, 0, 2, 2, 10, 0, 2, 9, OPT_DNS, 8, 1, 1, 1, 1, 8, 8, 8, 8]);
        options.extend_from_slice(&[OPT_END, 0xaa, 0xbb]);
        let reply = Reply::parse(&message(OP_REPLY, 9, MAC, OFFERED, &options)).unwrap();
        assert_eq!(
            reply,
            Reply {
                kind: Kind::Offer,
                xid: 9,
                client: MAC,
                your: OFFERED,
                server: None,
                netmask: None,
                router: Some(SERVER),
                dns: Some(Ipv4Addr([1, 1, 1, 1])),
                lease_seconds: None,
                renewal_seconds: None,
                rebind_seconds: None,
            }
        );
    }

    #[test]
    fn parse_refuses_malformed_replies() {
        let good = standard(Kind::Offer, SERVER);
        let parse = |data: &[u8]| Reply::parse(data);
        assert!(parse(&message(OP_REPLY, 1, MAC, OFFERED, &good)).is_ok());
        let full = message(OP_REPLY, 1, MAC, OFFERED, &good);
        assert_eq!(parse(&full[..OPTIONS - 1]), Err(Error::Truncated));
        assert_eq!(parse(&full[..OPTIONS]), Err(Error::Truncated));
        // Options that stop before the end option, or inside an option.
        assert_eq!(parse(&full[..full.len() - 1]), Err(Error::Truncated));
        assert_eq!(parse(&full[..OPTIONS + 1]), Err(Error::Truncated));
        assert_eq!(parse(&full[..OPTIONS + 2]), Err(Error::Truncated));
        assert_eq!(parse(&message(OP_REQUEST, 1, MAC, OFFERED, &good)), Err(Error::Unsupported));
        let mut other = full.clone();
        other[1] = 6;
        assert_eq!(parse(&other), Err(Error::Unsupported));
        let mut other = full.clone();
        other[2] = 8;
        assert_eq!(parse(&other), Err(Error::Unsupported));
        let mut other = full.clone();
        other[FIXED_BYTES + 3] = 0;
        assert_eq!(parse(&other), Err(Error::BadCookie));
        let cases: [(&[u8], Error); 10] = [
            (&[OPT_SERVER_ID, 4, 10, 0, 2, 2, OPT_END], Error::BadOption),
            (&[OPT_MESSAGE_TYPE, 1, 2, OPT_MESSAGE_TYPE, 1, 2, OPT_END], Error::BadOption),
            (&[OPT_MESSAGE_TYPE, 2, 2, 0, OPT_END], Error::BadOption),
            (&[OPT_MESSAGE_TYPE, 1, 4, OPT_END], Error::Unsupported),
            (&[OPT_MESSAGE_TYPE, 1, 2, OPT_SUBNET_MASK, 3, 255, 255, 255, OPT_END], Error::BadOption),
            (&[OPT_MESSAGE_TYPE, 1, 2, OPT_SUBNET_MASK, 5, 255, 255, 255, 0, 0, OPT_END], Error::BadOption),
            (&[OPT_MESSAGE_TYPE, 1, 2, OPT_ROUTER, 6, 10, 0, 2, 2, 0, 0, OPT_END], Error::BadOption),
            (&[OPT_MESSAGE_TYPE, 1, 2, OPT_DNS, 0, OPT_END], Error::BadOption),
            (&[OPT_MESSAGE_TYPE, 1, 2, OPT_LEASE_TIME, 2, 0, 1, OPT_END], Error::BadOption),
            (&[OPT_MESSAGE_TYPE, 1, 2, OPT_OVERLOAD, 1, 3, OPT_END], Error::Unsupported),
        ];
        for (options, error) in cases {
            assert_eq!(parse(&message(OP_REPLY, 1, MAC, OFFERED, options)), Err(error), "{options:?}");
        }
        let repeated = [OPT_MESSAGE_TYPE, 1, 2, OPT_SERVER_ID, 4, 1, 2, 3, 4, OPT_SERVER_ID, 4, 1, 2, 3, 4, OPT_END];
        assert_eq!(parse(&message(OP_REPLY, 1, MAC, OFFERED, &repeated)), Err(Error::BadOption));
    }

    #[test]
    fn a_malformed_reply_to_this_client_is_dropped() {
        let mut client = Client::new(MAC, XID_VALUE);
        let mut out = [0u8; 600];
        client.discover(0, &mut out).unwrap();
        let data = message(OP_REPLY, XID_VALUE, MAC, OFFERED, &[OPT_MESSAGE_TYPE, 1, 2]);
        let frame = frame(SERVER, Ipv4Addr::BROADCAST, (SERVER_PORT, CLIENT_PORT), &data);
        assert_eq!(client.handle(0, &frame, &mut out), Step::Dropped(Error::Truncated));
        assert_eq!(client.state(), State::Selecting);
        // Not a frame at all.
        assert_eq!(client.handle(0, &[0u8; 10], &mut out), Step::Ignored);
    }

    #[test]
    fn writing_needs_room_for_a_whole_frame() {
        let mut client = Client::new(MAC, XID_VALUE);
        let mut short = [0u8; FRAME_BYTES - 1];
        assert_eq!(client.discover(0, &mut short), Err(Error::NoRoom));
        assert_eq!(client.state(), State::Idle);
        let mut exact = [0u8; FRAME_BYTES];
        assert_eq!(client.discover(0, &mut exact), Ok(FRAME_BYTES));
    }

    const OTHER_MAC: Mac = Mac([0x52, 0x55, 0x0a, 0x00, 0x02, 0x09]);
    const OTHER: Ipv4Addr = Ipv4Addr([10, 0, 2, 9]);

    /// An acknowledgement of `your` from `server` (at `mac`) for a lease of
    /// `lease` seconds, naming T1 and T2 when given.
    fn ack(mac: Mac, server: Ipv4Addr, your: Ipv4Addr, lease: u32, t1: Option<u32>, t2: Option<u32>) -> Vec<u8> {
        let mut options = vec![OPT_MESSAGE_TYPE, 1, Kind::Ack.code(), OPT_SERVER_ID, 4];
        options.extend_from_slice(&server.0);
        options.extend_from_slice(&[OPT_LEASE_TIME, 4]);
        options.extend_from_slice(&lease.to_be_bytes());
        if let Some(t1) = t1 {
            options.extend_from_slice(&[OPT_RENEWAL_TIME, 4]);
            options.extend_from_slice(&t1.to_be_bytes());
        }
        if let Some(t2) = t2 {
            options.extend_from_slice(&[OPT_REBINDING_TIME, 4]);
            options.extend_from_slice(&t2.to_be_bytes());
        }
        options.push(OPT_END);
        let data = message(OP_REPLY, XID_VALUE, MAC, your, &options);
        frame_by(mac, server, Ipv4Addr::BROADCAST, (SERVER_PORT, CLIENT_PORT), &data)
    }

    fn reply_with(lease: u32, t1: Option<u32>, t2: Option<u32>) -> Reply {
        let frame = ack(SERVER_MAC, SERVER, OFFERED, lease, t1, t2);
        let data = &frame[ETH_HEADER + IPV4_HEADER + UDP_HEADER..];
        Reply::parse(data).unwrap()
    }

    /// How a frame the client sent is addressed: Ethernet destination, IP
    /// source and destination, `ciaddr`, and its options.
    fn addressed(frame: &[u8]) -> (Mac, Ipv4Addr, Ipv4Addr, Ipv4Addr, Vec<u8>) {
        let ethernet = Ethernet::parse(frame).unwrap();
        assert_eq!(ethernet.source, MAC);
        let ip = Ipv4::parse(ethernet.payload).unwrap();
        let udp = Udp::parse(ip.payload, ip.source, ip.destination).unwrap();
        assert_eq!((udp.source_port, udp.destination_port), (CLIENT_PORT, SERVER_PORT));
        let data = udp.data;
        assert_eq!(data[XID..XID + 4], XID_VALUE.to_be_bytes());
        let mut kinds = Vec::new();
        let mut at = OPTIONS;
        while data[at] != OPT_END {
            kinds.push(data[at]);
            at += 2 + usize::from(data[at + 1]);
        }
        (ethernet.destination, ip.source, ip.destination, ip_at(data, CIADDR), kinds)
    }

    /// A client bound at `at` seconds to `OFFERED` from `SERVER` by `ack`.
    fn bound(at: u64, ack: &[u8]) -> (Client, Lease) {
        let mut client = Client::new(MAC, XID_VALUE);
        let mut out = [0u8; 600];
        client.discover(at, &mut out).unwrap();
        client.handle(at, &server_frame(Kind::Offer, XID_VALUE, OFFERED), &mut out);
        let Step::Bound(lease) = client.handle(at, ack, &mut out) else {
            panic!("not bound");
        };
        assert_eq!(client.bound_at(), at);
        (client, lease)
    }

    #[test]
    fn lease_times_are_bounded_as_dhclient_bounds_them() {
        let times = |lease: u32, t1, t2| {
            let lease = Lease::granted(&reply_with(lease, t1, t2), OFFERED, SERVER, lease);
            (lease.seconds, lease.renew_seconds, lease.rebind_seconds)
        };
        // Unnamed: T1 half the lease, T2 seven quarters of T1.
        assert_eq!(times(86_400, None, None), (86_400, 43_200, 75_600));
        assert_eq!(times(3_601, None, None), (3_601, 1_800, 3_150));
        // Named within the bounds: kept.
        assert_eq!(times(1_000, Some(100), Some(150)), (1_000, 100, 150));
        assert_eq!(times(1_000, Some(500), Some(875)), (1_000, 500, 875));
        assert_eq!(times(1_000, Some(0), Some(0)), (1_000, 0, 0));
        // Named past them: cut back to them.
        assert_eq!(times(1_000, Some(501), Some(999)), (1_000, 500, 875));
        assert_eq!(times(1_000, Some(100), Some(176)), (1_000, 100, 175));
        assert_eq!(times(1_000, None, Some(u32::MAX)), (1_000, 500, 875));
        // Short leases are taken as a minute.
        assert_eq!(times(59, None, None), (60, 30, 49));
        assert_eq!(times(0, Some(40), Some(40)), (60, 30, 40));
        assert_eq!(times(60, None, None), (60, 30, 49));
    }

    #[test]
    fn backoff_grows_then_stays_near_the_cutoff() {
        assert_eq!(backoff(0, u32::MAX), INITIAL_INTERVAL);
        assert_eq!(backoff(3, 0), 3);
        // `random` is used from its upper bits.
        assert_eq!(backoff(3, 3), 3);
        assert_eq!(backoff(3, 4), 4);
        assert_eq!(backoff(3, 5 << 2), 8);
        assert_eq!(backoff(3, 6 << 2), 3);
        assert_eq!(backoff(8, 7 << 2), 15);
        // Past the cutoff: drawn again from 7 to 21.
        assert_eq!(backoff(8, 8 << 2), 7 + 8);
        assert_eq!(backoff(8, 15 << 2), 7);
        assert_eq!(backoff(8, 29 << 2), 7 + 14);
        assert_eq!(backoff(15, 0), 15);
        for random in (0..u32::MAX).step_by(65_537) {
            for interval in 1..=BACKOFF_CUTOFF {
                let next = backoff(interval, random);
                let grown = interval + u64::from(random >> 2) % (2 * interval);
                if grown <= BACKOFF_CUTOFF {
                    assert_eq!(next, grown);
                } else {
                    assert!((BACKOFF_CUTOFF / 2..=BACKOFF_CUTOFF / 2 + BACKOFF_CUTOFF - 1).contains(&next));
                }
            }
        }
    }

    #[test]
    fn unanswered_messages_are_resent_and_requests_give_up() {
        let mut client = Client::new(MAC, XID_VALUE);
        let mut out = [0u8; 600];
        assert_eq!(client.poll(50, 0, &mut out), Step::Ignored);
        client.discover(0, &mut out).unwrap();
        assert_eq!(client.poll(52, 0, &mut out), Step::Ignored);
        let Step::Send(length) = client.poll(53, 5 << 2, &mut out) else { panic!("discover not resent") };
        assert_eq!(sent_options(&out[..length])[0], (OPT_MESSAGE_TYPE, vec![1]));
        // The wait grew to 8.
        assert_eq!(client.poll(60, 0, &mut out), Step::Ignored);
        assert_eq!(client.deadline(), Some(61));
        assert!(matches!(client.poll(61, 0, &mut out), Step::Send(_)));
        // An offer: requests go out until ten seconds have passed.
        client.handle(0, &server_frame(Kind::Offer, XID_VALUE, OFFERED), &mut out);
        assert_eq!(client.poll(63, 0, &mut out), Step::Ignored);
        let Step::Send(length) = client.poll(64, 0, &mut out) else { panic!("request not resent") };
        assert_eq!(sent_options(&out[..length])[0], (OPT_MESSAGE_TYPE, vec![3]));
        assert!(matches!(client.poll(67, 0, &mut out), Step::Send(_)));
        assert!(matches!(client.poll(70, 0, &mut out), Step::Send(_)));
        // Ten seconds after the first request is not yet past the limit.
        assert_eq!(client.poll(71, 0, &mut out), Step::Ignored);
        let Step::Send(length) = client.poll(72, 0, &mut out) else { panic!("did not start again") };
        assert_eq!(client.state(), State::Selecting);
        assert_eq!(sent_options(&out[..length])[0], (OPT_MESSAGE_TYPE, vec![1]));
        // The clock never goes back.
        assert_eq!(client.poll(10, 0, &mut out), Step::Ignored);
        assert!(matches!(client.poll(75, 0, &mut out), Step::Send(_)));
    }

    #[test]
    fn renewal_asks_the_granting_server_by_unicast() {
        let (mut client, lease) = bound(100, &ack(SERVER_MAC, SERVER, OFFERED, 120, None, None));
        assert_eq!((lease.seconds, lease.renew_seconds, lease.rebind_seconds), (120, 60, 105));
        let mut out = [0u8; 600];
        assert_eq!(client.poll(159, 0, &mut out), Step::Ignored);
        let Step::Send(length) = client.poll(160, 0, &mut out) else { panic!("no renewal") };
        assert_eq!(client.state(), State::Renewing(lease));
        assert_eq!(
            addressed(&out[..length]),
            (SERVER_MAC, OFFERED, SERVER, OFFERED, vec![OPT_MESSAGE_TYPE, OPT_PARAMETER_LIST])
        );
        assert_eq!(client.resend(&mut out), Ok(length));
        assert_eq!(addressed(&out[..length]).2, SERVER);
        // A clock read that went back is taken as no time passing.
        assert_eq!(client.poll(10, 0, &mut out), Step::Ignored);
        // An acknowledgement from another server, or for another address,
        // does not extend it; the granting server's does, from now.
        assert_eq!(client.handle(0, &ack(OTHER_MAC, OTHER, OFFERED, 120, None, None), &mut out), Step::Ignored);
        assert_eq!(client.handle(0, &ack(SERVER_MAC, SERVER, OTHER, 120, None, None), &mut out), Step::Ignored);
        assert_eq!(client.state(), State::Renewing(lease));
        let Step::Bound(renewed) = client.handle(0, &ack(SERVER_MAC, SERVER, OFFERED, 300, None, None), &mut out)
        else {
            panic!("not renewed")
        };
        assert_eq!((renewed.address, renewed.seconds, renewed.renew_seconds), (OFFERED, 300, 150));
        assert_eq!(client.bound_at(), 160);
        assert_eq!(client.poll(309, 0, &mut out), Step::Ignored);
        assert!(matches!(client.poll(310, 0, &mut out), Step::Send(_)));
    }

    #[test]
    fn rebinding_broadcasts_and_takes_any_server() {
        let (mut client, lease) = bound(100, &ack(SERVER_MAC, SERVER, OFFERED, 120, Some(20), Some(30)));
        let mut out = [0u8; 600];
        assert!(matches!(client.poll(120, 0, &mut out), Step::Send(_)));
        assert_eq!(client.state(), State::Renewing(lease));
        // At T2 exactly, still renewing; after it, rebinding.
        assert!(matches!(client.poll(130, 0, &mut out), Step::Send(_)));
        assert_eq!(client.state(), State::Renewing(lease));
        let Step::Send(length) = client.poll(131, 0, &mut out) else { panic!("no rebinding") };
        assert_eq!(client.state(), State::Rebinding(lease));
        assert_eq!(
            addressed(&out[..length]),
            (Mac::BROADCAST, OFFERED, Ipv4Addr::BROADCAST, OFFERED, vec![OPT_MESSAGE_TYPE, OPT_PARAMETER_LIST])
        );
        assert_eq!(client.resend(&mut out), Ok(length));
        assert_eq!(addressed(&out[..length]).2, Ipv4Addr::BROADCAST);
        // Any server may extend it now, and is asked from then on.
        assert_eq!(client.handle(0, &ack(OTHER_MAC, OTHER, OTHER, 120, None, None), &mut out), Step::Ignored);
        let Step::Bound(rebound) = client.handle(0, &ack(OTHER_MAC, OTHER, OFFERED, 120, None, None), &mut out)
        else {
            panic!("not rebound")
        };
        assert_eq!(rebound.server, OTHER);
        let Step::Send(length) = client.poll(191, 0, &mut out) else { panic!("no renewal") };
        assert_eq!(addressed(&out[..length]).0, OTHER_MAC);
        assert_eq!(addressed(&out[..length]).2, OTHER);
    }

    #[test]
    fn bound_skips_straight_to_rebinding_past_t2() {
        let (mut client, lease) = bound(0, &ack(SERVER_MAC, SERVER, OFFERED, 120, None, None));
        let mut out = [0u8; 600];
        assert!(matches!(client.poll(106, 0, &mut out), Step::Send(_)));
        assert_eq!(client.state(), State::Rebinding(lease));
    }

    #[test]
    fn an_unrenewed_lease_expires_and_waits_stop_at_its_end() {
        let (mut client, _) = bound(0, &ack(SERVER_MAC, SERVER, OFFERED, 120, None, None));
        let mut out = [0u8; 600];
        assert_eq!(client.deadline(), Some(60));
        assert!(matches!(client.poll(110, 5 << 2, &mut out), Step::Send(_)));
        // The first wait is three seconds, whatever the draw; then they grow,
        // up to the end.
        assert_eq!(client.deadline(), Some(113));
        assert_eq!(client.poll(112, 0, &mut out), Step::Ignored);
        assert!(matches!(client.poll(113, 2 << 2, &mut out), Step::Send(_)));
        assert_eq!(client.deadline(), Some(118));
        assert_eq!(client.poll(117, 0, &mut out), Step::Ignored);
        assert!(matches!(client.poll(118, 14 << 2, &mut out), Step::Send(_)));
        // A draw of 9 would wait past the end at 120; it waits to 121.
        assert_eq!(client.deadline(), Some(121));
        assert_eq!(client.poll(120, 0, &mut out), Step::Ignored);
        assert_eq!(client.poll(121, 0, &mut out), Step::Expired);
        assert_eq!(client.state(), State::Idle);
        assert_eq!(client.deadline(), None);
        assert_eq!(client.poll(200, 0, &mut out), Step::Ignored);
        assert_eq!(client.resend(&mut out), Err(Error::NotWaiting));
    }

    #[test]
    fn a_nak_while_extending_drops_the_address() {
        let nak = |mac, server: Ipv4Addr| {
            let data = message(OP_REPLY, XID_VALUE, MAC, Ipv4Addr::UNSPECIFIED, &standard(Kind::Nak, server));
            frame_by(mac, server, Ipv4Addr::BROADCAST, (SERVER_PORT, CLIENT_PORT), &data)
        };
        let mut out = [0u8; 600];
        let (mut client, _) = bound(0, &ack(SERVER_MAC, SERVER, OFFERED, 120, None, None));
        client.poll(60, 0, &mut out);
        assert_eq!(client.handle(0, &nak(OTHER_MAC, OTHER), &mut out), Step::Ignored);
        assert_eq!(client.handle(0, &nak(SERVER_MAC, SERVER), &mut out), Step::Refused);
        assert_eq!(client.state(), State::Refused);
        assert_eq!(client.poll(200, 0, &mut out), Step::Ignored);

        let (mut client, _) = bound(0, &ack(SERVER_MAC, SERVER, OFFERED, 120, None, None));
        client.poll(106, 0, &mut out);
        assert_eq!(client.handle(0, &nak(OTHER_MAC, OTHER), &mut out), Step::Refused);
    }

    #[test]
    fn time_options_are_read_and_checked() {
        let reply = reply_with(1_000, Some(400), Some(700));
        assert_eq!((reply.lease_seconds, reply.renewal_seconds, reply.rebind_seconds), (Some(1_000), Some(400), Some(700)));
        for bad in [
            &[OPT_MESSAGE_TYPE, 1, 5, OPT_RENEWAL_TIME, 3, 0, 0, 1, OPT_END][..],
            &[OPT_MESSAGE_TYPE, 1, 5, OPT_REBINDING_TIME, 5, 0, 0, 0, 1, 0, OPT_END],
            &[OPT_MESSAGE_TYPE, 1, 5, OPT_RENEWAL_TIME, 4, 0, 0, 0, 1, OPT_RENEWAL_TIME, 4, 0, 0, 0, 1, OPT_END],
            &[OPT_MESSAGE_TYPE, 1, 5, OPT_REBINDING_TIME, 4, 0, 0, 0, 1, OPT_REBINDING_TIME, 4, 0, 0, 0, 1, OPT_END],
        ] {
            let data = message(OP_REPLY, XID_VALUE, MAC, OFFERED, bad);
            assert_eq!(Reply::parse(&data), Err(Error::BadOption));
        }
    }

    #[test]
    fn discover_and_handle_read_the_clock_too() {
        // A caller whose clock starts late never polls before the exchange.
        let mut client = Client::new(MAC, XID_VALUE);
        let mut out = [0u8; 600];
        client.discover(1_000, &mut out).unwrap();
        assert_eq!(client.deadline(), Some(1_003));
        client.handle(1_002, &server_frame(Kind::Offer, XID_VALUE, OFFERED), &mut out);
        assert_eq!(client.deadline(), Some(1_005));
        // Ten seconds after the request, not after time 0: still requesting.
        assert!(matches!(client.poll(1_012, 0, &mut out), Step::Send(_)));
        assert!(matches!(client.state(), State::Requesting { .. }));
        let Step::Bound(lease) = client.handle(1_013, &server_frame(Kind::Ack, XID_VALUE, OFFERED), &mut out)
        else {
            panic!("not bound")
        };
        assert_eq!(client.bound_at(), 1_013);
        assert_eq!(client.deadline(), Some(1_013 + u64::from(lease.renew_seconds)));
        assert_eq!(client.poll(1_013 + 43_199, 0, &mut out), Step::Ignored);
        assert!(matches!(client.poll(1_013 + 43_200, 0, &mut out), Step::Send(_)));
        assert_eq!(client.state(), State::Renewing(lease));
    }

    #[test]
    fn an_early_t2_waits_for_t1_and_then_broadcasts() {
        let (mut client, lease) = bound(0, &ack(SERVER_MAC, SERVER, OFFERED, 1_000, Some(400), Some(100)));
        assert_eq!((lease.renew_seconds, lease.rebind_seconds), (400, 100));
        let mut out = [0u8; 600];
        assert_eq!(client.poll(101, 0, &mut out), Step::Ignored);
        assert_eq!(client.poll(399, 0, &mut out), Step::Ignored);
        let Step::Send(length) = client.poll(400, 0, &mut out) else { panic!("nothing at T1") };
        assert_eq!(client.state(), State::Rebinding(lease));
        assert_eq!(addressed(&out[..length]).2, Ipv4Addr::BROADCAST);
    }

    #[test]
    fn times_near_the_end_of_the_clock_do_not_overflow() {
        let (mut client, lease) = bound(u64::MAX - 10, &ack(SERVER_MAC, SERVER, OFFERED, 120, None, None));
        let mut out = [0u8; 600];
        assert_eq!(client.deadline(), Some(u64::MAX));
        assert_eq!(client.poll(u64::MAX - 1, 0, &mut out), Step::Ignored);
        assert!(matches!(client.poll(u64::MAX, u32::MAX, &mut out), Step::Send(_)));
        assert_eq!(client.state(), State::Renewing(lease));
        assert_eq!(client.deadline(), Some(u64::MAX));
        let mut fresh = Client::new(MAC, XID_VALUE);
        fresh.discover(u64::MAX, &mut out).unwrap();
        assert_eq!(fresh.deadline(), Some(u64::MAX));
        assert!(matches!(fresh.poll(u64::MAX, u32::MAX, &mut out), Step::Send(_)));
    }

    #[test]
    fn a_link_that_comes_back_confirms_the_lease_held() {
        let granted = ack(SERVER_MAC, SERVER, OFFERED, 3_600, None, None);
        let (mut client, lease) = bound(10, &granted);
        let mut out = [0u8; FRAME_BYTES];
        let length = client.link_restored(100, &mut out).unwrap();
        assert_eq!(client.state(), State::Rebooting(lease));
        // INIT-REBOOT: broadcast from 0.0.0.0, `ciaddr` empty, the address
        // asked for and no server named.
        let (to, from, dest, ciaddr, kinds) = addressed(&out[..length]);
        assert_eq!((to, from, dest, ciaddr), (Mac::BROADCAST, Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST, Ipv4Addr::UNSPECIFIED));
        assert!(kinds.contains(&OPT_REQUESTED_ADDRESS) && !kinds.contains(&OPT_SERVER_ID));
        // Unanswered, it is sent again after its wait, not before.
        assert_eq!(client.poll(101, 0, &mut out), Step::Ignored);
        assert!(matches!(client.poll(100 + INITIAL_INTERVAL, 0, &mut out), Step::Send(_)));
        // The server's acknowledgement binds the lease again from now.
        let again = ack(SERVER_MAC, SERVER, OFFERED, 3_600, None, None);
        assert_eq!(client.handle(120, &again, &mut out), Step::Bound(lease));
        assert_eq!((client.state(), client.bound_at()), (State::Bound(lease), 120));
        // An acknowledgement for another address is not this lease's.
        client.link_restored(130, &mut out).unwrap();
        assert_eq!(client.handle(131, &ack(SERVER_MAC, SERVER, OTHER, 3_600, None, None), &mut out), Step::Ignored);
        // A refusal means another network: the address is given up.
        assert_eq!(client.handle(132, &server_frame(Kind::Nak, XID_VALUE, Ipv4Addr::UNSPECIFIED), &mut out), Step::Refused);
        assert_eq!(client.state(), State::Refused);
        assert_eq!(client.link_restored(133, &mut out), Err(Error::NotWaiting));
    }

    #[test]
    fn an_unconfirmed_lease_still_ends_when_it_runs_out() {
        let (mut client, _) = bound(0, &ack(SERVER_MAC, SERVER, OFFERED, 60, None, None));
        let mut out = [0u8; FRAME_BYTES];
        client.link_restored(10, &mut out).unwrap();
        assert_eq!(client.poll(61, 0, &mut out), Step::Expired);
        assert_eq!(client.state(), State::Idle);
        assert_eq!(Client::new(MAC, XID_VALUE).link_restored(0, &mut out), Err(Error::NotWaiting));
    }

}
