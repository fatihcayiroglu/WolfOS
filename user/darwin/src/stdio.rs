//! `<stdio.h>`: files with a buffer in front of them, and text made and read as
//! a format says.

use alloc::{boxed::Box, vec::Vec};
use core::{
    arch::naked_asm,
    cell::UnsafeCell,
    ptr::null_mut,
    sync::atomic::{AtomicPtr, Ordering::Relaxed},
};

use crate::{
    file,
    lock::{Again, Shared},
    raw::{self, get, put, room, text},
    string,
    sys::{self, fail, sys, told},
    thread,
};
use wolfos_macho::abi::errno;
use wolfos_winpe::{
    format::{self, Arguments, Style},
    scan::{Found, Input, scan},
};

const BUFFER: usize = 16384;
const END: i32 = -1;

/// `FILE`: nothing in it is for the program.
pub struct Stream {
    lock: Again,
    inside: UnsafeCell<Inside>,
}
// SAFETY: only who has shut its lock comes inside.
unsafe impl Sync for Stream {}

struct Inside {
    file: i32,
    /// Read and not yet given.
    ahead: Vec<u8>,
    at: usize,
    /// Written and not yet passed on.
    out: Vec<u8>,
    /// 0 when it is full, 1 with each line, 2 at once.
    passes: u8,
    /// It is not yet known if it is a terminal.
    new: bool,
    ended: bool,
    wrong: bool,
    reads: bool,
    writes: bool,
}

impl Stream {
    const fn new(file: i32, reads: bool, writes: bool) -> Self {
        let passes = if file == 2 { 2 } else { 0 };
        let inside = Inside { file, ahead: Vec::new(), at: 0, out: Vec::new(), passes, new: true, ended: false, wrong: false, reads, writes };
        Self { lock: Again::new(), inside: UnsafeCell::new(inside) }
    }
}

static STANDARD: [Stream; 3] = [Stream::new(0, true, false), Stream::new(1, false, true), Stream::new(2, false, true)];
/// Those the program opened.
static OPENED: Shared<Vec<usize>> = Shared::new(Vec::new());

/// `stdin` and so on: the program looks here for each.
pub static NAMED: [AtomicPtr<Stream>; 3] = [const { AtomicPtr::new(null_mut()) }; 3];
pub fn named(n: usize) -> *const () {
    NAMED[n].store((&raw const STANDARD[n]).cast_mut(), Relaxed);
    (&raw const NAMED[n]).cast()
}

fn with<T>(stream: *const Stream, what: impl FnOnce(&mut Inside) -> T) -> T {
    // SAFETY: the program has it from here, and has not closed it.
    let stream = unsafe { &*stream };
    stream.lock.shut();
    // SAFETY: the lock is shut; nothing here calls the program.
    let answer = what(unsafe { &mut *stream.inside.get() });
    stream.lock.open();
    answer
}

impl Inside {
    fn failed(&mut self, errno: i32) -> i32 {
        self.wrong = true;
        fail(errno);
        END
    }
    fn flush(&mut self) -> Result<(), i32> {
        let out = core::mem::take(&mut self.out);
        sys::write_all(self.file, &out)
    }
    /// What was read ahead is as if it never was.
    fn forget(&mut self) {
        let left = self.ahead.len() - self.at;
        if left != 0 {
            let _ = sys!(8, self.file, -(left as i64), 1);
        }
        self.ahead.clear();
        self.at = 0;
    }
    fn write(&mut self, from: &[u8]) -> Result<(), i32> {
        if !self.writes {
            return Err(errno::EBADF);
        }
        if self.new {
            self.new = false;
            if self.passes == 0 && file::is_terminal(self.file) {
                self.passes = 1;
            }
        }
        self.forget();
        self.out.extend(from);
        let pass = match self.passes {
            0 => self.out.len() >= BUFFER,
            1 => self.out.len() >= BUFFER || from.contains(&b'\n'),
            _ => true,
        };
        if pass { self.flush() } else { Ok(()) }
    }
    /// Whether there is something to read.
    fn more(&mut self) -> Result<bool, i32> {
        if self.at < self.ahead.len() {
            return Ok(true);
        }
        if !self.reads {
            return Err(errno::EBADF);
        }
        self.flush()?;
        if self.ended {
            return Ok(false);
        }
        self.at = 0;
        self.ahead.resize(BUFFER, 0);
        let count = loop {
            match sys!(0, self.file, self.ahead.as_mut_ptr(), BUFFER) {
                Err(errno::EINTR) => {}
                other => break other,
            }
        };
        self.ahead.truncate(count.unwrap_or(0) as usize);
        self.ended = count == Ok(0);
        Ok(count? != 0)
    }
    /// A byte, or -1.
    fn byte(&mut self) -> i32 {
        match self.more() {
            Ok(true) => {
                self.at += 1;
                self.ahead[self.at - 1].into()
            }
            Ok(false) => END,
            Err(errno) => self.failed(errno),
        }
    }
}

/// What a mode says: for `open`, to read, to write.
fn mode(text: &[u8]) -> Option<(u64, bool, bool)> {
    let both = text.contains(&b'+');
    let (flags, reads, writes) = match text.first()? {
        b'r' => (0, true, both),
        b'w' => (0x240, both, true),
        b'a' => (0x440, both, true),
        _ => return None,
    };
    let more = if text.contains(&b'e') { 0x8_0000 } else { 0 } | if text.contains(&b'x') { 0x80 } else { 0 };
    Some((flags | more | if both { 2 } else { u64::from(writes) }, reads, writes))
}
fn opened(file: i32, reads: bool, writes: bool) -> *const Stream {
    let stream: *const Stream = Box::into_raw(Box::new(Stream::new(file, reads, writes)));
    with(stream, |s| if s.passes == 2 { s.passes = 0 });
    OPENED.take().push(stream as usize);
    stream
}
pub extern "C" fn fopen(path: *const u8, how: *const u8) -> *const Stream {
    let Some((flags, reads, writes)) = mode(text(how)) else {
        fail(errno::EINVAL);
        return null_mut();
    };
    match sys!(2, path, flags, 0o666) {
        Ok(file) => opened(file as i32, reads, writes),
        Err(errno) => {
            fail(errno);
            null_mut()
        }
    }
}
pub extern "C" fn fdopen(file: i32, how: *const u8) -> *const Stream {
    let Some((_, reads, writes)) = mode(text(how)) else {
        fail(errno::EINVAL);
        return null_mut();
    };
    if let Err(errno) = sys!(72, file, 3) {
        fail(errno);
        return null_mut();
    }
    opened(file, reads, writes)
}
pub extern "C" fn freopen(path: *const u8, how: *const u8, stream: *const Stream) -> *const Stream {
    let Some((flags, reads, writes)) = mode(text(how)) else {
        fail(errno::EINVAL);
        return null_mut();
    };
    let done = with(stream, |s| {
        let _ = s.flush();
        let new = sys!(2, path, flags, 0o666)?;
        // It keeps its number, as `stdout` has to.
        sys!(33, new, s.file)?;
        let _ = sys!(3, new);
        *s = Inside { file: s.file, ahead: Vec::new(), at: 0, out: Vec::new(), passes: 0, new: true, ended: false, wrong: false, reads, writes };
        Ok(())
    });
    match done {
        Ok(()) => stream,
        Err(errno) => {
            fail(errno);
            null_mut()
        }
    }
}
pub extern "C" fn fclose(stream: *const Stream) -> i32 {
    let done = with(stream, |s| {
        let written = s.flush();
        s.forget();
        written.and(sys!(3, s.file).map(|_| ()))
    });
    let known = {
        let mut all = OPENED.take();
        let at = all.iter().position(|&s| s == stream as usize);
        at.map(|at| all.swap_remove(at)).is_some()
    };
    if known {
        // SAFETY: it was made by `opened`, and is on no list now.
        drop(unsafe { Box::from_raw(stream.cast_mut()) });
    }
    done.map_or_else(|errno| fail(errno) as i32, |()| 0)
}
pub extern "C" fn fflush(stream: *const Stream) -> i32 {
    if stream.is_null() {
        flush_all();
        return 0;
    }
    with(stream, |s| s.flush().map_or_else(|errno| s.failed(errno), |()| 0))
}
pub fn flush_all() {
    let opened: Vec<usize> = OPENED.take().clone();
    for stream in STANDARD.iter().map(|s| &raw const *s).chain(opened.into_iter().map(|at| at as *const Stream)) {
        with(stream, |s| {
            let _ = s.flush();
        });
    }
}
pub extern "C" fn fwrite(from: *const u8, size: usize, count: usize, stream: *const Stream) -> usize {
    let all = size.saturating_mul(count);
    if all == 0 {
        return 0;
    }
    with(stream, |s| match s.write(raw::bytes(from, all)) {
        Ok(()) => count,
        Err(errno) => {
            s.failed(errno);
            0
        }
    })
}
pub extern "C" fn fread(to: *mut u8, size: usize, count: usize, stream: *const Stream) -> usize {
    let all = size.saturating_mul(count);
    if all == 0 {
        return 0;
    }
    let mut done = 0;
    with(stream, |s| {
        while done < all {
            match s.more() {
                Ok(true) => {
                    let part = (s.ahead.len() - s.at).min(all - done);
                    room(to.wrapping_add(done), part).copy_from_slice(&s.ahead[s.at..s.at + part]);
                    s.at += part;
                    done += part;
                }
                Ok(false) => break,
                Err(errno) => {
                    s.failed(errno);
                    break;
                }
            }
        }
    });
    done / size
}
pub extern "C" fn fgetc(stream: *const Stream) -> i32 {
    with(stream, Inside::byte)
}
pub extern "C" fn getchar() -> i32 {
    fgetc(&STANDARD[0])
}
pub extern "C" fn ungetc(c: i32, stream: *const Stream) -> i32 {
    let Ok(byte) = u8::try_from(c) else { return END };
    with(stream, |s| {
        if s.at == 0 {
            s.ahead.insert(0, byte);
        } else {
            s.at -= 1;
            s.ahead[s.at] = byte;
        }
        s.ended = false;
    });
    c
}
/// Up to `end`, with it; empty at the end of the file.
fn until(s: &mut Inside, end: u8, most: usize) -> Vec<u8> {
    let mut line = Vec::new();
    while line.len() < most {
        match s.more() {
            Ok(true) => {}
            Ok(false) => break,
            Err(errno) => {
                s.failed(errno);
                break;
            }
        }
        let ahead = &s.ahead[s.at..];
        let part = ahead.iter().position(|&b| b == end).map_or(ahead.len(), |n| n + 1).min(most - line.len());
        line.extend(&ahead[..part]);
        s.at += part;
        if line.last() == Some(&end) {
            break;
        }
    }
    line
}
pub extern "C" fn fgets(to: *mut u8, size: i32, stream: *const Stream) -> *mut u8 {
    let Some(most) = usize::try_from(size).ok().and_then(|s| s.checked_sub(1)) else { return null_mut() };
    let line = with(stream, |s| until(s, b'\n', most));
    if line.is_empty() && most != 0 {
        return null_mut();
    }
    raw::give(to, line.len() + 1, &line);
    to
}
pub extern "C" fn getdelim(to: *mut *mut u8, size: *mut usize, end: i32, stream: *const Stream) -> i64 {
    let line = with(stream, |s| until(s, end as u8, usize::MAX));
    if line.is_empty() {
        return END.into();
    }
    if get(to).is_null() || get(size) <= line.len() {
        let new = crate::memory::realloc(get(to), line.len() + 1);
        if new.is_null() {
            return END.into();
        }
        put(to, new);
        put(size, line.len() + 1);
    }
    raw::give(get(to), line.len() + 1, &line);
    line.len() as i64
}
pub extern "C" fn getline(to: *mut *mut u8, size: *mut usize, stream: *const Stream) -> i64 {
    getdelim(to, size, b'\n'.into(), stream)
}
fn say(stream: *const Stream, bytes: &[u8]) -> i32 {
    with(stream, |s| s.write(bytes).map_or_else(|errno| s.failed(errno), |()| 0))
}
pub extern "C" fn fputc(c: i32, stream: *const Stream) -> i32 {
    if say(stream, &[c as u8]) == 0 { (c as u8).into() } else { END }
}
pub extern "C" fn putchar(c: i32) -> i32 {
    fputc(c, &STANDARD[1])
}
pub extern "C" fn fputs(from: *const u8, stream: *const Stream) -> i32 {
    say(stream, text(from))
}
pub extern "C" fn puts(from: *const u8) -> i32 {
    say(&STANDARD[1], &[text(from), b"\n"].concat())
}
pub extern "C" fn feof(stream: *const Stream) -> i32 {
    with(stream, |s| (s.ended && s.at == s.ahead.len()).into())
}
pub extern "C" fn ferror(stream: *const Stream) -> i32 {
    with(stream, |s| s.wrong.into())
}
pub extern "C" fn clearerr(stream: *const Stream) {
    with(stream, |s| (s.wrong, s.ended) = (false, false));
}
pub extern "C" fn fileno(stream: *const Stream) -> i32 {
    with(stream, |s| s.file)
}
pub extern "C" fn flockfile(stream: *const Stream) {
    // SAFETY: as in `with`.
    unsafe { &*stream }.lock.shut();
}
pub extern "C" fn funlockfile(stream: *const Stream) {
    // SAFETY: as in `with`.
    unsafe { &*stream }.lock.open();
}
/// The buffer the program gives is not needed.
pub extern "C" fn setvbuf(stream: *const Stream, _: *mut u8, how: i32, _: usize) -> i32 {
    let Some(passes) = u8::try_from(how).ok().filter(|&h| h < 3) else { return END };
    with(stream, |s| (s.passes, s.new) = (passes, false));
    0
}
pub extern "C" fn setbuf(stream: *const Stream, buffer: *mut u8) {
    setvbuf(stream, buffer, if buffer.is_null() { 2 } else { 0 }, 0);
}
pub extern "C" fn fseek(stream: *const Stream, by: i64, from: i32) -> i32 {
    with(stream, |s| {
        let moved = s.flush().and_then(|()| {
            s.forget();
            sys!(8, s.file, by, from)
        });
        s.ended = false;
        moved.map_or_else(|errno| fail(errno) as i32, |_| 0)
    })
}
pub extern "C" fn ftell(stream: *const Stream) -> i64 {
    with(stream, |s| match sys!(8, s.file, 0, 1) {
        Ok(at) => at as i64 - (s.ahead.len() - s.at) as i64 + s.out.len() as i64,
        Err(errno) => fail(errno),
    })
}
pub extern "C" fn rewind(stream: *const Stream) {
    fseek(stream, 0, 0);
    clearerr(stream);
}
pub extern "C" fn perror(what: *const u8) {
    let why = string::error_text(thread::me().errno.get());
    let what = if what.is_null() { b"" } else { text(what) };
    let line = if what.is_empty() { [&why[..], b"\n"].concat() } else { [what, b": ", &why, b"\n"].concat() };
    say(&STANDARD[2], &line);
}

/// Where the arguments of a function with a changing number of them are: how
/// many of the registers' were used, the others, and the registers' own.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Rest {
    whole: u32,
    point: u32,
    others: *const u64,
    registers: *const u8,
}
impl Rest {
    fn other(&mut self) -> u64 {
        let value = get(self.others);
        self.others = self.others.wrapping_add(1);
        value
    }
}
impl Arguments for Rest {
    fn next(&mut self) -> u64 {
        if self.whole >= 48 {
            return self.other();
        }
        self.whole += 8;
        get(self.registers.wrapping_add(self.whole as usize - 8).cast())
    }
    fn real(&mut self, long: bool) -> f64 {
        if long {
            // At the next multiple of 16, and never in a register.
            let at = (self.others as usize).next_multiple_of(16) as *const u8;
            self.others = at.wrapping_add(16).cast();
            return crate::math::from_long(at);
        }
        if self.point >= 176 {
            return f64::from_bits(self.other());
        }
        self.point += 16;
        f64::from_bits(get(self.registers.wrapping_add(self.point as usize - 16).cast()))
    }
    fn text(&mut self, at: u64, wide: bool, most: Option<usize>) -> Vec<u8> {
        if !wide {
            return raw::bytes(at as *const u8, raw::length(at as *const u8, most.unwrap_or(usize::MAX))).into();
        }
        let mut out = Vec::new();
        for n in 0.. {
            let c = get((at as *const u32).wrapping_add(n));
            let mut place = [0; 4];
            let bytes = char::from_u32(c).unwrap_or('\u{fffd}').encode_utf8(&mut place).as_bytes();
            if c == 0 || most.is_some_and(|most| out.len() + bytes.len() > most) {
                break;
            }
            out.extend(bytes);
        }
        out
    }
}

/// A function in C with a changing number of arguments: `$inside` gets the
/// `$count` that are always there, and the address of a [`Rest`] in `$next`.
macro_rules! open {
    ($name:ident $inside:ident $count:literal $next:literal) => {
        #[unsafe(naked)]
        pub extern "C" fn $name() {
            naked_asm!(
                "sub rsp, 216", "mov [rsp + 32], rdi", "mov [rsp + 40], rsi", "mov [rsp + 48], rdx", "mov [rsp + 56], rcx",
                "mov [rsp + 64], r8", "mov [rsp + 72], r9", "test al, al", "je 2f",
                "movaps [rsp + 80], xmm0", "movaps [rsp + 96], xmm1", "movaps [rsp + 112], xmm2", "movaps [rsp + 128], xmm3",
                "movaps [rsp + 144], xmm4", "movaps [rsp + 160], xmm5", "movaps [rsp + 176], xmm6", "movaps [rsp + 192], xmm7",
                "2:", "mov dword ptr [rsp], 8 * {count}", "mov dword ptr [rsp + 4], 48", "lea rax, [rsp + 224]", "mov [rsp + 8], rax",
                "lea rax, [rsp + 32]", "mov [rsp + 16], rax", concat!("mov ", $next, ", rsp"), "call {inside}", "add rsp, 216", "ret",
                count = const $count, inside = sym $inside
            )
        }
    };
}
pub(crate) use open;
open!(printf vprintf 1 "rsi");
open!(fprintf vfprintf 2 "rdx");
open!(dprintf vdprintf 2 "rdx");
open!(sprintf vsprintf 2 "rdx");
open!(snprintf vsnprintf 3 "rcx");
open!(asprintf vasprintf 2 "rdx");
open!(warn vwarn 1 "rsi");
open!(warnx vwarnx 1 "rsi");
open!(err verr 2 "rdx");
open!(errx verrx 2 "rdx");
open!(sprintf_checked vsprintf_checked 4 "r8");
open!(snprintf_checked vsnprintf_checked 5 "r9");
open!(sscanf vsscanf 2 "rdx");
open!(fscanf vfscanf 2 "rdx");
open!(scanf vscanf 1 "rsi");

const UNIX: Style = Style { wide: false, old: false, unix: true };
/// What a format makes; `with` goes on to the next argument, as in C.
fn made(form: *const u8, with: *mut Rest) -> Option<Vec<u8>> {
    let mut rest = get(with);
    let out = format::format(text(form), UNIX, &mut rest);
    put(with, rest);
    if out.is_none() {
        fail(errno::EINVAL);
    }
    out
}
pub extern "C" fn vfprintf(stream: *const Stream, form: *const u8, with: *mut Rest) -> i32 {
    match made(form, with) {
        Some(out) if say(stream, &out) == 0 => out.len() as i32,
        _ => END,
    }
}
/// What went wrong, with the program's name before it and what `errno` says behind it.
fn tell_wrong(form: *const u8, with: *mut Rest, errno: Option<i32>) {
    let mut out = [text(crate::process::getprogname()), b": "].concat();
    if !form.is_null() {
        out.extend(made(form, with).unwrap_or_default());
    }
    if let Some(errno) = errno {
        if !form.is_null() {
            out.extend(b": ");
        }
        out.extend(text(crate::string::strerror(errno)));
    }
    out.push(b'\n');
    let _ = crate::sys::write_all(2, &out);
}
pub extern "C" fn vwarn(form: *const u8, with: *mut Rest) {
    tell_wrong(form, with, Some(crate::thread::me().errno.get()));
}
pub extern "C" fn vwarnx(form: *const u8, with: *mut Rest) {
    tell_wrong(form, with, None);
}
pub extern "C" fn verr(status: i32, form: *const u8, with: *mut Rest) -> ! {
    vwarn(form, with);
    crate::process::exit(status)
}
pub extern "C" fn verrx(status: i32, form: *const u8, with: *mut Rest) -> ! {
    vwarnx(form, with);
    crate::process::exit(status)
}
pub extern "C" fn vprintf(form: *const u8, with: *mut Rest) -> i32 {
    vfprintf(&STANDARD[1], form, with)
}
pub extern "C" fn vdprintf(file: i32, form: *const u8, with: *mut Rest) -> i32 {
    let Some(out) = made(form, with) else { return END };
    sys::write_all(file, &out).map_or_else(|errno| fail(errno) as i32, |()| out.len() as i32)
}
pub extern "C" fn vsnprintf(to: *mut u8, size: usize, form: *const u8, with: *mut Rest) -> i32 {
    let Some(out) = made(form, with) else { return END };
    raw::give(to, size, &out);
    out.len() as i32
}
pub extern "C" fn vsprintf(to: *mut u8, form: *const u8, with: *mut Rest) -> i32 {
    vsnprintf(to, usize::MAX, form, with)
}
pub extern "C" fn vsprintf_checked(to: *mut u8, _: i32, room: usize, form: *const u8, with: *mut Rest) -> i32 {
    let Some(out) = made(form, with) else { return END };
    string::memcpy_checked(to, [&out[..], b"\0"].concat().as_ptr(), out.len() + 1, room);
    out.len() as i32
}
pub extern "C" fn vsnprintf_checked(to: *mut u8, size: usize, _: i32, room: usize, form: *const u8, with: *mut Rest) -> i32 {
    if size > room {
        crate::say("the program has less room for a text than it says");
        crate::process::abort();
    }
    vsnprintf(to, size, form, with)
}
pub extern "C" fn vasprintf(to: *mut *mut u8, form: *const u8, with: *mut Rest) -> i32 {
    let new = made(form, with).map(|out| (string::new_text(&out), out.len()));
    match new {
        Some((at, length)) if !at.is_null() => {
            put(to, at);
            length as i32
        }
        _ => {
            put(to, null_mut());
            END
        }
    }
}

fn store(with: &mut Rest, found: &Found) -> bool {
    let to = with.next() as *mut u8;
    match found {
        Found::Whole(value, bytes) => room(to, *bytes).copy_from_slice(&value.to_le_bytes()[..*bytes]),
        Found::Point(value) => put(to.cast(), *value),
        Found::Short(value) => put(to.cast(), *value),
        Found::Text { bytes, wide: false, ended } => {
            room(to, bytes.len()).copy_from_slice(bytes);
            if *ended {
                put(to.wrapping_add(bytes.len()), 0);
            }
        }
        Found::Text { bytes, wide: true, ended } => {
            let characters = alloc::string::String::from_utf8_lossy(bytes);
            for (n, c) in characters.chars().map(u32::from).chain(ended.then_some(0)).enumerate() {
                put(to.cast::<u32>().wrapping_add(n), c);
            }
        }
    }
    true
}
impl Input for Inside {
    fn peek(&mut self) -> Option<u8> {
        self.more().ok()?.then(|| self.ahead[self.at])
    }
    fn skip(&mut self) {
        self.at += 1;
    }
}
pub extern "C" fn vsscanf(from: *const u8, form: *const u8, with: *mut Rest) -> i32 {
    let mut rest = get(with);
    let count = scan(&mut text(from), text(form), false, 8, &mut |found| store(&mut rest, &found));
    put(with, rest);
    count
}
pub extern "C" fn vfscanf(stream: *const Stream, form: *const u8, rest: *mut Rest) -> i32 {
    let mut own = get(rest);
    let count = with(stream, |s| scan(s, text(form), false, 8, &mut |found| store(&mut own, &found)));
    put(rest, own);
    count
}
pub extern "C" fn vscanf(form: *const u8, with: *mut Rest) -> i32 {
    vfscanf(&STANDARD[0], form, with)
}

pub extern "C" fn remove(path: *const u8) -> i32 {
    match sys!(87, path) {
        // A folder
        Err(errno::EPERM | 21) => told(sys!(84, path)) as i32,
        answer => told(answer) as i32,
    }
}
pub extern "C" fn rename(from: *const u8, to: *const u8) -> i32 {
    told(sys!(82, from, to)) as i32
}
/// A file without a name.
pub extern "C" fn tmpfile() -> *const Stream {
    let mut name = *b"/tmp/tmp.XXXXXXXXXX\0";
    let file = file::mkstemp(name.as_mut_ptr());
    if file < 0 {
        return null_mut();
    }
    let _ = sys!(87, name.as_ptr());
    opened(file, true, true)
}
