//! The network session the NIC proofs run (ADR-0214, ADR-0428): what WolfOS
//! says over one network interface, whatever device moves its frames.
//!
//! Over any `Nic`, on QEMU's user-mode network: a DHCP lease, its renewal and
//! its rebinding; ARP for the gateway; pings; UDP datagrams, the last of them
//! before any answer is read; a TCP connection that sends 3000 bytes and has
//! them echoed; DNS with retry, timeout and cancellation; and answers to ARP
//! and ping for its own address. With `net_link` the cable is then pulled and
//! put back (ADR-0392). The validators check the packets independently, from
//! QEMU's capture and their own servers' logs.

use crate::dhcp;
use crate::dns;
use crate::dns_udp::{Exchange, Progress, TimedError, TimedExchange};
use crate::entropy;
use crate::hpet_clock;
use crate::net::{self, ArpOp, Ethernet, Handled, Host, Ipv4, Ipv4Addr, Mac};
use crate::serial;
use crate::tcp::{self, Connection};

/// One network device, as the session uses it.
pub trait Nic {
    /// Names the proof in its serial lines.
    const TAG: &'static str;
    /// Send the frame `build` writes, waiting for a buffer if all are with
    /// the device.
    fn send(&mut self, build: impl FnOnce(&mut [u8]) -> Result<usize, net::Error>) -> Result<(), &'static str>;
    /// Copy the oldest received frame, if any, and give its buffer back.
    fn receive(&mut self, frame: &mut [u8; net::ETH_MAX_FRAME]) -> Result<Option<usize>, &'static str>;
    /// Take back finished transmit buffers.
    fn reclaim(&mut self) -> Result<(), &'static str>;
    /// Transmit buffers with the device.
    fn in_flight(&self) -> usize;
    /// Messages the device sent so far; none for a polled one.
    fn messages(&self) -> u64 {
        0
    }
    /// Nothing was there to do since `seen` messages: wait for something to
    /// change. False once `budget` is spent.
    fn idle(&mut self, _seen: u64, budget: &mut u64) -> bool {
        core::hint::spin_loop();
        *budget = budget.saturating_sub(1);
        *budget != 0
    }
    #[cfg(net_link)]
    fn link_up(&self) -> Option<bool>;
}

/// Transmit buffers every `Nic` here has at least.
pub const TX_BUFFERS: usize = 4;

/// QEMU user networking: the guest, its gateway and the gateway's
/// Ethernet address (`refs/libslirp-v4.7.0/slirp.c`, `special_ethaddr`
/// followed by the IPv4 address).
const GUEST_IP: Ipv4Addr = Ipv4Addr([10, 0, 2, 15]);
const GATEWAY_IP: Ipv4Addr = Ipv4Addr([10, 0, 2, 2]);
pub const GATEWAY_MAC: Mac = Mac([0x52, 0x55, 10, 0, 2, 2]);
/// UDP to the gateway goes to the host's loopback
/// (`refs/libslirp-v4.7.0/socket.c`, `sotranslate_out4`).
const ECHO_PORT: u16 = 47011;
const LOCAL_PORT: u16 = 40000;
const PING_ID: u16 = 0x574f;
pub const PINGS: u16 = 4;
/// The link proof's pings: three while the link is down, one after.
#[cfg(net_link)]
pub const LINK_PINGS: u16 = 4;
#[cfg(not(net_link))]
pub const LINK_PINGS: u16 = 0;
const PING_DATA: &[u8] = b"WOLFOS-VIRTIO-NET-PING-0123456789";
/// The length of a ping's frame, and of its answer's.
#[cfg(e1000e)]
pub const PING_FRAME: usize = net::ETH_HEADER + net::IPV4_HEADER + 8 + PING_DATA.len();
const ROUND_TRIPS: usize = 20;
const BATCH: usize = TX_BUFFERS;
const DATAGRAMS: usize = ROUND_TRIPS + BATCH;
const REQUEST_TAG: &[u8] = b"WOLFOS-NET-";
const REPLY_TAG: &[u8] = b"ECHO:";
/// The validator answers DNS queries on this port of the host's loopback,
/// so the answer does not depend on the CI machine's own resolver.
const DIRECT_PORT: u16 = 47054;
const DNS_PORT: u16 = 47053;
/// The resolver's source port is drawn from the dynamic range (RFC 6335,
/// section 6), so an off-path sender has to guess it as well as the id.
const DNS_PORT_LOW: u16 = 49152;
const DNS_PORT_HIGH: u16 = 65535;
const DNS_NAME: &str = "wolfos.test";
/// What the validator's responder gives for `DNS_NAME`: a CNAME to
/// `host.wolfos.test`, and one A record for it.
const DNS_ADDRESS: Ipv4Addr = Ipv4Addr([192, 0, 2, 10]);
const DNS_ALIASES: usize = 1;
/// The validator's TCP echo server, reached through the gateway (ADR-0386).
const TCP_PORT: u16 = 47012;
const TCP_BYTES: usize = 3000;
/// Retransmission timing for a link inside one machine: short, so a lost
/// segment costs little.
const TCP_TIMING: tcp::Timing = tcp::Timing { rto_ms: 200, max_rto_ms: 1600, retries: 4, time_wait_ms: 1000 };
type Tcp = Connection<4096, 4096>;

/// Polls per wait. QEMU answers from its main loop, so the polling CPU
/// only waits for another host thread.
pub const WAIT_SPINS: u64 = 400_000_000 / 64;

/// The kernel's generator, seeded from the CPU's RDSEED, or RDRAND where
/// RDSEED is missing or has no value, through the health checks in
/// `entropy`. The line counts the draws that came from the fallback.
pub fn seed() -> Result<entropy::Generator, &'static str> {
    let cpu = entropy::Cpu::detect().ok_or("entropy_unavailable")?;
    let instruction = cpu.instruction();
    let fallback = cpu.fallback().map_or("none", entropy::Instruction::name);
    let mut source = entropy::Checked::new(cpu);
    let mut random = entropy::Generator::new();
    random.seed_from(&mut source).map_err(|error| match error {
        entropy::Error::Unavailable => "entropy_source_ran_dry",
        _ => "entropy_source_failed",
    })?;
    serial::write_fmt(format_args!(
        "WOLFOS_ENTROPY source={} fallback={} self_test={} seeded_bits={} fallbacks={}\n",
        instruction.name(),
        fallback,
        entropy::SELF_TEST_DRAWS,
        random.credited(),
        source.source().fallbacks(),
    ));
    Ok(random)
}

#[derive(Default)]
pub struct Evidence {
    gateway: [u8; 6],
    pub pings: u16,
    pub replies: usize,
    pub rx_frames: u64,
    pub tx_frames: u64,
    ignored: u64,
    dropped: u64,
    answered: u64,
    max_tx_in_flight: usize,
    /// The DHCP exchange: its transaction id, drawn from the kernel's
    /// generator, the messages sent and the lease granted.
    dhcp_xid: u32,
    dhcp_sent: u64,
    lease: Option<dhcp::Lease>,
    /// Acknowledgements that extended the lease, and the client times at
    /// which the renewal and the rebinding were sent.
    dhcp_extended: u64,
    renewed_at: u64,
    rebound_at: u64,
    /// The query's id and source port, both drawn from the generator, and
    /// the resolver's answer for `DNS_NAME`.
    dns_id: u16,
    dns_port: u16,
    dns: Option<dns::Answer>,
    /// The TCP connection: its local port and initial sequence number, both
    /// drawn from the generator, the MSS agreed, the segments sent and
    /// taken, the bytes echoed back and its last state.
    tcp_port: u16,
    tcp_iss: u32,
    tcp_mss: u16,
    tcp_sent: u32,
    tcp_accepted: u32,
    tcp_dropped: u32,
    tcp_retransmitted: u32,
    tcp_echoed: usize,
    tcp_state: Option<tcp::State>,
}

impl Evidence {
    /// The session's names, unpredictable per boot (RFC 2131 section 4.1: "a
    /// random number"); the serial lines name them, and the validator matches
    /// the capture to those lines.
    pub fn draw(random: &mut entropy::Generator) -> Result<Self, &'static str> {
        const UNSEEDED: &str = "entropy_not_seeded";
        let mut drawn = Self::default();
        drawn.dhcp_xid = random.u32().map_err(|_| UNSEEDED)?;
        drawn.dns_id = random.u16().map_err(|_| UNSEEDED)?;
        drawn.dns_port = random.u16_in(DNS_PORT_LOW, DNS_PORT_HIGH).map_err(|_| UNSEEDED)?;
        // RFC 9293 section 3.4.1 and RFC 6056: an unpredictable initial
        // sequence number and an ephemeral port, apart from the DNS one.
        drawn.tcp_iss = random.u32().map_err(|_| UNSEEDED)?;
        drawn.tcp_port = drawn.dns_port;
        while drawn.tcp_port == drawn.dns_port {
            drawn.tcp_port = random.u16_in(DNS_PORT_LOW, DNS_PORT_HIGH).map_err(|_| UNSEEDED)?;
        }
        Ok(drawn)
    }
}

fn guest_ms() -> Result<u64, &'static str> {
    hpet_clock::now_ms().ok_or("missing_hpet")
}

pub struct Session<N: Nic> {
    pub nic: N,
    direct: Option<TimedExchange>,
    direct_port: u16,
    direct_reply: bool,
    host: Host,
    dhcp: dhcp::Client,
    /// The DHCP client's clock: 0 for the first lease, then the times the
    /// proof hands it for the renewal and the rebinding.
    dhcp_now: u64,
    pub evidence: Evidence,
    /// Echo replies seen, by sequence number.
    pinged: [bool; (PINGS + LINK_PINGS) as usize + 1],
    /// UDP answers seen, by datagram number.
    answered: [bool; DATAGRAMS],
    tcp: Option<Tcp>,
    /// What the echo server sent back so far.
    tcp_echo: [u8; TCP_BYTES],
}

impl<N: Nic> Session<N> {
    pub fn new(nic: N, mac: Mac, evidence: Evidence) -> Self {
        Self {
            nic,
            direct: None,
            direct_port: 0,
            direct_reply: false,
            host: Host::new(mac, Ipv4Addr::UNSPECIFIED),
            dhcp: dhcp::Client::new(mac, evidence.dhcp_xid),
            dhcp_now: 0,
            evidence,
            pinged: [false; (PINGS + LINK_PINGS) as usize + 1],
            answered: [false; DATAGRAMS],
            tcp: None,
            tcp_echo: [0; TCP_BYTES],
        }
    }

    fn send(&mut self, build: impl FnOnce(&mut [u8]) -> Result<usize, net::Error>) -> Result<(), &'static str> {
        self.nic.send(build)?;
        self.evidence.tx_frames += 1;
        self.evidence.max_tx_in_flight = self.evidence.max_tx_in_flight.max(self.nic.in_flight());
        Ok(())
    }

    /// Handles every received frame waiting.
    fn poll(&mut self) -> Result<(), &'static str> {
        let mut frame = [0u8; net::ETH_MAX_FRAME];
        while let Some(length) = self.nic.receive(&mut frame)? {
            self.evidence.rx_frames += 1;
            self.handle(&frame[..length])?;
        }
        Ok(())
    }

    fn handle(&mut self, frame: &[u8]) -> Result<(), &'static str> {
        let now = guest_ms()?;
        if !self.host.neighbours.advance(now) {
            return Err("arp_clock_regressed");
        }
        if let Some(timed) = self.direct.as_mut()
            && let Ok(eth) = Ethernet::parse(frame)
            && eth.ethertype == net::ETHERTYPE_IPV4
            && let Ok(ip) = Ipv4::parse(eth.payload)
            && ip.protocol == net::PROTO_UDP
            && let Ok(udp) = net::Udp::parse(ip.payload, ip.source, ip.destination)
            && udp.destination_port == self.direct_port
        {
            if eth.source != GATEWAY_MAC || eth.destination != self.host.mac
                || ip.source != GATEWAY_IP || ip.destination != self.host.ip
                || udp.source_port != DIRECT_PORT || self.direct_reply {
                return Err("direct_endpoint");
            }
            match timed.receive_at(now, eth.payload) {
                Ok(answer) if answer.address == [192, 0, 2, 42] && answer.ttl == 60 => {}
                Err(TimedError::Cancelled) => {}
                _ => return Err("direct_answer"),
            }
            self.direct_reply = true;
            return Ok(());
        }
        // While bound the client ignores every frame; it reads only the
        // answers it waits for.
        let mut out = [0u8; dhcp::FRAME_BYTES];
        match self.dhcp.handle(self.dhcp_now, frame, &mut out) {
            dhcp::Step::Ignored => {}
            dhcp::Step::Dropped(_) => {
                self.evidence.dropped += 1;
                return Ok(());
            }
            dhcp::Step::Send(length) => return self.send_dhcp(&out[..length]),
            dhcp::Step::Bound(lease) => {
                if self.evidence.lease.is_some() {
                    self.evidence.dhcp_extended += 1;
                }
                self.evidence.lease = Some(lease);
                return Ok(());
            }
            dhcp::Step::Refused => return Err("dhcp_refused"),
            dhcp::Step::Expired => return Err("dhcp_expired"),
        }
        if let Some(sequence) = echo_reply(frame, self.host.mac) {
            if sequence == 0 || sequence > PINGS + LINK_PINGS || self.pinged[usize::from(sequence)] {
                return Err("unexpected_echo_reply");
            }
            self.pinged[usize::from(sequence)] = true;
            // The link proof's own pings are counted apart.
            if sequence <= PINGS {
                self.evidence.pings += 1;
            }
            return Ok(());
        }
        let mut out = [0u8; net::ETH_MAX_FRAME];
        match self.host.handle(frame, &mut out) {
            Handled::Ignored => self.evidence.ignored += 1,
            Handled::Dropped(_) => self.evidence.dropped += 1,
            Handled::Send(length) => {
                self.evidence.answered += 1;
                self.send(|buffer| {
                    buffer[..length].copy_from_slice(&out[..length]);
                    Ok(length)
                })?;
            }
            Handled::Segment { from, bytes } => {
                if from != GATEWAY_IP {
                    return Err("tcp_from_elsewhere");
                }
                let connection = self.tcp.as_mut().ok_or("tcp_segment_without_connection")?;
                let segment = tcp::Segment::parse(bytes, from, self.host.ip).map_err(|_| "tcp_segment_refused")?;
                connection.input(from, &segment, now).map_err(|_| "tcp_segment_not_ours")?;
                let echoed = self.evidence.tcp_echoed;
                let got = connection.read(&mut self.tcp_echo[echoed..]);
                self.evidence.tcp_echoed += got;
                if connection.read(&mut [0u8; 1]) != 0 {
                    return Err("tcp_echo_too_long");
                }
            }
            Handled::Datagram { from, udp }
                if from == GATEWAY_IP && udp.source_port == DNS_PORT && udp.destination_port == self.evidence.dns_port =>
            {
                if self.evidence.dns.is_some() {
                    return Err("dns_answered_twice");
                }
                let answer = dns::Answer::parse(self.evidence.dns_id, DNS_NAME, udp.data).map_err(|_| "dns_answer_refused")?;
                self.evidence.dns = Some(answer);
            }
            Handled::Datagram { from, udp } => {
                if from != GATEWAY_IP || udp.source_port != ECHO_PORT || udp.destination_port != LOCAL_PORT {
                    return Err("datagram_from_elsewhere");
                }
                let number = reply_number(udp.data).ok_or("datagram_not_an_echo")?;
                if self.answered[number] {
                    return Err("datagram_answered_twice");
                }
                self.answered[number] = true;
                self.evidence.replies += 1;
            }
        }
        Ok(())
    }

    /// Look again after a message only: the count is read before the look,
    /// so a message that lands during it is not lost.
    fn wait(&mut self, done: impl Fn(&Self) -> bool, reason: &'static str) -> Result<(), &'static str> {
        let mut budget = WAIT_SPINS;
        loop {
            let seen = self.nic.messages();
            self.poll()?;
            self.nic.reclaim()?;
            if done(self) {
                return Ok(());
            }
            if !self.nic.idle(seen, &mut budget) {
                return Err(reason);
            }
        }
    }

    fn send_dhcp(&mut self, frame: &[u8]) -> Result<(), &'static str> {
        self.send(|buffer| {
            buffer[..frame.len()].copy_from_slice(frame);
            Ok(frame.len())
        })?;
        self.evidence.dhcp_sent += 1;
        Ok(())
    }

    fn send_arp_request(&mut self) -> Result<(), &'static str> {
        let request = net::Arp {
            op: ArpOp::Request,
            sender_mac: self.host.mac,
            sender_ip: GUEST_IP,
            target_mac: Mac::ZERO,
            target_ip: GATEWAY_IP,
        };
        let mac = self.host.mac;
        self.send(|out| {
            let length = request.write(&mut out[net::ETH_HEADER..])?;
            net::write_ethernet(out, Mac::BROADCAST, mac, net::ETHERTYPE_ARP, length)
        })
    }

    fn send_ping(&mut self, gateway: Mac, sequence: u16) -> Result<(), &'static str> {
        let mac = self.host.mac;
        self.send(|out| write_ping(out, mac, gateway, sequence))
    }

    fn direct_send(&mut self, gateway: Mac) -> Result<(), &'static str> {
        let mut packet = [0u8; 600];
        let exchange = self.direct.as_mut().ok_or("no_direct_exchange")?;
        let n = exchange.write_at(guest_ms()?, 0x5744, &mut packet).map_err(|_| "direct_write")?;
        let mac = self.host.mac;
        self.send(|out| {
            out.get_mut(net::ETH_HEADER..net::ETH_HEADER + n)
                .ok_or(net::Error::NoRoom)?.copy_from_slice(&packet[..n]);
            net::write_ethernet(out, gateway, mac, net::ETHERTYPE_IPV4, n)
        })
    }

    // Only HPET advances a DNS deadline. No ring polling during a silent
    // interval in the MSI-X proof. Bound the wait even if HPET stalls.
    fn await_timer(&mut self, expected: Progress) -> Result<(), &'static str> {
        let timed = self.direct.as_mut().ok_or("no_direct_exchange")?;
        for _ in 0..WAIT_SPINS {
            match timed.poll(guest_ms()?).map_err(|_| "direct_clock")? {
                state if state == expected => return Ok(()),
                Progress::Waiting => core::hint::spin_loop(),
                _ => return Err("direct_timer_state"),
            }
        }
        Err("direct_timer_stalled")
    }

    fn check_direct_dns(&mut self, gateway: Mac) -> Result<(), &'static str> {
        // Separate dynamic ports keep each late reply away from later waits.
        for case in 1..=3u16 {
            let port = DNS_PORT_LOW + ((self.evidence.dns_port - DNS_PORT_LOW + case) % 16384);
            let id = self.evidence.dns_id.wrapping_add(case);
            let exchange = Exchange::for_smoke(self.host.ip, GATEWAY_IP, port, DIRECT_PORT, id, DNS_NAME)
                .map_err(|_| "direct_create")?;
            self.direct_port = port;
            self.direct_reply = false;
            self.direct = Some(TimedExchange::new(exchange, guest_ms()?, 200, 2)
                .map_err(|_| "direct_policy")?);
            self.direct_send(gateway)?;
            let expected = match case {
                1 => {
                    self.await_timer(Progress::RetryDue)?;
                    self.direct_send(gateway)?;
                    self.wait(|d| d.direct_reply, "direct_retry_reply")?;
                    Progress::Completed
                }
                2 => {
                    self.await_timer(Progress::RetryDue)?;
                    self.direct_send(gateway)?;
                    self.await_timer(Progress::TimedOut)?;
                    Progress::TimedOut
                }
                _ => {
                    let timed = self.direct.as_mut().ok_or("no_direct_exchange")?;
                    if timed.cancel(guest_ms()?) != Ok(Progress::Cancelled) {
                        return Err("direct_cancel");
                    }
                    self.wait(|d| d.direct_reply, "direct_late_reply")?;
                    Progress::Cancelled
                }
            };
            let mut timed = self.direct.take().ok_or("no_direct_exchange")?;
            if timed.poll(guest_ms()?) != Ok(expected)
                || timed.attempts() != if case == 3 { 1 } else { 2 } {
                return Err("direct_outcome");
            }
        }
        Ok(())
    }

    fn send_dns_query(&mut self, gateway: Mac) -> Result<(), &'static str> {
        let mut buffer = [0u8; dns::HEADER + dns::MAX_NAME + 4];
        let length = dns::query(self.evidence.dns_id, DNS_NAME, &mut buffer).map_err(|_| "dns_query")?;
        let query = &buffer[..length];
        let mac = self.host.mac;
        let ip = self.host.ip;
        let port = self.evidence.dns_port;
        self.send(|out| {
            let data = net::ETH_HEADER + net::IPV4_HEADER + net::UDP_HEADER;
            let length = query.len();
            out.get_mut(data..data + length).ok_or(net::Error::NoRoom)?.copy_from_slice(query);
            let length =
                net::write_udp(&mut out[net::ETH_HEADER + net::IPV4_HEADER..], ip, GATEWAY_IP, port, DNS_PORT, length)?;
            let length = net::write_ipv4(&mut out[net::ETH_HEADER..], ip, GATEWAY_IP, net::PROTO_UDP, 0x200, length)?;
            net::write_ethernet(out, gateway, mac, net::ETHERTYPE_IPV4, length)
        })
    }

    /// Send every segment the TCP connection has for now.
    fn tcp_output(&mut self, gateway: Mac) -> Result<(), &'static str> {
        let mac = self.host.mac;
        loop {
            let now = guest_ms()?;
            let mut segment = [0u8; net::ETH_MAX_FRAME - net::ETH_HEADER - net::IPV4_HEADER];
            let connection = self.tcp.as_mut().ok_or("tcp_no_connection")?;
            let Some(length) = connection.output(now, &mut segment).map_err(|_| "tcp_output")? else {
                return Ok(());
            };
            self.evidence.tcp_sent += 1;
            let identification = 0x200 + self.evidence.tcp_sent as u16;
            self.send(|out| {
                let start = net::ETH_HEADER + net::IPV4_HEADER;
                out[start..start + length].copy_from_slice(&segment[..length]);
                let length = net::write_ipv4(&mut out[net::ETH_HEADER..], GUEST_IP, GATEWAY_IP, net::PROTO_TCP, identification, length)?;
                net::write_ethernet(out, gateway, mac, net::ETHERTYPE_IPV4, length)
            })?;
        }
    }

    /// Send what the connection has, then wait until `done` holds or the
    /// connection has more to send; again until `done` holds.
    fn tcp_until(&mut self, gateway: Mac, done: impl Fn(&Self) -> bool, reason: &'static str) -> Result<(), &'static str> {
        loop {
            self.tcp_output(gateway)?;
            if done(self) {
                return Ok(());
            }
            if self.tcp.as_ref().is_some_and(|c| c.ended().is_some()) {
                return Err("tcp_connection_ended");
            }
            let now = guest_ms()?;
            self.wait(|d| done(d) || d.tcp.as_ref().is_some_and(|c| c.wants_output(now)), reason)?;
        }
    }

    fn send_datagram(&mut self, gateway: Mac, number: usize) -> Result<(), &'static str> {
        let mac = self.host.mac;
        self.send(|out| {
            let data = net::ETH_HEADER + net::IPV4_HEADER + net::UDP_HEADER;
            let length = request_payload(number, &mut out[data..]);
            let length = net::write_udp(
                &mut out[net::ETH_HEADER + net::IPV4_HEADER..],
                GUEST_IP,
                GATEWAY_IP,
                LOCAL_PORT,
                ECHO_PORT,
                length,
            )?;
            let length = net::write_ipv4(
                &mut out[net::ETH_HEADER..],
                GUEST_IP,
                GATEWAY_IP,
                net::PROTO_UDP,
                0x100 + number as u16,
                length,
            )?;
            net::write_ethernet(out, gateway, mac, net::ETHERTYPE_IPV4, length)
        })
    }
}

/// The echo request `echo_reply` knows the answer to.
pub fn write_ping(out: &mut [u8], mac: Mac, gateway: Mac, sequence: u16) -> Result<usize, net::Error> {
    let icmp = net::ETH_HEADER + net::IPV4_HEADER;
    let echo = net::Echo { reply: false, identifier: PING_ID, sequence, data: PING_DATA };
    let length = echo.write(&mut out[icmp..])?;
    let length = net::write_ipv4(&mut out[net::ETH_HEADER..], GUEST_IP, GATEWAY_IP, net::PROTO_ICMP, sequence, length)?;
    net::write_ethernet(out, gateway, mac, net::ETHERTYPE_IPV4, length)
}

/// What the TCP proof sends: `WOLFOS-TCP-` and then bytes counting up.
fn tcp_payload(out: &mut [u8; TCP_BYTES]) {
    const TAG: &[u8] = b"WOLFOS-TCP-";
    out[..TAG.len()].copy_from_slice(TAG);
    for (n, byte) in out[TAG.len()..].iter_mut().enumerate() {
        *byte = (n % 251) as u8;
    }
}

/// `WOLFOS-NET-` and the datagram number as two decimal digits.
fn request_payload(number: usize, out: &mut [u8]) -> usize {
    let tag = REQUEST_TAG.len();
    out[..tag].copy_from_slice(REQUEST_TAG);
    out[tag] = b'0' + (number / 10) as u8;
    out[tag + 1] = b'0' + (number % 10) as u8;
    tag + 2
}

/// The datagram number an echo answers: `ECHO:` and the request.
fn reply_number(data: &[u8]) -> Option<usize> {
    let rest = data.strip_prefix(REPLY_TAG)?.strip_prefix(REQUEST_TAG)?;
    let [tens @ b'0'..=b'9', ones @ b'0'..=b'9'] = rest else {
        return None;
    };
    let number = usize::from(tens - b'0') * 10 + usize::from(ones - b'0');
    (number < DATAGRAMS).then_some(number)
}

/// The sequence number of an echo reply to this proof's ping, if `frame`
/// is one with the data sent.
pub fn echo_reply(frame: &[u8], mac: Mac) -> Option<u16> {
    let ethernet = Ethernet::parse(frame).ok()?;
    if ethernet.destination != mac || ethernet.ethertype != net::ETHERTYPE_IPV4 {
        return None;
    }
    let ip = Ipv4::parse(ethernet.payload).ok()?;
    if ip.protocol != net::PROTO_ICMP || ip.source != GATEWAY_IP || ip.destination != GUEST_IP {
        return None;
    }
    let echo = net::Echo::parse(ip.payload).ok()?;
    (echo.reply && echo.identifier == PING_ID && echo.data == PING_DATA).then_some(echo.sequence)
}

/// The whole session, over a device that can already receive.
pub fn exchange<N: Nic>(session: &mut Session<N>) -> Result<(), &'static str> {
    // The address comes from QEMU's DHCP server, not from this file: the
    // host owns no address, and answers nothing, until the lease is bound.
    let mut discover = [0u8; dhcp::FRAME_BYTES];
    let length = session.dhcp.discover(session.dhcp_now, &mut discover).map_err(|_| "dhcp_discover")?;
    session.send_dhcp(&discover[..length])?;
    session.wait(|d| d.evidence.lease.is_some(), "no_dhcp_lease")?;
    let lease = session.evidence.lease.ok_or("no_dhcp_lease")?;
    if lease.address != GUEST_IP || lease.server != GATEWAY_IP || lease.router != Some(GATEWAY_IP) {
        return Err("dhcp_lease_unexpected");
    }
    session.host.ip = lease.address;

    // The lease's later life, on the client's own clock: bound at 0, it
    // renews with the granting server at T1 and, that answered, rebinds
    // with any server just after the new T2. QEMU answers both, so each
    // is sent once.
    let mut out = [0u8; dhcp::FRAME_BYTES];
    session.evidence.renewed_at = u64::from(lease.renew_seconds);
    session.dhcp_now = session.evidence.renewed_at;
    let dhcp::Step::Send(length) = session.dhcp.poll(session.dhcp_now, 0, &mut out) else {
        return Err("dhcp_no_renewal");
    };
    if session.dhcp.state() != dhcp::State::Renewing(lease) {
        return Err("dhcp_not_renewing");
    }
    session.send_dhcp(&out[..length])?;
    session.wait(|d| d.evidence.dhcp_extended == 1, "no_dhcp_renewal")?;
    let renewed = session.evidence.lease.ok_or("no_dhcp_lease")?;
    if session.dhcp.bound_at() != session.evidence.renewed_at || renewed != lease {
        return Err("dhcp_renewal_unexpected");
    }
    session.evidence.rebound_at = session.dhcp.bound_at() + u64::from(renewed.rebind_seconds) + 1;
    session.dhcp_now = session.evidence.rebound_at;
    let dhcp::Step::Send(length) = session.dhcp.poll(session.dhcp_now, 0, &mut out) else {
        return Err("dhcp_no_rebinding");
    };
    if session.dhcp.state() != dhcp::State::Rebinding(renewed) {
        return Err("dhcp_not_rebinding");
    }
    session.send_dhcp(&out[..length])?;
    session.wait(|d| d.evidence.dhcp_extended == 2, "no_dhcp_rebinding")?;
    if session.evidence.lease != Some(lease) || session.dhcp.bound_at() != session.evidence.rebound_at {
        return Err("dhcp_rebinding_unexpected");
    }

    session.send_arp_request()?;
    session.wait(|d| d.host.neighbours.lookup(GATEWAY_IP).is_some(), "no_arp_reply")?;
    let gateway = session.host.neighbours.lookup(GATEWAY_IP).ok_or("no_gateway")?;
    session.evidence.gateway = gateway.0;
    if gateway != GATEWAY_MAC {
        return Err("gateway_mac_unexpected");
    }

    for sequence in 1..=PINGS {
        session.send_ping(gateway, sequence)?;
        session.wait(|d| d.pinged[usize::from(sequence)], "no_echo_reply")?;
    }

    for number in 0..ROUND_TRIPS {
        session.send_datagram(gateway, number)?;
        session.wait(|d| d.answered[number], "no_udp_answer")?;
    }
    // Every transmit buffer with the device at once.
    for number in ROUND_TRIPS..DATAGRAMS {
        session.send_datagram(gateway, number)?;
    }
    session.wait(|d| d.answered.iter().all(|seen| *seen), "no_udp_batch_answer")?;

    // TCP to the validator's echo server: connect, send, read the echo,
    // close, and take the server's close.
    let local = (GUEST_IP, session.evidence.tcp_port);
    session.tcp = Some(Tcp::open(local, (GATEWAY_IP, TCP_PORT), session.evidence.tcp_iss, TCP_TIMING));
    let state = |d: &Session<N>| d.tcp.as_ref().map(Tcp::state);
    session.tcp_until(gateway, |d| state(d) == Some(tcp::State::Established), "no_tcp_connection")?;
    let mut payload = [0u8; TCP_BYTES];
    tcp_payload(&mut payload);
    let connection = session.tcp.as_mut().ok_or("tcp_no_connection")?;
    if connection.write(&payload) != TCP_BYTES {
        return Err("tcp_write_short");
    }
    connection.close();
    session.tcp_until(
        gateway,
        |d| d.evidence.tcp_echoed == TCP_BYTES && state(d) == Some(tcp::State::TimeWait),
        "no_tcp_echo_or_close",
    )?;
    if session.tcp_echo != payload {
        return Err("tcp_echo_differs");
    }
    let connection = session.tcp.as_ref().ok_or("tcp_no_connection")?;
    session.evidence.tcp_mss = connection.mss();
    session.evidence.tcp_accepted = connection.accepted;
    session.evidence.tcp_dropped = connection.dropped;
    session.evidence.tcp_retransmitted = connection.retransmitted;
    session.evidence.tcp_state = Some(connection.state());
    if connection.unacknowledged() != 0 {
        return Err("tcp_data_unacknowledged");
    }

    session.check_direct_dns(gateway)?;
    if !session.host.neighbours.advance(guest_ms()?)
        || session.host.neighbours.lookup(GATEWAY_IP) != Some(gateway) {
        return Err("gateway_expired");
    }
    session.send_dns_query(gateway)?;
    session.wait(|d| d.evidence.dns.is_some(), "no_dns_answer")?;
    let answer = session.evidence.dns.ok_or("no_dns_answer")?;
    if answer.count != 1 || answer.more || answer.addresses[0] != DNS_ADDRESS || answer.aliases != DNS_ALIASES {
        return Err("dns_answer_unexpected");
    }
    #[cfg(net_link)]
    link_flap(session, gateway)?;
    // Let the device finish with every transmit buffer.
    session.wait(|d| d.nic.in_flight() == 0, "tx_not_returned")?;
    Ok(())
}

/// The cable is pulled and put back (QMP `set_link`). While the device
/// says the link is down, pings go unanswered; once it is up again, the
/// lease is confirmed with an INIT-REBOOT DHCPREQUEST before it is trusted,
/// and a ping is answered again.
#[cfg(net_link)]
fn link_flap<N: Nic>(session: &mut Session<N>, gateway: Mac) -> Result<(), &'static str> {
    const DOWN_PINGS: u16 = 3;
    let wait_link = |session: &mut Session<N>, up: bool| -> Result<(), &'static str> {
        for _ in 0..WAIT_SPINS {
            if session.nic.link_up().ok_or("link_status_unstable")? == up {
                return Ok(());
            }
            session.poll()?;
            session.nic.reclaim()?;
            core::hint::spin_loop();
        }
        Err(if up { "link_never_up" } else { "link_never_down" })
    };
    if session.nic.link_up() != Some(true) {
        return Err("link_down_at_start");
    }
    serial::write_fmt(format_args!("WOLFOS_{}_LINK stage=down\n", N::TAG));
    wait_link(session, false)?;
    let lease = session.evidence.lease.ok_or("no_dhcp_lease")?;
    for sequence in PINGS + 1..=PINGS + DOWN_PINGS {
        session.send_ping(gateway, sequence)?;
    }
    // Long enough for the gateway to have answered, had they gone out.
    session.wait(|d| d.nic.in_flight() == 0, "tx_not_returned")?;
    let deadline = guest_ms()? + 500;
    while guest_ms()? < deadline {
        session.poll()?;
    }
    let answered_while_down = (PINGS + 1..=PINGS + DOWN_PINGS).filter(|s| session.pinged[usize::from(*s)]).count();
    serial::write_fmt(format_args!("WOLFOS_{}_LINK stage=up\n", N::TAG));
    wait_link(session, true)?;
    // Another network may be behind the cable now: confirm the lease.
    let extended = session.evidence.dhcp_extended;
    let mut out = [0u8; dhcp::FRAME_BYTES];
    let length = session.dhcp.link_restored(session.dhcp_now, &mut out).map_err(|_| "dhcp_confirm")?;
    session.send_dhcp(&out[..length])?;
    session.wait(|d| d.evidence.dhcp_extended == extended + 1, "no_dhcp_confirmation")?;
    if session.evidence.lease != Some(lease) || session.dhcp.state() != dhcp::State::Bound(lease) {
        return Err("dhcp_confirmation_unexpected");
    }
    let after = PINGS + DOWN_PINGS + 1;
    session.send_ping(gateway, after)?;
    session.wait(|d| d.pinged[usize::from(after)], "no_echo_after_link_up")?;
    serial::write_fmt(format_args!(
        "WOLFOS_{}_LINK_OK down_seen=1 up_seen=1 sent_while_down={DOWN_PINGS} answered_while_down={answered_while_down} lease_confirmed=1 address={}.{}.{}.{} answered_after=1\n",
        N::TAG,
        lease.address.0[0], lease.address.0[1], lease.address.0[2], lease.address.0[3],
    ));
    if answered_while_down != 0 {
        return Err("answered_while_link_down");
    }
    Ok(())
}

/// An IPv4 address in dotted decimal, or `none`.
struct Dotted(Option<Ipv4Addr>);

impl core::fmt::Display for Dotted {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.0 {
            Some(Ipv4Addr([a, b, c, d])) => write!(f, "{a}.{b}.{c}.{d}"),
            None => f.write_str("none"),
        }
    }
}

pub fn hex(bytes: [u8; 6]) -> [u8; 17] {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = [b':'; 17];
    for (index, byte) in bytes.iter().enumerate() {
        out[3 * index] = DIGITS[usize::from(byte >> 4)];
        out[3 * index + 1] = DIGITS[usize::from(byte & 0xf)];
    }
    out
}

/// The lines of a finished session, for the validator. `tail` ends the last.
pub fn report<N: Nic>(evidence: &Evidence, tail: &str) -> Result<(), &'static str> {
    let tag = N::TAG;
    let gateway = hex(evidence.gateway);
    let Some(lease) = evidence.lease else {
        return Err("no_dhcp_lease");
    };
    serial::write_fmt(format_args!(
        "WOLFOS_{tag}_DHCP xid={:#010x} address={} server={} netmask={} router={} dns={} lease={} t1={} t2={} renewed_at={} rebound_at={} extended={} sent={}\n",
        evidence.dhcp_xid,
        Dotted(Some(lease.address)),
        Dotted(Some(lease.server)),
        Dotted(lease.netmask),
        Dotted(lease.router),
        Dotted(lease.dns),
        lease.seconds,
        lease.renew_seconds,
        lease.rebind_seconds,
        evidence.renewed_at,
        evidence.rebound_at,
        evidence.dhcp_extended,
        evidence.dhcp_sent,
    ));
    serial::write_line("WOLFOS_DNS_TIMED clock=hpet retry=2 timeout=2 cancelled=1 late_rejected=1");
    let Some(answer) = evidence.dns else {
        return Err("no_dns_answer");
    };
    serial::write_fmt(format_args!(
        "WOLFOS_{tag}_DNS id={:#06x} local_port={} name={} server={}:{} address={} addresses={} aliases={} ttl={}\n",
        evidence.dns_id,
        evidence.dns_port,
        DNS_NAME,
        Dotted(Some(GATEWAY_IP)),
        DNS_PORT,
        Dotted(Some(answer.addresses[0])),
        answer.count,
        answer.aliases,
        answer.ttl,
    ));
    let Some(tcp_state) = evidence.tcp_state else {
        return Err("no_tcp_connection");
    };
    serial::write_fmt(format_args!(
        "WOLFOS_{tag}_TCP local_port={} iss={:#010x} server={}:{} mss={} sent_bytes={} echoed_bytes={} segments_sent={} segments_taken={} dropped={} retransmitted={} state={:?}\n",
        evidence.tcp_port,
        evidence.tcp_iss,
        Dotted(Some(GATEWAY_IP)),
        TCP_PORT,
        evidence.tcp_mss,
        TCP_BYTES,
        evidence.tcp_echoed,
        evidence.tcp_sent,
        evidence.tcp_accepted,
        evidence.tcp_dropped,
        evidence.tcp_retransmitted,
        tcp_state,
    ));
    serial::write_fmt(format_args!(
        "WOLFOS_{tag}_OK gateway={} pings={} datagrams={} replies={} batch={} rx_frames={} tx_frames={} answered={} ignored={} dropped={} max_tx_in_flight={}{tail}\n",
        core::str::from_utf8(&gateway).unwrap_or("?"),
        evidence.pings,
        DATAGRAMS,
        evidence.replies,
        BATCH,
        evidence.rx_frames,
        evidence.tx_frames,
        evidence.answered,
        evidence.ignored,
        evidence.dropped,
        evidence.max_tx_in_flight,
    ));
    Ok(())
}
