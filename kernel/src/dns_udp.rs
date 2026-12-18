//! One DNS A/IN exchange over IPv4/UDP. No allocation, socket table,
//! clock, retransmission scheduler, or hardware access. The caller chooses
//! a fresh unpredictable ID and source port, provides the route/next hop,
//! and owns the transaction lifetime. Endpoint matching is not authentication.
#![cfg_attr(not(test), allow(dead_code))]

#[cfg(test)]
#[path = "net.rs"]
mod net;
#[cfg(test)]
#[path = "dns_wire.rs"]
mod dns;

#[cfg(not(test))]
use crate::{dns_wire as dns, net};
use net::{Ipv4, Ipv4Addr, Udp, IPV4_HEADER, UDP_HEADER, PROTO_UDP};

pub const DNS_PORT: u16 = 53;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidEndpoint,
    NotPending,
    Finished,
    Mismatch,
    NoRoom,
    BadDatagram,
    Net(net::Error),
    Dns(dns::Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State { Ready, Pending, Finished }

pub struct Exchange {
    query: dns::Query,
    local: Ipv4Addr,
    server: Ipv4Addr,
    port: u16,
    server_port: u16,
    state: State,
}

fn usable(ip: Ipv4Addr) -> bool {
    ip.0[0] != 0 && ip.0[0] != 127 && ip.0[0] < 224
}

impl Exchange {
    pub fn new(local: Ipv4Addr, server: Ipv4Addr, port: u16, id: u16, hostname: &str) -> Result<Self, Error> {
        if !usable(local) || !usable(server) || local == server || port < 1024 {
            return Err(Error::InvalidEndpoint);
        }
        Ok(Self {
            query: dns::Query::new(id, hostname).map_err(Error::Dns)?,
            local, server, port, server_port: DNS_PORT, state: State::Ready,
        })
    }

    /// QEMU fixture only: use an unprivileged loopback-forwarded test port.
    /// Normal DNS exchanges always use port 53.
    #[cfg(all(not(test), feature = "virtio-net-smoke"))]
    pub(crate) fn for_smoke(local: Ipv4Addr, server: Ipv4Addr, port: u16, server_port: u16,
                            id: u16, hostname: &str) -> Result<Self, Error> {
        if server_port < 1024 {
            return Err(Error::InvalidEndpoint);
        }
        let mut exchange = Self::new(local, server, port, id, hostname)?;
        exchange.server_port = server_port;
        Ok(exchange)
    }

    /// Write the complete IPv4 packet, or retransmit the same question.
    /// A too-small output leaves both the buffer and state unchanged.
    pub fn write(&mut self, identification: u16, out: &mut [u8]) -> Result<usize, Error> {
        if self.state == State::Finished {
            return Err(Error::Finished);
        }
        let mut payload = [0; dns::MAX_MESSAGE];
        let n = self.query.write(&mut payload).map_err(Error::Dns)?;
        let start = IPV4_HEADER + UDP_HEADER;
        let len = start + n;
        if out.len() < len {
            return Err(Error::NoRoom);
        }
        out[start..len].copy_from_slice(&payload[..n]);
        let udp_len = net::write_udp(&mut out[IPV4_HEADER..len], self.local, self.server,
                                     self.port, self.server_port, n).map_err(Error::Net)?;
        let written = net::write_ipv4(&mut out[..len], self.local, self.server,
                                      PROTO_UDP, identification, udp_len).map_err(Error::Net)?;
        self.state = State::Pending;
        Ok(written)
    }

    /// Accept only a complete checksummed UDP datagram from the selected
    /// server and port to this local address and port. Failed matches and
    /// malformed replies leave the exchange pending. A successful answer
    /// consumes it; subsequent packets cannot complete it again.
    /// IPv4 permits a zero UDP checksum, but this client refuses it.
    pub fn receive(&mut self, packet: &[u8]) -> Result<dns::Answer, Error> {
        match self.state {
            State::Ready => return Err(Error::NotPending),
            State::Finished => return Err(Error::Finished),
            State::Pending => {}
        }
        let ip = Ipv4::parse(packet).map_err(Error::Net)?;
        if ip.source != self.server || ip.destination != self.local || ip.protocol != PROTO_UDP {
            return Err(Error::Mismatch);
        }
        let udp = Udp::parse(ip.payload, ip.source, ip.destination).map_err(Error::Net)?;
        if udp.source_port != self.server_port || udp.destination_port != self.port {
            return Err(Error::Mismatch);
        }
        if ip.payload[6..8] == [0, 0] || udp.data.len() + UDP_HEADER != ip.payload.len() {
            return Err(Error::BadDatagram);
        }
        let answer = self.query.parse_response(udp.data).map_err(Error::Dns)?;
        self.state = State::Finished;
        Ok(answer)
    }
}


/// Caller-clock lifecycle for an exclusive DNS exchange. All times are
/// monotonic ticks in the same caller-defined unit. Counts successful packet
/// encodings, not confirmed device transmissions. The caller must schedule
/// polling, transmit the returned packet, and retire the endpoint before reuse.
/// No entropy, hardware timer, transport queue or DNS authentication is provided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress { Ready, Waiting, RetryDue, Completed, TimedOut, Cancelled }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimedError {
    InvalidPolicy,
    ClockRegression,
    NotDue,
    Completed,
    TimedOut,
    Cancelled,
    Exchange(Error),
}

pub struct TimedExchange {
    exchange: Exchange,
    interval: u64,
    max_attempts: u8,
    attempts: u8,
    last_now: u64,
    retry_at: u64,
    expires_at: u64,
    terminal: Option<Progress>,
}

impl TimedExchange {
    /// Start a bounded lifetime at now. Late polling cannot extend the
    /// absolute deadline. Only a fresh, never-encoded exchange is accepted.
    pub fn new(exchange: Exchange, now: u64, interval: u64,
               max_attempts: u8) -> Result<Self, TimedError> {
        if interval == 0 || max_attempts == 0 || exchange.state != State::Ready {
            return Err(TimedError::InvalidPolicy);
        }
        let lifetime = interval.checked_mul(u64::from(max_attempts))
            .ok_or(TimedError::InvalidPolicy)?;
        let expires_at = now.checked_add(lifetime).ok_or(TimedError::InvalidPolicy)?;
        Ok(Self { exchange, interval, max_attempts, attempts: 0, last_now: now,
                  retry_at: now, expires_at, terminal: None })
    }

    pub fn attempts(&self) -> u8 { self.attempts }

    /// Observe the caller's clock and expire at the exact deadline, including
    /// when a final attempt has already had its entire response window.
    pub fn poll(&mut self, now: u64) -> Result<Progress, TimedError> {
        if now < self.last_now {
            return Err(TimedError::ClockRegression);
        }
        self.last_now = now;
        if let Some(state) = self.terminal {
            return Ok(state);
        }
        if now >= self.expires_at ||
            (self.attempts == self.max_attempts && now >= self.retry_at) {
            self.terminal = Some(Progress::TimedOut);
            return Ok(Progress::TimedOut);
        }
        if self.attempts == 0 {
            Ok(Progress::Ready)
        } else if now >= self.retry_at {
            Ok(Progress::RetryDue)
        } else {
            Ok(Progress::Waiting)
        }
    }

    /// Encode at most one packet per retry window. An encoding failure
    /// consumes no attempt and cannot postpone the absolute deadline.
    pub fn write_at(&mut self, now: u64, identification: u16,
                    out: &mut [u8]) -> Result<usize, TimedError> {
        match self.poll(now)? {
            Progress::Ready | Progress::RetryDue => {},
            Progress::Waiting => return Err(TimedError::NotDue),
            Progress::Completed => return Err(TimedError::Completed),
            Progress::TimedOut => return Err(TimedError::TimedOut),
            Progress::Cancelled => return Err(TimedError::Cancelled),
        }
        let n = self.exchange.write(identification, out).map_err(TimedError::Exchange)?;
        self.attempts += 1;
        self.retry_at = now.saturating_add(self.interval).min(self.expires_at);
        Ok(n)
    }

    /// Accept a matching reply only during the live transaction. A reply
    /// at or beyond expiration cannot revive an expired exchange.
    pub fn receive_at(&mut self, now: u64, packet: &[u8])
        -> Result<dns::Answer, TimedError> {
        match self.poll(now)? {
            Progress::Ready => return Err(TimedError::Exchange(Error::NotPending)),
            Progress::Waiting | Progress::RetryDue => {},
            Progress::Completed => return Err(TimedError::Completed),
            Progress::TimedOut => return Err(TimedError::TimedOut),
            Progress::Cancelled => return Err(TimedError::Cancelled),
        }
        let answer = self.exchange.receive(packet).map_err(TimedError::Exchange)?;
        self.terminal = Some(Progress::Completed);
        Ok(answer)
    }

    /// Cancel only a live exchange; preserve any existing terminal outcome.
    pub fn cancel(&mut self, now: u64) -> Result<Progress, TimedError> {
        match self.poll(now)? {
            Progress::Ready | Progress::Waiting | Progress::RetryDue => {
                self.terminal = Some(Progress::Cancelled);
                Ok(Progress::Cancelled)
            }
            state => Ok(state),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const LOCAL: Ipv4Addr = Ipv4Addr([10, 0, 2, 15]);
    const SERVER: Ipv4Addr = Ipv4Addr([10, 0, 2, 3]);
    const PORT: u16 = 53001;

    fn exchange() -> Exchange {
        Exchange::new(LOCAL, SERVER, PORT, 0x1234, "example.com").unwrap()
    }

    fn response_data() -> Vec<u8> {
        let mut data = [0; dns::MAX_MESSAGE];
        let len = dns::Query::new(0x1234, "example.com").unwrap().write(&mut data).unwrap();
        let mut reply = data[..len].to_vec();
        reply[2..4].copy_from_slice(&[0x81, 0x80]);
        reply[7] = 1;
        reply.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 192, 0, 2, 7]);
        reply
    }

    fn packet(data: &[u8], source: Ipv4Addr, dest: Ipv4Addr, sport: u16, dport: u16) -> Vec<u8> {
        let start = IPV4_HEADER + UDP_HEADER;
        let mut packet = vec![0; start + data.len()];
        packet[start..].copy_from_slice(data);
        let n = net::write_udp(&mut packet[IPV4_HEADER..], source, dest, sport, dport, data.len()).unwrap();
        net::write_ipv4(&mut packet, source, dest, PROTO_UDP, 1, n).unwrap();
        packet
    }

    fn pending() -> Exchange {
        let mut e = exchange();
        e.write(1, &mut [0; 600]).unwrap();
        e
    }

    #[test]
    fn refuses_invalid_endpoints() {
        for bad in [Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST, Ipv4Addr([224, 1, 2, 3]), Ipv4Addr([127, 0, 0, 1])] {
            assert!(matches!(Exchange::new(bad, SERVER, PORT, 1, "a"), Err(Error::InvalidEndpoint)));
            assert!(matches!(Exchange::new(LOCAL, bad, PORT, 1, "a"), Err(Error::InvalidEndpoint)));
        }
        assert!(matches!(Exchange::new(LOCAL, LOCAL, PORT, 1, "a"), Err(Error::InvalidEndpoint)));
        assert!(matches!(Exchange::new(LOCAL, SERVER, 53, 1, "a"), Err(Error::InvalidEndpoint)));
    }

    #[test]
    fn outgoing_packet_and_retry_have_correct_endpoints() {
        let mut e = exchange();
        let mut out = [0xa5; 600];
        assert_eq!(e.write(1, &mut out[..10]), Err(Error::NoRoom));
        assert!(out.iter().all(|&b| b == 0xa5));
        assert_eq!(e.receive(&[]), Err(Error::NotPending));
        for id in [1, 2] {
            let n = e.write(id, &mut out).unwrap();
            let ip = Ipv4::parse(&out[..n]).unwrap();
            assert_eq!((ip.source, ip.destination, ip.protocol, ip.identification), (LOCAL, SERVER, PROTO_UDP, id));
            let udp = Udp::parse(ip.payload, LOCAL, SERVER).unwrap();
            assert_eq!((udp.source_port, udp.destination_port), (PORT, DNS_PORT));
            assert_eq!(udp.data, b"\x12\x34\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x07example\x03com\x00\x00\x01\x00\x01");
            assert_ne!(ip.payload[6..8], [0, 0]);
            assert_eq!(out[n], 0xa5);
        }
    }

    #[test]
    fn wrong_endpoints_do_not_consume_transaction() {
        let mut e = pending();
        let data = response_data();
        let other = Ipv4Addr([10, 0, 2, 99]);
        for (source, dest, sport, dport) in [(other, LOCAL, 53, PORT), (SERVER, other, 53, PORT),
                                            (SERVER, LOCAL, 54, PORT), (SERVER, LOCAL, 53, PORT + 1)] {
            assert_eq!(e.receive(&packet(&data, source, dest, sport, dport)), Err(Error::Mismatch));
        }
        assert_eq!(e.receive(&packet(&data, SERVER, LOCAL, 53, PORT)),
                   Ok(dns::Answer { address: [192, 0, 2, 7], ttl: 60 }));
    }

    #[test]
    fn wrong_id_and_corruption_leave_exchange_pending() {
        let mut e = pending();
        let mut data = response_data();
        data[0] ^= 1;
        assert_eq!(e.receive(&packet(&data, SERVER, LOCAL, 53, PORT)), Err(Error::Dns(dns::Error::Mismatch)));
        let mut p = packet(&response_data(), SERVER, LOCAL, 53, PORT);
        let last = p.len() - 1;
        p[last] ^= 1;
        assert_eq!(e.receive(&p), Err(Error::Net(net::Error::BadChecksum)));
        assert!(e.receive(&packet(&response_data(), SERVER, LOCAL, 53, PORT)).is_ok());
    }

    #[test]
    fn rejects_zero_checksum_and_extra_udp_payload() {
        let mut e = pending();
        let data = response_data();
        let mut p = packet(&data, SERVER, LOCAL, 53, PORT);
        p[IPV4_HEADER + 6..IPV4_HEADER + 8].fill(0);
        assert_eq!(e.receive(&p), Err(Error::BadDatagram));
        let mut p = packet(&data, SERVER, LOCAL, 53, PORT);
        p.push(0);
        net::write_ipv4(&mut p, SERVER, LOCAL, PROTO_UDP, 1, UDP_HEADER + data.len() + 1).unwrap();
        assert_eq!(e.receive(&p), Err(Error::BadDatagram));
        assert!(e.receive(&packet(&data, SERVER, LOCAL, 53, PORT)).is_ok());
    }

    #[test]
    fn a_valid_answer_consumes_the_exchange() {
        let mut e = exchange();
        let p = packet(&response_data(), SERVER, LOCAL, 53, PORT);
        assert_eq!(e.receive(&p), Err(Error::NotPending));
        e.write(1, &mut [0; 600]).unwrap();
        assert!(e.receive(&p).is_ok());
        assert_eq!(e.receive(&p), Err(Error::Finished));
        assert_eq!(e.write(2, &mut [0; 600]), Err(Error::Finished));
    }

    fn timed() -> TimedExchange {
        TimedExchange::new(exchange(), 100, 10, 3).unwrap()
    }

    #[test]
    fn timed_policy_rejects_invalid_and_overflowing_lifetimes() {
        for (now, interval, max) in [(0, 0, 1), (0, 1, 0),
                                     (0, u64::MAX, 2), (u64::MAX, 1, 1)] {
            assert!(matches!(TimedExchange::new(exchange(), now, interval, max),
                             Err(TimedError::InvalidPolicy)));
        }
        assert!(matches!(TimedExchange::new(pending(), 0, 1, 1),
                         Err(TimedError::InvalidPolicy)));
    }

    #[test]
    fn timed_retries_are_bounded_and_preserve_output_when_early() {
        let mut t = timed();
        let mut out = [0xa5; 600];
        assert_eq!(t.poll(100), Ok(Progress::Ready));
        assert_eq!(t.write_at(100, 1, &mut out[..1]), Err(TimedError::Exchange(Error::NoRoom)));
        assert_eq!(t.attempts(), 0);
        assert!(out.iter().all(|&b| b == 0xa5));
        for (now, id) in [(100, 1), (110, 2), (120, 3)] {
            assert!(t.write_at(now, id, &mut out).is_ok());
            assert_eq!(t.attempts(), id as u8);
            let before = out;
            assert_eq!(t.write_at(now + 1, 9, &mut out), Err(TimedError::NotDue));
            assert_eq!(out, before);
        }
        assert_eq!(t.poll(130), Ok(Progress::TimedOut));
        assert_eq!(t.write_at(131, 4, &mut out), Err(TimedError::TimedOut));
        assert_eq!(t.attempts(), 3);
    }

    #[test]
    fn timed_late_poll_cannot_extend_absolute_deadline() {
        let mut t = timed();
        assert!(t.write_at(125, 1, &mut [0; 600]).is_ok());
        assert_eq!(t.poll(129), Ok(Progress::Waiting));
        assert_eq!(t.poll(130), Ok(Progress::TimedOut));
        assert_eq!(t.attempts(), 1);
        let mut never_sent = timed();
        assert_eq!(never_sent.poll(130), Ok(Progress::TimedOut));
    }

    #[test]
    fn timed_reply_is_consumed_or_rejected_at_exact_deadline() {
        let p = packet(&response_data(), SERVER, LOCAL, DNS_PORT, PORT);
        let mut t = timed();
        assert_eq!(t.receive_at(100, &p), Err(TimedError::Exchange(Error::NotPending)));
        t.write_at(100, 1, &mut [0; 600]).unwrap();
        assert_eq!(t.poll(110), Ok(Progress::RetryDue));
        assert!(t.receive_at(110, &p).is_ok());
        assert_eq!(t.poll(130), Ok(Progress::Completed));
        assert_eq!(t.receive_at(130, &p), Err(TimedError::Completed));
        assert_eq!(t.cancel(131), Ok(Progress::Completed));
        let mut expired = timed();
        expired.write_at(100, 1, &mut [0; 600]).unwrap();
        assert_eq!(expired.receive_at(130, &p), Err(TimedError::TimedOut));
        assert_eq!(expired.cancel(131), Ok(Progress::TimedOut));
    }

    #[test]
    fn timed_clock_regression_and_cancellation_are_fail_closed() {
        let mut t = timed();
        t.write_at(100, 1, &mut [0; 600]).unwrap();
        assert_eq!(t.poll(105), Ok(Progress::Waiting));
        let mut out = [0xa5; 600];
        assert_eq!(t.write_at(104, 2, &mut out), Err(TimedError::ClockRegression));
        assert!(out.iter().all(|&b| b == 0xa5));
        assert_eq!(t.cancel(104), Err(TimedError::ClockRegression));
        assert_eq!(t.cancel(105), Ok(Progress::Cancelled));
        let p = packet(&response_data(), SERVER, LOCAL, DNS_PORT, PORT);
        assert_eq!(t.receive_at(106, &p), Err(TimedError::Cancelled));
        assert_eq!(t.write_at(110, 3, &mut out), Err(TimedError::Cancelled));
        assert_eq!(t.poll(130), Ok(Progress::Cancelled));
        assert_eq!(t.attempts(), 1);
    }

    #[test]
    fn timed_bad_reply_does_not_extend_or_consume_transaction() {
        let mut t = timed();
        t.write_at(100, 1, &mut [0; 600]).unwrap();
        let p = packet(&response_data(), SERVER, LOCAL, DNS_PORT + 1, PORT);
        assert_eq!(t.receive_at(109, &p), Err(TimedError::Exchange(Error::Mismatch)));
        assert_eq!(t.poll(110), Ok(Progress::RetryDue));
        assert!(t.write_at(110, 2, &mut [0; 600]).is_ok());
        let good = packet(&response_data(), SERVER, LOCAL, DNS_PORT, PORT);
        assert!(t.receive_at(111, &good).is_ok());
    }
}
