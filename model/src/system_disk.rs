//! A disk WolfOS starts from by itself (ADR-0437): what an installation
//! writes, and how an update replaces the kernel so that the disk starts
//! one whole kernel or the other, whenever the power goes.
//!
//! Three partitions behind a GPT, always at the same places:
//!
//! - BIOS boot: Limine's second stage, for machines that start through a BIOS.
//! - EFI system, 64 MiB of FAT32: Limine for UEFI, its configuration, and two
//!   slots, each of 10 MiB for a kernel and 20 MiB for the fonts, words and
//!   voice that came with it (ADR-0449, ADR-0460).
//! - WolfOS data, the rest of the disk: the person's WolfFS volume.
//!
//! The FAT32 volume is a function of a few numbers (`State`), so there is no
//! general FAT writer to get wrong. Every file starts at a fixed cluster and
//! lies in one piece, but for fonts over 14 MiB: they go on in the last 6 MiB
//! of the place that was their kernel's alone on disks from before. So those
//! disks take them too. No two slots share a sector of the FAT.
//!
//! Limine starts WolfStart (ADR-0459), named with its BLAKE2b digest, and
//! loads both kernels for it. Which of them starts is written in a record
//! (`boot_slots`), kept twice: writing its next copy is the one moment at
//! which an update or a rollback takes effect. Limine's configuration
//! changes only when a kernel comes or goes or WolfStart is replaced. It has
//! two copies too, and one directory sector says which is meant.
//!
//! A disk of an installation today is sealed (ADR-0539): its Limine for UEFI
//! carries the digest of its configuration, and with that of WolfStart, so
//! who measures the one file that the firmware starts knows all that runs
//! until a kernel's signature is checked. Nothing of that changes with an
//! update: both slots are always named, and a slot without a file has a few
//! words in its place. Only another WolfStart changes it. That Limine finds
//! its configuration beside itself, so one directory sector changes both.
//!
//! A disk from before WolfStart names its kernels in the configuration
//! itself, the one to start first. It starts as it did, and the next update
//! gives it WolfStart.
//!
//! No allocation; blocks of 512 bytes only.

use crate::blake2b::{Blake2b, DIGEST};
use crate::boot_slots::{self, Manifest, PolicyError, RECORD_BYTES, Record, SlotState};
pub use crate::boot_slots::Slot;
use crate::sha256::{Sha256, sha256};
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
/// On a sealed disk, the same two for UEFI.
const UEFI_CONFIGS: [u32; 2] = [20, 22];
/// And what is there of a file that is not: both kernels, then both fonts.
const NOTHINGS: u32 = 16;
/// It starts with this, and is a sector long.
pub const NOTHING: &[u8] = b"WolfOS: there is no file here\n";

/// A file's place: its first cluster and the most clusters it may have.
#[derive(Clone, Copy)]
struct Place {
    cluster: u32,
    most: u32,
}

const BIOS_SYS: Place = Place { cluster: 128, most: 1024 };
/// On a sealed disk, its two copies: Limine with the digest of the
/// configuration of the same number.
const UEFIS: [Place; 2] = [Place { cluster: 1152, most: 1024 }, Place { cluster: 2176, most: 1024 }];
/// What stands in Limine before the digest, 128 letters.
const DIGEST_MARK: &[u8] = b"++CONFIG_B2SUM_SIGNATURE++";
const BIOS_STAGES: Place = Place { cluster: 3200, most: 128 };
const SLOTS: [Place; 2] = [Place { cluster: 4096, most: 32_768 }, Place { cluster: 36_864, most: 32_768 }];
/// The fonts beside each kernel. A slot need not have any: disks installed
/// before there were fonts have none, and show what the kernel can draw.
const FONTS: [Place; 2] = [Place { cluster: 69_632, most: 28_672 }, Place { cluster: 98_304, most: 28_672 }];
/// The clusters of a kernel's place that are its own; the fonts beside it may
/// go on in the others.
const KERNEL_OWN: u32 = 20_480;
/// Where the fonts of each slot go on.
const FONTS_ON: [Place; 2] = [
    Place { cluster: SLOTS[0].cluster + KERNEL_OWN, most: SLOTS[0].most - KERNEL_OWN },
    Place { cluster: SLOTS[1].cluster + KERNEL_OWN, most: SLOTS[1].most - KERNEL_OWN },
];
/// The largest kernel put in a slot.
pub const KERNEL_BYTES: usize = KERNEL_OWN as usize * SECTOR;
/// The largest one a slot from before may hold.
const KERNEL_HELD: usize = SLOTS[0].most as usize * SECTOR;
/// The most fonts put in a slot.
pub const FONT_BYTES: usize = (FONTS[0].most + FONTS_ON[0].most) as usize * SECTOR;

/// WolfStart, in the place not in use when it is replaced.
const STARTS: [Place; 2] = [Place { cluster: 3328, most: 384 }, Place { cluster: 3712, most: 384 }];
/// The record's two copies, then each slot's signature, a sector each.
const RECORD: Place = Place { cluster: 12, most: 4 };
pub const RECORD_FILE: usize = 4 * SECTOR;
/// A signed manifest as `wolfos_image` reads it: the manifest, then the
/// signature over it.
pub const SIGNATURE: usize = 57 + 64;
/// What the sector of WolfStart's file that lists its keys begins with.
pub const KEYS_MAGIC: &[u8; 16] = b"WolfStart keys 1";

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
    /// WolfStart, an ELF file.
    pub start: &'a [u8],
    /// The kernel's signed manifest; empty if nobody signed it.
    pub signature: &'a [u8],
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
    /// Its security version is below that of a kernel this disk confirmed.
    TooOld,
    /// The kernel in use has not proven itself yet, so the previous one is
    /// still needed.
    Unproven,
}

impl From<PolicyError> for Error {
    fn from(why: PolicyError) -> Self {
        match why {
            PolicyError::Rollback => Self::TooOld,
            PolicyError::ActiveUnconfirmed | PolicyError::NotPendingActive => Self::Unproven,
            PolicyError::NoPrevious => Self::NoPrevious,
            // After four billion changes.
            PolicyError::GenerationExhausted => Self::Changed,
        }
    }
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
    /// Each kernel's digest, on a disk without WolfStart.
    digests: [[u8; DIGEST]; 2],
    /// The copy of the configuration in use.
    config: usize,
    start: Option<Start>,
    uefi: Option<Uefi>,
}

/// The start through UEFI of a sealed disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Uefi {
    /// The copy in use, of Limine and of its configuration.
    copy: usize,
    /// The size of each Limine; 0 if there is none.
    sizes: [u32; 2],
    /// Where the digest lies in it.
    mark: u32,
    /// The BIOS still starts through the WolfStart from before: the power
    /// went between the two.
    ahead: bool,
}

/// WolfStart on a disk, and what it goes by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Start {
    /// Its place in use, the size of the file in each, and its digest.
    place: usize,
    sizes: [u32; 2],
    digest: [u8; DIGEST],
    /// The kernels Limine loads for it.
    listed: [bool; 2],
    record: Record,
    /// The copy the record came from.
    copy: usize,
}

impl State {
    /// How the kernel in `slot` stands with WolfStart; `None` without it.
    pub fn standing(&self, slot: Slot) -> Option<SlotState> {
        self.start.map(|start| start.record.slot(slot).state)
    }

    /// Whether what the firmware measures of this disk stands for all that
    /// runs before the kernel.
    pub fn sealed(&self) -> bool {
        self.uefi.is_some()
    }

    /// The record decides which starts.
    fn follow(&mut self) {
        if let Some(start) = self.start {
            self.active = start.record.active;
            let other = self.active.other();
            self.previous = start.listed[other.index()]
                && matches!(start.record.slot(other).state, SlotState::Good | SlotState::Pending { tries: 1.. });
        }
    }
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
    if !fits(files.kernel, Place { most: KERNEL_OWN, ..SLOTS[0] }) || !files.kernel.starts_with(b"\x7fELF")
        || !fits(files.bios_sys, BIOS_SYS)
        || !fits(files.uefi, UEFIS[0]) || !files.uefi.starts_with(b"MZ")
        || !fits(files.bios_stages, BIOS_STAGES) || files.bios_stages.len() <= SECTOR
        || files.bios_stages[510..SECTOR] != [0x55, 0xaa]
        || files.fonts.len() > FONT_BYTES
        || !fits(files.start, STARTS[0]) || !files.start.starts_with(b"\x7fELF")
        || !signature_fits(files.signature)
    {
        return Err(Error::Files);
    }
    let mark = files.uefi.windows(DIGEST_MARK.len()).position(|at| at == DIGEST_MARK).map(|at| at + DIGEST_MARK.len());
    let mark = mark.filter(|at| at + 2 * DIGEST <= files.uefi.len()).ok_or(Error::Files)? as u32;
    let record = Record::install(manifest(files));
    let state = State {
        active: Slot::A,
        previous: false,
        sizes: [files.kernel.len() as u32, 0],
        fonts: [files.fonts.len() as u32, 0],
        digests: [[0; DIGEST]; 2],
        config: 0,
        start: Some(Start {
            place: 0,
            sizes: [files.start.len() as u32, 0],
            digest: digest(files.start),
            listed: [true; 2],
            record,
            copy: 0,
        }),
        uefi: Some(Uefi { copy: 0, sizes: [files.uefi.len() as u32, 0], mark, ahead: false }),
    };
    let mut records = [0; RECORD_FILE];
    records[..RECORD_BYTES].copy_from_slice(&boot_slots::encode(&record));
    records[2 * SECTOR..2 * SECTOR + files.signature.len()].copy_from_slice(files.signature);
    let lengths = [files.bios_sys.len(), files.bios_stages.len()].map(|n| n as u32);
    let volume = Volume { state, lengths };
    let mut sector = [0; SECTOR];
    for at in (0..CLUSTERS_AT).chain((ROOT..UEFI_CONFIGS[1]).filter(|cluster| !holds(RECORD, *cluster)).map(at)) {
        volume.sector(at, &mut sector);
        put(dev, ESP.first + u64::from(at), &sector)?;
    }
    write_file(dev, RECORD, &records)?;
    write_file(dev, STARTS[0], files.start)?;
    write_file(dev, SLOTS[0], files.kernel)?;
    write_fonts(dev, Slot::A, files.fonts)?;
    write_file(dev, BIOS_SYS, files.bios_sys)?;
    write_limine(dev, &state, 0, files.uefi)?;
    write_file(dev, BIOS_STAGES, files.bios_stages)?;
    write_blocks(dev, BIOS.first, &files.bios_stages[SECTOR..])?;
    dev.flush()?;
    // Read it all again, from the medium as far as a disk lets one.
    for at in (0..CLUSTERS_AT).chain((ROOT..UEFI_CONFIGS[1]).filter(|cluster| !holds(RECORD, *cluster)).map(at)) {
        volume.sector(at, &mut sector);
        same(dev, ESP.first + u64::from(at), &sector)?;
    }
    check_file(dev, RECORD, &records)?;
    check_file(dev, STARTS[0], files.start)?;
    check_file(dev, SLOTS[0], files.kernel)?;
    check_fonts(dev, Slot::A, files.fonts)?;
    check_file(dev, BIOS_SYS, files.bios_sys)?;
    check_limine(dev, &state, 0, files.uefi)?;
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
    let (mut sizes, mut fonts, mut starts) = ([0; 2], [0; 2], [0; 2]);
    let mut kept = false;
    let mut named = 0;
    let uefi = uefi_state(dev)?;
    dev.read(cluster(BOOT), &mut sector)?;
    for entry in sector.chunks_exact(32) {
        // What stands for a file is none.
        let nothing = uefi.is_some() && (NOTHINGS..NOTHINGS + 4).contains(&first_of(entry));
        let size = if nothing { 0 } else { u32_at(entry, 28) };
        if let Some(which) = START_NAMES.iter().position(|name| entry[..11] == **name) {
            starts[which] = size;
        }
        kept |= entry[..11] == *RECORD_NAME && size as usize == RECORD_FILE;
        if let Some(slot) = [Slot::A, Slot::B].into_iter().find(|slot| entry[..11] == *slot_name(*slot)) {
            sizes[slot.index()] = size;
            named += 1;
        }
        if let Some(slot) = [Slot::A, Slot::B].into_iter().find(|slot| entry[..11] == *fonts_name(*slot)) {
            fonts[slot.index()] = size;
            named += 1;
        }
    }
    if uefi.is_some() && named != 4 {
        return Err(Error::Changed);
    }
    dev.read(cluster(LIMINE), &mut sector)?;
    let config = config_in(&sector, CONFIGS)?;
    let text = config_text(dev, CONFIGS[config])?;
    let blank = State { active: Slot::A, previous: false, sizes, fonts, digests: [[0; DIGEST]; 2], config, start: None, uefi };
    if uefi.is_none() {
        for active in [Slot::A, Slot::B] {
            for previous in [false, true] {
                let mut state = State { active, previous, ..blank };
                // The digests are where they would be, if this is the text.
                let shape = Config::new(&state);
                let mut whole = true;
                for slot in [active, active.other()].into_iter().take(1 + usize::from(previous)) {
                    let from = shape.digests[slot.index()];
                    match unhex(&text[from..from + 2 * DIGEST]) {
                        Some(digest) => state.digests[slot.index()] = digest,
                        None => whole = false,
                    }
                    whole &= sizes[slot.index()] != 0 && sizes[slot.index()] as usize <= KERNEL_HELD;
                }
                if whole && Config::new(&state).text == text {
                    return Ok(state);
                }
            }
        }
    }
    if !kept {
        return Err(Error::Changed);
    }
    let (record, copy) = read_record(dev)?;
    let start = Start { place: 0, sizes: starts, digest: [0; DIGEST], listed: [true; 2], record, copy };
    let through_bios = started_by(&State { start: Some(start), ..blank }, &text).ok_or(Error::Changed)?;
    let mut state = State { start: Some(through_bios), ..blank };
    if let Some(uefi) = &mut state.uefi {
        // What UEFI starts is changed first.
        let text = config_text(dev, UEFI_CONFIGS[uefi.copy])?;
        let through_uefi = started_by(&State { start: Some(start), ..blank }, &text).ok_or(Error::Changed)?;
        uefi.ahead = through_uefi != through_bios;
        state.start = Some(through_uefi);
    }
    state.follow();
    Ok(state)
}

/// The WolfStart that `text` starts, if it is a configuration WolfOS writes
/// for the files of `state`.
fn started_by(state: &State, text: &[u8; CONFIG_BYTES]) -> Option<Start> {
    for place in 0..STARTS.len() {
        for listed in [[true, true], [true, false], [false, true]] {
            if state.sealed() && listed != [true; 2] {
                continue;
            }
            let mut start = Start { place, listed, ..state.start? };
            let from = Config::new(&State { start: Some(start), ..*state }).start;
            let Some(digest) = unhex(&text[from..from + 2 * DIGEST]) else { continue };
            start.digest = digest;
            let held = |slot: Slot| {
                let size = state.sizes[slot.index()] as usize;
                !listed[slot.index()] || size <= KERNEL_HELD && (size != 0 || state.sealed())
            };
            if start.sizes[place] != 0 && held(Slot::A) && held(Slot::B) && Config::new(&State { start: Some(start), ..*state }).text == *text {
                return Some(start);
            }
        }
    }
    None
}

/// The first cluster of a directory's entry.
fn first_of(entry: &[u8]) -> u32 {
    u32::from(u16_at(entry, 20)) << 16 | u32::from(u16_at(entry, 26))
}

/// Which of the two copies a directory calls `limine.conf`.
fn config_in(directory: &Sector, copies: [u32; 2]) -> Result<usize, Error> {
    let entry = directory.chunks_exact(32).find(|entry| entry[..11] == *CONFIG_NAME && entry[11] == 0x20).ok_or(Error::Changed)?;
    if u32_at(entry, 28) as usize != CONFIG_BYTES {
        return Err(Error::Changed);
    }
    copies.iter().position(|at| *at == first_of(entry)).ok_or(Error::Changed)
}

fn config_text(dev: &mut impl BlockDevice, first: u32) -> Result<[u8; CONFIG_BYTES], Error> {
    let mut text = [0; CONFIG_BYTES];
    let (low, high) = text.split_at_mut(SECTOR);
    dev.read(cluster(first), low)?;
    dev.read(cluster(first + 1), high)?;
    Ok(text)
}

/// The start through UEFI, if the disk is a sealed one.
fn uefi_state(dev: &mut impl BlockDevice) -> Result<Option<Uefi>, Error> {
    let mut sector = [0; SECTOR];
    dev.read(cluster(EFI_BOOT), &mut sector)?;
    let mut sizes = [0; 2];
    let mut used = None;
    for entry in sector.chunks_exact(32) {
        let name = UEFI_NAMES.iter().position(|name| entry[..11] == **name);
        let (Some(name), Some(copy)) = (name, UEFIS.iter().position(|place| place.cluster == first_of(entry))) else { continue };
        sizes[copy] = u32_at(entry, 28);
        if name == 0 {
            used = Some(copy);
        }
    }
    let Ok(copy) = config_in(&sector, UEFI_CONFIGS) else {
        // Without a configuration beside it, it is one from before.
        let named = sector.chunks_exact(32).any(|entry| entry[..11] == *CONFIG_NAME);
        return if named { Err(Error::Changed) } else { Ok(None) };
    };
    if used != Some(copy) || sizes.iter().any(|size| *size > UEFIS[0].most * SECTOR as u32) {
        return Err(Error::Changed);
    }
    let mark = find_mark(dev, UEFIS[copy], sizes[copy])?.ok_or(Error::Changed)?;
    Ok(Some(Uefi { copy, sizes, mark, ahead: false }))
}

/// Where the digest lies in the Limine at `place`.
fn find_mark(dev: &mut impl BlockDevice, place: Place, size: u32) -> Result<Option<u32>, Error> {
    let mut two = [0; 2 * SECTOR];
    for at in 0..size.div_ceil(SECTOR as u32) {
        two.copy_within(SECTOR.., 0);
        dev.read(cluster(place.cluster + at), &mut two[SECTOR..])?;
        if let Some(found) = two.windows(DIGEST_MARK.len()).position(|at| at == DIGEST_MARK) {
            let mark = (at * SECTOR as u32 + (found + DIGEST_MARK.len()) as u32).checked_sub(SECTOR as u32);
            return Ok(mark.filter(|mark| mark + 2 * DIGEST as u32 <= size));
        }
    }
    Ok(None)
}

/// Sector `at` of the Limine of copy `copy`: that of `state`'s configuration.
fn limine_sector(state: &State, at: u32, sector: &mut Sector) {
    let Some(uefi) = state.uefi else { return };
    let letters = hex(&digest(&Config::new(state).text));
    let from = at as usize * SECTOR;
    for (at, letter) in (uefi.mark as usize..).zip(letters) {
        if let Some(byte) = at.checked_sub(from).and_then(|at| sector.get_mut(at)) {
            *byte = letter;
        }
    }
}

fn write_limine(dev: &mut impl BlockDevice, state: &State, copy: usize, bytes: &[u8]) -> Result<(), Error> {
    for (at, mut sector) in (0..).zip(blocks_of(bytes)) {
        limine_sector(state, at, &mut sector);
        put(dev, cluster(UEFIS[copy].cluster + at), &sector)?;
    }
    Ok(())
}

fn check_limine(dev: &mut impl BlockDevice, state: &State, copy: usize, bytes: &[u8]) -> Result<(), Error> {
    for (at, mut sector) in (0..).zip(blocks_of(bytes)) {
        limine_sector(state, at, &mut sector);
        same(dev, cluster(UEFIS[copy].cluster + at), &sector)?;
    }
    Ok(())
}

/// The start through UEFI follows `state`'s configuration from now on: both
/// files are written to the copies not in use, then one directory sector
/// names them.
fn switch_uefi(dev: &mut impl BlockDevice, state: &mut State) -> Result<(), Error> {
    let Some(now) = state.uefi else { return Ok(()) };
    let (from, to) = (now.copy, 1 - now.copy);
    let size = now.sizes[from];
    let mut next = State { uefi: Some(Uefi { sizes: [size; 2], ..now }), ..*state };
    let mut sector = [0; SECTOR];
    put_chain(dev, UEFIS[to], |cluster| chained(cluster, UEFIS[to], size))?;
    for at in 0..size.div_ceil(SECTOR as u32) {
        dev.read(cluster(UEFIS[from].cluster + at), &mut sector)?;
        limine_sector(&next, at, &mut sector);
        put(dev, cluster(UEFIS[to].cluster + at), &sector)?;
    }
    next.uefi = Some(Uefi { copy: to, sizes: [size; 2], ..now });
    let text = Config::new(&next).text;
    write_blocks(dev, cluster(UEFI_CONFIGS[to]), &text)?;
    dev.flush()?;
    check_blocks(dev, cluster(UEFI_CONFIGS[to]), &text)?;
    for at in 0..size.div_ceil(SECTOR as u32) {
        dev.read(cluster(UEFIS[from].cluster + at), &mut sector)?;
        limine_sector(&next, at, &mut sector);
        same(dev, cluster(UEFIS[to].cluster + at), &sector)?;
    }
    Volume { state: next, lengths: [0; 2] }.sector(at(EFI_BOOT), &mut sector);
    put(dev, cluster(EFI_BOOT), &sector)?;
    dev.flush()?;
    same(dev, cluster(EFI_BOOT), &sector)?;
    *state = next;
    Ok(())
}

/// Put the kernel of `new`, its fonts and its signature in the slot that does
/// not start, check them there, and only then make it the one that starts,
/// on trial; the one in use until now stays as the previous version. A disk
/// without WolfStart gets it. Whatever fails, the disk goes on starting what
/// it did.
pub fn update(dev: &mut impl BlockDevice, new: &Files<'_>) -> Result<State, Error> {
    open(dev)?;
    let mut state = state(dev)?;
    if new.kernel.is_empty() || new.kernel.len() > KERNEL_BYTES || !new.kernel.starts_with(b"\x7fELF")
        || new.fonts.len() > FONT_BYTES
        || !signature_fits(new.signature)
    {
        return Err(Error::Files);
    }
    let image = manifest(new);
    let target = state.active.other();
    // From here on the target is not offered: not to WolfStart, not in the
    // menu, then not even as a file, before its first byte changes.
    let old = match state.start {
        Some(start) => {
            if start.record.slot(state.active).manifest == image {
                return Err(Error::Same);
            }
            let cleared = boot_slots::clear_inactive(&start.record)?;
            // Asked before anything is written.
            boot_slots::stage(&cleared, image)?;
            save_record(dev, &mut state, &cleared)?;
            None
        }
        None => {
            if state.digests[state.active.index()] == digest(new.kernel) {
                return Err(Error::Same);
            }
            if new.start.is_empty() || new.start.len() > STARTS[0].most as usize * SECTOR || !new.start.starts_with(b"\x7fELF") {
                return Err(Error::Files);
            }
            if !intact(dev, &state, state.active)? {
                return Err(Error::Damaged);
            }
            Some(Manifest { version: 0, digest: sha256_of(dev, &state, state.active)? })
        }
    };
    if !state.sealed() && state.start.map_or(state.previous, |start| start.listed[target.index()]) {
        if let Some(start) = &mut state.start {
            start.listed[target.index()] = false;
        }
        state.previous = false;
        state.digests[target.index()] = [0; DIGEST];
        switch(dev, &mut state)?;
    }
    state.sizes[target.index()] = 0;
    state.fonts[target.index()] = 0;
    write_directory(dev, &state)?;
    put_file(dev, SLOTS[target.index()], new.kernel)?;
    put_fonts(dev, target, new.fonts)?;
    state.sizes[target.index()] = new.kernel.len() as u32;
    state.fonts[target.index()] = new.fonts.len() as u32;
    let mut signature = [0; SECTOR];
    signature[..new.signature.len()].copy_from_slice(new.signature);
    if let Some(old) = old {
        // WolfStart and its record are files nobody names yet.
        let record = boot_slots::stage(&Record::installed(state.active, old), image)?;
        let mut records = [0; RECORD_FILE];
        records[..RECORD_BYTES].copy_from_slice(&boot_slots::encode(&record));
        let at = (2 + target.index()) * SECTOR;
        records[at..at + SECTOR].copy_from_slice(&signature);
        put_file(dev, STARTS[0], new.start)?;
        state.start = Some(Start {
            place: 0,
            sizes: [new.start.len() as u32, 0],
            digest: digest(new.start),
            listed: [true; 2],
            record,
            copy: 0,
        });
        // The record's chain shares its sector with the directories' own.
        let mut sector = [0; SECTOR];
        let volume = Volume { state, lengths: [0; 2] };
        for fat in 0..FATS {
            volume.sector(RESERVED + fat * FAT_SECTORS, &mut sector);
            put(dev, ESP.first + u64::from(RESERVED + fat * FAT_SECTORS), &sector)?;
        }
        write_file(dev, RECORD, &records)?;
        dev.flush()?;
        check_file(dev, RECORD, &records)?;
        write_directory(dev, &state)?;
        switch(dev, &mut state)?;
    } else {
        write_directory(dev, &state)?;
        let at = record_at(2 + target.index());
        put(dev, at, &signature)?;
        dev.flush()?;
        same(dev, at, &signature)?;
        if !state.sealed() {
            if let Some(start) = &mut state.start {
                start.listed[target.index()] = true;
            }
            switch(dev, &mut state)?;
        }
        if let Some(start) = state.start {
            save_record(dev, &mut state, &boot_slots::stage(&start.record, image)?)?;
        }
    }
    state.follow();
    Ok(state)
}

/// Start the previous kernel from now on, if it still is what it was.
pub fn rollback(dev: &mut impl BlockDevice) -> Result<State, Error> {
    open(dev)?;
    let mut state = state(dev)?;
    if !state.previous {
        return Err(Error::NoPrevious);
    }
    let back = state.start.map(|start| boot_slots::switch_back(&start.record)).transpose()?;
    if !intact(dev, &state, state.active.other())? {
        return Err(Error::Damaged);
    }
    if let Some(back) = back {
        save_record(dev, &mut state, &back)?;
    } else {
        state.active = state.active.other();
        switch(dev, &mut state)?;
    }
    Ok(state)
}

/// The kernel started from `slot` has proven itself: it is on trial no more.
/// `false` if it was not.
pub fn confirm(dev: &mut impl BlockDevice, slot: Slot) -> Result<bool, Error> {
    open(dev)?;
    let mut state = state(dev)?;
    let Some(start) = state.start else { return Ok(false) };
    match boot_slots::confirm(&start.record, slot) {
        Ok(record) => save_record(dev, &mut state, &record).map(|()| true),
        Err(PolicyError::NotPendingActive) => Ok(false),
        Err(why) => Err(why.into()),
    }
}

/// Start through `new` from now on, a WolfStart with other keys or fixes. The
/// caller has seen that it takes the kernels on the disk.
pub fn renew(dev: &mut impl BlockDevice, new: &[u8]) -> Result<State, Error> {
    open(dev)?;
    let mut state = state(dev)?;
    let Some(mut start) = state.start else { return Err(Error::NotInstalled) };
    if new.is_empty() || new.len() > STARTS[0].most as usize * SECTOR || !new.starts_with(b"\x7fELF") {
        return Err(Error::Files);
    }
    let digest = digest(new);
    let ahead = state.uefi.is_some_and(|uefi| uefi.ahead);
    if ahead {
        // First what was cut short, so that nothing starts from `place`.
        switch(dev, &mut state)?;
    }
    if start.digest == digest {
        return if ahead { Ok(state) } else { Err(Error::Same) };
    }
    let place = 1 - start.place;
    start.sizes[place] = 0;
    state.start = Some(start);
    write_directory(dev, &state)?;
    put_file(dev, STARTS[place], new)?;
    start.sizes[place] = new.len() as u32;
    state.start = Some(start);
    write_directory(dev, &state)?;
    state.start = Some(Start { place, digest, ..start });
    switch_uefi(dev, &mut state)?;
    switch(dev, &mut state)?;
    Ok(state)
}

/// Whether the kernel in `slot` matches the digest it was put there with.
pub fn intact(dev: &mut impl BlockDevice, state: &State, slot: Slot) -> Result<bool, Error> {
    Intact::new(state, slot).step(dev, state, u32::MAX).map(|whole| whole == Some(true))
}

/// `intact`, a few sectors at a time (ADR-0483).
pub struct Intact {
    slot: Slot,
    /// The kernel's sectors read so far.
    at: u32,
    hash: Hash,
}

enum Hash {
    Sha256(Sha256),
    Blake2b(Blake2b),
}

impl Intact {
    pub fn new(state: &State, slot: Slot) -> Self {
        let hash = if state.start.is_some() { Hash::Sha256(Sha256::new()) } else { Hash::Blake2b(Blake2b::new()) };
        Self { slot, at: 0, hash }
    }

    /// The next sectors it reads, at most `most`: the first and how many. None
    /// are left if that is 0.
    pub fn next(&self, state: &State, most: u32) -> (u64, u32) {
        let all = state.sizes[self.slot.index()].div_ceil(SECTOR as u32);
        (cluster(SLOTS[self.slot.index()].cluster) + u64::from(self.at), (all - self.at).min(most))
    }

    fn read(&mut self, dev: &mut impl BlockDevice, state: &State, most: u32) -> Result<(), Error> {
        let (first, count) = self.next(state, most);
        let mut sector = [0; SECTOR];
        for lba in first..first + u64::from(count) {
            dev.read(lba, &mut sector)?;
            let left = state.sizes[self.slot.index()] as usize - self.at as usize * SECTOR;
            let bytes = &sector[..left.min(SECTOR)];
            match &mut self.hash {
                Hash::Sha256(hash) => hash.update(bytes),
                Hash::Blake2b(hash) => hash.update(bytes),
            }
            self.at += 1;
        }
        Ok(())
    }

    /// Read those. The answer once none are left.
    pub fn step(&mut self, dev: &mut impl BlockDevice, state: &State, most: u32) -> Result<Option<bool>, Error> {
        self.read(dev, state, most)?;
        if self.next(state, 1).1 != 0 {
            return Ok(None);
        }
        let new = Self::new(state, self.slot).hash;
        Ok(Some(match (core::mem::replace(&mut self.hash, new), &state.start) {
            (Hash::Sha256(hash), Some(start)) => hash.finish() == start.record.slot(self.slot).manifest.digest,
            (Hash::Blake2b(hash), None) => hash.finish() == state.digests[self.slot.index()],
            // The state is another one than it began with.
            _ => false,
        }))
    }
}

/// The signature kept for `slot`, and the size and digest its kernel was put
/// there with.
pub fn signature(dev: &mut impl BlockDevice, state: &State, slot: Slot) -> Result<Option<([u8; SIGNATURE], u64, Manifest)>, Error> {
    let Some(start) = &state.start else { return Ok(None) };
    let mut sector = [0; SECTOR];
    dev.read(record_at(2 + slot.index()), &mut sector)?;
    let mut signature = [0; SIGNATURE];
    signature.copy_from_slice(&sector[..SIGNATURE]);
    Ok(Some((signature, state.sizes[slot.index()].into(), start.record.slot(slot).manifest)))
}

/// The sector of the disk's WolfStart that lists its keys.
pub fn start_keys(dev: &mut impl BlockDevice, state: &State) -> Result<Option<[u8; SECTOR]>, Error> {
    let Some(start) = &state.start else { return Ok(None) };
    let mut sector = [0; SECTOR];
    for at in 0..start.sizes[start.place].div_ceil(SECTOR as u32) {
        dev.read(cluster(STARTS[start.place].cluster + at), &mut sector)?;
        if sector.starts_with(KEYS_MAGIC) {
            return Ok(Some(sector));
        }
    }
    Ok(None)
}

/// Whether the disk's WolfStart starts only what somebody signed.
pub fn asks_who_signed(dev: &mut impl BlockDevice, state: &State) -> Result<bool, Error> {
    Ok(start_keys(dev, state)?.is_some_and(|sector| sector[KEYS_MAGIC.len()..KEYS_MAGIC.len() + 4] != [0; 4]))
}

/// The same sector of a WolfStart in memory.
pub fn keys_in(start: &[u8]) -> Option<&[u8]> {
    start.chunks_exact(SECTOR).find(|sector| sector.starts_with(KEYS_MAGIC))
}

/// The newest record in the record file, and the copy it is.
pub fn record_in(file: &[u8]) -> Option<(Record, usize)> {
    let copy = |at: usize| file.get(at * SECTOR..at * SECTOR + RECORD_BYTES)?.try_into().ok();
    boot_slots::load([copy(0)?, copy(1)?])
}

/// A slot's signature in the record file.
pub fn signature_in(file: &[u8], slot: Slot) -> Option<&[u8; SIGNATURE]> {
    let at = (2 + slot.index()) * SECTOR;
    file.get(at..at + SIGNATURE)?.try_into().ok()
}

/// Write `next` after the record in `file`, which Limine read, if `dev` is
/// the disk it read it from.
pub fn follow_record(dev: &mut impl BlockDevice, file: &[u8], next: &Record) -> Result<(), Error> {
    open(dev)?;
    let (_, copy) = record_in(file).ok_or(Error::Changed)?;
    if file.len() != RECORD_FILE {
        return Err(Error::Changed);
    }
    check_file(dev, RECORD, file)?;
    write_record(dev, copy, next).map(|_| ())
}

fn record_at(sector: usize) -> u64 {
    cluster(RECORD.cluster + sector as u32)
}

fn read_record(dev: &mut impl BlockDevice) -> Result<(Record, usize), Error> {
    let mut file = [0; RECORD_FILE];
    for (at, sector) in file.chunks_exact_mut(SECTOR).enumerate() {
        dev.read(record_at(at), sector)?;
    }
    record_in(&file).ok_or(Error::Changed)
}

/// Write `record` over the older copy: the newer one stays whole.
fn write_record(dev: &mut impl BlockDevice, newest: usize, record: &Record) -> Result<usize, Error> {
    let copy = boot_slots::write_target(newest);
    let mut sector = [0; SECTOR];
    sector[..RECORD_BYTES].copy_from_slice(&boot_slots::encode(record));
    put(dev, record_at(copy), &sector)?;
    dev.flush()?;
    same(dev, record_at(copy), &sector)?;
    Ok(copy)
}

fn save_record(dev: &mut impl BlockDevice, state: &mut State, record: &Record) -> Result<(), Error> {
    let Some(start) = &mut state.start else { return Err(Error::NotInstalled) };
    start.copy = write_record(dev, start.copy, record)?;
    start.record = *record;
    state.follow();
    Ok(())
}

/// A file's chain and its bytes, checked. No directory names it meanwhile.
fn put_file(dev: &mut impl BlockDevice, place: Place, bytes: &[u8]) -> Result<(), Error> {
    put_chain(dev, place, |cluster| chained(cluster, place, bytes.len() as u32))?;
    write_file(dev, place, bytes)?;
    dev.flush()?;
    check_file(dev, place, bytes)
}

/// The same for the fonts beside the kernel in `slot`, put there after it.
fn put_fonts(dev: &mut impl BlockDevice, slot: Slot, bytes: &[u8]) -> Result<(), Error> {
    let next = |cluster| fonts_chained(cluster, slot, bytes.len() as u32);
    put_chain(dev, FONTS[slot.index()], next)?;
    if !fonts_split(bytes).1.is_empty() {
        put_chain(dev, FONTS_ON[slot.index()], next)?;
    }
    write_fonts(dev, slot, bytes)?;
    dev.flush()?;
    check_fonts(dev, slot, bytes)
}

/// Every entry of a place, in both FATs.
fn put_chain(dev: &mut impl BlockDevice, place: Place, entry: impl Fn(u32) -> u32) -> Result<(), Error> {
    let mut sector = [0; SECTOR];
    for fat in 0..FATS {
        for index in 0..place.most / PER_FAT_SECTOR {
            let from = place.cluster + index * PER_FAT_SECTOR;
            fat_sector(from, &mut sector, &entry);
            put(dev, ESP.first + u64::from(RESERVED + fat * FAT_SECTORS + from / PER_FAT_SECTOR), &sector)?;
        }
    }
    Ok(())
}

/// What of the fonts lies in their own place, and what goes on.
fn fonts_split(bytes: &[u8]) -> (&[u8], &[u8]) {
    bytes.split_at(bytes.len().min(FONTS[0].most as usize * SECTOR))
}

fn write_fonts(dev: &mut impl BlockDevice, slot: Slot, bytes: &[u8]) -> Result<(), Error> {
    let (own, on) = fonts_split(bytes);
    write_file(dev, FONTS[slot.index()], own)?;
    write_file(dev, FONTS_ON[slot.index()], on)
}

fn check_fonts(dev: &mut impl BlockDevice, slot: Slot, bytes: &[u8]) -> Result<(), Error> {
    let (own, on) = fonts_split(bytes);
    check_file(dev, FONTS[slot.index()], own)?;
    check_file(dev, FONTS_ON[slot.index()], on)
}

/// The digest of the kernel in `slot`.
fn sha256_of(dev: &mut impl BlockDevice, state: &State, slot: Slot) -> Result<[u8; 32], Error> {
    let mut check = Intact { slot, at: 0, hash: Hash::Sha256(Sha256::new()) };
    check.read(dev, state, u32::MAX)?;
    let Hash::Sha256(hash) = check.hash else { unreachable!("made above") };
    Ok(hash.finish())
}

fn signature_fits(signature: &[u8]) -> bool {
    signature.is_empty() || signature.len() == SIGNATURE && signature.starts_with(b"WSIM")
}

/// What the record says of a new kernel. One nobody signed has the lowest
/// security version. WolfStart compares the signature's own with this.
pub fn manifest(files: &Files<'_>) -> Manifest {
    let version = if files.signature.is_empty() { 0 } else { u64_at(files.signature, 5) };
    Manifest { version, digest: sha256(files.kernel) }
}

/// Write `state`'s configuration to the copy not in use, check it, then
/// change the one directory sector that names the copy.
fn switch(dev: &mut impl BlockDevice, state: &mut State) -> Result<(), Error> {
    let mut lengths = [0; 2];
    let mut sector = [0; SECTOR];
    dev.read(cluster(LIMINE), &mut sector)?;
    for entry in sector.chunks_exact(32) {
        if entry[..11] == *BIOS_SYS_NAME {
            lengths[0] = u32_at(entry, 28);
        } else if entry[..11] == *BIOS_STAGES_NAME {
            lengths[1] = u32_at(entry, 28);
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
    if let Some(uefi) = &mut state.uefi {
        uefi.ahead = false;
    }
    Ok(())
}

/// The directory that names the kernels.
fn write_directory(dev: &mut impl BlockDevice, state: &State) -> Result<(), Error> {
    let mut sector = [0; SECTOR];
    Volume { state: *state, lengths: [0; 2] }.sector(at(BOOT), &mut sector);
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

fn hex(digest: &[u8; DIGEST]) -> [u8; 2 * DIGEST] {
    let digit = |value: u8| b"0123456789abcdef"[usize::from(value)];
    let mut out = [0; 2 * DIGEST];
    for (pair, byte) in out.chunks_exact_mut(2).zip(digest) {
        (pair[0], pair[1]) = (digit(byte >> 4), digit(byte & 15));
    }
    out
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
    /// Where WolfStart's digest starts.
    start: usize,
}

impl Config {
    fn new(state: &State) -> Self {
        let mut config = Self { text: [b'\n'; CONFIG_BYTES], length: 0, digests: [0; 2], start: 0 };
        if let Some(start) = &state.start {
            config.put(b"# Written by WolfOS; WolfStart picks the kernel.\ntimeout: 3\n");
            if state.sealed() {
                config.put(b"editor_enabled: no\n");
            }
            config.start(b"WolfOS", b"start", state, start);
            if start.listed == [true; 2] {
                config.start(b"WolfOS (previous version)", b"previous", state, start);
            }
            return config;
        }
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
        self.hex(&state.digests[slot.index()]);
        self.fonts(state, slot);
    }

    fn start(&mut self, title: &[u8], word: &[u8], state: &State, start: &Start) {
        self.put(b"\n/");
        self.put(title);
        self.put(b"\n    protocol: limine\n    cmdline: ");
        self.put(word);
        self.put(b"\n    kernel_path: boot():/boot/");
        self.put(&START_NAMES[start.place][..7]);
        self.put(b"#");
        self.start = self.length;
        self.hex(&start.digest);
        self.put(b"    module_path: boot():/boot/SLOTS.BIN\n");
        for slot in [Slot::A, Slot::B] {
            if start.listed[slot.index()] {
                // Without a digest: Limine would stop at a damaged one, and
                // WolfStart starts the other.
                self.put(b"    module_path: boot():/boot/");
                self.put(&slot_name(slot)[..8]);
                self.put(b"\n");
                self.fonts(state, slot);
            }
        }
    }

    fn hex(&mut self, digest: &[u8; DIGEST]) {
        self.put(&hex(digest));
        self.put(b"\n");
    }

    /// Without a digest: fonts that got damaged keep nothing from starting,
    /// and whatever reads them trusts none of it.
    fn fonts(&mut self, state: &State, slot: Slot) {
        if state.fonts[slot.index()] != 0 || state.sealed() {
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

/// Limine for UEFI, the one in use and the other.
const UEFI_NAMES: [&[u8; 11]; 2] = [b"BOOTX64 EFI", b"BOOTX64 OLD"];
const START_NAMES: [&[u8; 11]; 2] = [b"START-A    ", b"START-B    "];
const RECORD_NAME: &[u8; 11] = b"SLOTS   BIN";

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

/// The FAT entry of `cluster` in the fonts of `slot`, in either part.
fn fonts_chained(cluster: u32, slot: Slot, bytes: u32) -> u32 {
    let (own, on) = (FONTS[slot.index()], FONTS_ON[slot.index()]);
    let place = |nth: u32| if nth < own.most { own.cluster + nth } else { on.cluster + nth - own.most };
    let nth = if holds(own, cluster) { cluster - own.cluster } else { own.most + cluster - on.cluster };
    let count = bytes.div_ceil(SECTOR as u32);
    match nth + 1 {
        next if next < count => place(next),
        next if next == count => END,
        _ => 0,
    }
}

fn holds(place: Place, cluster: u32) -> bool {
    (place.cluster..place.cluster + place.most).contains(&cluster)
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
    /// `limine-bios.sys` and the BIOS stages.
    lengths: [u32; 2],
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
        const NOTHINGS_END: u32 = NOTHINGS + 4;
        const UEFI_CONFIGS_END: u32 = UEFI_CONFIGS[1] + 2;
        let start = self.state.start.map_or([0; 2], |start| start.sizes);
        let uefi = self.state.uefi.map_or([0; 2], |uefi| uefi.sizes);
        let files = [
            (RECORD, if self.state.start.is_some() { RECORD_FILE as u32 } else { 0 }),
            (STARTS[0], start[0]),
            (STARTS[1], start[1]),
            (BIOS_SYS, self.lengths[0]),
            (UEFIS[0], uefi[0]),
            (UEFIS[1], uefi[1]),
            (BIOS_STAGES, self.lengths[1]),
            (SLOTS[0], self.state.sizes[0]),
            (SLOTS[1], self.state.sizes[1]),
        ];
        let fonts = |slot: Slot| {
            let bytes = self.state.fonts[slot.index()];
            let on = bytes > FONTS[0].most * SECTOR as u32;
            (holds(FONTS[slot.index()], cluster) || on && holds(FONTS_ON[slot.index()], cluster))
                .then(|| fonts_chained(cluster, slot, bytes))
        };
        match cluster {
            0 => 0x0fff_fff8,
            1 | ROOT..=EFI_BOOT => END,
            NOTHINGS..UEFI_CONFIGS_END if !self.state.sealed() => 0,
            NOTHINGS..NOTHINGS_END => END,
            _ if UEFI_CONFIGS.contains(&cluster) => cluster + 1,
            _ if UEFI_CONFIGS.contains(&(cluster - 1)) => END,
            _ if CONFIGS.contains(&cluster) => cluster + 1,
            _ if CONFIGS.contains(&(cluster - 1)) => END,
            _ => fonts(Slot::A).or_else(|| fonts(Slot::B)).unwrap_or_else(|| {
                files
                    .iter()
                    .find(|(place, _)| holds(*place, cluster))
                    .map_or(0, |(place, bytes)| chained(cluster, *place, *bytes))
            }),
        }
    }

    fn directory(&self, cluster: u32, out: &mut Sector) {
        const UEFI_CONFIGS_START: u32 = UEFI_CONFIGS[0];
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
                    } else if self.state.sealed() {
                        list.add(slot_name(slot), FILE, NOTHINGS + slot.index() as u32, SECTOR as u32);
                    }
                    let size = self.state.fonts[slot.index()];
                    if size != 0 {
                        list.add(fonts_name(slot), FILE, FONTS[slot.index()].cluster, size);
                    } else if self.state.sealed() {
                        list.add(fonts_name(slot), FILE, NOTHINGS + 2 + slot.index() as u32, SECTOR as u32);
                    }
                }
                if let Some(start) = &self.state.start {
                    list.add(RECORD_NAME, FILE, RECORD.cluster, RECORD_FILE as u32);
                    for (which, name) in START_NAMES.iter().enumerate().filter(|(which, _)| start.sizes[*which] != 0) {
                        list.add(name, FILE, STARTS[which].cluster, start.sizes[which]);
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
                list.add(BIOS_STAGES_NAME, FILE, BIOS_STAGES.cluster, self.lengths[1]);
            }
            EFI => {
                links(0);
                list.add(b"BOOT       ", FOLDER, EFI_BOOT, 0);
            }
            EFI_BOOT => {
                links(EFI);
                let Some(uefi) = self.state.uefi else { return };
                list.long("limine.conf", CONFIG_NAME);
                list.add(CONFIG_NAME, FILE, UEFI_CONFIGS[uefi.copy], CONFIG_BYTES as u32);
                for (name, copy) in UEFI_NAMES.iter().zip([uefi.copy, 1 - uefi.copy]).filter(|(_, copy)| uefi.sizes[*copy] != 0) {
                    list.add(name, FILE, UEFIS[copy].cluster, uefi.sizes[copy]);
                }
            }
            NOTHINGS..UEFI_CONFIGS_START if self.state.sealed() => out[..NOTHING.len()].copy_from_slice(NOTHING),
            _ => {
                let copies = [Some(CONFIGS[self.state.config]), self.state.uefi.map(|uefi| UEFI_CONFIGS[uefi.copy])];
                if let Some(half) = copies.into_iter().flatten().find_map(|copy| cluster.checked_sub(copy).filter(|half| *half < 2)) {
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
        start: Vec<u8>,
        signature: Vec<u8>,
    }

    const MARK_AT: usize = 9 * SECTOR + 10;

    impl Medium {
        fn new() -> Self {
            let mut bios_stages = file(b"\xeb\x3c", 22_000, 3);
            bios_stages[510..512].copy_from_slice(&[0x55, 0xaa]);
            // The digest lies across the end of a sector.
            let mut uefi = file(b"MZ", 20_000, 4);
            uefi[MARK_AT - DIGEST_MARK.len()..][..DIGEST_MARK.len()].copy_from_slice(DIGEST_MARK);
            Self { kernel: kernel(1), bios_sys: file(b"", 250_001, 2), bios_stages, uefi, fonts: fonts(&kernel(1)), start: start(1), signature: Vec::new() }
        }
        fn files(&self) -> Files<'_> {
            Files { kernel: &self.kernel, bios_sys: &self.bios_sys, bios_stages: &self.bios_stages, uefi: &self.uefi, fonts: &self.fonts, start: &self.start, signature: &self.signature }
        }
    }

    fn kernel(version: usize) -> Vec<u8> {
        file(b"\x7fELF", 1700 + 512 * version, 11 * version)
    }

    /// The fonts that come with a kernel of these tests.
    fn fonts(kernel: &[u8]) -> Vec<u8> {
        file(b"ttcf", 900 + kernel.len(), kernel.len())
    }

    /// A WolfStart with its keys in a sector of their own.
    fn start(version: usize) -> Vec<u8> {
        let mut bytes = file(b"\x7fELF", 3000, 77 * version);
        bytes[1024..1040].copy_from_slice(KEYS_MAGIC);
        bytes
    }

    fn update_to(disk: &mut Disk, version: usize) -> Result<State, Error> {
        let kernel = kernel(version);
        let medium = Medium { fonts: fonts(&kernel), kernel, ..Medium::new() };
        update(disk, &medium.files())
    }

    fn update_with(disk: &mut Disk, kernel: &[u8], fonts: &[u8]) -> Result<State, Error> {
        update(disk, &Files { kernel, fonts, ..Medium::new().files() })
    }

    /// A disk as installations made it before there was WolfStart.
    fn installed_before(medium: &Medium) -> Disk {
        let mut disk = installed(medium);
        let mut state = state(&mut disk).unwrap();
        (state.start, state.uefi) = (None, None);
        state.digests[0] = digest(&medium.kernel);
        write_directory(&mut disk, &state).unwrap();
        switch(&mut disk, &mut state).unwrap();
        put_file(&mut disk, STARTS[0], b"").unwrap();
        // Limine for UEFI as it came, and no configuration beside it.
        write_file(&mut disk, UEFIS[0], &medium.uefi).unwrap();
        let mut sector = [0; SECTOR];
        for fat in 0..FATS {
            Volume { state, lengths: [0; 2] }.sector(RESERVED + fat * FAT_SECTORS, &mut sector);
            put(&mut disk, ESP.first + u64::from(RESERVED + fat * FAT_SECTORS), &sector).unwrap();
        }
        let mut list = Directory { out: &mut sector, used: 0 };
        list.out.fill(0);
        list.add(b".          ", 0x10, EFI_BOOT, 0);
        list.add(b"..         ", 0x10, EFI, 0);
        list.add(UEFI_NAMES[0], 0x20, UEFIS[0].cluster, medium.uefi.len() as u32);
        put(&mut disk, cluster(EFI_BOOT), &sector).unwrap();
        disk.flush().unwrap();
        disk
    }

    fn standing(disk: &mut Disk) -> [SlotState; 2] {
        let state = state(disk).unwrap();
        [Slot::A, Slot::B].map(|slot| state.standing(slot).unwrap())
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

    /// The kernels that start, in the order they are offered: slot, bytes,
    /// and whether they match their digest. The same through a BIOS and UEFI.
    fn offered(disk: &mut Disk) -> Vec<(String, Vec<u8>, bool)> {
        let mut sector = [0; SECTOR];
        disk.read(0, &mut sector).unwrap();
        assert_eq!(sector[510..], [0x55, 0xaa]);
        let mut reader = Reader::open(disk);
        let offered = offered_by(&mut reader, "boot/limine/limine.conf");
        if let Some(config) = reader.file("EFI/BOOT/limine.conf") {
            assert_eq!(enrolled(&mut reader), digest(&config).map(|byte| format!("{byte:02x}")).concat());
            assert!(offered_by(&mut reader, "EFI/BOOT/limine.conf") == offered);
        }
        offered
    }

    /// The digest that the Limine for UEFI has.
    fn enrolled(reader: &mut Reader) -> String {
        String::from_utf8(reader.file("EFI/BOOT/BOOTX64.EFI").unwrap()[MARK_AT..MARK_AT + 128].to_vec()).unwrap()
    }

    fn offered_by(reader: &mut Reader, config: &str) -> Vec<(String, Vec<u8>, bool)> {
        let config = String::from_utf8(reader.file(config).unwrap()).unwrap();
        let field = |name: &str| config.lines().filter_map(|line| line.trim().strip_prefix(name)).map(String::from).collect::<Vec<_>>();
        if config.contains("cmdline: start\n") {
            return offered_by_start(reader, &field("kernel_path: boot():/"), &field("module_path: boot():/"));
        }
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

    /// The same through WolfStart, which Limine starts with every file its
    /// entries name: a missing one stops it.
    fn offered_by_start(reader: &mut Reader, starts: &[String], modules: &[String]) -> Vec<(String, Vec<u8>, bool)> {
        for path in starts {
            let (path, want) = path.split_once('#').unwrap();
            let hex: String = digest(&reader.file(path).unwrap()).iter().map(|byte| format!("{byte:02x}")).collect();
            assert_eq!(hex, want);
        }
        let mut loaded: BTreeMap<&str, Vec<u8>> = BTreeMap::new();
        for path in modules {
            loaded.insert(path, reader.file(path).unwrap_or_else(|| panic!("{path} is missing")));
        }
        assert_eq!(modules.len(), starts.len() * loaded.len(), "each entry brings the same");
        let (record, _) = record_in(&loaded["boot/SLOTS.BIN"]).unwrap();
        [record.active, record.active.other()].into_iter().filter_map(|slot| {
            let held = record.slot(slot);
            if !matches!(held.state, SlotState::Good | SlotState::Pending { tries: 1.. }) {
                return None;
            }
            let name = slot.name().to_uppercase();
            let bytes = loaded[format!("boot/WOLFOS-{name}").as_str()].clone();
            let whole = sha256(&bytes) == held.manifest.digest;
            let brought = loaded.get(format!("boot/WOLFFN-{name}.TTC").as_str()).filter(|found| !found.starts_with(NOTHING));
            if let (true, Some(found)) = (whole, brought) {
                assert!(*found == fonts(&bytes), "the fonts that came with it");
            }
            Some((slot.name().into(), bytes, whole))
        }).collect()
    }

    #[test]
    fn an_installation_is_a_disk_other_systems_read() {
        let medium = Medium::new();
        let mut disk = installed(&medium);
        assert!(disk.cache.is_empty(), "all of it is on the medium");
        assert_eq!(offered(&mut disk), [("a".into(), medium.kernel.clone(), true)]);
        let mut reader = Reader::open(&mut disk);
        let mut limine = reader.file("EFI/BOOT/BOOTX64.EFI").unwrap();
        limine[MARK_AT..MARK_AT + 128].copy_from_slice(&medium.uefi[MARK_AT..MARK_AT + 128]);
        assert!(limine == medium.uefi);
        for name in ["boot/WOLFOS-B", "boot/WOLFFN-B.TTC"] {
            let nothing = reader.file(name).unwrap();
            assert!(nothing.starts_with(NOTHING) && nothing.len() == SECTOR, "{name}");
        }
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
            Files { uefi: b"MZ, but no place for a digest", ..files },
            Files { start: b"", ..files },
            Files { start: b"not ELF", ..files },
            Files { signature: b"WSIM", ..files },
            Files { signature: &[0; SIGNATURE], ..files },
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
        assert_eq!(update(&mut disk, &medium.files()), Err(Error::Same));
        assert_eq!(update_with(&mut disk, b"not ELF", b""), Err(Error::Files));
        let after = update_to(&mut disk, 2).unwrap();
        assert_eq!((after.active, after.previous), (Slot::B, true));
        assert_eq!(state(&mut disk), Ok(after));
        let (one, two, three) = (kernel(1), kernel(2), kernel(3));
        assert_eq!(offered(&mut disk), [("b".into(), two.clone(), true), ("a".into(), one.clone(), true)]);
        // Back, and back again.
        assert_eq!(rollback(&mut disk).unwrap().active, Slot::A);
        assert_eq!(offered(&mut disk), [("a".into(), one.clone(), true), ("b".into(), two.clone(), true)]);
        assert_eq!(rollback(&mut disk).unwrap().active, Slot::B);
        let config = Config::new(&state(&mut disk).unwrap());
        assert!(config.length <= CONFIG_BYTES && config.text[config.length..].iter().all(|byte| *byte == b'\n'));
        // The next one replaces the oldest, once this one has proven itself.
        assert_eq!(update_to(&mut disk, 3), Err(Error::Unproven));
        assert_eq!(offered(&mut disk).len(), 2);
        assert_eq!((confirm(&mut disk, Slot::A), confirm(&mut disk, Slot::B), confirm(&mut disk, Slot::B)), (Ok(false), Ok(true), Ok(false)));
        update_to(&mut disk, 3).unwrap();
        assert_eq!(offered(&mut disk), [("a".into(), three.clone(), true), ("b".into(), two.clone(), true)]);
        // A damaged kernel is not gone back to, and what starts is left alone.
        let place = cluster(SLOTS[1].cluster) + 1;
        disk.medium.get_mut(&place).unwrap()[9] ^= 1;
        let state = state(&mut disk).unwrap();
        assert_eq!((intact(&mut disk, &state, Slot::A), intact(&mut disk, &state, Slot::B)), (Ok(true), Ok(false)));
        for (slot, whole) in [(Slot::A, true), (Slot::B, false)] {
            let (mut check, mut steps) = (Intact::new(&state, slot), 1);
            while check.step(&mut disk, &state, 7).unwrap().inspect(|&found| assert_eq!(found, whole)).is_none() {
                steps += 1;
            }
            assert_eq!(steps, state.sizes[slot.index()].div_ceil(7 * SECTOR as u32));
        }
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
        let mut updated = installed(&medium);
        update_to(&mut updated, 2).unwrap();
        confirm(&mut updated, Slot::B).unwrap();
        // The disk of an earlier WolfOS, whose entries name the kernels.
        let kernel_two = Medium { kernel: kernel(2), fonts: fonts(&kernel(2)), ..Medium::new() };
        let earlier = installed_before(&kernel_two);
        assert!(!offered(&mut earlier.clone()).is_empty() && state(&mut earlier.clone()).unwrap().start.is_none());
        type Change = fn(&mut Disk) -> Result<State, Error>;
        let to_three: Change = |disk| update_to(disk, 3);
        let changes: [(&Disk, Change, usize); 4] =
            [(&updated, to_three, 3), (&updated, rollback, 1), (&earlier, to_three, 3), (&updated, |disk| renew(disk, &start(2)), 2)];
        let cut_at_each_write = |before: &Disk, change: Change, new: usize| {
            let mut before = before.clone();
            before.writes = 0;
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
                    assert!(state(&mut disk).is_ok(), "cut after {cut} writes, seed {seed}");
                    seen[usize::from(is_new)] = true;
                    // It is no dead end: the same update works from there.
                    if cut % 40 == seed * 10 && !is_new {
                        update_to(&mut disk, 4).unwrap();
                        assert_eq!(offered(&mut disk)[0].1, kernel(4));
                    }
                }
            }
            assert_eq!(seen, [new != 2, true]);
        };
        std::thread::scope(|scope| {
            for (before, change, new) in changes {
                scope.spawn(move || cut_at_each_write(before, change, new));
            }
        });
    }

    #[test]
    fn a_kernel_is_on_trial_until_it_is_confirmed() {
        let mut disk = installed(&Medium::new());
        assert_eq!(standing(&mut disk), [SlotState::Good, SlotState::Empty]);
        assert_eq!(confirm(&mut disk, Slot::A), Ok(false));
        update_to(&mut disk, 2).unwrap();
        assert_eq!(standing(&mut disk), [SlotState::Good, SlotState::Pending { tries: boot_slots::DEFAULT_TRIES }]);
        // WolfStart counts a try in the record of the file it was given.
        let count = |disk: &mut Disk| {
            let file = Reader::open(disk).file("boot/SLOTS.BIN").unwrap();
            let (record, _) = record_in(&file).unwrap();
            let boot_slots::Decision::Boot { record: Some(next), .. } = boot_slots::decide(&record, &Any) else { panic!() };
            follow_record(disk, &file, &next).unwrap();
            // The same file again is not what the disk holds now.
            assert!(follow_record(disk, &file, &next).is_err());
        };
        count(&mut disk);
        assert_eq!(standing(&mut disk)[1], SlotState::Pending { tries: 2 });
        assert_eq!(state(&mut disk).unwrap().active, Slot::B);
        count(&mut disk);
        count(&mut disk);
        count(&mut disk);
        let after = state(&mut disk).unwrap();
        assert_eq!((after.active, after.previous, standing(&mut disk)[1]), (Slot::A, false, SlotState::Bad));
        assert_eq!(rollback(&mut disk), Err(Error::NoPrevious));
        // It is no dead end.
        update_to(&mut disk, 3).unwrap();
        assert_eq!(confirm(&mut disk, Slot::B), Ok(true));
        assert_eq!(standing(&mut disk), [SlotState::Good; 2]);
        // Another disk is not written to.
        let file = Reader::open(&mut disk).file("boot/SLOTS.BIN").unwrap();
        let mut other = installed(&Medium::new());
        other.writes = 0;
        assert_eq!(follow_record(&mut other, &file, &record_in(&file).unwrap().0), Err(Error::Verify));
        assert_eq!(other.writes, 0);
    }

    struct Any;
    impl boot_slots::ImageCheck for Any {
        fn accepts(&self, _: Slot, _: &Manifest) -> bool {
            true
        }
    }

    #[test]
    fn signatures_and_security_versions_stay_with_their_kernels() {
        let signed = |version: u64, seed: usize| {
            let mut signature = file(b"WSIM\x01", SIGNATURE, seed);
            signature[5..13].copy_from_slice(&version.to_le_bytes());
            Medium { kernel: kernel(seed), fonts: fonts(&kernel(seed)), signature, ..Medium::new() }
        };
        let kept = |disk: &mut Disk, slot| {
            let state = state(disk).unwrap();
            signature(disk, &state, slot).unwrap().unwrap()
        };
        let first = signed(4, 1);
        let mut disk = installed(&first);
        let (bytes, size, image) = kept(&mut disk, Slot::A);
        assert_eq!((bytes.to_vec(), size, image.version), (first.signature.clone(), first.kernel.len() as u64, 4));
        assert_eq!(image.digest, sha256(&first.kernel));
        // Older, or signed by nobody: refused before anything is written.
        disk.writes = 0;
        assert_eq!(update(&mut disk, &signed(3, 2).files()), Err(Error::TooOld));
        assert_eq!(update_to(&mut disk, 2), Err(Error::TooOld));
        assert_eq!(disk.writes, 0);
        let second = signed(5, 2);
        update(&mut disk, &second.files()).unwrap();
        assert_eq!(kept(&mut disk, Slot::B).0.to_vec(), second.signature);
        assert_eq!(kept(&mut disk, Slot::A).0.to_vec(), first.signature);
        let file = Reader::open(&mut disk).file("boot/SLOTS.BIN").unwrap();
        assert_eq!(signature_in(&file, Slot::B).unwrap().to_vec(), second.signature);
        // Until it is confirmed one may go back; then the older one is out.
        let mut back = disk.clone();
        assert_eq!(rollback(&mut back).unwrap().active, Slot::A);
        confirm(&mut disk, Slot::B).unwrap();
        assert_eq!(rollback(&mut disk), Err(Error::TooOld));
    }

    #[test]
    fn an_earlier_disk_gets_wolfstart_and_a_newer_one_replaces_it() {
        let medium = Medium::new();
        let mut disk = installed_before(&medium);
        let before = state(&mut disk).unwrap();
        assert_eq!((before.standing(Slot::A), start_keys(&mut disk, &before)), (None, Ok(None)));
        assert_eq!((confirm(&mut disk, Slot::A), renew(&mut disk, &start(2))), (Ok(false), Err(Error::NotInstalled)));
        assert_eq!(update(&mut disk, &medium.files()), Err(Error::Same));
        update_to(&mut disk, 2).unwrap();
        assert_eq!(standing(&mut disk), [SlotState::Good, SlotState::Pending { tries: 3 }]);
        assert_eq!(offered(&mut disk), [("b".into(), kernel(2), true), ("a".into(), kernel(1), true)]);
        let now = state(&mut disk).unwrap();
        assert_eq!(start_keys(&mut disk, &now).unwrap().unwrap()[..], start(1)[1024..1536]);
        assert_eq!(keys_in(&start(1)).unwrap(), &start(1)[1024..1536]);
        assert_eq!(renew(&mut disk, &start(1)), Err(Error::Same));
        assert_eq!(renew(&mut disk, b"no"), Err(Error::Files));
        for (version, name) in [(2, "boot/START-B"), (3, "boot/START-A")] {
            let after = renew(&mut disk, &start(version)).unwrap();
            assert_eq!(state(&mut disk), Ok(after));
            assert_eq!(Reader::open(&mut disk).file(name).unwrap(), start(version));
            assert_eq!(offered(&mut disk).len(), 2);
        }
    }

    /// What the firmware measures stays the same with every kernel, and follows
    /// a new WolfStart also when the power went in the middle.
    #[test]
    fn a_sealed_disk_starts_the_same_way_after_an_update() {
        let mut disk = installed(&Medium::new());
        assert!(state(&mut disk).unwrap().sealed());
        let measured = |disk: &mut Disk| Reader::open(disk).file("EFI/BOOT/BOOTX64.EFI").unwrap();
        let first = measured(&mut disk);
        let names = |disk: &mut Disk| Reader::open(disk).list(EFI_BOOT).into_iter().map(|entry| entry.0).collect::<Vec<_>>();
        assert_eq!(names(&mut disk), ["", "", "limine.conf", "BOOTX64.EFI"]);
        for version in [2, 3] {
            update_to(&mut disk, version).unwrap();
            assert!(measured(&mut disk) == first);
            let slot = state(&mut disk).unwrap().active;
            rollback(&mut disk).unwrap();
            rollback(&mut disk).unwrap();
            confirm(&mut disk, slot).unwrap();
            assert!(measured(&mut disk) == first);
        }
        // Cut before the last write: UEFI starts the new one, a BIOS the old.
        let mut whole = disk.clone();
        whole.writes = 0;
        renew(&mut whole, &start(2)).unwrap();
        assert!(measured(&mut whole) != first);
        disk.left = Some(whole.writes - 1);
        assert_eq!(renew(&mut disk, &start(2)), Err(Error::Io));
        let mut disk = disk.after_cut(0);
        let half = state(&mut disk).unwrap();
        assert!(half.uefi.unwrap().ahead && offered(&mut disk).len() == 2);
        assert!(measured(&mut disk) == measured(&mut whole));
        for version in [2, 3] {
            let mut disk = disk.clone();
            let after = renew(&mut disk, &start(version)).unwrap();
            assert_eq!((state(&mut disk), after.uefi.unwrap().ahead), (Ok(after), false));
            let mut reader = Reader::open(&mut disk);
            assert!(reader.file("EFI/BOOT/limine.conf") == reader.file("boot/limine/limine.conf"));
            assert_eq!(offered(&mut disk).len(), 2);
            assert_eq!(renew(&mut disk, &start(version)), Err(Error::Same));
        }
        // A Limine that takes no digest is not put on a disk.
        let mut other = Medium::new();
        other.uefi[MARK_AT - 1] = b'?';
        assert_eq!(prepare(&mut Disk::new(MIN_BLOCKS), &other.files()), Err(Error::Files));
        assert!(!state(&mut installed_before(&Medium::new())).unwrap().sealed());
    }

    #[test]
    fn start_up_files_someone_changed_are_left_alone() {
        let medium = Medium::new();
        let whole = installed(&medium);
        for (cluster_, at, byte) in [(CONFIGS[0], 90, b'9'), (UEFI_CONFIGS[0], 90, b'9'), (EFI_BOOT, 0x80 + 26, 9), (UEFIS[0].cluster + 9, 0, b'x'), (LIMINE, 0x60 + 26, 9), (BOOT, 0x60, b'X'), (RECORD.cluster, 5, 1)] {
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
        assert_eq!(offered(&mut disk).len(), 1);
        let after = update_to(&mut disk, 2).unwrap();
        assert_eq!((after.fonts, offered(&mut disk).len()), ([0, fonts(&kernel(2)).len() as u32], 2));
        // One from before, where the configuration changes with the files.
        let mut disk = installed_before(&medium);
        let config = |disk: &mut Disk| String::from_utf8(Reader::open(disk).file("boot/limine/limine.conf").unwrap()).unwrap();
        assert!(!config(&mut disk).contains("WOLFFN"));
        assert_eq!(offered(&mut disk).len(), 1);
        let state = update_to(&mut disk, 2).unwrap();
        assert_eq!(state.fonts, [0, fonts(&kernel(2)).len() as u32]);
        // Named by both entries.
        assert_eq!(config(&mut disk).matches("module_path: boot():/boot/WOLFFN-B.TTC\n").count(), 2);
        assert_eq!(Reader::open(&mut disk).file("boot/WOLFFN-B.TTC").unwrap(), fonts(&kernel(2)));
        // And back: the older kernel starts without any, as before.
        assert_eq!(rollback(&mut disk).unwrap().active, Slot::A);
        assert_eq!(update_with(&mut disk, &kernel(3), &vec![0; FONT_BYTES + 1]), Err(Error::Files));
        assert!(FONTS[1].cluster + FONTS[1].most <= FAT_SECTORS * PER_FAT_SECTOR - 2 * PER_FAT_SECTOR);
        assert!(u64::from(at(FONTS[1].cluster + FONTS[1].most)) <= ESP.blocks());
    }

    /// Fonts, words and voice over the 14 MiB once set aside for them.
    #[test]
    fn large_fonts_go_on_behind_their_kernel() {
        let own = FONTS[0].most as usize * SECTOR;
        for length in [own - 1, own, own + 1, own + 3 * SECTOR, FONT_BYTES] {
            // The largest kernel ends where they go on.
            let medium = Medium { kernel: file(b"\x7fELF", KERNEL_BYTES, 5), fonts: file(b"ttcf", length, 9), ..Medium::new() };
            let mut disk = installed(&medium);
            assert_eq!(state(&mut disk).unwrap().fonts, [length as u32, 0]);
            assert!(Reader::open(&mut disk).file("boot/WOLFOS-A").unwrap() == medium.kernel);
            assert!(Reader::open(&mut disk).file("boot/WOLFFN-A.TTC").unwrap() == medium.fonts, "{length}");
            // An update beside them, with as large ones, and one over them.
            let next = file(b"ttcf", length, 4);
            update_with(&mut disk, &kernel(2), &next).unwrap();
            assert!(Reader::open(&mut disk).file("boot/WOLFFN-A.TTC").unwrap() == medium.fonts);
            assert!(Reader::open(&mut disk).file("boot/WOLFFN-B.TTC").unwrap() == next);
            confirm(&mut disk, Slot::B).unwrap();
            update_to(&mut disk, 3).unwrap();
            assert_eq!(Reader::open(&mut disk).file("boot/WOLFFN-A.TTC").unwrap(), fonts(&kernel(3)));
            assert!(Reader::open(&mut disk).file("boot/WOLFFN-B.TTC").unwrap() == next);
            // Nothing is left of the chain that went on.
            assert_eq!(Reader::open(&mut disk).next(FONTS_ON[0].cluster), 0);
        }
        let medium = Medium { kernel: file(b"\x7fELF", KERNEL_BYTES + 1, 5), ..Medium::new() };
        assert_eq!(prepare(&mut Disk::new(MIN_BLOCKS), &medium.files()).err(), Some(Error::Files));
        assert_eq!(update(&mut installed(&Medium::new()), &medium.files()), Err(Error::Files));
    }

    /// A kernel of 16 MiB, as a slot could hold before, stays usable.
    #[test]
    fn a_kernel_larger_than_new_ones_may_be_is_still_offered() {
        let large = file(b"\x7fELF", KERNEL_HELD, 6);
        let mut disk = installed_before(&Medium::new());
        let mut old = state(&mut disk).unwrap();
        put_file(&mut disk, SLOTS[0], &large).unwrap();
        (old.sizes[0], old.digests[0]) = (large.len() as u32, digest(&large));
        write_directory(&mut disk, &old).unwrap();
        switch(&mut disk, &mut old).unwrap();
        update_with(&mut disk, &kernel(2), &file(b"ttcf", FONT_BYTES, 4)).unwrap();
        assert!(Reader::open(&mut disk).file("boot/WOLFOS-A").unwrap() == large);
        let now = state(&mut disk).unwrap();
        assert_eq!((now.previous, intact(&mut disk, &now, Slot::A)), (true, Ok(true)));
    }

    /// Each power cut while such fonts are written leaves what started before.
    #[test]
    fn a_power_cut_while_large_fonts_are_written_changes_nothing() {
        let before = installed(&Medium::new());
        let next = file(b"ttcf", FONTS[0].most as usize * SECTOR + 700, 4);
        let mut whole = before.clone();
        whole.writes = 0;
        update_with(&mut whole, &kernel(2), &next).unwrap();
        let writes = whole.writes;
        for cut in (1..writes).step_by(writes / 12).chain(writes - 12..writes) {
            for seed in 0..4 {
                let mut disk = before.clone();
                disk.left = Some(cut);
                let _ = update_with(&mut disk, &kernel(2), &next);
                let mut disk = disk.after_cut(seed);
                let starts = offered(&mut disk);
                assert_eq!(starts[0].1, if starts[0].0 == "a" { kernel(1) } else { kernel(2) }, "{cut} {seed}");
                if state(&mut disk).unwrap().active == Slot::B {
                    assert!(Reader::open(&mut disk).file("boot/WOLFFN-B.TTC").unwrap() == next);
                }
            }
        }
    }
}
