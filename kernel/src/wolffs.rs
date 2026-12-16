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
//!   most `MAX_FILES` of them whatever the block size. Each file is one
//!   contiguous extent. A commit writes as many directory blocks as reach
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
//! Not yet: subdirectories, fragmentation
//! (a file needs one free run), concurrent access. No allocation, no unsafe.

#![cfg_attr(not(test), allow(dead_code))]

pub const MAGIC: [u8; 8] = *b"WOLFFS01";
pub const ENTRY_BYTES: usize = 64;
pub const NAME_BYTES: usize = 32;
/// Entries in the directory, at every block size: one 4096-byte block,
/// or eight 512-byte blocks.
pub const MAX_FILES: usize = 4096 / ENTRY_BYTES;
const SLOTS: u64 = 2;
const SUPER_BYTES: usize = 48;

pub trait Disk {
    /// Bytes per block: a power of two from 512 to 4096.
    fn block_size(&self) -> usize;
    fn blocks(&self) -> u64;
    /// Read exactly one block.
    fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError>;
    /// Write exactly one block. It may sit in a volatile cache, and reach
    /// the medium in any order with other unflushed writes, until `flush`.
    fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError>;
    /// Return only once every completed write is on the medium.
    fn flush(&mut self) -> Result<(), IoError>;
}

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
    DirectoryFull,
    /// No free run of blocks long enough.
    NoSpace,
    /// The caller's buffer is smaller than the file.
    BufferTooSmall,
    /// The generation counter cannot advance; nothing may change.
    GenerationExhausted,
    /// A superblock write failed, so the change may or may not have taken
    /// effect on disk: mount again to learn which.
    Remount,
    /// A path step names a file, not a directory.
    NotADirectory,
    /// The path names a directory where a file is needed.
    IsADirectory,
    /// A directory still holds entries.
    NotEmpty,
    /// The name is already taken where the change needs a free one.
    AlreadyExists,
    /// The path, or a directory moved there, would nest deeper than
    /// `MAX_DEPTH` names.
    TooDeep,
    /// A directory cannot move into itself or anything below it.
    IntoItself,
}

/// The most names a path may hold, its last one included (ADR-0209).
pub const MAX_DEPTH: usize = 8;
/// The longest path, with a '/' between names.
pub const PATH_BYTES: usize = MAX_DEPTH * (NAME_BYTES + 1) - 1;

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
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    crc
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap_or([0; 4]))
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap_or([0; 8]))
}

/// A file name: 1..=32 printable ASCII bytes, no `/`.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= NAME_BYTES
        && name.bytes().all(|b| (b' '..=b'~').contains(&b) && b != b'/')
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    name: [u8; NAME_BYTES],
    name_len: u8,
    pub size: u64,
    pub first: u64,
    pub count: u64,
    pub crc: u32,
    /// The id of the directory holding this entry; 0 is the root.
    parent: u16,
    /// A directory: no contents, and its id kept in `first` (ADR-0209).
    dir: bool,
}

impl Entry {
    const EMPTY: Self = Self {
        name: [0; NAME_BYTES],
        name_len: 0,
        size: 0,
        first: 0,
        count: 0,
        crc: 0,
        parent: 0,
        dir: false,
    };

    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..usize::from(self.name_len)]).unwrap_or("")
    }

    fn used(&self) -> bool {
        self.name_len != 0
    }

    pub fn is_dir(&self) -> bool {
        self.dir
    }

    /// The id of the directory that holds this entry; 0 is the root.
    pub fn parent(&self) -> u16 {
        self.parent
    }

    /// A directory's id, which its children name as their parent.
    pub fn id(&self) -> Option<u16> {
        self.dir.then_some(self.first as u16)
    }

    fn file(&self) -> bool {
        self.used() && !self.dir
    }

    fn encode(&self, out: &mut [u8]) {
        out[..ENTRY_BYTES].fill(0);
        out[..NAME_BYTES].copy_from_slice(&self.name);
        out[32..40].copy_from_slice(&self.size.to_le_bytes());
        out[40..48].copy_from_slice(&self.first.to_le_bytes());
        out[48..56].copy_from_slice(&self.count.to_le_bytes());
        out[56..60].copy_from_slice(&self.crc.to_le_bytes());
        out[60..62].copy_from_slice(&self.parent.to_le_bytes());
        out[62] = u8::from(self.dir);
    }

    fn decode(bytes: &[u8]) -> Result<Self, Error> {
        // Byte 62 is the kind, 0 file or 1 directory; byte 63 is reserved.
        if bytes[62] > 1 || bytes[63] != 0 {
            return Err(Error::Corrupt);
        }
        let mut name = [0u8; NAME_BYTES];
        name.copy_from_slice(&bytes[..NAME_BYTES]);
        let name_len = name.iter().position(|&b| b == 0).unwrap_or(NAME_BYTES);
        let entry = Self {
            name,
            name_len: name_len as u8,
            size: u64_at(bytes, 32),
            first: u64_at(bytes, 40),
            count: u64_at(bytes, 48),
            crc: u32_at(bytes, 56),
            parent: u16::from_le_bytes([bytes[60], bytes[61]]),
            dir: bytes[62] == 1,
        };
        if name_len == 0 {
            // An empty entry is all zeros.
            return if bytes[..ENTRY_BYTES].iter().all(|&b| b == 0) {
                Ok(Self::EMPTY)
            } else {
                Err(Error::Corrupt)
            };
        }
        let text = core::str::from_utf8(&name[..name_len]).map_err(|_| Error::Corrupt)?;
        if !valid_name(text) || name[name_len..].iter().any(|&b| b != 0) {
            return Err(Error::Corrupt);
        }
        Ok(entry)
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

/// The most directory blocks a volume of this block size may use.
const fn max_directory_blocks(block_size: usize) -> u64 {
    (MAX_FILES / per_block(block_size)) as u64
}

/// Directory blocks that reach the last used entry; at least one.
fn directory_blocks(entries: &[Entry; MAX_FILES], block_size: usize) -> u64 {
    let reach = entries.iter().rposition(Entry::used).map_or(1, |last| last + 1);
    blocks_for((reach * ENTRY_BYTES) as u64, block_size).max(1)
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
}

/// The directory-length word's bit that marks a volume with directories.
const TREE: u32 = 1 << 31;

impl Super {
    fn encode(&self, out: &mut [u8]) {
        out.fill(0);
        out[..8].copy_from_slice(&MAGIC);
        out[8..16].copy_from_slice(&self.generation.to_le_bytes());
        out[16..20].copy_from_slice(&self.block_size.to_le_bytes());
        let extra = (self.directory_blocks - 1) as u32 | if self.tree { TREE } else { 0 };
        out[20..24].copy_from_slice(&extra.to_le_bytes());
        out[24..32].copy_from_slice(&self.blocks.to_le_bytes());
        out[32..40].copy_from_slice(&self.directory.to_le_bytes());
        out[40..44].copy_from_slice(&self.directory_crc.to_le_bytes());
        out[44..48].copy_from_slice(&self.files.to_le_bytes());
        let crc = crc32(&out[..SUPER_BYTES]);
        out[SUPER_BYTES..SUPER_BYTES + 4].copy_from_slice(&crc.to_le_bytes());
    }

    /// A slot's superblock if its own checksum and geometry hold.
    fn decode(bytes: &[u8], block_size: usize, blocks: u64) -> Option<Self> {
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
            directory_blocks: u64::from(u32_at(bytes, 20) & !TREE) + 1,
            directory_crc: u32_at(bytes, 40),
            files: u32_at(bytes, 44),
            tree: u32_at(bytes, 20) & TREE != 0,
        };
        let fits = found.block_size as usize == block_size
            && found.blocks >= SLOTS + 1
            && found.blocks <= blocks
            && found.directory_blocks <= max_directory_blocks(block_size)
            && found.directory >= SLOTS
            && found
                .directory
                .checked_add(found.directory_blocks)
                .is_some_and(|end| end <= found.blocks)
            && found.files as usize <= MAX_FILES
            && found.generation != 0;
        fits.then_some(found)
    }
}

/// What `Volume::verify` read: every committed file, and how many failed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Verified {
    pub files: u32,
    pub bytes: u64,
    pub bad: u32,
}

/// A mounted volume: the committed directory, held in memory. An error
/// before the superblock write leaves both the disk and this value at the
/// committed state. An error at the superblock write leaves the disk at the
/// old or the new state, and this value refuses further use with
/// `Error::Remount` instead of guessing which.
pub struct Volume {
    block_size: usize,
    blocks: u64,
    generation: u64,
    /// The slot holding the committed superblock.
    slot: u64,
    directory: u64,
    directory_blocks: u64,
    entries: [Entry; MAX_FILES],
    /// The committed superblock carries `TREE`.
    tree: bool,
    stale: bool,
}

fn has_directory(entries: &[Entry; MAX_FILES]) -> bool {
    entries.iter().any(|e| e.used() && e.dir)
}

/// The index of the entry called `name` in directory `parent`.
fn lookup(entries: &[Entry; MAX_FILES], parent: u16, name: &str) -> Option<usize> {
    entries
        .iter()
        .position(|e| e.used() && e.parent == parent && e.name() == name)
}

/// The index of directory `id`.
fn directory_index(entries: &[Entry; MAX_FILES], id: u16) -> Option<usize> {
    entries
        .iter()
        .position(|e| e.used() && e.dir && e.first == u64::from(id))
}

/// How many names the path of `entries[index]` holds, or `None` for a
/// parent that is missing, a cycle, or a path deeper than `MAX_DEPTH`.
fn depth(entries: &[Entry; MAX_FILES], index: usize) -> Option<usize> {
    let mut names = 1;
    let mut parent = entries[index].parent;
    while parent != 0 {
        if names == MAX_DEPTH {
            return None;
        }
        parent = entries[directory_index(entries, parent)?].parent;
        names += 1;
    }
    Some(names)
}

/// How many names lie from `entries[index]` down to the deepest entry
/// below it, both ends included. Only for a tree `consistent` accepts.
fn levels(entries: &[Entry; MAX_FILES], index: usize) -> usize {
    let Some(id) = entries[index].id() else {
        return 1;
    };
    1 + entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e.used() && e.parent == id)
        .map(|(child, _)| levels(entries, child))
        .max()
        .unwrap_or(0)
}

/// Split `path` into its directory's id and its last name. Every name must
/// be valid; every name but the last must be an existing directory.
fn resolve<'p>(entries: &[Entry; MAX_FILES], path: &'p str) -> Result<(u16, &'p str), Error> {
    // The whole path is checked before any of it is looked up, so a bad
    // name is reported as one wherever it stands.
    if !path.split('/').all(valid_name) {
        return Err(Error::BadName);
    }
    if path.split('/').count() > MAX_DEPTH {
        return Err(Error::TooDeep);
    }
    let (directories, last) = path.rsplit_once('/').unwrap_or(("", path));
    let mut parent = 0u16;
    for name in directories.split('/').filter(|_| !directories.is_empty()) {
        let index = lookup(entries, parent, name).ok_or(Error::NotFound)?;
        parent = entries[index].id().ok_or(Error::NotADirectory)?;
    }
    Ok((parent, last))
}

fn named(name: &str, parent: u16) -> Entry {
    let mut bytes = [0u8; NAME_BYTES];
    bytes[..name.len()].copy_from_slice(name.as_bytes());
    Entry {
        name: bytes,
        name_len: name.len() as u8,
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
    }
    .encode(scratch);
    dev.write(0, scratch)?;
    dev.flush()?;
    Ok(())
}

impl Volume {
    pub fn mount(dev: &mut impl Disk, scratch: &mut [u8]) -> Result<Self, Error> {
        let (size, blocks) = check_geometry(dev, scratch)?;
        let mut newest: Option<(Super, u64)> = None;
        for slot in 0..SLOTS {
            dev.read(slot, scratch)?;
            if let Some(found) = Super::decode(scratch, size, blocks)
                && newest.is_none_or(|(best, _)| found.generation > best.generation)
            {
                newest = Some((found, slot));
            }
        }
        let (sb, slot) = newest.ok_or(Error::NotFormatted)?;
        let mut entries = [Entry::EMPTY; MAX_FILES];
        let mut files = 0u32;
        let mut crc = !0u32;
        let per = per_block(size);
        for (block, chunk) in entries
            .chunks_mut(per)
            .take(sb.directory_blocks as usize)
            .enumerate()
        {
            dev.read(sb.directory + block as u64, scratch)?;
            crc = crc32_update(crc, scratch);
            for (index, entry) in chunk.iter_mut().enumerate() {
                *entry = Entry::decode(&scratch[index * ENTRY_BYTES..(index + 1) * ENTRY_BYTES])?;
                files += u32::from(entry.used());
            }
        }
        // The checksum covers every block before any entry is trusted, and
        // a directory longer than its last used entry is not one a commit
        // writes.
        if !crc != sb.directory_crc || directory_blocks(&entries, size) != sb.directory_blocks {
            return Err(Error::Corrupt);
        }
        let volume = Self {
            block_size: size,
            blocks: sb.blocks,
            generation: sb.generation,
            slot,
            directory: sb.directory,
            directory_blocks: sb.directory_blocks,
            entries,
            tree: sb.tree,
            stale: false,
        };
        // A volume with a directory must say so where an older kernel will
        // refuse it. `TREE` without one is a seal (see `commit`).
        if files != sb.files || (has_directory(&entries) && !sb.tree) || !volume.consistent() {
            return Err(Error::Corrupt);
        }
        Ok(volume)
    }

    /// Every extent inside the data area, sized for its file, and no block
    /// used twice; every directory empty of contents with an id of its own;
    /// every parent an existing directory, no deeper than `MAX_DEPTH`, and
    /// names unique within each directory.
    fn consistent(&self) -> bool {
        let used = &self.entries[..];
        let directory = self.directory..self.directory + self.directory_blocks;
        for (i, a) in used.iter().enumerate().filter(|(_, e)| e.used()) {
            if depth(&self.entries, i).is_none() {
                return false;
            }
            let fits = if a.dir {
                a.size == 0 && a.count == 0 && a.crc == 0 && (1..=u64::from(u16::MAX)).contains(&a.first)
            } else if a.count == 0 {
                a.size == 0 && a.first == 0
            } else {
                a.count == blocks_for(a.size, self.block_size)
                    && a.first >= SLOTS
                    && a.first.checked_add(a.count).is_some_and(|end| end <= self.blocks)
                    && (a.first + a.count <= directory.start || directory.end <= a.first)
            };
            if !fits {
                return false;
            }
            for b in used[i + 1..].iter().filter(|e| e.used()) {
                let overlap = a.count != 0
                    && b.count != 0
                    && a.first < b.first + b.count
                    && b.first < a.first + a.count;
                let same_id = a.dir && b.dir && a.first == b.first;
                if overlap || same_id || (a.parent == b.parent && a.name() == b.name()) {
                    return false;
                }
            }
        }
        true
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Every file, in whichever directory it is.
    pub fn files(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| e.file())
    }

    /// Every file and directory, wherever it is.
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| e.used())
    }

    /// The files and directories directly in directory `parent`; 0 is the
    /// root.
    pub fn children(&self, parent: u16) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(move |e| e.used() && e.parent == parent)
    }

    /// The file or directory at `path`, names joined by '/'.
    pub fn find(&self, path: &str) -> Option<&Entry> {
        let (parent, name) = resolve(&self.entries, path).ok()?;
        lookup(&self.entries, parent, name).map(|index| &self.entries[index])
    }

    /// `entry`'s path from the root, written into `out`, which
    /// `PATH_BYTES` always fits. `None` if `out` is too short or `entry`
    /// is not one of this volume's.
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
            current = self.entries[directory_index(&self.entries, current.parent)?];
        }
        let len = out.len() - at;
        out.copy_within(at.., 0);
        core::str::from_utf8(&out[..len]).ok()
    }

    /// Blocks not used by the committed state.
    pub fn free_blocks(&self) -> u64 {
        let used: u64 = self.files().map(|e| e.count).sum();
        self.blocks - SLOTS - self.directory_blocks - used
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
        let (parent, last) = resolve(&self.entries, name)?;
        let entry = self.entries[lookup(&self.entries, parent, last).ok_or(Error::NotFound)?];
        if entry.dir {
            return Err(Error::IsADirectory);
        }
        let size = usize::try_from(entry.size).map_err(|_| Error::BufferTooSmall)?;
        let out = out.get_mut(..size).ok_or(Error::BufferTooSmall)?;
        for (index, chunk) in out.chunks_mut(self.block_size).enumerate() {
            dev.read(entry.first + index as u64, scratch)?;
            chunk.copy_from_slice(&scratch[..chunk.len()]);
        }
        if crc32(out) != entry.crc {
            return Err(Error::Corrupt);
        }
        Ok(size)
    }

    /// Read every committed file and check it against its CRC, as `read`
    /// does, a block at a time so no file has to fit in memory (ADR-0207).
    /// A file that fails is passed to `bad`, with `Error::Corrupt` for a
    /// checksum that does not hold or `Error::Io` for a block the device
    /// would not read, and the check goes on to the next file: one damaged
    /// file must not hide the state of the rest. Nothing is written or
    /// repaired. Only a volume that cannot be checked at all is an `Err`.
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
        for entry in self.files() {
            verified.files += 1;
            verified.bytes += entry.size;
            match self.file_crc(dev, scratch, entry) {
                Ok(crc) if crc == entry.crc => {}
                Ok(_) => {
                    verified.bad += 1;
                    bad(entry, Error::Corrupt);
                }
                Err(error) => {
                    verified.bad += 1;
                    bad(entry, error);
                }
            }
        }
        Ok(verified)
    }

    /// The CRC-32 of a file's `size` bytes, read a block at a time.
    fn file_crc(&self, dev: &mut impl Disk, scratch: &mut [u8], entry: &Entry) -> Result<u32, Error> {
        let mut crc = !0u32;
        let mut left = entry.size;
        for block in 0..entry.count {
            dev.read(entry.first + block, scratch)?;
            let take = left.min(self.block_size as u64) as usize;
            crc = crc32_update(crc, &scratch[..take]);
            left -= take as u64;
        }
        Ok(!crc)
    }

    /// Whether `[first, first + count)` is free in the committed state.
    fn run_free(&self, first: u64, count: u64) -> bool {
        first >= SLOTS
            && first + count <= self.blocks
            && (first + count <= self.directory || self.directory + self.directory_blocks <= first)
            && self
                .files()
                .all(|e| e.count == 0 || first + count <= e.first || e.first + e.count <= first)
    }

    /// The lowest free run of `count` blocks, skipping `avoid`.
    fn allocate(&self, count: u64, avoid: Option<(u64, u64)>) -> Option<u64> {
        let mut first = SLOTS;
        while first + count <= self.blocks {
            let clear = avoid.is_none_or(|(a, n)| first + count <= a || a + n <= first);
            if clear && self.run_free(first, count) {
                return Some(first);
            }
            first += 1;
        }
        None
    }

    /// Write `entries` to the `count` blocks from `block`, then commit them
    /// with a new superblock in the other slot. Only then does this volume
    /// take the new state.
    fn commit(
        &mut self,
        dev: &mut impl Disk,
        scratch: &mut [u8],
        entries: &[Entry; MAX_FILES],
        block: u64,
        count: u64,
    ) -> Result<(), Error> {
        if self.generation == u64::MAX {
            return Err(Error::GenerationExhausted);
        }
        // An older kernel reads only the slots it understands. If the
        // committed slot is one it reads and this commit is not (a longer
        // directory for a kernel from before ADR-0205, a directory entry for
        // one from before ADR-0209), it would mount the committed state from
        // the other slot once this commit lands, and later commit over the
        // newest one. Seal the volume first (ADR-0209): write the committed
        // state again, one generation on and marked `TREE`, into the other
        // slot. Neither kernel reads that copy, and it names the same
        // directory, so a power cut at any write leaves an older kernel
        // either the committed state or nothing, never an old one.
        let tree = has_directory(entries);
        let older_reads_committed = !self.tree;
        let older_reads_new = !tree && (count == 1 || self.directory_blocks > 1);
        if older_reads_committed && !older_reads_new {
            if self.generation == u64::MAX - 1 {
                return Err(Error::GenerationExhausted);
            }
            let committed = self.entries;
            let (directory_crc, files) = self.encode_directory(scratch, &committed, self.directory_blocks, &mut |_, _| Ok(()))?;
            Super {
                generation: self.generation + 1,
                block_size: self.block_size as u32,
                blocks: self.blocks,
                directory: self.directory,
                directory_blocks: self.directory_blocks,
                directory_crc,
                files,
                tree: true,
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
        }
        let generation = self.generation + 1;
        let (directory_crc, files) =
            self.encode_directory(scratch, entries, count, &mut |index, bytes| dev.write(block + index, bytes))?;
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
        self.entries = *entries;
        self.tree = tree;
        Ok(())
    }

    /// Encode the first `count` blocks of `entries` one at a time into
    /// `scratch`, passing each to `out`; their CRC and the used entries are
    /// returned.
    fn encode_directory(
        &self,
        scratch: &mut [u8],
        entries: &[Entry; MAX_FILES],
        count: u64,
        out: &mut dyn FnMut(u64, &[u8]) -> Result<(), IoError>,
    ) -> Result<(u32, u32), Error> {
        let mut files = 0u32;
        let mut crc = !0u32;
        for (index, chunk) in entries
            .chunks(per_block(self.block_size))
            .take(count as usize)
            .enumerate()
        {
            scratch.fill(0);
            for (slot, entry) in chunk.iter().enumerate() {
                entry.encode(&mut scratch[slot * ENTRY_BYTES..(slot + 1) * ENTRY_BYTES]);
                files += u32::from(entry.used());
            }
            crc = crc32_update(crc, scratch);
            out(index as u64, scratch)?;
        }
        Ok((!crc, files))
    }

    /// Refuse use of a volume that lost track of its committed state, or a
    /// scratch block of the wrong size.
    fn usable(&self, scratch: &[u8]) -> Result<(), Error> {
        if self.stale {
            return Err(Error::Remount);
        }
        if scratch.len() != self.block_size {
            return Err(Error::Geometry);
        }
        Ok(())
    }

    /// Write `entries` as the new directory, wherever it fits clear of
    /// `avoid`, and commit it.
    fn commit_entries(
        &mut self,
        dev: &mut impl Disk,
        scratch: &mut [u8],
        entries: &[Entry; MAX_FILES],
        avoid: Option<(u64, u64)>,
    ) -> Result<(), Error> {
        let count = directory_blocks(entries, self.block_size);
        let block = self.allocate(count, avoid).ok_or(Error::NoSpace)?;
        self.commit(dev, scratch, entries, block, count)
    }

    /// Create the file at `path`, or replace its contents, in one
    /// transaction. Every directory on the path must exist.
    pub fn write(
        &mut self,
        dev: &mut impl Disk,
        scratch: &mut [u8],
        path: &str,
        data: &[u8],
    ) -> Result<(), Error> {
        self.usable(scratch)?;
        let (parent, name) = resolve(&self.entries, path)?;
        if self.generation == u64::MAX {
            return Err(Error::GenerationExhausted);
        }
        let mut entries = self.entries;
        let index = match lookup(&entries, parent, name) {
            Some(index) if entries[index].dir => return Err(Error::IsADirectory),
            Some(index) => index,
            None => entries
                .iter()
                .position(|e| !e.used())
                .ok_or(Error::DirectoryFull)?,
        };
        let count = blocks_for(data.len() as u64, self.block_size);
        let first = if count == 0 {
            0
        } else {
            self.allocate(count, None).ok_or(Error::NoSpace)?
        };
        entries[index] = Entry {
            size: data.len() as u64,
            first,
            count,
            crc: crc32(data),
            ..named(name, parent)
        };
        let directory_count = directory_blocks(&entries, self.block_size);
        let directory = self
            .allocate(directory_count, (count != 0).then_some((first, count)))
            .ok_or(Error::NoSpace)?;
        for (index, chunk) in data.chunks(self.block_size).enumerate() {
            scratch.fill(0);
            scratch[..chunk.len()].copy_from_slice(chunk);
            dev.write(first + index as u64, scratch)?;
        }
        self.commit(dev, scratch, &entries, directory, directory_count)
    }

    /// Create an empty directory at `path` in one transaction (ADR-0209).
    /// Its parent must exist and nothing may already have its name. The
    /// first directory on a volume makes it one that kernels from before
    /// ADR-0209 refuse to mount.
    pub fn mkdir(&mut self, dev: &mut impl Disk, scratch: &mut [u8], path: &str) -> Result<(), Error> {
        self.usable(scratch)?;
        let (parent, name) = resolve(&self.entries, path)?;
        if lookup(&self.entries, parent, name).is_some() {
            return Err(Error::AlreadyExists);
        }
        let mut entries = self.entries;
        let index = entries
            .iter()
            .position(|e| !e.used())
            .ok_or(Error::DirectoryFull)?;
        // At most MAX_FILES - 1 ids are taken, so one is always free.
        let id = (1..=u16::MAX)
            .find(|&id| directory_index(&entries, id).is_none())
            .ok_or(Error::DirectoryFull)?;
        entries[index] = Entry {
            first: u64::from(id),
            dir: true,
            ..named(name, parent)
        };
        self.commit_entries(dev, scratch, &entries, None)
    }

    /// Remove the file or empty directory at `path` in one transaction.
    pub fn remove(&mut self, dev: &mut impl Disk, scratch: &mut [u8], path: &str) -> Result<(), Error> {
        self.usable(scratch)?;
        let (parent, name) = resolve(&self.entries, path)?;
        let mut entries = self.entries;
        let index = lookup(&entries, parent, name).ok_or(Error::NotFound)?;
        if let Some(id) = entries[index].id()
            && self.children(id).next().is_some()
        {
            return Err(Error::NotEmpty);
        }
        entries[index] = Entry::EMPTY;
        self.commit_entries(dev, scratch, &entries, None)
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
    pub fn rename(
        &mut self,
        dev: &mut impl Disk,
        scratch: &mut [u8],
        from: &str,
        to: &str,
    ) -> Result<(), Error> {
        self.usable(scratch)?;
        let (from_parent, from_name) = resolve(&self.entries, from)?;
        let mut entries = self.entries;
        let source = lookup(&entries, from_parent, from_name).ok_or(Error::NotFound)?;
        let (parent, name) = resolve(&entries, to)?;
        if (parent, name) == (from_parent, from_name) {
            return Ok(());
        }
        let moving = entries[source].id();
        if let Some(id) = moving {
            let mut above = parent;
            while above != 0 {
                if above == id {
                    return Err(Error::IntoItself);
                }
                above = entries[directory_index(&entries, above).ok_or(Error::Corrupt)?].parent;
            }
        }
        if let Some(target) = lookup(&entries, parent, name) {
            match (moving, entries[target].id()) {
                (None, Some(_)) => return Err(Error::IsADirectory),
                (Some(_), None) => return Err(Error::NotADirectory),
                (Some(_), Some(id)) if self.children(id).next().is_some() => {
                    return Err(Error::NotEmpty);
                }
                _ => entries[target] = Entry::EMPTY,
            }
        }
        // The new parent's depth plus everything that moves with the entry.
        let above = match directory_index(&entries, parent) {
            Some(index) => depth(&entries, index).ok_or(Error::Corrupt)?,
            None => 0,
        };
        if above + levels(&entries, source) > MAX_DEPTH {
            return Err(Error::TooDeep);
        }
        let moved = named(name, parent);
        entries[source].name = moved.name;
        entries[source].name_len = moved.name_len;
        entries[source].parent = parent;
        self.commit_entries(dev, scratch, &entries, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BS: usize = 512;

    #[derive(Clone)]
    struct Mem {
        bytes: Vec<u8>,
        size: usize,
        /// Writes that may still complete; the next one is torn and every
        /// later one fails.
        writes_left: Option<usize>,
        tear: Tear,
        writes: Vec<u64>,
        fail_read: Option<u64>,
        /// Writes since the last flush, with each block's earlier contents:
        /// any of them may be lost at a power cut.
        pending: Vec<(u64, Vec<u8>)>,
        flushes: usize,
    }

    impl Mem {
        fn new(blocks: u64, size: usize) -> Self {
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
        fn outcomes(&self) -> Vec<Self> {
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

    fn fresh(blocks: u64) -> (Mem, Volume, Vec<u8>) {
        let mut dev = Mem::new(blocks, BS);
        let mut scratch = vec![0u8; BS];
        format(&mut dev, &mut scratch).unwrap();
        let volume = Volume::mount(&mut dev, &mut scratch).unwrap();
        (dev, volume, scratch)
    }

    /// Every file and its contents, and every directory as its path with a
    /// trailing '/', sorted by path.
    fn snapshot(dev: &mut Mem) -> Vec<(String, Vec<u8>)> {
        let mut scratch = vec![0u8; dev.size];
        let volume = Volume::mount(dev, &mut scratch).expect("mounts");
        let mut buf = [0u8; PATH_BYTES];
        let mut files: Vec<(String, Vec<u8>)> = volume
            .entries
            .iter()
            .filter(|e| e.used())
            .map(|e| (volume.path(e, &mut buf).expect("path").to_string(), e.dir))
            .collect::<Vec<_>>()
            .into_iter()
            .map(|(path, dir)| {
                if dir {
                    return (format!("{path}/"), Vec::new());
                }
                let mut out = vec![0u8; 8192];
                let n = volume.read(dev, &mut scratch, &path, &mut out).expect("reads");
                out.truncate(n);
                (path, out)
            })
            .collect();
        files.sort();
        files
    }

    fn pattern(len: usize, seed: u8) -> Vec<u8> {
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
            let a = *volume.find("a").unwrap();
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
    fn power_cut_everywhere(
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
        let f = *volume.find("f").unwrap();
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
    fn a_directory_that_breaks_the_rules_is_corrupt() {
        let (mut dev, mut volume, mut scratch) = fresh(32);
        volume.write(&mut dev, &mut scratch, "a", &pattern(600, 1)).unwrap();
        volume.write(&mut dev, &mut scratch, "b", &pattern(600, 2)).unwrap();
        // Rewrite the directory with b's extent moved onto a's, fixing the
        // checksums so only the rule can catch it.
        let tamper = |dev: &mut Mem, edit: &dyn Fn(&mut [Entry; MAX_FILES])| {
            let mut scratch = vec![0u8; BS];
            let mut volume = Volume::mount(dev, &mut scratch).unwrap();
            let mut entries = volume.entries;
            edit(&mut entries);
            let block = volume.allocate(1, None).unwrap();
            volume.commit(dev, &mut scratch, &entries, block, 1).unwrap();
            Volume::mount(dev, &mut scratch).err()
        };
        let a = *volume.find("a").unwrap();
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
        for bad in ["", "/a", "a/", "a//b", "/", "tab\t", "ç", &"x".repeat(33)] {
            assert_eq!(volume.write(&mut dev, &mut scratch, bad, b"1"), Err(Error::BadName), "{bad:?}");
        }
        assert_eq!(volume.write(&mut dev, &mut scratch, "a/b", b"1"), Err(Error::NotFound));
        assert!(valid_name(&"x".repeat(32)));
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
        let (mut dev, mut volume, mut scratch) = fresh(160);
        for n in 0..MAX_FILES {
            volume.write(&mut dev, &mut scratch, &format!("f{n}"), &[n as u8]).unwrap();
            let expected = (n / per_block(BS) + 1) as u64;
            assert_eq!(volume.directory_blocks, expected, "after f{n}");
        }
        assert_eq!(max_directory_blocks(BS), 8);
        assert_eq!(volume.directory_blocks, 8);
        assert_eq!(volume.write(&mut dev, &mut scratch, "full", &[]), Err(Error::DirectoryFull));
        // Every entry survives a mount, from all eight blocks.
        let mounted = Volume::mount(&mut dev, &mut scratch).unwrap();
        assert_eq!(mounted.files().count(), MAX_FILES);
        let mut out = [0u8; 1];
        assert_eq!(mounted.read(&mut dev, &mut scratch, "f63", &mut out), Ok(1));
        assert_eq!(out, [63]);
        // Two slots, the eight-block directory and one block per file.
        assert_eq!(volume.free_blocks(), 160 - 2 - 8 - MAX_FILES as u64);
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
        assert_eq!(volume.entries[2].name(), "new");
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
        assert_eq!(with(Super { directory_blocks: 9, ..sb }), Some(Error::NotFormatted));
        assert_eq!(with(Super { directory: 47, ..sb }), Some(Error::NotFormatted));
        // A flipped byte in the second directory block.
        let mut bad = dev.clone();
        bad.block(volume.directory + 1)[40] ^= 1;
        assert_eq!(Volume::mount(&mut bad, &mut scratch).err(), Some(Error::Corrupt));
        // A data extent that overlaps the directory's second block.
        let mut entries = volume.entries;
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
    fn power_cut_through_a_seal(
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
        let extent = *volume.find("a").unwrap();
        dev.writes.clear();
        volume.rename(&mut dev, &mut scratch, "a", "renamed.txt").unwrap();
        assert_eq!(dev.writes.len(), 2);
        assert_eq!(volume.generation(), generation + 1);
        assert!(volume.find("a").is_none());
        let moved = *volume.find("renamed.txt").unwrap();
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
        assert_eq!(max_directory_blocks(4096), 1);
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
    fn verify_reports_each_damaged_file_and_goes_on() {
        let (mut dev, mut volume, mut scratch) = fresh(64);
        volume.write(&mut dev, &mut scratch, "a", &pattern(2 * BS + 9, 3)).unwrap();
        volume.write(&mut dev, &mut scratch, "b", &pattern(700, 4)).unwrap();
        volume.write(&mut dev, &mut scratch, "c", &pattern(40, 5)).unwrap();
        volume.write(&mut dev, &mut scratch, "d", &pattern(BS + 1, 6)).unwrap();
        let (a, b, c, d) = (
            *volume.find("a").unwrap(),
            *volume.find("b").unwrap(),
            *volume.find("c").unwrap(),
            *volume.find("d").unwrap(),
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
            if u32_at(&raw, 20) & TREE != 0 {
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
            let entry = *volume.find(path).unwrap();
            assert_eq!(volume.path(&entry, &mut buf), Some(path));
        }
        // Too short a buffer is refused, not cut.
        let entry = *volume.find("docs/old/plan").unwrap();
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
        // Seven directories deep, a file is the eighth and last name.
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
        let entry = *volume.find(&deepest).unwrap();
        assert_eq!(volume.path(&entry, &mut buf), Some(deepest.as_str()));
        // A directory with three levels below it cannot go where they
        // would end deeper than the limit, but can go nearer the root.
        volume.mkdir(&mut dev, &mut scratch, "t").unwrap();
        volume.mkdir(&mut dev, &mut scratch, "t/u").unwrap();
        volume.write(&mut dev, &mut scratch, "t/u/v", b"1").unwrap();
        let six = "d1/d2/d3/d4/d5/d6";
        assert_eq!(volume.rename(&mut dev, &mut scratch, "t", &format!("{six}/t")), Err(Error::TooDeep));
        volume.rename(&mut dev, &mut scratch, "t", "d1/d2/d3/d4/d5/t").unwrap();
        assert!(volume.find("d1/d2/d3/d4/d5/t/u/v").is_some());
        assert_eq!(Volume::mount(&mut dev, &mut scratch).unwrap().entries, volume.entries);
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
            let mut entries = volume.entries;
            edit(&mut entries);
            let count = directory_blocks(&entries, BS);
            let block = volume.allocate(count, None).unwrap();
            volume.commit(dev, &mut scratch, &entries, block, count).unwrap();
            Volume::mount(dev, &mut scratch).err()
        };
        let mut scratch = vec![0u8; BS];
        let mut probe = dev.clone();
        let volume = Volume::mount(&mut probe, &mut scratch).unwrap();
        let at = |path: &str| {
            let (parent, name) = resolve(&volume.entries, path).unwrap();
            lookup(&volume.entries, parent, name).unwrap()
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
        // An entry whose kind byte is neither 0 nor 1, or whose reserved
        // byte is set, is corrupt.
        for (at, value) in [(62, 2u8), (63, 1)] {
            let mut bad = dev.clone();
            let mut volume = Volume::mount(&mut bad, &mut scratch).unwrap();
            let entries = volume.entries;
            let count = directory_blocks(&entries, BS);
            let block = volume.allocate(count, None).unwrap();
            volume.commit(&mut bad, &mut scratch, &entries, block, count).unwrap();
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
        let damaged = *volume.find("docs/old/plan").unwrap();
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
}
