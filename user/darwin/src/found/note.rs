//! `NSNotificationCenter`, and telling who watches a value that it changed.

use alloc::{format, vec::Vec};
use core::{cell::RefCell, ptr::null_mut};

use super::{Held, alike, one_for_all, table, text};
use crate::{
    block,
    lock::Shared,
    objc::{self, Class, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
    raw::get,
};

#[derive(Default)]
struct Note {
    name: Held,
    object: Held,
    info: Held,
}
keeps!(Note);
/// Who is told what: by a message or a block, about which name and object.
#[derive(Clone, Copy)]
struct Told {
    who: Id,
    what: Sel,
    block: Id,
    name: Id,
    object: Id,
}
#[derive(Default)]
struct Center(RefCell<Vec<Told>>);
keeps!(Center);

pub const CLASSES: &[Own] = &[
    Own { name: "NSNotification", parent: "NSObject", keeps: keeping::<Note>(), does: does! {
        "name" name; "object" object; "userInfo" info; "initWithName:object:userInfo:" init; "copyWithZone:" super::copy_is_itself;
    }, class_does: does! { "notificationWithName:object:" new; "notificationWithName:object:userInfo:" new_with; } },
    Own { name: "NSNotificationCenter", parent: "NSObject", keeps: keeping::<Center>(), does: does! {
        "addObserver:selector:name:object:" add; "addObserverForName:object:queue:usingBlock:" add_block; "removeObserver:" remove; "removeObserver:name:object:" remove_one;
        "postNotification:" post; "postNotificationName:object:" post_name; "postNotificationName:object:userInfo:" post_with;
    }, class_does: does! { "defaultCenter" center; } },
];

extern "C" fn name(object: Id, _: Sel) -> Id {
    kept::<Note>(object).name.get()
}
extern "C" fn object(object: Id, _: Sel) -> Id {
    kept::<Note>(object).object.get()
}
extern "C" fn info(object: Id, _: Sel) -> Id {
    kept::<Note>(object).info.get()
}
extern "C" fn init(object: Id, _: Sel, name: Id, about: Id, info: Id) -> Id {
    let kept = kept::<Note>(object);
    kept.name.set(name);
    kept.object.set(about);
    kept.info.set(info);
    object
}
extern "C" fn new_with(class: Id, _: Sel, name: Id, about: Id, info: Id) -> Id {
    objc::autorelease(send!(send!(class, "alloc"), "initWithName:object:userInfo:", name, about, info))
}
extern "C" fn new(class: Id, sel: Sel, name: Id, about: Id) -> Id {
    new_with(class, sel, name, about, null_mut())
}
pub extern "C" fn center(_: Id, _: Sel) -> Id {
    one_for_all!("NSNotificationCenter")
}
extern "C" fn add(object: Id, _: Sel, who: Id, what: Sel, name: Id, about: Id) {
    // Who is told is not kept, as documented; the name is.
    kept::<Center>(object).0.borrow_mut().push(Told { who, what, block: null_mut(), name: objc::retain(name), object: about });
}
extern "C" fn add_block(object: Id, _: Sel, name: Id, about: Id, _: Id, what: Id) -> Id {
    let who = objc::autorelease(objc::new("NSObject"));
    // It is there until it is taken off.
    kept::<Center>(object).0.borrow_mut().push(Told { who: objc::retain(who), what: core::ptr::null(), block: block::copy(what), name: objc::retain(name), object: about });
    who
}
extern "C" fn remove(object: Id, sel: Sel, who: Id) {
    remove_one(object, sel, who, null_mut(), null_mut());
}
extern "C" fn remove_one(object: Id, _: Sel, who: Id, name: Id, about: Id) {
    let all = kept::<Center>(object).0.take();
    let (gone, stay): (Vec<Told>, Vec<Told>) = all.into_iter().partition(|one| one.who == who && (name.is_null() || alike(one.name, name)) && (about.is_null() || one.object == about));
    kept::<Center>(object).0.borrow_mut().extend(stay);
    for one in gone {
        objc::release(one.name);
        objc::release(one.block);
        if !one.block.is_null() {
            objc::release(one.who);
        }
    }
}
extern "C" fn post(object: Id, _: Sel, note: Id) {
    let (name, about) = (name(note, core::ptr::null()), kept::<Note>(note).object.get());
    let same = |one: &Told, other: &Told| one.who == other.who && one.what == other.what && one.block == other.block;
    let all: Vec<Told> = kept::<Center>(object).0.borrow().iter().copied().filter(|one| (one.name.is_null() || alike(one.name, name)) && (one.object.is_null() || one.object == about)).collect();
    for one in all {
        // One that was told before may have taken this off.
        if !kept::<Center>(object).0.borrow().iter().any(|there| same(there, &one)) {
            continue;
        }
        if one.block.is_null() {
            super::perform(one.who, one.what, one.what, note, null_mut());
        } else {
            block::call_with(one.block, note as usize);
        }
    }
}
extern "C" fn post_with(object: Id, sel: Sel, name: Id, about: Id, info: Id) {
    post(object, sel, new_with(objc::class("NSNotification").cast(), sel, name, about, info));
}
extern "C" fn post_name(object: Id, sel: Sel, name: Id, about: Id) {
    post_with(object, sel, name, about, null_mut());
}
/// Say something to all who want to know.
pub fn say(name: &str, about: Id) {
    objc::pooled(|| post_name(center(null_mut(), core::ptr::null()), core::ptr::null(), text::make(name), about));
}
pub fn say_with(name: &str, about: Id, info: Id) {
    post_with(center(null_mut(), core::ptr::null()), core::ptr::null(), text::make(name), about, info);
}

// Watching a value.

#[derive(Clone, Copy)]
struct Watch {
    of: usize,
    path: usize,
    who: usize,
    options: usize,
    with: usize,
    /// What it was before.
    old: usize,
}
static WATCHES: Shared<Vec<Watch>> = Shared::new(Vec::new());

fn of(object: Id, key: Id) -> Vec<Watch> {
    let all: Vec<Watch> = WATCHES.take().iter().copied().filter(|one| one.of == object as usize).collect();
    all.into_iter().filter(|one| alike(one.path as Id, key)).collect()
}
fn value(object: Id, key: Id) -> Id {
    let value = send!(object, "valueForKeyPath:", key);
    if value.is_null() { super::number::nothing() } else { value }
}
fn tell(one: Watch, before: Id, first: bool) {
    let mut change = alloc::vec![(text::make("kind"), super::number::whole(1))];
    if one.options & 1 != 0 {
        change.push((text::make("new"), value(one.of as Id, one.path as Id)));
    }
    if one.options & 2 != 0 && !first && !before.is_null() {
        change.push((text::make("old"), before));
    }
    send!(one.who as Id, "observeValueForKeyPath:ofObject:change:context:", one.path as Id, one.of as Id, table::make(&change), one.with; ());
}
pub extern "C" fn watch(object: Id, _: Sel, who: Id, path: Id, options: usize, with: usize) {
    let path = send!(path, "copy");
    let key = text::shown(path);
    let one = Watch { of: object as usize, path: path as usize, who: who as usize, options, with, old: 0 };
    WATCHES.take().push(one);
    listen(object, &key);
    if options & 4 != 0 {
        tell(one, null_mut(), true);
    }
}
pub extern "C" fn unwatch(object: Id, _: Sel, who: Id, path: Id) {
    let gone = of(object, path).into_iter().find(|one| one.who == who as usize);
    let Some(gone) = gone else {
        super::raise("NSRangeException", &format!("Cannot remove an observer {who:p} for the key path \"{}\" from {object:p} because it is not registered as an observer.", text::shown(path)))
    };
    let mut all = WATCHES.take();
    if let Some(at) = all.iter().position(|one| one.path == gone.path) {
        all.swap_remove(at);
    }
    drop(all);
    objc::release(gone.path as Id);
}
pub extern "C" fn will_change(object: Id, _: Sel, key: Id) {
    for one in of(object, key) {
        if one.options & 2 != 0 {
            let old = objc::retain(value(object, key));
            if let Some(there) = WATCHES.take().iter_mut().find(|there| there.path == one.path) {
                there.old = old as usize;
            }
        }
    }
}
pub extern "C" fn did_change(object: Id, _: Sel, key: Id) {
    for one in of(object, key) {
        if let Some(there) = WATCHES.take().iter_mut().find(|there| there.path == one.path) {
            there.old = 0;
        }
        tell(one, objc::autorelease(one.old as Id), false);
    }
}

/// So that a watched object tells by itself, it is of a class of its own from
/// then on, which has another one of the method that sets the value.
fn listen(object: Id, key: &str) {
    let mut letters = key.chars();
    let Some(first) = letters.next() else { return };
    let setter = objc::name(format!("set{}{}:", first.to_uppercase(), letters.as_str()).as_bytes());
    let class = objc::class_of(object);
    let Some(method) = objc::method_of(class, setter) else { return };
    let does = match method.takes() {
        b'f' | b'd' => set_real as *const (),
        b'{' => return,
        _ => set_word as *const (),
    };
    let name = objc::class_name(class);
    let own = if name.starts_with(PREFIX) {
        class
    } else {
        let own = format!("{PREFIX}{name}");
        let known = objc::class(&own);
        let own = if known.is_null() { objc::new_class(class, &own) } else { known };
        objc::add(own, sel!("class"), real_class as *const (), "#16@0:8");
        crate::raw::put(object.cast(), own);
        own
    };
    objc::add(own, setter, does, if does == set_real as *const () { "v24@0:8d16" } else { "v24@0:8@16" });
}
const PREFIX: &str = "NSKVONotifying_";
extern "C" fn real_class(object: Id, _: Sel) -> *mut Class {
    get(objc::class_of(object)).parent
}
fn around(object: Id, name: Sel, set: impl FnOnce(objc::Imp)) {
    let shown = objc::shown(name);
    let mut letters = shown.trim_end_matches(':').chars().skip(3);
    let key: alloc::string::String = letters.next().into_iter().flat_map(char::to_lowercase).chain(letters).collect();
    let key = text::make(&key);
    let parent = get(objc::class_of(object)).parent;
    send!(object, "willChangeValueForKey:", key; ());
    if let Some(does) = objc::find(parent, name) {
        set(does);
    }
    send!(object, "didChangeValueForKey:", key; ());
}
extern "C" fn set_word(object: Id, name: Sel, value: usize) {
    around(object, name, |does| {
        // SAFETY: the method takes one word.
        let does: extern "C" fn(Id, Sel, usize) = unsafe { core::mem::transmute(does) };
        does(object, name, value);
    });
}
/// A short one lies in the same register.
extern "C" fn set_real(object: Id, name: Sel, value: f64) {
    around(object, name, |does| {
        // SAFETY: the method takes one real number.
        let does: extern "C" fn(Id, Sel, f64) = unsafe { core::mem::transmute(does) };
        does(object, name, value);
    });
}
