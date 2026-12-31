//! `NSDate`: a time, in seconds.

use alloc::string::String;
use core::cell::Cell;

use super::text;
use crate::{
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept},
    time,
};
use wolfos_macho::date::{self, Tm};

/// Dates are counted in seconds from the begin of 2001.
pub const FROM: f64 = 978_307_200.;
#[derive(Default)]
struct Date(Cell<f64>);
keeps!(Date);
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
];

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
fn said(date: f64, form: &str) -> String {
    String::from_utf8_lossy(&date::write(form.as_bytes(), &split(date), "UTC")).into_owned()
}
extern "C" fn description(date: Id, _: Sel) -> Id {
    text::make(&said(seconds(date), "%Y-%m-%d %H:%M:%S +0000"))
}

// Core Foundation.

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
        "_CFAbsoluteTimeGetCurrent" => cf_now as *const (),
        "_CFDateCreate" => cf_make as *const (),
        "_CFDateGetAbsoluteTime" => cf_seconds as *const (),
        "_kCFAbsoluteTimeIntervalSince1970" => super::value(FROM),
        _ => return None,
    })
}
