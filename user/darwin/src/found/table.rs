//! `NSDictionary`, `NSMapTable`, `NSUserDefaults` and `CFDictionary`: what belongs
//! to what.

use alloc::{collections::BTreeMap, format, string::String, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
    sync::atomic::{AtomicBool, AtomicPtr, Ordering::Relaxed},
};

use super::{alike, bundle, files, list, number, one_for_all, raise, text};
use crate::{
    block,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
    raw::{self, get, put},
};

/// What is done with a key or a value.
#[derive(Clone, Copy, Default, PartialEq)]
enum How {
    /// An object, which this needs.
    #[default]
    Object,
    /// An object that others need: gone from here when they no longer do. What is kept is
    /// the place that holds it.
    Weak,
    /// An address, or a number.
    Plain,
}
/// When two keys are the same one.
#[derive(Clone, Copy, Default, PartialEq)]
enum Same {
    /// They say so.
    #[default]
    Equal,
    Address,
    /// C texts with the same letters.
    Text,
}
impl How {
    fn hold(self, one: Id) -> Id {
        match self {
            Self::Object => objc::retain(one),
            Self::Weak => objc::weak_new(one).cast(),
            Self::Plain => one,
        }
    }
    fn look(self, held: Id) -> Id {
        if self == Self::Weak { objc::weak_get(held.cast()) } else { held }
    }
    fn end(self, held: Id) {
        match self {
            Self::Object => objc::release(held),
            Self::Weak => objc::weak_end(held.cast()),
            Self::Plain => {}
        }
    }
}
#[derive(Default)]
struct Table {
    /// By what its key's `hash` says, those with the same one after the other.
    all: RefCell<BTreeMap<usize, Vec<(Id, Id)>>>,
    count: Cell<usize>,
    changed: Cell<usize>,
    /// How many there were when those that are gone were looked for.
    looked: Cell<usize>,
    keys: Cell<How>,
    values: Cell<How>,
    same: Cell<Same>,
    /// Whether keys are copied, as a dictionary's are.
    copies: Cell<bool>,
}
keeps!(Table);
impl Table {
    fn hash(&self, key: Id) -> usize {
        match self.same.get() {
            Same::Equal => send!(key, "hash"; usize),
            Same::Address => key as usize,
            Same::Text => raw::text(key).iter().fold(5381, |all, &byte| all.wrapping_mul(33) ^ usize::from(byte)),
        }
    }
    /// Whether what is held, if it is still there, is this one.
    fn same(&self, held: Id, key: Id) -> bool {
        let held = self.keys.get().look(held);
        held == key || match self.same.get() {
            Same::Equal => !held.is_null() && alike(held, key),
            Same::Address => false,
            Same::Text => !held.is_null() && raw::text(held) == raw::text(key),
        }
    }
    fn find_pair(&self, key: Id) -> Option<(Id, Id)> {
        if key.is_null() && self.same.get() != Same::Address {
            return None;
        }
        let near = self.all.borrow().get(&self.hash(key)).cloned()?;
        near.into_iter().find(|one| self.same(one.0, key)).map(|one| (self.keys.get().look(one.0), self.values.get().look(one.1)))
    }
    fn find(&self, key: Id) -> Option<Id> {
        self.find_pair(key).map(|pair| pair.1)
    }
    fn take(&self, key: Id) {
        if key.is_null() && self.same.get() != Same::Address {
            return;
        }
        let hash = self.hash(key);
        let near = self.all.borrow().get(&hash).cloned().unwrap_or_default();
        let Some(at) = near.iter().position(|one| self.same(one.0, key)) else { return };
        let old = {
            let mut all = self.all.borrow_mut();
            let Some(near) = all.get_mut(&hash) else { return };
            let old = near.remove(at);
            if near.is_empty() {
                all.remove(&hash);
            }
            old
        };
        self.count.set(self.count.get() - 1);
        self.touch();
        self.let_go(old);
    }
    fn let_go(&self, (key, value): (Id, Id)) {
        self.keys.get().end(key);
        self.values.get().end(value);
    }
    fn put(&self, key: Id, value: Id) {
        self.forget();
        let value = self.values.get().hold(value);
        let hash = self.hash(key);
        let near = self.all.borrow().get(&hash).cloned().unwrap_or_default();
        let known = near.iter().position(|one| self.same(one.0, key));
        if let Some(at) = known {
            let old = self.all.borrow_mut().get_mut(&hash).map(|near| core::mem::replace(&mut near[at].1, value));
            if let Some(old) = old {
                self.values.get().end(old);
            }
            return;
        }
        let key = if self.copies.get() && self.keys.get() == How::Object { send!(key, "copy") } else { self.keys.get().hold(key) };
        self.all.borrow_mut().entry(hash).or_default().push((key, value));
        self.count.set(self.count.get() + 1);
        self.touch();
    }
    /// Those whose key or value is gone are no longer there, once there are twice as many as
    /// at the last look.
    fn forget(&self) {
        let (weak_keys, weak_values) = (self.keys.get() == How::Weak, self.values.get() == How::Weak);
        if !weak_keys && !weak_values || self.count.get() < self.looked.get() * 2 + 8 {
            return;
        }
        let mut gone = Vec::new();
        self.all.borrow_mut().retain(|_, near| {
            near.retain(|&(key, value)| {
                let stays = !(weak_keys && How::Weak.look(key).is_null() || weak_values && How::Weak.look(value).is_null());
                if !stays {
                    gone.push((key, value));
                }
                stays
            });
            !near.is_empty()
        });
        self.count.set(self.count.get() - gone.len());
        self.looked.set(self.count.get());
        for pair in gone {
            self.let_go(pair);
        }
    }
    fn touch(&self) {
        self.changed.set(self.changed.get() + 1);
    }
    fn pairs(&self) -> Vec<(Id, Id)> {
        let (keys, values) = (self.keys.get(), self.values.get());
        let all: Vec<(Id, Id)> = self.all.borrow().values().flatten().copied().collect();
        // What was held weakly may be gone.
        let is_there = |&(key, value): &(Id, Id)| (keys != How::Weak || !key.is_null()) && (values != How::Weak || !value.is_null());
        all.into_iter().map(|(key, value)| (keys.look(key), values.look(value))).filter(is_there).collect()
    }
    fn clear(&self) {
        let all = self.all.take();
        self.count.set(0);
        self.touch();
        for pair in all.into_values().flatten() {
            self.let_go(pair);
        }
    }
}
impl Drop for Table {
    fn drop(&mut self) {
        self.clear();
    }
}

pub const CLASSES: &[Own] = &[
    Own { name: "NSDictionary", parent: "NSObject", keeps: keeping::<Table>(), does: does! {
        "count" count; "objectForKey:" value; "objectForKeyedSubscript:" value_at; "valueForKey:" value_for; "allKeys" keys; "allValues" values; "keyEnumerator" walk_keys; "objectEnumerator" walk_values;
        "initWithObjects:forKeys:count:" init_items; "initWithObjects:forKeys:" init_lists; "initWithDictionary:" init_table; "initWithObjectsAndKeys:" init_these;
        "isEqual:" is_equal; "isEqualToDictionary:" is_equal; "hash" how_many; "copyWithZone:" copy; "mutableCopyWithZone:" mutable_copy; "description" description;
        "countByEnumeratingWithState:objects:count:" go_through; "enumerateKeysAndObjectsUsingBlock:" each; "allKeysForObject:" keys_of; "keysSortedByValueUsingSelector:" keys_sorted;
        "initWithContentsOfFile:" init_file; "initWithContentsOfURL:" init_url; "writeToFile:atomically:" write_file; "writeToURL:atomically:" write_url;
    }, class_does: does! {
        "dictionary" new; "dictionaryWithObject:forKey:" new_one; "dictionaryWithObjects:forKeys:count:" new_items; "dictionaryWithObjects:forKeys:" new_lists;
        "dictionaryWithDictionary:" new_table; "dictionaryWithObjectsAndKeys:" new_these; "dictionaryWithContentsOfFile:" new_file; "dictionaryWithContentsOfURL:" new_url;
    } },
    Own { name: "NSMutableDictionary", parent: "NSDictionary", keeps: None, does: does! {
        "initWithCapacity:" start; "setObject:forKey:" set; "setObject:forKeyedSubscript:" set; "setValue:forKey:" set; "removeObjectForKey:" remove; "removeAllObjects" clear;
        "addEntriesFromDictionary:" add_all; "removeObjectsForKeys:" remove_these; "setDictionary:" set_all;
    }, class_does: does! { "dictionaryWithCapacity:" new; } },
    Own { name: "NSMapTable", parent: "NSObject", keeps: keeping::<Table>(), does: does! {
        "initWithKeyOptions:valueOptions:capacity:" map_init; "count" count; "objectForKey:" value; "setObject:forKey:" map_set; "removeObjectForKey:" remove; "removeAllObjects" clear;
        "keyEnumerator" walk_keys; "objectEnumerator" walk_values; "countByEnumeratingWithState:objects:count:" go_through;
    }, class_does: does! {
        "strongToStrongObjectsMapTable" map_strong; "mapTableWithStrongToStrongObjects" map_strong; "weakToStrongObjectsMapTable" map_weak_keys; "strongToWeakObjectsMapTable" map_weak_values; "weakToWeakObjectsMapTable" map_weak;
        "mapTableWithKeyOptions:valueOptions:" map_new;
    } },
    Own { name: "NSHashTable", parent: "NSObject", keeps: keeping::<Table>(), does: does! {
        "initWithOptions:capacity:" hashes_init; "count" count; "addObject:" hashes_add; "removeObject:" remove; "removeAllObjects" clear; "containsObject:" hashes_have; "member:" hashes_member;
        "anyObject" hashes_any; "allObjects" hashes_all; "setRepresentation" hashes_set; "objectEnumerator" walk_keys; "countByEnumeratingWithState:objects:count:" go_through; "unionHashTable:" hashes_union;
        "minusHashTable:" hashes_minus; "intersectHashTable:" hashes_keep; "intersectsHashTable:" hashes_meet; "isSubsetOfHashTable:" hashes_part; "copyWithZone:" hashes_copy;
    }, class_does: does! { "weakObjectsHashTable" hashes_weak; "hashTableWithWeakObjects" hashes_weak; "hashTableWithOptions:" hashes_new; } },
    Own { name: "NSUserDefaults", parent: "NSObject", keeps: keeping::<Table>(), does: does! {
        "init" block::same; "initWithSuiteName:" block::same; "objectForKey:" chosen; "valueForKey:" chosen; "stringForKey:" chosen_text; "arrayForKey:" chosen; "stringArrayForKey:" chosen; "dictionaryForKey:" chosen; "dataForKey:" chosen;
        "setObject:forKey:" choose; "setValue:forKey:" choose; "removeObjectForKey:" unchoose; "integerForKey:" whole; "dictionaryRepresentation" all_chosen;
        "boolForKey:" truth; "doubleForKey:" real; "floatForKey:" short_real; "setInteger:forKey:" set_whole; "setBool:forKey:" set_truth; "setDouble:forKey:" set_real; "setFloat:forKey:" set_short_real;
        "registerDefaults:" register; "synchronize" keep;
    }, class_does: does! { "standardUserDefaults" defaults; } },
];

/// Of a new dictionary: its keys are copies.
fn start_it(object: Id) -> &'static Table {
    let table = kept::<Table>(object);
    table.copies.set(true);
    table
}
extern "C" fn start(object: Id, _: Sel, _: usize) -> Id {
    start_it(object);
    object
}
fn is_own(object: Id) -> bool {
    objc::answers_itself(object, sel!("objectForKey:"), value as *const ()) && objc::is_kind(object, objc::class("NSDictionary"))
}
/// What stands in for a dictionary of the program's own kind while it is changed; what
/// came of it is told to the program's own by the two messages that change every one.
struct StandIn {
    object: Id,
    /// The program's own, and what was in it.
    own: Option<(Id, Vec<(Id, Id)>)>,
}
impl StandIn {
    fn new(object: Id) -> Self {
        if !is_own(object) {
            return Self { object, own: None };
        }
        Self { object: mutable_copy(object, core::ptr::null(), 0), own: Some((object, pairs(object))) }
    }
}
impl Drop for StandIn {
    fn drop(&mut self) {
        let Some((own, before)) = self.own.take() else { return };
        let after = kept::<Table>(self.object);
        for &(key, _) in before.iter().filter(|one| after.find(one.0).is_none()) {
            send!(own, "removeObjectForKey:", key; ());
        }
        for (key, value) in after.pairs() {
            if !before.iter().any(|one| one.1 == value && alike(one.0, key)) {
                send!(own, "setObject:forKey:", value, key; ());
            }
        }
        objc::release(self.object);
    }
}
macro_rules! through {
    ($object:ident) => {
        let stand_in = StandIn::new($object);
        let $object = stand_in.object;
    };
}
pub fn pairs(object: Id) -> Vec<(Id, Id)> {
    if is_own(object) {
        // The program's own kind of dictionary.
        let walk = send!(object, "keyEnumerator");
        let keys = (0..send!(object, "count"; usize)).map(|_| send!(walk, "nextObject")).take_while(|key| !key.is_null());
        return keys.map(|key| (key, send!(object, "objectForKey:", key))).collect();
    }
    if object.is_null() { Vec::new() } else { kept::<Table>(object).pairs() }
}
fn fill(object: Id, all: impl IntoIterator<Item = (Id, Id)>) -> Id {
    let table = start_it(object);
    for (key, value) in all {
        if key.is_null() || value.is_null() {
            raise("NSInvalidArgumentException", &format!("*** -[{} initWithObjects:forKeys:count:]: attempt to insert nil object", objc::class_name(objc::class_of(object))));
        }
        table.put(key, value);
    }
    object
}
/// Of keys and values.
pub fn make(all: &[(Id, Id)]) -> Id {
    objc::autorelease(fill(objc::create(objc::class("NSDictionary"), 0), all.iter().copied()))
}
pub fn get_value(object: Id, key: &str) -> Id {
    if object.is_null() { object } else { send!(object, "objectForKey:", text::make(key)) }
}
fn new_with(class: Id, all: impl IntoIterator<Item = (Id, Id)>) -> Id {
    objc::autorelease(fill(send!(class, "alloc"), all))
}
fn at(values: *const Id, keys: *const Id, count: usize) -> impl Iterator<Item = (Id, Id)> {
    (0..count).map(move |n| (get(keys.wrapping_add(n)), get(values.wrapping_add(n))))
}
extern "C" fn new(class: Id, _: Sel) -> Id {
    new_with(class, [])
}
extern "C" fn new_one(class: Id, _: Sel, value: Id, key: Id) -> Id {
    new_with(class, [(key, value)])
}
extern "C" fn new_items(class: Id, _: Sel, values: *const Id, keys: *const Id, count: usize) -> Id {
    new_with(class, at(values, keys, count))
}
extern "C" fn new_lists(class: Id, _: Sel, values: Id, keys: Id) -> Id {
    new_with(class, list::items(keys).into_iter().zip(list::items(values)))
}
extern "C" fn new_table(class: Id, _: Sel, other: Id) -> Id {
    new_with(class, pairs(other))
}
extern "C" fn init_items(object: Id, _: Sel, values: *const Id, keys: *const Id, count: usize) -> Id {
    fill(object, at(values, keys, count))
}
extern "C" fn init_lists(object: Id, _: Sel, values: Id, keys: Id) -> Id {
    fill(object, list::items(keys).into_iter().zip(list::items(values)))
}
extern "C" fn init_table(object: Id, _: Sel, other: Id) -> Id {
    fill(object, pairs(other))
}
text::with_words! {
    new_these new_these_words 3 "rcx";
    init_these init_these_words 3 "rcx";
}
fn in_twos(all: Vec<Id>) -> Vec<(Id, Id)> {
    all.chunks_exact(2).map(|two| (two[1], two[0])).collect()
}
extern "C" fn new_these_words(class: Id, _: Sel, first: Id, words: *mut crate::stdio::Rest) -> Id {
    new_with(class, in_twos(list::words_until_null(first, words)))
}
extern "C" fn init_these_words(object: Id, _: Sel, first: Id, words: *mut crate::stdio::Rest) -> Id {
    fill(object, in_twos(list::words_until_null(first, words)))
}

extern "C" fn count(object: Id, _: Sel) -> usize {
    kept::<Table>(object).count.get()
}
/// As many as it says it has, whoever keeps them.
extern "C" fn how_many(object: Id, _: Sel) -> usize {
    send!(object, "count"; usize)
}
extern "C" fn value_at(object: Id, _: Sel, key: Id) -> Id {
    send!(object, "objectForKey:", key)
}
extern "C" fn value(object: Id, _: Sel, key: Id) -> Id {
    kept::<Table>(object).find(key).unwrap_or(null_mut())
}
extern "C" fn value_for(object: Id, name: Sel, key: Id) -> Id {
    if text::shown(key).starts_with('@') { super::value_for(object, name, text::make(&text::shown(key)[1..])) } else { send!(object, "objectForKey:", key) }
}
fn all_keys(object: Id) -> Vec<Id> {
    pairs(object).into_iter().map(|pair| pair.0).collect()
}
fn all_values(object: Id) -> Vec<Id> {
    pairs(object).into_iter().map(|pair| pair.1).collect()
}
extern "C" fn keys(object: Id, _: Sel) -> Id {
    list::make(&all_keys(object))
}
extern "C" fn values(object: Id, _: Sel) -> Id {
    list::make(&all_values(object))
}
extern "C" fn walk_keys(object: Id, _: Sel) -> Id {
    list::new_walk(all_keys(object))
}
extern "C" fn walk_values(object: Id, _: Sel) -> Id {
    list::new_walk(all_values(object))
}
extern "C" fn keys_of(object: Id, _: Sel, value: Id) -> Id {
    let all: Vec<Id> = pairs(object).into_iter().filter(|pair| alike(pair.1, value)).map(|pair| pair.0).collect();
    list::make(&all)
}
extern "C" fn keys_sorted(object: Id, name: Sel, how: Sel) -> Id {
    let mut all = pairs(object);
    all.sort_by(|a, b| (super::perform(a.1, name, how, b.1, null_mut()) as isize as i32).cmp(&0));
    let all: Vec<Id> = all.into_iter().map(|pair| pair.0).collect();
    list::make(&all)
}
extern "C" fn is_equal(object: Id, _: Sel, other: Id) -> bool {
    objc::is_kind(other, objc::class("NSDictionary")) && send!(object, "count"; usize) == send!(other, "count"; usize) && pairs(object).into_iter().all(|(key, one)| alike(one, send!(other, "objectForKey:", key)))
}
extern "C" fn copy(object: Id, _: Sel, _: usize) -> Id {
    objc::retain(make(&pairs(object)))
}
extern "C" fn mutable_copy(object: Id, _: Sel, _: usize) -> Id {
    fill(objc::create(objc::class("NSMutableDictionary"), 0), pairs(object))
}
extern "C" fn description(object: Id, _: Sel) -> Id {
    let mut all: Vec<String> = pairs(object).into_iter().map(|(key, value)| format!("    {} = {};\n", list::shown_inside(key), list::shown_inside(value))).collect();
    all.sort();
    text::make(&format!("{{\n{}}}", all.concat()))
}
extern "C" fn go_through(object: Id, _: Sel, state: *mut u8, room: *mut Id, most: usize) -> usize {
    list::go_on(state, room, most, &all_keys(object), kept::<Table>(object).changed.as_ptr())
}
extern "C" fn each(object: Id, _: Sel, what: Id) {
    let mut stop = false;
    for (key, value) in pairs(object) {
        block::call_three(what, key as usize, value as usize, &raw mut stop as usize);
        if stop {
            break;
        }
    }
}

extern "C" fn set(object: Id, name: Sel, value: Id, key: Id) {
    if name != sel!("setObject:forKey:") && is_own(object) {
        return if value.is_null() { send!(object, "removeObjectForKey:", key; ()) } else { send!(object, "setObject:forKey:", value, key; ()) };
    }
    if value.is_null() && name != sel!("setObject:forKey:") {
        return remove(object, name, key);
    }
    if key.is_null() || value.is_null() {
        raise("NSInvalidArgumentException", &format!("*** -[{} {}]: {} cannot be nil", objc::class_name(objc::class_of(object)), objc::shown(name), if key.is_null() { "key" } else { "object" }));
    }
    start_it(object).put(key, value);
}
extern "C" fn remove(object: Id, _: Sel, key: Id) {
    kept::<Table>(object).take(key);
}
extern "C" fn clear(object: Id, _: Sel) {
    through!(object);
    kept::<Table>(object).clear();
}
extern "C" fn add_all(object: Id, _: Sel, other: Id) {
    through!(object);
    fill(object, pairs(other));
}
extern "C" fn set_all(object: Id, name: Sel, other: Id) {
    through!(object);
    let all = objc::retain(make(&pairs(other)));
    clear(object, name);
    fill(object, pairs(all));
    objc::release(all);
}
extern "C" fn remove_these(object: Id, name: Sel, keys: Id) {
    through!(object);
    for key in list::items(keys) {
        remove(object, name, key);
    }
}

// Tables that say how they hold what is in them.

fn how(options: usize) -> How {
    match (options & 0xff, options >> 8 & 7) {
        // Objects, by what they say or by their address.
        (0, 0 | 2) => How::Object,
        (1 | 5, 0 | 2) => How::Weak,
        _ => How::Plain,
    }
}
fn same(options: usize) -> Same {
    match (how(options), options >> 8 & 7) {
        (_, 3) => Same::Text,
        (How::Object | How::Weak, 0) => Same::Equal,
        _ => Same::Address,
    }
}
extern "C" fn map_init(object: Id, _: Sel, keys: usize, values: usize, _: usize) -> Id {
    let table = kept::<Table>(object);
    table.keys.set(how(keys));
    table.values.set(how(values));
    table.same.set(same(keys));
    object
}
extern "C" fn map_new(class: Id, name: Sel, keys: usize, values: usize) -> Id {
    objc::autorelease(map_init(send!(class, "alloc"), name, keys, values, 0))
}
extern "C" fn map_strong(class: Id, name: Sel) -> Id {
    map_new(class, name, 0, 0)
}
extern "C" fn map_weak_keys(class: Id, name: Sel) -> Id {
    map_new(class, name, 5, 0)
}
extern "C" fn map_weak_values(class: Id, name: Sel) -> Id {
    map_new(class, name, 0, 5)
}
extern "C" fn map_weak(class: Id, name: Sel) -> Id {
    map_new(class, name, 5, 5)
}
// The same without values.

extern "C" fn hashes_init(object: Id, name: Sel, options: usize, _: usize) -> Id {
    map_init(object, name, options, 0x502, 0)
}
extern "C" fn hashes_new(class: Id, name: Sel, options: usize) -> Id {
    objc::autorelease(hashes_init(send!(class, "alloc"), name, options, 0))
}
extern "C" fn hashes_weak(class: Id, name: Sel) -> Id {
    hashes_new(class, name, 5)
}
extern "C" fn hashes_add(object: Id, _: Sel, item: Id) {
    let table = kept::<Table>(object);
    if !item.is_null() && table.find_pair(item).is_none() {
        table.put(item, null_mut());
    }
}
extern "C" fn hashes_member(object: Id, _: Sel, item: Id) -> Id {
    kept::<Table>(object).find_pair(item).map_or(null_mut(), |pair| pair.0)
}
extern "C" fn hashes_have(object: Id, name: Sel, item: Id) -> bool {
    !hashes_member(object, name, item).is_null()
}
extern "C" fn hashes_any(object: Id, _: Sel) -> Id {
    all_keys(object).first().copied().unwrap_or(null_mut())
}
extern "C" fn hashes_all(object: Id, _: Sel) -> Id {
    list::make(&all_keys(object))
}
extern "C" fn hashes_set(object: Id, name: Sel) -> Id {
    send!(objc::class("NSSet").cast(), "setWithArray:", hashes_all(object, name))
}
extern "C" fn hashes_union(object: Id, name: Sel, other: Id) {
    for item in all_keys(other) {
        hashes_add(object, name, item);
    }
}
extern "C" fn hashes_minus(object: Id, _: Sel, other: Id) {
    for item in all_keys(other) {
        kept::<Table>(object).take(item);
    }
}
extern "C" fn hashes_keep(object: Id, name: Sel, other: Id) {
    for item in all_keys(object) {
        if !hashes_have(other, name, item) {
            kept::<Table>(object).take(item);
        }
    }
}
extern "C" fn hashes_meet(object: Id, name: Sel, other: Id) -> bool {
    all_keys(object).into_iter().any(|item| hashes_have(other, name, item))
}
extern "C" fn hashes_part(object: Id, name: Sel, other: Id) -> bool {
    all_keys(object).into_iter().all(|item| hashes_have(other, name, item))
}
extern "C" fn hashes_copy(object: Id, name: Sel, _: usize) -> Id {
    let new = objc::new("NSHashTable");
    let (from, to) = (kept::<Table>(object), kept::<Table>(new));
    to.keys.set(from.keys.get());
    to.values.set(from.values.get());
    to.same.set(from.same.get());
    hashes_union(new, name, object);
    new
}
extern "C" fn map_set(object: Id, _: Sel, value: Id, key: Id) {
    kept::<Table>(object).put(key, value);
}
fn found(object: Id, key: Id) -> Option<Id> {
    if is_own(object) { Some(send!(object, "objectForKey:", key)).filter(|one| !one.is_null()) } else { kept::<Table>(object).find(key) }
}
extern "C" fn map_get(object: Id, key: Id) -> Id {
    found(object, key).unwrap_or(null_mut())
}
extern "C" fn map_insert(object: Id, key: Id, value: Id) {
    through!(object);
    kept::<Table>(object).put(key, value);
}
extern "C" fn map_remove(object: Id, key: Id) {
    through!(object);
    kept::<Table>(object).take(key);
}
extern "C" fn map_reset(object: Id) {
    through!(object);
    kept::<Table>(object).clear();
}
extern "C" fn map_count(object: Id) -> usize {
    if is_own(object) { how_many(object, core::ptr::null()) } else { kept::<Table>(object).count.get() }
}
/// What goes through one: a list of all there was, how far, and nothing.
#[repr(C)]
#[derive(Clone, Copy)]
struct Enumerator {
    all: usize,
    at: usize,
    count: usize,
}
extern "C" fn map_go(object: Id) -> Enumerator {
    let all: Vec<Id> = pairs(object).into_iter().flat_map(|(key, value)| [key, value]).collect();
    let bytes: Vec<u8> = all.iter().flat_map(|&one| (one as usize).to_le_bytes()).collect();
    Enumerator { all: objc::retain(list::data(bytes)) as usize, at: 0, count: all.len() }
}
extern "C" fn map_next(walk: *mut Enumerator, key: *mut Id, value: *mut Id) -> bool {
    let Enumerator { all, at, count } = get(walk);
    if at >= count {
        return false;
    }
    let word = |n: usize| get(list::pointer(all as Id).cast::<Id>().wrapping_add(n));
    crate::raw::maybe(key, word(at));
    crate::raw::maybe(value, word(at + 1));
    put(walk, Enumerator { all, at: at + 2, count });
    true
}
extern "C" fn map_end(walk: *mut Enumerator) {
    let all = get(walk).all;
    objc::release(all as Id);
    put(walk, Enumerator { all: 0, at: 0, count: 0 });
}

// Lists in files.

extern "C" fn init_file(object: Id, _: Sel, path: Id) -> Id {
    let found = bundle::from_file(&text::shown(path), "NSDictionary");
    if found.is_null() {
        objc::release(object);
        return found;
    }
    fill(object, pairs(found))
}
extern "C" fn init_url(object: Id, name: Sel, url: Id) -> Id {
    init_file(object, name, text::make(&files::path_of(url)))
}
extern "C" fn new_file(class: Id, name: Sel, path: Id) -> Id {
    let new = init_file(send!(class, "alloc"), name, path);
    if new.is_null() { new } else { objc::autorelease(new) }
}
extern "C" fn new_url(class: Id, name: Sel, url: Id) -> Id {
    new_file(class, name, text::make(&files::path_of(url)))
}
extern "C" fn write_file(object: Id, _: Sel, path: Id, _: bool) -> bool {
    bundle::to_file(object, &text::shown(path))
}
extern "C" fn write_url(object: Id, _: Sel, url: Id, _: bool) -> bool {
    bundle::to_file(object, &files::path_of(url))
}

// What the person chose. What a program says is so until they choose is no choice of
// theirs, and is not kept.

fn registered() -> Id {
    static PLACE: AtomicPtr<u8> = AtomicPtr::new(null_mut());
    super::only("NSMutableDictionary", &PLACE)
}
static ASKED: AtomicBool = AtomicBool::new(false);
/// At the end of the program, if it asked for them at all.
pub fn keep_chosen() {
    if ASKED.load(Relaxed) {
        keep(defaults(null_mut(), core::ptr::null()), core::ptr::null());
    }
}
extern "C" fn keep(object: Id, _: Sel) -> bool {
    bundle::keep(make(&pairs(object)))
}
extern "C" fn chosen(object: Id, name: Sel, key: Id) -> Id {
    let own = value(object, name, key);
    if own.is_null() { value(registered(), name, key) } else { own }
}
extern "C" fn chosen_text(object: Id, name: Sel, key: Id) -> Id {
    let found = chosen(object, name, key);
    if !found.is_null() && objc::is_kind(found, objc::class("NSNumber")) { send!(found, "stringValue") } else { found }
}
extern "C" fn choose(object: Id, name: Sel, value: Id, key: Id) {
    set(object, name, value, key);
    bundle::changed();
}
extern "C" fn unchoose(object: Id, name: Sel, key: Id) {
    remove(object, name, key);
    bundle::changed();
}
extern "C" fn all_chosen(object: Id, _: Sel) -> Id {
    let all = objc::autorelease(objc::create(objc::class("NSMutableDictionary"), 0));
    fill(all, pairs(registered()));
    fill(all, pairs(object))
}

extern "C" fn defaults(_: Id, _: Sel) -> Id {
    let one = one_for_all!("NSUserDefaults");
    if !ASKED.swap(true, Relaxed) {
        fill(one, pairs(bundle::chosen()));
    }
    one
}
extern "C" fn whole(object: Id, name: Sel, key: Id) -> i64 {
    let found = chosen(object, name, key);
    if found.is_null() { 0 } else { send!(found, "longLongValue"; i64) }
}
extern "C" fn truth(object: Id, name: Sel, key: Id) -> bool {
    let found = chosen(object, name, key);
    !found.is_null() && send!(found, "boolValue"; bool)
}
extern "C" fn real(object: Id, name: Sel, key: Id) -> f64 {
    let found = chosen(object, name, key);
    if found.is_null() { 0. } else { send!(found, "doubleValue"; f64) }
}
extern "C" fn short_real(object: Id, name: Sel, key: Id) -> f32 {
    real(object, name, key) as f32
}
extern "C" fn set_whole(object: Id, name: Sel, value: i64, key: Id) {
    choose(object, name, number::whole(value), key);
}
extern "C" fn set_truth(object: Id, name: Sel, value: bool, key: Id) {
    choose(object, name, number::truth(value), key);
}
extern "C" fn set_real(object: Id, name: Sel, value: f64, key: Id) {
    choose(object, name, number::real(value), key);
}
extern "C" fn set_short_real(object: Id, name: Sel, value: f32, key: Id) {
    choose(object, name, number::real(value.into()), key);
}
extern "C" fn register(_: Id, _: Sel, table: Id) {
    fill(registered(), pairs(table));
}

// Core Foundation.

static OF_OBJECTS: [usize; 6] = [0; 6];
extern "C" fn cf_new(_: Id, _: isize, keys: *const usize, values: *const usize) -> Id {
    let new = objc::create(objc::class("NSMutableDictionary"), 0);
    let table = kept::<Table>(new);
    let how = |at: *const usize| if at.is_null() { How::Plain } else { How::Object };
    table.keys.set(how(keys));
    table.values.set(how(values));
    new
}
extern "C" fn cf_make(all: Id, keys: *const Id, values: *const Id, count: isize, for_keys: *const usize, for_values: *const usize) -> Id {
    let new = cf_new(all, count, for_keys, for_values);
    for (key, value) in at(values, keys, count.max(0) as usize) {
        kept::<Table>(new).put(key, value);
    }
    new
}
extern "C" fn cf_add(object: Id, key: Id, value: Id) {
    through!(object);
    let table = kept::<Table>(object);
    if table.find(key).is_none() {
        table.put(key, value);
    }
}
extern "C" fn cf_has(object: Id, key: Id) -> bool {
    found(object, key).is_some()
}
extern "C" fn cf_find(object: Id, key: Id, to: *mut Id) -> bool {
    let found = found(object, key);
    if let Some(found) = found {
        crate::raw::maybe(to, found);
    }
    found.is_some()
}
extern "C" fn cf_copy(_: Id, object: Id) -> Id {
    copy(object, core::ptr::null(), 0)
}
extern "C" fn cf_mutable_copy(_: Id, _: isize, object: Id) -> Id {
    mutable_copy(object, core::ptr::null(), 0)
}

pub fn find_name(name: &str) -> Option<*const ()> {
    Some(match name {
        "_kCFTypeDictionaryKeyCallBacks" | "_kCFCopyStringDictionaryKeyCallBacks" | "_kCFTypeDictionaryValueCallBacks" => OF_OBJECTS.as_ptr().cast(),
        "_CFDictionaryCreate" => cf_make as *const (),
        "_CFDictionaryCreateMutable" => cf_new as *const (),
        "_CFDictionaryCreateCopy" => cf_copy as *const (),
        "_CFDictionaryCreateMutableCopy" => cf_mutable_copy as *const (),
        "_CFDictionaryAddValue" => cf_add as *const (),
        "_CFDictionarySetValue" | "_NSMapInsert" => map_insert as *const (),
        "_CFDictionaryGetValue" | "_NSMapGet" => map_get as *const (),
        "_CFDictionaryGetValueIfPresent" => cf_find as *const (),
        "_CFDictionaryContainsKey" => cf_has as *const (),
        "_CFDictionaryRemoveValue" | "_NSMapRemove" => map_remove as *const (),
        "_CFDictionaryRemoveAllValues" | "_NSResetMapTable" => map_reset as *const (),
        "_CFDictionaryGetCount" | "_NSCountMapTable" => map_count as *const (),
        "_NSEnumerateMapTable" => map_go as *const (),
        "_NSNextMapEnumeratorPair" => map_next as *const (),
        "_NSEndMapTableEnumeration" => map_end as *const (),
        _ => return None,
    })
}
