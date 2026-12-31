//! `NSRegularExpression` and what it finds, `NSTextCheckingResult` (ADR-0584).

use alloc::{string::String, vec::Vec};
use core::{cell::{Cell, OnceCell, RefCell}, ptr::null_mut};

use wolfos_macho::pattern::{self, How, Pattern};

use super::{Held, NOT_FOUND, Range, put_error, text};
use crate::{
    block,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, send},
};

#[derive(Default)]
struct Expression {
    written: Held,
    how: Cell<usize>,
    pattern: OnceCell<Pattern>,
}
keeps!(Expression);
#[derive(Default)]
struct Found {
    ranges: RefCell<Vec<Range>>,
    by: Held,
}
keeps!(Found);

pub const CLASSES: &[Own] = &[
    Own { name: "NSRegularExpression", parent: "NSObject", keeps: keeping::<Expression>(), does: does! {
        "initWithPattern:options:error:" init; "pattern" written; "options" how; "numberOfCaptureGroups" groups; "enumerateMatchesInString:options:range:usingBlock:" each; "matchesInString:options:range:" all;
        "numberOfMatchesInString:options:range:" count; "firstMatchInString:options:range:" first_found; "rangeOfFirstMatchInString:options:range:" first_range;
        "stringByReplacingMatchesInString:options:range:withTemplate:" with_template; "replaceMatchesInString:options:range:withTemplate:" replace; "replacementStringForResult:inString:offset:template:" one_filled;
        "copyWithZone:" super::copy_is_itself; "isEqual:" is_equal; "hash" hash; "description" written;
    }, class_does: does! {
        "regularExpressionWithPattern:options:error:" new; "escapedPatternForString:" escaped; "escapedTemplateForString:" escaped_template;
    } },
    Own { name: "NSTextCheckingResult", parent: "NSObject", keeps: keeping::<Found>(), does: does! {
        "range" range; "rangeAtIndex:" range_at; "numberOfRanges" range_count; "rangeWithName:" range_named; "regularExpression" found_by; "resultType" kind; "resultByAdjustingRangesWithOffset:" moved; "copyWithZone:" super::copy_is_itself;
    }, class_does: does! { "regularExpressionCheckingResultWithRanges:count:regularExpression:" result_new; } },
];

const NOWHERE: Range = Range { at: NOT_FOUND, count: 0 };

fn how_of(how: usize) -> How {
    How { loosely: how & 1 != 0, spaced: how & 2 != 0, plain: how & 4 != 0, dot_all: how & 8 != 0, lines: how & 16 != 0 }
}
extern "C" fn init(object: Id, _: Sel, from: Id, how: usize, wrong: *mut Id) -> Id {
    let it = kept::<Expression>(object);
    let Some(pattern) = (!from.is_null()).then(|| text::shown(from)).and_then(|text| Pattern::new(&text, how_of(how))) else {
        put_error(wrong, "NSCocoaErrorDomain", 2048);
        objc::release(object);
        return null_mut();
    };
    it.written.set_copy(from);
    it.how.set(how);
    let _ = it.pattern.set(pattern);
    object
}
extern "C" fn new(class: Id, name: Sel, from: Id, how: usize, wrong: *mut Id) -> Id {
    let new = init(send!(class, "alloc"), name, from, how, wrong);
    if new.is_null() { new } else { objc::autorelease(new) }
}
extern "C" fn written(object: Id, _: Sel) -> Id {
    kept::<Expression>(object).written.get()
}
extern "C" fn how(object: Id, _: Sel) -> usize {
    kept::<Expression>(object).how.get()
}
extern "C" fn groups(object: Id, _: Sel) -> usize {
    kept::<Expression>(object).pattern.get().map_or(0, Pattern::groups)
}
extern "C" fn is_equal(object: Id, name: Sel, other: Id) -> bool {
    objc::is_kind(other, objc::class("NSRegularExpression")) && how(object, name) == how(other, name) && super::alike(written(object, name), written(other, name))
}
extern "C" fn hash(object: Id, name: Sel) -> usize {
    send!(written(object, name), "hash"; usize)
}

type Places = Vec<Option<core::ops::Range<usize>>>;
/// All there are, one after the other, until `what` says that it is enough. `ways` are the
/// options of looking: 4 only at the begin, 16 with the ends of the whole text.
fn go(pattern: &Pattern, units: &[u16], ways: usize, range: Range, mut what: impl FnMut(Places) -> bool) {
    let end = range.at + range.count;
    let mut from = range.at;
    while let Some(found) = pattern.find(units, range.at..end, from, ways & 16 == 0) {
        let Some(whole) = found[0].clone() else { return };
        if ways & 4 != 0 && whole.start != from || !what(found) {
            return;
        }
        from = whole.end;
        if whole.is_empty() {
            from += if units.get(from).is_some_and(|unit| (0xd800..0xdc00).contains(unit)) { 2 } else { 1 };
        }
    }
}
fn with(object: Id, name: Sel, whole: Id, ways: usize, range: Range, what: impl FnMut(Places) -> bool) {
    let units = text::checked(whole, name, range);
    if let Some(pattern) = kept::<Expression>(object).pattern.get() {
        go(pattern, &units, ways, range, what);
    }
}
fn result(ranges: Vec<Range>, by: Id) -> Id {
    let new = objc::create(objc::class("NSTextCheckingResult"), 0);
    let it = kept::<Found>(new);
    *it.ranges.borrow_mut() = ranges;
    it.by.set(by);
    objc::autorelease(new)
}
fn told(found: Places, by: Id) -> Id {
    result(found.into_iter().map(|one| one.map_or(NOWHERE, |one| Range { at: one.start, count: one.len() })).collect(), by)
}
extern "C" fn each(object: Id, name: Sel, whole: Id, ways: usize, range: Range, what: Id) {
    let mut stop = false;
    let stop = &raw mut stop;
    with(object, name, whole, ways, range, |found| {
        block::call_three(what, told(found, object) as usize, 0, stop as usize);
        !crate::raw::get(stop)
    });
}
extern "C" fn all(object: Id, name: Sel, whole: Id, ways: usize, range: Range) -> Id {
    let mut out = Vec::new();
    with(object, name, whole, ways, range, |found| {
        out.push(told(found, object));
        true
    });
    super::list::make(&out)
}
extern "C" fn count(object: Id, name: Sel, whole: Id, ways: usize, range: Range) -> usize {
    let mut count = 0;
    with(object, name, whole, ways, range, |_| {
        count += 1;
        true
    });
    count
}
extern "C" fn first_found(object: Id, name: Sel, whole: Id, ways: usize, range: Range) -> Id {
    let mut out = null_mut();
    with(object, name, whole, ways, range, |found| {
        out = told(found, object);
        false
    });
    out
}
extern "C" fn first_range(object: Id, name: Sel, whole: Id, ways: usize, range: Range) -> Range {
    let mut out = NOWHERE;
    with(object, name, whole, ways, range, |found| {
        out = found[0].clone().map_or(NOWHERE, |one| Range { at: one.start, count: one.len() });
        false
    });
    out
}
fn filled(pattern: &Pattern, units: &[u16], ways: usize, range: Range, template: &str) -> (Vec<u16>, usize) {
    let (mut out, mut at, mut count) = (Vec::new(), 0, 0);
    go(pattern, units, ways, range, |found| {
        if let Some(whole) = found[0].clone() {
            out.extend(&units[at..whole.start]);
            out.extend(pattern::fill(template, pattern, units, &found));
            at = whole.end;
            count += 1;
        }
        true
    });
    out.extend(&units[at..]);
    (out, count)
}
fn filled_in(object: Id, name: Sel, whole: Id, ways: usize, range: Range, template: Id) -> (Vec<u16>, usize) {
    let units = text::checked(whole, name, range);
    kept::<Expression>(object).pattern.get().map(|pattern| filled(pattern, &units, ways, range, &text::shown(template))).unwrap_or_default()
}
extern "C" fn with_template(object: Id, name: Sel, whole: Id, ways: usize, range: Range, template: Id) -> Id {
    text::from_units(filled_in(object, name, whole, ways, range, template).0)
}
extern "C" fn replace(object: Id, name: Sel, whole: Id, ways: usize, range: Range, template: Id) -> usize {
    let (new, count) = filled_in(object, name, whole, ways, range, template);
    if count != 0 {
        send!(whole, "setString:", text::from_units(new); ());
    }
    count
}
/// `offset` is how far the text has moved since it was found.
extern "C" fn one_filled(object: Id, _: Sel, one: Id, whole: Id, offset: isize, template: Id) -> Id {
    let units = text::units(whole);
    let found: Places = kept::<Found>(one).ranges.borrow().iter().map(|one| {
        let at = one.at.checked_add_signed(offset)?;
        (one.at != NOT_FOUND && at + one.count <= units.len()).then(|| at..at + one.count)
    }).collect();
    let pattern = kept::<Expression>(object).pattern.get();
    pattern.map_or(null_mut(), |pattern| text::from_units(pattern::fill(&text::shown(template), pattern, &units, &found)))
}
fn signed(from: Id, signs: &str) -> Id {
    let mut out = String::new();
    for ch in text::shown(from).chars() {
        if signs.contains(ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    text::make(&out)
}
extern "C" fn escaped(_: Id, _: Sel, from: Id) -> Id {
    signed(from, "\\*?+[(){}^$|./")
}
extern "C" fn escaped_template(_: Id, _: Sel, from: Id) -> Id {
    signed(from, "\\$")
}

/// For a text's own search with a pattern: 1 is small and big letters alike, 8 at the begin.
pub fn first(what: &str, units: &[u16], how: usize, range: Range) -> Option<Range> {
    let pattern = Pattern::new(what, how_of(how & 1))?;
    let mut out = None;
    go(&pattern, units, how >> 1 & 4, range, |found| {
        out = found[0].clone().map(|one| Range { at: one.start, count: one.len() });
        false
    });
    out
}
pub fn replaced(what: Id, how: usize, whole: Id, range: Range, by: Id) -> Option<(Vec<u16>, usize)> {
    let pattern = Pattern::new(&text::shown(what), how_of(how & 1))?;
    Some(filled(&pattern, &text::units(whole), how >> 1 & 4, range, &text::shown(by)))
}

// What was found.

extern "C" fn range(object: Id, _: Sel) -> Range {
    kept::<Found>(object).ranges.borrow().first().copied().unwrap_or(NOWHERE)
}
extern "C" fn range_at(object: Id, _: Sel, n: usize) -> Range {
    match kept::<Found>(object).ranges.borrow().get(n) {
        Some(&range) => range,
        None => super::raise("NSRangeException", "*** -[NSTextCheckingResult rangeAtIndex:]: index beyond bounds"),
    }
}
extern "C" fn range_count(object: Id, _: Sel) -> usize {
    kept::<Found>(object).ranges.borrow().len()
}
extern "C" fn range_named(object: Id, _: Sel, name: Id) -> Range {
    let it = kept::<Found>(object);
    let by = it.by.get();
    if by.is_null() {
        return NOWHERE;
    }
    let name = text::shown(name);
    let group = kept::<Expression>(by).pattern.get().and_then(|pattern| pattern.names.iter().find(|one| one.0 == name).map(|one| one.1));
    group.and_then(|n| it.ranges.borrow().get(n).copied()).unwrap_or(NOWHERE)
}
extern "C" fn found_by(object: Id, _: Sel) -> Id {
    kept::<Found>(object).by.get()
}
/// That it was found by a regular expression.
extern "C" fn kind(_: Id, _: Sel) -> u64 {
    1 << 10
}
extern "C" fn moved(object: Id, _: Sel, by: isize) -> Id {
    let it = kept::<Found>(object);
    result(it.ranges.borrow().iter().map(|one| if one.at == NOT_FOUND { *one } else { Range { at: one.at.wrapping_add_signed(by), count: one.count } }).collect(), it.by.get())
}
extern "C" fn result_new(_: Id, _: Sel, ranges: *const Range, count: usize, by: Id) -> Id {
    result((0..count).map(|n| crate::raw::get(ranges.wrapping_add(n))).collect(), by)
}
