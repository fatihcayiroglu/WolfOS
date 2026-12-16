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
//! - asks QEMU's user-mode network for its gateway's address with ARP,
//!   pings the gateway, and sends UDP datagrams to the gateway's port that
//!   QEMU forwards to the host, each answered by the validator's echo
//!   server; the last few are sent before any answer is read,
//! - answers ARP and ping for its own address through `net::Host`.
//!
//! It then resets the device so it stops using the rings, clears bus
//! mastering, unmaps every page and returns every frame. Completions are
//! polled; no interrupt is enabled. The validator checks the packets
//! independently from QEMU's packet capture and its echo server's log.
//!
//! This is a proof flavor, not production binding: the device reads and
//! writes kernel frames by physical address without an IOMMU domain, so
//! `driver_security::native_binding_available` stays false. It shows only
//! that the code works with QEMU's model of the device.

use core::sync::atomic::{Ordering, fence};
use limine::memmap::Entry;
use x86_64::structures::paging::OffsetPageTable;

use crate::ioapic_probe::{live_mapper, map_device_page, unmap_device_page};
use crate::net::{self, ArpOp, Ethernet, Handled, Host, Ipv4, Ipv4Addr, Mac};
use crate::pci::{self, PciAddress, config_read_u32, config_snapshot};
use crate::qemu_pci_write::config_write_u16;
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
const PING_DATA: &[u8] = b"WOLFOS-VIRTIO-NET-PING-0123456789";
const ROUND_TRIPS: usize = 20;
const BATCH: usize = TX_BUFFERS;
const DATAGRAMS: usize = ROUND_TRIPS + BATCH;
const REQUEST_TAG: &[u8] = b"WOLFOS-NET-";
const REPLY_TAG: &[u8] = b"ECHO:";

/// Polls per wait. QEMU answers from its main loop, so the polling CPU
/// only waits for another host thread.
const WAIT_SPINS: u64 = 400_000_000 / 64;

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
}

struct Driver<'a> {
    device: Device,
    frames: &'a Frames,
    rx: Live,
    tx: Live,
    tx_free: [bool; TX_BUFFERS],
    host: Host,
    evidence: Evidence,
    /// Echo replies seen, by sequence number.
    pinged: [bool; PINGS as usize + 1],
    /// UDP answers seen, by datagram number.
    answered: [bool; DATAGRAMS],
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
        if let Some(sequence) = echo_reply(frame, self.host.mac) {
            if sequence == 0 || sequence > PINGS || self.pinged[usize::from(sequence)] {
                return Err("unexpected_echo_reply");
            }
            self.pinged[usize::from(sequence)] = true;
            self.evidence.pings += 1;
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
    // Let the device finish with every transmit buffer.
    driver.wait(|d| d.tx_free.iter().all(|free| *free), "tx_not_returned")?;
    Ok(())
}

/// Device handshake, queues and the exchange. The device is reset by the
/// caller whatever this reaches.
fn run(device: Device, frames: &Frames, evidence: &mut Evidence) -> Result<(), &'static str> {
    if !device.reset() {
        return Err("reset_timeout");
    }
    device.write8(common::DEVICE_STATUS, status::ACKNOWLEDGE);
    device.write8(common::DEVICE_STATUS, status::ACKNOWLEDGE | status::DRIVER);
    let offered = device.features();
    evidence.offered = offered;
    let accepted = virtio_pci::negotiate(offered, feature::VERSION_1 | feature::NET_MAC, 0)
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
    let rx = set_up_queue(device, frames, RX_RING, RX_QUEUE)?;
    let tx = set_up_queue(device, frames, TX_RING, TX_QUEUE)?;
    evidence.rx_max = rx.max_size;
    evidence.tx_max = tx.max_size;
    let mac = device.mac().ok_or("config_generation_unstable")?;
    if mac.is_group() || mac == Mac::ZERO {
        return Err("mac_not_unicast");
    }
    evidence.mac = mac.0;
    device.write8(common::DEVICE_STATUS, driver_bits | status::FEATURES_OK | status::DRIVER_OK);
    if device.status() & (status::NEEDS_RESET | status::FAILED) != 0 {
        return Err("device_needs_reset");
    }

    let mut driver = Driver {
        device,
        frames,
        rx,
        tx,
        tx_free: [true; TX_BUFFERS],
        host: Host::new(mac, GUEST_IP),
        evidence: core::mem::take(evidence),
        pinged: [false; PINGS as usize + 1],
        answered: [false; DATAGRAMS],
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
pub fn verify(hhdm: u64, entries: &[&Entry]) -> bool {
    x86_64::instructions::interrupts::disable();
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
    let original_command = u16::from_le_bytes([config[4], config[5]]);
    let Some(mut mapper) = live_mapper(hhdm) else {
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
    let outcome = run(device, &frames, &mut evidence);
    let quiesced = quiesce(device, function, original_command);
    let returned = frames.release() && pmm::statistics().allocated_frames == frames_before;
    let unmapped = unmap_all(&mut mapper, base, &mut mapped);

    if let Err(reason) = outcome {
        serial::write_fmt(format_args!(
            "WOLFOS_VIRTIO_NET_PROGRESS rx_frames={} tx_frames={} pings={} replies={}\n",
            evidence.rx_frames, evidence.tx_frames, evidence.pings, evidence.replies
        ));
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
