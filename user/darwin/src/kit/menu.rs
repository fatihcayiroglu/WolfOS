//! Menus: `NSMenu`, `NSMenuItem`, the strip with the program's menus at the top
//! of its windows, and menus that come up in one.

use alloc::{string::String, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use wolfos_cocoa::{
    paint::Colour,
    shape::{Point, Rect, Size},
};

use super::{
    Known, app,
    colour::{self, look},
    control::{self, Align},
    event::{self, event},
    window,
};
use crate::{
    block,
    found::{self, Held, list, note, text},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, send},
};

#[derive(Default)]
struct Menu {
    title: Held,
    items: RefCell<Vec<Id>>,
    delegate: Known,
    by_hand: Cell<bool>,
    parent: Known,
    font: Held,
}
impl Drop for Menu {
    fn drop(&mut self) {
        for one in self.items.take() {
            item(one).menu.set(null_mut());
            objc::release(one);
        }
    }
}
keeps!(Menu);
struct Item {
    title: Held,
    styled: Held,
    key: Held,
    keys: Cell<usize>,
    action: Cell<usize>,
    target: Known,
    enabled: Cell<bool>,
    hidden: Cell<bool>,
    is_line: Cell<bool>,
    state: Cell<isize>,
    tag: Cell<isize>,
    sub: Held,
    menu: Known,
    object: Held,
    image: Held,
    tip: Held,
    name: Held,
    indent: Cell<isize>,
    /// Whether it can be chosen, as was found when the menu came up.
    good: Cell<bool>,
    view: Held,
}
impl Default for Item {
    fn default() -> Self {
        Self {
            title: Held::default(),
            styled: Held::default(),
            key: Held::default(),
            keys: Cell::new(event::COMMAND),
            action: Cell::default(),
            target: Known::default(),
            enabled: Cell::new(true),
            hidden: Cell::default(),
            is_line: Cell::default(),
            state: Cell::default(),
            tag: Cell::default(),
            sub: Held::default(),
            menu: Known::default(),
            object: Held::default(),
            image: Held::default(),
            tip: Held::default(),
            name: Held::default(),
            indent: Cell::default(),
            good: Cell::new(true),
            view: Held::default(),
        }
    }
}
keeps!(Item);

pub const CLASSES: &[Own] = &[
    Own { name: "NSMenu", parent: "NSObject", keeps: keeping::<Menu>(), does: does! {
        "initWithTitle:" init; "title" title; "setTitle:" set_title; "addItem:" add; "insertItem:atIndex:" insert; "addItemWithTitle:action:keyEquivalent:" add_new; "insertItemWithTitle:action:keyEquivalent:atIndex:" insert_new;
        "removeItem:" remove; "removeItemAtIndex:" remove_at; "removeAllItems" remove_all; "itemArray" items_list; "numberOfItems" count; "itemAtIndex:" at; "itemWithTitle:" titled; "itemWithTag:" tagged; "indexOfItem:" index;
        "indexOfItemWithTitle:" index_titled; "indexOfItemWithTag:" index_tagged; "indexOfItemWithSubmenu:" index_sub; "indexOfItemWithTarget:andAction:" index_action; "indexOfItemWithRepresentedObject:" index_object;
        "setSubmenu:forItem:" set_sub_of; "delegate" delegate; "setDelegate:" set_delegate; "autoenablesItems" by_itself; "setAutoenablesItems:" set_by_itself; "update" update; "performKeyEquivalent:" key_goes_in;
        "performActionForItemAtIndex:" act_at; "supermenu" parent; "setSupermenu:" set_parent; "popUpMenuPositioningItem:atLocation:inView:" pop_up_at; "itemChanged:" super::view::say_no; "font" font; "setFont:" set_font;
        "size" menu_size; "cancelTracking" block::nothing; "copyWithZone:" copy_menu; "minimumWidth" no_width; "setMinimumWidth:" set_no_width; "setAllowsContextMenuPlugIns:" ignored; "highlightedItem" found::none;
        "setShowsStateColumn:" ignored;
    }, class_does: does! { "popUpContextMenu:withEvent:forView:" pop_up_event; "popUpContextMenu:withEvent:forView:withFont:" pop_up_event; "menuBarVisible" super::view::yes; "setMenuBarVisible:" ignored; } },
    Own { name: "NSMenuItem", parent: "NSObject", keeps: keeping::<Item>(), does: does! {
        "initWithTitle:action:keyEquivalent:" item_init; "title" item_title; "setTitle:" item_set_title; "attributedTitle" item_styled; "setAttributedTitle:" item_set_styled; "action" item_action; "setAction:" item_set_action;
        "target" item_target; "setTarget:" item_set_target; "isEnabled" item_enabled; "setEnabled:" item_set_enabled; "isHidden" item_hidden; "setHidden:" item_set_hidden; "isSeparatorItem" item_is_line; "state" item_state;
        "setState:" item_set_state; "tag" item_tag; "setTag:" item_set_tag; "submenu" item_sub; "setSubmenu:" item_set_sub; "hasSubmenu" item_has_sub; "menu" item_menu; "setMenu:" item_set_menu; "parentItem" item_parent;
        "keyEquivalent" item_key; "setKeyEquivalent:" item_set_key; "keyEquivalentModifierMask" item_keys; "setKeyEquivalentModifierMask:" item_set_keys; "representedObject" item_object; "setRepresentedObject:" item_set_object;
        "image" item_image; "setImage:" item_set_image; "toolTip" item_tip; "setToolTip:" item_set_tip; "identifier" item_name; "setIdentifier:" item_set_name; "userInterfaceItemIdentifier" item_name; "setUserInterfaceItemIdentifier:" item_set_name; "indentationLevel" item_indent; "setIndentationLevel:" item_set_indent;
        "isAlternate" super::view::no; "setAlternate:" ignored; "isHighlighted" super::view::no; "view" item_view; "setView:" item_set_view; "copyWithZone:" copy_item; "setOnStateImage:" super::view::say_no;
        "setOffStateImage:" super::view::say_no; "setMixedStateImage:" super::view::say_no; "setAllowsKeyEquivalentWhenHidden:" ignored; "isHiddenOrHasHiddenAncestor" item_hidden;
    }, class_does: does! { "separatorItem" new_line; } },
];

extern "C" fn ignored(_: Id, _: Sel, _: bool) {}
extern "C" fn no_width(_: Id, _: Sel) -> f64 {
    0.
}
extern "C" fn set_no_width(_: Id, _: Sel, _: f64) {}

fn menu(object: Id) -> &'static Menu {
    kept::<Menu>(object)
}
fn item(object: Id) -> &'static Item {
    kept::<Item>(object)
}
pub fn items(object: Id) -> Vec<Id> {
    if object.is_null() { Vec::new() } else { menu(object).items.borrow().clone() }
}
pub fn new_menu(title: &str) -> Id {
    objc::autorelease(send!(send!(objc::class("NSMenu").cast(), "alloc"), "initWithTitle:", text::make(title)))
}
pub fn new_item(title: Id, action: Sel, target: Id) -> Id {
    let new = objc::autorelease(send!(send!(objc::class("NSMenuItem").cast(), "alloc"), "initWithTitle:action:keyEquivalent:", title, action, text::make("")));
    item(new).target.set(target);
    new
}
extern "C" fn init(object: Id, _: Sel, title: Id) -> Id {
    menu(object).title.set_copy(title);
    object
}
extern "C" fn title(object: Id, _: Sel) -> Id {
    let title = menu(object).title.get();
    if title.is_null() { text::make("") } else { title }
}
extern "C" fn set_title(object: Id, _: Sel, title: Id) {
    menu(object).title.set_copy(title);
    changed();
}
extern "C" fn font(object: Id, _: Sel) -> Id {
    menu(object).font.get()
}
extern "C" fn set_font(object: Id, _: Sel, font: Id) {
    menu(object).font.set(font);
}
/// The strip may look otherwise now.
fn changed() {
    if !app::app().is_null() {
        window::strips();
    }
}
extern "C" fn add(object: Id, name: Sel, new: Id) {
    let count = count(object, name);
    insert(object, name, new, count);
}
extern "C" fn insert(object: Id, _: Sel, new: Id, at: usize) {
    if new.is_null() {
        return;
    }
    if !item(new).menu.get().is_null() {
        found::raise("NSInternalInconsistencyException", "Item to be inserted into menu already is in another menu");
    }
    let mut all = menu(object).items.borrow_mut();
    let at = at.min(all.len());
    all.insert(at, objc::retain(new));
    drop(all);
    item(new).menu.set(object);
    note::say("NSMenuDidAddItemNotification", object);
    changed();
}
extern "C" fn add_new(object: Id, name: Sel, title: Id, action: Sel, key: Id) -> Id {
    let count = count(object, name);
    insert_new(object, name, title, action, key, count)
}
extern "C" fn insert_new(object: Id, name: Sel, title: Id, action: Sel, key: Id, at: usize) -> Id {
    let new = objc::autorelease(send!(send!(objc::class("NSMenuItem").cast(), "alloc"), "initWithTitle:action:keyEquivalent:", title, action, key));
    insert(object, name, new, at);
    new
}
extern "C" fn remove(object: Id, name: Sel, old: Id) {
    let at = index(object, name, old);
    if at >= 0 {
        remove_at(object, name, at as usize);
    }
}
extern "C" fn remove_at(object: Id, name: Sel, at: usize) {
    let count = menu(object).items.borrow().len();
    if at >= count {
        found::out_of_bounds(object, name, at, count);
    }
    let old = menu(object).items.borrow_mut().remove(at);
    item(old).menu.set(null_mut());
    objc::autorelease(old);
    changed();
}
extern "C" fn remove_all(object: Id, name: Sel) {
    while !menu(object).items.borrow().is_empty() {
        remove_at(object, name, 0);
    }
}
extern "C" fn items_list(object: Id, _: Sel) -> Id {
    list::make(&items(object))
}
extern "C" fn count(object: Id, _: Sel) -> usize {
    menu(object).items.borrow().len()
}
extern "C" fn at(object: Id, name: Sel, at: usize) -> Id {
    let all = items(object);
    all.get(at).copied().unwrap_or_else(|| found::out_of_bounds(object, name, at, all.len()))
}
fn which(object: Id, is: impl Fn(Id) -> bool) -> isize {
    items(object).into_iter().position(is).map_or(-1, |at| at as isize)
}
fn one_at(object: Id, at: isize) -> Id {
    if at < 0 { null_mut() } else { items(object)[at as usize] }
}
pub extern "C" fn index(object: Id, _: Sel, one: Id) -> isize {
    which(object, |other| other == one)
}
pub extern "C" fn index_titled(object: Id, _: Sel, title: Id) -> isize {
    which(object, |one| found::alike(item_title(one, core::ptr::null()), title))
}
pub extern "C" fn index_tagged(object: Id, _: Sel, tag: isize) -> isize {
    which(object, |one| item(one).tag.get() == tag)
}
extern "C" fn index_sub(object: Id, _: Sel, sub: Id) -> isize {
    which(object, |one| item(one).sub.get() == sub)
}
extern "C" fn index_action(object: Id, _: Sel, target: Id, action: Sel) -> isize {
    which(object, |one| item(one).target.get() == target && item(one).action.get() == action as usize)
}
pub extern "C" fn index_object(object: Id, _: Sel, wanted: Id) -> isize {
    which(object, |one| found::alike(item(one).object.get(), wanted))
}
extern "C" fn titled(object: Id, name: Sel, title: Id) -> Id {
    one_at(object, index_titled(object, name, title))
}
extern "C" fn tagged(object: Id, name: Sel, tag: isize) -> Id {
    one_at(object, index_tagged(object, name, tag))
}
extern "C" fn set_sub_of(_: Id, name: Sel, sub: Id, of: Id) {
    item_set_sub(of, name, sub);
}
extern "C" fn delegate(object: Id, _: Sel) -> Id {
    menu(object).delegate.get()
}
extern "C" fn set_delegate(object: Id, _: Sel, who: Id) {
    menu(object).delegate.set(who);
}
extern "C" fn by_itself(object: Id, _: Sel) -> bool {
    !menu(object).by_hand.get()
}
extern "C" fn set_by_itself(object: Id, _: Sel, is: bool) {
    menu(object).by_hand.set(!is);
}
extern "C" fn parent(object: Id, _: Sel) -> Id {
    menu(object).parent.get()
}
extern "C" fn set_parent(object: Id, _: Sel, parent: Id) {
    menu(object).parent.set(parent);
}
extern "C" fn copy_menu(object: Id, _: Sel, _: usize) -> Id {
    let new = send!(send!(objc::class("NSMenu").cast(), "alloc"), "initWithTitle:", menu(object).title.get());
    menu(new).by_hand.set(menu(object).by_hand.get());
    for one in items(object) {
        let one = objc::autorelease(send!(one, "copy"));
        add(new, core::ptr::null(), one);
    }
    new
}
/// Find out what can be chosen.
extern "C" fn update(object: Id, _: Sel) {
    let it = menu(object);
    app::tell(it.delegate.get(), "menuNeedsUpdate:", object);
    super::document::in_menu(object);
    // A pop-up button does what its items without an action are for.
    let has_owner = !objc::get_bound(object, choose as *const () as usize).is_null();
    for one in items(object) {
        let its = item(one);
        let mut good = its.enabled.get();
        if !it.by_hand.get() && !(has_owner && its.action.get() == 0) && its.sub.get().is_null() && !its.is_line.get() {
            let who = who_does(one);
            good = !who.is_null() && [("validateMenuItem:", true), ("validateUserInterfaceItem:", true)].iter().all(|ask| app::ask(who, ask.0, one, ask.1));
        }
        its.good.set(good);
    }
}
fn who_does(one: Id) -> Id {
    let its = item(one);
    let app = app::app();
    if app.is_null() { its.target.get() } else { send!(app, "targetForAction:to:from:", its.action.get() as Sel, its.target.get(), one) }
}
/// Do what an item is for.
fn choose(object: Id, one: Id) {
    objc::retain(one);
    let its = item(one);
    let owner = objc::get_bound(object, choose as *const () as usize);
    if its.action.get() != 0 {
        app::act(its.action.get() as Sel, its.target.get(), one);
    }
    if !owner.is_null() {
        control::chosen_in_menu(owner, one);
    }
    objc::release(one);
}
/// A control whose menu this is hears what was chosen.
pub fn set_owner(object: Id, owner: Id) {
    // Only known, as the control has the menu.
    objc::set_bound(object, choose as *const () as usize, owner, 0);
}
extern "C" fn act_at(object: Id, name: Sel, n: usize) {
    choose(object, at(object, name, n));
}
/// Whether a key that is held with others is meant by an item.
fn is_meant(one: Id, event: Id) -> bool {
    let (its, it) = (item(one), event::event(event));
    let wanted = text::shown(its.key.get());
    let Some(ch) = wanted.chars().next() else { return false };
    let mut keys = its.keys.get() & event::ALL;
    // A large letter means Shift.
    if ch.is_uppercase() {
        keys |= event::SHIFT;
    }
    let written = text::shown(it.plain.get());
    let same = |a: char, b: char| a.to_lowercase().eq(b.to_lowercase());
    let held = it.flags.get() & event::ALL;
    // Shift may be what it takes to write the character at all.
    let held = if !ch.is_alphabetic() && keys & event::SHIFT == 0 { held & !event::SHIFT } else { held };
    written.chars().next().is_some_and(|writes| same(writes, ch)) && keys == held
}
extern "C" fn key_goes_in(object: Id, name: Sel, event: Id) -> bool {
    update(object, name);
    for one in items(object) {
        let its = item(one);
        if its.hidden.get() {
            continue;
        }
        let sub = its.sub.get();
        if !sub.is_null() {
            if send!(sub, "performKeyEquivalent:", event; bool) {
                return true;
            }
        } else if is_meant(one, event) {
            if its.good.get() {
                choose(object, one);
            }
            // The key is taken even if nothing can be done now.
            return true;
        }
    }
    false
}

// Items.

extern "C" fn item_init(object: Id, _: Sel, title: Id, action: Sel, key: Id) -> Id {
    let it = item(object);
    it.title.set_copy(title);
    it.action.set(action as usize);
    it.key.set_copy(key);
    object
}
extern "C" fn new_line(_: Id, _: Sel) -> Id {
    let new = new_item(text::make(""), core::ptr::null(), null_mut());
    item(new).is_line.set(true);
    new
}
extern "C" fn copy_item(object: Id, _: Sel, _: usize) -> Id {
    let (from, new) = (item(object), objc::new("NSMenuItem"));
    let to = item(new);
    for (to, from) in [
        (&to.title, &from.title), (&to.styled, &from.styled), (&to.key, &from.key), (&to.object, &from.object), (&to.image, &from.image), (&to.tip, &from.tip), (&to.name, &from.name),
    ] {
        to.set(from.get());
    }
    for (to, from) in [(&to.enabled, &from.enabled), (&to.hidden, &from.hidden), (&to.is_line, &from.is_line)] {
        to.set(from.get());
    }
    for (to, from) in [(&to.state, &from.state), (&to.tag, &from.tag), (&to.indent, &from.indent)] {
        to.set(from.get());
    }
    to.keys.set(from.keys.get());
    to.action.set(from.action.get());
    to.target.set(from.target.get());
    if !from.sub.get().is_null() {
        item_set_sub(new, core::ptr::null(), objc::autorelease(send!(from.sub.get(), "copy")));
    }
    new
}
extern "C" fn item_title(object: Id, _: Sel) -> Id {
    let title = item(object).title.get();
    if title.is_null() { text::make("") } else { title }
}
extern "C" fn item_set_title(object: Id, _: Sel, title: Id) {
    item(object).title.set_copy(title);
    changed();
}
extern "C" fn item_styled(object: Id, _: Sel) -> Id {
    item(object).styled.get()
}
extern "C" fn item_set_styled(object: Id, _: Sel, styled: Id) {
    item(object).styled.set_copy(styled);
    if !styled.is_null() {
        item(object).title.set(send!(styled, "string"));
    }
}
extern "C" fn item_action(object: Id, _: Sel) -> Sel {
    item(object).action.get() as Sel
}
extern "C" fn item_set_action(object: Id, _: Sel, action: Sel) {
    item(object).action.set(action as usize);
}
extern "C" fn item_target(object: Id, _: Sel) -> Id {
    item(object).target.get()
}
extern "C" fn item_set_target(object: Id, _: Sel, who: Id) {
    item(object).target.set(who);
}
extern "C" fn item_sub(object: Id, _: Sel) -> Id {
    item(object).sub.get()
}
extern "C" fn item_set_sub(object: Id, _: Sel, sub: Id) {
    let it = item(object);
    it.sub.set(sub);
    if !sub.is_null() {
        menu(sub).parent.set(it.menu.get());
    }
    changed();
}
extern "C" fn item_has_sub(object: Id, _: Sel) -> bool {
    !item(object).sub.get().is_null()
}
extern "C" fn item_menu(object: Id, _: Sel) -> Id {
    item(object).menu.get()
}
extern "C" fn item_set_menu(object: Id, _: Sel, menu: Id) {
    item(object).menu.set(menu);
}
extern "C" fn item_parent(object: Id, name: Sel) -> Id {
    let own = item(object).menu.get();
    let above = if own.is_null() { own } else { menu(own).parent.get() };
    if above.is_null() { above } else { one_at(above, index_sub(above, name, own)) }
}
extern "C" fn item_is_line(object: Id, _: Sel) -> bool {
    item(object).is_line.get()
}
macro_rules! of_item {
    ($($get:ident $set:ident $field:ident $kind:ty;)*) => {$(
        extern "C" fn $get(object: Id, _: Sel) -> $kind {
            item(object).$field.get()
        }
        extern "C" fn $set(object: Id, _: Sel, value: $kind) {
            item(object).$field.set(value);
        }
    )*};
}
of_item! {
    item_enabled item_set_enabled enabled bool;
    item_hidden item_set_hidden hidden bool;
    item_state item_set_state state isize;
    item_tag item_set_tag tag isize;
    item_keys item_set_keys keys usize;
    item_indent item_set_indent indent isize;
    item_object item_set_object object Id;
    item_image item_set_image image Id;
    item_tip item_set_tip tip Id;
    item_name item_set_name name Id;
    item_view item_set_view view Id;
}
extern "C" fn item_key(object: Id, _: Sel) -> Id {
    let key = item(object).key.get();
    if key.is_null() { text::make("") } else { key }
}
extern "C" fn item_set_key(object: Id, _: Sel, key: Id) {
    item(object).key.set_copy(key);
}

// The strip at the top of windows, with what a Mac has at the top of the screen.

const STRIP: f64 = 24.;
const ROW: f64 = 22.;
const LINE: f64 = 9.;
const SIDE: f64 = 22.;
/// How much of an edge a menu has above and below its items.
const ENDS: f64 = 5.;

/// How high the strip is: nothing if there are no menus.
pub fn strip_height() -> f64 {
    if strip().is_empty() { 0. } else { STRIP }
}
/// The menus in it: item, title, from where, and how wide.
fn strip() -> Vec<(Id, String, f64, f64)> {
    let mut x = 4.;
    let mut all = Vec::new();
    for (n, one) in items(app::its_menu()).into_iter().enumerate() {
        let sub = item(one).sub.get();
        if sub.is_null() || item(one).hidden.get() {
            continue;
        }
        // The first has the name of the program.
        let own = text::shown(title(sub, core::ptr::null()));
        let title = if n == 0 { app::title() } else if own.is_empty() { text::shown(item(one).title.get()) } else { own };
        let wide = control::text_width(&title, control::font(13., n == 0)) + 16.;
        all.push((one, title, x, wide));
        x += wide;
    }
    all
}
/// The key that chooses an item, as it is written next to it.
fn key_shown(one: Id) -> String {
    let its = item(one);
    let key = text::shown(its.key.get());
    let Some(ch) = key.chars().next() else { return key };
    let keys = its.keys.get() | if ch.is_uppercase() { event::SHIFT } else { 0 };
    let mut shown = String::new();
    for (bit, name) in [(event::COMMAND, "Ctrl+"), (event::OPTION, "Alt+"), (event::CONTROL, "Super+"), (event::SHIFT, "Shift+")] {
        if keys & bit != 0 {
            shown.push_str(name);
        }
    }
    match ch {
        '\r' => shown.push_str("Enter"),
        '\u{1b}' => shown.push_str("Esc"),
        '\u{7f}' | '\u{8}' => shown.push_str("Backspace"),
        '\t' => shown.push_str("Tab"),
        ' ' => shown.push_str("Space"),
        '\u{f700}' => shown.push('↑'),
        '\u{f701}' => shown.push('↓'),
        '\u{f702}' => shown.push('←'),
        '\u{f703}' => shown.push('→'),
        '\u{f704}'..='\u{f70f}' => shown.push_str(&alloc::format!("F{}", ch as u32 - 0xf703)),
        '\u{f728}' => shown.push_str("Del"),
        _ => shown.extend(ch.to_uppercase()),
    }
    shown
}

/// A menu that is up in a window.
pub struct Shown {
    menu: Held,
    place: Rect,
    /// Which item the person is at.
    at: Option<usize>,
    /// How far down it is scrolled, as it can be higher than the window.
    down: f64,
    /// Which of the strip's it is, if it is one.
    strip: Option<usize>,
}
fn height_of(one: Id) -> f64 {
    let its = item(one);
    if its.hidden.get() {
        0.
    } else if its.is_line.get() {
        LINE
    } else {
        ROW
    }
}
fn font_of(object: Id) -> Id {
    let own = menu(object).font.get();
    if own.is_null() { control::font(13., false) } else { own }
}
fn size_of(object: Id) -> Size {
    let (mut wide, mut key, mut high) = (0f64, 0f64, 2. * ENDS);
    let font = font_of(object);
    for one in items(object) {
        let its = item(one);
        high += height_of(one);
        if !its.hidden.get() {
            let image = if its.image.get().is_null() { 0. } else { 20. };
            wide = wide.max(control::text_width(&text::shown(its.title.get()), font) + 12. * its.indent.get() as f64 + image);
            let shown = key_shown(one);
            key = key.max(if shown.is_empty() { 0. } else { control::text_width(&shown, font) + 24. }).max(if its.sub.get().is_null() { 0. } else { 16. });
        }
    }
    Size { width: libm::ceil(wide + key + 2. * SIDE), height: high }
}
extern "C" fn menu_size(object: Id, _: Sel) -> Size {
    size_of(object)
}
/// Put a menu up in a window, its upper left corner there, as far as there is
/// room.
fn show(window: Id, object: Id, at: Point, wide: f64, strip: Option<usize>) {
    app::tell(menu(object).delegate.get(), "menuWillOpen:", object);
    send!(object, "update"; ());
    let (size, room) = (size_of(object), window::size(window));
    let (width, height) = (size.width.max(wide).min(room.width), size.height.min(room.height));
    let x = at.x.min(room.width - width).max(0.);
    let y = (at.y - height).max(0.);
    let place = Rect::new(libm::round(x), libm::round(y), width, height);
    window::it(window).menus.borrow_mut().push(Shown { menu: Held::with(object), place, at: None, down: 0., strip });
    window::dirty(window, around(place));
    note::say("NSMenuDidBeginTrackingNotification", object);
}
fn around(place: Rect) -> Rect {
    place.within(-8., -8.)
}
/// Leave only so many.
fn leave(window: Id, count: usize) {
    loop {
        let last = {
            let mut all = window::it(window).menus.borrow_mut();
            if all.len() <= count {
                break;
            }
            all.pop()
        };
        if let Some(last) = last {
            window::dirty(window, around(last.place));
            app::tell(menu(last.menu.get()).delegate.get(), "menuDidClose:", last.menu.get());
            note::say("NSMenuDidEndTrackingNotification", last.menu.get());
        }
    }
    window::dirty_all(window);
}
pub fn end_all(window: Id) {
    leave(window, 0);
}

/// Which item is at a place, and how high its upper edge is.
fn item_at(shown: &Shown, at: Point) -> Option<usize> {
    if !shown.place.has(at) {
        return None;
    }
    let mut y = shown.place.top() - ENDS + shown.down;
    for (n, one) in items(shown.menu.get()).into_iter().enumerate() {
        let next = y - height_of(one);
        if at.y < y && at.y >= next {
            return Some(n);
        }
        y = next;
    }
    None
}
fn can_choose(object: Id, n: usize) -> bool {
    items(object).get(n).is_some_and(|&one| {
        let its = item(one);
        !its.hidden.get() && !its.is_line.get() && its.good.get()
    })
}
/// The person is at this item of a menu; if there is one behind it, it comes up.
fn go_to(window: Id, depth: usize, n: Option<usize>, opens: bool) {
    let (place, object, down) = {
        let mut all = window::it(window).menus.borrow_mut();
        let Some(shown) = all.get_mut(depth) else { return };
        if shown.at == n && all.len() > depth + 1 {
            return;
        }
        let Some(shown) = all.get_mut(depth) else { return };
        shown.at = n;
        // What is chosen by keys is always seen.
        if let Some(n) = n {
            let object = shown.menu.get();
            let above: f64 = items(object).iter().take(n).map(|&one| height_of(one)).sum::<f64>() + ENDS;
            let room = shown.place.size.height;
            shown.down = shown.down.min(above - ENDS).max(above + ROW + ENDS - room).max(0.);
        }
        (shown.place, shown.menu.get(), shown.down)
    };
    leave(window, depth + 1);
    let Some(n) = n.filter(|&n| opens && can_choose(object, n)) else { return };
    let all = items(object);
    let sub = item(all[n]).sub.get();
    if !sub.is_null() {
        let above: f64 = all.iter().take(n).map(|&one| height_of(one)).sum();
        let room = window::size(window).width;
        let x = if place.right() + size_of(sub).width > room && place.at.x - size_of(sub).width >= 0. { place.at.x - size_of(sub).width } else { place.right() - 2. };
        show(window, sub, Point { x, y: place.top() + down - above }, 0., None);
    }
}
/// The next item there is to choose, on or back.
fn step(object: Id, from: Option<usize>, back: bool) -> Option<usize> {
    let count = items(object).len();
    let mut at = from.unwrap_or(if back { 0 } else { count.wrapping_sub(1) });
    for _ in 0..count {
        at = if back { at.checked_sub(1).unwrap_or(count - 1) } else { (at + 1) % count };
        if can_choose(object, at) {
            return Some(at);
        }
    }
    None
}

/// Follow what the person does until a menu is chosen from or goes: from which
/// menu, and what. `pressed`: the button is held, and letting it go chooses.
fn follow(window: Id, pressed: bool) -> Option<(Id, Id)> {
    let mut held = pressed;
    let mut moved = false;
    let mask = 1 << event::DOWN | 1 << event::UP | 1 << event::MOVED | 1 << event::DRAGGED | 1 << event::KEY | 1 << event::WHEEL | 1 << event::RIGHT_DOWN | 1 << event::RIGHT_UP | 1 << event::RIGHT_DRAGGED;
    let own = window::it(window);
    let found = loop {
        if own.menus.borrow().is_empty() {
            return None;
        }
        let next = app::next(mask, f64::INFINITY, true);
        let it = event(next);
        if it.window.get() != window {
            // Another window of the program: the menu goes.
            if matches!(it.kind.get(), event::DOWN | event::RIGHT_DOWN) {
                app::put(next, true);
                break None;
            }
            continue;
        }
        let at = it.at.get();
        let depth = own.menus.borrow().iter().rposition(|shown| shown.place.has(at));
        let here = depth.and_then(|depth| item_at(&own.menus.borrow()[depth], at));
        match it.kind.get() {
            event::KEY => {
                let last = own.menus.borrow().len() - 1;
                let (object, now) = {
                    let all = own.menus.borrow();
                    (all[last].menu.get(), all[last].at)
                };
                match text::shown(it.plain.get()).chars().next() {
                    Some('\u{1b}') => {
                        leave(window, last);
                        if last == 0 {
                            return None;
                        }
                    }
                    Some('\u{f701}') => go_to(window, last, step(object, now, false), false),
                    Some('\u{f700}') => go_to(window, last, step(object, now, true), false),
                    Some('\u{f703}') if now.is_some_and(|n| !item(items(object)[n]).sub.get().is_null()) => {
                        go_to(window, last, now, true);
                        go_to(window, last + 1, own.menus.borrow().get(last + 1).map(|shown| shown.menu.get()).and_then(|sub| step(sub, None, false)), false);
                    }
                    Some('\u{f702}') if last > 0 => leave(window, last),
                    Some(ch @ ('\u{f702}' | '\u{f703}')) => {
                        // The next one in the strip.
                        let which = own.menus.borrow()[0].strip;
                        let count = strip().len();
                        if let Some(which) = which {
                            open(window, if ch == '\u{f703}' { (which + 1) % count } else { (which + count - 1) % count });
                        }
                    }
                    Some('\r' | ' ' | '\u{3}') => {
                        if let Some(n) = now.filter(|&n| can_choose(object, n)) {
                            let one = items(object)[n];
                            if item(one).sub.get().is_null() {
                                break Some((object, one));
                            }
                            go_to(window, last, now, true);
                        }
                    }
                    Some(ch) => {
                        // An item that begins with it.
                        let all = items(object);
                        let count = all.len();
                        let begin = now.map_or(0, |n| n + 1);
                        let fits = |n: &usize| can_choose(object, *n) && text::shown(item(all[*n]).title.get()).chars().next().is_some_and(|first| first.to_lowercase().eq(ch.to_lowercase()));
                        if let Some(n) = (0..count).map(|n| (begin + n) % count).find(fits) {
                            go_to(window, last, Some(n), false);
                        }
                    }
                    None => {}
                }
            }
            event::WHEEL => {
                if let Some(depth) = depth {
                    let mut all = own.menus.borrow_mut();
                    let shown = &mut all[depth];
                    let most = (size_of(shown.menu.get()).height - shown.place.size.height).max(0.);
                    shown.down = (shown.down - it.by.get().y).clamp(0., most);
                    let place = shown.place;
                    drop(all);
                    window::dirty(window, place);
                }
            }
            kind => {
                let is_down = matches!(kind, event::DOWN | event::RIGHT_DOWN);
                let is_up = matches!(kind, event::UP | event::RIGHT_UP);
                moved |= matches!(kind, event::MOVED | event::DRAGGED | event::RIGHT_DRAGGED);
                // Along the strip each menu comes up.
                let in_strip = own.menus.borrow()[0].strip.is_some().then(|| strip_at(window, at)).flatten();
                if let Some(n) = in_strip {
                    if own.menus.borrow()[0].strip != Some(n) {
                        open(window, n);
                    } else if is_down {
                        break None;
                    }
                    held |= is_down;
                    if is_up {
                        held = false;
                    }
                    continue;
                }
                if let Some(depth) = depth {
                    if own.menus.borrow()[depth].at != here || is_down {
                        go_to(window, depth, here, true);
                    }
                    if let Some(n) = here.filter(|_| is_up && (moved || !held)) {
                        let object = own.menus.borrow()[depth].menu.get();
                        let one = items(object)[n];
                        if can_choose(object, n) && item(one).sub.get().is_null() {
                            break Some((object, one));
                        }
                    }
                } else if is_down || is_up && held && moved && pressed && !near_begin(window, at) {
                    break None;
                }
                if is_up {
                    held = false;
                }
            }
        }
    };
    end_all(window);
    found
}
/// Whether the first menu is still under the pointer that opened it.
fn near_begin(window: Id, at: Point) -> bool {
    window::it(window).menus.borrow().first().is_some_and(|shown| shown.place.within(-4., -30.).has(at))
}
fn strip_at(window: Id, at: Point) -> Option<usize> {
    let high = window::size(window).height;
    if at.y < high || at.y >= high + STRIP {
        return None;
    }
    strip().iter().position(|one| (one.2..one.2 + one.3).contains(&at.x))
}
fn open(window: Id, n: usize) {
    leave(window, 0);
    if let Some((one, _, x, _)) = strip().get(n) {
        show(window, item(*one).sub.get(), Point { x: *x, y: window::size(window).height }, 0., Some(n));
        window::dirty_all(window);
    }
}
/// The strip of a window was pressed.
pub fn strip_pressed(window: Id, at: Point) {
    if let Some(n) = strip_at(window, at) {
        open(window, n);
        if let Some((object, one)) = follow(window, true) {
            choose(object, one);
        }
    }
}
/// Let the person choose from a menu whose upper left corner is there: which.
pub fn choose_from(object: Id, window: Id, at: Point, wide: f64, now: Option<usize>) -> Option<Id> {
    if window.is_null() || items(object).is_empty() {
        return None;
    }
    let held = app::pressed() != 0;
    show(window, object, at, wide, None);
    if now.is_some() {
        go_to(window, 0, now, false);
    }
    follow(window, held).map(|(object, one)| {
        choose(object, one);
        one
    })
}
pub fn pop_up(object: Id, window: Id, at: Point, wide: f64) {
    choose_from(object, window, at, wide, None);
}
extern "C" fn pop_up_at(object: Id, _: Sel, _: Id, at: Point, view: Id) -> bool {
    let window = if view.is_null() { window::key() } else { super::view::view(view).window.get() };
    let at = if view.is_null() { at } else { super::view::to_window(view).of(at) };
    choose_from(object, window, at, 0., None).is_some()
}
extern "C" fn pop_up_event(_: Id, _: Sel, object: Id, event: Id, _: Id) {
    let it = event::event(event);
    pop_up(object, it.window.get(), it.at.get(), 0.);
}

/// Draw the strip and the menus that are up.
pub fn draw(window: Id, size: Size, high: f64) {
    let it = window::it(window);
    let menus = it.menus.borrow();
    if high > 0. {
        let place = Rect::new(0., size.height, size.width, high);
        colour::fill(&colour::rect(place), colour::ink(look::BAR));
        colour::fill(&colour::rect(Rect::new(0., size.height, size.width, 1.)), colour::ink(look::GRID));
        let open = menus.first().and_then(|shown| shown.strip);
        for (n, (_, title, x, wide)) in strip().into_iter().enumerate() {
            let is = open == Some(n);
            if is {
                colour::fill(&colour::round(Rect::new(x, size.height + 2., wide, high - 3.), 4.), colour::ink(look::ACCENT));
            }
            let ink = colour::ink(if is { look::ON } else { look::TEXT });
            control::draw_text(&title, control::font(13., n == 0), ink, Rect::new(x + 8., size.height, wide, high), Align::Left);
        }
    }
    for shown in menus.iter() {
        draw_menu(shown);
    }
}
fn draw_menu(shown: &Shown) {
    let place = shown.place;
    for (n, dark) in [(4., 0.04), (2., 0.06), (1., 0.1)] {
        colour::fill(&colour::round(place.within(-n, -n).moved(0., -1.), 8.), Colour::new(0., 0., 0., dark));
    }
    colour::fill(&colour::round(place.within(-1., -1.), 7.), colour::ink(look::EDGE));
    colour::fill(&colour::round(place, 6.), colour::ink(look::LIST));
    let Some((context, _)) = crate::draw::current() else { return };
    context.save();
    context.clip_to(&colour::rect(place.within(0., 2.)), false);
    let font = font_of(shown.menu.get());
    let mut y = place.top() - ENDS + shown.down;
    for (n, one) in items(shown.menu.get()).into_iter().enumerate() {
        let its = item(one);
        let high = height_of(one);
        y -= high;
        if high == 0. || y > place.top() || y + high < place.at.y {
            continue;
        }
        if its.is_line.get() {
            colour::fill(&colour::rect(Rect::new(place.at.x + 10., y + 4., place.size.width - 20., 1.)), colour::ink(look::GRID));
            continue;
        }
        let is = shown.at == Some(n) && its.good.get();
        if is {
            colour::fill(&colour::round(Rect::new(place.at.x + 5., y, place.size.width - 10., high), 4.), colour::ink(look::ACCENT));
        }
        let ink = colour::ink(if is {
            0xffffff
        } else if its.good.get() {
            look::TEXT
        } else {
            look::FAINT
        });
        let mut x = place.at.x + SIDE + 12. * its.indent.get() as f64;
        match its.state.get() {
            1 => colour::line(&colour::lines(&[(place.at.x + 9., y + 11.), (place.at.x + 12., y + 7.), (place.at.x + 17., y + 15.)]), ink, 1.5),
            -1 => colour::line(&colour::lines(&[(place.at.x + 9., y + 11.), (place.at.x + 17., y + 11.)]), ink, 1.5),
            _ => {}
        }
        if !its.image.get().is_null() {
            colour::image_put(its.image.get(), Rect::new(x, y + 3., 16., 16.), 1.);
            x += 20.;
        }
        control::draw_text(&text::shown(its.title.get()), font, ink, Rect::new(x, y, place.right() - x, high), Align::Left);
        if its.sub.get().is_null() {
            control::draw_text(&key_shown(one), font, if is { ink } else { colour::ink(look::QUIET) }, Rect::new(place.at.x, y, place.size.width - 14., high), Align::Right);
        } else {
            let x = place.right() - 16.;
            colour::line(&colour::lines(&[(x, y + 7.), (x + 4., y + 11.), (x, y + 15.)]), ink, 1.5);
        }
    }
    context.restore();
}
/// The title of an item, and whether it is only a line.
pub fn item_text(object: Id) -> String {
    if object.is_null() { String::new() } else { text::shown(item(object).title.get()) }
}
pub fn set_state(object: Id, state: isize) {
    if !object.is_null() {
        item(object).state.set(state);
    }
}
pub fn action_of(object: Id) -> (Sel, Id) {
    (item(object).action.get() as Sel, item(object).target.get())
}
pub fn tag_of(object: Id) -> isize {
    if object.is_null() { 0 } else { item(object).tag.get() }
}
