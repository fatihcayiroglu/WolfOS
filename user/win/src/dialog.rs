//! Dialogs (ADR-0518): made from their templates, the keys that go from one
//! control to the next, and the message box.

use alloc::{boxed::Box, string::String, vec::Vec};
use core::mem;

use crate::{Long, WORD, Word};
use crate::gdi::{self, Font};
use crate::message::{self, Message, call_as, focused, proc_of, send, vk};
use crate::raw::{get, maybe, put};
use crate::thread::set_error;
use crate::window::{self, Call, New, Proc, wm, ws};
use crate::{menu, text, user};
use wolfos_winpe::draw::{Place, Point};
use wolfos_winpe::resource::{self, Name};

/// What only a dialog has. DWLP_MSGRESULT, DLGPROC and USER are in the extra
/// bytes of its window at 0, 8 and 16, as programs know them.
#[derive(Default)]
struct Dialog {
    font: Word,
    unit: Point,
    /// EndDialog was called, and with what.
    over: Option<Long>,
    /// The button Return presses, when none has the keys.
    default: u32,
    /// Who had the keys when it was left.
    kept: Word,
    /// Whether the procedure takes UTF-16.
    wide: bool,
    made: bool,
}
fn with<R>(window: Word, f: impl FnOnce(&mut Dialog) -> R) -> Option<R> {
    window::state::<Dialog, R>(window, f)
}
fn extra(window: Word, at: usize) -> Word {
    window::with(window, |w| w.extra.get(at..at + WORD).map_or(0, |b| Word::from_le_bytes(b.try_into().unwrap_or([0; WORD])))).unwrap_or(0)
}
fn set_extra(window: Word, at: usize, to: Word) {
    window::with(window, |w| {
        if let Some(place) = w.extra.get_mut(at..at + WORD) {
            place.copy_from_slice(&to.to_le_bytes());
        }
    });
}
fn style(window: Word) -> u32 {
    window::style(window)
}
fn code(window: Word) -> Long {
    send(window, wm::GETDLGCODE, 0, 0)
}

/// The average width and the height of a font, as dialogs count them.
fn units(dc: Word) -> Point {
    let letters: Vec<u16> = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz".encode_utf16().collect();
    let (wide, high) = gdi::extent(dc, &letters);
    ((wide / 26 + 1) / 2, high)
}
/// Of the font a control has.
pub fn units_of_font(window: Word) -> Point {
    let dc = window::get_dc(window);
    let font = send(window, wm::GETFONT, 0, 0) as Word;
    if font != 0 {
        gdi::select_object(dc, font);
    }
    let units = units(dc);
    window::release_dc(window, dc);
    units
}
pub extern "win64" fn base_units() -> u32 {
    let dc = window::get_dc(0);
    let (x, y) = units(dc);
    window::release_dc(0, dc);
    (x | y << 16) as u32
}
pub extern "win64" fn map_rect(window: Word, place: *mut Place) -> u32 {
    let Some((x, y)) = with(window, |d| d.unit) else { return 0 };
    let p = get(place);
    let (across, down) = (|v: i32| (v * x + 2) / 4, |v: i32| (v * y + 4) / 8);
    put(place, Place { left: across(p.left), top: down(p.top), right: across(p.right), bottom: down(p.bottom) });
    1
}

// Making them.

/// `template` is read half by half, as nobody says how long it is.
fn make(module: Word, template: *const u8, owner: Word, call: Word, with_: Long, wide: bool) -> Word {
    make_as(module, template, owner, call, with_, wide, false)
}
fn make_as(module: Word, template: *const u8, owner: Word, call: Word, with_: Long, wide: bool, page: bool) -> Word {
    let read = |n: usize| Some(get(template.cast::<u16>().wrapping_add(n)));
    let Some(mut d) = resource::dialog(&read) else {
        set_error(1812);
        return 0;
    };
    if page {
        // DS_MODALFRAME 0x80, WS_THICKFRAME 0x40000; DS_CONTROL 0x400
        d.style = d.style & !(ws::POPUP | ws::CAPTION | ws::SYSMENU | ws::DISABLED | ws::VISIBLE | 0x4_0080) | ws::CHILD | 0x400;
    }
    let font = match &d.font {
        Some((points, weight, italic, face)) => {
            let mut font = Font { height: -(i32::from(*points) * 96 / 72), weight: (*weight).into(), italic: u8::from(*italic), charset: 1, ..Font::default() };
            font.face[..31].iter_mut().zip(face.encode_utf16()).for_each(|(to, unit)| *to = unit);
            gdi::new_font(font)
        }
        None => 0,
    };
    let screen = gdi::compatible_dc(0);
    gdi::select_object(screen, if font != 0 { font } else { gdi::GUI_FONT });
    let unit = units(screen);
    gdi::delete_dc(screen);
    let place = |p: [i16; 4]| {
        let [x, y, w, h] = p.map(i32::from);
        ((x * unit.0 + 2) / 4, (y * unit.1 + 4) / 8, (w * unit.0 + 2) / 4, (h * unit.1 + 4) / 8)
    };
    let (x, y, w, h) = place(d.place);
    let menu = match d.menu {
        Name::None => 0,
        name => menu::load(module, name),
    };
    // DS_* are in the lower half; DS_CONTROL has neither frame nor title.
    let child = d.style & ws::CHILD != 0;
    let mut area = Place::new(0, 0, w, h);
    window::adjust_rect_ex(&mut area, d.style, u32::from(menu != 0), d.ex_style);
    let (mut x, mut y) = (x + area.left, y + area.top);
    if !child {
        if owner != 0 && d.style & 1 == 0 {
            let at = window::client_to_screen(owner, (0, 0));
            (x, y) = (x + at.0, y + at.1);
        }
        if d.style & 0x800 != 0 || owner == 0 {
            // DS_CENTER
            (x, y) = ((gdi::screen().0 - area.width()) / 2, (gdi::screen().1 - area.height()) / 2);
        }
    }
    let class = match &d.class {
        Name::Text(name) => name.clone(),
        _ => "#32770".into(),
    };
    let title: Vec<u16> = d.title.encode_utf16().collect();
    let window = window::make(New {
        ex: d.ex_style | ws::EX_CONTROLPARENT,
        class: &class,
        text: &title,
        style: d.style & !ws::VISIBLE,
        place: (x, y, area.width(), area.height()),
        parent: owner,
        menu,
        instance: module,
        with: 0,
    });
    if window == 0 {
        return 0;
    }
    window::with(window, |v| {
        if v.extra.len() < 30 {
            v.extra.resize(30, 0);
        }
        if v.state.is_none() {
            v.state = Some(Box::new(Dialog::default()));
        }
    });
    with(window, |v| (v.font, v.unit, v.wide) = (font, unit, wide));
    set_extra(window, WORD, call);
    if font != 0 && call != 0 {
        send(window, wm::SETFONT, font, 0);
    }
    for item in &d.items {
        let class = match &item.class {
            Name::Number(n) => match n {
                0x80 => "Button",
                0x81 => "Edit",
                0x82 => "Static",
                0x83 => "ListBox",
                0x84 => "ScrollBar",
                0x85 => "ComboBox",
                _ => "",
            }.into(),
            Name::Text(name) => name.clone(),
            Name::None => String::new(),
        };
        // A number for a title names a picture.
        let title: Vec<u16> = match &item.title {
            Name::Text(text) => text.encode_utf16().collect(),
            Name::Number(n) => alloc::format!("#{n}").encode_utf16().collect(),
            Name::None => Vec::new(),
        };
        let data = item.data.map_or(0, |at| template as Word + at as Word * 2);
        let control = window::make(New {
            ex: item.ex_style | ws::EX_NOPARENTNOTIFY,
            class: &class,
            text: &title,
            style: item.style | ws::CHILD,
            place: place(item.place),
            parent: window,
            menu: item.id.into(),
            instance: module,
            with: data,
        });
        if control == 0 {
            // DS_NOFAILCREATE
            if d.style & 0x10 != 0 {
                continue;
            }
            window::destroy(window);
            return 0;
        }
        if font != 0 {
            send(control, wm::SETFONT, font, 0);
        }
        if class == "Button" && item.style & 0xf == 1 {
            with(window, |v| v.default = item.id);
        }
    }
    with(window, |v| v.made = true);
    let first = next_tab(window, 0, false);
    if call != 0 && send(window, wm::INITDIALOG, first, with_) != 0 && window::is_window(window) != 0 && d.style & 0x400 == 0 {
        let first = next_tab(window, 0, false);
        if first != 0 {
            with(window, |v| v.kept = first);
            // The keys go there when it is seen; and at once if it is already.
            if window::is_visible(window) != 0 || child {
                go(first);
            }
        }
    } else if focused() != 0 && window::is_child(window, focused()) != 0 {
        with(window, |v| v.kept = focused());
    }
    if window::is_window(window) == 0 {
        return 0;
    }
    if d.style & ws::VISIBLE != 0 && with(window, |v| v.over.is_none()) == Some(true) {
        window::show_window_as(window, 5);
    }
    window
}
/// The keys go to a control, all of what is in a field selected.
fn go(control: Word) {
    if code(control) & 8 != 0 {
        send(control, 0xb1, 0, -1);
    }
    message::focus(control);
}
fn template(module: Word, name: Name) -> Option<*const u8> {
    let found = user::resource(module, &Name::Number(resource::DIALOG), &name);
    if found.is_none() {
        // ERROR_RESOURCE_NAME_NOT_FOUND
        set_error(1814);
    }
    found.map(<[u8]>::as_ptr)
}
/// Run a dialog until it is ended.
fn run(module: Word, template: Option<*const u8>, owner: Word, call: Word, with_: Long, wide: bool) -> Long {
    let Some(template) = template else { return -1 };
    let owner = window::all().outermost(owner);
    let window = make(module, template, owner, call, with_, wide);
    if window == 0 { -1 } else { run_window(window, owner) }
}
fn run_window(window: Word, owner: Word) -> Long {
    let was_on = owner != 0 && window::is_enabled(owner) != 0;
    if with(window, |d| d.over.is_none()) == Some(true) {
        window::show_window_as(window, 5);
        if was_on {
            window::enable_window(owner, 0);
        }
    }
    while with(window, |d| d.over.is_none()) == Some(true) {
        let mut m = message::next_message(0, 0, 0);
        if m.what == wm::QUIT {
            message::post_quit(m.w as u32);
            break;
        }
        // WH_MSGFILTER
        if message::hook(-1, 0, 0, &raw mut m as Long).unwrap_or(0) == 0 && is_message(window, &m) == 0 {
            message::dispatch_own(&m);
        }
    }
    let answer = with(window, |d| d.over).flatten().unwrap_or(0);
    if was_on {
        window::enable_window(owner, 1);
    }
    if window::is_window(window) != 0 {
        if was_on && message::active() == window {
            message::activate(owner, 1);
        }
        window::destroy(window);
    }
    answer
}
pub extern "win64" fn box_a(module: Word, name: Word, owner: Word, call: Word, with: Long) -> Long {
    run(module, template(module, user::name(name, false)), owner, call, with, false)
}
pub extern "win64" fn box_w(module: Word, name: Word, owner: Word, call: Word, with: Long) -> Long {
    run(module, template(module, user::name(name, true)), owner, call, with, true)
}
pub extern "win64" fn box_indirect_a(module: Word, template: *const u8, owner: Word, call: Word, with: Long) -> Long {
    run(module, Some(template), owner, call, with, false)
}
pub extern "win64" fn box_indirect_w(module: Word, template: *const u8, owner: Word, call: Word, with: Long) -> Long {
    run(module, Some(template), owner, call, with, true)
}
pub extern "win64" fn create_a(module: Word, name: Word, owner: Word, call: Word, with: Long) -> Word {
    template(module, user::name(name, false)).map_or(0, |t| make(module, t, owner, call, with, false))
}
pub extern "win64" fn create_w(module: Word, name: Word, owner: Word, call: Word, with: Long) -> Word {
    template(module, user::name(name, true)).map_or(0, |t| make(module, t, owner, call, with, true))
}
pub extern "win64" fn create_indirect_a(module: Word, template: *const u8, owner: Word, call: Word, with: Long) -> Word {
    make(module, template, owner, call, with, false)
}
pub extern "win64" fn create_indirect_w(module: Word, template: *const u8, owner: Word, call: Word, with: Long) -> Word {
    make(module, template, owner, call, with, true)
}
pub extern "win64" fn end(window: Word, answer: Long) -> u32 {
    if with(window, |d| d.over = Some(answer)).is_none() {
        return 0;
    }
    window::hide(window);
    // The loop looks again.
    message::post(window, 0, 0, 0);
    1
}

// The window's own procedure, which asks the dialog's first.

pub extern "win64" fn proc(window: Word, what: u32, w: Word, l: Long) -> Long {
    default(window, what, w, l, true)
}
fn default(window: Word, what: u32, w: Word, l: Long, wide: bool) -> Long {
    if what == wm::NCCREATE {
        window::with(window, |v| {
            if v.state.is_none() {
                v.state = Some(Box::new(Dialog::default()));
            }
        });
        return call_as(Proc::own(window::default_w), wide, window, what, w, l);
    }
    let call = extra(window, WORD);
    if call != 0 {
        set_extra(window, 0, 0);
        let kind = with(window, |d| d.wide).unwrap_or(true);
        // A dialog's procedure answers whether it did something.
        let done = call_as(proc_of(call, kind), wide, window, what, w, l);
        match what {
            wm::CTLCOLORMSGBOX..=wm::CTLCOLORSTATIC | wm::COMPAREITEM | wm::INITDIALOG | 0x2e | 0x2f | 0x37 => {
                if done != 0 {
                    return done;
                }
            }
            _ if done as i32 != 0 => return extra(window, 0) as Long,
            _ => {}
        }
        if window::is_window(window) == 0 {
            return 0;
        }
    }
    match what {
        wm::ERASEBKGND => {
            let brush = send(window, wm::CTLCOLORDLG, w, window as Long) as Word;
            let mut place = Place::default();
            gdi::clip_box(w, &mut place);
            gdi::fill(w, place, if brush == 0 { gdi::system_brush(15) } else { brush });
            1
        }
        wm::SETFONT => {
            with(window, |d| d.font = w);
            0
        }
        wm::GETFONT => with(window, |d| d.font).unwrap_or(0) as Long,
        wm::CLOSE => {
            let cancel = item(window, 2);
            if cancel != 0 && window::is_enabled(cancel) == 0 {
                message::beep();
            } else {
                message::post(window, wm::COMMAND, 2, cancel as Long);
            }
            0
        }
        wm::ACTIVATE => {
            if w & 0xffff != 0 {
                let kept = with(window, |d| d.kept).unwrap_or(0);
                let to = if window::is_window(kept) != 0 && window::is_child(window, kept) != 0 { kept } else { next_tab(window, 0, false) };
                message::focus(if to != 0 { to } else { window });
            } else {
                let now = focused();
                if window::is_child(window, now) != 0 {
                    with(window, |d| d.kept = now);
                }
            }
            0
        }
        wm::SETFOCUS => {
            let to = next_tab(window, 0, false);
            if to != 0 {
                message::focus(to);
            }
            0
        }
        wm::NEXTDLGCTL => {
            let to = if l & 0xffff != 0 { w } else { next_tab(window, focused(), w != 0) };
            if to != 0 {
                go(to);
                mark_default(window, to);
            }
            0
        }
        // DM_GETDEFID, DM_SETDEFID
        0x400 => match with(window, |d| d.default) {
            Some(id) if id != 0 => id as Long | 0x534b_0000,
            _ => 0,
        },
        0x401 => {
            with(window, |d| d.default = w as u32);
            mark_default(window, focused());
            1
        }
        wm::NCDESTROY => {
            let font = with(window, |d| mem::take(&mut d.font)).unwrap_or(0);
            gdi::delete_object(font);
            0
        }
        // A click beside the controls does not take the keys from them.
        wm::LBUTTONDOWN => 0,
        _ => call_as(Proc::own(window::default_w), wide, window, what, w, l),
    }
}
pub extern "win64" fn default_a(window: Word, what: u32, w: Word, l: Long) -> Long {
    default(window, what, w, l, false)
}
pub extern "win64" fn default_w(window: Word, what: u32, w: Word, l: Long) -> Long {
    default(window, what, w, l, true)
}

// Going from control to control.

pub fn item(window: Word, id: i32) -> Word {
    let windows = window::all();
    let Some(w) = windows.all.get(&window) else { return 0 };
    w.children.iter().copied().find(|c| windows.all[c].menu as i32 == id).unwrap_or(0)
}
pub extern "win64" fn get_item(window: Word, id: i32) -> Word {
    let found = item(window, id);
    if found == 0 {
        // ERROR_CONTROL_ID_NOT_FOUND
        set_error(1421);
    }
    found
}
pub extern "win64" fn control_id(window: Word) -> i32 {
    window::with(window, |w| w.menu as i32).unwrap_or(0)
}
/// The controls in the order of the keys, those in panes among them.
fn controls(window: Word) -> Vec<Word> {
    let children = window::with(window, |w| w.children.clone()).unwrap_or_default();
    children.into_iter().flat_map(|c| {
        let pane = window::with(c, |w| w.ex & ws::EX_CONTROLPARENT != 0 && w.style & (ws::VISIBLE | ws::DISABLED) == ws::VISIBLE);
        if pane == Some(true) { controls(c) } else { [c].into() }
    }).collect()
}
fn takes(control: Word, need: u32) -> bool {
    let style = style(control);
    style & (ws::VISIBLE | ws::DISABLED) == ws::VISIBLE && style & need == need
}
fn next_tab(window: Word, from: Word, back: bool) -> Word {
    let all = controls(window);
    let count = all.len();
    let at = all.iter().position(|&c| c == from || window::is_child(c, from) != 0);
    let start = at.unwrap_or(if back { 0 } else { count.wrapping_sub(1) });
    let found = (1..=count).map(|n| all[(start + if back { count * 2 - n } else { n }) % count]).find(|&c| takes(c, ws::TABSTOP));
    // Of radio buttons it is the one that is on.
    found.map_or(0, |c| {
        if code(c) & 0x40 == 0 || send(c, 0xf0, 0, 0) != 0 {
            return c;
        }
        let mut other = c;
        loop {
            other = next_in_group(window, other, 0);
            if other == c || other == 0 {
                return c;
            }
            if code(other) & 0x40 != 0 && send(other, 0xf0, 0, 0) != 0 {
                return other;
            }
        }
    })
}
pub extern "win64" fn next_tab_item(window: Word, from: Word, back: u32) -> Word {
    next_tab(window, from, back != 0)
}
/// The next one between two that begin a group, and around.
pub extern "win64" fn next_in_group(window: Word, from: Word, back: u32) -> Word {
    let all = controls(window);
    let Some(at) = all.iter().position(|&c| c == from) else { return all.first().copied().unwrap_or(0) };
    let begins = |n: usize| style(all[n]) & ws::GROUP != 0;
    let first = (0..=at).rev().find(|&n| begins(n)).unwrap_or(0);
    let end = (at + 1..all.len()).find(|&n| begins(n)).unwrap_or(all.len());
    let count = end - first;
    (1..=count).map(|n| first + (at - first + if back != 0 { count * 2 - n } else { n }) % count).map(|n| all[n]).find(|&c| takes(c, 0)).unwrap_or(from)
}
/// The button Return presses now is drawn as one.
fn mark_default(window: Word, focus: Word) {
    let is_button = |c: Word| code(c) & 0x2010 != 0 && style(c) & 0xf <= 1;
    let usual = with(window, |d| d.default).map_or(0, |id| item(window, id as i32));
    let now = if focus != 0 && is_button(focus) { focus } else { usual };
    for c in controls(window) {
        let want = Word::from(c == now);
        if window::is_window(c) != 0 && code(c) & 0x2010 != 0 && style(c) & 0xf <= 1 && Word::from(style(c) & 0xf) != want {
            send(c, 0xf4, want, 1);
        }
    }
}
/// The control a letter with Alt goes to.
fn by_letter(window: Word, wanted: char) -> Option<Word> {
    let all = controls(window);
    let now = all.iter().position(|&c| c == focused()).map_or(0, |n| n + 1);
    let has = |&c: &Word| {
        // Not the text of a field, and not labels that mean what they say.
        if code(c) & 0x80 != 0 || !takes(c, 0) || code(c) & 0x100 != 0 && style(c) & 0x80 != 0 && style(c) & 0xf != 7 {
            return false;
        }
        let text = window::with(c, |w| w.text.clone()).unwrap_or_default();
        let (plain, mark) = user::without_marks(&text);
        mark.and_then(|n| plain.get(n).copied()).and_then(|u| char::from_u32(u.into())).and_then(|c| c.to_lowercase().next()) == Some(wanted)
    };
    let count = all.len();
    (0..count).map(|n| (now + n) % count).find(|&n| has(&all[n])).map(|n| all[n])
}
fn press(window: Word, control: Word, id: u32) {
    if control != 0 && window::is_enabled(control) == 0 {
        message::beep();
        return;
    }
    send(window, wm::COMMAND, id.into(), control as Long);
}
pub extern "win64" fn is_message(window: Word, m: *const Message) -> u32 {
    let m = get(m);
    if m.window != window && window::is_child(window, m.window) == 0 || window::is_window(window) == 0 {
        return 0;
    }
    let wants = |m: &Message| send(m.window, wm::GETDLGCODE, m.w, m as *const Message as Long);
    let shift = message::key_state(vk::SHIFT.into()) < 0;
    match m.what {
        wm::KEYDOWN => {
            let wants = wants(&m);
            // DLGC_WANTALLKEYS
            if wants & 4 != 0 {
                message::dispatch_own(&m);
                return 1;
            }
            match m.w as u16 {
                vk::TAB if wants & 2 == 0 && message::key_state(vk::CONTROL.into()) >= 0 => {
                    send(window, wm::NEXTDLGCTL, shift.into(), 0);
                    return 1;
                }
                key @ (vk::LEFT | vk::UP | vk::RIGHT | vk::DOWN) if wants & 1 == 0 => {
                    let back = matches!(key, vk::LEFT | vk::UP);
                    let to = next_in_group(window, m.window, back.into());
                    if to != 0 && to != m.window {
                        go(to);
                        mark_default(window, to);
                        // Radio buttons are chosen by going to them.
                        if code(to) & 0x40 != 0 && style(to) & 0xf == 9 {
                            send(to, 0xf5, 0, 0);
                        }
                    }
                    return 1;
                }
                vk::RETURN => {
                    let now = focused();
                    if now != 0 && code(now) & 0x2010 != 0 && style(now) & 0xf <= 1 {
                        press(window, now, control_id(now) as u32);
                        return 1;
                    }
                    let id = send(window, 0x400, 0, 0);
                    let id = if id >> 16 & 0xffff == 0x534b { id as u32 & 0xffff } else { 1 };
                    press(window, item(window, id as i32), id);
                    return 1;
                }
                vk::ESCAPE => {
                    press(window, item(window, 2), 2);
                    return 1;
                }
                _ => {}
            }
        }
        wm::SYSCHAR | wm::CHAR => {
            // Without Alt only where no text is written.
            let wants = if m.what == wm::CHAR { wants(&m) } else { 0 };
            if m.what == wm::CHAR && (wants & 0x84 != 0 || m.w <= 32) {
                message::dispatch_own(&m);
                return 1;
            }
            let letter = char::from_u32(m.w as u32).and_then(|c| c.to_lowercase().next());
            if let Some(found) = letter.and_then(|c| by_letter(window, c)) {
                let kind = code(found);
                if kind & 0x100 != 0 {
                    // A label stands for what comes after it.
                    let all = controls(window);
                    let at = all.iter().position(|&c| c == found).unwrap_or(0);
                    if let Some(&to) = all[at + 1..].iter().find(|&&c| takes(c, 0) && code(c) & 0x100 == 0) {
                        go(to);
                        mark_default(window, to);
                    }
                } else {
                    message::focus(found);
                    mark_default(window, found);
                    if kind & 0x2050 != 0 {
                        send(found, 0xf5, 0, 0);
                    }
                }
                return 1;
            }
            if m.what == wm::CHAR {
                return 1;
            }
        }
        _ => {}
    }
    message::dispatch_own(&m);
    1
}

// Asking controls by their numbers.

pub extern "win64" fn send_item_a(window: Word, id: i32, what: u32, w: Word, l: Long) -> Long {
    match get_item(window, id) {
        0 => 0,
        item => message::send_a(item, what, w, l),
    }
}
pub extern "win64" fn send_item_w(window: Word, id: i32, what: u32, w: Word, l: Long) -> Long {
    match get_item(window, id) {
        0 => 0,
        item => send(item, what, w, l),
    }
}
pub extern "win64" fn set_item_text_a(window: Word, id: i32, text: *const u8) -> u32 {
    send_item_a(window, id, wm::SETTEXT, 0, text as Long) as u32
}
pub extern "win64" fn set_item_text_w(window: Word, id: i32, text: *const u16) -> u32 {
    send_item_w(window, id, wm::SETTEXT, 0, text as Long) as u32
}
pub extern "win64" fn get_item_text_a(window: Word, id: i32, to: *mut u8, room: i32) -> u32 {
    if room > 0 {
        maybe(to, 0);
    }
    send_item_a(window, id, wm::GETTEXT, room.max(0) as Word, to as Long) as u32
}
pub extern "win64" fn get_item_text_w(window: Word, id: i32, to: *mut u16, room: i32) -> u32 {
    if room > 0 {
        maybe(to, 0);
    }
    send_item_w(window, id, wm::GETTEXT, room.max(0) as Word, to as Long) as u32
}
pub extern "win64" fn set_item_int(window: Word, id: i32, value: u32, signed: u32) -> u32 {
    let text = if signed != 0 { alloc::format!("{}", value as i32) } else { alloc::format!("{value}") };
    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    set_item_text_w(window, id, text.as_ptr())
}
pub extern "win64" fn get_item_int(window: Word, id: i32, fine: *mut u32, signed: u32) -> u32 {
    let mut text = [0u16; 64];
    get_item_text_w(window, id, text.as_mut_ptr(), 64);
    let text = text::wide(text.as_ptr());
    let text = text.trim();
    let end = text.char_indices().find(|&(n, c)| !(c.is_ascii_digit() || n == 0 && c == '-')).map_or(text.len(), |(n, _)| n);
    let value = if signed != 0 { text[..end].parse::<i32>().ok().map(|v| v as u32) } else { text[..end].parse().ok() };
    maybe(fine, value.is_some().into());
    value.unwrap_or(0)
}
pub extern "win64" fn check(window: Word, id: i32, to: u32) -> u32 {
    send_item_w(window, id, 0xf1, to.into(), 0);
    1
}
pub extern "win64" fn is_checked(window: Word, id: i32) -> u32 {
    send_item_w(window, id, 0xf0, 0, 0) as u32
}
pub extern "win64" fn check_radio(window: Word, first: i32, last: i32, which: i32) -> u32 {
    (first..=last).map(|id| (id, item(window, id))).filter(|(_, c)| *c != 0 && code(*c) & 0x40 != 0).for_each(|(id, c)| {
        send(c, 0xf1, Word::from(id == which), 0);
    });
    1
}

// The message box.

/// A dialog of our own: the window, not seen yet, and whom it belongs to.
pub fn frame(owner: Word, title: &str, size: Point, call: Call) -> (Word, Word) {
    let mut area = Place::new(0, 0, size.0, size.1);
    let frame = ws::POPUP | ws::CAPTION | ws::SYSMENU | ws::DLGFRAME;
    window::adjust_rect_ex(&mut area, frame, 0, 0);
    let owner = if owner == 0 { 0 } else { window::all().outermost(owner) };
    let title: Vec<u16> = title.encode_utf16().collect();
    let window = window::make(New {
        ex: ws::EX_CONTROLPARENT,
        class: "#32770",
        text: &title,
        style: frame,
        place: ((gdi::screen().0 - area.width()) / 2, (gdi::screen().1 - area.height()) / 2, area.width(), area.height()),
        parent: owner,
        menu: 0,
        instance: 0,
        with: 0,
    });
    if window != 0 {
        window::with(window, |w| w.extra.resize(30, 0));
        set_extra(window, WORD, call as usize as Word);
        with(window, |d| (d.unit, d.wide) = ((7, 13), true));
    }
    (window, owner)
}
pub fn part(window: Word, class: &str, text: &[u16], style: u32, place: (i32, i32, i32, i32), id: Word) -> Word {
    let ex = if matches!(class, "Edit" | "SysListView32" | "ListBox") { ws::EX_CLIENTEDGE } else { 0 };
    let control = window::make(New { ex, class, text, style: style | ws::CHILD | ws::VISIBLE, place, parent: window, menu: id, instance: 0, with: 0 });
    send(control, wm::SETFONT, gdi::GUI_FONT, 0);
    control
}
/// The template of a dialog in a module.
pub fn template_of(module: Word, name: Word, wide: bool) -> Option<*const u8> {
    template(module, user::name(name, wide))
}
/// A page of a sheet: its template says nothing of frames then.
pub fn make_page(module: Word, template: *const u8, sheet: Word, call: Word, with_: Long, wide: bool) -> Word {
    make_as(module, template, sheet, call, with_, wide, true)
}
/// What the system asks for of a dialog's font: `units`.
pub fn units_of_text() -> Point {
    let screen = gdi::compatible_dc(0);
    gdi::select_object(screen, gdi::GUI_FONT);
    let unit = units(screen);
    gdi::delete_dc(screen);
    unit
}
/// What a dialog's procedure answers to a message: DWLP_MSGRESULT.
pub fn set_answer(window: Word, answer: Long) {
    set_extra(window, 0, answer as Word);
}
/// Run one until `end`; `first` has the keys, `default` is what Return presses.
pub fn run_frame((window, owner): (Word, Word), first: Word, default: u32) -> Long {
    with(window, |d| (d.default, d.kept) = (default, first));
    run_window(window, owner)
}
/// Whether its procedure takes UTF-16; None for a window that is no dialog.
pub fn is_wide(window: Word) -> Option<bool> {
    with(window, |d| d.wide)
}

/// Shows a text, and answers which button: IDOK 1 to IDCONTINUE 11.
pub fn message_box(owner: Word, words: &str, title: &str, kind: u32) -> i32 {
    let of = |all: &[(&str, i32)]| all.iter().map(|(text, id)| (String::from(*text), *id)).collect::<Vec<_>>();
    static BUTTONS: [&[(&str, i32)]; 7] = [
        &[("OK", 1)],
        &[("OK", 1), ("Cancel", 2)],
        &[("&Abort", 3), ("&Retry", 4), ("&Ignore", 5)],
        &[("&Yes", 6), ("&No", 7), ("Cancel", 2)],
        &[("&Yes", 6), ("&No", 7)],
        &[("&Retry", 4), ("Cancel", 2)],
        &[("Cancel", 2), ("&Try Again", 10), ("&Continue", 11)],
    ];
    let Some(buttons) = BUTTONS.get(kind as usize & 0xf) else {
        set_error(crate::files::error::INVALID_PARAMETER);
        return 0;
    };
    question(owner, words, title, kind & 0x70, &of(buttons), (kind >> 8 & 0xf) as usize)
}
/// The same with any buttons, `default` the one that Return presses: its number.
pub fn question(owner: Word, words: &str, title: &str, kind: u32, buttons: &[(String, i32)], default: usize) -> i32 {
    let text: Vec<u16> = words.encode_utf16().collect();
    let dc = gdi::compatible_dc(0);
    gdi::select_object(dc, gdi::GUI_FONT);
    let sign = kind & 0x70 != 0;
    let mut size = Place::new(0, 0, 420, 0);
    user::draw_text(dc, &text, &mut size, 0xc50);
    gdi::delete_dc(dc);
    let left = if sign { 60 } else { 14 };
    // A button is as wide as what is on it, and 80 pixels at least.
    let wide = |text: &str| (crate::common::measure(gdi::GUI_FONT, &text.encode_utf16().collect::<Vec<u16>>()).0 + 20).clamp(80, 400);
    let line = buttons.iter().map(|(text, _)| wide(text) + 8).sum::<i32>() + 20;
    let width = (left + size.width() + 20).max(line).max(160);
    let tall = size.height().max(if sign { 32 } else { 0 });
    let (window, owner) = frame(owner, title, (width, 22 + tall + 22 + 44), box_proc);
    if window == 0 {
        return 0;
    }
    let part = |class: &str, text: &[u16], style: u32, place: (i32, i32, i32, i32), id: Word| part(window, class, text, style, place, id);
    if sign {
        let icon = part("Static", &[], 3, (14, 20, 32, 32), 20);
        send(icon, 0x170, user::standard_icon(match kind & 0x70 { 0x10 => 32513, 0x20 => 32514, 0x30 => 32515, _ => 32516 }), 0);
    }
    part("Static", &text, 0x80, (left, 22 + (tall - size.height()) / 2, size.width() + 4, size.height()), 0xffff);
    let mut x = width - line + 12;
    for (n, (text, id)) in buttons.iter().enumerate() {
        let first = n == default.min(buttons.len() - 1);
        let units: Vec<u16> = text.encode_utf16().collect();
        let button = part("Button", &units, ws::TABSTOP | u32::from(first) | if n == 0 { ws::GROUP } else { 0 }, (x, 44 + tall + 9, wide(text), 26), *id as Word);
        if first {
            with(window, |d| (d.default, d.kept) = (*id as u32, button));
        }
        x += wide(text) + 8;
    }
    // Esc does nothing where nothing can be cancelled; a single OK is that.
    window::with(window, |w| w.data = Long::from(buttons.len() == 1) | Long::from(buttons.iter().any(|b| b.1 == 2)) << 1);
    let answer = run_window(window, owner) as i32;
    if answer == 0 { 1 } else { answer }
}
extern "win64" fn box_proc(window: Word, what: u32, w: Word, _l: Long) -> Long {
    if what == wm::COMMAND {
        let id = w as Long & 0xffff;
        let can = window::with(window, |w| w.data).unwrap_or(0);
        if id != 2 || can & 2 != 0 {
            end(window, id);
        } else if can & 1 != 0 {
            end(window, 1);
        }
        return 1;
    }
    0
}
pub extern "win64" fn box_text_a(owner: Word, words: *const u8, title: *const u8, kind: u32) -> i32 {
    message_box(owner, &text::narrow(words), &text::maybe_narrow(title).unwrap_or("Error".into()), kind)
}
pub extern "win64" fn box_text_w(owner: Word, words: *const u16, title: *const u16, kind: u32) -> i32 {
    message_box(owner, &text::wide(words), &text::maybe_wide(title).unwrap_or("Error".into()), kind)
}
pub extern "win64" fn box_text_ex_a(owner: Word, words: *const u8, title: *const u8, kind: u32, _language: u16) -> i32 {
    box_text_a(owner, words, title, kind)
}
pub extern "win64" fn box_text_ex_w(owner: Word, words: *const u16, title: *const u16, kind: u32, _language: u16) -> i32 {
    box_text_w(owner, words, title, kind)
}
/// MSGBOXPARAMSW: size, owner, module, text, title, kind, …
pub extern "win64" fn box_indirect(from: *const Word) -> i32 {
    let word = |n: usize| get(from.wrapping_add(n));
    let part = |at: Word, or: &str| if at == 0 { or.into() } else if at >> 16 == 0 { user::string(word(2), at as u32).map_or(String::new(), |s| String::from_utf16_lossy(&s)) } else { text::wide(at as *const u16) };
    message_box(word(1), &part(word(3), ""), &part(word(4), "Error"), word(5) as u32)
}
