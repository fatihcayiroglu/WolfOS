//! `NSMenu` and `NSMenuItem`. The program's menus are in a bar in its window,
//! and what opens lies over the window's own picture.

use alloc::{string::String, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use super::{
    app, event,
    event::{flag, kind},
    look, things,
    things::Side,
    view, window,
};
use crate::{
    found::{Held, list, program_name, text},
    graph,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};
use wolfos_cocoa::{
    paint::Colour,
    shape::{Point, Rect, Size},
};

#[derive(Default)]
struct Menu {
    title: Held,
    items: RefCell<Vec<Id>>,
    by_hand: Cell<bool>,
    delegate: Cell<usize>,
    above: Cell<usize>,
}
keeps!(Menu);
struct Item {
    title: Held,
    key: Held,
    mask: Cell<usize>,
    action: Cell<usize>,
    target: Cell<usize>,
    sub: Held,
    state: Cell<i64>,
    off: Cell<bool>,
    hidden: Cell<bool>,
    line: Cell<bool>,
    tag: Cell<i64>,
    about: Held,
    tip: Held,
    image: Held,
    menu: Cell<usize>,
}
impl Default for Item {
    fn default() -> Self {
        Self {
            title: Held::default(),
            key: Held::default(),
            mask: Cell::new(flag::COMMAND),
            action: Cell::new(0),
            target: Cell::new(0),
            sub: Held::default(),
            state: Cell::new(0),
            off: Cell::new(false),
            hidden: Cell::new(false),
            line: Cell::new(false),
            tag: Cell::new(0),
            about: Held::default(),
            tip: Held::default(),
            image: Held::default(),
            menu: Cell::new(0),
        }
    }
}
keeps!(Item);

pub const CLASSES: &[Own] = &[
    Own { name: "NSMenu", parent: "NSObject", keeps: keeping::<Menu>(), does: does! {
        "initWithTitle:" init; "dealloc" end; "title" title; "setTitle:" set_title; "addItem:" add; "insertItem:atIndex:" insert; "addItemWithTitle:action:keyEquivalent:" add_new;
        "insertItemWithTitle:action:keyEquivalent:atIndex:" insert_new; "removeItem:" remove; "removeItemAtIndex:" remove_at; "removeAllItems" remove_all; "itemArray" items;
        "numberOfItems" count; "itemAtIndex:" at; "indexOfItem:" place; "itemWithTitle:" with_title; "itemWithTag:" with_tag; "indexOfItemWithTitle:" place_of_title; "indexOfItemWithTag:" place_of_tag;
        "autoenablesItems" autoenables; "setAutoenablesItems:" set_autoenables; "delegate" delegate; "setDelegate:" set_delegate; "update" update; "supermenu" above; "setSupermenu:" set_above;
        "performKeyEquivalent:" key_equivalent; "setSubmenu:forItem:" set_sub_of; "performActionForItemAtIndex:" perform_at; "popUpMenuPositioningItem:atLocation:inView:" pop_up_at;
        "setShowsStateColumn:" super::ignored; "setFont:" super::ignored; "setMinimumWidth:" super::control::ignored_number; "cancelTracking" crate::block::nothing;
    }, class_does: does! { "popUpContextMenu:withEvent:forView:" pop_up_class; "menuBarVisible" super::yes; "setMenuBarVisible:" super::ignored; } },
    Own { name: "NSMenuItem", parent: "NSObject", keeps: keeping::<Item>(), does: does! {
        "initWithTitle:action:keyEquivalent:" item_init; "title" item_title; "setTitle:" item_set_title; "action" item_action; "setAction:" item_set_action; "target" item_target;
        "setTarget:" item_set_target; "keyEquivalent" item_key; "setKeyEquivalent:" item_set_key; "keyEquivalentModifierMask" item_mask; "setKeyEquivalentModifierMask:" item_set_mask;
        "submenu" item_sub; "setSubmenu:" item_set_sub; "hasSubmenu" item_has_sub; "state" item_state; "setState:" item_set_state; "isEnabled" item_on; "setEnabled:" item_set_on;
        "isHidden" item_hidden; "setHidden:" item_set_hidden; "isSeparatorItem" item_is_line; "tag" item_tag; "setTag:" item_set_tag; "representedObject" item_about;
        "setRepresentedObject:" item_set_about; "menu" item_menu; "toolTip" item_tip; "setToolTip:" item_set_tip; "image" item_image; "setImage:" item_set_image; "parentItem" super::nil;
        "setIndentationLevel:" super::ignored; "setAlternate:" super::ignored;
    }, class_does: does! { "separatorItem" separator; } },
];

fn menu(object: Id) -> &'static Menu {
    kept::<Menu>(object)
}
fn item(object: Id) -> &'static Item {
    kept::<Item>(object)
}
/// Something in the bar may look otherwise now.
fn changed() {
    for one in app::all_windows() {
        if window::of(one).has_bar.get() {
            window::dirty_all(one);
        }
    }
}

extern "C" fn init(object: Id, _: Sel, title: Id) -> Id {
    menu(object).title.set_copy(title);
    object
}
extern "C" fn end(object: Id, name: Sel) {
    for one in menu(object).items.take() {
        item(one).menu.set(0);
        objc::release(one);
    }
    objc::plain_dealloc(object, name);
}
extern "C" fn title(object: Id, _: Sel) -> Id {
    menu(object).title.get()
}
extern "C" fn set_title(object: Id, _: Sel, title: Id) {
    menu(object).title.set_copy(title);
    changed();
}
pub fn items_of(object: Id) -> Vec<Id> {
    if object.is_null() { Vec::new() } else { menu(object).items.borrow().clone() }
}
extern "C" fn insert(object: Id, _: Sel, new: Id, at: i64) {
    if new.is_null() {
        return;
    }
    if item(new).menu.get() != 0 {
        crate::found::raise("NSInternalInconsistencyException", "Item to be inserted into menu already is in another menu");
    }
    let mut all = menu(object).items.borrow_mut();
    let at = (at.max(0) as usize).min(all.len());
    all.insert(at, objc::retain(new));
    drop(all);
    item(new).menu.set(object as usize);
    let sub = item(new).sub.get();
    if !sub.is_null() {
        menu(sub).above.set(object as usize);
    }
    changed();
}
extern "C" fn add(object: Id, name: Sel, new: Id) {
    insert(object, name, new, i64::MAX);
}
extern "C" fn insert_new(object: Id, name: Sel, title: Id, action: Sel, key: Id, at: i64) -> Id {
    let new = new_item(title, action, key);
    insert(object, name, new, at);
    new
}
extern "C" fn add_new(object: Id, name: Sel, title: Id, action: Sel, key: Id) -> Id {
    insert_new(object, name, title, action, key, i64::MAX)
}
extern "C" fn remove(object: Id, _: Sel, old: Id) {
    let at = menu(object).items.borrow().iter().position(|&one| one == old);
    if let Some(at) = at {
        menu(object).items.borrow_mut().remove(at);
        item(old).menu.set(0);
        objc::autorelease(old);
        changed();
    }
}
extern "C" fn remove_at(object: Id, name: Sel, n: i64) {
    remove(object, name, at(object, name, n));
}
extern "C" fn remove_all(object: Id, name: Sel) {
    for one in items_of(object) {
        remove(object, name, one);
    }
}
extern "C" fn items(object: Id, _: Sel) -> Id {
    list::make(&items_of(object))
}
extern "C" fn count(object: Id, _: Sel) -> usize {
    menu(object).items.borrow().len()
}
extern "C" fn at(object: Id, name: Sel, n: i64) -> Id {
    let all = items_of(object);
    all.get(n as usize).copied().unwrap_or_else(|| crate::found::out_of_bounds(object, name, n as usize, all.len()))
}
fn find(object: Id, what: impl Fn(&Item) -> bool) -> Option<(usize, Id)> {
    items_of(object).into_iter().enumerate().find(|one| what(item(one.1)))
}
fn number(found: Option<(usize, Id)>) -> i64 {
    found.map_or(-1, |one| one.0 as i64)
}
extern "C" fn place(object: Id, _: Sel, one: Id) -> i64 {
    items_of(object).into_iter().position(|known| known == one).map_or(-1, |n| n as i64)
}
fn by_title(object: Id, title: Id) -> Option<(usize, Id)> {
    let title = text::units(title);
    find(object, |item| text::units(item.title.get()) == title)
}
extern "C" fn with_title(object: Id, _: Sel, title: Id) -> Id {
    by_title(object, title).map_or(null_mut(), |one| one.1)
}
extern "C" fn place_of_title(object: Id, _: Sel, title: Id) -> i64 {
    number(by_title(object, title))
}
extern "C" fn with_tag(object: Id, _: Sel, tag: i64) -> Id {
    find(object, |item| item.tag.get() == tag).map_or(null_mut(), |one| one.1)
}
extern "C" fn place_of_tag(object: Id, _: Sel, tag: i64) -> i64 {
    number(find(object, |item| item.tag.get() == tag))
}
extern "C" fn autoenables(object: Id, _: Sel) -> bool {
    !menu(object).by_hand.get()
}
extern "C" fn set_autoenables(object: Id, _: Sel, on: bool) {
    menu(object).by_hand.set(!on);
}
extern "C" fn delegate(object: Id, _: Sel) -> Id {
    menu(object).delegate.get() as Id
}
extern "C" fn set_delegate(object: Id, _: Sel, new: Id) {
    menu(object).delegate.set(new as usize);
}
extern "C" fn above(object: Id, _: Sel) -> Id {
    menu(object).above.get() as Id
}
extern "C" fn set_above(object: Id, _: Sel, new: Id) {
    menu(object).above.set(new as usize);
}
/// Which of its items somebody would take now.
extern "C" fn update(object: Id, _: Sel) {
    let delegate = menu(object).delegate.get() as Id;
    if objc::responds(delegate, sel!("menuNeedsUpdate:")) {
        send!(delegate, "menuNeedsUpdate:", object; ());
    }
    if menu(object).by_hand.get() {
        return;
    }
    for one in items_of(object) {
        let kept = item(one);
        if kept.line.get() || !kept.sub.get().is_null() {
            continue;
        }
        let action = kept.action.get() as Sel;
        let target = if action.is_null() { null_mut() } else { send!(app::shared(), "targetForAction:to:from:", action, kept.target.get() as Id, one) };
        let on = if target.is_null() {
            false
        } else if objc::responds(target, sel!("validateMenuItem:")) {
            send!(target, "validateMenuItem:", one; bool)
        } else if objc::responds(target, sel!("validateUserInterfaceItem:")) {
            send!(target, "validateUserInterfaceItem:", one; bool)
        } else {
            true
        };
        kept.off.set(!on);
    }
}
fn does(one: Id) {
    let kept = item(one);
    send!(app::shared(), "sendAction:to:from:", kept.action.get() as Sel, kept.target.get() as Id, one; bool);
}
extern "C" fn perform_at(object: Id, name: Sel, n: i64) {
    does(at(object, name, n));
}
/// Whether a key is meant that an item, or a button, says is its own.
pub fn is_key(key: &str, mask: usize, event: Id) -> bool {
    let Some(ch) = key.chars().next() else { return false };
    const ALL: usize = flag::SHIFT | flag::CONTROL | flag::OPTION | flag::COMMAND;
    let mask = (if ch.is_uppercase() { mask | flag::SHIFT } else { mask }) & ALL;
    let plain = text::shown(event::of(event).plain.get());
    let same = plain.chars().next().is_some_and(|now| now.to_lowercase().eq(ch.to_lowercase()));
    let flags = event::of(event).flags.get() & ALL;
    // Some signs need Shift to be written at all.
    same && (flags == mask || (!ch.is_alphanumeric() && !ch.is_control() && flags & !flag::SHIFT == mask))
}
extern "C" fn key_equivalent(object: Id, name: Sel, event: Id) -> bool {
    let all = items_of(object);
    if all.iter().any(|&one| is_key(&text::shown(item(one).key.get()), item(one).mask.get(), event)) {
        update(object, name);
    }
    for one in all {
        let kept = item(one);
        let sub = kept.sub.get();
        if !sub.is_null() {
            if send!(sub, "performKeyEquivalent:", event; bool) {
                return true;
            }
        } else if !kept.off.get() && !kept.hidden.get() && is_key(&text::shown(kept.key.get()), kept.mask.get(), event) {
            does(one);
            return true;
        }
    }
    false
}
extern "C" fn set_sub_of(_: Id, name: Sel, sub: Id, one: Id) {
    item_set_sub(one, name, sub);
}

// Items.

pub fn new_item(title: Id, action: Sel, key: Id) -> Id {
    objc::autorelease(item_init(objc::create(objc::class("NSMenuItem"), 0), core::ptr::null(), title, action, key))
}
extern "C" fn item_init(object: Id, _: Sel, title: Id, action: Sel, key: Id) -> Id {
    let kept = item(object);
    kept.title.set_copy(title);
    kept.action.set(action as usize);
    kept.key.set_copy(key);
    object
}
extern "C" fn separator(_: Id, _: Sel) -> Id {
    let new = new_item(text::make(""), core::ptr::null(), text::make(""));
    item(new).line.set(true);
    item(new).off.set(true);
    new
}
macro_rules! parts {
    ($($get:ident $set:ident $part:ident $kind:ty;)*) => { $(
        extern "C" fn $get(object: Id, _: Sel) -> $kind {
            item(object).$part.get() as $kind
        }
        extern "C" fn $set(object: Id, _: Sel, new: $kind) {
            item(object).$part.set(new as _);
        }
    )* };
}
parts! {
    item_mask item_set_mask mask usize;
    item_action item_set_action action Sel;
    item_target item_set_target target Id;
    item_state item_set_state state i64;
    item_hidden item_set_hidden hidden bool;
    item_tag item_set_tag tag i64;
    item_about item_set_about about Id;
    item_tip item_set_tip tip Id;
    item_image item_set_image image Id;
}
extern "C" fn item_title(object: Id, _: Sel) -> Id {
    item(object).title.get()
}
extern "C" fn item_set_title(object: Id, _: Sel, title: Id) {
    item(object).title.set_copy(title);
    changed();
}
extern "C" fn item_key(object: Id, _: Sel) -> Id {
    item(object).key.get()
}
extern "C" fn item_set_key(object: Id, _: Sel, key: Id) {
    item(object).key.set_copy(key);
}
extern "C" fn item_sub(object: Id, _: Sel) -> Id {
    item(object).sub.get()
}
extern "C" fn item_has_sub(object: Id, _: Sel) -> bool {
    !item(object).sub.get().is_null()
}
extern "C" fn item_set_sub(object: Id, _: Sel, sub: Id) {
    let kept = item(object);
    kept.sub.set(sub);
    if !sub.is_null() {
        menu(sub).above.set(kept.menu.get());
    }
    changed();
}
extern "C" fn item_on(object: Id, _: Sel) -> bool {
    !item(object).off.get()
}
extern "C" fn item_set_on(object: Id, _: Sel, on: bool) {
    item(object).off.set(!on);
}
extern "C" fn item_is_line(object: Id, _: Sel) -> bool {
    item(object).line.get()
}
extern "C" fn item_menu(object: Id, _: Sel) -> Id {
    item(object).menu.get() as Id
}
pub fn title_of(one: Id) -> Vec<u16> {
    if one.is_null() { Vec::new() } else { text::units(item(one).title.get()) }
}

// The bar.

fn font(bold: bool) -> Id {
    things::new_font(13., bold, false, false)
}
/// The titles, and from where to where each is.
fn bar_items() -> Vec<(Id, Vec<u16>, f64, f64)> {
    let mut x = 6.;
    items_of(app::main_menu()).into_iter().enumerate().filter(|one| !item(one.1).hidden.get()).map(|(n, one)| {
        // The first is the program's own, whatever its title is.
        let title = if n == 0 {
            program_name().encode_utf16().collect()
        } else {
            let own = title_of(one);
            if own.is_empty() { text::units(menu(item(one).sub.get()).title.get()) } else { own }
        };
        let from = x;
        x += libm::ceil(things::width_of(&title, font(n == 0))) + 18.;
        (one, title, from, x)
    }).collect()
}
pub fn draw_bar(window: Id, context: Id, place: Rect) {
    let to = graph::of(context);
    to.fill_rect(place, Colour::of(look::BAR));
    to.fill_rect(Rect::new(place.at.x, place.at.y, place.size.width, 1.), Colour::of(look::EDGE));
    let open = window::of(window).open.get();
    things::drawing(context, false, || {
        for (n, (_, title, from, end)) in bar_items().into_iter().enumerate() {
            let room = Rect::new(from, place.at.y + 1., end - from, place.size.height - 1.);
            let lit = open == Some(n);
            if lit {
                to.fill_round(room.within(1., 2.), 4., Colour::of(look::ACCENT));
            }
            things::draw_in(&title, font(n == 0), room, Side::Middle, false, Colour::of(if lit { look::PAPER } else { look::INK }));
        }
    });
}
fn bar_at(window: Id, at: Point) -> Option<usize> {
    let kept = window::of(window);
    if !kept.has_bar.get() || at.y < window::size_of(window).height - window::BAR {
        return None;
    }
    bar_items().iter().position(|one| at.x >= one.2 && at.x < one.3)
}
pub fn press_bar(window: Id, at: Point) {
    if let Some(n) = bar_at(window, at) {
        open_bar(window, n);
        let picked = track(window, true);
        if let Some(one) = picked {
            does(one);
        }
    }
}
fn open_bar(window: Id, n: usize) {
    close(window);
    let bar = bar_items();
    let Some(&(one, _, from, _)) = bar.get(n) else { return };
    window::of(window).open.set(Some(n));
    let sub = item(one).sub.get();
    if !sub.is_null() {
        let height = window::size_of(window).height;
        show(window, sub, Point { x: from, y: height - window::BAR }, 0., None);
    }
}

// What is open.

/// A menu one can see.
pub struct Shown {
    menu: Id,
    place: Rect,
    lit: Option<usize>,
    /// How far its rows went up, if it is higher than its place.
    up: f64,
}
const ROW: f64 = 24.;
const LINE: f64 = 9.;
const EDGE: f64 = 5.;

fn row_height(one: Id) -> f64 {
    let kept = item(one);
    if kept.hidden.get() { 0. } else if kept.line.get() { LINE } else { ROW }
}
fn key_shown(one: Id) -> String {
    let kept = item(one);
    let key = text::shown(kept.key.get());
    let Some(ch) = key.chars().next() else { return String::new() };
    let mask = kept.mask.get();
    let mut out = String::new();
    for (bit, name) in [(flag::COMMAND, "Ctrl+"), (flag::CONTROL, "Logo+"), (flag::OPTION, "Alt+"), (flag::SHIFT, "Shift+")] {
        if mask & bit != 0 || (bit == flag::SHIFT && ch.is_uppercase()) {
            out.push_str(name);
        }
    }
    match ch as u32 {
        0x0d | 3 => out.push('⏎'),
        0x1b => out.push_str("Esc"),
        8 | 0x7f => out.push('⌫'),
        0xf700 => out.push('↑'),
        0xf701 => out.push('↓'),
        0xf702 => out.push('←'),
        0xf703 => out.push('→'),
        n @ 0xf704..=0xf726 => out.push_str(&alloc::format!("F{}", n - 0xf703)),
        _ => out.extend(ch.to_uppercase()),
    }
    out
}
fn wide(units: &str) -> f64 {
    things::width_of(&units.encode_utf16().collect::<Vec<_>>(), font(false))
}
fn size_of(menu: Id) -> Size {
    let all = items_of(menu);
    let title = all.iter().map(|&one| things::width_of(&title_of(one), font(false))).fold(0., f64::max);
    let key = all.iter().map(|&one| wide(&key_shown(one))).fold(0., f64::max);
    Size { width: libm::ceil(title) + 50. + if key > 0. { libm::ceil(key) + 20. } else { 0. }, height: all.into_iter().map(row_height).sum::<f64>() + 2. * EDGE }
}
/// Its upper left corner is at `at`, or as near as the window lets it.
fn show(window: Id, menu: Id, at: Point, least: f64, lit: Option<usize>) {
    update(menu, core::ptr::null());
    let delegate = self::menu(menu).delegate.get() as Id;
    if objc::responds(delegate, sel!("menuWillOpen:")) {
        send!(delegate, "menuWillOpen:", menu; ());
    }
    let (size, room) = (size_of(menu), window::size_of(window));
    let width = size.width.max(least).min(room.width);
    let height = size.height.min(room.height);
    let x = at.x.min(room.width - width).max(0.);
    let y = (at.y - height).max(0.).min(room.height - height);
    let place = Rect::new(libm::floor(x), libm::floor(y), width, height);
    objc::retain(menu);
    window::of(window).menus.borrow_mut().push(Shown { menu, place, lit, up: 0. });
    if let Some(n) = lit {
        bring(window, n);
    }
    window::dirty(window, place.within(-6., -6.));
}
fn drop_from(window: Id, depth: usize) {
    let kept = window::of(window);
    loop {
        let gone = {
            let mut all = kept.menus.borrow_mut();
            if all.len() <= depth { None } else { all.pop() }
        };
        let Some(gone) = gone else { break };
        window::dirty(window, gone.place.within(-6., -6.));
        let delegate = menu(gone.menu).delegate.get() as Id;
        if objc::responds(delegate, sel!("menuDidClose:")) {
            send!(delegate, "menuDidClose:", gone.menu; ());
        }
        objc::autorelease(gone.menu);
    }
}
pub fn close(window: Id) {
    drop_from(window, 0);
    if window::of(window).open.take().is_some() {
        window::dirty_all(window);
    }
}
/// The rows of an open menu: from above, where each is.
fn rows(shown: &Shown) -> Vec<(usize, Id, Rect)> {
    let mut y = shown.place.top() - EDGE + shown.up;
    items_of(shown.menu).into_iter().enumerate().map(|(n, one)| {
        let height = row_height(one);
        y -= height;
        (n, one, Rect::new(shown.place.at.x, y, shown.place.size.width, height))
    }).collect()
}
pub fn draw_open(window: Id, context: Id) {
    let to = graph::of(context);
    for shown in window::of(window).menus.borrow().iter() {
        for n in 1..5 {
            let by = f64::from(n);
            to.fill_round(shown.place.within(-by, -by).moved(0., -1.), 6. + by, Colour { alpha: 0.05, ..Colour::of(0) });
        }
        to.fill_round(shown.place, 6., Colour::of(look::PAPER));
        to.frame(shown.place, 6., 1., Colour::of(look::EDGE));
        to.save();
        to.clip_rect(shown.place.within(1., EDGE));
        things::drawing(context, false, || {
            for (n, one, row) in rows(shown) {
                row_drawn(to, shown, n, one, row);
            }
        });
        to.restore();
    }
}
fn row_drawn(to: &graph::Context, shown: &Shown, n: usize, one: Id, row: Rect) {
    let kept = item(one);
    if kept.hidden.get() {
        return;
    }
    if kept.line.get() {
        to.fill_rect(Rect::new(row.at.x + 8., row.at.y + 4., row.size.width - 16., 1.), Colour::of(look::EDGE));
        return;
    }
    let lit = shown.lit == Some(n) && !kept.off.get();
    if lit {
        to.fill_round(row.within(4., 0.), 4., Colour::of(look::ACCENT));
    }
    let ink = Colour::of(if lit { look::PAPER } else if kept.off.get() { look::OFF } else { look::INK });
    let (x, y) = (row.at.x + 15., row.at.y + row.size.height / 2.);
    match kept.state.get() {
        0 => {}
        1 => {
            to.line((x - 5., y), (x - 2., y - 3.5), 1.6, ink);
            to.line((x - 2., y - 3.5), (x + 4., y + 4.), 1.6, ink);
        }
        _ => to.line((x - 4., y), (x + 4., y), 1.6, ink),
    }
    let room = Rect::new(row.at.x + 26., row.at.y, row.size.width - 44., row.size.height);
    things::draw_in(&title_of(one), font(false), room, Side::Left, false, ink);
    if !kept.sub.get().is_null() {
        let x = row.right() - 14.;
        to.line((x - 2., y + 4.), (x + 2., y), 1.5, ink);
        to.line((x + 2., y), (x - 2., y - 4.), 1.5, ink);
    } else {
        let key: Vec<u16> = key_shown(one).encode_utf16().collect();
        things::draw_in(&key, font(false), Rect::new(row.at.x, row.at.y, row.size.width - 14., row.size.height), Side::Right, false, if lit { ink } else { Colour::of(look::FAINT) });
    }
}

/// Which open menu a place is in, and which row.
fn row_at(window: Id, at: Point) -> Option<(usize, Option<usize>)> {
    let all = window::of(window).menus.borrow();
    all.iter().enumerate().rev().find(|(_, shown)| shown.place.has(at)).map(|(depth, shown)| (depth, rows(shown).into_iter().find(|row| row.2.has(at) && can_pick(row.1)).map(|row| row.0)))
}
fn can_pick(one: Id) -> bool {
    let kept = item(one);
    !kept.off.get() && !kept.hidden.get() && !kept.line.get()
}
/// Another row is lit, and its own menu opens; those behind the old one close.
fn light(window: Id, depth: usize, row: Option<usize>, opens: bool) {
    let found = {
        let mut all = window::of(window).menus.borrow_mut();
        let count = all.len();
        let Some(shown) = all.get_mut(depth) else { return };
        if shown.lit == row && !(opens && count == depth + 1) {
            return;
        }
        let same = shown.lit == row;
        shown.lit = row;
        (same, rows(shown).into_iter().find(|one| Some(one.0) == row), shown.place)
    };
    let (same, row, place) = found;
    window::dirty(window, place);
    if !same {
        drop_from(window, depth + 1);
    }
    if let Some((_, one, row)) = row
        && opens
    {
        let sub = item(one).sub.get();
        if !sub.is_null() {
            show(window, sub, Point { x: place.right() - 3., y: row.top() + EDGE }, 0., None);
        }
    }
}
/// Move the last open menu so that a row can be seen.
fn bring(window: Id, row: usize) {
    let mut all = window::of(window).menus.borrow_mut();
    let Some(shown) = all.last_mut() else { return };
    let Some((_, _, at)) = rows(shown).into_iter().find(|one| one.0 == row) else { return };
    let (low, high) = (shown.place.at.y + EDGE, shown.place.top() - EDGE);
    if at.at.y < low {
        shown.up += low - at.at.y;
    } else if at.top() > high {
        shown.up -= at.top() - high;
    }
}
fn scroll(window: Id, by: f64) {
    let mut all = window::of(window).menus.borrow_mut();
    let Some(shown) = all.last_mut() else { return };
    let most = (size_of(shown.menu).height - shown.place.size.height).max(0.);
    shown.up = (shown.up - by).clamp(0., most);
    let place = shown.place;
    drop(all);
    window::dirty(window, place);
}

/// Until something is picked, or all is closed.
fn track(window: Id, bar: bool) -> Option<Id> {
    objc::retain(window);
    let start = (app::uptime(), app::state().at);
    let mut others = Vec::new();
    let mut picked = None;
    loop {
        if window::of(window).shown.get() == 0 || (window::of(window).menus.borrow().is_empty() && window::of(window).open.get().is_none()) {
            break;
        }
        let event = app::next(usize::MAX, f64::INFINITY, true);
        let kept = event::of(event);
        let at = kept.at.get();
        if kept.kind.get() == kind::APPLICATION || (!kept.window.get().is_null() && kept.window.get() != window) {
            if kept.kind.get() == kind::LEFT_DOWN {
                others.push(event);
                break;
            }
            others.push(event);
            continue;
        }
        match kept.kind.get() {
            kind::MOVED | kind::LEFT_DRAGGED | kind::RIGHT_DRAGGED => match (row_at(window, at), bar_at(window, at)) {
                (Some((depth, row)), _) => light(window, depth, row, true),
                (None, Some(n)) if bar && window::of(window).open.get() != Some(n) => open_bar(window, n),
                _ => {}
            },
            kind::LEFT_DOWN | kind::RIGHT_DOWN => {
                if row_at(window, at).is_none() {
                    break;
                }
            }
            kind::LEFT_UP | kind::RIGHT_UP => {
                let near = libm::fabs(at.x - start.1.x) < 4. && libm::fabs(at.y - start.1.y) < 4.;
                if near && app::uptime() - start.0 < 0.4 {
                    continue;
                }
                if let Some((depth, Some(row))) = row_at(window, at) {
                    let one = window::of(window).menus.borrow().get(depth).and_then(|shown| items_of(shown.menu).get(row).copied());
                    if let Some(one) = one.filter(|&one| item(one).sub.get().is_null()) {
                        picked = Some(one);
                        break;
                    }
                }
            }
            kind::SCROLL => scroll(window, kept.scroll.get().y),
            kind::KEY_DOWN => match key(window, event, bar) {
                Some(None) => break,
                Some(one) => {
                    picked = one;
                    break;
                }
                None => {}
            },
            _ => {}
        }
    }
    if let Some(one) = picked {
        objc::autorelease(objc::retain(one));
    }
    close(window);
    app::put_back(others);
    objc::autorelease(window);
    picked
}
/// `Some(None)`: it closes.
fn key(window: Id, event: Id, bar: bool) -> Option<Option<Id>> {
    let kept = window::of(window);
    let depth = kept.menus.borrow().len().checked_sub(1);
    let now = || kept.menus.borrow().last().map(|shown| (shown.menu, shown.lit));
    let turn = |by: isize| {
        let count = bar_items().len() as isize;
        if let Some(n) = kept.open.get().filter(|_| bar && count > 0) {
            open_bar(window, (n as isize + by).rem_euclid(count) as usize);
        }
    };
    let step = |by: isize| {
        let (Some((menu, lit)), Some(depth)) = (now(), depth) else { return };
        let all = items_of(menu);
        let count = all.len() as isize;
        let mut at = lit.map_or(if by > 0 { -1 } else { count }, |n| n as isize);
        for _ in 0..count {
            at = (at + by).rem_euclid(count);
            if can_pick(all[at as usize]) {
                light(window, depth, Some(at as usize), false);
                bring(window, at as usize);
                return;
            }
        }
    };
    match event::units(event).first()? {
        0x1b => {
            if let Some(depth) = depth.filter(|&n| n > 0) {
                drop_from(window, depth);
            } else {
                return Some(None);
            }
        }
        0xf701 => step(1),
        0xf700 => step(-1),
        0xf702 => match depth {
            Some(depth) if depth > 0 => drop_from(window, depth),
            _ => turn(-1),
        },
        0xf703 => {
            let sub = now().and_then(|(menu, lit)| items_of(menu).get(lit?).copied()).filter(|&one| !item(one).sub.get().is_null());
            match (sub, depth) {
                (Some(_), Some(depth)) => {
                    light(window, depth, now().and_then(|one| one.1), true);
                    if let Some((menu, _)) = now()
                        && let Some(first) = items_of(menu).into_iter().position(can_pick)
                    {
                        light(window, depth + 1, Some(first), false);
                    }
                }
                _ => turn(1),
            }
        }
        0x0d | 3 | 0x20 => {
            let one = now().and_then(|(menu, lit)| items_of(menu).get(lit?).copied()).filter(|&one| can_pick(one))?;
            if item(one).sub.get().is_null() {
                return Some(Some(one));
            }
            light(window, depth?, now().and_then(|one| one.1), true);
        }
        _ => {}
    }
    None
}
/// Let one be picked from a menu that opens at a place of the window, at least
/// so wide: which one, if any.
pub fn pick(window: Id, menu: Id, at: Point, least: f64, lit: Option<usize>) -> Option<Id> {
    if window.is_null() || menu.is_null() || items_of(menu).is_empty() {
        return None;
    }
    show(window, menu, at, least, lit);
    track(window, false)
}
pub fn pop_up(menu: Id, event: Id, view: Id) {
    let window = view::of(view).window.get();
    if let Some(one) = pick(window, menu, event::of(event).at.get(), 0., None) {
        does(one);
    }
}
extern "C" fn pop_up_class(_: Id, _: Sel, menu: Id, event: Id, view: Id) {
    pop_up(menu, event, view);
}
extern "C" fn pop_up_at(object: Id, _: Sel, _: Id, at: Point, view: Id) -> bool {
    if view.is_null() {
        return false;
    }
    let picked = pick(view::of(view).window.get(), object, view::to_window(view).of(at), 0., None);
    if let Some(one) = picked {
        does(one);
    }
    picked.is_some()
}
