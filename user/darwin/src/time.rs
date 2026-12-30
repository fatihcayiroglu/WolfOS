//! Clocks and dates. There is only UTC: WolfOS tells its programs no zone.

use alloc::vec::Vec;
use core::ptr::null_mut;

use crate::{
    lock::Shared,
    raw::{self, get, maybe, put},
    sys::{fail, sys, told},
};
use wolfos_macho::{
    abi::errno,
    date::{self, Tm},
};

const SECOND: i64 = 1_000_000_000;

pub fn nanoseconds(time: [i64; 2]) -> u64 {
    time[0].saturating_mul(SECOND).saturating_add(time[1]).max(0) as u64
}
/// One of Linux' clocks: 0 the date, 1 how long it runs.
pub fn now(clock: i32) -> u64 {
    let mut time = [0i64; 2];
    let _ = sys!(228, clock, time.as_mut_ptr());
    nanoseconds(time)
}
fn clock(darwin: i32) -> Option<i32> {
    Some(match darwin {
        0 => 0,
        4..=6 | 8 | 9 => 1,
        12 => 2,
        16 => 3,
        _ => return None,
    })
}
pub extern "C" fn clock_gettime(which: i32, to: *mut [i64; 2]) -> i32 {
    match clock(which) {
        Some(linux) => told(sys!(228, linux, to)) as i32,
        None => fail(errno::EINVAL) as i32,
    }
}
pub extern "C" fn clock_getres(which: i32, to: *mut [i64; 2]) -> i32 {
    match clock(which) {
        Some(linux) => told(sys!(229, linux, to)) as i32,
        None => fail(errno::EINVAL) as i32,
    }
}
pub extern "C" fn clock_gettime_nsec_np(which: i32) -> u64 {
    clock(which).map_or(0, now)
}
pub extern "C" fn mach_absolute_time() -> u64 {
    now(1)
}
/// Its time is counted in nanoseconds.
pub extern "C" fn mach_timebase_info(to: *mut [u32; 2]) -> i32 {
    put(to, [1, 1]);
    0
}
/// Its microseconds have four bytes, and what follows them is not used.
pub extern "C" fn gettimeofday(to: *mut [i64; 2], _: *mut u8) -> i32 {
    let time = now(0) as i64;
    maybe(to, [time / SECOND, time % SECOND / 1000]);
    0
}
pub extern "C" fn time(to: *mut i64) -> i64 {
    let time = now(0) as i64 / SECOND;
    maybe(to, time);
    time
}
/// How long the process computed, in millionths.
pub extern "C" fn clock_used() -> u64 {
    now(2) / 1000
}
pub extern "C" fn nanosleep(time: *const [i64; 2], left: *mut [i64; 2]) -> i32 {
    told(sys!(35, time, left)) as i32
}
fn rest(time: [i64; 2]) -> [i64; 2] {
    let mut left = [0; 2];
    if sys!(35, time.as_ptr(), left.as_mut_ptr()).is_ok() {
        return [0; 2];
    }
    left
}
pub extern "C" fn sleep(seconds: u32) -> u32 {
    rest([seconds.into(), 0])[0] as u32
}
pub extern "C" fn usleep(time: u32) -> i32 {
    rest([i64::from(time / 1_000_000), i64::from(time % 1_000_000) * 1000]);
    0
}

fn zone() -> usize {
    c"UTC".as_ptr() as usize
}
pub extern "C" fn gmtime_r(time: *const i64, to: *mut Tm) -> *mut Tm {
    let Some(tm) = date::split(get(time)) else {
        fail(errno::EOVERFLOW);
        return null_mut();
    };
    put(to, Tm { zone: zone(), ..tm });
    to
}
static LAST: Shared<Tm> = Shared::new(Tm { sec: 0, min: 0, hour: 0, mday: 0, mon: 0, year: 0, wday: 0, yday: 0, isdst: 0, gmtoff: 0, zone: 0 });
/// The same place for all, as C has it.
pub extern "C" fn gmtime(time: *const i64) -> *mut Tm {
    gmtime_r(time, &raw mut *LAST.take())
}
pub extern "C" fn tzset() {}
pub extern "C" fn timegm(tm: *mut Tm) -> i64 {
    let seconds = date::join(&get(tm));
    match date::split(seconds) {
        Some(whole) => {
            put(tm, Tm { zone: zone(), ..whole });
            seconds
        }
        None => fail(errno::EOVERFLOW),
    }
}
pub extern "C" fn difftime(a: i64, b: i64) -> f64 {
    (a - b) as f64
}
pub extern "C" fn strftime(to: *mut u8, size: usize, form: *const u8, tm: *const Tm) -> usize {
    let tm = get(tm);
    let zone = if tm.zone == 0 { &b"UTC"[..] } else { raw::text(tm.zone as *const u8) };
    let text = date::write(raw::text(form), &tm, core::str::from_utf8(zone).unwrap_or("UTC"));
    if text.len() < size && raw::give(to, size, &text) { text.len() } else { 0 }
}
pub extern "C" fn strptime(text: *const u8, form: *const u8, tm: *mut Tm) -> *const u8 {
    let mut own = get(tm);
    match date::read(raw::text(text), raw::text(form), &mut own) {
        Some(count) => {
            put(tm, own);
            text.wrapping_add(count)
        }
        None => core::ptr::null(),
    }
}
static TEXT: Shared<[u8; 32]> = Shared::new([0; 32]);
fn as_text(tm: &Tm, to: *mut u8) -> *mut u8 {
    let text: Vec<u8> = date::write(b"%a %b %e %H:%M:%S %Y\n", tm, "UTC");
    raw::give(to, 26, &text);
    to
}
pub extern "C" fn asctime_r(tm: *const Tm, to: *mut u8) -> *mut u8 {
    as_text(&get(tm), to)
}
pub extern "C" fn asctime(tm: *const Tm) -> *mut u8 {
    as_text(&get(tm), TEXT.take().as_mut_ptr())
}
pub extern "C" fn ctime_r(time: *const i64, to: *mut u8) -> *mut u8 {
    match date::split(get(time)) {
        Some(tm) => as_text(&tm, to),
        None => null_mut(),
    }
}
pub extern "C" fn ctime(time: *const i64) -> *mut u8 {
    ctime_r(time, TEXT.take().as_mut_ptr())
}

/// `CFTimeZone`, of which there is one: programs ask for its name.
static SYSTEM: [u64; 2] = [0; 2];
pub extern "C" fn zone_of_system() -> *const u64 {
    SYSTEM.as_ptr()
}
pub extern "C" fn zone_name(_: *const u64) -> *const u8 {
    c"UTC".as_ptr().cast()
}
/// `CFString`: the only one is that name.
pub extern "C" fn string_length(_: *const u8) -> i64 {
    3
}
/// In every encoding that has ASCII it is the same.
pub extern "C" fn string_pointer(text: *const u8, encoding: u32) -> *const u8 {
    if matches!(encoding, 0 | 0x600 | 0x201 | 0x800_0100) { text } else { core::ptr::null() }
}
/// The bytes of a part: how many characters there was room for.
#[allow(clippy::too_many_arguments)] // Apple's function has as many.
pub extern "C" fn string_bytes(text: *const u8, from: i64, count: i64, encoding: u32, _: u8, _: bool, to: *mut u8, most: i64, used: *mut i64) -> i64 {
    if string_pointer(text, encoding).is_null() || from < 0 || count < 0 || from + count > 3 {
        return 0;
    }
    let count = if to.is_null() { count } else { count.min(most.max(0)) };
    if !to.is_null() {
        raw::room(to, count as usize).copy_from_slice(raw::bytes(text.wrapping_add(from as usize), count as usize));
    }
    maybe(used, count);
    count
}
pub extern "C" fn release(_: *const u8) {}

/// `setitimer` and `alarm` are Linux' own.
pub extern "C" fn setitimer(which: i32, new: *const u8, old: *mut u8) -> i32 {
    told(sys!(38, which, new, old)) as i32
}
pub extern "C" fn alarm(seconds: u32) -> u32 {
    sys!(37, seconds).unwrap_or(0) as u32
}
