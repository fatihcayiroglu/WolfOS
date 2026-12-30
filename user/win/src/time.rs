//! Windows' clocks.

use crate::Word;
use crate::thread::set_error;
use wolfos::Date;

/// From 1601 to 1970, in seconds; Windows counts 100 ns from the first.
const TO_1970: u64 = 11_644_473_600;

pub fn from_unix(seconds: u64) -> u64 {
    (seconds + TO_1970) * 10_000_000
}
pub fn to_unix(time: u64) -> u64 {
    (time / 10_000_000).saturating_sub(TO_1970)
}

/// The time now. WolfOS says it in seconds; in between, ticks are counted.
pub fn file_time() -> u64 {
    static START: crate::global::Global<Option<(u64, u64)>> = crate::global::Global::new(None);
    let ticks = wolfos::ticks();
    let now = wolfos::time().unwrap_or(0) * 100;
    let mut start = START.get();
    let (from, at) = *start.get_or_insert((now, ticks));
    let mut counted = from + (ticks - at);
    // The clock was set, or runs otherwise: never more than a second apart.
    if counted < now || counted >= now + 200 {
        *start = Some((now, ticks));
        counted = now;
    }
    TO_1970 * 10_000_000 + counted * 100_000
}

pub extern "win64" fn system_time_as_file_time(to: *mut u64) {
    // SAFETY: the program's, which may lie at any 4 bytes.
    unsafe { to.write_unaligned(file_time()) }
}

pub extern "win64" fn counter(to: *mut u64) -> u32 {
    // SAFETY: as above.
    unsafe { to.write_unaligned(wolfos::ticks() * 100_000) }
    1
}
pub extern "win64" fn counter_frequency(to: *mut u64) -> u32 {
    // SAFETY: as above.
    unsafe { to.write_unaligned(10_000_000) }
    1
}
pub extern "win64" fn tick_count() -> u32 {
    tick_count_64() as u32
}
pub extern "win64" fn tick_count_64() -> u64 {
    wolfos::ticks() * 10
}

/// SYSTEMTIME: year, month, weekday, day, hour, minute, second, milliseconds.
type Parts = [u16; 8];

fn parts(time: u64) -> Parts {
    let seconds = to_unix(time);
    let d = Date::at(seconds);
    // 1 January 1970 was a Thursday.
    let weekday = (seconds / 86_400 + 4) % 7;
    [d.year as u16, d.month as u16, weekday as u16, d.day as u16, d.hour as u16, d.minute as u16, d.second as u16, (time / 10_000 % 1000) as u16]
}

/// How far local time is from UTC, in seconds.
pub fn zone() -> i64 {
    match (wolfos::time(), wolfos::local_time()) {
        (Ok(utc), Ok(local)) => (local as i64 - utc as i64 + 30).div_euclid(60) * 60,
        _ => 0,
    }
}

pub extern "win64" fn system_time(to: *mut Parts) {
    // SAFETY: the program's.
    unsafe { to.write_unaligned(parts(file_time())) }
}
pub extern "win64" fn local_time(to: *mut Parts) {
    // SAFETY: the program's.
    unsafe { to.write_unaligned(parts(file_time().wrapping_add_signed(zone() * 10_000_000))) }
}
pub extern "win64" fn file_to_system(from: *const u64, to: *mut Parts) -> u32 {
    // SAFETY: the program's.
    unsafe { to.write_unaligned(parts(from.read_unaligned())) }
    1
}
pub extern "win64" fn file_to_local(from: *const u64, to: *mut u64) -> u32 {
    // SAFETY: the program's.
    unsafe { to.write_unaligned(from.read_unaligned().wrapping_add_signed(zone() * 10_000_000)) }
    1
}
pub extern "win64" fn system_to_local(_zone: Word, from: *const Parts, to: *mut Parts) -> u32 {
    let mut time = 0;
    if system_to_file(from, &mut time) == 0 {
        return 0;
    }
    // SAFETY: the program's.
    unsafe { to.write_unaligned(parts(time.wrapping_add_signed(zone() * 10_000_000))) }
    1
}
pub extern "win64" fn system_to_file(from: *const Parts, to: *mut u64) -> u32 {
    // SAFETY: the program's.
    let [year, month, _, day, hour, minute, second, milliseconds] = unsafe { from.read_unaligned() }.map(u64::from);
    if !(1601..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 59 {
        set_error(87);
        return 0;
    }
    // Days from 1 March, so that a leap day is a year's last.
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = y * 365 + y / 4 - y / 100 + y / 400 + (m * 153 + 2) / 5 + day - 1;
    // The same for 1 January 1601.
    let first = 1600 * 365 + 400 - 16 + 4 + 306;
    let seconds = (days - first) * 86_400 + hour * 3600 + minute * 60 + second;
    // SAFETY: the program's.
    unsafe { to.write_unaligned(seconds * 10_000_000 + milliseconds * 10_000) };
    1
}

/// `GetTimeZoneInformation`: 0, summer and winter are not told apart; the bias
/// is what is to be added to get UTC, in minutes.
pub extern "win64" fn time_zone(to: *mut u8) -> u32 {
    // SAFETY: a TIME_ZONE_INFORMATION of 172 bytes.
    unsafe {
        to.write_bytes(0, 172);
        to.cast::<i32>().write_unaligned((-zone() / 60) as i32);
        for (n, unit) in "WolfOS".encode_utf16().enumerate() {
            to.add(4 + n * 2).cast::<u16>().write_unaligned(unit);
        }
    }
    0
}

pub extern "win64" fn compare(a: *const u64, b: *const u64) -> i32 {
    crate::raw::get(a).cmp(&crate::raw::get(b)) as i32
}

/// The time given, or now, as `picture` says.
fn written(time: *const Parts, picture: Option<alloc::string::String>, or: &str, date: bool) -> Option<alloc::string::String> {
    let mut now = Parts::default();
    if time.is_null() {
        local_time(&mut now);
    } else {
        now = crate::raw::get(time);
        // The weekday is worked out, not believed.
        let mut known = 0;
        if date && system_to_file(&now, &mut known) == 0 {
            return None;
        }
        if date {
            now[2] = parts(known)[2];
        } else {
            // A program may leave the date out of a time.
            (now[1], now[2]) = (1, 0);
        }
    }
    let text = wolfos_winpe::dates::written(picture.as_deref().unwrap_or(or), &now, date);
    if text.is_none() {
        set_error(87);
    }
    text
}
/// Answers how much it is with its zero.
fn hand_over<T: Copy + Default>(units: &[T], to: *mut T, room: i32) -> i32 {
    if room == 0 {
        return units.len() as i32 + 1;
    }
    if units.len() >= room as usize {
        set_error(122);
        return 0;
    }
    crate::raw::give(to, units);
    units.len() as i32 + 1
}
fn date_picture(flags: u32) -> &'static str {
    // DATE_LONGDATE, DATE_YEARMONTH
    if flags & 2 != 0 { "dddd, MMMM d, yyyy" } else if flags & 8 != 0 { "MMMM yyyy" } else { "M/d/yyyy" }
}
fn time_picture(flags: u32) -> &'static str {
    // TIME_NOMINUTESORSECONDS, NOSECONDS, NOTIMEMARKER, FORCE24HOURFORMAT
    match (flags & 1 != 0, flags & 2 != 0, flags & 4 != 0, flags & 8 != 0) {
        (true, _, true, false) => "h",
        (true, _, false, false) => "h tt",
        (true, _, true, true) => "H",
        (true, _, false, true) => "H tt",
        (_, true, true, false) => "h:mm",
        (_, true, false, false) => "h:mm tt",
        (_, true, true, true) => "H:mm",
        (_, true, false, true) => "H:mm tt",
        (_, _, true, false) => "h:mm:ss",
        (_, _, false, false) => "h:mm:ss tt",
        (_, _, true, true) => "H:mm:ss",
        (_, _, false, true) => "H:mm:ss tt",
    }
}
macro_rules! written_as {
    ($($wide:ident $narrow:ident $by_name:ident $picture:ident $date:literal;)*) => {$(
        pub extern "win64" fn $wide(_language: u32, flags: u32, time: *const Parts, picture: *const u16, to: *mut u16, room: i32) -> i32 {
            let text = written(time, crate::text::maybe_wide(picture), $picture(flags), $date);
            text.map_or(0, |t| hand_over(&t.encode_utf16().collect::<alloc::vec::Vec<_>>(), to, room))
        }
        pub extern "win64" fn $narrow(_language: u32, flags: u32, time: *const Parts, picture: *const u8, to: *mut u8, room: i32) -> i32 {
            written(time, crate::text::maybe_narrow(picture), $picture(flags), $date).map_or(0, |t| hand_over(t.as_bytes(), to, room))
        }
        pub extern "win64" fn $by_name(_language: Word, flags: u32, time: *const Parts, picture: *const u16, to: *mut u16, room: i32) -> i32 {
            $wide(0, flags, time, picture, to, room)
        }
    )*};
}
written_as! {
    date_w date_a date_ex date_picture true;
    time_w time_a time_ex time_picture false;
}

pub extern "win64" fn local_to_file(from: *const u64, to: *mut u64) -> u32 {
    crate::raw::put(to, crate::raw::get(from).wrapping_add_signed(-zone() * 10_000_000));
    1
}
/// A file's time as DOS has it: a date and a time of 16 bits each, of 1980 to
/// 2107, in steps of two seconds.
pub extern "win64" fn file_to_dos(from: *const u64, date: *mut u16, time: *mut u16) -> u32 {
    // Archives name the even second after one that is not.
    let up = crate::raw::get(from).saturating_add(19_999_999);
    let [year, month, _, day, hour, minute, second, _] = parts(up);
    if !(1980..=2107).contains(&year) {
        set_error(87);
        return 0;
    }
    crate::raw::put(date, (year - 1980) << 9 | month << 5 | day);
    crate::raw::put(time, hour << 11 | minute << 5 | second / 2);
    1
}
pub extern "win64" fn dos_to_file(date: u16, time: u16, to: *mut u64) -> u32 {
    let parts: Parts = [1980 + (date >> 9), date >> 5 & 15, 0, date & 31, time >> 11, time >> 5 & 63, (time & 31) * 2, 0];
    system_to_file(&parts, to)
}
