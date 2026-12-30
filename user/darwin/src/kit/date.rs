//! `NSDatePicker`: a date and a time, part by part.

use alloc::{format, string::String, vec::Vec};
use core::cell::Cell;

use super::{
    app, control, event, look, things,
    things::Side,
    view,
    view::{bounds_of, flipped, place_of, redraw},
};
use crate::{
    found::{Held, dates},
    graph,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};
use wolfos_cocoa::{
    paint::Colour,
    shape::{Rect, Size},
};

#[derive(Default)]
struct Picker {
    at: Cell<f64>,
    /// Which parts one sees; the program's bits.
    parts: Cell<usize>,
    least: Held,
    most: Held,
    delegate: Cell<usize>,
    chosen: Cell<usize>,
    /// What was typed of the chosen part.
    typed: Cell<Option<i32>>,
    edge: Cell<bool>,
    bare: Cell<bool>,
    back: Held,
    ink: Held,
    held: Cell<Option<bool>>,
}
keeps!(Picker);

pub const CLASSES: &[Own] = &[Own { name: "NSDatePicker", parent: "NSControl", keeps: keeping::<Picker>(), does: does! {
    "initWithFrame:" init; "dateValue" date; "setDateValue:" set_date; "objectValue" date; "setObjectValue:" set_date; "minDate" least; "setMinDate:" set_least; "maxDate" most; "setMaxDate:" set_most;
    "datePickerElements" parts; "setDatePickerElements:" set_parts; "datePickerStyle" style; "setDatePickerStyle:" set_style; "datePickerMode" style; "setDatePickerMode:" super::ignored;
    "delegate" delegate; "setDelegate:" set_delegate; "isBezeled" edge; "setBezeled:" set_edge; "isBordered" edge; "setBordered:" set_border; "drawsBackground" draws; "setDrawsBackground:" set_draws;
    "backgroundColor" back; "setBackgroundColor:" set_back; "textColor" ink; "setTextColor:" set_ink; "setTimeZone:" super::ignored; "setCalendar:" super::ignored; "setLocale:" super::ignored;
    "acceptsFirstResponder" control::is_on; "becomeFirstResponder" begins; "resignFirstResponder" ends; "drawRect:" draw; "mouseDown:" press; "keyDown:" key; "intrinsicContentSize" size;
    "baselineOffsetFromBottom" baseline;
}, class_does: &[] }];

const DAY: usize = 0x20;
const MONTH: usize = 0x40;
const YEAR: usize = 0x80;
const MINUTES: usize = 0x04;
const HOURS: usize = 0x08;
const SECONDS: usize = 0x02;

fn of(object: Id) -> &'static Picker {
    kept::<Picker>(object)
}
extern "C" fn init(object: Id, _: Sel, frame: Rect) -> Id {
    view::of(object).frame.set(frame);
    view::of(object).hug.set([250., 750.]);
    of(object).parts.set(0xe0);
    of(object).edge.set(true);
    object
}
extern "C" fn date(object: Id, _: Sel) -> Id {
    dates::make(of(object).at.get())
}
extern "C" fn set_date(object: Id, _: Sel, new: Id) {
    if !new.is_null() {
        put(object, dates::seconds(new));
    }
}
/// Between its least and most, and as its delegate wants it.
fn put(object: Id, to: f64) {
    let kept = of(object);
    let mut to = to;
    if !kept.least.get().is_null() {
        to = to.max(dates::seconds(kept.least.get()));
    }
    if !kept.most.get().is_null() {
        to = to.min(dates::seconds(kept.most.get()));
    }
    let delegate = kept.delegate.get() as Id;
    if objc::responds(delegate, sel!("datePickerCell:validateProposedDateValue:timeInterval:")) {
        let (mut new, mut length) = (dates::make(to), 0f64);
        send!(delegate, "datePickerCell:validateProposedDateValue:timeInterval:", send!(object, "cell"), &raw mut new, &raw mut length; ());
        if !new.is_null() {
            to = dates::seconds(new);
        }
    }
    kept.at.set(to);
    redraw(object);
}
extern "C" fn least(object: Id, _: Sel) -> Id {
    of(object).least.get()
}
extern "C" fn set_least(object: Id, _: Sel, new: Id) {
    of(object).least.set(new);
}
extern "C" fn most(object: Id, _: Sel) -> Id {
    of(object).most.get()
}
extern "C" fn set_most(object: Id, _: Sel, new: Id) {
    of(object).most.set(new);
}
extern "C" fn parts(object: Id, _: Sel) -> usize {
    of(object).parts.get()
}
extern "C" fn set_parts(object: Id, _: Sel, parts: usize) {
    of(object).parts.set(parts);
    of(object).chosen.set(0);
    super::layout::needs(object);
    redraw(object);
}
extern "C" fn style(_: Id, _: Sel) -> usize {
    0
}
extern "C" fn set_style(_: Id, _: Sel, style: usize) {
    if style == 1 {
        crate::say("a calendar to pick a date from is not there: its parts are shown instead");
    }
}
extern "C" fn delegate(object: Id, _: Sel) -> Id {
    of(object).delegate.get() as Id
}
extern "C" fn set_delegate(object: Id, _: Sel, new: Id) {
    of(object).delegate.set(new as usize);
}
extern "C" fn edge(object: Id, _: Sel) -> bool {
    of(object).edge.get()
}
extern "C" fn set_edge(object: Id, _: Sel, on: bool) {
    of(object).edge.set(on);
    redraw(object);
}
/// A plain border is another way to say the same.
extern "C" fn set_border(object: Id, name: Sel, on: bool) {
    if on {
        set_edge(object, name, on);
    }
}
extern "C" fn draws(object: Id, _: Sel) -> bool {
    !of(object).bare.get()
}
extern "C" fn set_draws(object: Id, _: Sel, on: bool) {
    of(object).bare.set(!on);
    redraw(object);
}
extern "C" fn back(object: Id, _: Sel) -> Id {
    of(object).back.get()
}
extern "C" fn set_back(object: Id, _: Sel, new: Id) {
    of(object).back.set(new);
    redraw(object);
}
extern "C" fn ink(object: Id, _: Sel) -> Id {
    of(object).ink.get()
}
extern "C" fn set_ink(object: Id, _: Sel, new: Id) {
    of(object).ink.set(new);
    redraw(object);
}

/// The parts one sees, in their order, with what stands before each.
fn seen(object: Id) -> Vec<(usize, &'static str)> {
    let on = of(object).parts.get();
    let mut all: Vec<(usize, &'static str)> = Vec::new();
    for (part, before) in [(YEAR, ""), (MONTH, "-"), (DAY, "-"), (HOURS, "  "), (MINUTES, ":"), (SECONDS, ":")] {
        if on & part != 0 {
            all.push((part, if all.is_empty() { "" } else { before }));
        }
    }
    all
}
fn value(object: Id, part: usize) -> i32 {
    let tm = dates::split(of(object).at.get());
    match part {
        YEAR => tm.year + 1900,
        MONTH => tm.mon + 1,
        DAY => tm.mday,
        HOURS => tm.hour,
        MINUTES => tm.min,
        _ => tm.sec,
    }
}
fn days(year: i32, month: i32) -> i32 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}
fn limits(object: Id, part: usize) -> (i32, i32) {
    match part {
        YEAR => (1, 9999),
        MONTH => (1, 12),
        DAY => (1, days(value(object, YEAR), value(object, MONTH))),
        HOURS => (0, 23),
        _ => (0, 59),
    }
}
/// One part becomes something else, the others stay.
fn change(object: Id, part: usize, to: i32) {
    let before = of(object).at.get();
    let mut tm = dates::split(before);
    match part {
        YEAR => tm.year = to - 1900,
        MONTH => tm.mon = to - 1,
        DAY => tm.mday = to,
        HOURS => tm.hour = to,
        MINUTES => tm.min = to,
        _ => tm.sec = to,
    }
    tm.mday = tm.mday.min(days(tm.year + 1900, tm.mon + 1));
    put(object, dates::join(&tm) + (before - libm::floor(before)));
    if of(object).at.get() != before {
        control::act(object);
    }
}
fn step(object: Id, up: bool) {
    let Some(&(part, _)) = seen(object).get(of(object).chosen.get()) else { return };
    settle(object);
    let (least, most) = limits(object, part);
    let to = value(object, part) + if up { 1 } else { -1 };
    change(object, part, if to > most { least } else if to < least { most } else { to });
}
fn written(object: Id, n: usize, part: usize) -> String {
    let kept = of(object);
    match kept.typed.get() {
        Some(typed) if n == kept.chosen.get() => format!("{typed}"),
        _ if part == YEAR => format!("{:04}", value(object, part)),
        _ => format!("{:02}", value(object, part)),
    }
}
/// What was typed counts now.
fn settle(object: Id) {
    let kept = of(object);
    if let Some(typed) = kept.typed.take()
        && let Some(&(part, _)) = seen(object).get(kept.chosen.get())
    {
        let (least, most) = limits(object, part);
        change(object, part, typed.clamp(least, most));
        redraw(object);
    }
}

const STEPPER: f64 = 18.;
extern "C" fn size(object: Id, _: Sel) -> Size {
    let font = control::font_of(object);
    let (up, down) = things::height_of(font);
    let wide: f64 = places(object).last().map_or(0., |one| one.1.right() - bounds_of(object).at.x);
    Size { width: libm::ceil(wide) + 8. + STEPPER + 4., height: up + down + 10. }
}
extern "C" fn baseline(object: Id, _: Sel) -> f64 {
    let frame = view::of(object).frame.get().size.height;
    let (up, down) = things::height_of(control::font_of(object));
    let height = if frame > 0. { frame } else { up + down + 10. };
    height - libm::floor((height - up - down) / 2.) - up
}
/// Where each part is, and its text.
fn places(object: Id) -> Vec<(String, Rect, &'static str, f64)> {
    let font = control::font_of(object);
    let room = bounds_of(object);
    let wide = |text: &str| things::width_of(&text.encode_utf16().collect::<Vec<_>>(), font);
    let mut x = room.at.x + 7.;
    seen(object).into_iter().enumerate().map(|(n, (part, before))| {
        let gap = x;
        x += wide(before);
        let text = written(object, n, part);
        // As wide as it can be, so that nothing moves.
        let place = Rect::new(x, room.at.y, wide(if part == YEAR { "0000" } else { "00" }), room.size.height);
        x += place.size.width;
        (text, place, before, gap)
    }).collect()
}
fn arrows(object: Id) -> Rect {
    let room = bounds_of(object);
    Rect::new(room.right() - STEPPER - 2., room.at.y + 2., STEPPER, room.size.height - 4.)
}
extern "C" fn draw(object: Id, _: Sel, _: Rect) {
    let (kept, room, up) = (of(object), bounds_of(object), flipped(object));
    let (font, keys, off) = (control::font_of(object), control::has_keys(object), control::of(object).off.get());
    let own = kept.ink.get();
    let ink = if own.is_null() || off { view::ink(!off) } else { graph::colour_of(own) };
    control::paint(|to| {
        if !kept.bare.get() {
            let back = kept.back.get();
            to.fill_round(room, 5., if back.is_null() { Colour::of(if off { look::GROUND } else { look::PAPER }) } else { graph::colour_of(back) });
        }
        if kept.edge.get() {
            to.frame(room, 5., if keys { 2. } else { 1. }, Colour::of(if keys { look::ACCENT } else { look::EDGE }));
        }
    });
    for (n, (text, place, before, gap)) in places(object).into_iter().enumerate() {
        let lit = keys && n == kept.chosen.get();
        if lit {
            control::paint(|to| to.fill_round(place.within(-2., 4.), 3., Colour::of(look::ACCENT)));
        }
        let units = |text: &str| text.encode_utf16().collect::<Vec<_>>();
        things::draw_in(&units(before), font, Rect::new(gap, place.at.y, place.at.x - gap + 1., place.size.height), Side::Left, up, ink);
        things::draw_in(&units(&text), font, Rect { size: Size { width: place.size.width + 1., ..place.size }, ..place }, Side::Right, up, if lit { Colour::of(look::PAPER) } else { ink });
    }
    let both = arrows(object);
    control::paint(|to| {
        let x = both.at.x + both.size.width / 2.;
        for above in [true, false] {
            let y = both.at.y + both.size.height * if above == up { 0.3 } else { 0.7 };
            let tip = if above == up { -1.5 } else { 1.5 };
            let ink = if kept.held.get() == Some(above) { Colour::of(look::ACCENT) } else { ink };
            to.line((x - 3., y - tip), (x, y + tip), 1.5, ink);
            to.line((x, y + tip), (x + 3., y - tip), 1.5, ink);
        }
    });
}
extern "C" fn begins(object: Id, _: Sel) -> bool {
    of(object).typed.set(None);
    true
}
extern "C" fn ends(object: Id, _: Sel) -> bool {
    settle(object);
    true
}
extern "C" fn press(object: Id, _: Sel, event: Id) {
    if control::of(object).off.get() {
        return;
    }
    objc::retain(object);
    let (kept, at, both) = (of(object), place_of(object, event), arrows(object));
    if at.x >= both.at.x {
        let up = (at.y < both.at.y + both.size.height / 2.) == flipped(object);
        kept.held.set(Some(up));
        step(object, up);
        let mut next = app::uptime() + 0.5;
        app::follow(|event, _| {
            if event.is_null() && app::uptime() >= next {
                next = app::uptime() + 0.08;
                step(object, up);
            }
        });
        kept.held.set(None);
    } else {
        settle(object);
        let near = places(object).iter().position(|one| at.x < one.1.right() + 2.).unwrap_or(seen(object).len().saturating_sub(1));
        kept.chosen.set(near);
    }
    redraw(object);
    objc::autorelease(object);
}
extern "C" fn key(object: Id, name: Sel, event: Id) {
    let kept = of(object);
    let all = seen(object);
    let Some(&(part, _)) = all.get(kept.chosen.get()) else { return view::pass(object, name, event) };
    let go = |to: usize| {
        settle(object);
        kept.chosen.set(to);
    };
    match event::units(event).first() {
        Some(0xf700) => step(object, true),
        Some(0xf701) => step(object, false),
        Some(0xf702) => go(kept.chosen.get().saturating_sub(1)),
        Some(0xf703) => go((kept.chosen.get() + 1).min(all.len() - 1)),
        Some(&unit @ 0x30..=0x39) => {
            let now = kept.typed.get().unwrap_or(0) * 10 + i32::from(unit - 0x30);
            kept.typed.set(Some(now));
            // No further digit could follow.
            if now * 10 > limits(object, part).1 || (part != YEAR && now >= 10) {
                settle(object);
                kept.chosen.set((kept.chosen.get() + 1).min(all.len() - 1));
            }
        }
        Some(8 | 0x7f) => kept.typed.set(kept.typed.get().map(|now| now / 10).filter(|&now| now > 0)),
        Some(0x0d | 3) if kept.typed.get().is_some() => settle(object),
        _ => return view::pass(object, name, event),
    }
    redraw(object);
}
