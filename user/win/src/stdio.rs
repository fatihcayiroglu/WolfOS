//! C's files: numbers for them (`_open`), streams (`fopen`), and `printf`.

use alloc::{format, string::String, vec, vec::Vec};

use crate::{WORD, Word, either};
use crate::crt::{self, EBADF, EINVAL, answer, fail, failed};
use crate::files::{self, error::*};
use crate::global::Global;
use crate::object;
use crate::raw::{self, get, maybe, put};
use crate::{io, process, text, thread, time};
use wolfos_winpe::format::{Arguments, Style, format as formatted};
use wolfos_winpe::scan::{Found, Input, scan};

/// What C calls a file: a handle, whether lines end with two bytes in it, and
/// whether all is written at its end.
#[derive(Clone, Copy)]
struct Number {
    handle: Word,
    text: bool,
    append: bool,
}

/// `FILE` has so many bytes; programs only know where the first three are, and read
/// from two fields: how much is left to read (0, always) and the number.
const FILE: usize = either(48, 32);
const STREAMS: usize = 64;
const COUNT_AT: usize = either(8, 4);
const NUMBER_AT: usize = either(28, 16);
#[repr(C, align(16))]
pub struct Places(pub core::cell::UnsafeCell<[[u8; FILE]; STREAMS]>);
// SAFETY: only one thread runs at a time.
unsafe impl Sync for Places {}
/// Also what programs know as `_iob`.
pub static PLACES: Places = Places(core::cell::UnsafeCell::new([[0; FILE]; STREAMS]));

#[derive(Default)]
struct Stream {
    number: i32,
    /// Read from the file, from `at` on not yet by the program.
    read: Vec<u8>,
    at: usize,
    /// Given back by `ungetc`; the last is the next.
    back: Vec<u8>,
    /// Not yet written to the file.
    write: Vec<u8>,
    /// Every call writes what it has.
    eager: bool,
    ended: bool,
    wrong: bool,
    /// `tmpfile`: the file goes with the stream.
    goes: Option<String>,
}

struct State {
    numbers: Vec<Option<Number>>,
    streams: Vec<Option<Stream>>,
}
static STATE: Global<State> = Global::new(State { numbers: Vec::new(), streams: Vec::new() });

/// The first three: input, output, errors.
pub fn ready() {
    {
        let mut state = STATE.get();
        if !state.numbers.is_empty() {
            return;
        }
        for n in 0..3 {
            let handle = process::standard(n);
            state.numbers.push(Some(Number { handle, text: true, append: false }));
        }
    }
    for n in 0..3 {
        // Whoever reads a terminal sees it at once, and errors always.
        let eager = n == 2 || is_terminal(n);
        STATE.get().streams.push(Some(Stream { number: n, eager, ..Stream::default() }));
        mark(n as usize, n);
    }
}

fn place(n: usize) -> *mut u8 {
    PLACES.0.get().cast::<u8>().wrapping_add(n * FILE)
}
fn mark(n: usize, number: i32) {
    put(place(n).wrapping_add(COUNT_AT).cast::<i32>(), 0);
    put(place(n).wrapping_add(NUMBER_AT).cast::<i32>(), number);
}
pub extern "efiapi" fn standard_streams() -> *mut u8 {
    place(0)
}
pub extern "efiapi" fn standard_stream(n: u32) -> *mut u8 {
    place(n.min(2) as usize)
}

/// Do something with a stream, by the address the program has.
fn with<R>(file: *const u8, none: R, does: impl FnOnce(&mut Stream) -> R) -> R {
    let n = (file as usize).wrapping_sub(place(0) as usize) / FILE;
    let stream = STATE.get().streams.get_mut(n).and_then(Option::take);
    let Some(mut stream) = stream else {
        fail(EINVAL);
        return none;
    };
    // Macros of old programs count this down before they ask for more.
    put(file.cast_mut().wrapping_add(COUNT_AT).cast::<i32>(), 0);
    let done = does(&mut stream);
    STATE.get().streams[n] = Some(stream);
    done
}

fn number(n: i32) -> Result<Number, u32> {
    usize::try_from(n).ok().and_then(|n| STATE.get().numbers.get(n).copied().flatten()).ok_or(INVALID_HANDLE)
}
fn new_number(new: Number) -> i32 {
    let mut state = STATE.get();
    match state.numbers.iter().position(Option::is_none) {
        Some(n) => {
            state.numbers[n] = Some(new);
            n as i32
        }
        None => {
            state.numbers.push(Some(new));
            state.numbers.len() as i32 - 1
        }
    }
}

// Files by number.

const O_WRONLY: u32 = 1;
const O_RDWR: u32 = 2;
const O_APPEND: u32 = 8;
const O_TEMPORARY: u32 = 0x40;
const O_CREAT: u32 = 0x100;
const O_TRUNC: u32 = 0x200;
const O_EXCL: u32 = 0x400;
const O_TEXT: u32 = 0x4000;
const O_BINARY: u32 = 0x8000;

fn open_as(path: &str, flags: u32) -> Result<i32, u32> {
    let access = match flags & 3 {
        O_WRONLY => 0x4000_0000,
        O_RDWR => 0xc000_0000,
        _ => 0x8000_0000,
    };
    let how = match (flags & O_CREAT != 0, flags & O_EXCL != 0, flags & O_TRUNC != 0) {
        (true, true, _) => 1,
        (true, _, true) => 2,
        (true, ..) => 4,
        (_, _, true) => 5,
        _ => 3,
    };
    let goes = if flags & O_TEMPORARY != 0 { 0x0400_0000 } else { 0 };
    let (handle, _) = io::create(path, access, core::ptr::null(), how, goes)?;
    let text = if flags & (O_TEXT | O_BINARY) == 0 { crt::FMODE.get() as u32 & O_BINARY == 0 } else { flags & O_TEXT != 0 };
    Ok(new_number(Number { handle, text, append: flags & O_APPEND != 0 }))
}
fn or_minus(done: Result<i32, u32>) -> i32 {
    done.unwrap_or_else(|code| {
        failed(code);
        -1
    })
}
pub extern "efiapi" fn open(path: *const u8, flags: u32, _mode: u32) -> i32 {
    or_minus(open_as(&text::narrow(path), flags))
}
pub extern "efiapi" fn wopen(path: *const u16, flags: u32, _mode: u32) -> i32 {
    or_minus(open_as(&text::wide(path), flags))
}
pub extern "efiapi" fn sopen_s(to: *mut i32, path: *const u8, flags: u32, _share: u32, mode: u32) -> i32 {
    let n = open(path, flags, mode);
    put(to, n);
    if n < 0 { get(crt::errno_at()) } else { 0 }
}
pub extern "efiapi" fn wsopen_s(to: *mut i32, path: *const u16, flags: u32, _share: u32, mode: u32) -> i32 {
    let n = wopen(path, flags, mode);
    put(to, n);
    if n < 0 { get(crt::errno_at()) } else { 0 }
}
pub extern "efiapi" fn close(n: i32) -> i32 {
    answer(number(n).and_then(|number| {
        STATE.get().numbers[n as usize] = None;
        if io::close(number.handle) != 0 { Ok(()) } else { Err(thread::error()) }
    }))
}

/// Read once, and wait for the first byte: 0 at the end.
fn read_bytes(n: i32, to: &mut [u8]) -> Result<usize, u32> {
    let object = object::get(number(n)?.handle).ok_or(INVALID_HANDLE)?;
    if matches!(object.kind, object::Kind::Keys) {
        return Ok(crate::console::read(to));
    }
    match thread::wait(thread::FOREVER, || io::read_now(&object, to)) {
        Some(Err(BROKEN_PIPE)) | None => Ok(0),
        Some(done) => done,
    }
}
fn write_bytes(n: i32, from: &[u8]) -> Result<(), u32> {
    let number = number(n)?;
    if number.append {
        // A pipe or a terminal has no end to go to.
        let _ = io::seek(number.handle, 0, 2);
    }
    let object = object::get(number.handle).ok_or(INVALID_HANDLE)?;
    io::write_all(&object, from)
}
/// With two bytes at the end of a line, if the file has them.
fn lines(n: i32, from: &[u8]) -> Vec<u8> {
    if !number(n).is_ok_and(|number| number.text) {
        return from.to_vec();
    }
    let mut lines = Vec::with_capacity(from.len() + 16);
    for &byte in from {
        if byte == b'\n' {
            lines.push(b'\r');
        }
        lines.push(byte);
    }
    lines
}
pub extern "efiapi" fn read(n: i32, to: *mut u8, count: u32) -> i32 {
    let text = number(n).is_ok_and(|number| number.text);
    let to = raw::room(to, count as usize);
    loop {
        let got = match read_bytes(n, to) {
            Ok(got) => got,
            Err(code) => {
                failed(code);
                return -1;
            }
        };
        if !text || got == 0 {
            return got as i32;
        }
        let mut kept = 0;
        for at in 0..got {
            if to[at] != b'\r' {
                to[kept] = to[at];
                kept += 1;
            }
        }
        if kept != 0 {
            return kept as i32;
        }
    }
}
pub extern "efiapi" fn write(n: i32, from: *const u8, count: u32) -> i32 {
    match write_bytes(n, &lines(n, raw::bytes(from, count as usize))) {
        Ok(()) => count as i32,
        Err(code) => {
            failed(code);
            -1
        }
    }
}
pub extern "efiapi" fn lseek64(n: i32, by: i64, from: u32) -> i64 {
    match number(n).and_then(|number| io::seek(number.handle, by, from)) {
        Ok(at) => at as i64,
        Err(code) => {
            failed(code);
            -1
        }
    }
}
pub extern "efiapi" fn lseek(n: i32, by: i32, from: u32) -> i32 {
    lseek64(n, by.into(), from) as i32
}
fn is_terminal(n: i32) -> bool {
    number(n).is_ok_and(|number| io::kind(number.handle) == 2)
}
pub extern "efiapi" fn isatty(n: i32) -> i32 {
    if is_terminal(n) { 0x40 } else { 0 }
}
pub extern "efiapi" fn setmode(n: i32, mode: u32) -> i32 {
    let mut state = STATE.get();
    let Some(number) = usize::try_from(n).ok().and_then(|n| state.numbers.get_mut(n)).and_then(Option::as_mut) else {
        drop(state);
        fail(EBADF);
        return -1;
    };
    let before = if number.text { O_TEXT } else { O_BINARY };
    number.text = mode & O_BINARY == 0;
    before as i32
}
pub extern "efiapi" fn handle_of(n: i32) -> Word {
    number(n).map(|number| number.handle).unwrap_or_else(|code| {
        failed(code);
        Word::MAX
    })
}
pub extern "efiapi" fn number_of(handle: Word, flags: u32) -> i32 {
    new_number(Number { handle, text: flags & O_TEXT != 0, append: flags & O_APPEND != 0 })
}
fn another(n: i32) -> Result<Number, u32> {
    let number = number(n)?;
    let object = object::get(number.handle).ok_or(INVALID_HANDLE)?;
    Ok(Number { handle: object::add(object, true), ..number })
}
pub extern "efiapi" fn dup(n: i32) -> i32 {
    or_minus(another(n).map(new_number))
}
pub extern "efiapi" fn dup2(n: i32, to: i32) -> i32 {
    if n == to {
        return 0;
    }
    let done = another(n).and_then(|new| {
        let at = usize::try_from(to).ok().filter(|&at| at < 2048).ok_or(INVALID_HANDLE)?;
        if number(to).is_ok() {
            close(to);
        }
        let mut state = STATE.get();
        if state.numbers.len() <= at {
            state.numbers.resize(at + 1, None);
        }
        state.numbers[at] = Some(new);
        // A program it starts writes there too.
        if at < 3 {
            process::set_standard(at, new.handle);
        }
        Ok(())
    });
    answer(done)
}
pub extern "efiapi" fn pipe(to: *mut [i32; 2], _bytes: u32, flags: u32) -> i32 {
    let (mut read, mut write) = (0, 0);
    // SECURITY_ATTRIBUTES that pass the handles on.
    let attributes = [24u32, 0, 0, 0, 1, 0];
    io::create_pipe(&mut read, &mut write, if flags & 0x80 != 0 { core::ptr::null() } else { attributes.as_ptr() }, 0);
    put(to, [number_of(read, flags), number_of(write, flags)]);
    0
}
pub extern "efiapi" fn change_size(n: i32, size: i64) -> i32 {
    answer(number(n).and_then(|number| {
        let was = io::seek(number.handle, 0, 1)?;
        io::seek(number.handle, size, 0)?;
        let done = if io::set_end(number.handle) != 0 { Ok(()) } else { Err(thread::error()) };
        io::seek(number.handle, was as i64, 0)?;
        done
    }))
}
pub extern "efiapi" fn file_length(n: i32) -> i64 {
    match number(n).and_then(|number| io::about(number.handle)) {
        Ok(info) => info.size as i64,
        Err(code) => {
            failed(code);
            -1
        }
    }
}

/// `struct _stat`: with a size of 4 or 8 bytes, and times of 4 or 8.
fn stat_into(to: *mut u8, info: &files::Info, kind: u16, long_size: bool, long_time: bool) {
    let mode = kind | if info.folder { 0o777 } else if info.own { 0o666 } else { 0o444 };
    let whole = if long_time { if long_size { 56 } else { 48 } } else if long_size { 48 } else { 36 };
    raw::room(to, whole).fill(0);
    put(to.wrapping_add(6).cast::<u16>(), mode);
    put(to.wrapping_add(8).cast::<u16>(), 1);
    let mut at = if long_size {
        put(to.wrapping_add(24).cast::<u64>(), info.size);
        32
    } else {
        put(to.wrapping_add(20).cast::<u32>(), info.size as u32);
        24
    };
    for _ in 0..3 {
        if long_time {
            put(to.wrapping_add(at).cast::<u64>(), info.date);
            at += 8;
        } else {
            put(to.wrapping_add(at).cast::<u32>(), info.date as u32);
            at += 4;
        }
    }
}
fn stat_path(path: &str, to: *mut u8, long_size: bool, long_time: bool) -> i32 {
    answer(files::info(&files::full(path)).map(|info| {
        let run = path.to_ascii_lowercase().ends_with(".exe");
        let kind = if info.folder { 0o040_000 } else if run { 0o100_111 } else { 0o100_000 };
        stat_into(to, &info, kind, long_size, long_time);
    }))
}
fn stat_number(n: i32, to: *mut u8, long_size: bool, long_time: bool) -> i32 {
    let done = number(n).and_then(|number| match io::kind(number.handle) {
        1 => io::about(number.handle).map(|info| (info, 0o100_000)),
        kind => Ok((files::Info { size: 0, folder: false, own: true, date: 0 }, if kind == 3 { 0o010_000 } else { 0o020_000 })),
    });
    answer(done.map(|(info, kind)| stat_into(to, &info, kind, long_size, long_time)))
}
macro_rules! stats {
    ($($narrow:ident $wide:ident $open:ident $size:literal $time:literal;)*) => {$(
        pub extern "efiapi" fn $narrow(path: *const u8, to: *mut u8) -> i32 {
            stat_path(&text::narrow(path), to, $size, $time)
        }
        pub extern "efiapi" fn $wide(path: *const u16, to: *mut u8) -> i32 {
            stat_path(&text::wide(path), to, $size, $time)
        }
        pub extern "efiapi" fn $open(n: i32, to: *mut u8) -> i32 {
            stat_number(n, to, $size, $time)
        }
    )*};
}
stats! {
    stat64 wstat64 fstat64 true true;
    stat64i32 wstat64i32 fstat64i32 false true;
    stat32 wstat32 fstat32 false false;
    stat32i64 wstat32i64 fstat32i64 true false;
}

fn may(path: &str, mode: u32) -> i32 {
    answer(files::info(&files::full(path)).and_then(|info| if mode & 2 != 0 && !info.own && !info.folder { Err(ACCESS_DENIED) } else { Ok(()) }))
}
pub extern "efiapi" fn access(path: *const u8, mode: u32) -> i32 {
    may(&text::narrow(path), mode)
}
pub extern "efiapi" fn waccess(path: *const u16, mode: u32) -> i32 {
    may(&text::wide(path), mode)
}
pub extern "efiapi" fn remove(path: *const u8) -> i32 {
    answer(files::remove(&files::full(&text::narrow(path))))
}
pub extern "efiapi" fn wremove(path: *const u16) -> i32 {
    answer(files::remove(&files::full(&text::wide(path))))
}
pub extern "efiapi" fn rename(from: *const u8, to: *const u8) -> i32 {
    answer(files::rename(&files::full(&text::narrow(from)), &files::full(&text::narrow(to)), false))
}
pub extern "efiapi" fn wrename(from: *const u16, to: *const u16) -> i32 {
    answer(files::rename(&files::full(&text::wide(from)), &files::full(&text::wide(to)), false))
}
pub extern "efiapi" fn mkdir(path: *const u8) -> i32 {
    answer(files::make_folder(&files::full(&text::narrow(path))))
}
pub extern "efiapi" fn wmkdir(path: *const u16) -> i32 {
    answer(files::make_folder(&files::full(&text::wide(path))))
}
pub extern "efiapi" fn rmdir(path: *const u8) -> i32 {
    answer(files::remove_folder(&files::full(&text::narrow(path))))
}
pub extern "efiapi" fn chdir(path: *const u8) -> i32 {
    answer(files::set_current(&files::full(&text::narrow(path))))
}
fn into<T: Copy + Default>(from: &[T], to: *mut T, room: i32) -> Word {
    let room = room.max(0) as usize;
    if to.is_null() {
        let at = crt::malloc(room.max(from.len() + 1) * size_of::<T>());
        if at != 0 {
            raw::give(at as *mut T, from);
        }
        return at;
    }
    if from.len() >= room {
        fail(34);
        return 0;
    }
    raw::give(to, from);
    to as Word
}
pub extern "efiapi" fn getcwd(to: *mut u8, room: i32) -> Word {
    into(files::current().as_bytes(), to, room)
}
pub extern "efiapi" fn wgetcwd(to: *mut u16, room: i32) -> Word {
    into(&files::current().encode_utf16().collect::<Vec<u16>>(), to, room)
}
pub extern "efiapi" fn fullpath(to: *mut u8, path: *const u8, room: usize) -> Word {
    into(files::full(&text::narrow(path)).as_bytes(), to, room as i32)
}
pub extern "efiapi" fn wfullpath(to: *mut u16, path: *const u16, room: usize) -> Word {
    into(&files::full(&text::wide(path)).encode_utf16().collect::<Vec<u16>>(), to, room as i32)
}
pub extern "efiapi" fn unmask(_mask: u32) -> u32 {
    0
}

// Streams.

impl Stream {
    /// Have the file hold what was written, and be where the program thinks.
    fn flush(&mut self) -> bool {
        let write = core::mem::take(&mut self.write);
        if write.is_empty() {
            return true;
        }
        let done = write_bytes(self.number, &write);
        self.wrong |= done.is_err();
        answer(done) == 0
    }
    fn put(&mut self, from: &[u8]) -> bool {
        if self.at < self.read.len() || !self.back.is_empty() {
            self.forget();
        }
        self.write.extend(lines(self.number, from));
        self.write.len() < 4096 && !self.eager || self.flush()
    }
    /// Give up what was read ahead: the file goes back to where it was.
    fn forget(&mut self) {
        let ahead = self.read.len() - self.at + self.back.len();
        if ahead != 0 {
            lseek64(self.number, -(ahead as i64), 1);
        }
        (self.at, self.ended) = (0, false);
        self.read.clear();
        self.back.clear();
    }
    /// Have at least one byte ahead, if there is one.
    fn fill(&mut self) -> bool {
        if self.at < self.read.len() {
            return true;
        }
        self.flush();
        self.read.resize(4096, 0);
        self.at = 0;
        let mut read = core::mem::take(&mut self.read);
        let got = read_bytes(self.number, &mut read);
        read.truncate(*got.as_ref().unwrap_or(&0));
        self.read = read;
        if let Err(code) = got {
            failed(code);
            self.wrong = true;
        } else if self.read.is_empty() {
            self.ended = true;
        }
        !self.read.is_empty()
    }
    fn is_text(&self) -> bool {
        number(self.number).is_ok_and(|number| number.text)
    }
    fn next(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.skip();
        Some(byte)
    }
    fn place(&mut self) -> i64 {
        self.flush();
        let ahead = self.read.len() - self.at + self.back.len();
        let at = lseek64(self.number, 0, 1);
        if at < 0 { at } else { at - ahead as i64 }
    }
}
impl Input for Stream {
    fn peek(&mut self) -> Option<u8> {
        if let Some(&byte) = self.back.last() {
            return Some(byte);
        }
        if !self.fill() {
            return None;
        }
        let byte = self.read[self.at];
        if byte == b'\r' && self.is_text() {
            if self.at + 1 == self.read.len() {
                // The other half may be in the next part.
                self.at += 1;
                if !self.fill() {
                    return Some(b'\r');
                }
                if self.read[self.at] != b'\n' {
                    self.back.push(b'\r');
                    return Some(b'\r');
                }
            } else if self.read[self.at + 1] == b'\n' {
                self.at += 1;
            }
            return Some(self.read[self.at]);
        }
        Some(byte)
    }
    fn skip(&mut self) {
        if self.back.pop().is_none() && self.at < self.read.len() {
            self.at += 1;
        }
    }
}

fn new_stream(number: i32) -> *mut u8 {
    let mut state = STATE.get();
    let n = match state.streams.iter().position(Option::is_none) {
        Some(n) => n,
        None if state.streams.len() < STREAMS => {
            state.streams.push(None);
            state.streams.len() - 1
        }
        None => {
            drop(state);
            failed(TOO_MANY_OPEN);
            return core::ptr::null_mut();
        }
    };
    state.streams[n] = Some(Stream { number, ..Stream::default() });
    drop(state);
    mark(n, number);
    place(n)
}
fn mode_flags(mode: &str) -> Option<u32> {
    let both = mode.contains('+');
    let access = |one: u32| if both { O_RDWR } else { one };
    let mut flags = match mode.trim_start().chars().next()? {
        'r' => access(0),
        'w' => access(O_WRONLY) | O_CREAT | O_TRUNC,
        'a' => access(O_WRONLY) | O_CREAT | O_APPEND,
        _ => return None,
    };
    if mode.contains('b') {
        flags |= O_BINARY;
    } else if mode.contains('t') {
        flags |= O_TEXT;
    }
    if mode.contains('x') {
        flags |= O_EXCL;
    }
    Some(flags)
}
fn open_stream(path: &str, mode: &str) -> *mut u8 {
    let Some(flags) = mode_flags(mode) else {
        fail(EINVAL);
        return core::ptr::null_mut();
    };
    match open_as(path, flags) {
        Ok(number) => new_stream(number),
        Err(code) => {
            failed(code);
            core::ptr::null_mut()
        }
    }
}
pub extern "efiapi" fn fopen(path: *const u8, mode: *const u8) -> *mut u8 {
    open_stream(&text::narrow(path), &text::narrow(mode))
}
pub extern "efiapi" fn wfopen(path: *const u16, mode: *const u16) -> *mut u8 {
    open_stream(&text::wide(path), &text::wide(mode))
}
pub extern "efiapi" fn fsopen(path: *const u8, mode: *const u8, _share: u32) -> *mut u8 {
    fopen(path, mode)
}
fn told(to: *mut *mut u8, file: *mut u8) -> i32 {
    put(to, file);
    if file.is_null() { get(crt::errno_at()) } else { 0 }
}
pub extern "efiapi" fn fopen_s(to: *mut *mut u8, path: *const u8, mode: *const u8) -> i32 {
    told(to, fopen(path, mode))
}
pub extern "efiapi" fn wfopen_s(to: *mut *mut u8, path: *const u16, mode: *const u16) -> i32 {
    told(to, wfopen(path, mode))
}
pub extern "efiapi" fn fdopen(n: i32, _mode: *const u8) -> *mut u8 {
    if number(n).is_err() {
        fail(EBADF);
        return core::ptr::null_mut();
    }
    new_stream(n)
}
pub extern "efiapi" fn freopen(path: *const u8, mode: *const u8, file: *mut u8) -> *mut u8 {
    let opened = mode_flags(&text::narrow(mode)).ok_or(INVALID_PARAMETER).and_then(|flags| open_as(&text::narrow(path), flags));
    let new = match opened {
        Ok(new) => new,
        Err(code) => {
            fclose(file);
            failed(code);
            return core::ptr::null_mut();
        }
    };
    // The stream keeps its number, which others may know.
    with(file, core::ptr::null_mut(), |stream| {
        stream.flush();
        dup2(new, stream.number);
        close(new);
        *stream = Stream { number: stream.number, eager: is_terminal(stream.number), ..Stream::default() };
        file
    })
}
pub extern "efiapi" fn fclose(file: *mut u8) -> i32 {
    let n = (file as usize).wrapping_sub(place(0) as usize) / FILE;
    let done = with(file, None, |stream| {
        let fine = stream.flush();
        let closed = close(stream.number) == 0;
        Some((fine && closed, stream.goes.take()))
    });
    let Some((fine, goes)) = done else { return -1 };
    STATE.get().streams[n] = None;
    if let Some(path) = goes {
        let _ = files::remove(&path);
    }
    if fine { 0 } else { -1 }
}
pub extern "efiapi" fn tmpfile() -> *mut u8 {
    let done = io::temporary("C:\\", "t", 0).and_then(|(_, path)| {
        let number = open_as(&path, O_RDWR | O_BINARY)?;
        let file = new_stream(number);
        with(file, (), |stream| stream.goes = Some(path));
        Ok(file)
    });
    done.unwrap_or_else(|code| {
        failed(code);
        core::ptr::null_mut()
    })
}
fn all_files() -> Vec<*mut u8> {
    STATE.get().streams.iter().enumerate().filter(|(_, stream)| stream.is_some()).map(|(n, _)| place(n)).collect()
}
pub fn flush_all() {
    all_files().into_iter().for_each(|file| {
        with(file, true, Stream::flush);
    });
}
pub extern "efiapi" fn fflush(file: *mut u8) -> i32 {
    if file.is_null() {
        flush_all();
        return 0;
    }
    if with(file, false, Stream::flush) { 0 } else { -1 }
}
/// Write to one of the first three streams, for ourselves.
pub fn say(n: usize, words: &[u8]) {
    with(place(n), false, |stream| stream.put(words));
}

pub extern "efiapi" fn fread(to: *mut u8, bytes: usize, count: usize, file: *mut u8) -> usize {
    let Some(all) = bytes.checked_mul(count).filter(|&all| all != 0) else { return 0 };
    let to = raw::room(to, all);
    let done = with(file, 0, |stream| {
        let mut done = 0;
        while done < all {
            if stream.back.is_empty() && !stream.is_text() {
                // Many at once.
                if !stream.fill() {
                    break;
                }
                let ahead = &stream.read[stream.at..];
                let part = ahead.len().min(all - done);
                to[done..done + part].copy_from_slice(&ahead[..part]);
                stream.at += part;
                done += part;
            } else {
                let Some(byte) = stream.next() else { break };
                to[done] = byte;
                done += 1;
            }
        }
        done
    });
    done / bytes
}
pub extern "efiapi" fn fwrite(from: *const u8, bytes: usize, count: usize, file: *mut u8) -> usize {
    let Some(all) = bytes.checked_mul(count).filter(|&all| all != 0) else { return 0 };
    if with(file, false, |stream| stream.put(raw::bytes(from, all))) { count } else { 0 }
}
pub extern "efiapi" fn fgetc(file: *mut u8) -> i32 {
    with(file, None, Stream::next).map_or(-1, i32::from)
}
pub extern "efiapi" fn getchar() -> i32 {
    fgetc(place(0))
}
pub extern "efiapi" fn ungetc(byte: i32, file: *mut u8) -> i32 {
    if byte == -1 {
        return -1;
    }
    with(file, -1, |stream| {
        stream.back.push(byte as u8);
        stream.ended = false;
        i32::from(byte as u8)
    })
}
pub extern "efiapi" fn fputc(byte: i32, file: *mut u8) -> i32 {
    if with(file, false, |stream| stream.put(&[byte as u8])) { i32::from(byte as u8) } else { -1 }
}
/// What old macros call when their count is used up.
pub extern "efiapi" fn flush_and_put(byte: i32, file: *mut u8) -> i32 {
    fputc(byte, file)
}
pub extern "efiapi" fn putchar(byte: i32) -> i32 {
    fputc(byte, place(1))
}
pub extern "efiapi" fn fgets(to: *mut u8, room: i32, file: *mut u8) -> *mut u8 {
    if room <= 0 {
        return core::ptr::null_mut();
    }
    let line = with(file, Vec::new(), |stream| {
        let mut line = Vec::new();
        while line.len() + 1 < room as usize {
            let Some(byte) = stream.next() else { break };
            line.push(byte);
            if byte == b'\n' {
                break;
            }
        }
        line
    });
    if line.is_empty() && room > 1 {
        return core::ptr::null_mut();
    }
    raw::give(to, &line);
    to
}
pub extern "efiapi" fn fputs(from: *const u8, file: *mut u8) -> i32 {
    if with(file, false, |stream| stream.put(&text::bytes(from))) { 0 } else { -1 }
}
pub extern "efiapi" fn puts(from: *const u8) -> i32 {
    let mut line = text::bytes(from);
    line.push(b'\n');
    if with(place(1), false, |stream| stream.put(&line)) { 0 } else { -1 }
}
pub extern "efiapi" fn fputws(from: *const u16, file: *mut u8) -> i32 {
    if with(file, false, |stream| stream.put(text::wide(from).as_bytes())) { 0 } else { -1 }
}
pub extern "efiapi" fn fputwc(unit: u16, file: *mut u8) -> u16 {
    let c = char::from_u32(unit.into()).unwrap_or('\u{fffd}');
    if with(file, false, |stream| stream.put(String::from(c).as_bytes())) { unit } else { 0xffff }
}
pub extern "efiapi" fn fseek64(file: *mut u8, by: i64, from: u32) -> i32 {
    with(file, -1, |stream| {
        if !stream.flush() {
            return -1;
        }
        stream.forget();
        if lseek64(stream.number, by, from) < 0 { -1 } else { 0 }
    })
}
pub extern "efiapi" fn fseek(file: *mut u8, by: i32, from: u32) -> i32 {
    fseek64(file, by.into(), from)
}
pub extern "efiapi" fn ftell64(file: *mut u8) -> i64 {
    with(file, -1, Stream::place)
}
pub extern "efiapi" fn ftell(file: *mut u8) -> i32 {
    ftell64(file) as i32
}
pub extern "efiapi" fn fgetpos(file: *mut u8, to: *mut i64) -> i32 {
    let at = ftell64(file);
    put(to, at);
    if at < 0 { -1 } else { 0 }
}
pub extern "efiapi" fn fsetpos(file: *mut u8, at: *const i64) -> i32 {
    fseek64(file, get(at), 0)
}
pub extern "efiapi" fn rewind(file: *mut u8) {
    fseek64(file, 0, 0);
    clearerr(file);
}
pub extern "efiapi" fn feof(file: *mut u8) -> i32 {
    with(file, 0, |stream| stream.ended.into())
}
pub extern "efiapi" fn ferror(file: *mut u8) -> i32 {
    with(file, 0, |stream| stream.wrong.into())
}
pub extern "efiapi" fn clearerr(file: *mut u8) {
    with(file, (), |stream| (stream.ended, stream.wrong) = (false, false));
}
pub extern "efiapi" fn fileno(file: *mut u8) -> i32 {
    with(file, -1, |stream| stream.number)
}
/// `setvbuf`: 4 none, 0x40 by lines, which Windows takes for all, 0 all.
pub extern "efiapi" fn setvbuf(file: *mut u8, _buffer: Word, mode: u32, _size: usize) -> i32 {
    with(file, -1, |stream| {
        stream.flush();
        stream.eager = mode & 4 != 0;
        0
    })
}
pub extern "efiapi" fn setbuf(file: *mut u8, buffer: Word) {
    setvbuf(file, buffer, if buffer == 0 { 4 } else { 0 }, 512);
}

// `printf` and `scanf`. A list of arguments is words in a row.

struct Words(*const Word);
impl Arguments for Words {
    fn next(&mut self) -> u64 {
        let word = get(self.0);
        self.0 = self.0.wrapping_add(1);
        word.into()
    }
    fn long(&mut self) -> u64 {
        let word = get(self.0.cast());
        self.0 = self.0.wrapping_add(8 / WORD);
        word
    }
    fn text(&mut self, at: u64, wide: bool, most: Option<usize>) -> Vec<u8> {
        let most = most.unwrap_or(usize::MAX);
        if wide { String::from_utf16_lossy(&raw::list(at as *const u16, most)).into_bytes() } else { raw::list(at as *const u8, most) }
    }
}

const OLD: Style = Style { wide: false, old: true, unix: false };
const OLD_WIDE: Style = Style { wide: true, old: true, unix: false };

fn said(format: *const u8, style: Style, arguments: *const Word) -> Vec<u8> {
    let format = if style.wide { text::wide(format.cast()).into_bytes() } else { text::bytes(format) };
    match formatted(&format, style, &mut Words(arguments)) {
        Some(said) => said,
        None => {
            println!("win: the program ended: printf can not do {:?}", String::from_utf8_lossy(&format));
            process::end(0xc000_0417)
        }
    }
}
fn print(file: *mut u8, format: *const u8, style: Style, arguments: *const Word) -> i32 {
    let said = said(format, style, arguments);
    if with(file, false, |stream| stream.put(&said)) { said.len() as i32 } else { -1 }
}

/// What happens when there is no room for all of it.
#[derive(Clone, Copy, PartialEq)]
enum Full {
    /// As `_snprintf`: as much as there is room for, no zero, and -1.
    Cut,
    /// As C's `snprintf`: a zero always, and how long it would be.
    Counted,
    /// As `sprintf_s`: it is a mistake.
    Wrong,
    /// As `_snprintf_s` with a count of -1: a zero always, and -1.
    Ended,
}
fn into_room<T: Copy + Default>(to: *mut T, room: usize, said: &[T], full: Full) -> i32 {
    if said.len() < room {
        raw::give(to, said);
        return said.len() as i32;
    }
    let cut = |count: usize| said.iter().take(count).enumerate().for_each(|(n, one)| put(to.wrapping_add(n), *one));
    match full {
        Full::Cut => {
            cut(room);
            if said.len() == room { room as i32 } else { -1 }
        }
        Full::Counted | Full::Ended => {
            if room != 0 {
                cut(room - 1);
                put(to.wrapping_add(room - 1), T::default());
            }
            if full == Full::Counted { said.len() as i32 } else { -1 }
        }
        Full::Wrong => {
            if room != 0 {
                put(to, T::default());
            }
            crt::invalid_parameter();
            -1
        }
    }
}
fn print_to(to: *mut u8, room: usize, format: *const u8, style: Style, arguments: *const Word, full: Full) -> i32 {
    let said = said(format, style, arguments);
    if style.wide {
        let units: Vec<u16> = String::from_utf8_lossy(&said).encode_utf16().collect();
        into_room(to.cast(), room, &units, full)
    } else {
        into_room(to, room, &said, full)
    }
}

/// Room in a program's buffer whose size nobody says.
const ANY: usize = usize::MAX;

macro_rules! prints {
    // The function with a list, the one with the arguments themselves, what
    // comes before the format, and how the list is used.
    ($($list:ident $direct:ident ($($arg:ident: $kind:ty),*) |$format:ident, $words:ident| $does:expr;)*) => {$(
        pub extern "efiapi" fn $list($($arg: $kind,)* $format: *const u8, $words: *const Word) -> i32 {
            $does
        }
        /// The arguments, from the first on, in a row.
        extern "efiapi" fn $direct(at: *const Word) -> i32 {
            #[allow(unused_mut, reason = "without arguments before the format")]
            let mut at = at;
            $(
                let $arg = get(at) as $kind;
                at = at.wrapping_add(1);
            )*
            $list($($arg,)* get(at) as *const u8, at.wrapping_add(1))
        }
    )*};
}
prints! {
    vprintf printf_in () |format, words| print(place(1), format, OLD, words);
    vfprintf fprintf_in (file: *mut u8) |format, words| print(file, format, OLD, words);
    vsprintf sprintf_in (to: *mut u8) |format, words| print_to(to, ANY, format, OLD, words, Full::Cut);
    vsnprintf_old snprintf_old_in (to: *mut u8, room: usize) |format, words| print_to(to, room, format, OLD, words, Full::Cut);
    vsnprintf snprintf_in (to: *mut u8, room: usize) |format, words| print_to(to, room, format, OLD, words, Full::Counted);
    vsprintf_s sprintf_s_in (to: *mut u8, room: usize) |format, words| print_to(to, room, format, OLD, words, Full::Wrong);
    vsnprintf_s snprintf_s_in (to: *mut u8, room: usize, count: usize) |format, words| limited(to, room, count, format, OLD, words);
    vscprintf scprintf_in () |format, words| said(format, OLD, words).len() as i32;
    vwprintf wprintf_in () |format, words| print(place(1), format, OLD_WIDE, words);
    vfwprintf fwprintf_in (file: *mut u8) |format, words| print(file, format, OLD_WIDE, words);
    vswprintf swprintf_in (to: *mut u8, room: usize) |format, words| print_to(to, room, format, OLD_WIDE, words, Full::Ended);
    vsnwprintf snwprintf_in (to: *mut u8, room: usize) |format, words| print_to(to, room, format, OLD_WIDE, words, Full::Cut);
    vswprintf_s swprintf_s_in (to: *mut u8, room: usize) |format, words| print_to(to, room, format, OLD_WIDE, words, Full::Wrong);
    vsnwprintf_s snwprintf_s_in (to: *mut u8, room: usize, count: usize) |format, words| limited(to, room, count, format, OLD_WIDE, words);
    vscwprintf scwprintf_in () |format, words| String::from_utf8_lossy(&said(format, OLD_WIDE, words)).encode_utf16().count() as i32;
    vwsprintf_a wsprintf_a_in (to: *mut u8) |format, words| print_to(to, 1024, format, OLD, words, Full::Ended);
    vwsprintf_w wsprintf_w_in (to: *mut u8) |format, words| print_to(to, 1024, format, OLD_WIDE, words, Full::Ended);
    vsscanf sscanf_in (from: *const u8) |format, words| scan_text(from, ANY, format, false, words, false);
    vsscanf_s sscanf_s_in (from: *const u8) |format, words| scan_text(from, ANY, format, false, words, true);
    vswscanf swscanf_in (from: *const u8) |format, words| scan_text(from, ANY, format, true, words, false);
    vfscanf fscanf_in (file: *mut u8) |format, words| scan_file(file, format, words, false);
    vfscanf_s fscanf_s_in (file: *mut u8) |format, words| scan_file(file, format, words, true);
    vscanf scanf_in () |format, words| scan_file(place(0), format, words, false);
}
/// `wvsprintf` of user32, which is called as all of that library is.
pub extern "win64" fn wvsprintf_a(to: *mut u8, format: *const u8, words: *const Word) -> i32 {
    vwsprintf_a(to, format, words)
}
pub extern "win64" fn wvsprintf_w(to: *mut u8, format: *const u8, words: *const Word) -> i32 {
    vwsprintf_w(to, format, words)
}
/// `_snprintf_s`: at most `count`, in so much room.
fn limited(to: *mut u8, room: usize, count: usize, format: *const u8, style: Style, words: *const Word) -> i32 {
    if count == usize::MAX || count.saturating_add(1) > room {
        return print_to(to, room, format, style, words, if count == usize::MAX { Full::Ended } else { Full::Wrong });
    }
    print_to(to, count + 1, format, style, words, Full::Ended)
}

// The caller has room for its first four arguments below the others: with them
// there, all are words in a row.
#[cfg(target_pointer_width = "64")]
macro_rules! in_a_row {
    ($to:ident) => {
        concat!(
            "    mov [rsp + 8], rcx\n    mov [rsp + 16], rdx\n    mov [rsp + 24], r8\n    mov [rsp + 32], r9\n",
            "    lea rcx, [rsp + 8]\n    sub rsp, 40\n    call {", stringify!($to), "}\n    add rsp, 40\n    ret",
        )
    };
}
// All are there.
#[cfg(target_pointer_width = "32")]
macro_rules! in_a_row {
    ($to:ident) => {
        concat!("    lea eax, [esp + 4]\n    push eax\n    call {", stringify!($to), "}\n    add esp, 4\n    ret")
    };
}
macro_rules! direct {
    ($($name:ident $to:ident;)*) => {
        core::arch::global_asm!($(
            concat!(".global win_c_", stringify!($name)),
            concat!("win_c_", stringify!($name), ":"),
            in_a_row!($to),
        )* $($to = sym $to,)*);
        unsafe extern "C" {$(
            #[link_name = concat!("win_c_", stringify!($name))]
            pub fn $name();
        )*}
    };
}
direct! {
    printf printf_in;
    fprintf fprintf_in;
    sprintf sprintf_in;
    snprintf_old snprintf_old_in;
    snprintf snprintf_in;
    sprintf_s sprintf_s_in;
    snprintf_s snprintf_s_in;
    scprintf scprintf_in;
    wprintf wprintf_in;
    fwprintf fwprintf_in;
    swprintf swprintf_in;
    snwprintf snwprintf_in;
    swprintf_s swprintf_s_in;
    snwprintf_s snwprintf_s_in;
    scwprintf scwprintf_in;
    wsprintf_a wsprintf_a_in;
    wsprintf_w wsprintf_w_in;
    sscanf sscanf_in;
    sscanf_s sscanf_s_in;
    swscanf swscanf_in;
    fscanf fscanf_in;
    fscanf_s fscanf_s_in;
    scanf scanf_in;
}

/// Store what was found at the next address in the list.
fn store(words: &mut Words, found: &Found, with_room: bool) -> bool {
    let to = words.next();
    match found {
        Found::Whole(value, bytes) => raw::room(to as *mut u8, *bytes).copy_from_slice(&value.to_le_bytes()[..*bytes]),
        Found::Point(value) => put(to as *mut f64, *value),
        Found::Short(value) => put(to as *mut f32, *value),
        Found::Text { bytes, wide, ended } => {
            let units: Vec<u16> = if *wide { String::from_utf8_lossy(bytes).encode_utf16().collect() } else { Vec::new() };
            let count = if *wide { units.len() } else { bytes.len() } + usize::from(*ended);
            if with_room && count > words.next() as u32 as usize {
                return false;
            }
            match (*wide, *ended) {
                (true, true) => raw::give(to as *mut u16, &units),
                (false, true) => raw::give(to as *mut u8, bytes),
                (true, false) => units.iter().enumerate().for_each(|(n, u)| put((to as *mut u16).wrapping_add(n), *u)),
                (false, false) => raw::room(to as *mut u8, count).copy_from_slice(bytes),
            }
        }
    }
    true
}
fn scan_text(from: *const u8, most: usize, format: *const u8, wide: bool, words: *const Word, with_room: bool) -> i32 {
    let (from, format) = if wide {
        (String::from_utf16_lossy(&raw::list(from.cast::<u16>(), most)).into_bytes(), text::wide(format.cast()).into_bytes())
    } else {
        (raw::list(from, most), text::bytes(format))
    };
    let mut words = Words(words);
    scan(&mut from.as_slice(), &format, wide, 4, &mut |found| store(&mut words, &found, with_room))
}
fn scan_file(file: *mut u8, format: *const u8, words: *const Word, with_room: bool) -> i32 {
    let (format, mut words) = (text::bytes(format), Words(words));
    with(file, -1, |stream| scan(stream, &format, false, 4, &mut |found| store(&mut words, &found, with_room)))
}

// The new library's: options first, of which a few matter.

/// Exponents of three digits; `%s` in wide formats as before.
fn style(options: Word, wide: bool) -> Style {
    Style { wide, old: options & 0x10 != 0, unix: false }
}
/// Bit 0 cuts as `_snprintf`; bit 1 counts as C's `snprintf`.
fn fullness(options: Word) -> Full {
    if options & 2 != 0 { Full::Counted } else if options & 1 != 0 { Full::Cut } else { Full::Ended }
}
pub extern "efiapi" fn common_vfprintf(options: Word, file: *mut u8, format: *const u8, _locale: Word, words: *const Word) -> i32 {
    print(file, format, style(options, false), words)
}
pub extern "efiapi" fn common_vfwprintf(options: Word, file: *mut u8, format: *const u8, _locale: Word, words: *const Word) -> i32 {
    print(file, format, style(options, true), words)
}
fn common(options: Word, to: *mut u8, room: usize, format: *const u8, words: *const Word, wide: bool) -> i32 {
    if to.is_null() {
        let said = said(format, style(options, wide), words);
        return if wide { String::from_utf8_lossy(&said).encode_utf16().count() as i32 } else { said.len() as i32 };
    }
    print_to(to, room, format, style(options, wide), words, fullness(options))
}
pub extern "efiapi" fn common_vsprintf(options: Word, to: *mut u8, room: usize, format: *const u8, _locale: Word, words: *const Word) -> i32 {
    common(options, to, room, format, words, false)
}
pub extern "efiapi" fn common_vswprintf(options: Word, to: *mut u8, room: usize, format: *const u8, _locale: Word, words: *const Word) -> i32 {
    common(options, to, room, format, words, true)
}
pub extern "efiapi" fn common_vsprintf_s(options: Word, to: *mut u8, room: usize, format: *const u8, _locale: Word, words: *const Word) -> i32 {
    print_to(to, room, format, style(options, false), words, Full::Wrong)
}
pub extern "efiapi" fn common_vswprintf_s(options: Word, to: *mut u8, room: usize, format: *const u8, _locale: Word, words: *const Word) -> i32 {
    print_to(to, room, format, style(options, true), words, Full::Wrong)
}
#[allow(clippy::too_many_arguments)]
pub extern "efiapi" fn common_vsnprintf_s(options: Word, to: *mut u8, room: usize, count: usize, format: *const u8, _locale: Word, words: *const Word) -> i32 {
    limited(to, room, count, format, style(options, false), words)
}
#[allow(clippy::too_many_arguments)]
pub extern "efiapi" fn common_vsnwprintf_s(options: Word, to: *mut u8, room: usize, count: usize, format: *const u8, _locale: Word, words: *const Word) -> i32 {
    limited(to, room, count, format, style(options, true), words)
}
pub extern "efiapi" fn common_vsscanf(options: Word, from: *const u8, most: usize, format: *const u8, _locale: Word, words: *const Word) -> i32 {
    scan_text(from, most, format, false, words, options & 1 != 0)
}
pub extern "efiapi" fn common_vfscanf(options: Word, file: *mut u8, format: *const u8, _locale: Word, words: *const Word) -> i32 {
    scan_file(file, format, words, options & 1 != 0)
}

// Other programs.

/// `_spawnvp`: 0 waits for its end and says how, 1 says its handle.
pub fn spawn(mode: u32, program: &str, words: &[String], environment: Option<Vec<(String, String)>>) -> Result<i64, u32> {
    let mut command = String::new();
    for word in words {
        if !command.is_empty() {
            command.push(' ');
        }
        crate::quote(word, &mut command);
    }
    flush_all();
    let standard = core::array::from_fn(|n| object::get(process::standard(n)));
    let program = process::find(&format!("\"{program}\"")).ok_or(FILE_NOT_FOUND)?;
    let start = process::Start { deaf: false, program: Some(&program), command: &command, folder: None, environment, standard };
    let child = process::start(start)?;
    match mode {
        0 | 2 => {
            let code = thread::wait(thread::FOREVER, || child.exit.get()).unwrap_or(1);
            if mode == 2 {
                process::exit(code);
            }
            Ok(i64::from(code as i32))
        }
        1 => Ok(object::add(object::Object::new(object::Kind::Process(child)), false) as i64),
        _ => Err(INVALID_PARAMETER),
    }
}
pub fn spawned(done: Result<i64, u32>) -> i64 {
    done.unwrap_or_else(|code| {
        failed(code);
        -1
    })
}
pub extern "efiapi" fn spawnvp(mode: u32, program: *const u8, words: *const *const u8) -> i64 {
    let words: Vec<String> = raw::list(words.cast::<Word>(), 1024).into_iter().map(|at| text::narrow(at as *const u8)).collect();
    spawned(spawn(mode, &text::narrow(program), &words, None))
}
pub extern "efiapi" fn wspawnvp(mode: u32, program: *const u16, words: *const *const u16) -> i64 {
    let words: Vec<String> = raw::list(words.cast::<Word>(), 1024).into_iter().map(|at| text::wide(at as *const u16)).collect();
    spawned(spawn(mode, &text::wide(program), &words, None))
}
pub extern "efiapi" fn execvp(program: *const u8, words: *const *const u8) -> i64 {
    spawnvp(2, program, words)
}
/// `_cwait`: the end of a program by its handle.
pub extern "efiapi" fn cwait(status: *mut i32, handle: Word, _action: i32) -> i64 {
    if crate::sync::wait_one(handle, u32::MAX) != 0 {
        failed(thread::error());
        return -1;
    }
    let mut code = 0;
    crate::kernel::exit_code(handle, &mut code);
    maybe(status, code as i32);
    io::close(handle);
    handle as i64
}

/// `_ftime64`: seconds, milliseconds, minutes from UTC, summer time.
pub extern "efiapi" fn ftime64(to: *mut u8) {
    let now = time::file_time();
    put(to.cast::<u64>(), time::to_unix(now));
    put(to.wrapping_add(8).cast::<u16>(), (now / 10_000 % 1000) as u16);
    put(to.wrapping_add(10).cast::<i16>(), (-time::zone() / 60) as i16);
    put(to.wrapping_add(12).cast::<u32>(), 0);
}

/// `_mktemp`: the six `X` at the end become a name nobody has.
pub extern "efiapi" fn mktemp(name: *mut u8) -> *mut u8 {
    let mut text = text::bytes(name);
    let Some(from) = text.len().checked_sub(6).filter(|&n| text[n..] == *b"XXXXXX") else {
        fail(EINVAL);
        return core::ptr::null_mut();
    };
    for letter in b'a'..=b'z' {
        let number = format!("{letter}{:05}", wolfos::pid() % 100_000, letter = char::from(letter));
        text[from..].copy_from_slice(number.as_bytes());
        if !files::exists(&files::full(&String::from_utf8_lossy(&text))) {
            raw::give(name, &text);
            return name;
        }
    }
    fail(17);
    core::ptr::null_mut()
}

/// Room for `getdelim`-like reading of a whole line, however long.
pub extern "efiapi" fn gets_s(to: *mut u8, room: usize) -> *mut u8 {
    let mut line = vec![0; room.min(1 << 20)];
    if fgets(line.as_mut_ptr(), line.len() as i32, place(0)).is_null() {
        return core::ptr::null_mut();
    }
    let end = raw::length(line.as_ptr(), line.len());
    raw::give(to, line[..end].strip_suffix(b"\n").unwrap_or(&line[..end]));
    to
}
