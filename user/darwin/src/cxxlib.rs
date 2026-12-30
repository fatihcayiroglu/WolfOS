//! The part of the C++ library that is not in a program itself: texts, and the
//! errors its templates throw. The rest is in the headers a program is built with,
//! and so in the program. Layouts are those libc++ is published with.

use crate::{
    cxx::{self, LENGTH, OUT_OF_RANGE},
    memory, raw,
    raw::{get, put},
    string,
    unwind::{Caller, from_caller},
};

/// `std::string`. The lowest bit of its first byte says which of the two it is:
/// a short one has twice its length there and its bytes right behind, a long one
/// how much room it has, its length and where its bytes are.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Text([u64; 3]);
const SHORT: usize = 22;
const NOWHERE: usize = usize::MAX;
/// No text is longer.
const MOST: usize = (usize::MAX >> 1) - 16;

fn is_long(at: *const Text) -> bool {
    get(at.cast::<u8>()) & 1 != 0
}
fn length(at: *const Text) -> usize {
    if is_long(at) { get(at).0[1] as usize } else { usize::from(get(at.cast::<u8>()) >> 1) }
}
fn room(at: *const Text) -> usize {
    if is_long(at) { (get(at).0[0] & !1) as usize - 1 } else { SHORT }
}
fn start(at: *const Text) -> *mut u8 {
    if is_long(at) { get(at).0[2] as *mut u8 } else { at.cast::<u8>().wrapping_add(1).cast_mut() }
}
pub fn bytes<'a>(at: *const Text) -> &'a [u8] {
    raw::bytes(start(at), length(at))
}
/// Say how long it is, and put the zero there.
fn ends(at: *mut Text, length: usize) {
    if is_long(at) {
        put(at.cast::<u64>().wrapping_add(1), length as u64);
    } else {
        put(at.cast::<u8>(), (length as u8) << 1);
    }
    put(start(at).wrapping_add(length), 0);
}
fn too_long(caller: *const Caller) -> ! {
    cxx::throw_own(LENGTH, "basic_string", caller)
}
fn beyond(caller: *const Caller) -> ! {
    cxx::throw_own(OUT_OF_RANGE, "basic_string", caller)
}
/// Bytes for so many and the zero, and how many that are.
fn block(least: usize, caller: *const Caller) -> (*mut u8, usize) {
    if least > MOST {
        too_long(caller);
    }
    let size = (least + 1).next_multiple_of(16);
    let at = memory::malloc(size);
    if at.is_null() {
        cxx::throw_own(cxx::BAD_ALLOC, "", caller);
    }
    (at, size)
}
/// A new one with these bytes, where none was.
fn begin(at: *mut Text, from: &[u8], caller: *const Caller) {
    if from.len() > SHORT {
        let (to, size) = block(from.len(), caller);
        put(at, Text([size as u64 | 1, 0, to as u64]));
    } else {
        put(at, Text([0; 3]));
    }
    raw::room(start(at), from.len()).copy_from_slice(from);
    ends(at, from.len());
}
/// Put `count` bytes, which `fill` writes, where `cut` bytes are from `from` on.
/// What `fill` reads may be the text itself: the old one is there until then.
fn change(at: *mut Text, from: usize, cut: usize, count: usize, caller: *const Caller, fill: impl FnOnce(&mut [u8])) -> *mut Text {
    let (old, had) = (start(at), length(at));
    let cut = cut.min(had - from);
    let Some(now) = (had - cut).checked_add(count).filter(|&now| now <= MOST) else { too_long(caller) };
    let behind = had - from - cut;
    // Always written apart, for it may be a part of itself that is put in.
    let (to, size) = block(now.max(if now > room(at) { room(at).saturating_mul(2).min(MOST) } else { 0 }), caller);
    raw::room(to, from).copy_from_slice(raw::bytes(old, from));
    fill(raw::room(to.wrapping_add(from), count));
    raw::room(to.wrapping_add(from + count), behind).copy_from_slice(raw::bytes(old.wrapping_add(from + cut), behind));
    if now <= room(at) {
        raw::room(old, now).copy_from_slice(raw::bytes(to, now));
        memory::free(to);
    } else {
        if is_long(at) {
            memory::free(old);
        }
        put(at, Text([size as u64 | 1, 0, to as u64]));
    }
    ends(at, now);
    at
}
/// Behind the end, which is what is done most: in place if there is room.
fn add(at: *mut Text, count: usize, caller: *const Caller, fill: impl FnOnce(&mut [u8])) -> *mut Text {
    let had = length(at);
    if count > room(at) - had {
        return change(at, had, 0, count, caller, fill);
    }
    fill(raw::room(start(at).wrapping_add(had), count));
    ends(at, had + count);
    at
}

/// A new text, where none was before.
pub fn make(at: *mut Text, bytes: &[u8], caller: *const Caller) {
    begin(at, bytes, caller);
}
extern "C" fn init(at: *mut Text, from: *const u8, count: usize, caller: *const Caller) {
    begin(at, raw::bytes(from, count), caller);
}
extern "C" fn init_with(at: *mut Text, from: *const u8, count: usize, room: usize, caller: *const Caller) {
    begin(at, raw::bytes(from, count), caller);
    reserve_from(at, room, caller);
}
extern "C" fn init_fill(at: *mut Text, count: usize, byte: u8, caller: *const Caller) {
    begin(at, b"", caller);
    append_fill_from(at, count, byte, caller);
}
extern "C" fn copy(at: *mut Text, from: *const Text, caller: *const Caller) {
    begin(at, bytes(from), caller);
}
fn part<'a>(of: *const Text, from: usize, count: usize, caller: *const Caller) -> &'a [u8] {
    let all = bytes(of);
    match all.get(from..) {
        Some(rest) => &rest[..count.min(rest.len())],
        None => beyond(caller),
    }
}
extern "C" fn copy_part(at: *mut Text, of: *const Text, from: usize, count: usize, _: *const u8, caller: *const Caller) {
    begin(at, part(of, from, count, caller), caller);
}
extern "C" fn end(at: *mut Text) {
    if is_long(at) {
        memory::free(start(at));
    }
}
extern "C" fn set(at: *mut Text, from: *const Text, caller: *const Caller) -> *mut Text {
    if at.cast_const() == from {
        return at;
    }
    assign_from(at, start(from), length(from), caller)
}
extern "C" fn set_byte(at: *mut Text, byte: u8) -> *mut Text {
    put(start(at), byte);
    ends(at, 1);
    at
}
extern "C" fn assign_from(at: *mut Text, from: *const u8, count: usize, caller: *const Caller) -> *mut Text {
    change(at, 0, NOWHERE, count, caller, |to| to.copy_from_slice(raw::bytes(from, count)))
}
extern "C" fn assign_text(at: *mut Text, from: *const u8, caller: *const Caller) -> *mut Text {
    assign_from(at, from, raw::text(from).len(), caller)
}
extern "C" fn assign_fill(at: *mut Text, count: usize, byte: u8, caller: *const Caller) -> *mut Text {
    change(at, 0, NOWHERE, count, caller, |to| to.fill(byte))
}
extern "C" fn assign_part(at: *mut Text, of: *const Text, from: usize, count: usize, caller: *const Caller) -> *mut Text {
    let part = part(of, from, count, caller);
    assign_from(at, part.as_ptr(), part.len(), caller)
}
extern "C" fn append_from(at: *mut Text, from: *const u8, count: usize, caller: *const Caller) -> *mut Text {
    add(at, count, caller, |to| to.copy_from_slice(raw::bytes(from, count)))
}
extern "C" fn append_text(at: *mut Text, from: *const u8, caller: *const Caller) -> *mut Text {
    append_from(at, from, raw::text(from).len(), caller)
}
extern "C" fn append_fill_from(at: *mut Text, count: usize, byte: u8, caller: *const Caller) -> *mut Text {
    add(at, count, caller, |to| to.fill(byte))
}
extern "C" fn append_part(at: *mut Text, of: *const Text, from: usize, count: usize, caller: *const Caller) -> *mut Text {
    let part = part(of, from, count, caller);
    append_from(at, part.as_ptr(), part.len(), caller)
}
extern "C" fn push(at: *mut Text, byte: u8, caller: *const Caller) {
    append_fill_from(at, 1, byte, caller);
}
extern "C" fn insert_from(at: *mut Text, place: usize, from: *const u8, count: usize, caller: *const Caller) -> *mut Text {
    replace_from(at, place, 0, from, count, caller)
}
extern "C" fn insert_text(at: *mut Text, place: usize, from: *const u8, caller: *const Caller) -> *mut Text {
    insert_from(at, place, from, raw::text(from).len(), caller)
}
extern "C" fn insert_fill(at: *mut Text, place: usize, count: usize, byte: u8, caller: *const Caller) -> *mut Text {
    replace_fill(at, place, 0, count, byte, caller)
}
extern "C" fn replace_from(at: *mut Text, place: usize, cut: usize, from: *const u8, count: usize, caller: *const Caller) -> *mut Text {
    if place > length(at) {
        beyond(caller);
    }
    change(at, place, cut, count, caller, |to| to.copy_from_slice(raw::bytes(from, count)))
}
extern "C" fn replace_text(at: *mut Text, place: usize, cut: usize, from: *const u8, caller: *const Caller) -> *mut Text {
    replace_from(at, place, cut, from, raw::text(from).len(), caller)
}
extern "C" fn replace_fill(at: *mut Text, place: usize, cut: usize, count: usize, byte: u8, caller: *const Caller) -> *mut Text {
    if place > length(at) {
        beyond(caller);
    }
    change(at, place, cut, count, caller, |to| to.fill(byte))
}
extern "C" fn erase(at: *mut Text, place: usize, cut: usize, caller: *const Caller) -> *mut Text {
    let had = length(at);
    if place > had {
        beyond(caller);
    }
    let cut = cut.min(had - place);
    raw::room(start(at), had).copy_within(place + cut.., place);
    ends(at, had - cut);
    at
}
extern "C" fn resize(at: *mut Text, count: usize, byte: u8, caller: *const Caller) {
    let had = length(at);
    if count > had {
        append_fill_from(at, count - had, byte, caller);
    } else {
        ends(at, count);
    }
}
extern "C" fn reserve_from(at: *mut Text, least: usize, caller: *const Caller) {
    if least <= room(at) {
        return;
    }
    let (to, size) = block(least, caller);
    let all = bytes(at);
    raw::room(to, all.len()).copy_from_slice(all);
    end(at);
    put(at, Text([size as u64 | 1, 0, to as u64]));
    ends(at, all.len());
}
extern "C" fn shrink(at: *mut Text) {
    let had = length(at);
    if is_long(at) && had <= SHORT {
        let old = start(at);
        put(at, Text([0; 3]));
        raw::room(start(at), had).copy_from_slice(raw::bytes(old, had));
        ends(at, had);
        memory::free(old);
    }
}
extern "C" fn at_from(at: *const Text, place: usize, caller: *const Caller) -> *mut u8 {
    if place >= length(at) {
        beyond(caller);
    }
    start(at).wrapping_add(place)
}
extern "C" fn copy_out(at: *const Text, to: *mut u8, count: usize, from: usize, caller: *const Caller) -> usize {
    let part = part(at, from, count, caller);
    raw::room(to, part.len()).copy_from_slice(part);
    part.len()
}

/// Room for one that grows by hand: seven words, two of them on the stack. It
/// can not throw, as nothing says where from.
extern "C" fn grow_by(at: *mut Text, had_room: usize, more: usize, had: usize, copied: usize, cut: usize, added: usize) {
    let old = start(at);
    let Some(least) = had_room.checked_add(more).filter(|&n| n <= MOST) else { cxx::terminate() };
    let size = (least.max(had_room.saturating_mul(2).min(MOST)) + 1).next_multiple_of(16);
    let to = memory::malloc(size);
    if to.is_null() {
        cxx::terminate();
    }
    raw::room(to, copied).copy_from_slice(raw::bytes(old, copied));
    let behind = had - cut - copied;
    raw::room(to.wrapping_add(copied + added), behind).copy_from_slice(raw::bytes(old.wrapping_add(copied + cut), behind));
    end(at);
    let length = get(at).0[1];
    put(at, Text([size as u64 | 1, length, to as u64]));
}

// Looking for something.

fn place(found: Option<usize>) -> usize {
    found.unwrap_or(NOWHERE)
}
extern "C" fn find_byte(at: *const Text, byte: u8, from: usize) -> usize {
    place(bytes(at).get(from..).and_then(|rest| rest.iter().position(|&b| b == byte)).map(|n| n + from))
}
extern "C" fn find_bytes(at: *const Text, what: *const u8, from: usize, count: usize) -> usize {
    let what = raw::bytes(what, count);
    let Some(rest) = bytes(at).get(from..) else { return NOWHERE };
    if what.is_empty() {
        return from;
    }
    place(rest.windows(count).position(|w| w == what).map(|n| n + from))
}
extern "C" fn rfind_byte(at: *const Text, byte: u8, from: usize) -> usize {
    let all = bytes(at);
    place(all[..from.saturating_add(1).min(all.len())].iter().rposition(|&b| b == byte))
}
extern "C" fn rfind_bytes(at: *const Text, what: *const u8, from: usize, count: usize) -> usize {
    let (all, what) = (bytes(at), raw::bytes(what, count));
    let Some(last) = all.len().checked_sub(count) else { return NOWHERE };
    place((0..=last.min(from)).rev().find(|&n| all[n..].starts_with(what)))
}
fn first(at: *const Text, from: usize, is: impl Fn(u8) -> bool) -> usize {
    place(bytes(at).get(from..).and_then(|rest| rest.iter().position(|&b| is(b))).map(|n| n + from))
}
fn last(at: *const Text, from: usize, is: impl Fn(u8) -> bool) -> usize {
    let all = bytes(at);
    place(all[..from.saturating_add(1).min(all.len())].iter().rposition(|&b| is(b)))
}
extern "C" fn first_of(at: *const Text, what: *const u8, from: usize, count: usize) -> usize {
    first(at, from, |b| raw::bytes(what, count).contains(&b))
}
extern "C" fn first_not_of(at: *const Text, what: *const u8, from: usize, count: usize) -> usize {
    first(at, from, |b| !raw::bytes(what, count).contains(&b))
}
extern "C" fn last_of(at: *const Text, what: *const u8, from: usize, count: usize) -> usize {
    last(at, from, |b| raw::bytes(what, count).contains(&b))
}
extern "C" fn last_not_of(at: *const Text, what: *const u8, from: usize, count: usize) -> usize {
    last(at, from, |b| !raw::bytes(what, count).contains(&b))
}
extern "C" fn compare(at: *const Text, with: *const u8) -> i32 {
    bytes(at).cmp(raw::text(with)) as i32
}
extern "C" fn compare_from(at: *const Text, from: usize, count: usize, with: *const u8, length: usize, caller: *const Caller) -> i32 {
    part(at, from, count, caller).cmp(raw::bytes(with, length)) as i32
}
extern "C" fn compare_text(at: *const Text, from: usize, count: usize, with: *const u8, caller: *const Caller) -> i32 {
    part(at, from, count, caller).cmp(raw::text(with)) as i32
}

/// A text before another: where the new one goes comes first.
extern "C" fn join_text(to: *mut Text, a: *const u8, b: *const Text, caller: *const Caller) -> *mut Text {
    begin(to, raw::text(a), caller);
    append_from(to, start(b), length(b), caller)
}

macro_rules! numbers {
    ($($name:ident $kind:ty;)*) => {$(
        extern "C" fn $name(to: *mut Text, value: $kind, caller: *const Caller) -> *mut Text {
            begin(to, alloc::format!("{value}").as_bytes(), caller);
            to
        }
    )*};
}
numbers! { say_i32 i32; say_u32 u32; say_i64 i64; say_u64 u64; }
extern "C" fn say_f64(to: *mut Text, value: f64, caller: *const Caller) -> *mut Text {
    // As `%f` has it.
    begin(to, alloc::format!("{value:.6}").as_bytes(), caller);
    to
}
/// `std::stoi` and the others: with errors where C has none.
fn number(of: *const Text, end: *mut usize, base: i32, caller: *const Caller, name: &str, range: core::ops::RangeInclusive<i64>) -> i64 {
    let (from, mut to) = (start(of).cast_const(), core::ptr::null());
    let to_at: *mut *const u8 = &raw mut to;
    let errno = &crate::thread::me().errno;
    let old = errno.replace(0);
    let value = string::strtol(from, to_at, base);
    let failed = errno.replace(old) != 0;
    if to == from {
        cxx::throw_own(cxx::INVALID, &alloc::format!("{name}: no conversion"), caller);
    }
    if failed || !range.contains(&value) {
        cxx::throw_own(OUT_OF_RANGE, &alloc::format!("{name}: out of range"), caller);
    }
    raw::maybe(end, to as usize - from as usize);
    value
}
extern "C" fn read_i32(of: *const Text, end: *mut usize, base: i32, caller: *const Caller) -> i32 {
    number(of, end, base, caller, "stoi", i32::MIN.into()..=i32::MAX.into()) as i32
}
extern "C" fn read_i64(of: *const Text, end: *mut usize, base: i32, caller: *const Caller) -> i64 {
    number(of, end, base, caller, "stol", i64::MIN..=i64::MAX)
}

extern "C" fn vector_length(_: *const u8, caller: *const Caller) -> ! {
    cxx::throw_own(LENGTH, "vector", caller)
}
extern "C" fn vector_range(_: *const u8, caller: *const Caller) -> ! {
    cxx::throw_own(OUT_OF_RANGE, "vector", caller)
}
extern "C" fn text_length(_: *const u8, caller: *const Caller) -> ! {
    too_long(caller)
}
extern "C" fn text_range(_: *const u8, caller: *const Caller) -> ! {
    beyond(caller)
}
extern "C" fn no_function(caller: *const Caller) -> ! {
    cxx::throw_own(cxx::BAD_FUNCTION, "", caller)
}

/// The least prime that is not below `n`: how many places a table of names has.
extern "C" fn next_prime(n: usize) -> usize {
    let prime = |n: usize| n > 1 && (2..).take_while(|d| d * d <= n).all(|d| !n.is_multiple_of(d));
    if n == 0 { 0 } else { (n..).find(|&n| prime(n)).unwrap_or(n) }
}
/// Nanoseconds since the machine started, and since 1970 microseconds.
extern "C" fn steady_now() -> i64 {
    crate::time::mach_absolute_time() as i64
}
extern "C" fn system_now() -> i64 {
    let mut now = [0i64; 2];
    crate::time::clock_gettime(0, now.as_mut_ptr().cast());
    now[0] * 1_000_000 + now[1] / 1000
}

from_caller! {
    t_init rcx init;
    t_init_with r8 init_with;
    t_init_fill rcx init_fill;
    t_copy rdx copy;
    t_copy_part r9 copy_part;
    t_set rdx set;
    t_assign rcx assign_from;
    t_assign_text rdx assign_text;
    t_assign_fill rcx assign_fill;
    t_assign_part r8 assign_part;
    t_append rcx append_from;
    t_append_text rdx append_text;
    t_append_fill rcx append_fill_from;
    t_append_part r8 append_part;
    t_push rdx push;
    t_insert r8 insert_from;
    t_insert_text rcx insert_text;
    t_insert_fill r8 insert_fill;
    t_replace r9 replace_from;
    t_replace_text r8 replace_text;
    t_replace_fill r9 replace_fill;
    t_erase rcx erase;
    t_resize rcx resize;
    t_reserve rdx reserve_from;
    t_at rdx at_from;
    t_copy_out r8 copy_out;
    t_compare_from r9 compare_from;
    t_compare_text r8 compare_text;
    t_join_text rcx join_text;
    t_say_i32 rdx say_i32;
    t_say_u32 rdx say_u32;
    t_say_i64 rdx say_i64;
    t_say_u64 rdx say_u64;
    t_say_f64 rsi say_f64;
    t_read_i32 rcx read_i32;
    t_read_i64 rcx read_i64;
    t_vector_length rsi vector_length;
    t_vector_range rsi vector_range;
    t_text_length rsi text_length;
    t_text_range rsi text_range;
    t_no_function rdi no_function;
}

pub struct Name(pub &'static str, pub *const ());
// SAFETY: it is only an address.
unsafe impl Sync for Name {}
macro_rules! table {
    ($($name:literal $what:path;)*) => { &[$($crate::cxxlib::Name($name, $what as *const ()),)*] };
}
pub(crate) use table;
/// Names of `std::string`'s functions, without what they all have before.
static TEXTS: &[Name] = table! {
    "C1ERKS5_" t_copy;
    "C2ERKS5_" t_copy;
    "C1ERKS5_mmRKS4_" t_copy_part;
    "C2ERKS5_mmRKS4_" t_copy_part;
    "D1Ev" end;
    "D2Ev" end;
    "aSERKS5_" t_set;
    "aSEc" set_byte;
    "6__initEPKcm" t_init;
    "6__initEPKcmm" t_init_with;
    "6__initEmc" t_init_fill;
    "6assignEPKc" t_assign_text;
    "6assignEPKcm" t_assign;
    "6assignEmc" t_assign_fill;
    "6assignERKS5_mm" t_assign_part;
    "6appendEPKc" t_append_text;
    "6appendEPKcm" t_append;
    "6appendEmc" t_append_fill;
    "6appendERKS5_mm" t_append_part;
    "9push_backEc" t_push;
    "6insertEmPKc" t_insert_text;
    "6insertEmPKcm" t_insert;
    "6insertEmmc" t_insert_fill;
    "7replaceEmmPKc" t_replace_text;
    "7replaceEmmPKcm" t_replace;
    "7replaceEmmmc" t_replace_fill;
    "5eraseEmm" t_erase;
    "6resizeEmc" t_resize;
    "7reserveEm" t_reserve;
    "13shrink_to_fitEv" shrink;
    "2atEm" t_at;
    "9__grow_byEmmmmmm" grow_by;
};
/// Those that leave the text as it is.
static ASKS: &[Name] = table! {
    "2atEm" t_at;
    "4copyEPcmm" t_copy_out;
    "4findEcm" find_byte;
    "4findEPKcmm" find_bytes;
    "5rfindEcm" rfind_byte;
    "5rfindEPKcmm" rfind_bytes;
    "13find_first_ofEPKcmm" first_of;
    "17find_first_not_ofEPKcmm" first_not_of;
    "12find_last_ofEPKcmm" last_of;
    "16find_last_not_ofEPKcmm" last_not_of;
    "7compareEPKc" compare;
    "7compareEmmPKc" t_compare_text;
    "7compareEmmPKcm" t_compare_from;
    "20__throw_length_errorEv" t_text_length;
    "20__throw_out_of_rangeEv" t_text_range;
};
static NAMES: &[Name] = table! {
    "__ZNSt3__1plIcNS_11char_traitsIcEENS_9allocatorIcEEEENS_12basic_stringIT_T0_T1_EEPKS6_RKS9_" t_join_text;
    "__ZNSt3__19to_stringEi" t_say_i32;
    "__ZNSt3__19to_stringEj" t_say_u32;
    "__ZNSt3__19to_stringEl" t_say_i64;
    "__ZNSt3__19to_stringEm" t_say_u64;
    "__ZNSt3__19to_stringEx" t_say_i64;
    "__ZNSt3__19to_stringEy" t_say_u64;
    "__ZNSt3__19to_stringEf" t_say_f64;
    "__ZNSt3__19to_stringEd" t_say_f64;
    "__ZNSt3__14stoiERKNS_12basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEEEPmi" t_read_i32;
    "__ZNSt3__14stolERKNS_12basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEEEPmi" t_read_i64;
    "__ZNSt3__15stollERKNS_12basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEEEPmi" t_read_i64;
    "__ZNKSt3__120__vector_base_commonILb1EE20__throw_length_errorEv" t_vector_length;
    "__ZNKSt3__120__vector_base_commonILb1EE20__throw_out_of_rangeEv" t_vector_range;
    "__ZNKSt3__121__basic_string_commonILb1EE20__throw_length_errorEv" t_text_length;
    "__ZNKSt3__121__basic_string_commonILb1EE20__throw_out_of_rangeEv" t_text_range;
    "__ZNSt3__125__throw_bad_function_callEv" t_no_function;
    "__ZNSt3__112__next_primeEm" next_prime;
    "__ZNSt3__16chrono12steady_clock3nowEv" steady_now;
    "__ZNSt3__16chrono12system_clock3nowEv" system_now;
};

pub fn find(name: &str) -> Option<*const ()> {
    const TEXT: &str = "St3__112basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEE";
    let (table, name) = match name.strip_prefix("__ZN") {
        Some(rest) => match (rest.strip_prefix(TEXT), rest.strip_prefix('K').and_then(|r| r.strip_prefix(TEXT))) {
            (Some(own), _) => (TEXTS, own),
            (_, Some(own)) => (ASKS, own),
            _ => (NAMES, name),
        },
        None => return None,
    };
    table.iter().find(|n| n.0 == name).map(|n| n.1)
}
