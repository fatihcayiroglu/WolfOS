//! COMCTL32 (ADR-0518): lists of pictures, the bars of a window - of buttons,
//! of its state, and what holds other bars -, progress, and the small texts
//! that say what is under the pointer. The list of things is in `things`.

use alloc::{boxed::Box, collections::BTreeMap, vec, vec::Vec};
use core::mem;

use crate::{Long, WORD, Word, either};
use crate::gdi;
use crate::global::Global;
use crate::message::{self, give_text, send};
use crate::raw::{get, maybe, put};
use crate::text::{narrow, units};
use crate::window::{self, New, Windows, pair, state, unpair, wm, ws};
use crate::{sign, things, user};
use wolfos_winpe::draw::{Picture, Place, Point};
use wolfos_winpe::resource::Name;

// What its controls tell their parents.

/// NMHDR
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Head {
    pub from: Word,
    pub id: Word,
    pub code: i32,
}
as_large!(Head: 12, 24);
pub fn head(window: Word, code: i32) -> Head {
    Head { from: window, id: crate::control::id(window), code }
}
/// WM_NOTIFY with a record that begins with a `Head`.
pub fn tell<T>(window: Word, record: &mut T) -> Long {
    let to = window::with(window, |w| if w.style & ws::CHILD != 0 { w.parent } else { w.owner }).unwrap_or(0);
    if to == 0 { 0 } else { send(to, wm::NOTIFY, crate::control::id(window), &raw mut *record as Long) }
}
pub fn notify(window: Word, code: i32) -> Long {
    tell(window, &mut head(window, code))
}
/// Whether the parent takes texts as UTF-16.
pub fn wide_parent(window: Word) -> bool {
    let Some((parent, proc_wide)) = ({
        let windows = window::all();
        windows.all.get(&window).map(|w| if w.parent != 0 { w.parent } else { w.owner }).and_then(|p| Some((p, windows.all.get(&p)?.proc.wide)))
    }) else { return true };
    // WM_NOTIFYFORMAT, NF_QUERY
    match send(parent, 0x55, window, 3) {
        1 => false,
        2 => true,
        _ => crate::dialog::is_wide(parent).unwrap_or(proc_wide),
    }
}
/// A text a program gives by an address, in either kind.
pub fn text_at(at: Word, wide: bool) -> Vec<u16> {
    if at == 0 { Vec::new() } else if wide { units(at as *const u16) } else { narrow(at as *const u8).encode_utf16().collect() }
}
pub fn text_to(from: &[u16], to: Word, room: usize, wide: bool) -> usize {
    if wide {
        return give_text(from, to as *mut u16, room);
    }
    give_text(alloc::string::String::from_utf16_lossy(from).as_bytes(), to as *mut u8, room)
}
/// Draw a control in memory first, so that nobody sees it being drawn.
pub fn painted(window: Word, given: Word, f: impl FnOnce(Word, Place)) -> Long {
    let (width, height) = window::client_size(window);
    let all = Place::new(0, 0, width, height);
    let mut paint = window::Paint::default();
    let dc = if given != 0 { given } else { window::begin_paint(window, &mut paint) };
    let memory = gdi::compatible_dc(dc);
    let bitmap = gdi::compatible_bitmap(dc, width.max(1), height.max(1));
    let old = gdi::select_object(memory, bitmap);
    f(memory, all);
    gdi::bit_blt(dc, 0, 0, width, height, memory, 0, 0, 0xcc_0020);
    gdi::select_object(memory, old);
    gdi::delete_dc(memory);
    gdi::delete_object(bitmap);
    if given == 0 {
        window::end_paint(window, &paint);
    }
    0
}
pub fn use_font(dc: Word, font: Word) {
    gdi::select_object(dc, if font != 0 { font } else { gdi::GUI_FONT });
    gdi::set_back_mode(dc, 1);
}
/// How large a text of one line is in a font.
pub fn measure(font: Word, text: &[u16]) -> Point {
    let dc = gdi::compatible_dc(0);
    use_font(dc, font);
    let size = gdi::extent(dc, text);
    gdi::delete_dc(dc);
    size
}
pub fn line(font: Word) -> i32 {
    measure(font, &[0x57, 0x67]).1
}

// The classes.

pub fn classes(windows: &mut Windows) {
    let mut add = |name: &str, call: window::Call, style: u32| {
        windows.add_class(name, style, window::Proc::own(call), 0, sign::ARROW, 0);
    };
    add("msctls_statusbar32", status, 11);
    add("ToolbarWindow32", tools, 11);
    add("ReBarWindow32", bands, 11);
    add("msctls_progress32", progress, 3);
    add("tooltips_class32", tips, 0);
    things::classes(windows);
    crate::boxes::classes(windows);
    crate::pages::classes(windows);
}
/// The classes are there from the beginning.
pub extern "win64" fn begin() {}
/// INITCOMMONCONTROLSEX: which are wanted. Those that are not here are refused.
pub extern "win64" fn begin_ex(from: *const u32) -> u32 {
    // List, tree, bar, tab, up and down, progress, hot key, animate, date, user,
    // cool, internet, pager, font, standard, link: what is not there yet fails
    // when a window of it is made, with the class's name.
    (get(from) == 8).into()
}

// Lists of pictures.

struct Pictures {
    size: Point,
    all: Vec<Picture>,
    back: u32,
    /// ILC_COLOR32: the bitmaps say themselves what is seen.
    covers: bool,
    marks: [usize; 15],
}
struct Lists {
    all: BTreeMap<Word, Pictures>,
    last: Word,
    files: [Word; 2],
}
static LISTS: Global<Lists> = Global::new(Lists { all: BTreeMap::new(), last: 0x494c_0000, files: [0; 2] });
const NONE: u32 = u32::MAX;

fn with_list<R>(list: Word, f: impl FnOnce(&mut Pictures) -> R) -> Option<R> {
    LISTS.get().all.get_mut(&list).map(f)
}
pub extern "win64" fn list_create(width: i32, height: i32, flags: u32, _first: i32, _grow: i32) -> Word {
    if width <= 0 || height <= 0 || width > 1024 || height > 1024 {
        return 0;
    }
    let mut lists = LISTS.get();
    lists.last += 0x10;
    let handle = lists.last;
    lists.all.insert(handle, Pictures { size: (width, height), all: Vec::new(), back: NONE, covers: flags & 0xfe == 0x20, marks: [0; 15] });
    handle
}
pub extern "win64" fn list_destroy(list: Word) -> u32 {
    LISTS.get().all.remove(&list).is_some().into()
}
pub extern "win64" fn list_count(list: Word) -> i32 {
    with_list(list, |l| l.all.len() as i32).unwrap_or(0)
}
pub extern "win64" fn list_size(list: Word, width: *mut i32, height: *mut i32) -> u32 {
    let Some((w, h)) = with_list(list, |l| l.size) else { return 0 };
    maybe(width, w);
    maybe(height, h);
    1
}
pub extern "win64" fn list_set_size(list: Word, width: i32, height: i32) -> u32 {
    with_list(list, |l| {
        l.size = (width, height);
        l.all.clear();
    }).is_some().into()
}
pub extern "win64" fn list_back(list: Word, to: u32) -> u32 {
    with_list(list, |l| mem::replace(&mut l.back, to)).unwrap_or(NONE)
}
pub extern "win64" fn list_get_back(list: Word) -> u32 {
    with_list(list, |l| l.back).unwrap_or(NONE)
}
/// Cut a row of pictures apart; `seen` says how much of a pixel is.
fn cut(from: &Picture, size: Point, seen: impl Fn(i32, i32, u32) -> u32) -> Vec<Picture> {
    (0..from.width / size.0).filter_map(|n| {
        let mut one = Picture::new(size.0, size.1)?;
        for y in 0..size.1.min(from.height) {
            for x in 0..size.0 {
                let at = (n * size.0 + x, y);
                let pixel = from.pixels[(at.1 * from.width + at.0) as usize];
                one.pixels[(y * size.0 + x) as usize] = pixel & 0xff_ffff | seen(at.0, at.1, pixel).min(255) << 24;
            }
        }
        Some(one)
    }).collect()
}
fn add(list: Word, new: Vec<Picture>) -> i32 {
    with_list(list, |l| {
        let first = l.all.len() as i32;
        l.all.extend(new);
        first
    }).unwrap_or(-1)
}
fn from_bitmap(list: Word, bitmap: Word, mask: Word) -> Option<Vec<Picture>> {
    let (from, _) = gdi::bitmap_copy(bitmap)?;
    let (size, covers) = with_list(list, |l| (l.size, l.covers))?;
    let covers = covers && from.pixels.iter().any(|p| p >> 24 != 0);
    let mask = gdi::bitmap_copy(mask).map(|(p, _)| p);
    Some(cut(&from, size, |x, y, pixel| match &mask {
        _ if covers => pixel >> 24,
        // White in the mask lets through what is behind.
        Some(mask) if x < mask.width && y < mask.height && mask.pixels[(y * mask.width + x) as usize] & 0xff_ffff != 0 => 0,
        _ => 255,
    }))
}
pub extern "win64" fn list_add(list: Word, bitmap: Word, mask: Word) -> i32 {
    from_bitmap(list, bitmap, mask).map_or(-1, |new| add(list, new))
}
/// One colour is not seen; CLR_DEFAULT takes the first pixel's.
pub extern "win64" fn list_add_masked(list: Word, bitmap: Word, colour: u32) -> i32 {
    let (Some((from, _)), Some(size)) = (gdi::bitmap_copy(bitmap), with_list(list, |l| l.size)) else { return -1 };
    let see = if colour == 0xff00_0000 { from.pixels.first().map_or(0, |p| p & 0xff_ffff) } else { gdi::colour(colour) };
    add(list, cut(&from, size, |_, _, pixel| if pixel & 0xff_ffff == see { 0 } else { 255 }))
}
pub extern "win64" fn list_replace(list: Word, n: i32, bitmap: Word, mask: Word) -> u32 {
    let Some(new) = from_bitmap(list, bitmap, mask).and_then(|new| new.into_iter().next()) else { return 0 };
    with_list(list, |l| l.all.get_mut(n as usize).map(|old| *old = new)).flatten().is_some().into()
}
/// ImageList_Copy: a picture to another place of the list, or both exchanged (1).
pub extern "win64" fn list_copy(to: Word, n: i32, from: Word, m: i32, flags: u32) -> u32 {
    if to != from {
        return 0;
    }
    with_list(to, |l| {
        let (n, m) = (n as usize, m as usize);
        if n.max(m) >= l.all.len() {
            return false;
        }
        if flags & 1 != 0 { l.all.swap(n, m) } else { l.all[n] = l.all[m].clone() }
        true
    }).unwrap_or(false).into()
}
/// ImageList_AddIcon is the same with -1.
pub extern "win64" fn list_icon(list: Word, n: i32, icon: Word) -> i32 {
    let (Some(size), Some(picture)) = (with_list(list, |l| l.size), sign::picture(icon)) else { return -1 };
    let picture = sign::picture_sized(&picture, size.0, size.1);
    if n < 0 {
        return add(list, vec![picture]);
    }
    with_list(list, |l| l.all.get_mut(n as usize).map(|old| *old = picture)).flatten().map_or(-1, |()| n)
}
pub extern "win64" fn list_remove(list: Word, n: i32) -> u32 {
    with_list(list, |l| {
        if n < 0 {
            l.all.clear();
            return true;
        }
        let there = (n as usize) < l.all.len();
        if there {
            l.all.remove(n as usize);
        }
        there
    }).unwrap_or(false).into()
}
pub extern "win64" fn list_set_count(list: Word, count: u32) -> u32 {
    with_list(list, |l| {
        let size = l.size;
        l.all.resize_with((count as usize).min(4096), || Picture::new(size.0, size.1).unwrap_or(Picture { width: 0, height: 0, pixels: Vec::new() }));
    }).is_some().into()
}
pub extern "win64" fn list_get_icon(list: Word, n: i32, _flags: u32) -> Word {
    with_list(list, |l| l.all.get(n as usize).cloned()).flatten().map_or(0, sign::from_picture)
}
pub extern "win64" fn list_overlay(list: Word, n: i32, mark: i32) -> u32 {
    with_list(list, |l| l.marks.get_mut(mark as usize - 1).map(|m| *m = n as usize)).flatten().is_some().into()
}
/// How a picture is drawn: as it is, grey for what cannot be used, or mixed
/// with the colour of what is chosen.
#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    Plain,
    Grey,
    Chosen,
}
pub fn draw_from(list: Word, n: i32, dc: Word, at: Point, look: Look) -> bool {
    let Some(mut picture) = with_list(list, |l| l.all.get(n as usize).cloned()).flatten() else { return false };
    for pixel in &mut picture.pixels {
        let cover = *pixel >> 24;
        match look {
            Look::Plain => {}
            Look::Grey => {
                let light = ((*pixel >> 16 & 0xff) * 3 + (*pixel >> 8 & 0xff) * 6 + (*pixel & 0xff)) / 10;
                *pixel = light * 0x1_0101 | cover / 2 << 24;
            }
            Look::Chosen => *pixel = wolfos_winpe::draw::mixed(gdi::colour(gdi::system(13)), *pixel & 0xff_ffff, 128) & 0xff_ffff | cover << 24,
        }
    }
    gdi::draw_sign(dc, Place::sized(at.0, at.1, picture.width, picture.height), &picture, &[])
}
/// ILD_*: transparent 1, blended 2 and 4, a mark in the third byte's lower half.
pub extern "win64" fn list_draw_ex(list: Word, n: i32, dc: Word, x: i32, y: i32, _width: i32, _height: i32, back: u32, _front: u32, style: u32) -> u32 {
    let Some((size, own)) = with_list(list, |l| (l.size, l.back)) else { return 0 };
    // CLR_DEFAULT is the list's own.
    let back = if back == 0xff00_0000 { own } else { back };
    if back != NONE && style & 1 == 0 {
        gdi::fill_colour(dc, Place::sized(x, y, size.0, size.1), gdi::colour(back));
    }
    let done = draw_from(list, n, dc, (x, y), if style & 6 != 0 { Look::Chosen } else { Look::Plain });
    let mark = (style >> 8 & 0xf) as usize;
    if done && mark != 0 && let Some(mark) = with_list(list, |l| l.marks[mark - 1]) {
        draw_from(list, mark as i32, dc, (x, y), Look::Plain);
    }
    done.into()
}
pub extern "win64" fn list_draw(list: Word, n: i32, dc: Word, x: i32, y: i32, style: u32) -> u32 {
    list_draw_ex(list, n, dc, x, y, 0, 0, 0xff00_0000, 0, style)
}
/// ImageList_LoadImage: a bitmap or icon out of a module, `width` each.
fn list_load(image: Word, width: i32, grow: i32, colour: u32, flags: u32) -> Word {
    if image == 0 {
        return 0;
    }
    let Some((picture, _)) = gdi::bitmap_copy(image) else { return 0 };
    let width = if width == 0 { picture.height } else { width };
    let list = list_create(width, picture.height, 0x20, 0, grow);
    // LR_LOADTRANSPARENT takes the first pixel's colour.
    if colour == NONE && flags & 0x20 == 0 { list_add(list, image, 0) } else { list_add_masked(list, image, if flags & 0x20 != 0 { 0xff00_0000 } else { colour }) };
    gdi::delete_object(image);
    list
}
pub extern "win64" fn list_load_w(module: Word, name: Word, width: i32, grow: i32, colour: u32, kind: u32, flags: u32) -> Word {
    list_load(if kind == 0 { user::image_w(module, name, 0, 0, 0, flags) } else { 0 }, width, grow, colour, flags)
}
pub extern "win64" fn list_load_a(module: Word, name: Word, width: i32, grow: i32, colour: u32, kind: u32, flags: u32) -> Word {
    list_load(if kind == 0 { user::image_a(module, name, 0, 0, 0, flags) } else { 0 }, width, grow, colour, flags)
}
/// CreateMappedBitmap: a resource with the colours of the time put in place of
/// the old greys, which are COLORMAP's or the usual four.
pub extern "win64" fn mapped_bitmap(module: Word, name: Word, _flags: u32, map: *const u32, count: i32) -> Word {
    let bitmap = sign::load_bitmap(module, &Name::Number(name as u16));
    let Some((mut picture, _)) = gdi::bitmap_copy(bitmap) else { return 0 };
    gdi::delete_object(bitmap);
    let usual = [(0x00_0000, 18), (0x80_8080, 16), (0xc0_c0c0, 15), (0xff_ffff, 20)].map(|(from, to)| (from, gdi::system(to)));
    let list: Vec<(u32, u32)> = if map.is_null() { usual.into() } else { (0..count.max(0) as usize).map(|n| (get(map.wrapping_add(2 * n)), get(map.wrapping_add(2 * n + 1)))).collect() };
    for pixel in &mut picture.pixels {
        if let Some((_, to)) = list.iter().find(|(from, _)| gdi::colour(*from) == *pixel & 0xff_ffff) {
            *pixel = gdi::colour(*to);
        }
    }
    gdi::new_bitmap(picture, false)
}
/// A file, a folder and a program, drawn here.
fn drawn_file(kind: u32, side: i32) -> Picture {
    let mut picture = Picture { width: side, height: side, pixels: vec![0; (side * side) as usize] };
    let mut fill = |left: i32, top: i32, right: i32, bottom: i32, colour: u32| {
        for y in top * side / 16..bottom * side / 16 {
            for x in left * side / 16..right * side / 16 {
                picture.pixels[(y * side + x) as usize] = colour | 0xff00_0000;
            }
        }
    };
    match kind {
        1 => {
            fill(1, 3, 7, 5, 0xd9a441);
            fill(1, 4, 15, 14, 0xd9a441);
            fill(1, 6, 15, 13, 0xf6cd6d);
        }
        2 => {
            fill(1, 2, 15, 14, 0x3b78c2);
            fill(2, 5, 14, 13, 0xffffff);
        }
        _ => {
            fill(3, 1, 13, 15, 0x7d8894);
            fill(4, 2, 12, 14, 0xffffff);
            [4, 6, 8, 10].into_iter().for_each(|y| fill(5, y, 11, y + 1, 0xa9b4c0));
        }
    }
    picture
}
pub fn file_list(small: bool) -> Word {
    let known = LISTS.get().files[usize::from(small)];
    if known != 0 {
        return known;
    }
    let side = if small { 16 } else { 32 };
    let list = list_create(side, side, 0x20, 3, 0);
    add(list, (0..3).map(|kind| drawn_file(kind, side)).collect());
    LISTS.get().files[usize::from(small)] = list;
    list
}
pub fn file_icon(kind: u32, small: bool) -> Word {
    sign::from_picture(drawn_file(kind, if small { 16 } else { 32 }))
}

// The bar that says how things are.

struct Part {
    end: i32,
    text: Vec<u16>,
    /// SBT_*: no border 0x100, raised 0x200, drawn by the program 0x1000.
    look: u32,
    data: Long,
    icon: Word,
}
struct Status {
    parts: Vec<Part>,
    simple: Option<Vec<u16>>,
    font: Word,
    least: i32,
}
fn new_part(end: i32) -> Part {
    Part { end, text: Vec::new(), look: 0, data: 0, icon: 0 }
}
pub extern "win64" fn status_create_w(style: u32, text: *const u16, parent: Word, id: u32) -> Word {
    let text = if text.is_null() { Vec::new() } else { units(text) };
    window::make(New { ex: 0, class: "msctls_statusbar32", text: &text, style: style | ws::CHILD, place: (0, 0, 0, 0), parent, menu: id.into(), instance: 0, with: 0 })
}
pub extern "win64" fn status_create_a(style: u32, text: *const u8, parent: Word, id: u32) -> Word {
    let text: Vec<u16> = if text.is_null() { vec![0] } else { narrow(text).encode_utf16().chain([0]).collect() };
    status_create_w(style, text.as_ptr(), parent, id)
}
fn status_place(window: Word, n: usize) -> Option<Place> {
    let (width, height) = window::client_size(window);
    state::<Status, _>(window, |s| {
        let left = if n == 0 { 0 } else { s.parts.get(n - 1)?.end };
        let end = s.parts.get(n)?.end;
        Some(Place::new(left, 2, if end < 0 { width } else { end - 2 }, height))
    })?
}
fn draw_status(window: Word, dc: Word, all: Place) {
    gdi::fill_dressed(dc, all, 0xf0f0f0);
    gdi::fill_dressed(dc, Place::new(0, 0, all.right, 1), 0xd7d7d7);
    let Some((font, simple, count)) = state::<Status, _>(window, |s| (s.font, s.simple.clone(), s.parts.len())) else { return };
    use_font(dc, font);
    if let Some(text) = simple {
        user::draw_text(dc, &text, &mut Place::new(4, 2, all.right, all.bottom), 0x824);
        return;
    }
    for n in 0..count {
        let Some(place) = status_place(window, n) else { continue };
        let Some((text, look, data, icon)) = state::<Status, _>(window, |s| s.parts.get(n).map(|p| (p.text.clone(), p.look, p.data, p.icon))).flatten() else { continue };
        if n + 1 < count && look & 0x100 == 0 {
            gdi::fill_dressed(dc, Place::new(place.right, 4, place.right + 1, all.bottom - 2), 0xc8c8c8);
        }
        if look & 0x1000 != 0 {
            // DRAWITEMSTRUCT
            let mut item = user::DrawItem { kind: 0, id: crate::control::id(window) as u32, item: n as u32, action: 1, state: 0, window, dc, place, data: data as Word };
            send(window::get_ancestor(window, 1), wm::DRAWITEM, crate::control::id(window), &raw mut item as Long);
            continue;
        }
        let mut left = place.left + 4;
        if icon != 0 {
            user::draw_icon_ex(dc, left, place.top + (place.height() - 16) / 2, icon, 16, 16, 0, 0, 3);
            left += 20;
        }
        // One tab: in the middle; two: to the right.
        let tabs = text.iter().take_while(|&&u| u == 9).count().min(2);
        let mut inner = Place::new(left, place.top, place.right - 4, place.bottom);
        user::draw_text(dc, &text[tabs..], &mut inner, 0x824 | [0, 1, 2][tabs]);
    }
    // SBARS_SIZEGRIP
    if window::style(window) & 0x100 != 0 {
        for (x, y) in [(4, 4), (8, 4), (4, 8), (12, 4), (8, 8), (4, 12)] {
            gdi::fill_dressed(dc, Place::sized(all.right - x, all.bottom - y, 2, 2), 0xb0b0b0);
        }
    }
}
/// To the lower edge of the parent's client area.
fn place_status(window: Word) {
    let (width, height) = window::client_size(window::get_ancestor(window, 1));
    let Some((font, least)) = state::<Status, _>(window, |s| (s.font, s.least)) else { return };
    let tall = (line(font) + 6).max(least + 4);
    // CCS_NORESIZE, CCS_NOPARENTALIGN
    if window::style(window) & 0xc == 0 {
        window::set_place(window, 0, 0, height - tall, width, tall, window::NOZORDER | window::NOACTIVATE);
    }
}
/// NMMOUSE for a click on a bar.
#[repr(C)]
struct Click {
    head: Head,
    item: Long,
    data: Long,
    at: Point,
    more: Long,
}
as_large!(Click: 32, 56);
fn click(window: Word, code: i32, item: Long, data: Long, l: Long) -> Long {
    tell(window, &mut Click { head: head(window, code), item, data, at: unpair(l), more: 0 })
}
extern "win64" fn status(window: Word, what: u32, w: Word, l: Long) -> Long {
    let with = |f: &mut dyn FnMut(&mut Status) -> Long| state::<Status, _>(window, |s| f(s)).unwrap_or(0);
    let again = || window::invalidate(window, None, false);
    match what {
        wm::NCCREATE => {
            window::with(window, |v| v.state = Some(Box::new(Status { parts: vec![new_part(-1)], simple: None, font: 0, least: 0 })));
        }
        wm::CREATE => {
            let text = window::with(window, |v| v.text.clone()).unwrap_or_default();
            with(&mut |s| {
                s.parts[0].text = text.clone();
                0
            });
            place_status(window);
            return 0;
        }
        wm::SIZE => {
            place_status(window);
            again();
            return 0;
        }
        wm::ERASEBKGND => return 1,
        wm::PAINT | wm::PRINTCLIENT => return painted(window, w, |dc, all| draw_status(window, dc, all)),
        wm::SETFONT => {
            with(&mut |s| {
                s.font = w;
                0
            });
            again();
            return 0;
        }
        wm::GETFONT => return with(&mut |s| s.font as Long),
        wm::NCHITTEST if window::style(window) & 0x100 != 0 => {
            let place = window::place_of(window::get_ancestor(window, 2));
            let (x, y) = unpair(l);
            if x >= place.right - 20 && y >= place.bottom - 20 {
                // HTBOTTOMRIGHT, of the window the bar is in
                return 17;
            }
        }
        wm::NCLBUTTONDOWN if w == 17 => return send(window::get_ancestor(window, 2), what, w, l),
        wm::SETTEXT => {
            let text = units(l as *const u16);
            with(&mut |s| {
                if let Some(first) = s.parts.first_mut() {
                    first.text = text.clone();
                }
                0
            });
            again();
            return 1;
        }
        wm::LBUTTONDOWN | wm::LBUTTONDBLCLK | 0x204 | 0x206 => {
            let at = unpair(l);
            let count = with(&mut |s| s.parts.len() as Long);
            let on = (0..count).find(|&n| status_place(window, n as usize).is_some_and(|p| p.holds(at.0, at.1))).unwrap_or(-2);
            // NM_CLICK, NM_DBLCLK, NM_RCLICK, NM_RDBLCLK
            let code = match what { wm::LBUTTONDOWN => -2, wm::LBUTTONDBLCLK => -3, 0x204 => -5, _ => -6 };
            click(window, code, on, 0, l);
            return 0;
        }
        // SB_SETTEXT, _GETTEXT, _GETTEXTLENGTH in both kinds
        0x401 | 0x40b => {
            let (n, look) = ((w & 0xff) as usize, (w & 0xff00) as u32);
            let text = if look & 0x1000 != 0 { Vec::new() } else { text_at(l as Word, what == 0x40b) };
            let done = with(&mut |s| {
                if n == 0xff {
                    s.simple = s.simple.as_ref().map(|_| text.clone());
                    return 1;
                }
                let Some(part) = s.parts.get_mut(n) else { return 0 };
                if part.text == text && part.look == look && part.data == l && look & 0x1000 == 0 {
                    return 1;
                }
                (part.text, part.look, part.data) = (text.clone(), look, if look & 0x1000 != 0 { l } else { 0 });
                2
            });
            if done == 2 {
                window::invalidate(window, status_place(window, n).map(wolfos_winpe::draw::Region::of), false);
            } else if n == 0xff {
                again();
            }
            return (done != 0).into();
        }
        0x402 | 0x40d | 0x403 | 0x40c => {
            let Some((text, look)) = state::<Status, _>(window, |s| s.parts.get(w as usize).map(|p| (p.text.clone(), p.look))).flatten() else { return 0 };
            if matches!(what, 0x402 | 0x40d) {
                text_to(&text, l as Word, text.len() * 3 + 1, what == 0x40d);
            }
            return text.len() as Long | (look as Long) << 16;
        }
        0x404 => {
            let count = (w as usize).min(256);
            with(&mut |s| {
                s.parts.resize_with(count, || new_part(-1));
                (0..count).for_each(|n| s.parts[n].end = get((l as *const i32).wrapping_add(n)));
                1
            });
            again();
            return 1;
        }
        0x406 => {
            return with(&mut |s| {
                s.parts.iter().take(w as usize).enumerate().for_each(|(n, p)| put((l as *mut i32).wrapping_add(n), p.end));
                s.parts.len() as Long
            });
        }
        0x407 => {
            [0, 2, 2].into_iter().enumerate().for_each(|(n, v)| put((l as *mut i32).wrapping_add(n), v));
            return 1;
        }
        0x408 => {
            with(&mut |s| {
                s.least = w as i32;
                0
            });
            place_status(window);
            return 0;
        }
        0x409 => {
            let was = with(&mut |s| {
                let was = s.simple.is_some();
                s.simple = (w != 0).then(|| s.simple.take().unwrap_or_default());
                was.into()
            });
            again();
            // SBN_SIMPLEMODECHANGE
            if (was != 0) != (w != 0) {
                notify(window, -880);
            }
            return was;
        }
        0x40a => {
            let place = status_place(window, w as usize);
            if let Some(place) = place {
                put(l as *mut Place, place);
            }
            return place.is_some().into();
        }
        0x40e => return with(&mut |s| s.simple.is_some().into()),
        0x40f => {
            let n = if w == Word::MAX || w as i32 == -1 { 0 } else { w as usize };
            with(&mut |s| {
                if let Some(part) = s.parts.get_mut(n) {
                    part.icon = l as Word;
                }
                1
            });
            again();
            return 1;
        }
        0x414 => return with(&mut |s| s.parts.get(w as usize).map_or(0, |p| p.icon as Long)),
        _ => {}
    }
    window::default_w(window, what, w, l)
}

// The bar of buttons.

/// TBBUTTON
#[repr(C)]
#[derive(Clone, Copy)]
struct Given {
    picture: i32,
    command: i32,
    /// TBSTATE_*: checked 1, pressed 2, enabled 4, hidden 8, neither 16, wrap 32.
    state: u8,
    /// BTNS_*: separator 1, check 2, group 4, drop down 8, autosize 0x10, no
    /// prefix 0x20, show text 0x40, whole drop down 0x80.
    style: u8,
    zeros: [u8; WORD - 2],
    data: Word,
    text: Long,
}
as_large!(Given: 20, 32);
#[derive(Clone)]
struct Tool {
    given: Given,
    words: Vec<u16>,
    /// As the program set it, or 0.
    width: i32,
    place: Place,
}
#[derive(Default)]
struct Tools {
    all: Vec<Tool>,
    lists: [Word; 3],
    /// Of its own from bitmaps, and how many pictures were added.
    own: bool,
    added: i32,
    picture: Point,
    button: Point,
    font: Word,
    strings: Vec<Vec<u16>>,
    hot: Option<usize>,
    down: Option<usize>,
    tips: Word,
    ex: u32,
    indent: i32,
    padding: Point,
    parent: Word,
}
const FLAT: u32 = 0x800;
const LIST: u32 = 0x1000;
fn with_tools<R>(window: Word, f: impl FnOnce(&mut Tools) -> R) -> Option<R> {
    state::<Tools, R>(window, f)
}
/// Where each button is. Answers how large all are.
fn arrange(window: Word) -> Point {
    let style = window::style(window);
    let width = window::client_size(window).0;
    let Some((font, texts)) = with_tools(window, |t| (t.font, t.all.iter().map(|b| b.words.clone()).collect::<Vec<_>>())) else { return (0, 0) };
    let sizes: Vec<Point> = texts.iter().map(|t| if t.is_empty() { (0, 0) } else { measure(font, t) }).collect();
    with_tools(window, |t| {
        let some_text = sizes.iter().any(|s| s.0 > 0);
        let tall = sizes.iter().map(|s| s.1).max().unwrap_or(0);
        let height = if style & LIST != 0 || !some_text { t.picture.1.max(tall) + t.padding.1 } else { t.picture.1 + tall + t.padding.1 + 2 }.max(t.button.1);
        let (mut x, mut y, mut most) = (t.indent, 0, 0);
        for n in 0..t.all.len() {
            let given = t.all[n].given;
            if given.state & 8 != 0 {
                t.all[n].place = Place::new(0, 0, 0, 0);
                continue;
            }
            let drop = if given.style & 8 != 0 && t.ex & 1 != 0 { 14 } else { 0 };
            let own = if t.all[n].width != 0 {
                t.all[n].width
            } else if given.style & 1 != 0 {
                // A separator's picture is its width.
                if given.picture > 0 { given.picture } else { 8 }
            } else if given.style & 0x10 != 0 || style & LIST != 0 {
                let picture = if given.picture == -2 { 0 } else { t.picture.0 };
                let words = sizes[n].0;
                let inner = if style & LIST == 0 { picture.max(words) } else if words > 0 { picture + words + 6 } else { picture };
                inner + t.padding.0 + drop
            } else {
                t.button.0.max(t.picture.0 + t.padding.0).max(if style & LIST == 0 { sizes[n].0 + 6 } else { 0 }) + drop
            };
            // TBSTYLE_WRAPABLE
            if style & 0x200 != 0 && x + own > width && x > t.indent {
                (x, y) = (t.indent, y + height);
            }
            t.all[n].place = Place::sized(x, y, own, height);
            x += own;
            most = most.max(x);
            if given.state & 32 != 0 {
                (x, y) = (t.indent, y + height);
            }
        }
        (most, y + height)
    }).unwrap_or((0, 0))
}
fn place_tools(window: Word) {
    let size = arrange(window);
    let style = window::style(window);
    if style & 4 != 0 {
        window::invalidate(window, None, false);
        return;
    }
    let parent = window::client_size(window::get_ancestor(window, 1));
    let border = if style & 0x40 != 0 { 0 } else { 2 };
    let tall = size.1 + border + 2;
    let place = window::place_of(window);
    // CCS_NOPARENTALIGN keeps its corner; CCS_BOTTOM goes below.
    if style & 8 != 0 {
        window::set_place(window, 0, 0, 0, place.width(), tall, window::NOMOVE | window::NOZORDER | window::NOACTIVATE);
    } else {
        window::set_place(window, 0, 0, if style & 3 == 3 { parent.1 - tall } else { 0 }, parent.0, tall, window::NOZORDER | window::NOACTIVATE);
    }
    window::invalidate(window, None, false);
}
fn top_of(window: Word) -> i32 {
    if window::style(window) & 0x44 != 0 { 0 } else { 2 }
}
fn tool_at(window: Word, at: Point) -> Option<usize> {
    let top = top_of(window);
    with_tools(window, |t| t.all.iter().position(|b| b.given.state & 8 == 0 && b.given.style & 1 == 0 && b.place.holds(at.0, at.1 - top))).flatten()
}
fn by_command(window: Word, id: Word) -> Option<usize> {
    with_tools(window, |t| t.all.iter().position(|b| b.given.command == id as i32)).flatten()
}
/// NMTBCUSTOMDRAW for programs that draw some of it themselves: answered only
/// with what the whole bar is drawn like.
fn draw_tools(window: Word, dc: Word, all: Place) {
    let style = window::style(window);
    gdi::fill_dressed(dc, all, 0xf0f0f0);
    // TBSTYLE_TRANSPARENT: what is under it comes from its parent, if that paints anything.
    if style & 0x8000 != 0 {
        send(window::get_ancestor(window, 1), wm::ERASEBKGND, dc, 0);
    }
    if top_of(window) != 0 {
        gdi::fill_dressed(dc, Place::new(0, 0, all.right, 1), 0xd7d7d7);
    }
    let top = top_of(window);
    let Some((tools, lists, hot, down, font, size, ex)) = with_tools(window, |t| (t.all.clone(), t.lists, t.hot, t.down, t.font, t.picture, t.ex)) else { return };
    use_font(dc, font);
    for (n, tool) in tools.iter().enumerate() {
        let Tool { given, words, place, .. } = tool;
        if given.state & 8 != 0 || place.right <= place.left {
            continue;
        }
        let place = Place { top: place.top + top, bottom: place.bottom + top, ..*place };
        if given.style & 1 != 0 {
            if style & FLAT != 0 {
                let x = (place.left + place.right) / 2;
                gdi::fill_dressed(dc, Place::new(x, place.top + 3, x + 1, place.bottom - 3), 0xc8c8c8);
            }
            continue;
        }
        let (on, enabled) = (given.state & 1 != 0, given.state & 4 != 0);
        let pressed = given.state & 2 != 0 || down == Some(n) && hot == Some(n);
        let (frame, field) = if pressed { (0x7ab0dc, 0xbfdcf3) } else if on { (0x7ab0dc, 0xd3e7f7) } else if hot == Some(n) && enabled { (0xa8cbe8, 0xe3f0fa) } else { (0, 0) };
        if frame != 0 {
            gdi::fill_dressed(dc, place, frame);
            gdi::fill_dressed(dc, place.grown(-1, -1), field);
        }
        let drops = given.style & 8 != 0 && ex & 1 != 0;
        let inner = if drops { Place { right: place.right - 14, ..place } } else { place };
        let (list, look) = if enabled { (if hot == Some(n) && lists[1] != 0 { lists[1] } else { lists[0] }, Look::Plain) } else if lists[2] != 0 { (lists[2], Look::Plain) } else { (lists[0], Look::Grey) };
        let beside = style & LIST != 0;
        let has_picture = given.picture >= 0 && list != 0;
        let text = if words.is_empty() { (0, 0) } else { gdi::extent(dc, words) };
        let y = if beside || text.1 == 0 { inner.top + (inner.height() - size.1) / 2 } else { inner.top + 3 };
        let x = if beside && text.0 > 0 { inner.left + 4 } else { inner.left + (inner.width() - size.0) / 2 };
        if has_picture {
            draw_from(list, given.picture & 0xffff, dc, (x, y), look);
        }
        if !words.is_empty() {
            gdi::set_text_colour(dc, gdi::system(if enabled { 18 } else { 17 }));
            let mut to = if beside { Place { left: if has_picture { x + size.0 + 3 } else { x }, ..inner } } else { Place { top: y + if has_picture { size.1 + 1 } else { 0 }, ..inner } };
            user::draw_text(dc, words, &mut to, if beside { 0x24 } else { 0x21 } | if given.style & 0x20 != 0 { 0x800 } else { 0 });
        }
        if drops || given.style & 0x80 != 0 {
            let x = place.right - 10;
            let y = (place.top + place.bottom) / 2 - 1;
            (0..3).for_each(|k| {
                gdi::fill_dressed(dc, Place::new(x + k, y + k, x + 5 - k, y + k + 1), if enabled { 0x404040 } else { 0xa0a0a0 });
            });
        }
    }
}
/// NMTOOLBAR
#[repr(C)]
struct AboutTool {
    head: Head,
    item: i32,
    button: Given,
    count: i32,
    text: Word,
    place: Place,
}
as_large!(AboutTool: 60, 96);
fn about_tool(window: Word, code: i32, n: usize) -> AboutTool {
    let (given, place) = with_tools(window, |t| t.all.get(n).map(|b| (b.given, b.place))).flatten().unwrap_or((Given { picture: 0, command: 0, state: 0, style: 0, zeros: [0; WORD - 2], data: 0, text: 0 }, Place::new(0, 0, 0, 0)));
    AboutTool { head: head(window, code), item: given.command, button: given, count: 0, text: 0, place }
}
fn set_state(window: Word, n: usize, change: impl FnOnce(u8) -> u8) {
    let top = top_of(window);
    let place = with_tools(window, |t| {
        let tool = t.all.get_mut(n)?;
        let new = change(tool.given.state);
        (mem::replace(&mut tool.given.state, new) != new).then_some(tool.place)
    }).flatten();
    if let Some(p) = place {
        window::invalidate(window, Some(wolfos_winpe::draw::Region::of(Place { top: p.top + top, bottom: p.bottom + top, ..p })), false);
    }
}
fn check(window: Word, n: usize, on: bool) {
    set_state(window, n, |s| if on { s | 1 } else { s & !1 });
    let Some(all) = with_tools(window, |t| t.all.iter().map(|b| b.given.style).collect::<Vec<_>>()) else { return };
    // A group is what is next to each other.
    if on && all.get(n).is_some_and(|s| s & 6 == 6) {
        let before = (0..n).rev().take_while(|&k| all[k] & 4 != 0);
        let after = (n + 1..all.len()).take_while(|&k| all[k] & 4 != 0);
        before.chain(after).collect::<Vec<_>>().into_iter().for_each(|k| set_state(window, k, |s| s & !1));
    }
}
fn set_hot(window: Word, to: Option<usize>) {
    let old = with_tools(window, |t| mem::replace(&mut t.hot, to)).flatten();
    if old != to {
        window::invalidate(window, None, false);
    }
}
/// Words by a number: a string of its own, or one of the program's memory.
fn words_of(window: Word, text: Long, wide: bool) -> Vec<u16> {
    if text == -1 || text == 0 && with_tools(window, |t| t.strings.is_empty()) != Some(false) {
        return Vec::new();
    }
    if text as Word >> 16 == 0 {
        return with_tools(window, |t| t.strings.get(text as usize).cloned()).flatten().unwrap_or_default();
    }
    text_at(text as Word, wide)
}
fn insert_tools(window: Word, at: usize, count: usize, from: Word, wide: bool) {
    for n in 0..count {
        let given = get((from as *const Given).wrapping_add(n));
        let words = if given.style & 1 != 0 { Vec::new() } else { words_of(window, given.text, wide) };
        with_tools(window, |t| {
            let at = (at + n).min(t.all.len());
            t.all.insert(at, Tool { given, words, width: 0, place: Place::new(0, 0, 0, 0) });
        });
    }
    arrange(window);
    window::invalidate(window, None, false);
}
/// Several texts, one after the other, or a resource whose first letter parts them.
fn add_strings(window: Word, module: Word, from: Word, wide: bool) -> Long {
    let mut new: Vec<Vec<u16>> = Vec::new();
    if module != 0 {
        if let Some(text) = sign::string(module, from as u32).filter(|t| !t.is_empty()) {
            new = text[1..].split(|&u| u == text[0]).filter(|t| !t.is_empty()).map(<[u16]>::to_vec).collect();
        }
    } else {
        let mut at = from;
        loop {
            let size = if wide { 2 * units(at as *const u16).len() + 2 } else { crate::text::bytes(at as *const u8).len() + 1 };
            let one = text_at(at, wide);
            if one.is_empty() {
                break;
            }
            new.push(one);
            at += size as Word;
        }
    }
    with_tools(window, |t| {
        let first = t.strings.len();
        t.strings.extend(new);
        first as Long
    }).unwrap_or(-1)
}
/// TBADDBITMAP: a module (0: a bitmap by its handle; -1: Windows' own).
fn add_bitmap(window: Word, count: i32, module: Long, id: Word) -> Long {
    let Some((size, list, added)) = with_tools(window, |t| {
        if t.picture == (0, 0) {
            t.picture = (16, 15);
        }
        (t.picture, if t.own { t.lists[0] } else { 0 }, t.added)
    }) else { return -1 };
    if module == -1 {
        // IDB_STD_* and IDB_VIEW_*: pictures of Windows, which are not here.
        return -1;
    }
    let bitmap = if module == 0 { id } else { sign::load_bitmap(module as Word, &Name::Number(id as u16)) };
    let list = if list != 0 { list } else {
        let list = list_create(size.0, size.1, 0x20, count, 4);
        with_tools(window, |t| (t.lists[0], t.own) = (list, true));
        list
    };
    let first = list_add_masked(list, bitmap, 0xc0_c0c0);
    if module != 0 {
        gdi::delete_object(bitmap);
    }
    if first < 0 {
        return -1;
    }
    with_tools(window, |t| t.added = added + count);
    first.into()
}
/// Run a button's list below it: the program shows a menu.
fn dropped(window: Word, n: usize) -> Long {
    // TBN_DROPDOWN
    let mut about = about_tool(window, -710, n);
    tell(window, &mut about)
}
extern "win64" fn tools(window: Word, what: u32, w: Word, l: Long) -> Long {
    let tool = |id: Word| by_command(window, id);
    let given = |n: Option<usize>| n.and_then(|n| with_tools(window, |t| t.all.get(n).map(|b| b.given)).flatten());
    let bit = |id: Word, bit: u8| Long::from(given(by_command(window, id)).is_some_and(|g| g.state & bit != 0));
    let set = |bit: u8, on: bool| {
        let n = by_command(window, w);
        if let Some(n) = n {
            set_state(window, n, |s| if on { s | bit } else { s & !bit });
        }
        Long::from(n.is_some())
    };
    match what {
        wm::NCCREATE => {
            window::with(window, |v| v.state = Some(Box::new(Tools { picture: (16, 15), button: (23, 22), padding: (7, 6), ..Tools::default() })));
        }
        wm::CREATE => {
            if window::style(window) & 0x100 != 0 {
                // TBSTYLE_TOOLTIPS
                let made = window::make(New { ex: 0, class: "tooltips_class32", text: &[], style: ws::POPUP, place: (0, 0, 0, 0), parent: window, menu: 0, instance: 0, with: 0 });
                with_tools(window, |t| t.tips = made);
            }
            return 0;
        }
        wm::NCDESTROY => {
            if let Some((list, true)) = with_tools(window, |t| (t.lists[0], t.own)) {
                list_destroy(list);
            }
        }
        wm::SIZE => {
            if window::style(window) & 4 == 0 && w != Word::MAX {
                place_tools(window);
            } else {
                arrange(window);
            }
            return 0;
        }
        wm::ERASEBKGND => return 1,
        wm::PAINT | wm::PRINTCLIENT => return painted(window, w, |dc, all| draw_tools(window, dc, all)),
        wm::SETFONT => {
            with_tools(window, |t| t.font = w);
            arrange(window);
            window::invalidate(window, None, false);
            return 0;
        }
        wm::GETFONT => return with_tools(window, |t| t.font as Long).unwrap_or(0),
        wm::MOUSEMOVE => {
            let at = unpair(l);
            let on = tool_at(window, at);
            set_hot(window, on);
            message::track_mouse(&mut message::Track { size: size_of::<message::Track>() as u32, flags: 2, window, time: 0 });
            let tips = with_tools(window, |t| t.tips).unwrap_or(0);
            if tips != 0 {
                let about = on.and_then(|n| with_tools(window, |t| t.all.get(n).map(|b| (b.given.command as Word, b.place))).flatten());
                over_tool(tips, window, about);
            }
            return 0;
        }
        wm::MOUSELEAVE => {
            if with_tools(window, |t| t.down.is_none()) == Some(true) {
                set_hot(window, None);
            }
            return 0;
        }
        wm::LBUTTONDOWN | wm::LBUTTONDBLCLK => {
            let at = unpair(l);
            let Some(n) = tool_at(window, at) else {
                // CCS_ADJUSTABLE would let the person move them; not here.
                click(window, if what == wm::LBUTTONDOWN { -2 } else { -3 }, -1, 0, l);
                return 0;
            };
            let Some(g) = given(Some(n)).filter(|g| g.state & 4 != 0) else { return 0 };
            let right = with_tools(window, |t| t.all[n].place.right).unwrap_or(0);
            if g.style & 0x80 != 0 || g.style & 8 != 0 && (with_tools(window, |t| t.ex & 1 == 0) == Some(true) || at.0 >= right - 14) {
                set_state(window, n, |s| s | 2);
                window::update(window);
                dropped(window, n);
                set_state(window, n, |s| s & !2);
                return 0;
            }
            with_tools(window, |t| (t.down, t.hot) = (Some(n), Some(n)));
            message::set_capture(window);
            window::invalidate(window, None, false);
            // TBN_BEGINDRAG
            tell(window, &mut about_tool(window, -701, n));
            return 0;
        }
        wm::LBUTTONUP => {
            let Some(n) = with_tools(window, |t| t.down.take()).flatten() else { return 0 };
            message::release_capture();
            window::invalidate(window, None, false);
            tell(window, &mut about_tool(window, -702, n));
            if tool_at(window, unpair(l)) == Some(n) && let Some(g) = given(Some(n)) {
                if g.style & 2 != 0 {
                    // In a group one is always on.
                    check(window, n, g.style & 4 != 0 || g.state & 1 == 0);
                }
                let to = with_tools(window, |t| t.parent).filter(|&p| p != 0).unwrap_or(window::get_ancestor(window, 1));
                send(to, wm::COMMAND, g.command as Word & 0xffff, window as Long);
                if window::is_window(window) != 0 {
                    click(window, -2, g.command.into(), g.data as Long, l);
                }
            }
            return 0;
        }
        wm::CAPTURECHANGED => {
            if with_tools(window, |t| t.down.take()).flatten().is_some() {
                window::invalidate(window, None, false);
            }
            return 0;
        }
        0x205 => {
            let on = tool_at(window, unpair(l));
            let about = given(on);
            // NM_RCLICK; what nobody took becomes a menu's message
            if click(window, -5, about.map_or(-1, |g| g.command.into()), about.map_or(0, |g| g.data as Long), l) != 0 {
                return 0;
            }
        }
        0x401 => return set(4, l & 0xffff != 0),
        0x402 => {
            if let Some(n) = tool(w) {
                check(window, n, l & 0xffff != 0);
            }
            return tool(w).is_some().into();
        }
        0x403 => return set(2, l & 0xffff != 0),
        0x404 => {
            let done = set(8, l & 0xffff != 0);
            arrange(window);
            window::invalidate(window, None, false);
            return done;
        }
        0x405 => return set(16, l & 0xffff != 0),
        0x409 => return bit(w, 4),
        0x40a => return bit(w, 1),
        0x40b => return bit(w, 2),
        0x40c => return bit(w, 8),
        0x411 => {
            let n = tool(w);
            if let Some(n) = n {
                set_state(window, n, |_| l as u8);
                arrange(window);
            }
            return n.is_some().into();
        }
        0x412 => return given(tool(w)).map_or(-1, |g| g.state.into()),
        0x413 => {
            let (module, id) = (get(l as *const Long), get((l as *const Word).wrapping_add(1)));
            return add_bitmap(window, w as i32, module, id);
        }
        0x414 | 0x444 | 0x415 | 0x443 => {
            let end = with_tools(window, |t| t.all.len()).unwrap_or(0);
            if matches!(what, 0x414 | 0x444) {
                insert_tools(window, end, (w as usize).min(1000), l as Word, what == 0x444);
            } else {
                insert_tools(window, (w as usize).min(end), 1, l as Word, what == 0x443);
            }
            return 1;
        }
        0x416 => {
            let done = with_tools(window, |t| ((w as usize) < t.all.len()).then(|| t.all.remove(w as usize)).is_some()).unwrap_or(false);
            with_tools(window, |t| (t.hot, t.down) = (None, None));
            arrange(window);
            window::invalidate(window, None, false);
            return done.into();
        }
        0x417 => {
            let found = given(Some(w as usize));
            if let Some(g) = found {
                put(l as *mut Given, g);
            }
            return found.is_some().into();
        }
        0x418 => return with_tools(window, |t| t.all.len() as Long).unwrap_or(0),
        0x419 => return tool(w).map_or(-1, |n| n as Long),
        0x41c | 0x44d => return add_strings(window, w, l as Word, what == 0x44d),
        0x41d | 0x433 => {
            let n = if what == 0x41d { Some(w as usize) } else { tool(w) };
            let place = n.and_then(|n| with_tools(window, |t| t.all.get(n).filter(|b| b.given.state & 8 == 0).map(|b| b.place)).flatten());
            if let Some(p) = place {
                let top = top_of(window);
                put(l as *mut Place, Place { top: p.top + top, bottom: p.bottom + top, ..p });
            }
            return place.is_some().into();
        }
        // The size of its records: there is only one.
        0x41e => return 0,
        0x41f | 0x420 => {
            let size = unpair(l);
            with_tools(window, |t| if what == 0x41f { t.button = size } else { t.picture = size });
            arrange(window);
            return 1;
        }
        0x421 => {
            place_tools(window);
            return 0;
        }
        0x423 => return with_tools(window, |t| t.tips as Long).unwrap_or(0),
        0x424 => {
            with_tools(window, |t| t.tips = w);
            return 0;
        }
        0x425 => return with_tools(window, |t| mem::replace(&mut t.parent, w) as Long).unwrap_or(0),
        0x428 => {
            let mut rows: Vec<i32> = with_tools(window, |t| t.all.iter().map(|b| b.place.top).collect()).unwrap_or_default();
            rows.dedup();
            return rows.len().max(1) as Long;
        }
        0x42a => {
            with_tools(window, |t| t.all.get_mut(w as usize).map(|b| b.given.command = l as i32));
            return 1;
        }
        0x42b => {
            let n = tool(w);
            if let Some(n) = n {
                with_tools(window, |t| t.all[n].given.picture = l as i32);
                window::invalidate(window, None, false);
            }
            return n.is_some().into();
        }
        0x42c => return given(tool(w)).map_or(0, |g| g.picture.into()),
        0x42f => {
            with_tools(window, |t| t.indent = w as i32);
            arrange(window);
            return 1;
        }
        0x430 | 0x434 | 0x436 => {
            let which = [0x430, 0x434, 0x436].iter().position(|m| *m == what).unwrap_or(0);
            let size = with_list(l as Word, |i| i.size);
            let old = with_tools(window, |t| {
                if which == 0 {
                    t.own = false;
                    if let Some(size) = size {
                        t.picture = size;
                    }
                }
                mem::replace(&mut t.lists[which], l as Word)
            }).unwrap_or(0);
            arrange(window);
            window::invalidate(window, None, false);
            return old as Long;
        }
        0x431 | 0x435 | 0x437 => return with_tools(window, |t| t.lists[[0x431, 0x435, 0x437].iter().position(|m| *m == what).unwrap_or(0)] as Long).unwrap_or(0),
        0x438 => {
            window::with(window, |v| v.style = l as u32);
            arrange(window);
            window::invalidate(window, None, false);
            return 0;
        }
        0x439 => return window::style(window) as Long,
        0x43a => {
            arrange(window);
            return with_tools(window, |t| {
                let place = t.all.iter().find(|b| b.given.style & 1 == 0).map(|b| b.place);
                place.map_or(pair(t.button.0, t.button.1), |p| pair(p.width(), p.height()))
            }).unwrap_or(0);
        }
        0x43b => {
            let (least, most) = unpair(l);
            with_tools(window, |t| t.button.0 = t.button.0.clamp(least, most.max(least)));
            arrange(window);
            return 1;
        }
        // TBBUTTONINFO: size, mask, id, picture, state, style, width, data, text, room
        0x43f | 0x440 | 0x441 | 0x442 => {
            let (is_wide, sets) = (matches!(what, 0x43f | 0x440), matches!(what, 0x440 | 0x442));
            let at = l as *mut u8;
            let mask = get(at.wrapping_add(4).cast::<u32>());
            let n = if mask & 0x8000_0000 != 0 { Some(w as usize) } else { tool(w) };
            let Some((n, mut g)) = n.and_then(|n| Some((n, given(Some(n))?))) else { return if sets { 0 } else { -1 } };
            if !sets {
                if mask & 1 != 0 { put(at.wrapping_add(12).cast(), g.picture) }
                if mask & 2 != 0 {
                    let words = with_tools(window, |t| t.all[n].words.clone()).unwrap_or_default();
                    text_to(&words, get(at.wrapping_add(either(32, 24)).cast()), get(at.wrapping_add(either(40, 28)).cast::<i32>()).max(0) as usize, is_wide);
                }
                if mask & 4 != 0 { put(at.wrapping_add(16), g.state) }
                if mask & 8 != 0 { put(at.wrapping_add(17), g.style) }
                if mask & 0x10 != 0 { put(at.wrapping_add(either(24, 20)).cast(), g.data) }
                if mask & 0x20 != 0 { put(at.wrapping_add(8).cast(), g.command) }
                if mask & 0x40 != 0 { put(at.wrapping_add(18).cast(), with_tools(window, |t| t.all[n].place.width()).unwrap_or(0) as u16) }
                return n as Long;
            }
            if mask & 1 != 0 { g.picture = get(at.wrapping_add(12).cast()) }
            if mask & 4 != 0 { g.state = get(at.wrapping_add(16)) }
            if mask & 8 != 0 { g.style = get(at.wrapping_add(17)) }
            if mask & 0x10 != 0 { g.data = get(at.wrapping_add(either(24, 20)).cast()) }
            if mask & 0x20 != 0 { g.command = get(at.wrapping_add(8).cast()) }
            let words = (mask & 2 != 0).then(|| text_at(get(at.wrapping_add(either(32, 24)).cast()), is_wide));
            with_tools(window, |t| {
                let tool = &mut t.all[n];
                tool.given = g;
                if mask & 0x40 != 0 { tool.width = get(at.wrapping_add(18).cast::<u16>()).into() }
                if let Some(words) = words { tool.words = words }
            });
            arrange(window);
            window::invalidate(window, None, false);
            return 1;
        }
        0x445 => return tool_at(window, get(l as *const Point)).map_or(-1, |n| n as Long),
        0x42d | 0x44b => {
            let Some(words) = tool(w).and_then(|n| with_tools(window, |t| t.all[n].words.clone())) else { return -1 };
            if l != 0 {
                text_to(&words, l as Word, words.len() * 3 + 1, what == 0x44b);
            }
            return words.len() as Long;
        }
        0x447 => return with_tools(window, |t| t.hot.map_or(-1, |n| n as Long)).unwrap_or(-1),
        0x448 => {
            set_hot(window, usize::try_from(w as i32).ok());
            return -1;
        }
        0x453 => {
            put(l as *mut Point, arrange(window));
            return 1;
        }
        0x454 => {
            let mask = if w != 0 { w as u32 } else { u32::MAX };
            let old = with_tools(window, |t| {
                let new = t.ex & !mask | l as u32 & mask;
                mem::replace(&mut t.ex, new)
            }).unwrap_or(0);
            arrange(window);
            window::invalidate(window, None, false);
            return old as Long;
        }
        0x455 => return with_tools(window, |t| t.ex as Long).unwrap_or(0),
        0x456 => return with_tools(window, |t| pair(t.padding.0, t.padding.1)).unwrap_or(0),
        0x457 => {
            let old = with_tools(window, |t| mem::replace(&mut t.padding, unpair(l))).unwrap_or((0, 0));
            arrange(window);
            return pair(old.0, old.1);
        }
        0x463 => {
            let size = arrange(window);
            let at = l as *mut Point;
            let old = get(at);
            put(at, if w != 0 { (old.0, size.1) } else { (size.0, old.1) });
            return 1;
        }
        _ => {}
    }
    window::default_w(window, what, w, l)
}
/// CreateToolbarEx
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn tools_create(parent: Word, style: u32, id: u32, count: i32, module: Long, bitmap: Word, buttons: Word, many: i32, width: i32, height: i32, pictures: i32, tall: i32, _size: u32) -> Word {
    let window = window::make(New { ex: 0, class: "ToolbarWindow32", text: &[], style: style | ws::CHILD, place: (0, 0, 100, 30), parent, menu: id.into(), instance: 0, with: 0 });
    if window == 0 {
        return 0;
    }
    if pictures > 0 {
        send(window, 0x420, 0, pair(pictures, tall));
    }
    if width > 0 {
        send(window, 0x41f, 0, pair(width, height));
    }
    if count > 0 {
        add_bitmap(window, count, module, bitmap);
    }
    if many > 0 {
        send(window, 0x444, many as Word, buttons as Long);
    }
    window
}

// A bar that holds others.

struct Band {
    /// RBBS_*: break 1, hidden 8, no grip 0x100, chevron 0x200, fixed 2.
    style: u32,
    text: Vec<u16>,
    child: Word,
    least: Point,
    width: i32,
    ideal: i32,
    id: u32,
    data: Long,
    head: i32,
    place: Place,
}
struct Bands {
    all: Vec<Band>,
    font: Word,
    height: i32,
}
fn with_bands<R>(window: Word, f: impl FnOnce(&mut Bands) -> R) -> Option<R> {
    state::<Bands, R>(window, f)
}
/// Rows of bands; each row's last one takes what is left.
fn place_bands(window: Word) {
    let width = window::client_size(window).0;
    let Some(font) = with_bands(window, |b| b.font) else { return };
    let texts: Vec<Vec<u16>> = with_bands(window, |b| b.all.iter().map(|v| v.text.clone()).collect()).unwrap_or_default();
    let words: Vec<i32> = texts.iter().map(|t| if t.is_empty() { 0 } else { measure(font, t).0 + 6 }).collect();
    let (height, children) = with_bands(window, |b| {
        let mut rows: Vec<Vec<usize>> = Vec::new();
        let mut x = 0;
        for n in 0..b.all.len() {
            let band = &mut b.all[n];
            if band.style & 8 != 0 {
                band.place = Place::new(0, 0, 0, 0);
                continue;
            }
            band.head = if band.style & 0x100 != 0 { 2 } else { 9 } + words[n];
            let least = band.head + band.least.0;
            if rows.is_empty() || band.style & 1 != 0 || x + least > width {
                rows.push(Vec::new());
                x = 0;
            }
            if let Some(row) = rows.last_mut() {
                row.push(n);
            }
            x += band.width.max(least);
        }
        let mut y = 0;
        let mut children = Vec::new();
        for row in rows {
            let tall = row.iter().map(|&n| b.all[n].least.1).max().unwrap_or(0).max(18) + 4;
            let mut x = 0;
            for (k, &n) in row.iter().enumerate() {
                // Those after it need at least their least.
                let after: i32 = row[k + 1..].iter().map(|&m| b.all[m].head + b.all[m].least.0).sum();
                let band = &mut b.all[n];
                let own = if k + 1 == row.len() { width - x } else { band.width.max(band.head + band.least.0).min((width - x - after).max(0)) };
                band.place = Place::sized(x, y, own, tall);
                if band.child != 0 {
                    let high = if band.least.1 > 0 { band.least.1 } else { tall - 4 };
                    children.push((band.child, x + band.head, y + (tall - high) / 2, (own - band.head - 2).max(0), high));
                }
                x += own;
            }
            y += tall;
        }
        (mem::replace(&mut b.height, y) != y, children)
    }).unwrap_or((false, Vec::new()));
    for (child, x, y, wide, high) in children {
        window::set_place(child, 0, x, y, wide, high, window::NOZORDER | window::NOACTIVATE);
    }
    window::invalidate(window, None, false);
    if height {
        let tall = with_bands(window, |b| b.height).unwrap_or(0);
        let place = window::place_of(window);
        if window::style(window) & 4 == 0 {
            window::set_place(window, 0, 0, 0, place.width(), tall + 2, window::NOMOVE | window::NOZORDER | window::NOACTIVATE);
        }
        // RBN_HEIGHTCHANGE
        notify(window, -831);
    }
}
fn draw_bands(window: Word, dc: Word, all: Place) {
    gdi::fill_dressed(dc, all, 0xf0f0f0);
    let Some(font) = with_bands(window, |b| b.font) else { return };
    use_font(dc, font);
    let bands: Vec<(Place, u32, Vec<u16>)> = with_bands(window, |b| b.all.iter().filter(|b| b.style & 8 == 0).map(|b| (b.place, b.style, b.text.clone())).collect()).unwrap_or_default();
    for (place, look, text) in bands {
        if look & 0x100 == 0 {
            for y in (place.top + 4..place.bottom - 4).step_by(3) {
                gdi::fill_dressed(dc, Place::sized(place.left + 3, y, 2, 2), 0xb4b4b4);
            }
        }
        if !text.is_empty() {
            user::draw_text(dc, &text, &mut Place { left: place.left + if look & 0x100 == 0 { 9 } else { 2 }, ..place }, 0x824);
        }
        gdi::fill_dressed(dc, Place::new(place.left, place.bottom - 1, place.right, place.bottom), 0xe0e0e0);
    }
}
/// REBARBANDINFO: size, mask, style, colours, text at 24, room, picture 36,
/// child 40, least 48 and 52, width 56, back 64, id 72, then child's height 76,
/// most 80, by 84, ideal 88, data 96, head 104.
fn read_band(from: *const u8, band: &mut Band, wide: bool) {
    let word = |n: usize| get(from.wrapping_add(n).cast::<u32>());
    let size = word(0);
    let mask = word(4);
    if mask & 1 != 0 { band.style = word(8) }
    if mask & 4 != 0 { band.text = text_at(get(from.wrapping_add(either(24, 20)).cast()), wide) }
    if mask & 0x10 != 0 { band.child = get(from.wrapping_add(either(40, 32)).cast()) }
    if mask & 0x20 != 0 { band.least = (word(either(48, 36)) as i32, word(either(52, 40)) as i32) }
    if mask & 0x40 != 0 { band.width = word(either(56, 44)) as i32 }
    if mask & 0x100 != 0 { band.id = word(either(72, 52)) }
    if mask & 0x200 != 0 && size >= either(92, 72) { band.ideal = word(either(88, 68)) as i32 }
    if mask & 0x400 != 0 && size >= either(104, 76) { band.data = get(from.wrapping_add(either(96, 72)).cast()) }
}
extern "win64" fn bands(window: Word, what: u32, w: Word, l: Long) -> Long {
    match what {
        wm::NCCREATE => {
            window::with(window, |v| v.state = Some(Box::new(Bands { all: Vec::new(), font: 0, height: 0 })));
        }
        wm::ERASEBKGND => return 1,
        wm::PAINT | wm::PRINTCLIENT => return painted(window, w, |dc, all| draw_bands(window, dc, all)),
        wm::SETFONT => {
            with_bands(window, |b| b.font = w);
            return 0;
        }
        wm::GETFONT => return with_bands(window, |b| b.font as Long).unwrap_or(0),
        // Without CCS_NORESIZE it knows itself how high it is, and without
        // CCS_NOPARENTALIGN how wide.
        wm::WINDOWPOSCHANGING if window::style(window) & 4 == 0 => {
            let at = l as *mut i32;
            if window::style(window) & 8 == 0 {
                put(at.wrapping_add(either(6, 4)), window::client_size(window::get_ancestor(window, 1)).0);
            }
            if let Some(tall) = with_bands(window, |b| b.height).filter(|&h| h > 0) {
                put(at.wrapping_add(either(7, 5)), tall + 2);
            }
            return 0;
        }
        wm::SIZE => {
            // Without CCS_NORESIZE it takes the parent's width.
            let (parent, own) = (window::client_size(window::get_ancestor(window, 1)).0, window::place_of(window));
            if window::style(window) & 0xc == 0 && own.width() != parent {
                window::set_place(window, 0, 0, 0, parent, own.height(), window::NOZORDER | window::NOACTIVATE);
            } else {
                place_bands(window);
            }
            return 0;
        }
        // What the bars in it say goes on to who owns it.
        wm::NOTIFY | wm::COMMAND | wm::DRAWITEM | wm::MEASUREITEM => return send(window::get_ancestor(window, 1), what, w, l),
        // RB_INSERTBAND, SETBANDINFO, GETBANDINFO in both kinds
        0x401 | 0x40a => {
            let mut band = Band { style: 0, text: Vec::new(), child: 0, least: (0, 0), width: 0, ideal: 0, id: 0, data: 0, head: 0, place: Place::new(0, 0, 0, 0) };
            read_band(l as *const u8, &mut band, what == 0x40a);
            if band.child != 0 {
                window::set_parent(band.child, window);
                if band.style & 8 == 0 {
                    window::show_window_as(band.child, 5);
                }
            }
            with_bands(window, |b| {
                let at = (w as usize).min(b.all.len());
                b.all.insert(at, band);
            });
            place_bands(window);
            return 1;
        }
        0x406 | 0x40b => {
            let done = with_bands(window, |b| b.all.get_mut(w as usize).map(|band| read_band(l as *const u8, band, what == 0x40b))).flatten().is_some();
            place_bands(window);
            return done.into();
        }
        0x41c | 0x41d => {
            let at = l as *mut u8;
            let mask = get(at.wrapping_add(4).cast::<u32>());
            return with_bands(window, |b| {
                let Some(band) = b.all.get(w as usize) else { return 0 };
                if mask & 1 != 0 { put(at.wrapping_add(8).cast(), band.style) }
                if mask & 0x10 != 0 { put(at.wrapping_add(either(40, 32)).cast(), band.child) }
                if mask & 0x20 != 0 { put(at.wrapping_add(either(48, 36)).cast(), band.least) }
                if mask & 0x40 != 0 { put(at.wrapping_add(either(56, 44)).cast(), band.width) }
                if mask & 0x100 != 0 { put(at.wrapping_add(either(72, 52)).cast(), band.id) }
                if mask & 0x200 != 0 { put(at.wrapping_add(either(88, 68)).cast(), band.ideal) }
                if mask & 0x400 != 0 { put(at.wrapping_add(either(96, 72)).cast(), band.data) }
                1
            }).unwrap_or(0);
        }
        0x402 => {
            let done = with_bands(window, |b| ((w as usize) < b.all.len()).then(|| b.all.remove(w as usize)).is_some()).unwrap_or(false);
            place_bands(window);
            return done.into();
        }
        0x403 => {
            // REBARINFO: only a list of pictures, which bands do not use here.
            return 0;
        }
        0x404 => return Long::from(get(l as *const u32) != 0),
        0x409 => {
            let place = with_bands(window, |b| b.all.get(w as usize).map(|b| b.place)).flatten();
            if let Some(place) = place {
                put(l as *mut Place, place);
            }
            return place.is_some().into();
        }
        0x40c => return with_bands(window, |b| b.all.len() as Long).unwrap_or(0),
        0x40d => {
            let mut rows: Vec<i32> = with_bands(window, |b| b.all.iter().map(|b| b.place.top).collect()).unwrap_or_default();
            rows.dedup();
            return rows.len() as Long;
        }
        0x40e => return with_bands(window, |b| b.all.get(w as usize).map_or(0, |b| b.place.height().into())).unwrap_or(0),
        0x410 => return with_bands(window, |b| b.all.iter().position(|b| b.id == w as u32).map_or(-1, |n| n as Long)).unwrap_or(-1),
        0x41b => return with_bands(window, |b| b.height.into()).unwrap_or(0),
        0x423 => {
            with_bands(window, |b| b.all.get_mut(w as usize).map(|b| b.style = if l != 0 { b.style & !8 } else { b.style | 8 }));
            let child = with_bands(window, |b| b.all.get(w as usize).map_or(0, |b| b.child)).unwrap_or(0);
            if child != 0 {
                window::show_window_as(child, if l != 0 { 5 } else { 0 });
            }
            place_bands(window);
            return 1;
        }
        _ => {}
    }
    window::default_w(window, what, w, l)
}

// How far something is.

struct Progress {
    from: i32,
    to: i32,
    at: i32,
    step: i32,
    /// PBST_*: usual 1, wrong 2, waits 3.
    kind: Long,
    colour: u32,
}
extern "win64" fn progress(window: Word, what: u32, w: Word, l: Long) -> Long {
    let change = |f: &mut dyn FnMut(&mut Progress) -> Long| {
        let old = state::<Progress, _>(window, |p| f(p)).unwrap_or(0);
        window::invalidate(window, None, false);
        old
    };
    match what {
        wm::NCCREATE => {
            window::with(window, |v| v.state = Some(Box::new(Progress { from: 0, to: 100, at: 0, step: 10, kind: 1, colour: 0x06b025 })));
        }
        wm::ERASEBKGND => return 1,
        wm::PAINT | wm::PRINTCLIENT => {
            let Some((from, to, at, kind, colour)) = state::<Progress, _>(window, |p| (p.from, p.to, p.at, p.kind, p.colour)) else { return 0 };
            return painted(window, w, |dc, all| {
                gdi::fill_dressed(dc, all, 0xbcbcbc);
                let inner = all.grown(-1, -1);
                gdi::fill_dressed(dc, inner, 0xe6e6e6);
                let part = |length: i32| (i64::from(length) * (i64::from(at) - i64::from(from)) / (i64::from(to) - i64::from(from)).max(1)) as i32;
                let colour = match kind { 2 => 0xda2626, 3 => 0xdacb26, _ => colour };
                // PBS_VERTICAL
                let done = if window::style(window) & 4 != 0 { Place { top: inner.bottom - part(inner.height()), ..inner } } else { Place { right: inner.left + part(inner.width()), ..inner } };
                gdi::fill_colour(dc, done, colour);
            });
        }
        0x401 | 0x406 => {
            let (from, to) = if what == 0x401 { (l as i32 & 0xffff, l as i32 >> 16 & 0xffff) } else { (w as i32, l as i32) };
            return change(&mut |p| {
                let old = pair(p.from, p.to);
                (p.from, p.to) = (from, to);
                p.at = p.at.clamp(from.min(to), to.max(from));
                old
            });
        }
        0x402 | 0x403 | 0x405 => return change(&mut |p| {
            let new = match what { 0x402 => w as i32, 0x403 => p.at.saturating_add(w as i32), _ => p.at.saturating_add(p.step) };
            // A step beyond the end begins again.
            let new = if what == 0x405 && new > p.to { p.from } else { new };
            mem::replace(&mut p.at, new.clamp(p.from.min(p.to), p.to.max(p.from))).into()
        }),
        0x404 => return change(&mut |p| mem::replace(&mut p.step, w as i32).into()),
        0x407 => return state::<Progress, _>(window, |p| if w != 0 { p.from } else { p.to }.into()).unwrap_or(0),
        0x408 => return state::<Progress, _>(window, |p| p.at.into()).unwrap_or(0),
        0x409 => return change(&mut |p| gdi::colour(mem::replace(&mut p.colour, gdi::colour(l as u32))) as Long),
        0x410 => return change(&mut |p| mem::replace(&mut p.kind, w as Long)),
        0x411 => return state::<Progress, _>(window, |p| p.kind).unwrap_or(0),
        _ => {}
    }
    window::default_w(window, what, w, l)
}

// What is under the pointer, in words.

#[derive(Clone)]
struct Tip {
    /// TTF_*: id is a window 1, center 2, subclass 0x10, track 0x20, absolute 0x80.
    flags: u32,
    window: Word,
    id: Word,
    place: Place,
    text: Text,
}
#[derive(Clone, PartialEq)]
enum Text {
    Is(Vec<u16>),
    /// TTN_GETDISPINFO asks for it.
    Asked,
}
#[derive(Default)]
struct Tips {
    all: Vec<Tip>,
    off: bool,
    /// The one the pointer is on, and the one that is seen.
    on: Option<(Word, Word)>,
    seen: Option<(Word, Word)>,
    words: Vec<u16>,
    most: i32,
    at: Option<Point>,
    font: Word,
}
/// The windows of this kind, which hear of the pointer's moves.
static TIPS: Global<Vec<Word>> = Global::new(Vec::new());
fn with_tips<R>(window: Word, f: impl FnOnce(&mut Tips) -> R) -> Option<R> {
    state::<Tips, R>(window, f)
}
/// TOOLINFO: size, flags, window 8, id 16, place 24, module 40, text 48, data 56.
fn read_tip(from: *const u8, wide: bool) -> Tip {
    let word = |n: usize| get(from.wrapping_add(n).cast::<Word>());
    let text = match word(either(48, 36)) {
        Word::MAX => Text::Asked,
        at if at >> 16 == 0 && at != 0 => Text::Is(sign::string(word(either(40, 32)), at as u32).unwrap_or_default()),
        at => Text::Is(text_at(at, wide)),
    };
    Tip { flags: get(from.wrapping_add(4).cast()), window: word(8), id: word(either(16, 12)), place: get(from.wrapping_add(either(24, 16)).cast()), text }
}
/// NMTTDISPINFO: the text by address 24, room for 80 letters 32, module, flags, data.
fn tip_words(window: Word, tip: &Tip) -> Vec<u16> {
    if let Text::Is(text) = &tip.text {
        return text.clone();
    }
    // Asked from who has the tool, in the kind it takes.
    let wide = {
        let windows = window::all();
        windows.all.get(&tip.window).is_none_or(|w| w.proc.wide)
    };
    let mut about = [0 as Word; 80];
    let record = Head { from: window, id: tip.id, code: if wide { -530 } else { -520 } };
    let at = about.as_mut_ptr();
    put(at.cast(), record);
    let room = at.wrapping_add(4);
    put(at.wrapping_add(3), room as Word);
    let (module_at, flags_at) = if wide { either((24, 200), (44, 180)) } else { either((14, 120), (24, 100)) };
    put(at.cast::<u8>().wrapping_add(flags_at).cast::<u32>(), tip.flags);
    send(tip.window, wm::NOTIFY, tip.id, at as Long);
    let (text, module) = (get(at.wrapping_add(3)), get(at.wrapping_add(module_at)));
    if text >> 16 == 0 && text != 0 { sign::string(module, text as u32).unwrap_or_default() } else { text_at(text, wide) }
}
fn hide_tip(window: Word) {
    let seen = with_tips(window, |t| t.seen.take()).flatten();
    if seen.is_some() {
        window::hide(window);
        // TTN_POP
        notify(window, -522);
    }
}
fn show_tip(window: Word, key: (Word, Word)) {
    let Some(tip) = with_tips(window, |t| t.all.iter().find(|t| (t.window, t.id) == key).cloned()).flatten() else { return };
    let words = tip_words(window, &tip);
    if words.is_empty() {
        return;
    }
    let Some((most, font, at)) = with_tips(window, |t| {
        t.words = words.clone();
        (t.most, t.font, t.at)
    }) else { return };
    let dc = gdi::compatible_dc(0);
    use_font(dc, font);
    // One line, unless a width says that there may be several.
    let mut size = Place::new(0, 0, if most > 0 { most } else { 10_000 }, 0);
    user::draw_text(dc, &words, &mut size, if most > 0 { 0xc10 } else { 0xc20 });
    gdi::delete_dc(dc);
    let (width, height) = (size.width() + 10, size.height() + 6);
    let mut pointer = (0, 0);
    message::cursor_pos(&mut pointer);
    let (mut x, mut y) = at.filter(|_| tip.flags & 0x20 != 0).unwrap_or((pointer.0 + 4, pointer.1 + 20));
    let screen = message::screen();
    if x + width > screen.right {
        x = (screen.right - width).max(screen.left);
    }
    if y + height > screen.bottom {
        y = pointer.1 - height - 4;
    }
    with_tips(window, |t| t.seen = Some(key));
    // HWND_TOPMOST
    window::set_place(window, Word::MAX, x, y, width, height, window::NOACTIVATE);
    // TTN_SHOW
    notify(window, -521);
    window::show_window_as(window, 8);
    window::invalidate(window, None, false);
}
const WAIT: Word = 1;
/// The pointer is on a tool now, or on none.
fn over(window: Word, key: Option<(Word, Word)>) {
    let Some((off, on)) = with_tips(window, |t| (t.off, mem::replace(&mut t.on, key))) else { return };
    if on == key || off {
        return;
    }
    hide_tip(window);
    if key.is_some() { message::set_timer(window, WAIT, 500, 0) } else { message::kill_timer(window, WAIT).into() };
}
/// The bar of buttons asks for its own; its tools need no entry.
fn over_tool(tips: Word, window: Word, about: Option<(Word, Place)>) {
    if let Some((id, place)) = about {
        with_tips(tips, |t| {
            if !t.all.iter().any(|t| (t.window, t.id) == (window, id)) {
                t.all.push(Tip { flags: 0, window, id, place, text: Text::Asked });
            }
        });
        // Who owns the bar is asked, and not the bar itself.
    }
    over(tips, about.map(|(id, _)| (window, id)));
}
/// Every move of the pointer comes by here, for tools whose windows are not to
/// tell of them.
pub fn pointer_moved(window: Word, what: u32, l: Long) {
    let all = TIPS.get().clone();
    for tips in all {
        heard(tips, window, what, l, true);
    }
}
fn heard(tips: Word, window: Word, what: u32, l: Long, only_subclassed: bool) {
    if matches!(what, wm::LBUTTONDOWN | 0x204 | 0x207 | wm::KEYDOWN) {
        hide_tip(tips);
        return;
    }
    if !matches!(what, wm::MOUSEMOVE | wm::MOUSELEAVE) {
        return;
    }
    let at = unpair(l);
    let on = with_tips(tips, |t| {
        let of = |t: &&Tip| (!only_subclassed || t.flags & 0x10 != 0) && t.flags & 0x20 == 0;
        let found = t.all.iter().filter(of).find(|t| if t.flags & 1 != 0 { t.id == window } else { t.window == window && t.place.holds(at.0, at.1) });
        // A move over windows it knows nothing of is not its own.
        (found.map(|t| (t.window, t.id)), t.on.is_some() || found.is_some())
    });
    if let Some((on, true)) = on {
        over(tips, on.filter(|_| what == wm::MOUSEMOVE));
    }
}
extern "win64" fn tips(window: Word, what: u32, w: Word, l: Long) -> Long {
    let same = |a: &Tip, b: &Tip| (a.window, a.id) == (b.window, b.id);
    match what {
        wm::NCCREATE => {
            window::with(window, |v| {
                v.state = Some(Box::new(Tips::default()));
                v.style = v.style & !(ws::CAPTION | ws::VISIBLE) | ws::POPUP;
            });
            TIPS.get().push(window);
        }
        wm::NCDESTROY => TIPS.get().retain(|t| *t != window),
        wm::NCHITTEST => return -1,
        wm::ERASEBKGND => return 1,
        wm::PAINT | wm::PRINTCLIENT => {
            let Some((words, font, most)) = with_tips(window, |t| (t.words.clone(), t.font, t.most)) else { return 0 };
            return painted(window, w, |dc, all| {
                gdi::fill_dressed(dc, all, 0x767676);
                gdi::fill_dressed(dc, all.grown(-1, -1), 0xffffff);
                use_font(dc, font);
                gdi::set_text_colour(dc, gdi::colour(gdi::dressed(0x404040)));
                user::draw_text(dc, &words, &mut Place::new(5, 3, all.right - 4, all.bottom), if most > 0 { 0x810 } else { 0x820 });
            });
        }
        wm::SETFONT => {
            with_tips(window, |t| t.font = w);
            return 0;
        }
        wm::GETFONT => return with_tips(window, |t| t.font as Long).unwrap_or(0),
        wm::TIMER => {
            message::kill_timer(window, w);
            let on = with_tips(window, |t| t.on.filter(|_| t.seen.is_none())).flatten();
            if w == WAIT && let Some(on) = on {
                show_tip(window, on);
                // Long enough to read it.
                message::set_timer(window, WAIT + 1, 8000, 0);
            } else if w != WAIT && with_tips(window, |t| t.at.is_none()) == Some(true) {
                hide_tip(window);
            }
            return 0;
        }
        0x401 => {
            with_tips(window, |t| t.off = w == 0);
            if w == 0 {
                hide_tip(window);
            }
            return 0;
        }
        // Times are WolfOS' own.
        0x403 => return 0,
        0x404 | 0x432 => {
            let tip = read_tip(l as *const u8, what == 0x432);
            with_tips(window, |t| t.all.push(tip));
            return 1;
        }
        0x405 | 0x433 => {
            let tip = read_tip(l as *const u8, what == 0x433);
            with_tips(window, |t| t.all.retain(|t| !same(t, &tip)));
            if with_tips(window, |t| t.seen == Some((tip.window, tip.id))) == Some(true) {
                hide_tip(window);
            }
            return 0;
        }
        0x406 | 0x434 | 0x40c | 0x439 | 0x409 | 0x436 => {
            let tip = read_tip(l as *const u8, matches!(what, 0x434 | 0x439 | 0x436));
            let seen = with_tips(window, |t| {
                if let Some(old) = t.all.iter_mut().find(|t| same(t, &tip)) {
                    match what {
                        0x406 | 0x434 => old.place = tip.place,
                        0x40c | 0x439 => old.text = tip.text.clone(),
                        _ => *old = tip.clone(),
                    }
                }
                t.seen == Some((tip.window, tip.id))
            }) == Some(true);
            if seen {
                show_tip(window, (tip.window, tip.id));
            }
            return 0;
        }
        0x407 => {
            // TTM_RELAYEVENT: a MSG
            let m = get(l as *const message::Message);
            heard(window, m.window, m.what, m.l, false);
            return 0;
        }
        0x40b | 0x438 => {
            let tip = read_tip(l as *const u8, what == 0x438);
            let Some(words) = with_tips(window, |t| t.all.iter().find(|t| same(t, &tip)).and_then(|t| if let Text::Is(text) = &t.text { Some(text.clone()) } else { None })).flatten() else { return 0 };
            text_to(&words, get((l as *const Word).wrapping_add(either(6, 9))), if w == 0 { 80 } else { w as usize }, what == 0x438);
            return 0;
        }
        0x40d => return with_tips(window, |t| t.all.len() as Long).unwrap_or(0),
        0x411 => {
            let tip = read_tip(l as *const u8, true);
            if w != 0 { show_tip(window, (tip.window, tip.id)) } else { hide_tip(window) }
            return 0;
        }
        0x412 => {
            let at = unpair(l);
            let seen = with_tips(window, |t| {
                t.at = Some(at);
                t.seen
            }).flatten();
            if let Some(seen) = seen {
                show_tip(window, seen);
            }
            return 0;
        }
        0x418 => return with_tips(window, |t| mem::replace(&mut t.most, l as i32)).unwrap_or(-1).into(),
        0x419 => return with_tips(window, |t| if t.most > 0 { t.most } else { -1 }).unwrap_or(-1).into(),
        0x41c => {
            hide_tip(window);
            return 0;
        }
        _ => {}
    }
    window::default_w(window, what, w, l)
}
