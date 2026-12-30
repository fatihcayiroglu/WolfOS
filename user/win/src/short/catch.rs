//! What `catch.rs` is for 64-bit code, for 32-bit code (ADR-0545). A function
//! keeps the state it is in on the stack, behind its part of the chain, and
//! every piece of it uses the function's own frame.

use alloc::vec::Vec;
use core::mem::transmute;

use crate::Word;
use crate::cxx::{CODE, copy, end, gave_up, object, told as said};
use crate::fault::{self, Context, LEAVING, Record};
use crate::global::Global;
use crate::raw::{get, put};
use crate::{load, thread};
use wolfos_winpe::cxx::{self, Action, CXX_ONLY, EMPTY, Function};

/// A `catch` that runs.
pub struct Running {
    pub thread: u32,
    /// What it caught.
    pub record: Record,
    /// Somewhere on the stack between it and its function's part of the chain.
    place: Word,
    /// That part, and where the function had its stack: a `catch` that has a
    /// `try` in it writes its own there.
    frame: Word,
    stack: Word,
    /// The first and the last state the function has while this runs.
    states: [i32; 2],
    /// Another exception has left it.
    pub over: bool,
}
pub struct Cxx {
    pub running: Vec<Running>,
    /// Threads with something thrown that nobody has caught yet.
    pub flying: Vec<u32>,
}
pub static CXX: Global<Cxx> = Global::new(Cxx { running: Vec::new(), flying: Vec::new() });
/// What this thread caught last.
pub fn latest(me: u32) -> Option<Record> {
    CXX.get().running.iter().rev().find(|r| r.thread == me && !r.over).map(|r| r.record)
}

/// A function's part of the chain, and what its compiler keeps around it: the
/// stack before it; behind it the state, and then EBP is there.
fn stack_of(frame: Word) -> *mut Word {
    (frame - 4) as *mut Word
}
fn state_of(frame: Word) -> *mut i32 {
    (frame + 8) as *mut i32
}
fn ebp_of(frame: Word) -> Word {
    frame + 12
}

/// End what is alive in the function, down to the state `target`.
fn unwind(function: &Function, base: Word, frame: Word, target: i32) {
    loop {
        let state = get(state_of(frame));
        if state <= target {
            return;
        }
        let Some(s) = function.states.get(state as usize) else { gave_up("a function is in a state that it does not have") };
        // Whoever comes here again must not end it twice.
        put(state_of(frame), s.to);
        if let Action::Piece(at) = s.action {
            // SAFETY: a piece of the function whose frame this is.
            unsafe { fault::piece(base + at, ebp_of(frame)) };
        }
    }
}

/// `__CxxFrameHandler3`, with the tables that the function's own handler had
/// in EAX.
pub extern "C" fn handler(record: *mut Record, frame: Word, context: *mut Context, tables: Word) -> i32 {
    let Some((base, image, _)) = load::image_at(tables) else { return 1 };
    let Some(function) = cxx::read_short(image, tables - base, base) else { gave_up("a function's exception tables are damaged") };
    // SAFETY: `fault`'s arguments for a handler.
    let told = unsafe { &mut *record };
    if function.cxx_only && ![CODE, fault::UNWIND].contains(&told.code) {
        return 1;
    }
    if told.flags & LEAVING != 0 {
        unwind(&function, base, frame, EMPTY);
        return 1;
    }
    let thrown = object(told).and_then(|(thing, about)| {
        let (its_base, its_image, _) = load::image_at(about)?;
        Some((thing, its_base, its_image, said(its_base, its_image, about)?))
    });
    // The first that takes it, with its block's first and last states.
    let taker = function.open_short(get(state_of(frame))).find_map(|block| {
        let block = &function.tries[block];
        block.catches.iter().find_map(|catch| {
            let wanted = if catch.kind == 0 { &[][..] } else { cxx::name(image, catch.kind) };
            if wanted.is_empty() {
                if catch.how & CXX_ONLY != 0 && thrown.is_none() {
                    return None;
                }
            } else {
                let (thing, its_base, its_image, (how, _, kinds)) = thrown.as_ref()?;
                let kind = kinds.iter().find(|k| cxx::name(its_image, k.kind) == wanted && cxx::takes(catch, *how, k))?;
                if catch.object != 0 {
                    copy(ebp_of(frame).wrapping_add_signed(catch.object), *thing, *its_base, kind, catch);
                }
            }
            Some((block.low, [block.high + 1, block.catch_high], catch.at))
        })
    });
    if let Some((low, states, run)) = taker {
        fault::leave(frame, record, context);
        // Of this function's own, those that this one is not in.
        leave_those(told, |r| r.frame == frame && !(r.states[0]..=r.states[1]).contains(&low));
        unwind(&function, base, frame, low - 1);
        put(state_of(frame), states[0]);
        // This is never come back to: nothing here may be left to be freed.
        drop((thrown, function));
        let next = caught(record, frame, states, base + run);
        // SAFETY: the `catch` said where its function goes on.
        unsafe { fault::go_into(next, ebp_of(frame), get(stack_of(frame))) }
    }
    if function.closed && thrown.is_some() {
        gave_up("an exception was to leave a function that lets none out");
    }
    1
}

/// Run a `catch`: where its function goes on.
fn caught(record: *const Record, frame: Word, states: [i32; 2], run: Word) -> Word {
    let me = thread::id();
    let record = get(record);
    let place = &raw const record as Word;
    let stack = get(stack_of(frame));
    {
        let mut all = CXX.get();
        if let Some(at) = all.flying.iter().position(|&t| t == me) {
            all.flying.remove(at);
        }
        all.running.push(Running { thread: me, record, place, frame, stack, states, over: false });
    }
    // SAFETY: a piece of the function whose frame this is.
    let next = unsafe { fault::piece(run, ebp_of(frame)) };
    CXX.get().running.retain(|r| r.thread != me || r.place != place);
    put(stack_of(frame), stack);
    end(&record, 0);
    next
}

/// Functions whose parts of the chain are before `end` are being left for `going`:
/// with them each `catch` of theirs that ran, and what it had caught.
pub fn leave(end: Word, going: &Record) {
    leave_those(going, |r| r.frame < end);
}
fn leave_those(going: &Record, those: impl Fn(&Running) -> bool) {
    let me = thread::id();
    let flying = object(going).map_or(0, |o| o.0);
    loop {
        let left = CXX.get().running.iter_mut().rev().find(|r| r.thread == me && !r.over && those(r)).map(|r| {
            r.over = true;
            (r.record, r.frame, r.stack)
        });
        let Some((record, frame, stack)) = left else { break };
        put(stack_of(frame), stack);
        end(&record, flying);
    }
    CXX.get().running.retain(|r| r.thread != me || !r.over);
}
/// The frame itself has been told.
pub fn left(_frame: Word) {}

/// Have an object made at `to` that is as the one at `from`.
pub fn copied(make: Word, to: Word, from: Word, whole: bool) {
    // SAFETY: the program's tables say that this is what the function is. Who
    // is called takes its own arguments off the stack.
    unsafe {
        if whole {
            transmute::<Word, extern "thiscall" fn(Word, Word, u32)>(make)(to, from, 1);
        } else {
            transmute::<Word, extern "thiscall" fn(Word, Word)>(make)(to, from);
        }
    }
}
/// Have the object ended.
pub fn ended(by: Word, thing: Word) {
    // SAFETY: as above.
    unsafe { transmute::<Word, extern "thiscall" fn(Word)>(by)(thing) }
}
