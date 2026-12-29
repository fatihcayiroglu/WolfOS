//! C++'s exceptions (ADR-0520): `throw`, `catch`, and the objects that are
//! ended on the way. What a function's tables say is `wolfos_winpe::cxx`'s;
//! the walk up the stack is `fault`'s.
//!
//! A `catch` runs below the stack of what threw, whose object it uses. Its
//! function's frame is still there above it: whoever walks up from a `catch`
//! goes on there (`fault::unwind_to`).

use alloc::vec::Vec;
use core::mem::transmute;

use crate::fault::{self, CONSOLIDATE, Context, Dispatcher, LEAVING, LONG_JUMP, Record, TARGET_UNWIND};
use crate::global::Global;
use crate::raw::{bytes, get, put, room};
use crate::{crt, load, thread};
use wolfos_winpe::cxx::{self, Action, CXX_ONLY, Catch, Kind, REFERENCE, SIMPLE, VIRTUAL};

/// "msc" and a bit of its own.
const CODE: u32 = 0xe06d_7363;
const MAGIC: u64 = 0x1993_0520;

/// A `catch` that runs.
struct Running {
    thread: u32,
    /// What it caught.
    record: Record,
    /// Somewhere on the stack between it and the frame of its function.
    place: u64,
    /// That frame, which block it belongs to, and the state it was left in.
    frame: u64,
    block: usize,
    state: i32,
    /// Another exception has left it.
    over: bool,
}
struct Cxx {
    running: Vec<Running>,
    /// Threads with something thrown that nobody has caught yet.
    flying: Vec<u32>,
}
static CXX: Global<Cxx> = Global::new(Cxx { running: Vec::new(), flying: Vec::new() });

/// The object that was thrown, and what is said of it; None: no C++ exception.
fn object(record: &Record) -> Option<(u64, u64)> {
    let ours = record.code == CODE && record.count >= 4 && (MAGIC..MAGIC + 3).contains(&(record.information[0] & 0x1fff_ffff));
    ours.then_some((record.information[1], record.information[2]))
}

/// `throw`; without anything, what this thread caught last again.
pub extern "C" fn throw(context: *mut Context) -> ! {
    // SAFETY: on this stack, written by `win_throw`.
    let (thing, about, address) = unsafe { (&*context).thrown() };
    let me = thread::id();
    let mut record = Record { code: CODE, flags: 1, next: 0, address, count: 4, gap: 0, information: [0; 15] };
    if about != 0 {
        let base = load::image_at(about).map_or(0, |(base, ..)| base);
        record.information[..4].copy_from_slice(&[MAGIC, thing, about, base]);
    } else {
        let again = CXX.get().running.iter().rev().find(|r| r.thread == me && !r.over).map(|r| r.record);
        let Some(again) = again else { gave_up("nothing is there to be thrown again") };
        record = Record { address, flags: again.flags | 1, next: 0, ..again };
    }
    CXX.get().flying.push(me);
    fault::dispatch(context, &mut record)
}
fn gave_up(why: &str) -> ! {
    wolfos::println!("win: {why}");
    crt::abort();
    unreachable!()
}
/// The name of the type that was thrown, for who reads why a program ended.
pub fn name(record: &Record) -> Option<&'static str> {
    let (_, about) = object(record)?;
    let (base, image, _) = load::image_at(about)?;
    let (.., kinds) = cxx::thrown(image, (about - base) as u32)?;
    core::str::from_utf8(cxx::name(image, kinds.first()?.kind)).ok()
}

pub extern "win64" fn handler(record: *mut Record, frame: u64, context: *mut Context, told: *mut Dispatcher) -> i32 {
    // SAFETY: `fault`'s arguments for a handler.
    unsafe { handle(&mut *record, frame, &*context, &*told, false) }
}
/// `__CxxFrameHandler4`: the tables are packed.
pub extern "win64" fn handler_packed(record: *mut Record, frame: u64, context: *mut Context, told: *mut Dispatcher) -> i32 {
    // SAFETY: as above.
    unsafe { handle(&mut *record, frame, &*context, &*told, true) }
}

fn handle(record: &mut Record, frame: u64, context: &Context, told: &Dispatcher, packed: bool) -> i32 {
    let Some((base, image, _)) = load::image_at(told.pc) else { return 1 };
    let begin: u32 = get(told.function as *const u32);
    let tables: u32 = get(told.data as *const u32);
    let read = if packed { cxx::read_packed(image, tables, begin) } else { cxx::read(image, tables) };
    let Some(function) = read else { gave_up("a function's exception tables are damaged") };
    if function.cxx_only && ![CODE, CONSOLIDATE, LONG_JUMP].contains(&record.code) {
        return 1;
    }
    // The frame that the function's pieces share.
    let own = function.frame_in(begin).map_or(frame, |at| get((frame + u64::from(at)) as *const u64));
    let me = thread::id();
    let left = CXX.get().running.iter().rev().find(|r| r.thread == me && r.frame == frame).map(|r| (r.block, r.state));
    let state = left.map_or_else(|| function.state((told.pc - base) as u32), |l| l.1);

    if record.flags & LEAVING != 0 {
        let here = record.flags & TARGET_UNWIND != 0 && record.code == CONSOLIDATE && record.information[0] == caught as *const () as u64;
        let target = if here { record.information[3] as i32 } else { function.floor(state) };
        for action in function.leave(state, target) {
            let end = |at: u32, with: u64| {
                // SAFETY: the function's table says what ends the object, and
                // that both kinds take one address: a piece its frame, as the
                // second argument.
                let end: extern "win64" fn(u64, u64) = unsafe { transmute(base + u64::from(at)) };
                end(with, own);
            };
            match action {
                Action::Nothing => {}
                Action::Piece(at) => end(at, 0),
                Action::Object(at, object) => end(at, own + u64::from(object)),
                Action::Pointer(at, object) => end(at, get((own + u64::from(object)) as *const u64)),
            }
        }
        return 1;
    }

    let thrown = object(record).and_then(|(thing, about)| {
        let (its_base, its_image, _) = load::image_at(about)?;
        Some((thing, its_base, its_image, cxx::thrown(its_image, (about - its_base) as u32)?))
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
                caught as *const () as u64,
                &raw const *record as u64,
                own,
                function.tries[block].low as u64,
                base + u64::from(catch.at),
                frame,
                block as u64,
            ]);
            for (to, next) in information[8..10].iter_mut().zip(&catch.next) {
                *to = base + u64::from(*next);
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

/// Where in an object its part is.
fn part(thing: u64, [at, table, word]: [i32; 3]) -> u64 {
    let to = thing.wrapping_add_signed(at.into());
    if table < 0 {
        return to;
    }
    let table = i64::from(table);
    let far: i32 = get(get(thing.wrapping_add_signed(table) as *const u64).wrapping_add_signed(word.into()) as *const i32);
    to.wrapping_add_signed(table + i64::from(far))
}
/// Give the `catch` its object, or what refers to it.
fn copy(to: u64, thing: u64, base: u64, kind: &Kind, catch: &Catch) {
    let size = kind.size as usize;
    if catch.how & REFERENCE != 0 {
        put(to as *mut u64, part(thing, kind.part));
    } else if kind.what & SIMPLE != 0 {
        room(to as *mut u8, size).copy_from_slice(bytes(thing as *const u8, size));
        // A pointer to a class can become one to what it is made from.
        if size == 8 && get(to as *const u64) != 0 {
            put(to as *mut u64, part(get(to as *const u64), kind.part));
        }
    } else if kind.copy == 0 {
        room(to as *mut u8, size).copy_from_slice(bytes(part(thing, kind.part) as *const u8, size));
    } else {
        // SAFETY: the type's copying function, which is told of the whole
        // object if it has such parts.
        let make: extern "win64" fn(u64, u64, u32) = unsafe { transmute(base + u64::from(kind.copy)) };
        make(to, part(thing, kind.part), u32::from(kind.what & VIRTUAL != 0));
    }
}

/// End what was thrown, if no `catch` uses it any more.
fn end(record: &Record, flying: u64) {
    let Some((thing, about)) = object(record) else { return };
    let me = thread::id();
    let used = CXX.get().running.iter().any(|r| r.thread == me && !r.over && object(&r.record).is_some_and(|o| o.0 == thing));
    if thing == 0 || thing == flying || used {
        return;
    }
    let destructor: u32 = get((about + 4) as *const u32);
    if destructor != 0 {
        // SAFETY: the thrown type's destructor and its object.
        let end: extern "win64" fn(u64) = unsafe { transmute(record.information[3] + u64::from(destructor)) };
        end(thing);
    }
}

/// The stack up to `sp` is being left for `going`: with it each `catch` that
/// ran there, and what it had caught.
pub fn leave(sp: u64, going: &Record) {
    let me = thread::id();
    let ours = going.code == CONSOLIDATE && going.information[0] == caught as *const () as u64;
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
pub fn left(frame: u64) {
    let me = thread::id();
    CXX.get().running.retain(|r| r.thread != me || r.frame != frame);
}

/// Every frame up to the `catch`'s is left: run it. Where to go on.
extern "win64" fn caught(going: *const Record) -> u64 {
    let me = thread::id();
    let place = &raw const going as u64;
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
    let run: extern "win64" fn(u64, u64) -> u64 = unsafe { transmute(run) };
    let answer = run(0, own);
    CXX.get().running.retain(|r| r.thread != me || r.place != place);
    end(&record, 0);
    if next[0] == 0 { answer } else { next[usize::from(answer != 0)] }
}

/// `__uncaught_exceptions`
pub extern "win64" fn flying() -> i32 {
    let me = thread::id();
    CXX.get().flying.iter().filter(|&&t| t == me).count() as i32
}
pub extern "win64" fn any_flying() -> u8 {
    (flying() != 0).into()
}

// What an object is: RTTI.

struct Class {
    base: u64,
    image: &'static [u8],
    /// The whole object, and its bases: a type, how many of the next are its
    /// own bases, where it is, and how it may be used.
    whole: u64,
    kind: u32,
    bases: Vec<(u32, u32, [i32; 3], u32)>,
}
/// What the table of virtual functions of the object at `thing` says.
fn class(thing: u64) -> Option<Class> {
    let locator: u64 = get((get(thing as *const u64) - 8) as *const u64);
    let (base, image, _) = load::image_at(locator)?;
    let word = |at: u32, n: u32| get((base + u64::from(at) + 4 * u64::from(n)) as *const u32);
    let at = (locator - base) as u32;
    let (offset, construction, kind, about) = (word(at, 1), word(at, 2), word(at, 3), word(at, 4));
    let moved = if construction == 0 { 0 } else { get((thing - u64::from(construction)) as *const i32) };
    let whole = (thing - u64::from(offset)).wrapping_add_signed(-i64::from(moved));
    let list = word(about, 3);
    let bases = (0..word(about, 2)).map(|n| {
        let one = word(list, n);
        (word(one, 0), word(one, 1), [2, 3, 4].map(|n| word(one, n) as i32), word(one, 5))
    });
    Some(Class { base, image, whole, kind, bases: bases.collect() })
}
fn name_at(kind: u64) -> &'static [u8] {
    load::image_at(kind).map_or(&[], |(base, image, _)| cxx::name(image, (kind - base) as u32))
}
/// `__RTtypeid`: the type's description.
pub extern "win64" fn type_of(thing: u64) -> u64 {
    if thing == 0 {
        gave_up("the type of nothing was asked for");
    }
    class(thing).map_or(0, |c| c.base + u64::from(c.kind))
}
/// `__RTCastToVoid`: the whole object.
pub extern "win64" fn whole(thing: u64) -> u64 {
    if thing == 0 { 0 } else { class(thing).map_or(0, |c| c.whole) }
}
/// `_purecall`: a virtual function that its class does not have.
pub extern "win64" fn no_function() {
    gave_up("a virtual function was called that is not there");
}
/// `__RTDynamicCast(object, offset, from, to, reference)`: 0 if it is none.
pub extern "win64" fn cast(thing: u64, offset: i32, from: u64, to: u64, reference: i32) -> u64 {
    const HIDDEN: u32 = 1;
    const AMBIGUOUS: u32 = 2;
    if thing == 0 {
        return 0;
    }
    let found = class(thing).and_then(|c| {
        let thing = thing.wrapping_add_signed(-i64::from(offset));
        let (from, to) = (name_at(from), name_at(to));
        let is = |n: usize, name: &[u8]| cxx::name(c.image, c.bases[n].0) == name;
        let at = |n: usize| part(c.whole, c.bases[n].2);
        let all = 0..c.bases.len();
        // Down: a part of the wanted type that has this very part.
        let down = all.clone().filter(|&n| is(n, to)).find(|&n| {
            (n..=n + c.bases[n].1 as usize).any(|m| m < c.bases.len() && is(m, from) && at(m) == thing && c.bases[m].3 & HIDDEN == 0)
        });
        // Across: the only one the whole object has.
        let across = || {
            let seen = all.clone().any(|n| is(n, from) && at(n) == thing && c.bases[n].3 & HIDDEN == 0);
            all.clone().find(|&n| seen && is(n, to) && c.bases[n].3 & (HIDDEN | AMBIGUOUS) == 0)
        };
        down.or_else(across).map(at)
    });
    match found {
        Some(at) => at,
        None if reference != 0 => gave_up("a reference was to become one to another type (bad_cast)"),
        None => 0,
    }
}
