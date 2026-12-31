//! SHLWAPI: paths and texts, as many programs ask for them (ADR-0518).

use alloc::{string::String, vec::Vec};

use crate::Word;
use crate::{com, files, ole};
use crate::message::give_text;
use crate::raw::{get, put};
use crate::text::{bytes, narrow, units, wide};
use crate::memory;
use wolfos_winpe::path;

/// The longest path with its zero, which these take buffers to have room for.
const PATH: usize = 260;

fn put_path(to: *mut u16, text: &str) -> u32 {
    let units: Vec<u16> = text.encode_utf16().collect();
    let fits = units.len() < PATH;
    give_text(&units, to, PATH);
    fits.into()
}
/// A place in the program's text by one in ours, which counts bytes.
fn place(at: *const u16, text: &str, n: usize) -> *const u16 {
    at.wrapping_add(text[..n].encode_utf16().count())
}
fn small(unit: u16) -> u16 {
    char::from_u32(unit.into()).and_then(|c| c.to_lowercase().next()).and_then(|c| u16::try_from(u32::from(c)).ok()).unwrap_or(unit)
}

// Texts. Those that search answer an address in the text, or nothing.

pub extern "win64" fn copy_w(to: *mut u16, from: *const u16) -> *mut u16 {
    let text = units(from);
    crate::raw::give(to, &text);
    to
}
pub extern "win64" fn copy_a(to: *mut u8, from: *const u8) -> *mut u8 {
    let text = bytes(from);
    crate::raw::give(to, &text);
    to
}
pub extern "win64" fn copy_some_w(to: *mut u16, from: *const u16, room: i32) -> *mut u16 {
    give_text(&units(from), to, room.max(0) as usize);
    to
}
pub extern "win64" fn copy_some_a(to: *mut u8, from: *const u8, room: i32) -> *mut u8 {
    give_text(&bytes(from), to, room.max(0) as usize);
    to
}
pub extern "win64" fn append_w(to: *mut u16, from: *const u16) -> *mut u16 {
    copy_w(to.wrapping_add(units(to).len()), from);
    to
}
pub extern "win64" fn append_a(to: *mut u8, from: *const u8) -> *mut u8 {
    copy_a(to.wrapping_add(bytes(to).len()), from);
    to
}
/// StrNCat: so many characters more, the zero among them.
pub extern "win64" fn append_some_w(to: *mut u16, from: *const u16, most: i32) -> *mut u16 {
    copy_some_w(to.wrapping_add(units(to).len()), from, most);
    to
}
/// StrCatBuff: so much room altogether.
pub extern "win64" fn append_into_w(to: *mut u16, from: *const u16, room: i32) -> *mut u16 {
    let there = units(to).len();
    copy_some_w(to.wrapping_add(there), from, room - there as i32);
    to
}
pub extern "win64" fn append_into_a(to: *mut u8, from: *const u8, room: i32) -> *mut u8 {
    let there = bytes(to).len();
    copy_some_a(to.wrapping_add(there), from, room - there as i32);
    to
}
pub extern "win64" fn twice_w(from: *const u16) -> Word {
    let text = units(from);
    let at = memory::local_alloc(0, 2 * text.len() as Word + 2);
    if at != 0 {
        crate::raw::give(at as *mut u16, &text);
    }
    at
}
pub extern "win64" fn twice_a(from: *const u8) -> Word {
    let text = bytes(from);
    let at = memory::local_alloc(0, text.len() as Word + 1);
    if at != 0 {
        crate::raw::give(at as *mut u8, &text);
    }
    at
}
fn order(a: Vec<u16>, b: Vec<u16>, most: i32, same: bool) -> i32 {
    let cut = |v: Vec<u16>| -> Vec<u16> {
        let most = if most < 0 { usize::MAX } else { most as usize };
        v.into_iter().take(most).map(|u| if same { small(u) } else { u }).collect()
    };
    cut(a).cmp(&cut(b)) as i32
}
fn from_bytes(at: *const u8) -> Vec<u16> {
    bytes(at).into_iter().map(u16::from).collect()
}
pub extern "win64" fn compare_w(a: *const u16, b: *const u16) -> i32 {
    order(units(a), units(b), -1, false)
}
pub extern "win64" fn compare_same_w(a: *const u16, b: *const u16) -> i32 {
    order(units(a), units(b), -1, true)
}
pub extern "win64" fn compare_some_w(a: *const u16, b: *const u16, most: i32) -> i32 {
    order(units(a), units(b), most, false)
}
pub extern "win64" fn compare_some_same_w(a: *const u16, b: *const u16, most: i32) -> i32 {
    order(units(a), units(b), most, true)
}
pub extern "win64" fn compare_some_a(a: *const u8, b: *const u8, most: i32) -> i32 {
    order(from_bytes(a), from_bytes(b), most, false)
}
pub extern "win64" fn compare_some_same_a(a: *const u8, b: *const u8, most: i32) -> i32 {
    order(from_bytes(a), from_bytes(b), most, true)
}
fn at_w(at: *const u16, n: Option<usize>) -> *const u16 {
    n.map_or(core::ptr::null(), |n| at.wrapping_add(n))
}
fn at_a(at: *const u8, n: Option<usize>) -> *const u8 {
    n.map_or(core::ptr::null(), |n| at.wrapping_add(n))
}
pub extern "win64" fn find_w(at: *const u16, unit: u16) -> *const u16 {
    at_w(at, units(at).iter().position(|&u| u == unit))
}
pub extern "win64" fn find_same_w(at: *const u16, unit: u16) -> *const u16 {
    at_w(at, units(at).iter().position(|&u| small(u) == small(unit)))
}
pub extern "win64" fn find_a(at: *const u8, byte: u16) -> *const u8 {
    at_a(at, bytes(at).iter().position(|&b| u16::from(b) == byte))
}
pub extern "win64" fn find_same_a(at: *const u8, byte: u16) -> *const u8 {
    at_a(at, bytes(at).iter().position(|b| b.eq_ignore_ascii_case(&(byte as u8))))
}
pub extern "win64" fn find_last_w(at: *const u16, end: *const u16, unit: u16) -> *const u16 {
    let text = units(at);
    let count = if end.is_null() { text.len() } else { ((end as usize - at as usize) / 2).min(text.len()) };
    at_w(at, text[..count].iter().rposition(|&u| u == unit))
}
fn position<T: PartialEq>(all: &[T], part: &[T]) -> Option<usize> {
    if part.is_empty() { None } else { all.windows(part.len()).position(|w| w == part) }
}
pub extern "win64" fn find_text_w(at: *const u16, part: *const u16) -> *const u16 {
    at_w(at, position(&units(at), &units(part)))
}
pub extern "win64" fn find_text_same_w(at: *const u16, part: *const u16) -> *const u16 {
    let lower = |at: *const u16| units(at).into_iter().map(small).collect::<Vec<_>>();
    at_w(at, position(&lower(at), &lower(part)))
}
pub extern "win64" fn find_text_a(at: *const u8, part: *const u8) -> *const u8 {
    at_a(at, position(&bytes(at), &bytes(part)))
}
pub extern "win64" fn find_text_same_a(at: *const u8, part: *const u8) -> *const u8 {
    at_a(at, position(&bytes(at).to_ascii_lowercase(), &bytes(part).to_ascii_lowercase()))
}
/// `StrRStrI`: the last place that begins before `end`.
pub extern "win64" fn find_text_last_same_w(at: *const u16, end: *const u16, part: *const u16) -> *const u16 {
    let lower = |at: *const u16| units(at).into_iter().map(small).collect::<Vec<_>>();
    let (text, part) = (lower(at), lower(part));
    let before = if end.is_null() { text.len() } else { (end as usize).saturating_sub(at as usize) / 2 };
    at_w(at, (0..before).rev().find(|&n| !part.is_empty() && text.get(n..).is_some_and(|rest| rest.starts_with(&part))))
}
/// `QISearch`: an object that has several tables, each at a distance from it.
/// The list has pairs of an interface and that distance, IUnknown is the first.
pub extern "win64" fn interface(this: Word, list: *const [Word; 2], wanted: *const u128, to: *mut Word) -> u32 {
    let unknown = com::UNKNOWN;
    let wanted = get(wanted);
    for n in 0.. {
        let [id, away] = get(list.wrapping_add(n));
        if id == 0 {
            break;
        }
        if wanted == unknown || wanted == get(id as *const u128) {
            let at = this.wrapping_add(away as u32 as i32 as Word);
            ole::add_ref(at);
            put(to, at);
            return 0;
        }
    }
    put(to, 0);
    com::NO_INTERFACE
}
fn trimmed<T: PartialEq + Copy>(text: &[T], away: &[T]) -> Option<Vec<T>> {
    let first = text.iter().position(|u| !away.contains(u)).unwrap_or(text.len());
    let end = text.iter().rposition(|u| !away.contains(u)).map_or(first, |n| n + 1);
    (end - first != text.len()).then(|| text[first..end].to_vec())
}
pub extern "win64" fn trim_w(at: *mut u16, away: *const u16) -> u32 {
    trimmed(&units(at), &units(away)).map(|t| crate::raw::give(at, &t)).is_some().into()
}
pub extern "win64" fn trim_a(at: *mut u8, away: *const u8) -> u32 {
    trimmed(&bytes(at), &bytes(away)).map(|t| crate::raw::give(at, &t)).is_some().into()
}
fn number(text: &str, hex: bool) -> Option<i64> {
    let text = text.trim_start();
    let (minus, text) = text.strip_prefix('-').map_or((false, text.strip_prefix('+').unwrap_or(text)), |t| (true, t));
    if let Some(digits) = text.strip_prefix("0x").or(text.strip_prefix("0X")).filter(|_| hex) {
        let end = digits.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(digits.len());
        return i64::from_str_radix(&digits[..end], 16).ok();
    }
    let end = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len());
    text[..end].parse::<i64>().ok().map(|n| if minus { -n } else { n })
}
pub extern "win64" fn to_number_w(at: *const u16) -> i32 {
    number(&wide(at), false).unwrap_or(0) as i32
}
pub extern "win64" fn to_number_a(at: *const u8) -> i32 {
    number(&narrow(at), false).unwrap_or(0) as i32
}
pub extern "win64" fn to_number_ex_w(at: *const u16, flags: u32, to: *mut i32) -> u32 {
    let found = number(&wide(at), flags & 1 != 0);
    put(to, found.unwrap_or(0) as i32);
    found.is_some().into()
}
/// `1.21 KB`: three digits that count.
pub extern "win64" fn size_text_w(bytes: i64, to: *mut u16, room: u32) -> *mut u16 {
    let text = if bytes < 1024 {
        alloc::format!("{bytes} bytes")
    } else {
        let (mut unit, mut hundredths) = (0, bytes as u128 * 100 / 1024);
        while hundredths >= 102_400 && unit < 5 {
            hundredths /= 1024;
            unit += 1;
        }
        let name = ["KB", "MB", "GB", "TB", "PB", "EB"][unit];
        match hundredths {
            ..1000 => alloc::format!("{}.{:02} {name}", hundredths / 100, hundredths % 100),
            1000..10_000 => alloc::format!("{}.{} {name}", hundredths / 100, hundredths % 100 / 10),
            _ => alloc::format!("{} {name}", hundredths / 100),
        }
    };
    give_text(&text.encode_utf16().collect::<Vec<_>>(), to, room as usize);
    to
}

// Paths.

pub extern "win64" fn file_name_w(at: *const u16) -> *const u16 {
    let text = wide(at);
    place(at, &text, path::file_name(&text))
}
pub extern "win64" fn extension_w(at: *const u16) -> *const u16 {
    let text = wide(at);
    place(at, &text, path::extension(&text))
}
pub extern "win64" fn remove_file_w(at: *mut u16) -> u32 {
    let text = wide(at);
    let end = path::folder(&text);
    put(place(at, &text, end).cast_mut(), 0);
    (end != text.len()).into()
}
pub extern "win64" fn remove_extension_w(at: *mut u16) {
    let text = wide(at);
    put(place(at, &text, path::extension(&text)).cast_mut(), 0);
}
pub extern "win64" fn add_extension_w(at: *mut u16, more: *const u16) -> u32 {
    let text = wide(at);
    if path::extension(&text) != text.len() {
        return 0;
    }
    put_path(at, &(text + &if more.is_null() { String::from(".exe") } else { wide(more) }))
}
pub extern "win64" fn rename_extension_w(at: *mut u16, new: *const u16) -> u32 {
    let text = wide(at);
    put_path(at, &(String::from(&text[..path::extension(&text)]) + &wide(new)))
}
pub extern "win64" fn strip_path_w(at: *mut u16) {
    let text = wide(at);
    put_path(at, &text[path::file_name(&text)..]);
}
pub extern "win64" fn strip_to_root_w(at: *mut u16) -> u32 {
    let text = wide(at);
    let root = path::root(&text);
    put(place(at, &text, root).cast_mut(), 0);
    (root != 0).into()
}
pub extern "win64" fn append_path_w(at: *mut u16, more: *const u16) -> u32 {
    // Here a `\` at the beginning does not mean the root.
    let more = wide(more);
    let more = if more.starts_with("\\\\") { &more } else { more.trim_start_matches('\\') };
    put_path(at, &path::joined(&wide(at), more))
}
pub extern "win64" fn combine_w(to: *mut u16, folder: *const u16, more: *const u16) -> *mut u16 {
    if put_path(to, &path::joined(&wide(folder), &wide(more))) == 0 { core::ptr::null_mut() } else { to }
}
pub extern "win64" fn canonical_w(to: *mut u16, from: *const u16) -> u32 {
    put_path(to, &path::canonical(&wide(from)))
}
pub extern "win64" fn add_backslash_w(at: *mut u16) -> *mut u16 {
    let count = units(at).len();
    if count != 0 && get(at.wrapping_add(count - 1)) == b'\\'.into() {
        return at.wrapping_add(count);
    }
    if count + 2 > PATH {
        return core::ptr::null_mut();
    }
    put(at.wrapping_add(count), b'\\'.into());
    put(at.wrapping_add(count + 1), 0);
    at.wrapping_add(count + 1)
}
pub extern "win64" fn remove_backslash_w(at: *mut u16) -> *mut u16 {
    let text = wide(at);
    let last = at.wrapping_add(units(at).len().saturating_sub(1));
    if text.ends_with('\\') && !path::is_root(&text) {
        put(last, 0);
    }
    last
}
pub extern "win64" fn is_relative_w(at: *const u16) -> u32 {
    path::is_relative(&wide(at)).into()
}
pub extern "win64" fn is_relative_a(at: *const u8) -> u32 {
    path::is_relative(&crate::text::narrow(at)).into()
}
pub extern "win64" fn is_root_w(at: *const u16) -> u32 {
    path::is_root(&wide(at)).into()
}
pub extern "win64" fn is_unc_w(at: *const u16) -> u32 {
    wide(at).starts_with("\\\\").into()
}
pub extern "win64" fn is_name_w(at: *const u16) -> u32 {
    (!wide(at).contains(['\\', ':'])).into()
}
pub extern "win64" fn is_url_w(at: *const u16) -> u32 {
    let text = wide(at);
    text.split_once(':').is_some_and(|(kind, _)| kind.len() > 1 && kind.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))).into()
}
pub extern "win64" fn drive_w(at: *const u16) -> i32 {
    match wide(at).as_bytes() {
        [letter, b':', ..] if letter.is_ascii_alphabetic() => (letter.to_ascii_uppercase() - b'A').into(),
        _ => -1,
    }
}
pub extern "win64" fn exists_w(at: *const u16) -> u32 {
    files::info(&files::full(&wide(at))).map_err(crate::thread::set_error).is_ok().into()
}
/// FILE_ATTRIBUTE_DIRECTORY where it is one.
pub extern "win64" fn is_folder_w(at: *const u16) -> u32 {
    if files::info(&files::full(&wide(at))).is_ok_and(|i| i.folder) { 0x10 } else { 0 }
}
pub extern "win64" fn quote_w(at: *mut u16) -> u32 {
    let text = wide(at);
    if !text.contains(' ') {
        return 0;
    }
    put_path(at, &alloc::format!("\"{text}\""))
}
pub extern "win64" fn unquote_w(at: *mut u16) -> u32 {
    let text = wide(at);
    let plain = path::unquoted(&text);
    if plain.len() == text.len() { 0 } else { put_path(at, plain) }
}
pub extern "win64" fn matches_w(name: *const u16, patterns: *const u16) -> u32 {
    path::matches(&wide(name), &wide(patterns)).into()
}
pub extern "win64" fn compact_w(to: *mut u16, from: *const u16, room: u32, _flags: u32) -> u32 {
    let text = path::compact(&wide(from), (room as usize).saturating_sub(1));
    give_text(&text.encode_utf16().collect::<Vec<_>>(), to, room as usize);
    1
}
pub extern "win64" fn relative_w(to: *mut u16, from: *const u16, from_kind: u32, path_: *const u16, _to_kind: u32) -> u32 {
    let from = wide(from);
    // From where a file is, its folder counts.
    let from = if from_kind & 0x10 != 0 { &from } else { &from[..path::folder(&from)] };
    path::relative(from, &wide(path_)).map_or(0, |text| put_path(to, &text))
}
pub extern "win64" fn is_prefix_w(prefix: *const u16, whole: *const u16) -> u32 {
    let prefix = wide(prefix);
    let bare = if path::is_root(&prefix) { &prefix } else { prefix.trim_end_matches('\\') };
    (!bare.is_empty() && path::common(bare, &wide(whole)) == bare.len()).into()
}
pub extern "win64" fn common_w(a: *const u16, b: *const u16, to: *mut u16) -> i32 {
    let a = wide(a);
    let part = &a[..path::common(&a, &wide(b))];
    if !to.is_null() {
        put_path(to, part);
    }
    part.encode_utf16().count() as i32
}
/// The longest of what the environment names, by its name.
pub extern "win64" fn unexpand_w(from: *const u16, to: *mut u16, room: u32) -> u32 {
    let text = wide(from);
    let best = ["USERPROFILE", "SystemRoot", "TEMP", "SystemDrive"]
        .into_iter()
        .filter_map(|name| crate::process::variable(name).map(|value| (name, value)))
        .filter(|(_, value)| value.len() > 3 && path::common(value, &text) == value.len())
        .max_by_key(|(_, value)| value.len());
    let Some((name, value)) = best else { return 0 };
    let text = alloc::format!("%{name}%{}", &text[value.len()..]);
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() >= room as usize {
        return 0;
    }
    give_text(&units, to, room as usize);
    1
}
// The same for programs whose texts are bytes.

pub extern "win64" fn file_name_a(at: *const u8) -> *const u8 {
    let text = bytes(at);
    // A `\` or `:` parts names only if something follows it.
    let end = text.iter().enumerate().rposition(|(n, b)| b"\\:/".contains(b) && text.get(n + 1).is_some_and(|b| !b"\\/".contains(b)));
    at.wrapping_add(end.map_or(0, |n| n + 1))
}
pub extern "win64" fn remove_file_a(at: *mut u8) -> u32 {
    let text = bytes(at);
    // Where each letter of it stands does not depend on which one it is.
    let plain: String = text.iter().map(|b| if b.is_ascii() { char::from(*b) } else { 'x' }).collect();
    let end = path::folder(&plain);
    put(at.wrapping_add(end), 0);
    (end != text.len()).into()
}
pub extern "win64" fn add_backslash_a(at: *mut u8) -> *mut u8 {
    let count = bytes(at).len();
    if count != 0 && get(at.wrapping_add(count - 1)) == b'\\' {
        return at.wrapping_add(count);
    }
    if count + 2 > PATH {
        return core::ptr::null_mut();
    }
    put(at.wrapping_add(count), b'\\');
    put(at.wrapping_add(count + 1), 0);
    at.wrapping_add(count + 1)
}
/// Where the words for a program begin, after its name and one blank.
fn words_at(text: &[u16]) -> Option<usize> {
    let mut quoted = false;
    text.iter().position(|&u| {
        quoted ^= u == b'"'.into();
        !quoted && u == b' '.into()
    })
}
pub extern "win64" fn remove_words_w(at: *mut u16) {
    if let Some(end) = words_at(&units(at)) {
        put(at.wrapping_add(end), 0);
    }
}
/// `StrSpn` and `StrCSpn`: how many of its first letters are among these, or are not.
fn first<T: PartialEq>(text: &[T], among: &[T], is_in: bool) -> i32 {
    text.iter().take_while(|unit| among.contains(unit) == is_in).count() as i32
}
pub extern "win64" fn first_in_w(at: *const u16, among: *const u16) -> i32 {
    first(&units(at), &units(among), true)
}
pub extern "win64" fn first_in_a(at: *const u8, among: *const u8) -> i32 {
    first(&bytes(at), &bytes(among), true)
}
pub extern "win64" fn first_not_in_w(at: *const u16, among: *const u16) -> i32 {
    first(&units(at), &units(among), false)
}
pub extern "win64" fn first_not_in_a(at: *const u8, among: *const u8) -> i32 {
    first(&bytes(at), &bytes(among), false)
}
/// `StrIsIntlEqual`: whether so many letters are the same, large or small if asked.
pub extern "win64" fn is_same_w(exact: u32, a: *const u16, b: *const u16, count: i32) -> u32 {
    (order(units(a), units(b), count, exact == 0) == 0).into()
}
pub extern "win64" fn is_same_a(exact: u32, a: *const u8, b: *const u8, count: i32) -> u32 {
    (order(from_bytes(a), from_bytes(b), count, exact == 0) == 0).into()
}
pub extern "win64" fn find_last_a(at: *const u8, end: *const u8, byte: u16) -> *const u8 {
    let text = bytes(at);
    let count = if end.is_null() { text.len() } else { (end as usize - at as usize).min(text.len()) };
    at_a(at, text[..count].iter().rposition(|&b| u16::from(b) == byte))
}
/// `SHStrDup`: a copy that is freed as COM frees.
pub extern "win64" fn twice_for_com_w(from: *const u16, to: *mut Word) -> u32 {
    put(to, 0);
    if from.is_null() {
        return 0x8007_0057;
    }
    let text = units(from);
    let at = ole::take(2 * text.len() as Word + 2);
    if at == 0 {
        return 0x8007_000e;
    }
    crate::raw::give(at as *mut u16, &text);
    put(to, at);
    0
}
// Addresses of the web.

const E_POINTER: u32 = 0x8000_4003;
fn give_url(text: &str, to: *mut u16, room: *mut u32) -> u32 {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() >= get(room) as usize {
        put(room, units.len() as u32 + 1);
        return E_POINTER;
    }
    give_text(&units, to, get(room) as usize);
    put(room, units.len() as u32);
    0
}
/// Flags: only blanks 0x4000000, all but letters 0x2000, `%` too 0x1000.
pub extern "win64" fn escape_w(from: *const u16, to: *mut u16, room: *mut u32, flags: u32) -> u32 {
    let text = wide(from);
    let mut out = String::new();
    for c in text.chars() {
        let keep = if flags & 0x400_0000 != 0 {
            c != ' '
        } else {
            c.is_ascii_alphanumeric() || "-_.!~*'()".contains(c) || flags & 0x2000 == 0 && ";/?:@&=+$,#".contains(c) || c == '%' && flags & 0x1000 == 0
        };
        if keep {
            out.push(c);
        } else {
            let mut some = [0; 4];
            c.encode_utf8(&mut some).bytes().for_each(|b| out += &alloc::format!("%{b:02X}"));
        }
    }
    give_url(&out, to, room)
}
pub extern "win64" fn unescape_w(from: *mut u16, to: *mut u16, room: *mut u32, flags: u32) -> u32 {
    let text = wide(from);
    let bytes_ = text.as_bytes();
    let (mut out, mut n) = (Vec::new(), 0);
    while n < bytes_.len() {
        let code = (bytes_[n] == b'%').then(|| text.get(n + 1..n + 3)).flatten().and_then(|hex| u8::from_str_radix(hex, 16).ok());
        out.push(code.unwrap_or(bytes_[n]));
        n += if code.is_some() { 3 } else { 1 };
    }
    let out = String::from_utf8(out).unwrap_or(text);
    // URL_UNESCAPE_INPLACE
    if flags & 0x10_0000 != 0 {
        crate::raw::give(from, &out.encode_utf16().collect::<Vec<_>>());
        return 0;
    }
    give_url(&out, to, room)
}
/// WolfOS has nothing to complete paths in fields with.
pub extern "win64" fn auto_complete(_window: Word, _flags: u32) -> u32 {
    // E_NOTIMPL
    0x8000_4001
}
