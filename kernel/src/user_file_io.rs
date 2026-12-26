//! Bounded WolfOS user-facing VFS syscall backend (P2 contract stage).
//!
//! Syscall register convention reserved for the next isolated CPL3 gate:
//!   5 WRITE_PTR (already proven by #76), 6 OPEN_RO, 7 READ, 8 CLOSE.
//!   OPEN_RO: RDI=user path VA, RSI=path byte count (no trailing NUL).
//!   READ: RDI=opaque fd, RSI=user destination VA, RDX=byte count.
//!   CLOSE: RDI=opaque fd, RSI=RDX=0.
//!   All return RAX: nonnegative success or negative errno encoded as u64.
//!
//! The caller MUST supply physical access limited to its own CR3 tables
//! and PMM-owned leaves (as in #76), with IRQs disabled / memory pinned
//! for the entire call. No untrusted virtual address is dereferenced.
//! This module is pure plumbing, not a connected hardware INT80 handler:
//! no generic concurrent processes, user fault recovery or stable POSIX ABI.
//!
//! The calls work on any `FileTable`: the in-memory `vfs::Vfs`, or a
//! `Routed` pair that sends one path prefix (such as `/data/`) to a second
//! table. Every handle names its table, slot and generation, and every
//! operation is checked again by the table that owns it.
#[cfg(any(test, feature = "user-copy-smoke", feature = "user-file-io-smoke", wolfos_desktop))]
use crate::user_copy::{self, MAX_COPY};
use wolfos_model::vfs::{Mode, Vfs, VfsError, MAX_OPEN};
pub use wolfos_model::vfs::Descriptor;

pub const SYS_OPEN_RO: u64 = 6;
pub const SYS_READ: u64 = 7;
pub const SYS_CLOSE: u64 = 8;
pub const MAX_PATH_BYTES: usize = 63;

pub const ENOENT: i64 = -2;
pub const EIO: i64 = -5;
pub const EBADF: i64 = -9;
pub const EACCES: i64 = -13;
pub const EFAULT: i64 = -14;
pub const EBUSY: i64 = -16;
pub const EINVAL: i64 = -22;
pub const EMFILE: i64 = -24;
#[cfg(test)]
pub const EFBIG: i64 = -27;
#[cfg(test)]
pub const ENODEV: i64 = -19;

/// A PID-owned descriptor table that user file calls can reach.
/// Errors are negative errno values.
pub trait FileTable {
    /// Descriptor slots, numbered from 0. At most 256: a handle keeps the
    /// slot in its low 8 bits.
    const SLOTS: usize;
    /// Open `path` read-only for `pid`.
    fn open_read(&mut self, pid: u64, path: &str) -> Result<Descriptor, i64>;
    /// The path a live descriptor of `pid` has open.
    fn path(&self, pid: u64, fd: Descriptor) -> Result<&str, i64>;
    fn tell(&self, pid: u64, fd: Descriptor) -> Result<usize, i64>;
    fn seek(&mut self, pid: u64, fd: Descriptor, offset: usize) -> Result<(), i64>;
    fn read(&mut self, pid: u64, fd: Descriptor, dst: &mut [u8]) -> Result<usize, i64>;
    fn close(&mut self, pid: u64, fd: Descriptor) -> Result<(), i64>;
    /// On process exit: release every descriptor of `pid`. Returns how many.
    fn close_all(&mut self, pid: u64) -> Result<usize, i64>;
}

fn errno_of(error: VfsError) -> i64 {
    match error {
        VfsError::InvalidPid | VfsError::InvalidPath | VfsError::InvalidSeek => EINVAL,
        VfsError::StaleDescriptor => EBADF,
        VfsError::PermissionDenied => EACCES,
        VfsError::Full | VfsError::GenerationExhausted => EMFILE,
        VfsError::Busy => EBUSY,
        VfsError::Backend(_) => ENOENT,
    }
}

impl<const FILES: usize, const CAP: usize> FileTable for Vfs<FILES, CAP> {
    const SLOTS: usize = MAX_OPEN;
    fn open_read(&mut self, pid: u64, path: &str) -> Result<Descriptor, i64> {
        self.open(pid, path, Mode::Read).map_err(errno_of)
    }
    fn path(&self, pid: u64, fd: Descriptor) -> Result<&str, i64> {
        self.descriptor_path(pid, fd).map_err(errno_of)
    }
    fn tell(&self, pid: u64, fd: Descriptor) -> Result<usize, i64> {
        Vfs::tell(self, pid, fd).map_err(errno_of)
    }
    fn seek(&mut self, pid: u64, fd: Descriptor, offset: usize) -> Result<(), i64> {
        Vfs::seek(self, pid, fd, offset).map_err(errno_of)
    }
    fn read(&mut self, pid: u64, fd: Descriptor, dst: &mut [u8]) -> Result<usize, i64> {
        Vfs::read(self, pid, fd, dst).map_err(errno_of)
    }
    fn close(&mut self, pid: u64, fd: Descriptor) -> Result<(), i64> {
        Vfs::close(self, pid, fd).map_err(errno_of)
    }
    fn close_all(&mut self, pid: u64) -> Result<usize, i64> {
        Vfs::close_all(self, pid).map_err(errno_of)
    }
}

/// Two tables behind one handle space: paths that start with `prefix` go
/// to `mount`, its directory root cannot shadow a regular file, and other
/// paths go to `root`. `mount`'s slots are numbered
/// after `root`'s, so a handle always reaches the table that opened it.
#[cfg(test)]
pub struct Routed<'a, R: ?Sized, M: ?Sized> {
    pub root: &'a mut R,
    pub mount: &'a mut M,
    /// Must end in `/`, so `/database` never reaches a `/data/` mount.
    pub prefix: &'static str,
}

#[cfg(test)]
impl<R: FileTable + ?Sized, M: FileTable + ?Sized> Routed<'_, R, M> {
    #[cfg(test)]
    fn split(fd: Descriptor) -> Result<(bool, Descriptor), i64> {
        if fd.slot < R::SLOTS {
            Ok((false, fd))
        } else if fd.slot - R::SLOTS < M::SLOTS {
            Ok((true, Descriptor { slot: fd.slot - R::SLOTS, generation: fd.generation }))
        } else {
            Err(EBADF)
        }
    }
}

#[cfg(test)]
impl<R: FileTable + ?Sized, M: FileTable + ?Sized> FileTable for Routed<'_, R, M> {
    const SLOTS: usize = R::SLOTS + M::SLOTS;
    fn open_read(&mut self, pid: u64, path: &str) -> Result<Descriptor, i64> {
        let Some(mount_root) = self.prefix.strip_suffix('/') else { return Err(EINVAL) };
        let Some(relative) = mount_root.strip_prefix('/') else { return Err(EINVAL) };
        if wolfos_model::vfs_path::wolf_relative(relative).is_none() { return Err(EINVAL) }
        // The path naming the mount itself is a directory, never a root
        // backend file even if one existed before the mount was attached.
        if path == mount_root { return Err(ENOENT) }
        if path.starts_with(self.prefix) {
            let fd = self.mount.open_read(pid, path)?;
            Ok(Descriptor { slot: fd.slot + R::SLOTS, generation: fd.generation })
        } else {
            self.root.open_read(pid, path)
        }
    }
    fn path(&self, pid: u64, fd: Descriptor) -> Result<&str, i64> {
        match Self::split(fd)? {
            (false, fd) => self.root.path(pid, fd),
            (true, fd) => self.mount.path(pid, fd),
        }
    }
    fn tell(&self, pid: u64, fd: Descriptor) -> Result<usize, i64> {
        match Self::split(fd)? {
            (false, fd) => self.root.tell(pid, fd),
            (true, fd) => self.mount.tell(pid, fd),
        }
    }
    fn seek(&mut self, pid: u64, fd: Descriptor, offset: usize) -> Result<(), i64> {
        match Self::split(fd)? {
            (false, fd) => self.root.seek(pid, fd, offset),
            (true, fd) => self.mount.seek(pid, fd, offset),
        }
    }
    fn read(&mut self, pid: u64, fd: Descriptor, dst: &mut [u8]) -> Result<usize, i64> {
        match Self::split(fd)? {
            (false, fd) => self.root.read(pid, fd, dst),
            (true, fd) => self.mount.read(pid, fd, dst),
        }
    }
    fn close(&mut self, pid: u64, fd: Descriptor) -> Result<(), i64> {
        match Self::split(fd)? {
            (false, fd) => self.root.close(pid, fd),
            (true, fd) => self.mount.close(pid, fd),
        }
    }
    /// Both tables are always cleaned, even when the first one fails.
    fn close_all(&mut self, pid: u64) -> Result<usize, i64> {
        let root = self.root.close_all(pid);
        let mount = self.mount.close_all(pid);
        Ok(root? + mount?)
    }
}

fn negative(errno: i64) -> u64 { errno as u64 }


// 8 low bits for slot; 56 high bits for generation. The VFS checks both
// the generation AND owner PID on EVERY operation; handles never expose
// a live kernel memory address.
fn encode_fd<T: FileTable + ?Sized>(fd: Descriptor) -> Option<u64> {
    if fd.slot >= T::SLOTS || fd.slot >= 256
        || fd.generation == 0 || fd.generation > (u64::MAX >> 8)
    { return None }
    Some((fd.generation << 8) | fd.slot as u64)
}
fn decode_fd<T: FileTable + ?Sized>(handle: u64) -> Option<Descriptor> {
    let slot = (handle & 255) as usize;
    let generation = handle >> 8;
    if slot >= T::SLOTS || generation == 0 { return None }
    Some(Descriptor { slot, generation })
}

/// Copy an explicitly counted user pathname through the #76 4-level
/// page-table walker, then open read-only in the PID-owned table.
/// A failed descriptor encoding is rolled back instead of leaking a slot.
#[cfg(any(test, feature = "user-copy-smoke", feature = "user-file-io-smoke", wolfos_desktop))]
pub fn open_read_only<T: FileTable + ?Sized>(
    fs: &mut T,
    pid: u64,
    root: u64,
    path_va: u64,
    path_len: u64,
    authorized_path: &str,
    pte: impl FnMut(u64) -> Option<u64>,
    read_phys: impl FnMut(u64) -> Option<u8>,
) -> u64 {
    let Ok(len) = usize::try_from(path_len) else { return negative(EINVAL) };
    if len == 0 || len > MAX_PATH_BYTES || pid == 0 {
        return negative(EINVAL)
    }
    let mut path = [0u8; MAX_PATH_BYTES];
    if user_copy::copy_from(root, path_va, &mut path[..len], pte, read_phys).is_err() {
        return negative(EFAULT)
    }
    // Preserve the strict ASCII slash/path policy from RamFS rather than
    // silently accepting lossy UTF-8 or NUL-terminated ambiguous strings.
    if !path[..len].is_ascii() || path[..len].contains(&0) {
        return negative(EINVAL)
    }
    let Ok(name) = core::str::from_utf8(&path[..len]) else {
        return negative(EINVAL)
    };
    // Check the exact path copied from the verified user page table before
    // allocating a descriptor. Prefix matches are NEVER sufficient.
    if name != authorized_path { return negative(EACCES) }
    let token = match fs.open_read(pid, name) {
        Ok(fd) => fd,
        Err(errno) => return negative(errno),
    };
    if let Some(handle) = encode_fd::<T>(token) { handle }
    else {
        let _ = fs.close(pid, token);
        negative(EMFILE)
    }
}

/// Canonical pathname on a validated PID-owned live descriptor. The caller
/// enforces its current policy lease against this pathname on EVERY READ.
pub fn read_target_path<T: FileTable + ?Sized>(
    fs: &T, pid: u64, handle: u64,
) -> Result<&str, u64> {
    let token = decode_fd::<T>(handle).ok_or_else(|| negative(EBADF))?;
    fs.path(pid, token).map_err(negative)
}

/// Read up to #76's maximum buffer size, transferring only through
/// copy_to's checked user PTE walk. On failure the VFS cursor is restored
/// to avoid consuming bytes from a rejected user destination.
/// No partial-copy guarantee can be made if caller permits concurrent
/// page-table remapping; this contract explicitly forbids that.
#[cfg(any(test, feature = "user-copy-smoke", feature = "user-file-io-smoke", wolfos_desktop))]
pub fn read_into_user<T: FileTable + ?Sized>(
    fs: &mut T,
    pid: u64,
    handle: u64,
    root: u64,
    dst_va: u64,
    count: u64,
    pte: impl FnMut(u64) -> Option<u64>,
    write_phys: impl FnMut(u64, Option<u8>) -> Option<u8>,
) -> u64 {
    let Some(token) = decode_fd::<T>(handle) else { return negative(EBADF) };
    let Ok(len) = usize::try_from(count) else { return negative(EINVAL) };
    if len > MAX_COPY { return negative(EINVAL) }
    let cursor = match fs.tell(pid, token) {
        Ok(x) => x,
        Err(errno) => return negative(errno),
    };
    if len == 0 { return 0 }
    let mut staging = [0u8; MAX_COPY];
    let n = match fs.read(pid, token, &mut staging[..len]) {
        Ok(n) => n,
        Err(errno) => return negative(errno),
    };
    if n == 0 { return 0 }
    if user_copy::copy_to(root, dst_va, &staging[..n], pte, write_phys).is_err() {
        // Real VFS remains serialized for this operation; a later
        // concurrent implementation needs per-open locking and pinning.
        if fs.seek(pid, token, cursor).is_err() { return negative(EIO) }
        return negative(EFAULT)
    }
    n as u64
}

/// PID-scoped opaque descriptor release. Call FileTable::close_all(pid)
/// at exit.
pub fn close_handle<T: FileTable + ?Sized>(
    fs: &mut T, pid: u64, handle: u64,
) -> u64 {
    let Some(token) = decode_fd::<T>(handle) else { return negative(EBADF) };
    match fs.close(pid, token) {
        Ok(()) => 0,
        Err(errno) => negative(errno),
    }
}
