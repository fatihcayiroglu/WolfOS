//! Devices as programs ask for them (ADR-0523): the one screen, and what WolfOS
//! gives programs none of. Whoever asks is told so, never that it worked.

use crate::{Unread, Word};
use crate::files::error::{INVALID_PARAMETER, NOT_SUPPORTED};
use crate::raw::{get, maybe, put, room};
use crate::thread::{self, set_error};
use crate::{gdi, message, text};

/// No, for `why`.
fn no(why: u32) -> u32 {
    set_error(why);
    0
}

// SETUPAPI and its configuration manager: a list with nothing in it.

/// ERROR_NO_MORE_ITEMS
const NO_MORE: u32 = 259;
/// The one empty list.
const LIST: Word = 0x5e70;
pub extern "win64" fn list<const N: usize>(_: Unread<N>) -> Word {
    LIST
}
pub extern "win64" fn nothing_in_it<const N: usize>(_: Unread<N>) -> u32 {
    no(NO_MORE)
}
pub extern "win64" fn let_list_go(list: Word) -> u32 {
    // ERROR_INVALID_HANDLE
    if list == LIST { 1 } else { no(6) }
}
/// CR_NO_SUCH_DEVNODE
pub extern "win64" fn no_such_node(to: *mut u32, _: Unread<2>) -> u32 {
    maybe(to, 0);
    13
}
/// CR_INVALID_DEVNODE: no program has one to ask about.
pub extern "win64" fn no_node<const N: usize>(_: Unread<N>) -> u32 {
    5
}

// The screen.

/// `EnumDisplayDevicesW`: the adapter, and with its name the screen on it.
pub extern "win64" fn screens(of: *const u16, n: u32, to: *mut u8, _flags: u32) -> u32 {
    let adapter = of.is_null();
    // DISPLAY_DEVICEW: its size, a name, what it is, how it is, and two more names.
    const SIZE: usize = 840;
    if n != 0 || !adapter && text::wide(of) != "\\\\.\\DISPLAY1" || (get(to.cast::<u32>()) as usize) < SIZE {
        return 0;
    }
    let all = room(to, SIZE);
    all[4..].fill(0);
    let (name, what, how) = if adapter { ("\\\\.\\DISPLAY1", "WolfDisplay", 5u32) } else { ("\\\\.\\DISPLAY1\\Monitor0", "WolfOS screen", 3) };
    text::give_wide(name, to.wrapping_add(4).cast(), 32);
    text::give_wide(what, to.wrapping_add(68).cast(), 128);
    put(to.wrapping_add(324).cast(), how);
    1
}
/// `ChangeDisplaySettingsExW`: the person sets how the screen is, so what a
/// program may set is what is there.
pub extern "win64" fn set_screen(_device: Word, mode: *const u8, _window: Word, _flags: u32, _with: Word) -> i32 {
    if mode.is_null() {
        return 0;
    }
    let number = |at: usize| get(mode.wrapping_add(at).cast::<u32>());
    let fields = number(72);
    let screen = gdi::screen();
    let same = |field: u32, at: usize, is: u32| fields & field == 0 || number(at) == is;
    let fine = same(0x4_0000, 168, 32) && same(0x8_0000, 172, screen.0 as u32) && same(0x10_0000, 176, screen.1 as u32) && same(0x40_0000, 184, 60);
    // DISP_CHANGE_BADMODE
    if fine { 0 } else { -2 }
}
/// No tables of brightness for a program.
pub extern "win64" fn no_ramp(_dc: Word, _to: Word) -> u32 {
    no(NOT_SUPPORTED)
}
/// `GetICMProfileW`: its colours are not described.
pub extern "win64" fn no_profile(_dc: Word, _count: Word, _to: Word) -> u32 {
    no(NOT_SUPPORTED)
}
/// OpenGL's formats of pixels: there is no OpenGL.
pub extern "win64" fn no_format<const N: usize>(_: Unread<N>) -> u32 {
    no(NOT_SUPPORTED)
}

// Input.

/// `GetRawInputDeviceList`: none that gives raw input.
pub extern "win64" fn raw_devices(_to: Word, count: *mut u32, _size: u32) -> u32 {
    put(count, 0);
    0
}
pub extern "win64" fn no_raw<const N: usize>(_: Unread<N>) -> u32 {
    no(INVALID_PARAMETER);
    u32::MAX
}
pub extern "win64" fn no_raw_input(_devices: Word, _count: u32, _size: u32) -> u32 {
    no(NOT_SUPPORTED)
}
pub extern "win64" fn message_extra() -> Word {
    0
}
/// `AttachThreadInput`: threads of one program have one input anyway.
pub extern "win64" fn join_input(one: u32, other: u32, _join: u32) -> u32 {
    if one != other && thread::exists(one) && thread::exists(other) { 1 } else { no(INVALID_PARAMETER) }
}
/// `RegisterDeviceNotificationW`: no program is told of devices.
pub extern "win64" fn no_news(_window: Word, _what: Word, _flags: u32) -> Word {
    no(NOT_SUPPORTED).into()
}
pub extern "win64" fn no_such_news(_news: Word) -> u32 {
    // ERROR_INVALID_HANDLE
    no(6)
}

// Windows and power.

/// `SetLayeredWindowAttributes`: windows are opaque.
pub extern "win64" fn see_through(_window: Word, _key: u32, alpha: u8, what: u32) -> u32 {
    // LWA_ALPHA alone, and all of it
    if what == 2 && alpha == 255 { 1 } else { no(NOT_SUPPORTED) }
}
/// `FlashWindowEx` says whether the window was active. Nothing flashes here: the
/// function has no way to say so.
pub extern "win64" fn flash(what: *const [Word; 4]) -> u32 {
    (get(what)[1] == message::active()).into()
}
/// `GetSystemPowerStatus`: all of it is unknown.
pub extern "win64" fn power(to: *mut [u8; 12]) -> u32 {
    put(to, [255, 255, 255, 0, 255, 255, 255, 255, 255, 255, 255, 255]);
    1
}
/// `SetThreadExecutionState`: a program cannot keep the machine awake.
pub extern "win64" fn no_waking(_state: u32) -> u32 {
    0
}
/// `AttachConsole`: no other program's.
pub extern "win64" fn no_console(_process: u32) -> u32 {
    // ERROR_INVALID_HANDLE
    no(6)
}
