//! `NSArray`, `NSSet`, `NSData`, what goes through them one by one, and files as
//! bytes; and `CFArray` and `CFData`.

use alloc::{format, string::String, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use wolfos_cocoa::places;

use super::{NOT_FOUND, Range, alike, described, out_of_bounds, raise, text};
use crate::{
    block,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, send},
    raw::{self, get, put},
    sys::{self, sys},
};

/// Objects one after the other, each needed by this.
#[derive(Default)]
struct List {
    items: RefCell<Vec<Id>>,
    /// How often it was changed: who goes through it looks at this.
    changed: Cell<usize>,
    /// Core Foundation's may hold what are no objects.
    plain: Cell<bool>,
}
keeps!(List);
impl Drop for List {
    fn drop(&mut self) {
        if !self.plain.get() {
            for item in self.items.take() {
                objc::release(item);
            }
        }
    }
}
#[derive(Default)]
struct Bytes(RefCell<Vec<u8>>);
keeps!(Bytes);
#[derive(Default)]
struct Walk {
    of: RefCell<Vec<Id>>,
    at: Cell<usize>,
}
keeps!(Walk);
impl Drop for Walk {
    fn drop(&mut self) {
        for item in self.of.take() {
            objc::release(item);
        }
    }
}
#[derive(Default)]
struct Places(RefCell<places::Places>);
keeps!(Places);

pub const CLASSES: &[Own] = &[
    Own { name: "NSArray", parent: "NSObject", keeps: keeping::<List>(), does: does! {
        "count" count; "objectAtIndex:" at; "objectAtIndexedSubscript:" at; "firstObject" first; "lastObject" last; "containsObject:" contains; "indexOfObject:" index_of;
        "indexOfObjectIdenticalTo:" index_of_same; "initWithObjects:count:" init_items; "initWithObjects:" init_these; "initWithArray:" init_list; "arrayByAddingObject:" with;
        "arrayByAddingObjectsFromArray:" with_all; "isEqual:" is_equal; "isEqualToArray:" is_equal; "hash" count; "copyWithZone:" copy; "mutableCopyWithZone:" mutable_copy;
        "description" description; "countByEnumeratingWithState:objects:count:" go_through; "objectEnumerator" walk; "reverseObjectEnumerator" walk_back;
        "enumerateObjectsUsingBlock:" each; "enumerateObjectsWithOptions:usingBlock:" each_as; "makeObjectsPerformSelector:" tell; "makeObjectsPerformSelector:withObject:" tell;
        "componentsJoinedByString:" joined; "sortedArrayUsingSelector:" sorted; "sortedArrayUsingComparator:" sorted_by; "sortedArrayUsingDescriptors:" sorted_so; "sortedArrayUsingFunction:context:" sorted_with;
        "subarrayWithRange:" within; "valueForKey:" values; "indexOfObjectPassingTest:" index_passing; "objectsAtIndexes:" at_places; "getObjects:range:" give;
    }, class_does: does! {
        "array" new; "arrayWithObject:" new_one; "arrayWithObjects:" new_these; "arrayWithObjects:count:" new_items; "arrayWithArray:" new_list;
    } },
    Own { name: "NSMutableArray", parent: "NSArray", keeps: None, does: does! {
        "initWithCapacity:" text::init; "addObject:" add; "insertObject:atIndex:" insert; "removeObjectAtIndex:" remove_at; "removeObject:" remove; "removeObjectIdenticalTo:" remove_same;
        "removeLastObject" remove_last; "removeAllObjects" remove_all; "replaceObjectAtIndex:withObject:" replace; "setObject:atIndexedSubscript:" set_at; "addObjectsFromArray:" add_all;
        "exchangeObjectAtIndex:withObjectAtIndex:" exchange; "removeObjectsInRange:" remove_range; "setArray:" set_list; "sortUsingSelector:" sort; "sortUsingComparator:" sort_by; "sortUsingDescriptors:" sort_so;
        "sortUsingFunction:context:" sort_with; "removeObjectsInArray:" remove_these; "removeObjectsAtIndexes:" remove_places;
    }, class_does: does! { "arrayWithCapacity:" new; } },
    Own { name: "NSSet", parent: "NSObject", keeps: keeping::<List>(), does: does! {
        "count" count; "containsObject:" contains; "member:" member; "anyObject" first; "allObjects" all; "initWithObjects:count:" set_init_items; "initWithArray:" set_init_list;
        "initWithSet:" set_init_list; "initWithObjects:" set_init_these; "isEqual:" set_equal; "isEqualToSet:" set_equal; "hash" count; "copyWithZone:" copy; "mutableCopyWithZone:" set_mutable_copy;
        "description" set_description; "countByEnumeratingWithState:objects:count:" go_through; "objectEnumerator" walk; "enumerateObjectsUsingBlock:" set_each;
        "makeObjectsPerformSelector:" tell; "makeObjectsPerformSelector:withObject:" tell; "isSubsetOfSet:" is_part; "intersectsSet:" meets;
    }, class_does: does! {
        "set" new; "setWithObject:" new_one; "setWithObjects:" set_these; "setWithObjects:count:" set_items; "setWithArray:" set_list_new; "setWithSet:" set_list_new;
    } },
    Own { name: "NSMutableSet", parent: "NSSet", keeps: None, does: does! {
        "initWithCapacity:" text::init; "addObject:" set_add; "removeObject:" remove; "removeAllObjects" remove_all; "addObjectsFromArray:" set_add_all; "unionSet:" set_add_all;
        "minusSet:" remove_these; "intersectSet:" set_keep;
    }, class_does: does! { "setWithCapacity:" new; } },
    Own { name: "NSEnumerator", parent: "NSObject", keeps: keeping::<Walk>(), does: does! { "nextObject" next; "allObjects" rest; "countByEnumeratingWithState:objects:count:" walk_through; }, class_does: &[] },
    Own { name: "NSData", parent: "NSObject", keeps: keeping::<Bytes>(), does: does! {
        "length" bytes_count; "bytes" bytes_at; "initWithBytes:length:" bytes_init; "initWithBytesNoCopy:length:" bytes_init_taken; "initWithBytesNoCopy:length:freeWhenDone:" bytes_init_maybe;
        "initWithData:" bytes_init_data; "initWithContentsOfFile:" bytes_init_file; "getBytes:" bytes_give_all; "getBytes:length:" bytes_give; "getBytes:range:" bytes_give_range; "subdataWithRange:" bytes_within;
        "isEqual:" bytes_equal; "isEqualToData:" bytes_equal; "hash" bytes_count; "copyWithZone:" bytes_copy; "mutableCopyWithZone:" bytes_mutable_copy; "description" bytes_description;
        "writeToFile:atomically:" bytes_write;
    }, class_does: does! { "data" new; "dataWithBytes:length:" bytes_new; "dataWithData:" bytes_new_data; "dataWithBytesNoCopy:length:" bytes_new_taken; "dataWithContentsOfFile:" bytes_new_file; } },
    Own { name: "NSMutableData", parent: "NSData", keeps: None, does: does! {
        "initWithCapacity:" text::init; "initWithLength:" bytes_init_zeros; "mutableBytes" bytes_at; "appendBytes:length:" bytes_add; "appendData:" bytes_add_data; "setLength:" bytes_set_count;
        "setData:" bytes_set_data; "increaseLengthBy:" bytes_more; "replaceBytesInRange:withBytes:" bytes_replace;
    }, class_does: does! { "dataWithCapacity:" new; "dataWithLength:" bytes_new_zeros; } },
    Own { name: "NSIndexSet", parent: "NSObject", keeps: keeping::<Places>(), does: does! {
        "count" places_count; "firstIndex" places_first; "lastIndex" places_last; "containsIndex:" places_has; "initWithIndex:" places_init; "initWithIndexesInRange:" places_init_range;
        "indexGreaterThanIndex:" places_after; "indexGreaterThanOrEqualToIndex:" places_from; "indexLessThanIndex:" places_before; "initWithIndexSet:" places_init_set;
        "copyWithZone:" places_copy; "mutableCopyWithZone:" places_mutable_copy; "enumerateIndexesUsingBlock:" places_each; "isEqual:" places_equal;
    }, class_does: does! { "indexSet" new; "indexSetWithIndex:" places_new; "indexSetWithIndexesInRange:" places_new_range; } },
    Own { name: "NSMutableIndexSet", parent: "NSIndexSet", keeps: None, does: does! {
        "addIndex:" places_add; "removeIndex:" places_remove; "removeAllIndexes" places_clear; "addIndexesInRange:" places_add_range; "addIndexes:" places_add_set; "removeIndexesInRange:" places_remove_range;
    }, class_does: &[] },
];

fn is(object: Id, class: &str) -> bool {
    objc::is_kind(object, objc::class(class))
}
/// What is in a list or a set.
pub fn items(object: Id) -> Vec<Id> {
    if object.is_null() {
        return Vec::new();
    }
    if is(object, "NSArray") || is(object, "NSSet") {
        return kept::<List>(object).items.borrow().clone();
    }
    // The keys of a table, or what is left of a walk.
    if is(object, "NSEnumerator") { items(rest(object, core::ptr::null())) } else { super::table::pairs(object).into_iter().map(|pair| pair.0).collect() }
}
/// The same for one of a file's, which may have something else there.
pub fn nested(object: Id) -> Vec<Id> {
    if !object.is_null() && (is(object, "NSArray") || is(object, "NSSet")) { items(object) } else { Vec::new() }
}
fn filled(class: &str, items: &[Id]) -> Id {
    let new = objc::create(objc::class(class), 0);
    fill(new, items);
    new
}
fn fill(object: Id, items: &[Id]) {
    let kept = kept::<List>(object);
    for &item in items {
        if item.is_null() {
            raise("NSInvalidArgumentException", &format!("*** -[{} initWithObjects:count:]: attempt to insert nil object", objc::class_name(objc::class_of(object))));
        }
        if !kept.plain.get() {
            objc::retain(item);
        }
    }
    *kept.items.borrow_mut() = items.to_vec();
}
pub fn make(items: &[Id]) -> Id {
    objc::autorelease(filled("NSArray", items))
}
/// Those up to the null at the end, from a function's words.
pub fn words_until_null(first: Id, words: *mut crate::stdio::Rest) -> Vec<Id> {
    use wolfos_winpe::format::Arguments;
    let mut rest = get(words);
    let mut all = Vec::new();
    let mut at = first;
    while !at.is_null() {
        all.push(at);
        at = rest.next() as Id;
    }
    all
}

pub extern "C" fn new(class: Id, _: Sel) -> Id {
    objc::autorelease(send!(send!(class, "alloc"), "init"))
}
fn new_with(class: Id, items: &[Id]) -> Id {
    let new = send!(class, "alloc");
    fill(new, items);
    objc::autorelease(new)
}
extern "C" fn new_one(class: Id, _: Sel, item: Id) -> Id {
    new_with(class, &[item])
}
fn words_at(at: *const Id, count: usize) -> Vec<Id> {
    (0..count).map(|n| get(at.wrapping_add(n))).collect()
}
extern "C" fn new_items(class: Id, _: Sel, at: *const Id, count: usize) -> Id {
    new_with(class, &words_at(at, count))
}
extern "C" fn new_list(class: Id, _: Sel, other: Id) -> Id {
    new_with(class, &items(other))
}
extern "C" fn init_items(object: Id, _: Sel, at: *const Id, count: usize) -> Id {
    fill(object, &words_at(at, count));
    object
}
extern "C" fn init_list(object: Id, _: Sel, other: Id) -> Id {
    fill(object, &items(other));
    object
}
text::with_words! {
    new_these new_these_words 3 "rcx";
    init_these init_these_words 3 "rcx";
    set_these set_these_words 3 "rcx";
    set_init_these set_init_these_words 3 "rcx";
}
extern "C" fn new_these_words(class: Id, _: Sel, first: Id, words: *mut crate::stdio::Rest) -> Id {
    new_with(class, &words_until_null(first, words))
}
extern "C" fn init_these_words(object: Id, _: Sel, first: Id, words: *mut crate::stdio::Rest) -> Id {
    fill(object, &words_until_null(first, words));
    object
}

// What is asked.

extern "C" fn count(object: Id, _: Sel) -> usize {
    kept::<List>(object).items.borrow().len()
}
extern "C" fn at(object: Id, name: Sel, at: usize) -> Id {
    let found = kept::<List>(object).items.borrow().get(at).copied();
    found.unwrap_or_else(|| out_of_bounds(object, name, at, count(object, name)))
}
extern "C" fn first(object: Id, _: Sel) -> Id {
    kept::<List>(object).items.borrow().first().copied().unwrap_or(null_mut())
}
extern "C" fn last(object: Id, _: Sel) -> Id {
    kept::<List>(object).items.borrow().last().copied().unwrap_or(null_mut())
}
fn place(object: Id, item: Id) -> Option<usize> {
    if item.is_null() {
        return None;
    }
    items(object).into_iter().position(|one| alike(one, item))
}
extern "C" fn contains(object: Id, _: Sel, item: Id) -> bool {
    place(object, item).is_some()
}
extern "C" fn member(object: Id, _: Sel, item: Id) -> Id {
    place(object, item).map_or(null_mut(), |n| items(object)[n])
}
extern "C" fn index_of(object: Id, _: Sel, item: Id) -> usize {
    place(object, item).unwrap_or(NOT_FOUND)
}
extern "C" fn index_of_same(object: Id, _: Sel, item: Id) -> usize {
    items(object).into_iter().position(|one| one == item).unwrap_or(NOT_FOUND)
}
extern "C" fn index_passing(object: Id, _: Sel, test: Id) -> usize {
    let mut stop = false;
    for (n, item) in items(object).into_iter().enumerate() {
        // SAFETY: the program gave it as such a test.
        let test_it: extern "C" fn(Id, Id, usize, *mut bool) -> bool = unsafe { core::mem::transmute(block::does(test)) };
        if test_it(test, item, n, &raw mut stop) {
            return n;
        }
        if stop {
            break;
        }
    }
    NOT_FOUND
}
extern "C" fn give(object: Id, name: Sel, to: *mut Id, range: Range) {
    for (n, item) in part(object, name, range).into_iter().enumerate() {
        put(to.wrapping_add(n), item);
    }
}
fn part(object: Id, name: Sel, range: Range) -> Vec<Id> {
    let all = items(object);
    all.get(range.all()).map(<[Id]>::to_vec).unwrap_or_else(|| out_of_bounds(object, name, range.end(), all.len()))
}
extern "C" fn within(object: Id, name: Sel, range: Range) -> Id {
    make(&part(object, name, range))
}
extern "C" fn with(object: Id, _: Sel, item: Id) -> Id {
    make(&[items(object), [item].to_vec()].concat())
}
extern "C" fn with_all(object: Id, _: Sel, other: Id) -> Id {
    make(&[items(object), items(other)].concat())
}
extern "C" fn is_equal(object: Id, _: Sel, other: Id) -> bool {
    if !is(other, "NSArray") {
        return false;
    }
    let (a, b) = (items(object), items(other));
    a.len() == b.len() && a.into_iter().zip(b).all(|(a, b)| alike(a, b))
}
extern "C" fn copy(object: Id, _: Sel, _: usize) -> Id {
    filled(if is(object, "NSSet") { "NSSet" } else { "NSArray" }, &items(object))
}
extern "C" fn mutable_copy(object: Id, _: Sel, _: usize) -> Id {
    filled("NSMutableArray", &items(object))
}
/// As it is written within a list.
pub fn shown_inside(item: Id) -> String {
    let said = described(item).replace('\n', "\n    ");
    let is_plain = !said.is_empty() && said.bytes().all(|b| b.is_ascii_alphanumeric() || b"_$/.".contains(&b));
    if is(item, "NSString") && !is_plain { format!("\"{}\"", said.replace('\\', "\\\\").replace('"', "\\\"")) } else { said }
}
fn shown_all(object: Id, open: &str, close: &str) -> Id {
    let all: Vec<String> = items(object).into_iter().map(|item| format!("    {}", shown_inside(item))).collect();
    text::make(&if all.is_empty() { format!("{open}\n{close}") } else { format!("{open}\n{}\n{close}", all.join(",\n")) })
}
extern "C" fn description(object: Id, _: Sel) -> Id {
    shown_all(object, "(", ")")
}
extern "C" fn set_description(object: Id, _: Sel) -> Id {
    shown_all(object, "{(", ")}")
}

// One after the other.

/// What `for (x in y)` asks with: where it is, what is given, and what says
/// that nothing was changed in between.
#[repr(C)]
#[derive(Clone, Copy)]
struct State {
    at: usize,
    items: *const Id,
    changed: *const usize,
    more: [usize; 5],
}
/// Give some more of `all` out: how many.
pub fn go_on(state: *mut u8, room: *mut Id, most: usize, all: &[Id], changed: *const usize) -> usize {
    let state = state.cast::<State>();
    let from = get(state).at;
    let count = all.len().saturating_sub(from).min(most);
    for n in 0..count {
        put(room.wrapping_add(n), all[from + n]);
    }
    put(state, State { at: from + count, items: room, changed, ..get(state) });
    count
}
pub static UNCHANGED: usize = 0;
extern "C" fn go_through(object: Id, _: Sel, state: *mut u8, room: *mut Id, most: usize) -> usize {
    let kept = kept::<List>(object);
    go_on(state, room, most, &kept.items.borrow(), kept.changed.as_ptr())
}
pub fn new_walk(all: Vec<Id>) -> Id {
    let new = objc::create(objc::class("NSEnumerator"), 0);
    for &item in &all {
        objc::retain(item);
    }
    *kept::<Walk>(new).of.borrow_mut() = all;
    objc::autorelease(new)
}
extern "C" fn walk(object: Id, _: Sel) -> Id {
    new_walk(items(object))
}
extern "C" fn walk_back(object: Id, _: Sel) -> Id {
    let mut all = items(object);
    all.reverse();
    new_walk(all)
}
extern "C" fn next(object: Id, _: Sel) -> Id {
    let kept = kept::<Walk>(object);
    let at = kept.at.get();
    kept.at.set(at + 1);
    kept.of.borrow().get(at).copied().unwrap_or(null_mut())
}
extern "C" fn rest(object: Id, _: Sel) -> Id {
    let kept = kept::<Walk>(object);
    let all = kept.of.borrow().get(kept.at.get()..).unwrap_or(&[]).to_vec();
    kept.at.set(usize::MAX / 2);
    make(&all)
}
extern "C" fn walk_through(object: Id, _: Sel, state: *mut u8, room: *mut Id, most: usize) -> usize {
    let kept = kept::<Walk>(object);
    let all = kept.of.borrow();
    let left = all.get(kept.at.get()..).unwrap_or(&[]);
    let from = get(state.cast::<State>()).at;
    let count = go_on(state, room, most, left, &raw const UNCHANGED);
    if from + count >= left.len() && count == 0 {
        kept.at.set(usize::MAX / 2);
    }
    count
}
extern "C" fn each(object: Id, _: Sel, what: Id) {
    each_as(object, core::ptr::null(), 0, what);
}
extern "C" fn each_as(object: Id, _: Sel, how: usize, what: Id) {
    let mut all: Vec<(usize, Id)> = items(object).into_iter().enumerate().collect();
    if how & 2 != 0 {
        all.reverse();
    }
    let mut stop = false;
    for (n, item) in all {
        block::call_three(what, item as usize, n, &raw mut stop as usize);
        if stop {
            break;
        }
    }
}
extern "C" fn set_each(object: Id, _: Sel, what: Id) {
    let mut stop = false;
    for item in items(object) {
        block::call_two(what, item as usize, &raw mut stop as usize);
        if stop {
            break;
        }
    }
}
extern "C" fn tell(object: Id, name: Sel, what: Sel, with: Id) {
    for item in items(object) {
        super::perform(item, name, what, with, null_mut());
    }
}
extern "C" fn joined(object: Id, _: Sel, by: Id) -> Id {
    let all: Vec<String> = items(object).into_iter().map(described).collect();
    text::make(&all.join(&text::shown(by)))
}
extern "C" fn values(object: Id, _: Sel, key: Id) -> Id {
    if text::shown(key) == "@count" {
        return super::number::unsigned(count(object, core::ptr::null()) as u64);
    }
    let nothing = super::number::nothing();
    let all: Vec<Id> = items(object).into_iter().map(|item| send!(item, "valueForKey:", key)).map(|value| if value.is_null() { nothing } else { value }).collect();
    make(&all)
}

type Compare = extern "C" fn(Id, Id, *mut u8) -> isize;
fn in_order(mut all: Vec<Id>, less: impl Fn(Id, Id) -> isize) -> Vec<Id> {
    all.sort_by(|&a, &b| less(a, b).cmp(&0));
    all
}
fn by_name(name: Sel) -> impl Fn(Id, Id) -> isize {
    move |a, b| super::perform(a, name, name, b, null_mut()) as isize as i32 as isize
}
fn by_block(what: Id) -> impl Fn(Id, Id) -> isize {
    move |a, b| block::call_two(what, a as usize, b as usize) as isize
}
extern "C" fn sorted(object: Id, _: Sel, name: Sel) -> Id {
    make(&in_order(items(object), by_name(name)))
}
extern "C" fn sorted_by(object: Id, _: Sel, what: Id) -> Id {
    make(&in_order(items(object), by_block(what)))
}
extern "C" fn sorted_with(object: Id, _: Sel, what: Compare, with: *mut u8) -> Id {
    make(&in_order(items(object), |a, b| what(a, b, with)))
}
fn reorder(object: Id, all: Vec<Id>) {
    let kept = kept::<List>(object);
    *kept.items.borrow_mut() = all;
    touch(kept);
}
extern "C" fn sorted_so(object: Id, _: Sel, by: Id) -> Id {
    let mut all = items(object);
    super::files::sort(&mut all, by);
    make(&all)
}
extern "C" fn sort_so(object: Id, _: Sel, by: Id) {
    let mut all = items(object);
    super::files::sort(&mut all, by);
    reorder(object, all);
}
extern "C" fn sort(object: Id, _: Sel, name: Sel) {
    reorder(object, in_order(items(object), by_name(name)));
}
extern "C" fn sort_by(object: Id, _: Sel, what: Id) {
    reorder(object, in_order(items(object), by_block(what)));
}
extern "C" fn sort_with(object: Id, _: Sel, what: Compare, with: *mut u8) {
    reorder(object, in_order(items(object), |a, b| what(a, b, with)));
}

// Changing.

fn touch(list: &List) {
    list.changed.set(list.changed.get() + 1);
}
extern "C" fn add(object: Id, name: Sel, item: Id) {
    insert(object, name, item, count(object, name));
}
extern "C" fn insert(object: Id, name: Sel, item: Id, at: usize) {
    if item.is_null() {
        raise("NSInvalidArgumentException", &format!("*** -[{} {}]: object cannot be nil", objc::class_name(objc::class_of(object)), objc::shown(name)));
    }
    let kept = kept::<List>(object);
    let count = count(object, name);
    if at > count {
        out_of_bounds(object, name, at, count);
    }
    if !kept.plain.get() {
        objc::retain(item);
    }
    kept.items.borrow_mut().insert(at, item);
    touch(kept);
}
fn take(object: Id, at: usize) {
    let kept = kept::<List>(object);
    let item = kept.items.borrow_mut().remove(at);
    touch(kept);
    if !kept.plain.get() {
        objc::release(item);
    }
}
extern "C" fn remove_at(object: Id, name: Sel, at: usize) {
    let count = count(object, name);
    if at >= count {
        out_of_bounds(object, name, at, count);
    }
    take(object, at);
}
extern "C" fn remove(object: Id, _: Sel, item: Id) {
    while let Some(at) = place(object, item) {
        take(object, at);
    }
}
extern "C" fn remove_same(object: Id, name: Sel, item: Id) {
    while let at @ 0..NOT_FOUND = index_of_same(object, name, item) {
        take(object, at);
    }
}
extern "C" fn remove_last(object: Id, name: Sel) {
    remove_at(object, name, count(object, name).wrapping_sub(1));
}
extern "C" fn remove_all(object: Id, name: Sel) {
    while let more @ 1.. = count(object, name) {
        take(object, more - 1);
    }
}
extern "C" fn remove_range(object: Id, name: Sel, range: Range) {
    part(object, name, range);
    for at in range.all().rev() {
        take(object, at);
    }
}
extern "C" fn remove_these(object: Id, name: Sel, other: Id) {
    for item in items(other) {
        remove(object, name, item);
    }
}
extern "C" fn remove_places(object: Id, name: Sel, places: Id) {
    for at in places_of(places).iter().rev() {
        remove_at(object, name, at);
    }
}
extern "C" fn at_places(object: Id, name: Sel, places: Id) -> Id {
    let all: Vec<Id> = places_of(places).iter().map(|n| at(object, name, n)).collect();
    make(&all)
}
extern "C" fn replace(object: Id, name: Sel, at: usize, item: Id) {
    let count = count(object, name);
    if at >= count {
        out_of_bounds(object, name, at, count);
    }
    insert(object, name, item, at);
    take(object, at + 1);
}
extern "C" fn set_at(object: Id, name: Sel, item: Id, at: usize) {
    if at == count(object, name) { insert(object, name, item, at) } else { replace(object, name, at, item) }
}
extern "C" fn add_all(object: Id, name: Sel, other: Id) {
    for item in items(other) {
        add(object, name, item);
    }
}
extern "C" fn set_list(object: Id, name: Sel, other: Id) {
    let all = items(other);
    for &item in &all {
        objc::retain(item);
    }
    remove_all(object, name);
    reorder(object, all);
}
extern "C" fn exchange(object: Id, name: Sel, a: usize, b: usize) {
    let count = count(object, name);
    if a.max(b) >= count {
        out_of_bounds(object, name, a.max(b), count);
    }
    kept::<List>(object).items.borrow_mut().swap(a, b);
}

// Sets.

fn single(all: Vec<Id>) -> Vec<Id> {
    let mut out: Vec<Id> = Vec::new();
    for item in all {
        if !out.iter().any(|&one| alike(one, item)) {
            out.push(item);
        }
    }
    out
}
extern "C" fn all(object: Id, _: Sel) -> Id {
    make(&items(object))
}
extern "C" fn set_items(class: Id, _: Sel, at: *const Id, count: usize) -> Id {
    new_with(class, &single(words_at(at, count)))
}
extern "C" fn set_list_new(class: Id, _: Sel, other: Id) -> Id {
    new_with(class, &single(items(other)))
}
extern "C" fn set_these_words(class: Id, _: Sel, first: Id, words: *mut crate::stdio::Rest) -> Id {
    new_with(class, &single(words_until_null(first, words)))
}
extern "C" fn set_init_these_words(object: Id, _: Sel, first: Id, words: *mut crate::stdio::Rest) -> Id {
    fill(object, &single(words_until_null(first, words)));
    object
}
extern "C" fn set_init_items(object: Id, _: Sel, at: *const Id, count: usize) -> Id {
    fill(object, &single(words_at(at, count)));
    object
}
extern "C" fn set_init_list(object: Id, _: Sel, other: Id) -> Id {
    fill(object, &single(items(other)));
    object
}
extern "C" fn set_mutable_copy(object: Id, _: Sel, _: usize) -> Id {
    filled("NSMutableSet", &items(object))
}
extern "C" fn is_part(object: Id, name: Sel, other: Id) -> bool {
    items(object).into_iter().all(|item| contains(other, name, item))
}
extern "C" fn meets(object: Id, name: Sel, other: Id) -> bool {
    items(object).into_iter().any(|item| contains(other, name, item))
}
extern "C" fn set_equal(object: Id, name: Sel, other: Id) -> bool {
    is(other, "NSSet") && count(object, name) == count(other, name) && is_part(object, name, other)
}
extern "C" fn set_add(object: Id, name: Sel, item: Id) {
    if place(object, item).is_none() {
        add(object, name, item);
    }
}
extern "C" fn set_add_all(object: Id, name: Sel, other: Id) {
    for item in items(other) {
        set_add(object, name, item);
    }
}
extern "C" fn set_keep(object: Id, name: Sel, other: Id) {
    for item in items(object) {
        if !contains(other, name, item) {
            remove(object, name, item);
        }
    }
}

// Bytes.

pub fn data(bytes: Vec<u8>) -> Id {
    let new = objc::create(objc::class("NSData"), 0);
    set_bytes(new, bytes);
    objc::autorelease(new)
}
fn set_bytes(object: Id, bytes: Vec<u8>) {
    *kept::<Bytes>(object).0.borrow_mut() = bytes;
}
pub fn bytes_of(object: Id) -> Vec<u8> {
    if object.is_null() { Vec::new() } else { kept::<Bytes>(object).0.borrow().clone() }
}
pub fn pointer(object: Id) -> *const u8 {
    kept::<Bytes>(object).0.borrow().as_ptr()
}
extern "C" fn bytes_count(object: Id, _: Sel) -> usize {
    kept::<Bytes>(object).0.borrow().len()
}
extern "C" fn bytes_at(object: Id, _: Sel) -> *const u8 {
    let bytes = kept::<Bytes>(object).0.borrow();
    if bytes.is_empty() { core::ptr::null() } else { bytes.as_ptr() }
}
extern "C" fn bytes_init(object: Id, _: Sel, at: *const u8, count: usize) -> Id {
    set_bytes(object, raw::bytes(at, count).to_vec());
    object
}
extern "C" fn bytes_init_maybe(object: Id, name: Sel, at: *mut u8, count: usize, free: bool) -> Id {
    bytes_init(object, name, at, count);
    if free {
        crate::memory::free(at);
    }
    object
}
extern "C" fn bytes_init_taken(object: Id, name: Sel, at: *mut u8, count: usize) -> Id {
    bytes_init_maybe(object, name, at, count, true)
}
extern "C" fn bytes_init_data(object: Id, _: Sel, other: Id) -> Id {
    set_bytes(object, bytes_of(other));
    object
}
extern "C" fn bytes_init_file(object: Id, _: Sel, path: Id) -> Id {
    match read_file(&text::shown(path)) {
        Some(bytes) => {
            set_bytes(object, bytes);
            object
        }
        None => {
            objc::release(object);
            null_mut()
        }
    }
}
extern "C" fn bytes_init_zeros(object: Id, _: Sel, count: usize) -> Id {
    set_bytes(object, alloc::vec![0; count]);
    object
}
fn new_bytes(class: Id, bytes: Vec<u8>) -> Id {
    let new = send!(class, "alloc");
    set_bytes(new, bytes);
    objc::autorelease(new)
}
extern "C" fn bytes_new(class: Id, _: Sel, at: *const u8, count: usize) -> Id {
    new_bytes(class, raw::bytes(at, count).to_vec())
}
extern "C" fn bytes_new_taken(class: Id, name: Sel, at: *mut u8, count: usize) -> Id {
    let new = bytes_new(class, name, at, count);
    crate::memory::free(at);
    new
}
extern "C" fn bytes_new_data(class: Id, _: Sel, other: Id) -> Id {
    new_bytes(class, bytes_of(other))
}
extern "C" fn bytes_new_zeros(class: Id, _: Sel, count: usize) -> Id {
    new_bytes(class, alloc::vec![0; count])
}
extern "C" fn bytes_new_file(class: Id, _: Sel, path: Id) -> Id {
    read_file(&text::shown(path)).map_or(null_mut(), |bytes| new_bytes(class, bytes))
}
fn bytes_part(object: Id, name: Sel, range: Range) -> Vec<u8> {
    let all = bytes_of(object);
    all.get(range.all()).map(<[u8]>::to_vec).unwrap_or_else(|| out_of_bounds(object, name, range.end(), all.len()))
}
extern "C" fn bytes_give_all(object: Id, name: Sel, to: *mut u8) {
    bytes_give(object, name, to, usize::MAX);
}
extern "C" fn bytes_give(object: Id, _: Sel, to: *mut u8, most: usize) {
    let all = bytes_of(object);
    let count = all.len().min(most);
    raw::room(to, count).copy_from_slice(&all[..count]);
}
extern "C" fn bytes_give_range(object: Id, name: Sel, to: *mut u8, range: Range) {
    raw::room(to, range.count).copy_from_slice(&bytes_part(object, name, range));
}
extern "C" fn bytes_within(object: Id, name: Sel, range: Range) -> Id {
    data(bytes_part(object, name, range))
}
extern "C" fn bytes_equal(object: Id, _: Sel, other: Id) -> bool {
    is(other, "NSData") && bytes_of(object) == bytes_of(other)
}
extern "C" fn bytes_copy(object: Id, _: Sel, _: usize) -> Id {
    objc::retain(data(bytes_of(object)))
}
extern "C" fn bytes_mutable_copy(object: Id, _: Sel, _: usize) -> Id {
    let new = objc::create(objc::class("NSMutableData"), 0);
    set_bytes(new, bytes_of(object));
    new
}
extern "C" fn bytes_description(object: Id, _: Sel) -> Id {
    let words: Vec<String> = bytes_of(object).chunks(4).map(|four| four.iter().map(|b| format!("{b:02x}")).collect()).collect();
    text::make(&format!("<{}>", words.join(" ")))
}
extern "C" fn bytes_write(object: Id, _: Sel, path: Id, _: bool) -> bool {
    write_file(&text::shown(path), &bytes_of(object))
}
extern "C" fn bytes_add(object: Id, _: Sel, at: *const u8, count: usize) {
    let more = raw::bytes(at, count).to_vec();
    kept::<Bytes>(object).0.borrow_mut().extend(more);
}
extern "C" fn bytes_add_data(object: Id, _: Sel, other: Id) {
    let more = bytes_of(other);
    kept::<Bytes>(object).0.borrow_mut().extend(more);
}
extern "C" fn bytes_set_count(object: Id, _: Sel, count: usize) {
    kept::<Bytes>(object).0.borrow_mut().resize(count, 0);
}
extern "C" fn bytes_more(object: Id, name: Sel, by: usize) {
    bytes_set_count(object, name, bytes_count(object, name) + by);
}
extern "C" fn bytes_set_data(object: Id, _: Sel, other: Id) {
    set_bytes(object, bytes_of(other));
}
extern "C" fn bytes_replace(object: Id, _: Sel, range: Range, from: *const u8) {
    let new = raw::bytes(from, range.count).to_vec();
    let mut bytes = kept::<Bytes>(object).0.borrow_mut();
    let count = bytes.len().max(range.end());
    bytes.resize(count, 0);
    bytes[range.all()].copy_from_slice(&new);
}

// Files.

pub fn read_file(path: &str) -> Option<Vec<u8>> {
    let name = [path.as_bytes(), b"\0"].concat();
    let file = sys!(2, name.as_ptr(), 0x8_0000).ok()?;
    let (mut all, mut part) = (Vec::new(), alloc::vec![0u8; 65536]);
    let done = loop {
        match sys!(0, file, part.as_mut_ptr(), part.len()) {
            Ok(0) => break true,
            Ok(count) => all.extend(&part[..count as usize]),
            Err(_) => break false,
        }
    };
    let _ = sys!(3, file);
    done.then_some(all)
}
pub fn write_file(path: &str, bytes: &[u8]) -> bool {
    let name = [path.as_bytes(), b"\0"].concat();
    // To write, made if it is not there, and empty first.
    let Ok(file) = sys!(2, name.as_ptr(), 0x8_0241, 0o666) else { return false };
    let done = sys::write_all(file as i32, bytes).is_ok();
    sys!(3, file).is_ok() && done
}

// Sets of places.

pub fn places_of(object: Id) -> places::Places {
    if object.is_null() { places::Places::default() } else { kept::<Places>(object).0.borrow().clone() }
}
fn fill_places(object: Id, all: places::Places) -> Id {
    *kept::<Places>(object).0.borrow_mut() = all;
    object
}
pub fn make_places(all: places::Places) -> Id {
    objc::autorelease(fill_places(objc::create(objc::class("NSIndexSet"), 0), all))
}
fn or_none(at: Option<usize>) -> usize {
    at.unwrap_or(NOT_FOUND)
}
/// One place as a range; there is none behind the last that a number can be.
fn only(at: usize) -> core::ops::Range<usize> {
    at..at.saturating_add(1)
}
extern "C" fn places_count(object: Id, _: Sel) -> usize {
    kept::<Places>(object).0.borrow().count()
}
extern "C" fn places_first(object: Id, _: Sel) -> usize {
    or_none(kept::<Places>(object).0.borrow().first())
}
extern "C" fn places_last(object: Id, _: Sel) -> usize {
    or_none(kept::<Places>(object).0.borrow().last())
}
extern "C" fn places_after(object: Id, _: Sel, at: usize) -> usize {
    or_none(kept::<Places>(object).0.borrow().from(at.saturating_add(1)))
}
extern "C" fn places_from(object: Id, _: Sel, at: usize) -> usize {
    or_none(kept::<Places>(object).0.borrow().from(at))
}
extern "C" fn places_before(object: Id, _: Sel, at: usize) -> usize {
    or_none(kept::<Places>(object).0.borrow().before(at))
}
extern "C" fn places_has(object: Id, _: Sel, at: usize) -> bool {
    kept::<Places>(object).0.borrow().has(at)
}
extern "C" fn places_init(object: Id, _: Sel, at: usize) -> Id {
    fill_places(object, places::Places::of(only(at)))
}
extern "C" fn places_init_range(object: Id, _: Sel, range: Range) -> Id {
    fill_places(object, places::Places::of(range.all()))
}
extern "C" fn places_init_set(object: Id, _: Sel, other: Id) -> Id {
    fill_places(object, places_of(other))
}
extern "C" fn places_new(class: Id, name: Sel, at: usize) -> Id {
    objc::autorelease(places_init(send!(class, "alloc"), name, at))
}
extern "C" fn places_new_range(class: Id, name: Sel, range: Range) -> Id {
    objc::autorelease(places_init_range(send!(class, "alloc"), name, range))
}
extern "C" fn places_copy(object: Id, _: Sel, _: usize) -> Id {
    objc::retain(make_places(places_of(object)))
}
extern "C" fn places_mutable_copy(object: Id, _: Sel, _: usize) -> Id {
    fill_places(objc::create(objc::class("NSMutableIndexSet"), 0), places_of(object))
}
extern "C" fn places_equal(object: Id, _: Sel, other: Id) -> bool {
    is(other, "NSIndexSet") && places_of(object) == places_of(other)
}
extern "C" fn places_each(object: Id, _: Sel, what: Id) {
    let mut stop = false;
    for at in places_of(object).iter() {
        block::call_two(what, at, &raw mut stop as usize);
        if stop {
            break;
        }
    }
}
extern "C" fn places_add(object: Id, _: Sel, at: usize) {
    kept::<Places>(object).0.borrow_mut().add(only(at));
}
extern "C" fn places_add_range(object: Id, _: Sel, range: Range) {
    kept::<Places>(object).0.borrow_mut().add(range.all());
}
extern "C" fn places_add_set(object: Id, _: Sel, other: Id) {
    for range in places_of(other).ranges() {
        kept::<Places>(object).0.borrow_mut().add(range.clone());
    }
}
extern "C" fn places_remove(object: Id, _: Sel, at: usize) {
    kept::<Places>(object).0.borrow_mut().remove(only(at));
}
extern "C" fn places_remove_range(object: Id, _: Sel, range: Range) {
    kept::<Places>(object).0.borrow_mut().remove(range.all());
}
extern "C" fn places_clear(object: Id, _: Sel) {
    kept::<Places>(object).0.take();
}

// Core Foundation.

/// `kCFTypeArrayCallBacks`: whoever gives it wants objects held.
static OF_OBJECTS: [usize; 5] = [0; 5];
extern "C" fn cf_new(_: Id, _: isize, how: *const usize) -> Id {
    let new = objc::create(objc::class("NSMutableArray"), 0);
    kept::<List>(new).plain.set(how != OF_OBJECTS.as_ptr());
    new
}
extern "C" fn cf_make(all: Id, at: *const Id, count: isize, how: *const usize) -> Id {
    let new = cf_new(all, count, how);
    for item in words_at(at, count.max(0) as usize) {
        cf_add(new, item);
    }
    new
}
extern "C" fn cf_count(object: Id) -> isize {
    send!(object, "count"; usize) as isize
}
extern "C" fn cf_at(object: Id, at: isize) -> Id {
    send!(object, "objectAtIndex:", at as usize)
}
extern "C" fn cf_add(object: Id, item: Id) {
    let kept = kept::<List>(object);
    if !kept.plain.get() {
        objc::retain(item);
    }
    kept.items.borrow_mut().push(item);
    touch(kept);
}
extern "C" fn cf_remove(object: Id, at: isize) {
    send!(object, "removeObjectAtIndex:", at as usize; ());
}
extern "C" fn cf_remove_all(object: Id) {
    send!(object, "removeAllObjects"; ());
}
extern "C" fn cf_copy(_: Id, object: Id) -> Id {
    copy(object, core::ptr::null(), 0)
}
extern "C" fn cf_mutable_copy(_: Id, _: isize, object: Id) -> Id {
    mutable_copy(object, core::ptr::null(), 0)
}
extern "C" fn cf_data(_: Id, at: *const u8, count: isize) -> Id {
    objc::retain(data(raw::bytes(at, count.max(0) as usize).to_vec()))
}
extern "C" fn cf_data_new(_: Id, _: isize) -> Id {
    objc::create(objc::class("NSMutableData"), 0)
}
extern "C" fn cf_data_at(object: Id) -> *const u8 {
    bytes_at(object, core::ptr::null())
}
extern "C" fn cf_data_count(object: Id) -> isize {
    bytes_count(object, core::ptr::null()) as isize
}
extern "C" fn cf_data_add(object: Id, at: *const u8, count: isize) {
    bytes_add(object, core::ptr::null(), at, count.max(0) as usize);
}

pub fn find_name(name: &str) -> Option<*const ()> {
    Some(match name {
        "_kCFTypeArrayCallBacks" => OF_OBJECTS.as_ptr().cast(),
        "_CFArrayCreate" => cf_make as *const (),
        "_CFArrayCreateMutable" => cf_new as *const (),
        "_CFArrayCreateCopy" => cf_copy as *const (),
        "_CFArrayCreateMutableCopy" => cf_mutable_copy as *const (),
        "_CFArrayGetCount" => cf_count as *const (),
        "_CFArrayGetValueAtIndex" => cf_at as *const (),
        "_CFArrayAppendValue" => cf_add as *const (),
        "_CFArrayRemoveValueAtIndex" => cf_remove as *const (),
        "_CFArrayRemoveAllValues" => cf_remove_all as *const (),
        "_CFDataCreate" => cf_data as *const (),
        "_CFDataCreateMutable" => cf_data_new as *const (),
        "_CFDataGetBytePtr" | "_CFDataGetMutableBytePtr" => cf_data_at as *const (),
        "_CFDataGetLength" => cf_data_count as *const (),
        "_CFDataAppendBytes" => cf_data_add as *const (),
        _ => return None,
    })
}
