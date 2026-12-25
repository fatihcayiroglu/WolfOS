//! QEMU proof that WolfFS runs on a SATA disk through the native AHCI
//! driver core (ADR-0385), across three boots of one disk image.
//!
//! WolfFS needs a block device: read a block, write a block, flush. Here
//! that is one 512-byte sector per polled AHCI command, and the disk's
//! FLUSH CACHE EXT.
//!
//! - The first boot finds no volume, formats one and writes three files
//!   (`a`, `b`, `c`; one, three and four blocks).
//! - The second boot mounts it, checks every file byte for byte, removes
//!   `b`, writes `d`, writes `a` again with new contents, makes the
//!   directory `docs` and moves `c` into it.
//! - The third boot mounts it, checks the three files the second boot
//!   left, and changes nothing.
//!
//! Each boot prints what it found and did. After every boot the validator
//! reads the image itself: every file the boot left is on the disk in
//! whole 512-byte blocks, whatever the kernel printed.
//!
//! Emulator evidence only: the controller's DMA goes to kernel frames
//! without an IOMMU domain, as in the AHCI driver proof.

use limine::memmap::Entry;

use crate::ahci_driver_smoke::{self, Port};
use crate::ahci_layout::{Identity, SECTOR_BYTES};
use crate::serial;
use crate::wolffs::{self, Disk, IoError, Volume};
use wolfos_model::disk_pattern;

const TAG: &[u8; 16] = b"WOLFOS-AHCI-FILE";
const SECTOR: usize = SECTOR_BYTES as usize;
/// The longest file, so a file and its expected bytes share one page.
const MAX_FILE: usize = 2048;
/// What the first boot writes, and what the second leaves:
/// (name, bytes, seed).
const FIRST: [(&str, usize, u64); 3] = [("a", 100, 1), ("b", 1500, 2), ("c", 2000, 3)];
const SECOND: [(&str, usize, u64); 3] = [("a", 700, 5), ("docs/c", 2000, 3), ("d", 1900, 4)];
const DIRECTORY: &str = "docs";

/// The SATA disk as WolfFS's block device.
struct Sata<'p, 'f> {
    port: &'p mut Port<'f>,
    sectors: u64,
    reads: u64,
    writes: u64,
    flushes: u64,
}

impl Disk for Sata<'_, '_> {
    fn block_size(&self) -> usize {
        SECTOR
    }

    fn blocks(&self) -> u64 {
        self.sectors
    }

    fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> {
        if block.len() != SECTOR || lba >= self.sectors {
            return Err(IoError);
        }
        self.port.read_sector(lba, block).map_err(|_| IoError)?;
        self.reads += 1;
        Ok(())
    }

    fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
        if block.len() != SECTOR || lba >= self.sectors {
            return Err(IoError);
        }
        self.port.write_sector(lba, block).map_err(|_| IoError)?;
        self.writes += 1;
        Ok(())
    }

    fn flush(&mut self) -> Result<(), IoError> {
        self.port.flush().map_err(|_| IoError)?;
        self.flushes += 1;
        Ok(())
    }
}

fn reason(error: wolffs::Error) -> &'static str {
    match error {
        wolffs::Error::Io => "wolffs_io",
        wolffs::Error::NotFormatted => "wolffs_not_formatted",
        wolffs::Error::Corrupt => "wolffs_corrupt",
        wolffs::Error::NotFound => "wolffs_file_missing",
        wolffs::Error::NoSpace => "wolffs_no_space",
        _ => "wolffs_refused",
    }
}

/// Every file in `files` holds exactly its bytes, the volume holds no
/// other file, and `docs` is its one directory exactly when `docs/c` is
/// named.
fn check(volume: &Volume, disk: &mut Sata, scratch: &mut [u8], page: &mut [u8; 4096], files: &[(&str, usize, u64)]) -> Result<(), &'static str> {
    let directories = usize::from(files.iter().any(|(name, ..)| name.starts_with("docs/")));
    if volume.files().count() != files.len()
        || volume.entries().filter(|entry| entry.is_dir()).count() != directories
        || (directories == 1 && !volume.find(DIRECTORY).is_some_and(|entry| entry.is_dir()))
    {
        return Err("wolffs_unexpected_entries");
    }
    for &(name, bytes, seed) in files {
        let (data, expected) = page.split_at_mut(MAX_FILE);
        let read = volume.read(disk, scratch, name, data).map_err(reason)?;
        disk_pattern::fill(TAG, seed, &mut expected[..bytes]);
        if read != bytes || data[..bytes] != expected[..bytes] {
            return Err("wolffs_file_mismatch");
        }
    }
    Ok(())
}

fn write(volume: &mut Volume, disk: &mut Sata, scratch: &mut [u8], page: &mut [u8; 4096], file: (&str, usize, u64)) -> Result<(), &'static str> {
    let (name, bytes, seed) = file;
    disk_pattern::fill(TAG, seed, &mut page[..bytes]);
    volume.write(disk, scratch, name, &page[..bytes]).map_err(reason)
}

struct Evidence {
    boot: u8,
    generation: u64,
    files: usize,
    checked: usize,
    reads: u64,
    writes: u64,
    flushes: u64,
}

fn session(port: &mut Port, identity: &Identity) -> Result<Evidence, &'static str> {
    let (scratch, page) = (port.scratch(), port.spare());
    let mut disk = Sata { port, sectors: identity.sectors, reads: 0, writes: 0, flushes: 0 };
    let (boot, checked, volume) = match Volume::mount(&mut disk, scratch) {
        Err(wolffs::Error::NotFormatted) => {
            wolffs::format(&mut disk, scratch).map_err(reason)?;
            let mut volume = Volume::mount(&mut disk, scratch).map_err(reason)?;
            for file in FIRST {
                write(&mut volume, &mut disk, scratch, page, file)?;
            }
            (1, 0, volume)
        }
        Err(error) => return Err(reason(error)),
        Ok(volume) if volume.files().any(|entry| entry.name() == "d") => {
            check(&volume, &mut disk, scratch, page, &SECOND)?;
            (3, SECOND.len(), volume)
        }
        Ok(mut volume) => {
            check(&volume, &mut disk, scratch, page, &FIRST)?;
            volume.remove(&mut disk, scratch, "b").map_err(reason)?;
            write(&mut volume, &mut disk, scratch, page, SECOND[2])?;
            write(&mut volume, &mut disk, scratch, page, SECOND[0])?;
            volume.mkdir(&mut disk, scratch, DIRECTORY).map_err(reason)?;
            volume.rename(&mut disk, scratch, "c", SECOND[1].0).map_err(reason)?;
            (2, FIRST.len(), volume)
        }
    };
    // What this boot leaves must read back before the power goes.
    let left: &[(&str, usize, u64)] = if boot == 1 { &FIRST } else { &SECOND };
    let remounted = Volume::mount(&mut disk, scratch).map_err(reason)?;
    if remounted.generation() != volume.generation() {
        return Err("wolffs_generation_changed_on_remount");
    }
    check(&remounted, &mut disk, scratch, page, left)?;
    Ok(Evidence {
        boot,
        generation: volume.generation(),
        files: left.len(),
        checked,
        reads: disk.reads,
        writes: disk.writes,
        flushes: disk.flushes,
    })
}

/// BSP only, interrupts disabled, after the APs park.
pub fn verify(hhdm: u64, entries: &[&Entry]) -> bool {
    let Some((_, done, commands)) = ahci_driver_smoke::session(hhdm, entries, session) else {
        return false;
    };
    serial::write_fmt(format_args!(
        "WOLFOS_AHCI_WOLFFS boot={} generation={} files={} checked={} reads={} writes={} flushes={} commands={} stopped=1\n",
        done.boot, done.generation, done.files, done.checked, done.reads, done.writes, done.flushes, commands,
    ));
    true
}
