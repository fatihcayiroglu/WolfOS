//! `NSTextField` and its kind: lines of text that are shown or written.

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
    control::{self, control},
    event, holds, menu, props,
    view::{self, redraw, view},
    window,
    writing::{self, Do, Writer},
};
use crate::{
    draw::letters::{self, Laid},
    found::{self, Held, list, styled, table, text},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};

struct Field {
    writer: Writer,
    /// The person typed since the program last knew its value.
    typed: Cell<bool>,
    begun: Cell<bool>,
    /// How far the line is moved left, so that one sees where one is.
    by: Cell<f64>,
    bezeled: Cell<bool>,
    bordered: Cell<bool>,
    clear: Cell<bool>,
    ink: Held,
    behind: Held,
    hint: Held,
    delegate: Known,
    single: Cell<bool>,
    widest: Cell<f64>,
}
impl Default for Field {
    fn default() -> Self {
        Self {
            writer: Writer::default(),
            typed: Cell::default(),
            begun: Cell::default(),
            by: Cell::default(),
            bezeled: Cell::new(true),
            bordered: Cell::default(),
            clear: Cell::default(),
            ink: Held::default(),
            behind: Held::default(),
            hint: Held::default(),
            delegate: Known::default(),
            single: Cell::default(),
            widest: Cell::default(),
        }
    }
}
keeps!(Field);
#[derive(Default)]
struct Combo {
    items: RefCell<Vec<Held>>,
    chosen: Cell<Option<usize>>,
    source: Known,
    by_source: Cell<bool>,
    completes: Cell<bool>,
}
keeps!(Combo);

pub const CLASSES: &[Own] = &[
    Own { name: "NSTextField", parent: "NSControl", keeps: keeping::<Field>(), does: does! {
        "objectValue" value; "setObjectValue:" set_value; "attributedStringValue" styled_value; "isEditable" is_written; "setEditable:" set_writes; "isSelectable" chooses; "setSelectable:" set_chooses; "isBezeled" bezeled; "setBezeled:" set_bezeled;
        "isBordered" bordered; "setBordered:" set_bordered; "drawsBackground" draws; "setDrawsBackground:" set_draws; "textColor" ink; "setTextColor:" set_ink; "backgroundColor" behind; "setBackgroundColor:" set_behind;
        "placeholderString" hint; "setPlaceholderString:" set_hint; "placeholderAttributedString" hint; "setPlaceholderAttributedString:" set_hint; "delegate" delegate; "setDelegate:" set_delegate; "bezelStyle" zero;
        "setBezelStyle:" set_zero; "acceptsFirstResponder" can_write; "becomeFirstResponder" begin; "resignFirstResponder" finish; "keyDown:" writing::key_down; "mouseDown:" pressed; "menuForEvent:" writing::menu_for;
        "selectText:" select; "drawRect:" draw; "intrinsicContentSize" own_size; "insertText:" writing::insert; "doCommandBySelector:" command; "validateMenuItem:" writing::may_do; "currentEditor" editor; "selectedRange" writing::chosen;
        "setSelectedRange:" writing::choose; "string" shown; "setString:" set_shown; "usesSingleLineMode" single; "setUsesSingleLineMode:" set_single; "preferredMaxLayoutWidth" widest; "setPreferredMaxLayoutWidth:" set_widest;
        "maximumNumberOfLines" zero; "setMaximumNumberOfLines:" set_zero; "setFont:" set_font; "setAlignment:" set_align; "abortEditing" abort; "validateEditing" validate; "setAllowsEditingTextAttributes:" ignored;
        "allowsEditingTextAttributes" view::no; "setImportsGraphics:" ignored; "setAutomaticTextCompletionEnabled:" ignored; "setFrameSize:" set_size; "setTitle:" set_shown; "title" shown; "setTitleWithMnemonic:" set_shown;
    }, class_does: does! {
        "labelWithString:" new_label; "wrappingLabelWithString:" new_wrapped; "textFieldWithString:" new_field; "labelWithAttributedString:" new_styled;
    } },
    Own { name: "NSSecureTextField", parent: "NSTextField", keeps: None, does: &[], class_does: &[] },
    Own { name: "NSSearchField", parent: "NSTextField", keeps: None, does: does! {
        "mouseDown:" search_pressed; "sendsSearchStringImmediately" view::yes; "setSendsSearchStringImmediately:" ignored; "sendsWholeSearchString" view::no; "setSendsWholeSearchString:" ignored; "recentSearches" no_items;
        "setRecentSearches:" view::say_no; "setRecentsAutosaveName:" view::say_no; "setMaximumRecents:" set_zero; "setSearchMenuTemplate:" view::say_no; "setCentersPlaceholder:" ignored;
    }, class_does: &[] },
    Own { name: "NSComboBox", parent: "NSTextField", keeps: keeping::<Combo>(), does: does! {
        "addItemWithObjectValue:" combo_add; "addItemsWithObjectValues:" combo_add_all; "insertItemWithObjectValue:atIndex:" combo_insert; "removeItemAtIndex:" combo_remove_at; "removeItemWithObjectValue:" combo_remove;
        "removeAllItems" combo_clear; "numberOfItems" combo_count; "itemObjectValueAtIndex:" combo_at; "objectValues" combo_all; "indexOfItemWithObjectValue:" combo_index; "indexOfSelectedItem" combo_chosen;
        "objectValueOfSelectedItem" combo_chosen_value; "selectItemAtIndex:" combo_choose; "selectItemWithObjectValue:" combo_choose_value; "deselectItemAtIndex:" combo_leave; "usesDataSource" combo_by_source;
        "setUsesDataSource:" combo_set_by_source; "dataSource" combo_source; "setDataSource:" combo_set_source; "completes" combo_completes; "setCompletes:" combo_set_completes; "reloadData" combo_reload; "noteNumberOfItemsChanged" combo_reload;
        "setButtonBordered:" ignored; "isButtonBordered" view::yes; "numberOfVisibleItems" combo_count; "setNumberOfVisibleItems:" set_zero; "hasVerticalScroller" view::yes; "setHasVerticalScroller:" ignored; "setItemHeight:" set_real;
        "setIntercellSpacing:" set_spacing; "mouseDown:" combo_pressed; "scrollItemAtIndexToVisible:" set_zero; "scrollItemAtIndexToTop:" set_zero; "intrinsicContentSize" combo_size;
    }, class_does: &[] },
];

extern "C" fn ignored(_: Id, _: Sel, _: bool) {}
extern "C" fn zero(_: Id, _: Sel) -> usize {
    0
}
extern "C" fn set_zero(_: Id, _: Sel, _: usize) {}
extern "C" fn set_real(_: Id, _: Sel, _: f64) {}
extern "C" fn set_spacing(_: Id, _: Sel, _: Size) {}
extern "C" fn no_items(_: Id, _: Sel) -> Id {
    list::make(&[])
}

fn field(object: Id) -> &'static Field {
    kept::<Field>(object)
}
pub fn writer(object: Id) -> &'static Writer {
    &field(object).writer
}
/// Whether one writes in a view.
pub fn writes(object: Id) -> bool {
    let is = |class| objc::is_kind(object, objc::class(class));
    (is("NSTextField") || is("NSText")) && writing::writer(object).writes.get()
}
pub fn is_secret(object: Id) -> bool {
    objc::is_kind(object, objc::class("NSSecureTextField"))
}
fn is_search(object: Id) -> bool {
    objc::is_kind(object, objc::class("NSSearchField"))
}
fn is_combo(object: Id) -> bool {
    objc::is_kind(object, objc::class("NSComboBox"))
}
pub extern "C" fn interpret(object: Id, name: Sel, all: Id) {
    writing::interpret(object, name, all);
}

props! { Field;
    bezeled set_bezeled bezeled bool;
    bordered set_bordered bordered bool;
    single set_single single bool;
    widest set_widest widest f64;
}
holds! { Field;
    ink_or_none set_ink ink set;
    behind_or_none set_behind behind set;
    hint set_hint hint set_copy;
}
extern "C" fn delegate(object: Id, _: Sel) -> Id {
    field(object).delegate.get()
}
extern "C" fn set_delegate(object: Id, _: Sel, who: Id) {
    field(object).delegate.set(who);
}
extern "C" fn ink(object: Id, name: Sel) -> Id {
    let own = ink_or_none(object, name);
    if own.is_null() { colour::of(look::TEXT) } else { own }
}
extern "C" fn behind(object: Id, name: Sel) -> Id {
    let own = behind_or_none(object, name);
    if own.is_null() { colour::of(look::FIELD) } else { own }
}
extern "C" fn draws(object: Id, _: Sel) -> bool {
    !field(object).clear.get()
}
extern "C" fn set_draws(object: Id, _: Sel, is: bool) {
    field(object).clear.set(!is);
    redraw(object);
}
extern "C" fn is_written(object: Id, _: Sel) -> bool {
    writer(object).writes.get()
}
extern "C" fn set_writes(object: Id, _: Sel, is: bool) {
    writer(object).writes.set(is);
    writer(object).chooses.set(is || writer(object).chooses.get());
    writing::relay(object);
    view::changed(object);
}
extern "C" fn chooses(object: Id, _: Sel) -> bool {
    writer(object).chooses.get()
}
extern "C" fn set_chooses(object: Id, _: Sel, is: bool) {
    writer(object).chooses.set(is);
    if !is {
        set_writes(object, core::ptr::null(), false);
    }
}
extern "C" fn can_write(object: Id, _: Sel) -> bool {
    let it = writer(object);
    control(object).enabled.get() && (it.writes.get() || it.chooses.get()) && !control(object).refuses.get()
}
extern "C" fn set_font(object: Id, _: Sel, font: Id) {
    control(object).font.set(font);
    writing::relay(object);
    view::changed(object);
}
extern "C" fn set_align(object: Id, _: Sel, align: usize) {
    control(object).align.set(align);
    writing::relay(object);
    redraw(object);
}
extern "C" fn set_size(object: Id, name: Sel, size: Size) {
    view::set_frame_size(object, name, size);
    writing::relay(object);
}

// Its value.

fn new_with(class: &str, title: Id, writes: bool) -> Id {
    let new = objc::autorelease(objc::new(class));
    if !writes {
        set_writes(new, core::ptr::null(), false);
        writer(new).chooses.set(false);
        field(new).bezeled.set(false);
        field(new).clear.set(true);
    }
    send!(new, "setObjectValue:", title; ());
    send!(new, "sizeToFit"; ());
    new
}
extern "C" fn new_label(_: Id, name: Sel, title: Id) -> Id {
    let new = new_with("NSTextField", title, false);
    set_single(new, name, true);
    control(new).ends.set(2);
    new
}
pub fn label(title: &str) -> Id {
    new_label(null_mut(), core::ptr::null(), text::make(title))
}
extern "C" fn new_wrapped(_: Id, _: Sel, title: Id) -> Id {
    new_with("NSTextField", title, false)
}
pub fn wrapped(title: Id) -> Id {
    new_wrapped(null_mut(), core::ptr::null(), title)
}
extern "C" fn new_styled(_: Id, _: Sel, title: Id) -> Id {
    new_with("NSTextField", title, false)
}
extern "C" fn new_field(_: Id, _: Sel, title: Id) -> Id {
    new_with("NSTextField", title, true)
}
/// What the program gets: what was typed, if it means something.
extern "C" fn value(object: Id, _: Sel) -> Id {
    let own = control(object).value.get();
    if !field(object).typed.get() {
        return own;
    }
    let typed = text::from_units(writer(object).edit.borrow().text().to_vec());
    control::read(object, typed).unwrap_or(own)
}
fn units_of(object: Id, value: Id) -> Vec<u16> {
    let format = control(object).format.get();
    if !format.is_null() && !value.is_null() {
        let shown = send!(format, "stringForObjectValue:", value);
        if !shown.is_null() {
            return text::units(shown);
        }
    }
    if value.is_null() {
        Vec::new()
    } else if objc::is_kind(value, objc::class("NSAttributedString")) {
        styled::units(value)
    } else if objc::is_kind(value, objc::class("NSString")) {
        text::units(value)
    } else {
        text::units(send!(value, "description"))
    }
}
extern "C" fn set_value(object: Id, _: Sel, new: Id) {
    let it = field(object);
    control(object).value.set_copy(new);
    it.typed.set(false);
    let units = units_of(object, new);
    if it.writer.edit.borrow().text() != units {
        it.writer.edit.borrow_mut().set(units);
        it.by.set(0.);
    }
    if is_combo(object) {
        let at = combo_index(object, core::ptr::null(), new);
        kept::<Combo>(object).chosen.set(usize::try_from(at).ok().filter(|&at| at != found::NOT_FOUND));
    }
    writing::relay(object);
    view::changed(object);
}
extern "C" fn styled_value(object: Id, _: Sel) -> Id {
    let own = control(object).value.get();
    if !field(object).typed.get() && objc::is_kind(own, objc::class("NSAttributedString")) {
        return own;
    }
    styled::make(writer(object).edit.borrow().text().to_vec(), looks(object))
}
extern "C" fn shown(object: Id, _: Sel) -> Id {
    text::from_units(writer(object).edit.borrow().text().to_vec())
}
extern "C" fn set_shown(object: Id, _: Sel, new: Id) {
    send!(object, "setObjectValue:", new; ());
}

// How it lies.

fn is_box(object: Id) -> bool {
    field(object).bezeled.get() || field(object).bordered.get()
}
/// The letters' area in it.
fn inner(object: Id) -> Rect {
    let r = view::area(object);
    let (mut left, mut right) = if is_box(object) { (6., 6.) } else { (2., 2.) };
    if is_search(object) {
        (left, right) = (24., 22.);
    }
    if is_combo(object) {
        right = 24.;
    }
    Rect::new(left, 0., (r.size.width - left - right).max(1.), r.size.height)
}
fn line_high(object: Id) -> f64 {
    let font = control::font_of(object, core::ptr::null());
    libm::ceil(send!(font, "ascender"; f64) - send!(font, "descender"; f64))
}
/// Whether its text goes on in the next line.
fn wraps(object: Id) -> bool {
    let it = field(object);
    let room = view::size(object).height > 1.9 * line_high(object) + 8.;
    control(object).ends.get() < 2 && !it.single.get() && !is_secret(object) && !is_search(object) && !is_combo(object) && (!it.writer.writes.get() || room)
}
fn paragraph(object: Id) -> Id {
    let all = control(object);
    if wraps(object) {
        return letters::paragraph(all.align.get(), all.ends.get());
    }
    // What is written moves instead of ending with dots.
    let moves = writer(object).writes.get() || window::has_keys(object);
    let ends = if moves || all.ends.get() < 2 { 2 } else { all.ends.get() };
    letters::paragraph(all.align.get(), ends)
}
fn looks(object: Id) -> Id {
    letters::looks(control::font_of(object, core::ptr::null()), null_mut(), paragraph(object))
}
pub fn lay(object: Id, width: f64) -> Laid {
    let own = control(object).value.get();
    if !field(object).typed.get() && objc::is_kind(own, objc::class("NSAttributedString")) {
        return letters::lay_styled(own, width);
    }
    let units = writer(object).edit.borrow().text().to_vec();
    let count = units.len();
    // Each letter of a secret is a point.
    let units = if is_secret(object) { alloc::vec![0x2022; count] } else { units };
    letters::lay(&units, &[(count, looks(object))], width)
}
/// Where its letters begin, and how wide the lines are.
pub fn room(object: Id) -> (Point, f64) {
    let r = inner(object);
    let high = if wraps(object) { 0. } else { line_high(object) };
    let y = if wraps(object) { if is_box(object) { 3. } else { 0. } } else { libm::floor((r.size.height - high) / 2.) };
    (Point { x: r.at.x - field(object).by.get(), y: r.at.y + y.max(0.) }, r.size.width)
}
/// Keep a place in the line in sight.
pub fn seen(object: Id, x: f64) {
    let (it, wide) = (field(object), inner(object).size.width);
    if wraps(object) {
        return it.by.set(0.);
    }
    let whole = writing::laid(object).size().width;
    let by = it.by.get();
    let by = if x - by > wide - 2. { x - wide + 2. } else { by.min(x) };
    it.by.set(by.min((whole - wide + 2.).max(0.)).max(0.));
}
extern "C" fn own_size(object: Id, _: Sel) -> Size {
    let it = field(object);
    let more = if is_box(object) { 12. } else { 4. };
    let wide = if wraps(object) && it.widest.get() > 0. { it.widest.get() - more } else { 1e7 };
    // With no width it is not shortened.
    let own = control(object).value.get();
    let size = if !it.typed.get() && objc::is_kind(own, objc::class("NSAttributedString")) {
        letters::lay_styled(own, wide).size()
    } else {
        let units = it.writer.edit.borrow().text().to_vec();
        let count = units.len();
        letters::lay(&units, &[(count, letters::looks(control::font_of(object, core::ptr::null()), null_mut(), letters::paragraph(0, if wide < 1e6 { 0 } else { 2 })))], wide).size()
    };
    let high = size.height.max(line_high(object)) + if is_box(object) { 7. } else { 0. };
    Size { width: if it.writer.writes.get() { -1. } else { size.width + more }, height: high }
}
extern "C" fn combo_size(object: Id, name: Sel) -> Size {
    Size { width: -1., height: own_size(object, name).height.max(25.) }
}
extern "C" fn draw(object: Id, name: Sel, _: Rect) {
    let (it, r) = (field(object), view::area(object));
    let good = control(object).enabled.get();
    let round = if is_search(object) { r.size.height / 2. } else { 5. };
    if is_box(object) {
        let shape = colour::round(r.within(0.5, 0.5), round);
        let face = if it.clear.get() && !it.bezeled.get() { None } else { Some(colour::colour(behind(object, name))) };
        if let Some(face) = face {
            colour::fill(&shape, if good { face } else { Colour::of(look::WINDOW) });
        }
        colour::line(&shape, Colour::of(look::EDGE), 1.);
        control::ring(object, r, round);
    } else if !it.clear.get() {
        colour::fill(&colour::rect(r), colour::colour(behind(object, name)));
    }
    let area = inner(object);
    let from = room(object).0;
    if let Some((context, _)) = crate::draw::current() {
        context.save();
        context.clip_to(&colour::rect(Rect::new(area.at.x - 2., area.at.y, area.size.width + 4., area.size.height)), false);
        if it.writer.edit.borrow().text().is_empty() && !it.hint.get().is_null() {
            let hint = it.hint.get();
            let units = if objc::is_kind(hint, objc::class("NSAttributedString")) { styled::units(hint) } else { text::units(hint) };
            control::draw_units(&units, control::font_of(object, name), Colour::of(look::FAINT), Rect::new(area.at.x, from.y, area.size.width, line_high(object)), control(object).align.get(), 4);
        }
        let ink = colour::colour(ink(object, name));
        writing::draw_text(object, from, if good { ink } else { Colour::of(look::FAINT) });
        context.restore();
    }
    let ink = Colour::of(look::QUIET);
    let y = r.size.height / 2.;
    if is_search(object) {
        colour::line(&colour::oval(Rect::new(8., y - 5., 8., 8.)), ink, 1.4);
        colour::line(&colour::lines(&[(14.8, y + 1.8), (18., y + 5.)]), ink, 1.6);
        if !it.writer.edit.borrow().text().is_empty() {
            let x = r.size.width - 13.;
            colour::line(&colour::lines(&[(x - 3., y - 3.), (x + 3., y + 3.)]), ink, 1.4);
            colour::line(&colour::lines(&[(x + 3., y - 3.), (x - 3., y + 3.)]), ink, 1.4);
        }
    }
    if is_combo(object) {
        let x = r.size.width - 12.;
        colour::fill(&colour::rect(Rect::new(r.size.width - 23., 4., 1., r.size.height - 8.)), Colour::of(look::GRID));
        colour::line(&colour::lines(&[(x - 3.5, y - 1.5), (x, y + 2.), (x + 3.5, y - 1.5)]), Colour::of(if good { look::TEXT } else { look::FAINT }), 1.5);
    }
}

// Writing in it.

/// Tell whom it may concern, with who is written in.
fn say(object: Id, what: &str, name: &str) {
    let info = table::make(&[(text::make("NSFieldEditor"), object)]);
    found::note::say_with(name, object, info);
    let who = field(object).delegate.get();
    if !who.is_null() && objc::responds(who, objc::name(what.as_bytes())) {
        let note = send!(objc::class("NSNotification").cast(), "notificationWithName:object:userInfo:", text::make(name), object, info);
        app::tell(who, what, note);
    }
}
extern "C" fn begin(object: Id, _: Sel) -> bool {
    writing::relay(object);
    let count = writer(object).edit.borrow().text().len();
    writer(object).edit.borrow_mut().choose(0, count);
    true
}
extern "C" fn select(object: Id, _: Sel, _: Id) {
    let window = view(object).window.get();
    if !window.is_null() && window::first(window) != object {
        send!(window, "makeFirstResponder:", object; bool);
    }
    writing::work(object, Do::All);
}
/// What was typed is its value now, if it means something.
fn take(object: Id) -> bool {
    let it = field(object);
    if it.typed.get() {
        let typed = shown(object, core::ptr::null());
        match control::read(object, typed) {
            Some(value) => {
                // It is written as such values are.
                set_value(object, core::ptr::null(), value);
            }
            None => {
                let who = it.delegate.get();
                let ask = sel!("control:didFailToFormatString:errorDescription:");
                if !who.is_null() && objc::responds(who, ask) && send!(who, "control:didFailToFormatString:errorDescription:", object, typed, null_mut::<u8>(); bool) {
                    it.typed.set(false);
                } else {
                    set_value(object, core::ptr::null(), control(object).value.get());
                }
            }
        }
    }
    true
}
extern "C" fn finish(object: Id, _: Sel) -> bool {
    let it = field(object);
    let who = it.delegate.get();
    if it.begun.get() && !who.is_null() && objc::responds(who, sel!("control:textShouldEndEditing:")) && !send!(who, "control:textShouldEndEditing:", object, object; bool) {
        return false;
    }
    take(object);
    it.by.set(0.);
    let end = it.writer.edit.borrow().text().len();
    it.writer.edit.borrow_mut().choose(end, end);
    writing::relay(object);
    if it.begun.replace(false) {
        super::bind::tell_back(object);
        say(object, "controlTextDidEndEditing:", "NSControlTextDidEndEditingNotification");
    }
    true
}
extern "C" fn validate(object: Id, _: Sel) {
    take(object);
}
extern "C" fn abort(object: Id, _: Sel) -> bool {
    let was = field(object).begun.replace(false);
    if was {
        set_value(object, core::ptr::null(), control(object).value.get());
    }
    was
}
extern "C" fn editor(object: Id, _: Sel) -> Id {
    if window::has_keys(object) && writer(object).writes.get() { object } else { null_mut() }
}
/// The person changed the text.
pub fn wrote(object: Id) {
    let it = field(object);
    it.typed.set(true);
    if !it.begun.replace(true) {
        say(object, "controlTextDidBeginEditing:", "NSControlTextDidBeginEditingNotification");
    }
    if is_combo(object) {
        combo_wrote(object);
    }
    say(object, "controlTextDidChange:", "NSControlTextDidChangeNotification");
    if is_search(object) || control(object).always.get() {
        control::act(object);
    }
}
extern "C" fn command(object: Id, name: Sel, what: Sel) {
    let who = field(object).delegate.get();
    if !who.is_null() && objc::responds(who, sel!("control:textView:doCommandBySelector:")) && send!(who, "control:textView:doCommandBySelector:", object, object, what; bool) {
        return;
    }
    if is_combo(object) && what == sel!("moveDown:") {
        return combo_open(object);
    }
    view::command(object, name, what);
}
/// Keys that end writing in it.
pub fn leave(object: Id, how: Do) -> bool {
    let window = view(object).window.get();
    match how {
        Do::Tab => send!(window, "selectNextKeyView:", object; ()),
        Do::BackTab => send!(window, "selectPreviousKeyView:", object; ()),
        _ => {
            let enters = matches!(how, Do::Enter);
            objc::retain(object);
            if enters {
                take(object);
                if field(object).begun.replace(false) {
                    say(object, "controlTextDidEndEditing:", "NSControlTextDidEndEditingNotification");
                }
                writing::work(object, Do::All);
            } else if is_search(object) {
                clear(object);
            }
            let acts = enters && control::act(object);
            // A window's button for these keys is meant otherwise.
            let event = send!(app::app(), "currentEvent");
            if !acts && !event.is_null() && !window.is_null() {
                send!(window, "performKeyEquivalent:", event; bool);
            }
            objc::release(object);
        }
    }
    true
}
extern "C" fn pressed(object: Id, name: Sel, event: Id) {
    if !control(object).enabled.get() || !can_write(object, name) {
        return send!(send!(object, "nextResponder"), "mouseDown:", event; ());
    }
    writing::pressed(object, name, event);
}
fn clear(object: Id) {
    let count = writer(object).edit.borrow().text().len();
    if count > 0 {
        writing::write(object, 0..count, &[], false);
    }
}
extern "C" fn search_pressed(object: Id, name: Sel, event: Id) {
    if control(object).enabled.get() && view::place_of(object, event).x > view::size(object).width - 22. {
        clear(object);
    } else {
        pressed(object, name, event);
    }
}

// Fields with a list to choose from.

fn combo(object: Id) -> &'static Combo {
    kept::<Combo>(object)
}
fn combo_items(object: Id) -> Vec<Id> {
    let it = combo(object);
    let from = it.source.get();
    if it.by_source.get() {
        if from.is_null() {
            return Vec::new();
        }
        let count = send!(from, "numberOfItemsInComboBox:", object; isize);
        return (0..count).map(|n| send!(from, "comboBox:objectValueForItemAtIndex:", object, n)).collect();
    }
    it.items.borrow().iter().map(Held::get).collect()
}
extern "C" fn combo_add(object: Id, _: Sel, new: Id) {
    combo(object).items.borrow_mut().push(Held::with(new));
}
extern "C" fn combo_add_all(object: Id, name: Sel, all: Id) {
    list::items(all).into_iter().for_each(|one| combo_add(object, name, one));
}
extern "C" fn combo_insert(object: Id, _: Sel, new: Id, at: usize) {
    let mut all = combo(object).items.borrow_mut();
    let at = at.min(all.len());
    all.insert(at, Held::with(new));
}
extern "C" fn combo_remove_at(object: Id, name: Sel, at: usize) {
    let count = combo(object).items.borrow().len();
    if at >= count {
        found::out_of_bounds(object, name, at, count);
    }
    combo(object).items.borrow_mut().remove(at);
    combo_reload(object, name);
}
extern "C" fn combo_remove(object: Id, name: Sel, old: Id) {
    let at = combo_index(object, name, old);
    if at >= 0 && at as usize != found::NOT_FOUND {
        combo_remove_at(object, name, at as usize);
    }
}
extern "C" fn combo_clear(object: Id, name: Sel) {
    combo(object).items.borrow_mut().clear();
    combo_reload(object, name);
}
extern "C" fn combo_count(object: Id, _: Sel) -> isize {
    combo_items(object).len() as isize
}
extern "C" fn combo_at(object: Id, name: Sel, at: usize) -> Id {
    let all = combo_items(object);
    all.get(at).copied().unwrap_or_else(|| found::out_of_bounds(object, name, at, all.len()))
}
extern "C" fn combo_all(object: Id, _: Sel) -> Id {
    list::make(&combo_items(object))
}
extern "C" fn combo_index(object: Id, _: Sel, wanted: Id) -> isize {
    combo_items(object).into_iter().position(|one| found::alike(one, wanted)).unwrap_or(found::NOT_FOUND) as isize
}
extern "C" fn combo_chosen(object: Id, _: Sel) -> isize {
    combo(object).chosen.get().map_or(-1, |at| at as isize)
}
extern "C" fn combo_chosen_value(object: Id, _: Sel) -> Id {
    combo(object).chosen.get().and_then(|at| combo_items(object).get(at).copied()).unwrap_or(null_mut())
}
extern "C" fn combo_choose(object: Id, _: Sel, at: isize) {
    let all = combo_items(object);
    let Some(&one) = usize::try_from(at).ok().and_then(|at| all.get(at)) else { return };
    let was = combo(object).chosen.get();
    set_value(object, core::ptr::null(), one);
    combo(object).chosen.set(Some(at as usize));
    if was != Some(at as usize) {
        combo_say(object, "comboBoxSelectionDidChange:", "NSComboBoxSelectionDidChangeNotification");
    }
}
fn combo_say(object: Id, what: &str, name: &str) {
    app::say_to(field(object).delegate.get(), what, name, object);
}
extern "C" fn combo_choose_value(object: Id, name: Sel, value: Id) {
    let at = combo_index(object, name, value);
    if at as usize == found::NOT_FOUND {
        combo(object).chosen.set(None);
    } else {
        combo_choose(object, name, at);
    }
}
extern "C" fn combo_leave(object: Id, _: Sel, _: isize) {
    combo(object).chosen.set(None);
}
extern "C" fn combo_reload(object: Id, _: Sel) {
    let it = combo(object);
    it.chosen.set(it.chosen.get().filter(|&at| at < combo_items(object).len()));
}
props! { Combo;
    combo_by_source combo_set_by_source by_source bool;
    combo_completes combo_set_completes completes bool;
}
extern "C" fn combo_source(object: Id, _: Sel) -> Id {
    combo(object).source.get()
}
extern "C" fn combo_set_source(object: Id, _: Sel, from: Id) {
    combo(object).source.set(from);
}
/// What is typed may be one of them, or the begin of one.
fn combo_wrote(object: Id) {
    let it = combo(object);
    let typed: String = text::shown(shown(object, core::ptr::null()));
    let titles: Vec<String> = combo_items(object).into_iter().map(control::shown).collect();
    it.chosen.set(titles.iter().position(|one| *one == typed));
    let edit = &writer(object).edit;
    let (at, count) = (edit.borrow().chosen(), edit.borrow().text().len());
    let last = send!(app::app(), "currentEvent");
    let erases = !last.is_null() && matches!(event::event(last).plain_char(), Some('\u{7f}' | '\u{8}' | '\u{f728}'));
    if it.completes.get() && !typed.is_empty() && at.is_empty() && at.start == count && !erases {
        if let Some(whole) = titles.iter().find(|one| one.to_lowercase().starts_with(&typed.to_lowercase()) && one.len() > typed.len()) {
            let rest: Vec<u16> = whole.encode_utf16().skip(count).collect();
            let mut edit = edit.borrow_mut();
            edit.change(count..count, &rest, true);
            let end = edit.text().len();
            edit.choose(count, end);
            drop(edit);
            writing::relay(object);
        }
    }
}
fn combo_open(object: Id) {
    if !control(object).enabled.get() {
        return;
    }
    let menu = menu::new_menu("");
    menu::set_owner(menu, object);
    send!(menu, "setAutoenablesItems:", false; ());
    let now = combo(object).chosen.get();
    for (n, one) in combo_items(object).into_iter().enumerate() {
        let item = menu::new_item(text::make(&control::shown(one)), core::ptr::null(), null_mut());
        send!(item, "setTag:", n as isize; ());
        menu::set_state(item, isize::from(now == Some(n)));
        send!(menu, "addItem:", item; ());
    }
    combo_say(object, "comboBoxWillPopUp:", "NSComboBoxWillPopUpNotification");
    let r = view::to_window(object).of_rect(view::area(object));
    menu::choose_from(menu, view(object).window.get(), r.at, r.size.width, now);
    combo_say(object, "comboBoxWillDismiss:", "NSComboBoxWillDismissNotification");
}
pub fn chosen_in_menu(owner: Id, one: Id) {
    if is_combo(owner) {
        combo_choose(owner, core::ptr::null(), menu::tag_of(one));
        writing::work(owner, Do::All);
        control::act(owner);
    }
}
extern "C" fn combo_pressed(object: Id, name: Sel, event: Id) {
    if view::place_of(object, event).x > view::size(object).width - 24. || !writer(object).writes.get() {
        combo_open(object);
    } else {
        pressed(object, name, event);
    }
}
