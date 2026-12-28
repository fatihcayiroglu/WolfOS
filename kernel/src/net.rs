//! Network packets: Ethernet II, ARP, IPv4, ICMP echo and UDP (ADR-0211).
//!
//! This module reads and writes frames in caller-owned buffers. It touches
//! no hardware and allocates nothing: a network driver hands it a received
//! frame and sends whatever frame it writes back. Header layouts and
//! constants follow the Linux v6.12 UAPI headers kept under
//! `refs/linux-v6.12` (`if_ether.h`, `if_arp.h`, `ip.h`, `icmp.h`, `udp.h`,
//! `in.h`, `net/ip.h`); no code is copied from them.
//!
//! Every reader refuses rather than guesses: a frame or packet that is too
//! short, claims a length it does not have, or carries a bad checksum is an
//! error, never a partly read packet. IPv4 fragments and IP options beyond
//! the header length are accepted only as far as stated in `Ipv4::parse`.
//!
//! `Host` answers the traffic an address owner must answer, ARP requests
//! and ICMP echo requests for its own address, and hands UDP datagrams and
//! TCP segments for its own address to the caller (`tcp` reads the latter,
//! ADR-0386). It never answers a broadcast or multicast
//! source, and never answers a packet sent to a broadcast address.


/// Octets in an Ethernet address (`ETH_ALEN`).
pub const MAC_BYTES: usize = 6;
/// Octets in an Ethernet header (`ETH_HLEN`).
pub const ETH_HEADER: usize = 14;
/// The shortest frame without its check sequence (`ETH_ZLEN`).
pub const ETH_MIN_FRAME: usize = 60;
/// The longest frame without its check sequence (`ETH_FRAME_LEN`).
pub const ETH_MAX_FRAME: usize = 1514;
/// EtherType of IPv4 (`ETH_P_IP`).
pub const ETHERTYPE_IPV4: u16 = 0x0800;
/// EtherType of ARP (`ETH_P_ARP`).
pub const ETHERTYPE_ARP: u16 = 0x0806;

/// ARP hardware type of Ethernet (`ARPHRD_ETHER`).
const ARP_HW_ETHERNET: u16 = 1;
/// ARP opcodes (`ARPOP_REQUEST`, `ARPOP_REPLY`).
const ARP_REQUEST: u16 = 1;
const ARP_REPLY: u16 = 2;
/// An Ethernet/IPv4 ARP packet: the fixed header and two address pairs.
pub const ARP_BYTES: usize = 8 + 2 * (MAC_BYTES + 4);

/// IPv4 header without options.
pub const IPV4_HEADER: usize = 20;
/// IPv4 protocol numbers (`IPPROTO_ICMP`, `IPPROTO_UDP`).
pub const PROTO_ICMP: u8 = 1;
pub const PROTO_UDP: u8 = 17;
/// IPv4 protocol number of TCP (`IPPROTO_TCP`).
pub const PROTO_TCP: u8 = 6;
/// `frag_off` bits (`IP_DF`, `IP_MF`, `IP_OFFSET`).
const IP_DF: u16 = 0x4000;
const IP_MF: u16 = 0x2000;
const IP_OFFSET: u16 = 0x1fff;
/// The time to live of packets this module writes.
pub const DEFAULT_TTL: u8 = 64;

/// ICMP types (`ICMP_ECHOREPLY`, `ICMP_ECHO`).
const ICMP_ECHO_REPLY: u8 = 0;
const ICMP_ECHO_REQUEST: u8 = 8;
/// ICMP header: type, code, checksum, identifier, sequence.
pub const ICMP_HEADER: usize = 8;

/// UDP header: ports, length, checksum.
pub const UDP_HEADER: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Shorter than its header, or than the length it claims.
    Truncated,
    /// A length field that no packet of this kind may hold.
    BadLength,
    /// The checksum does not match.
    BadChecksum,
    /// A version, type or field value this module does not read.
    Unsupported,
    /// An IPv4 fragment; reassembly is not implemented.
    Fragment,
    /// The output buffer is too small.
    NoRoom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mac(pub [u8; MAC_BYTES]);

impl Mac {
    pub const BROADCAST: Self = Self([0xff; MAC_BYTES]);
    pub const ZERO: Self = Self([0; MAC_BYTES]);

    /// Broadcast or multicast: the group bit of the first octet.
    pub const fn is_group(self) -> bool {
        self.0[0] & 1 != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ipv4Addr(pub [u8; 4]);

impl Ipv4Addr {
    pub const UNSPECIFIED: Self = Self([0; 4]);
    pub const BROADCAST: Self = Self([255; 4]);

    /// 224.0.0.0/4.
    pub const fn is_multicast(self) -> bool {
        self.0[0] & 0xf0 == 0xe0
    }
}

/// An IPv6 address.
#[cfg(any(test, net_stack))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ipv6Addr(pub [u8; 16]);

#[cfg(any(test, net_stack))]
impl Ipv6Addr {
    pub const UNSPECIFIED: Self = Self([0; 16]);

    pub const fn is_multicast(self) -> bool {
        self.0[0] == 0xff
    }

    /// fe80::/10.
    pub const fn is_link_local(self) -> bool {
        self.0[0] == 0xfe && self.0[1] & 0xc0 == 0x80
    }

    /// An IPv4 address in IPv6 form (RFC 4291 section 2.5.5.2): never on the
    /// wire.
    pub const fn is_mapped(self) -> bool {
        u128::from_be_bytes(self.0) >> 32 == 0xffff
    }

    /// An address a packet can be sent to and come from.
    pub const fn is_unicast(self) -> bool {
        !self.is_multicast() && !self.is_mapped() && u128::from_be_bytes(self.0) > 1
    }

    /// The colon form (RFC 4291 section 2.2), without a zone.
    pub fn parse(text: &str) -> Option<Self> {
        text.parse::<core::net::Ipv6Addr>().ok().map(|ip| Self(ip.octets()))
    }
}

/// As RFC 5952 writes it.
#[cfg(any(test, net_stack))]
impl core::fmt::Display for Ipv6Addr {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::net::Ipv6Addr::from(self.0).fmt(f)
    }
}

impl core::fmt::Display for Ipv4Addr {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let [a, b, c, d] = self.0;
        write!(f, "{a}.{b}.{c}.{d}")
    }
}

impl core::fmt::Display for IpAddr {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::V4(ip) => ip.fmt(f),
            #[cfg(any(test, net_stack))]
            Self::V6(ip) => ip.fmt(f),
        }
    }
}

/// Either kind of address, for the protocols both carry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IpAddr {
    V4(Ipv4Addr),
    #[cfg(any(test, net_stack))]
    V6(Ipv6Addr),
}

impl From<Ipv4Addr> for IpAddr {
    fn from(ip: Ipv4Addr) -> Self {
        Self::V4(ip)
    }
}

#[cfg(any(test, net_stack))]
impl From<Ipv6Addr> for IpAddr {
    fn from(ip: Ipv6Addr) -> Self {
        Self::V6(ip)
    }
}

fn be16(bytes: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([bytes[at], bytes[at + 1]])
}

fn put16(bytes: &mut [u8], at: usize, value: u16) {
    bytes[at..at + 2].copy_from_slice(&value.to_be_bytes());
}

fn mac_at(bytes: &[u8], at: usize) -> Mac {
    let mut mac = [0; MAC_BYTES];
    mac.copy_from_slice(&bytes[at..at + MAC_BYTES]);
    Mac(mac)
}

fn ip_at(bytes: &[u8], at: usize) -> Ipv4Addr {
    Ipv4Addr([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// The Internet checksum: the one's complement of the one's complement sum
/// of 16-bit big-endian words, taken over `parts` as if they were one
/// stream, with a final odd octet padded by a zero.
pub fn checksum(parts: &[&[u8]]) -> u16 {
    let mut sum: u32 = 0;
    let mut high: Option<u8> = None;
    for part in parts {
        for &byte in *part {
            match high.take() {
                None => high = Some(byte),
                Some(first) => sum += u32::from(u16::from_be_bytes([first, byte])),
            }
            // Fold early so the sum never overflows, whatever the length.
            if sum > 0xffff {
                sum = (sum & 0xffff) + (sum >> 16);
            }
        }
    }
    if let Some(first) = high {
        sum += u32::from(u16::from_be_bytes([first, 0]));
    }
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

/// The pseudo-header a UDP or TCP checksum covers, whose length depends on
/// the addresses.
#[derive(Clone, Copy)]
pub struct Pseudo {
    data: [u8; 40],
    length: usize,
}

impl Pseudo {
    pub fn bytes(&self) -> &[u8] {
        &self.data[..self.length]
    }
}

/// The pseudo-header of IPv4 (RFC 768, RFC 9293 section 3.1) or IPv6 (RFC
/// 8200 section 8.1) for `length` bytes of `protocol`. Addresses of two
/// kinds never share a packet.
pub fn pseudo_header(source: IpAddr, destination: IpAddr, protocol: u8, length: usize) -> Pseudo {
    let mut data = [0u8; 40];
    match (source, destination) {
        (IpAddr::V4(source), IpAddr::V4(destination)) => {
            data[0..4].copy_from_slice(&source.0);
            data[4..8].copy_from_slice(&destination.0);
            data[9] = protocol;
            put16(&mut data, 10, length as u16);
            Pseudo { data, length: 12 }
        }
        #[cfg(any(test, net_stack))]
        (IpAddr::V6(source), IpAddr::V6(destination)) => {
            data[..16].copy_from_slice(&source.0);
            data[16..32].copy_from_slice(&destination.0);
            data[32..36].copy_from_slice(&(length as u32).to_be_bytes());
            data[39] = protocol;
            Pseudo { data, length: 40 }
        }
        #[cfg(any(test, net_stack))]
        _ => Pseudo { data, length: 1 },
    }
}

/// A received Ethernet II frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ethernet<'a> {
    pub destination: Mac,
    pub source: Mac,
    pub ethertype: u16,
    /// Everything after the header, padding included: the protocol inside
    /// knows its own length.
    pub payload: &'a [u8],
}

impl<'a> Ethernet<'a> {
    /// Reads a frame as a driver delivers it, without the check sequence.
    /// A frame shorter than `ETH_MIN_FRAME` is accepted, since a device may
    /// strip padding; one longer than `ETH_MAX_FRAME` is not. An EtherType
    /// below 0x0600 is an 802.3 length and a VLAN tag is not read: both
    /// are `Unsupported`.
    pub fn parse(frame: &'a [u8]) -> Result<Self, Error> {
        if frame.len() < ETH_HEADER {
            return Err(Error::Truncated);
        }
        if frame.len() > ETH_MAX_FRAME {
            return Err(Error::BadLength);
        }
        let ethertype = be16(frame, 12);
        if ethertype < 0x0600 || ethertype == 0x8100 || ethertype == 0x88a8 {
            return Err(Error::Unsupported);
        }
        Ok(Self {
            destination: mac_at(frame, 0),
            source: mac_at(frame, 6),
            ethertype,
            payload: &frame[ETH_HEADER..],
        })
    }
}

/// Writes an Ethernet header and `payload_len` bytes the caller already put
/// at `out[ETH_HEADER..]`, zero-padded to `ETH_MIN_FRAME`. Returns the frame
/// length.
pub fn write_ethernet(
    out: &mut [u8],
    destination: Mac,
    source: Mac,
    ethertype: u16,
    payload_len: usize,
) -> Result<usize, Error> {
    let length = ETH_HEADER + payload_len;
    if length > ETH_MAX_FRAME {
        return Err(Error::BadLength);
    }
    let framed = length.max(ETH_MIN_FRAME);
    if out.len() < framed {
        return Err(Error::NoRoom);
    }
    out[0..6].copy_from_slice(&destination.0);
    out[6..12].copy_from_slice(&source.0);
    put16(out, 12, ethertype);
    out[length..framed].fill(0);
    Ok(framed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArpOp {
    Request,
    Reply,
}

/// An Ethernet/IPv4 ARP packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arp {
    pub op: ArpOp,
    pub sender_mac: Mac,
    pub sender_ip: Ipv4Addr,
    pub target_mac: Mac,
    pub target_ip: Ipv4Addr,
}

impl Arp {
    /// Reads an ARP packet; anything after its 28 bytes is padding. Only
    /// Ethernet hardware addresses and IPv4 protocol addresses are read.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() < ARP_BYTES {
            return Err(Error::Truncated);
        }
        if be16(bytes, 0) != ARP_HW_ETHERNET
            || be16(bytes, 2) != ETHERTYPE_IPV4
            || usize::from(bytes[4]) != MAC_BYTES
            || bytes[5] != 4
        {
            return Err(Error::Unsupported);
        }
        let op = match be16(bytes, 6) {
            ARP_REQUEST => ArpOp::Request,
            ARP_REPLY => ArpOp::Reply,
            _ => return Err(Error::Unsupported),
        };
        Ok(Self {
            op,
            sender_mac: mac_at(bytes, 8),
            sender_ip: ip_at(bytes, 14),
            target_mac: mac_at(bytes, 18),
            target_ip: ip_at(bytes, 24),
        })
    }

    pub fn write(&self, out: &mut [u8]) -> Result<usize, Error> {
        if out.len() < ARP_BYTES {
            return Err(Error::NoRoom);
        }
        put16(out, 0, ARP_HW_ETHERNET);
        put16(out, 2, ETHERTYPE_IPV4);
        out[4] = MAC_BYTES as u8;
        out[5] = 4;
        put16(out, 6, match self.op {
            ArpOp::Request => ARP_REQUEST,
            ArpOp::Reply => ARP_REPLY,
        });
        out[8..14].copy_from_slice(&self.sender_mac.0);
        out[14..18].copy_from_slice(&self.sender_ip.0);
        out[18..24].copy_from_slice(&self.target_mac.0);
        out[24..28].copy_from_slice(&self.target_ip.0);
        Ok(ARP_BYTES)
    }
}

/// A received IPv4 packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ipv4<'a> {
    pub source: Ipv4Addr,
    pub destination: Ipv4Addr,
    pub protocol: u8,
    pub ttl: u8,
    pub identification: u16,
    /// The payload, cut to the total length the header gives: Ethernet
    /// padding after it is dropped.
    pub payload: &'a [u8],
}

impl<'a> Ipv4<'a> {
    /// Reads an IPv4 packet. Refuses a version other than 4, a header
    /// length under 20 bytes or past the packet, a total length shorter
    /// than the header or longer than the bytes given, a bad header
    /// checksum, and any fragment (more-fragments set or a non-zero offset).
    /// Options inside the stated header length are skipped unread.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() < IPV4_HEADER {
            return Err(Error::Truncated);
        }
        if bytes[0] >> 4 != 4 {
            return Err(Error::Unsupported);
        }
        let header = usize::from(bytes[0] & 0x0f) * 4;
        if header < IPV4_HEADER {
            return Err(Error::BadLength);
        }
        let total = usize::from(be16(bytes, 2));
        if total < header {
            return Err(Error::BadLength);
        }
        if bytes.len() < total {
            return Err(Error::Truncated);
        }
        if checksum(&[&bytes[..header]]) != 0 {
            return Err(Error::BadChecksum);
        }
        let fragment = be16(bytes, 6);
        if fragment & (IP_MF | IP_OFFSET) != 0 {
            return Err(Error::Fragment);
        }
        Ok(Self {
            source: ip_at(bytes, 12),
            destination: ip_at(bytes, 16),
            protocol: bytes[9],
            ttl: bytes[8],
            identification: be16(bytes, 4),
            payload: &bytes[header..total],
        })
    }
}

/// Writes a 20-byte IPv4 header, don't-fragment set, for `payload_len`
/// bytes the caller already put at `out[IPV4_HEADER..]`. Returns the packet
/// length.
pub fn write_ipv4(
    out: &mut [u8],
    source: Ipv4Addr,
    destination: Ipv4Addr,
    protocol: u8,
    identification: u16,
    payload_len: usize,
) -> Result<usize, Error> {
    let total = IPV4_HEADER + payload_len;
    if total > usize::from(u16::MAX) {
        return Err(Error::BadLength);
    }
    if out.len() < total {
        return Err(Error::NoRoom);
    }
    out[0] = 0x45;
    out[1] = 0;
    put16(out, 2, total as u16);
    put16(out, 4, identification);
    put16(out, 6, IP_DF);
    out[8] = DEFAULT_TTL;
    out[9] = protocol;
    put16(out, 10, 0);
    out[12..16].copy_from_slice(&source.0);
    out[16..20].copy_from_slice(&destination.0);
    let sum = checksum(&[&out[..IPV4_HEADER]]);
    put16(out, 10, sum);
    Ok(total)
}

/// A received ICMP echo request or reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Echo<'a> {
    pub reply: bool,
    pub identifier: u16,
    pub sequence: u16,
    pub data: &'a [u8],
}

impl<'a> Echo<'a> {
    /// Reads an ICMP message that must be an echo request or reply with
    /// code 0 and a correct checksum over the whole message.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() < ICMP_HEADER {
            return Err(Error::Truncated);
        }
        if checksum(&[bytes]) != 0 {
            return Err(Error::BadChecksum);
        }
        let reply = match (bytes[0], bytes[1]) {
            (ICMP_ECHO_REQUEST, 0) => false,
            (ICMP_ECHO_REPLY, 0) => true,
            _ => return Err(Error::Unsupported),
        };
        Ok(Self { reply, identifier: be16(bytes, 4), sequence: be16(bytes, 6), data: &bytes[ICMP_HEADER..] })
    }

    pub fn write(&self, out: &mut [u8]) -> Result<usize, Error> {
        let length = ICMP_HEADER + self.data.len();
        if out.len() < length {
            return Err(Error::NoRoom);
        }
        out[0] = if self.reply { ICMP_ECHO_REPLY } else { ICMP_ECHO_REQUEST };
        out[1] = 0;
        put16(out, 2, 0);
        put16(out, 4, self.identifier);
        put16(out, 6, self.sequence);
        out[ICMP_HEADER..length].copy_from_slice(self.data);
        let sum = checksum(&[&out[..length]]);
        put16(out, 2, sum);
        Ok(length)
    }
}

/// A received UDP datagram.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Udp<'a> {
    pub source_port: u16,
    pub destination_port: u16,
    pub data: &'a [u8],
}

impl<'a> Udp<'a> {
    /// Reads a UDP datagram carried in an IPv4 packet from `source` to
    /// `destination`. The length field must cover the header and fit the
    /// IP payload (bytes after it are dropped). A checksum of zero means
    /// the sender sent none; any other must match.
    pub fn parse(bytes: &'a [u8], source: impl Into<IpAddr>, destination: impl Into<IpAddr>) -> Result<Self, Error> {
        if bytes.len() < UDP_HEADER {
            return Err(Error::Truncated);
        }
        let length = usize::from(be16(bytes, 4));
        if length < UDP_HEADER {
            return Err(Error::BadLength);
        }
        if length > bytes.len() {
            return Err(Error::Truncated);
        }
        let datagram = &bytes[..length];
        let source = source.into();
        // Over IPv6 there is always a checksum (RFC 8200 section 8.1).
        if be16(bytes, 6) != 0 || !matches!(source, IpAddr::V4(_)) {
            let pseudo = pseudo_header(source, destination.into(), PROTO_UDP, length);
            if checksum(&[pseudo.bytes(), datagram]) != 0 {
                return Err(Error::BadChecksum);
            }
        }
        Ok(Self {
            source_port: be16(bytes, 0),
            destination_port: be16(bytes, 2),
            data: &datagram[UDP_HEADER..],
        })
    }
}

/// Writes a UDP header with its checksum for `data_len` bytes the caller
/// already put at `out[UDP_HEADER..]`. Returns the datagram length.
pub fn write_udp(
    out: &mut [u8],
    source: impl Into<IpAddr>,
    destination: impl Into<IpAddr>,
    source_port: u16,
    destination_port: u16,
    data_len: usize,
) -> Result<usize, Error> {
    let length = UDP_HEADER + data_len;
    if length > usize::from(u16::MAX) - IPV4_HEADER {
        return Err(Error::BadLength);
    }
    if out.len() < length {
        return Err(Error::NoRoom);
    }
    put16(out, 0, source_port);
    put16(out, 2, destination_port);
    put16(out, 4, length as u16);
    put16(out, 6, 0);
    let pseudo = pseudo_header(source.into(), destination.into(), PROTO_UDP, length);
    let sum = checksum(&[pseudo.bytes(), &out[..length]]);
    // A computed zero is sent as all ones: zero means "no checksum".
    put16(out, 6, if sum == 0 { 0xffff } else { sum });
    Ok(length)
}

/// Neighbours a host remembers.
pub const NEIGHBOURS: usize = 8;

/// IPv4-to-Ethernet bindings learned from ARP, at most `NEIGHBOURS`, the
/// least recently learned replaced first.
pub struct Neighbours {
    slots: [Option<(Ipv4Addr, Mac, u64, u64)>; NEIGHBOURS],
    clock: u64,
    now_ms: u64,
}

impl Neighbours {
    pub const fn new() -> Self {
        Self { slots: [None; NEIGHBOURS], clock: 0, now_ms: 0 }
    }

    /// Advance before processing a frame or consulting the cache. A clock
    /// regression invalidates all bindings. Lookups never renew a lifetime.
    pub fn advance(&mut self, now_ms: u64) -> bool {
        if now_ms < self.now_ms {
            self.slots.fill(None);
            return false;
        }
        self.now_ms = now_ms;
        for slot in &mut self.slots {
            if slot.is_some_and(|(_, _, _, learned)| now_ms - learned >= 60_000) {
                *slot = None;
            }
        }
        true
    }

    pub fn lookup(&self, ip: Ipv4Addr) -> Option<Mac> {
        self.slots.iter().flatten().find(|(at, _, _, _)| *at == ip).map(|&(_, mac, _, _)| mac)
    }

    /// Updates the binding for `ip` if one is held. Returns whether it was.
    fn refresh(&mut self, ip: Ipv4Addr, mac: Mac) -> bool {
        self.clock += 1;
        let clock = self.clock;
        match self.slots.iter_mut().flatten().find(|(at, _, _, _)| *at == ip) {
            Some(slot) => {
                *slot = (ip, mac, clock, self.now_ms);
                true
            }
            None => false,
        }
    }

    /// Learns a binding, replacing the oldest when every slot is taken.
    fn learn(&mut self, ip: Ipv4Addr, mac: Mac) {
        if self.refresh(ip, mac) {
            return;
        }
        let slot = match self.slots.iter().position(Option::is_none) {
            Some(free) => free,
            None => {
                let mut oldest = 0;
                for (index, slot) in self.slots.iter().enumerate() {
                    if let (Some((_, _, age, _)), Some((_, _, best, _))) = (slot, self.slots[oldest]) {
                        if *age < best {
                            oldest = index;
                        }
                    }
                }
                oldest
            }
        };
        self.slots[slot] = Some((ip, mac, self.clock, self.now_ms));
    }
}

/// What `Host::handle` did with a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handled<'a> {
    /// Not for this host, or nothing to answer.
    Ignored,
    /// A malformed frame or packet, dropped.
    Dropped(Error),
    /// A frame of this length was written to `out`, to be sent.
    Send(usize),
    /// A UDP datagram for this host.
    Datagram { from: Ipv4Addr, udp: Udp<'a> },
    /// A TCP segment for this host, as the IPv4 packet carried it: its
    /// checksum and header are for `tcp::Segment::parse` to check.
    Segment { from: Ipv4Addr, bytes: &'a [u8] },
}

/// One IPv4 address on one Ethernet interface.
pub struct Host {
    pub mac: Mac,
    pub ip: Ipv4Addr,
    pub neighbours: Neighbours,
}

impl Host {
    pub const fn new(mac: Mac, ip: Ipv4Addr) -> Self {
        Self { mac, ip, neighbours: Neighbours::new() }
    }

    /// Reads one received frame and, where this host must answer, writes
    /// the answer to `out`.
    ///
    /// ARP follows RFC 826's merge rule: a sender already known is updated
    /// from any ARP packet; a sender not known is learned only from a
    /// packet whose target is this host. A request for this host's address
    /// is answered. A sender claiming this host's own address is ignored.
    /// An ARP sender must match its Ethernet source and be nonzero.
    /// ICMP echo requests to this host's address are answered
    /// to the sender's Ethernet address. Nothing is answered whose source
    /// is a group Ethernet address or a broadcast, multicast or unspecified
    /// IPv4 address, or whose IPv4 destination is not this host.
    pub fn handle<'f>(&mut self, frame: &'f [u8], out: &mut [u8]) -> Handled<'f> {
        let ethernet = match Ethernet::parse(frame) {
            Ok(ethernet) => ethernet,
            Err(error) => return Handled::Dropped(error),
        };
        if ethernet.destination != self.mac && ethernet.destination != Mac::BROADCAST {
            return Handled::Ignored;
        }
        if ethernet.source.is_group() || ethernet.source == Mac::ZERO {
            return Handled::Ignored;
        }
        match ethernet.ethertype {
            ETHERTYPE_ARP => self.arp(ethernet, out),
            ETHERTYPE_IPV4 => self.ipv4(ethernet, out),
            _ => Handled::Ignored,
        }
    }

    fn arp(&mut self, ethernet: Ethernet<'_>, out: &mut [u8]) -> Handled<'static> {
        let arp = match Arp::parse(ethernet.payload) {
            Ok(arp) => arp,
            Err(error) => return Handled::Dropped(error),
        };
        // A sender claiming this host's own address is a conflict or a
        // spoof, never a binding to learn.
        if arp.sender_mac != ethernet.source || !unicast_source(arp.sender_ip) || arp.sender_ip == self.ip {
            return Handled::Ignored;
        }
        let known = self.neighbours.refresh(arp.sender_ip, arp.sender_mac);
        if arp.target_ip != self.ip {
            return Handled::Ignored;
        }
        if !known {
            self.neighbours.learn(arp.sender_ip, arp.sender_mac);
        }
        if arp.op != ArpOp::Request {
            return Handled::Ignored;
        }
        let reply = Arp {
            op: ArpOp::Reply,
            sender_mac: self.mac,
            sender_ip: self.ip,
            target_mac: arp.sender_mac,
            target_ip: arp.sender_ip,
        };
        if out.len() < ETH_MIN_FRAME {
            return Handled::Dropped(Error::NoRoom);
        }
        let length = match reply.write(&mut out[ETH_HEADER..]) {
            Ok(length) => length,
            Err(error) => return Handled::Dropped(error),
        };
        match write_ethernet(out, arp.sender_mac, self.mac, ETHERTYPE_ARP, length) {
            Ok(framed) => Handled::Send(framed),
            Err(error) => Handled::Dropped(error),
        }
    }

    fn ipv4<'f>(&mut self, ethernet: Ethernet<'f>, out: &mut [u8]) -> Handled<'f> {
        let ip = match Ipv4::parse(ethernet.payload) {
            Ok(ip) => ip,
            Err(error) => return Handled::Dropped(error),
        };
        if ip.destination != self.ip || !unicast_source(ip.source) {
            return Handled::Ignored;
        }
        match ip.protocol {
            PROTO_ICMP => self.echo(ethernet.source, ip, out),
            PROTO_UDP => match Udp::parse(ip.payload, ip.source, ip.destination) {
                Ok(udp) => Handled::Datagram { from: ip.source, udp },
                Err(error) => Handled::Dropped(error),
            },
            PROTO_TCP => Handled::Segment { from: ip.source, bytes: ip.payload },
            _ => Handled::Ignored,
        }
    }

    fn echo(&mut self, to: Mac, ip: Ipv4<'_>, out: &mut [u8]) -> Handled<'static> {
        let echo = match Echo::parse(ip.payload) {
            Ok(echo) => echo,
            Err(error) => return Handled::Dropped(error),
        };
        if echo.reply {
            return Handled::Ignored;
        }
        let answer = Echo { reply: true, ..echo };
        let start = ETH_HEADER + IPV4_HEADER;
        if out.len() < start {
            return Handled::Dropped(Error::NoRoom);
        }
        let icmp = match answer.write(&mut out[start..]) {
            Ok(length) => length,
            Err(error) => return Handled::Dropped(error),
        };
        let packet = match write_ipv4(&mut out[ETH_HEADER..], self.ip, ip.source, PROTO_ICMP, ip.identification, icmp) {
            Ok(length) => length,
            Err(error) => return Handled::Dropped(error),
        };
        match write_ethernet(out, to, self.mac, ETHERTYPE_IPV4, packet) {
            Ok(framed) => Handled::Send(framed),
            Err(error) => Handled::Dropped(error),
        }
    }
}

/// An address a single host may send from.
fn unicast_source(ip: Ipv4Addr) -> bool {
    ip != Ipv4Addr::UNSPECIFIED && ip != Ipv4Addr::BROADCAST && !ip.is_multicast()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: Mac = Mac([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);
    const MY_IP: Ipv4Addr = Ipv4Addr([10, 0, 2, 15]);
    const PEER: Mac = Mac([0x52, 0x55, 0x0a, 0x00, 0x02, 0x02]);
    const PEER_IP: Ipv4Addr = Ipv4Addr([10, 0, 2, 2]);

    fn hex(text: &str) -> Vec<u8> {
        let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
        digits
            .chunks(2)
            .map(|pair| u8::from_str_radix(core::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }

    /// RFC 1071 section 3's worked example: the words 0001 f203 f4f5 f6f7
    /// sum to ddf2, so the checksum is its complement, 220d.
    #[test]
    fn the_checksum_matches_the_rfc_1071_example() {
        let bytes = hex("0001 f203 f4f5 f6f7");
        assert_eq!(checksum(&[&bytes]), !0xddf2);
        assert_eq!(checksum(&[&bytes]), 0x220d);
        // Split anywhere, odd boundaries included, the sum is the same.
        for split in 0..=bytes.len() {
            assert_eq!(checksum(&[&bytes[..split], &bytes[split..]]), 0x220d, "split at {split}");
        }
        for a in 0..=bytes.len() {
            for b in a..=bytes.len() {
                assert_eq!(checksum(&[&bytes[..a], &bytes[a..b], &bytes[b..]]), 0x220d);
            }
        }
    }

    #[test]
    fn the_checksum_pads_an_odd_octet_and_folds_every_carry() {
        assert_eq!(checksum(&[]), 0xffff);
        assert_eq!(checksum(&[&[0x12]]), !0x1200);
        // ffff + 0001 = 1_0000, which folds to 0001.
        assert_eq!(checksum(&[&hex("ffff 0001")]), !0x0001);
        // Many words of ffff: the sum stays ffff and the checksum is zero.
        let ones = [0xffu8; 4096];
        assert_eq!(checksum(&[&ones]), 0);
        // A long run of 8000: 32768 * 0x8000 = 2^30, folding to 0x4000.
        let halves: Vec<u8> = core::iter::repeat([0x80u8, 0]).take(32768).flatten().collect();
        let mut sum: u64 = 32768 * 0x8000;
        while sum > 0xffff {
            sum = (sum & 0xffff) + (sum >> 16);
        }
        assert_eq!(checksum(&[&halves]), !(sum as u16));
    }

    /// A header with a known-good checksum (b861), from a captured packet
    /// 192.168.0.1 -> 192.168.0.199, UDP, total length 0x73.
    #[test]
    fn a_known_ipv4_header_checks_and_reads() {
        let mut packet = hex("4500 0073 0000 4000 4011 b861 c0a8 0001 c0a8 00c7");
        assert_eq!(checksum(&[&packet]), 0);
        packet.resize(0x73, 0);
        let ip = Ipv4::parse(&packet).unwrap();
        assert_eq!(ip.source, Ipv4Addr([192, 168, 0, 1]));
        assert_eq!(ip.destination, Ipv4Addr([192, 168, 0, 199]));
        assert_eq!(ip.protocol, PROTO_UDP);
        assert_eq!(ip.ttl, 0x40);
        assert_eq!(ip.payload.len(), 0x73 - 20);
        // Writing the same header back gives the same bytes.
        let mut out = vec![0u8; 0x73];
        let length = write_ipv4(&mut out, ip.source, ip.destination, PROTO_UDP, 0, 0x73 - 20).unwrap();
        assert_eq!(length, 0x73);
        assert_eq!(out[..20], packet[..20]);
    }

    fn ipv4_packet(protocol: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![0u8; IPV4_HEADER + payload.len()];
        out[IPV4_HEADER..].copy_from_slice(payload);
        write_ipv4(&mut out, PEER_IP, MY_IP, protocol, 0x1234, payload.len()).unwrap();
        out
    }

    fn reseal(packet: &mut [u8]) {
        let header = usize::from(packet[0] & 0x0f) * 4;
        packet[10..12].fill(0);
        let sum = checksum(&[&packet[..header]]);
        packet[10..12].copy_from_slice(&sum.to_be_bytes());
    }

    #[test]
    fn ipv4_refuses_what_it_cannot_read() {
        let good = ipv4_packet(PROTO_UDP, &[1, 2, 3, 4]);
        assert!(Ipv4::parse(&good).is_ok());
        assert_eq!(Ipv4::parse(&good[..19]), Err(Error::Truncated));
        // Total length past the bytes given.
        assert_eq!(Ipv4::parse(&good[..23]), Err(Error::Truncated));
        let edit = |f: &dyn Fn(&mut Vec<u8>), reseal_it: bool| {
            let mut packet = good.clone();
            f(&mut packet);
            if reseal_it {
                reseal(&mut packet);
            }
            Ipv4::parse(&packet).map(|_| ())
        };
        assert_eq!(edit(&|p| p[0] = 0x65, true), Err(Error::Unsupported));
        assert_eq!(edit(&|p| p[0] = 0x44, false), Err(Error::BadLength));
        assert_eq!(edit(&|p| p[0] = 0x40, false), Err(Error::BadLength));
        // A header length past the total length.
        assert_eq!(edit(&|p| { p[0] = 0x46; p[3] = 23 }, true), Err(Error::BadLength));
        assert!(edit(&|p| p[0] = 0x46, true).is_ok());
        assert_eq!(edit(&|p| p[3] = 19, true), Err(Error::BadLength));
        assert_eq!(edit(&|p| p[15] ^= 1, false), Err(Error::BadChecksum));
        assert_eq!(edit(&|p| p[11] ^= 0x80, false), Err(Error::BadChecksum));
        // More fragments, or any offset, with or without don't-fragment.
        assert_eq!(edit(&|p| p[6] = 0x20, true), Err(Error::Fragment));
        assert_eq!(edit(&|p| p[7] = 1, true), Err(Error::Fragment));
        assert_eq!(edit(&|p| p[6] = 0x50, true), Err(Error::Fragment));
        assert_eq!(edit(&|p| p[6] = 0x1f, true), Err(Error::Fragment));
        // Don't-fragment and the reserved flag alone are no fragment.
        assert!(edit(&|p| p[6] = 0x40, true).is_ok());
        assert!(edit(&|p| p[6] = 0x80, true).is_ok());
    }

    #[test]
    fn ipv4_skips_options_and_drops_padding() {
        let mut packet = vec![0u8; 24 + 3 + 9];
        packet[0] = 0x46;
        packet[2..4].copy_from_slice(&27u16.to_be_bytes());
        packet[9] = PROTO_UDP;
        packet[12..16].copy_from_slice(&PEER_IP.0);
        packet[16..20].copy_from_slice(&MY_IP.0);
        packet[20..24].copy_from_slice(&[1, 1, 1, 0]);
        packet[24..27].copy_from_slice(&[7, 8, 9]);
        packet[27..].fill(0xee);
        reseal(&mut packet);
        let ip = Ipv4::parse(&packet).unwrap();
        assert_eq!(ip.payload, &[7, 8, 9]);
    }

    #[test]
    fn ipv4_writes_refuse_room_and_length() {
        let mut out = [0u8; 30];
        assert_eq!(write_ipv4(&mut out, PEER_IP, MY_IP, 1, 0, 11), Err(Error::NoRoom));
        assert_eq!(write_ipv4(&mut out, PEER_IP, MY_IP, 1, 0, 10), Ok(30));
        let mut big = vec![0u8; 70_000];
        assert_eq!(write_ipv4(&mut big, PEER_IP, MY_IP, 1, 0, 65_515), Ok(65_535));
        assert_eq!(write_ipv4(&mut big, PEER_IP, MY_IP, 1, 0, 65_516), Err(Error::BadLength));
        let ip = Ipv4::parse(&big[..65_535]).unwrap();
        assert_eq!(ip.payload.len(), 65_515);
        assert_eq!(be16(&big, 6), IP_DF);
        assert_eq!(big[8], DEFAULT_TTL);
    }

    fn udp_datagram(data: &[u8]) -> Vec<u8> {
        let mut out = vec![0u8; UDP_HEADER + data.len()];
        out[UDP_HEADER..].copy_from_slice(data);
        write_udp(&mut out, PEER_IP, MY_IP, 40000, 7, data.len()).unwrap();
        out
    }

    #[test]
    fn ipv6_addresses_are_read_and_written_the_one_way() {
        for (text, written) in [
            ("::", "::"), ("::1", "::1"), ("2001:DB8:0:0:0:0:0:1", "2001:db8::1"), ("fe80::", "fe80::"), ("1:2:3:4:5:6:7:8", "1:2:3:4:5:6:7:8"),
            ("1:0:0:2:0:0:0:3", "1:0:0:2::3"), ("1:0:2:3:4:5:6:7", "1:0:2:3:4:5:6:7"), ("1::2:0:0:3:4", "1::2:0:0:3:4"), ("0:0:1::", "0:0:1::"),
            ("1:2:3:4:5:6:7::", "1:2:3:4:5:6:7:0"), ("::ffff:a00:202", "::ffff:10.0.2.2"),
        ] {
            let ip = Ipv6Addr::parse(text).unwrap_or_else(|| panic!("{text}"));
            assert_eq!(ip.to_string(), written);
            assert_eq!(Ipv6Addr::parse(written), Some(ip));
        }
        for text in ["", ":", ":::", "1", "1:2:3:4:5:6:7", "1:2:3:4:5:6:7:8:9", "1::2::3", "1:2:3:4:5:6:7::8", "12345::", "g::", ":1::", "::1:",
            "1.2.3.4", "fe80::1%2", "+1::", "[::1]"] {
            assert_eq!(Ipv6Addr::parse(text), None, "{text}");
        }
        let ip = |text| Ipv6Addr::parse(text).unwrap();
        assert!(ip("febf::1").is_link_local() && !ip("fec0::1").is_link_local());
        for text in ["::", "::1", "ff02::1", "::ffff:102:304"] { assert!(!ip(text).is_unicast(), "{text}"); }
        assert!(ip("2001:db8::1").is_unicast() && ip("fe80::1").is_unicast());
        assert_eq!(ip("::"), Ipv6Addr::UNSPECIFIED);
    }

    #[test]
    fn udp_checks_its_pseudo_header_and_length() {
        let datagram = udp_datagram(b"hello");
        let udp = Udp::parse(&datagram, PEER_IP, MY_IP).unwrap();
        assert_eq!((udp.source_port, udp.destination_port, udp.data), (40000, 7, &b"hello"[..]));
        // The same bytes from another address, or to one, fail the sum.
        assert_eq!(Udp::parse(&datagram, MY_IP, MY_IP), Err(Error::BadChecksum));
        assert_eq!(Udp::parse(&datagram, PEER_IP, PEER_IP), Err(Error::BadChecksum));
        let mut flipped = datagram.clone();
        flipped[9] ^= 1;
        assert_eq!(Udp::parse(&flipped, PEER_IP, MY_IP), Err(Error::BadChecksum));
        // No checksum: anything goes.
        let mut none = flipped.clone();
        none[6..8].fill(0);
        assert_eq!(Udp::parse(&none, PEER_IP, MY_IP).unwrap().data, b"hdllo");
        // Lengths.
        assert_eq!(Udp::parse(&datagram[..7], PEER_IP, MY_IP), Err(Error::Truncated));
        let mut short = none.clone();
        short[4..6].copy_from_slice(&7u16.to_be_bytes());
        assert_eq!(Udp::parse(&short, PEER_IP, MY_IP), Err(Error::BadLength));
        short[4..6].copy_from_slice(&14u16.to_be_bytes());
        assert_eq!(Udp::parse(&short, PEER_IP, MY_IP), Err(Error::Truncated));
        short[4..6].copy_from_slice(&10u16.to_be_bytes());
        assert_eq!(Udp::parse(&short, PEER_IP, MY_IP).unwrap().data, b"hd");
        // Trailing bytes past the length are not data and not summed.
        let mut long = datagram.clone();
        long.extend_from_slice(&[9, 9, 9]);
        assert_eq!(Udp::parse(&long, PEER_IP, MY_IP).unwrap().data, b"hello");
    }

    /// Worked by hand from the words: pseudo-header 0a00 0202 0a00 020f
    /// 0011 000a, header 9c40 0007 000a 0000, data 6869. They sum to
    /// 1_1ce6, which folds to 1ce7; the checksum is its complement, e318.
    #[test]
    fn a_udp_checksum_matches_one_worked_by_hand() {
        let mut out = [0u8; 10];
        out[8..].copy_from_slice(b"hi");
        assert_eq!(write_udp(&mut out, PEER_IP, MY_IP, 40000, 7, 2), Ok(10));
        assert_eq!(out, [0x9c, 0x40, 0x00, 0x07, 0x00, 0x0a, 0xe3, 0x18, b'h', b'i']);
    }

    #[test]
    fn a_udp_checksum_that_sums_to_zero_is_sent_as_ones() {
        // Find data whose checksum comes out zero, then check it is sent
        // as ffff and still reads back.
        let mut found = 0;
        for word in 0..=u16::MAX {
            let data = word.to_be_bytes();
            let mut out = [0u8; 10];
            out[8..].copy_from_slice(&data);
            write_udp(&mut out, PEER_IP, MY_IP, 1, 2, 2).unwrap();
            let pseudo = pseudo_header(PEER_IP.into(), MY_IP.into(), PROTO_UDP, 10);
            let mut zeroed = out;
            zeroed[6..8].fill(0);
            if checksum(&[pseudo.bytes(), &zeroed]) == 0 {
                assert_eq!(be16(&out, 6), 0xffff);
                assert!(Udp::parse(&out, PEER_IP, MY_IP).is_ok());
                found += 1;
            } else {
                assert_ne!(be16(&out, 6), 0xffff);
            }
        }
        assert_eq!(found, 1);
    }

    #[test]
    fn udp_writes_refuse_room_and_length() {
        let mut out = [0u8; 12];
        assert_eq!(write_udp(&mut out, PEER_IP, MY_IP, 1, 2, 5), Err(Error::NoRoom));
        assert_eq!(write_udp(&mut out, PEER_IP, MY_IP, 1, 2, 4), Ok(12));
        let mut big = vec![0u8; 70_000];
        assert_eq!(write_udp(&mut big, PEER_IP, MY_IP, 1, 2, 65_507), Ok(65_515));
        assert_eq!(write_udp(&mut big, PEER_IP, MY_IP, 1, 2, 65_508), Err(Error::BadLength));
    }

    #[test]
    fn echo_round_trips_and_refuses_other_messages() {
        let request = Echo { reply: false, identifier: 0xbeef, sequence: 3, data: b"ping!" };
        let mut bytes = [0u8; 13];
        assert_eq!(request.write(&mut bytes[..12]), Err(Error::NoRoom));
        assert_eq!(request.write(&mut bytes), Ok(13));
        assert_eq!(bytes[0], ICMP_ECHO_REQUEST);
        assert_eq!(Echo::parse(&bytes), Ok(request));
        let mut flipped = bytes;
        flipped[12] ^= 1;
        assert_eq!(Echo::parse(&flipped), Err(Error::BadChecksum));
        assert_eq!(Echo::parse(&bytes[..7]), Err(Error::Truncated));
        let retyped = |kind: u8, code: u8| {
            let mut message = bytes;
            message[0] = kind;
            message[1] = code;
            message[2..4].fill(0);
            let sum = checksum(&[&message]);
            message[2..4].copy_from_slice(&sum.to_be_bytes());
            Echo::parse(&message).map(|e| e.reply)
        };
        assert_eq!(retyped(ICMP_ECHO_REPLY, 0), Ok(true));
        assert_eq!(retyped(ICMP_ECHO_REQUEST, 0), Ok(false));
        assert_eq!(retyped(ICMP_ECHO_REQUEST, 1), Err(Error::Unsupported));
        assert_eq!(retyped(3, 3), Err(Error::Unsupported));
        assert_eq!(retyped(13, 0), Err(Error::Unsupported));
    }

    #[test]
    fn ethernet_reads_ii_frames_only() {
        let mut frame = vec![0u8; 60];
        frame[0..6].copy_from_slice(&ME.0);
        frame[6..12].copy_from_slice(&PEER.0);
        frame[12..14].copy_from_slice(&ETHERTYPE_ARP.to_be_bytes());
        let ethernet = Ethernet::parse(&frame).unwrap();
        assert_eq!((ethernet.destination, ethernet.source, ethernet.ethertype), (ME, PEER, ETHERTYPE_ARP));
        assert_eq!(ethernet.payload.len(), 46);
        assert_eq!(Ethernet::parse(&frame[..13]), Err(Error::Truncated));
        assert!(Ethernet::parse(&frame[..14]).is_ok());
        frame.resize(ETH_MAX_FRAME, 0);
        assert!(Ethernet::parse(&frame).is_ok());
        frame.push(0);
        assert_eq!(Ethernet::parse(&frame), Err(Error::BadLength));
        frame.pop();
        for ethertype in [0x0000u16, 0x05dc, 0x05ff, 0x8100, 0x88a8] {
            frame[12..14].copy_from_slice(&ethertype.to_be_bytes());
            assert_eq!(Ethernet::parse(&frame), Err(Error::Unsupported), "{ethertype:#x}");
        }
        frame[12..14].copy_from_slice(&0x0600u16.to_be_bytes());
        assert!(Ethernet::parse(&frame).is_ok());
    }

    #[test]
    fn ethernet_writes_pad_to_the_minimum() {
        let mut out = [0xaau8; 70];
        assert_eq!(write_ethernet(&mut out, PEER, ME, ETHERTYPE_ARP, 28), Ok(60));
        assert!(out[42..60].iter().all(|&b| b == 0));
        assert_eq!(out[60], 0xaa);
        assert_eq!(write_ethernet(&mut out[..59], PEER, ME, ETHERTYPE_ARP, 28), Err(Error::NoRoom));
        assert_eq!(write_ethernet(&mut out, PEER, ME, ETHERTYPE_ARP, 56), Ok(70));
        let mut big = [0u8; 1600];
        assert_eq!(write_ethernet(&mut big, PEER, ME, ETHERTYPE_IPV4, 1500), Ok(1514));
        assert_eq!(write_ethernet(&mut big, PEER, ME, ETHERTYPE_IPV4, 1501), Err(Error::BadLength));
    }

    #[test]
    fn arp_reads_ethernet_ipv4_only() {
        let request = Arp { op: ArpOp::Request, sender_mac: PEER, sender_ip: PEER_IP, target_mac: Mac::ZERO, target_ip: MY_IP };
        let mut bytes = [0u8; 28];
        assert_eq!(request.write(&mut bytes[..27]), Err(Error::NoRoom));
        assert_eq!(request.write(&mut bytes), Ok(28));
        assert_eq!(bytes, hex("0001 0800 0604 0001 5255 0a00 0202 0a00 0202 0000 0000 0000 0a00 020f")[..]);
        assert_eq!(Arp::parse(&bytes), Ok(request));
        assert_eq!(Arp::parse(&bytes[..27]), Err(Error::Truncated));
        for (at, value) in [(1, 6u8), (3, 0xdd), (4, 8), (5, 16), (7, 3), (7, 0), (6, 1)] {
            let mut edited = bytes;
            edited[at] = value;
            assert_eq!(Arp::parse(&edited), Err(Error::Unsupported), "byte {at} = {value}");
        }
        let mut reply = bytes;
        reply[7] = 2;
        assert_eq!(Arp::parse(&reply).map(|a| a.op), Ok(ArpOp::Reply));
    }

    fn frame(destination: Mac, source: Mac, ethertype: u16, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![0u8; (ETH_HEADER + payload.len()).max(ETH_MIN_FRAME)];
        out[ETH_HEADER..ETH_HEADER + payload.len()].copy_from_slice(payload);
        let length = write_ethernet(&mut out, destination, source, ethertype, payload.len()).unwrap();
        out.truncate(length);
        out
    }

    fn arp_frame(op: ArpOp, from: (Mac, Ipv4Addr), target: Ipv4Addr, destination: Mac) -> Vec<u8> {
        let arp = Arp { op, sender_mac: from.0, sender_ip: from.1, target_mac: Mac::ZERO, target_ip: target };
        let mut bytes = [0u8; ARP_BYTES];
        arp.write(&mut bytes).unwrap();
        frame(destination, from.0, ETHERTYPE_ARP, &bytes)
    }

    #[test]
    fn a_host_answers_arp_for_its_own_address_only() {
        let mut host = Host::new(ME, MY_IP);
        let mut out = [0u8; 1514];
        let request = arp_frame(ArpOp::Request, (PEER, PEER_IP), MY_IP, Mac::BROADCAST);
        assert_eq!(host.handle(&request, &mut out), Handled::Send(60));
        let answer = Ethernet::parse(&out[..60]).unwrap();
        assert_eq!((answer.destination, answer.source, answer.ethertype), (PEER, ME, ETHERTYPE_ARP));
        assert_eq!(
            Arp::parse(answer.payload),
            Ok(Arp { op: ArpOp::Reply, sender_mac: ME, sender_ip: MY_IP, target_mac: PEER, target_ip: PEER_IP })
        );
        assert_eq!(host.neighbours.lookup(PEER_IP), Some(PEER));

        // For someone else: no answer, and a stranger is not learned.
        let mut host = Host::new(ME, MY_IP);
        let other = arp_frame(ArpOp::Request, (PEER, PEER_IP), Ipv4Addr([10, 0, 2, 3]), Mac::BROADCAST);
        assert_eq!(host.handle(&other, &mut out), Handled::Ignored);
        assert_eq!(host.neighbours.lookup(PEER_IP), None);

        // A reply to this host teaches the binding and answers nothing.
        let reply = arp_frame(ArpOp::Reply, (PEER, PEER_IP), MY_IP, ME);
        assert_eq!(host.handle(&reply, &mut out), Handled::Ignored);
        assert_eq!(host.neighbours.lookup(PEER_IP), Some(PEER));

        // A known sender is updated even by a packet for someone else.
        let moved = Mac([0x52, 0x55, 0, 0, 0, 9]);
        let elsewhere = arp_frame(ArpOp::Request, (moved, PEER_IP), Ipv4Addr([10, 0, 2, 3]), Mac::BROADCAST);
        assert_eq!(host.handle(&elsewhere, &mut out), Handled::Ignored);
        assert_eq!(host.neighbours.lookup(PEER_IP), Some(moved));
    }

    #[test]
    fn a_host_ignores_group_and_foreign_senders() {
        let mut host = Host::new(ME, MY_IP);
        let mut out = [0u8; 1514];
        let group = Mac([0x01, 0, 0x5e, 0, 0, 1]);
        // A group Ethernet source.
        let mut request = arp_frame(ArpOp::Request, (PEER, PEER_IP), MY_IP, Mac::BROADCAST);
        request[6..12].copy_from_slice(&group.0);
        assert_eq!(host.handle(&request, &mut out), Handled::Ignored);
        // A group sender inside the ARP packet.
        let request = arp_frame(ArpOp::Request, (group, PEER_IP), MY_IP, Mac::BROADCAST);
        let mut request = request;
        request[6..12].copy_from_slice(&PEER.0);
        assert_eq!(host.handle(&request, &mut out), Handled::Ignored);
        // Senders that are no single host.
        for ip in [Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST, Ipv4Addr([224, 0, 0, 1]), Ipv4Addr([239, 1, 2, 3])] {
            let request = arp_frame(ArpOp::Request, (PEER, ip), MY_IP, Mac::BROADCAST);
            assert_eq!(host.handle(&request, &mut out), Handled::Ignored, "{ip:?}");
        }
        // A sender claiming this host's address: not answered, not learned,
        // and an existing binding for it is not touched either.
        let claim = arp_frame(ArpOp::Request, (PEER, MY_IP), MY_IP, Mac::BROADCAST);
        assert_eq!(host.handle(&claim, &mut out), Handled::Ignored);
        let claim = arp_frame(ArpOp::Reply, (PEER, MY_IP), MY_IP, ME);
        assert_eq!(host.handle(&claim, &mut out), Handled::Ignored);
        assert_eq!(host.neighbours.lookup(MY_IP), None);
        // A frame for a multicast Ethernet address.
        let request = arp_frame(ArpOp::Request, (PEER, PEER_IP), MY_IP, Mac([0x01, 0, 0x5e, 0, 0, 1]));
        assert_eq!(host.handle(&request, &mut out), Handled::Ignored);
        // A frame for another Ethernet address.
        let request = arp_frame(ArpOp::Request, (PEER, PEER_IP), MY_IP, Mac([0x52, 0x54, 0, 0, 0, 1]));
        assert_eq!(host.handle(&request, &mut out), Handled::Ignored);
        assert_eq!(host.neighbours.lookup(PEER_IP), None);
        // Bounds of the multicast range: 223.x and 240.x are not multicast.
        assert!(!Ipv4Addr([223, 255, 255, 255]).is_multicast());
        assert!(!Ipv4Addr([240, 0, 0, 0]).is_multicast());
        assert!(Ipv4Addr([224, 0, 0, 0]).is_multicast());
        assert!(Ipv4Addr([239, 255, 255, 255]).is_multicast());
    }

    #[test]
    fn arp_sender_mismatch_cannot_create_or_refresh_a_binding() {
        let mut host = Host::new(ME, MY_IP);
        let mut out = [0xa5; ETH_MAX_FRAME];
        let moved = Mac([0x52, 0x55, 0, 0, 0, 9]);
        for op in [ArpOp::Request, ArpOp::Reply] {
            let mut mismatch = arp_frame(op, (PEER, PEER_IP), MY_IP, ME);
            mismatch[6..12].copy_from_slice(&moved.0);
            assert_eq!(host.handle(&mismatch, &mut out), Handled::Ignored);
            assert_eq!(host.neighbours.lookup(PEER_IP), None);
            assert!(out.iter().all(|&byte| byte == 0xa5));
        }
        let valid = arp_frame(ArpOp::Reply, (PEER, PEER_IP), MY_IP, ME);
        assert_eq!(host.handle(&valid, &mut out), Handled::Ignored);
        assert_eq!(host.neighbours.lookup(PEER_IP), Some(PEER));

        // Known neighbours must not be refreshed by inconsistent senders,
        // including packets aimed at someone else under the ARP merge rule.
        for target in [MY_IP, Ipv4Addr([10, 0, 2, 3])] {
            for op in [ArpOp::Request, ArpOp::Reply] {
                let mut mismatch = arp_frame(op, (moved, PEER_IP), target, Mac::BROADCAST);
                mismatch[6..12].copy_from_slice(&PEER.0);
                assert_eq!(host.handle(&mismatch, &mut out), Handled::Ignored);
                assert_eq!(host.neighbours.lookup(PEER_IP), Some(PEER));
                assert!(out.iter().all(|&byte| byte == 0xa5));
            }
        }
        // A consistent address change remains allowed by the merge rule.
        let valid_move = arp_frame(ArpOp::Reply, (moved, PEER_IP), MY_IP, ME);
        assert_eq!(host.handle(&valid_move, &mut out), Handled::Ignored);
        assert_eq!(host.neighbours.lookup(PEER_IP), Some(moved));
    }

    #[test]
    fn zero_ethernet_source_is_not_learned_or_answered() {
        let mut host = Host::new(ME, MY_IP);
        let mut out = [0xa5; ETH_MAX_FRAME];
        for op in [ArpOp::Request, ArpOp::Reply] {
            let request = arp_frame(op, (Mac::ZERO, PEER_IP), MY_IP, Mac::BROADCAST);
            assert_eq!(host.handle(&request, &mut out), Handled::Ignored);
            assert_eq!(host.neighbours.lookup(PEER_IP), None);
        }
        let mut echo = ping(MY_IP, PEER_IP, b"zero source");
        echo[6..12].fill(0);
        assert_eq!(host.handle(&echo, &mut out), Handled::Ignored);
        assert!(out.iter().all(|&byte| byte == 0xa5));
    }

    fn ping(destination_ip: Ipv4Addr, source_ip: Ipv4Addr, data: &[u8]) -> Vec<u8> {
        let echo = Echo { reply: false, identifier: 0x0102, sequence: 0x0304, data };
        let mut icmp = vec![0u8; ICMP_HEADER + data.len()];
        echo.write(&mut icmp).unwrap();
        let mut packet = vec![0u8; IPV4_HEADER + icmp.len()];
        packet[IPV4_HEADER..].copy_from_slice(&icmp);
        write_ipv4(&mut packet, source_ip, destination_ip, PROTO_ICMP, 0x0abc, icmp.len()).unwrap();
        frame(ME, PEER, ETHERTYPE_IPV4, &packet)
    }

    #[test]
    fn a_host_answers_a_ping_with_the_same_data() {
        let mut host = Host::new(ME, MY_IP);
        let mut out = [0u8; 1514];
        let data: Vec<u8> = (0..56u8).collect();
        let request = ping(MY_IP, PEER_IP, &data);
        let Handled::Send(length) = host.handle(&request, &mut out) else { panic!("no answer") };
        assert_eq!(length, ETH_HEADER + IPV4_HEADER + ICMP_HEADER + 56);
        let answer = Ethernet::parse(&out[..length]).unwrap();
        assert_eq!((answer.destination, answer.source, answer.ethertype), (PEER, ME, ETHERTYPE_IPV4));
        let ip = Ipv4::parse(answer.payload).unwrap();
        assert_eq!((ip.source, ip.destination, ip.protocol, ip.identification), (MY_IP, PEER_IP, PROTO_ICMP, 0x0abc));
        let echo = Echo::parse(ip.payload).unwrap();
        assert_eq!(echo, Echo { reply: true, identifier: 0x0102, sequence: 0x0304, data: &data });

        // A short ping is padded to a minimum frame and still reads back.
        let Handled::Send(length) = host.handle(&ping(MY_IP, PEER_IP, b"x"), &mut out) else { panic!() };
        assert_eq!(length, ETH_MIN_FRAME);
        let ip = Ipv4::parse(Ethernet::parse(&out[..length]).unwrap().payload).unwrap();
        assert_eq!(Echo::parse(ip.payload).unwrap().data, b"x");

        // Too little room to answer is a drop, never a short frame.
        assert_eq!(host.handle(&request, &mut out[..length + 10]), Handled::Dropped(Error::NoRoom));
        assert_eq!(host.handle(&request, &mut out[..20]), Handled::Dropped(Error::NoRoom));
        let short = ping(MY_IP, PEER_IP, b"");
        assert_eq!(host.handle(&short, &mut out[..59]), Handled::Dropped(Error::NoRoom));
    }

    #[test]
    fn a_host_answers_no_ping_it_should_not() {
        let mut host = Host::new(ME, MY_IP);
        let mut out = [0u8; 1514];
        for (to, from) in [
            (Ipv4Addr::BROADCAST, PEER_IP),
            (Ipv4Addr([10, 0, 2, 255]), PEER_IP),
            (Ipv4Addr([224, 0, 0, 1]), PEER_IP),
            (Ipv4Addr([10, 0, 2, 16]), PEER_IP),
            (MY_IP, Ipv4Addr::BROADCAST),
            (MY_IP, Ipv4Addr::UNSPECIFIED),
            (MY_IP, Ipv4Addr([230, 1, 1, 1])),
        ] {
            assert_eq!(host.handle(&ping(to, from, b"abc"), &mut out), Handled::Ignored, "{to:?} from {from:?}");
        }
        // An echo reply is not answered.
        let reply = Echo { reply: true, identifier: 1, sequence: 1, data: b"" };
        let mut icmp = [0u8; 8];
        reply.write(&mut icmp).unwrap();
        let mut packet = vec![0u8; 28];
        packet[20..].copy_from_slice(&icmp);
        write_ipv4(&mut packet, PEER_IP, MY_IP, PROTO_ICMP, 1, 8).unwrap();
        assert_eq!(host.handle(&frame(ME, PEER, ETHERTYPE_IPV4, &packet), &mut out), Handled::Ignored);
        // A damaged ping is dropped with its reason.
        let mut damaged = ping(MY_IP, PEER_IP, b"abc");
        let last = ETH_HEADER + IPV4_HEADER + ICMP_HEADER + 2;
        damaged[last] ^= 0xff;
        assert_eq!(host.handle(&damaged, &mut out), Handled::Dropped(Error::BadChecksum));
        let mut damaged = ping(MY_IP, PEER_IP, b"abc");
        damaged[ETH_HEADER + 8] ^= 1;
        assert_eq!(host.handle(&damaged, &mut out), Handled::Dropped(Error::BadChecksum));
        // Other protocols and EtherTypes are ignored.
        let packet = ipv4_packet(47, &[0; 20]);
        assert_eq!(host.handle(&frame(ME, PEER, ETHERTYPE_IPV4, &packet), &mut out), Handled::Ignored);
        assert_eq!(host.handle(&frame(ME, PEER, 0x86dd, &[0; 40]), &mut out), Handled::Ignored);
        assert_eq!(host.handle(&[0u8; 10], &mut out), Handled::Dropped(Error::Truncated));
        let mut bad_arp = arp_frame(ArpOp::Request, (PEER, PEER_IP), MY_IP, Mac::BROADCAST);
        bad_arp[ETH_HEADER + 5] = 16;
        assert_eq!(host.handle(&bad_arp, &mut out), Handled::Dropped(Error::Unsupported));
    }

    #[test]
    fn a_host_hands_udp_for_it_to_the_caller() {
        let mut host = Host::new(ME, MY_IP);
        let mut out = [0u8; 1514];
        let datagram = udp_datagram(b"wolf");
        let packet = ipv4_packet(PROTO_UDP, &datagram);
        let received = frame(ME, PEER, ETHERTYPE_IPV4, &packet);
        assert_eq!(
            host.handle(&received, &mut out),
            Handled::Datagram { from: PEER_IP, udp: Udp { source_port: 40000, destination_port: 7, data: b"wolf" } }
        );
        let mut damaged = received.clone();
        damaged[ETH_HEADER + IPV4_HEADER + UDP_HEADER] ^= 1;
        assert_eq!(host.handle(&damaged, &mut out), Handled::Dropped(Error::BadChecksum));
        let mut fragment = packet.clone();
        fragment[6] = 0x20;
        reseal(&mut fragment);
        assert_eq!(host.handle(&frame(ME, PEER, ETHERTYPE_IPV4, &fragment), &mut out), Handled::Dropped(Error::Fragment));
    }

    #[test]
    fn a_host_hands_tcp_for_it_to_the_caller_unread() {
        let mut host = Host::new(ME, MY_IP);
        let mut out = [0u8; 1514];
        let segment = [7u8; 24];
        let packet = ipv4_packet(PROTO_TCP, &segment);
        assert_eq!(
            host.handle(&frame(ME, PEER, ETHERTYPE_IPV4, &packet), &mut out),
            Handled::Segment { from: PEER_IP, bytes: &segment }
        );
        // Not to this host's address: ignored as any other packet is.
        let mut elsewhere = packet.clone();
        elsewhere[19] ^= 1;
        reseal(&mut elsewhere);
        assert_eq!(host.handle(&frame(ME, PEER, ETHERTYPE_IPV4, &elsewhere), &mut out), Handled::Ignored);
    }

    #[test]
    fn arp_refresh_resets_age_but_lookup_does_not() {
        let mut table = Neighbours::new();
        assert!(table.advance(10));
        table.learn(PEER_IP, PEER);
        assert!(table.advance(60_009));
        assert_eq!(table.lookup(PEER_IP), Some(PEER));
        assert!(table.advance(60_010));
        assert_eq!(table.lookup(PEER_IP), None);
        table.learn(PEER_IP, PEER);
        assert!(table.advance(60_011));
        assert!(table.refresh(PEER_IP, PEER));
        assert!(table.advance(120_010));
        assert_eq!(table.lookup(PEER_IP), Some(PEER));
        assert!(table.advance(120_011));
        assert_eq!(table.lookup(PEER_IP), None);
    }

    #[test]
    fn arp_clock_regression_flushes_bindings_near_wrap() {
        let mut table = Neighbours::new();
        assert!(table.advance(u64::MAX - 1));
        table.learn(PEER_IP, PEER);
        assert!(table.advance(u64::MAX));
        assert_eq!(table.lookup(PEER_IP), Some(PEER));
        assert!(!table.advance(0));
        assert_eq!(table.lookup(PEER_IP), None);
    }

    #[test]
    fn neighbours_keep_the_most_recent_bindings() {
        let mut table = Neighbours::new();
        let ip = |n: u8| Ipv4Addr([10, 0, 0, n]);
        let mac = |n: u8| Mac([2, 0, 0, 0, 0, n]);
        for n in 0..NEIGHBOURS as u8 {
            table.learn(ip(n), mac(n));
            // Each new address takes a free slot, leaving the others.
            for m in 0..=n {
                assert_eq!(table.lookup(ip(m)), Some(mac(m)));
            }
        }
        // Refresh the oldest, so the second oldest goes first.
        assert!(table.refresh(ip(0), mac(100)));
        assert!(!table.refresh(ip(200), mac(200)));
        assert_eq!(table.lookup(ip(200)), None);
        table.learn(ip(50), mac(50));
        assert_eq!(table.lookup(ip(1)), None);
        assert_eq!(table.lookup(ip(0)), Some(mac(100)));
        assert_eq!(table.lookup(ip(50)), Some(mac(50)));
        for n in 2..NEIGHBOURS as u8 {
            assert_eq!(table.lookup(ip(n)), Some(mac(n)));
        }
        // Learning a known address updates it in place.
        table.learn(ip(3), mac(33));
        assert_eq!(table.lookup(ip(3)), Some(mac(33)));
        assert_eq!(table.slots.iter().flatten().filter(|(at, _, _, _)| *at == ip(3)).count(), 1);
        // Then 2 is the oldest.
        table.learn(ip(51), mac(51));
        assert_eq!(table.lookup(ip(2)), None);
        assert_eq!(table.lookup(ip(3)), Some(mac(33)));
    }
}
