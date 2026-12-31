//! The process: its words and surroundings, its end, and other programs in its
//! place.

use alloc::vec::Vec;
use core::{
    ptr::{null, null_mut},
    sync::atomic::{AtomicI32, AtomicPtr, Ordering::Relaxed},
};

use crate::{
    lock::Shared,
    memory, raw,
    raw::{get, put, text},
    signal, stdio,
    string::new_text,
    sys::{self, fail, sys, told},
    thread,
};
use wolfos_macho::abi::{self, errno};

type Words = *const *const u8;

static COUNT: AtomicI32 = AtomicI32::new(0);
static WORDS: AtomicPtr<*const u8> = AtomicPtr::new(null_mut());
/// `environ`: the program may put another list there.
static AROUND: AtomicPtr<*const u8> = AtomicPtr::new(null_mut());
static NAME: AtomicPtr<u8> = AtomicPtr::new(null_mut());

pub fn begin(count: i32, words: Words, around: Words) {
    COUNT.store(count, Relaxed);
    WORDS.store(words.cast_mut(), Relaxed);
    AROUND.store(around.cast_mut(), Relaxed);
    if count > 0 {
        let first = get(words);
        let at = text(first).iter().rposition(|&b| b == b'/').map_or(0, |n| n + 1);
        NAME.store(first.wrapping_add(at).cast_mut(), Relaxed);
    }
}
pub fn around() -> Words {
    AROUND.load(Relaxed)
}
pub fn environ() -> *const () {
    (&raw const AROUND).cast()
}
/// The words the program was started with.
pub fn all_words() -> impl Iterator<Item = &'static [u8]> {
    let words = WORDS.load(Relaxed);
    (0..raw::get(COUNT.as_ptr()).max(0) as usize).map(move |n| raw::text(raw::get(words.wrapping_add(n))))
}
pub extern "C" fn words_count() -> *const i32 {
    COUNT.as_ptr()
}
pub extern "C" fn words() -> *const Words {
    (&raw const WORDS).cast()
}
pub extern "C" fn around_at() -> *const Words {
    environ().cast()
}
pub extern "C" fn getprogname() -> *const u8 {
    NAME.load(Relaxed)
}
pub extern "C" fn setprogname(name: *const u8) {
    NAME.store(name.cast_mut(), Relaxed);
}

fn list(from: Words) -> Vec<*const u8> {
    if from.is_null() {
        return Vec::new();
    }
    (0..).map(|n| get(from.wrapping_add(n))).take_while(|at| !at.is_null()).collect()
}
/// What of a line is behind `NAME=`.
fn value<'a>(line: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    line.strip_prefix(name)?.strip_prefix(b"=")
}
pub fn variable(name: &[u8]) -> Option<&'static [u8]> {
    list(around()).into_iter().find_map(|at| value(text(at), name))
}
pub extern "C" fn getenv(name: *const u8) -> *const u8 {
    variable(text(name)).map_or(null(), |v| v.as_ptr())
}
/// The program keeps what it had from here, so old lists and lines stay.
fn change(name: &[u8], line: Option<*const u8>) {
    let mut lines = list(around());
    let at = lines.iter().position(|&at| value(text(at), name).is_some());
    match (at, line) {
        (Some(at), Some(line)) => lines[at] = line,
        (Some(at), None) => {
            lines.remove(at);
        }
        (None, Some(line)) => lines.push(line),
        (None, None) => return,
    }
    lines.push(null());
    AROUND.store(lines.leak().as_mut_ptr(), Relaxed);
}
fn is_name(name: &[u8]) -> bool {
    !name.is_empty() && !name.contains(&b'=')
}
pub extern "C" fn setenv(name: *const u8, new: *const u8, over: i32) -> i32 {
    let name = text(name);
    if !is_name(name) {
        return fail(errno::EINVAL) as i32;
    }
    if over != 0 || variable(name).is_none() {
        change(name, Some(new_text(&[name, b"=", text(new)].concat())));
    }
    0
}
pub extern "C" fn unsetenv(name: *const u8) -> i32 {
    if !is_name(text(name)) {
        return fail(errno::EINVAL) as i32;
    }
    change(text(name), None);
    0
}
pub extern "C" fn putenv(line: *const u8) -> i32 {
    let Some(at) = text(line).iter().position(|&b| b == b'=') else { return fail(errno::EINVAL) as i32 };
    change(&text(line)[..at], Some(line));
    0
}

/// What to do at the end, the last said first; the second word is for it.
static ENDS: Shared<Vec<(usize, usize)>> = Shared::new(Vec::new());
pub extern "C" fn atexit(what: usize) -> i32 {
    ENDS.take().push((what, 0));
    0
}
pub extern "C" fn atexit_block(what: crate::objc::Id) -> i32 {
    extern "C" fn run(block: usize) {
        crate::block::call(block as crate::objc::Id);
    }
    cxa_atexit(run as *const () as usize, crate::block::copy(what) as usize, core::ptr::null())
}
pub extern "C" fn cxa_atexit(what: usize, with: usize, _: *const u8) -> i32 {
    ENDS.take().push((what, with));
    0
}
fn run_ends() {
    loop {
        let next = ENDS.take().pop();
        let Some((what, with)) = next else { return };
        // SAFETY: the program said that this is to be called; one that takes
        // no word does not see that there is one.
        let what: extern "C" fn(usize) = unsafe { core::mem::transmute(what) };
        what(with);
    }
}
pub extern "C" fn cxa_finalize(_: *const u8) {
    run_ends();
}
pub extern "C" fn exit(status: i32) -> ! {
    thread::run_ends();
    run_ends();
    crate::found::table::keep_chosen();
    stdio::flush_all();
    sys::leave(status)
}
pub extern "C" fn exit_now(status: i32) -> ! {
    sys::leave(status)
}
pub extern "C" fn abort() -> ! {
    // Nobody can stop it but by not coming back from its handler.
    let _ = signal::change_mask(2, &(1 << 5), null_mut());
    signal::raise(6);
    signal::signal(6, 0);
    signal::raise(6);
    sys::leave(134)
}
/// `assert` that did not hold.
pub extern "C" fn assert_failed(function: *const u8, file: *const u8, line: i32, what: *const u8) -> ! {
    let say = |at: *const u8| if at.is_null() { "?".into() } else { alloc::string::String::from_utf8_lossy(text(at)) };
    let line = alloc::format!("Assertion failed: ({}), function {}, file {}, line {line}.\n", say(what), say(function), say(file));
    let _ = sys::write_all(2, line.as_bytes());
    abort()
}
/// The compiler's guard between a function's texts and where it goes back to
/// was not as it was.
pub extern "C" fn stack_smashed() -> ! {
    crate::say("the program wrote over its own stack");
    abort()
}
pub static GUARD: u64 = 0x0a5b_7ec1_00ff_0a0d;

pub extern "C" fn getpid() -> i32 {
    told(sys!(39)) as i32
}
pub extern "C" fn getppid() -> i32 {
    told(sys!(110)) as i32
}
pub extern "C" fn getpgrp() -> i32 {
    told(sys!(111)) as i32
}
pub extern "C" fn getpgid(process: i32) -> i32 {
    told(sys!(121, process)) as i32
}
pub extern "C" fn setpgid(process: i32, group: i32) -> i32 {
    told(sys!(109, process, group)) as i32
}
pub extern "C" fn setsid() -> i32 {
    told(sys!(112)) as i32
}
/// The same for all, as nobody's work comes before another's here.
pub extern "C" fn getpriority(_: i32, _: u32) -> i32 {
    0
}

/// The copy has only the thread that asked.
pub fn copy() -> Result<i32, i32> {
    let process = memory::alone(|| sys!(57))? as i32;
    if process == 0 {
        thread::renumber();
    }
    Ok(process)
}
pub extern "C" fn fork() -> i32 {
    copy().unwrap_or_else(|errno| fail(errno) as i32)
}
pub extern "C" fn waitpid(process: i32, status: *mut u32, how: i32) -> i32 {
    let mut linux = 0u32;
    // Not to wait is 1 for both, stopped ones too is 2.
    let answer = sys!(61, process, &raw mut linux, how & 3, 0);
    if answer.is_ok_and(|p| p != 0) {
        raw::maybe(status, abi::status(linux));
    }
    told(answer) as i32
}
pub extern "C" fn wait(status: *mut u32) -> i32 {
    waitpid(-1, status, 0)
}
pub extern "C" fn execve(path: *const u8, words: Words, around: Words) -> i32 {
    told(sys!(59, path, words, around)) as i32
}
/// Where a name on the path is: what is wrong if it is nowhere.
pub fn on_path(name: &[u8], try_one: &mut dyn FnMut(&[u8]) -> i32) -> i32 {
    if name.contains(&b'/') {
        return try_one(name);
    }
    let mut why = errno::ENOENT;
    for folder in variable(b"PATH").unwrap_or(b"/usr/bin:/bin").split(|&b| b == b':') {
        let folder = if folder.is_empty() { b"." } else { folder };
        match try_one(&[folder, b"/", name].concat()) {
            errno::ENOENT | 20 => {}
            // There is one, but not for this: another may do.
            13 => why = 13,
            other => return other,
        }
    }
    why
}
pub fn become_path(name: &[u8], words: Words, around: Words) -> i32 {
    on_path(name, &mut |path| {
        let path = [path, b"\0"].concat();
        sys!(59, path.as_ptr(), words, around).err().unwrap_or(0)
    })
}
pub extern "C" fn execvp(name: *const u8, words: Words) -> i32 {
    fail(become_path(text(name), words, around())) as i32
}
pub extern "C" fn execv(path: *const u8, words: Words) -> i32 {
    execve(path, words, around())
}
/// `rusage` begins the same; the times are all that is counted.
pub extern "C" fn getrusage(who: i32, to: *mut [u64; 18]) -> i32 {
    put(to, [0; 18]);
    told(sys!(98, who, to)) as i32
}
/// Darwin's numbers of limits, and Linux'.
fn limit(darwin: i32) -> Option<u32> {
    // One more says that it is asked as the standard has it.
    Some(match darwin & 0xff {
        n @ 0..=4 => n as u32,
        5 => 9,
        6 => 8,
        7 => 6,
        8 => 7,
        _ => return None,
    })
}
/// Without a limit is the highest bit less.
pub extern "C" fn getrlimit(which: i32, to: *mut [u64; 2]) -> i32 {
    let Some(linux) = limit(which) else { return fail(errno::EINVAL) as i32 };
    let mut both = [0u64; 2];
    let answer = sys!(97, linux, both.as_mut_ptr());
    if answer.is_ok() {
        put(to, both.map(|n| n.min(i64::MAX as u64)));
    }
    told(answer) as i32
}
pub extern "C" fn setrlimit(which: i32, from: *const [u64; 2]) -> i32 {
    let Some(linux) = limit(which) else { return fail(errno::EINVAL) as i32 };
    let both = get(from).map(|n| if n >= i64::MAX as u64 { u64::MAX } else { n });
    told(sys!(302, 0, linux, both.as_ptr(), 0)) as i32
}
