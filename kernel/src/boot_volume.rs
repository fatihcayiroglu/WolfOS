//! The boot volume behind the A/B slots: a GPT disk with three WolfOS
//! partitions, read through a block device to produce the boot decision.
//!
//! Partitions, found by type GUID, each exactly once:
//! - Slot record (`RECORD_TYPE`): the two `boot_slots` record copies, at
//!   the start of partition blocks 0 and 1, so a torn write of one block
//!   never touches the other copy.
//! - System slot A and B (`SLOT_A_TYPE`, `SLOT_B_TYPE`): block 0 holds a
//!   slot header (magic, format, the signed manifest and its signature,
//!   zero padding); the image follows from block 1, `image_len` bytes.
//!
//! One more partition is optional, at most once: user data (`DATA_TYPE`),
//! a WolfFS volume that Recovery can list and show read-only. It must not
//! overlap the other three, so writes to it can never reach a slot or the
//! record. The boot decision itself never reads it.
//!
//! `prepare_boot` reads the GPT (the primary header, else the backup in
//! the last block), loads the record, measures both slot images by
//! streaming them through SHA-256, asks `boot_slots::decide` with the
//! signature check, and writes the new record, if the decision has one,
//! before returning. A slot that cannot be read or laid out is simply
//! unmeasured, so the signature check refuses it and the other slot or
//! Recovery is chosen. Nothing here trusts the GPT for authenticity: its
//! CRCs detect damage, the signature decides what may start.
//!
//! No allocation: the caller supplies one scratch block.
#![cfg_attr(not(test), allow(dead_code))]

#[cfg(test)]
#[path = "boot_image_check.rs"]
mod boot_image_check;
#[cfg(test)]
#[path = "boot_slots.rs"]
mod boot_slots;

use crate::boot_image_check::{
    ImageKey, MANIFEST_BYTES, Measure, SignatureCheck, SignedImage, SlotEvidence,
    TRUSTED_IMAGE_KEYS,
};
use crate::boot_slots::{self as slots, Decision, RECORD_BYTES, Record};

pub trait BlockDevice {
    /// Bytes per block: 512 or 4096.
    fn block_size(&self) -> usize;
    fn blocks(&self) -> u64;
    /// Read exactly one block.
    fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError>;
    /// Write exactly one block.
    fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError>;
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

/// 5a3c1e70-9b2d-4f61-8e47-1d0c6a2b9f30
pub const RECORD_TYPE: [u8; 16] = guid(
    0x5a3c_1e70,
    0x9b2d,
    0x4f61,
    [0x8e, 0x47, 0x1d, 0x0c, 0x6a, 0x2b, 0x9f, 0x30],
);
/// 5a3c1e70-9b2d-4f61-8e47-1d0c6a2b9f31
pub const SLOT_A_TYPE: [u8; 16] = guid(
    0x5a3c_1e70,
    0x9b2d,
    0x4f61,
    [0x8e, 0x47, 0x1d, 0x0c, 0x6a, 0x2b, 0x9f, 0x31],
);
/// 5a3c1e70-9b2d-4f61-8e47-1d0c6a2b9f32
pub const SLOT_B_TYPE: [u8; 16] = guid(
    0x5a3c_1e70,
    0x9b2d,
    0x4f61,
    [0x8e, 0x47, 0x1d, 0x0c, 0x6a, 0x2b, 0x9f, 0x32],
);
/// 5a3c1e70-9b2d-4f61-8e47-1d0c6a2b9f33
pub const DATA_TYPE: [u8; 16] = guid(
    0x5a3c_1e70,
    0x9b2d,
    0x4f61,
    [0x8e, 0x47, 0x1d, 0x0c, 0x6a, 0x2b, 0x9f, 0x33],
);

const GPT_SIGNATURE: [u8; 8] = *b"EFI PART";
const GPT_REVISION: u32 = 0x0001_0000;
const GPT_HEADER_MIN: usize = 92;
const MAX_ENTRIES: u32 = 1024;
const SLOT_MAGIC: [u8; 4] = *b"WSIS";
const SLOT_FORMAT: u8 = 1;
const SLOT_MANIFEST_AT: usize = 8;
const SLOT_SIGNATURE_AT: usize = SLOT_MANIFEST_AT + MANIFEST_BYTES;
pub const SLOT_HEADER_BYTES: usize = SLOT_SIGNATURE_AT + 64;

/// CRC-32 (IEEE, as `boot_slots::crc32`), fed in pieces.
#[derive(Clone, Copy)]
struct Crc32(u32);

impl Crc32 {
    const fn new() -> Self {
        Self(!0)
    }

    fn update(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (self.0 & 1).wrapping_neg();
                self.0 = (self.0 >> 1) ^ (0xedb8_8320 & mask);
            }
        }
    }

    const fn finish(self) -> u32 {
        !self.0
    }
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    let mut word = [0u8; 4];
    word.copy_from_slice(&bytes[at..at + 4]);
    u32::from_le_bytes(word)
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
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

    const fn overlaps(&self, other: &Extent) -> bool {
        self.first <= other.last && other.first <= self.last
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub record: Extent,
    pub slots: [Extent; 2],
    /// The optional user data partition.
    pub data: Option<Extent>,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VolumeError {
    /// Neither GPT header was usable: why the primary, then the backup.
    NoGpt {
        primary: GptError,
        backup: GptError,
    },
    PartitionMissing,
    PartitionDuplicate,
    PartitionBounds,
    PartitionOverlap,
    RecordTooSmall,
    RecordIo,
    /// Neither record copy is valid.
    NoRecord,
    /// The new record could not be written: start nothing.
    RecordWrite,
    Scratch,
}

struct Header {
    first_usable: u64,
    last_usable: u64,
    entries_lba: u64,
    entries: u32,
    entry_size: u32,
    entries_crc: u32,
}

fn check_block_size(dev: &impl BlockDevice, scratch: &[u8]) -> Result<usize, VolumeError> {
    let size = dev.block_size();
    if size != 512 && size != 4096 {
        return Err(VolumeError::NoGpt {
            primary: GptError::BlockSize,
            backup: GptError::BlockSize,
        });
    }
    if scratch.len() < size {
        return Err(VolumeError::Scratch);
    }
    Ok(size)
}

fn read_header(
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

fn read_layout(
    dev: &mut impl BlockDevice,
    scratch: &mut [u8],
    header: &Header,
) -> Result<Layout, VolumeError> {
    let size = dev.block_size();
    let entry_size = header.entry_size as usize;
    let per_block = size / entry_size;
    let mut found: [Option<Extent>; 4] = [None; 4];
    let mut crc = Crc32::new();
    let mut seen = 0u32;
    let mut lba = header.entries_lba;
    let usable = Extent {
        first: header.first_usable,
        last: header.last_usable,
    };
    while seen < header.entries {
        let block = &mut scratch[..size];
        dev.read(lba, block).map_err(|_| VolumeError::NoGpt {
            primary: GptError::Io,
            backup: GptError::Io,
        })?;
        for index in 0..per_block {
            if seen == header.entries {
                break;
            }
            let entry = &block[index * entry_size..(index + 1) * entry_size];
            crc.update(entry);
            seen += 1;
            let which = if entry[0..16] == RECORD_TYPE {
                0
            } else if entry[0..16] == SLOT_A_TYPE {
                1
            } else if entry[0..16] == SLOT_B_TYPE {
                2
            } else if entry[0..16] == DATA_TYPE {
                3
            } else {
                continue;
            };
            let extent = Extent {
                first: u64_at(entry, 32),
                last: u64_at(entry, 40),
            };
            if extent.first > extent.last
                || extent.first < usable.first
                || extent.last > usable.last
            {
                return Err(VolumeError::PartitionBounds);
            }
            if found[which].replace(extent).is_some() {
                return Err(VolumeError::PartitionDuplicate);
            }
        }
        lba += 1;
    }
    if crc.finish() != header.entries_crc {
        return Err(VolumeError::NoGpt {
            primary: GptError::EntriesCrc,
            backup: GptError::EntriesCrc,
        });
    }
    let [Some(record), Some(a), Some(b), data] = found else {
        return Err(VolumeError::PartitionMissing);
    };
    let apart = |x: &Extent, others: &[Extent]| others.iter().all(|o| !x.overlaps(o));
    if !apart(&record, &[a, b]) || !apart(&a, &[b]) || data.is_some_and(|d| !apart(&d, &[record, a, b]))
    {
        return Err(VolumeError::PartitionOverlap);
    }
    Ok(Layout {
        record,
        slots: [a, b],
        data,
    })
}

/// Find the WolfOS partitions: the primary GPT if its header and entry
/// array are intact, otherwise the backup in the last block.
pub fn find_layout(dev: &mut impl BlockDevice, scratch: &mut [u8]) -> Result<Layout, VolumeError> {
    let size = check_block_size(dev, scratch)?;
    let block = &mut scratch[..size];
    let mbr_ok = dev.read(0, block).is_ok()
        && block[510] == 0x55
        && block[511] == 0xaa
        && (0..4).any(|entry| block[446 + entry * 16 + 4] == 0xee);
    if !mbr_ok {
        return Err(VolumeError::NoGpt {
            primary: GptError::ProtectiveMbr,
            backup: GptError::ProtectiveMbr,
        });
    }
    let primary = match read_header(dev, scratch, 1) {
        Ok(header) => match read_layout(dev, scratch, &header) {
            Err(VolumeError::NoGpt { primary, .. }) => primary,
            other => return other,
        },
        Err(why) => why,
    };
    let last = dev.blocks().saturating_sub(1);
    let backup = match read_header(dev, scratch, last) {
        Ok(header) => match read_layout(dev, scratch, &header) {
            Err(VolumeError::NoGpt { primary: why, .. }) => why,
            other => return other,
        },
        Err(why) => why,
    };
    Err(VolumeError::NoGpt { primary, backup })
}

/// Both record copies, then which one the loaded record came from.
pub fn load_record(
    dev: &mut impl BlockDevice,
    scratch: &mut [u8],
    layout: &Layout,
) -> Result<(Record, usize), VolumeError> {
    let size = check_block_size(dev, scratch)?;
    if layout.record.blocks() < 2 {
        return Err(VolumeError::RecordTooSmall);
    }
    let mut copies = [[0u8; RECORD_BYTES]; 2];
    for (index, copy) in copies.iter_mut().enumerate() {
        let block = &mut scratch[..size];
        // An unreadable copy counts as damaged; the other may still load.
        if dev.read(layout.record.first + index as u64, block).is_ok() {
            copy.copy_from_slice(&block[..RECORD_BYTES]);
        }
    }
    slots::load([&copies[0], &copies[1]]).ok_or(VolumeError::NoRecord)
}

/// Write `record` over the copy that did not hold the loaded one.
pub fn store_record(
    dev: &mut impl BlockDevice,
    scratch: &mut [u8],
    layout: &Layout,
    record: &Record,
    loaded_from: usize,
) -> Result<(), VolumeError> {
    let size = check_block_size(dev, scratch)?;
    if layout.record.blocks() < 2 {
        return Err(VolumeError::RecordTooSmall);
    }
    let block = &mut scratch[..size];
    block.fill(0);
    block[..RECORD_BYTES].copy_from_slice(&slots::encode(record));
    let target = slots::write_target(loaded_from) as u64;
    dev.write(layout.record.first + target, block)
        .map_err(|_| VolumeError::RecordWrite)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotReadError {
    Io,
    Magic,
    Format,
    Padding,
    TooLong,
}

/// Read a slot's header and measure its image.
pub fn read_slot(
    dev: &mut impl BlockDevice,
    scratch: &mut [u8],
    slot: Extent,
) -> Result<SlotEvidence, SlotReadError> {
    let size = dev.block_size();
    let block = &mut scratch[..size];
    dev.read(slot.first, block).map_err(|_| SlotReadError::Io)?;
    if block[0..4] != SLOT_MAGIC {
        return Err(SlotReadError::Magic);
    }
    if block[4] != SLOT_FORMAT {
        return Err(SlotReadError::Format);
    }
    if block[5..SLOT_MANIFEST_AT].iter().any(|b| *b != 0)
        || block[SLOT_HEADER_BYTES..].iter().any(|b| *b != 0)
    {
        return Err(SlotReadError::Padding);
    }
    let mut signed = SignedImage {
        manifest: [0; MANIFEST_BYTES],
        signature: [0; 64],
    };
    signed
        .manifest
        .copy_from_slice(&block[SLOT_MANIFEST_AT..SLOT_SIGNATURE_AT]);
    signed
        .signature
        .copy_from_slice(&block[SLOT_SIGNATURE_AT..SLOT_HEADER_BYTES]);
    // The length is only used to bound the read; the signature check
    // compares it, and the digest, with what is measured here.
    let image_len = u64_at(&signed.manifest, 13);
    let room = (slot.blocks() - 1).saturating_mul(size as u64);
    if image_len > room {
        return Err(SlotReadError::TooLong);
    }
    let mut measure = Measure::new();
    let mut left = image_len;
    let mut lba = slot.first + 1;
    while left > 0 {
        let block = &mut scratch[..size];
        dev.read(lba, block).map_err(|_| SlotReadError::Io)?;
        let take = left.min(size as u64) as usize;
        measure.update(&block[..take]);
        left -= take as u64;
        lba += 1;
    }
    Ok(SlotEvidence {
        signed,
        measured: measure.finish(),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prepared {
    pub layout: Layout,
    /// Already persisted when it carries a record.
    pub decision: Decision,
    /// Why a slot could not be measured, if it could not.
    pub unread: [Option<SlotReadError>; 2],
}

/// The production path: only provisioned keys may approve an image.
pub fn prepare_boot(
    dev: &mut impl BlockDevice,
    scratch: &mut [u8],
) -> Result<Prepared, VolumeError> {
    prepare_boot_with_keys(dev, scratch, &TRUSTED_IMAGE_KEYS)
}

pub(crate) fn prepare_boot_with_keys(
    dev: &mut impl BlockDevice,
    scratch: &mut [u8],
    keys: &[ImageKey],
) -> Result<Prepared, VolumeError> {
    let layout = find_layout(dev, scratch)?;
    let (record, loaded_from) = load_record(dev, scratch, &layout)?;
    let a = read_slot(dev, scratch, layout.slots[0]);
    let b = read_slot(dev, scratch, layout.slots[1]);
    let unread = [a.err(), b.err()];
    let check = SignatureCheck::with_keys(keys, a.ok(), b.ok());
    let decision = slots::decide(&record, &check);
    if let Decision::Boot {
        record: Some(next), ..
    } = decision
    {
        store_record(dev, scratch, &layout, &next, loaded_from)?;
    }
    Ok(Prepared {
        layout,
        decision,
        unread,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot_image_check::SystemImageManifest;
    use crate::boot_slots::{Manifest, Refusal, Slot, SlotState};
    use ed25519_dalek::{Signer, SigningKey};

    const BS: usize = 512;
    const BLOCKS: u64 = 256;
    const ENTRIES: u32 = 128;
    const RECORD: Extent = Extent {
        first: 40,
        last: 41,
    };
    const A: Extent = Extent {
        first: 64,
        last: 127,
    };
    const B: Extent = Extent {
        first: 128,
        last: 191,
    };

    struct Disk {
        bytes: Vec<u8>,
        size: usize,
        fail_read: Option<u64>,
        fail_write: bool,
        writes: Vec<u64>,
    }

    impl BlockDevice for Disk {
        fn block_size(&self) -> usize {
            self.size
        }
        fn blocks(&self) -> u64 {
            (self.bytes.len() / self.size) as u64
        }
        fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> {
            if self.fail_read == Some(lba) || lba >= self.blocks() || block.len() != self.size {
                return Err(IoError);
            }
            let at = lba as usize * self.size;
            block.copy_from_slice(&self.bytes[at..at + self.size]);
            Ok(())
        }
        fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
            if self.fail_write || lba >= self.blocks() || block.len() != self.size {
                return Err(IoError);
            }
            self.writes.push(lba);
            let at = lba as usize * self.size;
            self.bytes[at..at + self.size].copy_from_slice(block);
            Ok(())
        }
    }

    fn entry(type_guid: [u8; 16], extent: Extent) -> [u8; 128] {
        let mut out = [0u8; 128];
        out[0..16].copy_from_slice(&type_guid);
        out[16] = 1;
        out[32..40].copy_from_slice(&extent.first.to_le_bytes());
        out[40..48].copy_from_slice(&extent.last.to_le_bytes());
        out
    }

    fn header(at: u64, alternate: u64, entries_lba: u64, entries_crc: u32) -> [u8; 92] {
        let mut out = [0u8; 92];
        out[0..8].copy_from_slice(&GPT_SIGNATURE);
        out[8..12].copy_from_slice(&GPT_REVISION.to_le_bytes());
        out[12..16].copy_from_slice(&92u32.to_le_bytes());
        out[24..32].copy_from_slice(&at.to_le_bytes());
        out[32..40].copy_from_slice(&alternate.to_le_bytes());
        out[40..48].copy_from_slice(&34u64.to_le_bytes());
        out[48..56].copy_from_slice(&(BLOCKS - 34).to_le_bytes());
        out[72..80].copy_from_slice(&entries_lba.to_le_bytes());
        out[80..84].copy_from_slice(&ENTRIES.to_le_bytes());
        out[84..88].copy_from_slice(&128u32.to_le_bytes());
        out[88..92].copy_from_slice(&entries_crc.to_le_bytes());
        let crc = slots::crc32(&out);
        out[16..20].copy_from_slice(&crc.to_le_bytes());
        out
    }

    fn put(disk: &mut [u8], lba: u64, at: usize, bytes: &[u8]) {
        let start = lba as usize * BS + at;
        disk[start..start + bytes.len()].copy_from_slice(bytes);
    }

    fn signer(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn test_keys() -> [ImageKey; 1] {
        [ImageKey {
            key_id: 1,
            public_key: signer(41).verifying_key().to_bytes(),
        }]
    }

    fn image(version: u64, len: usize) -> Vec<u8> {
        (0..len)
            .map(|i| (i as u64).wrapping_mul(31).wrapping_add(version) as u8)
            .collect()
    }

    fn write_slot(disk: &mut [u8], slot: Extent, image: &[u8], version: u64) -> Manifest {
        let mut measure = Measure::new();
        measure.update(image);
        let measured = measure.finish();
        let manifest = SystemImageManifest {
            version,
            image_len: measured.len,
            image_sha256: measured.sha256,
            key_id: 1,
        };
        let signature = signer(41).sign(&manifest.signed_message()).to_bytes();
        let mut head = [0u8; SLOT_HEADER_BYTES];
        head[0..4].copy_from_slice(&SLOT_MAGIC);
        head[4] = SLOT_FORMAT;
        head[SLOT_MANIFEST_AT..SLOT_SIGNATURE_AT].copy_from_slice(&manifest.canonical_bytes());
        head[SLOT_SIGNATURE_AT..].copy_from_slice(&signature);
        put(disk, slot.first, 0, &head);
        put(disk, slot.first + 1, 0, image);
        Manifest {
            version,
            digest: measured.sha256,
        }
    }

    /// A GPT disk with both headers, a record with A Good (v7) and B
    /// Pending (v8, staged), and both images signed with the test key.
    fn disk() -> Disk {
        let mut bytes = vec![0u8; BLOCKS as usize * BS];
        bytes[446 + 4] = 0xee;
        bytes[510] = 0x55;
        bytes[511] = 0xaa;
        let mut array = vec![0u8; ENTRIES as usize * 128];
        array[0..128].copy_from_slice(&entry(
            [0x11; 16],
            Extent {
                first: 34,
                last: 39,
            },
        ));
        array[128..256].copy_from_slice(&entry(RECORD_TYPE, RECORD));
        array[256..384].copy_from_slice(&entry(SLOT_A_TYPE, A));
        array[384..512].copy_from_slice(&entry(SLOT_B_TYPE, B));
        let crc = slots::crc32(&array);
        put(&mut bytes, 2, 0, &array);
        put(&mut bytes, 1, 0, &header(1, BLOCKS - 1, 2, crc));
        put(&mut bytes, BLOCKS - 33, 0, &array);
        put(
            &mut bytes,
            BLOCKS - 1,
            0,
            &header(BLOCKS - 1, 1, BLOCKS - 33, crc),
        );
        let old = write_slot(&mut bytes, A, &image(7, 3000), 7);
        let new = write_slot(&mut bytes, B, &image(8, 5000), 8);
        let installed = Record::install(old);
        let cleared = slots::clear_inactive(&installed).unwrap();
        let staged = slots::stage(&cleared, new).unwrap();
        put(&mut bytes, RECORD.first, 0, &slots::encode(&installed));
        put(&mut bytes, RECORD.first + 1, 0, &slots::encode(&staged));
        Disk {
            bytes,
            size: BS,
            fail_read: None,
            fail_write: false,
            writes: Vec::new(),
        }
    }

    fn prepare(disk: &mut Disk) -> Result<Prepared, VolumeError> {
        let mut scratch = [0u8; 4096];
        prepare_boot_with_keys(disk, &mut scratch, &test_keys())
    }

    fn reload(disk: &mut Disk) -> (Record, usize) {
        let mut scratch = [0u8; 4096];
        let layout = find_layout(disk, &mut scratch).unwrap();
        load_record(disk, &mut scratch, &layout).unwrap()
    }

    #[test]
    fn guids_are_stored_mixed_endian_and_the_crc_matches_boot_slots() {
        assert_eq!(
            SLOT_A_TYPE,
            [
                0x70, 0x1e, 0x3c, 0x5a, 0x2d, 0x9b, 0x61, 0x4f, 0x8e, 0x47, 0x1d, 0x0c, 0x6a, 0x2b,
                0x9f, 0x31
            ]
        );
        let mut crc = Crc32::new();
        crc.update(b"1234");
        crc.update(b"56789");
        assert_eq!(crc.finish(), 0xcbf4_3926);
        assert_eq!(crc.finish(), slots::crc32(b"123456789"));
    }

    #[test]
    fn the_staged_update_is_measured_verified_and_its_try_recorded_first() {
        let mut disk = disk();
        let prepared = prepare(&mut disk).unwrap();
        assert_eq!(
            prepared.layout,
            Layout {
                record: RECORD,
                slots: [A, B],
                data: None,
            }
        );
        assert_eq!(prepared.unread, [None, None]);
        let Decision::Boot {
            slot: Slot::B,
            record: Some(next),
            fallback_from: None,
        } = prepared.decision
        else {
            panic!("{:?}", prepared.decision);
        };
        // Loaded from copy 1, so the new record went to copy 0.
        assert_eq!(disk.writes, vec![RECORD.first]);
        assert_eq!(reload(&mut disk), (next, 0));
        assert_eq!(next.slot(Slot::B).state, SlotState::Pending { tries: 2 });
    }

    #[test]
    fn production_keys_are_empty_so_the_disk_goes_to_recovery() {
        let mut disk = disk();
        let mut scratch = [0u8; 512];
        let prepared = prepare_boot(&mut disk, &mut scratch).unwrap();
        assert_eq!(
            prepared.decision,
            Decision::Recovery {
                refusals: [Refusal::ImageRejected, Refusal::ImageRejected],
            }
        );
        assert!(disk.writes.is_empty());
    }

    #[test]
    fn a_changed_image_byte_falls_back_to_the_confirmed_slot() {
        let mut disk = disk();
        let last_image_byte = (B.first + 1) as usize * BS + 4999;
        disk.bytes[last_image_byte] ^= 0x80;
        let prepared = prepare(&mut disk).unwrap();
        let Decision::Boot {
            slot: Slot::A,
            record: Some(next),
            fallback_from: Some((Slot::B, Refusal::ImageRejected)),
        } = prepared.decision
        else {
            panic!("{:?}", prepared.decision);
        };
        assert_eq!(next.slot(Slot::B).state, SlotState::Bad);
        assert_eq!(reload(&mut disk), (next, 0));
        // Bytes past the image are not part of it.
        let mut disk = self::disk();
        disk.bytes[(B.first + 1) as usize * BS + 5000] ^= 0x80;
        assert!(matches!(
            prepare(&mut disk).unwrap().decision,
            Decision::Boot { slot: Slot::B, .. }
        ));
    }

    #[test]
    fn unreadable_or_malformed_slots_are_unmeasured_and_refused() {
        let cases: [(fn(&mut Disk), SlotReadError); 5] = [
            (|d| d.fail_read = Some(B.first + 3), SlotReadError::Io),
            (
                |d| d.bytes[B.first as usize * BS] = b'X',
                SlotReadError::Magic,
            ),
            (
                |d| d.bytes[B.first as usize * BS + 4] = 2,
                SlotReadError::Format,
            ),
            (
                |d| d.bytes[B.first as usize * BS + SLOT_HEADER_BYTES] = 1,
                SlotReadError::Padding,
            ),
            (
                |d| {
                    let at = B.first as usize * BS + SLOT_MANIFEST_AT + 13;
                    d.bytes[at..at + 8].copy_from_slice(&(63u64 * 512 + 1).to_le_bytes());
                },
                SlotReadError::TooLong,
            ),
        ];
        for (damage, why) in cases {
            let mut disk = disk();
            damage(&mut disk);
            let prepared = prepare(&mut disk).unwrap();
            assert_eq!(prepared.unread, [None, Some(why)]);
            assert!(matches!(
                prepared.decision,
                Decision::Boot {
                    slot: Slot::A,
                    fallback_from: Some((Slot::B, Refusal::ImageRejected)),
                    ..
                }
            ));
        }
    }

    #[test]
    fn an_image_that_fills_its_slot_exactly_is_read() {
        let mut disk = disk();
        let full = image(8, (B.blocks() as usize - 1) * BS);
        let manifest = write_slot(&mut disk.bytes, B, &full, 8);
        let installed = Record::install(reload(&mut disk).0.slot(Slot::A).manifest);
        let staged = slots::stage(&slots::clear_inactive(&installed).unwrap(), manifest).unwrap();
        put(
            &mut disk.bytes,
            RECORD.first + 1,
            0,
            &slots::encode(&staged),
        );
        let prepared = prepare(&mut disk).unwrap();
        assert_eq!(prepared.unread, [None, None]);
        assert!(matches!(
            prepared.decision,
            Decision::Boot { slot: Slot::B, .. }
        ));
    }

    #[test]
    fn a_damaged_primary_gpt_uses_the_backup() {
        for damage in [
            |d: &mut Disk| d.bytes[BS + 30] ^= 1, // header field, CRC fails
            |d: &mut Disk| d.bytes[2 * BS + 200] ^= 1, // entry array CRC fails
            |d: &mut Disk| d.fail_read = Some(1),
        ] {
            let mut disk = disk();
            damage(&mut disk);
            let prepared = prepare(&mut disk).unwrap();
            assert_eq!(prepared.layout.slots, [A, B]);
        }
    }

    #[test]
    fn a_primary_array_changed_without_its_crc_is_not_trusted() {
        // Slot B moved in the primary array only: the stale CRC sends the
        // read to the backup, which still has B where it is.
        let mut disk = disk();
        let at = 2 * BS + 384 + 32;
        disk.bytes[at..at + 8].copy_from_slice(&192u64.to_le_bytes());
        disk.bytes[at + 8..at + 16].copy_from_slice(&200u64.to_le_bytes());
        let mut scratch = [0u8; 512];
        assert_eq!(find_layout(&mut disk, &mut scratch).unwrap().slots, [A, B]);
    }

    #[test]
    fn a_header_found_at_another_block_than_it_names_is_refused() {
        let mut disk = disk();
        let backup = disk.bytes[(BLOCKS as usize - 1) * BS..BLOCKS as usize * BS].to_vec();
        put(&mut disk.bytes, 1, 0, &backup);
        let mut scratch = [0u8; 512];
        assert!(matches!(
            read_header(&mut disk, &mut scratch, 1),
            Err(GptError::Location)
        ));
        assert!(read_header(&mut disk, &mut scratch, BLOCKS - 1).is_ok());
    }

    #[test]
    fn without_any_valid_gpt_nothing_is_started_or_written() {
        let mut disk = disk();
        disk.bytes[BS] = b'X';
        disk.bytes[(BLOCKS as usize - 1) * BS + 16] ^= 1;
        assert_eq!(
            prepare(&mut disk),
            Err(VolumeError::NoGpt {
                primary: GptError::Signature,
                backup: GptError::HeaderCrc,
            })
        );
        let mut disk = self::disk();
        disk.bytes[510] = 0;
        assert!(matches!(
            prepare(&mut disk),
            Err(VolumeError::NoGpt {
                primary: GptError::ProtectiveMbr,
                ..
            })
        ));
        assert!(disk.writes.is_empty());
    }

    /// Rewrite both entry arrays and headers with `edit` applied.
    fn edit_entries(disk: &mut Disk, edit: impl Fn(&mut [u8])) {
        let mut array = disk.bytes[2 * BS..2 * BS + ENTRIES as usize * 128].to_vec();
        edit(&mut array);
        let crc = slots::crc32(&array);
        put(&mut disk.bytes, 2, 0, &array);
        put(&mut disk.bytes, 1, 0, &header(1, BLOCKS - 1, 2, crc));
        put(&mut disk.bytes, BLOCKS - 33, 0, &array);
        put(
            &mut disk.bytes,
            BLOCKS - 1,
            0,
            &header(BLOCKS - 1, 1, BLOCKS - 33, crc),
        );
    }

    #[test]
    fn partitions_must_be_unique_present_in_bounds_and_apart() {
        let cases: [(fn(&mut [u8]), VolumeError); 4] = [
            (
                |a| {
                    a[512..640].copy_from_slice(&entry(
                        SLOT_B_TYPE,
                        Extent {
                            first: 200,
                            last: 210,
                        },
                    ))
                },
                VolumeError::PartitionDuplicate,
            ),
            (|a| a[384..400].fill(0), VolumeError::PartitionMissing),
            (
                |a| {
                    a[384..512].copy_from_slice(&entry(
                        SLOT_B_TYPE,
                        Extent {
                            first: 128,
                            last: 240,
                        },
                    ))
                },
                VolumeError::PartitionBounds,
            ),
            (
                |a| {
                    a[384..512].copy_from_slice(&entry(
                        SLOT_B_TYPE,
                        Extent {
                            first: 127,
                            last: 191,
                        },
                    ))
                },
                VolumeError::PartitionOverlap,
            ),
        ];
        for (edit, why) in cases {
            let mut disk = disk();
            edit_entries(&mut disk, edit);
            assert_eq!(prepare(&mut disk), Err(why));
            assert!(disk.writes.is_empty());
        }
    }

    const DATA: Extent = Extent {
        first: 192,
        last: 222,
    };

    #[test]
    fn the_optional_data_partition_is_found_and_does_not_change_the_decision() {
        let mut plain = disk();
        let without = prepare(&mut plain).unwrap();
        let mut disk = disk();
        edit_entries(&mut disk, |a| a[512..640].copy_from_slice(&entry(DATA_TYPE, DATA)));
        let mut scratch = [0u8; 4096];
        assert_eq!(find_layout(&mut disk, &mut scratch).unwrap().data, Some(DATA));
        let with = prepare(&mut disk).unwrap();
        assert_eq!(with.layout.data, Some(DATA));
        assert_eq!(without.layout.data, None);
        assert_eq!((with.decision, with.unread), (without.decision, without.unread));
        assert_eq!(disk.writes, plain.writes);
        assert_eq!(
            DATA_TYPE[..15],
            SLOT_A_TYPE[..15],
            "the data type differs from the slot types in its last byte only"
        );
        assert_eq!(DATA_TYPE[15], 0x33);
    }

    #[test]
    fn the_data_partition_must_be_unique_in_bounds_and_apart_from_the_rest() {
        let at = |first, last| Extent { first, last };
        let cases = [
            (vec![DATA, at(200, 210)], VolumeError::PartitionDuplicate),
            (vec![at(192, 230)], VolumeError::PartitionBounds),
            (vec![at(41, 63)], VolumeError::PartitionOverlap),
            (vec![at(100, 110)], VolumeError::PartitionOverlap),
            (vec![at(191, 200)], VolumeError::PartitionOverlap),
            (vec![at(34, 222)], VolumeError::PartitionOverlap),
        ];
        for (extents, why) in cases {
            let mut disk = disk();
            edit_entries(&mut disk, |a| {
                for (index, extent) in extents.iter().enumerate() {
                    let start = 512 + index * 128;
                    a[start..start + 128].copy_from_slice(&entry(DATA_TYPE, *extent));
                }
            });
            assert_eq!(prepare(&mut disk), Err(why), "{extents:?}");
            assert!(disk.writes.is_empty());
        }
        // Right next to slot B and to the usable end is fine.
        let mut disk = disk();
        edit_entries(&mut disk, |a| a[512..640].copy_from_slice(&entry(DATA_TYPE, at(192, 222))));
        assert!(prepare(&mut disk).is_ok());
    }

    #[test]
    fn a_header_whose_entry_array_overlaps_the_partitions_is_refused() {
        let mut disk = disk();
        let array = disk.bytes[2 * BS..2 * BS + ENTRIES as usize * 128].to_vec();
        let crc = slots::crc32(&array);
        put(&mut disk.bytes, 1, 0, &header(1, BLOCKS - 1, 34, crc));
        put(
            &mut disk.bytes,
            BLOCKS - 1,
            0,
            &header(BLOCKS - 1, 1, 34, crc),
        );
        assert_eq!(
            prepare(&mut disk),
            Err(VolumeError::NoGpt {
                primary: GptError::Bounds,
                backup: GptError::Bounds,
            })
        );
    }

    #[test]
    fn a_failed_record_write_starts_nothing_and_keeps_the_old_record() {
        let mut disk = disk();
        let before = reload(&mut disk);
        disk.fail_write = true;
        assert_eq!(prepare(&mut disk), Err(VolumeError::RecordWrite));
        disk.fail_write = false;
        assert_eq!(reload(&mut disk), before);
    }

    #[test]
    fn a_damaged_record_copy_falls_back_to_the_other_and_none_means_no_boot() {
        let mut disk = disk();
        disk.bytes[(RECORD.first + 1) as usize * BS + 30] ^= 1;
        // Copy 0 holds the install record: A Good, B empty, no write.
        let prepared = prepare(&mut disk).unwrap();
        assert_eq!(
            prepared.decision,
            Decision::Boot {
                slot: Slot::A,
                record: None,
                fallback_from: None,
            }
        );
        assert!(disk.writes.is_empty());
        disk.bytes[RECORD.first as usize * BS + 30] ^= 1;
        assert_eq!(prepare(&mut disk), Err(VolumeError::NoRecord));
    }

    #[test]
    fn unsupported_block_sizes_and_short_scratch_are_refused() {
        let mut disk = disk();
        let mut small = [0u8; 256];
        assert_eq!(
            prepare_boot_with_keys(&mut disk, &mut small, &test_keys()),
            Err(VolumeError::Scratch)
        );
        disk.size = 1024;
        assert!(matches!(
            prepare(&mut disk),
            Err(VolumeError::NoGpt {
                primary: GptError::BlockSize,
                ..
            })
        ));
    }
}
