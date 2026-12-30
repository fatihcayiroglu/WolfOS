//! `<string.h>`, `<ctype.h>`, and what of `<stdlib.h>` works with text, numbers
//! and lists. The locale is C's.

use alloc::vec::Vec;
use core::{
    cmp::Ordering,
    ptr::{null, null_mut},
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

use crate::{
    lock::Shared,
    memory::malloc,
    raw::{self, bytes, get, length, maybe, put, room, text},
    sys::{fail, sys},
};
use wolfos_macho::abi::{self, class, errno};
use wolfos_winpe::scan;

fn at(from: *const u8, n: usize) -> u8 {
    get(from.wrapping_add(n))
}

pub extern "C" fn strlen(a: *const u8) -> usize {
    length(a, usize::MAX)
}
pub extern "C" fn strnlen(a: *const u8, most: usize) -> usize {
    length(a, most)
}
pub extern "C" fn bzero(to: *mut u8, count: usize) {
    room(to, count).fill(0);
}
pub extern "C" fn bcopy(from: *const u8, to: *mut u8, count: usize) {
    // SAFETY: the program says that there is as much at both (`raw`).
    unsafe { core::ptr::copy(from, to, count) }
}
fn memmove(to: *mut u8, from: *const u8, count: usize) {
    bcopy(from, to, count);
}
/// `__memcpy_chk` and the like know how much room there is.
fn fits(count: usize, room: usize) {
    if count > room {
        crate::say("the program wrote more than there was room for");
        crate::process::abort();
    }
}
pub extern "C" fn memcpy_checked(to: *mut u8, from: *const u8, count: usize, room: usize) -> *mut u8 {
    fits(count, room);
    memmove(to, from, count);
    to
}
pub extern "C" fn memset_checked(to: *mut u8, value: i32, count: usize, size: usize) -> *mut u8 {
    fits(count, size);
    room(to, count).fill(value as u8);
    to
}
pub extern "C" fn strcpy_checked(to: *mut u8, from: *const u8, room: usize) -> *mut u8 {
    fits(strlen(from).saturating_add(1), room);
    strcpy(to, from)
}
pub extern "C" fn strcat_checked(to: *mut u8, from: *const u8, room: usize) -> *mut u8 {
    fits((strlen(to) + strlen(from)).saturating_add(1), room);
    strcat(to, from)
}
pub extern "C" fn strncpy_checked(to: *mut u8, from: *const u8, count: usize, room: usize) -> *mut u8 {
    fits(count, room);
    strncpy(to, from, count)
}
pub extern "C" fn memchr(from: *const u8, value: i32, count: usize) -> *const u8 {
    (0..count).find(|&n| at(from, n) == value as u8).map_or(null(), |n| from.wrapping_add(n))
}
pub extern "C" fn memmem(from: *const u8, count: usize, what: *const u8, size: usize) -> *const u8 {
    find(bytes(from, count), bytes(what, size), false).map_or(null(), |n| from.wrapping_add(n))
}
pub extern "C" fn memccpy(to: *mut u8, from: *const u8, value: i32, count: usize) -> *mut u8 {
    for n in 0..count {
        put(to.wrapping_add(n), at(from, n));
        if at(from, n) == value as u8 {
            return to.wrapping_add(n + 1);
        }
    }
    null_mut()
}
fn pattern<const N: usize>(to: *mut u8, from: *const [u8; N], count: usize) {
    let one = get(from);
    for part in room(to, count).chunks_mut(N) {
        part.copy_from_slice(&one[..part.len()]);
    }
}
pub extern "C" fn memset_pattern4(to: *mut u8, from: *const [u8; 4], count: usize) {
    pattern(to, from, count);
}
pub extern "C" fn memset_pattern8(to: *mut u8, from: *const [u8; 8], count: usize) {
    pattern(to, from, count);
}
pub extern "C" fn memset_pattern16(to: *mut u8, from: *const [u8; 16], count: usize) {
    pattern(to, from, count);
}

/// Where a text begins in another.
fn find(all: &[u8], what: &[u8], alike: bool) -> Option<usize> {
    if what.is_empty() {
        return Some(0);
    }
    all.windows(what.len()).position(|w| if alike { w.eq_ignore_ascii_case(what) } else { w == what })
}
pub extern "C" fn strstr(a: *const u8, b: *const u8) -> *const u8 {
    find(text(a), text(b), false).map_or(null(), |n| a.wrapping_add(n))
}
pub extern "C" fn strcasestr(a: *const u8, b: *const u8) -> *const u8 {
    find(text(a), text(b), true).map_or(null(), |n| a.wrapping_add(n))
}
pub extern "C" fn strnstr(a: *const u8, b: *const u8, most: usize) -> *const u8 {
    find(bytes(a, length(a, most)), text(b), false).map_or(null(), |n| a.wrapping_add(n))
}
pub extern "C" fn stpcpy(to: *mut u8, from: *const u8) -> *mut u8 {
    let count = strlen(from);
    memmove(to, from, count + 1);
    to.wrapping_add(count)
}
pub extern "C" fn strcpy(to: *mut u8, from: *const u8) -> *mut u8 {
    stpcpy(to, from);
    to
}
pub extern "C" fn stpncpy(to: *mut u8, from: *const u8, count: usize) -> *mut u8 {
    let used = length(from, count);
    memmove(to, from, used);
    room(to.wrapping_add(used), count - used).fill(0);
    to.wrapping_add(used)
}
pub extern "C" fn strncpy(to: *mut u8, from: *const u8, count: usize) -> *mut u8 {
    stpncpy(to, from, count);
    to
}
pub extern "C" fn strcat(to: *mut u8, from: *const u8) -> *mut u8 {
    strcpy(to.wrapping_add(strlen(to)), from);
    to
}
pub extern "C" fn strncat(to: *mut u8, from: *const u8, count: usize) -> *mut u8 {
    let (end, used) = (to.wrapping_add(strlen(to)), length(from, count));
    memmove(end, from, used);
    put(end.wrapping_add(used), 0);
    to
}
pub extern "C" fn strlcpy(to: *mut u8, from: *const u8, size: usize) -> usize {
    raw::give(to, size, text(from));
    strlen(from)
}
pub extern "C" fn strlcat(to: *mut u8, from: *const u8, size: usize) -> usize {
    let used = length(to, size);
    used + strlcpy(to.wrapping_add(used), from, size - used)
}

fn compare(a: *const u8, b: *const u8, most: usize, as_is: fn(u8) -> u8) -> i32 {
    for n in 0..most {
        let (x, y) = (as_is(at(a, n)), as_is(at(b, n)));
        if x != y || x == 0 {
            return i32::from(x) - i32::from(y);
        }
    }
    0
}
fn same(c: u8) -> u8 {
    c
}
fn small(c: u8) -> u8 {
    c.to_ascii_lowercase()
}
pub extern "C" fn strcmp(a: *const u8, b: *const u8) -> i32 {
    compare(a, b, usize::MAX, same)
}
pub extern "C" fn strncmp(a: *const u8, b: *const u8, most: usize) -> i32 {
    compare(a, b, most, same)
}
pub extern "C" fn strcasecmp(a: *const u8, b: *const u8) -> i32 {
    compare(a, b, usize::MAX, small)
}
pub extern "C" fn strncasecmp(a: *const u8, b: *const u8, most: usize) -> i32 {
    compare(a, b, most, small)
}
pub extern "C" fn strxfrm(to: *mut u8, from: *const u8, size: usize) -> usize {
    strlcpy(to, from, size)
}
pub extern "C" fn strchr(a: *const u8, c: i32) -> *const u8 {
    (0..).find(|&n| at(a, n) == c as u8 || at(a, n) == 0).filter(|&n| at(a, n) == c as u8).map_or(null(), |n| a.wrapping_add(n))
}
pub extern "C" fn strrchr(a: *const u8, c: i32) -> *const u8 {
    bytes(a, strlen(a) + 1).iter().rposition(|&b| b == c as u8).map_or(null(), |n| a.wrapping_add(n))
}
pub extern "C" fn strspn(a: *const u8, set: *const u8) -> usize {
    text(a).iter().take_while(|c| text(set).contains(c)).count()
}
pub extern "C" fn strcspn(a: *const u8, set: *const u8) -> usize {
    text(a).iter().take_while(|c| !text(set).contains(c)).count()
}
pub extern "C" fn strpbrk(a: *const u8, set: *const u8) -> *const u8 {
    let found = a.wrapping_add(strcspn(a, set));
    if get(found) == 0 { null() } else { found }
}
pub extern "C" fn strtok_r(a: *mut u8, set: *const u8, next: *mut *mut u8) -> *mut u8 {
    let from = if a.is_null() { get(next) } else { a };
    if from.is_null() {
        return null_mut();
    }
    let word = from.wrapping_add(strspn(from, set));
    if get(word) == 0 {
        put(next, null_mut());
        return null_mut();
    }
    let end = word.wrapping_add(strcspn(word, set));
    put(next, if get(end) == 0 { null_mut() } else { end.wrapping_add(1) });
    put(end, 0);
    word
}
static NEXT: AtomicU64 = AtomicU64::new(0);
pub extern "C" fn strtok(a: *mut u8, set: *const u8) -> *mut u8 {
    let mut next = NEXT.load(Relaxed) as *mut u8;
    let word = strtok_r(a, set, &mut next);
    NEXT.store(next as u64, Relaxed);
    word
}
pub extern "C" fn strsep(from: *mut *mut u8, set: *const u8) -> *mut u8 {
    let word = get(from);
    if !word.is_null() {
        let end = word.wrapping_add(strcspn(word, set));
        put(from, if get(end) == 0 { null_mut() } else { end.wrapping_add(1) });
        put(end, 0);
    }
    word
}
/// A text of its own in the program's memory.
pub fn new_text(from: &[u8]) -> *mut u8 {
    let to = malloc(from.len() + 1);
    if !to.is_null() {
        raw::give(to, from.len() + 1, from);
    }
    to
}
pub extern "C" fn strdup(a: *const u8) -> *mut u8 {
    new_text(text(a))
}
pub extern "C" fn strndup(a: *const u8, most: usize) -> *mut u8 {
    new_text(bytes(a, length(a, most)))
}
/// Give a text, or say that there is too little room.
pub fn text_to(to: *mut u8, size: usize, from: &[u8]) -> i32 {
    if raw::give(to, size, from) { 0 } else { errno::ERANGE }
}

static SAID: Shared<[u8; 64]> = Shared::new([0; 64]);
fn said(number: i32, of_error: bool) -> Vec<u8> {
    let known = if of_error { abi::message(number) } else { u32::try_from(number).ok().and_then(abi::signal_text) };
    match known {
        Some(text) if of_error => text.into(),
        Some(text) => alloc::format!("{text}: {number}").into(),
        None => alloc::format!("Unknown {}: {number}", if of_error { "error" } else { "signal" }).into(),
    }
}
pub fn error_text(number: i32) -> Vec<u8> {
    said(number, true)
}
fn keep(text: &[u8]) -> *const u8 {
    let mut place = SAID.take();
    raw::give(place.as_mut_ptr(), 64, text);
    place.as_ptr()
}
pub extern "C" fn strerror(number: i32) -> *const u8 {
    keep(&said(number, true))
}
pub extern "C" fn strsignal(number: i32) -> *const u8 {
    keep(&said(number, false))
}
pub extern "C" fn strerror_r(number: i32, to: *mut u8, size: usize) -> i32 {
    let short = text_to(to, size, &said(number, true));
    if abi::message(number).is_none() { errno::EINVAL } else { short }
}

/// `_DefaultRuneLocale`: what each character is, and its other letter. A program
/// looks in it by itself.
#[repr(C, align(8))]
pub struct Runes([u32; 820]);
pub static RUNES: Shared<Runes> = Shared::new(Runes([0; 820]));
pub fn runes() -> *const () {
    (&raw const *RUNES.take()).cast()
}
const CLASSES: usize = 60 / 4;
const SMALL: usize = 1084 / 4;
const LARGE: usize = 2108 / 4;

pub fn begin() {
    let mut runes = RUNES.take();
    runes.0[0] = u32::from_le_bytes(*b"Rune");
    runes.0[1] = u32::from_le_bytes(*b"MagA");
    runes.0[2] = u32::from_le_bytes(*b"NONE");
    for c in 0..=255u8 {
        let n = usize::from(c);
        runes.0[CLASSES + n] = class(c);
        runes.0[SMALL + n] = c.to_ascii_lowercase().into();
        runes.0[LARGE + n] = c.to_ascii_uppercase().into();
    }
}
fn is(c: i32, what: u32) -> i32 {
    u8::try_from(c).map_or(0, |c| class(c) & what) as i32
}
/// `isalpha` and so on.
macro_rules! classes {
    ($($name:ident $what:expr;)*) => { $(pub extern "C" fn $name(c: i32) -> i32 { is(c, $what) })* };
}
classes! {
    isalpha 0x100; iscntrl 0x200; isdigit 0x400; isgraph 0x800; islower 0x1000; ispunct 0x2000; isspace 0x4000; isupper 0x8000;
    isxdigit 0x1_0000; isblank 0x2_0000; isprint 0x4_0000; isalnum 0x500;
}
pub extern "C" fn isascii(c: i32) -> i32 {
    i32::from((0..128).contains(&c))
}
pub extern "C" fn maskrune(c: i32, what: u64) -> i32 {
    is(c, what as u32)
}
pub extern "C" fn tolower(c: i32) -> i32 {
    u8::try_from(c).map_or(c, |c| c.to_ascii_lowercase().into())
}
pub extern "C" fn toupper(c: i32) -> i32 {
    u8::try_from(c).map_or(c, |c| c.to_ascii_uppercase().into())
}
/// Only C's own there is: others are said not to be.
pub extern "C" fn setlocale(_: i32, name: *const u8) -> *const u8 {
    if name.is_null() || matches!(text(name), b"" | b"C" | b"POSIX") { c"C".as_ptr().cast() } else { null() }
}

fn number(from: *const u8, end: *mut *const u8, base: i32, signed: bool) -> u64 {
    if !matches!(base, 0 | 2..=36) {
        maybe(end, from);
        fail(errno::EINVAL);
        return 0;
    }
    let (value, negative, over, used) = scan::whole(text(from), base as u32);
    maybe(end, from.wrapping_add(used));
    let over = over || signed && value > i64::MAX as u64 + u64::from(negative);
    if over {
        fail(errno::ERANGE);
        return if !signed { u64::MAX } else if negative { i64::MIN as u64 } else { i64::MAX as u64 };
    }
    if negative { value.wrapping_neg() } else { value }
}
pub extern "C" fn strtol(from: *const u8, end: *mut *const u8, base: i32) -> i64 {
    number(from, end, base, true) as i64
}
pub extern "C" fn strtoul(from: *const u8, end: *mut *const u8, base: i32) -> u64 {
    number(from, end, base, false)
}
pub extern "C" fn atoi(from: *const u8) -> i32 {
    strtol(from, null_mut(), 10) as i32
}
pub extern "C" fn atol(from: *const u8) -> i64 {
    strtol(from, null_mut(), 10)
}
pub extern "C" fn strtod(from: *const u8, end: *mut *const u8) -> f64 {
    let (value, used) = scan::point(text(from));
    maybe(end, from.wrapping_add(used));
    if value.is_infinite() && !bytes(from, used).iter().any(|c| matches!(c, b'n' | b'N')) {
        fail(errno::ERANGE);
    }
    value
}
pub extern "C" fn strtof(from: *const u8, end: *mut *const u8) -> f32 {
    strtod(from, end) as f32
}
pub extern "C" fn atof(from: *const u8) -> f64 {
    strtod(from, null_mut())
}
pub extern "C" fn abs(a: i32) -> i32 {
    a.wrapping_abs()
}
pub extern "C" fn labs(a: i64) -> i64 {
    a.wrapping_abs()
}
#[repr(C)]
pub struct Parts<T>(T, T);
pub extern "C" fn div(a: i32, b: i32) -> Parts<i32> {
    Parts(a.wrapping_div(b), a.wrapping_rem(b))
}
pub extern "C" fn ldiv(a: i64, b: i64) -> Parts<i64> {
    Parts(a.wrapping_div(b), a.wrapping_rem(b))
}

type Compare = extern "C" fn(*const u8, *const u8) -> i32;
type CompareWith = extern "C" fn(*mut u8, *const u8, *const u8) -> i32;

/// A heap's sort: it needs no more memory, and is never slow.
fn sort(from: *mut u8, count: usize, size: usize, compare: &dyn Fn(*const u8, *const u8) -> i32) {
    let one = |n: usize| from.wrapping_add(n * size);
    let swap = |a: usize, b: usize| {
        for n in 0..size {
            let (x, y) = (one(a).wrapping_add(n), one(b).wrapping_add(n));
            let was = get(x);
            put(x, get(y));
            put(y, was);
        }
    };
    let sink = |mut top: usize, end: usize| loop {
        let mut most = top;
        for below in [top * 2 + 1, top * 2 + 2] {
            if below < end && compare(one(most), one(below)) < 0 {
                most = below;
            }
        }
        if most == top {
            return;
        }
        swap(top, most);
        top = most;
    };
    for top in (0..count / 2).rev() {
        sink(top, count);
    }
    for end in (1..count).rev() {
        swap(0, end);
        sink(0, end);
    }
}
pub extern "C" fn qsort(from: *mut u8, count: usize, size: usize, compare: Compare) {
    sort(from, count, size, &|a, b| compare(a, b));
}
pub extern "C" fn qsort_r(from: *mut u8, count: usize, size: usize, with: *mut u8, compare: CompareWith) {
    sort(from, count, size, &|a, b| compare(with, a, b));
}
/// One that keeps what is alike in its order.
pub extern "C" fn mergesort(from: *mut u8, count: usize, size: usize, compare: Compare) -> i32 {
    let old: Vec<u8> = bytes(from, count * size).into();
    let mut order: Vec<usize> = (0..count).collect();
    let one = |n: usize| old.as_ptr().wrapping_add(n * size);
    order.sort_by(|&a, &b| compare(one(a), one(b)).cmp(&0));
    for (to, n) in order.into_iter().enumerate() {
        room(from.wrapping_add(to * size), size).copy_from_slice(&old[n * size..(n + 1) * size]);
    }
    0
}
pub extern "C" fn bsearch(key: *const u8, from: *const u8, count: usize, size: usize, compare: Compare) -> *const u8 {
    let (mut low, mut high) = (0, count);
    while low < high {
        let middle = (low + high) / 2;
        let one = from.wrapping_add(middle * size);
        match compare(key, one).cmp(&0) {
            Ordering::Equal => return one,
            Ordering::Less => high = middle,
            Ordering::Greater => low = middle + 1,
        }
    }
    null()
}

static SEED: AtomicU64 = AtomicU64::new(1);
/// The rows of numbers of Apple's `rand`, from the same seed the same.
pub extern "C" fn rand() -> i32 {
    let next = SEED.load(Relaxed) * 16807 % 0x7fff_ffff;
    SEED.store(next, Relaxed);
    next as i32
}
pub extern "C" fn srand(seed: u32) {
    SEED.store(u64::from(seed) % 0x7fff_ffff, Relaxed);
}
pub extern "C" fn random() -> i64 {
    rand().into()
}
pub fn fill(to: *mut u8, count: usize) -> Result<(), i32> {
    let mut done = 0;
    while done < count {
        done += sys!(318, to.wrapping_add(done), count - done, 0)? as usize;
    }
    Ok(())
}
pub extern "C" fn arc4random_buf(to: *mut u8, count: usize) {
    if fill(to, count).is_err() {
        crate::stop("there are no random numbers to be had");
    }
}
pub extern "C" fn arc4random() -> u32 {
    let mut value = 0u32;
    arc4random_buf((&raw mut value).cast(), 4);
    value
}
pub extern "C" fn arc4random_uniform(below: u32) -> u32 {
    if below < 2 {
        return 0;
    }
    // Those that would make some more likely than others are not taken.
    let least = below.wrapping_neg() % below;
    loop {
        let value = arc4random();
        if value >= least {
            return value % below;
        }
    }
}
/// Common Crypto's: 0 always, as there are always enough.
pub extern "C" fn random_bytes(to: *mut u8, count: usize) -> i32 {
    arc4random_buf(to, count);
    0
}
pub extern "C" fn getentropy(to: *mut u8, count: usize) -> i32 {
    if count > 256 {
        return fail(errno::EIO) as i32;
    }
    fill(to, count).map_or_else(|errno| fail(errno) as i32, |()| 0)
}
