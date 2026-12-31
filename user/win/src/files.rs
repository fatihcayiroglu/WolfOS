//! The files of Windows programs. Drive C: is the folder `data/win/`, where
//! `win` may write; drive Z: is the whole volume, to read.
//!
//! WolfOS replaces a file as a whole when it is saved, so a file that is written
//! is kept in memory, shared by all who have it open, and saved when the last of
//! them closes it, when the program asks for it (`FlushFileBuffers`), before it
//! starts another program and when it ends. A large one that is only read
//! stays on the volume, and is read from there in parts (ADR-0574).

use alloc::{
    rc::{Rc, Weak},
    string::String,
    vec::Vec,
};
use core::cell::{Cell, RefCell, RefMut};

use crate::global::Global;
use wolfos::{File, NewFile};

/// Windows' numbers for what can go wrong.
pub mod error {
    pub const FILE_NOT_FOUND: u32 = 2;
    pub const PATH_NOT_FOUND: u32 = 3;
    pub const TOO_MANY_OPEN: u32 = 4;
    pub const ACCESS_DENIED: u32 = 5;
    pub const INVALID_HANDLE: u32 = 6;
    pub const NOT_ENOUGH_MEMORY: u32 = 8;
    pub const NO_MORE_FILES: u32 = 18;
    pub const SHARING_VIOLATION: u32 = 32;
    pub const HANDLE_EOF: u32 = 38;
    pub const NOT_SUPPORTED: u32 = 50;
    pub const FILE_EXISTS: u32 = 80;
    pub const INVALID_PARAMETER: u32 = 87;
    pub const BROKEN_PIPE: u32 = 109;
    pub const DISK_FULL: u32 = 112;
    pub const INSUFFICIENT_BUFFER: u32 = 122;
    pub const INVALID_NAME: u32 = 123;
    pub const MOD_NOT_FOUND: u32 = 126;
    pub const PROC_NOT_FOUND: u32 = 127;
    pub const DIR_NOT_EMPTY: u32 = 145;
    pub const ALREADY_EXISTS: u32 = 183;
    pub const BAD_EXE: u32 = 193;
    pub const ENVVAR_NOT_FOUND: u32 = 203;
    pub const NAME_TOO_LONG: u32 = 206;
    pub const FILE_TOO_LARGE: u32 = 223;
    pub const NO_DATA: u32 = 232;
    pub const WAIT_TIMEOUT: u32 = 258;
    pub const PIPE_CONNECTED: u32 = 535;
    pub const IO_INCOMPLETE: u32 = 996;
    pub const IO_PENDING: u32 = 997;
    pub const IO_DEVICE: u32 = 1117;
}
use error::*;

/// The folder `win` may write in.
const OWN: &str = "data/win/";
/// The largest file a Windows program writes: all of it is in memory, whose
/// limit is reached before in most cases.
pub const MOST: usize = 512 * 1024 * 1024;
/// One larger than this stays on the volume until someone writes in it.
const IN_MEMORY: u64 = 2 * 1024 * 1024;
/// So much of it is read at once, and so many of these are kept.
const PART: u64 = 256 * 1024;
const PARTS: usize = 8;

pub fn told(errno: u64) -> u32 {
    match errno {
        2 => FILE_NOT_FOUND,
        11 | 16 => SHARING_VIOLATION,
        12 => NOT_ENOUGH_MEMORY,
        13 => ACCESS_DENIED,
        17 => ALREADY_EXISTS,
        22 => INVALID_NAME,
        24 => TOO_MANY_OPEN,
        27 => FILE_TOO_LARGE,
        28 => DISK_FULL,
        39 => DIR_NOT_EMPTY,
        _ => IO_DEVICE,
    }
}

static HERE: Global<String> = Global::new(String::new());

/// The current folder, without a `\` at the end but for a drive's.
pub fn current() -> String {
    let here = HERE.get();
    if here.is_empty() { String::from("C:\\") } else { here.clone() }
}

pub fn set_current(path: &str) -> Result<(), u32> {
    let path = full(path);
    if !info(&path)?.folder {
        return Err(267);
    }
    *HERE.get() = path;
    Ok(())
}

/// A path as Windows writes it out: drive, `\`, no `.` and `..`.
pub fn full(path: &str) -> String {
    let path = path.strip_prefix("\\\\?\\").or(path.strip_prefix("\\\\.\\")).unwrap_or(path);
    let path = path.replace('/', "\\");
    let here = current();
    let bytes = path.as_bytes();
    let (drive, rest) = if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        (String::from(&path[..1]).to_ascii_uppercase(), &path[2..])
    } else {
        (String::from(&here[..1]), &path[..])
    };
    let mut parts: Vec<&str> = Vec::new();
    if !rest.starts_with('\\') && here.starts_with(&drive) {
        parts.extend(here[2..].split('\\').filter(|p| !p.is_empty()));
    }
    for part in rest.split('\\') {
        match part.trim_end_matches(' ') {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            // A dot at the end of a name is not part of it.
            part => parts.push(part.trim_end_matches('.')),
        }
    }
    let mut whole = drive + ":\\" + &parts.join("\\");
    // Whoever writes a folder with `\` at the end means it.
    if rest.ends_with('\\') && !parts.is_empty() {
        whole.push('\\');
    }
    whole
}

/// The path without the `\` a folder may have at its end.
fn bare(full: &str) -> &str {
    if full.len() > 3 { full.trim_end_matches('\\') } else { full }
}

/// The folders of Windows itself: they are there, empty and not to be written,
/// if a program was given none. What would be in them is this program.
const OF_WINDOWS: [&str; 2] = ["C:\\Windows", "C:\\Windows\\System32"];
fn is_of_windows(full: &str) -> bool {
    OF_WINDOWS.iter().any(|folder| same_name(folder, bare(full)))
}

/// Where a full path is for WolfOS, spelled like it is there where it is there.
fn native(path: &str) -> Result<String, u32> {
    let made;
    let full = if path.get(1..3) == Some(":\\") {
        path
    } else {
        made = full(path);
        &made
    };
    let mut at = match full.as_bytes().first() {
        Some(b'C') => String::from(OWN),
        Some(b'Z') => String::new(),
        _ => return Err(PATH_NOT_FOUND),
    };
    let straight = at.clone() + &bare(full)[3..].replace('\\', "/");
    if straight.is_empty() || wolfos::file_info(straight.trim_end_matches('/')).is_ok() {
        return Ok(String::from(straight.trim_end_matches('/')));
    }
    // Not under this name: Windows does not mind small and large letters.
    let mut parts = bare(full)[3..].split('\\').filter(|p| !p.is_empty()).peekable();
    while let Some(part) = parts.next() {
        let whole = at.clone() + part;
        if wolfos::file_info(&whole).is_ok() {
            at = whole;
        } else {
            let mut found = None;
            let folder = at.trim_end_matches('/');
            let there = wolfos::each_entry(folder, |name, _| {
                if found.is_none() && same_name(name, part) {
                    found = Some(String::from(name));
                }
            });
            match (there, found) {
                (Ok(_), Some(name)) => at += &name,
                // The last part may be new; any other has to be there.
                _ if parts.peek().is_none() && (there.is_ok() || at == OWN) => return Ok(whole),
                // In a folder that is only said to be there, there is nothing.
                _ if bare(full).rsplit_once('\\').is_some_and(|(folder, _)| is_of_windows(folder)) => {
                    return Err(FILE_NOT_FOUND);
                }
                _ => return Err(PATH_NOT_FOUND),
            }
        }
        if parts.peek().is_some() {
            at.push('/');
        }
    }
    Ok(at)
}

/// The place of a full path on the volume.
pub fn on_volume(path: &str) -> Option<String> {
    native(path).ok()
}

/// Whether Windows takes two names for one.
pub fn same_name(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || (!a.is_ascii() || !b.is_ascii()) && a.to_lowercase() == b.to_lowercase()
}

#[derive(Clone, Copy)]
pub struct Info {
    pub size: u64,
    pub folder: bool,
    pub own: bool,
    /// Seconds since 1970; 0 if WolfOS does not know.
    pub date: u64,
}

pub fn info(full: &str) -> Result<Info, u32> {
    if let "C:\\" | "Z:\\" = full {
        return Ok(Info { size: 0, folder: true, own: full.starts_with('C'), date: 0 });
    }
    let there = native(full).and_then(|native| match opened(&native) {
        Some(data) => Ok(Ok(data.info())),
        None => wolfos::file_info(&native).map(Err).map_err(told),
    });
    let info = match there {
        Ok(Ok(info)) => return Ok(info),
        Ok(Err(info)) => info,
        Err(_) if is_of_windows(full) => return Ok(Info { size: 0, folder: true, own: false, date: 0 }),
        Err(why) => return Err(why),
    };
    if full.ends_with('\\') && !info.folder {
        return Err(PATH_NOT_FOUND);
    }
    Ok(Info { size: info.size, folder: info.folder, own: info.own, date: info.date })
}

pub fn exists(full: &str) -> bool {
    info(full).is_ok_and(|info| !info.folder)
}

/// The entries of a folder: name and what it is.
pub fn entries(full: &str) -> Result<Vec<(String, Info)>, u32> {
    let folder = match native(full) {
        Ok(folder) if !is_of_windows(full) || wolfos::file_info(&folder).is_ok() => folder,
        _ if is_of_windows(full) => {
            let inner = OF_WINDOWS.iter().filter_map(|folder| folder.rsplit_once('\\').filter(|(outer, _)| same_name(outer, bare(full))));
            return Ok(inner.map(|(_, name)| (String::from(name), Info { size: 0, folder: true, own: false, date: 0 })).collect());
        }
        other => other?,
    };
    let mut names = Vec::new();
    match wolfos::each_entry(&folder, |name, _| names.push(String::from(name))) {
        Ok(_) => {}
        // Nothing was ever written there.
        Err(2) if bare(full) == "C:\\" => {}
        Err(2) => return Err(PATH_NOT_FOUND),
        Err(errno) => return Err(told(errno)),
    }
    let at = |name: &str| if folder.is_empty() { String::from(name) } else { alloc::format!("{folder}/{name}") };
    let of = |name: String| {
        let path = at(&name);
        let info = match opened(&path) {
            Some(data) => data.info(),
            None => {
                let info = wolfos::file_info(&path).ok()?;
                Info { size: info.size, folder: info.folder, own: info.own, date: info.date }
            }
        };
        Some((name, info))
    };
    Ok(names.into_iter().filter_map(of).collect())
}

/// An open file's contents, the same for all who have it open.
pub struct Data {
    native: RefCell<String>,
    /// All of it, unless `there` has it.
    bytes: RefCell<Vec<u8>>,
    there: RefCell<Option<There>>,
    /// Not saved yet.
    changed: Cell<bool>,
    date: Cell<u64>,
    own: bool,
    /// It goes when the last who has it open closes it.
    pub goes: Cell<bool>,
}

/// A file that stays on the volume: how large it is, and the parts of it that
/// were read last, the last one first.
struct There {
    size: u64,
    parts: Vec<(u64, Vec<u8>)>,
}

/// The file on the volume that was read last, and where. The desktop has few
/// places for open files, so a program takes one for all it reads in parts.
static READS: Global<Option<(String, File, u64)>> = Global::new(None);

/// Read the volume's file from `at` until `to` is full or the file ends.
fn read_part(native: &str, at: u64, to: &mut [u8]) -> Result<usize, u32> {
    let mut reads = READS.get();
    if reads.as_ref().is_none_or(|(name, ..)| name != native) {
        *reads = None;
        *reads = Some((String::from(native), open_there(native)?, 0));
    }
    let Some((_, file, place)) = reads.as_mut() else { return Err(IO_DEVICE) };
    if *place != at {
        *place = u64::MAX;
        file.seek(at as i64, 0).map_err(told)?;
    }
    let mut count = 0;
    while count < to.len() {
        match file.read(&mut to[count..]) {
            Ok(0) => break,
            Ok(n) => count += n,
            Err(errno) => {
                *place = u64::MAX;
                return Err(told(errno));
            }
        }
    }
    *place = at + count as u64;
    Ok(count)
}
/// The file on the volume is another one now, or none.
fn changed_there(native: &str) {
    let mut reads = READS.get();
    if reads.as_ref().is_some_and(|(name, ..)| name == native) {
        *reads = None;
    }
}

static OPEN: Global<Vec<Weak<Data>>> = Global::new(Vec::new());

fn opened(native: &str) -> Option<Rc<Data>> {
    OPEN.get().iter().filter_map(Weak::upgrade).find(|data| *data.native.borrow() == native)
}

pub fn now() -> u64 {
    wolfos::time().unwrap_or(0)
}

/// How the file at a path is to be opened, as `CreateFile` says it.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum How {
    New,
    Always,
    There,
    OpenOrNew,
    Emptied,
}

impl Data {
    pub fn info(&self) -> Info {
        Info { size: self.size(), folder: false, own: self.own, date: self.date.get() }
    }

    pub fn size(&self) -> u64 {
        self.there.borrow().as_ref().map_or_else(|| self.bytes.borrow().len() as u64, |there| there.size)
    }

    /// Read from `at` on: how many bytes, fewer than there is room for only at
    /// the end.
    pub fn read(&self, at: u64, to: &mut [u8]) -> Result<usize, u32> {
        let mut there = self.there.borrow_mut();
        let Some(there) = there.as_mut() else {
            let bytes = self.bytes.borrow();
            let rest = &bytes[at.min(bytes.len() as u64) as usize..];
            let count = to.len().min(rest.len());
            to[..count].copy_from_slice(&rest[..count]);
            return Ok(count);
        };
        let native = self.native.borrow();
        let count = to.len().min(there.size.saturating_sub(at).min(usize::MAX as u64) as usize);
        let mut done = 0;
        while done < count {
            let (part, skip) = ((at + done as u64) / PART, ((at + done as u64) % PART) as usize);
            // Many parts at once go where they are wanted.
            let straight = (count - done) as u64 / PART * PART;
            if skip == 0 && straight > PART {
                let to = &mut to[done..done + straight as usize];
                if read_part(&native, part * PART, to)? != to.len() {
                    return Err(HANDLE_EOF);
                }
                done += straight as usize;
                continue;
            }
            match there.parts.iter().position(|(n, _)| *n == part) {
                Some(n) => there.parts[..=n].rotate_right(1),
                None => {
                    let mut bytes = if there.parts.len() < PARTS { Vec::new() } else { there.parts.pop().map_or_else(Vec::new, |(_, bytes)| bytes) };
                    bytes.resize(PART.min(there.size - part * PART) as usize, 0);
                    if read_part(&native, part * PART, &mut bytes)? != bytes.len() {
                        return Err(HANDLE_EOF);
                    }
                    there.parts.insert(0, (part, bytes));
                }
            }
            let from = &there.parts[0].1[skip..];
            let n = from.len().min(count - done);
            to[done..done + n].copy_from_slice(&from[..n]);
            done += n;
        }
        Ok(count)
    }

    /// All of it, in memory from now on: to write in, or to look at as a whole.
    pub fn whole(&self) -> Result<RefMut<'_, Vec<u8>>, u32> {
        if let Some(size) = self.there.borrow().as_ref().map(|there| there.size) {
            *self.bytes.borrow_mut() = read(&self.native.borrow(), size)?;
        }
        *self.there.borrow_mut() = None;
        Ok(self.bytes.borrow_mut())
    }

    /// Its contents are these.
    pub fn put(&self, bytes: Vec<u8>) {
        *self.there.borrow_mut() = None;
        *self.bytes.borrow_mut() = bytes;
        self.touch();
    }

    pub fn set_size(&self, size: u64) -> Result<(), u32> {
        if size > MOST as u64 {
            return Err(FILE_TOO_LARGE);
        }
        if size == 0 {
            self.put(Vec::new());
            return Ok(());
        }
        let mut bytes = self.whole()?;
        let more = (size as usize).saturating_sub(bytes.len());
        bytes.try_reserve(more).map_err(|_| NOT_ENOUGH_MEMORY)?;
        bytes.resize(size as usize, 0);
        drop(bytes);
        self.touch();
        Ok(())
    }

    /// Write at `at`, or at the end: where that ended.
    pub fn write(&self, at: Option<u64>, from: &[u8]) -> Result<u64, u32> {
        let start = at.unwrap_or_else(|| self.size());
        let end = start.checked_add(from.len() as u64).filter(|end| *end <= MOST as u64).ok_or(FILE_TOO_LARGE)?;
        let mut bytes = self.whole()?;
        if end > bytes.len() as u64 {
            let more = end as usize - bytes.len();
            bytes.try_reserve(more).map_err(|_| NOT_ENOUGH_MEMORY)?;
            bytes.resize(end as usize, 0);
        }
        bytes[start as usize..end as usize].copy_from_slice(from);
        drop(bytes);
        self.touch();
        Ok(end)
    }

    /// Someone wrote in it.
    pub fn touch(&self) {
        self.changed.set(true);
        self.date.set(now());
    }

    pub fn set_date(&self, date: u64) {
        self.date.set(date);
    }

    /// Have WolfOS keep it.
    pub fn save(&self) -> Result<(), u32> {
        if !self.changed.get() || self.goes.get() {
            return Ok(());
        }
        write(&self.native.borrow(), &self.bytes.borrow())?;
        changed_there(&self.native.borrow());
        self.changed.set(false);
        Ok(())
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        if self.there.get_mut().is_some() {
            changed_there(&self.native.borrow());
        }
        if self.goes.get() {
            let _ = wolfos::remove(own(&self.native.borrow()));
        } else if self.save().is_err() {
            println!("win: {} was not saved", self.native.borrow());
        }
    }
}

/// The name of a file of ours as the calls that change one take it.
fn own(native: &str) -> &str {
    native.strip_prefix(OWN).unwrap_or(native)
}

fn write(native: &str, bytes: &[u8]) -> Result<(), u32> {
    // WolfOS has room for two files being saved at a time, for all programs.
    for _ in 0..300 {
        let done = NewFile::create(own(native)).and_then(|mut file| {
            file.write(bytes)?;
            file.save()
        });
        match done {
            Err(11 | 12 | 16 | 24) => wolfos::sleep(1),
            done => return done.map_err(told),
        }
    }
    Err(SHARING_VIOLATION)
}

/// Open a file on the volume, once there is a place for it.
fn open_there(native: &str) -> Result<File, u32> {
    for _ in 0..300 {
        match File::open(native) {
            Err(11 | 12 | 24) => wolfos::sleep(1),
            done => return done.map_err(told),
        }
    }
    Err(TOO_MANY_OPEN)
}
fn read(native: &str, size: u64) -> Result<Vec<u8>, u32> {
    let mut file = open_there(native)?;
    let mut whole = Vec::new();
    whole.try_reserve_exact(size as usize).map_err(|_| NOT_ENOUGH_MEMORY)?;
    let mut part = [0; 4096];
    loop {
        match file.read(&mut part).map_err(told)? {
            0 => return Ok(whole),
            n => whole.extend_from_slice(&part[..n]),
        }
    }
}

/// All of a file, for ourselves.
pub fn whole(full: &str) -> Option<Vec<u8>> {
    let native = native(full).ok()?;
    if let Some(data) = opened(&native) {
        return data.whole().ok().map(|bytes| bytes.clone());
    }
    let info = wolfos::file_info(&native).ok()?;
    read(&native, info.size).ok()
}

/// Put a file in place of what is there, for ourselves.
pub fn replace(full: &str, bytes: &[u8]) -> Result<(), u32> {
    let (data, _) = open(full, How::Always, true)?;
    data.put(bytes.into());
    data.save()
}

/// Open or make a file: it, and whether it was there.
pub fn open(full: &str, how: How, writes: bool) -> Result<(Rc<Data>, bool), u32> {
    let native = native(full)?;
    if full.ends_with('\\') {
        return Err(if wolfos::file_info(&native).is_ok() { ACCESS_DENIED } else { INVALID_NAME });
    }
    let there = match opened(&native) {
        Some(data) => Some(Ok(data)),
        None => match wolfos::file_info(&native) {
            Ok(info) => Some(Err(info)),
            Err(2) => None,
            Err(errno) => return Err(told(errno)),
        },
    };
    let emptied = matches!(how, How::Always | How::Emptied);
    let (data, was) = match (there, how) {
        (None, How::There | How::Emptied) => return Err(FILE_NOT_FOUND),
        (Some(_), How::New) => return Err(FILE_EXISTS),
        (Some(Ok(data)), _) => (data, true),
        (Some(Err(info)), _) if info.folder => return Err(ACCESS_DENIED),
        (Some(Err(info)), _) => {
            if (writes || emptied) && !info.own {
                return Err(ACCESS_DENIED);
            }
            let stays = !emptied && info.size > IN_MEMORY;
            let bytes = if emptied || stays { Vec::new() } else { read(&native, info.size)? };
            let data = add(native, bytes, info.date, info.own);
            if stays {
                // Whether it can be read is said now, as Windows does.
                read_part(&data.native.borrow(), 0, &mut [0])?;
                *data.there.borrow_mut() = Some(There { size: info.size, parts: Vec::new() });
            }
            (data, true)
        }
        (None, _) => {
            if !native.starts_with(OWN) {
                return Err(ACCESS_DENIED);
            }
            // Saved at once: others may look whether it is there.
            write(&native, &[])?;
            (add(native, Vec::new(), now(), true), false)
        }
    };
    if emptied && was {
        data.put(Vec::new());
    }
    Ok((data, was))
}

fn add(native: String, bytes: Vec<u8>, date: u64, own: bool) -> Rc<Data> {
    let data = Rc::new(Data {
        native: RefCell::new(native),
        bytes: RefCell::new(bytes),
        there: RefCell::new(None),
        changed: Cell::new(false),
        date: Cell::new(date),
        own,
        goes: Cell::new(false),
    });
    let mut open = OPEN.get();
    open.retain(|data| data.strong_count() != 0);
    open.push(Rc::downgrade(&data));
    data
}

/// Save every open file that was written.
pub fn save_all() {
    let open: Vec<Rc<Data>> = OPEN.get().iter().filter_map(Weak::upgrade).collect();
    for data in open {
        if data.save().is_err() {
            println!("win: {} was not saved", data.native.borrow());
        }
    }
}

pub fn remove(full: &str) -> Result<(), u32> {
    let native = native(full)?;
    if let Some(data) = opened(&native) {
        // As if everyone had it open for others to delete.
        data.goes.set(true);
        return Ok(());
    }
    if info(full)?.folder || !native.starts_with(OWN) {
        return Err(ACCESS_DENIED);
    }
    wolfos::remove(own(&native)).map_err(told)
}

pub fn remove_folder(full: &str) -> Result<(), u32> {
    let native = native(full)?;
    if !info(full)?.folder {
        return Err(267);
    }
    if !native.starts_with(OWN) {
        return Err(ACCESS_DENIED);
    }
    wolfos::remove(own(&native)).map_err(told)
}

pub fn make_folder(full: &str) -> Result<(), u32> {
    let native = native(full)?;
    if info(full).is_ok() {
        return Err(ALREADY_EXISTS);
    }
    if !native.starts_with(OWN) {
        return Err(ACCESS_DENIED);
    }
    wolfos::make_folder(own(&native)).map_err(|errno| match errno {
        2 => PATH_NOT_FOUND,
        errno => told(errno),
    })
}

pub fn rename(from: &str, to: &str, replace: bool) -> Result<(), u32> {
    let source = native(from)?;
    let place = native(to)?;
    info(from)?;
    if info(to).is_ok() && !replace && source != place {
        return Err(ALREADY_EXISTS);
    }
    if !source.starts_with(OWN) || !place.starts_with(OWN) {
        return Err(ACCESS_DENIED);
    }
    // One that is open is saved under its old name first, and goes on under
    // the new one; what was open there is not that file any more.
    let open = opened(&source);
    if let Some(data) = &open {
        data.save()?;
        drop(data.whole()?);
    }
    changed_there(&source);
    changed_there(&place);
    if let Some(data) = opened(&place).filter(|_| source != place) {
        return Err(if Rc::strong_count(&data) > 1 { ACCESS_DENIED } else { SHARING_VIOLATION });
    }
    wolfos::rename(own(&source), own(&place)).map_err(told)?;
    if let Some(data) = open {
        *data.native.borrow_mut() = place;
    }
    Ok(())
}

/// The path as the volume spells it.
pub fn spelled(full: &str) -> String {
    match native(full) {
        Ok(native) => match native.strip_prefix(OWN).filter(|_| full.starts_with('C')) {
            Some(rest) => String::from("C:\\") + &rest.replace('/', "\\"),
            None => String::from("Z:\\") + &native.replace('/', "\\"),
        },
        Err(_) => String::from(full),
    }
}

/// A path of WolfOS's own, such as the shell gives one, as Windows' .
pub fn from_native(path: &str) -> String {
    match path.trim_start_matches('/').strip_prefix(OWN) {
        Some(rest) => String::from("C:\\") + &rest.replace('/', "\\"),
        None => String::from("Z:\\") + &path.trim_start_matches('/').replace('/', "\\"),
    }
}
