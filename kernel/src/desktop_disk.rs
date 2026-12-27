//! The desktop with its files on a disk whose driver does DMA (ADR-0434):
//! the driver of one NVMe or AHCI disk, run behind the VT-d unit, lends it to
//! the desktop's WolfFS volume until `halt`.

use crate::serial;
use crate::wolffs::{Disk, IoError};

/// The block size WolfFiles works with.
pub(crate) const BLOCK: usize = crate::wolf_files::BLOCK;

/// Why a command moved no block.
pub(crate) enum Failure {
    /// The disk refused this one; the next may work.
    Refused,
    /// The driver no longer knows what the controller does. Its buffers
    /// may still be written, so nothing may be asked of it again.
    Broken(&'static str),
}

/// One disk through its driver, a block a command.
pub(crate) trait Drive {
    fn blocks(&self) -> u64;
    /// `block` is `BLOCK` bytes and `lba` is on the disk in both.
    fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), Failure>;
    fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), Failure>;
    /// What was written stays when the power goes.
    fn flush(&mut self) -> Result<(), Failure>;
}

/// The disk as WolfFS sees it. `drive` is set only while `run` borrows it.
struct Lent {
    drive: Option<*mut dyn Drive>,
    blocks: u64,
    broken: Option<&'static str>,
    reads: u64,
    writes: u64,
    flushes: u64,
    refused: u64,
}

static mut LENT: Lent = Lent { drive: None, blocks: 0, broken: None, reads: 0, writes: 0, flushes: 0, refused: 0 };

impl Lent {
    fn ask(&mut self, what: impl FnOnce(&mut dyn Drive) -> Result<(), Failure>) -> Result<(), IoError> {
        let Some(drive) = self.drive.filter(|_| self.broken.is_none()) else { return Err(IoError) };
        // SAFETY: `run` holds the only borrow of the drive for as long as
        // this pointer is set, and does not use it meanwhile.
        match what(unsafe { &mut *drive }) {
            Ok(()) => Ok(()),
            Err(Failure::Refused) => {
                self.refused += 1;
                Err(IoError)
            }
            Err(Failure::Broken(why)) => {
                self.broken = Some(why);
                serial::write_fmt(format_args!("WOLFOS_DISK_FAILED reason={why}\n"));
                Err(IoError)
            }
        }
    }

    fn holds(&self, lba: u64, len: usize) -> Result<(), IoError> {
        if lba < self.blocks && len == BLOCK { Ok(()) } else { Err(IoError) }
    }
}

impl Disk for Lent {
    fn block_size(&self) -> usize {
        BLOCK
    }
    fn blocks(&self) -> u64 {
        self.blocks
    }
    fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> {
        self.holds(lba, block.len())?;
        self.ask(|drive| drive.read(lba, block))?;
        self.reads += 1;
        Ok(())
    }
    fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
        self.holds(lba, block.len())?;
        self.ask(|drive| drive.write(lba, block))?;
        self.writes += 1;
        Ok(())
    }
    fn flush(&mut self) -> Result<(), IoError> {
        self.ask(|drive| drive.flush())?;
        self.flushes += 1;
        Ok(())
    }
}

/// `desktop`, which runs until `halt`, with `drive` as its persistent disk.
/// Boot CPU only, one disk at a time.
pub(crate) fn run(
    bus: &str,
    drive: &mut dyn Drive,
    desktop: impl FnOnce(&'static mut dyn Disk) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let blocks = drive.blocks();
    serial::write_fmt(format_args!("WOLFOS_DISK_FOUND bus={bus} sectors={blocks} dma=1\n"));
    // SAFETY: only the lifetime changes. The pointer is taken back below,
    // before the borrow ends, and `Lent` alone uses it.
    let drive = unsafe { core::mem::transmute::<*mut (dyn Drive + '_), *mut (dyn Drive + 'static)>(drive) };
    // SAFETY: boot CPU only, one disk at a time; nothing else names LENT but the
    // desktop, through this reference, until it returns.
    let lent = unsafe { &mut *(&raw mut LENT) };
    (lent.drive, lent.blocks) = (Some(drive), blocks);
    let ran = desktop(lent);
    // SAFETY: as above; the desktop has returned and touches no file again.
    let lent = unsafe { &mut *(&raw mut LENT) };
    lent.drive = None;
    ran?;
    if let Some(why) = lent.broken {
        return Err(why);
    }
    serial::write_fmt(format_args!(
        "WOLFOS_DISK_DESKTOP_OK reads={} writes={} flushes={} refused={}\n",
        lent.reads, lent.writes, lent.flushes, lent.refused
    ));
    Ok(())
}

/// The desktop with `drive` as its only device.
#[cfg(not(protected_desktop))]
pub(crate) fn alone(bus: &str, drive: &mut dyn Drive) -> Result<(), &'static str> {
    use wolfos_model::{audio_service, net_service};
    run(bus, drive, |disk| {
        crate::desktop_session::run_prepared(&mut audio_service::NoDevice, &mut net_service::NoDevice, Some(disk))
    })
}
