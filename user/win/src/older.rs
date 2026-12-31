//! What programs made with MFC ask for besides (ADR-0576): the clipboard as an
//! object, values of one kind as another, digests, and many small things.

use alloc::{collections::BTreeMap, format, string::String, vec::Vec};
use core::cell::RefCell;

use crate::com::{self, INVALID, OK, POINTER};
use crate::files::error::*;
use crate::global::Global;
use crate::raw::{bytes, get, give, maybe, put, room};
use crate::text::{self, give_wide, narrow, wide};
use crate::thread::set_error;
use crate::{Long, Unread, Word, gdi, memory, message, ole, profile, registry, shell, time, user, window};
use wolfos_winpe::digest::{Digest, Kind};
use wolfos_winpe::draw::{Place, Point};
use wolfos_winpe::words::{self, Style};

const NOT_MADE: u32 = 0x8000_4001;

// KERNEL32.

pub extern "win64" fn atom_name_w(atom: u16, to: *mut u16, most: i32) -> u32 {
    window::format_name_w(atom.into(), to, most) as u32
}
pub extern "win64" fn find_atom_w(name: *const u16) -> u16 {
    if name as Word >> 16 == 0 { name as u16 } else { window::all().known_atom(&wide(name)).unwrap_or(0) }
}
/// A handle of memory is where it is.
pub extern "win64" fn same_handle(at: Word) -> Word {
    at
}
/// `GlobalFlags`: nothing is locked or discarded; GMEM_INVALID_HANDLE.
pub extern "win64" fn memory_flags(at: Word) -> u32 {
    if at == 0 { 0x8000 } else { 0 }
}
/// `HeapQueryInformation`: the one heap there is keeps small pieces together (2).
pub extern "win64" fn heap_information(_heap: Word, what: u32, to: *mut u32, most: Word, size: *mut Word) -> u32 {
    if what != 0 {
        set_error(INVALID_PARAMETER);
        return 0;
    }
    maybe(size, 4);
    if most < 4 {
        set_error(INSUFFICIENT_BUFFER);
        return 0;
    }
    put(to, 2);
    1
}
pub extern "win64" fn old_int_w(section: *const u16, key: *const u16, or: i32) -> u32 {
    let file: Vec<u16> = "win.ini\0".encode_utf16().collect();
    profile::int_w(section, key, or, file.as_ptr())
}

/// Activation contexts say which version of a library a program means. There is
/// one of each here, the newest: a context can be made and entered, and has
/// nothing to say.
const CONTEXT: Word = 0x4143_0000;
pub extern "win64" fn new_context(_from: Word) -> Word {
    CONTEXT
}
pub extern "win64" fn enter_context(_context: Word, cookie: *mut Word) -> u32 {
    put(cookie, 1);
    1
}
/// `QueryActCtxW`: which context it is, and that nothing is special about it. A
/// program built with MFC asks before it makes its first window.
pub extern "win64" fn about_context(_flags: u32, _context: Word, _inside: Word, class: u32, to: *mut Word, size: Word, wrote: *mut Word) -> u32 {
    const BASIC: Word = 2 * crate::WORD as Word;
    if class != 1 {
        set_error(INVALID_PARAMETER);
        return 0;
    }
    if !wrote.is_null() {
        put(wrote, BASIC);
    }
    if to.is_null() || size < BASIC {
        set_error(122);
        return 0;
    }
    put(to, CONTEXT);
    put(to.wrapping_add(1), 0);
    1
}
/// ERROR_SXS_KEY_NOT_FOUND
pub extern "win64" fn no_such_context<const N: usize>(_: Unread<N>) -> u32 {
    set_error(14007);
    0
}

pub extern "win64" fn expand_a(from: *const u8, to: *mut u8, most: u32) -> u32 {
    let text = crate::kernel::expand(&narrow(from));
    text::give_narrow(&text, to, most as usize);
    text.len() as u32 + 1
}
/// `GetSystemWow64Directory`: 32-bit programs have no folder of their own.
pub extern "win64" fn no_short_folder(_to: Word, _most: u32) -> u32 {
    set_error(120);
    0
}
pub extern "win64" fn number_format_w(_language: u32, _flags: u32, value: *const u16, how: *const u8, to: *mut u16, most: i32) -> i32 {
    // NUMBERFMT: digits, a zero before the point, the group, the marks, negatives.
    let text_at = |at: usize| wide(get(how.wrapping_add(at).cast::<*const u16>()));
    let number = |at: usize| get(how.wrapping_add(at).cast::<u32>());
    const MARKS: usize = if crate::WORD == 8 { 16 } else { 12 };
    let (point, between);
    let style = if how.is_null() {
        Style { digits: 2, leading: true, group: 3, point: ".", between: ",", negative: 1 }
    } else {
        (point, between) = (text_at(MARKS), text_at(MARKS + crate::WORD));
        Style { digits: number(0) as usize, leading: number(4) != 0, group: number(8) as usize, point: &point, between: &between, negative: number(MARKS + 2 * crate::WORD) }
    };
    let Some(out) = Some(&style).filter(|s| s.digits <= 9 && s.group <= 9).and_then(|style| words::grouped(&wide(value), style)) else {
        set_error(INVALID_PARAMETER);
        return 0;
    };
    let count = out.encode_utf16().count() as i32 + 1;
    if most == 0 {
        return count;
    }
    if most < count {
        set_error(INSUFFICIENT_BUFFER);
        return 0;
    }
    give_wide(&out, to, most as usize);
    count
}

// USER32.

/// `GrayString`: as a button says that it cannot be used.
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn grey_text_w(dc: Word, _brush: Word, call: Word, data: Word, count: i32, x: i32, y: i32, _width: i32, _height: i32) -> u32 {
    let grey = gdi::set_text_colour(dc, gdi::SYSTEM[17]);
    let done = if call == 0 {
        let units = if count == 0 { text::units(data as *const u16) } else { gdi::units_of(data as *const u16, count) };
        gdi::write_text(dc, x, y, &units).into()
    } else {
        // SAFETY: the program says that this function draws the text at (0, 0).
        let call: extern "win64" fn(Word, Word, i32) -> u32 = unsafe { core::mem::transmute(call) };
        let mut old = (0, 0);
        gdi::move_view_origin(dc, x, y, &mut old);
        let done = call(dc, data, count);
        gdi::set_view_origin(dc, old.0, old.1, core::ptr::null_mut());
        done
    };
    gdi::set_text_colour(dc, grey);
    done
}
/// `GetThreadDesktop`: there is one.
pub extern "win64" fn desktop_of(_thread: u32) -> Word {
    crate::facts::station()
}
pub extern "win64" fn mark_size() -> u32 {
    15 | 15 << 16
}

// ADVAPI32: the values without a name.

pub extern "win64" fn unnamed_value_w(key: Word, more: *const u16, to: *mut u16, size: *mut u32) -> u32 {
    registry::at_once_w(key, more, core::ptr::null(), core::ptr::null_mut(), to.cast(), size)
}
pub extern "win64" fn set_unnamed_value_w(key: Word, more: *const u16, kind: u32, text: *const u16, _size: u32) -> u32 {
    // REG_SZ is the only kind it takes.
    if kind != 1 {
        return INVALID_PARAMETER;
    }
    registry::set_at_once_w(key, more, core::ptr::null(), kind, text.cast(), text::units(text).len() as u32 * 2 + 2)
}

// SHELL32 and SHLWAPI.

pub extern "win64" fn one_icon_w(_program: Word, path: *const u16, n: u32) -> Word {
    if n == u32::MAX {
        return shell::extract_icons_w(path, -1, core::ptr::null_mut(), core::ptr::null_mut(), 0) as Word;
    }
    let mut icon = 0;
    shell::extract_icons_w(path, n as i32, &mut icon, core::ptr::null_mut(), 1);
    icon
}
/// `SHParseDisplayName` and what makes items out of names: the desktop has no
/// items as Windows' shell has them.
pub extern "win64" fn no_list(_name: Word, _with: Word, to: *mut Word, _ask: u32, _attributes: Word) -> u32 {
    maybe(to, 0);
    0x8007_0002
}
pub extern "win64" fn no_shell_item(_parent: Word, _folder: Word, _item: Word, to: *mut Word) -> u32 {
    maybe(to, 0);
    NOT_MADE
}
pub extern "win64" fn no_store(_name: Word, _with: Word, _flags: u32, _kind: Word, to: *mut Word) -> u32 {
    maybe(to, 0);
    NOT_MADE
}

pub extern "win64" fn compare_logical_w(a: *const u16, b: *const u16) -> i32 {
    words::logical(&wide(a), &wide(b)) as i32
}
/// GCT_: long names 1, short names 2, wild 4, between folders 8.
pub extern "win64" fn letter_kind_w(ch: u16) -> u32 {
    match char::from_u32(ch.into()) {
        Some('\\' | '/' | ':') => 8,
        Some('*' | '?') => 4,
        Some('"' | '<' | '>' | '|' | '\0'..='\x1f') => 0,
        Some(' ' | '+' | ',' | ';' | '=' | '[' | ']') => 1,
        _ => 3,
    }
}
pub extern "win64" fn path_of_url_w(url: *const u16, to: *mut u16, most: *mut u32, _flags: u32) -> u32 {
    let Some(path) = words::path_of_url(&wide(url)) else { return INVALID };
    let units: Vec<u16> = path.encode_utf16().collect();
    let count = get(most) as usize;
    put(most, units.len() as u32 + u32::from(count <= units.len()));
    if count <= units.len() {
        return POINTER;
    }
    give(to, &units);
    OK
}
/// `UrlIs`: an address 0, one that is no path 1, one of a file 3, a folder 4.
pub extern "win64" fn url_is_w(url: *const u16, what: u32) -> u32 {
    let text = wide(url);
    let scheme = text.split_once(':').map(|(kind, _)| kind.to_ascii_lowercase()).filter(|kind| kind.len() > 1 && kind.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b)));
    let Some(scheme) = scheme else { return 0 };
    match what {
        0 => true,
        1 => matches!(&scheme[..], "mailto" | "javascript" | "about" | "data" | "news"),
        3 => scheme == "file",
        4 => text.ends_with('/'),
        _ => false,
    }.into()
}
/// `PathCompactPath`: as much of a path as is seen in so many pixels.
pub extern "win64" fn compact_pixels_w(dc: Word, path: *mut u16, width: u32) -> u32 {
    let own = if dc == 0 { user_dc() } else { dc };
    let whole = wide(path);
    let fits = |text: &str| gdi::extent(own, &text.encode_utf16().collect::<Vec<_>>()).0 <= width as i32;
    let mut out = whole.clone();
    let mut most = whole.encode_utf16().count();
    while most > 4 && !fits(&out) {
        most -= 1;
        out = wolfos_winpe::path::compact(&whole, most);
    }
    if dc == 0 {
        gdi::end_dc(own);
    }
    give(path, &out.encode_utf16().collect::<Vec<_>>());
    1
}
fn user_dc() -> Word {
    gdi::compatible_dc(0)
}
/// `ParseURL`: PARSEDURL has where the scheme and the rest are, and the
/// scheme's number.
pub extern "win64" fn parse_url_w(url: *const u16, to: *mut u8) -> u32 {
    let text = wide(url);
    let Some(n) = text.find(':').filter(|&n| n > 1) else { return 0x8004_1001 };
    let kind = match text[..n].to_ascii_lowercase().as_str() {
        "ftp" => 1,
        "http" => 2,
        "mailto" => 4,
        "file" => 9,
        "https" => 11,
        "res" => 18,
        _ => 0u32,
    };
    // The head is letters of one unit each.
    let rest = url.wrapping_add(n + 1);
    let word = crate::WORD;
    put(to.wrapping_add(word).cast(), url);
    put(to.wrapping_add(2 * word).cast(), n as u32);
    put(to.wrapping_add(3 * word).cast(), rest);
    put(to.wrapping_add(4 * word).cast(), text::units(rest).len() as u32);
    put(to.wrapping_add(4 * word + 4).cast(), kind);
    OK
}

// COMCTL32.

/// IMAGELISTDRAWPARAMS
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Drawn {
    size: u32,
    list: Word,
    n: i32,
    dc: Word,
    place: [i32; 4],
    part: [i32; 2],
    back: u32,
    front: u32,
    style: u32,
}
pub extern "win64" fn list_draw_indirect(from: *const Drawn) -> u32 {
    let d = get(from);
    crate::common::list_draw_ex(d.list, d.n, d.dc, d.place[0], d.place[1], d.place[2], d.place[3], d.back, d.front, d.style)
}

// OLE32.

pub extern "win64" fn no_error_object(to: *mut Word) -> u32 {
    maybe(to, 0);
    NOT_MADE
}
/// OLEUI_CANCEL
pub extern "win64" fn no_box(_from: Word) -> u32 {
    2
}
pub extern "win64" fn no_marshaler(_outer: Word, to: *mut Word) -> u32 {
    maybe(to, 0);
    NOT_MADE
}
/// `CoGetObject`: MK_E_SYNTAX, no name means an object.
pub extern "win64" fn no_object_named(_name: Word, _with: Word, _kind: Word, to: *mut Word) -> u32 {
    maybe(to, 0);
    0x8004_01e4
}
pub extern "win64" fn no_type_library(_name: Word, to: *mut Word) -> u32 {
    maybe(to, 0);
    0x8002_9c4a
}
/// TYPE_E_LIBNOTREGISTERED: nothing writes one down in the registry.
pub extern "win64" fn no_known_types(_class: Word, _major: u16, _minor: u16, _language: u32, to: *mut Word) -> u32 {
    maybe(to, 0);
    0x8002_801d
}
pub extern "win64" fn forget_types(_class: Word, _major: u16, _minor: u16, _language: u32, _kind: u32) -> u32 {
    0x8002_801d
}
/// `RegisterTypeLib`: of a library, that nobody could have got.
pub extern "win64" fn know_types(_library: Word, _path: Word, _help: Word) -> u32 {
    0x8007_0057
}
/// `VarUI4FromStr`: in tens, or in sixteens after `&H` or `0x`.
pub extern "win64" fn number_of_text(from: *const u16, _language: u32, _flags: u32, to: *mut u32) -> u32 {
    let text = wide(from).trim().to_ascii_lowercase();
    let read = match text.strip_prefix("&h").or(text.strip_prefix("0x")) {
        Some(digits) => u64::from_str_radix(digits, 16),
        None => text.parse(),
    };
    let Ok(number) = read else { return MISMATCH };
    let Ok(number) = u32::try_from(number) else { return TOO_LARGE };
    put(to, number);
    OK
}
struct Kept {
    /// The program's filter for calls from outside, of which there are none.
    filter: Word,
    error: Word,
    /// What the program put on the clipboard itself, and when.
    clip: (Word, u32),
}
static KEPT: Global<Kept> = Global::new(Kept { filter: 0, error: 0, clip: (0, 0) });

fn swap(which: fn(&mut Kept) -> &mut Word, new: Word) -> Word {
    if new != 0 {
        ole::add_ref(new);
    }
    core::mem::replace(which(&mut KEPT.get()), new)
}
pub extern "win64" fn message_filter(new: Word, old: *mut Word) -> u32 {
    let was = swap(|k| &mut k.filter, new);
    if !old.is_null() {
        put(old, was);
    } else if was != 0 {
        ole::release(was);
    }
    OK
}
pub extern "win64" fn set_error_object(_zero: u32, new: Word) -> u32 {
    let was = swap(|k| &mut k.error, new);
    if was != 0 {
        ole::release(was);
    }
    OK
}
/// `GetErrorInfo`: once, then S_FALSE.
pub extern "win64" fn error_object(_zero: u32, to: *mut Word) -> u32 {
    let was = swap(|k| &mut k.error, 0);
    put(to, was);
    (was == 0).into()
}
pub extern "win64" fn hold_outside(object: Word, hold: u32, _last: u32) -> u32 {
    if hold != 0 { ole::add_ref(object) } else { ole::release(object) }
    OK
}
fn copy_of(at: Word) -> Word {
    let size = memory::local_size(at) as usize;
    let new = memory::take(size, 0);
    if new != 0 {
        room(new as *mut u8, size).copy_from_slice(bytes(at as *const u8, size));
    }
    new
}
pub extern "win64" fn duplicate(at: Word, kind: u16, _flags: u32) -> Word {
    match kind {
        // CF_BITMAP
        2 => gdi::bitmap_copy(at).map_or(0, |(picture, mono)| gdi::new_bitmap(picture, mono)),
        _ if at == 0 => 0,
        _ => copy_of(at),
    }
}

/// FORMATETC: the kind, the machine, which look, which part, and how it is
/// given: memory 1, a bitmap 16.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Format {
    kind: u16,
    device: Word,
    look: u32,
    part: i32,
    how: u32,
}
as_large!(Format: 20, 32);
/// STGMEDIUM
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Medium {
    how: u32,
    at: Word,
    holder: Word,
}
as_large!(Medium: 12, 24);
fn how(kind: u32) -> u32 {
    if kind == 2 { 16 } else { 1 }
}
fn with_clipboard<R>(or: R, f: impl FnOnce() -> R) -> R {
    let mine = user::clipboard_opener();
    if user::open_clipboard(mine.unwrap_or(0)) == 0 {
        return or;
    }
    let answer = f();
    if mine.is_none() {
        user::close_clipboard();
    }
    answer
}

/// IDataObject over the clipboard.
struct Clip;
impl com::Class for Clip {
    const NAMES: &'static [u128] = &[com::guid(0x10e, 0, 0, 0xc000_0000_0000_0046)];
}
/// DV_E_FORMATETC, OLE_E_ADVISENOTSUPPORTED
const NO_FORMAT: u32 = 0x8004_0064;
const NO_ADVICE: u32 = 0x8004_0003;
extern "win64" fn clip_get(_this: Word, format: *const Format, to: *mut Medium) -> u32 {
    let f = get(format);
    put(to, Medium::default());
    if f.how & how(f.kind.into()) == 0 || user::has_format(f.kind.into()) == 0 {
        return NO_FORMAT;
    }
    // CLIPBRD_E_CANT_OPEN
    let at = with_clipboard(None, || Some(duplicate(user::get_clipboard(f.kind.into()), f.kind, 0)));
    let Some(at) = at else { return 0x8004_01d0 };
    if at == 0 {
        return NO_FORMAT;
    }
    put(to, Medium { how: how(f.kind.into()), at, holder: 0 });
    OK
}
extern "win64" fn clip_has(_this: Word, format: *const Format) -> u32 {
    let f = get(format);
    if f.how & how(f.kind.into()) != 0 && user::has_format(f.kind.into()) != 0 { OK } else { NO_FORMAT }
}
extern "win64" fn clip_here(_this: Word, _format: Word, _to: Word) -> u32 {
    NOT_MADE
}
extern "win64" fn clip_same(_this: Word, format: *const Format, to: *mut Format) -> u32 {
    put(to, Format { device: 0, ..get(format) });
    // DATA_S_SAMEFORMATETC
    0x0004_0130
}
extern "win64" fn clip_set(_this: Word, _format: Word, _medium: Word, _release: u32) -> u32 {
    NOT_MADE
}
extern "win64" fn clip_formats(_this: Word, way: u32, to: *mut Word) -> u32 {
    put(to, 0);
    if way != 1 {
        return NOT_MADE;
    }
    let kinds = core::iter::successors(Some(user::next_format(0)), |&k| Some(user::next_format(k))).take_while(|&k| k != 0).collect();
    put(to, com::new(&FORMATS, Formats { kinds, at: 0.into() }));
    OK
}
extern "win64" fn clip_advise(_this: Word, _format: Word, _flags: u32, _sink: Word, _to: Word) -> u32 {
    NO_ADVICE
}
extern "win64" fn clip_unadvise(_this: Word, _which: u32) -> u32 {
    NO_ADVICE
}
extern "win64" fn clip_advices(_this: Word, to: *mut Word) -> u32 {
    maybe(to, 0);
    NO_ADVICE
}
static CLIP: com::Table<12> = com::Table([
    com::query::<Clip> as *const (),
    com::hold::<Clip> as *const (),
    com::release::<Clip> as *const (),
    clip_get as *const (),
    clip_here as *const (),
    clip_has as *const (),
    clip_same as *const (),
    clip_set as *const (),
    clip_formats as *const (),
    clip_advise as *const (),
    clip_unadvise as *const (),
    clip_advices as *const (),
]);
/// IEnumFORMATETC
struct Formats {
    kinds: Vec<u32>,
    at: core::cell::Cell<usize>,
}
impl com::Class for Formats {
    const NAMES: &'static [u128] = &[com::guid(0x103, 0, 0, 0xc000_0000_0000_0046)];
}
extern "win64" fn formats_next(this: Word, count: u32, to: *mut Format, done: *mut u32) -> u32 {
    let f = com::of::<Formats>(this);
    let left = f.kinds.iter().skip(f.at.get()).take(count as usize);
    let mut given = 0;
    for (n, &kind) in left.enumerate() {
        // DVASPECT_CONTENT, all of it
        put(to.wrapping_add(n), Format { kind: kind as u16, device: 0, look: 1, part: -1, how: how(kind) });
        given += 1;
    }
    f.at.set(f.at.get() + given);
    maybe(done, given as u32);
    (given < count as usize).into()
}
extern "win64" fn formats_skip(this: Word, count: u32) -> u32 {
    let f = com::of::<Formats>(this);
    let to = f.at.get() + count as usize;
    f.at.set(to.min(f.kinds.len()));
    (to > f.kinds.len()).into()
}
extern "win64" fn formats_again(this: Word) -> u32 {
    com::of::<Formats>(this).at.set(0);
    OK
}
extern "win64" fn formats_twice(this: Word, to: *mut Word) -> u32 {
    let f = com::of::<Formats>(this);
    put(to, com::new(&FORMATS, Formats { kinds: f.kinds.clone(), at: f.at.clone() }));
    OK
}
static FORMATS: com::Table<7> = com::Table([
    com::query::<Formats> as *const (),
    com::hold::<Formats> as *const (),
    com::release::<Formats> as *const (),
    formats_next as *const (),
    formats_skip as *const (),
    formats_again as *const (),
    formats_twice as *const (),
]);
/// IDataObject over what is dragged here from another window of the desktop (ADR-0585): what
/// kind it is, and once it was let go, what it is.
struct Carried {
    files: bool,
    text: RefCell<Option<String>>,
}
impl com::Class for Carried {
    const NAMES: &'static [u128] = Clip::NAMES;
}
const UNICODE: u32 = 13;
const FILES: u32 = 15;
/// CF_HDROP; or CF_UNICODETEXT and CF_TEXT.
fn carried_kinds(this: Word) -> &'static [u32] {
    if com::of::<Carried>(this).files { &[FILES] } else { &[UNICODE, 1] }
}
extern "win64" fn carried_get(this: Word, format: *const Format, to: *mut Medium) -> u32 {
    put(to, Medium::default());
    if carried_has(this, format) != OK {
        return NO_FORMAT;
    }
    // E_PENDING: nobody is told what it is while the person still holds it.
    let text = com::of::<Carried>(this).text.borrow();
    let Some(text) = text.as_ref() else { return 0x8000_000a };
    let lines = text.replace('\n', "\r\n");
    let bytes: Vec<u8> = match get(format).kind.into() {
        FILES => {
            put(to, Medium { how: 1, at: shell::list_dropped(text, (0, 0)), holder: 0 });
            return OK;
        }
        UNICODE => lines.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect(),
        _ => lines.bytes().chain([0]).collect(),
    };
    let at = memory::take(bytes.len(), 0);
    if at == 0 {
        return 0x8007_000e;
    }
    room(at as *mut u8, bytes.len()).copy_from_slice(&bytes);
    put(to, Medium { how: 1, at, holder: 0 });
    OK
}
extern "win64" fn carried_has(this: Word, format: *const Format) -> u32 {
    let f = get(format);
    if f.how & 1 != 0 && carried_kinds(this).contains(&f.kind.into()) { OK } else { NO_FORMAT }
}
extern "win64" fn carried_formats(this: Word, way: u32, to: *mut Word) -> u32 {
    put(to, 0);
    if way != 1 {
        return NOT_MADE;
    }
    put(to, com::new(&FORMATS, Formats { kinds: carried_kinds(this).to_vec(), at: 0.into() }));
    OK
}
static CARRIED: com::Table<12> = com::Table([
    com::query::<Carried> as *const (),
    com::hold::<Carried> as *const (),
    com::release::<Carried> as *const (),
    carried_get as *const (),
    clip_here as *const (),
    carried_has as *const (),
    clip_same as *const (),
    clip_set as *const (),
    carried_formats as *const (),
    clip_advise as *const (),
    clip_unadvise as *const (),
    clip_advices as *const (),
]);
pub fn carried(files: bool) -> Word {
    com::new(&CARRIED, Carried { files, text: RefCell::default() })
}
pub fn carried_is(object: Word, text: Option<String>) {
    *com::of::<Carried>(object).text.borrow_mut() = text;
}
/// What other windows can have of an object: its files, or its text.
pub fn for_others(object: Word) -> Option<(bool, String)> {
    [FILES, UNICODE, 1].into_iter().find_map(|kind| {
        let format = Format { kind: kind as u16, device: 0, look: 1, part: -1, how: 1 };
        let mut medium = Medium::default();
        if ole::call_2(object, 3, &raw const format as Word, &raw mut medium as Word) != 0 {
            return None;
        }
        let text = (medium.how == 1 && medium.at != 0).then(|| {
            // It ends with its memory, if not before.
            let all = bytes(medium.at as *const u8, memory::local_size(medium.at) as usize);
            match kind {
                FILES => shell::listed(medium.at),
                UNICODE => String::from_utf16_lossy(&all.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).take_while(|&b| b != 0).collect::<Vec<_>>()),
                _ => {
                    let whole: Vec<u8> = all.iter().copied().take_while(|&b| b != 0).chain([0]).collect();
                    narrow(whole.as_ptr())
                }
            }
        });
        crate::extra::release_medium((&raw mut medium).cast());
        text.filter(|text| !text.is_empty()).map(|text| (kind == FILES, text))
    })
}

pub extern "win64" fn clipboard_object(to: *mut Word) -> u32 {
    put(to, com::new(&CLIP, Clip));
    OK
}
/// `OleSetClipboard`: all the object has is put there at once, so that it stays
/// when the program ends.
pub extern "win64" fn set_clipboard_object(object: Word) -> u32 {
    let old = core::mem::take(&mut KEPT.get().clip).0;
    if old != 0 {
        ole::release(old);
    }
    let all = if object == 0 { Vec::new() } else { contents(object) };
    let done = with_clipboard(false, || {
        user::empty_clipboard();
        all.into_iter().for_each(|(kind, at)| {
            user::set_clipboard(kind, at);
        });
        true
    });
    if !done {
        return 0x8004_01d0;
    }
    if object != 0 {
        ole::add_ref(object);
        KEPT.get().clip = (object, user::clipboard_count());
    }
    OK
}
fn contents(object: Word) -> Vec<(u32, Word)> {
    let mut formats = 0;
    if ole::call_2(object, 8, 1, &raw mut formats as Word) != 0 || formats == 0 {
        return Vec::new();
    }
    let mut all = Vec::new();
    loop {
        let mut format = Format::default();
        if ole::call_3(formats, 3, 1, &raw mut format as Word, 0) != 0 {
            break;
        }
        let kind = u32::from(format.kind);
        let mut medium = Medium::default();
        format.how = how(kind);
        if ole::call_2(object, 3, &raw const format as Word, &raw mut medium as Word) == 0 {
            // It is freed as its owner wants, what stays is a copy.
            if medium.how == how(kind) && medium.at != 0 {
                all.push((kind, duplicate(medium.at, format.kind, 0)));
            }
            crate::extra::release_medium((&raw mut medium).cast());
        }
    }
    ole::release(formats);
    all
}
/// S_FALSE if another object, or no object, is there.
pub extern "win64" fn is_clipboard_object(object: Word) -> u32 {
    let (there, count) = KEPT.get().clip;
    (object == 0 || there != object || count != user::clipboard_count()).into()
}
pub extern "win64" fn leave_clipboard() -> u32 {
    let there = core::mem::take(&mut KEPT.get().clip).0;
    if there != 0 {
        ole::release(there);
    }
    OK
}

// OLEAUT32.

/// VARIANT: the kind, and the value's first 8 bytes.
fn variant(at: *const u16) -> (u16, u64) {
    let kind = get(at);
    let value = at.wrapping_add(4);
    if kind & 0x4000 == 0 {
        return (kind, get(value.cast::<u64>()));
    }
    // VT_BYREF: where the value is; its size is as its kind says.
    let there = get(value.cast::<*const u64>());
    let kind = kind & 0xfff;
    (kind, match kind {
        // VT_VARIANT
        12 => return variant(there.cast()),
        16 | 17 => u64::from(get(there.cast::<u8>())),
        2 | 11 | 18 => u64::from(get(there.cast::<u16>())),
        3 | 4 | 10 | 19 | 22 | 23 => u64::from(get(there.cast::<u32>())),
        8 | 9 | 13 => get(there.cast::<Word>()) as u64,
        _ => get(there),
    })
}
/// A value that can become another kind.
enum Value {
    Number(f64),
    Text(String),
}
/// DISP_E_TYPEMISMATCH, DISP_E_OVERFLOW
const MISMATCH: u32 = 0x8002_0005;
const TOO_LARGE: u32 = 0x8002_000a;
fn value_of(kind: u16, raw: u64) -> Option<Value> {
    Some(Value::Number(match kind {
        0 => 0.0,
        2 => f64::from(raw as i16),
        3 | 22 | 10 => f64::from(raw as i32),
        4 => f64::from(f32::from_bits(raw as u32)),
        5 | 7 => f64::from_bits(raw),
        11 => f64::from(raw as i16),
        16 => f64::from(raw as i8),
        17 => f64::from(raw as u8),
        18 => f64::from(raw as u16),
        19 | 23 => f64::from(raw as u32),
        20 => raw as i64 as f64,
        21 => raw as f64,
        8 => return Some(Value::Text(if raw == 0 { String::new() } else { wide(raw as Word as *const u16) })),
        _ => return None,
    }))
}
fn as_text(kind: u16, raw: u64) -> Result<String, u32> {
    Ok(match kind {
        20 => format!("{}", raw as i64),
        21 => format!("{raw}"),
        // VT_BOOL and VT_DATE
        11 => String::from(if raw as u16 != 0 { "-1" } else { "0" }),
        7 => date_text(f64::from_bits(raw)).ok_or(TOO_LARGE)?,
        _ => match value_of(kind, raw).ok_or(MISMATCH)? {
            Value::Text(text) => text,
            Value::Number(n) => format!("{n}"),
        },
    })
}
/// `VariantChangeType`: numbers and texts as each other.
pub extern "win64" fn change_variant(to: *mut u16, from: *const u16, flags: u16, kind: u16) -> u32 {
    let (from_kind, raw) = variant(from);
    if from_kind == kind {
        return if get(from) == kind { ole::copy_variant(to.cast(), from.cast()) } else { copy_through(to, from) };
    }
    let made = (|| -> Result<u64, u32> {
        if kind == 8 {
            // VARIANT_ALPHABOOL
            let text = if from_kind == 11 && flags & 2 != 0 { String::from(if raw as u16 != 0 { "True" } else { "False" }) } else { as_text(from_kind, raw)? };
            let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
            return Ok(ole::new_text(units.as_ptr()) as u64);
        }
        let number = match value_of(from_kind, raw).ok_or(MISMATCH)? {
            Value::Number(n) => n,
            Value::Text(text) if kind == 11 && text.eq_ignore_ascii_case("true") => 1.0,
            Value::Text(text) if kind == 11 && text.eq_ignore_ascii_case("false") => 0.0,
            Value::Text(text) => text.trim().parse().map_err(|_| MISMATCH)?,
        };
        let whole = |low: f64, high: f64| {
            let n = libm::rint(number);
            if n >= low && n <= high { Ok(n) } else { Err(TOO_LARGE) }
        };
        Ok(match kind {
            0 => 0,
            2 => whole(-32768.0, 32767.0)? as i16 as u16 as u64,
            3 | 22 | 10 => whole(-2147483648.0, 2147483647.0)? as i32 as u32 as u64,
            4 => u64::from((number as f32).to_bits()),
            5 | 7 => number.to_bits(),
            11 => if number != 0.0 { 0xffff } else { 0 },
            16 => whole(-128.0, 127.0)? as i8 as u8 as u64,
            17 => whole(0.0, 255.0)? as u64,
            18 => whole(0.0, 65535.0)? as u64,
            19 | 23 => whole(0.0, 4294967295.0)? as u64,
            20 => whole(-9.2e18, 9.2e18)? as i64 as u64,
            21 => whole(0.0, 1.8e19)? as u64,
            _ => return Err(MISMATCH),
        })
    })();
    match made {
        Ok(value) => {
            ole::clear_variant(to.cast());
            put(to, kind);
            put(to.wrapping_add(4).cast(), value);
            OK
        }
        Err(why) => why,
    }
}
/// `VariantCopyInd`: the value itself, where it was one that is elsewhere.
pub extern "win64" fn copy_through(to: *mut u16, from: *const u16) -> u32 {
    if get(from) & 0x4000 == 0 {
        return ole::copy_variant(to.cast(), from.cast());
    }
    let (kind, value) = variant(from);
    let there = [[kind, 0, 0, 0], [value as u16, (value >> 16) as u16, (value >> 32) as u16, (value >> 48) as u16], [0; 4]];
    ole::copy_variant(to.cast(), there.as_ptr().cast())
}
pub extern "win64" fn text_again_counted(at: *mut Word, from: *const u16, count: u32) -> u32 {
    let new = ole::text_of(from, count);
    if new == 0 {
        return 0;
    }
    ole::free_text(get(at));
    put(at, new);
    1
}
/// Days from 30 December 1899, where automation begins, to 1601.
const FIRST_DAY: i64 = 109_205;
const DAY: f64 = 86_400_000.0;
pub extern "win64" fn time_to_date(from: *const [u16; 8], to: *mut f64) -> u32 {
    let mut file = 0;
    if time::system_to_file(from, &mut file) == 0 {
        return 0;
    }
    put(to, date_of(file));
    1
}
fn date_of(file: u64) -> f64 {
    let milliseconds = file / 10_000;
    let day = (milliseconds / 86_400_000) as i64 - FIRST_DAY;
    let part = (milliseconds % 86_400_000) as f64 / DAY;
    // Before the first day the part goes on as after it.
    if day < 0 { day as f64 - part } else { day as f64 + part }
}
fn file_time_of(date: f64) -> Option<u64> {
    if !(-109_205.0..2_958_466.0).contains(&date) {
        return None;
    }
    let day = libm::trunc(date);
    let part = libm::rint(libm::fabs(date - day) * DAY) as u64;
    Some(((day as i64 + FIRST_DAY) as u64 * 86_400_000 + part) * 10_000)
}
pub extern "win64" fn date_to_time(date: f64, to: *mut [u16; 8]) -> u32 {
    let Some(file) = file_time_of(date) else { return 0 };
    time::file_to_system(&file, to)
}
/// As en-US has it: only the time on the first day, only the date at midnight.
fn date_text(date: f64) -> Option<String> {
    let mut parts = [0; 8];
    if date_to_time(date, &mut parts) == 0 {
        return None;
    }
    let day = libm::trunc(date) != 0.0;
    let clock = parts[4..7] != [0; 3];
    let written = |picture: &str, is_date: bool| wolfos_winpe::dates::written(picture, &parts, is_date);
    Some(match (day, clock) {
        (true, false) => written("M/d/yyyy", true)?,
        (true, true) => format!("{} {}", written("M/d/yyyy", true)?, written("h:mm:ss tt", false)?),
        _ => written("h:mm:ss tt", false)?,
    })
}
pub extern "win64" fn text_of_date(date: f64, _language: u32, _flags: u32, to: *mut Word) -> u32 {
    let Some(text) = date_text(date) else { return INVALID };
    let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
    put(to, ole::new_text(units.as_ptr()));
    OK
}

// BCRYPT: the digests of `crypt`, in the newer way.

const BAD_HANDLE: u32 = 0xc000_0008;
const BAD_VALUE: u32 = 0xc000_000d;
const TOO_SMALL: u32 = 0xc000_0023;
const NONE_SUCH: u32 = 0xc000_0225;
const PROVIDER: Word = 0x5710_0000;
struct Digests {
    last: Word,
    all: BTreeMap<Word, (Kind, Digest)>,
}
static DIGESTS: Global<Digests> = Global::new(Digests { last: PROVIDER + 0x1000, all: BTreeMap::new() });
static KINDS: [(&str, Kind); 3] = [("MD5", Kind::Md5), ("SHA1", Kind::Sha1), ("SHA256", Kind::Sha256)];
fn digest_kind(handle: Word) -> Option<Kind> {
    KINDS.get((handle as usize).checked_sub(PROVIDER as usize + 1)?).map(|(_, kind)| *kind).or_else(|| DIGESTS.get().all.get(&handle).map(|(kind, _)| *kind))
}
pub extern "win64" fn open_provider(to: *mut Word, name: *const u16, _from: Word, flags: u32) -> u32 {
    let name = wide(name);
    // BCRYPT_ALG_HANDLE_HMAC_FLAG
    match KINDS.iter().position(|(known, _)| *known == name).filter(|_| flags & 8 == 0) {
        Some(n) => {
            put(to, PROVIDER + n as Word + 1);
            OK
        }
        None => NONE_SUCH,
    }
}
pub extern "win64" fn close_provider(handle: Word, _flags: u32) -> u32 {
    if digest_kind(handle).is_some() { OK } else { BAD_HANDLE }
}
pub extern "win64" fn provider_property(handle: Word, name: *const u16, to: *mut u32, most: u32, size: *mut u32, _flags: u32) -> u32 {
    let Some(kind) = digest_kind(handle) else { return BAD_HANDLE };
    let value = match &wide(name)[..] {
        // Nothing of ours is in the program's memory for it.
        "ObjectLength" => 0,
        "HashDigestLength" => kind.bytes() as u32,
        "HashBlockLength" => 64,
        _ => return NONE_SUCH,
    };
    put(size, 4);
    if to.is_null() {
        return OK;
    }
    if most < 4 {
        return TOO_SMALL;
    }
    put(to, value);
    OK
}
pub extern "win64" fn new_digest(provider: Word, to: *mut Word, _object: Word, _size: u32, _secret: Word, secret: u32, _flags: u32) -> u32 {
    let Some(kind) = digest_kind(provider) else { return BAD_HANDLE };
    if secret != 0 {
        return BAD_VALUE;
    }
    let mut state = DIGESTS.get();
    state.last += 4;
    let handle = state.last;
    state.all.insert(handle, (kind, Digest::new(kind)));
    put(to, handle);
    OK
}
pub extern "win64" fn add_to_digest(handle: Word, from: *const u8, count: u32, _flags: u32) -> u32 {
    match DIGESTS.get().all.get_mut(&handle) {
        Some((_, digest)) => {
            digest.add(bytes(from, count as usize));
            OK
        }
        None => BAD_HANDLE,
    }
}
/// `BCryptFinishHash`: it begins anew with the next bytes.
pub extern "win64" fn end_of_digest(handle: Word, to: *mut u8, size: u32, _flags: u32) -> u32 {
    let mut state = DIGESTS.get();
    let Some((kind, digest)) = state.all.get_mut(&handle) else { return BAD_HANDLE };
    if size as usize != kind.bytes() {
        return BAD_VALUE;
    }
    let done = core::mem::replace(digest, Digest::new(*kind)).end();
    room(to, done.len()).copy_from_slice(&done);
    OK
}
pub extern "win64" fn drop_digest(handle: Word) -> u32 {
    if DIGESTS.get().all.remove(&handle).is_some() { OK } else { BAD_HANDLE }
}

/// What a program that shows itself to those who cannot see it hands out as an
/// object: WolfOS asks windows itself (ADR-0561), so nobody takes one.
pub extern "win64" fn nobody_reads<const N: usize>(_: Unread<N>) -> Long {
    0x8000_4005_u32 as i32 as Long
}
/// `DragDetect`: whether the pointer goes away with the button held.
pub extern "win64" fn is_dragged(window: Word, at: u64) -> u32 {
    let at: Point = (at as i32, (at >> 32) as i32);
    let near = Place::sized(at.0 - 2, at.1 - 2, 5, 5);
    message::set_capture(window);
    let mut far = false;
    message::modal(|m| {
        if message::captured() != window || m.what == window::wm::LBUTTONUP {
            return false;
        }
        if m.what == window::wm::MOUSEMOVE && !near.holds(m.at.0, m.at.1) {
            far = true;
            return false;
        }
        true
    });
    message::release_capture();
    far.into()
}
