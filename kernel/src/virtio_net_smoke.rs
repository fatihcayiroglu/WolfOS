//! QEMU proof of WolfOS's virtio-net path (ADR-0214).
//!
//! The BSP, with interrupts disabled, finds the single Ethernet function
//! (class 02:00:00) on bus 0, requires it to be a modern virtio network
//! device, reads its vendor capabilities with `virtio_pci::inspect`, maps
//! the BAR pages that hold the four structures, and then:
//!
//! - resets the device, sets ACKNOWLEDGE and DRIVER, accepts only
//!   `VIRTIO_F_VERSION_1` and `VIRTIO_NET_F_MAC` (refusing a device that
//!   wants its DMA translated), and checks the device kept FEATURES_OK,
//! - builds receive queue 0 and transmit queue 1 with `virtqueue::Queue`
//!   in kernel frames, reads the MAC under a stable configuration
//!   generation and sets DRIVER_OK,
//! - leases its address from QEMU's DHCP server with `dhcp::Client`
//!   (ADR-0216); until the lease is bound the host owns no address and
//!   answers nothing. It then renews the lease by unicast at T1 and
//!   rebinds it by broadcast after T2 (ADR-0218), handing the client those
//!   times instead of waiting hours for them,
//! - asks QEMU's user-mode network for its gateway's address with ARP,
//!   pings the gateway, and sends UDP datagrams to the gateway's port that
//!   QEMU forwards to the host, each answered by the validator's echo
//!   server; the last few are sent before any answer is read,
//! - opens a TCP connection (`tcp::Connection`, ADR-0386) to the gateway's
//!   port that QEMU forwards to the validator's TCP echo server, sends 3000
//!   bytes in MSS-sized segments, reads the same bytes back, closes its side
//!   and takes the server's FIN,
//! - answers ARP and ping for its own address through `net::Host`.
//!
//! It then resets the device so it stops using the rings, clears bus
//! mastering, unmaps every page and returns every frame. Completions are
//! polled; no interrupt is enabled. The validator checks the packets
//! independently from QEMU's packet capture and its echo server's log.
//!
//! With `virtio-net-msix-smoke` (ADR-0215) the same exchange is driven by
//! MSI-X instead of polling: MSI-X entry 0 serves the receive queue and
//! entry 1 the transmit queue, both aimed at the BSP's xAPIC, the
//! configuration-change vector stays `VIRTIO_MSI_NO_VECTOR`, and the driver
//! looks at the used rings only after a message arrives. Afterwards the
//! entries, the MSI-X control word, the SVR and the 8259 masks are put back.
//!
//! This is a proof flavor, not production binding: the device reads and
//! writes kernel frames by physical address without an IOMMU domain, so
//! `driver_security::native_binding_available` stays false. It shows only
//! that the code works with QEMU's model of the device.

use core::sync::atomic::{Ordering, fence};
use limine::memmap::Entry;
use x86_64::structures::paging::OffsetPageTable;

use crate::dhcp;
use crate::dns;
use crate::dns_udp::{Exchange, Progress, TimedError, TimedExchange};
use crate::hpet_clock;
use crate::entropy;
use crate::ioapic_probe::{map_device_page, unmap_device_page};
use crate::net::{self, ArpOp, Ethernet, Handled, Host, Ipv4, Ipv4Addr, Mac};
use crate::pci::{self, PciAddress, config_read_u32, config_snapshot};
use crate::qemu_pci_write::config_write_u16;
use crate::tcp::{self, Connection};
use crate::virtio_pci::{self, Capabilities, Region, common, feature, status};
use crate::virtqueue::{self, Buffer, Queue};
use crate::{pmm, serial};

const PAGE: usize = 4096;
/// First of 16 slots for BAR pages; distinct from every other proof slot.
const SLOT_BASE: u64 = 0x0000_4000_0050_0000;
const BAR_PAGES: usize = 16;
const ETHERNET_CLASS: u32 = 0x02_00_00;
const PCI_COMMAND: u8 = 0x04;
const COMMAND_MEMORY: u16 = 1 << 1;
const COMMAND_BUS_MASTER: u16 = 1 << 2;
const COMMAND_INTX_DISABLE: u16 = 1 << 10;

const RX_QUEUE: u16 = 0;
const TX_QUEUE: u16 = 1;
const QUEUE_SIZE: u16 = 8;
/// Every buffer holds the 12-byte header and the longest frame.
const BUFFER_BYTES: u32 = (virtio_pci::NET_HEADER + net::ETH_MAX_FRAME) as u32;
const BUFFER_STRIDE: usize = 2048;
const TX_BUFFERS: usize = 4;

/// Frame roles: two ring pages, four pages of receive buffers (two each),
/// two pages of transmit buffers.
const RX_RING: usize = 0;
const TX_RING: usize = 1;
const RX_DATA: usize = 2;
const TX_DATA: usize = 6;
const FRAMES: usize = 8;

/// QEMU user networking: the guest, its gateway and the gateway's
/// Ethernet address (`refs/libslirp-v4.7.0/slirp.c`, `special_ethaddr`
/// followed by the IPv4 address).
const GUEST_IP: Ipv4Addr = Ipv4Addr([10, 0, 2, 15]);
const GATEWAY_IP: Ipv4Addr = Ipv4Addr([10, 0, 2, 2]);
const GATEWAY_MAC: Mac = Mac([0x52, 0x55, 10, 0, 2, 2]);
/// UDP to the gateway goes to the host's loopback
/// (`refs/libslirp-v4.7.0/socket.c`, `sotranslate_out4`).
const ECHO_PORT: u16 = 47011;
const LOCAL_PORT: u16 = 40000;
const PING_ID: u16 = 0x574f;
const PINGS: u16 = 4;
/// The link proof's pings: three while the link is down, one after.
#[cfg(feature = "virtio-net-link-smoke")]
const LINK_PINGS: u16 = 4;
#[cfg(not(feature = "virtio-net-link-smoke"))]
const LINK_PINGS: u16 = 0;
/// `status` in the network device's configuration (VirtIO 1.2 5.1.4).
#[cfg(feature = "virtio-net-link-smoke")]
const LINK_STATUS: usize = 6;
const PING_DATA: &[u8] = b"WOLFOS-VIRTIO-NET-PING-0123456789";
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
const WAIT_SPINS: u64 = 400_000_000 / 64;

/// The kernel's generator, seeded from the CPU's RDSEED, or RDRAND where
/// RDSEED is missing or has no value, through the health checks in
/// `entropy`. The line counts the draws that came from the fallback.
fn seed() -> Result<entropy::Generator, &'static str> {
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

fn fail(reason: &str) -> bool {
    serial::write_fmt(format_args!("WOLFOS_VIRTIO_NET_ERROR reason={}\n", reason));
    false
}

/// Kernel frames reached through the HHDM.
struct Frames {
    phys: [u64; FRAMES],
    count: usize,
    hhdm: u64,
}

impl Frames {
    fn allocate(hhdm: u64) -> Option<Self> {
        let mut frames = Self { phys: [0; FRAMES], count: 0, hhdm };
        while frames.count < FRAMES {
            let Some(frame) = pmm::allocate_frame() else {
                frames.release();
                return None;
            };
            frames.phys[frames.count] = frame;
            frames.count += 1;
            frames.bytes(frames.count - 1).fill(0);
        }
        Some(frames)
    }

    fn bytes(&self, role: usize) -> &'static mut [u8; PAGE] {
        // SAFETY: the frame was allocated for this proof and is mapped by
        // the HHDM; each caller holds one role's reference at a time.
        unsafe { &mut *((self.hhdm + self.phys[role]) as *mut [u8; PAGE]) }
    }

    fn release(&mut self) -> bool {
        let mut released = true;
        while self.count > 0 {
            self.count -= 1;
            released &= pmm::free_frame(self.phys[self.count]).is_ok();
        }
        released
    }

    /// Buffer `index` of the area starting at `role`: its address for the
    /// device and its bytes for the driver.
    fn buffer(&self, role: usize, index: usize) -> (u64, &'static mut [u8]) {
        let per_page = PAGE / BUFFER_STRIDE;
        let page = role + index / per_page;
        let offset = (index % per_page) * BUFFER_STRIDE;
        let bytes = &mut self.bytes(page)[offset..offset + BUFFER_STRIDE];
        (self.phys[page] + offset as u64, bytes)
    }

    /// Which buffer of the area at `role` the device address names.
    fn index_of(&self, role: usize, count: usize, addr: u64) -> Option<usize> {
        (0..count).find(|&index| self.buffer(role, index).0 == addr)
    }
}

/// A ring page as `virtqueue::Memory`.
struct Ring(&'static mut [u8; PAGE]);

impl virtqueue::Memory for Ring {
    fn len(&self) -> usize {
        PAGE
    }
    fn read_u16(&self, offset: usize) -> u16 {
        // SAFETY: in bounds; the device writes this memory concurrently,
        // so the read must not be elided or torn by the compiler.
        unsafe { (self.0.as_ptr().add(offset) as *const u16).read_volatile() }
    }
    fn read_u32(&self, offset: usize) -> u32 {
        // SAFETY: as in `read_u16`.
        unsafe { (self.0.as_ptr().add(offset) as *const u32).read_volatile() }
    }
    fn write_u16(&mut self, offset: usize, value: u16) {
        // SAFETY: as in `read_u16`.
        unsafe { (self.0.as_mut_ptr().add(offset) as *mut u16).write_volatile(value) }
    }
    fn write_u32(&mut self, offset: usize, value: u32) {
        // SAFETY: as in `read_u16`.
        unsafe { (self.0.as_mut_ptr().add(offset) as *mut u32).write_volatile(value) }
    }
    fn write_u64(&mut self, offset: usize, value: u64) {
        // SAFETY: as in `read_u16`.
        unsafe { (self.0.as_mut_ptr().add(offset) as *mut u64).write_volatile(value) }
    }
}

/// The four structures through their mapped BAR pages.
#[derive(Clone, Copy)]
struct Device {
    caps: Capabilities,
}

impl Device {
    fn at(region: Region, offset: usize) -> u64 {
        let start = region.offset as usize + offset;
        SLOT_BASE + ((start / PAGE) * PAGE) as u64 + (start % PAGE) as u64
    }

    fn read8(self, offset: usize) -> u8 {
        // SAFETY: the page is mapped uncached for the whole proof and
        // `check_regions` keeps every access inside it.
        unsafe { (Self::at(self.caps.common, offset) as *const u8).read_volatile() }
    }
    fn write8(self, offset: usize, value: u8) {
        // SAFETY: as in `read8`.
        unsafe { (Self::at(self.caps.common, offset) as *mut u8).write_volatile(value) }
    }
    fn read16(self, offset: usize) -> u16 {
        // SAFETY: as in `read8`.
        unsafe { (Self::at(self.caps.common, offset) as *const u16).read_volatile() }
    }
    fn write16(self, offset: usize, value: u16) {
        // SAFETY: as in `read8`.
        unsafe { (Self::at(self.caps.common, offset) as *mut u16).write_volatile(value) }
    }
    fn read32(self, offset: usize) -> u32 {
        // SAFETY: as in `read8`.
        unsafe { (Self::at(self.caps.common, offset) as *const u32).read_volatile() }
    }
    fn write32(self, offset: usize, value: u32) {
        // SAFETY: as in `read8`.
        unsafe { (Self::at(self.caps.common, offset) as *mut u32).write_volatile(value) }
    }
    fn write64(self, offset: usize, value: u64) {
        self.write32(offset, value as u32);
        self.write32(offset + 4, (value >> 32) as u32);
    }
    fn device8(self, offset: usize) -> u8 {
        // SAFETY: as in `read8`; the device structure covers the MAC.
        unsafe { (Self::at(self.caps.device, offset) as *const u8).read_volatile() }
    }

    fn status(self) -> u8 {
        self.read8(common::DEVICE_STATUS)
    }

    /// Whether the configuration's `status` says the link is up
    /// (VIRTIO_NET_S_LINK_UP), read until the generation holds still.
    #[cfg(feature = "virtio-net-link-smoke")]
    fn link_up(self) -> Option<bool> {
        for _ in 0..16 {
            let before = self.read8(common::CONFIG_GENERATION);
            let status = u16::from_le_bytes([self.device8(LINK_STATUS), self.device8(LINK_STATUS + 1)]);
            if self.read8(common::CONFIG_GENERATION) == before {
                return Some(status & 1 != 0);
            }
        }
        None
    }

    /// Writes 0 and waits for the device to read back 0, which tells the
    /// driver the device has stopped using every queue.
    fn reset(self) -> bool {
        self.write8(common::DEVICE_STATUS, 0);
        (0..WAIT_SPINS).any(|_| {
            core::hint::spin_loop();
            self.status() == 0
        })
    }

    fn features(self) -> u64 {
        self.write32(common::DEVICE_FEATURE_SELECT, 0);
        let low = self.read32(common::DEVICE_FEATURE);
        self.write32(common::DEVICE_FEATURE_SELECT, 1);
        let high = self.read32(common::DEVICE_FEATURE);
        u64::from(low) | (u64::from(high) << 32)
    }

    fn accept(self, features: u64) {
        self.write32(common::DRIVER_FEATURE_SELECT, 0);
        self.write32(common::DRIVER_FEATURE, features as u32);
        self.write32(common::DRIVER_FEATURE_SELECT, 1);
        self.write32(common::DRIVER_FEATURE, (features >> 32) as u32);
    }

    fn notify(self, queue: u16, offset: u32) {
        // Ring entries are ordinary stores to write-back memory; the fence
        // keeps them ahead of the uncached notification.
        fence(Ordering::SeqCst);
        let at = Self::at(self.caps.notify, offset as usize);
        // SAFETY: `notify_offset` checked the two bytes lie in the notify
        // structure, and `check_regions` that the structure is mapped.
        unsafe { (at as *mut u16).write_volatile(queue) }
    }

    /// The MAC, read until the configuration generation is the same
    /// before and after.
    fn mac(self) -> Option<Mac> {
        for _ in 0..16 {
            let before = self.read8(common::CONFIG_GENERATION);
            let mut mac = [0u8; 6];
            for (index, byte) in mac.iter_mut().enumerate() {
                *byte = self.device8(index);
            }
            if self.read8(common::CONFIG_GENERATION) == before {
                return Some(Mac(mac));
            }
        }
        None
    }
}

/// One live queue: its ring, its notify offset and the driver's state.
struct Live {
    queue: Queue,
    ring: Ring,
    notify: u32,
    index: u16,
    max_size: u16,
}

/// Selects `index`, sizes it, gives the device the ring's three parts and
/// enables it.
fn set_up_queue(device: Device, frames: &Frames, role: usize, index: u16) -> Result<Live, &'static str> {
    device.write16(common::QUEUE_SELECT, index);
    // The device answers VIRTIO_MSI_NO_VECTOR when it cannot use the entry.
    #[cfg(feature = "virtio-net-msix-smoke")]
    {
        let entry = irq::entry_for(index);
        device.write16(common::QUEUE_MSIX_VECTOR, entry);
        if device.read16(common::QUEUE_MSIX_VECTOR) != entry {
            return Err("queue_vector_refused");
        }
    }
    let max_size = device.read16(common::QUEUE_SIZE);
    if max_size < QUEUE_SIZE {
        return Err("queue_too_small");
    }
    if device.read16(common::QUEUE_ENABLE) != 0 {
        return Err("queue_enabled_after_reset");
    }
    let mut ring = Ring(frames.bytes(role));
    let queue = Queue::new(QUEUE_SIZE, &mut ring).map_err(|_| "queue_layout")?;
    let layout = queue.layout();
    let base = frames.phys[role];
    device.write16(common::QUEUE_SIZE, QUEUE_SIZE);
    device.write64(common::QUEUE_DESC, base + layout.desc as u64);
    device.write64(common::QUEUE_DRIVER, base + layout.avail as u64);
    device.write64(common::QUEUE_DEVICE, base + layout.used as u64);
    let notify = virtio_pci::notify_offset(&device.caps, device.read16(common::QUEUE_NOTIFY_OFF))
        .map_err(|_| "notify_offset_outside_structure")?;
    device.write16(common::QUEUE_ENABLE, 1);
    if device.read16(common::QUEUE_SIZE) != QUEUE_SIZE || device.read16(common::QUEUE_ENABLE) != 1 {
        return Err("queue_not_taken");
    }
    Ok(Live { queue, ring, notify, index, max_size })
}

#[derive(Default)]
struct Evidence {
    mac: [u8; 6],
    offered: u64,
    accepted: u64,
    rx_max: u16,
    tx_max: u16,
    num_queues: u16,
    gateway: [u8; 6],
    pings: u16,
    replies: usize,
    rx_frames: u64,
    tx_frames: u64,
    ignored: u64,
    dropped: u64,
    answered: u64,
    max_tx_in_flight: usize,
    max_rx_held_back: usize,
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
    /// Waits that ended because an MSI-X message arrived.
    #[cfg(feature = "virtio-net-msix-smoke")]
    wakeups: u64,
}

fn guest_ms() -> Result<u64, &'static str> {
    hpet_clock::now_ms().ok_or("missing_hpet")
}

struct Driver<'a> {
    direct: Option<TimedExchange>,
    direct_port: u16,
    direct_reply: bool,
    device: Device,
    frames: &'a Frames,
    rx: Live,
    tx: Live,
    tx_free: [bool; TX_BUFFERS],
    host: Host,
    dhcp: dhcp::Client,
    /// The DHCP client's clock: 0 for the first lease, then the times the
    /// proof hands it for the renewal and the rebinding.
    dhcp_now: u64,
    evidence: Evidence,
    /// Echo replies seen, by sequence number.
    pinged: [bool; (PINGS + LINK_PINGS) as usize + 1],
    /// UDP answers seen, by datagram number.
    answered: [bool; DATAGRAMS],
    tcp: Option<Tcp>,
    /// What the echo server sent back so far.
    tcp_echo: [u8; TCP_BYTES],
}

impl Driver<'_> {
    fn post_rx(&mut self, index: usize) -> Result<(), &'static str> {
        let (addr, _) = self.frames.buffer(RX_DATA, index);
        self.rx
            .queue
            .post(&mut self.rx.ring, Buffer { addr, len: BUFFER_BYTES, writable: true })
            .map_err(|_| "rx_post")?;
        Ok(())
    }

    /// Takes back finished transmit buffers.
    fn reclaim_tx(&mut self) -> Result<(), &'static str> {
        while let Some(used) = self.tx.queue.take(&self.tx.ring).map_err(|_| "tx_device_fault")? {
            let index = self
                .frames
                .index_of(TX_DATA, TX_BUFFERS, used.buffer.addr)
                .ok_or("tx_unknown_buffer")?;
            self.tx_free[index] = true;
        }
        Ok(())
    }

    /// Sends the frame `build` writes into a free transmit buffer after the
    /// virtio header. Waits for a buffer if all are with the device.
    fn send(&mut self, build: impl FnOnce(&mut [u8]) -> Result<usize, net::Error>) -> Result<(), &'static str> {
        let mut index = None;
        for _ in 0..WAIT_SPINS {
            self.reclaim_tx()?;
            index = self.tx_free.iter().position(|free| *free);
            if index.is_some() {
                break;
            }
            core::hint::spin_loop();
        }
        let index = index.ok_or("tx_buffer_never_returned")?;
        let (addr, bytes) = self.frames.buffer(TX_DATA, index);
        let header: &mut [u8; virtio_pci::NET_HEADER] =
            (&mut bytes[..virtio_pci::NET_HEADER]).try_into().map_err(|_| "tx_header")?;
        virtio_pci::write_net_header(header);
        let length = build(&mut bytes[virtio_pci::NET_HEADER..BUFFER_BYTES as usize]).map_err(|_| "tx_build")?;
        self.tx_free[index] = false;
        self.tx
            .queue
            .post(&mut self.tx.ring, Buffer { addr, len: (virtio_pci::NET_HEADER + length) as u32, writable: false })
            .map_err(|_| "tx_post")?;
        self.device.notify(self.tx.index, self.tx.notify);
        self.evidence.tx_frames += 1;
        let in_flight = self.tx_free.iter().filter(|free| !**free).count();
        self.evidence.max_tx_in_flight = self.evidence.max_tx_in_flight.max(in_flight);
        Ok(())
    }

    /// Handles every received frame waiting in the receive queue, then
    /// gives the buffers back. Returns how many frames there were.
    fn poll(&mut self) -> Result<usize, &'static str> {
        let mut seen = 0;
        while let Some(used) = self.rx.queue.take(&self.rx.ring).map_err(|_| "rx_device_fault")? {
            seen += 1;
            self.evidence.rx_frames += 1;
            let index = self
                .frames
                .index_of(RX_DATA, usize::from(QUEUE_SIZE), used.buffer.addr)
                .ok_or("rx_unknown_buffer")?;
            let written = used.written as usize;
            if written < virtio_pci::NET_HEADER {
                return Err("rx_short_header");
            }
            let (_, bytes) = self.frames.buffer(RX_DATA, index);
            virtio_pci::check_net_header(&bytes[..virtio_pci::NET_HEADER]).map_err(|_| "rx_offload_header")?;
            let mut copy = [0u8; net::ETH_MAX_FRAME];
            let length = written - virtio_pci::NET_HEADER;
            if length > copy.len() {
                return Err("rx_frame_too_long");
            }
            copy[..length].copy_from_slice(&bytes[virtio_pci::NET_HEADER..written]);
            // The buffer goes back before the frame is handled, so the
            // device always holds every receive buffer but this one.
            self.post_rx(index)?;
            self.device.notify(self.rx.index, self.rx.notify);
            self.handle(&copy[..length])?;
        }
        self.evidence.max_rx_held_back = self.evidence.max_rx_held_back.max(seen);
        Ok(seen)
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

    /// Look at the used rings only after a message: the count is read
    /// before the look, so a message that lands during it is not lost.
    #[cfg(feature = "virtio-net-msix-smoke")]
    fn wait(&mut self, done: impl Fn(&Self) -> bool, reason: &'static str) -> Result<(), &'static str> {
        let mut budget = WAIT_SPINS;
        loop {
            let seen = irq::messages();
            self.poll()?;
            self.reclaim_tx()?;
            if done(self) {
                return Ok(());
            }
            if !irq::wait_past(seen, &mut budget) {
                return Err(reason);
            }
            self.evidence.wakeups += 1;
        }
    }

    #[cfg(not(feature = "virtio-net-msix-smoke"))]
    fn wait(&mut self, done: impl Fn(&Self) -> bool, reason: &'static str) -> Result<(), &'static str> {
        for _ in 0..WAIT_SPINS {
            self.poll()?;
            self.reclaim_tx()?;
            if done(self) {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err(reason)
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
        self.send(|out| {
            let icmp = net::ETH_HEADER + net::IPV4_HEADER;
            let echo = net::Echo { reply: false, identifier: PING_ID, sequence, data: PING_DATA };
            let length = echo.write(&mut out[icmp..])?;
            let length = net::write_ipv4(&mut out[net::ETH_HEADER..], GUEST_IP, GATEWAY_IP, net::PROTO_ICMP, sequence, length)?;
            net::write_ethernet(out, gateway, mac, net::ETHERTYPE_IPV4, length)
        })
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
fn echo_reply(frame: &[u8], mac: Mac) -> Option<u16> {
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

/// Everything after DRIVER_OK.
fn exchange(driver: &mut Driver<'_>) -> Result<(), &'static str> {
    for index in 0..usize::from(QUEUE_SIZE) {
        driver.post_rx(index)?;
    }
    driver.device.notify(driver.rx.index, driver.rx.notify);

    // The address comes from QEMU's DHCP server, not from this file: the
    // host owns no address, and answers nothing, until the lease is bound.
    let mut discover = [0u8; dhcp::FRAME_BYTES];
    let length = driver.dhcp.discover(driver.dhcp_now, &mut discover).map_err(|_| "dhcp_discover")?;
    driver.send_dhcp(&discover[..length])?;
    driver.wait(|d| d.evidence.lease.is_some(), "no_dhcp_lease")?;
    let lease = driver.evidence.lease.ok_or("no_dhcp_lease")?;
    if lease.address != GUEST_IP || lease.server != GATEWAY_IP || lease.router != Some(GATEWAY_IP) {
        return Err("dhcp_lease_unexpected");
    }
    driver.host.ip = lease.address;

    // The lease's later life, on the client's own clock: bound at 0, it
    // renews with the granting server at T1 and, that answered, rebinds
    // with any server just after the new T2. QEMU answers both, so each
    // is sent once.
    let mut out = [0u8; dhcp::FRAME_BYTES];
    driver.evidence.renewed_at = u64::from(lease.renew_seconds);
    driver.dhcp_now = driver.evidence.renewed_at;
    let dhcp::Step::Send(length) = driver.dhcp.poll(driver.dhcp_now, 0, &mut out) else {
        return Err("dhcp_no_renewal");
    };
    if driver.dhcp.state() != dhcp::State::Renewing(lease) {
        return Err("dhcp_not_renewing");
    }
    driver.send_dhcp(&out[..length])?;
    driver.wait(|d| d.evidence.dhcp_extended == 1, "no_dhcp_renewal")?;
    let renewed = driver.evidence.lease.ok_or("no_dhcp_lease")?;
    if driver.dhcp.bound_at() != driver.evidence.renewed_at || renewed != lease {
        return Err("dhcp_renewal_unexpected");
    }
    driver.evidence.rebound_at = driver.dhcp.bound_at() + u64::from(renewed.rebind_seconds) + 1;
    driver.dhcp_now = driver.evidence.rebound_at;
    let dhcp::Step::Send(length) = driver.dhcp.poll(driver.dhcp_now, 0, &mut out) else {
        return Err("dhcp_no_rebinding");
    };
    if driver.dhcp.state() != dhcp::State::Rebinding(renewed) {
        return Err("dhcp_not_rebinding");
    }
    driver.send_dhcp(&out[..length])?;
    driver.wait(|d| d.evidence.dhcp_extended == 2, "no_dhcp_rebinding")?;
    if driver.evidence.lease != Some(lease) || driver.dhcp.bound_at() != driver.evidence.rebound_at {
        return Err("dhcp_rebinding_unexpected");
    }

    driver.send_arp_request()?;
    driver.wait(|d| d.host.neighbours.lookup(GATEWAY_IP).is_some(), "no_arp_reply")?;
    let gateway = driver.host.neighbours.lookup(GATEWAY_IP).ok_or("no_gateway")?;
    driver.evidence.gateway = gateway.0;
    if gateway != GATEWAY_MAC {
        return Err("gateway_mac_unexpected");
    }

    for sequence in 1..=PINGS {
        driver.send_ping(gateway, sequence)?;
        driver.wait(|d| d.pinged[usize::from(sequence)], "no_echo_reply")?;
    }

    for number in 0..ROUND_TRIPS {
        driver.send_datagram(gateway, number)?;
        driver.wait(|d| d.answered[number], "no_udp_answer")?;
    }
    // Every transmit buffer with the device at once.
    for number in ROUND_TRIPS..DATAGRAMS {
        driver.send_datagram(gateway, number)?;
    }
    driver.wait(|d| d.answered.iter().all(|seen| *seen), "no_udp_batch_answer")?;

    // TCP to the validator's echo server: connect, send, read the echo,
    // close, and take the server's close.
    let local = (GUEST_IP, driver.evidence.tcp_port);
    driver.tcp = Some(Tcp::open(local, (GATEWAY_IP, TCP_PORT), driver.evidence.tcp_iss, TCP_TIMING));
    let state = |d: &Driver<'_>| d.tcp.as_ref().map(Tcp::state);
    driver.tcp_until(gateway, |d| state(d) == Some(tcp::State::Established), "no_tcp_connection")?;
    let mut payload = [0u8; TCP_BYTES];
    tcp_payload(&mut payload);
    let connection = driver.tcp.as_mut().ok_or("tcp_no_connection")?;
    if connection.write(&payload) != TCP_BYTES {
        return Err("tcp_write_short");
    }
    connection.close();
    driver.tcp_until(
        gateway,
        |d| d.evidence.tcp_echoed == TCP_BYTES && state(d) == Some(tcp::State::TimeWait),
        "no_tcp_echo_or_close",
    )?;
    if driver.tcp_echo != payload {
        return Err("tcp_echo_differs");
    }
    let connection = driver.tcp.as_ref().ok_or("tcp_no_connection")?;
    driver.evidence.tcp_mss = connection.mss();
    driver.evidence.tcp_accepted = connection.accepted;
    driver.evidence.tcp_dropped = connection.dropped;
    driver.evidence.tcp_retransmitted = connection.retransmitted;
    driver.evidence.tcp_state = Some(connection.state());
    if connection.unacknowledged() != 0 {
        return Err("tcp_data_unacknowledged");
    }

    driver.check_direct_dns(gateway)?;
    if !driver.host.neighbours.advance(guest_ms()?)
        || driver.host.neighbours.lookup(GATEWAY_IP) != Some(gateway) {
        return Err("gateway_expired");
    }
    driver.send_dns_query(gateway)?;
    driver.wait(|d| d.evidence.dns.is_some(), "no_dns_answer")?;
    let answer = driver.evidence.dns.ok_or("no_dns_answer")?;
    if answer.count != 1 || answer.more || answer.addresses[0] != DNS_ADDRESS || answer.aliases != DNS_ALIASES {
        return Err("dns_answer_unexpected");
    }
    #[cfg(feature = "virtio-net-link-smoke")]
    link_flap(driver, gateway)?;
    // Let the device finish with every transmit buffer.
    driver.wait(|d| d.tx_free.iter().all(|free| *free), "tx_not_returned")?;
    Ok(())
}

/// The cable is pulled and put back (QMP `set_link`). While the device
/// says the link is down, pings go unanswered; once it is up again, the
/// lease is confirmed with an INIT-REBOOT DHCPREQUEST before it is trusted,
/// and a ping is answered again.
#[cfg(feature = "virtio-net-link-smoke")]
fn link_flap(driver: &mut Driver<'_>, gateway: Mac) -> Result<(), &'static str> {
    const DOWN_PINGS: u16 = 3;
    let wait_link = |driver: &mut Driver<'_>, up: bool| -> Result<(), &'static str> {
        for _ in 0..WAIT_SPINS {
            if driver.device.link_up().ok_or("link_status_unstable")? == up {
                return Ok(());
            }
            driver.poll()?;
            driver.reclaim_tx()?;
            core::hint::spin_loop();
        }
        Err(if up { "link_never_up" } else { "link_never_down" })
    };
    if driver.device.link_up() != Some(true) {
        return Err("link_down_at_start");
    }
    crate::serial::write_line("WOLFOS_VIRTIO_NET_LINK stage=down");
    wait_link(driver, false)?;
    let lease = driver.evidence.lease.ok_or("no_dhcp_lease")?;
    for sequence in PINGS + 1..=PINGS + DOWN_PINGS {
        driver.send_ping(gateway, sequence)?;
    }
    // Long enough for the gateway to have answered, had they gone out.
    driver.wait(|d| d.tx_free.iter().all(|free| *free), "tx_not_returned")?;
    let deadline = guest_ms()? + 500;
    while guest_ms()? < deadline {
        driver.poll()?;
    }
    let answered_while_down = (PINGS + 1..=PINGS + DOWN_PINGS).filter(|s| driver.pinged[usize::from(*s)]).count();
    crate::serial::write_line("WOLFOS_VIRTIO_NET_LINK stage=up");
    wait_link(driver, true)?;
    // Another network may be behind the cable now: confirm the lease.
    let extended = driver.evidence.dhcp_extended;
    let mut out = [0u8; dhcp::FRAME_BYTES];
    let length = driver.dhcp.link_restored(driver.dhcp_now, &mut out).map_err(|_| "dhcp_confirm")?;
    driver.send_dhcp(&out[..length])?;
    driver.wait(|d| d.evidence.dhcp_extended == extended + 1, "no_dhcp_confirmation")?;
    if driver.evidence.lease != Some(lease) || driver.dhcp.state() != dhcp::State::Bound(lease) {
        return Err("dhcp_confirmation_unexpected");
    }
    let after = PINGS + DOWN_PINGS + 1;
    driver.send_ping(gateway, after)?;
    driver.wait(|d| d.pinged[usize::from(after)], "no_echo_after_link_up")?;
    crate::serial::write_fmt(format_args!(
        "WOLFOS_VIRTIO_NET_LINK_OK down_seen=1 up_seen=1 sent_while_down={DOWN_PINGS} answered_while_down={answered_while_down} lease_confirmed=1 address={}.{}.{}.{} answered_after=1\n",
        lease.address.0[0], lease.address.0[1], lease.address.0[2], lease.address.0[3],
    ));
    if answered_while_down != 0 {
        return Err("answered_while_link_down");
    }
    Ok(())
}

/// Device handshake, queues and the exchange. The device is reset by the
/// caller whatever this reaches.
fn run(
    device: Device,
    frames: &Frames,
    evidence: &mut Evidence,
    random: &mut entropy::Generator,
    #[cfg(feature = "virtio-net-msix-smoke")] msix: &irq::Path,
) -> Result<(), &'static str> {
    if !device.reset() {
        return Err("reset_timeout");
    }
    device.write8(common::DEVICE_STATUS, status::ACKNOWLEDGE);
    device.write8(common::DEVICE_STATUS, status::ACKNOWLEDGE | status::DRIVER);
    let offered = device.features();
    evidence.offered = offered;
    // The link proof needs the link state; the others never ask for it.
    #[cfg(feature = "virtio-net-link-smoke")]
    let required = feature::VERSION_1 | feature::NET_MAC | feature::NET_STATUS;
    #[cfg(not(feature = "virtio-net-link-smoke"))]
    let required = feature::VERSION_1 | feature::NET_MAC;
    let accepted = virtio_pci::negotiate(offered, required, 0)
        .map_err(|_| "features_refused")?;
    evidence.accepted = accepted;
    device.accept(accepted);
    let driver_bits = status::ACKNOWLEDGE | status::DRIVER;
    device.write8(common::DEVICE_STATUS, driver_bits | status::FEATURES_OK);
    if device.status() & status::FEATURES_OK == 0 {
        return Err("features_not_ok");
    }
    evidence.num_queues = device.read16(common::NUM_QUEUES);
    if evidence.num_queues < 2 {
        return Err("too_few_queues");
    }
    #[cfg(feature = "virtio-net-msix-smoke")]
    {
        device.write16(common::MSIX_CONFIG, virtio_pci::NO_VECTOR);
        if device.read16(common::MSIX_CONFIG) != virtio_pci::NO_VECTOR {
            return Err("config_vector_not_cleared");
        }
    }
    let rx = set_up_queue(device, frames, RX_RING, RX_QUEUE)?;
    let tx = set_up_queue(device, frames, TX_RING, TX_QUEUE)?;
    evidence.rx_max = rx.max_size;
    evidence.tx_max = tx.max_size;
    let mac = device.mac().ok_or("config_generation_unstable")?;
    if mac.is_group() || mac == Mac::ZERO {
        return Err("mac_not_unicast");
    }
    evidence.mac = mac.0;
    // Unpredictable per boot (RFC 2131, section 4.1: "a random number"),
    // like the DNS id and source port; the DHCP and DNS lines name them,
    // and the validator matches the capture to those lines.
    evidence.dhcp_xid = random.u32().map_err(|_| "entropy_not_seeded")?;
    evidence.dns_id = random.u16().map_err(|_| "entropy_not_seeded")?;
    evidence.dns_port = random.u16_in(DNS_PORT_LOW, DNS_PORT_HIGH).map_err(|_| "entropy_not_seeded")?;
    // RFC 9293 section 3.4.1 and RFC 6056: an unpredictable initial
    // sequence number and an ephemeral port, apart from the DNS one.
    evidence.tcp_iss = random.u32().map_err(|_| "entropy_not_seeded")?;
    evidence.tcp_port = evidence.dns_port;
    while evidence.tcp_port == evidence.dns_port {
        evidence.tcp_port = random.u16_in(DNS_PORT_LOW, DNS_PORT_HIGH).map_err(|_| "entropy_not_seeded")?;
    }
    #[cfg(feature = "virtio-net-msix-smoke")]
    if !msix.unmask() {
        return Err("msix_unmask_readback");
    }
    device.write8(common::DEVICE_STATUS, driver_bits | status::FEATURES_OK | status::DRIVER_OK);
    if device.status() & (status::NEEDS_RESET | status::FAILED) != 0 {
        return Err("device_needs_reset");
    }

    let mut driver = Driver {
        direct: None,
        direct_port: 0,
        direct_reply: false,
        device,
        frames,
        rx,
        tx,
        tx_free: [true; TX_BUFFERS],
        host: Host::new(mac, Ipv4Addr::UNSPECIFIED),
        dhcp: dhcp::Client::new(mac, evidence.dhcp_xid),
        dhcp_now: 0,
        evidence: core::mem::take(evidence),
        pinged: [false; (PINGS + LINK_PINGS) as usize + 1],
        answered: [false; DATAGRAMS],
        tcp: None,
        tcp_echo: [0; TCP_BYTES],
    };
    let outcome = exchange(&mut driver);
    if driver.device.status() & (status::NEEDS_RESET | status::FAILED) != 0 && outcome.is_ok() {
        *evidence = driver.evidence;
        return Err("device_needs_reset");
    }
    *evidence = driver.evidence;
    outcome
}

/// The BAR all four structures live in, as (index, physical base); and
/// the pages of it they occupy.
fn check_regions(config: &[u8; 256], caps: &Capabilities) -> Result<(u8, u64, [bool; BAR_PAGES]), &'static str> {
    let bar = caps.common.bar;
    let needs = [
        (caps.common, virtio_pci::common::BYTES as u32),
        (caps.notify, caps.notify.length.min(PAGE as u32)),
        (caps.isr, 1),
        (caps.device, virtio_pci::NET_CONFIG_MAC),
    ];
    let mut pages = [false; BAR_PAGES];
    for (region, bytes) in needs {
        if region.bar != bar {
            return Err("structures_in_several_bars");
        }
        let page = region.offset as usize / PAGE;
        if page >= BAR_PAGES || region.offset as usize % PAGE + bytes as usize > PAGE {
            return Err("structure_outside_mapped_pages");
        }
        pages[page] = true;
    }
    // Notifications may reach past the first page of their structure only
    // if that page is the whole structure the driver uses.
    if caps.notify.length as usize > PAGE - caps.notify.offset as usize % PAGE {
        return Err("notify_structure_spans_pages");
    }
    let at = 0x10 + 4 * usize::from(bar);
    let dword = |at: usize| u32::from_le_bytes([config[at], config[at + 1], config[at + 2], config[at + 3]]);
    let low = dword(at);
    if low & 1 != 0 {
        return Err("bar_not_memory");
    }
    let base = match (low >> 1) & 3 {
        0 => u64::from(low & !0xf),
        2 if bar < 5 => u64::from(low & !0xf) | (u64::from(dword(at + 4)) << 32),
        _ => return Err("bar_type_unsupported"),
    };
    if base == 0 || base % PAGE as u64 != 0 {
        return Err("bar_not_assigned");
    }
    Ok((bar, base, pages))
}

/// Stop the device using the rings and mastering the bus, whatever `run`
/// reached.
fn quiesce(device: Device, function: PciAddress, original_command: u16) -> bool {
    let reset = device.reset();
    let command = original_command & !COMMAND_BUS_MASTER;
    config_write_u16(function, PCI_COMMAND, command);
    reset && (config_read_u32(function, PCI_COMMAND) as u16) == command
}

fn slot(page: usize) -> u64 {
    SLOT_BASE + (page * PAGE) as u64
}

fn unmap_all(mapper: &mut OffsetPageTable<'_>, base: u64, mapped: &mut [bool; BAR_PAGES]) -> bool {
    let mut unmapped = true;
    for page in 0..BAR_PAGES {
        if mapped[page] {
            unmapped &= unmap_device_page(mapper, slot(page), base + (page * PAGE) as u64);
            mapped[page] = false;
        }
    }
    unmapped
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

fn hex(bytes: [u8; 6]) -> [u8; 17] {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = [b':'; 17];
    for (index, byte) in bytes.iter().enumerate() {
        out[3 * index] = DIGITS[usize::from(byte >> 4)];
        out[3 * index + 1] = DIGITS[usize::from(byte & 0xf)];
    }
    out
}

/// BSP only, interrupts disabled, after the APs park.
pub fn verify(
    // Only the MSI-X flavor routes vectors to the BSP.
    #[cfg(feature = "virtio-net-msix-smoke")] bsp_lapic_id: u32,
    hhdm: u64,
    entries: &[&Entry],
) -> bool {
    x86_64::instructions::interrupts::disable();
    if !hpet_clock::init(hhdm, entries) {
        return fail("network_hpet");
    }
    // Seeded before the device is touched: without a working CPU source
    // the proof stops here, with nothing to undo.
    let mut random = match seed() {
        Ok(random) => random,
        Err(reason) => return fail(reason),
    };
    let Some(function) = pci::qemu_single_class_on_bus0(ETHERNET_CLASS) else {
        return fail("no_single_ethernet_function");
    };
    let config = config_snapshot(function);
    let caps = match virtio_pci::inspect(&config, virtio_pci::ID_NET, virtio_pci::NET_CONFIG_MAC) {
        Ok(caps) => caps,
        Err(_) => return fail("not_a_modern_virtio_net_function"),
    };
    let (bar, base, pages) = match check_regions(&config, &caps) {
        Ok(found) => found,
        Err(reason) => return fail(reason),
    };
    #[cfg(feature = "virtio-net-msix-smoke")]
    let windows = match irq::windows(&config, base, &pages) {
        Ok(windows) => windows,
        Err(reason) => return fail(reason),
    };
    let original_command = u16::from_le_bytes([config[4], config[5]]);
    // SAFETY: only the BSP changes the page tables; the APs and this CPU's
    // interrupt handlers never touch them, and no other mapper is live.
    let Some(mut mapper) = (unsafe { crate::paging::live_mapper(hhdm) }) else {
        return fail("invalid_cr3_or_hhdm");
    };
    let mut mapped = [false; BAR_PAGES];
    for page in (0..BAR_PAGES).filter(|&page| pages[page]) {
        if let Err(reason) = map_device_page(&mut mapper, hhdm, entries, slot(page), base + (page * PAGE) as u64) {
            unmap_all(&mut mapper, base, &mut mapped);
            return fail(reason);
        }
        mapped[page] = true;
    }
    let frames_before = pmm::statistics().allocated_frames;
    let Some(mut frames) = Frames::allocate(hhdm) else {
        unmap_all(&mut mapper, base, &mut mapped);
        return fail("frame_allocation_failed");
    };
    #[cfg(feature = "virtio-net-msix-smoke")]
    let msix_pages = match irq::map(&mut mapper, hhdm, entries, &windows, bsp_lapic_id) {
        Ok(mapped) => mapped,
        Err(reason) => {
            frames.release();
            unmap_all(&mut mapper, base, &mut mapped);
            return fail(reason);
        }
    };

    serial::write_fmt(format_args!(
        "WOLFOS_VIRTIO_NET_BEGIN bdf={:02x}:{:02x}.{} vendor={:#06x} device={:#06x} bar={} base={:#x} common={:#x} notify={:#x} multiplier={} isr={:#x} config={:#x} bus_master_was_on={}\n",
        function.bus,
        function.device,
        function.function,
        u16::from_le_bytes([config[0], config[1]]),
        u16::from_le_bytes([config[2], config[3]]),
        bar,
        base,
        caps.common.offset,
        caps.notify.offset,
        caps.notify_multiplier,
        caps.isr.offset,
        caps.device.offset,
        u8::from(original_command & COMMAND_BUS_MASTER != 0),
    ));

    // Memory decoding and bus mastering on, INTx off, for the proof only.
    config_write_u16(
        function,
        PCI_COMMAND,
        original_command | COMMAND_MEMORY | COMMAND_BUS_MASTER | COMMAND_INTX_DISABLE,
    );
    let device = Device { caps };
    let mut evidence = Evidence::default();
    #[cfg(not(feature = "virtio-net-msix-smoke"))]
    let outcome = run(device, &frames, &mut evidence, &mut random);
    #[cfg(feature = "virtio-net-msix-smoke")]
    let (outcome, delivery) = {
        let path = irq::Path::new(function, &windows, bsp_lapic_id);
        match irq::on(&path) {
            Ok(session) => {
                let outcome = run(device, &frames, &mut evidence, &mut random, &path);
                // Stop the queues before the entries change back, so no
                // message is in flight towards a restored entry.
                let stopped = device.reset();
                let delivery = irq::off(&path, &session);
                (if stopped { outcome } else { outcome.and(Err("reset_timeout")) }, Some(delivery))
            }
            Err(reason) => (Err(reason), None),
        }
    };
    let quiesced = quiesce(device, function, original_command);
    // Frames go back only once the device can no longer master the bus;
    // otherwise they are kept, as a device still running may write them.
    let returned = quiesced && frames.release() && pmm::statistics().allocated_frames == frames_before;
    let unmapped = unmap_all(&mut mapper, base, &mut mapped);
    #[cfg(feature = "virtio-net-msix-smoke")]
    let unmapped = irq::unmap(&mut mapper, msix_pages) && unmapped;

    if let Err(reason) = outcome {
        serial::write_fmt(format_args!(
            "WOLFOS_VIRTIO_NET_PROGRESS rx_frames={} tx_frames={} pings={} replies={}\n",
            evidence.rx_frames, evidence.tx_frames, evidence.pings, evidence.replies
        ));
        #[cfg(feature = "virtio-net-msix-smoke")]
        if let Some(delivery) = &delivery {
            delivery.diagnose(evidence.wakeups);
        }
        return fail(reason);
    }
    if !quiesced {
        return fail("device_not_quiesced");
    }
    if !returned {
        return fail("frames_not_returned");
    }
    if !unmapped {
        return fail("unmap_failed");
    }
    #[cfg(feature = "virtio-net-msix-smoke")]
    let delivery = match delivery {
        Some(delivery) => match delivery.check(evidence.wakeups) {
            Ok(()) => delivery,
            Err(reason) => {
                delivery.diagnose(evidence.wakeups);
                return fail(reason);
            }
        },
        None => return fail("msix_not_on"),
    };
    let mac = hex(evidence.mac);
    let gateway = hex(evidence.gateway);
    serial::write_fmt(format_args!(
        "WOLFOS_VIRTIO_NET_DEVICE mac={} features_offered={:#018x} features_accepted={:#018x} num_queues={} rx_max={} tx_max={} queue_size={}\n",
        core::str::from_utf8(&mac).unwrap_or("?"),
        evidence.offered,
        evidence.accepted,
        evidence.num_queues,
        evidence.rx_max,
        evidence.tx_max,
        QUEUE_SIZE,
    ));
    #[cfg(feature = "virtio-net-msix-smoke")]
    delivery.report(evidence.wakeups);
    let Some(lease) = evidence.lease else {
        return fail("no_dhcp_lease");
    };
    serial::write_fmt(format_args!(
        "WOLFOS_VIRTIO_NET_DHCP xid={:#010x} address={} server={} netmask={} router={} dns={} lease={} t1={} t2={} renewed_at={} rebound_at={} extended={} sent={}\n",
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
        return fail("no_dns_answer");
    };
    serial::write_fmt(format_args!(
        "WOLFOS_VIRTIO_NET_DNS id={:#06x} local_port={} name={} server={}:{} address={} addresses={} aliases={} ttl={}\n",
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
        return fail("no_tcp_connection");
    };
    serial::write_fmt(format_args!(
        "WOLFOS_VIRTIO_NET_TCP local_port={} iss={:#010x} server={}:{} mss={} sent_bytes={} echoed_bytes={} segments_sent={} segments_taken={} dropped={} retransmitted={} state={:?}\n",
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
        "WOLFOS_VIRTIO_NET_OK gateway={} pings={} datagrams={} replies={} batch={} rx_frames={} tx_frames={} answered={} ignored={} dropped={} max_tx_in_flight={} reset=1 bus_master_left=0 frames_returned=1 unmapped=1\n",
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
    true
}

/// The MSI-X path of `virtio-net-msix-smoke` (ADR-0215): two table entries
/// aimed at the BSP, their handlers, and putting everything back.
#[cfg(feature = "virtio-net-msix-smoke")]
pub mod irq {
    use core::arch::asm;
    use core::sync::atomic::{AtomicU64, Ordering};
    use limine::memmap::Entry;
    use x86_64::structures::idt::InterruptStackFrame;
    use x86_64::structures::paging::OffsetPageTable;

    use super::{BAR_PAGES, PAGE, SLOT_BASE};
    use crate::bsp_lapic_slot::{self as lapic, read as lapic_read, write as lapic_write};
    use crate::ioapic_probe::{map_device_page, unmap_device_page};
    use crate::lapic_irq_layout;
    use crate::msi_layout::{
        MSIX_ENTRY_ADDRESS_HIGH, MSIX_ENTRY_ADDRESS_LOW, MSIX_ENTRY_DATA, MSIX_ENTRY_VECTOR_CONTROL,
        MSIX_VECTOR_MASKED, MsixCapability, MsixWindow, find_msi, find_msix, msix_entry_field,
        msix_pba_window_any_bar, msix_pending_bit, msix_table_window_any_bar, xapic_message,
    };
    use crate::pci::{PciAddress, config_read_u16};
    use crate::qemu_pci_write::config_write_u16;
    use crate::serial;

    /// Priority class 4, like the other single-CPU MSI proofs; unused by
    /// the 8259 under firmware defaults and by the kernel remap.
    pub const RX_VECTOR: u8 = 0x46;
    pub const TX_VECTOR: u8 = 0x47;
    pub const SPURIOUS_VECTOR: u8 = 0xff;
    const RX_ENTRY: u16 = 0;
    const TX_ENTRY: u16 = 1;
    const ENTRIES: u16 = 2;
    const TABLE_SLOT: u64 = SLOT_BASE + (BAR_PAGES * PAGE) as u64;
    const PBA_SLOT: u64 = TABLE_SLOT + PAGE as u64;
    const SETTLE_SPINS: u64 = 4_000_000;
    const PIC_MASTER_DATA: u16 = 0x21;
    const PIC_SLAVE_DATA: u16 = 0xa1;
    const FIELDS: [u32; 4] = [
        MSIX_ENTRY_ADDRESS_LOW,
        MSIX_ENTRY_ADDRESS_HIGH,
        MSIX_ENTRY_DATA,
        MSIX_ENTRY_VECTOR_CONTROL,
    ];

    static RX: AtomicU64 = AtomicU64::new(0);
    static TX: AtomicU64 = AtomicU64::new(0);
    static EOIS: AtomicU64 = AtomicU64::new(0);
    static SPURIOUS: AtomicU64 = AtomicU64::new(0);

    fn eoi() {
        let (offset, value) = lapic_irq_layout::eoi_write();
        lapic_write(offset, value);
        EOIS.fetch_add(1, Ordering::AcqRel);
    }

    /// The receive queue's message: counted and acknowledged. The driver
    /// itself takes the used entries once the wait sees the count move.
    pub extern "x86-interrupt" fn rx(_frame: InterruptStackFrame) {
        RX.fetch_add(1, Ordering::AcqRel);
        eoi();
    }

    pub extern "x86-interrupt" fn tx(_frame: InterruptStackFrame) {
        TX.fetch_add(1, Ordering::AcqRel);
        eoi();
    }

    /// Spurious LAPIC interrupts are counted and never acknowledged.
    pub extern "x86-interrupt" fn spurious(_frame: InterruptStackFrame) {
        SPURIOUS.fetch_add(1, Ordering::AcqRel);
    }

    /// The MSI-X table entry serving virtqueue `index`.
    pub const fn entry_for(index: u16) -> u16 {
        if index == super::RX_QUEUE { RX_ENTRY } else { TX_ENTRY }
    }

    pub fn messages() -> u64 {
        RX.load(Ordering::Acquire) + TX.load(Ordering::Acquire)
    }

    /// IF=1 until a message arrives past `seen`, out of `budget` spins.
    pub fn wait_past(seen: u64, budget: &mut u64) -> bool {
        x86_64::instructions::interrupts::enable();
        let mut arrived = false;
        while *budget > 0 {
            *budget -= 1;
            if messages() > seen {
                arrived = true;
                break;
            }
            core::hint::spin_loop();
        }
        x86_64::instructions::interrupts::disable();
        arrived
    }

    fn outb(port: u16, value: u8) {
        // SAFETY: legacy PIC data ports on the BSP at CPL0, QEMU-only flavor.
        unsafe {
            asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags));
        }
    }

    fn inb(port: u16) -> u8 {
        let value: u8;
        // SAFETY: as for `outb`; reading a PIC mask has no side effect.
        unsafe {
            asm!("in al, dx", in("dx") port, lateout("al") value, options(nomem, nostack, preserves_flags));
        }
        value
    }

    fn pic_masks() -> u16 {
        u16::from(inb(PIC_MASTER_DATA)) | (u16::from(inb(PIC_SLAVE_DATA)) << 8)
    }

    fn set_pic_masks(masks: u16) {
        outb(PIC_MASTER_DATA, masks as u8);
        outb(PIC_SLAVE_DATA, (masks >> 8) as u8);
    }

    /// Where the first two entries and their pending bits are.
    pub struct Windows {
        cap: MsixCapability,
        table: MsixWindow,
        pba: MsixWindow,
    }

    /// MSI-X present and off, MSI off, both structures on pages that hold
    /// none of the virtio structures.
    pub fn windows(config: &[u8; 256], base: u64, pages: &[bool; BAR_PAGES]) -> Result<Windows, &'static str> {
        let cap = find_msix(config).map_err(|error| error.reason())?;
        if cap.enabled() {
            return Err("msix_already_enabled");
        }
        if find_msi(config).is_ok_and(|msi| msi.enabled()) {
            return Err("msi_already_enabled");
        }
        let table = msix_table_window_any_bar(config, cap, ENTRIES).map_err(|error| error.reason())?;
        let pba = msix_pba_window_any_bar(config, cap, ENTRIES).map_err(|error| error.reason())?;
        let shared = |page: u64| (0..BAR_PAGES).any(|index| pages[index] && base + (index * PAGE) as u64 == page);
        if shared(table.page) || shared(pba.page) {
            return Err("msix_shares_a_structure_page");
        }
        Ok(Windows { cap, table, pba })
    }

    /// What `map` mapped, for `unmap`.
    pub struct Mapped {
        table: u64,
        pba: Option<u64>,
        lapic: Option<u64>,
    }

    pub fn map(
        mapper: &mut OffsetPageTable<'_>,
        hhdm: u64,
        entries: &[&Entry],
        windows: &Windows,
        bsp_lapic_id: u32,
    ) -> Result<Mapped, &'static str> {
        map_device_page(mapper, hhdm, entries, TABLE_SLOT, windows.table.page)?;
        let mut mapped = Mapped { table: windows.table.page, pba: None, lapic: None };
        if windows.pba.page != windows.table.page {
            if let Err(reason) = map_device_page(mapper, hhdm, entries, PBA_SLOT, windows.pba.page) {
                unmap(mapper, mapped);
                return Err(reason);
            }
            mapped.pba = Some(windows.pba.page);
        }
        match lapic::map(mapper, hhdm, entries, bsp_lapic_id) {
            Ok(base) => mapped.lapic = Some(base),
            Err(reason) => {
                unmap(mapper, mapped);
                return Err(reason);
            }
        }
        Ok(mapped)
    }

    pub fn unmap(mapper: &mut OffsetPageTable<'_>, mapped: Mapped) -> bool {
        let lapic = mapped.lapic.is_none_or(|base| lapic::unmap(mapper, base));
        let pba = mapped.pba.is_none_or(|page| unmap_device_page(mapper, PBA_SLOT, page));
        lapic & pba & unmap_device_page(mapper, TABLE_SLOT, mapped.table)
    }

    /// The function's MSI-X control word and first two entries, mapped UC.
    pub struct Path {
        function: PciAddress,
        cap: MsixCapability,
        table: u64,
        pba: u64,
        apic: u32,
    }

    impl Path {
        pub fn new(function: PciAddress, windows: &Windows, apic: u32) -> Self {
            let pba_slot = if windows.pba.page == windows.table.page { TABLE_SLOT } else { PBA_SLOT };
            Path {
                function,
                cap: windows.cap,
                table: TABLE_SLOT + u64::from(windows.table.offset),
                pba: pba_slot + u64::from(windows.pba.offset),
                apic,
            }
        }
        fn read(&self, entry: u16, field: u32) -> u32 {
            // SAFETY: `msix_table_window_any_bar` proved both entries lie on
            // the page mapped UC at TABLE_SLOT while the proof runs.
            unsafe { ((self.table + u64::from(msix_entry_field(entry, field))) as *const u32).read_volatile() }
        }
        fn write(&self, entry: u16, field: u32, value: u32) {
            // SAFETY: as for `read`.
            unsafe { ((self.table + u64::from(msix_entry_field(entry, field))) as *mut u32).write_volatile(value) }
        }
        fn pending(&self, entry: u16) -> bool {
            let (offset, bit) = msix_pending_bit(entry);
            // SAFETY: `msix_pba_window_any_bar` proved the dword is on a
            // mapped page; reading the PBA has no side effect.
            unsafe { ((self.pba + u64::from(offset)) as *const u32).read_volatile() & bit != 0 }
        }
        fn mask(&self, entry: u16, masked: bool) -> bool {
            let value = if masked { MSIX_VECTOR_MASKED } else { 0 };
            self.write(entry, MSIX_ENTRY_VECTOR_CONTROL, value);
            self.read(entry, MSIX_ENTRY_VECTOR_CONTROL) & MSIX_VECTOR_MASKED == value
        }
        /// Aim the (masked) entry at the BSP on `vector`; read back.
        fn aim(&self, entry: u16, vector: u8) -> bool {
            let Ok((low, high, data)) = xapic_message(vector, self.apic) else {
                return false;
            };
            self.write(entry, MSIX_ENTRY_ADDRESS_LOW, low);
            self.write(entry, MSIX_ENTRY_ADDRESS_HIGH, high);
            self.write(entry, MSIX_ENTRY_DATA, u32::from(data));
            self.read(entry, MSIX_ENTRY_ADDRESS_LOW) == low
                && self.read(entry, MSIX_ENTRY_ADDRESS_HIGH) == high
                && self.read(entry, MSIX_ENTRY_DATA) == u32::from(data)
        }
        fn control(&self) -> u16 {
            config_read_u16(self.function, self.cap.control_offset())
        }
        fn set_control(&self, value: u16) -> bool {
            config_write_u16(self.function, self.cap.control_offset(), value);
            self.control() == value
        }
        fn save(&self, entry: u16) -> [u32; 4] {
            FIELDS.map(|field| self.read(entry, field))
        }
        /// Put the entry back, masked while its message changes.
        fn restore(&self, entry: u16, saved: &[u32; 4]) -> bool {
            let mut restored = self.mask(entry, true);
            for (field, value) in FIELDS.iter().zip(saved).take(3) {
                self.write(entry, *field, *value);
                restored &= self.read(entry, *field) == *value;
            }
            self.write(entry, MSIX_ENTRY_VECTOR_CONTROL, saved[3]);
            restored && self.read(entry, MSIX_ENTRY_VECTOR_CONTROL) == saved[3]
        }
        /// Let both entries deliver; called just before DRIVER_OK.
        pub fn unmask(&self) -> bool {
            self.mask(RX_ENTRY, false) && self.mask(TX_ENTRY, false)
        }
    }

    /// Everything `on` changed, for `off` to put back.
    pub struct Session {
        svr: u32,
        pic: u16,
        control: u16,
        entries: [[u32; 4]; ENTRIES as usize],
    }

    /// Both entries aimed and still masked, MSI-X enabled, the LAPIC
    /// software-enabled and the 8259 masked. On any failure everything is
    /// put back before returning.
    pub fn on(path: &Path) -> Result<Session, &'static str> {
        if lapic::tpr_blocks(RX_VECTOR) || lapic::tpr_blocks(TX_VECTOR) {
            return Err("tpr_blocks_vector");
        }
        if !lapic::vector_idle(RX_VECTOR) || !lapic::vector_idle(TX_VECTOR) {
            return Err("vector_busy_before_msix");
        }
        let svr_offset = lapic_irq_layout::SPURIOUS_VECTOR_OFFSET;
        let session = Session {
            svr: lapic_read(svr_offset),
            pic: pic_masks(),
            control: path.control(),
            entries: [path.save(RX_ENTRY), path.save(TX_ENTRY)],
        };
        let enabled_svr = lapic_irq_layout::enabled_svr(session.svr, SPURIOUS_VECTOR, RX_VECTOR)
            .map_err(|_| "invalid_svr")?;
        set_pic_masks(0xffff);
        lapic_write(svr_offset, enabled_svr);
        for count in [&RX, &TX, &EOIS, &SPURIOUS] {
            count.store(0, Ordering::Release);
        }
        let programmed = path.mask(RX_ENTRY, true)
            && path.mask(TX_ENTRY, true)
            && path.aim(RX_ENTRY, RX_VECTOR)
            && path.aim(TX_ENTRY, TX_VECTOR)
            && path.set_control(path.cap.enabled_unmasked());
        if !programmed {
            off(path, &session);
            return Err("msix_programming_readback");
        }
        Ok(session)
    }

    /// How the exchange's completions reached the driver.
    pub struct Delivery {
        table_size: u16,
        apic: u32,
        enabled: bool,
        rx: u64,
        tx: u64,
        eois: u64,
        spurious: u64,
        pending_after: bool,
        lapic_idle: bool,
        restored: bool,
    }

    /// The device has been reset: let any message in flight land, then put
    /// the entries, the control word, the SVR and the 8259 masks back.
    pub fn off(path: &Path, session: &Session) -> Delivery {
        let enabled = path.control() == path.cap.enabled_unmasked();
        x86_64::instructions::interrupts::enable();
        for _ in 0..SETTLE_SPINS {
            core::hint::spin_loop();
        }
        x86_64::instructions::interrupts::disable();
        let masked = path.mask(RX_ENTRY, true) & path.mask(TX_ENTRY, true);
        let pending_after = path.pending(RX_ENTRY) || path.pending(TX_ENTRY);
        let mut restored = masked
            & path.restore(RX_ENTRY, &session.entries[0])
            & path.restore(TX_ENTRY, &session.entries[1]);
        restored &= path.set_control(session.control);
        let lapic_idle = lapic::vector_idle(RX_VECTOR) && lapic::vector_idle(TX_VECTOR);
        let svr_offset = lapic_irq_layout::SPURIOUS_VECTOR_OFFSET;
        lapic_write(svr_offset, session.svr);
        set_pic_masks(session.pic);
        restored &= lapic_read(svr_offset) == session.svr && pic_masks() == session.pic;
        Delivery {
            table_size: path.cap.table_size(),
            apic: path.apic,
            enabled,
            rx: RX.load(Ordering::Acquire),
            tx: TX.load(Ordering::Acquire),
            eois: EOIS.load(Ordering::Acquire),
            spurious: SPURIOUS.load(Ordering::Acquire),
            pending_after,
            lapic_idle,
            restored,
        }
    }

    impl Delivery {
        /// Both queues signalled, every message acknowledged once, every
        /// wake earned by a message, nothing spurious or left behind, and
        /// every register put back.
        pub fn check(&self, wakeups: u64) -> Result<(), &'static str> {
            if !self.restored {
                return Err("msix_state_not_restored");
            }
            if !self.enabled {
                return Err("msix_not_enabled");
            }
            if self.rx == 0 || self.tx == 0 {
                return Err("queue_never_signalled");
            }
            if self.eois != self.rx + self.tx {
                return Err("interrupt_not_acknowledged");
            }
            if wakeups == 0 || wakeups > self.rx + self.tx {
                return Err("wakeups_without_messages");
            }
            if self.spurious != 0 || self.pending_after || !self.lapic_idle {
                return Err("interrupt_state_left_behind");
            }
            Ok(())
        }

        /// The raw counts, printed when the proof fails.
        pub fn diagnose(&self, wakeups: u64) {
            serial::write_fmt(format_args!(
                "WOLFOS_VIRTIO_NET_MSIX_PROGRESS enabled={} rx_messages={} tx_messages={} eoi={} wakeups={} spurious={} pending_after={} lapic_idle={} restored={}\n",
                u8::from(self.enabled), self.rx, self.tx, self.eois, wakeups, self.spurious,
                u8::from(self.pending_after), u8::from(self.lapic_idle), u8::from(self.restored),
            ));
        }

        pub fn report(&self, wakeups: u64) {
            serial::write_fmt(format_args!(
                "WOLFOS_VIRTIO_NET_MSIX table_size={} entries={} rx_vector={:#x} tx_vector={:#x} config_vector=none apic={} rx_messages={} tx_messages={} eoi={} wakeups={} spurious={} pending_after=0 lapic_idle=1 restored=1\n",
                self.table_size, ENTRIES, RX_VECTOR, TX_VECTOR, self.apic, self.rx, self.tx, self.eois, wakeups, self.spurious,
            ));
        }
    }
}
