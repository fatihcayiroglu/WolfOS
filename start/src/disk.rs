//! Writing the record: the one thing WolfStart ever writes, on the disk
//! Limine read it from. The same port I/O as the desktop's (ADR-0342), so a
//! disk that WolfOS could be installed on can also be written here.
use wolfos_model::boot_slots::Record;
use wolfos_model::gpt::{BlockDevice, IoError};
use wolfos_model::system_disk::{self, Error, SECTOR};

use crate::ata_pio::{self, Ata, LegacyPorts, PRIMARY, PRIMARY_CONTROL};
use crate::port;

struct Disk(Ata<LegacyPorts>);

impl Disk {
    /// Wait for the command under way to end, which the driver bounds.
    fn ended(&mut self) -> Result<(), IoError> {
        loop {
            if let Some(result) = self.0.finished() {
                return result.map_err(|_| IoError);
            }
        }
    }
}

impl BlockDevice for Disk {
    fn block_size(&self) -> usize {
        SECTOR
    }
    fn blocks(&self) -> u64 {
        self.0.sectors()
    }
    fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> {
        self.0.read_sector(lba, block).map_err(|_| IoError)
    }
    fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
        self.0.start_write(lba, block).map_err(|_| IoError)?;
        self.ended()
    }
    fn flush(&mut self) -> Result<(), IoError> {
        self.0.start_flush().map_err(|_| IoError)?;
        self.ended()
    }
}

/// Write `next` after the record in `file`, which Limine loaded, unless the
/// disk here holds another.
pub fn save(file: &[u8], next: &Record) -> Result<(), &'static str> {
    if !port::any_function(ata_pio::legacy_primary) {
        return Err("no_legacy_ide_channel");
    }
    let disk = Ata::probe(LegacyPorts, PRIMARY, PRIMARY_CONTROL).map_err(|_| "no_disk")?;
    system_disk::follow_record(&mut Disk(disk), file, next).map_err(|why| match why {
        Error::Io => "disk_error",
        _ => "not_the_disk_it_started_from",
    })
}
