//! Arrays that know their own size, which COM hands from one to the other
//! (SAFEARRAY), and COM's own memory as an object (IMalloc, ADR-0573).

use alloc::vec::Vec;

use crate::{Word, memory};
use crate::ole::{self, Variant};
use crate::raw::{bytes, get, maybe, put, room};

const BAD_VARIABLE: u32 = 0x8002_0008;
const BAD_INDEX: u32 = 0x8002_000b;
const LOCKED: u32 = 0x8002_000d;
const NO_MEMORY: u32 = 0x8007_000e;
const INVALID: u32 = 0x8007_0057;
const NO_INTERFACE: u32 = 0x8000_4002;

/// SAFEARRAY: its bounds follow, the last dimension's first; and 16 bytes
/// before it have the kind of its elements.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Array {
    dimensions: u16,
    features: u16,
    each: u32,
    locks: u32,
    data: Word,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Bound {
    count: u32,
    low: i32,
}
/// FADF_HAVEVARTYPE, and what elements own.
const HAS_KIND: u16 = 0x80;

fn element_of(kind: u16) -> Option<(usize, u16)> {
    Some(match kind {
        16 | 17 => (1, 0),
        2 | 11 | 18 => (2, 0),
        3 | 4 | 10 | 19 | 22 | 23 => (4, 0),
        5..=7 | 20 | 21 => (8, 0),
        8 => (size_of::<Word>(), 0x100),
        9 => (size_of::<Word>(), 0x400),
        13 => (size_of::<Word>(), 0x200),
        12 => (core::mem::size_of::<Variant>(), 0x800),
        14 => (16, 0),
        _ => return None,
    })
}
const HEAD: usize = core::mem::size_of::<Array>();
fn kind(array: *const Array) -> u16 {
    if get(array).features & HAS_KIND != 0 { get(array.cast::<u32>().wrapping_sub(1)) as u16 } else { 0 }
}
fn bounds(array: *const Array) -> Vec<Bound> {
    let count = get(array).dimensions.into();
    (0..count).map(|n| get(array.wrapping_byte_add(HEAD).cast::<Bound>().wrapping_add(n))).collect()
}
fn count(array: *const Array) -> usize {
    bounds(array).iter().map(|b| b.count as usize).product()
}

/// `SafeArrayCreate`: 0 is nothing for the caller.
pub extern "win64" fn create(kind: u16, dimensions: u32, from: *const Bound) -> Word {
    let Some((each, features)) = element_of(kind).filter(|_| (1..=60).contains(&dimensions) && !from.is_null()) else { return 0 };
    let bounds: Vec<Bound> = (0..dimensions as usize).rev().map(|n| get(from.wrapping_add(n))).collect();
    let Some(size) = bounds.iter().try_fold(each, |size, bound| size.checked_mul(bound.count as usize)).filter(|size| *size < 1 << 30) else { return 0 };
    let at = memory::take(16 + HEAD + bounds.len() * 8, 8);
    let data = memory::take(size.max(1), 8);
    if at == 0 || data == 0 {
        [at, data].into_iter().filter(|at| *at != 0).for_each(|at| {
            memory::give(at);
        });
        return 0;
    }
    let array = at + 16;
    put((array - 4) as *mut u32, kind.into());
    put(array as *mut Array, Array { dimensions: dimensions as u16, features: features | HAS_KIND, each: each as u32, locks: 0, data });
    bounds.iter().enumerate().for_each(|(n, bound)| put(((array + HEAD as Word) as *mut Bound).wrapping_add(n), *bound));
    array
}
pub extern "win64" fn create_vector(kind: u16, low: i32, count: u32) -> Word {
    create(kind, 1, &Bound { count, low })
}
/// Copy an element, as its kind asks: a text is copied, an object kept.
fn copy(kind: u16, each: usize, from: *const u8, to: *mut u8) -> u32 {
    match kind {
        12 => {
            put(to.cast(), Variant::default());
            return ole::copy_variant(to.cast(), from.cast());
        }
        8 => {
            let text = get(from.cast::<Word>());
            let new = if text == 0 { 0 } else { ole::text_of_bytes(text as *const u8, ole::text_bytes(text)) };
            if new == 0 && text != 0 {
                return NO_MEMORY;
            }
            put(to.cast(), new);
        }
        9 | 13 => {
            let object = get(from.cast::<Word>());
            if object != 0 {
                ole::add_ref(object);
            }
            put(to.cast(), object);
        }
        _ => room(to, each).copy_from_slice(&bytes(from, each)),
    }
    0
}
fn drop_one(kind: u16, at: *mut u8) {
    match kind {
        12 => {
            ole::clear_variant(at.cast());
        }
        8 => ole::free_text(get(at.cast())),
        9 | 13 if get(at.cast::<Word>()) != 0 => ole::release(get(at.cast())),
        _ => {}
    }
}
pub extern "win64" fn destroy(array: *mut Array) -> u32 {
    if array.is_null() {
        return 0;
    }
    let all = get(array);
    if all.locks != 0 {
        return LOCKED;
    }
    // Only arrays made here have their kind and are given back as they came.
    if all.features & HAS_KIND == 0 {
        return BAD_VARIABLE;
    }
    let kind = kind(array);
    for n in 0..count(array) {
        drop_one(kind, (all.data + (n * all.each as usize) as Word) as *mut u8);
    }
    memory::give(all.data);
    memory::give(array as Word - 16);
    0
}
pub extern "win64" fn dimensions(array: *const Array) -> u32 {
    if array.is_null() { 0 } else { get(array).dimensions.into() }
}
pub extern "win64" fn element_size(array: *const Array) -> u32 {
    if array.is_null() { 0 } else { get(array).each }
}
fn bound(array: *const Array, dimension: u32, to: *mut i32, of: fn(Bound) -> i32) -> u32 {
    if array.is_null() || to.is_null() {
        return INVALID;
    }
    let bounds = bounds(array);
    match (dimension as usize).checked_sub(1).and_then(|n| bounds.iter().rev().nth(n)) {
        Some(bound) => {
            put(to, of(*bound));
            0
        }
        None => BAD_INDEX,
    }
}
pub extern "win64" fn low(array: *const Array, dimension: u32, to: *mut i32) -> u32 {
    bound(array, dimension, to, |bound| bound.low)
}
pub extern "win64" fn high(array: *const Array, dimension: u32, to: *mut i32) -> u32 {
    bound(array, dimension, to, |bound| bound.low.wrapping_add(bound.count as i32).wrapping_sub(1))
}
pub extern "win64" fn lock(array: *mut Array) -> u32 {
    if array.is_null() {
        return INVALID;
    }
    let all = get(array);
    put(array, Array { locks: all.locks + 1, ..all });
    0
}
pub extern "win64" fn unlock(array: *mut Array) -> u32 {
    if array.is_null() {
        return INVALID;
    }
    let all = get(array);
    let Some(locks) = all.locks.checked_sub(1) else { return 0x8000_ffff };
    put(array, Array { locks, ..all });
    0
}
pub extern "win64" fn data(array: *mut Array, to: *mut Word) -> u32 {
    let answer = lock(array);
    if answer == 0 {
        put(to, get(array).data);
    }
    answer
}
/// Where the element of these numbers is; the first number counts fastest.
fn place(array: *const Array, numbers: *const i32) -> Result<*mut u8, u32> {
    if array.is_null() || numbers.is_null() {
        return Err(INVALID);
    }
    let all = get(array);
    let (mut at, mut step) = (0, 1);
    for (n, bound) in bounds(array).iter().rev().enumerate() {
        let number = i64::from(get(numbers.wrapping_add(n))) - i64::from(bound.low);
        let number = usize::try_from(number).ok().filter(|n| *n < bound.count as usize).ok_or(BAD_INDEX)?;
        at += number * step;
        step *= bound.count as usize;
    }
    Ok((all.data + (at * all.each as usize) as Word) as *mut u8)
}
pub extern "win64" fn pointer(array: *const Array, numbers: *const i32, to: *mut Word) -> u32 {
    match place(array, numbers) {
        Ok(at) => {
            put(to, at as Word);
            0
        }
        Err(error) => error,
    }
}
/// A text and an object are given themselves, not where they are.
pub extern "win64" fn set(array: *mut Array, numbers: *const i32, from: *const u8) -> u32 {
    match place(array, numbers) {
        Ok(at) => {
            let kind = kind(array);
            let own = from as Word;
            let from = if matches!(kind, 8 | 9 | 13) { (&raw const own).cast() } else { from };
            // The new one first: it may be the old one.
            let mut new = [0 as Word; 4];
            let to = new.as_mut_ptr().cast::<u8>();
            let each = get(array).each as usize;
            let answer = copy(kind, each, from, to);
            if answer == 0 {
                drop_one(kind, at);
                room(at, each).copy_from_slice(&bytes(to, each));
            }
            answer
        }
        Err(error) => error,
    }
}
pub extern "win64" fn element(array: *const Array, numbers: *const i32, to: *mut u8) -> u32 {
    match place(array, numbers) {
        Ok(at) => copy(kind(array), get(array).each as usize, at, to),
        Err(error) => error,
    }
}
pub extern "win64" fn kind_of(array: *const Array, to: *mut u16) -> u32 {
    if array.is_null() || to.is_null() || get(array).features & HAS_KIND == 0 {
        return INVALID;
    }
    put(to, kind(array));
    0
}

// IMalloc: one object that is always there.

#[repr(C)]
struct Memory {
    query: extern "win64" fn(Word, *const u128, *mut Word) -> u32,
    more: extern "win64" fn(Word) -> u32,
    less: extern "win64" fn(Word) -> u32,
    take: extern "win64" fn(Word, Word) -> Word,
    resize: extern "win64" fn(Word, Word, Word) -> Word,
    give: extern "win64" fn(Word, Word),
    size: extern "win64" fn(Word, Word) -> Word,
    mine: extern "win64" fn(Word, Word) -> i32,
    tidy: extern "win64" fn(Word),
}
static TABLE: Memory = Memory { query, more: one, less: one, take, resize, give, size, mine, tidy };
struct Object(#[expect(dead_code, reason = "programs read it")] &'static Memory);
static OBJECT: Object = Object(&TABLE);

extern "win64" fn query(this: Word, interface: *const u128, to: *mut Word) -> u32 {
    let wanted = get(interface);
    let fine = wanted == crate::com::guid(0, 0, 0, 0xc000_0000_0000_0046) || wanted == crate::com::guid(2, 0, 0, 0xc000_0000_0000_0046);
    put(to, if fine { this } else { 0 });
    if fine { 0 } else { NO_INTERFACE }
}
extern "win64" fn one(_this: Word) -> u32 {
    1
}
extern "win64" fn take(_this: Word, size: Word) -> Word {
    ole::take(size)
}
extern "win64" fn resize(_this: Word, at: Word, size: Word) -> Word {
    ole::resize(at, size)
}
extern "win64" fn give(_this: Word, at: Word) {
    ole::give_back(at);
}
extern "win64" fn size(_this: Word, at: Word) -> Word {
    if at == 0 { Word::MAX } else { memory::local_size(at) }
}
/// Not known.
extern "win64" fn mine(_this: Word, _at: Word) -> i32 {
    -1
}
extern "win64" fn tidy(_this: Word) {}

pub extern "win64" fn own_memory(_one: u32, to: *mut Word) -> u32 {
    maybe(to, &raw const OBJECT as Word);
    0
}
pub extern "win64" fn shell_memory(to: *mut Word) -> u32 {
    own_memory(1, to)
}
