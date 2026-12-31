//! Scroll bars (ADR-0518): those of windows, and as controls.

use crate::{Long, Word};
use crate::files::error::INVALID_PARAMETER;
use crate::gdi;
use crate::message::{self, send};
use crate::raw::{get, maybe, put};
use crate::thread;
use crate::window::{self, Paint, state, unpair, wm, ws};
use wolfos_winpe::draw::{Place, Point};

/// How wide a bar is, and how long its arrows.
pub const WIDTH: i32 = 17;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bar {
    pub min: i32,
    pub max: i32,
    pub page: u32,
    pub pos: i32,
    pub track: i32,
    /// ESB_*: both arrows 3.
    pub off: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Less,
    PageLess,
    Thumb,
    PageMore,
    More,
}
impl Bar {
    /// The last position there is.
    pub fn last(&self) -> i32 {
        self.max.saturating_sub((self.page as i32 - 1).max(0)).max(self.min)
    }
    fn needed(&self) -> bool {
        self.last() > self.min && self.off != 3
    }
    /// The thumb along a bar of this length: where from, where to.
    fn thumb(&self, length: i32, at: i32) -> Option<(i32, i32)> {
        let (arrow, way) = room(length);
        if !self.needed() || way < 8 {
            return None;
        }
        let range = i64::from(self.max) - i64::from(self.min) + 1;
        let size = if self.page == 0 { WIDTH.min(way) } else { (i64::from(way) * i64::from(self.page) / range) as i32 }.clamp(8, way);
        let free = i64::from(way - size);
        let last = i64::from(self.last()) - i64::from(self.min);
        let from = arrow + (free * (i64::from(at) - i64::from(self.min)).clamp(0, last) / last) as i32;
        Some((from, from + size))
    }
    fn part(&self, length: i32, at: i32) -> Option<Part> {
        let (arrow, _) = room(length);
        if at < arrow {
            return Some(Part::Less);
        }
        if at >= length - arrow {
            return Some(Part::More);
        }
        let (from, to) = self.thumb(length, self.pos)?;
        Some(if at < from { Part::PageLess } else if at < to { Part::Thumb } else { Part::PageMore })
    }
    /// The position when the thumb begins there.
    fn at(&self, length: i32, from: i32) -> i32 {
        let (arrow, way) = room(length);
        let Some((a, b)) = self.thumb(length, self.pos) else { return self.pos };
        let free = i64::from(way - (b - a)).max(1);
        let last = i64::from(self.last()) - i64::from(self.min);
        (i64::from(self.min) + ((i64::from(from - arrow).clamp(0, free) * last * 2 + free) / (2 * free))) as i32
    }
}
/// How long the arrows are, and what is between them.
fn room(length: i32) -> (i32, i32) {
    let arrow = WIDTH.min(length / 2);
    (arrow, length - 2 * arrow)
}

pub fn draw(dc: Word, place: Place, down: bool, bar: &Bar, pressed: Option<Part>) {
    let length = if down { place.height() } else { place.width() };
    let along = |from: i32, to: i32| if down { Place { top: place.top + from, bottom: place.top + to, ..place } } else { Place { left: place.left + from, right: place.left + to, ..place } };
    let (arrow, _) = room(length);
    gdi::fill_dressed(dc, place, 0xf0f0f0);
    let on = bar.needed();
    for (part, at) in [(Part::Less, along(0, arrow)), (Part::More, along(length - arrow, length))] {
        let held = pressed == Some(part) && on;
        if held {
            gdi::fill_dressed(dc, at, 0x606060);
        }
        self::arrow(dc, at, match (down, part) { (true, Part::Less) => 0, (true, _) => 1, (false, Part::Less) => 2, _ => 3 }, if held { 0xff_ffff } else if on { 0x606060 } else { 0xbfbfbf });
    }
    if let Some((from, to)) = bar.thumb(length, if pressed == Some(Part::Thumb) { bar.track } else { bar.pos }) {
        gdi::fill_dressed(dc, along(from, to), if pressed == Some(Part::Thumb) { 0x606060 } else { 0xcdcdcd });
    }
}
/// A small triangle: up, down, left, right.
pub fn arrow(dc: Word, place: Place, way: u32, colour: u32) {
    let (x, y) = ((place.left + place.right) / 2, (place.top + place.bottom) / 2);
    for n in 0..4 {
        let row = match way {
            0 => Place::new(x - n, y - 2 + n, x + n + 1, y - 1 + n),
            1 => Place::new(x - n, y + 1 - n, x + n + 1, y + 2 - n),
            2 => Place::new(x - 2 + n, y - n, x - 1 + n, y + n + 1),
            _ => Place::new(x + 1 - n, y - n, x + 2 - n, y + n + 1),
        };
        gdi::fill_dressed(dc, row, colour);
    }
}

/// Follow the pointer from where it was pressed. `read` and `draw` are the
/// bar's; what happens is told to `to` as `what`.
fn track(holder: Word, to: Word, what: u32, control: Word, length: i32, at: impl Fn(Point) -> (i32, bool), first: Point, read: impl Fn() -> Bar, write: impl Fn(Bar), draw: impl Fn(Option<Part>)) {
    let bar = read();
    let (start, _) = at(first);
    let Some(part) = bar.part(length, start).filter(|_| bar.needed()) else { return };
    let tell = |code: u16, pos: i32| {
        send(to, what, Word::from(code) | Word::from(pos as u16) << 16, control as Long);
    };
    let grip = bar.thumb(length, bar.pos).map_or(0, |t| start - t.0);
    write(Bar { track: bar.pos, ..bar });
    let step = |part: Part| match part {
        Part::Less => tell(0, 0),
        Part::More => tell(1, 0),
        Part::PageLess => tell(2, 0),
        Part::PageMore => tell(3, 0),
        Part::Thumb => {}
    };
    message::set_capture(holder);
    // Of our own, so that it cannot be one of the program's.
    const AGAIN: Word = 0xfff7_0001;
    message::set_timer(holder, AGAIN, if part == Part::Thumb { 1000 } else { 350 }, 0);
    draw(Some(part));
    step(part);
    let mut on = true;
    loop {
        let m = message::next_message(0, 0, 0);
        match m.what {
            wm::QUIT => {
                message::post_quit(m.w as u32);
                break;
            }
            wm::TIMER if m.w == AGAIN => {
                message::set_timer(holder, AGAIN, 60, 0);
                // It stops where the pointer is.
                if on && part != Part::Thumb && read().part(length, at(m.at).0) == Some(part) {
                    step(part);
                    draw(Some(part));
                }
            }
            wm::MOUSEMOVE | wm::LBUTTONUP => {
                let (along, near) = at(m.at);
                on = near;
                if part == Part::Thumb {
                    let bar = read();
                    let pos = if near { bar.at(length, along - grip) } else { bar.pos };
                    if pos != bar.track {
                        write(Bar { track: pos, ..bar });
                        tell(5, pos);
                    }
                }
                if m.what == wm::LBUTTONUP {
                    break;
                }
                draw(on.then_some(part));
            }
            wm::KEYDOWN..=wm::SYSCHAR => {}
            _ => message::dispatch_own(&m),
        }
        if message::captured() != holder {
            break;
        }
    }
    message::kill_timer(holder, AGAIN);
    if part == Part::Thumb {
        tell(4, read().track);
    }
    tell(8, 0);
    if message::captured() == holder {
        message::release_capture();
    }
    draw(None);
}

/// The person pressed on a bar of a window's own.
pub fn track_window(window: Word, down: bool, first: Point) {
    let Some(place) = window::edges(window).and_then(|e| e.bars[usize::from(down)]) else { return };
    let n = usize::from(down);
    let at = move |p: Point| {
        let corner = window::place_of(window);
        let inside = (p.0 - corner.left, p.1 - corner.top);
        (if down { inside.1 - place.top } else { inside.0 - place.left }, place.grown(150, 150).holds(inside.0, inside.1))
    };
    let read = || window::with(window, |w| w.scrolls[n]).unwrap_or_default();
    let write = |bar: Bar| {
        window::with(window, |w| w.scrolls[n].track = bar.track);
    };
    let show = |part: Option<Part>| {
        let dc = window::get_window_dc(window);
        draw(dc, place, down, &read(), part);
        window::release_dc(window, dc);
    };
    let length = if down { place.height() } else { place.width() };
    track(window, window, if down { wm::VSCROLL } else { wm::HSCROLL }, 0, length, at, first, read, write, show);
}

// SetScrollInfo and the older ones.

/// SB_CTL is a control: what it keeps; else one of a window's.
fn bar(window: Word, which: u32) -> Option<Bar> {
    if which == 2 { state::<Control, _>(window, |c| c.bar) } else { window::with(window, |w| w.scrolls.get(which as usize).copied())? }
}
fn set_bar(window: Word, which: u32, new: Bar, redraw: bool, hide: bool) {
    if which == 2 {
        state::<Control, _>(window, |c| c.bar = new);
        if redraw {
            window::invalidate(window, None, false);
        }
        return;
    }
    if which > 1 {
        return;
    }
    let bit = if which == 1 { ws::VSCROLL } else { ws::HSCROLL };
    let shown = window::with(window, |w| {
        w.scrolls[which as usize] = new;
        w.style & bit != 0
    }).unwrap_or(false);
    // Nothing to scroll: the bar goes, unless it is only to be grey.
    if hide && shown != (new.last() > new.min) {
        show(window, which, !shown);
    } else if redraw && shown && window::is_visible(window) != 0
        && let Some(place) = window::edges(window).and_then(|e| e.bars[which as usize])
    {
        let dc = window::get_window_dc(window);
        draw(dc, place, which == 1, &new, None);
        window::release_dc(window, dc);
    }
}
fn show(window: Word, which: u32, on: bool) {
    let bits = match which {
        0 => ws::HSCROLL,
        1 => ws::VSCROLL,
        2 => {
            window::show_window_as(window, if on { 5 } else { 0 });
            return;
        }
        _ => ws::HSCROLL | ws::VSCROLL,
    };
    let changed = window::with(window, |w| {
        let new = if on { w.style | bits } else { w.style & !bits };
        core::mem::replace(&mut w.style, new) != new
    });
    if changed == Some(true) {
        window::set_place(window, 0, 0, 0, 0, 0, window::NOMOVE | window::NOSIZE | window::NOZORDER | window::NOACTIVATE | window::FRAMECHANGED);
    }
}
pub extern "win64" fn show_scroll(window: Word, which: u32, on: u32) -> u32 {
    show(window, which, on != 0);
    1
}
pub extern "win64" fn enable_scroll(window: Word, which: u32, off: u32) -> u32 {
    for n in if which == 3 { 0..2 } else { which..which + 1 } {
        if let Some(bar) = bar(window, n) {
            set_bar(window, n, Bar { off, ..bar }, true, false);
        }
    }
    1
}
/// SCROLLINFO: size, mask, min, max, page, pos, track.
pub fn info(window: Word, which: u32, from: *const i32, redraw: bool) -> i32 {
    let Some(old) = bar(window, which) else { return 0 };
    let mask = get(from.wrapping_add(1));
    let mut new = old;
    if mask & 1 != 0 {
        (new.min, new.max) = (get(from.wrapping_add(2)), get(from.wrapping_add(3)));
    }
    if mask & 2 != 0 {
        new.page = get(from.wrapping_add(4)) as u32;
    }
    if mask & 4 != 0 {
        new.pos = get(from.wrapping_add(5));
    }
    new.max = new.max.max(new.min);
    new.page = new.page.min((i64::from(new.max) - i64::from(new.min) + 1) as u32);
    new.pos = new.pos.clamp(new.min, new.last());
    // SIF_DISABLENOSCROLL
    if mask & 8 != 0 {
        new.off = if new.last() > new.min { 0 } else { 3 };
    }
    set_bar(window, which, new, redraw, mask & 8 == 0 && mask & 3 != 0);
    new.pos
}
pub extern "win64" fn set_info(window: Word, which: u32, from: *const i32, redraw: u32) -> i32 {
    info(window, which, from, redraw != 0)
}
pub extern "win64" fn get_info(window: Word, which: u32, to: *mut i32) -> u32 {
    let Some(bar) = bar(window, which) else {
        thread::set_error(INVALID_PARAMETER);
        return 0;
    };
    let mask = get(to.wrapping_add(1));
    if mask & 1 != 0 {
        put(to.wrapping_add(2), bar.min);
        put(to.wrapping_add(3), bar.max);
    }
    if mask & 2 != 0 {
        put(to.wrapping_add(4), bar.page as i32);
    }
    if mask & 4 != 0 {
        put(to.wrapping_add(5), bar.pos);
    }
    if mask & 0x10 != 0 {
        put(to.wrapping_add(6), bar.track);
    }
    1
}
pub extern "win64" fn set_pos(window: Word, which: u32, pos: i32, redraw: u32) -> i32 {
    let old = bar(window, which).map_or(0, |b| b.pos);
    info(window, which, [28, 4, 0, 0, 0, pos, 0].as_ptr(), redraw != 0);
    old
}
pub extern "win64" fn get_pos(window: Word, which: u32) -> i32 {
    bar(window, which).map_or(0, |b| b.pos)
}
pub extern "win64" fn set_range(window: Word, which: u32, min: i32, max: i32, redraw: u32) -> u32 {
    info(window, which, [28, 1, min, max, 0, 0, 0].as_ptr(), redraw != 0);
    1
}
pub extern "win64" fn get_range(window: Word, which: u32, min: *mut i32, max: *mut i32) -> u32 {
    let Some(bar) = bar(window, which) else { return 0 };
    maybe(min, bar.min);
    maybe(max, bar.max);
    1
}

/// The control.
struct Control {
    bar: Bar,
    pressed: Option<Part>,
}
pub extern "win64" fn proc(window: Word, what: u32, w: Word, l: Long) -> Long {
    let down = window::style(window) & 1 != 0;
    match what {
        wm::NCCREATE => {
            window::with(window, |w| w.state = Some(alloc::boxed::Box::new(Control { bar: Bar { max: 100, ..Bar::default() }, pressed: None })));
        }
        wm::PAINT => {
            let mut paint = Paint::default();
            let dc = window::begin_paint(window, &mut paint);
            let size = window::client_size(window);
            // SBS_SIZEBOX, SBS_SIZEGRIP: windows are sized at WolfOS' own edge.
            if window::style(window) & 0x18 != 0 {
                gdi::fill_dressed(dc, Place::new(0, 0, size.0, size.1), 0xf0f0f0);
            } else if let Some((bar, pressed)) = state::<Control, _>(window, |c| (c.bar, c.pressed)) {
                draw(dc, Place::new(0, 0, size.0, size.1), down, &bar, pressed);
            }
            window::end_paint(window, &paint);
            return 0;
        }
        wm::ERASEBKGND => return 1,
        wm::LBUTTONDOWN | wm::LBUTTONDBLCLK if window::style(window) & 0x18 == 0 => {
            let size = window::client_size(window);
            let parent = window::get_parent(window);
            if window::style(window) & ws::TABSTOP != 0 {
                message::focus(window);
            }
            let at = |p: Point| {
                let p = window::screen_to_client(window, p);
                (if down { p.1 } else { p.0 }, Place::new(0, 0, size.0, size.1).grown(150, 150).holds(p.0, p.1))
            };
            let show = |part: Option<Part>| {
                state::<Control, _>(window, |c| c.pressed = part);
                window::invalidate(window, None, false);
            };
            let read = || bar(window, 2).unwrap_or_default();
            let write = |bar: Bar| {
                state::<Control, _>(window, |c| c.bar.track = bar.track);
            };
            let first = window::client_to_screen(window, unpair(l));
            track(window, parent, if down { wm::VSCROLL } else { wm::HSCROLL }, window, if down { size.1 } else { size.0 }, at, first, read, write, show);
            return 0;
        }
        wm::KEYDOWN => {
            let code = match w {
                33 => 2,
                34 => 3,
                35 => 7,
                36 => 6,
                37 | 38 => 0,
                39 | 40 => 1,
                _ => return window::default_w(window, what, w, l),
            };
            send(window::get_parent(window), if down { wm::VSCROLL } else { wm::HSCROLL }, code, window as Long);
            return 0;
        }
        wm::GETDLGCODE => return 1,
        wm::ENABLE => {
            state::<Control, _>(window, |c| c.bar.off = if w != 0 { 0 } else { 3 });
            window::invalidate(window, None, false);
            return 0;
        }
        // SBM_*
        0xe0 => return set_pos(window, 2, w as i32, l as u32).into(),
        0xe1 => return get_pos(window, 2).into(),
        0xe2 | 0xe6 => return set_range(window, 2, w as i32, l as i32, u32::from(what == 0xe6)) as Long,
        0xe3 => return get_range(window, 2, w as *mut i32, l as *mut i32) as Long,
        0xe9 => return info(window, 2, l as *const i32, w != 0).into(),
        0xea => return get_info(window, 2, l as *mut i32) as Long,
        _ => {}
    }
    window::default_w(window, what, w, l)
}
/// Where the wheel turned over a list: lines, positive down.
pub fn wheel(w: Word) -> i32 {
    -i32::from((w >> 16) as i16) * 3 / 120
}
