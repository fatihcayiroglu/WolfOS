//! `NSDatePicker`: a date and a time, part by part or in a month's leaf.

use alloc::{format, string::String, vec::Vec};
use core::cell::Cell;

use wolfos_cocoa::{
    paint::Colour,
    shape::{Rect, Size},
};
use wolfos_macho::date::{self, Tm};

use super::{
    Known, app,
    colour::{self, look},
    control::{self, Align, control},
    event, props,
    view::{self, redraw},
};
use crate::{
    found::{self, Held, dates},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};

struct Picker {
    date: Cell<f64>,
    /// `NSDatePickerElementFlags` and `NSDatePickerStyle`.
    parts: Cell<usize>,
    style: Cell<usize>,
    mode: Cell<usize>,
    least: Held,
    most: Held,
    delegate: Known,
    bezeled: Cell<bool>,
    bordered: Cell<bool>,
    clear: Cell<bool>,
    behind: Held,
    ink: Held,
    /// Which part is written, and what was typed of it.
    at: Cell<usize>,
    typed: Cell<Option<(i32, u32)>>,
    interval: Cell<f64>,
}
impl Default for Picker {
    fn default() -> Self {
        Self {
            date: Cell::new(dates::right_now()),
            parts: Cell::new(DAY | SECOND),
            style: Cell::default(),
            mode: Cell::default(),
            least: Held::default(),
            most: Held::default(),
            delegate: Known::default(),
            bezeled: Cell::new(true),
            bordered: Cell::default(),
            clear: Cell::default(),
            behind: Held::default(),
            ink: Held::default(),
            at: Cell::default(),
            typed: Cell::default(),
            interval: Cell::default(),
        }
    }
}
keeps!(Picker);
const MINUTE: usize = 0x0c;
const SECOND: usize = 0x0e;
const MONTH: usize = 0xc0;
const DAY: usize = 0xe0;

pub const CLASSES: &[Own] = &[Own { name: "NSDatePicker", parent: "NSControl", keeps: keeping::<Picker>(), does: does! {
    "dateValue" value; "setDateValue:" set_value; "objectValue" value; "setObjectValue:" set_value; "datePickerElements" parts; "setDatePickerElements:" set_parts; "datePickerStyle" style; "setDatePickerStyle:" set_style;
    "datePickerMode" mode; "setDatePickerMode:" set_mode; "minDate" least; "setMinDate:" set_least; "maxDate" most; "setMaxDate:" set_most; "delegate" delegate; "setDelegate:" set_delegate; "isBezeled" bezeled; "setBezeled:" set_bezeled;
    "isBordered" bordered; "setBordered:" set_bordered; "drawsBackground" draws; "setDrawsBackground:" set_draws; "backgroundColor" behind; "setBackgroundColor:" set_behind; "textColor" ink; "setTextColor:" set_ink;
    "timeInterval" interval; "setTimeInterval:" set_interval; "calendar" found::none; "setCalendar:" view::say_no; "locale" found::none; "setLocale:" view::say_no; "timeZone" found::none; "setTimeZone:" view::say_no;
    "drawRect:" draw; "mouseDown:" pressed; "keyDown:" typed; "intrinsicContentSize" own_size; "becomeFirstResponder" begin; "stringValue" shown;
}, class_does: &[] }];

fn picker(object: Id) -> &'static Picker {
    kept::<Picker>(object)
}
props! { Picker;
    parts set_parts parts usize;
    style set_style style usize;
    mode set_mode mode usize;
    bezeled set_bezeled bezeled bool;
    bordered set_bordered bordered bool;
    interval set_interval interval f64;
}
super::holds! { Picker;
    least set_least_only least set_copy;
    most set_most_only most set_copy;
    behind_or_none set_behind behind set;
    ink_or_none set_ink ink set;
}
extern "C" fn behind(object: Id, name: Sel) -> Id {
    let own = behind_or_none(object, name);
    if own.is_null() { colour::of(look::FIELD) } else { own }
}
extern "C" fn ink(object: Id, name: Sel) -> Id {
    let own = ink_or_none(object, name);
    if own.is_null() { colour::of(look::TEXT) } else { own }
}
extern "C" fn draws(object: Id, _: Sel) -> bool {
    !picker(object).clear.get()
}
extern "C" fn set_draws(object: Id, _: Sel, is: bool) {
    picker(object).clear.set(!is);
    redraw(object);
}
extern "C" fn delegate(object: Id, _: Sel) -> Id {
    picker(object).delegate.get()
}
extern "C" fn set_delegate(object: Id, _: Sel, who: Id) {
    picker(object).delegate.set(who);
}
extern "C" fn value(object: Id, _: Sel) -> Id {
    dates::make(picker(object).date.get())
}
fn within(object: Id, date: f64) -> f64 {
    let it = picker(object);
    let least = if it.least.get().is_null() { f64::MIN } else { dates::seconds(it.least.get()) };
    let most = if it.most.get().is_null() { f64::MAX } else { dates::seconds(it.most.get()) };
    date.min(most).max(least)
}
extern "C" fn set_value(object: Id, _: Sel, new: Id) {
    if !new.is_null() {
        picker(object).date.set(within(object, dates::seconds(new)));
        redraw(object);
    }
}
extern "C" fn set_least(object: Id, name: Sel, new: Id) {
    set_least_only(object, name, new);
    picker(object).date.set(within(object, picker(object).date.get()));
}
extern "C" fn set_most(object: Id, name: Sel, new: Id) {
    set_most_only(object, name, new);
    picker(object).date.set(within(object, picker(object).date.get()));
}
/// The person wants another date: who is asked may change it.
fn change(object: Id, date: f64) {
    let it = picker(object);
    let (mut new, mut long) = (dates::make(within(object, date)), it.interval.get());
    let who = it.delegate.get();
    if !who.is_null() && objc::responds(who, sel!("datePickerCell:validateProposedDateValue:timeInterval:")) {
        send!(who, "datePickerCell:validateProposedDateValue:timeInterval:", send!(object, "cell"), &raw mut new, &raw mut long; ());
        it.interval.set(long);
    }
    let new = within(object, dates::seconds(new));
    if it.date.replace(new) != new {
        redraw(object);
        control::act(object);
    }
}

// Part by part.

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Month,
    Day,
    Year,
    Hour,
    Minute,
    Second,
    Half,
}
/// The parts there are, and what is written behind each.
fn all_parts(object: Id) -> Vec<(Part, &'static str)> {
    let which = picker(object).parts.get();
    let has = |bits: usize| which & bits == bits;
    let mut all = Vec::new();
    if has(DAY) {
        all.extend([(Part::Month, "/"), (Part::Day, "/"), (Part::Year, "")]);
    } else if has(MONTH) {
        all.extend([(Part::Month, "/"), (Part::Year, "")]);
    }
    if has(MINUTE) {
        if let Some(last) = all.last_mut() {
            last.1 = ", ";
        }
        all.extend([(Part::Hour, ":"), (Part::Minute, if has(SECOND) { ":" } else { " " })]);
        if has(SECOND) {
            all.push((Part::Second, " "));
        }
        all.push((Part::Half, ""));
    }
    all
}
fn written(tm: &Tm, part: Part) -> String {
    match part {
        Part::Month => format!("{:>2}", tm.mon + 1),
        Part::Day => format!("{:>2}", tm.mday),
        Part::Year => format!("{}", tm.year + 1900),
        Part::Hour => format!("{:>2}", (tm.hour + 11) % 12 + 1),
        Part::Minute => format!("{:02}", tm.min),
        Part::Second => format!("{:02}", tm.sec),
        Part::Half => String::from(if tm.hour < 12 { "AM" } else { "PM" }),
    }
}
extern "C" fn shown(object: Id, _: Sel) -> Id {
    let tm = dates::split(picker(object).date.get());
    let all: String = all_parts(object).into_iter().map(|(part, after)| written(&tm, part).trim_start().chars().chain(after.chars()).collect::<String>()).collect();
    found::text::make(&all)
}
/// Each part, from where it is, and how wide.
fn places(object: Id) -> Vec<(Part, String, f64, f64, &'static str)> {
    let tm = dates::split(picker(object).date.get());
    let font = control::font_of(object, core::ptr::null());
    let digit = control::text_width("0", font);
    let mut x = 6.;
    all_parts(object).into_iter().map(|(part, after)| {
        let shown = written(&tm, part);
        let wide = if part == Part::Half { control::text_width("AM", font).max(control::text_width("PM", font)) } else { digit * shown.len() as f64 };
        let at = x;
        x += wide + control::text_width(after, font) + 2.;
        if after.ends_with(' ') {
            // A blank at the end has no width of its own.
            x += digit * 0.6;
        }
        (part, shown, at, wide, after)
    }).collect()
}
fn days(year: i32, mon: i32) -> i32 {
    // The day before the first of the next month.
    let next = date::join(&Tm { year, mon: mon + 1, mday: 1, ..Tm::default() });
    date::split(next - 1).map_or(30, |tm| tm.mday)
}
fn seconds(tm: &Tm) -> f64 {
    date::join(tm) as f64 - dates::FROM
}
/// The date with another part.
fn with(old: f64, part: Part, value: i32) -> f64 {
    let mut tm = dates::split(old);
    let rest = old - libm::floor(old);
    match part {
        Part::Month => tm.mon = value.clamp(1, 12) - 1,
        Part::Day => tm.mday = value.clamp(1, days(tm.year, tm.mon)),
        Part::Year => tm.year = value.clamp(1, 9999) - 1900,
        Part::Hour => tm.hour = value.clamp(0, 23),
        Part::Minute => tm.min = value.clamp(0, 59),
        Part::Second => tm.sec = value.clamp(0, 59),
        Part::Half => tm.hour = tm.hour % 12 + if value == 0 { 0 } else { 12 },
    }
    tm.mday = tm.mday.min(days(tm.year, tm.mon));
    seconds(&tm) + rest
}
/// The part one is at, one up or down; the others stay.
fn step(object: Id, by: i32) {
    let it = picker(object);
    let Some(&(part, _)) = all_parts(object).get(it.at.get()) else { return };
    let tm = dates::split(it.date.get());
    let (now, first, count) = match part {
        Part::Month => (tm.mon + 1, 1, 12),
        Part::Day => (tm.mday, 1, days(tm.year, tm.mon)),
        Part::Year => (tm.year + 1900, 1, 9999),
        Part::Hour => (tm.hour, 0, 24),
        Part::Minute => (tm.min, 0, 60),
        Part::Second => (tm.sec, 0, 60),
        Part::Half => (i32::from(tm.hour >= 12), 0, 2),
    };
    it.typed.set(None);
    change(object, with(it.date.get(), part, (now - first + by).rem_euclid(count) + first));
}
extern "C" fn begin(object: Id, _: Sel) -> bool {
    picker(object).typed.set(None);
    true
}
fn is_leaf(object: Id) -> bool {
    picker(object).style.get() == 1
}
extern "C" fn typed(object: Id, _: Sel, event: Id) {
    let it = picker(object);
    let count = all_parts(object).len();
    let key = event::event(event).plain_char();
    if is_leaf(object) {
        let day = match key {
            Some('\u{f702}') => -1.,
            Some('\u{f703}') => 1.,
            Some('\u{f700}') => -7.,
            Some('\u{f701}') => 7.,
            _ => return send!(send!(object, "nextResponder"), "keyDown:", event; ()),
        };
        return change(object, it.date.get() + day * 86400.);
    }
    match key {
        Some('\u{f700}') => step(object, 1),
        Some('\u{f701}') => step(object, -1),
        Some('\u{f702}') => go(object, it.at.get().saturating_sub(1)),
        Some('\u{f703}' | '/' | ':' | ',') => go(object, (it.at.get() + 1).min(count.saturating_sub(1))),
        Some(ch @ '0'..='9') => {
            let Some(&(part, _)) = all_parts(object).get(it.at.get()) else { return };
            let (old, digits) = it.typed.get().unwrap_or_default();
            let new = old * 10 + (ch as i32 - '0' as i32);
            let most = if part == Part::Year { 4 } else { 2 };
            it.typed.set((digits + 1 < most).then_some((new, digits + 1)));
            // A year counts when it is whole.
            if part == Part::Half || part == Part::Year && digits + 1 < most || new == 0 && matches!(part, Part::Month | Part::Day) {
                return;
            }
            let new = if part == Part::Hour {
                let late = dates::split(it.date.get()).hour >= 12;
                if new > 12 { new } else { new % 12 + if late { 12 } else { 0 } }
            } else {
                new
            };
            change(object, with(it.date.get(), part, new));
            if digits + 1 == most {
                go(object, (it.at.get() + 1).min(count.saturating_sub(1)));
            }
        }
        Some(ch @ ('a' | 'A' | 'p' | 'P')) if all_parts(object).get(it.at.get()).is_some_and(|one| one.0 == Part::Half) => {
            change(object, with(it.date.get(), Part::Half, i32::from(matches!(ch, 'p' | 'P'))));
        }
        _ => send!(send!(object, "nextResponder"), "keyDown:", event; ()),
    }
}
fn go(object: Id, at: usize) {
    picker(object).at.set(at);
    picker(object).typed.set(None);
    redraw(object);
}

// A leaf with a month.

const CELL: (f64, f64) = (26., 20.);
const HEAD: f64 = 44.;
/// The begin of the month that is shown, and how many days of the week are before
/// it.
fn month(object: Id) -> (Tm, i32) {
    let tm = dates::split(picker(object).date.get());
    let first = Tm { mday: 1, hour: 0, min: 0, sec: 0, ..tm };
    let first = date::split(date::join(&first)).unwrap_or_default();
    (first, first.wday)
}
const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

extern "C" fn own_size(object: Id, name: Sel) -> Size {
    if is_leaf(object) {
        return Size { width: 7. * CELL.0 + 12., height: HEAD + 6. * CELL.1 + 8. };
    }
    let last = places(object).last().map_or(20., |one| one.2 + one.3);
    let arrows = if picker(object).style.get() == 0 { 20. } else { 0. };
    let font = control::font_of(object, name);
    Size { width: libm::ceil(last + 6. + arrows), height: libm::ceil(send!(font, "ascender"; f64) - send!(font, "descender"; f64)) + 7. }
}
extern "C" fn draw(object: Id, name: Sel, _: Rect) {
    let it = picker(object);
    let good = control(object).enabled.get();
    let ink = if good { colour::colour(ink(object, name)) } else { colour::ink(look::FAINT) };
    let font = control::font_of(object, name);
    let r = view::area(object);
    if is_leaf(object) {
        return leaf(object, r, ink, font);
    }
    let arrows = it.style.get() == 0;
    let face = Rect::new(0., 0., r.size.width - if arrows { 19. } else { 0. }, r.size.height);
    if it.bezeled.get() || it.bordered.get() {
        let shape = colour::round(face.within(0.5, 0.5), 5.);
        colour::fill(&shape, colour::colour(behind(object, name)));
        colour::line(&shape, colour::ink(look::EDGE), 1.);
        control::ring(object, face, 5.);
    }
    let here = super::window::has_keys(object);
    for (n, (_, shown, x, wide, after)) in places(object).into_iter().enumerate() {
        let place = Rect::new(x, 3., wide, r.size.height - 6.);
        let at = here && n == it.at.get();
        if at {
            colour::fill(&colour::round(place.within(-1.5, 0.), 3.), colour::ink(look::ACCENT));
        }
        control::draw_text(shown.trim_start(), font, if at { colour::ink(look::ON) } else { ink }, place.within(-1., 0.), Align::Middle);
        control::draw_text(after, font, ink, Rect::new(x + wide + 1., 3., 12., r.size.height - 6.), Align::Left);
    }
    if arrows {
        let place = Rect::new(r.size.width - 16., (r.size.height - 21.) / 2., 15., 21.);
        control::plate(place, 5., false, good, false);
        let (x, y) = (place.at.x + 7.5, place.at.y);
        colour::line(&colour::lines(&[(x - 3., y + 7.), (x, y + 4.), (x + 3., y + 7.)]), ink, 1.4);
        colour::line(&colour::lines(&[(x - 3., y + 14.), (x, y + 17.), (x + 3., y + 14.)]), ink, 1.4);
    }
}
fn leaf(object: Id, r: Rect, ink: Colour, font: Id) {
    let it = picker(object);
    if !it.clear.get() {
        let shape = colour::round(r.within(0.5, 0.5), 5.);
        colour::fill(&shape, colour::colour(behind(object, core::ptr::null())));
        colour::line(&shape, colour::ink(look::EDGE), 1.);
    }
    let (first, before) = month(object);
    let title = format!("{} {}", MONTHS[first.mon.rem_euclid(12) as usize], first.year + 1900);
    control::draw_text(&title, control::font(13., true), ink, Rect::new(8., 4., r.size.width - 50., 20.), Align::Left);
    for (x, to) in [(r.size.width - 34., -3.), (r.size.width - 14., 3.)] {
        colour::line(&colour::lines(&[(x - to / 2., 10.), (x + to / 2., 14.), (x - to / 2., 18.)]), ink, 1.6);
    }
    let small = control::font(11., false);
    for (n, day) in ["S", "M", "T", "W", "T", "F", "S"].into_iter().enumerate() {
        control::draw_text(day, small, colour::ink(look::QUIET), Rect::new(6. + n as f64 * CELL.0, 25., CELL.0, 16.), Align::Middle);
    }
    let now = dates::split(it.date.get()).mday;
    for day in 1..=days(first.year, first.mon) {
        let n = before + day - 1;
        let place = Rect::new(6. + f64::from(n % 7) * CELL.0, HEAD + f64::from(n / 7) * CELL.1, CELL.0, CELL.1);
        if day == now {
            colour::fill(&colour::round(place.within(2., 1.), 5.), colour::ink(look::ACCENT));
        }
        control::draw_text(&format!("{day}"), font, if day == now { colour::ink(look::ON) } else { ink }, place, Align::Middle);
    }
}
extern "C" fn pressed(object: Id, _: Sel, event: Id) {
    if !control(object).enabled.get() {
        return;
    }
    let (it, at, size) = (picker(object), view::place_of(object, event), view::size(object));
    if is_leaf(object) {
        let (first, before) = month(object);
        if at.y < 24. {
            if at.x > size.width - 44. {
                let mut tm = dates::split(it.date.get());
                tm.mon += if at.x > size.width - 24. { 1 } else { -1 };
                tm.mday = tm.mday.min(days(tm.year, tm.mon));
                change(object, seconds(&tm));
            }
        } else if at.y >= HEAD {
            let n = ((at.y - HEAD) / CELL.1) as i32 * 7 + (((at.x - 6.) / CELL.0) as i32).clamp(0, 6);
            let day = n - before + 1;
            if (1..=days(first.year, first.mon)).contains(&day) {
                change(object, with(it.date.get(), Part::Day, day));
            }
        }
        return;
    }
    if it.style.get() == 0 && at.x > size.width - 18. {
        let up = at.y < size.height / 2.;
        step(object, if up { 1 } else { -1 });
        let mut next = dates::right_now() + 0.4;
        loop {
            let event = app::next(1 << event::UP | 1 << event::DRAGGED, next, true);
            if event.is_null() {
                step(object, if up { 1 } else { -1 });
                next = dates::right_now() + 0.1;
            } else if event::event(event).kind.get() == event::UP {
                break;
            }
        }
        return;
    }
    let all = places(object);
    let which = all.iter().rposition(|one| at.x >= one.2 - 2.).unwrap_or(0);
    go(object, which);
}
