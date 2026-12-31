//! `NSAttributedString`: a text whose parts have looks, and `CFAttributedString`.

use alloc::vec::Vec;
use core::{cell::RefCell, ptr::null_mut};

use super::{Range, alike, table, text};
use crate::{
    block,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
    raw::maybe,
};

/// The text, and for each part how long it is and a dictionary of its looks.
#[derive(Default)]
struct Styled {
    text: RefCell<Vec<u16>>,
    parts: RefCell<Vec<(usize, Id)>>,
}
keeps!(Styled);
impl Drop for Styled {
    fn drop(&mut self) {
        for (_, looks) in self.parts.take() {
            objc::release(looks);
        }
    }
}

pub const CLASSES: &[Own] = &[
    Own { name: "NSAttributedString", parent: "NSObject", keeps: keeping::<Styled>(), does: does! {
        "initWithString:" init; "initWithString:attributes:" init_with; "initWithAttributedString:" init_same; "string" string; "length" length;
        "attributesAtIndex:effectiveRange:" looks; "attribute:atIndex:effectiveRange:" look; "attributesAtIndex:longestEffectiveRange:inRange:" looks_in;
        "attribute:atIndex:longestEffectiveRange:inRange:" look_in; "attributedSubstringFromRange:" within; "isEqual:" is_equal; "isEqualToAttributedString:" is_equal; "hash" length;
        "copyWithZone:" copy; "mutableCopyWithZone:" mutable_copy; "description" string; "enumerateAttributesInRange:options:usingBlock:" each; "enumerateAttribute:inRange:options:usingBlock:" each_of;
    }, class_does: &[] },
    Own { name: "NSMutableAttributedString", parent: "NSAttributedString", keeps: None, does: does! {
        "replaceCharactersInRange:withString:" replace; "setAttributes:range:" set_looks; "addAttribute:value:range:" add_look; "addAttributes:range:" add_looks; "removeAttribute:range:" remove_look;
        "replaceCharactersInRange:withAttributedString:" replace_styled; "insertAttributedString:atIndex:" insert; "appendAttributedString:" append; "deleteCharactersInRange:" delete;
        "setAttributedString:" set; "beginEditing" block::nothing; "endEditing" block::nothing; "mutableString" string;
    }, class_does: &[] },
];

fn empty() -> Id {
    table::make(&[])
}
fn set_parts(object: Id, units: Vec<u16>, parts: Vec<(usize, Id)>) {
    let kept = kept::<Styled>(object);
    // Those next to each other that look the same are one.
    let mut own: Vec<(usize, Id)> = Vec::new();
    for (count, looks) in parts {
        if count == 0 {
            continue;
        }
        match own.last_mut() {
            Some(last) if alike(last.1, looks) => last.0 += count,
            _ => own.push((count, objc::retain(looks))),
        }
    }
    *kept.text.borrow_mut() = units;
    let old = kept.parts.replace(own);
    for (_, looks) in old {
        objc::release(looks);
    }
}
/// A storage's views want to know: its looks are others (1), or its letters (2).
fn tell(object: Id, what: usize, range: Range, longer: isize) {
    if objc::is_kind(object, objc::class("NSTextStorage")) {
        send!(object, "edited:range:changeInLength:", what, range, longer; ());
    }
}
/// Whether this is the program's own kind, which keeps its letters and looks itself.
fn is_own(object: Id) -> bool {
    objc::answers_itself(object, sel!("string"), string as *const ())
}
fn all(object: Id) -> (Vec<u16>, Vec<(usize, Id)>) {
    if object.is_null() {
        return (Vec::new(), Vec::new());
    }
    if is_own(object) {
        let units = text::units(send!(object, "string"));
        let (mut parts, mut at) = (Vec::new(), 0);
        while at < units.len() {
            let mut here = Range::default();
            let looks = send!(object, "attributesAtIndex:effectiveRange:", at, &raw mut here);
            let end = here.end().clamp(at + 1, units.len());
            parts.push((end - at, looks));
            at = end;
        }
        return (units, parts);
    }
    let kept = kept::<Styled>(object);
    (kept.text.borrow().clone(), kept.parts.borrow().clone())
}
/// A text in parts, each with its looks.
pub fn parts(object: Id) -> (Vec<u16>, Vec<(usize, Id)>) {
    all(object)
}
pub fn units(object: Id) -> Vec<u16> {
    all(object).0
}
/// Which of the parts of a whole lie in a range.
fn cut(parts: &[(usize, Id)], range: Range) -> Vec<(usize, Id)> {
    let mut from = 0;
    parts.iter().filter_map(|&(count, looks)| {
        let here = (from.max(range.at), (from + count).min(range.end()));
        from += count;
        (here.0 < here.1).then(|| (here.1 - here.0, looks))
    }).collect()
}
fn check(object: Id, name: Sel, range: Range) {
    let count = length(object, name);
    if range.end() > count {
        super::out_of_bounds(object, name, range.end(), count);
    }
}
/// Change what the parts in a range look like.
fn change(object: Id, name: Sel, range: Range, new: impl Fn(Id) -> Id) {
    check(object, name, range);
    let (units, parts) = all(object);
    if is_own(object) && name != sel!("setAttributes:range:") {
        let mut at = range.at;
        for (count, looks) in cut(&parts, range) {
            send!(object, "setAttributes:range:", new(looks), Range { at, count }; ());
            at += count;
        }
        return;
    }
    let mut out = cut(&parts, Range { at: 0, count: range.at });
    out.extend(cut(&parts, range).into_iter().map(|(count, looks)| (count, new(looks))));
    out.extend(cut(&parts, Range { at: range.end(), count: units.len() - range.end() }));
    set_parts(object, units, out);
    tell(object, 1, range, 0);
}

fn fill(object: Id, units: Vec<u16>, looks: Id) -> Id {
    let count = units.len();
    let looks = if looks.is_null() { empty() } else { objc::autorelease(send!(looks, "copy")) };
    set_parts(object, units, [(count, looks)].to_vec());
    object
}
extern "C" fn init(object: Id, _: Sel, from: Id) -> Id {
    fill(object, text::units(from), null_mut())
}
extern "C" fn init_with(object: Id, _: Sel, from: Id, looks: Id) -> Id {
    fill(object, text::units(from), looks)
}
extern "C" fn init_same(object: Id, _: Sel, other: Id) -> Id {
    let (units, parts) = all(other);
    set_parts(object, units, parts);
    object
}
pub fn make(units: Vec<u16>, looks: Id) -> Id {
    objc::autorelease(fill(objc::create(objc::class("NSAttributedString"), 0), units, looks))
}
extern "C" fn string(object: Id, _: Sel) -> Id {
    text::from_units(units(object))
}
extern "C" fn length(object: Id, _: Sel) -> usize {
    if is_own(object) {
        return send!(send!(object, "string"), "length"; usize);
    }
    kept::<Styled>(object).text.borrow().len()
}
/// The part a place is in.
fn part_at(object: Id, at: usize) -> Option<(Range, Id)> {
    let mut from = 0;
    for &(count, looks) in &all(object).1 {
        if (from..from + count).contains(&at) {
            return Some((Range { at: from, count }, looks));
        }
        from += count;
    }
    None
}
extern "C" fn looks(object: Id, name: Sel, at: usize, range: *mut Range) -> Id {
    let Some((here, looks)) = part_at(object, at) else { super::out_of_bounds(object, name, at, length(object, name)) };
    maybe(range, here);
    objc::autorelease(objc::retain(looks))
}
extern "C" fn looks_in(object: Id, name: Sel, at: usize, range: *mut Range, within: Range) -> Id {
    let mut here = Range::default();
    let looks = looks(object, name, at, &mut here);
    let from = here.at.max(within.at);
    maybe(range, Range { at: from, count: here.end().min(within.end()).saturating_sub(from) });
    looks
}
/// One of the looks, and how far it is the same.
fn spread(object: Id, name: Sel, key: Id, at: usize, within: Range) -> (Id, Range) {
    let value = |at| table_value(looks(object, name, at, null_mut()), key);
    let one = value(at);
    let mut here = Range { at, count: 1 };
    while here.at > within.at && alike(value(here.at - 1), one) {
        here = Range { at: here.at - 1, count: here.count + 1 };
    }
    while here.end() < within.end() && alike(value(here.end()), one) {
        here.count += 1;
    }
    (one, here)
}
fn table_value(looks: Id, key: Id) -> Id {
    send!(looks, "objectForKey:", key)
}
extern "C" fn look(object: Id, name: Sel, key: Id, at: usize, range: *mut Range) -> Id {
    table_value(looks(object, name, at, range), key)
}
extern "C" fn look_in(object: Id, name: Sel, key: Id, at: usize, range: *mut Range, within: Range) -> Id {
    check(object, name, Range { at, count: 1 });
    let (value, here) = spread(object, name, key, at, within);
    maybe(range, here);
    value
}
extern "C" fn within(object: Id, name: Sel, range: Range) -> Id {
    check(object, name, range);
    let (units, parts) = all(object);
    let new = objc::create(objc::class("NSAttributedString"), 0);
    set_parts(new, units[range.all()].to_vec(), cut(&parts, range));
    objc::autorelease(new)
}
extern "C" fn is_equal(object: Id, _: Sel, other: Id) -> bool {
    if !objc::is_kind(other, objc::class("NSAttributedString")) {
        return false;
    }
    let (a, b) = (all(object), all(other));
    a.0 == b.0 && a.1.len() == b.1.len() && a.1.iter().zip(&b.1).all(|(a, b)| a.0 == b.0 && alike(a.1, b.1))
}
extern "C" fn copy(object: Id, name: Sel, _: usize) -> Id {
    init_same(objc::create(objc::class("NSAttributedString"), 0), name, object)
}
extern "C" fn mutable_copy(object: Id, name: Sel, _: usize) -> Id {
    init_same(objc::create(objc::class("NSMutableAttributedString"), 0), name, object)
}
extern "C" fn each(object: Id, name: Sel, range: Range, _: usize, what: Id) {
    let (mut at, mut stop) = (range.at, false);
    while at < range.end() && !stop {
        let mut here = Range::default();
        let looks = looks_in(object, name, at, &mut here, range);
        // SAFETY: the program gave it as one that takes these.
        let does: extern "C" fn(Id, Id, Range, *mut bool) = unsafe { core::mem::transmute(block::does(what)) };
        does(what, looks, here, &raw mut stop);
        at = here.end();
    }
}
extern "C" fn each_of(object: Id, name: Sel, key: Id, range: Range, _: usize, what: Id) {
    let (mut at, mut stop) = (range.at, false);
    while at < range.end() && !stop {
        let (value, here) = spread(object, name, key, at, range);
        // SAFETY: as above.
        let does: extern "C" fn(Id, Id, Range, *mut bool) = unsafe { core::mem::transmute(block::does(what)) };
        does(what, value, here, &raw mut stop);
        at = here.end();
    }
}

// Changing.

fn splice(object: Id, name: Sel, range: Range, new: &[u16], new_parts: Vec<(usize, Id)>) {
    check(object, name, range);
    let longer = new.len() as isize - range.count as isize;
    if is_own(object) && name != sel!("replaceCharactersInRange:withString:") {
        send!(object, "replaceCharactersInRange:withString:", range, text::from_units(new.to_vec()); ());
        let mut at = range.at;
        for (count, looks) in new_parts {
            send!(object, "setAttributes:range:", looks, Range { at, count }; ());
            at += count;
        }
        return;
    }
    let (mut units, parts) = all(object);
    let mut out = cut(&parts, Range { at: 0, count: range.at });
    out.extend(new_parts);
    out.extend(cut(&parts, Range { at: range.end(), count: units.len() - range.end() }));
    units.splice(range.all(), new.iter().copied());
    set_parts(object, units, out);
    tell(object, 3, range, longer);
}
extern "C" fn replace(object: Id, name: Sel, range: Range, by: Id) {
    let new = text::units(by);
    // It looks as what it takes the place of, or as what was before it.
    let near = if range.count == 0 { range.at.saturating_sub(1) } else { range.at };
    let looks = part_at(object, near).map_or_else(empty, |part| part.1);
    splice(object, name, range, &new, [(new.len(), looks)].to_vec());
}
extern "C" fn replace_styled(object: Id, name: Sel, range: Range, by: Id) {
    let (units, parts) = all(by);
    splice(object, name, range, &units, parts);
}
extern "C" fn insert(object: Id, name: Sel, by: Id, at: usize) {
    replace_styled(object, name, Range { at, count: 0 }, by);
}
extern "C" fn append(object: Id, name: Sel, by: Id) {
    insert(object, name, by, length(object, name));
}
extern "C" fn delete(object: Id, name: Sel, range: Range) {
    splice(object, name, range, &[], Vec::new());
}
extern "C" fn set(object: Id, name: Sel, other: Id) {
    replace_styled(object, name, Range { at: 0, count: length(object, name) }, other);
}
extern "C" fn set_looks(object: Id, name: Sel, looks: Id, range: Range) {
    let new = if looks.is_null() { empty() } else { objc::autorelease(send!(looks, "copy")) };
    change(object, name, range, |_| new);
}
extern "C" fn add_look(object: Id, name: Sel, key: Id, value: Id, range: Range) {
    change(object, name, range, |old| {
        let mut all: Vec<(Id, Id)> = table::pairs(old).into_iter().filter(|pair| !alike(pair.0, key)).collect();
        all.push((key, value));
        table::make(&all)
    });
}
extern "C" fn add_looks(object: Id, name: Sel, looks: Id, range: Range) {
    for (key, value) in table::pairs(looks) {
        add_look(object, name, key, value, range);
    }
}
extern "C" fn remove_look(object: Id, name: Sel, key: Id, range: Range) {
    change(object, name, range, |old| {
        let all: Vec<(Id, Id)> = table::pairs(old).into_iter().filter(|pair| !alike(pair.0, key)).collect();
        table::make(&all)
    });
}

// Core Foundation, which counts with a sign in front.

extern "C" fn cf_make(_: Id, from: Id, looks: Id) -> Id {
    objc::retain(make(text::units(from), looks))
}
extern "C" fn cf_new(_: Id, _: isize) -> Id {
    objc::create(objc::class("NSMutableAttributedString"), 0)
}
extern "C" fn cf_copy(_: Id, object: Id) -> Id {
    copy(object, core::ptr::null(), 0)
}
extern "C" fn cf_mutable_copy(_: Id, _: isize, object: Id) -> Id {
    mutable_copy(object, core::ptr::null(), 0)
}
extern "C" fn cf_string(object: Id) -> Id {
    string(object, core::ptr::null())
}
extern "C" fn cf_length(object: Id) -> isize {
    length(object, core::ptr::null()) as isize
}
extern "C" fn cf_look(object: Id, at: isize, key: Id, range: *mut Range) -> Id {
    look(object, core::ptr::null(), key, at as usize, range)
}
extern "C" fn cf_looks(object: Id, at: isize, range: *mut Range) -> Id {
    looks(object, core::ptr::null(), at as usize, range)
}
extern "C" fn cf_set(object: Id, range: Range, key: Id, value: Id) {
    add_look(object, core::ptr::null(), key, value, range);
}
extern "C" fn cf_remove(object: Id, range: Range, key: Id) {
    remove_look(object, core::ptr::null(), key, range);
}
extern "C" fn cf_replace(object: Id, range: Range, by: Id) {
    replace(object, core::ptr::null(), range, by);
}
extern "C" fn cf_nothing(_: Id) {}

pub fn find_name(name: &str) -> Option<*const ()> {
    Some(match name.strip_prefix("_CFAttributedString")? {
        "Create" => cf_make as *const (),
        "CreateMutable" => cf_new as *const (),
        "CreateCopy" => cf_copy as *const (),
        "CreateMutableCopy" => cf_mutable_copy as *const (),
        "GetString" => cf_string as *const (),
        "GetLength" => cf_length as *const (),
        "GetAttribute" => cf_look as *const (),
        "GetAttributes" => cf_looks as *const (),
        "SetAttribute" => cf_set as *const (),
        "RemoveAttribute" => cf_remove as *const (),
        "ReplaceString" => cf_replace as *const (),
        "BeginEditing" | "EndEditing" => cf_nothing as *const (),
        _ => return None,
    })
}
