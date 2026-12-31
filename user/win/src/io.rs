//! Files, pipes and the terminal by their handles.

use alloc::{collections::VecDeque, rc::Rc, string::String, vec::Vec};
use core::cell::{Cell, RefCell};

use crate::{Word, either, joined};
use crate::files::{self, How, Info, error::*};
use crate::object::{self, End, INVALID, Kind, Object, Overlapped, PENDING, Packet, Waiting, Way};
use crate::text::{maybe_narrow, maybe_wide, narrow, wide};
use crate::thread::{self, set_error};
use crate::{calls, console, sync, time};

const READ: u32 = 0x8000_0000;
const WRITE: u32 = 0x4000_0000;
const ALL: u32 = 0x1000_0000;
/// FILE_READ_DATA, FILE_WRITE_DATA and FILE_APPEND_DATA by themselves.
const READ_DATA: u32 = 1;
const WRITE_DATA: u32 = 2;
const APPEND_DATA: u32 = 4;

/// 0 and the error, or 1.
pub fn answer(done: Result<(), u32>) -> u32 {
    done.map_err(set_error).is_ok().into()
}

/// Windows' SECURITY_ATTRIBUTES: whether the handle is passed on.
pub fn passed_on(attributes: *const u32) -> bool {
    // SAFETY: the program's: its length, a pointer, and this.
    !attributes.is_null() && unsafe { attributes.add(either(4, 2)).read_unaligned() } != 0
}

pub fn create(path: &str, access: u32, attributes: *const u32, how: u32, flags: u32) -> Result<(Word, bool), u32> {
    let inherit = passed_on(attributes);
    let last = path.rsplit(['\\', '/']).next().unwrap_or(path);
    let device = last.trim_end_matches(':').to_ascii_lowercase();
    if let Some(name) = pipe_name(path) {
        return open_pipe(name, access, inherit).map(|handle| (handle, false));
    }
    match device.as_str() {
        "nul" => return Ok((object::add(Object::new(Kind::Null), inherit), false)),
        "conout$" | "con" if access & (WRITE | WRITE_DATA) != 0 => {
            return Ok((object::add(Object::new(Kind::Console), inherit), false));
        }
        // Nobody types for this one.
        "conin$" | "con" if !console::is_there() => return Err(ACCESS_DENIED),
        "conin$" | "con" => return Ok((object::add(Object::new(Kind::Keys), inherit), false)),
        _ => {}
    }
    let full = files::full(path);
    let how = match how {
        1 => How::New,
        2 => How::Always,
        3 => How::There,
        4 => How::OpenOrNew,
        5 => How::Emptied,
        _ => return Err(INVALID_PARAMETER),
    };
    // FILE_FLAG_BACKUP_SEMANTICS: a folder may be opened, to ask about it.
    if flags & 0x0200_0000 != 0 && files::info(&full).is_ok_and(|info| info.folder) {
        return Ok((object::add(Object::new(Kind::Folder(full, RefCell::default())), inherit), false));
    }
    let reads = access & (READ | ALL | READ_DATA) != 0;
    let writes = access & (WRITE | ALL | WRITE_DATA | APPEND_DATA) != 0;
    let (data, was) = files::open(&full, how, writes)?;
    // FILE_FLAG_DELETE_ON_CLOSE
    if flags & 0x0400_0000 != 0 {
        data.goes.set(true);
    }
    let append = access & (WRITE | ALL | WRITE_DATA) == 0 && access & APPEND_DATA != 0;
    let kind = Kind::File { data, at: Cell::new(0), reads, writes, append, path: full };
    Ok((object::add(Object::new(kind), inherit), was && matches!(how, How::Always | How::OpenOrNew)))
}

fn created(done: Result<(Word, bool), u32>) -> Word {
    match done {
        Ok((handle, was)) => {
            set_error(if was { ALREADY_EXISTS } else { 0 });
            handle
        }
        Err(code) => {
            set_error(code);
            INVALID
        }
    }
}

pub extern "win64" fn create_file_w(path: *const u16, access: u32, _share: u32, attributes: *const u32, how: u32, flags: u32, _like: Word) -> Word {
    created(create(&wide(path), access, attributes, how, flags))
}
pub extern "win64" fn create_file_a(path: *const u8, access: u32, _share: u32, attributes: *const u32, how: u32, flags: u32, _like: Word) -> Word {
    created(create(&narrow(path), access, attributes, how, flags))
}

pub extern "win64" fn close(handle: Word) -> u32 {
    if handle as u32 >= 0xffff_fffe {
        return 1;
    }
    let done = object::close(handle);
    thread::changed();
    answer(done.then_some(()).ok_or(INVALID_HANDLE))
}

pub extern "win64" fn duplicate(from: Word, handle: Word, to: Word, copy: *mut Word, _access: u32, inherit: u32, options: u32) -> u32 {
    let this = |process: Word| match object::get(process).as_deref().map(|o| &o.kind) {
        Some(Kind::Process(child)) => child.pid == wolfos::pid(),
        _ => false,
    };
    let Some(object) = object::get(handle).filter(|_| this(from)) else {
        return answer(Err(INVALID_HANDLE));
    };
    if !this(to) {
        return answer(Err(NOT_SUPPORTED));
    }
    if options & 1 != 0 {
        object::close(handle);
    }
    if !copy.is_null() {
        // SAFETY: the program's.
        unsafe { copy.write(object::add(object, inherit != 0)) };
    }
    1
}

/// Take what can be had without waiting: nothing yet, or how many bytes, 0 at
/// the end.
pub fn read_now(object: &Object, to: &mut [u8]) -> Option<Result<usize, u32>> {
    Some(Ok(match &object.kind {
        Kind::File { data, at, reads: true, .. } => {
            let bytes = data.bytes.borrow();
            let rest = bytes.get(at.get().min(bytes.len() as u64) as usize..).unwrap_or(&[]);
            let count = to.len().min(rest.len());
            to[..count].copy_from_slice(&rest[..count]);
            at.set(at.get() + count as u64);
            count
        }
        Kind::Keys => console::read_now(to)?,
        Kind::Null => 0,
        Kind::Outside(ring) => match ring.take(to) {
            0 if ring.over() => return Some(Err(BROKEN_PIPE)),
            0 if !to.is_empty() => return None,
            count => count,
        },
        Kind::Pipe(End { comes: Some(way), .. }) => match way.take(to) {
            0 if way.over() => return Some(Err(BROKEN_PIPE)),
            0 if !to.is_empty() => return None,
            count => count,
        },
        _ => return Some(Err(ACCESS_DENIED)),
    }))
}

/// Write what can be written without waiting: how many bytes.
pub fn write_now(object: &Object, from: &[u8]) -> Result<usize, u32> {
    match &object.kind {
        Kind::File { data, at, writes: true, append, .. } => {
            let mut bytes = data.bytes.borrow_mut();
            let start = if *append { bytes.len() } else { at.get() as usize };
            let end = start + from.len();
            if end > files::MOST {
                return Err(FILE_TOO_LARGE);
            }
            if end > bytes.len() {
                let more = end - bytes.len();
                bytes.try_reserve(more).map_err(|_| NOT_ENOUGH_MEMORY)?;
                bytes.resize(end, 0);
            }
            bytes[start..end].copy_from_slice(from);
            drop(bytes);
            at.set(end as u64);
            data.touch();
            Ok(from.len())
        }
        Kind::Console => {
            console::say(from);
            Ok(from.len())
        }
        Kind::Null => Ok(from.len()),
        Kind::Outside(ring) => if ring.left() { Err(NO_DATA) } else { Ok(ring.put(from)) },
        Kind::Pipe(End { goes: Some(way), .. }) => if way.readers.get() == 0 { Err(NO_DATA) } else { Ok(way.put(from)) },
        _ => Err(ACCESS_DENIED),
    }
}

/// Write all, waiting for room.
pub fn write_all(object: &Object, from: &[u8]) -> Result<(), u32> {
    let mut written = 0;
    while written < from.len() {
        written += thread::wait(thread::FOREVER, || match write_now(object, &from[written..]) {
            Ok(0) => None,
            done => Some(done),
        })
        .unwrap_or(Err(NO_DATA))?;
    }
    Ok(())
}

/// Where an operation with an OVERLAPPED is to begin in a file.
fn seek_to(object: &Object, overlapped: *mut Overlapped) {
    if let Kind::File { at, .. } = &object.kind
        && !overlapped.is_null()
    {
        // SAFETY: the program's.
        let [low, high] = unsafe { (*overlapped).offset };
        at.set(joined(low, high));
    }
}

pub extern "win64" fn read(handle: Word, to: *mut u8, most: u32, count: *mut u32, overlapped: *mut Overlapped) -> u32 {
    let give = |n: u32| {
        if !count.is_null() {
            // SAFETY: the program's.
            unsafe { count.write(n) };
        }
    };
    give(0);
    let Some(object) = object::get(handle) else { return answer(Err(INVALID_HANDLE)) };
    seek_to(&object, overlapped);
    // SAFETY: the program says that there is so much room.
    let room = unsafe { core::slice::from_raw_parts_mut(if to.is_null() { core::ptr::dangling_mut() } else { to }, if to.is_null() { 0 } else { most as usize }) };
    let port = object.told_at();
    if !overlapped.is_null()
        && let Kind::Pipe(End { comes: Some(way), .. }) = &object.kind
    {
        // SAFETY: the program's until this is over.
        unsafe { ((*overlapped).status, (*overlapped).bytes) = (PENDING, 0) };
        if way.over() {
            return answer(Err(BROKEN_PIPE));
        }
        // Told as finished in any case: whoever has a port waits there.
        way.read_later(to, most as usize, overlapped, port);
        way.serve();
        return answer(Err(IO_PENDING));
    }
    let keys = matches!(object.kind, Kind::Keys);
    let done = match if keys { Some(Ok(console::read(room))) } else { read_now(&object, room) } {
        Some(done) => done,
        None => thread::wait(thread::FOREVER, || read_now(&object, room)).unwrap_or(Err(BROKEN_PIPE)),
    };
    match done {
        Ok(n) => {
            give(n as u32);
            if !overlapped.is_null() {
                if n == 0 && most != 0 {
                    return answer(Err(HANDLE_EOF));
                }
                object::finish(overlapped, n as u32, 0, port);
            }
            1
        }
        Err(code) => answer(Err(code)),
    }
}

pub extern "win64" fn write(handle: Word, from: *const u8, bytes: u32, count: *mut u32, overlapped: *mut Overlapped) -> u32 {
    let Some(object) = object::get(handle) else { return answer(Err(INVALID_HANDLE)) };
    seek_to(&object, overlapped);
    // SAFETY: the program says that there are so many.
    let from = if bytes == 0 { &[] } else { unsafe { core::slice::from_raw_parts(from, bytes as usize) } };
    let done = write_all(&object, from);
    if !count.is_null() {
        // SAFETY: the program's.
        unsafe { count.write(if done.is_ok() { bytes } else { 0 }) };
    }
    if done.is_ok() && !overlapped.is_null() {
        object::finish(overlapped, bytes, 0, object.told_at());
    }
    answer(done)
}

pub extern "win64" fn write_console_w(handle: Word, from: *const u16, units: u32, count: *mut u32, _zero: Word) -> u32 {
    let Some(object) = object::get(handle).filter(|o| matches!(o.kind, Kind::Console)) else {
        return answer(Err(INVALID_HANDLE));
    };
    // SAFETY: the program says that there are so many.
    let text: Vec<u16> = (0..units as usize).map(|n| unsafe { from.add(n).read_unaligned() }).collect();
    let done = write_all(&object, String::from_utf16_lossy(&text).as_bytes());
    if !count.is_null() {
        // SAFETY: the program's.
        unsafe { count.write(units) };
    }
    answer(done)
}
pub extern "win64" fn write_console_a(handle: Word, from: *const u8, bytes: u32, count: *mut u32, _zero: Word) -> u32 {
    write(handle, from, bytes, count, core::ptr::null_mut())
}

pub extern "win64" fn flush(handle: Word) -> u32 {
    answer(match object::get(handle).as_deref().map(|o| &o.kind) {
        Some(Kind::File { data, .. }) => data.save(),
        Some(Kind::Pipe(End { goes: Some(way), .. })) => {
            let _ = thread::wait(thread::FOREVER, || (way.held.borrow().is_empty() || way.readers.get() == 0).then_some(()));
            Ok(())
        }
        Some(_) => Ok(()),
        None => Err(INVALID_HANDLE),
    })
}

pub fn seek(handle: Word, by: i64, from: u32) -> Result<u64, u32> {
    let object = object::get(handle).ok_or(INVALID_HANDLE)?;
    let Kind::File { data, at, .. } = &object.kind else {
        // ERROR_SEEK_ON_DEVICE has no use here: a pipe has no places.
        return Err(1);
    };
    let base = match from {
        0 => 0,
        1 => at.get() as i64,
        2 => data.bytes.borrow().len() as i64,
        _ => return Err(INVALID_PARAMETER),
    };
    let to = base.checked_add(by).and_then(|to| u64::try_from(to).ok()).ok_or(131u32)?;
    at.set(to);
    Ok(to)
}

pub extern "win64" fn set_pointer_ex(handle: Word, by: i64, to: *mut i64, from: u32) -> u32 {
    answer(seek(handle, by, from).map(|at| {
        if !to.is_null() {
            // SAFETY: the program's.
            unsafe { to.write_unaligned(at as i64) };
        }
    }))
}
pub extern "win64" fn set_pointer(handle: Word, low: i32, high: *mut i32, from: u32) -> u32 {
    let by = match high.is_null() {
        true => i64::from(low),
        // SAFETY: the program's.
        false => i64::from(unsafe { high.read_unaligned() }) << 32 | i64::from(low as u32),
    };
    match seek(handle, by, from) {
        Ok(at) => {
            set_error(0);
            if !high.is_null() {
                // SAFETY: as above.
                unsafe { high.write_unaligned((at >> 32) as i32) };
            }
            at as u32
        }
        Err(code) => {
            set_error(code);
            u32::MAX
        }
    }
}
pub extern "win64" fn set_end(handle: Word) -> u32 {
    let object = object::get(handle);
    answer(match object.as_deref().map(|o| &o.kind) {
        Some(Kind::File { data, at, writes: true, .. }) => set_size(data, at.get()),
        Some(Kind::File { .. }) => Err(ACCESS_DENIED),
        _ => Err(INVALID_HANDLE),
    })
}
fn set_size(data: &files::Data, size: u64) -> Result<(), u32> {
    if size > files::MOST as u64 {
        return Err(FILE_TOO_LARGE);
    }
    let mut bytes = data.bytes.borrow_mut();
    let more = (size as usize).saturating_sub(bytes.len());
    bytes.try_reserve(more).map_err(|_| NOT_ENOUGH_MEMORY)?;
    bytes.resize(size as usize, 0);
    drop(bytes);
    data.touch();
    Ok(())
}

pub fn about(handle: Word) -> Result<Info, u32> {
    match object::get(handle).as_deref().map(|o| &o.kind) {
        Some(Kind::File { data, .. }) => Ok(data.info()),
        Some(Kind::Folder(path, _)) => files::info(path),
        Some(_) => Err(1),
        None => Err(INVALID_HANDLE),
    }
}

pub extern "win64" fn size_ex(handle: Word, to: *mut u64) -> u32 {
    // SAFETY: the program's.
    answer(about(handle).map(|info| unsafe { to.write_unaligned(info.size) }))
}
pub extern "win64" fn size(handle: Word, high: *mut u32) -> u32 {
    match about(handle) {
        Ok(info) => {
            set_error(0);
            if !high.is_null() {
                // SAFETY: the program's.
                unsafe { high.write((info.size >> 32) as u32) };
            }
            info.size as u32
        }
        Err(code) => {
            set_error(code);
            u32::MAX
        }
    }
}

/// 1 a file, 2 a terminal or nothing, 3 a pipe.
pub extern "win64" fn kind(handle: Word) -> u32 {
    match object::get(handle).as_deref().map(|o| &o.kind) {
        Some(Kind::File { .. } | Kind::Folder(..)) => 1,
        Some(Kind::Console | Kind::Keys | Kind::Null) => 2,
        Some(Kind::Pipe(_) | Kind::Outside(_)) => 3,
        Some(_) => {
            set_error(0);
            0
        }
        None => {
            set_error(INVALID_HANDLE);
            0
        }
    }
}

/// FILE_ATTRIBUTE_*: a folder, one that can't be written, a file.
pub fn attributes(info: &Info) -> u32 {
    match (info.folder, info.own) {
        (true, _) => 0x10,
        (false, true) => 0x80,
        (false, false) => 1,
    }
}

/// Attributes, three times, and the size's halves, as several records have them.
fn record(info: &Info) -> [u32; 9] {
    let date = time::from_unix(info.date);
    let (low, high) = (date as u32, (date >> 32) as u32);
    [attributes(info), low, high, low, high, low, high, (info.size >> 32) as u32, info.size as u32]
}

fn attributes_ex(path: &str, level: u32, to: *mut [u32; 9]) -> u32 {
    if level != 0 {
        return answer(Err(INVALID_PARAMETER));
    }
    // SAFETY: the program's.
    answer(files::info(&files::full(path)).map(|info| unsafe { to.write_unaligned(record(&info)) }))
}
pub extern "win64" fn attributes_ex_w(path: *const u16, level: u32, to: *mut [u32; 9]) -> u32 {
    attributes_ex(&wide(path), level, to)
}
pub extern "win64" fn attributes_ex_a(path: *const u8, level: u32, to: *mut [u32; 9]) -> u32 {
    attributes_ex(&narrow(path), level, to)
}
fn attributes_of(path: &str) -> u32 {
    files::info(&files::full(path)).map(|info| attributes(&info)).map_err(set_error).unwrap_or(u32::MAX)
}
pub extern "win64" fn attributes_w(path: *const u16) -> u32 {
    attributes_of(&wide(path))
}
pub extern "win64" fn attributes_a(path: *const u8) -> u32 {
    attributes_of(&narrow(path))
}

/// WolfOS keeps no attributes. Asking for none is what is so already; that a
/// file is not to be written any more would be a promise nobody keeps.
fn set_attributes(path: &str, to: u32) -> u32 {
    let there = files::info(&files::full(path));
    answer(there.and_then(|info| if to & 1 != 0 && info.own { Err(NOT_SUPPORTED) } else { Ok(()) }))
}
pub extern "win64" fn set_attributes_w(path: *const u16, to: u32) -> u32 {
    set_attributes(&wide(path), to)
}
pub extern "win64" fn set_attributes_a(path: *const u8, to: u32) -> u32 {
    set_attributes(&narrow(path), to)
}

/// `GetFileInformationByHandle`: 13 words, with a number for each file.
pub extern "win64" fn information(handle: Word, to: *mut [u32; 13]) -> u32 {
    answer(about(handle).map(|info| {
        let r = record(&info);
        let number = match object::get(handle).as_deref().map(|o| &o.kind) {
            Some(Kind::File { path, .. } | Kind::Folder(path, _)) => number(path),
            _ => 0,
        };
        let whole = [r[0], r[1], r[2], r[3], r[4], r[5], r[6], 0x574f_4c46, r[7], r[8], 1, (number >> 32) as u32, number as u32];
        // SAFETY: the program's.
        unsafe { to.write_unaligned(whole) }
    }))
}

/// Two paths of one file give one number.
pub fn number(path: &str) -> u64 {
    path.to_lowercase().bytes().fold(0xcbf2_9ce4_8422_2325, |sum, byte| (sum ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3))
}

/// `GetFileInformationByHandleEx`: FileBasicInfo, FileStandardInfo and
/// FileAttributeTagInfo.
pub extern "win64" fn information_ex(handle: Word, class: u32, to: *mut u8, room: u32) -> u32 {
    // FileIdBothDirectoryInfo and FileFullDirectoryInfo, each with one that
    // begins again.
    if let Some((native, again)) = match class {
        10 | 11 => Some((37, class == 11)),
        14 | 15 => Some((2, class == 15)),
        _ => None,
    } {
        let listed = crate::native::list(handle, native, crate::raw::room(to, room as usize), None, again, false);
        // What there is not enough room for is said another way here.
        return answer(listed.map(drop).map_err(|why| if why == 0x8000_0005 { 24 } else { crate::nt::error(why) }));
    }
    let info = match about(handle) {
        Ok(info) => info,
        Err(code) => return answer(Err(code)),
    };
    let date = time::from_unix(info.date);
    let bytes: Vec<u8> = match class {
        0 => [date, date, date, date, attributes(&info).into()].iter().flat_map(|w| w.to_le_bytes()).collect(),
        1 => [info.size.next_multiple_of(4096), info.size, 1 | u64::from(info.folder) << 40].iter().flat_map(|w| w.to_le_bytes()).collect(),
        9 => [attributes(&info), 0].iter().flat_map(|w| w.to_le_bytes()).collect(),
        _ => return answer(Err(INVALID_PARAMETER)),
    };
    if (room as usize) < bytes.len() {
        return answer(Err(24));
    }
    // SAFETY: the program says that there is so much room.
    unsafe { to.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len()) };
    1
}

/// `SetFileInformationByHandle`: dates, name, whether it goes, and size.
pub extern "win64" fn set_information(handle: Word, class: u32, from: *const u8, _bytes: u32) -> u32 {
    let object = object::get(handle);
    // A folder goes at once, as Windows has it for those who ask for POSIX's way.
    if let (Some(Kind::Folder(path, _)), 4 | 21) = (object.as_deref().map(|o| &o.kind), class) {
        return answer(if crate::raw::get(from) & 1 != 0 { files::remove_folder(path) } else { Ok(()) });
    }
    let Some(Kind::File { data, path, .. }) = object.as_deref().map(|o| &o.kind) else {
        return answer(Err(INVALID_HANDLE));
    };
    // SAFETY: records of the program's of the kind it says.
    answer(unsafe {
        match class {
            0 => {
                let date = from.add(16).cast::<u64>().read_unaligned();
                if date != 0 && date != u64::MAX {
                    data.set_date(time::to_unix(date));
                }
                Ok(())
            }
            // Flags, a handle, the length in bytes, the name.
            3 | 22 => {
                let units = from.add(either(16, 8)).cast::<u32>().read_unaligned() as usize / 2;
                let name: Vec<u16> = (0..units).map(|n| from.add(either(20, 12) + n * 2).cast::<u16>().read_unaligned()).collect();
                files::rename(path, &files::full(&String::from_utf16_lossy(&name)), from.read() & 1 != 0)
            }
            4 | 21 => {
                data.goes.set(from.read() & 1 != 0);
                Ok(())
            }
            5 | 6 => match u64::try_from(from.cast::<i64>().read_unaligned()) {
                // Room set aside is not something WolfOS has.
                Ok(size) if class == 6 => set_size(data, size),
                Ok(_) => Ok(()),
                Err(_) => Err(INVALID_PARAMETER),
            },
            _ => Err(INVALID_PARAMETER),
        }
    })
}

pub extern "win64" fn file_time(handle: Word, made: *mut u64, read: *mut u64, written: *mut u64) -> u32 {
    answer(about(handle).map(|info| {
        for to in [made, read, written] {
            if !to.is_null() {
                // SAFETY: the program's.
                unsafe { to.write_unaligned(time::from_unix(info.date)) };
            }
        }
    }))
}

/// `SetFileTime`. WolfOS dates a file when it is saved, so another date is only
/// kept while the file is open; saying otherwise would be wrong.
pub extern "win64" fn set_file_time(handle: Word, _made: *const u64, _read: *const u64, written: *const u64) -> u32 {
    if written.is_null() {
        return answer(about(handle).map(drop));
    }
    // SAFETY: the program's.
    let date = time::to_unix(unsafe { written.read_unaligned() });
    answer(match object::get(handle).as_deref().map(|o| &o.kind) {
        Some(Kind::File { data, writes: true, .. }) if date.abs_diff(files::now()) <= 2 => {
            data.touch();
            Ok(())
        }
        Some(Kind::File { writes: true, .. }) => Err(NOT_SUPPORTED),
        Some(_) => Err(ACCESS_DENIED),
        None => Err(INVALID_HANDLE),
    })
}

pub extern "win64" fn final_path(handle: Word, to: *mut u16, room: u32, _flags: u32) -> u32 {
    match object::get(handle).as_deref().map(|o| &o.kind) {
        Some(Kind::File { path, .. } | Kind::Folder(path, _)) => {
            crate::text::give_wide(&alloc::format!("\\\\?\\{}", files::spelled(path)), to, room as usize)
        }
        _ => {
            set_error(INVALID_HANDLE);
            0
        }
    }
}

macro_rules! by_path {
    ($($wide:ident $narrow:ident $does:expr;)*) => {$(
        pub extern "win64" fn $wide(path: *const u16) -> u32 {
            answer($does(&files::full(&wide(path))))
        }
        pub extern "win64" fn $narrow(path: *const u8) -> u32 {
            answer($does(&files::full(&narrow(path))))
        }
    )*};
}
by_path! {
    delete_w delete_a files::remove;
    remove_folder_w remove_folder_a files::remove_folder;
    set_current_w set_current_a files::set_current;
}
pub extern "win64" fn make_folder_w(path: *const u16, _attributes: Word) -> u32 {
    answer(files::make_folder(&files::full(&wide(path))))
}
pub extern "win64" fn make_folder_a(path: *const u8, _attributes: Word) -> u32 {
    answer(files::make_folder(&files::full(&narrow(path))))
}

/// `MoveFileEx`: 1 replace, 2 copy if need be; later, at a start, is not offered.
fn rename(from: &str, to: Option<String>, flags: u32) -> u32 {
    let from = files::full(from);
    answer(match to {
        Some(_) if flags & 4 != 0 => Err(NOT_SUPPORTED),
        Some(to) => files::rename(&from, &files::full(&to), flags & 1 != 0),
        None => Err(NOT_SUPPORTED),
    })
}
pub extern "win64" fn rename_ex_w(from: *const u16, to: *const u16, flags: u32) -> u32 {
    rename(&wide(from), maybe_wide(to), flags)
}
pub extern "win64" fn rename_ex_a(from: *const u8, to: *const u8, flags: u32) -> u32 {
    rename(&narrow(from), maybe_narrow(to), flags)
}
pub extern "win64" fn rename_w(from: *const u16, to: *const u16) -> u32 {
    rename_ex_w(from, to, 2)
}
pub extern "win64" fn rename_a(from: *const u8, to: *const u8) -> u32 {
    rename_ex_a(from, to, 2)
}

pub fn copy(from: &str, to: &str, only_new: bool) -> Result<(), u32> {
    let (source, _) = files::open(&files::full(from), How::There, false)?;
    let bytes = source.bytes.borrow().clone();
    let (data, _) = files::open(&files::full(to), if only_new { How::New } else { How::Always }, true)?;
    *data.bytes.borrow_mut() = bytes;
    data.touch();
    data.save()
}
pub extern "win64" fn copy_w(from: *const u16, to: *const u16, only_new: u32) -> u32 {
    answer(copy(&wide(from), &wide(to), only_new != 0))
}
pub extern "win64" fn copy_a(from: *const u8, to: *const u8, only_new: u32) -> u32 {
    answer(copy(&narrow(from), &narrow(to), only_new != 0))
}

/// Whether a name is one that `*` and `?` stand for.
fn matches(pattern: &[char], name: &[char]) -> bool {
    match (pattern.first(), name.first()) {
        (None, None) => true,
        (Some('*'), _) => matches(&pattern[1..], name) || !name.is_empty() && matches(pattern, &name[1..]),
        (Some('?'), Some(_)) => matches(&pattern[1..], &name[1..]),
        (Some(a), Some(b)) => a.to_lowercase().eq(b.to_lowercase()) && matches(&pattern[1..], &name[1..]),
        _ => false,
    }
}

/// The entries of a folder that a pattern is for, with the two for itself and
/// for the one above.
pub fn matching(folder: &str, pattern: &str) -> Result<VecDeque<(String, Info)>, u32> {
    let mut all = files::entries(folder)?;
    if folder.len() > 3 {
        let info = files::info(folder)?;
        all.splice(..0, [(String::from("."), info), (String::from(".."), info)]);
    }
    // `*.*` means everything.
    let pattern: Vec<char> = if pattern == "*.*" { "*" } else { pattern }.chars().collect();
    Ok(all.into_iter().filter(|(name, _)| matches(&pattern, &name.chars().collect::<Vec<char>>())).collect())
}

fn find(path: &str) -> Result<(Word, (String, Info)), u32> {
    let full = files::full(path);
    let (folder, pattern) = full.rsplit_once('\\').ok_or(INVALID_NAME)?;
    let folder = if folder.len() == 2 { String::from(folder) + "\\" } else { String::from(folder) };
    if pattern.is_empty() {
        return Err(FILE_NOT_FOUND);
    }
    let mut left = VecDeque::new();
    if pattern.contains(['*', '?']) {
        left = matching(&folder, pattern)?;
    } else {
        let info = files::info(&full)?;
        let spelled = files::spelled(&full);
        left.push_back((String::from(spelled.rsplit('\\').next().unwrap_or(pattern)), info));
    }
    let first = left.pop_front().ok_or(FILE_NOT_FOUND)?;
    Ok((object::add(Object::new(Kind::Find { left: RefCell::new(left) }), false), first))
}

fn found_next(handle: Word) -> Result<(String, Info), u32> {
    match object::get(handle).as_deref().map(|o| &o.kind) {
        Some(Kind::Find { left }) => left.borrow_mut().pop_front().ok_or(NO_MORE_FILES),
        _ => Err(INVALID_HANDLE),
    }
}

/// WIN32_FIND_DATA: the record, two words, the name and a short one.
fn give_found(to: *mut u8, found: &(String, Info), units: usize) {
    // SAFETY: the program's: 44 bytes and 260 + 14 characters.
    unsafe {
        to.write_bytes(0, 44 + (260 + 14) * units);
        to.cast::<[u32; 9]>().write_unaligned(record(&found.1));
        if units == 2 {
            for (n, unit) in found.0.encode_utf16().take(259).enumerate() {
                to.add(44 + n * 2).cast::<u16>().write_unaligned(unit);
            }
        } else {
            to.add(44).copy_from_nonoverlapping(found.0.as_ptr(), found.0.len().min(259));
        }
    }
}

fn find_first(path: &str, to: *mut u8, units: usize) -> Word {
    match find(path) {
        Ok((handle, first)) => {
            give_found(to, &first, units);
            handle
        }
        Err(code) => {
            set_error(code);
            INVALID
        }
    }
}
pub extern "win64" fn find_first_w(path: *const u16, to: *mut u8) -> Word {
    find_first(&wide(path), to, 2)
}
pub extern "win64" fn find_first_a(path: *const u8, to: *mut u8) -> Word {
    find_first(&narrow(path), to, 1)
}
/// The level says whether short names are wanted, which there are none of.
pub extern "win64" fn find_first_ex_w(path: *const u16, _level: u32, to: *mut u8, _by: u32, _filter: Word, _flags: u32) -> Word {
    find_first(&wide(path), to, 2)
}
pub extern "win64" fn find_first_ex_a(path: *const u8, _level: u32, to: *mut u8, _by: u32, _filter: Word, _flags: u32) -> Word {
    find_first(&narrow(path), to, 1)
}
pub extern "win64" fn find_next_w(handle: Word, to: *mut u8) -> u32 {
    answer(found_next(handle).map(|found| give_found(to, &found, 2)))
}
pub extern "win64" fn find_next_a(handle: Word, to: *mut u8) -> u32 {
    answer(found_next(handle).map(|found| give_found(to, &found, 1)))
}

// Pipes.

pub fn pipe_name(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("\\\\.\\pipe\\").or(path.strip_prefix("\\\\?\\pipe\\"));
    rest.or_else(|| path.get(..9).filter(|start| start.eq_ignore_ascii_case("\\\\.\\pipe\\")).map(|_| &path[9..]))
}

pub extern "win64" fn create_pipe(reads: *mut Word, writes: *mut Word, attributes: *const u32, _bytes: u32) -> u32 {
    let way = Way::new();
    let inherit = passed_on(attributes);
    let (read, write) = (End::new(Some(way.clone()), None), End::new(None, Some(way)));
    // SAFETY: the program's.
    unsafe {
        reads.write(object::add(Object::new(Kind::Pipe(read)), inherit));
        writes.write(object::add(Object::new(Kind::Pipe(write)), inherit));
    }
    1
}

/// `CreateNamedPipe`: it can be opened by its name in this program.
fn named_pipe(path: &str, open: u32, mode: u32, attributes: *const u32) -> Result<Word, u32> {
    let name = pipe_name(path).ok_or(INVALID_NAME)?;
    // Messages of their own length are not kept apart here.
    if mode & 4 != 0 {
        return Err(NOT_SUPPORTED);
    }
    let comes = (open & 1 != 0).then(Way::new);
    let goes = (open & 2 != 0).then(Way::new);
    if comes.is_none() && goes.is_none() {
        return Err(INVALID_PARAMETER);
    }
    let end = End::new(comes, goes);
    // Until someone has the other end it is not over.
    if let Some(way) = &end.goes {
        way.begun.set(false);
    }
    *end.name.borrow_mut() = Some(String::from(name));
    *end.waits.borrow_mut() = Some(Waiting { name: String::from(name), overlapped: None });
    Ok(object::add(Object::new(Kind::Pipe(end)), passed_on(attributes)))
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn named_pipe_w(path: *const u16, open: u32, mode: u32, _most: u32, _out: u32, _in: u32, _time: u32, attributes: *const u32) -> Word {
    named_pipe(&wide(path), open, mode, attributes).map_err(set_error).unwrap_or(INVALID)
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn named_pipe_a(path: *const u8, open: u32, mode: u32, _most: u32, _out: u32, _in: u32, _time: u32, attributes: *const u32) -> Word {
    named_pipe(&narrow(path), open, mode, attributes).map_err(set_error).unwrap_or(INVALID)
}

fn open_pipe(name: &str, access: u32, inherit: bool) -> Result<Word, u32> {
    let server = object::waiting_pipe(name).ok_or(FILE_NOT_FOUND)?;
    let Kind::Pipe(end) = &server.kind else { return Err(FILE_NOT_FOUND) };
    let goes = (access & (WRITE | ALL | WRITE_DATA) != 0).then(|| end.comes.clone().ok_or(ACCESS_DENIED)).transpose()?;
    let comes = (access & (READ | ALL | READ_DATA) != 0).then(|| end.goes.clone().ok_or(ACCESS_DENIED)).transpose()?;
    let waited = end.waits.borrow_mut().take();
    let other = End::new(comes, goes);
    if let Some(way) = &end.goes {
        way.begun.set(true);
    }
    if let Some((overlapped, port)) = waited.and_then(|waiting| waiting.overlapped) {
        object::finish(overlapped, 0, 0, port);
    }
    thread::changed();
    Ok(object::add(Object::new(Kind::Pipe(other)), inherit))
}

pub extern "win64" fn connect_pipe(handle: Word, overlapped: *mut Overlapped) -> u32 {
    let object = object::get(handle);
    let Some((object, end)) = object.as_ref().and_then(|o| match &o.kind {
        Kind::Pipe(end) => Some((o, end)),
        _ => None,
    }) else {
        return answer(Err(INVALID_HANDLE));
    };
    if end.waits.borrow().is_none() {
        return answer(Err(PIPE_CONNECTED));
    }
    if overlapped.is_null() {
        let _ = thread::wait(thread::FOREVER, || end.waits.borrow().is_none().then_some(()));
        return 1;
    }
    // SAFETY: the program's until this is over.
    unsafe { ((*overlapped).status, (*overlapped).bytes) = (PENDING, 0) };
    if let Some(waiting) = end.waits.borrow_mut().as_mut() {
        waiting.overlapped = Some((overlapped, object.told_at()));
    }
    answer(Err(IO_PENDING))
}

pub extern "win64" fn peek_pipe(handle: Word, to: *mut u8, room: u32, count: *mut u32, there: *mut u32, left: *mut u32) -> u32 {
    let object = object::get(handle);
    let Some(Kind::Pipe(End { comes: Some(way), .. })) = object.as_deref().map(|o| &o.kind) else {
        return answer(Err(INVALID_HANDLE));
    };
    crate::process::pump();
    if way.over() {
        return answer(Err(BROKEN_PIPE));
    }
    let held = way.held.borrow();
    let taken = held.len().min(if to.is_null() { 0 } else { room as usize });
    for (n, byte) in held.iter().take(taken).enumerate() {
        // SAFETY: the program says that there is so much room.
        unsafe { to.add(n).write(*byte) };
    }
    for (at, value) in [(count, taken), (there, held.len()), (left, 0)] {
        if !at.is_null() {
            // SAFETY: the program's.
            unsafe { at.write(value as u32) };
        }
    }
    1
}

/// `SetNamedPipeHandleState`: reading as bytes, waiting, is all there is.
pub extern "win64" fn pipe_state(handle: Word, mode: *const u32, _most: Word, _time: Word) -> u32 {
    let pipe = matches!(object::get(handle).as_deref().map(|o| &o.kind), Some(Kind::Pipe(_) | Kind::Outside(_)));
    // SAFETY: the program's.
    let mode = if mode.is_null() { 0 } else { unsafe { mode.read() } };
    answer(match (pipe, mode) {
        (false, _) => Err(INVALID_HANDLE),
        (true, 0) => Ok(()),
        _ => Err(NOT_SUPPORTED),
    })
}

// Ports, where finished operations are told.

pub extern "win64" fn create_port(file: Word, port: Word, key: Word, _threads: u32) -> Word {
    let (port, handle) = if port == 0 {
        let port = Object::new(Kind::Port(RefCell::new(VecDeque::new())));
        (Some(port.clone()), object::add(port, false))
    } else {
        (object::get(port).filter(|o| matches!(o.kind, Kind::Port(_))), port)
    };
    let Some(port) = port else {
        set_error(INVALID_HANDLE);
        return 0;
    };
    if file != INVALID {
        match object::get(file) {
            Some(object) => *object.port.borrow_mut() = Some((port, key)),
            None => {
                set_error(INVALID_PARAMETER);
                return 0;
            }
        }
    }
    handle
}

fn packet(port: Word, milliseconds: u32, alertable: bool) -> Result<Packet, u32> {
    let port = object::get(port).ok_or(INVALID_HANDLE)?;
    let Kind::Port(packets) = &port.kind else { return Err(INVALID_HANDLE) };
    let next = || match packets.borrow_mut().pop_front() {
        Some(packet) => Some(Some(packet)),
        None => (alertable && calls::any()).then_some(None),
    };
    let next = thread::wait(thread::after(milliseconds), next).ok_or(WAIT_TIMEOUT)?;
    next.ok_or_else(|| {
        calls::make();
        calls::CALLED
    })
}

pub extern "win64" fn port_status(port: Word, bytes: *mut u32, key: *mut Word, overlapped: *mut *mut Overlapped, milliseconds: u32) -> u32 {
    match packet(port, milliseconds, false) {
        Ok(packet) => {
            // SAFETY: the program's.
            unsafe {
                bytes.write(packet.bytes);
                key.write(packet.key);
                overlapped.write(packet.overlapped);
            }
            answer(if packet.status == 0 { Ok(()) } else { Err(packet.status) })
        }
        Err(code) => {
            // SAFETY: as above.
            unsafe { overlapped.write(core::ptr::null_mut()) };
            answer(Err(code))
        }
    }
}

/// `GetQueuedCompletionStatusEx`: entries of four words.
pub extern "win64" fn port_status_ex(port: Word, to: *mut [Word; 4], room: u32, count: *mut u32, milliseconds: u32, alertable: u32) -> u32 {
    let mut n = 0;
    while n < room {
        match packet(port, if n == 0 { milliseconds } else { 0 }, alertable != 0 && n == 0) {
            // SAFETY: the program says that there is so much room.
            Ok(p) => unsafe { to.add(n as usize).write([p.key, p.overlapped as Word, p.status.into(), p.bytes.into()]) },
            Err(code) if n == 0 => {
                // SAFETY: the program's.
                unsafe { count.write(0) };
                return answer(Err(code));
            }
            Err(_) => break,
        }
        n += 1;
    }
    // SAFETY: the program's.
    unsafe { count.write(n) };
    1
}

pub extern "win64" fn post_port(port: Word, bytes: u32, key: Word, overlapped: *mut Overlapped) -> u32 {
    let object = object::get(port);
    let Some(Kind::Port(packets)) = object.as_deref().map(|o| &o.kind) else { return answer(Err(INVALID_HANDLE)) };
    packets.borrow_mut().push_back(Packet { bytes, key, overlapped, status: 0 });
    thread::changed();
    1
}

pub extern "win64" fn overlapped_result(_file: Word, overlapped: *mut Overlapped, bytes: *mut u32, wait: u32) -> u32 {
    let done = || {
        // SAFETY: the program's; `finish` writes it.
        let (status, count) = unsafe { ((&raw const (*overlapped).status).read_volatile(), (*overlapped).bytes) };
        (status != PENDING).then_some((status as u32, count as u32))
    };
    let now = if wait != 0 { thread::wait(thread::FOREVER, done) } else { crate::process::pump(); done() };
    match now {
        Some((status, count)) => {
            // SAFETY: the program's.
            unsafe { bytes.write(count) };
            answer(if status == 0 { Ok(()) } else { Err(status) })
        }
        None => answer(Err(IO_INCOMPLETE)),
    }
}

pub extern "win64" fn cancel_ex(handle: Word, overlapped: *mut Overlapped) -> u32 {
    answer(match object::get(handle).as_deref().map(|o| &o.kind) {
        Some(Kind::Pipe(End { comes: Some(way), .. })) if way.cancel(overlapped) != 0 => Ok(()),
        Some(_) => Err(1168),
        None => Err(INVALID_HANDLE),
    })
}
pub extern "win64" fn cancel(handle: Word) -> u32 {
    cancel_ex(handle, core::ptr::null_mut())
}

pub extern "win64" fn handle_information(handle: Word, to: *mut u32) -> u32 {
    // SAFETY: the program's.
    answer(object::inherits(handle).map(|inherit| unsafe { to.write(inherit.into()) }).ok_or(INVALID_HANDLE))
}
pub extern "win64" fn set_handle_information(handle: Word, what: u32, to: u32) -> u32 {
    if what & 1 == 0 {
        return answer(object::get(handle).map(drop).ok_or(INVALID_HANDLE));
    }
    answer(object::set_inherits(handle, to & 1 != 0).then_some(()).ok_or(INVALID_HANDLE))
}

/// `GetTempFileName`: a number of ours, or the caller's.
pub fn temporary(folder: &str, prefix: &str, unique: u32) -> Result<(u32, String), u32> {
    let folder = files::full(folder);
    if !files::info(&folder)?.folder {
        return Err(267);
    }
    let prefix: String = prefix.chars().take(3).collect();
    let path = |n: u32| alloc::format!("{}\\{prefix}{n:X}.tmp", folder.trim_end_matches('\\'));
    if unique as u16 != 0 {
        return Ok((unique & 0xffff, path(unique & 0xffff)));
    }
    let start = (wolfos::ticks() * 7 + wolfos::pid() * 0x1111) as u32;
    for n in 0..0xffff {
        let n = start.wrapping_add(n) & 0xffff;
        match files::open(&path(n), How::New, true) {
            _ if n == 0 => {}
            Ok(_) => return Ok((n, path(n))),
            Err(FILE_EXISTS) => {}
            Err(code) => return Err(code),
        }
    }
    Err(FILE_EXISTS)
}

// Files as memory: a copy, which goes back when it is let go.

pub fn mapping(file: Word, protect: u32, size: u64, name: Option<String>, inherit: bool) -> Word {
    let writes = matches!(protect & 0xff, 4 | 0x40);
    let kind = if file == INVALID {
        Kind::Mapping { data: None, size, writes }
    } else {
        match object::get(file).as_deref().map(|o| &o.kind) {
            Some(Kind::File { data, writes: may, .. }) if *may || !writes => {
                let there = data.bytes.borrow().len() as u64;
                if size > there && writes {
                    if let Err(code) = set_size(data, size) {
                        set_error(code);
                        return 0;
                    }
                }
                if size == 0 && there == 0 {
                    set_error(1006);
                    return 0;
                }
                Kind::Mapping { data: Some(data.clone()), size: if size == 0 { there } else { size }, writes }
            }
            Some(Kind::File { .. }) => {
                set_error(ACCESS_DENIED);
                return 0;
            }
            _ => {
                set_error(INVALID_HANDLE);
                return 0;
            }
        }
    };
    sync::make(kind, name, inherit)
}

/// Something mapped: where, how many pages, and what it is of.
struct View {
    at: Word,
    pages: u64,
    object: Rc<Object>,
    from: usize,
    bytes: usize,
    back: bool,
}
static VIEWS: crate::global::Global<Vec<View>> = crate::global::Global::new(Vec::new());

pub extern "win64" fn map_view(mapping: Word, access: u32, high: u32, low: u32, bytes: Word) -> Word {
    let Some(object) = object::get(mapping) else {
        set_error(INVALID_HANDLE);
        return 0;
    };
    let Kind::Mapping { data, size, writes } = &object.kind else {
        set_error(INVALID_HANDLE);
        return 0;
    };
    let from = joined(low, high);
    let bytes = if bytes == 0 { size.saturating_sub(from) } else { bytes.into() };
    // FILE_MAP_WRITE writes; FILE_MAP_COPY never comes back.
    let write = access & 2 != 0;
    let fault = if bytes == 0 || from.checked_add(bytes).is_none_or(|end| end > *size) || from % 0x1_0000 != 0 {
        Some(INVALID_PARAMETER)
    } else if write && !writes {
        Some(ACCESS_DENIED)
    } else if VIEWS.get().iter().any(|v| Rc::ptr_eq(&v.object, &object) && (v.back || write || data.is_none())) {
        // Two views of one thing would not see each other's changes.
        Some(NOT_SUPPORTED)
    } else {
        None
    };
    if let Some(code) = fault {
        set_error(code);
        return 0;
    }
    let pages = bytes.div_ceil(4096);
    let Ok(at) = wolfos::map(pages, true) else {
        set_error(NOT_ENOUGH_MEMORY);
        return 0;
    };
    if let Some(data) = data {
        let held = data.bytes.borrow();
        let part = held.get(from as usize..).unwrap_or(&[]);
        // SAFETY: just mapped, for so many bytes.
        unsafe { at.copy_from_nonoverlapping(part.as_ptr(), part.len().min(bytes as usize)) };
    }
    if !write && access & 1 == 0 {
        let _ = wolfos::call(wolfos::sys::MEM_PROTECT, at as u64, pages, 1);
    }
    let back = write && data.is_some();
    VIEWS.get().push(View { at: at as Word, pages, object: object.clone(), from: from as usize, bytes: bytes as usize, back });
    at as Word
}

fn view_back(view: &View) {
    if let (true, Kind::Mapping { data: Some(data), .. }) = (view.back, &view.object.kind) {
        let mut held = data.bytes.borrow_mut();
        let end = (view.from + view.bytes).min(held.len());
        if let Some(part) = held.get_mut(view.from..end) {
            // SAFETY: mapped until the view is taken away.
            unsafe { part.as_mut_ptr().copy_from_nonoverlapping(view.at as *const u8, part.len()) };
            drop(held);
            data.touch();
        }
    }
}

pub extern "win64" fn flush_view(at: Word, _bytes: Word) -> u32 {
    let views = VIEWS.get();
    let view = views.iter().find(|v| (u64::from(v.at)..u64::from(v.at) + v.pages * 4096).contains(&at.into()));
    view.map(view_back);
    answer(view.map(drop).ok_or(INVALID_PARAMETER))
}
pub extern "win64" fn unmap_view(at: Word) -> u32 {
    let view = {
        let mut views = VIEWS.get();
        views.iter().position(|v| v.at == at).map(|n| views.remove(n))
    };
    answer(match view {
        Some(view) => {
            view_back(&view);
            let _ = wolfos::unmap(view.at as *mut u8, view.pages);
            Ok(())
        }
        None => Err(INVALID_PARAMETER),
    })
}

/// What the program wrote in its views goes back: it ends.
pub fn views_back() {
    VIEWS.get().iter().for_each(view_back);
}
/// `MoveFileWithProgressW`: a rename has no progress to tell of.
pub extern "win64" fn rename_telling(from: *const u16, to: *const u16, _call: Word, _with: Word, flags: u32) -> u32 {
    rename_ex_w(from, to, flags)
}
