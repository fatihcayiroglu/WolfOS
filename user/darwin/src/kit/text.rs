//! `NSTextView` and what it is made of, and what all fields share: a text one
//! edits.

use alloc::vec::Vec;
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use super::{
    app, control, event,
    event::flag,
    holders, layout, look, things,
    things::Side,
    view,
    view::{bounds_of, place_of, redraw},
};
use crate::{
    found::{Held, Range, list, note, styled, table, text},
    graph,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};
use wolfos_cocoa::{
    paint::Colour,
    shape::{Point, Rect, Size},
    text::{Change, Go, History, Line, Selection, go, letter, line_of, lines, word_at},
};

/// A text, what of it is chosen, and what was done to it.
#[derive(Default)]
pub struct Edit {
    pub units: Vec<u16>,
    pub chosen: Selection,
    history: History,
}
/// What a command did.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Did {
    /// It is not one for a text.
    Nothing,
    Moved,
    Changed,
}
impl Edit {
    pub fn set(&mut self, units: Vec<u16>) {
        self.chosen = Selection::at(units.len());
        self.units = units;
        self.history = History::default();
    }
    /// What was between two places becomes something else.
    pub fn replace(&mut self, at: core::ops::Range<usize>, new: &[u16]) {
        let old: Vec<u16> = self.units.splice(at.clone(), new.iter().copied()).collect();
        self.chosen = Selection::at(at.start + new.len());
        self.history.did(Change { at: at.start, old, new: new.to_vec() });
    }
    pub fn insert(&mut self, new: &[u16]) {
        self.replace(self.chosen.range(), new);
    }
    fn take(&mut self, change: Option<Change>) -> Did {
        let Some(change) = change else { return Did::Moved };
        self.units.splice(change.at..change.at + change.old.len(), change.new.iter().copied());
        self.chosen = Selection::at(change.at + change.new.len());
        Did::Changed
    }
    pub fn command(&mut self, name: &str, writes: bool) -> Did {
        let (plain, more) = match name.strip_suffix("AndModifySelection:") {
            Some(plain) => (plain, true),
            None => (name.trim_end_matches(':'), false),
        };
        let way = match plain {
            "moveLeft" | "moveBackward" => Some(Go::Left),
            "moveRight" | "moveForward" => Some(Go::Right),
            "moveWordLeft" | "moveWordBackward" => Some(Go::WordLeft),
            "moveWordRight" | "moveWordForward" => Some(Go::WordRight),
            "moveToBeginningOfLine" | "moveToBeginningOfParagraph" | "moveToLeftEndOfLine" => Some(Go::Begin),
            "moveToEndOfLine" | "moveToEndOfParagraph" | "moveToRightEndOfLine" => Some(Go::End),
            "moveToBeginningOfDocument" => Some(Go::Top),
            "moveToEndOfDocument" => Some(Go::Bottom),
            _ => None,
        };
        if let Some(way) = way {
            self.history.stop();
            let range = self.chosen.range();
            // Without Shift what is chosen is left at one of its ends.
            self.chosen = match way {
                Go::Left if !more && !range.is_empty() => Selection::at(range.start),
                Go::Right if !more && !range.is_empty() => Selection::at(range.end),
                _ => self.chosen.moved(go(&self.units, self.chosen.head, way), more),
            };
            return Did::Moved;
        }
        let erase = match plain {
            "deleteBackward" => Some(Go::Left),
            "deleteForward" => Some(Go::Right),
            "deleteWordBackward" => Some(Go::WordLeft),
            "deleteWordForward" => Some(Go::WordRight),
            "deleteToEndOfLine" => Some(Go::End),
            "deleteToBeginningOfLine" => Some(Go::Begin),
            _ => None,
        };
        if let Some(way) = erase {
            if !writes {
                return Did::Moved;
            }
            let mut range = self.chosen.range();
            if range.is_empty() {
                let to = go(&self.units, range.start, way);
                range = range.start.min(to)..range.start.max(to);
            }
            if range.is_empty() {
                return Did::Moved;
            }
            self.replace(range, &[]);
            return Did::Changed;
        }
        match plain {
            "selectAll" => {
                self.chosen = Selection { anchor: 0, head: self.units.len() };
                Did::Moved
            }
            "copy" | "cut" => {
                let range = self.chosen.range();
                if !range.is_empty() {
                    let text = alloc::string::String::from_utf16_lossy(&self.units[range.clone()]);
                    app::desk(|desk| desk.copy(&text));
                    if plain == "cut" && writes {
                        self.replace(range, &[]);
                        return Did::Changed;
                    }
                }
                Did::Moved
            }
            "delete" if writes && !self.chosen.is_empty() => {
                self.insert(&[]);
                Did::Changed
            }
            "undo" if writes => {
                let change = self.history.undo();
                self.take(change)
            }
            "redo" if writes => {
                let change = self.history.redo();
                self.take(change)
            }
            _ => Did::Nothing,
        }
    }
    /// Choose by a click: a place, a word, or all between two ends of lines.
    pub fn press(&mut self, at: usize, clicks: usize, more: bool) {
        self.history.stop();
        self.chosen = match clicks {
            0 | 1 => self.chosen.moved(at, more),
            2 => {
                let word = word_at(&self.units, at);
                Selection { anchor: word.start, head: word.end }
            }
            _ => Selection { anchor: go(&self.units, at, Go::Begin), head: go(&self.units, at, Go::End) },
        };
    }
}
/// What the clipboard has, on one line or as it is.
pub fn pasted(one_line: bool) -> Vec<u16> {
    let text = app::desk(super::super::way::Desk::paste).unwrap_or_default();
    let text = text.replace("\r\n", "\n");
    if one_line { text.replace(['\n', '\r'], " ").encode_utf16().collect() } else { text.encode_utf16().collect() }
}
/// Ctrl with one of these is for the text, if no menu of the program had it.
pub fn shortcut(event: Id) -> Option<&'static str> {
    let flags = event::of(event).flags.get();
    if flags & flag::COMMAND == 0 {
        return None;
    }
    let shift = flags & flag::SHIFT != 0;
    match text::shown(event::of(event).plain.get()).to_lowercase().as_str() {
        "a" => Some("selectAll:"),
        "c" => Some("copy:"),
        "x" => Some("cut:"),
        "v" => Some("paste:"),
        "z" => Some(if shift { "redo:" } else { "undo:" }),
        "y" => Some("redo:"),
        _ => None,
    }
}

// The view.

struct Text {
    storage: Held,
    layout: Held,
    container: Held,
    edit: RefCell<Edit>,
    /// The storage as it was when the text was last looked at.
    known: Cell<bool>,
    lines: RefCell<Vec<Placed>>,
    laid: Cell<f64>,
    room: Cell<Size>,
    inset: Cell<Size>,
    padding: Cell<f64>,
    follows: Cell<bool>,
    reads: Cell<bool>,
    still: Cell<bool>,
    bare: Cell<bool>,
    back: Held,
    font: Held,
    ink: Held,
    side: Cell<Side>,
    typing: Held,
    delegate: Cell<usize>,
    least: Cell<Size>,
    most: Cell<Size>,
    grows: Cell<bool>,
    /// Where up and down go on from.
    column: Cell<Option<f64>>,
}
impl Default for Text {
    fn default() -> Self {
        Self {
            storage: Held::default(),
            layout: Held::default(),
            container: Held::default(),
            edit: RefCell::default(),
            known: Cell::new(false),
            lines: RefCell::default(),
            laid: Cell::new(-1.),
            room: Cell::new(Size { width: 1e7, height: 1e7 }),
            inset: Cell::default(),
            padding: Cell::new(5.),
            follows: Cell::new(true),
            reads: Cell::new(false),
            still: Cell::new(false),
            bare: Cell::new(false),
            back: Held::default(),
            font: Held::default(),
            ink: Held::default(),
            side: Cell::default(),
            typing: Held::default(),
            delegate: Cell::new(0),
            least: Cell::default(),
            most: Cell::new(Size { width: 1e7, height: 1e7 }),
            grows: Cell::new(true),
            column: Cell::new(None),
        }
    }
}
keeps!(Text);
struct Placed {
    line: Line,
    top: f64,
    height: f64,
    /// Where the letters stand, from the top.
    up: f64,
}
/// Parts of a view that are objects of their own know it, or nobody.
#[derive(Default)]
struct Part(Cell<usize>);
keeps!(Part);
/// The same for the storage, which has a place of its own for it: it keeps more.
#[derive(Default)]
struct Stored(Cell<usize>);
keeps!(Stored);

pub const CLASSES: &[Own] = &[
    Own { name: "NSTextStorage", parent: "NSMutableAttributedString", keeps: keeping::<Stored>(), does: does! {
        "replaceCharactersInRange:withString:" stored; "replaceCharactersInRange:withAttributedString:" stored; "setAttributes:range:" stored; "addAttribute:value:range:" stored;
        "addAttributes:range:" stored; "removeAttribute:range:" stored; "insertAttributedString:atIndex:" stored; "appendAttributedString:" stored; "deleteCharactersInRange:" stored;
        "setAttributedString:" stored; "font" storage_font; "setFont:" storage_set_font;
    }, class_does: &[] },
    Own { name: "NSLayoutManager", parent: "NSObject", keeps: keeping::<Part>(), does: does! {
        "usedRectForTextContainer:" used; "ensureLayoutForTextContainer:" super::ignored; "setAllowsNonContiguousLayout:" super::ignored; "allowsNonContiguousLayout" super::no;
        "glyphRangeForTextContainer:" glyphs; "numberOfGlyphs" glyph_count; "textStorage" part_storage; "firstTextView" part_view; "defaultLineHeightForFont:" line_height;
    }, class_does: &[] },
    Own { name: "NSTextContainer", parent: "NSObject", keeps: keeping::<Part>(), does: does! {
        "containerSize" room; "setContainerSize:" set_room; "size" room; "setSize:" set_room; "widthTracksTextView" follows; "setWidthTracksTextView:" set_follows; "heightTracksTextView" super::no;
        "setHeightTracksTextView:" super::ignored; "lineFragmentPadding" padding; "setLineFragmentPadding:" set_padding; "textView" part_view; "layoutManager" part_layout;
    }, class_does: &[] },
    Own { name: "NSText", parent: "NSView", keeps: None, does: &[], class_does: &[] },
    Own { name: "NSTextView", parent: "NSText", keeps: keeping::<Text>(), does: does! {
        "initWithFrame:" init; "initWithFrame:textContainer:" init_with; "dealloc" end; "isFlipped" super::yes; "acceptsFirstResponder" may_be_first; "string" string; "setString:" set_string;
        "textStorage" storage; "layoutManager" layout_of; "textContainer" container; "isEditable" writes; "setEditable:" set_writes; "isSelectable" may_choose; "setSelectable:" set_may_choose;
        "delegate" delegate; "setDelegate:" set_delegate; "font" font; "setFont:" set_font; "textColor" ink; "setTextColor:" set_ink; "backgroundColor" back; "setBackgroundColor:" set_back;
        "drawsBackground" draws; "setDrawsBackground:" set_draws; "alignment" side; "setAlignment:" set_side; "typingAttributes" typing; "setTypingAttributes:" set_typing;
        "selectedRange" chosen; "setSelectedRange:" choose; "scrollRangeToVisible:" bring; "insertText:" insert; "insertText:replacementRange:" insert_at; "replaceCharactersInRange:withString:" replace;
        "shouldChangeTextInRange:replacementString:" may_change; "didChangeText" did_change; "minSize" least; "setMinSize:" set_least; "maxSize" most; "setMaxSize:" set_most;
        "textContainerInset" inset; "setTextContainerInset:" set_inset; "isVerticallyResizable" grows; "setVerticallyResizable:" set_grows; "setHorizontallyResizable:" super::ignored;
        "drawRect:" draw; "mouseDown:" press; "keyDown:" key; "doCommandBySelector:" command; "setFrameSize:" set_size; "sizeToFit" fit; "becomeFirstResponder" begins; "resignFirstResponder" ends;
        "copy:" edit_command; "cut:" edit_command; "paste:" edit_command; "delete:" edit_command; "selectAll:" edit_command; "undo:" edit_command; "redo:" edit_command;
        "setRichText:" super::ignored; "isRichText" super::yes; "setImportsGraphics:" super::ignored; "setAllowsUndo:" super::ignored; "allowsUndo" super::yes; "setFieldEditor:" super::ignored;
        "isFieldEditor" super::no; "setUsesFontPanel:" super::ignored; "setUsesRuler:" super::ignored; "setRulerVisible:" super::ignored; "setUsesInspectorBar:" super::ignored;
        "setUsesFindBar:" super::ignored; "setUsesFindPanel:" super::ignored; "setIncrementalSearchingEnabled:" super::ignored; "setAllowsImageEditing:" super::ignored;
        "setAllowsDocumentBackgroundColorChange:" super::ignored; "setInsertionPointColor:" super::ignored; "setSelectionGranularity:" super::ignored; "setSmartInsertDeleteEnabled:" super::ignored;
        "setEnabledTextCheckingTypes:" super::ignored; "setAutomaticDashSubstitutionEnabled:" super::ignored; "setAutomaticDataDetectionEnabled:" super::ignored;
        "setAutomaticSpellingCorrectionEnabled:" super::ignored; "setAutomaticTextReplacementEnabled:" super::ignored; "setAutomaticQuoteSubstitutionEnabled:" super::ignored;
        "setAutomaticLinkDetectionEnabled:" super::ignored; "setContinuousSpellCheckingEnabled:" super::ignored; "setGrammarCheckingEnabled:" super::ignored; "setDisplaysLinkToolTips:" super::ignored;
        "setBaseWritingDirection:" super::ignored; "setDefaultParagraphStyle:" super::ignored; "setAcceptsGlyphInfo:" super::ignored;
    }, class_does: &[] },
];

fn of(object: Id) -> &'static Text {
    kept::<Text>(object)
}
fn part(object: Id) -> Id {
    kept::<Part>(object).0.get() as Id
}
/// Its parts know the view, or nobody.
fn belong(parts: &Text, view: Id) {
    kept::<Stored>(parts.storage.get()).0.set(view as usize);
    kept::<Part>(parts.layout.get()).0.set(view as usize);
    kept::<Part>(parts.container.get()).0.set(view as usize);
}
extern "C" fn init(object: Id, _: Sel, frame: Rect) -> Id {
    view::of(object).frame.set(frame);
    let kept = of(object);
    for (class, held) in [("NSTextStorage", &kept.storage), ("NSLayoutManager", &kept.layout), ("NSTextContainer", &kept.container)] {
        held.set(objc::autorelease(objc::new(class)));
    }
    belong(kept, object);
    kept.least.set(frame.size);
    object
}
extern "C" fn init_with(object: Id, name: Sel, frame: Rect, _: Id) -> Id {
    init(object, name, frame)
}
extern "C" fn end(object: Id, name: Sel) {
    let kept = of(object);
    if !kept.storage.get().is_null() {
        belong(kept, null_mut());
    }
    objc::plain_dealloc(object, name);
}

/// The storage does what its parent does, and the view then looks at it again.
/// No message of these has more than four words.
extern "C" fn stored(object: Id, name: Sel, a: usize, b: usize, c: usize, d: usize) {
    if let Some(does) = objc::find(objc::class("NSMutableAttributedString"), name) {
        // SAFETY: that is how it is called; what takes fewer words does not look
        // at the others.
        let does: extern "C" fn(Id, Sel, usize, usize, usize, usize) = unsafe { core::mem::transmute(does) };
        does(object, name, a, b, c, d);
    }
    let view = kept::<Stored>(object).0.get() as Id;
    if !view.is_null() {
        of(view).known.set(false);
        changed(view);
    }
}
extern "C" fn storage_font(object: Id, _: Sel) -> Id {
    let view = kept::<Stored>(object).0.get() as Id;
    if view.is_null() { view } else { font(view, core::ptr::null()) }
}
extern "C" fn storage_set_font(object: Id, _: Sel, new: Id) {
    let view = kept::<Stored>(object).0.get() as Id;
    if !view.is_null() {
        set_font(view, core::ptr::null(), new);
    }
}
/// The text, or how it looks, is another.
fn changed(view: Id) {
    of(view).laid.set(-1.);
    look_again(view);
    grow(view);
    redraw(view);
}
fn look_again(view: Id) {
    let kept = of(view);
    if !kept.known.replace(true) {
        let units = styled::units(kept.storage.get());
        let mut edit = kept.edit.borrow_mut();
        if edit.units != units {
            let chosen = edit.chosen;
            let most = units.len();
            edit.set(units);
            edit.chosen = Selection { anchor: chosen.anchor.min(most), head: chosen.head.min(most) };
        }
    }
}
/// The text was edited: the storage has it too, looking like what was typed after.
fn put_in(view: Id, at: core::ops::Range<usize>, new: &[u16]) {
    let kept = of(view);
    let storage = kept.storage.get();
    let looks = typing(view, core::ptr::null());
    let with = styled::make(new.to_vec(), looks);
    if let Some(does) = objc::find(objc::class("NSMutableAttributedString"), sel!("replaceCharactersInRange:withAttributedString:")) {
        // SAFETY: that is how it is called.
        let does: extern "C" fn(Id, Sel, Range, Id) = unsafe { core::mem::transmute(does) };
        does(storage, sel!("replaceCharactersInRange:withAttributedString:"), Range { at: at.start, count: at.len() }, with);
    }
    kept.laid.set(-1.);
}

/// Where its lines are, laid out if they have to be.
fn lay_out(view: Id) {
    look_again(view);
    let kept = of(view);
    let inset = kept.inset.get();
    let width = if kept.follows.get() { view::of(view).frame.get().size.width - 2. * inset.width } else { kept.room.get().width } - 2. * kept.padding.get();
    if kept.laid.get() == width {
        return;
    }
    kept.laid.set(width);
    let (units, parts) = styled::parts(kept.storage.get());
    let plain = font(view, core::ptr::null());
    // The font of each place, by the end of its part.
    let mut ends = Vec::new();
    let mut end = 0;
    for (count, looks) in parts {
        end += count;
        let own = table::get_value(looks, "NSFont");
        ends.push((end, if own.is_null() { plain } else { own }));
    }
    let font_at = |at: usize| ends.get(ends.partition_point(|one| one.0 <= at)).map_or(plain, |one| one.1);
    let mut top = 0.;
    let placed = lines(&units, width.max(1.), |at| things::advance(font_at(at), letter(&units, at).0)).into_iter().map(|line| {
        let mut at = line.at.start;
        let (mut up, mut down) = things::height_of(font_at(at));
        while at < line.at.end {
            let (above, below) = things::height_of(font_at(at));
            (up, down) = (up.max(above), down.max(below));
            at = ends.get(ends.partition_point(|one| one.0 <= at)).map_or(line.at.end, |one| one.0);
        }
        let height = libm::ceil(up + down) + 2.;
        let one = Placed { line, top, height, up: libm::round(up) + 1. };
        top += height;
        one
    }).collect();
    kept.lines.replace(placed);
}
fn height(view: Id) -> f64 {
    lay_out(view);
    of(view).lines.borrow().last().map_or(0., |last| last.top + last.height)
}
/// As high as its text, but not less than what one sees of it.
fn grow(view: Id) {
    let kept = of(view);
    if !kept.grows.get() || !holders::is_document(view) {
        return;
    }
    let now = view::of(view).frame.get().size;
    let least = kept.least.get().height.max(holders::room_of(view).height);
    let to = (height(view) + 2. * kept.inset.get().height).max(least).min(kept.most.get().height.max(least));
    if to != now.height {
        send!(view, "setFrameSize:", Size { width: now.width, height: to }; ());
    }
}
extern "C" fn set_size(object: Id, name: Sel, to: Size) {
    let kept = of(object);
    let to = if holders::is_document(object) && kept.grows.get() { Size { width: to.width, height: to.height.max(holders::room_of(object).height) } } else { to };
    let before = view::of(object).frame.get().size.width;
    view::set_size(object, name, to);
    if before != to.width {
        grow(object);
    }
}
extern "C" fn fit(object: Id, _: Sel) {
    grow(object);
}
fn left_of(view: Id, line: &Placed) -> f64 {
    let kept = of(view);
    let room = (kept.laid.get() - line.line.width).max(0.);
    kept.inset.get().width + kept.padding.get() + match kept.side.get() { Side::Left => 0., Side::Middle => libm::floor(room / 2.), Side::Right => room }
}
/// The font and the colour at a place.
fn looks_at(view: Id, at: usize) -> (Id, Colour) {
    let kept = of(view);
    let record = if at < kept.edit.borrow().units.len() { send!(kept.storage.get(), "attributesAtIndex:effectiveRange:", at, null_mut::<Range>()) } else { null_mut() };
    let (own, colour) = if record.is_null() { (null_mut(), null_mut()) } else { (table::get_value(record, "NSFont"), table::get_value(record, "NSColor")) };
    let ink = if colour.is_null() { kept.ink.get() } else { colour };
    (if own.is_null() { font(view, core::ptr::null()) } else { own }, if ink.is_null() { Colour::of(look::INK) } else { graph::colour_of(ink) })
}
/// Where a place is: in which line, and how far to the right.
fn spot(view: Id, at: usize) -> (usize, f64) {
    lay_out(view);
    let kept = of(view);
    let all = kept.lines.borrow();
    let plain: Vec<Line> = all.iter().map(|one| one.line.clone()).collect();
    let n = line_of(&plain, at);
    let Some(line) = all.get(n) else { return (0, 0.) };
    let units = &kept.edit.borrow().units;
    let mut x = left_of(view, line);
    let mut from = line.line.at.start;
    while from < at.min(line.line.at.end) {
        x += things::advance(looks_at(view, from).0, letter(units, from).0);
        from = wolfos_cocoa::text::after(units, from).max(from + 1);
    }
    (n, x)
}
fn at_in_line(view: Id, n: usize, x: f64) -> usize {
    let kept = of(view);
    let all = kept.lines.borrow();
    let Some(line) = all.get(n) else { return 0 };
    let units = &kept.edit.borrow().units;
    let mut left = left_of(view, line);
    let mut at = line.line.at.start;
    while at < line.line.at.end {
        let wide = things::advance(looks_at(view, at).0, letter(units, at).0);
        if x < left + wide / 2. {
            break;
        }
        left += wide;
        at = wolfos_cocoa::text::after(units, at).max(at + 1);
    }
    at
}
fn at_point(view: Id, p: Point) -> usize {
    lay_out(view);
    let kept = of(view);
    let y = p.y - kept.inset.get().height;
    let n = {
        let all = kept.lines.borrow();
        all.partition_point(|line| line.top + line.height <= y).min(all.len().saturating_sub(1))
    };
    at_in_line(view, n, p.x)
}
extern "C" fn draw(object: Id, _: Sel, part: Rect) {
    lay_out(object);
    let kept = of(object);
    if !kept.bare.get() {
        let back = kept.back.get();
        control::paint(|to| to.fill_rect(part, if back.is_null() { Colour::of(look::PAPER) } else { graph::colour_of(back) }));
    }
    let top = kept.inset.get().height;
    let chosen = kept.edit.borrow().chosen;
    let range = chosen.range();
    let count = kept.lines.borrow().len();
    for n in 0..count {
        let (at, y, height, up, mut x) = {
            let all = kept.lines.borrow();
            let line = &all[n];
            (line.line.at.clone(), top + line.top, line.height, line.up, left_of(object, line))
        };
        if y + height < part.at.y || y > part.top() {
            continue;
        }
        let next = kept.lines.borrow()[n].line.next;
        if !range.is_empty() && range.start < next.max(at.end) && range.end > at.start {
            let from = spot_in(object, n, range.start.max(at.start));
            // With the end of the line, all that is right of it.
            let to = if range.end > at.end { bounds_of(object).right() } else { spot_in(object, n, range.end) };
            control::paint(|on| on.fill_rect(Rect::new(from, y, to - from, height), Colour::of(look::CHOSEN)));
        }
        let mut from = at.start;
        while from < at.end {
            // As far as it looks the same.
            let mut same = Range { at: from, count: 1 };
            send!(kept.storage.get(), "attributesAtIndex:effectiveRange:", from, &raw mut same);
            let end = same.end().clamp(from + 1, at.end);
            let (font, ink) = looks_at(object, from);
            let units = kept.edit.borrow().units[from..end].to_vec();
            x += things::draw_units(&units, font, Point { x, y: y + up }, true, ink);
            from = end;
        }
    }
    if chosen.is_empty() && !kept.still.get() && control::has_keys(object) {
        let (n, x) = spot(object, chosen.head);
        let (y, height) = kept.lines.borrow().get(n).map_or((0., 16.), |line| (line.top, line.height));
        control::paint(|to| to.fill_rect(Rect::new(libm::floor(x), top + y + 1., 1., height - 2.), Colour::of(look::INK)));
    }
}
fn spot_in(view: Id, n: usize, at: usize) -> f64 {
    let kept = of(view);
    let all = kept.lines.borrow();
    let units = &kept.edit.borrow().units;
    let mut x = left_of(view, &all[n]);
    let mut from = all[n].line.at.start;
    while from < at.min(all[n].line.at.end) {
        x += things::advance(looks_at(view, from).0, letter(units, from).0);
        from = wolfos_cocoa::text::after(units, from).max(from + 1);
    }
    x
}

// Editing.

fn show_head(view: Id) {
    let head = of(view).edit.borrow().chosen.head;
    let (n, x) = spot(view, head);
    let (y, height) = of(view).lines.borrow().get(n).map_or((0., 16.), |line| (line.top, line.height));
    let top = of(view).inset.get().height;
    send!(view, "scrollRectToVisible:", Rect::new(x - 2., top + y, 4., height); bool);
}
fn moved(view: Id) {
    redraw(view);
    show_head(view);
    note::say("NSTextViewDidChangeSelectionNotification", view);
}
/// Change something, if the program lets it.
fn write(view: Id, at: core::ops::Range<usize>, new: &[u16]) {
    let range = Range { at: at.start, count: at.len() };
    if !send!(view, "shouldChangeTextInRange:replacementString:", range, text::from_units(new.to_vec()); bool) {
        return;
    }
    of(view).edit.borrow_mut().replace(at.clone(), new);
    put_in(view, at, new);
    send!(view, "didChangeText"; ());
    grow(view);
    moved(view);
}
extern "C" fn may_change(object: Id, _: Sel, range: Range, new: Id) -> bool {
    let kept = of(object);
    if kept.reads.get() {
        return false;
    }
    let delegate = kept.delegate.get() as Id;
    if objc::responds(delegate, sel!("textView:shouldChangeTextInRange:replacementString:")) {
        return send!(delegate, "textView:shouldChangeTextInRange:replacementString:", object, range, new; bool);
    }
    true
}
extern "C" fn did_change(object: Id, _: Sel) {
    note::say("NSTextDidChangeNotification", object);
}
extern "C" fn insert(object: Id, _: Sel, new: Id) {
    let units = if objc::is_kind(new, objc::class("NSAttributedString")) { styled::units(new) } else { text::units(new) };
    if !of(object).reads.get() {
        let at = of(object).edit.borrow().chosen.range();
        write(object, at, &units);
    }
}
extern "C" fn insert_at(object: Id, name: Sel, new: Id, range: Range) {
    if range.at != crate::found::NOT_FOUND {
        choose(object, name, range);
    }
    insert(object, name, new);
}
/// The program itself changes it: nobody is asked.
extern "C" fn replace(object: Id, name: Sel, range: Range, new: Id) {
    let count = of(object).edit.borrow().units.len();
    if range.end() > count {
        crate::found::out_of_bounds(object, name, range.end(), count);
    }
    let units = text::units(new);
    of(object).edit.borrow_mut().replace(range.all(), &units);
    put_in(object, range.all(), &units);
    changed(object);
}
extern "C" fn command(object: Id, _: Sel, name: Sel) {
    let kept = of(object);
    let delegate = kept.delegate.get() as Id;
    if objc::responds(delegate, sel!("textView:doCommandBySelector:")) && send!(delegate, "textView:doCommandBySelector:", object, name; bool) {
        return;
    }
    let (shown, writes) = (objc::shown(name), !kept.reads.get());
    look_again(object);
    let (plain, more) = shown.strip_suffix("AndModifySelection:").map_or((shown.trim_end_matches(':'), false), |plain| (plain, true));
    let vertical = match plain {
        "moveUp" => Some(-1isize),
        "moveDown" => Some(1),
        "pageUp" | "pageDown" => {
            lay_out(object);
            let one = kept.lines.borrow().first().map_or(16., |line| line.height);
            let page = (holders::room_of(object).height / one).max(2.) as isize - 1;
            Some(if plain == "pageUp" { -page } else { page })
        }
        _ => None,
    };
    if let Some(by) = vertical {
        let head = kept.edit.borrow().chosen.head;
        let (n, x) = spot(object, head);
        let x = kept.column.get().unwrap_or(x);
        let to = n as isize + by;
        let count = kept.lines.borrow().len() as isize;
        let at = if to < 0 { 0 } else if to >= count { kept.edit.borrow().units.len() } else { at_in_line(object, to as usize, x) };
        let mut edit = kept.edit.borrow_mut();
        edit.chosen = edit.chosen.moved(at, more);
        drop(edit);
        kept.column.set(Some(x));
        moved(object);
        return;
    }
    kept.column.set(None);
    if writes {
        let new: Option<Vec<u16>> = match plain {
            "insertNewline" | "insertNewlineIgnoringFieldEditor" => Some([10].to_vec()),
            "insertTab" => Some([9].to_vec()),
            "paste" => Some(pasted(false)),
            _ => None,
        };
        if let Some(new) = new {
            let at = kept.edit.borrow().chosen.range();
            write(object, at, &new);
            return;
        }
    }
    let before = kept.edit.borrow().units.clone();
    let did = kept.edit.borrow_mut().command(&shown, writes);
    match did {
        Did::Nothing => {}
        Did::Moved => moved(object),
        Did::Changed => {
            // What is different is between what is the same at both ends.
            let after = kept.edit.borrow().units.clone();
            let same = before.iter().zip(&after).take_while(|one| one.0 == one.1).count();
            let end = before[same..].iter().rev().zip(after[same..].iter().rev()).take_while(|one| one.0 == one.1).count();
            put_in(object, same..before.len() - end, &after[same..after.len() - end]);
            send!(object, "didChangeText"; ());
            grow(object);
            moved(object);
        }
    }
}
/// `copy:` and the like, as a menu sends them.
extern "C" fn edit_command(object: Id, name: Sel, _: Id) {
    command(object, name, name);
}
extern "C" fn key(object: Id, name: Sel, event: Id) {
    if let Some(name) = shortcut(event) {
        let name = objc::name(name.as_bytes());
        command(object, name, name);
    } else if event::units(event) == [0x1b] || event::of(event).flags.get() & flag::COMMAND != 0 && event::units(event).first().is_some_and(|&unit| unit < 0xf700) {
        view::pass(object, name, event);
    } else {
        send!(object, "interpretKeyEvents:", list::make(&[event]); ());
    }
}
extern "C" fn press(object: Id, _: Sel, event: Id) {
    let kept = of(object);
    if kept.still.get() {
        return;
    }
    objc::retain(object);
    kept.column.set(None);
    let flags = event::of(event).flags.get();
    let at = at_point(object, place_of(object, event));
    kept.edit.borrow_mut().press(at, event::of(event).clicks.get(), flags & flag::SHIFT != 0);
    redraw(object);
    app::follow(|event, _| {
        if event.is_null() || event::of(event).kind.get() != event::kind::LEFT_DRAGGED {
            return;
        }
        let at = at_point(object, place_of(object, event));
        let mut edit = kept.edit.borrow_mut();
        edit.chosen = edit.chosen.moved(at, true);
        drop(edit);
        show_head(object);
        redraw(object);
    });
    note::say("NSTextViewDidChangeSelectionNotification", object);
    objc::autorelease(object);
}
extern "C" fn begins(object: Id, _: Sel) -> bool {
    note::say("NSTextDidBeginEditingNotification", object);
    true
}
extern "C" fn ends(object: Id, _: Sel) -> bool {
    note::say("NSTextDidEndEditingNotification", object);
    true
}
extern "C" fn may_be_first(object: Id, _: Sel) -> bool {
    !of(object).still.get()
}

// What it is asked and told.

extern "C" fn string(object: Id, _: Sel) -> Id {
    look_again(object);
    text::from_units(of(object).edit.borrow().units.clone())
}
extern "C" fn set_string(object: Id, _: Sel, new: Id) {
    let count = styled::units(of(object).storage.get()).len();
    put_in(object, 0..count, &text::units(new));
    of(object).known.set(false);
    changed(object);
}
extern "C" fn storage(object: Id, _: Sel) -> Id {
    of(object).storage.get()
}
extern "C" fn layout_of(object: Id, _: Sel) -> Id {
    of(object).layout.get()
}
extern "C" fn container(object: Id, _: Sel) -> Id {
    of(object).container.get()
}
extern "C" fn writes(object: Id, _: Sel) -> bool {
    !of(object).reads.get()
}
extern "C" fn set_writes(object: Id, _: Sel, on: bool) {
    of(object).reads.set(!on);
}
extern "C" fn may_choose(object: Id, _: Sel) -> bool {
    !of(object).still.get()
}
extern "C" fn set_may_choose(object: Id, _: Sel, on: bool) {
    of(object).still.set(!on);
}
extern "C" fn delegate(object: Id, _: Sel) -> Id {
    of(object).delegate.get() as Id
}
const NOTES: &[(&str, &str)] = &[
    ("textDidChange:", "NSTextDidChangeNotification"), ("textDidBeginEditing:", "NSTextDidBeginEditingNotification"), ("textDidEndEditing:", "NSTextDidEndEditingNotification"),
    ("textViewDidChangeSelection:", "NSTextViewDidChangeSelectionNotification"),
];
extern "C" fn set_delegate(object: Id, _: Sel, new: Id) {
    app::listens(object, of(object).delegate.replace(new as usize) as Id, new, NOTES);
}
extern "C" fn font(object: Id, _: Sel) -> Id {
    let own = of(object).font.get();
    if own.is_null() { things::new_font(13., false, false, false) } else { own }
}
extern "C" fn set_font(object: Id, _: Sel, new: Id) {
    let kept = of(object);
    kept.font.set(new);
    let count = styled::units(kept.storage.get()).len();
    if count > 0 && !new.is_null() {
        send!(kept.storage.get(), "addAttribute:value:range:", text::make("NSFont"), new, Range { at: 0, count }; ());
    }
    changed(object);
}
extern "C" fn ink(object: Id, _: Sel) -> Id {
    of(object).ink.get()
}
extern "C" fn set_ink(object: Id, _: Sel, new: Id) {
    of(object).ink.set(new);
    redraw(object);
}
extern "C" fn back(object: Id, _: Sel) -> Id {
    let own = of(object).back.get();
    if own.is_null() { graph::new_colour(Colour::of(look::PAPER)) } else { own }
}
extern "C" fn set_back(object: Id, _: Sel, new: Id) {
    of(object).back.set(new);
    redraw(object);
}
extern "C" fn draws(object: Id, _: Sel) -> bool {
    !of(object).bare.get()
}
extern "C" fn set_draws(object: Id, _: Sel, on: bool) {
    of(object).bare.set(!on);
    redraw(object);
}
extern "C" fn side(object: Id, _: Sel) -> usize {
    of(object).side.get().number()
}
extern "C" fn set_side(object: Id, _: Sel, side: usize) {
    of(object).side.set(Side::of(side));
    redraw(object);
}
extern "C" fn typing(object: Id, _: Sel) -> Id {
    let kept = of(object);
    if kept.typing.get().is_null() { table::make(&[(text::make("NSFont"), font(object, core::ptr::null()))]) } else { kept.typing.get() }
}
extern "C" fn set_typing(object: Id, _: Sel, looks: Id) {
    of(object).typing.set_copy(looks);
}
extern "C" fn chosen(object: Id, _: Sel) -> Range {
    look_again(object);
    let range = of(object).edit.borrow().chosen.range();
    Range { at: range.start, count: range.len() }
}
extern "C" fn choose(object: Id, name: Sel, range: Range) {
    look_again(object);
    let count = of(object).edit.borrow().units.len();
    if range.end() > count {
        crate::found::out_of_bounds(object, name, range.end(), count);
    }
    of(object).edit.borrow_mut().chosen = Selection { anchor: range.at, head: range.end() };
    redraw(object);
    note::say("NSTextViewDidChangeSelectionNotification", object);
}
extern "C" fn bring(object: Id, _: Sel, range: Range) {
    let (n, x) = spot(object, range.end());
    let (y, height) = of(object).lines.borrow().get(n).map_or((0., 16.), |line| (line.top, line.height));
    send!(object, "scrollRectToVisible:", Rect::new(x, y, 1., height); bool);
}
macro_rules! sizes {
    ($($get:ident $set:ident $part:ident;)*) => { $(
        extern "C" fn $get(object: Id, _: Sel) -> Size {
            of(object).$part.get()
        }
        extern "C" fn $set(object: Id, _: Sel, new: Size) {
            of(object).$part.set(new);
            changed(object);
        }
    )* };
}
sizes! {
    least set_least least;
    most set_most most;
    inset set_inset inset;
}
extern "C" fn grows(object: Id, _: Sel) -> bool {
    of(object).grows.get()
}
extern "C" fn set_grows(object: Id, _: Sel, on: bool) {
    of(object).grows.set(on);
}

// Its layout and its container.

extern "C" fn part_view(object: Id, _: Sel) -> Id {
    part(object)
}
extern "C" fn part_storage(object: Id, _: Sel) -> Id {
    let view = part(object);
    if view.is_null() { view } else { of(view).storage.get() }
}
extern "C" fn part_layout(object: Id, _: Sel) -> Id {
    let view = part(object);
    if view.is_null() { view } else { of(view).layout.get() }
}
extern "C" fn used(object: Id, _: Sel, _: Id) -> Rect {
    let view = part(object);
    if view.is_null() {
        return Rect::default();
    }
    let height = height(view);
    let kept = of(view);
    let wide = kept.lines.borrow().iter().map(|one| one.line.width).fold(0., f64::max);
    Rect::new(0., 0., libm::ceil(wide + 2. * kept.padding.get()), height)
}
extern "C" fn glyph_count(object: Id, _: Sel) -> usize {
    let view = part(object);
    if view.is_null() { 0 } else { styled::units(of(view).storage.get()).len() }
}
extern "C" fn glyphs(object: Id, name: Sel, _: Id) -> Range {
    Range { at: 0, count: glyph_count(object, name) }
}
extern "C" fn line_height(_: Id, _: Sel, font: Id) -> f64 {
    let (up, down) = things::height_of(font);
    libm::ceil(up + down) + 2.
}
extern "C" fn room(object: Id, _: Sel) -> Size {
    let view = part(object);
    if view.is_null() { Size::default() } else { of(view).room.get() }
}
extern "C" fn set_room(object: Id, _: Sel, new: Size) {
    let view = part(object);
    if !view.is_null() {
        of(view).room.set(new);
        changed(view);
    }
}
extern "C" fn follows(object: Id, _: Sel) -> bool {
    let view = part(object);
    !view.is_null() && of(view).follows.get()
}
extern "C" fn set_follows(object: Id, _: Sel, on: bool) {
    let view = part(object);
    if !view.is_null() {
        of(view).follows.set(on);
        layout::needs(view);
        changed(view);
    }
}
extern "C" fn padding(object: Id, _: Sel) -> f64 {
    let view = part(object);
    if view.is_null() { 0. } else { of(view).padding.get() }
}
extern "C" fn set_padding(object: Id, _: Sel, new: f64) {
    let view = part(object);
    if !view.is_null() {
        of(view).padding.set(new);
        changed(view);
    }
}
