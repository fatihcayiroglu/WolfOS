//! One block at a time on an NVMe or a SATA disk, for WolfStart (ADR-0540).
//!
//! WolfStart writes one sector of the disk it started from, with nothing else
//! running: no interrupts, one command at a time, and the controller is given
//! up again before the kernel starts. The desktop's drivers are others.
use crate::gpt::{BlockDevice, IoError};
use crate::system_disk::SECTOR;

pub const PAGE: usize = 4096;
/// The pages a controller works with, and the one with the block.
pub const PAGES: usize = 5;
const DATA: usize = 4;

/// A controller's registers, and memory it reaches as well.
pub trait Controller {
    fn read(&mut self, at: u32) -> u32;
    fn write(&mut self, at: u32, value: u32);
    /// Wait for about a microsecond.
    fn pause(&mut self);
    /// Where the controller finds page `page` of `PAGES`.
    fn address(&self, page: usize) -> u64;
    /// Copy into, and out of, what the controller sees too: after all that
    /// was done before, and before all that comes after.
    fn put(&mut self, page: usize, at: usize, bytes: &[u8]);
    fn take(&mut self, page: usize, at: usize, bytes: &mut [u8]);
}

/// How long a command may take, and a controller to stop, in pauses.
const PATIENCE: u32 = 10_000_000;

fn wait<C: Controller>(c: &mut C, pauses: u32, mut done: impl FnMut(&mut C) -> Result<bool, IoError>) -> Result<(), IoError> {
    for _ in 0..pauses {
        if done(c)? {
            return Ok(());
        }
        c.pause();
    }
    Err(IoError)
}

fn set<C: Controller>(c: &mut C, at: u32, bits: u32) {
    let now = c.read(at);
    c.write(at, now | bits);
}

fn word<C: Controller>(c: &mut C, page: usize, at: usize) -> u32 {
    let mut bytes = [0; 4];
    c.take(page, at, &mut bytes);
    u32::from_le_bytes(bytes)
}

fn put_words<C: Controller>(c: &mut C, page: usize, at: usize, words: &[u32]) {
    for (n, word) in words.iter().enumerate() {
        c.put(page, at + 4 * n, &word.to_le_bytes());
    }
}

fn clear<C: Controller>(c: &mut C, page: usize) {
    for at in (0..PAGE).step_by(64) {
        c.put(page, at, &[0; 64]);
    }
}

fn halves(address: u64) -> [u32; 2] {
    [address as u32, (address >> 32) as u32]
}

/// What both kinds of disks can do.
enum Order {
    Read(u64),
    Write(u64),
    Flush,
}

// ---- NVMe ----

const CAP: u32 = 0;
const CC: u32 = 0x14;
const CSTS: u32 = 0x1c;
const AQA: u32 = 0x24;
const ASQ: u32 = 0x28;
const ACQ: u32 = 0x30;
const READY: u32 = 1;
const FATAL: u32 = 2;
/// The doorbells' registers: those of two queues, as far apart as may be.
const DOORBELLS: u32 = 0x1000;
/// The registers from the first that must be reachable, in bytes.
pub const NVME_BYTES: u32 = DOORBELLS + (4 << 15) * 4;

/// Two entries: one command is under way at most.
const ENTRIES: u16 = 2;

#[derive(Default)]
struct Queue {
    /// 0 for the administrator's queue, whose pages come first.
    number: u16,
    tail: u16,
    head: u16,
    /// The phase bit a new answer does not have yet.
    seen: bool,
    id: u16,
}

pub struct Nvme<C: Controller> {
    c: C,
    stride: u32,
    admin: Queue,
    io: Queue,
    blocks: u64,
}

impl<C: Controller> Nvme<C> {
    /// Start the controller with its first namespace. Whoever used it before
    /// does not any more.
    pub fn start(mut c: C) -> Result<Self, IoError> {
        let (low, high) = (c.read(CAP), c.read(CAP + 4));
        // It knows NVMe's own commands and pages of 4 KiB.
        if (low, high) == (!0, !0) || high >> 5 & 1 == 0 || high >> 16 & 0xf != 0 || low & 0xffff == 0 {
            return Err(IoError);
        }
        // CAP.TO, in units of half a second.
        let patience = (low >> 24).max(1) * 500_000;
        let mut disk = Self { c, stride: 4 << (high & 0xf), admin: Queue::default(), io: Queue { number: 1, ..Queue::default() }, blocks: 0 };
        disk.stop_within(patience)?;
        let c = &mut disk.c;
        for page in 0..DATA {
            clear(c, page);
        }
        c.write(AQA, u32::from(ENTRIES - 1) << 16 | u32::from(ENTRIES - 1));
        for (register, page) in [(ASQ, 0), (ACQ, 1)] {
            let [low, high] = halves(c.address(page));
            c.write(register, low);
            c.write(register + 4, high);
        }
        // Entries of 64 and 16 bytes.
        c.write(CC, 6 << 16 | 4 << 20 | 1);
        wait(c, patience, |c| match c.read(CSTS) {
            status if status & FATAL != 0 => Err(IoError),
            status => Ok(status & READY != 0),
        })?;
        disk.prepare().inspect_err(|_| {
            let _ = disk.stop();
        })?;
        Ok(disk)
    }

    fn prepare(&mut self) -> Result<(), IoError> {
        // Identify namespace 1.
        self.command(false, 6, 1, Some(DATA), [0; 3])?;
        let mut size = [0; 8];
        self.c.take(DATA, 0, &mut size);
        let mut format = [0];
        self.c.take(DATA, 26, &mut format);
        let format = word(&mut self.c, DATA, 128 + 4 * usize::from(format[0] & 0xf));
        // Blocks of 512 bytes, with nothing beside them.
        if format >> 16 & 0xff != 9 || format & 0xffff != 0 {
            return Err(IoError);
        }
        self.blocks = u64::from_le_bytes(size);
        // Answers first, without interrupts, then commands: queue 1 of each.
        let shape = u32::from(ENTRIES - 1) << 16 | 1;
        self.command(false, 5, 0, Some(3), [shape, 1, 0])?;
        self.command(false, 1, 0, Some(2), [shape, 1 << 16 | 1, 0])
    }

    /// Give a command and wait for its answer.
    fn command(&mut self, io: bool, code: u32, namespace: u32, page: Option<usize>, more: [u32; 3]) -> Result<(), IoError> {
        let (c, queue) = (&mut self.c, if io { &mut self.io } else { &mut self.admin });
        let pages = 2 * usize::from(queue.number);
        queue.id = queue.id.wrapping_add(1);
        let mut words = [0; 16];
        words[0] = code | u32::from(queue.id) << 16;
        words[1] = namespace;
        if let Some(page) = page {
            words[6..8].copy_from_slice(&halves(c.address(page)));
        }
        words[10..13].copy_from_slice(&more);
        put_words(c, pages, usize::from(queue.tail) * 64, &words);
        queue.tail = (queue.tail + 1) % ENTRIES;
        let bell = DOORBELLS + 2 * u32::from(queue.number) * self.stride;
        c.write(bell, u32::from(queue.tail));
        let mut answer = 0;
        wait(c, PATIENCE, |c| {
            if c.read(CSTS) & FATAL != 0 {
                return Err(IoError);
            }
            answer = word(c, pages + 1, usize::from(queue.head) * 16 + 12);
            Ok((answer >> 16 & 1 != 0) != queue.seen)
        })?;
        queue.head = (queue.head + 1) % ENTRIES;
        queue.seen ^= queue.head == 0;
        c.write(bell + self.stride, u32::from(queue.head));
        // Its status, and that it is the answer to this command.
        if answer >> 17 & 0x7ff != 0 || answer as u16 != queue.id { Err(IoError) } else { Ok(()) }
    }

    fn stop_within(&mut self, pauses: u32) -> Result<(), IoError> {
        self.c.write(CC, 0);
        wait(&mut self.c, pauses, |c| Ok(c.read(CSTS) & READY == 0))
    }

    /// The controller leaves the memory alone from now on.
    pub fn stop(&mut self) -> Result<(), IoError> {
        self.stop_within(PATIENCE)
    }
}

impl<C: Controller> Orders for Nvme<C> {
    type C = C;
    fn controller(&mut self) -> &mut C {
        &mut self.c
    }
    fn blocks(&self) -> u64 {
        self.blocks
    }
    fn order(&mut self, order: Order) -> Result<(), IoError> {
        match order {
            Order::Read(lba) | Order::Write(lba) => {
                let [low, high] = halves(lba);
                self.command(true, if matches!(order, Order::Read(_)) { 2 } else { 1 }, 1, Some(DATA), [low, high, 0])
            }
            Order::Flush => self.command(true, 0, 1, None, [0; 3]),
        }
    }
}

// ---- SATA behind AHCI ----

const GHC: u32 = 4;
const PORTS: u32 = 0xc;
const CAP2: u32 = 0x24;
const HANDOFF: u32 = 0x28;
const CLB: u32 = 0;
const FB: u32 = 8;
const IS: u32 = 0x10;
const IE: u32 = 0x14;
const CMD: u32 = 0x18;
const TFD: u32 = 0x20;
const SIG: u32 = 0x24;
const SSTS: u32 = 0x28;
const SERR: u32 = 0x30;
const CI: u32 = 0x38;
/// `CMD`: take commands, take answers, and that it still does either.
const ST: u32 = 1;
const FRE: u32 = 1 << 4;
const RUNS: u32 = 1 << 14 | 1 << 15;
/// The disk is busy, or wants data.
const BUSY: u32 = 0x88;
/// The registers that must be reachable, in bytes.
pub const AHCI_BYTES: u32 = 0x100 + 32 * 0x80;

pub struct Ahci<C: Controller> {
    c: C,
    port: u32,
    blocks: u64,
}

/// Take the controller from the firmware. The ports with something at them,
/// as bits.
pub fn ahci_ports<C: Controller>(c: &mut C) -> Result<u32, IoError> {
    if c.read(PORTS) == !0 {
        return Err(IoError);
    }
    set(c, GHC, 1 << 31);
    if c.read(CAP2) & 1 != 0 && c.read(HANDOFF) & 1 != 0 {
        set(c, HANDOFF, 2);
        wait(c, 2_000_000, |c| Ok(c.read(HANDOFF) & 0x11 == 0))?;
    }
    let ports = c.read(PORTS);
    Ok((0..32).filter(|port| ports >> port & 1 != 0 && c.read(0x100 + port * 0x80 + SSTS) & 0xf == 3).fold(0, |all, port| all | 1 << port))
}

impl<C: Controller> Ahci<C> {
    /// Start the disk at `port`, one of `ahci_ports`.
    pub fn start(c: C, port: u32) -> Result<Self, IoError> {
        let mut disk = Self { c, port: 0x100 + port * 0x80, blocks: 0 };
        disk.stop()?;
        let c = &mut disk.c;
        let at = disk.port;
        clear(c, 0);
        clear(c, 1);
        let [low, high] = halves(c.address(0));
        for (register, low) in [(CLB, low), (FB, low + 1024)] {
            c.write(at + register, low);
            c.write(at + register + 4, high);
        }
        c.write(at + IE, 0);
        c.write(at + SERR, !0);
        c.write(at + IS, !0);
        set(c, at + CMD, FRE);
        disk.prepare().inspect_err(|_| {
            let _ = disk.stop();
        })?;
        Ok(disk)
    }

    fn prepare(&mut self) -> Result<(), IoError> {
        let (c, at) = (&mut self.c, self.port);
        wait(c, PATIENCE, |c| Ok(c.read(at + TFD) & BUSY == 0))?;
        // A disk, and no drive for discs.
        if c.read(at + SIG) != 0x101 {
            return Err(IoError);
        }
        set(c, at + CMD, ST);
        self.identify()
    }

    fn identify(&mut self) -> Result<(), IoError> {
        self.command(0xec, 0, 0, Some(false))?;
        let mut word = |n: usize| {
            let mut bytes = [0; 2];
            self.c.take(DATA, 2 * n, &mut bytes);
            u16::from_le_bytes(bytes)
        };
        // Long block numbers, and blocks of 512 bytes.
        if word(83) >> 14 != 1 || word(83) >> 10 & 1 == 0 || word(106) >> 14 == 1 && word(106) >> 12 & 1 != 0 {
            return Err(IoError);
        }
        self.blocks = (0..4).fold(0, |all, n| all | u64::from(word(100 + n)) << (16 * n));
        Ok(())
    }

    /// Give a command and wait for its end. `data`: a block goes to the disk,
    /// or comes from there.
    fn command(&mut self, code: u8, lba: u64, count: u8, data: Option<bool>) -> Result<(), IoError> {
        let (c, port) = (&mut self.c, self.port);
        let [a, b, c0, d, e, f, ..] = lba.to_le_bytes();
        c.put(1, 0, &[0x27, 0x80, code, 0, a, b, c0, 0x40, d, e, f, 0, count, 0, 0, 0, 0, 0, 0, 0]);
        if data.is_some() {
            let [low, high] = halves(c.address(DATA));
            put_words(c, 1, 0x80, &[low, high, 0, SECTOR as u32 - 1]);
        }
        let [low, high] = halves(c.address(1));
        // Five words long, with one piece of memory if any.
        put_words(c, 0, 0, &[5 | u32::from(data == Some(true)) << 6 | u32::from(data.is_some()) << 16, 0, low, high]);
        c.write(port + IS, !0);
        c.write(port + CI, 1);
        wait(c, PATIENCE, |c| {
            if c.read(port + IS) >> 27 & 0xf != 0 || c.read(port + SSTS) & 0xf != 3 { Err(IoError) } else { Ok(c.read(port + CI) & 1 == 0) }
        })?;
        // As it stands once the command has gone from the list.
        if c.read(port + IS) >> 27 & 0xf != 0 || c.read(port + TFD) & (BUSY | 1) != 0 { Err(IoError) } else { Ok(()) }
    }

    /// The controller leaves the memory alone from now on.
    pub fn stop(&mut self) -> Result<(), IoError> {
        for (bit, runs) in [(ST, RUNS & 1 << 15), (FRE, RUNS)] {
            let command = self.c.read(self.port + CMD);
            self.c.write(self.port + CMD, command & !bit);
            wait(&mut self.c, 1_000_000, |c| Ok(c.read(self.port + CMD) & runs == 0))?;
        }
        Ok(())
    }
}

impl<C: Controller> Orders for Ahci<C> {
    type C = C;
    fn controller(&mut self) -> &mut C {
        &mut self.c
    }
    fn blocks(&self) -> u64 {
        self.blocks
    }
    fn order(&mut self, order: Order) -> Result<(), IoError> {
        match order {
            Order::Read(lba) => self.command(0x25, lba, 1, Some(false)),
            Order::Write(lba) => self.command(0x35, lba, 1, Some(true)),
            Order::Flush => self.command(0xea, 0, 0, None),
        }
    }
}

// ---- Either ----

trait Orders {
    type C: Controller;
    fn controller(&mut self) -> &mut Self::C;
    fn blocks(&self) -> u64;
    fn order(&mut self, order: Order) -> Result<(), IoError>;
}

struct Blocks<'a, D>(&'a mut D);

impl<D: Orders> BlockDevice for Blocks<'_, D> {
    fn block_size(&self) -> usize {
        SECTOR
    }
    fn blocks(&self) -> u64 {
        self.0.blocks()
    }
    fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> {
        if block.len() != SECTOR || lba >= self.0.blocks() {
            return Err(IoError);
        }
        self.0.order(Order::Read(lba))?;
        self.0.controller().take(DATA, 0, block);
        Ok(())
    }
    fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
        if block.len() != SECTOR || lba >= self.0.blocks() {
            return Err(IoError);
        }
        self.0.controller().put(DATA, 0, block);
        self.0.order(Order::Write(lba))
    }
    fn flush(&mut self) -> Result<(), IoError> {
        self.0.order(Order::Flush)
    }
}

impl<C: Controller> Nvme<C> {
    pub fn device(&mut self) -> impl BlockDevice + '_ {
        Blocks(self)
    }
}

impl<C: Controller> Ahci<C> {
    pub fn device(&mut self) -> impl BlockDevice + '_ {
        Blocks(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

    /// What goes wrong with a disk of these tests.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Trouble {
        None,
        /// It never gets ready, never answers, or dies on the way.
        Dead,
        Silent,
        Fatal,
        /// It refuses what is written.
        ReadOnly,
        /// It has blocks of 4096 bytes.
        Large,
        /// The controller, or the drive, is of another kind.
        Other,
    }

    /// Both controllers, as their specifications tell.
    struct Fake {
        nvme: bool,
        trouble: Trouble,
        registers: BTreeMap<u32, u32>,
        pages: Vec<Vec<u8>>,
        disk: Vec<u8>,
        flushed: Vec<u8>,
        /// Where each NVMe queue stands: its commands taken and answers given.
        queues: [(u32, u32); 2],
        made: [bool; 2],
        orders: usize,
        pauses: u64,
    }

    const BLOCKS: usize = 300;
    /// Beyond 4 GiB, to see that both halves are given.
    const FIRST: u64 = 0x7_1234_5000;
    const PORT: u32 = 0x100 + 2 * 0x80;

    #[derive(Clone)]
    struct Seen(Rc<RefCell<Fake>>);

    impl Fake {
        fn new(nvme: bool, trouble: Trouble) -> Seen {
            let mut registers = BTreeMap::new();
            if nvme {
                registers.extend([(CAP, 1 << 24 | 0x7ff), (CAP + 4, if trouble == Trouble::Other { 1 << 7 } else { 1 << 5 | 2 }), (CC, 0x46_0001), (CSTS, READY)]);
            } else {
                registers.extend([(PORTS, 0b1101), (0x100 + SSTS, 0x113), (0x100 + SIG, 0xeb14_0101), (PORT + SSTS, 0x123), (PORT + TFD, 0x50), (CAP2, 1), (HANDOFF, 1)]);
                registers.extend([(PORT + SIG, if trouble == Trouble::Other { 0xeb14_0101 } else { 0x101 }), (PORT + CMD, ST | FRE | RUNS)]);
            }
            let disk: Vec<u8> = (0..BLOCKS * SECTOR).map(|at| (at / SECTOR * 7 + at) as u8).collect();
            Seen(Rc::new(RefCell::new(Self {
                nvme, trouble, registers, pages: vec![vec![0xee; PAGE]; PAGES], flushed: disk.clone(), disk, queues: [(0, 0); 2], made: [false; 2], orders: 0, pauses: 0,
            })))
        }

        fn page(address: u64) -> usize {
            assert!(address.is_multiple_of(PAGE as u64) && address >= FIRST);
            (address - FIRST) as usize / PAGE
        }

        fn u32(&self, page: usize, at: usize) -> u32 {
            u32::from_le_bytes(self.pages[page][at..at + 4].try_into().unwrap())
        }

        fn u64(&self, page: usize, at: usize) -> u64 {
            u64::from(self.u32(page, at)) | u64::from(self.u32(page, at + 4)) << 32
        }

        fn register(&self, at: u32) -> u64 {
            u64::from(self.registers[&at]) | u64::from(self.registers[&(at + 4)]) << 32
        }

        /// Whether it went well.
        fn block(&mut self, lba: u64, page: usize, writes: bool) -> bool {
            let at = lba as usize * SECTOR;
            if writes && self.trouble == Trouble::ReadOnly || at >= self.disk.len() {
                return false;
            }
            if writes {
                self.disk[at..at + SECTOR].copy_from_slice(&self.pages[page][..SECTOR]);
            } else {
                self.pages[page][..SECTOR].copy_from_slice(&self.disk[at..at + SECTOR]);
            }
            true
        }

        fn nvme_command(&mut self, queue: usize, at: u32) {
            let commands = if queue == 0 { Self::page(self.register(ASQ)) } else { 2 };
            let at = at as usize * 64;
            let first = self.u32(commands, at);
            let page = self.u64(commands, at + 24);
            let words = [40, 44, 48].map(|word| self.u32(commands, at + word));
            let namespace = self.u32(commands, at + 4);
            let good = match (queue, first & 0xff) {
                (0, 6) => {
                    assert_eq!((namespace, words[0]), (1, 0));
                    let page = Self::page(page);
                    self.pages[page].fill(0);
                    self.pages[page][..8].copy_from_slice(&(BLOCKS as u64).to_le_bytes());
                    self.pages[page][26] = 3;
                    self.pages[page][128 + 12..128 + 16].copy_from_slice(&(if self.trouble == Trouble::Large { 12u32 << 16 } else { 9 << 16 }).to_le_bytes());
                    true
                }
                (0, 5) => {
                    assert_eq!((Self::page(page), words[0], words[1]), (3, 1 << 16 | 1, 1));
                    self.made[1] = true;
                    true
                }
                (0, 1) => {
                    assert_eq!((Self::page(page), words[0], words[1], self.made[1]), (2, 1 << 16 | 1, 1 << 16 | 1, true));
                    self.made[0] = true;
                    true
                }
                (1, 0) => {
                    self.flushed = self.disk.clone();
                    true
                }
                (1, code @ 1..=2) => {
                    assert_eq!((namespace, words[2]), (1, 0));
                    self.block(u64::from(words[0]) | u64::from(words[1]) << 32, Self::page(page), code == 1)
                }
                _ => panic!("{first:x}"),
            };
            let answers = if queue == 0 { Self::page(self.register(ACQ)) } else { 3 };
            let given = self.queues[queue].1;
            let phase = u32::from(given / u32::from(ENTRIES) % 2 == 0);
            let status = if good { 0 } else { 0x182 };
            let word = first >> 16 | phase << 16 | status << 17;
            let at = (given % u32::from(ENTRIES)) as usize * 16 + 12;
            self.pages[answers][at..at + 4].copy_from_slice(&word.to_le_bytes());
            self.queues[queue].1 += 1;
        }

        fn sata_command(&mut self) {
            let list = Self::page(self.register(PORT + CLB));
            assert_eq!(self.register(PORT + FB), self.register(PORT + CLB) + 1024);
            let head = self.u32(list, 0);
            let table = Self::page(self.u64(list, 8));
            assert_eq!((head & 0x1f, self.pages[table][0], self.pages[table][1]), (5, 0x27, 0x80));
            let byte = |at: usize| u64::from(self.pages[table][at]);
            let lba = [4, 5, 6, 8, 9, 10].iter().enumerate().fold(0, |all, (n, at)| all | byte(*at) << (8 * n));
            let code = self.pages[table][2];
            let data = if head >> 16 == 1 {
                assert_eq!(self.u32(table, 0x8c), 511);
                Some(Self::page(self.u64(table, 0x80)))
            } else {
                None
            };
            let good = match code {
                0xec => {
                    let page = &mut self.pages[data.unwrap()];
                    let mut put = |word: usize, value: u16| page[2 * word..2 * word + 2].copy_from_slice(&value.to_le_bytes());
                    (0..256).for_each(|word| put(word, 0));
                    put(83, 1 << 14 | 1 << 10);
                    put(100, BLOCKS as u16);
                    put(106, if self.trouble == Trouble::Large { 1 << 14 | 1 << 12 } else { 1 << 14 });
                    true
                }
                0x25 | 0x35 => {
                    assert_eq!((byte(7), byte(12), head >> 6 & 1), (0x40, 1, u64::from(code == 0x35) as u32));
                    self.block(lba, data.unwrap(), code == 0x35)
                }
                0xea => {
                    assert_eq!(data, None);
                    self.flushed = self.disk.clone();
                    true
                }
                _ => panic!("{code:x}"),
            };
            if good {
                self.registers.insert(PORT + CI, 0);
            } else {
                self.registers.insert(PORT + IS, 1 << 30);
                self.registers.insert(PORT + TFD, 0x51);
            }
        }

        fn due(&mut self) -> bool {
            self.orders += 1;
            // The first commands go well, to have trouble on the way.
            let stuck = self.orders > 4;
            if stuck && self.trouble == Trouble::Fatal {
                self.registers.insert(CSTS, READY | FATAL);
                self.registers.insert(PORT + SSTS, 0);
            }
            !stuck || !matches!(self.trouble, Trouble::Silent | Trouble::Fatal)
        }
    }

    impl Controller for Seen {
        fn read(&mut self, at: u32) -> u32 {
            self.0.borrow().registers.get(&at).copied().unwrap_or(0)
        }
        fn write(&mut self, at: u32, value: u32) {
            let mut fake = self.0.borrow_mut();
            let fake = &mut *fake;
            if fake.nvme {
                match at {
                    CC => {
                        let ready = value & 1 != 0 && fake.trouble != Trouble::Dead;
                        fake.registers.insert(CSTS, u32::from(ready));
                        (fake.queues, fake.made) = ([(0, 0); 2], [false; 2]);
                    }
                    DOORBELLS.. => {
                        let bell = (at - DOORBELLS) / 16;
                        assert!((at - DOORBELLS).is_multiple_of(16) && bell < 4 && value < u32::from(ENTRIES));
                        if bell % 2 == 0 {
                            let queue = bell as usize / 2;
                            assert!(queue == 0 || fake.made[0]);
                            let taken = fake.queues[queue].0;
                            assert_eq!(value, (taken + 1) % u32::from(ENTRIES));
                            fake.queues[queue].0 += 1;
                            if fake.due() {
                                fake.nvme_command(queue, taken % u32::from(ENTRIES));
                            }
                        }
                        return;
                    }
                    _ => {}
                }
                fake.registers.insert(at, value);
                return;
            }
            if at == PORT + CMD {
                let runs = if fake.trouble == Trouble::Dead { fake.registers[&at] & RUNS } else { (value & ST) << 15 | (value & FRE) << 10 };
                fake.registers.insert(at, value & !RUNS | runs);
            } else if at == PORT + IS || at == PORT + SERR {
                let now = fake.registers.get(&at).copied().unwrap_or(0);
                fake.registers.insert(at, now & !value);
            } else if at == HANDOFF {
                fake.registers.insert(at, value & !1);
            } else {
                fake.registers.insert(at, value);
            }
            if at == PORT + CI {
                assert!(fake.registers[&(PORT + CMD)] & (ST | FRE) == ST | FRE && fake.registers[&GHC] >> 31 == 1);
                if fake.due() {
                    fake.sata_command();
                }
            }
        }
        fn pause(&mut self) {
            self.0.borrow_mut().pauses += 1;
        }
        fn address(&self, page: usize) -> u64 {
            FIRST + (page * PAGE) as u64
        }
        fn put(&mut self, page: usize, at: usize, bytes: &[u8]) {
            self.0.borrow_mut().pages[page][at..at + bytes.len()].copy_from_slice(bytes);
        }
        fn take(&mut self, page: usize, at: usize, bytes: &mut [u8]) {
            bytes.copy_from_slice(&self.0.borrow().pages[page][at..at + bytes.len()]);
        }
    }

    /// Read a block, write another, flush, and read that one.
    fn use_it(disk: &mut impl BlockDevice) -> Result<[u8; SECTOR], IoError> {
        let mut block = [0; SECTOR];
        assert_eq!((disk.block_size(), disk.blocks()), (SECTOR, BLOCKS as u64));
        for lba in 0..5 {
            disk.read(lba, &mut block)?;
            assert!(block.iter().enumerate().all(|(at, byte)| *byte == (lba as usize * 7 + at) as u8));
        }
        disk.write(BLOCKS as u64 - 1, &[0x5a; SECTOR])?;
        disk.flush()?;
        assert_eq!((disk.read(BLOCKS as u64, &mut block), disk.write(BLOCKS as u64, &block)), (Err(IoError), Err(IoError)));
        disk.read(BLOCKS as u64 - 1, &mut block).map(|()| block)
    }

    fn whole(seen: &Seen) -> Result<[u8; SECTOR], IoError> {
        if seen.0.borrow().nvme {
            let mut disk = Nvme::start(seen.clone())?;
            let came = use_it(&mut disk.device());
            disk.stop().and(came)
        } else {
            let ports = ahci_ports(&mut seen.clone())?;
            assert_eq!(ports, 0b101);
            // Port 0 has a drive for discs.
            let mut disk = Ahci::start(seen.clone(), 2)?;
            let came = use_it(&mut disk.device());
            disk.stop().and(came)
        }
    }

    #[test]
    fn a_block_is_written_flushed_and_read_on_both_kinds() {
        for nvme in [true, false] {
            let seen = Fake::new(nvme, Trouble::None);
            assert_eq!(whole(&seen), Ok([0x5a; SECTOR]));
            let fake = seen.0.borrow();
            assert!(fake.flushed.ends_with(&[0x5a; SECTOR]) && fake.disk[..SECTOR * (BLOCKS - 1)] == fake.flushed[..SECTOR * (BLOCKS - 1)]);
            // Nothing runs any more.
            assert!(if nvme { fake.registers[&CSTS] == 0 } else { fake.registers[&(PORT + CMD)] & (ST | FRE | RUNS) == 0 });
        }
    }

    #[test]
    fn a_disk_in_trouble_is_left_alone_after_a_while() {
        for nvme in [true, false] {
            for trouble in [Trouble::Dead, Trouble::Silent, Trouble::Fatal, Trouble::ReadOnly, Trouble::Large, Trouble::Other] {
                let seen = Fake::new(nvme, trouble);
                let before = seen.0.borrow().disk.clone();
                assert_eq!(whole(&seen), Err(IoError), "{nvme} {trouble:?}");
                let fake = seen.0.borrow();
                assert!(fake.disk == before && fake.pauses <= 2 * u64::from(PATIENCE), "{nvme} {trouble:?}");
                if trouble != Trouble::Dead && trouble != Trouble::Other {
                    assert!(if nvme { fake.registers[&CC] & 1 == 0 } else { fake.registers[&(PORT + CMD)] & (ST | FRE) == 0 }, "{nvme} {trouble:?}");
                }
            }
            // Nothing answers there at all.
            let gone = Fake::new(nvme, Trouble::None);
            gone.0.borrow_mut().registers.extend([(CAP, !0), (CAP + 4, !0), (PORTS, !0)]);
            assert!(if nvme { Nvme::start(gone).is_err() } else { ahci_ports(&mut gone.clone()).is_err() });
        }
    }
}
