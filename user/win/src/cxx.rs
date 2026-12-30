//! C++'s exceptions (ADR-0520): `throw`, `catch`, and the objects that are
//! ended on the way. What a function's tables say is `wolfos_winpe::cxx`'s;
//! the walk up the stack is `fault`'s.
//!
//! Which `catch` takes it and how that runs is each machine's own: `catch.rs`
//! and `short/catch.rs`.

use alloc::vec::Vec;

use crate::catch::{self, CXX, copied, ended};
pub use crate::catch::{leave, left};
use crate::fault::{self, Context, Record};
use crate::raw::{bytes, get, put, room};
use crate::{Long, WORD, Word, crt, load, thread};
use wolfos_winpe::cxx::{self, Catch, Kind, REFERENCE, SIMPLE, VIRTUAL};

/// "msc" and a bit of its own.
pub const CODE: u32 = 0xe06d_7363;
const MAGIC: Word = 0x1993_0520;
/// How many words are said of an object: behind them the image's place, where
/// the tables do not have addresses themselves.
const SAID: usize = if WORD == 8 { 4 } else { 3 };

/// How far in the image at `base` that is which its tables name by `at`.
fn within(base: Word, at: u32) -> u32 {
    if WORD == 8 || at == 0 { at } else { at.wrapping_sub(base as u32) }
}
/// What an image's tables say of a thrown object.
pub fn told(base: Word, image: &[u8], about: Word) -> Option<(u32, u32, Vec<Kind>)> {
    cxx::thrown(image, (about - base) as u32, if WORD == 8 { 0 } else { base as u32 })
}

/// The object that was thrown, and what is said of it; None: no C++ exception.
pub fn object(record: &Record) -> Option<(Word, Word)> {
    let ours = record.code == CODE && record.count as usize >= SAID && (MAGIC..MAGIC + 3).contains(&(record.information[0] & 0x1fff_ffff));
    ours.then_some((record.information[1], record.information[2]))
}

/// `throw`; without anything, what this thread caught last again.
pub extern "C" fn throw(context: *mut Context) -> ! {
    // SAFETY: on this stack, written by `win_throw`.
    let (thing, about, address) = unsafe { (&*context).thrown() };
    let me = thread::id();
    let mut record = Record { code: CODE, flags: 1, address, count: SAID as u32, ..Record::NONE };
    if about != 0 {
        let base = load::image_at(about).map_or(0, |(base, ..)| base);
        record.information[..SAID].copy_from_slice(&[MAGIC, thing, about, base][..SAID]);
    } else {
        let again = catch::latest(me);
        let Some(again) = again else { gave_up("nothing is there to be thrown again") };
        record = Record { address, flags: again.flags | 1, next: 0, ..again };
    }
    CXX.get().flying.push(me);
    fault::dispatch(context, &mut record)
}
pub fn gave_up(why: &str) -> ! {
    wolfos::println!("win: {why}");
    crt::abort();
    unreachable!()
}
/// The name of the type that was thrown, for who reads why a program ended.
pub fn name(record: &Record) -> Option<&'static str> {
    let (_, about) = object(record)?;
    let (base, image, _) = load::image_at(about)?;
    let (.., kinds) = told(base, image, about)?;
    core::str::from_utf8(cxx::name(image, kinds.first()?.kind)).ok()
}

/// Where in an object its part is.
fn part(thing: Word, [at, table, word]: [i32; 3]) -> Word {
    let to = thing.wrapping_add_signed(at as Long);
    if table < 0 {
        return to;
    }
    let table = table as Long;
    let far: i32 = get(get(thing.wrapping_add_signed(table) as *const Word).wrapping_add_signed(word as Long) as *const i32);
    to.wrapping_add_signed(table + far as Long)
}
/// Give the `catch` its object, or what refers to it.
pub fn copy(to: Word, thing: Word, base: Word, kind: &Kind, catch: &Catch) {
    let size = kind.size as usize;
    if catch.how & REFERENCE != 0 {
        put(to as *mut Word, part(thing, kind.part));
    } else if kind.what & SIMPLE != 0 {
        room(to as *mut u8, size).copy_from_slice(bytes(thing as *const u8, size));
        // A pointer to a class can become one to what it is made from.
        if size == WORD && get(to as *const Word) != 0 {
            put(to as *mut Word, part(get(to as *const Word), kind.part));
        }
    } else if kind.copy == 0 {
        room(to as *mut u8, size).copy_from_slice(bytes(part(thing, kind.part) as *const u8, size));
    } else {
        // The type's copying function is told of the whole object if it has
        // such parts.
        copied(base + Word::from(kind.copy), to, part(thing, kind.part), kind.what & VIRTUAL != 0);
    }
}

/// End what was thrown, if no `catch` uses it any more.
pub fn end(record: &Record, flying: Word) {
    let Some((thing, about)) = object(record) else { return };
    let me = thread::id();
    let used = CXX.get().running.iter().any(|r| r.thread == me && !r.over && object(&r.record).is_some_and(|o| o.0 == thing));
    if thing == 0 || thing == flying || used {
        return;
    }
    let Some((base, image, _)) = load::image_at(about) else { return };
    if let Some((_, destructor @ 1.., _)) = told(base, image, about) {
        ended(base + Word::from(destructor), thing);
    }
}

/// `__uncaught_exceptions`
pub extern "efiapi" fn flying() -> i32 {
    let me = thread::id();
    CXX.get().flying.iter().filter(|&&t| t == me).count() as i32
}
pub extern "efiapi" fn any_flying() -> u8 {
    (flying() != 0).into()
}

// What an object is: RTTI.

struct Class {
    base: Word,
    image: &'static [u8],
    /// The whole object, and its bases: a type, how many of the next are its
    /// own bases, where it is, and how it may be used.
    whole: Word,
    kind: u32,
    bases: Vec<(u32, u32, [i32; 3], u32)>,
}
/// What the table of virtual functions of the object at `thing` says.
fn class(thing: Word) -> Option<Class> {
    let locator: Word = get((get(thing as *const Word) - WORD as Word) as *const Word);
    let (base, image, _) = load::image_at(locator)?;
    let word = |at: u32, n: u32| get((base + Word::from(at) + 4 * Word::from(n)) as *const u32);
    let at = (locator - base) as u32;
    let place = |at: u32, n: u32| within(base, word(at, n));
    let (offset, construction, kind, about) = (word(at, 1), word(at, 2), place(at, 3), place(at, 4));
    let moved = if construction == 0 { 0 } else { get((thing - Word::from(construction)) as *const i32) };
    let whole = (thing - Word::from(offset)).wrapping_add_signed(-(moved as Long));
    let list = place(about, 3);
    let bases = (0..word(about, 2)).map(|n| {
        let one = place(list, n);
        (place(one, 0), word(one, 1), [2, 3, 4].map(|n| word(one, n) as i32), word(one, 5))
    });
    Some(Class { base, image, whole, kind, bases: bases.collect() })
}
fn name_at(kind: Word) -> &'static [u8] {
    load::image_at(kind).map_or(&[], |(base, image, _)| cxx::name(image, (kind - base) as u32))
}
/// `__RTtypeid`: the type's description.
pub extern "efiapi" fn type_of(thing: Word) -> Word {
    if thing == 0 {
        gave_up("the type of nothing was asked for");
    }
    class(thing).map_or(0, |c| c.base + Word::from(c.kind))
}
/// `__RTCastToVoid`: the whole object.
pub extern "efiapi" fn whole(thing: Word) -> Word {
    if thing == 0 { 0 } else { class(thing).map_or(0, |c| c.whole) }
}
/// `_purecall`: a virtual function that its class does not have.
pub extern "efiapi" fn no_function() {
    gave_up("a virtual function was called that is not there");
}
/// `__RTDynamicCast(object, offset, from, to, reference)`: 0 if it is none.
pub extern "efiapi" fn cast(thing: Word, offset: i32, from: Word, to: Word, reference: i32) -> Word {
    const HIDDEN: u32 = 1;
    const AMBIGUOUS: u32 = 2;
    if thing == 0 {
        return 0;
    }
    let found = class(thing).and_then(|c| {
        let thing = thing.wrapping_add_signed(-(offset as Long));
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
