//! COMDLG32 (ADR-0518): the questions many programs ask - which file, which
//! folder, which colour, which font.

use alloc::{string::String, vec, vec::Vec};

use crate::{Long, Word, either};
use crate::dialog::{end, frame, item, message_box, part, run_frame};
use crate::files;
use crate::gdi::{self, Font};
use crate::global::Global;
use crate::message::send;
use crate::raw::{get, give, length, maybe, put};
use crate::text::{maybe_narrow, maybe_wide, narrow, wide};
use crate::window::{self, wm, ws};
use crate::{common, shlwapi, things, user};
use wolfos_winpe::path;

static ERROR: Global<u32> = Global::new(0);
pub fn set_error(why: u32) {
    *ERROR.get() = why;
}
pub extern "win64" fn error() -> u32 {
    *ERROR.get()
}
pub fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}
pub fn text_of(window: Word, id: i32) -> String {
    let control = item(window, id);
    String::from_utf16_lossy(&window::with(control, |w| w.text.clone()).unwrap_or_default())
}
fn set_text(window: Word, id: i32, text: &str) {
    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    send(item(window, id), wm::SETTEXT, 0, text.as_ptr() as Long);
}
pub fn add_line(combo: Word, text: &str) {
    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    send(combo, 0x143, 0, text.as_ptr() as Long);
}

pub fn checked(window: Word, id: i32) -> bool {
    send(item(window, id), 0xf0, 0, 0) == 1
}

// Files.

#[derive(Default)]
struct Files {
    window: Word,
    folder: String,
    /// What each kind is called, and its patterns.
    kinds: Vec<(String, String)>,
    kind: usize,
    /// Typed instead of a name.
    pattern: Option<String>,
    save: bool,
    folders_only: bool,
    flags: u32,
    ending: String,
    there: Vec<(String, bool)>,
    chosen: Vec<String>,
}
static FILES: Global<Vec<Files>> = Global::new(Vec::new());
fn with<R>(f: impl FnOnce(&mut Files) -> R) -> Option<R> {
    FILES.get().last_mut().map(f)
}
const NAMES: i32 = 12;
const NAME: i32 = 13;
const KIND: i32 = 14;
const PLACE: i32 = 10;
const UP: i32 = 11;
const NEW: i32 = 15;
const PLACES: i32 = 16;
/// Places to begin at: the program's own files, and all the user's.
const STARTS: [(&str, &str); 4] = [("This program's files (C:)", "C:\\"), ("All files (Z:)", "Z:\\"), ("Desktop", "C:\\Desktop"), ("Documents", "C:\\Documents")];

fn size_text(bytes: u64) -> String {
    let mut room = [0u16; 32];
    shlwapi::size_text_w(bytes as i64, room.as_mut_ptr(), 32);
    wide(room.as_ptr())
}
fn list(window: Word) {
    let Some((folder, pattern, folders_only)) = with(|f| {
        let pattern = f.pattern.clone().unwrap_or_else(|| f.kinds.get(f.kind).map_or("*.*".into(), |k| k.1.clone()));
        (f.folder.clone(), pattern, f.folders_only)
    }) else { return };
    let mut all = files::entries(&folder).unwrap_or_default();
    all.retain(|(name, info)| info.folder || !folders_only && path::matches(name, &pattern));
    all.sort_by_key(|(name, info)| (!info.folder, name.to_lowercase()));
    let names = item(window, NAMES);
    send(names, wm::SETREDRAW, 0, 0);
    send(names, 0x1009, 0, 0);
    for (name, info) in &all {
        let date = if info.date == 0 { String::new() } else {
            let d = wolfos::Date::at(info.date.wrapping_add_signed(crate::time::zone()));
            alloc::format!("{}-{:02}-{:02} {:02}:{:02}", d.year, d.month, d.day, d.hour, d.minute)
        };
        let picture = if info.folder { 1 } else if name.to_ascii_lowercase().ends_with(".exe") { 2 } else { 0 };
        things::add_row(names, picture, &[name, &if info.folder { String::new() } else { size_text(info.size) }, &date]);
    }
    send(names, wm::SETREDRAW, 1, 0);
    set_text(window, PLACE, &folder);
    let place = STARTS.iter().position(|(_, at)| folder.eq_ignore_ascii_case(at)).map_or(-1, |n| n as Long);
    send(item(window, PLACES), 0x14e, place as Word, 0);
    with(|f| f.there = all.into_iter().map(|(name, info)| (name, info.folder)).collect());
}
fn go(window: Word, folder: &str) {
    let folder = files::full(folder);
    let folder = if folder.len() > 3 { folder.trim_end_matches('\\') } else { &folder };
    if let Err(why) = files::entries(folder) {
        let _ = why;
        message_box(window, &alloc::format!("{folder}\n\nThis folder cannot be opened."), "WolfBridge", 0x30);
        return;
    }
    with(|f| f.folder = files::spelled(folder));
    list(window);
}
/// Each name in quotes, or one without.
fn names_in(text: &str) -> Vec<String> {
    let text = text.trim();
    if text.starts_with('"') {
        return text.split('"').map(str::trim).filter(|t| !t.is_empty()).map(String::from).collect();
    }
    if text.is_empty() { Vec::new() } else { vec![text.into()] }
}
fn accept(window: Word) {
    let Some((folder, save, folders_only, flags, ending)) = with(|f| (f.folder.clone(), f.save, f.folders_only, f.flags, f.ending.clone())) else { return };
    let names = names_in(&text_of(window, NAME));
    if folders_only && names.is_empty() {
        with(|f| f.chosen = vec![folder]);
        end(window, 1);
        return;
    }
    if let [one] = &names[..] {
        if one.contains(['*', '?']) {
            with(|f| f.pattern = Some(one.clone()));
            list(window);
            return;
        }
        let path = files::full(&path::joined(&folder, one));
        if files::info(&path).is_ok_and(|i| i.folder) {
            if folders_only {
                with(|f| f.chosen = vec![path]);
                end(window, 1);
            } else {
                set_text(window, NAME, "");
                go(window, &path);
            }
            return;
        }
    }
    if names.is_empty() {
        return;
    }
    let mut chosen = Vec::new();
    for name in &names {
        let mut path = files::full(&path::joined(&folder, name));
        if path::extension(&path) == path.len() && !ending.is_empty() && (save || !files::exists(&path)) {
            path = path + "." + &ending;
        }
        let there = files::exists(&path);
        let words = if folders_only || !save && !there && flags & 0x1000 != 0 {
            Some("There is no such file.")
        } else if !there && flags & 0x800 != 0 && files::info(&path[..path::folder(&path)]).is_err() {
            Some("There is no such folder.")
        } else {
            None
        };
        if let Some(words) = words {
            message_box(window, &alloc::format!("{path}\n\n{words}"), "WolfBridge", 0x30);
            return;
        }
        // OFN_OVERWRITEPROMPT
        if save && there && flags & 2 != 0 && message_box(window, &alloc::format!("{path}\n\nThis file is already there. Replace it?"), "WolfBridge", 0x134) != 6 {
            return;
        }
        chosen.push(path);
    }
    with(|f| f.chosen = chosen);
    end(window, 1);
}
/// The names of what is chosen go into the field.
fn show_chosen(window: Word) {
    let chosen = things::chosen(item(window, NAMES));
    let Some(names) = with(|f| chosen.iter().filter_map(|&n| f.there.get(n)).filter(|(_, folder)| !folder || f.folders_only).map(|(name, _)| name.clone()).collect::<Vec<_>>()) else { return };
    match &names[..] {
        [] => {}
        [one] => set_text(window, NAME, one),
        all => set_text(window, NAME, &all.iter().map(|n| alloc::format!("\"{n}\"")).collect::<Vec<_>>().join(" ")),
    }
}
extern "win64" fn files_proc(window: Word, what: u32, w: Word, l: Long) -> Long {
    match what {
        wm::COMMAND => {
            let (id, code) = (w as i32 & 0xffff, w >> 16);
            match id {
                1 => accept(window),
                2 => {
                    end(window, 0);
                }
                UP if code == 0 => {
                    let folder = with(|f| f.folder.clone()).unwrap_or_default();
                    go(window, &folder[..path::folder(&folder)]);
                }
                NEW if code == 0 => {
                    let folder = with(|f| f.folder.clone()).unwrap_or_default();
                    let new = (1..100).map(|n| path::joined(&folder, &if n == 1 { String::from("New folder") } else { alloc::format!("New folder ({n})") })).find(|p| files::info(p).is_err());
                    if new.is_none_or(|new| files::make_folder(&new).is_err()) {
                        message_box(window, "A folder cannot be made here.", "WolfBridge", 0x30);
                    }
                    list(window);
                }
                KIND | PLACES if code == 1 => {
                    let n = send(l as Word, 0x147, 0, 0).max(0) as usize;
                    if id == PLACES {
                        if let Some((_, folder)) = STARTS.get(n) {
                            let _ = files::make_folder(folder);
                            go(window, folder);
                        }
                    } else {
                        with(|f| (f.kind, f.pattern) = (n, None));
                        list(window);
                    }
                }
                _ => return 0,
            }
            1
        }
        wm::NOTIFY if w == NAMES as Word => {
            let about = get(l as *const common::Head);
            match about.code {
                // LVN_ITEMCHANGED, NM_DBLCLK, NM_RETURN
                -101 => show_chosen(window),
                -3 | -4 => {
                    let chosen = things::chosen(about.from);
                    let folder = with(|f| match chosen[..] {
                        [n] => f.there.get(n).filter(|t| t.1).map(|t| path::joined(&f.folder, &t.0)),
                        _ => None,
                    }).flatten();
                    match folder {
                        Some(folder) => {
                            set_text(window, NAME, "");
                            go(window, &folder);
                        }
                        None => accept(window),
                    }
                }
                _ => {}
            }
            0
        }
        _ => 0,
    }
}
fn run(owner: Word, title: &str, name: &str, files_: Files) -> Option<Files> {
    let (save, folders_only, many) = (files_.save, files_.folders_only, files_.flags & 0x200 != 0);
    let made = frame(owner, title, (560, 390), files_proc);
    let window = made.0;
    if window == 0 {
        return None;
    }
    let (kinds, kind) = (files_.kinds.clone(), files_.kind);
    FILES.get().push(Files { window, ..files_ });
    let button = |text: &str, style: u32, place, id: i32| part(window, "Button", &units(text), ws::TABSTOP | style, place, id as Word);
    let places = part(window, "ComboBox", &[], ws::TABSTOP | 3, (12, 10, 200, 200), PLACES as Word);
    STARTS.iter().for_each(|(name, _)| add_line(places, name));
    button("&Up", 0, (220, 10, 60, 24), UP);
    if save || folders_only {
        button("&New Folder", 0, (286, 10, 100, 24), NEW);
    }
    part(window, "Static", &[], 0x80 | 0x4000, (12, 42, 536, 18), PLACE as Word);
    // LVS_REPORT, SHAREIMAGELISTS, SHOWSELALWAYS, SINGLESEL
    let names = part(window, "SysListView32", &[], ws::TABSTOP | 1 | 0x40 | 8 | if many { 0 } else { 4 } | 0x8000, (12, 62, 536, 220), NAMES as Word);
    send(names, 0x1003, 1, common::file_list(true) as Long);
    send(names, 0x1036, 0, 0x20);
    for (text, width, right) in [("Name", 290, false), ("Size", 90, true), ("Changed", 130, false)] {
        things::add_title(names, text, width, right);
    }
    part(window, "Static", &units(if folders_only { "&Folder:" } else { "File &name:" }), 0x200, (12, 294, 80, 22), 0xffff);
    let field = part(window, "Edit", &units(name), ws::TABSTOP | 0x80, (96, 294, 350, 22), NAME as Word);
    button(if folders_only { "OK" } else if save { "&Save" } else { "&Open" }, 1, (456, 292, 92, 26), 1);
    if !kinds.is_empty() {
        part(window, "Static", &units("&Kind:"), 0x200, (12, 324, 80, 22), 0xffff);
        let combo = part(window, "ComboBox", &[], ws::TABSTOP | 3 | ws::VSCROLL, (96, 324, 350, 200), KIND as Word);
        kinds.iter().for_each(|k| add_line(combo, &k.0));
        send(combo, 0x14e, kind as Word, 0);
    }
    button("Cancel", 0, (456, 324, 92, 26), 2);
    list(window);
    let answer = run_frame(made, field, 1);
    let mut all = FILES.get();
    let at = all.iter().position(|f| f.window == window)?;
    let files_ = all.remove(at);
    (answer == 1 && !files_.chosen.is_empty()).then_some(files_)
}
/// SHBrowseForFolder
pub fn folder(owner: Word, title: &str, start: Option<&str>) -> Option<String> {
    let folder = start.filter(|p| files::info(p).is_ok_and(|i| i.folder)).map_or_else(files::current, String::from);
    run(owner, title, "", Files { folder, folders_only: true, ..Files::default() })?.chosen.pop()
}

/// Where to save what is printed into a file.
pub fn pdf_name(title: &str) -> Option<String> {
    let name: String = title.chars().map(|letter| if "\\/:*?\"<>|".contains(letter) { '-' } else { letter }).collect();
    let kinds = vec![("PDF (*.pdf)".into(), "*.pdf".into())];
    let files_ = Files { folder: files::current(), kinds, save: true, flags: 2, ending: "pdf".into(), ..Files::default() };
    // A name that is there is asked about.
    run(crate::message::focused(), "Save As PDF", &alloc::format!("{name}.pdf"), files_)?.chosen.pop()
}

/// OPENFILENAME in its two kinds, which only differ in the letters.
struct Words {
    wide: bool,
}
impl Words {
    fn read(&self, at: Word) -> Option<String> {
        if self.wide { maybe_wide(at as *const u16) } else { maybe_narrow(at as *const u8) }
    }
    /// Pairs of texts until an empty one.
    fn pairs(&self, mut at: Word) -> Vec<(String, String)> {
        let mut all: Vec<String> = Vec::new();
        while at != 0 {
            let (text, size) = if self.wide {
                (wide(at as *const u16), 2 * (length(at as *const u16, usize::MAX) + 1))
            } else {
                (narrow(at as *const u8), length(at as *const u8, usize::MAX) + 1)
            };
            if text.is_empty() {
                break;
            }
            all.push(text);
            at += size as Word;
        }
        all.chunks(2).map(|p| (p[0].clone(), p.get(1).cloned().unwrap_or("*.*".into()))).collect()
    }
    /// How many letters a text has here.
    fn count(&self, text: &str) -> usize {
        if self.wide { text.encode_utf16().count() } else { text.len() }
    }
    fn write(&self, at: Word, text: &str) {
        if self.wide { give(at as *mut u16, &units(text)) } else { give(at as *mut u8, text.as_bytes()) }
    }
}
fn ask_file(at: *mut u8, save: bool, is_wide: bool) -> u32 {
    let words = Words { wide: is_wide };
    let long = |n: usize| get(at.wrapping_add(n).cast::<Word>());
    let word = |n: usize| get(at.wrapping_add(n).cast::<u32>());
    *ERROR.get() = 0;
    let (flags, before) = (word(either(96, 52)), words.read(long(either(48, 28))).unwrap_or_default());
    // A path in the name says where to begin.
    let (mut folder, mut name) = (words.read(long(either(80, 44))).filter(|f| !f.is_empty()), before);
    let bare = path::file_name(&name);
    if bare != 0 {
        folder = Some(name[..bare].into());
        name = name[bare..].into();
    }
    let folder = folder.map(|f| files::full(&f)).filter(|f| files::info(f).is_ok_and(|i| i.folder)).unwrap_or_else(files::current);
    let kinds = words.pairs(long(either(24, 12)));
    let title = words.read(long(either(88, 48))).unwrap_or(if save { "Save As" } else { "Open" }.into());
    let kind = (word(either(44, 24)) as usize).saturating_sub(1).min(kinds.len().saturating_sub(1));
    let made = Files { folder, kinds, kind, save, flags, ending: words.read(long(either(104, 60))).unwrap_or_default(), ..Files::default() };
    let Some(done) = run(long(either(8, 4)), &title, &name, made) else { return 0 };
    // One path; or the folder and then each name, with a zero between them.
    let first = &done.chosen[0];
    let part_ = path::file_name(first);
    // OFN_EXPLORER: zeros between them, and else spaces.
    let between = if flags & 0x8_0000 != 0 { "\0" } else { " " };
    let (text, offset) = if done.chosen.len() == 1 {
        (first.clone(), words.count(&first[..part_]))
    } else {
        let folder = &first[..path::folder(first)];
        let names: Vec<&str> = done.chosen.iter().map(|p| &p[path::file_name(p)..]).collect();
        (alloc::format!("{folder}{between}{}{}", names.join(between), if between == "\0" { "\0" } else { "" }), words.count(folder) + 1)
    };
    let needed = words.count(&text) + 1;
    if needed > word(either(56, 32)) as usize {
        // FNERR_BUFFERTOOSMALL, and how much it needs in the first letters
        *ERROR.get() = 0x3003;
        if word(either(56, 32)) >= 2 && long(either(48, 28)) != 0 {
            put(long(either(48, 28)) as *mut u16, needed.min(0xffff) as u16);
        }
        return 0;
    }
    words.write(long(either(48, 28)), &text);
    let title_name = &first[part_..];
    if long(either(64, 36)) != 0 && words.count(title_name) < word(either(72, 40)) as usize {
        words.write(long(either(64, 36)), title_name);
    }
    put(at.wrapping_add(either(44, 24)).cast::<u32>(), done.kind as u32 + 1);
    put(at.wrapping_add(either(100, 56)).cast::<u16>(), offset as u16);
    let ending = path::extension(first);
    put(at.wrapping_add(either(102, 58)).cast::<u16>(), if ending < first.len() { words.count(&first[..ending]) as u16 + 1 } else { 0 });
    // OFN_READONLY is not offered; OFN_NOCHANGEDIR
    put(at.wrapping_add(either(96, 52)).cast::<u32>(), flags & !1);
    if flags & 8 == 0 {
        let _ = files::set_current(&done.folder);
    }
    1
}
pub extern "win64" fn open_w(at: *mut u8) -> u32 {
    ask_file(at, false, true)
}
pub extern "win64" fn open_a(at: *mut u8) -> u32 {
    ask_file(at, false, false)
}
pub extern "win64" fn save_w(at: *mut u8) -> u32 {
    ask_file(at, true, true)
}
pub extern "win64" fn save_a(at: *mut u8) -> u32 {
    ask_file(at, true, false)
}

// Colours.

static COLOURS: Global<([u32; 64], u32)> = Global::new(([0; 64], 0));
const FIRST_COLOUR: i32 = 100;
/// The usual ones: six rows of eight shades, from red to grey.
fn usual() -> [u32; 48] {
    core::array::from_fn(|n| {
        let (row, column) = (n / 8, n % 8);
        if column == 7 {
            let light = row as u32 * 51;
            return light * 0x1_0101;
        }
        let pure = [0xff0000, 0xff8000, 0xffff00, 0x00c000, 0x00c0c0, 0x0000ff, 0xc000c0][column];
        match row {
            0 => wolfos_winpe::draw::mixed(0xffffff, pure, 180),
            1 => wolfos_winpe::draw::mixed(0xffffff, pure, 110),
            2 => pure,
            n => wolfos_winpe::draw::mixed(0, pure, n as u32 * 55 - 100),
        }
    })
}
fn show_colour(window: Word, with_words: bool) {
    let colour = COLOURS.get().1;
    if with_words {
        for (n, id) in [30, 31, 32].into_iter().enumerate() {
            set_text(window, id, &alloc::format!("{}", colour >> (16 - 8 * n) & 0xff));
        }
    }
    window::invalidate(item(window, 40), None, false);
}
extern "win64" fn colours_proc(window: Word, what: u32, w: Word, l: Long) -> Long {
    match what {
        wm::DRAWITEM => {
            let about = get(l as *const user::DrawItem);
            let n = w as i32 - FIRST_COLOUR;
            let colour = if n < 0 { COLOURS.get().1 } else { COLOURS.get().0[n as usize & 63] };
            gdi::fill_colour(about.dc, about.place, if about.state & 0x10 != 0 { 0x0067c0 } else { 0x808080 });
            gdi::fill_colour(about.dc, about.place.grown(-1, -1), 0xffffff);
            gdi::fill_colour(about.dc, about.place.grown(-2, -2), colour);
            1
        }
        wm::COMMAND => {
            let (id, code) = (w as i32 & 0xffff, w >> 16);
            match (id, code) {
                (1, _) => {
                    end(window, 1);
                }
                (2, _) => {
                    end(window, 0);
                }
                (30..=32, 0x300) => {
                    let parts = [30, 31, 32].map(|id| text_of(window, id).trim().parse::<u32>().unwrap_or(0).min(255));
                    COLOURS.get().1 = parts[0] << 16 | parts[1] << 8 | parts[2];
                    show_colour(window, false);
                }
                (41, 0) => {
                    // The first free one of the program's own, or the first.
                    {
                        let mut colours = COLOURS.get();
                        let new = colours.1;
                        let at = (48..64).find(|&n| colours.0[n] == 0xffffff).unwrap_or(48);
                        colours.0[at] = new;
                    }
                    window::invalidate(window, None, false);
                    (48..64).for_each(|n| window::invalidate(item(window, FIRST_COLOUR + n), None, false));
                }
                (FIRST_COLOUR..=163, 0) => {
                    {
                        let mut colours = COLOURS.get();
                        colours.1 = colours.0[(id - FIRST_COLOUR) as usize];
                    }
                    show_colour(window, true);
                }
                _ => return 0,
            }
            1
        }
        _ => 0,
    }
}
/// CHOOSECOLOR: owner 8, colour 24, own colours 32, flags 40.
pub extern "win64" fn colour(at: *mut u8) -> u32 {
    *ERROR.get() = 0;
    let own = get(at.wrapping_add(either(32, 16)).cast::<*mut u32>());
    let made = frame(get(at.wrapping_add(either(8, 4)).cast()), "Color", (330, 330), colours_proc);
    let window = made.0;
    if window == 0 {
        return 0;
    }
    {
        let mut colours = COLOURS.get();
        colours.0[..48].copy_from_slice(&usual());
        for n in 0..16 {
            colours.0[48 + n] = if own.is_null() { 0xff_ffff } else { gdi::colour(get(own.wrapping_add(n))) };
        }
        // CC_RGBINIT
        colours.1 = if get(at.wrapping_add(either(40, 20)).cast::<u32>()) & 1 != 0 { gdi::colour(get(at.wrapping_add(either(24, 12)).cast())) } else { 0 };
    }
    let mut first = 0;
    for n in 0..64i32 {
        let place = (12 + n % 8 * 26, 10 + n / 8 * 24 + if n >= 48 { 24 } else { 0 }, 22, 20);
        let button = part(window, "Button", &[], 0xb | if n == 0 || n == 48 { ws::TABSTOP | ws::GROUP } else { 0 }, place, (FIRST_COLOUR + n) as Word);
        if n == 0 {
            first = button;
        }
    }
    part(window, "Static", &units("Own colors:"), 0, (12, 158, 150, 16), 0xffff);
    part(window, "Button", &[], 0xb, (236, 10, 82, 60), 40);
    for (n, name) in ["&Red:", "&Green:", "&Blue:"].into_iter().enumerate() {
        let y = 82 + n as i32 * 28;
        part(window, "Static", &units(name), 0x200, (236, y, 40, 22), 0xffff);
        // ES_NUMBER
        part(window, "Edit", &[], ws::TABSTOP | 0x2000, (278, y, 40, 22), 30 + n as Word);
    }
    part(window, "Button", &units("&Keep"), ws::TABSTOP, (236, 172, 82, 26), 41);
    part(window, "Button", &units("OK"), ws::TABSTOP | 1, (146, 292, 82, 26), 1);
    part(window, "Button", &units("Cancel"), ws::TABSTOP, (236, 292, 82, 26), 2);
    show_colour(window, true);
    let answer = run_frame(made, first, 1);
    let colours = COLOURS.get();
    if !own.is_null() {
        (0..16).for_each(|n| put(own.wrapping_add(n), gdi::colour(colours.0[48 + n])));
    }
    if answer == 1 {
        put(at.wrapping_add(either(24, 12)).cast(), gdi::colour(colours.1));
    }
    (answer == 1).into()
}

// Fonts: one family, in its styles and any size.

static FONT: Global<(Font, i32)> = Global::new((Font { height: 0, width: 0, angle: [0; 2], weight: 0, italic: 0, underline: 0, strike: 0, charset: 0, precision: [0; 3], pitch: 0, face: [0; 32] }, 0));
const STYLES: [(&str, i32, u8); 4] = [("Regular", 400, 0), ("Italic", 400, 1), ("Bold", 700, 0), ("Bold Italic", 700, 1)];
const SIZES: [i32; 16] = [8, 9, 10, 11, 12, 14, 16, 18, 20, 22, 24, 26, 28, 36, 48, 72];
fn show_font(window: Word) {
    let combo = |id: i32| send(item(window, id), 0x147, 0, 0);
    let style = STYLES.get(combo(20) as usize).unwrap_or(&STYLES[0]);
    let points = SIZES.get(combo(21) as usize).copied().unwrap_or(10);
    let checked = |id: i32| u8::from(send(item(window, id), 0xf0, 0, 0) == 1);
    let new = {
        let mut font = FONT.get();
        font.1 = points;
        font.0.height = -(points * 96 / 72);
        (font.0.weight, font.0.italic, font.0.underline, font.0.strike) = (style.1, style.2, checked(22), checked(23));
        font.0
    };
    let sample = item(window, 24);
    let old = send(sample, wm::GETFONT, 0, 0) as Word;
    send(sample, wm::SETFONT, gdi::new_font(new), 1);
    if old != gdi::GUI_FONT {
        gdi::delete_object(old);
    }
    window::invalidate(sample, None, true);
}
extern "win64" fn font_proc(window: Word, what: u32, w: Word, _l: Long) -> Long {
    if what != wm::COMMAND {
        return 0;
    }
    match w & 0xffff {
        1 => {
            end(window, 1);
        }
        2 => {
            end(window, 0);
        }
        20..=23 => show_font(window),
        _ => return 0,
    }
    1
}
/// CHOOSEFONT: owner 8, font 24, tenths of points 32, flags 36, colour 40, kind 88.
fn ask_font(at: *mut u8, old: Option<Font>) -> Option<(Font, i32)> {
    *ERROR.get() = 0;
    let made = frame(get(at.wrapping_add(either(8, 4)).cast()), "Font", (340, 250), font_proc);
    let window = made.0;
    if window == 0 {
        return None;
    }
    let mut font = old.unwrap_or(Font { height: -13, weight: 400, ..Font::default() });
    font.face = [0; 32];
    font.face.iter_mut().zip(gdi::FAMILY.encode_utf16()).for_each(|(to, unit)| *to = unit);
    let points = if font.height == 0 { 10 } else { font.height.abs() * 72 / 96 };
    *FONT.get() = (font, points);
    part(window, "Static", &units(&alloc::format!("Font: {}", gdi::FAMILY)), 0, (12, 12, 316, 18), 0xffff);
    part(window, "Static", &units("&Style:"), 0x200, (12, 38, 50, 22), 0xffff);
    let styles = part(window, "ComboBox", &[], ws::TABSTOP | 3, (64, 38, 130, 160), 20);
    STYLES.iter().for_each(|s| add_line(styles, s.0));
    let now = STYLES.iter().position(|s| (s.1 > 550) == (font.weight > 550) && (s.2 != 0) == (font.italic != 0)).unwrap_or(0);
    send(styles, 0x14e, now as Word, 0);
    part(window, "Static", &units("Si&ze:"), 0x200, (206, 38, 40, 22), 0xffff);
    let sizes = part(window, "ComboBox", &[], ws::TABSTOP | 3 | ws::VSCROLL, (248, 38, 80, 200), 21);
    SIZES.iter().for_each(|s| add_line(sizes, &alloc::format!("{s}")));
    let size = SIZES.iter().position(|s| *s >= points).unwrap_or(SIZES.len() - 1);
    send(sizes, 0x14e, size as Word, 0);
    for (text, id, x, on) in [("&Underlined", 22, 64, font.underline), ("Stri&kethrough", 23, 180, font.strike)] {
        let check = part(window, "Button", &units(text), ws::TABSTOP | 3, (x, 70, 120, 20), id);
        send(check, 0xf1, Word::from(on != 0), 0);
    }
    // SS_CENTER, SS_CENTERIMAGE
    part(window, "Static", &units("AaBbĞğİıŞş 123"), 1 | 0x200 | ws::BORDER, (12, 100, 316, 96), 24);
    part(window, "Button", &units("OK"), ws::TABSTOP | 1, (156, 212, 82, 26), 1);
    part(window, "Button", &units("Cancel"), ws::TABSTOP, (246, 212, 82, 26), 2);
    show_font(window);
    let answer = run_frame(made, styles, 1);
    let done = *FONT.get();
    if answer != 1 {
        return None;
    }
    put(at.wrapping_add(either(32, 16)).cast::<i32>(), done.1 * 10);
    // SCREEN_FONTTYPE and what it is
    put(at.wrapping_add(either(88, 48)).cast::<u16>(), 0x2000 | if done.0.weight > 550 { 0x100 } else { 0 } | if done.0.italic != 0 { 0x200 } else { 0 });
    Some(done)
}
pub extern "win64" fn font_w(at: *mut u8) -> u32 {
    let to = get(at.wrapping_add(either(24, 12)).cast::<*mut Font>());
    // CF_INITTOLOGFONTSTRUCT
    let old = (get(at.wrapping_add(either(36, 20)).cast::<u32>()) & 0x40 != 0 && !to.is_null()).then(|| get(to));
    ask_font(at, old).map(|(font, _)| maybe(to, font)).is_some().into()
}
