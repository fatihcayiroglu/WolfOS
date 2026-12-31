//! `NSScrollView`: what is larger than its place, and the bars that move it.

use core::{cell::Cell, ptr::null_mut};

use wolfos_cocoa::{
    paint::Colour,
    shape::{Point, Rect, Size},
};

use super::{
    app,
    colour::{self, look},
    control, event, props, table,
    view::{self, redraw, view},
    writing,
};
use crate::{
    block,
    found::{Held, note},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, send},
};

#[derive(Default)]
struct Scroll {
    clip: Held,
    /// The titles of a table's columns stay above it.
    head: Held,
    bars: [Held; 2],
    has: [Cell<bool>; 2],
    hides: Cell<bool>,
    border: Cell<usize>,
    clear: Cell<bool>,
    behind: Held,
    busy: Cell<bool>,
    line: Cell<f64>,
}
keeps!(Scroll);
#[derive(Default)]
struct Clip {
    document: Held,
    clear: Cell<bool>,
    behind: Held,
    copies: Cell<bool>,
}
keeps!(Clip);
#[derive(Default)]
struct Bar {
    across: Cell<bool>,
    /// How much of all is seen, and where in the rest of it that is.
    part: Cell<f64>,
    at: Cell<f64>,
}
keeps!(Bar);

pub const CLASSES: &[Own] = &[
    Own { name: "NSScrollView", parent: "NSView", keeps: keeping::<Scroll>(), does: does! {
        "initWithFrame:" init; "isFlipped" view::yes; "contentView" clip; "setContentView:" set_clip; "documentView" document; "setDocumentView:" set_document; "documentVisibleRect" seen; "contentSize" room;
        "hasVerticalScroller" has::<1>; "setHasVerticalScroller:" set_has::<1>; "hasHorizontalScroller" has::<0>; "setHasHorizontalScroller:" set_has::<0>; "verticalScroller" bar::<1>; "horizontalScroller" bar::<0>;
        "autohidesScrollers" hides; "setAutohidesScrollers:" set_hides; "borderType" border; "setBorderType:" set_border; "drawsBackground" draws; "setDrawsBackground:" set_draws; "backgroundColor" behind;
        "setBackgroundColor:" set_behind; "tile" tile; "reflectScrolledClipView:" reflect; "scrollWheel:" turned; "drawRect:" draw; "setFrameSize:" set_size; "flashScrollers" block::nothing; "lineScroll" line; "setLineScroll:" set_line;
        "verticalLineScroll" line; "setVerticalLineScroll:" set_line; "horizontalLineScroll" line; "setHorizontalLineScroll:" set_line; "setPageScroll:" set_none; "setScrollsDynamically:" ignored; "scrollerStyle" zero;
        "setScrollerStyle:" set_zero; "scrollerKnobStyle" zero; "setScrollerKnobStyle:" set_zero; "setHasHorizontalRuler:" ignored; "setHasVerticalRuler:" ignored; "setRulersVisible:" ignored; "rulersVisible" view::no;
        "setHorizontalScrollElasticity:" set_zero; "setVerticalScrollElasticity:" set_zero; "setUsesPredominantAxisScrolling:" ignored; "setAllowsMagnification:" ignored; "allowsMagnification" view::no; "magnification" one;
        "setFindBarPosition:" set_zero; "setAutomaticallyAdjustsContentInsets:" ignored; "setDocumentCursor:" view::say_no;
    }, class_does: does! {
        "frameSizeForContentSize:hasHorizontalScroller:hasVerticalScroller:borderType:" size_around; "contentSizeForFrameSize:hasHorizontalScroller:hasVerticalScroller:borderType:" size_within;
        "frameSizeForContentSize:horizontalScrollerClass:verticalScrollerClass:borderType:controlSize:scrollerStyle:" size_around_classes;
        "contentSizeForFrameSize:horizontalScrollerClass:verticalScrollerClass:borderType:controlSize:scrollerStyle:" size_within_classes;
    } },
    Own { name: "NSClipView", parent: "NSView", keeps: keeping::<Clip>(), does: does! {
        "isFlipped" clip_flipped; "documentView" clip_document; "setDocumentView:" clip_set_document; "documentRect" clip_all; "documentVisibleRect" clip_seen; "scrollToPoint:" clip_go; "constrainScrollPoint:" clip_near;
        "constrainBoundsRect:" clip_near_rect; "drawsBackground" clip_draws; "setDrawsBackground:" clip_set_draws; "backgroundColor" clip_behind; "setBackgroundColor:" clip_set_behind; "copiesOnScroll" clip_copies;
        "setCopiesOnScroll:" clip_set_copies; "drawRect:" clip_draw; "setFrameSize:" clip_set_size; "setDocumentCursor:" view::say_no; "autoscroll:" clip_follow;
    }, class_does: &[] },
    Own { name: "NSScroller", parent: "NSControl", keeps: keeping::<Bar>(), does: does! {
        "knobProportion" bar_part; "setKnobProportion:" bar_set_part; "doubleValue" bar_at; "setDoubleValue:" bar_set_at; "drawRect:" bar_draw; "mouseDown:" bar_pressed; "acceptsFirstResponder" view::no; "isVertical" bar_down; "hitPart" bar_part_held;
    }, class_does: does! { "scrollerWidth" bar_wide; "scrollerWidthForControlSize:scrollerStyle:" bar_wide_for; "preferredScrollerStyle" zero; } },
];

const WIDE: f64 = 13.;
extern "C" fn ignored(_: Id, _: Sel, _: bool) {}
extern "C" fn zero(_: Id, _: Sel) -> usize {
    0
}
extern "C" fn set_zero(_: Id, _: Sel, _: usize) {}
extern "C" fn set_none(_: Id, _: Sel, _: f64) {}
extern "C" fn one(_: Id, _: Sel) -> f64 {
    1.
}

fn scroll(object: Id) -> &'static Scroll {
    kept::<Scroll>(object)
}
extern "C" fn init(object: Id, name: Sel, r: Rect) -> Id {
    let object = view::init_frame(object, name, r);
    let it = scroll(object);
    it.line.set(20.);
    let clip = objc::new("NSClipView");
    it.clip.set(clip);
    objc::release(clip);
    view::add(object, name, clip);
    for (across, place) in [true, false].into_iter().zip(&it.bars) {
        let bar = objc::new("NSScroller");
        kept::<Bar>(bar).across.set(across);
        place.set(bar);
        objc::release(bar);
        send!(bar, "setHidden:", true; ());
        view::add(object, name, bar);
    }
    tile(object, name);
    object
}
extern "C" fn clip(object: Id, _: Sel) -> Id {
    scroll(object).clip.get()
}
extern "C" fn set_clip(object: Id, name: Sel, new: Id) {
    let it = scroll(object);
    let old = it.clip.get();
    send!(old, "removeFromSuperview"; ());
    it.clip.set(new);
    if !new.is_null() {
        view::add(object, name, new);
    }
    tile(object, name);
}
extern "C" fn document(object: Id, name: Sel) -> Id {
    let clip = scroll(object).clip.get();
    if clip.is_null() { clip } else { clip_document(clip, name) }
}
extern "C" fn set_document(object: Id, name: Sel, new: Id) {
    clip_set_document(scroll(object).clip.get(), name, new);
    heads(object);
}
/// The view has titles above it, or no more.
pub fn heads(object: Id) {
    let it = scroll(object);
    let old = it.head.get();
    if !old.is_null() {
        send!(old, "removeFromSuperview"; ());
        it.head.set(null_mut());
    }
    let head = table::head_of(document(object, core::ptr::null()));
    if !head.is_null() {
        let clip = objc::new("NSClipView");
        kept::<Clip>(clip).clear.set(true);
        it.head.set(clip);
        objc::release(clip);
        view::add(object, core::ptr::null(), clip);
        clip_set_document(clip, core::ptr::null(), head);
    }
    tile(object, core::ptr::null());
}
extern "C" fn seen(object: Id, name: Sel) -> Rect {
    clip_seen(scroll(object).clip.get(), name)
}
/// What its edges and bars take.
fn taken(across: bool, down: bool, border: usize) -> Size {
    let edge = if border == 0 { 0. } else { 2. };
    Size { width: edge + if down { WIDE } else { 0. }, height: edge + if across { WIDE } else { 0. } }
}
extern "C" fn size_around(_: Id, _: Sel, own: Size, across: bool, down: bool, border: usize) -> Size {
    let more = taken(across, down, border);
    Size { width: own.width + more.width, height: own.height + more.height }
}
extern "C" fn size_within(_: Id, _: Sel, own: Size, across: bool, down: bool, border: usize) -> Size {
    let less = taken(across, down, border);
    Size { width: (own.width - less.width).max(0.), height: (own.height - less.height).max(0.) }
}
extern "C" fn size_around_classes(object: Id, name: Sel, own: Size, across: Id, down: Id, border: usize) -> Size {
    size_around(object, name, own, !across.is_null(), !down.is_null(), border)
}
extern "C" fn size_within_classes(object: Id, name: Sel, own: Size, across: Id, down: Id, border: usize) -> Size {
    size_within(object, name, own, !across.is_null(), !down.is_null(), border)
}
extern "C" fn room(object: Id, _: Sel) -> Size {
    view::size(scroll(object).clip.get())
}
extern "C" fn has<const N: usize>(object: Id, _: Sel) -> bool {
    scroll(object).has[N].get()
}
extern "C" fn set_has<const N: usize>(object: Id, name: Sel, is: bool) {
    scroll(object).has[N].set(is);
    tile(object, name);
}
extern "C" fn bar<const N: usize>(object: Id, _: Sel) -> Id {
    if scroll(object).has[N].get() { scroll(object).bars[N].get() } else { null_mut() }
}
extern "C" fn hides(object: Id, _: Sel) -> bool {
    scroll(object).hides.get()
}
extern "C" fn set_hides(object: Id, name: Sel, is: bool) {
    scroll(object).hides.set(is);
    tile(object, name);
}
extern "C" fn border(object: Id, _: Sel) -> usize {
    scroll(object).border.get()
}
extern "C" fn set_border(object: Id, name: Sel, kind: usize) {
    scroll(object).border.set(kind);
    tile(object, name);
    redraw(object);
}
props! { Scroll;
    line set_line line f64;
}
extern "C" fn draws(object: Id, _: Sel) -> bool {
    !scroll(object).clear.get()
}
extern "C" fn set_draws(object: Id, name: Sel, is: bool) {
    scroll(object).clear.set(!is);
    clip_set_draws(scroll(object).clip.get(), name, is);
    redraw(object);
}
extern "C" fn behind(object: Id, _: Sel) -> Id {
    let own = scroll(object).behind.get();
    if own.is_null() { colour::of(look::FIELD) } else { own }
}
extern "C" fn set_behind(object: Id, name: Sel, new: Id) {
    scroll(object).behind.set(new);
    clip_set_behind(scroll(object).clip.get(), name, new);
}
extern "C" fn set_size(object: Id, name: Sel, size: Size) {
    view::set_frame_size(object, name, size);
    tile(object, name);
}
/// Put its parts where they belong.
extern "C" fn tile(object: Id, name: Sel) {
    let it = scroll(object);
    let clip = it.clip.get();
    if clip.is_null() || it.busy.replace(true) {
        return;
    }
    let edge = if it.border.get() == 0 { 0. } else { 1. };
    let all = view::area(object).within(edge, edge);
    let head = it.head.get();
    let high = if head.is_null() { 0. } else { view::size(clip_document(head, name)).height };
    // A bar takes from the room, which can make the other needed too.
    let mut shown = [it.has[0].get() && !it.hides.get(), it.has[1].get() && !it.hides.get()];
    for _ in 0..3 {
        let area = Rect::new(all.at.x, all.at.y + high, (all.size.width - if shown[1] { WIDE } else { 0. }).max(0.), (all.size.height - high - if shown[0] { WIDE } else { 0. }).max(0.));
        if !head.is_null() {
            view::place(head, Rect::new(area.at.x, all.at.y, area.size.width, high));
        }
        view::place(clip, area);
        fits(clip);
        let whole = clip_all(clip, name).size;
        let needed = [whole.width > area.size.width + 0.5, whole.height > area.size.height + 0.5];
        let next = [0, 1].map(|n| it.has[n].get() && (!it.hides.get() || needed[n] || shown[n]));
        if next == shown {
            break;
        }
        shown = next;
    }
    let area = view(clip).frame.get();
    for (n, place) in [Rect::new(area.at.x, area.top(), area.size.width, WIDE), Rect::new(area.right(), all.at.y, WIDE, high + area.size.height)].into_iter().enumerate() {
        let bar = it.bars[n].get();
        send!(bar, "setHidden:", !shown[n]; ());
        view::place(bar, place);
    }
    it.busy.set(false);
    let near = clip_near(clip, name, view(clip).from.get());
    view::set_from(clip, name, near);
    reflect(object, name, clip);
}
/// The bars show where one is.
extern "C" fn reflect(object: Id, name: Sel, clip: Id) {
    let it = scroll(object);
    if clip.is_null() || clip != it.clip.get() {
        return;
    }
    let (all, seen) = (clip_all(clip, name), view::area(clip));
    let turned = clip_flipped(clip, name);
    for (n, (from, to, at, long)) in [(all.at.x, all.size.width, seen.at.x, seen.size.width), (all.at.y, all.size.height, seen.at.y, seen.size.height)].into_iter().enumerate() {
        let bar = it.bars[n].get();
        let spare = to - long;
        let at = if spare <= 0. { 0. } else { ((at - from) / spare).clamp(0., 1.) };
        bar_set_at(bar, name, if n == 1 && !turned { 1. - at } else { at });
        bar_set_part(bar, name, if to <= 0. { 1. } else { (long / to).clamp(0., 1.) });
    }
    let head = it.head.get();
    if !head.is_null() {
        view::set_from(head, name, Point { x: seen.at.x, y: 0. });
    }
}
extern "C" fn turned(object: Id, name: Sel, event: Id) {
    let clip = scroll(object).clip.get();
    let by = event::event(event).by.get();
    let (by, sideways) = if event::event(event).flags.get() & event::SHIFT != 0 && by.x == 0. { (Point { x: by.y, y: 0. }, true) } else { (by, by.x != 0.) };
    let from = view(clip).from.get();
    let to = Point { x: from.x - by.x, y: if clip_flipped(clip, name) { from.y - by.y } else { from.y + by.y } };
    let near = clip_near(clip, name, to);
    if near == from && !sideways {
        // What is around it may still go on.
        let next = send!(object, "nextResponder");
        if !next.is_null() {
            send!(next, "scrollWheel:", event; ());
        }
        return;
    }
    go(clip, near);
}
extern "C" fn draw(object: Id, name: Sel, r: Rect) {
    let it = scroll(object);
    if !it.clear.get() {
        colour::fill_with(r, behind(object, name));
    }
    if it.border.get() != 0 {
        colour::line(&colour::rect(view::area(object).within(0.5, 0.5)), Colour::of(look::EDGE), 1.);
    }
}

// What is seen of the document.

fn clip_of(object: Id) -> &'static Clip {
    kept::<Clip>(object)
}
fn around(clip: Id) -> Id {
    let parent = view(clip).parent.get();
    if !parent.is_null() && objc::is_kind(parent, objc::class("NSScrollView")) { parent } else { null_mut() }
}
extern "C" fn clip_flipped(object: Id, _: Sel) -> bool {
    let own = clip_of(object).document.get();
    !own.is_null() && view::flipped(own)
}
extern "C" fn clip_document(object: Id, _: Sel) -> Id {
    clip_of(object).document.get()
}
extern "C" fn clip_set_document(object: Id, name: Sel, new: Id) {
    let it = clip_of(object);
    let old = it.document.get();
    if old == new {
        return;
    }
    if !old.is_null() {
        send!(old, "removeFromSuperview"; ());
    }
    it.document.set(new);
    if !new.is_null() {
        view::add(object, name, new);
        // It begins where it is seen from.
        let size = view::size(new);
        view::place(new, Rect { at: Point::default(), size });
    }
    let scroll = around(object);
    if scroll.is_null() {
        fits(object);
    } else {
        tile(scroll, name);
    }
}
/// Those that are as large as they are seen at least.
fn fits(clip: Id) {
    let (own, room) = (clip_of(clip).document.get(), view::size(clip));
    if own.is_null() {
    } else if objc::is_kind(own, objc::class("NSText")) {
        writing::room_is(own, room.width);
    } else if objc::is_kind(own, objc::class("NSTableView")) {
        table::fit(own);
    }
}
extern "C" fn clip_all(object: Id, _: Sel) -> Rect {
    let own = clip_of(object).document.get();
    if own.is_null() { Rect::default() } else { view(own).frame.get() }
}
extern "C" fn clip_seen(object: Id, name: Sel) -> Rect {
    let own = clip_of(object).document.get();
    if own.is_null() { view::area(object) } else { view::visible(own, name) }
}
extern "C" fn clip_near(object: Id, name: Sel, to: Point) -> Point {
    let (all, size) = (clip_all(object, name), view::size(object));
    let one = |to: f64, from: f64, long: f64, seen: f64| to.min(from + long - seen).max(from);
    Point { x: libm::round(one(to.x, all.at.x, all.size.width, size.width)), y: libm::round(one(to.y, all.at.y, all.size.height, size.height)) }
}
extern "C" fn clip_near_rect(object: Id, name: Sel, r: Rect) -> Rect {
    Rect { at: clip_near(object, name, r.at), ..r }
}
extern "C" fn clip_go(object: Id, _: Sel, to: Point) {
    view::set_from(object, core::ptr::null(), to);
}
fn go(clip: Id, to: Point) {
    if view(clip).from.get() == to {
        return;
    }
    send!(clip, "scrollToPoint:", to; ());
    let scroll = around(clip);
    if !scroll.is_null() {
        send!(scroll, "reflectScrolledClipView:", clip; ());
        note::say("NSScrollViewDidLiveScrollNotification", scroll);
    }
}
extern "C" fn clip_set_size(object: Id, name: Sel, size: Size) {
    view::set_frame_size(object, name, size);
    let scroll = around(object);
    if scroll.is_null() {
        fits(object);
    }
}
extern "C" fn clip_follow(object: Id, _: Sel, event: Id) -> bool {
    let at = view::place_of(object, event);
    show_in(object, Rect::new(at.x, at.y, 1., 1.))
}
/// A view is somewhere else, or of another size: what it is seen in is told.
pub fn moved(object: Id) {
    let parent = view(object).parent.get();
    if parent.is_null() || !objc::is_kind(parent, objc::class("NSClipView")) || clip_of(parent).document.get() != object {
        return;
    }
    let scroll = around(parent);
    if !scroll.is_null() {
        tile(scroll, core::ptr::null());
    }
}
fn show_in(clip: Id, r: Rect) -> bool {
    let seen = view::area(clip);
    let one = |at: f64, long: f64, from: f64, room: f64| {
        if at < from || long > room {
            at
        } else if at + long > from + room {
            at + long - room
        } else {
            from
        }
    };
    let to = Point { x: one(r.at.x, r.size.width, seen.at.x, seen.size.width), y: one(r.at.y, r.size.height, seen.at.y, seen.size.height) };
    let near = clip_near(clip, core::ptr::null(), to);
    let is_other = near != seen.at;
    go(clip, near);
    is_other
}
/// Move what is around a view so that a part of it is seen.
pub fn show_rect(object: Id, r: Rect) -> bool {
    let clip = if objc::is_kind(object, objc::class("NSClipView")) { object } else { view::around(object, "NSClipView") };
    if clip.is_null() {
        return false;
    }
    let r = view::to_window(object).of_rect(r);
    show_in(clip, view::to_window(clip).back().map_or(r, |back| back.of_rect(r)))
}
pub fn show_point(object: Id, at: Point) {
    let clip = if objc::is_kind(object, objc::class("NSClipView")) { object } else { view::around(object, "NSClipView") };
    if !clip.is_null() {
        let at = view::to_window(object).of(at);
        let at = view::to_window(clip).back().map_or(at, |back| back.of(at));
        go(clip, clip_near(clip, core::ptr::null(), at));
    }
}
extern "C" fn clip_draws(object: Id, _: Sel) -> bool {
    !clip_of(object).clear.get()
}
extern "C" fn clip_set_draws(object: Id, _: Sel, is: bool) {
    clip_of(object).clear.set(!is);
    redraw(object);
}
extern "C" fn clip_behind(object: Id, _: Sel) -> Id {
    let own = clip_of(object).behind.get();
    if own.is_null() { colour::of(look::FIELD) } else { own }
}
extern "C" fn clip_set_behind(object: Id, _: Sel, new: Id) {
    clip_of(object).behind.set(new);
    redraw(object);
}
props! { Clip;
    clip_copies clip_set_copies copies bool;
}
extern "C" fn clip_draw(object: Id, name: Sel, r: Rect) {
    if !clip_of(object).clear.get() {
        colour::fill_with(r, clip_behind(object, name));
    }
}

// The bars.

fn bar_of(object: Id) -> &'static Bar {
    kept::<Bar>(object)
}
props! { Bar;
    bar_part bar_set_part part f64;
    bar_at bar_set_at at f64;
}
extern "C" fn bar_down(object: Id, _: Sel) -> bool {
    !bar_of(object).across.get()
}
extern "C" fn bar_wide(_: Id, _: Sel) -> f64 {
    WIDE
}
extern "C" fn bar_wide_for(_: Id, _: Sel, _: usize, _: isize) -> f64 {
    WIDE
}
/// From where its handle goes, and how long that is.
fn handle(object: Id) -> (f64, f64, f64) {
    let (it, size) = (bar_of(object), view::size(object));
    let long = if it.across.get() { size.width } else { size.height } - 4.;
    let own = (long * it.part.get()).max(24.).min(long.max(0.));
    (2. + (long - own) * it.at.get(), own, long)
}
extern "C" fn bar_draw(object: Id, _: Sel, _: Rect) {
    let (it, r) = (bar_of(object), view::area(object));
    colour::fill(&colour::rect(r), Colour::of(0xf2f4f7));
    if it.part.get() >= 1. {
        return;
    }
    let (at, long, _) = handle(object);
    let r = if it.across.get() { Rect::new(at, 3., long, r.size.height - 6.) } else { Rect::new(3., at, r.size.width - 6., long) };
    colour::fill(&colour::round(r, 3.5), Colour::of(if control::control(object).down.get() { 0x7f8896 } else { 0xa9b1bd }));
}
/// Its handle (2), while it is held.
extern "C" fn bar_part_held(object: Id, _: Sel) -> usize {
    if control::control(object).down.get() { 2 } else { 0 }
}
extern "C" fn bar_pressed(object: Id, _: Sel, event: Id) {
    let it = bar_of(object);
    let scroll = view(object).parent.get();
    if scroll.is_null() || it.part.get() >= 1. {
        return;
    }
    let along = |event: Id| {
        let at = view::place_of(object, event);
        if it.across.get() { at.x } else { at.y }
    };
    let (at, long, all) = handle(object);
    let begin = along(event);
    // Next to the handle it goes on by what is seen.
    let grip = if (at..at + long).contains(&begin) { begin - at } else { long / 2. };
    control::control(object).down.set(true);
    let to = |place: f64| {
        let part = if all > long { ((place - grip - 2.) / (all - long)).clamp(0., 1.) } else { 0. };
        if objc::is_kind(scroll, objc::class("NSScrollView")) {
            let clip = clip(scroll, core::ptr::null());
            let (whole, seen, from) = (clip_all(clip, core::ptr::null()), view::size(clip), view(clip).from.get());
            let place = if it.across.get() {
                Point { x: whole.at.x + (whole.size.width - seen.width) * part, y: from.y }
            } else {
                let part = if clip_flipped(clip, core::ptr::null()) { part } else { 1. - part };
                Point { x: from.x, y: whole.at.y + (whole.size.height - seen.height) * part }
            };
            go(clip, clip_near(clip, core::ptr::null(), place));
        } else {
            bar_set_at(object, core::ptr::null(), part);
            control::act(object);
        }
    };
    to(begin);
    app::follow(|event| {
        to(along(event));
        true
    });
    control::control(object).down.set(false);
    redraw(object);
}
