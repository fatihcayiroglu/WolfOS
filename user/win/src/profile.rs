//! Settings in files: `GetPrivateProfileString` and its family.

use alloc::{string::String, vec::Vec};

use crate::Word;
use crate::files::{self, error::*};
use crate::io::answer;
use crate::message::give_text;
use crate::raw::{give, list};
use crate::text::{maybe_narrow, maybe_wide, narrow, units, wide};
use wolfos_winpe::ini;

/// A name without a folder is one in Windows' folder, which nobody may write;
/// for WolfOS it is beside the program's other files.
fn place(name: &str) -> String {
    files::full(&if name.contains(['\\', '/', ':']) { name.into() } else { String::from("C:\\") + name })
}
fn read(name: &str) -> (String, bool) {
    let Some(bytes) = files::whole(&place(name)) else { return (String::new(), false) };
    if let Some(units) = bytes.strip_prefix(&[0xff, 0xfe]) {
        let units: Vec<u16> = units.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return (String::from_utf16_lossy(&units), true);
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    (String::from_utf8_lossy(bytes).into_owned(), false)
}
fn write(name: &str, text: &str, is_wide: bool) -> Result<(), u32> {
    let bytes: Vec<u8> = if is_wide { [0xfeff].into_iter().chain(text.encode_utf16()).flat_map(u16::to_le_bytes).collect() } else { text.into() };
    files::replace(&place(name), &bytes)
}
/// Names one after the other, each with its zero, and one more.
fn several<T: Copy + Default>(all: &[Vec<T>], to: *mut T, room: usize) -> u32 {
    let mut out: Vec<T> = Vec::new();
    for one in all {
        out.extend(one);
        out.push(T::default());
    }
    if out.len() < room {
        give(to, &out);
        // An empty list has its two zeros too.
        if out.is_empty() && room > 1 {
            give(to.wrapping_add(1), &[]);
        }
        return out.len() as u32;
    }
    if room > 1 {
        out.truncate(room - 2);
        out.push(T::default());
        give(to, &out);
    }
    room.saturating_sub(2) as u32
}
fn string<T: Copy + Default>(section: Option<String>, key: Option<String>, or: Option<String>, to: *mut T, room: u32, file: &str, units: impl Fn(&str) -> Vec<T>) -> u32 {
    let (text, _) = read(file);
    let room = room as usize;
    let names = match (&section, &key) {
        (None, _) => ini::sections(&text),
        (Some(section), None) => ini::keys(&text, section),
        (Some(section), Some(key)) => {
            let or = or.unwrap_or_default();
            let value = ini::value(&text, section, key).unwrap_or(or.trim_end_matches(' '));
            return give_text(&units(value), to, room) as u32;
        }
    };
    several(&names.into_iter().map(units).collect::<Vec<_>>(), to, room)
}
fn to_units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}
pub extern "win64" fn get_w(section: *const u16, key: *const u16, or: *const u16, to: *mut u16, room: u32, file: *const u16) -> u32 {
    string(maybe_wide(section), maybe_wide(key), maybe_wide(or), to, room, &wide(file), to_units)
}
pub extern "win64" fn get_a(section: *const u8, key: *const u8, or: *const u8, to: *mut u8, room: u32, file: *const u8) -> u32 {
    string(maybe_narrow(section), maybe_narrow(key), maybe_narrow(or), to, room, &narrow(file), |t| t.into())
}
fn int(section: &str, key: &str, or: i32, file: &str) -> u32 {
    ini::value(&read(file).0, section, key).filter(|v| !v.is_empty()).map_or(or, |v| ini::number(v) as i32) as u32
}
pub extern "win64" fn int_w(section: *const u16, key: *const u16, or: i32, file: *const u16) -> u32 {
    int(&wide(section), &wide(key), or, &wide(file))
}
pub extern "win64" fn int_a(section: *const u8, key: *const u8, or: i32, file: *const u8) -> u32 {
    int(&narrow(section), &narrow(key), or, &narrow(file))
}
fn section<T: Copy + Default>(name: &str, to: *mut T, room: u32, file: &str, units: impl Fn(&str) -> Vec<T>) -> u32 {
    let (text, _) = read(file);
    several(&ini::all(&text, name).into_iter().map(units).collect::<Vec<_>>(), to, room as usize)
}
pub extern "win64" fn section_w(name: *const u16, to: *mut u16, room: u32, file: *const u16) -> u32 {
    section(&wide(name), to, room, &wide(file), to_units)
}
pub extern "win64" fn section_a(name: *const u8, to: *mut u8, room: u32, file: *const u8) -> u32 {
    section(&narrow(name), to, room, &narrow(file), |t| t.into())
}
pub extern "win64" fn sections_w(to: *mut u16, room: u32, file: *const u16) -> u32 {
    string(None, None, None, to, room, &wide(file), to_units)
}
fn set(section: Option<String>, key: Option<String>, value: Option<String>, file: &str) -> u32 {
    // Without a section it is asked to write what it keeps; it keeps nothing.
    let Some(section) = section else { return 1 };
    let (text, is_wide) = read(file);
    let new = ini::changed(&text, &section, key.as_deref(), value.as_deref());
    if new == text { 1 } else { answer(write(file, &new, is_wide)) }
}
pub extern "win64" fn set_w(section: *const u16, key: *const u16, value: *const u16, file: *const u16) -> u32 {
    set(maybe_wide(section), maybe_wide(key), maybe_wide(value), &wide(file))
}
pub extern "win64" fn set_a(section: *const u8, key: *const u8, value: *const u8, file: *const u8) -> u32 {
    set(maybe_narrow(section), maybe_narrow(key), maybe_narrow(value), &narrow(file))
}
fn set_section(name: &str, lines: Option<Vec<String>>, file: &str) -> u32 {
    let (text, is_wide) = read(file);
    let new = match lines {
        Some(lines) => ini::with_section(&text, name, &lines.iter().map(String::as_str).collect::<Vec<_>>()),
        None => ini::changed(&text, name, None, None),
    };
    answer(write(file, &new, is_wide))
}
pub extern "win64" fn set_section_w(name: *const u16, lines: *const u16, file: *const u16) -> u32 {
    let mut all = Vec::new();
    let mut at = lines;
    while !at.is_null() {
        let one = units(at);
        if one.is_empty() {
            break;
        }
        at = at.wrapping_add(one.len() + 1);
        all.push(String::from_utf16_lossy(&one));
    }
    set_section(&wide(name), (!lines.is_null()).then_some(all), &wide(file))
}
pub extern "win64" fn set_section_a(name: *const u8, lines: *const u8, file: *const u8) -> u32 {
    let mut all = Vec::new();
    let mut at = lines;
    while !at.is_null() {
        let one: Vec<u8> = list(at, files::MOST);
        if one.is_empty() {
            break;
        }
        at = at.wrapping_add(one.len() + 1);
        all.push(String::from_utf8_lossy(&one).into_owned());
    }
    set_section(&narrow(name), (!lines.is_null()).then_some(all), &narrow(file))
}

/// `SearchPath`: a file in the folders named, or where programs are looked for.
fn search(folders: Option<String>, name: &str, ending: Option<String>) -> Result<String, u32> {
    let has_ending = name.rsplit(['\\', '/']).next().unwrap_or(name).contains('.');
    let name = if has_ending { String::from(name) } else { String::from(name) + &ending.unwrap_or_default() };
    if name.contains(['\\', '/', ':']) {
        let path = files::full(&name);
        return if files::info(&path).is_ok() { Ok(path) } else { Err(FILE_NOT_FOUND) };
    }
    let folders = folders.unwrap_or_else(|| {
        let program = crate::load::path(0).unwrap_or_default();
        let beside = program.rsplit_once('\\').map_or("C:", |(folder, _)| folder);
        alloc::format!("{beside};{};{}", files::current(), crate::process::variable("PATH").unwrap_or_default())
    });
    let mut all = folders.split(';').filter(|f| !f.is_empty()).map(|f| files::full(&alloc::format!("{f}\\{name}")));
    all.find(|path| files::info(path).is_ok()).ok_or(FILE_NOT_FOUND)
}
pub extern "win64" fn search_w(folders: *const u16, name: *const u16, ending: *const u16, room: u32, to: *mut u16, part: *mut Word) -> u32 {
    match search(maybe_wide(folders), &wide(name), maybe_wide(ending)) {
        Ok(path) => {
            let count = crate::text::give_wide(&path, to, room as usize);
            if count < room {
                let last = path.rfind('\\').map_or(0, |n| path[..n + 1].encode_utf16().count());
                crate::raw::maybe(part, to as Word + 2 * last as Word);
            }
            count
        }
        Err(why) => answer(Err(why)),
    }
}
