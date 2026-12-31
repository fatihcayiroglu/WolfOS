//! `NSSegmentedControl`: several buttons in a row (ADR-0581).

use alloc::vec::Vec;
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use wolfos_cocoa::{
    paint::Colour,
    shape::{Point, Rect, Size},
};

use super::{
    colour::{self, look},
    control::{self, Align, act, control},
    menu,
    view::{self, view},
    window,
};
use crate::{
    found::{Held, list, text},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, send},
};

#[derive(Default)]
struct Part {
    label: Held,
    image: Held,
    menu: Held,
    tip: Held,
    /// 0: as wide as it needs to be.
    wide: Cell<f64>,
    on: Cell<bool>,
    off: Cell<bool>,
    tag: Cell<isize>,
}
#[derive(Default)]
struct Row {
    parts: RefCell<Vec<Part>>,
    /// `NSSegmentSwitchTracking`: one, any, or only while it is held.
    how: Cell<usize>,
    style: Cell<isize>,
    /// The one that was pressed last.
    last: Cell<Option<usize>>,
    held: Cell<Option<usize>>,
}
keeps!(Row);

pub const CLASSES: &[Own] = &[
    Own { name: "NSSegmentedControl", parent: "NSControl", keeps: keeping::<Row>(), does: does! {
        "segmentCount" count; "setSegmentCount:" set_count; "selectedSegment" chosen; "setSelectedSegment:" choose; "indexOfSelectedItem" chosen; "selectSegmentWithTag:" choose_tagged; "selectedTag" chosen_tag;
        "setLabel:forSegment:" set_label; "labelForSegment:" label; "setImage:forSegment:" set_image; "imageForSegment:" image; "setMenu:forSegment:" set_menu; "menuForSegment:" its_menu; "setToolTip:forSegment:" set_tip;
        "toolTipForSegment:" tip; "setWidth:forSegment:" set_wide; "widthForSegment:" wide; "setSelected:forSegment:" set_on; "isSelectedForSegment:" is_on; "setEnabled:forSegment:" set_good; "isEnabledForSegment:" is_good;
        "setTag:forSegment:" set_tag; "tagForSegment:" tag; "setImageScaling:forSegment:" no_scale; "trackingMode" how; "setTrackingMode:" set_how; "segmentStyle" style; "setSegmentStyle:" set_style; "drawRect:" draw;
        "mouseDown:" pressed; "keyDown:" typed; "intrinsicContentSize" own_size; "integerValue" chosen; "setIntegerValue:" choose; "setSegmentDistribution:" no_kind; "setSelectedSegmentBezelColor:" view::say_no;
    }, class_does: does! { "segmentedControlWithLabels:trackingMode:target:action:" new_labels; } },
    Own { name: "NSSegmentedCell", parent: "NSActionCell", keeps: None, does: &[], class_does: &[] },
];

fn row(object: Id) -> &'static Row {
    kept::<Row>(object)
}
extern "C" fn no_scale(_: Id, _: Sel, _: usize, _: isize) {}
extern "C" fn no_kind(_: Id, _: Sel, _: isize) {}
/// What one of them has; one that is not there has nothing.
fn of<T: Default>(object: Id, at: isize, what: impl FnOnce(&Part) -> T) -> T {
    usize::try_from(at).ok().and_then(|at| row(object).parts.borrow().get(at).map(what)).unwrap_or_default()
}
fn put(object: Id, at: isize, what: impl FnOnce(&Part)) {
    of(object, at, what);
    view::changed(object);
}
extern "C" fn count(object: Id, _: Sel) -> isize {
    row(object).parts.borrow().len() as isize
}
extern "C" fn set_count(object: Id, _: Sel, count: isize) {
    // No more than anybody could see.
    let count = count.clamp(0, 2048) as usize;
    let gone = {
        let mut all = row(object).parts.borrow_mut();
        let from = count.min(all.len());
        let gone: Vec<Part> = all.drain(from..).collect();
        all.resize_with(count, Part::default);
        gone
    };
    drop(gone);
    view::changed(object);
}
extern "C" fn chosen(object: Id, _: Sel) -> isize {
    let it = row(object);
    let all = it.parts.borrow();
    let is_on = |at: usize| all.get(at).is_some_and(|one| one.on.get());
    match it.last.get() {
        Some(at) if is_on(at) || it.how.get() == 2 => at as isize,
        _ => (0..all.len()).find(|&at| is_on(at)).map_or(-1, |at| at as isize),
    }
}
extern "C" fn choose(object: Id, _: Sel, at: isize) {
    let it = row(object);
    for (n, one) in it.parts.borrow().iter().enumerate() {
        if n as isize == at {
            one.on.set(true);
        } else if it.how.get() != 1 || at < 0 {
            one.on.set(false);
        }
    }
    it.last.set(usize::try_from(at).ok());
    view::changed(object);
}
extern "C" fn choose_tagged(object: Id, name: Sel, tag: isize) -> bool {
    let at = row(object).parts.borrow().iter().position(|one| one.tag.get() == tag);
    if let Some(at) = at {
        choose(object, name, at as isize);
    }
    at.is_some()
}
extern "C" fn chosen_tag(object: Id, name: Sel) -> isize {
    of(object, chosen(object, name), |one| Some(one.tag.get())).unwrap_or(-1)
}
extern "C" fn set_label(object: Id, _: Sel, new: Id, at: isize) {
    put(object, at, |one| one.label.set_copy(new));
}
extern "C" fn label(object: Id, _: Sel, at: isize) -> Id {
    of(object, at, |one| Some(one.label.get())).unwrap_or(null_mut())
}
extern "C" fn set_image(object: Id, _: Sel, new: Id, at: isize) {
    put(object, at, |one| one.image.set(new));
}
extern "C" fn image(object: Id, _: Sel, at: isize) -> Id {
    of(object, at, |one| Some(one.image.get())).unwrap_or(null_mut())
}
extern "C" fn set_menu(object: Id, _: Sel, new: Id, at: isize) {
    put(object, at, |one| one.menu.set(new));
}
extern "C" fn its_menu(object: Id, _: Sel, at: isize) -> Id {
    of(object, at, |one| Some(one.menu.get())).unwrap_or(null_mut())
}
extern "C" fn set_tip(object: Id, _: Sel, new: Id, at: isize) {
    put(object, at, |one| one.tip.set_copy(new));
}
extern "C" fn tip(object: Id, _: Sel, at: isize) -> Id {
    of(object, at, |one| Some(one.tip.get())).unwrap_or(null_mut())
}
extern "C" fn set_wide(object: Id, _: Sel, new: f64, at: isize) {
    put(object, at, |one| one.wide.set(new.max(0.)));
}
extern "C" fn wide(object: Id, _: Sel, at: isize) -> f64 {
    of(object, at, |one| one.wide.get())
}
extern "C" fn set_on(object: Id, name: Sel, on: bool, at: isize) {
    if on && row(object).how.get() == 0 {
        return choose(object, name, at);
    }
    put(object, at, |one| one.on.set(on));
}
extern "C" fn is_on(object: Id, _: Sel, at: isize) -> bool {
    of(object, at, |one| one.on.get())
}
extern "C" fn set_good(object: Id, _: Sel, good: bool, at: isize) {
    put(object, at, |one| one.off.set(!good));
}
extern "C" fn is_good(object: Id, _: Sel, at: isize) -> bool {
    of(object, at, |one| !one.off.get())
}
extern "C" fn set_tag(object: Id, _: Sel, tag: isize, at: isize) {
    put(object, at, |one| one.tag.set(tag));
}
extern "C" fn tag(object: Id, _: Sel, at: isize) -> isize {
    of(object, at, |one| one.tag.get())
}
extern "C" fn how(object: Id, _: Sel) -> usize {
    row(object).how.get()
}
extern "C" fn set_how(object: Id, _: Sel, how: usize) {
    row(object).how.set(how);
}
extern "C" fn style(object: Id, _: Sel) -> isize {
    row(object).style.get()
}
extern "C" fn set_style(object: Id, _: Sel, style: isize) {
    row(object).style.set(style);
}
extern "C" fn new_labels(_: Id, name: Sel, labels: Id, how: usize, target: Id, action: Sel) -> Id {
    let new = objc::autorelease(objc::new("NSSegmentedControl"));
    let labels = list::items(labels);
    set_count(new, name, labels.len() as isize);
    row(new).how.set(how);
    for (at, one) in labels.into_iter().enumerate() {
        set_label(new, name, one, at as isize);
    }
    control(new).target.set(target);
    control(new).action.set(action as usize);
    view(new).frame.set(Rect { at: Point::default(), size: own_size(new, name) });
    new
}

fn font(object: Id) -> Id {
    let own = control(object).font.get();
    if own.is_null() { control::font(13., false) } else { own }
}
fn image_size(image: Id) -> Size {
    if image.is_null() { Size::default() } else { colour::image_size(image, core::ptr::null()) }
}
/// How wide each is, by what it was set to or has in it.
fn widths(object: Id) -> Vec<f64> {
    let font = font(object);
    row(object).parts.borrow().iter().map(|one| {
        if one.wide.get() > 0. {
            return one.wide.get();
        }
        let label = if one.label.get().is_null() { 0. } else { control::text_width(&text::shown(one.label.get()), font) };
        let image = image_size(one.image.get()).width;
        label + image + if label > 0. && image > 0. { 4. } else { 0. } + if one.menu.get().is_null() { 16. } else { 26. }
    }).collect()
}
/// Where each is. What is over is shared by those that said no width.
fn areas(object: Id) -> Vec<Rect> {
    let all = view::area(object);
    let widths = widths(object);
    let free = row(object).parts.borrow().iter().filter(|one| one.wide.get() <= 0.).count();
    let more = if free == 0 { 0. } else { (all.size.width - 2. - widths.iter().sum::<f64>()).max(0.) / free as f64 };
    let mut x = 1.;
    widths.iter().zip(row(object).parts.borrow().iter()).map(|(wide, one)| {
        let from = libm::round(x);
        x += wide + if one.wide.get() <= 0. { more } else { 0. };
        Rect::new(from, 1., libm::round(x) - from, (all.size.height - 2.).min(24.))
    }).collect()
}
extern "C" fn own_size(object: Id, _: Sel) -> Size {
    Size { width: libm::ceil(widths(object).iter().sum::<f64>()) + 2., height: 24. }
}
extern "C" fn draw(object: Id, _: Sel, _: Rect) {
    let areas = areas(object);
    let (Some(first), Some(last)) = (areas.first(), areas.last()) else { return };
    let good = control(object).enabled.get();
    let whole = Rect::new(first.at.x, first.at.y, last.right() - first.at.x, first.size.height);
    colour::fill(&colour::round(whole, 5.), colour::ink(look::BUTTON));
    let (it, font) = (row(object), font(object));
    for (at, (one, r)) in it.parts.borrow().iter().zip(&areas).enumerate() {
        let (held, on) = (it.held.get() == Some(at), one.on.get() && it.how.get() != 2);
        if on || held {
            let ink = if on { look::ACCENT } else { look::EDGE };
            colour::fill(&colour::round(r.within(1., 1.), 4.), Colour { alpha: if good { 1. } else { 0.5 }, ..colour::ink(ink) });
        }
        if at > 0 && !on {
            colour::line(&colour::lines(&[(r.at.x, r.at.y + 5.), (r.at.x, r.top() - 5.)]), colour::ink(look::EDGE), 1.);
        }
        let ink = colour::ink(if !good || one.off.get() { look::FAINT } else if on { look::ON } else { look::TEXT });
        let mut inner = r.within(4., 0.);
        if !one.menu.get().is_null() {
            let (x, y) = (r.right() - 9., r.at.y + r.size.height / 2.);
            colour::line(&colour::lines(&[(x - 3., y - 1.5), (x, y + 1.5), (x + 3., y - 1.5)]), ink, 1.4);
            inner.size.width -= 8.;
        }
        let picture = one.image.get();
        let words = if one.label.get().is_null() { alloc::string::String::new() } else { text::shown(one.label.get()) };
        if !picture.is_null() {
            let own = image_size(picture);
            let by = (inner.size.height / own.height.max(1.)).min(inner.size.width / own.width.max(1.)).min(1.);
            let size = Size { width: own.width * by, height: own.height * by };
            let label = if words.is_empty() { 0. } else { control::text_width(&words, font) + 4. };
            let x = inner.at.x + ((inner.size.width - size.width - label) / 2.).max(0.);
            let place = Point { x: libm::round(x), y: libm::round(inner.at.y + (inner.size.height - size.height) / 2.) };
            colour::image_put(picture, Rect { at: place, size }, if ink.alpha > 0. && good && !one.off.get() { 1. } else { 0.4 });
            inner = Rect::new(x + size.width + 4., inner.at.y, (inner.right() - x - size.width - 4.).max(0.), inner.size.height);
            if !words.is_empty() {
                control::draw_text(&words, font, ink, inner, Align::Left);
            }
        } else if !words.is_empty() {
            control::draw_text(&words, font, ink, inner, Align::Middle);
        }
    }
    colour::line(&colour::round(whole.within(0.5, 0.5), 5.), colour::ink(look::EDGE), 1.);
    control::ring(object, whole, 5.);
}
/// As a person does it.
fn press(object: Id, at: usize) {
    let it = row(object);
    match it.how.get() {
        1 => {
            if let Some(one) = it.parts.borrow().get(at) {
                one.on.set(!one.on.get());
            }
            it.last.set(Some(at));
        }
        2 => it.last.set(Some(at)),
        _ => choose(object, core::ptr::null(), at as isize),
    }
    view::changed(object);
    objc::retain(object);
    act(object);
    objc::release(object);
}
extern "C" fn pressed(object: Id, _: Sel, event: Id) {
    let place = view::place_of(object, event);
    let areas = areas(object);
    let Some(at) = areas.iter().position(|r| r.has(place)).filter(|&at| of(object, at as isize, |one| !one.off.get())) else { return };
    if !control(object).enabled.get() {
        return;
    }
    let menu = its_menu(object, core::ptr::null(), at as isize);
    if !menu.is_null() && control(object).action.get() == 0 {
        let under = view::to_window(object).of(Point { x: areas[at].at.x, y: areas[at].top() });
        return menu::pop_up(menu, view(object).window.get(), under, areas[at].size.width);
    }
    row(object).held.set(Some(at));
    let over = control::held_in(object, event, areas[at]);
    row(object).held.set(None);
    view::changed(object);
    if over {
        press(object, at);
    }
}
extern "C" fn typed(object: Id, name: Sel, event: Id) {
    let it = super::event::event(event);
    let by = if it.plain_is('\u{f702}') { -1 } else if it.plain_is('\u{f703}') { 1 } else { 0 };
    if by == 0 || !control(object).enabled.get() || window::first(view(object).window.get()) != object {
        send!(send!(object, "nextResponder"), "keyDown:", event; ());
        return;
    }
    let count = count(object, name);
    let mut at = chosen(object, name) + by;
    while (0..count).contains(&at) && of(object, at, |one| one.off.get()) {
        at += by;
    }
    if (0..count).contains(&at) {
        press(object, at as usize);
    }
}
