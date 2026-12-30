//! Sockets, over Linux': what is said of addresses and choices is put in the
//! other's words on the way.

use alloc::vec::Vec;
use core::{
    ptr::null_mut,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

use crate::{
    raw::{self, get, put},
    sys::{Answer, fail, sys, told},
};
use wolfos_macho::{
    abi::{self, errno},
    net::{self, ADDRESS, Value},
};

const NOT_THERE: i32 = 42;
const FAMILY: i32 = 47;

/// Which of the first 1024 files are not to raise a signal when nobody reads
/// any more: that is a choice for a socket on Darwin, and Linux is told each time.
static QUIET: [AtomicU64; 16] = [const { AtomicU64::new(0) }; 16];
fn quiet(file: i32) -> Option<(&'static AtomicU64, u64)> {
    let file = usize::try_from(file).ok()?;
    Some((QUIET.get(file / 64)?, 1 << (file % 64)))
}
pub fn is_quiet(file: i32) -> bool {
    quiet(file).is_some_and(|(word, bit)| word.load(Relaxed) & bit != 0)
}
pub fn closed(file: i32) {
    if is_quiet(file)
        && let Some((word, bit)) = quiet(file)
    {
        word.fetch_and(!bit, Relaxed);
    }
}
const NO_SIGNAL: u32 = 0x4000;

/// An address of the program's for Linux.
fn to_linux(at: *const u8, length: u32) -> Result<Vec<u8>, i32> {
    if at.is_null() {
        return Ok(Vec::new());
    }
    net::address_to_linux(raw::bytes(at, (length as usize).min(ADDRESS + 1))).ok_or(if length as usize > ADDRESS { errno::EINVAL } else { FAMILY })
}
/// Room for one from Linux, and what to do when it is there.
struct Room {
    bytes: [u8; ADDRESS + 4],
    length: u32,
}
impl Room {
    fn new() -> Self {
        Self { bytes: [0; ADDRESS + 4], length: ADDRESS as u32 + 4 }
    }
    /// As much as the program has room for, and how much there is.
    fn give(&self, to: *mut u8, length: *mut u32) {
        if to.is_null() || length.is_null() {
            return;
        }
        let own = net::address_from_linux(&self.bytes[..(self.length as usize).min(ADDRESS)]);
        let count = own.len().min(get(length) as usize);
        raw::room(to, count).copy_from_slice(&own[..count]);
        put(length, own.len() as u32);
    }
}

pub extern "C" fn socket(family: i32, kind: i32, protocol: i32) -> i32 {
    match net::family_to_linux(family) {
        Some(family) => told(sys!(41, family, kind, protocol)) as i32,
        None => fail(FAMILY) as i32,
    }
}
pub extern "C" fn socketpair(family: i32, kind: i32, protocol: i32, to: *mut i32) -> i32 {
    match net::family_to_linux(family) {
        Some(family) => told(sys!(53, family, kind, protocol, to)) as i32,
        None => fail(FAMILY) as i32,
    }
}
fn with_address(at: *const u8, length: u32, what: impl FnOnce(&[u8]) -> Answer) -> i32 {
    told(to_linux(at, length).and_then(|own| what(&own))) as i32
}
pub extern "C" fn bind(file: i32, at: *const u8, length: u32) -> i32 {
    with_address(at, length, |own| sys!(49, file, own.as_ptr(), own.len()))
}
pub extern "C" fn connect(file: i32, at: *const u8, length: u32) -> i32 {
    with_address(at, length, |own| sys!(42, file, own.as_ptr(), own.len()))
}
pub extern "C" fn listen(file: i32, most: i32) -> i32 {
    told(sys!(50, file, most)) as i32
}
pub extern "C" fn accept(file: i32, to: *mut u8, length: *mut u32) -> i32 {
    let mut room = Room::new();
    let answer = sys!(43, file, room.bytes.as_mut_ptr(), &raw mut room.length);
    if answer.is_ok() {
        room.give(to, length);
    }
    let new = told(answer) as i32;
    // One that comes is as the one it came to.
    if new >= 0
        && is_quiet(file)
        && let Some((word, bit)) = quiet(new)
    {
        word.fetch_or(bit, Relaxed);
    }
    new
}
pub extern "C" fn getsockname(file: i32, to: *mut u8, length: *mut u32) -> i32 {
    name(51, file, to, length)
}
pub extern "C" fn getpeername(file: i32, to: *mut u8, length: *mut u32) -> i32 {
    name(52, file, to, length)
}
fn name(call: u64, file: i32, to: *mut u8, length: *mut u32) -> i32 {
    let mut room = Room::new();
    let answer = sys!(call, file, room.bytes.as_mut_ptr(), &raw mut room.length);
    if answer.is_ok() {
        room.give(to, length);
    }
    told(answer) as i32
}
pub extern "C" fn shutdown(file: i32, how: i32) -> i32 {
    told(sys!(48, file, how)) as i32
}

fn flags(file: i32, darwin: i32) -> Result<u32, i32> {
    let linux = net::flags_to_linux(darwin as u32).ok_or(errno::ENOTSUP)?;
    Ok(if is_quiet(file) { linux | NO_SIGNAL } else { linux })
}
pub extern "C" fn send(file: i32, from: *const u8, count: usize, how: i32) -> isize {
    sendto(file, from, count, how, core::ptr::null(), 0)
}
pub extern "C" fn sendto(file: i32, from: *const u8, count: usize, how: i32, at: *const u8, length: u32) -> isize {
    let sent = || {
        let (flags, to) = (flags(file, how)?, to_linux(at, length)?);
        sys!(44, file, from, count, flags, if to.is_empty() { core::ptr::null() } else { to.as_ptr() }, to.len())
    };
    told(sent()) as isize
}
pub extern "C" fn recv(file: i32, to: *mut u8, count: usize, how: i32) -> isize {
    recvfrom(file, to, count, how, null_mut(), null_mut())
}
pub extern "C" fn recvfrom(file: i32, to: *mut u8, count: usize, how: i32, whose: *mut u8, length: *mut u32) -> isize {
    let mut room = Room::new();
    let wanted = !whose.is_null() && !length.is_null();
    let got = flags(file, how).and_then(|flags| {
        let (at, size) = if wanted { (room.bytes.as_mut_ptr(), &raw mut room.length) } else { (null_mut(), null_mut()) };
        sys!(45, file, to, count, flags & !NO_SIGNAL, at, size)
    });
    if got.is_ok() && wanted {
        // A stream does not say whose it is.
        if room.length as usize > ADDRESS { put(length, 0) } else { room.give(whose, length) }
    }
    told(got) as isize
}

/// `struct msghdr`, and Linux' with longer lengths.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Message {
    name: *mut u8,
    name_length: u32,
    pieces: *const [usize; 2],
    count: i32,
    more: *mut u8,
    more_length: u32,
    flags: i32,
}
#[repr(C)]
struct LinuxMessage {
    name: *const u8,
    name_length: u32,
    pieces: *const [usize; 2],
    count: usize,
    more: *const u8,
    more_length: usize,
    flags: u32,
}
pub extern "C" fn sendmsg(file: i32, at: *const Message, how: i32) -> isize {
    let message = get(at);
    let sent = || {
        let (flags, name) = (flags(file, how)?, to_linux(message.name, message.name_length)?);
        // Open files for another process: `mac` can not give them on.
        if message.more_length != 0 {
            return Err(errno::ENOTSUP);
        }
        let own = LinuxMessage {
            name: if name.is_empty() { core::ptr::null() } else { name.as_ptr() },
            name_length: name.len() as u32,
            pieces: message.pieces,
            count: message.count.max(0) as usize,
            more: core::ptr::null(),
            more_length: 0,
            flags: 0,
        };
        sys!(46, file, &raw const own, flags)
    };
    told(sent()) as isize
}
pub extern "C" fn recvmsg(file: i32, at: *mut Message, how: i32) -> isize {
    let mut message = get(at);
    let mut room = Room::new();
    let got = flags(file, how).and_then(|flags| {
        let mut own = LinuxMessage {
            name: if message.name.is_null() { core::ptr::null() } else { room.bytes.as_mut_ptr() },
            name_length: room.length,
            pieces: message.pieces,
            count: message.count.max(0) as usize,
            more: core::ptr::null(),
            more_length: 0,
            flags: 0,
        };
        let count = sys!(47, file, &raw mut own, flags & !NO_SIGNAL)?;
        room.length = own.name_length;
        (message.more_length, message.flags) = (0, net::flags_from_linux(own.flags) as i32);
        Ok(count)
    });
    if got.is_ok() {
        if !message.name.is_null() {
            room.give(message.name, &raw mut message.name_length);
        }
        put(at, message);
    }
    told(got) as isize
}

/// `SO_NOSIGPIPE`
const NOT_LOUD: (i32, i32) = (0xffff, 0x1022);

pub extern "C" fn setsockopt(file: i32, level: i32, what: i32, from: *const u8, length: u32) -> i32 {
    if (level, what) == NOT_LOUD {
        // As every other, only a socket has it.
        let mut kind = [0u32; 2];
        kind[1] = 4;
        if let Err(errno) = sys!(55, file, 1, 3, &raw mut kind[0], &raw mut kind[1]) {
            return fail(errno) as i32;
        }
        if let Some((word, bit)) = quiet(file) {
            if get(from.cast::<i32>()) != 0 { word.fetch_or(bit, Relaxed) } else { word.fetch_and(!bit, Relaxed) };
        }
        return 0;
    }
    let Some((level, what, value)) = net::choice(level, what) else { return fail(NOT_THERE) as i32 };
    if value == Value::Time {
        if length < 16 {
            return fail(errno::EINVAL) as i32;
        }
        // The microseconds are only half as long, and what is behind is nothing.
        let [seconds, rest] = get(from.cast::<[i64; 2]>());
        let time = [seconds, i64::from(rest as i32)];
        return told(sys!(54, file, level, what, time.as_ptr(), 16)) as i32;
    }
    told(sys!(54, file, level, what, from, length)) as i32
}
pub extern "C" fn getsockopt(file: i32, level: i32, what: i32, to: *mut u8, length: *mut u32) -> i32 {
    if (level, what) == NOT_LOUD {
        put(to.cast(), i32::from(is_quiet(file)));
        put(length, 4);
        return 0;
    }
    let Some((level, what, value)) = net::choice(level, what) else { return fail(NOT_THERE) as i32 };
    let answer = sys!(55, file, level, what, to, length);
    if answer.is_ok() && value == Value::Errno {
        let at = to.cast::<i32>();
        if get(at) != 0 {
            put(at, abi::errno(get(at)));
        }
    }
    told(answer) as i32
}

pub extern "C" fn if_nametoindex(name: *const u8) -> u32 {
    // The machine's own; of others a program is not told.
    if raw::text(name) == b"lo0" {
        return 1;
    }
    fail(6);
    0
}
pub extern "C" fn if_indextoname(number: u32, to: *mut u8) -> *mut u8 {
    if number != 1 {
        fail(6);
        return null_mut();
    }
    raw::give(to, 16, b"lo0");
    to
}

/// How many bytes can be read at once.
pub fn waiting(file: i32) -> i64 {
    let mut count = 0i32;
    let _ = sys!(16, file, 0x541b, &raw mut count);
    count.into()
}
