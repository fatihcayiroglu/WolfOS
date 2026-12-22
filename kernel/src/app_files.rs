//! The file calls Ring 3 programs make on the desktop (ADR-0343).
//!
//! A program asks with INT 0x80: OPEN (6: path address, path length),
//! READ (7: descriptor, buffer address, byte count) and CLOSE (8:
//! descriptor). `user_app` stops the program's slice with the call
//! pending; the desktop answers it between slices through `AppFiles`,
//! which reads WolfFS and touches the program's memory only through
//! `UserMemory` (page walks over the process's own frames, never a raw
//! user pointer). Then the program resumes with the answer in RAX.
//!
//! Programs may only read: there is no call that writes, makes or
//! removes a file. Paths are relative to the volume's root; `.` and `..`
//! are refused, so a program cannot name anything outside it. Each
//! process has its own descriptors; a descriptor of another process, or
//! one already closed (its slot reused), is refused. Errors are negative
//! errno values in RAX, as in the base ABI.

pub const SYS_OPEN: u64 = 6;
pub const SYS_READ: u64 = 7;
pub const SYS_CLOSE: u64 = 8;
/// Longest path OPEN takes, in bytes.
pub const MAX_PATH: usize = 63;
/// Most bytes one READ returns.
pub const MAX_READ: usize = 256;

pub const ENOENT: u64 = (-2i64) as u64;
pub const EIO: u64 = (-5i64) as u64;
pub const EBADF: u64 = (-9i64) as u64;
pub const EFAULT: u64 = (-14i64) as u64;
pub const EISDIR: u64 = (-21i64) as u64;
pub const EINVAL: u64 = (-22i64) as u64;
pub const EMFILE: u64 = (-24i64) as u64;
pub const EFBIG: u64 = (-27i64) as u64;
pub const ENOSYS: u64 = (-38i64) as u64;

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
    NotFound,
    Folder,
    TooLarge,
    /// The volume could not be read.
    Io,
}

/// Where the files are: the desktop's WolfFS volume.
pub trait Store {
    /// The whole file at `path` into `out`; its length.
    fn read_file(&mut self, path: &str, out: &mut [u8]) -> Result<usize, Fail>;
}

#[derive(Clone, Copy)]
struct Open {
    pid: u64,
    path: [u8; MAX_PATH],
    len: usize,
    offset: usize,
    generation: u64,
}

/// Every process's open files, `N` at most in all.
pub struct AppFiles<const N: usize> {
    open: [Option<Open>; N],
    generation: u64,
}

impl<const N: usize> AppFiles<N> {
    pub const fn new() -> Self {
        Self { open: [None; N], generation: 0 }
    }

    /// Answer one call of `pid`. `scratch` holds a whole file while it is
    /// read.
    pub fn call(
        &mut self,
        pid: u64,
        number: u64,
        args: [u64; 3],
        memory: &mut dyn UserMemory,
        store: &mut dyn Store,
        scratch: &mut [u8],
    ) -> u64 {
        match number {
            SYS_OPEN => self.open(pid, args, memory, store, scratch),
            SYS_READ => self.read(pid, args, memory, store, scratch),
            SYS_CLOSE if args[1] == 0 && args[2] == 0 => match self.find(pid, args[0]) {
                Some(slot) => {
                    self.open[slot] = None;
                    0
                }
                None => EBADF,
            },
            SYS_CLOSE => EINVAL,
            _ => ENOSYS,
        }
    }

    /// Close everything `pid` left open; how many.
    pub fn close_all(&mut self, pid: u64) -> usize {
        let mut closed = 0;
        for slot in self.open.iter_mut() {
            if slot.is_some_and(|open| open.pid == pid) {
                *slot = None;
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

    fn open(
        &mut self,
        pid: u64,
        [addr, len, zero]: [u64; 3],
        memory: &mut dyn UserMemory,
        store: &mut dyn Store,
        scratch: &mut [u8],
    ) -> u64 {
        let len = len as usize;
        if zero != 0 || len == 0 || len > MAX_PATH {
            return EINVAL;
        }
        let mut path = [0u8; MAX_PATH];
        if !memory.read(addr, &mut path[..len]) {
            return EFAULT;
        }
        let Some(name) = inside(&path[..len]) else { return EINVAL };
        if let Err(fail) = store.read_file(name, scratch) {
            return errno(fail);
        }
        let Some(slot) = self.open.iter().position(Option::is_none) else { return EMFILE };
        self.generation += 1;
        let mut open = Open { pid, path: [0; MAX_PATH], len: name.len(), offset: 0, generation: self.generation };
        open.path[..name.len()].copy_from_slice(name.as_bytes());
        self.open[slot] = Some(open);
        descriptor(slot, self.generation)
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
        let path = core::str::from_utf8(&open.path[..open.len]).unwrap_or("");
        let size = match store.read_file(path, scratch) {
            Ok(size) => size,
            Err(fail) => return errno(fail),
        };
        let start = open.offset.min(size);
        let take = (count as usize).min(MAX_READ).min(size - start);
        if take > 0 && !memory.write(addr, &scratch[start..start + take]) {
            return EFAULT;
        }
        open.offset = start + take;
        take as u64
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
        Fail::NotFound => ENOENT,
        Fail::Folder => EISDIR,
        Fail::TooLarge => EFBIG,
        Fail::Io => EIO,
    }
}

/// The volume path `bytes` names: UTF-8, an optional leading `/`, no
/// empty, `.` or `..` part.
fn inside(bytes: &[u8]) -> Option<&str> {
    let text = core::str::from_utf8(bytes).ok()?;
    let text = text.strip_prefix('/').unwrap_or(text);
    let fine = !text.is_empty()
        && text.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
        && !text.chars().any(char::is_control);
    fine.then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    struct Files;

    impl Store for Files {
        fn read_file(&mut self, path: &str, out: &mut [u8]) -> Result<usize, Fail> {
            let data: &[u8] = match path {
                "hello.txt" => b"Hello from WolfFS.\n",
                "docs/big.txt" => &[b'x'; 600],
                "docs" => return Err(Fail::Folder),
                "huge.bin" => return Err(Fail::TooLarge),
                "bad.txt" => return Err(Fail::Io),
                _ => return Err(Fail::NotFound),
            };
            out[..data.len()].copy_from_slice(data);
            Ok(data.len())
        }
    }

    fn page_with(path: &str) -> Page {
        let mut page = Page([0; 4096]);
        page.0[..path.len()].copy_from_slice(path.as_bytes());
        page
    }

    fn call(files: &mut AppFiles<4>, pid: u64, number: u64, args: [u64; 3], page: &mut Page) -> u64 {
        let mut scratch = [0u8; 1024];
        files.call(pid, number, args, page, &mut Files, &mut scratch)
    }

    #[test]
    fn a_program_opens_reads_to_the_end_and_closes() {
        let mut files = AppFiles::<4>::new();
        let mut page = page_with("/hello.txt");
        let fd = call(&mut files, 7, SYS_OPEN, [BASE, 10, 0], &mut page);
        assert_eq!(fd, descriptor(0, 1));
        assert_eq!(files.count(7), 1);
        // Reads land in the buffer, eight bytes at a time here.
        let buf = BASE + 3000;
        assert_eq!(call(&mut files, 7, SYS_READ, [fd, buf, 8], &mut page), 8);
        assert_eq!(&page.0[3000..3008], b"Hello fr");
        assert_eq!(call(&mut files, 7, SYS_READ, [fd, buf, 100], &mut page), 11);
        assert_eq!(&page.0[3000..3011], b"om WolfFS.\n");
        assert_eq!(call(&mut files, 7, SYS_READ, [fd, buf, 100], &mut page), 0);
        assert_eq!(call(&mut files, 7, SYS_CLOSE, [fd, 0, 0], &mut page), 0);
        assert_eq!(files.count(7), 0);
        assert_eq!(call(&mut files, 7, SYS_READ, [fd, buf, 8], &mut page), EBADF);
    }

    #[test]
    fn one_read_returns_at_most_max_read_bytes() {
        let mut files = AppFiles::<4>::new();
        let mut page = page_with("docs/big.txt");
        let fd = call(&mut files, 1, SYS_OPEN, [BASE, 12, 0], &mut page);
        assert_eq!(call(&mut files, 1, SYS_READ, [fd, BASE + 2048, 1000], &mut page), MAX_READ as u64);
        assert_eq!(call(&mut files, 1, SYS_READ, [fd, BASE + 2048, 1000], &mut page), MAX_READ as u64);
        assert_eq!(call(&mut files, 1, SYS_READ, [fd, BASE + 2048, 1000], &mut page), 600 - 2 * MAX_READ as u64);
    }

    #[test]
    fn bad_paths_and_pointers_are_refused() {
        let mut files = AppFiles::<4>::new();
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
            assert_eq!(call(&mut files, 1, SYS_OPEN, [BASE, path.len() as u64, 0], &mut page), why, "{path}");
        }
        let mut page = page_with("hello.txt");
        // Length 0, too long, a stray third argument, an unmapped path.
        assert_eq!(call(&mut files, 1, SYS_OPEN, [BASE, 0, 0], &mut page), EINVAL);
        assert_eq!(call(&mut files, 1, SYS_OPEN, [BASE, MAX_PATH as u64 + 1, 0], &mut page), EINVAL);
        assert_eq!(call(&mut files, 1, SYS_OPEN, [BASE, 9, 1], &mut page), EINVAL);
        assert_eq!(call(&mut files, 1, SYS_OPEN, [0x1000, 9, 0], &mut page), EFAULT);
        assert_eq!(call(&mut files, 1, SYS_OPEN, [BASE + 4090, 9, 0], &mut page), EFAULT);
        // A read into memory the program cannot write moves nothing on.
        let fd = call(&mut files, 1, SYS_OPEN, [BASE, 9, 0], &mut page);
        assert_eq!(call(&mut files, 1, SYS_READ, [fd, BASE + 16, 4], &mut page), EFAULT);
        assert_eq!(call(&mut files, 1, SYS_READ, [fd, BASE + 2048, 5], &mut page), 5);
        assert_eq!(&page.0[2048..2053], b"Hello");
        assert_eq!(call(&mut files, 1, SYS_CLOSE, [fd, 1, 0], &mut page), EINVAL);
        assert_eq!(call(&mut files, 1, 99, [0, 0, 0], &mut page), ENOSYS);
    }

    #[test]
    fn descriptors_belong_to_one_process_and_one_open() {
        let mut files = AppFiles::<2>::new();
        let mut page = page_with("hello.txt");
        let mut scratch = [0u8; 64];
        let mut open = |files: &mut AppFiles<2>, pid| files.call(pid, SYS_OPEN, [BASE, 9, 0], &mut page, &mut Files, &mut scratch);
        let first = open(&mut files, 1);
        let second = open(&mut files, 2);
        assert_eq!(open(&mut files, 3), EMFILE);
        // Process 2 cannot use or close process 1's descriptor.
        let mut page = page_with("hello.txt");
        let mut scratch = [0u8; 64];
        assert_eq!(files.call(2, SYS_READ, [first, BASE + 2048, 4], &mut page, &mut Files, &mut scratch), EBADF);
        assert_eq!(files.call(2, SYS_CLOSE, [first, 0, 0], &mut page, &mut Files, &mut scratch), EBADF);
        // Closed and reopened, the slot has a new descriptor; the old one
        // stays refused.
        assert_eq!(files.call(1, SYS_CLOSE, [first, 0, 0], &mut page, &mut Files, &mut scratch), 0);
        let again = files.call(1, SYS_OPEN, [BASE, 9, 0], &mut page, &mut Files, &mut scratch);
        assert_ne!(again, first);
        assert_eq!(again & 0xff, first & 0xff);
        assert_eq!(files.call(1, SYS_READ, [first, BASE + 2048, 4], &mut page, &mut Files, &mut scratch), EBADF);
        // An ended process's files are closed for it.
        assert_eq!(files.close_all(2), 1);
        assert_eq!(files.call(2, SYS_READ, [second, BASE + 2048, 4], &mut page, &mut Files, &mut scratch), EBADF);
        assert_eq!(files.count(1), 1);
    }
}
