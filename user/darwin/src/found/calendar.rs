//! `NSCalendar`, `NSDateComponents`, `NSTimeZone`, `NSLocale`, `NSDateInterval` and how dates
//! are written and read (ADR-0584). There is one calendar, the Gregorian, zones are so many
//! hours from Greenwich, and names are in English.

use alloc::{
    format,
    string::{String, ToString},
};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use super::{
    Held, NOT_FOUND, Range, constant,
    dates::{self, FROM, seconds},
    list, number, one_for_all, raise, text,
};
use crate::{
    objc::{self, Id, Own, Sel, class, does, keeping, keeps, kept, send},
    raw::{maybe, put},
};
use wolfos_macho::calendar::{self, Moment, Rules, Unit};

/// What a calendar is asked for by bits, and where `NSDateComponents` keeps it.
const UNITS: [(usize, Unit); 14] = [
    (1, Unit::Era), (2, Unit::Year), (3, Unit::Month), (4, Unit::Day), (5, Unit::Hour), (6, Unit::Minute), (7, Unit::Second), (15, Unit::Nano), (9, Unit::Weekday),
    (10, Unit::WeekdayOrdinal), (11, Unit::Quarter), (12, Unit::WeekOfMonth), (13, Unit::WeekOfYear), (14, Unit::WeekYear),
];
const NOT_SAID: i64 = i64::MAX;
#[derive(Default)]
struct Parts {
    all: [Cell<Option<i64>>; 14],
    calendar: Held,
    zone: Held,
    leap: Cell<bool>,
}
keeps!(Parts);
struct Calendar {
    name: RefCell<String>,
    rules: Cell<Rules>,
    zone: Held,
    locale: Held,
}
impl Default for Calendar {
    fn default() -> Self {
        Self { name: RefCell::new("gregorian".into()), rules: Cell::default(), zone: Held::default(), locale: Held::default() }
    }
}
keeps!(Calendar);
#[derive(Default)]
struct Zone(Cell<i64>);
keeps!(Zone);
#[derive(Default)]
struct Locale(Held);
keeps!(Locale);
/// From when, and for how long.
#[derive(Default)]
struct Span(Cell<f64>, Cell<f64>);
keeps!(Span);
#[derive(Default)]
struct Form {
    /// 0 not at all, 1 short to 4 full.
    date: Cell<usize>,
    time: Cell<usize>,
    pattern: Held,
    zone: Held,
    calendar: Held,
    locale: Held,
    easy: Cell<bool>,
    /// As `NSISO8601DateFormatter` is asked for it.
    how: Cell<usize>,
}
keeps!(Form);

pub const CLASSES: &[Own] = &[
    Own { name: "NSDateComponents", parent: "NSObject", keeps: keeping::<Parts>(), does: does! {
        "era" part::<0>; "year" part::<1>; "month" part::<2>; "day" part::<3>; "hour" part::<4>; "minute" part::<5>; "second" part::<6>; "nanosecond" part::<7>; "weekday" part::<8>;
        "weekdayOrdinal" part::<9>; "quarter" part::<10>; "weekOfMonth" part::<11>; "weekOfYear" part::<12>; "week" part::<12>; "yearForWeekOfYear" part::<13>;
        "setEra:" set_part::<0>; "setYear:" set_part::<1>; "setMonth:" set_part::<2>; "setDay:" set_part::<3>; "setHour:" set_part::<4>; "setMinute:" set_part::<5>; "setSecond:" set_part::<6>;
        "setNanosecond:" set_part::<7>; "setWeekday:" set_part::<8>; "setWeekdayOrdinal:" set_part::<9>; "setQuarter:" set_part::<10>; "setWeekOfMonth:" set_part::<11>; "setWeekOfYear:" set_part::<12>;
        "setWeek:" set_part::<12>; "setYearForWeekOfYear:" set_part::<13>; "setValue:forComponent:" set_value; "valueForComponent:" value_of; "calendar" parts_calendar; "setCalendar:" set_parts_calendar;
        "timeZone" parts_zone; "setTimeZone:" set_parts_zone; "isLeapMonth" leap; "setLeapMonth:" set_leap; "date" parts_date; "copyWithZone:" parts_copy; "isEqual:" parts_equal; "hash" parts_hash; "isValidDate" parts_valid;
    }, class_does: &[] },
    Own { name: "NSCalendar", parent: "NSObject", keeps: keeping::<Calendar>(), does: does! {
        "initWithCalendarIdentifier:" calendar_init; "calendarIdentifier" identifier; "timeZone" calendar_zone; "setTimeZone:" set_calendar_zone; "locale" calendar_locale; "setLocale:" set_calendar_locale;
        "firstWeekday" first_day; "setFirstWeekday:" set_first_day; "minimumDaysInFirstWeek" least_days; "setMinimumDaysInFirstWeek:" set_least_days; "copyWithZone:" calendar_copy; "isEqual:" calendar_equal; "hash" calendar_hash;
        "components:fromDate:" parts_of; "componentsInTimeZone:fromDate:" parts_in; "component:fromDate:" one_part; "dateFromComponents:" date_of; "dateByAddingComponents:toDate:options:" add_parts;
        "dateByAddingUnit:value:toDate:options:" add; "components:fromDate:toDate:options:" between; "components:fromDateComponents:toDateComponents:options:" between_parts;
        "rangeOfUnit:inUnit:forDate:" range; "minimumRangeOfUnit:" range_least; "maximumRangeOfUnit:" range_most; "ordinalityOfUnit:inUnit:forDate:" place; "rangeOfUnit:startDate:interval:forDate:" begin; "startOfDayForDate:" day_begin;
        "isDateInToday:" is_near::<0>; "isDateInTomorrow:" is_near::<1>; "isDateInYesterday:" is_near::<-1>; "isDateInWeekend:" is_weekend; "isDate:inSameDayAsDate:" is_same_day; "isDate:equalToDate:toUnitGranularity:" is_same;
        "compareDate:toDate:toUnitGranularity:" compare; "date:matchesComponents:" matches; "dateBySettingHour:minute:second:ofDate:options:" at_time; "dateWithEra:year:month:day:hour:minute:second:nanosecond:" date_with;
        "monthSymbols" months::<4>; "standaloneMonthSymbols" months::<4>; "shortMonthSymbols" months::<3>; "shortStandaloneMonthSymbols" months::<3>; "veryShortMonthSymbols" months::<1>; "veryShortStandaloneMonthSymbols" months::<1>;
        "weekdaySymbols" days::<4>; "standaloneWeekdaySymbols" days::<4>; "shortWeekdaySymbols" days::<3>; "shortStandaloneWeekdaySymbols" days::<3>; "veryShortWeekdaySymbols" days::<1>; "veryShortStandaloneWeekdaySymbols" days::<1>;
        "AMSymbol" morning; "PMSymbol" evening; "eraSymbols" eras;
    }, class_does: does! { "currentCalendar" calendar_new; "autoupdatingCurrentCalendar" calendar_new; "calendarWithIdentifier:" calendar_named; } },
    Own { name: "NSTimeZone", parent: "NSObject", keeps: keeping::<Zone>(), does: does! {
        "name" zone_name; "abbreviation" zone_name; "abbreviationForDate:" zone_name; "secondsFromGMT" ahead; "secondsFromGMTForDate:" ahead; "description" zone_name; "initWithName:" zone_init; "isEqual:" zone_equal;
        "isEqualToTimeZone:" zone_equal; "hash" ahead; "copyWithZone:" super::copy_is_itself; "isDaylightSavingTime" never; "isDaylightSavingTimeForDate:" never; "daylightSavingTimeOffset" no_time; "daylightSavingTimeOffsetForDate:" no_time;
        "nextDaylightSavingTimeTransition" super::none; "nextDaylightSavingTimeTransitionAfterDate:" super::none; "localizedName:locale:" zone_name;
    }, class_does: does! {
        "systemTimeZone" zone; "localTimeZone" zone; "defaultTimeZone" zone; "timeZoneForSecondsFromGMT:" zone_ahead; "timeZoneWithName:" zone_named; "timeZoneWithAbbreviation:" zone_named; "knownTimeZoneNames" zones;
        "resetSystemTimeZone" crate::block::nothing;
    } },
    Own { name: "NSLocale", parent: "NSObject", keeps: keeping::<Locale>(), does: does! {
        "initWithLocaleIdentifier:" locale_init; "localeIdentifier" language; "objectForKey:" locale_value; "languageCode" language_short; "countryCode" country; "decimalSeparator" point; "groupingSeparator" comma;
        "calendarIdentifier" gregorian; "usesMetricSystem" metric; "displayNameForKey:value:" super::none; "isEqual:" locale_equal; "hash" locale_hash; "copyWithZone:" super::copy_is_itself;
    }, class_does: does! {
        "currentLocale" locale; "autoupdatingCurrentLocale" locale; "systemLocale" locale; "localeWithLocaleIdentifier:" locale_named; "preferredLanguages" languages; "canonicalLocaleIdentifierFromString:" canonical;
        "canonicalLanguageIdentifierFromString:" canonical;
    } },
    Own { name: "NSDateInterval", parent: "NSObject", keeps: keeping::<Span>(), does: does! {
        "initWithStartDate:duration:" span_long; "initWithStartDate:endDate:" span_to; "startDate" span_from; "endDate" span_end; "duration" span_time; "containsDate:" span_has; "intersectsDateInterval:" span_meets;
        "intersectionWithDateInterval:" span_common; "isEqual:" span_equal; "isEqualToDateInterval:" span_equal; "compare:" span_compare; "hash" span_hash; "copyWithZone:" super::copy_is_itself;
    }, class_does: &[] },
    Own { name: "NSDateFormatter", parent: "NSFormatter", keeps: keeping::<Form>(), does: does! {
        "setDateStyle:" set_date; "dateStyle" date_style; "setTimeStyle:" set_time; "timeStyle" time_style; "setDateFormat:" set_pattern; "dateFormat" pattern; "setLocale:" set_locale; "locale" form_locale;
        "setTimeZone:" set_zone; "timeZone" form_zone; "setCalendar:" set_calendar; "calendar" form_calendar; "setLenient:" set_easy; "isLenient" easy; "setLocalizedDateFormatFromTemplate:" set_template; "setFormatterBehavior:" ignored;
        "setDoesRelativeDateFormatting:" ignored; "stringFromDate:" write; "stringForObjectValue:" write; "dateFromString:" read; "getObjectValue:forString:errorDescription:" read_into;
        "monthSymbols" months::<4>; "shortMonthSymbols" months::<3>; "weekdaySymbols" days::<4>; "shortWeekdaySymbols" days::<3>; "standaloneMonthSymbols" months::<4>; "AMSymbol" morning; "PMSymbol" evening;
    }, class_does: does! { "localizedStringFromDate:dateStyle:timeStyle:" write_as; "dateFormatFromTemplate:options:locale:" of_template; } },
    Own { name: "NSISO8601DateFormatter", parent: "NSFormatter", keeps: keeping::<Form>(), does: does! {
        "init" plain_init; "formatOptions" how; "setFormatOptions:" set_how; "timeZone" form_zone; "setTimeZone:" set_zone; "stringFromDate:" write_plain; "stringForObjectValue:" write_plain; "dateFromString:" read_plain;
    }, class_does: does! { "stringFromDate:timeZone:formatOptions:" write_plain_as; } },
];

extern "C" fn ignored(_: Id, _: Sel, _: usize) {}
extern "C" fn never(_: Id, _: Sel, _: Id) -> bool {
    false
}
extern "C" fn no_time(_: Id, _: Sel, _: Id) -> f64 {
    0.
}
fn unit(bit: usize) -> Option<(usize, Unit)> {
    UNITS.iter().enumerate().find(|(_, one)| 1 << one.0 == bit).map(|(n, one)| (n, one.1))
}
fn list_of(all: impl Iterator<Item = impl AsRef<str>>) -> Id {
    list::make(&all.map(|one| text::make(one.as_ref())).collect::<alloc::vec::Vec<_>>())
}

// The parts of a date.

extern "C" fn part<const N: usize>(object: Id, _: Sel) -> i64 {
    kept::<Parts>(object).all[N].get().unwrap_or(NOT_SAID)
}
extern "C" fn set_part<const N: usize>(object: Id, _: Sel, value: i64) {
    kept::<Parts>(object).all[N].set((value != NOT_SAID).then_some(value));
}
extern "C" fn set_value(object: Id, _: Sel, value: i64, which: usize) {
    if let Some((n, _)) = unit(which) {
        kept::<Parts>(object).all[n].set((value != NOT_SAID).then_some(value));
    }
}
extern "C" fn value_of(object: Id, _: Sel, which: usize) -> i64 {
    unit(which).and_then(|(n, _)| kept::<Parts>(object).all[n].get()).unwrap_or(NOT_SAID)
}
macro_rules! holds {
    ($($set:ident $get:ident $kind:ident $field:ident;)*) => {$(
        extern "C" fn $set(object: Id, _: Sel, new: Id) {
            kept::<$kind>(object).$field.set(new);
        }
        extern "C" fn $get(object: Id, _: Sel) -> Id {
            kept::<$kind>(object).$field.get()
        }
    )*};
}
holds! {
    set_parts_calendar parts_calendar Parts calendar;
    set_parts_zone parts_zone Parts zone;
}
extern "C" fn leap(object: Id, _: Sel) -> bool {
    kept::<Parts>(object).leap.get()
}
extern "C" fn set_leap(object: Id, _: Sel, is: bool) {
    kept::<Parts>(object).leap.set(is);
}
extern "C" fn parts_copy(object: Id, _: Sel, _: usize) -> Id {
    let new = objc::new("NSDateComponents");
    let (from, to) = (kept::<Parts>(object), kept::<Parts>(new));
    from.all.iter().zip(&to.all).for_each(|(a, b)| b.set(a.get()));
    to.calendar.set(from.calendar.get());
    to.zone.set(from.zone.get());
    to.leap.set(from.leap.get());
    new
}
extern "C" fn parts_equal(object: Id, _: Sel, other: Id) -> bool {
    objc::is_kind(other, class("NSDateComponents")) && {
        let (a, b) = (kept::<Parts>(object), kept::<Parts>(other));
        a.all == b.all && a.leap == b.leap && super::alike(a.zone.get(), b.zone.get()) && super::alike(a.calendar.get(), b.calendar.get())
    }
}
extern "C" fn parts_hash(object: Id, _: Sel) -> usize {
    kept::<Parts>(object).all.iter().fold(0, |all, one| all.wrapping_mul(31).wrapping_add(one.get().unwrap_or(-1) as usize))
}
extern "C" fn parts_date(object: Id, name: Sel) -> Id {
    let calendar = kept::<Parts>(object).calendar.get();
    if calendar.is_null() { calendar } else { date_of(calendar, name, object) }
}
/// Whether there is such a day.
extern "C" fn parts_valid(object: Id, name: Sel) -> bool {
    let it = kept::<Parts>(object);
    let date = parts_date(object, name);
    if date.is_null() {
        return false;
    }
    let rules = rules_with(it.calendar.get(), it.zone.get());
    it.all.iter().zip(UNITS).all(|(part, (_, unit))| part.get().is_none_or(|part| unit == Unit::Nano || part == rules.part(seconds(date) + FROM, unit)))
}

// The calendar.

extern "C" fn calendar_new(_: Id, _: Sel) -> Id {
    objc::autorelease(objc::new("NSCalendar"))
}
/// Whether there is one of the name: the others count days in other ways.
fn known(name: &str) -> Option<Rules> {
    match name {
        "gregorian" => Some(Rules::default()),
        "iso8601" => Some(Rules { first: 2, least: 4, ..Rules::default() }),
        _ => None,
    }
}
extern "C" fn calendar_init(object: Id, _: Sel, name: Id) -> Id {
    let name = text::shown(name);
    let Some(rules) = known(&name) else {
        objc::release(object);
        return null_mut();
    };
    let it = kept::<Calendar>(object);
    it.rules.set(rules);
    *it.name.borrow_mut() = name;
    object
}
extern "C" fn calendar_named(_: Id, name: Sel, which: Id) -> Id {
    objc::autorelease(calendar_init(objc::new("NSCalendar"), name, which))
}
extern "C" fn calendar_copy(object: Id, _: Sel, _: usize) -> Id {
    let new = objc::new("NSCalendar");
    let (from, to) = (kept::<Calendar>(object), kept::<Calendar>(new));
    *to.name.borrow_mut() = from.name.borrow().clone();
    to.rules.set(from.rules.get());
    to.zone.set(from.zone.get());
    to.locale.set(from.locale.get());
    new
}
extern "C" fn calendar_equal(object: Id, _: Sel, other: Id) -> bool {
    objc::is_kind(other, class("NSCalendar")) && {
        let (a, b) = (kept::<Calendar>(object), kept::<Calendar>(other));
        *a.name.borrow() == *b.name.borrow() && a.rules.get() == b.rules.get()
    }
}
extern "C" fn calendar_hash(object: Id, _: Sel) -> usize {
    kept::<Calendar>(object).name.borrow().len()
}
extern "C" fn identifier(object: Id, _: Sel) -> Id {
    text::make(&kept::<Calendar>(object).name.borrow())
}
extern "C" fn calendar_zone(object: Id, name: Sel) -> Id {
    let zone_of = kept::<Calendar>(object).zone.get();
    if zone_of.is_null() { zone(object, name) } else { zone_of }
}
extern "C" fn set_calendar_zone(object: Id, _: Sel, new: Id) {
    let it = kept::<Calendar>(object);
    it.rules.set(Rules { ahead: ahead_of(new), ..it.rules.get() });
    it.zone.set(new);
}
extern "C" fn calendar_locale(object: Id, name: Sel) -> Id {
    let own = kept::<Calendar>(object).locale.get();
    if own.is_null() { locale(object, name) } else { own }
}
extern "C" fn set_calendar_locale(object: Id, _: Sel, new: Id) {
    kept::<Calendar>(object).locale.set(new);
}
macro_rules! rules {
    ($($get:ident $set:ident $field:ident;)*) => {$(
        extern "C" fn $get(object: Id, _: Sel) -> i64 {
            kept::<Calendar>(object).rules.get().$field
        }
        extern "C" fn $set(object: Id, _: Sel, new: i64) {
            let it = kept::<Calendar>(object);
            it.rules.set(Rules { $field: new.clamp(1, 7), ..it.rules.get() });
        }
    )*};
}
rules! { first_day set_first_day first; least_days set_least_days least; }
fn rules(calendar: Id) -> Rules {
    if calendar.is_null() { Rules::default() } else { kept::<Calendar>(calendar).rules.get() }
}
fn rules_with(calendar: Id, zone: Id) -> Rules {
    let rules = rules(calendar);
    if zone.is_null() { rules } else { Rules { ahead: ahead_of(zone), ..rules } }
}
fn time(date: Id) -> f64 {
    seconds(date) + FROM
}
fn date_at(time: f64) -> Id {
    dates::make(time - FROM)
}
/// A later or earlier date, with the part of its second as it was, to the last bit.
fn moved(date: Id, by: impl FnOnce(f64) -> f64) -> Id {
    let whole = libm::floor(seconds(date));
    dates::make(by(whole + FROM) - FROM + (seconds(date) - whole))
}
fn parts_from(rules: Rules, which: usize, date: Id) -> Id {
    let new = objc::new("NSDateComponents");
    let it = kept::<Parts>(new);
    for (place, (bit, unit)) in it.all.iter().zip(UNITS) {
        place.set((which >> bit & 1 != 0).then(|| rules.part(time(date), unit)));
    }
    objc::autorelease(new)
}
extern "C" fn parts_of(object: Id, name: Sel, which: usize, date: Id) -> Id {
    let new = parts_from(rules(object), which, date);
    if which >> 20 & 1 != 0 {
        kept::<Parts>(new).calendar.set(object);
    }
    if which >> 21 & 1 != 0 {
        kept::<Parts>(new).zone.set(calendar_zone(object, name));
    }
    new
}
extern "C" fn parts_in(object: Id, _: Sel, zone: Id, date: Id) -> Id {
    let new = parts_from(rules_with(object, zone), usize::MAX, date);
    kept::<Parts>(new).calendar.set(object);
    kept::<Parts>(new).zone.set(zone);
    new
}
extern "C" fn one_part(object: Id, _: Sel, which: usize, date: Id) -> i64 {
    unit(which).map_or(NOT_SAID, |(_, unit)| rules(object).part(time(date), unit))
}
extern "C" fn date_of(object: Id, _: Sel, parts: Id) -> Id {
    if parts.is_null() {
        return parts;
    }
    let it = kept::<Parts>(parts);
    let rules = rules_with(object, it.zone.get());
    let said = |unit: Unit| UNITS.iter().position(|one| one.1 == unit).and_then(|n| it.all[n].get());
    let or = |unit: Unit, otherwise: i64| said(unit).unwrap_or(otherwise);
    let mut m = Moment { year: or(Unit::Year, 1), month: or(Unit::Month, 1), day: or(Unit::Day, 1), hour: or(Unit::Hour, 0), minute: or(Unit::Minute, 0), second: or(Unit::Second, 0), nano: or(Unit::Nano, 0) };
    if said(Unit::Era) == Some(0) {
        m.year = 1i64.saturating_sub(m.year);
    }
    let day = if said(Unit::Day).is_some() {
        None
    } else if let (Some(week), None) = (said(Unit::WeekOfYear), said(Unit::Month)) {
        Some(rules.of_week(or(Unit::WeekYear, m.year), few(week), or(Unit::Weekday, rules.first)))
    } else if let (Some(which), Some(weekday)) = (said(Unit::WeekdayOrdinal), said(Unit::Weekday)) {
        Some(rules.of_ordinal(m.year, few(m.month), weekday, few(which)))
    } else {
        None
    };
    if let Some(day) = day {
        (m.year, m.month, m.day) = day;
    }
    date_at(rules.join(&m))
}
fn few(count: i64) -> i64 {
    count.clamp(-10_000_000, 10_000_000)
}
extern "C" fn date_with(object: Id, _: Sel, era: i64, year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64, nano: i64) -> Id {
    date_at(rules(object).join(&Moment { year: if era == 0 { 1i64.saturating_sub(year) } else { year }, month, day, hour, minute, second, nano }))
}
extern "C" fn add_parts(object: Id, _: Sel, parts: Id, date: Id, _: usize) -> Id {
    if date.is_null() {
        return date;
    }
    let (rules, it) = (rules(object), kept::<Parts>(parts));
    let mut all: alloc::vec::Vec<_> = it.all.iter().zip(UNITS).filter_map(|(part, (_, unit))| Some((unit, part.get()?))).collect();
    all.sort();
    moved(date, |date| all.into_iter().fold(date, |at, (unit, count)| rules.add(at, unit, count)))
}
extern "C" fn add(object: Id, _: Sel, which: usize, count: i64, date: Id, _: usize) -> Id {
    match unit(which) {
        Some((_, unit)) if !date.is_null() => moved(date, |date| rules(object).add(date, unit, count)),
        _ => null_mut(),
    }
}
extern "C" fn between(object: Id, _: Sel, which: usize, from: Id, to: Id, _: usize) -> Id {
    let new = objc::autorelease(objc::new("NSDateComponents"));
    let units: alloc::vec::Vec<Unit> = UNITS.iter().filter(|one| which >> one.0 & 1 != 0).map(|one| one.1).collect();
    for (unit, count) in rules(object).between(time(from), time(to), &units) {
        if let Some(n) = UNITS.iter().position(|one| one.1 == unit) {
            kept::<Parts>(new).all[n].set(Some(count));
        }
    }
    new
}
extern "C" fn between_parts(object: Id, name: Sel, which: usize, from: Id, to: Id, how: usize) -> Id {
    between(object, name, which, date_of(object, name, from), date_of(object, name, to), how)
}
extern "C" fn range(object: Id, _: Sel, which: usize, of: usize, date: Id) -> Range {
    let found = unit(which).zip(unit(of)).and_then(|(a, b)| rules(object).range(time(date), a.1, b.1));
    found.map_or(Range { at: NOT_FOUND, count: NOT_FOUND }, |(from, count)| Range { at: from as usize, count: count as usize })
}
/// How many there are at least and at most, wherever.
fn limits(which: usize) -> [(usize, usize); 2] {
    match unit(which).map(|one| one.1) {
        Some(Unit::Era) => [(0, 2); 2],
        Some(Unit::Year | Unit::WeekYear) => [(1, 140_742); 2],
        Some(Unit::Month) => [(1, 12); 2],
        Some(Unit::Quarter) => [(1, 4); 2],
        Some(Unit::Day) => [(1, 28), (1, 31)],
        Some(Unit::Weekday) => [(1, 7); 2],
        Some(Unit::WeekdayOrdinal) => [(1, 4), (1, 5)],
        Some(Unit::WeekOfMonth) => [(1, 4), (1, 6)],
        Some(Unit::WeekOfYear) => [(1, 52), (1, 53)],
        Some(Unit::Hour) => [(0, 24); 2],
        Some(Unit::Minute | Unit::Second) => [(0, 60); 2],
        Some(Unit::Nano) => [(0, 1_000_000_000); 2],
        None => [(NOT_FOUND, NOT_FOUND); 2],
    }
}
extern "C" fn range_least(_: Id, _: Sel, which: usize) -> Range {
    let (at, count) = limits(which)[0];
    Range { at, count }
}
extern "C" fn range_most(_: Id, _: Sel, which: usize) -> Range {
    let (at, count) = limits(which)[1];
    Range { at, count }
}
extern "C" fn place(object: Id, _: Sel, which: usize, of: usize, date: Id) -> usize {
    unit(which).zip(unit(of)).and_then(|(a, b)| rules(object).place(time(date), a.1, b.1)).map_or(NOT_FOUND, |n| n as usize)
}
extern "C" fn begin(object: Id, _: Sel, which: usize, from: *mut Id, long: *mut f64, date: Id) -> bool {
    let Some((_, unit)) = unit(which).filter(|_| !date.is_null()) else { return false };
    let rules = rules(object);
    let at = rules.start(time(date), unit);
    maybe(from, date_at(at));
    if !long.is_null() {
        put(long, rules.add(at, unit, 1) - at);
    }
    true
}
extern "C" fn day_begin(object: Id, _: Sel, date: Id) -> Id {
    date_at(rules(object).start(time(date), Unit::Day))
}
extern "C" fn is_near<const BY: i64>(object: Id, _: Sel, date: Id) -> bool {
    let rules = rules(object);
    rules.start(time(date), Unit::Day) == rules.start(rules.add(dates::right_now() + FROM, Unit::Day, BY), Unit::Day)
}
extern "C" fn is_weekend(object: Id, _: Sel, date: Id) -> bool {
    matches!(rules(object).part(time(date), Unit::Weekday), 1 | 7)
}
extern "C" fn is_same_day(object: Id, _: Sel, a: Id, b: Id) -> bool {
    order(object, a, b, 1 << 4) == 0
}
extern "C" fn is_same(object: Id, _: Sel, a: Id, b: Id, which: usize) -> bool {
    order(object, a, b, which) == 0
}
extern "C" fn compare(object: Id, _: Sel, a: Id, b: Id, which: usize) -> isize {
    order(object, a, b, which)
}
fn order(calendar: Id, a: Id, b: Id, which: usize) -> isize {
    let begin = |date: Id| unit(which).map_or(time(date), |(_, unit)| rules(calendar).start(time(date), unit));
    begin(a).total_cmp(&begin(b)) as isize
}
extern "C" fn matches(object: Id, _: Sel, date: Id, parts: Id) -> bool {
    let rules = rules(object);
    kept::<Parts>(parts).all.iter().zip(UNITS).all(|(part, (_, unit))| part.get().is_none_or(|part| part == rules.part(time(date), unit)))
}
extern "C" fn at_time(object: Id, _: Sel, hour: i64, minute: i64, second: i64, date: Id, _: usize) -> Id {
    let rules = rules(object);
    if !(0..24).contains(&hour) || !(0..60).contains(&minute) || !(0..60).contains(&second) {
        return null_mut();
    }
    date_at(rules.join(&Moment { hour, minute, second, nano: 0, ..rules.split(time(date)) }))
}
extern "C" fn months<const N: usize>(_: Id, _: Sel) -> Id {
    list_of(calendar::MONTHS.iter().map(|name| if N == 4 { name } else { &name[..N] }))
}
extern "C" fn days<const N: usize>(_: Id, _: Sel) -> Id {
    list_of(calendar::DAYS.iter().map(|name| if N == 4 { name } else { &name[..N] }))
}
extern "C" fn morning(_: Id, _: Sel) -> Id {
    text::make("AM")
}
extern "C" fn evening(_: Id, _: Sel) -> Id {
    text::make("PM")
}
extern "C" fn eras(_: Id, _: Sel) -> Id {
    list_of(["BC", "AD"].iter())
}

// Zones.

/// WolfOS counts its hours as Greenwich does.
extern "C" fn zone(_: Id, _: Sel) -> Id {
    one_for_all!("NSTimeZone")
}
fn ahead_of(zone: Id) -> i64 {
    if zone.is_null() { 0 } else { kept::<Zone>(zone).0.get() }
}
extern "C" fn ahead(object: Id, _: Sel, _: Id) -> i64 {
    ahead_of(object)
}
extern "C" fn zone_ahead(_: Id, _: Sel, ahead: i64) -> Id {
    // No more than eighteen hours, in whole minutes.
    if ahead.abs() > 18 * 3600 {
        return null_mut();
    }
    let new = objc::new("NSTimeZone");
    kept::<Zone>(new).0.set(ahead / 60 * 60);
    objc::autorelease(new)
}
fn ahead_named(name: Id) -> Option<i64> {
    let name = text::shown(name);
    if matches!(&*name, "Etc/UTC" | "Etc/GMT" | "Universal") {
        return Some(0);
    }
    calendar::read_zone(&name).filter(|(_, rest)| rest.is_empty()).map(|all| all.0)
}
extern "C" fn zone_named(object: Id, name: Sel, which: Id) -> Id {
    ahead_named(which).map_or(null_mut(), |ahead| zone_ahead(object, name, ahead))
}
extern "C" fn zone_init(object: Id, _: Sel, which: Id) -> Id {
    let Some(ahead) = ahead_named(which) else {
        objc::release(object);
        return null_mut();
    };
    kept::<Zone>(object).0.set(ahead);
    object
}
extern "C" fn zone_equal(object: Id, _: Sel, other: Id) -> bool {
    objc::is_kind(other, class("NSTimeZone")) && ahead_of(object) == ahead_of(other)
}
extern "C" fn zone_name(object: Id, _: Sel, _: Id) -> Id {
    text::make(&match ahead_of(object) {
        0 => "UTC".to_string(),
        ahead => calendar::zone_name(ahead),
    })
}
extern "C" fn zones(_: Id, _: Sel) -> Id {
    list_of(["UTC", "GMT"].iter())
}

// How a people writes. The words are English whatever a program asks for.

extern "C" fn locale(_: Id, _: Sel) -> Id {
    one_for_all!("NSLocale")
}
extern "C" fn locale_init(object: Id, _: Sel, name: Id) -> Id {
    kept::<Locale>(object).0.set_copy(name);
    object
}
extern "C" fn locale_named(_: Id, name: Sel, which: Id) -> Id {
    objc::autorelease(locale_init(objc::new("NSLocale"), name, which))
}
extern "C" fn canonical(_: Id, _: Sel, name: Id) -> Id {
    name
}
fn locale_name(object: Id) -> String {
    let name = kept::<Locale>(object).0.get();
    if name.is_null() { "en_US_POSIX".into() } else { text::shown(name) }
}
extern "C" fn language(object: Id, _: Sel) -> Id {
    text::make(&locale_name(object))
}
extern "C" fn language_short(object: Id, _: Sel) -> Id {
    text::make(locale_name(object).split(['_', '-']).next().unwrap_or_default())
}
extern "C" fn country(object: Id, _: Sel) -> Id {
    // Two letters after the language; a script before it has four.
    locale_name(object).split(['_', '-', '@']).skip(1).find(|part| part.len() == 2).map_or(null_mut(), text::make)
}
extern "C" fn point(_: Id, _: Sel) -> Id {
    text::make(".")
}
extern "C" fn comma(_: Id, _: Sel) -> Id {
    text::make(",")
}
extern "C" fn gregorian(_: Id, _: Sel) -> Id {
    text::make("gregorian")
}
extern "C" fn metric(object: Id, name: Sel) -> bool {
    !matches!(&*text::shown(country(object, name)), "US" | "LR" | "MM")
}
extern "C" fn locale_equal(object: Id, _: Sel, other: Id) -> bool {
    objc::is_kind(other, class("NSLocale")) && locale_name(object) == locale_name(other)
}
extern "C" fn locale_hash(object: Id, _: Sel) -> usize {
    locale_name(object).len()
}
extern "C" fn locale_value(object: Id, name: Sel, key: Id) -> Id {
    match text::shown(key).trim_start_matches("kCF").trim_start_matches("NS") {
        "LocaleIdentifier" | "LocaleIdentifierKey" => language(object, name),
        "LocaleLanguageCode" | "LocaleLanguageCodeKey" => language_short(object, name),
        "LocaleCountryCode" | "LocaleCountryCodeKey" => country(object, name),
        "LocaleDecimalSeparator" | "LocaleDecimalSeparatorKey" => point(object, name),
        "LocaleGroupingSeparator" | "LocaleGroupingSeparatorKey" => comma(object, name),
        "LocaleCalendarIdentifier" | "LocaleCalendarIdentifierKey" => gregorian(object, name),
        "LocaleCalendar" | "LocaleCalendarKey" => calendar_new(object, name),
        "LocaleUsesMetricSystem" | "LocaleUsesMetricSystemKey" => number::truth(metric(object, name)),
        "LocaleMeasurementSystem" | "LocaleMeasurementSystemKey" => text::make(if metric(object, name) { "Metric" } else { "U.S." }),
        _ => null_mut(),
    }
}
extern "C" fn languages(_: Id, _: Sel) -> Id {
    list_of(["en"].iter())
}

// From one time to another.

fn span(object: Id) -> (f64, f64) {
    let it = kept::<Span>(object);
    (it.0.get(), it.0.get() + it.1.get())
}
extern "C" fn span_long(object: Id, _: Sel, from: Id, long: f64) -> Id {
    if long < 0. {
        raise("NSInvalidArgumentException", "*** -[NSDateInterval initWithStartDate:duration:]: duration is less than zero");
    }
    kept::<Span>(object).0.set(seconds(from));
    kept::<Span>(object).1.set(long);
    object
}
extern "C" fn span_to(object: Id, name: Sel, from: Id, to: Id) -> Id {
    span_long(object, name, from, seconds(to) - seconds(from))
}
extern "C" fn span_from(object: Id, _: Sel) -> Id {
    dates::make(span(object).0)
}
extern "C" fn span_end(object: Id, _: Sel) -> Id {
    dates::make(span(object).1)
}
extern "C" fn span_time(object: Id, _: Sel) -> f64 {
    kept::<Span>(object).1.get()
}
extern "C" fn span_has(object: Id, _: Sel, date: Id) -> bool {
    let (from, to) = span(object);
    (from..=to).contains(&seconds(date))
}
extern "C" fn span_meets(object: Id, _: Sel, other: Id) -> bool {
    let (a, b) = (span(object), span(other));
    a.0 <= b.1 && b.0 <= a.1
}
extern "C" fn span_common(object: Id, name: Sel, other: Id) -> Id {
    if other.is_null() || !span_meets(object, name, other) {
        return null_mut();
    }
    let (a, b) = (span(object), span(other));
    let (from, to) = (a.0.max(b.0), a.1.min(b.1));
    objc::autorelease(span_long(objc::new("NSDateInterval"), name, dates::make(from), to - from))
}
extern "C" fn span_equal(object: Id, _: Sel, other: Id) -> bool {
    objc::is_kind(other, class("NSDateInterval")) && span(object) == span(other)
}
extern "C" fn span_compare(object: Id, _: Sel, other: Id) -> isize {
    let (a, b) = (span(object), span(other));
    a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)) as isize
}
extern "C" fn span_hash(object: Id, _: Sel) -> usize {
    span(object).0 as i64 as usize
}

// Written and read.

macro_rules! form {
    ($($set:ident $get:ident $field:ident $kind:ty;)*) => {$(
        extern "C" fn $set(object: Id, _: Sel, new: $kind) {
            kept::<Form>(object).$field.set(new);
        }
        extern "C" fn $get(object: Id, _: Sel) -> $kind {
            kept::<Form>(object).$field.get()
        }
    )*};
}
form! {
    set_date date_style date usize; set_time time_style time usize; set_easy easy easy bool; set_how how how usize;
}
holds! { set_zone zone_said Form zone; set_calendar calendar_said Form calendar; set_locale locale_said Form locale; }
extern "C" fn form_zone(object: Id, name: Sel) -> Id {
    let own = zone_said(object, name);
    if own.is_null() { zone(object, name) } else { own }
}
extern "C" fn form_calendar(object: Id, name: Sel) -> Id {
    let own = calendar_said(object, name);
    if own.is_null() { calendar_new(object, name) } else { own }
}
extern "C" fn form_locale(object: Id, name: Sel) -> Id {
    let own = locale_said(object, name);
    if own.is_null() { locale(object, name) } else { own }
}
extern "C" fn set_pattern(object: Id, _: Sel, pattern: Id) {
    kept::<Form>(object).pattern.set_copy(pattern);
}
fn styled(day: usize, hour: usize) -> String {
    let day = ["", "M/d/yy", "MMM d, y", "MMMM d, y", "EEEE, MMMM d, y"][day.min(4)];
    let hour = ["", "h:mm a", "h:mm:ss a", "h:mm:ss a z", "h:mm:ss a z"][hour.min(4)];
    let between = if day.is_empty() || hour.is_empty() { "" } else { ", " };
    format!("{day}{between}{hour}")
}
fn pattern_of(object: Id) -> String {
    let it = kept::<Form>(object);
    if it.pattern.get().is_null() { styled(it.date.get(), it.time.get()) } else { text::shown(it.pattern.get()) }
}
extern "C" fn pattern(object: Id, _: Sel) -> Id {
    text::make(&pattern_of(object))
}
/// What English writes for the parts that are asked for, in whatever order they are.
fn template(asked: &str) -> String {
    let has = |letters: &str| asked.chars().filter(|&letter| letters.contains(letter)).collect::<String>();
    let (weekday, month, day, year) = (has("Eec"), has("ML"), has("d"), has("yYu"));
    let mut date = String::new();
    let mut put = |between: &str, part: &str| {
        if !part.is_empty() {
            if !date.is_empty() {
                date += between;
            }
            date += part;
        }
    };
    let weekday = if weekday.len() > 3 { "EEEE" } else if weekday.is_empty() { "" } else { "EEE" };
    put("", weekday);
    if month.len() > 2 {
        put(", ", &month);
        put(if month.is_empty() { ", " } else { " " }, &day);
        put(if day.is_empty() { " " } else { ", " }, &year);
    } else {
        put(", ", &month);
        put(if month.is_empty() { ", " } else { "/" }, &day);
        put(if month.is_empty() && day.is_empty() { ", " } else { "/" }, &year);
    }
    let hour = match has("Hkh KjJ").chars().next() {
        Some('H' | 'k') => "HH",
        Some(_) => "h",
        None => "",
    };
    let mut time = String::from(hour);
    for part in ["mm", "ss"] {
        if asked.contains(&part[..1]) {
            time += if time.is_empty() { part } else { &[":mm", ":ss"][usize::from(part == "ss")][..] };
        }
    }
    if hour == "h" {
        time += " a";
    }
    let zone = has("zZvVOXx");
    if !zone.is_empty() {
        time += if time.is_empty() { "" } else { " " };
        time += &zone;
    }
    let between = if date.is_empty() || time.is_empty() { "" } else { ", " };
    format!("{date}{between}{time}")
}
extern "C" fn set_template(object: Id, _: Sel, asked: Id) {
    kept::<Form>(object).pattern.set(text::make(&template(&text::shown(asked))));
}
extern "C" fn of_template(_: Id, _: Sel, asked: Id, _: usize, _: Id) -> Id {
    text::make(&template(&text::shown(asked)))
}
fn form_rules(object: Id) -> Rules {
    let it = kept::<Form>(object);
    rules_with(it.calendar.get(), it.zone.get())
}
extern "C" fn write(object: Id, _: Sel, date: Id) -> Id {
    if date.is_null() || !objc::is_kind(date, class("NSDate")) {
        return null_mut();
    }
    text::make(&form_rules(object).write(time(date), &pattern_of(object)))
}
extern "C" fn write_as(_: Id, _: Sel, date: Id, day: usize, hour: usize) -> Id {
    text::make(&Rules::default().write(time(date), &styled(day, hour)))
}
extern "C" fn read(object: Id, _: Sel, from: Id) -> Id {
    if from.is_null() {
        return from;
    }
    let said = text::shown(from);
    let found = form_rules(object).read(&said, &pattern_of(object), easy(object, core::ptr::null()));
    found.filter(|(_, rest)| rest.is_empty()).map_or(null_mut(), |(time, _)| date_at(time))
}
extern "C" fn read_into(object: Id, name: Sel, to: *mut Id, from: Id, wrong: *mut Id) -> bool {
    let date = read(object, name, from);
    if date.is_null() {
        maybe(wrong, text::make("The value is not a date that is written so."));
        return false;
    }
    maybe(to, date);
    true
}

// As machines write it.

extern "C" fn plain_init(object: Id, _: Sel) -> Id {
    // A date, a time and a zone, with their signs between.
    kept::<Form>(object).how.set(1907);
    object
}
fn plain_pattern(how: usize) -> String {
    let has = |bit: usize| how & bit != 0;
    let mut date = String::new();
    for (bit, part) in [(1, if has(4) { "YYYY" } else { "yyyy" }), (2, "MM"), (4, "'W'ww"), (16, if has(2) { "dd" } else if has(4) { "ee" } else { "DDD" })] {
        if has(bit) {
            date += if date.is_empty() || !has(256) { "" } else { "-" };
            date += part;
        }
    }
    let mut time = String::new();
    if has(32) {
        time += if has(512) { "HH:mm:ss" } else { "HHmmss" };
        time += if has(2048) { ".SSS" } else { "" };
    }
    if has(64) {
        time += if has(1024) { "XXX" } else { "XX" };
    }
    let between = match (date.is_empty() || time.is_empty(), has(128)) {
        (true, _) => "",
        (_, true) => " ",
        _ => "'T'",
    };
    format!("{date}{between}{time}")
}
fn plain_rules(zone: Id) -> Rules {
    Rules { ahead: ahead_of(zone), first: 2, least: 4 }
}
extern "C" fn write_plain(object: Id, name: Sel, date: Id) -> Id {
    if date.is_null() { date } else { write_plain_as(object, name, date, zone_said(object, name), how(object, name)) }
}
extern "C" fn write_plain_as(_: Id, _: Sel, date: Id, zone: Id, how: usize) -> Id {
    text::make(&plain_rules(zone).write(time(date), &plain_pattern(how)))
}
extern "C" fn read_plain(object: Id, name: Sel, from: Id) -> Id {
    // Weeks are only written.
    let how = how(object, name);
    if from.is_null() || how & 4 != 0 {
        return null_mut();
    }
    let said = text::shown(from);
    let found = plain_rules(zone_said(object, name)).read(&said, &plain_pattern(how), false);
    found.filter(|(_, rest)| rest.is_empty()).map_or(null_mut(), |(time, _)| date_at(time))
}

// Core Foundation.

extern "C" fn cf_zone() -> Id {
    objc::retain(zone(null_mut(), core::ptr::null()))
}
extern "C" fn cf_zone_ahead(_: Id, ahead: f64) -> Id {
    objc::retain(zone_ahead(null_mut(), core::ptr::null(), ahead as i64))
}
pub extern "C" fn cf_zone_name(zone: Id) -> Id {
    send!(zone, "name")
}
extern "C" fn cf_locale() -> Id {
    objc::retain(locale(null_mut(), core::ptr::null()))
}
extern "C" fn cf_locale_value(object: Id, key: Id) -> Id {
    locale_value(object, core::ptr::null(), key)
}
extern "C" fn cf_locale_name(object: Id) -> Id {
    language(object, core::ptr::null())
}
/// There are no such names here, which it may say.
extern "C" fn cf_no_name(_: Id, _: Id, _: Id) -> Id {
    null_mut()
}

pub fn find_name(name: &str) -> Option<*const ()> {
    Some(match name {
        "_CFTimeZoneCopySystem" | "_CFTimeZoneCopyDefault" => cf_zone as *const (),
        "_CFTimeZoneCreateWithTimeIntervalFromGMT" => cf_zone_ahead as *const (),
        "_CFTimeZoneGetName" => cf_zone_name as *const (),
        "_CFLocaleCopyCurrent" => cf_locale as *const (),
        "_CFLocaleGetValue" => cf_locale_value as *const (),
        "_CFLocaleGetIdentifier" => cf_locale_name as *const (),
        "_CFLocaleCopyDisplayNameForPropertyValue" => cf_no_name as *const (),
        "_NSCalendarIdentifierGregorian" | "_NSGregorianCalendar" | "_kCFGregorianCalendar" => constant("gregorian"),
        "_NSCalendarIdentifierISO8601" => constant("iso8601"),
        // The others have names, though a program that asks for one gets none.
        "_NSCalendarIdentifierBuddhist" => constant("buddhist"),
        "_NSCalendarIdentifierChinese" => constant("chinese"),
        "_NSCalendarIdentifierCoptic" => constant("coptic"),
        "_NSCalendarIdentifierEthiopicAmeteAlem" => constant("ethiopic-amete-alem"),
        "_NSCalendarIdentifierEthiopicAmeteMihret" => constant("ethiopic"),
        "_NSCalendarIdentifierHebrew" => constant("hebrew"),
        "_NSCalendarIdentifierIndian" => constant("indian"),
        "_NSCalendarIdentifierIslamic" => constant("islamic"),
        "_NSCalendarIdentifierIslamicCivil" => constant("islamic-civil"),
        "_NSCalendarIdentifierIslamicTabular" => constant("islamic-tbla"),
        "_NSCalendarIdentifierIslamicUmmAlQura" => constant("islamic-umalqura"),
        "_NSCalendarIdentifierJapanese" => constant("japanese"),
        "_NSCalendarIdentifierPersian" => constant("persian"),
        "_NSCalendarIdentifierRepublicOfChina" => constant("roc"),
        _ if name.starts_with("_kCFLocale") => constant(&name[1..]),
        _ => return None,
    })
}
