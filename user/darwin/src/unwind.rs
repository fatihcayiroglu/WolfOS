//! The way back through a program's functions when something is thrown: first
//! up to one that takes it, then again, and each on the way cleans up.
//!
//! It goes through the program's functions and through this library's own, which
//! have nobody who would take it and clean nothing up: what is thrown out of
//! what this library called, a button's action for one, leaves behind what the
//! library had made until then.

use core::{
    arch::naked_asm,
    ptr::null,
    sync::atomic::{AtomicPtr, Ordering::*},
};

use crate::{
    memory::malloc,
    parts::{dladdr, tables},
    raw,
};
use wolfos_macho::unwind::{self, Function, RBP, RBX, RIP, RSP, Registers};

const FOREIGN: i32 = 1;
const FATAL: i32 = 3;
const NORMAL_STOP: i32 = 4;
const END_OF_STACK: i32 = 5;
pub const FOUND: i32 = 6;
pub const INSTALL: i32 = 7;
pub const CONTINUE: i32 = 8;
/// What a function is asked for.
pub const SEARCH: i32 = 1;
pub const CLEAN: i32 = 2;
pub const HANDLER: i32 = 4;

/// What is thrown: whose it is, how it is given back.
#[repr(C, align(16))]
pub struct Thrown {
    pub class: u64,
    pub end: Option<extern "C" fn(i32, *mut Thrown)>,
    /// Which frame takes it, by where its stack is.
    frame: [u64; 2],
}
type Personality = extern "C" fn(i32, i32, u64, *mut Thrown, *mut Context) -> i32;

/// Where on the way it is.
pub struct Context {
    r: Registers,
    function: Function,
}
impl Context {
    pub fn function(&self) -> &Function {
        &self.function
    }
    /// The call something is thrown through.
    pub fn at(&self) -> u64 {
        self.r[RIP] - 1
    }
    /// To go on at `at`, which is told what was thrown and which one takes it.
    pub fn land(&mut self, at: u64, thrown: *mut Thrown, which: i64) {
        (self.r[0], self.r[1], self.r[RIP]) = (thrown as u64, which as u64, at);
    }
}

struct Own;
impl unwind::Memory for Own {
    fn bytes<const N: usize>(&self, at: u64) -> Option<[u8; N]> {
        // The first page is nobody's.
        (4096..1 << 47).contains(&at).then(|| raw::get(at as *const [u8; N]))
    }
}

/// What a function finds of its caller's in the registers, and where that goes
/// on. [`from_caller`] has put it there.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Caller {
    saved: [u64; 4],
    rbx: u64,
    rbp: u64,
    rip: u64,
}
fn registers(caller: *const Caller) -> Registers {
    let c = raw::get(caller);
    let mut r = [0; 17];
    (r[RBX], r[RBP], r[RIP], r[RSP]) = (c.rbx, c.rbp, c.rip, caller.wrapping_add(1) as u64);
    for n in 0..4 {
        r[15 - n] = c.saved[n];
    }
    r
}

/// A function the program calls that may throw: `$what` gets one more word, in
/// the register behind its own, which is its [`Caller`].
macro_rules! from_caller {
    ($($name:ident $register:ident $what:path;)*) => {$(
        #[unsafe(naked)]
        pub extern "C" fn $name() {
            core::arch::naked_asm!(
                "push rbp", "push rbx", "push r12", "push r13", "push r14", "push r15", "sub rsp, 8",
                concat!("lea ", stringify!($register), ", [rsp + 8]"), "call {what}", "add rsp, 56", "ret", what = sym $what
            )
        }
    )*};
}
pub(crate) use from_caller;

from_caller! {
    raise rsi raise_from;
    resume rsi resume_from;
    backtrace rdx backtrace_from;
    calls rdx calls_from;
}

/// The function `r` goes on in, if anything is known of it.
fn context(r: Registers) -> Option<Context> {
    let at = r[RIP].checked_sub(1)?;
    let function = unwind::find(&Own, tables(at), at)?;
    Some(Context { r, function })
}
fn up(context: &Context) -> Option<Context> {
    let r = unwind::step(&Own, tables(context.at()), &context.function, &context.r)?;
    // The stack only grows the other way.
    if r[RSP] > context.r[RSP] { self::context(r) } else { None }
}
fn ask(context: &mut Context, actions: i32, thrown: *mut Thrown) -> i32 {
    if context.function.personality == 0 {
        return CONTINUE;
    }
    // SAFETY: the program says that this is whom to ask.
    let personality: Personality = unsafe { core::mem::transmute(context.function.personality) };
    personality(1, actions, thrown_at(thrown).class, thrown, context)
}
fn thrown_at<'a>(at: *mut Thrown) -> &'a mut Thrown {
    // SAFETY: the program made it, and nothing else uses it on the way.
    unsafe { &mut *at }
}

/// Where that was thrown which nobody takes: what threw it does not go on.
static NOBODYS: AtomicPtr<Caller> = AtomicPtr::new(core::ptr::null_mut());
/// What had called what when it was thrown, the last one first.
pub fn who_threw() -> alloc::vec::Vec<u64> {
    let caller = NOBODYS.load(Acquire);
    let mut all = alloc::vec::Vec::new();
    if caller.is_null() {
        return all;
    }
    let begin = registers(caller);
    all.push(begin[RIP]);
    all.extend(who_called(&begin));
    all
}
pub fn who_called(begin: &Registers) -> alloc::vec::Vec<u64> {
    let mut all = alloc::vec::Vec::new();
    let mut now = context(*begin);
    while let Some(here) = now.filter(|_| all.len() < 24) {
        // Also where it is not known how that goes on.
        all.extend(unwind::step(&Own, tables(here.at()), &here.function, &here.r).map(|r| r[RIP]).filter(|&at| at != 0));
        now = up(&here);
    }
    all
}

/// Only comes back if nobody takes it: why.
pub extern "C" fn raise_from(thrown: *mut Thrown, caller: *const Caller) -> i32 {
    let begin = registers(caller);
    let mut now = context(begin);
    loop {
        let Some(mut here) = now else {
            NOBODYS.store(caller.cast_mut(), Release);
            return END_OF_STACK;
        };
        match ask(&mut here, SEARCH, thrown) {
            FOUND => {
                thrown_at(thrown).frame = [0, here.r[RSP]];
                return clean(begin, thrown);
            }
            CONTINUE => now = up(&here),
            _ => return FATAL,
        }
    }
}
/// Up to the frame that takes it; each before cleans up and comes back by
/// `resume`.
fn clean(begin: Registers, thrown: *mut Thrown) -> i32 {
    let until = thrown_at(thrown).frame[1];
    let mut now = context(begin);
    loop {
        let Some(mut here) = now else { return END_OF_STACK };
        let last = here.r[RSP] == until;
        match ask(&mut here, if last { CLEAN | HANDLER } else { CLEAN }, thrown) {
            INSTALL => install(&here.r),
            // It said that it would.
            CONTINUE if last => return 2,
            CONTINUE => now = up(&here),
            _ => return 2,
        }
    }
}
extern "C" fn resume_from(thrown: *mut Thrown, caller: *const Caller) -> ! {
    clean(registers(caller), thrown);
    crate::say("the program goes on with a way back that has no end");
    crate::process::abort()
}

#[unsafe(naked)]
extern "C" fn install(r: &Registers) -> ! {
    naked_asm!(
        "mov rax, [rdi]", "mov rdx, [rdi + 8]", "mov rbx, [rdi + 24]", "mov rbp, [rdi + 48]", "mov rsp, [rdi + 56]", "mov r12, [rdi + 96]",
        "mov r13, [rdi + 104]", "mov r14, [rdi + 112]", "mov r15, [rdi + 120]", "mov rcx, [rdi + 128]", "jmp rcx"
    )
}

extern "C" fn backtrace_from(what: extern "C" fn(*const Context, *mut u8) -> i32, with: *mut u8, caller: *const Caller) -> i32 {
    let mut now = context(registers(caller));
    while let Some(here) = now {
        if what(&here, with) != 0 {
            return NORMAL_STOP - 1;
        }
        now = up(&here);
    }
    END_OF_STACK
}

/// `backtrace`: where each function that is not done yet goes on.
extern "C" fn calls_from(to: *mut usize, most: i32, caller: *const Caller) -> i32 {
    let mut now = context(registers(caller));
    let mut count = 0;
    while let Some(here) = now.filter(|_| count < most) {
        raw::put(to.wrapping_add(count as usize), here.r[RIP] as usize);
        count += 1;
        now = up(&here);
    }
    count
}
/// A text for each: whose code it is, and how far in that.
pub extern "C" fn calls_shown(all: *const usize, count: i32) -> *mut *const u8 {
    let lines: alloc::vec::Vec<alloc::string::String> = (0..count.max(0) as usize).map(|n| {
        let at = raw::get(all.wrapping_add(n));
        let mut about = [core::ptr::null::<u8>(); 4];
        let (name, base): (alloc::string::String, usize) = if dladdr(at, &mut about) == 0 { ("???".into(), at) } else {
            (alloc::string::String::from_utf8_lossy(raw::text(about[0])).rsplit('/').next().unwrap_or("").into(), about[1] as usize)
        };
        alloc::format!("{n:<3} {name:<35} {at:#018x} {base:#x} + {}", at - base)
    }).collect();
    // One room for all, which the program gives back.
    let table = lines.len() * 8;
    let room = malloc(table + lines.iter().map(|line| line.len() + 1).sum::<usize>());
    if room.is_null() {
        return room.cast();
    }
    let mut to = room.wrapping_add(table);
    for (n, line) in lines.iter().enumerate() {
        raw::put(room.cast::<*const u8>().wrapping_add(n), to.cast_const());
        raw::room(to, line.len()).copy_from_slice(line.as_bytes());
        raw::put(to.wrapping_add(line.len()), 0u8);
        to = to.wrapping_add(line.len() + 1);
    }
    room.cast()
}
pub extern "C" fn delete(thrown: *mut Thrown) {
    if let Some(end) = thrown_at(thrown).end {
        end(FOREIGN, thrown);
    }
}

// What a function that is asked may ask in turn.
pub extern "C" fn get(context: &Context, register: i32) -> u64 {
    context.r.get(register as usize).copied().unwrap_or(0)
}
pub extern "C" fn set(context: &mut Context, register: i32, value: u64) {
    if let Some(at) = context.r.get_mut(register as usize) {
        *at = value;
    }
}
pub extern "C" fn get_ip(context: &Context) -> u64 {
    context.r[RIP]
}
/// Also whether the address is the one that failed, and not behind a call.
pub extern "C" fn get_ip_info(context: &Context, before: *mut i32) -> u64 {
    raw::maybe(before, 0);
    context.r[RIP]
}
pub extern "C" fn set_ip(context: &mut Context, at: u64) {
    context.r[RIP] = at;
}
pub extern "C" fn get_stack(context: &Context) -> u64 {
    context.r[RSP]
}
pub extern "C" fn get_start(context: &Context) -> u64 {
    context.function.start
}
pub extern "C" fn get_language(context: &Context) -> u64 {
    context.function.language
}
/// The addresses that are distances from these are not on a Mac.
pub extern "C" fn no_base(_: &Context) -> u64 {
    0
}
pub extern "C" fn enclosing(at: u64) -> *const u8 {
    unwind::find(&Own, tables(at), at).map_or(null(), |f| f.start as *const u8)
}
/// The table of the function with `context`, read for where it is.
pub fn landing(context: &Context) -> Option<Option<unwind::Landing>> {
    unwind::landing(&Own, context.function.start, context.function.language, context.at())
}
