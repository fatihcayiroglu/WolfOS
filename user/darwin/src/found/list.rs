//! `NSArray`, `NSSet`, `NSData`, what goes through them one by one, and files as
//! bytes; and `CFArray` and `CFData`.

use alloc::{collections::{BTreeMap, BTreeSet}, format, string::String, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use wolfos_cocoa::places;

use super::{NOT_FOUND, Range, alike, described, out_of_bounds, raise, text};
use crate::{
    block,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
    raw::{self, get, put},
    sys::{self, sys},
};

/// Objects by what their `hash` says.
type Near = BTreeMap<usize, Vec<Id>>;
/// Objects one after the other, each needed by this.
#[derive(Default)]
struct List {
    items: RefCell<Vec<Id>>,
    /// How often it was changed: who goes through it looks at this.
    changed: Cell<usize>,
    /// Core Foundation's may hold what are no objects.
    plain: Cell<bool>,
    /// A set with many of them finds them so; empty until it is asked for one.
    near: RefCell<Near>,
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
struct Bytes(RefCell<Vec<u8>>, RefCell<Option<Lent>>);
keeps!(Bytes);
/// The program's own memory, of which bytes were made, and what gives it back:
/// `free`, or a block. The program may use it as long as those bytes are there.
struct Lent {
    at: *mut u8,
    count: usize,
    end: Id,
}
impl Drop for Lent {
    fn drop(&mut self) {
        if self.end.is_null() {
            crate::memory::free(self.at);
        } else {
            crate::block::call_two(self.end, self.at as usize, self.count);
            objc::release(self.end);
        }
    }
}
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
/// How often each of a counted set is in it.
#[derive(Default)]
struct Counts(RefCell<Vec<(usize, usize)>>);
keeps!(Counts);

/// From here on a stand-in is meant, if one is needed.
macro_rules! through {
    ($object:ident) => {
        let stand_in = StandIn::new($object);
        let $object = stand_in.object;
    };
}

pub const CLASSES: &[Own] = &[
    Own { name: "NSArray", parent: "NSObject", keeps: keeping::<List>(), does: does! {
        "count" count; "objectAtIndex:" at; "objectAtIndexedSubscript:" at; "firstObject" first; "lastObject" last; "containsObject:" contains; "indexOfObject:" index_of;
        "indexOfObjectIdenticalTo:" index_of_same; "initWithObjects:count:" init_items; "initWithObjects:" init_these; "initWithArray:" init_list; "arrayByAddingObject:" with;
        "arrayByAddingObjectsFromArray:" with_all; "isEqual:" is_equal; "isEqualToArray:" is_equal; "hash" how_many; "copyWithZone:" copy; "mutableCopyWithZone:" mutable_copy;
        "description" description; "countByEnumeratingWithState:objects:count:" go_through; "objectEnumerator" walk; "reverseObjectEnumerator" walk_back;
        "enumerateObjectsUsingBlock:" each; "enumerateObjectsWithOptions:usingBlock:" each_as; "makeObjectsPerformSelector:" tell; "makeObjectsPerformSelector:withObject:" tell;
        "componentsJoinedByString:" joined; "sortedArrayUsingSelector:" sorted; "sortedArrayUsingComparator:" sorted_by; "sortedArrayUsingDescriptors:" sorted_so; "sortedArrayUsingFunction:context:" sorted_with;
        "subarrayWithRange:" within; "valueForKey:" values; "indexOfObjectPassingTest:" index_passing; "objectsAtIndexes:" at_places; "getObjects:range:" give;
        "initWithArray:copyItems:" init_copies;
    }, class_does: does! {
        "array" new; "arrayWithObject:" new_one; "arrayWithObjects:" new_these; "arrayWithObjects:count:" new_items; "arrayWithArray:" new_list;
    } },
    Own { name: "NSMutableArray", parent: "NSArray", keeps: None, does: does! {
        "initWithCapacity:" text::init; "addObject:" add; "insertObject:atIndex:" insert; "removeObjectAtIndex:" remove_at; "removeObject:" remove; "removeObjectIdenticalTo:" remove_same;
        "removeLastObject" remove_last; "removeAllObjects" remove_all; "replaceObjectAtIndex:withObject:" replace; "setObject:atIndexedSubscript:" set_at; "addObjectsFromArray:" add_all;
        "exchangeObjectAtIndex:withObjectAtIndex:" exchange; "removeObjectsInRange:" remove_range; "setArray:" set_list; "setObject:atIndex:" set_at; "sortUsingSelector:" sort; "sortUsingComparator:" sort_by; "sortUsingDescriptors:" sort_so;
        "sortUsingFunction:context:" sort_with; "removeObjectsInArray:" remove_these; "removeObjectsAtIndexes:" remove_places;
    }, class_does: does! { "arrayWithCapacity:" new; } },
    Own { name: "NSSet", parent: "NSObject", keeps: keeping::<List>(), does: does! {
        "count" count; "containsObject:" contains; "member:" member; "anyObject" first; "allObjects" all; "initWithObjects:count:" set_init_items; "initWithArray:" set_init_list;
        "initWithSet:" set_init_list; "initWithObjects:" set_init_these; "isEqual:" set_equal; "isEqualToSet:" set_equal; "hash" how_many; "copyWithZone:" copy; "mutableCopyWithZone:" set_mutable_copy;
        "description" set_description; "countByEnumeratingWithState:objects:count:" go_through; "objectEnumerator" walk; "enumerateObjectsUsingBlock:" set_each;
        "makeObjectsPerformSelector:" tell; "makeObjectsPerformSelector:withObject:" tell; "isSubsetOfSet:" is_part; "setByAddingObject:" set_with; "setByAddingObjectsFromSet:" set_with_all; "setByAddingObjectsFromArray:" set_with_all; "objectsPassingTest:" set_passing; "intersectsSet:" meets;
    }, class_does: does! {
        "set" new; "setWithObject:" new_one; "setWithObjects:" set_these; "setWithObjects:count:" set_items; "setWithArray:" set_list_new; "setWithSet:" set_list_new;
    } },
    Own { name: "NSMutableSet", parent: "NSSet", keeps: None, does: does! {
        "initWithCapacity:" text::init; "addObject:" set_add; "removeObject:" remove; "removeAllObjects" remove_all; "addObjectsFromArray:" set_add_all; "unionSet:" set_add_all;
        "minusSet:" remove_these; "intersectSet:" set_keep;
    }, class_does: does! { "setWithCapacity:" new; } },
    Own { name: "NSOrderedSet", parent: "NSObject", keeps: keeping::<List>(), does: does! {
        "count" count; "objectAtIndex:" at; "objectAtIndexedSubscript:" at; "firstObject" first; "lastObject" last; "containsObject:" contains; "indexOfObject:" index_of; "initWithObjects:count:" set_init_items;
        "initWithObjects:" set_init_these; "initWithObject:" ordered_init; "initWithArray:" set_init_list; "initWithSet:" set_init_list; "initWithOrderedSet:" set_init_list; "initWithArray:copyItems:" ordered_init_copies;
        "array" all; "set" ordered_set; "isEqual:" ordered_equal; "isEqualToOrderedSet:" ordered_equal; "hash" how_many; "copyWithZone:" ordered_copy; "mutableCopyWithZone:" ordered_mutable_copy; "description" set_description;
        "countByEnumeratingWithState:objects:count:" go_through; "objectEnumerator" walk; "reverseObjectEnumerator" walk_back; "enumerateObjectsUsingBlock:" each; "enumerateObjectsWithOptions:usingBlock:" each_as;
        "indexOfObjectPassingTest:" index_passing; "objectsAtIndexes:" at_places; "getObjects:range:" give; "sortedArrayUsingComparator:" sorted_by; "sortedArrayUsingDescriptors:" sorted_so; "valueForKey:" values;
        "isSubsetOfSet:" is_part; "isSubsetOfOrderedSet:" is_part; "intersectsSet:" meets; "intersectsOrderedSet:" meets; "reversedOrderedSet" ordered_back;
    }, class_does: does! {
        "orderedSet" new; "orderedSetWithObject:" new_one; "orderedSetWithObjects:" set_these; "orderedSetWithObjects:count:" set_items; "orderedSetWithArray:" set_list_new; "orderedSetWithSet:" set_list_new;
        "orderedSetWithOrderedSet:" set_list_new;
    } },
    Own { name: "NSMutableOrderedSet", parent: "NSOrderedSet", keeps: None, does: does! {
        "initWithCapacity:" text::init; "addObject:" set_add; "insertObject:atIndex:" ordered_insert; "removeObjectAtIndex:" remove_at; "removeObject:" remove; "removeAllObjects" remove_all; "removeObjectsInRange:" remove_range;
        "removeObjectsAtIndexes:" remove_places; "removeObjectsInArray:" remove_these; "replaceObjectAtIndex:withObject:" ordered_replace; "setObject:atIndexedSubscript:" ordered_set_at; "setObject:atIndex:" ordered_set_at;
        "addObjectsFromArray:" set_add_all; "unionSet:" set_add_all; "unionOrderedSet:" set_add_all; "minusSet:" remove_these; "minusOrderedSet:" remove_these; "intersectSet:" set_keep; "intersectOrderedSet:" set_keep;
        "exchangeObjectAtIndex:withObjectAtIndex:" exchange; "moveObjectsAtIndexes:toIndex:" ordered_move; "sortUsingComparator:" sort_by; "sortUsingDescriptors:" sort_so;
    }, class_does: does! { "orderedSetWithCapacity:" new; } },
    Own { name: "NSCountedSet", parent: "NSMutableSet", keeps: keeping::<Counts>(), does: does! {
        "addObject:" counted_add; "removeObject:" counted_remove; "removeAllObjects" counted_remove_all; "countForObject:" counted; "addObjectsFromArray:" counted_add_all; "unionSet:" counted_add_all;
        "initWithArray:" counted_init; "initWithSet:" counted_init;
    }, class_does: &[] },
    Own { name: "NSEnumerator", parent: "NSObject", keeps: keeping::<Walk>(), does: does! { "nextObject" next; "allObjects" rest; "countByEnumeratingWithState:objects:count:" walk_through; }, class_does: &[] },
    Own { name: "NSData", parent: "NSObject", keeps: keeping::<Bytes>(), does: does! {
        "length" bytes_count; "bytes" bytes_at; "initWithBytes:length:" bytes_init; "initWithBytesNoCopy:length:" bytes_init_taken; "initWithBytesNoCopy:length:freeWhenDone:" bytes_init_maybe; "initWithBytesNoCopy:length:deallocator:" bytes_init_lent;
        "initWithData:" bytes_init_data; "initWithContentsOfFile:" bytes_init_file; "getBytes:" bytes_give_all; "getBytes:length:" bytes_give; "getBytes:range:" bytes_give_range; "subdataWithRange:" bytes_within;
        "isEqual:" bytes_equal; "isEqualToData:" bytes_equal; "hash" bytes_hash; "copyWithZone:" bytes_copy; "mutableCopyWithZone:" bytes_mutable_copy; "description" bytes_description;
        "writeToFile:atomically:" bytes_write;
    }, class_does: does! { "data" new; "dataWithBytes:length:" bytes_new; "dataWithData:" bytes_new_data; "dataWithBytesNoCopy:length:" bytes_new_taken; "dataWithContentsOfFile:" bytes_new_file; "dataWithContentsOfURL:" super::reading::new_bytes; "dataWithContentsOfURL:options:error:" super::reading::new_bytes_as; "dataWithContentsOfFile:options:error:" super::reading::new_bytes_file; } },
    // What `dispatch` has as bytes is the same.
    Own { name: "OS_dispatch_data", parent: "NSData", keeps: None, does: &[], class_does: &[] },
    Own { name: "OS_dispatch_data_empty", parent: "OS_dispatch_data", keeps: None, does: does! { "retain" crate::block::same; "release" crate::block::nothing; }, class_does: &[] },
    Own { name: "NSMutableData", parent: "NSData", keeps: None, does: does! {
        "initWithCapacity:" text::init; "initWithLength:" bytes_init_zeros; "mutableBytes" bytes_at; "appendBytes:length:" bytes_add; "appendData:" bytes_add_data; "setLength:" bytes_set_count;
        "setData:" bytes_set_data; "increaseLengthBy:" bytes_more; "replaceBytesInRange:withBytes:" bytes_replace; "replaceBytesInRange:withBytes:length:" bytes_replace_with; "resetBytesInRange:" bytes_clear;
    }, class_does: does! { "dataWithCapacity:" new; "dataWithLength:" bytes_new_zeros; } },
    Own { name: "NSIndexSet", parent: "NSObject", keeps: keeping::<Places>(), does: does! {
        "count" places_count; "firstIndex" places_first; "lastIndex" places_last; "containsIndex:" places_has; "initWithIndex:" places_init; "initWithIndexesInRange:" places_init_range;
        "indexGreaterThanIndex:" places_after; "indexGreaterThanOrEqualToIndex:" places_from; "indexLessThanIndex:" places_before; "initWithIndexSet:" places_init_set;
        "copyWithZone:" places_copy; "mutableCopyWithZone:" places_mutable_copy; "enumerateIndexesUsingBlock:" places_each; "enumerateRangesUsingBlock:" places_each_range; "countOfIndexesInRange:" places_count_in; "getIndexes:maxCount:inIndexRange:" places_give;
        "containsIndexes:" places_have; "containsIndexesInRange:" places_have_range; "intersectsIndexesInRange:" places_meet; "indexLessThanOrEqualToIndex:" places_up_to; "isEqual:" places_equal;
    }, class_does: does! { "indexSet" new; "indexSetWithIndex:" places_new; "indexSetWithIndexesInRange:" places_new_range; } },
    Own { name: "NSMutableIndexSet", parent: "NSIndexSet", keeps: None, does: does! {
        "addIndex:" places_add; "removeIndex:" places_remove; "removeAllIndexes" places_clear; "addIndexesInRange:" places_add_range; "addIndexes:" places_add_set; "removeIndexesInRange:" places_remove_range; "removeIndexes:" places_remove_set; "shiftIndexesStartingAtIndex:by:" places_shift;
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
    let (is_list, is_set) = (is(object, "NSArray") || is(object, "NSOrderedSet"), is(object, "NSSet"));
    if (is_list || is_set) && is_own(object) {
        // The program's own kind of list, or of set.
        let count = send!(object, "count"; usize);
        if is_list {
            return (0..count).map(|n| send!(object, "objectAtIndex:", n)).collect();
        }
        let walk = send!(object, "objectEnumerator");
        return (0..count).map(|_| send!(walk, "nextObject")).take_while(|one| !one.is_null()).collect();
    }
    if is_list || is_set {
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
    kept.near.borrow_mut().clear();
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
/// As many as it says it has, whoever keeps them.
extern "C" fn how_many(object: Id, _: Sel) -> usize {
    send!(object, "count"; usize)
}
extern "C" fn at(object: Id, name: Sel, at: usize) -> Id {
    if name == sel!("objectAtIndexedSubscript:") && is_own(object) {
        return send!(object, "objectAtIndex:", at);
    }
    let found = kept::<List>(object).items.borrow().get(at).copied();
    found.unwrap_or_else(|| out_of_bounds(object, name, at, count(object, name)))
}
extern "C" fn first(object: Id, _: Sel) -> Id {
    if is_own(object) && !is(object, "NSSet") {
        let count = how_many(object, core::ptr::null());
        return if count == 0 { null_mut() } else { send!(object, "objectAtIndex:", 0usize) };
    }
    items(object).first().copied().unwrap_or(null_mut())
}
extern "C" fn last(object: Id, _: Sel) -> Id {
    if is_own(object) && !is(object, "NSSet") {
        let count = how_many(object, core::ptr::null());
        return if count == 0 { null_mut() } else { send!(object, "objectAtIndex:", count - 1) };
    }
    items(object).last().copied().unwrap_or(null_mut())
}
/// How many a set has before it is worth to note them by what their `hash` says.
const FEW: usize = 12;
/// The one of a list or a set that is the same as this one.
fn known(object: Id, item: Id) -> Option<Id> {
    let list = kept::<List>(object);
    if item.is_null() {
        return None;
    }
    let is_own = is_own(object);
    if is_own && objc::answers_itself(object, sel!("member:"), member as *const ()) {
        let found = send!(object, "member:", item);
        return (!found.is_null()).then_some(found);
    }
    if is_own || list.plain.get() || list.items.borrow().len() <= FEW || !(is(object, "NSSet") || is(object, "NSOrderedSet")) {
        let same = |one: &Id| *one == item || !list.plain.get() && alike(*one, item);
        return items(object).into_iter().find(same);
    }
    if list.near.borrow().is_empty() {
        let mut near: Near = BTreeMap::new();
        for one in items(object) {
            near.entry(send!(one, "hash"; usize)).or_default().push(one);
        }
        *list.near.borrow_mut() = near;
    }
    let near = list.near.borrow().get(&send!(item, "hash"; usize)).cloned()?;
    near.into_iter().find(|&one| alike(one, item))
}
fn place(object: Id, item: Id) -> Option<usize> {
    if is_own(object) {
        // It may make each anew when it is asked.
        return items(object).into_iter().position(|one| !item.is_null() && (one == item || alike(one, item)));
    }
    let found = known(object, item)?;
    kept::<List>(object).items.borrow().iter().position(|&one| one == found)
}
pub extern "C" fn contains(object: Id, _: Sel, item: Id) -> bool {
    known(object, item).is_some()
}
extern "C" fn member(object: Id, _: Sel, item: Id) -> Id {
    known(object, item).unwrap_or(null_mut())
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
    if is_own(object) {
        if is(object, "NSSet") {
            return go_on(state, room, most, &items(object), &raw const UNCHANGED);
        }
        // Only those that are given out now are asked for.
        let from = get(state.cast::<State>()).at;
        let count = how_many(object, core::ptr::null()).saturating_sub(from).min(most);
        for n in 0..count {
            put(room.wrapping_add(n), send!(object, "objectAtIndex:", from + n));
        }
        put(state.cast(), State { at: from + count, items: room, changed: &raw const UNCHANGED, ..get(state.cast()) });
        return count;
    }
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
        return super::number::unsigned(how_many(object, core::ptr::null()) as u64);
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
    kept.near.borrow_mut().clear();
    *kept.items.borrow_mut() = all;
    touch(kept);
}
extern "C" fn sorted_so(object: Id, _: Sel, by: Id) -> Id {
    let mut all = items(object);
    super::files::sort(&mut all, by);
    make(&all)
}
extern "C" fn sort_so(object: Id, _: Sel, by: Id) {
    through!(object);
    let mut all = items(object);
    super::files::sort(&mut all, by);
    reorder(object, all);
}
extern "C" fn sort(object: Id, _: Sel, name: Sel) {
    through!(object);
    reorder(object, in_order(items(object), by_name(name)));
}
extern "C" fn sort_by(object: Id, _: Sel, what: Id) {
    through!(object);
    reorder(object, in_order(items(object), by_block(what)));
}
extern "C" fn sort_with(object: Id, _: Sel, what: Compare, with: *mut u8) {
    through!(object);
    reorder(object, in_order(items(object), |a, b| what(a, b, with)));
}

// Changing.

/// Whether this is of the program's own kind of list or set, which keeps what is in it itself.
fn is_own(object: Id) -> bool {
    objc::answers_itself(object, sel!("count"), count as *const ())
}
/// What stands in for a list or a set of the program's own kind while it is changed: a
/// plain one with the same in it. What came of it is told to the program's own by the
/// few messages that every such class has.
struct StandIn {
    object: Id,
    /// The program's own, and what was in it.
    own: Option<(Id, Vec<Id>)>,
}
impl StandIn {
    fn new(object: Id) -> Self {
        if !is_own(object) {
            return Self { object, own: None };
        }
        let before = items(object);
        let class = if is(object, "NSSet") { "NSMutableSet" } else if is(object, "NSOrderedSet") { "NSMutableOrderedSet" } else { "NSMutableArray" };
        Self { object: filled(class, &before), own: Some((object, before)) }
    }
}
impl Drop for StandIn {
    fn drop(&mut self) {
        let Some((own, before)) = self.own.take() else { return };
        let after = items(self.object);
        if is(own, "NSSet") {
            let (old, new): (BTreeSet<Id>, BTreeSet<Id>) = (before.into_iter().collect(), after.into_iter().collect());
            old.difference(&new).for_each(|&one| send!(own, "removeObject:", one; ()));
            new.difference(&old).for_each(|&one| send!(own, "addObject:", one; ()));
        } else {
            let same = before.iter().zip(&after).take_while(|(a, b)| a == b).count();
            let (old, new) = (&before[same..], &after[same..]);
            let end = old.iter().rev().zip(new.iter().rev()).take_while(|(a, b)| a == b).count();
            let (old, new) = (&old[..old.len() - end], &new[..new.len() - end]);
            for n in (new.len()..old.len()).rev() {
                send!(own, "removeObjectAtIndex:", same + n; ());
            }
            for (n, &one) in new.iter().enumerate() {
                if n >= old.len() {
                    send!(own, "insertObject:atIndex:", one, same + n; ());
                } else if old[n] != one {
                    send!(own, "replaceObjectAtIndex:withObject:", same + n, one; ());
                }
            }
        }
        objc::release(self.object);
    }
}

/// One more, or one fewer, where they are noted by their `hash`.
fn note(list: &List, item: Id) {
    if !list.near.borrow().is_empty() {
        let hash = send!(item, "hash"; usize);
        list.near.borrow_mut().entry(hash).or_default().push(item);
    }
}
fn forget(list: &List, item: Id) {
    if !list.near.borrow().is_empty() {
        let hash = send!(item, "hash"; usize);
        let mut near = list.near.borrow_mut();
        let found = near.get_mut(&hash).and_then(|all| all.iter().position(|&one| one == item).map(|n| all.swap_remove(n)));
        // One that says something else than before: all are asked again.
        if found.is_none() {
            near.clear();
        }
    }
}
fn touch(list: &List) {
    list.changed.set(list.changed.get() + 1);
}
extern "C" fn add(object: Id, name: Sel, item: Id) {
    through!(object);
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
    note(kept, item);
    touch(kept);
}
fn take(object: Id, at: usize) {
    let kept = kept::<List>(object);
    let item = kept.items.borrow_mut().remove(at);
    forget(kept, item);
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
extern "C" fn remove(object: Id, name: Sel, item: Id) {
    if is_own(object) && !is(object, "NSSet") {
        through!(object);
        return remove(object, name, item);
    }
    while let Some(at) = place(object, item) {
        take(object, at);
    }
}
extern "C" fn remove_same(object: Id, name: Sel, item: Id) {
    through!(object);
    while let at @ 0..NOT_FOUND = index_of_same(object, name, item) {
        take(object, at);
    }
}
extern "C" fn remove_last(object: Id, name: Sel) {
    through!(object);
    remove_at(object, name, count(object, name).wrapping_sub(1));
}
extern "C" fn remove_all(object: Id, name: Sel) {
    through!(object);
    while let more @ 1.. = count(object, name) {
        take(object, more - 1);
    }
}
extern "C" fn remove_range(object: Id, name: Sel, range: Range) {
    through!(object);
    part(object, name, range);
    for at in range.all().rev() {
        take(object, at);
    }
}
extern "C" fn remove_these(object: Id, name: Sel, other: Id) {
    through!(object);
    for item in items(other) {
        remove(object, name, item);
    }
}
extern "C" fn remove_places(object: Id, name: Sel, places: Id) {
    through!(object);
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
    through!(object);
    if at == count(object, name) { insert(object, name, item, at) } else { replace(object, name, at, item) }
}
extern "C" fn add_all(object: Id, name: Sel, other: Id) {
    through!(object);
    for item in items(other) {
        add(object, name, item);
    }
}
extern "C" fn set_list(object: Id, name: Sel, other: Id) {
    through!(object);
    let all = items(other);
    for &item in &all {
        objc::retain(item);
    }
    remove_all(object, name);
    reorder(object, all);
}
extern "C" fn exchange(object: Id, name: Sel, a: usize, b: usize) {
    through!(object);
    let count = count(object, name);
    if a.max(b) >= count {
        out_of_bounds(object, name, a.max(b), count);
    }
    kept::<List>(object).items.borrow_mut().swap(a, b);
}

// Sets.

fn single(all: Vec<Id>) -> Vec<Id> {
    let (mut out, mut near): (Vec<Id>, Near) = (Vec::new(), BTreeMap::new());
    let is_many = all.len() > FEW;
    for item in all {
        // One that is nothing is refused later.
        let hash = if is_many && !item.is_null() { send!(item, "hash"; usize) } else { 0 };
        let near = near.entry(hash).or_default();
        if !near.iter().any(|&one| alike(one, item)) {
            near.push(item);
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
    is(other, "NSSet") && how_many(object, name) == how_many(other, name) && is_part(object, name, other)
}
extern "C" fn set_add(object: Id, name: Sel, item: Id) {
    if known(object, item).is_none() {
        add(object, name, item);
    }
}
extern "C" fn set_add_all(object: Id, name: Sel, other: Id) {
    through!(object);
    for item in items(other) {
        set_add(object, name, item);
    }
}
extern "C" fn set_keep(object: Id, name: Sel, other: Id) {
    through!(object);
    for item in items(object) {
        if !contains(other, name, item) {
            remove(object, name, item);
        }
    }
}

// Sets that know an order.

extern "C" fn ordered_init(object: Id, _: Sel, item: Id) -> Id {
    fill(object, &[item]);
    object
}
extern "C" fn ordered_init_copies(object: Id, name: Sel, other: Id, copies: bool) -> Id {
    if !copies {
        return set_init_list(object, name, other);
    }
    let all: Vec<Id> = single(items(other)).into_iter().map(|one| objc::autorelease(send!(one, "copy"))).collect();
    fill(object, &all);
    object
}
extern "C" fn ordered_set(object: Id, _: Sel) -> Id {
    objc::autorelease(filled("NSSet", &items(object)))
}
extern "C" fn ordered_back(object: Id, _: Sel) -> Id {
    let mut all = items(object);
    all.reverse();
    objc::autorelease(filled("NSOrderedSet", &all))
}
extern "C" fn ordered_equal(object: Id, _: Sel, other: Id) -> bool {
    is(other, "NSOrderedSet") && {
        let (a, b) = (items(object), items(other));
        a.len() == b.len() && a.into_iter().zip(b).all(|(a, b)| alike(a, b))
    }
}
extern "C" fn ordered_copy(object: Id, _: Sel, _: usize) -> Id {
    filled("NSOrderedSet", &items(object))
}
extern "C" fn ordered_mutable_copy(object: Id, _: Sel, _: usize) -> Id {
    filled("NSMutableOrderedSet", &items(object))
}
extern "C" fn ordered_insert(object: Id, name: Sel, item: Id, at: usize) {
    if known(object, item).is_none() {
        insert(object, name, item, at);
    }
}
extern "C" fn ordered_replace(object: Id, name: Sel, at: usize, item: Id) {
    // One that is there already, elsewhere, stays where it is.
    if place(object, item).is_none_or(|there| there == at) {
        replace(object, name, at, item);
    }
}
extern "C" fn ordered_set_at(object: Id, name: Sel, item: Id, at: usize) {
    through!(object);
    if at == count(object, name) { set_add(object, name, item) } else { ordered_replace(object, name, at, item) }
}
extern "C" fn ordered_move(object: Id, name: Sel, places: Id, to: usize) {
    through!(object);
    let mut all = items(object);
    let from: Vec<usize> = places_of(places).iter().collect();
    if let Some(&far) = from.last().filter(|&&far| far >= all.len()) {
        out_of_bounds(object, name, far, all.len());
    }
    let moved: Vec<Id> = from.iter().rev().map(|&n| all.remove(n)).collect();
    if to > all.len() {
        out_of_bounds(object, name, to, all.len());
    }
    all.splice(to..to, moved.into_iter().rev());
    reorder(object, all);
}

extern "C" fn set_with(object: Id, _: Sel, item: Id) -> Id {
    let mut all = items(object);
    all.push(item);
    objc::autorelease(filled("NSSet", &single(all)))
}
extern "C" fn set_with_all(object: Id, _: Sel, other: Id) -> Id {
    let mut all = items(object);
    all.extend(items(other));
    objc::autorelease(filled("NSSet", &single(all)))
}
extern "C" fn set_passing(object: Id, _: Sel, test: Id) -> Id {
    let mut stop = false;
    let mut found = Vec::new();
    for item in items(object) {
        if block::call_two(test, item as usize, &raw mut stop as usize) & 0xff != 0 {
            found.push(item);
        }
        if stop {
            break;
        }
    }
    objc::autorelease(filled("NSSet", &found))
}
fn count_of(object: Id, item: Id) -> Option<usize> {
    kept::<Counts>(object).0.borrow().iter().position(|one| alike(one.0 as Id, item))
}
extern "C" fn counted(object: Id, _: Sel, item: Id) -> usize {
    count_of(object, item).map_or(0, |at| kept::<Counts>(object).0.borrow()[at].1)
}
extern "C" fn counted_add(object: Id, name: Sel, item: Id) {
    match count_of(object, item) {
        Some(at) => kept::<Counts>(object).0.borrow_mut()[at].1 += 1,
        None => {
            set_add(object, name, item);
            kept::<Counts>(object).0.borrow_mut().push((item as usize, 1));
        }
    }
}
extern "C" fn counted_remove(object: Id, name: Sel, item: Id) {
    let Some(at) = count_of(object, item) else { return };
    let left = {
        let mut all = kept::<Counts>(object).0.borrow_mut();
        all[at].1 -= 1;
        all[at].1
    };
    if left == 0 {
        kept::<Counts>(object).0.borrow_mut().swap_remove(at);
        remove(object, name, item);
    }
}
extern "C" fn counted_remove_all(object: Id, name: Sel) {
    kept::<Counts>(object).0.take();
    remove_all(object, name);
}
extern "C" fn counted_add_all(object: Id, name: Sel, other: Id) {
    for item in items(other) {
        counted_add(object, name, item);
    }
}
extern "C" fn counted_init(object: Id, name: Sel, other: Id) -> Id {
    counted_add_all(object, name, other);
    object
}
extern "C" fn init_copies(object: Id, _: Sel, other: Id, copies: bool) -> Id {
    let all = items(other);
    if copies {
        let all: Vec<Id> = all.into_iter().map(|one| objc::autorelease(send!(one, "copy"))).collect();
        fill(object, &all);
    } else {
        fill(object, &all);
    }
    object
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
    if bytes_are_own(object) {
        return raw::bytes(send!(object, "bytes"; *const u8), send!(object, "length"; usize)).to_vec();
    }
    if object.is_null() { Vec::new() } else { kept::<Bytes>(object).0.borrow().clone() }
}
pub fn pointer(object: Id) -> *const u8 {
    if objc::answers_itself(object, sel!("bytes"), bytes_at as *const ()) {
        return send!(object, "bytes"; *const u8);
    }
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
        *kept::<Bytes>(object).1.borrow_mut() = Some(Lent { at, count, end: null_mut() });
    }
    object
}
extern "C" fn bytes_init_lent(object: Id, name: Sel, at: *mut u8, count: usize, end: Id) -> Id {
    bytes_init(object, name, at, count);
    if !end.is_null() {
        *kept::<Bytes>(object).1.borrow_mut() = Some(Lent { at, count, end: crate::block::copy(end) });
    }
    object
}
extern "C" fn lent_free(_: Id, at: *mut u8, _: usize) {
    crate::memory::free(at);
}
extern "C" fn lent_unmap(_: Id, at: *mut u8, count: usize) {
    let _ = sys!(11, at as u64, count as u64);
}
/// `NSDataDeallocator…`: blocks that say how memory is given back.
fn deallocator(name: &str) -> Option<*const ()> {
    static ALL: crate::lock::Shared<[usize; 2]> = crate::lock::Shared::new([0; 2]);
    let which = usize::from(name != "_NSDataDeallocatorFree");
    let does: [extern "C" fn(Id, *mut u8, usize); 2] = [lent_free, lent_unmap];
    let mut all = ALL.take();
    if all[which] == 0 {
        all[which] = crate::block::plain(does[which] as *const () as usize) as usize;
    }
    Some(super::value(all[which] as Id))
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
/// Every change comes here: what is behind `at` and `count` long is `by` then. Data of the
/// program's own kind say how long they are to be, and where they are to be written.
fn bytes_change(object: Id, at: usize, count: usize, by: &[u8]) {
    if !bytes_are_own(object) {
        kept::<Bytes>(object).0.borrow_mut().splice(at..at + count, by.iter().copied());
        return;
    }
    let mut all = bytes_of(object);
    all.splice(at..at + count, by.iter().copied());
    send!(object, "setLength:", all.len(); ());
    raw::room(send!(object, "mutableBytes"; *mut u8), all.len()).copy_from_slice(&all);
}
fn bytes_are_own(object: Id) -> bool {
    objc::answers_itself(object, sel!("length"), bytes_count as *const ())
}
extern "C" fn bytes_hash(object: Id, _: Sel) -> usize {
    send!(object, "length"; usize)
}
extern "C" fn bytes_add(object: Id, _: Sel, at: *const u8, count: usize) {
    let more = raw::bytes(at, count).to_vec();
    bytes_change(object, bytes_hash(object, core::ptr::null()), 0, &more);
}
extern "C" fn bytes_add_data(object: Id, _: Sel, other: Id) {
    let more = bytes_of(other);
    bytes_change(object, bytes_hash(object, core::ptr::null()), 0, &more);
}
extern "C" fn bytes_set_count(object: Id, _: Sel, count: usize) {
    kept::<Bytes>(object).0.borrow_mut().resize(count, 0);
}
extern "C" fn bytes_more(object: Id, _: Sel, by: usize) {
    send!(object, "setLength:", bytes_hash(object, core::ptr::null()) + by; ());
}
extern "C" fn bytes_set_data(object: Id, _: Sel, other: Id) {
    bytes_change(object, 0, bytes_hash(object, core::ptr::null()), &bytes_of(other));
}
extern "C" fn bytes_replace(object: Id, name: Sel, range: Range, from: *const u8) {
    bytes_replace_with(object, name, range, from, range.count);
}
extern "C" fn bytes_replace_with(object: Id, name: Sel, range: Range, from: *const u8, count: usize) {
    let new = if from.is_null() { Vec::new() } else { raw::bytes(from, count).to_vec() };
    let there = bytes_hash(object, name);
    if range.at > there {
        out_of_bounds(object, name, range.at, there);
    }
    // It may go on behind what is there.
    bytes_change(object, range.at, range.end().min(there) - range.at, &new);
}
extern "C" fn bytes_clear(object: Id, name: Sel, range: Range) {
    let zeros = alloc::vec![0; range.count];
    bytes_replace(object, name, range, zeros.as_ptr());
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
extern "C" fn places_remove_set(object: Id, _: Sel, other: Id) {
    for range in places_of(other).ranges() {
        kept::<Places>(object).0.borrow_mut().remove(range.clone());
    }
}
extern "C" fn places_shift(object: Id, _: Sel, from: usize, by: isize) {
    let old = places_of(object);
    let mut new = places::Places::default();
    for range in old.ranges() {
        // What is before stays, and what is moved over goes.
        if range.start < from {
            let end = range.end.min(from).min(if by < 0 { from.saturating_add_signed(by) } else { from });
            if range.start < end {
                new.add(range.start..end);
            }
        }
        if range.end > from {
            let (start, end) = (range.start.max(from), range.end);
            new.add(start.saturating_add_signed(by)..end.saturating_add_signed(by));
        }
    }
    *kept::<Places>(object).0.borrow_mut() = new;
}
/// Those of its ranges that are in this one, as far as they are.
fn places_in(object: Id, range: Range) -> Vec<core::ops::Range<usize>> {
    places_of(object).ranges().iter().map(|one| one.start.max(range.at)..one.end.min(range.end())).filter(|one| one.start < one.end).collect()
}
extern "C" fn places_each_range(object: Id, _: Sel, what: Id) {
    let mut stop = false;
    for range in places_of(object).ranges() {
        block::call_three(what, range.start, range.len(), &raw mut stop as usize);
        if stop {
            break;
        }
    }
}
extern "C" fn places_count_in(object: Id, _: Sel, range: Range) -> usize {
    places_in(object, range).iter().map(ExactSizeIterator::len).sum()
}
extern "C" fn places_have_range(object: Id, name: Sel, range: Range) -> bool {
    places_count_in(object, name, range) == range.count
}
extern "C" fn places_have(object: Id, name: Sel, other: Id) -> bool {
    places_of(other).ranges().iter().all(|one| places_have_range(object, name, Range { at: one.start, count: one.len() }))
}
extern "C" fn places_meet(object: Id, _: Sel, range: Range) -> bool {
    !places_in(object, range).is_empty()
}
extern "C" fn places_up_to(object: Id, _: Sel, at: usize) -> usize {
    or_none(kept::<Places>(object).0.borrow().before(at.saturating_add(1)))
}
/// The next few of a range, which then begins behind them.
extern "C" fn places_give(object: Id, _: Sel, to: *mut usize, most: usize, range: *mut Range) -> usize {
    let all = Range { at: 0, count: usize::MAX };
    let within = if range.is_null() { all } else { get(range) };
    let mut count = 0;
    let mut last = None;
    for at in places_in(object, within).into_iter().flatten().take(most) {
        put(to.wrapping_add(count), at);
        count += 1;
        last = Some(at);
    }
    if !range.is_null() {
        let from = last.map_or(within.end(), |last| last + 1);
        put(range, Range { at: from, count: within.end() - from });
    }
    count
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
    through!(object);
    let kept = kept::<List>(object);
    if !kept.plain.get() {
        objc::retain(item);
    }
    kept.items.borrow_mut().push(item);
    touch(kept);
}
/// `CFArrayAppendArray`: a part of another.
extern "C" fn cf_add_all(object: Id, other: Id, range: Range) {
    for item in part(other, core::ptr::null(), range) {
        cf_add(object, item);
    }
}
extern "C" fn cf_replace(object: Id, range: Range, at: *const Id, count: isize) {
    through!(object);
    let kept = kept::<List>(object);
    let there = kept.items.borrow().len();
    if range.end() > there {
        out_of_bounds(object, core::ptr::null(), range.end(), there);
    }
    let new = words_at(at, count.max(0) as usize);
    if !kept.plain.get() {
        for &item in &new {
            objc::retain(item);
            note(kept, item);
        }
    }
    let old: Vec<Id> = kept.items.borrow_mut().splice(range.all(), new).collect();
    touch(kept);
    if !kept.plain.get() {
        for item in old {
            forget(kept, item);
            objc::release(item);
        }
    }
}
extern "C" fn cf_insert(object: Id, at: isize, item: Id) {
    cf_replace(object, Range { at: at as usize, count: 0 }, &raw const item, 1);
}
extern "C" fn cf_set(object: Id, at: isize, item: Id) {
    through!(object);
    let at = at as usize;
    let is_new = at == kept::<List>(object).items.borrow().len();
    cf_replace(object, Range { at, count: usize::from(!is_new) }, &raw const item, 1);
}
extern "C" fn cf_give(object: Id, range: Range, to: *mut Id) {
    for (n, item) in part(object, core::ptr::null(), range).into_iter().enumerate() {
        put(to.wrapping_add(n), item);
    }
}
type Order = extern "C" fn(Id, Id, *mut u8) -> isize;
/// Where a value is in a sorted part, or would be.
extern "C" fn cf_search(object: Id, range: Range, item: Id, order: Order, with: *mut u8) -> isize {
    let all = part(object, core::ptr::null(), range);
    (range.at + all.partition_point(|&one| order(one, item, with) < 0)) as isize
}
extern "C" fn cf_sort(object: Id, range: Range, order: Order, with: *mut u8) {
    through!(object);
    let mut all = part(object, core::ptr::null(), range);
    all.sort_by(|&a, &b| order(a, b, with).cmp(&0));
    let kept = kept::<List>(object);
    kept.items.borrow_mut()[range.all()].copy_from_slice(&all);
    touch(kept);
}
extern "C" fn cf_index_of(object: Id, range: Range, item: Id) -> isize {
    let is_plain = kept::<List>(object).plain.get();
    part(object, core::ptr::null(), range).into_iter().position(|one| one == item || !is_plain && alike(one, item)).map_or(-1, |at| (range.at + at) as isize)
}
extern "C" fn cf_has(object: Id, range: Range, item: Id) -> bool {
    cf_index_of(object, range, item) >= 0
}

/// `kCFTypeSetCallBacks`.
static SET_OF_OBJECTS: [usize; 7] = [0; 7];
extern "C" fn cf_set_new(_: Id, _: isize, how: *const usize) -> Id {
    let new = objc::create(objc::class("NSMutableSet"), 0);
    kept::<List>(new).plain.set(how != SET_OF_OBJECTS.as_ptr());
    new
}
extern "C" fn cf_set_make(all: Id, at: *const Id, count: isize, how: *const usize) -> Id {
    let new = cf_set_new(all, count, how);
    for item in words_at(at, count.max(0) as usize) {
        cf_set_add(new, item);
    }
    new
}
extern "C" fn cf_set_add(object: Id, item: Id) {
    if place(object, item).is_none() {
        cf_add(object, item);
    }
}
extern "C" fn cf_set_put(object: Id, item: Id) {
    match place(object, item) {
        Some(at) => cf_set(object, at as isize, item),
        None => cf_add(object, item),
    }
}
extern "C" fn cf_set_remove(object: Id, item: Id) {
    if let Some(at) = place(object, item) {
        cf_replace(object, Range { at, count: 1 }, core::ptr::null(), 0);
    }
}
extern "C" fn cf_set_remove_all(object: Id) {
    let count = kept::<List>(object).items.borrow().len();
    cf_replace(object, Range { at: 0, count }, core::ptr::null(), 0);
}
extern "C" fn cf_set_has(object: Id, item: Id) -> bool {
    place(object, item).is_some()
}
extern "C" fn cf_set_get(object: Id, item: Id) -> Id {
    place(object, item).map_or(null_mut(), |at| items(object)[at])
}
extern "C" fn cf_set_give(object: Id, to: *mut Id) {
    for (n, item) in items(object).into_iter().enumerate() {
        put(to.wrapping_add(n), item);
    }
}
extern "C" fn cf_each(object: Id, does: extern "C" fn(Id, *mut u8), with: *mut u8) {
    for item in items(object) {
        does(item, with);
    }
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
        "_NSDataDeallocatorFree" | "_NSDataDeallocatorUnmap" | "_NSDataDeallocatorVM" => return deallocator(name),
        "_kCFTypeArrayCallBacks" => OF_OBJECTS.as_ptr().cast(),
        "_CFArrayCreate" => cf_make as *const (),
        "_CFArrayCreateMutable" => cf_new as *const (),
        "_CFArrayCreateCopy" => cf_copy as *const (),
        "_CFArrayCreateMutableCopy" => cf_mutable_copy as *const (),
        "_CFArrayAppendArray" => cf_add_all as *const (),
        "_CFArrayReplaceValues" => cf_replace as *const (),
        "_CFArrayInsertValueAtIndex" => cf_insert as *const (),
        "_CFArraySetValueAtIndex" => cf_set as *const (),
        "_CFArrayGetValues" => cf_give as *const (),
        "_CFArrayBSearchValues" => cf_search as *const (),
        "_CFArraySortValues" => cf_sort as *const (),
        "_CFArrayGetFirstIndexOfValue" => cf_index_of as *const (),
        "_CFArrayContainsValue" => cf_has as *const (),
        "_kCFTypeSetCallBacks" | "_kCFCopyStringSetCallBacks" => SET_OF_OBJECTS.as_ptr().cast(),
        "_CFSetCreate" => cf_set_make as *const (),
        "_CFSetCreateMutable" => cf_set_new as *const (),
        "_CFSetGetCount" => cf_count as *const (),
        "_CFSetAddValue" => cf_set_add as *const (),
        "_CFSetSetValue" => cf_set_put as *const (),
        "_CFSetRemoveValue" => cf_set_remove as *const (),
        "_CFSetRemoveAllValues" => cf_set_remove_all as *const (),
        "_CFSetContainsValue" => cf_set_has as *const (),
        "_CFSetGetValue" => cf_set_get as *const (),
        "_CFSetGetValues" => cf_set_give as *const (),
        "_CFSetApplyFunction" => cf_each as *const (),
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
