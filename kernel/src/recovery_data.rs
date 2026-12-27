//! Recovery's read-only view of the data partition: the WolfFS volume in
//! the boot volume's optional `DATA_TYPE` partition, offered to the
//! Recovery console as `UserFiles`.
//!
//! `Partition` turns the partition's block range into a WolfFS `Disk`:
//! block 0 is the partition's first block, reads past its end fail, and
//! every write or flush is refused and counted, so nothing Recovery does
//! can change the volume, a system slot or the boot record. `DataFiles`
//! mounts the volume afresh for each command, so it always answers from
//! what is on the disk now. The previous-generation view mounts only
//! the distinct older superblock; it never falls back to the current one.
//! `read` reads a file only if it fits
//! `SHOW_MAX`; `check` reads every file against its checksum through
//! `Volume::verify` (ADR-0207) and reports each one that fails.
//!
//! No allocation, no unsafe.

#[cfg(test)]
#[path = "boot_image_check.rs"]
mod boot_image_check;
#[cfg(test)]
#[path = "boot_slots.rs"]
mod boot_slots;
#[cfg(test)]
#[path = "boot_volume.rs"]
mod boot_volume;
#[cfg(test)]
#[path = "recovery.rs"]
mod recovery;
#[cfg(test)]
#[path = "wolffs.rs"]
mod wolffs;

use crate::boot_volume::{BlockDevice, Extent};
use crate::recovery::{part_bounds, CatalogItem, Checked, DataView, ExportInfo, ExportPart, FileInspection, FilesError, InspectionMode, EXPORT_MAX, SHOW_MAX, UserFiles};
use crate::wolffs::{Disk, VolumeOf};
const _: () = assert!(crate::recovery::MAX_PATH_BYTES >= wolffs::PATH_BYTES);
#[cfg(not(test))]
use crate::wolffs;

/// The data partition as a WolfFS disk that cannot be written.
pub struct Partition<'a, D: BlockDevice> {
    dev: &'a mut D,
    extent: Extent,
    /// Blocks read through this partition.
    pub reads: u64,
    /// Writes and flushes refused.
    pub writes_refused: u64,
}

impl<'a, D: BlockDevice> Partition<'a, D> {
    pub fn new(dev: &'a mut D, extent: Extent) -> Self {
        Self {
            dev,
            extent,
            reads: 0,
            writes_refused: 0,
        }
    }
}

impl<D: BlockDevice> Disk for Partition<'_, D> {
    fn block_size(&self) -> usize {
        self.dev.block_size()
    }

    fn blocks(&self) -> u64 {
        self.extent.blocks()
    }

    fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), wolffs::IoError> {
        if lba >= self.extent.blocks() {
            return Err(wolffs::IoError);
        }
        self.reads += 1;
        self.dev
            .read(self.extent.first + lba, block)
            .map_err(|_| wolffs::IoError)
    }

    // The kernel's Recovery build has no WolfFS write path at all; the host
    // tests keep it, so these must refuse.
    #[cfg(test)]
    fn write(&mut self, _lba: u64, _block: &[u8]) -> Result<(), wolffs::IoError> {
        self.writes_refused += 1;
        Err(wolffs::IoError)
    }

    #[cfg(test)]
    fn flush(&mut self) -> Result<(), wolffs::IoError> {
        self.writes_refused += 1;
        Err(wolffs::IoError)
    }
}

const fn volume_error(error: wolffs::Error) -> FilesError {
    match error {
        wolffs::Error::Io => FilesError::Io,
        // Too small or an unsupported block size: no volume can be there.
        wolffs::Error::Geometry | wolffs::Error::NotFormatted => FilesError::NotFormatted,
        _ => FilesError::Damaged,
    }
}

/// As large a directory as the desktop writes (ADR-0440).
pub type DataVolume = VolumeOf<1024>;

/// The files on the data partition, or `NoPartition` if the disk has none.
pub struct DataFiles<'a, D: BlockDevice> {
    /// Where each request mounts the volume: 64 KiB, so not on the stack.
    volume: &'a mut Option<DataVolume>,
    partition: Option<Partition<'a, D>>,
    scratch: [u8; 4096],
    contents: [u8; SHOW_MAX],
}

impl<'a, D: BlockDevice> DataFiles<'a, D> {
    pub fn new(dev: &'a mut D, data: Option<Extent>, volume: &'a mut Option<DataVolume>) -> Self {
        Self {
            volume,
            partition: data.map(|extent| Partition::new(dev, extent)),
            scratch: [0; 4096],
            contents: [0; SHOW_MAX],
        }
    }

    /// (blocks read, writes refused) so far.
    pub fn counts(&self) -> (u64, u64) {
        self.partition
            .as_ref()
            .map_or((0, 0), |p| (p.reads, p.writes_refused))
    }
}

fn mount<'p, 'a, D: BlockDevice>(
    volume: &'p mut Option<DataVolume>,
    partition: &'p mut Option<Partition<'a, D>>,
    scratch: &'p mut [u8; 4096],
    view: DataView,
) -> Result<(&'p DataVolume, &'p mut Partition<'a, D>, &'p mut [u8]), FilesError> {
    let partition = partition.as_mut().ok_or(FilesError::NoPartition)?;
    let size = partition.block_size();
    let scratch = scratch.get_mut(..size).ok_or(FilesError::NotFormatted)?;
    match view {
        DataView::Current => DataVolume::mount_into(volume, partition, scratch).map_err(volume_error)?,
        DataView::Previous => DataVolume::mount_previous_into(volume, partition, scratch).map_err(|error| {
            if error == wolffs::Error::NotFound {
                FilesError::NoPrevious
            } else {
                volume_error(error)
            }
        })?,
    }
    Ok((volume.as_ref().ok_or(FilesError::Damaged)?, partition, scratch))
}

impl<D: BlockDevice> UserFiles for DataFiles<'_, D> {
    fn each_in(&mut self, view: DataView, visit: &mut dyn FnMut(&str, u64)) -> Result<u64, FilesError> {
        let (volume, _, _) = mount(self.volume, &mut self.partition, &mut self.scratch, view)?;
        let mut path = [0u8; wolffs::PATH_BYTES];
        for entry in volume.files() {
            // Each file by its path from the root (ADR-0209), so `show`
            // takes back exactly what `list` prints.
            visit(volume.path(&entry, &mut path).ok_or(FilesError::Damaged)?, entry.size);
        }
        Ok(volume.generation())
    }

    fn catalog_in(&mut self, view: DataView,
        emit: &mut dyn for<'a> FnMut(CatalogItem<'a>)) -> Result<u64, FilesError> {
        let (volume, _, _) = mount(self.volume, &mut self.partition, &mut self.scratch, view)?;
        let generation = volume.generation();
        emit(CatalogItem::Begin(generation));
        let mut path = [0u8; wolffs::PATH_BYTES];
        for entry in volume.files() {
            emit(CatalogItem::File {
                path: volume.path(&entry, &mut path).ok_or(FilesError::Damaged)?,
                size: entry.size, crc: entry.crc,
            });
        }
        Ok(generation)
    }

    fn read_in(&mut self, view: DataView, name: &str) -> Result<(u64, &[u8]), FilesError> {
        let (volume, partition, scratch) = mount(self.volume, &mut self.partition, &mut self.scratch, view)?;
        // `show` takes files only: a directory is no file of that name.
        let size = volume
            .find(name)
            .filter(|entry| !entry.is_dir())
            .ok_or(FilesError::NotFound)?
            .size;
        if size > SHOW_MAX as u64 {
            return Err(FilesError::TooLarge(size));
        }
        let len = volume
            .read(partition, scratch, name, &mut self.contents)
            .map_err(|error| match error {
                wolffs::Error::Corrupt => FilesError::FileDamaged,
                other => volume_error(other),
            })?;
        Ok((volume.generation(), &self.contents[..len]))
    }

    fn inspect_in(&mut self, view: DataView, name: &str, mode: InspectionMode) -> Result<FileInspection, FilesError> {
        let (volume, partition, scratch) = mount(self.volume, &mut self.partition, &mut self.scratch, view)?;
        let entry = volume.find(name).filter(|e| !e.is_dir()).ok_or(FilesError::NotFound)?;
        let observed_crc = match mode {
            InspectionMode::Metadata => None,
            InspectionMode::Verify => {
                let (measured, crc) = volume.measure_file(partition, scratch, name).map_err(volume_error)?;
                if measured != entry { return Err(FilesError::Damaged); }
                Some(crc)
            }
        };
        Ok(FileInspection {
            info: ExportInfo { generation: volume.generation(), size: entry.size, crc: entry.crc },
            observed_crc,
        })
    }

    fn export_in(&mut self, view: DataView, name: &str,
        emit: &mut dyn for<'a> FnMut(ExportPart<'a>)) -> Result<ExportInfo, FilesError> {
        let (volume, partition, scratch) = mount(self.volume, &mut self.partition, &mut self.scratch, view)?;
        let entry = volume.find(name).filter(|e| !e.is_dir()).ok_or(FilesError::NotFound)?;
        if entry.size > EXPORT_MAX { return Err(FilesError::TooLarge(entry.size)); }
        let info = ExportInfo { generation: volume.generation(), size: entry.size, crc: entry.crc };
        emit(ExportPart::Begin(info));
        volume.stream_checked(partition, scratch, name, EXPORT_MAX, |offset, bytes| {
            emit(ExportPart::Data { offset, bytes });
        }).map_err(|error| match error {
            wolffs::Error::Corrupt => FilesError::FileDamaged,
            other => volume_error(other),
        })?;
        Ok(info)
    }

    fn export_part_in(&mut self, view: DataView, name: &str, index: u64, expected: Option<ExportInfo>,
        emit: &mut dyn for<'a> FnMut(ExportPart<'a>)) -> Result<(ExportInfo, u32), FilesError> {
        let (volume, partition, scratch) = mount(self.volume, &mut self.partition, &mut self.scratch, view)?;
        let entry = volume.find(name).filter(|e| !e.is_dir()).ok_or(FilesError::NotFound)?;
        let info = ExportInfo { generation: volume.generation(), size: entry.size, crc: entry.crc };
        if expected.is_some_and(|pin| pin != info) { return Err(FilesError::IdentityChanged); }
        let (offset, length) = part_bounds(entry.size, index).ok_or(FilesError::PartOutOfRange)?;
        // Empty files have no payload blocks. Verify the committed empty CRC
        // before minting any frame and retain the exact path in the protocol.
        if length == 0 {
            let (_, observed) = volume.measure_file(partition, scratch, name).map_err(volume_error)?;
            if observed != info.crc || observed != 0 { return Err(FilesError::FileDamaged); }
            emit(ExportPart::Begin(info));
            return Ok((info, observed));
        }
        emit(ExportPart::Begin(info));
        let crc = volume.stream_region(partition, scratch, name, offset, length, |at, bytes| {
            emit(ExportPart::Data { offset: at, bytes });
        }).map_err(volume_error)?;
        Ok((info, crc))
    }

    fn check_in(&mut self, view: DataView, bad: &mut dyn FnMut(&str, FilesError)) -> Result<Checked, FilesError> {
        let (volume, partition, scratch) = mount(self.volume, &mut self.partition, &mut self.scratch, view)?;
        let verified = volume
            .verify(partition, scratch, |entry, error| {
                let mut path = [0u8; wolffs::PATH_BYTES];
                bad(
                    volume.path(entry, &mut path).unwrap_or(entry.name()),
                    if error == wolffs::Error::Corrupt {
                        FilesError::FileDamaged
                    } else {
                        FilesError::Io
                    },
                );
            })
            .map_err(volume_error)?;
        Ok(Checked {
            files: verified.files,
            bytes: verified.bytes,
            bad: verified.bad,
            generation: volume.generation(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wolffs::Volume;

    fn open<D: BlockDevice>(dev: &mut D, data: Option<Extent>) -> DataFiles<'_, D> {
        DataFiles::new(dev, data, Box::leak(Box::new(None)))
    }
    use crate::boot_slots::Refusal;
    use crate::boot_volume::IoError;
    use crate::recovery::{Cause, Console, Reply};
    use core::fmt::{self, Write};

    struct Mem {
        bytes: Vec<u8>,
        size: usize,
        fail_read: Option<u64>,
        reads: Vec<u64>,
    }

    impl Mem {
        fn new(size: usize, blocks: u64) -> Self {
            Self {
                bytes: vec![0xa5; size * blocks as usize],
                size,
                fail_read: None,
                reads: Vec::new(),
            }
        }
    }

    impl BlockDevice for Mem {
        fn block_size(&self) -> usize {
            self.size
        }

        fn blocks(&self) -> u64 {
            (self.bytes.len() / self.size) as u64
        }

        fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> {
            if self.fail_read == Some(lba) || lba >= self.blocks() {
                return Err(IoError);
            }
            self.reads.push(lba);
            let at = lba as usize * self.size;
            block.copy_from_slice(&self.bytes[at..at + self.size]);
            Ok(())
        }

        fn write(&mut self, _: u64, _: &[u8]) -> Result<(), IoError> {
            panic!("Recovery must never write");
        }
        fn flush(&mut self) -> Result<(), IoError> {
            panic!("Recovery must never flush");
        }
    }

    /// The test's own writable view, used only to lay out a volume.
    struct Setup<'a>(&'a mut Mem, Extent);

    impl Disk for Setup<'_> {
        fn block_size(&self) -> usize {
            self.0.size
        }

        fn blocks(&self) -> u64 {
            self.1.blocks()
        }

        fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), wolffs::IoError> {
            let at = (self.1.first + lba) as usize * self.0.size;
            block.copy_from_slice(&self.0.bytes[at..at + self.0.size]);
            Ok(())
        }

        fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), wolffs::IoError> {
            assert!(lba < self.1.blocks());
            let at = (self.1.first + lba) as usize * self.0.size;
            self.0.bytes[at..at + self.0.size].copy_from_slice(block);
            Ok(())
        }

        fn flush(&mut self) -> Result<(), wolffs::IoError> {
            Ok(())
        }
    }

    const DATA: Extent = Extent {
        first: 100,
        last: 179,
    };

    fn volume(size: usize, files: &[(&str, &[u8])]) -> Mem {
        let mut mem = Mem::new(size, 200);
        let mut scratch = vec![0u8; size];
        let mut setup = Setup(&mut mem, DATA);
        wolffs::format(&mut setup, &mut scratch).unwrap();
        let mut volume = Volume::mount(&mut setup, &mut scratch).unwrap();
        for (name, bytes) in files {
            volume.write(&mut setup, &mut scratch, name, bytes).unwrap();
        }
        mem
    }

    fn notes() -> Vec<(&'static str, Vec<u8>)> {
        vec![
            ("notes", b"Wifi: home\nPrinter on floor 2\n".to_vec()),
            ("big", vec![b'a'; SHOW_MAX + 1]),
            ("exact", vec![b'b'; SHOW_MAX]),
        ]
    }

    fn written(size: usize) -> Mem {
        let files = notes();
        let refs: Vec<(&str, &[u8])> = files.iter().map(|(n, b)| (*n, b.as_slice())).collect();
        volume(size, &refs)
    }

    fn listed(files: &mut impl UserFiles) -> Result<(Vec<(String, u64)>, u64), FilesError> {
        let mut seen = Vec::new();
        let generation = files.each(&mut |name, size| seen.push((name.to_string(), size)))?;
        Ok((seen, generation))
    }

    #[test]
    fn lists_and_reads_the_volume_inside_the_partition_only() {
        for size in [512, 4096] {
            let mut mem = written(size);
            let before = mem.bytes.clone();
            let mut files = open(&mut mem, Some(DATA));
            let (seen, generation) = listed(&mut files).unwrap();
            assert_eq!(
                seen,
                vec![
                    ("notes".to_string(), 30),
                    ("big".to_string(), SHOW_MAX as u64 + 1),
                    ("exact".to_string(), SHOW_MAX as u64)
                ]
            );
            // format is generation 1, then one commit per file.
            assert_eq!(generation, 4);
            assert_eq!(files.read("notes").unwrap(), b"Wifi: home\nPrinter on floor 2\n");
            assert_eq!(files.read("exact").unwrap(), vec![b'b'; SHOW_MAX].as_slice());
            assert_eq!(files.read("big"), Err(FilesError::TooLarge(SHOW_MAX as u64 + 1)));
            assert_eq!(files.read("nope"), Err(FilesError::NotFound));
            let (reads, refused) = files.counts();
            assert_eq!(refused, 0);
            drop(files);
            assert_eq!(mem.reads.len() as u64, reads);
            assert!(mem.reads.iter().all(|lba| (DATA.first..=DATA.last).contains(lba)));
            assert_eq!(mem.bytes, before);
        }
    }

    #[test]
    fn a_volume_with_more_than_128_files_is_listed_and_read_whole() {
        const LONG_DATA: Extent = Extent { first: 100, last: 1099 };
        let mut mem = Mem::new(512, 1200);
        let mut scratch = [0u8; 512];
        let mut setup = Setup(&mut mem, LONG_DATA);
        wolffs::format(&mut setup, &mut scratch).unwrap();
        let mut volume = Box::new(DataVolume::mount(&mut setup, &mut scratch).unwrap());
        for i in 0..200u32 {
            volume.write(&mut setup, &mut scratch, &format!("file-{i}"), &i.to_le_bytes()).unwrap();
        }
        // Sealing a longer directory takes commits of its own.
        let written = volume.generation();
        let before = mem.bytes.clone();
        let mut files = open(&mut mem, Some(LONG_DATA));
        let (seen, generation) = listed(&mut files).unwrap();
        assert_eq!((seen.len(), generation), (200, written));
        assert!((0..200).all(|i| seen.contains(&(format!("file-{i}"), 4))));
        assert_eq!(files.read("file-199").unwrap(), 199u32.to_le_bytes());
        assert_eq!(files.counts().1, 0);
        drop(files);
        assert_eq!(mem.bytes, before);
    }

    #[test]
    fn the_partition_refuses_every_write_and_reads_past_its_end() {
        let mut mem = written(512);
        let before = mem.bytes.clone();
        let mut partition = Partition::new(&mut mem, DATA);
        let mut block = [0u8; 512];
        assert_eq!(Disk::blocks(&partition), 80);
        assert_eq!(partition.write(0, &block), Err(wolffs::IoError));
        assert_eq!(partition.flush(), Err(wolffs::IoError));
        assert_eq!(partition.writes_refused, 2);
        assert_eq!(Disk::read(&mut partition, 80, &mut block), Err(wolffs::IoError));
        assert_eq!(Disk::read(&mut partition, 79, &mut block), Ok(()));
        // A change through the WolfFS API fails before anything reaches the disk.
        let mut scratch = [0u8; 512];
        let mut volume = Volume::mount(&mut partition, &mut scratch).unwrap();
        assert!(volume.write(&mut partition, &mut scratch, "new", b"x").is_err());
        assert!(volume.remove(&mut partition, &mut scratch, "notes").is_err());
        assert!(partition.writes_refused > 2);
        drop(partition);
        assert_eq!(mem.bytes, before);
    }

    #[test]
    fn missing_unformatted_damaged_and_unreadable_are_told_apart() {
        let mut mem = written(512);
        assert_eq!(
            listed(&mut open(&mut mem, None)),
            Err(FilesError::NoPartition)
        );
        // A partition too small for any volume, and one never formatted.
        let tiny = Extent { first: 190, last: 192 };
        assert_eq!(
            listed(&mut open(&mut mem, Some(tiny))),
            Err(FilesError::NotFormatted)
        );
        let blank = Extent { first: 20, last: 99 };
        assert_eq!(
            listed(&mut open(&mut mem, Some(blank))),
            Err(FilesError::NotFormatted)
        );
        // A read error on the directory.
        let mut failing = written(512);
        let mut scratch = [0u8; 512];
        let mut probe = Partition::new(&mut failing, DATA);
        let _ = Volume::mount(&mut probe, &mut scratch).unwrap();
        drop(probe);
        let directory = *failing.reads.last().unwrap();
        failing.fail_read = Some(directory);
        assert_eq!(listed(&mut open(&mut failing, Some(DATA))), Err(FilesError::Io));
        // A changed directory byte: the volume is damaged.
        let mut damaged = written(512);
        damaged.bytes[directory as usize * 512 + 3] ^= 1;
        assert_eq!(listed(&mut open(&mut damaged, Some(DATA))), Err(FilesError::Damaged));
        assert_eq!(open(&mut damaged, Some(DATA)).read("notes"), Err(FilesError::Damaged));
    }

    #[test]
    fn a_changed_file_byte_is_reported_for_that_file_only() {
        let mut mem = written(512);
        let first = {
            let mut scratch = [0u8; 512];
            let mut partition = Partition::new(&mut mem, DATA);
            let volume = Volume::mount(&mut partition, &mut scratch).unwrap();
            volume.find("notes").unwrap().first
        };
        mem.bytes[(DATA.first + first) as usize * 512] ^= 0x20;
        let mut files = open(&mut mem, Some(DATA));
        assert_eq!(files.read("notes"), Err(FilesError::FileDamaged));
        assert_eq!(listed(&mut files).unwrap().0.len(), 3);
        assert_eq!(files.read("exact").unwrap().len(), SHOW_MAX);
    }

    fn first_block(mem: &mut Mem, name: &str) -> u64 {
        let mut scratch = vec![0u8; mem.size];
        let mut partition = Partition::new(mem, DATA);
        let volume = Volume::mount(&mut partition, &mut scratch).unwrap();
        DATA.first + volume.find(name).unwrap().first
    }

    fn checked(files: &mut impl UserFiles) -> (Result<Checked, FilesError>, Vec<(String, FilesError)>) {
        let mut bad = Vec::new();
        let result = files.check(&mut |name, error| bad.push((name.to_string(), error)));
        (result, bad)
    }

    #[test]
    fn check_reads_every_file_whatever_its_size_and_writes_nothing() {
        for size in [512, 4096] {
            let mut mem = written(size);
            let before = mem.bytes.clone();
            let mut files = open(&mut mem, Some(DATA));
            let (result, bad) = checked(&mut files);
            assert_eq!(
                result,
                Ok(Checked {
                    files: 3,
                    bytes: 30 + SHOW_MAX as u64 + 1 + SHOW_MAX as u64,
                    bad: 0,
                    generation: 4,
                })
            );
            assert!(bad.is_empty());
            assert_eq!(files.counts().1, 0);
            drop(files);
            // The file too big for show was read too.
            let big = first_block(&mut mem, "big");
            assert!(mem.reads.contains(&big));
            assert!(mem.reads.iter().all(|lba| (DATA.first..=DATA.last).contains(lba)));
            assert_eq!(mem.bytes, before);
        }
        // The generation is the volume's own: format, then one commit.
        let mut one = volume(512, &[("only", b"x")]);
        assert_eq!(
            checked(&mut open(&mut one, Some(DATA))).0,
            Ok(Checked { files: 1, bytes: 1, bad: 0, generation: 2 })
        );
    }

    #[test]
    fn check_names_each_damaged_or_unreadable_file_and_goes_on() {
        let mut mem = written(512);
        let big = first_block(&mut mem, "big");
        let exact = first_block(&mut mem, "exact");
        mem.bytes[big as usize * 512 + 7] ^= 1;
        mem.fail_read = Some(exact);
        let before = mem.bytes.clone();
        let mut files = open(&mut mem, Some(DATA));
        let (result, bad) = checked(&mut files);
        assert_eq!(result.unwrap().bad, 2);
        assert_eq!(
            bad,
            vec![("big".to_string(), FilesError::FileDamaged), ("exact".to_string(), FilesError::Io)]
        );
        assert_eq!(files.counts().1, 0);
        drop(files);
        assert_eq!(mem.bytes, before);
    }

    #[test]
    fn check_tells_a_missing_blank_or_damaged_volume_apart() {
        let mut mem = written(512);
        assert_eq!(checked(&mut open(&mut mem, None)).0, Err(FilesError::NoPartition));
        let blank = Extent { first: 20, last: 99 };
        assert_eq!(checked(&mut open(&mut mem, Some(blank))).0, Err(FilesError::NotFormatted));
        let directory = {
            let mut scratch = [0u8; 512];
            let mut probe = Partition::new(&mut mem, DATA);
            let _ = Volume::mount(&mut probe, &mut scratch).unwrap();
            drop(probe);
            *mem.reads.last().unwrap()
        };
        mem.bytes[directory as usize * 512 + 3] ^= 1;
        let (result, bad) = checked(&mut open(&mut mem, Some(DATA)));
        assert_eq!(result, Err(FilesError::Damaged));
        assert!(bad.is_empty());
    }

    struct Text(String);

    impl Write for Text {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            self.0.push_str(s);
            Ok(())
        }
    }

    #[test]
    fn the_console_reads_the_partition_and_never_acts_on_it() {
        let mut mem = written(512);
        let before = mem.bytes.clone();
        let mut files = open(&mut mem, Some(DATA));
        let mut console = Console::new(
            Cause::Slots {
                refusals: [Refusal::ImageRejected; 2],
                unread: [None, None],
            },
            0,
        );
        let mut said = Text(String::new());
        for line in ["files", "show notes", "show big", "show nope", "check"] {
            let reply = console.handle_with(line, &mut said, Some(&mut files)).unwrap();
            assert_eq!(reply, Reply::Said);
        }
        assert_eq!(
            said.0,
            "notes  30 bytes\nbig  4097 bytes\nexact  4096 bytes\n\
             3 files, 8223 bytes, volume generation 4.\n\
             Wifi: home\nPrinter on floor 2\n(end of notes, 30 bytes)\n\
             big has 4097 bytes; Recovery shows files of at most 4096 bytes.\n\
             There is no file named nope.\n\
             Checked 3 files, 8223 bytes, volume generation 4: all match their checksums.\n"
        );
        assert_eq!(files.counts().1, 0);
        drop(files);
        assert_eq!(mem.bytes, before);
    }

    #[test]
    fn previous_view_works_after_newest_directory_damage_and_never_mutates() {
        for size in [512, 4096] {
            // Generation 2 contains old notes. Generation 3 replaces them.
            let mut mem = volume(size, &[("notes", b"old notes\n")]);
            let old_block = first_block(&mut mem, "notes");
            let mut scratch = vec![0u8; size];
            {
                let mut setup = Setup(&mut mem, DATA);
                let mut volume = Volume::mount(&mut setup, &mut scratch).unwrap();
                volume.write(&mut setup, &mut scratch, "notes", b"new notes\n").unwrap();
            }
            let newest_dir = {
                let mut probe = Partition::new(&mut mem, DATA);
                assert_eq!(Volume::mount(&mut probe, &mut scratch).unwrap().generation(), 3);
                drop(probe);
                *mem.reads.last().unwrap()
            };
            let mut console = Console::new(Cause::Slots {
                refusals: [Refusal::ImageRejected; 2], unread: [None, None],
            }, 0);
            let before = mem.bytes.clone();
            {
                let mut files = open(&mut mem, Some(DATA));
                assert_eq!(files.read_in(DataView::Previous, "notes").unwrap(), (2, &b"old notes\n"[..]));
                assert_eq!(files.read("notes").unwrap(), b"new notes\n");
                assert_eq!(files.counts().1, 0);
            }
            assert_eq!(mem.bytes, before);
            mem.bytes[newest_dir as usize * size + 3] ^= 1;
            let damaged = mem.bytes.clone();
            {
                let mut files = open(&mut mem, Some(DATA));
                assert_eq!(files.read("notes"), Err(FilesError::Damaged));
                let mut out = Text(String::new());
                for line in ["previous files", "previous show notes", "previous check", "files"] {
                    assert_eq!(console.handle_with(line, &mut out, Some(&mut files)).unwrap(), Reply::Said);
                }
                assert!(out.0.contains("1 file, 10 bytes, volume generation 2."));
                assert!(out.0.contains("Previous volume generation 2 (read-only).\nold notes\n"));
                assert!(out.0.contains("Checked 1 file, 10 bytes, volume generation 2: all match their checksums."));
                assert!(out.0.ends_with("The data partition is damaged; Recovery shows nothing from it and changes nothing.\n"));
                assert_eq!(files.counts().1, 0);
            }
            assert_eq!(mem.bytes, damaged);
            mem.bytes[old_block as usize * size] ^= 1;
            let corrupted_old = mem.bytes.clone();
            {
                let mut files = open(&mut mem, Some(DATA));
                assert_eq!(files.read_in(DataView::Previous, "notes"), Err(FilesError::FileDamaged));
                let mut bad = Vec::new();
                let report = files.check_in(DataView::Previous, &mut |name, error| {
                    bad.push((name.to_string(), error));
                }).unwrap();
                assert_eq!((report.generation, report.bad), (2, 1));
                assert_eq!(bad, [("notes".to_string(), FilesError::FileDamaged)]);
                assert_eq!(files.counts().1, 0);
            }
            assert_eq!(mem.bytes, corrupted_old);
            assert!(mem.reads.iter().all(|lba| (DATA.first..=DATA.last).contains(lba)));
        }
    }

    #[test]
    fn previous_view_needs_two_distinct_valid_superblocks() {
        let mut mem = volume(512, &[("notes", b"x")]);
        // Either invalid superblock leaves only one valid generation;
        // never silently return that one as "previous".
        for slot in 0..2 {
            let index = (DATA.first as usize + slot) * 512 + 9;
            mem.bytes[index] ^= 1;
            {
                let mut files = open(&mut mem, Some(DATA));
                assert_eq!(
                    files.each_in(DataView::Previous, &mut |_, _| panic!("no previous view")),
                    Err(FilesError::NoPrevious)
                );
                assert_eq!(files.read_in(DataView::Previous, "notes"), Err(FilesError::NoPrevious));
                assert_eq!(files.check_in(DataView::Previous, &mut |_, _| {}), Err(FilesError::NoPrevious));
                assert!(files.each(&mut |_, _| {}).is_ok());
                assert_eq!(files.counts().1, 0);
            }
            mem.bytes[index] ^= 1;
        }
    }

    #[test]
    fn binary_export_is_bounded_read_only_and_distinguishes_previous() {
        for size in [512, 4096] {
            let payload: Vec<u8> = (0..5000).map(|i| (i * 7) as u8).collect();
            let mut mem = volume(size, &[("binary", payload.as_slice()), ("new", b"new")]);
            let before = mem.bytes.clone();
            let mut files = open(&mut mem, Some(DATA));
            for view in [DataView::Current, DataView::Previous] {
                let mut data = Vec::new();
                let mut header = None;
                let info = files.export_in(view, "binary", &mut |part| match part {
                    ExportPart::Begin(meta) => { assert!(header.replace(meta).is_none()); }
                    ExportPart::Data { offset, bytes } => {
                        assert!(header.is_some());
                        assert_eq!(offset, data.len() as u64);
                        data.extend_from_slice(bytes);
                    }
                }).unwrap();
                assert_eq!(Some(info), header);
                assert_eq!(info.generation, if view == DataView::Current { 3 } else { 2 });
                assert_eq!(info.crc, wolffs::crc32(&payload));
                assert_eq!(data, payload);
            }
            assert_eq!(files.export_in(DataView::Previous, "new", &mut |_| panic!("missing file")),
                Err(FilesError::NotFound));
            assert_eq!(files.counts().1, 0);
            drop(files);
            assert_eq!(mem.bytes, before);
            let block = first_block(&mut mem, "binary");
            mem.bytes[block as usize * size] ^= 1;
            let mut files = open(&mut mem, Some(DATA));
            let mut chunks = 0;
            assert_eq!(files.export_in(DataView::Current, "binary", &mut |part| {
                if let ExportPart::Data { .. } = part { chunks += 1; }
            }), Err(FilesError::FileDamaged));
            assert_eq!(chunks, 0);
            let mut console = Console::new(Cause::Slots { refusals: [Refusal::ImageRejected; 2],
                unread: [None, None] }, 0);
            let mut out = Text(String::new());
            assert_eq!(console.handle_with("export binary", &mut out, Some(&mut files)).unwrap(), Reply::Said);
            assert!(out.0.contains("WOLF_EXPORT_ABORT"));
            assert!(!out.0.contains("WOLF_EXPORT_DATA"));
            assert!(!out.0.contains("WOLF_EXPORT_END"));
            assert_eq!(files.counts().1, 0);
        }
    }

    #[test]
    fn oversized_export_never_emits_a_frame() {
        let data = vec![0x8a; EXPORT_MAX as usize + 1];
        let mut mem = volume(4096, &[("oversized", data.as_slice())]);
        let mut files = open(&mut mem, Some(DATA));
        assert_eq!(files.export_in(DataView::Current, "oversized", &mut |_| panic!("oversized frame")),
            Err(FilesError::TooLarge(EXPORT_MAX + 1)));
        assert_eq!(files.counts(), (3, 0));
    }

    #[test]
    fn catalog_is_metadata_only_and_generation_bound() {
        for size in [512, 4096] {
            let mut mem = volume(size, &[("old", b"known"), ("empty", b"")]);
            let mut scratch = vec![0u8; size];
            let mut setup = Setup(&mut mem, DATA);
            let mut vol = Volume::mount(&mut setup, &mut scratch).unwrap();
            let previous = vol.generation();
            vol.write(&mut setup, &mut scratch, "new", b"current").unwrap();
            let current = vol.generation();
            let first = DATA.first + vol.find("old").unwrap().first;
            mem.fail_read = Some(first);
            let before = mem.bytes.clone();
            let mut files = open(&mut mem, Some(DATA));
            for (view, expected) in [(DataView::Current, current), (DataView::Previous, previous)] {
                let reads = files.counts().0;
                let mut seen = Vec::new();
                let mut header = None;
                let done = files.catalog_in(view, &mut |item| match item {
                    CatalogItem::Begin(committed_generation) => { assert!(header.replace(committed_generation).is_none()); }
                    CatalogItem::File { path, size, crc } => {
                        assert_eq!(header, Some(expected));
                        seen.push((path.to_string(), size, crc));
                    }
                }).unwrap();
                assert_eq!(done, expected);
                assert!(seen.contains(&("old".to_string(), 5, wolffs::crc32(b"known"))));
                assert!(seen.contains(&("empty".to_string(), 0, 0)));
                assert_eq!(seen.iter().any(|row| row.0 == "new"), view == DataView::Current);
                assert_eq!(files.counts().0 - reads, 3);
                assert_eq!(files.counts().1, 0);
            }
            drop(files);
            assert_eq!(mem.bytes, before);
        }
    }

    #[test]
    fn targeted_inspection_selects_one_generation_and_never_reads_unrelated_file() {
        for size in [512, 4096] {
            let old: Vec<u8> = (0..70003).map(|n| (n * 19) as u8).collect();
            let new: &[u8] = b"new data";
            let extent = Extent { first: 100, last: 399 };
            let mut mem = Mem::new(size, 400);
            let mut scratch = vec![0u8; size];
            let mut setup = Setup(&mut mem, extent);
            wolffs::format(&mut setup, &mut scratch).unwrap();
            let mut volume = Volume::mount(&mut setup, &mut scratch).unwrap();
            volume.write(&mut setup, &mut scratch, "other", b"unrelated").unwrap();
            volume.write(&mut setup, &mut scratch, "empty", b"").unwrap();
            volume.mkdir(&mut setup, &mut scratch, "dir").unwrap();
            volume.write(&mut setup, &mut scratch, "dir/file", &old).unwrap();
            let previous = volume.generation();
            volume.write(&mut setup, &mut scratch, "dir/file", new).unwrap();
            let current = volume.generation();
            let first_new = extent.first + volume.find("dir/file").unwrap().first;
            let first_other = extent.first + volume.find("other").unwrap().first;
            let before = mem.bytes.clone();
            // The verify operation must not touch this other payload.
            mem.fail_read = Some(first_other);
            let mut files = open(&mut mem, Some(extent));
            for (view, generation, data) in [(DataView::Current, current, new),
                                             (DataView::Previous, previous, old.as_slice())] {
                let reads = files.counts().0;
                let info = files.inspect_in(view, "dir/file", InspectionMode::Metadata).unwrap();
                assert_eq!(info.info, ExportInfo { generation, size: data.len() as u64, crc: wolffs::crc32(data) });
                assert_eq!(info.observed_crc, None);
                assert_eq!(files.counts().0 - reads, 3);
                let reads = files.counts().0;
                let verified = files.inspect_in(view, "dir/file", InspectionMode::Verify).unwrap();
                assert_eq!(verified.info, info.info);
                assert_eq!(verified.observed_crc, Some(info.info.crc));
                assert_eq!(files.counts().0 - reads, 3 + (data.len() as u64).div_ceil(size as u64));
                assert_eq!(files.inspect_in(view, "dir", InspectionMode::Verify), Err(FilesError::NotFound));
                let reads = files.counts().0;
                let empty = files.inspect_in(view, "empty", InspectionMode::Verify).unwrap();
                assert_eq!(empty.info, ExportInfo { generation, size: 0, crc: 0 });
                assert_eq!(empty.observed_crc, Some(0));
                assert_eq!(files.counts().0 - reads, 3);
            }
            assert_eq!(files.counts().1, 0);
            drop(files);
            assert_eq!(mem.bytes, before);

            // Corrupt only the newest COW file: the previous one still agrees.
            mem.bytes[first_new as usize * size] ^= 1;
            let corrupted = mem.bytes.clone();
            let mut files = open(&mut mem, Some(extent));
            let reads = files.counts().0;
            let details = files.inspect_in(DataView::Current, "dir/file", InspectionMode::Metadata).unwrap();
            assert_eq!(details.observed_crc, None);
            assert_eq!(details.info.crc, wolffs::crc32(new));
            assert_eq!(files.counts().0 - reads, 3);
            let details = files.inspect_in(DataView::Current, "dir/file", InspectionMode::Verify).unwrap();
            assert_ne!(details.observed_crc, Some(details.info.crc));
            assert!(details.observed_crc.is_some());
            let verified = files.inspect_in(DataView::Previous, "dir/file", InspectionMode::Verify).unwrap();
            assert_eq!(verified.observed_crc, Some(wolffs::crc32(&old)));
            assert_eq!(files.counts().1, 0);
            drop(files);
            assert_eq!(mem.bytes, corrupted);

            // A read failure is never reported as a successful verification.
            mem.fail_read = Some(first_new);
            let mut files = open(&mut mem, Some(extent));
            assert_eq!(files.inspect_in(DataView::Current, "dir/file", InspectionMode::Verify), Err(FilesError::Io));
            assert_eq!(files.inspect_in(DataView::Current, "dir/file", InspectionMode::Metadata).unwrap().observed_crc, None);
            assert_eq!(files.counts().1, 0);
        }
    }

    #[test]
    fn pinned_parts_check_the_selected_mount_before_emitting_or_reading_payload() {
        for size in [512, 4096] {
            let mut mem = volume(size, &[("old", b"known"), ("empty", b"")]);
            let mut scratch = vec![0u8; size];
            let mut setup = Setup(&mut mem, DATA);
            let mut vol = Volume::mount(&mut setup, &mut scratch).unwrap();
            let previous = vol.generation();
            vol.write(&mut setup, &mut scratch, "new", b"current").unwrap();
            let current = vol.generation();
            let first = DATA.first + vol.find("old").unwrap().first;
            // A correct pin of "old" would hit this deliberately unreadable
            // payload block. A stale pin may do only metadata reads.
            mem.fail_read = Some(first);
            let before = mem.bytes.clone();
            let mut files = open(&mut mem, Some(DATA));
            let mut console = Console::new(Cause::Slots { refusals: [Refusal::ImageRejected; 2],
                unread: [None, None] }, 0);
            for (view, generation) in [(DataView::Current, current), (DataView::Previous, previous)] {
                let exact = ExportInfo { generation, size: 5, crc: wolffs::crc32(b"known") };
                for pin in [
                    ExportInfo { generation: generation + 1, ..exact },
                    ExportInfo { size: 6, ..exact },
                    ExportInfo { crc: exact.crc ^ 1, ..exact },
                ] {
                    let reads = files.counts().0;
                    assert_eq!(files.export_part_in(view, "old", 0, Some(pin),
                        &mut |_| panic!("stale pin emitted a frame")), Err(FilesError::IdentityChanged));
                    assert_eq!(files.counts().0 - reads, 3);
                }
                let mut header = false;
                assert_eq!(files.export_part_in(view, "old", 0, Some(exact), &mut |part| match part {
                    ExportPart::Begin(info) => { assert_eq!(info, exact); header = true; }
                    ExportPart::Data { .. } => panic!("unreadable block emitted data"),
                }), Err(FilesError::Io));
                assert!(header);

                let prefix = if view == DataView::Previous { "previous " } else { "" };
                let mut out = Text(String::new());
                let reads = files.counts().0;
                let command = format!("{prefix}export-pinned {generation} 0 00000000 0 \"empty\"");
                assert_eq!(console.handle_with(&command, &mut out, Some(&mut files)).unwrap(), Reply::Said);
                assert!(out.0.contains(&format!("generation={generation} size=0 crc=00000000 part=0 offset=0 length=0")));
                assert!(out.0.contains("WOLF_PART_PATH hex=656d707479\n"));
                assert!(out.0.contains("WOLF_PART_END part=0 end=0 crc=00000000\n"));
                assert!(!out.0.contains("WOLF_PART_DATA"));
                assert_eq!(files.counts().0 - reads, 3);
                let pin = ExportInfo { generation, size: 0, crc: 0 };
                assert_eq!(files.export_part_in(view, "empty", 1, Some(pin),
                    &mut |_| panic!("extra empty part")), Err(FilesError::PartOutOfRange));
                let reads = files.counts().0;
                out.0.clear();
                let command = format!("{prefix}export-pinned {} 0 00000000 0 \"empty\"", generation + 1);
                assert_eq!(console.handle_with(&command, &mut out, Some(&mut files)).unwrap(), Reply::Said);
                assert!(out.0.contains("Pinned file metadata differs; no export started."));
                assert!(!out.0.contains("WOLF_PART_"));
                assert_eq!(files.counts().0 - reads, 3);
            }
            assert_eq!(files.counts().1, 0);
            drop(files);
            assert_eq!(mem.bytes, before);
        }
    }

    #[test]
    fn parts_read_only_requested_blocks_for_large_file_and_preserve_generation() {
        for size in [512, 4096] {
            let data: Vec<u8> = (0..70003).map(|n| (n * 13) as u8).collect();
            let extent = Extent { first: 100, last: 399 };
            let mut mem = Mem::new(size, 400);
            let mut scratch = vec![0u8; size];
            let mut setup = Setup(&mut mem, extent);
            wolffs::format(&mut setup, &mut scratch).unwrap();
            let mut volume = Volume::mount(&mut setup, &mut scratch).unwrap();
            volume.write(&mut setup, &mut scratch, "large", &data).unwrap();
            let prior = volume.generation();
            volume.write(&mut setup, &mut scratch, "new", b"new").unwrap();
            let current = volume.generation();
            let before = mem.bytes.clone();
            let mut files = open(&mut mem, Some(extent));
            for (view, generation) in [(DataView::Current, current), (DataView::Previous, prior)] {
                let mut whole = Vec::new();
                for index in [0, 1] {
                    let (offset, len) = part_bounds(data.len() as u64, index).unwrap();
                    let reads = files.counts().0;
                    let mut header = None;
                    let (info, crc) = files.export_part_in(view, "large", index, None, &mut |part| match part {
                        ExportPart::Begin(meta) => { assert!(header.replace(meta).is_none()); }
                        ExportPart::Data { offset, bytes } => {
                            assert_eq!(offset, whole.len() as u64);
                            whole.extend_from_slice(bytes);
                        }
                    }).unwrap();
                    assert_eq!(header, Some(info));
                    assert_eq!(info.generation, generation);
                    assert_eq!(info.size, data.len() as u64);
                    assert_eq!(info.crc, wolffs::crc32(&data));
                    assert_eq!(crc, wolffs::crc32(&data[offset as usize..(offset + len) as usize]));
                    assert_eq!(files.counts().0 - reads, 3 + (len + size as u64 - 1) / size as u64);
                }
                assert_eq!(whole, data);
                assert_eq!(files.export_part_in(view, "large", 2, None, &mut |_| panic!("out of bounds")),
                    Err(FilesError::PartOutOfRange));
            }
            assert_eq!(files.export_part_in(DataView::Previous, "new", 0, None, &mut |_| panic!("no fallback")),
                Err(FilesError::NotFound));
            assert_eq!(files.counts().1, 0);
            drop(files);
            assert_eq!(mem.bytes, before);
            // Fault in the first block of part 1: no success trailer.
            let first = {
                let mut setup = Setup(&mut mem, extent);
                Volume::mount(&mut setup, &mut scratch).unwrap().find("large").unwrap().first
            };
            mem.fail_read = Some(extent.first + first + EXPORT_MAX / size as u64);
            let mut files = open(&mut mem, Some(extent));
            let mut console = Console::new(Cause::Slots { refusals: [Refusal::ImageRejected; 2],
                unread: [None, None] }, 0);
            let mut out = Text(String::new());
            assert_eq!(console.handle_with("export-part 1 \"large\"", &mut out, Some(&mut files)).unwrap(), Reply::Said);
            assert!(out.0.contains("WOLF_PART_ABORT"));
            assert!(!out.0.contains("WOLF_PART_END"));
            assert_eq!(files.counts().1, 0);
        }
    }

    #[test]
    fn deepest_exact_path_is_listed_shown_and_exported_without_writes() {
        for size in [512, 4096] {
            let mut mem = Mem::new(size, 200);
            let mut scratch = vec![0u8; size];
            let mut setup = Setup(&mut mem, DATA);
            wolffs::format(&mut setup, &mut scratch).unwrap();
            let mut volume = Volume::mount(&mut setup, &mut scratch).unwrap();
            let segment = "\\\"".repeat(16);
            let mut path = String::new();
            for _ in 0..7 {
                if !path.is_empty() { path.push('/'); }
                path.push_str(&segment);
                volume.mkdir(&mut setup, &mut scratch, &path).unwrap();
            }
            path.push('/');
            path.push_str(&format!(" {} ", "\\\"".repeat(15)));
            assert_eq!(path.len(), wolffs::PATH_BYTES);
            volume.write(&mut setup, &mut scratch, &path, b"abc\n").unwrap();
            let previous = volume.generation();
            volume.write(&mut setup, &mut scratch, "new", b"new").unwrap();
            let current = volume.generation();
            let quoted = format!("\"{}\"", path.replace('\\', "\\\\").replace('"', "\\\""));
            assert!(format!("previous export-path {quoted}").len() <= crate::recovery::MAX_LINE);

            let before = mem.bytes.clone();
            let mut files = open(&mut mem, Some(DATA));
            let mut console = Console::new(Cause::Slots { refusals: [Refusal::ImageRejected; 2],
                unread: [None, None] }, 0);
            for (prefix, generation) in [("", current), ("previous ", previous)] {
                let mut listed = Text(String::new());
                assert_eq!(console.handle_with(&format!("{prefix}paths"), &mut listed, Some(&mut files)).unwrap(), Reply::Said);
                assert!(listed.0.lines().any(|line| line == format!("{quoted}  4 bytes")));
                assert!(listed.0.lines().all(|line| line.len() <= crate::recovery::MAX_OUTPUT_LINE));
                assert_eq!(listed.0.contains("\"new\"  3 bytes"), prefix.is_empty());

                let mut shown = Text(String::new());
                assert_eq!(console.handle_with(&format!("{prefix}show-path {quoted}"), &mut shown, Some(&mut files)).unwrap(), Reply::Said);
                assert!(shown.0.contains(&format!("abc\n(end of {path}, 4 bytes)\n")));

                let mut exported = Text(String::new());
                assert_eq!(console.handle_with(&format!("{prefix}export-path {quoted}"), &mut exported, Some(&mut files)).unwrap(), Reply::Said);
                assert!(exported.0.contains(&format!("generation={generation} size=4 crc={:08x}", wolffs::crc32(b"abc\n"))));
                assert!(exported.0.contains("WOLF_EXPORT_DATA offset=0 hex=6162630a\n"));
                assert!(exported.0.contains("WOLF_EXPORT_END"));
            }
            let mut missing = Text(String::new());
            assert_eq!(console.handle_with("previous export-path \"new\"", &mut missing, Some(&mut files)).unwrap(), Reply::Said);
            assert!(missing.0.contains("There is no file named new."));
            assert!(!missing.0.contains("WOLF_EXPORT_BEGIN"));
            assert_eq!(files.counts().1, 0);
            drop(files);
            assert_eq!(mem.bytes, before);
        }
    }

    #[test]
    fn files_in_directories_go_by_their_paths() {
        for size in [512, 4096] {
            let mut mem = Mem::new(size, 200);
            let mut scratch = vec![0u8; size];
            let mut setup = Setup(&mut mem, DATA);
            wolffs::format(&mut setup, &mut scratch).unwrap();
            let mut volume = Volume::mount(&mut setup, &mut scratch).unwrap();
            volume.write(&mut setup, &mut scratch, "notes", b"top\n").unwrap();
            volume.mkdir(&mut setup, &mut scratch, "home").unwrap();
            volume.mkdir(&mut setup, &mut scratch, "home/bedo").unwrap();
            volume.write(&mut setup, &mut scratch, "home/bedo/notes", b"deep\n").unwrap();
            volume.write(&mut setup, &mut scratch, "home/todo", b"later\n").unwrap();
            let deep = volume.find("home/bedo/notes").unwrap().first;
            let before = mem.bytes.clone();
            let mut files = open(&mut mem, Some(DATA));
            let (mut seen, _) = listed(&mut files).unwrap();
            seen.sort();
            assert_eq!(
                seen,
                [("home/bedo/notes".to_string(), 5), ("home/todo".into(), 6), ("notes".into(), 4)]
            );
            // What list prints is what show takes; a directory is no file.
            assert_eq!(files.read("home/bedo/notes").unwrap(), b"deep\n");
            assert_eq!(files.read("notes").unwrap(), b"top\n");
            assert_eq!(files.read("home").err(), Some(FilesError::NotFound));
            assert_eq!(files.read("home/bedo").err(), Some(FilesError::NotFound));
            assert_eq!(files.read("home/nobody").err(), Some(FilesError::NotFound));
            assert_eq!(files.read("notes/x").err(), Some(FilesError::NotFound));
            let (result, bad) = checked(&mut files);
            assert_eq!(result.unwrap().files, 3);
            assert!(bad.is_empty());
            drop(files);
            assert_eq!(mem.bytes, before);
            // A damaged file is named by its whole path.
            mem.bytes[(DATA.first + deep) as usize * size] ^= 1;
            let mut files = open(&mut mem, Some(DATA));
            let (result, bad) = checked(&mut files);
            assert_eq!(result.unwrap().bad, 1);
            assert_eq!(bad, [("home/bedo/notes".to_string(), FilesError::FileDamaged)]);
        }
    }
}
