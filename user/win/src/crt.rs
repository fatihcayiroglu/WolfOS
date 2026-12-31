//! Microsoft's C library: how a program begins and ends, memory, text and
//! numbers. Files and `printf` are in `stdio`.

use alloc::{format, string::String, vec::Vec};
use core::cmp::Ordering;

use crate::WORD;
use crate::{Word, either};
use crate::files::error::*;
use crate::global::Global;
use crate::raw::{self, get, maybe, put};
use crate::{files, kernel, memory, process, stdio, text, thread};
use wolfos_winpe::scan;

// Errors, by C's own numbers.

pub const ENOENT: i32 = 2;
pub const EBADF: i32 = 9;
const ENOMEM: i32 = 12;
const EACCES: i32 = 13;
pub const EINVAL: i32 = 22;
const ERANGE: i32 = 34;

/// In the thread's own block, after what Windows keeps there.
const TEB_ERRNO: usize = 0x1f00;

pub extern "efiapi" fn errno_at() -> *mut i32 {
    thread::teb().wrapping_add(TEB_ERRNO).cast()
}
pub extern "efiapi" fn dos_errno_at() -> *mut u32 {
    thread::teb().wrapping_add(TEB_ERRNO + 8).cast()
}
/// Where C++ keeps the exception it handles.
pub extern "efiapi" fn exception_place() -> *mut Word {
    thread::teb().wrapping_add(TEB_ERRNO + 16).cast()
}
pub fn fail(number: i32) {
    put(errno_at(), number);
}
/// Windows' error as C's.
pub fn failed(code: u32) -> i32 {
    put(dos_errno_at(), code);
    let number = match code {
        FILE_NOT_FOUND | PATH_NOT_FOUND | INVALID_NAME | MOD_NOT_FOUND | NAME_TOO_LONG => ENOENT,
        TOO_MANY_OPEN => 24,
        ACCESS_DENIED | SHARING_VIOLATION => EACCES,
        INVALID_HANDLE => EBADF,
        NOT_ENOUGH_MEMORY => ENOMEM,
        FILE_EXISTS | ALREADY_EXISTS => 17,
        BROKEN_PIPE | NO_DATA => 32,
        DISK_FULL => 28,
        FILE_TOO_LARGE => 27,
        DIR_NOT_EMPTY => 41,
        BAD_EXE => 8,
        _ => EINVAL,
    };
    fail(number);
    number
}
pub extern "efiapi" fn map_error(code: u32) {
    failed(code);
}
/// 0, or -1 and the error.
pub fn answer(done: Result<(), u32>) -> i32 {
    match done {
        Ok(()) => 0,
        Err(code) => {
            failed(code);
            -1
        }
    }
}
pub fn error_words(number: i32) -> &'static str {
    match number {
        0 => "No error",
        1 => "Operation not permitted",
        ENOENT => "No such file or directory",
        5 => "Input/output error",
        8 => "Exec format error",
        EBADF => "Bad file descriptor",
        ENOMEM => "Not enough space",
        EACCES => "Permission denied",
        17 => "File exists",
        20 => "Not a directory",
        21 => "Is a directory",
        EINVAL => "Invalid argument",
        24 => "Too many open files",
        27 => "File too large",
        28 => "No space left on device",
        32 => "Broken pipe",
        33 => "Domain error",
        ERANGE => "Result too large",
        41 => "Directory not empty",
        _ => "Unknown error",
    }
}
pub extern "efiapi" fn strerror(number: i32) -> Word {
    kept(0, error_words(number).as_bytes())
}
pub extern "efiapi" fn strerror_s(to: *mut u8, size: usize, number: i32) -> i32 {
    copy_in(to, size, error_words(number).as_bytes())
}
pub extern "efiapi" fn perror(text: *const u8) {
    let words = error_words(get(errno_at()));
    let said = if text.is_null() || get(text) == 0 { format!("{words}\n") } else { format!("{}: {words}\n", text::narrow(text)) };
    stdio::say(2, said.as_bytes());
}

/// A text the library keeps until it gives another of its kind.
fn kept(kind: usize, words: &[u8]) -> Word {
    static KEPT: Global<[Word; 4]> = Global::new([0; 4]);
    let whole = [words, &[0]].concat();
    let mut kept = KEPT.get();
    memory::give(kept[kind]);
    kept[kind] = memory::take(whole.len(), 0);
    raw::room(kept[kind] as *mut u8, whole.len()).copy_from_slice(&whole);
    kept[kind]
}

// How the program begins.

/// The names C programs read by address.
#[repr(transparent)]
pub struct Shared<T>(core::cell::UnsafeCell<T>);
// SAFETY: only one thread runs at a time.
unsafe impl<T> Sync for Shared<T> {}
impl<T: Copy> Shared<T> {
    pub const fn new(value: T) -> Self {
        Self(core::cell::UnsafeCell::new(value))
    }
    pub const fn at(&self) -> *mut T {
        self.0.get()
    }
    pub fn get(&self) -> T {
        get(self.at())
    }
    fn set(&self, value: T) {
        put(self.at(), value);
    }
}
pub static COMMODE: Shared<i32> = Shared::new(0);
pub static FMODE: Shared<i32> = Shared::new(0);
pub static ARGC: Shared<i32> = Shared::new(0);
pub static ARGV: Shared<Word> = Shared::new(0);
pub static WARGV: Shared<Word> = Shared::new(0);
pub static ENVIRON: Shared<Word> = Shared::new(0);
pub static WENVIRON: Shared<Word> = Shared::new(0);
pub static INITENV: Shared<Word> = Shared::new(0);
pub static COMMAND: Shared<Word> = Shared::new(0);
pub static WCOMMAND: Shared<Word> = Shared::new(0);
pub static PROGRAM: Shared<Word> = Shared::new(0);

macro_rules! places {
    ($($name:ident $of:ident $kind:ty;)*) => {$(
        pub extern "efiapi" fn $name() -> *mut $kind {
            $of.at()
        }
    )*};
}
places! {
    commode_at COMMODE i32;
    fmode_at FMODE i32;
    argc_at ARGC i32;
    argv_at ARGV Word;
    wargv_at WARGV Word;
    environ_at ENVIRON Word;
    wenviron_at WENVIRON Word;
    initenv_at INITENV Word;
    command_at COMMAND Word;
    program_at PROGRAM Word;
}

/// A command line in words, as Windows' C programs take it apart.
pub fn words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut rest = line.trim_start_matches([' ', '\t']);
    // The program's own name has no `\"` in it.
    if !rest.is_empty() {
        let (name, after) = match rest.strip_prefix('"') {
            Some(inner) => inner.split_once('"').unwrap_or((inner, "")),
            None => rest.split_at(rest.find([' ', '\t']).unwrap_or(rest.len())),
        };
        words.push(String::from(name));
        rest = after;
    }
    loop {
        rest = rest.trim_start_matches([' ', '\t']);
        if rest.is_empty() {
            return words;
        }
        let (mut word, mut quoted, mut slashes) = (String::new(), false, 0);
        let mut characters = rest.char_indices().peekable();
        let end = loop {
            let Some((at, c)) = characters.next() else { break rest.len() };
            if c == '\\' {
                slashes += 1;
                continue;
            }
            let held = core::mem::take(&mut slashes);
            if c != '"' {
                (0..held).for_each(|_| word.push('\\'));
                if !quoted && matches!(c, ' ' | '\t') {
                    break at;
                }
                word.push(c);
                continue;
            }
            (0..held / 2).for_each(|_| word.push('\\'));
            if held % 2 != 0 {
                word.push('"');
            } else if quoted && characters.peek().is_some_and(|&(_, c)| c == '"') {
                word.push('"');
                characters.next();
            } else {
                quoted = !quoted;
            }
        };
        (0..slashes).for_each(|_| word.push('\\'));
        words.push(word);
        rest = &rest[end..];
    }
}

/// A list of texts as `main` has it, with nothing after the last.
fn list(texts: &[String], wide: bool) -> Word {
    let list = memory::take((texts.len() + 1) * 8, 8);
    for (n, text) in texts.iter().enumerate() {
        put((list as *mut Word).wrapping_add(n), if wide { new_wide(text) } else { new_narrow(text) });
    }
    list
}
pub fn new_narrow(text: &str) -> Word {
    let at = memory::take(text.len() + 1, 0);
    raw::give(at as *mut u8, text.as_bytes());
    at
}
pub fn new_wide(text: &str) -> Word {
    let units: Vec<u16> = text.encode_utf16().collect();
    let at = memory::take((units.len() + 1) * 2, 0);
    raw::give(at as *mut u16, &units);
    at
}
fn environment() -> Vec<String> {
    process::environment().iter().map(|(name, value)| format!("{name}={value}")).collect()
}
/// What a program may read before its `main`: a library is ready before it.
fn ready() {
    if ARGV.get() != 0 {
        return;
    }
    let words = words(&process::command());
    ARGC.set(words.len() as i32);
    ARGV.set(list(&words, false));
    WARGV.set(list(&words, true));
    ENVIRON.set(list(&environment(), false));
    WENVIRON.set(list(&environment(), true));
    INITENV.set(ENVIRON.get());
    COMMAND.set(kernel::command_line_a());
    WCOMMAND.set(kernel::command_line_w());
    PROGRAM.set(new_narrow(&crate::load::path(0).unwrap_or_default()));
}
/// The library is there from the first program that wants it on.
pub fn begin() {
    ready();
    stdio::ready();
}
pub extern "efiapi" fn main_words(argc: *mut i32, argv: *mut Word, environment: *mut Word, _stars: i32, _start: Word) -> i32 {
    put(argc, ARGC.get());
    put(argv, ARGV.get());
    put(environment, ENVIRON.get());
    0
}
pub extern "efiapi" fn main_words_wide(argc: *mut i32, argv: *mut Word, environment: *mut Word, _stars: i32, _start: Word) -> i32 {
    put(argc, ARGC.get());
    put(argv, WARGV.get());
    put(environment, WENVIRON.get());
    0
}
pub extern "efiapi" fn first_environment() -> Word {
    ENVIRON.get()
}
pub extern "efiapi" fn first_environment_wide() -> Word {
    WENVIRON.get()
}
pub extern "efiapi" fn zero() -> i32 {
    0
}
pub extern "efiapi" fn nothing() {}
/// `_configthreadlocale`: threads have no language of their own.
pub extern "efiapi" fn thread_locale(_which: i32) -> i32 {
    2
}
pub extern "efiapi" fn set_fmode(mode: i32) -> i32 {
    FMODE.set(mode);
    0
}
pub extern "efiapi" fn get_fmode(to: *mut i32) -> i32 {
    put(to, FMODE.get());
    0
}

type Call = extern "efiapi" fn();
fn call(at: Word) {
    if at != 0 && at != Word::MAX {
        // SAFETY: the program gave it as a function.
        let call: Call = unsafe { core::mem::transmute(at) };
        call();
    }
}
/// `_initterm`: every function of a table.
pub extern "efiapi" fn call_all(from: *const Word, to: *const Word) {
    let mut at = from;
    while at < to {
        call(get(at));
        at = at.wrapping_add(1);
    }
}
pub extern "efiapi" fn call_all_until(from: *const Word, to: *const Word) -> i32 {
    let mut at = from;
    while at < to {
        let one = get(at);
        if one != 0 {
            // SAFETY: as in `call`.
            let one: extern "efiapi" fn() -> i32 = unsafe { core::mem::transmute(one) };
            let done = one();
            if done != 0 {
                return done;
            }
        }
        at = at.wrapping_add(1);
    }
    0
}

// How it ends.

static AT_EXIT: Global<Vec<Word>> = Global::new(Vec::new());
pub extern "efiapi" fn onexit(function: Word) -> Word {
    AT_EXIT.get().push(function);
    function
}
pub extern "efiapi" fn atexit(function: Word) -> i32 {
    onexit(function);
    0
}
/// `__dllonexit`: a table of the caller's own, from `begin` to `end`.
pub extern "efiapi" fn table_onexit(function: Word, begin: *mut Word, end: *mut Word) -> Word {
    let (from, to) = (get(begin), get(end));
    let bytes = to.saturating_sub(from);
    let more = memory::heap_realloc(memory::HEAP, 0, from, bytes + WORD as Word);
    if more == 0 {
        return 0;
    }
    put((more + bytes) as *mut Word, function);
    put(begin, more);
    put(end, more + bytes + WORD as Word);
    function
}
/// `_onexit_table_t`: first, last and end.
pub extern "efiapi" fn table_new(table: *mut [Word; 3]) -> i32 {
    put(table, [0; 3]);
    0
}
pub extern "efiapi" fn table_add(table: *mut [Word; 3], function: Word) -> i32 {
    let [from, to, _] = get(table);
    let (mut from, mut to) = (from, to);
    if table_onexit(function, &mut from, &mut to) == 0 {
        return -1;
    }
    put(table, [from, to, to]);
    0
}
pub extern "efiapi" fn table_run(table: *mut [Word; 3]) -> i32 {
    let [from, to, _] = get(table);
    put(table, [0; 3]);
    let mut at = to;
    while at > from {
        at -= WORD as Word;
        call(get(at as *const Word));
    }
    memory::give(from);
    0
}
fn over() {
    loop {
        let last = AT_EXIT.get().pop();
        let Some(last) = last else { break };
        call(last);
    }
    stdio::flush_all();
}
pub extern "efiapi" fn exit(code: u32) {
    over();
    process::exit(code)
}
pub extern "efiapi" fn exit_now(code: u32) {
    process::exit(code)
}
pub extern "efiapi" fn cexit() {
    over();
}
pub extern "efiapi" fn abort() {
    stdio::flush_all();
    println!("win: the program gave up (abort)");
    process::end(3)
}
pub extern "efiapi" fn startup_failed(number: i32) {
    println!("win: the C library could not begin: error {number}");
    process::end(255)
}
/// `_XcptFilter`: signals C knows are only the program's, so nobody handles it.
pub extern "efiapi" fn filter(_code: u32, _pointers: Word) -> i32 {
    0
}
pub extern "efiapi" fn invalid_parameter() {
    println!("win: the program gave a C function what it can not take");
    process::end(0xc000_0417)
}
pub extern "efiapi" fn assert_failed(what: *const u16, file: *const u16, line: u32) {
    println!("win: assertion failed: {}, file {}, line {line}", text::wide(what), text::wide(file));
    process::end(3)
}
pub extern "efiapi" fn assert_failed_narrow(what: *const u8, file: *const u8, line: u32) {
    println!("win: assertion failed: {}, file {}, line {line}", text::narrow(what), text::narrow(file));
    process::end(3)
}

/// `signal`: who is to be told of what: `raise` tells, and the console of Ctrl-C.
static SIGNALS: Global<[Word; 32]> = Global::new([0; 32]);
pub extern "efiapi" fn signal(which: u32, handler: Word) -> Word {
    if !matches!(which, 2 | 4 | 8 | 11 | 15 | 21 | 22) {
        fail(EINVAL);
        return Word::MAX;
    }
    core::mem::replace(&mut SIGNALS.get()[which as usize], handler)
}
/// Tell whoever asked for this one, which is once: whether there was somebody.
pub fn is_told(which: usize) -> bool {
    let handler = core::mem::take(&mut SIGNALS.get()[which]);
    match handler {
        0 => return false,
        1 => SIGNALS.get()[which] = 1,
        at => {
            // SAFETY: the program gave it as such a function.
            let handler: extern "efiapi" fn(u32) = unsafe { core::mem::transmute(at) };
            handler(which as u32);
        }
    }
    true
}
pub extern "efiapi" fn raise(which: u32) -> i32 {
    let handler = SIGNALS.get().get_mut(which as usize).map(core::mem::take);
    match handler {
        None => {
            fail(EINVAL);
            return -1;
        }
        Some(0) => {
            stdio::flush_all();
            process::end(3)
        }
        Some(1) => SIGNALS.get()[which as usize] = 1,
        Some(at) => {
            // SAFETY: the program gave it as such a function.
            let handler: extern "efiapi" fn(u32) = unsafe { core::mem::transmute(at) };
            handler(which);
        }
    }
    0
}

/// `_beginthreadex`, and `_beginthread`, whose handle closes itself.
pub extern "efiapi" fn begin_thread(attributes: *const u32, stack: u32, start: Word, parameter: Word, flags: u32, id: *mut u32) -> Word {
    let handle = kernel::create_thread(attributes, stack.into(), start, parameter, flags, id);
    if handle == 0 {
        failed(thread::error());
    }
    handle
}
pub extern "efiapi" fn begin_thread_simple(start: Word, stack: u32, parameter: Word) -> Word {
    let handle = begin_thread(core::ptr::null(), stack, start, parameter, 0, core::ptr::null_mut());
    if handle == 0 { Word::MAX } else { handle }
}
pub extern "efiapi" fn end_thread_simple() {
    kernel::exit_thread(0);
}

// Memory.

fn given(at: Word) -> Word {
    if at == 0 {
        fail(ENOMEM);
    }
    at
}
pub extern "efiapi" fn malloc(bytes: usize) -> Word {
    given(memory::take(bytes, 0))
}
pub extern "efiapi" fn calloc(count: usize, bytes: usize) -> Word {
    given(count.checked_mul(bytes).map_or(0, |all| memory::take(all, 8)))
}
pub extern "efiapi" fn realloc(at: Word, bytes: usize) -> Word {
    if at != 0 && bytes == 0 {
        memory::give(at);
        return 0;
    }
    given(memory::heap_realloc(memory::HEAP, 0, at, bytes as Word))
}
pub extern "efiapi" fn free(at: Word) {
    memory::give(at);
}
pub extern "efiapi" fn msize(at: Word) -> Word {
    memory::local_size(at)
}
/// `operator new`: C++ would throw; ending says what happened.
pub extern "efiapi" fn new(bytes: usize) -> Word {
    let at = memory::take(bytes, 0);
    if at == 0 {
        println!("win: the program ended: no memory for {bytes} bytes");
        process::end(NOT_ENOUGH_MEMORY);
    }
    at
}
/// `_aligned_malloc`: where the block begins is kept before it.
pub extern "efiapi" fn aligned_malloc(bytes: usize, align: usize) -> Word {
    if !align.is_power_of_two() {
        fail(EINVAL);
        return 0;
    }
    let align = align.max(16);
    let block = bytes.checked_add(align + 8).map_or(0, |all| memory::take(all, 0));
    if block == 0 {
        return given(0);
    }
    let at = (block + 8).next_multiple_of(align as Word);
    put((at - 8) as *mut Word, block);
    at
}
pub extern "efiapi" fn aligned_free(at: Word) {
    if at != 0 {
        memory::give(get((at - 8) as *const Word));
    }
}

pub extern "efiapi" fn memcpy(to: *mut u8, from: *const u8, count: usize) -> *mut u8 {
    // SAFETY: as `raw` says; both may be the same memory, as programs expect.
    unsafe { to.copy_from(from, count) };
    to
}
pub extern "efiapi" fn memcpy_s(to: *mut u8, size: usize, from: *const u8, count: usize) -> i32 {
    if count > size {
        raw::room(to, size).fill(0);
        fail(ERANGE);
        return ERANGE;
    }
    memcpy(to, from, count);
    0
}
pub extern "efiapi" fn memset(to: *mut u8, byte: i32, count: usize) -> *mut u8 {
    raw::room(to, count).fill(byte as u8);
    to
}
fn sign(order: Ordering) -> i32 {
    order as i32
}
pub extern "efiapi" fn memcmp(a: *const u8, b: *const u8, count: usize) -> i32 {
    sign(raw::bytes(a, count).cmp(raw::bytes(b, count)))
}
pub extern "efiapi" fn memicmp(a: *const u8, b: *const u8, count: usize) -> i32 {
    let small = |at| raw::bytes(at, count).iter().map(u8::to_ascii_lowercase);
    sign(small(a).cmp(small(b)))
}
fn at_or_none(at: *const u8, n: Option<usize>) -> *const u8 {
    n.map_or(core::ptr::null(), |n| at.wrapping_add(n))
}
pub extern "efiapi" fn memchr(at: *const u8, byte: i32, count: usize) -> *const u8 {
    at_or_none(at, raw::bytes(at, count).iter().position(|&b| b == byte as u8))
}

// Text, once for bytes and once for Windows' characters.

/// Copy text into so much room, or say that there is not enough.
fn copy_in<T: Copy + Default>(to: *mut T, size: usize, from: &[T]) -> i32 {
    if to.is_null() || size == 0 {
        fail(EINVAL);
        return EINVAL;
    }
    if from.len() >= size {
        put(to, T::default());
        fail(ERANGE);
        return ERANGE;
    }
    raw::give(to, from);
    0
}

macro_rules! texts {
    ($unit:ty, $small:ident:
        $strlen:ident $strnlen:ident $strcpy:ident $strncpy:ident $strcat:ident $strncat:ident $strcmp:ident $strncmp:ident
        $stricmp:ident $strnicmp:ident $strchr:ident $strrchr:ident $strstr:ident $strspn:ident $strcspn:ident $strpbrk:ident
        $strdup:ident $strcpy_s:ident $strncpy_s:ident $strcat_s:ident $strncat_s:ident $strtok_s:ident $strlwr:ident $strupr:ident
        $strrev:ident) => {
        pub extern "efiapi" fn $strlen(at: *const $unit) -> usize {
            raw::length(at, usize::MAX)
        }
        pub extern "efiapi" fn $strnlen(at: *const $unit, most: usize) -> usize {
            raw::length(at, most)
        }
        pub extern "efiapi" fn $strcpy(to: *mut $unit, from: *const $unit) -> *mut $unit {
            raw::give(to, &raw::list(from, usize::MAX));
            to
        }
        pub extern "efiapi" fn $strncpy(to: *mut $unit, from: *const $unit, count: usize) -> *mut $unit {
            let from = raw::list(from, count);
            for n in 0..count {
                put(to.wrapping_add(n), from.get(n).copied().unwrap_or(0));
            }
            to
        }
        pub extern "efiapi" fn $strcat(to: *mut $unit, from: *const $unit) -> *mut $unit {
            raw::give(to.wrapping_add($strlen(to)), &raw::list(from, usize::MAX));
            to
        }
        pub extern "efiapi" fn $strncat(to: *mut $unit, from: *const $unit, count: usize) -> *mut $unit {
            raw::give(to.wrapping_add($strlen(to)), &raw::list(from, count));
            to
        }
        pub extern "efiapi" fn $strcmp(a: *const $unit, b: *const $unit) -> i32 {
            $strncmp(a, b, usize::MAX)
        }
        pub extern "efiapi" fn $strncmp(a: *const $unit, b: *const $unit, count: usize) -> i32 {
            for n in 0..count {
                let (a, b) = (get(a.wrapping_add(n)), get(b.wrapping_add(n)));
                if a != b || a == 0 {
                    return sign(a.cmp(&b));
                }
            }
            0
        }
        pub extern "efiapi" fn $stricmp(a: *const $unit, b: *const $unit) -> i32 {
            $strnicmp(a, b, usize::MAX)
        }
        pub extern "efiapi" fn $strnicmp(a: *const $unit, b: *const $unit, count: usize) -> i32 {
            for n in 0..count {
                let (a, b) = ($small(get(a.wrapping_add(n)).into()), $small(get(b.wrapping_add(n)).into()));
                if a != b || a == 0 {
                    return sign(a.cmp(&b));
                }
            }
            0
        }
        pub extern "efiapi" fn $strchr(at: *const $unit, one: i32) -> *const $unit {
            let end = $strlen(at);
            (0..=end).map(|n| at.wrapping_add(n)).find(|&p| get(p) == one as $unit).unwrap_or(core::ptr::null())
        }
        pub extern "efiapi" fn $strrchr(at: *const $unit, one: i32) -> *const $unit {
            let end = $strlen(at);
            (0..=end).rev().map(|n| at.wrapping_add(n)).find(|&p| get(p) == one as $unit).unwrap_or(core::ptr::null())
        }
        pub extern "efiapi" fn $strstr(at: *const $unit, what: *const $unit) -> *const $unit {
            let (text, what) = (raw::list(at, usize::MAX), raw::list(what, usize::MAX));
            if what.is_empty() {
                return at;
            }
            text.windows(what.len()).position(|part| part == what).map_or(core::ptr::null(), |n| at.wrapping_add(n))
        }
        pub extern "efiapi" fn $strspn(at: *const $unit, set: *const $unit) -> usize {
            let set = raw::list(set, usize::MAX);
            raw::list(at, usize::MAX).iter().take_while(|one| set.contains(one)).count()
        }
        pub extern "efiapi" fn $strcspn(at: *const $unit, set: *const $unit) -> usize {
            let set = raw::list(set, usize::MAX);
            raw::list(at, usize::MAX).iter().take_while(|one| !set.contains(one)).count()
        }
        pub extern "efiapi" fn $strpbrk(at: *const $unit, set: *const $unit) -> *const $unit {
            let at = at.wrapping_add($strcspn(at, set));
            if get(at) == 0 { core::ptr::null() } else { at }
        }
        pub extern "efiapi" fn $strdup(at: *const $unit) -> Word {
            if at.is_null() {
                return 0;
            }
            let text = raw::list(at, usize::MAX);
            let new = malloc((text.len() + 1) * size_of::<$unit>());
            if new != 0 {
                raw::give(new as *mut $unit, &text);
            }
            new
        }
        pub extern "efiapi" fn $strcpy_s(to: *mut $unit, size: usize, from: *const $unit) -> i32 {
            copy_in(to, size, &raw::list(from, usize::MAX))
        }
        /// A count of -1 cuts off what has no room.
        pub extern "efiapi" fn $strncpy_s(to: *mut $unit, size: usize, from: *const $unit, count: usize) -> i32 {
            if count == usize::MAX && size != 0 {
                let whole = $strlen(from) < size;
                raw::give(to, &raw::list(from, size - 1));
                return if whole { 0 } else { 80 };
            }
            copy_in(to, size, &raw::list(from, count))
        }
        pub extern "efiapi" fn $strcat_s(to: *mut $unit, size: usize, from: *const $unit) -> i32 {
            $strncat_s(to, size, from, usize::MAX - 1)
        }
        pub extern "efiapi" fn $strncat_s(to: *mut $unit, size: usize, from: *const $unit, count: usize) -> i32 {
            let there = raw::length(to, size);
            if there == size {
                fail(EINVAL);
                return EINVAL;
            }
            if count == usize::MAX {
                return $strncpy_s(to.wrapping_add(there), size - there, from, count);
            }
            copy_in(to.wrapping_add(there), size - there, &raw::list(from, count))
        }
        /// The next word before one of `set`; where to go on is kept in `next`.
        pub extern "efiapi" fn $strtok_s(at: *mut $unit, set: *const $unit, next: *mut *mut $unit) -> *mut $unit {
            let from = if at.is_null() { get(next) } else { at };
            if from.is_null() {
                return from;
            }
            let from = from.wrapping_add($strspn(from, set));
            if get(from) == 0 {
                put(next, from);
                return core::ptr::null_mut();
            }
            let end = from.wrapping_add($strcspn(from, set));
            let more = get(end) != 0;
            put(end, 0);
            put(next, if more { end.wrapping_add(1) } else { end });
            from
        }
        pub extern "efiapi" fn $strlwr(at: *mut $unit) -> *mut $unit {
            (0..$strlen(at)).map(|n| at.wrapping_add(n)).for_each(|p| put(p, $small(get(p).into()) as $unit));
            at
        }
        pub extern "efiapi" fn $strupr(at: *mut $unit) -> *mut $unit {
            (0..$strlen(at)).map(|n| at.wrapping_add(n)).for_each(|p| put(p, large(get(p).into()) as $unit));
            at
        }
        pub extern "efiapi" fn $strrev(at: *mut $unit) -> *mut $unit {
            let mut text = raw::list(at, usize::MAX);
            text.reverse();
            raw::give(at, &text);
            at
        }
    };
}
/// In the C language only ASCII letters are large or small.
fn small(one: u32) -> u32 {
    if (65..=90).contains(&one) { one + 32 } else { one }
}
fn large(one: u32) -> u32 {
    if (97..=122).contains(&one) { one - 32 } else { one }
}
texts!(u8, small: strlen strnlen strcpy strncpy strcat strncat strcmp strncmp stricmp strnicmp strchr strrchr strstr strspn
    strcspn strpbrk strdup strcpy_s strncpy_s strcat_s strncat_s strtok_s strlwr strupr strrev);
texts!(u16, small: wcslen wcsnlen wcscpy wcsncpy wcscat wcsncat wcscmp wcsncmp wcsicmp wcsnicmp wcschr wcsrchr wcsstr wcsspn
    wcscspn wcspbrk wcsdup wcscpy_s wcsncpy_s wcscat_s wcsncat_s wcstok_s wcslwr wcsupr wcsrev);

/// The two that keep the place by themselves, each thread's own.
macro_rules! keeps_place {
    ($($name:ident $by:ident $unit:ty;)*) => {$(
        pub extern "efiapi" fn $name(at: *mut $unit, set: *const $unit) -> *mut $unit {
            static NEXT: Global<Vec<(u32, Word)>> = Global::new(Vec::new());
            let me = thread::id();
            let mut next = NEXT.get().iter().find(|(id, _)| *id == me).map_or(core::ptr::null_mut(), |&(_, at)| at as *mut $unit);
            let word = $by(at, set, &mut next);
            let mut all = NEXT.get();
            all.retain(|(id, _)| *id != me);
            all.push((me, next as Word));
            word
        }
    )*};
}
keeps_place! {
    strtok strtok_s u8;
    wcstok wcstok_s u16;
}
pub extern "efiapi" fn wmemcpy(to: *mut u16, from: *const u16, count: usize) -> *mut u16 {
    memcpy(to.cast(), from.cast(), count * 2).cast()
}

// Characters.

macro_rules! kinds {
    ($($name:ident $of:expr;)*) => {$(
        pub extern "efiapi" fn $name(one: u32) -> i32 {
            let is: fn(u8) -> bool = $of;
            u8::try_from(one).is_ok_and(is).into()
        }
    )*};
}
kinds! {
    isalnum |b| b.is_ascii_alphanumeric();
    isalpha |b| b.is_ascii_alphabetic();
    iscntrl |b| b.is_ascii_control();
    isdigit |b| b.is_ascii_digit();
    isgraph |b| b.is_ascii_graphic();
    islower |b| b.is_ascii_lowercase();
    isprint |b| b == b' ' || b.is_ascii_graphic();
    ispunct |b| b.is_ascii_punctuation();
    isspace |b| matches!(b, b' ' | 9..=13);
    isupper |b| b.is_ascii_uppercase();
    isxdigit |b| b.is_ascii_hexdigit();
}
pub extern "efiapi" fn tolower(one: i32) -> i32 {
    small(one as u32) as i32
}
pub extern "efiapi" fn toupper(one: i32) -> i32 {
    large(one as u32) as i32
}

// Numbers.

/// The bytes a number can be in, from wide or narrow text.
fn number_text(at: *const u8, wide: bool) -> Vec<u8> {
    if wide { raw::list(at.cast::<u16>(), 400).iter().map(|&u| u8::try_from(u).unwrap_or(0xff)).collect() } else { raw::list(at, 400) }
}
fn whole(at: *const u8, end: *mut Word, base: i32, wide: bool, bits: u32, signed: bool) -> u64 {
    if !matches!(base, 0 | 2..=36) {
        fail(EINVAL);
        maybe(end, at as Word);
        return 0;
    }
    let (value, negative, over, used) = scan::whole(&number_text(at, wide), base as u32);
    maybe(end, at as Word + (used << usize::from(wide)) as Word);
    let most = u64::MAX >> (64 - bits);
    let top = most / 2;
    let limit = match (signed, negative) {
        (true, true) => top + 1,
        (true, false) => top,
        (false, _) => most,
    };
    if over || value > limit {
        fail(ERANGE);
        return if signed && negative { limit.wrapping_neg() } else { limit };
    }
    if negative { value.wrapping_neg() } else { value }
}
macro_rules! numbers {
    ($($narrow:ident $wide:ident $kind:ty, $bits:literal, $signed:literal;)*) => {$(
        pub extern "efiapi" fn $narrow(at: *const u8, end: *mut Word, base: i32) -> $kind {
            whole(at, end, base, false, $bits, $signed) as $kind
        }
        pub extern "efiapi" fn $wide(at: *const u8, end: *mut Word, base: i32) -> $kind {
            whole(at, end, base, true, $bits, $signed) as $kind
        }
    )*};
}
numbers! {
    strtol wcstol i32, 32, true;
    strtoul wcstoul u32, 32, false;
    strtoll wcstoll i64, 64, true;
    strtoull wcstoull u64, 64, false;
}
pub extern "efiapi" fn atoi(at: *const u8) -> i32 {
    strtol(at, core::ptr::null_mut(), 10)
}
pub extern "efiapi" fn atoi64(at: *const u8) -> i64 {
    strtoll(at, core::ptr::null_mut(), 10)
}
pub extern "efiapi" fn wtoi(at: *const u8) -> i32 {
    wcstol(at, core::ptr::null_mut(), 10)
}
pub extern "efiapi" fn strtod(at: *const u8, end: *mut Word) -> f64 {
    let (value, used) = scan::point(&number_text(at, false));
    maybe(end, at as Word + used as Word);
    if value.is_infinite() {
        fail(ERANGE);
    }
    value
}
pub extern "efiapi" fn wcstod(at: *const u8, end: *mut Word) -> f64 {
    let (value, used) = scan::point(&number_text(at, true));
    maybe(end, at as Word + used as Word * 2);
    value
}
pub extern "efiapi" fn strtof(at: *const u8, end: *mut Word) -> f32 {
    strtod(at, end) as f32
}
pub extern "efiapi" fn atof(at: *const u8) -> f64 {
    strtod(at, core::ptr::null_mut())
}

fn in_base(value: u64, base: i32, negative: bool) -> Vec<u8> {
    let base = base.clamp(2, 36) as u64;
    let (mut value, mut text) = (value, Vec::new());
    loop {
        text.push(b"0123456789abcdefghijklmnopqrstuvwxyz"[(value % base) as usize]);
        value /= base;
        if value == 0 {
            break;
        }
    }
    if negative {
        text.push(b'-');
    }
    text.reverse();
    text
}
pub extern "efiapi" fn itoa(value: i32, to: *mut u8, base: i32) -> *mut u8 {
    let negative = base == 10 && value < 0;
    raw::give(to, &in_base(if negative { value.unsigned_abs() } else { value as u32 }.into(), base, negative));
    to
}
pub extern "efiapi" fn itoa_s(value: i32, to: *mut u8, size: usize, base: i32) -> i32 {
    let negative = base == 10 && value < 0;
    copy_in(to, size, &in_base(if negative { value.unsigned_abs() } else { value as u32 }.into(), base, negative))
}
pub extern "efiapi" fn i64toa(value: i64, to: *mut u8, base: i32) -> *mut u8 {
    let negative = base == 10 && value < 0;
    raw::give(to, &in_base(if negative { value.unsigned_abs() } else { value as u64 }, base, negative));
    to
}
pub extern "efiapi" fn ultoa(value: u32, to: *mut u8, base: i32) -> *mut u8 {
    raw::give(to, &in_base(value.into(), base, false));
    to
}
pub extern "efiapi" fn ui64toa(value: u64, to: *mut u8, base: i32) -> *mut u8 {
    raw::give(to, &in_base(value, base, false));
    to
}
pub extern "efiapi" fn abs(value: i32) -> i32 {
    value.wrapping_abs()
}
pub extern "efiapi" fn abs64(value: i64) -> i64 {
    value.wrapping_abs()
}
/// `div`: quotient and rest in one word.
pub extern "efiapi" fn div(a: i32, b: i32) -> u64 {
    crate::joined(a.wrapping_div(b) as u32, a.wrapping_rem(b) as u32)
}

static SEED: Global<u32> = Global::new(1);
pub extern "efiapi" fn srand(seed: u32) {
    *SEED.get() = seed;
}
pub extern "efiapi" fn rand() -> i32 {
    let mut seed = SEED.get();
    *seed = seed.wrapping_mul(214_013).wrapping_add(2_531_011);
    (*seed >> 16 & 0x7fff) as i32
}
pub extern "efiapi" fn rand_s(to: *mut u32) -> i32 {
    let mut bytes = [0; 4];
    if wolfos::random(&mut bytes).is_err() {
        return EINVAL;
    }
    put(to, u32::from_le_bytes(bytes));
    0
}

type Compare = extern "efiapi" fn(*const u8, *const u8) -> i32;
/// Heapsort, in the program's own memory.
pub extern "efiapi" fn qsort(base: *mut u8, count: usize, bytes: usize, compare: Compare) {
    let at = |n: usize| base.wrapping_add(n * bytes);
    let swap = |a: usize, b: usize| {
        for n in 0..bytes {
            let (x, y) = (get(at(a).wrapping_add(n)), get(at(b).wrapping_add(n)));
            put(at(a).wrapping_add(n), y);
            put(at(b).wrapping_add(n), x);
        }
    };
    let sink = |mut root: usize, end: usize| {
        while 2 * root + 1 < end {
            let mut child = 2 * root + 1;
            if child + 1 < end && compare(at(child), at(child + 1)) < 0 {
                child += 1;
            }
            if compare(at(root), at(child)) >= 0 {
                return;
            }
            swap(root, child);
            root = child;
        }
    };
    (0..count / 2).rev().for_each(|root| sink(root, count));
    for end in (1..count).rev() {
        swap(0, end);
        sink(0, end);
    }
}
pub extern "efiapi" fn bsearch(key: *const u8, base: *const u8, count: usize, bytes: usize, compare: Compare) -> *const u8 {
    let (mut low, mut high) = (0, count);
    while low < high {
        let middle = (low + high) / 2;
        let at = base.wrapping_add(middle * bytes);
        match compare(key, at) {
            0 => return at,
            ..0 => high = middle,
            _ => low = middle + 1,
        }
    }
    core::ptr::null()
}

// The environment and other programs.

pub extern "efiapi" fn getenv(name: *const u8) -> Word {
    variable(&text::narrow(name), false)
}
/// The address holds for as long as the value is the same.
pub fn variable(name: &str, wide: bool) -> Word {
    static FOUND: Global<[Vec<(String, String, Word)>; 2]> = Global::new([const { Vec::new() }; 2]);
    let Some(value) = process::variable(name) else { return 0 };
    let found = &mut FOUND.get()[usize::from(wide)];
    if let Some((.., at)) = found.iter().find(|(n, v, _)| files::same_name(n, name) && *v == value) {
        return *at;
    }
    let at = if wide { new_wide(&value) } else { new_narrow(&value) };
    found.push((String::from(name), value, at));
    at
}
pub extern "efiapi" fn getenv_s(size: *mut usize, to: *mut u8, room: usize, name: *const u8) -> i32 {
    let value = process::variable(&text::narrow(name));
    put(size, value.as_ref().map_or(0, |v| v.len() + 1));
    match value {
        Some(value) if room > value.len() => copy_in(to, room, value.as_bytes()),
        Some(_) if room == 0 => 0,
        Some(_) => ERANGE,
        None => {
            maybe(to, 0);
            0
        }
    }
}
/// `NAME=VALUE`, or without a value: it goes.
pub extern "efiapi" fn putenv(text: *const u8) -> i32 {
    putenv_line(&text::narrow(text))
}
pub fn putenv_line(text: &str) -> i32 {
    let Some((name, value)) = text.split_once('=') else {
        fail(EINVAL);
        return -1;
    };
    putenv_as(name, value)
}
pub extern "efiapi" fn putenv_s(name: *const u8, value: *const u8) -> i32 {
    putenv_as(&text::narrow(name), &text::narrow(value))
}
pub fn putenv_as(name: &str, value: &str) -> i32 {
    process::set_variable(name, Some(value).filter(|v| !v.is_empty()));
    ENVIRON.set(list(&environment(), false));
    WENVIRON.set(list(&environment(), true));
    0
}
pub extern "efiapi" fn getpid() -> i32 {
    kernel::process_id() as i32
}
/// `system`: there is no command interpreter, and asking says so.
pub extern "efiapi" fn system(command: *const u8) -> i32 {
    if command.is_null() {
        return 0;
    }
    fail(ENOENT);
    -1
}

// Time.

/// `struct tm`: second, minute, hour, day, month from 0, years from 1900,
/// weekday from Sunday, day of the year, summer time.
pub type Tm = [i32; 9];
fn parts(seconds: i64) -> Tm {
    let d = wolfos::Date::at(seconds.max(0) as u64);
    let before = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334][usize::from(d.month) - 1];
    let leap = d.year % 4 == 0 && (d.year % 100 != 0 || d.year % 400 == 0);
    let day = before + i32::from(d.day) - 1 + i32::from(leap && d.month > 2);
    [
        d.second.into(), d.minute.into(), d.hour.into(), d.day.into(), i32::from(d.month) - 1, d.year as i32 - 1900,
        (i32::from(d.weekday) + 1) % 7, day, 0,
    ]
}
fn from_parts(tm: &Tm) -> i64 {
    let months = i64::from(tm[5]) * 12 + i64::from(tm[4]);
    let (year, month) = (1900 + months.div_euclid(12), months.rem_euclid(12) + 1);
    // Days from 1 March, so that a leap day is a year's last.
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = y * 365 + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + (m * 153 + 2) / 5 + i64::from(tm[3]) - 719_469;
    days * 86_400 + i64::from(tm[2]) * 3600 + i64::from(tm[1]) * 60 + i64::from(tm[0])
}
pub extern "efiapi" fn time(to: *mut i64) -> i64 {
    let now = files::now() as i64;
    maybe(to, now);
    now
}
pub extern "efiapi" fn time32(to: *mut i32) -> i32 {
    let now = files::now() as i32;
    maybe(to, now);
    now
}
pub extern "efiapi" fn clock() -> i32 {
    static START: Global<Option<u64>> = Global::new(None);
    let now = wolfos::ticks();
    ((now - *START.get().get_or_insert(now)) * 10) as i32
}
pub extern "efiapi" fn difftime(a: i64, b: i64) -> f64 {
    (a - b) as f64
}
fn kept_parts(tm: Tm) -> Word {
    static TM: Global<Word> = Global::new(0);
    let mut at = TM.get();
    if *at == 0 {
        *at = memory::take(size_of::<Tm>(), 0);
    }
    put(*at as *mut Tm, tm);
    *at
}
pub extern "efiapi" fn gmtime(at: *const i64) -> Word {
    kept_parts(parts(get(at)))
}
pub extern "efiapi" fn localtime(at: *const i64) -> Word {
    kept_parts(parts(get(at) + crate::time::zone()))
}
pub extern "efiapi" fn gmtime_s(to: *mut Tm, at: *const i64) -> i32 {
    put(to, parts(get(at)));
    0
}
pub extern "efiapi" fn localtime_s(to: *mut Tm, at: *const i64) -> i32 {
    put(to, parts(get(at) + crate::time::zone()));
    0
}
pub extern "efiapi" fn mkgmtime(tm: *mut Tm) -> i64 {
    let seconds = from_parts(&get(tm));
    put(tm, parts(seconds));
    seconds
}
pub extern "efiapi" fn mktime(tm: *mut Tm) -> i64 {
    mkgmtime(tm) - crate::time::zone()
}
const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
fn day(tm: &Tm) -> &'static str {
    DAYS[tm[6].rem_euclid(7) as usize]
}
fn month(tm: &Tm) -> &'static str {
    MONTHS[tm[4].rem_euclid(12) as usize]
}
fn as_text(tm: &Tm) -> String {
    format!("{} {} {:02} {:02}:{:02}:{:02} {}\n", &day(tm)[..3], &month(tm)[..3], tm[3], tm[2], tm[1], tm[0], tm[5] + 1900)
}
pub extern "efiapi" fn asctime(tm: *const Tm) -> Word {
    kept(1, as_text(&get(tm)).as_bytes())
}
pub extern "efiapi" fn ctime(at: *const i64) -> Word {
    kept(1, as_text(&parts(get(at) + crate::time::zone())).as_bytes())
}
pub extern "efiapi" fn strftime(to: *mut u8, size: usize, format: *const u8, tm: *const Tm) -> usize {
    let tm = get(tm);
    let format = text::narrow(format);
    let mut whole = String::new();
    let mut rest = format.chars();
    while let Some(c) = rest.next() {
        if c != '%' {
            whole.push(c);
            continue;
        }
        let mut kind = rest.next().unwrap_or('%');
        // `#` leaves zeros away; numbers with them are no less right.
        if kind == '#' {
            kind = rest.next().unwrap_or('%');
        }
        let hour = (tm[2] + 11) % 12 + 1;
        whole += &match kind {
            'a' => String::from(&day(&tm)[..3]),
            'A' => String::from(day(&tm)),
            'b' | 'h' => String::from(&month(&tm)[..3]),
            'B' => String::from(month(&tm)),
            'c' => format!("{:02}/{:02}/{:02} {:02}:{:02}:{:02}", tm[4] + 1, tm[3], tm[5] % 100, tm[2], tm[1], tm[0]),
            'd' => format!("{:02}", tm[3]),
            'D' | 'x' => format!("{:02}/{:02}/{:02}", tm[4] + 1, tm[3], tm[5] % 100),
            'e' => format!("{:2}", tm[3]),
            'F' => format!("{}-{:02}-{:02}", tm[5] + 1900, tm[4] + 1, tm[3]),
            'H' => format!("{:02}", tm[2]),
            'I' => format!("{hour:02}"),
            'j' => format!("{:03}", tm[7] + 1),
            'm' => format!("{:02}", tm[4] + 1),
            'M' => format!("{:02}", tm[1]),
            'p' => String::from(if tm[2] < 12 { "AM" } else { "PM" }),
            'S' => format!("{:02}", tm[0]),
            'T' | 'X' => format!("{:02}:{:02}:{:02}", tm[2], tm[1], tm[0]),
            'R' => format!("{:02}:{:02}", tm[2], tm[1]),
            'u' => format!("{}", (tm[6] + 6) % 7 + 1),
            'U' => format!("{:02}", (tm[7] + 7 - tm[6]) / 7),
            'w' => format!("{}", tm[6]),
            'W' => format!("{:02}", (tm[7] + 7 - (tm[6] + 6) % 7) / 7),
            'y' => format!("{:02}", tm[5] % 100),
            'Y' => format!("{}", tm[5] + 1900),
            'z' => {
                let minutes = crate::time::zone() / 60;
                format!("{}{:02}{:02}", if minutes < 0 { '-' } else { '+' }, minutes.abs() / 60, minutes.abs() % 60)
            }
            'Z' => String::from("WolfOS"),
            'n' => String::from("\n"),
            't' => String::from("\t"),
            '%' => String::from("%"),
            _ => {
                fail(EINVAL);
                return 0;
            }
        };
    }
    if whole.len() >= size {
        maybe(to, 0);
        fail(ERANGE);
        return 0;
    }
    raw::give(to, whole.as_bytes());
    whole.len()
}

// The language: C's own.

pub extern "efiapi" fn setlocale(_what: i32, name: *const u8) -> Word {
    static NAME: [u8; 2] = *b"C\0";
    let name = text::narrow(name);
    if matches!(name.as_str(), "" | "C" | "POSIX") { NAME.as_ptr() as Word } else { 0 }
}
/// `struct lconv`: a point, and nothing else; no numbers are said for money.
pub extern "efiapi" fn localeconv() -> Word {
    static LCONV: Global<Word> = Global::new(0);
    let mut at = LCONV.get();
    if *at == 0 {
        let (point, empty) = (new_narrow("."), new_narrow(""));
        *at = memory::take(152, 0);
        raw::room(*at as *mut u8, 152).fill(0x7f);
        (0..10).for_each(|n| put((*at as *mut Word).wrapping_add(n), if n == 0 { point } else { empty }));
        let wide = new_wide("");
        (either(11, 12)..either(19, 20)).for_each(|n| put((*at as *mut Word).wrapping_add(n), wide));
    }
    *at
}
pub extern "efiapi" fn most_bytes() -> i32 {
    1
}

/// `mbstowcs` and `wcstombs`: how many, without the zero.
pub extern "efiapi" fn mbstowcs(to: *mut u16, from: *const u8, count: usize) -> usize {
    let units: Vec<u16> = text::narrow(from).encode_utf16().collect();
    if !to.is_null() {
        for n in 0..count.min(units.len() + 1) {
            put(to.wrapping_add(n), units.get(n).copied().unwrap_or(0));
        }
        return units.len().min(count);
    }
    units.len()
}
pub extern "efiapi" fn wcstombs(to: *mut u8, from: *const u16, count: usize) -> usize {
    let bytes = text::wide(from).into_bytes();
    if !to.is_null() {
        for n in 0..count.min(bytes.len() + 1) {
            put(to.wrapping_add(n), bytes.get(n).copied().unwrap_or(0));
        }
        return bytes.len().min(count);
    }
    bytes.len()
}
/// `_controlfp` and its like: how numbers with a point behave stays as it is.
pub extern "efiapi" fn control(new: u32, mask: u32) -> u32 {
    // Rounding to nearest, no exceptions.
    const NOW: u32 = 0x9001f;
    if (NOW ^ new) & mask & 0x0300_0300 != 0 {
        println!("win: the program wants another way of rounding, which is not offered");
        process::end(0xc000_00bb);
    }
    NOW
}
pub extern "efiapi" fn control_s(to: *mut u32, new: u32, mask: u32) -> i32 {
    maybe(to, control(new, mask));
    0
}
