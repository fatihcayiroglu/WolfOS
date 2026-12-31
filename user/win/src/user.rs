//! What else is in USER32 (ADR-0518): text in a place, frames, the numbers of
//! the system, the clipboard, letters and keys.

use alloc::{collections::BTreeMap, string::String, vec::Vec};
use core::mem;

use crate::{Long, Word};
use crate::files::error::{INVALID_PARAMETER, NOT_SUPPORTED};
use crate::gdi::{self, Font};
use crate::global::Global;
use crate::message::{self, give_text, key_of, scan_of, send};
use crate::raw::{bytes, get, put};
use crate::thread::set_error;
use crate::window::{self, CAPTION, MENU_HEIGHT};
use crate::{memory, scroll, text};
use wolfos_winpe::draw::{Place, Point};

pub use crate::control::DrawItem;
pub use crate::sign::{ARROW, BEAM, draw_ex as draw_icon_ex, image_a, image_w, load_bitmap, load_icon, name, resource, set_cursor, sign_size, standard_icon, string};

// Text in a place.

/// Without its `&`s, and which character the first single one was before.
pub fn without_marks(from: &[u16]) -> (Vec<u16>, Option<usize>) {
    let (mut out, mut mark) = (Vec::with_capacity(from.len()), None);
    let mut units = from.iter().copied().peekable();
    while let Some(unit) = units.next() {
        if unit == b'&'.into() {
            match units.peek() {
                Some(&next) if next == unit => {
                    units.next();
                }
                _ => {
                    mark = mark.or(Some(out.len()));
                    continue;
                }
            }
        }
        out.push(unit);
    }
    let mark = mark.filter(|&n| n < out.len());
    (out, mark)
}
const DOTS: [u16; 3] = [0x2e; 3];
const BREAK: u32 = 0x10;
const SINGLE: u32 = 0x20;
const TABS: u32 = 0x40;
const MEASURE: u32 = 0x400;

/// A line's width, with its tabs.
fn wide(dc: Word, line: &[u16], tab: i32) -> i32 {
    if tab == 0 {
        return gdi::extent(dc, line).0;
    }
    let mut x = 0;
    for (n, part) in line.split(|&u| u == 9).enumerate() {
        if n != 0 {
            x = (x / tab + 1) * tab;
        }
        x += gdi::extent(dc, part).0;
    }
    x
}
/// Where the lines of a text end, by its own ends and by a width.
fn lines(dc: Word, text: &[u16], room: Option<i32>, tab: i32, single: bool) -> Vec<(usize, usize)> {
    if single {
        return [(0, text.len())].into();
    }
    let mut out = Vec::new();
    let mut from = 0;
    loop {
        let end = text[from..].iter().position(|&u| u == 10 || u == 13).map_or(text.len(), |n| from + n);
        let mut at = from;
        if let Some(room) = room {
            while wide(dc, &text[at..end], tab) > room {
                // The last blank before which it fits, or else as much as fits.
                let mut cut = None;
                for (n, _) in text[at..end].iter().enumerate().filter(|(n, u)| **u == 32 && *n > 0) {
                    if wide(dc, &text[at..at + n], tab) > room {
                        break;
                    }
                    cut = Some(at + n);
                }
                let Some(cut) = cut else {
                    // A word that is wider than the place stays whole.
                    match text[at + 1..end].iter().position(|&u| u == 32) {
                        Some(n) => {
                            out.push((at, at + 1 + n));
                            at = at + 2 + n;
                            continue;
                        }
                        None => break,
                    }
                };
                out.push((at, cut));
                at = cut + 1;
            }
        }
        out.push((at, end));
        if end == text.len() {
            return out;
        }
        from = end + 1 + usize::from(text[end] == 13 && text.get(end + 1) == Some(&10));
        if from == text.len() {
            return out;
        }
    }
}
/// Shorter, with three dots: before what is behind the last `\`, or at the end.
fn shortened(dc: Word, line: &[u16], room: i32, path: bool) -> Vec<u16> {
    let fits = |text: &[u16]| gdi::extent(dc, text).0 <= room;
    let tail = if path { line.iter().rposition(|&u| u == b'\\'.into() || u == b'/'.into()).unwrap_or(line.len()) } else { line.len() };
    let (mut low, mut high) = (0, tail);
    let with = |n: usize| [&line[..n], &DOTS, &line[tail..]].concat();
    while low < high {
        let middle = (low + high).div_ceil(2);
        if fits(&with(middle)) { low = middle } else { high = middle - 1 }
    }
    with(low)
}
/// DrawText. Answers the height; with DT_CALCRECT the place becomes the size.
pub fn draw_text(dc: Word, from: &[u16], place: &mut Place, format: u32) -> i32 {
    draw_text_as(dc, from, place, format, None)
}
/// `more`: tab length, margins left and right.
fn draw_text_as(dc: Word, from: &[u16], place: &mut Place, format: u32, more: Option<[i32; 3]>) -> i32 {
    let [length, left, right] = more.unwrap_or([0; 3]);
    let single = format & SINGLE != 0;
    let (text, mark) = if format & 0x800 != 0 { (from.to_vec(), None) } else { without_marks(from) };
    let text: Vec<u16> = if single { text.into_iter().map(|u| if u == 10 || u == 13 { 32 } else { u }).collect() } else { text };
    let Some((words, _)) = gdi::metrics(dc) else { return 0 };
    let high = words[0] + if format & 0x200 != 0 { words[4] } else { 0 };
    let tab = if format & TABS == 0 { 0 } else {
        // DT_TABSTOP has the length in its second byte.
        let count = if length != 0 { length } else if format & 0x80 != 0 { (format >> 8 & 0xff) as i32 } else { 8 };
        (count * words[5]).max(1)
    };
    let inner = Place { left: place.left + left * words[5], right: place.right - right * words[5], ..*place };
    let room = (format & BREAK != 0).then_some(inner.width().max(1));
    let lines = lines(dc, &text, room, tab, single);
    let height = lines.len() as i32 * high;
    if format & MEASURE != 0 {
        let widest = lines.iter().map(|&(a, b)| wide(dc, &text[a..b], tab)).max().unwrap_or(0);
        place.right = place.left + widest + (left + right) * words[5];
        place.bottom = place.top + height;
        return height;
    }
    let mut y = match format & 12 {
        4 if single => inner.top + (inner.height() - height) / 2,
        8 if single => inner.bottom - height,
        _ => inner.top,
    };
    let start = y;
    let clips = format & 0x100 == 0;
    if clips {
        gdi::save_dc(dc);
        gdi::clip_to(dc, place.left, place.top, place.right, place.bottom);
    }
    for (a, b) in lines {
        let mut line = text[a..b].to_vec();
        let mut width = wide(dc, &line, tab);
        if width > inner.width() && format & 0x4_c000 != 0 {
            line = shortened(dc, &line, inner.width(), format & 0x4000 != 0);
            width = wide(dc, &line, tab);
        }
        let x = match format & 3 {
            1 => inner.left + (inner.width() - width) / 2,
            2 => inner.right - width,
            _ => inner.left,
        };
        // DT_PREFIXONLY 0x200000 draws the line alone.
        if format & 0x20_0000 == 0 {
            if tab == 0 {
                gdi::write_text(dc, x, y, &line);
            } else {
                let mut at = 0;
                for (n, part) in line.split(|&u| u == 9).enumerate() {
                    if n != 0 {
                        at = (at / tab + 1) * tab;
                    }
                    gdi::write_text(dc, x + at, y, part);
                    at += gdi::extent(dc, part).0;
                }
            }
        }
        // The letter Alt goes with, unless DT_HIDEPREFIX.
        if let Some(n) = mark.filter(|n| (a..b).contains(n) && format & 0x10_0000 == 0 && *n - a < line.len()) {
            let before = wide(dc, &line[..n - a], tab);
            let own = gdi::extent(dc, &line[n - a..=n - a]).0;
            gdi::fill_colour(dc, Place::sized(x + before, y + words[1] + 1, own, 1), gdi::colour(gdi::get_text_colour(dc)));
        }
        y += high;
        if clips && y >= place.bottom {
            break;
        }
    }
    if clips {
        gdi::restore_dc(dc, -1);
    }
    start - place.top + height
}
pub extern "win64" fn draw_text_a(dc: Word, from: *const u8, count: i32, place: *mut Place, format: u32) -> i32 {
    draw_text_call(dc, &gdi::units_of_a(from, count), place, format, core::ptr::null())
}
pub extern "win64" fn draw_text_w(dc: Word, from: *const u16, count: i32, place: *mut Place, format: u32) -> i32 {
    draw_text_call(dc, &gdi::units_of(from, count), place, format, core::ptr::null())
}
pub extern "win64" fn draw_text_ex_a(dc: Word, from: *mut u8, count: i32, place: *mut Place, format: u32, more: *const i32) -> i32 {
    draw_text_call(dc, &gdi::units_of_a(from, count), place, format, more)
}
pub extern "win64" fn draw_text_ex_w(dc: Word, from: *mut u16, count: i32, place: *mut Place, format: u32, more: *const i32) -> i32 {
    draw_text_call(dc, &gdi::units_of(from, count), place, format, more)
}
fn draw_text_call(dc: Word, from: &[u16], at: *mut Place, format: u32, more: *const i32) -> i32 {
    let mut place = get(at);
    let more = (!more.is_null()).then(|| [1, 2, 3].map(|n| get(more.wrapping_add(n))));
    let height = draw_text_as(dc, from, &mut place, format, more);
    if format & MEASURE != 0 {
        put(at, place);
    }
    height
}
/// A line with tabs at the given places, or every eight letters.
pub fn tabbed(dc: Word, x: i32, y: i32, from: &[u16], tabs: &[i32], origin: i32) -> i32 {
    tabs_over(dc, x, from, tabs, origin, |x, part| {
        gdi::write_text(dc, x, y, part);
    })
}
fn tabs_over(dc: Word, x: i32, from: &[u16], tabs: &[i32], origin: i32, mut each: impl FnMut(i32, &[u16])) -> i32 {
    let usual = match tabs {
        [one] => *one,
        _ => gdi::metrics(dc).map_or(8, |m| m.0[5] * 8),
    }.max(1);
    let mut at = x;
    for (n, part) in from.split(|&u| u == 9).enumerate() {
        if n != 0 {
            let inside = at - origin;
            at = origin + tabs.iter().filter(|_| tabs.len() > 1).copied().find(|&t| t > inside).unwrap_or((inside / usual + 1) * usual);
        }
        each(at, part);
        at += gdi::extent(dc, part).0;
    }
    at - x
}
fn tabbed_call(dc: Word, at: Option<Point>, from: &[u16], count: i32, tabs: *const i32, origin: i32) -> u32 {
    let tabs: Vec<i32> = (0..count.max(0) as usize).map(|n| get(tabs.wrapping_add(n))).collect();
    let wide = match at {
        Some((x, y)) => tabbed(dc, x, y, from, &tabs, origin),
        None => tabs_over(dc, 0, from, &tabs, 0, |_, _| {}),
    };
    wide as u32 & 0xffff | (gdi::extent(dc, from).1 as u32) << 16
}
pub extern "win64" fn tabbed_out_a(dc: Word, x: i32, y: i32, from: *const u8, count: i32, stops: i32, tabs: *const i32, origin: i32) -> u32 {
    tabbed_call(dc, Some((x, y)), &gdi::units_of_a(from, count), stops, tabs, origin)
}
pub extern "win64" fn tabbed_out_w(dc: Word, x: i32, y: i32, from: *const u16, count: i32, stops: i32, tabs: *const i32, origin: i32) -> u32 {
    tabbed_call(dc, Some((x, y)), &gdi::units_of(from, count), stops, tabs, origin)
}
pub extern "win64" fn tabbed_extent_a(dc: Word, from: *const u8, count: i32, stops: i32, tabs: *const i32) -> u32 {
    tabbed_call(dc, None, &gdi::units_of_a(from, count), stops, tabs, 0)
}
pub extern "win64" fn tabbed_extent_w(dc: Word, from: *const u16, count: i32, stops: i32, tabs: *const i32) -> u32 {
    tabbed_call(dc, None, &gdi::units_of(from, count), stops, tabs, 0)
}

// Frames.

/// A brush, or a system colour's number and one.
fn brush_of(brush: Word) -> Word {
    if (1..=31).contains(&brush) { gdi::system_brush(brush as usize - 1) } else { brush }
}
pub extern "win64" fn fill_rect(dc: Word, place: *const Place, brush: Word) -> i32 {
    gdi::fill(dc, get(place), brush_of(brush)).into()
}
pub fn frame_rect(dc: Word, p: &Place, brush: Word) -> bool {
    [
        Place { bottom: p.top + 1, ..*p },
        Place { top: p.bottom - 1, ..*p },
        Place { right: p.left + 1, ..*p },
        Place { left: p.right - 1, ..*p },
    ].into_iter().all(|side| gdi::fill(dc, side, brush))
}
pub extern "win64" fn frame_rect_call(dc: Word, place: *const Place, brush: Word) -> i32 {
    frame_rect(dc, &get(place), brush_of(brush)).into()
}
pub extern "win64" fn invert_rect(dc: Word, place: *const Place) -> u32 {
    let p = get(place);
    // DSTINVERT
    gdi::pat_blt(dc, p.left, p.top, p.width(), p.height(), 0x55_0009)
}
pub extern "win64" fn focus_rect(dc: Word, place: *const Place) -> u32 {
    gdi::dotted_frame(dc, get(place)).into()
}
/// DrawEdge. `edge`: BDR_* outside 1 raised, 2 sunken, inside 4, 8; `flags`:
/// BF_* left 1, top 2, right 4, bottom 8, middle 0x800, adjust 0x2000, flat.
pub fn draw_edge(dc: Word, place: &mut Place, edge: u32, flags: u32) -> bool {
    let side = |at: &mut Place, light: usize, dark: usize| {
        let p = *at;
        let parts = [
            (1, Place { right: p.left + 1, ..p }, light),
            (2, Place { bottom: p.top + 1, ..p }, light),
            (4, Place { left: p.right - 1, ..p }, dark),
            (8, Place { top: p.bottom - 1, ..p }, dark),
        ];
        for (flag, line, colour) in parts {
            if flags & flag != 0 {
                gdi::fill(dc, line, gdi::system_brush(colour));
            }
        }
        *at = Place {
            left: p.left + (flags & 1) as i32,
            top: p.top + (flags >> 1 & 1) as i32,
            right: p.right - (flags >> 2 & 1) as i32,
            bottom: p.bottom - (flags >> 3 & 1) as i32,
        };
    };
    let mut at = *place;
    // Light 22, highlight 20, shadow 16, dark shadow 21. BF_FLAT, BF_MONO.
    let plain = flags & 0xc000 != 0;
    match edge & 3 {
        _ if plain && edge & 3 != 0 => side(&mut at, 16, 16),
        1 => side(&mut at, 22, 21),
        2 => side(&mut at, 16, 20),
        _ => {}
    }
    match edge & 12 {
        _ if plain && edge & 12 != 0 => side(&mut at, 15, 15),
        4 => side(&mut at, 20, 16),
        8 => side(&mut at, 21, 22),
        _ => {}
    }
    if flags & 0x800 != 0 {
        gdi::fill(dc, at, gdi::system_brush(15));
    }
    if flags & 0x2000 != 0 {
        *place = at;
    }
    true
}
pub extern "win64" fn draw_edge_call(dc: Word, at: *mut Place, edge: u32, flags: u32) -> u32 {
    let mut place = get(at);
    let done = draw_edge(dc, &mut place, edge, flags);
    put(at, place);
    done.into()
}
/// DrawFrameControl: captions 1, menus 2, scroll bars 3, buttons 4.
pub extern "win64" fn frame_control(dc: Word, at: *mut Place, kind: u32, state: u32) -> u32 {
    let place = get(at);
    let (gray, pushed) = (state & 0x100 != 0, state & 0x200 != 0);
    let ink = if gray { 0xa0a0a0 } else { 0x202020 };
    let face = |place: Place| {
        gdi::fill_dressed(dc, place, 0xadadad);
        gdi::fill_dressed(dc, place.grown(-1, -1), if pushed { 0xcce4f7 } else { 0xe1e1e1 });
    };
    match (kind, state & 0xff) {
        (4, n) if n & 0x10 != 0 => face(place),
        (4, n) => {
            let side = place.width().min(place.height()).min(13);
            let mark = Place::sized(place.left + (place.width() - side) / 2, place.top + (place.height() - side) / 2, side, side);
            // DFCS_BUTTON3STATE 8, RADIO 4, CHECKED 0x400
            let on = if state & 0x400 != 0 { if n & 8 != 0 { 2 } else { 1 } } else { 0 };
            crate::control::draw_check(dc, mark, n & 4 != 0, on | if pushed { 4 } else { 0 }, gray);
        }
        (3, n) if n & 15 < 4 || n & 15 == 5 => {
            face(place);
            scroll::arrow(dc, place, [0, 1, 2, 3, 0, 1][n as usize & 15], ink);
        }
        (3, _) => face(place),
        (1 | 2, n) => {
            if kind == 1 {
                face(place);
            }
            let sign = match (kind, n & 15) {
                (1, 0) => 0xd7,
                (1, 1) => 0x2212,
                (1, 2) => 0x25a1,
                (1, 3) => 0x2750,
                (1, _) => b'?'.into(),
                (_, 0) => 0x25b6,
                (_, 1) => 0x2713,
                (_, 2) => 0x25cf,
                _ => 0x25c0,
            };
            gdi::save_dc(dc);
            gdi::select_object(dc, gdi::GUI_FONT);
            gdi::set_back_mode(dc, 1);
            gdi::set_text_colour(dc, gdi::colour(gdi::dressed(ink)));
            draw_text(dc, &[sign], &mut place.clone(), 0x925);
            gdi::restore_dc(dc, -1);
        }
        _ => {
            set_error(INVALID_PARAMETER);
            return 0;
        }
    }
    1
}

// Places.

pub extern "win64" fn set_rect(to: *mut Place, left: i32, top: i32, right: i32, bottom: i32) -> u32 {
    put(to, Place::new(left, top, right, bottom));
    1
}
pub extern "win64" fn empty_rect(to: *mut Place) -> u32 {
    set_rect(to, 0, 0, 0, 0)
}
pub extern "win64" fn copy_rect(to: *mut Place, from: *const Place) -> u32 {
    put(to, get(from));
    1
}
pub extern "win64" fn offset_rect(at: *mut Place, x: i32, y: i32) -> u32 {
    put(at, get(at).moved(x, y));
    1
}
pub extern "win64" fn inflate_rect(at: *mut Place, x: i32, y: i32) -> u32 {
    put(at, get(at).grown(x, y));
    1
}
pub extern "win64" fn is_empty(at: *const Place) -> u32 {
    get(at).is_empty().into()
}
/// The point is in one number, as it is in one register.
pub extern "win64" fn in_rect(place: *const Place, at: u64) -> u32 {
    get(place).holds(at as i32, (at >> 32) as i32).into()
}
pub extern "win64" fn intersect(to: *mut Place, a: *const Place, b: *const Place) -> u32 {
    let both = get(a).common(&get(b));
    let both = if both.is_empty() { Place::default() } else { both };
    put(to, both);
    u32::from(!both.is_empty())
}
pub extern "win64" fn union(to: *mut Place, a: *const Place, b: *const Place) -> u32 {
    let around = get(a).around(&get(b));
    put(to, around);
    u32::from(!around.is_empty())
}
pub extern "win64" fn subtract(to: *mut Place, a: *const Place, b: *const Place) -> u32 {
    let (a, b) = (get(a), get(b));
    let both = a.common(&b);
    let mut left = a;
    if !both.is_empty() {
        // Only where one place remains.
        if both.top == a.top && both.bottom == a.bottom {
            if both.left == a.left { left.left = both.right } else if both.right == a.right { left.right = both.left }
        } else if both.left == a.left && both.right == a.right {
            if both.top == a.top { left.top = both.bottom } else if both.bottom == a.bottom { left.bottom = both.top }
        }
    }
    let left = if left.is_empty() { Place::default() } else { left };
    put(to, left);
    u32::from(!left.is_empty())
}
pub extern "win64" fn equal(a: *const Place, b: *const Place) -> u32 {
    (get(a) == get(b)).into()
}

// The system's numbers.

pub extern "win64" fn system_metrics(which: i32) -> i32 {
    match which {
        0 | 16 | 61 | 78 => gdi::screen().0,
        1 | 62 | 79 => gdi::screen().1,
        // A maximized window's client area.
        17 => gdi::screen().1 - CAPTION,
        2 | 3 | 9 | 10 | 20 | 21 => scroll::WIDTH,
        4 | 30 | 31 => CAPTION,
        51..=53 => 19,
        5 | 6 | 45 | 46 => 1,
        7 | 8 => 3,
        32 | 33 => 4,
        92 => 4,
        11..=14 => 32,
        15 => MENU_HEIGHT - 1,
        49 | 50 => 16,
        54 | 55 => 19,
        71 | 72 => 15,
        // Smallest and largest windows.
        28 | 34 => 80,
        29 | 35 => 48,
        57 | 58 => 160,
        59 => gdi::screen().0 + 8,
        60 => gdi::screen().1 + 8,
        36 | 37 | 68 | 69 | 83 | 84 => 4,
        38 | 39 => 75,
        // A mouse with three buttons and a wheel; one monitor in colour.
        19 | 75 | 80 | 81 => 1,
        43 => 3,
        _ => 0,
    }
}
pub extern "win64" fn system_metrics_dpi(which: i32, _dpi: u32) -> i32 {
    system_metrics(which)
}
pub extern "win64" fn system_colour(which: i32) -> u32 {
    usize::try_from(which).ok().and_then(|n| (n < 31).then(|| gdi::system(n))).unwrap_or(0)
}
pub extern "win64" fn system_brush(which: i32) -> Word {
    if (0..31).contains(&which) { gdi::system_brush(which as usize) } else { 0 }
}
fn gui_font() -> Font {
    let mut font = Font { height: -12, weight: 400, charset: 1, ..Font::default() };
    font.face[..31].iter_mut().zip("Segoe UI".encode_utf16()).for_each(|(to, unit)| *to = unit);
    font
}
/// Only what can be answered; nothing of the desktop can be set by a program.
fn parameters(what: u32, _given: u32, to: *mut u8, wide_text: bool) -> u32 {
    let number = |value: u32| {
        put(to.cast(), value);
        1
    };
    let mut at = 0;
    // LOGFONTW, or LOGFONTA with a name of 32 bytes.
    let mut font = |start: usize| {
        let font = gui_font();
        let size = if wide_text { mem::size_of::<Font>() } else { 60 };
        if wide_text {
            put(to.wrapping_add(start).cast(), font);
        } else {
            // SAFETY: the head of both is alike, 28 bytes.
            let head = unsafe { core::slice::from_raw_parts((&raw const font).cast::<u8>(), 28) };
            head.iter().enumerate().for_each(|(n, b)| put(to.wrapping_add(start + n), *b));
            text::give_narrow("Segoe UI", to.wrapping_add(start + 28), 32);
        }
        at = start + size;
        at
    };
    match what {
        // The work area; it is all of what a program sees.
        0x30 => {
            put(to.cast(), message::screen());
            1
        }
        0x1f => {
            font(0);
            1
        }
        // NONCLIENTMETRICS
        0x29 => {
            let words = |at: usize, all: &[i32]| all.iter().enumerate().for_each(|(n, v)| put(to.wrapping_add(at + 4 * n).cast(), *v));
            words(4, &[1, scroll::WIDTH, scroll::WIDTH, 36, CAPTION - 1]);
            let next = font(24);
            words(next, &[19, 19]);
            let next = font(next + 8);
            words(next, &[19, 19]);
            let next = font(next + 8);
            let next = font(next);
            font(next);
            1
        }
        // Lines and characters of the wheel; keyboard; hovering.
        0x68 | 0x6c => number(3),
        0x0a => number(31),
        0x16 => number(1),
        0x62 | 0x64 => number(4),
        0x66 => number(400),
        0x05 => number(1),
        // Whole windows are dragged, letters are smooth.
        0x26 | 0x4a => number(1),
        0x200a => number(2),
        // No screen saver, reader, animation, shadows, tracking or cues.
        0x10 | 0x46 | 0x1000 | 0x1002 | 0x1004 | 0x1006 | 0x1008 | 0x100a | 0x100e | 0x1012 | 0x1016 | 0x1018 | 0x101a | 0x1024 | 0x1b | 0x72 | 0x44 => number(0),
        0x48 => {
            put(to.wrapping_add(4).cast(), 0u32);
            1
        }
        // Whether what a program moves by itself may move.
        0x1042 => number((!wolfos::Window::look().still).into()),
        // HIGHCONTRAST: there, and whether it is on; no scheme.
        0x42 => {
            put(to.wrapping_add(4).cast(), if gdi::dress().strong { 3u32 } else { 0 });
            put(to.wrapping_add(8).cast(), 0 as Word);
            1
        }
        _ => {
            set_error(NOT_SUPPORTED);
            0
        }
    }
}
pub extern "win64" fn parameters_a(what: u32, given: u32, to: *mut u8, _how: u32) -> u32 {
    parameters(what, given, to, false)
}
pub extern "win64" fn parameters_w(what: u32, given: u32, to: *mut u8, _how: u32) -> u32 {
    parameters(what, given, to, true)
}
/// WolfOS scales windows itself: a program always sees 96 dots an inch.
pub extern "win64" fn dpi_of(_window: Word) -> u32 {
    96
}
pub extern "win64" fn dpi() -> u32 {
    96
}
pub extern "win64" fn dpi_aware() -> u32 {
    1
}
pub extern "win64" fn set_dpi_aware(_how: Word) -> u32 {
    1
}
pub extern "win64" fn adjust_rect_dpi(place: *mut Place, style: u32, menu: u32, ex: u32, _dpi: u32) -> u32 {
    window::adjust_rect_ex(place, style, menu, ex)
}

// The one monitor.

pub const MONITOR: Word = 0x1_0001;
pub extern "win64" fn monitor_of_window(_window: Word, _flags: u32) -> Word {
    MONITOR
}
pub extern "win64" fn monitor_of_point(at: u64, flags: u32) -> Word {
    if flags != 0 || message::screen().holds(at as i32, (at >> 32) as i32) { MONITOR } else { 0 }
}
pub extern "win64" fn monitor_of_rect(place: *const Place, flags: u32) -> Word {
    if flags != 0 || !message::screen().common(&get(place)).is_empty() { MONITOR } else { 0 }
}
fn monitor(handle: Word, to: *mut u8) -> Option<usize> {
    if handle != MONITOR {
        set_error(1461);
        return None;
    }
    let size = get(to.cast::<u32>());
    put(to.wrapping_add(4).cast(), message::screen());
    put(to.wrapping_add(20).cast(), message::screen());
    // MONITORINFOF_PRIMARY
    put(to.wrapping_add(36).cast(), 1u32);
    Some(size as usize)
}
pub extern "win64" fn monitor_a(handle: Word, to: *mut u8) -> u32 {
    monitor(handle, to).map_or(0, |size| {
        if size > 40 {
            text::give_narrow("\\\\.\\DISPLAY1", to.wrapping_add(40), 32);
        }
        1
    })
}
pub extern "win64" fn monitor_w(handle: Word, to: *mut u8) -> u32 {
    monitor(handle, to).map_or(0, |size| {
        if size > 40 {
            text::give_wide("\\\\.\\DISPLAY1", to.wrapping_add(40).cast(), 32);
        }
        1
    })
}
pub extern "win64" fn enum_monitors(dc: Word, clip: *const Place, call: Word, with: Long) -> u32 {
    let place = if clip.is_null() { message::screen() } else { message::screen().common(&get(clip)) };
    if place.is_empty() {
        return 1;
    }
    // SAFETY: the program said that this is a function of this kind.
    let call: extern "win64" fn(Word, Word, *const Place, Long) -> u32 = unsafe { mem::transmute(call) };
    call(MONITOR, dc, &raw const place, with)
}
/// DEVMODEW's numbers for the one mode there is.
fn display_mode(mode: u32, to: *mut u8, texts: usize) -> u32 {
    // The current one, the saved one, and the first in the list.
    if !matches!(mode, 0 | 0xffff_ffff | 0xffff_fffe) {
        return 0;
    }
    // After a name of 32 letters: sizes, which fields count, and so on.
    let fields = to.wrapping_add(texts + 8);
    put(fields.cast(), 0x5c_0000u32);
    let at = 2 * texts + 40;
    [32, gdi::screen().0 as u32, gdi::screen().1 as u32, 0, 60].iter().enumerate().for_each(|(n, v)| put(to.wrapping_add(at + 4 * n).cast(), *v));
    1
}
pub extern "win64" fn display_mode_a(_device: Word, mode: u32, to: *mut u8) -> u32 {
    display_mode(mode, to, 32)
}
pub extern "win64" fn display_mode_w(_device: Word, mode: u32, to: *mut u8) -> u32 {
    display_mode(mode, to, 64)
}

// The clipboard, which the programs of one `win` share. Its text is the
// desktop's, too (ADR-0553): that gets what is copied here, and what is there
// comes once the person presses Ctrl+V or Shift+Insert.

struct Clipboard {
    /// Windows' memory by format; 0 where it is given when it is asked for.
    data: BTreeMap<u32, Word>,
    open: bool,
    owner: Word,
    opener: Word,
    count: u32,
    viewers: Vec<Word>,
    /// The first of a chain that the windows in it keep themselves.
    chain: Word,
    /// Texts made from the other kind.
    made: Vec<Word>,
    /// What the desktop has, as far as is known here.
    shared: String,
    /// `count` when it was given that.
    told: u32,
}
static CLIPBOARD: Global<Clipboard> = Global::new(Clipboard { data: BTreeMap::new(), open: false, owner: 0, opener: 0, count: 0, viewers: Vec::new(), chain: 0, made: Vec::new(), shared: String::new(), told: 0 });
const TEXT: u32 = 1;
const OEM_TEXT: u32 = 7;
const WIDE_TEXT: u32 = 13;
/// The longest text the desktop takes.
const MOST_SHARED: usize = 32 * 1024;

fn memory_of(bytes_: &[u8]) -> Word {
    let at = memory::take(bytes_.len(), 0);
    if at != 0 {
        crate::raw::room(at as *mut u8, bytes_.len()).copy_from_slice(bytes_);
    }
    at
}
pub extern "win64" fn open_clipboard(window: Word) -> u32 {
    let mut c = CLIPBOARD.get();
    if c.open && c.opener != window {
        set_error(crate::files::error::ACCESS_DENIED);
        return 0;
    }
    (c.open, c.opener) = (true, window);
    1
}
/// The window that has it open, 0 for none of them, if it is open.
pub fn clipboard_opener() -> Option<Word> {
    let c = CLIPBOARD.get();
    c.open.then_some(c.opener)
}
pub extern "win64" fn close_clipboard() -> u32 {
    let (was, viewers, chain) = {
        let mut c = CLIPBOARD.get();
        (mem::replace(&mut c.open, false), c.viewers.clone(), c.chain)
    };
    if !was {
        set_error(1418);
        return 0;
    }
    tell_desktop();
    // WM_CLIPBOARDUPDATE
    viewers.into_iter().for_each(|w| {
        message::post(w, 0x31d, 0, 0);
    });
    if chain != 0 {
        // WM_DRAWCLIPBOARD
        message::post(chain, 0x308, 0, 0);
    }
    1
}
/// The desktop gets a text that was copied here, and nothing in place of what
/// is no text or too long.
fn tell_desktop() {
    let (new, at) = {
        let mut c = CLIPBOARD.get();
        let new = c.told != c.count;
        c.told = c.count;
        (new, c.data.get(&WIDE_TEXT).or_else(|| c.data.get(&TEXT)).copied().unwrap_or(0))
    };
    let window = window::shown_in(message::active());
    if !new || window == 0 {
        return;
    }
    let mut text = String::new();
    if at != 0 {
        let wide = CLIPBOARD.get().data.contains_key(&WIDE_TEXT);
        text = if wide { text::wide(at as *const u16) } else { text::narrow(at as *const u8) }.replace("\r\n", "\n");
    }
    if text.len() > MOST_SHARED {
        text.clear();
    }
    if window::copy(window, &text) {
        CLIPBOARD.get().shared = text;
    }
}
/// The person pastes in the desktop's window `window`: what they copied in
/// another program takes the place of what is here.
pub fn ask_desktop(window: Word) {
    let Some(text) = window::paste(window) else { return };
    let text = String::from_utf8_lossy(&text).into_owned();
    if text.is_empty() || CLIPBOARD.get().shared == text || open_clipboard(0) == 0 {
        return;
    }
    empty_clipboard();
    set_clipboard(WIDE_TEXT, memory_of(&text.replace('\n', "\r\n").encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect::<Vec<u8>>()));
    {
        let mut c = CLIPBOARD.get();
        (c.shared, c.told) = (text, c.count);
    }
    close_clipboard();
}
/// The old way to hear of it: each window passes it on to the one before.
pub extern "win64" fn set_viewer(window: Word) -> Word {
    let before = mem::replace(&mut CLIPBOARD.get().chain, window);
    message::post(window, 0x308, 0, 0);
    before
}
pub extern "win64" fn leave_chain(window: Word, next: Word) -> u32 {
    let first = CLIPBOARD.get().chain;
    if first == window {
        CLIPBOARD.get().chain = next;
        return 1;
    }
    // WM_CHANGECBCHAIN
    if first != 0 {
        send(first, 0x30d, window, next as Long);
    }
    0
}
/// Readers for the blind that hook into programs: there are none; WolfOS asks
/// the windows itself.
pub extern "win64" fn notify_event(_event: u32, _window: Word, _object: i32, _child: i32) {}
/// Moving frames, which WolfOS does not draw.
pub extern "win64" fn animated_rects(_window: Word, _kind: i32, _from: *const Place, _to: *const Place) -> u32 {
    set_error(crate::files::error::NOT_SUPPORTED);
    0
}
pub extern "win64" fn empty_clipboard() -> u32 {
    if !CLIPBOARD.get().open {
        set_error(1418);
        return 0;
    }
    let owner = CLIPBOARD.get().owner;
    if owner != 0 {
        // WM_DESTROYCLIPBOARD
        send(owner, 0x307, 0, 0);
    }
    let mut c = CLIPBOARD.get();
    let old: Vec<Word> = mem::take(&mut c.data).into_iter().filter(|&(kind, at)| is_memory(kind) && at != 0).map(|(_, at)| at).chain(mem::take(&mut c.made)).collect();
    c.owner = c.opener;
    c.count += 1;
    drop(c);
    old.into_iter().for_each(memory::give);
    1
}
/// Not a bitmap or a palette.
fn is_memory(kind: u32) -> bool {
    !matches!(kind, 2 | 3 | 9 | 14 | 0x80..=0x8e)
}
pub extern "win64" fn set_clipboard(kind: u32, data: Word) -> Word {
    let mut c = CLIPBOARD.get();
    if !c.open {
        set_error(1418);
        return 0;
    }
    let old = c.data.insert(kind, data);
    c.count += 1;
    drop(c);
    if let Some(old) = old.filter(|&old| old != 0 && old != data && is_memory(kind)) {
        memory::give(old);
    }
    data
}
/// The kinds of text stand for each other.
fn as_other(c: &Clipboard, kind: u32) -> Option<u32> {
    let has = |k: u32| c.data.contains_key(&k).then_some(k);
    has(kind).or_else(|| match kind {
        TEXT => has(WIDE_TEXT).or_else(|| has(OEM_TEXT)),
        OEM_TEXT => has(WIDE_TEXT).or_else(|| has(TEXT)),
        WIDE_TEXT => has(TEXT).or_else(|| has(OEM_TEXT)),
        _ => None,
    })
}
pub extern "win64" fn get_clipboard(kind: u32) -> Word {
    let (found, owner) = {
        let c = CLIPBOARD.get();
        if !c.open {
            set_error(1418);
            return 0;
        }
        (as_other(&c, kind), c.owner)
    };
    let Some(there) = found else { return 0 };
    if CLIPBOARD.get().data.get(&there) == Some(&0) && owner != 0 {
        // WM_RENDERFORMAT
        send(owner, 0x305, there.into(), 0);
    }
    let at = CLIPBOARD.get().data.get(&there).copied().unwrap_or(0);
    if at == 0 || there == kind || there != WIDE_TEXT && kind != WIDE_TEXT {
        return at;
    }
    let made = if there == WIDE_TEXT {
        memory_of(&text::wide(at as *const u16).into_bytes().into_iter().chain([0]).collect::<Vec<u8>>())
    } else {
        memory_of(&text::narrow(at as *const u8).encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect::<Vec<u8>>())
    };
    CLIPBOARD.get().made.push(made);
    made
}
pub extern "win64" fn has_format(kind: u32) -> u32 {
    as_other(&CLIPBOARD.get(), kind).is_some().into()
}
pub extern "win64" fn count_formats() -> i32 {
    CLIPBOARD.get().data.len() as i32
}
pub extern "win64" fn next_format(after: u32) -> u32 {
    CLIPBOARD.get().data.range(after + 1..).next().map_or(0, |(k, _)| *k)
}
pub extern "win64" fn clipboard_owner() -> Word {
    CLIPBOARD.get().owner
}
pub extern "win64" fn clipboard_count() -> u32 {
    CLIPBOARD.get().count
}
pub extern "win64" fn add_listener(window: Word) -> u32 {
    let mut c = CLIPBOARD.get();
    if !c.viewers.contains(&window) {
        c.viewers.push(window);
    }
    1
}
pub extern "win64" fn remove_listener(window: Word) -> u32 {
    CLIPBOARD.get().viewers.retain(|&w| w != window);
    1
}
pub fn set_clipboard_text(from: &[u16]) {
    let at = memory_of(&from.iter().copied().chain([0]).flat_map(u16::to_le_bytes).collect::<Vec<u8>>());
    if at != 0 && open_clipboard(message::focused()) != 0 {
        empty_clipboard();
        set_clipboard(WIDE_TEXT, at);
        close_clipboard();
    }
}
pub fn clipboard_text() -> Option<Vec<u16>> {
    if open_clipboard(message::focused()) == 0 {
        return None;
    }
    let at = get_clipboard(WIDE_TEXT);
    let found = (at != 0).then(|| text::units(at as *const u16));
    close_clipboard();
    found
}
pub fn has_clipboard_text() -> bool {
    has_format(WIDE_TEXT) != 0
}

// Letters.

fn cased(c: char, upper: bool) -> char {
    // Windows never makes one letter two.
    let only = |many: &mut dyn Iterator<Item = char>| many.next().filter(|_| many.next().is_none());
    if upper { only(&mut c.to_uppercase()) } else { only(&mut c.to_lowercase()) }.unwrap_or(c)
}
/// CharUpper and CharLower: one letter in place of an address, or a text.
fn change_w(at: Word, count: Option<usize>, upper: bool) -> Word {
    let one = |unit: u16| char::from_u32(unit.into()).and_then(|c| u16::try_from(u32::from(cased(c, upper))).ok()).unwrap_or(unit);
    if at >> 16 == 0 {
        return one(at as u16).into();
    }
    let text = at as *mut u16;
    let count = count.unwrap_or_else(|| text::units(text).len());
    (0..count).map(|n| text.wrapping_add(n)).for_each(|p| put(p, one(get(p))));
    at
}
/// In UTF-8 only letters that stay as long can change where they are.
fn change_a(at: Word, count: Option<usize>, upper: bool) -> Word {
    if at >> 16 == 0 {
        let byte = at as u8;
        return Word::from(if upper { byte.to_ascii_uppercase() } else { byte.to_ascii_lowercase() });
    }
    let old = match count {
        Some(count) => bytes(at as *const u8, count).to_vec(),
        None => text::bytes(at as *const u8),
    };
    let new: Vec<u8> = match core::str::from_utf8(&old) {
        Ok(text) => text.chars().map(|c| Some(cased(c, upper)).filter(|n| n.len_utf8() == c.len_utf8()).unwrap_or(c)).collect::<String>().into_bytes(),
        Err(_) => old.iter().map(|b| if upper { b.to_ascii_uppercase() } else { b.to_ascii_lowercase() }).collect(),
    };
    new.iter().enumerate().for_each(|(n, b)| put((at as *mut u8).wrapping_add(n), *b));
    at
}
pub extern "win64" fn upper_a(at: Word) -> Word {
    change_a(at, None, true)
}
pub extern "win64" fn upper_w(at: Word) -> Word {
    change_w(at, None, true)
}
pub extern "win64" fn lower_a(at: Word) -> Word {
    change_a(at, None, false)
}
pub extern "win64" fn lower_w(at: Word) -> Word {
    change_w(at, None, false)
}
pub extern "win64" fn upper_buffer_a(at: Word, count: u32) -> u32 {
    change_a(at, Some(count as usize), true);
    count
}
pub extern "win64" fn upper_buffer_w(at: Word, count: u32) -> u32 {
    change_w(at, Some(count as usize), true);
    count
}
pub extern "win64" fn lower_buffer_a(at: Word, count: u32) -> u32 {
    change_a(at, Some(count as usize), false);
    count
}
pub extern "win64" fn lower_buffer_w(at: Word, count: u32) -> u32 {
    change_w(at, Some(count as usize), false);
    count
}
pub extern "win64" fn next_a(at: *const u8) -> *const u8 {
    if get(at) == 0 {
        return at;
    }
    let mut at = at.wrapping_add(1);
    while get(at) & 0xc0 == 0x80 {
        at = at.wrapping_add(1);
    }
    at
}
pub extern "win64" fn next_w(at: *const u16) -> *const u16 {
    match get(at) {
        0 => at,
        0xd800..=0xdbff if (0xdc00..0xe000).contains(&get(at.wrapping_add(1))) => at.wrapping_add(2),
        _ => at.wrapping_add(1),
    }
}
pub extern "win64" fn next_ex_a(_page: u16, at: *const u8, _flags: u32) -> *const u8 {
    next_a(at)
}
pub extern "win64" fn before_a(start: *const u8, at: *const u8) -> *const u8 {
    let mut at = at;
    while at > start {
        at = at.wrapping_sub(1);
        if get(at) & 0xc0 != 0x80 {
            break;
        }
    }
    at
}
pub extern "win64" fn before_w(start: *const u16, at: *const u16) -> *const u16 {
    if at <= start {
        return start;
    }
    let one = at.wrapping_sub(1);
    if (0xdc00..0xe000).contains(&get(one)) && one > start && (0xd800..0xdc00).contains(&get(one.wrapping_sub(1))) { one.wrapping_sub(1) } else { one }
}
fn letter(unit: u16) -> char {
    char::from_u32(unit.into()).unwrap_or('\0')
}
pub extern "win64" fn is_letter_w(unit: u16) -> u32 {
    letter(unit).is_alphabetic().into()
}
pub extern "win64" fn is_letter_a(byte: u8) -> u32 {
    byte.is_ascii_alphabetic().into()
}
pub extern "win64" fn is_letter_or_digit_w(unit: u16) -> u32 {
    letter(unit).is_alphanumeric().into()
}
pub extern "win64" fn is_letter_or_digit_a(byte: u8) -> u32 {
    byte.is_ascii_alphanumeric().into()
}
pub extern "win64" fn is_upper_w(unit: u16) -> u32 {
    letter(unit).is_uppercase().into()
}
pub extern "win64" fn is_upper_a(byte: u8) -> u32 {
    byte.is_ascii_uppercase().into()
}
pub extern "win64" fn is_lower_w(unit: u16) -> u32 {
    letter(unit).is_lowercase().into()
}
pub extern "win64" fn is_lower_a(byte: u8) -> u32 {
    byte.is_ascii_lowercase().into()
}

// Keys.

/// What a key of an American keyboard writes, alone.
fn plain_letter(key: u32) -> u32 {
    match key {
        0x30..=0x39 | 0x41..=0x5a | 8 | 9 | 13 | 27 | 32 => key,
        0x60..=0x69 => key - 0x30,
        0x6a..=0x6f => key - 0x40,
        0xba => 0x3b,
        0xbb..=0xbf => key - 0x90,
        0xc0 => 0x60,
        0xdb..=0xdd => key - 0x80,
        0xde => 0x27,
        _ => 0,
    }
}
/// MapVirtualKey: 0 key to scan, 1 scan to key, 2 key to letter, 3 and 4 with
/// the second keys told apart.
pub extern "win64" fn map_key(code: u32, how: u32) -> u32 {
    match how {
        0 => scan_of(code) & 0xff,
        1 | 3 => match (key_of(code), how) {
            (0xa0 | 0xa1, 1) => 16,
            (0xa2 | 0xa3, 1) => 17,
            (0xa4 | 0xa5, 1) => 18,
            (key, _) => key,
        },
        2 => plain_letter(code),
        4 => match scan_of(code) {
            scan if scan & 0x100 != 0 => scan & 0xff | 0xe000,
            scan => scan,
        },
        _ => 0,
    }
}
pub extern "win64" fn map_key_ex(code: u32, how: u32, _layout: Word) -> u32 {
    map_key(code, how)
}
fn key_name(l: i32) -> String {
    let (scan, second) = (l as u32 >> 16 & 0xff, l & 1 << 24 != 0);
    let key = key_of(scan | if second { 0x100 } else { 0 });
    let name = match (scan, second) {
        (1, _) => "Esc",
        (0x0e, _) => "Backspace",
        (0x0f, _) => "Tab",
        (0x1c, false) => "Enter",
        (0x1c, true) => "Num Enter",
        (0x1d, false) => "Ctrl",
        (0x1d, true) => "Right Ctrl",
        (0x2a, _) => "Shift",
        (0x36, _) => "Right Shift",
        (0x38, false) => "Alt",
        (0x38, true) => "Right Alt",
        (0x39, _) => "Space",
        (0x3a, _) => "Caps Lock",
        (0x47, true) => "Home",
        (0x48, true) => "Up",
        (0x49, true) => "Page Up",
        (0x4b, true) => "Left",
        (0x4d, true) => "Right",
        (0x4f, true) => "End",
        (0x50, true) => "Down",
        (0x51, true) => "Page Down",
        (0x52, true) => "Insert",
        (0x53, true) => "Delete",
        (0x3b..=0x44, _) => return alloc::format!("F{}", scan - 0x3a),
        (0x57 | 0x58, _) => return alloc::format!("F{}", scan - 0x4c),
        (0x47..=0x53, false) => return alloc::format!("Num {}", char::from_u32(plain_letter(key)).unwrap_or(' ')),
        _ => return char::from_u32(plain_letter(key)).filter(|c| *c > ' ').map(String::from).unwrap_or_default(),
    };
    name.into()
}
pub extern "win64" fn key_name_a(l: i32, to: *mut u8, room: i32) -> i32 {
    give_text(key_name(l).as_bytes(), to, room.max(0) as usize) as i32
}
pub extern "win64" fn key_name_w(l: i32, to: *mut u16, room: i32) -> i32 {
    give_text(&key_name(l).encode_utf16().collect::<Vec<_>>(), to, room.max(0) as usize) as i32
}
/// The letters of the key that was pressed last are the desktop's; of others
/// only those of an American keyboard are known.
pub extern "win64" fn to_letters(key: u32, _scan: u32, state: *const u8, to: *mut u16, room: i32, _flags: u32) -> i32 {
    let text = message::written(key as u16).unwrap_or_else(|| {
        let held = |key: usize| !state.is_null() && get(state.wrapping_add(key)) & 0x80 != 0;
        let plain = plain_letter(key) as u16;
        if plain == 0 {
            return Vec::new();
        }
        let shift = held(16);
        let letter = match key {
            0x41..=0x5a if held(17) => plain - 0x40,
            0x41..=0x5a if shift == (!state.is_null() && get(state.wrapping_add(20)) & 1 != 0) => plain + 32,
            0x30..=0x39 if shift => b")!@#$%^&*("[key as usize - 0x30].into(),
            0xba..=0xc0 if shift => b":+<_>?~"[key as usize - 0xba].into(),
            0xdb..=0xde if shift => b"{|}\""[key as usize - 0xdb].into(),
            _ => plain,
        };
        [letter].into()
    });
    let count = text.len().min(room.max(0) as usize);
    text[..count].iter().enumerate().for_each(|(n, u)| put(to.wrapping_add(n), *u));
    count as i32
}
pub extern "win64" fn to_letters_ex(key: u32, scan: u32, state: *const u8, to: *mut u16, room: i32, flags: u32, _layout: Word) -> i32 {
    to_letters(key, scan, state, to, room, flags)
}
/// VkKeyScan: the key a letter is on, and 1 in the high byte with shift.
pub extern "win64" fn key_for(unit: u16) -> i16 {
    let small = u32::from(unit);
    let upper = letter(unit).to_ascii_uppercase() as u32;
    if (0x41..=0x5a).contains(&upper) {
        return (upper | if small == upper { 0x100 } else { 0 }) as i16;
    }
    if let Some(key) = (8..0xdf).find(|&k| plain_letter(k) == small) {
        return key as i16;
    }
    let shifted = |keys: &[u8], first: i16| keys.iter().position(|&b| u32::from(b) == small).map(|n| first + n as i16 | 0x100);
    shifted(b")!@#$%^&*(", 0x30).or_else(|| shifted(b":+<_>?~", 0xba)).or_else(|| shifted(b"{|}\"", 0xdb)).unwrap_or(-1)
}
pub extern "win64" fn key_for_a(byte: u8) -> i16 {
    key_for(byte.into())
}
pub extern "win64" fn layout(_thread: u32) -> Word {
    0x409_0409
}
/// 4, an enhanced keyboard; no subtype; twelve function keys.
pub extern "win64" fn keyboard_type(what: i32) -> i32 {
    match what {
        0 => 4,
        2 => 12,
        _ => 0,
    }
}

// What a program can not do here says so.

/// One sound for every kind.
pub extern "win64" fn message_beep(_kind: u32) -> u32 {
    if crate::sound::call_attention() {
        return 1;
    }
    // ERROR_NOT_READY: there is no loudspeaker.
    set_error(21);
    0
}
/// The pointer is the person's: no program moves or holds it.
pub extern "win64" fn set_cursor_pos(_x: i32, _y: i32) -> u32 {
    set_error(NOT_SUPPORTED);
    0
}
pub extern "win64" fn clip_cursor(place: *const Place) -> u32 {
    if place.is_null() {
        return 1;
    }
    set_error(NOT_SUPPORTED);
    0
}
pub extern "win64" fn get_clip_cursor(to: *mut Place) -> u32 {
    put(to, message::screen());
    1
}
/// FlashWindow answers whether the title was that of an active window.
pub extern "win64" fn flash_window(window: Word, _on: u32) -> u32 {
    (message::active() == window).into()
}
pub extern "win64" fn register_hot_key(_window: Word, _id: i32, _with: u32, _key: u32) -> u32 {
    set_error(NOT_SUPPORTED);
    0
}
pub extern "win64" fn before_ex(_alphabet: u32, start: *const u8, at: *const u8, _flags: u32) -> *const u8 {
    before_a(start, at)
}
