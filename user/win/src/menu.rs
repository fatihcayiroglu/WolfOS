//! Menus (ADR-0518): the bar of a window, and those that open from it or by
//! themselves. An open one is a window of our class `#32768`.

use alloc::{boxed::Box, collections::BTreeMap, string::String, vec::Vec};

use crate::{Long, Word, either};
use crate::files::error::INVALID_PARAMETER;
use crate::gdi;
use crate::global::Global;
use crate::message::{self, Message, send, vk};
use crate::raw::{bytes, get, put};
use crate::thread::set_error;
use crate::window::{self, New, Paint, wm, ws};
use crate::{scroll, user};
use wolfos::access::Role;
use wolfos_winpe::draw::{Place, Point};
use wolfos_winpe::resource::{self, Name};

#[derive(Clone, Debug, Default)]
struct Item {
    /// MFT_*: separator 0x800, radio 0x200, drawn by its owner 0x100.
    kind: u32,
    /// MFS_*: grayed 3, checked 8, highlighted 0x80, the default 0x1000.
    state: u32,
    id: u32,
    text: String,
    inside: Word,
    data: Word,
    /// Bitmaps: not checked, checked, its own.
    marks: [Word; 3],
}
impl Item {
    fn separator(&self) -> bool {
        self.kind & 0x800 != 0
    }
    fn grayed(&self) -> bool {
        self.state & 3 != 0
    }
}
#[derive(Clone, Debug, Default)]
struct Menu {
    items: Vec<Item>,
    data: Word,
}
struct Menus {
    all: BTreeMap<Word, Menu>,
    last: Word,
    /// Tables of keys: FVIRTKEY and the like, key, command.
    keys: BTreeMap<Word, Vec<(u8, u16, u16)>>,
    /// Whether a menu has the keys and the pointer now.
    open: bool,
}
static MENUS: Global<Menus> = Global::new(Menus { all: BTreeMap::new(), last: 0x1000_0000, keys: BTreeMap::new(), open: false });

fn with<R>(menu: Word, f: impl FnOnce(&mut Menu) -> R) -> Option<R> {
    let answer = MENUS.get().all.get_mut(&menu).map(f);
    if answer.is_none() {
        // ERROR_INVALID_MENU_HANDLE
        set_error(1401);
    }
    answer
}
fn items(menu: Word) -> Vec<Item> {
    MENUS.get().all.get(&menu).map(|m| m.items.clone()).unwrap_or_default()
}
fn add(menu: Menu) -> Word {
    let mut menus = MENUS.get();
    menus.last += 4;
    let handle = menus.last;
    menus.all.insert(handle, menu);
    handle
}
fn from_lines(lines: Vec<resource::Line>) -> Word {
    let items = lines.into_iter().map(|line| Item {
        kind: line.flags & 0xb60,
        state: line.flags & 0x108b,
        id: line.id,
        inside: line.inside.map_or(0, from_lines),
        text: line.text,
        ..Item::default()
    }).collect();
    add(Menu { items, data: 0 })
}
pub fn load(module: Word, name: Name) -> Word {
    match user::resource(module, &Name::Number(resource::MENU), &name) {
        Some(from) => from_memory(from.as_ptr()),
        None => 0,
    }
}
fn from_memory(at: *const u8) -> Word {
    resource::menu(&|n| Some(get(at.cast::<u16>().wrapping_add(n)))).map_or(0, from_lines)
}
pub extern "win64" fn load_indirect(at: *const u8) -> Word {
    from_memory(at)
}
pub extern "win64" fn load_a(module: Word, name: Word) -> Word {
    load(module, user::name(name, false))
}
pub extern "win64" fn load_w(module: Word, name: Word) -> Word {
    load(module, user::name(name, true))
}
pub extern "win64" fn create() -> Word {
    add(Menu::default())
}
pub fn destroy_menu(menu: Word) -> bool {
    let Some(gone) = MENUS.get().all.remove(&menu) else { return false };
    gone.items.iter().filter(|i| i.inside != 0).for_each(|i| {
        destroy_menu(i.inside);
    });
    true
}
pub extern "win64" fn destroy(menu: Word) -> u32 {
    destroy_menu(menu).into()
}
pub extern "win64" fn is_menu(menu: Word) -> u32 {
    MENUS.get().all.contains_key(&menu).into()
}

/// The menu an item is in and its number there, by number or by command.
fn find(menu: Word, which: u32, by_place: bool) -> Option<(Word, usize)> {
    let items = items(menu);
    if by_place {
        return ((which as usize) < items.len()).then_some((menu, which as usize));
    }
    // What opens a menu is found by its handle, too.
    let own = items.iter().position(|i| i.inside == 0 && i.id == which && !i.separator() || i.inside != 0 && i.inside as u32 == which);
    own.map(|n| (menu, n)).or_else(|| items.iter().filter(|i| i.inside != 0).find_map(|i| find(i.inside, which, false)))
}
fn change<R>(menu: Word, which: u32, by_place: bool, f: impl FnOnce(&mut Item) -> R) -> Option<R> {
    let (menu, n) = find(menu, which, by_place)?;
    with(menu, |m| f(&mut m.items[n]))
}
const BY_PLACE: u32 = 0x400;

fn old_item(flags: u32, id: Word, text: String) -> Item {
    let opens = flags & 0x10 != 0;
    Item {
        kind: flags & 0xb64 & !4 | flags & 4,
        state: flags & 0x108b,
        id: if opens { 0 } else { id as u32 },
        inside: if opens { id } else { 0 },
        text,
        ..Item::default()
    }
}
fn insert(menu: Word, before: u32, flags: u32, item: Item) -> u32 {
    let place = if before == u32::MAX { None } else { find(menu, before, flags & BY_PLACE != 0) };
    let (menu, at) = place.unwrap_or((menu, usize::MAX));
    with(menu, |m| {
        let at = at.min(m.items.len());
        m.items.insert(at, item);
    }).is_some().into()
}
/// Bitmaps in the place of text are not shown: only text is taken.
fn old_text(flags: u32, at: Word, wide: bool) -> String {
    if flags & 0x904 != 0 || at >> 16 == 0 { String::new() } else { window::name_at(at, wide) }
}
pub extern "win64" fn append_a(menu: Word, flags: u32, id: Word, text: Word) -> u32 {
    insert(menu, u32::MAX, flags, old_item(flags, id, old_text(flags, text, false)))
}
pub extern "win64" fn append_w(menu: Word, flags: u32, id: Word, text: Word) -> u32 {
    insert(menu, u32::MAX, flags, old_item(flags, id, old_text(flags, text, true)))
}
pub extern "win64" fn insert_a(menu: Word, before: u32, flags: u32, id: Word, text: Word) -> u32 {
    insert(menu, before, flags, old_item(flags, id, old_text(flags, text, false)))
}
pub extern "win64" fn insert_w(menu: Word, before: u32, flags: u32, id: Word, text: Word) -> u32 {
    insert(menu, before, flags, old_item(flags, id, old_text(flags, text, true)))
}
fn modify(menu: Word, which: u32, flags: u32, new: Item) -> u32 {
    change(menu, which, flags & BY_PLACE != 0, |item| *item = Item { marks: item.marks, data: item.data, ..new }).is_some().into()
}
pub extern "win64" fn modify_a(menu: Word, which: u32, flags: u32, id: Word, text: Word) -> u32 {
    modify(menu, which, flags, old_item(flags, id, old_text(flags, text, false)))
}
pub extern "win64" fn modify_w(menu: Word, which: u32, flags: u32, id: Word, text: Word) -> u32 {
    modify(menu, which, flags, old_item(flags, id, old_text(flags, text, true)))
}
fn take_out(menu: Word, which: u32, flags: u32) -> Option<Item> {
    let (menu, n) = find(menu, which, flags & BY_PLACE != 0)?;
    with(menu, |m| m.items.remove(n))
}
pub extern "win64" fn remove(menu: Word, which: u32, flags: u32) -> u32 {
    take_out(menu, which, flags).is_some().into()
}
pub extern "win64" fn delete(menu: Word, which: u32, flags: u32) -> u32 {
    let Some(item) = take_out(menu, which, flags) else { return 0 };
    if item.inside != 0 {
        destroy_menu(item.inside);
    }
    1
}
pub extern "win64" fn count(menu: Word) -> i32 {
    with(menu, |m| m.items.len() as i32).unwrap_or(-1)
}
pub extern "win64" fn inside(menu: Word, n: i32) -> Word {
    items(menu).get(n as usize).map_or(0, |i| i.inside)
}
pub extern "win64" fn item_id(menu: Word, n: i32) -> u32 {
    items(menu).get(n as usize).map_or(u32::MAX, |i| if i.inside != 0 { u32::MAX } else { i.id })
}
pub extern "win64" fn check(menu: Word, which: u32, flags: u32) -> u32 {
    change(menu, which, flags & BY_PLACE != 0, |item| {
        let old = item.state & 8;
        item.state = item.state & !8 | flags & 8;
        old
    }).unwrap_or(u32::MAX)
}
pub extern "win64" fn check_radio(menu: Word, first: u32, last: u32, which: u32, flags: u32) -> u32 {
    let mut any = false;
    for n in first..=last {
        change(menu, n, flags & BY_PLACE != 0, |item| {
            any |= n == which;
            item.state = item.state & !8 | if n == which { 8 } else { 0 };
            if n == which {
                item.kind |= 0x200;
            }
        });
    }
    any.into()
}
pub extern "win64" fn enable(menu: Word, which: u32, flags: u32) -> u32 {
    change(menu, which, flags & BY_PLACE != 0, |item| {
        let old = item.state & 3;
        item.state = item.state & !3 | flags & 3;
        old
    }).unwrap_or(u32::MAX)
}
pub extern "win64" fn state(menu: Word, which: u32, flags: u32) -> u32 {
    let Some((menu, n)) = find(menu, which, flags & BY_PLACE != 0) else { return u32::MAX };
    let item = &items(menu)[n];
    let flags = item.state | item.kind;
    if item.inside == 0 { flags } else { flags & 0xff | 0x10 | (items(item.inside).len() as u32) << 8 }
}
fn get_text(menu: Word, which: u32, flags: u32) -> Option<String> {
    find(menu, which, flags & BY_PLACE != 0).map(|(menu, n)| items(menu)[n].text.clone())
}
pub extern "win64" fn text_a(menu: Word, which: u32, to: *mut u8, room: i32, flags: u32) -> i32 {
    let Some(text) = get_text(menu, which, flags) else { return 0 };
    if to.is_null() { text.len() as i32 } else { message::give_text(text.as_bytes(), to, room.max(0) as usize) as i32 }
}
pub extern "win64" fn text_w(menu: Word, which: u32, to: *mut u16, room: i32, flags: u32) -> i32 {
    let Some(text) = get_text(menu, which, flags) else { return 0 };
    let text: Vec<u16> = text.encode_utf16().collect();
    if to.is_null() { text.len() as i32 } else { message::give_text(&text, to, room.max(0) as usize) as i32 }
}
pub extern "win64" fn set_marks(menu: Word, which: u32, flags: u32, no: Word, yes: Word) -> u32 {
    change(menu, which, flags & BY_PLACE != 0, |item| {
        item.marks[0] = no;
        item.marks[1] = yes;
    }).is_some().into()
}
pub extern "win64" fn set_default(menu: Word, which: u32, by_place: u32) -> u32 {
    with(menu, |m| m.items.iter_mut().for_each(|i| i.state &= !0x1000));
    (which == u32::MAX || change(menu, which, by_place != 0, |item| item.state |= 0x1000).is_some()).into()
}
pub extern "win64" fn get_default(menu: Word, by_place: u32, _flags: u32) -> u32 {
    let items = items(menu);
    items.iter().position(|i| i.state & 0x1000 != 0).map_or(u32::MAX, |n| if by_place != 0 { n as u32 } else { items[n].id })
}

/// MENUITEMINFO: size, mask, type, state, id, then four pointers, the data,
/// the text, its length, and a bitmap.
fn read_info(item: &mut Item, from: *const u8, wide: bool) {
    let word = |n: usize| get(from.wrapping_add(n).cast::<u32>());
    let long = |n: usize| get(from.wrapping_add(n).cast::<Word>());
    let mask = word(4);
    if mask & 0x110 != 0 {
        item.kind = word(8);
    }
    if mask & 1 != 0 {
        item.state = word(12);
    }
    if mask & 2 != 0 {
        item.id = word(16);
    }
    if mask & 4 != 0 {
        item.inside = long(either(24, 20));
    }
    if mask & 8 != 0 {
        (item.marks[1], item.marks[0]) = (long(either(32, 24)), long(either(40, 28)));
    }
    if mask & 0x20 != 0 {
        item.data = long(either(48, 32));
    }
    if mask & 0x40 != 0 || mask & 0x10 != 0 && item.kind & 0x904 == 0 {
        item.text = if long(either(56, 36)) == 0 { String::new() } else { window::name_at(long(either(56, 36)), wide) };
    }
    if mask & 0x80 != 0 && word(0) >= either(80, 48) {
        item.marks[2] = long(either(72, 44));
    }
}
fn write_info(item: &Item, to: *mut u8, wide: bool) {
    let word = |n: usize, v: u32| put(to.wrapping_add(n).cast(), v);
    let long = |n: usize, v: Word| put(to.wrapping_add(n).cast(), v);
    let mask = get(to.wrapping_add(4).cast::<u32>());
    if mask & 0x110 != 0 {
        word(8, item.kind);
    }
    if mask & 1 != 0 {
        word(12, item.state);
    }
    if mask & 2 != 0 {
        word(16, item.id);
    }
    if mask & 4 != 0 {
        long(either(24, 20), item.inside);
    }
    if mask & 8 != 0 {
        long(either(32, 24), item.marks[1]);
        long(either(40, 28), item.marks[0]);
    }
    if mask & 0x20 != 0 {
        long(either(48, 32), item.data);
    }
    if mask & 0x50 != 0 {
        let at = get(to.wrapping_add(either(56, 36)).cast::<Word>());
        let room = get(to.wrapping_add(either(64, 40)).cast::<u32>()) as usize;
        let units: Vec<u16> = item.text.encode_utf16().collect();
        let length = match (at, wide) {
            (0, true) => units.len(),
            (0, false) => item.text.len(),
            (_, true) => message::give_text(&units, at as *mut u16, room),
            (_, false) => message::give_text(item.text.as_bytes(), at as *mut u8, room),
        };
        word(either(64, 40), length as u32);
    }
    if mask & 0x80 != 0 && get(to.cast::<u32>()) >= either(80, 48) {
        long(either(72, 44), item.marks[2]);
    }
}
fn insert_info(menu: Word, before: u32, by_place: u32, from: *const u8, wide: bool) -> u32 {
    let mut item = Item::default();
    read_info(&mut item, from, wide);
    insert(menu, before, if by_place != 0 { BY_PLACE } else { 0 }, item)
}
pub extern "win64" fn insert_item_a(menu: Word, before: u32, by_place: u32, from: *const u8) -> u32 {
    insert_info(menu, before, by_place, from, false)
}
pub extern "win64" fn insert_item_w(menu: Word, before: u32, by_place: u32, from: *const u8) -> u32 {
    insert_info(menu, before, by_place, from, true)
}
pub extern "win64" fn set_item_a(menu: Word, which: u32, by_place: u32, from: *const u8) -> u32 {
    change(menu, which, by_place != 0, |item| read_info(item, from, false)).is_some().into()
}
pub extern "win64" fn set_item_w(menu: Word, which: u32, by_place: u32, from: *const u8) -> u32 {
    change(menu, which, by_place != 0, |item| read_info(item, from, true)).is_some().into()
}
fn item_info(menu: Word, which: u32, by_place: u32, to: *mut u8, wide: bool) -> u32 {
    match find(menu, which, by_place != 0) {
        Some((menu, n)) => {
            write_info(&items(menu)[n], to, wide);
            1
        }
        None => 0,
    }
}
pub extern "win64" fn get_item_a(menu: Word, which: u32, by_place: u32, to: *mut u8) -> u32 {
    item_info(menu, which, by_place, to, false)
}
pub extern "win64" fn get_item_w(menu: Word, which: u32, by_place: u32, to: *mut u8) -> u32 {
    item_info(menu, which, by_place, to, true)
}
/// MENUINFO: only its data is kept.
pub extern "win64" fn set_info(menu: Word, from: *const u8) -> u32 {
    let mask = get(from.wrapping_add(4).cast::<u32>());
    let data = get(from.wrapping_add(either(32, 24)).cast::<Word>());
    with(menu, |m| {
        if mask & 8 != 0 {
            m.data = data;
        }
    }).is_some().into()
}
pub extern "win64" fn get_info(menu: Word, to: *mut u8) -> u32 {
    let mask = get(to.wrapping_add(4).cast::<u32>());
    let Some(data) = with(menu, |m| m.data) else { return 0 };
    if mask & 8 != 0 {
        put(to.wrapping_add(either(32, 24)).cast(), data);
    }
    1
}
/// The menu every window has for its title; here it can only be asked for,
/// since the desktop has the title.
pub extern "win64" fn system_menu(window: Word, back: u32) -> Word {
    if back != 0 || window::is_window(window) == 0 {
        return 0;
    }
    const NAME: &str = "WolfBridge.SystemMenu";
    let known = window::get_prop_w(window, NAME.encode_utf16().chain([0]).collect::<Vec<u16>>().as_ptr() as Word);
    if known != 0 {
        return known;
    }
    let item = |id: u32, text: &str| Item { id, text: text.into(), kind: if text.is_empty() { 0x800 } else { 0 }, ..Item::default() };
    let menu = add(Menu { items: [item(0xf120, "&Restore"), item(0xf030, "Ma&ximize"), item(0, ""), item(0xf060, "&Close\tAlt+F4")].into(), data: 0 });
    window::set_prop_w(window, NAME.encode_utf16().chain([0]).collect::<Vec<u16>>().as_ptr() as Word, menu);
    menu
}

// Drawing.

fn font_dc(window: Word) -> Word {
    let dc = window::get_window_dc(window);
    gdi::select_object(dc, gdi::GUI_FONT);
    dc
}
fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}
/// Text without the `&` before the letter that chooses it.
fn plain(text: &str) -> Vec<u16> {
    user::without_marks(&units(text)).0
}
/// What a bar shows of an item: not the keys that do the same, after a tab.
fn word(item: &Item) -> &str {
    item.text.split('\t').next().unwrap_or("")
}
/// Where each word of a bar is, along it.
fn bar_places(dc: Word, menu: Word, place: Place) -> Vec<Place> {
    let mut x = place.left;
    items(menu).iter().map(|item| {
        let wide = gdi::extent(dc, &plain(word(item))).0 + 16;
        x += wide;
        Place { left: x - wide, right: x, ..place }
    }).collect()
}
pub fn draw_bar(window: Word, dc: Word, menu: Word, place: Place, on: Option<usize>) {
    gdi::fill(dc, place, gdi::system_brush(30));
    gdi::select_object(dc, gdi::GUI_FONT);
    gdi::set_back_mode(dc, 1);
    let marks = on.is_some();
    for (n, (item, at)) in items(menu).iter().zip(bar_places(dc, menu, place)).enumerate() {
        let chosen = on == Some(n);
        if chosen {
            gdi::fill(dc, at, gdi::system_brush(13));
        }
        gdi::set_text_colour(dc, gdi::system(if item.grayed() { 17 } else if chosen { 14 } else { 7 }));
        user::draw_text(dc, &units(word(item)), &mut at.clone(), 0x25 | if marks { 0 } else { 0x10_0000 });
    }
    let _ = window;
}

const ROW: i32 = 22;
const LINE: i32 = 7;
/// Before the text, and after it for what opens.
const MARK: i32 = 26;

fn rows(items: &[Item], width: i32) -> Vec<Place> {
    let mut y = 2;
    items.iter().map(|item| {
        let height = if item.separator() { LINE } else { ROW };
        y += height;
        Place::new(2, y - height, width - 2, y)
    }).collect()
}
struct Open {
    menu: Word,
    window: Word,
    chosen: Option<usize>,
    /// Lines that do not fit are reached by going on.
    first: i32,
}
/// A menu's window at a place of the screen; `beside` is what it opens from.
fn open(owner: Word, menu: Word, at: Point, beside: Option<Place>, right: bool, up: bool) -> Open {
    send(owner, wm::INITMENUPOPUP, menu, 0);
    let items = items(menu);
    let dc = font_dc(owner);
    let (mut wide, mut keys) = (0, 0);
    for item in &items {
        let mut parts = item.text.splitn(2, '\t');
        wide = wide.max(gdi::extent(dc, &plain(parts.next().unwrap_or(""))).0);
        keys = keys.max(parts.next().map_or(0, |k| gdi::extent(dc, &units(k)).0 + 16));
    }
    window::release_dc(owner, dc);
    let width = (MARK + wide + keys + MARK).max(60);
    let height = rows(&items, width).last().map_or(4, |r| r.bottom + 2);
    // Within the window it is drawn in.
    let screen = window::place_of(window::shown_in(owner));
    let screen = if screen.is_empty() { message::screen() } else { screen };
    let (mut x, mut y) = (if right { at.0 - width } else { at.0 }, if up { at.1 - height } else { at.1 });
    if x + width > screen.right {
        x = beside.map_or(screen.right - width, |b| b.left - width + 2);
    }
    if y + height > screen.bottom {
        y = match beside {
            Some(_) => screen.bottom - height,
            None if at.1 - height >= screen.top => at.1 - height,
            None => screen.bottom - height,
        };
    }
    let (x, y) = (x.max(screen.left), y.max(screen.top));
    let window = window::make(New {
        ex: 0x800_0088,
        class: "#32768",
        text: &[],
        style: ws::POPUP,
        place: (x, y, width, height),
        parent: owner,
        menu: 0,
        instance: 0,
        with: menu,
    });
    let open = Open { menu, window, chosen: None, first: 0 };
    window::show_window_as(window, 4);
    open
}
impl Open {
    fn choose(&mut self, owner: Word, chosen: Option<usize>) {
        if self.chosen == chosen {
            return;
        }
        self.chosen = chosen;
        window::with(self.window, |w| w.state = Some(Box::new(chosen)));
        window::invalidate(self.window, None, false);
        tell(owner, self.menu, chosen);
    }
    fn at(&self, at: Point) -> Option<usize> {
        let place = window::place_of(self.window);
        let items = items(self.menu);
        let n = rows(&items, place.width()).iter().position(|r| r.holds(at.0 - place.left, at.1 - place.top - self.first))?;
        (!items[n].separator()).then_some(n)
    }
    fn row(&self, n: usize) -> Place {
        let place = window::place_of(self.window);
        rows(&items(self.menu), place.width()).get(n).map_or(place, |r| r.moved(place.left, place.top))
    }
    fn holds(&self, at: Point) -> bool {
        window::place_of(self.window).holds(at.0, at.1)
    }
    fn next(&self, by: i32) -> Option<usize> {
        let items = items(self.menu);
        let count = items.len() as i32;
        let from = self.chosen.map_or(if by > 0 { -1 } else { count }, |n| n as i32);
        (1..=count).map(|n| (from + by * n).rem_euclid(count) as usize).find(|&n| !items[n].separator())
    }
}
/// WM_MENUSELECT
fn tell(owner: Word, menu: Word, chosen: Option<usize>) {
    let items = items(menu);
    let Some(item) = chosen.and_then(|n| items.get(n)) else { return };
    let id = if item.inside != 0 { chosen.unwrap_or(0) as Word } else { item.id.into() };
    let flags = Word::from(item.state & 0xb | item.kind & 0x900 | if item.inside != 0 { 0x10 } else { 0 } | 0x80);
    send(owner, wm::MENUSELECT, id & 0xffff | flags << 16, menu as Long);
}
/// The window of an open menu.
pub extern "win64" fn proc(window: Word, what: u32, w: Word, l: Long) -> Long {
    match what {
        wm::CREATE => {
            let menu = get(l as *const window::Create).with;
            window::with(window, |w| {
                w.data = menu as Long;
                w.state = Some(Box::new(None::<usize>));
            });
            return 0;
        }
        wm::ERASEBKGND => return 1,
        wm::PAINT => {
            let mut paint = Paint::default();
            let dc = window::begin_paint(window, &mut paint);
            let menu = window::with(window, |w| w.data).unwrap_or(0) as Word;
            let chosen = window::state::<Option<usize>, _>(window, |c| *c).flatten();
            let (width, height) = window::client_size(window);
            let all = Place::new(0, 0, width, height);
            gdi::fill(dc, all, gdi::system_brush(4));
            user::frame_rect(dc, &all, gdi::system_brush(16));
            gdi::select_object(dc, gdi::GUI_FONT);
            gdi::set_back_mode(dc, 1);
            let items = items(menu);
            for (n, (item, row)) in items.iter().zip(rows(&items, width)).enumerate() {
                draw_row(dc, item, row, chosen == Some(n), window);
            }
            window::end_paint(window, &paint);
            return 0;
        }
        wm::MOUSEACTIVATE => return 3,
        _ => {}
    }
    window::default_w(window, what, w, l)
}
fn draw_row(dc: Word, item: &Item, row: Place, chosen: bool, _window: Word) {
    if item.separator() {
        let y = (row.top + row.bottom) / 2;
        gdi::fill(dc, Place::new(row.left + MARK, y, row.right - 2, y + 1), gdi::system_brush(16));
        return;
    }
    if chosen {
        gdi::fill(dc, row, gdi::system_brush(13));
    }
    let ink = gdi::system(if item.grayed() { 17 } else if chosen { 14 } else { 7 });
    gdi::set_text_colour(dc, ink);
    let mark = Place { right: row.left + MARK - 4, ..row };
    let picture = if item.state & 8 != 0 { item.marks[1] } else { item.marks[0] };
    let picture = if picture != 0 { picture } else { item.marks[2] };
    if let Some((picture, _)) = gdi::bitmap_copy(picture) {
        let (wide, tall) = (picture.width.min(mark.width()), picture.height.min(mark.height()));
        let to = Place::sized(mark.left + (mark.width() - wide) / 2, mark.top + (mark.height() - tall) / 2, wide, tall);
        let mut picture = picture;
        // Only one that says how much of it is seen has any alpha.
        if picture.pixels.iter().all(|p| p >> 24 == 0) {
            picture.pixels.iter_mut().for_each(|p| *p |= 0xff00_0000);
        }
        gdi::draw_sign(dc, to, &picture, &[]);
    } else if item.state & 8 != 0 {
        let sign = if item.kind & 0x200 != 0 { 0x25cf } else { 0x2713 };
        user::draw_text(dc, &[sign], &mut mark.clone(), 0x25);
    }
    let mut parts = item.text.splitn(2, '\t');
    let mut text = Place { left: row.left + MARK, right: row.right - 8, ..row };
    user::draw_text(dc, &units(parts.next().unwrap_or("")), &mut text.clone(), 0x24);
    if let Some(keys) = parts.next() {
        text.right -= 12;
        user::draw_text(dc, &units(keys), &mut text, 0x826);
    }
    if item.inside != 0 {
        scroll::arrow(dc, Place { left: row.right - 18, ..row }, 3, gdi::colour(ink));
    }
}

// Choosing.

/// The letter that chooses an item: after `&`, or its first.
fn letter(text: &str) -> Option<char> {
    let (_, mark) = user::without_marks(&units(text));
    let plain = plain(text);
    let unit = *plain.get(mark.unwrap_or(0))?;
    char::from_u32(unit.into()).and_then(|c| c.to_lowercase().next())
}
struct Bar {
    window: Word,
    menu: Word,
    /// Of the bar's words, on the screen.
    places: Vec<Place>,
    place: Place,
}
impl Bar {
    fn draw(&self, on: Option<usize>) {
        let dc = window::get_window_dc(self.window);
        draw_bar(self.window, dc, self.menu, self.place, on);
        window::release_dc(self.window, dc);
    }
}
enum Done {
    /// The command, and the menu it is in.
    Chosen(u32),
    Nothing,
}
/// Let the person choose, until it is done. `open_` are the menus that are
/// open, the first one first.
fn choose(owner: Word, bar: Option<&Bar>, mut on: Option<usize>, mut stack: Vec<Open>, right_too: bool, mut pressed: bool) -> Done {
    let mut done = Done::Nothing;
    let close_from = |stack: &mut Vec<Open>, n: usize| {
        while stack.len() > n {
            if let Some(open) = stack.pop() {
                window::destroy(open.window);
                send(owner, wm::UNINITMENUPOPUP, open.menu, 0);
            }
        }
    };
    // Open what a word of the bar opens.
    let open_bar = |bar: &Bar, n: usize, stack: &mut Vec<Open>, by_keys: bool| -> Option<u32> {
        close_from(stack, 0);
        bar.draw(Some(n));
        tell(owner, bar.menu, Some(n));
        let items = items(bar.menu);
        let item = &items[n];
        if item.inside == 0 {
            return None;
        }
        let place = bar.places[n];
        stack.push(open(owner, item.inside, (place.left, place.bottom), None, false, false));
        if by_keys {
            let next = stack[0].next(1);
            stack[0].choose(owner, next);
        }
        None
    };
    if let (Some(bar), Some(n)) = (bar, on.filter(|_| stack.is_empty() && pressed)) {
        open_bar(bar, n, &mut stack, false);
    }
    MENUS.get().open = true;
    message::set_capture(owner);
    let started = message::next_place();
    message::modal(|m: &Message| {
        if message::captured() != owner {
            return false;
        }
        message::hook(-1, 2, 0, m as *const Message as Long);
        // Take what is chosen, or open what it opens.
        let take = |stack: &mut Vec<Open>, by_keys: bool| -> Option<bool> {
            let last = stack.last()?;
            let n = last.chosen?;
            let items = items(last.menu);
            let item = &items[n];
            if item.grayed() {
                return Some(true);
            }
            if item.inside != 0 {
                let row = last.row(n);
                let mut next = open(owner, item.inside, (row.right - 2, row.top - 2), Some(row), false, false);
                if by_keys {
                    let first = next.next(1);
                    next.choose(owner, first);
                }
                stack.push(next);
                return Some(true);
            }
            Some(false)
        };
        let command = |stack: &Vec<Open>| stack.last().and_then(|o| o.chosen.map(|n| items(o.menu)[n].id));
        match m.what {
            wm::MOUSEMOVE | wm::NCMOUSEMOVE => {
                if let Some(level) = (0..stack.len()).rev().find(|&n| stack[n].holds(m.at)) {
                    let n = stack[level].at(m.at);
                    if stack[level].chosen != n {
                        close_from(&mut stack, level + 1);
                        stack[level].choose(owner, n);
                        let opens = n.is_some_and(|n| items(stack[level].menu)[n].inside != 0);
                        if opens {
                            take(&mut stack, false);
                        }
                    }
                } else if let Some(bar) = bar {
                    let n = bar.places.iter().position(|p| p.holds(m.at.0, m.at.1));
                    if n.is_some() && n != on && !stack.is_empty() {
                        on = n;
                        open_bar(bar, n.unwrap_or(0), &mut stack, false);
                    }
                } else if let Some(last) = stack.last_mut() {
                    last.choose(owner, None);
                }
            }
            wm::LBUTTONDOWN | wm::RBUTTONDOWN | wm::LBUTTONDBLCLK => {
                pressed = true;
                if stack.iter().any(|o| o.holds(m.at)) {
                    return true;
                }
                let word = bar.and_then(|bar| bar.places.iter().position(|p| p.holds(m.at.0, m.at.1)));
                match (bar, word) {
                    (Some(bar), Some(n)) if stack.is_empty() || Some(n) != on => {
                        on = Some(n);
                        open_bar(bar, n, &mut stack, false);
                    }
                    _ => return false,
                }
            }
            wm::LBUTTONUP | wm::RBUTTONUP => {
                if m.what == wm::RBUTTONUP && !right_too && bar.is_none() && !pressed {
                    return true;
                }
                let moved = (m.at.0 - started.0).abs() > 4 || (m.at.1 - started.1).abs() > 4;
                let Some(level) = (0..stack.len()).rev().find(|&n| stack[n].holds(m.at)) else {
                    // A word without a menu of its own is chosen at once.
                    if let (Some(bar), Some(n)) = (bar, on)
                        && bar.places[n].holds(m.at.0, m.at.1)
                    {
                        let item = &items(bar.menu)[n];
                        if item.inside == 0 {
                            if !item.grayed() {
                                done = Done::Chosen(item.id);
                            }
                            return false;
                        }
                    }
                    return true;
                };
                if !pressed && !moved || stack[level].chosen.is_none() {
                    return true;
                }
                if level + 1 == stack.len()
                    && take(&mut stack, false) == Some(false)
                {
                    done = command(&stack).map_or(Done::Nothing, Done::Chosen);
                    return false;
                }
            }
            wm::KEYDOWN | wm::SYSKEYDOWN => match m.w as u16 {
                vk::ESCAPE => {
                    if stack.len() <= 1 {
                        if stack.is_empty() || bar.is_none() {
                            return false;
                        }
                        close_from(&mut stack, 0);
                        if let Some(bar) = bar {
                            bar.draw(on);
                        }
                    } else {
                        let keep = stack.len() - 1;
                        close_from(&mut stack, keep);
                    }
                }
                vk::MENU | 0x79 => return false,
                vk::UP | vk::DOWN => {
                    if let Some(last) = stack.last_mut() {
                        let next = last.next(if m.w as u16 == vk::DOWN { 1 } else { -1 });
                        last.choose(owner, next);
                    } else if let (Some(bar), Some(n)) = (bar, on) {
                        open_bar(bar, n, &mut stack, true);
                    }
                }
                vk::RETURN => {
                    if stack.is_empty() {
                        if let (Some(bar), Some(n)) = (bar, on) {
                            let item = &items(bar.menu)[n];
                            if item.inside == 0 && !item.grayed() {
                                done = Done::Chosen(item.id);
                                return false;
                            }
                            open_bar(bar, n, &mut stack, true);
                        }
                    } else if take(&mut stack, true) == Some(false) {
                        done = command(&stack).map_or(Done::Nothing, Done::Chosen);
                        return false;
                    }
                }
                key @ (vk::LEFT | vk::RIGHT) => {
                    let forward = key == vk::RIGHT;
                    let opens = stack.last().and_then(|o| o.chosen.map(|n| items(o.menu)[n].inside != 0)) == Some(true);
                    if forward && opens {
                        take(&mut stack, true);
                    } else if !forward && stack.len() > 1 {
                        let keep = stack.len() - 1;
                        close_from(&mut stack, keep);
                    } else if let Some(bar) = bar.filter(|b| !b.places.is_empty()) {
                        let count = bar.places.len();
                        let n = (on.unwrap_or(0) + if forward { 1 } else { count - 1 }) % count;
                        on = Some(n);
                        if stack.is_empty() {
                            bar.draw(on);
                            tell(owner, bar.menu, on);
                        } else {
                            open_bar(bar, n, &mut stack, true);
                        }
                    }
                }
                _ => {}
            },
            wm::CHAR | wm::SYSCHAR => {
                let Some(wanted) = char::from_u32(m.w as u32).and_then(|c| c.to_lowercase().next()).filter(|c| !c.is_control()) else { return true };
                let menu = stack.last().map(|o| o.menu).or(bar.map(|b| b.menu)).unwrap_or(0);
                let fits: Vec<usize> = items(menu).iter().enumerate().filter(|(_, i)| !i.separator() && letter(&i.text) == Some(wanted)).map(|(n, _)| n).collect();
                let now = stack.last().map_or(on, |o| o.chosen);
                let Some(&n) = fits.iter().find(|&&n| Some(n) > now).or(fits.first()) else {
                    message::beep();
                    return true;
                };
                match (stack.last_mut(), bar) {
                    (Some(last), _) => {
                        last.choose(owner, Some(n));
                        if fits.len() == 1 && take(&mut stack, true) == Some(false) {
                            done = command(&stack).map_or(Done::Nothing, Done::Chosen);
                            return false;
                        }
                    }
                    (None, Some(bar)) => {
                        on = Some(n);
                        let item = &items(bar.menu)[n];
                        if item.inside == 0 && !item.grayed() {
                            done = Done::Chosen(item.id);
                            return false;
                        }
                        open_bar(bar, n, &mut stack, true);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        true
    });
    close_from(&mut stack, 0);
    MENUS.get().open = false;
    if message::captured() == owner {
        message::release_capture();
    }
    if let Some(bar) = bar {
        bar.draw(None);
    }
    send(owner, wm::MENUSELECT, 0xffff_0000, 0);
    done
}
/// The bar of a window has the pointer (at a place of the screen) or the keys
/// (with the letter that was pressed, or 0).
pub fn track_bar(window: Word, at: Option<Point>, key: Option<u16>) {
    let menu = window::get_menu(window);
    let Some(place) = window::edges(window).and_then(|e| e.menu).filter(|_| !items(menu).is_empty() && !MENUS.get().open) else { return };
    let dc = font_dc(window);
    let corner = window::place_of(window);
    let places = bar_places(dc, menu, place).into_iter().map(|p| p.moved(corner.left, corner.top)).collect();
    window::release_dc(window, dc);
    let bar = Bar { window, menu, places, place };
    let mut on = at.map(|at| bar.places.iter().position(|p| p.holds(at.0, at.1)));
    if on == Some(None) {
        return;
    }
    let letter_of = key.filter(|&k| k > 32);
    if let Some(key) = letter_of {
        let wanted = char::from_u32(key.into()).and_then(|c| c.to_lowercase().next());
        let n = items(menu).iter().position(|i| letter(&i.text) == wanted);
        if n.is_none() {
            message::beep();
            return;
        }
        on = Some(n);
    }
    let on = on.unwrap_or(Some(0));
    send(window, wm::ENTERMENULOOP, 0, 0);
    send(window, wm::INITMENU, menu, 0);
    bar.draw(on);
    if key.is_some() {
        tell(window, menu, on);
    }
    let done = choose(window, Some(&bar), on, Vec::new(), false, at.is_some() || letter_of.is_some());
    send(window, wm::EXITMENULOOP, 0, 0);
    if let Done::Chosen(id) = done {
        message::post(window, wm::COMMAND, id.into(), 0);
    }
}
/// TPM_*: centre 4, right 8, over it 0x20 as half and 0x20, the command as the
/// answer 0x100, no messages 0x80, either button 2.
fn popup(menu: Word, flags: u32, at: Point, owner: Word) -> u32 {
    if window::is_window(owner) == 0 || is_menu(menu) == 0 {
        set_error(INVALID_PARAMETER);
        return 0;
    }
    if MENUS.get().open {
        // ERROR_POPUP_ALREADY_ACTIVE
        set_error(1446);
        return 0;
    }
    let quiet = flags & 0x80 != 0;
    if !quiet {
        send(owner, wm::ENTERMENULOOP, 1, 0);
        send(owner, wm::INITMENU, menu, 0);
    }
    let first = open(owner, menu, at, None, flags & 8 != 0, flags & 0x20 != 0);
    let done = choose(owner, None, None, [first].into(), flags & 2 != 0, false);
    if !quiet {
        send(owner, wm::EXITMENULOOP, 1, 0);
    }
    match done {
        Done::Chosen(id) if flags & 0x100 != 0 => id,
        Done::Chosen(id) => {
            message::post(owner, wm::COMMAND, id.into(), 0);
            1
        }
        Done::Nothing => u32::from(flags & 0x100 == 0),
    }
}
pub extern "win64" fn track_popup(menu: Word, flags: u32, x: i32, y: i32, _zero: i32, owner: Word, _place: *const Place) -> u32 {
    popup(menu, flags, (x, y), owner)
}
pub extern "win64" fn track_popup_ex(menu: Word, flags: u32, x: i32, y: i32, owner: Word, _not_over: *const u8) -> u32 {
    popup(menu, flags, (x, y), owner)
}
/// A menu of ours: texts, what they answer, and whether they can be chosen.
pub fn quick(owner: Word, at: Point, lines: &[(&str, u32, bool)]) -> u32 {
    let items = lines.iter().map(|&(text, id, on)| Item {
        kind: if text.is_empty() { 0x800 } else { 0 },
        state: if on { 0 } else { 3 },
        id,
        text: text.into(),
        ..Item::default()
    }).collect();
    let menu = add(Menu { items, data: 0 });
    let chosen = popup(menu, 0x182, at, owner);
    destroy_menu(menu);
    chosen
}
pub extern "win64" fn item_rect(window: Word, menu: Word, n: u32, to: *mut Place) -> u32 {
    let Some(place) = window::edges(window).and_then(|e| e.menu).filter(|_| window::get_menu(window) == menu) else { return 0 };
    let dc = font_dc(window);
    let places = bar_places(dc, menu, place);
    window::release_dc(window, dc);
    let corner = window::place_of(window);
    match places.get(n as usize) {
        Some(p) => {
            put(to, p.moved(corner.left, corner.top));
            1
        }
        None => 0,
    }
}
pub extern "win64" fn end_menu() -> u32 {
    if MENUS.get().open {
        message::release_capture();
    }
    1
}

// Keys that stand for commands.

fn load_keys(module: Word, name: Name) -> Word {
    match user::resource(module, &Name::Number(resource::ACCELERATOR), &name) {
        Some(from) => add_keys(resource::accelerators(from)),
        None => 0,
    }
}
fn add_keys(keys: Vec<(u8, u16, u16)>) -> Word {
    let mut menus = MENUS.get();
    menus.last += 4;
    let handle = menus.last;
    menus.keys.insert(handle, keys);
    handle
}
pub extern "win64" fn load_keys_a(module: Word, name: Word) -> Word {
    load_keys(module, user::name(name, false))
}
pub extern "win64" fn load_keys_w(module: Word, name: Word) -> Word {
    load_keys(module, user::name(name, true))
}
/// ACCEL: 6 bytes each.
pub extern "win64" fn create_keys(from: *const u8, count: i32) -> Word {
    let all = bytes(from, count.max(0) as usize * 6);
    add_keys(all.chunks_exact(6).map(|k| (k[0] & 0x1f, u16::from_le_bytes([k[2], k[3]]), u16::from_le_bytes([k[4], k[5]]))).collect())
}
pub extern "win64" fn copy_keys(keys: Word, to: *mut [u16; 3], most: i32) -> i32 {
    let table = MENUS.get().keys.get(&keys).cloned().unwrap_or_default();
    if to.is_null() {
        return table.len() as i32;
    }
    let some = &table[..table.len().min(most.max(0) as usize)];
    for (n, &(flags, key, id)) in some.iter().enumerate() {
        put(to.wrapping_add(n), [flags.into(), key, id]);
    }
    some.len() as i32
}
pub extern "win64" fn destroy_keys(keys: Word) -> u32 {
    MENUS.get().keys.remove(&keys).is_some().into()
}
pub extern "win64" fn translate(window: Word, keys: Word, m: *const Message) -> u32 {
    let m = get(m);
    let table = MENUS.get().keys.get(&keys).cloned().unwrap_or_default();
    let is = |key: u16| message::key_state(key.into()) < 0;
    let held = u8::from(is(vk::SHIFT)) << 2 | u8::from(is(vk::CONTROL)) << 3 | u8::from(is(vk::MENU)) << 4;
    let found = table.iter().find(|(flags, key, _)| match m.what {
        wm::KEYDOWN | wm::SYSKEYDOWN => flags & 1 != 0 && Word::from(*key) == m.w && flags & 0x1c == held,
        wm::CHAR => flags & 1 == 0 && Word::from(*key) == m.w && flags & 0x10 == 0,
        wm::SYSCHAR => flags & 1 == 0 && Word::from(*key) == m.w && flags & 0x10 != 0,
        _ => false,
    });
    let Some(&(_, _, id)) = found else { return 0 };
    // What the menu has greyed cannot be done by keys either.
    let menu = window::get_menu(window);
    if let Some((menu, n)) = find(menu, id.into(), false) {
        send(window, wm::INITMENU, menu, 0);
        if items(menu).get(n).is_some_and(Item::grayed) {
            return 1;
        }
    }
    if window::is_enabled(window) != 0 {
        send(window, wm::COMMAND, Word::from(id) | 1 << 16, 0);
    }
    1
}
/// What an open menu tells about itself to those who can not see it: the line
/// that is chosen.
pub fn role(w: &window::Window) -> (Option<Role>, bool, Option<String>) {
    let chosen = w.state.as_ref().and_then(|s| s.downcast_ref::<Option<usize>>()).copied().flatten();
    let items = items(w.data as Word);
    let item = chosen.and_then(|n| items.get(n));
    let text = item.map(|i| String::from_utf16_lossy(&plain(&i.text.replace('\t', " "))));
    (Some(Role::Menu), item.is_some_and(|i| i.state & 8 != 0), Some(text.unwrap_or_default()))
}
