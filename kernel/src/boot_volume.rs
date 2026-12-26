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
//! and makes it durable before returning. A slot that cannot be read or laid out is simply
//! unmeasured, so the signature check refuses it and the other slot or
//! Recovery is chosen. Nothing here trusts the GPT for authenticity: its
//! CRCs detect damage, the signature decides what may start.
//!
//! `install_update` writes a new system image into the inactive slot
//! (WolfUpdate's disk step). It checks the policy and that a trusted key
//! signed the manifest before writing anything, records the inactive slot
//! as Empty and flushes the record, writes the header and the image while
//! measuring it, flushes the complete image, reads the slot back and verifies it exactly as boot would, and only then stores
//! the record that stages it. A failure or power loss at any write leaves
//! a record that never names a partly written or unverified image, so the
//! confirmed slot still starts.
//!
//! A pending attempt can be copied into a caller-owned buffer and verified
//! against its durable record. Confirmation requires that attempt's identity
//! and remeasures the slot before marking it Good and advancing the floor.
//!
//! No allocation: the caller supplies one scratch block.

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
// Only the host and isolated NVMe update installer use these.
#[cfg(any(test, feature = "nvme-update-smoke"))]
use crate::boot_image_check::{self as image_check, ImageRefusal, Measurement, SystemImageManifest};
#[cfg(any(test, feature = "nvme-update-smoke"))]
use crate::boot_slots::{Manifest, PolicyError, Slot, SlotState};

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
    /// The new record could not be durably stored: start nothing.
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
    let mut read = 0;
    for (index, copy) in copies.iter_mut().enumerate() {
        let block = &mut scratch[..size];
        // An unreadable copy counts as damaged; the other may still load.
        if dev.read(layout.record.first + index as u64, block).is_ok() {
            copy.copy_from_slice(&block[..RECORD_BYTES]);
            read += 1;
        }
    }
    // With neither copy read, the disk failed, not the record.
    if read == 0 {
        return Err(VolumeError::RecordIo);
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
    if loaded_from > 1 { return Err(VolumeError::RecordWrite); }
    let block = &mut scratch[..size];
    block.fill(0);
    block[..RECORD_BYTES].copy_from_slice(&slots::encode(record));
    let target = slots::write_target(loaded_from) as u64;
    dev.write(layout.record.first + target, block)
        .map_err(|_| VolumeError::RecordWrite)?;
    dev.flush().map_err(|_| VolumeError::RecordWrite)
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
    read_slot_into(dev, scratch, slot, None)
}

/// The measurement covers exactly the bytes copied into the destination.
fn read_slot_into(
    dev: &mut impl BlockDevice,
    scratch: &mut [u8],
    slot: Extent,
    mut destination: Option<&mut [u8]>,
) -> Result<SlotEvidence, SlotReadError> {
    let size = check_block_size(dev, scratch).map_err(|_| SlotReadError::Io)?;
    if slot.first >= slot.last || slot.last >= dev.blocks() {
        return Err(SlotReadError::TooLong);
    }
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
    if image_len > room || destination.as_ref().is_some_and(|out| image_len > out.len() as u64) {
        return Err(SlotReadError::TooLong);
    }
    let mut measure = Measure::new();
    let mut left = image_len;
    let mut lba = slot.first + 1;
    while left > 0 {
        let block = &mut scratch[..size];
        dev.read(lba, block).map_err(|_| SlotReadError::Io)?;
        let take = left.min(size as u64) as usize;
        if let Some(out) = destination.as_deref_mut() {
            let offset = (image_len - left) as usize;
            out[offset..offset + take].copy_from_slice(&block[..take]);
            measure.update(&out[offset..offset + take]);
        } else {
            measure.update(&block[..take]);
        }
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

/// Where an update's image bytes come from (a download buffer, another
/// disk, a package).
#[cfg(any(test, feature = "nvme-update-smoke"))]
pub trait ImageSource {
    /// Fill `out` with the image bytes that start at `offset`.
    fn read_at(&mut self, offset: u64, out: &mut [u8]) -> Result<(), IoError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "nvme-update-smoke"))]
pub enum UpdateError {
    Volume(VolumeError),
    /// Refused by the slot policy (rollback, unconfirmed active slot,
    /// worn-out record) before anything was written.
    Policy(PolicyError),
    /// The manifest is not signed by a trusted key; nothing was written.
    Untrusted(ImageRefusal),
    /// The image does not fit the inactive slot; nothing was written.
    TooLarge,
    /// The source could not be read; the slot stays recorded as Empty.
    Source,
    /// A slot block could not be written; the slot stays recorded as Empty.
    SlotWrite,
    /// The complete image could not be made durable; do not publish it.
    SlotFlush,
    /// What was written, or read back, is not the signed image; the slot
    /// stays recorded as Empty.
    Mismatch(ImageRefusal),
    /// The written slot could not be read back; it stays recorded as Empty.
    ReadBack(SlotReadError),
}

/// The slot that now holds the update and the record that stages it,
/// already stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "nvme-update-smoke"))]
pub struct Installed {
    pub slot: Slot,
    pub record: Record,
}

#[cfg(any(test, feature = "nvme-update-smoke"))]
const fn slot_index(slot: Slot) -> usize {
    match slot {
        Slot::A => 0,
        Slot::B => 1,
    }
}

/// The production path: only provisioned keys may sign an update, so
/// with none provisioned every update is refused before any write.
#[cfg(any(test, feature = "nvme-update-smoke"))]
pub fn install_update(
    dev: &mut impl BlockDevice,
    scratch: &mut [u8],
    signed: &SignedImage,
    source: &mut impl ImageSource,
) -> Result<Installed, UpdateError> {
    install_update_with_keys(dev, scratch, &TRUSTED_IMAGE_KEYS, signed, source)
}

#[cfg(any(test, feature = "nvme-update-smoke"))]
pub(crate) fn install_update_with_keys(
    dev: &mut impl BlockDevice,
    scratch: &mut [u8],
    keys: &[ImageKey],
    signed: &SignedImage,
    source: &mut impl ImageSource,
) -> Result<Installed, UpdateError> {
    let size = check_block_size(dev, scratch).map_err(UpdateError::Volume)?;
    let layout = find_layout(dev, scratch).map_err(UpdateError::Volume)?;
    let (record, loaded_from) =
        load_record(dev, scratch, &layout).map_err(UpdateError::Volume)?;
    let manifest = SystemImageManifest::parse(&signed.manifest)
        .map_err(|error| UpdateError::Untrusted(ImageRefusal::Manifest(error)))?;
    let claimed = Manifest {
        version: manifest.version,
        digest: manifest.image_sha256,
    };
    // Both records are decided before the first write.
    let cleared = slots::clear_inactive(&record).map_err(UpdateError::Policy)?;
    let staged = slots::stage(&cleared, claimed).map_err(UpdateError::Policy)?;
    // The signature covers the manifest; the image is checked against it
    // as it is written and again when it is read back.
    let promised = SlotEvidence {
        signed: *signed,
        measured: Measurement {
            len: manifest.image_len,
            sha256: manifest.image_sha256,
        },
    };
    image_check::verify(keys, &claimed, Some(&promised)).map_err(UpdateError::Untrusted)?;
    let target = record.active.other();
    let extent = layout.slots[slot_index(target)];
    let room = (extent.blocks() - 1).saturating_mul(size as u64);
    if manifest.image_len > room {
        return Err(UpdateError::TooLarge);
    }

    // 1. No record names the inactive slot while it is overwritten.
    store_record(dev, scratch, &layout, &cleared, loaded_from).map_err(UpdateError::Volume)?;
    let newest = slots::write_target(loaded_from);

    // 2. Header, then the image, measured as it goes.
    let block = &mut scratch[..size];
    block.fill(0);
    block[0..4].copy_from_slice(&SLOT_MAGIC);
    block[4] = SLOT_FORMAT;
    block[SLOT_MANIFEST_AT..SLOT_SIGNATURE_AT].copy_from_slice(&signed.manifest);
    block[SLOT_SIGNATURE_AT..SLOT_HEADER_BYTES].copy_from_slice(&signed.signature);
    dev.write(extent.first, block).map_err(|_| UpdateError::SlotWrite)?;
    let mut measure = Measure::new();
    let mut offset = 0u64;
    let mut lba = extent.first + 1;
    while offset < manifest.image_len {
        let take = (manifest.image_len - offset).min(size as u64) as usize;
        let block = &mut scratch[..size];
        block.fill(0);
        source
            .read_at(offset, &mut block[..take])
            .map_err(|_| UpdateError::Source)?;
        measure.update(&block[..take]);
        dev.write(lba, block).map_err(|_| UpdateError::SlotWrite)?;
        offset += take as u64;
        lba += 1;
    }
    // The loop wrote exactly `image_len` bytes; stop early if the source
    // did not hold the signed image. The read back below checks the disk.
    if measure.finish().sha256 != manifest.image_sha256 {
        return Err(UpdateError::Mismatch(ImageRefusal::DigestMismatch));
    }

    // 3. Make all image bytes durable before the staging record can
    // reach the disk, including on controllers with a volatile cache.
    dev.flush().map_err(|_| UpdateError::SlotFlush)?;
    // Read the slot back and verify it exactly as boot will.
    let evidence = read_slot(dev, scratch, extent).map_err(UpdateError::ReadBack)?;
    image_check::verify(keys, &claimed, Some(&evidence)).map_err(UpdateError::Mismatch)?;

    // 4. Only now may a record name it.
    store_record(dev, scratch, &layout, &staged, newest).map_err(UpdateError::Volume)?;
    Ok(Installed {
        slot: target,
        record: staged,
    })
}

/// Trusted boot handoff identity, not an authorization token exposed to
/// applications. Only the isolated fixture recreates it across QEMU boots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "nvme-update-smoke"))]
pub struct BootAttempt {
    layout: Layout,
    record: Record,
}

#[cfg(any(test, feature = "nvme-update-smoke"))]
impl BootAttempt {
    #[cfg(feature = "nvme-update-smoke")]
    pub(crate) fn simulated_fixture(layout: Layout, expected_record: Record) -> Self {
        Self { layout, record: expected_record }
    }

    fn validate(&self, layout: Layout, record: Record) -> Result<(), ConfirmError> {
        if self.layout != layout || self.record != record {
            return Err(ConfirmError::StaleAttempt);
        }
        let slot = record.slot(record.active);
        // Staging alone is not a boot. At least one try must be spent,
        // including the last attempt (zero tries left).
        if !matches!(slot.state, SlotState::Pending { tries } if tries < slots::DEFAULT_TRIES)
            || slot.manifest.version < record.floor
        {
            return Err(ConfirmError::Policy(PolicyError::NotPendingActive));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "nvme-update-smoke"))]
pub enum ConfirmError {
    Volume(VolumeError),
    Policy(PolicyError),
    StaleAttempt,
    Read(SlotReadError),
    Untrusted(ImageRefusal),
}

/// Copy a pending attempt into caller-owned, non-executable storage.
/// No receipt or partial image can escape on failure. This is a data
/// handoff proof, not an executable image loader or health attestation.
#[cfg(any(test, feature = "nvme-update-smoke"))]
pub(crate) fn copy_attempt_with_keys(
    dev: &mut impl BlockDevice,
    scratch: &mut [u8],
    keys: &[ImageKey],
    prepared: &Prepared,
    out: &mut [u8],
) -> Result<(BootAttempt, usize), ConfirmError> {
    out.fill(0);
    let result = (|| {
        let Decision::Boot { slot, record: Some(record), .. } = prepared.decision else {
            return Err(ConfirmError::Policy(PolicyError::NotPendingActive));
        };
        if slot != record.active {
            return Err(ConfirmError::Policy(PolicyError::NotPendingActive));
        }
        let attempt = BootAttempt { layout: prepared.layout, record };
        let layout = find_layout(dev, scratch).map_err(ConfirmError::Volume)?;
        let (current, _) = load_record(dev, scratch, &layout).map_err(ConfirmError::Volume)?;
        attempt.validate(layout, current)?;
        let evidence = read_slot_into(dev, scratch, layout.slots[slot_index(slot)], Some(out))
            .map_err(ConfirmError::Read)?;
        let manifest = image_check::verify(keys, &record.slot(slot).manifest, Some(&evidence))
            .map_err(ConfirmError::Untrusted)?;
        // Do not issue a receipt if the durable metadata changed during IO.
        let layout_after = find_layout(dev, scratch).map_err(ConfirmError::Volume)?;
        let (current_after, _) = load_record(dev, scratch, &layout_after).map_err(ConfirmError::Volume)?;
        attempt.validate(layout_after, current_after)?;
        Ok((attempt, manifest.image_len as usize))
    })();
    if result.is_err() { out.fill(0); }
    result
}

/// Production trust path: no provisioned key means no confirmation.
#[cfg(any(test, feature = "nvme-update-smoke"))]
pub fn confirm_started(
    dev: &mut impl BlockDevice,
    scratch: &mut [u8],
    attempt: &BootAttempt,
) -> Result<Record, ConfirmError> {
    confirm_started_with_keys(dev, scratch, &TRUSTED_IMAGE_KEYS, attempt)
}

/// Health must come from the trusted running system, not merely a disk
/// slot number. Reject stale receipts and reverify the image before the
/// floor rises. The caller must hold exclusive boot-volume ownership.
#[cfg(any(test, feature = "nvme-update-smoke"))]
pub(crate) fn confirm_started_with_keys(
    dev: &mut impl BlockDevice,
    scratch: &mut [u8],
    keys: &[ImageKey],
    attempt: &BootAttempt,
) -> Result<Record, ConfirmError> {
    let layout = find_layout(dev, scratch).map_err(ConfirmError::Volume)?;
    let (record, _) = load_record(dev, scratch, &layout).map_err(ConfirmError::Volume)?;
    attempt.validate(layout, record)?;
    let slot = record.active;
    let next = slots::confirm(&record, slot).map_err(ConfirmError::Policy)?;
    let evidence = read_slot(dev, scratch, layout.slots[slot_index(slot)]).map_err(ConfirmError::Read)?;
    image_check::verify(keys, &record.slot(slot).manifest, Some(&evidence))
        .map_err(ConfirmError::Untrusted)?;
    let layout_after = find_layout(dev, scratch).map_err(ConfirmError::Volume)?;
    let (current, loaded_from) = load_record(dev, scratch, &layout_after).map_err(ConfirmError::Volume)?;
    attempt.validate(layout_after, current)?;
    store_record(dev, scratch, &layout, &next, loaded_from).map_err(ConfirmError::Volume)?;
    Ok(next)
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
        /// Writes that may still succeed before the "power" goes.
        writes_left: Option<usize>,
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
            if let Some(left) = self.writes_left.as_mut() {
                if *left == 0 {
                    return Err(IoError);
                }
                *left -= 1;
            }
            self.writes.push(lba);
            let at = lba as usize * self.size;
            self.bytes[at..at + self.size].copy_from_slice(block);
            Ok(())
        }
        // This test disk has no volatile cache.
        fn flush(&mut self) -> Result<(), IoError> { Ok(()) }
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
            writes_left: None,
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
    fn conflicting_records_at_the_same_generation_enter_recovery_without_writes() {
        let mut disk = disk();
        let (mut record, _) = reload(&mut disk);
        let original = slots::encode(&record);
        record.floor += 1;
        let conflict = slots::encode(&record);
        for (first, second) in [(&original, &conflict), (&conflict, &original)] {
            put(&mut disk.bytes, RECORD.first, 0, first);
            put(&mut disk.bytes, RECORD.first + 1, 0, second);
            assert_eq!(prepare(&mut disk), Err(VolumeError::NoRecord));
            assert!(disk.writes.is_empty());
        }
    }

    #[test]
    fn a_record_that_cannot_be_read_at_all_is_an_io_failure() {
        // Reads of both record copies fail; everything else reads.
        struct Unreadable(Disk);
        impl BlockDevice for Unreadable {
            fn block_size(&self) -> usize {
                self.0.block_size()
            }
            fn blocks(&self) -> u64 {
                self.0.blocks()
            }
            fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> {
                if lba == RECORD.first || lba == RECORD.first + 1 {
                    return Err(IoError);
                }
                self.0.read(lba, block)
            }
            fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
                self.0.write(lba, block)
            }
            fn flush(&mut self) -> Result<(), IoError> { self.0.flush() }
        }
        let mut unreadable = Unreadable(disk());
        let mut scratch = [0u8; 4096];
        assert_eq!(
            prepare_boot_with_keys(&mut unreadable, &mut scratch, &test_keys()),
            Err(VolumeError::RecordIo)
        );
        // One readable copy is still enough to boot.
        let mut disk = disk();
        disk.fail_read = Some(RECORD.first + 1);
        assert!(prepare(&mut disk).is_ok());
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

    // ---- install_update ----

    /// `disk()` with only the install record: A confirmed at v7 (floor 7),
    /// B recorded Empty although its old v8 bytes are still there.
    fn installed_disk() -> Disk {
        let mut disk = disk();
        let at = (RECORD.first + 1) as usize * BS;
        disk.bytes[at..at + BS].fill(0);
        disk
    }

    struct Bytes {
        data: Vec<u8>,
        fail_at: Option<u64>,
    }

    impl ImageSource for Bytes {
        fn read_at(&mut self, offset: u64, out: &mut [u8]) -> Result<(), IoError> {
            if self.fail_at.is_some_and(|at| at >= offset && at < offset + out.len() as u64) {
                return Err(IoError);
            }
            let start = offset as usize;
            let end = start.checked_add(out.len()).ok_or(IoError)?;
            out.copy_from_slice(self.data.get(start..end).ok_or(IoError)?);
            Ok(())
        }
    }

    fn signed(data: &[u8], version: u64, seed: u8, key_id: u32) -> SignedImage {
        let mut measure = Measure::new();
        measure.update(data);
        let measured = measure.finish();
        let manifest = SystemImageManifest {
            version,
            image_len: measured.len,
            image_sha256: measured.sha256,
            key_id,
        };
        SignedImage {
            manifest: manifest.canonical_bytes(),
            signature: signer(seed).sign(&manifest.signed_message()).to_bytes(),
        }
    }

    fn update(
        disk: &mut Disk,
        signed: &SignedImage,
        source: &mut Bytes,
    ) -> Result<Installed, UpdateError> {
        let mut scratch = [0u8; 4096];
        install_update_with_keys(disk, &mut scratch, &test_keys(), signed, source)
    }

    fn source(data: &[u8]) -> Bytes {
        Bytes {
            data: data.to_vec(),
            fail_at: None,
        }
    }

    fn boots(disk: &mut Disk) -> Slot {
        disk.writes_left = None;
        match prepare(disk).unwrap().decision {
            Decision::Boot { slot, .. } => slot,
            other => panic!("{other:?}"),
        }
    }

    fn start_pending(disk: &mut Disk) -> BootAttempt {
        disk.writes_left = None;
        let prepared = prepare(disk).unwrap();
        let mut scratch = [0; 4096];
        let mut out = vec![0; 63 * BS];
        let (attempt, _) = copy_attempt_with_keys(disk, &mut scratch, &test_keys(), &prepared, &mut out).unwrap();
        attempt
    }

    fn confirm(disk: &mut Disk, attempt: &BootAttempt) -> Result<Record, ConfirmError> {
        confirm_started_with_keys(disk, &mut [0; 4096], &test_keys(), attempt)
    }

    #[test]
    fn an_update_is_written_verified_and_then_staged_to_start_next() {
        let mut disk = installed_disk();
        let new = image(9, 4321);
        let installed = update(&mut disk, &signed(&new, 9, 41, 1), &mut source(&new)).unwrap();
        assert_eq!(installed.slot, Slot::B);
        assert_eq!(installed.record.active, Slot::B);
        assert_eq!(installed.record.floor, 7);
        assert_eq!(
            installed.record.slot(Slot::B).state,
            SlotState::Pending { tries: 3 }
        );
        assert_eq!(installed.record.slot(Slot::B).manifest.version, 9);
        // Cleared record, header, 9 image blocks, staged record: the two
        // record writes alternate copies, the slot writes are in order.
        let mut want = vec![RECORD.first + 1, B.first];
        want.extend(B.first + 1..=B.first + 9);
        want.push(RECORD.first);
        assert_eq!(disk.writes, want);
        assert_eq!(reload(&mut disk), (installed.record, 0));
        // Boot now starts the update, as its first try.
        disk.writes.clear();
        let prepared = prepare(&mut disk).unwrap();
        assert!(matches!(
            prepared.decision,
            Decision::Boot {
                slot: Slot::B,
                record: Some(_),
                fallback_from: None
            }
        ));
    }

    #[test]
    fn power_loss_at_any_write_leaves_the_confirmed_slot_starting() {
        let new = image(9, 4321);
        let total = {
            let mut disk = installed_disk();
            update(&mut disk, &signed(&new, 9, 41, 1), &mut source(&new)).unwrap();
            disk.writes.len()
        };
        assert_eq!(total, 12);
        for allowed in 0..total {
            let mut disk = installed_disk();
            disk.writes_left = Some(allowed);
            let result = update(&mut disk, &signed(&new, 9, 41, 1), &mut source(&new));
            assert!(result.is_err(), "write {allowed}");
            assert_eq!(boots(&mut disk), Slot::A, "power lost after {allowed} writes");
            let (record, _) = reload(&mut disk);
            assert_eq!(record.slot(Slot::A).state, SlotState::Good);
            assert_ne!(record.active, Slot::B, "write {allowed}");
        }
    }

    #[test]
    fn production_keys_refuse_every_update_before_any_write() {
        let mut disk = installed_disk();
        let before = disk.bytes.clone();
        let new = image(9, 4321);
        let mut scratch = [0u8; 4096];
        assert_eq!(
            install_update(&mut disk, &mut scratch, &signed(&new, 9, 41, 1), &mut source(&new)),
            Err(UpdateError::Untrusted(ImageRefusal::UnknownKey))
        );
        assert!(disk.writes.is_empty());
        assert_eq!(disk.bytes, before);
    }

    #[test]
    fn policy_and_signature_refusals_write_nothing() {
        let new = image(9, 4321);
        let cases: [(Disk, SignedImage, UpdateError); 5] = [
            // Below the anti-rollback floor (7).
            (
                installed_disk(),
                signed(&image(6, 4321), 6, 41, 1),
                UpdateError::Policy(PolicyError::Rollback),
            ),
            // The active slot (B, staged) is not confirmed yet.
            (
                disk(),
                signed(&new, 9, 41, 1),
                UpdateError::Policy(PolicyError::ActiveUnconfirmed),
            ),
            // Signed by a key that is not trusted under this key id.
            (
                installed_disk(),
                signed(&new, 9, 42, 1),
                UpdateError::Untrusted(ImageRefusal::BadSignature),
            ),
            (
                installed_disk(),
                signed(&new, 9, 41, 2),
                UpdateError::Untrusted(ImageRefusal::UnknownKey),
            ),
            // B holds 63 image blocks.
            (
                installed_disk(),
                signed(&image(9, 63 * BS + 1), 9, 41, 1),
                UpdateError::TooLarge,
            ),
        ];
        for (index, (mut disk, signed, want)) in cases.into_iter().enumerate() {
            let before = disk.bytes.clone();
            assert_eq!(update(&mut disk, &signed, &mut source(&new)), Err(want), "{index}");
            assert!(disk.writes.is_empty(), "{index}");
            assert_eq!(disk.bytes, before, "{index}");
        }
        let mut disk = installed_disk();
        let mut bad = signed(&new, 9, 41, 1);
        bad.manifest[0] ^= 1;
        assert!(matches!(
            update(&mut disk, &bad, &mut source(&new)),
            Err(UpdateError::Untrusted(ImageRefusal::Manifest(_)))
        ));
        assert!(disk.writes.is_empty());
    }

    #[test]
    fn bytes_that_are_not_the_signed_image_are_never_staged() {
        let new = image(9, 4321);
        let signed = signed(&new, 9, 41, 1);
        let mut other = new.clone();
        other[4000] ^= 0x80;
        let mut disk = installed_disk();
        assert_eq!(
            update(&mut disk, &signed, &mut source(&other)),
            Err(UpdateError::Mismatch(ImageRefusal::DigestMismatch))
        );
        assert_eq!(boots(&mut disk), Slot::A);
        assert_eq!(reload(&mut disk).0.slot(Slot::B).state, SlotState::Empty);

        let mut disk = installed_disk();
        let mut failing = source(&new);
        failing.fail_at = Some(2000);
        assert_eq!(update(&mut disk, &signed, &mut failing), Err(UpdateError::Source));
        assert_eq!(boots(&mut disk), Slot::A);
        assert_eq!(reload(&mut disk).0.slot(Slot::B).state, SlotState::Empty);
    }

    #[test]
    fn a_read_back_that_differs_from_what_was_written_is_not_staged() {
        let new = image(9, 4321);
        let mut disk = installed_disk();
        // A disk that silently drops the 5th image block keeps the old v8
        // bytes there: the write "succeeds", the read back does not match.
        struct Dropping(Disk, u64);
        impl BlockDevice for Dropping {
            fn block_size(&self) -> usize {
                self.0.block_size()
            }
            fn blocks(&self) -> u64 {
                self.0.blocks()
            }
            fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> {
                self.0.read(lba, block)
            }
            fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
                if lba == self.1 {
                    return Ok(());
                }
                self.0.write(lba, block)
            }
            fn flush(&mut self) -> Result<(), IoError> { self.0.flush() }
        }
        let mut dropping = Dropping(installed_disk(), B.first + 5);
        let mut scratch = [0u8; 4096];
        assert_eq!(
            install_update_with_keys(
                &mut dropping,
                &mut scratch,
                &test_keys(),
                &signed(&new, 9, 41, 1),
                &mut source(&new)
            ),
            Err(UpdateError::Mismatch(ImageRefusal::DigestMismatch))
        );
        disk.bytes = dropping.0.bytes;
        assert_eq!(boots(&mut disk), Slot::A);
        assert_eq!(reload(&mut disk).0.slot(Slot::B).state, SlotState::Empty);
    }

    #[test]
    fn the_three_update_durability_barriers_fail_closed_on_power_loss() {
        // A controller whose writes are only in a volatile cache until
        // the corresponding flush succeeds. A failed barrier loses all
        // outstanding writes on power loss, even if the reads saw them.
        struct Cached {
            volatile: Disk,
            durable: Vec<u8>,
            flushes: usize,
            fail_at: usize,
        }
        impl BlockDevice for Cached {
            fn block_size(&self) -> usize { self.volatile.block_size() }
            fn blocks(&self) -> u64 { self.volatile.blocks() }
            fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> {
                self.volatile.read(lba, block)
            }
            fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
                self.volatile.write(lba, block)
            }
            fn flush(&mut self) -> Result<(), IoError> {
                self.flushes += 1;
                if self.flushes == self.fail_at { return Err(IoError); }
                self.durable.copy_from_slice(&self.volatile.bytes);
                Ok(())
            }
        }
        let new = image(9, 1000);
        let signed = signed(&new, 9, 41, 1);
        for fail_at in 1..=4 {
            let disk = installed_disk();
            let prior = disk.bytes.clone();
            let mut dev = Cached { durable: prior.clone(), volatile: disk, flushes: 0, fail_at };
            let mut scratch = [0;4096];
            let result = install_update_with_keys(&mut dev, &mut scratch, &test_keys(), &signed, &mut source(&new));
            match fail_at {
                1 => {
                    assert_eq!(result, Err(UpdateError::Volume(VolumeError::RecordWrite)));
                    assert_eq!(dev.volatile.writes.len(), 1);
                    assert_eq!(dev.durable, prior);
                }
                2 => {
                    assert_eq!(result, Err(UpdateError::SlotFlush));
                    assert_eq!(dev.volatile.writes.len(), 4); // clear, header, two data blocks
                }
                3 => {
                    assert_eq!(result, Err(UpdateError::Volume(VolumeError::RecordWrite)));
                    assert_eq!(dev.volatile.writes.len(), 5);
                }
                _ => assert!(result.is_ok()),
            }
            assert_eq!(dev.flushes, fail_at.min(3));
            // Pull power and discard the cache. No failure can cause the
            // staged slot to become visible before its contents are durable.
            dev.volatile.bytes = dev.durable;
            if fail_at <= 3 {
                if fail_at != 1 {
                    assert_eq!(reload(&mut dev.volatile).0.slot(Slot::B).state, SlotState::Empty);
                }
                assert_eq!(boots(&mut dev.volatile), Slot::A);
            } else {
                assert_eq!(boots(&mut dev.volatile), Slot::B);
            }
        }
    }

    #[test]
    fn an_image_that_fills_the_slot_exactly_installs() {
        let new = image(9, 63 * BS);
        let mut disk = installed_disk();
        let installed = update(&mut disk, &signed(&new, 9, 41, 1), &mut source(&new)).unwrap();
        assert_eq!(installed.slot, Slot::B);
        assert_eq!(boots(&mut disk), Slot::B);
    }

    #[test]
    fn after_the_update_is_confirmed_the_next_one_goes_to_the_old_slot() {
        let mut disk = installed_disk();
        let v9 = image(9, 1000);
        update(&mut disk, &signed(&v9, 9, 41, 1), &mut source(&v9)).unwrap();
        let attempt = start_pending(&mut disk);
        let confirmed = confirm(&mut disk, &attempt).unwrap();
        assert_eq!(confirmed.slot(Slot::B).state, SlotState::Good);
        assert_eq!(reload(&mut disk).0, confirmed);
        assert_eq!(reload(&mut disk).0.floor, 9);
        // v8 is now below the floor; v10 goes to A.
        let v8 = image(8, 1000);
        assert_eq!(
            update(&mut disk, &signed(&v8, 8, 41, 1), &mut source(&v8)),
            Err(UpdateError::Policy(PolicyError::Rollback))
        );
        let v10 = image(10, 2000);
        let installed = update(&mut disk, &signed(&v10, 10, 41, 1), &mut source(&v10)).unwrap();
        assert_eq!(installed.slot, Slot::A);
        assert_eq!(boots(&mut disk), Slot::A);
    }

    #[test]
    fn a_slot_being_overwritten_is_never_named_by_the_stored_record() {
        // After v9 in B is confirmed, A still records a Good v7. Installing
        // v10 overwrites A: from the first slot write on, A must be Empty.
        let base = {
            let mut disk = installed_disk();
            let v9 = image(9, 1000);
            update(&mut disk, &signed(&v9, 9, 41, 1), &mut source(&v9)).unwrap();
            let attempt = start_pending(&mut disk);
            confirm(&mut disk, &attempt).unwrap();
            disk.writes.clear();
            disk
        };
        let v10 = image(10, 2000);
        let total = 1 + 1 + 4 + 1;
        for allowed in 0..total {
            let mut disk = Disk {
                bytes: base.bytes.clone(),
                size: BS,
                fail_read: None,
                fail_write: false,
                writes: Vec::new(),
                writes_left: Some(allowed),
            };
            assert!(update(&mut disk, &signed(&v10, 10, 41, 1), &mut source(&v10)).is_err());
            let (record, _) = reload(&mut disk);
            let a = record.slot(Slot::A);
            if allowed == 0 {
                assert_eq!((a.state, a.manifest.version), (SlotState::Good, 7));
            } else {
                assert_eq!(a.state, SlotState::Empty, "after {allowed} writes");
            }
            assert_eq!(boots(&mut disk), Slot::B, "after {allowed} writes");
        }
    }

    #[test]
    fn confirming_needs_the_active_pending_slot_and_a_lost_write_only_costs_a_try() {
        let mut disk = installed_disk();
        let v9 = image(9, 1000);
        update(&mut disk, &signed(&v9, 9, 41, 1), &mut source(&v9)).unwrap();
        let mut scratch = [0u8; 4096];
        let layout = find_layout(&mut disk, &mut scratch).unwrap();
        let staged = reload(&mut disk).0;
        disk.writes.clear();
        // Staged, but no attempt has spent a try. Even a reconstructed
        // identity must fail, as must a wrong active slot.
        let unstarted = BootAttempt { layout, record: staged };
        assert_eq!(confirm(&mut disk, &unstarted),
            Err(ConfirmError::Policy(PolicyError::NotPendingActive)));
        let mut wrong = unstarted;
        wrong.record.active = Slot::A;
        assert_eq!(confirm(&mut disk, &wrong), Err(ConfirmError::StaleAttempt));
        assert!(disk.writes.is_empty());

        let attempt = start_pending(&mut disk);
        let started = reload(&mut disk).0;
        assert_eq!(started.slot(Slot::B).state, SlotState::Pending { tries: 2 });
        assert_eq!(confirm_started(&mut disk, &mut scratch, &attempt),
            Err(ConfirmError::Untrusted(ImageRefusal::UnknownKey)));
        disk.writes_left = Some(0);
        assert_eq!(confirm(&mut disk, &attempt),
            Err(ConfirmError::Volume(VolumeError::RecordWrite)));
        assert_eq!(reload(&mut disk).0, started);
        let retry = start_pending(&mut disk);
        assert_eq!(reload(&mut disk).0.slot(Slot::B).state, SlotState::Pending { tries: 1 });
        disk.writes.clear();
        assert_eq!(confirm(&mut disk, &attempt), Err(ConfirmError::StaleAttempt));
        assert!(disk.writes.is_empty());
        let confirmed = confirm(&mut disk, &retry).unwrap();
        assert_eq!(confirmed.slot(Slot::B).state, SlotState::Good);
        assert_eq!(confirmed.floor, 9);
        assert_eq!(reload(&mut disk).0, confirmed);
        disk.writes.clear();
        assert_eq!(confirm(&mut disk, &retry), Err(ConfirmError::StaleAttempt));
        assert_eq!(boots(&mut disk), Slot::B);
        assert!(disk.writes.is_empty());
    }

    #[test]
    fn copied_image_is_exact_and_every_refusal_clears_the_buffer() {
        let mut disk = installed_disk();
        let new = image(9, 1003);
        update(&mut disk, &signed(&new, 9, 41, 1), &mut source(&new)).unwrap();
        let prepared = prepare(&mut disk).unwrap();
        let mut scratch = [0; 4096];
        let mut out = [0x55; 1024];
        let (attempt, n) = copy_attempt_with_keys(&mut disk, &mut scratch, &test_keys(), &prepared, &mut out).unwrap();
        assert_eq!(n, new.len());
        assert_eq!(&out[..n], &new);
        assert!(out[n..].iter().all(|b| *b == 0));
        let mut short = [0x55; 1002];
        assert_eq!(copy_attempt_with_keys(&mut disk, &mut scratch, &test_keys(), &prepared, &mut short),
            Err(ConfirmError::Read(SlotReadError::TooLong)));
        assert!(short.iter().all(|b| *b == 0));

        disk.writes.clear();
        disk.fail_read = Some(B.first + 2);
        assert_eq!(copy_attempt_with_keys(&mut disk, &mut scratch, &test_keys(), &prepared, &mut out),
            Err(ConfirmError::Read(SlotReadError::Io)));
        assert!(out.iter().all(|b| *b == 0));
        disk.fail_read = None;
        disk.bytes[(B.first as usize + 1) * BS + 10] ^= 1;
        assert_eq!(copy_attempt_with_keys(&mut disk, &mut scratch, &test_keys(), &prepared, &mut out),
            Err(ConfirmError::Untrusted(ImageRefusal::DigestMismatch)));
        assert!(out.iter().all(|b| *b == 0));
        assert_eq!(confirm(&mut disk, &attempt), Err(ConfirmError::Untrusted(ImageRefusal::DigestMismatch)));
        assert!(disk.writes.is_empty());
        assert_eq!(reload(&mut disk).0.floor, 7);
    }
}
