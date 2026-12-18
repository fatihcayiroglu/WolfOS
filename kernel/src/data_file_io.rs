//! `/data/` for user processes: the WolfFS mount behind the user file
//! calls (P2).
//!
//! `DataFiles` lends a `vfs_data::DataMount` and its disk to the
//! `user_file_io` calls, and `with_data` puts it beside the in-memory
//! `vfs::Vfs`, so one handle space serves both:
//! - `/data/NAME` opens a snapshot of the committed WolfFS file. A read
//!   never reaches the disk and never sees a later write half done.
//! - Every other path still goes to the in-memory VFS, unchanged.
//! - The path a handle names (`/data/NAME`) is what a caller checks its
//!   Shield FILE_READ lease against on every READ, as for `/tmp/`.
//! - Handles keep the slot and generation checks of both tables, and a
//!   handle can only ever reach the table that opened it.
//!
//! User processes get read-only access here: `user_file_io` has no write
//! call yet. Not connected to an interrupt gate or to boot.

#![cfg_attr(not(test), allow(dead_code))]

use crate::user_file_io::{
    Descriptor, FileTable, Routed, EACCES, EBADF, EBUSY, EFBIG, EINVAL, EIO, EMFILE,
    ENODEV, ENOENT,
};
use crate::vfs_data::{self, DataError, DataMount, Disk, FsError, Mode};

/// The `/data/` mount with the disk it lives on, as a `FileTable`.
pub struct DataFiles<'a, D: Disk, const OPEN: usize, const CAP: usize> {
    pub mount: &'a mut DataMount<OPEN, CAP>,
    pub dev: &'a mut D,
}

pub fn errno(error: DataError) -> i64 {
    match error {
        DataError::InvalidPid | DataError::InvalidPath | DataError::InvalidSeek => EINVAL,
        DataError::StaleDescriptor => EBADF,
        DataError::PermissionDenied => EACCES,
        DataError::Full | DataError::GenerationExhausted => EMFILE,
        DataError::Busy => EBUSY,
        DataError::TooLarge => EFBIG,
        DataError::NotMounted => ENODEV,
        DataError::Fs(FsError::NotFound) => ENOENT,
        DataError::Fs(FsError::BadName) => EINVAL,
        // Includes Remount: the caller cannot tell what is on the disk.
        DataError::Fs(_) => EIO,
    }
}

fn own(fd: Descriptor) -> vfs_data::Descriptor {
    vfs_data::Descriptor { slot: fd.slot, generation: fd.generation }
}

impl<D: Disk, const OPEN: usize, const CAP: usize> FileTable for DataFiles<'_, D, OPEN, CAP> {
    const SLOTS: usize = OPEN;
    fn open_read(&mut self, pid: u64, path: &str) -> Result<Descriptor, i64> {
        let fd = self.mount.open(self.dev, pid, path, Mode::Read).map_err(errno)?;
        Ok(Descriptor { slot: fd.slot, generation: fd.generation })
    }
    fn path(&self, pid: u64, fd: Descriptor) -> Result<&str, i64> {
        self.mount.descriptor_path(pid, own(fd)).map_err(errno)
    }
    fn tell(&self, pid: u64, fd: Descriptor) -> Result<usize, i64> {
        self.mount.tell(pid, own(fd)).map_err(errno)
    }
    fn seek(&mut self, pid: u64, fd: Descriptor, offset: usize) -> Result<(), i64> {
        self.mount.seek(pid, own(fd), offset).map_err(errno)
    }
    fn read(&mut self, pid: u64, fd: Descriptor, dst: &mut [u8]) -> Result<usize, i64> {
        self.mount.read(pid, own(fd), dst).map_err(errno)
    }
    /// A read-only descriptor has nothing to store, so this writes nothing.
    fn close(&mut self, pid: u64, fd: Descriptor) -> Result<(), i64> {
        self.mount.close(self.dev, pid, own(fd)).map_err(errno)
    }
    /// Unsynced changes of an exiting process are dropped, never stored.
    fn close_all(&mut self, pid: u64) -> Result<usize, i64> {
        self.mount.close_all(pid).map(|(closed, _dropped)| closed).map_err(errno)
    }
}

/// `root` for every path, and `data` for `/data/NAME`.
pub fn with_data<'r, 'd, R: FileTable, D: Disk, const OPEN: usize, const CAP: usize>(
    root: &'r mut R,
    data: &'r mut DataFiles<'d, D, OPEN, CAP>,
) -> Routed<'r, R, DataFiles<'d, D, OPEN, CAP>> {
    Routed { root, mount: data, prefix: vfs_data::PREFIX }
}
