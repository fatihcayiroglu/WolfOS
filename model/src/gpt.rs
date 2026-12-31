//! GUID partition tables (UEFI 2.10, section 5): read with every bound and
//! checksum checked, and written for a disk WolfOS is installed on.
//!
//! The CRCs find damage, they do not prove who wrote a table.
//!
//! No allocation: the caller supplies one scratch block.

pub trait BlockDevice {
    /// Bytes per block: 512 or 4096.
    fn block_size(&self) -> usize;
    fn blocks(&self) -> u64;
    /// Read exactly one block.
    fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError>;
    /// Write exactly one block.
    fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError>;
    /// Persist all prior successful writes before permitting later writes
    /// to publish any references to them. No default no-op on real disks.
    fn flush(&mut self) -> Result<(), IoError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IoError;

/// A GUID as stored on disk: the first three fields little-endian.
pub const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> [u8; 16] {
    let a = a.to_le_bytes();
    let b = b.to_le_bytes();
    let c = c.to_le_bytes();
    [
        a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6],
        d[7],
    ]
}

/// 5a3c1e70-9b2d-4f61-8e47-1d0c6a2b9f33
pub const DATA_TYPE: [u8; 16] = guid(
    0x5a3c_1e70,
    0x9b2d,
    0x4f61,
    [0x8e, 0x47, 0x1d, 0x0c, 0x6a, 0x2b, 0x9f, 0x33],
);
/// The EFI system partition: c12a7328-f81f-11d2-ba4b-00a0c93ec93b
pub const ESP_TYPE: [u8; 16] = guid(0xc12a_7328, 0xf81f, 0x11d2, [0xba, 0x4b, 0x00, 0xa0, 0xc9, 0x3e, 0xc9, 0x3b]);
/// The BIOS boot partition: 21686148-6449-6e6f-744e-656564454649
pub const BIOS_BOOT_TYPE: [u8; 16] = guid(0x2168_6148, 0x6449, 0x6e6f, [0x74, 0x4e, 0x65, 0x65, 0x64, 0x45, 0x46, 0x49]);

pub const GPT_SIGNATURE: [u8; 8] = *b"EFI PART";
pub const GPT_REVISION: u32 = 0x0001_0000;
const GPT_HEADER_MIN: usize = 92;
const MAX_ENTRIES: u32 = 1024;

/// CRC-32 (IEEE), fed in pieces.
#[derive(Clone, Copy)]
pub struct Crc32(u32);

impl Default for Crc32 {
    fn default() -> Self {
        Self::new()
    }
}

impl Crc32 {
    pub const fn new() -> Self {
        Self(!0)
    }

    pub fn update(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (self.0 & 1).wrapping_neg();
                self.0 = (self.0 >> 1) ^ (0xedb8_8320 & mask);
            }
        }
    }

    pub const fn finish(self) -> u32 {
        !self.0
    }
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    let mut word = [0u8; 4];
    word.copy_from_slice(&bytes[at..at + 4]);
    u32::from_le_bytes(word)
}

/// Eight little-endian bytes of `bytes`, from `at` on.
pub fn u64_at(bytes: &[u8], at: usize) -> u64 {
    let mut word = [0u8; 8];
    word.copy_from_slice(&bytes[at..at + 8]);
    u64::from_le_bytes(word)
}

/// Inclusive block range of a partition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extent {
    pub first: u64,
    pub last: u64,
}

impl Extent {
    pub const fn blocks(&self) -> u64 {
        self.last - self.first + 1
    }

    pub const fn overlaps(&self, other: &Extent) -> bool {
        self.first <= other.last && other.first <= self.last
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GptError {
    Io,
    BlockSize,
    ProtectiveMbr,
    Signature,
    Revision,
    HeaderSize,
    HeaderCrc,
    Location,
    Bounds,
    EntryShape,
    EntriesCrc,
}

/// A header that passed every check of `read_header`.
pub struct Header {
    pub first_usable: u64,
    pub last_usable: u64,
    pub entries_lba: u64,
    pub entries: u32,
    pub entry_size: u32,
    pub entries_crc: u32,
}

/// The header in block `at`, if it is intact and fits the disk.
pub fn read_header(
    dev: &mut impl BlockDevice,
    scratch: &mut [u8],
    at: u64,
) -> Result<Header, GptError> {
    let size = dev.block_size();
    let block = &mut scratch[..size];
    dev.read(at, block).map_err(|_| GptError::Io)?;
    if block[0..8] != GPT_SIGNATURE {
        return Err(GptError::Signature);
    }
    if u32_at(block, 8) != GPT_REVISION {
        return Err(GptError::Revision);
    }
    let header_size = u32_at(block, 12) as usize;
    if !(GPT_HEADER_MIN..=size).contains(&header_size) {
        return Err(GptError::HeaderSize);
    }
    let stored = u32_at(block, 16);
    let mut crc = Crc32::new();
    crc.update(&block[..16]);
    crc.update(&[0; 4]);
    crc.update(&block[20..header_size]);
    if crc.finish() != stored {
        return Err(GptError::HeaderCrc);
    }
    if u64_at(block, 24) != at {
        return Err(GptError::Location);
    }
    let header = Header {
        first_usable: u64_at(block, 40),
        last_usable: u64_at(block, 48),
        entries_lba: u64_at(block, 72),
        entries: u32_at(block, 80),
        entry_size: u32_at(block, 84),
        entries_crc: u32_at(block, 88),
    };
    let entry_size = header.entry_size as usize;
    if entry_size < 128 || !entry_size.is_power_of_two() || size % entry_size != 0 {
        return Err(GptError::EntryShape);
    }
    if header.entries == 0 || header.entries > MAX_ENTRIES {
        return Err(GptError::EntryShape);
    }
    let blocks = dev.blocks();
    let array_bytes = u64::from(header.entries) * entry_size as u64;
    let array_blocks = array_bytes.div_ceil(size as u64);
    let array = Extent {
        first: header.entries_lba,
        last: header
            .entries_lba
            .checked_add(array_blocks - 1)
            .ok_or(GptError::Bounds)?,
    };
    let usable = Extent {
        first: header.first_usable,
        last: header.last_usable,
    };
    if header.first_usable < 2
        || header.first_usable > header.last_usable
        || header.last_usable >= blocks.saturating_sub(1)
        || array.first < 1
        || array.last >= blocks
        || array.overlaps(&usable)
        || (array.first..=array.last).contains(&at)
    {
        return Err(GptError::Bounds);
    }
    Ok(header)
}

/// What a partition is for, as WolfOS uses them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Start,
    Files,
    Other,
}

impl Part {
    pub fn of(kind: &[u8; 16]) -> Self {
        match *kind {
            ESP_TYPE | BIOS_BOOT_TYPE => Self::Start,
            DATA_TYPE => Self::Files,
            _ => Self::Other,
        }
    }
}

/// One used entry of a partition array.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub kind: [u8; 16],
    pub extent: Extent,
    /// The extent is in order and inside the header's usable blocks.
    pub usable: bool,
}

/// Give `each` every used entry of the header's array. An error of `each`
/// ends the walk; an array that does not match its CRC is an error even if
/// `each` accepted all of it.
pub fn each_entry<E>(
    dev: &mut impl BlockDevice,
    scratch: &mut [u8],
    header: &Header,
    mut each: impl FnMut(Entry) -> Result<(), E>,
) -> Result<Result<(), E>, GptError> {
    let size = dev.block_size();
    let entry_size = header.entry_size as usize;
    let mut crc = Crc32::new();
    let mut left = header.entries;
    let mut lba = header.entries_lba;
    while left > 0 {
        let block = &mut scratch[..size];
        dev.read(lba, block).map_err(|_| GptError::Io)?;
        for entry in block.chunks_exact(entry_size) {
            if left == 0 {
                break;
            }
            crc.update(entry);
            left -= 1;
            let mut kind = [0; 16];
            kind.copy_from_slice(&entry[..16]);
            if kind == [0; 16] {
                continue;
            }
            let extent = Extent { first: u64_at(entry, 32), last: u64_at(entry, 40) };
            let usable = extent.first <= extent.last
                && extent.first >= header.first_usable
                && extent.last <= header.last_usable;
            if let Err(why) = each(Entry { kind, extent, usable }) {
                return Ok(Err(why));
            }
        }
        lba += 1;
    }
    if crc.finish() != header.entries_crc {
        return Err(GptError::EntriesCrc);
    }
    Ok(Ok(()))
}

/// Whether block 0 is a master boot record that keeps other systems off a
/// GPT disk.
pub fn is_protective(block: &[u8]) -> bool {
    block[510] == 0x55 && block[511] == 0xaa && (0..4).any(|entry| block[446 + entry * 16 + 4] == 0xee)
}

/// A table for 512-byte blocks, with 128 entries of 128 bytes: what every
/// tool writes.
pub struct Table<'a> {
    pub blocks: u64,
    pub disk: [u8; 16],
    pub partitions: &'a [Partition<'a>],
}

pub struct Partition<'a> {
    pub kind: [u8; 16],
    pub id: [u8; 16],
    pub extent: Extent,
    /// ASCII, at most 36 letters.
    pub name: &'a str,
}

const ENTRIES: u32 = 128;
const ENTRY: usize = 128;
/// Blocks of the array, and of an array with its header.
const ARRAY_BLOCKS: u64 = 32;
pub const TABLE_BLOCKS: u64 = ARRAY_BLOCKS + 1;

impl Table<'_> {
    /// The blocks partitions may use.
    pub const fn usable(blocks: u64) -> Extent {
        Extent { first: 1 + TABLE_BLOCKS, last: blocks - 1 - TABLE_BLOCKS }
    }

    /// Where the backup's array starts; its header is the disk's last block.
    pub const fn backup_array(&self) -> u64 {
        self.blocks - TABLE_BLOCKS
    }

    /// Block `index` of the array.
    pub fn array_block(&self, index: u64, out: &mut [u8; 512]) {
        out.fill(0);
        let per_block = 512 / ENTRY;
        let from = (index as usize).saturating_mul(per_block);
        for (entry, partition) in out.chunks_exact_mut(ENTRY).zip(self.partitions.iter().skip(from)) {
            entry[..16].copy_from_slice(&partition.kind);
            entry[16..32].copy_from_slice(&partition.id);
            entry[32..40].copy_from_slice(&partition.extent.first.to_le_bytes());
            entry[40..48].copy_from_slice(&partition.extent.last.to_le_bytes());
            for (unit, letter) in entry[56..].chunks_exact_mut(2).zip(partition.name.bytes()) {
                unit[0] = letter;
            }
        }
    }

    /// The primary header, or the backup's.
    pub fn header(&self, backup: bool, out: &mut [u8; 512]) {
        let mut crc = Crc32::new();
        for index in 0..ARRAY_BLOCKS {
            self.array_block(index, out);
            crc.update(out);
        }
        let last = self.blocks - 1;
        let (at, other, array) = if backup { (last, 1, self.backup_array()) } else { (1, last, 2) };
        let usable = Self::usable(self.blocks);
        out.fill(0);
        out[..8].copy_from_slice(&GPT_SIGNATURE);
        out[8..12].copy_from_slice(&GPT_REVISION.to_le_bytes());
        out[12..16].copy_from_slice(&(GPT_HEADER_MIN as u32).to_le_bytes());
        out[24..32].copy_from_slice(&at.to_le_bytes());
        out[32..40].copy_from_slice(&other.to_le_bytes());
        out[40..48].copy_from_slice(&usable.first.to_le_bytes());
        out[48..56].copy_from_slice(&usable.last.to_le_bytes());
        out[56..72].copy_from_slice(&self.disk);
        out[72..80].copy_from_slice(&array.to_le_bytes());
        out[80..84].copy_from_slice(&ENTRIES.to_le_bytes());
        out[84..88].copy_from_slice(&(ENTRY as u32).to_le_bytes());
        out[88..92].copy_from_slice(&crc.finish().to_le_bytes());
        let mut crc = Crc32::new();
        crc.update(&out[..GPT_HEADER_MIN]);
        out[16..20].copy_from_slice(&crc.finish().to_le_bytes());
    }

    /// The four partition records of the protective master boot record and
    /// its signature, bytes 446 to 511 of block 0.
    pub fn protective(&self) -> [u8; 66] {
        let mut out = [0; 66];
        out[1..4].copy_from_slice(&[0x00, 0x02, 0x00]);
        out[4] = 0xee;
        out[5..8].copy_from_slice(&[0xff; 3]);
        out[8..12].copy_from_slice(&1u32.to_le_bytes());
        out[12..16].copy_from_slice(&u32::try_from(self.blocks - 1).unwrap_or(u32::MAX).to_le_bytes());
        out[64..].copy_from_slice(&[0x55, 0xaa]);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Disk(Vec<[u8; 512]>);

    impl BlockDevice for Disk {
        fn block_size(&self) -> usize {
            512
        }
        fn blocks(&self) -> u64 {
            self.0.len() as u64
        }
        fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> {
            block.copy_from_slice(self.0.get(lba as usize).ok_or(IoError)?);
            Ok(())
        }
        fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
            self.0[lba as usize].copy_from_slice(block);
            Ok(())
        }
        fn flush(&mut self) -> Result<(), IoError> {
            Ok(())
        }
    }

    /// Six partitions, so that the array uses a second block.
    #[test]
    fn a_written_table_reads_back_from_either_end() {
        let partitions: Vec<Partition> = (0..6u8)
            .map(|n| Partition {
                kind: [n + 1; 16],
                id: [n + 100; 16],
                extent: Extent { first: 40 + u64::from(n) * 10, last: 49 + u64::from(n) * 10 },
                name: "part",
            })
            .collect();
        let table = Table { blocks: 200, disk: [9; 16], partitions: &partitions };
        let mut disk = Disk(vec![[0; 512]; 200]);
        for index in 0..32 {
            let mut block = [0; 512];
            table.array_block(index, &mut block);
            disk.0[2 + index as usize] = block;
            disk.0[(table.backup_array() + index) as usize] = block;
        }
        table.header(false, &mut disk.0[1]);
        table.header(true, &mut disk.0[199]);
        disk.0[0][446..].copy_from_slice(&table.protective());
        assert!(is_protective(&disk.0[0]));
        let mut scratch = [0; 512];
        for at in [1, 199] {
            let header = read_header(&mut disk, &mut scratch, at).unwrap();
            let mut seen = Vec::new();
            let all = each_entry(&mut disk, &mut scratch, &header, |entry| {
                assert!(entry.usable);
                seen.push((entry.kind, entry.extent));
                if entry.kind == [7; 16] { Err("never") } else { Ok(()) }
            });
            assert_eq!(all, Ok(Ok(())));
            assert_eq!(seen, partitions.iter().map(|p| (p.kind, p.extent)).collect::<Vec<_>>());
        }
        let header = read_header(&mut disk, &mut scratch, 1).unwrap();
        assert_eq!(each_entry(&mut disk, &mut scratch, &header, |_| Err("stop")), Ok(Err("stop")));
        disk.0[3][40] ^= 1;
        assert_eq!(each_entry(&mut disk, &mut scratch, &header, |_| Ok::<(), ()>(())), Err(GptError::EntriesCrc));
        disk.0[1][60] ^= 1;
        assert!(matches!(read_header(&mut disk, &mut scratch, 1), Err(GptError::HeaderCrc)));
    }
}
