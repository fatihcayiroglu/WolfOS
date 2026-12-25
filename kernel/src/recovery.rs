//! WolfOS Recovery: what the person at the machine is told, and what they
//! may do, when no system slot may start.
//!
//! `explain` turns the boot decision's reasons into plain sentences: one
//! for the volume, or one per slot, and a line when this build has no
//! trusted image keys at all. `Console` reads typed lines and answers with
//! text or with one of four acts for the caller: retry the decision,
//! reboot, power off. Nothing here can start an image the boot decision
//! refused, mark a slot good, or change the record: Recovery offers no
//! way around the signature check or the anti-rollback floor.
//!
//! The console can also list the person's files on the data partition
//! (`files`) and show a small plain-text file (`show NAME`), through
//! `UserFiles`, so notes or settings can be read while no system starts.
//! `UserFiles` has no way to write: Recovery reads data, it never changes
//! it. Explicit previous-generation commands never change the default
//! view and always identify older data.
//!
//! No allocation; output goes to any `core::fmt::Write`.

#[cfg(test)]
#[path = "boot_image_check.rs"]
mod boot_image_check;
#[cfg(test)]
#[path = "boot_slots.rs"]
mod boot_slots;
#[cfg(test)]
#[allow(dead_code)]
#[path = "boot_volume.rs"]
mod boot_volume;

use core::fmt::{self, Write};

use crate::boot_slots::{Decision, Refusal};
use crate::boot_volume::{GptError, Prepared, SlotReadError, VolumeError};

/// Why Recovery was entered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Volume(VolumeError),
    Slots {
        refusals: [Refusal; 2],
        unread: [Option<SlotReadError>; 2],
    },
}

/// The cause, if the outcome of `boot_volume::prepare_boot` starts nothing.
pub fn cause(outcome: &Result<Prepared, VolumeError>) -> Option<Cause> {
    match outcome {
        Err(error) => Some(Cause::Volume(*error)),
        Ok(Prepared {
            decision: Decision::Recovery { refusals },
            unread,
            ..
        }) => Some(Cause::Slots {
            refusals: *refusals,
            unread: *unread,
        }),
        Ok(_) => None,
    }
}

const fn gpt(error: GptError) -> &'static str {
    match error {
        GptError::Io => "could not be read",
        GptError::BlockSize => "uses an unsupported block size",
        GptError::ProtectiveMbr => "has no protective MBR",
        GptError::Signature => "is missing",
        GptError::Revision => "has an unsupported revision",
        GptError::HeaderSize => "has an invalid header size",
        GptError::HeaderCrc => "is damaged (header checksum)",
        GptError::Location => "is at the wrong place on the disk",
        GptError::Bounds => "describes areas outside the disk",
        GptError::EntryShape => "has an unsupported entry layout",
        GptError::EntriesCrc => "is damaged (partition list checksum)",
    }
}

const fn read_error(error: SlotReadError) -> &'static str {
    match error {
        SlotReadError::Io => "the disk returned a read error",
        SlotReadError::Magic => "it holds no WolfOS system image",
        SlotReadError::Format => "its image format is not supported",
        SlotReadError::Padding => "its header is damaged",
        SlotReadError::TooLong => "its header claims more data than the slot holds",
    }
}

const fn refusal(refusal: Refusal) -> &'static str {
    match refusal {
        Refusal::Empty => "holds no system",
        Refusal::Bad => "was marked bad after it failed to start or verify",
        Refusal::OutOfTries => "is an update that did not confirm within its tries",
        Refusal::BelowFloor => "is older than the installed security version (rollback refused)",
        Refusal::ImageRejected => {
            "is not signed by a trusted key or does not match its boot record"
        }
        Refusal::RecordExhausted => "cannot be started because the boot record is worn out",
    }
}

/// Plain sentences for the screen and the serial console, one per line.
pub fn explain(cause: &Cause, trusted_keys: usize, out: &mut impl Write) -> fmt::Result {
    writeln!(out, "WolfOS Recovery: no system was started.")?;
    match cause {
        Cause::Volume(VolumeError::NoGpt { primary, backup }) => writeln!(
            out,
            "The boot disk's partition table {}, and its backup copy {}.",
            gpt(*primary),
            gpt(*backup)
        )?,
        Cause::Volume(error) => writeln!(
            out,
            "{}",
            match error {
                VolumeError::PartitionMissing =>
                    "The disk has no complete set of WolfOS partitions.",
                VolumeError::PartitionDuplicate => {
                    "The disk has more than one partition for the same WolfOS role."
                }
                VolumeError::PartitionBounds => {
                    "A WolfOS partition lies outside the disk's usable area."
                }
                VolumeError::PartitionOverlap => "Two WolfOS partitions overlap.",
                VolumeError::RecordTooSmall => "The boot record partition is too small.",
                VolumeError::RecordIo => "The boot record could not be read.",
                VolumeError::NoRecord => "Both copies of the boot record are damaged.",
                VolumeError::RecordWrite => {
                    "The boot record could not be updated, so nothing was started."
                }
                VolumeError::Scratch | VolumeError::NoGpt { .. } => {
                    "The boot disk could not be read."
                }
            }
        )?,
        Cause::Slots { refusals, unread } => {
            for (index, name) in ["A", "B"].iter().enumerate() {
                match (refusals[index], unread[index]) {
                    (Refusal::ImageRejected, Some(error)) => writeln!(
                        out,
                        "System slot {name} could not be checked: {}.",
                        read_error(error)
                    )?,
                    (why, _) => writeln!(out, "System slot {name} {}.", refusal(why))?,
                }
            }
        }
    }
    if trusted_keys == 0 {
        writeln!(
            out,
            "This build has no trusted system image keys, so no system image can start."
        )?;
    }
    writeln!(out, "Type help to see what you can do.")
}

#[path = "recovery_path_contract.rs"]
mod recovery_path_contract;

/// WolfFS permits eight 32-byte names separated by seven slashes.
pub const MAX_PATH_BYTES: usize = recovery_path_contract::MAX_PATH_BYTES;
/// Every path byte can require escaping, plus quotes and the longest command.
pub const MAX_LINE: usize = 2 * MAX_PATH_BYTES + 112;
/// A complete quoted path, file size, and surrounding console text.
pub const MAX_OUTPUT_LINE: usize = MAX_LINE + 64;

/// The largest file `show` prints.
pub const SHOW_MAX: usize = 4096;
/// Maximum bytes in one serial recovery export (no file-sized allocation).
pub const EXPORT_MAX: u64 = 64 * 1024;
pub const EXPORT_CHUNK: usize = 32;
/// Printed lines of a shown file are cut into pieces of at most this many
/// characters, so each fits a console line.
pub const SHOW_WIDTH: usize = 72;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilesError {
    /// The disk has no data partition.
    NoPartition,
    /// A read from the disk failed.
    Io,
    /// The partition holds no WolfFS volume.
    NotFormatted,
    /// The volume does not match its checksums or its rules.
    Damaged,
    /// No distinct, valid older superblock is available.
    NoPrevious,
    NotFound,
    /// The file's contents do not match its checksum.
    FileDamaged,
    /// The file is larger than `SHOW_MAX`; its size.
    TooLarge(u64),
    PartOutOfRange,
    /// Selected committed file metadata no longer matches a pinned command.
    IdentityChanged,
}

/// What `check` read: the committed files and how many of them failed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Checked {
    pub files: u32,
    pub bytes: u64,
    pub bad: u32,
    pub generation: u64,
}

/// Select the generation for exactly one command. No persistent option
/// can cause an ordinary read to silently use older data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataView {
    Current,
    Previous,
}

/// The metadata comes from the same mounted generation as the bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportInfo {
    pub generation: u64,
    pub size: u64,
    pub crc: u32,
}
/// Metadata alone never proves the file contents can be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectionMode {
    Metadata,
    Verify,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileInspection {
    pub info: ExportInfo,
    /// Only present after a complete read; a mismatch is evidence of damage.
    pub observed_crc: Option<u32>,
}

pub fn part_count(size: u64) -> u64 {
    (size / EXPORT_MAX + u64::from(size % EXPORT_MAX != 0)).max(1)
}

/// Canonical part of a file. Empty files have exactly one zero-byte part.
pub fn part_bounds(size: u64, index: u64) -> Option<(u64, u64)> {
    if size == 0 { return (index == 0).then_some((0, 0)); }
    let offset = index.checked_mul(EXPORT_MAX)?;
    if offset >= size { return None; }
    Some((offset, (size - offset).min(EXPORT_MAX)))
}

/// One metadata-only catalog, streamed from one selected mount.
pub enum CatalogItem<'a> {
    Begin(u64),
    File { path: &'a str, size: u64, crc: u32 },
}

pub enum ExportPart<'a> {
    Begin(ExportInfo),
    Data { offset: u64, bytes: &'a [u8] },
}

/// Read-only access to the files on the data partition.
pub trait UserFiles {
    /// Call `visit` with each file's name and size, then return the
    /// selected volume's generation.
    fn each_in(&mut self, view: DataView, visit: &mut dyn FnMut(&str, u64)) -> Result<u64, FilesError>;
    /// Emit the generation before any file entry, with no payload reads.
    fn catalog_in(&mut self, view: DataView,
        emit: &mut dyn for<'a> FnMut(CatalogItem<'a>)) -> Result<u64, FilesError>;
    /// The selected volume's generation and the whole contents of
    /// `name`, checked against its checksum.
    fn read_in(&mut self, view: DataView, name: &str) -> Result<(u64, &[u8]), FilesError>;
    /// Inspect committed metadata, or measure the entire selected file.
    /// Verification never silently falls back to metadata or another generation.
    fn inspect_in(&mut self, view: DataView, name: &str, mode: InspectionMode) -> Result<FileInspection, FilesError>;
    /// Read every file, whatever its size, against its checksum. Each one
    /// that fails is passed to `bad` with `FileDamaged` or `Io`, and the
    /// check goes on. Nothing is written or repaired.
    fn check_in(&mut self, view: DataView, bad: &mut dyn FnMut(&str, FilesError)) -> Result<Checked, FilesError>;
    /// Provisional chunks from one checked, bounded file. The receiver
    /// must discard them unless the complete transfer returns success.
    fn export_in(&mut self, view: DataView, name: &str,
        emit: &mut dyn for<'a> FnMut(ExportPart<'a>)) -> Result<ExportInfo, FilesError>;


    /// Provisional range bytes and observed range CRC. Unlike export_in,
    /// this does not verify the whole file; the receiver MUST assemble all
    /// parts from one identity and verify the committed whole-file CRC.
    /// A pin must match the same selected mount before any payload reads or emission.
    fn export_part_in(&mut self, view: DataView, name: &str, index: u64, expected: Option<ExportInfo>,
        emit: &mut dyn for<'a> FnMut(ExportPart<'a>)) -> Result<(ExportInfo, u32), FilesError>;

    #[cfg(any(test, wolfos_desktop, feature = "nvme-wolffs-smoke"))]
    fn each(&mut self, visit: &mut dyn FnMut(&str, u64)) -> Result<u64, FilesError> {
        self.each_in(DataView::Current, visit)
    }
    #[cfg(any(test, wolfos_desktop, feature = "nvme-wolffs-smoke"))]
    fn read(&mut self, name: &str) -> Result<&[u8], FilesError> {
        self.read_in(DataView::Current, name).map(|(_, bytes)| bytes)
    }
    #[cfg(any(test, wolfos_desktop, feature = "nvme-wolffs-smoke"))]
    fn check(&mut self, bad: &mut dyn FnMut(&str, FilesError)) -> Result<Checked, FilesError> {
        self.check_in(DataView::Current, bad)
    }
}

const PREVIOUS_NOTICE: &str =
    "Requested previous generation only (read-only; may be out of date).";

/// Why a data command printed no files.
fn files_error(error: FilesError, view: DataView, out: &mut impl Write) -> fmt::Result {
    match error {
        FilesError::NoPartition => writeln!(out, "This disk has no WolfOS data partition."),
        FilesError::Io => writeln!(out, "The data partition could not be read."),
        FilesError::NotFormatted => writeln!(out, "The data partition holds no WolfFS volume."),
        FilesError::Damaged if view == DataView::Previous => writeln!(
            out,
            "The previous generation is damaged; Recovery shows nothing from it and changes nothing."
        ),
        FilesError::Damaged => writeln!(
            out,
            "The data partition is damaged; Recovery shows nothing from it and changes nothing."
        ),
        FilesError::NoPrevious => writeln!(out, "No distinct previous generation is available."),
        FilesError::IdentityChanged => writeln!(out, "Pinned file metadata differs; no export started."),
        // Answered per file by `show`.
        FilesError::NotFound | FilesError::FileDamaged | FilesError::TooLarge(_) | FilesError::PartOutOfRange => {
            writeln!(out, "The data partition could not be read.")
        }
    }
}

/// The contents of the quotes are exact ASCII bytes. Only the quote and
/// backslash need an escape; do not trim or reinterpret a decoded path.
fn quote_path(path: &str, out: &mut impl Write) -> fmt::Result {
    out.write_char('"')?;
    for c in path.chars() {
        if c == '"' || c == '\\' {
            out.write_char('\\')?;
        }
        out.write_char(c)?;
    }
    out.write_char('"')
}

fn decode_path<'a>(argument: &str, buffer: &'a mut [u8; MAX_PATH_BYTES]) -> Option<&'a str> {
    let body = argument.strip_prefix('"')?.strip_suffix('"')?;
    let mut bytes = body.bytes();
    let mut len = 0;
    while let Some(mut byte) = bytes.next() {
        if byte == b'\\' {
            byte = bytes.next()?;
            if byte != b'"' && byte != b'\\' {
                return None;
            }
        } else if byte == b'"' || !(b' '..=b'~').contains(&byte) {
            return None;
        }
        *buffer.get_mut(len)? = byte;
        len += 1;
    }
    if len == 0 { return None; }
    core::str::from_utf8(&buffer[..len]).ok()
}

/// Read one whitespace-delimited token without normalizing the quoted path.
fn token<'a>(rest: &mut &'a str) -> Option<&'a str> {
    let input = (*rest).trim_start_matches(|c: char| c.is_ascii_whitespace());
    let word = input.split_ascii_whitespace().next()?;
    *rest = input[word.len()..].trim_start_matches(|c: char| c.is_ascii_whitespace());
    Some(word)
}

fn decimal(word: &str) -> Option<u64> {
    if word.is_empty() || !word.bytes().all(|b| b.is_ascii_digit()) { return None; }
    word.parse().ok()
}

/// Parse a catalog pin. No disk I/O or fallback on a malformed command.
fn pinned_arguments(mut rest: &str) -> Option<(ExportInfo, u64, &str)> {
    let generation = decimal(token(&mut rest)?)?;
    let size = decimal(token(&mut rest)?)?;
    let crc = token(&mut rest)?;
    if generation == 0 || crc.len() != 8 ||
        !crc.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    let crc = u32::from_str_radix(crc, 16).ok()?;
    if size == 0 && crc != 0 { return None; }
    let index = decimal(token(&mut rest)?)?;
    part_bounds(size, index)?;
    Some((ExportInfo { generation, size, crc }, index, rest))
}

fn list(files: Option<&mut dyn UserFiles>, view: DataView, exact: bool, out: &mut impl Write) -> fmt::Result {
    let Some(files) = files else {
        return files_error(FilesError::NoPartition, view, out);
    };
    let mut written = Ok(());
    let mut count = 0usize;
    let mut bytes = 0u64;
    let listed = files.each_in(view, &mut |name, size| {
        count += 1;
        bytes += size;
        if written.is_ok() {
            written = if exact {
                quote_path(name, out).and_then(|_| writeln!(out, "  {size} bytes"))
            } else {
                writeln!(out, "{name}  {size} bytes")
            };
        }
    });
    written?;
    match listed {
        Err(error) => files_error(error, view, out),
        Ok(generation) if count == 0 && view == DataView::Previous =>
            writeln!(out, "The previous volume generation {generation} has no files."),
        Ok(_) if count == 0 => writeln!(out, "The data partition has no files."),
        Ok(generation) => writeln!(
            out,
            "{count} file{}, {bytes} bytes, volume generation {generation}.",
            if count == 1 { "" } else { "s" }
        ),
    }
}

/// IEEE CRC32, updated over the canonical catalog encoding, not file data.
fn catalog_crc(mut state: u32, bytes: &[u8]) -> u32 {
    for byte in bytes {
        state ^= u32::from(*byte);
        for _ in 0..8 {
            state = (state >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(state & 1));
        }
    }
    state
}

fn catalog(files: Option<&mut dyn UserFiles>, view: DataView, out: &mut impl Write) -> fmt::Result {
    let Some(files) = files else { return files_error(FilesError::NoPartition, view, out); };
    let selected = if view == DataView::Previous { "previous" } else { "current" };
    let mut generation = None;
    let mut count = 0u32;
    let mut total = 0u64;
    let mut crc = !0u32;
    let mut written = Ok(());
    let mut valid = true;
    let done = files.catalog_in(view, &mut |item| {
        if !valid || written.is_err() { return; }
        match item {
            CatalogItem::Begin(committed_generation) if generation.is_none() && committed_generation != 0 => {
                generation = Some(committed_generation);
                crc = catalog_crc(crc, &[u8::from(view == DataView::Previous)]);
                crc = catalog_crc(crc, &committed_generation.to_le_bytes());
                written = writeln!(out, "WOLF_CATALOG_BEGIN view={selected} generation={committed_generation}");
            }
            CatalogItem::File { path, size, crc: committed } if generation.is_some()
                && !path.is_empty() && path.len() <= MAX_PATH_BYTES
                && path.bytes().all(|b| (b' '..=b'~').contains(&b))
                && count < 128 && (size != 0 || committed == 0) => {
                let Some(bytes) = total.checked_add(size) else { valid = false; return; };
                total = bytes;
                count += 1;
                crc = catalog_crc(crc, &(path.len() as u16).to_le_bytes());
                crc = catalog_crc(crc, path.as_bytes());
                crc = catalog_crc(crc, &size.to_le_bytes());
                crc = catalog_crc(crc, &committed.to_le_bytes());
                written = (|| {
                    write!(out, "WOLF_CATALOG_FILE path=")?;
                    for b in path.bytes() { write!(out, "{b:02x}")?; }
                    writeln!(out, " size={size} crc={committed:08x}")
                })();
            }
            _ => valid = false,
        }
    });
    written?;
    match done {
        Ok(committed_generation) if valid && generation == Some(committed_generation) =>
            writeln!(out, "WOLF_CATALOG_END generation={committed_generation} files={count} bytes={total} crc={:08x}", !crc),
        _ if generation.is_some() => writeln!(out, "WOLF_CATALOG_ABORT discard incomplete metadata"),
        Err(error) => files_error(error, view, out),
        Ok(_) => writeln!(out, "WOLF_CATALOG_ABORT discard incomplete metadata"),
    }
}

fn check(files: Option<&mut dyn UserFiles>, view: DataView, out: &mut impl Write) -> fmt::Result {
    let Some(files) = files else {
        return files_error(FilesError::NoPartition, view, out);
    };
    let mut written = Ok(());
    let checked = files.check_in(view, &mut |name, error| {
        if written.is_ok() {
            written = if error == FilesError::FileDamaged {
                writeln!(out, "{name} does not match its checksum.")
            } else {
                writeln!(out, "{name} could not be read.")
            };
        }
    });
    written?;
    let checked = match checked {
        Err(error) => return files_error(error, view, out),
        Ok(checked) if checked.files == 0 && view == DataView::Previous => {
            return writeln!(out, "The previous volume generation {} has no files.", checked.generation);
        }
        Ok(checked) if checked.files == 0 => {
            return writeln!(out, "The data partition has no files.");
        }
        Ok(checked) => checked,
    };
    write!(
        out,
        "Checked {} file{}, {} bytes, volume generation {}: ",
        checked.files,
        if checked.files == 1 { "" } else { "s" },
        checked.bytes,
        checked.generation
    )?;
    if checked.bad == 0 {
        writeln!(out, "all match their checksums.")
    } else {
        writeln!(
            out,
            "{} damaged or unreadable. Recovery changed nothing.",
            checked.bad
        )
    }
}

/// Plain text that fits the console: printable ASCII, spaces and line
/// breaks. Anything else is refused whole, never cut or rewritten.
fn plain_text(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .all(|&b| b == b'\n' || (b' '..=b'~').contains(&b))
}

fn show(files: Option<&mut dyn UserFiles>, view: DataView, name: &str, out: &mut impl Write) -> fmt::Result {
    let Some(files) = files else {
        return files_error(FilesError::NoPartition, view, out);
    };
    let (generation, bytes) = match files.read_in(view, name) {
        Ok(data) => data,
        Err(FilesError::NotFound) => return writeln!(out, "There is no file named {name}."),
        Err(FilesError::TooLarge(size)) => {
            return writeln!(
                out,
                "{name} has {size} bytes; Recovery shows files of at most {SHOW_MAX} bytes."
            );
        }
        Err(FilesError::FileDamaged) => {
            return writeln!(
                out,
                "{name} does not match its checksum, so it is not shown."
            );
        }
        Err(error) => return files_error(error, view, out),
    };
    if view == DataView::Previous {
        writeln!(out, "Previous volume generation {generation} (read-only).")?;
    }
    if !plain_text(bytes) {
        return writeln!(
            out,
            "{name} is not plain text ({} bytes), so it is not shown.",
            bytes.len()
        );
    }
    let len = bytes.len();
    let body = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    if !body.is_empty() {
        for line in body.split(|&b| b == b'\n') {
            if line.is_empty() {
                writeln!(out)?;
            }
            for piece in line.chunks(SHOW_WIDTH) {
                // Checked above: ASCII only.
                writeln!(out, "{}", core::str::from_utf8(piece).map_err(|_| fmt::Error)?)?;
            }
        }
    }
    writeln!(out, "(end of {name}, {len} bytes)")
}

/// A targeted recovery preflight. A matching CRC applies only to this
/// read from this mounted generation; transfers still need their own checks.
fn inspect(files: Option<&mut dyn UserFiles>, view: DataView, name: &str,
    mode: InspectionMode, out: &mut impl Write) -> fmt::Result {
    let Some(files) = files else { return files_error(FilesError::NoPartition, view, out); };
    let detail = match files.inspect_in(view, name, mode) {
        Ok(detail) if detail.observed_crc.is_some() == (mode == InspectionMode::Verify) => detail,
        Ok(_) => return writeln!(out, "File inspection incomplete; no verification reported."),
        Err(FilesError::NotFound) => return writeln!(out, "There is no file named {name}."),
        Err(error) => return files_error(error, view, out),
    };
    write!(out, "File: ")?;
    quote_path(name, out)?;
    writeln!(out)?;
    let info = detail.info;
    let selected = if view == DataView::Previous { "previous" } else { "current" };
    writeln!(out, "Generation {} ({selected}): {} bytes, committed CRC32 {:08x}.",
        info.generation, info.size, info.crc)?;
    writeln!(out, "Export parts: {} (64 KiB maximum per part; use export-path for small files).",
        part_count(info.size))?;
    match detail.observed_crc {
        None => writeln!(out, "Contents not read; metadata only."),
        Some(observed) if observed == info.crc =>
            writeln!(out, "Contents match committed CRC32 (read-only)."),
        Some(observed) => writeln!(out,
            "Contents damaged: observed CRC32 {observed:08x} differs; Recovery changed nothing."),
    }
}

/// A machine-readable serial frame, not a write to the boot disk.
/// Only the success trailer commits provisional data to a receiver.
fn export(files: Option<&mut dyn UserFiles>, view: DataView, name: &str, out: &mut impl Write) -> fmt::Result {
    let Some(files) = files else { return files_error(FilesError::NoPartition, view, out); };
    let mut output = Ok(());
    let mut info = None;
    let mut next = 0u64;
    let mut valid = true;
    let result = files.export_in(view, name, &mut |part| {
        if !valid || output.is_err() { return; }
        match part {
            ExportPart::Begin(header) if info.is_none() && header.size <= EXPORT_MAX => {
                info = Some(header);
                output = writeln!(out, "WOLF_EXPORT_BEGIN view={} generation={} size={} crc={:08x}",
                    if view == DataView::Previous { "previous" } else { "current" },
                    header.generation, header.size, header.crc);
            }
            ExportPart::Data { offset, bytes } if info.is_some_and(|h| {
                offset == next && !bytes.is_empty()
                    && offset.checked_add(bytes.len() as u64).is_some_and(|end| end <= h.size)
                    && (offset + bytes.len() as u64 == h.size || bytes.len() % EXPORT_CHUNK == 0)
            }) => {
                for piece in bytes.chunks(EXPORT_CHUNK) {
                    if output.is_err() { break; }
                    output = (|| {
                        write!(out, "WOLF_EXPORT_DATA offset={next} hex=")?;
                        for b in piece { write!(out, "{b:02x}")?; }
                        writeln!(out)
                    })();
                    next += piece.len() as u64;
                }
            }
            _ => valid = false,
        }
    });
    output?;
    match result {
        Ok(done) if valid && info == Some(done) && next == done.size =>
            writeln!(out, "WOLF_EXPORT_END generation={} size={} crc={:08x}", done.generation, done.size, done.crc),
        _ if info.is_some() => writeln!(out, "WOLF_EXPORT_ABORT discard all provisional bytes"),
        Err(FilesError::TooLarge(size)) => writeln!(out, "{name} has {size} bytes; export limit is {EXPORT_MAX} bytes."),
        Err(FilesError::NotFound) => writeln!(out, "There is no file named {name}."),
        Err(FilesError::FileDamaged) => writeln!(out, "{name} does not match its checksum; no export completed."),
        Err(error) => files_error(error, view, out),
        Ok(_) => writeln!(out, "WOLF_EXPORT_ABORT discard all provisional bytes"),
    }
}

/// Bounded provisional part frame. The receiver is the final authority
/// for completeness and the committed whole-file CRC.
fn export_part(files: Option<&mut dyn UserFiles>, view: DataView, name: &str, index: u64, expected: Option<ExportInfo>,
    out: &mut impl Write) -> fmt::Result {
    let Some(files) = files else { return files_error(FilesError::NoPartition, view, out); };
    let mut output = Ok(());
    let mut info = None;
    let mut next = 0u64;
    let mut end = 0u64;
    let mut valid = true;
    let result = files.export_part_in(view, name, index, expected, &mut |part| {
        if !valid || output.is_err() { return; }
        match part {
            ExportPart::Begin(header) if info.is_none() => {
                if expected.is_some_and(|pin| pin != header) || (header.size == 0 && header.crc != 0) {
                    valid = false;
                    return;
                }
                let Some((offset, length)) = part_bounds(header.size, index) else {
                    valid = false;
                    return;
                };
                info = Some(header);
                next = offset;
                end = offset + length;
                output = (|| {
                    writeln!(out, "WOLF_PART_BEGIN view={} generation={} size={} crc={:08x} part={index} offset={offset} length={length}",
                        if view == DataView::Previous { "previous" } else { "current" },
                        header.generation, header.size, header.crc)?;
                    write!(out, "WOLF_PART_PATH hex=")?;
                    for byte in name.bytes() { write!(out, "{byte:02x}")?; }
                    writeln!(out)
                })();
            }
            ExportPart::Data { offset, bytes } if info.is_some() && offset == next && !bytes.is_empty()
                && offset.checked_add(bytes.len() as u64).is_some_and(|last| last <= end)
                && (offset + bytes.len() as u64 == end || bytes.len() % EXPORT_CHUNK == 0) => {
                for piece in bytes.chunks(EXPORT_CHUNK) {
                    if output.is_err() { break; }
                    output = (|| {
                        write!(out, "WOLF_PART_DATA offset={next} hex=")?;
                        for byte in piece { write!(out, "{byte:02x}")?; }
                        writeln!(out)
                    })();
                    next += piece.len() as u64;
                }
            }
            _ => valid = false,
        }
    });
    output?;
    match result {
        Ok((done, crc)) if valid && info == Some(done) && next == end && (done.size != 0 || crc == 0) =>
            writeln!(out, "WOLF_PART_END part={index} end={end} crc={crc:08x}"),
        _ if info.is_some() => writeln!(out, "WOLF_PART_ABORT discard all provisional bytes"),
        Err(FilesError::PartOutOfRange) => writeln!(out, "No such export part; parts start at 0."),
        Err(FilesError::NotFound) => writeln!(out, "There is no file named {name}."),
        Err(error) => files_error(error, view, out),
        Ok(_) => writeln!(out, "WOLF_PART_ABORT discard all provisional bytes"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// Run the boot decision again, for example after reconnecting a disk.
    Retry,
    Reboot,
    PowerOff,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    /// Text was written; keep reading.
    Said,
    Act(Act),
}

/// Typed-line handling for the Recovery console. `power off` and `reboot`
/// ask to be typed twice in a row, so one stray line never stops the
/// machine.
pub struct Console {
    cause: Cause,
    trusted_keys: usize,
    pending: Option<Act>,
}

impl Console {
    pub const fn new(cause: Cause, trusted_keys: usize) -> Self {
        Self {
            cause,
            trusted_keys,
            pending: None,
        }
    }

    /// `handle` on a disk without a data partition.
    #[cfg(any(test, wolfos_desktop, feature = "nvme-wolffs-smoke"))]
    pub fn handle(&mut self, line: &str, out: &mut impl Write) -> Result<Reply, fmt::Error> {
        self.handle_with(line, out, None)
    }

    pub fn handle_with(
        &mut self,
        line: &str,
        out: &mut impl Write,
        files: Option<&mut dyn UserFiles>,
    ) -> Result<Reply, fmt::Error> {
        let pending = self.pending.take();
        if line.len() > MAX_LINE {
            writeln!(out, "That line is too long. Type help to see the commands.")?;
            return Ok(Reply::Said);
        }
        let line = line.trim();
        let is =
            |word: Option<&str>, want: &str| word.is_some_and(|w| w.eq_ignore_ascii_case(want));
        let prefix = line.split_ascii_whitespace().next();
        let (view, line) = if is(prefix, "previous") {
            (DataView::Previous, line[prefix.map_or(0, str::len)..].trim())
        } else {
            (DataView::Current, line)
        };
        let mut words = line.split_ascii_whitespace();
        let (first, second, rest) = (words.next(), words.next(), words.next());
        if view == DataView::Previous {
            let valid = (is(first, "show") || is(first, "export") ||
                         is(first, "show-path") || is(first, "export-path") || is(first, "export-part") || is(first, "export-pinned") ||
                         is(first, "inspect-path") || is(first, "verify-path")) && second.is_some()
                || second.is_none() && (is(first, "files") || is(first, "paths") || is(first, "check") || is(first, "catalog"));
            if !valid {
                writeln!(out, "Type previous files, previous paths, previous check, previous catalog, previous show NAME, previous export NAME, previous show-path \"PATH\", previous export-path \"PATH\", previous export-part INDEX \"PATH\", previous export-pinned GEN SIZE CRC INDEX \"PATH\", previous inspect-path \"PATH\", or previous verify-path \"PATH\".")?;
                return Ok(Reply::Said);
            }
            writeln!(out, "{PREVIOUS_NOTICE}")?;
        }
        if is(first, "export-pinned") {
            let argument = line[first.map_or(0, str::len)..].trim();
            let mut buffer = [0; MAX_PATH_BYTES];
            if let Some((expected, index, quoted)) = pinned_arguments(argument) {
                if let Some(path) = decode_path(quoted, &mut buffer) {
                    export_part(files, view, path, index, Some(expected), out)?;
                    return Ok(Reply::Said);
                }
            }
            writeln!(out, "Use export-pinned GEN SIZE CRC INDEX \"PATH\" (eight lowercase hex CRC digits).")?;
            return Ok(Reply::Said);
        }
        if is(first, "export-part") {
            let argument = line[first.map_or(0, str::len)..].trim();
            let mut buffer = [0; MAX_PATH_BYTES];
            let parsed = if let Some(index) = argument.split_ascii_whitespace().next() {
                let number = decimal(index);
                number.zip(decode_path(argument[index.len()..].trim(), &mut buffer))
            } else { None };
            if let Some((index, path)) = parsed {
                export_part(files, view, path, index, None, out)?;
            } else {
                writeln!(out, "Use export-part INDEX \"PATH\" (zero-based index, quoted path).")?;
            }
            return Ok(Reply::Said);
        }
        if is(first, "show-path") || is(first, "export-path") ||
            is(first, "inspect-path") || is(first, "verify-path") {
            let argument = line[first.map_or(0, str::len)..].trim();
            let mut buffer = [0; MAX_PATH_BYTES];
            let Some(path) = decode_path(argument, &mut buffer) else {
                writeln!(out, "Use a quoted path from paths (escape quotes and backslashes).")?;
                return Ok(Reply::Said);
            };
            if is(first, "show-path") {
                show(files, view, path, out)?;
            } else if is(first, "export-path") {
                export(files, view, path, out)?;
            } else {
                let mode = if is(first, "verify-path") { InspectionMode::Verify } else { InspectionMode::Metadata };
                inspect(files, view, path, mode, out)?;
            }
            return Ok(Reply::Said);
        }
        if is(first, "export") {
            let name = line[first.map_or(0, str::len)..].trim();
            if name.is_empty() {
                writeln!(out, "Type export and a file name.")?;
            } else {
                export(files, view, name, out)?;
            }
            return Ok(Reply::Said);
        }
        if is(first, "show") {
            // The rest of the line is the name: WolfFS names may hold spaces.
            let name = line[first.map_or(0, str::len)..].trim();
            if name.is_empty() {
                writeln!(out, "Type show and a file name, for example show notes.")?;
            } else {
                show(files, view, name, out)?;
            }
            return Ok(Reply::Said);
        }
        if rest.is_some() {
            writeln!(out, "Unknown command. Type help to see the commands.")?;
            return Ok(Reply::Said);
        }
        let act = match (first, second) {
            (None, None) => return Ok(Reply::Said),
            _ if is(first, "help") && second.is_none() => {
                writeln!(out, "status    say again why no system started")?;
                writeln!(out, "retry     check the disk and the system slots again")?;
                writeln!(out, "reboot    restart the machine (type it twice)")?;
                writeln!(out, "power off turn the machine off (type it twice)")?;
                writeln!(out, "files     list your files on the data partition")?;
                writeln!(out, "show NAME print a small text file (read only)")?;
                writeln!(out, "check     check every file against its checksum")?;
                writeln!(out, "previous files     list files in the previous generation")?;
                writeln!(out, "previous show NAME print an older text file (read only)")?;
                writeln!(out, "previous check     check files in the previous generation")?;
                writeln!(out, "export NAME copy a checked file over the console")?;
                writeln!(out, "previous export NAME copy an older checked file")?;
                writeln!(out, "paths     list exact quoted paths and sizes")?;
                writeln!(out, "show-path \"PATH\" print an exact path from paths")?;
                writeln!(out, "export-path \"PATH\" copy an exact path from paths")?;
                writeln!(out, "previous paths / show-path / export-path select the older generation")?;
                writeln!(out, "export-part INDEX \"PATH\" copy a 64 KiB provisional part (index starts at 0)")?;
                writeln!(out, "previous export-part INDEX \"PATH\" copy an older provisional part")?;
                writeln!(out, "export-pinned GEN SIZE CRC INDEX \"PATH\" require catalog metadata before reading")?;
                writeln!(out, "previous export-pinned GEN SIZE CRC INDEX \"PATH\" pin the older generation")?;
                writeln!(out, "inspect-path \"PATH\" report committed size, CRC32 and parts without reading contents")?;
                writeln!(out, "verify-path \"PATH\" read one entire file and compare with its committed CRC32")?;
                writeln!(out, "previous inspect-path / verify-path select the older generation")?;
                writeln!(out, "catalog   export a metadata-only file catalog")?;
                writeln!(out, "previous catalog   export an older metadata-only catalog")?;
                return Ok(Reply::Said);
            }
            _ if is(first, "catalog") && second.is_none() => {
                catalog(files, view, out)?;
                return Ok(Reply::Said);
            }
            _ if is(first, "check") && second.is_none() => {
                check(files, view, out)?;
                return Ok(Reply::Said);
            }
            _ if (is(first, "files") || is(first, "paths")) && second.is_none() => {
                list(files, view, is(first, "paths"), out)?;
                return Ok(Reply::Said);
            }
            _ if is(first, "status") && second.is_none() => {
                explain(&self.cause, self.trusted_keys, out)?;
                return Ok(Reply::Said);
            }
            _ if is(first, "retry") && second.is_none() => return Ok(Reply::Act(Act::Retry)),
            _ if is(first, "reboot") && second.is_none() => Act::Reboot,
            _ if is(first, "power") && is(second, "off") => Act::PowerOff,
            _ if is(first, "poweroff") && second.is_none() => Act::PowerOff,
            _ => {
                writeln!(out, "Unknown command. Type help to see the commands.")?;
                return Ok(Reply::Said);
            }
        };
        if pending == Some(act) {
            return Ok(Reply::Act(act));
        }
        self.pending = Some(act);
        writeln!(
            out,
            "Type {} again to confirm.",
            if act == Act::Reboot {
                "reboot"
            } else {
                "power off"
            }
        )?;
        Ok(Reply::Said)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot_slots::{Decision, Slot};
    use crate::boot_volume::{Extent, Layout};

    struct Text(String);

    impl Write for Text {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            self.0.push_str(s);
            Ok(())
        }
    }

    fn text(cause: &Cause, keys: usize) -> String {
        let mut out = Text(String::new());
        explain(cause, keys, &mut out).unwrap();
        out.0
    }

    const LAYOUT: Layout = Layout {
        record: Extent {
            first: 40,
            last: 41,
        },
        slots: [
            Extent {
                first: 64,
                last: 127,
            },
            Extent {
                first: 128,
                last: 191,
            },
        ],
        data: None,
    };

    fn prepared(decision: Decision, unread: [Option<SlotReadError>; 2]) -> Prepared {
        Prepared {
            layout: LAYOUT,
            decision,
            unread,
        }
    }

    #[test]
    fn a_boot_needs_no_recovery() {
        let boot = Decision::Boot {
            slot: Slot::A,
            record: None,
            fallback_from: None,
        };
        assert_eq!(cause(&Ok(prepared(boot, [None, None]))), None);
    }

    #[test]
    fn the_keyless_build_on_two_unsigned_images_says_why() {
        let outcome = Ok(prepared(
            Decision::Recovery {
                refusals: [Refusal::ImageRejected; 2],
            },
            [None, None],
        ));
        let cause = cause(&outcome).unwrap();
        assert_eq!(
            text(&cause, 0),
            "WolfOS Recovery: no system was started.\n\
             System slot A is not signed by a trusted key or does not match its boot record.\n\
             System slot B is not signed by a trusted key or does not match its boot record.\n\
             This build has no trusted system image keys, so no system image can start.\n\
             Type help to see what you can do.\n"
        );
        assert!(!text(&cause, 1).contains("no trusted system image keys"));
    }

    #[test]
    fn each_slot_gets_its_own_reason_and_read_errors_are_named() {
        let cause = Cause::Slots {
            refusals: [Refusal::BelowFloor, Refusal::ImageRejected],
            unread: [None, Some(SlotReadError::Io)],
        };
        let said = text(&cause, 1);
        assert!(said.contains("System slot A is older than the installed security version"));
        assert!(
            said.contains("System slot B could not be checked: the disk returned a read error.")
        );
        let cause = Cause::Slots {
            refusals: [Refusal::Empty, Refusal::OutOfTries],
            unread: [None, None],
        };
        let said = text(&cause, 1);
        assert!(said.contains("System slot A holds no system."));
        assert!(said.contains("System slot B is an update that did not confirm"));
    }

    #[test]
    fn volume_errors_name_both_partition_tables() {
        let said = text(
            &cause(&Err(VolumeError::NoGpt {
                primary: GptError::HeaderCrc,
                backup: GptError::Signature,
            }))
            .unwrap(),
            0,
        );
        assert!(said.contains(
            "The boot disk's partition table is damaged (header checksum), and its backup copy is missing."
        ));
        assert!(
            text(&Cause::Volume(VolumeError::NoRecord), 1)
                .contains("Both copies of the boot record are damaged.")
        );
        assert!(text(&Cause::Volume(VolumeError::RecordWrite), 1).contains("nothing was started"));
    }

    fn console() -> Console {
        Console::new(
            Cause::Slots {
                refusals: [Refusal::ImageRejected; 2],
                unread: [None, None],
            },
            0,
        )
    }

    fn say(console: &mut Console, line: &str) -> (Reply, String) {
        let mut out = Text(String::new());
        let reply = console.handle(line, &mut out).unwrap();
        (reply, out.0)
    }

    #[test]
    fn help_status_and_retry() {
        let mut c = console();
        let (reply, said) = say(&mut c, "  HELP ");
        assert_eq!(reply, Reply::Said);
        assert!(said.contains("retry") && said.contains("power off"));
        let (_, said) = say(&mut c, "status");
        assert!(said.starts_with("WolfOS Recovery: no system was started."));
        assert_eq!(say(&mut c, "Retry").0, Reply::Act(Act::Retry));
        assert_eq!(say(&mut c, "").0, Reply::Said);
    }

    #[test]
    fn reboot_and_power_off_need_two_lines_in_a_row() {
        let mut c = console();
        let (reply, said) = say(&mut c, "reboot");
        assert_eq!(reply, Reply::Said);
        assert_eq!(said, "Type reboot again to confirm.\n");
        assert_eq!(say(&mut c, "reboot").0, Reply::Act(Act::Reboot));
        // Anything in between cancels the first one.
        assert_eq!(say(&mut c, "power off").0, Reply::Said);
        assert_eq!(say(&mut c, "status").0, Reply::Said);
        assert_eq!(say(&mut c, "power off").0, Reply::Said);
        assert_eq!(say(&mut c, "poweroff").0, Reply::Act(Act::PowerOff));
        // A different act does not confirm.
        assert_eq!(say(&mut c, "reboot").0, Reply::Said);
        assert_eq!(say(&mut c, "power off").0, Reply::Said);
        assert_eq!(say(&mut c, "power off").0, Reply::Act(Act::PowerOff));
    }

    /// Files in memory; `fail` answers every call with that error.
    struct Fake {
        files: Vec<(&'static str, Vec<u8>)>,
        fail: Option<FilesError>,
        reads: usize,
        /// Files that `check` reports, with the error it gives each.
        damaged: Vec<(&'static str, FilesError)>,
    }

    impl UserFiles for Fake {
        fn each_in(&mut self, view: DataView, visit: &mut dyn FnMut(&str, u64)) -> Result<u64, FilesError> {
            if view == DataView::Previous { return Err(FilesError::NoPrevious); }
            if let Some(error) = self.fail {
                return Err(error);
            }
            for (name, bytes) in &self.files {
                visit(name, bytes.len() as u64);
            }
            Ok(9)
        }

        fn catalog_in(&mut self, view: DataView, emit: &mut dyn for<'a> FnMut(CatalogItem<'a>)) -> Result<u64, FilesError> {
            if view == DataView::Previous { return Err(FilesError::NoPrevious); }
            if let Some(error) = self.fail { return Err(error); }
            emit(CatalogItem::Begin(9));
            for (path, bytes) in &self.files {
                emit(CatalogItem::File { path, size: bytes.len() as u64,
                    crc: if bytes.is_empty() { 0 } else { 0x12345678 } });
            }
            Ok(9)
        }

        fn read_in(&mut self, view: DataView, name: &str) -> Result<(u64, &[u8]), FilesError> {
            if view == DataView::Previous { return Err(FilesError::NoPrevious); }
            self.reads += 1;
            if let Some(error) = self.fail {
                return Err(error);
            }
            let (_, bytes) = self
                .files
                .iter()
                .find(|(n, _)| *n == name)
                .ok_or(FilesError::NotFound)?;
            if bytes.len() > SHOW_MAX {
                return Err(FilesError::TooLarge(bytes.len() as u64));
            }
            Ok((9, bytes))
        }

        fn inspect_in(&mut self, view: DataView, name: &str, mode: InspectionMode) -> Result<FileInspection, FilesError> {
            if view == DataView::Previous { return Err(FilesError::NoPrevious); }
            if let Some(error) = self.fail { return Err(error); }
            let (_, bytes) = self.files.iter().find(|(n, _)| *n == name).ok_or(FilesError::NotFound)?;
            let mut observed_crc = None;
            if mode == InspectionMode::Verify {
                self.reads += 1;
                observed_crc = Some(0x12345678);
                if let Some((_, error)) = self.damaged.iter().find(|(n, _)| *n == name) {
                    if *error == FilesError::FileDamaged { observed_crc = Some(0); }
                    else { return Err(*error); }
                }
            }
            Ok(FileInspection {
                info: ExportInfo { generation: 9, size: bytes.len() as u64, crc: 0x12345678 },
                observed_crc,
            })
        }

        fn export_in(&mut self, view: DataView, _name: &str,
            _emit: &mut dyn for<'a> FnMut(ExportPart<'a>)) -> Result<ExportInfo, FilesError> {
            Err(if view == DataView::Previous { FilesError::NoPrevious } else { FilesError::NotFound })
        }

        fn export_part_in(&mut self, view: DataView, _name: &str, _index: u64, _expected: Option<ExportInfo>,
            _emit: &mut dyn for<'a> FnMut(ExportPart<'a>)) -> Result<(ExportInfo, u32), FilesError> {
            Err(if view == DataView::Previous { FilesError::NoPrevious } else { FilesError::NotFound })
        }

        fn check_in(&mut self, view: DataView, bad: &mut dyn FnMut(&str, FilesError)) -> Result<Checked, FilesError> {
            if view == DataView::Previous { return Err(FilesError::NoPrevious); }
            if let Some(error) = self.fail {
                return Err(error);
            }
            let mut checked = Checked { generation: 9, ..Checked::default() };
            for (name, bytes) in &self.files {
                self.reads += 1;
                checked.files += 1;
                checked.bytes += bytes.len() as u64;
                if let Some((_, error)) = self.damaged.iter().find(|(n, _)| n == name) {
                    checked.bad += 1;
                    bad(name, *error);
                }
            }
            Ok(checked)
        }
    }

    fn fake() -> Fake {
        Fake {
            files: vec![
                ("notes", b"Wifi: home\n\nPrinter on floor 2\n".to_vec()),
                ("my plan.txt", b"x".repeat(150)),
                ("photo", vec![0x89, b'P', b'N', b'G']),
                ("big", vec![b'a'; SHOW_MAX + 1]),
                ("empty", Vec::new()),
            ],
            fail: None,
            reads: 0,
            damaged: Vec::new(),
        }
    }

    fn data(console: &mut Console, files: &mut Fake, line: &str) -> String {
        let mut out = Text(String::new());
        let reply = console.handle_with(line, &mut out, Some(files)).unwrap();
        assert_eq!(reply, Reply::Said, "{line}");
        out.0
    }

    #[test]
    fn previous_commands_do_not_act_or_fall_back_to_current() {
        let (mut c, mut f) = (console(), fake());
        for cmd in ["previous files", "previous show notes", "PREVIOUS CHECK", "previous export notes", "previous paths", "previous show-path \"notes\"", "previous export-path \"notes\""] {
            assert_eq!(
                data(&mut c, &mut f, cmd),
                format!("{PREVIOUS_NOTICE}\nNo distinct previous generation is available.\n")
            );
        }
        assert_eq!(f.reads, 0);
        for cmd in ["previous", "previous reboot", "previous power off", "previous retry",
                    "previous files now", "previous check notes", "previous show", "previous paths now", "previous show-path"] {
            assert_eq!(
                data(&mut c, &mut f, cmd),
                "Type previous files, previous paths, previous check, previous catalog, previous show NAME, previous export NAME, previous show-path \"PATH\", previous export-path \"PATH\", previous export-part INDEX \"PATH\", previous export-pinned GEN SIZE CRC INDEX \"PATH\", previous inspect-path \"PATH\", or previous verify-path \"PATH\".\n"
            );
        }
        assert_eq!(say(&mut c, "reboot").0, Reply::Said);
        data(&mut c, &mut f, "previous files");
        assert_eq!(say(&mut c, "reboot").0, Reply::Said);
        assert!(data(&mut c, &mut f, "files").contains("volume generation 9"));
    }

    #[test]
    fn catalog_has_a_complete_metadata_frame_and_never_reads_payload() {
        let (mut c, mut f) = (console(), fake());
        f.files.clear();
        f.files.push(("empty", Vec::new()));
        assert_eq!(data(&mut c, &mut f, "catalog"),
            "WOLF_CATALOG_BEGIN view=current generation=9\nWOLF_CATALOG_FILE path=656d707479 size=0 crc=00000000\nWOLF_CATALOG_END generation=9 files=1 bytes=0 crc=6d4ad35a\n");
        assert_eq!(f.reads, 0);
        assert_eq!(data(&mut c, &mut f, "previous catalog"),
            format!("{PREVIOUS_NOTICE}\nNo distinct previous generation is available.\n"));
        assert_eq!(f.reads, 0);
        f.files.push(("not read", b"x".to_vec()));
        assert!(data(&mut c, &mut f, "catalog").contains("path=6e6f742072656164 size=1 crc=12345678"));
        assert_eq!(f.reads, 0);
    }

    #[test]
    fn inspection_distinguishes_metadata_verified_damage_and_no_previous() {
        assert_eq!(part_count(0), 1);
        assert_eq!(part_count(EXPORT_MAX), 1);
        assert_eq!(part_count(EXPORT_MAX + 1), 2);
        assert_eq!(part_count(u64::MAX), 1u64 << 48);
        let (mut c, mut f) = (console(), fake());
        let expected = "File: \"my plan.txt\"\nGeneration 9 (current): 150 bytes, committed CRC32 12345678.\nExport parts: 1 (64 KiB maximum per part; use export-path for small files).\n";
        assert_eq!(data(&mut c, &mut f, "inspect-path \"my plan.txt\""),
            format!("{expected}Contents not read; metadata only.\n"));
        assert_eq!(f.reads, 0);
        assert_eq!(data(&mut c, &mut f, "verify-path \"my plan.txt\""),
            format!("{expected}Contents match committed CRC32 (read-only).\n"));
        assert_eq!(f.reads, 1);
        f.damaged.push(("my plan.txt", FilesError::FileDamaged));
        assert_eq!(data(&mut c, &mut f, "verify-path \"my plan.txt\""),
            format!("{expected}Contents damaged: observed CRC32 00000000 differs; Recovery changed nothing.\n"));
        assert_eq!(f.reads, 2);
        assert!(data(&mut c, &mut f, "inspect-path \"empty\"").contains("Export parts: 1"));
        assert_eq!(data(&mut c, &mut f, "verify-path \"missing\""), "There is no file named missing.\n");
        for cmd in ["previous inspect-path \"my plan.txt\"", "previous verify-path \"my plan.txt\""] {
            assert_eq!(data(&mut c, &mut f, cmd),
                format!("{PREVIOUS_NOTICE}\nNo distinct previous generation is available.\n"));
        }
        assert_eq!(f.reads, 2);
        assert_eq!(say(&mut c, "power off").0, Reply::Said);
        assert_eq!(data(&mut c, &mut f, r#"verify-path "bad\q""#),
            "Use a quoted path from paths (escape quotes and backslashes).\n");
        assert_eq!(f.reads, 2);
        assert_eq!(say(&mut c, "power off").0, Reply::Said);
    }

    #[test]
    fn canonical_part_bounds_and_malformed_index_are_refused() {
        assert_eq!(part_bounds(0, 0), Some((0, 0)));
        assert_eq!(part_bounds(0, 1), None);
        assert_eq!(part_bounds(EXPORT_MAX, 0), Some((0, EXPORT_MAX)));
        assert_eq!(part_bounds(EXPORT_MAX, 1), None);
        assert_eq!(part_bounds(EXPORT_MAX + 1, 1), Some((EXPORT_MAX, 1)));
        assert_eq!(part_bounds(u64::MAX, u64::MAX), None);
        let (mut c, mut f) = (console(), fake());
        for cmd in ["export-part +1 \"notes\"", "export-part -1 \"notes\"",
                    "export-part 18446744073709551616 \"notes\"", "export-part 0 notes"] {
            assert_eq!(data(&mut c, &mut f, cmd),
                "Use export-part INDEX \"PATH\" (zero-based index, quoted path).\n");
        }
        assert_eq!(data(&mut c, &mut f, "previous export-part 0 \"notes\""),
            format!("{PREVIOUS_NOTICE}\nNo distinct previous generation is available.\n"));
        assert_eq!(f.reads, 0);
    }

    #[test]
    fn pinned_arguments_preserve_exact_paths_and_refuse_bad_metadata() {
        let deepest = vec!["\\\"".repeat(16); 8].join("/");
        assert_eq!(deepest.len(), MAX_PATH_BYTES);
        let mut quoted = String::new();
        quote_path(&deepest, &mut quoted).unwrap();
        let last = part_count(u64::MAX) - 1;
        let argument = format!("{} {} 89abcdef {last} {quoted}", u64::MAX, u64::MAX);
        let (pin, index, tail) = pinned_arguments(&argument).unwrap();
        assert_eq!(pin, ExportInfo { generation: u64::MAX, size: u64::MAX, crc: 0x89abcdef });
        assert_eq!(index, last);
        assert!("previous export-pinned ".len() + argument.len() <= MAX_LINE);
        let mut path = [0; MAX_PATH_BYTES];
        assert_eq!(decode_path(tail, &mut path), Some(deepest.as_str()));

        let (pin, index, tail) = pinned_arguments("9 0 00000000 0 \" empty \"").unwrap();
        assert_eq!(pin, ExportInfo { generation: 9, size: 0, crc: 0 });
        assert_eq!(index, 0);
        assert_eq!(decode_path(tail, &mut path), Some(" empty "));
        let (mut c, mut f) = (console(), fake());
        for command in [
            r#"export-pinned 0 0 00000000 0 "empty""#,
            r#"export-pinned +9 0 00000000 0 "empty""#,
            r#"export-pinned 18446744073709551616 0 00000000 0 "empty""#,
            r#"export-pinned 9 18446744073709551616 00000000 0 "empty""#,
            r#"export-pinned 9 0 00000001 0 "empty""#,
            r#"export-pinned 9 0 00000000 1 "empty""#,
            r#"export-pinned 9 1 ABCDEFAB 0 "empty""#,
            r#"export-pinned 9 1 abcdefa 0 "empty""#,
            r#"export-pinned 9 1 abcdefab -1 "empty""#,
            r#"export-pinned 9 1 abcdefab 0 "bad\q""#,
            r#"export-pinned 9 1 abcdefab 0 bare"#,
        ] {
            assert_eq!(data(&mut c, &mut f, command),
                "Use export-pinned GEN SIZE CRC INDEX \"PATH\" (eight lowercase hex CRC digits).\n");
        }
        assert_eq!(f.reads, 0);
    }

    #[test]
    fn quoted_paths_round_trip_and_refuse_malformed_syntax() {
        let segment = "\\\"".repeat(16);
        let deepest = vec![segment; 8].join("/");
        assert_eq!(deepest.len(), MAX_PATH_BYTES);
        for path in [" leading and trailing ", r#"a\"b/c"#, deepest.as_str()] {
            let mut encoded = String::new();
            quote_path(path, &mut encoded).unwrap();
            let mut buffer = [0; MAX_PATH_BYTES];
            assert_eq!(decode_path(&encoded, &mut buffer), Some(path));
            assert!("previous export-path ".len() + encoded.len() <= MAX_LINE);
            assert!(encoded.len() + 2 + 20 + " bytes".len() <= MAX_OUTPUT_LINE);
        }
        for invalid in ["", "bare", "\"\"", r#""wrong\n""#, r#""a"b""#, r#""unfinished\"#,
                        "\"non\nprintable\"", "\"ç\""] {
            let mut buffer = [0; MAX_PATH_BYTES];
            assert_eq!(decode_path(invalid, &mut buffer), None, "{invalid:?}");
        }
        let too_large = format!("\"{}\"", "x".repeat(MAX_PATH_BYTES + 1));
        assert_eq!(decode_path(&too_large, &mut [0; MAX_PATH_BYTES]), None);
    }

    #[test]
    fn exact_path_commands_preserve_names_and_cancel_confirmation() {
        let (mut c, mut f) = (console(), fake());
        f.files.push((r#" a"b\c "#, b"exact\n".to_vec()));
        let listed = data(&mut c, &mut f, "paths");
        assert!(listed.contains(r#"" a\"b\\c "  6 bytes"#));
        let shown = data(&mut c, &mut f, r#"SHOW-PATH " a\"b\\c ""#);
        assert_eq!(shown, "exact\n(end of  a\"b\\c , 6 bytes)\n");
        let before = f.reads;
        say(&mut c, "power off");
        assert_eq!(data(&mut c, &mut f, r#"show-path "bad\q""#),
            "Use a quoted path from paths (escape quotes and backslashes).\n");
        assert_eq!(f.reads, before);
        assert_eq!(say(&mut c, "power off").0, Reply::Said);
        assert_eq!(data(&mut c, &mut f, "show my plan.txt").lines().take(3).map(str::len).sum::<usize>(), 150);
    }

    #[test]
    fn files_lists_names_and_sizes_and_the_generation() {
        let (mut c, mut f) = (console(), fake());
        assert_eq!(
            data(&mut c, &mut f, "FILES"),
            "notes  31 bytes\nmy plan.txt  150 bytes\nphoto  4 bytes\nbig  4097 bytes\n\
             empty  0 bytes\n5 files, 4282 bytes, volume generation 9.\n"
        );
        f.files.truncate(1);
        assert!(data(&mut c, &mut f, "files").ends_with("1 file, 31 bytes, volume generation 9.\n"));
        f.files.clear();
        assert_eq!(data(&mut c, &mut f, "files"), "The data partition has no files.\n");
        assert_eq!(data(&mut c, &mut f, "files now"), "Unknown command. Type help to see the commands.\n");
    }

    #[test]
    fn show_prints_plain_text_whole_and_refuses_anything_else() {
        let (mut c, mut f) = (console(), fake());
        assert_eq!(
            data(&mut c, &mut f, "show notes"),
            "Wifi: home\n\nPrinter on floor 2\n(end of notes, 31 bytes)\n"
        );
        // Names may hold spaces; long lines are cut, never dropped.
        let said = data(&mut c, &mut f, "  show   my plan.txt ");
        let x = "x".repeat(SHOW_WIDTH);
        assert_eq!(
            said,
            format!("{x}\n{x}\n{}\n(end of my plan.txt, 150 bytes)\n", "x".repeat(150 - 2 * SHOW_WIDTH))
        );
        assert_eq!(
            data(&mut c, &mut f, "show photo"),
            "photo is not plain text (4 bytes), so it is not shown.\n"
        );
        assert_eq!(
            data(&mut c, &mut f, "show big"),
            "big has 4097 bytes; Recovery shows files of at most 4096 bytes.\n"
        );
        assert_eq!(data(&mut c, &mut f, "show empty"), "(end of empty, 0 bytes)\n");
        assert_eq!(data(&mut c, &mut f, "show nope"), "There is no file named nope.\n");
        assert_eq!(
            data(&mut c, &mut f, "show"),
            "Type show and a file name, for example show notes.\n"
        );
        // Names are matched exactly.
        assert_eq!(data(&mut c, &mut f, "show NOTES"), "There is no file named NOTES.\n");
    }

    #[test]
    fn text_with_control_bytes_or_non_ascii_is_not_shown() {
        for bad in [&b"tab\there"[..], b"cr\r\n", b"bell\x07", "\u{e7}".as_bytes(), b"del\x7f"] {
            let (mut c, mut f) = (console(), fake());
            f.files = vec![("t", bad.to_vec())];
            assert_eq!(
                data(&mut c, &mut f, "show t"),
                format!("t is not plain text ({} bytes), so it is not shown.\n", bad.len()),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn data_errors_are_named_and_a_disk_without_data_says_so() {
        let mut c = console();
        for (error, said) in [
            (FilesError::Io, "The data partition could not be read.\n"),
            (FilesError::NotFormatted, "The data partition holds no WolfFS volume.\n"),
            (
                FilesError::Damaged,
                "The data partition is damaged; Recovery shows nothing from it and changes nothing.\n",
            ),
            (FilesError::NoPartition, "This disk has no WolfOS data partition.\n"),
        ] {
            let mut f = fake();
            f.fail = Some(error);
            assert_eq!(data(&mut c, &mut f, "files"), said);
            assert_eq!(data(&mut c, &mut f, "show notes"), said);
        }
        let mut f = fake();
        f.fail = Some(FilesError::FileDamaged);
        assert_eq!(
            data(&mut c, &mut f, "show notes"),
            "notes does not match its checksum, so it is not shown.\n"
        );
        for line in ["files", "show notes"] {
            let (reply, said) = say(&mut c, line);
            assert_eq!(reply, Reply::Said);
            assert_eq!(said, "This disk has no WolfOS data partition.\n");
        }
    }

    #[test]
    fn check_reads_every_file_and_names_each_one_that_fails() {
        let (mut c, mut f) = (console(), fake());
        assert_eq!(
            data(&mut c, &mut f, "CHECK"),
            "Checked 5 files, 4282 bytes, volume generation 9: all match their checksums.\n"
        );
        // Every file is read, the one too big for show included.
        assert_eq!(f.reads, 5);
        f.damaged = vec![("big", FilesError::FileDamaged), ("my plan.txt", FilesError::Io)];
        assert_eq!(
            data(&mut c, &mut f, "check"),
            "my plan.txt could not be read.\nbig does not match its checksum.\n\
             Checked 5 files, 4282 bytes, volume generation 9: 2 damaged or unreadable. \
             Recovery changed nothing.\n"
        );
        f.files.truncate(1);
        f.damaged.clear();
        assert_eq!(
            data(&mut c, &mut f, "check"),
            "Checked 1 file, 31 bytes, volume generation 9: all match their checksums.\n"
        );
        f.files.clear();
        assert_eq!(data(&mut c, &mut f, "check"), "The data partition has no files.\n");
        assert_eq!(data(&mut c, &mut f, "check notes"), "Unknown command. Type help to see the commands.\n");
    }

    #[test]
    fn check_names_volume_errors_and_a_disk_without_data() {
        let mut c = console();
        for (error, said) in [
            (FilesError::Io, "The data partition could not be read.\n"),
            (FilesError::NoPartition, "This disk has no WolfOS data partition.\n"),
        ] {
            let mut f = fake();
            f.fail = Some(error);
            assert_eq!(data(&mut c, &mut f, "check"), said);
        }
        let (reply, said) = say(&mut c, "check");
        assert_eq!(reply, Reply::Said);
        assert_eq!(said, "This disk has no WolfOS data partition.\n");
    }

    #[test]
    fn data_commands_cancel_a_pending_confirmation_and_never_act() {
        let (mut c, mut f) = (console(), fake());
        say(&mut c, "reboot");
        data(&mut c, &mut f, "files");
        assert_eq!(say(&mut c, "reboot").0, Reply::Said);
        say(&mut c, "power off");
        data(&mut c, &mut f, "show reboot");
        assert_eq!(say(&mut c, "power off").0, Reply::Said);
        let (_, help) = say(&mut c, "help");
        assert!(help.contains("files     list your files") && help.contains("show NAME print"));
        assert!(help.contains("check     check every file against its checksum"));
        say(&mut c, "reboot");
        data(&mut c, &mut f, "check");
        assert_eq!(say(&mut c, "reboot").0, Reply::Said);
    }

    #[test]
    fn nothing_typed_can_start_a_refused_slot() {
        let mut c = console();
        for line in [
            "boot a",
            "boot",
            "start b",
            "confirm a",
            "trust",
            "force",
            "reboot now",
            "power",
            "power off now",
            "retry a",
            "help me",
        ] {
            let (reply, said) = say(&mut c, line);
            assert_eq!(reply, Reply::Said, "{line}");
            assert!(said.starts_with("Unknown command."), "{line}");
        }
        let long = "x".repeat(MAX_LINE + 1);
        let (reply, said) = say(&mut c, &long);
        assert_eq!(reply, Reply::Said);
        assert!(said.starts_with("That line is too long."));
        // A refused line also cancels a pending confirmation.
        say(&mut c, "reboot");
        say(&mut c, "boot a");
        assert_eq!(say(&mut c, "reboot").0, Reply::Said);
    }
}
