//! WolfFS v0: a small crash-consistent file store on a block device (P2).
//!
//! Every change is one transaction that never writes over committed data:
//! the new file contents and a new directory go to free blocks first and
//! are flushed, and the change takes effect only when a new superblock is
//! written into the slot that does not hold the committed one, and flushed.
//! The flushes matter on a disk with a volatile write cache, which may
//! otherwise store the superblock before the directory it names. Power lost at any write leaves
//! the volume mounting as exactly the state before the change or, once the
//! superblock write is complete, exactly the state after it.
//!
//! Layout, little-endian, in blocks of the device's size (512..=4096):
//! - blocks 0 and 1: superblock slots. Magic, generation, geometry, the
//!   directory's first block, how many blocks it spans beyond the first,
//!   its CRC-32, and the superblock's own CRC-32. Mount takes the newest
//!   slot whose own CRC holds.
//! - the directory: one contiguous run of blocks holding 64-byte entries
//!   (name, size, first block, block count, CRC-32 of the contents), at
//!   most `MAX_FILES` of them whatever the block size. A file's entry
//!   names its first run of blocks; extent records name the rest
//!   (ADR-0210). A commit writes as many directory blocks as reach
//!   its last used entry (ADR-0205), so a directory that fits one block is
//!   byte for byte the v0 single-block layout. A kernel that predates
//!   longer directories reads the field as reserved zero and skips such a
//!   slot, so the commit that first grows the directory past one block is
//!   written into both slots: that kernel then finds no slot it can read
//!   and refuses the volume, instead of mounting the previous state.
//! - everything else is data. Free space is whatever the committed
//!   directory does not use, so there is no allocation map to keep in step.
//!
//! What is checked, not assumed: the newest superblock's directory must match
//! its CRC and describe extents that stay inside the volume and do not
//! overlap; a file's contents must match their CRC when read. A mismatch is
//! reported as corruption, never repaired or skipped silently.
//!
//! Because a change writes only blocks that the previous commit does not
//! use, that previous commit also stays whole on disk until the next change
//! commits. Mount reports the generation it found.
//!
//! A rename, replacing any file already under the new name, is one more
//! directory-only transaction (ADR-0206).
//!
//! `Volume::verify` reads every committed file against its CRC, a block
//! at a time, and reports each one that fails without stopping (ADR-0207).
//!
//! Directories nest by parent id (ADR-0209). A file goes in one run of
//! blocks where one is free; otherwise in up to `MAX_RUNS` runs, the rest
//! listed in extent records in the directory itself, so the committed
//! directory is still the whole truth about which blocks are used
//! (ADR-0210).
//!
//! In memory the directory is kept as its bytes on disk, 64 to an entry,
//! and each entry is decoded when it is read (ADR-0219).
//!
//! The directory holds up to `MAX_FILES` (128) entries. Kernels from
//! ADR-0205 to ADR-0219 read at most 64, so the commit that first grows
//! the directory past 64 is sealed the same way: the committed state is
//! written again one generation on with `WIDE` into the other slot, and
//! those kernels refuse the volume instead of mounting an older state
//! (ADR-0220).
//!
//! That is `Volume`'s limit; the desktop mounts the same volume as a
//! `VolumeOf<1024>` (ADR-0440). Kernels from ADR-0220 on read at most 128
//! entries, so the first commit past them seals the volume with `LONG`.
//!
//! A directory past 1024 entries is written in pages, only those that changed
//! (ADR-0535, `pages`); older kernels refuse such a volume.
//!
//! A change edits the directory in memory and keeps the slots it changed,
//! to put them back if the change fails (ADR-0440): no working copy.
//!
//! An entry may carry when it was last written (ADR-0516), in the half of its
//! block count that no file reaches. Older kernels would call such a volume
//! damaged, so while one entry has a date the volume is sealed with `DATED`,
//! and dates are only written where the caller sets one (`date_changes`).
//!
//! `parts` reads and writes files a part at a time (ADR-0532).
//!
//! An entry may be sealed, its name and its contents, for the person whose
//! number it carries (ADR-0534): `seal` has the rest. While there is one the
//! volume says `SEALED`, which kernels that don't know it refuse.
//!
//! A file lies in up to 64 runs since ADR-0557. While there may be one in more
//! than the 16 older kernels read, the volume says `SPLIT`.
//!
//! A name has up to 255 bytes since ADR-0564: what is behind its first 32 lies in
//! name records, which `names` reads and writes, and a path up to 32 names. While
//! there may be one that older kernels don't read, the volume says `SPELLED`.
//!
//! Not yet: concurrent access. No allocation, no unsafe.

#[cfg(any(test, wolfos_desktop))]
#[path = "wolffs_parts.rs"]
mod parts;
#[cfg(any(test, wolfos_desktop))]
#[path = "wolffs_seal.rs"]
pub mod seal;
#[cfg(any(test, wolfos_desktop))]
pub use seal::Seal;
#[path = "wolffs_names.rs"]
mod names;
#[cfg(any(test, wolffs_writer))]
use names::MORE_RECORDS;
#[path = "wolffs_pages.rs"]
mod pages;
use pages::{Index, MAX_PAGES, Page};
pub use pages::MOST_FILES;


pub const MAGIC: [u8; 8] = *b"WOLFFS01";
pub const ENTRY_BYTES: usize = 64;
/// Dates count seconds from the start of 2000, which is itself "unknown".
#[cfg(any(test, wolfos_desktop))]
const DATES_FROM: u64 = 946_684_800;
/// The longest name, and the part of it that is in the entry itself.
pub const NAME_BYTES: usize = wolfos_model::vfs_path::WOLF_NAME_BYTES;
const HEAD: usize = 32;
/// Entries in the directory, at every block size: two 4096-byte blocks,
/// or sixteen 512-byte blocks (ADR-0220).
#[cfg(any(test, feature = "nvme-wolffs-smoke", feature = "ahci-wolffs-smoke"))]
pub const MAX_FILES: usize = 8192 / ENTRY_BYTES;
/// The entries a kernel from ADR-0205 to ADR-0219 reads: one 4096-byte
/// block, or eight 512-byte blocks.
#[cfg(any(test, wolffs_writer))]
const NARROW_FILES: usize = 4096 / ENTRY_BYTES;
/// The entries a kernel from ADR-0220 to ADR-0439 reads.
#[cfg(any(test, wolffs_writer))]
const MIDDLE_FILES: usize = 128;
const SLOTS: u64 = 2;
/// The bits of an entry's size; the others are its `more`.
const SIZE_BITS: u32 = 48;
const SUPER_BYTES: usize = 48;

pub trait Disk {
    /// Bytes per block: a power of two from 512 to 4096.
    fn block_size(&self) -> usize;
    fn blocks(&self) -> u64;
    /// Read exactly one block.
    fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError>;
    /// Write exactly one block. It may sit in a volatile cache, and reach
    /// the medium in any order with other unflushed writes, until `flush`.
    #[cfg(any(test, wolffs_writer))]
    fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError>;
    /// Return only once every completed write is on the medium, or is sure to
    /// reach it before any later one unless the power goes (ADR-0471).
    #[cfg(any(test, wolffs_writer))]
    fn flush(&mut self) -> Result<(), IoError>;
    /// Return only once all that was flushed is on the medium.
    #[cfg(any(test, wolfos_desktop))]
    fn settle(&mut self) -> Result<(), IoError> {
        Ok(())
    }
    /// How far what was flushed has come (ADR-0482). Nothing ever waits
    /// where a flush returns only once it is done.
    #[cfg(any(test, wolfos_desktop))]
    fn progress(&self) -> Progress {
        Progress::default()
    }
    /// Whether every block of `spans` can be read, and `room` blocks written,
    /// without waiting for the medium (ADR-0481). If not they are on their
    /// way: ask again, as the same `who`, until it is true.
    #[cfg(any(test, wolfos_desktop))]
    fn ready(&mut self, _who: u64, _room: usize, _spans: &Spans<'_>) -> bool {
        true
    }
}

#[cfg(any(test, wolfos_desktop))]
pub use wolfos_model::write_behind::{Progress, Spans};
/// Blocks and flushes a transaction writes beside a file's own: the longest
/// directory in one piece or its first pages, two superblocks and a flush after
/// each.
#[cfg(any(test, wolfos_desktop))]
const COMMIT_ROOM: usize = 144;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IoError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Io,
    /// Block size unsupported, scratch the wrong size, or too few blocks.
    Geometry,
    /// Neither superblock slot holds a valid superblock.
    NotFormatted,
    /// A checksum or a directory rule does not hold.
    Corrupt,
    BadName,
    NotFound,
    /// No free directory entry.
    #[cfg(any(test, wolffs_writer))]
    DirectoryFull,
    /// No free run of blocks long enough.
    #[cfg(any(test, wolffs_writer))]
    NoSpace,
    /// The caller's buffer is smaller than the file.
    BufferTooSmall,
    /// The generation counter cannot advance; nothing may change.
    #[cfg(any(test, wolffs_writer))]
    GenerationExhausted,
    /// A superblock write failed, so the change may or may not have taken
    /// effect on disk: mount again to learn which.
    Remount,
    /// A path step names a file, not a directory.
    NotADirectory,
    /// The path names a directory where a file is needed.
    IsADirectory,
    /// A directory still holds entries.
    #[cfg(any(test, wolffs_writer))]
    NotEmpty,
    /// The name is already taken where the change needs a free one.
    #[cfg(any(test, wolffs_writer))]
    AlreadyExists,
    /// The path, or a directory moved there, would nest deeper than
    /// `MAX_DEPTH` names, or it is longer than `PATH_BYTES`.
    TooDeep,
    /// A directory cannot move into itself or anything below it.
    #[cfg(any(test, wolffs_writer))]
    IntoItself,
    /// The free blocks are there, but only in more than `MAX_RUNS` runs.
    #[cfg(any(test, wolffs_writer))]
    TooFragmented,
    /// The volume was mounted from its previous generation, for reading
    /// only (ADR-0303); nothing may change through it.
    #[cfg(any(test, wolffs_writer))]
    ReadOnly,
    /// The user let go of the disk (ADR-0482).
    #[cfg(any(test, wolfos_desktop))]
    Ejected,
    /// It is sealed, and not for whoever is here, or its keys were not given
    /// yet (ADR-0534).
    #[cfg(any(test, wolfos_desktop))]
    Locked,
    /// Something of many changes is under way (ADR-0489).
    // WolfFiles alone reports it, and some host tests build this file without
    // WolfFiles (tests/file_io_host.rs); the kernel's builds are still told.
    #[cfg_attr(test, allow(dead_code))]
    #[cfg(any(test, wolfos_desktop))]
    Busy,
}

/// Runs one extent record holds (ADR-0210).
pub const RUNS_PER_RECORD: usize = 3;
/// Extent records one file may have, and those that kernels from before
/// ADR-0557 read.
pub const MAX_RECORDS: usize = 21;
const FEW_RECORDS: usize = 5;
/// The most runs a file's blocks may lie in: its own and its records'.
#[cfg(any(test, wolffs_writer))]
pub const MAX_RUNS: usize = 1 + MAX_RECORDS * RUNS_PER_RECORD;

/// The most names a path may hold, its last one included (ADR-0209), and those
/// that kernels from before ADR-0564 read.
pub const MAX_DEPTH: usize = wolfos_model::vfs_path::WOLF_DEPTH;
const FEW_NAMES: usize = 8;
/// The longest path, with a '/' between names.
pub const PATH_BYTES: usize = wolfos_model::vfs_path::WOLF_PATH_BYTES;

#[path = "recovery_path_contract.rs"]
mod recovery_path_contract;
// Check the filesystem geometry against the recovery protocol in every build,
// including kernels that do not include its runtime command handlers.
const _: () = assert!(PATH_BYTES <= recovery_path_contract::MAX_PATH_BYTES);

impl From<IoError> for Error {
    fn from(_: IoError) -> Self {
        Self::Io
    }
}

pub fn crc32(bytes: &[u8]) -> u32 {
    !crc32_update(!0, bytes)
}

/// Feed `bytes` into a running CRC-32 state (start at `!0`, finish with `!`),
/// so a directory spread over several blocks has one checksum.
fn crc32_update(mut crc: u32, bytes: &[u8]) -> u32 {
    for &byte in bytes {
        crc = crc >> 8 ^ CRC32[usize::from(crc as u8 ^ byte)];
    }
    crc
}

/// What each value of the lowest byte does to the state.
static CRC32: [u32; 256] = {
    let mut table = [0; 256];
    let mut value = 0;
    while value < table.len() {
        let mut crc = value as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = crc >> 1 ^ 0xedb8_8320 & (crc & 1).wrapping_neg();
            bit += 1;
        }
        table[value] = crc;
        value += 1;
    }
    table
};

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap_or([0; 4]))
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap_or([0; 8]))
}

/// A file name: 1 to 255 bytes of text that `may_name` takes (ADR-0453), in
/// which a name has one spelling and hides nothing; no `/`. All printable
/// ASCII still does, so older volumes read as before.
pub fn valid_name(name: &str) -> bool {
    name.len() <= NAME_BYTES && wolfos_model::unicode_text::may_name(name)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Zeros behind its end. Of one that is read from its slot alone only the
    /// first `HEAD` bytes, with `more` saying where the rest is.
    name: names::Text,
    name_len: u16,
    /// The slot of its first name record, and one; 0 if the name has none.
    more: u16,
    pub size: u64,
    pub first: u64,
    pub count: u64,
    pub crc: u32,
    /// The id of the directory holding this entry; 0 is the root.
    parent: u16,
    /// A directory: no contents, and its id kept in `first` (ADR-0209).
    dir: bool,
    /// When it was last written, in seconds since `DATES_FROM`; 0 if unknown.
    date: u32,
    /// Whose it is, if its name and contents are sealed: the number of the
    /// folder that is their root, and one (ADR-0534). 0 if it is not.
    tag: u16,
    /// An extent record (ADR-0210): no name, `parent` holds the index of
    /// the file it continues, and `runs` the next of its runs.
    record: bool,
    runs: [(u64, u64); RUNS_PER_RECORD],
}

impl Entry {
    const EMPTY: Self = Self {
        name: [0; names::TEXT],
        name_len: 0,
        more: 0,
        size: 0,
        first: 0,
        count: 0,
        crc: 0,
        parent: 0,
        dir: false,
        record: false,
        runs: [(0, 0); RUNS_PER_RECORD],
        date: 0,
        tag: 0,
    };

    /// The kind and the tag share two bytes.
    fn kind_of(raw: &[u8]) -> u8 {
        raw[62] & 3
    }
    fn tag_of(raw: &[u8]) -> u16 {
        u16::from(raw[63]) << 6 | u16::from(raw[62] >> 2)
    }

    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..usize::from(self.name_len)]).unwrap_or("")
    }

    /// A file or a directory.
    fn used(&self) -> bool {
        self.name_len != 0
    }

    /// A file, a directory or an extent record: the slot is taken.
    fn occupied(&self) -> bool {
        self.used() || self.record
    }

    /// When it was last written, in seconds since 1970, if that is known.
    #[cfg(any(test, wolfos_desktop))]
    pub fn date(&self) -> Option<u64> {
        (self.date != 0).then(|| DATES_FROM + u64::from(self.date))
    }

    pub fn is_dir(&self) -> bool {
        self.dir
    }

    /// The id of the directory that holds this entry; 0 is the root.
    #[cfg(any(test, wolfos_desktop))]
    pub fn parent(&self) -> u16 {
        self.parent
    }

    /// A directory's id, which its children name as their parent.
    pub fn id(&self) -> Option<u16> {
        self.dir.then_some(self.first as u16)
    }

    /// How much of a block the checksum covers, where `left` bytes of the file
    /// begin with it: of a sealed one all, for only all of it can be opened.
    #[cfg(any(test, wolfos_desktop, feature = "nvme-wolffs-smoke", feature = "nvme-boot-volume-smoke"))]
    fn checked(&self, left: u64, block_size: usize) -> usize {
        if self.tag != 0 { block_size } else { left.min(block_size as u64) as usize }
    }

    fn file(&self) -> bool {
        self.used() && !self.dir
    }

    #[cfg(any(test, wolffs_writer))]
    fn encode(&self, out: &mut [u8]) {
        out[..ENTRY_BYTES].fill(0);
        if self.record {
            out[..2].copy_from_slice(&self.parent.to_le_bytes());
            for (at, &(first, count)) in self.runs.iter().enumerate() {
                out[8 + at * 16..16 + at * 16].copy_from_slice(&first.to_le_bytes());
                out[16 + at * 16..24 + at * 16].copy_from_slice(&count.to_le_bytes());
            }
            out[62] = 2;
            return;
        }
        out[..HEAD].copy_from_slice(&self.name[..HEAD]);
        out[32..40].copy_from_slice(&(self.size | u64::from(self.more) << SIZE_BITS).to_le_bytes());
        out[40..48].copy_from_slice(&self.first.to_le_bytes());
        out[48..56].copy_from_slice(&(self.count | u64::from(self.date) << 32).to_le_bytes());
        out[56..60].copy_from_slice(&self.crc.to_le_bytes());
        out[60..62].copy_from_slice(&self.parent.to_le_bytes());
        out[62] = u8::from(self.dir) | (self.tag << 2) as u8;
        out[63] = (self.tag >> 6) as u8;
    }

    fn decode(bytes: &[u8]) -> Result<Self, Error> {
        // The kind is 0 file, 1 directory, 2 extent record or 3 name record.
        let (kind, tag) = (Self::kind_of(bytes), Self::tag_of(bytes));
        if tag != 0 && (kind >= 2 || !cfg!(any(test, wolfos_desktop))) {
            return Err(Error::Corrupt);
        }
        if tag != 0 {
            // Nothing can be said of a sealed name.
            return Ok(Self::parse(bytes));
        }
        if kind == 2 {
            // Owner index, then three runs; a zero run is all zero and only
            // zero runs follow it, and the first run is never zero.
            if bytes[2..8].iter().chain(&bytes[56..62]).any(|&b| b != 0) {
                return Err(Error::Corrupt);
            }
            let record = Self::parse(bytes);
            let runs = record.runs;
            let ends = runs.iter().position(|r| r.1 == 0).unwrap_or(RUNS_PER_RECORD);
            if ends == 0 || runs[ends..].iter().any(|&r| r != (0, 0)) {
                return Err(Error::Corrupt);
            }
            return Ok(record);
        }
        if kind == 3 {
            // The rest is told by whose it is (`names`).
            return Ok(Self::parse(bytes));
        }
        let name = &bytes[..HEAD];
        let name_len = name.iter().position(|&b| b == 0).unwrap_or(HEAD);
        if name_len == HEAD && names::more_of(bytes) != 0 {
            return Ok(Self::parse(bytes));
        }
        if name_len == 0 {
            // An empty entry is all zeros.
            return if bytes[..ENTRY_BYTES].iter().all(|&b| b == 0) {
                Ok(Self::EMPTY)
            } else {
                Err(Error::Corrupt)
            };
        }
        let text = core::str::from_utf8(&name[..name_len]).map_err(|_| Error::Corrupt)?;
        if !valid_name(text) || name[name_len..].iter().any(|&b| b != 0) || names::more_of(bytes) != 0 {
            return Err(Error::Corrupt);
        }
        Ok(Self::parse(bytes))
    }

    /// The fields of entry bytes, read without the checks `decode` makes:
    /// only for bytes it has already accepted, where it gives the same
    /// entry (ADR-0219).
    fn parse(bytes: &[u8]) -> Self {
        let tag = Self::tag_of(bytes);
        if Self::kind_of(bytes) == 2 {
            let mut runs = [(0u64, 0u64); RUNS_PER_RECORD];
            for (at, run) in runs.iter_mut().enumerate() {
                *run = (u64_at(bytes, 8 + at * 16), u64_at(bytes, 16 + at * 16));
            }
            return Self {
                record: true,
                parent: u16::from_le_bytes([bytes[0], bytes[1]]),
                runs,
                ..Self::EMPTY
            };
        }
        if Self::kind_of(bytes) == 3 {
            return Self { record: true, parent: u16::from_le_bytes([bytes[0], bytes[1]]), ..Self::EMPTY };
        }
        let mut name = [0u8; names::TEXT];
        name[..HEAD].copy_from_slice(&bytes[..HEAD]);
        let name_len = name[..HEAD].iter().position(|&b| b == 0).unwrap_or(HEAD);
        if name_len == 0 && tag == 0 {
            return Self::EMPTY;
        }
        Self {
            name,
            name_len: if tag == 0 { name_len as u16 } else { HEAD as u16 },
            more: names::more_of(bytes),
            tag,
            size: u64_at(bytes, 32) & ((1 << SIZE_BITS) - 1),
            first: u64_at(bytes, 40),
            count: u64::from(u32_at(bytes, 48)),
            date: u32_at(bytes, 52),
            crc: u32_at(bytes, 56),
            parent: u16::from_le_bytes([bytes[60], bytes[61]]),
            dir: Self::kind_of(bytes) == 1,
            ..Self::EMPTY
        }
    }
}

/// The directory in memory, kept as the bytes it has on disk: `FILES`
/// encoded entries, each decoded when it is read (ADR-0219). An entry
/// takes `ENTRY_BYTES` here, where a decoded `Entry` takes about twice
/// that, so a mounted volume is half the size it would be as an array of
/// `Entry`. Beside them stands how many slots there are up to the last
/// occupied one: what is looked for is not looked for behind that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Table<const FILES: usize>([[u8; ENTRY_BYTES]; FILES], usize);

impl<const FILES: usize> Table<FILES> {
    const EMPTY: Self = Self([[0; ENTRY_BYTES]; FILES], 0);

    /// Every slot holds bytes that `Entry::decode` accepted at mount or
    /// that `Entry::encode` wrote from an entry a change made, and those
    /// decode to that same entry (`table_holds_what_decode_accepts`), so
    /// each read skips the checks mount already made. A test may store
    /// bytes no commit writes; it is those bytes that reach the disk.
    fn get(&self, index: usize) -> Entry {
        Entry::parse(&self.0[index])
    }

    /// The slots up to the last occupied one.
    fn raw(&self) -> &[[u8; ENTRY_BYTES]] {
        self.0.get(..self.1).unwrap_or(&self.0)
    }

    /// Set the bytes of a slot.
    #[cfg(any(test, wolffs_writer))]
    fn put(&mut self, index: usize, raw: &[u8; ENTRY_BYTES]) {
        self.0[index] = *raw;
        if occupied(raw) {
            self.1 = self.1.max(index + 1);
        } else if index + 1 == self.1 {
            self.measure();
        }
    }

    /// Find the last occupied slot, of those up to where it was at most.
    fn measure(&mut self) {
        self.1 = self.raw().iter().rposition(occupied).map_or(0, |last| last + 1);
    }

    fn iter(&self) -> impl DoubleEndedIterator<Item = Entry> + ExactSizeIterator + Clone + '_ {
        self.raw().iter().map(|raw| Entry::parse(raw))
    }

    /// Every slot decoded, for tests that edit entries by field.
    #[cfg(test)]
    fn decoded(&self) -> [Entry; FILES] {
        core::array::from_fn(|index| self.get(index))
    }

    /// `entries` encoded, edits that do not decode included, so a test can
    /// write a directory a commit never would.
    #[cfg(test)]
    fn encoded(entries: &[Entry; FILES]) -> Self {
        let mut table = Self::EMPTY;
        for (index, entry) in entries.iter().enumerate() {
            table.set(index, entry);
        }
        table
    }
}

/// A directory being changed.
#[cfg(any(test, wolffs_writer))]
trait Slots {
    fn raw_at(&self, index: usize) -> [u8; ENTRY_BYTES];
    fn put_at(&mut self, index: usize, raw: &[u8; ENTRY_BYTES]);
    /// All but a name's records.
    fn set(&mut self, index: usize, entry: &Entry) {
        let mut raw = [0; ENTRY_BYTES];
        entry.encode(&mut raw);
        self.put_at(index, &raw);
    }
    fn slots(&self) -> usize;
    /// A file gets more records than older kernels read.
    fn split(&mut self) {}
    /// A name gets a record, or a path more names than older kernels read.
    fn spelled(&mut self) {}

    /// The lowest free slot.
    fn free_slot(&self) -> Result<usize, Error> {
        (0..self.slots()).find(|&index| !occupied(&self.raw_at(index))).ok_or(Error::DirectoryFull)
    }
}

#[cfg(any(test, wolffs_writer))]
impl<const FILES: usize> Slots for Table<FILES> {
    fn raw_at(&self, index: usize) -> [u8; ENTRY_BYTES] {
        self.0[index]
    }
    fn put_at(&mut self, index: usize, raw: &[u8; ENTRY_BYTES]) {
        self.put(index, raw);
    }
    fn slots(&self) -> usize {
        FILES
    }
}

/// The most slots one change sets: the entry, the records it had, the
/// records it gets, and an entry it replaces, with the names of all; one that
/// has a long name is set twice.
#[cfg(any(test, wolffs_writer))]
const MAX_EDITS: usize = 2 + 2 * MAX_RECORDS + 3 * MORE_RECORDS + 1;

/// What the slots a change set held in the committed state, oldest first.
#[cfg(any(test, wolffs_writer))]
struct Before {
    slots: [(usize, [u8; ENTRY_BYTES]); MAX_EDITS],
    len: usize,
}

#[cfg(any(test, wolffs_writer))]
impl Before {
    const fn new() -> Self {
        Self { slots: [(0, [0; ENTRY_BYTES]); MAX_EDITS], len: 0 }
    }

    /// Put every slot back.
    fn restore<const FILES: usize>(&mut self, volume: &mut VolumeOf<FILES>) {
        for (index, raw) in self.slots[..self.len].iter().rev() {
            volume.put_raw(*index, raw);
        }
        self.len = 0;
        volume.changed = [0; MAX_PAGES / 64];
    }

    /// Blocks those slots named: still committed until the change is.
    fn runs(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        self.slots[..self.len].iter().flat_map(|(_, raw)| {
            let entry = Entry::parse(raw);
            let own = if entry.file() { (entry.first, entry.count) } else { (0, 0) };
            core::iter::once(own).chain(entry.runs).filter(|run| run.1 != 0)
        })
    }
}

/// The mounted directory, with each slot a change sets kept first.
#[cfg(any(test, wolffs_writer))]
struct Edit<'e, const FILES: usize> {
    volume: &'e mut VolumeOf<FILES>,
    before: &'e mut Before,
}

#[cfg(any(test, wolffs_writer))]
impl<const FILES: usize> Slots for Edit<'_, FILES> {
    fn raw_at(&self, index: usize) -> [u8; ENTRY_BYTES] {
        self.volume.entries.0[index]
    }
    fn put_at(&mut self, index: usize, raw: &[u8; ENTRY_BYTES]) {
        self.before.slots[self.before.len] = (index, self.volume.entries.0[index]);
        self.before.len += 1;
        self.volume.put_raw(index, raw);
    }
    fn split(&mut self) {
        self.volume.split = true;
    }
    fn spelled(&mut self) {
        self.volume.spelled = true;
    }
    fn slots(&self) -> usize {
        FILES
    }
}

/// Where a file's contents and the directory that names it go.
#[cfg(any(test, wolffs_writer))]
struct Placed {
    /// Its slot, and whose it is.
    #[cfg(any(test, wolfos_desktop))]
    index: usize,
    #[cfg(any(test, wolfos_desktop))]
    tag: u16,
    runs: [(u64, u64); MAX_RUNS],
    taken: usize,
    /// First block and count.
    directory: (u64, u64),
}

#[cfg(any(test, wolffs_writer))]
impl Placed {
    fn blocks(&self) -> impl Iterator<Item = u64> + '_ {
        self.runs[..self.taken].iter().flat_map(|&(first, count)| first..first + count)
    }
}

/// The blocks a file of `size` bytes takes.
fn blocks_for(size: u64, block_size: usize) -> u64 {
    size.div_ceil(block_size as u64)
}

/// Directory entries one block holds.
const fn per_block(block_size: usize) -> usize {
    block_size / ENTRY_BYTES
}

/// The directory blocks that hold `files` entries.
const fn blocks_of_entries(files: usize, block_size: usize) -> u64 {
    (files / per_block(block_size)) as u64
}

/// The most directory blocks a `Volume` of this block size may use.
#[cfg(test)]
const fn max_directory_blocks(block_size: usize) -> u64 {
    blocks_of_entries(MAX_FILES, block_size)
}

/// The most directory blocks a kernel from before ADR-0220 reads.
#[cfg(any(test, wolffs_writer))]
const fn narrow_directory_blocks(block_size: usize) -> u64 {
    blocks_of_entries(NARROW_FILES, block_size)
}

/// Directory blocks that reach the last used entry; at least one.
fn directory_blocks<const FILES: usize>(entries: &Table<FILES>, block_size: usize) -> u64 {
    blocks_for((reach(entries) * ENTRY_BYTES) as u64, block_size)
}

/// Slots up to the last used one; at least one.
fn reach<const FILES: usize>(entries: &Table<FILES>) -> usize {
    entries.1.max(1)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Super {
    generation: u64,
    block_size: u32,
    blocks: u64,
    directory: u64,
    /// Blocks the directory spans, at least one. Stored as the count beyond
    /// the first, in the bytes the single-block layout kept zero.
    directory_blocks: u64,
    directory_crc: u32,
    files: u32,
    /// The volume holds a directory (ADR-0209). Kept in the top bit of the
    /// directory length word, so a kernel that predates directories reads
    /// an impossible length and skips the slot.
    tree: bool,
    /// The slot is a seal against kernels from before ADR-0220 (see
    /// `Volume::commit`). Kept in the next bit of the same word, which
    /// those kernels read as part of an impossible length.
    wide: bool,
    /// The slot is a seal against kernels from before ADR-0440, which read
    /// this bit as part of an impossible length too.
    long: bool,
    /// The volume was closed after this commit (ADR-0483). Kernels from
    /// before that skip such a slot by its length, and find the same contents
    /// in the other one.
    clean: bool,
    /// An entry has a date (ADR-0516).
    dated: bool,
    /// An entry is sealed (ADR-0534).
    sealed: bool,
    /// The slot is a seal against kernels that know no pages (ADR-0535).
    many: bool,
    /// The directory is in pages, and `directory` the list of them.
    paged: bool,
    /// A file may lie in more runs than kernels from before ADR-0557 read.
    split: bool,
    /// A name may be longer, or a path deeper, than kernels from before ADR-0564
    /// read.
    spelled: bool,
}

/// A look at every file against its checksum, some blocks at a time.
#[cfg(any(test, wolfos_desktop))]
pub struct Check {
    /// The file it is at, as it was when it began with it.
    index: usize,
    entry: Option<Entry>,
    /// How many of its blocks are read, and their checksum.
    at: usize,
    crc: u32,
    pub verified: Verified,
    /// The first damaged files, and why.
    pub bad: [Option<(Entry, Error)>; 8],
}

#[cfg(any(test, wolfos_desktop))]
impl Check {
    pub const fn new() -> Self {
        Self { index: 0, entry: None, at: 0, crc: 0, verified: Verified { files: 0, bytes: 0, bad: 0 }, bad: [None; 8] }
    }
}

/// How `VolumeOf::check` went on.
#[cfg(any(test, wolfos_desktop))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    /// The next blocks are on their way from the disk.
    Waits,
    Went,
    Done,
}

/// Blocks one step of a check reads.
#[cfg(any(test, wolfos_desktop))]
pub const CHECK_BLOCKS: usize = 128;
/// Who a check is to `Disk::ready`, which never makes the desktop wait for it.
#[cfg(any(test, wolfos_desktop))]
pub const BY_CHECK: u64 = u64::MAX - 2;

/// The directory-length word's bit that marks a volume with directories.
const TREE: u32 = 1 << 31;
/// The directory-length word's bit that seals a volume against kernels that
/// read at most `NARROW_FILES` entries (ADR-0220).
const WIDE: u32 = 1 << 30;
/// The bit that seals it against those that read at most `MIDDLE_FILES`.
const LONG: u32 = 1 << 29;
/// The bit of a volume that was closed.
const CLEAN: u32 = 1 << 28;
/// The bit that seals a volume with dates against kernels that know none
/// (ADR-0516). It stays while an entry has one.
const DATED: u32 = 1 << 27;
/// The same for kernels that know no sealed entries (ADR-0534).
const SEALED: u32 = if cfg!(any(test, wolfos_desktop)) { 1 << 26 } else { 0 };

/// A seal against kernels that know no pages, and the mark of a directory in
/// pages (ADR-0535).
const MANY: u32 = 1 << 25;
const PAGED: u32 = 1 << 24;
/// The bit that seals a volume against kernels that read at most
/// `FEW_RECORDS` (ADR-0557), as `DATED` does.
const SPLIT: u32 = 1 << 23;
/// The same for those that know no name records and `FEW_NAMES` at most
/// (ADR-0564).
const SPELLED: u32 = 1 << 22;

impl Super {
    #[cfg(any(test, wolffs_writer))]
    fn encode(&self, out: &mut [u8]) {
        out.fill(0);
        out[..8].copy_from_slice(&MAGIC);
        out[8..16].copy_from_slice(&self.generation.to_le_bytes());
        out[16..20].copy_from_slice(&self.block_size.to_le_bytes());
        let extra = (self.directory_blocks - 1) as u32
            | if self.tree { TREE } else { 0 }
            | if self.wide { WIDE } else { 0 }
            | if self.long { LONG } else { 0 }
            | if self.clean { CLEAN } else { 0 }
            | if self.dated { DATED } else { 0 }
            | if self.sealed { SEALED } else { 0 }
            | if self.many { MANY } else { 0 }
            | if self.paged { PAGED } else { 0 }
            | if self.split { SPLIT } else { 0 }
            | if self.spelled { SPELLED } else { 0 };
        out[20..24].copy_from_slice(&extra.to_le_bytes());
        out[24..32].copy_from_slice(&self.blocks.to_le_bytes());
        out[32..40].copy_from_slice(&self.directory.to_le_bytes());
        out[40..44].copy_from_slice(&self.directory_crc.to_le_bytes());
        out[44..48].copy_from_slice(&self.files.to_le_bytes());
        let crc = crc32(&out[..SUPER_BYTES]);
        out[SUPER_BYTES..SUPER_BYTES + 4].copy_from_slice(&crc.to_le_bytes());
    }

    /// As a `Volume` reads it.
    #[cfg(test)]
    fn decode(bytes: &[u8], block_size: usize, blocks: u64) -> Option<Self> {
        Self::read(bytes, block_size, blocks, MAX_FILES)
    }

    /// A slot's superblock if its own checksum and geometry hold, and its
    /// directory has at most `files` entries.
    fn read(bytes: &[u8], block_size: usize, blocks: u64, files: usize) -> Option<Self> {
        if bytes[..8] != MAGIC
            || u32_at(bytes, SUPER_BYTES) != crc32(&bytes[..SUPER_BYTES])
            || bytes[SUPER_BYTES + 4..].iter().any(|&b| b != 0)
        {
            return None;
        }
        let found = Self {
            generation: u64_at(bytes, 8),
            block_size: u32_at(bytes, 16),
            blocks: u64_at(bytes, 24),
            directory: u64_at(bytes, 32),
            directory_blocks: u64::from(u32_at(bytes, 20) & !(TREE | WIDE | LONG | CLEAN | DATED | SEALED | MANY | PAGED | SPLIT | SPELLED)) + 1,
            directory_crc: u32_at(bytes, 40),
            files: u32_at(bytes, 44),
            tree: u32_at(bytes, 20) & TREE != 0,
            wide: u32_at(bytes, 20) & WIDE != 0,
            long: u32_at(bytes, 20) & LONG != 0,
            clean: u32_at(bytes, 20) & CLEAN != 0,
            dated: u32_at(bytes, 20) & DATED != 0,
            sealed: u32_at(bytes, 20) & SEALED != 0,
            many: u32_at(bytes, 20) & MANY != 0,
            paged: u32_at(bytes, 20) & PAGED != 0,
            split: u32_at(bytes, 20) & SPLIT != 0,
            spelled: u32_at(bytes, 20) & SPELLED != 0,
        };
        let most = match found.paged {
            true if files <= pages::LONG_FILES => return None,
            // Nor is the state before the first page the newest.
            false if found.many && files <= pages::LONG_FILES => return None,
            true => pages::list_blocks(files / pages::PAGE_FILES, block_size),
            false => blocks_of_entries(files.min(pages::LONG_FILES), block_size),
        };
        let fits = found.block_size as usize == block_size
            && found.blocks >= SLOTS + 1
            && found.blocks <= blocks
            && found.directory_blocks <= most
            && found.directory >= SLOTS
            && found
                .directory
                .checked_add(found.directory_blocks)
                .is_some_and(|end| end <= found.blocks)
            && found.files as usize <= files
            && found.generation != 0;
        fits.then_some(found)
    }
}

/// What `Volume::verify` read: every committed file, and how many failed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg(any(test, wolfos_desktop, feature = "nvme-wolffs-smoke", feature = "nvme-boot-volume-smoke"))]
pub struct Verified {
    pub files: u32,
    pub bytes: u64,
    pub bad: u32,
}

/// A mounted volume: the committed directory, held in memory. An error
/// before the superblock write leaves both the disk and this value at the
/// committed state. An error at the superblock write leaves the disk at the
/// old or the new state, and this value refuses further use with
/// `Error::Remount` instead of guessing which. Its directory holds up to
/// `FILES` entries.
pub struct VolumeOf<const FILES: usize> {
    block_size: usize,
    blocks: u64,
    generation: u64,
    /// The slot holding the committed superblock.
    #[cfg(any(test, wolffs_writer))]
    slot: u64,
    directory: u64,
    directory_blocks: u64,
    /// The committed directory's checksum and used entries.
    #[cfg(any(test, wolffs_writer))]
    directory_crc: u32,
    #[cfg(any(test, wolffs_writer))]
    files: u32,
    entries: Table<FILES>,
    index: Index<FILES>,
    /// The committed directory is in these.
    paged: bool,
    pages: [Page; MAX_PAGES],
    /// The pages a change has touched, a bit each.
    #[cfg(any(test, wolffs_writer))]
    changed: [u64; MAX_PAGES / 64],
    /// The committed superblock carries `MANY`.
    #[cfg(any(test, wolffs_writer))]
    many: bool,
    /// There is a file in more than the runs older kernels read, or was since
    /// the volume was mounted.
    split: bool,
    /// The committed superblock carries `SPLIT`.
    #[cfg(any(test, wolffs_writer))]
    told_split: bool,
    /// There is a name or a path that older kernels don't read, or was since the
    /// volume was mounted.
    spelled: bool,
    /// The committed superblock carries `SPELLED`.
    #[cfg(any(test, wolffs_writer))]
    told_spelled: bool,
    root: Root,
    /// The committed superblock carries `TREE`.
    #[cfg(any(test, wolffs_writer))]
    tree: bool,
    /// The committed superblock carries `WIDE`.
    #[cfg(any(test, wolffs_writer))]
    wide: bool,
    /// The committed superblock carries `LONG`.
    #[cfg(any(test, wolffs_writer))]
    long: bool,
    /// The committed superblock carries `DATED`.
    #[cfg(any(test, wolffs_writer))]
    dated: bool,
    /// The committed superblock carries `SEALED`.
    #[cfg(any(test, wolffs_writer))]
    sealed: bool,
    /// The date of what is written from now on; 0 for none.
    #[cfg(any(test, wolffs_writer))]
    date: u32,
    #[cfg(any(test, wolfos_desktop))]
    clean: bool,
    #[cfg(any(test, wolfos_desktop))]
    holds: [parts::Hold; parts::HOLDS],
    stale: bool,
    /// Mounted from the older slot (ADR-0303): every change is refused.
    #[cfg(any(test, wolffs_writer))]
    previous: bool,
}

/// A volume of up to `MAX_FILES` entries.
#[cfg(any(test, feature = "nvme-wolffs-smoke", feature = "ahci-wolffs-smoke"))]
pub type Volume = VolumeOf<MAX_FILES>;

/// Entries a kernel from before ADR-0209 would misread: a directory or an
/// extent record. The superblock that names them carries `TREE`.
fn needs_tree<const FILES: usize>(entries: &Table<FILES>) -> bool {
    entries.iter().any(|e| (e.used() && e.dir) || e.record)
}

/// Whether encoded entry bytes take their slot: a file, a directory or an
/// extent record. For bytes `Entry::decode` accepts this is
/// `Entry::occupied`; the directory's used count is taken from the bytes
/// so it describes exactly what is written.
fn occupied(raw: &[u8; ENTRY_BYTES]) -> bool {
    raw[0] != 0 || raw[62] != 0 || raw[63] != 0
}

/// The runs of the file at `index`, in order: its own, then those of its
/// extent records in the order the records stand (ADR-0210).
fn runs_of<const FILES: usize>(entries: &Table<FILES>, index: usize, block_size: usize) -> impl Iterator<Item = (u64, u64)> + '_ {
    let file = entries.get(index);
    // One that is in one piece has none, and need not be looked for.
    let records = if file.count == blocks_for(file.size, block_size) { &[][..] } else { entries.raw() };
    core::iter::once((file.first, file.count))
        .filter(|run| run.1 != 0)
        .chain(
            records
                .iter()
                .filter(|raw| Entry::kind_of(*raw) == 2)
                .map(|raw| Entry::parse(raw))
                .filter(move |r| usize::from(r.parent) == index)
                .flat_map(|r| r.runs.into_iter().filter(|run| run.1 != 0)),
        )
}

/// Put `file` at `index` with its blocks in `runs`: the first in the entry,
/// the rest three to an extent record, in the lowest free slots in order
/// (ADR-0210).
#[cfg(any(test, wolffs_writer))]
fn put_file(entries: &mut impl Slots, index: usize, file: Entry, runs: &[(u64, u64)]) -> Result<(), Error> {
    let (first, count) = runs.first().copied().unwrap_or((0, 0));
    names::put(entries, index, &Entry { first, count, ..file })?;
    if runs.len() > 1 + FEW_RECORDS * RUNS_PER_RECORD {
        entries.split();
    }
    for more in runs.get(1..).unwrap_or(&[]).chunks(RUNS_PER_RECORD) {
        let slot = entries.free_slot()?;
        let mut record = Entry {
            record: true,
            parent: index as u16,
            ..Entry::EMPTY
        };
        record.runs[..more.len()].copy_from_slice(more);
        entries.set(slot, &record);
    }
    Ok(())
}

/// Free the extent records of the file at `index`, and those of its name.
#[cfg(any(test, wolffs_writer))]
fn clear_records(entries: &mut impl Slots, index: usize) {
    for slot in 0..entries.slots() {
        let raw = entries.raw_at(slot);
        if Entry::kind_of(&raw) >= 2 && usize::from(u16::from_le_bytes([raw[0], raw[1]])) == index {
            entries.set(slot, &Entry::EMPTY);
        }
    }
}

fn overlaps(a: (u64, u64), b: (u64, u64)) -> bool {
    a.0 < b.0 + b.1 && b.0 < a.0 + a.1
}

/// The index of the entry called `name` in directory `parent`, for whoever is
/// in `root`.
fn lookup<const FILES: usize>(entries: &Table<FILES>, root: Root, parent: u16, name: &str) -> Option<usize> {
    let sealed = root.sealed_name(parent, name);
    let plain = names::text(name);
    let parent = parent.to_le_bytes();
    // Told from the bytes: decoding each entry to compare its name would
    // take most of the time a change does.
    entries.raw().iter().position(|raw| {
        Entry::kind_of(raw) < 2
            && raw[60..62] == parent
            && if Entry::tag_of(raw) != 0 {
                root.is_called(entries, raw, name, sealed.as_ref())
            } else {
                names::is(entries, raw, &plain)
            }
    })
}

/// The index of directory `id`.
fn directory_index<const FILES: usize>(entries: &Table<FILES>, id: u16) -> Option<usize> {
    entries.raw().iter().position(|raw| Entry::kind_of(raw) == 1 && u64_at(raw, 40) == u64::from(id))
}

/// The lowest id no directory has. At most `FILES - 1` are taken, so one is
/// always free.
#[cfg(any(test, wolffs_writer))]
#[inline(never)]
fn free_id<const FILES: usize>(entries: &Table<FILES>) -> Option<u16> {
    let mut taken = [0u64; MOST_FILES / 64 + 1];
    for raw in entries.raw().iter().filter(|raw| Entry::kind_of(*raw) == 1) {
        let id = u64_at(raw, 40) as usize;
        if let Some(word) = taken.get_mut(id / 64) {
            *word |= 1 << (id % 64);
        }
    }
    (1..=MOST_FILES).find(|id| taken[id / 64] & 1 << (id % 64) == 0).map(|id| id as u16)
}

/// The directory paths begin in, and how many names and bytes lead to it: the root of
/// the volume, or that of the person who uses it (ADR-0531).
#[derive(Clone, Copy, Default)]
struct Root {
    id: u16,
    depth: u8,
    bytes: u16,
    #[cfg(any(test, wolfos_desktop))]
    seal: Seal,
}

#[cfg(not(any(test, wolfos_desktop)))]
impl Root {
    fn sealed_name(&self, _parent: u16, _name: &str) -> Option<names::Text> {
        None
    }
    fn is_called<const FILES: usize>(&self, _entries: &Table<FILES>, _raw: &[u8; ENTRY_BYTES], _name: &str, _sealed: Option<&names::Text>) -> bool {
        false
    }
}

/// The parent of what is not below the root in use: no directory's id.
const OUTSIDE: u16 = u16::MAX;

/// Split `path` into its directory's id and its last name. Every name must
/// be valid; every name but the last must be an existing directory.
fn resolve<'p, const FILES: usize>(entries: &Table<FILES>, root: Root, path: &'p str) -> Result<(u16, &'p str), Error> {
    // The whole path is checked before any of it is looked up, so a bad
    // name is reported as one wherever it stands.
    if !path.split('/').all(valid_name) {
        return Err(Error::BadName);
    }
    if usize::from(root.bytes) + path.len() > PATH_BYTES || usize::from(root.depth) + path.split('/').count() > MAX_DEPTH {
        return Err(Error::TooDeep);
    }
    let (directories, last) = path.rsplit_once('/').unwrap_or(("", path));
    let mut parent = root.id;
    for name in directories.split('/').filter(|_| !directories.is_empty()) {
        let index = lookup(entries, root, parent, name).ok_or(Error::NotFound)?;
        parent = entries.get(index).id().ok_or(Error::NotADirectory)?;
    }
    Ok((parent, last))
}

#[cfg(any(test, wolffs_writer))]
fn named(name: &str, parent: u16) -> Entry {
    Entry {
        name: names::text(name),
        name_len: name.len() as u16,
        parent,
        ..Entry::EMPTY
    }
}

fn check_geometry(dev: &impl Disk, scratch: &[u8]) -> Result<(usize, u64), Error> {
    let size = dev.block_size();
    if !size.is_power_of_two() || !(512..=4096).contains(&size) || scratch.len() != size {
        return Err(Error::Geometry);
    }
    // Two slots, a directory block and room to grow by one directory.
    if dev.blocks() < SLOTS + 2 {
        return Err(Error::Geometry);
    }
    Ok((size, dev.blocks()))
}

/// Write an empty volume: its directory, an invalid second slot, then the
/// first superblock. Anything on the device is lost.
#[cfg(any(test, wolffs_writer))]
pub fn format(dev: &mut impl Disk, scratch: &mut [u8]) -> Result<(), Error> {
    let (size, blocks) = check_geometry(dev, scratch)?;
    scratch.fill(0);
    let empty_crc = crc32(scratch);
    dev.write(SLOTS, scratch)?;
    dev.write(1, scratch)?;
    dev.flush()?;
    Super {
        generation: 1,
        block_size: size as u32,
        blocks,
        directory: SLOTS,
        directory_blocks: 1,
        directory_crc: empty_crc,
        files: 0,
        tree: false,
        wide: false,
        long: false,
        clean: false,
        dated: false,
        sealed: false,
        many: false,
        paged: false,
        split: false,
        spelled: false,
    }
    .encode(scratch);
    dev.write(0, scratch)?;
    dev.flush()?;
    Ok(())
}

impl<const FILES: usize> VolumeOf<FILES> {
    #[cfg(any(test, feature = "nvme-wolffs-smoke", feature = "ahci-wolffs-smoke"))]
    pub fn mount(dev: &mut impl Disk, scratch: &mut [u8]) -> Result<Self, Error> {
        let mut volume = None;
        Self::mount_into(&mut volume, dev, scratch)?;
        volume.ok_or(Error::Corrupt)
    }

    /// Mount the previous generation, for reading only (ADR-0303): the
    /// valid superblock slot that is not the newest, under every check
    /// `mount` makes. For recovery when the newest state does not mount.
    ///
    /// A commit writes only blocks the commit before it does not use, so
    /// the previous generation is whole until a later change starts
    /// writing. After that its directory or files may have been written
    /// over: the directory's checksum then refuses the mount, and a file's
    /// checksum refuses its read, so nothing overwritten is ever taken
    /// for the previous state. `NotFound` when only one slot is valid,
    /// and `Corrupt` when both carry the same generation.
    #[cfg(test)]
    pub fn mount_previous(dev: &mut impl Disk, scratch: &mut [u8]) -> Result<Self, Error> {
        let mut volume = None;
        Self::mount_previous_into(&mut volume, dev, scratch)?;
        volume.ok_or(Error::Corrupt)
    }

    /// `mount_previous`, into storage the caller already holds.
    #[cfg(any(test, feature = "nvme-boot-volume-smoke", protected_desktop))]
    pub fn mount_previous_into(volume: &mut Option<Self>, dev: &mut impl Disk, scratch: &mut [u8]) -> Result<(), Error> {
        Self::read_slot(volume, dev, scratch, true)
    }

    /// Whether this volume is the previous generation (ADR-0303).
    #[cfg(test)]
    pub fn is_previous(&self) -> bool {
        self.previous
    }

    /// `mount`, into storage the caller already holds, such as a mount
    /// table: the directory is read straight into `volume`, so nothing the
    /// size of the directory is copied or moved on the way (ADR-0221).
    /// `volume` is `None` unless the mount succeeds.
    pub fn mount_into(volume: &mut Option<Self>, dev: &mut impl Disk, scratch: &mut [u8]) -> Result<(), Error> {
        *volume = None;
        let result = Self::read_slot(volume, dev, scratch, false);
        if result.is_err() {
            *volume = None;
        }
        result
    }

    /// Read the newest valid slot, or with `previous` the other valid one.
    fn read_slot(
        volume: &mut Option<Self>,
        dev: &mut impl Disk,
        scratch: &mut [u8],
        previous: bool,
    ) -> Result<(), Error> {
        let result = Self::read_into(volume, dev, scratch, previous);
        if result.is_err() {
            *volume = None;
        }
        result
    }

    fn read_into(volume: &mut Option<Self>, dev: &mut impl Disk, scratch: &mut [u8], previous: bool) -> Result<(), Error> {
        let (size, blocks) = check_geometry(dev, scratch)?;
        let mut found: [Option<Super>; SLOTS as usize] = [None; SLOTS as usize];
        for slot in 0..SLOTS {
            dev.read(slot, scratch)?;
            found[slot as usize] = Super::read(scratch, size, blocks, FILES);
        }
        let slot: u64 = match (found[0], found[1]) {
            (None, None) => return Err(Error::NotFormatted),
            (Some(_), None) | (None, Some(_)) if !previous => u64::from(found[0].is_none()),
            (Some(_), None) | (None, Some(_)) => return Err(Error::NotFound),
            (Some(a), Some(b)) if a.generation == b.generation && previous => return Err(Error::Corrupt),
            // The newest wins; a tie keeps slot 0, as before.
            (Some(a), Some(b)) => {
                let newest = if b.generation > a.generation { 1 } else { 0 };
                if previous { 1 - newest } else { newest }
            }
        };
        let Some(sb) = found[slot as usize] else { return Err(Error::Corrupt) };
        let volume = volume.insert(Self {
            block_size: size,
            blocks: sb.blocks,
            generation: sb.generation,
            #[cfg(any(test, wolffs_writer))]
            slot,
            directory: sb.directory,
            directory_blocks: sb.directory_blocks,
            #[cfg(any(test, wolffs_writer))]
            directory_crc: sb.directory_crc,
            #[cfg(any(test, wolffs_writer))]
            files: sb.files,
            entries: Table::EMPTY,
            index: Index::EMPTY,
            paged: sb.paged,
            pages: [Page::NONE; MAX_PAGES],
            #[cfg(any(test, wolffs_writer))]
            changed: [0; MAX_PAGES / 64],
            #[cfg(any(test, wolffs_writer))]
            many: sb.many,
            split: false,
            #[cfg(any(test, wolffs_writer))]
            told_split: sb.split,
            spelled: false,
            #[cfg(any(test, wolffs_writer))]
            told_spelled: sb.spelled,
            root: Root::default(),
            #[cfg(any(test, wolffs_writer))]
            tree: sb.tree,
            #[cfg(any(test, wolffs_writer))]
            wide: sb.wide,
            #[cfg(any(test, wolffs_writer))]
            long: sb.long,
            #[cfg(any(test, wolffs_writer))]
            dated: sb.dated,
            #[cfg(any(test, wolffs_writer))]
            sealed: sb.sealed,
            #[cfg(any(test, wolffs_writer))]
            date: 0,
            #[cfg(any(test, wolfos_desktop))]
            clean: sb.clean,
            #[cfg(any(test, wolfos_desktop))]
            holds: [parts::Hold::EMPTY; parts::HOLDS],
            stale: false,
            #[cfg(any(test, wolffs_writer))]
            previous,
        });
        let files = if sb.paged { volume.read_pages(dev, scratch, sb.directory_crc)? } else { volume.read_whole(dev, scratch, sb.directory_crc)? };
        // A volume with a directory or an extent record must say so where an
        // older kernel will refuse it. `TREE` without one is a seal (see
        // `commit`), and so are `DATED`, `SEALED`, `SPLIT` and
        // `SPELLED`.
        let undated = sb.dated || volume.entries.iter().all(|e| e.date == 0);
        let open = sb.sealed || volume.entries.iter().all(|e| e.tag == 0);
        let sound = volume.consistent();
        if files != sb.files || !undated || !open || (needs_tree(&volume.entries) && !sb.tree) || !sound || (volume.split && !sb.split) || (volume.spelled && !sb.spelled) {
            return Err(Error::Corrupt);
        }
        Ok(())
    }

    /// Read a directory in one piece; the used entries are returned.
    fn read_whole(&mut self, dev: &mut impl Disk, scratch: &mut [u8], sum: u32) -> Result<u32, Error> {
        let (mut files, mut crc) = (0, !0);
        self.entries.1 = FILES;
        for (block, chunk) in self.entries.0.chunks_mut(per_block(self.block_size)).take(self.directory_blocks as usize).enumerate() {
            dev.read(self.directory + block as u64, scratch)?;
            crc = crc32_update(crc, scratch);
            for (index, raw) in chunk.iter_mut().enumerate() {
                raw.copy_from_slice(&scratch[index * ENTRY_BYTES..(index + 1) * ENTRY_BYTES]);
                // Only bytes that decode are kept (see `Table::get`).
                files += u32::from(Entry::decode(raw)?.occupied());
            }
        }
        self.entries.measure();
        // The checksum covers every block before any entry is trusted, and
        // a directory longer than its last used entry is not one a commit
        // writes.
        if !crc != sum || directory_blocks(&self.entries, self.block_size) != self.directory_blocks {
            return Err(Error::Corrupt);
        }
        Ok(files)
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Every file, in whichever directory it is.
    pub fn files(&self) -> impl Iterator<Item = Entry> + '_ {
        self.entries.iter().filter(|e| e.file()).map(|e| self.opened(e))
    }

    #[cfg(not(any(test, wolfos_desktop)))]
    fn opened(&self, entry: Entry) -> Entry {
        names::whole(&self.entries, entry)
    }

    /// Extent records in the directory (ADR-0210): one for every
    /// `RUNS_PER_RECORD` runs a split file holds past its first.
    #[cfg(any(test, feature = "nvme-wolffs-smoke"))]
    pub fn extent_records(&self) -> usize {
        self.entries.raw().iter().filter(|raw| Entry::kind_of(*raw) == 2).count()
    }

    /// From now on every path begins in the directory at `path` of the whole
    /// volume, and nothing outside it can be named; with an empty one, the
    /// whole volume is seen again (ADR-0531). A volume that is mounted anew
    /// is seen whole.
    #[cfg(any(test, wolfos_desktop))]
    pub fn enter(&mut self, path: &str) -> Result<(), Error> {
        let mut root = Root::default();
        if !path.is_empty() {
            let (parent, name) = resolve(&self.entries, root, path)?;
            let index = lookup(&self.entries, root, parent, name).ok_or(Error::NotFound)?;
            root = Root { id: self.entries.get(index).id().ok_or(Error::NotADirectory)?, depth: path.split('/').count() as u8, bytes: path.len() as u16 + 1, ..root };
        }
        self.root = root;
        Ok(())
    }

    /// An entry of the table as whoever is in `root` sees it: in it, below it
    /// or outside. A directory below keeps its id, so its children do too.
    pub fn seen(&self, entry: Entry) -> Entry {
        Entry { parent: self.seen_in(entry.parent), ..self.opened(entry) }
    }

    /// The directory with this id, as `seen` says it.
    fn seen_in(&self, parent: u16) -> u16 {
        match parent {
            parent if parent == self.root.id => 0,
            0 => OUTSIDE,
            parent => parent,
        }
    }

    /// Every file and directory, wherever it is.
    #[cfg(any(test, wolffs_writer))]
    pub fn entries(&self) -> impl Iterator<Item = Entry> + '_ {
        self.entries.iter().filter(|e| e.used()).map(|e| self.seen(e))
    }

    /// The files and directories directly in directory `parent`; 0 is the
    /// root.
    #[cfg(any(test, wolffs_writer))]
    pub fn children(&self, parent: u16) -> impl Iterator<Item = Entry> + '_ {
        self.entries.iter().filter(move |e| e.used() && self.seen_in(e.parent) == parent).map(|e| self.seen(e))
    }

    /// `children`, each with the slot it stands in.
    #[cfg(any(test, wolfos_desktop))]
    pub fn children_at(&self, parent: u16) -> impl Iterator<Item = (usize, Entry)> + '_ {
        self.entries.iter().enumerate().filter(move |(_, e)| e.used() && self.seen_in(e.parent) == parent).map(|(slot, e)| (slot, self.seen(e)))
    }

    /// The file or directory in `slot`.
    #[cfg(any(test, wolfos_desktop))]
    pub fn at(&self, slot: usize) -> Option<Entry> {
        (slot < FILES).then(|| self.entries.get(slot)).filter(Entry::used).map(|e| self.seen(e))
    }

    /// The file or directory at `path`, names joined by '/'.
    pub fn find(&self, path: &str) -> Option<Entry> {
        let (parent, name) = resolve(&self.entries, self.root, path).ok()?;
        lookup(&self.entries, self.root, parent, name).map(|index| self.seen(self.entries.get(index)))
    }

    /// `entry`'s path from the root, written into `out`, which
    /// `PATH_BYTES` always fits. `None` if `out` is too short or `entry`
    /// is not one of this volume's.
    #[cfg(any(test, wolfos_desktop, feature = "nvme-boot-volume-smoke", feature = "nvme-wolffs-smoke"))]
    pub fn path<'o>(&self, entry: &Entry, out: &'o mut [u8]) -> Option<&'o str> {
        let mut at = out.len();
        let mut current = *entry;
        loop {
            let name = current.name().as_bytes();
            at = at.checked_sub(name.len())?;
            out[at..at + name.len()].copy_from_slice(name);
            if current.parent == 0 {
                break;
            }
            at = at.checked_sub(1)?;
            out[at] = b'/';
            current = self.seen(self.entries.get(directory_index(&self.entries, current.parent)?));
        }
        let len = out.len() - at;
        out.copy_within(at.., 0);
        core::str::from_utf8(&out[..len]).ok()
    }

    /// A file's first bytes, as many as there are of `out`: how many. They are
    /// not checked against the file's checksum: they say what a file seems to
    /// be, and whoever then uses it reads all of it with `read`.
    #[cfg(any(test, wolfos_desktop))]
    pub fn begins(&self, dev: &mut impl Disk, scratch: &mut [u8], name: &str, out: &mut [u8]) -> Result<usize, Error> {
        if self.stale {
            return Err(Error::Remount);
        }
        if scratch.len() != self.block_size {
            return Err(Error::Geometry);
        }
        let (parent, last) = resolve(&self.entries, self.root, name)?;
        let index = lookup(&self.entries, self.root, parent, last).ok_or(Error::NotFound)?;
        let entry = self.entries.get(index);
        if entry.dir {
            return Err(Error::IsADirectory);
        }
        let len = out.len().min(self.block_size).min(usize::try_from(entry.size).unwrap_or(usize::MAX));
        if let Some((first, _)) = runs_of(&self.entries, index, self.block_size).next().filter(|_| len > 0) {
            dev.read(first, scratch)?;
            if let Some(cipher) = self.root.opens(entry.tag)? {
                cipher.block(first, scratch, false);
            }
            out[..len].copy_from_slice(&scratch[..len]);
        }
        Ok(len)
    }

    /// Blocks not used by the committed state.
    #[cfg(any(test, wolffs_writer))]
    pub fn free_blocks(&self) -> u64 {
        let own: u64 = self.own_runs().map(|run| run.1).sum();
        self.blocks - SLOTS - own - self.held_by_files()
    }

    /// Read a whole file into `out`; its length is returned.
    pub fn read(
        &self,
        dev: &mut impl Disk,
        scratch: &mut [u8],
        name: &str,
        out: &mut [u8],
    ) -> Result<usize, Error> {
        if self.stale {
            return Err(Error::Remount);
        }
        if scratch.len() != self.block_size {
            return Err(Error::Geometry);
        }
        let (parent, last) = resolve(&self.entries, self.root, name)?;
        let entry = self.entries.get(lookup(&self.entries, self.root, parent, last).ok_or(Error::NotFound)?);
        if entry.dir {
            return Err(Error::IsADirectory);
        }
        let size = usize::try_from(entry.size).map_err(|_| Error::BufferTooSmall)?;
        let out = out.get_mut(..size).ok_or(Error::BufferTooSmall)?;
        let index = lookup(&self.entries, self.root, parent, last).ok_or(Error::NotFound)?;
        let blocks = runs_of(&self.entries, index, self.block_size).flat_map(|(first, count)| first..first + count);
        #[cfg(any(test, wolfos_desktop))]
        if let Some(cipher) = self.root.opens(entry.tag)? {
            let mut crc = !0u32;
            for (chunk, lba) in out.chunks_mut(self.block_size).zip(blocks) {
                dev.read(lba, scratch)?;
                crc = crc32_update(crc, scratch);
                cipher.block(lba, scratch, false);
                chunk.copy_from_slice(&scratch[..chunk.len()]);
            }
            return if !crc == entry.crc { Ok(size) } else { Err(Error::Corrupt) };
        }
        for (chunk, lba) in out.chunks_mut(self.block_size).zip(blocks) {
            dev.read(lba, scratch)?;
            chunk.copy_from_slice(&scratch[..chunk.len()]);
        }
        if crc32(out) != entry.crc {
            return Err(Error::Corrupt);
        }
        Ok(size)
    }

    /// Whether `read` of `name`, or with `copies` a copy of it, would not wait
    /// for `dev` (ADR-0481); see `Disk::ready`. True if there is no such file.
    #[cfg(any(test, wolfos_desktop))]
    pub fn ready(&self, dev: &mut impl Disk, who: u64, name: &str, copies: bool) -> bool {
        let found = resolve(&self.entries, self.root, name).ok().and_then(|(parent, last)| lookup(&self.entries, self.root, parent, last));
        let Some(index) = found.filter(|&index| self.entries.get(index).file()) else { return true };
        let room = if copies { self.room(self.entries.get(index).size) } else { 0 };
        dev.ready(who, room, &|each| runs_of(&self.entries, index, self.block_size).for_each(|(first, count)| each(first, count)))
    }

    /// What writing a file of `bytes` takes, in blocks and flushes.
    #[cfg(any(test, wolfos_desktop))]
    pub fn room(&self, bytes: u64) -> usize {
        // In pages, every one a change can touch, and their list.
        let pages = MAX_EDITS as u64 * pages::page_blocks(self.block_size) + pages::list_blocks(MAX_PAGES, self.block_size) + 4;
        let commit = if self.paged || self.wants_pages() { COMMIT_ROOM.max(pages as usize) } else { COMMIT_ROOM };
        usize::try_from(bytes).unwrap_or(usize::MAX).div_ceil(self.block_size).saturating_add(commit)
    }

    /// Read a bounded file twice: first verify its committed CRC without
    /// exposing any bytes, then hand the caller provisional chunks in run
    /// order. The second pass has its own CRC check: a caller MUST discard
    /// all chunks unless this returns Ok. No writes or allocations.
    #[cfg(any(test, feature = "nvme-boot-volume-smoke"))]
    pub fn stream_checked(
        &self,
        dev: &mut impl Disk,
        scratch: &mut [u8],
        name: &str,
        limit: u64,
        mut chunk: impl FnMut(u64, &[u8]),
    ) -> Result<(), Error> {
        if self.stale { return Err(Error::Remount); }
        if scratch.len() != self.block_size { return Err(Error::Geometry); }
        let (parent, last) = resolve(&self.entries, self.root, name)?;
        let index = lookup(&self.entries, self.root, parent, last).ok_or(Error::NotFound)?;
        let entry = self.entries.get(index);
        if entry.dir { return Err(Error::IsADirectory); }
        if entry.size > limit { return Err(Error::BufferTooSmall); }
        if self.file_crc(dev, scratch, index)? != entry.crc { return Err(Error::Corrupt); }
        let mut crc = !0u32;
        let mut at = 0u64;
        for lba in runs_of(&self.entries, index, self.block_size).flat_map(|(first, count)| first..first + count) {
            dev.read(lba, scratch)?;
            let take = (entry.size - at).min(self.block_size as u64) as usize;
            if take == 0 { return Err(Error::Corrupt); }
            let bytes = &scratch[..take];
            crc = crc32_update(crc, bytes);
            chunk(at, bytes);
            at += take as u64;
        }
        if at != entry.size || !crc != entry.crc { return Err(Error::Corrupt); }
        Ok(())
    }

    /// Stream one nonempty block-aligned range in logical run order.
    /// The returned CRC is of the observed range, NOT the committed file.
    /// The receiver must verify the complete file against its committed CRC.
    /// No reads outside the requested blocks, writes, or allocation.
    #[cfg(any(test, feature = "nvme-boot-volume-smoke"))]
    pub fn stream_region(
        &self,
        dev: &mut impl Disk,
        scratch: &mut [u8],
        name: &str,
        offset: u64,
        length: u64,
        mut chunk: impl FnMut(u64, &[u8]),
    ) -> Result<u32, Error> {
        if self.stale { return Err(Error::Remount); }
        if scratch.len() != self.block_size { return Err(Error::Geometry); }
        let (parent, last) = resolve(&self.entries, self.root, name)?;
        let index = lookup(&self.entries, self.root, parent, last).ok_or(Error::NotFound)?;
        let entry = self.entries.get(index);
        if entry.dir { return Err(Error::IsADirectory); }
        let bs = self.block_size as u64;
        if length == 0 || offset % bs != 0 ||
            !offset.checked_add(length).is_some_and(|end| end <= entry.size) {
            return Err(Error::BufferTooSmall);
        }
        let mut skip = offset / bs;
        let mut left = length;
        let mut at = offset;
        let mut crc = !0u32;
        for (first, count) in runs_of(&self.entries, index, self.block_size) {
            if skip >= count {
                skip -= count;
                continue;
            }
            for lba in first + skip..first + count {
                dev.read(lba, scratch)?;
                let take = left.min(bs) as usize;
                let bytes = &scratch[..take];
                crc = crc32_update(crc, bytes);
                chunk(at, bytes);
                at += take as u64;
                left -= take as u64;
                if left == 0 { return Ok(!crc); }
            }
            skip = 0;
        }
        Err(Error::Corrupt)
    }

    /// Measure one committed file, regardless of size, one block at a time.
    /// The returned CRC is the observed contents, even if they differ from
    /// the committed entry CRC. No other file is read, nothing is written.
    #[cfg(any(test, feature = "nvme-boot-volume-smoke"))]
    pub fn measure_file(
        &self,
        dev: &mut impl Disk,
        scratch: &mut [u8],
        name: &str,
    ) -> Result<(Entry, u32), Error> {
        if self.stale { return Err(Error::Remount); }
        if scratch.len() != self.block_size { return Err(Error::Geometry); }
        let (parent, last) = resolve(&self.entries, self.root, name)?;
        let index = lookup(&self.entries, self.root, parent, last).ok_or(Error::NotFound)?;
        let entry = self.entries.get(index);
        if entry.dir { return Err(Error::IsADirectory); }
        Ok((entry, self.file_crc(dev, scratch, index)?))
    }

    /// Read every committed file and check it against its CRC, as `read`
    /// does, a block at a time so no file has to fit in memory (ADR-0207).
    /// A file that fails is passed to `bad`, with `Error::Corrupt` for a
    /// checksum that does not hold or `Error::Io` for a block the device
    /// would not read, and the check goes on to the next file: one damaged
    /// file must not hide the state of the rest. Nothing is written or
    /// repaired. Only a volume that cannot be checked at all is an `Err`.
    #[cfg(any(test, feature = "nvme-wolffs-smoke", feature = "nvme-boot-volume-smoke"))]
    pub fn verify(
        &self,
        dev: &mut impl Disk,
        scratch: &mut [u8],
        mut bad: impl FnMut(&Entry, Error),
    ) -> Result<Verified, Error> {
        if self.stale {
            return Err(Error::Remount);
        }
        if scratch.len() != self.block_size {
            return Err(Error::Geometry);
        }
        let mut verified = Verified::default();
        for (index, entry) in self.entries.iter().enumerate().filter(|(_, e)| e.file()) {
            verified.files += 1;
            verified.bytes += entry.size;
            match self.file_crc(dev, scratch, index) {
                Ok(crc) if crc == entry.crc => {}
                Ok(_) => {
                    verified.bad += 1;
                    bad(&entry, Error::Corrupt);
                }
                Err(error) => {
                    verified.bad += 1;
                    bad(&entry, error);
                }
            }
        }
        Ok(verified)
    }

    /// Go on with `check`: read at most `CHECK_BLOCKS` more, and none that
    /// would have to be waited for (ADR-0483). Files that change meanwhile are
    /// read again from their start.
    #[cfg(any(test, wolfos_desktop))]
    pub fn check(&self, dev: &mut impl Disk, scratch: &mut [u8], check: &mut Check) -> Result<Step, Error> {
        if self.stale {
            return Err(Error::Remount);
        }
        if scratch.len() != self.block_size {
            return Err(Error::Geometry);
        }
        let found = (check.index..FILES).find(|&index| self.entries.get(index).file());
        let Some(index) = found else { return Ok(Step::Done) };
        let entry = self.entries.get(index);
        if index != check.index || check.entry != Some(entry) {
            (check.index, check.entry, check.at, check.crc) = (index, Some(entry), 0, !0);
        }
        let blocks = || runs_of(&self.entries, index, self.block_size).flat_map(|(first, count)| first..first + count).skip(check.at).take(CHECK_BLOCKS);
        if !dev.ready(BY_CHECK, 0, &|each| blocks().for_each(|lba| each(lba, 1))) {
            return Ok(Step::Waits);
        }
        let (mut crc, mut at, mut why) = (check.crc, check.at, None);
        for lba in blocks() {
            if dev.read(lba, scratch).is_err() {
                why = Some(Error::Io);
                break;
            }
            let left = entry.size.saturating_sub(at as u64 * self.block_size as u64);
            crc = crc32_update(crc, &scratch[..entry.checked(left, self.block_size)]);
            at += 1;
        }
        if why.is_none() && at as u64 != blocks_for(entry.size, self.block_size) {
            if at != check.at {
                (check.crc, check.at) = (crc, at);
                return Ok(Step::Went);
            }
            // The directory has fewer blocks for it than its size takes.
            why = Some(Error::Corrupt);
        }
        if let Some(why) = why.or((!crc != entry.crc).then_some(Error::Corrupt)) {
            if let Some(place) = check.bad.get_mut(check.verified.bad as usize) {
                *place = Some((entry, why));
            }
            check.verified.bad += 1;
        }
        check.verified.files += 1;
        check.verified.bytes += entry.size;
        (check.index, check.entry) = (index + 1, None);
        Ok(Step::Went)
    }

    /// The CRC-32 of a file's `size` bytes, read a block at a time.
    #[cfg(any(test, feature = "nvme-wolffs-smoke", feature = "nvme-boot-volume-smoke"))]
    fn file_crc(&self, dev: &mut impl Disk, scratch: &mut [u8], index: usize) -> Result<u32, Error> {
        let mut crc = !0u32;
        let entry = self.entries.get(index);
        let mut left = entry.size;
        for block in runs_of(&self.entries, index, self.block_size).flat_map(|(first, count)| first..first + count) {
            dev.read(block, scratch)?;
            let take = left.min(self.block_size as u64) as usize;
            if take == 0 { return Err(Error::Corrupt); }
            crc = crc32_update(crc, &scratch[..entry.checked(left, self.block_size)]);
            left -= take as u64;
        }
        if left != 0 { return Err(Error::Corrupt); }
        Ok(!crc)
    }

    /// The runs of files that are open (ADR-0532).
    #[cfg(any(test, wolfos_desktop))]
    fn held_runs(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        self.holds.iter().flat_map(parts::Hold::runs)
    }
    #[cfg(all(wolffs_writer, not(any(test, wolfos_desktop))))]
    fn held_runs(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        core::iter::empty()
    }

    /// Every run in use or kept from use but those of files: the committed
    /// directory's, those of slots a change has set since, what is held, and
    /// `avoid`.
    #[cfg(any(test, wolffs_writer))]
    fn taken<'t>(&'t self, avoid: &'t [(u64, u64)], before: &'t Before) -> impl Iterator<Item = (u64, u64)> + 't {
        self.own_runs()
            .chain(before.runs())
            .chain(self.held_runs())
            .chain(avoid.iter().copied().filter(|run| run.1 != 0))
    }

    /// The first run of blocks at or after `from` that neither this state nor
    /// `other`, another of the same volume, uses.
    #[cfg(any(test, wolfos_desktop))]
    pub fn next_free(&self, other: Option<&Self>, from: u64) -> Option<(u64, u64)> {
        let nothing = Before::new();
        let mut from = from;
        loop {
            let (first, count) = self.gap(from, || self.taken(&[], &nothing))?;
            let Some(other) = other else { return Some((first, count)) };
            let (also, length) = other.gap(first, || other.own_runs())?;
            if also < first + count {
                return Some((also, length.min(first + count - also)));
            }
            from = also;
        }
    }

    /// Whether `[first, first + count)` is free in the committed state.
    #[cfg(test)]
    fn run_free(&self, first: u64, count: u64) -> bool {
        self.gap(first, || self.taken(&[], &Before::new()).collect::<std::vec::Vec<_>>().into_iter())
            .is_some_and(|(free, length)| free == first && length >= count)
    }

    /// The lowest free run of `count` blocks, clear of every run in `avoid`.
    #[cfg(any(test, wolffs_writer))]
    fn allocate(&self, count: u64, avoid: &[(u64, u64)]) -> Option<u64> {
        self.allocate_beside(count, avoid, &Before::new())
    }

    #[cfg(any(test, wolffs_writer))]
    fn allocate_beside(&self, count: u64, avoid: &[(u64, u64)], before: &Before) -> Option<u64> {
        let mut from = SLOTS;
        loop {
            let (first, length) = self.gap(from, || self.taken(avoid, before))?;
            if length >= count {
                return Some(first);
            }
            from = first + length;
        }
    }

    /// The longest free run clear of `keep`, the lowest of equals.
    #[cfg(any(test, wolfos_desktop))]
    fn longest_free(&self, keep: (u64, u64)) -> Option<(u64, u64)> {
        let (nothing, keep) = (Before::new(), [keep]);
        let (mut best, mut from) = (None, SLOTS);
        while let Some((first, length)) = self.gap(from, || self.taken(&keep, &nothing)) {
            if best.is_none_or(|(_, longest)| length > longest) {
                best = Some((first, length));
            }
            from = first + length;
        }
        best
    }

    /// Where `count` blocks of a new file go, clear of `keep` (a run kept
    /// for the directory, or an empty one): one run where one is free, as
    /// before ADR-0210; otherwise the longest free runs, each taken whole
    /// but the last, in at most `MAX_RUNS` runs. The number of runs is
    /// returned.
    #[cfg(any(test, wolffs_writer))]
    fn place(&self, count: u64, keep: (u64, u64), runs: &mut [(u64, u64); MAX_RUNS]) -> Result<usize, Error> {
        if count == 0 {
            return Ok(0);
        }
        if let Some(first) = self.allocate(count, &[keep]) {
            runs[0] = (first, count);
            return Ok(1);
        }
        if self.free_blocks() < count + keep.1 {
            return Err(Error::NoSpace);
        }
        // The longest there are, the lowest of equals first, in one look
        // through all of them.
        let (nothing, keep) = (Before::new(), [keep]);
        let (mut found, mut from) = (0, SLOTS);
        while let Some(run) = self.gap(from, || self.taken(&keep, &nothing)) {
            let at = runs[..found].partition_point(|better| better.1 >= run.1);
            if at < MAX_RUNS {
                found = (found + 1).min(MAX_RUNS);
                runs[at..found].rotate_right(1);
                runs[at] = run;
            }
            from = run.0 + run.1;
        }
        let mut left = count;
        for (taken, run) in runs[..found].iter_mut().enumerate() {
            run.1 = run.1.min(left);
            left -= run.1;
            if left == 0 {
                return Ok(taken + 1);
            }
        }
        Err(if found == MAX_RUNS { Error::TooFragmented } else { Error::NoSpace })
    }

    /// Write the directory, as a change left it, to the `count` blocks from
    /// `block`, then commit it with a new superblock in the other slot. If
    /// that fails the caller puts the entries back.
    #[cfg(any(test, wolffs_writer))]
    fn commit(
        &mut self,
        dev: &mut impl Disk,
        scratch: &mut [u8],
        block: u64,
        count: u64,
        clean: bool,
    ) -> Result<(), Error> {
        if self.previous {
            return Err(Error::ReadOnly);
        }
        if self.generation == u64::MAX {
            return Err(Error::GenerationExhausted);
        }
        // An older kernel reads only the slots it understands. If the
        // committed slot is one it reads and this commit is not (a longer
        // directory for a kernel from before ADR-0205, a directory entry or
        // an extent record for one from before ADR-0209), it would mount the committed state from
        // the other slot once this commit lands, and later commit over the
        // newest one. Seal the volume first (ADR-0209): write the committed
        // state again, one generation on and marked `TREE`, into the other
        // slot. Neither kernel reads that copy, and it names the same
        // directory, so a power cut at any write leaves an older kernel
        // either the committed state or nothing, never an old one.
        //
        // A kernel from ADR-0209 to ADR-0219 reads at most `NARROW_FILES`
        // entries, so it refuses a directory longer than that by its length
        // alone; when this commit is the first such, the seal also carries
        // `WIDE`, which that kernel reads as an impossible length
        // (ADR-0220). Kernels before ADR-0209 skip `WIDE` slots too. `LONG`
        // does the same for kernels that read `MIDDLE_FILES` (ADR-0440).
        let tree = needs_tree(&self.entries);
        let narrow = narrow_directory_blocks(self.block_size);
        let middle = blocks_of_entries(MIDDLE_FILES, self.block_size);
        // Nor do those from before ADR-0535 know pages; `MANY` tells them all.
        let paged = self.wants_pages();
        let many = paged && !self.paged && !self.many;
        let span = if paged { middle + 1 } else { count };
        let long = !self.long && !self.paged && self.directory_blocks <= middle && span > middle;
        let narrow_reads_committed = !self.wide && !self.long && !self.paged && self.directory_blocks <= narrow;
        let older_reads_committed = !self.tree && narrow_reads_committed;
        let older_reads_new = !tree && span <= narrow && (count == 1 || self.directory_blocks > 1);
        let wide = narrow_reads_committed && span > narrow;
        // Every kernel before ADR-0516 refuses `DATED`, whatever else is set.
        let entry = |raw: &&[u8; ENTRY_BYTES]| Entry::kind_of(*raw) < 2;
        let dated = self.entries.raw().iter().filter(entry).any(|raw| u32_at(raw, 52) != 0);
        // And every one before ADR-0534 `SEALED`.
        let sealed = self.entries.raw().iter().any(|raw| Entry::tag_of(raw) != 0);
        // And every one before ADR-0557 `SPLIT`.
        let split = self.split;
        // And every one before ADR-0564 `SPELLED`.
        let spelled = self.spelled;
        let refused = self.dated || self.sealed || self.many || self.paged || self.told_split || self.told_spelled;
        if (older_reads_committed && !older_reads_new && !refused) || wide || long || many || (dated && !self.dated) || (sealed && !self.sealed) || (split && !self.told_split) || (spelled && !self.told_spelled) {
            if self.generation == u64::MAX - 1 {
                return Err(Error::GenerationExhausted);
            }
            Super {
                generation: self.generation + 1,
                block_size: self.block_size as u32,
                blocks: self.blocks,
                directory: self.directory,
                directory_blocks: self.directory_blocks,
                directory_crc: self.directory_crc,
                files: self.files,
                tree: true,
                wide,
                long,
                clean: false,
                dated: dated || self.dated,
                sealed: sealed || self.sealed,
                many: many || self.many,
                paged: self.paged,
                split: split || self.told_split,
                spelled: spelled || self.told_spelled,
            }
            .encode(scratch);
            let other = 1 - self.slot;
            if dev.write(other, scratch).is_err() || dev.flush().is_err() {
                self.stale = true;
                return Err(Error::Remount);
            }
            self.generation += 1;
            self.slot = other;
            self.tree = true;
            self.wide = wide;
            self.long = long;
            self.dated |= dated;
            self.sealed |= sealed;
            self.many |= many;
            self.told_split |= split;
            self.told_spelled |= spelled;
        }
        let generation = self.generation + 1;
        let mut pages = self.pages;
        let (block, count, directory_crc, files) = if paged {
            self.write_pages(dev, scratch, block, &mut pages)?
        } else {
            let (crc, files) = self.encode_directory(scratch, count, &mut |index, bytes| dev.write(block + index, bytes))?;
            (block, count, crc, files)
        };
        // The data and the directory must be on the medium before any
        // superblock names them.
        dev.flush()?;
        let slot = 1 - self.slot;
        Super {
            generation,
            block_size: self.block_size as u32,
            blocks: self.blocks,
            directory: block,
            directory_blocks: count,
            directory_crc,
            files,
            tree,
            wide: false,
            long: false,
            clean,
            dated,
            sealed,
            many: false,
            paged,
            split,
            spelled,
        }
        .encode(scratch);
        if dev.write(slot, scratch).is_err() || dev.flush().is_err() {
            self.stale = true;
            return Err(Error::Remount);
        }
        self.generation = generation;
        self.slot = slot;
        self.directory = block;
        self.directory_blocks = count;
        self.directory_crc = directory_crc;
        self.files = files;
        self.tree = tree;
        self.wide = false;
        self.long = false;
        self.dated = dated;
        self.sealed = sealed;
        (self.many, self.paged, self.pages, self.told_split, self.told_spelled) = (false, paged, pages, split, spelled);
        self.changed = [0; MAX_PAGES / 64];
        #[cfg(any(test, wolfos_desktop))]
        {
            self.clean = clean;
        }
        Ok(())
    }

    /// Commit `entries` in place of the directory, as tests that write what
    /// no change would do.
    #[cfg(test)]
    fn commit_table(
        &mut self,
        dev: &mut impl Disk,
        scratch: &mut [u8],
        entries: &Table<FILES>,
        block: u64,
        count: u64,
    ) -> Result<(), Error> {
        let committed = core::mem::replace(&mut self.entries, *entries);
        let done = self.commit(dev, scratch, block, count, false);
        if done.is_err() {
            self.entries = committed;
        }
        self.index_runs();
        done
    }

    /// Encode the first `count` blocks of the directory one at a time into
    /// `scratch`, passing each to `out`; their CRC and the used entries are
    /// returned.
    #[cfg(any(test, wolffs_writer))]
    fn encode_directory(
        &self,
        scratch: &mut [u8],
        count: u64,
        out: &mut dyn FnMut(u64, &[u8]) -> Result<(), IoError>,
    ) -> Result<(u32, u32), Error> {
        let mut files = 0u32;
        let mut crc = !0u32;
        for (index, chunk) in self
            .entries
            .0
            .chunks(per_block(self.block_size))
            .take(count as usize)
            .enumerate()
        {
            scratch.fill(0);
            for (slot, raw) in chunk.iter().enumerate() {
                scratch[slot * ENTRY_BYTES..(slot + 1) * ENTRY_BYTES].copy_from_slice(raw);
                files += u32::from(occupied(raw));
            }
            crc = crc32_update(crc, scratch);
            out(index as u64, scratch)?;
        }
        Ok((!crc, files))
    }

    /// Refuse a change to a volume that lost track of its committed state
    /// or was mounted from its previous generation, or with a scratch
    /// block of the wrong size. Every change starts here, before it
    /// writes a block (ADR-0303).
    #[cfg(any(test, wolffs_writer))]
    fn usable(&self, scratch: &[u8]) -> Result<(), Error> {
        if self.stale {
            return Err(Error::Remount);
        }
        if self.previous {
            return Err(Error::ReadOnly);
        }
        if scratch.len() != self.block_size {
            return Err(Error::Geometry);
        }
        Ok(())
    }

    /// Make one change: `edit` sets directory slots and says where the new
    /// directory goes, or leaves that to be found; then it is committed.
    /// Whatever fails, the slots are put back.
    #[cfg(any(test, wolffs_writer))]
    fn change<D: Disk>(
        &mut self,
        dev: &mut D,
        scratch: &mut [u8],
        edit: impl FnOnce(&mut Self, &mut Before, &mut D, &mut [u8]) -> Result<Option<(u64, u64)>, Error>,
    ) -> Result<(), Error> {
        self.change_to(dev, scratch, false, edit)
    }

    /// Say on the medium that the volume was closed: whoever mounts it next
    /// knows that nothing was cut short (ADR-0483). The next change takes that
    /// back. Nothing is written if it says so already.
    #[cfg(any(test, wolfos_desktop))]
    pub fn close(&mut self, dev: &mut impl Disk, scratch: &mut [u8]) -> Result<(), Error> {
        if self.clean {
            return Ok(());
        }
        self.change_to(dev, scratch, true, |_, _, _, _| Ok(None))
    }

    /// Whether it was closed after its last change. A new volume is not.
    #[cfg(any(test, wolfos_desktop))]
    pub const fn closed(&self) -> bool {
        self.clean
    }

    /// `change`, after which the volume is `clean`.
    #[cfg(any(test, wolffs_writer))]
    fn change_to<D: Disk>(
        &mut self,
        dev: &mut D,
        scratch: &mut [u8],
        clean: bool,
        edit: impl FnOnce(&mut Self, &mut Before, &mut D, &mut [u8]) -> Result<Option<(u64, u64)>, Error>,
    ) -> Result<(), Error> {
        self.usable(scratch)?;
        let mut before = Before::new();
        let done = edit(self, &mut before, dev, scratch).and_then(|place| {
            let (block, count) = match place {
                Some(place) => place,
                None => {
                    let count = self.directory_needs();
                    (self.allocate_beside(count, &[], &before).ok_or(Error::NoSpace)?, count)
                }
            };
            // Never one that no kernel would mount.
            if !self.files_apart() {
                return Err(Error::Corrupt);
            }
            self.commit(dev, scratch, block, count, clean)
        });
        if done.is_err() {
            before.restore(self);
        }
        done
    }

    #[cfg(any(test, wolffs_writer))]
    fn edit<'e>(&'e mut self, before: &'e mut Before) -> Edit<'e, FILES> {
        Edit { volume: self, before }
    }

    /// Put `file`, new or in place of what is at `path`, into the directory
    /// and find room for its contents and the directory. For `change`.
    #[cfg(any(test, wolffs_writer))]
    fn place_file(
        &mut self,
        before: &mut Before,
        path: &str,
        size: u64,
        crc: u32,
    ) -> Result<Placed, Error> {
        let (parent, name) = resolve(&self.entries, self.root, path)?;
        if self.generation == u64::MAX {
            return Err(Error::GenerationExhausted);
        }
        self.deepens(path);
        let index = match lookup(&self.entries, self.root, parent, name) {
            Some(index) if self.entries.get(index).dir => return Err(Error::IsADirectory),
            Some(index) => index,
            None => self.entries.free_slot()?,
        };
        let file = Entry { size, crc, date: self.date_now(), ..self.new_entry(name, parent)? };
        let count = blocks_for(size, self.block_size);
        let mut runs = [(0u64, 0u64); MAX_RUNS];
        let mut taken = self.place(count, (0, 0), &mut runs)?;
        // A replaced file's records go with it; its blocks stay committed,
        // so `allocate_beside` keeps clear of them.
        clear_records(&mut self.edit(before), index);
        put_file(&mut self.edit(before), index, file, &runs[..taken])?;
        let mut directory_count = self.directory_needs();
        let mut directory = self.allocate_beside(directory_count, &[], before);
        if directory.is_none() && taken != 0 {
            // The runs took the room the directory needed: keep a run for it
            // first, then place the file around it. With fewer records the
            // directory may need less of that run, never more.
            before.restore(self);
            let keep = self.allocate(directory_count, &[]).ok_or(Error::NoSpace)?;
            taken = self.place(count, (keep, directory_count), &mut runs)?;
            clear_records(&mut self.edit(before), index);
            put_file(&mut self.edit(before), index, file, &runs[..taken])?;
            let needed = self.directory_needs();
            if needed <= directory_count {
                directory = Some(keep);
                directory_count = needed;
            }
        }
        Ok(Placed {
            #[cfg(any(test, wolfos_desktop))]
            index,
            #[cfg(any(test, wolfos_desktop))]
            tag: file.tag,
            runs, taken, directory: (directory.ok_or(Error::NoSpace)?, directory_count),
        })
    }

    /// Something is made at `path`: older kernels may not read as many names.
    #[cfg(any(test, wolffs_writer))]
    fn deepens(&mut self, path: &str) {
        self.spelled |= usize::from(self.root.depth) + path.split('/').count() > FEW_NAMES;
    }

    #[cfg(any(test, wolfos_desktop))]
    fn new_entry(&self, name: &str, parent: u16) -> Result<Entry, Error> {
        seal::new_entry(&self.entries, self.root, name, parent)
    }
    #[cfg(all(wolffs_writer, not(any(test, wolfos_desktop))))]
    fn new_entry(&self, name: &str, parent: u16) -> Result<Entry, Error> {
        Ok(named(name, parent))
    }

    /// The checksum of what was written of a file that `place_file` placed.
    #[cfg(any(test, wolfos_desktop))]
    fn set_crc(&mut self, index: usize, crc: u32) {
        self.entries.0[index][56..60].copy_from_slice(&crc.to_le_bytes());
    }

    /// What is written from now on gets this date, in seconds since 1970;
    /// None writes none.
    #[cfg(any(test, wolfos_desktop))]
    pub fn date_changes(&mut self, unix: Option<u64>) {
        self.date = unix.and_then(|unix| u32::try_from(unix.checked_sub(DATES_FROM)?).ok()).unwrap_or(0);
    }

    /// A volume whose files could need the upper half of a count has none.
    #[cfg(any(test, wolffs_writer))]
    fn date_now(&self) -> u32 {
        if self.blocks >> 32 == 0 { self.date } else { 0 }
    }

    /// Create the file at `path`, or replace its contents, in one
    /// transaction. Every directory on the path must exist.
    #[cfg(any(test, wolffs_writer))]
    pub fn write(
        &mut self,
        dev: &mut impl Disk,
        scratch: &mut [u8],
        path: &str,
        data: &[u8],
    ) -> Result<(), Error> {
        self.change(dev, scratch, |volume, before, dev, scratch| {
            let placed = volume.place_file(before, path, data.len() as u64, crc32(data))?;
            #[cfg(any(test, wolfos_desktop))]
            let cipher = volume.root.opens(placed.tag)?;
            #[cfg(any(test, wolfos_desktop))]
            let mut crc = !0;
            for (chunk, lba) in data.chunks(volume.block_size).zip(placed.blocks()) {
                scratch.fill(0);
                scratch[..chunk.len()].copy_from_slice(chunk);
                #[cfg(any(test, wolfos_desktop))]
                if let Some(cipher) = cipher {
                    cipher.block(lba, scratch, true);
                    crc = crc32_update(crc, scratch);
                }
                dev.write(lba, scratch)?;
            }
            #[cfg(any(test, wolfos_desktop))]
            if cipher.is_some() {
                volume.set_crc(placed.index, !crc);
            }
            Ok(Some(placed.directory))
        })
    }

    /// Copy the file at `from` to the new file at `to` in one transaction,
    /// a block at a time, so it may be of any size (ADR-0440). Contents
    /// that do not match their checksum are not committed under a new name.
    #[cfg(any(test, wolfos_desktop))]
    pub fn copy(&mut self, dev: &mut impl Disk, scratch: &mut [u8], from: &str, to: &str) -> Result<(), Error> {
        self.change(dev, scratch, |volume, before, dev, scratch| {
            let source = volume.find(from).ok_or(Error::NotFound)?;
            if source.dir {
                return Err(Error::IsADirectory);
            }
            if volume.find(to).is_some() {
                return Err(Error::AlreadyExists);
            }
            let placed = volume.place_file(before, to, source.size, source.crc)?;
            // The source's slot is not one this change set.
            let (parent, name) = resolve(&volume.entries, volume.root, from)?;
            let index = lookup(&volume.entries, volume.root, parent, name).ok_or(Error::NotFound)?;
            let old = runs_of(&volume.entries, index, volume.block_size).flat_map(|(first, count)| first..first + count);
            let (opens, seals) = (volume.root.opens(source.tag)?, volume.root.opens(placed.tag)?);
            // What is as it was has the checksum it had.
            let turned = opens.is_some() || seals.is_some();
            let (mut crc, mut sealed, mut left) = (!0u32, !0u32, source.size);
            for (old, new) in old.zip(placed.blocks()) {
                dev.read(old, scratch)?;
                crc = crc32_update(crc, &scratch[..source.checked(left, volume.block_size)]);
                if let Some(cipher) = opens {
                    cipher.block(old, scratch, false);
                }
                let take = left.min(volume.block_size as u64) as usize;
                scratch[take..].fill(0);
                if let Some(cipher) = seals {
                    cipher.block(new, scratch, true);
                }
                if turned {
                    // As `write` would have it.
                    sealed = crc32_update(sealed, &scratch[..if seals.is_some() { volume.block_size } else { take }]);
                }
                dev.write(new, scratch)?;
                left -= take as u64;
            }
            if left != 0 || !crc != source.crc {
                return Err(Error::Corrupt);
            }
            if turned {
                volume.set_crc(placed.index, !sealed);
            }
            Ok(Some(placed.directory))
        })
    }

    /// Create an empty directory at `path` in one transaction (ADR-0209).
    /// Its parent must exist and nothing may already have its name. The
    /// first directory on a volume makes it one that kernels from before
    /// ADR-0209 refuse to mount.
    #[cfg(any(test, wolffs_writer))]
    pub fn mkdir(&mut self, dev: &mut impl Disk, scratch: &mut [u8], path: &str) -> Result<(), Error> {
        self.change(dev, scratch, |volume, before, _, _| {
            let (parent, name) = resolve(&volume.entries, volume.root, path)?;
            if lookup(&volume.entries, volume.root, parent, name).is_some() {
                return Err(Error::AlreadyExists);
            }
            let index = volume.entries.free_slot()?;
            let id = free_id(&volume.entries).ok_or(Error::DirectoryFull)?;
            let directory = Entry { first: u64::from(id), dir: true, date: volume.date_now(), ..volume.new_entry(name, parent)? };
            volume.deepens(path);
            names::put(&mut volume.edit(before), index, &directory)?;
            Ok(None)
        })
    }

    /// Remove the file or empty directory at `path` in one transaction.
    #[cfg(any(test, wolffs_writer))]
    pub fn remove(&mut self, dev: &mut impl Disk, scratch: &mut [u8], path: &str) -> Result<(), Error> {
        self.change(dev, scratch, |volume, before, _, _| {
            let (parent, name) = resolve(&volume.entries, volume.root, path)?;
            let index = lookup(&volume.entries, volume.root, parent, name).ok_or(Error::NotFound)?;
            if let Some(id) = volume.entries.get(index).id()
                && volume.children(id).next().is_some()
            {
                return Err(Error::NotEmpty);
            }
            let mut edit = volume.edit(before);
            edit.set(index, &Entry::EMPTY);
            clear_records(&mut edit, index);
            Ok(None)
        })
    }

    /// Move the file or directory at `from` to `to` in one transaction,
    /// within or between directories (ADR-0206, ADR-0209). A file replaces
    /// a file already at `to`, and a directory an empty directory; a file
    /// never replaces a directory, nor a directory a file. A directory
    /// cannot move below itself, and keeps its id, so everything in it
    /// moves with it. Only the directory changes: no file's blocks are
    /// written, and a replaced file's blocks become free once the change
    /// commits. Power lost before that leaves both paths as they were.
    /// Moving an entry to its own path writes nothing.
    #[cfg(any(test, wolffs_writer))]
    pub fn rename(
        &mut self,
        dev: &mut impl Disk,
        scratch: &mut [u8],
        from: &str,
        to: &str,
    ) -> Result<(), Error> {
        self.usable(scratch)?;
        if self.find(from).is_some() && resolve(&self.entries, self.root, from) == resolve(&self.entries, self.root, to) {
            return Ok(());
        }
        self.change(dev, scratch, |volume, before, _, _| volume.move_entry(before, from, to).map(|()| None))
    }

    /// How `entry` is called once it is `name` in `parent`. A folder is
    /// sealed as what is made there; contents stay as they are.
    #[cfg(any(test, wolfos_desktop))]
    fn moved_entry(&self, entry: &Entry, name: &str, parent: u16) -> Result<Entry, Error> {
        // Another person's name can't be read, and so not written elsewhere.
        self.root.opens(entry.tag)?;
        if entry.dir { self.new_entry(name, parent) } else { seal::entry_for(&self.entries, self.root, entry.tag, name, parent) }
    }
    #[cfg(all(wolffs_writer, not(any(test, wolfos_desktop))))]
    fn moved_entry(&self, _entry: &Entry, name: &str, parent: u16) -> Result<Entry, Error> {
        self.new_entry(name, parent)
    }

    /// How many names lie below `entries[index]` down to the deepest entry
    /// there, and how many bytes down to the end of the longest path. Only for a
    /// tree `consistent` accepts.
    #[cfg(any(test, wolffs_writer))]
    fn below(&self, index: usize) -> Result<(usize, usize), Error> {
        let raw = self.entries.raw();
        // The folders on the way down, how far each was looked through, and the
        // bytes that lead to it. A stack of its own: one call in another for each
        // of so many would take more than there is.
        let mut way = [([0u8; 2], 0, 0); MAX_DEPTH];
        let Some(id) = Entry::parse(&raw[index]).id() else { return Ok((0, 0)) };
        (way[0].0, way[0].1) = (id.to_le_bytes(), 0);
        let (mut at, mut levels, mut longest) = (0, 0, 0);
        loop {
            let (id, from, bytes) = way[at];
            let child = raw[from..].iter().position(|raw| Entry::kind_of(raw) < 2 && raw[60..62] == id && occupied(raw));
            let Some(child) = child.map(|child| from + child) else {
                let Some(up) = at.checked_sub(1) else { return Ok((levels, longest)) };
                at = up;
                continue;
            };
            way[at].1 = child + 1;
            let entry = Entry::parse(&raw[child]);
            let bytes = bytes + 1 + self.opened(entry).name().len();
            (levels, longest) = (levels.max(at + 1), longest.max(bytes));
            if let Some(id) = entry.id() {
                at += 1;
                *way.get_mut(at).ok_or(Error::Corrupt)? = (id.to_le_bytes(), 0, bytes);
            }
        }
    }

    #[cfg(any(test, wolffs_writer))]
    fn move_entry(&mut self, before: &mut Before, from: &str, to: &str) -> Result<(), Error> {
        let (from_parent, from_name) = resolve(&self.entries, self.root, from)?;
        let source = lookup(&self.entries, self.root, from_parent, from_name).ok_or(Error::NotFound)?;
        let (parent, name) = resolve(&self.entries, self.root, to)?;
        let moving = self.entries.get(source).id();
        if let Some(id) = moving {
            let mut above = parent;
            while above != 0 {
                if above == id {
                    return Err(Error::IntoItself);
                }
                above = self.entries.get(directory_index(&self.entries, above).ok_or(Error::Corrupt)?).parent;
            }
        }
        if let Some(target) = lookup(&self.entries, self.root, parent, name) {
            match (moving, self.entries.get(target).id()) {
                (None, Some(_)) => return Err(Error::IsADirectory),
                (Some(_), None) => return Err(Error::NotADirectory),
                (Some(_), Some(id)) if self.children(id).next().is_some() => {
                    return Err(Error::NotEmpty);
                }
                _ => {
                    let mut edit = self.edit(before);
                    edit.set(target, &Entry::EMPTY);
                    clear_records(&mut edit, target);
                }
            }
        }
        // The names above it, and everything that moves with the entry.
        let (mut above, mut bytes, mut up) = (0, 0, parent);
        while up != 0 {
            let folder = self.entries.get(directory_index(&self.entries, up).ok_or(Error::Corrupt)?);
            (above, bytes, up) = (above + 1, bytes + self.opened(folder).name().len() + 1, folder.parent);
        }
        let (levels, longest) = self.below(source)?;
        if above + 1 + levels > MAX_DEPTH || bytes + name.len() + longest > PATH_BYTES {
            return Err(Error::TooDeep);
        }
        self.spelled |= above + 1 + levels > FEW_NAMES;
        let entry = self.entries.get(source);
        let moved = self.moved_entry(&entry, name, parent)?;
        let mut edit = self.edit(before);
        names::clear(&mut edit, source);
        names::put(&mut edit, source, &Entry { name: moved.name, name_len: moved.name_len, tag: moved.tag, parent, ..entry })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BS: usize = 512;

    #[derive(Clone)]
    pub(super) struct Mem {
        pub(super) bytes: Vec<u8>,
        size: usize,
        /// Writes that may still complete; the next one is torn and every
        /// later one fails.
        pub(super) writes_left: Option<usize>,
        tear: Tear,
        pub(super) writes: Vec<u64>,
        pub(super) fail_read: Option<u64>,
        /// Writes since the last flush, with each block's earlier contents:
        /// any of them may be lost at a power cut.
        pub(super) pending: Vec<(u64, Vec<u8>)>,
        flushes: usize,
    }

    impl Mem {
        pub(super) fn new(blocks: u64, size: usize) -> Self {
            Self {
                bytes: vec![0; blocks as usize * size],
                size,
                writes_left: None,
                tear: Tear::FirstHalf,
                writes: Vec::new(),
                fail_read: None,
                pending: Vec::new(),
                flushes: 0,
            }
        }
        fn block(&mut self, lba: u64) -> &mut [u8] {
            let at = lba as usize * self.size;
            &mut self.bytes[at..at + self.size]
        }
    }

    impl Disk for Mem {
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
            block.copy_from_slice(self.block(lba));
            Ok(())
        }
        fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
            assert!(lba < self.blocks() && block.len() == self.size);
            match self.writes_left {
                Some(0) => {
                    // The power goes during this write.
                    let old = self.block(lba).to_vec();
                    self.pending.push((lba, old));
                    let half = self.size / 2;
                    match self.tear {
                        Tear::Nothing => {}
                        Tear::FirstHalf => self.block(lba)[..half].copy_from_slice(&block[..half]),
                        Tear::SecondHalf => self.block(lba)[half..].copy_from_slice(&block[half..]),
                        Tear::Garbage => self.block(lba).fill(0xa5),
                        Tear::Whole => self.block(lba).copy_from_slice(block),
                    }
                    self.writes_left = None;
                    self.fail_read = Some(u64::MAX);
                    return Err(IoError);
                }
                Some(n) => self.writes_left = Some(n - 1),
                None if self.fail_read == Some(u64::MAX) => return Err(IoError),
                None => {}
            }
            self.writes.push(lba);
            let old = self.block(lba).to_vec();
            self.pending.push((lba, old));
            self.block(lba).copy_from_slice(block);
            Ok(())
        }
        fn flush(&mut self) -> Result<(), IoError> {
            if self.fail_read == Some(u64::MAX) {
                return Err(IoError);
            }
            self.pending.clear();
            self.flushes += 1;
            Ok(())
        }
    }

    impl Mem {
        /// After a power cut: the same bytes, working again.
        fn restarted(&self) -> Self {
            Self {
                bytes: self.bytes.clone(),
                size: self.size,
                writes_left: None,
                tear: self.tear,
                writes: Vec::new(),
                fail_read: None,
                pending: Vec::new(),
                flushes: 0,
            }
        }

        /// Every disk the power cut may have left: each subset of the
        /// unflushed writes lost.
        pub(super) fn outcomes(&self) -> Vec<Self> {
            let lbas: Vec<u64> = self.pending.iter().map(|(lba, _)| *lba).collect();
            assert!(
                lbas.iter().enumerate().all(|(i, a)| !lbas[i + 1..].contains(a)),
                "a block written twice between flushes: {lbas:?}"
            );
            assert!(self.pending.len() <= 12, "{}", self.pending.len());
            (0u32..1 << self.pending.len())
                .map(|lost| {
                    let mut disk = self.restarted();
                    for (bit, (lba, old)) in self.pending.iter().enumerate() {
                        if lost & (1 << bit) != 0 {
                            disk.block(*lba).copy_from_slice(old);
                        }
                    }
                    disk
                })
                .collect()
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum Tear {
        /// Nothing of the interrupted write lands.
        Nothing,
        FirstHalf,
        SecondHalf,
        Garbage,
        /// The write lands whole but the power goes before it is flushed.
        Whole,
    }

    pub(super) fn fresh(blocks: u64) -> (Mem, Volume, Vec<u8>) {
        let mut dev = Mem::new(blocks, BS);
        let mut scratch = vec![0u8; BS];
        format(&mut dev, &mut scratch).unwrap();
        let volume = Volume::mount(&mut dev, &mut scratch).unwrap();
        (dev, volume, scratch)
    }

    #[test]
    fn the_checksum_is_the_one_everybody_uses() {
        assert_eq!((crc32(b"123456789"), crc32(b"")), (0xcbf4_3926, 0));
    }

    #[test]
    fn the_next_free_run_is_free_in_both_states_and_none_is_left_out() {
        let (mut dev, mut volume, mut scratch) = fresh(64);
        for name in ["a", "b", "c"] {
            volume.write(&mut dev, &mut scratch, name, &[7; 1000]).unwrap();
        }
        let other = Volume::mount(&mut dev, &mut scratch).unwrap();
        volume.remove(&mut dev, &mut scratch, "b").unwrap();
        for other in [None, Some(&other)] {
            let mut listed = [false; 64];
            let mut from = 0;
            while let Some((first, count)) = volume.next_free(other, from) {
                assert!(first >= from && count > 0);
                (first..first + count).for_each(|block| listed[block as usize] = true);
                from = first + count;
            }
            let free = |block| volume.run_free(block, 1) && other.is_none_or(|other| other.run_free(block, 1));
            assert!((0..64).all(|block| listed[block as usize] == free(block)));
            assert!(listed.contains(&true));
        }
    }

    #[test]
    fn stream_checks_empty_limit_and_data_changed_between_passes() {
        struct ChangeOnSecondRead {
            inner: Mem,
            target: u64,
            reads: usize,
        }

        impl Disk for ChangeOnSecondRead {
            fn block_size(&self) -> usize { self.inner.block_size() }
            fn blocks(&self) -> u64 { self.inner.blocks() }
            fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> {
                self.inner.read(lba, block)?;
                if lba == self.target {
                    self.reads += 1;
                    if self.reads == 2 { block[0] ^= 1; }
                }
                Ok(())
            }
            fn write(&mut self, _: u64, _: &[u8]) -> Result<(), IoError> {
                panic!("stream must not write")
            }
            fn flush(&mut self) -> Result<(), IoError> { panic!("stream must not flush") }
        }

        let (mut dev, mut volume, mut scratch) = fresh(32);
        volume.write(&mut dev, &mut scratch, "binary", b"abc").unwrap();
        volume.write(&mut dev, &mut scratch, "empty", b"").unwrap();
        let target = volume.find("binary").unwrap().first;
        let mut dev = ChangeOnSecondRead { inner: dev, target, reads: 0 };
        volume.stream_checked(&mut dev, &mut scratch, "empty", 0,
            |_, _| panic!("empty has no data")).unwrap();
        assert_eq!(volume.stream_checked(&mut dev, &mut scratch, "binary", 2,
            |_, _| panic!("over limit")), Err(Error::BufferTooSmall));
        assert_eq!(dev.reads, 0);
        let mut provisional = Vec::new();
        assert_eq!(volume.stream_checked(&mut dev, &mut scratch, "binary", 3,
            |offset, bytes| {
                assert_eq!(offset, 0);
                provisional.extend_from_slice(bytes);
            }), Err(Error::Corrupt));
        assert_eq!(dev.reads, 2);
        assert_eq!(provisional.as_slice(), b"`bc");
    }

    /// Every file and its contents, and every directory as its path with a
    /// trailing '/', sorted by path.
    pub(super) fn snapshot(dev: &mut Mem) -> Vec<(String, Vec<u8>)> {
        let mut scratch = vec![0u8; dev.size];
        let volume = Volume::mount(dev, &mut scratch).expect("mounts");
        snapshot_of(&volume, dev)
    }

    /// `snapshot` of a volume already mounted.
    fn snapshot_of<const FILES: usize>(volume: &VolumeOf<FILES>, dev: &mut Mem) -> Vec<(String, Vec<u8>)> {
        let mut scratch = vec![0u8; dev.size];
        let mut buf = [0u8; PATH_BYTES];
        let mut files: Vec<(String, Vec<u8>)> = volume
            .entries
            .iter()
            .filter(|e| e.used())
            .map(|e| volume.opened(e))
            .map(|e| (volume.path(&e, &mut buf).expect("path").to_string(), e.dir, e.size))
            .collect::<Vec<_>>()
            .into_iter()
            .map(|(path, dir, size)| {
                if dir {
                    return (format!("{path}/"), Vec::new());
                }
                let mut out = vec![0u8; size as usize];
                let n = volume.read(dev, &mut scratch, &path, &mut out).expect("reads");
                out.truncate(n);
                (path, out)
            })
            .collect();
        files.sort();
        files
    }

    pub(super) fn pattern(len: usize, seed: u8) -> Vec<u8> {
        (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
    }

    #[test]
    fn format_mount_write_read_remove() {
        let (mut dev, mut volume, mut scratch) = fresh(64);
        assert_eq!(volume.generation(), 1);
        assert_eq!(volume.files().count(), 0);
        assert_eq!(volume.free_blocks(), 64 - 3);
        let hello = b"Merhaba, WolfOS!".to_vec();
        volume.write(&mut dev, &mut scratch, "hello.txt", &hello).unwrap();
        let big = pattern(1300, 7);
        volume.write(&mut dev, &mut scratch, "big.bin", &big).unwrap();
        volume.write(&mut dev, &mut scratch, "empty", &[]).unwrap();
        assert_eq!(volume.free_blocks(), 64 - 3 - 1 - 3);
        assert_eq!(
            snapshot(&mut dev),
            vec![
                ("big.bin".into(), big.clone()),
                ("empty".into(), vec![]),
                ("hello.txt".into(), hello.clone())
            ]
        );
        // Replace, then remove.
        volume.write(&mut dev, &mut scratch, "hello.txt", b"bye").unwrap();
        volume.remove(&mut dev, &mut scratch, "big.bin").unwrap();
        assert_eq!(
            snapshot(&mut dev),
            vec![("empty".into(), vec![]), ("hello.txt".into(), b"bye".to_vec())]
        );
        assert_eq!(volume.generation(), 6);
        let again = Volume::mount(&mut dev, &mut scratch).unwrap();
        assert_eq!(again.generation(), 6);
        assert_eq!(again.free_blocks(), 64 - 3 - 1);
        assert_eq!(volume.remove(&mut dev, &mut scratch, "big.bin"), Err(Error::NotFound));
        let mut out = [0u8; 2];
        assert_eq!(
            volume.read(&mut dev, &mut scratch, "hello.txt", &mut out),
            Err(Error::BufferTooSmall)
        );
    }

    #[test]
    fn a_change_never_writes_over_committed_blocks() {
        let (mut dev, mut volume, mut scratch) = fresh(64);
        volume.write(&mut dev, &mut scratch, "a", &pattern(1000, 1)).unwrap();
        let committed: Vec<u64> = {
            let a = volume.find("a").unwrap();
            let mut blocks: Vec<u64> = (a.first..a.first + a.count).collect();
            blocks.push(volume.directory);
            blocks.push(volume.slot);
            blocks
        };
        dev.writes.clear();
        dev.flushes = 0;
        volume.write(&mut dev, &mut scratch, "a", &pattern(700, 2)).unwrap();
        // One flush before the superblock, one after it; nothing unflushed.
        assert_eq!(dev.flushes, 2);
        // No queue between it and the medium: nothing to wait for.
        assert_eq!((dev.settle(), dev.flushes), (Ok(()), 2));
        assert!(dev.pending.is_empty());
        assert!(dev.writes.iter().all(|lba| !committed.contains(lba)), "{:?}", dev.writes);
        // The superblock is written last, into the other slot.
        assert_eq!(dev.writes.last(), Some(&(1 - committed[committed.len() - 1])));
    }

    #[test]
    fn a_change_never_writes_over_any_block_of_a_committed_directory() {
        // Every change from a two-block directory, with files of every
        // size placed wherever the lowest free run falls.
        let (mut dev, mut volume, mut scratch) = fresh(40);
        for n in 0..9 {
            volume.write(&mut dev, &mut scratch, &format!("f{n}"), &[]).unwrap();
        }
        for (step, size) in [1usize, 600, 1, 1100, 0, 300].into_iter().enumerate() {
            assert_eq!(volume.directory_blocks, 2);
            let mut committed: Vec<u64> = (volume.directory..volume.directory + 2).collect();
            for e in volume.files() {
                committed.extend(e.first..e.first + e.count);
            }
            committed.push(volume.slot);
            dev.writes.clear();
            let name = format!("d{}", step % 3);
            volume.write(&mut dev, &mut scratch, &name, &pattern(size, step as u8)).unwrap();
            assert!(dev.writes.iter().all(|lba| !committed.contains(lba)), "step {step}: {:?}", dev.writes);
        }
    }

    /// Run `change` with the power cut at every write it makes, torn writes
    /// included; the volume must mount as exactly the old or the new state.
    pub(super) fn power_cut_everywhere(
        setup: impl Fn(&mut Mem, &mut Volume, &mut [u8]),
        change: impl Fn(&mut Mem, &mut Volume, &mut [u8]) -> Result<(), Error>,
    ) -> usize {
        let (mut dev, mut volume, mut scratch) = fresh(48);
        setup(&mut dev, &mut volume, &mut scratch);
        let before = snapshot(&mut dev);
        let mut done = dev.clone();
        let mut done_volume = Volume::mount(&mut done, &mut scratch).unwrap();
        done.writes.clear();
        change(&mut done, &mut done_volume, &mut scratch).unwrap();
        let writes = done.writes.len();
        let after = snapshot(&mut done);
        assert_ne!(before, after);
        let mut committed_by_torn_superblock = 0;
        for tear in [Tear::Nothing, Tear::FirstHalf, Tear::SecondHalf, Tear::Garbage, Tear::Whole] {
            for cut in 0..=writes {
                let mut dev = dev.clone();
                dev.tear = tear;
                let mut volume = Volume::mount(&mut dev, &mut scratch).unwrap();
                let generation = volume.generation();
                dev.writes_left = Some(cut);
                let result = change(&mut dev, &mut volume, &mut scratch);
                for mut back in dev.outcomes() {
                let state = snapshot(&mut back);
                let remounted = Volume::mount(&mut back, &mut scratch).unwrap();
                if cut + 1 < writes {
                    // Before the superblock: nothing changed anywhere.
                    assert_eq!(result, Err(Error::Io), "{tear:?} cut at {cut}");
                    assert_eq!(volume.generation(), generation);
                    assert_eq!(remounted.generation(), generation);
                    assert_eq!(state, before, "{tear:?} cut at {cut} of {writes}");
                } else if cut + 1 == writes {
                    // At the superblock: old or new, and the volume asks
                    // to be mounted again.
                    assert_eq!(result, Err(Error::Remount), "{tear:?}");
                    let mut out = [0u8; 4];
                    assert_eq!(volume.read(&mut back, &mut scratch, "x", &mut out), Err(Error::Remount));
                    if state == after {
                        assert_eq!(remounted.generation(), generation + 1);
                        committed_by_torn_superblock += 1;
                    } else {
                        assert_eq!(state, before, "{tear:?}");
                        assert_eq!(remounted.generation(), generation);
                    }
                } else {
                    assert_eq!(result, Ok(()));
                    assert_eq!(state, after);
                    assert_eq!(remounted.generation(), generation + 1);
                }
                }
            }
        }
        // Only an interrupted superblock write that carries the whole record
        // (all of it, or its first half) commits, and only if the cache did
        // not lose it; nothing, a second half or garbage never commits.
        assert_eq!(committed_by_torn_superblock, 2);
        writes
    }

    #[test]
    fn power_cut_at_every_write_of_a_create() {
        let writes = power_cut_everywhere(
            |_, _, _| {},
            |dev, v, s| v.write(dev, s, "new.txt", &pattern(1100, 3)),
        );
        // 3 data blocks, the directory, the superblock.
        assert_eq!(writes, 5);
    }

    #[test]
    fn power_cut_at_every_write_of_a_replace_and_a_remove() {
        let setup = |dev: &mut Mem, v: &mut Volume, s: &mut [u8]| {
            v.write(dev, s, "keep", &pattern(600, 9)).unwrap();
            v.write(dev, s, "doc", &pattern(900, 4)).unwrap();
        };
        assert_eq!(
            power_cut_everywhere(setup, |dev, v, s| v.write(dev, s, "doc", &pattern(1500, 5))),
            5
        );
        assert_eq!(
            power_cut_everywhere(setup, |dev, v, s| v.remove(dev, s, "doc")),
            2
        );
        assert_eq!(
            power_cut_everywhere(setup, |dev, v, s| v.write(dev, s, "doc", &[])),
            2
        );
    }

    #[test]
    fn corruption_is_reported_not_repaired() {
        let (mut dev, mut volume, mut scratch) = fresh(32);
        volume.write(&mut dev, &mut scratch, "f", &pattern(800, 1)).unwrap();
        let f = volume.find("f").unwrap();
        // A flipped data byte: the file read fails, the rest mounts.
        let mut bad = dev.clone();
        bad.block(f.first + 1)[5] ^= 1;
        let mounted = Volume::mount(&mut bad, &mut scratch).unwrap();
        let mut out = vec![0u8; 1024];
        assert_eq!(mounted.read(&mut bad, &mut scratch, "f", &mut out), Err(Error::Corrupt));
        // A flipped directory byte.
        let mut bad = dev.clone();
        bad.block(volume.directory)[33] ^= 1;
        assert_eq!(Volume::mount(&mut bad, &mut scratch).err(), Some(Error::Corrupt));
        // A flipped byte in the newest superblock: its CRC fails and the
        // other slot is taken. That is the previous commit, still whole,
        // because a change writes only blocks that the previous commit does
        // not use. The generation says it is the older state.
        volume.write(&mut dev, &mut scratch, "g", b"x").unwrap();
        let previous = snapshot(&mut dev);
        volume.write(&mut dev, &mut scratch, "h", b"y").unwrap();
        let mut bad = dev.clone();
        bad.block(volume.slot)[9] ^= 1;
        let older = Volume::mount(&mut bad, &mut scratch).unwrap();
        assert_eq!(older.generation(), volume.generation() - 1);
        assert_eq!(snapshot(&mut bad), previous);
        // Neither slot valid.
        let mut blank = Mem::new(32, BS);
        assert_eq!(Volume::mount(&mut blank, &mut scratch).err(), Some(Error::NotFormatted));
    }

    #[test]
    fn the_previous_generation_mounts_read_only_when_the_newest_directory_is_damaged() {
        let (mut dev, mut volume, mut scratch) = fresh(32);
        volume.write(&mut dev, &mut scratch, "g", &pattern(700, 2)).unwrap();
        let previous = snapshot(&mut dev);
        let previous_generation = volume.generation();
        volume.write(&mut dev, &mut scratch, "h", &pattern(900, 3)).unwrap();
        // Healthy: the newest mounts, the previous is the state before.
        let older = Volume::mount_previous(&mut dev, &mut scratch).unwrap();
        assert!(older.is_previous() && !volume.is_previous());
        assert_eq!(older.generation(), previous_generation);
        assert_eq!(older.find("h"), None);
        let mut out = vec![0u8; 1024];
        assert_eq!(older.read(&mut dev, &mut scratch, "g", &mut out), Ok(700));
        assert_eq!(&out[..700], &pattern(700, 2)[..]);
        // The newest directory damaged: mount refuses, the previous
        // generation still reads, whole, and verifies.
        let mut bad = dev.clone();
        bad.block(volume.directory)[33] ^= 1;
        assert_eq!(Volume::mount(&mut bad, &mut scratch).err(), Some(Error::Corrupt));
        let mut older = Volume::mount_previous(&mut bad, &mut scratch).unwrap();
        assert_eq!(snapshot_of(&older, &mut bad), previous);
        let mut failed = 0;
        older.verify(&mut bad, &mut scratch, |_, _| failed += 1).unwrap();
        assert_eq!(failed, 0);
        // Nothing changes through it, and no block is written.
        bad.writes.clear();
        assert_eq!(older.write(&mut bad, &mut scratch, "n", b"x"), Err(Error::ReadOnly));
        assert_eq!(older.mkdir(&mut bad, &mut scratch, "d"), Err(Error::ReadOnly));
        assert_eq!(older.remove(&mut bad, &mut scratch, "g"), Err(Error::ReadOnly));
        assert_eq!(older.rename(&mut bad, &mut scratch, "g", "k"), Err(Error::ReadOnly));
        assert!(bad.writes.is_empty());
    }

    #[test]
    fn the_previous_generation_needs_a_second_valid_slot() {
        let (mut dev, mut volume, mut scratch) = fresh(32);
        volume.write(&mut dev, &mut scratch, "a", &pattern(300, 1)).unwrap();
        let older = Volume::mount_previous(&mut dev, &mut scratch).unwrap();
        // Either slot made invalid leaves no previous generation; the
        // other one still mounts as the newest.
        for slot in 0..SLOTS {
            let mut one = dev.clone();
            one.block(slot)[9] ^= 1;
            assert_eq!(Volume::mount_previous(&mut one, &mut scratch).err(), Some(Error::NotFound), "{slot}");
            assert!(Volume::mount(&mut one, &mut scratch).is_ok(), "{slot}");
        }
        let mut blank = Mem::new(32, BS);
        assert_eq!(Volume::mount_previous(&mut blank, &mut scratch).err(), Some(Error::NotFormatted));
        // A previous directory that a later change has written over is
        // refused by its checksum, never taken for the previous state,
        // and the newest is untouched: a commit's directory never shares
        // a block with the one before it.
        assert_ne!(older.directory, volume.directory);
        let mut over = dev.clone();
        over.block(older.directory)[40] ^= 0xff;
        assert_eq!(Volume::mount_previous(&mut over, &mut scratch).err(), Some(Error::Corrupt));
        assert_eq!(snapshot(&mut over), snapshot(&mut dev));
        // Two slots with the same generation give no previous one.
        let mut twin = dev.clone();
        let newest = twin.block(volume.slot).to_vec();
        twin.block(1 - volume.slot).copy_from_slice(&newest);
        assert_eq!(Volume::mount_previous(&mut twin, &mut scratch).err(), Some(Error::Corrupt));
    }

    #[test]
    fn a_directory_that_breaks_the_rules_is_corrupt() {
        let (mut dev, mut volume, mut scratch) = fresh(32);
        volume.write(&mut dev, &mut scratch, "a", &pattern(600, 1)).unwrap();
        volume.write(&mut dev, &mut scratch, "b", &pattern(600, 2)).unwrap();
        // Rewrite the directory with b's extent moved onto a's, fixing the
        // checksums so only the rule can catch it.
        let tamper = |dev: &mut Mem, edit: &dyn Fn(&mut [Entry; MAX_FILES])| {
            let mut scratch = vec![0u8; BS];
            let mut volume = Volume::mount(dev, &mut scratch).unwrap();
            let mut entries = volume.entries.decoded();
            edit(&mut entries);
            let entries = Table::encoded(&entries);
            let block = volume.allocate(1, &[]).unwrap();
            volume.commit_table(dev, &mut scratch, &entries, block, 1).unwrap();
            Volume::mount(dev, &mut scratch).err()
        };
        let a = volume.find("a").unwrap();
        let mut bad = dev.clone();
        assert_eq!(
            tamper(&mut bad, &|e| e[1].first = a.first + 1),
            Some(Error::Corrupt)
        );
        // The same extent named twice, away from the directory block.
        let mut bad = dev.clone();
        assert_eq!(tamper(&mut bad, &|e| e[1].first = a.first), Some(Error::Corrupt));
        let mut bad = dev.clone();
        assert_eq!(tamper(&mut bad, &|e| e[1].count = 3), Some(Error::Corrupt));
        let mut bad = dev.clone();
        assert_eq!(tamper(&mut bad, &|e| e[1].first = 31), Some(Error::Corrupt));
        let mut bad = dev.clone();
        assert_eq!(tamper(&mut bad, &|e| e[1].name = e[0].name), Some(Error::Corrupt));
        let mut bad = dev.clone();
        assert_eq!(tamper(&mut bad, &|e| e[1].first = 0), Some(Error::Corrupt));
        let mut good = dev.clone();
        assert_eq!(tamper(&mut good, &|_| {}), None);
    }

    #[test]
    fn names_space_and_directory_limits() {
        let (mut dev, mut volume, mut scratch) = fresh(16);
        // A '/' only separates names (ADR-0209): an empty name around it is
        // as bad as any other.
        for bad in ["", "/a", "a/", "a//b", "/", "tab\t", "c\u{327}", "a\u{202e}", &"日本語".repeat(29), &"x".repeat(256)] {
            assert_eq!(volume.write(&mut dev, &mut scratch, bad, b"1"), Err(Error::BadName), "{bad:?}");
        }
        assert_eq!(volume.write(&mut dev, &mut scratch, "a/b", b"1"), Err(Error::NotFound));
        assert!(valid_name(&"x".repeat(255)) && valid_name(&"日本語".repeat(28)) && valid_name("ölçüm.txt") && valid_name("日本語日本語日本語日") && valid_name("مرحبا"));
        // 16 blocks: 2 slots, a directory, and 13 data blocks; a change
        // needs room for its new directory too.
        assert_eq!(
            volume.write(&mut dev, &mut scratch, "huge", &pattern(13 * BS, 1)),
            Err(Error::NoSpace)
        );
        volume.write(&mut dev, &mut scratch, "fits", &pattern(12 * BS, 1)).unwrap();
        assert_eq!(volume.free_blocks(), 1);
        // The replacement cannot fit beside the committed copy.
        assert_eq!(
            volume.write(&mut dev, &mut scratch, "fits", &pattern(12 * BS, 2)),
            Err(Error::NoSpace)
        );
        volume.remove(&mut dev, &mut scratch, "fits").unwrap();
        // One 512-byte directory block holds 8 entries; the ninth file
        // needs a two-block directory beside the committed one.
        for n in 0..8 {
            volume.write(&mut dev, &mut scratch, &format!("f{n}"), &[]).unwrap();
        }
        assert_eq!(volume.directory_blocks, 1);
        volume.write(&mut dev, &mut scratch, "f8", &[]).unwrap();
        assert_eq!(volume.directory_blocks, 2);
        // Replacing an existing name needs no new entry.
        volume.write(&mut dev, &mut scratch, "f3", b"z").unwrap();
        assert_eq!(snapshot(&mut dev).len(), 9);
    }

    /// The committed superblock's bytes.
    fn committed_super(dev: &mut Mem, volume: &Volume) -> Vec<u8> {
        dev.block(volume.slot).to_vec()
    }

    #[test]
    fn the_directory_spans_blocks_up_to_max_files_and_shrinks_back() {
        let (mut dev, mut volume, mut scratch) = fresh(200);
        for n in 0..MAX_FILES {
            volume.write(&mut dev, &mut scratch, &format!("f{n}"), &[n as u8]).unwrap();
            let expected = (n / per_block(BS) + 1) as u64;
            assert_eq!(volume.directory_blocks, expected, "after f{n}");
        }
        assert_eq!(max_directory_blocks(BS), 16);
        assert_eq!(volume.directory_blocks, 16);
        assert_eq!(volume.write(&mut dev, &mut scratch, "full", &[]), Err(Error::DirectoryFull));
        // Every entry survives a mount, from all sixteen blocks.
        let mounted = Volume::mount(&mut dev, &mut scratch).unwrap();
        assert_eq!(mounted.files().count(), MAX_FILES);
        let mut out = [0u8; 1];
        assert_eq!(mounted.read(&mut dev, &mut scratch, "f127", &mut out), Ok(1));
        assert_eq!(out, [127]);
        // Two slots, the sixteen-block directory and one block per file.
        assert_eq!(volume.free_blocks(), 200 - 2 - 16 - MAX_FILES as u64);
        // Removing from the end shrinks the directory to what still holds
        // a used entry, down to one block with the v0 superblock bytes.
        for n in (1..MAX_FILES).rev() {
            volume.remove(&mut dev, &mut scratch, &format!("f{n}")).unwrap();
        }
        assert_eq!(volume.directory_blocks, 1);
        assert_eq!(committed_super(&mut dev, &volume)[20..24], [0; 4]);
        assert_eq!(snapshot(&mut dev), vec![("f0".into(), vec![0u8])]);
    }

    #[test]
    fn a_hole_keeps_the_directory_as_long_as_its_last_entry() {
        let (mut dev, mut volume, mut scratch) = fresh(48);
        for n in 0..10 {
            volume.write(&mut dev, &mut scratch, &format!("f{n}"), &[]).unwrap();
        }
        volume.remove(&mut dev, &mut scratch, "f2").unwrap();
        assert_eq!(volume.directory_blocks, 2);
        // A new name fills the hole and the directory does not grow.
        volume.write(&mut dev, &mut scratch, "new", &[]).unwrap();
        assert_eq!(volume.directory_blocks, 2);
        assert_eq!(volume.entries.get(2).name(), "new");
        let sb = committed_super(&mut dev, &volume);
        assert_eq!(u32_at(&sb, 20), 1);
        assert_eq!(snapshot(&mut dev).len(), 10);
        // Emptying the first block keeps the second, which still holds f8
        // and f9: the length follows the last used entry, not the count.
        for n in [0, 1, 3, 4, 5, 6, 7] {
            volume.remove(&mut dev, &mut scratch, &format!("f{n}")).unwrap();
        }
        volume.remove(&mut dev, &mut scratch, "new").unwrap();
        assert_eq!(volume.directory_blocks, 2);
        let names: Vec<String> = snapshot(&mut dev).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["f8", "f9"]);
    }

    #[test]
    fn a_directory_superblock_that_does_not_fit_is_refused() {
        let (mut dev, mut volume, mut scratch) = fresh(48);
        for n in 0..9 {
            volume.write(&mut dev, &mut scratch, &format!("f{n}"), &[]).unwrap();
        }
        let good = committed_super(&mut dev, &volume);
        let sb = Super::decode(&good, BS, 48).unwrap();
        assert_eq!(sb.directory_blocks, 2);
        let with = |edit: Super| {
            let mut bad = dev.clone();
            edit.encode(bad.block(volume.slot));
            // The other slot must not be taken as a fallback here.
            bad.block(1 - volume.slot).fill(0);
            Volume::mount(&mut bad, &mut vec![0u8; BS]).err()
        };
        // Longer than its last used entry: a commit never writes that,
        // even with a third block of empty entries the checksum covers.
        assert_eq!(with(Super { directory_blocks: 3, ..sb }), Some(Error::Corrupt));
        let mut padded = dev.clone();
        let mut crc = !0u32;
        for index in 0..3 {
            if index == 2 {
                padded.block(sb.directory + 2).fill(0);
            }
            crc = crc32_update(crc, padded.block(sb.directory + index));
        }
        Super { directory_blocks: 3, directory_crc: !crc, ..sb }.encode(padded.block(volume.slot));
        padded.block(1 - volume.slot).fill(0);
        assert_eq!(Volume::mount(&mut padded, &mut scratch).err(), Some(Error::Corrupt));
        // Shorter: the checksum covers only what is read, and the ninth
        // entry would be lost; refused.
        assert_eq!(with(Super { directory_blocks: 1, ..sb }), Some(Error::Corrupt));
        // More blocks than MAX_FILES needs, or past the volume's end:
        // not a superblock at all.
        assert_eq!(with(Super { directory_blocks: 17, ..sb }), Some(Error::NotFormatted));
        assert_eq!(with(Super { directory: 47, ..sb }), Some(Error::NotFormatted));
        // A flipped byte in the second directory block.
        let mut bad = dev.clone();
        bad.block(volume.directory + 1)[40] ^= 1;
        assert_eq!(Volume::mount(&mut bad, &mut scratch).err(), Some(Error::Corrupt));
        // A data extent that overlaps the directory's second block.
        let mut entries = volume.entries.decoded();
        entries[0].first = volume.directory + 1;
        entries[0].count = 1;
        entries[0].size = 1;
        let mut bad = dev.clone();
        let mut crc = !0u32;
        for (index, chunk) in entries.chunks(per_block(BS)).take(2).enumerate() {
            let block = bad.block(volume.directory + index as u64);
            block.fill(0);
            for (slot, entry) in chunk.iter().enumerate() {
                entry.encode(&mut block[slot * ENTRY_BYTES..(slot + 1) * ENTRY_BYTES]);
            }
            crc = crc32_update(crc, block);
        }
        Super { directory_crc: !crc, ..sb }.encode(bad.block(volume.slot));
        assert_eq!(Volume::mount(&mut bad, &mut scratch).err(), Some(Error::Corrupt));
    }

    #[test]
    fn a_single_block_directory_keeps_the_v0_superblock_bytes() {
        let (mut dev, mut volume, mut scratch) = fresh(32);
        for n in 0..8 {
            volume.write(&mut dev, &mut scratch, &format!("f{n}"), b"x").unwrap();
            assert_eq!(committed_super(&mut dev, &volume)[20..24], [0; 4]);
        }
        // The superblock and directory are exactly what the single-block
        // layout wrote: crc over the one block, entry count, reserved zero.
        let sb = committed_super(&mut dev, &volume);
        let directory = dev.block(volume.directory).to_vec();
        assert_eq!(u32_at(&sb, 40), crc32(&directory));
        assert_eq!(u32_at(&sb, 44), 8);
    }

    /// The generation a kernel from before ADR-0205 would mount: it reads
    /// bytes 20..24 as reserved zero, so it skips a longer directory's slot.
    fn v0_kernel_mounts(dev: &mut Mem) -> Option<u64> {
        let mut best = None;
        for slot in 0..SLOTS {
            let raw = dev.block(slot).to_vec();
            if raw[20..24] != [0; 4] {
                continue;
            }
            if let Some(found) = Super::decode(&raw, dev.size, dev.blocks())
                && best.is_none_or(|g| found.generation > g)
            {
                best = Some(found.generation);
            }
        }
        best
    }

    #[test]
    fn growing_past_one_block_seals_both_slots_against_a_v0_kernel() {
        let (mut dev, mut volume, mut scratch) = fresh(64);
        for n in 0..8 {
            volume.write(&mut dev, &mut scratch, &format!("f{n}"), &[n]).unwrap();
        }
        let before = volume.generation();
        assert_eq!(v0_kernel_mounts(&mut dev), Some(before));
        dev.writes.clear();
        volume.write(&mut dev, &mut scratch, "f8", &[8]).unwrap();
        // One data block, the seal in the other slot, two directory
        // blocks, then the commit in the slot that held the old state
        // (ADR-0209 moved the seal before the commit).
        assert_eq!(dev.writes.len(), 5);
        assert_eq!(volume.generation(), before + 2);
        assert_eq!([dev.writes[1], dev.writes[4]], [1 - volume.slot, volume.slot]);
        // A v0 kernel now finds no slot it can read and refuses the
        // volume, instead of mounting the eight-file state and later
        // committing over the nine-file one.
        assert_eq!(v0_kernel_mounts(&mut dev), None);
        let mounted = Volume::mount(&mut dev, &mut scratch).unwrap();
        assert_eq!(mounted.generation(), before + 2);
        assert_eq!(mounted.files().count(), 9);
        // Staying longer than one block needs no second write.
        dev.writes.clear();
        volume.write(&mut dev, &mut scratch, "f9", &[9]).unwrap();
        assert_eq!(dev.writes.len(), 4);
        assert_eq!(volume.generation(), before + 3);
        assert_eq!(v0_kernel_mounts(&mut dev), None);
        // Shrinking back makes the newest slot v0 again, so a v0 kernel
        // mounts the newest state.
        volume.remove(&mut dev, &mut scratch, "f9").unwrap();
        volume.remove(&mut dev, &mut scratch, "f8").unwrap();
        assert_eq!(volume.directory_blocks, 1);
        assert_eq!(v0_kernel_mounts(&mut dev), Some(volume.generation()));
        // The seal needs two generations; with only one left, nothing is
        // written.
        let mut last = dev.clone();
        let mut near = Volume::mount(&mut last, &mut scratch).unwrap();
        near.generation = u64::MAX - 1;
        last.writes.clear();
        assert_eq!(near.write(&mut last, &mut scratch, "f8", &[8]), Err(Error::GenerationExhausted));
        assert!(last.writes.iter().all(|&lba| lba >= SLOTS), "{:?}", last.writes);
    }

    /// Cut the power at every write of a change that seals the volume
    /// against `older`, a kernel that cannot read the new state: at no cut
    /// may `older` mount a state other than the newest one.
    pub(super) fn power_cut_through_a_seal(
        setup: impl Fn(&mut Mem, &mut Volume, &mut [u8]),
        change: impl Fn(&mut Mem, &mut Volume, &mut [u8]) -> Result<(), Error>,
        older: fn(&mut Mem) -> Option<u64>,
    ) -> usize {
        let (mut dev, mut volume, mut scratch) = fresh(48);
        setup(&mut dev, &mut volume, &mut scratch);
        let before = snapshot(&mut dev);
        let generation = volume.generation();
        assert_eq!(older(&mut dev), Some(generation));
        let mut done = dev.clone();
        let mut done_volume = Volume::mount(&mut done, &mut scratch).unwrap();
        done.writes.clear();
        change(&mut done, &mut done_volume, &mut scratch).unwrap();
        let after = snapshot(&mut done);
        let writes = done.writes.len();
        let seal = done.writes.iter().position(|&lba| lba < SLOTS).unwrap();
        let commit = writes - 1;
        assert!(seal < commit);
        assert_eq!(done.writes[seal], 1 - done.writes[commit]);
        for tear in [Tear::Nothing, Tear::FirstHalf, Tear::SecondHalf, Tear::Garbage, Tear::Whole] {
            for cut in 0..=writes {
                let mut dev = dev.clone();
                dev.tear = tear;
                let mut volume = Volume::mount(&mut dev, &mut scratch).unwrap();
                dev.writes_left = Some(cut);
                let result = change(&mut dev, &mut volume, &mut scratch);
                for mut back in dev.outcomes() {
                    let state = snapshot(&mut back);
                    let remounted = Volume::mount(&mut back, &mut scratch).unwrap();
                    let seen = older(&mut back);
                    // The older kernel mounts the newest state or nothing.
                    if seen.is_some() {
                        assert_eq!(state, before, "{tear:?} cut at {cut}");
                        assert_eq!(seen, Some(generation), "{tear:?} cut at {cut}");
                    }
                    if cut < seal {
                        assert_eq!(result, Err(Error::Io), "{tear:?} cut at {cut}");
                        assert_eq!(state, before, "{tear:?} cut at {cut}");
                        assert_eq!(remounted.generation(), generation);
                    } else if cut == seal {
                        // Sealed or not, the slots name the old state.
                        assert_eq!(result, Err(Error::Remount), "{tear:?}");
                        assert_eq!(state, before, "{tear:?}");
                    } else if cut < commit {
                        assert_eq!(result, Err(Error::Io), "{tear:?} cut at {cut}");
                        assert_eq!(state, before, "{tear:?} cut at {cut}");
                        assert_eq!(remounted.generation(), generation + 1);
                        assert_eq!(seen, Some(generation));
                    } else if cut == commit {
                        assert_eq!(result, Err(Error::Remount), "{tear:?}");
                        assert!(state == before || state == after, "{tear:?}");
                        if state == after {
                            assert_eq!(seen, None, "{tear:?}");
                        }
                    } else {
                        assert_eq!(result, Ok(()));
                        assert_eq!(state, after);
                        assert_eq!(remounted.generation(), generation + 2);
                        assert_eq!(seen, None);
                    }
                }
            }
        }
        writes
    }

    #[test]
    fn power_cut_at_every_write_of_a_change_that_grows_the_directory() {
        let writes = power_cut_through_a_seal(
            |dev, volume, scratch| {
                for n in 0..8 {
                    volume.write(dev, scratch, &format!("f{n}"), &[n]).unwrap();
                }
            },
            |dev, volume, scratch| volume.write(dev, scratch, "ninth", &pattern(700, 9)),
            v0_kernel_mounts,
        );
        // Two data blocks, the seal, two directory blocks, the commit.
        assert_eq!(writes, 6);
    }

    #[test]
    fn power_cut_at_every_write_of_a_change_that_shrinks_the_directory() {
        let writes = power_cut_everywhere(
            |dev, volume, scratch| {
                for n in 0..9 {
                    volume.write(dev, scratch, &format!("f{n}"), &[n]).unwrap();
                }
            },
            |dev, volume, scratch| volume.remove(dev, scratch, "f8"),
        );
        assert_eq!(writes, 2);
    }

    #[test]
    fn a_rename_moves_the_file_and_replaces_its_target() {
        let (mut dev, mut volume, mut scratch) = fresh(48);
        volume.write(&mut dev, &mut scratch, "a", &pattern(700, 1)).unwrap();
        volume.write(&mut dev, &mut scratch, "b", &pattern(1300, 2)).unwrap();
        let generation = volume.generation();
        let free = volume.free_blocks();
        // To a new name: only the directory and the superblock are written,
        // the extent and CRC stay the same.
        let extent = volume.find("a").unwrap();
        dev.writes.clear();
        volume.rename(&mut dev, &mut scratch, "a", "renamed.txt").unwrap();
        assert_eq!(dev.writes.len(), 2);
        assert_eq!(volume.generation(), generation + 1);
        assert!(volume.find("a").is_none());
        let moved = volume.find("renamed.txt").unwrap();
        assert_eq!((moved.first, moved.count, moved.size, moved.crc), (extent.first, extent.count, extent.size, extent.crc));
        assert_eq!(volume.free_blocks(), free);
        assert_eq!(
            snapshot(&mut dev),
            vec![("b".into(), pattern(1300, 2)), ("renamed.txt".into(), pattern(700, 1))]
        );
        // Over an existing name: the target's blocks are free afterwards.
        volume.rename(&mut dev, &mut scratch, "renamed.txt", "b").unwrap();
        assert_eq!(volume.free_blocks(), free + 3);
        assert_eq!(snapshot(&mut dev), vec![("b".into(), pattern(700, 1))]);
        let remounted = Volume::mount(&mut dev, &mut scratch).unwrap();
        assert_eq!(remounted.files().count(), 1);
        assert_eq!(remounted.generation(), generation + 2);
        // The freed blocks are reused.
        volume.write(&mut dev, &mut scratch, "d", &pattern(1500, 3)).unwrap();
        assert_eq!(
            snapshot(&mut dev),
            vec![("b".into(), pattern(700, 1)), ("d".into(), pattern(1500, 3))]
        );
    }

    #[test]
    fn a_refused_rename_changes_nothing() {
        let (mut dev, mut volume, mut scratch) = fresh(48);
        volume.write(&mut dev, &mut scratch, "a", b"one").unwrap();
        let before = snapshot(&mut dev);
        let generation = volume.generation();
        dev.writes.clear();
        assert_eq!(volume.rename(&mut dev, &mut scratch, "missing", "b"), Err(Error::NotFound));
        assert_eq!(volume.rename(&mut dev, &mut scratch, "a", ""), Err(Error::BadName));
        assert_eq!(volume.rename(&mut dev, &mut scratch, "a", "a/"), Err(Error::BadName));
        // "a" is a file, so nothing can go below it.
        assert_eq!(volume.rename(&mut dev, &mut scratch, "a", "a/b"), Err(Error::NotADirectory));
        assert_eq!(volume.rename(&mut dev, &mut scratch, "a", "c/b"), Err(Error::NotFound));
        assert_eq!(
            volume.rename(&mut dev, &mut vec![0u8; BS / 2], "a", "b"),
            Err(Error::Geometry)
        );
        // The same name: nothing to do, nothing written.
        assert_eq!(volume.rename(&mut dev, &mut scratch, "a", "a"), Ok(()));
        assert_eq!(volume.rename(&mut dev, &mut scratch, "b", "b"), Err(Error::NotFound));
        assert!(dev.writes.is_empty());
        assert_eq!(volume.generation(), generation);
        // The last generation and a stale volume refuse before any write.
        volume.generation = u64::MAX;
        assert_eq!(volume.rename(&mut dev, &mut scratch, "a", "b"), Err(Error::GenerationExhausted));
        volume.generation = generation;
        volume.stale = true;
        assert_eq!(volume.rename(&mut dev, &mut scratch, "a", "b"), Err(Error::Remount));
        assert!(dev.writes.is_empty());
        assert_eq!(snapshot(&mut dev), before);
    }

    #[test]
    fn power_cut_at_every_write_of_a_rename_and_a_rename_over() {
        let setup = |dev: &mut Mem, v: &mut Volume, s: &mut [u8]| {
            v.write(dev, s, "keep", &pattern(600, 9)).unwrap();
            v.write(dev, s, "new", &pattern(1100, 4)).unwrap();
            v.write(dev, s, "doc", &pattern(900, 5)).unwrap();
        };
        assert_eq!(
            power_cut_everywhere(setup, |dev, v, s| v.rename(dev, s, "new", "fresh")),
            2
        );
        // The replaced file's blocks stay whole until the rename commits.
        assert_eq!(
            power_cut_everywhere(setup, |dev, v, s| v.rename(dev, s, "new", "doc")),
            2
        );
    }

    #[test]
    fn a_rename_over_the_last_entry_shrinks_the_directory() {
        let (mut dev, mut volume, mut scratch) = fresh(160);
        for n in 0..9 {
            volume.write(&mut dev, &mut scratch, &format!("f{n}"), &[n]).unwrap();
        }
        assert_eq!(volume.directory_blocks, 2);
        volume.rename(&mut dev, &mut scratch, "f0", "f8").unwrap();
        assert_eq!(volume.directory_blocks, 1);
        let remounted = Volume::mount(&mut dev, &mut scratch).unwrap();
        assert_eq!(remounted.directory_blocks, 1);
        assert_eq!(remounted.find("f8").map(|e| e.size), Some(1));
        let mut out = [0u8; 1];
        volume.read(&mut dev, &mut scratch, "f8", &mut out).unwrap();
        assert_eq!(out, [0]);
    }

    #[test]
    fn geometry_and_generation_limits() {
        let mut scratch = vec![0u8; BS];
        assert_eq!(format(&mut Mem::new(3, BS), &mut scratch), Err(Error::Geometry));
        assert_eq!(format(&mut Mem::new(16, 256), &mut vec![0u8; 256]), Err(Error::Geometry));
        assert_eq!(format(&mut Mem::new(16, BS), &mut vec![0u8; 256]), Err(Error::Geometry));
        // 4096-byte blocks hold 64 entries.
        let mut dev = Mem::new(8, 4096);
        let mut big = vec![0u8; 4096];
        format(&mut dev, &mut big).unwrap();
        let mut volume = Volume::mount(&mut dev, &mut big).unwrap();
        assert_eq!(volume.directory_blocks, 1);
        assert_eq!(max_directory_blocks(4096), 2);
        volume.write(&mut dev, &mut big, "a", &pattern(5000, 1)).unwrap();
        assert_eq!(snapshot(&mut dev), vec![("a".into(), pattern(5000, 1))]);
        // A volume mounted on a smaller device is refused.
        let mut small = dev.clone();
        small.bytes.truncate(6 * 4096);
        assert_eq!(Volume::mount(&mut small, &mut big).err(), Some(Error::NotFormatted));
        // The last generation changes nothing.
        let (mut dev, mut volume, mut scratch) = fresh(16);
        volume.generation = u64::MAX;
        assert_eq!(
            volume.write(&mut dev, &mut scratch, "a", b"1"),
            Err(Error::GenerationExhausted)
        );
        volume.write(&mut dev, &mut scratch, "a", b"1").unwrap_err();
        assert_eq!(snapshot(&mut dev), vec![]);
    }

    /// A long mixed run of creates, replaces and removes, with the power cut
    /// at every write of every change and each kind of tear: each cut mounts
    /// as the state just before that change, or just after it.
    #[test]
    fn a_long_run_survives_a_power_cut_anywhere() {
        let (mut dev, mut volume, mut scratch) = fresh(40);
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let names = ["a", "bb", "ccc", "notes.txt", "k"];
        let (mut changes, mut cuts) = (0, 0);
        for step in 0..60 {
            let name = names[next(names.len() as u64) as usize];
            let data = pattern(next(2000) as usize, step as u8);
            let remove = volume.find(name).is_some() && next(3) == 0;
            let before = snapshot(&mut dev);
            let mut trial = dev.clone();
            let mut trial_volume = Volume::mount(&mut trial, &mut scratch).unwrap();
            trial.writes.clear();
            let outcome = if remove {
                trial_volume.remove(&mut trial, &mut scratch, name)
            } else {
                trial_volume.write(&mut trial, &mut scratch, name, &data)
            };
            match outcome {
                Ok(()) => {}
                Err(Error::NoSpace) => {
                    assert!(trial.writes.is_empty());
                    continue;
                }
                Err(other) => panic!("step {step}: {other:?}"),
            }
            let after = snapshot(&mut trial);
            for cut in 0..trial.writes.len() {
                for tear in [Tear::Nothing, Tear::FirstHalf, Tear::SecondHalf, Tear::Garbage, Tear::Whole] {
                    let mut cut_dev = dev.clone();
                    cut_dev.tear = tear;
                    let mut cut_volume = Volume::mount(&mut cut_dev, &mut scratch).unwrap();
                    cut_dev.writes_left = Some(cut);
                    let result = if remove {
                        cut_volume.remove(&mut cut_dev, &mut scratch, name)
                    } else {
                        cut_volume.write(&mut cut_dev, &mut scratch, name, &data)
                    };
                    assert!(result.is_err());
                    for mut back in cut_dev.outcomes() {
                        let state = snapshot(&mut back);
                        assert!(state == before || state == after, "step {step} cut {cut} {tear:?}");
                        if cut + 1 < trial.writes.len() {
                            assert!(state == before, "step {step} cut {cut} {tear:?}");
                        }
                        cuts += 1;
                    }
                }
            }
            dev = trial.restarted();
            volume = trial_volume;
            changes += 1;
        }
        assert!(changes >= 40, "{changes}");
        assert!(cuts > 2000, "{cuts}");
    }

    #[test]
    fn a_read_error_is_an_io_error() {
        let (mut dev, mut volume, mut scratch) = fresh(16);
        volume.write(&mut dev, &mut scratch, "a", b"abc").unwrap();
        let first = volume.find("a").unwrap().first;
        dev.fail_read = Some(first);
        let mut out = [0u8; 8];
        assert_eq!(volume.read(&mut dev, &mut scratch, "a", &mut out), Err(Error::Io));
        dev.fail_read = Some(0);
        assert_eq!(Volume::mount(&mut dev, &mut scratch).err(), Some(Error::Io));
    }

    #[test]
    fn verify_reads_every_file_and_writes_nothing() {
        let (mut dev, mut volume, mut scratch) = fresh(64);
        volume.write(&mut dev, &mut scratch, "empty", b"").unwrap();
        volume.write(&mut dev, &mut scratch, "one", &pattern(BS, 1)).unwrap();
        volume.write(&mut dev, &mut scratch, "three", &pattern(2 * BS + 7, 2)).unwrap();
        dev.writes.clear();
        let flushes = dev.flushes;
        let mut reported = Vec::new();
        let verified = volume
            .verify(&mut dev, &mut scratch, |e, err| reported.push((e.name().to_string(), err)))
            .unwrap();
        assert_eq!(verified, Verified { files: 3, bytes: (3 * BS + 7) as u64, bad: 0 });
        assert!(reported.is_empty());
        assert!(dev.writes.is_empty() && dev.flushes == flushes && dev.pending.is_empty());
        let (mut empty_dev, empty, mut scratch2) = fresh(16);
        assert_eq!(
            empty.verify(&mut empty_dev, &mut scratch2, |_, _| panic!("no files")),
            Ok(Verified::default())
        );
    }

    #[test]
    fn a_check_in_steps_finds_what_verify_does_and_follows_changes() {
        let (mut dev, mut volume, mut scratch) = fresh(2000);
        let long = (2 * CHECK_BLOCKS + 3) * BS - 5;
        volume.write(&mut dev, &mut scratch, "empty", b"").unwrap();
        volume.write(&mut dev, &mut scratch, "long", &pattern(long, 1)).unwrap();
        volume.mkdir(&mut dev, &mut scratch, "dir").unwrap();
        volume.write(&mut dev, &mut scratch, "dir/last", &pattern(3 * BS, 2)).unwrap();
        let mut run = |volume: &mut Volume, dev: &mut Mem, change: Option<usize>| {
            let (mut check, mut steps) = (Check::new(), 0);
            loop {
                if change == Some(steps) {
                    volume.write(dev, &mut scratch, "long", &pattern(BS, 3)).unwrap();
                }
                steps += 1;
                match volume.check(dev, &mut scratch, &mut check).unwrap() {
                    Step::Went => {}
                    Step::Done => break,
                    Step::Waits => panic!("nothing to wait for"),
                }
            }
            (steps, check.verified, check.bad.map(|bad| bad.map(|(entry, why)| (entry.name().to_string(), why))))
        };
        let none = [const { None }; 8];
        let all = Verified { files: 3, bytes: (long + 3 * BS) as u64, bad: 0 };
        assert_eq!(run(&mut volume, &mut dev, None), (6, all, none.clone()));
        // A damaged one is named, and the rest is still read.
        let first = volume.find("long").unwrap().first;
        dev.block(first + 200)[7] ^= 1;
        let mut bad = none.clone();
        bad[0] = Some(("long".to_string(), Error::Corrupt));
        assert_eq!(run(&mut volume, &mut dev, None), (6, Verified { bad: 1, ..all }, bad));
        // Written anew while it is being read, it counts as it is now.
        let now = Verified { files: 3, bytes: (4 * BS) as u64, bad: 0 };
        assert_eq!(run(&mut volume, &mut dev, Some(2)), (5, now, none));
    }

    #[test]
    fn power_cut_at_every_write_of_closing() {
        let (mut dev, mut volume, mut scratch) = fresh(48);
        volume.write(&mut dev, &mut scratch, "a", &pattern(1100, 3)).unwrap();
        let before = snapshot(&mut dev);
        for tear in [Tear::Nothing, Tear::FirstHalf, Tear::SecondHalf, Tear::Garbage, Tear::Whole] {
            // The directory, then the superblock.
            for cut in 0..=2 {
                let mut dev = dev.clone();
                dev.tear = tear;
                let mut volume = Volume::mount(&mut dev, &mut scratch).unwrap();
                dev.writes_left = Some(cut);
                let done = volume.close(&mut dev, &mut scratch);
                assert_eq!(done.is_ok(), cut == 2, "{tear:?} cut at {cut}: {done:?}");
                for mut back in dev.outcomes() {
                    // The files stay, and only a commit that arrived says closed.
                    assert_eq!(snapshot(&mut back), before, "{tear:?} cut at {cut}");
                    let again = Volume::mount(&mut back, &mut scratch).unwrap();
                    assert_eq!(again.closed(), again.generation() > 2);
                    assert!(cut != 0 || !again.closed());
                    assert!(cut != 2 || again.closed());
                }
            }
        }
    }

    #[test]
    fn a_volume_says_whether_it_was_closed_after_its_last_change() {
        let (mut dev, mut volume, mut scratch) = fresh(64);
        assert!(!volume.closed());
        volume.write(&mut dev, &mut scratch, "a", b"one").unwrap();
        volume.close(&mut dev, &mut scratch).unwrap();
        assert!(volume.closed());
        // Once is enough.
        dev.writes.clear();
        volume.close(&mut dev, &mut scratch).unwrap();
        assert!(dev.writes.is_empty());
        let mut again = Volume::mount(&mut dev, &mut scratch).unwrap();
        assert!(again.closed() && again.generation() == volume.generation());
        // What a kernel from before the mark does: it skips that slot, and the
        // other one has the same files.
        let mut old = dev.clone();
        old.block(again.slot).fill(0);
        let mut before = Volume::mount(&mut old, &mut scratch).unwrap();
        assert_eq!((before.closed(), before.generation()), (false, again.generation() - 1));
        let mut out = [0; 3];
        assert_eq!(before.read(&mut old, &mut scratch, "a", &mut out), Ok(3));
        before.write(&mut old, &mut scratch, "b", b"two").unwrap();
        // The next change takes the mark back.
        again.write(&mut dev, &mut scratch, "a", b"two").unwrap();
        assert!(!again.closed() && !Volume::mount(&mut dev, &mut scratch).unwrap().closed());
    }

    #[test]
    fn verify_reports_each_damaged_file_and_goes_on() {
        let (mut dev, mut volume, mut scratch) = fresh(64);
        volume.write(&mut dev, &mut scratch, "a", &pattern(2 * BS + 9, 3)).unwrap();
        volume.write(&mut dev, &mut scratch, "b", &pattern(700, 4)).unwrap();
        volume.write(&mut dev, &mut scratch, "c", &pattern(40, 5)).unwrap();
        volume.write(&mut dev, &mut scratch, "d", &pattern(BS + 1, 6)).unwrap();
        let (a, b, c, d) = (
            volume.find("a").unwrap(),
            volume.find("b").unwrap(),
            volume.find("c").unwrap(),
            volume.find("d").unwrap(),
        );
        // A flipped byte in a's last block, a read error in c, and a byte
        // flipped in d's last block past its size, which no checksum covers.
        dev.block(a.first + 2)[8] ^= 0x40;
        dev.fail_read = Some(c.first);
        dev.block(d.first + 1)[BS - 1] ^= 1;
        let mut reported = Vec::new();
        let verified = volume
            .verify(&mut dev, &mut scratch, |e, err| reported.push((e.name().to_string(), err)))
            .unwrap();
        assert_eq!(verified, Verified { files: 4, bytes: a.size + b.size + c.size + d.size, bad: 2 });
        assert_eq!(reported, vec![("a".to_string(), Error::Corrupt), ("c".to_string(), Error::Io)]);
        // The same verdict `read` gives for each file.
        let mut out = vec![0u8; 4 * BS];
        for (name, want) in [("a", Err(Error::Corrupt)), ("b", Ok(700)), ("c", Err(Error::Io)), ("d", Ok(BS + 1))] {
            assert_eq!(volume.read(&mut dev, &mut scratch, name, &mut out), want, "{name}");
        }
        // A byte flipped in a's first block is found too.
        dev.fail_read = None;
        dev.block(a.first + 2)[8] ^= 0x40;
        dev.block(a.first)[0] ^= 1;
        let mut names = Vec::new();
        let verified = volume.verify(&mut dev, &mut scratch, |e, _| names.push(e.name().to_string())).unwrap();
        assert_eq!((verified.bad, names), (1, vec!["a".to_string()]));
    }

    #[test]
    fn verify_refuses_a_stale_volume_and_a_wrong_scratch() {
        let (mut dev, mut volume, mut scratch) = fresh(16);
        volume.write(&mut dev, &mut scratch, "a", b"abc").unwrap();
        let mut small = vec![0u8; BS / 2];
        assert_eq!(volume.verify(&mut dev, &mut small, |_, _| {}), Err(Error::Geometry));
        volume.stale = true;
        assert_eq!(volume.verify(&mut dev, &mut scratch, |_, _| {}), Err(Error::Remount));
    }

    /// The generation a kernel from ADR-0205 to ADR-0208 would mount: it
    /// reads bytes 20..24 as the directory length, so it skips a slot that
    /// carries `TREE`, and it reads only entries whose bytes 60..64 are zero.
    fn pre_tree_kernel_mounts(dev: &mut Mem) -> Option<u64> {
        let mut best = None;
        for slot in 0..SLOTS {
            let raw = dev.block(slot).to_vec();
            // It reads the whole word as the length, and at most
            // `NARROW_FILES` entries (ADR-0220).
            let word = u32_at(&raw, 20);
            if word & (TREE | WIDE) != 0
                || u64::from(word) + 1 > narrow_directory_blocks(dev.size)
                || u32_at(&raw, 44) as usize > NARROW_FILES
            {
                continue;
            }
            if let Some(found) = Super::decode(&raw, dev.size, dev.blocks())
                && best.is_none_or(|g| found.generation > g)
            {
                best = Some(found.generation);
            }
        }
        best
    }

    fn tree(blocks: u64) -> (Mem, Volume, Vec<u8>) {
        let (mut dev, mut volume, mut scratch) = fresh(blocks);
        volume.write(&mut dev, &mut scratch, "top", &pattern(300, 1)).unwrap();
        volume.mkdir(&mut dev, &mut scratch, "docs").unwrap();
        volume.mkdir(&mut dev, &mut scratch, "docs/old").unwrap();
        volume.write(&mut dev, &mut scratch, "docs/plan", &pattern(700, 2)).unwrap();
        volume.write(&mut dev, &mut scratch, "docs/old/plan", &pattern(900, 3)).unwrap();
        (dev, volume, scratch)
    }

    #[test]
    fn entries_list_the_whole_tree_and_each_names_its_directory() {
        let (_, volume, _) = tree(48);
        let mut buf = [0u8; PATH_BYTES];
        let mut seen = Vec::new();
        for entry in volume.entries() {
            let path = volume.path(&entry, &mut buf).unwrap().to_string();
            let directory = match path.rsplit_once('/') {
                Some((dir, _)) => volume.find(dir).unwrap().id().unwrap(),
                None => 0,
            };
            assert_eq!(entry.parent(), directory, "{path}");
            seen.push(path);
        }
        seen.sort();
        assert_eq!(seen, ["docs", "docs/old", "docs/old/plan", "docs/plan", "top"]);
    }

    #[test]
    fn whoever_is_in_a_directory_sees_and_changes_nothing_outside_it() {
        let (mut dev, mut volume, mut scratch) = tree(48);
        let mut out = [0u8; 1024];
        let list = |volume: &Volume| {
            let mut buf = [0u8; PATH_BYTES];
            let mut seen: Vec<String> = volume.entries().filter_map(|entry| volume.path(&entry, &mut buf).map(str::to_string)).collect();
            seen.sort();
            seen
        };
        assert_eq!(volume.enter("top"), Err(Error::NotADirectory));
        assert_eq!(volume.enter("nowhere"), Err(Error::NotFound));
        assert_eq!(list(&volume).len(), 5);
        volume.enter("docs").unwrap();
        assert_eq!(list(&volume), ["old", "old/plan", "plan"]);
        assert_eq!(volume.children_at(0).count(), 2);
        assert_eq!(volume.children(0).count(), 2);
        let old = volume.find("old").unwrap();
        assert_eq!((old.parent(), volume.find("old/plan").unwrap().parent()), (0, old.id().unwrap()));
        // What is outside has no name here.
        for path in ["top", "docs", "docs/plan", "/top", "../top", "old/../../top", "", "."] {
            assert!(volume.find(path).is_none(), "{path}");
            assert!(volume.read(&mut dev, &mut scratch, path, &mut out).is_err());
            assert!(volume.remove(&mut dev, &mut scratch, path).is_err());
            assert!(volume.rename(&mut dev, &mut scratch, path, "mine").is_err());
            assert!(volume.copy(&mut dev, &mut scratch, path, "mine").is_err());
        }
        assert_eq!(volume.read(&mut dev, &mut scratch, "plan", &mut out), Ok(700));
        // The same names as outside are others.
        volume.write(&mut dev, &mut scratch, "top", b"mine").unwrap();
        volume.mkdir(&mut dev, &mut scratch, "docs").unwrap();
        volume.rename(&mut dev, &mut scratch, "plan", "docs/plan").unwrap();
        volume.copy(&mut dev, &mut scratch, "docs/plan", "again").unwrap();
        volume.remove(&mut dev, &mut scratch, "old/plan").unwrap();
        assert_eq!(list(&volume), ["again", "docs", "docs/plan", "old", "top"]);
        // As deep as the whole volume may be, and no deeper.
        let mut path = String::from("d");
        for _ in 2..MAX_DEPTH {
            volume.mkdir(&mut dev, &mut scratch, &path).unwrap();
            path += "/d";
        }
        assert_eq!(volume.mkdir(&mut dev, &mut scratch, &path), Ok(()));
        path += "/d";
        assert_eq!(volume.mkdir(&mut dev, &mut scratch, &path), Err(Error::TooDeep));
        // Seen whole again, and mounted anew.
        volume.enter("").unwrap();
        assert_eq!(volume.read(&mut dev, &mut scratch, "top", &mut out), Ok(300));
        assert_eq!(volume.read(&mut dev, &mut scratch, "docs/top", &mut out), Ok(4));
        let again = Volume::mount(&mut dev, &mut scratch).unwrap();
        assert_eq!(list(&again), list(&volume));
    }

    #[test]
    fn directories_hold_files_by_path_and_survive_a_mount() {
        let (mut dev, volume, mut scratch) = tree(48);
        assert_eq!(
            snapshot(&mut dev),
            vec![
                ("docs/".into(), vec![]),
                ("docs/old/".into(), vec![]),
                ("docs/old/plan".into(), pattern(900, 3)),
                ("docs/plan".into(), pattern(700, 2)),
                ("top".into(), pattern(300, 1)),
            ]
        );
        // The same name in two directories names two files.
        let mut out = [0u8; 1024];
        assert_eq!(volume.read(&mut dev, &mut scratch, "docs/plan", &mut out), Ok(700));
        assert_eq!(&out[..700], &pattern(700, 2)[..]);
        assert_eq!(volume.read(&mut dev, &mut scratch, "docs/old/plan", &mut out), Ok(900));
        assert_eq!(&out[..900], &pattern(900, 3)[..]);
        assert_eq!(volume.read(&mut dev, &mut scratch, "plan", &mut out), Err(Error::NotFound));
        assert_eq!(volume.read(&mut dev, &mut scratch, "docs", &mut out), Err(Error::IsADirectory));
        assert_eq!(volume.read(&mut dev, &mut scratch, "top/x", &mut out), Err(Error::NotADirectory));
        assert_eq!(volume.read(&mut dev, &mut scratch, "docs//plan", &mut out), Err(Error::BadName));
        // Files are every file, whatever its directory; children are one
        // directory's own.
        assert_eq!(volume.files().count(), 3);
        let docs = volume.find("docs").unwrap().id().unwrap();
        let mut names: Vec<_> = volume.children(docs).map(|e| e.name().to_string()).collect();
        names.sort();
        assert_eq!(names, ["old", "plan"]);
        let mut root: Vec<_> = volume.children(0).map(|e| (e.name().to_string(), e.is_dir())).collect();
        root.sort();
        assert_eq!(root, [("docs".into(), true), ("top".into(), false)]);
        // A directory takes no data blocks.
        assert_eq!(volume.free_blocks(), 48 - SLOTS - 1 - 1 - 2 - 2);
        let mounted = Volume::mount(&mut dev, &mut scratch).unwrap();
        assert!(mounted.tree);
        assert_eq!(mounted.entries, volume.entries);
        // A replace in a directory leaves the other directory's file alone.
        let mut volume = mounted;
        volume.write(&mut dev, &mut scratch, "docs/plan", b"new").unwrap();
        assert_eq!(volume.read(&mut dev, &mut scratch, "docs/plan", &mut out), Ok(3));
        assert_eq!(volume.read(&mut dev, &mut scratch, "docs/old/plan", &mut out), Ok(900));
    }

    #[test]
    fn a_path_names_its_entry_from_the_root() {
        let (_, volume, _) = tree(48);
        let mut buf = [0u8; PATH_BYTES];
        for path in ["top", "docs", "docs/old", "docs/plan", "docs/old/plan"] {
            let entry = volume.find(path).unwrap();
            assert_eq!(volume.path(&entry, &mut buf), Some(path));
        }
        // Too short a buffer is refused, not cut.
        let entry = volume.find("docs/old/plan").unwrap();
        assert_eq!(volume.path(&entry, &mut [0u8; 12]), None);
        assert_eq!(volume.path(&entry, &mut [0u8; 13]), Some("docs/old/plan"));
    }

    #[test]
    fn mkdir_and_remove_keep_to_the_tree_rules() {
        let (mut dev, mut volume, mut scratch) = tree(48);
        let generation = volume.generation();
        dev.writes.clear();
        for (path, error) in [
            ("docs", Error::AlreadyExists),
            ("top", Error::AlreadyExists),
            ("docs/plan", Error::AlreadyExists),
            ("none/sub", Error::NotFound),
            ("top/sub", Error::NotADirectory),
            ("docs/", Error::BadName),
            ("", Error::BadName),
        ] {
            assert_eq!(volume.mkdir(&mut dev, &mut scratch, path), Err(error), "{path}");
        }
        assert_eq!(volume.write(&mut dev, &mut scratch, "docs", b"x"), Err(Error::IsADirectory));
        assert_eq!(volume.remove(&mut dev, &mut scratch, "docs"), Err(Error::NotEmpty));
        assert_eq!(volume.remove(&mut dev, &mut scratch, "docs/old"), Err(Error::NotEmpty));
        assert_eq!(volume.remove(&mut dev, &mut scratch, "docs/none"), Err(Error::NotFound));
        assert_eq!(volume.remove(&mut dev, &mut scratch, "top/plan"), Err(Error::NotADirectory));
        assert!(dev.writes.is_empty());
        assert_eq!(volume.generation(), generation);
        // Emptied from the bottom up, each directory goes.
        volume.remove(&mut dev, &mut scratch, "docs/old/plan").unwrap();
        volume.remove(&mut dev, &mut scratch, "docs/old").unwrap();
        volume.remove(&mut dev, &mut scratch, "docs/plan").unwrap();
        volume.remove(&mut dev, &mut scratch, "docs").unwrap();
        assert_eq!(snapshot(&mut dev), vec![("top".into(), pattern(300, 1))]);
        assert!(!volume.tree);
        // Ids are reused from the lowest free one.
        volume.mkdir(&mut dev, &mut scratch, "a").unwrap();
        volume.mkdir(&mut dev, &mut scratch, "b").unwrap();
        assert_eq!(volume.find("a").unwrap().id(), Some(1));
        assert_eq!(volume.find("b").unwrap().id(), Some(2));
        volume.remove(&mut dev, &mut scratch, "a").unwrap();
        volume.mkdir(&mut dev, &mut scratch, "b/c").unwrap();
        assert_eq!(volume.find("b/c").unwrap().id(), Some(1));
    }

    #[test]
    fn paths_and_moves_stop_at_the_depth_limit() {
        let (mut dev, mut volume, mut scratch) = fresh(64);
        let mut path = String::from("d1");
        volume.mkdir(&mut dev, &mut scratch, &path).unwrap();
        for depth in 2..MAX_DEPTH {
            path = format!("{path}/d{depth}");
            volume.mkdir(&mut dev, &mut scratch, &path).unwrap();
        }
        // A file is the last name there may be.
        let deepest = format!("{path}/f");
        volume.write(&mut dev, &mut scratch, &deepest, b"deep").unwrap();
        assert_eq!(
            volume.mkdir(&mut dev, &mut scratch, &format!("{deepest}/x")),
            Err(Error::TooDeep)
        );
        assert_eq!(
            volume.write(&mut dev, &mut scratch, &format!("{path}/x/y"), b"1"),
            Err(Error::TooDeep)
        );
        let mut buf = [0u8; PATH_BYTES];
        let entry = volume.find(&deepest).unwrap();
        assert_eq!(volume.path(&entry, &mut buf), Some(deepest.as_str()));
        // A directory with three levels below it cannot go where they
        // would end deeper than the limit, but can go nearer the root.
        volume.mkdir(&mut dev, &mut scratch, "t").unwrap();
        volume.mkdir(&mut dev, &mut scratch, "t/u").unwrap();
        volume.write(&mut dev, &mut scratch, "t/u/v", b"1").unwrap();
        let up_to = |last: usize| (1..=last).map(|depth| format!("d{depth}")).collect::<Vec<_>>().join("/");
        let (near, far) = (up_to(MAX_DEPTH - 3), up_to(MAX_DEPTH - 2));
        assert_eq!(volume.rename(&mut dev, &mut scratch, "t", &format!("{far}/t")), Err(Error::TooDeep));
        volume.rename(&mut dev, &mut scratch, "t", &format!("{near}/t")).unwrap();
        assert!(volume.find(&format!("{near}/t/u/v")).is_some());
        assert_eq!(Volume::mount(&mut dev, &mut scratch).unwrap().entries, volume.entries);
        // Nor where they would have longer paths than there are.
        let (one, two) = ("a".repeat(255), "b".repeat(255));
        for path in [one.clone(), format!("{one}/{two}"), format!("{one}/{two}/x"), two.clone(), format!("{two}/{one}")] {
            volume.mkdir(&mut dev, &mut scratch, &path).unwrap();
        }
        volume.write(&mut dev, &mut scratch, &format!("{one}/{two}/x/file"), b"1").unwrap();
        let there = format!("{two}/{one}");
        assert_eq!(volume.rename(&mut dev, &mut scratch, &one, &format!("{there}/{}", "c".repeat(249))), Err(Error::TooDeep));
        let to = format!("{there}/{}", "c".repeat(248));
        volume.rename(&mut dev, &mut scratch, &one, &to).unwrap();
        let longest = format!("{to}/{two}/x/file");
        let entry = volume.find(&longest).unwrap();
        assert_eq!((longest.len(), volume.path(&entry, &mut buf)), (PATH_BYTES, Some(longest.as_str())));
        assert_eq!(volume.write(&mut dev, &mut scratch, &format!("{longest}s"), b"1"), Err(Error::TooDeep));
        // The same for somebody whose folder is not the root.
        volume.enter(&to).unwrap();
        assert_eq!(volume.write(&mut dev, &mut scratch, &format!("{two}/x/files"), b"1"), Err(Error::TooDeep));
        volume.write(&mut dev, &mut scratch, &format!("{two}/x/fine"), b"1").unwrap();
    }

    #[test]
    fn a_rename_moves_files_and_directories_between_directories() {
        let (mut dev, mut volume, mut scratch) = tree(48);
        let blocks = volume.find("docs/plan").unwrap().first;
        dev.writes.clear();
        volume.rename(&mut dev, &mut scratch, "docs/plan", "plan").unwrap();
        // Only the directory and the superblock are written.
        assert_eq!(dev.writes.len(), 2);
        assert_eq!(volume.find("plan").unwrap().first, blocks);
        // A whole directory moves with what is in it, keeping its id.
        let id = volume.find("docs/old").unwrap().id();
        volume.rename(&mut dev, &mut scratch, "docs/old", "archive").unwrap();
        assert_eq!(volume.find("archive").unwrap().id(), id);
        assert_eq!(
            snapshot(&mut dev),
            vec![
                ("archive/".into(), vec![]),
                ("archive/plan".into(), pattern(900, 3)),
                ("docs/".into(), vec![]),
                ("plan".into(), pattern(700, 2)),
                ("top".into(), pattern(300, 1)),
            ]
        );
        // A file replaces a file in another directory; a directory replaces
        // an empty directory.
        volume.rename(&mut dev, &mut scratch, "plan", "archive/plan").unwrap();
        assert_eq!(volume.files().count(), 2);
        volume.rename(&mut dev, &mut scratch, "archive", "docs").unwrap();
        assert_eq!(
            snapshot(&mut dev),
            vec![
                ("docs/".into(), vec![]),
                ("docs/plan".into(), pattern(700, 2)),
                ("top".into(), pattern(300, 1)),
            ]
        );
    }

    #[test]
    fn a_refused_move_changes_nothing() {
        let (mut dev, mut volume, mut scratch) = tree(48);
        volume.mkdir(&mut dev, &mut scratch, "empty").unwrap();
        let before = snapshot(&mut dev);
        let generation = volume.generation();
        dev.writes.clear();
        for (from, to, error) in [
            ("docs", "docs/old/docs", Error::IntoItself),
            ("docs", "docs/docs", Error::IntoItself),
            ("docs/old", "docs/old/x", Error::IntoItself),
            ("top", "docs", Error::IsADirectory),
            ("top", "empty", Error::IsADirectory),
            ("docs", "top", Error::NotADirectory),
            ("empty", "docs", Error::NotEmpty),
            ("docs/plan", "none/plan", Error::NotFound),
            ("docs/none", "x", Error::NotFound),
            ("docs/plan", "top/plan", Error::NotADirectory),
            ("docs/plan", "docs/", Error::BadName),
        ] {
            assert_eq!(volume.rename(&mut dev, &mut scratch, from, to), Err(error), "{from} -> {to}");
        }
        // Its own path: nothing to do.
        assert_eq!(volume.rename(&mut dev, &mut scratch, "docs/old", "docs/old"), Ok(()));
        assert!(dev.writes.is_empty());
        assert_eq!(volume.generation(), generation);
        assert_eq!(snapshot(&mut dev), before);
    }

    #[test]
    fn a_flat_volume_keeps_its_bytes_and_a_kernel_before_directories_mounts_it() {
        let (mut dev, mut volume, mut scratch) = fresh(64);
        volume.write(&mut dev, &mut scratch, "a", b"one").unwrap();
        volume.rename(&mut dev, &mut scratch, "a", "b").unwrap();
        for n in 0..9 {
            volume.write(&mut dev, &mut scratch, &format!("f{n}"), &[n]).unwrap();
        }
        // Entries keep bytes 60..64 zero and the length word its v1 value,
        // so a kernel from ADR-0205 to ADR-0208 mounts the newest state.
        let sb = committed_super(&mut dev, &volume);
        assert_eq!(u32_at(&sb, 20), 1);
        for block in 0..volume.directory_blocks {
            let raw = dev.block(volume.directory + block).to_vec();
            for entry in raw.chunks(ENTRY_BYTES) {
                assert_eq!(entry[60..64], [0; 4]);
            }
        }
        assert_eq!(pre_tree_kernel_mounts(&mut dev), Some(volume.generation()));
    }

    #[test]
    fn the_first_directory_seals_both_slots_against_a_kernel_before_directories() {
        let (mut dev, mut volume, mut scratch) = fresh(64);
        volume.write(&mut dev, &mut scratch, "a", b"one").unwrap();
        let before = volume.generation();
        assert_eq!(pre_tree_kernel_mounts(&mut dev), Some(before));
        dev.writes.clear();
        volume.mkdir(&mut dev, &mut scratch, "d").unwrap();
        // The seal in the other slot, the directory block, then the commit.
        assert_eq!(dev.writes.len(), 3);
        assert_eq!([dev.writes[0], dev.writes[2]], [1 - volume.slot, volume.slot]);
        assert_eq!(volume.generation(), before + 2);
        assert_eq!(pre_tree_kernel_mounts(&mut dev), None);
        assert_eq!(v0_kernel_mounts(&mut dev), None);
        // More changes with a directory on the volume need no second write.
        dev.writes.clear();
        volume.write(&mut dev, &mut scratch, "d/x", b"two").unwrap();
        assert_eq!(dev.writes.len(), 3);
        assert_eq!(pre_tree_kernel_mounts(&mut dev), None);
        // Once the last directory goes, the newest slot is one the older
        // kernel reads again.
        volume.remove(&mut dev, &mut scratch, "d/x").unwrap();
        volume.remove(&mut dev, &mut scratch, "d").unwrap();
        assert_eq!(pre_tree_kernel_mounts(&mut dev), Some(volume.generation()));
        // The seal needs two generations; with only one left, nothing is
        // written.
        let mut last = dev.clone();
        let mut near = Volume::mount(&mut last, &mut scratch).unwrap();
        near.generation = u64::MAX - 1;
        last.writes.clear();
        assert_eq!(near.mkdir(&mut last, &mut scratch, "d"), Err(Error::GenerationExhausted));
        assert!(last.writes.iter().all(|&lba| lba >= SLOTS), "{:?}", last.writes);
    }

    #[test]
    fn power_cut_at_every_write_of_the_first_directory() {
        let setup = |dev: &mut Mem, volume: &mut Volume, scratch: &mut [u8]| {
            volume.write(dev, scratch, "a", &pattern(700, 1)).unwrap();
        };
        // The seal, the directory block, the commit.
        let writes = power_cut_through_a_seal(setup, |d, v, s| v.mkdir(d, s, "d"), pre_tree_kernel_mounts);
        assert_eq!(writes, 3);
        // A file into a new directory in one change, from a directory that
        // spans blocks: sealed against both older kernels at once.
        let big = |dev: &mut Mem, volume: &mut Volume, scratch: &mut [u8]| {
            for n in 0..9 {
                volume.write(dev, scratch, &format!("f{n}"), &[n]).unwrap();
            }
        };
        power_cut_through_a_seal(big, |d, v, s| v.mkdir(d, s, "d"), pre_tree_kernel_mounts);
    }

    #[test]
    fn power_cut_at_every_write_of_tree_changes() {
        let setup = |dev: &mut Mem, v: &mut Volume, s: &mut [u8]| {
            v.mkdir(dev, s, "docs").unwrap();
            v.mkdir(dev, s, "docs/old").unwrap();
            v.write(dev, s, "docs/plan", &pattern(700, 2)).unwrap();
            v.write(dev, s, "docs/old/plan", &pattern(900, 3)).unwrap();
            v.mkdir(dev, s, "empty").unwrap();
        };
        let changes: [&dyn Fn(&mut Mem, &mut Volume, &mut [u8]) -> Result<(), Error>; 5] = [
            &|d, v, s| v.write(d, s, "docs/old/new", &pattern(1100, 4)),
            &|d, v, s| v.mkdir(d, s, "docs/more"),
            &|d, v, s| v.rename(d, s, "docs/old", "old"),
            &|d, v, s| v.rename(d, s, "docs/old/plan", "docs/plan"),
            &|d, v, s| v.remove(d, s, "empty"),
        ];
        for change in changes {
            power_cut_everywhere(setup, change);
        }
    }

    #[test]
    fn a_tree_that_breaks_the_rules_is_corrupt() {
        let (dev, _, _) = tree(48);
        // Rewrite the directory with the checksums fixed, so only the rule
        // can catch it.
        let tamper = |dev: &mut Mem, edit: &dyn Fn(&mut [Entry; MAX_FILES])| {
            let mut scratch = vec![0u8; BS];
            let mut volume = Volume::mount(dev, &mut scratch).unwrap();
            let mut entries = volume.entries.decoded();
            edit(&mut entries);
            let entries = Table::encoded(&entries);
            let count = directory_blocks(&entries, BS);
            let block = volume.allocate(count, &[]).unwrap();
            volume.commit_table(dev, &mut scratch, &entries, block, count).unwrap();
            Volume::mount(dev, &mut scratch).err()
        };
        let mut scratch = vec![0u8; BS];
        let mut probe = dev.clone();
        let volume = Volume::mount(&mut probe, &mut scratch).unwrap();
        let at = |path: &str| {
            let (parent, name) = resolve(&volume.entries, volume.root, path).unwrap();
            lookup(&volume.entries, volume.root, parent, name).unwrap()
        };
        let (docs, old, plan, top) = (at("docs"), at("docs/old"), at("docs/plan"), at("top"));
        let edits: [&dyn Fn(&mut [Entry; MAX_FILES]); 11] = [
            // A second directory with docs' id, so every parent still
            // resolves and only the id rule can catch it.
            &|e| e[top] = Entry { dir: true, first: e[docs].first, size: 0, count: 0, crc: 0, ..e[top] },
            // A parent that is no directory, or a file's id.
            &|e| e[plan].parent = 77,
            &|e| e[plan].parent = e[top].first as u16,
            // A cycle: docs inside its own child.
            &|e| e[docs].parent = e[old].first as u16,
            // Two directories with one id.
            &|e| e[old].first = e[docs].first,
            // A directory with contents, or with no id.
            &|e| e[old].size = 1,
            &|e| e[old].count = 1,
            &|e| e[old].crc = 1,
            &|e| e[old].first = 0,
            // Two names alike in one directory.
            &|e| e[old].name = e[plan].name,
            // A file in a directory that does not exist any more.
            &|e| e[docs] = Entry::EMPTY,
        ];
        for (n, edit) in edits.iter().enumerate() {
            let mut bad = dev.clone();
            assert_eq!(tamper(&mut bad, edit), Some(Error::Corrupt), "edit {n}");
        }
        // The same name in two directories is fine.
        let mut good = dev.clone();
        assert_eq!(tamper(&mut good, &|e| e[top].name = e[plan].name), None);
        // An entry whose kind byte is not 0, 1 or 2, or whose reserved byte
        // is set, is corrupt.
        for (at, value) in [(62, 3u8), (63, 1)] {
            let mut bad = dev.clone();
            let mut volume = Volume::mount(&mut bad, &mut scratch).unwrap();
            let entries = volume.entries;
            let count = directory_blocks(&entries, BS);
            let block = volume.allocate(count, &[]).unwrap();
            volume.commit_table(&mut bad, &mut scratch, &entries, block, count).unwrap();
            let raw = bad.block(block);
            raw[plan * ENTRY_BYTES + at] = value;
            let crc = crc32(raw);
            let mut sb = committed_super(&mut bad, &volume);
            sb[40..44].copy_from_slice(&crc.to_le_bytes());
            let fixed = crc32(&sb[..SUPER_BYTES]);
            sb[SUPER_BYTES..SUPER_BYTES + 4].copy_from_slice(&fixed.to_le_bytes());
            bad.block(volume.slot).copy_from_slice(&sb);
            assert_eq!(Volume::mount(&mut bad, &mut scratch).err(), Some(Error::Corrupt), "byte {at}");
        }
    }

    /// Fill a volume with files of `each` blocks while each still fits one
    /// run, then remove every other one: free space in holes, and no file
    /// split yet.
    fn holes<const FILES: usize>(dev: &mut Mem, volume: &mut VolumeOf<FILES>, scratch: &mut [u8], each: usize) -> usize {
        let mut n = 0;
        loop {
            let name = format!("f{n:02}");
            match volume.write(dev, scratch, &name, &pattern(each * BS - 7, n as u8)) {
                Ok(()) if records(volume) > 0 => {
                    volume.remove(dev, scratch, &name).unwrap();
                    break;
                }
                Ok(()) => n += 1,
                Err(Error::NoSpace | Error::DirectoryFull) => break,
                Err(other) => panic!("{other:?}"),
            }
        }
        for k in (1..n).step_by(2) {
            volume.remove(dev, scratch, &format!("f{k:02}")).unwrap();
        }
        n
    }

    type Many = VolumeOf<1024>;

    /// A volume with 80 holes of one block, and one that takes the directory
    /// twice.
    fn many_holes(dev: &mut Mem, scratch: &mut [u8]) -> Many {
        let mut volume = Many::mount(dev, scratch).unwrap();
        for n in 0..160 {
            volume.write(dev, scratch, &format!("f{n}"), &pattern(BS - 7, n as u8)).unwrap();
        }
        for n in (0..160).step_by(2) {
            volume.remove(dev, scratch, &format!("f{n}")).unwrap();
        }
        while let Some((_, length)) = volume.longest_free((0, 0)).filter(|run| run.1 > 60) {
            let name = format!("room{length}");
            volume.write(dev, scratch, &name, &pattern((length as usize - 50) * BS, 1)).unwrap();
        }
        volume
    }

    /// The free runs of the committed state, lowest first.
    fn free_runs<const FILES: usize>(volume: &VolumeOf<FILES>) -> Vec<(u64, u64)> {
        let mut runs = Vec::new();
        let mut start = None;
        for block in SLOTS..=volume.blocks {
            match (block < volume.blocks && volume.run_free(block, 1), start) {
                (true, None) => start = Some(block),
                (false, Some(first)) => {
                    runs.push((first, block - first));
                    start = None;
                }
                _ => {}
            }
        }
        runs
    }

    /// Where a file of `count` blocks goes when no one run holds it: the
    /// longest runs first, the lowest of equals, the last cut short.
    fn longest_first(free: &[(u64, u64)], count: u64) -> Vec<(u64, u64)> {
        let mut free = free.to_vec();
        free.sort_by_key(|&(first, length)| (u64::MAX - length, first));
        let mut left = count;
        let mut runs = Vec::new();
        for (first, length) in free {
            if left == 0 {
                break;
            }
            runs.push((first, length.min(left)));
            left -= length.min(left);
        }
        runs
    }

    fn runs_at<const FILES: usize>(volume: &VolumeOf<FILES>, path: &str) -> Vec<(u64, u64)> {
        let (parent, name) = resolve(&volume.entries, volume.root, path).unwrap();
        runs_of(&volume.entries, lookup(&volume.entries, volume.root, parent, name).unwrap(), volume.block_size).collect()
    }

    fn records<const FILES: usize>(volume: &VolumeOf<FILES>) -> usize {
        volume.extent_records()
    }

    /// A volume in holes, with `big` split across them.
    fn split(blocks: u64) -> (Mem, Volume, Vec<u8>, Vec<u8>) {
        let (mut dev, mut volume, mut scratch) = fresh(blocks);
        holes(&mut dev, &mut volume, &mut scratch, 2);
        let longest = free_runs(&volume).iter().map(|r| r.1).max().unwrap();
        let data = pattern((longest as usize + 2) * BS + 11, 9);
        volume.write(&mut dev, &mut scratch, "big", &data).unwrap();
        assert!(runs_at(&volume, "big").len() > 1);
        (dev, volume, scratch, data)
    }

    #[test]
    fn a_file_that_fits_no_single_run_goes_in_several() {
        let (mut dev, mut volume, mut scratch) = fresh(64);
        let made = holes(&mut dev, &mut volume, &mut scratch, 2);
        let free = free_runs(&volume);
        let longest = free.iter().map(|r| r.1).max().unwrap();
        // Two of the longest runs: the directory still finds a run of its
        // own once they are taken (a_split_file_leaves_room_for_its_directory
        // covers the case where it does not).
        let count = 2 * longest;
        let expect = longest_first(&free, count);
        assert!(expect.len() > 1 && volume.free_blocks() > count + 4, "{free:?}");
        assert!(!volume.tree);
        let free_before = volume.free_blocks();
        let data = pattern(count as usize * BS - 100, 7);
        volume.write(&mut dev, &mut scratch, "big", &data).unwrap();
        // The longest runs, in that order, and the rest of them in records.
        assert_eq!(runs_at(&volume, "big"), expect);
        assert_eq!(records(&volume), (expect.len() - 1).div_ceil(RUNS_PER_RECORD));
        assert_eq!(volume.free_blocks(), free_before - count);
        let mut out = vec![0u8; 8192];
        let n = volume.read(&mut dev, &mut scratch, "big", &mut out).unwrap();
        assert_eq!(out[..n], data[..]);
        // A kernel from before ADR-0209 would read the record as a file:
        // the volume is sealed against it.
        assert!(volume.tree);
        assert_eq!(pre_tree_kernel_mounts(&mut dev), None);
        let mounted = Volume::mount(&mut dev, &mut scratch).unwrap();
        assert_eq!(runs_at(&mounted, "big"), expect);
        let n = mounted.read(&mut dev, &mut scratch, "big", &mut out).unwrap();
        assert_eq!(out[..n], data[..]);
        let verified = mounted.verify(&mut dev, &mut scratch, |e, err| panic!("{} {err:?}", e.name())).unwrap();
        assert_eq!(verified.files as usize, made.div_ceil(2) + 1);
        // A file one run holds still takes one, and no record.
        let mut volume = mounted;
        volume.write(&mut dev, &mut scratch, "small", &pattern(BS, 3)).unwrap();
        assert_eq!(runs_at(&volume, "small").len(), 1);
        assert_eq!(records(&volume), (expect.len() - 1).div_ceil(RUNS_PER_RECORD));
    }

    #[test]
    fn a_flat_volume_with_no_split_file_keeps_its_bytes() {
        // A file that fits one run is placed as before ADR-0210: the same
        // blocks, the same entry bytes, and no seal.
        let (mut dev, mut volume, mut scratch) = fresh(48);
        volume.write(&mut dev, &mut scratch, "a", &pattern(3 * BS, 1)).unwrap();
        volume.write(&mut dev, &mut scratch, "b", &pattern(BS + 1, 2)).unwrap();
        assert_eq!(runs_at(&volume, "a"), vec![(3, 3)]);
        assert_eq!(runs_at(&volume, "b"), vec![(4 + 3, 2)]);
        assert!(!volume.tree);
        assert_eq!(pre_tree_kernel_mounts(&mut dev), Some(volume.generation()));
        assert_eq!(v0_kernel_mounts(&mut dev), Some(volume.generation()));
    }

    #[test]
    fn records_go_with_their_file() {
        let (mut dev, mut volume, mut scratch, data) = split(64);
        let mut out = vec![0u8; 8192];
        let free = volume.free_blocks();
        let count = blocks_for(data.len() as u64, BS);
        // Replaced by contents one run holds: no records, and with no
        // directory left the volume is readable to older kernels again.
        volume.write(&mut dev, &mut scratch, "big", b"short").unwrap();
        assert_eq!((records(&volume), runs_at(&volume, "big").len()), (0, 1));
        assert_eq!(volume.free_blocks(), free + count - 1);
        assert!(!volume.tree);
        assert_eq!(pre_tree_kernel_mounts(&mut dev), Some(volume.generation()));
        // Split again, then a file moved over it takes its place.
        volume.write(&mut dev, &mut scratch, "big", &data).unwrap();
        assert!(records(&volume) > 0);
        volume.write(&mut dev, &mut scratch, "note", b"over").unwrap();
        volume.rename(&mut dev, &mut scratch, "note", "big").unwrap();
        assert_eq!(records(&volume), 0);
        let n = volume.read(&mut dev, &mut scratch, "big", &mut out).unwrap();
        assert_eq!(&out[..n], b"over");
        Volume::mount(&mut dev, &mut scratch).unwrap();
        // A split file keeps its records when it moves to a directory.
        volume.write(&mut dev, &mut scratch, "big", &data).unwrap();
        let runs = runs_at(&volume, "big");
        let kept = records(&volume);
        volume.mkdir(&mut dev, &mut scratch, "d").unwrap();
        volume.rename(&mut dev, &mut scratch, "big", "d/big").unwrap();
        assert_eq!((runs_at(&volume, "d/big"), records(&volume)), (runs, kept));
        let mut volume = Volume::mount(&mut dev, &mut scratch).unwrap();
        let n = volume.read(&mut dev, &mut scratch, "d/big", &mut out).unwrap();
        assert_eq!(out[..n], data[..]);
        // Removed, its records go too.
        let free = volume.free_blocks();
        volume.remove(&mut dev, &mut scratch, "d/big").unwrap();
        assert_eq!(records(&volume), 0);
        assert_eq!(volume.free_blocks(), free + count);
        Volume::mount(&mut dev, &mut scratch).unwrap();
    }

    #[test]
    fn a_file_in_too_many_runs_is_refused_and_writes_nothing() {
        // One-block holes: every block of a large file is a run of its own.
        let (mut dev, _, mut scratch) = fresh(480);
        let volume = many_holes(&mut dev, &mut scratch);
        assert!(free_runs(&volume).len() > MAX_RUNS + 2, "{:?}", free_runs(&volume));
        let mut most = 0;
        let mut refused = None;
        for count in 1..=volume.free_blocks() {
            let mut trial = dev.clone();
            let mut trial_volume = Many::mount(&mut trial, &mut scratch).unwrap();
            trial.writes.clear();
            let data = pattern(count as usize * BS, count as u8);
            match trial_volume.write(&mut trial, &mut scratch, "big", &data) {
                Ok(()) => {
                    let runs = runs_at(&trial_volume, "big");
                    assert!(runs.len() <= MAX_RUNS);
                    assert_eq!(records(&trial_volume), (runs.len() - 1).div_ceil(RUNS_PER_RECORD));
                    let mounted = Many::mount(&mut trial, &mut scratch).unwrap();
                    let mut out = vec![0u8; count as usize * BS];
                    mounted.read(&mut trial, &mut scratch, "big", &mut out).unwrap();
                    assert_eq!(out, data);
                    most = most.max(runs.len());
                }
                Err(error) => {
                    assert!(trial.writes.is_empty(), "{error:?}");
                    let left = Many::mount(&mut trial, &mut scratch).unwrap();
                    assert_eq!(snapshot_of(&left, &mut trial), snapshot_of(&volume, &mut dev.clone()));
                    refused = Some((count, error));
                    break;
                }
            }
        }
        // The runs grow to the limit and no further.
        assert_eq!(most, MAX_RUNS);
        let (count, error) = refused.unwrap();
        assert_eq!(error, Error::TooFragmented, "at {count} of {} free", volume.free_blocks());
    }

    /// The generation a kernel from before ADR-0557 would mount: it takes
    /// `SPLIT` for a part of the length, and a file has 5 records at most.
    fn few_runs_kernel_mounts(dev: &mut Mem) -> Option<u64> {
        let mut read = |slot: u64| {
            let (size, blocks) = (dev.size, dev.blocks());
            let raw = dev.block(slot);
            (u32_at(raw, 20) & SPLIT == 0).then(|| Super::read(raw, size, blocks, 1024)).flatten()
        };
        (0..SLOTS).filter_map(&mut read).map(|found| found.generation).max()
    }

    #[test]
    fn a_file_in_more_runs_than_older_kernels_read_is_kept_from_them() {
        let (mut dev, _, mut scratch) = fresh(480);
        let mut volume = many_holes(&mut dev, &mut scratch);
        // As many as they read: nothing is said.
        let whole = dev.clone();
        let blocks = (1..).find(|&blocks| {
            let mut trial = whole.clone();
            let mut trying = Many::mount(&mut trial, &mut scratch).unwrap();
            trying.write(&mut trial, &mut scratch, "big", &pattern(blocks * BS, 2)).unwrap();
            runs_at(&trying, "big").len() == 17
        }).unwrap();
        volume.write(&mut dev, &mut scratch, "few", &pattern((blocks - 1) * BS, 1)).unwrap();
        assert_eq!((runs_at(&volume, "few").len(), few_runs_kernel_mounts(&mut dev)), (16, Some(volume.generation())));
        volume.remove(&mut dev, &mut scratch, "few").unwrap();
        // One more, with the power gone at each write: they mount the state
        // before it or nothing, and this one that or the new one.
        let before = snapshot_of(&volume, &mut dev);
        let (newest, data) = (volume.generation(), pattern(blocks * BS, 2));
        let whole = dev.clone();
        let mut writes = 0;
        loop {
            let mut trial = whole.clone();
            let mut trying = Many::mount(&mut trial, &mut scratch).unwrap();
            trial.writes_left = Some(writes);
            let done = trying.write(&mut trial, &mut scratch, "big", &data).is_ok();
            (trial.writes_left, trial.fail_read) = (None, None);
            let mut mounted = Many::mount(&mut trial, &mut scratch).unwrap();
            assert!(few_runs_kernel_mounts(&mut trial).is_none_or(|old| old == newest && mounted.find("big").is_none()));
            if !done {
                // The last write may have come whole.
                assert!(mounted.find("big").is_some() || snapshot_of(&mounted, &mut trial) == before);
                writes += 1;
                continue;
            }
            assert_eq!((runs_at(&mounted, "big").len(), few_runs_kernel_mounts(&mut trial)), (17, None));
            let mut out = vec![0; data.len()];
            mounted.read(&mut trial, &mut scratch, "big", &mut out).unwrap();
            assert!(out == data);
            // Written a part at a time it goes there too, and leaves room for
            // the directory.
            let data = pattern((blocks + 12) * BS, 3);
            let mut out = vec![0; data.len()];
            let mut parts = whole.clone();
            let mut volume = Many::mount(&mut parts, &mut scratch).unwrap();
            volume.draft(1).unwrap();
            for part in data.chunks(3 * BS) {
                volume.append(&mut parts, &mut scratch, 1, part).unwrap();
            }
            volume.finish(&mut parts, &mut scratch, 1, "big").unwrap();
            assert!(runs_at(&volume, "big").len() > 16 && few_runs_kernel_mounts(&mut parts).is_none(), "{}", runs_at(&volume, "big").len());
            Many::mount(&mut parts, &mut scratch).unwrap().read(&mut parts, &mut scratch, "big", &mut out).unwrap();
            assert!(out == data);
            // Without its mark it is not what a commit writes.
            let mut bad = trial.clone();
            let slot = mounted.slot;
            let sb = Super::read(bad.block(slot), BS, 480, 1024).unwrap();
            Super { split: false, ..sb }.encode(bad.block(slot));
            assert_eq!(Many::mount(&mut bad, &mut scratch).err(), Some(Error::Corrupt));
            // It is gone: once mounted again, the next change says so.
            mounted.remove(&mut trial, &mut scratch, "big").unwrap();
            let mut mounted = Many::mount(&mut trial, &mut scratch).unwrap();
            assert_eq!((mounted.split, few_runs_kernel_mounts(&mut trial)), (false, None));
            mounted.mkdir(&mut trial, &mut scratch, "d").unwrap();
            assert_eq!(few_runs_kernel_mounts(&mut trial), Some(mounted.generation()));
            break;
        }
        assert!(writes > 17);
    }

    #[test]
    fn a_split_file_leaves_room_for_its_directory() {
        // Every free block but one directory's worth is taken in runs; the
        // directory still needs a run of its own, kept before the file.
        let (mut dev, mut volume, mut scratch) = fresh(64);
        holes(&mut dev, &mut volume, &mut scratch, 2);
        let directory = directory_blocks(&volume.entries, BS) + 1;
        let count = volume.free_blocks() - directory;
        let mut trial = dev.clone();
        let mut trial_volume = Volume::mount(&mut trial, &mut scratch).unwrap();
        let data = pattern(count as usize * BS, 4);
        trial_volume.write(&mut trial, &mut scratch, "big", &data).unwrap();
        let kept = (trial_volume.directory, trial_volume.directory_blocks);
        let runs = runs_at(&trial_volume, "big");
        assert!(runs.len() > 1 && runs.iter().all(|&run| !overlaps(run, kept)));
        // Taken longest first with nothing kept, the runs would have left
        // no run the directory fits in.
        let free = free_runs(&volume);
        let greedy = longest_first(&free, count);
        let left = free.iter().any(|&(first, length)| {
            length >= kept.1
                && (first..=first + length - kept.1)
                    .any(|at| greedy.iter().all(|&run| !overlaps(run, (at, kept.1))))
        });
        assert!(!left, "{free:?} {greedy:?}");
        let mut out = vec![0u8; data.len()];
        Volume::mount(&mut trial, &mut scratch)
            .unwrap()
            .read(&mut trial, &mut scratch, "big", &mut out)
            .unwrap();
        assert_eq!(out, data);
        assert_eq!(trial_volume.free_blocks(), volume.free_blocks() - count);
        // With more than the free blocks, nothing is written.
        let mut trial = dev.clone();
        let mut trial_volume = Volume::mount(&mut trial, &mut scratch).unwrap();
        trial.writes.clear();
        let data = pattern((volume.free_blocks() as usize + 1) * BS, 5);
        assert_eq!(trial_volume.write(&mut trial, &mut scratch, "big", &data), Err(Error::NoSpace));
        assert!(trial.writes.is_empty());
    }

    #[test]
    fn a_disk_is_told_what_a_read_and_a_copy_take() {
        struct Asked {
            disk: Mem,
            /// The last request: who, the room and the blocks.
            last: (u64, usize, u64),
        }
        impl Disk for Asked {
            fn block_size(&self) -> usize { self.disk.block_size() }
            fn blocks(&self) -> u64 { self.disk.blocks() }
            fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> { self.disk.read(lba, block) }
            fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> { self.disk.write(lba, block) }
            fn flush(&mut self) -> Result<(), IoError> { self.disk.flush() }
            fn ready(&mut self, who: u64, room: usize, spans: &Spans<'_>) -> bool {
                self.last = (who, room, 0);
                spans(&mut |_, count| self.last.2 += count);
                false
            }
        }
        let mut scratch = vec![0; BS];
        let mut dev = Asked { disk: Mem::new(4096, BS), last: (0, 0, 0) };
        format(&mut dev, &mut scratch).unwrap();
        let mut volume = Volume::mount(&mut dev, &mut scratch).unwrap();
        volume.write(&mut dev, &mut scratch, "a", &[1; 10 * BS + 1]).unwrap();
        assert!(!volume.ready(&mut dev, 5, "a", false));
        assert_eq!(dev.last, (5, 0, 11));
        assert!(!volume.ready(&mut dev, 6, "a", true));
        assert_eq!(dev.last, (6, 11 + COMMIT_ROOM, 11));
        // A copy never writes more than was said.
        let before = (dev.disk.writes.len(), dev.disk.flushes);
        volume.write(&mut dev, &mut scratch, "b", &[1; 10 * BS + 1]).unwrap();
        assert!(dev.disk.writes.len() - before.0 + dev.disk.flushes - before.1 <= dev.last.1);
        // Nothing waits for what is not there, or for a disk without a queue.
        assert!(volume.ready(&mut dev, 7, "none", true) && dev.last.0 == 6);
        assert!(volume.ready(&mut dev.disk, 7, "a", true) && !dev.progress().waits());
    }

    #[test]
    fn power_cut_at_every_write_of_a_split_file() {
        let setup = |dev: &mut Mem, v: &mut Volume, s: &mut [u8]| {
            holes(dev, v, s, 2);
        };
        // A file one block longer than the longest hole.
        let (mut dev, mut volume, mut scratch) = fresh(48);
        setup(&mut dev, &mut volume, &mut scratch);
        let longest = free_runs(&volume).iter().map(|r| r.1).max().unwrap() as usize;
        let size = longest * BS + 5;
        let big = |d: &mut Mem, v: &mut Volume, s: &mut [u8]| v.write(d, s, "big", &pattern(size, 6));
        // The first split file seals a flat volume against older kernels:
        // the seal, the data, the directory, the commit.
        let writes = power_cut_through_a_seal(setup, big, pre_tree_kernel_mounts);
        assert!(writes > 1 + longest + 1 + 1, "{writes}");
        // On a sealed volume: a split file written, replaced, moved, removed.
        let sealed = |dev: &mut Mem, v: &mut Volume, s: &mut [u8]| {
            holes(dev, v, s, 2);
            v.write(dev, s, "big", &pattern(size, 6)).unwrap();
            assert!(records(v) > 0);
        };
        let changes: [&dyn Fn(&mut Mem, &mut Volume, &mut [u8]) -> Result<(), Error>; 5] = [
            &|d, v, s| v.write(d, s, "more", &pattern(size, 7)),
            &|d, v, s| v.write(d, s, "big", &pattern(BS, 8)),
            &|d, v, s| v.rename(d, s, "f00", "big"),
            &|d, v, s| v.rename(d, s, "big", "moved"),
            &|d, v, s| v.remove(d, s, "big"),
        ];
        for change in changes {
            power_cut_everywhere(sealed, change);
        }
    }

    #[test]
    fn records_that_break_the_rules_are_corrupt() {
        let (dev, volume, _, _) = split(64);
        let big = {
            let (parent, name) = resolve(&volume.entries, volume.root, "big").unwrap();
            lookup(&volume.entries, volume.root, parent, name).unwrap()
        };
        let first = volume.entries.iter().position(|e| e.record).unwrap();
        let other = volume.entries.iter().position(|e| e.file() && e.name() == "f00").unwrap();
        let free = free_runs(&volume)[0];
        let tamper = |dev: &mut Mem, edit: &dyn Fn(&mut [Entry; MAX_FILES])| {
            let mut scratch = vec![0u8; BS];
            let mut volume = Volume::mount(dev, &mut scratch).unwrap();
            let mut entries = volume.entries.decoded();
            edit(&mut entries);
            let entries = Table::encoded(&entries);
            let count = directory_blocks(&entries, BS);
            let mut avoid: Vec<(u64, u64)> = entries.iter().flat_map(|e| if e.file() { [(e.first, e.count), (0, 0), (0, 0)] } else { e.runs }).filter(|run| run.1 != 0).collect();
            avoid.push(free);
            let block = volume.allocate(count, &avoid).unwrap();
            volume.commit_table(dev, &mut scratch, &entries, block, count).unwrap();
            Volume::mount(dev, &mut scratch).err()
        };
        let with_record = |e: &mut [Entry; MAX_FILES], record: Entry| {
            let slot = e.iter().position(|e| !e.occupied()).unwrap();
            e[slot] = record;
        };
        // A record of a free run, for an owner that cannot have one.
        let stray = |owner: usize| Entry { record: true, parent: owner as u16, runs: [free, (0, 0), (0, 0)], ..Entry::EMPTY };
        let edits: [&dyn Fn(&mut [Entry; MAX_FILES]); 12] = [
            // A record whose owner is a free slot, past the directory, a
            // record, a directory, or a file with no contents.
            &|e| with_record(e, stray(MAX_FILES - 1)),
            &|e| with_record(e, stray(300)),
            &|e| with_record(e, stray(first)),
            &|e| {
                e[other] = Entry { dir: true, size: 0, first: 77, count: 0, crc: 0, ..e[other] };
                with_record(e, stray(other));
            },
            &|e| {
                e[other] = Entry { size: 0, first: 0, count: 0, crc: crc32(&[]), ..e[other] };
                with_record(e, stray(other));
            },
            // The same with the owner itself as it is: a sound record of a
            // free run, but the owner's runs no longer add up.
            &|e| with_record(e, stray(big)),
            // A run over another file, over the directory, past the end,
            // or into the slots.
            &|e| e[first].runs[0].0 = e[other].first,
            &|e| e[first].runs[0] = (0, 1),
            &|e| e[first].runs[0].0 = 64 - e[first].runs[0].1 + 1,
            // Runs that add up to more or less than the size.
            &|e| e[first].runs[0].1 += 1,
            &|e| e[big].count -= 1,
            // A run a second time in a record of the same file, so the
            // total is off and the blocks are used twice.
            &|e| with_record(e, Entry { record: true, parent: big as u16, runs: [free, (0, 0), (0, 0)], ..Entry::EMPTY }),
        ];
        for (n, edit) in edits.iter().enumerate() {
            let mut bad = dev.clone();
            assert_eq!(tamper(&mut bad, edit), Some(Error::Corrupt), "edit {n}");
        }
        // Byte rules: a record's reserved bytes, a zero first run, and a
        // run after a zero run.
        let mut scratch = vec![0u8; BS];
        let mut probe = dev.clone();
        let committed = Volume::mount(&mut probe, &mut scratch).unwrap();
        let block = committed.directory + (first / per_block(BS)) as u64;
        let at = (first % per_block(BS)) * ENTRY_BYTES;
        for (byte, value) in [(2usize, 1u8), (7, 1), (56, 1), (61, 1), (63, 1), (16, 0), (17, 0)] {
            let mut bad = dev.clone();
            let raw = bad.block(block);
            if value == 0 {
                // The first run's count gone: a zero run first.
                raw[at + 16..at + 24].fill(0);
            } else {
                raw[at + byte] = value;
            }
            let mut fixed = vec![0u8; 0];
            fixed.extend(
                (0..committed.directory_blocks).flat_map(|b| bad.block(committed.directory + b).to_vec()),
            );
            let crc = crc32(&fixed);
            let mut sb = committed_super(&mut bad, &committed);
            sb[40..44].copy_from_slice(&crc.to_le_bytes());
            let own = crc32(&sb[..SUPER_BYTES]);
            sb[SUPER_BYTES..SUPER_BYTES + 4].copy_from_slice(&own.to_le_bytes());
            bad.block(committed.slot).copy_from_slice(&sb);
            assert_eq!(Volume::mount(&mut bad, &mut scratch).err(), Some(Error::Corrupt), "byte {byte}");
        }
        // A run after a zero run, decoded on its own.
        let mut raw = [0u8; ENTRY_BYTES];
        Entry { record: true, parent: 1, runs: [(9, 1), (0, 0), (12, 1)], ..Entry::EMPTY }.encode(&mut raw);
        assert_eq!(Entry::decode(&raw), Err(Error::Corrupt));
        Entry { record: true, parent: 1, runs: [(9, 1), (12, 1), (0, 0)], ..Entry::EMPTY }.encode(&mut raw);
        assert!(Entry::decode(&raw).unwrap().record);
        raw[40] = 1; // a zero run's first block set
        assert_eq!(Entry::decode(&raw), Err(Error::Corrupt));
        // A record under a superblock without TREE.
        let mut bad = dev.clone();
        let mounted = Volume::mount(&mut bad, &mut scratch).unwrap();
        let mut sb = committed_super(&mut bad, &mounted);
        let word = u32_at(&sb, 20) & !TREE;
        sb[20..24].copy_from_slice(&word.to_le_bytes());
        let own = crc32(&sb[..SUPER_BYTES]);
        sb[SUPER_BYTES..SUPER_BYTES + 4].copy_from_slice(&own.to_le_bytes());
        bad.block(mounted.slot).copy_from_slice(&sb);
        assert_eq!(Volume::mount(&mut bad, &mut scratch).err(), Some(Error::Corrupt));
        // Untouched, it mounts.
        let mut good = dev.clone();
        assert_eq!(tamper(&mut good, &|_| {}), None);
    }

    /// A volume whose only file `f` lies in one-block runs as `records`
    /// say: each record holds `per[i]` runs. It mounts or it does not.
    fn records_shaped(per: &[usize]) -> Option<Error> {
        let (mut dev, mut volume, mut scratch) = fresh(256);
        let mut entries = [Entry::EMPTY; MAX_FILES];
        let mut next = 10u64;
        let mut take = || {
            next += 2;
            (next, 1)
        };
        let runs = 1 + per.iter().sum::<usize>();
        entries[0] = Entry { size: runs as u64 * BS as u64, first: 0, count: 1, ..named("f", 0) };
        entries[0].first = take().0;
        for (at, &n) in per.iter().enumerate() {
            let mut record = Entry { record: true, parent: 0, ..Entry::EMPTY };
            for run in record.runs.iter_mut().take(n) {
                *run = take();
            }
            entries[1 + at] = record;
        }
        let entries = Table::encoded(&entries);
        let count = directory_blocks(&entries, BS);
        volume.split = per.len() > FEW_RECORDS;
        volume.commit_table(&mut dev, &mut scratch, &entries, 200, count).unwrap();
        Volume::mount(&mut dev, &mut scratch).err()
    }

    #[test]
    fn a_file_has_at_most_its_records_and_all_but_the_last_full() {
        // 64 runs in 21 full records mount.
        assert_eq!(records_shaped(&[3; MAX_RECORDS]), None);
        assert_eq!(records_shaped(&[3, 3, 1]), None);
        // One record more, though every run is sound and they add up.
        assert_eq!(records_shaped(&[3; MAX_RECORDS + 1]), Some(Error::Corrupt));
        // A record before the last that is not full.
        assert_eq!(records_shaped(&[2, 1]), Some(Error::Corrupt));
        assert_eq!(records_shaped(&[3, 1, 3]), Some(Error::Corrupt));
        // A record with no run at all, as bytes.
        let mut raw = [0u8; ENTRY_BYTES];
        raw[62] = 2;
        assert_eq!(Entry::decode(&raw), Err(Error::Corrupt));
    }

    #[test]
    fn records_past_the_last_file_are_part_of_the_directory() {
        // Fill every free slot below the last file with empty files, so the
        // split file and its records go past all of them.
        let (mut dev, mut volume, mut scratch) = fresh(64);
        holes(&mut dev, &mut volume, &mut scratch, 2);
        let last = volume.entries.iter().rposition(|e| e.used()).unwrap();
        for at in 0..last {
            if !volume.entries.get(at).occupied() {
                volume.write(&mut dev, &mut scratch, &format!("z{at:02}"), &[]).unwrap();
            }
        }
        // Then up to the last slot of a directory block, so the records
        // start the next block.
        let mut at = last + 1;
        while at % per_block(BS) != per_block(BS) - 1 {
            volume.write(&mut dev, &mut scratch, &format!("z{at:02}"), &[]).unwrap();
            at += 1;
        }
        let last = at - 1;
        let longest = free_runs(&volume).iter().map(|r| r.1).max().unwrap();
        let data = pattern(longest as usize * BS * 2, 5);
        volume.write(&mut dev, &mut scratch, "big", &data).unwrap();
        let record = volume.entries.iter().rposition(|e| e.record).unwrap();
        assert_eq!(volume.entries.iter().rposition(|e| e.used()), Some(last + 1));
        assert!(record / per_block(BS) > (last + 1) / per_block(BS), "{record} {last}");
        assert_eq!(volume.directory_blocks, blocks_for(((record + 1) * ENTRY_BYTES) as u64, BS));
        let mounted = Volume::mount(&mut dev, &mut scratch).unwrap();
        let mut out = vec![0u8; data.len()];
        mounted.read(&mut dev, &mut scratch, "big", &mut out).unwrap();
        assert_eq!(out, data);
    }

    #[test]
    fn a_single_file_measurement_checks_fragmented_bytes_and_reports_actual_crc() {
        let (mut dev, volume, mut scratch, expected) = split(64);
        let entry = volume.find("big").unwrap();
        let other = volume.files().find(|e| e.name() != "big" && e.count > 0).unwrap();
        dev.fail_read = Some(other.first);
        let before = dev.bytes.clone();
        assert_eq!(volume.measure_file(&mut dev, &mut scratch, "big"), Ok((entry, crc32(&expected))));
        assert_eq!(dev.bytes, before);
        let runs = runs_at(&volume, "big");
        assert!(runs.len() > 1);
        dev.block(runs[1].0)[0] ^= 0x01;
        let mut damaged = expected;
        damaged[runs[0].1 as usize * BS] ^= 0x01;
        let measured = volume.measure_file(&mut dev, &mut scratch, "big").unwrap();
        assert_eq!(measured.0, entry);
        assert_eq!(measured.1, crc32(&damaged));
        assert_ne!(measured.1, entry.crc);
        dev.fail_read = Some(runs[1].0);
        assert_eq!(volume.measure_file(&mut dev, &mut scratch, "big"), Err(Error::Io));
    }

    #[test]
    fn region_crosses_fragmented_runs_without_touching_earlier_or_later_blocks() {
        let (mut dev, volume, mut scratch, expected) = split(64);
        let runs = runs_at(&volume, "big");
        assert!(runs.len() > 1);
        let (first, count) = runs[0];
        let offset = (count - 1) * BS as u64;
        let length = BS as u64 + 7;
        let entry = volume.find("big").unwrap();
        assert!(offset + length <= entry.size);
        let mut bytes = Vec::new();
        // Reading exactly the tail of run 0 and the start of run 1 only.
        let snapshot = dev.bytes.clone();
        if count > 1 { dev.fail_read = Some(first); }
        let crc = volume.stream_region(&mut dev, &mut scratch, "big", offset, length, |at, data| {
            assert_eq!(at, offset + bytes.len() as u64);
            bytes.extend_from_slice(data);
        }).unwrap();
        assert_eq!(bytes.as_slice(), &expected[offset as usize..(offset + length) as usize]);
        assert_eq!(crc, crc32(&bytes));
        assert_eq!(dev.bytes, snapshot);
        assert_eq!(volume.stream_region(&mut dev, &mut scratch, "big", 1, 1, |_, _| panic!("misaligned")),
            Err(Error::BufferTooSmall));
        assert_eq!(volume.stream_region(&mut dev, &mut scratch, "big", 0, entry.size + 1, |_, _| panic!("overrun")),
            Err(Error::BufferTooSmall));
    }

    #[test]
    fn verify_reads_every_run_of_a_split_file() {
        let (mut dev, volume, mut scratch, _) = split(64);
        let runs = runs_at(&volume, "big");
        assert!(runs.len() > 1);
        // Damage the last block of the second run.
        let (first, count) = runs[1];
        dev.block(first + count - 1)[0] ^= 1;
        let mut named = Vec::new();
        let verified = volume
            .verify(&mut dev, &mut scratch, |e, error| named.push((e.name().to_string(), error)))
            .unwrap();
        assert_eq!(verified.bad, 1);
        assert_eq!(named, vec![("big".to_string(), Error::Corrupt)]);
        let mut out = vec![0u8; 8192];
        assert_eq!(volume.read(&mut dev, &mut scratch, "big", &mut out), Err(Error::Corrupt));
    }

    #[test]
    fn the_tree_bit_must_match_the_directory() {
        let reseal = |dev: &mut Mem, volume: &Volume| {
            let mut sb = committed_super(dev, volume);
            let word = u32_at(&sb, 20) ^ TREE;
            sb[20..24].copy_from_slice(&word.to_le_bytes());
            let crc = crc32(&sb[..SUPER_BYTES]);
            sb[SUPER_BYTES..SUPER_BYTES + 4].copy_from_slice(&crc.to_le_bytes());
            dev.block(volume.slot).copy_from_slice(&sb);
        };
        let mut scratch = vec![0u8; BS];
        // A tree without the bit would let an older kernel mount it: a
        // superblock no commit writes, reported, not repaired.
        let (mut dev, volume, _) = tree(48);
        reseal(&mut dev, &volume);
        assert_eq!(Volume::mount(&mut dev, &mut scratch).err(), Some(Error::Corrupt));
        // A flat volume with the bit is a seal: it mounts, an older kernel
        // does not read that slot, and the next commit clears the bit.
        let (mut dev, mut volume, _) = fresh(48);
        volume.write(&mut dev, &mut scratch, "a", b"1").unwrap();
        let newest = volume.generation();
        reseal(&mut dev, &volume);
        let mut sealed = Volume::mount(&mut dev, &mut scratch).unwrap();
        assert!(sealed.tree);
        assert_eq!(sealed.generation(), newest);
        assert_eq!(pre_tree_kernel_mounts(&mut dev), Some(newest - 1));
        sealed.write(&mut dev, &mut scratch, "b", b"2").unwrap();
        assert!(!sealed.tree);
        assert_eq!(pre_tree_kernel_mounts(&mut dev), Some(newest + 1));
    }

    #[test]
    fn verify_reads_files_in_every_directory() {
        let (mut dev, volume, mut scratch) = tree(48);
        let mut seen = Vec::new();
        let damaged = volume.find("docs/old/plan").unwrap();
        dev.block(damaged.first)[0] ^= 1;
        let verified = volume
            .verify(&mut dev, &mut scratch, |entry, error| {
                let mut buf = [0u8; PATH_BYTES];
                seen.push((volume.path(entry, &mut buf).unwrap().to_string(), error));
            })
            .unwrap();
        assert_eq!((verified.files, verified.bad), (3, 1));
        assert_eq!(verified.bytes, 300 + 700 + 900);
        assert_eq!(seen, [("docs/old/plan".to_string(), Error::Corrupt)]);
    }

    /// A mounted volume and every change keep, in each slot, bytes that
    /// `Entry::decode` accepts and that `get` reads as decode would: the
    /// fast read is only ever given what the checked one took (ADR-0219).
    #[test]
    fn table_holds_what_decode_accepts() {
        let agrees = |volume: &Volume| {
            for (index, raw) in volume.entries.0.iter().enumerate() {
                let decoded = Entry::decode(raw).expect("every slot decodes");
                assert_eq!(volume.entries.get(index), decoded);
                assert_eq!(occupied(raw), decoded.occupied());
                let mut again = [0u8; ENTRY_BYTES];
                decoded.encode(&mut again);
                assert_eq!(&again, raw);
            }
        };
        let (mut dev, mut volume, mut scratch, _) = split(64);
        assert!(records(&volume) > 0);
        agrees(&volume);
        volume.mkdir(&mut dev, &mut scratch, "docs").unwrap();
        volume.write(&mut dev, &mut scratch, "docs/plan", b"plan").unwrap();
        volume.rename(&mut dev, &mut scratch, "docs/plan", "docs/done").unwrap();
        agrees(&volume);
        volume.remove(&mut dev, &mut scratch, "big").unwrap();
        agrees(&volume);
        let mounted = Volume::mount(&mut dev, &mut scratch).unwrap();
        assert_eq!(mounted.entries, volume.entries);
        agrees(&mounted);
    }

    /// Wherever `decode` accepts bytes, `parse` reads the same entry, and
    /// `occupied` says what the entry does; checked over valid entries of
    /// each kind with every byte changed to many values.
    #[test]
    fn parse_matches_decode_wherever_decode_accepts() {
        let mut file = [0u8; ENTRY_BYTES];
        Entry { size: 5, first: 9, count: 1, crc: 7, ..named("a.txt", 3) }.encode(&mut file);
        let mut dir = [0u8; ENTRY_BYTES];
        Entry { first: 4, dir: true, ..named("docs", 0) }.encode(&mut dir);
        let mut record = [0u8; ENTRY_BYTES];
        Entry { record: true, parent: 2, runs: [(9, 1), (12, 3), (0, 0)], ..Entry::EMPTY }.encode(&mut record);
        let (mut accepted, mut refused) = (0, 0);
        for base in [file, dir, record, [0u8; ENTRY_BYTES]] {
            for at in 0..ENTRY_BYTES {
                for value in [0u8, 1, 2, 3, b'/', b'a', 0x7f, 0x80, 0xff] {
                    let mut raw = base;
                    raw[at] = value;
                    match Entry::decode(&raw) {
                        Ok(entry) => {
                            accepted += 1;
                            assert_eq!(Entry::parse(&raw), entry, "byte {at} = {value}");
                            assert_eq!(occupied(&raw), entry.occupied(), "byte {at} = {value}");
                        }
                        Err(_) => refused += 1,
                    }
                }
            }
        }
        assert!(accepted > 1000 && refused > 100, "{accepted} {refused}");
    }

    /// The directory a volume holds, and each working copy a change makes,
    /// is the directory's bytes on disk and little more (ADR-0219).
    #[test]
    fn a_second_placement_in_the_same_copy_matches_a_fresh_copy() {
        // `write` places a file twice in one working copy, taking the first
        // placement's records out in between (ADR-0221). Whatever the table
        // and the two placements, that ends where placing once into a fresh
        // copy of the table ends.
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rnd = |m: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % m
        };
        let runs = |rnd: &mut dyn FnMut(u64) -> u64| {
            let n = rnd(MAX_RUNS as u64 + 1) as usize;
            let mut r = [(0u64, 0u64); MAX_RUNS];
            for (i, run) in r.iter_mut().enumerate().take(n) {
                *run = (100 + 10 * i as u64, 1 + rnd(4));
            }
            (r, n)
        };
        let (mut fewer, mut full) = (0, 0);
        for _ in 0..20_000 {
            let mut base = Table::<MAX_FILES>::EMPTY;
            let fill = 90 + rnd(11);
            for slot in 0..MAX_FILES {
                if rnd(100) < fill {
                    base.set(slot, &named(&format!("f{slot}"), 0));
                }
            }
            let index = rnd(MAX_FILES as u64) as usize;
            if rnd(2) == 0 {
                base.set(index, &Entry::EMPTY);
            }
            clear_records(&mut base, index);
            let file = Entry { size: 1, ..named("x", 0) };
            let (first, n1) = runs(&mut rnd);
            let (second, n2) = runs(&mut rnd);
            let mut fresh = base;
            let expected = put_file(&mut fresh, index, file, &second[..n2]);
            let mut same = base;
            if put_file(&mut same, index, file, &first[..n1]).is_err() {
                continue;
            }
            clear_records(&mut same, index);
            let got = put_file(&mut same, index, file, &second[..n2]);
            assert_eq!(got, expected);
            if got.is_ok() {
                assert_eq!(same, fresh);
            } else {
                full += 1;
            }
            let records = |n: usize| n.saturating_sub(1).div_ceil(RUNS_PER_RECORD);
            fewer += usize::from(records(n2) < records(n1));
        }
        assert!(fewer > 1000 && full > 0, "{fewer} {full}");
    }

    #[test]
    fn mount_into_holds_a_volume_only_when_the_mount_succeeds() {
        let (mut dev, mut volume, mut scratch) = fresh(64);
        volume.mkdir(&mut dev, &mut scratch, "d").unwrap();
        volume.write(&mut dev, &mut scratch, "d/f", &[1; 700]).unwrap();
        let mut slot = None;
        Volume::mount_into(&mut slot, &mut dev, &mut scratch).unwrap();
        let mounted = slot.as_ref().unwrap();
        assert_eq!(mounted.entries, volume.entries);
        assert_eq!(mounted.generation(), volume.generation());
        assert_eq!(Volume::mount(&mut dev, &mut scratch).unwrap().entries, volume.entries);
        // A failed mount leaves nothing behind, whatever was there.
        let mut blank = Mem::new(64, 512);
        assert_eq!(Volume::mount_into(&mut slot, &mut blank, &mut scratch), Err(Error::NotFormatted));
        assert!(slot.is_none());
        Volume::mount_into(&mut slot, &mut dev, &mut scratch).unwrap();
        let directory = volume.directory;
        dev.block(directory)[3] ^= 1;
        assert_eq!(Volume::mount_into(&mut slot, &mut dev, &mut scratch), Err(Error::Corrupt));
        assert!(slot.is_none());
    }

    #[test]
    fn the_directory_in_memory_is_its_bytes_on_disk() {
        assert_eq!(core::mem::size_of::<Table<MAX_FILES>>(), MAX_FILES * ENTRY_BYTES + size_of::<usize>());
        assert!(core::mem::size_of::<Volume>() <= MAX_FILES * (ENTRY_BYTES + 6) + MAX_PAGES * 16 + 136 + core::mem::size_of::<Seal>() + core::mem::size_of::<[parts::Hold; parts::HOLDS]>());
    }

    /// The generation a kernel from ADR-0209 to ADR-0219 would mount: it
    /// reads at most `NARROW_FILES` entries, and the length word without
    /// its `TREE` bit, so it skips a longer directory's slot and a `WIDE`
    /// one (ADR-0220).
    fn narrow_kernel_mounts(dev: &mut Mem) -> Option<u64> {
        let mut best = None;
        for slot in 0..SLOTS {
            let raw = dev.block(slot).to_vec();
            let span = u64::from(u32_at(&raw, 20) & !TREE) + 1;
            if span > narrow_directory_blocks(dev.size) || u32_at(&raw, 44) as usize > NARROW_FILES {
                continue;
            }
            if let Some(found) = Super::decode(&raw, dev.size, dev.blocks())
                && best.is_none_or(|g| found.generation > g)
            {
                best = Some(found.generation);
            }
        }
        best
    }

    /// `count` empty files `f0`, `f1`, ...: entries with no blocks.
    fn empty_files(dev: &mut Mem, volume: &mut Volume, scratch: &mut [u8], count: usize) {
        for n in 0..count {
            volume.write(dev, scratch, &format!("f{n}"), &[]).unwrap();
        }
    }

    #[test]
    fn growing_past_narrow_files_seals_against_a_narrow_kernel() {
        let (mut dev, mut volume, mut scratch) = fresh(48);
        empty_files(&mut dev, &mut volume, &mut scratch, NARROW_FILES - 1);
        // Reaching the narrow limit exactly needs no seal: eight
        // directory blocks and the commit.
        dev.writes.clear();
        volume.write(&mut dev, &mut scratch, &format!("f{}", NARROW_FILES - 1), &[]).unwrap();
        assert_eq!(dev.writes.len(), 9);
        assert_eq!(volume.directory_blocks, narrow_directory_blocks(BS));
        let before = volume.generation();
        assert_eq!(narrow_kernel_mounts(&mut dev), Some(before));
        dev.writes.clear();
        volume.write(&mut dev, &mut scratch, "one more", &[]).unwrap();
        // The seal in the other slot, nine directory blocks, then the
        // commit in the slot that held the old state.
        assert_eq!(dev.writes.len(), 11);
        assert_eq!(volume.generation(), before + 2);
        assert_eq!([dev.writes[0], dev.writes[10]], [1 - volume.slot, volume.slot]);
        let seal = u32_at(dev.block(1 - volume.slot), 20);
        assert_eq!(seal & (TREE | WIDE), TREE | WIDE);
        // No older kernel finds a slot it reads, so none mounts the 64-file
        // state and later commits over the 65-file one.
        assert_eq!(narrow_kernel_mounts(&mut dev), None);
        assert_eq!(pre_tree_kernel_mounts(&mut dev), None);
        assert_eq!(v0_kernel_mounts(&mut dev), None);
        let mounted = Volume::mount(&mut dev, &mut scratch).unwrap();
        assert_eq!(mounted.files().count(), NARROW_FILES + 1);
        assert!(!mounted.wide);
        // Staying longer needs no second superblock write.
        dev.writes.clear();
        volume.write(&mut dev, &mut scratch, "and another", &[]).unwrap();
        assert_eq!(dev.writes.len(), 10);
        assert_eq!(narrow_kernel_mounts(&mut dev), None);
        // Shrinking back makes the newest slot one a narrow kernel reads.
        volume.remove(&mut dev, &mut scratch, "and another").unwrap();
        volume.remove(&mut dev, &mut scratch, "one more").unwrap();
        assert_eq!(volume.directory_blocks, narrow_directory_blocks(BS));
        assert_eq!(narrow_kernel_mounts(&mut dev), Some(volume.generation()));
        // Growing again seals again.
        let before = volume.generation();
        volume.write(&mut dev, &mut scratch, "one more", &[]).unwrap();
        assert_eq!(volume.generation(), before + 2);
        assert_eq!(narrow_kernel_mounts(&mut dev), None);
        // A volume with directories is sealed the same way.
        let (mut dev, mut volume, mut scratch) = fresh(48);
        volume.mkdir(&mut dev, &mut scratch, "docs").unwrap();
        empty_files(&mut dev, &mut volume, &mut scratch, NARROW_FILES - 1);
        let before = volume.generation();
        assert_eq!(narrow_kernel_mounts(&mut dev), Some(before));
        assert_eq!(pre_tree_kernel_mounts(&mut dev), None);
        volume.write(&mut dev, &mut scratch, "docs/one more", &[]).unwrap();
        assert_eq!(volume.generation(), before + 2);
        assert_eq!(narrow_kernel_mounts(&mut dev), None);
        // With 4096-byte blocks the narrow limit is one block, and the
        // second block is sealed against both older kernels at once.
        let mut dev = Mem::new(16, 4096);
        let mut big = vec![0u8; 4096];
        format(&mut dev, &mut big).unwrap();
        let mut volume = Volume::mount(&mut dev, &mut big).unwrap();
        empty_files(&mut dev, &mut volume, &mut big, NARROW_FILES);
        assert_eq!(narrow_kernel_mounts(&mut dev), Some(volume.generation()));
        assert_eq!(v0_kernel_mounts(&mut dev), Some(volume.generation()));
        volume.write(&mut dev, &mut big, "one more", &[]).unwrap();
        assert_eq!(volume.directory_blocks, 2);
        assert_eq!(narrow_kernel_mounts(&mut dev), None);
        assert_eq!(v0_kernel_mounts(&mut dev), None);
        assert_eq!(Volume::mount(&mut dev, &mut big).unwrap().files().count(), NARROW_FILES + 1);
        // Between the two, the narrow limit is four or two blocks.
        for (size, narrow) in [(1024, 4), (2048, 2)] {
            let mut dev = Mem::new(32, size);
            let mut big = vec![0u8; size];
            format(&mut dev, &mut big).unwrap();
            let mut volume = Volume::mount(&mut dev, &mut big).unwrap();
            empty_files(&mut dev, &mut volume, &mut big, NARROW_FILES);
            assert_eq!(volume.directory_blocks, narrow);
            assert_eq!(narrow_kernel_mounts(&mut dev), Some(volume.generation()));
            let before = volume.generation();
            dev.writes.clear();
            volume.write(&mut dev, &mut big, "one more", &[]).unwrap();
            assert_eq!(dev.writes.len(), 1 + (narrow as usize + 1) + 1, "{size}");
            assert_eq!(volume.generation(), before + 2, "{size}");
            assert_eq!(narrow_kernel_mounts(&mut dev), None, "{size}");
            assert_eq!(Volume::mount(&mut dev, &mut big).unwrap().files().count(), NARROW_FILES + 1);
        }
    }

    #[test]
    fn power_cut_at_every_write_of_the_first_wide_directory() {
        let setup = |dev: &mut Mem, v: &mut Volume, s: &mut [u8]| {
            empty_files(dev, v, s, NARROW_FILES);
        };
        let grow = |d: &mut Mem, v: &mut Volume, s: &mut [u8]| v.write(d, s, "one more", &[]);
        let writes = power_cut_through_a_seal(setup, grow, narrow_kernel_mounts);
        assert_eq!(writes, 1 + 9 + 1);
        // A flat volume of 512-byte blocks is also read by a kernel from
        // before ADR-0209 until the seal.
        let writes = power_cut_through_a_seal(setup, grow, pre_tree_kernel_mounts);
        assert_eq!(writes, 1 + 9 + 1);
    }

    /// Power lost after the seal leaves the volume mounting the sealed copy:
    /// the narrow kernel already cannot read it, so growing from there needs
    /// no second seal, and shrinking writes no `WIDE` bit.
    #[test]
    fn a_volume_mounted_from_its_seal_is_not_sealed_twice() {
        let (mut dev, mut volume, mut scratch) = fresh(48);
        empty_files(&mut dev, &mut volume, &mut scratch, NARROW_FILES);
        let before = volume.generation();
        let mut cut = dev.clone();
        let mut cut_volume = Volume::mount(&mut cut, &mut scratch).unwrap();
        // The power goes after the seal, at the first directory block.
        cut.writes_left = Some(1);
        assert_eq!(cut_volume.write(&mut cut, &mut scratch, "one more", &[]), Err(Error::Io));
        // The volume that met the error knows its committed slot is the
        // seal, and grows from there with no second seal either.
        let mut again = cut.clone();
        again.fail_read = None;
        again.writes.clear();
        cut_volume.write(&mut again, &mut scratch, "one more", &[]).unwrap();
        assert_eq!(again.writes.len(), 10);
        assert_eq!(narrow_kernel_mounts(&mut again), None);
        let mut sealed = Volume::mount(&mut cut, &mut scratch).unwrap();
        assert_eq!(sealed.generation(), before + 1);
        assert!(sealed.wide && sealed.tree);
        assert_eq!(sealed.files().count(), NARROW_FILES);
        assert_eq!(narrow_kernel_mounts(&mut cut), Some(before));
        cut.fail_read = None;
        cut.writes.clear();
        sealed.write(&mut cut, &mut scratch, "one more", &[]).unwrap();
        // Nine directory blocks and the commit; the commit goes over the
        // old state, the one slot the narrow kernel read.
        assert_eq!(cut.writes.len(), 10);
        assert_eq!(sealed.generation(), before + 2);
        assert_eq!(narrow_kernel_mounts(&mut cut), None);
        // From the sealed copy again, a change that stays narrow commits
        // without `WIDE`, and the narrow kernel mounts it.
        let mut cut = dev.clone();
        let mut cut_volume = Volume::mount(&mut cut, &mut scratch).unwrap();
        cut.writes_left = Some(1);
        assert_eq!(cut_volume.write(&mut cut, &mut scratch, "one more", &[]), Err(Error::Io));
        let mut sealed = Volume::mount(&mut cut, &mut scratch).unwrap();
        cut.fail_read = None;
        sealed.remove(&mut cut, &mut scratch, "f0").unwrap();
        assert_eq!(u32_at(&committed_super(&mut cut, &sealed), 20) & WIDE, 0);
        assert_eq!(narrow_kernel_mounts(&mut cut), Some(sealed.generation()));
    }

    /// The desktop's volume (ADR-0440).
    type Large = VolumeOf<1024>;

    /// The generation a kernel from ADR-0220 to ADR-0439 would mount: it
    /// reads at most `MIDDLE_FILES` entries and the length word without
    /// `TREE` and `WIDE`, so `LONG` is part of an impossible length to it.
    fn middle_kernel_mounts(dev: &mut Mem) -> Option<u64> {
        let mut best = None;
        for slot in 0..SLOTS {
            let raw = dev.block(slot).to_vec();
            let span = u64::from(u32_at(&raw, 20) & !(TREE | WIDE)) + 1;
            if span > max_directory_blocks(dev.size) || u32_at(&raw, 44) as usize > MIDDLE_FILES {
                continue;
            }
            if let Some(found) = Super::decode(&raw, dev.size, dev.blocks())
                && best.is_none_or(|g| found.generation > g)
            {
                best = Some(found.generation);
            }
        }
        best
    }

    /// A volume of `blocks` with `count` empty files.
    fn large(blocks: u64, count: usize) -> (Mem, Large, Vec<u8>) {
        let mut dev = Mem::new(blocks, BS);
        let mut scratch = vec![0u8; BS];
        format(&mut dev, &mut scratch).unwrap();
        let mut volume = Large::mount(&mut dev, &mut scratch).unwrap();
        for n in 0..count {
            volume.write(&mut dev, &mut scratch, &format!("f{n}"), &[]).unwrap();
        }
        (dev, volume, scratch)
    }

    fn state(dev: &mut Mem) -> (u64, Vec<(String, u64, u32)>) {
        let volume = Large::mount(dev, &mut vec![0u8; BS]).unwrap();
        let files = volume.files().map(|e| (e.name().to_string(), e.size, e.crc)).collect();
        (volume.generation(), files)
    }

    #[test]
    fn growing_past_128_entries_seals_against_kernels_that_read_no_more() {
        let (mut dev, mut volume, mut scratch) = large(128, MIDDLE_FILES);
        let before = volume.generation();
        assert_eq!(middle_kernel_mounts(&mut dev), Some(before));
        assert_eq!(Volume::mount(&mut dev, &mut scratch).unwrap().generation(), before);
        dev.writes.clear();
        volume.write(&mut dev, &mut scratch, "one more", b"").unwrap();
        // The seal, 17 directory blocks and the commit.
        assert_eq!(dev.writes.len(), 19);
        assert_eq!([dev.writes[0], dev.writes[18]], [1 - volume.slot, volume.slot]);
        assert_eq!(volume.generation(), before + 2);
        let seal = u32_at(dev.block(1 - volume.slot), 20);
        assert_eq!(seal & (TREE | WIDE | LONG), TREE | LONG);
        for older in [middle_kernel_mounts, narrow_kernel_mounts, pre_tree_kernel_mounts, v0_kernel_mounts] {
            assert_eq!(older(&mut dev), None);
        }
        // Today's `Volume` reads the seal, which names the state before.
        assert_eq!(Volume::mount(&mut dev, &mut scratch).unwrap().generation(), before + 1);
        let mut mounted = Large::mount(&mut dev, &mut scratch).unwrap();
        assert_eq!(mounted.files().count(), MIDDLE_FILES + 1);
        assert!(!mounted.long);
        // Staying longer needs no seal, and a shrunk volume is read by
        // the older kernel again.
        dev.writes.clear();
        mounted.write(&mut dev, &mut scratch, "and another", b"").unwrap();
        assert_eq!(dev.writes.len(), 18);
        mounted.remove(&mut dev, &mut scratch, "and another").unwrap();
        mounted.remove(&mut dev, &mut scratch, "one more").unwrap();
        assert_eq!(middle_kernel_mounts(&mut dev), Some(mounted.generation()));
        let before = mounted.generation();
        mounted.write(&mut dev, &mut scratch, "one more", b"").unwrap();
        assert_eq!(mounted.generation(), before + 2);
        assert_eq!(middle_kernel_mounts(&mut dev), None);
    }

    /// At every write of the first commit past 128 entries, whichever
    /// unflushed blocks are lost, the volume mounts the old state or the
    /// new one, and the older kernel the newest or nothing.
    #[test]
    fn power_cut_at_every_write_of_the_first_long_directory() {
        let (dev, _, mut scratch) = large(128, MIDDLE_FILES);
        let before = state(&mut dev.clone());
        let mut done = dev.clone();
        done.writes.clear();
        let mut volume = Large::mount(&mut done, &mut scratch).unwrap();
        volume.write(&mut done, &mut scratch, "one more", b"").unwrap();
        let (after, writes) = (state(&mut done), done.writes.len());
        assert_eq!((after.0, writes), (before.0 + 2, 19));
        for tear in [Tear::Nothing, Tear::FirstHalf, Tear::SecondHalf, Tear::Garbage, Tear::Whole] {
            for cut in 0..=writes {
                let mut dev = dev.clone();
                dev.tear = tear;
                let mut volume = Large::mount(&mut dev, &mut scratch).unwrap();
                dev.writes_left = Some(cut);
                let result = volume.write(&mut dev, &mut scratch, "one more", b"");
                assert_eq!(result.is_ok(), cut == writes);
                // Each unflushed block lost alone, all but it, all or none.
                let count = dev.pending.len();
                let mut lost: Vec<Vec<usize>> = (0..count).map(|n| vec![n]).collect();
                lost.extend((0..count).map(|n| (0..count).filter(|&m| m != n).collect()));
                lost.extend([vec![], (0..count).collect()]);
                for lost in lost {
                    let mut back = dev.restarted();
                    for at in lost {
                        let (lba, old) = &dev.pending[at];
                        back.block(*lba).copy_from_slice(old);
                    }
                    let now = state(&mut back);
                    assert!(now.1 == before.1 || (cut + 1 >= writes && now == after), "{tear:?} cut at {cut}");
                    if let Some(seen) = middle_kernel_mounts(&mut back) {
                        assert!(now.1 == before.1 && seen >= before.0, "{tear:?} cut at {cut}");
                    }
                }
            }
        }
    }

    /// The generation a kernel from before ADR-0516 would mount: `DATED` is
    /// part of an impossible length to it.
    fn dateless_kernel_mounts(dev: &mut Mem) -> Option<u64> {
        (0..SLOTS)
            .filter_map(|slot| {
                let raw = dev.block(slot).to_vec();
                (u32_at(&raw, 20) & DATED == 0).then(|| Super::decode(&raw, dev.size, dev.blocks()))?
            })
            .map(|found| found.generation)
            .max()
    }

    #[test]
    fn dates_are_kept_and_seal_the_volume_while_there_is_one() {
        let (mut dev, mut volume, mut scratch) = fresh(48);
        volume.write(&mut dev, &mut scratch, "old", b"1").unwrap();
        let date = |dev: &mut Mem, name: &str| Volume::mount(dev, &mut [0; BS]).unwrap().find(name).unwrap().date();
        let before = volume.generation();
        assert_eq!((date(&mut dev, "old"), dateless_kernel_mounts(&mut dev)), (None, Some(before)));

        // The first date: the state before, sealed, then the new one.
        volume.date_changes(Some(1_800_000_000));
        volume.write(&mut dev, &mut scratch, "new", &pattern(700, 3)).unwrap();
        volume.mkdir(&mut dev, &mut scratch, "box").unwrap();
        assert_eq!(volume.generation(), before + 3);
        assert_eq!(dateless_kernel_mounts(&mut dev), None);
        volume.date_changes(None);
        volume.write(&mut dev, &mut scratch, "dateless", b"2").unwrap();
        // Dates on neither side of what fits are none.
        for never in [0, DATES_FROM, DATES_FROM + (1 << 32)] {
            volume.date_changes(Some(never));
            volume.write(&mut dev, &mut scratch, "never", b"3").unwrap();
            assert_eq!(date(&mut dev, "never"), None);
        }
        // Moved it keeps its date, and nobody else gets one.
        volume.rename(&mut dev, &mut scratch, "new", "box/moved").unwrap();
        for (name, when) in [("box/moved", Some(1_800_000_000)), ("box", Some(1_800_000_000)), ("old", None), ("dateless", None)] {
            assert_eq!(date(&mut dev, name), when, "{name}");
        }
        let mut out = [0u8; 700];
        assert_eq!(volume.read(&mut dev, &mut scratch, "box/moved", &mut out), Ok(700));
        assert_eq!(out[..], pattern(700, 3));
        assert_eq!(dateless_kernel_mounts(&mut dev), None);

        // With the last date gone an older kernel reads it again.
        volume.remove(&mut dev, &mut scratch, "box/moved").unwrap();
        volume.remove(&mut dev, &mut scratch, "box").unwrap();
        assert_eq!(dateless_kernel_mounts(&mut dev), Some(volume.generation()));
        Volume::mount(&mut dev, &mut scratch).unwrap();
    }

    #[test]
    fn a_date_without_its_seal_is_damage() {
        let (mut dev, mut volume, mut scratch) = fresh(48);
        volume.date_changes(Some(1_800_000_000));
        volume.write(&mut dev, &mut scratch, "f", b"1").unwrap();
        let slot = volume.slot;
        let raw = dev.block(slot);
        let word = u32_at(raw, 20) & !DATED;
        raw[20..24].copy_from_slice(&word.to_le_bytes());
        let crc = crc32(&raw[..SUPER_BYTES]);
        raw[SUPER_BYTES..SUPER_BYTES + 4].copy_from_slice(&crc.to_le_bytes());
        assert_eq!(Volume::mount(&mut dev, &mut scratch).err(), Some(Error::Corrupt));
    }

    /// Cut at any write of the first dated change, the volume is the old or
    /// the new one, and an older kernel never mounts one that is behind.
    #[test]
    fn power_cut_at_every_write_of_the_first_date() {
        let (mut dev, mut volume, mut scratch) = fresh(48);
        volume.write(&mut dev, &mut scratch, "a", b"old").unwrap();
        let before = snapshot(&mut dev);
        let old = volume.generation();
        let change = |dev: &mut Mem, scratch: &mut [u8]| {
            let mut volume = Volume::mount(dev, scratch).unwrap();
            volume.date_changes(Some(1_800_000_000));
            dev.writes.clear();
            volume.write(dev, scratch, "a", b"new")
        };
        let mut done = dev.clone();
        change(&mut done, &mut scratch).unwrap();
        let (writes, after) = (done.writes.len(), snapshot(&mut done));
        for tear in [Tear::Nothing, Tear::FirstHalf, Tear::SecondHalf, Tear::Garbage, Tear::Whole] {
            for cut in 0..writes {
                let mut dev = dev.clone();
                dev.tear = tear;
                dev.writes_left = Some(cut);
                assert!(change(&mut dev, &mut scratch).is_err());
                for mut back in dev.outcomes() {
                    let now = snapshot(&mut back);
                    assert!(now == before || (cut + 1 == writes && now == after), "{tear:?} cut at {cut}");
                    if let Some(seen) = dateless_kernel_mounts(&mut back) {
                        assert!(now == before && seen >= old, "{tear:?} cut at {cut}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_large_volume_fills_mounts_again_and_refuses_one_more() {
        let (mut dev, mut volume, mut scratch) = large(400, 1023);
        volume.write(&mut dev, &mut scratch, "last", &pattern(700, 1)).unwrap();
        assert_eq!(volume.directory_blocks, 128);
        let committed = state(&mut dev);
        dev.writes.clear();
        assert_eq!(volume.write(&mut dev, &mut scratch, "over", b""), Err(Error::DirectoryFull));
        assert_eq!(volume.mkdir(&mut dev, &mut scratch, "over"), Err(Error::DirectoryFull));
        assert!(dev.writes.is_empty());
        assert_eq!(state(&mut dev), committed);
        let mut back = [0u8; 700];
        let mut volume = Large::mount(&mut dev, &mut scratch).unwrap();
        assert_eq!(volume.read(&mut dev, &mut scratch, "last", &mut back), Ok(700));
        assert_eq!(back[..], pattern(700, 1));
        volume.remove(&mut dev, &mut scratch, "f500").unwrap();
        volume.mkdir(&mut dev, &mut scratch, "folder").unwrap();
        let again = Large::mount(&mut dev, &mut scratch).unwrap();
        assert_eq!(again.entries().count(), 1024);
        assert_eq!(again.children_at(0).count(), again.children(0).count());
        assert!(again.children_at(0).all(|(slot, entry)| again.at(slot) == Some(entry)));
        assert_eq!(again.at(1024), None);
    }

    /// A change that fails leaves the directory in memory as committed,
    /// wherever it stopped (ADR-0440: there is no working copy).
    #[test]
    fn a_failed_change_puts_every_slot_back() {
        let (mut dev, mut volume, mut scratch, _) = split(64);
        volume.mkdir(&mut dev, &mut scratch, "dir").unwrap();
        let size = volume.find("big").unwrap().size as usize;
        type Change = fn(&mut Volume, &mut Mem, &mut [u8], usize) -> Result<(), Error>;
        let changes: [Change; 7] = [
            |v, d, s, size| v.write(d, s, "big", &pattern(size, 3)),
            |v, d, s, _| v.write(d, s, "big", b"short"),
            |v, d, s, _| v.write(d, s, "new", b"short"),
            |v, d, s, _| v.rename(d, s, "f00", "big"),
            |v, d, s, _| v.rename(d, s, "big", "dir/big"),
            |v, d, s, _| v.remove(d, s, "big"),
            |v, d, s, _| v.copy(d, s, "f00", "dir/copy"),
        ];
        for (n, change) in changes.iter().enumerate() {
            let mut failed = 0;
            for cut in 0.. {
                let mut dev = dev.clone();
                let mut volume = Volume::mount(&mut dev, &mut scratch).unwrap();
                let before = volume.entries;
                dev.writes_left = Some(cut);
                match change(&mut volume, &mut dev, &mut scratch, size) {
                    Ok(()) => break,
                    Err(Error::Io) => {
                        failed += 1;
                        assert!(volume.entries == before, "change {n} cut at {cut}");
                        // It still works: the disk is back.
                        let mut dev = dev.restarted();
                        match change(&mut volume, &mut dev, &mut scratch, size) {
                            Ok(()) => assert!(Volume::mount(&mut dev, &mut scratch).unwrap().entries == volume.entries),
                            // `big` twice over does not fit beside itself.
                            Err(error) => assert_eq!(error, Error::NoSpace, "change {n}"),
                        }
                    }
                    Err(Error::Remount) => assert!(volume.entries == before && volume.stale),
                    Err(Error::NoSpace) => { failed += 1; assert!(volume.entries == before); break }
                    Err(error) => panic!("change {n} cut at {cut}: {error:?}"),
                }
            }
            assert!(failed > 0, "change {n}");
        }
    }

    #[test]
    fn a_copy_is_one_checked_transaction() {
        let (mut dev, mut volume, mut scratch, size) = split(64);
        volume.remove(&mut dev, &mut scratch, "f00").unwrap();
        let small = pattern(3 * BS / 2, 5);
        volume.write(&mut dev, &mut scratch, "small", &small).unwrap();
        volume.write(&mut dev, &mut scratch, "none", b"").unwrap();
        let _ = size;
        for name in ["small", "none"] {
            let free = volume.free_blocks();
            let to = format!("{name}2");
            volume.copy(&mut dev, &mut scratch, name, &to).unwrap();
            let (a, b) = (volume.find(name).unwrap(), volume.find(&to).unwrap());
            assert_eq!((a.size, a.crc), (b.size, b.crc));
            assert!(a.count == 0 || a.first != b.first);
            assert_eq!(volume.free_blocks(), free - a.count);
        }
        let mut back = vec![0u8; small.len()];
        volume.read(&mut dev, &mut scratch, "small2", &mut back).unwrap();
        assert_eq!(back, small);
        assert_eq!(volume.copy(&mut dev, &mut scratch, "small", "none"), Err(Error::AlreadyExists));
        assert_eq!(volume.copy(&mut dev, &mut scratch, "gone", "x"), Err(Error::NotFound));
        volume.mkdir(&mut dev, &mut scratch, "dir").unwrap();
        assert_eq!(volume.copy(&mut dev, &mut scratch, "dir", "x"), Err(Error::IsADirectory));
        // Damaged contents are not committed under a new name.
        let block = volume.find("small").unwrap().first;
        dev.block(block)[7] ^= 1;
        let generation = volume.generation();
        assert_eq!(volume.copy(&mut dev, &mut scratch, "small", "x"), Err(Error::Corrupt));
        assert_eq!((volume.generation(), volume.find("x")), (generation, None));
        assert!(volume.find("dir").is_some());
    }

    #[test]
    fn power_cut_at_every_write_of_a_copy() {
        let writes = power_cut_everywhere(
            |dev, volume, scratch| volume.write(dev, scratch, "a", &pattern(1300, 2)).unwrap(),
            |dev, volume, scratch| volume.copy(dev, scratch, "a", "b"),
        );
        assert_eq!(writes, 3 + 1 + 1);
    }
}
