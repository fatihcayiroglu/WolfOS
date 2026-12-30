//! `NSDate`, its parts, how it is written, and time zones, of which there is one
//! (`time`).

use alloc::{format, string::String, vec::Vec};
use core::{cell::Cell, ptr::null_mut};

use super::{Held, one_for_all, text};
use crate::{
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, send},
    time,
};
use wolfos_macho::date::{self, Tm};

/// Dates are counted in seconds from the begin of 2001.
pub const FROM: f64 = 978_307_200.;
#[derive(Default)]
struct Date(Cell<f64>);
keeps!(Date);
/// Year, month, day, hour, minute, second, nanosecond, weekday: none if not said.
#[derive(Default)]
struct Parts([Cell<Option<i64>>; 8]);
keeps!(Parts);
#[derive(Default)]
struct Form {
    /// 0 not at all, 1 short to 4 full.
    date: Cell<usize>,
    time: Cell<usize>,
    pattern: Held,
}
keeps!(Form);

pub const CLASSES: &[Own] = &[
    Own { name: "NSDate", parent: "NSObject", keeps: keeping::<Date>(), does: does! {
        "init" init; "initWithTimeIntervalSinceNow:" init_from_now; "initWithTimeIntervalSince1970:" init_1970; "initWithTimeIntervalSinceReferenceDate:" init_2001;
        "initWithTimeInterval:sinceDate:" init_from; "timeIntervalSinceNow" from_now; "timeIntervalSince1970" from_1970; "timeIntervalSinceReferenceDate" from_2001; "timeIntervalSinceDate:" from;
        "dateByAddingTimeInterval:" later; "compare:" compare; "isEqual:" is_equal; "isEqualToDate:" is_equal; "earlierDate:" earlier; "laterDate:" latest; "hash" hash;
        "copyWithZone:" super::copy_is_itself; "description" description;
    }, class_does: does! {
        "date" now; "now" now; "dateWithTimeIntervalSinceNow:" new_from_now; "dateWithTimeIntervalSince1970:" new_1970; "dateWithTimeIntervalSinceReferenceDate:" new_2001;
        "dateWithTimeInterval:sinceDate:" new_from; "distantFuture" future; "distantPast" past; "timeIntervalSinceReferenceDate" now_2001;
    } },
    Own { name: "NSDateComponents", parent: "NSObject", keeps: keeping::<Parts>(), does: does! {
        "year" part::<0>; "month" part::<1>; "day" part::<2>; "hour" part::<3>; "minute" part::<4>; "second" part::<5>; "nanosecond" part::<6>; "weekday" part::<7>;
        "setYear:" set_part::<0>; "setMonth:" set_part::<1>; "setDay:" set_part::<2>; "setHour:" set_part::<3>; "setMinute:" set_part::<4>; "setSecond:" set_part::<5>;
        "setNanosecond:" set_part::<6>; "setWeekday:" set_part::<7>;
    }, class_does: &[] },
    Own { name: "NSCalendar", parent: "NSObject", keeps: None, does: does! {
        "initWithCalendarIdentifier:" crate::block::same; "components:fromDate:" parts_of; "dateFromComponents:" date_of; "timeZone" zone; "setTimeZone:" ignored; "setLocale:" ignored;
        "calendarIdentifier" gregorian;
    }, class_does: does! { "currentCalendar" calendar; "autoupdatingCurrentCalendar" calendar; "calendarWithIdentifier:" calendar; } },
    Own { name: "NSTimeZone", parent: "NSObject", keeps: None, does: does! {
        "name" name; "abbreviation" name; "secondsFromGMT" zero; "secondsFromGMTForDate:" zero; "description" name;
    }, class_does: does! { "systemTimeZone" zone; "localTimeZone" zone; "defaultTimeZone" zone; } },
    Own { name: "NSLocale", parent: "NSObject", keeps: None, does: does! {
        "localeIdentifier" language; "initWithLocaleIdentifier:" crate::block::same; "objectForKey:" super::none; "languageCode" language_short;
    }, class_does: does! { "currentLocale" locale; "autoupdatingCurrentLocale" locale; "systemLocale" locale; "localeWithLocaleIdentifier:" locale; "preferredLanguages" languages; } },
    Own { name: "NSDateFormatter", parent: "NSFormatter", keeps: keeping::<Form>(), does: does! {
        "setDateStyle:" set_date; "setTimeStyle:" set_time; "setDateFormat:" set_pattern; "dateFormat" pattern; "setLocale:" ignored; "setTimeZone:" ignored; "setCalendar:" ignored;
        "stringFromDate:" write; "stringForObjectValue:" write;
    }, class_does: does! { "localizedStringFromDate:dateStyle:timeStyle:" write_as; } },
];

extern "C" fn ignored(_: Id, _: Sel, _: usize) {}
extern "C" fn zero(_: Id, _: Sel, _: usize) -> i64 {
    0
}
pub fn right_now() -> f64 {
    time::now(0) as f64 / 1e9 - FROM
}
pub fn make(seconds: f64) -> Id {
    let new = objc::create(objc::class("NSDate"), 0);
    kept::<Date>(new).0.set(seconds);
    objc::autorelease(new)
}
pub fn seconds(date: Id) -> f64 {
    if date.is_null() { 0. } else { kept::<Date>(date).0.get() }
}
fn set(date: Id, seconds: f64) -> Id {
    kept::<Date>(date).0.set(seconds);
    date
}
extern "C" fn init(date: Id, _: Sel) -> Id {
    set(date, right_now())
}
extern "C" fn init_from_now(date: Id, _: Sel, by: f64) -> Id {
    set(date, right_now() + by)
}
extern "C" fn init_1970(date: Id, _: Sel, by: f64) -> Id {
    set(date, by - FROM)
}
extern "C" fn init_2001(date: Id, _: Sel, by: f64) -> Id {
    set(date, by)
}
extern "C" fn init_from(date: Id, _: Sel, by: f64, other: Id) -> Id {
    set(date, seconds(other) + by)
}
extern "C" fn now(_: Id, _: Sel) -> Id {
    make(right_now())
}
extern "C" fn now_2001(_: Id, _: Sel) -> f64 {
    right_now()
}
extern "C" fn new_from_now(_: Id, _: Sel, by: f64) -> Id {
    make(right_now() + by)
}
extern "C" fn new_1970(_: Id, _: Sel, by: f64) -> Id {
    make(by - FROM)
}
extern "C" fn new_2001(_: Id, _: Sel, by: f64) -> Id {
    make(by)
}
extern "C" fn new_from(_: Id, _: Sel, by: f64, other: Id) -> Id {
    make(seconds(other) + by)
}
extern "C" fn future(_: Id, _: Sel) -> Id {
    make(63_113_904_000.)
}
extern "C" fn past(_: Id, _: Sel) -> Id {
    make(-63_114_076_800.)
}
extern "C" fn from_now(date: Id, _: Sel) -> f64 {
    seconds(date) - right_now()
}
extern "C" fn from_1970(date: Id, _: Sel) -> f64 {
    seconds(date) + FROM
}
extern "C" fn from_2001(date: Id, _: Sel) -> f64 {
    seconds(date)
}
extern "C" fn from(date: Id, _: Sel, other: Id) -> f64 {
    seconds(date) - seconds(other)
}
extern "C" fn later(date: Id, _: Sel, by: f64) -> Id {
    make(seconds(date) + by)
}
extern "C" fn compare(date: Id, _: Sel, other: Id) -> isize {
    seconds(date).total_cmp(&seconds(other)) as isize
}
extern "C" fn is_equal(date: Id, _: Sel, other: Id) -> bool {
    objc::is_kind(other, objc::class("NSDate")) && seconds(date) == seconds(other)
}
extern "C" fn earlier(date: Id, _: Sel, other: Id) -> Id {
    if seconds(other) < seconds(date) { other } else { date }
}
extern "C" fn latest(date: Id, _: Sel, other: Id) -> Id {
    if seconds(other) > seconds(date) { other } else { date }
}
extern "C" fn hash(date: Id, _: Sel) -> usize {
    seconds(date) as i64 as usize
}
/// The parts of a date.
pub fn split(date: f64) -> Tm {
    date::split(libm::floor(date + FROM) as i64).unwrap_or_default()
}
/// The date some parts make.
pub fn join(tm: &Tm) -> f64 {
    date::join(tm) as f64 - FROM
}
fn said(date: f64, form: &str) -> String {
    String::from_utf8_lossy(&date::write(form.as_bytes(), &split(date), "UTC")).into_owned()
}
extern "C" fn description(date: Id, _: Sel) -> Id {
    text::make(&said(seconds(date), "%Y-%m-%d %H:%M:%S +0000"))
}

// Parts of a date, by the only calendar there is.

/// What stands for a part that is not said.
const NOT_SAID: i64 = i64::MAX;
extern "C" fn part<const N: usize>(object: Id, _: Sel) -> i64 {
    kept::<Parts>(object).0[N].get().unwrap_or(NOT_SAID)
}
extern "C" fn set_part<const N: usize>(object: Id, _: Sel, value: i64) {
    kept::<Parts>(object).0[N].set((value != NOT_SAID).then_some(value));
}
extern "C" fn parts_of(_: Id, _: Sel, which: usize, date: Id) -> Id {
    let (tm, new) = (split(seconds(date)), objc::new("NSDateComponents"));
    let nano = (seconds(date) - libm::floor(seconds(date))) * 1e9;
    let all = [tm.year + 1900, tm.mon + 1, tm.mday, tm.hour, tm.min, tm.sec, nano as i32, tm.wday + 1];
    // The bits that ask for each.
    let bits = [2, 3, 4, 5, 6, 7, 15, 9];
    for ((place, value), bit) in kept::<Parts>(new).0.iter().zip(all).zip(bits) {
        place.set((which >> bit & 1 != 0).then_some(value.into()));
    }
    objc::autorelease(new)
}
extern "C" fn date_of(_: Id, _: Sel, parts: Id) -> Id {
    let part = |n: usize, otherwise: i64| kept::<Parts>(parts).0[n].get().unwrap_or(otherwise).clamp(i32::MIN.into(), i32::MAX.into()) as i32;
    let tm = Tm { year: part(0, 1).saturating_sub(1900), mon: part(1, 1).saturating_sub(1), mday: part(2, 1), hour: part(3, 0), min: part(4, 0), sec: part(5, 0), ..Tm::default() };
    make(join(&tm) + f64::from(part(6, 0)) / 1e9)
}
extern "C" fn calendar(_: Id, _: Sel) -> Id {
    one_for_all!("NSCalendar")
}
extern "C" fn gregorian(_: Id, _: Sel) -> Id {
    text::make("gregorian")
}
extern "C" fn zone(_: Id, _: Sel) -> Id {
    one_for_all!("NSTimeZone")
}
extern "C" fn name(_: Id, _: Sel) -> Id {
    text::make("UTC")
}
extern "C" fn locale(_: Id, _: Sel) -> Id {
    one_for_all!("NSLocale")
}
extern "C" fn language(_: Id, _: Sel) -> Id {
    text::make("en_US_POSIX")
}
extern "C" fn language_short(_: Id, _: Sel) -> Id {
    text::make("en")
}
extern "C" fn languages(_: Id, _: Sel) -> Id {
    super::list::make(&[text::make("en")])
}

// Written.

extern "C" fn set_date(object: Id, _: Sel, style: usize) {
    kept::<Form>(object).date.set(style);
}
extern "C" fn set_time(object: Id, _: Sel, style: usize) {
    kept::<Form>(object).time.set(style);
}
extern "C" fn set_pattern(object: Id, _: Sel, pattern: Id) {
    kept::<Form>(object).pattern.set_copy(pattern);
}
extern "C" fn pattern(object: Id, _: Sel) -> Id {
    kept::<Form>(object).pattern.get()
}
/// By a pattern of Unicode's: letters stand for parts, as many as wanted.
pub fn by_pattern(date: f64, pattern: &str) -> String {
    let tm = split(date);
    let (mut out, letters) = (String::new(), pattern.chars().collect::<Vec<_>>());
    let mut at = 0;
    while let Some(&letter) = letters.get(at) {
        let count = letters[at..].iter().take_while(|&&l| l == letter).count();
        at += count;
        if letter == '\'' {
            if count > 1 {
                out.push('\'');
                continue;
            }
            while let Some(&inside) = letters.get(at) {
                at += 1;
                if inside == '\'' {
                    break;
                }
                out.push(inside);
            }
            continue;
        }
        let hour = tm.hour % 12;
        let number = match letter {
            'y' if count == 2 => tm.year.rem_euclid(100),
            'y' | 'Y' => tm.year + 1900,
            'M' | 'L' if count < 3 => tm.mon + 1,
            'd' => tm.mday,
            'H' => tm.hour,
            'h' => if hour == 0 { 12 } else { hour },
            'm' => tm.min,
            's' => tm.sec,
            'S' => ((date - libm::floor(date)) * libm::pow(10., count as f64)) as i32,
            'D' => tm.yday + 1,
            _ => {
                let form = match (letter, count) {
                    ('M' | 'L', 3) => "%b",
                    ('M' | 'L', _) => "%B",
                    ('E' | 'e' | 'c', 1..=3) => "%a",
                    ('E' | 'e' | 'c', _) => "%A",
                    ('a', _) => "%p",
                    ('z' | 'v', _) => "UTC",
                    ('Z' | 'x' | 'X', _) => "+0000",
                    _ => {
                        out.extend(core::iter::repeat_n(letter, count));
                        continue;
                    }
                };
                out += &said(date, form);
                continue;
            }
        };
        out += &format!("{number:0count$}");
    }
    out
}
fn styled(date: f64, day: usize, hour: usize) -> String {
    let day = ["", "M/d/yy", "MMM d, y", "MMMM d, y", "EEEE, MMMM d, y"][day.min(4)];
    let hour = ["", "h:mm a", "h:mm:ss a", "h:mm:ss a z", "h:mm:ss a z"][hour.min(4)];
    let between = if day.is_empty() || hour.is_empty() { "" } else { ", " };
    by_pattern(date, &format!("{day}{between}{hour}"))
}
extern "C" fn write(object: Id, _: Sel, date: Id) -> Id {
    if date.is_null() {
        return null_mut();
    }
    let kept = kept::<Form>(object);
    let pattern = kept.pattern.get();
    text::make(&if pattern.is_null() { styled(seconds(date), kept.date.get(), kept.time.get()) } else { by_pattern(seconds(date), &text::shown(pattern)) })
}
extern "C" fn write_as(_: Id, _: Sel, date: Id, day: usize, hour: usize) -> Id {
    text::make(&styled(seconds(date), day, hour))
}

// Core Foundation.

extern "C" fn cf_zone() -> Id {
    objc::retain(zone(null_mut(), core::ptr::null()))
}
pub extern "C" fn zone_name(zone: Id) -> Id {
    send!(zone, "name")
}
extern "C" fn cf_now() -> f64 {
    right_now()
}
extern "C" fn cf_make(_: Id, seconds: f64) -> Id {
    objc::retain(make(seconds))
}
extern "C" fn cf_seconds(date: Id) -> f64 {
    seconds(date)
}

pub fn find_name(name: &str) -> Option<*const ()> {
    Some(match name {
        "_CFTimeZoneCopySystem" | "_CFTimeZoneCopyDefault" => cf_zone as *const (),
        "_CFAbsoluteTimeGetCurrent" => cf_now as *const (),
        "_CFDateCreate" => cf_make as *const (),
        "_CFDateGetAbsoluteTime" => cf_seconds as *const (),
        "_NSCalendarIdentifierGregorian" | "_NSGregorianCalendar" => super::constant("gregorian"),
        "_kCFAbsoluteTimeIntervalSince1970" => super::value(FROM),
        _ => return None,
    })
}
