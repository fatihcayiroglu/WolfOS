//! The VFS `/data/` mount: PID-owned descriptors over a WolfFS volume (P2).
//!
//! WolfFS changes a file only as a whole, in one crash-consistent
//! transaction. This mount keeps that promise at the descriptor level:
//! - `open` reads the whole file into the descriptor once, checked against
//!   its CRC. Readers then see that snapshot, whatever happens later.
//! - `write` and `seek` change only the descriptor's copy.
//! - `sync` and `close` store the copy as one WolfFS transaction. After a
//!   power cut the file is the old contents or the new ones, never a mix.
//! - A process that exits (`close_all`) without closing loses its unsynced
//!   changes, exactly as if the power had gone: no half-written file.
//! - Only one read-write descriptor per file at a time, so two writers can
//!   never overwrite each other's whole-file copies (`Busy`).
//! - Descriptors carry a generation and an owner PID, as in `vfs.rs`: a
//!   reused slot or another process's descriptor is refused.
//! - A file is not removed while any descriptor has it open.
//! - When a superblock write fails, WolfFS cannot know whether the change
//!   took effect; the mount then refuses every operation that reaches the
//!   disk with `Remount` until `remount` reads the disk again.
//!
//! Paths are canonical `/data/PATH` paths through WolfFS directories.
//! Components are bounded WolfFS names; dot and dot-dot are refused.
//! No heap, no unsafe. User processes
//! reach it through `data_file_io.rs`, which routes `/data/` beside
//! `vfs::Vfs`. Not in boot.


#[cfg(not(test))]
use crate::wolffs::{self, Volume};
#[cfg(test)]
use wolffs::Volume;
/// The disk and error types of the WolfFS this mount uses, for callers
/// such as `data_file_io.rs` that also build without the kernel.
#[cfg(not(test))]
pub use crate::wolffs::Disk;
#[cfg(test)]
pub use wolffs::Disk;
#[cfg(test)]
pub type FsError = wolffs::Error;

pub const PREFIX: &str = "/data/";
/// The longest path: the prefix and a full bounded WolfFS path.
pub const PATH_BYTES: usize = PREFIX.len() + wolffs::PATH_BYTES;
const SCRATCH: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataError {
    InvalidPid,
    InvalidPath,
    /// Every descriptor is in use.
    Full,
    StaleDescriptor,
    PermissionDenied,
    /// The file is open read-write elsewhere, or open at all for `unlink`.
    Busy,
    InvalidSeek,
    /// The file, or the write, would not fit the descriptor's buffer.
    TooLarge,
    NotMounted,
    GenerationExhausted,
    /// A WolfFS error; `Remount` among them means "mount again to learn
    /// whether the last change took effect".
    Fs(wolffs::Error),
}

impl From<wolffs::Error> for DataError {
    fn from(error: wolffs::Error) -> Self {
        Self::Fs(error)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Read,
    /// Read and write; open fails with `Fs(NotFound)` if the file is absent.
    ReadWrite,
    /// Read and write, starting empty if the file is absent.
    Create,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Descriptor {
    pub slot: usize,
    pub generation: u64,
}

#[derive(Clone, Copy)]
struct Open<const CAP: usize> {
    used: bool,
    generation: u64,
    owner: u64,
    writable: bool,
    dirty: bool,
    /// The whole path, `/data/NAME`.
    path: [u8; PATH_BYTES],
    path_len: usize,
    cursor: usize,
    len: usize,
    bytes: [u8; CAP],
}

impl<const CAP: usize> Open<CAP> {
    const EMPTY: Self = Self {
        used: false,
        generation: 0,
        owner: 0,
        writable: false,
        dirty: false,
        path: [0; PATH_BYTES],
        path_len: 0,
        cursor: 0,
        len: 0,
        bytes: [0; CAP],
    };

    fn path(&self) -> &str {
        core::str::from_utf8(&self.path[..self.path_len]).unwrap_or("")
    }

    fn name(&self) -> &str {
        self.path().get(PREFIX.len()..).unwrap_or("")
    }

    fn release(&mut self) {
        self.used = false;
        self.owner = 0;
        self.dirty = false;
        self.cursor = 0;
        self.len = 0;
        self.bytes.fill(0);
    }
}

/// The `/data/` mount with `OPEN` descriptors of up to `CAP` bytes each.
pub struct DataMount<const OPEN: usize, const CAP: usize> {
    volume: Option<Volume>,
    scratch: [u8; SCRATCH],
    stale: bool,
    open: [Open<CAP>; OPEN],
}

fn file_name(path: &str) -> Result<&str, DataError> {
    let name = path.strip_prefix(PREFIX).ok_or(DataError::InvalidPath)?;
    if name.len() <= wolffs::PATH_BYTES
        && name.split('/').count() <= wolffs::MAX_DEPTH
        && name.split('/').all(|part| wolffs::valid_name(part) && part != "." && part != "..")
    {
        Ok(name)
    } else {
        Err(DataError::InvalidPath)
    }
}

impl<const OPEN: usize, const CAP: usize> DataMount<OPEN, CAP> {
    pub const fn new() -> Self {
        Self {
            volume: None,
            scratch: [0; SCRATCH],
            stale: false,
            open: [const { Open::EMPTY }; OPEN],
        }
    }

    /// Mount the volume on `dev`. Every descriptor must be closed first.
    pub fn mount(&mut self, dev: &mut impl Disk) -> Result<u64, DataError> {
        if self.open.iter().any(|o| o.used) {
            return Err(DataError::Busy);
        }
        self.stale = false;
        let size = dev.block_size().min(SCRATCH);
        // Read straight into the mount table: no copy of the directory on
        // the stack (ADR-0221).
        Volume::mount_into(&mut self.volume, dev, &mut self.scratch[..size])?;
        Ok(self.volume.as_ref().map_or(0, Volume::generation))
    }

    /// Unmount only after all descriptor owners have closed or discarded
    /// their snapshots. No implicit commit, and descriptor generations
    /// are retained so an old token cannot name a file after remount.
    pub fn unmount(&mut self) -> Result<(), DataError> {
        if self.open.iter().any(|o| o.used) {
            return Err(DataError::Busy);
        }
        self.volume = None;
        self.stale = false;
        self.scratch.fill(0);
        Ok(())
    }

    /// Read the disk again after `Fs(Remount)`. Open descriptors keep their
    /// copies; the next `sync` of a dirty one stores it again.
    #[cfg(test)]
    pub fn remount(&mut self, dev: &mut impl Disk) -> Result<u64, DataError> {
        let size = dev.block_size().min(SCRATCH);
        Volume::mount_into(&mut self.volume, dev, &mut self.scratch[..size])?;
        self.stale = false;
        Ok(self.volume.as_ref().map_or(0, Volume::generation))
    }

    pub fn generation(&self) -> Option<u64> {
        self.volume.as_ref().map(Volume::generation)
    }

    pub fn open_count(&self) -> usize {
        self.open.iter().filter(|o| o.used).count()
    }

    fn ready(&mut self, dev: &impl Disk) -> Result<(&mut Volume, &mut [u8]), DataError> {
        if self.stale {
            return Err(DataError::Fs(wolffs::Error::Remount));
        }
        let size = dev.block_size().min(SCRATCH);
        let volume = self.volume.as_mut().ok_or(DataError::NotMounted)?;
        Ok((volume, &mut self.scratch[..size]))
    }

    fn note(&mut self, result: Result<(), wolffs::Error>) -> Result<(), DataError> {
        if result == Err(wolffs::Error::Remount) {
            self.stale = true;
        }
        result.map_err(DataError::Fs)
    }

    pub fn open(
        &mut self,
        dev: &mut impl Disk,
        pid: u64,
        path: &str,
        mode: Mode,
    ) -> Result<Descriptor, DataError> {
        if pid == 0 {
            return Err(DataError::InvalidPid);
        }
        let name = file_name(path)?;
        let writable = mode != Mode::Read;
        if writable && self.open.iter().any(|o| o.used && o.writable && o.name() == name) {
            return Err(DataError::Busy);
        }
        let slot = self.open.iter().position(|o| !o.used).ok_or(DataError::Full)?;
        let generation = self.open[slot]
            .generation
            .checked_add(1)
            .ok_or(DataError::GenerationExhausted)?;
        if self.stale {
            return Err(DataError::Fs(wolffs::Error::Remount));
        }
        let size = dev.block_size().min(SCRATCH);
        let volume = self.volume.as_ref().ok_or(DataError::NotMounted)?;
        let scratch = &mut self.scratch[..size];
        // A deferred create must still have a real directory parent.
        // Do not reserve a descriptor for a path that cannot be synced.
        if let Some((parent, _)) = name.rsplit_once('/') {
            let dir = volume.find(parent).ok_or(DataError::Fs(wolffs::Error::NotFound))?;
            if !dir.is_dir() {
                return Err(DataError::Fs(wolffs::Error::NotADirectory));
            }
        }
        let entry = volume.find(name);
        let len = match entry {
            Some(entry) if entry.is_dir() => return Err(DataError::Fs(wolffs::Error::IsADirectory)),
            None if mode == Mode::Create => 0,
            None => return Err(DataError::Fs(wolffs::Error::NotFound)),
            Some(entry) if entry.size > CAP as u64 => return Err(DataError::TooLarge),
            Some(_) => {
                let open = &mut self.open[slot];
                match volume.read(dev, scratch, name, &mut open.bytes) {
                    Ok(len) => len,
                    Err(error) => {
                        open.bytes.fill(0);
                        return Err(error.into());
                    }
                }
            }
        };
        let open = &mut self.open[slot];
        open.used = true;
        open.generation = generation;
        open.owner = pid;
        open.writable = writable;
        // A file created by opening it exists once it is synced.
        open.dirty = entry.is_none();
        open.path = [0; PATH_BYTES];
        open.path[..PREFIX.len()].copy_from_slice(PREFIX.as_bytes());
        open.path[PREFIX.len()..PREFIX.len() + name.len()].copy_from_slice(name.as_bytes());
        open.path_len = PREFIX.len() + name.len();
        open.cursor = 0;
        open.len = len;
        Ok(Descriptor { slot, generation })
    }

    fn check(&self, pid: u64, token: Descriptor) -> Result<usize, DataError> {
        if pid == 0 {
            return Err(DataError::InvalidPid);
        }
        let open = self.open.get(token.slot).ok_or(DataError::StaleDescriptor)?;
        if !open.used || token.generation == 0 || open.generation != token.generation {
            return Err(DataError::StaleDescriptor);
        }
        if open.owner != pid {
            return Err(DataError::PermissionDenied);
        }
        Ok(token.slot)
    }

    /// The path a live descriptor of `pid` has open, `/data/NAME`, for a
    /// policy check on every read.
    #[cfg(test)]
    pub fn descriptor_path(&self, pid: u64, token: Descriptor) -> Result<&str, DataError> {
        let slot = self.check(pid, token)?;
        Ok(self.open[slot].path())
    }

    pub fn size(&self, pid: u64, token: Descriptor) -> Result<usize, DataError> {
        Ok(self.open[self.check(pid, token)?].len)
    }

    #[cfg(test)]
    pub fn tell(&self, pid: u64, token: Descriptor) -> Result<usize, DataError> {
        Ok(self.open[self.check(pid, token)?].cursor)
    }

    pub fn seek(&mut self, pid: u64, token: Descriptor, offset: usize) -> Result<(), DataError> {
        let slot = self.check(pid, token)?;
        let open = &mut self.open[slot];
        if offset > open.len {
            return Err(DataError::InvalidSeek);
        }
        open.cursor = offset;
        Ok(())
    }

    pub fn read(&mut self, pid: u64, token: Descriptor, dst: &mut [u8]) -> Result<usize, DataError> {
        let slot = self.check(pid, token)?;
        let open = &mut self.open[slot];
        let n = dst.len().min(open.len - open.cursor);
        dst[..n].copy_from_slice(&open.bytes[open.cursor..open.cursor + n]);
        open.cursor += n;
        Ok(n)
    }

    /// Change the descriptor's copy only. All of `src` is written or none.
    pub fn write(&mut self, pid: u64, token: Descriptor, src: &[u8]) -> Result<usize, DataError> {
        let slot = self.check(pid, token)?;
        let open = &mut self.open[slot];
        if !open.writable {
            return Err(DataError::PermissionDenied);
        }
        let end = open.cursor.checked_add(src.len()).ok_or(DataError::TooLarge)?;
        if end > CAP {
            return Err(DataError::TooLarge);
        }
        open.bytes[open.cursor..end].copy_from_slice(src);
        open.cursor = end;
        open.len = open.len.max(end);
        open.dirty |= !src.is_empty();
        Ok(src.len())
    }

    /// Cut the copy to `len` bytes.
    #[cfg(test)]
    pub fn truncate(&mut self, pid: u64, token: Descriptor, len: usize) -> Result<(), DataError> {
        let slot = self.check(pid, token)?;
        let open = &mut self.open[slot];
        if !open.writable {
            return Err(DataError::PermissionDenied);
        }
        if len > open.len {
            return Err(DataError::InvalidSeek);
        }
        if len < open.len {
            open.bytes[len..open.len].fill(0);
            open.len = len;
            open.dirty = true;
        }
        open.cursor = open.cursor.min(len);
        Ok(())
    }

    /// Store the copy as one WolfFS transaction, if it changed.
    pub fn sync(&mut self, dev: &mut impl Disk, pid: u64, token: Descriptor) -> Result<(), DataError> {
        let slot = self.check(pid, token)?;
        if !self.open[slot].dirty {
            return Ok(());
        }
        let size = dev.block_size().min(SCRATCH);
        if self.stale {
            return Err(DataError::Fs(wolffs::Error::Remount));
        }
        let volume = self.volume.as_mut().ok_or(DataError::NotMounted)?;
        let open = &self.open[slot];
        let path_bytes = open.path;
        let name = core::str::from_utf8(&path_bytes[PREFIX.len()..open.path_len]).unwrap_or("");
        let result = volume.write(dev, &mut self.scratch[..size], name, &open.bytes[..open.len]);
        self.note(result)?;
        self.open[slot].dirty = false;
        Ok(())
    }

    /// Sync, then release the descriptor. If the sync fails the descriptor
    /// stays open with its copy, to sync again or `discard`.
    pub fn close(&mut self, dev: &mut impl Disk, pid: u64, token: Descriptor) -> Result<(), DataError> {
        self.sync(dev, pid, token)?;
        self.open[token.slot].release();
        Ok(())
    }

    /// Release the descriptor and drop any unsynced change.
    #[cfg(test)]
    pub fn discard(&mut self, pid: u64, token: Descriptor) -> Result<bool, DataError> {
        let slot = self.check(pid, token)?;
        let dirty = self.open[slot].dirty;
        self.open[slot].release();
        Ok(dirty)
    }

    /// On process exit: release every descriptor of `pid` and drop its
    /// unsynced changes. Returns (descriptors closed, changes dropped).
    pub fn close_all(&mut self, pid: u64) -> Result<(usize, usize), DataError> {
        if pid == 0 {
            return Err(DataError::InvalidPid);
        }
        let mut closed = 0;
        let mut dropped = 0;
        for open in self.open.iter_mut().filter(|o| o.used && o.owner == pid) {
            dropped += usize::from(open.dirty);
            closed += 1;
            open.release();
        }
        Ok((closed, dropped))
    }

    pub fn unlink(&mut self, dev: &mut impl Disk, path: &str) -> Result<(), DataError> {
        let name = file_name(path)?;
        // Even a not-yet-committed create pins its parent directory.
        // Match on component boundaries: /data/a is not /data/ab.
        if self.open.iter().any(|o| o.used && (o.name() == name
            || o.name().strip_prefix(name).is_some_and(|suffix| suffix.starts_with('/'))))
        {
            return Err(DataError::Busy);
        }
        let (volume, scratch) = self.ready(dev)?;
        let result = volume.remove(dev, scratch, name);
        self.note(result)
    }

    /// Visit every committed file's full canonical path and size.
    pub fn each(&self, mut visit: impl FnMut(&str, u64)) -> Result<usize, DataError> {
        if self.stale {
            return Err(DataError::Fs(wolffs::Error::Remount));
        }
        let volume = self.volume.as_ref().ok_or(DataError::NotMounted)?;
        let mut path = [0u8; PATH_BYTES];
        path[..PREFIX.len()].copy_from_slice(PREFIX.as_bytes());
        let mut count = 0;
        for entry in volume.entries().filter(|e| !e.is_dir()) {
            let len = volume.path(&entry, &mut path[PREFIX.len()..])
                .ok_or(DataError::Fs(wolffs::Error::Corrupt))?.len();
            // Some older volumes can contain literal dot names. They
            // are not canonical VFS paths and must not be exported as such.
            let full = core::str::from_utf8(&path[..PREFIX.len() + len])
                .map_err(|_| DataError::Fs(wolffs::Error::Corrupt))?;
            file_name(full)?;
            visit(full, entry.size);
            count += 1;
        }
        Ok(count)
    }
}

#[cfg(test)]
#[path = "wolffs.rs"]
pub mod wolffs;

#[cfg(test)]
mod tests {
    use super::*;
    use wolffs::{IoError, format};

    /// A disk whose power can be cut: after `writes_left` more writes, the
    /// next write stores only its first half and every later write or flush
    /// fails. Flushed state is what survives.
    #[derive(Clone)]
    struct Mem {
        size: usize,
        disk: Vec<u8>,
        writes_left: Option<usize>,
        writes: usize,
    }

    impl Mem {
        fn new(size: usize, blocks: usize) -> Self {
            Self { size, disk: vec![0; size * blocks], writes_left: None, writes: 0 }
        }
        fn formatted(size: usize, blocks: usize) -> Self {
            let mut mem = Self::new(size, blocks);
            format(&mut mem, &mut vec![0; size]).unwrap();
            mem
        }
        fn powered_again(&self) -> Self {
            Self { writes_left: None, ..self.clone() }
        }
    }

    impl Disk for Mem {
        fn block_size(&self) -> usize {
            self.size
        }
        fn blocks(&self) -> u64 {
            (self.disk.len() / self.size) as u64
        }
        fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> {
            let at = lba as usize * self.size;
            block.copy_from_slice(self.disk.get(at..at + self.size).ok_or(IoError)?);
            Ok(())
        }
        fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
            let at = lba as usize * self.size;
            match self.writes_left {
                Some(0) => {
                    let half = self.size / 2;
                    self.disk[at..at + half].copy_from_slice(&block[..half]);
                    self.writes_left = Some(usize::MAX);
                    return Err(IoError);
                }
                Some(usize::MAX) => return Err(IoError),
                Some(n) => self.writes_left = Some(n - 1),
                None => {}
            }
            self.writes += 1;
            self.disk.get_mut(at..at + self.size).ok_or(IoError)?.copy_from_slice(block);
            Ok(())
        }
        fn flush(&mut self) -> Result<(), IoError> {
            if self.writes_left == Some(usize::MAX) { Err(IoError) } else { Ok(()) }
        }
    }

    type Mount = DataMount<4, 3000>;

    fn mounted(dev: &mut Mem) -> Box<Mount> {
        let mut mount = Box::new(Mount::new());
        mount.mount(dev).unwrap();
        mount
    }

    fn contents(dev: &mut Mem, path: &str) -> Option<Vec<u8>> {
        let mut mount = mounted(dev);
        let fd = match mount.open(dev, 9, path, Mode::Read) {
            Ok(fd) => fd,
            Err(DataError::Fs(wolffs::Error::NotFound)) => return None,
            Err(error) => panic!("{error:?}"),
        };
        let mut out = vec![0; 3000];
        let n = mount.read(9, fd, &mut out).unwrap();
        out.truncate(n);
        mount.close(dev, 9, fd).unwrap();
        Some(out)
    }

    fn put(mount: &mut Mount, dev: &mut Mem, pid: u64, path: &str, bytes: &[u8]) {
        let fd = mount.open(dev, pid, path, Mode::Create).unwrap();
        mount.truncate(pid, fd, 0).unwrap();
        mount.write(pid, fd, bytes).unwrap();
        mount.close(dev, pid, fd).unwrap();
    }

    #[test]
    fn descriptor_path_names_the_open_file_to_its_owner_only() {
        let mut dev = Mem::formatted(512, 40);
        let mut mount = mounted(&mut dev);
        let longest = "a".repeat(wolffs::NAME_BYTES);
        for name in ["x", "notes.txt", longest.as_str()] {
            let path = format!("/data/{name}");
            put(&mut mount, &mut dev, 1, &path, name.as_bytes());
            let fd = mount.open(&mut dev, 2, &path, Mode::Read).unwrap();
            assert_eq!(mount.descriptor_path(2, fd), Ok(path.as_str()));
            assert_eq!(mount.descriptor_path(3, fd), Err(DataError::PermissionDenied));
            assert_eq!(mount.descriptor_path(0, fd), Err(DataError::InvalidPid));
            let mut out = [0u8; 64];
            let n = mount.read(2, fd, &mut out).unwrap();
            assert_eq!(&out[..n], name.as_bytes());
            mount.close(&mut dev, 2, fd).unwrap();
            assert_eq!(mount.descriptor_path(2, fd), Err(DataError::StaleDescriptor));
        }
        // A writer's later sync stores under the same name it opened.
        let fd = mount.open(&mut dev, 4, "/data/x", Mode::ReadWrite).unwrap();
        mount.write(4, fd, b"y").unwrap();
        assert_eq!(mount.descriptor_path(4, fd), Ok("/data/x"));
        mount.close(&mut dev, 4, fd).unwrap();
        assert_eq!(contents(&mut dev, "/data/x").as_deref(), Some(&b"y"[..]));
    }

    #[test]
    fn writes_reach_the_disk_only_at_sync_and_close() {
        for size in [512, 4096] {
            let mut dev = Mem::formatted(size, 40);
            let mut mount = mounted(&mut dev);
            let fd = mount.open(&mut dev, 1, "/data/notes", Mode::Create).unwrap();
            mount.write(1, fd, b"first line\n").unwrap();
            let before = dev.writes;
            mount.write(1, fd, b"second line\n").unwrap();
            assert_eq!(dev.writes, before, "write must not touch the disk");
            assert_eq!(contents(&mut dev.clone(), "/data/notes"), None);
            mount.sync(&mut dev, 1, fd).unwrap();
            assert_eq!(contents(&mut dev.clone(), "/data/notes").unwrap(), b"first line\nsecond line\n");
            // A sync with nothing new writes nothing.
            let synced = dev.writes;
            mount.sync(&mut dev, 1, fd).unwrap();
            assert_eq!(dev.writes, synced);
            mount.seek(1, fd, 6).unwrap();
            mount.write(1, fd, b"LINE").unwrap();
            mount.close(&mut dev, 1, fd).unwrap();
            assert_eq!(contents(&mut dev, "/data/notes").unwrap(), b"first LINE\nsecond line\n");
            assert_eq!(mount.open_count(), 0);
        }
    }

    #[test]
    fn readers_keep_their_snapshot_and_writers_are_one_at_a_time() {
        let mut dev = Mem::formatted(512, 40);
        let mut mount = mounted(&mut dev);
        put(&mut mount, &mut dev, 1, "/data/a", b"old");
        let reader = mount.open(&mut dev, 2, "/data/a", Mode::Read).unwrap();
        let writer = mount.open(&mut dev, 1, "/data/a", Mode::ReadWrite).unwrap();
        assert_eq!(mount.open(&mut dev, 3, "/data/a", Mode::ReadWrite), Err(DataError::Busy));
        assert_eq!(mount.open(&mut dev, 3, "/data/a", Mode::Create), Err(DataError::Busy));
        mount.write(1, writer, b"NEW!").unwrap();
        mount.close(&mut dev, 1, writer).unwrap();
        let mut out = [0u8; 8];
        assert_eq!(mount.read(2, reader, &mut out), Ok(3));
        assert_eq!(&out[..3], b"old");
        assert_eq!(mount.write(2, reader, b"x"), Err(DataError::PermissionDenied));
        assert_eq!(mount.truncate(2, reader, 0), Err(DataError::PermissionDenied));
        mount.close(&mut dev, 2, reader).unwrap();
        assert_eq!(contents(&mut dev, "/data/a").unwrap(), b"NEW!");
        // The writer's slot is free again.
        let again = mount.open(&mut dev, 3, "/data/a", Mode::ReadWrite).unwrap();
        mount.discard(3, again).unwrap();
    }

    #[test]
    fn the_mount_reports_the_generation_of_the_volume_it_holds() {
        let mut dev = Mem::formatted(512, 40);
        let mut mount = Box::new(Mount::new());
        assert_eq!(mount.generation(), None);
        let first = mount.mount(&mut dev).unwrap();
        assert_eq!(mount.generation(), Some(first));
        put(&mut mount, &mut dev, 1, "/data/a", b"abc");
        let after = mount.generation().unwrap();
        assert!(after > first);
        assert_eq!(Volume::mount(&mut dev, &mut [0; 512]).unwrap().generation(), after);
    }

    #[test]
    fn descriptors_belong_to_one_process_and_one_generation() {
        let mut dev = Mem::formatted(512, 40);
        let mut mount = mounted(&mut dev);
        put(&mut mount, &mut dev, 1, "/data/a", b"abc");
        let fd = mount.open(&mut dev, 1, "/data/a", Mode::ReadWrite).unwrap();
        let mut out = [0u8; 4];
        assert_eq!(mount.read(2, fd, &mut out), Err(DataError::PermissionDenied));
        assert_eq!(mount.write(2, fd, b"x"), Err(DataError::PermissionDenied));
        assert_eq!(mount.sync(&mut dev, 2, fd), Err(DataError::PermissionDenied));
        assert_eq!(mount.discard(2, fd), Err(DataError::PermissionDenied));
        assert_eq!(mount.read(0, fd, &mut out), Err(DataError::InvalidPid));
        mount.close(&mut dev, 1, fd).unwrap();
        assert_eq!(mount.read(1, fd, &mut out), Err(DataError::StaleDescriptor));
        let reused = mount.open(&mut dev, 2, "/data/a", Mode::Read).unwrap();
        assert_eq!(reused.slot, fd.slot);
        assert_ne!(reused.generation, fd.generation);
        assert_eq!(mount.read(1, fd, &mut out), Err(DataError::StaleDescriptor));
        assert_eq!(mount.read(2, Descriptor { slot: 99, generation: 1 }, &mut out), Err(DataError::StaleDescriptor));
        assert_eq!(mount.read(2, Descriptor { slot: reused.slot, generation: 0 }, &mut out), Err(DataError::StaleDescriptor));
        assert_eq!(mount.open(&mut dev, 0, "/data/a", Mode::Read), Err(DataError::InvalidPid));
        for _ in 1..4 {
            mount.open(&mut dev, 2, "/data/a", Mode::Read).unwrap();
        }
        assert_eq!(mount.open(&mut dev, 2, "/data/a", Mode::Read), Err(DataError::Full));
        assert_eq!(mount.close_all(2), Ok((4, 0)));
        assert_eq!(mount.open_count(), 0);
    }

    #[test]
    fn paths_must_be_canonical_under_data() {
        let mut dev = Mem::formatted(512, 40);
        let mut mount = mounted(&mut dev);
        let long = format!("/data/{}", "x".repeat(33));
        for path in ["/data/", "/data", "data/a", "/tmp/a", "/data/a//b", "/data/../a", "/data/a/.", "/data/a/", &long, "/data/a\n", "/DATA/a"] {
            assert_eq!(mount.open(&mut dev, 1, path, Mode::Create), Err(DataError::InvalidPath), "{path:?}");
            assert_eq!(mount.unlink(&mut dev, path), Err(DataError::InvalidPath), "{path:?}");
        }
        let ok = format!("/data/{}", "x".repeat(32));
        mount.open(&mut dev, 1, &ok, Mode::Create).unwrap();
        assert_eq!(mount.open(&mut dev, 1, "/data/missing", Mode::Read), Err(DataError::Fs(wolffs::Error::NotFound)));
        assert_eq!(mount.open(&mut dev, 1, "/data/missing", Mode::ReadWrite), Err(DataError::Fs(wolffs::Error::NotFound)));
        assert!(Mount::new().open(&mut dev, 1, "/data/a", Mode::Create) == Err(DataError::NotMounted));
    }

    #[test]
    fn nested_paths_keep_writer_exclusion_and_parent_pins() {
        for size in [512, 4096] {
            let mut dev = Mem::formatted(size, 64);
            let mut mount = mounted(&mut dev);
            let mkdir = |mount: &mut Mount, dev: &mut Mem, name: &str| {
                let (volume, scratch) = mount.ready(dev).unwrap();
                volume.mkdir(dev, scratch, name).unwrap();
            };
            mkdir(&mut mount, &mut dev, "a");
            mkdir(&mut mount, &mut dev, "ab");
            mkdir(&mut mount, &mut dev, "a/sub");
            assert_eq!(mount.open(&mut dev, 1, "/data/missing/x", Mode::Create),
                Err(DataError::Fs(wolffs::Error::NotFound)));
            assert_eq!(mount.open(&mut dev, 1, "/data/a/sub", Mode::Read),
                Err(DataError::Fs(wolffs::Error::IsADirectory)));
            let fd = mount.open(&mut dev, 1, "/data/a/sub/file", Mode::Create).unwrap();
            assert_eq!(mount.descriptor_path(1, fd), Ok("/data/a/sub/file"));
            assert_eq!(mount.open(&mut dev, 2, "/data/a/sub/file", Mode::Create),
                Err(DataError::Busy));
            assert_eq!(mount.unlink(&mut dev, "/data/a"), Err(DataError::Busy));
            assert_eq!(mount.unlink(&mut dev, "/data/a/sub"), Err(DataError::Busy));
            mount.unlink(&mut dev, "/data/ab").unwrap();
            mount.write(1, fd, b"nested").unwrap();
            mount.close(&mut dev, 1, fd).unwrap();
            assert_eq!(mount.open(&mut dev, 2, "/data/a/sub/file/x", Mode::Create),
                Err(DataError::Fs(wolffs::Error::NotADirectory)));
            let mut listed = Vec::new();
            assert_eq!(mount.each(|path, size| listed.push((path.to_string(), size))), Ok(1));
            assert_eq!(listed, [("/data/a/sub/file".to_string(), 6)]);
            assert_eq!(contents(&mut dev, "/data/a/sub/file"), Some(b"nested".to_vec()));
        }
    }

    #[test]
    fn unmount_refuses_open_files_and_preserves_descriptor_generations() {
        let mut disk = Mem::formatted(512, 40);
        let mut mount = mounted(&mut disk);
        put(&mut mount, &mut disk, 1, "/data/a", b"old disk");
        let old = mount.open(&mut disk, 1, "/data/a", Mode::ReadWrite).unwrap();
        mount.write(1, old, b"uncommitted").unwrap();
        let before = disk.writes;
        assert_eq!(mount.unmount(), Err(DataError::Busy));
        assert_eq!(mount.close_all(1), Ok((1, 1)));
        assert_eq!(mount.unmount(), Ok(()));
        assert_eq!(disk.writes, before);
        assert_eq!(mount.each(|_, _| panic!("unmounted")), Err(DataError::NotMounted));
        assert_eq!(mount.generation(), None);
        let mut second = Mem::formatted(512, 40);
        mount.mount(&mut second).unwrap();
        let new = mount.open(&mut second, 1, "/data/a", Mode::Create).unwrap();
        assert_eq!(old.slot, new.slot);
        assert_ne!(old.generation, new.generation);
        assert_eq!(mount.write(1, old, b"x"), Err(DataError::StaleDescriptor));
        assert_eq!(contents(&mut disk, "/data/a"), Some(b"old disk".to_vec()));
    }

    #[test]
    fn an_exiting_process_leaves_the_old_file_whole() {
        let mut dev = Mem::formatted(512, 40);
        let mut mount = mounted(&mut dev);
        put(&mut mount, &mut dev, 1, "/data/a", b"committed");
        let fd = mount.open(&mut dev, 5, "/data/a", Mode::ReadWrite).unwrap();
        mount.write(5, fd, b"HALF").unwrap();
        let created = mount.open(&mut dev, 5, "/data/new", Mode::Create).unwrap();
        mount.write(5, created, b"never synced").unwrap();
        let other = mount.open(&mut dev, 6, "/data/a", Mode::Read).unwrap();
        let writes = dev.writes;
        assert_eq!(mount.close_all(5), Ok((2, 2)));
        assert_eq!(dev.writes, writes);
        // Nothing of the exited process's copies stays in its slots.
        assert!(mount.open.iter().filter(|o| !o.used).all(|o| o.bytes.iter().all(|&b| b == 0)));
        assert_eq!(mount.tell(6, other), Ok(0));
        mount.close(&mut dev, 6, other).unwrap();
        assert_eq!(contents(&mut dev, "/data/a").unwrap(), b"committed");
        assert_eq!(contents(&mut dev, "/data/new"), None);
        // A file created by opening it and closed unchanged still exists.
        let empty = mount.open(&mut dev, 7, "/data/empty", Mode::Create).unwrap();
        mount.close(&mut dev, 7, empty).unwrap();
        assert_eq!(contents(&mut dev, "/data/empty").unwrap(), b"");
        // discard reports what it dropped.
        let fd = mount.open(&mut dev, 7, "/data/a", Mode::ReadWrite).unwrap();
        assert_eq!(mount.discard(7, fd), Ok(false));
        let fd = mount.open(&mut dev, 7, "/data/a", Mode::ReadWrite).unwrap();
        mount.truncate(7, fd, 3).unwrap();
        assert_eq!(mount.discard(7, fd), Ok(true));
        assert_eq!(contents(&mut dev, "/data/a").unwrap(), b"committed");
    }

    #[test]
    fn a_power_cut_at_any_write_of_a_sync_leaves_old_or_new() {
        let old: Vec<u8> = (0..1300u32).map(|i| (i * 7) as u8).collect();
        let new: Vec<u8> = (0..2100u32).map(|i| (i * 13 + 1) as u8).collect();
        let mut base = Mem::formatted(512, 40);
        let mut mount = mounted(&mut base);
        put(&mut mount, &mut base, 1, "/data/doc", &old);
        put(&mut mount, &mut base, 1, "/data/other", b"untouched");
        drop(mount);
        let mut saw_old = 0;
        let mut saw_new = 0;
        for cut in 0..16 {
            let mut dev = base.clone();
            let mut mount = mounted(&mut dev);
            let fd = mount.open(&mut dev, 1, "/data/doc", Mode::ReadWrite).unwrap();
            mount.truncate(1, fd, 0).unwrap();
            mount.write(1, fd, &new).unwrap();
            dev.writes_left = Some(cut);
            let result = mount.sync(&mut dev, 1, fd);
            let mut after = dev.powered_again();
            let seen = contents(&mut after, "/data/doc").unwrap();
            assert_eq!(contents(&mut after, "/data/other").unwrap(), b"untouched");
            if result.is_ok() {
                assert_eq!(seen, new, "cut {cut}: a finished sync is durable");
                saw_new += 1;
                continue;
            }
            assert!(seen == old || seen == new, "cut {cut}: mixed contents");
            if seen == old { saw_old += 1 } else { saw_new += 1 }
            if result == Err(DataError::Fs(wolffs::Error::Remount)) {
                // Nothing that reaches the disk runs until the disk is read
                // again; the descriptor keeps its copy and can store it.
                assert_eq!(mount.sync(&mut dev, 1, fd), Err(DataError::Fs(wolffs::Error::Remount)));
                assert_eq!(mount.unlink(&mut dev, "/data/other"), Err(DataError::Fs(wolffs::Error::Remount)));
                assert_eq!(mount.open(&mut dev, 2, "/data/other", Mode::Read).err(), Some(DataError::Fs(wolffs::Error::Remount)));
                assert_eq!(mount.open(&mut dev, 2, "/data/fresh", Mode::Create).err(), Some(DataError::Fs(wolffs::Error::Remount)));
                assert_eq!(mount.mount(&mut after), Err(DataError::Busy));
                mount.remount(&mut after).unwrap();
                mount.close(&mut after, 1, fd).unwrap();
                assert_eq!(contents(&mut after, "/data/doc").unwrap(), new);
            } else {
                assert_eq!(result, Err(DataError::Fs(wolffs::Error::Io)), "cut {cut}");
                mount.remount(&mut after).unwrap();
                mount.close(&mut after, 1, fd).unwrap();
                assert_eq!(contents(&mut after, "/data/doc").unwrap(), new);
            }
        }
        assert!(saw_old > 0 && saw_new > 0, "old {saw_old} new {saw_new}");
    }

    #[test]
    fn unlink_waits_for_every_descriptor_and_corruption_is_reported() {
        let mut dev = Mem::formatted(512, 40);
        let mut mount = mounted(&mut dev);
        put(&mut mount, &mut dev, 1, "/data/a", b"aaaa");
        put(&mut mount, &mut dev, 1, "/data/b", b"bbbb");
        let fd = mount.open(&mut dev, 2, "/data/a", Mode::Read).unwrap();
        assert_eq!(mount.unlink(&mut dev, "/data/a"), Err(DataError::Busy));
        mount.close(&mut dev, 2, fd).unwrap();
        mount.unlink(&mut dev, "/data/a").unwrap();
        assert_eq!(contents(&mut dev, "/data/a"), None);
        assert_eq!(mount.unlink(&mut dev, "/data/a"), Err(DataError::Fs(wolffs::Error::NotFound)));
        let mut listed = Vec::new();
        assert_eq!(mount.each(|path, size| listed.push((path.to_string(), size))), Ok(1));
        assert_eq!(listed, [("/data/b".to_string(), 4)]);
        // Change one byte of b's contents on the disk.
        let entry = mount.volume.as_ref().unwrap().find("b").unwrap();
        dev.disk[entry.first as usize * 512] ^= 1;
        assert_eq!(mount.open(&mut dev, 2, "/data/b", Mode::Read), Err(DataError::Fs(wolffs::Error::Corrupt)));
        assert_eq!(mount.open_count(), 0);
        assert!(mount.open.iter().all(|o| o.bytes.iter().all(|&b| b == 0)));
    }

    #[test]
    fn sizes_are_bounded_by_the_descriptor() {
        let mut dev = Mem::formatted(512, 40);
        let mut mount = mounted(&mut dev);
        let fd = mount.open(&mut dev, 1, "/data/big", Mode::Create).unwrap();
        mount.write(1, fd, &[7; 3000]).unwrap();
        assert_eq!(mount.write(1, fd, b"x"), Err(DataError::TooLarge));
        mount.seek(1, fd, 2999).unwrap();
        assert_eq!(mount.write(1, fd, b"yz"), Err(DataError::TooLarge));
        assert_eq!(mount.size(1, fd), Ok(3000));
        assert_eq!(mount.seek(1, fd, 3001), Err(DataError::InvalidSeek));
        assert_eq!(mount.truncate(1, fd, 3001), Err(DataError::InvalidSeek));
        mount.close(&mut dev, 1, fd).unwrap();
        assert_eq!(contents(&mut dev, "/data/big").unwrap(), vec![7; 3000]);
        // A file written by a bigger mount is refused, not cut.
        let mut small = Box::new(DataMount::<1, 100>::new());
        small.mount(&mut dev).unwrap();
        assert_eq!(small.open(&mut dev, 1, "/data/big", Mode::Read), Err(DataError::TooLarge));
        // Truncate keeps the cursor inside the file and clears what it cut.
        let fd = mount.open(&mut dev, 1, "/data/big", Mode::ReadWrite).unwrap();
        mount.seek(1, fd, 3000).unwrap();
        mount.truncate(1, fd, 10).unwrap();
        assert_eq!(mount.tell(1, fd), Ok(10));
        assert_eq!(mount.read(1, fd, &mut [0; 4]), Ok(0));
        assert_eq!(mount.seek(1, fd, 11), Err(DataError::InvalidSeek));
        assert!(mount.open[fd.slot].bytes[10..].iter().all(|&b| b == 0));
        mount.write(1, fd, b"!").unwrap();
        mount.close(&mut dev, 1, fd).unwrap();
        let mut want = vec![7; 10];
        want.push(b'!');
        assert_eq!(contents(&mut dev, "/data/big").unwrap(), want);
    }
}
