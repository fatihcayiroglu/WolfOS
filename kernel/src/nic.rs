//! What a network device's driver offers the kernel, and the ping its proofs
//! aim at their probe pages.

use crate::net::{self, Ethernet, Ipv4, Ipv4Addr, Mac};

/// One network device, as the session and the network service use it.
pub trait Nic {
    /// Names the proof in its serial lines.
    #[cfg(net_session)]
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
    #[cfg(net_session)]
    fn messages(&self) -> u64 {
        0
    }
    /// Nothing was there to do since `seen` messages: wait for something to
    /// change. False once `budget` is spent.
    #[cfg(net_session)]
    fn idle(&mut self, _seen: u64, budget: &mut u64) -> bool {
        core::hint::spin_loop();
        *budget = budget.saturating_sub(1);
        *budget != 0
    }
    #[cfg(net_link)]
    fn link_up(&self) -> Option<bool>;
    /// The driver is about to look for frames, and did, and there were some
    /// or not: for a device that interrupts (ADR-0508).
    #[cfg(net_stack)]
    fn look(&mut self) {}
    #[cfg(net_stack)]
    fn looked(&mut self, _found: bool) {}
    /// Whether there is a device at all.
    #[cfg(net_stack)]
    fn present(&self) -> bool {
        true
    }
    /// The address, if frames go over another device from now on.
    #[cfg(protected_desktop)]
    fn moved(&mut self) -> Option<Mac> {
        None
    }
    /// Whether it interrupts for whatever comes in.
    #[cfg(net_stack)]
    fn tells(&self) -> bool {
        false
    }
}

/// Transmit buffers every `Nic` here has at least.
pub const TX_BUFFERS: usize = 4;

/// Polls per wait. QEMU answers from its main loop, so the polling CPU
/// only waits for another host thread.
pub const WAIT_SPINS: u64 = 400_000_000 / 64;

/// QEMU user networking: the guest, its gateway and the gateway's
/// Ethernet address (`refs/libslirp-v4.7.0/slirp.c`, `special_ethaddr`
/// followed by the IPv4 address).
pub const GUEST_IP: Ipv4Addr = Ipv4Addr([10, 0, 2, 15]);
pub const GATEWAY_IP: Ipv4Addr = Ipv4Addr([10, 0, 2, 2]);
pub const GATEWAY_MAC: Mac = Mac([0x52, 0x55, 10, 0, 2, 2]);
const PING_ID: u16 = 0x574f;
const PING_DATA: &[u8] = b"WOLFOS-VIRTIO-NET-PING-0123456789";
/// The length of a ping's frame, and of its answer's.
#[cfg(e1000e)]
pub const PING_FRAME: usize = net::ETH_HEADER + net::IPV4_HEADER + 8 + PING_DATA.len();

/// The echo request `echo_reply` knows the answer to.
pub fn write_ping(out: &mut [u8], mac: Mac, gateway: Mac, sequence: u16) -> Result<usize, net::Error> {
    let icmp = net::ETH_HEADER + net::IPV4_HEADER;
    let echo = net::Echo { reply: false, identifier: PING_ID, sequence, data: PING_DATA };
    let length = echo.write(&mut out[icmp..])?;
    let length = net::write_ipv4(&mut out[net::ETH_HEADER..], GUEST_IP, GATEWAY_IP, net::PROTO_ICMP, sequence, length)?;
    net::write_ethernet(out, gateway, mac, net::ETHERTYPE_IPV4, length)
}

/// Tell the gateway, unasked, which address answers for `GUEST_IP`: without a
/// session just before, it would ask everyone before it answers a ping.
#[cfg(e1000e)]
pub fn write_presence(out: &mut [u8], mac: Mac, gateway: Mac) -> Result<usize, net::Error> {
    let said = net::Arp {
        op: net::ArpOp::Reply,
        sender_mac: mac,
        sender_ip: GUEST_IP,
        target_mac: gateway,
        target_ip: GATEWAY_IP,
    };
    let length = said.write(&mut out[net::ETH_HEADER..])?;
    net::write_ethernet(out, gateway, mac, net::ETHERTYPE_ARP, length)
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

pub fn hex(bytes: [u8; 6]) -> [u8; 17] {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = [b':'; 17];
    for (index, byte) in bytes.iter().enumerate() {
        out[3 * index] = DIGITS[usize::from(byte >> 4)];
        out[3 * index + 1] = DIGITS[usize::from(byte & 0xf)];
    }
    out
}
