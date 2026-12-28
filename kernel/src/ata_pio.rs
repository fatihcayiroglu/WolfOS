//! A persistent disk without DMA: ATA PIO on the legacy primary channel
//! (ADR-0342).
//!
//! Production DMA stays denied until the IOMMU requirements are met, and
//! AHCI and NVMe move data only by DMA. A PCI IDE controller whose primary
//! channel is in compatibility mode (class 01:01, programming interface
//! bit 0 clear) still answers port I/O at 0x1F0-0x1F7 and 0x3F6: this
//! driver moves up to eight 512-byte sectors a command through the data
//! port, looking at the status register with interrupts off (nIEN) and never
//! waiting for it once the disk is found (ADR-0473), and
//! never touches the controller's bus-master (DMA) registers or its PCI
//! command register. QEMU's `piix3-ide` is such a controller; so are older
//! PCs and current ones with legacy IDE enabled in the firmware.
//!
//! Register offsets, status bits and command codes are those of Linux
//! v6.12 `include/linux/ata.h` (refs/ata). LBA28 only: the disk is used up
//! to 2^28 sectors (128 GiB). Every wait is bounded.

/// Port I/O, so the protocol runs against a model in the host tests.
pub trait Ports {
    fn inb(&mut self, port: u16) -> u8;
    fn outb(&mut self, port: u16, value: u8);
    fn inw(&mut self, port: u16) -> u16;
    fn outw(&mut self, port: u16, value: u16);
    /// Milliseconds since some moment. It may stand still, as it does
    /// while interrupts are off.
    fn ms(&mut self) -> u64;
}

/// The legacy primary channel: command block and device control.
pub const PRIMARY: u16 = 0x1f0;
pub const PRIMARY_CONTROL: u16 = 0x3f6;

// ata.h: ATA_REG_*
const REG_DATA: u16 = 0x00;
const REG_ERR: u16 = 0x01;
const REG_NSECT: u16 = 0x02;
const REG_LBAL: u16 = 0x03;
const REG_LBAM: u16 = 0x04;
const REG_LBAH: u16 = 0x05;
const REG_DEVICE: u16 = 0x06;
const REG_STATUS: u16 = 0x07;
const REG_CMD: u16 = REG_STATUS;
// ata.h: status and control bits.
const BUSY: u8 = 1 << 7;
const DF: u8 = 1 << 5;
const DRQ: u8 = 1 << 3;
const ERR: u8 = 1 << 0;
const NIEN: u8 = 1 << 1;
const SRST: u8 = 1 << 2;
const LBA: u8 = 1 << 6;
/// Bits 7 and 5 of the device register, set by convention (obsolete).
const DEVICE_OBSOLETE: u8 = 0xa0;
// ata.h: ATA_CMD_*
const CMD_ID_ATA: u8 = 0xec;
const CMD_PIO_READ: u8 = 0x20;
const CMD_PIO_WRITE: u8 = 0x30;
const CMD_FLUSH: u8 = 0xe7;
// ata.h: ATA_ID_LBA_CAPACITY (words 60-61).
const ID_LBA_CAPACITY: usize = 60;

pub const SECTOR: usize = 512;
/// The most sectors a command moves.
pub const MOST: usize = 8;
/// The most sectors LBA28 addresses.
pub const LBA28_SECTORS: u64 = 1 << 28;
/// How long a wait goes on. A disk may take seconds to flush what it cached,
/// or to spin up, and that is no failure.
const PATIENCE_MS: u64 = 30_000;
/// Status reads before a wait gives up while the clock stands still: a read
/// takes a few hundred nanoseconds or more.
const READS: u32 = 60_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtaError {
    /// The status register floats (0xFF) or reads zero: no device.
    NoDevice,
    /// Signature of an ATAPI or SATA bridge device, not an ATA disk.
    NotAta,
    /// IDENTIFY data said not ATA, or gave no LBA capacity.
    BadIdentify,
    /// A wait ran out.
    Timeout,
    /// The device set ERR or DF.
    Device { status: u8, error: u8 },
    /// An LBA past the disk or LBA28, or not 1 to `MOST` whole sectors.
    Range,
}

/// One ATA disk, the master on a channel.
pub struct Ata<P: Ports> {
    ports: P,
    base: u16,
    control: u16,
    sectors: u64,
    /// A wait ran out: the disk is not waited for again until it is ready.
    lost: bool,
    under_way: Option<UnderWay>,
    /// What the command moves.
    buffer: [u8; MOST * SECTOR],
}

/// The command under way (ADR-0471, ADR-0473).
struct UnderWay {
    command: u8,
    lba: u64,
    count: usize,
    /// Sectors moved so far.
    moved: usize,
    /// The disk has it; before that it was still busy.
    given: bool,
    wait: Wait,
}

impl<P: Ports> Ata<P> {
    /// Look for an ATA disk as master on the channel at `base`/`control`
    /// and read its IDENTIFY data. Only reads status until a device is
    /// seen; the caller must know the channel exists (PCI says so).
    pub fn probe(mut ports: P, base: u16, control: u16) -> Result<Self, AtaError> {
        let status = ports.inb(base + REG_STATUS);
        if status == 0xff {
            return Err(AtaError::NoDevice);
        }
        // Interrupts off: every command is polled.
        ports.outb(control, NIEN);
        ports.outb(base + REG_DEVICE, DEVICE_OBSOLETE);
        settle(&mut ports, control);
        for register in [REG_NSECT, REG_LBAL, REG_LBAM, REG_LBAH] {
            ports.outb(base + register, 0);
        }
        ports.outb(base + REG_CMD, CMD_ID_ATA);
        if ports.inb(base + REG_STATUS) == 0 {
            return Err(AtaError::NoDevice);
        }
        wait_not_busy(&mut ports, base)?;
        if ports.inb(base + REG_LBAM) != 0 || ports.inb(base + REG_LBAH) != 0 {
            return Err(AtaError::NotAta);
        }
        wait_data(&mut ports, base)?;
        let mut id = [0u16; 256];
        for word in id.iter_mut() {
            *word = ports.inw(base + REG_DATA);
        }
        let sectors = identify_sectors(&id)?;
        Ok(Self { ports, base, control, sectors, lost: false, under_way: None, buffer: [0; MOST * SECTOR] })
    }

    /// Sectors this driver may use: the disk's, at most LBA28's.
    pub fn sectors(&self) -> u64 {
        self.sectors.min(LBA28_SECTORS)
    }

    /// Note whether the disk stopped answering.
    fn done(&mut self, result: Result<(), AtaError>) -> Result<(), AtaError> {
        self.lost |= result == Err(AtaError::Timeout);
        result
    }

    fn start(&mut self, command: u8, lba: u64, count: usize) -> Result<(), AtaError> {
        if command != CMD_FLUSH && !(1..=MOST).contains(&count) || lba.saturating_add(count as u64) > self.sectors() {
            return Err(AtaError::Range);
        }
        if self.lost {
            if self.ports.inb(self.base + REG_STATUS) & (BUSY | DRQ) != 0 {
                return Err(AtaError::Timeout);
            }
            self.lost = false;
        }
        let wait = Wait::new(&mut self.ports);
        self.under_way = Some(UnderWay { command, lba, count, moved: 0, given: false, wait });
        Ok(())
    }

    /// Read `count` sectors; `finished` says how it ended.
    pub fn start_read(&mut self, lba: u64, count: usize) -> Result<(), AtaError> {
        self.start(CMD_PIO_READ, lba, count)
    }

    /// What the last read brought.
    pub fn take(&self, out: &mut [u8]) {
        let len = out.len().min(self.buffer.len());
        out[..len].copy_from_slice(&self.buffer[..len]);
    }

    /// Write whole sectors; `finished` says how it ended.
    pub fn start_write(&mut self, lba: u64, data: &[u8]) -> Result<(), AtaError> {
        if data.len() > self.buffer.len() || !data.len().is_multiple_of(SECTOR) {
            return Err(AtaError::Range);
        }
        self.start(CMD_PIO_WRITE, lba, data.len() / SECTOR)?;
        self.buffer[..data.len()].copy_from_slice(data);
        Ok(())
    }

    /// FLUSH CACHE: it has ended once every completed write is on the medium.
    pub fn start_flush(&mut self) -> Result<(), AtaError> {
        self.start(CMD_FLUSH, 0, 0)
    }

    /// See to the command under way: hand over what the disk is ready for,
    /// and say how it ended, or `None` while it has not. Never waits.
    pub fn finished(&mut self) -> Option<Result<(), AtaError>> {
        let result = self.look()?;
        self.under_way = None;
        Some(self.done(result))
    }

    fn look(&mut self) -> Option<Result<(), AtaError>> {
        let under_way = self.under_way.as_mut()?;
        let ports = &mut self.ports;
        loop {
            let status = ports.inb(self.base + REG_STATUS);
            let moves = under_way.moved < under_way.count;
            if status & BUSY != 0 || under_way.given && moves && status & (DRQ | ERR | DF) == 0 {
                return (!under_way.wait.goes_on(ports)).then_some(Err(AtaError::Timeout));
            }
            if !under_way.given {
                // What an earlier command left in the status is no concern of this one.
                under_way.given = true;
                give(ports, self.base, self.control, under_way);
                continue;
            }
            if status & (ERR | DF) != 0 {
                return Some(Err(AtaError::Device { status, error: ports.inb(self.base + REG_ERR) }));
            }
            if !moves {
                return Some(Ok(()));
            }
            let sector = &mut self.buffer[under_way.moved * SECTOR..][..SECTOR];
            for pair in sector.chunks_exact_mut(2) {
                if under_way.command == CMD_PIO_READ {
                    pair.copy_from_slice(&ports.inw(self.base + REG_DATA).to_le_bytes());
                } else {
                    ports.outw(self.base + REG_DATA, u16::from_le_bytes([pair[0], pair[1]]));
                }
            }
            under_way.moved += 1;
            settle(ports, self.control);
        }
    }

    /// Reset the channel after a wait ran out (ATA software reset). What the
    /// disk was doing is dropped; the next command waits until it is ready.
    pub fn restart(&mut self) {
        (self.under_way, self.lost) = (None, false);
        self.ports.outb(self.control, NIEN | SRST);
        // At least 5 microseconds.
        for _ in 0..16 {
            settle(&mut self.ports, self.control);
        }
        self.ports.outb(self.control, NIEN);
        // 2 ms before the status means anything; a clock that stands still
        // ends this by the count.
        let mut wait = Wait::new(&mut self.ports);
        while self.ports.ms().saturating_sub(wait.start) < 20 && wait.reads < 20_000 {
            settle(&mut self.ports, self.control);
            wait.reads += 1;
        }
    }

    #[cfg(test)]
    fn wait(&mut self) -> Result<(), AtaError> {
        loop {
            if let Some(result) = self.finished() {
                return result;
            }
        }
    }

    #[cfg(test)]
    pub fn read_sector(&mut self, lba: u64, out: &mut [u8]) -> Result<(), AtaError> {
        if out.len() != SECTOR {
            return Err(AtaError::Range);
        }
        self.start_read(lba, 1)?;
        self.wait()?;
        self.take(out);
        Ok(())
    }

    #[cfg(test)]
    pub fn write_sector(&mut self, lba: u64, data: &[u8]) -> Result<(), AtaError> {
        self.start_write(lba, data)?;
        self.wait()
    }

    #[cfg(test)]
    pub fn flush(&mut self) -> Result<(), AtaError> {
        self.start_flush()?;
        self.wait()
    }
}

/// Put a command into the registers of a disk that is not busy.
fn give<P: Ports>(ports: &mut P, base: u16, control: u16, command: &UnderWay) {
    let lba = command.lba;
    ports.outb(base + REG_DEVICE, DEVICE_OBSOLETE | LBA | ((lba >> 24) as u8 & 0x0f));
    settle(ports, control);
    if command.count > 0 {
        ports.outb(base + REG_NSECT, command.count as u8);
        ports.outb(base + REG_LBAL, lba as u8);
        ports.outb(base + REG_LBAM, (lba >> 8) as u8);
        ports.outb(base + REG_LBAH, (lba >> 16) as u8);
    }
    ports.outb(base + REG_CMD, command.command);
    // The status register answers for the new command after 400 ns.
    settle(ports, control);
}

/// About 400 ns for the device to answer a selection: four reads of the
/// alternate status register, which has no side effect.
fn settle<P: Ports>(ports: &mut P, control: u16) {
    for _ in 0..4 {
        ports.inb(control);
    }
}

/// One wait: until `PATIENCE_MS` passed, or `READS` were made with the clock
/// standing still.
struct Wait {
    start: u64,
    reads: u32,
}

impl Wait {
    fn new<P: Ports>(ports: &mut P) -> Self {
        Self { start: ports.ms(), reads: 0 }
    }

    /// Count one more status read; false once the wait is over.
    fn goes_on<P: Ports>(&mut self, ports: &mut P) -> bool {
        self.reads = self.reads.saturating_add(1);
        match ports.ms().saturating_sub(self.start) {
            0 => self.reads < READS,
            passed => passed < PATIENCE_MS,
        }
    }
}

fn wait_not_busy<P: Ports>(ports: &mut P, base: u16) -> Result<u8, AtaError> {
    let mut wait = Wait::new(ports);
    loop {
        let status = ports.inb(base + REG_STATUS);
        if status & BUSY == 0 {
            return Ok(status);
        }
        if !wait.goes_on(ports) {
            return Err(AtaError::Timeout);
        }
    }
}

/// Not busy, and either data ready or a reported failure.
fn wait_data<P: Ports>(ports: &mut P, base: u16) -> Result<(), AtaError> {
    let mut wait = Wait::new(ports);
    loop {
        let status = ports.inb(base + REG_STATUS);
        if status & BUSY == 0 {
            if status & (ERR | DF) != 0 {
                return Err(AtaError::Device { status, error: ports.inb(base + REG_ERR) });
            }
            if status & DRQ != 0 {
                return Ok(());
            }
        }
        if !wait.goes_on(ports) {
            return Err(AtaError::Timeout);
        }
    }
}

/// The LBA28 capacity from IDENTIFY DEVICE data. Word 0 bit 15 clear says
/// an ATA device; words 60-61 hold the addressable sectors.
pub fn identify_sectors(id: &[u16; 256]) -> Result<u64, AtaError> {
    if id[0] & 0x8000 != 0 {
        return Err(AtaError::BadIdentify);
    }
    let sectors = u64::from(id[ID_LBA_CAPACITY]) | (u64::from(id[ID_LBA_CAPACITY + 1]) << 16);
    if sectors == 0 {
        return Err(AtaError::BadIdentify);
    }
    Ok(sectors)
}

/// Whether a PCI function is an IDE controller whose primary channel is in
/// compatibility mode, so 0x1F0 and 0x3F6 are its ports.
pub fn legacy_primary(class: u8, subclass: u8, interface: u8) -> bool {
    class == 0x01 && subclass == 0x01 && interface & 0x01 == 0
}

/// Real port I/O on the boot CPU.
#[cfg(not(test))]
pub struct LegacyPorts;

#[cfg(not(test))]
impl Ports for LegacyPorts {
    fn inb(&mut self, port: u16) -> u8 {
        let value: u8;
        // SAFETY: a legacy ATA port of a channel PCI reported, read at CPL0.
        unsafe { core::arch::asm!("in al, dx", in("dx") port, out("al") value, options(nomem, nostack, preserves_flags)) };
        value
    }
    fn outb(&mut self, port: u16, value: u8) {
        // SAFETY: as for `inb`; only ATA task-file and control registers.
        unsafe { core::arch::asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags)) };
    }
    fn inw(&mut self, port: u16) -> u16 {
        let value: u16;
        // SAFETY: the ATA data register, read while DRQ is set.
        unsafe { core::arch::asm!("in ax, dx", in("dx") port, out("ax") value, options(nomem, nostack, preserves_flags)) };
        value
    }
    fn outw(&mut self, port: u16, value: u16) {
        // SAFETY: the ATA data register, written while DRQ is set.
        unsafe { core::arch::asm!("out dx, ax", in("dx") port, in("ax") value, options(nomem, nostack, preserves_flags)) };
    }
    fn ms(&mut self) -> u64 {
        crate::user_app::ticks() * 1000 / u64::from(crate::user_app::TICK_HZ)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A model of one ATA disk behind the primary channel, as QEMU's IDE
    /// core answers: commands complete at once, data moves by words.
    struct Model {
        disk: Vec<[u8; SECTOR]>,
        regs: [u8; 8],
        status: u8,
        buffer: Vec<u16>,
        at: usize,
        writing: Option<u64>,
        left: u8,
        flushes: usize,
        present: bool,
        atapi: bool,
        fail_lba: Option<u64>,
        control: Vec<u8>,
    }

    impl Model {
        fn new(sectors: usize) -> Self {
            Self {
                disk: vec![[0; SECTOR]; sectors],
                regs: [0; 8],
                status: 0x50,
                buffer: Vec::new(),
                at: 0,
                writing: None,
                left: 0,
                flushes: 0,
                present: true,
                atapi: false,
                fail_lba: None,
                control: Vec::new(),
            }
        }
        fn lba(&self) -> u64 {
            u64::from(self.regs[3]) | u64::from(self.regs[4]) << 8 | u64::from(self.regs[5]) << 16
                | u64::from(self.regs[6] & 0x0f) << 24
        }
        fn sector(&mut self, lba: u64) {
            self.buffer = self.disk[lba as usize].chunks(2).map(|p| u16::from_le_bytes([p[0], p[1]])).collect();
            (self.at, self.status) = (0, 0x58);
        }
        fn command(&mut self, command: u8) {
            self.left = self.regs[2];
            match command {
                CMD_ID_ATA if self.atapi => {
                    self.regs[4] = 0x14;
                    self.regs[5] = 0xeb;
                    self.status = 0x51;
                }
                CMD_ID_ATA => {
                    let mut id = vec![0u16; 256];
                    id[0] = 0x0040;
                    id[60] = self.disk.len() as u16;
                    id[61] = (self.disk.len() >> 16) as u16;
                    self.buffer = id;
                    self.at = 0;
                    self.status = 0x58;
                }
                CMD_PIO_READ | CMD_PIO_WRITE if Some(self.lba()) == self.fail_lba => {
                    self.status = 0x51;
                    self.regs[1] = 0x10;
                }
                CMD_PIO_READ => {
                    self.writing = None;
                    self.sector(self.lba());
                }
                CMD_PIO_WRITE => {
                    self.buffer.clear();
                    self.writing = Some(self.lba());
                    self.status = 0x58;
                }
                CMD_FLUSH => {
                    self.flushes += 1;
                    self.status = 0x50;
                }
                _ => {
                    self.status = 0x51;
                    self.regs[1] = 0x04;
                }
            }
        }
    }

    impl Ports for &mut Model {
        fn inb(&mut self, port: u16) -> u8 {
            if !self.present {
                return 0xff;
            }
            match port {
                0x1f7 | 0x3f6 => self.status,
                0x1f0..=0x1f6 => self.regs[usize::from(port - 0x1f0)],
                _ => 0xff,
            }
        }
        fn outb(&mut self, port: u16, value: u8) {
            match port {
                0x1f7 => self.command(value),
                0x3f6 => self.control.push(value),
                0x1f1..=0x1f6 => self.regs[usize::from(port - 0x1f0)] = value,
                _ => panic!("write to port {port:#x}"),
            }
        }
        fn inw(&mut self, port: u16) -> u16 {
            assert_eq!(port, 0x1f0);
            assert_ne!(self.status & DRQ, 0, "data read without DRQ");
            let word = self.buffer[self.at];
            self.at += 1;
            if self.at == self.buffer.len() {
                self.status = 0x50;
                self.left = self.left.saturating_sub(1);
                if self.left > 0 && self.buffer.len() == 256 {
                    self.sector(self.lba() + u64::from(self.regs[2] - self.left));
                }
            }
            word
        }
        fn outw(&mut self, port: u16, value: u16) {
            assert_eq!(port, 0x1f0);
            assert_ne!(self.status & DRQ, 0, "data write without DRQ");
            self.buffer.push(value);
            if self.buffer.len() == 256 {
                let lba = self.writing.take().unwrap() as usize;
                for (i, word) in self.buffer.iter().enumerate() {
                    self.disk[lba][2 * i..2 * i + 2].copy_from_slice(&word.to_le_bytes());
                }
                self.buffer.clear();
                self.left -= 1;
                if self.left > 0 { self.writing = Some(lba as u64 + 1) } else { self.status = 0x50 }
            }
        }
        fn ms(&mut self) -> u64 {
            0
        }
    }

    #[test]
    fn probe_reads_the_capacity_with_interrupts_off() {
        let mut model = Model::new(8192);
        let ata = Ata::probe(&mut model, PRIMARY, PRIMARY_CONTROL).unwrap();
        assert_eq!(ata.sectors(), 8192);
        drop(ata);
        assert_eq!(model.control, [NIEN]);
    }

    #[test]
    fn probe_refuses_a_floating_bus_and_an_atapi_device() {
        let mut model = Model::new(16);
        model.present = false;
        assert_eq!(Ata::probe(&mut model, PRIMARY, PRIMARY_CONTROL).err(), Some(AtaError::NoDevice));
        // Nothing is written where nothing answers.
        assert!(model.control.is_empty());
        let mut model = Model::new(16);
        model.atapi = true;
        assert_eq!(Ata::probe(&mut model, PRIMARY, PRIMARY_CONTROL).err(), Some(AtaError::NotAta));
    }

    #[test]
    fn sectors_round_trip_at_lba28_addresses() {
        let mut model = Model::new(70_000);
        let mut ata = Ata::probe(&mut model, PRIMARY, PRIMARY_CONTROL).unwrap();
        for lba in [0u64, 1, 255, 256, 65_535, 65_536, 69_999] {
            let data: Vec<u8> = (0..SECTOR).map(|i| (i as u64 ^ lba) as u8).collect();
            ata.write_sector(lba, &data).unwrap();
            let mut back = [0u8; SECTOR];
            ata.read_sector(lba, &mut back).unwrap();
            assert_eq!(&back[..], &data[..], "lba {lba}");
        }
        ata.flush().unwrap();
        drop(ata);
        assert_eq!(model.flushes, 1);
        assert_eq!(model.disk[65_536][0], 0);
        assert_eq!(model.disk[1][1], 0);
        assert_eq!(model.disk[69_999][2], (2u64 ^ 69_999) as u8);
    }

    #[test]
    fn eight_sectors_go_in_one_command() {
        let mut model = Model::new(100);
        let mut ata = Ata::probe(&mut model, PRIMARY, PRIMARY_CONTROL).unwrap();
        let data: Vec<u8> = (0..MOST * SECTOR).map(|i| (i / 3) as u8).collect();
        ata.start_write(92, &data).unwrap();
        ata.wait().unwrap();
        ata.start_read(92, MOST).unwrap();
        ata.wait().unwrap();
        let mut back = vec![0; MOST * SECTOR];
        ata.take(&mut back);
        assert_eq!(back, data);
        for (lba, count) in [(93, MOST), (0, 0), (0, MOST + 1), (u64::MAX, 1)] {
            assert_eq!(ata.start_read(lba, count), Err(AtaError::Range), "{lba} {count}");
        }
        assert_eq!(ata.start_write(0, &data[..700]), Err(AtaError::Range));
        drop(ata);
        assert_eq!(model.disk[99][..], data[7 * SECTOR..]);
    }

    #[test]
    fn a_reset_makes_the_disk_answer_again_and_is_not_waited_for() {
        let mut ports = Slow { now: 5, step: 1, reads: 0, busy_ms: u64::MAX, until: 0 };
        let mut ata = slow(&mut ports);
        assert_eq!(ata.flush(), Err(AtaError::Timeout));
        ata.restart();
        // Still busy with the reset: the command waits, not its caller.
        ata.ports.until = ata.ports.now + 500;
        ata.ports.busy_ms = 10;
        assert_eq!(ata.start_flush(), Ok(()));
        assert_eq!(ata.finished(), None);
        assert_eq!(ata.wait(), Ok(()));
    }

    #[test]
    fn out_of_range_bad_buffers_and_device_errors_are_refused() {
        let mut model = Model::new(100);
        model.fail_lba = Some(7);
        let mut ata = Ata::probe(&mut model, PRIMARY, PRIMARY_CONTROL).unwrap();
        let mut sector = [0u8; SECTOR];
        assert_eq!(ata.read_sector(100, &mut sector), Err(AtaError::Range));
        assert_eq!(ata.write_sector(0, &sector[..511]), Err(AtaError::Range));
        assert_eq!(ata.read_sector(0, &mut [0u8; 1024]), Err(AtaError::Range));
        assert_eq!(ata.read_sector(7, &mut sector), Err(AtaError::Device { status: 0x51, error: 0x10 }));
    }

    #[test]
    fn identify_data_must_be_ata_with_a_capacity() {
        let mut id = [0u16; 256];
        assert_eq!(identify_sectors(&id), Err(AtaError::BadIdentify));
        id[60] = 0x2000;
        id[61] = 0x0001;
        assert_eq!(identify_sectors(&id), Ok(0x1_2000));
        id[0] = 0x8000;
        assert_eq!(identify_sectors(&id), Err(AtaError::BadIdentify));
    }

    #[test]
    fn only_a_compatibility_mode_ide_primary_is_legacy() {
        assert!(legacy_primary(0x01, 0x01, 0x80));
        assert!(legacy_primary(0x01, 0x01, 0x8a));
        assert!(!legacy_primary(0x01, 0x01, 0x8f));
        assert!(!legacy_primary(0x01, 0x06, 0x01));
        assert!(!legacy_primary(0x02, 0x01, 0x00));
    }

    /// Busy for a time after each command, on a clock that runs or not.
    struct Slow {
        now: u64,
        step: u64,
        reads: u32,
        /// How long a command takes.
        busy_ms: u64,
        until: u64,
    }

    impl Ports for &mut Slow {
        fn inb(&mut self, _: u16) -> u8 {
            self.now += self.step;
            self.reads += 1;
            if self.now < self.until { BUSY } else { 0x50 }
        }
        fn outb(&mut self, port: u16, _: u8) {
            if port == PRIMARY + REG_CMD {
                self.until = self.now.saturating_add(self.busy_ms);
            }
        }
        fn inw(&mut self, _: u16) -> u16 {
            0
        }
        fn outw(&mut self, _: u16, _: u16) {}
        fn ms(&mut self) -> u64 {
            self.now
        }
    }

    fn slow(ports: &mut Slow) -> Ata<&mut Slow> {
        Ata { ports, base: PRIMARY, control: PRIMARY_CONTROL, sectors: 8, lost: false, under_way: None, buffer: [0; MOST * SECTOR] }
    }

    #[test]
    fn a_slow_flush_is_waited_for() {
        let mut ports = Slow { now: 5, step: 1, reads: 0, busy_ms: 20_000, until: 0 };
        assert_eq!(slow(&mut ports).flush(), Ok(()));
        assert!(ports.now >= 20_000);
    }

    #[test]
    fn a_disk_that_stopped_answering_is_waited_for_once() {
        let mut ports = Slow { now: 5, step: 1, reads: 0, busy_ms: PATIENCE_MS + 1000, until: 0 };
        let mut ata = slow(&mut ports);
        assert_eq!(ata.flush(), Err(AtaError::Timeout));
        let (now, reads) = (ata.ports.now, ata.ports.reads);
        assert!((PATIENCE_MS..PATIENCE_MS + 100).contains(&now), "{now}");
        // No command is sent to it and nothing waits.
        assert_eq!(ata.flush(), Err(AtaError::Timeout));
        assert_eq!(ata.read_sector(0, &mut [0; SECTOR]), Err(AtaError::Timeout));
        assert_eq!(ata.ports.reads, reads + 2);
        // It came back: the next command goes to it.
        (ata.ports.now, ata.ports.busy_ms) = (100_000, 10);
        assert_eq!(ata.flush(), Ok(()));
        assert_eq!(ata.flush(), Ok(()));
    }

    #[test]
    fn a_device_that_never_finishes_times_out() {
        struct Stuck;
        impl Ports for Stuck {
            fn inb(&mut self, _: u16) -> u8 {
                BUSY
            }
            fn outb(&mut self, _: u16, _: u8) {}
            fn inw(&mut self, _: u16) -> u16 {
                0
            }
            fn outw(&mut self, _: u16, _: u16) {}
            // Interrupts are off: only the reads end this.
            fn ms(&mut self) -> u64 {
                7
            }
        }
        assert_eq!(Ata::probe(Stuck, PRIMARY, PRIMARY_CONTROL).err(), Some(AtaError::Timeout));
    }
}
