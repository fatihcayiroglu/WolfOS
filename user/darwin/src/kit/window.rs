//! `NSWindow`: its picture, which the window server shows, its menu bar, and
//! where the keys and the pointer go in it.

use alloc::vec::Vec;
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use super::{app, event, event::kind, layout, look, menu, table, view};
use crate::{
    found::{Held, note, number, text},
    graph,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send, send_struct},
};
use wolfos_cocoa::{
    paint::{Area, Canvas, Colour},
    shape::{Matrix, Point, Rect, Size},
};

/// What the screen of WolfLinux' windows has.
pub const SCREEN: Size = Size { width: 1024., height: 768. };
/// How high the bar with the menus is. It is of the frame, as macOS' title is.
pub const BAR: f64 = 26.;

#[derive(Default)]
pub struct Window {
    /// The server's number while it is seen.
    pub shown: Cell<u32>,
    frame: Cell<Rect>,
    pub has_bar: Cell<bool>,
    style: Cell<usize>,
    content: Held,
    title: Held,
    delegate: Cell<usize>,
    first: Cell<usize>,
    initial: Cell<usize>,
    back: Held,
    least: Cell<Size>,
    most: Cell<Option<Size>>,
    keeps_closed: Cell<bool>,
    /// In the window's places.
    dirty: Cell<Option<Rect>>,
    needs_layout: Cell<bool>,
    lays_out: Cell<bool>,
    canvas: RefCell<Canvas>,
    context: Held,
    /// Who has a button that is held.
    pressed: Cell<usize>,
    /// What lies over all of it, drawn last.
    pub menus: RefCell<Vec<menu::Shown>>,
    pub open: Cell<Option<usize>>,
    number: Cell<i64>,
    level: Cell<i64>,
    says_moves: Cell<bool>,
    default: Held,
}
keeps!(Window);

pub const CLASSES: &[Own] = &[
    Own { name: "NSWindow", parent: "NSResponder", keeps: keeping::<Window>(), does: does! {
        "init" init_plain; "initWithContentRect:styleMask:backing:defer:" init; "initWithContentRect:styleMask:backing:defer:screen:" init; "dealloc" end;
        "frame" frame; "setFrame:display:" set_frame; "setFrame:display:animate:" set_frame; "setFrameOrigin:" set_at; "setFrameTopLeftPoint:" set_top_left; "setContentSize:" set_size;
        "contentRectForFrameRect:" content_rect; "frameRectForContentRect:" frame_rect; "contentLayoutRect" content_layout; "center" center; "cascadeTopLeftFromPoint:" cascade;
        "contentView" content; "setContentView:" set_content; "title" title; "setTitle:" set_title; "delegate" delegate; "setDelegate:" set_delegate; "styleMask" style; "setStyleMask:" set_style;
        "makeKeyAndOrderFront:" show_front; "orderFront:" order_front; "orderFrontRegardless" order_front; "orderBack:" order_front; "orderOut:" order_out; "makeKeyWindow" make_key;
        "makeMainWindow" crate::block::nothing; "close" close; "performClose:" ask_close; "isVisible" is_visible; "isKeyWindow" is_key; "isMainWindow" is_key; "canBecomeKeyWindow" can_be_key;
        "canBecomeMainWindow" can_be_key; "becomeKeyWindow" become_key; "resignKeyWindow" resign_key; "isMiniaturized" super::no; "isZoomed" super::no; "firstResponder" first;
        "makeFirstResponder:" make_first; "setInitialFirstResponder:" set_initial; "initialFirstResponder" initial; "backgroundColor" back; "setBackgroundColor:" set_back;
        "isReleasedWhenClosed" is_released; "setReleasedWhenClosed:" set_released; "minSize" least; "setMinSize:" set_least; "contentMinSize" least; "setContentMinSize:" set_least; "setMaxSize:" set_most;
        "setContentMaxSize:" set_most; "sendEvent:" send_event; "nextResponder" next; "convertRectToScreen:" rect_to_screen; "convertRectFromScreen:" rect_from_screen;
        "convertPointToScreen:" point_to_screen; "convertPointFromScreen:" point_from_screen; "convertBaseToScreen:" point_to_screen; "convertScreenToBase:" point_from_screen;
        "mouseLocationOutsideOfEventStream" pointer; "setAcceptsMouseMovedEvents:" set_moves; "acceptsMouseMovedEvents" moves; "displayIfNeeded" display; "display" display_all;
        "setViewsNeedDisplay:" needs_display; "layoutIfNeeded" lay_out_now; "windowNumber" number; "screen" screen; "backingScaleFactor" one; "level" level; "setLevel:" set_level;
        "isOpaque" super::yes; "alphaValue" one; "hasShadow" super::yes; "undoManager" super::nil; "selectNextKeyView:" next_key; "selectPreviousKeyView:" previous_key;
        "setDefaultButtonCell:" set_default; "defaultButtonCell" default; "performKeyEquivalent:" key_equivalent; "keyDown:" key_down; "nextEventMatchingMask:" next_event;
        "isExcludedFromWindowsMenu" super::no; "setCollectionBehavior:" super::ignored; "collectionBehavior" no_number; "occlusionState" occlusion; "attachedSheet" super::nil; "sheetParent" super::nil;
        "isSheet" super::no; "invalidateCursorRectsForView:" super::ignored; "setRestorable:" super::ignored; "setTabbingMode:" super::ignored; "fieldEditor:forObject:" no_editor;
        "endEditingFor:" super::ignored; "minFrameWidth" no_width; "inLiveResize" super::no; "isMovable" super::yes; "convertRectToBacking:" view::same_rect; "convertRectFromBacking:" view::same_rect;
        "recalculateKeyViewLoop" crate::block::nothing; "setAutorecalculatesKeyViewLoop:" super::ignored; "childWindows" super::nil; "parentWindow" super::nil;
        // The person moves windows and makes them large, at the frame that WolfOS gives them.
        "toggleFullScreen:" super::ignored; "zoom:" super::ignored; "performZoom:" super::ignored; "miniaturize:" super::ignored; "performMiniaturize:" super::ignored;
        "deminiaturize:" super::ignored; "performWindowDragWithEvent:" super::ignored;
    }, class_does: does! {
        "contentRectForFrameRect:styleMask:" class_content; "frameRectForContentRect:styleMask:" class_content;
    } },
    Own { name: "NSPanel", parent: "NSWindow", keeps: None, does: does! { "setFloatingPanel:" super::ignored; "setBecomesKeyOnlyIfNeeded:" super::ignored; "setWorksWhenModal:" super::ignored; "cancelOperation:" ask_close; }, class_does: &[] },
    Own { name: "NSScreen", parent: "NSObject", keeps: None, does: does! {
        "frame" screen_frame; "visibleFrame" screen_frame; "backingScaleFactor" one; "convertRectToBacking:" view::same_rect; "convertRectFromBacking:" view::same_rect; "deviceDescription" described;
        "localizedName" screen_name;
    }, class_does: does! { "mainScreen" screen; "screens" screens; "deepestScreen" screen; } },
];

pub fn of(window: Id) -> &'static Window {
    kept::<Window>(window)
}
extern "C" fn init_plain(object: Id, _: Sel) -> Id {
    send!(object, "initWithContentRect:styleMask:backing:defer:", Rect::new(0., 0., 100., 100.), 0usize, 2usize, false)
}
extern "C" fn init(object: Id, _: Sel, content: Rect, style: usize, _: usize, _: bool) -> Id {
    let kept = of(object);
    kept.style.set(style);
    kept.has_bar.set(wants_bar(object));
    kept.number.set(app::add_window(object));
    kept.frame.set(frame_for(object, content));
    kept.context.set(objc::autorelease(objc::create(objc::class("CGContext"), 0)));
    kept.title.set(text::make(""));
    let new = objc::autorelease(send!(send!(objc::class("NSView").cast::<u8>(), "alloc"), "initWithFrame:", Rect { at: Point::default(), size: content.size }));
    set_content(object, sel!("setContentView:"), new);
    object
}
extern "C" fn end(object: Id, name: Sel) {
    hide(object);
    app::remove_window(object);
    let content = of(object).content.get();
    if !content.is_null() {
        view::tell_window(content, null_mut());
    }
    objc::plain_dealloc(object, name);
}
/// The program's menus are in all its windows that have a title.
fn wants_bar(window: Id) -> bool {
    of(window).style.get() & 1 != 0 && !objc::is_kind(window, objc::class("NSPanel")) && app::has_menus()
}
/// The program has other menus now.
pub fn bar_changed(window: Id) {
    let (old, new) = (of(window).has_bar.get(), wants_bar(window));
    if old != new {
        let size = content_size(window);
        of(window).has_bar.set(new);
        of(window).frame.set(Rect { size: Size { width: size.width, height: size.height + bar(window) }, ..of(window).frame.get() });
    }
    dirty_all(window);
}
fn bar(window: Id) -> f64 {
    if of(window).has_bar.get() { BAR } else { 0. }
}
fn frame_for(window: Id, content: Rect) -> Rect {
    Rect::new(content.at.x, content.at.y, content.size.width.max(1.), content.size.height.max(1.) + bar(window))
}
fn content_size(window: Id) -> Size {
    let size = of(window).frame.get().size;
    Size { width: size.width, height: size.height - bar(window) }
}
extern "C" fn frame(object: Id, _: Sel) -> Rect {
    of(object).frame.get()
}
extern "C" fn content_rect(object: Id, _: Sel, frame: Rect) -> Rect {
    Rect::new(frame.at.x, frame.at.y, frame.size.width, frame.size.height - bar(object))
}
extern "C" fn frame_rect(object: Id, _: Sel, content: Rect) -> Rect {
    frame_for(object, content)
}
extern "C" fn class_content(_: Id, _: Sel, r: Rect, _: usize) -> Rect {
    r
}
extern "C" fn content_layout(object: Id, _: Sel) -> Rect {
    Rect { at: Point::default(), size: content_size(object) }
}
extern "C" fn set_frame(object: Id, _: Sel, to: Rect, _: bool) {
    let moved = of(object).frame.get().at != to.at;
    of(object).frame.set(Rect { at: to.at, size: of(object).frame.get().size });
    resize(object, to.size);
    if moved {
        note::say("NSWindowDidMoveNotification", object);
    }
}
extern "C" fn set_at(object: Id, _: Sel, to: Point) {
    of(object).frame.set(Rect { at: to, size: of(object).frame.get().size });
}
extern "C" fn set_top_left(object: Id, _: Sel, to: Point) {
    let size = of(object).frame.get().size;
    of(object).frame.set(Rect { at: Point { x: to.x, y: to.y - size.height }, size });
}
extern "C" fn cascade(_: Id, _: Sel, from: Point) -> Point {
    Point { x: from.x + 20., y: from.y - 20. }
}
extern "C" fn center(object: Id, _: Sel) {
    let size = of(object).frame.get().size;
    of(object).frame.set(Rect { at: Point { x: libm::floor((SCREEN.width - size.width) / 2.), y: libm::floor((SCREEN.height - size.height) / 2.) }, size });
}
extern "C" fn set_size(object: Id, _: Sel, to: Size) {
    resize(object, Size { width: to.width, height: to.height + bar(object) });
}
/// To a size of the whole frame, whose upper edge stays.
pub fn resize(window: Id, to: Size) {
    let kept = of(window);
    let now = kept.frame.get();
    let mut to = Size { width: libm::round(to.width).clamp(1., 4096.), height: libm::round(to.height).clamp(1. + bar(window), 4096.) };
    if let Some(most) = kept.most.get() {
        to = Size { width: to.width.min(most.width.max(1.)), height: to.height.min(most.height.max(1.) + bar(window)) };
    }
    if now.size == to {
        return;
    }
    kept.frame.set(Rect { at: Point { x: now.at.x, y: now.top() - to.height }, size: to });
    let content = kept.content.get();
    if !content.is_null() {
        send!(content, "setFrame:", Rect { at: Point::default(), size: content_size(window) }; ());
    }
    kept.needs_layout.set(true);
    dirty_all(window);
    lay_out(window);
    note::say("NSWindowDidResizeNotification", window);
}
extern "C" fn content(object: Id, _: Sel) -> Id {
    of(object).content.get()
}
extern "C" fn set_content(object: Id, _: Sel, new: Id) {
    let kept = of(object);
    let old = kept.content.get();
    if old == new {
        return;
    }
    if !old.is_null() {
        view::tell_window(old, null_mut());
    }
    kept.content.set(new);
    if !new.is_null() {
        send!(new, "removeFromSuperview"; ());
        view::of(new).tied.set(false);
        send!(new, "setFrame:", Rect { at: Point::default(), size: content_size(object) }; ());
        view::tell_window(new, object);
    }
    needs_layout(object);
    dirty_all(object);
}
extern "C" fn title(object: Id, _: Sel) -> Id {
    of(object).title.get()
}
extern "C" fn set_title(object: Id, _: Sel, title: Id) {
    of(object).title.set_copy(title);
    if of(object).shown.get() != 0 {
        app::desk(|desk| desk.title(of(object).shown.get(), &text::shown(title)));
    }
}
extern "C" fn delegate(object: Id, _: Sel) -> Id {
    of(object).delegate.get() as Id
}
const NOTES: &[(&str, &str)] = &[
    ("windowWillClose:", "NSWindowWillCloseNotification"), ("windowDidResize:", "NSWindowDidResizeNotification"), ("windowDidMove:", "NSWindowDidMoveNotification"),
    ("windowDidBecomeKey:", "NSWindowDidBecomeKeyNotification"), ("windowDidResignKey:", "NSWindowDidResignKeyNotification"), ("windowDidBecomeMain:", "NSWindowDidBecomeMainNotification"),
    ("windowDidResignMain:", "NSWindowDidResignMainNotification"),
];
extern "C" fn set_delegate(object: Id, _: Sel, new: Id) {
    app::listens(object, of(object).delegate.replace(new as usize) as Id, new, NOTES);
}
extern "C" fn style(object: Id, _: Sel) -> usize {
    of(object).style.get()
}
extern "C" fn set_style(object: Id, _: Sel, style: usize) {
    of(object).style.set(style);
    bar_changed(object);
}
extern "C" fn back(object: Id, _: Sel) -> Id {
    of(object).back.get()
}
extern "C" fn set_back(object: Id, _: Sel, new: Id) {
    of(object).back.set(new);
    dirty_all(object);
}
extern "C" fn is_released(object: Id, _: Sel) -> bool {
    !of(object).keeps_closed.get()
}
extern "C" fn set_released(object: Id, _: Sel, on: bool) {
    of(object).keeps_closed.set(!on);
}
extern "C" fn least(object: Id, _: Sel) -> Size {
    of(object).least.get()
}
extern "C" fn set_least(object: Id, _: Sel, size: Size) {
    of(object).least.set(size);
}
extern "C" fn set_most(object: Id, _: Sel, size: Size) {
    of(object).most.set((size.width > 0. && size.height > 0.).then_some(size));
}
extern "C" fn number(object: Id, _: Sel) -> i64 {
    of(object).number.get()
}
extern "C" fn no_number(_: Id, _: Sel) -> usize {
    0
}
extern "C" fn level(object: Id, _: Sel) -> i64 {
    of(object).level.get()
}
extern "C" fn set_level(object: Id, _: Sel, level: i64) {
    of(object).level.set(level);
}
extern "C" fn one(_: Id, _: Sel) -> f64 {
    1.
}
extern "C" fn no_width(_: Id, _: Sel) -> f64 {
    0.
}
extern "C" fn no_editor(_: Id, _: Sel, _: bool, _: Id) -> Id {
    null_mut()
}

// Where it is. The server does not say, so this is where the program put it.

pub fn to_screen(window: Id, at: Point) -> Point {
    let frame = of(window).frame.get();
    Point { x: frame.at.x + at.x, y: frame.at.y + at.y }
}
extern "C" fn point_to_screen(object: Id, _: Sel, p: Point) -> Point {
    to_screen(object, p)
}
extern "C" fn point_from_screen(object: Id, _: Sel, p: Point) -> Point {
    let frame = of(object).frame.get();
    Point { x: p.x - frame.at.x, y: p.y - frame.at.y }
}
extern "C" fn rect_to_screen(object: Id, _: Sel, r: Rect) -> Rect {
    Rect { at: to_screen(object, r.at), size: r.size }
}
extern "C" fn rect_from_screen(object: Id, name: Sel, r: Rect) -> Rect {
    Rect { at: point_from_screen(object, name, r.at), size: r.size }
}
extern "C" fn pointer(object: Id, _: Sel) -> Point {
    let state = app::state();
    if state.under == object { state.at } else { Point { x: -1., y: -1. } }
}
extern "C" fn screen(_: Id, _: Sel) -> Id {
    crate::found::one_for_all!("NSScreen")
}
extern "C" fn screens(object: Id, name: Sel) -> Id {
    crate::found::list::make(&[screen(object, name)])
}
extern "C" fn screen_frame(_: Id, _: Sel) -> Rect {
    Rect { at: Point::default(), size: SCREEN }
}
extern "C" fn screen_name(_: Id, _: Sel) -> Id {
    text::make("WolfOS")
}
extern "C" fn described(_: Id, _: Sel) -> Id {
    crate::found::table::make(&[(text::make("NSScreenNumber"), number::whole(1))])
}
extern "C" fn occlusion(object: Id, _: Sel) -> usize {
    if of(object).shown.get() != 0 { 2 } else { 0 }
}

// Drawing and showing.

pub fn dirty(window: Id, part: Rect) {
    let kept = of(window);
    let part = part.common(&Rect { at: Point::default(), size: kept.frame.get().size });
    if !part.is_empty() {
        kept.dirty.set(Some(kept.dirty.get().map_or(part, |known| known.both(&part))));
    }
}
pub fn dirty_all(window: Id) {
    dirty(window, Rect { at: Point::default(), size: of(window).frame.get().size });
}
pub fn needs_layout(window: Id) {
    if !window.is_null() {
        of(window).needs_layout.set(true);
    }
}
/// Put the views where constraints have them, and make the window as large as
/// they need.
pub fn lay_out(window: Id) {
    if window.is_null() {
        return;
    }
    let kept = of(window);
    if kept.lays_out.replace(true) {
        return;
    }
    for _ in 0..8 {
        if !kept.needs_layout.replace(false) {
            break;
        }
        let content = kept.content.get();
        if !content.is_null()
            && let Some(size) = layout::lay_out(content, kept.least.get())
        {
            resize(window, Size { width: size.width, height: size.height + bar(window) });
            kept.needs_layout.set(true);
        } else {
            objc::pooled(|| table::fill_all(window));
        }
    }
    kept.needs_layout.set(false);
    kept.lays_out.set(false);
}
extern "C" fn lay_out_now(object: Id, _: Sel) {
    lay_out(object);
}
/// Draw what has to be, and let the server have it.
pub fn show(window: Id) {
    if window.is_null() || of(window).shown.get() == 0 {
        return;
    }
    lay_out(window);
    let kept = of(window);
    let Some(part) = kept.dirty.take() else { return };
    let size = kept.frame.get().size;
    let mut canvas = kept.canvas.take();
    let mut part = part;
    if (canvas.width, canvas.height) != (size.width as usize, size.height as usize) {
        let Some(new) = Canvas::new(size.width as usize, size.height as usize) else { return };
        canvas = new;
        part = Rect { at: Point::default(), size };
    }
    let (x, y) = (libm::floor(part.at.x), libm::floor(part.at.y));
    let part = Rect::new(x, y, libm::ceil(part.right()) - x, libm::ceil(part.top()) - y);
    let context = kept.context.get();
    let place = graph::of(context);
    place.begin(canvas, Matrix { a: 1., b: 0., c: 0., d: -1., tx: 0., ty: size.height });
    place.clip_rect(part);
    let back = kept.back.get();
    place.fill_rect(part, if back.is_null() { Colour::of(look::GROUND) } else { graph::colour_of(back) });
    let content = kept.content.get();
    if !content.is_null() {
        objc::pooled(|| view::draw(content, context));
    }
    if kept.has_bar.get() {
        menu::draw_bar(window, context, Rect::new(0., size.height - BAR, size.width, BAR));
    }
    menu::draw_open(window, context);
    let canvas = place.end();
    let area = Area::new(part.at.x as i32, (size.height - part.top()) as i32, part.right() as i32, (size.height - part.at.y) as i32);
    let mut taken = true;
    app::desk(|desk| taken = desk.show(kept.shown.get(), &canvas, area));
    kept.canvas.replace(canvas);
    if !taken {
        // The server says when it has taken the last one.
        dirty(window, part);
    }
}
extern "C" fn display(object: Id, _: Sel) {
    show(object);
}
extern "C" fn display_all(object: Id, _: Sel) {
    dirty_all(object);
    show(object);
}
extern "C" fn needs_display(object: Id, _: Sel, on: bool) {
    if on {
        dirty_all(object);
    }
}
extern "C" fn is_visible(object: Id, _: Sel) -> bool {
    of(object).shown.get() != 0
}
extern "C" fn order_front(object: Id, _: Sel) {
    let kept = of(object);
    if kept.shown.get() == 0 {
        lay_out(object);
        let title = text::shown(kept.title.get());
        app::desk(|desk| kept.shown.set(desk.open(&title)));
        dirty_all(object);
        if kept.first.get() == 0 {
            choose_first(object);
        }
    }
    app::in_front(object);
    show(object);
}
fn choose_first(window: Id) {
    let mut to = of(window).initial.get() as Id;
    if to.is_null() {
        let mut all = Vec::new();
        let content = of(window).content.get();
        if !content.is_null() {
            view::with_keys(content, &mut all);
        }
        to = all.first().copied().unwrap_or(null_mut());
    }
    if !to.is_null() {
        send!(window, "makeFirstResponder:", to; bool);
    }
}
extern "C" fn show_front(object: Id, name: Sel, _: Id) {
    order_front(object, name);
    make_key(object, name);
}
fn hide(window: Id) {
    let shown = of(window).shown.replace(0);
    if shown != 0 {
        app::lost_window(window);
        app::desk(|desk| desk.close(shown));
    }
}
extern "C" fn order_out(object: Id, _: Sel, _: Id) {
    hide(object);
}
extern "C" fn ask_close(object: Id, _: Sel, _: Id) {
    let delegate = of(object).delegate.get() as Id;
    let may = if objc::responds(delegate, sel!("windowShouldClose:")) {
        send!(delegate, "windowShouldClose:", object; bool)
    } else if objc::responds(object, sel!("windowShouldClose:")) {
        send!(object, "windowShouldClose:", object; bool)
    } else {
        true
    };
    if may {
        send!(object, "close"; ());
    }
}
extern "C" fn close(object: Id, _: Sel) {
    objc::retain(object);
    let was = of(object).shown.get() != 0;
    note::say("NSWindowWillCloseNotification", object);
    hide(object);
    if !of(object).keeps_closed.get() {
        objc::autorelease(object);
    }
    if was {
        app::closed_one();
    }
    objc::autorelease(object);
}

// The keys.

extern "C" fn is_key(object: Id, _: Sel) -> bool {
    app::state().key == object
}
extern "C" fn can_be_key(_: Id, _: Sel) -> bool {
    true
}
extern "C" fn make_key(object: Id, _: Sel) {
    app::set_key(object);
}
extern "C" fn become_key(object: Id, _: Sel) {
    note::say("NSWindowDidBecomeKeyNotification", object);
    note::say("NSWindowDidBecomeMainNotification", object);
    redraw_first(object);
}
extern "C" fn resign_key(object: Id, _: Sel) {
    note::say("NSWindowDidResignKeyNotification", object);
    note::say("NSWindowDidResignMainNotification", object);
    redraw_first(object);
}
fn redraw_first(window: Id) {
    let first = of(window).first.get() as Id;
    if view::is_view(first) {
        view::redraw(first);
    }
}
pub fn first_of(window: Id) -> Id {
    let first = of(window).first.get() as Id;
    if first.is_null() { window } else { first }
}
extern "C" fn first(object: Id, _: Sel) -> Id {
    first_of(object)
}
extern "C" fn make_first(object: Id, _: Sel, new: Id) -> bool {
    let kept = of(object);
    let old = kept.first.get() as Id;
    if old == new {
        return true;
    }
    if !old.is_null() && !send!(old, "resignFirstResponder"; bool) {
        return false;
    }
    redraw_first(object);
    kept.first.set(0);
    if new.is_null() || new == object {
        return true;
    }
    if !send!(new, "acceptsFirstResponder"; bool) || !send!(new, "becomeFirstResponder"; bool) {
        return false;
    }
    kept.first.set(new as usize);
    redraw_first(object);
    true
}
/// A view is no more in this window.
pub fn forget(window: Id, view: Id) {
    let kept = of(window);
    if kept.first.get() == view as usize {
        kept.first.set(0);
    }
    if kept.pressed.get() == view as usize {
        kept.pressed.set(0);
    }
    if kept.initial.get() == view as usize {
        kept.initial.set(0);
    }
}
extern "C" fn set_initial(object: Id, _: Sel, view: Id) {
    of(object).initial.set(view as usize);
}
extern "C" fn initial(object: Id, _: Sel) -> Id {
    of(object).initial.get() as Id
}
extern "C" fn next(_: Id, _: Sel) -> Id {
    app::shared()
}
fn step(window: Id, by: isize) {
    let content = of(window).content.get();
    let now = of(window).first.get() as Id;
    let set = if by > 0 && view::is_view(now) { send!(now, "nextKeyView") } else { null_mut() };
    let mut all = Vec::new();
    if !content.is_null() {
        view::with_keys(content, &mut all);
    }
    let to = if !set.is_null() && all.contains(&set) {
        set
    } else if all.is_empty() {
        return;
    } else {
        let at = all.iter().position(|&one| one == now).map_or(if by > 0 { 0 } else { all.len() - 1 }, |n| (n as isize + by).rem_euclid(all.len() as isize) as usize);
        all[at]
    };
    send!(window, "makeFirstResponder:", to; bool);
    send!(to, "scrollRectToVisible:", view::bounds_of(to); bool);
}
extern "C" fn next_key(object: Id, _: Sel, _: Id) {
    step(object, 1);
}
extern "C" fn previous_key(object: Id, _: Sel, _: Id) {
    step(object, -1);
}
extern "C" fn set_default(object: Id, _: Sel, cell: Id) {
    of(object).default.set(cell);
}
extern "C" fn default(object: Id, _: Sel) -> Id {
    of(object).default.get()
}
extern "C" fn key_equivalent(object: Id, _: Sel, event: Id) -> bool {
    let content = of(object).content.get();
    !content.is_null() && send!(content, "performKeyEquivalent:", event; bool)
}
/// What nobody in it wanted.
extern "C" fn key_down(object: Id, _: Sel, event: Id) {
    match event::units(event).first() {
        Some(9 | 0x19) => step(object, if event::of(event).flags.get() & event::flag::SHIFT != 0 { -1 } else { 1 }),
        Some(0x0d | 0x1b | 3) => {
            if !send!(object, "performKeyEquivalent:", event; bool) && objc::responds(object, sel!("cancelOperation:")) && event::units(event) == [0x1b] {
                send!(object, "cancelOperation:", object; ());
            }
        }
        _ => {}
    }
}
extern "C" fn set_moves(object: Id, _: Sel, on: bool) {
    of(object).says_moves.set(on);
}
extern "C" fn moves(object: Id, _: Sel) -> bool {
    of(object).says_moves.get()
}
extern "C" fn next_event(_: Id, _: Sel, mask: usize) -> Id {
    app::next(mask, f64::INFINITY, true)
}

/// Who is there: the view, if it is in the content.
fn under(window: Id, at: Point) -> Id {
    let content = of(window).content.get();
    if content.is_null() { content } else { send!(content, "hitTest:", at) }
}
extern "C" fn send_event(object: Id, _: Sel, event: Id) {
    let kept = of(object);
    let what = event::of(event);
    let at = what.at.get();
    match what.kind.get() {
        kind::LEFT_DOWN | kind::RIGHT_DOWN | kind::OTHER_DOWN => {
            if kept.has_bar.get() && at.y >= kept.frame.get().size.height - BAR {
                menu::press_bar(object, at);
                return;
            }
            let to = under(object, at);
            if to.is_null() {
                return;
            }
            kept.pressed.set(to as usize);
            if what.kind.get() == kind::LEFT_DOWN {
                let first = kept.first.get() as Id;
                if first != to && send!(to, "acceptsFirstResponder"; bool) {
                    send!(object, "makeFirstResponder:", to; bool);
                }
                send!(to, "mouseDown:", event; ());
            } else if what.kind.get() == kind::RIGHT_DOWN {
                send!(to, "rightMouseDown:", event; ());
            } else {
                send!(to, "otherMouseDown:", event; ());
            }
        }
        kind::LEFT_UP | kind::RIGHT_UP | kind::OTHER_UP | kind::LEFT_DRAGGED | kind::RIGHT_DRAGGED | kind::OTHER_DRAGGED => {
            let to = kept.pressed.get() as Id;
            match what.kind.get() {
                kind::LEFT_UP => send!(to, "mouseUp:", event; ()),
                kind::RIGHT_UP => send!(to, "rightMouseUp:", event; ()),
                kind::OTHER_UP => send!(to, "otherMouseUp:", event; ()),
                kind::LEFT_DRAGGED => send!(to, "mouseDragged:", event; ()),
                kind::RIGHT_DRAGGED => send!(to, "rightMouseDragged:", event; ()),
                _ => send!(to, "otherMouseDragged:", event; ()),
            }
            if app::state().buttons == 0 {
                kept.pressed.set(0);
            }
            track(object, event, Some(at), app::state().buttons != 0);
        }
        kind::MOVED => {
            track(object, event, Some(at), false);
            if kept.says_moves.get() {
                send!(first_of(object), "mouseMoved:", event; ());
            }
        }
        kind::SCROLL => send!(under(object, at), "scrollWheel:", event; ()),
        kind::KEY_DOWN => send!(first_of(object), "keyDown:", event; ()),
        kind::KEY_UP => send!(first_of(object), "keyUp:", event; ()),
        kind::HELD => send!(first_of(object), "flagsChanged:", event; ()),
        _ => {}
    }
}
pub fn track(window: Id, event: Id, at: Option<Point>, dragging: bool) {
    let content = of(window).content.get();
    if !content.is_null() {
        view::track(content, event, at, dragging);
    }
}
/// The whole frame, as the server sees it: from above.
pub fn from_server(window: Id, x: f64, y: f64) -> Point {
    Point { x, y: of(window).frame.get().size.height - y }
}
pub fn size_of(window: Id) -> Size {
    send_struct!(window, "frame"; Rect).size
}
