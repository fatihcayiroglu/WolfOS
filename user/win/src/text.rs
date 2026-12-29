//! Text between Windows' UTF-16 and UTF-8. The code page of this Windows is
//! UTF-8 (65001), which its programs may choose too: the functions that take
//! bytes take UTF-8.

use alloc::{string::String, vec::Vec};

use crate::files::error::*;
use crate::thread;

pub const UTF8: u32 = 65001;

/// A NUL-terminated string of the program's.
pub fn bytes(at: *const u8) -> Vec<u8> {
    if at.is_null() {
        return Vec::new();
    }
    // SAFETY: the program says that it ends with a zero.
    (0..).map(|n| unsafe { at.add(n).read() }).take_while(|&b| b != 0).collect()
}

pub fn narrow(at: *const u8) -> String {
    match String::from_utf8(bytes(at)) {
        Ok(text) => text,
        Err(wrong) => String::from_utf8_lossy(wrong.as_bytes()).into_owned(),
    }
}

pub fn units(at: *const u16) -> Vec<u16> {
    if at.is_null() {
        return Vec::new();
    }
    // SAFETY: as in `bytes`.
    (0..).map(|n| unsafe { at.add(n).read_unaligned() }).take_while(|&u| u != 0).collect()
}

pub fn wide(at: *const u16) -> String {
    String::from_utf16_lossy(&units(at))
}

/// Text that may be left out.
pub fn maybe_wide(at: *const u16) -> Option<String> {
    (!at.is_null()).then(|| wide(at))
}
pub fn maybe_narrow(at: *const u8) -> Option<String> {
    (!at.is_null()).then(|| narrow(at))
}

/// Give `text` as the functions do that answer its length: without the zero at
/// its end if it fits, and otherwise how much room it needs with it.
pub fn give<T: Copy>(text: &[T], zero: T, to: *mut T, room: usize) -> u32 {
    if room <= text.len() {
        thread::set_error(INSUFFICIENT_BUFFER);
        return text.len() as u32 + 1;
    }
    // SAFETY: the program says that there is so much room.
    unsafe {
        to.copy_from_nonoverlapping(text.as_ptr(), text.len());
        to.add(text.len()).write(zero);
    }
    text.len() as u32
}

pub fn give_narrow(text: &str, to: *mut u8, room: usize) -> u32 {
    give(text.as_bytes(), 0, to, room)
}

pub fn give_wide(text: &str, to: *mut u16, room: usize) -> u32 {
    give(&text.encode_utf16().collect::<Vec<u16>>(), 0, to, room)
}

/// `count` of the program's, or up to the zero (with it) for -1.
fn counted<T: Copy + Default + PartialEq>(at: *const T, count: i32) -> Vec<T> {
    // SAFETY: the program says how many there are.
    let get = |n: usize| unsafe { at.add(n).read_unaligned() };
    if count >= 0 {
        return (0..count as usize).map(get).collect();
    }
    let mut all = Vec::new();
    loop {
        let one = get(all.len());
        all.push(one);
        if one == T::default() {
            return all;
        }
    }
}

/// What both conversions answer: how many, written if there is room for any.
fn converted<T: Copy>(from: &[T], to: *mut T, room: i32) -> i32 {
    if room != 0 {
        if (room as usize) < from.len() {
            thread::set_error(INSUFFICIENT_BUFFER);
            return 0;
        }
        // SAFETY: the program says that there is so much room.
        unsafe { to.copy_from_nonoverlapping(from.as_ptr(), from.len()) };
    }
    from.len() as i32
}

/// Whether a code page is one there is here. All are taken for UTF-8 but
/// Latin 1, where a byte is a character.
fn latin(page: u32) -> bool {
    matches!(page, 1252 | 28591)
}

pub extern "win64" fn multi_byte_to_wide(page: u32, flags: u32, from: *const u8, count: i32, to: *mut u16, room: i32) -> i32 {
    if from.is_null() || count == 0 || room < 0 {
        thread::set_error(INVALID_PARAMETER);
        return 0;
    }
    let bytes = counted(from, count);
    let text: Vec<u16> = if latin(page) {
        bytes.iter().map(|&b| u16::from(b)).collect()
    } else {
        let text = String::from_utf8_lossy(&bytes);
        // MB_ERR_INVALID_CHARS
        if flags & 8 != 0 && core::str::from_utf8(&bytes).is_err() {
            thread::set_error(1113);
            return 0;
        }
        text.encode_utf16().collect()
    };
    converted(&text, to, room)
}

#[allow(clippy::too_many_arguments)]
pub extern "win64" fn wide_to_multi_byte(
    page: u32,
    flags: u32,
    from: *const u16,
    count: i32,
    to: *mut u8,
    room: i32,
    _other: *const u8,
    replaced: *mut u32,
) -> i32 {
    if from.is_null() || count == 0 || room < 0 {
        thread::set_error(INVALID_PARAMETER);
        return 0;
    }
    let units = counted(from, count);
    // WC_ERR_INVALID_CHARS
    if flags & 0x80 != 0 && String::from_utf16(&units).is_err() {
        thread::set_error(1113);
        return 0;
    }
    let mut lost = false;
    let bytes: Vec<u8> = if latin(page) {
        units.iter().map(|&u| u8::try_from(u).unwrap_or_else(|_| { lost = true; b'?' })).collect()
    } else {
        String::from_utf16_lossy(&units).into_bytes()
    };
    if !replaced.is_null() {
        // SAFETY: the program's.
        unsafe { replaced.write(lost.into()) };
    }
    converted(&bytes, to, room)
}

pub extern "win64" fn is_valid_code_page(page: u32) -> u32 {
    (page == UTF8 || latin(page)).into()
}

pub extern "win64" fn code_page() -> u32 {
    UTF8
}

/// `GetCPInfo`: the most bytes of a character, what stands for one that is not
/// there, and which bytes begin one of more than one (none are said for UTF-8).
pub extern "win64" fn code_page_info(page: u32, to: *mut u8) -> u32 {
    if page > 3 && is_valid_code_page(page) == 0 {
        thread::set_error(INVALID_PARAMETER);
        return 0;
    }
    // SAFETY: a CPINFO of the program's: 4 bytes, 2 and 12.
    unsafe {
        to.write_bytes(0, 20);
        to.cast::<u32>().write_unaligned(if latin(page) { 1 } else { 4 });
        to.add(4).write(b'?');
    }
    1
}

/// `GetStringTypeW(CT_CTYPE1)`: what each character is.
pub extern "win64" fn string_type(kind: u32, from: *const u16, count: i32, to: *mut u16) -> u32 {
    if kind != 1 && kind != 2 && kind != 4 {
        thread::set_error(INVALID_PARAMETER);
        return 0;
    }
    for (n, unit) in counted(from, count).into_iter().enumerate() {
        let c = char::from_u32(unit.into()).unwrap_or('\u{fffd}');
        let mut bits = 0x200u16;
        for (is, bit) in [
            (c.is_uppercase(), 1),
            (c.is_lowercase(), 2),
            (c.is_ascii_digit(), 4),
            (c.is_whitespace(), 8),
            (c.is_ascii_punctuation() || !c.is_ascii() && !c.is_alphanumeric() && !c.is_whitespace() && !c.is_control(), 0x10),
            (c.is_control(), 0x20),
            (matches!(c, ' ' | '\t' | '\u{a0}'), 0x40),
            (c.is_ascii_hexdigit(), 0x80),
            (c.is_alphabetic(), 0x100),
        ] {
            if is {
                bits |= bit;
            }
        }
        // SAFETY: as many as characters.
        unsafe { to.add(n).write_unaligned(if kind == 1 { bits } else { 0 }) };
    }
    1
}

/// `LCMapStringEx` and `LCMapStringW`: large and small letters. Keys to sort by
/// are not made here.
pub fn map(flags: u32, from: *const u16, count: i32, to: *mut u16, room: i32) -> i32 {
    const LOWER: u32 = 0x100;
    const UPPER: u32 = 0x200;
    const SORT: u32 = 0x400;
    if from.is_null() || count == 0 || flags & SORT != 0 {
        thread::set_error(INVALID_PARAMETER);
        return 0;
    }
    let one = |unit: u16| {
        let Some(c) = char::from_u32(unit.into()) else { return unit };
        // Windows never makes one letter two.
        let mapped = |many: &mut dyn Iterator<Item = char>| match (many.next(), many.next()) {
            (Some(one), None) => u16::try_from(u32::from(one)).unwrap_or(unit),
            _ => unit,
        };
        match flags & (LOWER | UPPER) {
            LOWER => mapped(&mut c.to_lowercase()),
            UPPER => mapped(&mut c.to_uppercase()),
            _ => unit,
        }
    };
    converted(&counted(from, count).into_iter().map(one).collect::<Vec<u16>>(), to, room)
}

/// `CompareStringW`: 1 less, 2 the same, 3 more.
/// The same of texts in UTF-8.
pub fn compare_narrow(flags: u32, a: *const u8, a_count: i32, b: *const u8, b_count: i32) -> i32 {
    if a.is_null() || b.is_null() {
        thread::set_error(INVALID_PARAMETER);
        return 0;
    }
    let units = |at: *const u8, count: i32| -> Vec<u16> {
        let text = if count < 0 { narrow(at) } else { String::from_utf8_lossy(crate::raw::bytes(at, count as usize)).into_owned() };
        text.encode_utf16().chain([0]).collect()
    };
    // The count of its own is what tells an end among them.
    let (a, b) = (units(a, a_count), units(b, b_count));
    compare(flags, a.as_ptr(), a.len() as i32 - 1, b.as_ptr(), b.len() as i32 - 1)
}
pub fn compare(flags: u32, a: *const u16, a_count: i32, b: *const u16, b_count: i32) -> i32 {
    if a.is_null() || b.is_null() {
        thread::set_error(INVALID_PARAMETER);
        return 0;
    }
    let text = |at: *const u16, count: i32| {
        let mut units = counted(at, count);
        if count < 0 {
            units.pop();
        }
        String::from_utf16_lossy(&units)
    };
    let (a, b) = (text(a, a_count), text(b, b_count));
    // By letters first, as in a dictionary; then small before large.
    let key = |s: &str| s.chars().map(|c| (c.is_alphanumeric(), c.to_lowercase().next().unwrap_or(c))).collect::<Vec<_>>();
    let order = key(&a).cmp(&key(&b));
    let order = if order.is_eq() && flags & 1 == 0 { b.cmp(&a) } else { order };
    order as i32 + 2
}
