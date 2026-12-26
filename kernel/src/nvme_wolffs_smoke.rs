//! QEMU proof that WolfFS keeps its promise on a real disk: the native NVMe
//! driver core carries WolfFS's reads, writes and flushes to the namespace
//! QEMU emulates, across boots, with the power cut at chosen points.
//!
//! The host validator writes a plan into the namespace's last block before
//! each boot (the WolfFS volume is every block before it). The plan names
//! the boot, the change at which to cut and the write of that change at
//! which the power goes, and what that interrupted write leaves on the
//! disk: nothing, its first half, its second half, garbage, or all of it.
//!
//! Each boot mounts the volume (the first formats a blank one), checks that
//! every file is exactly what the fixed list of changes says for the
//! generation it found, then carries out the following changes in order.
//! At the planned write it leaves the planned bytes on the disk and from
//! then on every write and flush fails, as with a power cut; it prints what
//! the change returned and stops. The validator reads the disk image itself
//! after every boot and requires the old state, or the new one where the
//! interrupted write carried the whole superblock. The last boot has no cut:
//! it finishes the list and prints the final state.
//!
//! The list ends with an update by rename (ADR-0206): a new copy written
//! under a temporary name, then renamed over the old file.
//!
//! A plan may also ask for a `/data/` session (boot 8 in the validator):
//! after the list is finished, processes open, write, sync, close and
//! unlink files through the VFS `/data/` mount (`vfs_data.rs`) on the same
//! volume, and the validator reads the resulting files from the image.
//!
//! A plan may instead ask for a tree session (boots 9 to 11), on the volume
//! the `/data/` session left: directories (ADR-0209). It makes `docs`,
//! writes `docs/plan`, makes `docs/old`, moves the file into it and renames
//! `docs` to `archive`, with the power cut where the plan says, as for the
//! list. The first directory seals the volume against older kernels before
//! it commits; the validator checks on the image that such a kernel would
//! mount the newest state or nothing.
//!
//! A plan may instead ask for a wide session (boots 12 to 14, ADR-0222), on
//! the volume the tree session left: it makes `wide` and writes 64 empty
//! files into it, one change each, so the directory grows past the 64
//! entries a kernel from ADR-0209 to ADR-0219 reads. The change that first
//! does so seals the volume with `WIDE` before it commits (ADR-0220); the
//! validator checks on the image that such a kernel would mount the newest
//! state or nothing, and that the seal is written once.
//!
//! A plan may instead ask for a split session (boots 15 to 18, ADR-0238),
//! on its own blank 32-block disk: the first of these boots formats it,
//! and the session writes 23 one-block files, removes every other one, and
//! writes a five-block file that no free run holds, so WolfFS splits it
//! into runs with an extent record (ADR-0210). The validator checks the
//! record on the image.
//!
//! QEMU's NVMe device keeps no volatile write cache, so writes that complete
//! but are lost before a flush are covered by the host tests only. This is
//! emulator evidence: DMA goes to kernel frames without an IOMMU domain, as
//! in the other NVMe proofs.

use limine::memmap::Entry;

use crate::nvme_driver_smoke::{self, Frames, Writable};
use crate::serial;
use crate::vfs_data::{DataError, DataMount, Mode};
use crate::wolffs::{self, Disk, Error, IoError, Volume};

const PLAN_MAGIC: [u8; 8] = *b"WOLFCTL1";
/// The largest file any change writes.
const MAX_FILE: usize = 2560;
const MAX_BLOCK: usize = 4096;

#[derive(Clone, Copy)]
enum Change {
    Write {
        name: &'static str,
        len: usize,
        seed: u8,
    },
    Remove {
        name: &'static str,
    },
    /// Rename `from` to `to`, replacing a file already called `to`.
    Rename {
        from: &'static str,
        to: &'static str,
    },
}

/// Generation g of the volume is the state after the first g - 1 changes.
const CHANGES: [Change; 9] = [
    Change::Write { name: "readme.txt", len: 700, seed: 1 },
    Change::Write { name: "notes.txt", len: 1500, seed: 2 },
    Change::Write { name: "readme.txt", len: 2100, seed: 3 },
    Change::Remove { name: "notes.txt" },
    Change::Write { name: "log", len: 0, seed: 5 },
    Change::Write { name: "readme.txt", len: 300, seed: 6 },
    Change::Write { name: "photo.raw", len: 2560, seed: 7 },
    // An update by rename (ADR-0206): the new copy, then a rename over the
    // old one. The contents are the same, so the `/data/` session's checks
    // stay as they are; the file count shows the replaced entry went.
    Change::Write { name: "readme.new", len: 300, seed: 6 },
    Change::Rename { from: "readme.new", to: "readme.txt" },
];

const fn pattern_byte(index: usize, seed: u8) -> u8 {
    (index as u8).wrapping_mul(31).wrapping_add(seed)
}

/// The files after the first `done` changes: (name, len, seed).
fn expected(done: usize) -> [Option<(&'static str, usize, u8)>; 4] {
    let mut files: [Option<(&'static str, usize, u8)>; 4] = [None; 4];
    for change in &CHANGES[..done] {
        match *change {
            Change::Write { name, len, seed } => {
                let slot = files
                    .iter()
                    .position(|f| f.is_some_and(|(n, _, _)| n == name))
                    .or_else(|| files.iter().position(Option::is_none));
                if let Some(slot) = slot {
                    files[slot] = Some((name, len, seed));
                }
            }
            Change::Remove { name } => {
                if let Some(slot) = files.iter().position(|f| f.is_some_and(|(n, _, _)| n == name)) {
                    files[slot] = None;
                }
            }
            Change::Rename { from, to } => {
                if let Some(slot) = files.iter().position(|f| f.is_some_and(|(n, _, _)| n == from)) {
                    if let Some(target) = files.iter().position(|f| f.is_some_and(|(n, _, _)| n == to)) {
                        files[target] = None;
                    }
                    files[slot] = files[slot].map(|(_, len, seed)| (to, len, seed));
                }
            }
        }
    }
    files
}

/// The tree session's changes (ADR-0209), made on the volume the `/data/`
/// session leaves, whose two files stay at the root.
#[derive(Clone, Copy)]
enum TreeChange {
    Mkdir(&'static str),
    Write { path: &'static str, len: usize, seed: u8 },
    Rename { from: &'static str, to: &'static str },
}

const TREE_CHANGES: [TreeChange; 5] = [
    TreeChange::Mkdir("docs"),
    TreeChange::Write { path: "docs/plan", len: PLAN_LEN, seed: PLAN_SEED },
    TreeChange::Mkdir("docs/old"),
    TreeChange::Rename { from: "docs/plan", to: "docs/old/plan" },
    TreeChange::Rename { from: "docs", to: "archive" },
];

const PLAN_LEN: usize = 900;
const PLAN_SEED: u8 = 8;
/// Files at the root, left by the `/data/` session.
const ROOT_FILES: usize = 2;

/// After the first `done` tree changes: the directories, and where the one
/// file the session writes is.
const TREE_STATES: [(&[&str], Option<&str>); 6] = [
    (&[], None),
    (&["docs"], None),
    (&["docs"], Some("docs/plan")),
    (&["docs", "docs/old"], Some("docs/plan")),
    (&["docs", "docs/old"], Some("docs/old/plan")),
    (&["archive", "archive/old"], Some("archive/old/plan")),
];

/// The wide session (ADR-0222): `wide` made, then `wide/f00` to
/// `wide/f63` written empty, one change each.
const WIDE_FILES: usize = 64;
const WIDE_CHANGES: usize = 1 + WIDE_FILES;
/// Entries the tree session leaves: the root files, `archive`,
/// `archive/old` and `archive/old/plan`.
const WIDE_START: usize = ROOT_FILES + 3;

/// The path of the wide session's file `file`, written into `out`.
fn wide_path(file: usize, out: &mut [u8; 8]) -> &str {
    *out = *b"wide/f00";
    out[6] = b'0' + (file / 10 % 10) as u8;
    out[7] = b'0' + (file % 10) as u8;
    core::str::from_utf8(out).unwrap_or("")
}

/// How many wide changes the volume holds, with the tree session's state
/// kept as it was.
fn wide_done(volume: &Volume) -> Result<usize, &'static str> {
    let tree_kept = volume.find("archive/old").is_some_and(|e| e.is_dir())
        && volume.find("archive/old/plan").is_some_and(|e| !e.is_dir() && e.size == PLAN_LEN as u64)
        && volume.children(0).filter(|e| !e.is_dir()).count() == ROOT_FILES;
    let Some(wide) = volume.find("wide") else {
        return if tree_kept && volume.entries().count() == WIDE_START { Ok(0) } else { Err("wide_state_unknown") };
    };
    let id = wide.id().ok_or("wide_state_unknown")?;
    let files = volume.children(id).count();
    let mut path = [0u8; 8];
    let in_order = (0..files).all(|file| {
        volume
            .find(wide_path(file, &mut path))
            .is_some_and(|e| !e.is_dir() && e.size == 0)
    });
    if tree_kept && files <= WIDE_FILES && in_order && volume.entries().count() == WIDE_START + 1 + files {
        Ok(1 + files)
    } else {
        Err("wide_state_unknown")
    }
}

fn apply_wide(disk: &mut Cut<'_>, scratch: &mut [u8], volume: &mut Volume, number: usize) -> Result<(), Error> {
    disk.change_writes = 0;
    if number == 1 {
        return volume.mkdir(disk, scratch, "wide");
    }
    let mut path = [0u8; 8];
    volume.write(disk, scratch, wide_path(number - 2, &mut path), &[])
}

/// The split session (ADR-0238), on its own blank disk of 32 blocks
/// (the validator's `SPLIT_DISK_BLOCKS`) so the kernel itself can leave the free space in holes: it writes
/// `f00` to `f22`, one block each, removes `f01`, `f03`, ... `f21`, and then
/// writes `split`, five blocks, which no free run holds, so WolfFS places
/// it in several runs with an extent record (ADR-0210).
pub const SPLIT_FIRST_BOOT: u32 = 15;
const SPLIT_FILES: usize = 23;
const SPLIT_REMOVES: usize = SPLIT_FILES / 2;
const SPLIT_CHANGES: usize = SPLIT_FILES + SPLIT_REMOVES + 1;
const SPLIT_SMALL: usize = 500;
const SPLIT_LEN: usize = 5 * 512 - 3;
const SPLIT_SEED: u8 = 9;

/// The path of the split session's small file `file`, written into `out`.
fn split_path(file: usize, out: &mut [u8; 3]) -> &str {
    *out = *b"f00";
    out[1] = b'0' + (file / 10 % 10) as u8;
    out[2] = b'0' + (file % 10) as u8;
    core::str::from_utf8(out).unwrap_or("")
}

/// After the first `done` split changes: which small files are there (bit
/// `file`), and whether `split` is.
const fn split_state(done: usize) -> (u32, bool) {
    let written = if done < SPLIT_FILES { done } else { SPLIT_FILES };
    let mut present = (1u32 << written) - 1;
    let removed = if done > SPLIT_FILES { done - SPLIT_FILES } else { 0 };
    let mut k = 0;
    while k < removed && k < SPLIT_REMOVES {
        present &= !(1 << (2 * k + 1));
        k += 1;
    }
    (present, done == SPLIT_CHANGES)
}

/// How many split changes the volume holds, checked down to the contents
/// of every file.
fn split_done(disk: &mut Cut<'_>, scratch: &mut [u8], volume: &Volume) -> Result<usize, &'static str> {
    let mut present = 0u32;
    let mut path = [0u8; 3];
    for file in 0..SPLIT_FILES {
        if volume.find(split_path(file, &mut path)).is_some() {
            present |= 1 << file;
        }
    }
    let split = volume.find("split").is_some();
    let others = volume.entries().count() - present.count_ones() as usize - usize::from(split);
    let done = (0..=SPLIT_CHANGES)
        .find(|&done| split_state(done) == (present, split))
        .filter(|_| others == 0)
        .ok_or("split_state_unknown")?;
    let mut data = [0u8; MAX_FILE];
    for file in (0..SPLIT_FILES).filter(|f| present & (1 << f) != 0) {
        let read = volume.read(disk, scratch, split_path(file, &mut path), &mut data).map_err(error_name)?;
        if read != SPLIT_SMALL || !matches(&data[..read], file as u8) {
            return Err("split_contents_mismatch");
        }
    }
    if split {
        let read = volume.read(disk, scratch, "split", &mut data).map_err(error_name)?;
        if read != SPLIT_LEN || !matches(&data[..read], SPLIT_SEED) {
            return Err("split_contents_mismatch");
        }
    }
    Ok(done)
}

fn apply_split(disk: &mut Cut<'_>, scratch: &mut [u8], volume: &mut Volume, number: usize) -> Result<(), Error> {
    disk.change_writes = 0;
    let mut path = [0u8; 3];
    let mut data = [0u8; MAX_FILE];
    if number <= SPLIT_FILES {
        let file = number - 1;
        fill(&mut data[..SPLIT_SMALL], file as u8);
        volume.write(disk, scratch, split_path(file, &mut path), &data[..SPLIT_SMALL])
    } else if number <= SPLIT_FILES + SPLIT_REMOVES {
        volume.remove(disk, scratch, split_path(2 * (number - SPLIT_FILES) - 1, &mut path))
    } else {
        fill(&mut data[..SPLIT_LEN], SPLIT_SEED);
        volume.write(disk, scratch, "split", &data[..SPLIT_LEN])
    }
}

/// How many tree changes the volume holds, checked down to the contents of
/// the session's file.
fn tree_done(disk: &mut Cut<'_>, scratch: &mut [u8], volume: &Volume) -> Result<usize, &'static str> {
    let dirs = volume.entries().filter(|e| e.is_dir()).count();
    let root = volume.children(0).filter(|e| !e.is_dir()).count();
    let done = TREE_STATES
        .iter()
        .position(|&(want, file)| {
            dirs == want.len()
                && want.iter().all(|d| volume.find(d).is_some_and(|e| e.is_dir()))
                && root == ROOT_FILES
                && volume.files().count() == ROOT_FILES + usize::from(file.is_some())
                && file.is_none_or(|f| volume.find(f).is_some_and(|e| !e.is_dir()))
        })
        .ok_or("tree_state_unknown")?;
    if let Some(path) = TREE_STATES[done].1 {
        let mut data = [0u8; MAX_FILE];
        let read = volume.read(disk, scratch, path, &mut data).map_err(error_name)?;
        if read != PLAN_LEN || !matches(&data[..read], PLAN_SEED) {
            return Err("tree_contents_mismatch");
        }
    }
    Ok(done)
}

fn apply_tree(
    disk: &mut Cut<'_>,
    scratch: &mut [u8],
    volume: &mut Volume,
    change: TreeChange,
) -> Result<(), Error> {
    disk.change_writes = 0;
    match change {
        TreeChange::Mkdir(path) => volume.mkdir(disk, scratch, path),
        TreeChange::Write { path, len, seed } => {
            let mut data = [0u8; MAX_FILE];
            fill(&mut data[..len], seed);
            volume.write(disk, scratch, path, &data[..len])
        }
        TreeChange::Rename { from, to } => volume.rename(disk, scratch, from, to),
    }
}

/// The tree or wide session: what the volume held, the changes it still
/// needs with the planned cut, and what it holds after.
fn tree_session(
    disk: &mut Cut<'_>,
    scratch: &mut [u8],
    volume: &mut Volume,
    plan: &Plan,
) -> Result<TreeEvidence, &'static str> {
    let (label, changes) = if plan.split {
        ("SPLIT", SPLIT_CHANGES)
    } else if plan.wide {
        ("WIDE", WIDE_CHANGES)
    } else {
        ("TREE", TREE_CHANGES.len())
    };
    let mounted_generation = volume.generation();
    let done = if plan.split {
        split_done(disk, scratch, volume)?
    } else if plan.wide {
        wide_done(volume)?
    } else {
        tree_done(disk, scratch, volume)?
    };
    let dirs = volume.entries().filter(|e| e.is_dir()).count();
    let verified = volume.verify(disk, scratch, |_, _| {}).map_err(error_name)?;
    serial::write_fmt(format_args!(
        "WOLFOS_WOLFFS_{}_MOUNT boot={} generation={} done={} files={} dirs={} verified={} verify_bad={}\n",
        label, plan.boot, mounted_generation, done, verified.files, dirs, verified.files, verified.bad,
    ));
    if verified.bad != 0 {
        return Err("verify_found_damage");
    }
    let mut cut = None;
    for number in done + 1..=changes {
        if number as u32 == plan.cut_change {
            disk.armed = Some((plan.cut_write, plan.tear));
        }
        let applied = if plan.split {
            apply_split(disk, scratch, volume, number)
        } else if plan.wide {
            apply_wide(disk, scratch, volume, number)
        } else {
            apply_tree(disk, scratch, volume, TREE_CHANGES[number - 1])
        };
        match applied {
            Ok(()) if disk.armed.is_none() => {}
            Ok(()) => return Err("cut_after_last_write"),
            Err(error) if disk.off => {
                cut = Some((number, disk.change_writes, error, disk.torn_lba, volume.generation()));
                break;
            }
            Err(error) => return Err(disk.error.unwrap_or(error_name(error))),
        }
    }
    if let Some(error) = disk.error {
        return Err(error);
    }
    if plan.cut_change != 0 && cut.is_none() {
        return Err("cut_change_never_reached");
    }
    let final_done = if cut.is_some() {
        done
    } else if plan.split {
        split_done(disk, scratch, volume)?
    } else if plan.wide {
        wide_done(volume)?
    } else {
        tree_done(disk, scratch, volume)?
    };
    Ok(TreeEvidence {
        label,
        mounted_generation,
        cut,
        final_generation: volume.generation(),
        final_done,
        final_files: volume.files().count(),
        final_dirs: volume.entries().filter(|e| e.is_dir()).count(),
        final_records: volume.extent_records(),
    })
}

struct TreeEvidence {
    /// `TREE`, `WIDE` or `SPLIT`, for the output lines.
    label: &'static str,
    mounted_generation: u64,
    cut: Option<(usize, u32, Error, u64, u64)>,
    final_generation: u64,
    final_done: usize,
    final_files: usize,
    final_dirs: usize,
    /// Extent records the volume holds at the end (ADR-0210).
    final_records: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tear {
    Nothing,
    FirstHalf,
    SecondHalf,
    Garbage,
    Whole,
}

impl Tear {
    const fn from(code: u32) -> Option<Self> {
        match code {
            0 => Some(Self::Nothing),
            1 => Some(Self::FirstHalf),
            2 => Some(Self::SecondHalf),
            3 => Some(Self::Garbage),
            4 => Some(Self::Whole),
            _ => None,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Nothing => "nothing",
            Self::FirstHalf => "first_half",
            Self::SecondHalf => "second_half",
            Self::Garbage => "garbage",
            Self::Whole => "whole",
        }
    }
}

#[derive(Clone, Copy)]
struct Plan {
    boot: u32,
    /// The change (1-based) at which the power goes; 0 for none.
    cut_change: u32,
    /// The write of that change (0-based) the power interrupts.
    cut_write: u32,
    tear: Tear,
    /// Run the `/data/` session once the list is finished.
    data: bool,
    /// Run the tree session instead of the list; the cut counts tree
    /// changes.
    tree: bool,
    /// Run the wide session (ADR-0222) instead; the cut counts wide
    /// changes.
    wide: bool,
    /// Run the split session (ADR-0238) instead, on its own disk; the cut
    /// counts split changes.
    split: bool,
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn parse_plan(block: &[u8]) -> Result<Plan, &'static str> {
    if block[..8] != PLAN_MAGIC {
        return Err("plan_magic");
    }
    if u32_at(block, 28) != wolffs::crc32(&block[..28]) || block[32..].iter().any(|&b| b != 0) {
        return Err("plan_checksum");
    }
    let plan = Plan {
        boot: u32_at(block, 8),
        cut_change: u32_at(block, 12),
        cut_write: u32_at(block, 16),
        tear: Tear::from(u32_at(block, 20)).ok_or("plan_tear")?,
        data: u32_at(block, 24) == 1,
        tree: u32_at(block, 24) == 2,
        wide: u32_at(block, 24) == 3,
        split: u32_at(block, 24) == 4,
    };
    let changes = if plan.tree {
        TREE_CHANGES.len()
    } else if plan.wide {
        WIDE_CHANGES
    } else if plan.split {
        SPLIT_CHANGES
    } else {
        CHANGES.len()
    };
    if !(1..=24).contains(&plan.boot)
        || plan.cut_change as usize > changes
        || plan.cut_write >= 64
        || u32_at(block, 24) > 4
        || ((plan.tree || plan.wide) && plan.boot == 1)
        || (plan.split != (plan.boot >= SPLIT_FIRST_BOOT))
        || (plan.data && (plan.cut_change != 0 || plan.boot == 1))
    {
        return Err("plan_range");
    }
    Ok(plan)
}

/// WolfFS's view of the namespace: every block before the plan block,
/// with the power cut injected where the plan says.
struct Cut<'a> {
    dev: Writable<'a>,
    block_bytes: usize,
    blocks: u64,
    /// The write of the current change the power interrupts, if armed.
    armed: Option<(u32, Tear)>,
    change_writes: u32,
    off: bool,
    torn_lba: u64,
    error: Option<&'static str>,
}

impl Cut<'_> {
    fn note(&mut self, error: &'static str) -> IoError {
        self.error.get_or_insert(error);
        IoError
    }
}

impl Disk for Cut<'_> {
    fn block_size(&self) -> usize {
        self.block_bytes
    }

    fn blocks(&self) -> u64 {
        self.blocks
    }

    fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> {
        if self.off || lba >= self.blocks {
            return Err(IoError);
        }
        self.dev.read(lba, block).map_err(|e| self.note(e))
    }

    fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
        if self.off || lba >= self.blocks {
            return Err(IoError);
        }
        if let Some((at, tear)) = self.armed
            && at == self.change_writes
        {
            // The power goes during this write: leave what it would.
            self.off = true;
            self.torn_lba = lba;
            let size = self.block_bytes;
            let half = size / 2;
            let mut landed = [0u8; MAX_BLOCK];
            let landed = &mut landed[..size];
            if tear != Tear::Nothing {
                if self.dev.read(lba, landed).is_err() {
                    self.error.get_or_insert("tear_read_failed");
                    return Err(IoError);
                }
                match tear {
                    Tear::FirstHalf => landed[..half].copy_from_slice(&block[..half]),
                    Tear::SecondHalf => landed[half..].copy_from_slice(&block[half..]),
                    Tear::Garbage => landed.fill(0xa5),
                    Tear::Whole | Tear::Nothing => landed.copy_from_slice(block),
                }
                if self.dev.write(lba, landed).is_err() || self.dev.flush().is_err() {
                    self.error.get_or_insert("tear_write_failed");
                }
            }
            return Err(IoError);
        }
        self.dev.write(lba, block).map_err(|e| self.note(e))?;
        self.change_writes += 1;
        Ok(())
    }

    fn flush(&mut self) -> Result<(), IoError> {
        if self.off {
            return Err(IoError);
        }
        self.dev.flush().map_err(|e| self.note(e))
    }
}

const fn error_name(error: Error) -> &'static str {
    match error {
        Error::Io => "io",
        Error::Geometry => "geometry",
        Error::NotFormatted => "not_formatted",
        Error::Corrupt => "corrupt",
        Error::BadName => "bad_name",
        Error::NotFound => "not_found",
        Error::DirectoryFull => "directory_full",
        Error::NoSpace => "no_space",
        Error::BufferTooSmall => "buffer_too_small",
        Error::GenerationExhausted => "generation_exhausted",
        Error::Remount => "remount",
        Error::NotADirectory => "not_a_directory",
        Error::IsADirectory => "is_a_directory",
        Error::NotEmpty => "not_empty",
        Error::AlreadyExists => "already_exists",
        Error::TooDeep => "too_deep",
        Error::IntoItself => "into_itself",
        Error::TooFragmented => "too_fragmented",
        Error::ReadOnly => "read_only",
    }
}

/// Every file is exactly what the first `done` changes leave.
fn check_state(
    disk: &mut Cut<'_>,
    scratch: &mut [u8],
    volume: &Volume,
    done: usize,
) -> Result<(usize, usize), &'static str> {
    let want = expected(done);
    let count = want.iter().flatten().count();
    if volume.files().count() != count {
        return Err("file_count_mismatch");
    }
    let mut bytes = 0;
    let mut data = [0u8; MAX_FILE];
    for &(name, len, seed) in want.iter().flatten() {
        let read = volume
            .read(disk, scratch, name, &mut data)
            .map_err(error_name)?;
        if read != len || data[..len].iter().enumerate().any(|(i, &b)| b != pattern_byte(i, seed)) {
            return Err("file_contents_mismatch");
        }
        bytes += len;
    }
    Ok((count, bytes))
}

fn apply(
    disk: &mut Cut<'_>,
    scratch: &mut [u8],
    volume: &mut Volume,
    change: Change,
) -> Result<(), Error> {
    disk.change_writes = 0;
    match change {
        Change::Write { name, len, seed } => {
            let mut data = [0u8; MAX_FILE];
            for (index, byte) in data[..len].iter_mut().enumerate() {
                *byte = pattern_byte(index, seed);
            }
            volume.write(disk, scratch, name, &data[..len])
        }
        Change::Remove { name } => volume.remove(disk, scratch, name),
        Change::Rename { from, to } => volume.rename(disk, scratch, from, to),
    }
}

/// What the `/data/` session saw. Counts are blocks the session alone read,
/// wrote and flushed.
struct DataEvidence {
    mounted: u64,
    generation: u64,
    files: usize,
    bytes: u64,
    writer_busy: bool,
    snapshot_ok: bool,
    unlink_busy: bool,
    exit_closed: usize,
    exit_dropped: usize,
    journal_absent: bool,
    contents_ok: bool,
    reads: u64,
    writes: u64,
    flushes: u64,
}

const APPEND: usize = 200;
const APPEND_SEED: u8 = 9;
const JOURNAL: usize = 1000;
const JOURNAL_SEED: u8 = 10;
const STAMP: &[u8; 4] = b"WOLF";

type Mount = DataMount<4, MAX_FILE>;

static mut MOUNT: Mount = Mount::new();

const fn data_error(error: DataError) -> &'static str {
    match error {
        DataError::InvalidPid => "data_invalid_pid",
        DataError::InvalidPath => "data_invalid_path",
        DataError::Full => "data_full",
        DataError::StaleDescriptor => "data_stale_descriptor",
        DataError::PermissionDenied => "data_permission_denied",
        DataError::Busy => "data_busy",
        DataError::InvalidSeek => "data_invalid_seek",
        DataError::TooLarge => "data_too_large",
        DataError::NotMounted => "data_not_mounted",
        DataError::GenerationExhausted => "data_generation_exhausted",
        DataError::Fs(error) => error_name(error),
    }
}

fn fill(out: &mut [u8], seed: u8) {
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = pattern_byte(index, seed);
    }
}

fn matches(bytes: &[u8], seed: u8) -> bool {
    bytes.iter().enumerate().all(|(i, &b)| b == pattern_byte(i, seed))
}

/// Processes 1 to 5 use the finished volume through `/data/`:
/// - 1 holds readme.txt open to read while 2 appends to it and syncs;
///   3 is then refused a second writer, and 1 still reads its snapshot;
/// - readme.txt cannot be removed while it is open;
/// - 3 creates a journal, writes it and exits without closing: dropped;
/// - 4 stamps photo.raw and closes it; log is removed;
/// - everything is read back through the mount, and the journal is absent.
fn data_session(disk: &mut Cut<'_>, mount: &mut Mount) -> Result<DataEvidence, DataError> {
    let (reads, writes, flushes) = (disk.dev.reads, disk.dev.writes, disk.dev.flushes);
    let readme = "/data/readme.txt";
    let mounted = mount.mount(disk)?;
    let mut buf = [0u8; MAX_FILE];

    let reader = mount.open(disk, 1, readme, Mode::Read)?;
    let writer = mount.open(disk, 2, readme, Mode::ReadWrite)?;
    let old = mount.size(2, writer)?;
    mount.seek(2, writer, old)?;
    fill(&mut buf[..APPEND], APPEND_SEED);
    mount.write(2, writer, &buf[..APPEND])?;
    mount.sync(disk, 2, writer)?;
    let writer_busy = mount.open(disk, 3, readme, Mode::ReadWrite) == Err(DataError::Busy);
    let n = mount.read(1, reader, &mut buf)?;
    let snapshot_ok = n == old && old == 300 && matches(&buf[..n], 6);
    let unlink_busy = mount.unlink(disk, readme) == Err(DataError::Busy);

    let journal = mount.open(disk, 3, "/data/journal", Mode::Create)?;
    fill(&mut buf[..JOURNAL], JOURNAL_SEED);
    mount.write(3, journal, &buf[..JOURNAL])?;
    let (exit_closed, exit_dropped) = mount.close_all(3)?;
    mount.close(disk, 2, writer)?;
    mount.close(disk, 1, reader)?;

    let photo = mount.open(disk, 4, "/data/photo.raw", Mode::ReadWrite)?;
    mount.write(4, photo, STAMP)?;
    mount.close(disk, 4, photo)?;
    mount.unlink(disk, "/data/log")?;

    let check = mount.open(disk, 5, readme, Mode::Read)?;
    let n = mount.read(5, check, &mut buf)?;
    let mut contents_ok = n == 300 + APPEND
        && matches(&buf[..300], 6)
        && matches(&buf[300..n], APPEND_SEED);
    mount.close(disk, 5, check)?;
    let check = mount.open(disk, 5, "/data/photo.raw", Mode::Read)?;
    let n = mount.read(5, check, &mut buf)?;
    contents_ok &= n == 2560
        && buf[..4] == *STAMP
        && buf[4..n].iter().enumerate().all(|(i, &b)| b == pattern_byte(i + 4, 7));
    mount.close(disk, 5, check)?;
    let journal_absent = mount.open(disk, 5, "/data/journal", Mode::Read)
        == Err(DataError::Fs(Error::NotFound));

    let mut bytes = 0;
    let files = mount.each(|_, size| bytes += size)?;
    contents_ok &= mount.open_count() == 0;
    let generation = mount.generation().unwrap_or(0);
    mount.unmount()?;
    contents_ok &= mount.generation().is_none();
    Ok(DataEvidence {
        mounted,
        generation,
        files,
        bytes,
        writer_busy,
        snapshot_ok,
        unlink_busy,
        exit_closed,
        exit_dropped,
        journal_absent,
        contents_ok,
        reads: disk.dev.reads - reads,
        writes: disk.dev.writes - writes,
        flushes: disk.dev.flushes - flushes,
    })
}

struct Evidence {
    plan: Plan,
    block_bytes: usize,
    volume_blocks: u64,
    formatted: bool,
    mounted_generation: u64,
    files: usize,
    bytes: usize,
    /// (change, writes before the cut, result, torn lba, generation held)
    cut: Option<(usize, u32, Error, u64, u64)>,
    final_generation: u64,
    final_files: usize,
    final_bytes: usize,
    reads: u64,
    writes: u64,
    flushes: u64,
    data: Option<DataEvidence>,
    tree: Option<TreeEvidence>,
}

fn prove(frames: &Frames, controller_was_enabled: &mut bool) -> Result<Evidence, &'static str> {
    let mut controller = nvme_driver_smoke::bring_up_polled(frames, controller_was_enabled)?;
    let outcome = (|| {
        let dev = Writable::new(&mut controller, frames);
        let (block_bytes, namespace_blocks) = (dev.block_bytes(), dev.blocks());
        if block_bytes > MAX_BLOCK || namespace_blocks < 8 {
            return Err("namespace_shape");
        }
        let mut disk = Cut {
            dev,
            block_bytes,
            blocks: namespace_blocks - 1,
            armed: None,
            change_writes: 0,
            off: false,
            torn_lba: 0,
            error: None,
        };
        let scratch = &mut frames.scratch()[..block_bytes];
        disk.dev.read(namespace_blocks - 1, scratch)?;
        let plan = parse_plan(scratch)?;
        serial::write_fmt(format_args!(
            "WOLFOS_WOLFFS_PLAN boot={} cut_change={} cut_write={} tear={}\n",
            plan.boot,
            plan.cut_change,
            plan.cut_write,
            plan.tear.name(),
        ));

        // The first boot of the list, and the first of the split session on
        // its own disk, find the disk blank and format it.
        let fresh = plan.boot == 1 || plan.boot == SPLIT_FIRST_BOOT;
        let (mut volume, formatted) = match Volume::mount(&mut disk, scratch) {
            Ok(volume) if !fresh => (volume, false),
            Ok(_) => return Err("first_boot_found_a_volume"),
            Err(Error::NotFormatted) if fresh => {
                wolffs::format(&mut disk, scratch).map_err(error_name)?;
                (Volume::mount(&mut disk, scratch).map_err(error_name)?, true)
            }
            Err(error) => return Err(error_name(error)),
        };
        if plan.tree || plan.wide || plan.split {
            let tree = tree_session(&mut disk, scratch, &mut volume, &plan)?;
            let (reads, writes, flushes) = (disk.dev.reads, disk.dev.writes, disk.dev.flushes);
            return Ok(Evidence {
                plan,
                block_bytes,
                volume_blocks: disk.blocks,
                formatted,
                mounted_generation: tree.mounted_generation,
                files: 0,
                bytes: 0,
                cut: None,
                final_generation: 0,
                final_files: 0,
                final_bytes: 0,
                reads,
                writes,
                flushes,
                data: None,
                tree: Some(tree),
            });
        }
        let mounted_generation = volume.generation();
        let done = usize::try_from(mounted_generation - 1)
            .ok()
            .filter(|&d| d <= CHANGES.len())
            .ok_or("generation_out_of_range")?;
        let (files, bytes) = check_state(&mut disk, scratch, &volume, done)?;
        // Every file read again a block at a time against its checksum
        // (ADR-0207); it must agree with the expected state just checked.
        let verified = volume.verify(&mut disk, scratch, |_, _| {}).map_err(error_name)?;
        if verified.bad != 0 || verified.files as usize != files || verified.bytes as usize != bytes {
            return Err("verify_disagrees");
        }
        serial::write_fmt(format_args!(
            "WOLFOS_WOLFFS_MOUNT boot={} generation={} formatted={} files={} bytes={} contents_ok=1 verified={} verify_bad={}\n",
            plan.boot,
            mounted_generation,
            u8::from(formatted),
            files,
            bytes,
            verified.files,
            verified.bad,
        ));

        let mut cut = None;
        for (index, change) in CHANGES.iter().enumerate().skip(done) {
            let number = index + 1;
            if number as u32 == plan.cut_change {
                disk.armed = Some((plan.cut_write, plan.tear));
            }
            match apply(&mut disk, scratch, &mut volume, *change) {
                Ok(()) if disk.armed.is_none() => {}
                // The plan names a write this change never makes.
                Ok(()) => return Err("cut_after_last_write"),
                Err(error) if disk.off => {
                    cut = Some((number, disk.change_writes, error, disk.torn_lba, volume.generation()));
                    break;
                }
                Err(error) => return Err(disk.error.unwrap_or(error_name(error))),
            }
        }
        if let Some(error) = disk.error {
            return Err(error);
        }
        if plan.cut_change != 0 && cut.is_none() {
            return Err("cut_change_never_reached");
        }
        let (final_files, final_bytes) = if cut.is_none() {
            check_state(&mut disk, scratch, &volume, CHANGES.len())?
        } else {
            (0, 0)
        };
        let (reads, writes, flushes) = (disk.dev.reads, disk.dev.writes, disk.dev.flushes);
        let data = if plan.data {
            // SAFETY: BSP only, interrupts disabled, the one session of
            // this boot; no other reference to MOUNT exists.
            let mount = unsafe { &mut *(&raw mut MOUNT) };
            let data = data_session(&mut disk, mount).map_err(data_error)?;
            if let Some(error) = disk.error {
                return Err(error);
            }
            Some(data)
        } else {
            None
        };
        Ok(Evidence {
            plan,
            block_bytes,
            volume_blocks: disk.blocks,
            formatted,
            mounted_generation,
            files,
            bytes,
            cut,
            final_generation: volume.generation(),
            final_files,
            final_bytes,
            reads,
            writes,
            flushes,
            data,
            tree: None,
        })
    })();
    let shut_down = controller.shut_down();
    let evidence = outcome?;
    shut_down?;
    Ok(evidence)
}

/// BSP only, interrupts disabled, after the APs park.
pub fn verify(hhdm: u64, entries: &[&Entry]) -> bool {
    let Some((e, _)) = nvme_driver_smoke::session(hhdm, entries, prove) else {
        return false;
    };
    serial::write_fmt(format_args!(
        "WOLFOS_WOLFFS_DISK block_bytes={} volume_blocks={} reads={} writes={} flushes={}\n",
        e.block_bytes, e.volume_blocks, e.reads, e.writes, e.flushes,
    ));
    if let Some(t) = e.tree {
        match t.cut {
            Some((change, writes, error, lba, held)) => serial::write_fmt(format_args!(
                "WOLFOS_WOLFFS_{}_CUT boot={} change={} write={} lba={} tear={} result={} held_generation={} mounted_generation={}\n",
                t.label,
                e.plan.boot,
                change,
                writes,
                lba,
                e.plan.tear.name(),
                error_name(error),
                held,
                t.mounted_generation,
            )),
            None if e.plan.split => serial::write_fmt(format_args!(
                "WOLFOS_WOLFFS_SPLIT_OK boot={} mounted_generation={} generation={} done={} files={} dirs={} records={}\n",
                e.plan.boot, t.mounted_generation, t.final_generation, t.final_done, t.final_files, t.final_dirs,
                t.final_records,
            )),
            None => serial::write_fmt(format_args!(
                "WOLFOS_WOLFFS_{}_OK boot={} mounted_generation={} generation={} done={} files={} dirs={}\n",
                t.label,
                e.plan.boot, t.mounted_generation, t.final_generation, t.final_done, t.final_files, t.final_dirs,
            )),
        }
        return true;
    }
    match e.cut {
        Some((change, writes, error, lba, held)) => serial::write_fmt(format_args!(
            "WOLFOS_WOLFFS_CUT boot={} change={} write={} lba={} tear={} result={} held_generation={} mounted_generation={}\n",
            e.plan.boot,
            change,
            writes,
            lba,
            e.plan.tear.name(),
            error_name(error),
            held,
            e.mounted_generation,
        )),
        None => serial::write_fmt(format_args!(
            "WOLFOS_WOLFFS_OK boot={} mounted_generation={} generation={} files={} bytes={} formatted={} mounted_files={} mounted_bytes={}\n",
            e.plan.boot,
            e.mounted_generation,
            e.final_generation,
            e.final_files,
            e.final_bytes,
            u8::from(e.formatted),
            e.files,
            e.bytes,
        )),
    }
    let Some(d) = e.data else {
        return true;
    };
    let passed = d.writer_busy
        && d.snapshot_ok
        && d.unlink_busy
        && d.exit_closed == 1
        && d.exit_dropped == 1
        && d.journal_absent
        && d.contents_ok;
    serial::write_fmt(format_args!(
        "{} boot={} mounted_generation={} generation={} files={} bytes={} writer_busy={} snapshot_ok={} unlink_busy={} exit_closed={} exit_dropped={} journal_absent={} contents_ok={} reads={} writes={} flushes={}\n",
        if passed { "WOLFOS_VFS_DATA_OK" } else { "WOLFOS_VFS_DATA_FAIL" },
        e.plan.boot,
        d.mounted,
        d.generation,
        d.files,
        d.bytes,
        u8::from(d.writer_busy),
        u8::from(d.snapshot_ok),
        u8::from(d.unlink_busy),
        d.exit_closed,
        d.exit_dropped,
        u8::from(d.journal_absent),
        u8::from(d.contents_ok),
        d.reads,
        d.writes,
        d.flushes,
    ));
    passed
}
