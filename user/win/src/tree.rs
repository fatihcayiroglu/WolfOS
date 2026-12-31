//! The tree of things in things (SysTreeView32), for `common` (ADR-0518).

use alloc::{boxed::Box, collections::BTreeMap, string::String, vec::Vec};
use core::mem;

use crate::{Long, Word, either};
use crate::common::{self, Look, head, notify, painted, tell, text_at, text_to, use_font};
use crate::message::{self, focused, send, vk};
use crate::raw::{get, put};
use crate::things::{Custom, Text, order_by};
use crate::window::{self, New, pair, state, unpair, wm, ws};
use crate::{gdi, scroll, user};
use wolfos_winpe::draw::{Place, Point};

const SELECTED: u32 = 2;
const TARGET: u32 = 8;
const BOLD: u32 = 0x10;
const OPEN: u32 = 0x20;
const OPENED: u32 = 0x40;
const ROOT: Word = -0x1_0000i64 as Word;

#[derive(Clone, Default)]
struct Leaf {
    parent: Word,
    children: Vec<Word>,
    text: Text,
    image: i32,
    chosen_image: i32,
    /// cChildren as the program said it: 1 has some, -1 is asked for.
    has: i32,
    state: u32,
    data: Long,
}
struct Tree {
    /// With 0 for what is above all.
    all: BTreeMap<Word, Leaf>,
    last: Word,
    chosen: Word,
    target: Word,
    font: Word,
    images: [Word; 2],
    colours: [u32; 2],
    indent: i32,
    height: i32,
    top: i32,
    left: i32,
    ex: u32,
    wide: bool,
    still: bool,
    edit: (Word, Word),
    typed: (String, u64),
}
const NO_COLOUR: u32 = u32::MAX;
fn with<R>(window: Word, f: impl FnOnce(&mut Tree) -> R) -> Option<R> {
    state::<Tree, R>(window, f)
}
impl Tree {
    /// What can be seen or scrolled to, and how deep it is.
    fn rows(&self) -> Vec<(Word, i32)> {
        let mut rows = Vec::new();
        let mut open: Vec<(Word, i32)> = self.all.get(&0).map_or(Vec::new(), |t| t.children.iter().rev().map(|&c| (c, 0)).collect());
        while let Some((n, deep)) = open.pop() {
            rows.push((n, deep));
            if let Some(leaf) = self.all.get(&n).filter(|l| l.state & OPEN != 0) {
                open.extend(leaf.children.iter().rev().map(|&c| (c, deep + 1)));
            }
        }
        rows
    }
    fn beside(&self, n: Word, by: isize) -> Word {
        let Some(all) = self.all.get(&n).and_then(|l| self.all.get(&l.parent)).map(|p| &p.children) else { return 0 };
        all.iter().position(|&c| c == n).and_then(|at| all.get(at.checked_add_signed(by)?)).copied().unwrap_or(0)
    }
    fn is_in(&self, mut n: Word, whole: Word) -> bool {
        while n != 0 {
            if n == whole {
                return true;
            }
            n = self.all.get(&n).map_or(0, |l| l.parent);
        }
        false
    }
}

/// TVITEM: mask 0, item 8, state 16, its mask 20, text 24, room 32, image 36,
/// image when chosen 40, children 44, data 48. TVIF_*: text 1, image 2, data 4,
/// state 8, handle 0x10, chosen image 0x20, children 0x40.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Item {
    mask: u32,
    item: Word,
    state: u32,
    state_mask: u32,
    text: Word,
    room: i32,
    image: i32,
    chosen_image: i32,
    children: i32,
    data: Long,
}
as_large!(Item: 40, 56);
#[repr(C)]
struct AboutItem {
    head: common::Head,
    item: Item,
}
as_large!(AboutItem: 52, 80);
/// NMTREEVIEW
#[repr(C)]
struct Change {
    head: common::Head,
    action: u32,
    old: Item,
    new: Item,
    at: Point,
}
as_large!(Change: 104, 152);
/// Programs that take UTF-16 have other numbers for the same.
fn code(window: Word, ansi: i32) -> i32 {
    if with(window, |t| t.wide) == Some(true) { ansi - 49 } else { ansi }
}
fn about(window: Word, n: Word) -> Item {
    with(window, |t| t.all.get(&n).filter(|_| n != 0).map(|l| Item { mask: 0x1c, item: n, state: l.state, state_mask: u32::MAX, data: l.data, ..Item::default() })).flatten().unwrap_or_default()
}
fn tell_change(window: Word, what: i32, action: u32, old: Word, new: Word, at: Point) -> Long {
    let mut change = Change { head: head(window, code(window, what)), action, old: about(window, old), new: about(window, new), at };
    tell(window, &mut change)
}
/// TVN_GETDISPINFO
fn ask(window: Word, n: Word, mask: u32) -> (Vec<u16>, Item) {
    let mut room = [0u16; 260];
    let item = Item { mask, text: room.as_mut_ptr() as Word, room: 260, ..about(window, n) };
    let mut record = AboutItem { head: head(window, code(window, -403)), item };
    tell(window, &mut record);
    let wide = with(window, |t| t.wide) == Some(true);
    (if mask & 1 != 0 { text_at(record.item.text, wide) } else { Vec::new() }, record.item)
}
fn text_of(window: Word, n: Word) -> Vec<u16> {
    match with(window, |t| t.all.get(&n).map(|l| l.text.clone())).flatten() {
        Some(Text::Is(text)) => text,
        Some(Text::Asked) => ask(window, n, 1).0,
        _ => Vec::new(),
    }
}
fn has_children(window: Word, n: Word) -> bool {
    match with(window, |t| t.all.get(&n).map(|l| (l.children.is_empty(), l.has))).flatten() {
        Some((_, -1)) => ask(window, n, 0x40).1.children != 0,
        Some((empty, has)) => !empty || has > 0,
        None => false,
    }
}
fn redraw(window: Word) {
    window::invalidate(window, None, false);
}

// Where they are.

struct Shape {
    client: Point,
    height: i32,
    indent: i32,
    top: i32,
    left: i32,
    images: [Word; 2],
    image: Point,
    boxes: Point,
    style: u32,
    font: Word,
}
impl Shape {
    fn page(&self) -> i32 {
        (self.client.1 / self.height).max(1)
    }
    /// Where the button of a thing begins.
    fn inset(&self, deep: i32) -> i32 {
        (deep + i32::from(self.style & 4 != 0) - 1) * self.indent - self.left
    }
}
fn size_of(list: Word) -> Point {
    let (mut x, mut y) = (0, 0);
    if list != 0 {
        common::list_size(list, &mut x, &mut y);
    }
    (x, y)
}
fn shape(window: Word) -> Option<Shape> {
    let (client, style) = (window::client_size(window), window::style(window));
    let (font, images, indent, height, top, left) = with(window, |t| (t.font, t.images, t.indent, t.height, t.top, t.left))?;
    let (image, boxes) = (size_of(images[0]), size_of(images[1]));
    let height = if height > 0 { height } else { (common::line(font) + 3).max(image.1).max(boxes.1) };
    Some(Shape { client, height: height.max(1), indent, top, left, images, image, boxes, style, font })
}
/// The box, the picture and the words of a row.
fn parts(window: Word, s: &Shape, n: Word, deep: i32, row: i32) -> [Place; 3] {
    let y = (row - s.top) * s.height;
    let x = s.inset(deep) + s.indent;
    let boxed = Place::sized(x, y + (s.height - s.boxes.1) / 2, s.boxes.0, s.boxes.1);
    let picture = Place::sized(boxed.right, y + (s.height - s.image.1) / 2, s.image.0, s.image.1);
    let wide = common::measure(s.font, &text_of(window, n)).0 + 6;
    [boxed, picture, Place::sized(picture.right + if s.image.0 > 0 { 2 } else { 0 }, y, wide, s.height)]
}
fn row_of(window: Word, n: Word) -> Option<(i32, i32)> {
    with(window, |t| t.rows().iter().position(|r| r.0 == n).map(|at| (at as i32, t.rows()[at].1))).flatten()
}
/// TVHT_*: nothing 1, picture 2, words 4, before them 8, button 0x10, behind 0x20, box 0x40
fn hit(window: Word, at: Point) -> (Word, u32) {
    let Some(s) = shape(window) else { return (0, 1) };
    if !Place::new(0, 0, s.client.0, s.client.1).holds(at.0, at.1) {
        let sides = [(at.1 < 0, 0x100), (at.1 >= s.client.1, 0x200), (at.0 >= s.client.0, 0x400), (at.0 < 0, 0x800)];
        return (0, sides.iter().filter(|s| s.0).map(|s| s.1).sum());
    }
    let row = at.1 / s.height + s.top;
    let Some((n, deep)) = with(window, |t| t.rows().get(row as usize).copied()).flatten() else { return (0, 1) };
    let [boxed, picture, words] = parts(window, &s, n, deep, row);
    let button = s.inset(deep);
    let on = if at.0 >= words.right { 0x20 } else if at.0 >= words.left { 4 } else if picture.width() > 0 && at.0 >= picture.left { 2 } else if boxed.width() > 0 && at.0 >= boxed.left { 0x40 } else if s.style & 1 != 0 && at.0 >= button && at.0 < boxed.left && (deep > 0 || s.style & 4 != 0) && has_children(window, n) { 0x10 } else { 8 };
    (n, on)
}
fn lay_out(window: Word) {
    if with(window, |t| t.still) == Some(true) {
        return;
    }
    for _ in 0..2 {
        let Some(s) = shape(window) else { return };
        let rows = with(window, |t| t.rows()).unwrap_or_default();
        // As far as what is seen now needs.
        let wide = rows.iter().enumerate().skip(s.top.max(0) as usize).take(s.page() as usize + 1).map(|(row, &(n, deep))| parts(window, &s, n, deep, row as i32)[2].right + s.left).max().unwrap_or(0);
        // TVS_NOSCROLL, TVS_NOHSCROLL
        let (down, across) = (s.style & 0x2000 == 0, s.style & 0xa000 == 0);
        for (which, on, all, page, at) in [(1, down, rows.len() as i32, s.page(), s.top), (0, across, wide, s.client.0, s.left)] {
            let from = [28, 7, 0, if on { (all - 1).max(0) } else { 0 }, page.max(0), at, 0];
            let to = scroll::set_info(window, which, from.as_ptr(), 1);
            with(window, |t| if which == 1 { t.top = to } else { t.left = to });
        }
    }
    redraw(window);
}
fn show(window: Word, n: Word) {
    // All that it is in opens.
    let mut above = Vec::new();
    with(window, |t| {
        let mut at = t.all.get(&n).map_or(0, |l| l.parent);
        while at != 0 {
            above.push(at);
            at = t.all.get(&at).map_or(0, |l| l.parent);
        }
    });
    above.into_iter().rev().for_each(|n| {
        expand(window, n, 2, true);
    });
    let (Some((row, _)), Some(s)) = (row_of(window, n), shape(window)) else { return };
    let page = s.page();
    with(window, |t| if row < t.top { t.top = row } else if row >= t.top + page { t.top = row - page + 1 });
    lay_out(window);
}

fn draw(window: Word, dc: Word, all: Place) {
    let Some(s) = shape(window) else { return };
    let Some((colours, rows)) = with(window, |t| (t.colours, t.rows())) else { return };
    let field = if colours[0] == NO_COLOUR { gdi::dressed(0xff_ffff) } else { gdi::colour(colours[0]) };
    let usual_ink = if colours[1] == NO_COLOUR { gdi::system(8) } else { colours[1] };
    gdi::fill_colour(dc, all, field);
    use_font(dc, s.font);
    let keys = focused() == window;
    let custom = |stage: u32, n: Word, state: u32, place: Place, data: Long, deep: i32| {
        let mut c = Custom { head: head(window, -12), stage, dc, place, item: n, state, data, text: usual_ink, back: gdi::colour(field), sub: deep, more: [0; 11] };
        (tell(window, &mut c), c.text, c.back)
    };
    let answer = custom(1, 0, 0, all, 0, 0).0;
    if answer & 4 != 0 {
        return;
    }
    let bold = gdi::new_font(gdi::Font { weight: 700, ..gdi::font_of(if s.font != 0 { s.font } else { gdi::GUI_FONT }) });
    let dots = |x: i32, from: i32, to: i32, down: bool| {
        for k in (from..to).filter(|k| k & 1 == 0) {
            gdi::fill_dressed(dc, if down { Place::sized(x, k, 1, 1) } else { Place::sized(k, x, 1, 1) }, 0xa0a0a0);
        }
    };
    for (row, &(n, deep)) in rows.iter().enumerate().skip(s.top.max(0) as usize).take(s.page() as usize + 1) {
        let [boxed, picture, words] = parts(window, &s, n, deep, row as i32);
        let Some((leaf, next)) = with(window, |t| t.all.get(&n).cloned().map(|l| (l, t.beside(n, 1) != 0))).flatten() else { continue };
        let whole = Place { left: 0, right: s.client.0, ..words };
        let marked = leaf.state & TARGET != 0 || leaf.state & SELECTED != 0 && (keys || s.style & 0x20 != 0);
        let (mut ink, mut back) = (usual_ink, gdi::colour(field));
        let mut own_font = false;
        if answer & 0x20 != 0 {
            let own = custom(0x1_0001, n, u32::from(marked) | u32::from(marked && keys) << 4, whole, leaf.data, deep);
            if own.0 & 4 != 0 {
                continue;
            }
            (ink, back, own_font) = (own.1, own.2, own.0 & 2 != 0);
        }
        // TVS_FULLROWSELECT, which is not for trees with lines
        let mark = if s.style & 0x1002 == 0x1000 { whole } else { words };
        if marked {
            gdi::fill_dressed(dc, mark, if keys { 0x99d1ff } else { 0xd9d9d9 });
            gdi::fill_dressed(dc, mark.grown(-1, -1), if keys { 0xcce8ff } else { 0xd9d9d9 });
        } else if gdi::colour(back) != field {
            gdi::fill_colour(dc, mark, gdi::colour(back));
        }
        let middle = (words.top + words.bottom) / 2;
        let button = s.inset(deep);
        let center = button + s.indent / 2;
        let shown = deep > 0 || s.style & 4 != 0;
        if s.style & 2 != 0 && shown {
            let first = deep == 0 && row == 0;
            dots(center, if first { middle } else { words.top }, if next { words.bottom } else { middle }, true);
            dots(middle, center, button + s.indent, false);
            // Those above that go on below.
            let (mut at, mut level) = (leaf.parent, deep - 1);
            while at != 0 {
                let (goes_on, up) = with(window, |t| (t.beside(at, 1) != 0, t.all.get(&at).map_or(0, |l| l.parent))).unwrap_or((false, 0));
                if goes_on && (level > 0 || s.style & 4 != 0) {
                    dots(s.inset(level) + s.indent / 2, words.top, words.bottom, true);
                }
                (at, level) = (up, level - 1);
            }
        }
        if s.style & 1 != 0 && shown && has_children(window, n) {
            let b = Place::sized(center - 4, middle - 4, 9, 9);
            gdi::fill_dressed(dc, b, 0x808080);
            gdi::fill_dressed(dc, b.grown(-1, -1), 0xffffff);
            gdi::fill_dressed(dc, Place::sized(center - 2, middle, 5, 1), 0x202020);
            if leaf.state & OPEN == 0 {
                gdi::fill_dressed(dc, Place::sized(center, middle - 2, 1, 5), 0x202020);
            }
        }
        if s.images[1] != 0 {
            common::draw_from(s.images[1], (leaf.state >> 12 & 0xf) as i32, dc, (boxed.left, boxed.top), Look::Plain);
        }
        if s.images[0] != 0 {
            let chosen = leaf.state & SELECTED != 0;
            let mut image = if chosen { leaf.chosen_image } else { leaf.image };
            if image == -1 {
                let item = ask(window, n, if chosen { 0x20 } else { 2 }).1;
                image = if chosen { item.chosen_image } else { item.image };
            }
            common::draw_from(s.images[0], image, dc, (picture.left, picture.top), if leaf.state & 4 != 0 { Look::Grey } else { Look::Plain });
        }
        if !own_font {
            use_font(dc, if leaf.state & BOLD != 0 { bold } else { s.font });
        }
        gdi::set_text_colour(dc, ink);
        user::draw_text(dc, &text_of(window, n), &mut Place { left: words.left + 3, right: words.right + 40, ..words }, 0x824);
        if marked && keys {
            gdi::dotted_frame(dc, mark);
        }
    }
    use_font(dc, 0);
    gdi::delete_object(bold);
}

// Changing it.

fn read(at: *const u8, leaf: &mut Leaf, wide: bool) {
    let word = |n: usize| get(at.wrapping_add(n).cast::<u32>());
    let mask = word(0);
    if mask & 1 != 0 {
        let text = get(at.wrapping_add(either(24, 16)).cast::<Word>());
        leaf.text = if text == Word::MAX { Text::Asked } else { Text::Is(text_at(text, wide)) };
    }
    if mask & 2 != 0 { leaf.image = word(either(36, 24)) as i32 }
    if mask & 0x20 != 0 { leaf.chosen_image = word(either(40, 28)) as i32 }
    if mask & 0x40 != 0 { leaf.has = word(either(44, 32)) as i32 }
    if mask & 4 != 0 { leaf.data = get(at.wrapping_add(either(48, 36)).cast()) }
    if mask & 8 != 0 { leaf.state = leaf.state & !word(either(20, 12)) | word(either(16, 8)) & word(either(20, 12)) }
}
fn insert(window: Word, at: *const Word, wide: bool) -> Word {
    let (parent, after) = (get(at), get(at.wrapping_add(1)));
    let parent = if parent == ROOT { 0 } else { parent };
    let mut leaf = Leaf { parent, ..Leaf::default() };
    // TVS_CHECKBOXES: an empty box
    if window::style(window) & 0x100 != 0 {
        leaf.state = 0x1000;
    }
    read(at.wrapping_add(2).cast(), &mut leaf, wide);
    let Some(others) = with(window, |t| t.all.get(&parent).map(|l| l.children.clone())).flatten() else { return 0 };
    let place = match after as Long {
        -0xffff => 0,
        // TVI_SORT
        -0xfffd => {
            let Text::Is(new) = &leaf.text else { return 0 };
            let new = String::from_utf16_lossy(new).to_lowercase();
            others.iter().position(|&n| String::from_utf16_lossy(&text_of(window, n)).to_lowercase() > new).unwrap_or(others.len())
        }
        _ => others.iter().position(|&n| n == after).map_or(others.len(), |n| n + 1),
    };
    let new = with(window, |t| {
        t.last += 0x10;
        let new = t.last;
        t.all.insert(new, leaf);
        if let Some(l) = t.all.get_mut(&parent) {
            l.children.insert(place.min(l.children.len()), new);
        }
        new
    }).unwrap_or(0);
    lay_out(window);
    new
}
/// Those in it, and then itself. For all, 0.
fn remove(window: Word, n: Word) -> bool {
    let Some(mut gone) = with(window, |t| t.all.contains_key(&n).then(|| Vec::from([n]))).flatten() else { return false };
    let mut at = 0;
    while at < gone.len() {
        gone.extend(with(window, |t| t.all.get(&gone[at]).map_or(Vec::new(), |l| l.children.clone())).unwrap_or_default());
        at += 1;
    }
    let chosen = with(window, |t| t.chosen).unwrap_or(0);
    if n != 0 && gone.contains(&chosen) {
        // Another is chosen instead.
        let next = with(window, |t| [t.beside(n, 1), t.beside(n, -1), t.all.get(&n).map_or(0, |l| l.parent)].into_iter().find(|&n| n != 0)).flatten().unwrap_or(0);
        choose(window, next, 0, true);
    } else if n == 0 {
        with(window, |t| t.chosen = 0);
    }
    gone.iter().rev().filter(|&&n| n != 0).for_each(|&n| {
        // TVN_DELETEITEM
        tell_change(window, -409, 0, n, 0, (0, 0));
    });
    with(window, |t| {
        let parent = t.all.get(&n).map_or(0, |l| l.parent);
        gone.iter().filter(|&&n| n != 0).for_each(|n| {
            t.all.remove(n);
        });
        if let Some(l) = t.all.get_mut(if n == 0 { &0 } else { &parent }) {
            l.children.retain(|c| n != 0 && *c != n);
        }
        if gone.contains(&t.target) {
            t.target = 0;
        }
    });
    lay_out(window);
    true
}
/// TVE_*: close 1, open 2, turn 3, forget what is in it 0x8000. The program
/// may forbid it, and hears of it the first time only unless a person did it.
fn expand(window: Word, n: Word, how: u32, quiet: bool) -> bool {
    let Some(state) = with(window, |t| t.all.get(&n).map(|l| l.state)).flatten().filter(|_| n != 0) else { return false };
    let open = match how & 3 { 1 => false, 2 => true, _ => state & OPEN == 0 };
    if open == (state & OPEN != 0) || open && !has_children(window, n) {
        return false;
    }
    let says = !quiet || open && state & OPENED == 0;
    let action = if open { 2 } else { 1 };
    // TVN_ITEMEXPANDING
    if says && tell_change(window, -405, action, 0, n, (0, 0)) != 0 {
        return false;
    }
    with(window, |t| if let Some(l) = t.all.get_mut(&n) {
        l.state = if open && !l.children.is_empty() { l.state | OPEN | OPENED } else { l.state & !OPEN };
    });
    // What is chosen does not vanish in it.
    if !open && with(window, |t| t.chosen != n && t.is_in(t.chosen, n)) == Some(true) {
        choose(window, n, 0, true);
    }
    if says {
        tell_change(window, -406, action, 0, n, (0, 0));
    }
    if !open && how & 0x8000 != 0 {
        let inside = with(window, |t| t.all.get_mut(&n).map(|l| {
            l.state &= !OPENED;
            l.children.clone()
        })).flatten().unwrap_or_default();
        inside.into_iter().for_each(|n| {
            remove(window, n);
        });
    }
    lay_out(window);
    true
}
/// TVC_*: by the program 0, the pointer 1, the keys 2.
fn choose(window: Word, n: Word, by: u32, still: bool) -> bool {
    let Some(old) = with(window, |t| (n == 0 || t.all.contains_key(&n)).then_some(t.chosen)).flatten() else { return false };
    if old != n {
        // TVN_SELCHANGING
        if !still && tell_change(window, -401, by, old, n, (0, 0)) != 0 {
            return false;
        }
        with(window, |t| {
            if let Some(l) = t.all.get_mut(&old) { l.state &= !SELECTED }
            if let Some(l) = t.all.get_mut(&n).filter(|_| n != 0) { l.state |= SELECTED }
            t.chosen = n;
        });
        tell_change(window, -402, by, old, n, (0, 0));
    }
    if n != 0 && !still {
        show(window, n);
    }
    redraw(window);
    true
}
fn next(window: Word, which: u32, n: Word) -> Word {
    let n = if n == ROOT { 0 } else { n };
    with(window, |t| {
        let rows = t.rows();
        let row = |at: Long| usize::try_from(at).ok().and_then(|at| rows.get(at)).map_or(0, |r| r.0);
        let own = || rows.iter().position(|r| r.0 == n).map_or(-10, |at| at as Long);
        match which {
            0 => row(0),
            1 => t.beside(n, 1),
            2 => t.beside(n, -1),
            3 => t.all.get(&n).map_or(0, |l| l.parent),
            4 => t.all.get(&n).and_then(|l| l.children.first().copied()).unwrap_or(0),
            5 => row(t.top.into()),
            6 => row(own() + 1),
            7 => row(own() - 1),
            8 => t.target,
            9 => t.chosen,
            10 => rows.last().map_or(0, |r| r.0),
            _ => 0,
        }
    }).unwrap_or(0)
}
fn sort(window: Word, parent: Word, fits: impl FnMut(&Word, &Word) -> bool) -> bool {
    let parent = if parent == ROOT { 0 } else { parent };
    let Some(all) = with(window, |t| t.all.get(&parent).map(|l| l.children.clone())).flatten() else { return false };
    let new = order_by(all, fits);
    with(window, |t| if let Some(l) = t.all.get_mut(&parent).filter(|l| l.children.len() == new.len()) { l.children = new });
    lay_out(window);
    true
}

// Its names, changed in place.

fn begin_edit(window: Word, n: Word) -> Word {
    end_edit(window, true);
    if window::style(window) & 8 == 0 || with(window, |t| n != 0 && t.all.contains_key(&n)) != Some(true) {
        return 0;
    }
    show(window, n);
    let text = text_of(window, n);
    let mut words: Vec<u16> = text.iter().copied().chain([0]).collect();
    let item = Item { mask: 0x1d, text: words.as_mut_ptr() as Word, room: words.len() as i32, ..about(window, n) };
    let (Some(s), Some((row, deep))) = (shape(window), row_of(window, n)) else { return 0 };
    let place = parts(window, &s, n, deep, row)[2];
    let edit = window::make(New {
        ex: 0,
        class: "Edit",
        text: &text,
        style: ws::CHILD | ws::BORDER | 0x80,
        place: (place.left, place.top, (place.width() + 40).min((s.client.0 - place.left).max(40)), s.height.max(common::line(s.font) + 4)),
        parent: window,
        menu: 1,
        instance: 0,
        with: 0,
    });
    send(edit, wm::SETFONT, if s.font != 0 { s.font } else { gdi::GUI_FONT }, 0);
    with(window, |t| t.edit = (edit, n));
    // TVN_BEGINLABELEDIT
    if tell(window, &mut AboutItem { head: head(window, code(window, -410)), item }) != 0 {
        with(window, |t| t.edit = (0, 0));
        window::destroy(edit);
        return 0;
    }
    window::show_window_as(edit, 5);
    message::focus(edit);
    send(edit, 0xb1, 0, -1);
    edit
}
fn end_edit(window: Word, keep: bool) -> bool {
    let Some(((edit, n), wide)) = with(window, |t| (mem::take(&mut t.edit), t.wide)) else { return false };
    if edit == 0 {
        return false;
    }
    let text = window::with(edit, |w| w.text.clone()).unwrap_or_default();
    let mut words: Vec<u8> = if wide { text.iter().chain([&0]).flat_map(|u| u.to_le_bytes()).collect() } else { String::from_utf16_lossy(&text).bytes().chain([0]).collect() };
    let item = Item { mask: 0x1d, text: if keep { words.as_mut_ptr() as Word } else { 0 }, room: words.len() as i32, ..about(window, n) };
    let fine = tell(window, &mut AboutItem { head: head(window, code(window, -411)), item }) != 0;
    if keep && fine {
        with(window, |t| if let Some(l) = t.all.get_mut(&n) { l.text = Text::Is(text) });
    }
    window::destroy(edit);
    message::focus(window);
    lay_out(window);
    true
}

// Keys and pointer.

fn turn_box(window: Word, n: Word) {
    with(window, |t| if let Some(l) = t.all.get_mut(&n).filter(|l| l.state >> 12 & 0xf != 0) {
        l.state = l.state & !0xf000 | if l.state >> 12 & 0xf == 1 { 0x2000 } else { 0x1000 };
    });
    redraw(window);
}
fn key(window: Word, code: u16) {
    #[repr(C, packed(4))]
    struct Key(common::Head, u16, u32);
    // TVN_KEYDOWN
    tell(window, &mut Key(head(window, -412), code, 0));
    let Some((rows, chosen, open)) = with(window, |t| (t.rows(), t.chosen, t.all.get(&t.chosen).is_some_and(|l| l.state & OPEN != 0))) else { return };
    let at = rows.iter().position(|r| r.0 == chosen).unwrap_or(0) as i32;
    let page = shape(window).map_or(1, |s| s.page() - 1).max(1);
    let to = match code {
        vk::UP => at - 1,
        vk::DOWN => at + 1,
        vk::PRIOR => at - page,
        vk::NEXT => at + page,
        vk::HOME => 0,
        vk::END => rows.len() as i32,
        vk::LEFT if open => {
            expand(window, chosen, 1, false);
            return;
        }
        vk::LEFT => {
            let parent = next(window, 3, chosen);
            if parent != 0 {
                choose(window, parent, 2, false);
            }
            return;
        }
        vk::RIGHT if open => at + 1,
        vk::RIGHT | 0x6b => {
            expand(window, chosen, 2, false);
            return;
        }
        0x6d => {
            expand(window, chosen, 1, false);
            return;
        }
        vk::SPACE => return turn_box(window, chosen),
        vk::RETURN => {
            notify(window, -4);
            return;
        }
        0x71 => {
            begin_edit(window, chosen);
            return;
        }
        _ => return,
    };
    if let Some(&(n, _)) = rows.get(to.clamp(0, (rows.len() as i32 - 1).max(0)) as usize) {
        choose(window, n, 2, false);
    }
}
fn letter(window: Word, unit: u16) {
    if unit <= 32 {
        return;
    }
    let now = wolfos::ticks();
    let Some((typed, rows, chosen)) = with(window, |t| {
        if now - t.typed.1 > 100 {
            t.typed.0.clear();
        }
        t.typed.0 += &String::from_utf16_lossy(&[unit]).to_lowercase();
        t.typed.1 = now;
        (t.typed.0.clone(), t.rows(), t.chosen)
    }) else { return };
    let at = rows.iter().position(|r| r.0 == chosen).unwrap_or(0) + usize::from(typed.chars().count() == 1);
    let found = (0..rows.len()).map(|n| rows[(at + n) % rows.len()].0).find(|&n| String::from_utf16_lossy(&text_of(window, n)).to_lowercase().starts_with(&typed));
    if let Some(n) = found {
        choose(window, n, 2, false);
    }
}
fn pressed(window: Word, what: u32, l: Long) {
    let at = unpair(l);
    end_edit(window, true);
    let had_keys = focused() == window;
    if !had_keys {
        message::focus(window);
    }
    let (n, on) = hit(window, at);
    let (right, double) = (matches!(what, 0x204 | 0x206), matches!(what, wm::LBUTTONDBLCLK | 0x206));
    if on == 0x10 && !right {
        expand(window, n, 3, false);
        return;
    }
    if double {
        // NM_DBLCLK, NM_RDBLCLK
        if notify(window, if right { -6 } else { -3 }) == 0 && !right && on & 6 != 0 {
            expand(window, n, 3, false);
        }
        return;
    }
    // Until the button is let go it may become a drag.
    message::set_capture(window);
    let mut dragged = false;
    message::modal(|m| {
        if message::captured() != window || matches!(m.what, wm::LBUTTONUP | 0x205) {
            return false;
        }
        let now = window::screen_to_client(window, m.at);
        dragged = m.what == wm::MOUSEMOVE && ((now.0 - at.0).abs() >= 5 || (now.1 - at.1).abs() >= 5);
        !dragged
    });
    if message::captured() == window {
        message::release_capture();
    }
    if window::is_window(window) == 0 {
        return;
    }
    let was = with(window, |t| t.chosen) == Some(n);
    if dragged && on & 6 != 0 {
        // TVS_DISABLEDRAGDROP; TVN_BEGINDRAG, TVN_BEGINRDRAG
        if window::style(window) & 0x10 == 0 {
            tell_change(window, if right { -408 } else { -407 }, 0, 0, n, at);
        }
        return;
    }
    if right {
        if notify(window, -5) == 0 {
            let at = window::client_to_screen(window, at);
            send(window, wm::CONTEXTMENU, window, pair(at.0, at.1));
        }
        return;
    }
    if notify(window, -2) != 0 {
        return;
    }
    if on == 0x40 {
        turn_box(window, n);
    } else if on & 6 != 0 || on & 0x28 != 0 && window::style(window) & 0x1000 != 0 {
        if was && had_keys && on == 4 && window::style(window) & 8 != 0 {
            begin_edit(window, n);
        } else {
            choose(window, n, 1, false);
        }
    }
}

pub extern "win64" fn proc(window: Word, what: u32, w: Word, l: Long) -> Long {
    match what {
        wm::NCCREATE => {
            let tree = Tree {
                all: BTreeMap::from([(0, Leaf { state: OPEN, ..Leaf::default() })]),
                last: 0x5452_0000,
                chosen: 0,
                target: 0,
                font: 0,
                images: [0; 2],
                colours: [NO_COLOUR; 2],
                indent: 19,
                height: 0,
                top: 0,
                left: 0,
                ex: 0,
                wide: true,
                still: false,
                edit: (0, 0),
                typed: (String::new(), 0),
            };
            window::with(window, |v| v.state = Some(Box::new(tree)));
        }
        wm::CREATE => {
            let wide = common::wide_parent(window);
            with(window, |t| t.wide = wide);
            if window::style(window) & 0x100 != 0 {
                boxes(window);
            }
            return 0;
        }
        wm::STYLECHANGED => {
            if window::style(window) & 0x100 != 0 {
                boxes(window);
            }
            lay_out(window);
            return 0;
        }
        wm::DESTROY => {
            remove(window, 0);
        }
        wm::ERASEBKGND => return 1,
        wm::PAINT | wm::PRINTCLIENT => return painted(window, w, |dc, all| draw(window, dc, all)),
        wm::SIZE => {
            lay_out(window);
            return 0;
        }
        wm::SETFONT => {
            with(window, |t| t.font = w);
            lay_out(window);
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
            if what == wm::SETFOCUS && with(window, |t| t.chosen) == Some(0) {
                let first = next(window, 0, 0);
                if first != 0 {
                    choose(window, first, 0, false);
                }
            }
            redraw(window);
            notify(window, if what == wm::SETFOCUS { -7 } else { -8 });
            return 0;
        }
        wm::GETDLGCODE => return 0x81,
        wm::KEYDOWN => {
            key(window, w as u16);
            return 0;
        }
        wm::CHAR => {
            letter(window, w as u16);
            return 0;
        }
        wm::LBUTTONDOWN | wm::LBUTTONDBLCLK | 0x204 | 0x206 => {
            pressed(window, what, l);
            return 0;
        }
        wm::MOUSEWHEEL => {
            with(window, |t| t.top -= i32::from((w >> 16) as i16) / 40);
            lay_out(window);
            return 0;
        }
        wm::VSCROLL | wm::HSCROLL => {
            let Some(s) = shape(window) else { return 0 };
            let down = what == wm::VSCROLL;
            let (line, page, now) = if down { (1, s.page(), s.top) } else { (16, s.client.0, s.left) };
            let mut about = [28, 0x17, 0, 0, 0, 0, 0];
            scroll::get_info(window, u32::from(down), about.as_mut_ptr());
            let to = match w & 0xffff { 0 => now - line, 1 => now + line, 2 => now - page, 3 => now + page, 4 | 5 => about[6], 6 => 0, 7 => i32::MAX, _ => return 0 };
            with(window, |t| if down { t.top = to } else { t.left = to });
            lay_out(window);
            return 0;
        }
        wm::COMMAND => {
            if l != 0 && with(window, |t| t.edit.0 as Long) == Some(l) && w >> 16 == 0x200 {
                end_edit(window, true);
            }
            return 0;
        }
        0x1100 | 0x1132 => return insert(window, l as *const Word, what == 0x1132) as Long,
        0x1101 => return remove(window, if l as Word == ROOT { 0 } else { l as Word }).into(),
        0x1102 => return expand(window, l as Word, w as u32, true).into(),
        0x1104 => {
            // The item is where its place goes.
            let n = get(l as *const Word);
            let (Some(s), Some((row, deep))) = (shape(window), row_of(window, n)) else { return 0 };
            let words = parts(window, &s, n, deep, row)[2];
            put(l as *mut Place, if w != 0 { words } else { Place { left: 0, right: s.client.0, ..words } });
            return (words.bottom > 0 && words.top < s.client.1).into();
        }
        0x1105 => return with(window, |t| t.all.len() as Long - 1).unwrap_or(0),
        0x1106 => return with(window, |t| t.indent.into()).unwrap_or(0),
        0x1107 => {
            with(window, |t| t.indent = (w as i32).max(16));
            lay_out(window);
            return 0;
        }
        // TVSIL_NORMAL 0, TVSIL_STATE 2
        0x1108 => return with(window, |t| t.images[usize::from(w == 2)] as Long).unwrap_or(0),
        0x1109 => {
            let old = with(window, |t| mem::replace(&mut t.images[usize::from(w == 2)], l as Word)).unwrap_or(0);
            lay_out(window);
            return old as Long;
        }
        0x110a => return next(window, w as u32, l as Word) as Long,
        0x110b => {
            let n = l as Word;
            match w & 0xf {
                8 => {
                    with(window, |t| {
                        let old = mem::replace(&mut t.target, n);
                        if let Some(o) = t.all.get_mut(&old) { o.state &= !TARGET }
                        if let Some(o) = t.all.get_mut(&n).filter(|_| n != 0) { o.state |= TARGET }
                    });
                    redraw(window);
                    return 1;
                }
                5 => {
                    show(window, n);
                    if let Some((row, _)) = row_of(window, n) {
                        with(window, |t| t.top = row);
                    }
                    lay_out(window);
                    return 1;
                }
                _ => return choose(window, n, 0, false).into(),
            }
        }
        0x110c | 0x113e => {
            let to = l as *mut u8;
            let (mask, n) = (get(to.cast::<u32>()), get(to.wrapping_add(either(8, 4)).cast::<Word>()));
            let Some(leaf) = with(window, |t| t.all.get(&n).filter(|_| n != 0).cloned()).flatten() else { return 0 };
            if mask & 1 != 0 { text_to(&text_of(window, n), get(to.wrapping_add(either(24, 16)).cast()), get(to.wrapping_add(either(32, 20)).cast::<i32>()).max(0) as usize, what == 0x113e); }
            if mask & 2 != 0 { put(to.wrapping_add(either(36, 24)).cast(), leaf.image) }
            if mask & 0x20 != 0 { put(to.wrapping_add(either(40, 28)).cast(), leaf.chosen_image) }
            if mask & 0x40 != 0 { put(to.wrapping_add(either(44, 32)).cast(), i32::from(has_children(window, n))) }
            if mask & 4 != 0 { put(to.wrapping_add(either(48, 36)).cast(), leaf.data) }
            if mask & 8 != 0 { put(to.wrapping_add(either(16, 8)).cast(), leaf.state) }
            return 1;
        }
        0x110d | 0x113f => {
            let n = get((l as *const Word).wrapping_add(1));
            let done = with(window, |t| t.all.get_mut(&n).filter(|_| n != 0).map(|leaf| read(l as *const u8, leaf, what == 0x113f))).flatten().is_some();
            lay_out(window);
            return done.into();
        }
        0x110e | 0x1141 => return begin_edit(window, l as Word) as Long,
        0x110f => return with(window, |t| t.edit.0 as Long).unwrap_or(0),
        0x1110 => return shape(window).map_or(0, |s| s.page().into()),
        0x1111 => {
            let (n, on) = hit(window, get(l as *const Point));
            put((l as *mut u32).wrapping_add(2), on);
            put((l as *mut Word).wrapping_add(either(2, 3)), n);
            return n as Long;
        }
        0x1113 => return sort(window, l as Word, |a, b| String::from_utf16_lossy(&text_of(window, *a)).to_lowercase() <= String::from_utf16_lossy(&text_of(window, *b)).to_lowercase()).into(),
        0x1114 => {
            show(window, l as Word);
            return 1;
        }
        0x1115 => {
            // TVSORTCB: parent, function, what it is given
            let from = l as *const Word;
            // SAFETY: the program said that this is a function of this kind.
            let call: extern "win64" fn(Long, Long, Word) -> i32 = unsafe { mem::transmute(get(from.wrapping_add(1))) };
            let given = get(from.wrapping_add(2));
            let data = |n: &Word| with(window, |t| t.all.get(n).map_or(0, |l| l.data)).unwrap_or(0);
            return sort(window, get(from), |a, b| call(data(a), data(b), given) <= 0).into();
        }
        0x1116 => return end_edit(window, w == 0).into(),
        0x111b => {
            let old = shape(window).map_or(0, |s| s.height);
            with(window, |t| t.height = (w as i32).max(0));
            lay_out(window);
            return old.into();
        }
        0x111c => return shape(window).map_or(0, |s| s.height.into()),
        0x111d | 0x111e => {
            let old = with(window, |t| mem::replace(&mut t.colours[usize::from(what == 0x111e)], l as u32)).unwrap_or(0);
            redraw(window);
            return (old as i32).into();
        }
        0x111f | 0x1120 => return with(window, |t| (t.colours[usize::from(what == 0x1120)] as i32).into()).unwrap_or(0),
        0x1127 => return with(window, |t| t.all.get(&w).map_or(0, |o| (o.state & l as u32) as Long)).unwrap_or(0),
        0x112c => return with(window, |t| {
            let new = t.ex & !(w as u32) | l as u32 & w as u32;
            mem::replace(&mut t.ex, new) as Long
        }).unwrap_or(0),
        0x112d => return with(window, |t| t.ex as Long).unwrap_or(0),
        _ => {}
    }
    window::default_w(window, what, w, l)
}
fn boxes(window: Word) {
    if with(window, |t| t.images[1]) == Some(0) {
        // None is the first: state 1 is an empty box.
        let made = crate::things::check_pictures(true);
        with(window, |t| {
            t.images[1] = made;
            t.all.iter_mut().filter(|(n, l)| **n != 0 && l.state >> 12 & 0xf == 0).for_each(|(_, l)| l.state |= 0x1000);
        });
    }
}
