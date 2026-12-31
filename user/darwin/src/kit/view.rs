//! `NSResponder` and `NSView`: areas in a window, one in the other, each with
//! places of its own.

use alloc::vec::Vec;
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use wolfos_cocoa::shape::{Matrix, Point, Rect, Size};

use super::{Known, colour, drag, holds, layout, props, window};
use crate::{
    block, draw,
    found::{Held, list},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};

#[derive(Default)]
struct Responder {
    next: Known,
}
keeps!(Responder);

pub struct View {
    pub parent: Known,
    pub children: RefCell<Vec<Id>>,
    pub frame: Cell<Rect>,
    /// The place its lower left corner has for what is in it.
    pub from: Cell<Point>,
    pub hidden: Cell<bool>,
    pub window: Known,
    pub rules: RefCell<Vec<Id>>,
    /// How much it wants to be no larger and no smaller than what is in it,
    /// across and up.
    pub hug: [Cell<f32>; 2],
    pub resist: [Cell<f32>; 2],
    /// `NSAutoresizingMaskOptions`, and whether its frame is what counts.
    pub mask: Cell<usize>,
    pub by_frame: Cell<bool>,
    /// How far it stays from its parent's edges, if that is what it does: left,
    /// top, right, bottom.
    pub inside: Cell<Option<[f64; 4]>>,
    pub resizes: Cell<bool>,
    pub areas: RefCell<Vec<Id>>,
    pub name: Held,
    pub tip: Held,
    pub tag: Cell<isize>,
    ring: Cell<usize>,
    next_key: Known,
    /// Its frame may change without anyone hearing of it.
    quiet: Cell<bool>,
    /// The kinds of what may be let go over it.
    pub takes: Held,
}
impl Default for View {
    fn default() -> Self {
        Self {
            parent: Known::default(),
            children: RefCell::default(),
            frame: Cell::default(),
            from: Cell::default(),
            hidden: Cell::default(),
            window: Known::default(),
            rules: RefCell::default(),
            hug: [const { Cell::new(250.) }; 2],
            resist: [const { Cell::new(750.) }; 2],
            mask: Cell::default(),
            by_frame: Cell::new(true),
            quiet: Cell::default(),
            inside: Cell::default(),
            resizes: Cell::new(true),
            areas: RefCell::default(),
            name: Held::default(),
            tip: Held::default(),
            tag: Cell::new(-1),
            ring: Cell::default(),
            next_key: Known::default(),
            takes: Held::default(),
        }
    }
}
impl View {
    /// Whether it shows that it has the keyboard.
    pub fn next_ring(&self) -> bool {
        self.ring.get() != 1
    }
}
impl Drop for View {
    fn drop(&mut self) {
        for child in self.children.take() {
            view(child).parent.set(null_mut());
            enter(child, null_mut());
            objc::release(child);
        }
        for one in self.rules.take().into_iter().chain(self.areas.take()) {
            objc::release(one);
        }
    }
}
keeps!(View);
#[derive(Default)]
pub struct Area {
    pub place: Cell<Rect>,
    pub how: Cell<usize>,
    pub owner: Known,
    pub info: Held,
    pub is_in: Cell<bool>,
}
keeps!(Area);

pub const CLASSES: &[Own] = &[
    Own { name: "NSResponder", parent: "NSObject", keeps: keeping::<Responder>(), does: does! {
        "nextResponder" next; "setNextResponder:" set_next; "acceptsFirstResponder" no; "becomeFirstResponder" yes; "resignFirstResponder" yes; "tryToPerform:with:" attempt;
        "mouseDown:" pass::<0>; "mouseUp:" pass::<1>; "mouseDragged:" pass::<2>; "rightMouseDown:" pass::<3>; "rightMouseUp:" pass::<4>; "rightMouseDragged:" pass::<5>; "otherMouseDown:" pass::<6>;
        "otherMouseUp:" pass::<7>; "otherMouseDragged:" pass::<8>; "mouseMoved:" pass::<9>; "scrollWheel:" pass::<10>; "keyDown:" pass::<11>; "keyUp:" pass::<12>; "flagsChanged:" pass::<13>;
        "mouseEntered:" pass::<14>; "mouseExited:" pass::<15>; "performKeyEquivalent:" no_with; "interpretKeyEvents:" super::field::interpret; "doCommandBySelector:" command; "insertText:" say_no; "noResponderFor:" say_no;
        "undoManager" undo_manager; "presentError:" present; "willPresentError:" crate::block::same_with; "cursorUpdate:" say_no;
    }, class_does: &[] },
    Own { name: "NSView", parent: "NSResponder", keeps: keeping::<View>(), does: does! {
        "init" init; "initWithFrame:" init_frame; "nextResponder" next; "frame" frame; "setFrame:" set_frame; "setFrameSize:" set_frame_size; "setFrameOrigin:" set_frame_at; "bounds" bounds;
        "setBounds:" set_bounds; "setBoundsOrigin:" set_from; "setBoundsSize:" say_nothing_of_size; "superview" parent; "subviews" children; "setSubviews:" set_children; "window" its_window; "addSubview:" add;
        "addSubview:positioned:relativeTo:" add_at; "replaceSubview:with:" change; "removeFromSuperview" remove; "removeFromSuperviewWithoutNeedingDisplay" remove; "isDescendantOf:" is_in; "ancestorSharedWithView:" shared;
        "isFlipped" no; "isOpaque" no; "drawRect:" say_nothing_of; "setNeedsDisplay:" set_needs; "setNeedsDisplayInRect:" set_needs_in; "needsDisplay" no; "display" show_now; "displayIfNeeded" show_now; "displayRect:" show_rect;
        "isHidden" is_hidden; "setHidden:" set_hidden; "isHiddenOrHasHiddenAncestor" is_unseen; "visibleRect" visible; "hitTest:" hit; "mouse:inRect:" mouse_in; "acceptsFirstMouse:" yes_with;
        "convertPoint:fromView:" point_from; "convertPoint:toView:" point_to; "convertRect:fromView:" rect_from; "convertRect:toView:" rect_to; "convertSize:fromView:" size_same; "convertSize:toView:" size_same;
        "convertPointToBacking:" as_point; "convertPointFromBacking:" as_point; "convertRectToBacking:" as_rect; "convertRectFromBacking:" as_rect; "convertSizeToBacking:" as_size; "convertSizeFromBacking:" as_size;
        "centerScanRect:" whole; "backingAlignedRect:options:" whole; "convertPointToBase:" point_to_base; "convertPointFromBase:" point_from_base;
        "autoresizingMask" mask; "setAutoresizingMask:" set_mask; "autoresizesSubviews" resizes; "setAutoresizesSubviews:" set_resizes; "resizeSubviewsWithOldSize:" resize_children; "resizeWithOldSuperviewSize:" resize;
        "translatesAutoresizingMaskIntoConstraints" by_frame; "setTranslatesAutoresizingMaskIntoConstraints:" set_by_frame; "leftAnchor" layout::anchor::<1>; "rightAnchor" layout::anchor::<2>; "topAnchor" layout::anchor::<3>; "bottomAnchor" layout::anchor::<4>; "leadingAnchor" layout::anchor::<5>; "trailingAnchor" layout::anchor::<6>;
        "widthAnchor" layout::anchor::<7>; "heightAnchor" layout::anchor::<8>; "centerXAnchor" layout::anchor::<9>; "centerYAnchor" layout::anchor::<10>; "lastBaselineAnchor" layout::anchor::<11>; "firstBaselineAnchor" layout::anchor::<12>;
        "constraints" rules; "addConstraint:" add_rule; "addConstraints:" add_rules;
        "removeConstraint:" remove_rule; "removeConstraints:" remove_rules; "intrinsicContentSize" no_size; "invalidateIntrinsicContentSize" again; "fittingSize" fitting; "contentHuggingPriorityForOrientation:" hug;
        "setContentHuggingPriority:forOrientation:" set_hug; "contentCompressionResistancePriorityForOrientation:" resist; "setContentCompressionResistancePriority:forOrientation:" set_resist;
        "baselineOffsetFromBottom" zero; "firstBaselineOffsetFromTop" zero; "lastBaselineOffsetFromBottom" zero; "alignmentRectForFrame:" as_rect; "frameForAlignmentRect:" as_rect; "alignmentRectInsets" no_edges;
        "setNeedsLayout:" set_needs_layout; "needsLayout" no; "layoutSubtreeIfNeeded" lay_out; "layout" block::nothing; "setNeedsUpdateConstraints:" set_needs_layout; "updateConstraints" block::nothing;
        "updateConstraintsForSubtreeIfNeeded" block::nothing; "needsUpdateConstraints" no; "exerciseAmbiguityInLayout" block::nothing; "hasAmbiguousLayout" no;
        "addTrackingArea:" add_area; "removeTrackingArea:" remove_area; "trackingAreas" areas; "updateTrackingAreas" block::nothing; "discardCursorRects" block::nothing; "resetCursorRects" block::nothing; "addCursorRect:cursor:" no_cursor;
        "scrollRectToVisible:" scroll_to; "scrollPoint:" scroll_point; "enclosingScrollView" scroller; "viewWillDraw" block::nothing; "viewDidMoveToWindow" block::nothing; "viewDidMoveToSuperview" block::nothing;
        "viewWillMoveToWindow:" say_no; "viewWillMoveToSuperview:" say_no; "didAddSubview:" say_no; "willRemoveSubview:" say_no; "viewWithTag:" with_tag; "tag" tag; "identifier" name; "setIdentifier:" set_name; "userInterfaceItemIdentifier" name; "setUserInterfaceItemIdentifier:" set_name;
        "postsFrameChangedNotifications" tells_frame; "setPostsFrameChangedNotifications:" set_tells_frame; "enclosingMenuItem" crate::found::none; "toolTip" tip; "setToolTip:" set_tip; "wantsLayer" no; "setWantsLayer:" say_no_bool; "layer" crate::found::none; "wantsDefaultClipping" yes; "canDrawConcurrently" no; "inLiveResize" no; "lockFocus" lock;
        "unlockFocus" unlock; "lockFocusIfCanDraw" lock_if; "canDraw" can_draw; "nextKeyView" next_key; "setNextKeyView:" set_next_key; "nextValidKeyView" next_key; "canBecomeKeyView" can_be_key; "focusRingType" ring;
        "setFocusRingType:" set_ring; "performKeyEquivalent:" key_goes_in; "menuForEvent:" menu_for; "menu" its_menu; "setMenu:" set_its_menu; "sortSubviewsUsingFunction:context:" say_no; "registerForDraggedTypes:" take_kinds;
        "draggingEntered:" drag::entered; "draggingUpdated:" drag::updated; "draggingExited:" drag::exited; "prepareForDragOperation:" drag::prepare; "performDragOperation:" drag::perform;
        "concludeDragOperation:" drag::conclude; "draggingEnded:" drag::over_now; "dragImage:at:offset:event:pasteboard:source:slideBack:" drag::drag_image;
        "beginDraggingSessionWithItems:event:source:" drag::begin_session; "dragFile:fromRect:slideBack:event:" drag::drag_file; "registeredDraggedTypes" taken_kinds;
        "unregisterDraggedTypes" take_no_kinds; "userInterfaceLayoutDirection" zero_whole; "effectiveAppearance" crate::found::none; "setAppearance:" say_no; "rightMouseDown:" show_menu; "alphaValue" one;
        "setAlphaValue:" no_alpha; "viewDidHide" block::nothing; "viewDidUnhide" block::nothing; "viewWillStartLiveResize" block::nothing; "viewDidEndLiveResize" block::nothing; "layoutMarginsGuide" crate::found::none;
    }, class_does: does! { "requiresConstraintBasedLayout" no; "focusView" focus_view; } },
    Own { name: "NSTrackingArea", parent: "NSObject", keeps: keeping::<Area>(), does: does! {
        "initWithRect:options:owner:userInfo:" area_init; "rect" area_rect; "options" area_how; "owner" area_owner; "userInfo" area_info;
    }, class_does: &[] },
];

pub extern "C" fn no(_: Id, _: Sel) -> bool {
    false
}
pub extern "C" fn yes(_: Id, _: Sel) -> bool {
    true
}
extern "C" fn no_with(_: Id, _: Sel, _: Id) -> bool {
    false
}
extern "C" fn yes_with(_: Id, _: Sel, _: Id) -> bool {
    true
}
pub extern "C" fn say_no(_: Id, _: Sel, _: Id) {}
extern "C" fn take_kinds(object: Id, _: Sel, kinds: Id) {
    view(object).takes.set_copy(kinds);
}
extern "C" fn take_no_kinds(object: Id, _: Sel) {
    view(object).takes.set(null_mut());
}
extern "C" fn taken_kinds(object: Id, _: Sel) -> Id {
    let kinds = view(object).takes.get();
    if kinds.is_null() { crate::found::list::make(&[]) } else { kinds }
}
extern "C" fn say_no_bool(_: Id, _: Sel, _: bool) {}
extern "C" fn say_nothing_of(_: Id, _: Sel, _: Rect) {}
extern "C" fn say_nothing_of_size(_: Id, _: Sel, _: Size) {}
extern "C" fn no_cursor(_: Id, _: Sel, _: Rect, _: Id) {}
extern "C" fn no_alpha(_: Id, _: Sel, _: f64) {}
extern "C" fn one(_: Id, _: Sel) -> f64 {
    1.
}
extern "C" fn zero(_: Id, _: Sel) -> f64 {
    0.
}
extern "C" fn zero_whole(_: Id, _: Sel) -> isize {
    0
}
extern "C" fn no_edges(_: Id, _: Sel) -> Rect {
    Rect::default()
}
extern "C" fn as_point(_: Id, _: Sel, at: Point) -> Point {
    at
}
extern "C" fn as_size(_: Id, _: Sel, size: Size) -> Size {
    size
}
extern "C" fn as_rect(_: Id, _: Sel, r: Rect) -> Rect {
    r
}
extern "C" fn size_same(_: Id, _: Sel, size: Size, _: Id) -> Size {
    size
}
extern "C" fn whole(_: Id, _: Sel, r: Rect) -> Rect {
    let (left, low) = (libm::round(r.at.x), libm::round(r.at.y));
    Rect::new(left, low, libm::round(r.right()) - left, libm::round(r.top()) - low)
}

// Who is asked next.

extern "C" fn next(object: Id, _: Sel) -> Id {
    let set = kept::<Responder>(object).next.get();
    if !set.is_null() || !is_view(object) {
        return set;
    }
    let it = view(object);
    if it.parent.get().is_null() { it.window.get() } else { it.parent.get() }
}
extern "C" fn set_next(object: Id, _: Sel, other: Id) {
    kept::<Responder>(object).next.set(other);
}
extern "C" fn undo_manager(object: Id, _: Sel) -> Id {
    let next = send!(object, "nextResponder");
    if next.is_null() { next } else { send!(next, "undoManager") }
}
extern "C" fn present(object: Id, _: Sel, error: Id) -> bool {
    let error = send!(object, "willPresentError:", error);
    let next = send!(object, "nextResponder");
    if next.is_null() { super::app::present(error) } else { send!(next, "presentError:", error; bool) }
}
/// What this one does not do goes to the next.
extern "C" fn pass<const N: usize>(object: Id, _: Sel, event: Id) {
    let next = send!(object, "nextResponder");
    if next.is_null() {
        return;
    }
    match N {
        0 => send!(next, "mouseDown:", event; ()),
        1 => send!(next, "mouseUp:", event; ()),
        2 => send!(next, "mouseDragged:", event; ()),
        3 => send!(next, "rightMouseDown:", event; ()),
        4 => send!(next, "rightMouseUp:", event; ()),
        5 => send!(next, "rightMouseDragged:", event; ()),
        6 => send!(next, "otherMouseDown:", event; ()),
        7 => send!(next, "otherMouseUp:", event; ()),
        8 => send!(next, "otherMouseDragged:", event; ()),
        9 => send!(next, "mouseMoved:", event; ()),
        10 => send!(next, "scrollWheel:", event; ()),
        11 => send!(next, "keyDown:", event; ()),
        12 => send!(next, "keyUp:", event; ()),
        13 => send!(next, "flagsChanged:", event; ()),
        // Entering and leaving is only the owner's.
        _ => {}
    }
}
extern "C" fn attempt(object: Id, _: Sel, what: Sel, with: Id) -> bool {
    let mut at = object;
    while !at.is_null() {
        if objc::responds(at, what) {
            crate::found::perform(at, what, what, with, null_mut());
            return true;
        }
        at = send!(at, "nextResponder");
    }
    false
}
pub extern "C" fn command(object: Id, _: Sel, what: Sel) {
    if objc::responds(object, what) {
        crate::found::perform(object, what, what, object, null_mut());
    } else {
        let next = send!(object, "nextResponder");
        if !next.is_null() {
            attempt(next, what, what, object);
        }
    }
}

// Views.

pub fn is_view(object: Id) -> bool {
    objc::is_kind(object, objc::class("NSView"))
}
pub fn view(object: Id) -> &'static View {
    kept::<View>(object)
}
pub fn flipped(object: Id) -> bool {
    send!(object, "isFlipped"; bool)
}
pub fn size(object: Id) -> Size {
    view(object).frame.get().size
}
pub fn area(object: Id) -> Rect {
    Rect { at: view(object).from.get(), size: size(object) }
}
/// Something of an object is another: if it is a view, it is drawn and laid out
/// anew.
pub fn changed(object: Id) {
    if is_view(object) {
        redraw(object);
        again(object, core::ptr::null());
    }
}
pub fn redraw(object: Id) {
    redraw_in(object, area(object));
}
pub fn redraw_in(object: Id, r: Rect) {
    let window = view(object).window.get();
    if !window.is_null() {
        window::dirty(window, rect_to(object, sel!("convertRect:toView:"), r.common(&area(object)), null_mut()));
    }
}
extern "C" fn init(object: Id, _: Sel) -> Id {
    send!(object, "initWithFrame:", Rect::default())
}
pub extern "C" fn init_frame(object: Id, _: Sel, r: Rect) -> Id {
    view(object).frame.set(r);
    object
}
/// Places in it as places in its parent.
fn to_parent(object: Id) -> Matrix {
    let it = view(object);
    let (frame, from) = (it.frame.get(), it.from.get());
    let parent = it.parent.get();
    let turned = flipped(object) != (!parent.is_null() && flipped(parent));
    let across = Matrix { tx: frame.at.x - from.x, ..Matrix::SAME };
    if turned { Matrix { d: -1., ty: frame.top() + from.y, ..across } } else { Matrix { ty: frame.at.y - from.y, ..across } }
}
/// Places in it as places in its window.
pub fn to_window(object: Id) -> Matrix {
    let mut all = Matrix::SAME;
    let mut at = object;
    while !at.is_null() {
        all = all.then(&to_parent(at));
        at = view(at).parent.get();
    }
    all
}
pub fn from_window(object: Id) -> Matrix {
    // It only moves and turns upside down, so there is always a way back.
    to_window(object).back().unwrap_or(Matrix::SAME)
}
/// Of one view's places in another's; none is the window.
fn between(from: Id, to: Id) -> Matrix {
    let one = if from.is_null() { Matrix::SAME } else { to_window(from) };
    if to.is_null() { one } else { one.then(&from_window(to)) }
}
extern "C" fn point_from(object: Id, _: Sel, at: Point, other: Id) -> Point {
    between(other, object).of(at)
}
extern "C" fn point_to(object: Id, _: Sel, at: Point, other: Id) -> Point {
    between(object, other).of(at)
}
extern "C" fn rect_from(object: Id, _: Sel, r: Rect, other: Id) -> Rect {
    between(other, object).of_rect(r)
}
extern "C" fn rect_to(object: Id, _: Sel, r: Rect, other: Id) -> Rect {
    between(object, other).of_rect(r)
}
extern "C" fn point_to_base(object: Id, name: Sel, at: Point) -> Point {
    point_to(object, name, at, null_mut())
}
extern "C" fn point_from_base(object: Id, name: Sel, at: Point) -> Point {
    point_from(object, name, at, null_mut())
}
/// Where an event was, in this view's places.
pub fn place_of(object: Id, event: Id) -> Point {
    from_window(object).of(super::event::event(event).at.get())
}

extern "C" fn frame(object: Id, _: Sel) -> Rect {
    view(object).frame.get()
}
pub extern "C" fn set_frame(object: Id, _: Sel, r: Rect) {
    let old = view(object).frame.get();
    if old.at != r.at {
        send!(object, "setFrameOrigin:", r.at; ());
    }
    if old.size != r.size {
        send!(object, "setFrameSize:", r.size; ());
    }
}
/// Put it there, if it is not.
pub fn place(object: Id, r: Rect) {
    if view(object).frame.get() != r {
        send!(object, "setFrame:", r; ());
    }
}
fn redraw_place(object: Id) {
    let parent = view(object).parent.get();
    if parent.is_null() { redraw(object) } else { redraw_in(parent, view(object).frame.get()) }
}
extern "C" fn set_frame_at(object: Id, _: Sel, at: Point) {
    redraw_place(object);
    let it = view(object);
    it.frame.set(Rect { at, ..it.frame.get() });
    redraw_place(object);
    moved(object);
}
pub extern "C" fn set_frame_size(object: Id, _: Sel, size: Size) {
    let it = view(object);
    let old = it.frame.get();
    let size = Size { width: size.width.max(0.), height: size.height.max(0.) };
    if old.size == size {
        return;
    }
    redraw_place(object);
    it.frame.set(Rect { size, ..old });
    if it.resizes.get() {
        send!(object, "resizeSubviewsWithOldSize:", old.size; ());
    }
    redraw_place(object);
    moved(object);
}
fn moved(object: Id) {
    if !view(object).window.get().is_null() {
        layout::wanted(object);
    }
    super::bars::moved(object);
    if !view(object).quiet.get() {
        crate::found::note::say("NSViewFrameDidChangeNotification", object);
    }
}
extern "C" fn tells_frame(object: Id, _: Sel) -> bool {
    !view(object).quiet.get()
}
extern "C" fn set_tells_frame(object: Id, _: Sel, is: bool) {
    view(object).quiet.set(!is);
}
extern "C" fn bounds(object: Id, _: Sel) -> Rect {
    area(object)
}
extern "C" fn set_bounds(object: Id, name: Sel, r: Rect) {
    set_from(object, name, r.at);
}
pub extern "C" fn set_from(object: Id, _: Sel, at: Point) {
    if view(object).from.replace(at) != at {
        redraw(object);
        crate::found::note::say("NSViewBoundsDidChangeNotification", object);
    }
}
extern "C" fn resize_children(object: Id, _: Sel, old: Size) {
    for child in children_of(object) {
        send!(child, "resizeWithOldSuperviewSize:", old; ());
    }
}
/// What is not fixed gets its part of what the parent is larger.
extern "C" fn resize(object: Id, _: Sel, old: Size) {
    let it = view(object);
    let now = size(it.parent.get());
    if let Some([left, top, right, bottom]) = it.inside.get() {
        let low = if flipped(it.parent.get()) { top } else { bottom };
        return place(object, Rect::new(left, low, (now.width - left - right).max(0.), (now.height - top - bottom).max(0.)));
    }
    if !it.by_frame.get() || it.mask.get() == 0 {
        return;
    }
    let one = |at: f64, long: f64, more: f64, mask: usize| {
        let parts = [mask & 1, mask >> 1 & 1, mask >> 2 & 1];
        let each = more / parts.iter().sum::<usize>().max(1) as f64;
        (at + each * parts[0] as f64, long + each * parts[1] as f64)
    };
    let (r, mask) = (it.frame.get(), it.mask.get());
    let (x, width) = one(r.at.x, r.size.width, now.width - old.width, mask);
    let (y, height) = one(r.at.y, r.size.height, now.height - old.height, mask >> 3);
    place(object, Rect::new(x, y, width, height));
}

extern "C" fn parent(object: Id, _: Sel) -> Id {
    view(object).parent.get()
}
pub fn children_of(object: Id) -> Vec<Id> {
    view(object).children.borrow().clone()
}
extern "C" fn children(object: Id, _: Sel) -> Id {
    list::make(&children_of(object))
}
extern "C" fn set_children(object: Id, name: Sel, all: Id) {
    let all = list::items(all);
    for child in children_of(object) {
        if !all.contains(&child) {
            send!(child, "removeFromSuperview"; ());
        }
    }
    for child in all {
        add(object, name, child);
    }
}
extern "C" fn its_window(object: Id, _: Sel) -> Id {
    view(object).window.get()
}
/// It and all in it are in this window now.
pub fn enter(object: Id, window: Id) {
    let it = view(object);
    if it.window.get() == window {
        return;
    }
    let old = it.window.get();
    if !old.is_null() {
        window::forget(old, object);
    }
    send!(object, "viewWillMoveToWindow:", window; ());
    it.window.set(window);
    for child in children_of(object) {
        enter(child, window);
    }
    send!(object, "viewDidMoveToWindow"; ());
    if !window.is_null() {
        send!(object, "updateTrackingAreas"; ());
    }
}
pub extern "C" fn add(object: Id, name: Sel, child: Id) {
    add_at(object, name, child, 1, null_mut());
}
extern "C" fn add_at(object: Id, _: Sel, child: Id, place: isize, other: Id) {
    if child.is_null() || is_in(object, core::ptr::null(), child) {
        return;
    }
    objc::retain(child);
    if !view(child).parent.get().is_null() {
        send!(child, "removeFromSuperview"; ());
    }
    send!(child, "viewWillMoveToSuperview:", object; ());
    let it = view(object);
    let near = it.children.borrow().iter().position(|&one| one == other);
    let count = it.children.borrow().len();
    let at = match (near, place) {
        (Some(near), 1) => near + 1,
        (Some(near), _) => near,
        (None, 1) => count,
        (None, _) => 0,
    };
    it.children.borrow_mut().insert(at, child);
    view(child).parent.set(object);
    enter(child, it.window.get());
    if view(child).inside.get().is_some() {
        send!(child, "resizeWithOldSuperviewSize:", size(object); ());
    }
    send!(child, "viewDidMoveToSuperview"; ());
    send!(object, "didAddSubview:", child; ());
    changed(child);
}
extern "C" fn change(object: Id, name: Sel, old: Id, new: Id) {
    add_at(object, name, new, 1, old);
    send!(old, "removeFromSuperview"; ());
}
extern "C" fn remove(object: Id, _: Sel) {
    let parent = view(object).parent.get();
    if parent.is_null() {
        return;
    }
    send!(parent, "willRemoveSubview:", object; ());
    send!(object, "viewWillMoveToSuperview:", null_mut::<u8>(); ());
    redraw_place(object);
    layout::wanted(parent);
    view(parent).children.borrow_mut().retain(|&child| child != object);
    view(object).parent.set(null_mut());
    enter(object, null_mut());
    // What was said about where it is goes with it, all the way up.
    let mut at = parent;
    while !at.is_null() {
        layout::drop_about(at, object);
        at = view(at).parent.get();
    }
    send!(object, "viewDidMoveToSuperview"; ());
    objc::autorelease(object);
}
pub extern "C" fn is_in(object: Id, _: Sel, other: Id) -> bool {
    let mut at = object;
    while !at.is_null() {
        if at == other {
            return true;
        }
        at = view(at).parent.get();
    }
    false
}
extern "C" fn shared(object: Id, name: Sel, other: Id) -> Id {
    let mut at = object;
    while !at.is_null() && !is_in(other, name, at) {
        at = view(at).parent.get();
    }
    at
}
extern "C" fn with_tag(object: Id, name: Sel, wanted: isize) -> Id {
    if send!(object, "tag"; isize) == wanted {
        return object;
    }
    children_of(object).into_iter().map(|child| with_tag(child, name, wanted)).find(|found| !found.is_null()).unwrap_or(null_mut())
}
/// The one around it that is of a class.
pub fn around(object: Id, class: &str) -> Id {
    let class = objc::class(class);
    let mut at = view(object).parent.get();
    while !at.is_null() && !objc::is_kind(at, class) {
        at = view(at).parent.get();
    }
    at
}

// Drawing.

extern "C" fn set_needs(object: Id, _: Sel, is: bool) {
    if is {
        redraw(object);
    }
}
extern "C" fn set_needs_in(object: Id, _: Sel, r: Rect) {
    redraw_in(object, r);
}
extern "C" fn show_now(object: Id, _: Sel) {
    redraw(object);
    let window = view(object).window.get();
    if !window.is_null() {
        window::display(window);
    }
}
extern "C" fn show_rect(object: Id, name: Sel, _: Rect) {
    show_now(object, name);
}
extern "C" fn is_hidden(object: Id, _: Sel) -> bool {
    view(object).hidden.get()
}
extern "C" fn set_hidden(object: Id, _: Sel, is: bool) {
    if view(object).hidden.replace(is) != is {
        redraw_place(object);
        layout::wanted(object);
        if is {
            send!(object, "viewDidHide"; ());
        } else {
            send!(object, "viewDidUnhide"; ());
        }
    }
}
extern "C" fn is_unseen(object: Id, _: Sel) -> bool {
    let mut at = object;
    while !at.is_null() {
        if view(at).hidden.get() {
            return true;
        }
        at = view(at).parent.get();
    }
    false
}
pub extern "C" fn visible(object: Id, name: Sel) -> Rect {
    let own = area(object);
    let parent = view(object).parent.get();
    if parent.is_null() {
        return own;
    }
    let seen = own.common(&rect_from(object, name, visible(parent, name), parent));
    if seen.is_empty() { Rect::default() } else { seen }
}
/// Draw a view and all in it, as far as `changed` of the window has to be. The
/// context's places are the window's.
pub fn draw(object: Id, context: Id, changed: Rect) {
    let it = view(object);
    let Some(paint) = draw::context(context) else { return };
    if it.hidden.get() || size(object).width <= 0. || size(object).height <= 0. {
        return;
    }
    let by = to_window(object);
    let own = by.back().unwrap_or(Matrix::SAME).of_rect(changed).common(&area(object));
    if own.is_empty() {
        return;
    }
    let is_flipped = flipped(object);
    paint.save();
    let depth = paint.depth();
    paint.go_by(&by);
    paint.clip_to(&colour::rect(own), false);
    send!(object, "viewWillDraw"; ());
    draw::within(context, is_flipped, || objc::pooled(|| send!(object, "drawRect:", own; ())));
    // What a program did not take back is not for others.
    while paint.depth() > depth {
        paint.restore();
    }
    paint.restore();
    paint.save();
    paint.clip_to(&colour::rect(by.of_rect(own)), false);
    for child in children_of(object) {
        draw(child, context, by.of_rect(own));
    }
    paint.restore();
}
extern "C" fn can_draw(object: Id, _: Sel) -> bool {
    !view(object).window.get().is_null()
}
extern "C" fn lock(object: Id, _: Sel) {
    let window = view(object).window.get();
    let context = if window.is_null() { null_mut() } else { window::context(window) };
    if let Some(paint) = draw::context(context) {
        paint.save();
        paint.go_by(&to_window(object));
        paint.clip_to(&colour::rect(area(object)), false);
    }
    draw::push_current(context, flipped(object));
}
extern "C" fn lock_if(object: Id, name: Sel) -> bool {
    let can = can_draw(object, name);
    if can {
        lock(object, name);
    }
    can
}
extern "C" fn unlock(object: Id, _: Sel) {
    if let Some((paint, _)) = draw::current() {
        paint.restore();
    }
    draw::pop_current();
    redraw(object);
}
extern "C" fn focus_view(_: Id, _: Sel) -> Id {
    null_mut()
}

// The mouse.

/// The innermost view at a place of its parent's.
extern "C" fn hit(object: Id, _: Sel, at: Point) -> Id {
    let it = view(object);
    if it.hidden.get() || !it.frame.get().has(at) {
        return null_mut();
    }
    let own = to_parent(object).back().unwrap_or(Matrix::SAME).of(at);
    children_of(object).into_iter().rev().map(|child| send!(child, "hitTest:", own)).find(|found| !found.is_null()).unwrap_or(object)
}
extern "C" fn mouse_in(_: Id, _: Sel, at: Point, r: Rect) -> bool {
    r.has(at)
}
extern "C" fn add_area(object: Id, _: Sel, one: Id) {
    view(object).areas.borrow_mut().push(objc::retain(one));
}
extern "C" fn remove_area(object: Id, _: Sel, one: Id) {
    let at = view(object).areas.borrow().iter().position(|&other| other == one);
    if let Some(at) = at {
        let one = view(object).areas.borrow_mut().remove(at);
        objc::release(one);
    }
}
extern "C" fn areas(object: Id, _: Sel) -> Id {
    list::make(&view(object).areas.borrow())
}
extern "C" fn area_init(object: Id, _: Sel, place: Rect, how: usize, owner: Id, info: Id) -> Id {
    let it = kept::<Area>(object);
    it.place.set(place);
    it.how.set(how);
    it.owner.set(owner);
    it.info.set(info);
    object
}
extern "C" fn area_rect(object: Id, _: Sel) -> Rect {
    kept::<Area>(object).place.get()
}
extern "C" fn area_how(object: Id, _: Sel) -> usize {
    kept::<Area>(object).how.get()
}
extern "C" fn area_owner(object: Id, _: Sel) -> Id {
    kept::<Area>(object).owner.get()
}
extern "C" fn area_info(object: Id, _: Sel) -> Id {
    kept::<Area>(object).info.get()
}
/// Tell who watches areas where the pointer went. `at` is none if it left.
pub fn track(object: Id, at: Option<Point>, event: Id) {
    let own = at.map(|at| from_window(object).of(at));
    let seen = visible(object, sel!("visibleRect"));
    for one in view(object).areas.borrow().clone() {
        let it = kept::<Area>(one);
        // `NSTrackingInVisibleRect`: all that is seen of the view.
        let place = if it.how.get() & 0x200 != 0 { seen } else { it.place.get().common(&seen) };
        let is_in = own.is_some_and(|own| place.has(own)) && !view(object).hidden.get();
        let was = it.is_in.replace(is_in);
        let owner = it.owner.get();
        if owner.is_null() {
            continue;
        }
        if is_in != was && it.how.get() & 1 != 0 {
            if is_in {
                send!(owner, "mouseEntered:", event; ());
            } else {
                send!(owner, "mouseExited:", event; ());
            }
        }
        if is_in && it.how.get() & 2 != 0 {
            send!(owner, "mouseMoved:", event; ());
        }
    }
    for child in children_of(object) {
        track(child, at, event);
    }
}

// Scrolling.

extern "C" fn scroll_to(object: Id, _: Sel, r: Rect) -> bool {
    super::bars::show_rect(object, r)
}
extern "C" fn scroll_point(object: Id, _: Sel, at: Point) {
    super::bars::show_point(object, at);
}
extern "C" fn scroller(object: Id, _: Sel) -> Id {
    around(object, "NSScrollView")
}

// Layout.

props! { View;
    mask set_mask mask usize;
    resizes set_resizes resizes bool;
    ring set_ring ring usize;
    by_frame set_by_frame by_frame bool;
}
extern "C" fn tag(object: Id, _: Sel) -> isize {
    view(object).tag.get()
}
holds! { View;
    name set_name name set_copy;
    tip set_tip tip set_copy;
}
extern "C" fn next_key(object: Id, _: Sel) -> Id {
    view(object).next_key.get()
}
extern "C" fn set_next_key(object: Id, _: Sel, other: Id) {
    view(object).next_key.set(other);
}
extern "C" fn can_be_key(object: Id, name: Sel) -> bool {
    send!(object, "acceptsFirstResponder"; bool) && !is_unseen(object, name)
}
extern "C" fn rules(object: Id, _: Sel) -> Id {
    list::make(&view(object).rules.borrow())
}
extern "C" fn add_rule(object: Id, _: Sel, rule: Id) {
    let mut all = view(object).rules.borrow_mut();
    if !all.contains(&rule) {
        all.push(objc::retain(rule));
        drop(all);
        layout::added(object, rule);
    }
}
extern "C" fn add_rules(object: Id, name: Sel, all: Id) {
    for rule in list::items(all) {
        add_rule(object, name, rule);
    }
}
pub extern "C" fn remove_rule(object: Id, _: Sel, rule: Id) {
    let at = view(object).rules.borrow().iter().position(|&one| one == rule);
    if let Some(at) = at {
        let rule = view(object).rules.borrow_mut().remove(at);
        layout::wanted(object);
        objc::release(rule);
    }
}
extern "C" fn remove_rules(object: Id, name: Sel, all: Id) {
    for rule in list::items(all) {
        remove_rule(object, name, rule);
    }
}
extern "C" fn no_size(_: Id, _: Sel) -> Size {
    Size { width: -1., height: -1. }
}
/// What is in it is as large as something else now.
pub extern "C" fn again(object: Id, _: Sel) {
    layout::wanted(object);
}
extern "C" fn fitting(object: Id, _: Sel) -> Size {
    layout::least(object)
}
fn side(which: usize) -> usize {
    which.min(1)
}
extern "C" fn hug(object: Id, _: Sel, which: usize) -> f32 {
    view(object).hug[side(which)].get()
}
extern "C" fn resist(object: Id, _: Sel, which: usize) -> f32 {
    view(object).resist[side(which)].get()
}
extern "C" fn set_hug(object: Id, _: Sel, matters: f32, which: usize) {
    if view(object).hug[side(which)].replace(matters) != matters {
        layout::wanted(object);
    }
}
extern "C" fn set_resist(object: Id, _: Sel, matters: f32, which: usize) {
    if view(object).resist[side(which)].replace(matters) != matters {
        layout::wanted(object);
    }
}
extern "C" fn set_needs_layout(object: Id, _: Sel, is: bool) {
    if is {
        layout::wanted(object);
    }
}
extern "C" fn lay_out(object: Id, _: Sel) {
    let window = view(object).window.get();
    if window.is_null() {
        layout::alone(object);
    } else {
        window::lay_out(window);
    }
}

// Keys and menus.

extern "C" fn key_goes_in(object: Id, _: Sel, event: Id) -> bool {
    children_of(object).into_iter().any(|child| send!(child, "performKeyEquivalent:", event; bool))
}
extern "C" fn its_menu(object: Id, _: Sel) -> Id {
    objc::get_bound(object, its_menu as *const () as usize)
}
extern "C" fn set_its_menu(object: Id, _: Sel, menu: Id) {
    objc::set_bound(object, its_menu as *const () as usize, menu, 1);
}
extern "C" fn menu_for(object: Id, _: Sel, _: Id) -> Id {
    send!(object, "menu")
}
extern "C" fn show_menu(object: Id, name: Sel, event: Id) {
    let menu = send!(object, "menuForEvent:", event);
    if menu.is_null() {
        pass::<3>(object, name, event);
    } else {
        super::menu::pop_up(menu, view(object).window.get(), super::event::event(event).at.get(), 0.);
    }
}

/// What a view says it is as large as.
pub fn own_size(object: Id) -> Size {
    send!(object, "intrinsicContentSize"; Size)
}
