//! A disk WolfOS starts from by itself (ADR-0437): what an installation
//! writes, and how an update replaces the kernel so that the disk starts
//! one whole kernel or the other, whenever the power goes.
//!
//! Three partitions behind a GPT, always at the same places:
//!
//! - BIOS boot: Limine's second stage, for machines that start through a BIOS.
//! - EFI system, 64 MiB of FAT32: Limine for UEFI, its configuration, and two
//!   slots, each of 16 MiB for a kernel and 14 MiB for the fonts that came
//!   with it (ADR-0449).
//! - WolfOS data, the rest of the disk: the person's WolfFS volume.
//!
//! The FAT32 volume is a function of a few numbers (`State`), so there is no
//! general FAT writer to get wrong. Every file starts at a fixed cluster and
//! lies in one piece, and no two slots share a sector of the FAT.
//!
//! Limine's configuration names the kernel to start, then the previous one,
//! each with its BLAKE2b digest: Limine refuses a kernel that does not match
//! and shows its menu again. The configuration has two copies and one
//! directory sector says which is meant, so writing that sector is the one
//! moment at which an update or a rollback takes effect.
//!
//! No allocation; blocks of 512 bytes only.

use crate::blake2b::{Blake2b, DIGEST};
use crate::gpt::{self, BIOS_BOOT_TYPE, BlockDevice, DATA_TYPE, ESP_TYPE, Extent, IoError, Partition, TABLE_BLOCKS, Table};

pub const SECTOR: usize = 512;
type Sector = [u8; SECTOR];

const BIOS: Extent = Extent { first: 2048, last: 4095 };
const ESP: Extent = Extent { first: 4096, last: 4096 + 131_072 - 1 };
const DATA_FIRST: u64 = ESP.last + 1;
/// The smallest data partition worth having: 4 MiB.
const DATA_MIN: u64 = 8192;
/// The smallest disk: about 70 MiB.
pub const MIN_BLOCKS: u64 = DATA_FIRST + DATA_MIN + TABLE_BLOCKS + 1;
/// Blocks at the start that are zero on a disk nobody uses.
const BLANK: u64 = 64;

// The FAT32 volume, in sectors from its start, one sector per cluster.
const RESERVED: u32 = 32;
const FAT_SECTORS: u32 = 1024;
const FATS: u32 = 2;
const CLUSTERS_AT: u32 = RESERVED + FATS * FAT_SECTORS;
/// Entries in one sector of a FAT.
const PER_FAT_SECTOR: u32 = 128;
const END: u32 = 0x0fff_ffff;

const ROOT: u32 = 2;
const BOOT: u32 = 3;
const LIMINE: u32 = 4;
const EFI: u32 = 5;
const EFI_BOOT: u32 = 6;
/// The two copies of the configuration, always two full clusters each: the
/// one in use is `limine.conf`, the other `limine.old`.
const CONFIGS: [u32; 2] = [8, 10];
const CONFIG_BYTES: usize = 2 * SECTOR;

/// A file's place: its first cluster and the most clusters it may have.
#[derive(Clone, Copy)]
struct Place {
    cluster: u32,
    most: u32,
}

const BIOS_SYS: Place = Place { cluster: 128, most: 1024 };
const UEFI: Place = Place { cluster: 1152, most: 2048 };
const BIOS_STAGES: Place = Place { cluster: 3200, most: 128 };
const SLOTS: [Place; 2] = [Place { cluster: 4096, most: 32_768 }, Place { cluster: 36_864, most: 32_768 }];
/// The fonts beside each kernel. A slot need not have any: disks installed
/// before there were fonts have none, and show what the kernel can draw.
const FONTS: [Place; 2] = [Place { cluster: 69_632, most: 28_672 }, Place { cluster: 98_304, most: 28_672 }];
/// The largest kernel a slot holds.
pub const KERNEL_BYTES: usize = 32_768 * SECTOR;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    A,
    B,
}

impl Slot {
    pub const fn other(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::A => "a",
            Self::B => "b",
        }
    }

    const fn index(self) -> usize {
        self as usize
    }

    /// The slot a kernel's command line says it was started from. A kernel
    /// started from anything but an installed disk has no such line.
    pub fn from_command_line(line: &str) -> Option<Self> {
        match line {
            "slot=a" => Some(Self::A),
            "slot=b" => Some(Self::B),
            _ => None,
        }
    }
}

/// What the start-up medium brings: the files of an installation.
#[derive(Clone, Copy)]
pub struct Files<'a> {
    /// The WolfOS kernel, an ELF file.
    pub kernel: &'a [u8],
    /// `limine-bios.sys`.
    pub bios_sys: &'a [u8],
    /// The boot sector and second stage that `limine bios-install` writes.
    pub bios_stages: &'a [u8],
    /// `BOOTX64.EFI`.
    pub uefi: &'a [u8],
    /// `wolf-fonts.ttc`; empty if the medium has none.
    pub fonts: &'a [u8],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Io,
    /// Blocks that are not 512 bytes.
    BlockSize,
    /// Fewer blocks than `MIN_BLOCKS`.
    TooSmall,
    /// It holds something: an installation never overwrites it.
    NotBlank,
    /// A file is missing, too large or not what its name says.
    Files,
    /// What was written reads back differently.
    Verify,
    /// Not a disk `install` made.
    NotInstalled,
    /// Its start-up files are not as WolfOS left them.
    Changed,
    /// The kernel in use is this one already.
    Same,
    /// No previous kernel to go back to.
    NoPrevious,
    /// The previous kernel does not match its digest.
    Damaged,
}

impl From<IoError> for Error {
    fn from(_: IoError) -> Self {
        Self::Io
    }
}

/// The kernels on a disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    /// The one that starts.
    pub active: Slot,
    /// Whether the other one is offered as the previous version.
    pub previous: bool,
    /// Each file's size; 0 if there is none.
    pub sizes: [u32; 2],
    /// The size of the fonts beside each; 0 if there are none.
    pub fonts: [u32; 2],
    digests: [[u8; DIGEST]; 2],
    /// The copy of the configuration in use.
    config: usize,
}

/// An installed disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct System {
    /// Where the person's volume lies.
    pub data: Extent,
}

/// Check the disk and the files, and write everything but the partition
/// table and the boot sector: until `publish`, the disk still counts as
/// blank and nothing starts from it. The caller makes the volume in `data`
/// in between.
pub fn prepare(dev: &mut impl BlockDevice, files: &Files<'_>) -> Result<System, Error> {
    let blocks = checked(dev)?;
    if blocks < MIN_BLOCKS {
        return Err(Error::TooSmall);
    }
    if !blank(dev)? {
        return Err(Error::NotBlank);
    }
    let fits = |file: &[u8], place: Place| !file.is_empty() && file.len() <= place.most as usize * SECTOR;
    if !fits(files.kernel, SLOTS[0]) || !files.kernel.starts_with(b"\x7fELF")
        || !fits(files.bios_sys, BIOS_SYS)
        || !fits(files.uefi, UEFI) || !files.uefi.starts_with(b"MZ")
        || !fits(files.bios_stages, BIOS_STAGES) || files.bios_stages.len() <= SECTOR
        || files.bios_stages[510..SECTOR] != [0x55, 0xaa]
        || files.fonts.len() > FONTS[0].most as usize * SECTOR
    {
        return Err(Error::Files);
    }
    let state = State {
        active: Slot::A,
        previous: false,
        sizes: [files.kernel.len() as u32, 0],
        fonts: [files.fonts.len() as u32, 0],
        digests: [digest(files.kernel), [0; DIGEST]],
        config: 0,
    };
    let lengths = [files.bios_sys.len(), files.uefi.len(), files.bios_stages.len()].map(|n| n as u32);
    let volume = Volume { state, lengths };
    let mut sector = [0; SECTOR];
    for at in (0..CLUSTERS_AT).chain((ROOT..CONFIGS[1]).map(at)) {
        volume.sector(at, &mut sector);
        put(dev, ESP.first + u64::from(at), &sector)?;
    }
    write_file(dev, SLOTS[0], files.kernel)?;
    write_file(dev, FONTS[0], files.fonts)?;
    write_file(dev, BIOS_SYS, files.bios_sys)?;
    write_file(dev, UEFI, files.uefi)?;
    write_file(dev, BIOS_STAGES, files.bios_stages)?;
    write_blocks(dev, BIOS.first, &files.bios_stages[SECTOR..])?;
    dev.flush()?;
    // Read it all again, from the medium as far as a disk lets one.
    for at in (0..CLUSTERS_AT).chain((ROOT..CONFIGS[1]).map(at)) {
        volume.sector(at, &mut sector);
        same(dev, ESP.first + u64::from(at), &sector)?;
    }
    check_file(dev, SLOTS[0], files.kernel)?;
    check_file(dev, FONTS[0], files.fonts)?;
    check_file(dev, BIOS_SYS, files.bios_sys)?;
    check_file(dev, UEFI, files.uefi)?;
    check_file(dev, BIOS_STAGES, files.bios_stages)?;
    check_blocks(dev, BIOS.first, &files.bios_stages[SECTOR..])?;
    Ok(System { data: Extent { first: DATA_FIRST, last: data_last(blocks) } })
}

/// Write the partition table and, last of all, the boot sector: from then on
/// the disk is an installed one. `seed` makes the identifiers of its
/// partitions its own.
pub fn publish(dev: &mut impl BlockDevice, files: &Files<'_>, seed: [u8; 16]) -> Result<(), Error> {
    let blocks = checked(dev)?;
    if blocks < MIN_BLOCKS || files.bios_stages.len() <= SECTOR {
        return Err(Error::Files);
    }
    let id = |which: u8| {
        let mut hash = Blake2b::new();
        hash.update(b"WolfOS disk");
        hash.update(&seed);
        hash.update(&[which]);
        let mut id = [0; 16];
        id.copy_from_slice(&hash.finish()[..16]);
        // A random identifier, RFC 9562 version 4.
        id[7] = id[7] & 0x0f | 0x40;
        id[8] = id[8] & 0x3f | 0x80;
        id
    };
    let data = Extent { first: DATA_FIRST, last: data_last(blocks) };
    let partitions = [
        Partition { kind: BIOS_BOOT_TYPE, id: id(1), extent: BIOS, name: "BIOS boot" },
        Partition { kind: ESP_TYPE, id: id(2), extent: ESP, name: "EFI system" },
        Partition { kind: DATA_TYPE, id: id(3), extent: data, name: "WolfOS data" },
    ];
    let table = Table { blocks, disk: id(0), partitions: &partitions };
    let mut sector = [0; SECTOR];
    for index in 0..TABLE_BLOCKS - 1 {
        table.array_block(index, &mut sector);
        put(dev, table.backup_array() + index, &sector)?;
        put(dev, 2 + index, &sector)?;
    }
    table.header(true, &mut sector);
    put(dev, blocks - 1, &sector)?;
    dev.flush()?;
    table.header(false, &mut sector);
    put(dev, 1, &sector)?;
    dev.flush()?;
    sector.copy_from_slice(&files.bios_stages[..SECTOR]);
    // What `limine bios-install` changes: where its second stage lies.
    sector[0x1a4..0x1ac].copy_from_slice(&(BIOS.first * SECTOR as u64).to_le_bytes());
    sector[440..446].fill(0);
    sector[446..].copy_from_slice(&table.protective());
    put(dev, 0, &sector)?;
    dev.flush()?;
    same(dev, 0, &sector)?;
    match open(dev)? == (System { data }) {
        true => Ok(()),
        false => Err(Error::Verify),
    }
}

/// The disk, if `install` made it. Nothing about its start-up files is
/// checked: the person's volume is there whatever became of them.
pub fn open(dev: &mut impl BlockDevice) -> Result<System, Error> {
    let blocks = checked(dev)?;
    let mut sector = [0; SECTOR];
    dev.read(0, &mut sector)?;
    if blocks < MIN_BLOCKS || !gpt::is_protective(&sector) {
        return Err(Error::NotInstalled);
    }
    for at in [1, blocks - 1] {
        let Ok(header) = gpt::read_header(dev, &mut sector, at) else { continue };
        let mut found = [None; 3];
        let mut twice = false;
        let walked = gpt::each_entry(dev, &mut sector, &header, |entry| {
            if let Some(which) = [BIOS_BOOT_TYPE, ESP_TYPE, DATA_TYPE].iter().position(|kind| *kind == entry.kind) {
                twice |= !entry.usable || found[which].replace(entry.extent).is_some();
            }
            Ok::<(), ()>(())
        });
        if walked != Ok(Ok(())) {
            continue;
        }
        if let ([Some(BIOS), Some(ESP), Some(data)], false) = (found, twice)
            && data.first == DATA_FIRST
        {
            return Ok(System { data });
        }
        return Err(Error::NotInstalled);
    }
    Err(Error::NotInstalled)
}

/// The kernels of an installed disk, as its configuration and directories
/// say. Anything WolfOS did not write there is `Changed`.
pub fn state(dev: &mut impl BlockDevice) -> Result<State, Error> {
    let mut sector = [0; SECTOR];
    let (mut sizes, mut fonts) = ([0; 2], [0; 2]);
    dev.read(cluster(BOOT), &mut sector)?;
    for entry in sector.chunks_exact(32) {
        if let Some(slot) = [Slot::A, Slot::B].into_iter().find(|slot| entry[..11] == *slot_name(*slot)) {
            sizes[slot.index()] = u32_at(entry, 28);
        }
        if let Some(slot) = [Slot::A, Slot::B].into_iter().find(|slot| entry[..11] == *fonts_name(*slot)) {
            fonts[slot.index()] = u32_at(entry, 28);
        }
    }
    dev.read(cluster(LIMINE), &mut sector)?;
    let (first, length) = sector
        .chunks_exact(32)
        .find(|entry| entry[..11] == *CONFIG_NAME && entry[11] == 0x20)
        .map(|entry| (u32::from(u16_at(entry, 20)) << 16 | u32::from(u16_at(entry, 26)), u32_at(entry, 28) as usize))
        .ok_or(Error::Changed)?;
    let config = CONFIGS.iter().position(|at| *at == first).ok_or(Error::Changed)?;
    if length != CONFIG_BYTES {
        return Err(Error::Changed);
    }
    let mut text = [0; CONFIG_BYTES];
    let (low, high) = text.split_at_mut(SECTOR);
    dev.read(cluster(first), low)?;
    dev.read(cluster(first + 1), high)?;
    for active in [Slot::A, Slot::B] {
        for previous in [false, true] {
            let mut state = State { active, previous, sizes, fonts, digests: [[0; DIGEST]; 2], config };
            // The digests are where they would be, if this is the text.
            let shape = Config::new(&state);
            let mut whole = true;
            for slot in [active, active.other()].into_iter().take(1 + usize::from(previous)) {
                let from = shape.digests[slot.index()];
                match unhex(&text[from..from + 2 * DIGEST]) {
                    Some(digest) => state.digests[slot.index()] = digest,
                    None => whole = false,
                }
                whole &= sizes[slot.index()] != 0 && sizes[slot.index()] as usize <= KERNEL_BYTES;
            }
            if whole && Config::new(&state).text == text {
                return Ok(state);
            }
        }
    }
    Err(Error::Changed)
}

/// Put `kernel` and the fonts that came with it in the slot that does not
/// start, check them there, and only then make it the one that starts; the one in use until now stays as the
/// previous version. Whatever fails, the disk goes on starting what it did.
pub fn update(dev: &mut impl BlockDevice, kernel: &[u8], fonts: &[u8]) -> Result<State, Error> {
    open(dev)?;
    let mut state = state(dev)?;
    if kernel.is_empty() || kernel.len() > KERNEL_BYTES || !kernel.starts_with(b"\x7fELF")
        || fonts.len() > FONTS[0].most as usize * SECTOR
    {
        return Err(Error::Files);
    }
    let new = digest(kernel);
    if state.digests[state.active.index()] == new {
        return Err(Error::Same);
    }
    let target = state.active.other();
    // From here on the target is not offered: not in the menu, then not
    // even as a file, before its first byte changes.
    if state.previous {
        state.previous = false;
        state.digests[target.index()] = [0; DIGEST];
        switch(dev, &mut state)?;
    }
    state.sizes[target.index()] = 0;
    state.fonts[target.index()] = 0;
    write_directory(dev, &state)?;
    let files = [(SLOTS[target.index()], kernel), (FONTS[target.index()], fonts)];
    let mut sector = [0; SECTOR];
    for (place, bytes) in files {
        for fat in 0..FATS {
            for index in 0..place.most / PER_FAT_SECTOR {
                let from = place.cluster + index * PER_FAT_SECTOR;
                fat_sector(from, &mut sector, |cluster| chained(cluster, place, bytes.len() as u32));
                put(dev, ESP.first + u64::from(RESERVED + fat * FAT_SECTORS + from / PER_FAT_SECTOR), &sector)?;
            }
        }
        write_file(dev, place, bytes)?;
    }
    dev.flush()?;
    for (place, bytes) in files {
        check_file(dev, place, bytes)?;
    }
    state.sizes[target.index()] = kernel.len() as u32;
    state.fonts[target.index()] = fonts.len() as u32;
    write_directory(dev, &state)?;
    state.digests[target.index()] = new;
    state.active = target;
    state.previous = true;
    switch(dev, &mut state)?;
    Ok(state)
}

/// Start the previous kernel from now on, if it still is what it was.
pub fn rollback(dev: &mut impl BlockDevice) -> Result<State, Error> {
    open(dev)?;
    let mut state = state(dev)?;
    if !state.previous {
        return Err(Error::NoPrevious);
    }
    if !intact(dev, &state, state.active.other())? {
        return Err(Error::Damaged);
    }
    state.active = state.active.other();
    switch(dev, &mut state)?;
    Ok(state)
}

/// Whether the kernel in `slot` matches the digest in the configuration.
pub fn intact(dev: &mut impl BlockDevice, state: &State, slot: Slot) -> Result<bool, Error> {
    let mut left = state.sizes[slot.index()] as usize;
    let mut hash = Blake2b::new();
    let mut sector = [0; SECTOR];
    let mut lba = cluster(SLOTS[slot.index()].cluster);
    while left > 0 {
        dev.read(lba, &mut sector)?;
        let take = left.min(SECTOR);
        hash.update(&sector[..take]);
        left -= take;
        lba += 1;
    }
    Ok(hash.finish() == state.digests[slot.index()])
}

/// Write `state`'s configuration to the copy not in use, check it, then
/// change the one directory sector that names the copy.
fn switch(dev: &mut impl BlockDevice, state: &mut State) -> Result<(), Error> {
    let mut lengths = [0; 3];
    let mut sector = [0; SECTOR];
    dev.read(cluster(LIMINE), &mut sector)?;
    for entry in sector.chunks_exact(32) {
        if entry[..11] == *BIOS_SYS_NAME {
            lengths[0] = u32_at(entry, 28);
        } else if entry[..11] == *BIOS_STAGES_NAME {
            lengths[2] = u32_at(entry, 28);
        }
    }
    let next = State { config: 1 - state.config, ..*state };
    let volume = Volume { state: next, lengths };
    let copy = CONFIGS[next.config];
    for at in [at(copy), at(copy + 1)] {
        volume.sector(at, &mut sector);
        put(dev, ESP.first + u64::from(at), &sector)?;
    }
    dev.flush()?;
    for at in [at(copy), at(copy + 1)] {
        volume.sector(at, &mut sector);
        same(dev, ESP.first + u64::from(at), &sector)?;
    }
    volume.sector(at(LIMINE), &mut sector);
    put(dev, cluster(LIMINE), &sector)?;
    dev.flush()?;
    same(dev, cluster(LIMINE), &sector)?;
    *state = next;
    Ok(())
}

/// The directory that names the kernels.
fn write_directory(dev: &mut impl BlockDevice, state: &State) -> Result<(), Error> {
    let mut sector = [0; SECTOR];
    Volume { state: *state, lengths: [0; 3] }.sector(at(BOOT), &mut sector);
    put(dev, cluster(BOOT), &sector)?;
    dev.flush()?;
    same(dev, cluster(BOOT), &sector)
}

fn checked(dev: &impl BlockDevice) -> Result<u64, Error> {
    if dev.block_size() == SECTOR { Ok(dev.blocks()) } else { Err(Error::BlockSize) }
}

/// Whether an installation may write here: the first blocks are zero, or
/// hold only what one that was cut short left, before its boot sector.
fn blank(dev: &mut impl BlockDevice) -> Result<bool, Error> {
    let mut sector = [0; SECTOR];
    let mut table = [false; 2];
    for lba in 0..BLANK {
        dev.read(lba, &mut sector)?;
        if sector.iter().all(|byte| *byte == 0) {
            continue;
        }
        let ours = match lba {
            1 => sector.starts_with(b"EFI PART"),
            2 => {
                let kind = |entry: usize| &sector[entry * 128..entry * 128 + 16];
                kind(0) == BIOS_BOOT_TYPE && kind(1) == ESP_TYPE && kind(2) == DATA_TYPE && u64_at(&sector, 256 + 32) == DATA_FIRST
            }
            _ => false,
        };
        if !ours {
            return Ok(false);
        }
        table[lba as usize - 1] = true;
    }
    // The array is on the disk before its header.
    Ok(table != [true, false])
}

/// The data partition ends on a 1 MiB boundary.
const fn data_last(blocks: u64) -> u64 {
    (Table::usable(blocks).last + 1) / 2048 * 2048 - 1
}

const fn at(cluster: u32) -> u32 {
    CLUSTERS_AT + cluster - 2
}

const fn cluster(cluster: u32) -> u64 {
    ESP.first + at(cluster) as u64
}

fn put(dev: &mut impl BlockDevice, lba: u64, sector: &Sector) -> Result<(), Error> {
    Ok(dev.write(lba, sector)?)
}

fn same(dev: &mut impl BlockDevice, lba: u64, want: &Sector) -> Result<(), Error> {
    let mut read = [0; SECTOR];
    dev.read(lba, &mut read)?;
    if read == *want { Ok(()) } else { Err(Error::Verify) }
}

/// `bytes` in blocks, the last one filled up with zeros.
fn blocks_of(bytes: &[u8]) -> impl Iterator<Item = Sector> + '_ {
    bytes.chunks(SECTOR).map(|chunk| {
        let mut sector = [0; SECTOR];
        sector[..chunk.len()].copy_from_slice(chunk);
        sector
    })
}

fn write_blocks(dev: &mut impl BlockDevice, first: u64, bytes: &[u8]) -> Result<(), Error> {
    (first..).zip(blocks_of(bytes)).try_for_each(|(lba, sector)| put(dev, lba, &sector))
}

fn check_blocks(dev: &mut impl BlockDevice, first: u64, bytes: &[u8]) -> Result<(), Error> {
    (first..).zip(blocks_of(bytes)).try_for_each(|(lba, sector)| same(dev, lba, &sector))
}

fn write_file(dev: &mut impl BlockDevice, place: Place, bytes: &[u8]) -> Result<(), Error> {
    write_blocks(dev, cluster(place.cluster), bytes)
}

fn check_file(dev: &mut impl BlockDevice, place: Place, bytes: &[u8]) -> Result<(), Error> {
    check_blocks(dev, cluster(place.cluster), bytes)
}

fn digest(bytes: &[u8]) -> [u8; DIGEST] {
    let mut hash = Blake2b::new();
    hash.update(bytes);
    hash.finish()
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from(u16_at(bytes, at)) | u32::from(u16_at(bytes, at + 2)) << 16
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from(u32_at(bytes, at)) | u64::from(u32_at(bytes, at + 4)) << 32
}

fn unhex(text: &[u8]) -> Option<[u8; DIGEST]> {
    let mut out = [0; DIGEST];
    for (byte, pair) in out.iter_mut().zip(text.chunks_exact(2)) {
        let digit = |letter: u8| match letter {
            b'0'..=b'9' => Some(letter - b'0'),
            b'a'..=b'f' => Some(letter - b'a' + 10),
            _ => None,
        };
        *byte = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(out)
}

/// `limine.conf`, filled up with empty lines.
struct Config {
    text: [u8; CONFIG_BYTES],
    length: usize,
    /// Where each slot's digest starts.
    digests: [usize; 2],
}

impl Config {
    fn new(state: &State) -> Self {
        let mut config = Self { text: [b'\n'; CONFIG_BYTES], length: 0, digests: [0; 2] };
        config.put(b"# Written by WolfOS; disk update and disk rollback change it.\ntimeout: 3\n");
        config.kernel(b"WolfOS", state, state.active);
        if state.previous {
            config.kernel(b"WolfOS (previous version)", state, state.active.other());
        }
        config
    }

    fn kernel(&mut self, title: &[u8], state: &State, slot: Slot) {
        self.put(b"\n/");
        self.put(title);
        self.put(b"\n    protocol: limine\n    cmdline: slot=");
        self.put(slot.name().as_bytes());
        self.put(b"\n    kernel_path: boot():/boot/");
        self.put(&slot_name(slot)[..8]);
        self.put(b"#");
        self.digests[slot.index()] = self.length;
        for byte in state.digests[slot.index()] {
            let digit = |value: u8| b"0123456789abcdef"[usize::from(value)];
            self.put(&[digit(byte >> 4), digit(byte & 15)]);
        }
        self.put(b"\n");
        // Without a digest: fonts that got damaged keep nothing from
        // starting, and whatever reads them trusts none of it.
        if state.fonts[slot.index()] != 0 {
            self.put(b"    module_path: boot():/boot/");
            self.put(&fonts_name(slot)[..8]);
            self.put(b".TTC\n");
        }
    }

    fn put(&mut self, bytes: &[u8]) {
        self.text[self.length..self.length + bytes.len()].copy_from_slice(bytes);
        self.length += bytes.len();
    }
}

const CONFIG_NAME: &[u8; 11] = b"LIMINE~1CON";
const BIOS_SYS_NAME: &[u8; 11] = b"LIMINE~1SYS";
const BIOS_STAGES_NAME: &[u8; 11] = b"LIMINE~1BIN";

const fn slot_name(slot: Slot) -> &'static [u8; 11] {
    match slot {
        Slot::A => b"WOLFOS-A   ",
        Slot::B => b"WOLFOS-B   ",
    }
}

const fn fonts_name(slot: Slot) -> &'static [u8; 11] {
    match slot {
        Slot::A => b"WOLFFN-ATTC",
        Slot::B => b"WOLFFN-BTTC",
    }
}

/// The FAT entry of `cluster` in a file of `bytes` at `place`: the next
/// cluster, the end, or free.
fn chained(cluster: u32, place: Place, bytes: u32) -> u32 {
    let end = place.cluster + bytes.div_ceil(SECTOR as u32);
    match cluster {
        _ if cluster + 1 < end => cluster + 1,
        _ if cluster + 1 == end => END,
        _ => 0,
    }
}

/// The sector of a FAT whose first entry is `from`.
fn fat_sector(from: u32, out: &mut Sector, entry: impl Fn(u32) -> u32) {
    for (cluster, raw) in (from..).zip(out.chunks_exact_mut(4)) {
        raw.copy_from_slice(&entry(cluster).to_le_bytes());
    }
}

/// The FAT32 volume of a state.
struct Volume {
    state: State,
    /// `limine-bios.sys`, `BOOTX64.EFI` and the BIOS stages.
    lengths: [u32; 3],
}

impl Volume {
    /// Sector `at` of the volume, except inside a file other than the
    /// configuration.
    fn sector(&self, at: u32, out: &mut Sector) {
        out.fill(0);
        match at {
            0 | 6 => boot_sector(out),
            1 | 7 => info_sector(out),
            RESERVED..CLUSTERS_AT => {
                let from = (at - RESERVED) % FAT_SECTORS * PER_FAT_SECTOR;
                fat_sector(from, out, |cluster| self.entry(cluster));
            }
            CLUSTERS_AT.. => self.directory(at - CLUSTERS_AT + 2, out),
            _ => {}
        }
    }

    fn entry(&self, cluster: u32) -> u32 {
        let files = [
            (BIOS_SYS, self.lengths[0]),
            (UEFI, self.lengths[1]),
            (BIOS_STAGES, self.lengths[2]),
            (SLOTS[0], self.state.sizes[0]),
            (SLOTS[1], self.state.sizes[1]),
            (FONTS[0], self.state.fonts[0]),
            (FONTS[1], self.state.fonts[1]),
        ];
        match cluster {
            0 => 0x0fff_fff8,
            1 | ROOT..=EFI_BOOT => END,
            _ if CONFIGS.contains(&cluster) => cluster + 1,
            _ if CONFIGS.contains(&(cluster - 1)) => END,
            _ => files
                .iter()
                .find(|(place, _)| (place.cluster..place.cluster + place.most).contains(&cluster))
                .map_or(0, |(place, bytes)| chained(cluster, *place, *bytes)),
        }
    }

    fn directory(&self, cluster: u32, out: &mut Sector) {
        const FOLDER: u8 = 0x10;
        const FILE: u8 = 0x20;
        let mut list = Directory { out, used: 0 };
        let mut links = |parent: u32| {
            list.add(b".          ", FOLDER, cluster, 0);
            list.add(b"..         ", FOLDER, parent, 0);
        };
        match cluster {
            ROOT => {
                list.add(b"WOLFOS     ", 0x08, 0, 0);
                list.add(b"BOOT       ", FOLDER, BOOT, 0);
                list.add(b"EFI        ", FOLDER, EFI, 0);
            }
            BOOT => {
                links(0);
                list.add(b"LIMINE     ", FOLDER, LIMINE, 0);
                for slot in [Slot::A, Slot::B] {
                    let size = self.state.sizes[slot.index()];
                    if size != 0 {
                        list.add(slot_name(slot), FILE, SLOTS[slot.index()].cluster, size);
                    }
                    let size = self.state.fonts[slot.index()];
                    if size != 0 {
                        list.add(fonts_name(slot), FILE, FONTS[slot.index()].cluster, size);
                    }
                }
            }
            LIMINE => {
                links(BOOT);
                let config = CONFIGS[self.state.config];
                list.long("limine.conf", CONFIG_NAME);
                list.add(CONFIG_NAME, FILE, config, CONFIG_BYTES as u32);
                list.add(b"LIMINE  OLD", FILE, CONFIGS[1 - self.state.config], CONFIG_BYTES as u32);
                list.long("limine-bios.sys", BIOS_SYS_NAME);
                list.add(BIOS_SYS_NAME, FILE, BIOS_SYS.cluster, self.lengths[0]);
                list.long("limine-bios-hdd.bin", BIOS_STAGES_NAME);
                list.add(BIOS_STAGES_NAME, FILE, BIOS_STAGES.cluster, self.lengths[2]);
            }
            EFI => {
                links(0);
                list.add(b"BOOT       ", FOLDER, EFI_BOOT, 0);
            }
            EFI_BOOT => {
                links(EFI);
                list.add(b"BOOTX64 EFI", FILE, UEFI.cluster, self.lengths[1]);
            }
            _ => {
                let copy = CONFIGS[self.state.config];
                if let Some(half) = cluster.checked_sub(copy).filter(|half| *half < 2) {
                    let from = half as usize * SECTOR;
                    out.copy_from_slice(&Config::new(&self.state).text[from..from + SECTOR]);
                }
            }
        }
    }
}

/// The entries of a one-sector directory.
struct Directory<'a> {
    out: &'a mut Sector,
    used: usize,
}

impl Directory<'_> {
    fn next(&mut self) -> &mut [u8] {
        self.used += 1;
        &mut self.out[(self.used - 1) * 32..self.used * 32]
    }

    fn add(&mut self, name: &[u8; 11], attributes: u8, cluster: u32, size: u32) {
        let entry = self.next();
        entry[..11].copy_from_slice(name);
        entry[11] = attributes;
        // 1 January 1980, the first date there is: the volume is the same
        // bytes for the same files.
        for date in [16, 18, 24] {
            entry[date..date + 2].copy_from_slice(&0x0021u16.to_le_bytes());
        }
        entry[20..22].copy_from_slice(&((cluster >> 16) as u16).to_le_bytes());
        entry[26..28].copy_from_slice(&(cluster as u16).to_le_bytes());
        entry[28..32].copy_from_slice(&size.to_le_bytes());
    }

    /// The long name that the next entry, `short`, also goes by.
    fn long(&mut self, name: &str, short: &[u8; 11]) {
        let sum = short.iter().fold(0u8, |sum, byte| sum.rotate_right(1).wrapping_add(*byte));
        let name = name.as_bytes();
        let pieces = name.len().div_ceil(13);
        for piece in (0..pieces).rev() {
            let entry = self.next();
            entry[0] = piece as u8 + 1 | if piece + 1 == pieces { 0x40 } else { 0 };
            entry[11] = 0x0f;
            entry[13] = sum;
            let places = (1..11).step_by(2).chain((14..26).step_by(2)).chain((28..32).step_by(2));
            for (letter, place) in (piece * 13..).zip(places) {
                let unit: u16 = match letter {
                    _ if letter < name.len() => name[letter].into(),
                    _ if letter == name.len() => 0,
                    _ => 0xffff,
                };
                entry[place..place + 2].copy_from_slice(&unit.to_le_bytes());
            }
        }
    }
}

fn boot_sector(out: &mut Sector) {
    out[..3].copy_from_slice(&[0xeb, 0x58, 0x90]);
    out[3..11].copy_from_slice(b"WOLFOS  ");
    out[11..13].copy_from_slice(&(SECTOR as u16).to_le_bytes());
    out[13] = 1;
    out[14..16].copy_from_slice(&(RESERVED as u16).to_le_bytes());
    out[16] = FATS as u8;
    out[21] = 0xf8;
    out[24..26].copy_from_slice(&63u16.to_le_bytes());
    out[26..28].copy_from_slice(&255u16.to_le_bytes());
    out[28..32].copy_from_slice(&(ESP.first as u32).to_le_bytes());
    out[32..36].copy_from_slice(&(ESP.blocks() as u32).to_le_bytes());
    out[36..40].copy_from_slice(&FAT_SECTORS.to_le_bytes());
    out[44..48].copy_from_slice(&ROOT.to_le_bytes());
    out[48..50].copy_from_slice(&1u16.to_le_bytes());
    out[50..52].copy_from_slice(&6u16.to_le_bytes());
    out[64] = 0x80;
    out[66] = 0x29;
    out[67..71].copy_from_slice(b"WOLF");
    out[71..82].copy_from_slice(b"WOLFOS     ");
    out[82..90].copy_from_slice(b"FAT32   ");
    // Nothing starts here: halt, for a BIOS that tries.
    out[90..93].copy_from_slice(&[0xf4, 0xeb, 0xfd]);
    out[510..].copy_from_slice(&[0x55, 0xaa]);
}

/// The counts of free clusters are left unknown, as the format allows.
fn info_sector(out: &mut Sector) {
    out[..4].copy_from_slice(b"RRaA");
    out[484..488].copy_from_slice(b"rrAa");
    out[488..496].fill(0xff);
    out[510..].copy_from_slice(&[0x55, 0xaa]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// A disk with a volatile cache: a write is lost at a power cut unless a
    /// flush followed it, and any of the others may be.
    #[derive(Clone)]
    struct Disk {
        blocks: u64,
        medium: BTreeMap<u64, Sector>,
        cache: BTreeMap<u64, Sector>,
        writes: usize,
        /// Writes until the power goes.
        left: Option<usize>,
        bad: Option<u64>,
    }

    impl Disk {
        fn new(blocks: u64) -> Self {
            Self { blocks, medium: BTreeMap::new(), cache: BTreeMap::new(), writes: 0, left: None, bad: None }
        }

        /// The medium after a cut, with some of the cached writes on it.
        fn after_cut(mut self, seed: usize) -> Self {
            for (index, (lba, sector)) in std::mem::take(&mut self.cache).into_iter().enumerate() {
                if [false, true, index % 2 == 0, index % 2 == 1][seed % 4] {
                    self.medium.insert(lba, sector);
                }
            }
            self.left = None;
            self
        }
    }

    impl BlockDevice for Disk {
        fn block_size(&self) -> usize {
            SECTOR
        }
        fn blocks(&self) -> u64 {
            self.blocks
        }
        fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> {
            if self.left == Some(0) || self.bad == Some(lba) || lba >= self.blocks {
                return Err(IoError);
            }
            let held = self.cache.get(&lba).or_else(|| self.medium.get(&lba));
            block.copy_from_slice(held.unwrap_or(&[0; SECTOR]));
            Ok(())
        }
        fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
            assert!(lba < self.blocks && block.len() == SECTOR);
            match &mut self.left {
                Some(0) => return Err(IoError),
                Some(left) => *left -= 1,
                None => {}
            }
            self.writes += 1;
            self.cache.insert(lba, block.try_into().unwrap());
            Ok(())
        }
        fn flush(&mut self) -> Result<(), IoError> {
            if self.left == Some(0) {
                return Err(IoError);
            }
            self.medium.append(&mut self.cache);
            Ok(())
        }
    }

    fn file(start: &[u8], length: usize, seed: usize) -> Vec<u8> {
        let mut bytes: Vec<u8> = (0..length).map(|i| (i * 31 + i / 256 + seed) as u8).collect();
        bytes[..start.len()].copy_from_slice(start);
        bytes
    }

    struct Medium {
        kernel: Vec<u8>,
        bios_sys: Vec<u8>,
        bios_stages: Vec<u8>,
        uefi: Vec<u8>,
        fonts: Vec<u8>,
    }

    impl Medium {
        fn new() -> Self {
            let mut bios_stages = file(b"\xeb\x3c", 22_000, 3);
            bios_stages[510..512].copy_from_slice(&[0x55, 0xaa]);
            Self { kernel: kernel(1), bios_sys: file(b"", 250_001, 2), bios_stages, uefi: file(b"MZ", 300_000, 4), fonts: fonts(&kernel(1)) }
        }
        fn files(&self) -> Files<'_> {
            Files { kernel: &self.kernel, bios_sys: &self.bios_sys, bios_stages: &self.bios_stages, uefi: &self.uefi, fonts: &self.fonts }
        }
    }

    fn kernel(version: usize) -> Vec<u8> {
        file(b"\x7fELF", 1700 + 512 * version, 11 * version)
    }

    /// The fonts that come with a kernel of these tests.
    fn fonts(kernel: &[u8]) -> Vec<u8> {
        file(b"ttcf", 900 + kernel.len(), kernel.len())
    }

    fn update_to(disk: &mut Disk, version: usize) -> Result<State, Error> {
        update(disk, &kernel(version), &fonts(&kernel(version)))
    }

    fn installed(medium: &Medium) -> Disk {
        let mut disk = Disk::new(MIN_BLOCKS);
        prepare(&mut disk, &medium.files()).unwrap();
        publish(&mut disk, &medium.files(), *b"seed of the disk").unwrap();
        disk
    }

    /// FAT32 as another system reads it, written from the specification and
    /// not from the code above.
    struct Reader<'a> {
        disk: &'a mut Disk,
        start: u64,
        reserved: u64,
        fat: u64,
    }

    impl<'a> Reader<'a> {
        fn open(disk: &'a mut Disk) -> Self {
            let mut table = [0; SECTOR];
            disk.read(2, &mut table).unwrap();
            assert_eq!(table[128..144], [0x28, 0x73, 0x2a, 0xc1, 0x1f, 0xf8, 0xd2, 0x11, 0xba, 0x4b, 0, 0xa0, 0xc9, 0x3e, 0xc9, 0x3b]);
            let start = u64_at(&table, 128 + 32);
            let mut boot = [0; SECTOR];
            disk.read(start, &mut boot).unwrap();
            assert_eq!((u16_at(&boot, 11), boot[13], boot[16], u16_at(&boot, 17), u16_at(&boot, 22)), (512, 1, 2, 0, 0));
            assert_eq!(u64::from(u32_at(&boot, 32)), u64_at(&table, 128 + 40) - start + 1);
            let (reserved, fat) = (u64::from(u16_at(&boot, 14)), u64::from(u32_at(&boot, 36)));
            let clusters = u64::from(u32_at(&boot, 32)) - reserved - 2 * fat;
            assert!(clusters >= 65_525 && (clusters + 2) * 4 <= fat * 512, "{clusters} clusters");
            Self { disk, start, reserved, fat }
        }

        fn next(&mut self, cluster: u32) -> u32 {
            let mut copies = [[0; SECTOR]; 2];
            for (copy, sector) in (0..).zip(&mut copies) {
                self.disk.read(self.start + self.reserved + copy * self.fat + u64::from(cluster / 128), sector).unwrap();
            }
            u32_at(&copies[0], cluster as usize % 128 * 4) & 0x0fff_ffff
        }

        fn chain(&mut self, mut cluster: u32) -> Vec<u8> {
            let mut bytes = Vec::new();
            while cluster < 0x0fff_fff8 {
                assert!(cluster >= 2 && bytes.len() < 1 << 25, "a broken chain");
                let mut sector = [0; SECTOR];
                self.disk.read(self.start + self.reserved + 2 * self.fat + u64::from(cluster) - 2, &mut sector).unwrap();
                bytes.extend(sector);
                cluster = self.next(cluster);
            }
            bytes
        }

        /// Name, attributes, first cluster and size of each entry.
        fn list(&mut self, cluster: u32) -> Vec<(String, u8, u32, u32)> {
            let (mut list, mut long) = (Vec::new(), Vec::new());
            for entry in self.chain(cluster).chunks(32).take_while(|entry| entry[0] != 0) {
                if entry[11] == 0x0f {
                    let sum = entry[13];
                    let units: Vec<u16> = [1..11, 14..26, 28..32].into_iter().flatten().step_by(1).collect::<Vec<_>>()
                        .chunks(2).map(|at| u16_at(entry, at[0])).collect();
                    let part = String::from_utf16(&units.into_iter().take_while(|unit| *unit != 0).collect::<Vec<_>>()).unwrap();
                    assert_eq!(usize::from(entry[0] & 0x40 != 0), usize::from(long.is_empty()));
                    long.push((sum, part));
                    continue;
                }
                let sum = entry[..11].iter().fold(0u8, |sum, byte| ((sum & 1) << 7).wrapping_add(sum >> 1).wrapping_add(*byte));
                assert!(long.iter().all(|(want, _)| *want == sum));
                let short = String::from_utf8(entry[..11].to_vec()).unwrap();
                let name = if long.is_empty() {
                    let (stem, end) = short.split_at(8);
                    format!("{}.{}", stem.trim_end(), end.trim_end()).trim_end_matches('.').to_string()
                } else {
                    long.drain(..).rev().map(|(_, part)| part).collect()
                };
                list.push((name, entry[11], u32::from(u16_at(entry, 20)) << 16 | u32::from(u16_at(entry, 26)), u32_at(entry, 28)));
            }
            assert!(long.is_empty());
            list
        }

        fn file(&mut self, path: &str) -> Option<Vec<u8>> {
            let mut at = 2;
            let mut parts = path.split('/').peekable();
            while let Some(part) = parts.next() {
                let (_, kind, cluster, size) =
                    self.list(at).into_iter().find(|entry| entry.0.eq_ignore_ascii_case(part) && entry.1 != 8)?;
                assert_eq!(kind == 0x10, parts.peek().is_some(), "{path}");
                if parts.peek().is_none() {
                    let mut bytes = self.chain(cluster);
                    assert_eq!(bytes.len(), (size as usize).next_multiple_of(SECTOR), "{path}");
                    bytes.truncate(size as usize);
                    return Some(bytes);
                }
                at = cluster;
            }
            None
        }
    }

    /// The kernels Limine offers, in order: slot, bytes, and whether they
    /// match the digest beside the path.
    fn offered(disk: &mut Disk) -> Vec<(String, Vec<u8>, bool)> {
        let mut sector = [0; SECTOR];
        disk.read(0, &mut sector).unwrap();
        assert_eq!(sector[510..], [0x55, 0xaa]);
        let mut reader = Reader::open(disk);
        let config = String::from_utf8(reader.file("boot/limine/limine.conf").unwrap()).unwrap();
        let field = |name: &str| config.lines().filter_map(|line| line.trim().strip_prefix(name)).map(String::from).collect::<Vec<_>>();
        let slots = field("cmdline: slot=");
        let titles = config.lines().filter(|line| line.starts_with('/')).count();
        let kernels = field("kernel_path: boot():/");
        let mut modules = field("module_path: boot():/");
        assert!(modules.is_empty() || modules.len() == kernels.len());
        assert_eq!((slots.len(), titles), (kernels.len(), kernels.len()));
        slots.into_iter().zip(kernels).map(|(slot, path)| {
            let (path, want) = path.split_once('#').unwrap();
            let bytes = reader.file(path).unwrap_or_default();
            let hex: String = digest(&bytes).iter().map(|byte| format!("{byte:02x}")).collect();
            let whole = hex == want;
            if whole && !modules.is_empty() {
                assert!(reader.file(&modules.remove(0)).unwrap() == fonts(&bytes), "the fonts that came with it");
            }
            (slot, bytes, whole)
        }).collect()
    }

    #[test]
    fn an_installation_is_a_disk_other_systems_read() {
        let medium = Medium::new();
        let mut disk = installed(&medium);
        assert!(disk.cache.is_empty(), "all of it is on the medium");
        assert_eq!(offered(&mut disk), [("a".into(), medium.kernel.clone(), true)]);
        let mut reader = Reader::open(&mut disk);
        assert_eq!(reader.file("EFI/BOOT/BOOTX64.EFI").unwrap(), medium.uefi);
        assert_eq!(reader.file("boot/limine/limine-bios.sys").unwrap(), medium.bios_sys);
        assert_eq!(reader.file("boot/limine/limine-bios-hdd.bin").unwrap(), medium.bios_stages);
        assert_eq!(reader.list(2)[0], ("WOLFOS".into(), 8, 0, 0));
        // The boot sector is Limine's, with the second stage's place in it
        // and a protective record.
        let mut sector = [0; SECTOR];
        disk.read(0, &mut sector).unwrap();
        assert_eq!((&sector[..0x1a4], u64_at(&sector, 0x1a4)), (&medium.bios_stages[..0x1a4], 2048 * 512));
        assert!(gpt::is_protective(&sector) && sector[446] == 0);
        check_blocks(&mut disk, 2048, &medium.bios_stages[SECTOR..]).unwrap();

        let system = open(&mut disk).unwrap();
        assert_eq!(system.data.first, 135_168);
        assert!(system.data.blocks() >= DATA_MIN && (system.data.last + 1) % 2048 == 0, "{system:?}");
        let state = state(&mut disk).unwrap();
        assert_eq!((state.active, state.previous, state.sizes), (Slot::A, false, [medium.kernel.len() as u32, 0]));
        assert_eq!(rollback(&mut disk), Err(Error::NoPrevious));
        // The backup table serves when the first is damaged.
        disk.medium.insert(1, [7; SECTOR]);
        assert_eq!(open(&mut disk), Ok(system));
        disk.medium.insert(MIN_BLOCKS - 1, [7; SECTOR]);
        assert_eq!(open(&mut disk), Err(Error::NotInstalled));
    }

    #[test]
    fn only_a_blank_disk_and_whole_files_are_accepted() {
        let medium = Medium::new();
        let files = medium.files();
        assert_eq!(prepare(&mut Disk::new(MIN_BLOCKS - 1), &files), Err(Error::TooSmall));
        assert_eq!(open(&mut Disk::new(MIN_BLOCKS)), Err(Error::NotInstalled));
        for (lba, bytes) in [(0, &b"a boot sector"[..]), (1, b"EFI PART"), (2, b"entries"), (40, b"a file system")] {
            let mut disk = Disk::new(MIN_BLOCKS);
            let mut sector = [0; SECTOR];
            sector[..bytes.len()].copy_from_slice(bytes);
            disk.medium.insert(lba, sector);
            assert_eq!(prepare(&mut disk, &files), Err(Error::NotBlank), "block {lba}");
            assert_eq!(disk.writes, 0);
        }
        // An installed disk is not blank either.
        assert_eq!(prepare(&mut installed(&medium), &files), Err(Error::NotBlank));
        for files in [
            Files { kernel: b"", ..files },
            Files { kernel: b"not ELF", ..files },
            Files { uefi: b"no", ..files },
            Files { bios_sys: b"", ..files },
            Files { bios_stages: &files.bios_stages[..512], ..files },
            Files { bios_stages: files.uefi, ..files },
        ] {
            let mut disk = Disk::new(MIN_BLOCKS);
            assert_eq!(prepare(&mut disk, &files), Err(Error::Files));
            assert_eq!(disk.writes, 0);
        }
    }

    /// Until its last write a disk counts as blank and starts nothing; after
    /// a cut, installing again works.
    #[test]
    fn an_installation_cut_short_can_be_done_again() {
        let medium = Medium::new();
        let files = medium.files();
        let mut done = Disk::new(MIN_BLOCKS);
        prepare(&mut done, &files).unwrap();
        let prepared = done.clone();
        done.writes = 0;
        publish(&mut done, &files, [1; 16]).unwrap();
        for cut in 0..=done.writes {
            for seed in 0..4 {
                let mut disk = prepared.clone();
                disk.left = Some(cut);
                let result = publish(&mut disk, &files, [1; 16]);
                let mut disk = disk.after_cut(seed);
                let starts = open(&mut disk).is_ok();
                assert!(starts || result.is_err());
                assert_eq!(blank(&mut disk).unwrap(), !starts, "cut after {cut} writes, seed {seed}");
                if starts {
                    assert_eq!(offered(&mut disk).len(), 1);
                }
            }
        }
        for cut in (0..prepared.writes).step_by(499) {
            let mut disk = Disk::new(MIN_BLOCKS);
            disk.left = Some(cut);
            assert_eq!(prepare(&mut disk, &files), Err(Error::Io));
            let mut disk = disk.after_cut(cut);
            assert!(blank(&mut disk).unwrap() && open(&mut disk).is_err());
        }
    }

    #[test]
    fn an_update_keeps_the_previous_kernel_and_a_rollback_returns_to_it() {
        let medium = Medium::new();
        let mut disk = installed(&medium);
        assert_eq!(update(&mut disk, &medium.kernel, b""), Err(Error::Same));
        assert_eq!(update(&mut disk, b"not ELF", b""), Err(Error::Files));
        let after = update_to(&mut disk, 2).unwrap();
        assert_eq!((after.active, after.previous), (Slot::B, true));
        assert_eq!(state(&mut disk), Ok(after));
        let (one, two, three) = (kernel(1), kernel(2), kernel(3));
        assert_eq!(offered(&mut disk), [("b".into(), two.clone(), true), ("a".into(), one.clone(), true)]);
        // Back, and back again.
        assert_eq!(rollback(&mut disk).unwrap().active, Slot::A);
        assert_eq!(offered(&mut disk), [("a".into(), one.clone(), true), ("b".into(), two.clone(), true)]);
        assert_eq!(rollback(&mut disk).unwrap().active, Slot::B);
        // The next one replaces the oldest.
        update_to(&mut disk, 3).unwrap();
        assert_eq!(offered(&mut disk), [("a".into(), three.clone(), true), ("b".into(), two.clone(), true)]);
        // A damaged kernel is not gone back to, and what starts is left alone.
        let place = cluster(SLOTS[1].cluster) + 1;
        disk.medium.get_mut(&place).unwrap()[9] ^= 1;
        let state = state(&mut disk).unwrap();
        assert_eq!((intact(&mut disk, &state, Slot::A), intact(&mut disk, &state, Slot::B)), (Ok(true), Ok(false)));
        assert_eq!(rollback(&mut disk), Err(Error::Damaged));
        assert_eq!(offered(&mut disk)[0], ("a".into(), three, true));
        assert!(!offered(&mut disk)[1].2, "Limine refuses it too");
        // And the person's part of the disk was never written.
        assert!(disk.medium.range(DATA_FIRST..=MIN_BLOCKS - 1 - TABLE_BLOCKS).next().is_none());
    }

    /// Whenever the power goes, and whichever cached writes are lost, the
    /// first kernel offered is the old one or the new one, whole.
    #[test]
    fn a_cut_during_an_update_or_a_rollback_leaves_a_whole_kernel() {
        let medium = Medium::new();
        let mut before = installed(&medium);
        update_to(&mut before, 2).unwrap();
        before.writes = 0;
        type Change = fn(&mut Disk) -> Result<State, Error>;
        let changes: [(Change, usize); 2] = [(|disk| update_to(disk, 3), 3), (rollback, 1)];
        for (change, new) in changes {
            let mut done = before.clone();
            change(&mut done).unwrap();
            assert!(done.cache.is_empty());
            let mut seen = [false; 2];
            for cut in 0..=done.writes {
                for seed in 0..4 {
                    let mut disk = before.clone();
                    disk.left = Some(cut);
                    let finished = change(&mut disk).is_ok();
                    let mut disk = disk.after_cut(seed);
                    let kernels = offered(&mut disk);
                    assert!(kernels.iter().all(|kernel| kernel.2), "cut after {cut} writes, seed {seed}");
                    let is_new = kernels[0].1 == kernel(new);
                    assert!(is_new || kernels[0].1 == kernel(2));
                    assert!(is_new || !finished);
                    seen[usize::from(is_new)] = true;
                    // It is no dead end: the same update works from there.
                    if cut % 40 == seed * 10 && !is_new {
                        update_to(&mut disk, 4).unwrap();
                        assert_eq!(offered(&mut disk)[0].1, kernel(4));
                    }
                }
            }
            assert_eq!(seen, [true; 2]);
        }
    }

    #[test]
    fn start_up_files_someone_changed_are_left_alone() {
        let medium = Medium::new();
        let whole = installed(&medium);
        for (cluster_, at, byte) in [(CONFIGS[0], 70, b'9'), (LIMINE, 0x60 + 26, 9), (BOOT, 0x60, b'X')] {
            let mut disk = whole.clone();
            disk.medium.get_mut(&cluster(cluster_)).unwrap()[at] = byte;
            assert_eq!(state(&mut disk), Err(Error::Changed), "cluster {cluster_}");
            disk.writes = 0;
            assert_eq!(update_to(&mut disk, 2), Err(Error::Changed));
            assert_eq!(rollback(&mut disk), Err(Error::Changed));
            assert_eq!(disk.writes, 0);
            // The person's files stay reachable.
            assert!(open(&mut disk).is_ok());
        }
        let mut disk = whole.clone();
        disk.bad = Some(cluster(BOOT));
        assert_eq!(update_to(&mut disk, 2), Err(Error::Io));
    }

    /// A disk from before there were fonts, or from a medium without them.
    #[test]
    fn a_disk_without_fonts_starts_and_gets_them_with_an_update() {
        let medium = Medium { fonts: Vec::new(), ..Medium::new() };
        let mut disk = installed(&medium);
        let config = |disk: &mut Disk| String::from_utf8(Reader::open(disk).file("boot/limine/limine.conf").unwrap()).unwrap();
        assert!(!config(&mut disk).contains("module_path"));
        assert_eq!(offered(&mut disk).len(), 1);
        let state = update_to(&mut disk, 2).unwrap();
        assert_eq!(state.fonts, [0, fonts(&kernel(2)).len() as u32]);
        assert_eq!(config(&mut disk).matches("module_path: boot():/boot/WOLFFN-B.TTC\n").count(), 1);
        assert_eq!(Reader::open(&mut disk).file("boot/WOLFFN-B.TTC").unwrap(), fonts(&kernel(2)));
        // And back: the older kernel starts without any, as before.
        assert_eq!(rollback(&mut disk).unwrap().active, Slot::A);
        assert_eq!(update(&mut disk, &kernel(3), &vec![0; FONTS[0].most as usize * SECTOR + 1]), Err(Error::Files));
        assert!(FONTS[1].cluster + FONTS[1].most <= FAT_SECTORS * PER_FAT_SECTOR - 2 * PER_FAT_SECTOR);
        assert!(u64::from(at(FONTS[1].cluster + FONTS[1].most)) <= ESP.blocks());
    }

    #[test]
    fn a_kernel_knows_its_slot_from_its_command_line() {
        for slot in [Slot::A, Slot::B] {
            assert_eq!(Slot::from_command_line(&format!("slot={}", slot.name())), Some(slot));
        }
        assert_eq!(Slot::from_command_line(""), None);
        assert_eq!(Slot::from_command_line("slot=c"), None);
    }
}
