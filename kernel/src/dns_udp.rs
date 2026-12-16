//! One DNS A/IN exchange over IPv4/UDP. No allocation, socket table,
//! clock, retransmission scheduler, or hardware access. The caller chooses
//! a fresh unpredictable ID and source port, provides the route/next hop,
//! and owns the transaction lifetime. Endpoint matching is not authentication.
#![cfg_attr(not(test), allow(dead_code))]

#[cfg(test)]
#[path = "net.rs"]
mod net;
#[cfg(test)]
#[path = "dns.rs"]
mod dns;

#[cfg(not(test))]
use crate::{dns, net};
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
}
