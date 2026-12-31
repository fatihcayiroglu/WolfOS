//! What is written in: how keys and the mouse change a text and choose in it,
//! `NSTextView`, and the objects a text view has its text in.

use alloc::{rc::Rc, string::String, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use wolfos_cocoa::{
    edit::{Edit, Go},
    paint::Colour,
    shape::{Point, Rect, Size},
};

use super::{
    Known, app,
    colour::{self, look},
    control, desk, drag,
    event,
    field, menu,
    view::{self, redraw, view},
    window,
};
use crate::{
    draw::{
        self,
        letters::{self, Laid},
    },
    found::{self, Held, Range, list, note, styled, table, text},
    objc::{self, Does, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};

/// Where the person is in a text, and how it lies there.
pub struct Writer {
    pub edit: RefCell<Edit>,
    laid: RefCell<Option<(f64, Rc<Laid>)>>,
    /// How far right one wants to be while going up and down.
    wish: Cell<Option<f64>>,
    pub writes: Cell<bool>,
    pub chooses: Cell<bool>,
}
impl Default for Writer {
    fn default() -> Self {
        Self { edit: RefCell::default(), laid: RefCell::default(), wish: Cell::default(), writes: Cell::new(true), chooses: Cell::new(true) }
    }
}
/// What a key or a menu wants done.
#[derive(Clone, Copy)]
pub enum Do {
    Go(Go, bool),
    /// The begin or the end of the line as it is seen.
    Line(bool, bool),
    /// So many lines down, or up.
    Down(isize, bool),
    Remove(Go),
    ToLineEnd,
    All,
    Word,
    Copy,
    Cut,
    Paste,
    Undo,
    Redo,
    /// New lines and the like, which fields take otherwise.
    Enter,
    Tab,
    BackTab,
    Escape,
    Top,
}

macro_rules! commands {
    ($($does:ident $name:literal $what:expr;)*) => {
        $(extern "C" fn $does(object: Id, _: Sel, _: Id) {
            work(object, $what);
        })*
        /// What texts know, wherever they are.
        pub const COMMANDS: &[Does] = does! { $($name $does;)* };
    };
}
commands! {
    left "moveLeft:" Do::Go(Go::Back, false); right "moveRight:" Do::Go(Go::On, false); back "moveBackward:" Do::Go(Go::Back, false); on "moveForward:" Do::Go(Go::On, false);
    left_too "moveLeftAndModifySelection:" Do::Go(Go::Back, true); right_too "moveRightAndModifySelection:" Do::Go(Go::On, true); back_too "moveBackwardAndModifySelection:" Do::Go(Go::Back, true);
    on_too "moveForwardAndModifySelection:" Do::Go(Go::On, true); word_left "moveWordLeft:" Do::Go(Go::WordBack, false); word_right "moveWordRight:" Do::Go(Go::WordOn, false);
    word_back "moveWordBackward:" Do::Go(Go::WordBack, false); word_on "moveWordForward:" Do::Go(Go::WordOn, false); word_left_too "moveWordLeftAndModifySelection:" Do::Go(Go::WordBack, true);
    word_right_too "moveWordRightAndModifySelection:" Do::Go(Go::WordOn, true); line_begin "moveToBeginningOfLine:" Do::Line(false, false); line_end "moveToEndOfLine:" Do::Line(true, false);
    begin_too "moveToBeginningOfLineAndModifySelection:" Do::Line(false, true); end_too "moveToEndOfLineAndModifySelection:" Do::Line(true, true); line_left "moveToLeftEndOfLine:" Do::Line(false, false);
    line_right "moveToRightEndOfLine:" Do::Line(true, false); paragraph_begin "moveToBeginningOfParagraph:" Do::Go(Go::Begin, false); paragraph_end "moveToEndOfParagraph:" Do::Go(Go::End, false);
    first "moveToBeginningOfDocument:" Do::Go(Go::First, false); last "moveToEndOfDocument:" Do::Go(Go::Last, false); first_too "moveToBeginningOfDocumentAndModifySelection:" Do::Go(Go::First, true);
    last_too "moveToEndOfDocumentAndModifySelection:" Do::Go(Go::Last, true); up "moveUp:" Do::Down(-1, false); down "moveDown:" Do::Down(1, false); up_too "moveUpAndModifySelection:" Do::Down(-1, true);
    down_too "moveDownAndModifySelection:" Do::Down(1, true); page_up "pageUp:" Do::Down(-1000, false); page_down "pageDown:" Do::Down(1000, false); page_up_too "pageUpAndModifySelection:" Do::Down(-1000, true);
    page_down_too "pageDownAndModifySelection:" Do::Down(1000, true); delete_back "deleteBackward:" Do::Remove(Go::Back); delete_on "deleteForward:" Do::Remove(Go::On);
    delete_word_back "deleteWordBackward:" Do::Remove(Go::WordBack); delete_word_on "deleteWordForward:" Do::Remove(Go::WordOn); delete_line "deleteToBeginningOfLine:" Do::Remove(Go::Begin);
    delete_end "deleteToEndOfLine:" Do::ToLineEnd; delete_paragraph "deleteToEndOfParagraph:" Do::Remove(Go::End); delete "delete:" Do::Remove(Go::On); select_all "selectAll:" Do::All; select_word "selectWord:" Do::Word;
    copy "copy:" Do::Copy; cut "cut:" Do::Cut; paste "paste:" Do::Paste; paste_plain "pasteAsPlainText:" Do::Paste; undo "undo:" Do::Undo; redo "redo:" Do::Redo; enter "insertNewline:" Do::Enter;
    enter_plain "insertLineBreak:" Do::Enter; enter_anyway "insertNewlineIgnoringFieldEditor:" Do::Enter; tab "insertTab:" Do::Tab; back_tab "insertBacktab:" Do::BackTab; escape "cancelOperation:" Do::Escape;
    to_top "scrollToBeginningOfDocument:" Do::Top;
}

/// Which message a key stands for.
fn command_of(it: &event::Event) -> Option<&'static str> {
    let flags = it.flags.get();
    let shift = flags & event::SHIFT != 0;
    let word = flags & (event::OPTION | event::COMMAND) != 0;
    let whole = flags & event::COMMAND != 0;
    Some(match (it.plain_char()?, word, shift) {
        ('\u{f702}', false, false) => "moveLeft:",
        ('\u{f702}', false, true) => "moveLeftAndModifySelection:",
        ('\u{f702}', true, false) => "moveWordLeft:",
        ('\u{f702}', true, true) => "moveWordLeftAndModifySelection:",
        ('\u{f703}', false, false) => "moveRight:",
        ('\u{f703}', false, true) => "moveRightAndModifySelection:",
        ('\u{f703}', true, false) => "moveWordRight:",
        ('\u{f703}', true, true) => "moveWordRightAndModifySelection:",
        ('\u{f700}', _, false) => "moveUp:",
        ('\u{f700}', _, true) => "moveUpAndModifySelection:",
        ('\u{f701}', _, false) => "moveDown:",
        ('\u{f701}', _, true) => "moveDownAndModifySelection:",
        ('\u{f729}', _, false) if whole => "moveToBeginningOfDocument:",
        ('\u{f729}', _, true) if whole => "moveToBeginningOfDocumentAndModifySelection:",
        ('\u{f72b}', _, false) if whole => "moveToEndOfDocument:",
        ('\u{f72b}', _, true) if whole => "moveToEndOfDocumentAndModifySelection:",
        ('\u{f729}', _, false) => "moveToBeginningOfLine:",
        ('\u{f729}', _, true) => "moveToBeginningOfLineAndModifySelection:",
        ('\u{f72b}', _, false) => "moveToEndOfLine:",
        ('\u{f72b}', _, true) => "moveToEndOfLineAndModifySelection:",
        ('\u{f72c}', _, false) => "pageUp:",
        ('\u{f72c}', _, true) => "pageUpAndModifySelection:",
        ('\u{f72d}', _, false) => "pageDown:",
        ('\u{f72d}', _, true) => "pageDownAndModifySelection:",
        ('\u{7f}' | '\u{8}', false, _) => "deleteBackward:",
        ('\u{7f}' | '\u{8}', true, _) => "deleteWordBackward:",
        ('\u{f728}', false, _) => "deleteForward:",
        ('\u{f728}', true, _) => "deleteWordForward:",
        ('\r' | '\n' | '\u{3}', false, _) => "insertNewline:",
        ('\u{19}', _, _) | ('\t', false, true) => "insertBacktab:",
        ('\t', false, false) => "insertTab:",
        ('\u{1b}', _, _) => "cancelOperation:",
        _ => return None,
    })
}
/// Turn keys into messages and text: `interpretKeyEvents:`.
pub extern "C" fn interpret(object: Id, _: Sel, all: Id) {
    for one in list::items(all) {
        let it = event::event(one);
        if let Some(name) = command_of(it) {
            send!(object, "doCommandBySelector:", objc::name(name.as_bytes()); ());
        } else if it.flags.get() & (event::COMMAND | event::CONTROL) == 0 {
            let written = it.text.get();
            // Keys without a letter are nobody's text.
            if text::units(written).first().is_some_and(|&unit| unit >= 32 && !(0xf700..0xf900).contains(&unit)) {
                send!(object, "insertText:", written; ());
            }
        }
    }
}
/// A key that something written in gets.
pub extern "C" fn key_down(object: Id, _: Sel, event: Id) {
    let it = event::event(event);
    let known = command_of(it).is_some();
    if !known && it.flags.get() & event::COMMAND != 0 {
        let what = match it.plain_char().map(|ch| ch.to_ascii_lowercase()) {
            Some('c') => Do::Copy,
            Some('x') => Do::Cut,
            Some('v') => Do::Paste,
            Some('a') => Do::All,
            Some('z') if it.flags.get() & event::SHIFT != 0 => Do::Redo,
            Some('z') => Do::Undo,
            Some('y') => Do::Redo,
            _ => return send!(send!(object, "nextResponder"), "keyDown:", event; ()),
        };
        work(object, what);
        return;
    }
    if !writer(object).writes.get() && !writer(object).chooses.get() {
        return send!(send!(object, "nextResponder"), "keyDown:", event; ());
    }
    send!(object, "interpretKeyEvents:", list::make(&[event]); ());
}

fn is_field(object: Id) -> bool {
    objc::is_kind(object, objc::class("NSTextField"))
}
pub fn writer(object: Id) -> &'static Writer {
    if is_field(object) { field::writer(object) } else { &kept::<Text>(object).writer }
}
/// Where the text begins, from the view's upper left corner, and how wide its
/// lines may be.
fn room(object: Id) -> (Point, f64) {
    if is_field(object) { field::room(object) } else { text_room(object) }
}
/// Its text in lines.
pub fn laid(object: Id) -> Rc<Laid> {
    let (it, width) = (writer(object), room(object).1);
    if let Some((wide, laid)) = &*it.laid.borrow()
        && *wide == width
    {
        return laid.clone();
    }
    let new = Rc::new(if is_field(object) { field::lay(object, width) } else { letters::lay_styled(kept::<Text>(object).storage(), width) });
    *it.laid.borrow_mut() = Some((width, new.clone()));
    new
}
/// The text or its looks are others.
pub fn relay(object: Id) {
    *writer(object).laid.borrow_mut() = None;
}

/// Do what a key, a menu or a program wants: whether something was done.
pub fn work(object: Id, what: Do) -> bool {
    let it = writer(object);
    let (may, before) = (it.writes.get(), it.edit.borrow().chosen());
    let chooses = |edit: &mut Edit, to: usize, keep: bool| edit.go_to(to, keep);
    let mut wish = None;
    let mut done = true;
    match what {
        Do::Go(go, keep) => it.edit.borrow_mut().go(go, keep),
        Do::Line(end, keep) => {
            let laid = laid(object);
            let at = it.edit.borrow().place();
            let line = &laid.block.lines[laid.block.line_of(at)];
            chooses(&mut it.edit.borrow_mut(), if end { line.at + line.count - usize::from(line.end != 0) } else { line.at }, keep);
        }
        Do::Down(by, keep) => {
            let laid = laid(object);
            let at = it.edit.borrow().place();
            let by = if by.unsigned_abs() == 1000 { by.signum() * page(object) } else { by };
            let line = laid.block.line_of(at);
            let x = it.wish.get().unwrap_or_else(|| laid.place(at).at.x);
            let to = line as isize + by;
            let to = if to < 0 {
                0
            } else if to as usize >= laid.block.lines.len() {
                laid.count
            } else {
                laid.near(x, laid.block.lines[to as usize].top + 1.)
            };
            chooses(&mut it.edit.borrow_mut(), to, keep);
            wish = Some(x);
        }
        Do::Top => chooses(&mut it.edit.borrow_mut(), 0, false),
        Do::All => {
            let count = it.edit.borrow().text().len();
            it.edit.borrow_mut().choose(0, count);
        }
        Do::Word => {
            let word = it.edit.borrow().word(before.start);
            it.edit.borrow_mut().choose(word.start, word.end);
        }
        Do::Copy | Do::Cut => {
            let text = String::from_utf16_lossy(&it.edit.borrow().text()[before.clone()]);
            if text.is_empty() || is_field(object) && field::is_secret(object) {
                return false;
            }
            desk::copy(&text);
            if matches!(what, Do::Cut) {
                return write(object, before, &[], false);
            }
        }
        Do::Paste => {
            let Some(text) = desk::paste() else { return false };
            let text: Vec<u16> = if is_field(object) {
                // One line is all there is.
                text.encode_utf16().map(|unit| if matches!(unit, 10 | 13) { 32 } else { unit }).collect()
            } else {
                text.encode_utf16().filter(|&unit| unit != 13).collect()
            };
            return write(object, before, &text, false);
        }
        Do::Remove(go) => {
            if !may {
                return false;
            }
            let range = if before.is_empty() {
                let edit = it.edit.borrow();
                let to = edit.way(before.start, go);
                to.min(before.start)..to.max(before.start)
            } else {
                before
            };
            return !range.is_empty() && write(object, range, &[], true);
        }
        Do::ToLineEnd => {
            let laid = laid(object);
            let line = &laid.block.lines[laid.block.line_of(before.start)];
            let end = line.at + line.count - usize::from(line.end != 0);
            // At the end of a line the next comes to it.
            let end = if end == before.start { (end + 1).min(laid.count) } else { end };
            return end > before.start && write(object, before.start..end, &[], false);
        }
        Do::Undo | Do::Redo => {
            if !may {
                return false;
            }
            let undoer = undoer(object);
            if !undoer.is_null() {
                let back = matches!(what, Do::Undo);
                done = if back { send!(undoer, "canUndo"; bool) } else { send!(undoer, "canRedo"; bool) };
                match (done, back) {
                    (true, true) => send!(undoer, "undo"; ()),
                    (true, false) => send!(undoer, "redo"; ()),
                    _ => {}
                }
                return done;
            }
            done = if matches!(what, Do::Undo) { it.edit.borrow_mut().undo() } else { it.edit.borrow_mut().redo() };
            if done {
                wrote(object);
            }
        }
        Do::Enter | Do::Tab | Do::BackTab | Do::Escape => {
            if is_field(object) {
                return field::leave(object, what);
            }
            match what {
                Do::Enter => return write(object, before, &[10], true),
                Do::Tab if !kept::<Text>(object).as_field.get() => return write(object, before, &[9], true),
                Do::Tab => send!(view(object).window.get(), "selectNextKeyView:", object; ()),
                Do::BackTab => send!(view(object).window.get(), "selectPreviousKeyView:", object; ()),
                _ => {}
            }
        }
    }
    it.wish.set(wish);
    moved(object);
    done
}
/// How many lines are seen at once.
fn page(object: Id) -> isize {
    let laid = laid(object);
    let seen = view::visible(object, core::ptr::null()).size.height;
    let line = laid.block.lines.first().map_or(16., |line| line.height());
    ((seen / line.max(1.)) as isize - 1).max(1)
}
/// Put another text in the place of a part, if it may be.
pub fn write(object: Id, range: core::ops::Range<usize>, new: &[u16], typed: bool) -> bool {
    let it = writer(object);
    if !it.writes.get() || !may_write(object, &range, new) {
        return false;
    }
    let made = it.edit.borrow().made();
    it.edit.borrow_mut().change(range, new, typed);
    if it.edit.borrow().made() != made {
        note_change(object);
    }
    it.wish.set(None);
    wrote(object);
    moved(object);
    true
}
/// Whom the way back of this text is kept by; null if it is by the text itself.
fn undoer(object: Id) -> Id {
    if is_field(object) || !kept::<Text>(object).undoes.get() { null_mut() } else { send!(object, "undoManager") }
}
fn note_change(object: Id) {
    let undoer = undoer(object);
    if undoer.is_null() {
        return;
    }
    let own = kept::<Text>(object);
    let known = own.undoer.get();
    if known != undoer {
        if !known.is_null() {
            send!(known, "removeAllActionsWithTarget:", object; ());
        }
        own.undoer.set(undoer);
    }
    send!(undoer, "registerUndoWithTarget:selector:object:", object, sel!("wolfWay:"), null_mut::<u8>(); ());
}
/// Told by who keeps the way back: one step back, or on again.
extern "C" fn way(object: Id, _: Sel, _: Id) {
    let undoer = kept::<Text>(object).undoer.get();
    let back = send!(undoer, "isUndoing"; bool);
    let done = if back { writer(object).edit.borrow_mut().undo() } else { writer(object).edit.borrow_mut().redo() };
    if done {
        note_change(object);
        wrote(object);
        moved(object);
    }
}
extern "C" fn undo_manager(object: Id, _: Sel) -> Id {
    let who = kept::<Text>(object).delegate.get();
    if objc::responds(who, sel!("undoManagerForTextView:")) {
        let its = send!(who, "undoManagerForTextView:", object);
        if !its.is_null() {
            return its;
        }
    }
    let window = view(object).window.get();
    if window.is_null() { window } else { send!(window, "undoManager") }
}
extern "C" fn part(object: Id, _: Sel) {
    writer(object).edit.borrow_mut().part();
}
fn may_write(object: Id, range: &core::ops::Range<usize>, new: &[u16]) -> bool {
    if is_field(object) {
        return true;
    }
    let who = kept::<Text>(object).delegate.get();
    let ask = sel!("textView:shouldChangeTextInRange:replacementString:");
    let range = Range { at: range.start, count: range.len() };
    who.is_null() || !objc::responds(who, ask) || send!(who, "textView:shouldChangeTextInRange:replacementString:", object, range, text::from_units(new.to_vec()); bool)
}
/// The person changed the text.
fn wrote(object: Id) {
    relay(object);
    if is_field(object) {
        field::wrote(object);
    } else {
        store(object);
        send!(object, "didChangeText"; ());
    }
}
/// Where the person is, or what is chosen, is another.
fn moved(object: Id) {
    redraw(object);
    let laid = laid(object);
    let at = writer(object).edit.borrow().place();
    if is_field(object) {
        field::seen(object, laid.place(at).at.x);
    } else {
        let (from, _) = text_room(object);
        let r = laid.place(at).moved(from.x, from.y);
        send!(object, "scrollRectToVisible:", Rect::new(r.at.x - 2., r.at.y, 4., r.size.height); bool);
        app::say_to(kept::<Text>(object).delegate.get(), "textViewDidChangeSelection:", "NSTextViewDidChangeSelectionNotification", object);
    }
}

/// The mouse chooses in a text.
pub extern "C" fn pressed(object: Id, _: Sel, event: Id) {
    let it = writer(object);
    if !it.chooses.get() && !it.writes.get() {
        return send!(send!(object, "nextResponder"), "mouseDown:", event; ());
    }
    let its = event::event(event);
    let near = |event: Id| {
        let (from, at) = (room(object).0, view::place_of(object, event));
        laid(object).near(at.x - from.x, at.y - from.y)
    };
    let at = near(event);
    // Two clicks choose words, three all of a paragraph.
    let part = |at: usize| {
        let edit = it.edit.borrow();
        match its.clicks.get() {
            2 => edit.word(at),
            3.. => edit.paragraph(at),
            _ => at..at,
        }
    };
    let begin = part(at);
    if its.flags.get() & event::SHIFT != 0 {
        it.edit.borrow_mut().go_to(at, true);
    } else {
        it.edit.borrow_mut().choose(begin.start, begin.end);
    }
    let from = if its.flags.get() & event::SHIFT != 0 { let chosen = it.edit.borrow().chosen(); if chosen.start == at { chosen.end } else { chosen.start } } else { begin.start };
    let begin = if its.flags.get() & event::SHIFT != 0 { from..from } else { begin };
    it.wish.set(None);
    moved(object);
    app::follow(|event| {
        if event::event(event).kind.get() == event::DRAGGED {
            let now = part(near(event));
            if now.start < begin.start {
                it.edit.borrow_mut().choose(begin.end, now.start);
            } else {
                it.edit.borrow_mut().choose(begin.start, now.end.max(begin.end));
            }
            moved(object);
        }
        true
    });
}
/// What the other button shows: what can be done with the text.
pub extern "C" fn menu_for(object: Id, _: Sel, _: Id) -> Id {
    let own = send!(object, "menu");
    if !own.is_null() {
        return own;
    }
    let new = menu::new_menu("");
    send!(new, "setAutoenablesItems:", false; ());
    let it = writer(object);
    let (chosen, may) = (!it.edit.borrow().chosen().is_empty(), it.writes.get());
    let open = !(is_field(object) && field::is_secret(object));
    for (title, action, good) in [("Cut", sel!("cut:"), chosen && may && open), ("Copy", sel!("copy:"), chosen && open), ("Paste", sel!("paste:"), may && desk::has_text()), ("Select All", sel!("selectAll:"), true)] {
        let one = menu::new_item(text::make(title), action, object);
        send!(one, "setEnabled:", good; ());
        send!(new, "addItem:", one; ());
    }
    new
}
/// Draw a text, what is chosen in it, and where the person is.
pub fn draw_text(object: Id, from: Point, usual: Colour) {
    let Some((context, flipped)) = draw::current() else { return };
    let (laid, it) = (laid(object), writer(object));
    let (chosen, place) = {
        let edit = it.edit.borrow();
        (edit.chosen(), edit.place())
    };
    let keys = window::has_keys(object);
    if !chosen.is_empty() && (keys || !is_field(object)) {
        let behind = Colour::of(if keys { look::CHOSEN } else { 0xdcdfe5 });
        for r in laid.areas(Range { at: chosen.start, count: chosen.len() }) {
            colour::fill(&colour::rect(r.moved(from.x, from.y)), behind);
        }
    }
    laid.draw(context, from, flipped, usual);
    if keys && it.writes.get() && chosen.is_empty() {
        let r = laid.place(place).moved(from.x, from.y);
        colour::fill(&colour::rect(Rect::new(libm::round(r.at.x) - 0.5, r.at.y, 1.5, r.size.height)), usual);
    }
}

// Text views.

#[derive(Default)]
struct Text {
    writer: Writer,
    storage: Held,
    container: Held,
    manager: Held,
    delegate: Known,
    clear: Cell<bool>,
    behind: Held,
    font: Held,
    ink: Held,
    look: Held,
    edges: Cell<Size>,
    least: Cell<Size>,
    most: Cell<Size>,
    grows: Cell<[bool; 2]>,
    rich: Cell<bool>,
    as_field: Cell<bool>,
    align: Cell<usize>,
    undoes: Cell<bool>,
    /// Who keeps the way back.
    undoer: Held,
    /// The text is being changed by the view itself.
    busy: Cell<bool>,
}
keeps!(Text);
/// Those that show a text.
#[derive(Default)]
struct Storage {
    views: RefCell<Vec<usize>>,
    managers: RefCell<Vec<Held>>,
    depth: Cell<usize>,
    delegate: Known,
    /// What was changed since its views were told last: looks (1) or letters (2), where, and
    /// how much longer it is.
    edits: Cell<(usize, Range, isize)>,
}
keeps!(Storage);
#[derive(Default)]
struct Container {
    size: Cell<Size>,
    padding: Cell<Option<f64>>,
    tracks: Cell<[bool; 2]>,
    view: Known,
    manager: Known,
}
keeps!(Container);
#[derive(Default)]
struct Manager {
    storage: Known,
    containers: RefCell<Vec<Held>>,
}
keeps!(Manager);

pub const CLASSES: &[Own] = &[
    Own { name: "NSText", parent: "NSView", keeps: keeping::<Text>(), does: does! {
        "initWithFrame:" init; "isFlipped" view::yes; "string" string; "setString:" set_string; "textStorage" storage; "isEditable" writes; "setEditable:" set_writes; "isSelectable" chooses; "setSelectable:" set_chooses;
        "isRichText" rich; "setRichText:" set_rich; "font" font; "setFont:" set_font; "setFont:range:" set_font_in; "textColor" ink; "setTextColor:" set_ink; "setTextColor:range:" set_ink_in; "backgroundColor" behind;
        "setBackgroundColor:" set_behind; "drawsBackground" draws_behind; "setDrawsBackground:" set_draws_behind; "selectedRange" chosen; "setSelectedRange:" choose; "selectedRanges" all_chosen; "setSelectedRanges:" choose_first;
        "delegate" delegate; "setDelegate:" set_delegate; "acceptsFirstResponder" can_write; "becomeFirstResponder" begin; "resignFirstResponder" finish; "keyDown:" key_down; "mouseDown:" pressed; "menuForEvent:" menu_for;
        "draggingEntered:" drop_over; "draggingUpdated:" drop_over; "draggingExited:" drop_off; "performDragOperation:" drop_here;
        "drawRect:" draw_all; "insertText:" insert; "insertText:replacementRange:" insert_in; "replaceCharactersInRange:withString:" replace; "alignment" align; "setAlignment:" set_align; "isFieldEditor" as_field;
        "setFieldEditor:" set_as_field; "minSize" least; "setMinSize:" set_least; "maxSize" most; "setMaxSize:" set_most; "isVerticallyResizable" grows_down; "setVerticallyResizable:" set_grows_down;
        "isHorizontallyResizable" grows_right; "setHorizontallyResizable:" set_grows_right; "sizeToFit" fit; "scrollRangeToVisible:" show_range; "setFrameSize:" set_size; "viewDidMoveToWindow" placed; "viewDidMoveToSuperview" placed;
        "isRulerVisible" view::no; "importsGraphics" view::no; "setImportsGraphics:" ignored; "setUsesFontPanel:" ignored; "usesFontPanel" view::no; "doCommandBySelector:" command; "validateMenuItem:" may_do; "selectText:" select;
        "copyFont:" view::say_no; "dealloc" end;
    }, class_does: &[] },
    Own { name: "NSTextView", parent: "NSText", keeps: None, does: does! {
        "initWithFrame:textContainer:" init_with; "textContainer" container; "layoutManager" manager; "textContainerInset" edges; "setTextContainerInset:" set_edges; "didChangeText" did_change; "typingAttributes" look;
        "setTypingAttributes:" set_look; "defaultParagraphStyle" found::none; "setDefaultParagraphStyle:" view::say_no; "allowsUndo" undoes; "setAllowsUndo:" set_undoes; "shouldChangeTextInRange:replacementString:" may_change;
        "insertionPointColor" ink; "setInsertionPointColor:" view::say_no; "setSelectedTextAttributes:" view::say_no; "setLinkTextAttributes:" view::say_no; "setMarkedTextAttributes:" view::say_no; "setAllowsDocumentBackgroundColorChange:" ignored;
        "setAllowsImageEditing:" ignored; "setAutomaticDashSubstitutionEnabled:" ignored; "setAutomaticDataDetectionEnabled:" ignored; "setAutomaticLinkDetectionEnabled:" ignored; "setAutomaticQuoteSubstitutionEnabled:" ignored;
        "setAutomaticSpellingCorrectionEnabled:" ignored; "setAutomaticTextReplacementEnabled:" ignored; "setAutomaticTextCompletionEnabled:" ignored; "setContinuousSpellCheckingEnabled:" ignored; "setGrammarCheckingEnabled:" ignored;
        "setSmartInsertDeleteEnabled:" ignored; "setDisplaysLinkToolTips:" ignored; "setIncrementalSearchingEnabled:" ignored; "setUsesFindBar:" ignored; "setUsesFindPanel:" ignored; "setUsesInspectorBar:" ignored; "setUsesRuler:" ignored;
        "setRulerVisible:" ignored; "setAcceptsGlyphInfo:" ignored; "setEnabledTextCheckingTypes:" set_count; "setSelectionGranularity:" set_count; "setBaseWritingDirection:" set_count; "textContainerOrigin" origin;
        "setSelectedRange:affinity:stillSelecting:" choose_so; "setNeedsDisplayInRect:avoidAdditionalLayout:" needs; "breakUndoCoalescing" part; "performFindPanelAction:" find_action; "performTextFinderAction:" find_action; "centerSelectionInVisibleArea:" show_chosen; "wolfWay:" way; "setLayoutOrientation:" set_count; "characterIndexForInsertionAtPoint:" at_point;
        "setAutomaticallyAdjustsFontSize:" ignored; "undoManager" undo_manager;
    }, class_does: does! { "fieldEditor" found::none; "scrollableTextView" new_scrolled; } },
    Own { name: "NSTextStorage", parent: "NSMutableAttributedString", keeps: keeping::<Storage>(), does: does! {
        "addLayoutManager:" add_manager; "removeLayoutManager:" remove_manager; "layoutManagers" managers; "delegate" storage_delegate; "setDelegate:" storage_set_delegate; "beginEditing" storage_begin; "endEditing" storage_end;
        "edited:range:changeInLength:" storage_edited; "processEditing" storage_process; "editedMask" storage_mask; "editedRange" storage_range; "changeInLength" storage_longer; "font" storage_font; "setFont:" storage_set_font; "setForegroundColor:" storage_set_ink;
    }, class_does: &[] },
    Own { name: "NSTextContainer", parent: "NSObject", keeps: keeping::<Container>(), does: does! {
        "initWithContainerSize:" container_init; "initWithSize:" container_init; "containerSize" container_size; "setContainerSize:" container_set_size; "size" container_size; "setSize:" container_set_size;
        "widthTracksTextView" tracks::<0>; "setWidthTracksTextView:" set_tracks::<0>; "heightTracksTextView" tracks::<1>; "setHeightTracksTextView:" set_tracks::<1>; "lineFragmentPadding" padding;
        "setLineFragmentPadding:" set_padding; "textView" container_view; "layoutManager" container_manager; "setMaximumNumberOfLines:" set_count; "setLineBreakMode:" set_count;
    }, class_does: &[] },
    Own { name: "NSLayoutManager", parent: "NSObject", keeps: keeping::<Manager>(), does: does! {
        "textStorage" manager_storage; "addTextContainer:" manager_add; "textContainers" manager_all; "ensureLayoutForTextContainer:" view::say_no; "usedRectForTextContainer:" used; "glyphRangeForTextContainer:" all_letters;
        "numberOfGlyphs" letter_count; "glyphAtIndex:" glyph_at; "glyphAtIndex:isValidIndex:" glyph_at_if; "isValidGlyphIndex:" is_glyph; "getGlyphs:range:" glyphs_in; "characterIndexForGlyphAtIndex:" same_index;
        "glyphIndexForCharacterAtIndex:" same_index; "lineFragmentRectForGlyphAtIndex:effectiveRange:" line_box::<false>; "lineFragmentUsedRectForGlyphAtIndex:effectiveRange:" line_box::<true>; "locationForGlyphAtIndex:" glyph_place;
        "drawGlyphsForGlyphRange:atPoint:" draw_letters; "drawBackgroundForGlyphRange:atPoint:" draw_no; "setAllowsNonContiguousLayout:" ignored; "allowsNonContiguousLayout" view::no;
        "setUsesFontLeading:" ignored; "usesFontLeading" view::yes; "boundingRectForGlyphRange:inTextContainer:" range_box; "characterRangeForGlyphRange:actualGlyphRange:" same_range; "glyphRangeForCharacterRange:actualCharacterRange:" same_range;
        "defaultLineHeightForFont:" line_height; "characterIndexForPoint:inTextContainer:fractionOfDistanceBetweenInsertionPoints:" point_index; "setBackgroundLayoutEnabled:" ignored; "setTypesetterBehavior:" set_count;
        "setDefaultAttachmentScaling:" set_count; "setShowsInvisibleCharacters:" ignored; "invalidateDisplayForCharacterRange:" invalidate;
    }, class_does: &[] },
];

extern "C" fn ignored(_: Id, _: Sel, _: bool) {}
extern "C" fn set_count(_: Id, _: Sel, _: usize) {}

impl Text {
    fn storage(&self) -> Id {
        self.storage.get()
    }
}
fn it(object: Id) -> &'static Text {
    kept::<Text>(object)
}
extern "C" fn init(object: Id, name: Sel, r: Rect) -> Id {
    let new = objc::new("NSTextContainer");
    kept::<Container>(new).tracks.set([true, false]);
    let object = init_with(object, name, r, new);
    objc::release(new);
    object
}
extern "C" fn init_with(object: Id, name: Sel, r: Rect, container: Id) -> Id {
    let object = view::init_frame(object, name, r);
    let own = it(object);
    let known = kept::<Container>(container).manager.get();
    // A program that made all the parts has its own text.
    let (storage, manager) = if known.is_null() || kept::<Manager>(known).storage.get().is_null() {
        let (storage, manager) = (objc::new("NSTextStorage"), objc::new("NSLayoutManager"));
        add_manager(storage, name, manager);
        manager_add(manager, name, container);
        (storage, manager)
    } else {
        (objc::retain(kept::<Manager>(known).storage.get()), objc::retain(known))
    };
    own.storage.set(storage);
    own.manager.set(manager);
    objc::release(storage);
    objc::release(manager);
    own.container.set(container);
    kept::<Container>(container).view.set(object);
    kept::<Storage>(storage).views.borrow_mut().push(object as usize);
    own.grows.set([false, true]);
    own.rich.set(true);
    own.least.set(Size { width: 0., height: r.size.height });
    own.most.set(Size { width: 1e7, height: 1e7 });
    own.align.set(4);
    own.writer.edit.borrow_mut().set(styled::units(storage));
    view::view(object).takes.set(crate::found::list::make(&[text::make(app::PLAIN), text::make(drag::FILES)]));
    object
}
/// Where in the text a drag is (ADR-0585): there its text would go.
fn drop_at(object: Id, info: Id) -> usize {
    let at = view::from_window(object).of(send!(info, "draggingLocation"; Point));
    let from = room(object).0;
    laid(object).near(at.x - from.x, at.y - from.y)
}
extern "C" fn drop_over(object: Id, _: Sel, info: Id) -> usize {
    let it = writer(object);
    if !it.writes.get() {
        return 0;
    }
    let at = drop_at(object, info);
    if it.edit.borrow().chosen() != (at..at) {
        it.edit.borrow_mut().choose(at, at);
        moved(object);
    }
    // A copy.
    send!(info, "draggingSourceOperationMask"; usize) & 1
}
extern "C" fn drop_off(_: Id, _: Sel, _: Id) {}
extern "C" fn drop_here(object: Id, _: Sel, info: Id) -> bool {
    let files = drag::paths(info);
    let new = if files.is_empty() {
        send!(send!(info, "draggingPasteboard"), "stringForType:", text::make(app::PLAIN))
    } else {
        text::make(&files.into_iter().map(text::shown).collect::<Vec<_>>().join("\n"))
    };
    if new.is_null() || !writer(object).writes.get() {
        return false;
    }
    let at = drop_at(object, info);
    write(object, at..at, &units_of(new), true)
}
extern "C" fn end(object: Id, name: Sel) {
    let own = it(object);
    if !own.undoer.get().is_null() {
        send!(own.undoer.get(), "removeAllActionsWithTarget:", object; ());
    }
    if !own.storage().is_null() {
        kept::<Storage>(own.storage()).views.borrow_mut().retain(|&one| one != object as usize);
    }
    if !own.container.get().is_null() {
        kept::<Container>(own.container.get()).view.set(null_mut());
    }
    objc::plain_dealloc(object, name);
}
extern "C" fn new_scrolled(_: Id, _: Sel) -> Id {
    let all = objc::autorelease(objc::new("NSScrollView"));
    let new = objc::autorelease(objc::new("NSTextView"));
    send!(all, "setHasVerticalScroller:", true; ());
    send!(all, "setDocumentView:", new; ());
    all
}
fn text_room(object: Id) -> (Point, f64) {
    let own = it(object);
    let container = kept::<Container>(own.container.get());
    let (edges, pad) = (own.edges.get(), container.padding.get().unwrap_or(5.));
    let wide = if container.tracks.get()[0] { view::size(object).width - 2. * edges.width } else { container.size.get().width };
    let wide = if wide <= 0. || wide > 1e6 { if container.tracks.get()[0] { 1. } else { 1e7 } } else { wide };
    (Point { x: edges.width + pad, y: edges.height }, (wide - 2. * pad).max(1.))
}
extern "C" fn origin(object: Id, _: Sel) -> Point {
    let edges = it(object).edges.get();
    Point { x: edges.width, y: edges.height }
}
/// How the next text that is written looks.
extern "C" fn look(object: Id, _: Sel) -> Id {
    let own = it(object);
    if !own.look.get().is_null() {
        return own.look.get();
    }
    let (units, parts) = styled::parts(own.storage());
    let at = own.writer.edit.borrow().chosen().start;
    if !units.is_empty() && own.rich.get() {
        // As what is before it.
        let mut end = 0;
        for (count, looks) in parts {
            end += count;
            if at.max(1) <= end {
                return looks;
            }
        }
    }
    let align = own.align.get();
    letters::looks(font(object, core::ptr::null()), own.ink.get(), if align == 4 { null_mut() } else { letters::paragraph(align, 0) })
}
extern "C" fn set_look(object: Id, _: Sel, looks: Id) {
    it(object).look.set_copy(looks);
}
/// Bring what the person changed into the storage: all between what is the same.
fn store(object: Id) {
    let own = it(object);
    let new = own.writer.edit.borrow().text().to_vec();
    let old = styled::units(own.storage());
    let same = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let end = old[same..].iter().rev().zip(new[same..].iter().rev()).take_while(|(a, b)| a == b).count();
    let range = Range { at: same, count: old.len() - same - end };
    let middle = styled::make(new[same..new.len() - end].to_vec(), look(object, core::ptr::null()));
    own.busy.set(true);
    send!(own.storage(), "replaceCharactersInRange:withAttributedString:", range, middle; ());
    own.busy.set(false);
    fit(object, core::ptr::null());
}
/// A storage has another text, or its looks are others.
pub fn stored(storage: Id) {
    let own = kept::<Storage>(storage);
    if own.depth.get() > 0 {
        return;
    }
    for one in own.views.borrow().clone() {
        let object = one as Id;
        relay(object);
        let own = it(object);
        if !own.busy.get() {
            let new = styled::units(storage);
            if own.writer.edit.borrow().text() != new {
                let mut edit = own.writer.edit.borrow_mut();
                let (chosen, count) = (edit.chosen(), new.len());
                edit.set(new);
                edit.choose(chosen.start.min(count), chosen.end.min(count));
            }
            fit(object, core::ptr::null());
        }
        redraw(object);
    }
}
extern "C" fn string(object: Id, _: Sel) -> Id {
    text::from_units(it(object).writer.edit.borrow().text().to_vec())
}
extern "C" fn set_string(object: Id, name: Sel, new: Id) {
    let looks = look(object, name);
    let own = it(object);
    let all = Range { at: 0, count: styled::units(own.storage()).len() };
    send!(own.storage(), "replaceCharactersInRange:withAttributedString:", all, styled::make(text::units(new), looks); ());
}
extern "C" fn storage(object: Id, _: Sel) -> Id {
    it(object).storage()
}
extern "C" fn container(object: Id, _: Sel) -> Id {
    it(object).container.get()
}
extern "C" fn manager(object: Id, _: Sel) -> Id {
    it(object).manager.get()
}
extern "C" fn writes(object: Id, _: Sel) -> bool {
    writer(object).writes.get()
}
extern "C" fn set_writes(object: Id, _: Sel, is: bool) {
    writer(object).writes.set(is);
    if is {
        writer(object).chooses.set(true);
    }
    redraw(object);
}
extern "C" fn chooses(object: Id, _: Sel) -> bool {
    writer(object).chooses.get()
}
extern "C" fn set_chooses(object: Id, _: Sel, is: bool) {
    writer(object).chooses.set(is);
    if !is {
        writer(object).writes.set(false);
    }
}
extern "C" fn can_write(object: Id, _: Sel) -> bool {
    writer(object).writes.get() || writer(object).chooses.get()
}
macro_rules! of_text {
    ($($get:ident $set:ident $field:ident $kind:ty;)*) => {$(
        extern "C" fn $get(object: Id, _: Sel) -> $kind {
            it(object).$field.get()
        }
        extern "C" fn $set(object: Id, _: Sel, value: $kind) {
            it(object).$field.set(value);
            relay(object);
            redraw(object);
        }
    )*};
}
of_text! {
    rich set_rich rich bool;
    as_field set_as_field as_field bool;
    least set_least least Size;
    most set_most most Size;
    edges set_edges edges Size;
    undoes set_undoes undoes bool;
    align set_align_only align usize;
}
extern "C" fn delegate(object: Id, _: Sel) -> Id {
    it(object).delegate.get()
}
extern "C" fn set_delegate(object: Id, _: Sel, who: Id) {
    it(object).delegate.set(who);
}
extern "C" fn font(object: Id, _: Sel) -> Id {
    let own = it(object).font.get();
    if own.is_null() { control::font(13., false) } else { own }
}
fn look_all(object: Id, key: &str, value: Id) {
    let storage = it(object).storage();
    look_in(object, key, value, Range { at: 0, count: styled::units(storage).len() });
}
fn look_in(object: Id, key: &str, value: Id, range: Range) {
    if value.is_null() {
        send!(it(object).storage(), "removeAttribute:range:", text::make(key), range; ());
    } else {
        send!(it(object).storage(), "addAttribute:value:range:", text::make(key), value, range; ());
    }
}
extern "C" fn set_font(object: Id, _: Sel, new: Id) {
    it(object).font.set(new);
    look_all(object, "NSFont", font(object, core::ptr::null()));
}
extern "C" fn set_font_in(object: Id, _: Sel, new: Id, range: Range) {
    look_in(object, "NSFont", new, range);
}
extern "C" fn ink(object: Id, _: Sel) -> Id {
    let own = it(object).ink.get();
    if own.is_null() { colour::of(look::TEXT) } else { own }
}
extern "C" fn set_ink(object: Id, _: Sel, new: Id) {
    it(object).ink.set(new);
    look_all(object, "NSColor", new);
}
extern "C" fn set_ink_in(object: Id, _: Sel, new: Id, range: Range) {
    look_in(object, "NSColor", new, range);
}
extern "C" fn set_align(object: Id, name: Sel, side: usize) {
    set_align_only(object, name, side);
    look_all(object, "NSParagraphStyle", letters::paragraph(side, 0));
}
extern "C" fn behind(object: Id, _: Sel) -> Id {
    let own = it(object).behind.get();
    if own.is_null() { colour::of(look::FIELD) } else { own }
}
extern "C" fn set_behind(object: Id, _: Sel, new: Id) {
    it(object).behind.set(new);
    redraw(object);
}
extern "C" fn draws_behind(object: Id, _: Sel) -> bool {
    !it(object).clear.get()
}
extern "C" fn set_draws_behind(object: Id, _: Sel, is: bool) {
    it(object).clear.set(!is);
    redraw(object);
}
pub extern "C" fn chosen(object: Id, _: Sel) -> Range {
    let chosen = writer(object).edit.borrow().chosen();
    Range { at: chosen.start, count: chosen.len() }
}
pub extern "C" fn choose(object: Id, name: Sel, range: Range) {
    let count = writer(object).edit.borrow().text().len();
    if range.at > count || range.count > count - range.at {
        found::out_of_bounds(object, name, range.end(), count);
    }
    writer(object).edit.borrow_mut().choose(range.at, range.end());
    moved(object);
}
extern "C" fn choose_so(object: Id, name: Sel, range: Range, _: usize, _: bool) {
    choose(object, name, range);
}
extern "C" fn all_chosen(object: Id, name: Sel) -> Id {
    list::make(&[send!(objc::class("NSValue").cast(), "valueWithRange:", chosen(object, name))])
}
extern "C" fn choose_first(object: Id, name: Sel, all: Id) {
    if let Some(&first) = list::items(all).first() {
        choose(object, name, send!(first, "rangeValue"; Range));
    }
}
extern "C" fn select(object: Id, _: Sel, _: Id) {
    work(object, Do::All);
}
extern "C" fn begin(object: Id, _: Sel) -> bool {
    app::say_to(it(object).delegate.get(), "textDidBeginEditing:", "NSTextDidBeginEditingNotification", object);
    redraw(object);
    true
}
extern "C" fn finish(object: Id, _: Sel) -> bool {
    app::say_to(it(object).delegate.get(), "textDidEndEditing:", "NSTextDidEndEditingNotification", object);
    redraw(object);
    true
}
extern "C" fn did_change(object: Id, _: Sel) {
    app::say_to(it(object).delegate.get(), "textDidChange:", "NSTextDidChangeNotification", object);
}
extern "C" fn may_change(object: Id, _: Sel, range: Range, new: Id) -> bool {
    writes(object, core::ptr::null()) && may_write(object, &range.all(), &text::units(new))
}
extern "C" fn command(object: Id, name: Sel, what: Sel) {
    let who = it(object).delegate.get();
    if !who.is_null() && objc::responds(who, sel!("textView:doCommandBySelector:")) && send!(who, "textView:doCommandBySelector:", object, what; bool) {
        return;
    }
    view::command(object, name, what);
}
/// What can be done with the text now, for menus.
pub extern "C" fn may_do(object: Id, _: Sel, item: Id) -> bool {
    let (it, what) = (writer(object), menu::action_of(item).0);
    let chosen = !it.edit.borrow().chosen().is_empty();
    let open = !(is_field(object) && field::is_secret(object));
    if what == sel!("copy:") {
        chosen && open
    } else if what == sel!("cut:") {
        chosen && open && it.writes.get()
    } else if what == sel!("paste:") {
        it.writes.get() && desk::has_text()
    } else if what == sel!("delete:") {
        chosen && it.writes.get()
    } else if (what == sel!("undo:") || what == sel!("redo:")) && !undoer(object).is_null() {
        found::undo::in_menu(undoer(object), item, what == sel!("undo:"))
    } else if what == sel!("undo:") {
        it.edit.borrow().may_undo()
    } else if what == sel!("redo:") {
        it.edit.borrow().may_redo()
    } else {
        true
    }
}
/// The text of an object that is one, plain or with looks.
fn units_of(new: Id) -> Vec<u16> {
    if objc::is_kind(new, objc::class("NSAttributedString")) { styled::units(new) } else { text::units(new) }
}
pub extern "C" fn insert(object: Id, _: Sel, new: Id) {
    let range = writer(object).edit.borrow().chosen();
    write(object, range, &units_of(new), true);
}
extern "C" fn insert_in(object: Id, name: Sel, new: Id, range: Range) {
    if range.at == found::NOT_FOUND {
        insert(object, name, new);
    } else {
        write(object, range.all(), &units_of(new), true);
    }
}
/// A program changes it, which nobody has to allow.
extern "C" fn replace(object: Id, _: Sel, range: Range, new: Id) {
    send!(it(object).storage(), "replaceCharactersInRange:withAttributedString:", range, styled::make(text::units(new), look(object, core::ptr::null())); ());
}
extern "C" fn grows_down(object: Id, _: Sel) -> bool {
    it(object).grows.get()[1]
}
extern "C" fn set_grows_down(object: Id, _: Sel, is: bool) {
    it(object).grows.set([it(object).grows.get()[0], is]);
}
extern "C" fn grows_right(object: Id, _: Sel) -> bool {
    it(object).grows.get()[0]
}
extern "C" fn set_grows_right(object: Id, _: Sel, is: bool) {
    it(object).grows.set([is, it(object).grows.get()[1]]);
}
/// What it is seen in is as wide as that now.
pub fn room_is(object: Id, wide: f64) {
    if !it(object).grows.get()[0] && view::size(object).width != wide {
        send!(object, "setFrameSize:", Size { width: wide, height: view::size(object).height }; ());
    }
    fit(object, core::ptr::null());
}
/// As large as its text, where it grows, and as what it is seen in at least.
pub extern "C" fn fit(object: Id, name: Sel) {
    let own = it(object);
    let (size, from) = (laid(object).size(), text_room(object).0);
    let clip = view(object).parent.get();
    let room = if !clip.is_null() && objc::is_kind(clip, objc::class("NSClipView")) { view::size(clip) } else { Size::default() };
    let (now, least, most, grows) = (view::size(object), own.least.get(), own.most.get(), own.grows.get());
    let width = if grows[0] { (size.width + 2. * from.x).max(least.width).max(room.width).min(most.width.max(room.width)) } else { now.width };
    let height = if grows[1] { (size.height + 2. * from.y).max(least.height.min(if room.height > 0. { room.height } else { least.height })).max(room.height).min(most.height.max(room.height)) } else { now.height };
    if (width, height) != (now.width, now.height) {
        view::set_frame_size(object, name, Size { width, height });
    }
}
extern "C" fn set_size(object: Id, name: Sel, size: Size) {
    let old = view::size(object);
    view::set_frame_size(object, name, size);
    if old.width != size.width {
        fit(object, name);
    }
}
extern "C" fn placed(object: Id, name: Sel) {
    fit(object, name);
}
/// What is looked for, in all of the program: what the clipboard for that has.
fn sought() -> Id {
    send!(objc::class("NSPasteboard").cast(), "pasteboardWithName:", text::make("Apple CFPasteboard find"))
}
/// The next place of what is looked for, or the one before, going round at the end.
fn find_next(object: Id, back: bool) {
    let what = send!(sought(), "stringForType:", text::make("public.utf8-plain-text"));
    let (all, now) = (send!(object, "string"), chosen(object, core::ptr::null()));
    let count = text::units(all).len();
    let near = if back { Range { at: 0, count: now.at } } else { Range { at: now.end(), count: count - now.end() } };
    // In any case, small or capital, and from the end.
    let how = 1 | if back { 4 } else { 0 };
    let place = |range: Range| if what.is_null() { None } else { text::place(all, what, how, range) };
    match place(near).or_else(|| place(Range { at: 0, count })) {
        Some(range) => {
            choose(object, sel!("setSelectedRange:"), range);
            show_range(object, core::ptr::null(), range);
        }
        None => {}
    }
}
extern "C" fn show_chosen(object: Id, name: Sel, _: Id) {
    show_range(object, name, chosen(object, name));
}
/// By the sender's tag: ask what to look for (1), the next (2) and the last (3) place,
/// and look for what is chosen (7).
extern "C" fn find_action(object: Id, _: Sel, sender: Id) {
    match if sender.is_null() { 1 } else { send!(sender, "tag"; isize) } {
        1 => {
            let field = objc::autorelease(send!(send!(objc::class("NSTextField").cast(), "alloc"), "initWithFrame:", Rect::new(0., 0., 260., 22.)));
            let old = send!(sought(), "stringForType:", text::make("public.utf8-plain-text"));
            if !old.is_null() {
                send!(field, "setStringValue:", old; ());
            }
            super::panel::ask_for(send!(object, "window"), "Find", field, &["Next", "Cancel"], move |answer| {
                if answer == 1000 {
                    look_for(send!(field, "stringValue"));
                    find_next(object, false);
                }
            });
        }
        2 => find_next(object, false),
        3 => find_next(object, true),
        7 => look_for(send!(send!(object, "string"), "substringWithRange:", chosen(object, core::ptr::null()))),
        _ => {}
    }
}
fn look_for(what: Id) {
    let board = sought();
    send!(board, "clearContents"; isize);
    send!(board, "setString:forType:", what, text::make("public.utf8-plain-text"); bool);
}
extern "C" fn show_range(object: Id, _: Sel, range: Range) {
    let (laid, from) = (laid(object), text_room(object).0);
    let r = laid.place(range.at.min(laid.count)).both(&laid.place(range.end().min(laid.count)));
    send!(object, "scrollRectToVisible:", r.moved(from.x, from.y); bool);
}
extern "C" fn at_point(object: Id, _: Sel, at: Point) -> usize {
    let from = text_room(object).0;
    laid(object).near(at.x - from.x, at.y - from.y)
}
extern "C" fn needs(object: Id, _: Sel, r: Rect, _: bool) {
    view::redraw_in(object, r);
}
extern "C" fn draw_all(object: Id, name: Sel, r: Rect) {
    if !it(object).clear.get() {
        colour::fill_with(r, behind(object, name));
    }
    draw_text(object, text_room(object).0, colour::colour(ink(object, name)));
}

// The parts a text view has.

extern "C" fn add_manager(object: Id, _: Sel, new: Id) {
    kept::<Storage>(object).managers.borrow_mut().push(Held::with(new));
    kept::<Manager>(new).storage.set(object);
}
extern "C" fn remove_manager(object: Id, _: Sel, old: Id) {
    kept::<Storage>(object).managers.borrow_mut().retain(|one| one.get() != old);
    kept::<Manager>(old).storage.set(null_mut());
}
extern "C" fn managers(object: Id, _: Sel) -> Id {
    let all: Vec<Id> = kept::<Storage>(object).managers.borrow().iter().map(Held::get).collect();
    list::make(&all)
}
extern "C" fn storage_delegate(object: Id, _: Sel) -> Id {
    kept::<Storage>(object).delegate.get()
}
extern "C" fn storage_set_delegate(object: Id, _: Sel, who: Id) {
    kept::<Storage>(object).delegate.set(who);
}
extern "C" fn storage_begin(object: Id, _: Sel) {
    let own = kept::<Storage>(object);
    own.depth.set(own.depth.get() + 1);
}
extern "C" fn storage_end(object: Id, _: Sel) {
    let own = kept::<Storage>(object);
    own.depth.set(own.depth.get().saturating_sub(1));
    if own.depth.get() == 0 {
        processed(object);
    }
}
/// Those who want to colour it do so now; what they change is not told again.
fn processed(object: Id) {
    let own = kept::<Storage>(object);
    own.depth.set(own.depth.get() + 1);
    send!(object, "processEditing"; ());
    own.depth.set(own.depth.get() - 1);
    own.edits.set(Default::default());
    stored(object);
}
extern "C" fn storage_process(object: Id, _: Sel) {
    let own = kept::<Storage>(object);
    let delegate = own.delegate.get();
    for (old, new, is_done) in [
        (sel!("textStorageWillProcessEditing:"), sel!("textStorage:willProcessEditing:range:changeInLength:"), false),
        (sel!("textStorageDidProcessEditing:"), sel!("textStorage:didProcessEditing:range:changeInLength:"), true),
    ] {
        if is_done {
            note::say("NSTextStorageDidProcessEditingNotification", object);
        }
        let (what, range, longer) = own.edits.get();
        if !delegate.is_null() && objc::responds(delegate, new) {
            // SAFETY: it says that it takes these.
            let does: extern "C" fn(Id, Sel, Id, usize, Range, isize) = unsafe { core::mem::transmute(objc::msg_send as *const ()) };
            does(delegate, new, object, what, range, longer);
        } else if !delegate.is_null() && objc::responds(delegate, old) {
            objc::set(delegate, old, note_of(object));
        }
    }
}
extern "C" fn storage_mask(object: Id, _: Sel) -> usize {
    kept::<Storage>(object).edits.get().0
}
extern "C" fn storage_range(object: Id, _: Sel) -> Range {
    let (what, range, _) = kept::<Storage>(object).edits.get();
    if what == 0 { Range { at: crate::found::NOT_FOUND, count: 0 } } else { range }
}
extern "C" fn storage_longer(object: Id, _: Sel) -> isize {
    kept::<Storage>(object).edits.get().2
}
fn note_of(object: Id) -> Id {
    send!(objc::class("NSNotification").cast(), "notificationWithName:object:", text::make("NSTextStorageDidProcessEditingNotification"), object)
}
extern "C" fn storage_edited(object: Id, _: Sel, what: usize, range: Range, longer: isize) {
    let own = kept::<Storage>(object);
    let (before, old, sum) = own.edits.get();
    // Where it was before, as it is now.
    let end = range.end().saturating_add_signed(longer);
    let (at, end) = if before == 0 { (range.at, end) } else { (old.at.min(range.at), end.max(if old.end() > range.at { old.end().saturating_add_signed(longer) } else { old.end() })) };
    own.edits.set((before | what, Range { at, count: end.saturating_sub(at) }, sum + longer));
    if own.depth.get() == 0 {
        processed(object);
    }
}
extern "C" fn storage_font(object: Id, _: Sel) -> Id {
    styled::parts(object).1.first().map_or(null_mut(), |part| table::get_value(part.1, "NSFont"))
}
fn storage_look(object: Id, key: &str, value: Id) {
    let all = Range { at: 0, count: styled::units(object).len() };
    send!(object, "addAttribute:value:range:", text::make(key), value, all; ());
}
extern "C" fn storage_set_font(object: Id, _: Sel, font: Id) {
    storage_look(object, "NSFont", font);
}
extern "C" fn storage_set_ink(object: Id, _: Sel, ink: Id) {
    storage_look(object, "NSColor", ink);
}
fn box_(object: Id) -> &'static Container {
    kept::<Container>(object)
}
fn box_changed(object: Id) {
    let view = box_(object).view.get();
    if !view.is_null() {
        relay(view);
        fit(view, core::ptr::null());
    }
}
extern "C" fn container_init(object: Id, _: Sel, size: Size) -> Id {
    box_(object).size.set(size);
    object
}
extern "C" fn container_size(object: Id, _: Sel) -> Size {
    let own = box_(object);
    let (mut size, view) = (own.size.get(), own.view.get());
    if own.tracks.get()[0] && !view.is_null() {
        size.width = view::size(view).width - 2. * it(view).edges.get().width;
    }
    size
}
extern "C" fn container_set_size(object: Id, _: Sel, size: Size) {
    box_(object).size.set(size);
    box_changed(object);
}
extern "C" fn tracks<const N: usize>(object: Id, _: Sel) -> bool {
    box_(object).tracks.get()[N]
}
extern "C" fn set_tracks<const N: usize>(object: Id, _: Sel, is: bool) {
    let mut both = box_(object).tracks.get();
    both[N] = is;
    box_(object).tracks.set(both);
    box_changed(object);
}
extern "C" fn padding(object: Id, _: Sel) -> f64 {
    box_(object).padding.get().unwrap_or(5.)
}
extern "C" fn set_padding(object: Id, _: Sel, by: f64) {
    box_(object).padding.set(Some(by));
    box_changed(object);
}
extern "C" fn container_view(object: Id, _: Sel) -> Id {
    box_(object).view.get()
}
extern "C" fn container_manager(object: Id, _: Sel) -> Id {
    box_(object).manager.get()
}
extern "C" fn manager_storage(object: Id, _: Sel) -> Id {
    kept::<Manager>(object).storage.get()
}
extern "C" fn manager_add(object: Id, _: Sel, new: Id) {
    kept::<Manager>(object).containers.borrow_mut().push(Held::with(new));
    box_(new).manager.set(object);
}
extern "C" fn manager_all(object: Id, _: Sel) -> Id {
    let all: Vec<Id> = kept::<Manager>(object).containers.borrow().iter().map(Held::get).collect();
    list::make(&all)
}
/// The text of a manager in lines, in one of its containers.
fn laid_in(object: Id, container: Id) -> (Rc<Laid>, f64) {
    let pad = if container.is_null() { 0. } else { padding(container, core::ptr::null()) };
    let view = if container.is_null() { container } else { box_(container).view.get() };
    if !view.is_null() {
        return (laid(view), pad);
    }
    let wide = if container.is_null() { 0. } else { box_(container).size.get().width };
    let wide = if wide <= 0. { 1e7 } else { (wide - 2. * pad).max(1.) };
    (Rc::new(letters::lay_styled(kept::<Manager>(object).storage.get(), wide)), pad)
}
fn first_container(object: Id) -> Id {
    kept::<Manager>(object).containers.borrow().first().map_or(null_mut(), Held::get)
}
extern "C" fn used(object: Id, _: Sel, container: Id) -> Rect {
    let (laid, pad) = laid_in(object, container);
    let size = laid.size();
    Rect::new(0., 0., size.width + 2. * pad, size.height)
}
extern "C" fn letter_count(object: Id, _: Sel) -> usize {
    styled::units(kept::<Manager>(object).storage.get()).len()
}
/// The letter that stands for a character; its number is the character's own place.
fn glyph(object: Id, at: usize) -> Option<u32> {
    if at >= letter_count(object, core::ptr::null()) {
        return None;
    }
    let (laid, _) = laid_in(object, first_container(object));
    let glyph = laid.block.letters.iter().find(|one| one.at == at).map(|one| one.glyph);
    // What only goes with the letter before it, or ends a line, is a glyph without a shape.
    Some(glyph.map_or(0x00ff_ffff, |glyph| draw::FONTS.take().number(glyph).into()))
}
extern "C" fn glyph_at(object: Id, name: Sel, at: usize) -> u32 {
    glyph(object, at).unwrap_or_else(|| found::out_of_bounds(object, name, at, letter_count(object, name)))
}
extern "C" fn glyph_at_if(object: Id, _: Sel, at: usize, is: *mut bool) -> u32 {
    let found = glyph(object, at);
    if !is.is_null() {
        crate::raw::put(is, found.is_some());
    }
    found.unwrap_or(0)
}
extern "C" fn is_glyph(object: Id, name: Sel, at: usize) -> bool {
    at < letter_count(object, name)
}
extern "C" fn glyphs_in(object: Id, _: Sel, to: *mut u32, range: Range) -> usize {
    let all = (range.at..range.end()).map_while(|at| glyph(object, at));
    all.enumerate().map(|(n, one)| crate::raw::put(to.wrapping_add(n), one)).count()
}
extern "C" fn same_index(_: Id, _: Sel, at: usize) -> usize {
    at
}
/// A whole line, or only as wide as what is in it.
extern "C" fn line_box<const USED: bool>(object: Id, _: Sel, at: usize, range: *mut Range) -> Rect {
    let container = first_container(object);
    let (laid, pad) = laid_in(object, container);
    let n = laid.block.line_of(at);
    let Some(line) = laid.block.lines.get(n) else { return Rect::default() };
    if !range.is_null() {
        crate::raw::put(range, Range { at: line.at, count: line.count });
    }
    let all = if container.is_null() { 0. } else { box_(container).size.get().width };
    if USED || all <= 0. { Rect::new(laid.indent(n), line.top, line.width + 2. * pad, line.height()) } else { Rect::new(0., line.top, all, line.height()) }
}
/// From the corner of its line.
extern "C" fn glyph_place(object: Id, _: Sel, at: usize) -> Point {
    let (laid, pad) = laid_in(object, first_container(object));
    let line = laid.block.lines.get(laid.block.line_of(at)).map_or(0., |line| line.ascent);
    Point { x: laid.place(at).at.x + pad, y: line }
}
extern "C" fn all_letters(object: Id, name: Sel, _: Id) -> Range {
    Range { at: 0, count: letter_count(object, name) }
}
extern "C" fn same_range(_: Id, _: Sel, range: Range, actual: *mut Range) -> Range {
    if !actual.is_null() {
        crate::raw::put(actual, range);
    }
    range
}
extern "C" fn range_box(object: Id, _: Sel, range: Range, container: Id) -> Rect {
    let (laid, pad) = laid_in(object, container);
    laid.areas(range).into_iter().reduce(|a, b| a.both(&b)).unwrap_or_default().moved(pad, 0.)
}
extern "C" fn draw_letters(object: Id, _: Sel, _: Range, at: Point) {
    let (laid, pad) = laid_in(object, first_container(object));
    if let Some((context, flipped)) = draw::current() {
        laid.draw(context, Point { x: at.x + pad, y: at.y }, flipped, Colour::of(0));
    }
}
extern "C" fn draw_no(_: Id, _: Sel, _: Range, _: Point) {}
extern "C" fn line_height(_: Id, _: Sel, font: Id) -> f64 {
    let up = send!(font, "ascender"; f64) - send!(font, "descender"; f64);
    libm::ceil(up)
}
extern "C" fn point_index(object: Id, _: Sel, at: Point, container: Id, part: *mut f64) -> usize {
    if !part.is_null() {
        crate::raw::put(part, 0.);
    }
    let (laid, pad) = laid_in(object, container);
    laid.near(at.x - pad, at.y)
}
extern "C" fn invalidate(object: Id, _: Sel, _: Range) {
    let view = if first_container(object).is_null() { null_mut() } else { box_(first_container(object)).view.get() };
    if !view.is_null() {
        redraw(view);
    }
}
