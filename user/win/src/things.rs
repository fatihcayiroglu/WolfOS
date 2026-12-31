//! The list of things (SysListView32) and the row of titles above its columns
//! (SysHeader32), for `common` (ADR-0518).

use alloc::{boxed::Box, string::String, vec, vec::Vec};
use core::mem;

use crate::{Long, Word, either};
use crate::common::{self, Head, Look, head, notify, painted, tell, text_at, text_to, use_font};
use crate::gdi;
use crate::message::{self, focused, send, vk};
use crate::raw::{get, put};
use crate::window::{self, New, pair, state, unpair, wm, ws};
use crate::{control, scroll, user};
use wolfos_winpe::draw::{Place, Point, Region};

// The titles.

#[derive(Clone)]
struct Title {
    text: Vec<u16>,
    width: i32,
    /// HDF_*: right 1, center 2, sorted down 0x200, sorted up 0x400.
    format: u32,
    data: Long,
    image: i32,
}
#[derive(Default)]
struct Titles {
    all: Vec<Title>,
    /// The order they are shown in.
    order: Vec<usize>,
    font: Word,
    images: Word,
    /// The one that is pressed, or whose edge is moved from here.
    pressed: Option<usize>,
    moved: Option<(usize, i32, i32)>,
    from: i32,
}
fn with_titles<R>(window: Word, f: impl FnOnce(&mut Titles) -> R) -> Option<R> {
    state::<Titles, R>(window, f)
}
fn title_place(t: &Titles, n: usize, height: i32) -> Place {
    let before: i32 = t.order.iter().take_while(|&&k| k != n).map(|&k| t.all[k].width).sum();
    Place::new(before - t.from, 0, before - t.from + t.all[n].width, height)
}
/// HDITEM: mask 0, width 4, text 8, bitmap 16, room 24, format 28, data 32,
/// image 40, order 44. HDI_*: width 1, text 2, format 4, data 8, image 0x20,
/// order 0x80.
fn read_title(from: *const u8, title: &mut Title, wide: bool) -> Option<usize> {
    let word = |n: usize| get(from.wrapping_add(n).cast::<u32>());
    let mask = word(0);
    if mask & 1 != 0 { title.width = (word(4) as i32).max(0) }
    if mask & 2 != 0 { title.text = text_at(get(from.wrapping_add(8).cast()), wide) }
    if mask & 4 != 0 { title.format = word(either(28, 20)) }
    if mask & 8 != 0 { title.data = get(from.wrapping_add(either(32, 24)).cast()) }
    if mask & 0x20 != 0 { title.image = word(either(40, 28)) as i32 }
    (mask & 0x80 != 0).then(|| word(either(44, 32)) as usize)
}
fn give_title(to: *mut u8, title: &Title, order: usize, wide: bool) {
    let mask = get(to.cast::<u32>());
    if mask & 1 != 0 { put(to.wrapping_add(4).cast(), title.width) }
    if mask & 2 != 0 { text_to(&title.text, get(to.wrapping_add(8).cast()), get(to.wrapping_add(either(24, 16)).cast::<i32>()).max(0) as usize, wide); }
    if mask & 4 != 0 { put(to.wrapping_add(either(28, 20)).cast(), title.format) }
    if mask & 8 != 0 { put(to.wrapping_add(either(32, 24)).cast(), title.data) }
    if mask & 0x20 != 0 { put(to.wrapping_add(either(40, 28)).cast(), title.image) }
    if mask & 0x80 != 0 { put(to.wrapping_add(either(44, 32)).cast(), order as i32) }
}
fn insert_title(window: Word, at: usize, title: Title, order: Option<usize>) -> Long {
    let n = with_titles(window, |t| {
        let at = at.min(t.all.len());
        t.all.insert(at, title);
        t.order.iter_mut().filter(|k| **k >= at).for_each(|k| *k += 1);
        let place = order.unwrap_or(at).min(t.order.len());
        t.order.insert(place, at);
        at as Long
    }).unwrap_or(-1);
    window::invalidate(window, None, false);
    n
}
/// NMHEADER, and what it says of the title.
#[repr(C)]
struct AboutTitle {
    head: Head,
    item: i32,
    button: i32,
    about: *mut Word,
}
as_large!(AboutTitle: 24, 40);
fn tell_title(window: Word, code: i32, n: usize) -> Long {
    let Some(title) = with_titles(window, |t| t.all.get(n).cloned()).flatten() else { return 0 };
    let mut about = [0 as Word; 9];
    let at = about.as_mut_ptr().cast::<u8>();
    put(at.cast::<u32>(), 1);
    put(at.wrapping_add(4).cast(), title.width);
    // In the kind its parent takes: 20 less for UTF-16.
    let code = if common::wide_parent(window) { code - 20 } else { code };
    tell(window, &mut AboutTitle { head: head(window, code), item: n as i32, button: 0, about: about.as_mut_ptr() })
}
fn draw_titles(window: Word, dc: Word, all: Place) {
    gdi::fill_dressed(dc, all, 0xffffff);
    gdi::fill_dressed(dc, Place { top: all.bottom - 1, ..all }, 0xe0e0e0);
    let Some((titles, font, images, pressed)) = with_titles(window, |t| {
        (t.order.iter().map(|&n| (t.all[n].clone(), title_place(t, n, all.bottom), n)).collect::<Vec<_>>(), t.font, t.images, t.pressed)
    }) else { return };
    use_font(dc, font);
    for (title, place, n) in titles {
        if pressed == Some(n) {
            gdi::fill_dressed(dc, place, 0xdcebf7);
        }
        gdi::fill_dressed(dc, Place { left: place.right - 1, bottom: place.bottom - 1, ..place }, 0xe0e0e0);
        let mut inner = Place { left: place.left + 6, right: place.right - 6, ..place };
        if title.format & 0x800 != 0 && images != 0 {
            common::draw_from(images, title.image, dc, (inner.left, (all.bottom - 16) / 2), Look::Plain);
            inner.left += 20;
        }
        if title.format & 0x600 != 0 && inner.width() > 10 {
            let x = inner.right - 7;
            for k in 0..4 {
                let y = all.bottom / 2 - 2 + if title.format & 0x400 != 0 { k } else { 3 - k };
                gdi::fill_dressed(dc, Place::new(x + 3 - k, y, x + 4 + k, y + 1), 0x606060);
            }
            inner.right -= 12;
        }
        let align = match title.format & 3 { 1 => 2, 2 => 1, _ => 0 };
        user::draw_text(dc, &title.text, &mut inner, 0x8824 | align);
    }
}
/// The title at a point, and whether it is its edge to the next.
fn title_at(window: Word, x: i32) -> Option<(usize, bool)> {
    with_titles(window, |t| {
        let places: Vec<(usize, Place)> = t.order.iter().map(|&n| (n, title_place(t, n, 1))).collect();
        places.iter().rev().find(|(_, p)| (p.right - 4..p.right + 4).contains(&x)).map(|(n, _)| (*n, true))
            .or_else(|| places.iter().find(|(_, p)| (p.left..p.right).contains(&x)).map(|(n, _)| (*n, false)))
    }).flatten()
}
extern "win64" fn titles(window: Word, what: u32, w: Word, l: Long) -> Long {
    match what {
        wm::NCCREATE => {
            window::with(window, |v| v.state = Some(Box::new(Titles::default())));
        }
        wm::ERASEBKGND => return 1,
        wm::PAINT | wm::PRINTCLIENT => return painted(window, w, |dc, all| draw_titles(window, dc, all)),
        wm::SETFONT => {
            with_titles(window, |t| t.font = w);
            window::invalidate(window, None, false);
            return 0;
        }
        wm::GETFONT => return with_titles(window, |t| t.font as Long).unwrap_or(0),
        wm::LBUTTONDOWN => {
            let x = unpair(l).0;
            match title_at(window, x) {
                Some((n, true)) => {
                    // HDN_BEGINTRACK
                    if tell_title(window, -306, n) == 0 {
                        with_titles(window, |t| t.moved = Some((n, x, t.all[n].width)));
                        message::set_capture(window);
                    }
                }
                // HDS_BUTTONS
                Some((n, false)) if window::style(window) & 2 != 0 => {
                    with_titles(window, |t| t.pressed = Some(n));
                    message::set_capture(window);
                    window::invalidate(window, None, false);
                }
                _ => {}
            }
            return 0;
        }
        wm::LBUTTONDBLCLK => {
            if let Some((n, true)) = title_at(window, unpair(l).0) {
                tell_title(window, -305, n);
            }
            return 0;
        }
        wm::MOUSEMOVE => {
            if let Some((n, from, width)) = with_titles(window, |t| t.moved).flatten() {
                let new = (width + unpair(l).0 - from).max(0);
                with_titles(window, |t| t.all[n].width = new);
                window::invalidate(window, None, false);
                // HDN_ITEMCHANGED
                tell_title(window, -301, n);
            }
            return 0;
        }
        wm::LBUTTONUP => {
            let Some((moved, pressed)) = with_titles(window, |t| (t.moved.take(), t.pressed.take())) else { return 0 };
            if moved.is_some() || pressed.is_some() {
                message::release_capture();
                window::invalidate(window, None, false);
            }
            if let Some((n, ..)) = moved {
                tell_title(window, -307, n);
            } else if let Some(n) = pressed.filter(|&n| title_at(window, unpair(l).0).is_some_and(|(m, _)| m == n)) {
                // HDN_ITEMCLICK
                tell_title(window, -302, n);
            }
            return 0;
        }
        wm::CAPTURECHANGED => {
            with_titles(window, |t| (t.moved, t.pressed) = (None, None));
            window::invalidate(window, None, false);
            return 0;
        }
        0x1200 => return with_titles(window, |t| t.all.len() as Long).unwrap_or(0),
        0x1201 | 0x120a => {
            let mut title = Title { text: Vec::new(), width: 0, format: 0, data: 0, image: 0 };
            let order = read_title(l as *const u8, &mut title, what == 0x120a);
            return insert_title(window, w as usize, title, order);
        }
        0x1202 => {
            let done = with_titles(window, |t| {
                let n = w as usize;
                if n >= t.all.len() {
                    return false;
                }
                t.all.remove(n);
                t.order.retain(|&k| k != n);
                t.order.iter_mut().filter(|k| **k > n).for_each(|k| *k -= 1);
                true
            }).unwrap_or(false);
            window::invalidate(window, None, false);
            return done.into();
        }
        0x1203 | 0x120b => {
            let Some((title, order)) = with_titles(window, |t| Some((t.all.get(w as usize)?.clone(), t.order.iter().position(|&k| k == w as usize)?))).flatten() else { return 0 };
            give_title(l as *mut u8, &title, order, what == 0x120b);
            return 1;
        }
        0x1204 | 0x120c => {
            let Some(mut title) = with_titles(window, |t| t.all.get(w as usize).cloned()).flatten() else { return 0 };
            let order = read_title(l as *const u8, &mut title, what == 0x120c);
            with_titles(window, |t| {
                t.all[w as usize] = title;
                if let Some(order) = order.filter(|&o| o < t.order.len()) {
                    t.order.retain(|&k| k != w as usize);
                    t.order.insert(order, w as usize);
                }
            });
            window::invalidate(window, None, false);
            tell_title(window, -301, w as usize);
            return 1;
        }
        0x1205 => {
            // HDLAYOUT: a rectangle to divide, and a WINDOWPOS to fill in
            let (area, place) = (get(l as *const *mut Place), get((l as *const *mut i32).wrapping_add(1)));
            let tall = title_height(window);
            let whole = get(area);
            [whole.left, whole.top, whole.width(), tall].into_iter().enumerate().for_each(|(n, v)| put(place.wrapping_add(either(4, 2) + n), v));
            put(area, Place { top: whole.top + tall, ..whole });
            return 1;
        }
        0x1206 => {
            let at = get(l as *const Point);
            let on = title_at(window, at.0);
            put((l as *mut u32).wrapping_add(2), on.map_or(1, |(_, edge)| if edge { 4 } else { 2 }));
            put((l as *mut i32).wrapping_add(3), on.map_or(-1, |(n, _)| n as i32));
            return on.map_or(-1, |(n, _)| n as Long);
        }
        0x1207 => {
            let height = window::client_size(window).1;
            let place = with_titles(window, |t| ((w as usize) < t.all.len()).then(|| title_place(t, w as usize, height))).flatten();
            if let Some(place) = place {
                put(l as *mut Place, place);
            }
            return place.is_some().into();
        }
        0x1208 => return with_titles(window, |t| mem::replace(&mut t.images, l as Word) as Long).unwrap_or(0),
        0x1209 => return with_titles(window, |t| t.images as Long).unwrap_or(0),
        0x120f => return with_titles(window, |t| t.order.get(w as usize).map_or(-1, |&n| n as Long)).unwrap_or(-1),
        0x1211 | 0x1212 => {
            let at = l as *mut i32;
            let done = with_titles(window, |t| {
                if w as usize != t.all.len() {
                    return false;
                }
                if what == 0x1211 {
                    t.order.iter().enumerate().for_each(|(k, &n)| put(at.wrapping_add(k), n as i32));
                    return true;
                }
                let new: Vec<usize> = (0..w as usize).map(|k| get(at.wrapping_add(k)) as usize).collect();
                let whole = (0..new.len()).all(|n| new.contains(&n));
                if whole {
                    t.order = new;
                }
                whole
            }).unwrap_or(false);
            window::invalidate(window, None, false);
            return done.into();
        }
        _ => {}
    }
    window::default_w(window, what, w, l)
}
fn title_height(window: Word) -> i32 {
    common::line(with_titles(window, |t| t.font).unwrap_or(0)) + 8
}

// The things.

#[derive(Clone, Default)]
pub enum Text {
    #[default]
    None,
    Is(Vec<u16>),
    /// LPSTR_TEXTCALLBACK
    Asked,
}
#[derive(Clone, Default)]
struct Thing {
    texts: Vec<Text>,
    images: Vec<i32>,
    data: Long,
    indent: i32,
}
const FOCUSED: u32 = 1;
const SELECTED: u32 = 2;
/// Asked for its picture each time.
const ASK_IMAGE: i32 = -1;
struct Things {
    /// None of them where the program keeps them itself (LVS_OWNERDATA).
    all: Vec<Thing>,
    states: Vec<u32>,
    titles: Word,
    font: Word,
    /// Large, small, and the pictures for states.
    images: [Word; 3],
    ex: u32,
    /// Behind all, behind texts, and the texts'.
    colours: [u32; 3],
    spacing: Point,
    /// The first line in columns or lists; how far icons are scrolled.
    top: i32,
    left: i32,
    mark: Option<usize>,
    searched: (String, u64),
    wide: bool,
    still: bool,
    wide_column: i32,
    edit: Word,
    edited: usize,
}
const ICONS: u32 = 0;
const COLUMNS: u32 = 1;
/// With small pictures, line by line, is 2.
const LIST: u32 = 3;
const GRID: u32 = 1;
const CHECKS: u32 = 4;
const WHOLE_ROW: u32 = 0x20;
const NO_COLOUR: u32 = u32::MAX;

fn with<R>(window: Word, f: impl FnOnce(&mut Things) -> R) -> Option<R> {
    state::<Things, R>(window, f)
}
fn view(window: Word) -> u32 {
    window::style(window) & 3
}
fn count(window: Word) -> usize {
    with(window, |t| t.states.len()).unwrap_or(0)
}
fn redraw(window: Word) {
    window::invalidate(window, None, false);
}

/// What controls and programs give each other about one thing (LVITEM).
#[repr(C)]
#[derive(Clone, Copy)]
struct Item {
    /// LVIF_*: text 1, image 2, data 4, state 8, indent 0x10
    mask: u32,
    item: i32,
    sub: i32,
    state: u32,
    state_mask: u32,
    text: Word,
    room: i32,
    image: i32,
    data: Long,
    indent: i32,
    group: i32,
    columns: u32,
    more: [Word; 3],
}
as_large!(Item: 60, 88);
const EMPTY: Item = Item { mask: 0, item: 0, sub: 0, state: 0, state_mask: 0, text: 0, room: 0, image: 0, data: 0, indent: 0, group: 0, columns: 0, more: [0; 3] };
/// Programs of older days have shorter records: only what is asked for is read.
fn read_item(at: *const u8) -> Item {
    let word = |n: usize| get(at.wrapping_add(n).cast::<u32>());
    let mask = word(0);
    let mut item = Item { mask, item: word(4) as i32, sub: word(8) as i32, ..EMPTY };
    if mask & 8 != 0 { (item.state, item.state_mask) = (word(12), word(16)) }
    if mask & 1 != 0 { (item.text, item.room) = (get(at.wrapping_add(either(24, 20)).cast()), word(either(32, 24)) as i32) }
    if mask & 2 != 0 { item.image = word(either(36, 28)) as i32 }
    if mask & 4 != 0 { item.data = get(at.wrapping_add(either(40, 32)).cast()) }
    if mask & 0x10 != 0 { item.indent = word(either(48, 36)) as i32 }
    item
}
#[repr(C)]
struct AboutItem {
    head: Head,
    item: Item,
}
as_large!(AboutItem: 72, 112);
/// LVN_GETDISPINFO: the program says what is in a thing.
fn ask(window: Word, n: usize, sub: usize, mask: u32) -> (Vec<u16>, i32, u32) {
    let wide = with(window, |t| t.wide) == Some(true);
    let data = with(window, |t| t.all.get(n).map_or(0, |t| t.data)).unwrap_or(0);
    let mut room = [0u16; 260];
    let item = Item { mask, item: n as i32, sub: sub as i32, text: room.as_mut_ptr() as Word, room: 260, data, ..EMPTY };
    let mut about = AboutItem { head: head(window, if wide { -177 } else { -150 }), item };
    tell(window, &mut about);
    let text = if mask & 1 != 0 { text_at(about.item.text, wide) } else { Vec::new() };
    (text, about.item.image, about.item.state)
}
fn text_of(window: Word, n: usize, sub: usize) -> Vec<u16> {
    let kept = with(window, |t| if t.all.is_empty() { Text::Asked } else { t.all.get(n).and_then(|t| t.texts.get(sub).cloned()).unwrap_or_default() }).unwrap_or_default();
    match kept {
        Text::None => Vec::new(),
        Text::Is(text) => text,
        Text::Asked => ask(window, n, sub, 1).0,
    }
}
fn image_of(window: Word, n: usize, sub: usize) -> i32 {
    let kept = with(window, |t| if t.all.is_empty() { ASK_IMAGE } else { t.all.get(n).and_then(|t| t.images.get(sub).copied()).unwrap_or(-2) }).unwrap_or(-2);
    if kept == ASK_IMAGE { ask(window, n, sub, 2).1 } else { kept }
}

// Where they are.

struct Shape {
    view: u32,
    client: Point,
    /// Below the titles.
    top: i32,
    /// A line's height, or the size of a cell of icons.
    cell: Point,
    count: usize,
    first: i32,
    left: i32,
    columns: Vec<(usize, i32, i32)>,
}
impl Shape {
    fn rows(&self) -> i32 {
        ((self.client.1 - self.top) / self.cell.1.max(1)).max(1)
    }
    fn across(&self) -> i32 {
        (self.client.0 / self.cell.0.max(1)).max(1)
    }
    fn width(&self) -> i32 {
        self.columns.iter().map(|c| c.2).max().unwrap_or(0)
    }
    fn place(&self, n: usize) -> Place {
        let n = n as i32;
        match self.view {
            COLUMNS => Place::sized(-self.left, self.top + (n - self.first) * self.cell.1, self.width(), self.cell.1),
            LIST => {
                let rows = self.rows();
                Place::sized((n / rows) * self.cell.0 - self.left, n % rows * self.cell.1, self.cell.0, self.cell.1)
            }
            _ => {
                let across = self.across();
                Place::sized(n % across * self.cell.0, n / across * self.cell.1 - self.first, self.cell.0, self.cell.1)
            }
        }
    }
    /// The things that are seen.
    fn seen(&self) -> core::ops::Range<usize> {
        let (from, to) = match self.view {
            COLUMNS => (self.first, self.first + self.rows() + 1),
            LIST => (self.left / self.cell.0 * self.rows(), (self.left + self.client.0) / self.cell.0 * self.rows() + self.rows()),
            _ => (self.first / self.cell.1 * self.across(), ((self.first + self.client.1) / self.cell.1 + 1) * self.across()),
        };
        (from.max(0) as usize).min(self.count)..(to.max(0) as usize).min(self.count)
    }
}
/// Number, left and right of each column, in the order they are shown.
fn columns(titles: Word) -> Vec<(usize, i32, i32)> {
    with_titles(titles, |t| {
        let mut x = 0;
        t.order.iter().map(|&n| {
            let from = x;
            x += t.all[n].width;
            (n, from, x)
        }).collect()
    }).unwrap_or_default()
}
fn shape(window: Word) -> Shape {
    let view = view(window);
    let client = window::client_size(window);
    let Some((titles, font, images, spacing, count, first, left, wide)) = with(window, |t| (t.titles, t.font, t.images, t.spacing, t.states.len(), t.top, t.left, t.wide_column)) else {
        return Shape { view, client, top: 0, cell: (1, 1), count: 0, first: 0, left: 0, columns: Vec::new() };
    };
    let line = common::line(font);
    let small = image_size(images[1]);
    let row = (line + 4).max(small.1 + 1).max(image_size(images[2]).1 + 1);
    let has_titles = view == COLUMNS && titles != 0 && window::style(titles) & ws::VISIBLE != 0;
    let cell = match view {
        COLUMNS => (client.0, row),
        ICONS => {
            let size = image_size(images[0]);
            (if spacing.0 > 0 { spacing.0 } else { size.0.max(32) + 43 }, if spacing.1 > 0 { spacing.1 } else { size.1.max(32) + 2 * line + 10 })
        }
        _ => (if wide > 0 { wide } else { 120 }, row),
    };
    Shape { view, client, top: if has_titles { title_height(titles) } else { 0 }, cell, count, first, left, columns: columns(titles) }
}
fn image_size(list: Word) -> Point {
    let (mut x, mut y) = (0, 0);
    if list != 0 {
        common::list_size(list, &mut x, &mut y);
    }
    (x, y)
}
/// Where the titles are, and how far the bars go.
fn lay_out(window: Word) {
    let titles = with(window, |t| t.titles).unwrap_or(0);
    // Twice: a bar that comes or goes changes the room.
    for _ in 0..2 {
        let s = shape(window);
        let (down, across): ([i32; 3], [i32; 3]) = match s.view {
            COLUMNS => ([s.count as i32, s.rows(), s.first], [s.width(), s.client.0, s.left]),
            LIST => ([0, 1, 0], [(s.count as i32 + s.rows() - 1) / s.rows() * s.cell.0, s.client.0, s.left]),
            _ => ([(s.count as i32 + s.across() - 1) / s.across() * s.cell.1, s.client.1, s.first], [0, 1, 0]),
        };
        // LVS_NOSCROLL
        if window::style(window) & 0x2000 != 0 {
            break;
        }
        for (which, [all, page, at]) in [(1, down), (0, across)] {
            let from = [28, 7, 0, (all - 1).max(0), page.max(0), at, 0];
            let to = scroll::set_info(window, which, from.as_ptr(), 1);
            with(window, |t| if which == 1 { t.top = to } else { t.left = to });
        }
    }
    let s = shape(window);
    if titles != 0 && s.view == COLUMNS {
        with_titles(titles, |t| t.from = s.left);
        window::set_place(titles, 0, 0, 0, s.client.0, title_height(titles), window::NOZORDER | window::NOACTIVATE);
        redraw(titles);
    }
    redraw(window);
}
/// The width of a thing's text and picture where each stands for itself.
fn own_width(window: Word, n: usize, sub: usize) -> i32 {
    let Some((font, small, states, all_images)) = with(window, |t| (t.font, t.images[1], t.images[2], t.ex & 2 != 0)) else { return 0 };
    let picture = if small != 0 && (sub == 0 || all_images) { image_size(small).0 + 3 } else { 0 };
    let state = if sub == 0 && states != 0 { image_size(states).0 + 2 } else { 0 };
    common::measure(font, &text_of(window, n, sub)).0 + picture + state + 12
}
fn show(window: Word, n: usize) {
    let s = shape(window);
    if n >= s.count {
        return;
    }
    let place = s.place(n);
    with(window, |t| match s.view {
        COLUMNS => {
            let n = n as i32;
            if n < t.top { t.top = n } else if n >= t.top + s.rows() { t.top = n - s.rows() + 1 }
        }
        LIST => {
            if place.left < 0 { t.left += place.left } else if place.right > s.client.0 { t.left += (place.right - s.client.0).min(place.left) }
        }
        _ => {
            if place.top < 0 { t.top += place.top } else if place.bottom > s.client.1 { t.top += (place.bottom - s.client.1).min(place.top) }
        }
    });
    lay_out(window);
}
/// Place of the box, the picture and the words in the first column.
fn parts(window: Word, s: &Shape, n: usize) -> (Place, Place, Place) {
    let whole = s.place(n);
    let Some((images, indent)) = with(window, |t| (t.images, t.all.get(n).map_or(0, |t| t.indent))) else { return (whole, whole, whole) };
    if s.view == ICONS {
        let size = image_size(images[0]);
        let picture = Place::sized(whole.left + (whole.width() - size.0) / 2, whole.top + 2, size.0, size.1);
        let state = image_size(images[2]);
        return (Place::sized(picture.left - state.0, picture.bottom - state.1, state.0, state.1), picture, Place { top: picture.bottom + 3, left: whole.left + 2, right: whole.right - 2, ..whole });
    }
    let first = s.columns.iter().find(|c| c.0 == 0).map(|c| (c.1 - s.left, c.2 - s.left));
    let (left, right) = first.filter(|_| s.view == COLUMNS).unwrap_or((whole.left, whole.right));
    let (state, small) = (image_size(images[2]), image_size(images[1]));
    let middle = |size: Point, x: i32| Place::sized(x, whole.top + (whole.height() - size.1) / 2, size.0, size.1);
    let boxed = middle(state, left + 2 + indent * small.0);
    let picture = middle(small, boxed.right + if state.0 > 0 { 2 } else { 0 });
    (boxed, picture, Place { left: picture.right + if small.0 > 0 { 1 } else { 0 }, right, ..whole })
}
/// The thing at a point; where in it (LVHT_*); and the column.
fn hit(window: Word, at: Point) -> (Option<usize>, u32, usize) {
    let s = shape(window);
    // LVHT_NOWHERE
    if at.1 < s.top {
        return (None, 1, 0);
    }
    for n in s.seen() {
        let whole = s.place(n);
        if !whole.holds(at.0, at.1) && !(s.view == COLUMNS && (whole.top..whole.bottom).contains(&at.1)) {
            continue;
        }
        let (state, picture, words) = parts(window, &s, n);
        let sub = if s.view == COLUMNS { s.columns.iter().find(|c| (c.1..c.2).contains(&(at.0 + s.left))).map_or(0, |c| c.0) } else { 0 };
        if s.view == COLUMNS && at.0 >= whole.right {
            return (None, 1, 0);
        }
        // LVHT_ONITEMSTATEICON 8, ONITEMICON 2, ONITEMLABEL 4
        let on = if state.holds(at.0, at.1) { 8 } else if picture.holds(at.0, at.1) { 2 } else if words.holds(at.0, at.1) { 4 } else { 0 };
        return if on != 0 { (Some(n), on, 0) } else if s.view == COLUMNS && sub != 0 { (Some(n), 4, sub) } else { (None, 1, sub) };
    }
    (None, 1, 0)
}

// Drawing.

/// NMLVCUSTOMDRAW
#[repr(C)]
pub struct Custom {
    pub head: Head,
    pub stage: u32,
    pub dc: Word,
    pub place: Place,
    pub item: Word,
    pub state: u32,
    pub data: Long,
    pub text: u32,
    pub back: u32,
    pub sub: i32,
    pub more: [u32; 11],
}
as_large!(Custom: 104, 136);
fn draw(window: Word, dc: Word, all: Place) {
    let s = shape(window);
    let style = window::style(window);
    let Some((font, images, ex, colours)) = with(window, |t| (t.font, t.images, t.ex, t.colours)) else { return };
    if colours[0] != NO_COLOUR {
        gdi::fill_colour(dc, all, gdi::colour(colours[0]));
    }
    use_font(dc, font);
    let keys = focused() == window;
    let shows = keys || style & 8 != 0;
    // CDDS_PREPAINT; CDRF_SKIPDEFAULT 4, NOTIFYITEMDRAW 0x20
    let custom = |stage: u32, n: usize, state: u32, place: Place, data: Long| {
        let mut c = Custom { head: head(window, -12), stage, dc, place, item: n as Word, state, data, text: colours[2], back: colours[1], sub: 0, more: [0; 11] };
        (tell(window, &mut c), c.text, c.back)
    };
    let answer = custom(1, 0, 0, all, 0).0;
    if answer & 4 != 0 {
        return;
    }
    for n in s.seen() {
        let whole = s.place(n);
        let Some((state, data)) = with(window, |t| (t.states.get(n).copied().unwrap_or(0), t.all.get(n).map_or(0, |t| t.data))) else { break };
        let selected = state & SELECTED != 0 && shows;
        if style & 0x400 != 0 && s.view == COLUMNS {
            // LVS_OWNERDRAWFIXED
            let mut item = user::DrawItem { kind: 102, id: control::id(window) as u32, item: n as u32, action: 1, state: u32::from(selected) | if state & FOCUSED != 0 && keys { 0x10 } else { 0 }, window, dc, place: whole, data: data as Word };
            send(window::get_ancestor(window, 1), wm::DRAWITEM, control::id(window), &raw mut item as Long);
            continue;
        }
        let (mut ink, mut back) = (colours[2], colours[1]);
        if answer & 0x20 != 0 {
            // CDIS_SELECTED 1, FOCUS 0x10
            let own = custom(0x1_0001, n, u32::from(selected) | (state & FOCUSED) << 4, whole, data);
            if own.0 & 4 != 0 {
                continue;
            }
            (ink, back) = (own.1, own.2);
            if own.0 & 2 == 0 {
                use_font(dc, font);
            }
        }
        let (field, frame) = if selected { if keys { (gdi::dressed(0xcce8ff), gdi::dressed(0x99d1ff)) } else { (gdi::dressed(0xd9d9d9), gdi::dressed(0xd9d9d9)) } } else { (gdi::colour(back), 0) };
        let (boxed, picture, words) = parts(window, &s, n);
        if s.view == COLUMNS && s.top > whole.top {
            continue;
        }
        let first = text_of(window, n, 0);
        let long = gdi::extent(dc, &first).0;
        let marked = match s.view {
            COLUMNS if ex & WHOLE_ROW != 0 => whole,
            ICONS => words,
            _ => Place { right: words.right.min(words.left + long + 8), ..words },
        };
        if selected {
            gdi::fill_colour(dc, marked, frame);
            gdi::fill_colour(dc, marked.grown(-1, -1), field);
        } else if back != NO_COLOUR && back != colours[0] {
            gdi::fill_colour(dc, if s.view == COLUMNS { whole } else { marked }, field);
        }
        gdi::set_text_colour(dc, ink);
        if images[2] != 0 {
            common::draw_from(images[2], (state >> 12 & 0xf) as i32 - 1, dc, (boxed.left, boxed.top), Look::Plain);
        } else if ex & CHECKS != 0 && state >> 12 & 0xf != 0 {
            control::draw_check(dc, Place::sized(boxed.left, boxed.top, 13, 13), false, (state >> 12 & 0xf) - 1, false);
        }
        let list = images[usize::from(s.view != ICONS)];
        if list != 0 {
            let look = if selected && keys && s.view != COLUMNS { Look::Chosen } else { Look::Plain };
            common::draw_from(list, image_of(window, n, 0), dc, (picture.left, picture.top), look);
        }
        if s.view == ICONS {
            user::draw_text(dc, &first, &mut { words }, 0x8811);
        } else {
            draw_words(dc, &first, words, s.columns.iter().find(|c| c.0 == 0).filter(|_| s.view == COLUMNS).map_or(0, |_| title_format(window, 0)));
        }
        if s.view == COLUMNS {
            for &(sub, from, to) in s.columns.iter().filter(|c| c.0 != 0) {
                let mut place = Place::new(from - s.left, whole.top, to - s.left, whole.bottom);
                if place.right < 0 || place.left > all.right {
                    continue;
                }
                if ex & 2 != 0 && list != 0 {
                    let size = image_size(list);
                    if common::draw_from(list, image_of(window, n, sub), dc, (place.left + 2, place.top + (place.height() - size.1) / 2), Look::Plain) {
                        place.left += size.0 + 3;
                    }
                }
                draw_words(dc, &text_of(window, n, sub), place, title_format(window, sub));
            }
        }
        if state & FOCUSED != 0 && keys && !selected {
            gdi::dotted_frame(dc, marked);
        }
        if ex & GRID != 0 && s.view == COLUMNS {
            gdi::fill_dressed(dc, Place { top: whole.bottom - 1, ..whole }, 0xe5e5e5);
            for column in &s.columns {
                gdi::fill_dressed(dc, Place::new(column.2 - s.left - 1, whole.top, column.2 - s.left, whole.bottom), 0xe5e5e5);
            }
        }
    }
}
fn title_format(window: Word, sub: usize) -> u32 {
    let titles = with(window, |t| t.titles).unwrap_or(0);
    with_titles(titles, |t| t.all.get(sub).map_or(0, |t| t.format)).unwrap_or(0)
}
fn draw_words(dc: Word, text: &[u16], place: Place, format: u32) {
    let align = match format & 3 { 1 => 2, 2 => 1, _ => 0 };
    user::draw_text(dc, text, &mut Place { left: place.left + 4, right: place.right - 4, ..place }, 0x8824 | align);
}

// Changing them.

/// NMLISTVIEW, and NMITEMACTIVATE with the keys that were held.
#[repr(C)]
struct About {
    head: Head,
    item: i32,
    sub: i32,
    new: u32,
    old: u32,
    changed: u32,
    at: Point,
    data: Long,
    keys: u32,
}
as_large!(About: 48, 72);
fn about(window: Word, code: i32, n: Option<usize>) -> About {
    let data = n.and_then(|n| with(window, |t| t.all.get(n).map(|t| t.data)).flatten()).unwrap_or(0);
    About { head: head(window, code), item: n.map_or(-1, |n| n as i32), sub: 0, new: 0, old: 0, changed: 0, at: (0, 0), data, keys: 0 }
}
fn set_state(window: Word, n: usize, new: u32, mask: u32) -> bool {
    let Some(old) = with(window, |t| t.states.get(n).copied()).flatten() else { return false };
    let to = old & !mask | new & mask;
    if to == old {
        return true;
    }
    // LVN_ITEMCHANGING may forbid it, ITEMCHANGED says that it is so.
    let mut change = About { new: to, old, changed: 8, ..about(window, -100, Some(n)) };
    if tell(window, &mut change) != 0 {
        return false;
    }
    // Only one has the keys, and one is chosen where there can only be one.
    for (bit, only) in [(FOCUSED, true), (SELECTED, window::style(window) & 4 != 0)] {
        if only && to & bit != 0 && old & bit == 0 {
            let others: Vec<usize> = with(window, |t| (0..t.states.len()).filter(|&k| k != n && t.states[k] & bit != 0).collect()).unwrap_or_default();
            others.into_iter().for_each(|k| {
                set_state(window, k, 0, bit);
            });
        }
    }
    with(window, |t| if let Some(s) = t.states.get_mut(n) { *s = to });
    let mut change = About { new: to, old, changed: 8, ..about(window, -101, Some(n)) };
    tell(window, &mut change);
    let s = shape(window);
    window::invalidate(window, Some(Region::of(s.place(n))), false);
    true
}
/// For one or, with -1, for all.
fn set_states(window: Word, n: Long, new: u32, mask: u32) -> bool {
    if n >= 0 {
        return set_state(window, n as usize, new, mask);
    }
    (0..count(window)).for_each(|n| {
        set_state(window, n, new, mask);
    });
    true
}
fn has_focus(window: Word) -> Option<usize> {
    with(window, |t| t.states.iter().position(|s| s & FOCUSED != 0)).flatten()
}
/// Choose as a click or a key does: alone, one more, or up to there.
fn choose(window: Word, n: usize, more: bool, range: bool) {
    let single = window::style(window) & 4 != 0;
    let mark = with(window, |t| t.mark).flatten().unwrap_or(n);
    let states: Vec<bool> = with(window, |t| t.states.iter().map(|s| s & SELECTED != 0).collect()).unwrap_or_default();
    if single {
        set_state(window, n, FOCUSED | SELECTED, FOCUSED | SELECTED);
    } else if range {
        let (from, to) = (mark.min(n), mark.max(n));
        for (k, &was) in states.iter().enumerate() {
            let now = (from..=to).contains(&k);
            if was != now && (now || !more) {
                set_state(window, k, if now { SELECTED } else { 0 }, SELECTED);
            }
        }
        set_state(window, n, FOCUSED, FOCUSED);
    } else {
        if !more {
            states.iter().enumerate().filter(|&(k, &was)| was && k != n).for_each(|(k, _)| {
                set_state(window, k, 0, SELECTED);
            });
        }
        let on = !more || !states.get(n).copied().unwrap_or(false);
        set_state(window, n, FOCUSED | if on { SELECTED } else { 0 }, FOCUSED | SELECTED);
    }
    if !range || single {
        with(window, |t| t.mark = Some(n));
    }
}
fn set_item(window: Word, item: &Item, wide: bool) -> bool {
    let n = item.item as usize;
    if item.item < 0 || n >= count(window) {
        return false;
    }
    if item.mask & 8 != 0 && item.sub == 0 {
        set_state(window, n, item.state, item.state_mask);
    }
    let text = (item.mask & 1 != 0).then(|| if item.text == Word::MAX { Text::Asked } else { Text::Is(text_at(item.text, wide)) });
    let sub = item.sub.max(0) as usize;
    with(window, |t| {
        let Some(thing) = t.all.get_mut(n) else { return };
        if let Some(text) = text {
            if thing.texts.len() <= sub {
                thing.texts.resize(sub + 1, Text::None);
            }
            thing.texts[sub] = text;
        }
        if item.mask & 2 != 0 {
            if thing.images.len() <= sub {
                thing.images.resize(sub + 1, -2);
            }
            thing.images[sub] = item.image;
        }
        if item.mask & 4 != 0 { thing.data = item.data }
        if item.mask & 0x10 != 0 { thing.indent = item.indent }
    });
    window::invalidate(window, Some(Region::of(shape(window).place(n))), false);
    true
}
fn insert(window: Word, item: &Item, wide: bool) -> Long {
    let style = window::style(window);
    if style & 0x1000 != 0 || item.sub != 0 {
        return -1;
    }
    let mut n = (item.item.max(0) as usize).min(count(window));
    // LVS_SORTASCENDING, LVS_SORTDESCENDING
    if style & 0x30 != 0 && item.mask & 1 != 0 && item.text != Word::MAX {
        let new = String::from_utf16_lossy(&text_at(item.text, wide)).to_lowercase();
        n = (0..count(window)).find(|&k| {
            let there = String::from_utf16_lossy(&text_of(window, k, 0)).to_lowercase();
            if style & 0x10 != 0 { new < there } else { new > there }
        }).unwrap_or(count(window));
    }
    let checks = with(window, |t| {
        t.all.insert(n, Thing { images: vec![-2], ..Thing::default() });
        t.states.insert(n, 0);
        t.mark = t.mark.map(|m| if m >= n { m + 1 } else { m });
        t.ex & CHECKS != 0
    }) == Some(true);
    set_item(window, &Item { item: n as i32, ..*item }, wide);
    if checks && with(window, |t| t.states[n] >> 12 & 0xf == 0) == Some(true) {
        with(window, |t| t.states[n] |= 0x1000);
    }
    // LVN_INSERTITEM
    tell(window, &mut about(window, -102, Some(n)));
    if view(window) == LIST {
        widen(window, n);
    }
    if with(window, |t| t.still) != Some(true) {
        lay_out(window);
    }
    n as Long
}
/// Lists are as wide as their longest name.
fn widen(window: Word, n: usize) {
    let own = own_width(window, n, 0);
    with(window, |t| t.wide_column = t.wide_column.max(own));
}
fn remove(window: Word, n: usize) -> bool {
    if n >= count(window) {
        return false;
    }
    // LVN_DELETEITEM
    tell(window, &mut about(window, -103, Some(n)));
    with(window, |t| {
        if n < t.all.len() {
            t.all.remove(n);
        }
        if n < t.states.len() {
            t.states.remove(n);
        }
        t.mark = t.mark.and_then(|m| if m == n { None } else if m > n { Some(m - 1) } else { Some(m) });
    });
    lay_out(window);
    true
}
fn remove_all(window: Word) {
    // LVN_DELETEALLITEMS: true if the program needs no word for each.
    if count(window) > 0 && tell(window, &mut about(window, -104, None)) == 0 && window::style(window) & 0x1000 == 0 {
        (0..count(window)).for_each(|n| {
            tell(window, &mut about(window, -103, Some(n)));
        });
    }
    with(window, |t| {
        t.all.clear();
        t.states.clear();
        (t.top, t.left, t.mark, t.wide_column) = (0, 0, None, 0);
    });
    lay_out(window);
}
/// LVNI_*: focused 1, chosen 2, cut 4, above 0x100, below 0x200, left 0x400, right 0x800
fn next(window: Word, after: Long, flags: u32) -> Long {
    let s = shape(window);
    let fits = |state: u32| state & flags & 0xf == flags & 0xf;
    let by = match (s.view, flags & 0xf00) {
        (_, 0) => 1,
        (COLUMNS, 0x100) => -1,
        (COLUMNS, 0x200) => 1,
        (COLUMNS, _) => return -1,
        (LIST, 0x100) => -1,
        (LIST, 0x200) => 1,
        (LIST, 0x400) => -Long::from(s.rows()),
        (LIST, _) => s.rows().into(),
        (_, 0x100) => -Long::from(s.across()),
        (_, 0x200) => s.across().into(),
        (_, 0x400) => -1,
        _ => 1,
    };
    with(window, |t| {
        let mut n = after + by;
        while (0..t.states.len() as Long).contains(&n) {
            if fits(t.states[n as usize]) {
                return n;
            }
            n += by;
        }
        -1
    }).unwrap_or(-1)
}
/// In the order a program says, which may not even be one.
pub fn order_by<T: Clone>(mut order: Vec<T>, mut fits: impl FnMut(&T, &T) -> bool) -> Vec<T> {
    let mut width = 1;
    while width < order.len() {
        let mut new = Vec::with_capacity(order.len());
        for part in order.chunks(2 * width) {
            let (mut a, mut b) = part.split_at(width.min(part.len()));
            while let (Some(x), Some(y)) = (a.first(), b.first()) {
                if fits(x, y) {
                    new.push(x.clone());
                    a = &a[1..];
                } else {
                    new.push(y.clone());
                    b = &b[1..];
                }
            }
            new.extend(a.iter().chain(b).cloned());
        }
        order = new;
        width *= 2;
    }
    order
}
/// By what the program says of two things' data, or of their numbers.
fn sort(window: Word, with_: Word, call: Word, by_number: bool) -> bool {
    // SAFETY: the program said that this is a function of this kind.
    let call: extern "win64" fn(Long, Long, Word) -> i32 = unsafe { mem::transmute(call) };
    let Some(data) = with(window, |t| t.all.iter().map(|t| t.data).collect::<Vec<_>>()) else { return false };
    let key = |n: usize| if by_number { n as Long } else { data[n] };
    let order = order_by((0..data.len()).collect(), |&a, &b| call(key(a), key(b), with_) <= 0);
    with(window, |t| {
        if t.all.len() != order.len() {
            return;
        }
        let mut old: Vec<Option<Thing>> = mem::take(&mut t.all).into_iter().map(Some).collect();
        t.all = order.iter().filter_map(|&n| old[n].take()).collect();
        t.states = order.iter().map(|&n| t.states[n]).collect();
        t.mark = t.mark.and_then(|m| order.iter().position(|&n| n == m));
    });
    redraw(window);
    true
}
/// LVFINDINFO: flags (data 1, text 2, beginning 8, round 0x20), text, data.
fn find(window: Word, after: Long, at: *const Word, wide: bool) -> Long {
    let flags = get(at.cast::<u32>());
    let all = count(window) as Long;
    if window::style(window) & 0x1000 != 0 {
        // LVN_ODFINDITEM: the program looks itself.
        let mut about = [0 as Word; 10];
        put(about.as_mut_ptr().cast(), head(window, if wide { -179 } else { -152 }));
        put(about.as_mut_ptr().wrapping_add(3).cast(), after as i32 + 1);
        (0..either(5, 6)).for_each(|n| about[4 + n] = get(at.wrapping_add(n)));
        return tell(window, &mut about);
    }
    let text = (flags & 1 == 0).then(|| String::from_utf16_lossy(&text_at(get(at.wrapping_add(1)), wide)).to_lowercase());
    let data = get(at.wrapping_add(2)) as Long;
    let fits = |n: &Long| match &text {
        None => with(window, |t| t.all[*n as usize].data == data) == Some(true),
        Some(text) => {
            let own = String::from_utf16_lossy(&text_of(window, *n as usize, 0)).to_lowercase();
            if flags & 8 != 0 { own.starts_with(text.as_str()) } else { own == *text }
        }
    };
    let around = if flags & 0x20 != 0 { 0..(after + 1).clamp(0, all) } else { 0..0 };
    (after + 1..all).chain(around).find(|n| fits(n)).unwrap_or(-1)
}

// The name of a thing, changed in its place.

fn begin_edit(window: Word, n: usize) -> Word {
    if n >= count(window) {
        return 0;
    }
    end_edit(window, true);
    show(window, n);
    let wide = with(window, |t| t.wide) == Some(true);
    let item = Item { mask: 1, item: n as i32, ..EMPTY };
    // LVN_BEGINLABELEDIT
    if tell(window, &mut AboutItem { head: head(window, if wide { -175 } else { -105 }), item }) != 0 {
        return 0;
    }
    let s = shape(window);
    let words = parts(window, &s, n).2;
    let text = text_of(window, n, 0);
    let font = with(window, |t| t.font).unwrap_or(0);
    let long = common::measure(font, &text).0 + 40;
    let edit = window::make(New {
        ex: 0,
        class: "Edit",
        text: &text,
        style: ws::CHILD | ws::BORDER | ws::VISIBLE | 0x80,
        place: (words.left, words.top, long.min(s.client.0 - words.left).max(40), s.cell.1.min(common::line(font) + 6)),
        parent: window,
        menu: 1,
        instance: 0,
        with: 0,
    });
    send(edit, wm::SETFONT, if font != 0 { font } else { gdi::GUI_FONT }, 0);
    with(window, |t| (t.edit, t.edited) = (edit, n));
    message::focus(edit);
    send(edit, 0xb1, 0, -1);
    edit
}
fn end_edit(window: Word, keep: bool) {
    let Some((edit, n, wide)) = with(window, |t| (mem::replace(&mut t.edit, 0), t.edited, t.wide)) else { return };
    if edit == 0 {
        return;
    }
    let text = window::with(edit, |w| w.text.clone()).unwrap_or_default();
    let mut words: Vec<u8> = if wide { text.iter().chain([&0]).flat_map(|u| u.to_le_bytes()).collect() } else { String::from_utf16_lossy(&text).bytes().chain([0]).collect() };
    let item = Item { mask: 1, item: n as i32, text: if keep { words.as_mut_ptr() as Word } else { 0 }, room: words.len() as i32, ..EMPTY };
    // LVN_ENDLABELEDIT: the program says whether it is so.
    let fine = tell(window, &mut AboutItem { head: head(window, if wide { -176 } else { -106 }), item }) != 0;
    if keep && fine {
        with(window, |t| if let Some(first) = t.all.get_mut(n).and_then(|t| t.texts.first_mut()) { *first = Text::Is(text) });
    }
    window::destroy(edit);
    message::focus(window);
    redraw(window);
}

// Keys and pointer.

fn go(window: Word, to: usize) {
    let (control, shift) = (message::key_state(vk::CONTROL.into()) < 0, message::key_state(vk::SHIFT.into()) < 0);
    if control && !shift {
        set_state(window, to, FOCUSED, FOCUSED);
    } else {
        choose(window, to, false, shift);
    }
    show(window, to);
}
fn key(window: Word, code: u16) {
    // LVN_KEYDOWN
    #[repr(C, packed(4))]
    struct Key(Head, u16, u32);
    tell(window, &mut Key(head(window, -155), code, 0));
    let s = shape(window);
    if s.count == 0 {
        return;
    }
    let at = has_focus(window);
    let last = s.count as Long - 1;
    let page = match s.view { COLUMNS => s.rows() - 1, LIST => s.rows() * (s.client.0 / s.cell.0).max(1), _ => (s.client.1 / s.cell.1).max(1) * s.across() }.max(1);
    let (up, left) = match s.view { COLUMNS => (1, 0), LIST => (1, s.rows()), _ => (s.across(), 1) };
    let by = match code {
        vk::UP => -up,
        vk::DOWN => up,
        vk::LEFT | vk::RIGHT if s.view == COLUMNS => {
            with(window, |t| t.left += if code == vk::LEFT { -20 } else { 20 });
            lay_out(window);
            return;
        }
        vk::LEFT => -left,
        vk::RIGHT => left,
        vk::PRIOR => -page,
        vk::NEXT => page,
        vk::HOME => return go(window, 0),
        vk::END => return go(window, last as usize),
        vk::SPACE => {
            let Some(n) = at else { return };
            if with(window, |t| t.ex & CHECKS != 0) == Some(true) {
                turn_check(window, n);
            } else {
                choose(window, n, message::key_state(vk::CONTROL.into()) < 0, false);
            }
            return;
        }
        vk::RETURN => {
            // NM_RETURN, LVN_ITEMACTIVATE
            notify(window, -4);
            if at.is_some() {
                tell(window, &mut about(window, -114, at));
            }
            return;
        }
        // F2
        0x71 if window::style(window) & 0x200 != 0 => {
            if let Some(n) = at {
                begin_edit(window, n);
            }
            return;
        }
        _ => return,
    };
    go(window, at.map_or(0, |n| (n as Long + Long::from(by)).clamp(0, last) as usize));
}
fn turn_check(window: Word, n: usize) {
    let now = with(window, |t| t.states.get(n).map_or(0, |s| s >> 12 & 0xf)).unwrap_or(0);
    if now != 0 {
        set_state(window, n, if now == 1 { 0x2000 } else { 0x1000 }, 0xf000);
    }
}
fn letter(window: Word, unit: u16) {
    if unit < 32 {
        return;
    }
    let now = wolfos::ticks();
    let Some(text) = with(window, |t| {
        if now - t.searched.1 > 100 {
            t.searched.0.clear();
        }
        t.searched.0 += &String::from_utf16_lossy(&[unit]);
        t.searched.1 = now;
        t.searched.0.clone()
    }) else { return };
    // The same letter again goes to the next one.
    let first = text.chars().next().unwrap_or(' ');
    let again = text.chars().all(|c| c == first);
    let wanted: Vec<u16> = if again { String::from(first) } else { text }.encode_utf16().chain([0]).collect();
    let from = has_focus(window).map_or(-1, |n| n as Long) - Long::from(!again);
    let record = [0x2a as Word, wanted.as_ptr() as Word, 0, 0, 0];
    let found = find(window, from, record.as_ptr(), true);
    if found >= 0 {
        choose(window, found as usize, false, false);
        show(window, found as usize);
    }
}
fn pressed(window: Word, what: u32, w: Word, l: Long) {
    let at = unpair(l);
    end_edit(window, true);
    if focused() != window {
        message::focus(window);
    }
    let (n, on, sub) = hit(window, at);
    let (more, range) = (w & 8 != 0, w & 4 != 0);
    let right = matches!(what, 0x204 | 0x206);
    let double = matches!(what, wm::LBUTTONDBLCLK | 0x206);
    let whole = with(window, |t| t.ex & WHOLE_ROW != 0) == Some(true);
    let n = n.filter(|_| sub == 0 || whole || right);
    let was = n.is_some_and(|n| with(window, |t| t.states.get(n).is_some_and(|s| s & SELECTED != 0)) == Some(true));
    if let Some(n) = n {
        if on == 8 && !right && sub == 0 {
            turn_check(window, n);
        } else if right && was || was && !more && !range && !right {
            // One of several stays with the others until the button is let go.
            set_state(window, n, FOCUSED, FOCUSED);
        } else {
            choose(window, n, more && !right, range && !right);
        }
    } else if !more && !range {
        set_states(window, -1, 0, SELECTED);
    }
    if !double {
        drag_or_click(window, n, at, right, was && !more && !range);
    }
    if window::is_window(window) == 0 {
        return;
    }
    let keys = u32::from(more) << 1 | u32::from(range) << 2;
    let code = match (right, double) { (false, false) => -2, (false, true) => -3, (true, false) => -5, _ => -6 };
    let (item, _, sub) = hit(window, at);
    tell(window, &mut About { sub: sub as i32, at, keys, ..about(window, code, item) });
    if double && !right && n.is_some() {
        tell(window, &mut About { at, keys, ..about(window, -114, n) });
    }
    if right && !double {
        let at = window::client_to_screen(window, at);
        send(window, wm::CONTEXTMENU, window, pair(at.0, at.1));
    }
}
/// Until the button is let go: a thing that is moved begins a drag; on nothing
/// a frame chooses what is in it.
fn drag_or_click(window: Word, n: Option<usize>, from: Point, right: bool, only_then: bool) {
    let before: Vec<u32> = with(window, |t| t.states.clone()).unwrap_or_default();
    let frames = n.is_none() && !right && window::style(window) & 4 == 0;
    message::set_capture(window);
    let mut dragged = false;
    message::modal(|m| {
        if message::captured() != window || matches!(m.what, wm::LBUTTONUP | 0x205) {
            return false;
        }
        let at = window::screen_to_client(window, m.at);
        if m.what != wm::MOUSEMOVE || !dragged && (at.0 - from.0).abs() < 5 && (at.1 - from.1).abs() < 5 {
            return true;
        }
        dragged = true;
        if let Some(n) = n {
            // LVN_BEGINDRAG, LVN_BEGINRDRAG
            message::release_capture();
            tell(window, &mut About { at: from, ..about(window, if right { -111 } else { -109 }, Some(n)) });
            return false;
        }
        if frames {
            let frame = Place::new(from.0, from.1, at.0, at.1).ordered();
            let s = shape(window);
            for n in s.seen() {
                let inside = !s.place(n).common(&frame).is_empty();
                let was = before.get(n).copied().unwrap_or(0) & SELECTED != 0;
                set_state(window, n, if inside || was { SELECTED } else { 0 }, SELECTED);
            }
            window::update(window);
        }
        true
    });
    if message::captured() == window {
        message::release_capture();
    }
    if !dragged && only_then && let Some(n) = n && window::is_window(window) != 0 {
        choose(window, n, false, false);
    }
}

fn set_font(window: Word, font: Word) {
    let titles = with(window, |t| {
        t.font = font;
        t.titles
    }).unwrap_or(0);
    with_titles(titles, |t| t.font = font);
    lay_out(window);
}
/// LVCOLUMN: mask 0, format 4, width 8, text 16, room 24, sub 28, image 32, order 36
fn read_column(from: *const u8, title: &mut Title, wide: bool) -> Option<usize> {
    let word = |n: usize| get(from.wrapping_add(n).cast::<u32>());
    let mask = word(0);
    if mask & 1 != 0 { title.format = word(4) & 3 | title.format & 0x600 | (word(4) & 0x800) }
    if mask & 2 != 0 { title.width = (word(8) as i32).max(0) }
    if mask & 4 != 0 { title.text = text_at(get(from.wrapping_add(either(16, 12)).cast()), wide) }
    if mask & 8 != 0 { title.data = word(either(28, 20)) as Long }
    if mask & 0x10 != 0 { title.image = word(either(32, 24)) as i32 }
    (mask & 0x20 != 0).then(|| word(either(36, 28)) as usize)
}
pub extern "win64" fn proc(window: Word, what: u32, w: Word, l: Long) -> Long {
    let titles_of = || with(window, |t| t.titles).unwrap_or(0);
    match what {
        wm::NCCREATE => {
            window::with(window, |v| {
                v.state = Some(Box::new(Things {
                    all: Vec::new(),
                    states: Vec::new(),
                    titles: 0,
                    font: 0,
                    images: [0; 3],
                    ex: 0,
                    colours: [gdi::system(5), NO_COLOUR, gdi::system(8)],
                    spacing: (0, 0),
                    top: 0,
                    left: 0,
                    mark: None,
                    searched: (String::new(), 0),
                    wide: true,
                    still: false,
                    wide_column: 0,
                    edit: 0,
                    edited: 0,
                }));
            });
        }
        wm::CREATE => {
            let wide = common::wide_parent(window);
            let style = window::style(window);
            // LVS_NOCOLUMNHEADER, LVS_NOSORTHEADER
            let shown = style & 3 == COLUMNS && style & 0x4000 == 0;
            let titles = window::make(New { ex: 0, class: "SysHeader32", text: &[], style: ws::CHILD | if shown { ws::VISIBLE } else { 0 } | if style & 0x8000 == 0 { 2 } else { 0 }, place: (0, 0, 0, 0), parent: window, menu: 0, instance: 0, with: 0 });
            with(window, |t| (t.wide, t.titles) = (wide, titles));
            return 0;
        }
        wm::NCDESTROY => {
            // Unless LVS_SHAREIMAGELISTS the lists go with it.
            if window::style(window) & 0x40 == 0 && let Some(images) = with(window, |t| t.images) {
                images.into_iter().filter(|&i| i != 0).for_each(|i| {
                    common::list_destroy(i);
                });
            }
        }
        wm::ERASEBKGND => return 1,
        wm::PAINT | wm::PRINTCLIENT => return painted(window, w, |dc, all| draw(window, dc, all)),
        wm::SIZE => {
            lay_out(window);
            return 0;
        }
        wm::STYLECHANGED => {
            let style = window::style(window);
            let titles = titles_of();
            if titles != 0 {
                window::show_window_as(titles, if style & 3 == COLUMNS && style & 0x4000 == 0 { 5 } else { 0 });
            }
            if style & 3 == LIST {
                (0..count(window)).for_each(|n| widen(window, n));
            }
            with(window, |t| (t.top, t.left) = (0, 0));
            lay_out(window);
            return 0;
        }
        wm::SETFONT => {
            set_font(window, w);
            return 0;
        }
        wm::GETFONT => return with(window, |t| t.font as Long).unwrap_or(0),
        wm::SETREDRAW => {
            with(window, |t| t.still = w == 0);
            if w != 0 {
                lay_out(window);
            }
        }
        wm::SETFOCUS | wm::KILLFOCUS => {
            if what == wm::SETFOCUS && has_focus(window).is_none() && count(window) > 0 {
                set_state(window, 0, FOCUSED, FOCUSED);
            }
            redraw(window);
            // NM_SETFOCUS, NM_KILLFOCUS
            notify(window, if what == wm::SETFOCUS { -7 } else { -8 });
            return 0;
        }
        // DLGC_WANTARROWS, DLGC_WANTCHARS
        wm::GETDLGCODE => return if with(window, |t| t.edit) != Some(0) { 4 } else { 0x81 },
        wm::KEYDOWN => {
            key(window, w as u16);
            return 0;
        }
        wm::CHAR => {
            letter(window, w as u16);
            return 0;
        }
        wm::LBUTTONDOWN | wm::LBUTTONDBLCLK | 0x204 | 0x206 => {
            pressed(window, what, w, l);
            return 0;
        }
        wm::MOUSEWHEEL => {
            let by = -i32::from((w >> 16) as i16) / 40;
            let s = shape(window);
            with(window, |t| match s.view {
                COLUMNS => t.top += by,
                LIST => t.left += by.signum() * s.cell.0,
                _ => t.top += by * 16,
            });
            lay_out(window);
            return 0;
        }
        wm::VSCROLL | wm::HSCROLL => {
            let s = shape(window);
            let down = what == wm::VSCROLL;
            let (line, page) = match (down, s.view) { (true, COLUMNS) => (1, s.rows()), (true, _) => (16, s.client.1), (_, LIST) => (s.cell.0, s.client.0), _ => (16, s.client.0) };
            let mut about = [28, 0x17, 0, 0, 0, 0, 0];
            scroll::get_info(window, u32::from(down), about.as_mut_ptr());
            let now = if down { s.first } else { s.left };
            let to = match w & 0xffff { 0 => now - line, 1 => now + line, 2 => now - page, 3 => now + page, 4 | 5 => about[6], 6 => 0, 7 => i32::MAX, _ => return 0 };
            with(window, |t| if down { t.top = to } else { t.left = to });
            lay_out(window);
            return 0;
        }
        wm::COMMAND => {
            // The field lost the keys: what is in it counts.
            if l != 0 && with(window, |t| t.edit as Long) == Some(l) && w >> 16 == 0x200 {
                end_edit(window, true);
            }
            return 0;
        }
        wm::NOTIFY => {
            let about = get(l as *const Head);
            if about.from == titles_of() && about.from != 0 {
                let n = get((l as *const i32).wrapping_add(either(6, 3)));
                match about.code {
                    -301 | -321 | -307 | -327 => lay_out(window),
                    -305 | -325 => {
                        send(window, 0x101e, n as Word, -1);
                    }
                    // LVN_COLUMNCLICK
                    -302 | -322 => {
                        let mut click = self::about(window, -108, None);
                        click.sub = n;
                        tell(window, &mut click);
                    }
                    _ => {}
                }
                return 0;
            }
        }
        0x1000 => return with(window, |t| t.colours[0] as Long).unwrap_or(0),
        0x1001 | 0x1024 | 0x1026 => {
            with(window, |t| t.colours[match what { 0x1001 => 0, 0x1026 => 1, _ => 2 }] = l as u32);
            redraw(window);
            return 1;
        }
        0x1023 => return with(window, |t| t.colours[2] as Long).unwrap_or(0),
        0x1025 => return with(window, |t| t.colours[1] as Long).unwrap_or(0),
        0x1002 => return with(window, |t| t.images.get(w as usize).map_or(0, |i| *i as Long)).unwrap_or(0),
        0x1003 => {
            let old = with(window, |t| t.images.get_mut(w as usize).map_or(0, |i| mem::replace(i, l as Word))).unwrap_or(0);
            lay_out(window);
            return old as Long;
        }
        0x1004 => return count(window) as Long,
        0x1005 | 0x104b => {
            let item = read_item(l as *const u8);
            let (n, sub, to) = (item.item as usize, item.sub.max(0) as usize, l as *mut u8);
            if item.item < 0 || n >= count(window) {
                return 0;
            }
            if item.mask & 1 != 0 { text_to(&text_of(window, n, sub), item.text, item.room.max(0) as usize, what == 0x104b); }
            if item.mask & 2 != 0 { put(to.wrapping_add(either(36, 28)).cast(), image_of(window, n, sub)) }
            let Some((data, state, indent)) = with(window, |t| (t.all.get(n).map_or(0, |t| t.data), t.states[n], t.all.get(n).map_or(0, |t| t.indent))) else { return 0 };
            if item.mask & 4 != 0 { put(to.wrapping_add(either(40, 32)).cast(), data) }
            if item.mask & 8 != 0 { put(to.wrapping_add(12).cast(), state & item.state_mask) }
            if item.mask & 0x10 != 0 { put(to.wrapping_add(either(48, 36)).cast(), indent) }
            return 1;
        }
        0x1006 | 0x104c => return set_item(window, &read_item(l as *const u8), what == 0x104c).into(),
        0x1007 | 0x104d => return insert(window, &read_item(l as *const u8), what == 0x104d),
        0x1008 => return remove(window, w as usize).into(),
        0x1009 => {
            remove_all(window);
            return 1;
        }
        0x100c => return next(window, Long::from(w as i32), l as u32),
        0x100d | 0x1053 => return find(window, Long::from(w as i32), l as *const Word, what == 0x1053),
        0x100e => {
            let s = shape(window);
            if w as usize >= s.count {
                return 0;
            }
            // LVIR_*: all 0, picture 1, words 2, both 3
            let (_, picture, words) = parts(window, &s, w as usize);
            put(l as *mut Place, match get(l as *const i32) { 1 => picture, 2 => words, 3 => picture.around(&words), _ => s.place(w as usize) });
            return 1;
        }
        0x1010 => {
            let s = shape(window);
            let place = s.place(w as usize);
            put(l as *mut Point, (place.left, place.top));
            return ((w as usize) < s.count).into();
        }
        0x1011 | 0x1057 => return (common::measure(with(window, |t| t.font).unwrap_or(0), &text_at(l as Word, what == 0x1057)).0 + 12).into(),
        0x1012 | 0x1039 => {
            // LVHITTESTINFO: point, flags, item, sub
            let to = l as *mut i32;
            let (n, on, sub) = hit(window, get(l as *const Point));
            let n = n.filter(|_| what == 0x1039 || sub == 0 || with(window, |t| t.ex & WHOLE_ROW != 0) == Some(true));
            put(to.wrapping_add(2), if n.is_some() { on as i32 } else { 1 });
            put(to.wrapping_add(3), n.map_or(-1, |n| n as i32));
            if what == 0x1039 {
                put(to.wrapping_add(4), sub as i32);
            }
            return n.map_or(-1, |n| n as Long);
        }
        0x1013 => {
            show(window, w as usize);
            return 1;
        }
        0x1014 => {
            let s = shape(window);
            with(window, |t| {
                t.left += w as i32;
                t.top += if s.view == COLUMNS { l as i32 / s.cell.1 } else { l as i32 };
            });
            lay_out(window);
            return 1;
        }
        0x1015 | 0x1016 | 0x102a => {
            redraw(window);
            return 1;
        }
        0x1017 | 0x1076 => return begin_edit(window, w as usize) as Long,
        0x1018 => return with(window, |t| t.edit as Long).unwrap_or(0),
        0x101b | 0x1061 | 0x101a | 0x1060 => {
            let (wide, inserts) = (matches!(what, 0x1061 | 0x1060), matches!(what, 0x101b | 0x1061));
            let titles = titles_of();
            let old = if inserts { Some(Title { text: Vec::new(), width: 10, format: 0, data: 0, image: 0 }) } else { with_titles(titles, |t| t.all.get(w as usize).cloned()).flatten() };
            let Some(mut title) = old else { return 0 };
            let order = read_column(l as *const u8, &mut title, wide);
            let done = if inserts {
                insert_title(titles, w as usize, title, order)
            } else {
                with_titles(titles, |t| t.all[w as usize] = title);
                1
            };
            lay_out(window);
            return done;
        }
        0x1019 | 0x105f => {
            let Some(title) = with_titles(titles_of(), |t| t.all.get(w as usize).cloned()).flatten() else { return 0 };
            let to = l as *mut u8;
            let mask = get(to.cast::<u32>());
            if mask & 1 != 0 { put(to.wrapping_add(4).cast(), title.format & 0x803) }
            if mask & 2 != 0 { put(to.wrapping_add(8).cast(), title.width) }
            if mask & 4 != 0 { text_to(&title.text, get(to.wrapping_add(either(16, 12)).cast()), get(to.wrapping_add(either(24, 16)).cast::<i32>()).max(0) as usize, what == 0x105f); }
            if mask & 8 != 0 { put(to.wrapping_add(either(28, 20)).cast(), title.data as i32) }
            if mask & 0x10 != 0 { put(to.wrapping_add(either(32, 24)).cast(), title.image) }
            return 1;
        }
        0x101c => {
            let done = send(titles_of(), 0x1202, w, 0);
            with(window, |t| t.all.iter_mut().for_each(|t| if (w as usize) < t.texts.len() && w != 0 { t.texts.remove(w as usize); }));
            lay_out(window);
            return done;
        }
        0x101d => return with_titles(titles_of(), |t| t.all.get(w as usize).map_or(0, |t| t.width.into())).unwrap_or(0),
        0x101e => {
            if view(window) != COLUMNS {
                with(window, |t| t.wide_column = l as i32 & 0xffff);
                lay_out(window);
                return 1;
            }
            // LVSCW_AUTOSIZE -1, and -2 with the title too
            let n = w as usize;
            let titles = titles_of();
            let width = match l as i16 {
                -1 | -2 => {
                    let title = with_titles(titles, |t| t.all.get(n).map(|t| t.text.clone())).flatten().unwrap_or_default();
                    let own = if l as i16 == -2 { common::measure(with(window, |t| t.font).unwrap_or(0), &title).0 + 16 } else { 0 };
                    // The last column takes the rest.
                    let columns = columns(titles);
                    let rest = columns.last().filter(|c| l as i16 == -2 && c.0 == n).map_or(0, |c| window::client_size(window).0 - c.1);
                    (0..count(window).min(2000)).map(|k| own_width(window, k, n)).max().unwrap_or(0).max(own).max(rest)
                }
                _ => l as i32 & 0xffff,
            };
            let done = with_titles(titles, |t| t.all.get_mut(n).map(|t| t.width = width)).flatten().is_some();
            lay_out(window);
            return done.into();
        }
        0x101f => return titles_of() as Long,
        0x1027 => return match view(window) { COLUMNS | LIST => shape(window).seen().start as Long, _ => 0 },
        0x1028 => {
            let s = shape(window);
            return match s.view { COLUMNS => s.rows(), LIST => s.rows() * (s.client.0 / s.cell.0).max(1), _ => s.count as i32 }.into();
        }
        0x1029 => {
            let s = shape(window);
            put(l as *mut Point, (s.left, if s.view == COLUMNS { 0 } else { s.first }));
            return (s.view != COLUMNS && s.view != LIST).into();
        }
        0x102b => {
            let item = l as *const u32;
            return set_states(window, Long::from(w as i32), get(item.wrapping_add(3)), get(item.wrapping_add(4))).into();
        }
        0x102c => return with(window, |t| t.states.get(w as usize).map_or(0, |s| (s & l as u32) as Long)).unwrap_or(0),
        0x102d | 0x1073 | 0x102e | 0x1074 => {
            let at = l as *const u8;
            let (sub, text, room) = (get(at.wrapping_add(8).cast::<i32>()), get(at.wrapping_add(either(24, 20)).cast::<Word>()), get(at.wrapping_add(either(32, 24)).cast::<i32>()));
            let wide = matches!(what, 0x1073 | 0x1074);
            if matches!(what, 0x102e | 0x1074) {
                return set_item(window, &Item { mask: 1, item: w as i32, sub, text, ..EMPTY }, wide).into();
            }
            if w as usize >= count(window) {
                return 0;
            }
            return text_to(&text_of(window, w as usize, sub.max(0) as usize), text, room.max(0) as usize, wide) as Long;
        }
        0x102f => {
            // Only the program knows them; elsewhere it is a hint.
            if window::style(window) & 0x1000 != 0 {
                with(window, |t| {
                    t.states.clear();
                    t.states.resize((w as usize).min(1 << 20), 0);
                });
                if view(window) == LIST {
                    (0..count(window).min(500)).for_each(|n| widen(window, n));
                }
                lay_out(window);
            }
            return 1;
        }
        0x1030 | 0x1051 => return sort(window, w, l as Word, what == 0x1051).into(),
        0x1032 => return with(window, |t| t.states.iter().filter(|s| **s & SELECTED != 0).count() as Long).unwrap_or(0),
        0x1033 => {
            let cell = shape(window).cell;
            return pair(cell.0, cell.1);
        }
        0x1035 => {
            let old = shape(window).cell;
            with(window, |t| t.spacing = if l as i32 == -1 { (0, 0) } else { unpair(l) });
            lay_out(window);
            return pair(old.0, old.1);
        }
        0x1036 => {
            let old = with(window, |t| {
                let new = if w != 0 { t.ex & !(w as u32) | l as u32 & w as u32 } else { l as u32 };
                if new & CHECKS != 0 && t.ex & CHECKS == 0 {
                    t.states.iter_mut().filter(|s| **s >> 12 & 0xf == 0).for_each(|s| *s |= 0x1000);
                }
                mem::replace(&mut t.ex, new)
            }).unwrap_or(0);
            // Boxes are pictures for states, drawn here.
            if with(window, |t| t.ex & CHECKS != 0 && t.images[2] == 0) == Some(true) {
                let made = check_pictures(false);
                with(window, |t| t.images[2] = made);
            }
            lay_out(window);
            return old as Long;
        }
        0x1037 => return with(window, |t| t.ex as Long).unwrap_or(0),
        0x1038 => {
            let to = l as *mut Place;
            let asked = get(to);
            let s = shape(window);
            let Some(&(_, from, end)) = s.columns.iter().find(|c| c.0 as i32 == asked.top) else { return 0 };
            let whole = s.place(w as usize);
            put(to, if asked.top == 0 && asked.left == 2 { parts(window, &s, w as usize).2 } else { Place::new(from - s.left, whole.top, end - s.left, whole.bottom) });
            return 1;
        }
        0x103a => return send(titles_of(), 0x1212, w, l),
        0x103b => return send(titles_of(), 0x1211, w, l),
        0x1042 => return with(window, |t| t.mark.map_or(-1, |m| m as Long)).unwrap_or(-1),
        0x1043 => return with(window, |t| mem::replace(&mut t.mark, usize::try_from(l as i32).ok()).map_or(-1, |m| m as Long)).unwrap_or(-1),
        0x108e => {
            window::with(window, |v| v.style = v.style & !3 | (w as u32).min(3));
            return send(window, wm::STYLECHANGED, 0, 0) + 1;
        }
        0x108f => return view(window) as Long,
        0x10b6 => {
            let s = shape(window);
            return (s.seen().contains(&(w as usize)) && s.place(w as usize).top < s.client.1).into();
        }
        _ => {}
    }
    window::default_w(window, what, w, l)
}
/// One more line with a picture and its texts, for ourselves.
pub fn add_row(window: Word, image: i32, texts: &[&str]) {
    with(window, |t| {
        t.all.push(Thing { texts: texts.iter().map(|t| Text::Is(t.encode_utf16().collect())).collect(), images: vec![image], ..Thing::default() });
        t.states.push(0);
    });
}
pub fn add_title(window: Word, text: &str, width: i32, right: bool) {
    let titles = with(window, |t| t.titles).unwrap_or(0);
    insert_title(titles, usize::MAX, Title { text: text.encode_utf16().collect(), width, format: right.into(), data: 0, image: 0 }, None);
}
/// Only the lines that are chosen.
pub fn chosen(window: Word) -> Vec<usize> {
    with(window, |t| (0..t.states.len()).filter(|&n| t.states[n] & SELECTED != 0).collect()).unwrap_or_default()
}
/// An empty and a full box; trees have a picture for no box before them.
pub fn check_pictures(none_first: bool) -> Word {
    let list = common::list_create(16, 16, 0x20, 2, 0);
    for on in [None, Some(0), Some(1)].into_iter().skip(usize::from(!none_first)) {
        let dc = gdi::compatible_dc(0);
        let bitmap = gdi::compatible_bitmap(window::get_dc(0), 16, 16);
        let old = gdi::select_object(dc, bitmap);
        gdi::fill_colour(dc, Place::new(0, 0, 16, 16), 0xff00ff);
        if let Some(on) = on {
            control::draw_check(dc, Place::sized(1, 1, 13, 13), false, on, false);
        }
        gdi::select_object(dc, old);
        gdi::delete_dc(dc);
        common::list_add_masked(list, bitmap, 0xff00ff);
        gdi::delete_object(bitmap);
    }
    list
}
pub fn classes(windows: &mut window::Windows) {
    for (name, call) in [("SysListView32", proc as window::Call), ("SysHeader32", titles), ("SysTreeView32", crate::tree::proc)] {
        windows.add_class(name, 11, window::Proc::own(call), 0, user::ARROW, 0);
    }
}
