//! The file calls Ring 3 programs make on the desktop (ADR-0343).
//!
//! A program asks with INT 0x80: OPEN (6: path address, path length),
//! READ (7: descriptor, buffer address, byte count) and CLOSE (8:
//! descriptor). `user_app` stops the program's slice with the call
//! pending; the desktop answers it between slices through `AppFiles`,
//! which reads the mounted VFS and touches the program's memory only through
//! `UserMemory` (page walks over the process's own frames, never a raw
//! user pointer). Then the program resumes with the answer in RAX.
//!
//! Permissions (ADR-0345): a program reads the mounted filesystems, but
//! writes only in its own folder, `data/NAME/`. A *confined* program
//! (ADR-0417: one installed from a package that was granted no file
//! read) may OPEN and LIST only inside its own folder, too. CREATE (24: name, length)
//! opens a new version of one file there, WRITE (25: descriptor, buffer,
//! count) adds to it, and CLOSE saves the whole file in one WolfFS
//! transaction, so the old version stays until the new one is complete.
//! REMOVE, RENAME and MAKE_FOLDER change what is in that folder, and
//! FILE_INFO describes one entry (ADR-0442). Paths are relative to the volume's
//! root (to the program's folder for the calls that change it); `.` and `..` are refused, so
//! a program cannot name anything outside. Each process has its own
//! descriptors. Readers hold an immutable open-time snapshot, and only one
//! writer may stage each path. Files over `WHOLE` stay on the volume, which
//! holds them as they were (ADR-0532). A descriptor of another process, or one already closed
//! (its slot reused), is refused. Errors are negative errno values in
//! RAX, as in the base ABI.

pub const SYS_OPEN: u64 = 6;
pub const SYS_READ: u64 = 7;
pub const SYS_CLOSE: u64 = 8;
pub const SYS_CREATE: u64 = 24;
pub const SYS_WRITE: u64 = 25;
/// SEEK (26: descriptor, offset, whence 0 start / 1 here / 2 end): the new
/// read position, within the file (ADR-0354).
pub const SYS_SEEK: u64 = 26;
/// LIST (27: path, length | first entry << 16, buffer): a folder's
/// entries from the first one asked for, one a line, a folder's with `/`
/// after it, as many whole lines as fit `LIST_BYTES`; the bytes written
/// (ADR-0354). The path `/` is the volume's root. With `LIST_WIDE` in the
/// second word as many as fit `WIDE_BYTES`, which every name does; one that
/// does not fit the smaller buffer is -EFBIG there (ADR-0564).
pub const SYS_LIST: u64 = 27;
/// REMOVE (77: name, length): the file, or the empty folder, of that name
/// in the program's own folder (ADR-0442).
pub const SYS_REMOVE: u64 = 77;
/// RENAME (78: name, length | new length << 16, new name): both in the
/// program's own folder. A file already there is replaced, in the same
/// transaction, so a reader finds the old one or the new one.
pub const SYS_RENAME: u64 = 78;
/// MAKE_FOLDER (79: name, length): in the program's own folder.
pub const SYS_MAKE_FOLDER: u64 = 79;
/// FILE_INFO (80: path, length, 16-byte record): the size (u64), then
/// `INFO_FOLDER` and `INFO_OWN` bits (u64).
pub const SYS_FILE_INFO: u64 = 80;
/// SYNC (88: ticks): waits at most that long until every change made before is
/// on the disk, this program's saved files among them: 0; -EAGAIN if it takes
/// longer, -EIO if the disk failed, -ENODEV if the files are only in memory
/// (ADR-0482). CLOSE saves a file so that a reader finds the old or the new
/// one whatever happens; only SYNC says that the new one stays.
pub const SYS_SYNC: u64 = 88;
/// VOLUME_ROOM (105: `ROOM_ALL` or `ROOM_FREE`, 0, 0): KiB of the volume programs
/// write on; -EIO if it can't be read (ADR-0563).
pub const SYS_VOLUME_ROOM: u64 = 105;
pub const ROOM_ALL: u64 = 0;
pub const ROOM_FREE: u64 = 1;
pub const INFO_BYTES: usize = 16;
/// With this in the length, a third u64 follows: when it was last written,
/// in seconds since 1970, or 0 if that is not known (ADR-0516).
pub const INFO_DATE: u64 = 1 << 16;
/// It is a folder; its size is 0.
pub const INFO_FOLDER: u64 = 1;
/// It is in the program's own folder, where the program may change it.
pub const INFO_OWN: u64 = 2;
/// The buffer LIST fills, and the one it does with `LIST_WIDE`.
pub const LIST_BYTES: usize = 256;
pub const WIDE_BYTES: usize = 1024;
pub const LIST_WIDE: u64 = 1 << 32;
/// The largest file that is kept here whole while it is open (ADR-0440). Where
/// the volume takes files in parts (ADR-0532) only `WHOLE` is.
pub const MAX_FILE: usize = 4 * 1024 * 1024;
/// Open files' contents are kept in pieces of this size from one pool, so
/// a small file takes little of it.
pub const CHUNK: usize = 4096;
const FILE_CHUNKS: usize = MAX_FILE / CHUNK;
/// A larger file is read from the volume as the program asks for it, and goes
/// there so much at a time while it is written (ADR-0532).
pub const WHOLE: usize = 1024 * 1024;
/// What is brought from the disk at once for a program that reads on.
const WINDOW: u64 = 64 * 1024;
/// Parts of a file that are checked before the desktop goes on.
const CHECKS: usize = 8;
/// The folder every program writes in, one folder per program name.
pub const DATA: &str = "data";
/// Longest path OPEN takes, in bytes.
pub const MAX_PATH: usize = wolfos_model::vfs_path::WOLF_PATH_BYTES + 1;
/// Most bytes one READ or WRITE moves.
pub const MAX_READ: usize = CHUNK;

pub const ENOENT: u64 = (-2i64) as u64;
pub const EIO: u64 = (-5i64) as u64;
pub const EAGAIN: u64 = (-11i64) as u64;
pub const ENODEV: u64 = (-19i64) as u64;
pub const EBADF: u64 = (-9i64) as u64;
pub const ENOMEM: u64 = (-12i64) as u64;
pub const EACCES: u64 = (-13i64) as u64;
pub const EFAULT: u64 = (-14i64) as u64;
pub const EBUSY: u64 = (-16i64) as u64;
pub const EEXIST: u64 = (-17i64) as u64;
pub const EISDIR: u64 = (-21i64) as u64;
pub const EINVAL: u64 = (-22i64) as u64;
pub const EMFILE: u64 = (-24i64) as u64;
pub const EFBIG: u64 = (-27i64) as u64;
pub const ENOSPC: u64 = (-28i64) as u64;
pub const ENOSYS: u64 = (-38i64) as u64;
pub const ENOTEMPTY: u64 = (-39i64) as u64;

/// The longest SYNC, as other calls that wait (10 s).
pub const MAX_WAIT: u64 = 1000;

/// The change each SYNC under way waits for. A process makes one call at a
/// time, so `N` processes need as many.
pub struct Syncs<const N: usize>([Option<(u64, u64)>; N]);

impl<const N: usize> Syncs<N> {
    pub const fn new() -> Self {
        Self([None; N])
    }

    /// Answer `pid`'s call, made at tick `since`; it is `now`. `None` to be
    /// asked again. `progress` is `None` without a disk.
    pub fn call(&mut self, pid: u64, args: [u64; 3], (since, now): (u64, u64), progress: Option<Progress>) -> Option<u64> {
        let [ticks, 0, 0] = args else { return Some(EINVAL) };
        if ticks > MAX_WAIT {
            return Some(EINVAL);
        }
        let Some(progress) = progress else { return Some(ENODEV) };
        let mark = self.0.iter().flatten().find(|wait| wait.0 == pid).map_or(progress.given, |wait| wait.1);
        let answer = match progress.stays(mark) {
            Some(true) => 0,
            Some(false) => EIO,
            None if now.saturating_sub(since) >= ticks => EAGAIN,
            None => {
                if !self.0.iter().flatten().any(|wait| wait.0 == pid) {
                    let Some(place) = self.0.iter_mut().find(|place| place.is_none()) else { return Some(ENOMEM) };
                    *place = Some((pid, mark));
                }
                return None;
            }
        };
        self.ended(pid);
        Some(answer)
    }

    /// `pid` waits for nothing any more.
    pub fn ended(&mut self, pid: u64) {
        for place in self.0.iter_mut().filter(|place| place.is_some_and(|wait| wait.0 == pid)) {
            *place = None;
        }
    }
}

/// A process's memory, reached by its own page tables.
pub trait UserMemory {
    /// Fill `dst` from user address `addr`; false if any byte is not
    /// mapped readable for the program.
    fn read(&mut self, addr: u64, dst: &mut [u8]) -> bool;
    /// Store `src` at user address `addr`; false, with nothing written,
    /// if any byte is not mapped writable for the program.
    fn write(&mut self, addr: u64, src: &[u8]) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    /// A mounted backend refuses modifications.
    Permission,
    NotFound,
    Folder,
    TooLarge,
    /// The volume could not be read or written.
    Io,
    /// No room left on the volume.
    Full,
    /// The name is taken.
    Exists,
    /// A folder that still holds something.
    NotEmpty,
    /// A folder cannot go into itself, or too deep.
    BadPlace,
}

pub use wolfos_model::write_behind::Progress;

#[path = "desktop_vfs.rs"]
pub mod mount;

/// Where the files are: the desktop VFS backends.
pub trait Store {
    /// The whole file at `path` into `out`; its length.
    fn read_file(&mut self, path: &str, out: &mut [u8]) -> Result<usize, Fail>;
    /// Make the folder at `path`, if it is not there yet.
    fn make_folder(&mut self, path: &str) -> Result<(), Fail>;
    /// Replace or make the file at `path`, in one transaction.
    fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), Fail>;
    /// Each entry of the folder at `path` (`""` is the root), in the
    /// order WolfFiles shows them: its name and whether it is a folder.
    fn list(&mut self, path: &str, each: &mut dyn FnMut(&str, bool)) -> Result<(), Fail>;
    /// Remove the file or empty folder at `path`, in one transaction.
    fn remove(&mut self, path: &str) -> Result<(), Fail>;
    /// Give `from` the path `to`, in one transaction; a file there is
    /// replaced by a file. `BadPlace` for a folder into itself.
    fn rename(&mut self, from: &str, to: &str) -> Result<(), Fail>;
    /// The size of what is at `path`, and whether it is a folder.
    fn info(&mut self, path: &str) -> Result<(u64, bool), Fail>;
    /// When what is at `path` was last written, in seconds since 1970, if
    /// that is known (ADR-0516).
    fn changed(&mut self, _path: &str) -> Option<u64> {
        None
    }
    /// KiB of the volume programs write on: all, and free.
    fn volume_room(&mut self) -> Option<(u64, u64)>;
    /// Whether `read_file` of `path` would not wait for the disk (ADR-0481).
    /// If not, it is on its way: ask again as `who`.
    fn ready(&mut self, _who: u64, _path: &str) -> bool {
        true
    }
    /// Whether a file of `bytes` can be written without waiting.
    fn room(&mut self, _who: u64, _bytes: usize) -> bool {
        true
    }
    /// Files in parts, if the volume `path` is on, or for `None` the one
    /// programs write on, has them.
    fn parts(&mut self, _path: Option<&str>) -> Option<&mut dyn Parts> {
        None
    }
}

/// How the check of a file that is being opened went on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checked {
    /// The next part is on its way from the disk.
    Waits,
    Went,
    Whole,
}

/// Files of any size, a part at a time (ADR-0532). What is held is known by a
/// number that is never 0.
pub trait Parts {
    /// Hold the file at `path` as it is now, whatever happens to it; its
    /// number and size. Not to be read before `check` found it whole.
    fn hold(&mut self, path: &str) -> Result<(u64, u64), Fail>;
    fn check(&mut self, who: u64, id: u64) -> Result<Checked, Fail>;
    /// Whether `read` of that would not wait for the disk.
    fn ready(&mut self, who: u64, id: u64, offset: u64, len: usize) -> bool;
    fn read(&mut self, id: u64, offset: u64, out: &mut [u8]) -> Result<usize, Fail>;
    /// Begin a file nobody sees before `finish`.
    fn draft(&mut self) -> Result<u64, Fail>;
    /// Add to it: whole chunks, but for the last time. All or nothing.
    fn append(&mut self, id: u64, data: &[u8]) -> Result<(), Fail>;
    /// Put it at `path`, in one transaction. It is held no longer then.
    fn finish(&mut self, id: u64, path: &str) -> Result<(), Fail>;
    fn let_go(&mut self, id: u64);
}

/// A file being opened by a process, which makes one call at a time; `pid` 0
/// is a free place.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Opening {
    pid: u64,
    id: u64,
    size: u64,
    /// The errno it ends with, once that is known.
    failed: u64,
}

#[derive(Clone, Copy)]
struct Open {
    pid: u64,
    path: [u8; PATH_BYTES],
    len: usize,
    /// Read position, or for a file being written, the bytes so far.
    offset: usize,
    generation: u64,
    /// Snapshot length for a reader, independent of later volume changes.
    snapshot_len: usize,
    writer: bool,
    /// Its number, if the volume holds it (ADR-0532); else 0.
    part: u64,
    /// The bytes from its start that are with the volume, not in chunks.
    away: usize,
}

impl Open {
    fn path(&self) -> &str {
        core::str::from_utf8(&self.path[..self.len]).unwrap_or("")
    }

    /// How many bytes of it are kept.
    fn bytes(&self) -> usize {
        (if self.writer { self.offset } else { self.snapshot_len }) - self.away
    }
}

/// A complete canonical WolfFS path within the volume.
pub const PATH_BYTES: usize = wolfos_model::vfs_path::WOLF_PATH_BYTES;

/// What a program did to an entry of its folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Did {
    Saved,
    Removed,
    /// The path is the new one.
    Renamed,
    MadeFolder,
}

/// A change a program made to the volume, for the desktop to report.
#[derive(Clone, Copy)]
pub struct Saved {
    pub pid: u64,
    pub did: Did,
    pub bytes: usize,
    path: [u8; PATH_BYTES],
    len: usize,
}

impl Saved {
    pub fn path(&self) -> &str {
        core::str::from_utf8(&self.path[..self.len]).unwrap_or("")
    }
}

/// Every process's open files, `N` at most in all; `W` of them may be
/// files being written. Together they hold at most `C` chunks.
pub struct AppFiles<const N: usize, const W: usize, const C: usize> {
    open: [Option<Open>; N],
    pool: Pool<C>,
    /// The chunks each open file holds, in order; how many follows from
    /// its length.
    chunks: [[u16; FILE_CHUNKS]; N],
    generation: u64,
    saved: Option<Saved>,
    /// Processes that read only their own folder; 0 is a free place.
    confined: [u64; CONFINED],
    opening: [Opening; CONFINED],
    /// What ended processes held: the volume is told with the next call.
    dropped: [u64; 2 * CONFINED],
}

struct Pool<const C: usize> {
    bytes: [[u8; CHUNK]; C],
    used: [bool; C],
}

impl<const C: usize> Pool<C> {
    fn free(&self) -> usize {
        self.used.iter().filter(|used| !**used).count()
    }

    fn take(&mut self) -> Option<u16> {
        let at = self.used.iter().position(|used| !used)?;
        self.used[at] = true;
        u16::try_from(at).ok()
    }

    /// Give a chunk back, wiped: the next file must not see it.
    fn give(&mut self, at: u16) {
        self.bytes[usize::from(at)].fill(0);
        self.used[usize::from(at)] = false;
    }
}

/// The parts of `[start, start + len)` that lie in one chunk each: which
/// chunk of the file, where in it, and how many bytes.
fn pieces(start: usize, len: usize) -> impl Iterator<Item = (usize, usize, usize)> {
    let end = start + len;
    let mut at = start;
    core::iter::from_fn(move || {
        let take = (CHUNK - at % CHUNK).min(end - at);
        let piece = (at / CHUNK, at % CHUNK, take);
        at += take;
        (take != 0).then_some(piece)
    })
}

/// A path in a program's own folder.
struct OwnPath {
    bytes: [u8; PATH_BYTES],
    len: usize,
    /// The bytes of it that name the program's folder.
    folder: usize,
}

impl OwnPath {
    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }

    fn program(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.folder]).unwrap_or("")
    }
}

/// How many confined processes there can be at once.
pub const CONFINED: usize = 16;

/// Whether `path` is the folder `data/program` or inside it.
fn own_folder(path: &str, program: &str) -> bool {
    path.strip_prefix(DATA)
        .and_then(|rest| rest.strip_prefix('/'))
        .and_then(|rest| rest.strip_prefix(program))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

impl<const N: usize, const W: usize, const C: usize> AppFiles<N, W, C> {
    #[cfg(test)]
    pub const fn new() -> Self {
        const { assert!(C <= u16::MAX as usize) };
        Self { open: [None; N], pool: Pool { bytes: [[0; CHUNK]; C], used: [false; C] },
            chunks: [[0; FILE_CHUNKS]; N], generation: 0, saved: None,
            confined: [0; CONFINED],
            opening: [Opening { pid: 0, id: 0, size: 0, failed: 0 }; CONFINED], dropped: [0; 2 * CONFINED] }
    }

    /// No file open, in place: the pool is megabytes, which must neither
    /// pass through the stack nor lie in the kernel's file.
    pub fn place(slot: &mut core::mem::MaybeUninit<Self>) -> &mut Self {
        const { assert!(C <= u16::MAX as usize) };
        let p = slot.as_mut_ptr();
        // SAFETY: `p` is valid for writes. Zero is what `new` gives every
        // field but the two options, which are written.
        unsafe {
            p.write_bytes(0, 1);
            (&raw mut (*p).open).write([None; N]);
            (&raw mut (*p).saved).write(None);
            slot.assume_init_mut()
        }
    }

    /// From now on `pid` opens and lists only inside its own folder.
    /// Refused when every place is taken: the caller must not start it.
    pub fn confine(&mut self, pid: u64) -> Result<(), u64> {
        if pid == 0 {
            return Err(EINVAL);
        }
        if self.confined.contains(&pid) {
            return Ok(());
        }
        let place = self.confined.iter_mut().find(|p| **p == 0).ok_or(ENOMEM)?;
        *place = pid;
        Ok(())
    }

    pub fn is_confined(&self, pid: u64) -> bool {
        pid != 0 && self.confined.contains(&pid)
    }

    /// Whether `call` would not wait for the disk now. If not, what it needs
    /// is on its way, and the program goes on waiting (ADR-0481).
    pub fn ready(&mut self, pid: u64, program: &str, number: u64, args: [u64; 3], memory: &mut dyn UserMemory, store: &mut dyn Store) -> bool {
        match number {
            SYS_OPEN => {
                let mut raw = [0u8; MAX_PATH];
                let Ok(len) = Self::path_arg(memory, args[0], args[1], &mut raw) else { return true };
                // One it may not read is refused, not fetched.
                let may = |path: &&str| !self.is_confined(pid) || own_folder(path, program);
                let Some(path) = inside(&raw[..len]).filter(may) else { return true };
                // One that was begun goes on, whatever became of the name.
                let large = self.opening.iter().any(|opening| opening.pid == pid) || args[2] == 0 && store.info(path).is_ok_and(|(size, folder)| !folder && size > WHOLE as u64);
                match store.parts(Some(path)).filter(|_| large) {
                    Some(parts) => self.check(pid, path, parts),
                    None => store.ready(pid, path),
                }
            }
            SYS_READ => match self.find(pid, args[0]).and_then(|slot| self.open[slot]) {
                Some(open) if !open.writer && open.part != 0 => {
                    let at = open.offset as u64 / WINDOW * WINDOW;
                    // A read across the end of the window needs the next too.
                    let len = open.offset as u64 % WINDOW + args[2].min(MAX_READ as u64);
                    store.parts(None).is_none_or(|parts| parts.ready(pid, open.part, at, len.next_multiple_of(WINDOW) as usize))
                }
                _ => true,
            },
            SYS_WRITE => match self.find(pid, args[0]).and_then(|slot| self.open[slot]) {
                Some(open) if open.writer && open.bytes() + (args[2] as usize).min(MAX_READ) > WHOLE => {
                    store.parts(None).is_none() || store.room(pid, open.bytes())
                }
                _ => true,
            },
            SYS_CLOSE => match self.find(pid, args[0]).and_then(|slot| self.open[slot]) {
                Some(open) if open.writer => store.room(pid, open.bytes()),
                _ => true,
            },
            _ => true,
        }
    }

    /// Go on with the check of the large file `pid` opens; whether it ended.
    fn check(&mut self, pid: u64, path: &str, parts: &mut dyn Parts) -> bool {
        let place = match self.opening.iter().position(|opening| opening.pid == pid) {
            Some(place) => place,
            None => {
                // There are more places than processes.
                let Some(place) = self.opening.iter().position(|opening| opening.pid == 0) else { return true };
                let (id, size, failed) = match parts.hold(path) {
                    Ok((id, size)) => (id, size, 0),
                    Err(fail) => (0, 0, errno(fail)),
                };
                self.opening[place] = Opening { pid, id, size, failed };
                place
            }
        };
        let opening = &mut self.opening[place];
        for _ in 0..CHECKS {
            if opening.failed != 0 {
                return true;
            }
            match parts.check(pid, opening.id) {
                Ok(Checked::Whole) => return true,
                Ok(Checked::Waits) => return false,
                Ok(Checked::Went) => {}
                Err(fail) => opening.failed = errno(fail),
            }
        }
        opening.failed != 0
    }

    /// Tell the volume what nobody holds any more.
    pub fn let_go(&mut self, store: &mut dyn Store) {
        for id in self.dropped.iter_mut().filter(|id| **id != 0) {
            let id = core::mem::take(id);
            if let Some(parts) = store.parts(None) {
                parts.let_go(id);
            }
        }
    }

    fn drop_opening(&mut self, opening: Option<Opening>, store: &mut dyn Store) {
        if let Some(opening) = opening {
            self.drop_part(opening.id);
            self.let_go(store);
        }
    }

    fn drop_part(&mut self, id: u64) {
        if id != 0
            && let Some(place) = self.dropped.iter_mut().find(|place| **place == 0)
        {
            *place = id;
        }
    }

    /// What the last call changed on the volume, once.
    pub fn take_saved(&mut self) -> Option<Saved> {
        self.saved.take()
    }

    /// Answer one call of `pid`, the program called `program`. `scratch`
    /// holds a whole file while it is read or saved.
    pub fn call(
        &mut self,
        pid: u64,
        program: &str,
        number: u64,
        args: [u64; 3],
        memory: &mut dyn UserMemory,
        store: &mut dyn Store,
        scratch: &mut [u8],
    ) -> u64 {
        if pid == 0 { return EINVAL; }
        let own = self.is_confined(pid).then_some(program);
        self.let_go(store);
        match number {
            SYS_OPEN => {
                let opening = self.opening.iter_mut().find(|opening| opening.pid == pid).map(core::mem::take);
                if let Some(Opening { failed: failed @ 1.., .. }) = opening {
                    self.drop_opening(opening, store);
                    return failed;
                }
                let answer = self.open(pid, own, args, memory, store, scratch, opening);
                if answer > i64::MAX as u64 {
                    self.drop_opening(opening, store);
                }
                answer
            }
            SYS_READ => self.read(pid, args, memory, store, scratch),
            SYS_CREATE => self.create(pid, program, args, memory, store),
            SYS_REMOVE | SYS_RENAME | SYS_MAKE_FOLDER => {
                self.change(pid, program, number, args, memory, store).err().unwrap_or(0)
            }
            SYS_FILE_INFO => Self::info(own, program, args, memory, store),
            SYS_VOLUME_ROOM => match (args, store.volume_room()) {
                ([ROOM_ALL, 0, 0], Some((all, _))) => all,
                ([ROOM_FREE, 0, 0], Some((_, free))) => free,
                ([ROOM_ALL | ROOM_FREE, 0, 0], None) => EIO,
                _ => EINVAL,
            },
            SYS_WRITE => self.write(pid, args, memory, store, scratch),
            SYS_SEEK => self.seek(pid, args),
            SYS_LIST => Self::list(own, args, memory, store),
            SYS_CLOSE if args[1] == 0 && args[2] == 0 => match self.find(pid, args[0]) {
                Some(slot) => self.close(slot, store, scratch),
                None => EBADF,
            },
            SYS_CLOSE => EINVAL,
            _ => ENOSYS,
        }
    }

    /// Close everything `pid` left open, unsaved; how many.
    /// Its confinement ends too: the pid may be used again.
    pub fn close_all(&mut self, pid: u64) -> usize {
        for place in self.confined.iter_mut().filter(|p| **p == pid) {
            *place = 0;
        }
        for place in 0..self.opening.len() {
            if self.opening[place].pid == pid && pid != 0 {
                self.drop_part(self.opening[place].id);
                self.opening[place].pid = 0;
            }
        }
        let mut closed = 0;
        for slot in 0..N {
            if self.open[slot].is_some_and(|open| open.pid == pid) {
                self.release(slot);
                closed += 1;
            }
        }
        closed
    }

    /// Files `pid` has open.
    #[cfg(test)]
    pub fn count(&self, pid: u64) -> usize {
        self.open.iter().flatten().filter(|open| open.pid == pid).count()
    }

    fn release(&mut self, slot: usize) {
        if let Some(open) = self.open[slot].take() {
            self.drop_part(open.part);
            for chunk in &self.chunks[slot][..open.bytes().div_ceil(CHUNK)] {
                self.pool.give(*chunk);
            }
        }
    }

    fn close(&mut self, slot: usize, store: &mut dyn Store, scratch: &mut [u8]) -> u64 {
        let Some(open) = self.open[slot] else { return EBADF };
        if !open.writer {
            self.release(slot);
            self.let_go(store);
            return 0;
        }
        let Some(whole) = self.gather(slot, open.bytes(), scratch) else {
            self.release(slot);
            self.let_go(store);
            return EFBIG;
        };
        // The program's folder, then the whole file in one transaction.
        let path = open.path();
        let folder = &path[..path.rfind('/').unwrap_or(0)];
        let result = store
            .make_folder(DATA)
            .and_then(|()| store.make_folder(folder))
            .and_then(|()| match open.part {
                0 => store.write_file(path, whole),
                id => {
                    let parts = store.parts(None).ok_or(Fail::Io)?;
                    if !whole.is_empty() {
                        parts.append(id, whole)?;
                    }
                    parts.finish(id, path)
                }
            });
        self.release(slot);
        self.let_go(store);
        match result {
            Ok(()) => {
                self.saved = Some(Saved { pid: open.pid, did: Did::Saved, bytes: open.offset, path: open.path, len: open.len });
                0
            }
            Err(fail) => errno(fail),
        }
    }

    /// The first `len` bytes in the chunks of `slot`, in one piece.
    fn gather<'s>(&self, slot: usize, len: usize, scratch: &'s mut [u8]) -> Option<&'s [u8]> {
        let whole = scratch.get_mut(..len)?;
        for (part, chunk) in whole.chunks_mut(CHUNK).zip(&self.chunks[slot]) {
            part.copy_from_slice(&self.pool.bytes[usize::from(*chunk)][..part.len()]);
        }
        Some(whole)
    }

    /// Give the volume the whole chunks of the file `slot` writes, which make
    /// room for more.
    fn spill(&mut self, slot: usize, store: &mut dyn Store, scratch: &mut [u8]) -> Result<(), Fail> {
        let Some(open) = self.open[slot] else { return Err(Fail::Io) };
        let parts = store.parts(None).ok_or(Fail::TooLarge)?;
        let chunks = open.bytes() / CHUNK;
        let data = self.gather(slot, chunks * CHUNK, scratch).ok_or(Fail::TooLarge)?;
        let id = if open.part == 0 { parts.draft()? } else { open.part };
        let done = parts.append(id, data);
        if let Some(open) = &mut self.open[slot] {
            open.part = id;
            if done.is_ok() {
                open.away += chunks * CHUNK;
            }
        }
        done?;
        for at in 0..chunks {
            self.pool.give(self.chunks[slot][at]);
        }
        // What is left is less than a chunk.
        self.chunks[slot][0] = self.chunks[slot][chunks];
        Ok(())
    }

    fn path_arg(memory: &mut dyn UserMemory, addr: u64, len: u64, out: &mut [u8; MAX_PATH]) -> Result<usize, u64> {
        let len = len as usize;
        if len == 0 || len > MAX_PATH {
            return Err(EINVAL);
        }
        if !memory.read(addr, &mut out[..len]) {
            return Err(EFAULT);
        }
        Ok(len)
    }

    // Handles must fit the positive signed ABI result. Never wrap a
    // generation or hand out a token whose low byte cannot name its slot.
    const MAX_GENERATION: u64 = (i64::MAX as u64) >> 8;

    fn free_slot(&self) -> Result<usize, u64> {
        if self.generation >= Self::MAX_GENERATION {
            return Err(EMFILE);
        }
        self.open.iter().take(255).position(Option::is_none).ok_or(EMFILE)
    }

    fn add(&mut self, slot: usize, mut open: Open, path: &str) -> u64 {
        self.generation += 1; // checked by free_slot, no interleaving calls
        open.generation = self.generation;
        open.len = path.len();
        open.path[..path.len()].copy_from_slice(path.as_bytes());
        self.open[slot] = Some(open);
        descriptor(slot, self.generation)
    }

    fn open(
        &mut self,
        pid: u64,
        own: Option<&str>,
        [addr, len, zero]: [u64; 3],
        memory: &mut dyn UserMemory,
        store: &mut dyn Store,
        scratch: &mut [u8],
        opening: Option<Opening>,
    ) -> u64 {
        if zero != 0 {
            return EINVAL;
        }
        let mut raw = [0u8; MAX_PATH];
        let len = match Self::path_arg(memory, addr, len, &mut raw) {
            Ok(len) => len,
            Err(errno) => return errno,
        };
        let Some(name) = inside(&raw[..len]) else { return EINVAL };
        if own.is_some_and(|program| !own_folder(name, program)) {
            return EACCES;
        }
        let slot = match self.free_slot() { Ok(slot) => slot, Err(error) => return error };
        // `ready` has checked a large one, and it is held.
        if let Some(Opening { id, size, .. }) = opening {
            let size = usize::try_from(size).unwrap_or(usize::MAX);
            let open = Open { pid, path: [0; PATH_BYTES], len: 0, offset: 0,
                generation: 0, snapshot_len: size, writer: false, part: id, away: size };
            return self.add(slot, open, name);
        }
        let size = match store.read_file(name, scratch) {
            Ok(size) if size <= scratch.len() && size <= MAX_FILE => size,
            Ok(_) => return EFBIG,
            Err(fail) => return errno(fail),
        };
        if size.div_ceil(CHUNK) > self.pool.free() {
            return ENOMEM;
        }
        for (part, at) in scratch[..size].chunks(CHUNK).zip(0..) {
            let Some(chunk) = self.pool.take() else { return ENOMEM };
            self.pool.bytes[usize::from(chunk)][..part.len()].copy_from_slice(part);
            self.chunks[slot][at] = chunk;
        }
        let open = Open { pid, path: [0; PATH_BYTES], len: 0, offset: 0,
            generation: 0, snapshot_len: size, writer: false, part: 0, away: 0 };
        self.add(slot, open, name)
    }

    /// The path of the `len`-byte name at `addr` in `program`'s own folder,
    /// `data/PROGRAM/NAME`. The name may have folders in it (ADR-0442).
    fn own_path(program: &str, addr: u64, len: u64, memory: &mut dyn UserMemory) -> Result<OwnPath, u64> {
        let mut raw = [0u8; MAX_PATH];
        let len = Self::path_arg(memory, addr, len, &mut raw)?;
        let name = inside(&raw[..len]).ok_or(EINVAL)?;
        // Never from the root, which would look like another folder's path.
        if raw.starts_with(b"/") || inside(program.as_bytes()).is_none_or(|p| p.contains('/')) {
            return Err(EACCES);
        }
        let mut path = OwnPath { bytes: [0; PATH_BYTES], len: 0, folder: DATA.len() + 1 + program.len() };
        for part in [DATA, "/", program, "/", name] {
            path.bytes.get_mut(path.len..path.len + part.len()).ok_or(EINVAL)?.copy_from_slice(part.as_bytes());
            path.len += part.len();
        }
        // Not deeper than the volume takes.
        inside(path.as_str().as_bytes()).ok_or(EINVAL)?;
        Ok(path)
    }

    /// REMOVE, RENAME and MAKE_FOLDER.
    fn change(
        &mut self,
        pid: u64,
        program: &str,
        number: u64,
        [addr, len, third]: [u64; 3],
        memory: &mut dyn UserMemory,
        store: &mut dyn Store,
    ) -> Result<(), u64> {
        let renames = number == SYS_RENAME;
        if (!renames && third != 0) || len >> 32 != 0 {
            return Err(EINVAL);
        }
        let first = if renames { len & 0xffff } else { len };
        let path = Self::own_path(program, addr, first, memory)?;
        let (did, now) = match number {
            SYS_REMOVE => {
                self.not_being_written(path.as_str())?;
                store.remove(path.as_str()).map_err(errno)?;
                (Did::Removed, path)
            }
            SYS_RENAME => {
                let to = Self::own_path(program, third, len >> 16, memory)?;
                self.not_being_written(path.as_str())?;
                self.not_being_written(to.as_str())?;
                store.rename(path.as_str(), to.as_str()).map_err(errno)?;
                (Did::Renamed, to)
            }
            _ => {
                if store.info(path.as_str()).is_ok() {
                    return Err(EEXIST);
                }
                store
                    .make_folder(DATA)
                    .and_then(|()| store.make_folder(path.program()))
                    .and_then(|()| store.make_folder(path.as_str()))
                    .map_err(errno)?;
                (Did::MadeFolder, path)
            }
        };
        self.saved = Some(Saved { pid, did, bytes: 0, path: now.bytes, len: now.len });
        Ok(())
    }

    /// EBUSY while a file being written is at `path` or below it: its CLOSE
    /// would bring back what was removed or moved.
    fn not_being_written(&self, path: &str) -> Result<(), u64> {
        let within = |open: &Open| {
            open.path().strip_prefix(path).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        match self.open.iter().flatten().any(|open| open.writer && within(open)) {
            true => Err(EBUSY),
            false => Ok(()),
        }
    }

    fn info(
        own: Option<&str>,
        program: &str,
        [addr, len, record]: [u64; 3],
        memory: &mut dyn UserMemory,
        store: &mut dyn Store,
    ) -> u64 {
        let with_date = len & INFO_DATE != 0;
        let mut raw = [0u8; MAX_PATH];
        let len = match Self::path_arg(memory, addr, len & !INFO_DATE, &mut raw) {
            Ok(len) => len,
            Err(errno) => return errno,
        };
        let Some(path) = inside(&raw[..len]) else { return EINVAL };
        let mine = own_folder(path, program);
        if own.is_some() && !mine {
            return EACCES;
        }
        let (size, folder) = match store.info(path) {
            Ok(info) => info,
            Err(fail) => return errno(fail),
        };
        let bits = if folder { INFO_FOLDER } else { 0 } | if mine { INFO_OWN } else { 0 };
        let mut out = [0u8; INFO_BYTES + 8];
        out[..8].copy_from_slice(&if folder { 0 } else { size }.to_le_bytes());
        out[8..INFO_BYTES].copy_from_slice(&bits.to_le_bytes());
        out[INFO_BYTES..].copy_from_slice(&store.changed(path).unwrap_or(0).to_le_bytes());
        let bytes = if with_date { out.len() } else { INFO_BYTES };
        if memory.write(record, &out[..bytes]) { 0 } else { EFAULT }
    }

    /// A new version of `data/PROGRAM/NAME`.
    fn create(&mut self, pid: u64, program: &str, [addr, len, zero]: [u64; 3], memory: &mut dyn UserMemory, store: &mut dyn Store) -> u64 {
        if zero != 0 {
            return EINVAL;
        }
        let own = match Self::own_path(program, addr, len, memory) {
            Ok(path) => path,
            Err(errno) => return errno,
        };
        let path = own.as_str();
        // The program's own folder is made when the file is saved, a
        // folder in it only by MAKE_FOLDER.
        let folder = &path[..path.rfind('/').unwrap_or(0)];
        if folder != own.program() {
            match store.info(folder) {
                Ok((_, true)) => {}
                Ok((_, false)) => return ENOENT,
                Err(fail) => return errno(fail),
            }
        }
        if self.open.iter().flatten().any(|open| open.writer && open.path() == path) {
            return EBUSY;
        }
        let slot = match self.free_slot() { Ok(slot) => slot, Err(error) => return error };
        if self.open.iter().flatten().filter(|open| open.writer).count() >= W {
            return EMFILE;
        }
        let open = Open { pid, path: [0; PATH_BYTES], len: 0, offset: 0,
            generation: 0, snapshot_len: 0, writer: true, part: 0, away: 0 };
        self.add(slot, open, path)
    }

    fn write(
        &mut self,
        pid: u64,
        [fd, addr, count]: [u64; 3],
        memory: &mut dyn UserMemory,
        store: &mut dyn Store,
        scratch: &mut [u8],
    ) -> u64 {
        let Some(slot) = self.find(pid, fd) else { return EBADF };
        let take = (count as usize).min(MAX_READ);
        match &self.open[slot] {
            Some(open) if open.writer => {
                if open.bytes() + take > WHOLE && store.parts(None).is_some()
                    && let Err(fail) = self.spill(slot, store, scratch)
                {
                    return errno(fail);
                }
            }
            _ => return EBADF,
        }
        let Some(open) = self.open[slot].as_mut() else { return EBADF };
        // What of it is here; the rest is with the volume.
        let here = open.bytes();
        if here + take > MAX_FILE {
            return EFBIG;
        }
        // Chunks the file has, and those it needs now: they are its own
        // only once every byte is there.
        let have = here.div_ceil(CHUNK);
        let need = (here + take).div_ceil(CHUNK);
        if need - have > self.pool.free() {
            return ENOMEM;
        }
        for at in have..need {
            let Some(chunk) = self.pool.take() else { return ENOMEM };
            self.chunks[slot][at] = chunk;
        }
        let mut from = addr;
        for (chunk, at, len) in pieces(here, take) {
            let place = usize::from(self.chunks[slot][chunk]);
            if !memory.read(from, &mut self.pool.bytes[place][at..at + len]) {
                for chunk in &self.chunks[slot][have..need] {
                    self.pool.give(*chunk);
                }
                return EFAULT;
            }
            from = from.wrapping_add(len as u64);
        }
        open.offset += take;
        take as u64
    }

    fn read(
        &mut self,
        pid: u64,
        [fd, addr, count]: [u64; 3],
        memory: &mut dyn UserMemory,
        store: &mut dyn Store,
        scratch: &mut [u8],
    ) -> u64 {
        let Some(slot) = self.find(pid, fd) else { return EBADF };
        let Some(open) = self.open[slot].as_mut() else { return EBADF };
        if open.writer {
            return EBADF;
        }
        let size = open.snapshot_len;
        let start = open.offset;
        let take = (count as usize).min(MAX_READ).min(size - start);
        if open.part != 0 {
            let Some(out) = scratch.get_mut(..take) else { return EFBIG };
            let Some(parts) = store.parts(None) else { return EIO };
            match parts.read(open.part, start as u64, out) {
                Ok(got) if got == take => {}
                Ok(_) => return EIO,
                Err(fail) => return errno(fail),
            }
            if !memory.write(addr, out) {
                return EFAULT;
            }
            open.offset = start + take;
            return take as u64;
        }
        let mut to = addr;
        for (chunk, at, len) in pieces(start, take) {
            let place = usize::from(self.chunks[slot][chunk]);
            if !memory.write(to, &self.pool.bytes[place][at..at + len]) {
                return EFAULT;
            }
            to = to.wrapping_add(len as u64);
        }
        open.offset = start + take;
        take as u64
    }

    /// Move a reader's position; a file being written has none to move.
    fn seek(&mut self, pid: u64, [fd, offset, whence]: [u64; 3]) -> u64 {
        let Some(slot) = self.find(pid, fd) else { return EBADF };
        let Some(open) = self.open[slot].as_mut() else { return EBADF };
        if open.writer {
            return EBADF;
        }
        let size = open.snapshot_len as i64;
        let base = match whence {
            0 => 0,
            1 => open.offset as i64,
            2 => size,
            _ => return EINVAL,
        };
        match base.checked_add(offset as i64) {
            Some(at) if (0..=size).contains(&at) => {
                open.offset = at as usize;
                at as u64
            }
            _ => EINVAL,
        }
    }

    fn list(own: Option<&str>, [addr, packed, buffer]: [u64; 3], memory: &mut dyn UserMemory, store: &mut dyn Store) -> u64 {
        let (len, first) = (packed & 0xffff, (packed >> 16) as usize);
        let first = first & 0xffff;
        let room = match packed & !0xffff_ffff {
            0 => LIST_BYTES,
            LIST_WIDE => WIDE_BYTES,
            _ => return EINVAL,
        };
        let mut raw = [0u8; MAX_PATH];
        let len = match Self::path_arg(memory, addr, len, &mut raw) {
            Ok(len) => len,
            Err(errno) => return errno,
        };
        let path = if &raw[..len] == b"/" {
            ""
        } else {
            match inside(&raw[..len]) {
                Some(path) => path,
                None => return EINVAL,
            }
        };
        if own.is_some_and(|program| !own_folder(path, program)) {
            return EACCES;
        }
        let mut out = [0u8; WIDE_BYTES];
        let (mut at, mut index, mut full) = (0, 0, false);
        let listed = store.list(path, &mut |name, folder| {
            if index >= first && !full {
                let need = name.len() + usize::from(folder) + 1;
                if at + need > room {
                    full = true;
                } else {
                    out[at..at + name.len()].copy_from_slice(name.as_bytes());
                    at += name.len();
                    if folder {
                        out[at] = b'/';
                        at += 1;
                    }
                    out[at] = b'\n';
                    at += 1;
                }
            }
            index += 1;
        });
        if let Err(fail) = listed {
            return errno(fail);
        }
        if at == 0 && full {
            return EFBIG;
        }
        if at > 0 && !memory.write(buffer, &out[..at]) {
            return EFAULT;
        }
        at as u64
    }

    fn find(&self, pid: u64, fd: u64) -> Option<usize> {
        let slot = (fd & 0xff).checked_sub(1)? as usize;
        let open = self.open.get(slot)?.as_ref()?;
        (open.pid == pid && descriptor(slot, open.generation) == fd).then_some(slot)
    }
}

/// Slot in the low byte (from 1), the open's generation above it.
fn descriptor(slot: usize, generation: u64) -> u64 {
    (generation << 8) | (slot as u64 + 1)
}

fn errno(fail: Fail) -> u64 {
    match fail {
        Fail::Permission => EACCES,
        Fail::NotFound => ENOENT,
        Fail::Folder => EISDIR,
        Fail::TooLarge => EFBIG,
        Fail::Io => EIO,
        Fail::Full => ENOSPC,
        Fail::Exists => EEXIST,
        Fail::NotEmpty => ENOTEMPTY,
        Fail::BadPlace => EINVAL,
    }
}

/// The volume path `bytes` names: UTF-8, an optional leading `/`, no
/// empty, `.` or `..` part.
fn inside(bytes: &[u8]) -> Option<&str> {
    wolfos_model::vfs_path::wolf_desktop_path(core::str::from_utf8(bytes).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// The number after `name = ` in the C SDK's header.
    fn c_sdk_number(name: &str) -> i64 {
        let header = std::fs::read_to_string("user/sdk/c/wolfos.h").unwrap();
        let at = header.find(&format!(" {name} = ")).unwrap_or_else(|| panic!("{name} is not in wolfos.h"));
        let digits: String = header[at + name.len() + 4..].chars().take_while(char::is_ascii_digit).collect();
        digits.parse().unwrap()
    }

    #[test]
    fn every_error_is_the_negated_number_the_c_sdk_gives_it() {
        for (name, value) in [
            ("ENOENT", ENOENT), ("EIO", EIO), ("EBADF", EBADF), ("ENOMEM", ENOMEM), ("EACCES", EACCES),
            ("EFAULT", EFAULT), ("EBUSY", EBUSY), ("EISDIR", EISDIR), ("EINVAL", EINVAL), ("EMFILE", EMFILE), ("EFBIG", EFBIG),
            ("ENOSPC", ENOSPC), ("ENOSYS", ENOSYS),
        ] {
            assert_eq!(value, (-c_sdk_number(name)) as u64, "{name}");
        }
    }

    #[test]
    fn sync_is_the_c_sdks_number_and_no_other_calls() {
        assert_eq!(SYS_SYNC, c_sdk_number("SYS_SYNC") as u64);
        assert!(![SYS_REMOVE, SYS_RENAME, SYS_MAKE_FOLDER, SYS_FILE_INFO].contains(&SYS_SYNC));
    }

    #[test]
    fn a_program_is_told_how_much_room_there_is() {
        assert_eq!(SYS_VOLUME_ROOM, c_sdk_number("SYS_VOLUME_ROOM") as u64);
        let ask = |store: &mut Files, args| Small::new().call(5, "note", SYS_VOLUME_ROOM, args, &mut page_with(""), store, &mut [0; 64]);
        let mut there = Files::seeded();
        assert_eq!((ask(&mut there, [0; 3]), ask(&mut there, [1, 0, 0])), (4096, 1000));
        for args in [[2, 0, 0], [0, 1, 0], [1, 0, 1]] {
            assert_eq!(ask(&mut there, args), EINVAL);
        }
        assert_eq!(ask(&mut Files::default(), [0; 3]), EIO);
    }

    /// A program's memory: one page at 0x40_0000; only its second half is
    /// writable.
    struct Page([u8; 4096]);

    const BASE: u64 = 0x40_0000;

    impl UserMemory for Page {
        fn read(&mut self, addr: u64, dst: &mut [u8]) -> bool {
            let Some(at) = addr.checked_sub(BASE).map(|at| at as usize) else { return false };
            match self.0.get(at..at + dst.len()) {
                Some(src) => {
                    dst.copy_from_slice(src);
                    true
                }
                None => false,
            }
        }
        fn write(&mut self, addr: u64, src: &[u8]) -> bool {
            let Some(at) = addr.checked_sub(BASE).map(|at| at as usize) else { return false };
            if at < 2048 || at + src.len() > 4096 {
                return false;
            }
            self.0[at..at + src.len()].copy_from_slice(src);
            true
        }
    }

    /// A volume: files by path, folders as a set, and a fault to inject.
    #[derive(Default)]
    struct Files {
        files: BTreeMap<String, Vec<u8>>,
        folders: Vec<String>,
        full: bool,
    }

    impl Files {
        fn seeded() -> Self {
            let mut files = Self::default();
            files.files.insert("hello.txt".into(), b"Hello from WolfFS.\n".to_vec());
            files.files.insert("docs/big.txt".into(), vec![b'x'; 600]);
            files.folders.push("docs".into());
            files
        }
    }

    impl Store for Files {
        fn changed(&mut self, path: &str) -> Option<u64> {
            path.starts_with("data/note/").then_some(1_800_000_000)
        }
        fn volume_room(&mut self) -> Option<(u64, u64)> {
            (!self.files.is_empty()).then_some((4096, 1000))
        }
        fn read_file(&mut self, path: &str, out: &mut [u8]) -> Result<usize, Fail> {
            match path {
                "huge.bin" => return Err(Fail::TooLarge),
                "bad.txt" => return Err(Fail::Io),
                _ => {}
            }
            if self.folders.iter().any(|f| f == path) {
                return Err(Fail::Folder);
            }
            let data = self.files.get(path).ok_or(Fail::NotFound)?;
            out[..data.len()].copy_from_slice(data);
            Ok(data.len())
        }
        fn make_folder(&mut self, path: &str) -> Result<(), Fail> {
            if !self.folders.iter().any(|f| f == path) {
                self.folders.push(path.into());
            }
            Ok(())
        }
        fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), Fail> {
            if self.full {
                return Err(Fail::Full);
            }
            self.files.insert(path.into(), data.to_vec());
            Ok(())
        }
        fn remove(&mut self, path: &str) -> Result<(), Fail> {
            let below = format!("{path}/");
            if self.folders.iter().chain(self.files.keys()).any(|p| p.starts_with(&below)) {
                return Err(Fail::NotEmpty);
            }
            let had = self.folders.len();
            self.folders.retain(|f| f != path);
            (self.files.remove(path).is_some() || self.folders.len() < had).then_some(()).ok_or(Fail::NotFound)
        }
        fn rename(&mut self, from: &str, to: &str) -> Result<(), Fail> {
            if self.folders.iter().any(|f| f == to) {
                return Err(Fail::Exists);
            }
            if to.strip_prefix(from).is_some_and(|below| below.starts_with('/')) {
                return Err(Fail::BadPlace);
            }
            let data = self.files.remove(from).ok_or(Fail::NotFound)?;
            self.files.insert(to.into(), data);
            Ok(())
        }
        fn info(&mut self, path: &str) -> Result<(u64, bool), Fail> {
            if self.folders.iter().any(|f| f == path) {
                return Ok((9, true));
            }
            self.files.get(path).map(|data| (data.len() as u64, false)).ok_or(Fail::NotFound)
        }
        fn list(&mut self, path: &str, each: &mut dyn FnMut(&str, bool)) -> Result<(), Fail> {
            if !path.is_empty() && !self.folders.iter().any(|f| f == path) {
                return Err(if self.files.contains_key(path) { Fail::Folder } else { Fail::NotFound });
            }
            let prefix = if path.is_empty() { String::new() } else { format!("{path}/") };
            let child = |p: &str| p.strip_prefix(prefix.as_str()).filter(|rest| !rest.contains('/')).map(str::to_string);
            for folder in self.folders.iter().filter_map(|f| child(f)) {
                each(&folder, true);
            }
            for file in self.files.keys().filter_map(|f| child(f)) {
                each(&file, false);
            }
            Ok(())
        }
    }

    #[test]
    fn sync_waits_for_what_was_saved_before_it_and_no_more() {
        let mut syncs = Syncs::<2>::new();
        let at = |given, kept, failed| Some(Progress { given, kept, failed });
        // Nothing waits, no disk, nonsense.
        assert_eq!(syncs.call(1, [0; 3], (5, 5), at(4, 4, false)), Some(0));
        assert_eq!(syncs.call(1, [9, 0, 0], (5, 5), None), Some(ENODEV));
        for args in [[MAX_WAIT + 1, 0, 0], [0, 1, 0], [0, 0, 1]] {
            assert_eq!(syncs.call(1, args, (5, 5), at(4, 4, false)), Some(EINVAL));
        }
        // Later changes are not waited for.
        assert_eq!(syncs.call(1, [9, 0, 0], (5, 5), at(6, 4, false)), None);
        assert_eq!(syncs.call(2, [9, 0, 0], (6, 6), at(8, 4, false)), None);
        assert_eq!(syncs.call(3, [9, 0, 0], (6, 6), at(8, 4, false)), Some(ENOMEM));
        assert_eq!(syncs.call(1, [9, 0, 0], (5, 7), at(9, 6, false)), Some(0));
        // Its time passes, or the disk fails; what was kept before stays.
        assert_eq!(syncs.call(2, [9, 0, 0], (6, 14), at(9, 7, false)), None);
        assert_eq!(syncs.call(2, [9, 0, 0], (6, 15), at(9, 7, false)), Some(EAGAIN));
        assert_eq!(syncs.call(2, [0; 3], (6, 6), at(9, 7, true)), Some(EIO));
        assert_eq!(syncs.call(1, [9, 0, 0], (6, 6), at(9, 7, false)), None);
        assert_eq!(syncs.call(1, [9, 0, 0], (6, 7), at(9, 9, true)), Some(0));
        // One that ended leaves its place.
        assert_eq!(syncs.call(1, [9, 0, 0], (6, 6), at(9, 7, false)), None);
        syncs.ended(1);
        assert_eq!(syncs.0, [None; 2]);
    }

    type Small = AppFiles<4, 2, 6>;

    /// Files still on their way from a disk, and what was asked for.
    struct Late(Files, Vec<String>);

    impl Store for Late {
        fn read_file(&mut self, path: &str, out: &mut [u8]) -> Result<usize, Fail> { self.0.read_file(path, out) }
        fn make_folder(&mut self, path: &str) -> Result<(), Fail> { self.0.make_folder(path) }
        fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), Fail> { self.0.write_file(path, data) }
        fn list(&mut self, path: &str, each: &mut dyn FnMut(&str, bool)) -> Result<(), Fail> { self.0.list(path, each) }
        fn remove(&mut self, path: &str) -> Result<(), Fail> { self.0.remove(path) }
        fn rename(&mut self, from: &str, to: &str) -> Result<(), Fail> { self.0.rename(from, to) }
        fn info(&mut self, path: &str) -> Result<(u64, bool), Fail> { self.0.info(path) }
        fn volume_room(&mut self) -> Option<(u64, u64)> { self.0.volume_room() }
        fn ready(&mut self, who: u64, path: &str) -> bool {
            self.1.push(format!("{who} reads {path}"));
            false
        }
        fn room(&mut self, who: u64, bytes: usize) -> bool {
            self.1.push(format!("{who} writes {bytes}"));
            false
        }
    }

    #[test]
    fn only_opening_a_file_and_saving_one_wait_for_the_disk() {
        let (mut files, mut late) = (Small::new(), Late(Files::seeded(), Vec::new()));
        let path = |page: &mut Page, path: &str| {
            page.0[..path.len()].copy_from_slice(path.as_bytes());
            [BASE, path.len() as u64, 0]
        };
        let mut page = page_with("");
        let mut ready = |files: &mut Small, number, args, page: &mut Page| files.ready(7, "note", number, args, page, &mut late);
        let args = path(&mut page, "/hello.txt");
        assert!(!ready(&mut files, SYS_OPEN, args, &mut page));
        // Nonsense is refused at once, and so is what a confined one may not read.
        assert!(ready(&mut files, SYS_OPEN, [BASE, 0, 0], &mut page) && ready(&mut files, SYS_OPEN, [0, 5, 0], &mut page));
        files.confine(7).unwrap();
        let args = path(&mut page, "/hello.txt");
        assert!(ready(&mut files, SYS_OPEN, args, &mut page));
        let args = path(&mut page, "data/note/a.txt");
        assert!(!ready(&mut files, SYS_OPEN, args, &mut page));
        let args = path(&mut page, "b.txt");
        let fd = files.call(7, "note", SYS_CREATE, args, &mut page, &mut Files::default(), &mut [0; 64]);
        assert_eq!(files.call(7, "note", SYS_WRITE, [fd, BASE, 5], &mut page, &mut Files::default(), &mut [0; 64]), 5);
        for number in [SYS_READ, SYS_WRITE, SYS_LIST, SYS_REMOVE, SYS_SEEK] {
            assert!(ready(&mut files, number, [fd, BASE, 5], &mut page));
        }
        assert!(ready(&mut files, SYS_CLOSE, [fd + 1, 0, 0], &mut page));
        assert!(!ready(&mut files, SYS_CLOSE, [fd, 0, 0], &mut page));
        assert_eq!(late.1, ["7 reads hello.txt", "7 reads data/note/a.txt", "7 writes 5"]);
    }

    fn page_with(path: &str) -> Page {
        let mut page = Page([0; 4096]);
        page.0[..path.len()].copy_from_slice(path.as_bytes());
        page
    }

    fn call(files: &mut Small, store: &mut Files, pid: u64, number: u64, args: [u64; 3], page: &mut Page) -> u64 {
        let mut scratch = vec![0u8; 6 * CHUNK];
        files.call(pid, "note", number, args, page, store, &mut scratch)
    }

    #[test]
    fn a_table_made_in_place_is_a_new_one() {
        let mut slot = Box::<Small>::new_uninit();
        // Not zeros, so that a field left out would show.
        // SAFETY: any bytes may stand in a `MaybeUninit`.
        unsafe { slot.as_mut_ptr().write_bytes(0xa5, 1) };
        let (placed, new) = (Small::place(&mut slot), Small::new());
        assert!(placed.open.iter().all(Option::is_none) && placed.saved.is_none());
        assert_eq!((placed.pool.bytes, placed.pool.used), (new.pool.bytes, new.pool.used));
        assert_eq!((placed.chunks, placed.generation, placed.confined, placed.opening, placed.dropped), (new.chunks, new.generation, new.confined, new.opening, new.dropped));
    }

    #[test]
    fn a_confined_program_reads_and_lists_only_its_own_folder() {
        let mut store = Files::seeded();
        let mut files = Small::new();
        let mut scratch = [0u8; 1024];
        let mut go = |files: &mut Small, pid: u64, number: u64, path: &str| {
            let mut page = page_with(path);
            files.call(pid, "plot", number, [BASE, path.len() as u64, 0], &mut page, &mut store, &mut scratch)
        };
        let list = |files: &mut Small, store: &mut Files, pid: u64, path: &str| {
            let mut page = page_with(path);
            let mut scratch = [0u8; 1024];
            files.call(pid, "plot", SYS_LIST, [BASE, path.len() as u64, BASE + 2048], &mut page, store, &mut scratch)
        };
        // Unconfined, as every program was before.
        assert!(go(&mut files, 5, SYS_OPEN, "hello.txt") <= i64::MAX as u64);
        assert_eq!(files.confine(0), Err(EINVAL));
        files.confine(6).unwrap();
        files.confine(6).unwrap();
        assert!(files.is_confined(6) && !files.is_confined(5));
        for path in ["hello.txt", "/hello.txt", "data/note/note.txt", "data/plotter/x", "data", "system/readme.txt"] {
            assert_eq!(go(&mut files, 6, SYS_OPEN, path), EACCES, "{path}");
        }
        // Its own folder is reachable: a missing file there is just missing.
        assert_eq!(go(&mut files, 6, SYS_OPEN, "data/plot/none.txt"), ENOENT);
        assert_eq!(list(&mut files, &mut store, 6, "/"), EACCES);
        assert_eq!(list(&mut files, &mut store, 6, "data"), EACCES);
        assert_ne!(list(&mut files, &mut store, 6, "data/plot"), EACCES);
        assert_ne!(list(&mut files, &mut store, 5, "/"), EACCES);
        // Exit ends the confinement; the places run out rather than wrap.
        files.close_all(6);
        assert!(!files.is_confined(6));
        for pid in 1..=CONFINED as u64 {
            files.confine(pid).unwrap();
        }
        assert_eq!(files.confine(99), Err(ENOMEM));
        assert!(!own_folder("data/plot", "plo") && own_folder("data/plot", "plot") && own_folder("data/plot/a/b", "plot"));
    }

    #[test]
    fn one_descriptor_space_routes_boot_archive_and_wolffs() {
        static PROGRAMS: &[(&str, &str)] = &[("hello", "")];
        fn image(name: &str) -> Option<&'static [u8]> {
            (name == "hello").then_some(b"\x7fELFhello")
        }
        let mut primary = Files::seeded();
        let boot = mount::BootFiles::new(PROGRAMS, image);
        let mut store = mount::MountedStore::new(&mut primary, &boot, true);
        let mut files = Small::new();
        let mut scratch = [0; 1024];
        let archive = "/system/apps/hello.elf";
        let mut page = page_with(archive);
        let a = files.call(7, "reader", SYS_OPEN, [BASE, archive.len() as u64, 0], &mut page, &mut store, &mut scratch);
        let mut page = page_with("hello.txt");
        let b = files.call(7, "reader", SYS_OPEN, [BASE, 9, 0], &mut page, &mut store, &mut scratch);
        assert!(a > 0 && b > 0 && a != b && a <= i64::MAX as u64 && b <= i64::MAX as u64);
        let buf = BASE + 3000;
        assert_eq!(files.call(8, "reader", SYS_READ, [a, buf, 4], &mut page, &mut store, &mut scratch), EBADF);
        assert_eq!(files.call(7, "reader", SYS_READ, [a, buf, 4], &mut page, &mut store, &mut scratch), 4);
        assert_eq!(&page.0[3000..3004], b"\x7fELF");
        assert_eq!(files.call(7, "reader", SYS_READ, [b, buf, 5], &mut page, &mut store, &mut scratch), 5);
        assert_eq!(&page.0[3000..3005], b"Hello");
        let mut page = page_with(archive);
        assert_eq!(files.call(7, "reader", SYS_CREATE, [BASE, archive.len() as u64, 0], &mut page, &mut store, &mut scratch), EACCES);
        assert_eq!(files.close_all(7), 2);
        assert_eq!(files.count(7), 0);
    }

    #[test]
    fn seek_moves_a_readers_position_within_the_file() {
        let (mut files, mut store) = (Small::new(), Files::seeded());
        let mut page = page_with("hello.txt");
        let fd = call(&mut files, &mut store, 7, SYS_OPEN, [BASE, 9, 0], &mut page);
        let buf = BASE + 3000;
        assert_eq!(call(&mut files, &mut store, 7, SYS_SEEK, [fd, 6, 0], &mut page), 6);
        assert_eq!(call(&mut files, &mut store, 7, SYS_READ, [fd, buf, 4], &mut page), 4);
        assert_eq!(&page.0[3000..3004], b"from");
        assert_eq!(call(&mut files, &mut store, 7, SYS_SEEK, [fd, (-4i64) as u64, 1], &mut page), 6);
        assert_eq!(call(&mut files, &mut store, 7, SYS_SEEK, [fd, (-1i64) as u64, 2], &mut page), 18);
        assert_eq!(call(&mut files, &mut store, 7, SYS_READ, [fd, buf, 8], &mut page), 1);
        assert_eq!(page.0[3000], b'\n');
        // Outside the file, an unknown whence, another process, a writer.
        assert_eq!(call(&mut files, &mut store, 7, SYS_SEEK, [fd, 20, 0], &mut page), EINVAL);
        assert_eq!(call(&mut files, &mut store, 7, SYS_SEEK, [fd, (-1i64) as u64, 0], &mut page), EINVAL);
        assert_eq!(call(&mut files, &mut store, 7, SYS_SEEK, [fd, 0, 3], &mut page), EINVAL);
        assert_eq!(call(&mut files, &mut store, 8, SYS_SEEK, [fd, 0, 0], &mut page), EBADF);
        let mut page = page_with("out.txt");
        let w = call(&mut files, &mut store, 7, SYS_CREATE, [BASE, 7, 0], &mut page);
        assert_eq!(call(&mut files, &mut store, 7, SYS_SEEK, [w, 0, 0], &mut page), EBADF);
    }

    #[test]
    fn list_gives_a_folder_a_line_an_entry_from_where_asked() {
        let (mut files, mut store) = (Small::new(), Files::seeded());
        let mut page = page_with("/");
        let buf = BASE + 3000;
        let n = call(&mut files, &mut store, 7, SYS_LIST, [BASE, 1, buf], &mut page) as usize;
        assert_eq!(&page.0[3000..3000 + n], b"docs/\nhello.txt\n");
        // From the second entry on.
        let n = call(&mut files, &mut store, 7, SYS_LIST, [BASE, 1 | (1 << 16), buf], &mut page) as usize;
        assert_eq!(&page.0[3000..3000 + n], b"hello.txt\n");
        let mut page = page_with("docs");
        let n = call(&mut files, &mut store, 7, SYS_LIST, [BASE, 4, buf], &mut page) as usize;
        assert_eq!(&page.0[3000..3000 + n], b"big.txt\n");
        // Only whole lines: a long folder takes more than one call.
        for i in 0..40 {
            store.files.insert(format!("docs/file-number-{i:02}.txt"), vec![]);
        }
        let n = call(&mut files, &mut store, 7, SYS_LIST, [BASE, 4, buf], &mut page) as usize;
        assert!(n <= LIST_BYTES && page.0[3000 + n - 1] == b'\n');
        let lines = page.0[3000..3000 + n].iter().filter(|&&b| b == b'\n').count();
        let more = call(&mut files, &mut store, 7, SYS_LIST, [BASE, 4 | ((lines as u64) << 16), buf], &mut page);
        assert!(more > 0);
        // A name with no room in the small buffer is said to be one, and has room
        // in the other.
        let long = "n".repeat(255);
        store.folders.push(long.clone());
        store.files.insert(format!("{long}/{long}"), vec![]);
        let mut page = page_with(&long);
        assert_eq!(call(&mut files, &mut store, 7, SYS_LIST, [BASE, 255, buf], &mut page), 256);
        let mut page = page_with("/");
        let last = 1 | 1 << 16;
        assert_eq!(call(&mut files, &mut store, 7, SYS_LIST, [BASE, last, buf], &mut page), EFBIG);
        assert_eq!(call(&mut files, &mut store, 7, SYS_LIST, [BASE, last | LIST_WIDE, buf], &mut page), 267);
        assert_eq!(page.0[3000..3267], *format!("{long}/\nhello.txt\n").as_bytes());
        assert_eq!(call(&mut files, &mut store, 7, SYS_LIST, [BASE, last | LIST_WIDE << 1, buf], &mut page), EINVAL);
        // Not a folder, not there, outside, a buffer it may not write.
        let mut page = page_with("hello.txt");
        assert_eq!(call(&mut files, &mut store, 7, SYS_LIST, [BASE, 9, buf], &mut page), EISDIR);
        let mut page = page_with("nothing");
        assert_eq!(call(&mut files, &mut store, 7, SYS_LIST, [BASE, 7, buf], &mut page), ENOENT);
        let mut page = page_with("docs/..");
        assert_eq!(call(&mut files, &mut store, 7, SYS_LIST, [BASE, 7, buf], &mut page), EINVAL);
        let mut page = page_with("/");
        assert_eq!(call(&mut files, &mut store, 7, SYS_LIST, [BASE, 1, BASE + 10], &mut page), EFAULT);
        assert_eq!(call(&mut files, &mut store, 7, SYS_LIST, [BASE, 1 << 32, buf], &mut page), EINVAL);
    }

    #[test]
    fn a_program_opens_reads_to_the_end_and_closes() {
        let (mut files, mut store) = (Small::new(), Files::seeded());
        let mut page = page_with("/hello.txt");
        let fd = call(&mut files, &mut store, 7, SYS_OPEN, [BASE, 10, 0], &mut page);
        assert_eq!(fd, descriptor(0, 1));
        assert_eq!(files.count(7), 1);
        // Reads land in the buffer, eight bytes at a time here.
        let buf = BASE + 3000;
        assert_eq!(call(&mut files, &mut store, 7, SYS_READ, [fd, buf, 8], &mut page), 8);
        assert_eq!(&page.0[3000..3008], b"Hello fr");
        assert_eq!(call(&mut files, &mut store, 7, SYS_READ, [fd, buf, 100], &mut page), 11);
        assert_eq!(&page.0[3000..3011], b"om WolfFS.\n");
        assert_eq!(call(&mut files, &mut store, 7, SYS_READ, [fd, buf, 100], &mut page), 0);
        assert_eq!(call(&mut files, &mut store, 7, SYS_CLOSE, [fd, 0, 0], &mut page), 0);
        assert_eq!(files.count(7), 0);
        assert_eq!(call(&mut files, &mut store, 7, SYS_READ, [fd, buf, 8], &mut page), EBADF);
        assert!(files.take_saved().is_none());
    }

    #[test]
    fn one_read_returns_at_most_max_read_bytes() {
        let (mut files, mut store) = (Small::new(), Files::seeded());
        let data: Vec<u8> = (0..2 * MAX_READ + 600).map(|n| (n / 7) as u8).collect();
        store.files.insert("docs/big.txt".into(), data.clone());
        let mut page = page_with("docs/big.txt");
        let fd = call(&mut files, &mut store, 1, SYS_OPEN, [BASE, 12, 0], &mut page);
        // The page has 2 KiB to write: a longer read faults, moving nothing.
        assert_eq!(call(&mut files, &mut store, 1, SYS_READ, [fd, BASE + 2048, 1 << 20], &mut page), EFAULT);
        let mut back = Vec::new();
        for want in [1000, 2048, 2048, 2048, 1648, 0] {
            assert_eq!(call(&mut files, &mut store, 1, SYS_READ, [fd, BASE + 2048, if back.is_empty() { 1000 } else { 2048 }], &mut page), want);
            back.extend_from_slice(&page.0[2048..2048 + want as usize]);
        }
        assert!(back == data);
        struct Wide(Vec<u8>);
        impl UserMemory for Wide {
            fn read(&mut self, _: u64, _: &mut [u8]) -> bool { false }
            fn write(&mut self, addr: u64, src: &[u8]) -> bool {
                self.0[addr as usize..addr as usize + src.len()].copy_from_slice(src);
                true
            }
        }
        // From the middle of a chunk, across two of them.
        assert_eq!(call(&mut files, &mut store, 1, SYS_SEEK, [fd, 100, 0], &mut page), 100);
        let mut wide = Wide(vec![0; 2 * MAX_READ]);
        assert_eq!(files.call(1, "note", SYS_READ, [fd, 0, 1 << 40], &mut wide, &mut store, &mut []), MAX_READ as u64);
        assert!(wide.0[..MAX_READ] == data[100..100 + MAX_READ]);
    }

    #[test]
    fn bad_paths_and_pointers_are_refused() {
        let (mut files, mut store) = (Small::new(), Files::seeded());
        for (path, why) in [
            ("missing.txt", ENOENT),
            ("docs", EISDIR),
            ("huge.bin", EFBIG),
            ("bad.txt", EIO),
            ("../hello.txt", EINVAL),
            ("docs/../hello.txt", EINVAL),
            ("./hello.txt", EINVAL),
            ("docs//big.txt", EINVAL),
            ("/", EINVAL),
        ] {
            let mut page = page_with(path);
            assert_eq!(call(&mut files, &mut store, 1, SYS_OPEN, [BASE, path.len() as u64, 0], &mut page), why, "{path}");
        }
        let mut page = page_with("hello.txt");
        // Length 0, too long, a stray third argument, an unmapped path.
        assert_eq!(call(&mut files, &mut store, 1, SYS_OPEN, [BASE, 0, 0], &mut page), EINVAL);
        assert_eq!(call(&mut files, &mut store, 1, SYS_OPEN, [BASE, MAX_PATH as u64 + 1, 0], &mut page), EINVAL);
        assert_eq!(call(&mut files, &mut store, 1, SYS_OPEN, [BASE, 9, 1], &mut page), EINVAL);
        assert_eq!(call(&mut files, &mut store, 1, SYS_OPEN, [0x1000, 9, 0], &mut page), EFAULT);
        assert_eq!(call(&mut files, &mut store, 1, SYS_OPEN, [BASE + 4090, 9, 0], &mut page), EFAULT);
        // A read into memory the program cannot write moves nothing on.
        let fd = call(&mut files, &mut store, 1, SYS_OPEN, [BASE, 9, 0], &mut page);
        assert_eq!(call(&mut files, &mut store, 1, SYS_READ, [fd, BASE + 16, 4], &mut page), EFAULT);
        assert_eq!(call(&mut files, &mut store, 1, SYS_READ, [fd, BASE + 2048, 5], &mut page), 5);
        assert_eq!(&page.0[2048..2053], b"Hello");
        // A file opened for reading takes no writes.
        assert_eq!(call(&mut files, &mut store, 1, SYS_WRITE, [fd, BASE, 4], &mut page), EBADF);
        assert_eq!(call(&mut files, &mut store, 1, SYS_CLOSE, [fd, 1, 0], &mut page), EINVAL);
        assert_eq!(call(&mut files, &mut store, 1, 99, [0, 0, 0], &mut page), ENOSYS);
    }

    #[test]
    fn descriptors_belong_to_one_process_and_one_open() {
        let (mut files, mut store) = (Small::new(), Files::seeded());
        let mut page = page_with("hello.txt");
        let first = call(&mut files, &mut store, 1, SYS_OPEN, [BASE, 9, 0], &mut page);
        let second = call(&mut files, &mut store, 2, SYS_OPEN, [BASE, 9, 0], &mut page);
        call(&mut files, &mut store, 3, SYS_OPEN, [BASE, 9, 0], &mut page);
        call(&mut files, &mut store, 3, SYS_OPEN, [BASE, 9, 0], &mut page);
        assert_eq!(call(&mut files, &mut store, 3, SYS_OPEN, [BASE, 9, 0], &mut page), EMFILE);
        // Process 2 cannot use or close process 1's descriptor.
        assert_eq!(call(&mut files, &mut store, 2, SYS_READ, [first, BASE + 2048, 4], &mut page), EBADF);
        assert_eq!(call(&mut files, &mut store, 2, SYS_CLOSE, [first, 0, 0], &mut page), EBADF);
        // Closed and reopened, the slot has a new descriptor; the old one
        // stays refused.
        assert_eq!(call(&mut files, &mut store, 1, SYS_CLOSE, [first, 0, 0], &mut page), 0);
        let again = call(&mut files, &mut store, 1, SYS_OPEN, [BASE, 9, 0], &mut page);
        assert_ne!(again, first);
        assert_eq!(again & 0xff, first & 0xff);
        assert_eq!(call(&mut files, &mut store, 1, SYS_READ, [first, BASE + 2048, 4], &mut page), EBADF);
        // An ended process's files are closed for it.
        assert_eq!(files.close_all(2), 1);
        assert_eq!(call(&mut files, &mut store, 2, SYS_READ, [second, BASE + 2048, 4], &mut page), EBADF);
        assert_eq!(files.count(1), 1);
    }

    #[test]
    fn a_program_writes_only_in_its_own_folder_and_close_saves_once() {
        let (mut files, mut store) = (Small::new(), Files::seeded());
        let mut page = page_with("note.txt");
        page.0[100..111].copy_from_slice(b"hello wolf\n");
        let fd = call(&mut files, &mut store, 5, SYS_CREATE, [BASE, 8, 0], &mut page);
        assert_eq!(fd & 0xff, 1);
        assert_eq!(call(&mut files, &mut store, 5, SYS_WRITE, [fd, BASE + 100, 6], &mut page), 6);
        assert_eq!(call(&mut files, &mut store, 5, SYS_WRITE, [fd, BASE + 106, 5], &mut page), 5);
        // Nothing reaches the volume before CLOSE, and reads are refused.
        assert!(!store.files.contains_key("data/note/note.txt"));
        assert_eq!(call(&mut files, &mut store, 5, SYS_READ, [fd, BASE + 2048, 4], &mut page), EBADF);
        assert_eq!(call(&mut files, &mut store, 5, SYS_CLOSE, [fd, 0, 0], &mut page), 0);
        assert_eq!(store.files["data/note/note.txt"], b"hello wolf\n");
        assert!(store.folders.iter().any(|f| f == "data/note"));
        let saved = files.take_saved().unwrap();
        assert_eq!((saved.pid, saved.bytes, saved.path()), (5, 11, "data/note/note.txt"));
        assert!(files.take_saved().is_none());
        // It reads back through OPEN like any file.
        let mut page = page_with("data/note/note.txt");
        let fd = call(&mut files, &mut store, 5, SYS_OPEN, [BASE, 18, 0], &mut page);
        assert_eq!(call(&mut files, &mut store, 5, SYS_READ, [fd, BASE + 2048, 64], &mut page), 11);
        // Names with a folder that is not there, or out of its own, are refused.
        for (path, why) in [("docs/x.txt", ENOENT), ("note.txt/x", ENOENT), ("/x.txt", EACCES), ("../x.txt", EINVAL), ("..", EINVAL)] {
            let mut page = page_with(path);
            assert_eq!(call(&mut files, &mut store, 5, SYS_CREATE, [BASE, path.len() as u64, 0], &mut page), why, "{path}");
        }
    }

    #[test]
    fn a_program_changes_only_its_own_folder() {
        let (mut files, mut store) = (Small::new(), Files::seeded());
        let name = |files: &mut Small, store: &mut Files, number, path: &str| {
            call(files, store, 5, number, [BASE, path.len() as u64, 0], &mut page_with(path))
        };
        let rename = |files: &mut Small, store: &mut Files, from: &str, to: &str| {
            let mut page = page_with(from);
            page.0[300..300 + to.len()].copy_from_slice(to.as_bytes());
            call(files, store, 5, SYS_RENAME, [BASE, (from.len() | to.len() << 16) as u64, BASE + 300], &mut page)
        };
        let done = |files: &mut Small| files.take_saved().map(|s| (s.did, s.path().to_string()));
        assert_eq!(name(&mut files, &mut store, SYS_MAKE_FOLDER, "old"), 0);
        assert_eq!(done(&mut files), Some((Did::MadeFolder, "data/note/old".into())));
        assert_eq!(name(&mut files, &mut store, SYS_MAKE_FOLDER, "old"), EEXIST);
        let fd = name(&mut files, &mut store, SYS_CREATE, "old/a");
        // What is being written, and the folder it is in, stay in place.
        assert_eq!(name(&mut files, &mut store, SYS_REMOVE, "old/a"), EBUSY);
        assert_eq!(name(&mut files, &mut store, SYS_REMOVE, "old"), EBUSY);
        assert_eq!(rename(&mut files, &mut store, "old", "new"), EBUSY);
        assert_eq!(rename(&mut files, &mut store, "b", "old/a"), EBUSY);
        assert_eq!(call(&mut files, &mut store, 5, SYS_CLOSE, [fd, 0, 0], &mut page_with("")), 0);
        assert_eq!(done(&mut files), Some((Did::Saved, "data/note/old/a".into())));
        assert_eq!(name(&mut files, &mut store, SYS_REMOVE, "old"), ENOTEMPTY);
        store.files.insert("data/note/b".into(), b"earlier".to_vec());
        assert_eq!(rename(&mut files, &mut store, "old/a", "b"), 0);
        assert_eq!(done(&mut files), Some((Did::Renamed, "data/note/b".into())));
        assert_eq!(store.files["data/note/b"], b"");
        assert_eq!(rename(&mut files, &mut store, "b", "old"), EEXIST);
        assert_eq!(rename(&mut files, &mut store, "old", "old/in/itself"), EINVAL);
        assert_eq!(name(&mut files, &mut store, SYS_REMOVE, "old"), 0);
        assert_eq!(name(&mut files, &mut store, SYS_REMOVE, "b"), 0);
        assert_eq!(done(&mut files), Some((Did::Removed, "data/note/b".into())));
        assert_eq!(name(&mut files, &mut store, SYS_REMOVE, "b"), ENOENT);
        // No name reaches another folder, not even the program's own as such.
        let before = store.files.clone();
        for number in [SYS_REMOVE, SYS_MAKE_FOLDER, SYS_CREATE] {
            for (path, why) in [("/hello.txt", EACCES), ("/data/note", EACCES), ("../ls/x", EINVAL), (".", EINVAL), ("/", EINVAL)] {
                assert_eq!(name(&mut files, &mut store, number, path), why, "{number} {path}");
            }
            assert_eq!(call(&mut files, &mut store, 5, number, [BASE, 1, 1], &mut page_with("x")), EINVAL);
            assert_eq!(call(&mut files, &mut store, 5, number, [BASE, 0, 0], &mut page_with("x")), EINVAL);
        }
        assert_eq!(name(&mut files, &mut store, SYS_REMOVE, "hello.txt"), ENOENT);
        assert_eq!(rename(&mut files, &mut store, "/hello.txt", "x"), EACCES);
        assert_eq!(rename(&mut files, &mut store, "x", "/hello.txt"), EACCES);
        assert_eq!(rename(&mut files, &mut store, "x", ""), EINVAL);
        assert_eq!(store.files, before);
        assert!(done(&mut files).is_none());
    }

    #[test]
    fn file_info_tells_size_kind_and_whose() {
        let (mut files, mut store) = (Small::new(), Files::seeded());
        store.folders.push("data/note".into());
        store.files.insert("data/note/n".into(), b"12345".to_vec());
        let mut info = |pid, path: &str, to: u64| {
            let mut page = page_with(path);
            let answer = call(&mut files, &mut store, pid, SYS_FILE_INFO, [BASE, path.len() as u64, to], &mut page);
            let word = |at: usize| u64::from_le_bytes(page.0[at..at + 8].try_into().unwrap());
            (answer, word(2048), word(2056))
        };
        assert_eq!(info(5, "docs/big.txt", BASE + 2048), (0, 600, 0));
        assert_eq!(info(5, "docs", BASE + 2048), (0, 0, INFO_FOLDER));
        assert_eq!(info(5, "data/note", BASE + 2048), (0, 0, INFO_FOLDER | INFO_OWN));
        assert_eq!(info(5, "data/note/n", BASE + 2048), (0, 5, INFO_OWN));
        // With the date, if there is one: the test's volume says when.
        for (path, date) in [("data/note/n", 1_800_000_000), ("docs/big.txt", 0)] {
            let mut page = page_with(path);
            let args = [BASE, path.len() as u64 | INFO_DATE, BASE + 2048];
            assert_eq!(call(&mut files, &mut store, 5, SYS_FILE_INFO, args, &mut page), 0);
            assert_eq!(page.0[2064..2072], u64::to_le_bytes(date));
        }
        let mut info = |pid, path: &str, to: u64| {
            let mut page = page_with(path);
            let answer = call(&mut files, &mut store, pid, SYS_FILE_INFO, [BASE, path.len() as u64, to], &mut page);
            (answer, page.0[2048], page.0[2064])
        };
        assert_eq!(info(5, "data/note/n", BASE + 2048), (0, 5, 0));
        assert_eq!(info(5, "nope", BASE + 2048), (ENOENT, 0, 0));
        assert_eq!(info(5, "../x", BASE + 2048), (EINVAL, 0, 0));
        assert_eq!(info(5, "hello.txt", BASE), (EFAULT, 0, 0));
        files.confine(6).unwrap();
        let mut page = page_with("hello.txt");
        assert_eq!(call(&mut files, &mut store, 6, SYS_FILE_INFO, [BASE, 9, BASE + 2048], &mut page), EACCES);
    }

    #[test]
    fn readers_keep_one_snapshot_across_replacement_removal_and_seek() {
        let (mut files, mut store) = (Small::new(), Files::seeded());
        let name = "data/note/note.txt";
        store.files.insert(name.into(), b"original contents".to_vec());
        let mut page = page_with(name);
        let old = call(&mut files, &mut store, 1, SYS_OPEN, [BASE, name.len() as u64, 0], &mut page);
        assert_eq!(call(&mut files, &mut store, 1, SYS_READ, [old, BASE+2048, 8], &mut page), 8);
        assert_eq!(&page.0[2048..2056], b"original");
        let mut write = page_with("note.txt");
        write.0[100..103].copy_from_slice(b"new");
        let writer = call(&mut files, &mut store, 2, SYS_CREATE, [BASE, 8, 0], &mut write);
        assert_eq!(call(&mut files, &mut store, 3, SYS_CREATE, [BASE, 8, 0], &mut write), EBUSY);
        assert_eq!(call(&mut files, &mut store, 2, SYS_WRITE, [writer, BASE+100, 3], &mut write), 3);
        assert_eq!(call(&mut files, &mut store, 2, SYS_CLOSE, [writer, 0, 0], &mut write), 0);
        let fresh = call(&mut files, &mut store, 3, SYS_OPEN, [BASE, name.len() as u64, 0], &mut page);
        assert_eq!(call(&mut files, &mut store, 3, SYS_READ, [fresh, BASE+2048, 16], &mut page), 3);
        assert_eq!(&page.0[2048..2051], b"new");
        store.files.remove(name);
        assert_eq!(call(&mut files, &mut store, 1, SYS_SEEK, [old, (-8i64) as u64, 2], &mut page), 9);
        assert_eq!(call(&mut files, &mut store, 1, SYS_READ, [old, BASE+2048, 12], &mut page), 8);
        assert_eq!(&page.0[2048..2056], b"contents");
        assert_eq!(files.close_all(1), 1);
        assert_eq!(files.pool.free(), 5);
        assert!((0..6).filter(|&n| !files.pool.used[n]).all(|n| files.pool.bytes[n].iter().all(|b| *b == 0)));
    }

    #[test]
    fn open_can_name_the_full_bounded_wolffs_path() {
        let (mut files, mut store) = (Small::new(), Files::seeded());
        let name = [std::vec!["x".repeat(255); 3].join("/"), std::vec!["y"; 28].join("/"), "z".repeat(199)].join("/");
        store.files.insert(name.clone(), b"deep".to_vec());
        let absolute = format!("/{name}");
        assert_eq!(absolute.len(), MAX_PATH);
        let mut page = page_with(&absolute);
        let fd = call(&mut files, &mut store, 1, SYS_OPEN, [BASE, absolute.len() as u64, 0], &mut page);
        assert!(fd > 0 && fd <= i64::MAX as u64);
        assert_eq!(call(&mut files, &mut store, 1, SYS_READ, [fd, BASE+2048, 8], &mut page), 4);
        assert_eq!(&page.0[2048..2052], b"deep");
        for bad in ["x".repeat(256), std::vec!["d"; 33].join("/")] {
            let mut page = page_with(&bad);
            assert_eq!(call(&mut files, &mut store, 1, SYS_OPEN, [BASE, bad.len() as u64, 0], &mut page), EINVAL);
        }
    }

    #[test]
    fn descriptor_exhaustion_never_wraps_or_leaks_a_buffer() {
        let (mut files, mut store) = (Small::new(), Files::seeded());
        let mut page = page_with("hello.txt");
        assert_eq!(call(&mut files, &mut store, 0, SYS_OPEN, [BASE, 9, 0], &mut page), EINVAL);
        files.generation = Small::MAX_GENERATION - 1;
        let fd = call(&mut files, &mut store, 1, SYS_OPEN, [BASE, 9, 0], &mut page);
        assert!(fd > 0 && fd <= i64::MAX as u64);
        assert_eq!(call(&mut files, &mut store, 1, SYS_CLOSE, [fd, 0, 0], &mut page), 0);
        assert_eq!(call(&mut files, &mut store, 1, SYS_OPEN, [BASE, 9, 0], &mut page), EMFILE);
        assert_eq!(call(&mut files, &mut store, 1, SYS_CREATE, [BASE, 9, 0], &mut page), EMFILE);
        assert!(files.open.iter().all(Option::is_none));
        assert_eq!(files.pool.free(), 6);
    }

    #[test]
    fn a_file_of_the_largest_size_is_written_saved_and_read_back() {
        // The desktop's own is a static; here it needs a large stack.
        std::thread::Builder::new().stack_size(64 << 20).spawn(|| {
            let (mut files, mut store) = (AppFiles::<2, 1, { FILE_CHUNKS + 1 }>::new(), Files::seeded());
            let mut scratch = vec![0u8; MAX_FILE];
            let mut page = page_with("big.bin");
            let mut go = |files: &mut AppFiles<2, 1, { FILE_CHUNKS + 1 }>, number, args, page: &mut Page| {
                files.call(1, "note", number, args, page, &mut store, &mut scratch)
            };
            let fd = go(&mut files, SYS_CREATE, [BASE, 7, 0], &mut page);
            for n in 0..MAX_FILE / MAX_READ {
                page.0[8..16].copy_from_slice(&(n as u64).to_le_bytes());
                assert_eq!(go(&mut files, SYS_WRITE, [fd, BASE, u64::MAX], &mut page), MAX_READ as u64);
            }
            assert_eq!(go(&mut files, SYS_WRITE, [fd, BASE, 1], &mut page), EFBIG);
            assert_eq!(go(&mut files, SYS_WRITE, [fd, 0x10, 1], &mut page), EFBIG);
            assert_eq!(go(&mut files, SYS_CLOSE, [fd, 0, 0], &mut page), 0);
            assert_eq!(files.pool.free(), FILE_CHUNKS + 1);
            let path = "data/note/big.bin";
            let mut page = page_with(path);
            let fd = go(&mut files, SYS_OPEN, [BASE, path.len() as u64, 0], &mut page);
            // Another reader of it does not fit beside this one.
            assert_eq!(go(&mut files, SYS_OPEN, [BASE, path.len() as u64, 0], &mut page), ENOMEM);
            assert_eq!(files.pool.free(), 1);
            for n in [0, 1, 500, MAX_FILE / CHUNK - 1] {
                assert_eq!(go(&mut files, SYS_SEEK, [fd, (n * CHUNK + 8) as u64, 0], &mut page), (n * CHUNK + 8) as u64);
                assert_eq!(go(&mut files, SYS_READ, [fd, BASE + 2048, 8], &mut page), 8);
                assert_eq!(page.0[2048..2056], (n as u64).to_le_bytes());
            }
            store.files.get_mut(path).unwrap().push(0);
            let mut more = vec![0u8; MAX_FILE + 1];
            assert_eq!(files.call(1, "note", SYS_CLOSE, [fd, 0, 0], &mut page, &mut store, &mut more), 0);
            assert_eq!(files.call(1, "note", SYS_OPEN, [BASE, path.len() as u64, 0], &mut page, &mut store, &mut more), EFBIG);
        }).unwrap().join().unwrap();
    }

    #[test]
    fn writes_are_bounded_and_an_unclosed_file_is_never_saved() {
        let (mut files, mut store) = (Small::new(), Files::seeded());
        let mut page = page_with("big.txt");
        let fd = call(&mut files, &mut store, 1, SYS_CREATE, [BASE, 7, 0], &mut page);
        // One byte first, so every full write crosses a chunk's end.
        assert_eq!(call(&mut files, &mut store, 1, SYS_WRITE, [fd, BASE, 1], &mut page), 1);
        for _ in 0..5 {
            assert_eq!(call(&mut files, &mut store, 1, SYS_WRITE, [fd, BASE, 9000], &mut page), MAX_READ as u64);
        }
        // The pool is empty: a write that needs more of it is refused
        // whole, and one that fits in the last chunk is not.
        assert_eq!(files.pool.free(), 0);
        assert_eq!(call(&mut files, &mut store, 1, SYS_WRITE, [fd, BASE, 9000], &mut page), ENOMEM);
        assert_eq!(call(&mut files, &mut store, 1, SYS_WRITE, [fd, BASE, 95], &mut page), 95);
        assert_eq!(call(&mut files, &mut store, 2, SYS_OPEN, [BASE, 9, 0], &mut page_with("hello.txt")), ENOMEM);
        assert_eq!(files.close_all(1), 1);
        assert_eq!(files.pool.free(), 6);
        let fd = call(&mut files, &mut store, 1, SYS_CREATE, [BASE, 7, 0], &mut page);
        assert_eq!(call(&mut files, &mut store, 1, SYS_WRITE, [fd, BASE, 100], &mut page), 100);
        // Faults on the second piece take nothing and give the chunk back.
        assert_eq!(call(&mut files, &mut store, 1, SYS_WRITE, [fd, BASE + 50, 4090], &mut page), EFAULT);
        assert_eq!(files.pool.free(), 5);
        // Two buffers: a third file being written must wait.
        assert_eq!(call(&mut files, &mut store, 2, SYS_CREATE, [BASE, 7, 0], &mut page), EBUSY);
        page.0[..7].copy_from_slice(b"two.txt");
        let other = call(&mut files, &mut store, 2, SYS_CREATE, [BASE, 7, 0], &mut page);
        page.0[..7].copy_from_slice(b"new.txt");
        assert_eq!(call(&mut files, &mut store, 3, SYS_CREATE, [BASE, 7, 0], &mut page), EMFILE);
        assert_eq!(call(&mut files, &mut store, 2, SYS_WRITE, [other, 0x10, 1], &mut page), EFAULT);
        // A process that ends unclosed saves nothing, and frees its buffer.
        assert_eq!(files.close_all(1), 1);
        assert!(!store.files.contains_key("data/note/big.txt"));
        assert!(call(&mut files, &mut store, 3, SYS_CREATE, [BASE, 7, 0], &mut page) & 0xff != 0);
        // A full volume refuses the save, and the descriptor is gone.
        store.full = true;
        assert_eq!(call(&mut files, &mut store, 2, SYS_CLOSE, [other, 0, 0], &mut page), ENOSPC);
        assert_eq!(call(&mut files, &mut store, 2, SYS_CLOSE, [other, 0, 0], &mut page), EBADF);
        assert!(files.take_saved().is_none());
    }

    /// A volume that holds files in parts, checks one step at a time, and
    /// brings a window only when it is asked for again.
    struct Large {
        files: Files,
        held: BTreeMap<u64, (Vec<u8>, bool)>,
        next: u64,
        steps: usize,
        bad: bool,
        room: bool,
        asked: Vec<(u64, usize)>,
        appended: Vec<usize>,
    }

    impl Large {
        fn new() -> Self {
            Self { files: Files::seeded(), held: BTreeMap::new(), next: 1, steps: 0, bad: false, room: true, asked: Vec::new(), appended: Vec::new() }
        }
    }

    impl Store for Large {
        fn read_file(&mut self, path: &str, out: &mut [u8]) -> Result<usize, Fail> { self.files.read_file(path, out) }
        fn make_folder(&mut self, path: &str) -> Result<(), Fail> { self.files.make_folder(path) }
        fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), Fail> { self.files.write_file(path, data) }
        fn list(&mut self, path: &str, each: &mut dyn FnMut(&str, bool)) -> Result<(), Fail> { self.files.list(path, each) }
        fn remove(&mut self, path: &str) -> Result<(), Fail> { self.files.remove(path) }
        fn rename(&mut self, from: &str, to: &str) -> Result<(), Fail> { self.files.rename(from, to) }
        fn info(&mut self, path: &str) -> Result<(u64, bool), Fail> { self.files.info(path) }
        fn volume_room(&mut self) -> Option<(u64, u64)> { self.files.volume_room() }
        fn room(&mut self, _: u64, _: usize) -> bool { self.room }
        fn parts(&mut self, _: Option<&str>) -> Option<&mut dyn Parts> { Some(self) }
    }

    impl Parts for Large {
        fn hold(&mut self, path: &str) -> Result<(u64, u64), Fail> {
            let data = self.files.files.get(path).ok_or(Fail::NotFound)?.clone();
            let (id, size) = (self.draft()?, data.len() as u64);
            self.held.insert(id, (data, false));
            Ok((id, size))
        }
        fn check(&mut self, _: u64, id: u64) -> Result<Checked, Fail> {
            self.steps += 1;
            match self.steps % 12 {
                0 if self.bad => Err(Fail::Io),
                0 => {
                    self.held.get_mut(&id).unwrap().1 = true;
                    Ok(Checked::Whole)
                }
                5 => Ok(Checked::Waits),
                _ => Ok(Checked::Went),
            }
        }
        fn ready(&mut self, _: u64, _: u64, offset: u64, len: usize) -> bool {
            let again = self.asked.last() == Some(&(offset, len));
            self.asked.push((offset, len));
            again
        }
        fn read(&mut self, id: u64, offset: u64, out: &mut [u8]) -> Result<usize, Fail> {
            let (data, whole) = &self.held[&id];
            assert!(whole, "read before it was checked");
            let part = &data[offset as usize..][..out.len()];
            out.copy_from_slice(part);
            Ok(part.len())
        }
        fn draft(&mut self) -> Result<u64, Fail> {
            self.next += 1;
            self.held.insert(self.next, (Vec::new(), false));
            Ok(self.next)
        }
        fn append(&mut self, id: u64, data: &[u8]) -> Result<(), Fail> {
            if self.files.full {
                return Err(Fail::Full);
            }
            let held = &mut self.held.get_mut(&id).unwrap().0;
            assert!(held.len() % CHUNK == 0);
            held.extend_from_slice(data);
            self.appended.push(data.len());
            Ok(())
        }
        fn finish(&mut self, id: u64, path: &str) -> Result<(), Fail> {
            let data = self.held.remove(&id).unwrap().0;
            self.files.write_file(path, &data)
        }
        fn let_go(&mut self, id: u64) { self.held.remove(&id); }
    }

    type Desk = AppFiles<4, 2, 600>;

    /// As the desktop does it: asked until it is ready, then answered. How
    /// often it was not, and the answer.
    fn served(files: &mut Desk, store: &mut Large, pid: u64, number: u64, args: [u64; 3], page: &mut Page) -> (usize, u64) {
        let mut scratch = vec![0u8; WHOLE + CHUNK];
        for waits in 0..100 {
            if files.ready(pid, "note", number, args, page, store) {
                return (waits, files.call(pid, "note", number, args, page, store, &mut scratch));
            }
        }
        panic!("{number} waits for ever");
    }

    fn on_a_large_stack(test: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new().stack_size(64 << 20).spawn(test).unwrap().join().unwrap();
    }

    fn film(len: usize) -> Vec<u8> {
        (0..len as u32).map(|n| (n ^ n >> 9) as u8).collect()
    }

    #[test]
    fn a_large_file_is_checked_and_read_in_parts_and_stays_as_it_was() {
        on_a_large_stack(|| {
            let (mut files, mut store) = (Box::new(Desk::new()), Large::new());
            let film = film(9 * WHOLE + 77);
            store.files.files.insert("film".into(), film.clone());
            let mut page = page_with("film");
            let (waits, fd) = served(&mut files, &mut store, 5, SYS_OPEN, [BASE, 4, 0], &mut page);
            // It waited for the disk, and let the desktop go on between.
            assert_eq!((waits, store.steps, store.held.len()), (1, 12, 1));
            assert!(fd <= i64::MAX as u64 && files.pool.free() == 600);
            store.files.files.remove("film");
            let mut read = |files: &mut Desk, store: &mut Large, at: usize, len: u64| {
                assert_eq!(served(files, store, 5, SYS_SEEK, [fd, at as u64, 0], &mut page), (0, at as u64));
                let (waits, got) = served(files, store, 5, SYS_READ, [fd, BASE + 2048, len], &mut page);
                assert!(page.0[2048..][..got as usize] == film[at..at + got as usize]);
                (waits, got)
            };
            assert_eq!(read(&mut files, &mut store, 0, 100), (1, 100));
            assert_eq!(read(&mut files, &mut store, 60_000, 2000), (0, 2000));
            // Across the end of a window both are needed.
            assert_eq!(read(&mut files, &mut store, 65_000, 1500), (1, 1500));
            assert_eq!(store.asked.last(), Some(&(0, 2 * 65_536)));
            assert_eq!(read(&mut files, &mut store, film.len() - 10, 500), (1, 10));
            assert_eq!(read(&mut files, &mut store, film.len(), 500).1, 0);
            assert_eq!(files.call(5, "note", SYS_CLOSE, [fd, 0, 0], &mut page_with(""), &mut store, &mut []), 0);
            assert!(store.held.is_empty());
        });
    }

    #[test]
    fn a_damaged_large_file_does_not_open_and_nothing_stays_held() {
        on_a_large_stack(|| {
            let (mut files, mut store) = (Box::new(Desk::new()), Large::new());
            store.files.files.insert("film".into(), film(2 * WHOLE));
            store.bad = true;
            let mut page = page_with("film");
            assert_eq!(served(&mut files, &mut store, 5, SYS_OPEN, [BASE, 4, 0], &mut page).1, EIO);
            assert!(store.held.is_empty());
            // One that ends while its file is checked holds nothing either.
            (store.bad, store.steps) = (false, 0);
            assert!(!files.ready(5, "note", SYS_OPEN, [BASE, 4, 0], &mut page, &mut store));
            assert_eq!((store.held.len(), files.close_all(5)), (1, 0));
            files.let_go(&mut store);
            assert!(store.held.is_empty());
            // What it began is not what the next one with its number gets, and
            // a file that went away while it was checked is still that file.
            store.steps = 0;
            assert!(!files.ready(5, "note", SYS_OPEN, [BASE, 4, 0], &mut page, &mut store));
            store.files.files.remove("film");
            let (_, fd) = served(&mut files, &mut store, 5, SYS_OPEN, [BASE, 4, 0], &mut page);
            assert_eq!(served(&mut files, &mut store, 5, SYS_READ, [fd, BASE + 2048, 9], &mut page).1, 9);
            // A path that is nonsense by then opens nothing.
            store.files.files.insert("film".into(), film(2 * WHOLE));
            store.steps = 0;
            assert!(!files.ready(6, "note", SYS_OPEN, [BASE, 4, 0], &mut page, &mut store));
            assert_eq!(served(&mut files, &mut store, 6, SYS_OPEN, [BASE, 0, 0], &mut page).1, EINVAL);
            assert_eq!(store.held.len(), 1);
        });
    }

    #[test]
    fn a_large_file_is_written_in_parts_and_seen_once_it_is_whole() {
        on_a_large_stack(|| {
            let (mut files, mut store) = (Box::new(Desk::new()), Large::new());
            let film = film(3 * WHOLE + 5000);
            let mut page = page_with("film");
            let (_, fd) = served(&mut files, &mut store, 5, SYS_CREATE, [BASE, 4, 0], &mut page);
            // Parts that are no whole chunks.
            for part in film.chunks(3001) {
                page.0[..part.len()].copy_from_slice(part);
                assert_eq!(served(&mut files, &mut store, 5, SYS_WRITE, [fd, BASE, part.len() as u64], &mut page), (0, part.len() as u64));
                assert!(files.pool.free() >= 600 - WHOLE / CHUNK && !store.files.files.contains_key("data/note/film"));
            }
            assert_eq!(store.appended.len(), 3);
            assert_eq!(served(&mut files, &mut store, 5, SYS_CLOSE, [fd, 0, 0], &mut page), (0, 0));
            assert!(store.files.files["data/note/film"] == film);
            assert_eq!(files.take_saved().unwrap().bytes, film.len());
            assert_eq!((files.pool.free(), store.held.len()), (600, 0));
        });
    }

    #[test]
    fn a_large_file_on_a_full_disk_is_refused_and_one_not_closed_is_gone() {
        on_a_large_stack(|| {
            let (mut files, mut store) = (Box::new(Desk::new()), Large::new());
            let mut page = page_with("film");
            let (_, fd) = served(&mut files, &mut store, 5, SYS_CREATE, [BASE, 4, 0], &mut page);
            let mut write = |files: &mut Desk, store: &mut Large| served(files, store, 5, SYS_WRITE, [fd, BASE, 4096], &mut page).1;
            for _ in 0..WHOLE / CHUNK {
                assert_eq!(write(&mut files, &mut store), 4096);
            }
            store.files.full = true;
            assert_eq!((write(&mut files, &mut store), write(&mut files, &mut store)), (ENOSPC, ENOSPC));
            // Nothing was lost by that.
            store.files.full = false;
            assert_eq!(write(&mut files, &mut store), 4096);
            assert_eq!((store.appended.clone(), store.held.len()), (vec![WHOLE], 1));
            // Where there is no room to write now, the program waits.
            store.room = false;
            assert!(!files.ready(5, "note", SYS_CLOSE, [fd, 0, 0], &mut page_with(""), &mut store));
            assert_eq!(files.close_all(5), 1);
            files.let_go(&mut store);
            assert!(store.held.is_empty() && !store.files.files.contains_key("data/note/film"));
            assert_eq!(files.pool.free(), 600);
        });
    }
}
