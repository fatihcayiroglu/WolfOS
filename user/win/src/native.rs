//! Windows' native interface (ADR-0573): files, pages, waiting, time and what
//! there is to know, as programs ask ntdll for them. Each does what the call of
//! kernel32's does that is made of it on Windows, and answers with an NTSTATUS.

use alloc::{string::String, vec::Vec};

use crate::Word;
use crate::files::{self, error::*};
use crate::nt::status;
use crate::object::{self, Kind};
use crate::raw::{bytes, get, maybe, put, room};
use crate::{Unread, WORD, either, fault, io, kernel, load, memory, process, sync, text, thread, time};
use wolfos_winpe::listing::{self, Facts, Listing};

const INVALID_CLASS: u32 = 0xc000_0003;
const LENGTH_WRONG: u32 = 0xc000_0004;
const NOT_A_FOLDER: u32 = 0xc000_0103;
const IS_A_FOLDER: u32 = 0xc000_00ba;
const NO_MORE: u32 = 0x8000_0006;
const NO_SUCH: u32 = 0xc000_000f;
const OVERFLOW: u32 = 0x8000_0005;
const NOT_FOUND: u32 = 0xc000_0139;
const NO_LIBRARY: u32 = 0xc000_0135;

fn told(done: Result<(), u32>) -> u32 {
    done.map_or_else(status, |()| 0)
}
/// What a function of kernel32's that answers with whether it did it, did.
fn did(done: u32) -> u32 {
    if done != 0 { 0 } else { status(thread::error()) }
}

/// UNICODE_STRING and ANSI_STRING: bytes, room for bytes, where.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Text {
    bytes: u16,
    room: u16,
    at: Word,
}
fn wide_of(text: *const Text) -> Vec<u16> {
    if text.is_null() {
        return Vec::new();
    }
    let text = get(text);
    (0..usize::from(text.bytes) / 2).map(|n| get((text.at as *const u16).wrapping_add(n))).collect()
}
fn string_of(text: *const Text) -> String {
    String::from_utf16_lossy(&wide_of(text))
}
fn narrow_of(text: *const Text) -> String {
    let text = get(text);
    String::from_utf8_lossy(bytes(text.at as *const u8, text.bytes.into())).into_owned()
}

pub extern "win64" fn new_wide(to: *mut Text, from: *const u16) {
    let bytes = (text::units(from).len() * 2).min(0xfffc) as u16;
    let text = if from.is_null() { Text { bytes: 0, room: 0, at: 0 } } else { Text { bytes, room: bytes + 2, at: from as Word } };
    put(to, text);
}
pub extern "win64" fn new_wide_ex(to: *mut Text, from: *const u16) -> u32 {
    new_wide(to, from);
    0
}
pub extern "win64" fn new_narrow(to: *mut Text, from: *const u8) {
    let bytes = text::bytes(from).len().min(0xfffe) as u16;
    let text = if from.is_null() { Text { bytes: 0, room: 0, at: 0 } } else { Text { bytes, room: bytes + 1, at: from as Word } };
    put(to, text);
}
/// `RtlFreeUnicodeString`: one whose room is from the heap.
pub extern "win64" fn free_text(text: *mut Text) {
    memory::give(get(text).at);
    put(text, Text { bytes: 0, room: 0, at: 0 });
}
pub extern "win64" fn same_wide(a: *const Text, b: *const Text, any_case: u8) -> u8 {
    let (a, b) = (string_of(a), string_of(b));
    if any_case != 0 { a.to_lowercase() == b.to_lowercase() } else { a == b }.into()
}
/// Put a text into another, whose room may have to be made.
fn convert(to: *mut Text, from: &[u8], end: u16, make: u8) -> u32 {
    let whole = from.len() + usize::from(end);
    let Ok(all) = u16::try_from(whole) else { return status(INVALID_PARAMETER) };
    let mut text = get(to);
    if make != 0 {
        text.at = memory::take(whole, 0);
        text.room = all;
        if text.at == 0 {
            return status(NOT_ENOUGH_MEMORY);
        }
    } else if text.room < all {
        return OVERFLOW;
    }
    let to_bytes = room(text.at as *mut u8, whole);
    to_bytes[..from.len()].copy_from_slice(from);
    to_bytes[from.len()..].fill(0);
    text.bytes = from.len() as u16;
    put(to, text);
    0
}
pub extern "win64" fn to_narrow(to: *mut Text, from: *const Text, make: u8) -> u32 {
    convert(to, string_of(from).as_bytes(), 1, make)
}
pub extern "win64" fn to_wide(to: *mut Text, from: *const Text, make: u8) -> u32 {
    let units: Vec<u8> = narrow_of(from).encode_utf16().flat_map(u16::to_le_bytes).collect();
    convert(to, &units, 2, make)
}

// Files.

/// OBJECT_ATTRIBUTES' path: from a folder that is open, or the whole of it.
fn path_of(attributes: *const Word) -> Result<String, u32> {
    let word = |n: usize| get(attributes.wrapping_add(n));
    let name = string_of(word(2) as *const Text);
    let name = name.strip_prefix("\\??\\").unwrap_or(&name);
    if word(1) == 0 {
        return Ok(name.into());
    }
    match object::get(word(1)).as_deref().map(|o| &o.kind) {
        Some(Kind::Folder(path, _)) if name.is_empty() => Ok(path.clone()),
        Some(Kind::Folder(path, _)) => Ok(alloc::format!("{}\\{name}", path.trim_end_matches('\\'))),
        Some(_) => Err(PATH_NOT_FOUND),
        None => Err(INVALID_HANDLE),
    }
}
/// OBJ_INHERIT
fn passed_on(attributes: *const Word) -> bool {
    get(attributes.wrapping_add(3).cast::<u32>()) & 2 != 0
}

#[allow(clippy::too_many_arguments)]
pub extern "win64" fn create(
    to: *mut Word,
    access: u32,
    attributes: *const Word,
    result: *mut Word,
    _size: Word,
    _marks: u32,
    _share: u32,
    how: u32,
    options: u32,
    _more: Word,
    _count: u32,
) -> u32 {
    let path = match path_of(attributes) {
        Ok(path) => path,
        Err(code) => return status(code),
    };
    let full = files::full(&path);
    let is_device = io::pipe_name(&path).is_some();
    let there = if is_device { None } else { files::info(&full).ok() };
    // FILE_DIRECTORY_FILE and FILE_NON_DIRECTORY_FILE
    let (folder, file) = (options & 1 != 0, options & 0x40 != 0);
    match there {
        Some(info) if folder && !info.folder => return NOT_A_FOLDER,
        Some(info) if file && info.folder => return IS_A_FOLDER,
        None if folder && matches!(how, 2 | 3) => {
            if let Err(code) = files::make_folder(&full) {
                return status(code);
            }
        }
        Some(info) if info.folder && how == 2 => return status(FILE_EXISTS),
        _ => {}
    }
    let is_folder = folder || there.is_some_and(|info| info.folder);
    // FILE_SUPERSEDE, OPEN, CREATE, OPEN_IF, OVERWRITE, OVERWRITE_IF
    let how = match how {
        _ if is_folder => 3,
        0 | 5 => 2,
        1 => 3,
        2 => 1,
        3 => 4,
        4 => 5,
        _ => return status(INVALID_PARAMETER),
    };
    // As flags of CreateFile: a folder may be opened, FILE_DELETE_ON_CLOSE.
    let flags = 0x0200_0000 | if options & 0x1000 != 0 { 0x0400_0000 } else { 0 };
    let inherit: [u32; 6] = core::array::from_fn(|n| u32::from(n == either(4, 2) && passed_on(attributes)));
    match io::create(&path, access, inherit.as_ptr(), how, flags) {
        Ok((handle, was)) => {
            put(to, handle);
            put(result, 0);
            // FILE_OPENED, FILE_CREATED, FILE_OVERWRITTEN
            put(result.wrapping_add(1), if there.is_none() { 2 } else if was || how == 5 { 3 } else { 1 });
            0
        }
        Err(code) => status(code),
    }
}
pub extern "win64" fn open(to: *mut Word, access: u32, attributes: *const Word, result: *mut Word, share: u32, options: u32) -> u32 {
    create(to, access, attributes, result, 0, 0, share, 1, options, 0, 0)
}
pub extern "win64" fn flush(handle: Word, result: *mut Word) -> u32 {
    let status = did(io::flush(handle));
    put(result, status.into());
    status
}

fn facts(info: &files::Info, path: &str) -> Facts {
    Facts { date: time::from_unix(info.date), size: info.size, attributes: io::attributes(info), number: io::number(path) }
}
/// Give a record, or as much of it as there is room for.
fn give(result: *mut Word, to: *mut u8, most: u32, record: &[u8], least: usize) -> u32 {
    if (most as usize) < least {
        return LENGTH_WRONG;
    }
    let count = record.len().min(most as usize);
    room(to, count).copy_from_slice(&record[..count]);
    let status = if count < record.len() { OVERFLOW } else { 0 };
    if !result.is_null() {
        put(result, status.into());
        put(result.wrapping_add(1), count as Word);
    }
    status
}
fn words(all: &[u64]) -> Vec<u8> {
    all.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// `NtQueryInformationFile`
pub extern "win64" fn ask_file(handle: Word, result: *mut Word, to: *mut u8, most: u32, class: u32) -> u32 {
    let Some(object) = object::get(handle) else { return status(INVALID_HANDLE) };
    let (path, at) = match &object.kind {
        Kind::File { path, at, .. } => (path.as_str(), at.get()),
        Kind::Folder(path, _) => (path.as_str(), 0),
        // A pipe or the terminal: all that is known is that it can be used.
        _ => ("", 0),
    };
    let info = match io::about(handle) {
        Ok(info) => info,
        Err(_) if class == 5 => files::Info { size: 0, folder: false, own: true, date: 0 },
        Err(_) => return status(INVALID_PARAMETER),
    };
    let f = facts(&info, path);
    let basic = words(&[f.date, f.date, f.date, f.date, f.attributes.into()]);
    let standard = words(&[f.size.next_multiple_of(4096), f.size, 1 | u64::from(info.folder) << 40]);
    let name: Vec<u8> = {
        // Without the drive, as the native interface has names.
        let units: Vec<u8> = path.get(2..).unwrap_or("").encode_utf16().flat_map(u16::to_le_bytes).collect();
        (units.len() as u32).to_le_bytes().into_iter().chain(units).collect()
    };
    match class {
        4 => give(result, to, most, &basic, 40),
        5 => give(result, to, most, &standard, 24),
        6 => give(result, to, most, &words(&[f.number]), 8),
        7 => give(result, to, most, &[0; 4], 4),
        9 => give(result, to, most, &name, 8),
        14 => give(result, to, most, &words(&[at]), 8),
        // FileAllInformation: these, and access, mode and alignment between.
        18 => {
            let mut all = basic;
            all.extend(standard);
            all.extend(words(&[f.number, 0x1f_01ff << 32, at, 0]));
            all.extend(name);
            give(result, to, most, &all, 104)
        }
        // FileNetworkOpenInformation, FileAttributeTagInformation
        34 => give(result, to, most, &words(&[f.date, f.date, f.date, f.date, f.size.next_multiple_of(4096), f.size, f.attributes.into()]), 56),
        35 => give(result, to, most, &words(&[f.attributes.into()]), 8),
        _ => INVALID_CLASS,
    }
}
/// `NtSetInformationFile`
pub extern "win64" fn tell_file(handle: Word, result: *mut Word, from: *const u8, count: u32, class: u32) -> u32 {
    let status = match class {
        14 => did(io::set_pointer_ex(handle, get(from.cast()), core::ptr::null_mut(), 0)),
        // The numbers SetFileInformationByHandle has for the same.
        4 => did(io::set_information(handle, 0, from, count)),
        10 => did(io::set_information(handle, 3, from, count)),
        13 => did(io::set_information(handle, 4, from, count)),
        19 => did(io::set_information(handle, 5, from, count)),
        20 => did(io::set_information(handle, 6, from, count)),
        64 => did(io::set_information(handle, 21, from, count)),
        65 => did(io::set_information(handle, 22, from, count)),
        _ => INVALID_CLASS,
    };
    if !result.is_null() {
        put(result, status.into());
        put(result.wrapping_add(1), 0);
    }
    status
}
/// `NtQueryAttributesFile`
pub extern "win64" fn ask_path(attributes: *const Word, to: *mut [u64; 5]) -> u32 {
    let found = path_of(attributes).and_then(|path| files::info(&files::full(&path)));
    told(found.map(|info| {
        let f = facts(&info, "");
        put(to, [f.date, f.date, f.date, f.date, f.attributes.into()]);
    }))
}

/// Entries of an open folder, from where the last call stopped, in records of a
/// class of `NtQueryDirectoryFile`: how many bytes.
pub fn list(handle: Word, class: u32, to: &mut [u8], pattern: Option<&str>, again: bool, one: bool) -> Result<usize, u32> {
    let object = object::get(handle).ok_or(status(INVALID_HANDLE))?;
    let Kind::Folder(path, left) = &object.kind else { return Err(status(INVALID_PARAMETER)) };
    let mut left = left.borrow_mut();
    let is_first = left.is_none() || again;
    if is_first {
        *left = Some(io::matching(path, pattern.unwrap_or("*")).map_err(status)?);
    }
    let left = left.get_or_insert_default();
    if left.is_empty() {
        return Err(if is_first { NO_SUCH } else { NO_MORE });
    }
    let mut all = Listing::new(to);
    while let Some((name, info)) = left.front() {
        let units: Vec<u16> = name.encode_utf16().collect();
        let entry = listing::entry(class, &units, &facts(info, &alloc::format!("{}\\{name}", path.trim_end_matches('\\')))).ok_or(INVALID_CLASS)?;
        if !all.add(&entry) {
            break;
        }
        left.pop_front();
        if one {
            break;
        }
    }
    if all.bytes() == 0 { Err(OVERFLOW) } else { Ok(all.bytes()) }
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn ask_folder(
    handle: Word,
    event: Word,
    _call: Word,
    _with: Word,
    result: *mut Word,
    to: *mut u8,
    most: u32,
    class: u32,
    one: u8,
    pattern: *const Text,
    again: u8,
) -> u32 {
    let pattern = Some(string_of(pattern)).filter(|p| !p.is_empty());
    let (status, count) = match list(handle, class, room(to, most as usize), pattern.as_deref(), again != 0, one != 0) {
        Ok(count) => (0, count),
        Err(why) => (why, 0),
    };
    put(result, status.into());
    put(result.wrapping_add(1), count as Word);
    if event != 0 && status == 0 {
        sync::set_event(event);
    }
    status
}

/// `NtQueryVolumeInformationFile`: FileFsVolume, Size, Device, Attribute and
/// FullSizeInformation.
pub extern "win64" fn ask_volume(handle: Word, result: *mut Word, to: *mut u8, most: u32, class: u32) -> u32 {
    let Some(object) = object::get(handle) else { return status(INVALID_HANDLE) };
    if class == 4 {
        // A disk, a terminal, nothing, a pipe.
        let (kind, marks) = match &object.kind {
            Kind::File { .. } | Kind::Folder(..) => (7u32, 0x20u32),
            Kind::Console | Kind::Keys => (0x50, 0),
            Kind::Null => (0x15, 0),
            _ => (0x11, 0),
        };
        return give(result, to, most, &words(&[u64::from(kind) | u64::from(marks) << 32]), 8);
    }
    let (Kind::File { path, .. } | Kind::Folder(path, _)) = &object.kind else { return status(INVALID_PARAMETER) };
    match class {
        1 => {
            let mut all = words(&[0, crate::facts::SERIAL.into()]);
            all.extend([0; 2]);
            give(result, to, most, &all, 18)
        }
        3 | 7 => {
            let Ok((all, left)) = kernel::room(Some(String::from(&path[..3.min(path.len())]))) else { return status(IO_DEVICE) };
            let shape = 8 | 512 << 32;
            let (all, left) = (all / 4096, left / 4096);
            if class == 3 { give(result, to, most, &words(&[all, left, shape]), 24) } else { give(result, to, most, &words(&[all, left, left, shape]), 32) }
        }
        5 => {
            // Names keep their case and are Unicode's.
            let name: Vec<u8> = crate::facts::FILE_SYSTEM.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let all: Vec<u8> = [6, crate::facts::NAME, name.len() as u32].into_iter().flat_map(u32::to_le_bytes).chain(name).collect();
            give(result, to, most, &all, 12)
        }
        _ => INVALID_CLASS,
    }
}
/// `NtDeviceIoControlFile`: there are no devices behind the handles.
pub extern "win64" fn no_device<const N: usize>(_: Unread<N>) -> u32 {
    0xc000_0010
}
pub extern "win64" fn cancel(handle: Word, _what: Word, result: *mut Word) -> u32 {
    let status = did(io::cancel(handle));
    put(result, status.into());
    status
}

// Pages. A program may only ask for its own.

fn is_own(process: Word) -> Result<(), u32> {
    if process == Word::MAX { Ok(()) } else { Err(status(ACCESS_DENIED)) }
}
/// An address and a length that the call makes whole pages, and tells so.
fn pages(at: *mut Word, count: *mut Word, from: Word) {
    let end = (get(at) + get(count)).next_multiple_of(4096);
    put(at, from);
    put(count, end - from);
}
pub extern "win64" fn take_pages(process: Word, at: *mut Word, _zeros: Word, count: *mut Word, kind: u32, protect: u32) -> u32 {
    if let Err(why) = is_own(process) {
        return why;
    }
    let from = memory::virtual_alloc(get(at), get(count), kind, protect);
    if from == 0 {
        return did(0);
    }
    if get(at) == 0 {
        put(at, from);
    }
    pages(at, count, from);
    0
}
pub extern "win64" fn free_pages(process: Word, at: *mut Word, count: *mut Word, kind: u32) -> u32 {
    if let Err(why) = is_own(process) {
        return why;
    }
    did(memory::virtual_free(get(at), get(count), kind))
}
pub extern "win64" fn protect_pages(process: Word, at: *mut Word, count: *mut Word, protect: u32, before: *mut u32) -> u32 {
    if let Err(why) = is_own(process) {
        return why;
    }
    let status = did(memory::virtual_protect(get(at), get(count), protect, before));
    if status == 0 {
        pages(at, count, get(at) & !4095);
    }
    status
}
pub extern "win64" fn ask_pages(process: Word, at: Word, class: u32, to: *mut memory::About, most: Word, count: *mut Word) -> u32 {
    if let Err(why) = is_own(process) {
        return why;
    }
    if class != 0 {
        return INVALID_CLASS;
    }
    let done = memory::virtual_query(at, to, most);
    maybe(count, done);
    if done != 0 { 0 } else { LENGTH_WRONG }
}

// Waiting.

/// How long, in milliseconds: so many tenths of microseconds if it is below
/// zero, else until that time.
fn length(time: *const i64) -> u32 {
    if time.is_null() {
        return u32::MAX;
    }
    let time = get(time);
    let left = if time < 0 { time.unsigned_abs() } else { (time as u64).saturating_sub(time::file_time()) };
    left.div_ceil(10_000).min(u64::from(u32::MAX) - 1) as u32
}
fn waited(answer: u32) -> u32 {
    if answer == u32::MAX { did(0) } else { answer }
}
pub extern "win64" fn wait(handle: Word, alertable: u8, time: *const i64) -> u32 {
    waited(sync::wait_one_ex(handle, length(time), alertable.into()))
}
pub extern "win64" fn wait_many(count: u32, handles: *const Word, any: u32, alertable: u8, time: *const i64) -> u32 {
    waited(sync::wait_many_ex(count, handles, u32::from(any == 0), length(time), alertable.into()))
}
pub extern "win64" fn delay(alertable: u8, time: *const i64) -> u32 {
    sync::sleep_ex(length(time), alertable.into())
}
/// A name in OBJECT_ATTRIBUTES, if there are any.
fn name_of(attributes: *const Word) -> Option<String> {
    let name = (!attributes.is_null()).then(|| string_of(get(attributes.wrapping_add(2)) as *const Text))?;
    let name = name.strip_prefix("\\BaseNamedObjects\\").unwrap_or(&name);
    Some(name.into()).filter(|name: &String| !name.is_empty())
}
fn made(to: *mut Word, handle: Word) -> u32 {
    if handle == 0 {
        return did(0);
    }
    put(to, handle);
    // STATUS_OBJECT_NAME_EXISTS
    if thread::error() == ALREADY_EXISTS { 0x4000_0000 } else { 0 }
}
/// NotificationEvent is 0: one that stays set.
pub extern "win64" fn new_event(to: *mut Word, _access: u32, attributes: *const Word, kind: u32, set: u8) -> u32 {
    made(to, sync::make(sync::event(kind == 0, set != 0), name_of(attributes), !attributes.is_null() && passed_on(attributes)))
}
pub extern "win64" fn new_mutex(to: *mut Word, _access: u32, attributes: *const Word, mine: u8) -> u32 {
    made(to, sync::make(sync::mutex(mine != 0), name_of(attributes), !attributes.is_null() && passed_on(attributes)))
}
fn is_set(event: Word) -> i32 {
    match object::get(event).as_deref().map(|o| &o.kind) {
        Some(Kind::Event { set, .. }) => set.get().into(),
        _ => 0,
    }
}
pub extern "win64" fn set_event(event: Word, before: *mut i32) -> u32 {
    maybe(before, is_set(event));
    did(sync::set_event(event))
}
pub extern "win64" fn reset_event(event: Word, before: *mut i32) -> u32 {
    maybe(before, is_set(event));
    did(sync::reset_event(event))
}
pub extern "win64" fn clear_event(event: Word) -> u32 {
    did(sync::reset_event(event))
}
pub extern "win64" fn release_mutex(mutex: Word, before: *mut i32) -> u32 {
    maybe(before, 0);
    did(sync::release_mutex(mutex))
}
pub extern "win64" fn release_semaphore(semaphore: Word, by: i32, before: *mut i32) -> u32 {
    did(sync::release_semaphore(semaphore, by, before))
}
pub extern "win64" fn counter(to: *mut u64, each: *mut u64) -> u32 {
    time::counter(to);
    if !each.is_null() {
        time::counter_frequency(each);
    }
    0
}
pub extern "win64" fn now(to: *mut u64) -> u32 {
    put(to, time::file_time());
    0
}

// What there is.

/// `NtQuerySystemInformation`: SystemBasicInformation.
pub extern "win64" fn ask_system(class: u32, to: *mut u8, most: u32, count: *mut u32) -> u32 {
    if class != 0 {
        return INVALID_CLASS;
    }
    let pages = (wolfos::most_memory() / 4096) as u32;
    let mut all: Vec<u8> = [0, 156_250, 4096, pages, 1, pages, 0x1_0000].into_iter().flat_map(u32::to_le_bytes).collect();
    all.resize(all.len().next_multiple_of(WORD), 0);
    let count_of = process::processors();
    let addresses: [Word; 3] = [0x1_0000, either(0x7fff_fffe_ffffu64, 0x7ffe_ffff) as Word, (1 << count_of.min(31)) - 1];
    all.extend(addresses.into_iter().chain([count_of as Word]).flat_map(Word::to_le_bytes));
    maybe(count, all.len() as u32);
    if (most as usize) < all.len() {
        return LENGTH_WRONG;
    }
    room(to, all.len()).copy_from_slice(&all);
    0
}
/// `NtQueryInformationProcess`: ProcessBasicInformation, DebugPort and
/// Wow64Information, of the program itself.
pub extern "win64" fn ask_process(process: Word, class: u32, to: *mut u8, most: u32, count: *mut u32) -> u32 {
    if let Err(why) = is_own(process) {
        return why;
    }
    let all: Vec<Word> = match class {
        // STATUS_PENDING: it has not ended; its PEB, processors, priority, id.
        0 => alloc::vec![0x103, load::peb() as Word, (1 << process::processors().min(31)) - 1, 8, wolfos::pid() as Word, 0],
        7 | 26 => alloc::vec![0],
        _ => return INVALID_CLASS,
    };
    maybe(count, (all.len() * WORD) as u32);
    if (most as usize) < all.len() * WORD {
        return LENGTH_WRONG;
    }
    all.into_iter().enumerate().for_each(|(n, word)| put(to.cast::<Word>().wrapping_add(n), word));
    0
}
pub extern "win64" fn peb() -> Word {
    load::peb() as Word
}
/// `RtlGetNtVersionNumbers`: the build with the mark of one that was released.
pub extern "win64" fn numbers(major: *mut u32, minor: *mut u32, build: *mut u32) {
    let [a, b, c] = kernel::VERSION;
    maybe(major, a);
    maybe(minor, b);
    maybe(build, 0xf000_0000 | c);
}
pub extern "win64" fn long_paths() -> u8 {
    1
}

// Libraries.

pub extern "win64" fn load_library(_path: Word, _flags: *const u32, name: *const Text, to: *mut Word) -> u32 {
    match load::load(&string_of(name), None) {
        Ok(handle) => {
            put(to, handle);
            0
        }
        Err(_) => NO_LIBRARY,
    }
}
pub extern "win64" fn library(_path: Word, _flags: *const u32, name: *const Text, to: *mut Word) -> u32 {
    match load::handle(&string_of(name)) {
        Some(handle) => {
            put(to, handle);
            0
        }
        None => NO_LIBRARY,
    }
}
pub extern "win64" fn unload(library: Word) -> u32 {
    if load::free(library) { 0 } else { NO_LIBRARY }
}
pub extern "win64" fn function(library: Word, name: *const Text, number: u32, to: *mut Word) -> u32 {
    use wolfos_winpe::pe::Wanted;
    let text = (!name.is_null()).then(|| narrow_of(name));
    let found = load::find(library, text.as_deref().map_or(Wanted::Number(number as u16), Wanted::Name));
    put(to, found.unwrap_or(0));
    if found.is_some() { 0 } else { NOT_FOUND }
}

// Memory, as C has it.

pub extern "win64" fn zero(at: *mut u8, count: Word) {
    room(at, count as usize).fill(0);
}
pub extern "win64" fn fill(at: *mut u8, count: Word, with: u8) {
    room(at, count as usize).fill(with);
}
pub extern "win64" fn copy(to: *mut u8, from: *const u8, count: Word) {
    // SAFETY: the program's; they may lie over each other.
    unsafe { core::ptr::copy(from, to, count as usize) }
}
/// `RtlCompareMemory`: how many bytes are alike from the beginning.
pub extern "win64" fn alike(a: *const u8, b: *const u8, count: Word) -> Word {
    bytes(a, count as usize).iter().zip(bytes(b, count as usize)).take_while(|(a, b)| a == b).count() as Word
}
/// `RtlRaiseStatus`
pub extern "win64" fn raise(code: u32) {
    println!("win: the program ended: it raised {code:#x}");
    fault::fail_fast(core::ptr::null(), 0, 0);
}
