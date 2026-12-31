//! A field with a list whose entries have pictures and steps to the right
//! (`ComboBoxEx32`, ADR-0573): an ordinary one inside, which this draws.

use alloc::{boxed::Box, vec::Vec};
use core::mem;

use crate::{Long, Word, control, either, gdi, pages, sign, user};
use crate::common::{self, Head, Look, head, tell, text_at, text_to, use_font, wide_parent};
use crate::message::{self, send, vk};
use crate::raw::{get, put};
use crate::user::DrawItem;
use crate::window::{self, New, Proc, Windows, state, wm, ws};
use wolfos_winpe::draw::Place;

pub fn classes(windows: &mut Windows) {
    windows.add_class("ComboBoxEx32", 11, Proc::own(boxed), 0, sign::ARROW, 0);
}

/// One entry; `image` and the others are -1 for "ask the program".
#[derive(Clone)]
struct Entry {
    text: Vec<u16>,
    image: i32,
    chosen: i32,
    over: i32,
    indent: i32,
    data: Long,
}
impl Default for Entry {
    fn default() -> Self {
        Self { text: Vec::new(), image: -1, chosen: -1, over: 0, indent: 0, data: 0 }
    }
}
#[derive(Default)]
struct Boxed {
    inside: Word,
    images: Word,
    /// CBES_EX_*
    ex: u32,
    entries: Vec<Entry>,
    /// What the field shows: an entry of its own.
    shown: Entry,
    changed: bool,
    writes: bool,
}
fn on<R>(window: Word, f: impl FnOnce(&mut Boxed) -> R) -> Option<R> {
    state::<Boxed, R>(window, f)
}
fn inside(window: Word) -> Word {
    on(window, |b| b.inside).unwrap_or(0)
}
fn field(window: Word) -> Word {
    control::combo_field(inside(window))
}
/// Room for a picture, if there are any.
fn picture(window: Word) -> (i32, i32) {
    let images = on(window, |b| if b.ex & 1 != 0 { 0 } else { b.images }).unwrap_or(0);
    let (mut x, mut y) = (0, 0);
    if images != 0 {
        common::list_size(images, &mut x, &mut y);
    }
    (x, y)
}

/// COMBOBOXEXITEM: mask 0, which 8, text 16, room 24, picture 28, when chosen
/// 32, over it 36, steps 40, data 48.
fn read(from: *const u8, to: &mut Entry, wide: bool) {
    let mask = get(from.cast::<u32>());
    let word = |long: usize, short: usize| get(from.wrapping_add(either(long, short)).cast::<i32>());
    if mask & 1 != 0 { to.text = text_at(get(from.wrapping_add(either(16, 8)).cast()), wide) }
    if mask & 2 != 0 { to.image = word(28, 16) }
    if mask & 4 != 0 { to.chosen = word(32, 20) }
    if mask & 8 != 0 { to.over = word(36, 24) }
    if mask & 0x10 != 0 { to.indent = word(40, 28) }
    if mask & 0x20 != 0 { to.data = get(from.wrapping_add(either(48, 32)).cast()) }
}
fn write(to: *mut u8, from: &Entry, wide: bool) {
    let mask = get(to.cast::<u32>());
    let place = |long: usize, short: usize| to.wrapping_add(either(long, short));
    if mask & 1 != 0 {
        let room = get(place(24, 12).cast::<i32>()).max(0) as usize;
        text_to(&from.text, get(place(16, 8).cast()), room, wide);
    }
    if mask & 2 != 0 { put(place(28, 16).cast(), from.image) }
    if mask & 4 != 0 { put(place(32, 20).cast(), from.chosen) }
    if mask & 8 != 0 { put(place(36, 24).cast(), from.over) }
    if mask & 0x10 != 0 { put(place(40, 28).cast(), from.indent) }
    if mask & 0x20 != 0 { put(place(48, 32).cast(), from.data) }
}
fn which(at: *const u8) -> Long {
    get(at.wrapping_add(either(8, 4)).cast())
}
/// Write in the field without telling anybody that somebody did.
fn set_field(window: Word, text: &[u16]) {
    let text: Vec<u16> = text.iter().copied().chain([0]).collect();
    on(window, |b| b.writes = true);
    let field = field(window);
    if field != 0 {
        send(field, wm::SETTEXT, 0, text.as_ptr() as Long);
    }
    on(window, |b| (b.writes, b.changed) = (false, false));
    window::invalidate(inside(window), None, true);
}
/// The field shows the entry that was chosen.
fn show_chosen(window: Word) {
    let chosen = send(inside(window), 0x147, 0, 0);
    let entry = on(window, |b| b.entries.get(chosen as usize).cloned()).flatten();
    if let Some(entry) = entry {
        on(window, |b| (b.shown, b.changed) = (entry, false));
        window::invalidate(inside(window), None, true);
    }
}
fn insert(window: Word, from: *const u8, wide: bool) -> Long {
    let mut entry = Entry::default();
    read(from, &mut entry, wide);
    let at = which(from);
    let text: Vec<u16> = entry.text.iter().copied().chain([0]).collect();
    // CB_INSERTSTRING
    let at = send(inside(window), 0x14a, at as Word, text.as_ptr() as Long);
    if at >= 0 {
        on(window, |b| {
            let at = (at as usize).min(b.entries.len());
            b.entries.insert(at, entry);
        });
    }
    at
}
fn set(window: Word, from: *const u8, wide: bool) -> Long {
    let at = which(from);
    if at == -1 {
        let text = on(window, |b| {
            read(from, &mut b.shown, wide);
            b.shown.text.clone()
        }).unwrap_or_default();
        if get(from.cast::<u32>()) & 1 != 0 {
            set_field(window, &text);
        }
        window::invalidate(inside(window), None, true);
        return 1;
    }
    let done = on(window, |b| b.entries.get_mut(at as usize).map(|entry| read(from, entry, wide))).flatten().is_some();
    window::invalidate(inside(window), None, true);
    done.into()
}

/// CBEN_ENDEDIT: what the person wrote, and why it is over: the keys went
/// elsewhere 1, Return 2, Escape 3, the list was opened 4.
fn ended(window: Word, why: u32) -> Long {
    let own = field(window);
    let mut text = [0u16; 260];
    send(own, wm::GETTEXT, 260, text.as_mut_ptr() as Long);
    let count = text.iter().position(|&unit| unit == 0).unwrap_or(259);
    let changed = on(window, |b| mem::replace(&mut b.changed, false)).unwrap_or(false);
    let chosen = send(inside(window), 0x147, 0, 0) as i32;
    if wide_parent(window) {
        #[repr(C)]
        struct Told(Head, u32, i32, [u16; 260], u32);
        return tell(window, &mut Told(head(window, -806), changed.into(), chosen, text, why));
    }
    #[repr(C)]
    struct Told(Head, u32, i32, [u8; 260], u32);
    let mut told = Told(head(window, -805), changed.into(), chosen, [0; 260], why);
    text_to(&text[..count], told.3.as_mut_ptr() as Word, 260, false);
    tell(window, &mut told)
}
/// Before the field's own procedure.
extern "win64" fn keys(own: Word, what: u32, w: Word, l: Long, _id: Word, window: Word) -> Long {
    match what {
        wm::KEYDOWN if matches!(w as u16, vk::RETURN | vk::ESCAPE) && send(inside(window), 0x157, 0, 0) == 0 => {
            if ended(window, if w as u16 == vk::RETURN { 2 } else { 3 }) == 0 {
                show_text(window);
            }
            return 0;
        }
        wm::CHAR if matches!(w, 13 | 27) => return 0,
        wm::GETDLGCODE if l != 0 => {
            let message = get(l as *const message::Message);
            if message.what == wm::KEYDOWN && matches!(message.w as u16, vk::RETURN | vk::ESCAPE) {
                return pages::go_on(own, what, w, l) | 4;
            }
        }
        _ => {}
    }
    pages::go_on(own, what, w, l)
}
/// Escape and a refused text: what was there before is there again.
fn show_text(window: Word) {
    window::invalidate(inside(window), None, true);
}

/// A picture that the program tells only when it is asked (CBEN_GETDISPINFO).
fn asked(window: Word, n: Long, entry: &Entry, chosen: bool) -> i32 {
    let image = if chosen && entry.chosen >= 0 { entry.chosen } else { entry.image };
    if image != -1 {
        return image;
    }
    let mut record = [0u8; 24 + 56];
    let at = record.as_mut_ptr();
    let start = at.wrapping_add(size_of::<Head>());
    put(at.cast(), head(window, if wide_parent(window) { -807 } else { -800 }));
    put(start.cast(), 2u32);
    put(start.wrapping_add(either(8, 4)).cast(), n);
    put(start.wrapping_add(either(28, 16)).cast(), -1i32);
    put(start.wrapping_add(either(48, 32)).cast(), entry.data);
    tell(window, &mut record);
    get(record.as_ptr().wrapping_add(size_of::<Head>() + either(28, 16)).cast())
}
fn draw(window: Word, item: &DrawItem) {
    let in_field = item.state & 0x1000 != 0;
    let n = item.item as i32;
    let entry = on(window, |b| if in_field { Some(b.shown.clone()) } else { b.entries.get(n as usize).cloned() }).flatten();
    let Some(entry) = entry else { return };
    let chosen = item.state & 1 != 0;
    let written = in_field && field(window) != 0;
    if !written {
        gdi::fill_dressed(item.dc, item.place, if chosen { 0x0078d7 } else { 0xffffff });
    }
    let (images, size) = (on(window, |b| b.images).unwrap_or(0), picture(window));
    let mut x = item.place.left + 1;
    if size.0 > 0 {
        // In the list a step is ten points wide.
        x += if in_field { 0 } else { entry.indent.max(0) * 10 };
        let image = asked(window, if in_field { -1 } else { n.into() }, &entry, chosen);
        if image >= 0 {
            common::draw_from(images, image & 0xffff, item.dc, (x, (item.place.top + item.place.bottom - size.1) / 2), Look::Plain);
        }
        x += size.0 + 4;
    }
    // The field writes its text itself.
    if !written {
        use_font(item.dc, send(inside(window), wm::GETFONT, 0, 0) as Word);
        gdi::set_text_colour(item.dc, gdi::system(if chosen { 14 } else { 8 }));
        user::draw_text(item.dc, &entry.text, &mut Place { left: x, ..item.place }, 0x824);
    }
}

fn make_inside(window: Word) -> bool {
    let (style, place) = (window::style(window), window::place_of(window));
    // CBS_*: which kind, how wide a text may get, and small or large letters.
    let kept = style & (3 | 0x40 | 0x400 | ws::VSCROLL | ws::DISABLED);
    let made = window::make(New {
        ex: 0,
        class: "ComboBox",
        text: &[],
        // CBS_OWNERDRAWFIXED, CBS_HASSTRINGS
        style: ws::CHILD | ws::VISIBLE | 0x210 | kept,
        place: (0, 0, place.width(), place.height()),
        parent: window,
        menu: control::id(window),
        instance: 0,
        with: 0,
    });
    on(window, |b| b.inside = made);
    let field = field(window);
    if field != 0 {
        pages::put_before(field, keys as *const () as Word, 1, window);
    }
    fit(window);
    made != 0
}
/// It is as high as the field inside, which is as wide as it.
fn fit(window: Word) {
    let (own, own_flags) = (inside(window), window::NOZORDER | window::NOACTIVATE);
    if own == 0 {
        return;
    }
    let (size, high) = (picture(window), common::line(send(own, wm::GETFONT, 0, 0) as Word));
    control::combo_room(own, if size.0 > 0 { size.0 + 4 } else { 0 }, size.1.max(high));
    let (width, _) = window::client_size(window);
    let drop = control::combo_drop(own);
    window::set_place(own, 0, 0, 0, width, drop, own_flags);
    let inner = window::place_of(own).height();
    let place = window::place_of(window);
    let frame = place.height() - window::client_size(window).1;
    if place.height() != inner + frame && window::style(window) & 3 != 1 {
        window::set_place(window, 0, 0, 0, place.width(), inner + frame, own_flags | window::NOMOVE);
    }
}

extern "win64" fn boxed(window: Word, what: u32, w: Word, l: Long) -> Long {
    let own = inside(window);
    match what {
        wm::NCCREATE => {
            window::with(window, |v| v.state = Some(Box::new(Boxed::default())));
        }
        wm::CREATE => return if make_inside(window) { 0 } else { -1 },
        wm::ERASEBKGND => return 1,
        wm::SIZE => {
            fit(window);
            return 0;
        }
        wm::SETFONT => {
            send(own, what, w, l);
            fit(window);
            return 0;
        }
        wm::SETFOCUS => {
            message::focus(own);
            return 0;
        }
        wm::ENABLE => {
            window::enable_window(own, w as u32);
            return 0;
        }
        wm::GETFONT | wm::GETTEXT | wm::GETTEXTLENGTH | wm::GETDLGCODE => return send(own, what, w, l),
        wm::SETTEXT => {
            let text = text_at(l as Word, true);
            set_field(window, &text);
            return 1;
        }
        wm::MEASUREITEM => {
            let (size, high) = (picture(window), common::line(0));
            // MEASUREITEMSTRUCT: its height
            put((l as *mut u32).wrapping_add(4), size.1.max(high) as u32);
            return 1;
        }
        wm::DRAWITEM => {
            draw(window, &get(l as *const DrawItem));
            return 1;
        }
        wm::COMMAND if l as Word == own && own != 0 => {
            let code = (w >> 16) as u32;
            match code {
                // CBN_SELCHANGE, CBN_SELENDOK
                1 | 9 => show_chosen(window),
                // CBN_SETFOCUS: CBEN_BEGINEDIT
                3 => {
                    common::notify(window, -804);
                }
                4 => {
                    ended(window, 1);
                }
                5 => {
                    if on(window, |b| b.writes) == Some(true) {
                        return 0;
                    }
                    on(window, |b| b.changed = true);
                }
                7 => {
                    ended(window, 4);
                }
                _ => {}
            }
            let id = control::id(window);
            return send(window::get_ancestor(window, 1), wm::COMMAND, id & 0xffff | Word::from(code) << 16, window as Long);
        }
        // CBEM_*
        0x401 => return insert(window, l as *const u8, false),
        0x40b => return insert(window, l as *const u8, true),
        0x402 => {
            let old = on(window, |b| mem::replace(&mut b.images, l as Word)).unwrap_or(0);
            // The entries are as high as the pictures.
            let high = picture(window).1.max(common::line(send(own, wm::GETFONT, 0, 0) as Word));
            send(own, 0x153, 0, high.into());
            fit(window);
            window::invalidate(own, None, true);
            return old as Long;
        }
        0x403 => return on(window, |b| b.images as Long).unwrap_or(0),
        0x404 | 0x40d => {
            let at = which(l as *const u8);
            let mut entry = on(window, |b| if at == -1 { Some(b.shown.clone()) } else { b.entries.get(at as usize).cloned() }).flatten();
            if at == -1 && let Some(entry) = &mut entry {
                let mut text = [0u16; 1024];
                let count = send(own, wm::GETTEXT, 1024, text.as_mut_ptr() as Long);
                entry.text = text[..count.clamp(0, 1023) as usize].to_vec();
            }
            if let Some(entry) = &entry {
                write(l as *mut u8, entry, what == 0x40d);
            }
            return entry.is_some().into();
        }
        0x405 | 0x40c => return set(window, l as *const u8, what == 0x40c),
        0x406 => return own as Long,
        0x407 => return field(window) as Long,
        0x408 | 0x40e => {
            let mask = if what == 0x40e && w != 0 { w as u32 } else { u32::MAX };
            let old = on(window, |b| {
                let new = b.ex & !mask | l as u32 & mask;
                mem::replace(&mut b.ex, new)
            }).unwrap_or(0);
            fit(window);
            return old as Long;
        }
        0x409 => return on(window, |b| b.ex as Long).unwrap_or(0),
        0x40a => return on(window, |b| b.changed.into()).unwrap_or(0),
        // CCM_SETUNICODEFORMAT, CCM_GETUNICODEFORMAT
        0x2005 | 0x2006 => return 1,
        // CB_DELETESTRING, CB_RESETCONTENT
        0x144 => {
            on(window, |b| ((w as usize) < b.entries.len()).then(|| b.entries.remove(w as usize)));
            return send(own, what, w, l);
        }
        0x14b => {
            on(window, |b| (b.entries, b.shown) = (Vec::new(), Entry::default()));
            return send(own, what, w, l);
        }
        // CB_SETCURSEL
        0x14e => {
            on(window, |b| b.writes = true);
            let answer = send(own, what, w, l);
            on(window, |b| b.writes = false);
            show_chosen(window);
            return answer;
        }
        0x150 => return on(window, |b| b.entries.get(w as usize).map_or(-1, |entry| entry.data)).unwrap_or(-1),
        0x151 => return on(window, |b| b.entries.get_mut(w as usize).map_or(-1, |entry| {
            entry.data = l;
            0
        })).unwrap_or(-1),
        0x140..=0x164 => return send(own, what, w, l),
        _ => {}
    }
    window::default_w(window, what, w, l)
}
