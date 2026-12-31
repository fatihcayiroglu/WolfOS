//! Tabs (SysTabControl32), a thumb on a line (msctls_trackbar32), two arrows
//! beside a number (msctls_updown32), and procedures put before a window's
//! own (SetWindowSubclass), for `common` (ADR-0518).

use alloc::{boxed::Box, collections::BTreeMap, format, string::String, vec::Vec};
use core::mem;

use crate::{Long, Word, either};
use crate::common::{self, Head, Look, head, notify, painted, tell, text_at, text_to, use_font};
use crate::global::Global;
use crate::message::{self, focused, send, vk};
use crate::raw::{get, maybe, put};
use crate::window::{self, New, Proc, Windows, pair, state, unpair, wm, ws};
use crate::{control, gdi, scroll, sign, user};
use wolfos_winpe::draw::{Place, Point};

pub fn classes(windows: &mut Windows) {
    for (name, call) in [("SysTabControl32", tabs as window::Call), ("msctls_trackbar32", slider), ("msctls_updown32", arrows)] {
        windows.add_class(name, 11, Proc::own(call), 0, sign::ARROW, 0);
    }
}

// Tabs.

#[derive(Clone, Default)]
struct Tab {
    text: Vec<u16>,
    image: i32,
    state: u32,
    data: Long,
    place: Place,
}
#[derive(Default)]
struct Tabs {
    all: Vec<Tab>,
    chosen: i32,
    font: Word,
    images: Word,
    size: Point,
    padding: Point,
    least: i32,
    /// How far they are moved, where not all have room.
    from: i32,
    /// Of all rows.
    height: i32,
    tips: Word,
}
fn with_tabs<R>(window: Word, f: impl FnOnce(&mut Tabs) -> R) -> Option<R> {
    state::<Tabs, R>(window, f)
}
fn place_tabs(window: Word) {
    let (width, height) = window::client_size(window);
    let style = window::style(window);
    let Some((font, images, size, padding, least, texts)) = with_tabs(window, |t| (t.font, t.images, t.size, t.padding, t.least, t.all.iter().map(|t| (t.text.clone(), t.image)).collect::<Vec<_>>())) else { return };
    let (mut picture, mut _high) = (0, 0);
    if images != 0 {
        common::list_size(images, &mut picture, &mut _high);
    }
    let words = |text: &[u16]| if text.is_empty() { 0 } else { common::measure(font, text).0 };
    // TCS_FIXEDWIDTH; one that the program draws is still as wide as its text.
    let fixed = style & 0x400 != 0 && size.0 > 0;
    let widths: Vec<i32> = texts.iter().map(|(text, image)| if fixed { size.0 } else { (words(text) + 2 * padding.0 + if *image >= 0 && images != 0 { picture + 4 } else { 0 }).max(least) }).collect();
    let tall = if size.1 > 0 { size.1 } else { (common::line(font) + 2 * padding.1).max(_high + 4) };
    with_tabs(window, |t| {
        let (mut x, mut row) = (2, 0);
        for (tab, &w) in t.all.iter_mut().zip(&widths) {
            if style & 0x200 != 0 && x > 2 && x + w > width - 2 {
                (x, row) = (2, row + 1);
            }
            tab.place = Place::sized(x, 2 + row * tall, w, tall);
            x += w;
        }
        t.height = (row + 1) * tall + 2;
        let bottom = style & 2 != 0;
        // The chosen one is always seen.
        let end = t.all.last().map_or(0, |t| t.place.right);
        if style & 0x200 != 0 || end <= width - 2 {
            t.from = 0;
        } else {
            t.from = t.from.clamp(0, (end - width + 2).max(0));
            if let Some(place) = t.all.get(t.chosen as usize).map(|t| t.place) {
                t.from = t.from.max(place.right - width + 2).min((place.left - 2).max(0));
            }
        }
        let (from, down) = (t.from, if bottom { height - t.height - 2 } else { 0 });
        t.all.iter_mut().for_each(|t| t.place = t.place.moved(-from, down));
    });
    window::invalidate(window, None, false);
}
fn draw_tabs(window: Word, dc: Word, all: Place) {
    let style = window::style(window);
    gdi::fill_dressed(dc, all, 0xf0f0f0);
    let Some((tabs, chosen, font, images, height)) = with_tabs(window, |t| (t.all.clone(), t.chosen, t.font, t.images, t.height)) else { return };
    let (buttons, bottom) = (style & 0x100 != 0, style & 2 != 0);
    if !buttons {
        let page = if bottom { Place { bottom: all.bottom - height, ..all } } else { Place { top: height, ..all } };
        gdi::fill_dressed(dc, page, 0xdcdcdc);
        gdi::fill_dressed(dc, page.grown(-1, -1), 0xf9f9f9);
    }
    use_font(dc, font);
    for (n, tab) in tabs.iter().enumerate() {
        let on = n as i32 == chosen;
        let place = if on && !buttons { if bottom { Place { top: tab.place.top - 1, ..tab.place } } else { Place { top: tab.place.top - 2, bottom: tab.place.bottom + 1, ..tab.place } } } else { tab.place };
        gdi::fill_dressed(dc, place, 0xd0d0d0);
        let field = if on { if buttons { 0xcce4f7 } else { 0xf9f9f9 } } else { 0xf0f0f0 };
        let inner = place.grown(-1, -1);
        gdi::fill_dressed(dc, if on && !buttons { if bottom { Place { top: place.top, ..inner } } else { Place { bottom: place.bottom, ..inner } } } else { inner }, field);
        if style & 0x2000 != 0 {
            let id = control::id(window);
            let mut item = user::DrawItem { kind: 101, id: id as u32, item: n as u32, action: 1, state: on.into(), window, dc, place: inner, data: tab.data as Word };
            send(window::get_ancestor(window, 1), wm::DRAWITEM, id, &raw mut item as Long);
            continue;
        }
        let mut words = inner;
        if images != 0 && tab.image >= 0 {
            let (mut x, mut y) = (0, 0);
            common::list_size(images, &mut x, &mut y);
            common::draw_from(images, tab.image, dc, (inner.left + 4, (inner.top + inner.bottom - y) / 2), Look::Plain);
            words.left += x + 4;
        }
        user::draw_text(dc, &tab.text, &mut words, 0x25);
        if on && focused() == window {
            gdi::dotted_frame(dc, place.grown(-3, -3));
        }
    }
}
/// TCN_SELCHANGING may forbid it, TCN_SELCHANGE says that it is so.
fn choose_tab(window: Word, n: i32) {
    let fine = with_tabs(window, |t| n != t.chosen && (0..t.all.len() as i32).contains(&n)) == Some(true);
    if fine && notify(window, -552) == 0 {
        with_tabs(window, |t| t.chosen = n);
        place_tabs(window);
        notify(window, -551);
    }
}
/// TCITEM: mask 0, state 4, its mask 8, text 16, room 24, image 28, data 32.
fn read_tab(from: *const u8, tab: &mut Tab, wide: bool) {
    let word = |n: usize| get(from.wrapping_add(n).cast::<u32>());
    let mask = word(0);
    if mask & 1 != 0 { tab.text = text_at(get(from.wrapping_add(either(16, 12)).cast()), wide) }
    if mask & 2 != 0 { tab.image = word(either(28, 20)) as i32 }
    if mask & 8 != 0 { tab.data = get(from.wrapping_add(either(32, 24)).cast()) }
    if mask & 0x10 != 0 { tab.state = tab.state & !word(8) | word(4) & word(8) }
}
extern "win64" fn tabs(window: Word, what: u32, w: Word, l: Long) -> Long {
    match what {
        wm::NCCREATE => {
            window::with(window, |v| {
                // The pages lie above it, beside it as windows.
                v.style |= ws::CLIPSIBLINGS;
                v.state = Some(Box::new(Tabs { chosen: -1, padding: (6, 3), ..Tabs::default() }));
            });
        }
        wm::ERASEBKGND => return 1,
        wm::PAINT | wm::PRINTCLIENT => return painted(window, w, |dc, all| draw_tabs(window, dc, all)),
        wm::SIZE | wm::STYLECHANGED => {
            place_tabs(window);
            return 0;
        }
        wm::SETFONT => {
            with_tabs(window, |t| t.font = w);
            place_tabs(window);
            return 0;
        }
        wm::GETFONT => return with_tabs(window, |t| t.font as Long).unwrap_or(0),
        wm::SETFOCUS | wm::KILLFOCUS => {
            window::invalidate(window, None, false);
            return 0;
        }
        wm::GETDLGCODE => return 0x81,
        // Beside the tabs it is what is behind it.
        wm::NCHITTEST => {
            let at = window::screen_to_client(window, unpair(l));
            let on = with_tabs(window, |t| t.all.iter().any(|t| t.place.holds(at.0, at.1))).unwrap_or(false);
            return if on { 1 } else { -1 };
        }
        wm::LBUTTONDOWN | wm::LBUTTONDBLCLK => {
            let at = unpair(l);
            // TCS_FOCUSNEVER, TCS_FOCUSONBUTTONDOWN
            let style = window::style(window);
            if let Some((n, chosen)) = with_tabs(window, |t| t.all.iter().position(|t| t.place.holds(at.0, at.1)).map(|n| (n as i32, t.chosen))).flatten() {
                if style & 0x8000 == 0 && (n == chosen || style & 0x1000 != 0) {
                    message::focus(window);
                }
                choose_tab(window, n);
                notify(window, -2);
            }
            return 0;
        }
        0x205 => {
            notify(window, -5);
        }
        wm::KEYDOWN => {
            #[repr(C, packed(4))]
            struct Key(Head, u16, u32);
            tell(window, &mut Key(head(window, -550), w as u16, 0));
            let n = with_tabs(window, |t| t.chosen).unwrap_or(0);
            match w as u16 {
                vk::LEFT => choose_tab(window, n - 1),
                vk::RIGHT => choose_tab(window, n + 1),
                _ => {}
            }
            return 0;
        }
        0x1302 => return with_tabs(window, |t| t.images as Long).unwrap_or(0),
        0x1303 => {
            let old = with_tabs(window, |t| mem::replace(&mut t.images, l as Word)).unwrap_or(0);
            place_tabs(window);
            return old as Long;
        }
        0x1304 => return with_tabs(window, |t| t.all.len() as Long).unwrap_or(0),
        0x1305 | 0x133c => {
            let Some(tab) = with_tabs(window, |t| t.all.get(w as usize).cloned()).flatten() else { return 0 };
            let to = l as *mut u8;
            let mask = get(to.cast::<u32>());
            if mask & 1 != 0 { text_to(&tab.text, get(to.wrapping_add(either(16, 12)).cast()), get(to.wrapping_add(either(24, 16)).cast::<i32>()).max(0) as usize, what == 0x133c); }
            if mask & 2 != 0 { put(to.wrapping_add(either(28, 20)).cast(), tab.image) }
            if mask & 8 != 0 { put(to.wrapping_add(either(32, 24)).cast(), tab.data) }
            if mask & 0x10 != 0 { put(to.wrapping_add(4).cast(), tab.state) }
            return 1;
        }
        0x1306 | 0x133d => {
            let done = with_tabs(window, |t| t.all.get_mut(w as usize).map(|t| read_tab(l as *const u8, t, what == 0x133d))).flatten().is_some();
            place_tabs(window);
            return done.into();
        }
        0x1307 | 0x133e => {
            let mut tab = Tab { image: -1, ..Tab::default() };
            read_tab(l as *const u8, &mut tab, what == 0x133e);
            let at = with_tabs(window, |t| {
                let at = (w as usize).min(t.all.len());
                t.all.insert(at, tab);
                // The first is chosen, and what is chosen stays so.
                if t.chosen < 0 { t.chosen = 0 } else if at as i32 <= t.chosen { t.chosen += 1 }
                at as Long
            }).unwrap_or(-1);
            place_tabs(window);
            return at;
        }
        0x1308 => {
            let done = with_tabs(window, |t| {
                let n = w as usize;
                if n >= t.all.len() {
                    return false;
                }
                t.all.remove(n);
                if n as i32 == t.chosen { t.chosen = -1 } else if (n as i32) < t.chosen { t.chosen -= 1 }
                true
            }).unwrap_or(false);
            place_tabs(window);
            return done.into();
        }
        0x1309 => {
            with_tabs(window, |t| {
                t.all.clear();
                t.chosen = -1;
            });
            place_tabs(window);
            return 1;
        }
        0x130a => {
            let place = with_tabs(window, |t| t.all.get(w as usize).map(|t| t.place)).flatten();
            if let Some(place) = place {
                put(l as *mut Place, place);
            }
            return place.is_some().into();
        }
        0x130b | 0x132f => return with_tabs(window, |t| t.chosen.into()).unwrap_or(-1),
        0x130c => {
            let old = with_tabs(window, |t| mem::replace(&mut t.chosen, if (w as usize) < t.all.len() { w as i32 } else { -1 })).unwrap_or(-1);
            place_tabs(window);
            return old as Long;
        }
        0x1330 => {
            choose_tab(window, w as i32);
            return 0;
        }
        0x130d => {
            let at = get(l as *const Point);
            let n = with_tabs(window, |t| t.all.iter().position(|t| t.place.holds(at.0, at.1))).flatten();
            // TCHT_NOWHERE 1, ONITEM 6
            put((l as *mut u32).wrapping_add(2), if n.is_some() { 6 } else { 1 });
            return n.map_or(-1, |n| n as Long);
        }
        // Each keeps eight bytes of the program's, no more.
        0x130e => return Long::from(w <= 8),
        0x1328 => {
            let height = with_tabs(window, |t| t.height).unwrap_or(0);
            let place = get(l as *const Place);
            let way = if w != 0 { -1 } else { 1 };
            let (top, bottom) = if window::style(window) & 2 != 0 { (4, height + 3) } else { (height + 3, 4) };
            put(l as *mut Place, Place::new(place.left + 4 * way, place.top + top * way, place.right - 4 * way, place.bottom - bottom * way));
            return 0;
        }
        0x1329 => {
            let old = with_tabs(window, |t| mem::replace(&mut t.size, unpair(l))).unwrap_or((0, 0));
            place_tabs(window);
            return pair(old.0, old.1);
        }
        0x132a => {
            with_tabs(window, |t| t.all.iter_mut().for_each(|t| t.image = match t.image { i if i == w as i32 => -1, i if i > w as i32 => i - 1, i => i }));
            common::list_remove(with_tabs(window, |t| t.images).unwrap_or(0), w as i32);
            place_tabs(window);
            return 0;
        }
        0x132b => {
            with_tabs(window, |t| t.padding = unpair(l));
            place_tabs(window);
            return 0;
        }
        0x132c => return with_tabs(window, |t| if t.size.1 > 0 { t.height / t.size.1 } else { t.height / (t.all.first().map_or(1, |t| t.place.height())).max(1) }.into()).unwrap_or(0),
        0x132d => return with_tabs(window, |t| t.tips as Long).unwrap_or(0),
        0x132e => {
            with_tabs(window, |t| t.tips = w);
            return 0;
        }
        0x1331 => {
            let old = with_tabs(window, |t| mem::replace(&mut t.least, (l as i32).max(0))).unwrap_or(0);
            place_tabs(window);
            return old as Long;
        }
        _ => {}
    }
    window::default_w(window, what, w, l)
}

// A thumb on a line.

struct Slider {
    from: i32,
    to: i32,
    at: i32,
    /// The lighter part of the line.
    part: (i32, i32),
    line: i32,
    page: Option<i32>,
    every: i32,
    marks: Vec<i32>,
    thumb: i32,
    beside: [Word; 2],
    tips: Word,
    pressed: bool,
}
impl Slider {
    fn page(&self) -> i32 {
        self.page.unwrap_or(((self.to - self.from) / 5).max(1))
    }
    fn set(&mut self, at: i64) {
        self.at = at.clamp(self.from.into(), self.to.max(self.from).into()) as i32;
    }
}
fn with_slider<R>(window: Word, f: impl FnOnce(&mut Slider) -> R) -> Option<R> {
    state::<Slider, R>(window, f)
}
fn slider_places(window: Word) -> Option<(Place, Place)> {
    let size = window::client_size(window);
    let style = window::style(window);
    let down = style & 2 != 0;
    let (long, wide) = if down { (size.1, size.0) } else { size };
    with_slider(window, |s| {
        let tall = s.thumb;
        let room = (long - 2 * 8 - 11).max(1);
        let x = 8 + (i64::from(room) * (i64::from(s.at) - i64::from(s.from)) / (i64::from(s.to) - i64::from(s.from)).max(1)) as i32;
        // TBS_BOTH, TBS_TOP
        let y = if style & 8 != 0 { (wide - tall) / 2 } else if style & 4 != 0 { (wide - tall - 2).min(12) } else { 2 };
        let (line, thumb) = (Place::new(8, y + tall / 2 - 2, long - 8, y + tall / 2 + 2), Place::sized(x, y, 11, tall));
        let turned = |p: Place| if down { Place::new(p.top, p.left, p.bottom, p.right) } else { p };
        (turned(line), turned(thumb))
    })
}
fn mark_place(window: Word, value: i32) -> i32 {
    let size = window::client_size(window);
    let long = if window::style(window) & 2 != 0 { size.1 } else { size.0 };
    with_slider(window, |s| 13 + (i64::from((long - 27).max(1)) * (i64::from(value) - i64::from(s.from)) / (i64::from(s.to) - i64::from(s.from)).max(1)) as i32).unwrap_or(0)
}
fn slider_marks(window: Word) -> Vec<i32> {
    let style = window::style(window);
    with_slider(window, |s| {
        // TBS_NOTICKS, TBS_AUTOTICKS
        if style & 0x10 != 0 {
            return Vec::new();
        }
        let mut all = Vec::from([s.from]);
        if style & 1 != 0 && s.every > 0 && (i64::from(s.to) - i64::from(s.from)) / i64::from(s.every) < 1000 {
            let mut at = i64::from(s.from) + i64::from(s.every);
            while at < s.to.into() {
                all.push(at as i32);
                at += i64::from(s.every);
            }
        } else {
            all.extend(s.marks.iter().copied().filter(|m| (s.from + 1..s.to).contains(m)));
        }
        all.push(s.to);
        all
    }).unwrap_or_default()
}
fn draw_slider(window: Word, dc: Word, all: Place) {
    gdi::fill_dressed(dc, all, 0xf0f0f0);
    let Some((line, thumb)) = slider_places(window) else { return };
    let style = window::style(window);
    let down = style & 2 != 0;
    let off = style & ws::DISABLED != 0;
    gdi::fill_dressed(dc, line, 0xc8c8c8);
    gdi::fill_dressed(dc, line.grown(-1, -1), 0xe7eaea);
    if style & 0x20 != 0 && let Some(part) = with_slider(window, |s| s.part).filter(|p| p.1 > p.0) {
        let (from, to) = (mark_place(window, part.0), mark_place(window, part.1));
        gdi::fill_dressed(dc, if down { Place { top: from, bottom: to, ..line } } else { Place { left: from, right: to, ..line } }, 0x0078d7);
    }
    for value in slider_marks(window) {
        let at = mark_place(window, value);
        if style & 0xc != 4 {
            gdi::fill_dressed(dc, if down { Place::sized(thumb.right + 2, at, 4, 1) } else { Place::sized(at, thumb.bottom + 2, 1, 4) }, 0xa0a0a0);
        }
        if style & 0xc != 0 {
            gdi::fill_dressed(dc, if down { Place::sized(thumb.left - 6, at, 4, 1) } else { Place::sized(at, thumb.top - 6, 1, 4) }, 0xa0a0a0);
        }
    }
    // TBS_NOTHUMB
    if style & 0x80 == 0 {
        let pressed = with_slider(window, |s| s.pressed) == Some(true);
        gdi::fill_dressed(dc, thumb, if off { 0xcccccc } else if pressed { 0x005499 } else { 0x0078d7 });
    }
    if focused() == window {
        gdi::dotted_frame(dc, all);
    }
}
/// WM_HSCROLL or WM_VSCROLL to the parent; TB_*
fn slid(window: Word, code: u32) {
    window::invalidate(window, None, false);
    let at = with_slider(window, |s| s.at).unwrap_or(0);
    let what = if window::style(window) & 2 != 0 { wm::VSCROLL } else { wm::HSCROLL };
    send(window::get_ancestor(window, 1), what, Word::from(code | if matches!(code, 4 | 5) { (at as u32) << 16 } else { 0 }), window as Long);
}
extern "win64" fn slider(window: Word, what: u32, w: Word, l: Long) -> Long {
    let changed = |f: &mut dyn FnMut(&mut Slider) -> Long| {
        let old = with_slider(window, |s| f(s)).unwrap_or(0);
        window::invalidate(window, None, false);
        old
    };
    let read = |f: &dyn Fn(&Slider) -> Long| with_slider(window, |s| f(s)).unwrap_or(0);
    let down = window::style(window) & 2 != 0;
    match what {
        wm::NCCREATE => {
            window::with(window, |v| v.state = Some(Box::new(Slider { from: 0, to: 100, at: 0, part: (0, 0), line: 1, page: None, every: 1, marks: Vec::new(), thumb: 21, beside: [0; 2], tips: 0, pressed: false })));
        }
        wm::ERASEBKGND => return 1,
        wm::PAINT | wm::PRINTCLIENT => return painted(window, w, |dc, all| draw_slider(window, dc, all)),
        wm::GETDLGCODE => return 1,
        wm::SETFOCUS | wm::KILLFOCUS | wm::ENABLE | wm::SIZE => {
            window::invalidate(window, None, false);
            return 0;
        }
        wm::KEYDOWN => {
            let (code, by) = match w as u16 {
                vk::LEFT | vk::UP => (0, read(&|s| -Long::from(s.line))),
                vk::RIGHT | vk::DOWN => (1, read(&|s| s.line.into())),
                vk::PRIOR => (2, read(&|s| -Long::from(s.page()))),
                vk::NEXT => (3, read(&|s| s.page().into())),
                vk::HOME => (6, Long::from(i32::MIN)),
                vk::END => (7, Long::from(i32::MAX)),
                _ => return 0,
            };
            with_slider(window, |s| s.set(i64::from(s.at) + i64::from(by)));
            slid(window, code);
            return 0;
        }
        wm::KEYUP => {
            if matches!(w as u16, vk::LEFT | vk::UP | vk::RIGHT | vk::DOWN | vk::PRIOR | vk::NEXT | vk::HOME | vk::END) {
                slid(window, 8);
            }
            return 0;
        }
        wm::MOUSEWHEEL => {
            let by = i64::from((w >> 16) as i16) / 120;
            with_slider(window, |s| s.set(i64::from(s.at) + by * i64::from(s.line)));
            slid(window, 4);
            return 0;
        }
        wm::LBUTTONDOWN | wm::LBUTTONDBLCLK => {
            message::focus(window);
            let at = unpair(l);
            let Some((_, thumb)) = slider_places(window) else { return 0 };
            let along = |p: Point| if down { p.1 } else { p.0 };
            if !thumb.holds(at.0, at.1) {
                let before = along(at) < if down { thumb.top } else { thumb.left };
                with_slider(window, |s| s.set(i64::from(s.at) + i64::from(if before { -s.page() } else { s.page() })));
                slid(window, if before { 2 } else { 3 });
                slid(window, 8);
                return 0;
            }
            let off = along(at) - if down { thumb.top } else { thumb.left };
            let size = window::client_size(window);
            let room = (if down { size.1 } else { size.0 } - 27).max(1);
            changed(&mut |s| {
                s.pressed = true;
                0
            });
            message::set_capture(window);
            message::modal(|m| {
                if message::captured() != window || m.what == wm::LBUTTONUP {
                    return false;
                }
                if m.what == wm::MOUSEMOVE {
                    let x = along(window::screen_to_client(window, m.at)) - off - 8;
                    let moved = with_slider(window, |s| {
                        let old = s.at;
                        let long = i64::from(s.to) - i64::from(s.from);
                        s.set(i64::from(s.from) + (i64::from(x) * long + i64::from(room) / 2).div_euclid(room.into()));
                        s.at != old
                    });
                    if moved == Some(true) {
                        slid(window, 5);
                    }
                }
                true
            });
            if message::captured() == window {
                message::release_capture();
            }
            with_slider(window, |s| s.pressed = false);
            slid(window, 4);
            slid(window, 8);
            return 0;
        }
        0x400 => return read(&|s| s.at.into()),
        0x401 => return read(&|s| s.from.into()),
        0x402 => return read(&|s| s.to.into()),
        0x403 => return slider_marks(window).get(w as usize + 1).filter(|_| (w as usize) + 2 < slider_marks(window).len()).map_or(-1, |&m| m.into()),
        0x404 => return changed(&mut |s| {
            let fine = (s.from..=s.to).contains(&(l as i32));
            if fine {
                s.marks.push(l as i32);
                s.marks.sort_unstable();
                s.marks.dedup();
            }
            fine.into()
        }),
        0x405 => {
            changed(&mut |s| {
                s.set(i64::from(l as i32));
                0
            });
            return 0;
        }
        0x406..=0x408 => return changed(&mut |s| {
            match what {
                0x406 => (s.from, s.to) = (i32::from(l as i16), i32::from((l >> 16) as i16)),
                0x407 => s.from = l as i32,
                _ => s.to = l as i32,
            }
            s.set(s.at.into());
            0
        }),
        0x409 => return changed(&mut |s| {
            s.marks.clear();
            0
        }),
        0x40a..=0x40c => return changed(&mut |s| {
            match what {
                0x40a => s.part = (i32::from(l as i16), i32::from((l >> 16) as i16)),
                0x40b => s.part.0 = l as i32,
                _ => s.part.1 = l as i32,
            }
            0
        }),
        0x40f => return slider_marks(window).get(w as usize + 1).map_or(-1, |&m| mark_place(window, m).into()),
        0x410 => return slider_marks(window).len() as Long,
        0x411 => return read(&|s| s.part.0.into()),
        0x412 => return read(&|s| s.part.1.into()),
        0x413 => return changed(&mut |s| {
            s.part = (s.from, s.from);
            0
        }),
        0x414 => return changed(&mut |s| {
            s.every = w as i32;
            0
        }),
        0x415 => return changed(&mut |s| {
            let old = s.page();
            s.page = Some(l as i32).filter(|&p| p >= 0);
            old.into()
        }),
        0x416 => return read(&|s| s.page().into()),
        0x417 => return changed(&mut |s| mem::replace(&mut s.line, l as i32).into()),
        0x418 => return read(&|s| s.line.into()),
        0x419 | 0x41a => {
            if let Some((line, thumb)) = slider_places(window) {
                put(l as *mut Place, if what == 0x419 { thumb } else { line });
            }
            return 0;
        }
        0x41b => return changed(&mut |s| {
            // TBS_FIXEDLENGTH or not, it is as long as the program says.
            s.thumb = (w as i32).clamp(6, 200);
            0
        }),
        0x41c => return read(&|s| s.thumb.into()),
        0x41d => return changed(&mut |s| {
            s.tips = w;
            0
        }),
        0x41e => return read(&|s| s.tips as Long),
        // The windows at its beginning and its end
        0x420 => {
            let first = w != 0;
            let old = with_slider(window, |s| mem::replace(&mut s.beside[usize::from(!first)], l as Word)).unwrap_or(0);
            let (own, size) = (window::place_of(window), window::place_of(l as Word));
            let parent = window::get_ancestor(window, 1);
            let at = window::screen_to_client(parent, (own.left, own.top));
            let (x, y) = if down {
                (at.0 + (own.width() - size.width()) / 2, if first { at.1 - size.height() } else { at.1 + own.height() })
            } else {
                (if first { at.0 - size.width() } else { at.0 + own.width() }, at.1 + (own.height() - size.height()) / 2)
            };
            window::set_place(l as Word, 0, x, y, 0, 0, window::NOSIZE | window::NOZORDER | window::NOACTIVATE);
            return old as Long;
        }
        0x421 => return read(&|s| s.beside[usize::from(w == 0)] as Long),
        _ => {}
    }
    window::default_w(window, what, w, l)
}

// Two arrows beside a number.

struct Arrows {
    /// From the lower arrow's end to the upper one's.
    from: i32,
    to: i32,
    at: i32,
    buddy: Word,
    base: u32,
    /// After so many seconds by so much.
    steps: Vec<(u32, u32)>,
    pressed: Option<bool>,
    since: u64,
}
fn with_arrows<R>(window: Word, f: impl FnOnce(&mut Arrows) -> R) -> Option<R> {
    state::<Arrows, R>(window, f)
}
const AGAIN: Word = 1;
fn is_list(window: Word) -> bool {
    window::with(window, |w| w.class).is_some_and(|n| window::all().classes.get(n).is_some_and(|c| c.name.eq_ignore_ascii_case("ListBox")))
}
/// UDS_SETBUDDYINT: the number stands in the field beside.
fn write_number(window: Word) {
    let style = window::style(window);
    let Some((buddy, at, base)) = with_arrows(window, |a| (a.buddy, a.at, a.base)) else { return };
    if style & 2 == 0 || buddy == 0 {
        return;
    }
    if is_list(buddy) {
        send(buddy, 0x186, at as Word, 0);
        return;
    }
    let digits = format!("{}", at.unsigned_abs());
    let text = if base == 16 {
        format!("0x{at:04X}")
    } else {
        // UDS_NOTHOUSANDS
        let mut text = String::from(if at < 0 { "-" } else { "" });
        for (n, digit) in digits.chars().enumerate() {
            if n > 0 && (digits.len() - n).is_multiple_of(3) && style & 0x80 == 0 {
                text.push(',');
            }
            text.push(digit);
        }
        text
    };
    let new: Vec<u16> = text.encode_utf16().chain([0]).collect();
    if window::with(buddy, |b| b.text.clone()).is_none_or(|old| old != new[..new.len() - 1]) {
        send(buddy, wm::SETTEXT, 0, new.as_ptr() as Long);
    }
}
fn read_number(window: Word) -> Option<i32> {
    let (buddy, at, base) = with_arrows(window, |a| (a.buddy, a.at, a.base))?;
    if window::style(window) & 2 == 0 || buddy == 0 {
        return Some(at);
    }
    let new = if is_list(buddy) {
        send(buddy, 0x188, 0, 0) as i32
    } else {
        let text = String::from_utf16_lossy(&window::with(buddy, |b| b.text.clone())?);
        let text = text.trim().replace(',', "");
        if base == 16 { i32::from_str_radix(text.trim_start_matches("0x"), 16) } else { text.parse() }.ok()?
    };
    with_arrows(window, |a| {
        a.at = new.clamp(a.from.min(a.to), a.from.max(a.to));
        // What it cannot be is not what it is.
        (a.at == new).then_some(new)
    })?
}
fn step(window: Word, up: bool) {
    let now = wolfos::ticks();
    read_number(window);
    let Some((at, by, (from, to))) = with_arrows(window, |a| {
        let seconds = (now - a.since) / 100;
        let by = a.steps.iter().rev().find(|s| u64::from(s.0) <= seconds).map_or(1, |s| s.1 as i32);
        (a.at, if up == (a.to >= a.from) { by } else { -by }, (a.from.min(a.to), a.from.max(a.to)))
    }) else { return };
    /// NMUPDOWN
    #[repr(C)]
    struct Change(Head, i32, i32);
    // UDN_DELTAPOS: the program may change it or forbid it.
    let mut change = Change(head(window, -722), at, by);
    if tell(window, &mut change) != 0 {
        return;
    }
    let new = i64::from(change.1) + i64::from(change.2);
    let (low, high) = (i64::from(from), i64::from(to));
    // UDS_WRAP
    let new = if window::style(window) & 1 != 0 { if new > high { low } else if new < low { high } else { new } } else { new.clamp(low, high) } as i32;
    with_arrows(window, |a| a.at = new);
    write_number(window);
    say_number(window, 4);
}
fn say_number(window: Word, code: u32) {
    let at = with_arrows(window, |a| a.at).unwrap_or(0);
    let what = if window::style(window) & 0x40 != 0 { wm::HSCROLL } else { wm::VSCROLL };
    send(window::get_ancestor(window, 1), what, Word::from(code | (at as u32) << 16), window as Long);
}
fn set_buddy(window: Word, buddy: Word) -> Word {
    let old = with_arrows(window, |a| mem::replace(&mut a.buddy, buddy)).unwrap_or(0);
    let style = window::style(window);
    if old != 0 && old != buddy {
        remove_before(old, buddy_keys as *const () as Word, window);
    }
    if buddy == 0 || window::is_window(buddy) == 0 {
        return old;
    }
    // UDS_ARROWKEYS
    if style & 0x20 != 0 {
        put_before(buddy, buddy_keys as *const () as Word, window, window);
    }
    // UDS_ALIGNRIGHT, UDS_ALIGNLEFT: in the field's own place
    if style & 0xc != 0 {
        let parent = window::get_ancestor(window, 1);
        let field = window::place_of(buddy);
        let at = window::screen_to_client(parent, (field.left, field.top));
        let wide = 17.min(field.width() / 2);
        let (x, own) = if style & 4 != 0 { (at.0, at.0 + field.width() - wide) } else { (at.0 + wide, at.0) };
        window::set_place(buddy, 0, x, at.1, field.width() - wide, field.height(), window::NOZORDER | window::NOACTIVATE);
        window::set_place(window, 0, own, at.1, wide, field.height(), window::NOZORDER | window::NOACTIVATE);
    }
    old
}
extern "win64" fn buddy_keys(window: Word, what: u32, w: Word, l: Long, _id: Word, arrows: Word) -> Long {
    if what == wm::KEYDOWN && matches!(w as u16, vk::UP | vk::DOWN) && window::style(window) & ws::DISABLED == 0 {
        with_arrows(arrows, |a| if l >> 30 & 1 == 0 { a.since = wolfos::ticks() });
        step(arrows, w as u16 == vk::UP);
        return 0;
    }
    if what == wm::MOUSEWHEEL {
        with_arrows(arrows, |a| a.since = wolfos::ticks());
        step(arrows, (w >> 16) as i16 > 0);
        return 0;
    }
    go_on(window, what, w, l)
}
/// Whether a place is on the arrow that goes up.
fn on_upper(window: Word, at: Point) -> bool {
    let size = window::client_size(window);
    if window::style(window) & 0x40 != 0 { at.0 >= size.0 / 2 } else { at.1 < size.1 / 2 }
}
extern "win64" fn arrows(window: Word, what: u32, w: Word, l: Long) -> Long {
    let style = window::style(window);
    match what {
        wm::NCCREATE => {
            window::with(window, |v| v.state = Some(Box::new(Arrows { from: 100, to: 0, at: 0, buddy: 0, base: 10, steps: Vec::from([(0, 1), (2, 5), (5, 20)]), pressed: None, since: 0 })));
        }
        wm::CREATE => {
            // UDS_AUTOBUDDY: what was made before it
            if style & 0x10 != 0 {
                let parent = window::get_ancestor(window, 1);
                let before = window::with(parent, |p| p.children.iter().position(|&c| c == window).and_then(|n| n.checked_sub(1)).and_then(|n| p.children.get(n).copied())).flatten().unwrap_or(0);
                set_buddy(window, before);
            }
            return 0;
        }
        wm::DESTROY => {
            set_buddy(window, 0);
        }
        wm::ERASEBKGND => return 1,
        wm::PAINT | wm::PRINTCLIENT => {
            let pressed = with_arrows(window, |a| a.pressed).flatten();
            return painted(window, w, |dc, all| {
                let across = style & 0x40 != 0;
                for up in [true, false] {
                    let place = if across { let half = all.right / 2; if up { Place { left: half, ..all } } else { Place { right: half, ..all } } } else { let half = all.bottom / 2; if up { Place { bottom: half, ..all } } else { Place { top: half, ..all } } };
                    gdi::fill_dressed(dc, place, 0xadadad);
                    gdi::fill_dressed(dc, place.grown(-1, -1), if pressed == Some(up) { 0xcce4f7 } else { 0xe1e1e1 });
                    scroll::arrow(dc, place, match (across, up) { (false, true) => 0, (false, false) => 1, (true, false) => 2, _ => 3 }, if style & ws::DISABLED != 0 { 0xa0a0a0 } else { 0x404040 });
                }
            });
        }
        wm::LBUTTONDOWN | wm::LBUTTONDBLCLK => {
            let up = on_upper(window, unpair(l));
            let buddy = with_arrows(window, |a| {
                (a.pressed, a.since) = (Some(up), wolfos::ticks());
                a.buddy
            }).unwrap_or(0);
            if buddy != 0 && !is_list(buddy) {
                message::focus(buddy);
            }
            message::set_capture(window);
            message::set_timer(window, AGAIN, 400, 0);
            window::invalidate(window, None, false);
            step(window, up);
            return 0;
        }
        wm::TIMER if w == AGAIN => {
            message::set_timer(window, AGAIN, 60, 0);
            if let Some(up) = with_arrows(window, |a| a.pressed).flatten() {
                step(window, up);
            }
            return 0;
        }
        wm::LBUTTONUP | wm::CAPTURECHANGED => {
            message::kill_timer(window, AGAIN);
            if with_arrows(window, |a| a.pressed.take()).flatten().is_some() {
                if what == wm::LBUTTONUP {
                    message::release_capture();
                }
                window::invalidate(window, None, false);
                say_number(window, 8);
            }
            return 0;
        }
        wm::ENABLE => {
            window::invalidate(window, None, false);
            return 0;
        }
        0x465 | 0x46f => {
            // UDM_SETRANGE: the upper one is in the low half.
            let (from, to) = if what == 0x465 { (i32::from((l >> 16) as i16), i32::from(l as i16)) } else { (w as i32, l as i32) };
            with_arrows(window, |a| (a.from, a.to) = (from, to));
            return 0;
        }
        0x466 => return with_arrows(window, |a| pair(a.to, a.from)).unwrap_or(0),
        0x470 => {
            let (from, to) = with_arrows(window, |a| (a.from, a.to)).unwrap_or((0, 0));
            maybe(w as *mut i32, from);
            maybe(l as *mut i32, to);
            return 0;
        }
        0x467 | 0x471 => {
            let new = if what == 0x467 { i32::from(l as i16) } else { l as i32 };
            let old = with_arrows(window, |a| mem::replace(&mut a.at, new.clamp(a.from.min(a.to), a.from.max(a.to)))).unwrap_or(0);
            write_number(window);
            return old as Long;
        }
        0x468 => {
            let now = read_number(window);
            let at = with_arrows(window, |a| a.at).unwrap_or(0);
            return (at & 0xffff) as Long | Long::from(now.is_none()) << 16;
        }
        0x472 => {
            let now = read_number(window);
            maybe(l as *mut u32, now.is_none().into());
            return with_arrows(window, |a| a.at.into()).unwrap_or(0);
        }
        0x469 => return set_buddy(window, w) as Long,
        0x46a => return with_arrows(window, |a| a.buddy as Long).unwrap_or(0),
        0x46b => {
            if w == 0 {
                return 0;
            }
            let from = l as *const (u32, u32);
            let steps = (0..(w as usize).min(64)).map(|n| get(from.wrapping_add(n))).collect();
            with_arrows(window, |a| a.steps = steps);
            return 1;
        }
        0x46c => {
            let steps = with_arrows(window, |a| a.steps.clone()).unwrap_or_default();
            let to = l as *mut (u32, u32);
            steps.iter().take(w as usize).enumerate().for_each(|(n, s)| put(to.wrapping_add(n), *s));
            return steps.len() as Long;
        }
        0x46d => {
            if !matches!(w, 10 | 16) {
                return 0;
            }
            let old = with_arrows(window, |a| mem::replace(&mut a.base, w as u32)).unwrap_or(0);
            write_number(window);
            return old as Long;
        }
        0x46e => return with_arrows(window, |a| a.base as Long).unwrap_or(0),
        _ => {}
    }
    window::default_w(window, what, w, l)
}
pub extern "win64" fn arrows_create(style: u32, x: i32, y: i32, width: i32, height: i32, parent: Word, id: u32, instance: Word, buddy: Word, upper: i32, lower: i32, at: i32) -> Word {
    let window = window::make(New { ex: 0, class: "msctls_updown32", text: &[], style, place: (x, y, width, height), parent, menu: id.into(), instance, with: 0 });
    if window != 0 {
        set_buddy(window, buddy);
        send(window, 0x46f, lower as Word, upper.into());
        send(window, 0x471, 0, at.into());
    }
    window
}

// Procedures before a window's own.

#[derive(Default)]
struct Before {
    /// The window's own, which is called last.
    own: Option<Proc>,
    /// Procedure, number, data; the last one is called first.
    all: Vec<(Word, Word, Word)>,
    /// How many of them are left to call, for each message being answered.
    left: Vec<usize>,
}
static BEFORE: Global<BTreeMap<Word, Before>> = Global::new(BTreeMap::new());

pub extern "win64" fn put_before(window: Word, call: Word, id: Word, data: Word) -> u32 {
    let Some(now) = window::with(window, |w| w.proc).filter(|_| call != 0) else { return 0 };
    let first = {
        let mut all = BEFORE.get();
        let b = all.entry(window).or_default();
        match b.all.iter_mut().find(|b| (b.0, b.1) == (call, id)) {
            Some(known) => known.2 = data,
            None => b.all.push((call, id, data)),
        }
        let first = b.own.is_none();
        b.own.get_or_insert(now);
        first
    };
    if first {
        window::with(window, |w| w.proc = Proc { at: before as *const () as Word, wide: true });
    }
    1
}
pub extern "win64" fn get_before(window: Word, call: Word, id: Word, data: *mut Word) -> u32 {
    let found = BEFORE.get().get(&window).and_then(|b| b.all.iter().find(|b| (b.0, b.1) == (call, id))).map(|b| b.2);
    maybe(data, found.unwrap_or(0));
    found.is_some().into()
}
pub extern "win64" fn remove_before(window: Word, call: Word, id: Word) -> u32 {
    let (done, own) = {
        let mut all = BEFORE.get();
        let Some(b) = all.get_mut(&window) else { return 0 };
        let Some(n) = b.all.iter().position(|b| (b.0, b.1) == (call, id)) else { return 0 };
        b.all.remove(n);
        // Those being answered now go on with the ones that are left.
        b.left.iter_mut().filter(|l| **l > n).for_each(|l| *l -= 1);
        let own = b.own.filter(|_| b.all.is_empty() && b.left.is_empty());
        if own.is_some() {
            all.remove(&window);
        }
        (1, own)
    };
    give_back(window, own);
    done
}
/// The window's own is called directly again, unless the program put another.
fn give_back(window: Word, own: Option<Proc>) {
    if let Some(own) = own {
        window::with(window, |w| if w.proc.at == before as *const () as Word { w.proc = own });
    }
}
extern "win64" fn before(window: Word, what: u32, w: Word, l: Long) -> Long {
    {
        let mut all = BEFORE.get();
        let Some(b) = all.get_mut(&window) else {
            drop(all);
            return window::default_w(window, what, w, l);
        };
        let count = b.all.len();
        b.left.push(count);
    }
    let answer = go_on(window, what, w, l);
    let own = {
        let mut all = BEFORE.get();
        let Some(b) = all.get_mut(&window) else { return answer };
        b.left.pop();
        let done = b.left.is_empty() && (b.all.is_empty() || what == wm::NCDESTROY);
        let own = b.own.filter(|_| done);
        if done {
            all.remove(&window);
        }
        own
    };
    give_back(window, own);
    answer
}
/// DefSubclassProc
pub extern "win64" fn go_on(window: Word, what: u32, w: Word, l: Long) -> Long {
    let next = {
        let mut all = BEFORE.get();
        let Some(b) = all.get_mut(&window) else { return 0 };
        let own = b.own;
        let Some(left) = b.left.last_mut() else { return 0 };
        match left.checked_sub(1) {
            Some(n) => {
                *left = n;
                b.all.get(n).copied().map(Ok)
            }
            None => own.map(Err),
        }
    };
    let answer = match next {
        Some(Ok((call, id, data))) => {
            // SAFETY: the program said that this is a function of this kind.
            let call: extern "win64" fn(Word, u32, Word, Long, Word, Word) -> Long = unsafe { mem::transmute(call) };
            let answer = call(window, what, w, l, id, data);
            // It may ask for the next one again.
            if let Some(left) = BEFORE.get().get_mut(&window).and_then(|b| b.left.last_mut()) {
                *left += 1;
            }
            answer
        }
        Some(Err(own)) => message::call_as(own, true, window, what, w, l),
        None => 0,
    };
    answer
}
