//! TCP: segments, and one connection (ADR-0386, ADR-0463).
//!
//! Like `net`, this module reads and writes caller-owned buffers, touches
//! no hardware and allocates nothing: a driver hands `Connection::input` a
//! segment from a received IP packet and sends whatever segment
//! `Connection::output` writes. The header layout, the flags, the MSS
//! option and the state machine follow RFC 9293 (sections 3.1, 3.2, 3.3.2
//! and 3.10).
//!
//! A connection is opened from here with `reopen` or answers a SYN with
//! `answer`. It keeps every byte it sends until the peer acknowledges it. The
//! timeout is measured (RFC 6298) and doubles each time it passes, until the
//! connection gives up; a peer whose window stays closed is asked about it for
//! as long as it answers. How much is on its way follows RFC 5681: it starts
//! at ten segments (RFC 6928), grows while everything arrives, and halves when
//! something is lost. Three repeated ACKs send the lost segment again at once,
//! and an ACK that uncovers another loss the next one (RFC 6582).
//!
//! What arrives out of order is kept, up to `PIECES` pieces, and the ACK names
//! the first missing byte. A reset is accepted only at the next expected
//! sequence number (RFC 5961 section 3); a SYN on an open connection is
//! answered with an ACK and dropped.
//!
//! Not here: simultaneous open, urgent data, selective acknowledgement,
//! timestamps, and window scaling, which a window of 64 KiB does without.

#[cfg(test)]
#[path = "net.rs"]
mod net;

use crate::net::{IpAddr, PROTO_TCP, checksum, pseudo_header};

/// The header without options.
pub const HEADER: usize = 20;
/// The header with the MSS option, as SYN carries it.
pub const SYN_HEADER: usize = HEADER + 4;

pub const FIN: u8 = 0x01;
pub const SYN: u8 = 0x02;
pub const RST: u8 = 0x04;
pub const PSH: u8 = 0x08;
pub const ACK: u8 = 0x10;

/// Option kinds (RFC 9293 section 3.2).
const OPTION_END: u8 = 0;
const OPTION_NOP: u8 = 1;
const OPTION_MSS: u8 = 2;
/// The MSS a peer is taken to have when its SYN names none (RFC 9293
/// section 3.7.1).
pub const DEFAULT_MSS: u16 = 536;
/// The longest segment this host takes: an Ethernet frame less the IPv4 and
/// TCP headers.
pub const LOCAL_MSS: u16 = 1460;
/// The same with an IPv6 header, which is 20 bytes longer.
#[cfg(any(test, net_stack))]
pub const LOCAL_MSS_V6: u16 = 1440;

fn local_mss(to: IpAddr) -> u16 {
    match to {
        IpAddr::V4(_) => LOCAL_MSS,
        #[cfg(any(test, net_stack))]
        IpAddr::V6(_) => LOCAL_MSS_V6,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Shorter than its header, or a header length out of range.
    Truncated,
    BadChecksum,
    /// An option that runs past the header or has a wrong length.
    BadOption,
    /// Not the ports of this connection.
    NotOurs,
    /// No room in the caller's buffer.
    NoRoom,
}

/// A received segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment<'a> {
    pub source_port: u16,
    pub destination_port: u16,
    pub seq: u32,
    pub ack: u32,
    pub flags: u8,
    pub window: u16,
    pub mss: Option<u16>,
    pub payload: &'a [u8],
}

fn be16(bytes: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([bytes[at], bytes[at + 1]])
}

fn be32(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

impl<'a> Segment<'a> {
    /// Reads a TCP segment that must have a header length within the
    /// segment, well-formed options and a correct checksum.
    pub fn parse(bytes: &'a [u8], source: impl Into<IpAddr>, destination: impl Into<IpAddr>) -> Result<Self, Error> {
        if bytes.len() < HEADER || bytes.len() > usize::from(u16::MAX) {
            return Err(Error::Truncated);
        }
        let header = usize::from(bytes[12] >> 4) * 4;
        if header < HEADER || header > bytes.len() {
            return Err(Error::Truncated);
        }
        if checksum(&[pseudo_header(source.into(), destination.into(), PROTO_TCP, bytes.len()).bytes(), bytes]) != 0 {
            return Err(Error::BadChecksum);
        }
        let mut mss = None;
        let mut at = HEADER;
        while at < header {
            match bytes[at] {
                OPTION_END => break,
                OPTION_NOP => at += 1,
                kind => {
                    let length = usize::from(*bytes.get(at + 1).ok_or(Error::BadOption)?);
                    if length < 2 || at + length > header {
                        return Err(Error::BadOption);
                    }
                    if kind == OPTION_MSS {
                        if length != 4 || mss.is_some() {
                            return Err(Error::BadOption);
                        }
                        mss = Some(be16(bytes, at + 2));
                    }
                    at += length;
                }
            }
        }
        Ok(Self {
            source_port: be16(bytes, 0),
            destination_port: be16(bytes, 2),
            seq: be32(bytes, 4),
            ack: be32(bytes, 8),
            flags: bytes[13] & 0x3f,
            window: be16(bytes, 14),
            mss,
            payload: &bytes[header..],
        })
    }
}

/// What `write_segment` puts in a header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub source_port: u16,
    pub destination_port: u16,
    pub seq: u32,
    pub ack: u32,
    pub flags: u8,
    pub window: u16,
    /// Sent with SYN only.
    pub mss: Option<u16>,
}

/// Writes `header` and `payload` to `out` with its checksum; the segment's
/// length.
pub fn write_segment(out: &mut [u8], header: &Header, payload: &[u8], source: impl Into<IpAddr>, destination: impl Into<IpAddr>)
    -> Result<usize, Error>
{
    let header_bytes = if header.mss.is_some() { SYN_HEADER } else { HEADER };
    let length = header_bytes + payload.len();
    if out.len() < length || length > usize::from(u16::MAX) {
        return Err(Error::NoRoom);
    }
    out[0..2].copy_from_slice(&header.source_port.to_be_bytes());
    out[2..4].copy_from_slice(&header.destination_port.to_be_bytes());
    out[4..8].copy_from_slice(&header.seq.to_be_bytes());
    out[8..12].copy_from_slice(&header.ack.to_be_bytes());
    out[12] = ((header_bytes / 4) as u8) << 4;
    out[13] = header.flags;
    out[14..16].copy_from_slice(&header.window.to_be_bytes());
    out[16..20].fill(0);
    if let Some(mss) = header.mss {
        out[20] = OPTION_MSS;
        out[21] = 4;
        out[22..24].copy_from_slice(&mss.to_be_bytes());
    }
    out[header_bytes..length].copy_from_slice(payload);
    let sum = checksum(&[pseudo_header(source.into(), destination.into(), PROTO_TCP, length).bytes(), &out[..length]]);
    out[16..18].copy_from_slice(&sum.to_be_bytes());
    Ok(length)
}

/// `a` comes before `b` in sequence space (RFC 9293 section 3.4).
const fn before(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) < 0
}

/// The connection's state (RFC 9293 section 3.3.2). Who listens is the
/// caller's to know: a connection starts with the SYN.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Closed,
    SynSent,
    /// It answers the peer's SYN; the peer has not confirmed yet.
    #[cfg(any(test, net_stack))]
    SynReceived,
    Established,
    FinWait1,
    FinWait2,
    CloseWait,
    Closing,
    LastAck,
    TimeWait,
}

/// Why a connection ended without both sides closing it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    /// The peer reset it.
    Reset,
    /// The peer stopped acknowledging; `retransmissions` sends of the
    /// oldest unacknowledged data were not answered.
    TimedOut,
}

/// Timing, in milliseconds; each user chooses for its own link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    /// The retransmission timeout before one was measured (RFC 6298 says 1
    /// second).
    pub rto_ms: u64,
    /// The shortest measured timeout.
    pub min_rto_ms: u64,
    /// The longest timeout after doubling.
    pub max_rto_ms: u64,
    /// Sends of the same data before the connection gives up.
    pub retries: u32,
    /// How long TIME-WAIT lasts (2 MSL).
    pub time_wait_ms: u64,
}

/// Pieces kept beyond a gap.
pub const PIECES: usize = 4;
/// Repeated ACKs that mean a loss, not a detour (RFC 5681 section 3.2).
const REPEATS: u32 = 3;

/// Bytes a connection owns: an array, or a part of something larger.
pub trait Store {
    fn bytes(&self) -> &[u8];
    fn bytes_mut(&mut self) -> &mut [u8];
}
impl<const N: usize> Store for [u8; N] {
    fn bytes(&self) -> &[u8] { self }
    fn bytes_mut(&mut self) -> &mut [u8] { self }
}
#[cfg(any(test, net_stack))]
impl Store for &'static mut [u8] {
    fn bytes(&self) -> &[u8] { self }
    fn bytes_mut(&mut self) -> &mut [u8] { self }
}

/// What waits to be sent, and how the network takes it.
#[derive(Clone, Copy, Debug)]
struct Pace {
    /// How much may be on its way, and the size from which it grows slowly.
    window: u32,
    threshold: u32,
    /// ACKs in a row that acknowledged nothing new.
    repeated: u32,
    /// A loss is being repaired; it is over once this was acknowledged.
    recover: Option<u32>,
    /// After a timeout all is sent again up to here; ACKs repeated until
    /// then are for what the peer already had.
    again: Option<u32>,
    /// The oldest segment is to be sent again now.
    resend: bool,
    /// Smoothed round trip and its spread, in 1/8 and 1/4 milliseconds.
    trip: Option<(u64, u64)>,
    /// Once this is acknowledged, the time since then is a round trip.
    timed: Option<(u32, u64)>,
}

impl Pace {
    const START: Self = Self { window: 0, threshold: u32::MAX, repeated: 0, recover: None, again: None, resend: false, trip: None, timed: None };

    /// RFC 6928: ten segments, but no more than 14600 bytes of small ones.
    fn begin(&mut self, mss: u16) {
        let mss = u32::from(mss);
        self.window = (10 * mss).min(14600.max(2 * mss));
    }

    /// A round trip took `ms` (RFC 6298 section 2).
    fn measured(&mut self, ms: u64) {
        let (trip, spread) = match self.trip {
            None => (ms * 8, ms * 2),
            Some((trip, spread)) => (trip - trip / 8 + ms, spread - spread / 4 + (trip / 8).abs_diff(ms)),
        };
        self.trip = Some((trip, spread));
    }

    fn halve(&mut self, on_the_way: u32, mss: u16) {
        self.threshold = (on_the_way / 2).max(2 * u32::from(mss));
    }
}

/// One connection, sending from `S` and receiving into `R`, which is a ring.
#[cfg_attr(test, derive(Debug))]
pub struct Connection<S: Store, R: Store> {
    state: State,
    ended: Option<Ended>,
    local: (IpAddr, u16),
    remote: (IpAddr, u16),
    iss: u32,
    /// Oldest unacknowledged sequence number.
    una: u32,
    /// Next sequence number to send.
    nxt: u32,
    /// The highest sequence number sent so far, plus one.
    high: u32,
    /// The peer's window, from its latest acceptable ACK.
    window: u32,
    /// The byte past the window was sent, to ask whether it is open again.
    probing: bool,
    /// Where the window last told to the peer ends.
    announced: u32,
    mss: u16,
    rcv_nxt: u32,
    pace: Pace,
    /// Bytes from `una` on (not counting SYN), sent or not.
    send: S,
    send_len: usize,
    close_requested: bool,
    recv: R,
    /// Where in `recv` the oldest byte is, and how many follow in order.
    recv_at: usize,
    recv_len: usize,
    /// What came beyond a gap: from and to, in sequence numbers.
    pieces: [Option<(u32, u32)>; PIECES],
    /// The peer's last sequence number, once its FIN came.
    fin_at: Option<u32>,
    ack_pending: bool,
    timing: Timing,
    rto_ms: u64,
    retransmit_at: Option<u64>,
    retries: u32,
    time_wait_until: u64,
    /// Segments sent again.
    pub retransmitted: u32,
    /// Segments taken and segments dropped as stale or out of place.
    pub accepted: u32,
    pub dropped: u32,
}

impl<S: Store, R: Store> Connection<S, R> {
    /// A connection from `local` to `remote` starting at sequence number
    /// `iss`, which the caller draws at random (RFC 9293 section 3.4.1). It
    /// sends SYN at its first `output`.
    pub const fn open(local: (IpAddr, u16), remote: (IpAddr, u16), iss: u32, timing: Timing, send: S, recv: R) -> Self {
        Self {
            state: State::SynSent,
            ended: None,
            local,
            remote,
            iss,
            una: iss,
            nxt: iss,
            high: iss,
            window: 0,
            probing: false,
            announced: 0,
            mss: DEFAULT_MSS,
            rcv_nxt: 0,
            pace: Pace::START,
            send,
            send_len: 0,
            close_requested: false,
            recv,
            recv_at: 0,
            recv_len: 0,
            pieces: [None; PIECES],
            fin_at: None,
            ack_pending: false,
            timing,
            rto_ms: timing.rto_ms,
            retransmit_at: None,
            retries: 0,
            time_wait_until: 0,
            retransmitted: 0,
            accepted: 0,
            dropped: 0,
        }
    }

    /// Give a connection made without buffers its own.
    #[cfg(any(test, net_stack))]
    pub fn give(&mut self, send: S, recv: R) {
        (self.send, self.recv) = (send, recv);
    }

    /// `open` in place, with the buffers it has.
    #[cfg(any(test, net_stack))]
    pub fn reopen(&mut self, local: (IpAddr, u16), remote: (IpAddr, u16), iss: u32) {
        // Every field is named, so that a new one cannot be forgotten here.
        let Self {
            state, ended, local: own, remote: peer, iss: first, una, nxt, high, window, probing, announced, mss, rcv_nxt, pace, send: _, send_len,
            close_requested, recv: _, recv_at, recv_len, pieces, fin_at, ack_pending, timing, rto_ms, retransmit_at, retries, time_wait_until,
            retransmitted, accepted, dropped,
        } = self;
        (*state, *ended, *own, *peer) = (State::SynSent, None, local, remote);
        (*first, *una, *nxt, *high) = (iss, iss, iss, iss);
        (*window, *mss, *rcv_nxt, *send_len, *recv_at, *recv_len) = (0, DEFAULT_MSS, 0, 0, 0, 0);
        (*pace, *pieces, *fin_at) = (Pace::START, [None; PIECES], None);
        (*close_requested, *ack_pending, *probing, *announced) = (false, false, false, 0);
        *rto_ms = timing.rto_ms;
        (*retransmit_at, *retries, *time_wait_until) = (None, 0, 0);
        (*retransmitted, *accepted, *dropped) = (0, 0, 0);
    }

    /// Answer `syn`, which came from `remote`, instead of opening.
    #[cfg(any(test, net_stack))]
    pub fn answer(&mut self, local: (IpAddr, u16), remote: (IpAddr, u16), iss: u32, syn: &Segment) {
        self.reopen(local, remote, iss);
        self.state = State::SynReceived;
        self.meet(syn);
    }

    /// What the peer's SYN says about it.
    fn meet(&mut self, syn: &Segment) {
        self.rcv_nxt = syn.seq.wrapping_add(1);
        self.window = u32::from(syn.window);
        // No honest peer takes less than 64 bytes; one that claims to only
        // wants many small packets.
        self.mss = syn.mss.unwrap_or(DEFAULT_MSS).clamp(64, local_mss(self.remote.0));
        self.pace.begin(self.mss);
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn ended(&self) -> Option<Ended> {
        self.ended
    }

    /// This side's address and port, and the other's.
    #[cfg(any(test, net_stack))]
    pub fn ends(&self) -> ((IpAddr, u16), (IpAddr, u16)) {
        (self.local, self.remote)
    }

    /// The way takes no larger segments than this.
    #[cfg(any(test, net_stack))]
    pub fn limit(&mut self, mss: u16) {
        self.mss = self.mss.min(mss);
    }

    /// The MSS both sides can take.
    #[cfg(any(test, net_session))]
    pub fn mss(&self) -> u16 {
        self.mss
    }

    /// Bytes written but not yet acknowledged.
    pub fn unacknowledged(&self) -> usize {
        self.send_len
    }

    /// Queue as much of `data` as fits; how much that was. Nothing after
    /// `close`.
    pub fn write(&mut self, data: &[u8]) -> usize {
        if self.close_requested || !matches!(self.state, State::SynSent | State::Established | State::CloseWait) {
            return 0;
        }
        let send = self.send.bytes_mut();
        let n = data.len().min(send.len() - self.send_len);
        send[self.send_len..self.send_len + n].copy_from_slice(&data[..n]);
        self.send_len += n;
        n
    }

    /// Give the connection up at once, with everything queued (RFC 9293
    /// section 3.10.5): the reset to send, if the other side knows of it.
    #[cfg(any(test, net_stack))]
    pub fn abort(&mut self) -> Option<Header> {
        let known = self.synchronized() && self.state != State::TimeWait;
        self.state = State::Closed;
        self.retransmit_at = None;
        // The next number the other side can expect; if segments were lost
        // it asks again, and is told by the port it asks.
        known.then_some(Header {
            source_port: self.local.1, destination_port: self.remote.1, seq: self.high, ack: 0, flags: RST, window: 0, mss: None,
        })
    }

    /// Take up to `out.len()` received bytes; how many.
    #[cfg(any(test, net_session))]
    pub fn read(&mut self, out: &mut [u8]) -> usize {
        let mut taken = 0;
        while taken < out.len() && self.recv_len != 0 {
            let part = self.received();
            let n = part.len().min(out.len() - taken);
            out[taken..taken + n].copy_from_slice(&part[..n]);
            self.consume(n);
            taken += n;
        }
        taken
    }

    /// Received bytes not taken yet, oldest first: all, or as many as lie
    /// side by side. More follow once these are consumed.
    pub fn received(&self) -> &[u8] {
        let ring = self.recv.bytes();
        &ring[self.recv_at..ring.len().min(self.recv_at + self.recv_len)]
    }

    /// Received bytes not taken yet.
    #[cfg(any(test, net_stack))]
    pub fn waiting(&self) -> usize {
        self.recv_len
    }

    /// Give up the first `n` received bytes.
    pub fn consume(&mut self, n: usize) {
        let size = self.recv.bytes().len();
        self.recv_len -= n;
        self.recv_at = if size == 0 { 0 } else { (self.recv_at + n) % size };
        // Told once it has grown by a segment or half the buffer (RFC 9293
        // section 3.8.6.2.2): a peer that waits for room for a whole segment
        // would otherwise never hear of it.
        let end = self.rcv_nxt.wrapping_add(self.advertised().into());
        let grown = end.wrapping_sub(self.announced) as usize;
        self.ack_pending |= n > 0 && self.synchronized() && grown >= usize::from(self.mss).min(size / 2);
    }

    /// Send FIN once every written byte has been sent.
    pub fn close(&mut self) {
        self.close_requested = true;
    }

    /// The peer has confirmed the connection, or this side the peer's.
    fn synchronized(&self) -> bool {
        !matches!(self.state, State::Closed | State::SynSent)
    }

    /// The SYN of this side was not confirmed yet.
    fn opening(&self) -> bool {
        match self.state {
            State::SynSent => true,
            #[cfg(any(test, net_stack))]
            State::SynReceived => true,
            _ => false,
        }
    }

    /// Our FIN has been sent: its sequence number is the one after the data.
    fn fin_sent(&self) -> bool {
        matches!(self.state, State::FinWait1 | State::FinWait2 | State::Closing | State::LastAck | State::TimeWait)
    }

    fn data_start(&self) -> u32 {
        // Data starts after SYN; `una` sits on SYN until it is acknowledged.
        if self.una == self.iss { self.iss.wrapping_add(1) } else { self.una }
    }

    fn advertised(&self) -> u16 {
        (self.recv.bytes().len() - self.recv_len).min(usize::from(u16::MAX)) as u16
    }

    fn end(&mut self, why: Ended) {
        self.state = State::Closed;
        self.ended = Some(why);
        self.retransmit_at = None;
    }

    fn arm(&mut self, now_ms: u64) {
        if self.retransmit_at.is_none() {
            self.retransmit_at = Some(now_ms + self.rto_ms);
        }
    }

    /// Everything up to `self.nxt` was sent, from `start` on, at `now_ms`.
    fn sent(&mut self, start: u32, now_ms: u64) {
        if before(self.high, self.nxt) {
            // Only what was sent once tells how long the way is.
            if start == self.high && self.pace.timed.is_none() {
                self.pace.timed = Some((self.nxt, now_ms));
            }
            self.high = self.nxt;
        }
        self.arm(now_ms);
    }

    /// Write the next segment this connection must send to `out`; its length,
    /// or None when there is nothing to send now.
    pub fn output(&mut self, now_ms: u64, out: &mut [u8]) -> Result<Option<usize>, Error> {
        if self.state == State::TimeWait && now_ms >= self.time_wait_until {
            self.state = State::Closed;
        }
        if self.state == State::Closed {
            return Ok(None);
        }
        let expired = self.retransmit_at.is_some_and(|at| now_ms >= at);
        if expired {
            if self.retries == self.timing.retries {
                self.end(Ended::TimedOut);
                return Ok(None);
            }
            // The first timeout for this data says how much was too much;
            // the way is tried again with one segment (RFC 5681 section 3.1).
            if self.retries == 0 && self.window != 0 {
                self.pace.halve(self.high.wrapping_sub(self.una), self.mss);
            }
            self.pace.window = self.mss.into();
            self.pace.again = Some(self.high);
            (self.pace.repeated, self.pace.recover, self.pace.resend, self.pace.timed) = (0, None, false, None);
            self.retries += 1;
            self.retransmitted += 1;
            self.rto_ms = (self.rto_ms * 2).min(self.timing.max_rto_ms);
            self.retransmit_at = None;
            // Go back to the oldest unacknowledged byte.
            self.nxt = self.una;
        }
        let (source_port, destination_port, window) = (self.local.1, self.remote.1, self.advertised());
        let header = |flags, seq, ack, mss| Header { source_port, destination_port, seq, ack, flags, window, mss };
        // SYN, the first time and after a timeout.
        if self.opening() {
            if self.nxt != self.iss {
                return Ok(None);
            }
            let (flags, ack) = if self.state == State::SynSent { (SYN, 0) } else { (SYN | ACK, self.rcv_nxt) };
            let length = write_segment(out, &header(flags, self.iss, ack, Some(local_mss(self.remote.0))), &[], self.local.0, self.remote.0)?;
            self.nxt = self.iss.wrapping_add(1);
            self.announced = ack.wrapping_add(window.into());
            self.sent(self.iss, now_ms);
            return Ok(Some(length));
        }
        let ack = self.rcv_nxt;
        let announced = ack.wrapping_add(window.into());
        let start = self.data_start();
        if core::mem::replace(&mut self.pace.resend, false) && self.una != self.high {
            // The segment three later ones arrived without.
            let known = (self.high.wrapping_sub(start) as usize).min(self.send_len);
            let n = known.min(usize::from(self.mss));
            // With no data left it was the FIN.
            let flags = if n == 0 { FIN | ACK } else { ACK };
            let length = write_segment(out, &header(flags, start, ack, None), &self.send.bytes()[..n], self.local.0, self.remote.0)?;
            self.retransmitted += 1;
            self.pace.timed = None;
            (self.ack_pending, self.announced) = (false, announced);
            self.retransmit_at = Some(now_ms + self.rto_ms);
            return Ok(Some(length));
        }
        // Data, as far as the peer's window, the network and the MSS allow.
        let sent = self.nxt.wrapping_sub(start) as usize;
        let in_flight = self.nxt.wrapping_sub(self.una);
        let room = self.window.min(self.pace.window).saturating_sub(in_flight) as usize;
        let data_end = start.wrapping_add(self.send_len as u32);
        let unsent = if before(self.nxt, data_end) { self.send_len - sent } else { 0 };
        let mut n = unsent.min(room).min(usize::from(self.mss));
        // Not a crumb because there is room for no more: the answers on their
        // way make room for a whole segment (RFC 9293 section 3.8.6.2.1).
        if n < unsent && n < usize::from(self.mss) && in_flight > 0 {
            n = 0;
        }
        if n == 0 && unsent > 0 && in_flight == 0 {
            // A closed window. The word that it opened may be lost, so one
            // byte past it asks from time to time (RFC 9293 section 3.8.6.1).
            if expired {
                self.probing = true;
                n = 1;
            } else {
                self.arm(now_ms);
            }
        }
        if n > 0 {
            let flags = ACK | if n == unsent { PSH } else { 0 };
            let length = write_segment(out, &header(flags, self.nxt, ack, None), &self.send.bytes()[sent..sent + n], self.local.0, self.remote.0)?;
            let from = self.nxt;
            self.nxt = self.nxt.wrapping_add(n as u32);
            (self.ack_pending, self.announced) = (false, announced);
            self.sent(from, now_ms);
            return Ok(Some(length));
        }
        // FIN, once every byte is sent: first after `close`, again after a
        // timeout that reached it.
        let fin_due = self.close_requested && self.nxt == data_end && unsent == 0;
        let first_fin = fin_due && matches!(self.state, State::Established | State::CloseWait);
        let fin_again = fin_due && self.fin_sent() && before(self.nxt, self.high);
        if first_fin || fin_again {
            let length = write_segment(out, &header(FIN | ACK, self.nxt, ack, None), &[], self.local.0, self.remote.0)?;
            self.nxt = self.nxt.wrapping_add(1);
            self.high = self.nxt;
            self.state = match self.state {
                State::Established => State::FinWait1,
                State::CloseWait => State::LastAck,
                other => other,
            };
            (self.ack_pending, self.announced) = (false, announced);
            self.arm(now_ms);
            return Ok(Some(length));
        }
        if self.ack_pending {
            (self.ack_pending, self.announced) = (false, announced);
            let length = write_segment(out, &header(ACK, self.nxt, ack, None), &[], self.local.0, self.remote.0)?;
            return Ok(Some(length));
        }
        Ok(None)
    }

    /// Take one segment received from `from`.
    pub fn input(&mut self, from: impl Into<IpAddr>, segment: &Segment, now_ms: u64) -> Result<(), Error> {
        if from.into() != self.remote.0 || segment.source_port != self.remote.1 || segment.destination_port != self.local.1 {
            return Err(Error::NotOurs);
        }
        match self.state {
            State::Closed => {}
            State::SynSent => self.syn_sent(segment, now_ms),
            _ => self.synchronized_input(segment, now_ms),
        }
        Ok(())
    }

    fn syn_sent(&mut self, segment: &Segment, now_ms: u64) {
        let acceptable = segment.flags & ACK != 0
            && !before(segment.ack, self.iss.wrapping_add(1))
            && !before(self.nxt, segment.ack);
        if segment.flags & ACK != 0 && !acceptable {
            self.dropped += 1;
            return;
        }
        if segment.flags & RST != 0 {
            if acceptable {
                self.end(Ended::Reset);
            } else {
                self.dropped += 1;
            }
            return;
        }
        if segment.flags & SYN == 0 || !acceptable {
            // A SYN without our ACK would be a simultaneous open.
            self.dropped += 1;
            return;
        }
        self.meet(segment);
        self.una = segment.ack;
        self.state = State::Established;
        self.confirmed(now_ms);
        self.retransmit_at = None;
        self.ack_pending = true;
        self.accepted += 1;
    }

    /// The peer answered for something new: it is alive, and if this was
    /// timed, the way took so long.
    fn confirmed(&mut self, now_ms: u64) {
        self.retries = 0;
        if let Some((end, at)) = self.pace.timed
            && !before(self.una, end)
        {
            self.pace.timed = None;
            self.pace.measured(now_ms - at);
        }
        self.rto_ms = match self.pace.trip {
            // Four times the spread, but at least the clock's step.
            Some((trip, spread)) => (trip / 8 + spread.max(10)).clamp(self.timing.min_rto_ms, self.timing.max_rto_ms),
            None => self.timing.rto_ms,
        };
    }

    /// `segment` acknowledges something new.
    fn acknowledged(&mut self, ack: u32, now_ms: u64) {
        let start = self.data_start();
        let news = ack.wrapping_sub(self.una);
        let acked_data = (ack.wrapping_sub(start) as usize).min(self.send_len);
        self.send.bytes_mut().copy_within(acked_data..self.send_len, 0);
        self.send_len -= acked_data;
        self.una = ack;
        if before(self.nxt, self.una) {
            self.nxt = self.una;
        }
        self.confirmed(now_ms);
        self.retransmit_at = if self.una == self.high { None } else { Some(now_ms + self.rto_ms) };
        let mss = u32::from(self.mss);
        self.pace.repeated = 0;
        self.pace.again.take_if(|end| !before(ack, *end));
        match self.pace.recover {
            // Something after the segment sent again is missing too.
            Some(end) if before(ack, end) => {
                self.pace.resend = true;
                self.pace.window = self.pace.window.saturating_sub(news).max(mss) + mss;
            }
            Some(_) => (self.pace.recover, self.pace.window) = (None, self.pace.threshold),
            // Doubles each round trip up to the threshold, then a segment
            // more each.
            None if self.pace.window < self.pace.threshold => self.pace.window += news.min(mss),
            None => self.pace.window += (mss * mss / self.pace.window).max(1),
        }
        // Never far beyond what could be on its way.
        self.pace.window = self.pace.window.min(1 << 24);
    }

    /// The peer asks again for `una`: a later segment came without it.
    fn asked_again(&mut self) {
        if self.pace.again.is_some() {
            return;
        }
        let mss = u32::from(self.mss);
        self.pace.repeated += 1;
        if self.pace.recover.is_some() {
            // Each one is a segment that has left the network.
            self.pace.window = (self.pace.window + mss).min(1 << 24);
        } else if self.pace.repeated == REPEATS {
            self.pace.halve(self.high.wrapping_sub(self.una), self.mss);
            self.pace.window = self.pace.threshold + REPEATS * mss;
            self.pace.recover = Some(self.high);
            self.pace.resend = true;
        }
    }

    fn synchronized_input(&mut self, segment: &Segment, now_ms: u64) {
        let ends = |flag| u32::from(segment.flags & flag != 0);
        let length = segment.payload.len() as u32 + ends(FIN);
        // How far it starts past the next expected byte.
        let ahead = segment.seq.wrapping_sub(self.rcv_nxt) as i32;
        if segment.flags & RST != 0 {
            if ahead == 0 && self.state == State::TimeWait {
                // Both sides had said everything: nothing was lost (RFC 9293
                // section 3.10.7.4).
                self.state = State::Closed;
            } else if ahead == 0 {
                self.end(Ended::Reset);
            } else {
                self.dropped += 1;
            }
            return;
        }
        #[cfg(any(test, net_stack))]
        if self.state == State::SynReceived && segment.flags & SYN != 0 && ahead == -1 {
            // Our answer to it was lost.
            self.nxt = self.iss;
            self.dropped += 1;
            return;
        }
        let old = ahead < 0 && i64::from(ahead) + i64::from(length) <= 0;
        if old || i64::from(ahead) > i64::from(self.advertised()) || segment.flags & SYN != 0 {
            // Nothing new, or nothing there is room for. A SYN gets a
            // challenge ACK, never a reset of our own (RFC 5961 section 4).
            self.dropped += 1;
            self.ack_pending = true;
            // Sent again from far back, it may still carry the only word that
            // our data arrived: when both sides do that at once, each would
            // otherwise wait for the other's next number for ever.
            if old && ahead >= -65535 && segment.flags & (ACK | SYN) == ACK && !self.opening()
                && before(self.una, segment.ack) && !before(self.high, segment.ack)
            {
                self.acknowledged(segment.ack, now_ms);
                self.finished(now_ms);
            }
            return;
        }
        if segment.flags & ACK == 0 {
            self.dropped += 1;
            return;
        }
        if before(self.high, segment.ack) {
            // Acknowledges what was never sent.
            self.dropped += 1;
            self.ack_pending = true;
            return;
        }
        #[cfg(any(test, net_stack))]
        if self.state == State::SynReceived {
            if segment.ack != self.high {
                self.dropped += 1;
                return;
            }
            self.state = State::Established;
        }
        self.accepted += 1;
        let window = u32::from(segment.window);
        if before(self.una, segment.ack) {
            self.acknowledged(segment.ack, now_ms);
        } else if segment.ack == self.una && length == 0 && window == self.window && window != 0 && self.una != self.high && !self.probing {
            self.asked_again();
        }
        self.window = window;
        if self.window == 0 {
            // A peer that answers is alive, however long it stays full.
            self.retries = 0;
        } else if self.probing || self.nxt == self.una {
            // Open again: what the probe carried goes with the rest.
            if core::mem::replace(&mut self.probing, false) {
                self.nxt = self.una;
            }
            self.retransmit_at = None;
        }
        self.finished(now_ms);
        if length == 0 || self.state == State::Closed {
            return;
        }
        self.ack_pending = true;
        if !matches!(self.state, State::Established | State::FinWait1 | State::FinWait2) {
            return;
        }
        let whole = self.keep(segment.payload, ahead);
        if segment.flags & FIN != 0 && whole {
            self.fin_at = Some(segment.seq.wrapping_add(segment.payload.len() as u32));
        }
        if self.fin_at == Some(self.rcv_nxt) {
            self.rcv_nxt = self.rcv_nxt.wrapping_add(1);
            self.fin_at = None;
            match self.state {
                State::Established => self.state = State::CloseWait,
                State::FinWait1 => self.state = State::Closing,
                State::FinWait2 => self.enter_time_wait(now_ms),
                _ => {}
            }
        }
    }

    /// Put `data`, which starts `ahead` bytes past the next expected one,
    /// where it belongs. False if there was no room for all of it.
    fn keep(&mut self, data: &[u8], ahead: i32) -> bool {
        let data = &data[(-ahead).max(0) as usize..];
        let ahead = ahead.max(0) as usize;
        let ring = self.recv.bytes_mut();
        let size = ring.len();
        let n = data.len().min((size - self.recv_len).saturating_sub(ahead));
        let whole = n == data.len();
        let (from, to) = (self.rcv_nxt.wrapping_add(ahead as u32), self.rcv_nxt.wrapping_add((ahead + n) as u32));
        if ahead != 0 && !before(from, to) {
            return whole;
        }
        if ahead != 0 {
            // Joined to the pieces it touches; one more, if there is a place.
            let mut joined = (from, to);
            let touches = |piece: &(u32, u32), joined: &(u32, u32)| !before(joined.1, piece.0) && !before(piece.1, joined.0);
            if !self.pieces.iter().flatten().any(|piece| touches(piece, &joined)) && self.pieces.iter().all(Option::is_some) {
                return false;
            }
            for slot in &mut self.pieces {
                if let Some(piece) = slot.take_if(|piece| touches(piece, &joined)) {
                    joined = (if before(piece.0, joined.0) { piece.0 } else { joined.0 }, if before(joined.1, piece.1) { piece.1 } else { joined.1 });
                }
            }
            if let Some(slot) = self.pieces.iter_mut().find(|slot| slot.is_none()) {
                *slot = Some(joined);
            }
        }
        if n != 0 {
            let at = (self.recv_at + self.recv_len + ahead) % size;
            let first = n.min(size - at);
            ring[at..at + first].copy_from_slice(&data[..first]);
            ring[..n - first].copy_from_slice(&data[first..n]);
        }
        if ahead == 0 {
            let mut end = to;
            // The gap before a piece may be closed now; its end may reach
            // the next one.
            while let Some(slot) = self.pieces.iter_mut().find(|slot| slot.is_some_and(|piece| !before(end, piece.0))) {
                if let Some(piece) = slot.take()
                    && before(end, piece.1)
                {
                    end = piece.1;
                }
            }
            self.recv_len += end.wrapping_sub(self.rcv_nxt) as usize;
            self.rcv_nxt = end;
        }
        whole
    }

    /// If the peer has our FIN, the state that follows.
    fn finished(&mut self, now_ms: u64) {
        if !self.fin_sent() || self.una != self.high {
            return;
        }
        match self.state {
            State::FinWait1 => self.state = State::FinWait2,
            State::Closing => self.enter_time_wait(now_ms),
            State::LastAck => self.state = State::Closed,
            _ => {}
        }
    }

    fn enter_time_wait(&mut self, now_ms: u64) {
        self.state = State::TimeWait;
        self.retransmit_at = None;
        self.time_wait_until = now_ms + self.timing.time_wait_ms;
    }

    /// Whether `output` has, or will have soon even if nothing comes in.
    #[cfg(any(test, net_stack))]
    pub fn waits(&self, now_ms: u64) -> bool {
        self.retransmit_at.is_some() || self.wants_output(now_ms)
    }

    /// Whether `output` has anything to send at `now_ms`.
    pub fn wants_output(&self, now_ms: u64) -> bool {
        self.ack_pending
            || self.pace.resend
            || self.retransmit_at.is_some_and(|at| now_ms >= at)
            || (self.opening() && self.nxt == self.iss)
            || (self.synchronized() && self.send_len > self.nxt.wrapping_sub(self.data_start()) as usize)
            || (self.close_requested && matches!(self.state, State::Established | State::CloseWait))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::net::{Ipv4Addr, Ipv6Addr};

    const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr([10, 0, 2, 15]));
    const REMOTE: IpAddr = IpAddr::V4(Ipv4Addr([10, 0, 2, 2]));
    const T: Timing = Timing { rto_ms: 100, min_rto_ms: 100, max_rto_ms: 400, retries: 3, time_wait_ms: 1000 };

    type Conn = Connection<[u8; 4096], [u8; 2048]>;

    fn open(local: (IpAddr, u16), remote: (IpAddr, u16), iss: u32) -> Conn {
        Conn::open(local, remote, iss, T, [0; 4096], [0; 2048])
    }

    fn conn() -> Conn {
        open((LOCAL, 49152), (REMOTE, 7000), 1000)
    }

    /// The segment `c` sends next, parsed as the peer receives it.
    fn next(c: &mut Conn, now: u64, out: &mut [u8; 2048]) -> Option<(Header, usize, [u8; 1500])> {
        let length = c.output(now, out).unwrap()?;
        let s = Segment::parse(&out[..length], LOCAL, REMOTE).unwrap();
        let mut payload = [0u8; 1500];
        payload[..s.payload.len()].copy_from_slice(s.payload);
        Some((
            Header {
                source_port: s.source_port,
                destination_port: s.destination_port,
                seq: s.seq,
                ack: s.ack,
                flags: s.flags,
                window: s.window,
                mss: s.mss,
            },
            s.payload.len(),
            payload,
        ))
    }

    /// A segment from the peer.
    fn from_peer(c: &mut Conn, now: u64, seq: u32, ack: u32, flags: u8, window: u16, mss: Option<u16>, payload: &[u8]) {
        let mut buf = [0u8; 2048];
        let header = Header { source_port: 7000, destination_port: 49152, seq, ack, flags, window, mss };
        let length = write_segment(&mut buf, &header, payload, REMOTE, LOCAL).unwrap();
        let s = Segment::parse(&buf[..length], REMOTE, LOCAL).unwrap();
        c.input(REMOTE, &s, now).unwrap();
    }

    fn established() -> Conn {
        let mut c = conn();
        let mut out = [0u8; 2048];
        next(&mut c, 0, &mut out).unwrap();
        from_peer(&mut c, 1, 5000, 1001, SYN | ACK, 8192, Some(1000), &[]);
        let (h, ..) = next(&mut c, 1, &mut out).unwrap();
        assert_eq!((h.flags, h.seq, h.ack), (ACK, 1001, 5001));
        c
    }

    #[test]
    fn reopening_leaves_nothing_of_the_old_connection() {
        let mut used = conn();
        let mut out = [0u8; 2048];
        next(&mut used, 0, &mut out);
        let syn = Segment { source_port: 7000, destination_port: 49152, seq: 9, ack: 1001, flags: SYN | ACK, window: 500, mss: Some(900), payload: &[] };
        used.input(REMOTE, &syn, 0).unwrap();
        used.write(b"left over");
        next(&mut used, 0, &mut out);
        used.close();
        next(&mut used, 5000, &mut out);
        let other = ((LOCAL, 50000), (Ipv4Addr([1, 2, 3, 4]).into(), 80));
        used.reopen(other.0, other.1, 77);
        let fresh = open(other.0, other.1, 77);
        used.send.fill(0);
        used.recv.fill(0);
        assert_eq!(format!("{used:?}"), format!("{fresh:?}"));
    }

    #[test]
    fn segments_round_trip_with_their_checksum_and_mss() {
        let mut buf = [0u8; 64];
        let header = Header { source_port: 1, destination_port: 2, seq: 3, ack: 4, flags: SYN | ACK, window: 5, mss: Some(1460) };
        let length = write_segment(&mut buf, &header, b"hi", LOCAL, REMOTE).unwrap();
        assert_eq!(length, SYN_HEADER + 2);
        assert_eq!(buf[12], 6 << 4);
        let s = Segment::parse(&buf[..length], LOCAL, REMOTE).unwrap();
        assert_eq!((s.source_port, s.destination_port, s.seq, s.ack, s.flags, s.window, s.mss), (1, 2, 3, 4, SYN | ACK, 5, Some(1460)));
        assert_eq!(s.payload, b"hi");
        // The pseudo-header counts: another address fails the checksum.
        assert_eq!(Segment::parse(&buf[..length], LOCAL, Ipv4Addr([10, 0, 2, 16])), Err(Error::BadChecksum));
        buf[length - 1] ^= 1;
        assert_eq!(Segment::parse(&buf[..length], LOCAL, REMOTE), Err(Error::BadChecksum));
        assert_eq!(Segment::parse(&buf[..19], LOCAL, REMOTE), Err(Error::Truncated));
        assert_eq!(write_segment(&mut buf[..21], &header, &[], LOCAL, REMOTE), Err(Error::NoRoom));
    }

    #[test]
    fn options_are_read_strictly() {
        let mut buf = [0u8; 64];
        let header = Header { source_port: 1, destination_port: 2, seq: 3, ack: 4, flags: ACK, window: 5, mss: None };
        let mut with = |options: &[u8]| {
            let length = write_segment(&mut buf, &header, &[], LOCAL, REMOTE).unwrap();
            let words = options.len().div_ceil(4);
            buf.copy_within(HEADER..length, HEADER + words * 4);
            buf[HEADER..HEADER + words * 4].fill(0);
            buf[HEADER..HEADER + options.len()].copy_from_slice(options);
            buf[12] = ((5 + words) as u8) << 4;
            buf[16..18].fill(0);
            let total = length + words * 4;
            let sum = checksum(&[pseudo_header(LOCAL, REMOTE, PROTO_TCP, total).bytes(), &buf[..total]]);
            buf[16..18].copy_from_slice(&sum.to_be_bytes());
            Segment::parse(&buf[..total], LOCAL, REMOTE).map(|s| s.mss)
        };
        assert_eq!(with(&[1, 1, 2, 4, 5, 0xb4]), Ok(Some(1460)));
        assert_eq!(with(&[8, 10, 0, 0, 0, 0, 0, 0, 0, 0]), Ok(None));
        assert_eq!(with(&[0, 2, 4, 5, 0xb4]), Ok(None));
        assert_eq!(with(&[2, 3, 5]), Err(Error::BadOption));
        assert_eq!(with(&[2, 4, 5, 0xb4, 2, 4, 5, 0xb4]), Err(Error::BadOption));
        assert_eq!(with(&[8, 40]), Err(Error::BadOption));
        assert_eq!(with(&[8, 1]), Err(Error::BadOption));
    }

    #[test]
    fn the_handshake_takes_the_smaller_mss_and_the_peers_window() {
        let mut c = conn();
        let mut out = [0u8; 2048];
        let (h, n, _) = next(&mut c, 0, &mut out).unwrap();
        assert_eq!((h.flags, h.seq, h.mss, n), (SYN, 1000, Some(LOCAL_MSS), 0));
        assert_eq!(next(&mut c, 0, &mut out).map(|s| s.0), None);
        from_peer(&mut c, 1, 5000, 1001, SYN | ACK, 8192, Some(1000), &[]);
        assert_eq!((c.state(), c.mss()), (State::Established, 1000));
        let mut d = conn();
        next(&mut d, 0, &mut out).unwrap();
        from_peer(&mut d, 1, 5000, 1001, SYN | ACK, 8192, None, &[]);
        assert_eq!(d.mss(), DEFAULT_MSS);
    }

    #[test]
    fn a_syn_ack_for_another_syn_or_a_bare_syn_is_dropped() {
        let mut c = conn();
        let mut out = [0u8; 2048];
        next(&mut c, 0, &mut out).unwrap();
        from_peer(&mut c, 1, 5000, 999, SYN | ACK, 8192, None, &[]);
        from_peer(&mut c, 1, 5000, 1002, SYN | ACK, 8192, None, &[]);
        from_peer(&mut c, 1, 5000, 0, SYN, 8192, None, &[]);
        // A reset that does not acknowledge our SYN is ignored too.
        from_peer(&mut c, 1, 0, 1, RST | ACK, 0, None, &[]);
        assert_eq!((c.state(), c.dropped), (State::SynSent, 4));
        from_peer(&mut c, 1, 0, 1001, RST | ACK, 0, None, &[]);
        assert_eq!((c.state(), c.ended()), (State::Closed, Some(Ended::Reset)));
    }

    #[test]
    fn the_syn_is_sent_again_with_a_doubling_timeout_then_the_connection_gives_up() {
        let mut c = conn();
        let mut out = [0u8; 2048];
        next(&mut c, 0, &mut out).unwrap();
        assert!(next(&mut c, 99, &mut out).is_none());
        let mut at = 100;
        for step in [200, 400, 400] {
            let (h, ..) = next(&mut c, at, &mut out).unwrap();
            assert_eq!((h.flags, h.seq), (SYN, 1000));
            assert!(next(&mut c, at + step - 1, &mut out).is_none());
            at += step;
        }
        assert_eq!(c.retransmitted, 3);
        assert!(next(&mut c, at, &mut out).is_none());
        assert_eq!((c.state(), c.ended()), (State::Closed, Some(Ended::TimedOut)));
    }

    #[test]
    fn data_goes_in_mss_sized_segments_within_the_window() {
        let mut c = established();
        let mut out = [0u8; 2048];
        let data: [u8; 3000] = core::array::from_fn(|i| i as u8);
        assert_eq!(c.write(&data), 3000);
        from_peer(&mut c, 2, 5001, 1001, ACK, 2500, None, &[]);
        let (a, na, pa) = next(&mut c, 2, &mut out).unwrap();
        assert_eq!((a.seq, na, a.flags), (1001, 1000, ACK));
        assert_eq!(pa[..na], data[..1000]);
        let (b, nb, _) = next(&mut c, 2, &mut out).unwrap();
        assert_eq!((b.seq, nb), (2001, 1000));
        // 500 bytes of window left, and more than that to send: no crumb.
        assert!(next(&mut c, 2, &mut out).is_none());
        // The peer takes the first 2000 and opens its window again.
        from_peer(&mut c, 3, 5001, 3001, ACK, 2500, None, &[]);
        assert_eq!(c.unacknowledged(), 1000);
        let (e, ne, pe) = next(&mut c, 3, &mut out).unwrap();
        assert_eq!((e.seq, ne, e.flags), (3001, 1000, ACK | PSH));
        assert_eq!(pe[..ne], data[2000..]);
        from_peer(&mut c, 4, 5001, 4001, ACK, 700, None, &[]);
        assert_eq!(c.unacknowledged(), 0);
        // A window smaller than a segment is filled, once nothing is on the
        // way whose answer could open it.
        c.write(&data[..900]);
        let (f, nf, _) = next(&mut c, 5, &mut out).unwrap();
        assert_eq!((f.seq, nf), (4001, 700));
        assert!(next(&mut c, 5, &mut out).is_none());
        // The last bytes are no crumb: there is nothing to wait for.
        from_peer(&mut c, 6, 5001, 4501, ACK, 500, None, &[]);
        let (g, ng, _) = next(&mut c, 6, &mut out).unwrap();
        assert_eq!((g.seq, ng, g.flags), (4701, 200, ACK | PSH));
    }

    #[test]
    fn a_timeout_sends_again_from_the_oldest_unacknowledged_byte() {
        let mut c = established();
        let mut out = [0u8; 2048];
        let data = [7u8; 1500];
        c.write(&data);
        from_peer(&mut c, 2, 5001, 1001, ACK, 8192, None, &[]);
        next(&mut c, 2, &mut out).unwrap();
        next(&mut c, 2, &mut out).unwrap();
        from_peer(&mut c, 50, 5001, 2001, ACK, 8192, None, &[]);
        // The timer restarts on the ACK; the second segment is lost.
        assert!(next(&mut c, 149, &mut out).is_none());
        let (h, n, _) = next(&mut c, 150, &mut out).unwrap();
        assert_eq!((h.seq, n, c.retransmitted), (2001, 500, 1));
        from_peer(&mut c, 160, 5001, 2501, ACK, 8192, None, &[]);
        assert_eq!(c.unacknowledged(), 0);
        assert!(next(&mut c, 1000, &mut out).is_none());
    }

    #[test]
    fn data_is_taken_in_order_and_acknowledged() {
        let mut c = established();
        let mut out = [0u8; 2048];
        from_peer(&mut c, 2, 5001, 1001, ACK, 8192, None, b"hello ");
        // Out of order: kept, and our ACK names what we wait for.
        from_peer(&mut c, 2, 5013, 1001, ACK, 8192, None, b"later");
        let (h, ..) = next(&mut c, 2, &mut out).unwrap();
        assert_eq!((h.flags, h.ack), (ACK, 5007));
        from_peer(&mut c, 3, 5007, 1001, ACK, 8192, None, b"world!");
        // A repeat of what we already have is dropped and acknowledged.
        from_peer(&mut c, 3, 5001, 1001, ACK, 8192, None, b"hello ");
        let (h, ..) = next(&mut c, 3, &mut out).unwrap();
        assert_eq!(h.ack, 5018, "with what came early");
        let mut got = [0u8; 32];
        let n = c.read(&mut got);
        assert_eq!(&got[..n], b"hello world!later");
        assert_eq!((c.accepted, c.dropped), (4, 1));
    }

    #[test]
    fn the_window_we_advertise_is_the_room_left() {
        let mut c = established();
        let mut out = [0u8; 2048];
        from_peer(&mut c, 2, 5001, 1001, ACK, 8192, None, &[1; 1500]);
        let (h, ..) = next(&mut c, 2, &mut out).unwrap();
        assert_eq!(h.window, 548);
        // More than the window: only what fits is taken.
        from_peer(&mut c, 2, 6501, 1001, ACK, 8192, None, &[2; 1000]);
        let (h, ..) = next(&mut c, 2, &mut out).unwrap();
        assert_eq!((h.ack, h.window), (7049, 0));
        let mut got = [0u8; 2048];
        assert_eq!(c.read(&mut got), 2048);
        let (h, ..) = next(&mut c, 3, &mut out).unwrap();
        assert_eq!(h.window, 2048);
    }

    #[test]
    fn a_window_that_grew_by_a_segment_is_announced() {
        let mut c = established();
        let mut out = [0u8; 2048];
        from_peer(&mut c, 2, 5001, 1001, ACK, 8192, None, &[1; 1500]);
        assert_eq!(next(&mut c, 2, &mut out).unwrap().0.window, 548);
        let step = c.mss();
        assert!(step < 1024, "smaller than half the buffer");
        let mut got = [0u8; 1024];
        c.read(&mut got[..usize::from(step) - 1]);
        assert!(next(&mut c, 3, &mut out).is_none(), "not for every byte");
        c.read(&mut got[..1]);
        let (h, n, _) = next(&mut c, 3, &mut out).unwrap();
        assert_eq!((h.flags, h.window, n), (ACK, 548 + step, 0));
        assert!(next(&mut c, 3, &mut out).is_none());
    }

    #[test]
    fn a_closed_window_is_probed_for_as_long_as_the_peer_answers() {
        let mut c = established();
        let mut out = [0u8; 2048];
        from_peer(&mut c, 2, 5001, 1001, ACK, 0, None, &[]);
        c.write(&[7; 100]);
        assert!(next(&mut c, 2, &mut out).is_none());
        let mut now = 2;
        for _ in 0..20 {
            // Full, but alive: it never gives up.
            now += 400;
            let (h, n, _) = next(&mut c, now, &mut out).unwrap();
            assert_eq!((h.seq, n), (1001, 1));
            assert!(next(&mut c, now, &mut out).is_none());
            from_peer(&mut c, now, 5001, 1001, ACK, 0, None, &[]);
        }
        from_peer(&mut c, now, 5001, 1001, ACK, 8192, None, &[]);
        let (h, n, _) = next(&mut c, now, &mut out).unwrap();
        assert_eq!((h.seq, n), (1001, 100), "from the byte that was refused");
        assert!(next(&mut c, now + 99, &mut out).is_none(), "the timer starts again");
        from_peer(&mut c, now + 99, 5001, 1101, ACK, 0, None, &[]);
        // A silent one is given up like any other.
        c.write(b"x");
        for _ in 0..20 { now += 400; next(&mut c, now, &mut out); }
        assert_eq!(c.ended(), Some(Ended::TimedOut));
    }

    #[test]
    fn a_probe_the_peer_takes_is_not_sent_twice() {
        let mut c = established();
        let mut out = [0u8; 2048];
        from_peer(&mut c, 2, 5001, 1001, ACK, 0, None, &[]);
        c.write(&[7; 10]);
        next(&mut c, 2, &mut out);
        next(&mut c, 102, &mut out).unwrap();
        from_peer(&mut c, 103, 5001, 1002, ACK, 100, None, &[]);
        let (h, n, _) = next(&mut c, 103, &mut out).unwrap();
        assert_eq!((h.seq, n), (1002, 9));
    }

    #[test]
    fn resets_and_syns_count_only_at_the_next_expected_byte() {
        let mut c = established();
        let mut out = [0u8; 2048];
        from_peer(&mut c, 2, 5002, 0, RST, 0, None, &[]);
        assert_eq!(c.state(), State::Established);
        assert!(next(&mut c, 2, &mut out).is_none());
        from_peer(&mut c, 2, 5001, 1001, SYN | ACK, 8192, None, &[]);
        let (h, ..) = next(&mut c, 2, &mut out).unwrap();
        assert_eq!((h.flags, c.state()), (ACK, State::Established));
        // An ACK for bytes never sent is answered, not taken.
        from_peer(&mut c, 2, 5001, 9999, ACK, 8192, None, &[]);
        assert!(next(&mut c, 2, &mut out).is_some());
        from_peer(&mut c, 2, 5001, 0, RST, 0, None, &[]);
        assert_eq!((c.state(), c.ended()), (State::Closed, Some(Ended::Reset)));
        let stray = Segment { source_port: 1, destination_port: 49152, seq: 0, ack: 0, flags: ACK, window: 0, mss: None, payload: &[] };
        assert_eq!(c.input(REMOTE, &stray, 3), Err(Error::NotOurs));
        assert_eq!(c.input(LOCAL, &Segment { source_port: 7000, ..stray }, 3), Err(Error::NotOurs));
    }

    #[test]
    fn we_close_first_then_the_peer() {
        let mut c = established();
        let mut out = [0u8; 2048];
        c.write(b"bye");
        c.close();
        assert_eq!(c.write(b"more"), 0);
        from_peer(&mut c, 2, 5001, 1001, ACK, 8192, None, &[]);
        let (d, ..) = next(&mut c, 2, &mut out).unwrap();
        assert_eq!((d.flags, d.seq), (ACK | PSH, 1001));
        let (f, ..) = next(&mut c, 2, &mut out).unwrap();
        assert_eq!((f.flags, f.seq, c.state()), (FIN | ACK, 1004, State::FinWait1));
        from_peer(&mut c, 3, 5001, 1005, ACK, 8192, None, &[]);
        assert_eq!(c.state(), State::FinWait2);
        from_peer(&mut c, 4, 5001, 1005, FIN | ACK, 8192, None, b"ok");
        assert_eq!(c.state(), State::TimeWait);
        let (h, ..) = next(&mut c, 4, &mut out).unwrap();
        assert_eq!((h.flags, h.ack), (ACK, 5004));
        assert!(next(&mut c, 1003, &mut out).is_none());
        assert_eq!(c.state(), State::TimeWait);
        assert!(next(&mut c, 1004, &mut out).is_none());
        assert_eq!((c.state(), c.ended()), (State::Closed, None));
    }

    #[test]
    fn a_lost_fin_is_sent_again_and_both_may_close_at_once() {
        let mut c = established();
        let mut out = [0u8; 2048];
        c.close();
        let (f, ..) = next(&mut c, 2, &mut out).unwrap();
        assert_eq!((f.flags, f.seq), (FIN | ACK, 1001));
        let (f, ..) = next(&mut c, 102, &mut out).unwrap();
        assert_eq!((f.flags, f.seq, c.retransmitted), (FIN | ACK, 1001, 1));
        // The peer's FIN crosses ours: CLOSING, then TIME-WAIT on its ACK.
        from_peer(&mut c, 103, 5001, 1001, FIN | ACK, 8192, None, &[]);
        assert_eq!(c.state(), State::Closing);
        from_peer(&mut c, 104, 5002, 1002, ACK, 8192, None, &[]);
        assert_eq!(c.state(), State::TimeWait);
        // A peer that has forgotten it already says so: nothing is lost.
        from_peer(&mut c, 105, 5002, 1002, RST, 0, None, &[]);
        assert_eq!((c.state(), c.ended()), (State::Closed, None));
    }

    #[test]
    fn the_peer_closes_first() {
        let mut c = established();
        let mut out = [0u8; 2048];
        from_peer(&mut c, 2, 5001, 1001, FIN | ACK, 8192, None, &[]);
        assert_eq!(c.state(), State::CloseWait);
        let (h, ..) = next(&mut c, 2, &mut out).unwrap();
        assert_eq!(h.ack, 5002);
        c.write(b"last");
        c.close();
        assert!(c.wants_output(3));
        next(&mut c, 3, &mut out).unwrap();
        let (f, ..) = next(&mut c, 3, &mut out).unwrap();
        assert_eq!((f.flags, c.state()), (FIN | ACK, State::LastAck));
        from_peer(&mut c, 4, 5002, 1006, ACK, 8192, None, &[]);
        assert_eq!((c.state(), c.ended()), (State::Closed, None));
        assert!(!c.wants_output(5));
    }

    #[test]
    fn pieces_beyond_a_gap_are_kept_and_joined() {
        let mut c = established();
        let mut out = [0u8; 2048];
        let all: [u8; 1000] = core::array::from_fn(|i| (i * 7) as u8);
        let mut give = |c: &mut Conn, from: usize, to: usize, flags| {
            from_peer(c, 2, 5001 + from as u32, 1001, flags, 8192, None, &all[from..to]);
            next(c, 2, &mut out).unwrap().0.ack
        };
        // Four pieces, the last with the FIN; a fifth has no place.
        for (from, to, flags) in [(100, 200, ACK), (300, 400, ACK), (500, 600, ACK), (900, 1000, ACK | FIN), (700, 800, ACK)] {
            assert_eq!(give(&mut c, from, to, flags), 5001, "the first missing byte is asked for");
        }
        assert_eq!(c.received(), b"");
        // One that joins two, one that only overlaps, and one twice.
        assert_eq!(give(&mut c, 190, 310, ACK), 5001);
        assert_eq!(give(&mut c, 450, 520, ACK), 5001);
        assert_eq!(give(&mut c, 450, 520, ACK), 5001);
        assert_eq!(give(&mut c, 0, 150, ACK), 5001 + 400);
        assert_eq!(c.received(), &all[..400]);
        assert_eq!(give(&mut c, 380, 460, ACK), 5001 + 600);
        assert_eq!((give(&mut c, 600, 850, ACK), c.state()), (5001 + 850, State::Established));
        assert_eq!((give(&mut c, 850, 900, ACK), c.state()), (5001 + 1001, State::CloseWait));
        assert_eq!(c.received(), all);
    }

    #[test]
    fn a_piece_past_the_window_or_a_reset_out_of_place_changes_nothing() {
        let mut c = established();
        from_peer(&mut c, 2, 5001 + 2040, 1001, ACK | FIN, 8192, None, &[1; 100]);
        from_peer(&mut c, 2, 5001 + 5000, 1001, ACK, 8192, None, &[1; 100]);
        from_peer(&mut c, 2, 5001 - 50, 1001, RST, 0, None, &[]);
        assert_eq!(c.state(), State::Established);
        // What did not fit comes again; its FIN counts only then.
        from_peer(&mut c, 2, 5001, 1001, ACK, 8192, None, &[2; 1400]);
        from_peer(&mut c, 2, 6401, 1001, ACK, 8192, None, &[2; 648]);
        assert_eq!((c.waiting(), c.state()), (2048, State::Established));
        let mut got = [0; 2048];
        assert_eq!(c.read(&mut got), 2048);
        assert!(got[..2040].iter().all(|b| *b == 2));
    }

    #[test]
    fn three_repeated_acks_send_the_lost_segment_at_once() {
        let mut c = established();
        let mut out = [0u8; 2048];
        c.write(&[7; 4096]);
        from_peer(&mut c, 2, 5001, 1001, ACK, 8192, None, &[]);
        let sent: Vec<u32> = std::iter::from_fn(|| next(&mut c, 2, &mut out)).map(|s| s.0.seq).collect();
        assert_eq!(sent, [1001, 2001, 3001, 4001, 5001]);
        // Data and window news are not repetitions.
        from_peer(&mut c, 3, 5001, 1001, ACK, 9000, None, &[]);
        from_peer(&mut c, 3, 5001, 1001, ACK, 9000, None, b"x");
        next(&mut c, 3, &mut out).unwrap();
        for _ in 0..2 { from_peer(&mut c, 3, 5002, 1001, ACK, 9000, None, &[]); }
        assert!(next(&mut c, 3, &mut out).is_none());
        from_peer(&mut c, 3, 5002, 1001, ACK, 9000, None, &[]);
        let (h, n, _) = next(&mut c, 3, &mut out).unwrap();
        assert_eq!((h.seq, n, c.retransmitted), (1001, 1000, 1));
        assert!(next(&mut c, 3, &mut out).is_none(), "once");
        // The answer uncovers that the third was lost as well.
        from_peer(&mut c, 4, 5002, 3001, ACK, 9000, None, &[]);
        assert_eq!(next(&mut c, 4, &mut out).unwrap().0.seq, 3001);
        from_peer(&mut c, 5, 5002, 5097, ACK, 9000, None, &[]);
        assert_eq!((c.unacknowledged(), c.retransmitted), (0, 2));
        // Half of what was on its way.
        assert_eq!((c.pace.window, c.pace.recover), (2048, None));
    }

    #[test]
    fn the_pace_starts_small_doubles_and_falls_to_one_segment_on_a_timeout() {
        let mut c = Connection::open((LOCAL, 1), (REMOTE, 2), 0, T, [0; 65536], [0; 64]);
        let mut out = [0u8; 2048];
        c.output(0, &mut out).unwrap();
        let segment = |ack, flags| Segment {
            source_port: 2, destination_port: 1, seq: 9 + u32::from(flags & SYN == 0), ack, flags, window: 65535,
            mss: (flags & SYN != 0).then_some(1000), payload: &[],
        };
        c.input(REMOTE, &segment(1, SYN | ACK), 10).unwrap();
        c.write(&[1; 65536]);
        let mut burst = |c: &mut Connection<_, _>, now| {
            std::iter::from_fn(|| c.output(now, &mut out).unwrap()).count()
        };
        assert_eq!(burst(&mut c, 10), 10);
        for at in 1..=10 { c.input(REMOTE, &segment(1 + at * 1000, ACK), 20).unwrap(); }
        assert_eq!(burst(&mut c, 20), 20);
        // Nothing comes back: one segment, and one more for each that does.
        let late = 20 + c.rto_ms;
        assert_eq!(burst(&mut c, late), 1);
        c.input(REMOTE, &segment(11_001, ACK), late + 5).unwrap();
        assert_eq!((burst(&mut c, late + 5), c.pace.threshold), (2, 10_000));
    }

    #[test]
    fn the_timeout_follows_the_way_there_and_back() {
        let mut c = established();
        let mut out = [0u8; 2048];
        from_peer(&mut c, 2, 5001, 1001, ACK, 8192, None, &[]);
        let mut now = 100;
        for _ in 0..30 {
            c.write(b"x");
            let (h, ..) = next(&mut c, now, &mut out).unwrap();
            now += 60;
            from_peer(&mut c, now, 5001, h.seq + 1, ACK, 8192, None, &[]);
        }
        assert!((100..=101).contains(&c.rto_ms), "never under the least: {}", c.rto_ms);
        // A way that suddenly takes longer is given the time.
        c.write(b"x");
        let (h, ..) = next(&mut c, now, &mut out).unwrap();
        from_peer(&mut c, now + 99, 5001, h.seq + 1, ACK, 8192, None, &[]);
        assert!(c.rto_ms > 100);
        // What was sent twice measures nothing (Karn).
        let before = c.pace.trip;
        c.write(b"x");
        let (h, ..) = next(&mut c, now, &mut out).unwrap();
        next(&mut c, now + 1000, &mut out).unwrap();
        from_peer(&mut c, now + 1001, 5001, h.seq + 1, ACK, 8192, None, &[]);
        assert_eq!(c.pace.trip, before);
    }

    #[test]
    fn a_syn_is_answered_and_its_answer_repeated() {
        let mut out = [0u8; 2048];
        let syn = Segment { source_port: 7000, destination_port: 49152, seq: 5000, ack: 0, flags: SYN, window: 8192, mss: Some(1000), payload: &[] };
        let fresh = |out: &mut [u8; 2048]| {
            let mut c = conn();
            c.answer((LOCAL, 49152), (REMOTE, 7000), 1000, &syn);
            assert_eq!(c.write(b"early"), 0);
            let (h, ..) = next(&mut c, 0, out).unwrap();
            assert_eq!((h.flags, h.seq, h.ack, h.mss), (SYN | ACK, 1000, 5001, Some(LOCAL_MSS)));
            c
        };
        let mut c = fresh(&mut out);
        assert!(next(&mut c, 0, &mut out).is_none());
        c.input(REMOTE, &syn, 5).unwrap();
        assert_eq!(next(&mut c, 5, &mut out).unwrap().0.flags, SYN | ACK, "asked again");
        assert_eq!(next(&mut c, 100, &mut out).unwrap().0.flags, SYN | ACK, "and after a while");
        // Only the ACK for this very SYN confirms it.
        for ack in [1000, 1002] {
            from_peer(&mut c, 101, 5001, ack, ACK, 8192, None, b"no");
            assert_eq!((c.state(), c.received()), (State::SynReceived, &b""[..]));
        }
        while next(&mut c, 101, &mut out).is_some() {}
        from_peer(&mut c, 102, 5001, 1001, ACK, 8192, None, b"hello");
        assert_eq!((c.state(), c.received(), c.mss()), (State::Established, &b"hello"[..], 1000));
        c.write(b"hi");
        assert_eq!(next(&mut c, 102, &mut out).unwrap().1, 2);
        // A peer that is only a name in a packet never confirms.
        let mut c = fresh(&mut out);
        for now in (0..3000).step_by(50) { next(&mut c, now, &mut out); }
        assert_eq!((c.state(), c.ended()), (State::Closed, Some(Ended::TimedOut)));
        let mut c = fresh(&mut out);
        from_peer(&mut c, 1, 5001, 0, RST, 0, None, &[]);
        assert_eq!(c.ended(), Some(Ended::Reset));
    }

    #[test]
    fn ipv6_has_its_own_checksum_and_smaller_segments() {
        let (a, b) = (IpAddr::V6(Ipv6Addr([0x20; 16])), IpAddr::V6(Ipv6Addr([0xfd; 16])));
        let mut c = open((a, 1), (b, 2), 5);
        let mut out = [0u8; 2048];
        let length = c.output(0, &mut out).unwrap().unwrap();
        assert_eq!(Segment::parse(&out[..length], a, b).unwrap().mss, Some(1440));
        assert_eq!(Segment::parse(&out[..length], a, a), Err(Error::BadChecksum));
        // The words of RFC 8200 section 8.1, summed by hand.
        let sum = |bytes: &[u8]| bytes.chunks(2).map(|w| u32::from(w[0]) << 8 | u32::from(*w.get(1).unwrap_or(&0))).sum::<u32>();
        let total = sum(&[0x20; 16]) + sum(&[0xfd; 16]) + length as u32 + 6 + sum(&out[..length]);
        assert_eq!((total & 0xffff) + (total >> 16), 0xffff);
    }

    /// Two connections over a network that loses, repeats and reorders.
    #[test]
    fn everything_arrives_once_and_in_order_over_a_bad_network() {
        type Big = Connection<[u8; 20_000], [u8; 16_000]>;
        for seed in 1..=60u64 {
            let mut state = seed;
            let mut draw = || {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state >> 8
            };
            let timing = Timing { rto_ms: 1000, min_rto_ms: 200, max_rto_ms: 4000, retries: 12, time_wait_ms: 120_000 };
            let new = |a, b, iss| Box::new(Big::open(a, b, iss, timing, [0; 20_000], [0; 16_000]));
            let (left, right) = ((LOCAL, 1), (REMOTE, 2));
            let mut ends = [new(left, right, u32::MAX - 3000), new(right, left, 0)];
            let bad = seed % 6 * 4;
            let mut wire: Vec<(u64, usize, Vec<u8>)> = vec![];
            let data: Vec<Vec<u8>> = (0..2).map(|_| (0..120_000).map(|_| draw() as u8).collect()).collect();
            let (mut wrote, mut got) = ([0; 2], [Vec::<u8>::new(), Vec::new()]);
            let (mut now, mut listening) = (0, true);
            while ends.iter().any(|c| !matches!(c.state(), State::Closed | State::TimeWait)) || listening {
                now += 5;
                assert!(now < 3_000_000, "seed {seed} never ended: {:?}", got.each_ref().map(Vec::len));
                let mut out = [0; 2048];
                for at in 0..2 {
                    if at == 1 && listening { continue }
                    let c = &mut ends[at];
                    wrote[at] += c.write(&data[at][wrote[at]..]);
                    if wrote[at] == data[at].len() { c.close() }
                    let mut some = [0; 3000];
                    let n = (draw() % 3000) as usize;
                    let n = c.read(&mut some[..n]);
                    got[at].extend(&some[..n]);
                    while let Some(n) = c.output(now, &mut out).unwrap() {
                        for _ in 0..1 + u64::from(draw() % 100 < bad / 4) {
                            if draw() % 100 >= bad { wire.push((now + 20 + draw() % (1 + bad * 3), 1 - at, out[..n].to_vec())) }
                        }
                    }
                }
                let due: Vec<_> = wire.extract_if(.., |w| w.0 <= now).collect();
                for (_, to, bytes) in due {
                    let (own, other) = if to == 0 { (LOCAL, REMOTE) } else { (REMOTE, LOCAL) };
                    let segment = Segment::parse(&bytes, other, own).unwrap();
                    if to == 1 && listening {
                        if segment.flags == SYN { ends[1].answer(right, left, u32::MAX - 100_000, &segment); listening = false }
                    } else {
                        ends[to].input(other, &segment, now).unwrap();
                    }
                }
            }
            for at in 0..2 {
                let mut rest = vec![0; 16_000];
                let n = ends[at].read(&mut rest);
                got[at].extend(&rest[..n]);
                assert_eq!(ends[at].ended(), None, "seed {seed}");
                assert!(got[at] == data[1 - at], "seed {seed}: {} bytes", got[at].len());
            }
            if bad == 0 { assert_eq!(ends[0].retransmitted + ends[1].retransmitted, 0, "nothing was lost"); }
        }
    }

    #[test]
    fn sequence_numbers_wrap() {
        assert!(before(u32::MAX, 0) && !before(0, u32::MAX) && !before(5, 5));
        let mut c = open((LOCAL, 49152), (REMOTE, 7000), u32::MAX - 1);
        let mut out = [0u8; 2048];
        next(&mut c, 0, &mut out).unwrap();
        from_peer(&mut c, 1, u32::MAX, u32::MAX, SYN | ACK, 8192, None, &[]);
        assert_eq!(c.state(), State::Established);
        c.write(&[9; 10]);
        // The data carries the handshake's ACK.
        let (d, n, _) = next(&mut c, 1, &mut out).unwrap();
        assert_eq!((d.seq, d.ack, n), (u32::MAX, 0, 10));
        from_peer(&mut c, 2, 0, 9, ACK, 8192, None, &[]);
        assert_eq!(c.unacknowledged(), 0);
    }
}
