//! Which `catch` takes an exception, and how it runs (ADR-0520). `cxx.rs` has
//! what does not depend on the machine.
//!
//! A `catch` runs below the stack of what threw, whose object it uses. Its
//! function's frame is still there above it: whoever walks up from a `catch`
//! goes on there (`fault::unwind_to`).

use alloc::vec::Vec;
use core::mem::transmute;

use crate::Word;
use crate::cxx::{CODE, copy, end, gave_up, object, told as said};
use crate::fault::{self, CONSOLIDATE, Context, Dispatcher, LEAVING, LONG_JUMP, Record, TARGET_UNWIND};
use crate::global::Global;
use crate::raw::get;
use crate::{load, thread};
use wolfos_winpe::cxx::{self, Action, CXX_ONLY};

/// A `catch` that runs.
pub struct Running {
    pub thread: u32,
    /// What it caught.
    pub record: Record,
    /// Somewhere on the stack between it and the frame of its function.
    place: Word,
    /// That frame, which block it belongs to, and the state it was left in.
    frame: Word,
    block: usize,
    state: i32,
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

pub extern "win64" fn handler(record: *mut Record, frame: Word, context: *mut Context, told: *mut Dispatcher) -> i32 {
    // SAFETY: `fault`'s arguments for a handler.
    unsafe { handle(&mut *record, frame, &*context, &*told, false) }
}
/// `__CxxFrameHandler4`: the tables are packed.
pub extern "win64" fn handler_packed(record: *mut Record, frame: Word, context: *mut Context, told: *mut Dispatcher) -> i32 {
    // SAFETY: as above.
    unsafe { handle(&mut *record, frame, &*context, &*told, true) }
}

fn handle(record: &mut Record, frame: Word, context: &Context, told: &Dispatcher, packed: bool) -> i32 {
    let Some((base, image, _)) = load::image_at(told.pc) else { return 1 };
    let begin: u32 = get(told.function as *const u32);
    let tables: u32 = get(told.data as *const u32);
    let read = if packed { cxx::read_packed(image, tables, begin) } else { cxx::read(image, tables) };
    let Some(function) = read else { gave_up("a function's exception tables are damaged") };
    if function.cxx_only && ![CODE, CONSOLIDATE, LONG_JUMP].contains(&record.code) {
        return 1;
    }
    // The frame that the function's pieces share.
    let own = function.frame_in(begin).map_or(frame, |at| get((frame + Word::from(at)) as *const Word));
    let me = thread::id();
    let left = CXX.get().running.iter().rev().find(|r| r.thread == me && r.frame == frame).map(|r| (r.block, r.state));
    let state = left.map_or_else(|| function.state((told.pc - base) as u32), |l| l.1);

    if record.flags & LEAVING != 0 {
        let here = record.flags & TARGET_UNWIND != 0 && record.code == CONSOLIDATE && record.information[0] == caught as *const () as Word;
        let target = if here { record.information[3] as i32 } else { function.floor(state) };
        for action in function.leave(state, target) {
            let end = |at: u32, with: Word| {
                // SAFETY: the function's table says what ends the object, and
                // that both kinds take one address: a piece its frame, as the
                // second argument.
                let end: extern "win64" fn(Word, Word) = unsafe { transmute(base + Word::from(at)) };
                end(with, own);
            };
            match action {
                Action::Nothing => {}
                Action::Piece(at) => end(at, 0),
                Action::Object(at, object) => end(at, own + Word::from(object)),
                Action::Pointer(at, object) => end(at, get((own + Word::from(object)) as *const Word)),
            }
        }
        return 1;
    }

    let thrown = object(record).and_then(|(thing, about)| {
        let (its_base, its_image, _) = load::image_at(about)?;
        Some((thing, its_base, its_image, said(its_base, its_image, about)?))
    });
    for block in function.open(state, left.map(|l| l.0)) {
        for catch in &function.tries[block].catches {
            let wanted = if catch.kind == 0 { &[][..] } else { cxx::name(image, catch.kind) };
            if wanted.is_empty() {
                if catch.how & CXX_ONLY != 0 && thrown.is_none() {
                    continue;
                }
            } else {
                let Some((thing, its_base, its_image, (how, _, kinds))) = &thrown else { continue };
                let Some(kind) = kinds.iter().find(|k| cxx::name(its_image, k.kind) == wanted && cxx::takes(catch, *how, k)) else { continue };
                if catch.object != 0 {
                    copy(own.wrapping_add_signed(catch.object.into()), *thing, *its_base, kind, catch);
                }
            }
            let mut information = [0; 15];
            information[..7].copy_from_slice(&[
                caught as *const () as Word,
                &raw const *record as Word,
                own,
                function.tries[block].low as Word,
                base + Word::from(catch.at),
                frame,
                block as Word,
            ]);
            for (to, next) in information[8..10].iter_mut().zip(&catch.next) {
                *to = base + Word::from(*next);
            }
            let mut going = Record { code: CONSOLIDATE, flags: 1, next: 0, address: context.rip, count: 15, gap: 0, information };
            fault::unwind_to(*context, frame, 0, &mut going, 0);
        }
    }
    if function.closed && thrown.is_some() {
        gave_up("an exception was to leave a function that lets none out");
    }
    1
}

/// The stack up to `sp` is being left for `going`: with it each `catch` that
/// ran there, and what it had caught.
pub fn leave(sp: Word, going: &Record) {
    let me = thread::id();
    let ours = going.code == CONSOLIDATE && going.information[0] == caught as *const () as Word;
    // SAFETY: `handle`'s record, on the stack until the `catch` has run.
    let flying = if ours { object(unsafe { &*(going.information[1] as *const Record) }).map_or(0, |o| o.0) } else { 0 };
    loop {
        let left = CXX.get().running.iter_mut().rev().find(|r| r.thread == me && !r.over && r.place < sp).map(|r| {
            r.over = true;
            r.record
        });
        let Some(record) = left else { break };
        end(&record, flying);
    }
}
/// The frame itself has been told.
pub fn left(frame: Word) {
    let me = thread::id();
    CXX.get().running.retain(|r| r.thread != me || r.frame != frame);
}

/// Every frame up to the `catch`'s is left: run it. Where to go on.
extern "win64" fn caught(going: *const Record) -> Word {
    let me = thread::id();
    let place = &raw const going as Word;
    // SAFETY: `handle`'s record, and in it the one of what was thrown.
    let (going, record) = unsafe { (*going, *((*going).information[1] as *const Record)) };
    let [_, _, own, state, run, frame, block, _, next @ ..] = going.information;
    {
        let mut all = CXX.get();
        if let Some(at) = all.flying.iter().position(|&t| t == me) {
            all.flying.remove(at);
        }
        all.running.push(Running { thread: me, record, place, frame, block: block as usize, state: state as i32, over: false });
    }
    // SAFETY: a piece of the program, called as its compiler has it.
    let run: extern "win64" fn(Word, Word) -> Word = unsafe { transmute(run) };
    let answer = run(0, own);
    CXX.get().running.retain(|r| r.thread != me || r.place != place);
    end(&record, 0);
    if next[0] == 0 { answer } else { next[usize::from(answer != 0)] }
}

/// Have an object made at `to` that is as the one at `from`.
pub fn copied(make: Word, to: Word, from: Word, whole: bool) {
    // SAFETY: the program's tables say that this is what the function is.
    let make: extern "win64" fn(Word, Word, u32) = unsafe { transmute(make) };
    make(to, from, whole.into());
}
/// Have the object ended.
pub fn ended(by: Word, thing: Word) {
    // SAFETY: as above.
    let end: extern "win64" fn(Word) = unsafe { transmute(by) };
    end(thing);
}
