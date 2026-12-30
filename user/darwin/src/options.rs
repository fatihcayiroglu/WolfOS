//! `getopt` and `getopt_long`: a program's words, taken apart as BSD does it.
//! The first word that is no option ends them.

use alloc::{format, string::String};
use core::cell::UnsafeCell;

use crate::{
    process,
    raw::{get, put, text},
    sys,
};

/// What a program sees and may set; only its thread that calls `getopt` does.
pub struct Seen<T>(UnsafeCell<T>);
// SAFETY: as above: the program sees to it.
unsafe impl<T> Sync for Seen<T> {}
impl<T: Copy> Seen<T> {
    pub const fn at(&self) -> *mut T {
        self.0.get()
    }
}
pub static WORD: Seen<*const u8> = Seen(UnsafeCell::new(core::ptr::null()));
pub static NEXT: Seen<i32> = Seen(UnsafeCell::new(1));
pub static SAY: Seen<i32> = Seen(UnsafeCell::new(1));
pub static WHICH: Seen<i32> = Seen(UnsafeCell::new(0));
pub static AGAIN: Seen<i32> = Seen(UnsafeCell::new(0));
/// How far it is in a word with several letters.
static LETTER: Seen<usize> = Seen(UnsafeCell::new(0));

/// `struct option`
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Long {
    name: *const u8,
    has_word: i32,
    flag: *mut i32,
    value: i32,
}
type Words = *const *const u8;

/// What is wrong, unless the program wants to say it itself.
fn wrong(short: &[u8], what: &str) -> i32 {
    if get(SAY.at()) != 0 && short.first() != Some(&b':') {
        let _ = sys::write_all(2, format!("{}: {what}\n", String::from_utf8_lossy(text(process::getprogname()))).as_bytes());
    }
    b'?'.into()
}
fn missing(short: &[u8], what: &str) -> i32 {
    let answer = wrong(short, what);
    if short.first() == Some(&b':') { b':'.into() } else { answer }
}

pub extern "C" fn getopt(count: i32, words: Words, short: *const u8) -> i32 {
    getopt_long(count, words, short, core::ptr::null(), core::ptr::null_mut())
}
pub extern "C" fn getopt_long(count: i32, words: Words, short: *const u8, long: *const Long, which: *mut i32) -> i32 {
    let short = text(short);
    if get(AGAIN.at()) != 0 || get(NEXT.at()) == 0 {
        put(AGAIN.at(), 0);
        put(NEXT.at(), get(NEXT.at()).max(1));
        put(LETTER.at(), 0);
    }
    put(WORD.at(), core::ptr::null());
    let next = get(NEXT.at());
    let word = |n: i32| get(words.wrapping_add(n as usize));
    if next >= count || word(next).is_null() {
        return -1;
    }
    let (at, all) = (word(next), text(word(next)));
    if get(LETTER.at()) == 0 {
        if all.len() < 2 || all[0] != b'-' {
            return -1;
        }
        if all == b"--" {
            put(NEXT.at(), next + 1);
            return -1;
        }
        if all[1] == b'-' && !long.is_null() {
            put(NEXT.at(), next + 1);
            return by_name(count, words, short, long, which, at, &all[2..]);
        }
        put(LETTER.at(), 1);
    }
    let place = get(LETTER.at());
    let letter = all[place];
    let end = place + 1 == all.len();
    let forward = |by: i32| {
        put(LETTER.at(), 0);
        put(NEXT.at(), next + by);
    };
    let shown = char::from(letter);
    put(WHICH.at(), letter.into());
    let known = short.iter().skip(usize::from(matches!(short.first(), Some(b':' | b'+' | b'-')))).position(|&s| s == letter && letter != b':');
    let Some(known) = known else {
        if end { forward(1) } else { put(LETTER.at(), place + 1) }
        return wrong(short, &format!("illegal option -- {shown}"));
    };
    let behind = &short[known + usize::from(matches!(short.first(), Some(b':' | b'+' | b'-'))) + 1..];
    match (behind.starts_with(b":"), behind.starts_with(b"::")) {
        (false, _) => {
            if end { forward(1) } else { put(LETTER.at(), place + 1) }
        }
        _ if !end => {
            put(WORD.at(), at.wrapping_add(place + 1));
            forward(1);
        }
        // It may be there, but only in the same word.
        (_, true) => forward(1),
        _ if next + 1 < count => {
            put(WORD.at(), word(next + 1));
            forward(2);
        }
        _ => {
            forward(1);
            return missing(short, &format!("option requires an argument -- {shown}"));
        }
    }
    letter.into()
}

fn by_name(count: i32, words: Words, short: &[u8], long: *const Long, which: *mut i32, at: *const u8, given: &[u8]) -> i32 {
    let (name, value) = match given.iter().position(|&b| b == b'=') {
        Some(n) => (&given[..n], Some(at.wrapping_add(2 + n + 1))),
        None => (given, None),
    };
    let shown = String::from_utf8_lossy(name);
    let all = || (0..).map(|n| (n, get(long.wrapping_add(n)))).take_while(|(_, l)| !l.name.is_null());
    // Its whole name, or as much of it as only one has.
    let mut some = all().filter(|(_, l)| text(l.name).starts_with(name));
    let found = all().find(|(_, l)| text(l.name) == name).or_else(|| match (some.next(), some.next()) {
        (Some(one), None) => Some(one),
        _ => None,
    });
    put(WHICH.at(), 0);
    let Some((n, one)) = found else {
        let many = all().any(|(_, l)| text(l.name).starts_with(name));
        return wrong(short, &if many { format!("option `{shown}' is ambiguous") } else { format!("unrecognized option `--{shown}'") });
    };
    put(WHICH.at(), one.value);
    match (one.has_word, value) {
        (0, Some(_)) => return wrong(short, &format!("option `--{shown}' doesn't allow an argument")),
        (_, Some(at)) => put(WORD.at(), at),
        (1, None) => {
            let next = get(NEXT.at());
            if next >= count {
                return missing(short, &format!("option `--{shown}' requires an argument"));
            }
            put(WORD.at(), get(words.wrapping_add(next as usize)));
            put(NEXT.at(), next + 1);
        }
        _ => {}
    }
    crate::raw::maybe(which, n as i32);
    if one.flag.is_null() {
        return one.value;
    }
    put(one.flag, one.value);
    0
}
