//! Files by their numbers, and what is known about them.

use alloc::vec::Vec;
use core::ptr::null_mut;

use crate::{
    lock::Shared,
    queue,
    raw::{self, get, put, text},
    socket,
    string::{self, new_text},
    sys::{Answer, fail, sys, told},
    terminal,
};
use wolfos_macho::abi::{self, STAT, STATFS, STATVFS, errno};

/// Darwin's word for "from the folder one is in", and Linux'.
const HERE: i32 = -2;
fn folder(darwin: i32) -> i64 {
    if darwin == HERE { -100 } else { darwin.into() }
}
/// `...at`'s flags: Darwin's and Linux'.
fn at_flags(darwin: i32) -> Option<u64> {
    let known = [(0x10, 0x200), (0x20, 0x100), (0x40, 0x400), (0x80, 0x200)];
    let all = known.iter().fold(0, |all, k| all | k.0);
    (darwin & !all == 0).then(|| known.iter().filter(|k| darwin & k.0 != 0).fold(0, |all, k| all | k.1))
}

/// A function that is no more than Linux' system call.
macro_rules! same {
    ($($name:ident $number:literal ($($arg:ident: $kind:ty),*) -> $back:ty;)*) => {
        $(pub extern "C" fn $name($($arg: $kind),*) -> $back { told(sys!($number $(, $arg)*)) as $back })*
    };
}
same! {
    read 0 (file: i32, to: *mut u8, count: usize) -> isize;
    pread 17 (file: i32, to: *mut u8, count: usize, at: i64) -> isize;
    pwrite 18 (file: i32, from: *const u8, count: usize, at: i64) -> isize;
    readv 19 (file: i32, parts: *const u8, count: i32) -> isize;
    writev 20 (file: i32, parts: *const u8, count: i32) -> isize;
    lseek 8 (file: i32, by: i64, from: i32) -> i64;
    dup 32 (file: i32) -> i32;
    dup2 33 (file: i32, to: i32) -> i32;
    pipe 22 (to: *mut i32) -> i32;
    fsync 74 (file: i32) -> i32;
    ftruncate 77 (file: i32, size: i64) -> i32;
    truncate 76 (path: *const u8, size: i64) -> i32;
    chdir 80 (path: *const u8) -> i32;
    fchdir 81 (file: i32) -> i32;
    chroot 161 (path: *const u8) -> i32;
    mkdir 83 (path: *const u8, mode: u32) -> i32;
    rmdir 84 (path: *const u8) -> i32;
    link 86 (from: *const u8, to: *const u8) -> i32;
    unlink 87 (path: *const u8) -> i32;
    symlink 88 (to: *const u8, path: *const u8) -> i32;
    readlink 89 (path: *const u8, to: *mut u8, size: usize) -> isize;
    chmod 90 (path: *const u8, mode: u32) -> i32;
    fchmod 91 (file: i32, mode: u32) -> i32;
    chown 92 (path: *const u8, person: u32, group: u32) -> i32;
    fchown 93 (file: i32, person: u32, group: u32) -> i32;
    lchown 94 (path: *const u8, person: u32, group: u32) -> i32;
    umask 95 (mask: u32) -> u32;
    access 21 (path: *const u8, how: i32) -> i32;
    flock 73 (file: i32, how: i32) -> i32;
    poll 7 (files: *mut u8, count: u32, most: i32) -> i32;
    munmap 11 (at: *mut u8, size: usize) -> i32;
    mprotect 10 (at: *mut u8, size: usize, how: i32) -> i32;
    msync 26 (at: *mut u8, size: usize, how: i32) -> i32;
}

/// The mode comes third, and is only there if a file may be made.
pub extern "C" fn open(path: *const u8, flags: u32, mode: u32) -> i32 {
    openat(HERE, path, flags, mode)
}
pub extern "C" fn openat(from: i32, path: *const u8, flags: u32, mode: u32) -> i32 {
    match abi::open_to_linux(flags) {
        Some(linux) => told(sys!(257, folder(from), path, linux, mode)) as i32,
        None => fail(errno::EINVAL) as i32,
    }
}
pub extern "C" fn creat(path: *const u8, mode: u32) -> i32 {
    open(path, 0x601, mode)
}
/// The third word is a number or an address.
pub extern "C" fn fcntl(file: i32, what: i32, with: u64) -> i32 {
    let answer = match what {
        0..=2 => sys!(72, file, what, with),
        3 => sys!(72, file, 3).map(|flags| abi::open_from_linux(flags as u32).into()),
        4 => match abi::open_to_linux(with as u32 & 0xffff) {
            Some(linux) => sys!(72, file, 4, linux),
            None => Err(errno::EINVAL),
        },
        // No reading ahead, no keeping: these only say what would be faster.
        45 | 48 => sys!(72, file, 1).map(|_| 0),
        51 | 85 => sys!(74, file),
        67 => sys!(72, file, 1030, with),
        _ => Err(errno::EINVAL),
    };
    told(answer) as i32
}
pub fn is_terminal(file: i32) -> bool {
    let mut about = [0u8; 64];
    sys!(16, file, 0x5401, about.as_mut_ptr()).is_ok()
}
pub extern "C" fn isatty(file: i32) -> i32 {
    if is_terminal(file) {
        return 1;
    }
    fail(errno::ENOTTY);
    0
}
pub extern "C" fn ioctl(file: i32, what: u64, with: u64) -> i32 {
    let linux = match what as u32 {
        // How large the window is
        0x4008_7468 => 0x5413,
        0x8008_7467 => 0x5414,
        0x2000_6601 => 0x5451,
        0x2000_6602 => 0x5450,
        0x4004_667f => 0x541b,
        0x8004_667e => 0x5421,
        what => return terminal::call(file, what, with).unwrap_or_else(|| fail(errno::ENOTTY) as i32),
    };
    told(sys!(16, file, linux, with)) as i32
}

pub extern "C" fn write(file: i32, from: *const u8, count: usize) -> isize {
    if socket::is_quiet(file) {
        return socket::send(file, from, count, 0);
    }
    told(sys!(1, file, from, count)) as isize
}
pub extern "C" fn close(file: i32) -> i32 {
    socket::closed(file);
    queue::closed(file);
    told(sys!(3, file)) as i32
}

fn about(answer: impl FnOnce(*mut u8) -> Answer, to: *mut [u8; STAT]) -> i32 {
    let mut linux = [0; STAT];
    match answer(linux.as_mut_ptr()) {
        Ok(_) => {
            put(to, abi::stat(&linux));
            0
        }
        Err(errno) => fail(errno) as i32,
    }
}
pub extern "C" fn stat(path: *const u8, to: *mut [u8; STAT]) -> i32 {
    about(|own| sys!(4, path, own), to)
}
pub extern "C" fn lstat(path: *const u8, to: *mut [u8; STAT]) -> i32 {
    about(|own| sys!(6, path, own), to)
}
pub extern "C" fn fstat(file: i32, to: *mut [u8; STAT]) -> i32 {
    about(|own| sys!(5, file, own), to)
}
type Linux = [u8; 120];
fn volume(answer: impl FnOnce(*mut u8) -> Answer) -> Result<Linux, i32> {
    let mut linux = [0; 120];
    answer(linux.as_mut_ptr()).map(|_| linux)
}
fn give<const N: usize>(volume: Result<Linux, i32>, to: *mut [u8; N], darwin: impl FnOnce(&Linux) -> [u8; N]) -> i32 {
    match volume {
        Ok(linux) => {
            put(to, darwin(&linux));
            0
        }
        Err(errno) => fail(errno) as i32,
    }
}
/// Bytes of the volume a path is on: all, and free.
pub fn volume_room(path: *const u8) -> Result<(u64, u64), i32> {
    let linux = volume(|own| sys!(137, path, own))?;
    let long = |at: usize| u64::from_le_bytes(linux[at..at + 8].try_into().unwrap_or([0; 8]));
    Ok((long(16) * long(8), long(32) * long(8)))
}
pub extern "C" fn statfs(path: *const u8, to: *mut [u8; STATFS]) -> i32 {
    give(volume(|own| sys!(137, path, own)), to, |linux| abi::statfs(linux, b"/"))
}
pub extern "C" fn fstatfs(file: i32, to: *mut [u8; STATFS]) -> i32 {
    give(volume(|own| sys!(138, file, own)), to, |linux| abi::statfs(linux, b"/"))
}
pub extern "C" fn statvfs(path: *const u8, to: *mut [u8; STATVFS]) -> i32 {
    give(volume(|own| sys!(137, path, own)), to, abi::statvfs)
}
pub extern "C" fn fstatvfs(file: i32, to: *mut [u8; STATVFS]) -> i32 {
    give(volume(|own| sys!(138, file, own)), to, abi::statvfs)
}
pub extern "C" fn fstatat(from: i32, path: *const u8, to: *mut [u8; STAT], flags: i32) -> i32 {
    match at_flags(flags) {
        Some(linux) => about(|own| sys!(262, folder(from), path, own, linux), to),
        None => fail(errno::EINVAL) as i32,
    }
}
pub extern "C" fn faccessat(from: i32, path: *const u8, how: i32, _: i32) -> i32 {
    told(sys!(269, folder(from), path, how)) as i32
}
pub extern "C" fn unlinkat(from: i32, path: *const u8, flags: i32) -> i32 {
    match at_flags(flags) {
        Some(linux) => told(sys!(263, folder(from), path, linux)) as i32,
        None => fail(errno::EINVAL) as i32,
    }
}
pub extern "C" fn mkdirat(from: i32, path: *const u8, mode: u32) -> i32 {
    told(sys!(258, folder(from), path, mode)) as i32
}
pub extern "C" fn renameat(from: i32, old: *const u8, to: i32, new: *const u8) -> i32 {
    told(sys!(264, folder(from), old, folder(to), new)) as i32
}
pub extern "C" fn readlinkat(from: i32, path: *const u8, to: *mut u8, size: usize) -> isize {
    told(sys!(267, folder(from), path, to, size)) as isize
}
pub extern "C" fn fchmodat(from: i32, path: *const u8, mode: u32, _: i32) -> i32 {
    told(sys!(268, folder(from), path, mode)) as i32
}
/// Darwin's `now` and `leave it` are -1 and -2; Linux has numbers beyond a
/// second for them.
fn dates(from: *const [[i64; 2]; 2]) -> [[i64; 2]; 2] {
    if from.is_null() {
        return [[0, (1 << 30) - 1]; 2];
    }
    get(from).map(|[seconds, part]| match part {
        -1 => [0, (1 << 30) - 1],
        -2 => [0, (1 << 30) - 2],
        part => [seconds, part],
    })
}
pub extern "C" fn utimensat(from: i32, path: *const u8, times: *const [[i64; 2]; 2], flags: i32) -> i32 {
    let (times, Some(linux)) = (dates(times), at_flags(flags)) else { return fail(errno::EINVAL) as i32 };
    told(sys!(280, folder(from), path, times.as_ptr(), linux)) as i32
}
pub extern "C" fn futimens(file: i32, times: *const [[i64; 2]; 2]) -> i32 {
    let times = dates(times);
    told(sys!(280, file, 0, times.as_ptr(), 0)) as i32
}
/// The microseconds of a time have four bytes.
fn small_dates(from: *const [[i64; 2]; 2]) -> [[i64; 2]; 2] {
    if from.is_null() { dates(from) } else { get(from).map(|[seconds, part]| [seconds, i64::from(part as i32) * 1000]) }
}
pub extern "C" fn utimes(path: *const u8, times: *const [[i64; 2]; 2]) -> i32 {
    let times = small_dates(times);
    told(sys!(280, -100i64, path, times.as_ptr(), 0)) as i32
}
pub extern "C" fn futimes(file: i32, times: *const [[i64; 2]; 2]) -> i32 {
    let times = small_dates(times);
    told(sys!(280, file, 0, times.as_ptr(), 0)) as i32
}

pub extern "C" fn mmap(at: *mut u8, size: usize, how: i32, flags: u32, file: i32, from: i64) -> *mut u8 {
    // A program that makes code as it runs asks for no more than others here.
    let answer = match abi::map_to_linux(flags) {
        Some(linux) => sys!(9, at, size, how & 7, linux, if flags & 0x1000 != 0 { -1 } else { i64::from(file) }, from),
        None => Err(errno::EINVAL),
    };
    told(answer) as *mut u8
}
/// What is only advice is taken; what Linux knows by the same number it is told.
pub extern "C" fn madvise(at: *mut u8, size: usize, how: i32) -> i32 {
    match how {
        0..=4 => told(sys!(28, at, size, how)) as i32,
        5..=10 => 0,
        _ => fail(errno::EINVAL) as i32,
    }
}
pub extern "C" fn posix_madvise(at: *mut u8, size: usize, how: i32) -> i32 {
    sys!(28, at, size, how).err().unwrap_or(0)
}

pub fn here() -> Result<Vec<u8>, i32> {
    let mut place = alloc::vec![0u8; 4096];
    let count = sys!(79, place.as_mut_ptr(), place.len())? as usize;
    place.truncate(count.saturating_sub(1));
    Ok(place)
}
pub extern "C" fn getcwd(to: *mut u8, size: usize) -> *mut u8 {
    let place = match here() {
        Ok(place) => place,
        Err(errno) => {
            fail(errno);
            return null_mut();
        }
    };
    if to.is_null() {
        return new_text(&place);
    }
    if place.len() >= size {
        fail(errno::ERANGE);
        return null_mut();
    }
    raw::give(to, size, &place);
    to
}
/// The whole path of what is there. WolfOS has no links, so what is before
/// `..` need not be looked at.
pub extern "C" fn realpath(path: *const u8, to: *mut u8) -> *mut u8 {
    let given = text(path);
    let whole = (|| {
        if given.is_empty() {
            return Err(errno::ENOENT);
        }
        let from = if given[0] == b'/' { Vec::new() } else { here()? };
        let mut parts: Vec<&[u8]> = Vec::new();
        for part in from.split(|&b| b == b'/').chain(given.split(|&b| b == b'/')) {
            match part {
                b"" | b"." => {}
                b".." => {
                    parts.pop();
                }
                part => parts.push(part),
            }
        }
        let whole = [b"/", &parts.join(&b'/')[..]].concat();
        let mut linux = [0u8; STAT];
        // As it was given: `file/` is no file.
        sys!(4, path, linux.as_mut_ptr())?;
        Ok(whole)
    })();
    match whole {
        Ok(whole) if whole.len() < 1024 => {
            if to.is_null() {
                return new_text(&whole);
            }
            raw::give(to, 1024, &whole);
            to
        }
        Ok(_) => {
            fail(errno::ENAMETOOLONG);
            null_mut()
        }
        Err(errno) => {
            fail(errno);
            null_mut()
        }
    }
}

/// `dirname` and `basename` have one place each for what they say.
static NAMES: [Shared<[u8; 1024]>; 2] = [const { Shared::new([0; 1024]) }; 2];
fn keep(place: usize, text: &[u8]) -> *mut u8 {
    let mut place = NAMES[place].take();
    if !raw::give(place.as_mut_ptr(), 1024, text) {
        fail(errno::ENAMETOOLONG);
        return null_mut();
    }
    place.as_mut_ptr()
}
fn cut(text: &[u8]) -> &[u8] {
    let end = text.iter().rposition(|&b| b != b'/').map_or(0, |n| n + 1);
    &text[..end]
}
pub extern "C" fn dirname(path: *const u8) -> *mut u8 {
    let given = if path.is_null() { b"" } else { text(path) };
    let name = cut(given);
    let folder = name.iter().rposition(|&b| b == b'/').map(|at| cut(&name[..at]));
    keep(0, match folder {
        Some(b"") => b"/",
        Some(folder) => folder,
        None if name.is_empty() && !given.is_empty() => b"/",
        None => b".",
    })
}
pub extern "C" fn basename(path: *const u8) -> *mut u8 {
    let given = if path.is_null() { b"" } else { text(path) };
    let name = cut(given);
    let last = name.rsplit(|&b| b == b'/').next().unwrap_or(b"");
    keep(1, if !last.is_empty() { last } else if given.is_empty() { b"." } else { b"/" })
}

/// Put letters in the place of a name's `XXXXXX`, until nobody has it.
fn made(name: *mut u8, make: impl Fn() -> Answer) -> Result<u64, i32> {
    let count = text(name).iter().rev().take_while(|&&b| b == b'X').count();
    let from = text(name).len() - count;
    if count < 3 {
        return Err(errno::EINVAL);
    }
    for _ in 0..100 {
        let mut random = [0u8; 32];
        string::fill(random.as_mut_ptr(), 32)?;
        for n in 0..count {
            put(name.wrapping_add(from + n), b"abcdefghijklmnopqrstuvwxyz012345"[usize::from(random[n % 32] % 32)]);
        }
        match make() {
            Err(17) => {}
            other => return other,
        }
    }
    Err(17)
}
pub extern "C" fn mkstemp(name: *mut u8) -> i32 {
    told(made(name, || sys!(2, name, 0xc2, 0o600))) as i32
}
pub extern "C" fn mkdtemp(name: *mut u8) -> *mut u8 {
    match made(name, || sys!(83, name, 0o700)) {
        Ok(_) => name,
        Err(errno) => {
            fail(errno);
            null_mut()
        }
    }
}
pub extern "C" fn pathconf(_: *const u8, what: i32) -> i64 {
    fpathconf(0, what)
}
pub extern "C" fn fpathconf(_: i32, what: i32) -> i64 {
    match what {
        1 => 1,
        2 | 3 => 255,
        4 => 255,
        5 => 1024,
        6 => 512,
        7 | 8 => 1,
        9 => 0,
        _ => fail(errno::EINVAL),
    }
}

/// `fd_set`s have 1024 files; a time's microseconds four bytes.
pub extern "C" fn select(count: i32, reads: *mut u8, writes: *mut u8, others: *mut u8, most: *const [i64; 2]) -> i32 {
    let time = (!most.is_null()).then(|| get(most)).map(|[seconds, part]| [seconds, i64::from(part as i32) * 1000]);
    told(sys!(270, count, reads, writes, others, time.as_ref().map_or(core::ptr::null(), |t| t.as_ptr()), 0)) as i32
}
/// As `select`, but with a time in nanoseconds and signals that wait meanwhile.
pub extern "C" fn pselect(count: i32, reads: *mut u8, writes: *mut u8, others: *mut u8, most: *const [i64; 2], block: *const u32) -> i32 {
    let set = (!block.is_null()).then(|| abi::set_to_linux(get(block)));
    let at = [set.as_ref().map_or(0, |s| &raw const *s as u64), 8];
    // Linux writes there how much is left.
    let mut time = (!most.is_null()).then(|| get(most));
    told(sys!(270, count, reads, writes, others, time.as_mut().map_or(null_mut(), |t| t.as_mut_ptr()), if set.is_some() { at.as_ptr() } else { core::ptr::null() })) as i32
}
/// Whether a file's number has a place in a set, or else whether that is allowed.
pub extern "C" fn set_overflow(file: i32, _: *const u8, more: i32) -> i32 {
    i32::from(more != 0 || (0..1024).contains(&file))
}
pub extern "C" fn confstr(what: i32, to: *mut u8, size: usize) -> usize {
    // Where the programs are
    if what != 1 {
        fail(errno::EINVAL);
        return 0;
    }
    raw::give(to, size, b"/usr/bin:/bin");
    14
}

/// `clonefile` and those like it: a file that shares what another has. No disk
/// here can, and programs copy then.
pub extern "C" fn no_clone() -> i32 {
    fail(errno::ENOTSUP) as i32
}
/// `copyfile_state_t`: how many bytes were copied.
pub extern "C" fn copyfile_state_alloc() -> *mut i64 {
    crate::memory::calloc(1, 8).cast()
}
pub extern "C" fn copyfile_state_free(at: *mut i64) -> i32 {
    crate::memory::free(at.cast());
    0
}
pub extern "C" fn copyfile_state_get(at: *const i64, what: u32, to: *mut i64) -> i32 {
    const COPIED: u32 = 8;
    if what != COPIED || at.is_null() {
        return fail(errno::EINVAL) as i32;
    }
    put(to, get(at));
    0
}
/// All of one file into another, both open; of what is known about it, who may
/// do what.
pub extern "C" fn fcopyfile(from: i32, to: i32, state: *mut i64, what: u32) -> i32 {
    const STAT: u32 = 2;
    const DATA: u32 = 8;
    let copied = || {
        let mut all = 0;
        if what & DATA != 0 {
            let mut room = alloc::vec![0u8; 16 << 10];
            loop {
                let count = sys!(0, from, room.as_mut_ptr(), room.len())?;
                if count == 0 {
                    break;
                }
                crate::sys::write_all(to, &room[..count as usize])?;
                all += count as i64;
            }
        }
        if what & STAT != 0 {
            let mut about = [0u64; 18];
            sys!(5, from, about.as_mut_ptr())?;
            sys!(91, to, about[3] & 0o7777)?;
        }
        Ok(all)
    };
    match copied() {
        Ok(all) => {
            raw::maybe(state, all);
            0
        }
        Err(errno) => fail(errno) as i32,
    }
}
