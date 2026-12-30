//! Who uses the machine: there is one, whom WolfOS lets in before any program
//! runs.

use alloc::vec::Vec;
use core::ptr::null_mut;

use crate::{
    lock::Shared,
    process,
    raw::{self, put, room, text},
    sys::{sys, told},
};
use wolfos_macho::abi::errno;

fn number(call: u64) -> u32 {
    sys!(call).unwrap_or(0) as u32
}
pub extern "C" fn getuid() -> u32 {
    number(102)
}
pub extern "C" fn geteuid() -> u32 {
    number(107)
}
pub extern "C" fn getgid() -> u32 {
    number(104)
}
pub extern "C" fn getegid() -> u32 {
    number(108)
}
pub extern "C" fn setuid(person: u32) -> i32 {
    told(sys!(105, person)) as i32
}
pub extern "C" fn setgid(group: u32) -> i32 {
    told(sys!(106, group)) as i32
}
pub extern "C" fn setgroups(count: i32, groups: *const u32) -> i32 {
    told(sys!(116, count, groups)) as i32
}
pub extern "C" fn getgroups(count: i32, to: *mut u32) -> i32 {
    if count > 0 {
        put(to, getgid());
    }
    1
}

/// `struct passwd`: name, password, numbers, when that has to change, class,
/// full name, home, shell, end of it.
const PERSON: usize = 72;
/// `struct group`: name, password, number, members.
const GROUP: usize = 32;

/// Lay the texts out in the room given, and the record that points to them.
fn give(to: *mut u8, size: usize, place: *mut u8, most: usize, texts: &[&[u8]], record: impl Fn(&[u64]) -> Vec<u64>) -> i32 {
    if texts.iter().map(|t| t.len() + 1).sum::<usize>() > most {
        return errno::ERANGE;
    }
    let (mut at, mut places) = (place, Vec::new());
    for text in texts {
        places.push(at as u64);
        raw::give(at, text.len() + 1, text);
        at = at.wrapping_add(text.len() + 1);
    }
    let words: Vec<u8> = record(&places).iter().flat_map(|w| w.to_ne_bytes()).collect();
    room(to, size).copy_from_slice(&words[..size]);
    0
}
fn name() -> Vec<u8> {
    process::variable(b"USER").map_or_else(|| b"wolf".into(), Vec::from)
}
fn person(to: *mut u8, place: *mut u8, size: usize) -> i32 {
    let (name, home) = (name(), process::variable(b"HOME").map_or_else(|| b"/".into(), Vec::from));
    let numbers = u64::from(getuid()) | u64::from(getgid()) << 32;
    give(to, PERSON, place, size, &[&name, b"*", b"", &name, &home, b"/bin/sh"], |at| [at[0], at[1], numbers, 0, at[2], at[3], at[4], at[5], 0].into())
}
fn group(to: *mut u8, place: *mut u8, size: usize) -> i32 {
    // The empty list of members needs an address that is a multiple of 8.
    let skip = (place as usize).next_multiple_of(8) - place as usize;
    if size < skip + 8 {
        return errno::ERANGE;
    }
    let list = place.wrapping_add(skip);
    put(list.cast(), 0u64);
    give(to, GROUP, list.wrapping_add(8), size - skip - 8, &[&name(), b"*"], |at| [at[0], at[1], getgid().into(), list as u64].into())
}
fn found(is: bool, to: *mut u8, result: *mut *mut u8, fill: impl FnOnce() -> i32) -> i32 {
    // One that is not there is no mistake.
    let answer = if is { fill() } else { 0 };
    put(result, if is && answer == 0 { to } else { null_mut() });
    answer
}
pub extern "C" fn getpwuid_r(number: u32, to: *mut u8, place: *mut u8, size: usize, result: *mut *mut u8) -> i32 {
    found(number == getuid(), to, result, || person(to, place, size))
}
pub extern "C" fn getpwnam_r(who: *const u8, to: *mut u8, place: *mut u8, size: usize, result: *mut *mut u8) -> i32 {
    found(text(who) == name(), to, result, || person(to, place, size))
}
pub extern "C" fn getgrgid_r(number: u32, to: *mut u8, place: *mut u8, size: usize, result: *mut *mut u8) -> i32 {
    found(number == getgid(), to, result, || group(to, place, size))
}
pub extern "C" fn getgrnam_r(which: *const u8, to: *mut u8, place: *mut u8, size: usize, result: *mut *mut u8) -> i32 {
    found(text(which) == name(), to, result, || group(to, place, size))
}

/// For those that are given no room.
#[repr(C, align(8))]
struct Place([u8; PERSON + GROUP], [u8; 2048]);
static PLACE: Shared<Place> = Shared::new(Place([0; PERSON + GROUP], [0; 2048]));
fn kept(at: usize, fill: impl FnOnce(*mut u8, *mut u8, usize, *mut *mut u8) -> i32) -> *mut u8 {
    let mut place = PLACE.take();
    let mut result = null_mut();
    let to = place.0.as_mut_ptr().wrapping_add(at);
    let texts = place.1.as_mut_ptr().wrapping_add(at / PERSON * 1024);
    fill(to, texts, 1024, &mut result);
    result
}
pub extern "C" fn getpwuid(number: u32) -> *mut u8 {
    kept(0, |to, place, size, result| getpwuid_r(number, to, place, size, result))
}
pub extern "C" fn getpwnam(who: *const u8) -> *mut u8 {
    kept(0, |to, place, size, result| getpwnam_r(who, to, place, size, result))
}
pub extern "C" fn getgrgid(number: u32) -> *mut u8 {
    kept(PERSON, |to, place, size, result| getgrgid_r(number, to, place, size, result))
}
pub extern "C" fn getgrnam(which: *const u8) -> *mut u8 {
    kept(PERSON, |to, place, size, result| getgrnam_r(which, to, place, size, result))
}
