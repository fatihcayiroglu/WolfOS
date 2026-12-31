//! Programs with several documents in one window: MDICLIENT, and what the
//! frame around it and the windows in it do (ADR-0576).

use alloc::{boxed::Box, vec::Vec};

use crate::message::{self, Message, key_state, send, vk};
use crate::raw::{get, maybe};
use crate::window::{self, NOACTIVATE, NOMOVE, NOSIZE, NOZORDER, Proc, Windows, state, wm, ws};
use crate::{Long, Word, gdi, menu, text, user};
use wolfos_winpe::draw::Place;

pub const EX_CHILD: u32 = 0x40;
/// The most the window menu lists.
const LISTED: usize = 9;

const CREATE: u32 = 0x220;
const DESTROY: u32 = 0x221;
const ACTIVATE: u32 = 0x222;
const RESTORE: u32 = 0x223;
const NEXT: u32 = 0x224;
const MAXIMIZE: u32 = 0x225;
const TILE: u32 = 0x226;
const CASCADE: u32 = 0x227;
const ICONS: u32 = 0x228;
const ACTIVE: u32 = 0x229;
const SET_MENU: u32 = 0x230;
const REFRESH_MENU: u32 = 0x234;
const CHILD_ACTIVATE: u32 = 0x22;

/// MDICREATESTRUCT
#[repr(C)]
#[derive(Clone, Copy)]
pub struct New {
    class: Word,
    title: Word,
    owner: Word,
    place: [i32; 4],
    style: u32,
    with: Long,
}
#[derive(Default)]
struct Client {
    /// In the order they were made.
    children: Vec<Word>,
    active: Word,
    /// The menu that lists them, the first one's number, and how many entries are ours.
    menu: Word,
    first: u32,
    listed: usize,
    /// How many were made, for where the next is.
    count: i32,
    /// The frame's own title.
    title: Vec<u16>,
    /// The menu bar with the buttons of a document that fills the frame.
    marked: Word,
}

pub fn classes(windows: &mut Windows) {
    windows.add_class("MDIClient", 0, Proc::own(proc), 0, user::ARROW, gdi::system_brush(13));
}
pub fn is_client(window: Word) -> bool {
    state(window, |_: &mut Client| ()).is_some()
}
/// The MDICLIENT a window is a document in.
pub fn client_of(child: Word) -> Option<Word> {
    let parent = window::with(child, |w| if w.ex & EX_CHILD != 0 { w.parent } else { 0 })?;
    (parent != 0 && is_client(parent)).then_some(parent)
}
pub fn active(client: Word) -> Word {
    state(client, |c: &mut Client| c.active).unwrap_or(0)
}
/// Not a document behind another.
pub fn is_front(window: Word) -> bool {
    client_of(window).is_none_or(|client| active(client) == window)
}
fn is_whole(child: Word) -> bool {
    window::style(child) & ws::MAXIMIZE != 0
}

/// What a document's window is made with: always a child with a title, where
/// the program leaves it open one beside the other.
///
/// What it gives is what the window is told of itself: `[class, title, owner,
/// with]` and the rest as the program has it.
pub fn prepare(client: Word, [class, title, owner, with]: [Word; 4], style: &mut u32, place: &mut (i32, i32, i32, i32), menu: &mut Word) -> New {
    let asked = New { class, title, owner, place: [place.0, place.1, place.2, place.3], style: *style, with: with as Long };
    let (width, height) = window::client_size(client);
    let Some(id) = state(client, |c: &mut Client| {
        c.count += 1;
        c.first + c.children.len() as u32
    }) else { return asked };
    // MDIS_ALLCHILDSTYLES: the program's styles are all it has.
    if window::style(client) & 1 == 0 {
        *style = *style & 0xffff | *style & (ws::VISIBLE | ws::MAXIMIZE | ws::HSCROLL | ws::VSCROLL | ws::CLIPCHILDREN) | ws::CAPTION | ws::SYSMENU | ws::THICKFRAME | ws::VISIBLE | 0x3_0000;
    }
    *style = *style & !ws::POPUP | ws::CHILD | ws::CLIPSIBLINGS;
    *menu = id as Word;
    const DEFAULT: i32 = i32::MIN;
    if place.0 == DEFAULT {
        let step = state(client, |c: &mut Client| (c.count - 1) % 8).unwrap_or(0) * window::CAPTION;
        (place.0, place.1) = (step, step);
    }
    if place.2 == DEFAULT || place.2 == 0 {
        (place.2, place.3) = ((width * 3 / 4).max(120), (height * 3 / 4).max(80));
    }
    asked
}
/// It is there now.
pub fn made(client: Word, child: Word) {
    let before = active(client);
    let whole = is_whole(child) || before != 0 && is_whole(before);
    state(client, |c: &mut Client| c.children.push(child));
    if window::style(child) & ws::VISIBLE != 0 {
        activate(client, child);
    }
    if whole && window::style(child) & ws::VISIBLE != 0 {
        window::show_window_as(child, 3);
    }
    list(client);
}
/// Another one is in front, or none.
fn activate(client: Word, child: Word) {
    let old = active(client);
    if old == child || child != 0 && window::is_enabled(child) == 0 {
        return;
    }
    let whole = old != 0 && is_whole(old);
    state(client, |c: &mut Client| c.active = child);
    if window::is_window(old) != 0 {
        send(old, wm::NCACTIVATE, 0, 0);
        send(old, ACTIVATE, old, child as Long);
    }
    if child != 0 {
        window::set_place(child, 0, 0, 0, 0, 0, NOMOVE | NOSIZE | NOACTIVATE);
        if whole && !is_whole(child) {
            window::show_window_as(child, 3);
        }
        send(child, wm::NCACTIVATE, 1, 0);
        send(child, ACTIVATE, old, child as Long);
        // The keys are its own once they are in the frame at all.
        if window::is_window(child) != 0 && message::active() == window::all().outermost(client) {
            message::focus(child);
        }
    }
    if whole && window::is_window(old) != 0 && old != child {
        window::show_window_as(old, 9);
    }
    titled(client);
    list(client);
}
/// The next one that can be seen, or the one before.
fn after(client: Word, child: Word, back: bool) -> Word {
    let all = state(client, |c: &mut Client| c.children.clone()).unwrap_or_default();
    let Some(n) = all.iter().position(|&w| w == child) else { return all.first().copied().unwrap_or(0) };
    let order = (1..all.len()).map(|by| all[(n + if back { all.len() - by } else { by }) % all.len()]);
    order.into_iter().find(|&w| window::style(w) & (ws::VISIBLE | ws::DISABLED) == ws::VISIBLE).unwrap_or(0)
}
/// A document's window goes away.
fn gone(client: Word, child: Word) {
    if active(client) == child {
        let next = after(client, child, false);
        let whole = is_whole(child);
        state(client, |c: &mut Client| c.active = 0);
        activate(client, next);
        if whole && next != 0 {
            window::show_window_as(next, 3);
        }
    }
    state(client, |c: &mut Client| c.children.retain(|&w| w != child));
    titled(client);
    list(client);
}
/// The frame's title has the name of a document that fills it.
fn titled(client: Word) {
    let frame = window::get_parent(client);
    let child = active(client);
    let Some(mut title) = state(client, |c: &mut Client| c.title.clone()) else { return };
    if child != 0 && is_whole(child) {
        let name = window::with(child, |w| w.text.clone()).unwrap_or_default();
        if !name.is_empty() {
            title.extend(" - [".encode_utf16().chain(name).chain([u16::from(b']')]));
        }
    }
    marks(client, frame, child != 0 && is_whole(child));
    if window::with(frame, |w| w.text != title).unwrap_or(false) {
        title.push(0);
        window::default_w(frame, wm::SETTEXT, 0, title.as_ptr() as Long);
    }
}
/// Such a document has no title of its own: how to make it smaller and to close
/// it is at the end of the frame's menu.
fn marks(client: Word, frame: Word, on: bool) {
    let bar = window::get_menu(frame);
    let Some(old) = state(client, |c: &mut Client| core::mem::replace(&mut c.marked, if on { bar } else { 0 })) else { return };
    let new = if on { bar } else { 0 };
    if old == new {
        return;
    }
    const MARKS: [(Word, &str); 2] = [(0xf120, "\u{25a1}\0"), (0xf060, "\u{d7}\0")];
    for (id, text) in MARKS {
        if menu::is_menu(old) != 0 {
            menu::delete(old, id as u32, 0);
        }
        if new != 0 {
            let text: Vec<u16> = text.encode_utf16().collect();
            menu::append_w(new, 0x4000, id, text.as_ptr() as Word);
        }
    }
    window::draw_menu_bar(frame);
}
/// List the documents at the end of the window menu.
fn list(client: Word) {
    let Some((at, first, listed, children, active)) = state(client, |c: &mut Client| {
        c.children.retain(|&w| window::is_window(w) != 0);
        (c.menu, c.first, c.listed, c.children.clone(), c.active)
    }) else { return };
    for (n, &child) in children.iter().enumerate() {
        window::with(child, |w| w.menu = first as Word + n as Word);
    }
    if at == 0 || menu::is_menu(at) == 0 {
        return;
    }
    const BY_PLACE: u32 = 0x400;
    for _ in 0..listed {
        menu::delete(at, menu::count(at) as u32 - 1, BY_PLACE);
    }
    let seen: Vec<(u32, Word)> = children.iter().enumerate().map(|(n, &w)| (first + n as u32, w)).filter(|(_, w)| window::style(*w) & ws::VISIBLE != 0).take(LISTED).collect();
    if !seen.is_empty() {
        // MF_SEPARATOR
        menu::append_w(at, 0x800, 0, 0);
    }
    for (n, (id, child)) in seen.iter().enumerate() {
        let name = window::with(*child, |w| w.text.clone()).unwrap_or_default();
        let line: Vec<u16> = alloc::format!("&{} ", n + 1).encode_utf16().chain(name.into_iter().flat_map(|unit| core::iter::repeat_n(unit, if unit == u16::from(b'&') { 2 } else { 1 }))).chain([0]).collect();
        menu::append_w(at, if *child == active { 8 } else { 0 }, *id as Word, line.as_ptr() as Word);
    }
    let listed = if seen.is_empty() { 0 } else { seen.len() + 1 };
    state(client, |c: &mut Client| c.listed = listed);
}
/// One behind the other, each a title further, or side by side.
fn arrange(client: Word, side_by_side: bool, flags: Word) {
    let mut seen: Vec<Word> = window::with(client, |w| w.children.clone()).unwrap_or_default();
    seen.retain(|&w| window::style(w) & (ws::VISIBLE | ws::DISABLED) == ws::VISIBLE);
    spread(&seen, window::client_size(client), side_by_side, flags);
}
fn spread(seen: &[Word], (width, height): (i32, i32), side_by_side: bool, flags: Word) {
    for &child in seen {
        if is_whole(child) {
            window::show_window_as(child, 9);
        }
    }
    let count = seen.len() as i32;
    if count == 0 {
        return;
    }
    let set = |child: Word, p: Place| {
        window::set_place(child, 0, p.left, p.top, p.width(), p.height(), NOZORDER | NOACTIVATE);
    };
    if !side_by_side {
        for (n, &child) in seen.iter().rev().enumerate() {
            let at = n as i32 % 8 * window::CAPTION;
            set(child, Place::sized(at, at, width * 3 / 4, height * 3 / 4));
        }
        return;
    }
    // As many columns as rows or one more; MDITILE_HORIZONTAL the other way.
    let columns = (1..).find(|n| n * n > count).unwrap_or(2) - 1;
    let across = flags & 1 != 0;
    for (n, &child) in (0..).zip(seen) {
        // The last columns have what is over.
        let (rows, over) = (count / columns, count % columns);
        let even = (columns - over) * rows;
        let (column, row, rows) = if n < even { (n / rows, n % rows, rows) } else { (columns - over + (n - even) / (rows + 1), (n - even) % (rows + 1), rows + 1) };
        let part = |whole: i32, n: i32, of: i32| (whole * n / of, whole * (n + 1) / of);
        let (x, y) = if across { (part(width, row, rows), part(height, column, columns)) } else { (part(width, column, columns), part(height, row, rows)) };
        set(child, Place::new(x.0, y.0, x.1, y.1));
    }
}
/// `CascadeWindows` and `TileWindows`: those in a window, or a list of them.
fn arranged(parent: Word, flags: u32, place: *const Place, count: u32, list: *const Word, side_by_side: bool) -> u16 {
    let seen: Vec<Word> = if list.is_null() {
        let children = window::with(parent, |w| w.children.clone()).unwrap_or_default();
        children.into_iter().filter(|&w| window::style(w) & ws::VISIBLE != 0).collect()
    } else {
        (0..count as usize).map(|n| get(list.wrapping_add(n))).collect()
    };
    let room = if place.is_null() { if parent == 0 { gdi::screen() } else { window::client_size(parent) } } else { let p = get(place); (p.width(), p.height()) };
    spread(&seen, room, side_by_side, flags as Word);
    seen.len() as u16
}
pub extern "win64" fn cascade(parent: Word, flags: u32, place: *const Place, count: u32, list: *const Word) -> u16 {
    arranged(parent, flags, place, count, list, false)
}
pub extern "win64" fn tile(parent: Word, flags: u32, place: *const Place, count: u32, list: *const Word) -> u16 {
    arranged(parent, flags, place, count, list, true)
}

pub extern "win64" fn proc(window: Word, what: u32, w: Word, l: Long) -> Long {
    match what {
        wm::NCCREATE => {
            let with = get(l as *const window::Create).with;
            // CLIENTCREATESTRUCT
            let (menu, first) = if with == 0 { (0, 0) } else { (get(with as *const Word), get((with as *const Word).wrapping_add(1).cast::<u32>())) };
            let title = window::with(window::get_parent(window), |f| f.text.clone()).unwrap_or_default();
            window::with(window, |v| v.state = Some(Box::new(Client { menu, first, title, ..Client::default() })));
            window::default_w(window, what, w, l)
        }
        CREATE => {
            let new = get(l as *const New);
            window::create_w(EX_CHILD, new.class, new.title, new.style, new.place[0], new.place[1], new.place[2], new.place[3], window, 0, new.owner, new.with as Word) as Long
        }
        DESTROY => {
            if client_of(w) == Some(window) {
                gone(window, w);
                window::destroy(w);
            }
            0
        }
        ACTIVATE => {
            if client_of(w) == Some(window) {
                activate(window, w);
            }
            0
        }
        RESTORE | MAXIMIZE => {
            if client_of(w) == Some(window) {
                activate(window, w);
                window::show_window_as(w, if what == MAXIMIZE { 3 } else { 9 });
            }
            0
        }
        NEXT => {
            let next = after(window, if w == 0 { active(window) } else { w }, l != 0);
            if next != 0 {
                activate(window, next);
            }
            0
        }
        TILE | CASCADE => {
            arrange(window, what == TILE, w);
            1
        }
        // Nothing here becomes an icon.
        ICONS => 0,
        ACTIVE => {
            let one = active(window);
            maybe(l as *mut u32, (one != 0 && is_whole(one)).into());
            one as Long
        }
        SET_MENU => {
            let frame = window::get_parent(window);
            let old = window::get_menu(frame);
            if w != 0 {
                window::set_menu(frame, w);
                titled(window);
            }
            if l != 0 {
                // The list goes from the one menu to the other.
                let before = state(window, |c: &mut Client| (core::mem::replace(&mut c.menu, l as Word), core::mem::take(&mut c.listed)));
                if let Some((menu, listed)) = before.filter(|(menu, _)| menu::is_menu(*menu) != 0) {
                    for _ in 0..listed {
                        menu::delete(menu, menu::count(menu) as u32 - 1, 0x400);
                    }
                }
                list(window);
            }
            old as Long
        }
        REFRESH_MENU => {
            list(window);
            window::get_menu(window::get_parent(window)) as Long
        }
        wm::SETFOCUS => {
            let one = active(window);
            if one != 0 {
                message::focus(one);
            }
            0
        }
        wm::SIZE => {
            let one = active(window);
            if one != 0 && is_whole(one) {
                fill(one);
            }
            0
        }
        _ => window::default_w(window, what, w, l),
    }
}
/// A document that fills its MDICLIENT: its frame is outside.
pub fn fill(child: Word) {
    let Some(client) = client_of(child) else { return };
    let (width, height) = window::client_size(client);
    let Some((place, inner)) = window::with(child, |w| {
        let usual = w.usual_client(w.whole());
        (w.whole(), usual)
    }) else { return };
    let (left, top) = (inner.left, inner.top);
    window::set_place(child, 0, -left, -top, width + left + place.right - inner.right, height + top + place.bottom - inner.bottom, NOZORDER | NOACTIVATE | window::FRAMECHANGED);
}
/// It fills its MDICLIENT now, or no more.
pub fn changed(child: Word) {
    if let Some(client) = client_of(child) {
        titled(client);
    }
}

/// `DefFrameProc`: what is left of the frame's messages.
pub extern "win64" fn frame_w(frame: Word, client: Word, what: u32, w: Word, l: Long) -> Long {
    if client != 0 && is_client(client) {
        match what {
            wm::COMMAND => {
                let id = (w & 0xffff) as u32;
                let child = state(client, |c: &mut Client| id.checked_sub(c.first).and_then(|n| c.children.get(n as usize).copied())).flatten();
                if let Some(child) = child {
                    activate(client, child);
                    return 0;
                }
                // SC_ of a document that fills the frame.
                let one = active(client);
                if id >= 0xf000 && one != 0 && is_whole(one) {
                    return send(one, wm::SYSCOMMAND, w, l);
                }
            }
            wm::SETTEXT => {
                let title = text::units(l as *const u16);
                state(client, |c: &mut Client| c.title = title);
                titled(client);
                return 1;
            }
            wm::SETFOCUS => {
                message::focus(client);
                return 0;
            }
            wm::NCACTIVATE => {
                let one = active(client);
                if one != 0 {
                    send(one, what, w, l);
                }
            }
            wm::SIZE => {
                let (width, height) = window::unpair(l);
                window::set_place(client, 0, 0, 0, width, height, NOZORDER | NOACTIVATE);
            }
            _ => {}
        }
    }
    window::default_w(frame, what, w, l)
}
/// `DefMDIChildProc`: what is left of a document's.
pub extern "win64" fn child_w(child: Word, what: u32, w: Word, l: Long) -> Long {
    let Some(client) = client_of(child) else { return window::default_w(child, what, w, l) };
    match what {
        wm::SETTEXT => {
            let answer = window::default_w(child, what, w, l);
            titled(client);
            list(client);
            return answer;
        }
        wm::SETFOCUS | CHILD_ACTIVATE => activate(client, child),
        wm::MOUSEACTIVATE => {
            let answer = window::default_w(child, what, w, l);
            activate(client, child);
            return answer;
        }
        wm::CLOSE => {
            send(client, DESTROY, child, 0);
            return 0;
        }
        wm::DESTROY => gone(client, child),
        // A second click on the title: WM_NCLBUTTONDBLCLK on HTCAPTION
        0xa3 if w == 2 => {
            send(child, wm::SYSCOMMAND, if is_whole(child) { 0xf120 } else { 0xf030 }, l);
            return 0;
        }
        wm::SYSCOMMAND => match w & 0xfff0 {
            0xf030 => return send(client, MAXIMIZE, child, 0),
            0xf120 => return send(client, RESTORE, child, 0),
            0xf040 | 0xf050 => return send(client, NEXT, child, (w & 0xfff0 == 0xf050).into()),
            // The menu is the frame's.
            0xf100 => return send(window::all().outermost(child), what, w, l),
            _ => {}
        },
        _ => {}
    }
    window::default_w(child, what, w, l)
}
pub extern "win64" fn frame_a(frame: Word, client: Word, what: u32, w: Word, l: Long) -> Long {
    if what == wm::SETTEXT {
        let wide: Vec<u16> = gdi::units_of_a(l as *const u8, -1).into_iter().chain([0]).collect();
        return frame_w(frame, client, what, w, wide.as_ptr() as Long);
    }
    if matches!(what, wm::COMMAND | wm::SETFOCUS | wm::NCACTIVATE | wm::SIZE) {
        return frame_w(frame, client, what, w, l);
    }
    window::default_a(frame, what, w, l)
}
pub extern "win64" fn child_a(child: Word, what: u32, w: Word, l: Long) -> Long {
    message::call_as(Proc::own(child_w), false, child, what, w, l)
}

/// Ctrl-F4 closes the document in front, Ctrl-Tab and Ctrl-F6 go on.
pub extern "win64" fn translate(client: Word, m: *const Message) -> u32 {
    let m = get(m);
    let one = active(client);
    let held = |key: u16| key_state(key.into()) < 0;
    if m.what != wm::KEYDOWN && m.what != wm::SYSKEYDOWN || one == 0 || !held(vk::CONTROL) || held(vk::MENU) {
        return 0;
    }
    let command = match m.w {
        0x73 => 0xf060,
        0x09 | 0x75 => if held(vk::SHIFT) { 0xf050 } else { 0xf040 },
        _ => return 0,
    };
    send(one, wm::SYSCOMMAND, command, 0);
    1
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn create(class: *const u16, title: *const u16, style: u32, x: i32, y: i32, width: i32, height: i32, client: Word, instance: Word, with: Long) -> Word {
    let new = New { class: class as Word, title: title as Word, owner: instance, place: [x, y, width, height], style, with };
    send(client, CREATE, 0, &raw const new as Long) as Word
}
