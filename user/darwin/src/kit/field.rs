//! Fields one types a line into, labels, and those with a list to choose from.

use alloc::vec::Vec;
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use super::{
    app, control, event,
    event::flag,
    layout, look, menu,
    text::{Did, Edit, pasted, shortcut},
    things,
    things::Side,
    view,
    view::{bounds_of, flipped, place_of, redraw},
};
use crate::{
    found::{Held, alike, list, note, styled, text},
    graph,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};
use wolfos_cocoa::{
    paint::Colour,
    shape::{Point, Rect, Size},
    text::{Selection, after, lines},
};

struct Field {
    edit: RefCell<Edit>,
    /// The value itself, where it is not only a text.
    value: Held,
    reads: Cell<bool>,
    still: Cell<bool>,
    bare: Cell<bool>,
    edge: Cell<bool>,
    back: Held,
    ink: Held,
    hint: Held,
    delegate: Cell<usize>,
    secret: Cell<bool>,
    looks_for: Cell<bool>,
    wraps: Cell<bool>,
    from: Cell<f64>,
    /// It changed since it has the keys.
    changed: Cell<bool>,
}
impl Default for Field {
    fn default() -> Self {
        Self {
            edit: RefCell::default(),
            value: Held::default(),
            reads: Cell::new(false),
            still: Cell::new(false),
            bare: Cell::new(false),
            edge: Cell::new(true),
            back: Held::default(),
            ink: Held::default(),
            hint: Held::default(),
            delegate: Cell::new(0),
            secret: Cell::new(false),
            looks_for: Cell::new(false),
            wraps: Cell::new(false),
            from: Cell::new(0.),
            changed: Cell::new(false),
        }
    }
}
keeps!(Field);
#[derive(Default)]
struct Several {
    all: RefCell<Vec<Id>>,
    chosen: Cell<Option<usize>>,
    source: Cell<usize>,
    asks: Cell<bool>,
}
keeps!(Several);

pub const CLASSES: &[Own] = &[
    Own { name: "NSTextField", parent: "NSControl", keeps: keeping::<Field>(), does: does! {
        "initWithFrame:" init; "objectValue" value; "setObjectValue:" set_value; "stringValue" string; "attributedStringValue" styled_value; "setAttributedStringValue:" set_styled;
        "isEditable" writes; "setEditable:" set_writes; "isSelectable" may_choose; "setSelectable:" set_may_choose; "isBezeled" edge; "setBezeled:" set_edge; "isBordered" edge; "setBordered:" set_edge;
        "setBezelStyle:" super::ignored; "bezelStyle" no_style; "drawsBackground" draws; "setDrawsBackground:" set_draws; "backgroundColor" back; "setBackgroundColor:" set_back; "textColor" ink;
        "setTextColor:" set_ink; "placeholderString" hint; "setPlaceholderString:" set_hint; "delegate" delegate; "setDelegate:" set_delegate; "acceptsFirstResponder" may_be_first;
        "becomeFirstResponder" begins; "resignFirstResponder" ends; "drawRect:" draw; "mouseDown:" press; "keyDown:" key; "doCommandBySelector:" command; "insertText:" insert;
        "intrinsicContentSize" size; "baselineOffsetFromBottom" baseline; "selectText:" choose_all; "setMaximumNumberOfLines:" super::ignored; "setPreferredMaxLayoutWidth:" control::ignored_number;
        "copy:" edit_command; "cut:" edit_command; "paste:" edit_command; "delete:" edit_command; "selectAll:" edit_command; "undo:" edit_command; "redo:" edit_command; "cell" cell_of;
        "setScrollable:" super::ignored; "setWraps:" set_wraps; "setAllowsEditingTextAttributes:" super::ignored; "setImportsGraphics:" super::ignored;
    }, class_does: does! { "labelWithString:" label; "wrappingLabelWithString:" label_wraps; "textFieldWithString:" field; } },
    Own { name: "NSSecureTextField", parent: "NSTextField", keeps: None, does: does! { "initWithFrame:" init_secret; }, class_does: &[] },
    Own { name: "NSSearchField", parent: "NSTextField", keeps: None, does: does! {
        "initWithFrame:" init_search; "setSendsSearchStringImmediately:" super::ignored; "setSendsWholeSearchString:" super::ignored;
    }, class_does: &[] },
    Own { name: "NSComboBox", parent: "NSTextField", keeps: keeping::<Several>(), does: does! {
        "addItemWithObjectValue:" add; "addItemsWithObjectValues:" add_all; "insertItemWithObjectValue:atIndex:" insert_one; "removeItemAtIndex:" remove; "removeItemWithObjectValue:" remove_one;
        "removeAllItems" remove_all; "numberOfItems" count; "itemObjectValueAtIndex:" at; "indexOfItemWithObjectValue:" place; "objectValues" values; "indexOfSelectedItem" chosen;
        "selectItemAtIndex:" choose; "deselectItemAtIndex:" unchoose; "selectItemWithObjectValue:" choose_value; "objectValueOfSelectedItem" chosen_value; "usesDataSource" asks;
        "setUsesDataSource:" set_asks; "dataSource" source; "setDataSource:" set_source; "reloadData" crate::block::nothing; "noteNumberOfItemsChanged" crate::block::nothing;
        "setButtonBordered:" super::ignored; "isButtonBordered" super::yes; "setCompletes:" super::ignored; "completes" super::no; "setHasVerticalScroller:" super::ignored;
        "setNumberOfVisibleItems:" super::ignored; "numberOfVisibleItems" visible; "setItemHeight:" control::ignored_number; "mouseDown:" combo_press; "keyDown:" combo_key; "drawRect:" combo_draw;
        "dealloc" combo_end;
    }, class_does: &[] },
];

fn of(object: Id) -> &'static Field {
    kept::<Field>(object)
}
extern "C" fn init(object: Id, _: Sel, frame: Rect) -> Id {
    view::of(object).frame.set(frame);
    view::of(object).hug.set([250., 750.]);
    object
}
extern "C" fn init_secret(object: Id, name: Sel, frame: Rect) -> Id {
    of(object).secret.set(true);
    init(object, name, frame)
}
extern "C" fn init_search(object: Id, name: Sel, frame: Rect) -> Id {
    of(object).looks_for.set(true);
    init(object, name, frame)
}
extern "C" fn label(_: Id, name: Sel, text: Id) -> Id {
    let new = field(null_mut(), name, text);
    let kept = of(new);
    kept.reads.set(true);
    kept.still.set(true);
    kept.bare.set(true);
    kept.edge.set(false);
    send!(new, "sizeToFit"; ());
    new
}
extern "C" fn label_wraps(class: Id, name: Sel, text: Id) -> Id {
    let new = label(class, name, text);
    of(new).wraps.set(true);
    new
}
extern "C" fn field(_: Id, _: Sel, text: Id) -> Id {
    let new = objc::autorelease(objc::new("NSTextField"));
    send!(new, "setStringValue:", text; ());
    new
}
extern "C" fn cell_of(object: Id, name: Sel) -> Id {
    // SAFETY: `NSControl` has it, and that is how it is called.
    objc::find(objc::class("NSControl"), name).map_or(null_mut(), |does| unsafe { core::mem::transmute::<objc::Imp, extern "C" fn(Id, Sel) -> Id>(does) }(object, name))
}
extern "C" fn set_wraps(object: Id, _: Sel, on: bool) {
    of(object).wraps.set(on);
}

// What is in it.

fn units(object: Id) -> Vec<u16> {
    of(object).edit.borrow().units.clone()
}
extern "C" fn string(object: Id, _: Sel) -> Id {
    text::from_units(units(object))
}
/// What its formatter makes of the text, or the text itself.
extern "C" fn value(object: Id, name: Sel) -> Id {
    let kept = of(object);
    if !kept.changed.get() && !kept.value.get().is_null() {
        return kept.value.get();
    }
    let text = string(object, name);
    let form = control::of(object).form.get();
    let mut made: Id = null_mut();
    if !form.is_null() && send!(form, "getObjectValue:forString:errorDescription:", &raw mut made, text, null_mut::<Id>(); bool) && !made.is_null() {
        return made;
    }
    text
}
extern "C" fn set_value(object: Id, _: Sel, new: Id) {
    let kept = of(object);
    let units = if objc::is_kind(new, objc::class("NSAttributedString")) { styled::units(new) } else { control::written(object, new) };
    kept.value.set(new);
    kept.changed.set(false);
    if kept.edit.borrow().units != units {
        kept.edit.borrow_mut().set(units);
        kept.from.set(0.);
        layout::needs(object);
        redraw(object);
    }
}
extern "C" fn styled_value(object: Id, _: Sel) -> Id {
    styled::make(units(object), null_mut())
}
extern "C" fn set_styled(object: Id, name: Sel, new: Id) {
    set_value(object, name, new);
}
macro_rules! truths {
    ($($get:ident $set:ident $part:ident $not:literal;)*) => { $(
        extern "C" fn $get(object: Id, _: Sel) -> bool {
            of(object).$part.get() != $not
        }
        extern "C" fn $set(object: Id, _: Sel, on: bool) {
            of(object).$part.set(on != $not);
            layout::needs(object);
            redraw(object);
        }
    )* };
}
truths! {
    may_choose set_may_choose still true;
    edge set_edge edge false;
    draws set_draws bare true;
}
extern "C" fn writes(object: Id, _: Sel) -> bool {
    !of(object).reads.get()
}
extern "C" fn set_writes(object: Id, _: Sel, on: bool) {
    of(object).reads.set(!on);
    if on {
        of(object).still.set(false);
    }
    layout::needs(object);
}
extern "C" fn no_style(_: Id, _: Sel) -> usize {
    0
}
macro_rules! objects {
    ($($get:ident $set:ident $part:ident;)*) => { $(
        extern "C" fn $get(object: Id, _: Sel) -> Id {
            of(object).$part.get()
        }
        extern "C" fn $set(object: Id, _: Sel, new: Id) {
            of(object).$part.set(new);
            redraw(object);
        }
    )* };
}
objects! {
    back set_back back;
    ink set_ink ink;
    hint set_hint hint;
}
extern "C" fn delegate(object: Id, _: Sel) -> Id {
    of(object).delegate.get() as Id
}
const NOTES: &[(&str, &str)] = &[
    ("controlTextDidChange:", "NSControlTextDidChangeNotification"), ("controlTextDidBeginEditing:", "NSControlTextDidBeginEditingNotification"),
    ("controlTextDidEndEditing:", "NSControlTextDidEndEditingNotification"), ("comboBoxSelectionDidChange:", "NSComboBoxSelectionDidChangeNotification"),
    ("comboBoxWillPopUp:", "NSComboBoxWillPopUpNotification"), ("comboBoxWillDismiss:", "NSComboBoxWillDismissNotification"),
];
extern "C" fn set_delegate(object: Id, _: Sel, new: Id) {
    app::listens(object, of(object).delegate.replace(new as usize) as Id, new, NOTES);
}

// Its looks.

const SIDE: f64 = 6.;
fn is_combo(object: Id) -> bool {
    objc::is_kind(object, objc::class("NSComboBox"))
}
extern "C" fn size(object: Id, _: Sel) -> Size {
    let kept = of(object);
    let font = control::font_of(object);
    let (up, down) = things::height_of(font);
    if kept.edge.get() {
        return Size { width: -1., height: up + down + 10. };
    }
    let all = units(object);
    let count = all.split(|&unit| unit == 10).count() as f64;
    let wide = all.split(|&unit| unit == 10).map(|line| things::width_of(line, font)).fold(0., f64::max);
    Size { width: if kept.reads.get() { libm::ceil(wide) + 4. } else { -1. }, height: libm::ceil((up + down) * count) }
}
extern "C" fn baseline(object: Id, _: Sel) -> f64 {
    let frame = view::of(object).frame.get().size.height;
    let height = if frame > 0. { frame } else { view::wants(object).height };
    let (up, down) = things::height_of(control::font_of(object));
    height - libm::floor((height - up - down) / 2.) - up
}
/// Where its letters are.
fn room(object: Id) -> Rect {
    let place = bounds_of(object);
    let kept = of(object);
    let side = if kept.edge.get() { SIDE } else { 2. };
    let left = side + if kept.looks_for.get() { 18. } else { 0. };
    let right = side + if is_combo(object) { 20. } else { 0. };
    Rect::new(place.at.x + left, place.at.y, (place.size.width - left - right).max(0.), place.size.height)
}
/// What one sees of what is in it.
fn seen(object: Id) -> Vec<u16> {
    let units = units(object);
    if of(object).secret.get() { alloc::vec![0x2022; units.len()] } else { units }
}
fn x_of(object: Id, at: usize) -> f64 {
    let all = seen(object);
    let font = control::font_of(object);
    let room = room(object);
    let wide = things::width_of(&all, font);
    let spare = (room.size.width - wide).max(0.);
    let left = match control::of(object).side.get() { Side::Left => 0., Side::Middle => libm::floor(spare / 2.), Side::Right => spare };
    room.at.x + left - of(object).from.get() + things::width_of(&all[..at.min(all.len())], font)
}
fn at_x(object: Id, x: f64) -> usize {
    let all = seen(object);
    let mut at = 0;
    while at < all.len() {
        let next = after(&all, at).max(at + 1);
        if x < (x_of(object, at) + x_of(object, next)) / 2. {
            break;
        }
        at = next;
    }
    at
}
extern "C" fn draw(object: Id, _: Sel, _: Rect) {
    let (kept, place, up) = (of(object), bounds_of(object), flipped(object));
    let off = control::of(object).off.get();
    let back = kept.back.get();
    let paper = if back.is_null() { Colour::of(if off { look::GROUND } else { look::PAPER }) } else { graph::colour_of(back) };
    let keys = control::has_keys(object);
    control::paint(|to| {
        if kept.edge.get() {
            let by = if kept.looks_for.get() { place.size.height / 2. } else { 5. };
            to.fill_round(place, by, paper);
            to.frame(place, by, if keys { 2. } else { 1. }, Colour::of(if keys { look::ACCENT } else { look::EDGE }));
            if kept.looks_for.get() {
                let (x, y, down) = (place.at.x + 13., place.at.y + place.size.height / 2., if up { 1. } else { -1. });
                to.frame(Rect::new(x - 5., y - 5. - down, 8., 8.), 4., 1.5, Colour::of(look::FAINT));
                to.line((x + 2.5, y + 2. * down), (x + 5., y + 5. * down), 1.5, Colour::of(look::FAINT));
            }
        } else if !kept.bare.get() {
            to.fill_rect(place, paper);
        }
        to.save();
        to.clip_rect(Rect::new(room(object).at.x - 1., place.at.y, room(object).size.width + 2., place.size.height));
    });
    let (font, all) = (control::font_of(object), seen(object));
    let own = kept.ink.get();
    let ink = if off { Colour::of(look::OFF) } else if own.is_null() { Colour::of(look::INK) } else { graph::colour_of(own) };
    if !kept.edge.get() && (kept.wraps.get() || all.contains(&10)) {
        several_lines(object, &all, font, ink);
    } else if all.is_empty() && !kept.hint.get().is_null() {
        things::draw_in(&text::units(kept.hint.get()), font, room(object), Side::Left, up, Colour::of(look::OFF));
    } else if kept.reads.get() && !keys {
        things::draw_in(&all, font, room(object), control::of(object).side.get(), up, ink);
    } else {
        let y = things::line_in(font, place, up);
        let chosen = kept.edit.borrow().chosen;
        let (above, below) = things::height_of(font);
        let bar = |from: f64, to: f64, colour: u32| {
            let low = if up { y - above } else { y - below };
            control::paint(|context| context.fill_rect(Rect::new(from, low, to - from, above + below), Colour::of(colour)));
        };
        if keys && !chosen.is_empty() {
            bar(x_of(object, chosen.range().start), x_of(object, chosen.range().end), look::CHOSEN);
        }
        things::draw_units(&all, font, Point { x: x_of(object, 0), y }, up, ink);
        if keys && chosen.is_empty() && !kept.reads.get() {
            let x = libm::floor(x_of(object, chosen.head));
            bar(x, x + 1., look::INK);
        }
    }
    control::paint(graph::Context::restore);
}
fn several_lines(object: Id, all: &[u16], font: Id, ink: Colour) {
    let (place, up) = (room(object), flipped(object));
    let (above, below) = things::height_of(font);
    let most = if of(object).wraps.get() { place.size.width } else { f64::INFINITY };
    for (n, line) in lines(all, most, |at| things::advance(font, wolfos_cocoa::text::letter(all, at).0)).iter().enumerate() {
        let height = above + below;
        let far = n as f64 * height;
        let one = Rect::new(place.at.x, if up { place.at.y + far } else { place.top() - far - height }, place.size.width, height);
        things::draw_in(&all[line.at.clone()], font, one, control::of(object).side.get(), up, ink);
    }
}

// Editing.

extern "C" fn may_be_first(object: Id, _: Sel) -> bool {
    !of(object).still.get() && !control::of(object).off.get()
}
extern "C" fn begins(object: Id, name: Sel) -> bool {
    of(object).changed.set(false);
    choose_all(object, name, null_mut());
    true
}
/// It has the keys no more: what was typed is what it has now.
extern "C" fn ends(object: Id, _: Sel) -> bool {
    settle(object);
    note::say("NSControlTextDidEndEditingNotification", object);
    let mut edit = of(object).edit.borrow_mut();
    let end = edit.units.len();
    edit.chosen = Selection::at(end);
    of(object).from.set(0.);
    true
}
/// Bring the text into the form it has to have.
fn settle(object: Id) {
    let kept = of(object);
    if !kept.changed.get() || control::of(object).form.get().is_null() {
        return;
    }
    let made = value(object, core::ptr::null());
    if !objc::is_kind(made, objc::class("NSString")) {
        set_value(object, core::ptr::null(), made);
    } else if !kept.value.get().is_null() {
        // That was none: it is as before.
        let before = objc::autorelease(objc::retain(kept.value.get()));
        set_value(object, core::ptr::null(), before);
    }
}
extern "C" fn choose_all(object: Id, _: Sel, _: Id) {
    let mut edit = of(object).edit.borrow_mut();
    edit.chosen = Selection { anchor: 0, head: edit.units.len() };
    drop(edit);
    redraw(object);
}
fn bring_head(object: Id) {
    let kept = of(object);
    let room = room(object);
    let head = kept.edit.borrow().chosen.head;
    let x = x_of(object, head);
    if x < room.at.x {
        kept.from.set((kept.from.get() - (room.at.x - x)).max(0.));
    } else if x > room.right() - 1. {
        kept.from.set(kept.from.get() + x - room.right() + 1.);
    }
    let most = (things::width_of(&seen(object), control::font_of(object)) - room.size.width + 2.).max(0.);
    kept.from.set(kept.from.get().min(most));
    redraw(object);
}
fn did(object: Id, did: Did) {
    bring_head(object);
    if did == Did::Changed {
        of(object).changed.set(true);
        note::say("NSControlTextDidChangeNotification", object);
        if of(object).looks_for.get() {
            control::act(object);
        }
    }
}
extern "C" fn insert(object: Id, _: Sel, new: Id) {
    if !of(object).reads.get() {
        let units: Vec<u16> = text::units(new).into_iter().filter(|&unit| unit >= 32).collect();
        of(object).edit.borrow_mut().insert(&units);
        did(object, Did::Changed);
    }
}
extern "C" fn command(object: Id, _: Sel, name: Sel) {
    let kept = of(object);
    let delegate = kept.delegate.get() as Id;
    if objc::responds(delegate, sel!("control:textView:doCommandBySelector:")) && send!(delegate, "control:textView:doCommandBySelector:", object, null_mut::<u8>(), name; bool) {
        return;
    }
    let writes = !kept.reads.get();
    let shown = objc::shown(name);
    match shown.as_str() {
        "insertNewline:" => {
            settle(object);
            kept.changed.set(false);
            note::say("NSControlTextDidEndEditingNotification", object);
            choose_all(object, name, null_mut());
            if control::of(object).off.get() {
                return;
            }
            control::act(object);
            // Nobody else has it: a button may stand for Enter.
            let event = app::enter_event(view::of(object).window.get());
            send!(view::of(object).window.get(), "performKeyEquivalent:", event; bool);
        }
        "insertTab:" => send!(view::of(object).window.get(), "selectNextKeyView:", object; ()),
        "insertBacktab:" => send!(view::of(object).window.get(), "selectPreviousKeyView:", object; ()),
        "paste:" if writes => {
            let new = pasted(true);
            kept.edit.borrow_mut().insert(&new);
            did(object, Did::Changed);
        }
        "cancelOperation:" => {
            let next = send!(object, "nextResponder");
            if !next.is_null() {
                send!(next, "doCommandBySelector:", name; ());
            }
        }
        // What is secret does not get out.
        "copy:" | "cut:" if kept.secret.get() => {}
        _ => {
            let done = kept.edit.borrow_mut().command(&shown, writes);
            if done != Did::Nothing {
                did(object, done);
            }
        }
    }
}
extern "C" fn edit_command(object: Id, name: Sel, _: Id) {
    command(object, name, name);
}
extern "C" fn key(object: Id, name: Sel, event: Id) {
    if let Some(name) = shortcut(event) {
        let name = objc::name(name.as_bytes());
        command(object, name, name);
    } else if event::of(event).flags.get() & flag::COMMAND != 0 && event::units(event).first().is_some_and(|&unit| unit < 0xf700) || event::units(event) == [0x1b] {
        view::pass(object, name, event);
    } else {
        send!(object, "interpretKeyEvents:", list::make(&[event]); ());
    }
}
extern "C" fn press(object: Id, name: Sel, event: Id) {
    let kept = of(object);
    if kept.still.get() || control::of(object).off.get() {
        return view::pass(object, name, event);
    }
    objc::retain(object);
    let at = at_x(object, place_of(object, event).x);
    kept.edit.borrow_mut().press(at, event::of(event).clicks.get(), event::of(event).flags.get() & flag::SHIFT != 0);
    redraw(object);
    app::follow(|event, _| {
        if !event.is_null() && event::of(event).kind.get() == event::kind::LEFT_DRAGGED {
            let at = at_x(object, place_of(object, event).x);
            let mut edit = kept.edit.borrow_mut();
            edit.chosen = edit.chosen.moved(at, true);
            drop(edit);
            bring_head(object);
        }
    });
    objc::autorelease(object);
}

// With a list.

fn several(object: Id) -> &'static Several {
    kept::<Several>(object)
}
extern "C" fn combo_end(object: Id, name: Sel) {
    for one in several(object).all.take() {
        objc::release(one);
    }
    objc::plain_dealloc(object, name);
}
fn all_of(object: Id) -> Vec<Id> {
    let kept = several(object);
    let source = kept.source.get() as Id;
    if kept.asks.get() && !source.is_null() {
        let count = send!(source, "numberOfItemsInComboBox:", object; i64);
        return (0..count).map(|n| send!(source, "comboBox:objectValueForItemAtIndex:", object, n)).collect();
    }
    kept.all.borrow().clone()
}
extern "C" fn insert_one(object: Id, _: Sel, new: Id, at: usize) {
    let kept = several(object);
    let count = kept.all.borrow().len();
    kept.all.borrow_mut().insert(at.min(count), objc::retain(new));
}
extern "C" fn add(object: Id, name: Sel, new: Id) {
    insert_one(object, name, new, usize::MAX);
}
extern "C" fn add_all(object: Id, name: Sel, all: Id) {
    for one in list::items(all) {
        add(object, name, one);
    }
}
extern "C" fn remove(object: Id, _: Sel, at: usize) {
    let kept = several(object);
    if at < kept.all.borrow().len() {
        let old = kept.all.borrow_mut().remove(at);
        objc::autorelease(old);
        kept.chosen.set(None);
    }
}
extern "C" fn remove_one(object: Id, name: Sel, old: Id) {
    let at = place(object, name, old);
    if at != crate::found::NOT_FOUND {
        remove(object, name, at);
    }
}
extern "C" fn remove_all(object: Id, name: Sel) {
    while !several(object).all.borrow().is_empty() {
        remove(object, name, 0);
    }
}
extern "C" fn count(object: Id, _: Sel) -> usize {
    all_of(object).len()
}
extern "C" fn at(object: Id, name: Sel, at: usize) -> Id {
    let all = all_of(object);
    all.get(at).copied().unwrap_or_else(|| crate::found::out_of_bounds(object, name, at, all.len()))
}
extern "C" fn place(object: Id, _: Sel, one: Id) -> usize {
    all_of(object).into_iter().position(|known| alike(known, one)).unwrap_or(crate::found::NOT_FOUND)
}
extern "C" fn values(object: Id, _: Sel) -> Id {
    list::make(&all_of(object))
}
extern "C" fn chosen(object: Id, _: Sel) -> i64 {
    several(object).chosen.get().map_or(-1, |n| n as i64)
}
extern "C" fn choose(object: Id, _: Sel, at: i64) {
    let new = usize::try_from(at).ok().filter(|&n| n < all_of(object).len());
    if several(object).chosen.replace(new) != new {
        note::say("NSComboBoxSelectionDidChangeNotification", object);
    }
}
extern "C" fn unchoose(object: Id, _: Sel, at: usize) {
    if several(object).chosen.get() == Some(at) {
        several(object).chosen.set(None);
    }
}
extern "C" fn choose_value(object: Id, name: Sel, one: Id) {
    let at = place(object, name, one);
    choose(object, name, if at == crate::found::NOT_FOUND { -1 } else { at as i64 });
}
extern "C" fn chosen_value(object: Id, _: Sel) -> Id {
    several(object).chosen.get().and_then(|n| all_of(object).get(n).copied()).unwrap_or(null_mut())
}
extern "C" fn asks(object: Id, _: Sel) -> bool {
    several(object).asks.get()
}
extern "C" fn set_asks(object: Id, _: Sel, on: bool) {
    several(object).asks.set(on);
}
extern "C" fn source(object: Id, _: Sel) -> Id {
    several(object).source.get() as Id
}
extern "C" fn set_source(object: Id, _: Sel, new: Id) {
    several(object).source.set(new as usize);
}
extern "C" fn visible(_: Id, _: Sel) -> i64 {
    10
}
extern "C" fn combo_draw(object: Id, name: Sel, part: Rect) {
    draw(object, name, part);
    let place = bounds_of(object);
    control::arrow(Rect::new(place.right() - 21., place.at.y, 16., place.size.height), flipped(object), view::ink(!control::of(object).off.get()));
}
fn open(object: Id, name: Sel) {
    let list = objc::autorelease(objc::new("NSMenu"));
    send!(list, "setAutoenablesItems:", false; ());
    let now = units(object);
    let mut lit = None;
    for (n, one) in all_of(object).into_iter().enumerate() {
        let title = control::written(object, one);
        if title == now {
            lit = Some(n);
        }
        send!(list, "addItem:", menu::new_item(text::from_units(title), core::ptr::null(), text::make("")); ());
    }
    note::say("NSComboBoxWillPopUpNotification", object);
    let place = view::frame_in_window(object);
    let picked = menu::pick(view::of(object).window.get(), list, Point { x: place.at.x, y: place.at.y - 1. }, place.size.width, lit);
    note::say("NSComboBoxWillDismissNotification", object);
    if let Some(at) = picked.and_then(|one| menu::items_of(list).into_iter().position(|known| known == one)) {
        take(object, name, at);
    }
}
fn take(object: Id, name: Sel, at: usize) {
    let one = self::at(object, name, at);
    set_value(object, name, one);
    choose_all(object, name, null_mut());
    choose(object, name, at as i64);
    control::act(object);
}
extern "C" fn combo_press(object: Id, name: Sel, event: Id) {
    if control::of(object).off.get() {
        return;
    }
    if place_of(object, event).x >= bounds_of(object).right() - 24. || of(object).reads.get() {
        objc::retain(object);
        open(object, name);
        objc::autorelease(object);
    } else {
        press(object, name, event);
    }
}
extern "C" fn combo_key(object: Id, name: Sel, event: Id) {
    let by = match event::units(event).first() {
        Some(0xf700) => -1i64,
        Some(0xf701) => 1,
        _ => return key(object, name, event),
    };
    if event::of(event).flags.get() & flag::OPTION != 0 {
        return open(object, name);
    }
    let count = all_of(object).len() as i64;
    let to = chosen(object, name).max(-1) + by;
    if (0..count).contains(&to) {
        take(object, name, to as usize);
    }
}
