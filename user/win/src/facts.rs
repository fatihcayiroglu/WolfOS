//! What programs ask about the disk, the machine and themselves, and the small
//! rest of what the first real ones call (ADR-0573).

use alloc::{string::String, vec::Vec};

use crate::Word;
use crate::files::{self, error::*};
use crate::io::{self, answer};
use crate::kernel::thread_of;
use crate::raw::{get, maybe, put, room};
use crate::text::{give_narrow, give_wide, maybe_narrow, maybe_wide, narrow, wide};
use crate::thread::{self, set_error};
use crate::{Unread, WORD, object};
use wolfos_winpe::path;

/// The one volume there is; both drives are on it.
const VOLUME: &str = "\\\\?\\Volume{574f4c46-4f53-5753-8000-000000000001}\\";
pub const SERIAL: u32 = 0x574f_4c46;
pub const FILE_SYSTEM: &str = "WolfFS";
/// The most bytes in a name.
pub const NAME: u32 = 255;

/// `C:\` of a path, which has to be a drive's.
fn drive(path: &str) -> Result<String, u32> {
    let full = files::full(path);
    let root = path::root(&full);
    match root {
        2 | 3 if full.starts_with(['C', 'Z']) => Ok(String::from(&full[..2]) + "\\"),
        _ => Err(PATH_NOT_FOUND),
    }
}
fn say(text: &str, to: *mut u16, most: u32) -> Result<(), u32> {
    if give_wide(text, to, most as usize) < most { Ok(()) } else { Err(NAME_TOO_LONG) }
}
fn say_a(text: &str, to: *mut u8, most: u32) -> Result<(), u32> {
    if give_narrow(text, to, most as usize) < most { Ok(()) } else { Err(NAME_TOO_LONG) }
}
pub extern "win64" fn volume_path_w(of: *const u16, to: *mut u16, most: u32) -> u32 {
    answer(drive(&wide(of)).and_then(|root| say(&root, to, most)))
}
pub extern "win64" fn volume_name_w(of: *const u16, to: *mut u16, most: u32) -> u32 {
    answer(drive(&wide(of)).and_then(|_| say(VOLUME, to, most)))
}
/// `GetVolumePathNamesForVolumeNameW`: where it is to be found.
pub extern "win64" fn volume_places_w(of: *const u16, to: *mut u16, most: u32, needed: *mut u32) -> u32 {
    if !files::same_name(&wide(of), VOLUME) {
        return answer(Err(FILE_NOT_FOUND));
    }
    let all: Vec<u16> = "C:\\\0Z:\\\0".encode_utf16().collect();
    maybe(needed, all.len() as u32 + 1);
    if (most as usize) <= all.len() {
        return answer(Err(234));
    }
    crate::raw::give(to, &all);
    1
}
pub extern "win64" fn volume_first_w(to: *mut u16, most: u32) -> Word {
    match say(VOLUME, to, most) {
        Ok(()) => object::add(object::Object::new(object::Kind::Find { left: Default::default() }), false),
        Err(code) => {
            set_error(code);
            object::INVALID
        }
    }
}
pub extern "win64" fn volume_next_w(search: Word, _to: *mut u16, _most: u32) -> u32 {
    let is_one = matches!(object::get(search).as_deref().map(|o| &o.kind), Some(object::Kind::Find { .. }));
    answer(Err(if is_one { NO_MORE_FILES } else { INVALID_HANDLE }))
}
fn volume(path: Option<String>, serial: *mut u32, most: *mut u32, flags: *mut u32) -> Result<(), u32> {
    drive(&path.unwrap_or_else(files::current))?;
    maybe(serial, SERIAL);
    maybe(most, NAME);
    // Names keep their letters and are Unicode.
    maybe(flags, 2 | 4);
    Ok(())
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn volume_w(
    path: *const u16, name: *mut u16, room: u32, serial: *mut u32, most: *mut u32, flags: *mut u32, system: *mut u16, system_room: u32,
) -> u32 {
    let one = |text, to: *mut u16, room| if to.is_null() { Ok(()) } else { say(text, to, room) };
    answer(volume(maybe_wide(path), serial, most, flags).and_then(|()| one("WolfOS", name, room)).and_then(|()| one(FILE_SYSTEM, system, system_room)))
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn volume_a(
    path: *const u8, name: *mut u8, room: u32, serial: *mut u32, most: *mut u32, flags: *mut u32, system: *mut u8, system_room: u32,
) -> u32 {
    let one = |text, to: *mut u8, room| if to.is_null() { Ok(()) } else { say_a(text, to, room) };
    answer(volume(maybe_narrow(path), serial, most, flags).and_then(|()| one("WolfOS", name, room)).and_then(|()| one(FILE_SYSTEM, system, system_room)))
}
pub extern "win64" fn drives_a(most: u32, to: *mut u8) -> u32 {
    const ALL: &str = "C:\\\0Z:\\\0";
    give_narrow(ALL, to, most as usize)
}

/// `CopyFileExW`: whether only a new file is wanted is in its flags.
pub extern "win64" fn copy_ex_w(from: *const u16, to: *const u16, _tell: Word, _with: Word, _stop: *const u32, flags: u32) -> u32 {
    answer(io::copy(&wide(from), &wide(to), flags & 1 != 0))
}
/// `CopyFile2`: an HRESULT, and the flags in a record.
pub extern "win64" fn copy_two(from: *const u16, to: *const u16, how: *const [u32; 2]) -> u32 {
    let flags = if how.is_null() { 0 } else { get(how)[1] };
    io::copy(&wide(from), &wide(to), flags & 1 != 0).err().map_or(0, |code| 0x8007_0000 | code)
}

// The machine.

/// `GetComputerNameExW`: NetBIOS', DNS', the domain's, both; then the same of
/// the machine itself.
pub extern "win64" fn computer_name_ex_w(which: u32, to: *mut u16, count: *mut u32) -> u32 {
    let name = match which % 4 {
        0 => "WOLFOS",
        2 => "",
        _ => "wolfos",
    };
    if which > 7 {
        return answer(Err(INVALID_PARAMETER));
    }
    let needed = give_wide(name, to, get(count) as usize);
    let fits = needed < get(count);
    put(count, needed);
    // ERROR_MORE_DATA
    answer(if fits { Ok(()) } else { Err(234) })
}
/// `GetSystemTimeAdjustment`: a tick of 10 ms, and nobody adjusts it.
pub extern "win64" fn time_steps(by: *mut u32, every: *mut u32, off: *mut u32) -> u32 {
    put(by, 100_000);
    put(every, 100_000);
    put(off, 1);
    1
}

// What goes wrong.

static ERROR_MODE: crate::global::Global<u32> = crate::global::Global::new(0);
pub extern "win64" fn error_mode() -> u32 {
    *ERROR_MODE.get()
}
pub extern "win64" fn set_error_mode(to: u32) -> u32 {
    core::mem::replace(&mut ERROR_MODE.get(), to)
}
/// `SetThreadErrorMode`: all threads have one here.
pub extern "win64" fn set_thread_error_mode(to: u32, before: *mut u32) -> u32 {
    maybe(before, set_error_mode(to));
    1
}
/// `WerGetFlags`: nobody is sent a report.
pub extern "win64" fn report_flags(_process: Word, to: *mut u32) -> u32 {
    put(to, 0);
    0
}
/// An error as the answer itself: there is no such thing here.
pub extern "win64" fn refuse<const CODE: u32, const N: usize>(_: Unread<N>) -> u32 {
    CODE
}
/// What needs a handle of a kind nobody can have.
pub extern "win64" fn no_such_handle<const N: usize>(_: Unread<N>) -> u32 {
    answer(Err(INVALID_HANDLE))
}
pub extern "win64" fn not_there<const CODE: u32, const N: usize>(_: Unread<N>) -> u32 {
    answer(Err(CODE))
}
pub extern "win64" fn thread_times(handle: Word, _times: Unread<4>) -> u32 {
    if thread_of(handle).is_none() {
        return 0;
    }
    // How long each has run is not known.
    answer(Err(NOT_SUPPORTED))
}
pub extern "win64" fn free_and_exit(library: Word, code: u32) {
    crate::load::free(library);
    crate::kernel::exit_thread(code);
}

// What a program tells of one it will start: `STARTUPINFOEX`.

const LIST: u32 = 0x4c41_5450;
/// `InitializeProcThreadAttributeList`: its size, then what is in it.
pub extern "win64" fn attributes_new(to: *mut Word, count: u32, _flags: u32, size: *mut Word) -> u32 {
    let needed = (count as Word + 1) * 3 * WORD as Word;
    let there = get(size);
    put(size, needed);
    if to.is_null() || there < needed {
        return answer(Err(INSUFFICIENT_BUFFER));
    }
    put(to.cast(), [LIST, count]);
    1
}
/// Which handles it gets is as it is: its three. It is this one's child, and
/// what would be less protection than Windows has is refused.
pub extern "win64" fn attributes_add(list: *mut [u32; 2], _flags: u32, which: Word, _value: Word, _bytes: Word, _before: Word, _room: Word) -> u32 {
    answer(match (get(list)[0], which) {
        (LIST, 0x2_0002) => Ok(()),
        (LIST, _) => Err(NOT_SUPPORTED),
        _ => Err(INVALID_PARAMETER),
    })
}
pub extern "win64" fn attributes_end(list: *mut u32) {
    put(list, 0);
}

// Pipes by name.

fn wait_pipe(path: &str, milliseconds: u32) -> u32 {
    let Some(name) = io::pipe_name(path) else { return answer(Err(INVALID_NAME)) };
    if !object::has_pipe(name) {
        return answer(Err(FILE_NOT_FOUND));
    }
    // 0 is what who made it said, and that is 50 ms unless it said more.
    let until = thread::after(if milliseconds == 0 { 50 } else { milliseconds });
    // ERROR_SEM_TIMEOUT
    answer(thread::wait(until, || object::waiting_pipe(name).map(|_| ())).ok_or(121))
}
pub extern "win64" fn wait_pipe_w(path: *const u16, milliseconds: u32) -> u32 {
    wait_pipe(&wide(path), milliseconds)
}
pub extern "win64" fn wait_pipe_a(path: *const u8, milliseconds: u32) -> u32 {
    wait_pipe(&narrow(path), milliseconds)
}
/// `GetNamedPipeHandleState`: it waits and gives bytes.
pub extern "win64" fn pipe_mode(handle: Word, mode: *mut u32, ends: *mut u32, most: *mut u32, time: *mut u32, _user: Word, _room: u32) -> u32 {
    if !matches!(object::get(handle).as_deref().map(|o| &o.kind), Some(object::Kind::Pipe(_) | object::Kind::Outside(_))) {
        return answer(Err(INVALID_HANDLE));
    }
    maybe(mode, 0);
    maybe(ends, 1);
    maybe(most, 0);
    maybe(time, 0);
    1
}
pub extern "win64" fn set_timer_ex(handle: Word, due: *const i64, every: i32, call: Word, with: Word, _why: Word, _late: u32) -> u32 {
    crate::sync::set_timer(handle, due, every, call, with, 0)
}

// Folders of the person.

const HOME: &str = "C:\\";
fn folder(text: &str, to: *mut u16, count: *mut u32) -> u32 {
    let there = get(count);
    let needed = text.len() as u32 + 1;
    put(count, needed);
    if to.is_null() || there < needed {
        return answer(Err(INSUFFICIENT_BUFFER));
    }
    give_wide(text, to, there as usize);
    1
}
pub extern "win64" fn home_w(_token: Word, to: *mut u16, count: *mut u32) -> u32 {
    folder(HOME, to, count)
}
pub extern "win64" fn homes_w(to: *mut u16, count: *mut u32) -> u32 {
    folder(HOME, to, count)
}

// `PathCch`: paths of any length, and an HRESULT.

const BAD: u32 = 0x8007_0057;
pub extern "win64" fn path_combine(to: *mut u16, most: Word, folder: *const u16, more: *const u16, _flags: u32) -> u32 {
    let (folder, more) = (maybe_wide(folder), maybe_wide(more));
    if folder.is_none() && more.is_none() {
        return BAD;
    }
    let whole = path::joined(&folder.unwrap_or_default(), &more.unwrap_or_default());
    // STRSAFE_E_INSUFFICIENT_BUFFER
    if (give_wide(&whole, to, most as usize) as Word) < most { 0 } else { 0x8007_007a }
}
pub extern "win64" fn path_skip_root(from: *const u16, to: *mut Word) -> u32 {
    let text = wide(from);
    let head = ["\\\\?\\UNC\\", "\\\\?\\"].into_iter().find(|head| text.get(..head.len()).is_some_and(|t| t.eq_ignore_ascii_case(head)));
    let end = match head {
        Some("\\\\?\\") => 4 + path::root(&text[4..]),
        // As `\\server\share`, whose first two are not there.
        Some(head) => head.len() - 2 + path::root(&alloc::format!("\\\\{}", &text[head.len()..])),
        None => path::root(&text),
    };
    if end == 0 {
        return BAD;
    }
    let end = end + usize::from(text[end..].starts_with('\\') && !text[..end].ends_with('\\'));
    put(to, from.wrapping_add(text[..end].encode_utf16().count()) as Word);
    0
}

// Desktops and window stations: there is one of each.

const STATION: Word = 0x3c;
pub extern "win64" fn station() -> Word {
    STATION
}
/// `GetUserObjectInformationW`: its flags, 1, or its name, 2, or its kind, 3.
pub extern "win64" fn station_information(handle: Word, what: u32, to: *mut u8, most: u32, needed: *mut u32) -> u32 {
    let is_station = handle == STATION;
    let text = |text: &str| text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
    let told = match what {
        // It can be seen.
        1 => [0u32, 0, 1].into_iter().flat_map(u32::to_le_bytes).collect(),
        2 => text(if is_station { "WinSta0" } else { "Default" }),
        3 => text(if is_station { "WindowStation" } else { "Desktop" }),
        _ => return answer(Err(INVALID_PARAMETER)),
    };
    maybe(needed, told.len() as u32);
    if (most as usize) < told.len() {
        return answer(Err(INSUFFICIENT_BUFFER));
    }
    room(to, told.len()).copy_from_slice(&told);
    1
}
/// `WaitForInputIdle`: until a program we started waits for its user. When
/// that is nobody tells; it goes on once it is there or over.
pub extern "win64" fn wait_idle(handle: Word, _milliseconds: u32) -> u32 {
    if matches!(object::get(handle).as_deref().map(|o| &o.kind), Some(object::Kind::Process(_))) {
        return 0;
    }
    set_error(INVALID_HANDLE);
    u32::MAX
}
