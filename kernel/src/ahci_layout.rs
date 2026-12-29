//! AHCI host bus adapter register, command and FIS layouts, and the ATA
//! IDENTIFY DEVICE data the native AHCI driver reads.
//!
//! Pure functions only, so the encodings the driver relies on are
//! host-tested (`rustc --test`). Offsets and bit positions follow the Serial
//! ATA Advanced Host Controller Interface specification, revision 1.3.1:
//! HBA registers (section 3.1), port registers (section 3.3), the command
//! list and command table (sections 4.2.2 and 4.2.3) and the received FIS
//! area (section 4.2.1). The Register Host to Device FIS follows Serial ATA
//! revision 3.x (section 10.5.6), and the commands and IDENTIFY DEVICE words
//! follow ATA/ATAPI Command Set ACS-3 (sections 7.12, 7.22, 7.25, 7.67 and
//! 9.10).

/// HBA registers, from the start of ABAR (BAR5).
pub const REG_CAP: usize = 0x00;
pub const REG_GHC: usize = 0x04;
pub const REG_IS: usize = 0x08;
pub const REG_PI: usize = 0x0c;
pub const REG_VS: usize = 0x10;
pub const REG_CAP2: usize = 0x24;

/// Port registers, from the port's 128-byte block.
pub const PORT_BASE: usize = 0x100;
pub const PORT_STRIDE: usize = 0x80;
pub const PX_CLB: usize = 0x00;
pub const PX_CLBU: usize = 0x04;
pub const PX_FB: usize = 0x08;
pub const PX_FBU: usize = 0x0c;
pub const PX_IS: usize = 0x10;
pub const PX_IE: usize = 0x14;
pub const PX_CMD: usize = 0x18;
pub const PX_TFD: usize = 0x20;
pub const PX_SIG: usize = 0x24;
pub const PX_SSTS: usize = 0x28;
pub const PX_SERR: usize = 0x30;
pub const PX_CI: usize = 0x38;

/// AHCI defines 32 ports; PI has a bit for each.
pub const MAX_PORTS: usize = 32;

pub const GHC_HR: u32 = 1 << 0;
pub const GHC_IE: u32 = 1 << 1;
pub const GHC_AE: u32 = 1 << 31;

pub const CAP_S64A: u32 = 1 << 31;
/// Staggered spin-up (CAP.SSS): ports wait for software to spin them up.
pub const CAP_SSS: u32 = 1 << 27;
/// BIOS/OS handoff supported (CAP2.BOH).
pub const CAP2_BOH: u32 = 1 << 0;

pub const CMD_ST: u32 = 1 << 0;
pub const CMD_FRE: u32 = 1 << 4;
pub const CMD_FR: u32 = 1 << 14;
pub const CMD_CR: u32 = 1 << 15;

/// PxIS errors that stop the port's command processing.
pub const IS_TFES: u32 = 1 << 30;
pub const IS_HBFS: u32 = 1 << 29;
pub const IS_HBDS: u32 = 1 << 28;
pub const IS_IFS: u32 = 1 << 27;
pub const IS_FATAL: u32 = IS_TFES | IS_HBFS | IS_HBDS | IS_IFS;

/// ATA status bits in PxTFD.STS.
#[cfg(any(test, feature = "ahci-driver-smoke", ahci_translated, feature = "ahci-fault-smoke"))]
pub const STS_ERR: u8 = 1 << 0;
pub const STS_DRQ: u8 = 1 << 3;
pub const STS_BSY: u8 = 1 << 7;

/// Device signatures in PxSIG.
pub const SIG_ATA: u32 = 0x0000_0101;
pub const SIG_ATAPI: u32 = 0xeb14_0101;

/// ATA commands.
pub const ATA_IDENTIFY: u8 = 0xec;
pub const ATA_READ_DMA_EXT: u8 = 0x25;
pub const ATA_WRITE_DMA_EXT: u8 = 0x35;
/// The same, ended once the sectors are on the medium.
#[cfg(any(test, ahci_desktop))]
pub const ATA_WRITE_DMA_FUA_EXT: u8 = 0x3d;
// The proofs that write also flush; the fault proof only reads.
#[cfg(any(test, feature = "ahci-driver-smoke", feature = "ahci-wolffs-smoke", ahci_translated))]
pub const ATA_FLUSH_CACHE_EXT: u8 = 0xea;

/// Register Host to Device FIS.
pub const FIS_H2D: u8 = 0x27;
pub const FIS_H2D_DWORDS: u32 = 5;
/// The command register is updated by this FIS (byte 1, bit 7).
pub const FIS_COMMAND: u8 = 1 << 7;
/// LBA addressing (Device register bit 6).
pub const DEVICE_LBA: u8 = 1 << 6;

/// The command list: 32 headers of 32 bytes, 1 KiB aligned.
pub const HEADER_BYTES: usize = 32;
pub const LIST_BYTES: usize = 32 * HEADER_BYTES;
/// The received FIS area: 256 bytes, 256-byte aligned.
pub const RECEIVED_FIS_BYTES: usize = 256;
/// In it, what the disk sends when a command ends, before PxCI tells it: its
/// type is in the first byte (AHCI 1.3.1, 4.2.1).
#[cfg(any(test, ahci_desktop))]
pub const RECEIVED_D2H: usize = 0x40;
#[cfg(any(test, ahci_desktop))]
pub const FIS_D2H: u8 = 0x34;

/// Whether it is worth asking the HBA how far a command is. Its registers are
/// slow to read, and whoever waits looks thousands of times a tick: until the
/// disk has sent the word it sends at a command's end, which the HBA puts in
/// memory, they are asked once a tick. That also finds a fault without one.
#[cfg(any(test, ahci_desktop))]
#[derive(Clone, Copy)]
pub struct Word {
    /// It came, and what it told of was not found yet; or was.
    told: bool,
    found: bool,
    tick: u64,
    looks: u32,
}

#[cfg(any(test, ahci_desktop))]
impl Word {
    pub const NEW: Self = Self { told: false, found: false, tick: 0, looks: 0 };
    /// So many looks at most, should the clock stand still.
    pub const LOOKS: u32 = 4096;

    /// Look once: whether the registers are to be read. `came` says that a
    /// word is there that was not at the last look.
    pub fn due(&mut self, came: bool, tick: u64) -> bool {
        let new = tick != self.tick;
        if came {
            (self.told, self.found) = (true, false);
        } else if new {
            // It told of what an earlier look had found already.
            self.told = false;
        }
        self.looks += 1;
        let due = self.told || new || self.looks >= Self::LOOKS;
        if due {
            (self.tick, self.looks) = (tick, 0);
        }
        due
    }

    /// They were read, and a command had ended or not. PxCI may follow the
    /// word a moment later, and one word may tell of several.
    pub fn asked(&mut self, ended: bool) {
        self.found |= ended;
        self.told &= ended || !self.found;
    }
}

/// A command table: the 64-byte command FIS, the 16-byte ATAPI command, 48
/// reserved bytes, then the PRD table. 128-byte aligned.
pub const TABLE_PRDT: usize = 0x80;
pub const PRD_BYTES: usize = 16;
/// The largest byte count one PRD entry can describe (22 bits, plus one).
pub const PRD_MAX_BYTES: u32 = 1 << 22;
/// Logical sectors this driver accepts.
pub const SECTOR_BYTES: u32 = 512;

/// What the driver reads in CAP.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// Ports the HBA supports (CAP.NP + 1).
    pub ports: u32,
    /// Command slots per port (CAP.NCS + 1).
    pub slots: u32,
    /// 64-bit addressing (CAP.S64A).
    pub wide: bool,
}

pub const fn capabilities(cap: u32) -> Capabilities {
    Capabilities { ports: (cap & 0x1f) + 1, slots: ((cap >> 8) & 0x1f) + 1, wide: cap & CAP_S64A != 0 }
}

/// The offset of port `port`'s register `register` in ABAR.
pub const fn port_register(port: usize, register: usize) -> usize {
    PORT_BASE + port * PORT_STRIDE + register
}

/// Whether port `port`'s whole register block lies in the first `bytes` of
/// ABAR, the part the driver maps.
pub const fn port_within(port: usize, bytes: usize) -> bool {
    port < MAX_PORTS && port_register(port, PORT_STRIDE) <= bytes
}

/// PxSSTS: a device is present and its link is up (DET = 3), in the active
/// power state (IPM = 1).
pub const fn link_up(ssts: u32) -> bool {
    ssts & 0xf == 3 && (ssts >> 8) & 0xf == 1
}

/// PxTFD: the device is neither busy nor waiting for data.
pub const fn idle(tfd: u32) -> bool {
    tfd as u8 & (STS_BSY | STS_DRQ) == 0
}

/// PxTFD's ATA status and error registers.
#[cfg(any(test, feature = "ahci-driver-smoke", ahci_translated, feature = "ahci-fault-smoke"))]
pub const fn task_file(tfd: u32) -> (u8, u8) {
    (tfd as u8, (tfd >> 8) as u8)
}

/// The port's engines: command list running (PxCMD.CR) or FIS receive
/// running (PxCMD.FR).
pub const fn engines_running(cmd: u32) -> bool {
    cmd & (CMD_CR | CMD_FR) != 0
}

/// Why an address cannot be given to the HBA.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutError {
    /// Not aligned as the structure needs.
    Unaligned,
    /// Above 4 GiB on an HBA without 64-bit addressing.
    TooHigh,
    /// A byte count of 0, odd, or more than one PRD entry describes.
    BadLength,
}

/// Check `address` for a structure needing `align`-byte alignment.
pub const fn dma_address(address: u64, align: u64, wide: bool) -> Result<u64, LayoutError> {
    if address % align != 0 {
        Err(LayoutError::Unaligned)
    } else if !wide && address >> 32 != 0 {
        Err(LayoutError::TooHigh)
    } else {
        Ok(address)
    }
}

/// A command header: a command FIS of `FIS_H2D_DWORDS`, `prds` PRD entries,
/// writing to the device if `write`, its table at `table`.
pub fn header(table: u64, prds: u16, write: bool) -> [u8; HEADER_BYTES] {
    let mut out = [0u8; HEADER_BYTES];
    let dw0 = FIS_H2D_DWORDS | (u32::from(write) << 6) | (u32::from(prds) << 16);
    out[0..4].copy_from_slice(&dw0.to_le_bytes());
    // DW1 (PRDBC) starts at 0; the HBA counts the bytes it moves.
    out[8..12].copy_from_slice(&(table as u32).to_le_bytes());
    out[12..16].copy_from_slice(&((table >> 32) as u32).to_le_bytes());
    out
}

/// The byte count the HBA reports it moved for a command (PRDBC).
pub fn transferred(header: &[u8]) -> u32 {
    u32::from_le_bytes([header[4], header[5], header[6], header[7]])
}

/// One PRD entry for `bytes` bytes at `address` (word aligned).
pub fn prd(address: u64, bytes: u32) -> Result<[u8; PRD_BYTES], LayoutError> {
    if address % 2 != 0 {
        return Err(LayoutError::Unaligned);
    }
    if bytes == 0 || bytes % 2 != 0 || bytes > PRD_MAX_BYTES {
        return Err(LayoutError::BadLength);
    }
    let mut out = [0u8; PRD_BYTES];
    out[0..4].copy_from_slice(&(address as u32).to_le_bytes());
    out[4..8].copy_from_slice(&((address >> 32) as u32).to_le_bytes());
    out[12..16].copy_from_slice(&(bytes - 1).to_le_bytes());
    Ok(out)
}

/// A Register Host to Device FIS for `command` at 48-bit `lba` for `count`
/// sectors.
pub fn command_fis(command: u8, lba: u64, count: u16) -> [u8; 20] {
    let mut fis = [0u8; 20];
    fis[0] = FIS_H2D;
    fis[1] = FIS_COMMAND;
    fis[2] = command;
    fis[4] = lba as u8;
    fis[5] = (lba >> 8) as u8;
    fis[6] = (lba >> 16) as u8;
    fis[7] = DEVICE_LBA;
    fis[8] = (lba >> 24) as u8;
    fis[9] = (lba >> 32) as u8;
    fis[10] = (lba >> 40) as u8;
    fis[12] = count as u8;
    fis[13] = (count >> 8) as u8;
    fis
}

/// What IDENTIFY DEVICE tells the driver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity {
    pub serial: [u8; 20],
    pub firmware: [u8; 8],
    pub model: [u8; 40],
    /// Addressable sectors with 48-bit commands.
    pub sectors: u64,
    pub sector_bytes: u32,
    /// It has WRITE DMA FUA EXT (word 84 bit 6).
    #[cfg(any(test, ahci_desktop))]
    pub writes_through: bool,
}

/// Why IDENTIFY DEVICE data is not usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdentifyError {
    /// Shorter than 512 bytes.
    Short,
    /// The device does not support LBA addressing (word 49 bit 9).
    NoLba,
    /// The device does not support 48-bit addresses (word 83 bit 10).
    NoLba48,
    /// No sectors, or logical sectors other than 512 bytes.
    Geometry,
}

fn word(data: &[u8], n: usize) -> u16 {
    u16::from_le_bytes([data[2 * n], data[2 * n + 1]])
}

/// ATA strings hold two characters a word, the first in the high byte.
fn string<const N: usize>(data: &[u8], first: usize) -> [u8; N] {
    let mut out = [0u8; N];
    for (i, pair) in out.chunks_exact_mut(2).enumerate() {
        let [high, low] = word(data, first + i).to_be_bytes();
        pair[0] = high;
        pair[1] = low;
    }
    out
}

pub fn identify(data: &[u8]) -> Result<Identity, IdentifyError> {
    if data.len() < 512 {
        return Err(IdentifyError::Short);
    }
    if word(data, 49) & (1 << 9) == 0 {
        return Err(IdentifyError::NoLba);
    }
    if word(data, 83) & (1 << 10) == 0 {
        return Err(IdentifyError::NoLba48);
    }
    let sectors = (100..104).rev().fold(0u64, |total, n| (total << 16) | u64::from(word(data, n)));
    // Word 106 is valid when bit 14 is set and bit 15 clear; bit 12 says
    // words 117-118 give the logical sector size in words.
    let w106 = word(data, 106);
    let sector_bytes = if w106 & 0xc000 == 0x4000 && w106 & (1 << 12) != 0 {
        ((u32::from(word(data, 118)) << 16) | u32::from(word(data, 117))) * 2
    } else {
        SECTOR_BYTES
    };
    if sectors == 0 || sector_bytes != SECTOR_BYTES {
        return Err(IdentifyError::Geometry);
    }
    Ok(Identity {
        serial: string(data, 10),
        firmware: string(data, 23),
        model: string(data, 27),
        sectors,
        sector_bytes,
        // Word 84 is valid when bit 14 is set and bit 15 clear.
        #[cfg(any(test, ahci_desktop))]
        writes_through: word(data, 84) & 0xc040 == 0x4040,
    })
}

/// An ATA string with its padding spaces and NULs cut from both ends.
pub fn trimmed(field: &[u8]) -> &[u8] {
    let start = field.iter().position(|&b| b != b' ' && b != 0).unwrap_or(field.len());
    let end = field.iter().rposition(|&b| b != b' ' && b != 0).map_or(start, |i| i + 1);
    &field[start..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_registers_are_read_when_the_disk_sent_word_and_else_once_a_tick() {
        let mut word = Word::NEW;
        // Nothing comes: once in each tick, however often one looks.
        let asked = (0..5000u32).filter(|n| {
            let due = word.due(false, 10 + u64::from(n / 1000));
            if due { word.asked(false); }
            due
        }).count();
        assert_eq!(asked, 5);
        // A word, and PxCI follows it two looks later; then no more is read.
        assert!(word.due(true, 14));
        word.asked(false);
        assert!(word.due(false, 14));
        word.asked(false);
        assert!(word.due(false, 14));
        word.asked(true);
        assert!(word.due(false, 14));
        word.asked(false);
        assert!(!word.due(false, 14));
        // One that tells what was found already ends with its tick.
        assert!(word.due(false, 15));
        word.asked(true);
        assert!(word.due(true, 15));
        word.asked(false);
        assert!(word.due(false, 15) && word.due(false, 16));
        word.asked(false);
        assert!(!word.due(false, 16));
        // With a clock that stands still a fault is found all the same.
        let looks = (1..).find(|_| word.due(false, 16)).unwrap();
        assert!(looks <= Word::LOOKS);
    }

    fn identify_page(sectors: u64) -> [u8; 512] {
        let mut data = [0u8; 512];
        let mut put = |n: usize, value: u16| data[2 * n..2 * n + 2].copy_from_slice(&value.to_le_bytes());
        put(49, 1 << 9);
        put(83, 1 << 10);
        for (i, n) in (100..104).enumerate() {
            put(n, (sectors >> (16 * i)) as u16);
        }
        // "SERIAL01" padded, "FW1.0", "WOLF DISK".
        let text = |data: &mut [u8; 512], first: usize, words: usize, s: &[u8]| {
            for i in 0..words {
                let pair = [*s.get(2 * i).unwrap_or(&b' '), *s.get(2 * i + 1).unwrap_or(&b' ')];
                data[2 * (first + i)..2 * (first + i) + 2].copy_from_slice(&u16::from_be_bytes(pair).to_le_bytes());
            }
        };
        text(&mut data, 10, 10, b"SERIAL01");
        text(&mut data, 23, 4, b"FW1.0");
        text(&mut data, 27, 20, b"WOLF DISK");
        data
    }

    #[test]
    fn registers_sit_where_ahci_puts_them() {
        assert_eq!((REG_CAP, REG_GHC, REG_IS, REG_PI, REG_VS, REG_CAP2), (0, 4, 8, 0xc, 0x10, 0x24));
        assert_eq!(port_register(0, PX_CLB), 0x100);
        assert_eq!(port_register(2, PX_CMD), 0x100 + 2 * 0x80 + 0x18);
        assert_eq!(port_register(31, PX_CI), 0x100 + 31 * 0x80 + 0x38);
        assert_eq!(
            (PX_CLBU, PX_FB, PX_FBU, PX_IS, PX_IE, PX_TFD, PX_SIG, PX_SSTS, PX_SERR),
            (4, 8, 0xc, 0x10, 0x14, 0x20, 0x24, 0x28, 0x30)
        );
        // One page holds the HBA registers and ports 0 to 29.
        assert!(port_within(0, 4096) && port_within(29, 4096));
        assert!(!port_within(30, 4096) && !port_within(31, 4096) && port_within(31, 0x1100));
        assert!(!port_within(32, 0x2000));
    }

    #[test]
    fn capabilities_count_ports_and_slots_from_zero() {
        assert_eq!(capabilities(0), Capabilities { ports: 1, slots: 1, wide: false });
        // QEMU's ICH9: six ports, 32 slots, 64-bit addressing.
        assert_eq!(capabilities(0xc0141f05), Capabilities { ports: 6, slots: 32, wide: true });
    }

    #[test]
    fn a_link_is_up_only_with_a_device_in_the_active_state() {
        assert!(link_up(0x123));
        // DET 3 with any speed, in the active state; not DET 1 or 4, nor
        // the Partial, Slumber or DevSleep states.
        assert!(link_up(0x113) && link_up(0x103));
        assert!(!link_up(0x121) && !link_up(0x124) && !link_up(0x223) && !link_up(0x623) && !link_up(0));
        assert!(idle(0x50) && !idle(0x80) && !idle(0x58) && idle(0x0451));
        assert_eq!(task_file(0x0451), (0x51, 0x04));
        assert!(engines_running(CMD_CR) && engines_running(CMD_FR) && !engines_running(CMD_ST | CMD_FRE));
    }

    #[test]
    fn a_header_names_its_table_fis_length_prds_and_direction() {
        let read = header(0x1_2345_6780, 1, false);
        assert_eq!(&read[0..4], &[5, 0, 1, 0]);
        assert_eq!(transferred(&read), 0);
        assert_eq!(&read[8..16], &[0x80, 0x67, 0x45, 0x23, 1, 0, 0, 0]);
        let write = header(0x1000, 2, true);
        assert_eq!(&write[0..4], &[5 | 1 << 6, 0, 2, 0]);
        let mut done = write;
        done[4..8].copy_from_slice(&4096u32.to_le_bytes());
        assert_eq!(transferred(&done), 4096);
    }

    #[test]
    fn a_prd_entry_counts_bytes_less_one_and_refuses_odd_ones() {
        let entry = prd(0x2_0000_1000, 4096).unwrap();
        assert_eq!(&entry[0..8], &[0, 0x10, 0, 0, 2, 0, 0, 0]);
        assert_eq!(u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]), 4095);
        assert_eq!(prd(0x1001, 512), Err(LayoutError::Unaligned));
        assert_eq!(prd(0x1000, 0), Err(LayoutError::BadLength));
        assert_eq!(prd(0x1000, 511), Err(LayoutError::BadLength));
        assert_eq!(prd(0x1000, PRD_MAX_BYTES + 2), Err(LayoutError::BadLength));
        assert!(prd(0x1000, PRD_MAX_BYTES).is_ok());
    }

    #[test]
    fn structures_need_their_alignment_and_low_memory_without_s64a() {
        assert_eq!(dma_address(0x1000, 1024, false), Ok(0x1000));
        assert_eq!(dma_address(0x1100, 256, false), Ok(0x1100));
        assert_eq!(dma_address(0x1080, 256, true), Err(LayoutError::Unaligned));
        assert_eq!(dma_address(0x1_0000_0000, 128, false), Err(LayoutError::TooHigh));
        assert_eq!(dma_address(0x1_0000_0000, 128, true), Ok(0x1_0000_0000));
    }

    #[test]
    fn the_command_fis_spreads_the_lba_and_count_over_its_registers() {
        let fis = command_fis(ATA_READ_DMA_EXT, 0x0605_0403_0201, 0x0a08);
        assert_eq!(fis[..4], [0x27, 0x80, 0x25, 0]);
        assert_eq!(fis[4..14], [1, 2, 3, 0x40, 4, 5, 6, 0, 8, 0x0a]);
        assert!(fis[14..].iter().all(|&b| b == 0));
        assert_eq!(command_fis(ATA_IDENTIFY, 0, 0)[2], 0xec);
        assert_eq!((ATA_WRITE_DMA_EXT, ATA_FLUSH_CACHE_EXT), (0x35, 0xea));
    }

    #[test]
    fn identify_reads_strings_and_the_48_bit_sector_count() {
        let id = identify(&identify_page(0x0001_0000_0800)).unwrap();
        assert_eq!(id.sectors, 0x0001_0000_0800);
        assert_eq!(id.sector_bytes, 512);
        assert_eq!(trimmed(&id.serial), b"SERIAL01");
        assert_eq!(trimmed(&id.firmware), b"FW1.0");
        assert_eq!(trimmed(&id.model), b"WOLF DISK");
        assert_eq!(trimmed(b"  \0"), b"");
    }

    #[test]
    fn identify_refuses_devices_this_driver_cannot_address() {
        assert_eq!(identify(&[0; 100]), Err(IdentifyError::Short));
        let mut no_lba = identify_page(2048);
        no_lba[98] = 0;
        no_lba[99] = 0;
        assert_eq!(identify(&no_lba), Err(IdentifyError::NoLba));
        let mut no_48 = identify_page(2048);
        no_48[166] = 0;
        no_48[167] = 0;
        assert_eq!(identify(&no_48), Err(IdentifyError::NoLba48));
        assert_eq!(identify(&identify_page(0)), Err(IdentifyError::Geometry));
        // 4 KiB logical sectors: word 106 valid with bit 12, 2048 words.
        let mut big = identify_page(2048);
        big[212..214].copy_from_slice(&0x5000u16.to_le_bytes());
        big[234..236].copy_from_slice(&2048u16.to_le_bytes());
        assert_eq!(identify(&big), Err(IdentifyError::Geometry));
        // Word 106 without its validity bits is ignored.
        big[212..214].copy_from_slice(&0x1000u16.to_le_bytes());
        assert_eq!(identify(&big).map(|id| id.sector_bytes), Ok(512));
    }

    #[test]
    fn fatal_port_errors_are_the_four_that_stop_the_port() {
        assert_eq!(IS_FATAL, 0x7800_0000);
        assert_eq!((GHC_HR, GHC_IE, GHC_AE), (1, 2, 0x8000_0000));
        assert_eq!((CMD_ST, CMD_FRE, CMD_FR, CMD_CR), (1, 0x10, 0x4000, 0x8000));
        assert_eq!((SIG_ATA, SIG_ATAPI, CAP2_BOH, CAP_SSS), (0x101, 0xeb14_0101, 1, 1 << 27));
        assert_eq!((STS_ERR, STS_DRQ, STS_BSY), (1, 8, 0x80));
    }
}
