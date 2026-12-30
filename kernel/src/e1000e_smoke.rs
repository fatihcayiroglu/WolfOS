//! QEMU proof of WolfOS's Intel 82574L Ethernet driver (ADR-0428), behind
//! Intel VT-d (`vtd_driver_proof`) or AMD-Vi (`amdvi_driver_proof`) only: the
//! controller never masters the bus untranslated.
//!
//! `wolfos_model::e1000e` holds the driver's logic. Here it gets the mapped
//! registers and one receive and one transmit ring on I/O virtual addresses,
//! and `net_session` runs over it: DHCP, ARP, ping, UDP, TCP, DNS, and the
//! cable pulled and put back. The probes then receive a frame at addresses
//! the domain denies. Completions are polled; no interrupt is enabled. The
//! desktop flavor runs WolfDesktop over the driver in the session's place
//! (ADR-0431).

use core::sync::atomic::{Ordering, fence};
use limine::memmap::Entry;
use wolfos_model::e1000e::{self, BUFFER_BYTES, PAGES, Registers as _, RingAt};

use crate::hpet_clock;
use crate::net::{self, Mac};
#[cfg(net_session)]
use crate::net_session::{self as session, Session};
use crate::nic::{self, Nic, TX_BUFFERS, WAIT_SPINS};
use crate::pci::{PciAddress, config_read_u32};
use crate::qemu_pci_write::config_write_u16;
use crate::{pmm, serial};
#[cfg(protected_desktop)]
use crate::device_bell::{self, Watch};

#[cfg(not(protected_desktop))]
pub(crate) const TAG: &str = "E1000E";
pub(crate) const NAME: &str = "e1000e";
pub(crate) const CLASS: u32 = 0x02_00_00;
pub(crate) const PCI_COMMAND: u8 = 0x04;
pub(crate) const COMMAND_MEMORY: u16 = 1 << 1;
pub(crate) const COMMAND_BUS_MASTER: u16 = 1 << 2;
pub(crate) const COMMAND_INTX_DISABLE: u16 = 1 << 10;

const PAGE: usize = 4096;
/// Slots for the register pages, then the unit's; no other proof that uses
/// these runs in the same build.
const REGISTER_SLOT: u64 = 0x0000_4000_0050_0000;
#[cfg(not(protected_desktop))]
pub(crate) const IOMMU_SLOT: u64 = REGISTER_SLOT + (PAGES.len() * PAGE) as u64;

const RX_DESCRIPTORS: usize = 16;
const TX_DESCRIPTORS: usize = 8;
const PER_PAGE: usize = PAGE / BUFFER_BYTES as usize;

/// Frame roles.
const RX_RING: usize = 0;
const TX_RING: usize = 1;
const RX_DATA: usize = 2;
const TX_DATA: usize = RX_DATA + RX_DESCRIPTORS / PER_PAGE;
pub(crate) const READ_TARGET: usize = TX_DATA + TX_BUFFERS / PER_PAGE;
pub(crate) const REVOKED: usize = READ_TARGET + 1;
pub(crate) const FRAMES: usize = REVOKED + 1;
/// Least access each frame role needs: (device reads, device writes).
pub(crate) const ROLE_ACCESS: [(bool, bool); FRAMES] = {
    let mut access = [(false, true); FRAMES]; // received frames
    access[RX_RING] = (true, true);
    access[TX_RING] = (true, true);
    let mut role = TX_DATA;
    while role < READ_TARGET {
        access[role] = (true, false);
        role += 1;
    }
    access
};
/// The status of a frame that never came.
const LOST: u16 = 0xffff;
#[cfg(net_session)]
const LINK_WAIT_MS: u64 = 5_000;
const PROBE_WAIT_MS: u64 = 1_000;

pub(crate) struct Frames {
    pub(crate) phys: [u64; FRAMES],
    pub(crate) dma: [u64; FRAMES],
    hhdm: u64,
    count: usize,
}

impl Frames {
    pub(crate) fn allocate(hhdm: u64) -> Option<Self> {
        let mut frames = Self { phys: [0; FRAMES], dma: [0; FRAMES], hhdm, count: 0 };
        while frames.count < FRAMES {
            let Some(frame) = pmm::allocate_frame() else {
                let _ = frames.release();
                return None;
            };
            frames.phys[frames.count] = frame;
            frames.dma[frames.count] = frame;
            frames.count += 1;
            frames.page(frames.count - 1).fill(0);
        }
        Some(frames)
    }

    pub(crate) fn page(&self, role: usize) -> &'static mut [u8; PAGE] {
        assert!(role < self.count);
        // SAFETY: the frame was allocated for this proof and is mapped by
        // the HHDM; each caller holds one role's reference at a time.
        unsafe { &mut *((self.hhdm + self.phys[role]) as *mut [u8; PAGE]) }
    }

    pub(crate) fn release(&mut self) -> bool {
        let mut released = true;
        while self.count > 0 {
            self.count -= 1;
            released &= pmm::free_frame(self.phys[self.count]).is_ok();
        }
        released
    }

    /// Buffer `index` of the area at `role`: its address for the device and
    /// its bytes for the driver.
    fn buffer(&self, role: usize, index: usize) -> (u64, &'static mut [u8]) {
        let (page, at) = (role + index / PER_PAGE, index % PER_PAGE * BUFFER_BYTES as usize);
        (self.dma[page] + at as u64, &mut self.page(page)[at..at + BUFFER_BYTES as usize])
    }

    fn ring(&self, role: usize) -> Ring {
        Ring((self.hhdm + self.phys[role]) as *mut u32)
    }
}

/// A ring's page, which the controller writes too.
struct Ring(*mut u32);

impl e1000e::Memory for Ring {
    fn read(&self, word: usize) -> u32 {
        assert!(word < PAGE / 4);
        // SAFETY: inside the proof's own frame, mapped by the HHDM; volatile
        // because the controller writes it.
        unsafe { self.0.add(word).read_volatile() }
    }
    fn write(&mut self, word: usize, value: u32) {
        assert!(word < PAGE / 4);
        // SAFETY: as in `read`.
        unsafe { self.0.add(word).write_volatile(value) }
    }
}

/// The controller's registers, mapped by the translation proof.
struct Regs;

impl Regs {
    fn at(register: u32) -> u64 {
        let page = PAGES.iter().position(|page| *page == register & !0xfff);
        assert!(page.is_some() && register % 4 == 0, "a register the driver does not map");
        REGISTER_SLOT + (page.unwrap_or(0) * PAGE) as u64 + u64::from(register & 0xfff)
    }
}

impl e1000e::Registers for Regs {
    fn read(&self, register: u32) -> u32 {
        // SAFETY: `at` names an aligned register in a page `register_pages`
        // had mapped uncached for the whole proof.
        unsafe { (Self::at(register) as *const u32).read_volatile() }
    }
    fn write(&mut self, register: u32, value: u32) {
        // SAFETY: as in `read`.
        unsafe { (Self::at(register) as *mut u32).write_volatile(value) }
    }
    fn pause(&mut self, milliseconds: u32) {
        // One more, as the first may be almost over.
        let _ = until(u64::from(milliseconds) + 1, || false);
    }
}

/// Wait up to `milliseconds` for `done`; the spin count bounds a stopped clock.
fn until(milliseconds: u64, mut done: impl FnMut() -> bool) -> bool {
    let start = hpet_clock::now_ms();
    for _ in 0..WAIT_SPINS {
        if done() {
            return true;
        }
        match (start, hpet_clock::now_ms()) {
            (Some(start), Some(now)) if now.wrapping_sub(start) < milliseconds => core::hint::spin_loop(),
            _ => break,
        }
    }
    false
}

/// BAR0's pages, by (slot, physical address).
pub(crate) fn register_pages(config: &[u8; 256]) -> Result<([(u64, u64); 4], usize), &'static str> {
    let dword = |at: usize| u32::from_le_bytes([config[at], config[at + 1], config[at + 2], config[at + 3]]);
    if dword(0) != u32::from(e1000e::DEVICE_82574L) << 16 | u32::from(e1000e::VENDOR) {
        return Err("not_an_82574l");
    }
    let low = dword(0x10);
    // The 82574L's registers are 128 KiB of 32-bit memory.
    if low & 0xf != 0 || low == 0 || low % (128 << 10) != 0 {
        return Err("bar0_not_assigned");
    }
    let mut pages = [(0, 0); PAGES.len()];
    for (index, (slot, page)) in pages.iter_mut().zip(PAGES).enumerate() {
        *slot = (REGISTER_SLOT + (index * PAGE) as u64, u64::from(low) + u64::from(page));
    }
    Ok((pages, PAGES.len()))
}

/// The driver over its rings and buffers: descriptor `n` of the receive ring
/// always has buffer `n`; a transmit descriptor remembers its buffer.
struct Port<'a> {
    frames: &'a Frames,
    rx: e1000e::Receive<RX_DESCRIPTORS>,
    tx: e1000e::Transmit<TX_DESCRIPTORS>,
    tx_buffer: [usize; TX_DESCRIPTORS],
    tx_free: [bool; TX_BUFFERS],
    /// Its interrupts, how many there were before the last look, and whether that
    /// look took a cause.
    #[cfg(protected_desktop)]
    watch: (Watch, u64, bool),
}

fn ring_at(frames: &Frames, role: usize, descriptors: usize) -> RingAt {
    RingAt { address: frames.dma[role], descriptors }
}

impl<'a> Port<'a> {
    fn new(frames: &'a Frames) -> Self {
        Self {
            frames,
            rx: e1000e::Receive::new(),
            tx: e1000e::Transmit::new(),
            tx_buffer: [0; TX_DESCRIPTORS],
            tx_free: [true; TX_BUFFERS],
            #[cfg(protected_desktop)]
            watch: (Watch::new(device_bell::Of::Network), 0, false),
        }
    }

    /// Give the controller one more buffer, or `target` in its place.
    fn post(&mut self, target: Option<u64>) -> Result<(), &'static str> {
        let buffer = target.unwrap_or(self.frames.buffer(RX_DATA, self.rx.free()).0);
        let tail = self.rx.post(&mut self.frames.ring(RX_RING), buffer).map_err(e1000e::Error::reason)?;
        Regs.write(e1000e::RDT, tail);
        Ok(())
    }
}

impl Nic for Port<'_> {
    #[cfg(net_session)]
    const TAG: &'static str = TAG;

    fn send(&mut self, build: impl FnOnce(&mut [u8]) -> Result<usize, net::Error>) -> Result<(), &'static str> {
        let mut free = None;
        for _ in 0..WAIT_SPINS {
            self.reclaim()?;
            free = self.tx_free.iter().position(|free| *free).zip(self.tx.free());
            if free.is_some() {
                break;
            }
            core::hint::spin_loop();
        }
        let (buffer, descriptor) = free.ok_or("tx_buffer_never_returned")?;
        let (address, bytes) = self.frames.buffer(TX_DATA, buffer);
        let length = build(&mut bytes[..net::ETH_MAX_FRAME]).map_err(|_| "tx_build")?;
        let tail =
            self.tx.send(&mut self.frames.ring(TX_RING), address, length).map_err(e1000e::Error::reason)?;
        self.tx_free[buffer] = false;
        self.tx_buffer[descriptor] = buffer;
        Regs.write(e1000e::TDT, tail);
        Ok(())
    }

    fn receive(&mut self, frame: &mut [u8; net::ETH_MAX_FRAME]) -> Result<Option<usize>, &'static str> {
        loop {
            let Some(received) = self.rx.take(&self.frames.ring(RX_RING)).map_err(e1000e::Error::reason)? else {
                return Ok(None);
            };
            if let Some(length) = received.length {
                let (_, bytes) = self.frames.buffer(RX_DATA, received.index);
                frame[..length].copy_from_slice(&bytes[..length]);
            }
            self.post(None)?;
            // A damaged frame is lost, as on any wire.
            if received.length.is_some() {
                return Ok(received.length);
            }
        }
    }

    fn reclaim(&mut self) -> Result<(), &'static str> {
        while let Some(descriptor) = self.tx.reclaim(&self.frames.ring(TX_RING)) {
            self.tx_free[self.tx_buffer[descriptor]] = true;
        }
        Ok(())
    }

    fn in_flight(&self) -> usize {
        self.tx.in_flight()
    }

    fn link_up(&self) -> Option<bool> {
        Some(e1000e::link(&Regs).up)
    }

    #[cfg(protected_desktop)]
    fn look(&mut self) {
        if device_bell::armed(device_bell::Of::Network) {
            self.watch.1 = self.watch.0.rings();
            // Before the rings: what comes after this interrupts again.
            self.watch.2 = e1000e::heard(&mut Regs);
        }
    }

    #[cfg(protected_desktop)]
    fn looked(&mut self, found: bool) {
        self.watch.0.looked(self.watch.1, self.watch.2, found);
    }

    #[cfg(protected_desktop)]
    fn tells(&self) -> bool {
        self.watch.0.trusted()
    }
}

/// The live controller, for the probes.
pub(crate) struct Io<'a, 'b> {
    port: &'a mut Port<'b>,
    mac: Mac,
    sequence: u16,
}

impl Io<'_, '_> {
    /// Have the controller store one frame, the gateway's answer to a ping,
    /// at the device address `target`. 0 once it reports the frame stored,
    /// which it also does when the unit refused the write.
    pub(crate) fn read(&mut self, target: u64) -> Result<u16, &'static str> {
        self.port.rx = e1000e::Receive::new();
        let ring = ring_at(self.port.frames, RX_RING, RX_DESCRIPTORS);
        e1000e::restart_receive(&mut Regs, ring).map_err(e1000e::Error::reason)?;
        // One buffer only: nothing else can be stored after the answer.
        self.port.post(Some(target))?;
        self.sequence += 1;
        let (mac, sequence) = (self.mac, self.sequence);
        self.port.send(|out| nic::write_ping(out, mac, nic::GATEWAY_MAC, sequence))?;
        let ring = self.port.frames.ring(RX_RING);
        let mut frame = Ok(None);
        until(PROBE_WAIT_MS, || {
            frame = self.port.rx.take(&ring);
            frame != Ok(None)
        });
        Ok(match frame.map_err(e1000e::Error::reason)? {
            Some(frame) if frame.length.is_some() => 0,
            Some(_) => 1,
            None => LOST,
        })
    }
}

/// `role` starts with the gateway's answer to one of the probes' pings, and
/// holds nothing else new.
pub(crate) fn check_read(frames: &Frames, role: usize) -> Result<(), &'static str> {
    fence(Ordering::Acquire);
    let mac = Mac(e1000e::address(&Regs).map_err(e1000e::Error::reason)?);
    let (frame, rest) = frames.page(role).split_at(nic::PING_FRAME);
    let answered = nic::echo_reply(frame, mac).is_some_and(|sequence| sequence >= FIRST_PROBE);
    if answered && rest.iter().all(|&byte| byte == rest[0]) { Ok(()) } else { Err("read_mismatch") }
}

/// The probes' pings are told apart from the session's.
const FIRST_PROBE: u16 = 100;

pub(crate) struct Evidence {
    mac: Mac,
    link: e1000e::Link,
    #[cfg(net_session)]
    session: session::Evidence,
}

/// The clock the session and the driver's waits need. Before the proof.
pub fn prepare(hhdm: u64, entries: &[&Entry]) -> bool {
    hpet_clock::init(hhdm, entries)
}

/// Reset the controller and start its rings, every receive buffer posted.
fn start<'a>(
    frames: &'a Frames,
    controller_was_enabled: &mut bool,
) -> Result<(Port<'a>, Mac, crate::entropy::Generator), &'static str> {
    let random = crate::entropy_seed::seed()?;
    let reason = e1000e::Error::reason;
    *controller_was_enabled = Regs.read(e1000e::RCTL) & 2 != 0 || Regs.read(e1000e::TCTL) & 2 != 0;
    e1000e::reset(&mut Regs).map_err(reason)?;
    let mac = e1000e::address(&Regs).map_err(reason)?;
    e1000e::start(
        &mut Regs,
        mac,
        ring_at(frames, RX_RING, RX_DESCRIPTORS),
        ring_at(frames, TX_RING, TX_DESCRIPTORS),
    )
    .map_err(reason)?;
    let mut port = Port::new(frames);
    for _ in 0..RX_DESCRIPTORS - 1 {
        port.post(None)?;
    }
    #[cfg(protected_desktop)]
    if device_bell::armed(device_bell::Of::Network) {
        e1000e::ring(&mut Regs);
    }
    Ok((port, Mac(mac), random))
}

/// How many frames meant for the session may come before the answer to a
/// probe's ping.
const STRAYS: usize = 8;

/// A good frame at each address the probes will have denied, then `probes`.
fn probe(
    frames: &Frames,
    port: &mut Port<'_>,
    mac: Mac,
    probes: impl FnOnce(&mut Io<'_, '_>, &Frames) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    port.send(|out| nic::write_presence(out, mac, nic::GATEWAY_MAC))?;
    let mut io = Io { port, mac, sequence: FIRST_PROBE };
    for role in [READ_TARGET, REVOKED] {
        // What was still under way to the session may come before the answer.
        let mut strays = 0;
        loop {
            frames.page(role).fill(0);
            if io.read(frames.dma[role])? != 0 {
                return Err("read_before_probes_failed");
            }
            match check_read(frames, role) {
                Err(_) if strays < STRAYS => strays += 1,
                checked => break checked?,
            }
        }
    }
    probes(&mut io, frames)
}

/// `desktop` with the driver behind its network service, then `probes`. A
/// cable that is not plugged in is no error: the service waits for it.
#[cfg(net_stack)]
pub(crate) fn serve(
    frames: &Frames,
    controller_was_enabled: &mut bool,
    desktop: impl FnOnce(&mut dyn wolfos_model::net_service::Backend) -> Result<(), &'static str>,
    probes: impl FnOnce(&mut Io<'_, '_>, &Frames) -> Result<(), &'static str>,
) -> Result<Evidence, &'static str> {
    let (mut port, mac, mut random) = start(frames, controller_was_enabled)?;
    #[cfg(protected_desktop)]
    crate::net_device::run(&mut crate::net_route::Route::new(&mut port, Some(mac)), Some(mac), &mut random, desktop)?;
    #[cfg(not(protected_desktop))]
    crate::net_device::run(&mut port, Some(mac), &mut random, desktop)?;
    probe(frames, &mut port, mac, probes)?;
    Ok(Evidence { mac, link: e1000e::link(&Regs) })
}

/// WolfDesktop with the driver as its only device, then `probes`.
#[cfg(all(net_stack, not(protected_desktop)))]
pub(crate) fn run(
    frames: &Frames,
    controller_was_enabled: &mut bool,
    probes: impl FnOnce(&mut Io<'_, '_>, &Frames) -> Result<(), &'static str>,
) -> Result<Evidence, &'static str> {
    let desktop = |link: &mut dyn wolfos_model::net_service::Backend| {
        crate::desktop_session::run_prepared(&mut wolfos_model::audio_service::NoDevice, link, None)
    };
    serve(frames, controller_was_enabled, desktop, probes)
}

/// The driver and the whole network session, then `probes`.
#[cfg(net_session)]
pub(crate) fn run(
    frames: &Frames,
    controller_was_enabled: &mut bool,
    probes: impl FnOnce(&mut Io<'_, '_>, &Frames) -> Result<(), &'static str>,
) -> Result<Evidence, &'static str> {
    let (port, mac, mut random) = start(frames, controller_was_enabled)?;
    if !until(LINK_WAIT_MS, || e1000e::link(&Regs).up) {
        return Err("no_link");
    }
    let link = e1000e::link(&Regs);
    let mut live = Session::new(port, mac, session::Evidence::draw(&mut random)?);
    if let Err(why) = session::exchange(&mut live) {
        let said = &live.evidence;
        serial::write_fmt(format_args!(
            "WOLFOS_E1000E_PROGRESS rx_frames={} tx_frames={} pings={} replies={}\n",
            said.rx_frames, said.tx_frames, said.pings, said.replies
        ));
        return Err(why);
    }
    probe(frames, &mut live.nic, mac, probes)?;
    Ok(Evidence { mac, link, session: live.evidence })
}

/// Stop the rings and the controller's bus mastering, whatever `run` reached.
pub(crate) fn quiesce(function: PciAddress, original_command: u16) -> bool {
    let stopped = e1000e::reset(&mut Regs).is_ok();
    let command = (original_command & !COMMAND_BUS_MASTER) | COMMAND_MEMORY | COMMAND_INTX_DISABLE;
    config_write_u16(function, PCI_COMMAND, command);
    stopped && config_read_u32(function, PCI_COMMAND) as u16 == command
}

pub(crate) fn report(
    evidence: &Evidence,
    controller_was_enabled: bool,
    (read_only, write_only, read_write): (usize, usize, usize),
) {
    serial::write_fmt(format_args!(
        "WOLFOS_E1000E_DEVICE mac={} speed={} full_duplex={} rx_descriptors={RX_DESCRIPTORS} tx_descriptors={TX_DESCRIPTORS}\n",
        core::str::from_utf8(&nic::hex(evidence.mac.0)).unwrap_or("?"),
        evidence.link.speed,
        u8::from(evidence.link.full_duplex),
    ));
    #[cfg(net_session)]
    if let Err(reason) = session::report::<Port>(&evidence.session, "") {
        serial::write_fmt(format_args!("WOLFOS_E1000E_ERROR reason={reason}\n"));
    }
    serial::write_fmt(format_args!(
        "WOLFOS_E1000E_IOMMU_DRIVER_OK controller_was_enabled={} mapped={FRAMES} read_only={read_only} write_only={write_only} read_write={read_write} faults_during_io=0\n",
        u8::from(controller_was_enabled),
    ));
}
