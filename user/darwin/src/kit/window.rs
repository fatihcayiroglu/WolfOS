//! `NSWindow`: what is in a window, who in it has the keyboard and the mouse,
//! and drawing what changed.

use alloc::{boxed::Box, rc::Rc, string::String, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use wolfos_cocoa::{
    paint::{Area, Canvas},
    shape::{Point, Rect, Size},
};

use super::{
    Known, app, colour, desk, document, drag,
    event,
    holds, layout, menu, props, view,
};
use crate::{
    block, draw,
    found::{Held, list, text},
    lock::Shared,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};

/// What is done when a sheet is over.
pub enum Then {
    Block(usize),
    /// Whom to send what message, with what.
    Message(usize, usize, usize),
    /// The same, but it is told which alert that was.
    Alert(usize, usize, usize, usize),
    Own(Box<dyn FnOnce(isize)>),
}

pub struct Window {
    title: Held,
    /// `NSWindowStyleMask`.
    style: Cell<usize>,
    /// Where it is on a screen that only the program knows.
    at: Cell<Point>,
    size: Cell<Size>,
    least: Cell<Size>,
    most: Cell<Size>,
    content: Held,
    delegate: Known,
    shown: Cell<bool>,
    key: Cell<bool>,
    ends: Cell<bool>,
    colour: Held,
    first: Held,
    begins: Known,
    /// Which view has the mouse while a button is held.
    pressed: Held,
    /// The kinds of what may be let go over it.
    takes: Held,
    moves: Cell<bool>,
    canvas: RefCell<Rc<RefCell<Canvas>>>,
    context: Held,
    dirty: Cell<Rect>,
    pub unlaid: Cell<bool>,
    layer: Cell<isize>,
    anyway: Cell<bool>,
    sheet: Held,
    parent: Known,
    then: RefCell<Option<Then>>,
    number: Cell<isize>,
    /// How high the strip with the menus is above what is in it.
    strip: Cell<f64>,
    pub menus: RefCell<Vec<menu::Shown>>,
    name: Held,
    clear: Cell<bool>,
    ignores: Cell<bool>,
    alpha: Cell<f64>,
    autosave: Held,
    shadow: Cell<bool>,
    title_hidden: Cell<isize>,
    /// Who made it, and who has what is in it.
    controller: Known,
    undo: Held,
    edited: Cell<bool>,
    inside: Held,
}
impl Default for Window {
    fn default() -> Self {
        static COUNT: core::sync::atomic::AtomicIsize = core::sync::atomic::AtomicIsize::new(1);
        Self {
            controller: Known::default(),
            undo: Held::default(),
            edited: Cell::default(),
            inside: Held::default(),
            title: Held::default(),
            style: Cell::default(),
            at: Cell::default(),
            size: Cell::default(),
            least: Cell::default(),
            most: Cell::new(Size { width: f64::MAX, height: f64::MAX }),
            content: Held::default(),
            delegate: Known::default(),
            shown: Cell::default(),
            key: Cell::default(),
            ends: Cell::new(true),
            colour: Held::default(),
            first: Held::default(),
            begins: Known::default(),
            pressed: Held::default(),
            takes: Held::default(),
            moves: Cell::default(),
            canvas: RefCell::default(),
            context: Held::default(),
            dirty: Cell::default(),
            unlaid: Cell::new(true),
            layer: Cell::default(),
            anyway: Cell::default(),
            sheet: Held::default(),
            parent: Known::default(),
            then: RefCell::default(),
            number: Cell::new(COUNT.fetch_add(1, core::sync::atomic::Ordering::Relaxed)),
            strip: Cell::default(),
            menus: RefCell::default(),
            name: Held::default(),
            clear: Cell::default(),
            ignores: Cell::default(),
            alpha: Cell::new(1.),
            autosave: Held::default(),
            shadow: Cell::new(true),
            title_hidden: Cell::default(),
        }
    }
}
keeps!(Window);

/// How high a title is, as programs count it; WolfOS draws it.
const TITLE: f64 = 22.;

pub const CLASSES: &[Own] = &[
    Own { name: "NSWindow", parent: "NSResponder", keeps: keeping::<Window>(), does: does! {
        "initWithContentRect:styleMask:backing:defer:" init; "initWithContentRect:styleMask:backing:defer:screen:" init; "dealloc" dealloc; "contentView" content; "setContentView:" set_content; "title" title;
        "registerForDraggedTypes:" take_kinds; "unregisterDraggedTypes" take_no_kinds;
        "draggingEntered:" drag::entered; "draggingUpdated:" drag::updated; "draggingExited:" drag::exited; "prepareForDragOperation:" drag::prepare; "performDragOperation:" drag::perform;
        "concludeDragOperation:" drag::conclude; "draggingEnded:" drag::over_now; "dragImage:at:offset:event:pasteboard:source:slideBack:" drag::drag_image;
        "setTitle:" set_title; "delegate" delegate; "setDelegate:" set_delegate; "styleMask" style; "setStyleMask:" set_style; "frame" frame; "setFrame:display:" set_frame; "setFrame:display:animate:" set_frame;
        "setFrameOrigin:" set_place; "setFrameTopLeftPoint:" set_top_left; "cascadeTopLeftFromPoint:" cascade; "center" center; "setContentSize:" set_size; "contentRectForFrameRect:" inner; "frameRectForContentRect:" outer;
        "contentLayoutRect" layout_rect; "minSize" least; "setMinSize:" set_least; "maxSize" most; "setMaxSize:" set_most; "contentMinSize" least; "setContentMinSize:" set_least; "contentMaxSize" most;
        "setContentMaxSize:" set_most; "makeKeyAndOrderFront:" order_key; "orderFront:" order_front; "orderFrontRegardless" order_front_now; "orderBack:" order_front; "orderOut:" order_out; "orderWindow:relativeTo:" order;
        "makeKeyWindow" block::nothing; "makeMainWindow" block::nothing; "close" close; "performClose:" perform_close; "isVisible" shown; "isKeyWindow" is_key; "isMainWindow" is_key; "canBecomeKeyWindow" view::yes;
        "canBecomeMainWindow" view::yes; "becomeKeyWindow" block::nothing; "resignKeyWindow" block::nothing; "isReleasedWhenClosed" ends; "setReleasedWhenClosed:" set_ends; "backgroundColor" its_colour;
        "setBackgroundColor:" set_colour; "firstResponder" first_of; "makeFirstResponder:" make_first; "initialFirstResponder" begins; "setInitialFirstResponder:" set_begins; "selectNextKeyView:" next_key;
        "selectPreviousKeyView:" last_key; "selectKeyViewFollowingView:" next_key; "recalculateKeyViewLoop" block::nothing; "setAutorecalculatesKeyViewLoop:" set_flag; "acceptsMouseMovedEvents" moves;
        "setAcceptsMouseMovedEvents:" set_moves; "sendEvent:" send_event; "performKeyEquivalent:" key_goes_in; "keyDown:" key_down; "display" display_now; "displayIfNeeded" display_now; "setViewsNeedDisplay:" set_needs;
        "layoutIfNeeded" lay_out_now; "updateConstraintsIfNeeded" block::nothing; "level" layer; "setLevel:" set_layer; "windowNumber" number; "graphicsContext" graphics; "screen" screen; "backingScaleFactor" one;
        "convertRectToScreen:" rect_to_screen; "convertRectFromScreen:" rect_from_screen; "convertPointToScreen:" point_to_screen; "convertPointFromScreen:" point_from_screen; "convertBaseToScreen:" point_to_screen;
        "convertScreenToBase:" point_from_screen; "mouseLocationOutsideOfEventStream" mouse; "nextEventMatchingMask:" next_event; "nextEventMatchingMask:untilDate:inMode:dequeue:" next_event_until;
        "postEvent:atStart:" post_event; "currentEvent" this_event; "beginSheet:completionHandler:" sheet_begin; "beginCriticalSheet:completionHandler:" sheet_begin; "endSheet:" sheet_end; "endSheet:returnCode:" sheet_end_with;
        "attachedSheet" sheet; "isSheet" is_sheet; "sheetParent" sheet_parent; "worksWhenModal" anyway; "setWorksWhenModal:" set_anyway; "endEditingFor:" end_editing; "fieldEditor:forObject:" no_editor;
        "miniaturize:" view::say_no; "deminiaturize:" view::say_no; "isMiniaturized" view::no; "zoom:" view::say_no; "isZoomed" view::no; "toggleFullScreen:" view::say_no; "performMiniaturize:" view::say_no; "performZoom:" view::say_no;
        "collectionBehavior" zero; "setCollectionBehavior:" set_whole; "performWindowDragWithEvent:" view::say_no; "isMovableByWindowBackground" view::no; "setMovableByWindowBackground:" set_flag; "setMovable:" set_flag;
        "isOpaque" is_full; "setOpaque:" set_full; "hasShadow" shadow; "setHasShadow:" set_shadow; "invalidateShadow" block::nothing; "alphaValue" alpha; "setAlphaValue:" set_alpha; "ignoresMouseEvents" ignores;
        "setIgnoresMouseEvents:" set_ignores; "titleVisibility" title_hidden; "setTitleVisibility:" set_title_hidden; "setTitlebarAppearsTransparent:" set_flag; "setAnimationBehavior:" set_whole; "setTabbingMode:" set_whole;
        "standardWindowButton:" no_button; "setShowsToolbarButton:" set_flag; "setRepresentedFilename:" view::say_no; "setRepresentedURL:" view::say_no; "setDocumentEdited:" set_edited; "isDocumentEdited" edited; "undo:" undo; "redo:" redo; "validateMenuItem:" can; "validateUserInterfaceItem:" can;
        "setFrameAutosaveName:" set_autosave; "frameAutosaveName" autosave; "setFrameUsingName:" no_with; "saveFrameUsingName:" view::say_no; "setRestorable:" set_flag; "identifier" name; "setIdentifier:" set_name;
        "setHidesOnDeactivate:" set_flag; "setCanHide:" set_flag; "childWindows" none_there; "addChildWindow:ordered:" add_child; "removeChildWindow:" view::say_no; "parentWindow" sheet_parent; "undoManager" undo_manager;
        "setDefaultButtonCell:" view::say_no; "disableFlushWindow" block::nothing; "enableFlushWindow" block::nothing; "flushWindow" block::nothing; "inLiveResize" view::no; "occlusionState" seen;
        "setContentBorderThickness:forEdge:" no_border; "setAutorecalculatesContentBorderThickness:forEdge:" no_border; "setContentAspectRatio:" no_shape; "setAspectRatio:" no_shape; "effectiveAppearance" crate::found::none;
        "setAppearance:" view::say_no; "toolbar" crate::found::none; "setToolbar:" view::say_no; "contentViewController" inside; "setContentViewController:" set_inside; "windowController" controller; "setWindowController:" set_controller; "resizeIncrements" one_each; "setResizeIncrements:" no_shape; "runToolbarCustomizationPalette:" view::say_no;
        "dataWithPDFInsideRect:" no_print; "print:" view::say_no; "nextResponder" next;
    }, class_does: does! { "frameRectForContentRect:styleMask:" outer_of; "contentRectForFrameRect:styleMask:" inner_of; "minFrameWidthWithTitle:styleMask:" least_wide; } },
    Own { name: "NSPanel", parent: "NSWindow", keeps: None, does: does! {
        "isFloatingPanel" view::no; "setFloatingPanel:" set_flag; "becomesKeyOnlyIfNeeded" view::no; "setBecomesKeyOnlyIfNeeded:" set_flag; "canBecomeMainWindow" view::no;
    }, class_does: &[] },
];

extern "C" fn set_flag(_: Id, _: Sel, _: bool) {}
extern "C" fn set_whole(_: Id, _: Sel, _: isize) {}
extern "C" fn no_with(_: Id, _: Sel, _: Id) -> bool {
    false
}
extern "C" fn zero(_: Id, _: Sel) -> usize {
    0
}
extern "C" fn seen(object: Id, _: Sel) -> usize {
    usize::from(it(object).shown.get()) * 2
}
extern "C" fn one(_: Id, _: Sel) -> f64 {
    1.
}
extern "C" fn one_each(_: Id, _: Sel) -> Size {
    Size { width: 1., height: 1. }
}
extern "C" fn no_border(_: Id, _: Sel, _: f64, _: usize) {}
extern "C" fn no_shape(_: Id, _: Sel, _: Size) {}
extern "C" fn no_button(_: Id, _: Sel, _: usize) -> Id {
    null_mut()
}
extern "C" fn no_editor(_: Id, _: Sel, _: bool, _: Id) -> Id {
    null_mut()
}
extern "C" fn no_print(_: Id, _: Sel, _: Rect) -> Id {
    null_mut()
}
extern "C" fn none_there(_: Id, _: Sel) -> Id {
    list::make(&[])
}
extern "C" fn next(_: Id, _: Sel) -> Id {
    app::app()
}

pub fn it(object: Id) -> &'static Window {
    kept::<Window>(object)
}

/// All windows there are, and which has the keyboard.
static ALL: Shared<Vec<usize>> = Shared::new(Vec::new());
pub fn all() -> Vec<Id> {
    ALL.take().iter().map(|&one| one as Id).collect()
}
pub fn key() -> Id {
    all().into_iter().find(|&one| it(one).key.get()).unwrap_or(null_mut())
}
pub fn numbered(number: isize) -> Id {
    all().into_iter().find(|&one| it(one).number.get() == number).unwrap_or(null_mut())
}
pub fn number_of(object: Id) -> isize {
    if object.is_null() { 0 } else { it(object).number.get() }
}

extern "C" fn init(object: Id, _: Sel, r: Rect, style: usize, _: usize, _: bool) -> Id {
    let own = it(object);
    ALL.take().push(object as usize);
    own.style.set(style);
    own.at.set(r.at);
    own.size.set(whole(r.size));
    let new = objc::autorelease(send!(send!(objc::class("NSView").cast(), "alloc"), "initWithFrame:", Rect { at: Point::default(), size: own.size.get() }));
    set_content(object, sel!("setContentView:"), new);
    object
}
extern "C" fn controller(object: Id, _: Sel) -> Id {
    it(object).controller.get()
}
extern "C" fn set_controller(object: Id, _: Sel, new: Id) {
    it(object).controller.set(new);
}
extern "C" fn inside(object: Id, _: Sel) -> Id {
    it(object).inside.get()
}
extern "C" fn set_inside(object: Id, name: Sel, new: Id) {
    it(object).inside.set(new);
    if !new.is_null() {
        let view = send!(new, "view");
        let size = view::view(view).frame.get().size;
        set_content(object, name, view);
        if size.width > 0. && size.height > 0. {
            set_size(object, name, size);
        }
    }
}
fn whole(size: Size) -> Size {
    Size { width: libm::round(size.width).clamp(1., desk::most().0.into()), height: libm::round(size.height).clamp(1., desk::most().1.into()) }
}
extern "C" fn dealloc(object: Id, name: Sel) {
    hide(object);
    let own = it(object);
    ALL.take().retain(|&one| one != object as usize);
    app::forget(object);
    let content = own.content.get();
    if !content.is_null() {
        view::enter(content, null_mut());
    }
    objc::plain_dealloc(object, name);
}

// What is in it.

extern "C" fn content(object: Id, _: Sel) -> Id {
    it(object).content.get()
}
extern "C" fn set_content(object: Id, _: Sel, new: Id) {
    let own = it(object);
    let old = own.content.get();
    if old == new {
        return;
    }
    if !old.is_null() {
        view::enter(old, null_mut());
    }
    if !new.is_null() {
        objc::retain(new);
        send!(new, "removeFromSuperview"; ());
        view::place(new, Rect { at: Point::default(), size: own.size.get() });
        view::enter(new, object);
        objc::autorelease(new);
    }
    own.content.set(new);
    own.unlaid.set(true);
    dirty_all(object);
}
holds! { Window;
    title set_title_only title set_copy;
    its_colour_or_none set_colour_only colour set;
    name set_name name set_copy;
    autosave set_autosave_only autosave set_copy;
}
props! { Window;
    style set_style_only style usize;
    ends set_ends ends bool;
    moves set_moves moves bool;
    layer set_layer layer isize;
    anyway set_anyway anyway bool;
    shadow set_shadow shadow bool;
    alpha set_alpha alpha f64;
    ignores set_ignores ignores bool;
    title_hidden set_title_hidden title_hidden isize;
    least set_least least Size;
    most set_most most Size;
}
extern "C" fn set_autosave(object: Id, name: Sel, value: Id) -> bool {
    set_autosave_only(object, name, value);
    true
}
extern "C" fn set_title(object: Id, name: Sel, value: Id) {
    set_title_only(object, name, value);
    if it(object).shown.get() {
        desk::title(object, &shown_title(object));
    }
}
fn shown_title(object: Id) -> String {
    let own = text::shown(it(object).title.get());
    let own = if own.is_empty() { app::title() } else { own };
    if it(object).edited.get() { own + " — Edited" } else { own }
}
extern "C" fn edited(object: Id, _: Sel) -> bool {
    it(object).edited.get()
}
extern "C" fn set_edited(object: Id, _: Sel, is: bool) {
    if it(object).edited.replace(is) != is && it(object).shown.get() {
        desk::title(object, &shown_title(object));
    }
}
/// Its delegate's, that of its document, or its own.
pub extern "C" fn undo_manager(object: Id, _: Sel) -> Id {
    let own = it(object);
    let who = own.delegate.get();
    if objc::responds(who, sel!("windowWillReturnUndoManager:")) {
        let its = send!(who, "windowWillReturnUndoManager:", object);
        if !its.is_null() {
            return its;
        }
    }
    let document = if own.controller.get().is_null() { null_mut() } else { send!(own.controller.get(), "document") };
    if objc::responds(document, sel!("undoManager")) {
        return send!(document, "undoManager");
    }
    if own.undo.get().is_null() {
        own.undo.set(objc::autorelease(objc::new("NSUndoManager")));
    }
    own.undo.get()
}
extern "C" fn undo(object: Id, _: Sel, _: Id) {
    let manager = send!(object, "undoManager");
    if !manager.is_null() && send!(manager, "canUndo"; bool) {
        send!(manager, "undo"; ());
    }
}
extern "C" fn redo(object: Id, _: Sel, _: Id) {
    let manager = send!(object, "undoManager");
    if !manager.is_null() && send!(manager, "canRedo"; bool) {
        send!(manager, "redo"; ());
    }
}
extern "C" fn can(object: Id, _: Sel, item: Id) -> bool {
    let what = menu::action_of(item).0;
    if what == sel!("undo:") || what == sel!("redo:") {
        return crate::found::undo::in_menu(send!(object, "undoManager"), item, what == sel!("undo:"));
    }
    true
}
extern "C" fn set_style(object: Id, name: Sel, style: usize) {
    set_style_only(object, name, style);
    dirty_all(object);
}
extern "C" fn its_colour(object: Id, name: Sel) -> Id {
    let own = its_colour_or_none(object, name);
    if own.is_null() { colour::of(colour::look::WINDOW) } else { own }
}
extern "C" fn set_colour(object: Id, name: Sel, value: Id) {
    set_colour_only(object, name, value);
    dirty_all(object);
}
extern "C" fn is_full(object: Id, _: Sel) -> bool {
    !it(object).clear.get()
}
extern "C" fn set_full(object: Id, _: Sel, is: bool) {
    it(object).clear.set(!is);
}
extern "C" fn delegate(object: Id, _: Sel) -> Id {
    it(object).delegate.get()
}
extern "C" fn set_delegate(object: Id, _: Sel, who: Id) {
    it(object).delegate.set(who);
}
extern "C" fn number(object: Id, _: Sel) -> isize {
    it(object).number.get()
}
extern "C" fn shown(object: Id, _: Sel) -> bool {
    it(object).shown.get()
}
pub fn is_shown(object: Id) -> bool {
    all().contains(&object) && it(object).shown.get()
}
extern "C" fn is_key(object: Id, _: Sel) -> bool {
    it(object).key.get()
}
extern "C" fn screen(_: Id, _: Sel) -> Id {
    send!(objc::class("NSScreen").cast(), "mainScreen")
}
fn say(object: Id, what: &str, note: &str) {
    app::say_to(it(object).delegate.get(), what, note, object);
}

// Where it is and how large.

fn title_height(style: usize) -> f64 {
    if style & 1 != 0 { TITLE } else { 0. }
}
extern "C" fn outer_of(_: Id, _: Sel, r: Rect, style: usize) -> Rect {
    Rect::new(r.at.x, r.at.y, r.size.width, r.size.height + title_height(style))
}
extern "C" fn inner_of(_: Id, _: Sel, r: Rect, style: usize) -> Rect {
    Rect::new(r.at.x, r.at.y, r.size.width, (r.size.height - title_height(style)).max(0.))
}
extern "C" fn least_wide(_: Id, _: Sel, title: Id, _: usize) -> f64 {
    text::units(title).len() as f64 * 8. + 80.
}
extern "C" fn outer(object: Id, name: Sel, r: Rect) -> Rect {
    outer_of(object, name, r, it(object).style.get())
}
extern "C" fn inner(object: Id, name: Sel, r: Rect) -> Rect {
    inner_of(object, name, r, it(object).style.get())
}
extern "C" fn frame(object: Id, name: Sel) -> Rect {
    outer(object, name, Rect { at: it(object).at.get(), size: it(object).size.get() })
}
extern "C" fn layout_rect(object: Id, _: Sel) -> Rect {
    Rect { at: Point::default(), size: it(object).size.get() }
}
extern "C" fn set_place(object: Id, _: Sel, at: Point) {
    if it(object).at.replace(at) != at {
        say(object, "windowDidMove:", "NSWindowDidMoveNotification");
    }
}
extern "C" fn set_top_left(object: Id, name: Sel, at: Point) {
    let height = frame(object, name).size.height;
    set_place(object, name, Point { x: at.x, y: at.y - height });
}
extern "C" fn cascade(object: Id, name: Sel, at: Point) -> Point {
    let at = if at == Point::default() { Point { x: 40., y: 700. } } else { at };
    set_top_left(object, name, at);
    Point { x: at.x + 21., y: at.y - 21. }
}
extern "C" fn center(object: Id, name: Sel) {
    let size = frame(object, name).size;
    set_place(object, name, Point { x: libm::floor((f64::from(desk::most().0) - size.width) / 2.), y: libm::floor((f64::from(desk::most().1) - size.height) / 1.5) });
}
extern "C" fn set_frame(object: Id, name: Sel, r: Rect, _: bool) {
    let r = inner(object, name, r);
    set_place(object, name, r.at);
    resize(object, r.size);
}
extern "C" fn set_size(object: Id, _: Sel, size: Size) {
    resize(object, size);
}
/// What is in it is this large from now on.
pub fn resize(object: Id, size: Size) {
    let own = it(object);
    let size = whole(size);
    if own.size.replace(size) == size {
        return;
    }
    let content = own.content.get();
    if !content.is_null() {
        view::place(content, Rect { at: Point::default(), size });
    }
    own.unlaid.set(true);
    dirty_all(object);
    say(object, "windowDidResize:", "NSWindowDidResizeNotification");
}
/// The person made it another size.
pub fn sized(object: Id, size: (i32, i32)) {
    let own = it(object);
    let old = own.size.get();
    let mut new = Size { width: size.0.into(), height: (f64::from(size.1) - own.strip.get()).max(1.) };
    if own.style.get() & 8 == 0 {
        // Programs say which windows can be resized.
        new = old;
    }
    let (least, most) = (own.least.get(), own.most.get());
    let new = Size { width: new.width.min(most.width).max(least.width), height: new.height.min(most.height).max(least.height) };
    let who = own.delegate.get();
    let new = if objc::responds(who, sel!("windowWillResize:toSize:")) { inner(object, sel!("frame"), Rect { size: send!(who, "windowWillResize:toSize:", object, outer(object, sel!("frame"), Rect { size: new, ..Rect::default() }).size; Size), ..Rect::default() }).size } else { new };
    resize(object, new);
    // The desktop hears of it by the next picture.
    dirty_all(object);
}

/// A place the desktop says as one in the window.
pub fn place(object: Id, (x, y): (f64, f64)) -> Point {
    let own = it(object);
    Point { x, y: own.size.get().height + own.strip.get() - y }
}
pub fn to_screen(object: Id, at: Point) -> Point {
    let own = it(object).at.get();
    Point { x: own.x + at.x, y: own.y + at.y }
}
extern "C" fn point_to_screen(object: Id, _: Sel, at: Point) -> Point {
    to_screen(object, at)
}
extern "C" fn point_from_screen(object: Id, _: Sel, at: Point) -> Point {
    let own = it(object).at.get();
    Point { x: at.x - own.x, y: at.y - own.y }
}
extern "C" fn rect_to_screen(object: Id, name: Sel, r: Rect) -> Rect {
    Rect { at: point_to_screen(object, name, r.at), size: r.size }
}
extern "C" fn rect_from_screen(object: Id, name: Sel, r: Rect) -> Rect {
    Rect { at: point_from_screen(object, name, r.at), size: r.size }
}
extern "C" fn mouse(object: Id, name: Sel) -> Point {
    point_from_screen(object, name, app::mouse())
}

// On the desktop and away from it.

pub fn front(object: Id) {
    let own = it(object);
    if own.shown.get() {
        return;
    }
    if !desk::is_there() {
        return;
    }
    own.strip.set(strip_of(object));
    lay_out(object);
    let size = own.size.get();
    if !desk::open(object, &shown_title(object), (size.width as i32, (size.height + own.strip.get()) as i32)) {
        return;
    }
    own.shown.set(true);
    dirty_all(object);
    if own.first.get().is_null() {
        // Where one can write is where the person is at first.
        let begin = own.begins.get();
        let begin = if begin.is_null() {
            // Else it is at what the program draws itself, or a list: a button is
            // only for the keys once the person goes there.
            let is = |one: Id, class: &str| objc::is_kind(one, objc::class(class));
            let all = keys_of(object);
            let own = || all.iter().find(|&&one| !is(one, "NSControl") || is(one, "NSTableView"));
            all.iter().find(|&&one| super::field::writes(one)).or_else(own).copied().unwrap_or(null_mut())
        } else {
            begin
        };
        if !begin.is_null() {
            send!(object, "makeFirstResponder:", begin; bool);
        }
    }
    say(object, "windowDidExpose:", "NSWindowDidExposeNotification");
}
extern "C" fn order_key(object: Id, _: Sel, _: Id) {
    front(object);
}
extern "C" fn order_front(object: Id, _: Sel, _: Id) {
    front(object);
}
extern "C" fn order_front_now(object: Id, _: Sel) {
    front(object);
}
extern "C" fn order(object: Id, _: Sel, how: isize, _: isize) {
    if how == 0 { hide(object) } else { front(object) }
}
extern "C" fn order_out(object: Id, _: Sel, _: Id) {
    hide(object);
}
/// Whether there still is such a window.
pub fn is_known(object: Id) -> bool {
    ALL.take().contains(&(object as usize))
}
pub fn hide(object: Id) {
    let own = it(object);
    if !own.shown.replace(false) {
        return;
    }
    own.menus.borrow_mut().clear();
    set_key(object, false);
    desk::close(object);
}
pub extern "C" fn close(object: Id, _: Sel) {
    say(object, "windowWillClose:", "NSWindowWillCloseNotification");
    let was = it(object).shown.get();
    if is_sheet(object, core::ptr::null()) {
        end_sheet(object, -1001);
    }
    hide(object);
    let is_panel = objc::is_kind(object, objc::class("NSPanel"));
    document::closed(object);
    if it(object).ends.get() {
        objc::autorelease(object);
    }
    if was && !is_panel && !all().into_iter().any(|one| it(one).shown.get() && !objc::is_kind(one, objc::class("NSPanel"))) {
        app::no_windows();
    }
    if was && !any_shown() {
        app::nothing_shown();
    }
}
pub fn any_shown() -> bool {
    all().into_iter().any(|one| it(one).shown.get())
}
/// The person does not want it any more.
pub fn wants_to_close(object: Id) {
    if it(object).sheet.get().is_null() {
        perform_close(object, sel!("performClose:"), null_mut());
    }
}
extern "C" fn perform_close(object: Id, _: Sel, _: Id) {
    let who = it(object).delegate.get();
    let may = if objc::responds(who, sel!("windowShouldClose:")) { app::ask(who, "windowShouldClose:", object, true) } else { app::ask(object, "windowShouldClose:", object, true) };
    if may && !document::asks(object) {
        send!(object, "close"; ());
    }
}
pub fn set_key(object: Id, on: bool) {
    if it(object).key.replace(on) == on {
        return;
    }
    dirty_all(object);
    if on {
        send!(object, "becomeKeyWindow"; ());
        say(object, "windowDidBecomeKey:", "NSWindowDidBecomeKeyNotification");
        say(object, "windowDidBecomeMain:", "NSWindowDidBecomeMainNotification");
    } else {
        menu::end_all(object);
        send!(object, "resignKeyWindow"; ());
        say(object, "windowDidResignKey:", "NSWindowDidResignKeyNotification");
        say(object, "windowDidResignMain:", "NSWindowDidResignMainNotification");
    }
}
extern "C" fn add_child(_: Id, _: Sel, child: Id, _: isize) {
    front(child);
}
pub fn works_anyway(object: Id) -> bool {
    send!(object, "worksWhenModal"; bool)
}

// Sheets: windows that belong to one, which waits for them.

pub fn is_sheet_of(object: Id, other: Id) -> bool {
    it(object).sheet.get() == other
}
pub fn begin_sheet(object: Id, sheet: Id, then: Then) {
    let then = match then {
        Then::Block(at) => Then::Block(block::copy(at as Id) as usize),
        other => other,
    };
    let own = it(sheet);
    *own.then.borrow_mut() = Some(then);
    own.parent.set(object);
    if !object.is_null() {
        it(object).sheet.set(sheet);
        say(object, "windowWillBeginSheet:", "NSWindowWillBeginSheetNotification");
    }
    front(sheet);
}
pub fn end_sheet(sheet: Id, answer: isize) {
    let own = it(sheet);
    let parent = own.parent.get();
    own.parent.set(null_mut());
    objc::autorelease(objc::retain(sheet));
    if !parent.is_null() {
        it(parent).sheet.set(null_mut());
        say(parent, "windowDidEndSheet:", "NSWindowDidEndSheetNotification");
    }
    hide(sheet);
    let then = own.then.borrow_mut().take();
    match then {
        Some(Then::Block(at)) if at != 0 => {
            block::call_with(at as Id, answer as usize);
            objc::release(at as Id);
        }
        Some(Then::Message(who, what, with)) if who != 0 && what != 0 => {
            // SAFETY: that is what such a message is, as documented.
            let does: extern "C" fn(usize, usize, Id, isize, usize) = unsafe { core::mem::transmute(objc::msg_send as *const ()) };
            does(who, what, sheet, answer, with);
        }
        Some(Then::Alert(alert, who, what, with)) if who != 0 && what != 0 => {
            // SAFETY: as above.
            let does: extern "C" fn(usize, usize, usize, isize, usize) = unsafe { core::mem::transmute(objc::msg_send as *const ()) };
            does(who, what, alert, answer, with);
        }
        Some(Then::Own(then)) => then(answer),
        _ => {}
    }
}
extern "C" fn sheet_begin(object: Id, _: Sel, sheet: Id, then: Id) {
    begin_sheet(object, sheet, Then::Block(then as usize));
}
extern "C" fn sheet_end(_: Id, _: Sel, sheet: Id) {
    end_sheet(sheet, -1000);
}
extern "C" fn sheet_end_with(_: Id, _: Sel, sheet: Id, answer: isize) {
    end_sheet(sheet, answer);
}
extern "C" fn sheet(object: Id, _: Sel) -> Id {
    it(object).sheet.get()
}
extern "C" fn is_sheet(object: Id, _: Sel) -> bool {
    it(object).then.borrow().is_some()
}
extern "C" fn sheet_parent(object: Id, _: Sel) -> Id {
    it(object).parent.get()
}

// Who has the keyboard.

pub fn first(object: Id) -> Id {
    it(object).first.get()
}
/// Whether a view has the keyboard, in the window that has it.
pub fn has_keys(object: Id) -> bool {
    let window = view::view(object).window.get();
    !window.is_null() && it(window).first.get() == object && it(window).key.get()
}
extern "C" fn first_of(object: Id, _: Sel) -> Id {
    let first = it(object).first.get();
    if first.is_null() { object } else { first }
}
extern "C" fn begins(object: Id, _: Sel) -> Id {
    it(object).begins.get()
}
extern "C" fn set_begins(object: Id, _: Sel, first: Id) {
    it(object).begins.set(first);
}
extern "C" fn make_first(object: Id, _: Sel, new: Id) -> bool {
    let own = it(object);
    let new = if new == object { null_mut() } else { new };
    let old = own.first.get();
    if old == new {
        return true;
    }
    if !new.is_null() && !send!(new, "acceptsFirstResponder"; bool) {
        return false;
    }
    if !old.is_null() {
        if !send!(old, "resignFirstResponder"; bool) {
            return false;
        }
        own.first.set(null_mut());
        if view::is_view(old) {
            view::redraw(old);
        }
    }
    if !new.is_null() {
        // It is there before it is told, so that it can ask.
        own.first.set(new);
        if !send!(new, "becomeFirstResponder"; bool) {
            own.first.set(null_mut());
            return false;
        }
        if view::is_view(new) {
            view::redraw(new);
        }
    }
    true
}
extern "C" fn end_editing(object: Id, name: Sel, _: Id) {
    make_first(object, name, null_mut());
}
/// Views the keyboard can go to, in the order they are in.
fn keys_of(object: Id) -> Vec<Id> {
    fn collect(at: Id, to: &mut Vec<Id>) {
        if view::view(at).hidden.get() {
            return;
        }
        if send!(at, "canBecomeKeyView"; bool) {
            to.push(at);
        }
        let mut all = view::children_of(at);
        if !view::flipped(at) || !objc::is_kind(at, objc::class("NSTableView")) {
            // As they are read: from above, then from the left.
            all.sort_by(|&a, &b| {
                let place = |one| view::to_window(one).of_rect(view::area(one));
                let (a, b) = (place(a), place(b));
                if (a.top() - b.top()).abs() > 6. { b.top().total_cmp(&a.top()) } else { a.at.x.total_cmp(&b.at.x) }
            });
        }
        for child in all {
            collect(child, to);
        }
    }
    let mut all = Vec::new();
    let content = it(object).content.get();
    if !content.is_null() {
        collect(content, &mut all);
    }
    all
}
fn go_on(object: Id, back: bool) {
    let all = keys_of(object);
    let now = it(object).first.get();
    let next = if now.is_null() || back { null_mut::<u8>() } else { view::view(now).window.get().is_null().then_some(null_mut::<u8>()).unwrap_or_else(|| send!(now, "nextKeyView")) };
    let next = if !next.is_null() && all.contains(&next) {
        next
    } else {
        let count = all.len();
        let at = all.iter().position(|&one| one == now);
        let at = match (at, back) {
            (Some(at), false) => (at + 1) % count,
            (Some(at), true) => (at + count - 1) % count,
            (None, false) => 0,
            (None, true) => count.saturating_sub(1),
        };
        all.get(at).copied().unwrap_or(null_mut())
    };
    if !next.is_null() && make_first(object, core::ptr::null(), next) {
        view::view(next);
        send!(next, "scrollRectToVisible:", view::area(next); bool);
        if objc::responds(next, sel!("selectText:")) {
            send!(next, "selectText:", object; ());
        }
    }
}
extern "C" fn next_key(object: Id, _: Sel, _: Id) {
    go_on(object, false);
}
extern "C" fn last_key(object: Id, _: Sel, _: Id) {
    go_on(object, true);
}
/// A view is not in this window any more.
pub fn forget(object: Id, gone: Id) {
    let own = it(object);
    if own.first.get() == gone {
        send!(gone, "resignFirstResponder"; bool);
        own.first.set(null_mut());
    }
    if own.pressed.get() == gone {
        own.pressed.set(null_mut());
    }
    if own.begins.get() == gone {
        own.begins.set(null_mut());
    }
}

// Events.

extern "C" fn key_goes_in(object: Id, _: Sel, event: Id) -> bool {
    let content = it(object).content.get();
    !content.is_null() && send!(content, "performKeyEquivalent:", event; bool)
}
/// Keys that nobody in it wanted.
extern "C" fn key_down(object: Id, name: Sel, event: Id) {
    let it = event::event(event);
    match text::shown(it.plain.get()).chars().next() {
        Some('\t') => go_on(object, it.flags.get() & event::SHIFT != 0),
        _ => {
            key_goes_in(object, name, event);
        }
    }
}
extern "C" fn send_event(object: Id, name: Sel, event: Id) {
    let own = it(object);
    let its = event::event(event);
    let kind = its.kind.get();
    objc::retain(object);
    if kind != event::MOVED && !own.sheet.get().is_null() {
        // Its sheet is first.
    } else {
        match kind {
            event::KEY | event::KEY_UP | event::HELD => {
                let to = first_of(object, name);
                match kind {
                    event::KEY => send!(to, "keyDown:", event; ()),
                    event::KEY_UP => send!(to, "keyUp:", event; ()),
                    _ => send!(to, "flagsChanged:", event; ()),
                }
            }
            _ => mouse_event(object, event, kind),
        }
    }
    objc::release(object);
}
fn mouse_event(object: Id, event: Id, kind: usize) {
    let (own, at) = (it(object), event::event(event).at.get());
    let content = own.content.get();
    if content.is_null() {
        return;
    }
    if at.y >= own.size.get().height && !matches!(kind, event::UP | event::DRAGGED) {
        if kind == event::DOWN {
            menu::strip_pressed(object, at);
        }
        return;
    }
    // The content view has no parent, so its frame is where it is.
    let under = || send!(content, "hitTest:", at);
    match kind {
        event::DOWN | event::RIGHT_DOWN | event::OTHER_DOWN => {
            let to = under();
            own.pressed.set(to);
            if to.is_null() {
                return;
            }
            if kind == event::DOWN && to != own.first.get() {
                let takes = send!(to, "acceptsFirstResponder"; bool);
                if takes && !super::control::only_by_keys(to) {
                    make_first(object, core::ptr::null(), to);
                }
            }
            match kind {
                event::DOWN => send!(to, "mouseDown:", event; ()),
                event::RIGHT_DOWN => send!(to, "rightMouseDown:", event; ()),
                _ => send!(to, "otherMouseDown:", event; ()),
            }
        }
        event::UP | event::RIGHT_UP | event::OTHER_UP | event::DRAGGED | event::RIGHT_DRAGGED | event::OTHER_DRAGGED => {
            let to = own.pressed.get();
            if to.is_null() {
                return;
            }
            objc::autorelease(objc::retain(to));
            match kind {
                event::UP => send!(to, "mouseUp:", event; ()),
                event::RIGHT_UP => send!(to, "rightMouseUp:", event; ()),
                event::OTHER_UP => send!(to, "otherMouseUp:", event; ()),
                event::DRAGGED => send!(to, "mouseDragged:", event; ()),
                event::RIGHT_DRAGGED => send!(to, "rightMouseDragged:", event; ()),
                _ => send!(to, "otherMouseDragged:", event; ()),
            }
            if matches!(kind, event::UP | event::RIGHT_UP | event::OTHER_UP) && app::pressed() == 0 {
                own.pressed.set(null_mut());
                view::track(content, Some(at), event);
            }
        }
        event::MOVED => {
            view::track(content, Some(at), event);
            if own.moves.get() {
                send!(first_of(object, core::ptr::null()), "mouseMoved:", event; ());
            }
        }
        event::WHEEL => {
            let to = under();
            if !to.is_null() {
                send!(to, "scrollWheel:", event; ());
            }
        }
        _ => {}
    }
}
/// What was pressed in it hears no more of the mouse: something is dragged now.
pub fn let_go(object: Id) {
    it(object).pressed.set(null_mut());
}
extern "C" fn take_kinds(object: Id, _: Sel, kinds: Id) {
    it(object).takes.set_copy(kinds);
}
extern "C" fn take_no_kinds(object: Id, _: Sel) {
    it(object).takes.set(null_mut());
}
pub fn takes(object: Id) -> Id {
    it(object).takes.get()
}
/// The pointer is not over it any more.
pub fn left(object: Id) {
    let content = it(object).content.get();
    if !content.is_null() {
        let event = event::new(9, object, Point { x: -1., y: -1. }, 0);
        view::track(content, None, event);
    }
}
extern "C" fn next_event(_: Id, _: Sel, mask: usize) -> Id {
    app::next(mask, f64::INFINITY, true)
}
extern "C" fn next_event_until(_: Id, _: Sel, mask: usize, until: Id, _: Id, takes: bool) -> Id {
    app::next(mask, if until.is_null() { 0. } else { crate::found::dates::seconds(until) }, takes)
}
extern "C" fn post_event(_: Id, _: Sel, event: Id, first: bool) {
    app::put(event, first);
}
extern "C" fn this_event(_: Id, _: Sel) -> Id {
    if app::app().is_null() { null_mut::<u8>() } else { send!(app::app(), "currentEvent") }
}

// Drawing.

/// This part, in the window's places, is to be drawn anew.
pub fn dirty(object: Id, r: Rect) {
    let own = it(object);
    if !r.is_empty() {
        let old = own.dirty.get();
        own.dirty.set(if old.is_empty() { r } else { old.both(&r) });
    }
}
fn all_of(object: Id) -> Rect {
    let own = it(object);
    Rect::new(0., 0., own.size.get().width, own.size.get().height + own.strip.get())
}
pub fn dirty_all(object: Id) {
    dirty(object, all_of(object));
}
extern "C" fn set_needs(object: Id, _: Sel, is: bool) {
    if is {
        dirty_all(object);
    }
}
fn strip_of(object: Id) -> f64 {
    let own = it(object);
    if own.style.get() & 1 == 0 || objc::is_kind(object, objc::class("NSPanel")) || own.then.borrow().is_some() { 0. } else { menu::strip_height() }
}
/// The program has another menu.
pub fn strips() {
    for one in all() {
        it(one).strip.set(strip_of(one));
        dirty_all(one);
    }
}
pub fn context(object: Id) -> Id {
    it(object).context.get()
}
extern "C" fn graphics(object: Id, _: Sel) -> Id {
    let context = context(object);
    if context.is_null() { context } else { send!(objc::class("NSGraphicsContext").cast(), "graphicsContextWithCGContext:flipped:", context, false) }
}
pub fn lay_out(object: Id) {
    let own = it(object);
    if own.unlaid.replace(false) && !own.content.get().is_null() {
        // Much is asked and said for it that nobody needs any more then.
        let wanted = objc::pooled(|| layout::window(own.content.get(), own.size.get()));
        if wanted != own.size.get() {
            resize(object, wanted);
            own.unlaid.set(false);
        }
    }
}
extern "C" fn lay_out_now(object: Id, _: Sel) {
    lay_out(object);
}
extern "C" fn display_now(object: Id, _: Sel) {
    display(object);
}
pub fn display_all() {
    for one in all() {
        display(one);
    }
}
/// Draw what changed, if the desktop shows it now; else it is done later.
pub fn display(object: Id) {
    let own = it(object);
    if !own.shown.get() {
        return;
    }
    lay_out(object);
    let strip = strip_of(object);
    if own.strip.replace(strip) != strip {
        dirty_all(object);
    }
    if own.dirty.get().is_empty() || !desk::is_ready(object) {
        return;
    }
    let whole = all_of(object);
    let size = desk::fits((whole.size.width as i32, whole.size.height as i32));
    let (width, height) = (size.0 as usize, size.1 as usize);
    let is_other = {
        let canvas = own.canvas.borrow();
        let canvas = canvas.borrow();
        (canvas.width, canvas.height) != (width, height)
    };
    if is_other {
        let Some(new) = Canvas::new(width, height) else { return };
        let new = Rc::new(RefCell::new(new));
        let context = draw::context_for(new.clone());
        own.context.set(context);
        objc::release(context);
        *own.canvas.borrow_mut() = new;
        dirty_all(object);
    }
    let changed = own.dirty.take().common(&Rect::new(0., 0., width as f64, height as f64));
    let changed = Rect::new(libm::floor(changed.at.x), libm::floor(changed.at.y), libm::ceil(changed.right()) - libm::floor(changed.at.x), libm::ceil(changed.top()) - libm::floor(changed.at.y));
    let context = own.context.get();
    if let Some(paint) = draw::context(context) {
        paint.save();
        paint.clip_to(&colour::rect(changed), false);
        objc::pooled(|| {
            draw::within(context, false, || {
                let behind = its_colour(object, core::ptr::null());
                colour::fill_with(changed, behind);
            });
            let content = own.content.get();
            if !content.is_null() {
                view::draw(content, context, changed);
            }
            draw::within(context, false, || menu::draw(object, own.size.get(), own.strip.get()));
        });
        paint.restore();
    }
    let area = Area::new(changed.at.x as i32, height as i32 - changed.top() as i32, changed.right() as i32, height as i32 - changed.at.y as i32);
    let canvas = own.canvas.borrow().clone();
    desk::show(object, &canvas.borrow(), area);
}
pub fn size(object: Id) -> Size {
    it(object).size.get()
}
