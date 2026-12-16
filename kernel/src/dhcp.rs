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

#![cfg_attr(not(test), allow(dead_code))]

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
    /// Nothing to send in the client's present state.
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
                OPT_LEASE_TIME => {
                    if value.len() != 4 {
                        return Err(Error::BadOption);
                    }
                    once(&mut lease_seconds, u32::from_be_bytes([value[0], value[1], value[2], value[3]]))?;
                }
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

/// What the server granted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lease {
    pub address: Ipv4Addr,
    pub server: Ipv4Addr,
    pub netmask: Option<Ipv4Addr>,
    pub router: Option<Ipv4Addr>,
    pub dns: Option<Ipv4Addr>,
    pub seconds: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Nothing sent yet.
    Idle,
    /// DHCPDISCOVER sent; waiting for an offer.
    Selecting,
    /// DHCPREQUEST sent for `offered` from `server`; waiting for its answer.
    Requesting { offered: Ipv4Addr, server: Ipv4Addr },
    Bound(Lease),
    /// The server refused the request with DHCPNAK.
    Refused,
}

/// What `Client::handle` did with a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Not a reply to this client, or not one it is waiting for.
    Ignored,
    /// A malformed reply, or an offer or acknowledgement it cannot use.
    Dropped(Error),
    /// A frame of this length was written to `out`, to be sent.
    Send(usize),
    Bound(Lease),
    Refused,
}

pub struct Client {
    mac: Mac,
    xid: u32,
    state: State,
    identification: u16,
}

impl Client {
    /// A client for the interface with address `mac`. `xid` names the
    /// exchange; a caller should pick one another client is unlikely to use.
    pub const fn new(mac: Mac, xid: u32) -> Self {
        Self { mac, xid, state: State::Idle, identification: 0 }
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// Starts an exchange from the beginning: writes DHCPDISCOVER to `out`
    /// and waits for an offer. Returns the frame length.
    pub fn discover(&mut self, out: &mut [u8]) -> Result<usize, Error> {
        let length = self.write(out, Kind::Discover, None)?;
        self.state = State::Selecting;
        Ok(length)
    }

    /// Writes the message the client is waiting on an answer to again, for
    /// a caller whose wait ran out.
    pub fn resend(&mut self, out: &mut [u8]) -> Result<usize, Error> {
        match self.state {
            State::Selecting => self.write(out, Kind::Discover, None),
            State::Requesting { offered, server } => self.write(out, Kind::Request, Some((offered, server))),
            State::Idle | State::Bound(_) | State::Refused => Err(Error::NotWaiting),
        }
    }

    /// Reads one received frame. An acceptable offer while selecting is
    /// answered with DHCPREQUEST written to `out`.
    pub fn handle(&mut self, frame: &[u8], out: &mut [u8]) -> Step {
        let reply = match self.reply(frame) {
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
                match self.write(out, Kind::Request, Some((reply.your, server))) {
                    Ok(length) => {
                        self.state = State::Requesting { offered: reply.your, server };
                        Step::Send(length)
                    }
                    Err(error) => Step::Dropped(error),
                }
            }
            (State::Requesting { offered, server }, Kind::Ack) => {
                if reply.server != Some(server) || reply.your != offered {
                    return Step::Ignored;
                }
                let Some(seconds) = reply.lease_seconds else {
                    return Step::Dropped(Error::Incomplete);
                };
                let lease = Lease {
                    address: offered,
                    server,
                    netmask: reply.netmask,
                    router: reply.router,
                    dns: reply.dns,
                    seconds,
                };
                self.state = State::Bound(lease);
                Step::Bound(lease)
            }
            (State::Requesting { server, .. }, Kind::Nak) => {
                if reply.server != Some(server) {
                    return Step::Ignored;
                }
                self.state = State::Refused;
                Step::Refused
            }
            _ => Step::Ignored,
        }
    }

    /// The server's message in `frame`, `None` when the frame is not one
    /// sent to this client.
    fn reply(&self, frame: &[u8]) -> Result<Option<Reply>, Error> {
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
        Ok(Some(reply))
    }

    /// Writes a broadcast DHCPDISCOVER or DHCPREQUEST (for `asked`, the
    /// offered address and the server that offered it).
    fn write(&mut self, out: &mut [u8], kind: Kind, asked: Option<(Ipv4Addr, Ipv4Addr)>) -> Result<usize, Error> {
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
        // `ciaddr` stays zero: the client owns no address while it asks.
        debug_assert!(message[CIADDR..CIADDR + 4] == [0; 4]);
        message[CHADDR..CHADDR + 6].copy_from_slice(&self.mac.0);
        message[FIXED_BYTES..OPTIONS].copy_from_slice(&COOKIE);
        let mut at = OPTIONS;
        let mut put = |bytes: &[u8]| {
            message[at..at + bytes.len()].copy_from_slice(bytes);
            at += bytes.len();
        };
        put(&[OPT_MESSAGE_TYPE, 1, kind.code()]);
        if let Some((offered, server)) = asked {
            put(&[OPT_REQUESTED_ADDRESS, 4]);
            put(&offered.0);
            put(&[OPT_SERVER_ID, 4]);
            put(&server.0);
        }
        put(&[OPT_PARAMETER_LIST, PARAMETERS.len() as u8]);
        put(&PARAMETERS);
        put(&[OPT_END]);
        let map = |_| Error::NoRoom;
        let udp = write_udp(
            &mut out[udp_at..],
            Ipv4Addr::UNSPECIFIED,
            Ipv4Addr::BROADCAST,
            CLIENT_PORT,
            SERVER_PORT,
            MESSAGE_BYTES,
        )
        .map_err(map)?;
        self.identification = self.identification.wrapping_add(1);
        let packet = write_ipv4(
            &mut out[ip_at..],
            Ipv4Addr::UNSPECIFIED,
            Ipv4Addr::BROADCAST,
            PROTO_UDP,
            self.identification,
            udp,
        )
        .map_err(map)?;
        write_ethernet(out, Mac::BROADCAST, self.mac, ETHERTYPE_IPV4, packet).map_err(map)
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
        let mut out = vec![0u8; ETH_HEADER + IPV4_HEADER + UDP_HEADER + data.len() + 64];
        let udp_at = ETH_HEADER + IPV4_HEADER;
        out[udp_at + UDP_HEADER..udp_at + UDP_HEADER + data.len()].copy_from_slice(data);
        let udp = write_udp(&mut out[udp_at..], source, destination, ports.0, ports.1, data.len()).unwrap();
        let ip = write_ipv4(&mut out[ETH_HEADER..], source, destination, PROTO_UDP, 7, udp).unwrap();
        let length = write_ethernet(&mut out, Mac::BROADCAST, SERVER_MAC, ETHERTYPE_IPV4, ip).unwrap();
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
        let length = client.discover(&mut out).unwrap();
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
        client.discover(&mut out).unwrap();
        let Step::Send(length) = client.handle(&server_frame(Kind::Offer, XID_VALUE, OFFERED), &mut out) else {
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
        };
        assert_eq!(client.handle(&server_frame(Kind::Ack, XID_VALUE, OFFERED), &mut out), Step::Bound(lease));
        assert_eq!(client.state(), State::Bound(lease));
        // Bound: later replies change nothing and nothing is resent.
        assert_eq!(client.handle(&server_frame(Kind::Nak, XID_VALUE, OFFERED), &mut out), Step::Ignored);
        assert_eq!(client.resend(&mut out), Err(Error::NotWaiting));
    }

    #[test]
    fn nak_from_the_server_refuses_and_discover_starts_again() {
        let mut client = Client::new(MAC, XID_VALUE);
        let mut out = [0u8; 600];
        client.discover(&mut out).unwrap();
        client.handle(&server_frame(Kind::Offer, XID_VALUE, OFFERED), &mut out);
        let nak = message(OP_REPLY, XID_VALUE, MAC, Ipv4Addr::UNSPECIFIED, &standard(Kind::Nak, SERVER));
        let nak = frame(SERVER, Ipv4Addr::BROADCAST, (SERVER_PORT, CLIENT_PORT), &nak);
        assert_eq!(client.handle(&nak, &mut out), Step::Refused);
        assert_eq!(client.state(), State::Refused);
        assert_eq!(client.resend(&mut out), Err(Error::NotWaiting));
        client.discover(&mut out).unwrap();
        assert_eq!(client.state(), State::Selecting);
    }

    #[test]
    fn resend_repeats_the_message_being_answered() {
        let mut client = Client::new(MAC, XID_VALUE);
        let mut out = [0u8; 600];
        assert_eq!(client.resend(&mut out), Err(Error::NotWaiting));
        client.discover(&mut out).unwrap();
        let length = client.resend(&mut out).unwrap();
        assert_eq!(sent_options(&out[..length])[0], (OPT_MESSAGE_TYPE, vec![1]));
        client.handle(&server_frame(Kind::Offer, XID_VALUE, OFFERED), &mut out);
        let length = client.resend(&mut out).unwrap();
        let options = sent_options(&out[..length]);
        assert_eq!(options[0], (OPT_MESSAGE_TYPE, vec![3]));
        assert_eq!(options[1], (OPT_REQUESTED_ADDRESS, OFFERED.0.to_vec()));
    }

    #[test]
    fn replies_for_someone_else_are_ignored() {
        let mut client = Client::new(MAC, XID_VALUE);
        let mut out = [0u8; 600];
        client.discover(&mut out).unwrap();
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
            assert_eq!(client.handle(&frame, &mut out), Step::Ignored, "{name}");
            assert_eq!(client.state(), State::Selecting, "{name}");
        }
        assert!(matches!(client.handle(&to_offered, &mut out), Step::Send(_)));
    }

    #[test]
    fn replies_out_of_turn_are_ignored() {
        let mut client = Client::new(MAC, XID_VALUE);
        let mut out = [0u8; 600];
        assert_eq!(client.handle(&server_frame(Kind::Offer, XID_VALUE, OFFERED), &mut out), Step::Ignored);
        assert_eq!(client.state(), State::Idle);
        client.discover(&mut out).unwrap();
        assert_eq!(client.handle(&server_frame(Kind::Ack, XID_VALUE, OFFERED), &mut out), Step::Ignored);
        assert_eq!(client.handle(&server_frame(Kind::Nak, XID_VALUE, OFFERED), &mut out), Step::Ignored);
        client.handle(&server_frame(Kind::Offer, XID_VALUE, OFFERED), &mut out);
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
            assert_eq!(client.handle(&frame, &mut out), Step::Ignored);
            assert_eq!(client.state(), requesting);
        }
    }

    #[test]
    fn unusable_offers_and_acks_are_dropped() {
        let mut out = [0u8; 600];
        let mut client = Client::new(MAC, XID_VALUE);
        client.discover(&mut out).unwrap();
        let mut no_server = vec![OPT_MESSAGE_TYPE, 1, Kind::Offer.code(), OPT_END];
        let data = message(OP_REPLY, XID_VALUE, MAC, OFFERED, &no_server);
        let frame_without_server = frame(SERVER, Ipv4Addr::BROADCAST, (SERVER_PORT, CLIENT_PORT), &data);
        assert_eq!(client.handle(&frame_without_server, &mut out), Step::Dropped(Error::Incomplete));
        for your in [Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST, Ipv4Addr([224, 0, 0, 1])] {
            no_server = standard(Kind::Offer, SERVER);
            let data = message(OP_REPLY, XID_VALUE, MAC, your, &no_server);
            let frame = frame(SERVER, Ipv4Addr::BROADCAST, (SERVER_PORT, CLIENT_PORT), &data);
            assert_eq!(client.handle(&frame, &mut out), Step::Dropped(Error::Incomplete), "{your:?}");
        }
        assert_eq!(client.state(), State::Selecting);
        let mut short = [0u8; FRAME_BYTES - 1];
        assert_eq!(
            client.handle(&server_frame(Kind::Offer, XID_VALUE, OFFERED), &mut short),
            Step::Dropped(Error::NoRoom)
        );
        assert_eq!(client.state(), State::Selecting);
        client.handle(&server_frame(Kind::Offer, XID_VALUE, OFFERED), &mut out);
        let mut no_lease = vec![OPT_MESSAGE_TYPE, 1, Kind::Ack.code(), OPT_SERVER_ID, 4];
        no_lease.extend_from_slice(&SERVER.0);
        no_lease.push(OPT_END);
        let data = message(OP_REPLY, XID_VALUE, MAC, OFFERED, &no_lease);
        let ack = frame(SERVER, Ipv4Addr::BROADCAST, (SERVER_PORT, CLIENT_PORT), &data);
        assert_eq!(client.handle(&ack, &mut out), Step::Dropped(Error::Incomplete));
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
        client.discover(&mut out).unwrap();
        let data = message(OP_REPLY, XID_VALUE, MAC, OFFERED, &[OPT_MESSAGE_TYPE, 1, 2]);
        let frame = frame(SERVER, Ipv4Addr::BROADCAST, (SERVER_PORT, CLIENT_PORT), &data);
        assert_eq!(client.handle(&frame, &mut out), Step::Dropped(Error::Truncated));
        assert_eq!(client.state(), State::Selecting);
        // Not a frame at all.
        assert_eq!(client.handle(&[0u8; 10], &mut out), Step::Ignored);
    }

    #[test]
    fn writing_needs_room_for_a_whole_frame() {
        let mut client = Client::new(MAC, XID_VALUE);
        let mut short = [0u8; FRAME_BYTES - 1];
        assert_eq!(client.discover(&mut short), Err(Error::NoRoom));
        assert_eq!(client.state(), State::Idle);
        let mut exact = [0u8; FRAME_BYTES];
        assert_eq!(client.discover(&mut exact), Ok(FRAME_BYTES));
    }
}
