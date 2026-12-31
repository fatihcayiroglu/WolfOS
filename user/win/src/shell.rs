//! SHELL32: the user's folders, starting programs, what a file is called and
//! looks like, and work with whole folders (ADR-0518).

use alloc::{string::String, vec, vec::Vec};

use crate::{Word, either};
use crate::files::{self, error::*};
use crate::message::give_text;
use crate::raw::{get, give, length, maybe, put};
use crate::text::{maybe_narrow, maybe_wide, narrow, wide};
use crate::thread::set_error;
use crate::{common, io, memory, process, window};

/// Where the user's things are, by the names the registry has for them.
pub const FOLDERS: [(&str, &str); 13] = [
    ("Desktop", "C:\\Desktop"),
    ("Personal", "C:\\Documents"),
    ("Favorites", "C:\\Favorites"),
    ("My Music", "C:\\Music"),
    ("My Pictures", "C:\\Pictures"),
    ("My Video", "C:\\Videos"),
    ("Recent", "C:\\AppData\\Recent"),
    ("SendTo", "C:\\AppData\\SendTo"),
    ("Start Menu", "C:\\AppData\\Start Menu"),
    ("Programs", "C:\\AppData\\Start Menu\\Programs"),
    ("Templates", "C:\\AppData\\Templates"),
    ("AppData", "C:\\AppData\\Roaming"),
    ("Local AppData", "C:\\AppData\\Local"),
];
/// CSIDL_*, or None for places that are no folders.
fn folder(which: u32) -> Option<&'static str> {
    let own = |name: &str| FOLDERS.iter().find(|f| f.0 == name).map(|f| f.1);
    match which & 0xff {
        0x00 | 0x10 | 0x19 => own("Desktop"),
        0x02 | 0x17 => own("Programs"),
        0x05 | 0x2e => own("Personal"),
        0x06 | 0x1f => own("Favorites"),
        0x08 => own("Recent"),
        0x09 => own("SendTo"),
        0x0b | 0x16 => own("Start Menu"),
        0x0d | 0x35 => own("My Music"),
        0x0e | 0x37 => own("My Video"),
        0x15 | 0x2d => own("Templates"),
        0x1a => own("AppData"),
        0x1c => own("Local AppData"),
        0x23 => Some("C:\\ProgramData"),
        0x24 => Some("C:\\Windows"),
        0x25 => Some("C:\\Windows\\System32"),
        0x26 | 0x2a => Some("C:\\Program Files"),
        0x27 | 0x36 => own("My Pictures"),
        0x28 => Some("C:\\"),
        0x2b => Some("C:\\Program Files\\Common Files"),
        _ => None,
    }
}
/// Make a folder and all it is in.
fn make_whole(path: &str) -> Result<(), u32> {
    let path = files::full(path);
    let path = path.trim_end_matches('\\');
    let ends = path.match_indices('\\').map(|(n, _)| n).skip(1).chain([path.len()]);
    let mut done = Err(ALREADY_EXISTS);
    for end in ends {
        done = files::make_folder(&path[..end]);
        if let Err(why) = done && why != ALREADY_EXISTS {
            return done;
        }
    }
    done
}
/// Windows has these from the first day on, so they are made when asked for.
pub fn there(which: u32) -> Option<&'static str> {
    let path = folder(which)?;
    if !path.starts_with("C:\\Windows") && files::info(path).is_err() {
        let _ = make_whole(path);
    }
    Some(path)
}
const INVALID: u32 = 0x8007_0057;
pub extern "win64" fn folder_path_w(_window: Word, which: u32, _token: Word, _flags: u32, to: *mut u16) -> u32 {
    let path = there(which);
    give(to, &path.unwrap_or("").encode_utf16().collect::<Vec<_>>());
    if path.is_some() { 0 } else { INVALID }
}
pub extern "win64" fn folder_path_a(_window: Word, which: u32, _token: Word, _flags: u32, to: *mut u8) -> u32 {
    let path = there(which);
    give(to, path.unwrap_or("").as_bytes());
    if path.is_some() { 0 } else { INVALID }
}
pub extern "win64" fn special_path_w(window: Word, to: *mut u16, which: u32, _create: u32) -> u32 {
    (folder_path_w(window, which, 0, 0, to) == 0).into()
}
pub extern "win64" fn special_path_a(window: Word, to: *mut u8, which: u32, _create: u32) -> u32 {
    (folder_path_a(window, which, 0, 0, to) == 0).into()
}
pub extern "win64" fn make_folders_w(_window: Word, path: *const u16, _security: Word) -> u32 {
    make_whole(&wide(path)).err().unwrap_or(0)
}

// Item lists: one item with the path in it, and the end.

fn list_of(path: &str) -> Word {
    let units: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let size = 4 + units.len() * 2;
    let at = memory::take(size + 2, 0);
    if at != 0 {
        let to = at as *mut u16;
        put(to, size as u16);
        // Ours, so that another's is not taken for one.
        put(to.wrapping_add(1), 0x4257);
        give(to.wrapping_add(2), &units[..units.len() - 1]);
        put(to.wrapping_add(size / 2), 0);
    }
    at
}
fn path_in(list: *const u16) -> Option<String> {
    (!list.is_null() && get(list) > 4 && get(list.wrapping_add(1)) == 0x4257).then(|| wide(list.wrapping_add(2)))
}
pub extern "win64" fn path_of_list_w(list: *const u16, to: *mut u16) -> u32 {
    let path = path_in(list);
    give(to, &path.as_deref().unwrap_or("").encode_utf16().collect::<Vec<_>>());
    path.is_some().into()
}
pub extern "win64" fn path_of_list_a(list: *const u16, to: *mut u8) -> u32 {
    let path = path_in(list);
    give(to, path.as_deref().unwrap_or("").as_bytes());
    path.is_some().into()
}
pub extern "win64" fn special_list(_window: Word, which: u32, to: *mut Word) -> u32 {
    let list = there(which).map_or(0, list_of);
    put(to, list);
    if list != 0 { 0 } else { INVALID }
}
pub extern "win64" fn free_list(at: Word) {
    memory::give(at);
}
/// BROWSEINFO: owner, root, name, title, flags, callback, parameter, picture.
pub extern "win64" fn browse_w(from: *const Word) -> Word {
    let word = |n: usize| get(from.wrapping_add(n));
    let title = maybe_wide(word(3) as *const u16).unwrap_or("Choose a folder:".into());
    let root = path_in(word(1) as *const u16);
    let Some(path) = crate::ask::folder(word(0), &title, root.as_deref()) else { return 0 };
    if word(2) != 0 {
        let name = path.trim_end_matches('\\').rsplit('\\').next().unwrap_or(&path);
        give(word(2) as *mut u16, &name.encode_utf16().collect::<Vec<_>>());
    }
    list_of(&path)
}
/// The desktop as an object that lists: there is none. E_NOTIMPL.
pub extern "win64" fn no_object(to: *mut Word) -> u32 {
    maybe(to, 0);
    0x8000_4001
}
pub extern "win64" fn no_data(_folder: Word, _list: Word, _what: u32, _to: Word, _room: u32) -> u32 {
    INVALID
}

// Starting things.

/// Programs, and folders and documents only with a program that opens them;
/// there is no list of those.
fn start(verb: Option<String>, file: &str, words: Option<String>, folder: Option<String>) -> Result<alloc::rc::Rc<process::Child>, u32> {
    if verb.as_deref().is_some_and(|v| !v.is_empty() && !v.eq_ignore_ascii_case("open") && !v.eq_ignore_ascii_case("runas")) {
        // ERROR_NO_ASSOCIATION
        return Err(1155);
    }
    let path = process::find(&alloc::format!("\"{file}\"")).ok_or(FILE_NOT_FOUND)?;
    let command = alloc::format!("\"{path}\" {}", words.unwrap_or_default());
    let started = process::start(process::Start { deaf: false, program: Some(&path), command: command.trim_end(), folder: folder.as_deref().filter(|f| !f.is_empty()), environment: None, standard: [None, None, None] });
    started.map_err(|why| if why == BAD_EXE { 1155 } else { why })
}
fn execute(verb: Option<String>, file: &str, words: Option<String>, folder: Option<String>) -> Word {
    match start(verb, file, words, folder) {
        Ok(_) => 42,
        Err(why) => {
            set_error(why);
            // SE_ERR_*: up to 32.
            match why {
                FILE_NOT_FOUND | PATH_NOT_FOUND | ACCESS_DENIED => why.into(),
                NOT_ENOUGH_MEMORY => 8,
                _ => 31,
            }
        }
    }
}
pub extern "win64" fn execute_w(_window: Word, verb: *const u16, file: *const u16, words: *const u16, folder: *const u16, _show: i32) -> Word {
    execute(maybe_wide(verb), &wide(file), maybe_wide(words), maybe_wide(folder))
}
pub extern "win64" fn execute_a(_window: Word, verb: *const u8, file: *const u8, words: *const u8, folder: *const u8, _show: i32) -> Word {
    execute(maybe_narrow(verb), &narrow(file), maybe_narrow(words), maybe_narrow(folder))
}
/// SHELLEXECUTEINFO: verb at 16, file 24, words 32, folder 40, answer 56, process 104.
pub extern "win64" fn execute_ex_w(at: *mut u8) -> u32 {
    let word = |n: usize| get(at.wrapping_add(n).cast::<Word>());
    let text = |n: usize| maybe_wide(word(n) as *const u16);
    match start(text(either(16, 12)), &text(either(24, 16)).unwrap_or_default(), text(either(32, 20)), text(either(40, 24))) {
        Ok(child) => {
            put(at.wrapping_add(either(56, 32)).cast::<Word>(), 42);
            // SEE_MASK_NOCLOSEPROCESS
            let wants = get(at.wrapping_add(4).cast::<u32>()) & 0x40 != 0;
            put(at.wrapping_add(either(104, 56)).cast::<Word>(), if wants { crate::object::add(crate::object::Object::new(crate::object::Kind::Process(child)), false) } else { 0 });
            1
        }
        Err(why) => {
            put(at.wrapping_add(either(56, 32)).cast::<Word>(), if why <= 5 { why.into() } else { 31 });
            set_error(why);
            0
        }
    }
}
/// CommandLineToArgv: one block, the places first.
pub extern "win64" fn words_w(line: *const u16, count: *mut i32) -> Word {
    let line = wide(line);
    let words = if line.is_empty() { vec![crate::load::path(0).unwrap_or_default()] } else { crate::crt::words(&line) };
    let texts: Vec<Vec<u16>> = words.iter().map(|w| w.encode_utf16().collect()).collect();
    let at = memory::local_alloc(0, texts.iter().map(|t| 8 + 2 * t.len() as Word + 2).sum::<Word>() + 8);
    if at == 0 {
        return 0;
    }
    let (places, mut to) = (at as *mut Word, at + 8 * texts.len() as Word + 8);
    for (n, text) in texts.iter().enumerate() {
        put(places.wrapping_add(n), to);
        give(to as *mut u16, text);
        to += 2 * text.len() as Word + 2;
    }
    put(places.wrapping_add(texts.len()), 0);
    put(count, texts.len() as i32);
    at
}

// What a file is.

fn kind_name(path: &str, is_folder: bool) -> String {
    let end = wolfos_winpe::path::extension(path);
    match path.get(end + 1..).filter(|e| !e.is_empty()) {
        _ if is_folder => "File folder".into(),
        Some(ending) if ending.eq_ignore_ascii_case("exe") => "Application".into(),
        Some(ending) => ending.to_uppercase() + " File",
        None => "File".into(),
    }
}
/// SHFILEINFOW: icon, its number, attributes, name 260 and kind 80. Flags:
/// icon 0x100, name 0x200, kind 0x400, attributes 0x800, number 0x4000, small
/// 1, by attributes only 0x10, an item list 8.
pub extern "win64" fn file_info_w(path: *const u16, attributes: u32, to: *mut u8, size: u32, flags: u32) -> Word {
    let path = if flags & 8 != 0 { path_in(path).unwrap_or_default() } else { wide(path) };
    let is_folder = if flags & 0x10 != 0 { attributes & 0x10 != 0 } else {
        match files::info(&files::full(&path)) {
            Ok(info) => info.folder,
            Err(_) => return 0,
        }
    };
    // SHGFI_EXETYPE
    if flags & 0x2000 != 0 {
        return 0;
    }
    let picture = if is_folder { 1 } else { u32::from(path.to_ascii_lowercase().ends_with(".exe")) * 2 };
    if !to.is_null() && size >= 692 {
        if flags & 0x100 != 0 {
            put(to.cast::<Word>(), common::file_icon(picture, flags & 1 != 0));
        }
        if flags & 0x4100 != 0 {
            put(to.wrapping_add(either(8, 4)).cast::<u32>(), picture);
        }
        if flags & 0x800 != 0 {
            put(to.wrapping_add(either(12, 8)).cast::<u32>(), if is_folder { 0x2000_0000 } else { 0x4000_0000 });
        }
        if flags & 0x200 != 0 {
            let bare = path.trim_end_matches('\\');
            let name = bare.rsplit('\\').next().filter(|n| !n.is_empty()).unwrap_or(&path);
            give_text(&name.encode_utf16().collect::<Vec<_>>(), to.wrapping_add(either(16, 12)).cast(), 260);
        }
        if flags & 0x400 != 0 {
            give_text(&kind_name(&path, is_folder).encode_utf16().collect::<Vec<_>>(), to.wrapping_add(either(536, 532)).cast(), 80);
        }
    }
    // SHGFI_SYSICONINDEX answers the list the number is in.
    if flags & 0x4000 != 0 { common::file_list(flags & 1 != 0) } else { 1 }
}
pub extern "win64" fn extract_icons_w(path: *const u16, first: i32, large: *mut Word, small: *mut Word, count: u32) -> u32 {
    let path = files::full(&wide(path));
    let program = crate::load::path(0).unwrap_or_default();
    // Out of the program itself, which most ask for; others are not opened.
    let icons = if files::same_name(&path, &program) { crate::sign::icons(crate::load::program()) } else { Vec::new() };
    if first == -1 || large.is_null() && small.is_null() {
        return icons.len() as u32;
    }
    let mut done = 0;
    for (n, name) in icons.iter().skip(first.max(0) as usize).take(count as usize).enumerate() {
        for (to, side) in [(large, 32), (small, 16)] {
            if !to.is_null() {
                put(to.wrapping_add(n), crate::sign::own_icon(crate::load::program(), name, side));
            }
        }
        done += 1;
    }
    done
}

// Copying, moving and deleting.

fn inside(from: &str, to: &str) -> bool {
    let (from, to) = (from.to_lowercase(), to.to_lowercase());
    to.strip_prefix(&from).is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
}
fn copy(from: &str, to: &str, replace: bool) -> Result<(), u32> {
    let info = files::info(from)?;
    if !info.folder {
        return io::copy(from, to, !replace);
    }
    if inside(from, to) {
        return Err(INVALID_PARAMETER);
    }
    match files::make_folder(to) {
        Ok(()) | Err(ALREADY_EXISTS) => {}
        Err(why) => return Err(why),
    }
    files::entries(from)?.iter().try_for_each(|(name, _)| copy(&alloc::format!("{from}\\{name}"), &alloc::format!("{to}\\{name}"), replace))
}
fn delete(path: &str) -> Result<(), u32> {
    if !files::info(path)?.folder {
        return files::remove(path);
    }
    files::entries(path)?.iter().try_for_each(|(name, _)| delete(&alloc::format!("{path}\\{name}")))?;
    files::remove_folder(path)
}
/// Paths one after the other, and an empty one.
fn several(at: *const u16) -> Vec<String> {
    let (mut all, mut at) = (Vec::new(), at);
    while !at.is_null() && get(at) != 0 {
        all.push(files::full(&wide(at)));
        at = at.wrapping_add(length(at, usize::MAX) + 1);
    }
    all
}
/// The files a path with `*` or `?` means, or itself.
fn meant(path: &str) -> Result<Vec<String>, u32> {
    let name = &path[wolfos_winpe::path::file_name(path)..];
    if !name.contains(['*', '?']) {
        return Ok(vec![path.into()]);
    }
    let folder = path[..path.len() - name.len()].trim_end_matches('\\');
    let all = files::entries(if folder.len() == 2 { &path[..3] } else { folder })?;
    Ok(all.into_iter().filter(|(n, _)| wolfos_winpe::path::matches(n, name)).map(|(n, _)| alloc::format!("{folder}\\{n}")).collect())
}
/// SHFILEOPSTRUCTW, packed as it is in 64 bits: window, function, from, to,
/// flags, whether it was stopped.
pub extern "win64" fn operation_w(at: *mut u8) -> u32 {
    let word = |n: usize| get(at.wrapping_add(n).cast::<Word>());
    let (window, what, flags) = (word(0), get(at.wrapping_add(either(8, 4)).cast::<u32>()), get(at.wrapping_add(either(32, 16)).cast::<u16>()));
    let (from, to) = (several(word(either(16, 8)) as *const u16), several(word(either(24, 12)) as *const u16));
    put(at.wrapping_add(either(36, 18)).cast::<u32>(), 0);
    let done = (|| {
        let mut all = Vec::new();
        for path in &from {
            all.extend(meant(path)?);
        }
        // FOF_NOCONFIRMATION
        if what == 3 && flags & 0x10 == 0 && !all.is_empty() {
            let text = match &all[..] {
                [one] => alloc::format!("Delete \"{one}\"?"),
                all => alloc::format!("Delete these {} items?", all.len()),
            };
            if crate::dialog::message_box(window, &text, "Delete", 0x24) != 6 {
                put(at.wrapping_add(either(36, 18)).cast::<u32>(), 1);
                return Ok(());
            }
        }
        // FOF_MULTIDESTFILES
        let many = flags & 1 != 0 && to.len() == all.len();
        for (n, path) in all.iter().enumerate() {
            let into = |to: &String| -> String {
                if !many && (all.len() > 1 || files::info(to).is_ok_and(|i| i.folder)) { alloc::format!("{}\\{}", to.trim_end_matches('\\'), &path[wolfos_winpe::path::file_name(path)..]) } else { to.clone() }
            };
            let target = to.get(if many { n } else { 0 }).map(into);
            match (what, target) {
                (3, _) => delete(path)?,
                (2, Some(target)) => copy(path, &target, true)?,
                (1 | 4, Some(target)) => files::rename(path, &target, true)?,
                _ => return Err(INVALID_PARAMETER),
            }
        }
        Ok(())
    })();
    done.err().unwrap_or(0)
}

// Files that are dropped on a window (ADR-0585), or that a program has a list of in its
// clipboard.

pub extern "win64" fn drag_accept(window: Word, on: u32) {
    window::with(window, |w| {
        let takes = if on != 0 { window::ws::EX_ACCEPTFILES } else { 0 };
        w.ex = w.ex & !window::ws::EX_ACCEPTFILES | takes;
    });
}
/// The list of files that a window gets, dropped at a place of it: paths of WolfOS, one a
/// line.
pub fn list_dropped(paths: &str, at: (i32, i32)) -> Word {
    let mut list: Vec<u8> = [20, at.0, at.1, 0, 1].into_iter().flat_map(i32::to_le_bytes).collect();
    for path in paths.lines() {
        list.extend(files::from_native(path).encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    }
    list.extend([0; 2]);
    let to = memory::take(list.len(), 0);
    if to != 0 {
        crate::raw::room(to as *mut u8, list.len()).copy_from_slice(&list);
    }
    to
}
/// The files of such a list that are on the volume, as paths there, one a line.
pub fn listed(list: Word) -> String {
    let drop = list as *const u8;
    let mut paths = String::new();
    for name in dropped_names(drop) {
        if let Some(path) = files::on_volume(&String::from_utf16_lossy(&name)) {
            paths += &path;
            paths.push('\n');
        }
    }
    paths
}
/// DROPFILES: where the names are, a point, two flags; the last: UTF-16.
pub extern "win64" fn dropped_w(drop: *const u8, which: u32, to: *mut u16, room: u32) -> u32 {
    if drop.is_null() {
        return 0;
    }
    let names = dropped_names(drop);
    if which == u32::MAX {
        return names.len() as u32;
    }
    match names.get(which as usize) {
        Some(name) if to.is_null() => name.len() as u32,
        Some(name) => give_text(name, to, room as usize) as u32,
        None => 0,
    }
}
fn dropped_names(drop: *const u8) -> Vec<Vec<u16>> {
    let at = drop.wrapping_add(get(drop.cast::<u32>()) as usize);
    let mut names: Vec<Vec<u16>> = Vec::new();
    if get(drop.wrapping_add(16).cast::<u32>()) != 0 {
        let mut at = at.cast::<u16>();
        while get(at) != 0 {
            names.push(crate::text::units(at));
            at = at.wrapping_add(length(at, usize::MAX) + 1);
        }
    } else {
        let mut at = at;
        while get(at) != 0 {
            names.push(narrow(at).encode_utf16().collect());
            at = at.wrapping_add(length(at, usize::MAX) + 1);
        }
    }
    names
}
pub extern "win64" fn dropped_at(drop: *const u8, to: *mut [i32; 2]) -> u32 {
    put(to, get(drop.wrapping_add(4).cast()));
    1
}
/// There are no small pictures beside a clock here, and no bar of windows that
/// programs could ask or move.
pub extern "win64" fn no_tray(_what: u32, _data: Word) -> u32 {
    set_error(NOT_SUPPORTED);
    0
}
pub extern "win64" fn no_bar(_what: u32, _data: Word) -> Word {
    0
}
/// A list of documents used last is not kept.
pub extern "win64" fn no_recent(_flags: u32, _what: Word) {}
pub extern "win64" fn make_folder_w(window: Word, path: *const u16) -> u32 {
    make_folders_w(window, path, 0)
}
