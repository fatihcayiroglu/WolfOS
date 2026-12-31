//! The registry (ADR-0518): one for all Windows programs, kept as text in
//! `C:\registry.txt`. `HKEY_CURRENT_USER` may be written; what Windows would
//! say about the machine can be read and is not kept.

use alloc::{string::String, vec::Vec};

use crate::Word;
use crate::files::{self, error::*, same_name};
use crate::global::Global;
use crate::raw::{get, maybe, put};
use crate::text::{maybe_narrow, maybe_wide};
use wolfos_winpe::registry::{DWORD, EXPAND, Registry, TEXT, Value};

const FILE: &str = "C:\\registry.txt";
const MORE_DATA: u32 = 234;
const NO_MORE_ITEMS: u32 = 259;
const KEY_DELETED: u32 = 1018;
/// REG_MULTI_SZ
const LIST: u32 = 7;
/// Handles of keys, apart from all others.
const FIRST: Word = 0x5245_0000;

struct State {
    all: Option<Registry>,
    /// What the file was like when it was read or written: size and date.
    seen: Option<(u64, u64)>,
    changed: bool,
    open: Vec<Option<(String, bool)>>,
}
static STATE: Global<State> = Global::new(State { all: None, seen: None, changed: false, open: Vec::new() });

fn root(key: Word) -> Option<&'static str> {
    Some(match key as u32 {
        0x8000_0000 => "HKEY_LOCAL_MACHINE\\Software\\Classes",
        0x8000_0001 => "HKEY_CURRENT_USER",
        0x8000_0002 => "HKEY_LOCAL_MACHINE",
        0x8000_0003 => "HKEY_USERS",
        0x8000_0005 => "HKEY_LOCAL_MACHINE\\System\\CurrentControlSet\\Hardware Profiles\\Current",
        _ => return None,
    })
}
/// What is there without any program having written it.
fn ours(all: &mut Registry) {
    let text = |t: &str| t.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
    let [major, minor, build] = crate::kernel::VERSION;
    let version = "HKEY_LOCAL_MACHINE\\Software\\Microsoft\\Windows NT\\CurrentVersion";
    let folders = "HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Shell Folders";
    for key in ["HKEY_CURRENT_USER\\Software", "HKEY_LOCAL_MACHINE\\Software\\Classes", "HKEY_USERS", "HKEY_LOCAL_MACHINE\\System\\CurrentControlSet", version, folders] {
        all.create(key);
    }
    for (name, value) in [("ProductName", "WolfOS"), ("CurrentVersion", "6.3"), ("CurrentBuild", &alloc::format!("{build}")), ("SystemRoot", "C:\\Windows")] {
        all.set(version, name, TEXT, &text(value));
    }
    all.set(version, "CurrentMajorVersionNumber", DWORD, &major.to_le_bytes());
    all.set(version, "CurrentMinorVersionNumber", DWORD, &minor.to_le_bytes());
    // How the desktop looks (ADR-0629), for programs that follow it by themselves.
    let look = wolfos::Window::look();
    let light = u32::from(look.apart || look.theme == wolfos::look::Theme::Light);
    let accent = 0xff00_0000 | crate::gdi::colour(crate::gdi::dress().accent);
    let windows = "HKEY_CURRENT_USER\\Software\\Microsoft\\Windows";
    for (key, name, value) in [("CurrentVersion\\Themes\\Personalize", "AppsUseLightTheme", light), ("CurrentVersion\\Themes\\Personalize", "SystemUsesLightTheme", light), ("DWM", "AccentColor", accent)] {
        let key = alloc::format!("{windows}\\{key}");
        all.create(&key);
        all.set(&key, name, DWORD, &value.to_le_bytes());
    }
    for (name, place) in crate::shell::FOLDERS {
        all.set(folders, name, TEXT, &text(place));
    }
}
impl State {
    fn read(&mut self) {
        let seen = files::info(FILE).ok().map(|i| (i.size, i.date));
        if self.all.is_some() && (self.changed || self.seen == seen) {
            return;
        }
        let there = files::whole(FILE).and_then(|bytes| Registry::read(&String::from_utf8(bytes).ok()?));
        if there.is_none() && seen.is_some_and(|(size, _)| size != 0) {
            // Kept for a person to look at, and not written over.
            println!("win: {FILE} cannot be read; it is kept as registry.old");
            let _ = files::rename(FILE, "C:\\registry.old", true);
        }
        let mut all = there.unwrap_or_default();
        ours(&mut all);
        (self.all, self.seen) = (Some(all), seen);
    }
    fn save(&mut self) -> Result<(), u32> {
        let Some(all) = self.all.as_ref().filter(|_| self.changed) else { return Ok(()) };
        // Only the user's part is anybody's to keep.
        let text = all.text_of("HKEY_CURRENT_USER");
        files::replace(FILE, text.as_bytes())?;
        self.changed = false;
        self.seen = files::info(FILE).ok().map(|i| (i.size, i.date));
        Ok(())
    }
    fn path(&self, key: Word) -> Result<(String, bool), u32> {
        if let Some(root) = root(key) {
            return Ok((root.into(), true));
        }
        let n = key.checked_sub(FIRST).filter(|n| n % 4 == 0).ok_or(INVALID_HANDLE)? / 4;
        self.open.get(n as usize).cloned().flatten().ok_or(INVALID_HANDLE)
    }
    fn add(&mut self, path: String, writes: bool) -> Word {
        let n = self.open.iter().position(Option::is_none).unwrap_or(self.open.len());
        if n == self.open.len() {
            self.open.push(None);
        }
        self.open[n] = Some((path, writes));
        FIRST + 4 * n as Word
    }
}
/// The state and the key's path, in which to look.
fn within(key: Word, more: Option<&str>) -> Result<(core::cell::RefMut<'static, State>, String, bool), u32> {
    let mut state = STATE.get();
    let (mut path, writes) = state.path(key)?;
    state.read();
    if let Some(more) = more.filter(|m| !m.is_empty()) {
        path = path + "\\" + more;
    }
    Ok((state, path, writes))
}
fn known(state: &mut State) -> Result<&mut Registry, u32> {
    state.all.as_mut().ok_or(NOT_ENOUGH_MEMORY)
}
fn may_write(path: &str) -> Result<(), u32> {
    let root = path.split('\\').next().unwrap_or(path);
    if same_name(root, "HKEY_CURRENT_USER") { Ok(()) } else { Err(ACCESS_DENIED) }
}
fn code(done: Result<(), u32>) -> u32 {
    done.err().unwrap_or(0)
}
pub fn save() {
    if STATE.get().save().is_err() {
        println!("win: the registry was not saved");
    }
}

// Rights: anything that writes, or all.
const WRITES: u32 = 0x5200_0026;

fn open(key: Word, name: Option<String>, rights: u32, to: *mut Word) -> u32 {
    code((|| {
        let (mut state, path, _) = within(key, name.as_deref())?;
        if !known(&mut state)?.has(&path) {
            return Err(FILE_NOT_FOUND);
        }
        // MAXIMUM_ALLOWED asks for what there is.
        let writes = may_write(&path).is_ok();
        if rights & WRITES != 0 && rights & 0x200_0000 == 0 && !writes {
            return Err(ACCESS_DENIED);
        }
        let handle = state.add(path, rights & (WRITES | 0x200_0000) != 0 && writes);
        put(to, handle);
        Ok(())
    })())
}
pub extern "win64" fn open_w(key: Word, name: *const u16, _options: u32, rights: u32, to: *mut Word) -> u32 {
    open(key, maybe_wide(name), rights, to)
}
pub extern "win64" fn open_a(key: Word, name: *const u8, _options: u32, rights: u32, to: *mut Word) -> u32 {
    open(key, maybe_narrow(name), rights, to)
}
pub extern "win64" fn open_old_w(key: Word, name: *const u16, to: *mut Word) -> u32 {
    open(key, maybe_wide(name), 0x200_0000, to)
}
pub extern "win64" fn open_old_a(key: Word, name: *const u8, to: *mut Word) -> u32 {
    open(key, maybe_narrow(name), 0x200_0000, to)
}
fn create(key: Word, name: Option<String>, rights: u32, to: *mut Word, how: *mut u32) -> u32 {
    code((|| {
        let (mut state, path, _) = within(key, name.as_deref())?;
        let new = !known(&mut state)?.has(&path);
        if new || rights & WRITES != 0 && rights & 0x200_0000 == 0 {
            may_write(&path)?;
        }
        if new {
            known(&mut state)?.create(&path);
            state.changed = true;
        }
        let writes = may_write(&path).is_ok() && rights & (WRITES | 0x200_0000) != 0;
        let handle = state.add(path, writes);
        put(to, handle);
        maybe(how, if new { 1 } else { 2 });
        Ok(())
    })())
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn create_w(key: Word, name: *const u16, _zero: u32, _class: Word, _options: u32, rights: u32, _security: Word, to: *mut Word, how: *mut u32) -> u32 {
    create(key, maybe_wide(name), rights, to, how)
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn create_a(key: Word, name: *const u8, _zero: u32, _class: Word, _options: u32, rights: u32, _security: Word, to: *mut Word, how: *mut u32) -> u32 {
    create(key, maybe_narrow(name), rights, to, how)
}
pub extern "win64" fn create_old_w(key: Word, name: *const u16, to: *mut Word) -> u32 {
    create(key, maybe_wide(name), 0x200_0000, to, core::ptr::null_mut())
}
pub extern "win64" fn create_old_a(key: Word, name: *const u8, to: *mut Word) -> u32 {
    create(key, maybe_narrow(name), 0x200_0000, to, core::ptr::null_mut())
}
pub extern "win64" fn close(key: Word) -> u32 {
    if root(key).is_some() {
        return 0;
    }
    let mut state = STATE.get();
    code(state.path(key).and_then(|_| {
        state.open[((key - FIRST) / 4) as usize] = None;
        state.save()
    }))
}
pub extern "win64" fn flush(key: Word) -> u32 {
    let mut state = STATE.get();
    code(state.path(key).and_then(|_| state.save()))
}

/// The bytes of a value as a program of narrow text has them.
fn narrowed(value: &Value) -> Vec<u8> {
    if !matches!(value.kind, TEXT | EXPAND | LIST) {
        return value.data.clone();
    }
    let units: Vec<u16> = value.data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&units).into_bytes()
}
fn widened(kind: u32, data: &[u8]) -> Vec<u8> {
    if !matches!(kind, TEXT | EXPAND | LIST) {
        return data.into();
    }
    String::from_utf8_lossy(data).encode_utf16().flat_map(u16::to_le_bytes).collect()
}
/// The value's bytes, as many as there is room for all of them.
fn hand_over(data: &[u8], to: *mut u8, size: *mut u32) -> u32 {
    if size.is_null() {
        return if to.is_null() { 0 } else { INVALID_PARAMETER };
    }
    let room = get(size) as usize;
    put(size, data.len() as u32);
    if to.is_null() {
        return 0;
    }
    if room < data.len() {
        return MORE_DATA;
    }
    crate::raw::room(to, data.len()).copy_from_slice(data);
    0
}
fn value_of(key: Word, more: Option<&str>, name: &str) -> Result<Value, u32> {
    let (mut state, path, _) = within(key, more)?;
    let all = known(&mut state)?;
    if !all.has(&path) {
        return Err(if more.is_some() { FILE_NOT_FOUND } else { KEY_DELETED });
    }
    all.get(&path, name).cloned().ok_or(FILE_NOT_FOUND)
}
pub extern "win64" fn query_w(key: Word, name: *const u16, _zero: Word, kind: *mut u32, to: *mut u8, size: *mut u32) -> u32 {
    match value_of(key, None, &maybe_wide(name).unwrap_or_default()) {
        Ok(value) => {
            maybe(kind, value.kind);
            hand_over(&value.data, to, size)
        }
        Err(why) => why,
    }
}
pub extern "win64" fn query_a(key: Word, name: *const u8, _zero: Word, kind: *mut u32, to: *mut u8, size: *mut u32) -> u32 {
    match value_of(key, None, &maybe_narrow(name).unwrap_or_default()) {
        Ok(value) => {
            maybe(kind, value.kind);
            hand_over(&narrowed(&value), to, size)
        }
        Err(why) => why,
    }
}
/// RegGetValue: only of the kinds wanted, with what `%NAME%` stands for.
#[allow(clippy::too_many_arguments)]
fn get_value(key: Word, more: Option<String>, name: Option<String>, flags: u32, kind: *mut u32, to: *mut u8, size: *mut u32, is_wide: bool) -> u32 {
    let mut value = match value_of(key, more.as_deref(), &name.unwrap_or_default()) {
        Ok(value) => value,
        Err(why) => return why,
    };
    if value.kind == EXPAND && flags & 0x1000_0000 == 0 {
        let units: Vec<u16> = value.data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let text = crate::kernel::expand(String::from_utf16_lossy(&units).trim_end_matches('\0'));
        value.data = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        value.kind = TEXT;
    }
    // RRF_RT_REG_NONE 1, SZ 2, EXPAND_SZ 4, BINARY 8, DWORD 16, MULTI_SZ 32, QWORD 64
    let bit = match value.kind {
        LIST => 32,
        11 => 64,
        kind @ 0..=4 => 1 << kind,
        _ => 0,
    };
    if flags & 0xffff != 0xffff && flags & bit == 0 {
        // ERROR_UNSUPPORTED_TYPE
        return 1630;
    }
    if matches!(value.kind, TEXT | EXPAND) && !value.data.ends_with(&[0, 0]) {
        value.data.extend([0, 0]);
    }
    maybe(kind, value.kind);
    let data = if is_wide { value.data } else { narrowed(&value) };
    hand_over(&data, to, size)
}
pub extern "win64" fn get_value_w(key: Word, more: *const u16, name: *const u16, flags: u32, kind: *mut u32, to: *mut u8, size: *mut u32) -> u32 {
    get_value(key, maybe_wide(more), maybe_wide(name), flags, kind, to, size, true)
}
pub extern "win64" fn get_value_a(key: Word, more: *const u8, name: *const u8, flags: u32, kind: *mut u32, to: *mut u8, size: *mut u32) -> u32 {
    get_value(key, maybe_narrow(more), maybe_narrow(name), flags, kind, to, size, false)
}
fn set(key: Word, name: &str, kind: u32, data: &[u8]) -> u32 {
    code((|| {
        let (mut state, path, writes) = within(key, None)?;
        may_write(&path)?;
        if !writes {
            return Err(ACCESS_DENIED);
        }
        let all = known(&mut state)?;
        if !all.has(&path) {
            return Err(KEY_DELETED);
        }
        if !all.set(&path, name, kind, data) {
            return Err(DISK_FULL);
        }
        state.changed = true;
        Ok(())
    })())
}
pub extern "win64" fn set_w(key: Word, name: *const u16, _zero: u32, kind: u32, data: *const u8, size: u32) -> u32 {
    set(key, &maybe_wide(name).unwrap_or_default(), kind, crate::raw::bytes(data, size as usize))
}
pub extern "win64" fn set_a(key: Word, name: *const u8, _zero: u32, kind: u32, data: *const u8, size: u32) -> u32 {
    set(key, &maybe_narrow(name).unwrap_or_default(), kind, &widened(kind, crate::raw::bytes(data, size as usize)))
}
fn unset(key: Word, name: &str) -> u32 {
    code((|| {
        let (mut state, path, writes) = within(key, None)?;
        may_write(&path)?;
        if !writes {
            return Err(ACCESS_DENIED);
        }
        if !known(&mut state)?.unset(&path, name) {
            return Err(FILE_NOT_FOUND);
        }
        state.changed = true;
        Ok(())
    })())
}
pub extern "win64" fn unset_w(key: Word, name: *const u16) -> u32 {
    unset(key, &maybe_wide(name).unwrap_or_default())
}
pub extern "win64" fn unset_a(key: Word, name: *const u8) -> u32 {
    unset(key, &maybe_narrow(name).unwrap_or_default())
}
fn delete(key: Word, name: Option<String>, all_of_it: bool) -> u32 {
    code((|| {
        let (mut state, path, _) = within(key, name.as_deref())?;
        may_write(&path)?;
        let all = known(&mut state)?;
        if !all.has(&path) {
            return Err(FILE_NOT_FOUND);
        }
        if !path.contains('\\') || !all.remove(&path, all_of_it) {
            return Err(ACCESS_DENIED);
        }
        state.changed = true;
        Ok(())
    })())
}
pub extern "win64" fn delete_w(key: Word, name: *const u16) -> u32 {
    delete(key, maybe_wide(name), false)
}
pub extern "win64" fn delete_a(key: Word, name: *const u8) -> u32 {
    delete(key, maybe_narrow(name), false)
}
pub extern "win64" fn delete_ex_w(key: Word, name: *const u16, _view: u32, _zero: u32) -> u32 {
    delete(key, maybe_wide(name), false)
}
/// `SHDeleteEmptyKey`: ERROR_KEY_HAS_CHILDREN if keys are in it.
pub extern "win64" fn delete_empty_w(key: Word, name: *const u16) -> u32 {
    let mut open = 0;
    let there = open_w(key, name, 0, 1, &mut open);
    if there != 0 {
        return there;
    }
    let is_empty = key_at(open, 0).is_err();
    close(open);
    if is_empty { delete_w(key, name) } else { 1020 }
}
pub extern "win64" fn delete_tree_w(key: Word, name: *const u16) -> u32 {
    delete(key, maybe_wide(name), true)
}

/// `SHGetValue` and the like of SHLWAPI: a value of a key below one.
pub extern "win64" fn at_once_w(key: Word, more: *const u16, name: *const u16, kind: *mut u32, to: *mut u8, size: *mut u32) -> u32 {
    get_value_w(key, more, name, 0xffff, kind, to, size)
}
pub extern "win64" fn at_once_a(key: Word, more: *const u8, name: *const u8, kind: *mut u32, to: *mut u8, size: *mut u32) -> u32 {
    get_value_a(key, more, name, 0xffff, kind, to, size)
}
pub extern "win64" fn set_at_once_w(key: Word, more: *const u16, name: *const u16, kind: u32, data: *const u8, size: u32) -> u32 {
    let mut open = 0;
    let made = create_w(key, more, 0, 0, 0, 2, 0, &mut open, core::ptr::null_mut());
    if made != 0 {
        return made;
    }
    let answer = set_w(open, name, 0, kind, data, size);
    close(open);
    answer
}
pub extern "win64" fn unset_at_once_w(key: Word, more: *const u16, name: *const u16) -> u32 {
    let mut open = 0;
    let there = open_w(key, more, 0, 2, &mut open);
    if there != 0 {
        return there;
    }
    let answer = unset_w(open, name);
    close(open);
    answer
}

/// A name by its number, and how long it is without its zero.
fn name_to<T: Copy + Default>(units: &[T], to: *mut T, count: *mut u32) -> u32 {
    if units.len() >= get(count) as usize {
        return MORE_DATA;
    }
    crate::raw::give(to, units);
    put(count, units.len() as u32);
    0
}
fn key_at(key: Word, n: u32) -> Result<String, u32> {
    let (mut state, path, _) = within(key, None)?;
    let all = known(&mut state)?;
    if !all.has(&path) {
        return Err(KEY_DELETED);
    }
    all.inside(&path).get(n as usize).map(|name| String::from(*name)).ok_or(NO_MORE_ITEMS)
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn each_key_w(key: Word, n: u32, to: *mut u16, count: *mut u32, _zero: Word, _class: Word, _class_count: Word, time: *mut Word) -> u32 {
    maybe(time, 0);
    key_at(key, n).map_or_else(|why| why, |name| name_to(&name.encode_utf16().collect::<Vec<_>>(), to, count))
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn each_key_a(key: Word, n: u32, to: *mut u8, count: *mut u32, _zero: Word, _class: Word, _class_count: Word, time: *mut Word) -> u32 {
    maybe(time, 0);
    key_at(key, n).map_or_else(|why| why, |name| name_to(name.as_bytes(), to, count))
}
pub extern "win64" fn each_key_old_w(key: Word, n: u32, to: *mut u16, count: u32) -> u32 {
    let mut count = count;
    each_key_w(key, n, to, &mut count, 0, 0, 0, core::ptr::null_mut())
}
fn value_at(key: Word, n: u32) -> Result<Value, u32> {
    let (mut state, path, _) = within(key, None)?;
    let key = known(&mut state)?.key(&path).ok_or(KEY_DELETED)?;
    key.values.values().nth(n as usize).cloned().ok_or(NO_MORE_ITEMS)
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn each_value_w(key: Word, n: u32, to: *mut u16, count: *mut u32, _zero: Word, kind: *mut u32, data: *mut u8, size: *mut u32) -> u32 {
    let value = match value_at(key, n) {
        Ok(value) => value,
        Err(why) => return why,
    };
    maybe(kind, value.kind);
    match name_to(&value.name.encode_utf16().collect::<Vec<_>>(), to, count) {
        0 => hand_over(&value.data, data, size),
        why => why,
    }
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn each_value_a(key: Word, n: u32, to: *mut u8, count: *mut u32, _zero: Word, kind: *mut u32, data: *mut u8, size: *mut u32) -> u32 {
    let value = match value_at(key, n) {
        Ok(value) => value,
        Err(why) => return why,
    };
    maybe(kind, value.kind);
    match name_to(value.name.as_bytes(), to, count) {
        0 => hand_over(&narrowed(&value), data, size),
        why => why,
    }
}
/// How many keys and values there are and how long the longest is.
#[allow(clippy::too_many_arguments)]
fn about(key: Word, keys: *mut u32, longest_key: *mut u32, values: *mut u32, longest_name: *mut u32, longest: *mut u32, time: *mut Word) -> u32 {
    code((|| {
        let (mut state, path, _) = within(key, None)?;
        let all = known(&mut state)?;
        let inside = all.inside(&path);
        let count = |t: &str| t.encode_utf16().count() as u32;
        maybe(keys, inside.len() as u32);
        maybe(longest_key, inside.iter().map(|n| count(n)).max().unwrap_or(0));
        let key = all.key(&path).ok_or(KEY_DELETED)?;
        maybe(values, key.values.len() as u32);
        maybe(longest_name, key.values.values().map(|v| count(&v.name)).max().unwrap_or(0));
        maybe(longest, key.values.values().map(|v| v.data.len() as u32).max().unwrap_or(0));
        maybe(time, 0);
        Ok(())
    })())
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn about_key(key: Word, _class: Word, class_count: *mut u32, _zero: Word, keys: *mut u32, longest_key: *mut u32, longest_class: *mut u32, values: *mut u32, longest_name: *mut u32, longest: *mut u32, security: *mut u32, time: *mut Word) -> u32 {
    maybe(class_count, 0);
    maybe(longest_class, 0);
    maybe(security, 0);
    about(key, keys, longest_key, values, longest_name, longest, time)
}

// Who runs the program: a user with no more rights than others.

/// OpenProcessToken and OpenThreadToken give a handle that only these take.
const TOKEN: Word = 0x544f_4b00;
pub extern "win64" fn open_token(_process: Word, _rights: u32, to: *mut Word) -> u32 {
    put(to, TOKEN);
    1
}
pub fn is_token(handle: Word) -> bool {
    handle == TOKEN
}
pub extern "win64" fn token_information(token: Word, what: u32, to: *mut u8, room: u32, needed: *mut u32) -> u32 {
    if is_token(token) && what == 1 {
        return crate::sid::person(to, room, needed);
    }
    let value: u32 = match (is_token(token), what) {
        (false, _) => {
            crate::thread::set_error(INVALID_HANDLE);
            return 0;
        }
        // TokenElevationType: default; TokenElevation: no; TokenSessionId 1
        (_, 18) => 1,
        (_, 20) => 0,
        (_, 12) => 1,
        _ => {
            crate::thread::set_error(INVALID_PARAMETER);
            return 0;
        }
    };
    maybe(needed, 4);
    if room < 4 {
        crate::thread::set_error(INSUFFICIENT_BUFFER);
        return 0;
    }
    put(to.cast(), value);
    1
}
/// IsTextUnicode: by the mark at the beginning, or every other byte zero.
pub extern "win64" fn is_unicode(at: *const u8, count: i32, tests: *mut i32) -> u32 {
    let bytes = crate::raw::bytes(at, count.max(0) as usize);
    let zeros = |odd: usize| bytes.iter().skip(odd).step_by(2).filter(|b| **b == 0).count();
    let half = bytes.len() / 2;
    // SIGNATURE 8, REVERSE_SIGNATURE 0x80, STATISTICS 2, NULL_BYTES 0x1000, ODD_LENGTH 0x200
    let mut found = 0;
    for (yes, bit) in [
        (bytes.starts_with(&[0xff, 0xfe]), 8),
        (bytes.starts_with(&[0xfe, 0xff]), 0x80),
        (bytes.len() % 2 == 1, 0x200),
        (half > 0 && zeros(1) > half / 2 && zeros(0) <= half / 8, 2),
        (zeros(0) + zeros(1) > 0, 0x1000),
    ] {
        if yes {
            found |= bit;
        }
    }
    let asked = if tests.is_null() { !0 } else { get(tests) };
    maybe(tests, found & asked);
    (found & asked & 10 != 0 && found & 0x200 == 0).into()
}

/// The numbers of privileges are the same on every Windows; nobody has one.
const PRIVILEGES: [&str; 34] = [
    "SeCreateToken", "SeAssignPrimaryToken", "SeLockMemory", "SeIncreaseQuota", "SeMachineAccount", "SeTcb", "SeSecurity", "SeTakeOwnership", "SeLoadDriver", "SeSystemProfile",
    "SeSystemtime", "SeProfileSingleProcess", "SeIncreaseBasePriority", "SeCreatePagefile", "SeCreatePermanent", "SeBackup", "SeRestore", "SeShutdown", "SeDebug", "SeAudit",
    "SeSystemEnvironment", "SeChangeNotify", "SeRemoteShutdown", "SeUndock", "SeSyncAgent", "SeEnableDelegation", "SeManageVolume", "SeImpersonate", "SeCreateGlobal", "SeTrustedCredManAccess",
    "SeRelabel", "SeIncreaseWorkingSet", "SeTimeZone", "SeCreateSymbolicLink",
];
pub extern "win64" fn privilege_a(_system: *const u8, name: *const u8, to: *mut Word) -> u32 {
    let name: alloc::vec::Vec<u16> = crate::text::narrow(name).encode_utf16().chain([0]).collect();
    privilege_w(core::ptr::null(), name.as_ptr(), to)
}
pub extern "win64" fn privilege_w(_system: *const u16, name: *const u16, to: *mut Word) -> u32 {
    let name = crate::text::wide(name);
    let found = PRIVILEGES.iter().position(|p| name.strip_suffix("Privilege").is_some_and(|n| n.eq_ignore_ascii_case(p)));
    match found {
        Some(n) => put(to, n as Word + 2),
        // ERROR_NO_SUCH_PRIVILEGE
        None => crate::thread::set_error(1313),
    }
    found.is_some().into()
}
/// It succeeds, and the error says that not all were given: none is.
pub extern "win64" fn adjust(token: Word, disable: u32, new: *const u32, _room: u32, old: *mut u32, needed: *mut u32) -> u32 {
    if !is_token(token) {
        crate::thread::set_error(INVALID_HANDLE);
        return 0;
    }
    maybe(old, 0);
    maybe(needed, 4);
    let wanted = disable == 0 && !new.is_null() && get(new) != 0;
    // ERROR_NOT_ALL_ASSIGNED
    crate::thread::set_error(if wanted { 1300 } else { 0 });
    1
}
