//! Writing the record: the one thing WolfStart ever writes, on the disk
//! Limine read it from. By the same port I/O as the desktop's (ADR-0342) or
//! as `controllers` does (ADR-0540).
use wolfos_model::boot_slots::Record;
use wolfos_model::gpt::{BlockDevice, IoError};
use wolfos_model::system_disk::{self, Error, SECTOR};

use crate::ata_pio::{self, Ata, AtaError, LegacyPorts, PRIMARY, PRIMARY_CONTROL};
use crate::protocol::File;
use crate::{controllers, port};

struct Disk(Ata<LegacyPorts>);

impl Disk {
    /// Carry out the command `start` gives, waiting as long as the driver
    /// allows. A disk that stopped answering is reset and asked once more.
    fn command(&mut self, start: impl Fn(&mut Ata<LegacyPorts>) -> Result<(), AtaError>) -> Result<(), IoError> {
        let mut last = false;
        loop {
            let ended = start(&mut self.0).and_then(|()| loop {
                if let Some(result) = self.0.finished() {
                    break result;
                }
            });
            if last || ended != Err(AtaError::Timeout) {
                return ended.map_err(|_| IoError);
            }
            self.0.restart();
            last = true;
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
        if block.len() != SECTOR {
            return Err(IoError);
        }
        self.command(|disk| disk.start_read(lba, 1))?;
        self.0.take(block);
        Ok(())
    }
    fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
        if block.len() != SECTOR {
            return Err(IoError);
        }
        self.command(|disk| disk.start_write(lba, block))
    }
    fn flush(&mut self) -> Result<(), IoError> {
        self.command(Ata::start_flush)
    }
}

/// A disk behind whichever controller.
struct Any<'a>(&'a mut dyn BlockDevice);

impl BlockDevice for Any<'_> {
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
        self.0.write(lba, block)
    }
    fn flush(&mut self) -> Result<(), IoError> {
        self.0.flush()
    }
}

/// Write `next` after the record in `file`, which Limine loaded, on the disk
/// it loaded it from.
pub fn save(file: &File, next: &Record) -> Result<(), &'static str> {
    let mut why = "no_disk_controller";
    let mut write = |dev: &mut dyn BlockDevice| {
        why = match follow(dev, file, next) {
            Ok(()) => return true,
            Err(Error::Io) => "disk_error",
            Err(_) => "not_the_disk_it_started_from",
        };
        false
    };
    let legacy = port::functions().any(|function| {
        let [class, subclass, interface] = function.class();
        ata_pio::legacy_primary(class, subclass, interface)
    });
    if legacy
        && let Ok(disk) = Ata::probe(LegacyPorts, PRIMARY, PRIMARY_CONTROL)
        && write(&mut Disk(disk))
    {
        return Ok(());
    }
    if controllers::any_disk(&mut write)? { Ok(()) } else { Err(why) }
}

fn follow(dev: &mut dyn BlockDevice, file: &File, next: &Record) -> Result<(), Error> {
    let mut table = [0; SECTOR];
    dev.read(1, &mut table)?;
    // Its table's header has the identifier. A copy of the disk may be
    // beside it, with the same record.
    if file.disk().is_some_and(|id| table[56..72] != id) {
        return Err(Error::Changed);
    }
    system_disk::follow_record(&mut Any(dev), file.data(), next)
}
