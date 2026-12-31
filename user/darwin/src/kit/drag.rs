//! Dragging (ADR-0585): what a view takes, `NSDraggingInfo` for what is over it, and what a
//! view gives, to the program's own windows and to the desktop's others.

use alloc::{string::String, vec::Vec};
use core::{
    cell::Cell,
    ptr::null_mut,
    sync::atomic::{AtomicIsize, Ordering::Relaxed},
};

use wolfos_cocoa::shape::{Point, Rect, Size};

use super::{Known, app, desk, holds, props, view, window};
use crate::{
    block,
    found::{self, Held, address, list, one_for_all, run, text},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};

/// NSDragOperation
const COPY: usize = 1;
const GENERIC: usize = 4;
/// What another program lets be done with what it gives: it is always a copy.
const OF_OTHERS: usize = COPY | GENERIC;

pub const FILE: &str = "public.file-url";
pub const FILES: &str = "NSFilenamesPboardType";

/// What goes from one window to another now. There is only one, as there is one pointer.
#[derive(Default)]
struct Drag {
    /// Who gives it, if this program does, and what it lets be done here and elsewhere.
    source: Known,
    session: Held,
    mask: Cell<usize>,
    /// It is over this one of the program's windows, there, and this takes it.
    window: Known,
    at: Cell<Point>,
    over: Held,
    wants: Cell<usize>,
    /// What was done with it.
    done: Cell<usize>,
    goes: Cell<bool>,
    /// It came from another program, which is told when it is let go what it is.
    guest: Cell<bool>,
    count: Cell<isize>,
    items: Cell<isize>,
}
keeps!(Drag);
/// NSDraggingSession
#[derive(Default)]
struct Session {
    form: Cell<isize>,
    leads: Cell<isize>,
    returns: Cell<bool>,
    count: Cell<isize>,
}
keeps!(Session);
/// NSDraggingItem
#[derive(Default)]
struct Item {
    what: Held,
    frame: Cell<Rect>,
    picture: Held,
    parts: Held,
}
keeps!(Item);

pub const CLASSES: &[Own] = &[
    Own { name: "WolfDrag", parent: "NSObject", keeps: keeping::<Drag>(), does: does! {
        "draggingPasteboard" board; "draggingLocation" place; "draggingSourceOperationMask" mask; "draggingSource" source; "draggingDestinationWindow" its_window; "draggingSequenceNumber" count;
        "draggedImage" found::none; "draggedImageLocation" place; "slideDraggedImageTo:" slide; "draggingFormation" zero; "setDraggingFormation:" say_number; "animatesToDestination" view::no; "setAnimatesToDestination:" say_flag;
        "numberOfValidItemsForDrop" items; "setNumberOfValidItemsForDrop:" set_items; "resetSpringLoading" block::nothing;
        "enumerateDraggingItemsWithOptions:forView:classes:searchOptions:usingBlock:" each_item;
    }, class_does: &[] },
    Own { name: "NSDraggingSession", parent: "NSObject", keeps: keeping::<Session>(), does: does! {
        "draggingPasteboard" board; "draggingLocation" session_place; "draggingSequenceNumber" session_count; "draggingFormation" form; "setDraggingFormation:" set_form; "draggingLeaderIndex" leads; "setDraggingLeaderIndex:" set_leads;
        "animatesToStartingPositionsOnCancelOrFail" returns; "setAnimatesToStartingPositionsOnCancelOrFail:" set_returns;
    }, class_does: &[] },
    Own { name: "NSDraggingItem", parent: "NSObject", keeps: keeping::<Item>(), does: does! {
        "initWithPasteboardWriter:" item_init; "item" what; "draggingFrame" item_frame; "setDraggingFrame:" item_set_frame; "setDraggingFrame:contents:" item_set_both; "imageComponentsProvider" parts; "setImageComponentsProvider:" set_parts;
    }, class_does: &[] },
];

props! { Session; form set_form form isize; leads set_leads leads isize; returns set_returns returns bool; }
holds! { Item; parts set_parts parts set_copy; }

fn it() -> &'static Drag {
    kept::<Drag>(info())
}
fn info() -> Id {
    one_for_all!("WolfDrag")
}
extern "C" fn board(_: Id, _: Sel) -> Id {
    send!(objc::class("NSPasteboard").cast(), "pasteboardWithName:", text::make(app::DRAGGED))
}
fn its_board() -> Id {
    board(null_mut(), core::ptr::null())
}
extern "C" fn place(_: Id, _: Sel) -> Point {
    it().at.get()
}
extern "C" fn mask(_: Id, _: Sel) -> usize {
    it().mask.get()
}
extern "C" fn source(_: Id, _: Sel) -> Id {
    it().source.get()
}
extern "C" fn its_window(_: Id, _: Sel) -> Id {
    it().window.get()
}
extern "C" fn count(_: Id, _: Sel) -> isize {
    it().count.get()
}
extern "C" fn items(_: Id, _: Sel) -> isize {
    it().items.get()
}
extern "C" fn set_items(_: Id, _: Sel, count: isize) {
    it().items.set(count);
}
extern "C" fn slide(_: Id, _: Sel, _: Point) {}
extern "C" fn zero(_: Id, _: Sel) -> isize {
    0
}
extern "C" fn say_number(_: Id, _: Sel, _: isize) {}
extern "C" fn say_flag(_: Id, _: Sel, _: bool) {}
extern "C" fn each_item(_: Id, _: Sel, _how: usize, _view: Id, classes: Id, options: Id, each: Id) {
    let all = send!(its_board(), "readObjectsForClasses:options:", classes, options);
    let mut stop = false;
    for (n, one) in list::items(all).into_iter().enumerate() {
        let item = objc::autorelease(send!(send!(objc::class("NSDraggingItem").cast(), "alloc"), "initWithPasteboardWriter:", one));
        block::call_three(each, item as usize, n, &raw mut stop as usize);
        if stop {
            break;
        }
    }
}
extern "C" fn session_place(_: Id, _: Sel) -> Point {
    app::mouse()
}
extern "C" fn session_count(object: Id, _: Sel) -> isize {
    kept::<Session>(object).count.get()
}
extern "C" fn item_init(object: Id, _: Sel, what: Id) -> Id {
    kept::<Item>(object).what.set(what);
    object
}
extern "C" fn what(object: Id, _: Sel) -> Id {
    kept::<Item>(object).what.get()
}
extern "C" fn item_frame(object: Id, _: Sel) -> Rect {
    kept::<Item>(object).frame.get()
}
extern "C" fn item_set_frame(object: Id, _: Sel, frame: Rect) {
    kept::<Item>(object).frame.set(frame);
}
/// WolfOS shows what is dragged itself, so a picture is only kept.
extern "C" fn item_set_both(object: Id, name: Sel, frame: Rect, picture: Id) {
    item_set_frame(object, name, frame);
    kept::<Item>(object).picture.set(picture);
}

// What is over the program's windows.

/// Who takes what is there: the innermost view that asked for one of its kinds, else the
/// window.
fn taker(of: Id, at: Point) -> Id {
    let takes = |types: Id| !types.is_null() && !send!(its_board(), "availableTypeFromArray:", types).is_null();
    let content = send!(of, "contentView");
    let mut at = if content.is_null() { content } else { send!(content, "hitTest:", at) };
    while !at.is_null() {
        if takes(view::view(at).takes.get()) {
            return at;
        }
        at = view::view(at).parent.get();
    }
    if takes(window::takes(of)) { of } else { null_mut() }
}
/// Ask what it would do, with something that has these messages.
fn asked(who: Id, enters: bool) -> usize {
    let can = if enters { send!(who, "draggingEntered:", info(); usize) } else { send!(who, "draggingUpdated:", info(); usize) };
    can & it().mask.get()
}
fn leave() {
    let own = it();
    let over = own.over.get();
    if !over.is_null() {
        objc::autorelease(objc::retain(over));
        own.over.set(null_mut());
        own.wants.set(0);
        send!(over, "draggingExited:", info(); ());
    }
    own.window.set(null_mut());
}
/// Something is over a window at `at`.
pub fn over(of: Id, at: Point, files: bool) {
    let own = it();
    if !desk::is_dragging() && !own.guest.replace(true) {
        begin(null_mut(), OF_OTHERS);
        // What it is, is told when it is let go.
        let (one, other) = if files { (FILE, FILES) } else { (app::PLAIN, app::PLAIN) };
        let kinds = [text::make(one), text::make(other)];
        send!(its_board(), "declareTypes:owner:", list::make(&kinds[..1 + usize::from(files)]), null_mut::<u8>(); isize);
    }
    own.window.set(of);
    own.at.set(at);
    let who = taker(of, at);
    if who != own.over.get() {
        leave();
        own.window.set(of);
        own.over.set(who);
        let wants = if who.is_null() { 0 } else { asked(who, true) };
        own.wants.set(wants);
    } else if !who.is_null() {
        own.wants.set(asked(who, false));
    }
    // One that closed its window meanwhile takes nothing.
    desk::accept(own.wants.get() != 0);
}
pub fn left() {
    leave();
    if it().guest.replace(false) {
        send!(its_board(), "clearContents"; isize);
    }
}
/// It is let go there.
pub fn given(of: Id, at: Point, files: bool) {
    over(of, at, files);
    let own = it();
    let (who, wants, info) = (own.over.get(), own.wants.get(), info());
    let mut done = false;
    if !who.is_null() && wants != 0 {
        objc::autorelease(objc::retain(who));
        let there = !own.guest.get() || desk::dropped().is_some_and(|text| fill(&text, files));
        if there && send!(who, "prepareForDragOperation:", info; bool) {
            done = send!(who, "performDragOperation:", info; bool);
            if done {
                send!(who, "concludeDragOperation:", info; ());
            }
        }
        send!(who, "draggingEnded:", info; ());
        own.over.set(null_mut());
        own.wants.set(0);
        own.window.set(null_mut());
    }
    own.done.set(if done { wants } else { 0 });
    desk::finish(done);
    left();
}
/// The drag board gets what another program gave.
fn fill(given: &str, files: bool) -> bool {
    let board = its_board();
    if !files {
        return send!(board, "setString:forType:", text::make(given), text::make(app::PLAIN); bool);
    }
    let class = objc::class("NSURL").cast();
    let all: Vec<Id> = given.lines().filter(|line| line.starts_with("file:")).map(|line| send!(class, "URLWithString:", text::make(line))).filter(|one| !one.is_null()).collect();
    !all.is_empty() && send!(board, "writeObjects:", list::make(&all); bool)
}

// What the program gives.

fn begin(source: Id, mask: usize) {
    static COUNT: AtomicIsize = AtomicIsize::new(0);
    let own = it();
    own.source.set(source);
    own.mask.set(mask);
    own.done.set(0);
    own.items.set(1);
    own.count.set(COUNT.fetch_add(1, Relaxed) + 1);
}
/// The files on the drag board as addresses, one a line, or its text.
fn on_board() -> (bool, String) {
    let board = its_board();
    let files = list::items(send!(board, "propertyListForType:", text::make(FILES)));
    if files.is_empty() {
        let text = send!(board, "stringForType:", text::make(app::PLAIN));
        return (false, if text.is_null() { String::new() } else { text::shown(text) });
    }
    let mut all = String::new();
    for one in files {
        all += &text::shown(send!(address::make(&text::shown(one)), "absoluteString"));
        all.push_str("\r\n");
    }
    (true, all)
}
/// Begin with what is on the drag board; false if the person holds nothing there.
fn start(of: Id, elsewhere: usize) -> bool {
    let (files, text) = on_board();
    // Others only get what they may copy.
    let gives = elsewhere & OF_OTHERS != 0 && !text.is_empty();
    let own = it();
    own.goes.set(desk::drag(of, files, gives.then_some(text)));
    if own.goes.get() {
        // Who has the pointer now hears of the button, not this program.
        app::let_go();
        window::let_go(of);
    }
    own.goes.get()
}
/// It was let go, over somebody who took it or not.
pub fn ended(given: bool) {
    let own = it();
    let (source, session) = (own.source.get(), own.session.get());
    let done = match own.done.replace(0) {
        0 if given => COPY,
        done => done,
    };
    left();
    own.goes.set(false);
    own.source.set(null_mut());
    if !session.is_null() {
        objc::autorelease(objc::retain(session));
        own.session.set(null_mut());
        if objc::responds(source, sel!("draggingSession:endedAtPoint:operation:")) {
            send!(source, "draggingSession:endedAtPoint:operation:", session, app::mouse(), done; ());
        }
    } else {
        own.done.set(done);
    }
}
pub extern "C" fn begin_session(object: Id, _: Sel, items: Id, _event: Id, source: Id) -> Id {
    let session = objc::autorelease(objc::new("NSDraggingSession"));
    let board = its_board();
    send!(board, "clearContents"; isize);
    let all: Vec<Id> = list::items(items).into_iter().map(|one| send!(one, "item")).filter(|one| !one.is_null()).collect();
    send!(board, "writeObjects:", list::make(&all); bool);
    begin_with(object, session, source);
    session
}
/// Begin a session with what is on the board.
pub fn begin_with(object: Id, session: Id, source: Id) {
    let mask = |context: isize| send!(source, "draggingSession:sourceOperationMaskForDraggingContext:", session, context; usize);
    let (elsewhere, here) = if objc::responds(source, sel!("draggingSession:sourceOperationMaskForDraggingContext:")) { (mask(0), mask(1)) } else { (0, usize::MAX) };
    begin(source, here);
    let own = it();
    own.items.set(list::items(send!(its_board(), "pasteboardItems")).len() as isize);
    let its = kept::<Session>(session);
    its.count.set(own.count.get());
    its.returns.set(true);
    own.session.set(session);
    if objc::responds(source, sel!("draggingSession:willBeginAtPoint:")) {
        send!(source, "draggingSession:willBeginAtPoint:", session, app::mouse(); ());
    }
    if !start(view::view(object).window.get(), elsewhere) {
        ended(false);
    }
}
/// The older way: what is dragged is on the board, and this is over when it was let go.
fn drag_until_done(of: Id, source: Id) {
    let mask = |local: bool| if objc::responds(source, sel!("draggingSourceOperationMaskForLocal:")) { send!(source, "draggingSourceOperationMaskForLocal:", local; usize) } else { OF_OTHERS };
    let (elsewhere, here) = (mask(false), mask(true));
    begin(source, here);
    let own = it();
    objc::autorelease(objc::retain(source));
    if start(of, elsewhere) {
        while own.goes.get() {
            objc::pooled(|| run::turn(f64::INFINITY));
        }
    }
    let done = own.done.replace(0);
    if objc::responds(source, sel!("draggedImage:endedAt:operation:")) {
        send!(source, "draggedImage:endedAt:operation:", null_mut::<u8>(), app::mouse(), done; ());
    }
    own.source.set(null_mut());
}
pub extern "C" fn drag_image(object: Id, _: Sel, _image: Id, _at: Point, _off: Size, _event: Id, _board: Id, source: Id, _back: bool) {
    let of = if objc::is_kind(object, objc::class("NSWindow")) { object } else { view::view(object).window.get() };
    drag_until_done(of, source);
}
pub extern "C" fn drag_file(object: Id, _: Sel, path: Id, _from: Rect, _back: bool, _event: Id) -> bool {
    let board = its_board();
    send!(board, "clearContents"; isize);
    if path.is_null() || !send!(board, "writeObjects:", list::make(&[address::make(&text::shown(path))]); bool) {
        return false;
    }
    drag_until_done(view::view(object).window.get(), object);
    true
}

// What views and windows do that say nothing of it themselves.

/// A window's delegate may answer for it.
fn stands_in(object: Id, name: Sel) -> Id {
    if !objc::is_kind(object, objc::class("NSWindow")) {
        return null_mut();
    }
    let who = send!(object, "delegate");
    if objc::responds(who, name) { who } else { null_mut() }
}
pub extern "C" fn entered(object: Id, name: Sel, info: Id) -> usize {
    let who = stands_in(object, name);
    if who.is_null() { 0 } else { send!(who, "draggingEntered:", info; usize) }
}
pub extern "C" fn updated(object: Id, name: Sel, info: Id) -> usize {
    let who = stands_in(object, name);
    if who.is_null() { it().wants.get() } else { send!(who, "draggingUpdated:", info; usize) }
}
pub extern "C" fn exited(object: Id, name: Sel, info: Id) {
    let who = stands_in(object, name);
    if !who.is_null() {
        send!(who, "draggingExited:", info; ());
    }
}
pub extern "C" fn prepare(object: Id, name: Sel, info: Id) -> bool {
    let who = stands_in(object, name);
    who.is_null() || send!(who, "prepareForDragOperation:", info; bool)
}
pub extern "C" fn perform(object: Id, name: Sel, info: Id) -> bool {
    let who = stands_in(object, name);
    !who.is_null() && send!(who, "performDragOperation:", info; bool)
}
pub extern "C" fn conclude(object: Id, name: Sel, info: Id) {
    let who = stands_in(object, name);
    if !who.is_null() {
        send!(who, "concludeDragOperation:", info; ());
    }
}
pub extern "C" fn over_now(object: Id, name: Sel, info: Id) {
    let who = stands_in(object, name);
    if !who.is_null() {
        send!(who, "draggingEnded:", info; ());
    }
}
/// The paths of the files on a drag's board.
pub fn paths(info: Id) -> Vec<Id> {
    list::items(send!(send!(info, "draggingPasteboard"), "propertyListForType:", text::make(FILES)))
}
