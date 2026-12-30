//! `NSResponder` and `NSView`: what is in a window, each in its parent.

use alloc::vec::Vec;
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use super::{event, event::flag, layout, look, things, window};
use crate::{
    found::{Held, list, note, perform, text},
    graph,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send, send_struct},
};
use wolfos_cocoa::{
    paint::Colour,
    shape::{Matrix, Point, Rect, Size},
};

pub struct View {
    pub frame: Cell<Rect>,
    pub from: Cell<Point>,
    /// Not kept by us: whoever has us has them.
    pub parent: Cell<Id>,
    pub window: Cell<Id>,
    pub children: RefCell<Vec<Id>>,
    pub hidden: Cell<bool>,
    pub mask: Cell<usize>,
    /// It goes where constraints say, and not where its frame was set to.
    pub tied: Cell<bool>,
    /// A row of a table: what is in it is laid out by itself.
    pub apart: Cell<bool>,
    pub ties: RefCell<Vec<Id>>,
    pub areas: RefCell<Vec<Id>>,
    pub hug: Cell<[f32; 2]>,
    pub resist: Cell<[f32; 2]>,
    tag: Cell<i64>,
    tip: Held,
    menu: Held,
    name: Held,
    says_frame: Cell<bool>,
    says_bounds: Cell<bool>,
    next: Cell<Id>,
}
impl Default for View {
    fn default() -> Self {
        Self {
            frame: Cell::default(),
            from: Cell::default(),
            parent: Cell::new(null_mut()),
            window: Cell::new(null_mut()),
            children: RefCell::default(),
            hidden: Cell::new(false),
            mask: Cell::new(0),
            tied: Cell::new(false),
            apart: Cell::new(false),
            ties: RefCell::default(),
            areas: RefCell::default(),
            hug: Cell::new([250.; 2]),
            resist: Cell::new([750.; 2]),
            tag: Cell::new(0),
            tip: Held::default(),
            menu: Held::default(),
            name: Held::default(),
            says_frame: Cell::new(false),
            says_bounds: Cell::new(false),
            next: Cell::new(null_mut()),
        }
    }
}
keeps!(View);
#[derive(Default)]
struct Responder {
    next: Cell<usize>,
}
keeps!(Responder);
#[derive(Default)]
struct Tracking {
    rect: Cell<Rect>,
    options: Cell<usize>,
    owner: Cell<usize>,
    info: Held,
    inside: Cell<bool>,
}
keeps!(Tracking);

pub const CLASSES: &[Own] = &[
    Own { name: "NSResponder", parent: "NSObject", keeps: keeping::<Responder>(), does: does! {
        "nextResponder" next; "setNextResponder:" set_next; "acceptsFirstResponder" super::no; "becomeFirstResponder" super::yes; "resignFirstResponder" super::yes;
        "mouseDown:" pass; "mouseUp:" pass; "mouseDragged:" pass; "mouseMoved:" pass; "mouseEntered:" pass; "mouseExited:" pass; "rightMouseDown:" pass; "rightMouseUp:" pass;
        "rightMouseDragged:" pass; "otherMouseDown:" pass; "otherMouseUp:" pass; "otherMouseDragged:" pass; "scrollWheel:" pass; "keyDown:" pass; "keyUp:" pass; "flagsChanged:" pass;
        "cursorUpdate:" pass; "performKeyEquivalent:" no_key; "tryToPerform:with:" attempt; "interpretKeyEvents:" interpret; "doCommandBySelector:" command; "insertText:" pass;
        "noResponderFor:" super::ignored; "undoManager" super::nil; "validRequestorForSendType:returnType:" super::nil;
    }, class_does: &[] },
    Own { name: "NSTrackingArea", parent: "NSObject", keeps: keeping::<Tracking>(), does: does! {
        "initWithRect:options:owner:userInfo:" tracking_init; "rect" tracking_rect; "options" tracking_options; "owner" tracking_owner; "userInfo" tracking_info;
    }, class_does: &[] },
    Own { name: "NSView", parent: "NSResponder", keeps: keeping::<View>(), does: does! {
        "init" init_plain; "initWithFrame:" init; "dealloc" end; "frame" frame; "setFrame:" set_frame; "setFrameSize:" set_size; "setFrameOrigin:" set_at; "bounds" bounds; "setBoundsOrigin:" set_from;
        "isFlipped" super::no; "superview" parent; "window" window_of; "subviews" children; "setSubviews:" set_children; "addSubview:" add; "addSubview:positioned:relativeTo:" add_at;
        "removeFromSuperview" remove; "removeFromSuperviewWithoutNeedingDisplay" remove; "replaceSubview:with:" replace; "didAddSubview:" super::ignored; "willRemoveSubview:" super::ignored;
        "viewWillMoveToWindow:" super::ignored; "viewDidMoveToWindow" crate::block::nothing; "viewWillMoveToSuperview:" super::ignored; "viewDidMoveToSuperview" crate::block::nothing;
        "isDescendantOf:" is_inside; "ancestorSharedWithView:" shared; "isHidden" hidden; "setHidden:" set_hidden; "isHiddenOrHasHiddenAncestor" hidden_at_all; "nextResponder" next_of_view;
        "viewDidHide" crate::block::nothing; "viewDidUnhide" crate::block::nothing;
        "drawRect:" draw_nothing; "setNeedsDisplay:" needs; "setNeedsDisplayInRect:" needs_in; "needsDisplay" super::no; "display" display; "displayIfNeeded" display; "displayRect:" needs_in;
        "isOpaque" super::no; "canDraw" can_draw; "visibleRect" visible; "lockFocus" super::view::lock; "unlockFocus" super::view::unlock; "needsToDrawRect:" needs_that;
        "convertPoint:fromView:" point_from; "convertPoint:toView:" point_to; "convertSize:fromView:" size_same; "convertSize:toView:" size_same; "convertRect:fromView:" rect_from;
        "convertRect:toView:" rect_to; "convertRectToBacking:" same_rect; "convertRectFromBacking:" same_rect; "convertPointToBacking:" same_point; "convertPointFromBacking:" same_point;
        "convertSizeToBacking:" same_size; "convertSizeFromBacking:" same_size;
        "hitTest:" hit; "mouse:inRect:" mouse_in; "acceptsFirstMouse:" accepts_first; "autoresizingMask" mask; "setAutoresizingMask:" set_mask; "autoresizesSubviews" super::yes;
        "setAutoresizesSubviews:" super::ignored; "resizeSubviewsWithOldSize:" resize_children; "resizeWithOldSuperviewSize:" resize; "inLiveResize" super::no;
        "addTrackingArea:" add_area; "removeTrackingArea:" remove_area; "trackingAreas" areas; "updateTrackingAreas" crate::block::nothing; "tag" tag; "setTag:" set_tag; "viewWithTag:" with_tag;
        "toolTip" tip; "setToolTip:" set_tip; "menu" menu; "setMenu:" set_menu; "menuForEvent:" menu_for; "rightMouseDown:" right_down; "identifier" name; "setIdentifier:" set_name;
        "performKeyEquivalent:" key_equivalent; "setPostsFrameChangedNotifications:" set_says_frame; "setPostsBoundsChangedNotifications:" set_says_bounds;
        "nextKeyView" next_key; "setNextKeyView:" set_next_key; "nextValidKeyView" next_key; "canBecomeKeyView" can_be_key; "scrollRectToVisible:" scroll_to; "scrollPoint:" scroll_point;
        "enclosingScrollView" scroller; "setWantsLayer:" super::ignored; "wantsLayer" super::no; "layer" super::nil; "setWantsBestResolutionOpenGLSurface:" super::ignored;
        "layout" crate::block::nothing; "setFocusRingType:" super::ignored; "registerForDraggedTypes:" super::ignored; "unregisterDraggedTypes" crate::block::nothing; "focusRingType" no_ring;
        "addConstraint:" layout::add; "addConstraints:" layout::add_all; "removeConstraint:" layout::remove; "removeConstraints:" layout::remove_all; "constraints" layout::all;
        "translatesAutoresizingMaskIntoConstraints" layout::is_free; "setTranslatesAutoresizingMaskIntoConstraints:" layout::set_free; "intrinsicContentSize" layout::no_size;
        "invalidateIntrinsicContentSize" layout::changed; "setNeedsLayout:" layout::set_needs; "needsLayout" super::no; "layoutSubtreeIfNeeded" layout::now; "fittingSize" layout::fitting;
        "setNeedsUpdateConstraints:" layout::set_needs; "updateConstraints" crate::block::nothing; "updateConstraintsForSubtreeIfNeeded" crate::block::nothing;
        "contentHuggingPriorityForOrientation:" layout::hugs; "setContentHuggingPriority:forOrientation:" layout::set_hugs; "contentCompressionResistancePriorityForOrientation:" layout::resists;
        "setContentCompressionResistancePriority:forOrientation:" layout::set_resists; "baselineOffsetFromBottom" layout::no_baseline; "alignmentRectInsets" layout::no_insets;
        "leadingAnchor" layout::anchor::<5>; "trailingAnchor" layout::anchor::<6>; "leftAnchor" layout::anchor::<1>; "rightAnchor" layout::anchor::<2>; "topAnchor" layout::anchor::<3>;
        "bottomAnchor" layout::anchor::<4>; "widthAnchor" layout::anchor::<7>; "heightAnchor" layout::anchor::<8>; "centerXAnchor" layout::anchor::<9>; "centerYAnchor" layout::anchor::<10>;
        "lastBaselineAnchor" layout::anchor::<11>; "firstBaselineAnchor" layout::anchor::<12>;
    }, class_does: does! { "requiresConstraintBasedLayout" super::no; "focusView" super::nil; } },
];

// Who gets a message when one does not want it.

extern "C" fn next(object: Id, _: Sel) -> Id {
    kept::<Responder>(object).next.get() as Id
}
extern "C" fn set_next(object: Id, _: Sel, next: Id) {
    kept::<Responder>(object).next.set(next as usize);
}
pub extern "C" fn pass(object: Id, name: Sel, what: Id) {
    let next = send!(object, "nextResponder");
    if !next.is_null() {
        perform(next, name, name, what, null_mut());
    }
}
extern "C" fn no_key(_: Id, _: Sel, _: Id) -> bool {
    false
}
extern "C" fn attempt(object: Id, _: Sel, name: Sel, with: Id) -> bool {
    let mut object = object;
    while !object.is_null() {
        if objc::responds(object, name) {
            perform(object, name, name, with, null_mut());
            return true;
        }
        object = send!(object, "nextResponder");
    }
    false
}
pub extern "C" fn command(object: Id, _: Sel, name: Sel) {
    if objc::responds(object, name) {
        perform(object, name, name, null_mut(), null_mut());
    } else {
        send!(send!(object, "nextResponder"), "doCommandBySelector:", name; ());
    }
}
/// What a key does in a text, by its flags; what writes something is inserted.
extern "C" fn interpret(object: Id, _: Sel, events: Id) {
    for one in list::items(events) {
        let units = event::units(one);
        let flags = event::of(one).flags.get();
        let (shift, word, line) = (flags & flag::SHIFT != 0, flags & flag::OPTION != 0, flags & flag::COMMAND != 0);
        let name: Option<&str> = match units.first() {
            Some(0x0d | 0x03) => Some("insertNewline:"),
            Some(0x09 | 0x19) => Some(if shift { "insertBacktab:" } else { "insertTab:" }),
            Some(0x1b) => Some("cancelOperation:"),
            Some(0x7f | 0x08) => Some(if word || line { "deleteWordBackward:" } else { "deleteBackward:" }),
            Some(0xf728) => Some(if word || line { "deleteWordForward:" } else { "deleteForward:" }),
            Some(0xf702) => Some(match (word || line, shift) {
                (false, false) => "moveLeft:",
                (false, true) => "moveLeftAndModifySelection:",
                (true, false) => "moveWordLeft:",
                (true, true) => "moveWordLeftAndModifySelection:",
            }),
            Some(0xf703) => Some(match (word || line, shift) {
                (false, false) => "moveRight:",
                (false, true) => "moveRightAndModifySelection:",
                (true, false) => "moveWordRight:",
                (true, true) => "moveWordRightAndModifySelection:",
            }),
            Some(0xf700) => Some(if shift { "moveUpAndModifySelection:" } else { "moveUp:" }),
            Some(0xf701) => Some(if shift { "moveDownAndModifySelection:" } else { "moveDown:" }),
            Some(0xf729) => Some(match (line, shift) {
                (false, false) => "moveToBeginningOfLine:",
                (false, true) => "moveToBeginningOfLineAndModifySelection:",
                (true, false) => "moveToBeginningOfDocument:",
                (true, true) => "moveToBeginningOfDocumentAndModifySelection:",
            }),
            Some(0xf72b) => Some(match (line, shift) {
                (false, false) => "moveToEndOfLine:",
                (false, true) => "moveToEndOfLineAndModifySelection:",
                (true, false) => "moveToEndOfDocument:",
                (true, true) => "moveToEndOfDocumentAndModifySelection:",
            }),
            Some(0xf72c) => Some("pageUp:"),
            Some(0xf72d) => Some("pageDown:"),
            Some(0xf700..=0xf8ff) | None => None,
            _ if line => None,
            Some(_) => {
                send!(object, "insertText:", text::from_units(units); ());
                None
            }
        };
        if let Some(name) = name {
            send!(object, "doCommandBySelector:", objc::name(name.as_bytes()); ());
        }
    }
}

// A view and its place.

pub fn of(view: Id) -> &'static View {
    kept::<View>(view)
}
pub fn is_view(object: Id) -> bool {
    objc::is_kind(object, objc::class("NSView"))
}
extern "C" fn init_plain(object: Id, _: Sel) -> Id {
    send!(object, "initWithFrame:", Rect::default())
}
extern "C" fn init(object: Id, _: Sel, frame: Rect) -> Id {
    of(object).frame.set(frame);
    object
}
/// Every view that has more to do at its end does this last.
pub extern "C" fn end(object: Id, name: Sel) {
    let kept = of(object);
    super::app::forget_view(object);
    for child in kept.children.take() {
        of(child).parent.set(null_mut());
        tell_window(child, null_mut());
        objc::release(child);
    }
    for one in kept.ties.take().into_iter().chain(kept.areas.take()) {
        objc::release(one);
    }
    objc::plain_dealloc(object, name);
}
extern "C" fn frame(object: Id, _: Sel) -> Rect {
    of(object).frame.get()
}
extern "C" fn set_frame(object: Id, _: Sel, to: Rect) {
    let now = of(object).frame.get();
    if to.at != now.at {
        send!(object, "setFrameOrigin:", to.at; ());
    }
    if to.size != now.size {
        send!(object, "setFrameSize:", to.size; ());
    }
}
extern "C" fn set_at(object: Id, _: Sel, to: Point) {
    let kept = of(object);
    let now = kept.frame.get();
    if now.at == to {
        return;
    }
    redraw(object);
    kept.frame.set(Rect { at: to, size: now.size });
    redraw(object);
    said_frame(object);
}
pub extern "C" fn set_size(object: Id, _: Sel, to: Size) {
    let kept = of(object);
    let now = kept.frame.get();
    let to = Size { width: to.width.max(0.), height: to.height.max(0.) };
    if now.size == to {
        return;
    }
    redraw(object);
    kept.frame.set(Rect { at: now.at, size: to });
    send!(object, "resizeSubviewsWithOldSize:", now.size; ());
    if !kept.areas.borrow().is_empty() {
        send!(object, "updateTrackingAreas"; ());
    }
    redraw(object);
    said_frame(object);
    super::holders::document_changed(object);
}
fn said_frame(object: Id) {
    if of(object).says_frame.get() {
        note::say("NSViewFrameDidChangeNotification", object);
    }
}
pub fn bounds_of(view: Id) -> Rect {
    let kept = of(view);
    Rect { at: kept.from.get(), size: kept.frame.get().size }
}
extern "C" fn bounds(object: Id, _: Sel) -> Rect {
    bounds_of(object)
}
pub extern "C" fn set_from(object: Id, _: Sel, to: Point) {
    let kept = of(object);
    if kept.from.replace(to) != to {
        redraw(object);
        if kept.says_bounds.get() {
            note::say("NSViewBoundsDidChangeNotification", object);
        }
    }
}
extern "C" fn set_says_frame(object: Id, _: Sel, on: bool) {
    of(object).says_frame.set(on);
}
extern "C" fn set_says_bounds(object: Id, _: Sel, on: bool) {
    of(object).says_bounds.set(on);
}
pub fn flipped(view: Id) -> bool {
    !view.is_null() && send!(view, "isFlipped"; bool)
}
/// From a view's own places to its parent's.
pub fn to_parent(view: Id) -> Matrix {
    let (frame, from) = (of(view).frame.get(), of(view).from.get());
    if flipped(view) == flipped(of(view).parent.get()) {
        Matrix::move_by(frame.at.x - from.x, frame.at.y - from.y)
    } else {
        Matrix { a: 1., b: 0., c: 0., d: -1., tx: frame.at.x - from.x, ty: frame.top() + from.y }
    }
}
/// And to the window's.
pub fn to_window(mut view: Id) -> Matrix {
    let mut all = Matrix::SAME;
    while !view.is_null() {
        all = all.then(&to_parent(view));
        view = of(view).parent.get();
    }
    all
}
/// From one view's places to another's; null is the window.
fn between(from: Id, to: Id) -> Matrix {
    to_window(from).then(&to_window(to).back().unwrap_or(Matrix::SAME))
}
extern "C" fn point_from(object: Id, _: Sel, p: Point, other: Id) -> Point {
    between(other, object).of(p)
}
extern "C" fn point_to(object: Id, _: Sel, p: Point, other: Id) -> Point {
    between(object, other).of(p)
}
extern "C" fn rect_from(object: Id, _: Sel, r: Rect, other: Id) -> Rect {
    between(other, object).of_rect(r)
}
extern "C" fn rect_to(object: Id, _: Sel, r: Rect, other: Id) -> Rect {
    between(object, other).of_rect(r)
}
extern "C" fn size_same(_: Id, _: Sel, size: Size, _: Id) -> Size {
    size
}
// A point is one pixel.
pub extern "C" fn same_rect(_: Id, _: Sel, r: Rect) -> Rect {
    r
}
extern "C" fn same_point(_: Id, _: Sel, p: Point) -> Point {
    p
}
extern "C" fn same_size(_: Id, _: Sel, s: Size) -> Size {
    s
}
/// Where an event was, for a view.
pub fn place_of(view: Id, event: Id) -> Point {
    between(null_mut(), view).of(event::of(event).at.get())
}

// Parents and children.

extern "C" fn parent(object: Id, _: Sel) -> Id {
    of(object).parent.get()
}
extern "C" fn window_of(object: Id, _: Sel) -> Id {
    of(object).window.get()
}
pub fn children_of(view: Id) -> Vec<Id> {
    of(view).children.borrow().clone()
}
extern "C" fn children(object: Id, _: Sel) -> Id {
    list::make(&children_of(object))
}
extern "C" fn set_children(object: Id, _: Sel, all: Id) {
    let all = list::items(all);
    for old in children_of(object) {
        if !all.contains(&old) {
            send!(old, "removeFromSuperview"; ());
        }
    }
    for new in all {
        send!(object, "addSubview:", new; ());
    }
}
extern "C" fn add(object: Id, _: Sel, child: Id) {
    put_in(object, child, None);
}
/// 1 above, -1 below another one or, without one, all.
extern "C" fn add_at(object: Id, _: Sel, child: Id, how: i64, other: Id) {
    let place = {
        let all = of(object).children.borrow();
        let all: Vec<Id> = all.iter().copied().filter(|&one| one != child).collect();
        let at = all.iter().position(|&one| one == other);
        if how < 0 { at.unwrap_or(0) } else { at.map_or(all.len(), |n| n + 1) }
    };
    put_in(object, child, Some(place));
}
fn put_in(object: Id, child: Id, place: Option<usize>) {
    if child.is_null() || child == object {
        return;
    }
    objc::retain(child);
    if !of(child).parent.get().is_null() {
        send!(child, "removeFromSuperview"; ());
    }
    send!(child, "viewWillMoveToSuperview:", object; ());
    let kept = of(object);
    {
        let mut all = kept.children.borrow_mut();
        let place = place.unwrap_or(all.len()).min(all.len());
        all.insert(place, child);
    }
    of(child).parent.set(object);
    tell_window(child, kept.window.get());
    send!(child, "viewDidMoveToSuperview"; ());
    send!(object, "didAddSubview:", child; ());
    layout::needs(object);
    redraw(child);
}
/// It and all in it are in a window now, or in none.
pub fn tell_window(view: Id, window: Id) {
    let kept = of(view);
    if kept.window.get() == window {
        return;
    }
    send!(view, "viewWillMoveToWindow:", window; ());
    let before = kept.window.replace(window);
    if !before.is_null() {
        window::forget(before, view);
    }
    for child in children_of(view) {
        tell_window(child, window);
    }
    send!(view, "viewDidMoveToWindow"; ());
}
extern "C" fn remove(object: Id, _: Sel) {
    let kept = of(object);
    let parent = kept.parent.get();
    if parent.is_null() {
        return;
    }
    redraw(object);
    send!(object, "viewWillMoveToSuperview:", null_mut::<u8>(); ());
    send!(parent, "willRemoveSubview:", object; ());
    layout::left(parent, object);
    layout::needs(parent);
    of(parent).children.borrow_mut().retain(|&one| one != object);
    kept.parent.set(null_mut());
    tell_window(object, null_mut());
    send!(object, "viewDidMoveToSuperview"; ());
    objc::autorelease(object);
}
extern "C" fn replace(object: Id, name: Sel, old: Id, new: Id) {
    let place = of(object).children.borrow().iter().position(|&one| one == old);
    remove(old, name);
    put_in(object, new, place);
}
pub fn inside(mut view: Id, outer: Id) -> bool {
    while !view.is_null() {
        if view == outer {
            return true;
        }
        view = of(view).parent.get();
    }
    false
}
extern "C" fn is_inside(object: Id, _: Sel, other: Id) -> bool {
    inside(object, other)
}
pub extern "C" fn shared(object: Id, _: Sel, other: Id) -> Id {
    let mut one = object;
    while !one.is_null() && !inside(other, one) {
        one = of(one).parent.get();
    }
    one
}
extern "C" fn next_of_view(object: Id, _: Sel) -> Id {
    let set = kept::<Responder>(object).next.get() as Id;
    if !set.is_null() {
        return set;
    }
    let parent = of(object).parent.get();
    if parent.is_null() { of(object).window.get() } else { parent }
}
extern "C" fn hidden(object: Id, _: Sel) -> bool {
    of(object).hidden.get()
}
extern "C" fn set_hidden(object: Id, _: Sel, on: bool) {
    redraw(object);
    if of(object).hidden.replace(on) != on {
        if on {
            send!(object, "viewDidHide"; ());
        } else {
            send!(object, "viewDidUnhide"; ());
        }
    }
    redraw(object);
}
pub fn is_seen(mut view: Id) -> bool {
    while !view.is_null() {
        if of(view).hidden.get() {
            return false;
        }
        view = of(view).parent.get();
    }
    true
}
extern "C" fn hidden_at_all(object: Id, _: Sel) -> bool {
    !is_seen(object)
}
extern "C" fn tag(object: Id, _: Sel) -> i64 {
    of(object).tag.get()
}
extern "C" fn set_tag(object: Id, _: Sel, tag: i64) {
    of(object).tag.set(tag);
}
extern "C" fn with_tag(object: Id, _: Sel, tag: i64) -> Id {
    if send!(object, "tag"; i64) == tag {
        return object;
    }
    children_of(object).into_iter().map(|child| send!(child, "viewWithTag:", tag)).find(|found| !found.is_null()).unwrap_or(null_mut())
}
extern "C" fn tip(object: Id, _: Sel) -> Id {
    of(object).tip.get()
}
extern "C" fn set_tip(object: Id, _: Sel, tip: Id) {
    of(object).tip.set_copy(tip);
}
extern "C" fn name(object: Id, _: Sel) -> Id {
    of(object).name.get()
}
extern "C" fn set_name(object: Id, _: Sel, name: Id) {
    of(object).name.set_copy(name);
}
extern "C" fn menu(object: Id, _: Sel) -> Id {
    of(object).menu.get()
}
extern "C" fn set_menu(object: Id, _: Sel, menu: Id) {
    of(object).menu.set(menu);
}
extern "C" fn menu_for(object: Id, _: Sel, _: Id) -> Id {
    send!(object, "menu")
}
extern "C" fn right_down(object: Id, name: Sel, event: Id) {
    let menu = send!(object, "menuForEvent:", event);
    if menu.is_null() {
        pass(object, name, event);
    } else {
        super::menu::pop_up(menu, event, object);
    }
}

// Sizes without constraints: what of the room a view gets when its parent grows.

extern "C" fn mask(object: Id, _: Sel) -> usize {
    of(object).mask.get()
}
extern "C" fn set_mask(object: Id, _: Sel, mask: usize) {
    of(object).mask.set(mask);
}
extern "C" fn resize_children(object: Id, _: Sel, old: Size) {
    for child in children_of(object) {
        if !of(child).tied.get() {
            send!(child, "resizeWithOldSuperviewSize:", old; ());
        }
    }
}
extern "C" fn resize(object: Id, _: Sel, old: Size) {
    let kept = of(object);
    let (mask, frame, new) = (kept.mask.get(), kept.frame.get(), of(kept.parent.get()).frame.get().size);
    if mask == 0 {
        return;
    }
    // Before it, itself and after it: which of them may change.
    let share = |bits: usize, at: f64, size: f64, more: f64| {
        let count = f64::from((bits & 7).count_ones());
        if count == 0. {
            return (at, size);
        }
        let one = more / count;
        (if bits & 1 != 0 { at + one } else { at }, if bits & 2 != 0 { size + one } else { size })
    };
    let (x, width) = share(mask, frame.at.x, frame.size.width, new.width - old.width);
    let (y, height) = share(mask >> 3, frame.at.y, frame.size.height, new.height - old.height);
    send!(object, "setFrame:", Rect::new(x, y, width, height); ());
}

// Drawing.

extern "C" fn draw_nothing(_: Id, _: Sel, _: Rect) {}
/// All of it has to be drawn again.
pub fn redraw(view: Id) {
    redraw_in(view, bounds_of(view));
}
pub fn redraw_in(view: Id, part: Rect) {
    let window = of(view).window.get();
    if !window.is_null() {
        window::dirty(window, to_window(view).of_rect(part));
    }
}
extern "C" fn needs(object: Id, _: Sel, on: bool) {
    if on {
        redraw(object);
    }
}
extern "C" fn needs_in(object: Id, _: Sel, part: Rect) {
    redraw_in(object, part);
}
extern "C" fn needs_that(_: Id, _: Sel, _: Rect) -> bool {
    true
}
extern "C" fn display(object: Id, name: Sel) {
    if objc::shown(name) == "display" {
        redraw(object);
    }
    window::show(of(object).window.get());
}
extern "C" fn can_draw(object: Id, _: Sel) -> bool {
    !of(object).window.get().is_null() && is_seen(object)
}
/// What of it one could see, if nothing is before it.
pub fn seen_part(view: Id) -> Rect {
    let mut part = bounds_of(view);
    let mut one = view;
    loop {
        let parent = of(one).parent.get();
        if of(one).hidden.get() {
            return Rect::default();
        }
        if parent.is_null() {
            return part;
        }
        part = part.common(&between(parent, view).of_rect(bounds_of(parent)));
        one = parent;
    }
}
extern "C" fn visible(object: Id, _: Sel) -> Rect {
    seen_part(object)
}
/// Draw it and all in it where the context can be drawn on.
pub fn draw(view: Id, context: Id) {
    if of(view).hidden.get() {
        return;
    }
    let place = graph::of(context);
    place.save();
    place.move_by(&to_parent(view));
    place.clip_rect(bounds_of(view));
    let part = place.seen().common(&bounds_of(view));
    if !part.is_empty() {
        place.save();
        let depth = place.depth();
        things::drawing(context, flipped(view), || send!(view, "drawRect:", part; ()));
        // A program may forget to take back what it saved.
        while place.depth() >= depth {
            place.restore();
        }
        for child in children_of(view) {
            draw(child, context);
        }
    }
    place.restore();
}
// Drawing at any time, outside of `drawRect:`, is not there.
pub extern "C" fn lock(_: Id, _: Sel) {
    crate::found::raise("NSInternalInconsistencyException", "lockFocus is not there: draw in drawRect:.");
}
pub extern "C" fn unlock(_: Id, _: Sel) {}
/// The colour behind a control.
pub fn ink(on: bool) -> Colour {
    Colour::of(if on { look::INK } else { look::OFF })
}

// Where the pointer is.

/// The place is the parent's.
extern "C" fn hit(object: Id, _: Sel, at: Point) -> Id {
    let kept = of(object);
    if kept.hidden.get() || !kept.frame.get().has(at) {
        return null_mut();
    }
    let own = to_parent(object).back().map_or(at, |back| back.of(at));
    children_of(object).into_iter().rev().map(|child| send!(child, "hitTest:", own)).find(|found| !found.is_null()).unwrap_or(object)
}
extern "C" fn mouse_in(_: Id, _: Sel, p: Point, r: Rect) -> bool {
    r.has(p)
}
extern "C" fn accepts_first(_: Id, _: Sel, _: Id) -> bool {
    false
}
extern "C" fn tracking_init(object: Id, _: Sel, rect: Rect, options: usize, owner: Id, info: Id) -> Id {
    let kept = kept::<Tracking>(object);
    kept.rect.set(rect);
    kept.options.set(options);
    kept.owner.set(owner as usize);
    kept.info.set(info);
    object
}
extern "C" fn tracking_rect(object: Id, _: Sel) -> Rect {
    kept::<Tracking>(object).rect.get()
}
extern "C" fn tracking_options(object: Id, _: Sel) -> usize {
    kept::<Tracking>(object).options.get()
}
extern "C" fn tracking_owner(object: Id, _: Sel) -> Id {
    kept::<Tracking>(object).owner.get() as Id
}
extern "C" fn tracking_info(object: Id, _: Sel) -> Id {
    kept::<Tracking>(object).info.get()
}
extern "C" fn add_area(object: Id, _: Sel, area: Id) {
    if !area.is_null() && !of(object).areas.borrow().contains(&area) {
        of(object).areas.borrow_mut().push(objc::retain(area));
    }
}
extern "C" fn remove_area(object: Id, _: Sel, area: Id) {
    let mut all = of(object).areas.borrow_mut();
    if let Some(at) = all.iter().position(|&one| one == area) {
        all.remove(at);
        drop(all);
        objc::autorelease(area);
    }
}
extern "C" fn areas(object: Id, _: Sel) -> Id {
    let all = of(object).areas.borrow().clone();
    list::make(&all)
}
/// Tell all areas of a view and those in it where the pointer is, None if it is
/// not in the window.
pub fn track(view: Id, event: Id, at: Option<Point>, dragging: bool) {
    let areas = of(view).areas.borrow().clone();
    for area in areas {
        let kept = kept::<Tracking>(area);
        let options = kept.options.get();
        if dragging && options & 0x400 == 0 {
            continue;
        }
        let rect = if options & 0x200 != 0 { seen_part(view) } else { kept.rect.get() };
        let inside = at.is_some_and(|at| rect.has(between(null_mut(), view).of(at)) && seen_part(view).has(between(null_mut(), view).of(at)));
        let owner = kept.owner.get() as Id;
        let was = kept.inside.replace(inside);
        if inside != was && options & 1 != 0 {
            let new = event::new(if inside { event::kind::ENTERED } else { event::kind::EXITED });
            let from = event::of(event);
            event::of(new).at.set(from.at.get());
            event::of(new).flags.set(from.flags.get());
            event::of(new).window.set(from.window.get());
            if inside {
                send!(owner, "mouseEntered:", new; ());
            } else {
                send!(owner, "mouseExited:", new; ());
            }
        }
        if inside && !dragging && options & 2 != 0 {
            send!(owner, "mouseMoved:", event; ());
        }
    }
    for child in children_of(view) {
        track(child, event, at, dragging);
    }
}

// Keys.

extern "C" fn key_equivalent(object: Id, _: Sel, event: Id) -> bool {
    children_of(object).into_iter().any(|child| !of(child).hidden.get() && send!(child, "performKeyEquivalent:", event; bool))
}
extern "C" fn next_key(object: Id, _: Sel) -> Id {
    of(object).next.get()
}
extern "C" fn set_next_key(object: Id, _: Sel, next: Id) {
    of(object).next.set(next);
}
extern "C" fn can_be_key(object: Id, _: Sel) -> bool {
    is_seen(object) && !of(object).window.get().is_null() && send!(object, "acceptsFirstResponder"; bool)
}
/// All that may have the keys, in the order they are read.
pub fn with_keys(view: Id, into: &mut Vec<Id>) {
    if of(view).hidden.get() {
        return;
    }
    if can_be_key(view, sel!("canBecomeKeyView")) {
        into.push(view);
    }
    let mut all = children_of(view);
    let place = |&child: &Id| {
        let frame = of(child).frame.get();
        let y = if flipped(view) { frame.at.y } else { -frame.top() };
        ((y / 8.) as i64, frame.at.x as i64)
    };
    all.sort_by_key(place);
    for child in all {
        with_keys(child, into);
    }
}
extern "C" fn no_ring(_: Id, _: Sel) -> usize {
    1
}

// Scrolling.

extern "C" fn scroller(object: Id, _: Sel) -> Id {
    let mut one = of(object).parent.get();
    while !one.is_null() && !objc::is_kind(one, objc::class("NSScrollView")) {
        one = of(one).parent.get();
    }
    one
}
extern "C" fn scroll_to(object: Id, name: Sel, part: Rect) -> bool {
    let clip = clip_of(object);
    if clip.is_null() {
        return false;
    }
    let part = rect_to(object, name, part, clip);
    let now = bounds_of(clip);
    let near = |from: f64, size: f64, at: f64, room: f64| if from < at || size > room { from } else { at.max(from + size - room) };
    let to = Point { x: near(part.at.x, part.size.width, now.at.x, now.size.width), y: near(part.at.y, part.size.height, now.at.y, now.size.height) };
    super::holders::scroll(clip, to)
}
extern "C" fn scroll_point(object: Id, name: Sel, at: Point) {
    let clip = clip_of(object);
    if !clip.is_null() {
        super::holders::scroll(clip, point_to(object, name, at, clip));
    }
}
fn clip_of(view: Id) -> Id {
    let mut one = of(view).parent.get();
    while !one.is_null() && !objc::is_kind(one, objc::class("NSClipView")) {
        one = of(one).parent.get();
    }
    one
}
/// Where a view is in the window.
pub fn frame_in_window(view: Id) -> Rect {
    to_window(view).of_rect(bounds_of(view))
}
/// How large it wants to be, -1 for what it does not care about.
pub fn wants(view: Id) -> Size {
    send!(view, "intrinsicContentSize"; Size)
}
pub fn frame_of(view: Id) -> Rect {
    send_struct!(view, "frame"; Rect)
}
