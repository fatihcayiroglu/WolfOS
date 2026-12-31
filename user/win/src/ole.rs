//! OLE32, OLEAUT32 and IMM32 as far as programs need them that only pass by:
//! memory, numbers, texts, and dragging between their own windows. There are
//! no classes to make objects of but those of sound (ADR-0555), and it is said
//! so (ADR-0518).

use alloc::{string::String, vec::Vec};
use core::mem;

use crate::{WORD, Unread, Word};
use crate::global::Global;
use crate::message::{self, focused};
use crate::raw::{bytes, get, give, length, maybe, put};
use crate::text::wide;
use crate::window::{self, wm};
use crate::{com, dsound, kernel, memory, older, wasapi};
use wolfos_winpe::draw::Point;

use com::NO_CLASS as NOT_REGISTERED;
const BAD_CLASS_TEXT: u32 = 0x8004_01f3;
const INVALID: u32 = 0x8007_0057;
const NO_MEMORY: u32 = 0x8007_000e;

struct State {
    begun: u32,
    /// Windows that take what is dropped, and their IDropTarget.
    targets: Vec<(Word, Word)>,
    /// What is dragged here from another window of the desktop: its object, and the
    /// IDropTarget that it is over.
    guest: Option<(Word, Word)>,
    /// Another window has what was dragged out of one of ours.
    given: bool,
}
static STATE: Global<State> = Global::new(State { begun: 0, targets: Vec::new(), guest: None, given: false });

/// Call a function of an object by its number: `this` and up to five words.
macro_rules! method {
    ($object:expr, $n:literal, ($($kind:ty),*) $(, $value:expr)*) => {{
        let object: Word = $object;
        let at: Word = get(get(object as *const Word).wrapping_add($n * WORD as Word) as *const Word);
        // SAFETY: the program says that this is an object of this interface.
        let call: extern "win64" fn(Word $(, $kind)*) -> u32 = unsafe { mem::transmute(at) };
        call(object $(, $value)*)
    }};
}
/// Call a function of an object by its number, with two or three words.
pub fn call_2(object: Word, n: usize, a: Word, b: Word) -> u32 {
    let at: Word = get(get(object as *const *const Word).wrapping_add(n));
    // SAFETY: as above.
    let call: extern "win64" fn(Word, Word, Word) -> u32 = unsafe { mem::transmute(at) };
    call(object, a, b)
}
pub fn call_3(object: Word, n: usize, a: Word, b: Word, c: Word) -> u32 {
    let at: Word = get(get(object as *const *const Word).wrapping_add(n));
    // SAFETY: as above.
    let call: extern "win64" fn(Word, Word, Word, Word) -> u32 = unsafe { mem::transmute(at) };
    call(object, a, b, c)
}
pub fn add_ref(object: Word) {
    method!(object, 1, ());
}
pub fn release(object: Word) {
    method!(object, 2, ());
}

pub extern "win64" fn begin(_zero: Word) -> u32 {
    let mut state = STATE.get();
    state.begun += 1;
    // S_FALSE for the second time
    (state.begun > 1).into()
}
pub extern "win64" fn begin_ex(zero: Word, _how: u32) -> u32 {
    begin(zero)
}
pub extern "win64" fn end() {
    let mut state = STATE.get();
    state.begun = state.begun.saturating_sub(1);
}
pub extern "win64" fn take(size: Word) -> Word {
    memory::take(size as usize, 0)
}
pub extern "win64" fn give_back(at: Word) {
    memory::give(at);
}
pub extern "win64" fn resize(at: Word, size: Word) -> Word {
    if at == 0 {
        return take(size);
    }
    memory::local_realloc(at, size, 2)
}
pub extern "win64" fn create(class: *const u128, outer: Word, _context: u32, interface: *const u128, to: *mut Word) -> u32 {
    maybe(to, 0);
    if class.is_null() || interface.is_null() || to.is_null() {
        return com::POINTER;
    }
    let make = match get(class) {
        wasapi::DEVICES => wasapi::devices,
        dsound::CLASS | dsound::CLASS_8 => dsound::of_class,
        _ => return NOT_REGISTERED,
    };
    // CLASS_E_NOAGGREGATION
    if outer != 0 { 0x8004_0110 } else { make(interface, to) }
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
    out[10..].copy_from_slice(&Word::from_str_radix(parts[4], 16).ok()?.to_be_bytes()[2..]);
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
pub extern "win64" fn guid_as_text(id: *const u8, to: *mut Word) -> u32 {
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

// Dragging, within the program and between it and the desktop's other windows (ADR-0585).

const ALREADY: u32 = 0x8004_0101;
const NOT_THERE: u32 = 0x8004_0100;
pub extern "win64" fn accept(window: Word, target: Word) -> u32 {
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
pub extern "win64" fn accept_no_more(window: Word) -> u32 {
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
fn target_at(at: Point) -> Word {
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
/// The window at a place, or one it is in, that takes files by WM_DROPFILES.
fn takes_files(at: Point) -> Word {
    let mut window = window::at_point(0, at, true);
    while window != 0 && window != window::DESKTOP {
        if window::with(window, |w| w.ex & window::ws::EX_ACCEPTFILES != 0) == Some(true) {
            return window;
        }
        window = window::get_ancestor(window, 1);
    }
    0
}
const COPY: u32 = 1;
/// Something of another window of the desktop is dragged over `top`, or was let go there.
pub fn dragged(top: Word, how: wolfos::Dragged, at: Point) {
    use wolfos::Dragged::*;
    let (files, dropped) = match how {
        Over { files } => (files, false),
        Given { files } => (files, true),
        Left => return guest_leaves(),
        Ended { given } => {
            STATE.get().given = given;
            return;
        }
    };
    let (keys, place) = (keys() | 1, crate::joined(at.0 as u32, at.1 as u32));
    let guest = STATE.get().guest;
    let (object, over) = guest.unwrap_or_else(|| (older::carried(files), 0));
    let now = target_at(at);
    let mut effect = COPY;
    if now != over {
        if over != 0 {
            method!(over, 5, ());
            release(over);
        }
        if now != 0 {
            add_ref(now);
            method!(now, 3, (Word, u32, u64, *mut u32), object, keys, place, &raw mut effect);
        }
    } else if now != 0 {
        method!(now, 4, (u32, u64, *mut u32), keys, place, &raw mut effect);
    }
    STATE.get().guest = Some((object, now));
    if !dropped {
        return;
    }
    let text = window::dropped(top);
    let window = takes_files(at);
    if let Some(text) = &text
        && now == 0
        && files
        && window != 0
    {
        let list = crate::shell::list_dropped(text, window::screen_to_client(window, at));
        message::put_message(window, 0x233, list, 0);
    }
    if text.is_none() || now == 0 || effect & COPY == 0 {
        return guest_leaves();
    }
    older::carried_is(object, text);
    effect = COPY;
    // Its button is up.
    method!(now, 6, (Word, u32, u64, *mut u32), object, keys & !1, place, &raw mut effect);
    STATE.get().guest = None;
    release(now);
    release(object);
}
fn guest_leaves() {
    let Some((object, over)) = STATE.get().guest.take() else { return };
    if over != 0 {
        method!(over, 5, ());
        release(over);
    }
    release(object);
}

const DROP: u32 = 0x0004_0100;
const CANCEL: u32 = 0x0004_0101;
/// DoDragDrop: until the source says that it is dropped or not.
pub extern "win64" fn drag(data: Word, source: Word, allowed: u32, done: *mut u32) -> u32 {
    let (mut over, mut effect) = (0 as Word, 0u32);
    let window = focused();
    message::set_capture(window);
    let mut answer = 0;
    // Other windows of the desktop can have a copy.
    STATE.get().given = false;
    let shown = window::shown_in(window);
    let out = allowed & COPY != 0 && older::for_others(data).is_some_and(|(files, text)| window::drag(shown, files, &text));
    message::modal(|m| {
        let esc = m.what == wm::KEYDOWN && m.w == 0x1b;
        if !esc && !matches!(m.what, wm::MOUSEMOVE | wm::LBUTTONUP | 0x205 | wm::KEYDOWN | wm::KEYUP) && message::captured() == window {
            return true;
        }
        let (keys, at) = (keys(), crate::joined(m.at.0 as u32, m.at.1 as u32));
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
                method!(now, 3, (Word, u32, u64, *mut u32), data, keys, at, &raw mut effect);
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
            method!(over, 6, (Word, u32, u64, *mut u32), data, keys, at, &raw mut effect);
        } else if over != 0 {
            method!(over, 5, ());
            effect = 0;
        }
        false
    });
    if message::captured() == window {
        message::release_capture();
    }
    if mem::take(&mut STATE.get().given) {
        effect = COPY;
    } else if out {
        window::drag(shown, false, "");
    }
    maybe(done, if answer == DROP { effect & allowed } else { 0 });
    answer
}

// Texts that know how long they are: four bytes before the first letter.

pub extern "win64" fn text_of(from: *const u16, count: u32) -> Word {
    text_of_bytes(from.cast(), count.saturating_mul(2))
}
/// `SysAllocStringByteLen`: any bytes.
pub extern "win64" fn text_of_bytes(from: *const u8, count: u32) -> Word {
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
    to as Word
}
pub extern "win64" fn new_text(from: *const u16) -> Word {
    if from.is_null() { 0 } else { text_of(from, length(from, u32::MAX as usize) as u32) }
}
pub extern "win64" fn free_text(at: Word) {
    if at != 0 {
        memory::give(at - 8);
    }
}
pub extern "win64" fn text_bytes(at: Word) -> u32 {
    if at == 0 { 0 } else { get((at - 4) as *const u32) }
}
pub extern "win64" fn text_length(at: Word) -> u32 {
    text_bytes(at) / 2
}
pub extern "win64" fn again(at: *mut Word, from: *const u16) -> i32 {
    let new = new_text(from);
    if new == 0 && !from.is_null() {
        return 0;
    }
    free_text(get(at));
    put(at, new);
    1
}
/// VARIANT and PROPVARIANT: what kind of value, and it.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Variant {
    kind: [u16; 4],
    value: [Word; 2],
}
as_large!(Variant: 16, 24);
pub extern "win64" fn new_variant(at: *mut Variant) {
    put(at.cast::<u16>(), 0);
}
pub extern "win64" fn clear_variant(at: *mut Variant) -> u32 {
    let value = at.wrapping_byte_add(8).cast::<Word>();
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

pub extern "win64" fn no_context<const N: usize>(_: Unread<N>) -> Word {
    0
}
pub extern "win64" fn not_done<const N: usize>(_: Unread<N>) -> u32 {
    0
}
/// ImmGetCompositionString: IMM_ERROR_GENERAL
pub extern "win64" fn no_composition<const N: usize>(_: Unread<N>) -> i32 {
    -2
}
pub extern "win64" fn default_keyboard_window(_window: Word) -> Word {
    0
}

/// `VariantCopy`: what the old one owned goes, and what the new one owns is its
/// own.
pub extern "win64" fn copy_variant(to: *mut Variant, from: *const Variant) -> u32 {
    if to.cast_const() == from {
        return 0;
    }
    let mut new = get(from);
    match new.kind[0] {
        8 if new.value[0] != 0 => {
            new.value[0] = text_of_bytes(new.value[0] as *const u8, text_bytes(new.value[0]));
            if new.value[0] == 0 {
                return NO_MEMORY;
            }
        }
        9 | 13 if new.value[0] != 0 => {
            method!(new.value[0], 1, ());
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
pub extern "win64" fn clear_property(at: *mut Variant) -> u32 {
    let value = get(at.wrapping_byte_add(8).cast::<Word>());
    match get(at.cast::<u16>()) {
        // VT_LPSTR, VT_LPWSTR, VT_CLSID; VT_BLOB with its size before it
        30 | 31 | 72 => memory::give(value),
        65 => memory::give(get(at.wrapping_byte_add(8 + WORD).cast::<Word>())),
        _ => return clear_variant(at),
    }
    put(at, Variant::default());
    0
}
