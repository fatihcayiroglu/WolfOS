//! TCP: segments, and one connection that WolfOS opens (ADR-0386).
//!
//! Like `net`, this module reads and writes caller-owned buffers, touches
//! no hardware and allocates nothing: a driver hands `Connection::input` a
//! segment from a received IPv4 packet and sends whatever segment
//! `Connection::output` writes. The header layout, the flags, the MSS
//! option and the state machine follow RFC 9293 (sections 3.1, 3.2, 3.3.2
//! and 3.10); retransmission timing follows RFC 6298 in outline.
//!
//! The connection is the active side only: it sends SYN, never listens. It
//! keeps every byte it sends until the peer acknowledges it, sends as many
//! segments as the peer's window and its own MSS allow, and on a timeout
//! sends again from the oldest unacknowledged byte, doubling the timeout
//! each time, until it gives up; a peer whose window stays closed is asked
//! about it for as long as it answers. Data is taken in order only: a segment
//! that does not start at the next expected byte is answered with an ACK
//! for that byte and dropped. A reset is accepted only at the next expected
//! sequence number (RFC 5961 section 3); a SYN on an open connection is
//! answered with an ACK and dropped.
//!
//! Not yet: listening, simultaneous open, urgent data, window scaling,
//! selective acknowledgement, timestamps, congestion control, out-of-order
//! reassembly.

#[cfg(test)]
#[path = "net.rs"]
mod net;

use crate::net::{Ipv4Addr, PROTO_TCP, checksum};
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

/// The pseudo-header TCP's checksum covers (RFC 9293 section 3.1).
fn pseudo(source: Ipv4Addr, destination: Ipv4Addr, length: usize) -> [u8; 12] {
    let mut out = [0u8; 12];
    out[..4].copy_from_slice(&source.0);
    out[4..8].copy_from_slice(&destination.0);
    out[9] = PROTO_TCP;
    out[10..12].copy_from_slice(&(length as u16).to_be_bytes());
    out
}

impl<'a> Segment<'a> {
    /// Reads a TCP segment that must have a header length within the
    /// segment, well-formed options and a correct checksum.
    pub fn parse(bytes: &'a [u8], source: Ipv4Addr, destination: Ipv4Addr) -> Result<Self, Error> {
        if bytes.len() < HEADER || bytes.len() > usize::from(u16::MAX) {
            return Err(Error::Truncated);
        }
        let header = usize::from(bytes[12] >> 4) * 4;
        if header < HEADER || header > bytes.len() {
            return Err(Error::Truncated);
        }
        if checksum(&[&pseudo(source, destination, bytes.len()), bytes]) != 0 {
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
pub fn write_segment(out: &mut [u8], header: &Header, payload: &[u8], source: Ipv4Addr, destination: Ipv4Addr) -> Result<usize, Error> {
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
    let sum = checksum(&[&pseudo(source, destination, length), &out[..length]]);
    out[16..18].copy_from_slice(&sum.to_be_bytes());
    Ok(length)
}

/// `a` comes before `b` in sequence space (RFC 9293 section 3.4).
const fn before(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) < 0
}

/// The connection's state (RFC 9293 section 3.3.2). LISTEN and SYN-RECEIVED
/// do not occur on the active side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Closed,
    SynSent,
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

/// Timing, in milliseconds. RFC 6298 starts the timeout at 1 second and
/// RFC 9293 makes TIME-WAIT 2 MSL; each user chooses for its own link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    /// The first retransmission timeout (RFC 6298 says 1 second).
    pub rto_ms: u64,
    /// The longest timeout after doubling.
    pub max_rto_ms: u64,
    /// Sends of the same data before the connection gives up.
    pub retries: u32,
    /// How long TIME-WAIT lasts (2 MSL).
    pub time_wait_ms: u64,
}


/// One connection this host opens, sending from an `S`-byte buffer and
/// receiving into an `R`-byte one.
#[cfg_attr(test, derive(Debug))]
pub struct Connection<const S: usize, const R: usize> {
    state: State,
    ended: Option<Ended>,
    local: (Ipv4Addr, u16),
    remote: (Ipv4Addr, u16),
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
    /// Bytes from `una` on (not counting SYN), sent or not.
    send: [u8; S],
    send_len: usize,
    close_requested: bool,
    recv: [u8; R],
    recv_len: usize,
    ack_pending: bool,
    timing: Timing,
    rto_ms: u64,
    retransmit_at: Option<u64>,
    retries: u32,
    time_wait_until: u64,
    /// Segments sent again after a timeout.
    pub retransmitted: u32,
    /// Segments taken and segments dropped as out of order or stale.
    pub accepted: u32,
    pub dropped: u32,
}

impl<const S: usize, const R: usize> Connection<S, R> {
    /// A connection from `local` to `remote` starting at sequence number
    /// `iss`, which the caller draws at random (RFC 9293 section 3.4.1). It
    /// sends SYN at its first `output`.
    pub const fn open(local: (Ipv4Addr, u16), remote: (Ipv4Addr, u16), iss: u32, timing: Timing) -> Self {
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
            send: [0; S],
            send_len: 0,
            close_requested: false,
            recv: [0; R],
            recv_len: 0,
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

    /// `open` in place: a connection is too large to copy on a kernel stack.
    #[cfg(any(test, net_stack))]
    pub fn reopen(&mut self, local: (Ipv4Addr, u16), remote: (Ipv4Addr, u16), iss: u32) {
        // Every field is named, so that a new one cannot be forgotten here.
        let Self {
            state, ended, local: own, remote: peer, iss: first, una, nxt, high, window, probing, announced, mss, rcv_nxt, send: _, send_len,
            close_requested, recv: _, recv_len, ack_pending, timing, rto_ms, retransmit_at, retries, time_wait_until,
            retransmitted, accepted, dropped,
        } = self;
        (*state, *ended, *own, *peer) = (State::SynSent, None, local, remote);
        (*first, *una, *nxt, *high) = (iss, iss, iss, iss);
        (*window, *mss, *rcv_nxt, *send_len, *recv_len) = (0, DEFAULT_MSS, 0, 0, 0);
        (*close_requested, *ack_pending, *probing, *announced) = (false, false, false, 0);
        *rto_ms = timing.rto_ms;
        (*retransmit_at, *retries, *time_wait_until) = (None, 0, 0);
        (*retransmitted, *accepted, *dropped) = (0, 0, 0);
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn ended(&self) -> Option<Ended> {
        self.ended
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
        let n = data.len().min(S - self.send_len);
        self.send[self.send_len..self.send_len + n].copy_from_slice(&data[..n]);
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
        let n = out.len().min(self.recv_len);
        out[..n].copy_from_slice(&self.received()[..n]);
        self.consume(n);
        n
    }

    /// The received bytes not taken yet, oldest first.
    pub fn received(&self) -> &[u8] {
        &self.recv[..self.recv_len]
    }

    /// Give up the first `n` of `received`.
    pub fn consume(&mut self, n: usize) {
        self.recv.copy_within(n..self.recv_len, 0);
        self.recv_len -= n;
        // Told once it has grown by a segment or half the buffer (RFC 9293
        // section 3.8.6.2.2): a peer that waits for room for a whole segment
        // would otherwise never hear of it.
        let end = self.rcv_nxt.wrapping_add(self.advertised().into());
        let grown = end.wrapping_sub(self.announced) as usize;
        self.ack_pending |= n > 0 && self.synchronized() && grown >= usize::from(self.mss).min(R / 2);
    }

    /// Send FIN once every written byte has been sent.
    pub fn close(&mut self) {
        self.close_requested = true;
    }

    fn synchronized(&self) -> bool {
        !matches!(self.state, State::Closed | State::SynSent)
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
        (R - self.recv_len).min(usize::from(u16::MAX)) as u16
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
        if self.state == State::SynSent {
            if self.nxt != self.iss {
                return Ok(None);
            }
            let length = write_segment(out, &header(SYN, self.iss, 0, Some(LOCAL_MSS)), &[], self.local.0, self.remote.0)?;
            self.nxt = self.iss.wrapping_add(1);
            self.high = self.nxt;
            self.arm(now_ms);
            return Ok(Some(length));
        }
        let ack = self.rcv_nxt;
        let announced = ack.wrapping_add(window.into());
        // Data, as far as the peer's window and the MSS allow.
        let start = self.data_start();
        let sent = self.nxt.wrapping_sub(start) as usize;
        let in_flight = self.nxt.wrapping_sub(self.una);
        let room = self.window.saturating_sub(in_flight) as usize;
        let data_end = start.wrapping_add(self.send_len as u32);
        let unsent = if before(self.nxt, data_end) { self.send_len - sent } else { 0 };
        let mut n = unsent.min(room).min(usize::from(self.mss));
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
            let length = write_segment(out, &header(flags, self.nxt, ack, None), &self.send[sent..sent + n], self.local.0, self.remote.0)?;
            self.nxt = self.nxt.wrapping_add(n as u32);
            if before(self.high, self.nxt) {
                self.high = self.nxt;
            }
            self.ack_pending = false;
            self.announced = announced;
            self.arm(now_ms);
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
            self.ack_pending = false;
            self.announced = announced;
            self.arm(now_ms);
            return Ok(Some(length));
        }
        if self.ack_pending {
            self.ack_pending = false;
            self.announced = announced;
            let length = write_segment(out, &header(ACK, self.nxt, ack, None), &[], self.local.0, self.remote.0)?;
            return Ok(Some(length));
        }
        Ok(None)
    }

    /// Take one segment received from `from`.
    pub fn input(&mut self, from: Ipv4Addr, segment: &Segment, now_ms: u64) -> Result<(), Error> {
        if from != self.remote.0 || segment.source_port != self.remote.1 || segment.destination_port != self.local.1 {
            return Err(Error::NotOurs);
        }
        match self.state {
            State::Closed => Ok(()),
            State::SynSent => {
                self.syn_sent(segment);
                Ok(())
            }
            _ => {
                self.synchronized_input(segment, now_ms);
                Ok(())
            }
        }
    }

    fn syn_sent(&mut self, segment: &Segment) {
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
        self.rcv_nxt = segment.seq.wrapping_add(1);
        self.una = segment.ack;
        self.window = u32::from(segment.window);
        self.mss = segment.mss.unwrap_or(DEFAULT_MSS).min(LOCAL_MSS);
        self.state = State::Established;
        self.retransmit_at = None;
        self.retries = 0;
        self.rto_ms = self.timing.rto_ms;
        self.ack_pending = true;
        self.accepted += 1;
    }

    fn synchronized_input(&mut self, segment: &Segment, now_ms: u64) {
        // In order only.
        if segment.seq != self.rcv_nxt {
            self.dropped += 1;
            if segment.flags & RST == 0 {
                self.ack_pending = true;
            }
            return;
        }
        if segment.flags & RST != 0 {
            self.end(Ended::Reset);
            return;
        }
        if segment.flags & SYN != 0 {
            // RFC 5961 section 4: a challenge ACK, never a reset of our own.
            self.dropped += 1;
            self.ack_pending = true;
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
        self.accepted += 1;
        if before(self.una, segment.ack) {
            let start = self.data_start();
            let acked_data = (segment.ack.wrapping_sub(start) as usize).min(self.send_len);
            self.send.copy_within(acked_data..self.send_len, 0);
            self.send_len -= acked_data;
            self.una = segment.ack;
            if before(self.nxt, self.una) {
                self.nxt = self.una;
            }
            self.retries = 0;
            self.rto_ms = self.timing.rto_ms;
            self.retransmit_at = if self.una == self.high { None } else { Some(now_ms + self.rto_ms) };
        }
        self.window = u32::from(segment.window);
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
        let fin_acked = self.fin_sent() && self.una == self.high;
        match self.state {
            State::FinWait1 if fin_acked => self.state = State::FinWait2,
            State::Closing if fin_acked => self.enter_time_wait(now_ms),
            State::LastAck if fin_acked => {
                self.state = State::Closed;
                return;
            }
            _ => {}
        }
        if !segment.payload.is_empty() {
            if matches!(self.state, State::Established | State::FinWait1 | State::FinWait2) {
                let n = segment.payload.len().min(R - self.recv_len);
                self.recv[self.recv_len..self.recv_len + n].copy_from_slice(&segment.payload[..n]);
                self.recv_len += n;
                self.rcv_nxt = self.rcv_nxt.wrapping_add(n as u32);
                if n < segment.payload.len() {
                    // Past our window: the rest comes again.
                    self.ack_pending = true;
                    return;
                }
            }
            self.ack_pending = true;
        }
        if segment.flags & FIN != 0 {
            self.rcv_nxt = self.rcv_nxt.wrapping_add(1);
            self.ack_pending = true;
            match self.state {
                State::Established => self.state = State::CloseWait,
                State::FinWait1 => {
                    if fin_acked {
                        self.enter_time_wait(now_ms);
                    } else {
                        self.state = State::Closing;
                    }
                }
                State::FinWait2 => self.enter_time_wait(now_ms),
                _ => {}
            }
        }
    }

    fn enter_time_wait(&mut self, now_ms: u64) {
        self.state = State::TimeWait;
        self.retransmit_at = None;
        self.time_wait_until = now_ms + self.timing.time_wait_ms;
    }

    /// Whether `output` has anything to send at `now_ms`.
    pub fn wants_output(&self, now_ms: u64) -> bool {
        self.ack_pending
            || self.retransmit_at.is_some_and(|at| now_ms >= at)
            || (self.state == State::SynSent && self.nxt == self.iss)
            || (self.synchronized() && self.send_len > self.nxt.wrapping_sub(self.data_start()) as usize)
            || (self.close_requested && matches!(self.state, State::Established | State::CloseWait))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL: Ipv4Addr = Ipv4Addr([10, 0, 2, 15]);
    const REMOTE: Ipv4Addr = Ipv4Addr([10, 0, 2, 2]);
    const T: Timing = Timing { rto_ms: 100, max_rto_ms: 400, retries: 3, time_wait_ms: 1000 };

    type Conn = Connection<4096, 2048>;

    fn conn() -> Conn {
        Conn::open((LOCAL, 49152), (REMOTE, 7000), 1000, T)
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
        let other = ((LOCAL, 50000), (Ipv4Addr([1, 2, 3, 4]), 80));
        used.reopen(other.0, other.1, 77);
        let fresh = Conn::open(other.0, other.1, 77, T);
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
            let sum = checksum(&[&pseudo(LOCAL, REMOTE, total), &buf[..total]]);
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
        // 500 bytes of window left.
        let (d, nd, _) = next(&mut c, 2, &mut out).unwrap();
        assert_eq!((d.seq, nd), (3001, 500));
        assert!(next(&mut c, 2, &mut out).is_none());
        // The peer takes the first 2000 and opens its window again.
        from_peer(&mut c, 3, 5001, 3001, ACK, 2500, None, &[]);
        assert_eq!(c.unacknowledged(), 1000);
        let (e, ne, pe) = next(&mut c, 3, &mut out).unwrap();
        assert_eq!((e.seq, ne, e.flags), (3501, 500, ACK | PSH));
        assert_eq!(pe[..ne], data[2500..]);
        from_peer(&mut c, 4, 5001, 4001, ACK, 2500, None, &[]);
        assert_eq!(c.unacknowledged(), 0);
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
        // Out of order: dropped, and our ACK names what we wait for.
        from_peer(&mut c, 2, 5013, 1001, ACK, 8192, None, b"later");
        let (h, ..) = next(&mut c, 2, &mut out).unwrap();
        assert_eq!((h.flags, h.ack), (ACK, 5007));
        from_peer(&mut c, 3, 5007, 1001, ACK, 8192, None, b"world!");
        // A repeat of what we already have is dropped and acknowledged.
        from_peer(&mut c, 3, 5001, 1001, ACK, 8192, None, b"hello ");
        let (h, ..) = next(&mut c, 3, &mut out).unwrap();
        assert_eq!(h.ack, 5013);
        let mut got = [0u8; 32];
        let n = c.read(&mut got);
        assert_eq!(&got[..n], b"hello world!");
        assert_eq!((c.accepted, c.dropped), (3, 2));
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
    fn sequence_numbers_wrap() {
        assert!(before(u32::MAX, 0) && !before(0, u32::MAX) && !before(5, 5));
        let mut c = Conn::open((LOCAL, 49152), (REMOTE, 7000), u32::MAX - 1, T);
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
