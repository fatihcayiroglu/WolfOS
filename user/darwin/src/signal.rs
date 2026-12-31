//! Signals: Darwin's numbers, sets and records for what Linux sends.

use core::{
    arch::naked_asm,
    fmt::Write,
    sync::atomic::{AtomicU32, AtomicUsize, Ordering::*},
};

use crate::{
    parts,
    raw::{get, put},
    sys::{fail, sys, told},
    thread,
};
use wolfos_macho::abi::{self, errno};

/// What a program wants done with each.
static HANDLERS: [AtomicUsize; 32] = [const { AtomicUsize::new(0) }; 32];

/// Linux' number: None for one it has not.
pub fn to_linux(darwin: i32) -> Option<u32> {
    if darwin == 0 { Some(0) } else { u32::try_from(darwin).ok().and_then(abi::signal_to_linux) }
}

/// `struct sigaction`: what to call, what to block meanwhile, how.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Action {
    handler: usize,
    mask: u32,
    flags: u32,
}
/// Linux' for its system call.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Own {
    handler: usize,
    flags: u64,
    back: usize,
    mask: u64,
}
/// Darwin's flag and Linux': on another stack, begin a call again, only once,
/// not for stopped children, do not block it, no dead children.
const FLAGS: [(u32, u64); 6] = [(1, 0x0800_0000), (2, 0x1000_0000), (4, 0x8000_0000), (8, 1), (0x10, 0x4000_0000), (0x20, 2)];
/// With what Linux knows about it.
const INFO: u32 = 0x40;
/// That it tells Linux how to come back.
const BACK: u64 = 0x0400_0000;

#[unsafe(naked)]
extern "C" fn come_back() -> ! {
    naked_asm!("mov eax, 15", "syscall", "ud2")
}

/// `siginfo_t`
#[repr(C)]
#[derive(Default)]
struct Info {
    signal: i32,
    errno: i32,
    code: i32,
    process: i32,
    person: u32,
    status: i32,
    at: u64,
    value: u64,
    band: i64,
    rest: [u64; 7],
}
/// `ucontext_t` with the registers behind it.
#[repr(C)]
struct Context {
    on_stack: i32,
    mask: u32,
    stack: [u64; 3],
    link: u64,
    size: u64,
    at: u64,
    trap: u16,
    processor: u16,
    error: u32,
    touched: u64,
    registers: [u64; 21],
}
/// Where in Linux' `ucontext_t` those of `registers` are, in their order: a, b,
/// c, d, di, si, bp, sp, 8 to 15, ip, flags.
const PLACES: [usize; 18] = [18, 16, 19, 17, 13, 14, 15, 20, 5, 6, 7, 8, 9, 10, 11, 12, 21, 22];

/// Linux calls this for all.
extern "C" fn arrived(linux: i32, about: *const u8, context: *mut u64) {
    let number = abi::signal_from_linux(linux as u32);
    if WATCHED[number as usize & 31].load(Relaxed) != 0 {
        CAME[number as usize & 31].fetch_add(1, Relaxed);
        crate::dispatch::ring();
    }
    let handler = HANDLERS[number as usize & 31].load(Relaxed);
    if handler < 2 {
        return;
    }
    let word = |at: usize| get(about.wrapping_add(at).cast::<i32>());
    let mut info = Info { signal: number as i32, errno: abi::errno(word(4)), code: word(8), ..Info::default() };
    if matches!(number, 4 | 5 | 8 | 10 | 11) {
        info.at = get(about.wrapping_add(16).cast());
    } else {
        (info.process, info.person) = (word(16), word(20) as u32);
        info.status = if number == 20 && info.code != 1 { abi::signal_from_linux(word(24) as u32) as i32 } else { word(24) };
    }
    let mut own = Context {
        on_stack: 0,
        mask: abi::set_from_linux(get(context.wrapping_add(37))),
        stack: [0; 3],
        link: 0,
        size: 184,
        at: 0,
        trap: get(context.wrapping_add(25)) as u16,
        processor: 0,
        error: get(context.wrapping_add(24)) as u32,
        touched: get(context.wrapping_add(27)),
        registers: [0; 21],
    };
    for (n, place) in PLACES.iter().enumerate() {
        own.registers[n] = get(context.wrapping_add(*place));
    }
    own.at = &raw const own.trap as u64;
    let errno = thread::me().errno.get();
    // SAFETY: the program said that this is what to call.
    let handler: extern "C" fn(i32, *const Info, *mut Context) = unsafe { core::mem::transmute(handler) };
    handler(number as i32, &info, &mut own);
    thread::me().errno.set(errno);
    for (n, place) in PLACES.iter().enumerate() {
        put(context.wrapping_add(*place), own.registers[n]);
    }
}

/// The faults of which it is told where they were, by Linux' numbers: of what was to be
/// run, of memory, of numbers, and where nothing is. Also of the end that a person asks for
/// with Ctrl+\, who may want to know what it is that takes so long.
const FAULTS: [u32; 5] = [3, 4, 7, 8, 11];
/// A line of text that needs no memory of the program's: whose fault it was is not known.
struct Line([u8; 200], usize);
impl Write for Line {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        for byte in text.bytes().take(self.0.len() - self.1) {
            self.0[self.1] = byte;
            self.1 += 1;
        }
        Ok(())
    }
}
fn say_where(what: &str, at: u64, more: core::fmt::Arguments) {
    let mut line = Line([0; 200], 0);
    let _ = match parts::at(at as usize) {
        Some(part) => {
            let name = part.path.rsplit(|&b| b == b'/').next().unwrap_or(b"").trim_ascii_end();
            write!(line, "mac: {what} {} + {:#x}{more}", name.split(|&b| b == 0).next().and_then(|name| core::str::from_utf8(name).ok()).unwrap_or("?"), at - part.base as u64)
        }
        None => write!(line, "mac: {what} {at:#x}{more}"),
    };
    // The end of the line is always there.
    line.1 = line.1.min(line.0.len() - 1);
    line.0[line.1] = b'\n';
    let _ = crate::sys::write(2, &line.0[..=line.1]);
}
/// Where something was called from.
pub fn say_from(at: u64) {
    say_where(" called from", at, format_args!(""));
}
/// A fault that nobody handles: say where it was and from where that was called. It then
/// comes again, and ends the program.
extern "C" fn fell(linux: i32, about: *const u8, context: *const u64) {
    let code: i32 = get(about.wrapping_add(8).cast());
    if code <= 0 || linux == 3 {
        // Somebody sent it: it is to end the program all the same.
        let _ = sys!(200, sys!(186).unwrap_or(0), linux);
        if linux != 3 {
            return;
        }
    }
    let of = |n: usize| get(context.wrapping_add(PLACES[n]));
    let (at, stack): (u64, u64) = (of(16), of(7));
    if linux == 3 {
        say_where("it was in", at, format_args!(""));
        return crate::unwind::who_called(&core::array::from_fn(|n| if n < 17 { of(n) } else { 0 })).into_iter().for_each(say_from);
    }
    say_where("fault in", at, format_args!(", at address {:#x}", get(about.wrapping_add(16).cast::<u64>())));
    let mut frame: u64 = of(6);
    let mut below = stack;
    for _ in 0..20 {
        // Each lies above the one before, and not far.
        if !frame.is_multiple_of(8) || frame < below || frame - below > 1 << 20 {
            break;
        }
        let from: u64 = get((frame as *const u64).wrapping_add(1));
        if from == 0 {
            break;
        }
        say_where(" called from", from, format_args!(""));
        (below, frame) = (frame + 16, get(frame as *const u64));
    }
}
fn watched() -> Own {
    // Only once, with what is known of it.
    Own { handler: fell as *const () as usize, flags: BACK | 4 | 0x8000_0000 | 0x0800_0000, back: come_back as *const () as usize, mask: 0 }
}
static OWN_STACK: AtomicUsize = AtomicUsize::new(0);
/// Faults are told of from now on.
pub fn watch() {
    // A stack of its own: a program that used up the other one is told of too.
    static mut ROOM: [u64; 2048] = [0; 2048];
    let room = [(&raw mut ROOM) as u64, 0, 16384];
    let _ = sys!(131, room.as_ptr(), 0);
    OWN_STACK.store((&raw mut ROOM) as usize, Relaxed);
    let own = watched();
    for linux in FAULTS {
        let _ = sys!(13, linux, &raw const own, 0, 8);
    }
}

/// How many sources of `dispatch` ask for a signal, and how often it came since they were told.
static WATCHED: [AtomicU32; 32] = [const { AtomicU32::new(0) }; 32];
static CAME: [AtomicU32; 32] = [const { AtomicU32::new(0) }; 32];
/// A signal that the program does not care for is told all the same from now on.
pub fn listen_for(number: i32) -> bool {
    if to_linux(number).is_none_or(|n| n == 0) {
        return false;
    }
    WATCHED[number as usize].fetch_add(1, Relaxed);
    if HANDLERS[number as usize].load(Relaxed) == 1 {
        signal(number, 1);
    }
    true
}
pub fn ignore(number: i32) {
    WATCHED[number as usize].fetch_sub(1, Relaxed);
}
pub fn came(mut what: impl FnMut(i32, u32)) {
    for (number, count) in CAME.iter().enumerate() {
        let count = count.swap(0, Relaxed);
        if count != 0 {
            what(number as i32, count);
        }
    }
}

pub extern "C" fn sigaction(number: i32, new: *const Action, old: *mut Action) -> i32 {
    let Some(linux) = to_linux(number).filter(|&n| n != 0) else { return fail(errno::EINVAL) as i32 };
    let place = &HANDLERS[number as usize];
    let was = place.load(Relaxed);
    let mut before = Own::default();
    if new.is_null() {
        if let Err(errno) = sys!(13, linux, 0, &raw mut before, 8) {
            return fail(errno) as i32;
        }
    } else {
        let action = get(new);
        let own = if action.handler == 0 && FAULTS.contains(&linux) { watched() } else { Own {
            handler: if action.handler == 0 || action.handler == 1 && WATCHED[number as usize].load(Relaxed) == 0 { action.handler } else { arrived as *const () as usize },
            flags: FLAGS.iter().filter(|f| action.flags & f.0 != 0).fold(BACK | 4, |all, f| all | f.1),
            back: come_back as *const () as usize,
            mask: abi::set_to_linux(action.mask),
        } };
        // It may come at once; the old one is to be called no longer then.
        place.store(action.handler, Relaxed);
        if let Err(errno) = sys!(13, linux, &raw const own, &raw mut before, 8) {
            place.store(was, Relaxed);
            return fail(errno) as i32;
        }
    }
    if !old.is_null() {
        if before.handler == fell as *const () as usize {
            before = Own::default();
        }
        let handler = if before.handler < 2 { before.handler } else { was };
        let flags = FLAGS.iter().filter(|f| before.flags & f.1 != 0).fold(0, |all, f| all | f.0);
        put(old, Action { handler, mask: abi::set_from_linux(before.mask), flags: if handler < 2 { flags } else { flags | INFO } });
    }
    0
}
/// It stays set, and calls go on: as BSD has it.
pub extern "C" fn signal(number: i32, handler: usize) -> usize {
    let mut old = Action { handler: 0, mask: 0, flags: 0 };
    if sigaction(number, &Action { handler, mask: 0, flags: 2 }, &mut old) != 0 { usize::MAX } else { old.handler }
}
pub extern "C" fn sigemptyset(set: *mut u32) -> i32 {
    put(set, 0);
    0
}
pub extern "C" fn sigfillset(set: *mut u32) -> i32 {
    put(set, u32::MAX);
    0
}
fn bit(number: i32) -> Option<u32> {
    (1..32).contains(&number).then(|| 1 << (number - 1))
}
pub extern "C" fn sigaddset(set: *mut u32, number: i32) -> i32 {
    let Some(bit) = bit(number) else { return fail(errno::EINVAL) as i32 };
    put(set, get(set) | bit);
    0
}
pub extern "C" fn sigdelset(set: *mut u32, number: i32) -> i32 {
    let Some(bit) = bit(number) else { return fail(errno::EINVAL) as i32 };
    put(set, get(set) & !bit);
    0
}
pub extern "C" fn sigismember(set: *const u32, number: i32) -> i32 {
    let Some(bit) = bit(number) else { return fail(errno::EINVAL) as i32 };
    i32::from(get(set) & bit != 0)
}
/// `how`: 1 block these too, 2 no longer, 3 these alone; Linux begins with 0.
pub fn change_mask(how: i32, set: *const u32, old: *mut u32) -> Result<(), i32> {
    let linux = if set.is_null() { 0 } else { abi::set_to_linux(get(set)) };
    let mut before = 0u64;
    let from = if set.is_null() { core::ptr::null() } else { &raw const linux };
    sys!(14, if set.is_null() { 0 } else { how - 1 }, from, &raw mut before, 8)?;
    crate::raw::maybe(old, abi::set_from_linux(before));
    Ok(())
}
pub extern "C" fn sigprocmask(how: i32, set: *const u32, old: *mut u32) -> i32 {
    change_mask(how, set, old).map_or_else(|errno| fail(errno) as i32, |()| 0)
}
pub extern "C" fn pthread_sigmask(how: i32, set: *const u32, old: *mut u32) -> i32 {
    change_mask(how, set, old).err().unwrap_or(0)
}
pub extern "C" fn sigpending(set: *mut u32) -> i32 {
    let mut linux = 0u64;
    let answer = sys!(127, &raw mut linux, 8);
    put(set, abi::set_from_linux(linux));
    told(answer) as i32
}
pub extern "C" fn sigsuspend(set: *const u32) -> i32 {
    let linux = abi::set_to_linux(get(set));
    told(sys!(130, &raw const linux, 8)) as i32
}
/// Until a signal comes that is let through already.
pub extern "C" fn pause() -> i32 {
    let mut now = 0u64;
    let _ = sys!(14, 0, 0, &raw mut now, 8);
    told(sys!(130, &raw const now, 8)) as i32
}
pub fn block_all() {
    let all = u64::MAX;
    let _ = sys!(14, 2, &raw const all, 0, 8);
}

/// `stack_t`: its size comes second, and that there is none is 4.
pub extern "C" fn sigaltstack(new: *const [u64; 3], old: *mut [u64; 3]) -> i32 {
    let mut before = [0u64; 3];
    let given = (!new.is_null()).then(|| {
        let [at, size, flags] = get(new);
        [at, if flags as u32 & 4 != 0 { 2 } else { 0 }, size]
    });
    let answer = sys!(131, given.as_ref().map_or(core::ptr::null(), |g| g.as_ptr()), before.as_mut_ptr());
    if before[0] as usize == OWN_STACK.load(Relaxed) {
        // The program has none.
        before = [0, 2, 0];
    }
    if answer.is_ok() && !old.is_null() {
        let flags = before[1] as u32;
        put(old, [before[0], before[2], u64::from(flags & 1) | if flags & 2 != 0 { 4 } else { 0 }]);
    }
    told(answer) as i32
}
pub extern "C" fn kill(process: i32, number: i32) -> i32 {
    match to_linux(number) {
        Some(linux) => told(sys!(62, process, linux)) as i32,
        None => fail(errno::EINVAL) as i32,
    }
}
pub extern "C" fn killpg(group: i32, number: i32) -> i32 {
    if group < 0 { fail(errno::EINVAL) as i32 } else { kill(-group, number) }
}
/// To the thread that says it.
pub extern "C" fn raise(number: i32) -> i32 {
    match to_linux(number) {
        Some(linux) => told(sys!(234, sys!(39).unwrap_or(0), thread::me().number(), linux)) as i32,
        None => fail(errno::EINVAL) as i32,
    }
}
