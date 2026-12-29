//! OLE32, OLEAUT32 and IMM32 as far as programs need them that only pass by:
//! memory, numbers, texts, and dragging between their own windows. There are
//! no classes to make objects of, and it is said so (ADR-0518).

use alloc::{string::String, vec::Vec};
use core::mem;

use crate::global::Global;
use crate::message::{self, focused};
use crate::raw::{bytes, get, give, length, maybe, put};
use crate::text::wide;
use crate::window::{self, wm};
use crate::{kernel, memory};
use wolfos_winpe::draw::Point;

const NOT_REGISTERED: u32 = 0x8004_0154;
const BAD_CLASS_TEXT: u32 = 0x8004_01f3;
const INVALID: u32 = 0x8007_0057;
const NO_MEMORY: u32 = 0x8007_000e;

struct State {
    begun: u32,
    /// Windows that take what is dropped, and their IDropTarget.
    targets: Vec<(u64, u64)>,
}
static STATE: Global<State> = Global::new(State { begun: 0, targets: Vec::new() });

/// Call a function of an object by its number: `this` and up to five words.
macro_rules! method {
    ($object:expr, $n:literal, ($($kind:ty),*) $(, $value:expr)*) => {{
        let object: u64 = $object;
        let at: u64 = get(get(object as *const u64).wrapping_add($n * 8) as *const u64);
        // SAFETY: the program says that this is an object of this interface.
        let call: extern "win64" fn(u64 $(, $kind)*) -> u32 = unsafe { mem::transmute(at) };
        call(object $(, $value)*)
    }};
}
pub fn add_ref(object: u64) {
    method!(object, 1, ());
}
pub fn release(object: u64) {
    method!(object, 2, ());
}

pub extern "win64" fn begin(_zero: u64) -> u32 {
    let mut state = STATE.get();
    state.begun += 1;
    // S_FALSE for the second time
    (state.begun > 1).into()
}
pub extern "win64" fn begin_ex(zero: u64, _how: u32) -> u32 {
    begin(zero)
}
pub extern "win64" fn end() {
    let mut state = STATE.get();
    state.begun = state.begun.saturating_sub(1);
}
pub extern "win64" fn take(size: u64) -> u64 {
    memory::take(size as usize, 0)
}
pub extern "win64" fn give_back(at: u64) {
    memory::give(at);
}
pub extern "win64" fn resize(at: u64, size: u64) -> u64 {
    if at == 0 {
        return take(size);
    }
    memory::local_realloc(at, size, 2)
}
pub extern "win64" fn create(_class: u64, _outer: u64, _context: u32, _interface: u64, to: *mut u64) -> u32 {
    maybe(to, 0);
    NOT_REGISTERED
}
pub extern "win64" fn class_of_name(_name: *const u16, to: *mut [u32; 4]) -> u32 {
    put(to, [0; 4]);
    BAD_CLASS_TEXT
}

// Numbers of 128 bits.

fn guid(text: &str) -> Option<[u8; 16]> {
    let inner = text.strip_prefix('{')?.strip_suffix('}')?;
    let parts: Vec<&str> = inner.split('-').collect();
    if !parts.iter().map(|p| p.len()).eq([8, 4, 4, 4, 12]) || !inner.bytes().all(|b| b == b'-' || b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0; 16];
    out[..4].copy_from_slice(&u32::from_str_radix(parts[0], 16).ok()?.to_le_bytes());
    out[4..6].copy_from_slice(&u16::from_str_radix(parts[1], 16).ok()?.to_le_bytes());
    out[6..8].copy_from_slice(&u16::from_str_radix(parts[2], 16).ok()?.to_le_bytes());
    out[8..10].copy_from_slice(&u16::from_str_radix(parts[3], 16).ok()?.to_be_bytes());
    out[10..].copy_from_slice(&u64::from_str_radix(parts[4], 16).ok()?.to_be_bytes()[2..]);
    Some(out)
}
fn guid_text(id: &[u8]) -> String {
    let mut out = String::from("{");
    for (n, at) in [3, 2, 1, 0, 5, 4, 7, 6, 8, 9, 10, 11, 12, 13, 14, 15].into_iter().enumerate() {
        if matches!(n, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        out += &alloc::format!("{:02X}", id[at]);
    }
    out + "}"
}
pub extern "win64" fn guid_from_text(text: *const u16, to: *mut [u8; 16]) -> u32 {
    let found = if text.is_null() { Some([0; 16]) } else { guid(&wide(text)) };
    put(to, found.unwrap_or_default());
    if found.is_some() { 0 } else { BAD_CLASS_TEXT }
}
pub extern "win64" fn guid_to_text(id: *const u8, to: *mut u16, room: i32) -> i32 {
    if room < 39 {
        return 0;
    }
    give(to, &guid_text(bytes(id, 16)).encode_utf16().collect::<Vec<_>>());
    39
}
pub extern "win64" fn guid_as_text(id: *const u8, to: *mut u64) -> u32 {
    let at = take(78);
    put(to, at);
    if at == 0 {
        return NO_MEMORY;
    }
    guid_to_text(id, at as *mut u16, 39);
    0
}
pub extern "win64" fn new_guid(to: *mut u8) -> u32 {
    if kernel::random_bytes(to, 16) == 0 {
        return 0x8000_ffff;
    }
    // Made by chance, says RFC 9562.
    let id = crate::raw::room(to, 16);
    id[7] = id[7] & 0x0f | 0x40;
    id[8] = id[8] & 0x3f | 0x80;
    0
}

// Dragging. What comes from WolfOS' other windows does not come here.

const ALREADY: u32 = 0x8004_0101;
const NOT_THERE: u32 = 0x8004_0100;
pub extern "win64" fn accept(window: u64, target: u64) -> u32 {
    if window::is_window(window) == 0 {
        return 0x8004_0102;
    }
    if target == 0 {
        return INVALID;
    }
    if STATE.get().targets.iter().any(|t| t.0 == window) {
        return ALREADY;
    }
    add_ref(target);
    STATE.get().targets.push((window, target));
    0
}
pub extern "win64" fn accept_no_more(window: u64) -> u32 {
    let found = {
        let mut state = STATE.get();
        state.targets.iter().position(|t| t.0 == window).map(|n| state.targets.swap_remove(n).1)
    };
    found.map_or(NOT_THERE, |target| {
        release(target);
        0
    })
}
/// The window under the pointer or one it is in that takes things.
fn target_at(at: Point) -> u64 {
    let mut window = window::at_point(0, at, true);
    while window != 0 {
        if let Some(target) = STATE.get().targets.iter().find(|t| t.0 == window) {
            return target.1;
        }
        window = window::get_ancestor(window, 1);
        if window == window::DESKTOP {
            break;
        }
    }
    0
}
fn keys() -> u32 {
    // MK_LBUTTON 1, MK_RBUTTON 2, MK_SHIFT 4, MK_CONTROL 8, MK_MBUTTON 16, MK_ALT 32
    [(1, 1), (2, 2), (0x10, 4), (0x11, 8), (4, 16), (0x12, 32)].into_iter().filter(|(key, _)| message::key_state(*key) < 0).map(|(_, bit)| bit).sum()
}
const DROP: u32 = 0x0004_0100;
const CANCEL: u32 = 0x0004_0101;
/// DoDragDrop: until the source says that it is dropped or not.
pub extern "win64" fn drag(data: u64, source: u64, allowed: u32, done: *mut u32) -> u32 {
    let (mut over, mut effect) = (0u64, 0u32);
    let window = focused();
    message::set_capture(window);
    let mut answer = 0;
    message::modal(|m| {
        let esc = m.what == wm::KEYDOWN && m.w == 0x1b;
        if !esc && !matches!(m.what, wm::MOUSEMOVE | wm::LBUTTONUP | 0x205 | wm::KEYDOWN | wm::KEYUP) && message::captured() == window {
            return true;
        }
        let (keys, at) = (keys(), (m.at.0 as u32 as u64) | (m.at.1 as u32 as u64) << 32);
        answer = method!(source, 3, (u32, u32), esc.into(), keys);
        if message::captured() != window && answer == 0 {
            answer = CANCEL;
        }
        let now = target_at(m.at);
        if now != over {
            if over != 0 {
                method!(over, 5, ());
            }
            (over, effect) = (now, allowed);
            if now != 0 {
                method!(now, 3, (u64, u32, u64, *mut u32), data, keys, at, &raw mut effect);
            }
        } else if now != 0 && answer == 0 {
            effect = allowed;
            method!(now, 4, (u32, u64, *mut u32), keys, at, &raw mut effect);
        }
        if over == 0 {
            effect = 0;
        }
        effect &= allowed | 0x8000_0000;
        if answer == 0 {
            // GiveFeedback; WolfOS' pointer stays as it is.
            method!(source, 4, (u32), effect);
            return true;
        }
        if answer == DROP && over != 0 && effect & 7 != 0 {
            effect = allowed;
            method!(over, 6, (u64, u32, u64, *mut u32), data, keys, at, &raw mut effect);
        } else if over != 0 {
            method!(over, 5, ());
            effect = 0;
        }
        false
    });
    if message::captured() == window {
        message::release_capture();
    }
    maybe(done, if answer == DROP { effect & allowed } else { 0 });
    answer
}

// Texts that know how long they are: four bytes before the first letter.

pub extern "win64" fn text_of(from: *const u16, count: u32) -> u64 {
    text_of_bytes(from.cast(), count.saturating_mul(2))
}
/// `SysAllocStringByteLen`: any bytes.
pub extern "win64" fn text_of_bytes(from: *const u8, count: u32) -> u64 {
    let size = count as usize;
    let at = memory::take(size + 10, 0);
    if at == 0 {
        return 0;
    }
    // Kept where eight bytes begin.
    put((at + 4) as *mut u32, size as u32);
    let to = (at + 8) as *mut u8;
    if !from.is_null() {
        crate::raw::room(to, size).copy_from_slice(crate::raw::bytes(from, size));
    }
    put(to.wrapping_add(size).cast(), [0u8; 2]);
    to as u64
}
pub extern "win64" fn new_text(from: *const u16) -> u64 {
    if from.is_null() { 0 } else { text_of(from, length(from, u32::MAX as usize) as u32) }
}
pub extern "win64" fn free_text(at: u64) {
    if at != 0 {
        memory::give(at - 8);
    }
}
pub extern "win64" fn text_bytes(at: u64) -> u32 {
    if at == 0 { 0 } else { get((at - 4) as *const u32) }
}
pub extern "win64" fn text_length(at: u64) -> u32 {
    text_bytes(at) / 2
}
pub extern "win64" fn again(at: *mut u64, from: *const u16) -> i32 {
    let new = new_text(from);
    if new == 0 && !from.is_null() {
        return 0;
    }
    free_text(get(at));
    put(at, new);
    1
}
pub extern "win64" fn new_variant(at: *mut [u64; 3]) {
    put(at.cast::<u16>(), 0);
}
pub extern "win64" fn clear_variant(at: *mut [u64; 3]) -> u32 {
    let value = at.wrapping_byte_add(8).cast::<u64>();
    match get(at.cast::<u16>()) {
        // VT_BSTR, VT_DISPATCH, VT_UNKNOWN
        8 => free_text(get(value)),
        9 | 13 if get(value) != 0 => release(get(value)),
        ..=25 | 0x4000..=0x5fff => {}
        // Arrays are not made here.
        _ => return 0x8002_0008,
    }
    put(at.cast::<u16>(), 0);
    0
}

// Writing by several keys: WolfOS' own keyboard is one key for one letter, so
// no window has a context for it.

pub extern "win64" fn no_context(_window: u64) -> u64 {
    0
}
pub extern "win64" fn not_done() -> u32 {
    0
}
/// ImmGetCompositionString: IMM_ERROR_GENERAL
pub extern "win64" fn no_composition() -> i32 {
    -2
}
pub extern "win64" fn default_keyboard_window(_window: u64) -> u64 {
    0
}

/// `VariantCopy`: what the old one owned goes, and what the new one owns is its
/// own.
pub extern "win64" fn copy_variant(to: *mut [u64; 3], from: *const [u64; 3]) -> u32 {
    if to.cast_const() == from {
        return 0;
    }
    let mut new = get(from);
    match new[0] as u16 {
        8 if new[1] != 0 => {
            new[1] = text_of_bytes(new[1] as *const u8, text_bytes(new[1]));
            if new[1] == 0 {
                return NO_MEMORY;
            }
        }
        9 | 13 if new[1] != 0 => {
            method!(new[1], 1, ());
        }
        ..=25 | 0x4000..=0x5fff => {}
        _ => return 0x8002_0008,
    }
    let answer = clear_variant(to);
    if answer == 0 {
        put(to, new);
    }
    answer
}
/// PropVariantClear: the kinds that own something.
pub extern "win64" fn clear_property(at: *mut [u64; 3]) -> u32 {
    let value = get(at.wrapping_byte_add(8).cast::<u64>());
    match get(at.cast::<u16>()) {
        // VT_LPSTR, VT_LPWSTR, VT_CLSID; VT_BLOB with its size before it
        30 | 31 | 72 => memory::give(value),
        65 => memory::give(get(at.wrapping_byte_add(16).cast::<u64>())),
        _ => return clear_variant(at),
    }
    put(at, [0; 3]);
    0
}
