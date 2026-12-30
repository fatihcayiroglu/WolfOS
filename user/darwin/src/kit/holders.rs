//! Views that hold others: one that scrolls, pages with tabs, boxes.

use alloc::vec::Vec;
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use super::{
    app,
    control::{has_keys, paint},
    event, layout, look, things,
    things::Side,
    view,
    view::{bounds_of, flipped, place_of, redraw},
    window,
};
use crate::{
    found::{Held, alike, list, text},
    graph,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};
use wolfos_cocoa::{
    paint::Colour,
    shape::{Point, Rect, Size},
};

#[derive(Default)]
struct Scroll {
    clip: Cell<usize>,
    /// What the heads of a table's columns are seen in.
    head: Cell<usize>,
    across: Cell<bool>,
    down: Cell<bool>,
    hides: Cell<bool>,
    edge: Cell<usize>,
    bare: Cell<bool>,
    back: Held,
    tiles: Cell<bool>,
    /// Which bars one sees now.
    seen: Cell<(bool, bool)>,
}
keeps!(Scroll);
#[derive(Default)]
struct Clip(Cell<usize>);
keeps!(Clip);
#[derive(Default)]
struct Tabs {
    pages: RefCell<Vec<Id>>,
    chosen: Cell<usize>,
    delegate: Cell<usize>,
    font: Held,
    kind: Cell<usize>,
}
keeps!(Tabs);
#[derive(Default)]
struct Page {
    label: Held,
    name: Held,
    view: Held,
    of: Cell<usize>,
    first: Cell<usize>,
}
keeps!(Page);
struct Holder {
    title: Held,
    content: Held,
    kind: Cell<usize>,
    edge: Cell<usize>,
    place: Cell<usize>,
    unseen: Cell<bool>,
    margins: Cell<Size>,
    upright: Cell<bool>,
    font: Held,
    fill: Held,
    line: Held,
    round: Cell<f64>,
    width: Cell<f64>,
}
impl Default for Holder {
    fn default() -> Self {
        Self {
            title: Held::default(),
            content: Held::default(),
            kind: Cell::new(0),
            edge: Cell::new(3),
            place: Cell::new(2),
            unseen: Cell::new(false),
            margins: Cell::new(Size { width: 5., height: 5. }),
            upright: Cell::new(false),
            font: Held::default(),
            fill: Held::default(),
            line: Held::default(),
            round: Cell::new(6.),
            width: Cell::new(1.),
        }
    }
}
keeps!(Holder);

pub const CLASSES: &[Own] = &[
    Own { name: "NSClipView", parent: "NSView", keeps: keeping::<Clip>(), does: does! {
        "isFlipped" clip_flipped; "documentView" clip_document; "setDocumentView:" clip_set_document; "scrollToPoint:" clip_scroll; "setBoundsOrigin:" clip_scroll; "documentRect" clip_all;
        "documentVisibleRect" clip_seen; "setDrawsBackground:" super::ignored; "setBackgroundColor:" super::ignored; "setCopiesOnScroll:" super::ignored; "constrainScrollPoint:" clip_near;
    }, class_does: &[] },
    Own { name: "NSScrollView", parent: "NSView", keeps: keeping::<Scroll>(), does: does! {
        "initWithFrame:" scroll_init; "isFlipped" super::yes; "contentView" scroll_clip; "documentView" scroll_document; "setDocumentView:" scroll_set_document; "contentSize" scroll_room;
        "documentVisibleRect" scroll_seen; "hasVerticalScroller" scroll_down; "setHasVerticalScroller:" scroll_set_down; "hasHorizontalScroller" scroll_across;
        "setHasHorizontalScroller:" scroll_set_across; "autohidesScrollers" scroll_hides; "setAutohidesScrollers:" scroll_set_hides; "borderType" scroll_edge; "setBorderType:" scroll_set_edge;
        "drawsBackground" scroll_draws; "setDrawsBackground:" scroll_set_draws; "backgroundColor" scroll_back; "setBackgroundColor:" scroll_set_back; "setFrameSize:" scroll_set_size;
        "tile" scroll_tile; "reflectScrolledClipView:" super::ignored; "drawRect:" scroll_draw; "mouseDown:" scroll_press; "scrollWheel:" scroll_wheel;
        "setHasHorizontalRuler:" super::ignored; "setHasVerticalRuler:" super::ignored; "setRulersVisible:" super::ignored; "setScrollerKnobStyle:" super::ignored; "setScrollerStyle:" super::ignored;
        "setScrollsDynamically:" super::ignored; "setFindBarPosition:" super::ignored; "setUsesPredominantAxisScrolling:" super::ignored; "setHorizontalScrollElasticity:" super::ignored;
        "setVerticalScrollElasticity:" super::ignored; "setAllowsMagnification:" super::ignored; "setLineScroll:" super::control::ignored_number; "setPageScroll:" super::control::ignored_number;
        "setHorizontalLineScroll:" super::control::ignored_number; "setVerticalLineScroll:" super::control::ignored_number;
        "setHorizontalPageScroll:" super::control::ignored_number; "setVerticalPageScroll:" super::control::ignored_number; "setAutomaticallyAdjustsContentInsets:" super::ignored;
    }, class_does: &[] },
    Own { name: "NSTabView", parent: "NSView", keeps: keeping::<Tabs>(), does: does! {
        "dealloc" tabs_end; "addTabViewItem:" tabs_add; "insertTabViewItem:atIndex:" tabs_insert; "removeTabViewItem:" tabs_remove; "numberOfTabViewItems" tabs_count; "tabViewItems" tabs_all;
        "tabViewItemAtIndex:" tabs_at; "indexOfTabViewItem:" tabs_place; "indexOfTabViewItemWithIdentifier:" tabs_place_of; "selectedTabViewItem" tabs_chosen; "selectTabViewItem:" tabs_choose;
        "selectTabViewItemAtIndex:" tabs_choose_at; "selectTabViewItemWithIdentifier:" tabs_choose_name; "selectFirstTabViewItem:" tabs_first; "selectLastTabViewItem:" tabs_last;
        "selectNextTabViewItem:" tabs_next; "selectPreviousTabViewItem:" tabs_previous; "delegate" tabs_delegate; "setDelegate:" tabs_set_delegate; "font" tabs_font; "setFont:" tabs_set_font;
        "tabViewType" tabs_kind; "setTabViewType:" tabs_set_kind; "contentRect" tabs_room; "minimumSize" tabs_least; "setControlSize:" super::ignored; "setDrawsBackground:" super::ignored;
        "setAllowsTruncatedLabels:" super::ignored; "setFrameSize:" tabs_set_size; "drawRect:" tabs_draw; "mouseDown:" tabs_press; "keyDown:" tabs_key; "acceptsFirstResponder" tabs_has_keys;
    }, class_does: &[] },
    Own { name: "NSTabViewItem", parent: "NSObject", keeps: keeping::<Page>(), does: does! {
        "initWithIdentifier:" page_init; "label" page_label; "setLabel:" page_set_label; "identifier" page_name; "setIdentifier:" page_set_name; "view" page_view; "setView:" page_set_view;
        "tabView" page_tabs; "tabState" page_state; "setToolTip:" super::ignored; "setImage:" super::ignored; "initialFirstResponder" page_first; "setInitialFirstResponder:" page_set_first;
    }, class_does: does! { "tabViewItemWithViewController:" super::nil; } },
    Own { name: "NSBox", parent: "NSView", keeps: keeping::<Holder>(), does: does! {
        "initWithFrame:" box_init; "title" box_title; "setTitle:" box_set_title; "contentView" box_content; "setContentView:" box_set_content; "boxType" box_kind; "setBoxType:" box_set_kind;
        "borderType" box_edge; "setBorderType:" box_set_edge; "titlePosition" box_place; "setTitlePosition:" box_set_place; "isTransparent" box_unseen; "setTransparent:" box_set_unseen;
        "contentViewMargins" box_margins; "setContentViewMargins:" box_set_margins; "titleFont" box_font; "setTitleFont:" box_set_font; "fillColor" box_fill; "setFillColor:" box_set_fill;
        "borderColor" box_line; "setBorderColor:" box_set_line; "cornerRadius" box_round; "setCornerRadius:" box_set_round; "borderWidth" box_width; "setBorderWidth:" box_set_width;
        "drawRect:" box_draw; "setFrameSize:" box_set_size; "intrinsicContentSize" box_size; "sizeToFit" box_fit; "setFrameFromContentFrame:" box_from_content;
    }, class_does: &[] },
];

/// How far from the edges of its parent a view is held, if it is.
pub fn insets(parent: Id, child: Id) -> Option<(f64, f64, f64, f64)> {
    if parent.is_null() {
        None
    } else if objc::is_kind(parent, objc::class("NSTabView")) {
        let page = chosen_page(parent);
        (!page.is_null() && kept::<Page>(page).view.get() == child).then(|| tab_insets(parent))
    } else if objc::is_kind(parent, objc::class("NSBox")) {
        (kept::<Holder>(parent).content.get() == child).then(|| box_insets(parent))
    } else {
        None
    }
}
/// A child goes where the insets have it.
fn hold(parent: Id, child: Id) {
    let Some((left, top, right, bottom)) = insets(parent, child) else { return };
    let room = bounds_of(parent);
    let y = if flipped(parent) { room.at.y + top } else { room.at.y + bottom };
    send!(child, "setFrame:", Rect::new(room.at.x + left, y, (room.size.width - left - right).max(0.), (room.size.height - top - bottom).max(0.)); ());
}

// What one sees a part of.

const BAR: f64 = 12.;
fn clip_kept(clip: Id) -> &'static Clip {
    kept::<Clip>(clip)
}
fn is_clip(view: Id) -> bool {
    !view.is_null() && objc::is_kind(view, objc::class("NSClipView"))
}
fn document_of(clip: Id) -> Id {
    clip_kept(clip).0.get() as Id
}
pub fn is_document(view: Id) -> bool {
    let parent = view::of(view).parent.get();
    is_clip(parent) && document_of(parent) == view
}
/// How much of it one could see.
pub fn room_of(document: Id) -> Size {
    if is_document(document) { view::of(view::of(document).parent.get()).frame.get().size } else { Size::default() }
}
extern "C" fn clip_flipped(object: Id, _: Sel) -> bool {
    flipped(document_of(object))
}
extern "C" fn clip_document(object: Id, _: Sel) -> Id {
    document_of(object)
}
extern "C" fn clip_set_document(object: Id, _: Sel, new: Id) {
    let old = document_of(object);
    if old == new {
        return;
    }
    clip_kept(object).0.set(new as usize);
    if !old.is_null() {
        send!(old, "removeFromSuperview"; ());
    }
    if !new.is_null() {
        send!(object, "addSubview:", new; ());
    }
    view::set_from(object, sel!("setBoundsOrigin:"), Point::default());
    let outer = view::of(object).parent.get();
    if !outer.is_null() && objc::is_kind(outer, objc::class("NSScrollView")) {
        tile(outer);
        // What is written from above is seen from there.
        scroll(object, Point::default());
    }
}
extern "C" fn clip_all(object: Id, _: Sel) -> Rect {
    let document = document_of(object);
    if document.is_null() { bounds_of(object) } else { view::of(document).frame.get() }
}
extern "C" fn clip_seen(object: Id, name: Sel) -> Rect {
    bounds_of(object).common(&clip_all(object, name))
}
extern "C" fn clip_near(object: Id, name: Sel, to: Point) -> Point {
    let (all, room) = (clip_all(object, name), view::of(object).frame.get().size);
    let near = |to: f64, from: f64, size: f64, room: f64| to.min(from + size - room).max(from);
    Point { x: libm::round(near(to.x, all.at.x, all.size.width, room.width)), y: libm::round(near(to.y, all.at.y, all.size.height, room.height)) }
}
extern "C" fn clip_scroll(object: Id, _: Sel, to: Point) {
    scroll(object, to);
}
/// Whether it went anywhere.
pub fn scroll(clip: Id, to: Point) -> bool {
    let to = clip_near(clip, core::ptr::null(), to);
    if view::of(clip).from.get() == to {
        return false;
    }
    view::set_from(clip, sel!("setBoundsOrigin:"), to);
    let outer = view::of(clip).parent.get();
    window::needs_layout(view::of(clip).window.get());
    if !outer.is_null() {
        redraw(outer);
        if objc::is_kind(outer, objc::class("NSScrollView")) && scroller(outer).clip.get() == clip as usize && scroller(outer).head.get() != 0 {
            view::set_from(scroller(outer).head.get() as Id, sel!("setBoundsOrigin:"), Point { x: to.x, y: 0. });
        }
        if objc::responds(outer, sel!("reflectScrolledClipView:")) {
            send!(outer, "reflectScrolledClipView:", clip; ());
        }
    }
    true
}
/// What is in a clip has another size.
pub fn document_changed(document: Id) {
    if is_document(document) {
        let clip = view::of(document).parent.get();
        let outer = view::of(clip).parent.get();
        if !outer.is_null() && objc::is_kind(outer, objc::class("NSScrollView")) {
            tile(outer);
        }
        scroll(clip, view::of(clip).from.get());
    }
}

fn scroller(object: Id) -> &'static Scroll {
    kept::<Scroll>(object)
}
extern "C" fn scroll_init(object: Id, _: Sel, frame: Rect) -> Id {
    view::of(object).frame.set(frame);
    let clip = objc::autorelease(objc::new("NSClipView"));
    scroller(object).clip.set(clip as usize);
    send!(object, "addSubview:", clip; ());
    tile(object);
    object
}
extern "C" fn scroll_clip(object: Id, _: Sel) -> Id {
    scroller(object).clip.get() as Id
}
extern "C" fn scroll_document(object: Id, name: Sel) -> Id {
    document_of(scroll_clip(object, name))
}
extern "C" fn scroll_set_document(object: Id, name: Sel, new: Id) {
    send!(scroll_clip(object, name), "setDocumentView:", new; ());
}
extern "C" fn scroll_room(object: Id, name: Sel) -> Size {
    view::of(scroll_clip(object, name)).frame.get().size
}
extern "C" fn scroll_seen(object: Id, name: Sel) -> Rect {
    clip_seen(scroll_clip(object, name), name)
}
extern "C" fn scroll_set_size(object: Id, name: Sel, to: Size) {
    view::set_size(object, name, to);
    tile(object);
}
extern "C" fn scroll_tile(object: Id, _: Sel) {
    tile(object);
}
/// The clip of the heads, if what is seen is a table that has some.
fn head_in(object: Id) -> Id {
    let kept = scroller(object);
    let document = document_of(kept.clip.get() as Id);
    let wanted = if !document.is_null() && objc::is_kind(document, objc::class("NSTableView")) { send!(document, "headerView") } else { null_mut() };
    let mut clip = kept.head.get() as Id;
    if clip.is_null() && !wanted.is_null() {
        clip = objc::autorelease(objc::new("NSClipView"));
        kept.head.set(clip as usize);
        send!(object, "addSubview:", clip; ());
    }
    if clip.is_null() {
        return clip;
    }
    send!(clip, "setDocumentView:", wanted; ());
    send!(clip, "setHidden:", wanted.is_null(); ());
    if wanted.is_null() { null_mut() } else { clip }
}
/// Where the bars and what is seen go. A bar takes room, for which what is in
/// it may then need another bar, or another size.
fn tile(object: Id) {
    let kept = scroller(object);
    let clip = kept.clip.get() as Id;
    if clip.is_null() || kept.tiles.replace(true) {
        return;
    }
    let edge = if kept.edge.get() == 0 { 0. } else { 1. };
    let whole = bounds_of(object).within(edge, edge);
    let head = head_in(object);
    let high = if head.is_null() { 0. } else { view::of(document_of(head)).frame.get().size.height.min(whole.size.height) };
    let room = Rect::new(whole.at.x, whole.at.y + high, whole.size.width, whole.size.height - high);
    let mut seen = (kept.across.get() && !kept.hides.get(), kept.down.get() && !kept.hides.get());
    for _ in 0..3 {
        let place = Rect::new(room.at.x, room.at.y, (room.size.width - if seen.1 { BAR } else { 0. }).max(0.), (room.size.height - if seen.0 { BAR } else { 0. }).max(0.));
        send!(clip, "setFrame:", place; ());
        let document = document_of(clip);
        if document.is_null() {
            break;
        }
        if objc::is_kind(document, objc::class("NSTextView")) {
            send!(document, "sizeToFit"; ());
        } else if objc::is_kind(document, objc::class("NSTableView")) {
            send!(document, "tile"; ());
        }
        let size = view::of(document).frame.get().size;
        let needs = (seen.0 || (kept.across.get() && size.width > place.size.width), seen.1 || (kept.down.get() && size.height > place.size.height));
        if needs == seen {
            break;
        }
        seen = needs;
    }
    if !head.is_null() {
        send!(head, "setFrame:", Rect::new(whole.at.x, whole.at.y, whole.size.width, high); ());
    }
    kept.seen.set(seen);
    kept.tiles.set(false);
    scroll(clip, view::of(clip).from.get());
    redraw(object);
}
macro_rules! parts {
    ($($get:ident $set:ident $kept:ident $part:ident $kind:ty, $after:ident;)*) => { $(
        extern "C" fn $get(object: Id, _: Sel) -> $kind {
            kept::<$kept>(object).$part.get()
        }
        extern "C" fn $set(object: Id, _: Sel, new: $kind) {
            kept::<$kept>(object).$part.set(new);
            $after(object);
        }
    )* };
}
parts! {
    scroll_across scroll_set_across Scroll across bool, tile;
    scroll_down scroll_set_down Scroll down bool, tile;
    scroll_hides scroll_set_hides Scroll hides bool, tile;
    scroll_edge scroll_set_edge Scroll edge usize, tile;
    scroll_back scroll_set_back Scroll back Id, redraw;
    tabs_kind tabs_set_kind Tabs kind usize, tabs_changed;
    box_edge box_set_edge Holder edge usize, box_changed;
    box_place box_set_place Holder place usize, box_changed;
    box_unseen box_set_unseen Holder unseen bool, redraw;
    box_margins box_set_margins Holder margins Size, box_changed;
    box_fill box_set_fill Holder fill Id, redraw;
    box_line box_set_line Holder line Id, redraw;
    box_round box_set_round Holder round f64, redraw;
    box_width box_set_width Holder width f64, box_changed;
}
extern "C" fn scroll_draws(object: Id, _: Sel) -> bool {
    !scroller(object).bare.get()
}
extern "C" fn scroll_set_draws(object: Id, _: Sel, on: bool) {
    scroller(object).bare.set(!on);
    redraw(object);
}
/// The way of a bar, and its knob: for the one that goes down if `down`.
fn bar(object: Id, down: bool) -> Option<(Rect, Rect)> {
    let kept = scroller(object);
    let clip = kept.clip.get() as Id;
    let seen = kept.seen.get();
    if !(if down { seen.1 } else { seen.0 }) {
        return None;
    }
    let (room, place) = (bounds_of(object), view::of(clip).frame.get());
    let (all, now) = (clip_all(clip, core::ptr::null()), bounds_of(clip));
    let edge = place.at.x - room.at.x;
    let way = if down { Rect::new(room.right() - edge - BAR, place.at.y, BAR, place.size.height) } else { Rect::new(place.at.x, room.top() - edge - BAR, place.size.width, BAR) };
    let (length, size, seen, from) = if down { (way.size.height, all.size.height, now.size.height, now.at.y - all.at.y) } else { (way.size.width, all.size.width, now.size.width, now.at.x - all.at.x) };
    if size <= seen {
        return Some((way, Rect::default()));
    }
    let knob = (length * seen / size).max(24.).min(length);
    let share = (from / (size - seen)).clamp(0., 1.);
    // What does not go down goes up.
    let share = if down && !flipped(clip) { 1. - share } else { share };
    let at = (length - knob) * share;
    Some((way, if down { Rect::new(way.at.x + 2., way.at.y + at, BAR - 4., knob) } else { Rect::new(way.at.x + at, way.at.y + 2., knob, BAR - 4.) }))
}
extern "C" fn scroll_draw(object: Id, _: Sel, part: Rect) {
    let kept = scroller(object);
    paint(|to| {
        if !kept.bare.get() {
            let back = kept.back.get();
            to.fill_rect(part, if back.is_null() { Colour::of(look::PAPER) } else { graph::colour_of(back) });
        }
        for down in [false, true] {
            if let Some((way, knob)) = bar(object, down) {
                to.fill_rect(way, Colour::of(look::BAR));
                if !knob.is_empty() {
                    to.fill_round(knob, 4., Colour::of(look::OFF));
                }
            }
        }
        if kept.seen.get() == (true, true) {
            let place = view::of(kept.clip.get() as Id).frame.get();
            to.fill_rect(Rect::new(place.right(), place.top(), BAR, BAR), Colour::of(look::BAR));
        }
        if kept.edge.get() != 0 {
            to.frame(bounds_of(object), 0., 1., Colour::of(look::EDGE));
        }
    });
}
extern "C" fn scroll_press(object: Id, _: Sel, event: Id) {
    let clip = scroller(object).clip.get() as Id;
    let at = place_of(object, event);
    let Some((down, way, knob)) = [true, false].into_iter().find_map(|down| bar(object, down).filter(|one| one.0.has(at)).map(|one| (down, one.0, one.1))) else { return };
    if knob.is_empty() {
        return;
    }
    objc::retain(object);
    let along = |p: Point| if down { p.y } else { p.x };
    let (start, size) = (along(way.at), if down { way.size.height } else { way.size.width });
    let (knob_at, knob_size) = (along(knob.at), if down { knob.size.height } else { knob.size.width });
    // Beside the knob it comes to the pointer.
    let hold = if knob.has(at) || (along(at) >= knob_at && along(at) < knob_at + knob_size) { along(at) - knob_at } else { knob_size / 2. };
    let go = |event: Id| {
        let share = ((along(place_of(object, event)) - hold - start) / (size - knob_size).max(1.)).clamp(0., 1.);
        let (all, now) = (clip_all(clip, core::ptr::null()), bounds_of(clip));
        let share = if down && !flipped(clip) { 1. - share } else { share };
        let to = if down { Point { x: now.at.x, y: all.at.y + share * (all.size.height - now.size.height) } } else { Point { x: all.at.x + share * (all.size.width - now.size.width), y: now.at.y } };
        scroll(clip, to);
    };
    go(event);
    app::follow(|event, _| {
        if !event.is_null() {
            go(event);
        }
    });
    objc::autorelease(object);
}
extern "C" fn scroll_wheel(object: Id, name: Sel, event: Id) {
    let clip = scroller(object).clip.get() as Id;
    let (by, now) = (event::of(event).scroll.get(), view::of(clip).from.get());
    let y = if flipped(clip) { now.y - by.y } else { now.y + by.y };
    if !scroll(clip, Point { x: now.x - by.x, y }) {
        // At its end, one around it may go on.
        view::pass(object, name, event);
    }
}

// Pages with tabs.

const TAB: f64 = 28.;
fn tabs(object: Id) -> &'static Tabs {
    kept::<Tabs>(object)
}
fn pages(object: Id) -> Vec<Id> {
    tabs(object).pages.borrow().clone()
}
fn chosen_page(object: Id) -> Id {
    tabs(object).pages.borrow().get(tabs(object).chosen.get()).copied().unwrap_or(null_mut())
}
/// Those without tabs have no room for them.
fn has_tabs(object: Id) -> bool {
    tabs(object).kind.get() < 4
}
fn tab_insets(object: Id) -> (f64, f64, f64, f64) {
    match tabs(object).kind.get() {
        6 => (0., 0., 0., 0.),
        kind if kind >= 4 => (4., 4., 4., 4.),
        _ => (8., TAB + 6., 8., 8.),
    }
}
fn tabs_changed(object: Id) {
    let page = chosen_page(object);
    if !page.is_null() {
        hold(object, page_view(page, core::ptr::null()));
    }
    layout::needs(object);
    redraw(object);
}
extern "C" fn tabs_end(object: Id, name: Sel) {
    for page in tabs(object).pages.take() {
        kept::<Page>(page).of.set(0);
        objc::release(page);
    }
    view::end(object, name);
}
extern "C" fn tabs_set_size(object: Id, name: Sel, to: Size) {
    view::set_size(object, name, to);
    let page = chosen_page(object);
    if !page.is_null() {
        hold(object, page_view(page, name));
    }
}
extern "C" fn tabs_insert(object: Id, name: Sel, page: Id, at: usize) {
    if page.is_null() || kept::<Page>(page).of.get() != 0 {
        return;
    }
    let before = chosen_page(object);
    let count = pages(object).len();
    tabs(object).pages.borrow_mut().insert(at.min(count), objc::retain(page));
    kept::<Page>(page).of.set(object as usize);
    if before.is_null() {
        show_page(object, page, name);
    } else {
        tabs(object).chosen.set(tabs_place(object, name, before) as usize);
    }
    tabs_changed(object);
}
extern "C" fn tabs_add(object: Id, name: Sel, page: Id) {
    tabs_insert(object, name, page, usize::MAX);
}
extern "C" fn tabs_remove(object: Id, name: Sel, page: Id) {
    let at = tabs_place(object, name, page);
    if at < 0 {
        return;
    }
    let was = chosen_page(object);
    if was == page {
        send!(page_view(page, name), "removeFromSuperview"; ());
    }
    tabs(object).pages.borrow_mut().remove(at as usize);
    kept::<Page>(page).of.set(0);
    objc::autorelease(page);
    if was == page {
        let next = pages(object).get((at as usize).min(pages(object).len().saturating_sub(1))).copied();
        tabs(object).chosen.set(0);
        if let Some(next) = next {
            show_page(object, next, name);
        }
    } else {
        tabs(object).chosen.set(tabs_place(object, name, was) as usize);
    }
    tabs_changed(object);
}
extern "C" fn tabs_count(object: Id, _: Sel) -> i64 {
    pages(object).len() as i64
}
extern "C" fn tabs_all(object: Id, _: Sel) -> Id {
    list::make(&pages(object))
}
extern "C" fn tabs_at(object: Id, name: Sel, at: usize) -> Id {
    let all = pages(object);
    all.get(at).copied().unwrap_or_else(|| crate::found::out_of_bounds(object, name, at, all.len()))
}
extern "C" fn tabs_place(object: Id, _: Sel, page: Id) -> i64 {
    pages(object).into_iter().position(|one| one == page).map_or(-1, |n| n as i64)
}
extern "C" fn tabs_place_of(object: Id, _: Sel, name: Id) -> i64 {
    pages(object).into_iter().position(|one| alike(kept::<Page>(one).name.get(), name)).map_or(-1, |n| n as i64)
}
extern "C" fn tabs_chosen(object: Id, _: Sel) -> Id {
    chosen_page(object)
}
/// Its view comes into ours.
fn show_page(object: Id, page: Id, name: Sel) {
    tabs(object).chosen.set(tabs_place(object, name, page).max(0) as usize);
    let view = page_view(page, name);
    view::of(view).tied.set(false);
    send!(object, "addSubview:", view; ());
    hold(object, view);
}
extern "C" fn tabs_choose(object: Id, name: Sel, page: Id) {
    let before = chosen_page(object);
    if page == before || tabs_place(object, name, page) < 0 {
        return;
    }
    let delegate = tabs(object).delegate.get() as Id;
    if objc::responds(delegate, sel!("tabView:shouldSelectTabViewItem:")) && !send!(delegate, "tabView:shouldSelectTabViewItem:", object, page; bool) {
        return;
    }
    if objc::responds(delegate, sel!("tabView:willSelectTabViewItem:")) {
        send!(delegate, "tabView:willSelectTabViewItem:", object, page; ());
    }
    if !before.is_null() {
        send!(page_view(before, name), "removeFromSuperview"; ());
    }
    show_page(object, page, name);
    tabs_changed(object);
    let window = view::of(object).window.get();
    let first = kept::<Page>(page).first.get() as Id;
    if !window.is_null() && !first.is_null() {
        send!(window, "makeFirstResponder:", first; bool);
    }
    if objc::responds(delegate, sel!("tabView:didSelectTabViewItem:")) {
        send!(delegate, "tabView:didSelectTabViewItem:", object, page; ());
    }
}
extern "C" fn tabs_choose_at(object: Id, name: Sel, at: usize) {
    tabs_choose(object, name, tabs_at(object, name, at));
}
extern "C" fn tabs_choose_name(object: Id, name: Sel, one: Id) {
    let at = tabs_place_of(object, name, one);
    if at >= 0 {
        tabs_choose_at(object, name, at as usize);
    }
}
fn tabs_step(object: Id, to: i64) {
    let count = pages(object).len() as i64;
    if (0..count).contains(&to) {
        tabs_choose_at(object, sel!("selectTabViewItemAtIndex:"), to as usize);
    }
}
extern "C" fn tabs_first(object: Id, _: Sel, _: Id) {
    tabs_step(object, 0);
}
extern "C" fn tabs_last(object: Id, _: Sel, _: Id) {
    tabs_step(object, pages(object).len() as i64 - 1);
}
extern "C" fn tabs_next(object: Id, _: Sel, _: Id) {
    tabs_step(object, tabs(object).chosen.get() as i64 + 1);
}
extern "C" fn tabs_previous(object: Id, _: Sel, _: Id) {
    tabs_step(object, tabs(object).chosen.get() as i64 - 1);
}
extern "C" fn tabs_delegate(object: Id, _: Sel) -> Id {
    tabs(object).delegate.get() as Id
}
extern "C" fn tabs_set_delegate(object: Id, _: Sel, new: Id) {
    tabs(object).delegate.set(new as usize);
}
extern "C" fn tabs_font(object: Id, _: Sel) -> Id {
    let own = tabs(object).font.get();
    if own.is_null() { things::new_font(13., false, false, false) } else { own }
}
extern "C" fn tabs_set_font(object: Id, _: Sel, new: Id) {
    tabs(object).font.set(new);
    tabs_changed(object);
}
extern "C" fn tabs_room(object: Id, _: Sel) -> Rect {
    let (left, top, right, bottom) = tab_insets(object);
    let room = bounds_of(object);
    Rect::new(room.at.x + left, room.at.y + if flipped(object) { top } else { bottom }, room.size.width - left - right, room.size.height - top - bottom)
}
/// The tabs, from left to right.
fn tab_places(object: Id) -> Vec<(Vec<u16>, Rect)> {
    let font = tabs_font(object, core::ptr::null());
    let room = bounds_of(object);
    let mut x = room.at.x + 8.;
    let y = if flipped(object) { room.at.y } else { room.top() - TAB };
    pages(object).into_iter().map(|page| {
        let label = text::units(kept::<Page>(page).label.get());
        let wide = libm::ceil(things::width_of(&label, font)) + 24.;
        let place = Rect::new(x, y, wide, TAB);
        x += wide;
        (label, place)
    }).collect()
}
extern "C" fn tabs_least(object: Id, _: Sel) -> Size {
    let (left, top, right, bottom) = tab_insets(object);
    let wide = if has_tabs(object) { tab_places(object).last().map_or(0., |one| one.1.right() - bounds_of(object).at.x + 8.) } else { 0. };
    Size { width: wide.max(left + right), height: top + bottom }
}
extern "C" fn tabs_draw(object: Id, _: Sel, _: Rect) {
    if tabs(object).kind.get() == 6 {
        return;
    }
    let (room, up) = (bounds_of(object), flipped(object));
    let top = if has_tabs(object) { TAB } else { 0. };
    let page = Rect::new(room.at.x, room.at.y + if up { top } else { 0. }, room.size.width, room.size.height - top);
    paint(|to| {
        to.fill_round(page, 6., Colour::of(look::PAPER).mixed(&Colour::of(look::GROUND), 0.5));
        to.frame(page, 6., 1., Colour::of(look::EDGE));
    });
    if !has_tabs(object) {
        return;
    }
    let font = tabs_font(object, core::ptr::null());
    for (n, (label, place)) in tab_places(object).into_iter().enumerate() {
        let on = n == tabs(object).chosen.get();
        if on {
            // A line in the accent's colour below its name.
            let line = Rect::new(place.at.x + 8., if up { place.top() - 3. } else { place.at.y }, place.size.width - 16., 3.);
            paint(|to| to.fill_round(line, 1.5, Colour::of(look::ACCENT)));
            if has_keys(object) {
                paint(|to| to.frame(place.within(2., 3.), 5., 2., Colour::of(look::ACCENT)));
            }
        }
        things::draw_in(&label, font, place, Side::Middle, up, Colour::of(if on { look::INK } else { look::FAINT }));
    }
}
extern "C" fn tabs_press(object: Id, name: Sel, event: Id) {
    let at = place_of(object, event);
    if has_tabs(object)
        && let Some(n) = tab_places(object).iter().position(|one| one.1.has(at))
    {
        tabs_choose_at(object, name, n);
    } else {
        view::pass(object, name, event);
    }
}
extern "C" fn tabs_key(object: Id, name: Sel, event: Id) {
    let now = tabs(object).chosen.get() as i64;
    match event::units(event).first() {
        Some(0xf702) => tabs_step(object, now - 1),
        Some(0xf703) => tabs_step(object, now + 1),
        _ => view::pass(object, name, event),
    }
}
extern "C" fn tabs_has_keys(object: Id, _: Sel) -> bool {
    has_tabs(object) && !pages(object).is_empty()
}

fn page(object: Id) -> &'static Page {
    kept::<Page>(object)
}
extern "C" fn page_init(object: Id, _: Sel, name: Id) -> Id {
    page(object).name.set(name);
    page(object).label.set(text::make(""));
    object
}
extern "C" fn page_label(object: Id, _: Sel) -> Id {
    page(object).label.get()
}
extern "C" fn page_set_label(object: Id, _: Sel, label: Id) {
    page(object).label.set_copy(label);
    let tabs = page(object).of.get() as Id;
    if !tabs.is_null() {
        tabs_changed(tabs);
    }
}
extern "C" fn page_name(object: Id, _: Sel) -> Id {
    page(object).name.get()
}
extern "C" fn page_set_name(object: Id, _: Sel, name: Id) {
    page(object).name.set(name);
}
extern "C" fn page_view(object: Id, _: Sel) -> Id {
    let kept = page(object);
    if kept.view.get().is_null() {
        kept.view.set(objc::autorelease(objc::new("NSView")));
    }
    kept.view.get()
}
extern "C" fn page_set_view(object: Id, name: Sel, new: Id) {
    let kept = page(object);
    let tabs = kept.of.get() as Id;
    let seen = !tabs.is_null() && chosen_page(tabs) == object;
    if seen {
        send!(page_view(object, name), "removeFromSuperview"; ());
    }
    kept.view.set(new);
    if seen {
        show_page(tabs, object, name);
        tabs_changed(tabs);
    }
}
extern "C" fn page_tabs(object: Id, _: Sel) -> Id {
    page(object).of.get() as Id
}
extern "C" fn page_state(object: Id, _: Sel) -> usize {
    let tabs = page(object).of.get() as Id;
    if !tabs.is_null() && chosen_page(tabs) == object { 0 } else { 1 }
}
extern "C" fn page_first(object: Id, _: Sel) -> Id {
    page(object).first.get() as Id
}
extern "C" fn page_set_first(object: Id, _: Sel, view: Id) {
    page(object).first.set(view as usize);
}

// Boxes, and lines.

const LINE: usize = 2;
fn holder(object: Id) -> &'static Holder {
    kept::<Holder>(object)
}
extern "C" fn box_init(object: Id, _: Sel, frame: Rect) -> Id {
    view::of(object).frame.set(frame);
    let kept = holder(object);
    kept.upright.set(frame.size.height > frame.size.width);
    kept.title.set(text::make("Title"));
    box_set_content(object, core::ptr::null(), objc::autorelease(objc::new("NSView")));
    object
}
fn has_title(object: Id) -> bool {
    let kept = holder(object);
    kept.place.get() != 0 && kept.kind.get() != LINE && !text::units(kept.title.get()).is_empty()
}
fn title_height(object: Id) -> f64 {
    if has_title(object) {
        let (up, down) = things::height_of(box_font(object, core::ptr::null()));
        up + down + 4.
    } else {
        0.
    }
}
fn box_insets(object: Id) -> (f64, f64, f64, f64) {
    let kept = holder(object);
    let edge = if kept.edge.get() == 0 { 0. } else { kept.width.get() };
    let (x, y) = (kept.margins.get().width + edge, kept.margins.get().height + edge);
    (x, y + title_height(object), x, y)
}
fn box_changed(object: Id) {
    let content = holder(object).content.get();
    if !content.is_null() {
        hold(object, content);
    }
    layout::needs(object);
    redraw(object);
}
extern "C" fn box_set_size(object: Id, name: Sel, to: Size) {
    view::set_size(object, name, to);
    let content = holder(object).content.get();
    if !content.is_null() {
        hold(object, content);
    }
}
extern "C" fn box_title(object: Id, _: Sel) -> Id {
    holder(object).title.get()
}
extern "C" fn box_set_title(object: Id, _: Sel, title: Id) {
    holder(object).title.set_copy(title);
    box_changed(object);
}
extern "C" fn box_content(object: Id, _: Sel) -> Id {
    holder(object).content.get()
}
extern "C" fn box_set_content(object: Id, _: Sel, new: Id) {
    let old = holder(object).content.get();
    if old == new {
        return;
    }
    if !old.is_null() {
        send!(old, "removeFromSuperview"; ());
    }
    holder(object).content.set(new);
    if !new.is_null() {
        view::of(new).tied.set(false);
        send!(object, "addSubview:", new; ());
    }
    box_changed(object);
}
extern "C" fn box_kind(object: Id, _: Sel) -> usize {
    holder(object).kind.get()
}
extern "C" fn box_set_kind(object: Id, name: Sel, kind: usize) {
    holder(object).kind.set(kind);
    if kind == LINE {
        // Nothing is in a line.
        box_set_content(object, name, null_mut());
        let upright = holder(object).upright.get();
        view::of(object).hug.set(if upright { [750., 250.] } else { [250., 750.] });
    }
    box_changed(object);
}
extern "C" fn box_font(object: Id, _: Sel) -> Id {
    let own = holder(object).font.get();
    if own.is_null() { things::new_font(11., true, false, false) } else { own }
}
extern "C" fn box_set_font(object: Id, _: Sel, new: Id) {
    holder(object).font.set(new);
    box_changed(object);
}
extern "C" fn box_size(object: Id, _: Sel) -> Size {
    match (holder(object).kind.get() == LINE, holder(object).upright.get()) {
        (true, true) => Size { width: 5., height: -1. },
        (true, false) => Size { width: -1., height: 5. },
        _ => Size { width: -1., height: -1. },
    }
}
extern "C" fn box_fit(object: Id, _: Sel) {
    let content = holder(object).content.get();
    if !content.is_null() {
        let (left, top, right, bottom) = box_insets(object);
        let all = view::children_of(content).into_iter().map(|one| view::of(one).frame.get()).reduce(|a, b| a.both(&b)).unwrap_or_default();
        send!(object, "setFrameSize:", Size { width: all.right() + left + right, height: all.top() + top + bottom }; ());
    }
}
extern "C" fn box_from_content(object: Id, _: Sel, content: Rect) {
    let (left, top, right, bottom) = box_insets(object);
    send!(object, "setFrame:", Rect::new(content.at.x - left, content.at.y - bottom, content.size.width + left + right, content.size.height + top + bottom); ());
}
extern "C" fn box_draw(object: Id, _: Sel, _: Rect) {
    let (kept, room, up) = (holder(object), bounds_of(object), flipped(object));
    if kept.unseen.get() {
        return;
    }
    let edge = kept.line.get();
    let edge = if edge.is_null() { Colour::of(look::EDGE) } else { graph::colour_of(edge) };
    if kept.kind.get() == LINE {
        let line = if kept.upright.get() {
            Rect::new(room.at.x + libm::floor(room.size.width / 2.), room.at.y, 1., room.size.height)
        } else {
            Rect::new(room.at.x, room.at.y + libm::floor(room.size.height / 2.), room.size.width, 1.)
        };
        paint(|to| to.fill_rect(line, edge));
        return;
    }
    let above = title_height(object);
    let inner = Rect::new(room.at.x, room.at.y + if up { above } else { 0. }, room.size.width, room.size.height - above);
    let fill = kept.fill.get();
    let own = kept.kind.get() == 4;
    paint(|to| {
        if own && !fill.is_null() {
            to.fill_round(inner, kept.round.get(), graph::colour_of(fill));
        } else if !own {
            to.fill_round(inner, kept.round.get(), Colour::of(look::PAPER).mixed(&Colour::of(look::GROUND), 0.5));
        }
        if kept.edge.get() != 0 && kept.width.get() > 0. {
            to.frame(inner, kept.round.get(), kept.width.get(), edge);
        }
    });
    if has_title(object) {
        let line = Rect::new(room.at.x + 4., if up { room.at.y } else { room.top() - above }, room.size.width - 8., above);
        things::draw_in(&text::units(kept.title.get()), box_font(object, core::ptr::null()), line, Side::Left, up, Colour::of(look::FAINT));
    }
}
