//! The controls every Windows has (ADR-0518): BUTTON, STATIC, LISTBOX and
//! COMBOBOX here; EDIT and SCROLLBAR in modules of their own.

use alloc::{boxed::Box, string::String, vec::Vec};

use crate::{Long, WORD, Word, either};
use crate::gdi;
use crate::message::{self, focused, send, vk};
use crate::raw::{get, put};
use crate::window::{self, New, Paint, Proc, Window, Windows, pair, state, unpair, wm, ws};
use crate::{dialog, edit, menu, scroll, text, user};
use wolfos::access::Role;
use wolfos_winpe::draw::{Place, Point};

/// Register them, before any of the program's.
pub fn classes(windows: &mut Windows) {
    let arrow = user::ARROW;
    let mut add = |name: &str, call: window::Call, style: u32, extra: usize, cursor: Word, brush: Word| {
        windows.add_class(name, style, Proc::own(call), extra, cursor, brush);
    };
    // CS_DBLCLKS 8, HREDRAW and VREDRAW 3
    add("Button", button, 11, 0, arrow, 0);
    add("Static", label, 11, 0, arrow, 0);
    add("Edit", edit::proc, 8, 0, user::BEAM, 0);
    add("ListBox", list, 8, 0, arrow, 0);
    add("ComboLBox", list, 8, 0, arrow, 0);
    add("ComboBox", combo, 11, 0, arrow, 0);
    add("ScrollBar", scroll::proc, 11, 0, arrow, 0);
    add("#32768", menu::proc, 0, 0, arrow, 0);
    // DLGWINDOWEXTRA
    add("#32770", dialog::proc, 8, 30, arrow, gdi::system_brush(15));
}

pub fn id(window: Word) -> Word {
    window::with(window, |w| w.menu & 0xffff).unwrap_or(0)
}
/// WM_COMMAND to the parent.
fn told(window: Word, code: u32) {
    send(window::get_ancestor(window, 1), wm::COMMAND, id(window) | Word::from(code) << 16, window as Long);
}
fn text_of(window: Word) -> Vec<u16> {
    window::with(window, |w| w.text.clone()).unwrap_or_default()
}
fn whole(window: Word) -> Place {
    let (width, height) = window::client_size(window);
    Place::new(0, 0, width, height)
}
/// What a parent paints a control with, and its colours for the text.
fn brush(window: Word, dc: Word, what: u32, or: usize) -> Word {
    match send(window::get_ancestor(window, 1), what, dc, window as Long) as Word {
        0 => gdi::system_brush(or),
        brush => brush,
    }
}
fn painted(window: Word, given: Word, f: impl FnOnce(Word)) -> Long {
    if given != 0 {
        f(given);
        return 0;
    }
    let mut paint = Paint::default();
    let dc = window::begin_paint(window, &mut paint);
    f(dc);
    window::end_paint(window, &paint);
    0
}

// Buttons.

#[derive(Default)]
struct Button {
    /// BST_*: checked 1, not known 2, pressed 4, has the keys 8.
    state: u32,
    font: Word,
    picture: Word,
    /// BUTTON_IMAGELIST: a picture for each state or one, its edges, where.
    images: Option<(Word, Place, u32)>,
}
fn kind(window: Word) -> u32 {
    window::style(window) & 0xf
}
fn is_check(kind: u32) -> bool {
    matches!(kind, 2..=6 | 9)
}
fn set_check(window: Word, to: u32) {
    let kind = kind(window);
    if !is_check(kind) {
        return;
    }
    let changed = state::<Button, _>(window, |b| {
        let old = b.state;
        b.state = b.state & !3 | to;
        old != b.state
    });
    if changed == Some(true) {
        window::invalidate(window, None, false);
    }
    // A radio button that is on is the one Tab goes to.
    if matches!(kind, 4 | 9) {
        window::with(window, |w| w.style = if to != 0 { w.style | ws::TABSTOP } else { w.style & !ws::TABSTOP });
    }
}
fn press(window: Word, on: bool) {
    let changed = state::<Button, _>(window, |b| {
        let old = b.state;
        b.state = b.state & !4 | if on { 4 } else { 0 };
        old != b.state
    });
    if changed == Some(true) {
        window::invalidate(window, None, false);
    }
}
fn clicked(window: Word) {
    let now = state::<Button, _>(window, |b| b.state & 3).unwrap_or(0);
    match kind(window) {
        3 => set_check(window, u32::from(now == 0)),
        6 => set_check(window, (now + 1) % 3),
        9 => {
            // The others of its group go off.
            let parent = window::get_ancestor(window, 1);
            let mut other = window;
            loop {
                other = dialog::next_in_group(parent, other, 0);
                if other == window || other == 0 {
                    break;
                }
                if kind(other) == 9 && send(other, wm::GETDLGCODE, 0, 0) & 0x40 != 0 {
                    set_check(other, 0);
                }
            }
            set_check(window, 1);
        }
        _ => {}
    }
    told(window, 0);
}
fn draw_button(window: Word, dc: Word) {
    let all = whole(window);
    let Some((now, font, picture)) = state::<Button, _>(window, |b| (b.state, b.font, b.picture)) else { return };
    let style = window::style(window);
    let kind = style & 0xf;
    if font != 0 {
        gdi::select_object(dc, font);
    }
    let gray = style & ws::DISABLED != 0;
    let focus = focused() == window;
    if kind == 0xb {
        // DRAWITEMSTRUCT
        let item = DrawItem { kind: 4, id: id(window) as u32, item: 0, action: 1, state: item_state(now & 4 != 0, gray, focus), window, dc, place: all, data: 0 };
        send(window::get_ancestor(window, 1), wm::DRAWITEM, id(window), &raw const item as Long);
        return;
    }
    let text = text_of(window);
    if kind == 7 {
        // A frame with its text in the upper line.
        let fill = brush(window, dc, wm::CTLCOLORSTATIC, 15);
        let tall = gdi::extent(dc, &[0x78]).1;
        let frame = Place { top: tall / 2, ..all };
        user::frame_rect(dc, &frame, gdi::system_brush(10));
        if !text.is_empty() {
            let wide = gdi::extent(dc, &user::without_marks(&text).0).0;
            let x = match style & 0x300 {
                0x200 => all.right - wide - 9,
                0x300 => (all.right - wide) / 2,
                _ => 9,
            };
            let at = Place::new(x - 2, 0, x + wide + 2, tall);
            gdi::fill(dc, at, fill);
            gdi::set_back_mode(dc, 1);
            if gray {
                gdi::set_text_colour(dc, gdi::system(17));
            }
            user::draw_text(dc, &text, &mut Place { left: x, ..at }, 0x20 | 0x100);
        }
        return;
    }
    let ink = |dc: Word| {
        if gray {
            gdi::set_text_colour(dc, gdi::system(17));
        }
    };
    if is_check(kind) && style & 0x1000 == 0 {
        let fill = brush(window, dc, wm::CTLCOLORSTATIC, 15);
        gdi::fill(dc, all, fill);
        gdi::set_back_mode(dc, 1);
        ink(dc);
        let side = 13;
        let left = style & 0x20 != 0;
        let y = match style & 0xc00 {
            0x400 => 0,
            0x800 => all.bottom - side,
            _ => (all.bottom - side) / 2,
        };
        let mark = Place::sized(if left { all.right - side } else { 0 }, y, side, side);
        draw_check(dc, mark, matches!(kind, 4 | 9), now, gray);
        let mut place = if left { Place { right: mark.left - 4, ..all } } else { Place { left: mark.right + 4, ..all } };
        let format = if style & 0x2000 != 0 { 0x10 } else { 0x20 } | match style & 0x300 { 0x200 => 2, 0x300 => 1, _ => 0 };
        let tall = { let mut size = place; user::draw_text(dc, &text, &mut size, format | 0x400); size };
        place.top = match style & 0xc00 {
            0x400 => 0,
            0x800 => all.bottom - tall.height(),
            _ => (all.bottom - tall.height()) / 2,
        };
        user::draw_text(dc, &text, &mut place.clone(), format | 0x100);
        if focus {
            place.right = place.left + tall.width();
            place.bottom = place.top + tall.height();
            gdi::dotted_frame(dc, place.grown(1, 0));
        }
        return;
    }
    // A push button.
    let down = now & 4 != 0 || is_check(kind) && now & 3 != 0;
    let (face, edge) = match (gray, down, focus || kind == 1) {
        (true, ..) => (0xcccccc, 0xbfbfbf),
        (_, true, _) => (0xcce4f7, 0x005499),
        (_, _, true) => (0xe1e1e1, 0x0078d7),
        _ => (0xe1e1e1, 0xadadad),
    };
    gdi::fill_dressed(dc, all, edge);
    gdi::fill_dressed(dc, all.grown(-1, -1), face);
    if (focus || kind == 1) && !gray && !down {
        gdi::fill_dressed(dc, all.grown(-1, -1), edge);
        gdi::fill_dressed(dc, all.grown(-2, -2), face);
    }
    gdi::set_back_mode(dc, 1);
    gdi::set_text_colour(dc, gdi::system(if gray { 17 } else { 18 }));
    let images = state::<Button, _>(window, |b| b.images).flatten();
    if let Some((list, edges, align)) = images {
        let (mut wide, mut high) = (0, 0);
        crate::common::list_size(list, &mut wide, &mut high);
        // PBS_*: usual, hot, pressed, not usable, default
        let state = if gray { 3 } else if down { 2 } else if kind == 1 { 4 } else { 0 };
        let n = if crate::common::list_count(list) > 1 { state } else { 0 };
        let inner = Place::new(all.left + edges.left + 3, all.top + edges.top + 3, all.right - edges.right - 3, all.bottom - edges.bottom - 3);
        let (x, y) = ((inner.left + inner.right - wide) / 2, (inner.top + inner.bottom - high) / 2);
        let at = match align { 0 => (inner.left, y), 1 => (inner.right - wide, y), 2 => (x, inner.top), 3 => (x, inner.bottom - high), _ => (x, y) };
        crate::common::draw_from(list, n, dc, at, crate::common::Look::Plain);
    }
    if images.is_some() && text.is_empty() {
        // The picture says it all.
    } else if picture != 0 && style & 0xc0 != 0 {
        draw_picture(dc, all, picture, style & 0x40 != 0);
    } else {
        let format = if style & 0x2000 != 0 { 0x10 } else { 0x20 } | match style & 0x300 { 0x100 => 0, 0x200 => 2, _ => 1 };
        let mut size = all.grown(-3, -3);
        user::draw_text(dc, &text, &mut size, format | 0x400);
        let y = match style & 0xc00 {
            0x400 => 3,
            0x800 => all.bottom - 3 - size.height(),
            _ => (all.height() - size.height()) / 2,
        };
        user::draw_text(dc, &text, &mut Place { left: 3, top: y, right: all.right - 3, bottom: y + size.height() }, format);
    }
    if focus {
        gdi::dotted_frame(dc, all.grown(-4, -4));
    }
}
/// The box, or the circle, and what is in it.
pub fn draw_check(dc: Word, at: Place, round: bool, now: u32, gray: bool) {
    let ink = if gray { 0xa0a0a0 } else { 0x333333 };
    let (ink, field) = (gdi::dressed(ink), gdi::dressed(if now & 4 != 0 { 0xcce4f7 } else if gray { 0xf0f0f0 } else { 0xff_ffff }));
    if round {
        gdi::save_dc(dc);
        let (pen, brush) = (gdi::create_pen(0, 1, gdi::colour(ink)), gdi::solid_brush(gdi::colour(field)));
        gdi::select_object(dc, pen);
        gdi::select_object(dc, brush);
        gdi::ellipse(dc, at.left, at.top, at.right, at.bottom);
        let dot = gdi::solid_brush(gdi::colour(ink));
        if now & 3 != 0 {
            gdi::select_object(dc, dot);
            let inner = at.grown(-3, -3);
            gdi::ellipse(dc, inner.left, inner.top, inner.right, inner.bottom);
        }
        gdi::restore_dc(dc, -1);
        [pen, brush, dot].into_iter().for_each(|o| {
            gdi::delete_object(o);
        });
        return;
    }
    gdi::fill_colour(dc, at, ink);
    gdi::fill_colour(dc, at.grown(-1, -1), field);
    if now & 3 == 2 {
        gdi::fill_colour(dc, at.grown(-3, -3), ink);
    } else if now & 1 != 0 {
        // A tick of three pixels' height in each column.
        for (n, y) in [6, 7, 8, 7, 6, 5, 4, 3].into_iter().enumerate() {
            gdi::fill_colour(dc, Place::sized(at.left + 2 + n as i32, at.top + y - 1, 1, 3), ink);
        }
    }
}
fn draw_picture(dc: Word, place: Place, picture: Word, icon: bool) {
    if icon {
        let (width, height) = user::sign_size(picture);
        user::draw_icon_ex(dc, place.left + (place.width() - width) / 2, place.top + (place.height() - height) / 2, picture, width, height, 0, 0, 3);
    } else if let Some((from, _)) = gdi::bitmap_copy(picture) {
        let memory = gdi::compatible_dc(dc);
        gdi::select_object(memory, picture);
        let (x, y) = (place.left + (place.width() - from.width) / 2, place.top + (place.height() - from.height) / 2);
        gdi::bit_blt(dc, x, y, from.width, from.height, memory, 0, 0, 0xcc_0020);
        gdi::delete_dc(memory);
    }
}
pub extern "win64" fn button(window: Word, what: u32, w: Word, l: Long) -> Long {
    let style = window::style(window);
    let kind = style & 0xf;
    match what {
        wm::NCCREATE => {
            window::with(window, |w| w.state = Some(Box::new(Button::default())));
        }
        wm::ERASEBKGND => return 1,
        wm::PAINT | wm::PRINTCLIENT => return painted(window, w, |dc| draw_button(window, dc)),
        wm::NCHITTEST if kind == 7 => return -1,
        wm::GETDLGCODE => {
            return match kind {
                0 | 0xb => 0x2000,
                1 => 0x10,
                4 | 9 => 0x40,
                7 => 0x100,
                _ => 0x2000,
            };
        }
        wm::SETTEXT => {
            window::default_w(window, what, w, l);
            window::invalidate(window, None, true);
            // The words of a frame may have been longer.
            if kind == 7 {
                let place = window::place_of(window);
                let parent = window::get_parent(window);
                let corner = window::screen_to_client(parent, (place.left, place.top));
                let area = Place::sized(corner.0, corner.1, place.width(), 24);
                window::invalidate(parent, Some(wolfos_winpe::draw::Region::of(area)), true);
            }
            return 1;
        }
        wm::SETFONT => {
            state::<Button, _>(window, |b| b.font = w);
            if l != 0 {
                window::invalidate(window, None, true);
            }
            return 0;
        }
        wm::GETFONT => return state::<Button, _>(window, |b| b.font).unwrap_or(0) as Long,
        wm::ENABLE => window::invalidate(window, None, true),
        wm::SETFOCUS | wm::KILLFOCUS => {
            if what == wm::KILLFOCUS && message::captured() == window {
                message::release_capture();
            }
            press(window, false);
            window::invalidate(window, None, false);
            if style & 0x4000 != 0 {
                told(window, if what == wm::SETFOCUS { 6 } else { 7 });
            }
            return 0;
        }
        wm::LBUTTONDOWN | wm::LBUTTONDBLCLK => {
            if what == wm::LBUTTONDBLCLK && (style & 0x4000 != 0 || matches!(kind, 4 | 0xb)) {
                told(window, 5);
                return 0;
            }
            if kind == 7 {
                return 0;
            }
            message::set_capture(window);
            message::focus(window);
            press(window, true);
            return 0;
        }
        wm::MOUSEMOVE => {
            if message::captured() == window {
                let at = unpair(l);
                press(window, whole(window).holds(at.0, at.1));
            }
            return 0;
        }
        wm::LBUTTONUP => {
            if message::captured() == window {
                let on = state::<Button, _>(window, |b| b.state & 4 != 0) == Some(true);
                press(window, false);
                message::release_capture();
                if on {
                    clicked(window);
                }
            }
            return 0;
        }
        wm::KEYDOWN if w == 0x20 => {
            press(window, true);
            return 0;
        }
        wm::KEYUP if w == 0x20 => {
            if state::<Button, _>(window, |b| b.state & 4 != 0) == Some(true) {
                press(window, false);
                clicked(window);
            }
            return 0;
        }
        // BM_*
        0xf0 => return state::<Button, _>(window, |b| b.state & 3).unwrap_or(0) as Long,
        0xf1 => {
            set_check(window, w as u32 & 3);
            return 0;
        }
        0xf2 => return (state::<Button, _>(window, |b| b.state).unwrap_or(0) | if focused() == window { 8 } else { 0 }) as Long,
        0xf3 => {
            press(window, w != 0);
            return 0;
        }
        0xf4 => {
            window::with(window, |v| v.style = v.style & !0xf | w as u32 & 0xf);
            if l != 0 {
                window::invalidate(window, None, true);
            }
            return 0;
        }
        0xf5 => {
            press(window, true);
            press(window, false);
            clicked(window);
            return 0;
        }
        // BCM_SETIMAGELIST, BCM_GETIMAGELIST
        0x1602 => {
            let list = crate::raw::get(l as *const Word);
            let (edges, align) = (crate::raw::get((l as *const Place).wrapping_byte_add(WORD)), crate::raw::get((l as *const u32).wrapping_add(either(6, 5))));
            state::<Button, _>(window, |b| b.images = (list != 0 && list != Word::MAX).then_some((list, edges, align)));
            window::invalidate(window, None, true);
            return 1;
        }
        0x1603 => {
            let Some((list, edges, align)) = state::<Button, _>(window, |b| b.images).flatten() else { return 0 };
            crate::raw::put(l as *mut Word, list);
            crate::raw::put((l as *mut Place).wrapping_byte_add(WORD), edges);
            crate::raw::put((l as *mut u32).wrapping_add(either(6, 5)), align);
            return 1;
        }
        0xf6 => return state::<Button, _>(window, |b| b.picture).unwrap_or(0) as Long,
        0xf7 => {
            let old = state::<Button, _>(window, |b| core::mem::replace(&mut b.picture, l as Word)).unwrap_or(0);
            window::invalidate(window, None, true);
            return old as Long;
        }
        _ => {}
    }
    window::default_w(window, what, w, l)
}

// Labels.

#[derive(Default)]
struct Label {
    font: Word,
    picture: Word,
}
fn set_picture(window: Word, picture: Word, fit: bool) -> Word {
    let old = state::<Label, _>(window, |v| core::mem::replace(&mut v.picture, picture)).unwrap_or(0);
    let style = window::style(window);
    let size = match style & 0x1f {
        3 => Some(user::sign_size(picture)),
        0xe => gdi::bitmap_copy(picture).map(|(p, _)| (p.width, p.height)),
        _ => None,
    };
    // SS_CENTERIMAGE and SS_REALSIZECONTROL keep its own size.
    if let Some(size) = size.filter(|s| fit && picture != 0 && style & 0x240 == 0 && s.0 != 0) {
        window::set_place(window, 0, 0, 0, size.0, size.1, window::NOMOVE | window::NOZORDER | window::NOACTIVATE);
    }
    window::invalidate(window, None, true);
    old
}
pub extern "win64" fn label(window: Word, what: u32, w: Word, l: Long) -> Long {
    let style = window::style(window);
    let kind = style & 0x1f;
    match what {
        wm::NCCREATE => {
            window::with(window, |w| w.state = Some(Box::new(Label::default())));
            // The title of one that shows a picture is that picture's name.
            let create = get(l as *const window::Create);
            if matches!(kind, 3 | 0xe) && create.name != 0 {
                let name = user::name(create.name, true);
                let picture = if kind == 3 { user::load_icon(create.instance, &name) } else { user::load_bitmap(create.instance, &name) };
                state::<Label, _>(window, |v| v.picture = picture);
                let plain = window::Create { name: 0, ..create };
                window::default_w(window, what, w, &raw const plain as Long);
                return 1;
            }
        }
        wm::CREATE => {
            let picture = state::<Label, _>(window, |v| v.picture).unwrap_or(0);
            if picture != 0 {
                set_picture(window, picture, true);
            }
        }
        wm::ERASEBKGND => return 1,
        wm::NCHITTEST if style & 0x100 == 0 => return -1,
        wm::GETDLGCODE => return 0x100,
        wm::PAINT | wm::PRINTCLIENT => return painted(window, w, |dc| {
            let all = whole(window);
            let (font, picture) = state::<Label, _>(window, |v| (v.font, v.picture)).unwrap_or((0, 0));
            if font != 0 {
                gdi::select_object(dc, font);
            }
            match kind {
                // Rectangles and frames.
                4..=6 => {
                    gdi::fill(dc, all, gdi::system_brush([21, 16, 20][kind as usize - 4]));
                    return;
                }
                0x10 | 0x11 | 0x12 | 7..=9 => {
                    let fill = brush(window, dc, wm::CTLCOLORSTATIC, 15);
                    gdi::fill(dc, all, fill);
                    match kind {
                        0x10 => user::draw_edge(dc, &mut all.clone(), 6, 2),
                        0x11 => user::draw_edge(dc, &mut all.clone(), 6, 1),
                        0x12 => user::draw_edge(dc, &mut all.clone(), 6, 15),
                        _ => user::frame_rect(dc, &all, gdi::system_brush([21, 16, 20][kind as usize - 7])),
                    };
                    return;
                }
                0xd => {
                    let item = DrawItem { kind: 5, id: id(window) as u32, item: 0, action: 1, state: item_state(false, style & ws::DISABLED != 0, false), window, dc, place: all, data: 0 };
                    let _ = brush(window, dc, wm::CTLCOLORSTATIC, 15);
                    send(window::get_ancestor(window, 1), wm::DRAWITEM, id(window), &raw const item as Long);
                    return;
                }
                _ => {}
            }
            let fill = brush(window, dc, wm::CTLCOLORSTATIC, 15);
            gdi::fill(dc, all, fill);
            if matches!(kind, 3 | 0xe) {
                if picture != 0 {
                    let place = if style & 0x200 != 0 { all } else { Place::new(0, 0, 0, 0) };
                    if style & 0x200 != 0 {
                        draw_picture(dc, place, picture, kind == 3);
                    } else if kind == 3 {
                        let size = user::sign_size(picture);
                        user::draw_icon_ex(dc, 0, 0, picture, size.0, size.1, 0, 0, 3);
                    } else {
                        let size = gdi::bitmap_copy(picture).map_or((0, 0), |(p, _)| (p.width, p.height));
                        draw_picture(dc, Place::new(0, 0, size.0, size.1), picture, false);
                    }
                }
                return;
            }
            gdi::set_back_mode(dc, 1);
            if style & ws::DISABLED != 0 {
                gdi::set_text_colour(dc, gdi::system(17));
            }
            // Left, middle and right break lines; the others are one.
            let mut format = match kind {
                1 => 0x11,
                2 => 0x12,
                0xb => 0x20,
                0xc => 0,
                _ => 0x10,
            } | 0x40;
            if style & 0x80 != 0 {
                format |= 0x800;
            }
            if style & 0x200 != 0 {
                format = format & !0x10 | 0x24;
            }
            format |= match style & 0xc000 { 0x4000 => 0x8020, 0x8000 => 0x4020, 0xc000 => 0x4_0020, _ => 0 };
            user::draw_text(dc, &text_of(window), &mut all.clone(), format);
        }),
        wm::SETTEXT => {
            window::default_w(window, what, w, l);
            window::invalidate(window, None, true);
            return 1;
        }
        wm::SETFONT => {
            state::<Label, _>(window, |v| v.font = w);
            if l != 0 {
                window::invalidate(window, None, true);
            }
            return 0;
        }
        wm::GETFONT => return state::<Label, _>(window, |v| v.font).unwrap_or(0) as Long,
        wm::ENABLE => window::invalidate(window, None, true),
        wm::LBUTTONDOWN if style & 0x100 != 0 => {
            told(window, 0);
            return 0;
        }
        wm::LBUTTONDBLCLK if style & 0x100 != 0 => {
            told(window, 1);
            return 0;
        }
        // STM_*
        0x170 => return set_picture(window, w, true) as Long,
        0x171 | 0x173 => return state::<Label, _>(window, |v| v.picture).unwrap_or(0) as Long,
        0x172 => return set_picture(window, l as Word, true) as Long,
        _ => {}
    }
    window::default_w(window, what, w, l)
}

/// DRAWITEMSTRUCT
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DrawItem {
    pub kind: u32,
    pub id: u32,
    pub item: u32,
    pub action: u32,
    pub state: u32,
    pub window: Word,
    pub dc: Word,
    pub place: Place,
    pub data: Word,
}
as_large!(DrawItem: 48, 64);
fn item_state(selected: bool, gray: bool, focus: bool) -> u32 {
    u32::from(selected) | u32::from(gray) << 2 | u32::from(focus) << 4
}
/// MEASUREITEMSTRUCT
#[repr(C)]
#[derive(Clone, Copy)]
struct Measure {
    kind: u32,
    id: u32,
    item: u32,
    width: u32,
    height: u32,
    data: Word,
}
as_large!(Measure: 24, 32);
/// COMPAREITEMSTRUCT
#[repr(C)]
struct Compare {
    kind: u32,
    id: u32,
    window: Word,
    first: u32,
    first_data: Word,
    second: u32,
    second_data: Word,
    language: u32,
}
as_large!(Compare: 32, 56);

// Lists.

#[derive(Clone, Default)]
struct Entry {
    text: Vec<u16>,
    data: Word,
    selected: bool,
    height: i32,
}
struct List {
    items: Vec<Entry>,
    /// The item with the keys; and the selected one where there is only one.
    caret: i32,
    anchor: i32,
    top: i32,
    font: Word,
    height: i32,
    column: i32,
    tabs: Vec<i32>,
    wide: i32,
    typed: (String, u64),
}
const NONE: Long = -1;
const LB_SORT: u32 = 2;
const LB_NOREDRAW: u32 = 4;
const LB_MULTIPLE: u32 = 8;
const LB_FIXED: u32 = 0x10;
const LB_VARIABLE: u32 = 0x20;
const LB_STRINGS: u32 = 0x40;
const LB_TABS: u32 = 0x80;
const LB_NOINTEGRAL: u32 = 0x100;
const LB_COLUMNS: u32 = 0x200;
const LB_KEYS: u32 = 0x400;
const LB_EXTENDED: u32 = 0x800;
const LB_NOSELECT: u32 = 0x4000;

fn on_list<R>(window: Word, f: impl FnOnce(&mut List) -> R) -> Option<R> {
    state::<List, R>(window, f)
}
fn has_strings(style: u32) -> bool {
    style & (LB_FIXED | LB_VARIABLE) == 0 || style & LB_STRINGS != 0
}
/// What it tells goes to its owner: the combo box for the list of one.
fn owner(window: Word) -> Word {
    let of_combo = window::with(window, |w| w.data as Word).unwrap_or(0);
    if of_combo != 0 && window::is_window(of_combo) != 0 { of_combo } else { window::get_ancestor(window, 1) }
}
fn list_told(window: Word, code: u32) {
    // LBS_NOTIFY
    if window::style(window) & 1 != 0 || window::with(window, |w| w.data).unwrap_or(0) != 0 {
        send(owner(window), wm::COMMAND, id(window) | Word::from(code) << 16, window as Long);
    }
}
/// Its style and size, which are the window's: not to be asked for while its
/// own state is in use.
fn shape(window: Word) -> (u32, Point) {
    (window::style(window), window::client_size(window))
}
/// Items beside each other, and under each other.
fn grid((style, (width, height)): (u32, Point), list: &List) -> (i32, i32) {
    let under = (height / list.height.max(1)).max(1);
    if style & LB_COLUMNS != 0 { ((width / list.column.max(1)).max(1), under) } else { (1, under) }
}
fn item_place(window: Word, n: i32) -> Place {
    let style = window::style(window);
    let (width, _) = window::client_size(window);
    let Some((height, column, top, heights)) = on_list(window, |list| {
        let heights: Vec<i32> = if style & LB_VARIABLE != 0 { list.items.iter().map(|i| i.height).collect() } else { Vec::new() };
        (list.height, list.column, list.top, heights)
    }) else { return Place::default() };
    if style & LB_COLUMNS != 0 {
        let under = (window::client_size(window).1 / height.max(1)).max(1);
        let (across, down) = (n.div_euclid(under) - top.div_euclid(under), n.rem_euclid(under));
        return Place::sized(across * column, down * height, column, height);
    }
    if style & LB_VARIABLE != 0 {
        let sum = |from: i32, to: i32| (from..to).map(|n| heights.get(n as usize).copied().unwrap_or(height)).sum::<i32>();
        let y = if n >= top { sum(top, n) } else { -sum(n, top) };
        return Place::sized(0, y, width, heights.get(n as usize).copied().unwrap_or(height));
    }
    Place::sized(0, (n - top) * height, width, height)
}
fn item_at(window: Word, at: Point) -> (i32, bool) {
    let count = on_list(window, |l| l.items.len() as i32).unwrap_or(0);
    let (width, height) = window::client_size(window);
    let inside = Place::new(0, 0, width, height).holds(at.0, at.1);
    let top = on_list(window, |l| l.top).unwrap_or(0);
    let hit = (top..count).take_while(|&n| {
        let p = item_place(window, n);
        p.top < height && p.left < width
    }).find(|&n| item_place(window, n).holds(at.0.clamp(0, width - 1), at.1));
    match hit {
        Some(n) => (n, inside),
        // Above or under all: the nearest.
        None => (if at.1 < 0 { (top - 1).max(0) } else { last_seen(window).min(count - 1) }, false),
    }
}
fn last_seen(window: Word) -> i32 {
    let (width, height) = window::client_size(window);
    let (top, count) = on_list(window, |l| (l.top, l.items.len() as i32)).unwrap_or((0, 0));
    (top..count).take_while(|&n| {
        let p = item_place(window, n);
        p.bottom <= height && p.left < width
    }).last().unwrap_or(top)
}
fn list_bars(window: Word) {
    let style = window::style(window);
    let shape = shape(window);
    let Some((count, top, wide, (across, under))) = on_list(window, |l| (l.items.len() as i32, l.top, l.wide, grid(shape, l))) else { return };
    if style & LB_COLUMNS != 0 {
        if style & ws::HSCROLL != 0 {
            scroll::info(window, 0, [28, 7, 0, (count - 1).max(0) / under, across, top / under, 0].as_ptr(), true);
        }
        return;
    }
    if style & ws::VSCROLL != 0 || window::with(window, |w| w.data != 0) == Some(true) {
        let page = if style & LB_VARIABLE != 0 { last_seen(window) - top + 1 } else { under };
        // LBS_DISABLENOSCROLL
        let gray = if style & 0x1000 != 0 { 8 } else { 0 };
        scroll::info(window, 1, [28, 7 | gray, 0, (count - 1).max(0), page, top, 0].as_ptr(), true);
    }
    if style & ws::HSCROLL != 0 && wide != 0 {
        scroll::info(window, 0, [28, 3, 0, wide, window::client_size(window).0, 0, 0].as_ptr(), true);
    }
}
fn list_changed(window: Word) {
    if window::style(window) & LB_NOREDRAW == 0 {
        list_bars(window);
        window::invalidate(window, None, true);
    }
}
fn set_top(window: Word, top: i32) {
    let changed = {
        let (_, height) = window::client_size(window);
        let style = window::style(window);
        let shape = shape(window);
        on_list(window, |l| {
            let (across, under) = grid(shape, l);
            let count = l.items.len() as i32;
            let last = if style & LB_COLUMNS != 0 {
                ((count + under - 1) / under - across).max(0) * under
            } else if style & LB_VARIABLE != 0 {
                let mut room = height;
                let mut n = count;
                while n > 0 && room >= l.items[n as usize - 1].height {
                    n -= 1;
                    room -= l.items[n as usize].height;
                }
                n
            } else {
                (count - under).max(0)
            };
            let top = if style & LB_COLUMNS != 0 { top / under * under } else { top }.clamp(0, last);
            core::mem::replace(&mut l.top, top) != top
        })
    };
    if changed == Some(true) {
        list_changed(window);
    }
}
fn bring(window: Word, n: i32) {
    let (top, last) = (on_list(window, |l| l.top).unwrap_or(0), last_seen(window));
    if n < top {
        set_top(window, n.max(0));
    } else if n > last {
        set_top(window, top + n - last);
    }
}
fn redraw_item(window: Word, n: i32) {
    if n >= 0 {
        let place = item_place(window, n);
        window::invalidate(window, Some(wolfos_winpe::draw::Region::of(place)), true);
    }
}
fn single(style: u32) -> bool {
    style & (LB_MULTIPLE | LB_EXTENDED) == 0
}
/// The one item of a list with one selection, or none.
fn select_one(window: Word, n: i32) {
    let old = on_list(window, |l| {
        let old = l.items.iter().position(|i| i.selected).map_or(-1, |n| n as i32);
        l.items.iter_mut().for_each(|i| i.selected = false);
        if let Some(item) = l.items.get_mut(n as usize).filter(|_| n >= 0) {
            item.selected = true;
        }
        let caret = core::mem::replace(&mut l.caret, n.max(0));
        l.anchor = n;
        (old, caret)
    });
    if let Some((old, caret)) = old {
        [old, caret, n].into_iter().for_each(|n| redraw_item(window, n));
        if n >= 0 {
            bring(window, n);
        }
    }
}
fn selection(window: Word) -> i32 {
    on_list(window, |l| l.items.iter().position(|i| i.selected).map_or(-1, |n| n as i32)).unwrap_or(-1)
}
fn select_range(window: Word, from: i32, to: i32, only: bool) {
    on_list(window, |l| {
        for (n, item) in l.items.iter_mut().enumerate() {
            let inside = (from.min(to)..=from.max(to)).contains(&(n as i32));
            item.selected = inside || item.selected && !only;
        }
        l.caret = to;
    });
    window::invalidate(window, None, true);
    bring(window, to);
}
fn compare(window: Word, a: &Entry, b: &Entry) -> core::cmp::Ordering {
    let style = window::style(window);
    if has_strings(style) {
        return text::compare(1, a.text.as_ptr(), a.text.len() as i32, b.text.as_ptr(), b.text.len() as i32).cmp(&2);
    }
    let ask = Compare { kind: 2, id: id(window) as u32, window, first: 0, first_data: a.data, second: 0, second_data: b.data, language: 0x409 };
    (send(owner(window), wm::COMPAREITEM, id(window), &raw const ask as Long) as i32).cmp(&0)
}
fn insert(window: Word, at: Option<i32>, l: Long) -> Long {
    let style = window::style(window);
    let mut entry = Entry::default();
    if has_strings(style) {
        entry.text = text::units(l as *const u16);
    } else {
        entry.data = l as Word;
    }
    let count = on_list(window, |l| l.items.len()).unwrap_or(0);
    let at = match at {
        Some(-1) | None if at.is_some() || style & LB_SORT == 0 => count,
        Some(at) if at >= 0 && at as usize <= count => at as usize,
        Some(_) => return NONE,
        None => {
            // Behind those that are the same.
            let (mut low, mut high) = (0, count);
            while low < high {
                let middle = (low + high) / 2;
                let other = on_list(window, |l| l.items[middle].clone()).unwrap_or_default();
                if compare(window, &other, &entry).is_gt() { high = middle } else { low = middle + 1 }
            }
            low
        }
    };
    entry.height = on_list(window, |l| l.height).unwrap_or(16);
    if style & LB_VARIABLE != 0 {
        let mut ask = Measure { kind: if combo_of(window) != 0 { 3 } else { 2 }, id: measured_id(window) as u32, item: at as u32, width: 0, height: entry.height as u32, data: entry.data };
        send(owner(window), wm::MEASUREITEM, measured_id(window), &raw mut ask as Long);
        entry.height = ask.height.clamp(1, 255) as i32;
    }
    on_list(window, |l| {
        l.items.insert(at, entry);
        if l.items.len() > 1 && l.caret >= at as i32 {
            l.caret += 1;
        }
    });
    list_changed(window);
    at as Long
}
fn combo_of(window: Word) -> Word {
    window::with(window, |w| w.data as Word).unwrap_or(0)
}
fn measured_id(window: Word) -> Word {
    match combo_of(window) {
        0 => id(window),
        combo => id(combo),
    }
}
/// The next item whose text begins so, or is so, after one and around.
fn search(window: Word, after: i32, wanted: &[u16], exact: bool) -> Long {
    let small = |t: &[u16]| String::from_utf16_lossy(t).to_lowercase();
    let wanted = small(wanted);
    on_list(window, |l| {
        let count = l.items.len();
        let first = (after + 1).max(0) as usize;
        (0..count).map(|n| (first + n) % count).find(|&n| {
            let text = small(&l.items[n].text);
            if exact { text == wanted } else { text.starts_with(&wanted) }
        }).map_or(NONE, |n| n as Long)
    }).unwrap_or(NONE)
}
fn list_font(window: Word, font: Word) {
    let dc = window::get_dc(window);
    if font != 0 {
        gdi::select_object(dc, font);
    }
    let height = gdi::extent(dc, &[0x78]).1.max(1);
    window::release_dc(window, dc);
    let style = window::style(window);
    on_list(window, |l| {
        l.font = font;
        if style & (LB_FIXED | LB_VARIABLE) == 0 {
            l.height = height;
        }
    });
    integral(window);
}
/// Only whole items are seen, unless its style says otherwise.
fn integral(window: Word) {
    let style = window::style(window);
    if style & (LB_NOINTEGRAL | LB_VARIABLE) != 0 || combo_of(window) != 0 {
        return;
    }
    let place = window::place_of(window);
    let (_, height) = window::client_size(window);
    let step = on_list(window, |l| l.height).unwrap_or(16);
    let over = height % step;
    if over != 0 && height > step {
        window::set_place(window, 0, 0, 0, place.width(), place.height() - over, window::NOMOVE | window::NOZORDER | window::NOACTIVATE);
    }
}
fn draw_list(window: Word, dc: Word) {
    let all = whole(window);
    let style = window::style(window);
    let fill = {
        let brush = send(owner(window), wm::CTLCOLORLISTBOX, dc, window as Long) as Word;
        if brush == 0 { gdi::system_brush(5) } else { brush }
    };
    gdi::fill(dc, all, fill);
    let Some((font, top, count, caret, tabs)) = on_list(window, |l| (l.font, l.top, l.items.len() as i32, l.caret, l.tabs.clone())) else { return };
    if font != 0 {
        gdi::select_object(dc, font);
    }
    let gray = style & ws::DISABLED != 0;
    let focus = focused() == window;
    for n in top..count {
        let place = item_place(window, n);
        if place.top >= all.bottom || place.left >= all.right {
            break;
        }
        let Some(item) = on_list(window, |l| l.items[n as usize].clone()) else { return };
        let selected = item.selected && style & LB_NOSELECT == 0;
        if style & (LB_FIXED | LB_VARIABLE) != 0 {
            let combo = combo_of(window);
            let (to, kind, by) = if combo != 0 { (window::get_ancestor(combo, 1), 3, combo) } else { (owner(window), 2, window) };
            let told = DrawItem { kind, id: id(by) as u32, item: n as u32, action: 1, state: item_state(selected, gray, focus && n == caret), window: by, dc, place, data: item.data };
            gdi::save_dc(dc);
            if selected {
                gdi::set_text_colour(dc, gdi::system(14));
                gdi::set_back_colour(dc, gdi::system(13));
            }
            send(to, wm::DRAWITEM, id(by), &raw const told as Long);
            gdi::restore_dc(dc, -1);
            continue;
        }
        let old = gdi::get_text_colour(dc);
        if selected {
            gdi::fill(dc, place, gdi::system_brush(13));
        }
        gdi::set_text_colour(dc, if gray { gdi::system(17) } else if selected { gdi::system(14) } else { old });
        gdi::set_back_mode(dc, 1);
        if style & LB_TABS != 0 {
            user::tabbed(dc, place.left + 2, place.top, &item.text, &tabs, place.left + 2);
        } else {
            gdi::write_text(dc, place.left + 2, place.top, &item.text);
        }
        gdi::set_text_colour(dc, old);
        if focus && n == caret {
            gdi::dotted_frame(dc, place);
        }
    }
}
fn list_key(window: Word, key: u16) -> bool {
    let style = window::style(window);
    let shape = shape(window);
    let Some((count, caret, anchor, (_, under))) = on_list(window, |l| (l.items.len() as i32, l.caret, l.anchor, grid(shape, l))) else { return false };
    let page = (last_seen(window) - on_list(window, |l| l.top).unwrap_or(0)).max(1);
    let columns = style & LB_COLUMNS != 0;
    let to = match key {
        vk::UP => caret - 1,
        vk::LEFT if columns => caret - under,
        vk::LEFT => caret - 1,
        vk::DOWN => caret + 1,
        vk::RIGHT if columns => caret + under,
        vk::RIGHT => caret + 1,
        vk::PRIOR => caret - page,
        vk::NEXT => caret + page,
        vk::HOME => 0,
        vk::END => count - 1,
        vk::SPACE if style & LB_MULTIPLE != 0 => {
            on_list(window, |l| {
                if let Some(item) = l.items.get_mut(caret as usize) {
                    item.selected = !item.selected;
                }
            });
            redraw_item(window, caret);
            list_told(window, 1);
            return true;
        }
        _ => return false,
    };
    if count == 0 {
        return true;
    }
    // Nothing selected yet: the arrow selects the first.
    let to = if single(style) && selection(window) < 0 && matches!(key, vk::DOWN) { caret } else { to }.clamp(0, count - 1);
    if single(style) {
        if to != selection(window) {
            select_one(window, to);
            list_told(window, 1);
        }
    } else if style & LB_EXTENDED != 0 {
        let from = if message::key_state(vk::SHIFT.into()) < 0 { anchor.max(0) } else { to };
        on_list(window, |l| l.anchor = from);
        select_range(window, from, to, true);
        list_told(window, 1);
    } else {
        on_list(window, |l| l.caret = to);
        redraw_item(window, caret);
        redraw_item(window, to);
        bring(window, to);
    }
    true
}
fn list_press(window: Word, at: Point, w: Word) {
    let style = window::style(window);
    let (n, inside) = item_at(window, at);
    let count = on_list(window, |l| l.items.len()).unwrap_or(0);
    if combo_of(window) == 0 {
        message::focus(window);
    }
    if count == 0 {
        return;
    }
    let before = selection(window);
    if inside {
        if single(style) {
            select_one(window, n);
        } else if style & LB_EXTENDED != 0 {
            let anchor = on_list(window, |l| l.anchor).unwrap_or(0).max(0);
            if w & 4 != 0 {
                select_range(window, anchor, n, w & 8 == 0);
            } else if w & 8 != 0 {
                on_list(window, |l| {
                    l.items[n as usize].selected ^= true;
                    (l.caret, l.anchor) = (n, n);
                });
                window::invalidate(window, None, true);
            } else {
                on_list(window, |l| l.anchor = n);
                select_range(window, n, n, true);
            }
        } else {
            on_list(window, |l| {
                l.items[n as usize].selected ^= true;
                l.caret = n;
            });
            window::invalidate(window, None, true);
        }
    }
    // The selection goes along while the button is down.
    message::set_capture(window);
    let follows = w & 12 == 0 && style & LB_MULTIPLE == 0;
    let mut kept = true;
    message::modal(|m| {
        if message::captured() != window {
            kept = false;
            return false;
        }
        if matches!(m.what, wm::MOUSEMOVE | wm::LBUTTONUP) && follows {
            let (n, _) = item_at(window, window::screen_to_client(window, m.at));
            if single(style) {
                if n != selection(window) {
                    select_one(window, n);
                }
            } else {
                let anchor = on_list(window, |l| l.anchor).unwrap_or(0);
                select_range(window, anchor, n, true);
            }
        }
        m.what != wm::LBUTTONUP
    });
    if message::captured() == window {
        message::release_capture();
    }
    if kept && (inside || selection(window) != before) {
        list_told(window, 1);
    }
}
pub extern "win64" fn list(window: Word, what: u32, w: Word, l: Long) -> Long {
    let style = window::style(window);
    let n = w as i32;
    let item = |f: &mut dyn FnMut(&mut Entry) -> Long| on_list(window, |l| l.items.get_mut(n as usize).filter(|_| n >= 0).map_or(NONE, f)).unwrap_or(NONE);
    match what {
        wm::NCCREATE => {
            let new = List { items: Vec::new(), caret: 0, anchor: -1, top: 0, font: 0, height: 16, column: 100, tabs: Vec::new(), wide: 0, typed: (String::new(), 0) };
            window::with(window, |v| {
                v.state = Some(Box::new(new));
                v.data = get(l as *const window::Create).with as Long * Long::from(v.style & ws::POPUP != 0 || v.menu == COMBO_LIST);
            });
        }
        wm::CREATE => {
            list_font(window, 0);
            if style & LB_FIXED != 0 {
                let height = on_list(window, |l| l.height).unwrap_or(16);
                let mut ask = Measure { kind: 2, id: measured_id(window) as u32, item: 0, width: 0, height: height as u32, data: 0 };
                if combo_of(window) == 0 {
                    send(owner(window), wm::MEASUREITEM, id(window), &raw mut ask as Long);
                }
                on_list(window, |l| l.height = ask.height.clamp(1, 255) as i32);
            }
            // The bar comes when there is something to scroll.
            if style & ws::VSCROLL != 0 {
                list_bars(window);
            }
            return 0;
        }
        wm::ERASEBKGND => return 1,
        wm::PAINT | wm::PRINTCLIENT => return painted(window, w, |dc| draw_list(window, dc)),
        wm::SIZE => {
            let top = on_list(window, |l| l.top).unwrap_or(0);
            set_top(window, top);
            list_bars(window);
            window::invalidate(window, None, true);
            return 0;
        }
        wm::GETDLGCODE => return 0x81,
        wm::SETFONT => {
            list_font(window, w);
            list_changed(window);
            return 0;
        }
        wm::GETFONT => return on_list(window, |l| l.font).unwrap_or(0) as Long,
        wm::ENABLE => window::invalidate(window, None, true),
        wm::SETFOCUS | wm::KILLFOCUS => {
            let caret = on_list(window, |l| l.caret).unwrap_or(0);
            redraw_item(window, caret);
            list_told(window, if what == wm::SETFOCUS { 4 } else { 5 });
            return 0;
        }
        wm::LBUTTONDOWN => {
            list_press(window, unpair(l), w);
            return 0;
        }
        wm::LBUTTONDBLCLK => {
            let (n, inside) = item_at(window, unpair(l));
            if inside && n >= 0 {
                if single(style) && n != selection(window) {
                    select_one(window, n);
                }
                list_told(window, 2);
            }
            return 0;
        }
        // The list of a combo box chooses what the pointer is over.
        wm::MOUSEMOVE if combo_of(window) != 0 && message::captured() != window => {
            let (n, inside) = item_at(window, unpair(l));
            if inside && n != selection(window) {
                select_one(window, n);
            }
            return 0;
        }
        wm::MOUSEACTIVATE if combo_of(window) != 0 => return 3,
        wm::MOUSEWHEEL => {
            let top = on_list(window, |l| l.top).unwrap_or(0);
            set_top(window, top + scroll::wheel(w));
            return 0;
        }
        wm::VSCROLL | wm::HSCROLL if style & LB_COLUMNS != 0 || what == wm::VSCROLL => {
            let shape = shape(window);
            let Some((top, count, (across, under))) = on_list(window, |l| (l.top, l.items.len() as i32, grid(shape, l))) else { return 0 };
            let (step, page) = if style & LB_COLUMNS != 0 { (under, under * across) } else { (1, under) };
            let to = match w & 0xffff {
                0 => top - step,
                1 => top + step,
                2 => top - page,
                3 => top + page,
                4 | 5 => {
                    let mut info = [28, 0x17, 0, 0, 0, 0, 0];
                    scroll::get_info(window, u32::from(what == wm::VSCROLL), info.as_mut_ptr());
                    info[6] * step
                }
                6 => 0,
                7 => count,
                _ => return 0,
            };
            set_top(window, to);
            return 0;
        }
        wm::KEYDOWN => {
            if style & LB_KEYS != 0 {
                let caret = on_list(window, |l| l.caret).unwrap_or(0);
                // WM_VKEYTOITEM
                match send(owner(window), 0x2e, w & 0xffff | (caret as Word) << 16, window as Long) {
                    -2 => return 0,
                    -1 => {}
                    n => {
                        select_one(window, n as i32);
                        list_told(window, 1);
                        return 0;
                    }
                }
            }
            if list_key(window, w as u16) {
                return 0;
            }
        }
        wm::CHAR if has_strings(style) && w >= 32 && !(w == 32 && !single(style)) => {
            let now = wolfos::ticks();
            let Some(typed) = on_list(window, |l| {
                if now > l.typed.1 + 100 {
                    l.typed.0.clear();
                }
                l.typed.0.push(char::from_u32(w as u32).unwrap_or('?'));
                l.typed.1 = now;
                l.typed.0.clone()
            }) else { return 0 };
            let after = if typed.chars().count() == 1 { selection(window) } else { selection(window) - 1 };
            let found = search(window, after, &typed.encode_utf16().collect::<Vec<_>>(), false);
            if found >= 0 {
                if single(style) { select_one(window, found as i32) } else { select_range(window, found as i32, found as i32, true) }
                list_told(window, 1);
            }
            return 0;
        }
        wm::DESTROY => {
            send(window, 0x184, 0, 0);
        }
        // LB_ADDSTRING, INSERTSTRING, DELETESTRING, SELITEMRANGEEX, RESETCONTENT
        0x180 => return insert(window, None, l),
        0x181 => return insert(window, Some(n), l),
        0x182 => {
            let Some(gone) = on_list(window, |l| {
                (n >= 0 && (n as usize) < l.items.len()).then(|| {
                    let gone = l.items.remove(n as usize);
                    if l.caret > n || l.caret == l.items.len() as i32 {
                        l.caret = (l.caret - 1).max(0);
                    }
                    (gone, l.items.len())
                })
            }).flatten() else { return NONE };
            deleted(window, n, &gone.0);
            let top = on_list(window, |l| l.top).unwrap_or(0);
            set_top(window, top);
            list_changed(window);
            return gone.1 as Long;
        }
        0x183 => {
            let (from, to) = (w as i32, l as i32);
            on_list(window, |v| {
                for n in from.min(to)..=from.max(to) {
                    if let Some(item) = v.items.get_mut(n as usize) {
                        item.selected = from <= to;
                    }
                }
            });
            window::invalidate(window, None, true);
            return 0;
        }
        0x184 => {
            let gone = on_list(window, |l| {
                (l.caret, l.anchor, l.top) = (0, -1, 0);
                core::mem::take(&mut l.items)
            }).unwrap_or_default();
            gone.iter().enumerate().rev().for_each(|(n, item)| deleted(window, n as i32, item));
            if !gone.is_empty() {
                list_changed(window);
            }
            return 0;
        }
        // SETSEL, SETCURSEL, GETSEL, GETCURSEL
        0x185 => {
            if single(style) {
                return NONE;
            }
            let at = l as i32;
            on_list(window, |v| v.items.iter_mut().enumerate().filter(|(n, _)| at == -1 || *n as i32 == at).for_each(|(_, i)| i.selected = w != 0));
            window::invalidate(window, None, true);
            return 0;
        }
        0x186 => {
            if !single(style) {
                return NONE;
            }
            let count = on_list(window, |l| l.items.len() as i32).unwrap_or(0);
            select_one(window, if (0..count).contains(&n) { n } else { -1 });
            return if (0..count).contains(&n) { n.into() } else { NONE };
        }
        0x187 => return item(&mut |i| i.selected.into()),
        0x188 => return if single(style) { selection(window).into() } else { on_list(window, |l| Long::from(l.caret)).unwrap_or(0) },
        // GETTEXT, GETTEXTLEN, GETCOUNT
        0x189 => {
            if !has_strings(style) {
                return item(&mut |i| {
                    put(l as *mut Word, i.data);
                    8
                });
            }
            return item(&mut |i| message::give_text(&i.text, l as *mut u16, usize::MAX) as Long);
        }
        0x18a => return item(&mut |i| i.text.len() as Long),
        0x18b => return on_list(window, |l| l.items.len() as Long).unwrap_or(0),
        // SELECTSTRING, GETTOPINDEX, FINDSTRING
        0x18c => {
            let found = search(window, n, &text::units(l as *const u16), false);
            if found >= 0 {
                select_one(window, found as i32);
            }
            return found;
        }
        0x18e => return on_list(window, |l| l.top.into()).unwrap_or(0),
        0x18f => return search(window, n, &text::units(l as *const u16), false),
        0x1a2 => return search(window, n, &text::units(l as *const u16), true),
        // GETSELCOUNT, GETSELITEMS
        0x190 => return if single(style) { NONE } else { on_list(window, |l| l.items.iter().filter(|i| i.selected).count() as Long).unwrap_or(0) },
        0x191 => {
            if single(style) {
                return NONE;
            }
            return on_list(window, |v| v.items.iter().enumerate().filter(|(_, i)| i.selected).take(w as usize).enumerate().map(|(at, (n, _))| put((l as *mut i32).wrapping_add(at), n as i32)).count() as Long).unwrap_or(0);
        }
        // SETTABSTOPS, GETHORIZONTALEXTENT, SETHORIZONTALEXTENT, SETCOLUMNWIDTH
        0x192 => {
            let (unit, _) = dialog::units_of_font(window);
            let tabs = (0..w as usize).map(|n| get((l as *const i32).wrapping_add(n)) * unit / 4).collect();
            on_list(window, |l| l.tabs = tabs);
            return 1;
        }
        0x193 => return on_list(window, |l| l.wide.into()).unwrap_or(0),
        0x194 => {
            on_list(window, |l| l.wide = n);
            list_bars(window);
            return 0;
        }
        0x195 => {
            on_list(window, |l| l.column = n.max(1));
            list_changed(window);
            return 0;
        }
        // SETTOPINDEX, GETITEMRECT, GETITEMDATA, SETITEMDATA
        0x197 => {
            set_top(window, n);
            return 0;
        }
        0x198 => {
            put(l as *mut Place, item_place(window, n));
            return if on_list(window, |l| (n as usize) < l.items.len()) == Some(true) { 1 } else { NONE };
        }
        0x199 => return item(&mut |i| i.data as Long),
        0x19a => return item(&mut |i| {
            i.data = l as Word;
            0
        }),
        // SELITEMRANGE, SETANCHORINDEX, GETANCHORINDEX, SETCARETINDEX, GETCARETINDEX
        0x19b => {
            let (from, to) = unpair(l);
            on_list(window, |v| v.items.iter_mut().enumerate().filter(|(n, _)| (from..=to).contains(&(*n as i32))).for_each(|(_, i)| i.selected = w != 0));
            window::invalidate(window, None, true);
            return 0;
        }
        0x19c => {
            on_list(window, |l| l.anchor = n);
            return 0;
        }
        0x19d => return on_list(window, |l| l.anchor.into()).unwrap_or(0),
        0x19e => {
            on_list(window, |l| l.caret = n);
            bring(window, n);
            window::invalidate(window, None, true);
            return 0;
        }
        0x19f => return on_list(window, |l| l.caret.into()).unwrap_or(0),
        // SETITEMHEIGHT, GETITEMHEIGHT
        0x1a0 => {
            on_list(window, |v| {
                if style & LB_VARIABLE != 0 {
                    if let Some(item) = v.items.get_mut(n as usize) {
                        item.height = (l as i32 & 0xff).max(1);
                    }
                } else {
                    v.height = (l as i32 & 0xff).max(1);
                }
            });
            list_changed(window);
            return 0;
        }
        0x1a1 => return if style & LB_VARIABLE != 0 { item(&mut |i| i.height.into()) } else { on_list(window, |l| l.height.into()).unwrap_or(NONE) },
        // INITSTORAGE, ITEMFROMPOINT
        0x1a8 => return w as Long,
        0x1a9 => {
            let (n, inside) = item_at(window, unpair(l));
            return pair(n, i32::from(!inside));
        }
        _ => {}
    }
    window::default_w(window, what, w, l)
}
/// WM_DELETEITEM for those with data of the program's.
fn deleted(window: Word, n: i32, item: &Entry) {
    if item.data != 0 && !(has_strings(window::style(window)) && window::style(window) & (LB_FIXED | LB_VARIABLE) == 0) {
        let told = (if combo_of(window) != 0 { 3u32 } else { 2 }, measured_id(window) as u32, n as u32, window, item.data);
        #[repr(C)]
        struct Deleted(u32, u32, u32, Word, Word);
        let told = Deleted(told.0, told.1, told.2, told.3, told.4);
        send(owner(window), wm::DELETEITEM, measured_id(window), &raw const told as Long);
    }
}

// Combo boxes: a field or a label, and a list that opens under it.

/// The number of the list in a combo box, as on Windows.
const COMBO_LIST: Word = 1000;
const COMBO_FIELD: Word = 1001;

#[derive(Default)]
struct Combo {
    bars: u32,
    list: Word,
    field: Word,
    font: Word,
    /// Height of the field, and of the list when open.
    height: i32,
    drop: i32,
    open: bool,
    /// What was selected when it opened.
    before: i32,
    wide: i32,
    /// Before the field, for a picture.
    room: i32,
}
fn on_combo<R>(window: Word, f: impl FnOnce(&mut Combo) -> R) -> Option<R> {
    state::<Combo, R>(window, f)
}
const ARROW: i32 = 17;
pub fn combo_field(window: Word) -> Word {
    on_combo(window, |c| c.field).unwrap_or(0)
}
/// As high as it is with its list open.
pub fn combo_drop(window: Word) -> i32 {
    on_combo(window, |c| c.height + c.drop).unwrap_or(0)
}
/// Room for a picture before the field, and how high what it shows is.
pub fn combo_room(window: Word, room: i32, high: i32) {
    on_combo(window, |c| (c.room, c.height) = (room, high + 8));
    combo_lay_out(window);
}
/// Whether this is the field of a list that is open.
pub fn field_open(field: Word) -> bool {
    on_combo(window::get_ancestor(field, 1), |c| c.field == field && c.open) == Some(true)
}
/// A key in the field, if it is one of a list's: whether that took it.
pub fn field_key(field: Word, key: Word) -> bool {
    let parent = window::get_ancestor(field, 1);
    on_combo(parent, |c| c.field == field) == Some(true) && combo_key(parent, key)
}
fn combo_lay_out(window: Word) {
    let (width, height) = window::client_size(window);
    let Some((list, field, own, open, room)) = on_combo(window, |c| (c.list, c.field, c.height, c.open, c.room)) else { return };
    let simple = window::style(window) & 3 == 1;
    let quiet = window::NOZORDER | window::NOACTIVATE;
    if field != 0 {
        window::set_place(field, 0, 3 + room, 3, width - 6 - room - if simple { 0 } else { ARROW }, own - 6, quiet);
    }
    if simple {
        window::set_place(list, 0, 0, own + 1, width, (height - own - 1).max(0), quiet);
    } else if open {
        open_list(window, false);
    }
}
fn combo_font(window: Word, font: Word) {
    let dc = window::get_dc(window);
    if font != 0 {
        gdi::select_object(dc, font);
    }
    let height = gdi::extent(dc, &[0x78]).1.max(1);
    window::release_dc(window, dc);
    let owned = window::style(window) & 0x30 != 0;
    let Some((list, field)) = on_combo(window, |c| {
        c.font = font;
        if !owned || c.height == 0 {
            c.height = height + 8;
        }
        (c.list, c.field)
    }) else { return };
    [list, field].into_iter().filter(|&w| w != 0).for_each(|w| {
        send(w, wm::SETFONT, font, 1);
    });
    let (width, own) = (window::place_of(window).width(), on_combo(window, |c| c.height).unwrap_or(24));
    if window::style(window) & 3 != 1 {
        window::set_place(window, 0, 0, 0, width, own, window::NOMOVE | window::NOZORDER | window::NOACTIVATE);
    }
    combo_lay_out(window);
}
fn open_list(window: Word, first: bool) {
    let Some((list, drop, wide)) = on_combo(window, |c| (c.list, c.drop, c.wide)) else { return };
    let place = window::place_of(window);
    let count = send(list, 0x18b, 0, 0) as i32;
    let step = send(list, 0x1a1, 0, 0).max(1) as i32;
    let style = window::style(window);
    let mut height = drop.max(step + 2);
    // CBS_NOINTEGRALHEIGHT
    if style & 0x400 == 0 {
        height = height.max(if drop < 3 * step { 8 * step + 2 } else { 0 });
        height = (height - 2) / step * step + 2;
    }
    height = height.min((count * step + 2).max(step + 2));
    let screen = window::place_of(window::shown_in(window));
    let y = if place.bottom + height > screen.bottom && place.top - height >= screen.top { place.top - height } else { place.bottom };
    let flags = window::NOACTIVATE | if first { 0x40 } else { window::NOZORDER };
    window::set_place(list, 0, place.left, y, place.width().max(wide), height, flags);
    list_bars(list);
    let chosen = selection(list);
    if chosen >= 0 {
        bring(list, chosen);
    }
}
fn combo_open(window: Word, open: bool) {
    if window::style(window) & 3 == 1 || on_combo(window, |c| c.open) == Some(open) {
        return;
    }
    let Some((list, before)) = on_combo(window, |c| (c.list, c.before)) else { return };
    if open {
        told(window, 7);
        let now = selection(list);
        on_combo(window, |c| (c.open, c.before) = (true, now));
        open_list(window, true);
    } else {
        on_combo(window, |c| c.open = false);
        window::hide(list);
        told(window, 8);
        let _ = before;
    }
    window::invalidate(window, None, true);
}
/// The field shows what is selected in the list.
fn combo_show(window: Word) {
    let Some((list, field)) = on_combo(window, |c| (c.list, c.field)) else { return };
    let chosen = selection(list);
    if field != 0 {
        if chosen >= 0 {
            let text = on_list(list, |l| l.items[chosen as usize].text.clone()).unwrap_or_default();
            let text: Vec<u16> = text.into_iter().chain([0]).collect();
            on_combo(window, |c| c.font);
            window::with(window, |w| w.data = 1);
            send(field, wm::SETTEXT, 0, text.as_ptr() as Long);
            send(field, 0xb1, 0, -1);
            window::with(window, |w| w.data = 0);
        }
    } else {
        window::invalidate(window, None, true);
    }
}
/// The person took something: close the list and tell.
fn combo_take(window: Word, ok: bool) {
    let Some((list, before, open)) = on_combo(window, |c| (c.list, c.before, c.open)) else { return };
    if !open {
        return;
    }
    let now = selection(list);
    if ok {
        combo_show(window);
        // CBN_SELENDOK, CLOSEUP, SELCHANGE
        told(window, 9);
        combo_open(window, false);
        if now != before {
            told(window, 1);
        }
    } else {
        select_one(list, before);
        told(window, 10);
        combo_open(window, false);
    }
}
fn combo_key(window: Word, w: Word) -> bool {
    let Some((list, open)) = on_combo(window, |c| (c.list, c.open)) else { return false };
    let alt = message::key_state(vk::MENU.into()) < 0;
    match w as u16 {
        vk::F4 => combo_open(window, !open),
        vk::UP | vk::DOWN if alt => if open { combo_take(window, true) } else { combo_open(window, true) },
        vk::RETURN if open => combo_take(window, true),
        vk::ESCAPE if open => combo_take(window, false),
        vk::UP | vk::DOWN | vk::PRIOR | vk::NEXT => {
            let before = selection(list);
            list_key(list, w as u16);
            if selection(list) != before {
                combo_show(window);
                told(window, 1);
            }
        }
        vk::HOME | vk::END if window::style(window) & 3 == 3 => {
            let before = selection(list);
            list_key(list, w as u16);
            if selection(list) != before {
                combo_show(window);
                told(window, 1);
            }
        }
        _ => return false,
    }
    true
}
fn draw_combo(window: Word, dc: Word) {
    let all = whole(window);
    let style = window::style(window);
    let Some((list, field, font, height, open)) = on_combo(window, |c| (c.list, c.field, c.font, c.height, c.open)) else { return };
    let gray = style & ws::DISABLED != 0;
    let own = Place { bottom: height.min(all.bottom), ..all };
    let focus = focused() == window || field != 0 && focused() == field;
    gdi::fill_dressed(dc, own, if focus { 0x0078d7 } else { 0x7a7a7a });
    let inner = own.grown(-1, -1);
    if style & 3 != 3 {
        let fill = brush(window, dc, if gray { wm::CTLCOLORSTATIC } else { wm::CTLCOLOREDIT }, 5);
        gdi::fill(dc, inner, fill);
    } else {
        gdi::fill_dressed(dc, inner, if gray { 0xcccccc } else if open { 0xcce4f7 } else { 0xe1e1e1 });
    }
    if style & 3 != 1 {
        scroll::arrow(dc, Place { left: inner.right - ARROW, ..inner }, 1, if gray { 0xa0a0a0 } else { 0x444444 });
    }
    if style & 3 != 3 {
        // What is before the field is drawn by who asked for the room.
        let room = on_combo(window, |c| c.room).unwrap_or(0);
        if room > 0 {
            let place = Place { left: 3, top: 3, right: 3 + room, bottom: own.bottom - 3 };
            let told = DrawItem { kind: 3, id: id(window) as u32, item: selection(list) as u32, action: 1, state: 0x1000, window, dc, place, data: 0 };
            send(window::get_ancestor(window, 1), wm::DRAWITEM, id(window), &raw const told as Long);
        }
        return;
    }
    if font != 0 {
        gdi::select_object(dc, font);
    }
    let place = Place { left: 4, top: 3, right: inner.right - ARROW, bottom: own.bottom - 3 };
    let chosen = selection(list);
    let Some(item) = on_list(list, |l| l.items.get(chosen as usize).filter(|_| chosen >= 0).cloned()).flatten() else {
        if focus {
            gdi::dotted_frame(dc, place);
        }
        return;
    };
    if style & 0x30 != 0 {
        // ODS_COMBOBOXEDIT
        let told = DrawItem { kind: 3, id: id(window) as u32, item: chosen as u32, action: 1, state: item_state(focus && !open, gray, focus && !open) | 0x1000, window, dc, place, data: item.data };
        if focus && !open {
            gdi::set_text_colour(dc, gdi::system(14));
            gdi::set_back_colour(dc, gdi::system(13));
        }
        send(window::get_ancestor(window, 1), wm::DRAWITEM, id(window), &raw const told as Long);
        return;
    }
    gdi::set_back_mode(dc, 1);
    gdi::set_text_colour(dc, gdi::system(if gray { 17 } else { 8 }));
    user::draw_text(dc, &item.text, &mut place.clone(), 0x824);
    if focus && !open {
        gdi::dotted_frame(dc, place.grown(1, 0));
    }
}
pub extern "win64" fn combo(window: Word, what: u32, w: Word, l: Long) -> Long {
    let style = window::style(window);
    let kind = style & 3;
    let (list, field) = on_combo(window, |c| (c.list, c.field)).unwrap_or((0, 0));
    match what {
        wm::NCCREATE => {
            // The bar is the list's, not its own.
            window::with(window, |w| {
                w.state = Some(Box::new(Combo { bars: style & ws::VSCROLL, ..Combo::default() }));
                w.style &= !(ws::VSCROLL | ws::HSCROLL);
            });
        }
        wm::CREATE => {
            let place = window::place_of(window);
            // The height it is made with is that of the open list.
            on_combo(window, |c| c.drop = place.height());
            let sort = if style & 0x100 != 0 { LB_SORT } else { 0 };
            let owned = match style & 0x30 { 0x10 => LB_FIXED, 0x20 => LB_VARIABLE, _ => 0 } | if style & 0x200 != 0 { LB_STRINGS } else { 0 };
            let bars = on_combo(window, |c| c.bars).unwrap_or(0);
            let simple = kind == 1;
            let list = window::make(New {
                ex: 0,
                class: if simple { "ListBox" } else { "ComboLBox" },
                text: &[],
                style: if simple { ws::CHILD | ws::VISIBLE } else { ws::POPUP } | ws::BORDER | 1 | sort | owned | bars | LB_NOINTEGRAL,
                place: (0, 0, place.width(), 100),
                parent: window,
                menu: COMBO_LIST,
                instance: 0,
                with: window,
            });
            if list == 0 {
                return -1;
            }
            window::with(list, |w| w.menu = if simple { COMBO_LIST } else { 0 });
            on_combo(window, |c| c.list = list);
            if style & 0x30 != 0 {
                let mut ask = Measure { kind: 3, id: id(window) as u32, item: u32::MAX, width: 0, height: 16, data: 0 };
                send(window::get_ancestor(window, 1), wm::MEASUREITEM, id(window), &raw mut ask as Long);
                on_combo(window, |c| c.height = ask.height as i32 + 8);
                if style & 0x10 != 0 {
                    on_list(list, |l| l.height = ask.height.clamp(1, 255) as i32);
                }
            }
            if kind != 3 {
                // CBS_AUTOHSCROLL, UPPERCASE, LOWERCASE
                let more = if style & 0x40 != 0 { 0x80 } else { 0 } | if style & 0x2000 != 0 { 8 } else { 0 } | if style & 0x4000 != 0 { 0x10 } else { 0 };
                let field = window::make(New {
                    ex: 0,
                    class: "Edit",
                    text: &text_of(window),
                    style: ws::CHILD | ws::VISIBLE | more | style & ws::DISABLED,
                    place: (0, 0, 10, 10),
                    parent: window,
                    menu: COMBO_FIELD,
                    instance: 0,
                    with: 0,
                });
                on_combo(window, |c| c.field = field);
            }
            combo_font(window, 0);
            return 0;
        }
        wm::DESTROY => {
            window::destroy(list);
        }
        wm::ERASEBKGND => return 1,
        wm::PAINT | wm::PRINTCLIENT => return painted(window, w, |dc| draw_combo(window, dc)),
        wm::WINDOWPOSCHANGING if kind != 1 => {
            // Its own height is that of the field; what is asked for is the
            // height with the open list.
            let at = (l + either(28, 20)) as *mut i32;
            let flags = get((l + either(32, 24)) as *const u32);
            if flags & window::NOSIZE == 0 {
                let asked = get(at);
                let own = on_combo(window, |c| {
                    if asked > c.height && c.height != 0 {
                        c.drop = asked - c.height;
                    }
                    c.height
                }).unwrap_or(0);
                if own != 0 {
                    put(at, own);
                }
            }
            return 0;
        }
        wm::SIZE => {
            combo_lay_out(window);
            window::invalidate(window, None, true);
            return 0;
        }
        wm::SETFONT => {
            combo_font(window, w);
            window::invalidate(window, None, true);
            return 0;
        }
        wm::GETFONT => return on_combo(window, |c| c.font).unwrap_or(0) as Long,
        wm::GETDLGCODE => {
            let open = on_combo(window, |c| c.open) == Some(true);
            let takes = l != 0 && open && { let m = get(l as *const message::Message); m.what == wm::KEYDOWN && matches!(m.w, 13 | 27) };
            return 0x81 | if takes { 4 } else { 0 };
        }
        wm::ENABLE => {
            if field != 0 {
                window::enable_window(field, w as u32);
            }
            window::invalidate(window, None, true);
        }
        wm::SETFOCUS => {
            if field != 0 {
                message::focus(field);
                send(field, 0xb1, 0, -1);
            } else {
                told(window, 3);
                window::invalidate(window, None, true);
            }
            return 0;
        }
        wm::KILLFOCUS => {
            if field == 0 {
                combo_take(window, false);
                told(window, 4);
                window::invalidate(window, None, true);
            }
            return 0;
        }
        wm::LBUTTONDOWN | wm::LBUTTONDBLCLK => {
            message::focus(window);
            if kind != 1 {
                let open = on_combo(window, |c| c.open) == Some(true);
                if open { combo_take(window, false) } else { combo_open(window, true) }
            }
            return 0;
        }
        wm::MOUSEWHEEL => {
            if on_combo(window, |c| c.open) == Some(true) {
                return send(list, what, w, l);
            }
            combo_key(window, if scroll::wheel(w) > 0 { vk::DOWN } else { vk::UP }.into());
            return 0;
        }
        wm::KEYDOWN | wm::SYSKEYDOWN => {
            if combo_key(window, w) {
                return 0;
            }
        }
        wm::CHAR => {
            if kind == 3 {
                let before = selection(list);
                send(list, what, w, l);
                if selection(list) != before {
                    combo_show(window);
                }
            }
            return 0;
        }
        wm::GETTEXT | wm::GETTEXTLENGTH | wm::SETTEXT | wm::CUT | wm::COPY | wm::PASTE | wm::CLEAR => {
            if field != 0 {
                return send(field, what, w, l);
            }
            let chosen = selection(list);
            let text = on_list(list, |l| l.items.get(chosen as usize).filter(|_| chosen >= 0).map(|i| i.text.clone())).flatten().unwrap_or_default();
            return match what {
                wm::GETTEXT => message::give_text(&text, l as *mut u16, w as usize) as Long,
                wm::GETTEXTLENGTH => text.len() as Long,
                _ => 0,
            };
        }
        // From the parts it is made of.
        wm::COMMAND => {
            let code = (w >> 16) as u32;
            let quiet = window::with(window, |w| w.data != 0) == Some(true);
            if l as Word == list && list != 0 {
                match code {
                    1 if kind == 1 => {
                        combo_show(window);
                        told(window, 9);
                        told(window, 1);
                    }
                    1 => combo_take(window, true),
                    2 => told(window, 2),
                    _ => {}
                }
            } else if l as Word == field && field != 0 && !quiet {
                match code {
                    0x100 => {
                        told(window, 3);
                        window::invalidate(window, None, true);
                    }
                    0x200 => {
                        if on_combo(window, |c| c.open) == Some(true) {
                            combo_take(window, false);
                        }
                        told(window, 4);
                        window::invalidate(window, None, true);
                    }
                    // CBN_EDITUPDATE, CBN_EDITCHANGE
                    0x400 => told(window, 6),
                    0x300 => {
                        let text = text_of(field);
                        let found = if text.is_empty() { NONE } else { search(list, -1, &text, true) };
                        select_one(list, found as i32);
                        told(window, 5);
                    }
                    _ => {}
                }
            }
            return 0;
        }
        wm::CTLCOLOREDIT | wm::CTLCOLORLISTBOX | wm::CTLCOLORSTATIC | wm::MEASUREITEM | wm::COMPAREITEM | wm::DELETEITEM | wm::DRAWITEM => {
            return send(window::get_ancestor(window, 1), what, if what < wm::CTLCOLORMSGBOX { id(window) } else { w }, l);
        }
        _ => {}
    }
    // CB_*: most are what the list does.
    let same = match what {
        0x143 => 0x180,
        0x14a => 0x181,
        0x144 => 0x182,
        0x146 => 0x18b,
        0x147 => 0x188,
        0x148 => 0x189,
        0x149 => 0x18a,
        0x14b => 0x184,
        0x14c => 0x18f,
        0x158 => 0x1a2,
        0x150 => 0x199,
        0x151 => 0x19a,
        0x15b => 0x18e,
        0x15c => 0x197,
        0x161 => 0x1a8,
        _ => 0,
    };
    if same != 0 {
        let answer = send(list, same, w, l);
        if what == 0x14b {
            if field != 0 {
                send(field, wm::SETTEXT, 0, [0u16].as_ptr() as Long);
            }
            window::invalidate(window, None, true);
        }
        return answer;
    }
    match what {
        // GETEDITSEL, LIMITTEXT, SETEDITSEL
        0x140 if field != 0 => send(field, 0xb0, w, l),
        0x141 => if field != 0 { send(field, 0xc5, w, 0) + 1 } else { 1 },
        0x142 if field != 0 => {
            let (from, to) = unpair(l);
            send(field, 0xb1, from as Long as Word, to.into()) + 1
        }
        // SELECTSTRING, SETCURSEL
        0x14d => {
            let found = send(list, 0x18c, w, l);
            combo_show(window);
            found
        }
        0x14e => {
            let answer = send(list, 0x186, w, 0);
            if answer < 0 && field != 0 {
                send(field, wm::SETTEXT, 0, [0u16].as_ptr() as Long);
            }
            combo_show(window);
            answer
        }
        // SHOWDROPDOWN, GETDROPPEDCONTROLRECT, GETDROPPEDSTATE
        0x14f => {
            if w != 0 { combo_open(window, true) } else { combo_take(window, true) }
            1
        }
        0x152 => {
            let place = window::place_of(window);
            let drop = on_combo(window, |c| c.drop).unwrap_or(0);
            put(l as *mut Place, Place { bottom: place.bottom + drop, ..place });
            1
        }
        0x157 => on_combo(window, |c| c.open.into()).unwrap_or(0),
        // SETITEMHEIGHT, GETITEMHEIGHT
        0x153 => {
            if w as i32 == -1 {
                on_combo(window, |c| c.height = l as i32 + 8);
                let wide = window::place_of(window).width();
                window::set_place(window, 0, 0, 0, wide, l as i32 + 8, window::NOMOVE | window::NOZORDER | window::NOACTIVATE);
                combo_lay_out(window);
                0
            } else {
                send(list, 0x1a0, w, l)
            }
        }
        0x154 => if w as i32 == -1 { on_combo(window, |c| Long::from(c.height) - 8).unwrap_or(0) } else { send(list, 0x1a1, w, 0) },
        // SETEXTENDEDUI, GETEXTENDEDUI
        0x155 | 0x156 => 0,
        0x15f => on_combo(window, |c| c.wide.into()).unwrap_or(0),
        0x160 => {
            on_combo(window, |c| c.wide = w as i32);
            w as Long
        }
        // GETCOMBOBOXINFO: its size, places, state and three windows.
        0x164 => {
            let height = on_combo(window, |c| c.height).unwrap_or(0);
            let (wide, _) = window::client_size(window);
            let to = l as *mut u8;
            put(to.wrapping_add(4).cast(), Place::new(3, 3, wide - ARROW - 3, height - 3));
            put(to.wrapping_add(20).cast(), Place::new(wide - ARROW - 1, 1, wide - 1, height - 1));
            put(to.wrapping_add(36).cast(), 0u32);
            put(to.wrapping_add(40).cast(), [window, field, list]);
            1
        }
        _ => window::default_w(window, what, w, l),
    }
}
/// GetComboBoxInfo
pub extern "win64" fn combo_info(window: Word, to: *mut u8) -> u32 {
    send(window, 0x164, 0, to as Long) as u32
}

/// What a window is to someone who hears about it: its part, whether it is
/// checked, and what it says besides its text.
pub fn role(class: &str, w: &Window) -> (Option<Role>, bool, Option<String>) {
    let state = w.state.as_ref();
    match class {
        "Button" => {
            let on = state.and_then(|s| s.downcast_ref::<Button>()).is_some_and(|b| b.state & 1 != 0);
            match w.style & 0xf {
                7 => (Some(Role::Label), false, None),
                2..=6 | 9 => (Some(Role::Check), on, None),
                _ => (Some(Role::Button), false, None),
            }
        }
        "Static" => (if w.text.is_empty() { None } else { Some(Role::Label) }, false, None),
        "Edit" => {
            if w.style & 0x20 != 0 { (Some(Role::Password), false, Some(String::new())) } else { (Some(Role::Edit), false, None) }
        }
        "ListBox" | "ComboLBox" => {
            let chosen = state.and_then(|s| s.downcast_ref::<List>()).and_then(|l| l.items.iter().find(|i| i.selected)).map(|i| String::from_utf16_lossy(&i.text));
            (Some(Role::List), false, Some(chosen.unwrap_or_default()))
        }
        "ComboBox" => (Some(Role::List), false, Some(String::from_utf16_lossy(&w.text))),
        "ScrollBar" => (Some(Role::Slider), false, None),
        _ => (None, false, None),
    }
}
