//! Views that have others in them: `NSBox`, `NSTabView`, `NSSplitView` and
//! `NSStackView`.

use alloc::vec::Vec;
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use wolfos_cocoa::{
    paint::Colour,
    shape::{Rect, Size},
};

use super::{
    Known,
    colour::{self, look},
    control::{self, Align},
    event, holds, layout, props,
    view::{self, redraw, view},
};
use crate::{
    found::{self, Held, list, note, text},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};

struct Group {
    title: Held,
    font: Held,
    content: Held,
    kind: Cell<usize>,
    border: Cell<usize>,
    place: Cell<usize>,
    edges: Cell<Size>,
    clear: Cell<bool>,
    face: Held,
    line: Held,
    wide: Cell<f64>,
    round: Cell<f64>,
}
impl Default for Group {
    fn default() -> Self {
        Self {
            title: Held::default(),
            font: Held::default(),
            content: Held::default(),
            kind: Cell::default(),
            border: Cell::new(3),
            // `NSAtTop`.
            place: Cell::new(2),
            edges: Cell::new(Size { width: 5., height: 5. }),
            clear: Cell::default(),
            face: Held::default(),
            line: Held::default(),
            wide: Cell::new(1.),
            round: Cell::default(),
        }
    }
}
keeps!(Group);
#[derive(Default)]
struct Tabs {
    items: RefCell<Vec<Held>>,
    chosen: Cell<Option<usize>>,
    delegate: Known,
    font: Held,
    kind: Cell<usize>,
}
keeps!(Tabs);
#[derive(Default)]
struct Tab {
    label: Held,
    name: Held,
    inner: Held,
    of: Known,
    first: Known,
    tip: Held,
    /// How small what is in it can be, and of when that is, while it is not shown.
    least: Cell<Option<(Id, usize, Size)>>,
}
keeps!(Tab);
#[derive(Default)]
struct Split {
    vertical: Cell<bool>,
    delegate: Known,
    style: Cell<isize>,
    name: Held,
    /// How long each was when they were laid out last.
    laid: RefCell<Vec<(Id, f64)>>,
}
keeps!(Split);
struct Stack {
    down: Cell<bool>,
    align: Cell<isize>,
    gap: Cell<f64>,
    how: Cell<isize>,
    edges: Cell<Rect>,
    rules: RefCell<Vec<Held>>,
    all: RefCell<Vec<Held>>,
}
impl Default for Stack {
    fn default() -> Self {
        Self { down: Cell::default(), align: Cell::new(10), gap: Cell::new(8.), how: Cell::new(-1), edges: Cell::default(), rules: RefCell::default(), all: RefCell::default() }
    }
}
keeps!(Stack);

pub const CLASSES: &[Own] = &[
    Own { name: "NSBox", parent: "NSView", keeps: keeping::<Group>(), does: does! {
        "initWithFrame:" init; "title" title; "setTitle:" set_title; "setTitleWithMnemonic:" set_title; "titleFont" font; "setTitleFont:" set_font; "titlePosition" place; "setTitlePosition:" set_place; "boxType" kind; "setBoxType:" set_kind;
        "borderType" border; "setBorderType:" set_border; "contentView" content; "setContentView:" set_content; "contentViewMargins" edges; "setContentViewMargins:" set_edges; "isTransparent" clear; "setTransparent:" set_clear;
        "fillColor" face; "setFillColor:" set_face; "borderColor" line; "setBorderColor:" set_line; "borderWidth" wide; "setBorderWidth:" set_wide; "cornerRadius" round; "setCornerRadius:" set_round; "sizeToFit" fit;
        "setFrameFromContentFrame:" view::set_frame; "titleCell" control::same_view; "addSubview:" add; "drawRect:" draw; "intrinsicContentSize" own_size;
    }, class_does: &[] },
    Own { name: "NSTabView", parent: "NSView", keeps: keeping::<Tabs>(), does: does! {
        "isFlipped" view::yes; "addTabViewItem:" tab_add; "insertTabViewItem:atIndex:" tab_insert; "removeTabViewItem:" tab_remove; "tabViewItems" tab_all; "numberOfTabViewItems" tab_count; "tabViewItemAtIndex:" tab_at;
        "indexOfTabViewItem:" tab_index; "indexOfTabViewItemWithIdentifier:" tab_named; "selectTabViewItem:" tab_choose; "selectTabViewItemAtIndex:" tab_choose_at; "selectTabViewItemWithIdentifier:" tab_choose_named;
        "selectFirstTabViewItem:" tab_first; "selectNextTabViewItem:" tab_next; "selectPreviousTabViewItem:" tab_last; "selectedTabViewItem" tab_chosen; "delegate" tab_delegate; "setDelegate:" tab_set_delegate; "font" tab_font;
        "setFont:" tab_set_font; "tabViewType" tab_kind; "setTabViewType:" tab_set_kind; "contentRect" tab_content; "minimumSize" tab_least; "drawsBackground" view::yes; "setDrawsBackground:" ignored; "allowsTruncatedLabels" view::no;
        "setAllowsTruncatedLabels:" ignored; "setControlSize:" set_count; "controlSize" zero; "drawRect:" tab_draw; "mouseDown:" tab_pressed; "keyDown:" tab_typed; "acceptsFirstResponder" tab_has_keys;
        "intrinsicContentSize" tab_least;
    }, class_does: &[] },
    Own { name: "NSTabViewItem", parent: "NSObject", keeps: keeping::<Tab>(), does: does! {
        "initWithIdentifier:" item_init; "label" item_label; "setLabel:" item_set_label; "identifier" item_name; "setIdentifier:" item_set_name; "view" item_view; "setView:" item_set_view; "tabView" item_of; "tabState" item_state;
        "initialFirstResponder" item_first; "setInitialFirstResponder:" item_set_first; "toolTip" item_tip; "setToolTip:" item_set_tip; "setColor:" view::say_no;
    }, class_does: does! { "tabViewItemWithViewController:" found::none; } },
    Own { name: "NSSplitView", parent: "NSView", keeps: keeping::<Split>(), does: does! {
        "isFlipped" view::yes; "isVertical" split_down; "setVertical:" split_set_down; "delegate" split_delegate; "setDelegate:" split_set_delegate; "dividerThickness" split_wide; "dividerStyle" split_style; "setDividerStyle:" split_set_style;
        "adjustSubviews" split_fit; "viewWillDraw" split_will_draw; "didAddSubview:" split_added; "resizeSubviewsWithOldSize:" split_sized; "setPosition:ofDividerAtIndex:" split_go; "drawRect:" split_draw; "mouseDown:" split_pressed; "arrangedSubviews" split_all;
        "addArrangedSubview:" view::add; "autosaveName" split_name; "setAutosaveName:" split_set_name; "setHoldingPriority:forSubviewAtIndex:" split_hold; "isSubviewCollapsed:" split_gone;
    }, class_does: &[] },
    Own { name: "NSStackView", parent: "NSView", keeps: keeping::<Stack>(), does: does! {
        "initWithFrame:" stack_init; "orientation" stack_down; "setOrientation:" stack_set_down; "alignment" stack_align; "setAlignment:" stack_set_align; "spacing" stack_gap; "setSpacing:" stack_set_gap; "distribution" stack_how;
        "setDistribution:" stack_set_how; "edgeInsets" stack_edges; "setEdgeInsets:" stack_set_edges; "arrangedSubviews" stack_all; "views" stack_all; "addArrangedSubview:" stack_add; "insertArrangedSubview:atIndex:" stack_insert;
        "removeArrangedSubview:" stack_remove; "addView:inGravity:" stack_add_in; "removeView:" stack_remove_view; "setHuggingPriority:forOrientation:" stack_hug; "setClippingResistancePriority:forOrientation:" stack_hug;
        "setDetachesHiddenViews:" ignored; "setCustomSpacing:afterView:" stack_gap_after; "willRemoveSubview:" stack_lost;
    }, class_does: does! { "stackViewWithViews:" stack_new; } },
];

extern "C" fn ignored(_: Id, _: Sel, _: bool) {}
extern "C" fn zero(_: Id, _: Sel) -> usize {
    0
}
extern "C" fn set_count(_: Id, _: Sel, _: usize) {}

// Boxes with a title.

fn group(object: Id) -> &'static Group {
    kept::<Group>(object)
}
extern "C" fn init(object: Id, name: Sel, r: Rect) -> Id {
    let object = view::init_frame(object, name, r);
    let new = objc::autorelease(objc::new("NSView"));
    group(object).title.set(text::make("Title"));
    set_content(object, name, new);
    object
}
macro_rules! of_group {
    ($($get:ident $set:ident $field:ident $how:ident $kind:ty;)*) => {$(
        extern "C" fn $get(object: Id, _: Sel) -> $kind {
            group(object).$field.get()
        }
        extern "C" fn $set(object: Id, _: Sel, value: $kind) {
            group(object).$field.$how(value);
            lay(object);
        }
    )*};
}
of_group! {
    title set_title title set_copy Id;
    font_or_none set_font font set Id;
    place set_place place set usize;
    kind set_kind kind set usize;
    border set_border border set usize;
    edges set_edges edges set Size;
    clear set_clear clear set bool;
    face set_face face set Id;
    line set_line line set Id;
    wide set_wide wide set f64;
    round set_round round set f64;
}
extern "C" fn font(object: Id, name: Sel) -> Id {
    let own = font_or_none(object, name);
    if own.is_null() { control::font(11., false) } else { own }
}
fn is_line(object: Id) -> bool {
    group(object).kind.get() == 2
}
/// How much its title takes above what is in it.
fn title_high(object: Id) -> f64 {
    let it = group(object);
    if it.place.get() == 0 || is_line(object) || it.kind.get() == 4 || text::units(it.title.get()).is_empty() {
        return 0.;
    }
    let font = font(object, core::ptr::null());
    libm::ceil(send!(font, "ascender"; f64) - send!(font, "descender"; f64)) + 3.
}
fn lay(object: Id) {
    let it = group(object);
    let own = it.content.get();
    if !own.is_null() {
        let (edges, edge) = (it.edges.get(), if it.border.get() == 0 { 0. } else { 1. });
        let (x, y) = (edges.width + edge, edges.height + edge);
        view(own).inside.set(Some([x, y + title_high(object), x, y]));
        put_inside(object, own);
    }
    view::changed(object);
}
/// Put a view where it is to be in what it is in.
fn put_inside(object: Id, own: Id) {
    if let Some([left, top, right, bottom]) = view(own).inside.get() {
        let size = view::size(object);
        let low = if view::flipped(object) { top } else { bottom };
        view::place(own, Rect::new(left, low, (size.width - left - right).max(0.), (size.height - top - bottom).max(0.)));
    }
}
extern "C" fn content(object: Id, _: Sel) -> Id {
    group(object).content.get()
}
extern "C" fn set_content(object: Id, name: Sel, new: Id) {
    let it = group(object);
    let old = it.content.get();
    if !old.is_null() {
        view(old).inside.set(None);
        send!(old, "removeFromSuperview"; ());
    }
    it.content.set(new);
    if !new.is_null() {
        view::add(object, name, new);
    }
    lay(object);
}
/// What is put into a box goes to what is in it.
extern "C" fn add(object: Id, name: Sel, new: Id) {
    let own = group(object).content.get();
    if own.is_null() || new == own { view::add(object, name, new) } else { send!(own, "addSubview:", new; ()) }
}
extern "C" fn fit(object: Id, _: Sel) {
    let least = layout::least(object);
    send!(object, "setFrameSize:", least; ());
}
extern "C" fn own_size(object: Id, _: Sel) -> Size {
    let none = Size { width: -1., height: -1. };
    if !is_line(object) {
        return none;
    }
    let size = view::size(object);
    if size.height > size.width && size.width < 10. { Size { width: 5., ..none } } else { Size { height: 5., ..none } }
}
extern "C" fn draw(object: Id, name: Sel, _: Rect) {
    let (it, r) = (group(object), view::area(object));
    if it.clear.get() {
        return;
    }
    if is_line(object) {
        let middle = if r.size.width >= r.size.height { Rect::new(0., libm::floor(r.size.height / 2.), r.size.width, 1.) } else { Rect::new(libm::floor(r.size.width / 2.), 0., 1., r.size.height) };
        return colour::fill(&colour::rect(middle), colour::ink(look::EDGE));
    }
    let high = title_high(object);
    let area = Rect::new(0., 0., r.size.width, r.size.height - high);
    if it.kind.get() == 4 {
        // Its own colours.
        let shape = colour::round(area.within(it.wide.get() / 2., it.wide.get() / 2.), it.round.get());
        if !it.face.get().is_null() {
            colour::fill(&shape, colour::colour(it.face.get()));
        }
        if it.border.get() != 0 && it.wide.get() > 0. {
            let line = if it.line.get().is_null() { colour::ink(look::EDGE) } else { colour::colour(it.line.get()) };
            colour::line(&shape, line, it.wide.get());
        }
        return;
    }
    if it.border.get() != 0 {
        let shape = colour::round(area.within(0.5, 0.5), 5.);
        colour::fill(&shape, Colour::new(0., 0., 0., 0.03));
        colour::line(&shape, colour::ink(look::GRID), 1.);
    }
    if high > 0. {
        control::draw_text(&text::shown(it.title.get()), font(object, name), colour::ink(look::TEXT), Rect::new(6., r.size.height - high + 1., r.size.width - 12., high - 1.), Align::Left);
    }
}

// Tabs.

const TABS: f64 = 24.;
fn tabs(object: Id) -> &'static Tabs {
    kept::<Tabs>(object)
}
fn tab(object: Id) -> &'static Tab {
    kept::<Tab>(object)
}
fn has_tabs(object: Id) -> bool {
    tabs(object).kind.get() < 4
}
fn tab_items(object: Id) -> Vec<Id> {
    tabs(object).items.borrow().iter().map(Held::get).collect()
}
fn tab_inside(object: Id) -> [f64; 4] {
    if has_tabs(object) { [7., TABS + 7., 7., 7.] } else { [0.; 4] }
}
extern "C" fn tab_add(object: Id, name: Sel, new: Id) {
    let count = tabs(object).items.borrow().len();
    tab_insert(object, name, new, count);
}
extern "C" fn tab_insert(object: Id, name: Sel, new: Id, at: usize) {
    let it = tabs(object);
    let count = it.items.borrow().len();
    if at > count {
        found::out_of_bounds(object, name, at, count);
    }
    tab(new).of.set(object);
    it.items.borrow_mut().insert(at, Held::with(new));
    match it.chosen.get() {
        None => tab_choose_at(object, name, 0),
        Some(now) if at <= now => it.chosen.set(Some(now + 1)),
        Some(_) => {}
    }
    tabs_changed(object);
}
fn tabs_changed(object: Id) {
    app_say(object, "tabViewDidChangeNumberOfTabViewItems:");
    view::changed(object);
}
fn app_say(object: Id, what: &str) {
    super::app::tell(tabs(object).delegate.get(), what, object);
}
extern "C" fn tab_remove(object: Id, name: Sel, old: Id) {
    let it = tabs(object);
    let Ok(at) = usize::try_from(tab_index(object, name, old)) else { return };
    let now = it.chosen.get();
    if now == Some(at) {
        hide_tab(object);
        it.chosen.set(None);
    } else if let Some(now) = now.filter(|&now| now > at) {
        it.chosen.set(Some(now - 1));
    }
    let gone = it.items.borrow_mut().remove(at);
    tab(gone.get()).of.set(null_mut());
    let left = it.items.borrow().len();
    if it.chosen.get().is_none() && left > 0 {
        tab_choose_at(object, name, at.min(left - 1));
    }
    tabs_changed(object);
}
fn hide_tab(object: Id) {
    let now = tab_chosen(object, core::ptr::null());
    if !now.is_null() && !tab(now).inner.get().is_null() {
        let own = tab(now).inner.get();
        send!(own, "removeFromSuperview"; ());
        view(own).inside.set(None);
    }
}
fn show_tab(object: Id) {
    let now = tab_chosen(object, core::ptr::null());
    if !now.is_null() && !tab(now).inner.get().is_null() {
        let own = tab(now).inner.get();
        view(own).inside.set(Some(tab_inside(object)));
        view::add(object, core::ptr::null(), own);
        put_inside(object, own);
    }
    view::changed(object);
}
extern "C" fn tab_all(object: Id, _: Sel) -> Id {
    list::make(&tab_items(object))
}
extern "C" fn tab_count(object: Id, _: Sel) -> isize {
    tabs(object).items.borrow().len() as isize
}
extern "C" fn tab_at(object: Id, name: Sel, at: usize) -> Id {
    let all = tab_items(object);
    all.get(at).copied().unwrap_or_else(|| found::out_of_bounds(object, name, at, all.len()))
}
extern "C" fn tab_index(object: Id, _: Sel, one: Id) -> isize {
    tab_items(object).into_iter().position(|other| other == one).unwrap_or(found::NOT_FOUND) as isize
}
extern "C" fn tab_named(object: Id, _: Sel, name: Id) -> isize {
    tab_items(object).into_iter().position(|one| found::alike(tab(one).name.get(), name)).unwrap_or(found::NOT_FOUND) as isize
}
extern "C" fn tab_choose(object: Id, name: Sel, one: Id) {
    let at = tab_index(object, name, one) as usize;
    if at != found::NOT_FOUND {
        tab_choose_at(object, name, at);
    }
}
extern "C" fn tab_choose_named(object: Id, name: Sel, wanted: Id) {
    let at = tab_named(object, name, wanted) as usize;
    if at != found::NOT_FOUND {
        tab_choose_at(object, name, at);
    }
}
extern "C" fn tab_choose_at(object: Id, name: Sel, at: usize) {
    let it = tabs(object);
    let one = tab_at(object, name, at);
    if it.chosen.get() == Some(at) {
        return;
    }
    let who = it.delegate.get();
    if !who.is_null() && objc::responds(who, sel!("tabView:shouldSelectTabViewItem:")) && !send!(who, "tabView:shouldSelectTabViewItem:", object, one; bool) {
        return;
    }
    if !who.is_null() && objc::responds(who, sel!("tabView:willSelectTabViewItem:")) {
        send!(who, "tabView:willSelectTabViewItem:", object, one; ());
    }
    hide_tab(object);
    it.chosen.set(Some(at));
    show_tab(object);
    if !who.is_null() && objc::responds(who, sel!("tabView:didSelectTabViewItem:")) {
        send!(who, "tabView:didSelectTabViewItem:", object, one; ());
    }
}
extern "C" fn tab_first(object: Id, name: Sel, _: Id) {
    if !tabs(object).items.borrow().is_empty() {
        tab_choose_at(object, name, 0);
    }
}
extern "C" fn tab_next(object: Id, name: Sel, _: Id) {
    let next = tabs(object).chosen.get().map_or(0, |at| at + 1);
    if next < tabs(object).items.borrow().len() {
        tab_choose_at(object, name, next);
    }
}
extern "C" fn tab_last(object: Id, name: Sel, _: Id) {
    if let Some(at) = tabs(object).chosen.get().filter(|&at| at > 0) {
        tab_choose_at(object, name, at - 1);
    }
}
extern "C" fn tab_chosen(object: Id, _: Sel) -> Id {
    let it = tabs(object);
    it.chosen.get().and_then(|at| it.items.borrow().get(at).map(Held::get)).unwrap_or(null_mut())
}
extern "C" fn tab_delegate(object: Id, _: Sel) -> Id {
    tabs(object).delegate.get()
}
extern "C" fn tab_set_delegate(object: Id, _: Sel, who: Id) {
    tabs(object).delegate.set(who);
}
extern "C" fn tab_font(object: Id, _: Sel) -> Id {
    let own = tabs(object).font.get();
    if own.is_null() { control::font(13., false) } else { own }
}
extern "C" fn tab_set_font(object: Id, _: Sel, font: Id) {
    tabs(object).font.set(font);
    redraw(object);
}
extern "C" fn tab_kind(object: Id, _: Sel) -> usize {
    tabs(object).kind.get()
}
extern "C" fn tab_set_kind(object: Id, _: Sel, kind: usize) {
    tabs(object).kind.set(kind);
    hide_tab(object);
    show_tab(object);
}
extern "C" fn tab_content(object: Id, _: Sel) -> Rect {
    let ([left, top, right, bottom], size) = (tab_inside(object), view::size(object));
    Rect::new(left, top, (size.width - left - right).max(0.), (size.height - top - bottom).max(0.))
}
/// Where each tab is.
fn tab_places(object: Id) -> Vec<(Id, Rect)> {
    let font = tab_font(object, core::ptr::null());
    let all: Vec<(Id, f64)> = tab_items(object).into_iter().map(|one| (one, control::text_width(&text::shown(tab(one).label.get()), font) + 24.)).collect();
    let whole: f64 = all.iter().map(|one| one.1).sum();
    let room = view::size(object).width - 8.;
    // Too many are all made smaller.
    let by = if whole > room && whole > 0. { room / whole } else { 1. };
    let mut x = libm::round(4. + (room - whole * by) / 2.);
    all.into_iter().map(|(one, wide)| {
        let r = Rect::new(x, 1., wide * by, TABS - 2.);
        x += wide * by;
        (one, r)
    }).collect()
}
extern "C" fn tab_least(object: Id, _: Sel) -> Size {
    if !has_tabs(object) {
        return Size { width: -1., height: -1. };
    }
    let font = tab_font(object, core::ptr::null());
    let wide: f64 = tab_items(object).into_iter().map(|one| control::text_width(&text::shown(tab(one).label.get()), font) + 24.).sum();
    // Those that are not shown are to have room too.
    let (mut size, [left, top, right, bottom]) = (Size { width: wide + 8., height: TABS }, tab_inside(object));
    let now = tab_chosen(object, core::ptr::null());
    for one in tab_items(object) {
        let own = tab(one).inner.get();
        if one == now {
            // It may be another once it is not shown any more.
            tab(one).least.set(None);
        } else if !own.is_null() {
            let known = tab(one).least.get().filter(|known| (known.0, known.1) == (own, layout::unseen()));
            let least = known.map_or_else(|| layout::least(own), |known| known.2);
            tab(one).least.set(Some((own, layout::unseen(), least)));
            size = Size { width: size.width.max(least.width + left + right), height: size.height.max(least.height + top + bottom) };
        }
    }
    size
}
extern "C" fn tab_draw(object: Id, name: Sel, _: Rect) {
    if !has_tabs(object) {
        return;
    }
    let size = view::size(object);
    let body = colour::round(Rect::new(0.5, TABS / 2. + 0.5, size.width - 1., (size.height - TABS / 2. - 1.).max(0.)), 6.);
    colour::fill(&body, Colour::new(0., 0., 0., 0.025));
    colour::line(&body, colour::ink(look::GRID), 1.);
    let places = tab_places(object);
    let Some(all) = places.iter().map(|one| one.1).reduce(|a, b| a.both(&b)) else { return };
    control::plate(all, 5., false, true, false);
    let (now, font) = (tab_chosen(object, name), tab_font(object, name));
    for (n, (one, r)) in places.iter().enumerate() {
        let is = *one == now;
        if is {
            colour::fill(&colour::round(r.within(1., 1.), 4.), colour::ink(look::ACCENT));
        } else if n > 0 && places[n - 1].0 != now {
            colour::fill(&colour::rect(Rect::new(r.at.x, r.at.y + 5., 1., r.size.height - 10.)), colour::ink(look::EDGE));
        }
        control::draw_text(&text::shown(tab(*one).label.get()), font, colour::ink(if is { look::ON } else { look::TEXT }), r.within(4., 0.), Align::Middle);
    }
    control::ring(object, all.within(-1., -1.), 6.);
}
extern "C" fn tab_pressed(object: Id, name: Sel, event: Id) {
    let at = view::place_of(object, event);
    if let Some(n) = tab_places(object).iter().position(|one| one.1.has(at)).filter(|_| has_tabs(object)) {
        tab_choose_at(object, name, n);
    }
}
extern "C" fn tab_has_keys(object: Id, _: Sel) -> bool {
    has_tabs(object) && !tabs(object).items.borrow().is_empty()
}
extern "C" fn tab_typed(object: Id, name: Sel, event: Id) {
    match event::event(event).plain_char() {
        Some('\u{f702}') => tab_last(object, name, null_mut()),
        Some('\u{f703}') => tab_next(object, name, null_mut()),
        _ => send!(send!(object, "nextResponder"), "keyDown:", event; ()),
    }
}
extern "C" fn item_init(object: Id, _: Sel, name: Id) -> Id {
    tab(object).name.set(name);
    let new = objc::new("NSView");
    tab(object).inner.set(new);
    objc::release(new);
    object
}
extern "C" fn item_label(object: Id, _: Sel) -> Id {
    let own = tab(object).label.get();
    if own.is_null() { text::make("") } else { own }
}
extern "C" fn item_set_label(object: Id, _: Sel, label: Id) {
    tab(object).label.set_copy(label);
    if !tab(object).of.get().is_null() {
        view::changed(tab(object).of.get());
    }
}
extern "C" fn item_name(object: Id, _: Sel) -> Id {
    tab(object).name.get()
}
extern "C" fn item_set_name(object: Id, _: Sel, name: Id) {
    tab(object).name.set(name);
}
extern "C" fn item_view(object: Id, _: Sel) -> Id {
    tab(object).inner.get()
}
extern "C" fn item_set_view(object: Id, name: Sel, new: Id) {
    let of = tab(object).of.get();
    let shown = !of.is_null() && tab_chosen(of, name) == object;
    if shown {
        hide_tab(of);
    }
    tab(object).inner.set(new);
    if shown {
        show_tab(of);
    }
}
extern "C" fn item_of(object: Id, _: Sel) -> Id {
    tab(object).of.get()
}
extern "C" fn item_state(object: Id, name: Sel) -> usize {
    let of = tab(object).of.get();
    usize::from(of.is_null() || tab_chosen(of, name) != object)
}
extern "C" fn item_first(object: Id, _: Sel) -> Id {
    tab(object).first.get()
}
extern "C" fn item_set_first(object: Id, _: Sel, first: Id) {
    tab(object).first.set(first);
}
extern "C" fn item_tip(object: Id, _: Sel) -> Id {
    tab(object).tip.get()
}
extern "C" fn item_set_tip(object: Id, _: Sel, tip: Id) {
    tab(object).tip.set_copy(tip);
}

// Views next to each other, with an edge that can be moved.

fn split(object: Id) -> &'static Split {
    kept::<Split>(object)
}
props! { Split;
    split_down split_set_down_only vertical bool;
    split_style split_set_style style isize;
}
holds! { Split;
    split_name split_set_name name set_copy;
}
extern "C" fn split_set_down(object: Id, name: Sel, is: bool) {
    split_set_down_only(object, name, is);
    split_fit(object, name);
}
extern "C" fn split_delegate(object: Id, _: Sel) -> Id {
    split(object).delegate.get()
}
extern "C" fn split_set_delegate(object: Id, _: Sel, who: Id) {
    split(object).delegate.set(who);
}
extern "C" fn split_wide(object: Id, _: Sel) -> f64 {
    if split(object).style.get() == 2 { 1. } else { 6. }
}
extern "C" fn split_all(object: Id, _: Sel) -> Id {
    list::make(&view::children_of(object))
}
extern "C" fn split_hold(_: Id, _: Sel, _: f32, _: isize) {}
extern "C" fn split_gone(_: Id, _: Sel, one: Id) -> bool {
    view(one).hidden.get()
}
/// How long the views are along it.
fn split_long(object: Id, one: Id) -> f64 {
    let size = view::size(one);
    if split(object).vertical.get() { size.width } else { size.height }
}
fn split_seen(object: Id) -> Vec<Id> {
    view::children_of(object).into_iter().filter(|&one| !view(one).hidden.get()).collect()
}
fn split_lay(object: Id, long: &[f64]) {
    let (size, wide, down) = (view::size(object), send!(object, "dividerThickness"; f64), split(object).vertical.get());
    let mut at = 0.;
    for (one, long) in split_seen(object).into_iter().zip(long) {
        let long = libm::round(long.max(0.));
        view::place(one, if down { Rect::new(at, 0., long, size.height) } else { Rect::new(0., at, size.width, long) });
        at += long + wide;
    }
    *split(object).laid.borrow_mut() = split_seen(object).into_iter().map(|one| (one, split_long(object, one))).collect();
    note::say("NSSplitViewDidResizeSubviewsNotification", object);
    super::app::tell(split(object).delegate.get(), "splitViewDidResizeSubviews:", object);
    redraw(object);
}
extern "C" fn split_fit(object: Id, _: Sel) {
    let all = split_seen(object);
    if all.is_empty() {
        return;
    }
    let wide = send!(object, "dividerThickness"; f64);
    let room = split_long(object, object) - wide * (all.len() - 1) as f64;
    let old: Vec<f64> = all.iter().map(|&one| split_long(object, one)).collect();
    let whole: f64 = old.iter().sum();
    let mut new: Vec<f64> = old.iter().map(|long| if whole > 0. { long * room / whole } else { room / all.len() as f64 }).collect();
    // A new one without a size gets some; one that is only flat is to grow later.
    let none = |&one: &Id| view::size(one).width == 0. && view::size(one).height == 0.;
    if whole > 0. && all.iter().any(none) {
        new = alloc::vec![room / all.len() as f64; all.len()];
    }
    // The last one has what the others leave, so that all is filled.
    if let Some((last, others)) = new.split_last_mut() {
        *last = room - others.iter().map(|long| libm::round(*long)).sum::<f64>();
    }
    split_lay(object, &new);
}
/// The program may have given one of them another size.
extern "C" fn split_will_draw(object: Id, name: Sel) {
    let all = split_seen(object);
    let wide = send!(object, "dividerThickness"; f64);
    let filled = all.iter().map(|&one| split_long(object, one)).sum::<f64>() + wide * all.len().saturating_sub(1) as f64;
    let less = split_long(object, object) - filled;
    if all.is_empty() || less.abs() < 1. {
        return;
    }
    // That one stays as it was made, and the others have what is left.
    let laid = split(object).laid.borrow().clone();
    let old: Vec<(f64, bool)> = all.iter().map(|&one| { let long = split_long(object, one); (long, laid.contains(&(one, long))) }).collect();
    let others: f64 = old.iter().filter(|one| one.1).map(|one| one.0).sum();
    if others + less < 1. {
        return split_fit(object, name);
    }
    let mut new: Vec<f64> = old.iter().map(|&(long, other)| if other { libm::round(long * (others + less) / others) } else { long }).collect();
    let over = new.iter().sum::<f64>() - old.iter().map(|one| one.0).sum::<f64>() - less;
    if let Some(n) = old.iter().rposition(|one| one.1) {
        new[n] -= over;
    }
    split_lay(object, &new);
}
extern "C" fn split_added(object: Id, name: Sel, _: Id) {
    split_fit(object, name);
}
extern "C" fn split_sized(object: Id, name: Sel, old: Size) {
    let who = split(object).delegate.get();
    if !who.is_null() && objc::responds(who, sel!("splitView:resizeSubviewsWithOldSize:")) {
        return send!(who, "splitView:resizeSubviewsWithOldSize:", object, old; ());
    }
    split_fit(object, name);
}
extern "C" fn split_go(object: Id, _: Sel, to: f64, n: usize) {
    let all = split_seen(object);
    if n + 1 >= all.len() {
        return;
    }
    let wide = send!(object, "dividerThickness"; f64);
    let mut long: Vec<f64> = all.iter().map(|&one| split_long(object, one)).collect();
    let begin: f64 = long[..n].iter().sum::<f64>() + wide * n as f64;
    let both = long[n] + long[n + 1];
    let (mut least, mut most) = (begin, begin + both);
    let who = split(object).delegate.get();
    if !who.is_null() && objc::responds(who, sel!("splitView:constrainMinCoordinate:ofSubviewAt:")) {
        least = send!(who, "splitView:constrainMinCoordinate:ofSubviewAt:", object, least, n; f64);
    }
    if !who.is_null() && objc::responds(who, sel!("splitView:constrainMaxCoordinate:ofSubviewAt:")) {
        most = send!(who, "splitView:constrainMaxCoordinate:ofSubviewAt:", object, most, n; f64);
    }
    let first = (to.min(most).max(least) - begin).clamp(0., both);
    long[n] = first;
    long[n + 1] = both - first;
    split_lay(object, &long);
}
extern "C" fn split_draw(object: Id, _: Sel, _: Rect) {
    let (size, down, wide) = (view::size(object), split(object).vertical.get(), send!(object, "dividerThickness"; f64));
    let all = split_seen(object);
    for &one in all.iter().rev().skip(1) {
        let r = view(one).frame.get();
        let place = if down { Rect::new(r.right(), 0., wide, size.height) } else { Rect::new(0., r.top(), size.width, wide) };
        colour::fill(&colour::rect(place), colour::ink(if wide > 1. { look::GRID } else { look::EDGE }));
    }
}
extern "C" fn split_pressed(object: Id, _: Sel, event: Id) {
    let down = split(object).vertical.get();
    let along = |event: Id| {
        let at = view::place_of(object, event);
        if down { at.x } else { at.y }
    };
    let at = along(event);
    let all = split_seen(object);
    let end = |one: Id| {
        let r = view(one).frame.get();
        if down { r.right() } else { r.top() }
    };
    let Some(n) = all.iter().position(|&one| (end(one) - 2.0..end(one) + 9.).contains(&at)) else { return };
    let grip = at - end(all[n]);
    super::app::follow(|event| {
        send!(object, "setPosition:ofDividerAtIndex:", along(event) - grip, n; ());
        true
    });
}

// Views in a row or a column, which rules put there.

fn stack(object: Id) -> &'static Stack {
    kept::<Stack>(object)
}
extern "C" fn stack_init(object: Id, name: Sel, r: Rect) -> Id {
    view::init_frame(object, name, r)
}
extern "C" fn stack_new(_: Id, name: Sel, all: Id) -> Id {
    let new = objc::autorelease(objc::new("NSStackView"));
    view(new).by_frame.set(false);
    for one in list::items(all) {
        stack_add(new, name, one);
    }
    new
}
macro_rules! of_stack {
    ($($get:ident $set:ident $field:ident $kind:ty;)*) => {$(
        extern "C" fn $get(object: Id, _: Sel) -> $kind {
            stack(object).$field.get()
        }
        extern "C" fn $set(object: Id, _: Sel, value: $kind) {
            stack(object).$field.set(value);
            stack_lay(object);
        }
    )*};
}
of_stack! {
    stack_align stack_set_align align isize;
    stack_gap stack_set_gap gap f64;
    stack_how stack_set_how how isize;
    stack_edges stack_set_edges edges Rect;
}
extern "C" fn stack_down(object: Id, _: Sel) -> isize {
    isize::from(stack(object).down.get())
}
extern "C" fn stack_set_down(object: Id, _: Sel, down: isize) {
    let it = stack(object);
    if it.down.replace(down != 0) != (down != 0) {
        // In the middle, as before: `NSLayoutAttributeCenterX` and `CenterY`.
        it.align.set(if down != 0 { 9 } else { 10 });
        stack_lay(object);
    }
}
extern "C" fn stack_all(object: Id, _: Sel) -> Id {
    let all: Vec<Id> = stack(object).all.borrow().iter().map(Held::get).collect();
    list::make(&all)
}
extern "C" fn stack_add(object: Id, name: Sel, new: Id) {
    let count = stack(object).all.borrow().len();
    stack_insert(object, name, new, count as isize);
}
extern "C" fn stack_add_in(object: Id, name: Sel, new: Id, _: isize) {
    stack_add(object, name, new);
}
extern "C" fn stack_insert(object: Id, name: Sel, new: Id, at: isize) {
    let mut all = stack(object).all.borrow_mut();
    all.retain(|one| one.get() != new);
    let at = (at.max(0) as usize).min(all.len());
    all.insert(at, Held::with(new));
    drop(all);
    view(new).by_frame.set(false);
    if view(new).parent.get() != object {
        view::add(object, name, new);
    }
    stack_lay(object);
}
extern "C" fn stack_remove(object: Id, _: Sel, old: Id) {
    stack(object).all.borrow_mut().retain(|one| one.get() != old);
    stack_lay(object);
}
extern "C" fn stack_remove_view(object: Id, name: Sel, old: Id) {
    stack_remove(object, name, old);
    send!(old, "removeFromSuperview"; ());
}
extern "C" fn stack_lost(object: Id, name: Sel, old: Id) {
    if stack(object).all.borrow().iter().any(|one| one.get() == old) {
        stack_remove(object, name, old);
    }
}
extern "C" fn stack_hug(_: Id, _: Sel, _: f32, _: isize) {}
extern "C" fn stack_gap_after(_: Id, _: Sel, _: f64, _: Id) {}
/// Say anew where its views are.
fn stack_lay(object: Id) {
    let it = stack(object);
    for old in it.rules.take() {
        view::remove_rule(object, core::ptr::null(), old.get());
    }
    let all: Vec<Id> = it.all.borrow().iter().map(Held::get).filter(|&one| !view(one).hidden.get()).collect();
    let (Some(&first), Some(&last)) = (all.first(), all.last()) else { return };
    // `NSEdgeInsets`: top, left, bottom, right.
    let edges = it.edges.get();
    let [top, left, bottom, right] = [edges.at.x, edges.at.y, edges.size.width, edges.size.height];
    // `NSLayoutAttribute`: left 1, right 2, top 3, bottom 4, width 7, height 8,
    // the middles 9 and 10.
    let down = it.down.get();
    let (begin, end, long) = if down { (3, 4, 8) } else { (1, 2, 7) };
    let (side, other, near, far) = if down { (1, 2, left, right) } else { (3, 4, top, bottom) };
    let mut rules = Vec::new();
    rules.push(layout::make(first, begin, 0, object, begin, 1., if down { top } else { left }));
    rules.push(layout::make(object, end, 0, last, end, 1., if down { bottom } else { right }));
    for two in all.windows(2) {
        // Equal gaps can be larger, others are as large as said.
        let is = isize::from(matches!(it.how.get(), 3 | 4));
        rules.push(layout::make(two[1], begin, is, two[0], end, 1., it.gap.get()));
        if it.how.get() == 1 {
            rules.push(layout::make(two[1], long, 0, two[0], long, 1., 0.));
        }
    }
    let align = match it.align.get() {
        5 => 1,
        6 => 2,
        other => other,
    };
    for &one in &all {
        rules.push(layout::make(one, side, 1, object, side, 1., near));
        rules.push(layout::make(object, other, 1, one, other, 1., far));
        let plus = if align == side { near } else if align == other { -far } else { 0. };
        rules.push(layout::make(one, align, 0, object, align, 1., plus));
    }
    for one in &rules {
        send!(object, "addConstraint:", *one; ());
    }
    *it.rules.borrow_mut() = rules.into_iter().map(Held::with).collect();
}
