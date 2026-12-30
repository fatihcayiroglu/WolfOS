//! Intel 82574L gigabit Ethernet: the reset, set-up and link registers, and
//! one receive and one transmit descriptor ring.
//!
//! Pure logic over two small traits, so the kernel can use volatile register
//! and memory accesses while host tests use a model of the controller. What
//! the controller writes is not trusted: a descriptor whose length does not
//! fit its buffer, or a frame in more than one buffer, stops the ring.
//!
//! Registers follow Intel's 82574 datasheet; the bits it leaves to errata
//! follow what Linux's e1000e driver sets for this MAC. No code is copied.

use core::sync::atomic::{Ordering, fence};

pub const VENDOR: u16 = 0x8086;
pub const DEVICE_82574L: u16 = 0x10d3;

pub const CTRL: u32 = 0x0000;
pub const STATUS: u32 = 0x0008;
pub const EECD: u32 = 0x0010;
pub const CTRL_EXT: u32 = 0x0018;
pub const ICR: u32 = 0x00c0;
pub const ITR: u32 = 0x00c4;
pub const ICS: u32 = 0x00c8;
pub const IMS: u32 = 0x00d0;
pub const IMC: u32 = 0x00d8;
pub const RCTL: u32 = 0x0100;
pub const TCTL: u32 = 0x0400;
pub const TIPG: u32 = 0x0410;
pub const EXTCNF_CTRL: u32 = 0x0f00;
pub const RDBAL: u32 = 0x2800;
pub const RDBAH: u32 = 0x2804;
pub const RDLEN: u32 = 0x2808;
pub const RDH: u32 = 0x2810;
pub const RDT: u32 = 0x2818;
pub const TDBAL: u32 = 0x3800;
pub const TDBAH: u32 = 0x3804;
pub const TDLEN: u32 = 0x3808;
pub const TDH: u32 = 0x3810;
pub const TDT: u32 = 0x3818;
pub const TXDCTL: u32 = 0x3828;
pub const TARC: u32 = 0x3840;
pub const RFCTL: u32 = 0x5008;
pub const MTA: u32 = 0x5200;
pub const RAL: u32 = 0x5400;
pub const RAH: u32 = 0x5404;
pub const GCR: u32 = 0x5b00;
pub const GCR2: u32 = 0x5b64;
/// The 4 KiB pages of BAR0 every register above lies in.
pub const PAGES: [u32; 4] = [0x0000, 0x2000, 0x3000, 0x5000];

const CTRL_MASTER_DISABLE: u32 = 1 << 2;
const CTRL_SET_LINK_UP: u32 = 1 << 6;
const CTRL_FORCE_SPEED: u32 = 1 << 11;
const CTRL_FORCE_DUPLEX: u32 = 1 << 12;
const CTRL_RESET: u32 = 1 << 26;
const CTRL_FLOW_CONTROL: u32 = 3 << 27;
/// Reserved, and set by some NVM images (e1000e clears it).
const CTRL_BIT_29: u32 = 1 << 29;
const CTRL_VLAN: u32 = 1 << 30;
const STATUS_FULL_DUPLEX: u32 = 1;
const STATUS_LINK_UP: u32 = 1 << 1;
const STATUS_MASTER_ENABLE: u32 = 1 << 19;
const EECD_AUTO_READ_DONE: u32 = 1 << 9;
const CTRL_EXT_DRIVER_LOADED: u32 = 1 << 28;
const EXTCNF_SOFTWARE_OWNS_MDIO: u32 = 1 << 5;
const RCTL_ENABLE: u32 = 1 << 1;
/// Every multicast frame: IPv6 needs several groups, and `net6` sorts them.
const RCTL_MULTICAST: u32 = 1 << 4;
const RCTL_BROADCAST: u32 = 1 << 15;
const RCTL_STRIP_CRC: u32 = 1 << 26;
const TCTL_ENABLE: u32 = 1 << 1;
const TCTL_PAD_SHORT: u32 = 1 << 3;
const TCTL_COLLISIONS: u32 = 15 << 4 | 63 << 12 | 1 << 24;
const RFCTL_EXTENDED: u32 = 1 << 15;
const RAH_VALID: u32 = 1 << 31;
/// Write back each finished descriptor at once, thresholds in descriptors.
const TXDCTL_WRITE_BACK: u32 = 1 << 24 | 1 << 22 | 1 << 16;
const TXDCTL_THRESHOLD: u32 = 0x3f << 16;
/// The copper gaps the datasheet gives: 8, 8 and 6.
const TIPG_COPPER: u32 = 8 | 8 << 10 | 6 << 20;

/// The causes it interrupts for: the link changed, too few receive buffers,
/// frames were lost for want of them, a frame came.
const CAUSES: u32 = 1 << 2 | 1 << 4 | 1 << 6 | 1 << 7;
/// Quarter of a millisecond between two interrupts, in steps of 256 ns.
const APART: u32 = 976;

/// The controller's own frame buffer size with `RCTL` as set here.
pub const BUFFER_BYTES: u32 = 2048;
/// The longest frame without its CRC and without a VLAN tag.
pub const MAX_FRAME: usize = 1514;
pub const MIN_FRAME: usize = 14;
pub const DESCRIPTOR_BYTES: usize = 16;
/// Ring lengths are a multiple of 128 bytes.
const RING_UNIT: usize = 128 / DESCRIPTOR_BYTES;

pub trait Registers {
    fn read(&self, register: u32) -> u32;
    fn write(&mut self, register: u32, value: u32);
    /// Wait at least this long.
    fn pause(&mut self, milliseconds: u32);
}

/// One descriptor ring's memory, by 32-bit word.
pub trait Memory {
    fn read(&self, word: usize) -> u32;
    fn write(&mut self, word: usize, value: u32);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The controller kept mastering the bus after being told to stop.
    MasterStuck,
    ResetStuck,
    /// The NVM never finished loading the registers.
    NvmNotRead,
    NoAddress,
    /// A ring or buffer address the controller cannot use.
    BadAddress,
    /// A register does not hold what was written.
    Readback,
    /// Every descriptor is with the controller.
    Full,
    BadLength,
    /// The controller broke the ring rules; reset it.
    DeviceFault,
}

impl Error {
    pub const fn reason(self) -> &'static str {
        match self {
            Self::MasterStuck => "nic_bus_master_stuck",
            Self::ResetStuck => "nic_reset_stuck",
            Self::NvmNotRead => "nic_nvm_not_read",
            Self::NoAddress => "nic_no_address",
            Self::BadAddress => "nic_bad_address",
            Self::Readback => "nic_register_readback",
            Self::Full => "nic_ring_full",
            Self::BadLength => "nic_bad_length",
            Self::DeviceFault => "nic_ring_fault",
        }
    }
}

/// Wait up to 100 ms until `mask` in `register` is set, or clear.
fn settles(regs: &mut impl Registers, register: u32, mask: u32, set: bool) -> bool {
    for _ in 0..100 {
        if (regs.read(register) & mask != 0) == set {
            return true;
        }
        regs.pause(1);
    }
    false
}

/// Stop both rings and every interrupt, and wait until the controller has
/// no request left on the bus.
pub fn stop(regs: &mut impl Registers) -> Result<(), Error> {
    regs.write(IMC, u32::MAX);
    regs.write(RCTL, 0);
    let transmit = regs.read(TCTL);
    regs.write(TCTL, transmit & !TCTL_ENABLE);
    let ctrl = regs.read(CTRL);
    regs.write(CTRL, ctrl | CTRL_MASTER_DISABLE);
    regs.pause(10);
    if settles(regs, STATUS, STATUS_MASTER_ENABLE, false) { Ok(()) } else { Err(Error::MasterStuck) }
}

/// Stop, then reset everything but the PHY. The NVM reloads the address.
pub fn reset(regs: &mut impl Registers) -> Result<(), Error> {
    let stopped = stop(regs);
    // The firmware must not use the PHY's bus across the reset. A
    // controller that never grants it is reset all the same.
    for _ in 0..10 {
        let owner = regs.read(EXTCNF_CTRL) | EXTCNF_SOFTWARE_OWNS_MDIO;
        regs.write(EXTCNF_CTRL, owner);
        if regs.read(EXTCNF_CTRL) & EXTCNF_SOFTWARE_OWNS_MDIO != 0 {
            break;
        }
        regs.pause(2);
    }
    let ctrl = regs.read(CTRL);
    regs.write(CTRL, ctrl | CTRL_RESET);
    // Registers may not answer in the first moments.
    regs.pause(1);
    let owner = regs.read(EXTCNF_CTRL);
    regs.write(EXTCNF_CTRL, owner & !EXTCNF_SOFTWARE_OWNS_MDIO);
    if !settles(regs, CTRL, CTRL_RESET, false) {
        return Err(Error::ResetStuck);
    }
    if !settles(regs, EECD, EECD_AUTO_READ_DONE, true) {
        return Err(Error::NvmNotRead);
    }
    // The PHY's own set-up from the NVM starts only now.
    regs.pause(25);
    regs.write(IMC, u32::MAX);
    let _ = regs.read(ICR);
    stopped
}

/// The station address the NVM loaded.
pub fn address(regs: &impl Registers) -> Result<[u8; 6], Error> {
    let high = regs.read(RAH);
    let [a, b, c, d] = regs.read(RAL).to_le_bytes();
    let [e, f, ..] = high.to_le_bytes();
    let address = [a, b, c, d, e, f];
    if high & RAH_VALID == 0 || a & 1 != 0 || address == [0; 6] { Err(Error::NoAddress) } else { Ok(address) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    pub up: bool,
    pub full_duplex: bool,
    /// Megabits a second.
    pub speed: u16,
}

pub fn link(regs: &impl Registers) -> Link {
    let status = regs.read(STATUS);
    Link {
        up: status & STATUS_LINK_UP != 0,
        full_duplex: status & STATUS_FULL_DUPLEX != 0,
        speed: match status >> 6 & 3 { 0 => 10, 1 => 100, _ => 1000 },
    }
}

fn change(regs: &mut impl Registers, register: u32, clear: u32, set: u32) {
    let value = regs.read(register);
    regs.write(register, value & !clear | set);
}

/// Where a ring lies for the controller, and its descriptors.
#[derive(Clone, Copy, Debug)]
pub struct RingAt {
    pub address: u64,
    pub descriptors: usize,
}

fn place(regs: &mut impl Registers, ring: RingAt, base: u32) -> Result<(), Error> {
    let (low, high) = (ring.address as u32, (ring.address >> 32) as u32);
    let bytes = (ring.descriptors * DESCRIPTOR_BYTES) as u32;
    let [bal, bah, len, head, tail] = [0, 4, 8, 0x10, 0x18].map(|at| base + at);
    regs.write(bal, low);
    regs.write(bah, high);
    regs.write(len, bytes);
    regs.write(head, 0);
    regs.write(tail, 0);
    if (regs.read(bal), regs.read(bah), regs.read(len), regs.read(head)) == (low, high, bytes, 0) {
        Ok(())
    } else {
        Err(Error::Readback)
    }
}

fn check_ring(ring: RingAt) -> Result<(), Error> {
    let fits = ring.descriptors != 0 && ring.descriptors % RING_UNIT == 0 && ring.descriptors <= 4096;
    if fits && ring.address != 0 && ring.address % 16 == 0 { Ok(()) } else { Err(Error::BadAddress) }
}

/// After `reset`: set the controller up and enable both rings, still empty,
/// and the link. Only frames to `address` and broadcasts are taken, whole
/// and without their CRC. No interrupt is enabled.
pub fn start(regs: &mut impl Registers, address: [u8; 6], receive: RingAt, transmit: RingAt) -> Result<(), Error> {
    check_ring(receive)?;
    check_ring(transmit)?;
    // Errata and reserved bits, as e1000e sets them for the 82574.
    change(regs, TXDCTL, TXDCTL_THRESHOLD, TXDCTL_WRITE_BACK);
    change(regs, TARC, 0xf << 27, 1 << 26);
    change(regs, CTRL_EXT, 1 << 23, 1 << 22 | CTRL_EXT_DRIVER_LOADED);
    change(regs, GCR, 0, 1 << 22);
    change(regs, GCR2, 0, 1);

    let [a, b, c, d, e, f] = address;
    // A valid address with only half its bytes new must never match.
    regs.write(RAH, 0);
    regs.write(RAL, u32::from_le_bytes([a, b, c, d]));
    regs.write(RAH, u32::from_le_bytes([e, f, 0, 0]) | RAH_VALID);
    for other in 1..15 {
        regs.write(RAH + 8 * other, 0);
        regs.write(RAL + 8 * other, 0);
    }
    for word in 0..128 {
        regs.write(MTA + 4 * word, 0);
    }

    place(regs, transmit, TDBAL)?;
    regs.write(TIPG, TIPG_COPPER);
    regs.write(TCTL, TCTL_ENABLE | TCTL_PAD_SHORT | TCTL_COLLISIONS);
    change(regs, RFCTL, 0, RFCTL_EXTENDED);
    place(regs, receive, RDBAL)?;
    regs.write(RCTL, RCTL_ENABLE | RCTL_MULTICAST | RCTL_BROADCAST | RCTL_STRIP_CRC);
    change(
        regs,
        CTRL,
        CTRL_MASTER_DISABLE | CTRL_FORCE_SPEED | CTRL_FORCE_DUPLEX | CTRL_FLOW_CONTROL | CTRL_BIT_29 | CTRL_VLAN,
        CTRL_SET_LINK_UP,
    );
    if regs.read(RFCTL) & RFCTL_EXTENDED == 0 || regs.read(RCTL) & RCTL_ENABLE == 0 {
        return Err(Error::Readback);
    }
    Ok(())
}

/// After `start`, with its message set up at the bus: interrupt for what
/// comes in, and once now, which shows that it arrives.
pub fn ring(regs: &mut impl Registers) {
    regs.write(ITR, APART);
    regs.write(IMS, CAUSES);
    regs.write(ICS, CAUSES);
}

/// What it interrupted for was heard: the next cause, also one from before
/// the rings are looked at, interrupts again. Whether there was a cause: one it
/// held back to keep interrupts apart will not be told of any more.
pub fn heard(regs: &mut impl Registers) -> bool {
    let causes = regs.read(ICR);
    regs.write(ICR, causes);
    causes & CAUSES != 0
}

/// Take the receive ring away from the controller and give it back empty;
/// the caller makes a new `Receive` for it. The link and the transmit ring
/// go on. From here on only what is addressed to this controller alone:
/// whoever starts anew waits for one frame, and neither a router's
/// advertisement nor its question whose address this is may come in its place.
pub fn restart_receive(regs: &mut impl Registers, ring: RingAt) -> Result<(), Error> {
    check_ring(ring)?;
    regs.write(RCTL, 0);
    // A frame already being stored is finished first.
    let _ = regs.read(STATUS);
    regs.pause(2);
    place(regs, ring, RDBAL)?;
    regs.write(RCTL, RCTL_ENABLE | RCTL_STRIP_CRC);
    Ok(())
}

/// A received frame's place: its descriptor, whose buffer holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Received {
    pub index: usize,
    /// The frame's bytes, or None for one the controller found damaged.
    pub length: Option<usize>,
}

const DONE: u32 = 1;
const RX_END: u32 = 1 << 1;
/// CRC, symbol, sequence, carrier and data errors.
const RX_ERRORS: u32 = 0x9700_0000;

/// The receive ring of `N` descriptors, each with its own buffer. One
/// descriptor always stays out: a tail equal to the head means none.
pub struct Receive<const N: usize> {
    /// The oldest descriptor the controller has.
    next: usize,
    posted: usize,
    broken: bool,
}

impl<const N: usize> Receive<N> {
    pub const fn new() -> Self {
        Self { next: 0, posted: 0, broken: false }
    }

    /// The descriptor `post` fills next.
    pub fn free(&self) -> usize {
        (self.next + self.posted) % N
    }

    /// Give the controller `buffer`, of `BUFFER_BYTES`, in descriptor
    /// `free()`. Returns the tail to write to `RDT`.
    pub fn post(&mut self, memory: &mut impl Memory, buffer: u64) -> Result<u32, Error> {
        if self.broken {
            return Err(Error::DeviceFault);
        }
        if self.posted == N - 1 {
            return Err(Error::Full);
        }
        if buffer == 0 || buffer.checked_add(u64::from(BUFFER_BYTES)).is_none() {
            return Err(Error::BadAddress);
        }
        let at = 4 * self.free();
        memory.write(at, buffer as u32);
        memory.write(at + 1, (buffer >> 32) as u32);
        // The write-back's done bit is in here, and must be clear.
        memory.write(at + 2, 0);
        memory.write(at + 3, 0);
        self.posted += 1;
        fence(Ordering::SeqCst);
        Ok(self.free() as u32)
    }

    /// The oldest frame received, if any. Its descriptor is free again.
    pub fn take(&mut self, memory: &impl Memory) -> Result<Option<Received>, Error> {
        if self.broken {
            return Err(Error::DeviceFault);
        }
        if self.posted == 0 {
            return Ok(None);
        }
        let at = 4 * self.next;
        let status = memory.read(at + 2);
        if status & DONE == 0 {
            return Ok(None);
        }
        // The length and the frame were written before the done bit.
        fence(Ordering::Acquire);
        let length = (memory.read(at + 3) & 0xffff) as usize;
        if status & RX_END == 0 || length > BUFFER_BYTES as usize {
            self.broken = true;
            return Err(Error::DeviceFault);
        }
        let good = status & RX_ERRORS == 0 && (MIN_FRAME..=MAX_FRAME).contains(&length);
        let received = Received { index: self.next, length: good.then_some(length) };
        self.next = (self.next + 1) % N;
        self.posted -= 1;
        Ok(Some(received))
    }
}

impl<const N: usize> Default for Receive<N> {
    fn default() -> Self { Self::new() }
}

const TX_COMMAND: u32 = 1 << 24 | 1 << 25 | 1 << 27; // whole frame, CRC, report

/// The transmit ring of `N` legacy descriptors, one whole frame in each.
pub struct Transmit<const N: usize> {
    oldest: usize,
    sent: usize,
}

impl<const N: usize> Transmit<N> {
    pub const fn new() -> Self {
        Self { oldest: 0, sent: 0 }
    }

    /// The descriptor `send` uses next, if one is free.
    pub fn free(&self) -> Option<usize> {
        (self.sent < N - 1).then_some((self.oldest + self.sent) % N)
    }

    /// Descriptors the controller still has.
    pub fn in_flight(&self) -> usize {
        self.sent
    }

    /// Send the `length` bytes at `buffer`. Returns the tail to write to `TDT`.
    pub fn send(&mut self, memory: &mut impl Memory, buffer: u64, length: usize) -> Result<u32, Error> {
        let index = self.free().ok_or(Error::Full)?;
        if !(MIN_FRAME..=MAX_FRAME).contains(&length) {
            return Err(Error::BadLength);
        }
        if buffer == 0 || buffer.checked_add(length as u64).is_none() {
            return Err(Error::BadAddress);
        }
        let at = 4 * index;
        memory.write(at, buffer as u32);
        memory.write(at + 1, (buffer >> 32) as u32);
        memory.write(at + 2, length as u32 | TX_COMMAND);
        memory.write(at + 3, 0);
        self.sent += 1;
        fence(Ordering::SeqCst);
        Ok(((index + 1) % N) as u32)
    }

    /// The descriptor of the oldest frame sent, once it is finished.
    pub fn reclaim(&mut self, memory: &impl Memory) -> Option<usize> {
        if self.sent == 0 || memory.read(4 * self.oldest + 3) & DONE == 0 {
            return None;
        }
        fence(Ordering::Acquire);
        let index = self.oldest;
        self.oldest = (index + 1) % N;
        self.sent -= 1;
        Some(index)
    }
}

impl<const N: usize> Default for Transmit<N> {
    fn default() -> Self { Self::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::cell::RefCell;

    const MAC: [u8; 6] = [0x52, 0x54, 0, 0x12, 0x34, 0x56];
    const RX: RingAt = RingAt { address: 0x40_0000_1000, descriptors: 16 };
    const TX: RingAt = RingAt { address: 0x40_0000_2000, descriptors: 8 };

    /// The controller's registers, with the behaviour the driver waits for.
    struct Nic {
        values: HashMap<u32, u32>,
        log: Vec<(u32, u32)>,
        slept: u32,
        master_stuck: bool,
        reset_stuck: bool,
        no_nvm: bool,
        mdio_refused: bool,
        drops: Option<u32>,
        reads: RefCell<Vec<u32>>,
    }
    impl Nic {
        fn new() -> Self {
            let mut values = HashMap::new();
            values.insert(EECD, EECD_AUTO_READ_DONE);
            values.insert(STATUS, 0x83);
            values.insert(RAL, u32::from_le_bytes([0x52, 0x54, 0, 0x12]));
            values.insert(RAH, 0x5634 | RAH_VALID);
            values.insert(TARC, 0x403 | 0xf << 27);
            values.insert(CTRL, CTRL_FORCE_SPEED | CTRL_BIT_29 | CTRL_VLAN);
            values.insert(TXDCTL, 0x003f_0000);
            Self { values, log: vec![], slept: 0, master_stuck: false, reset_stuck: false, no_nvm: false,
                mdio_refused: false, drops: None, reads: RefCell::new(vec![]) }
        }
        fn get(&self, register: u32) -> u32 { self.values.get(&register).copied().unwrap_or(0) }
        fn at(&self, register: u32, value: u32) -> usize {
            self.log.iter().position(|w| *w == (register, value)).unwrap()
        }
    }
    impl Registers for Nic {
        fn read(&self, register: u32) -> u32 {
            self.reads.borrow_mut().push(register);
            let value = self.get(register);
            match register {
                STATUS if self.master_stuck || self.get(CTRL) & CTRL_MASTER_DISABLE == 0 => value | STATUS_MASTER_ENABLE,
                EECD if self.no_nvm => 0,
                EXTCNF_CTRL if self.mdio_refused => value & !EXTCNF_SOFTWARE_OWNS_MDIO,
                _ => value,
            }
        }
        fn write(&mut self, register: u32, value: u32) {
            assert!(PAGES.contains(&(register & !0xfff)), "{register:#x} is on no page of the driver");
            self.log.push((register, value));
            if self.drops == Some(register) { return; }
            let kept = if register == CTRL && !self.reset_stuck { value & !CTRL_RESET } else { value };
            self.values.insert(register, kept);
        }
        fn pause(&mut self, milliseconds: u32) { self.slept += milliseconds; }
    }

    #[test]
    fn a_reset_stops_the_bus_first_and_waits_for_the_nvm() {
        let mut nic = Nic::new();
        nic.values.insert(TCTL, TCTL_ENABLE | 0x100);
        reset(&mut nic).unwrap();
        let ctrl = CTRL_FORCE_SPEED | CTRL_BIT_29 | CTRL_VLAN | CTRL_MASTER_DISABLE;
        assert!(nic.at(IMC, u32::MAX) < nic.at(RCTL, 0));
        assert!(nic.at(TCTL, 0x100) < nic.at(CTRL, ctrl));
        assert!(nic.at(CTRL, ctrl) < nic.at(CTRL, ctrl | CTRL_RESET));
        assert!(nic.at(EXTCNF_CTRL, EXTCNF_SOFTWARE_OWNS_MDIO) < nic.at(CTRL, ctrl | CTRL_RESET));
        assert_eq!(nic.get(EXTCNF_CTRL) & EXTCNF_SOFTWARE_OWNS_MDIO, 0, "given back");
        assert!(nic.slept >= 36);
        assert_eq!(nic.reads.borrow().last(), Some(&ICR));
    }

    #[test]
    fn a_controller_that_does_not_obey_is_reported_and_never_waited_for_forever() {
        for (set, error) in [
            ((|n| n.master_stuck = true) as fn(&mut Nic), Error::MasterStuck),
            (|n| n.reset_stuck = true, Error::ResetStuck),
            (|n| n.no_nvm = true, Error::NvmNotRead),
        ] {
            let mut nic = Nic::new();
            set(&mut nic);
            assert_eq!(reset(&mut nic), Err(error));
            assert!(nic.slept < 1000);
        }
        // Still reset when it would not stop, or keeps the PHY's bus.
        let mut nic = Nic { master_stuck: true, ..Nic::new() };
        assert!(reset(&mut nic).is_err());
        assert!(nic.log.iter().any(|w| w.0 == CTRL && w.1 & CTRL_RESET != 0));
        assert_eq!(reset(&mut Nic { mdio_refused: true, ..Nic::new() }), Ok(()));
    }

    #[test]
    fn the_address_must_be_one_stations() {
        let mut nic = Nic::new();
        assert_eq!(address(&nic), Ok(MAC));
        nic.values.insert(RAH, 0x5634);
        assert_eq!(address(&nic), Err(Error::NoAddress));
        nic.values.insert(RAH, 0x5634 | RAH_VALID);
        nic.values.insert(RAL, 0x1200_5453);
        assert_eq!(address(&nic), Err(Error::NoAddress), "a group address");
        nic.values.insert(RAL, 0);
        nic.values.insert(RAH, RAH_VALID);
        assert_eq!(address(&nic), Err(Error::NoAddress));
    }

    #[test]
    fn the_link_is_read_from_the_status() {
        let mut nic = Nic::new();
        for (status, up, full_duplex, speed) in [
            (0x83, true, true, 1000), (0xc3, true, true, 1000), (0x42, true, false, 100), (0x02, true, false, 10),
            (0x81, false, true, 1000),
        ] {
            nic.values.insert(STATUS, status);
            assert_eq!(link(&nic), Link { up, full_duplex, speed });
        }
    }

    #[test]
    fn starting_enables_the_rings_last_and_nothing_promiscuous() {
        let mut nic = Nic::new();
        start(&mut nic, MAC, RX, TX).unwrap();
        assert_eq!((nic.get(RDBAL), nic.get(RDBAH), nic.get(RDLEN)), (0x1000, 0x40, 256));
        assert_eq!((nic.get(TDBAL), nic.get(TDBAH), nic.get(TDLEN)), (0x2000, 0x40, 128));
        let rctl = nic.get(RCTL);
        assert_eq!(rctl, RCTL_ENABLE | RCTL_MULTICAST | RCTL_BROADCAST | RCTL_STRIP_CRC);
        assert!(nic.at(RDLEN, 256) < nic.at(RCTL, rctl) && nic.at(TDLEN, 128) < nic.at(TCTL, nic.get(TCTL)));
        assert_eq!((nic.get(RAL), nic.get(RAH)), (0x1200_5452, 0x5634 | RAH_VALID));
        assert!(nic.at(RAH, 0) < nic.at(RAL, 0x1200_5452), "never half an address");
        assert_eq!(nic.get(CTRL), CTRL_SET_LINK_UP, "speed and duplex are negotiated, no VLAN, no reserved bit");
        assert_eq!(nic.get(TARC), 0x403 | 1 << 26);
        assert_eq!(nic.get(TXDCTL), TXDCTL_WRITE_BACK);
        assert_eq!((nic.get(GCR), nic.get(GCR2)), (1 << 22, 1));
        assert!((0..128).all(|word| nic.log.contains(&(MTA + 4 * word, 0))));
        assert!(!nic.log.iter().any(|w| w.0 == 0xd0), "no interrupt is enabled");
        restart_receive(&mut nic, RX).unwrap();
        assert_eq!(nic.get(RCTL), RCTL_ENABLE | RCTL_STRIP_CRC);
    }

    #[test]
    fn starting_refuses_bad_rings_and_registers_that_do_not_hold() {
        for ring in [
            RingAt { address: 0, ..RX }, RingAt { address: 0x1008, ..RX }, RingAt { descriptors: 0, ..RX },
            RingAt { descriptors: 12, ..RX }, RingAt { descriptors: 8192, ..RX },
        ] {
            assert_eq!(start(&mut Nic::new(), MAC, ring, TX), Err(Error::BadAddress));
            assert_eq!(start(&mut Nic::new(), MAC, RX, ring), Err(Error::BadAddress));
            assert_eq!(restart_receive(&mut Nic::new(), ring), Err(Error::BadAddress));
        }
        for register in [RDBAL, TDBAH, TDLEN, RFCTL, RCTL] {
            let mut nic = Nic { drops: Some(register), ..Nic::new() };
            assert_eq!(start(&mut nic, MAC, RX, TX), Err(Error::Readback), "{register:#x}");
        }
    }

    struct Words(Vec<u32>);
    impl Memory for Words {
        fn read(&self, word: usize) -> u32 { self.0[word] }
        fn write(&mut self, word: usize, value: u32) { self.0[word] = value; }
    }

    /// The controller's side of the receive ring.
    struct Wire { head: usize, tail: usize }
    impl Wire {
        fn store(&mut self, ring: &mut Words, n: usize, status: u32, length: u32) -> Option<u64> {
            if self.head == self.tail { return None; }
            let at = 4 * self.head;
            let buffer = u64::from(ring.0[at]) | u64::from(ring.0[at + 1]) << 32;
            ring.0[at..at + 4].copy_from_slice(&[0, 0, status, length]);
            self.head = (self.head + 1) % n;
            Some(buffer)
        }
    }

    fn buffer(index: usize) -> u64 { 0x40_0001_0000 + 2048 * index as u64 }

    #[test]
    fn frames_come_back_in_order_from_a_ring_that_wraps() {
        let (mut ring, mut rx, mut wire) = (Words(vec![0xffff_ffff; 32]), Receive::<8>::new(), Wire { head: 0, tail: 0 });
        for index in 0..7 {
            assert_eq!(rx.free(), index);
            wire.tail = rx.post(&mut ring, buffer(index)).unwrap() as usize;
        }
        assert_eq!(rx.post(&mut ring, buffer(7)), Err(Error::Full), "a full ring would look empty");
        assert_eq!(rx.take(&ring), Ok(None));
        for n in 0..50usize {
            let burst = 1 + n % 7;
            for k in 0..burst {
                let head = wire.head;
                assert_eq!(wire.store(&mut ring, 8, 3, 60 + (n + k) as u32), Some(buffer(head)));
            }
            for k in 0..burst {
                let got = rx.take(&ring).unwrap().unwrap();
                assert_eq!(got.length, Some(60 + n + k));
                let free = rx.free();
                wire.tail = rx.post(&mut ring, buffer(free)).unwrap() as usize;
            }
            assert_eq!(rx.take(&ring), Ok(None));
        }
        while wire.store(&mut ring, 8, 3, 60).is_some() {}
        assert_eq!((0..8).filter(|_| rx.take(&ring).unwrap().is_some()).count(), 7);
        assert_eq!(rx.take(&ring), Ok(None), "nothing is posted: stale descriptors are not read");
    }

    #[test]
    fn damaged_frames_are_dropped_and_broken_rules_stop_the_ring() {
        for (status, length, want) in [
            (3 | 1 << 24, 60, Ok(None)), (3 | 1 << 31, 60, Ok(None)), (3, 13, Ok(None)), (3, 1515, Ok(None)),
            (3, 1514, Ok(Some(1514))), (3 | 1 << 30, 60, Ok(Some(60))), // a TCP checksum is not a damaged frame
            (1, 2048, Err(Error::DeviceFault)), (3, 2049, Err(Error::DeviceFault)), (3, 0xffff, Err(Error::DeviceFault)),
        ] {
            let (mut ring, mut rx) = (Words(vec![0; 32]), Receive::<8>::new());
            let tail = rx.post(&mut ring, buffer(0)).unwrap() as usize;
            Wire { head: 0, tail }.store(&mut ring, 8, status, length | 0x1234_0000).unwrap();
            let got = rx.take(&ring);
            assert_eq!(got.map(|r| r.unwrap().length), want, "{status:#x} {length}");
            if want.is_err() {
                assert_eq!(rx.take(&ring), Err(Error::DeviceFault));
                assert_eq!(rx.post(&mut ring, buffer(1)), Err(Error::DeviceFault));
            }
        }
        let (mut ring, mut rx) = (Words(vec![0; 32]), Receive::<8>::new());
        for bad in [0, u64::MAX - 100] { assert_eq!(rx.post(&mut ring, bad), Err(Error::BadAddress)); }
    }

    #[test]
    fn frames_are_sent_whole_and_their_descriptors_come_back_in_order() {
        let (mut ring, mut tx) = (Words(vec![0xffff_ffff; 32]), Transmit::<8>::new());
        assert_eq!(tx.reclaim(&ring), None, "nothing sent: stale memory is not read");
        for round in 0..20usize {
            let first = tx.free().unwrap();
            for k in 0..7 {
                let index = tx.free().unwrap();
                assert_eq!(tx.send(&mut ring, buffer(index), 60 + k), Ok(((index + 1) % 8) as u32));
                assert_eq!(ring.0[4 * index + 2], 0x0b00_0000 | (60 + k) as u32);
                assert_eq!(ring.0[4 * index + 3], 0);
            }
            assert_eq!((tx.free(), tx.in_flight()), (None, 7));
            assert_eq!(tx.send(&mut ring, buffer(0), 60), Err(Error::Full));
            // Finished out of order: only the oldest run comes back.
            ring.0[4 * ((first + 1) % 8) + 3] = 1;
            assert_eq!(tx.reclaim(&ring), None);
            for k in 0..7 { ring.0[4 * ((first + k) % 8) + 3] = 1; }
            for k in 0..7 { assert_eq!(tx.reclaim(&ring), Some((first + k) % 8), "round {round}"); }
            assert_eq!((tx.reclaim(&ring), tx.in_flight()), (None, 0));
        }
        for bad in [0, 13, 1515, 1 << 20] { assert_eq!(tx.send(&mut ring, buffer(0), bad), Err(Error::BadLength)); }
        for bad in [0, u64::MAX - 10] { assert_eq!(tx.send(&mut ring, bad, 60), Err(Error::BadAddress)); }
    }

    #[test]
    fn it_interrupts_for_what_comes_in_and_a_reset_ends_that() {
        let mut nic = Nic::new();
        ring(&mut nic);
        assert_eq!(nic.log, [(ITR, 976), (IMS, 0xd4), (ICS, 0xd4)]);
        nic.values.insert(ICR, 0x8000_0080);
        assert!(heard(&mut nic));
        assert_eq!(nic.log.last(), Some(&(ICR, 0x8000_0080)));
        nic.log.clear();
        reset(&mut nic).unwrap();
        assert_eq!(nic.log[0], (IMC, u32::MAX));
        assert!(!nic.log.iter().any(|(register, _)| *register == IMS));
    }
}
