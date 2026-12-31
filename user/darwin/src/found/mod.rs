//! Foundation: what every program for macOS with Objective-C stands on
//! (ADR-0560). Names and what they do are as Apple documents them.
//!
//! Core Foundation's objects are the same ones.

use alloc::{format, string::String, vec::Vec};
use core::{cell::Cell, ptr::null_mut};

use crate::{
    block,
    objc::{self, Class, Id, Imp, Own, Protocol, Sel, does, keeping, keeps, kept, sel, send},
    parts,
    raw::{self, get, put},
    say, thread,
};

pub mod address;
pub mod archive;
pub mod bundle;
pub mod calendar;
pub mod dates;
pub mod decimal;
pub mod files;
pub mod invoke;
pub mod list;
pub mod more;
pub mod undo;
pub mod units;
pub mod xml;
pub mod work;
pub mod task;
pub mod note;
pub mod number;
pub mod pattern;
pub mod reading;
pub mod run;
pub mod sets;
pub mod styled;
pub mod table;
pub mod text;

pub use text::{make as text_id, shown as text_of};

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Range {
    pub at: usize,
    pub count: usize,
}
impl Range {
    pub fn end(self) -> usize {
        self.at.saturating_add(self.count)
    }
    pub fn all(self) -> core::ops::Range<usize> {
        self.at..self.end()
    }
}
pub const NOT_FOUND: usize = isize::MAX as usize;

pub const CLASSES: &[Own] = &[
    Own {
        name: "NSObject", parent: "", keeps: None,
        does: does! {
            "init" block::same; "dealloc" objc::plain_dealloc; "retain" objc::plain_retain; "release" objc::plain_release; "autorelease" objc::plain_autorelease;
            "retainCount" objc::plain_count; "class" class; "superclass" parent; "self" block::same; "zone" zone;
            "copy" copy; "mutableCopy" mutable_copy; "isEqual:" same_one; "hash" hash; "isEqualTo:" same_order::<{ 1 << 1 }>; "isLessThan:" same_order::<1>; "isLessThanOrEqualTo:" same_order::<3>; "isGreaterThan:" same_order::<4>;
            "isGreaterThanOrEqualTo:" same_order::<6>; "isNotEqualTo:" same_order::<5>;
            "description" description; "debugDescription" debug_description; "isKindOfClass:" is_kind; "isMemberOfClass:" is_member;
            "conformsToProtocol:" conforms; "respondsToSelector:" responds; "methodForSelector:" does_for; "isProxy" no;
            "performSelector:" perform; "performSelector:withObject:" perform; "performSelector:withObject:withObject:" perform;
            "performSelector:withObject:afterDelay:" run::perform_later; "performSelector:withObject:afterDelay:inModes:" run::perform_later;
            "performSelectorOnMainThread:withObject:waitUntilDone:" run::perform_on_main; "performSelectorOnMainThread:withObject:waitUntilDone:modes:" run::perform_on_main;
            "performSelectorInBackground:withObject:" run::perform_behind;
            "doesNotRecognizeSelector:" not_known; "valueForKey:" value_for; "setValue:forKey:" set_value_for; "valueForKeyPath:" value_for_path;
            "setValue:forKeyPath:" set_value_for; "valueForUndefinedKey:" no_value; "setValue:forUndefinedKey:" no_place;
            "willChangeValueForKey:" note::will_change; "didChangeValueForKey:" note::did_change;
            "addObserver:forKeyPath:options:context:" note::watch; "removeObserver:forKeyPath:" note::unwatch; "removeObserver:forKeyPath:context:" note::unwatch;
        },
        class_does: does! {
            "alloc" alloc; "allocWithZone:" alloc_in; "new" new; "class" block::same; "superclass" class_parent; "initialize" block::nothing;
            "instancesRespondToSelector:" instances_respond; "instanceMethodForSelector:" instances_do; "resolveInstanceMethod:" no; "resolveClassMethod:" no;
            "conformsToProtocol:" class_conforms; "isSubclassOfClass:" is_below; "description" class_description; "hash" hash;
            "cancelPreviousPerformRequestsWithTarget:" run::cancel_all; "cancelPreviousPerformRequestsWithTarget:selector:object:" run::cancel;
            "automaticallyNotifiesObserversForKey:" yes; "exposeBinding:" ignore;
        },
    },
    Own { name: "Protocol", parent: "NSObject", keeps: None, does: does! { "retain" block::same; "release" block::nothing; "retainCount" block::many; }, class_does: &[] },
    Own { name: "NSAutoreleasePool", parent: "NSObject", keeps: keeping::<Pool>(), does: does! {
        "init" pool_init; "drain" pool_drain; "release" pool_drain; "retain" block::same; "autorelease" block::same;
    }, class_does: does! { "addObject:" pool_add; } },
    Own { name: "NSException", parent: "NSObject", keeps: keeping::<Thrown>(), does: does! {
        "initWithName:reason:userInfo:" thrown_init; "name" thrown_name; "reason" thrown_reason; "userInfo" thrown_info; "description" thrown_reason; "raise" thrown_raise;
        "callStackSymbols" empty_list; "callStackReturnAddresses" empty_list;
    }, class_does: does! { "exceptionWithName:reason:userInfo:" thrown_new; "raise:format:" thrown_raise_format; } },
    Own { name: "NSError", parent: "NSObject", keeps: keeping::<Wrong>(), does: does! {
        "initWithDomain:code:userInfo:" wrong_init; "domain" wrong_domain; "code" wrong_code; "userInfo" wrong_info; "localizedDescription" wrong_says; "localizedFailureReason" wrong_part::<0>; "localizedRecoverySuggestion" wrong_part::<1>; "localizedRecoveryOptions" wrong_part::<2>; "recoveryAttempter" wrong_part::<3>;
        "copyWithZone:" copy_is_itself; "description" wrong_says;
    }, class_does: does! { "errorWithDomain:code:userInfo:" wrong_new; } },
    Own { name: "NSProcessInfo", parent: "NSObject", keeps: None, does: does! {
        "processName" process_name; "processIdentifier" process_number; "arguments" arguments; "environment" surroundings; "systemUptime" uptime;
        "processorCount" processors; "activeProcessorCount" processors; "operatingSystemVersionString" system_name; "globallyUniqueString" unique;
        "operatingSystemVersion" system_version; "isOperatingSystemAtLeastVersion:" system_at_least;
    }, class_does: does! { "processInfo" process_info; } },
];

// Objects.

extern "C" fn class(object: Id, _: Sel) -> *mut Class {
    objc::class_of(object)
}
extern "C" fn parent(object: Id, _: Sel) -> *mut Class {
    get(objc::class_of(object)).parent
}
extern "C" fn class_parent(class: *mut Class, _: Sel) -> *mut Class {
    get(class).parent
}
extern "C" fn zone(_: Id, _: Sel) -> Id {
    null_mut()
}
extern "C" fn no(_: Id, _: Sel) -> bool {
    false
}
/// What nobody here looks at.
extern "C" fn ignore(_: Id, _: Sel, _: Id) {}
extern "C" fn yes(_: Id, _: Sel) -> bool {
    true
}
pub extern "C" fn none(_: Id, _: Sel) -> Id {
    null_mut()
}
extern "C" fn empty_list(_: Id, _: Sel) -> Id {
    list::make(&[])
}
/// A class whose objects are another's says so in `allocWithZone:`.
extern "C" fn alloc(class: Id, _: Sel) -> Id {
    send!(class, "allocWithZone:", null_mut::<u8>())
}
extern "C" fn alloc_in(class: *mut Class, _: Sel, _: *mut u8) -> Id {
    objc::create(class, 0)
}
extern "C" fn new(class: Id, _: Sel) -> Id {
    send!(send!(class, "alloc"), "init")
}
extern "C" fn copy(object: Id, _: Sel) -> Id {
    send!(object, "copyWithZone:", null_mut::<u8>())
}
extern "C" fn mutable_copy(object: Id, _: Sel) -> Id {
    send!(object, "mutableCopyWithZone:", null_mut::<u8>())
}
/// What does not change is its own copy.
pub extern "C" fn copy_is_itself(object: Id, _: Sel, _: usize) -> Id {
    objc::retain(object)
}
/// How two compare: one bit for each answer that is meant, of less, the same and more.
extern "C" fn same_order<const MEANT: u8>(object: Id, _: Sel, other: Id) -> bool {
    // Not all have an order, but all are alike or not.
    if MEANT == 2 || MEANT == 5 {
        return alike(object, other) == (MEANT == 2);
    }
    MEANT >> (send!(object, "compare:", other; isize).clamp(-1, 1) + 1) & 1 != 0
}
extern "C" fn same_one(object: Id, _: Sel, other: Id) -> bool {
    object == other
}
extern "C" fn hash(object: Id, _: Sel) -> usize {
    object as usize >> 4
}
/// Whether two are alike, each of which may be none.
pub fn alike(a: Id, b: Id) -> bool {
    a == b || !a.is_null() && !b.is_null() && send!(a, "isEqual:", b; bool)
}
extern "C" fn description(object: Id, _: Sel) -> Id {
    if objc::is_class(object) {
        return text_id(&objc::class_name(object.cast()));
    }
    text_id(&format!("<{}: {object:p}>", objc::class_name(objc::class_of(object))))
}
extern "C" fn class_description(class: *mut Class, _: Sel) -> Id {
    text_id(&objc::class_name(class))
}
extern "C" fn debug_description(object: Id, _: Sel) -> Id {
    send!(object, "description")
}
/// How an object is written for people.
pub fn described(object: Id) -> String {
    if object.is_null() { "(null)".into() } else { text_of(send!(object, "description")) }
}
extern "C" fn is_kind(object: Id, _: Sel, class: *mut Class) -> bool {
    objc::is_kind(object, class)
}
extern "C" fn is_member(object: Id, _: Sel, class: *mut Class) -> bool {
    objc::class_of(object) == class
}
pub extern "C" fn is_below(class: *mut Class, _: Sel, other: *mut Class) -> bool {
    let mut at = class;
    while !at.is_null() && at != other {
        at = get(at).parent;
    }
    !at.is_null()
}
extern "C" fn conforms(object: Id, _: Sel, protocol: *const Protocol) -> bool {
    objc::class_conforms(objc::class_of(object), protocol)
}
extern "C" fn class_conforms(class: *mut Class, _: Sel, protocol: *const Protocol) -> bool {
    objc::class_conforms(class, protocol)
}
extern "C" fn responds(object: Id, _: Sel, name: Sel) -> bool {
    objc::responds(object, name)
}
extern "C" fn instances_respond(class: *mut Class, _: Sel, name: Sel) -> bool {
    objc::method_of(class, name).is_some()
}
extern "C" fn does_for(object: Id, _: Sel, name: Sel) -> Imp {
    objc::find(objc::class_of(object), name).unwrap_or(core::ptr::null())
}
extern "C" fn instances_do(class: *mut Class, _: Sel, name: Sel) -> Imp {
    objc::find(class, name).unwrap_or(core::ptr::null())
}
/// Send a message whose name is only known now, with up to two objects.
pub extern "C" fn perform(object: Id, _: Sel, name: Sel, a: Id, b: Id) -> Id {
    // SAFETY: what takes fewer does not look at the others.
    let send: extern "C" fn(Id, Sel, Id, Id) -> Id = unsafe { core::mem::transmute(objc::msg_send as *const ()) };
    send(object, name, a, b)
}
extern "C" fn not_known(object: Id, _: Sel, name: Sel) {
    raise("NSInvalidArgumentException", &format!("-[{} {}]: unrecognized selector sent to instance {object:p}", objc::class_name(objc::class_of(object)), objc::shown(name)));
}

// Values by their names.

fn capital(key: &str) -> String {
    let mut letters = key.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}
/// What a method gives that is made of numbers.
fn parts_of(object: Id, name: Sel) -> Option<Id> {
    use wolfos_cocoa::shape::{Point, Rect, Size};
    let method = objc::method_of(objc::class_of(object), name)?;
    let said = method.said();
    let class: Id = objc::class("NSValue").cast();
    macro_rules! ask {
        ($kind:ty, $make:literal) => {{
            // SAFETY: so the method says it is called.
            let send: extern "C" fn(Id, Sel) -> $kind = unsafe { core::mem::transmute(method.what()) };
            send!(class, $make, send(object, name))
        }};
    }
    Some(if said.starts_with("{CGRect=") || said.starts_with("{_NSRect=") {
        ask!(Rect, "valueWithRect:")
    } else if said.starts_with("{CGPoint=") || said.starts_with("{_NSPoint=") {
        ask!(Point, "valueWithPoint:")
    } else if said.starts_with("{CGSize=") || said.starts_with("{_NSSize=") {
        ask!(Size, "valueWithSize:")
    } else if said.starts_with("{_NSRange=") {
        ask!(Range, "valueWithRange:")
    } else {
        return None;
    })
}
/// What a method gives, by how the runtime says it is written, as an object.
fn boxed(object: Id, name: Sel) -> Option<Id> {
    let method = objc::method_of(objc::class_of(object), name)?;
    let kind = method.gives();
    macro_rules! ask {
        ($kind:ty) => {{
            // SAFETY: so the method says it is called.
            let send: extern "C" fn(Id, Sel) -> $kind = unsafe { core::mem::transmute(objc::msg_send as *const ()) };
            send(object, name)
        }};
    }
    Some(match kind {
        b'c' => number::whole(ask!(i8).into()),
        b'B' => number::truth(ask!(bool)),
        b'C' => number::whole(ask!(u8).into()),
        b's' => number::whole(ask!(i16).into()),
        b'S' => number::whole(ask!(u16).into()),
        b'i' => number::whole(ask!(i32).into()),
        b'I' => number::whole(ask!(u32).into()),
        b'q' | b'l' => number::whole(ask!(i64)),
        b'Q' | b'L' => number::unsigned(ask!(u64)),
        b'f' => number::real(ask!(f32).into()),
        b'd' => number::real(ask!(f64)),
        // Of parts there is an object only for these.
        b'{' => return parts_of(object, name),
        b'v' | b':' | b'*' => return None,
        _ => ask!(Id),
    })
}
pub extern "C" fn value_for(object: Id, _: Sel, key: Id) -> Id {
    let name = text_of(key);
    for form in [name.clone(), format!("is{}", capital(&name)), format!("get{}", capital(&name))] {
        if let Some(value) = boxed(object, objc::name(form.as_bytes())) {
            return value;
        }
    }
    for form in [format!("_{name}"), name] {
        if let Some(one) = objc::variable(objc::class_of(object), form.as_bytes())
            && one.types().first() == Some(&b'@')
        {
            return get(object.wrapping_add(one.place()).cast());
        }
    }
    send!(object, "valueForUndefinedKey:", key)
}
extern "C" fn set_value_for(object: Id, _: Sel, value: Id, key: Id) {
    let name = text_of(key);
    if let Some((first, rest)) = name.rsplit_once('.') {
        let object = send!(object, "valueForKeyPath:", text_id(first));
        return send!(object, "setValue:forKey:", value, text_id(rest); ());
    }
    let setter = objc::name(format!("set{}:", capital(&name)).as_bytes());
    let Some(method) = objc::method_of(objc::class_of(object), setter) else {
        // Without one, a variable of that name.
        let names = [format!("_{name}"), format!("_is{}", capital(&name)), name.clone(), format!("is{}", capital(&name))];
        let Some(one) = names.iter().find_map(|name| objc::variable(objc::class_of(object), name.as_bytes())) else {
            return send!(object, "setValue:forUndefinedKey:", value, key; ());
        };
        let at = object.wrapping_add(one.place());
        match one.types().first() {
            Some(b'@') => {
                objc::retain(value);
                let old = get(at.cast::<Id>());
                put(at.cast(), value);
                objc::release(old);
            }
            Some(b'c' | b'B' | b'C') => put(at.cast(), send!(value, "longLongValue"; i64) as i8),
            Some(b's' | b'S') => put(at.cast(), send!(value, "longLongValue"; i64) as i16),
            Some(b'i' | b'I') => put(at.cast(), send!(value, "longLongValue"; i64) as i32),
            Some(b'l' | b'L' | b'q' | b'Q') => put(at.cast(), send!(value, "longLongValue"; i64)),
            Some(b'f') => put(at.cast(), send!(value, "floatValue"; f32)),
            Some(b'd') => put(at.cast(), send!(value, "doubleValue"; f64)),
            _ => send!(object, "setValue:forUndefinedKey:", value, key; ()),
        }
        return;
    };
    macro_rules! tell {
        ($kind:ty, $value:expr) => {{
            // SAFETY: so the method says it is called.
            let send: extern "C" fn(Id, Sel, $kind) = unsafe { core::mem::transmute(objc::msg_send as *const ()) };
            send(object, setter, $value);
        }};
    }
    match method.takes() {
        b'f' => tell!(f32, send!(value, "floatValue"; f32)),
        b'd' => tell!(f64, send!(value, "doubleValue"; f64)),
        b'@' | b'#' | 0 => tell!(Id, value),
        b'{' => {
            use wolfos_cocoa::shape::{Point, Rect, Size};
            let taken = method.said_taken();
            if taken.starts_with("{CGRect=") || taken.starts_with("{_NSRect=") {
                tell!(Rect, number::as_four_reals(value, core::ptr::null()));
            } else if taken.starts_with("{CGPoint=") || taken.starts_with("{_NSPoint=") {
                tell!(Point, send!(value, "pointValue"; Point));
            } else if taken.starts_with("{CGSize=") || taken.starts_with("{_NSSize=") {
                tell!(Size, send!(value, "sizeValue"; Size));
            } else if taken.starts_with("{_NSRange=") {
                tell!(Range, send!(value, "rangeValue"; Range));
            }
        }
        _ => tell!(i64, send!(value, "longLongValue"; i64)),
    }
}
extern "C" fn value_for_path(object: Id, _: Sel, path: Id) -> Id {
    text_of(path).split('.').fold(object, |object, key| send!(object, "valueForKey:", text_id(key)))
}
extern "C" fn no_value(object: Id, _: Sel, key: Id) -> Id {
    raise("NSUnknownKeyException", &format!("[{} valueForUndefinedKey:]: this class is not key value coding-compliant for the key {}.", described(object), text_of(key)))
}
extern "C" fn no_place(object: Id, _: Sel, _: Id, key: Id) {
    raise("NSUnknownKeyException", &format!("[{} setValue:forUndefinedKey:]: this class is not key value coding-compliant for the key {}.", described(object), text_of(key)));
}

// Pools.

#[derive(Default)]
struct Pool(Cell<usize>);
keeps!(Pool);
extern "C" fn pool_init(object: Id, _: Sel) -> Id {
    kept::<Pool>(object).0.set(objc::push_pool());
    object
}
extern "C" fn pool_drain(object: Id, name: Sel) {
    let from = kept::<Pool>(object).0.get();
    objc::plain_dealloc(object, name);
    objc::pop_pool(from);
}
extern "C" fn pool_add(_: Id, _: Sel, object: Id) {
    objc::autorelease(object);
}

// What is thrown, and what went wrong.

/// Objects that are kept as long as what has them.
pub struct Held(Cell<Id>);
impl Default for Held {
    fn default() -> Self {
        Self(Cell::new(null_mut()))
    }
}
impl Held {
    pub fn get(&self) -> Id {
        self.0.get()
    }
    pub fn set(&self, new: Id) {
        objc::retain(new);
        objc::release(self.0.replace(new));
    }
    pub fn set_copy(&self, new: Id) {
        let new = if new.is_null() { new } else { send!(new, "copy") };
        objc::release(self.0.replace(new));
    }
    pub fn with(object: Id) -> Self {
        let one = Self::default();
        one.set(object);
        one
    }
}
impl Drop for Held {
    fn drop(&mut self) {
        objc::release(self.0.get());
    }
}

#[derive(Default)]
struct Thrown {
    name: Held,
    reason: Held,
    info: Held,
}
keeps!(Thrown);
extern "C" fn thrown_init(object: Id, _: Sel, name: Id, reason: Id, info: Id) -> Id {
    let kept = kept::<Thrown>(object);
    kept.name.set(name);
    kept.reason.set(reason);
    kept.info.set(info);
    object
}
extern "C" fn thrown_new(class: Id, _: Sel, name: Id, reason: Id, info: Id) -> Id {
    objc::autorelease(send!(send!(class, "alloc"), "initWithName:reason:userInfo:", name, reason, info))
}
extern "C" fn thrown_name(object: Id, _: Sel) -> Id {
    kept::<Thrown>(object).name.get()
}
extern "C" fn thrown_reason(object: Id, _: Sel) -> Id {
    kept::<Thrown>(object).reason.get()
}
extern "C" fn thrown_info(object: Id, _: Sel) -> Id {
    kept::<Thrown>(object).info.get()
}
extern "C" fn thrown_raise(object: Id, _: Sel) {
    objc::throw(object);
}
text::with_words! { thrown_raise_format thrown_raise_words 4 "r8"; }
extern "C" fn thrown_raise_words(class: Id, _: Sel, name: Id, form: Id, words: *mut crate::stdio::Rest) {
    objc::throw(thrown_new(class, core::ptr::null(), name, text::format(form, words), null_mut()));
}
pub fn exception(name: &str, reason: &str) -> Id {
    thrown_new(objc::class("NSException").cast(), core::ptr::null(), text_id(name), text_id(reason), null_mut())
}
/// Throw one, from inside of what the program called: it goes to who is asked
/// about what nobody takes, as nothing goes back through this library.
pub fn raise(name: &str, reason: &str) -> ! {
    objc::throw(exception(name, reason))
}
/// The same for a place outside of a list.
pub fn out_of_bounds(object: Id, what: Sel, at: usize, count: usize) -> ! {
    raise("NSRangeException", &format!("*** -[{} {}]: index {at} beyond bounds [0 .. {}]", objc::class_name(objc::class_of(object)), objc::shown(what), count as isize - 1))
}

#[derive(Default)]
struct Wrong {
    domain: Held,
    code: Cell<i64>,
    info: Held,
}
keeps!(Wrong);
extern "C" fn wrong_init(object: Id, _: Sel, domain: Id, code: i64, info: Id) -> Id {
    let kept = kept::<Wrong>(object);
    kept.domain.set(domain);
    kept.code.set(code);
    kept.info.set(info);
    object
}
extern "C" fn wrong_new(class: Id, _: Sel, domain: Id, code: i64, info: Id) -> Id {
    objc::autorelease(send!(send!(class, "alloc"), "initWithDomain:code:userInfo:", domain, code, info))
}
extern "C" fn wrong_domain(object: Id, _: Sel) -> Id {
    kept::<Wrong>(object).domain.get()
}
extern "C" fn wrong_code(object: Id, _: Sel) -> i64 {
    kept::<Wrong>(object).code.get()
}
extern "C" fn wrong_info(object: Id, _: Sel) -> Id {
    kept::<Wrong>(object).info.get()
}
const WRONG_PARTS: [&str; 4] = ["NSLocalizedFailureReason", "NSLocalizedRecoverySuggestion", "NSLocalizedRecoveryOptions", "NSRecoveryAttempter"];
extern "C" fn wrong_part<const N: usize>(object: Id, _: Sel) -> Id {
    let info = kept::<Wrong>(object).info.get();
    if info.is_null() { info } else { send!(info, "objectForKey:", text_id(WRONG_PARTS[N])) }
}
extern "C" fn wrong_says(object: Id, _: Sel) -> Id {
    let kept = kept::<Wrong>(object);
    let said = if kept.info.get().is_null() { null_mut() } else { send!(kept.info.get(), "objectForKey:", text_id("NSLocalizedDescription")) };
    if said.is_null() { text_id(&format!("The operation couldn’t be completed. ({} error {}.)", text_of(kept.domain.get()), kept.code.get())) } else { said }
}

// The process.

fn path() -> String {
    parts::program().path()
}
/// One of a class for all.
pub fn only(class: &str, place: &core::sync::atomic::AtomicPtr<u8>) -> Id {
    use core::sync::atomic::Ordering::{AcqRel, Acquire};
    let known = place.load(Acquire);
    if !known.is_null() {
        return known;
    }
    let new = objc::new(class);
    match place.compare_exchange(null_mut(), new, AcqRel, Acquire) {
        Ok(_) => new,
        Err(other) => other,
    }
}
macro_rules! one_for_all {
    ($class:literal) => {{
        static PLACE: core::sync::atomic::AtomicPtr<u8> = core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());
        $crate::found::only($class, &PLACE)
    }};
}
pub(crate) use one_for_all;
extern "C" fn process_info(_: Id, _: Sel) -> Id {
    one_for_all!("NSProcessInfo")
}
pub fn program_name() -> String {
    path().rsplit('/').next().unwrap_or_default().into()
}
extern "C" fn process_name(_: Id, _: Sel) -> Id {
    text_id(&program_name())
}
extern "C" fn process_number(_: Id, _: Sel) -> i32 {
    crate::process::getpid()
}
extern "C" fn arguments(_: Id, _: Sel) -> Id {
    let words: Vec<Id> = crate::process::all_words().map(|word| text_id(&String::from_utf8_lossy(word))).collect();
    list::make(&words)
}
extern "C" fn surroundings(_: Id, _: Sel) -> Id {
    let mut all = Vec::new();
    let mut at = crate::process::around();
    while !get(at).is_null() {
        let line = String::from_utf8_lossy(raw::text(get(at)));
        if let Some((name, value)) = line.split_once('=') {
            all.push((text_id(name), text_id(value)));
        }
        at = at.wrapping_add(1);
    }
    table::make(&all)
}
extern "C" fn uptime(_: Id, _: Sel) -> f64 {
    up_time()
}
/// Seconds since the machine was started.
pub fn up_time() -> f64 {
    crate::time::now(1) as f64 / 1e9
}
extern "C" fn processors(_: Id, _: Sel) -> usize {
    crate::system::processors() as usize
}
/// What it is taken for: the last macOS for every Intel Mac.
const SYSTEM: Version = Version(10, 15, 7);
#[repr(C)]
#[derive(Clone, Copy, PartialEq, PartialOrd)]
struct Version(i64, i64, i64);
impl objc::Kind for Version {
    const SAID: &'static str = "{NSOperatingSystemVersion=qqq}";
}
extern "C" fn system_name(_: Id, _: Sel) -> Id {
    text_id("Version 10.15.7 (Build 19H15)")
}
extern "C" fn system_version(_: Id, _: Sel) -> Version {
    SYSTEM
}
extern "C" fn system_at_least(_: Id, _: Sel, wanted: Version) -> bool {
    SYSTEM >= wanted
}
extern "C" fn unique(_: Id, _: Sel) -> Id {
    let mut bytes = [0u8; 16];
    crate::string::arc4random_buf(bytes.as_mut_ptr(), 16);
    text_id(&bytes.iter().map(|b| format!("{b:02X}")).collect::<String>())
}

// Functions.

text::with_words! { log log_words 1 "rsi"; }
extern "C" fn log_words(form: Id, words: *mut crate::stdio::Rest) {
    say(&format!("{}: {}", program_name(), text_of(text::format(form, words))));
}
const PAGE: usize = 4096;
extern "C" fn page_size() -> usize {
    PAGE
}
extern "C" fn page_up(bytes: usize) -> usize {
    bytes.next_multiple_of(PAGE)
}
extern "C" fn page_down(bytes: usize) -> usize {
    bytes & !(PAGE - 1)
}
extern "C" fn page_copy(from: *const u8, to: *mut u8, count: usize) {
    crate::raw::room(to, count).copy_from_slice(crate::raw::bytes(from, count));
}
extern "C" fn class_from_text(name: Id) -> *mut Class {
    objc::class(&text_of(name))
}
extern "C" fn text_from_class(class: *mut Class) -> Id {
    text_id(&objc::class_name(class))
}
extern "C" fn name_from_text(text: Id) -> Sel {
    objc::name(text_of(text).as_bytes())
}
extern "C" fn text_from_name(name: Sel) -> Id {
    text_id(&objc::shown(name))
}
extern "C" fn cf_retain(object: Id) -> Id {
    objc::retain(object)
}
extern "C" fn cf_release(object: Id) {
    objc::release(object);
}
extern "C" fn cf_equal(a: Id, b: Id) -> bool {
    alike(a, b)
}
extern "C" fn cf_hash(a: Id) -> usize {
    send!(a, "hash"; usize)
}
extern "C" fn cf_count(a: Id) -> isize {
    send!(a, "retainCount"; usize) as isize
}
extern "C" fn cf_description(a: Id) -> Id {
    objc::retain(text_id(&described(a)))
}
extern "C" fn cf_autorelease(a: Id) -> Id {
    objc::autorelease(a)
}
extern "C" fn cf_show(a: Id) {
    say(&described(a));
}
/// A type's number is its class.
const KINDS: [&str; 10] = ["NSString", "NSNumber", "NSArray", "NSDictionary", "NSSet", "NSData", "NSDate", "NSAttributedString", "NSError", "NSCharacterSet"];
extern "C" fn cf_type(a: Id) -> usize {
    for name in KINDS {
        let class = objc::class(name);
        if objc::is_kind(a, class) {
            return class as usize;
        }
    }
    objc::class_of(a) as usize
}
pub fn type_of<const N: usize>() -> usize {
    objc::class(KINDS[N]) as usize
}
extern "C" fn cf_type_id<const N: usize>() -> usize {
    type_of::<N>()
}

/// A text that is there under a name, as constants are.
pub fn constant(text: &str) -> *const () {
    alloc::boxed::Box::leak(alloc::boxed::Box::new(objc::retain(text_id(text)))) as *const Id as *const ()
}
pub fn value<T>(value: T) -> *const () {
    (&raw const *alloc::boxed::Box::leak(alloc::boxed::Box::new(value))).cast()
}

/// Texts whose value is their name.
const NAMED: &[&str] = &[
    "NSGenericException", "NSRangeException", "NSInvalidArgumentException", "NSInternalInconsistencyException", "NSMallocException", "NSObjectInaccessibleException",
    "NSCocoaErrorDomain", "NSPOSIXErrorDomain", "NSOSStatusErrorDomain", "NSMachErrorDomain", "NSLocalizedDescription", "NSLocalizedDescriptionKey", "NSUnderlyingErrorKey",
    "NSFileSize", "NSFileType", "NSFilePosixPermissions", "NSFileModificationDate", "NSFileTypeDirectory", "NSFileTypeSymbolicLink", "NSFileTypeRegular", "NSFileSystemSize",
    "NSFileSystemFreeSize", "NSKeyValueChangeNewKey", "NSKeyValueChangeOldKey", "NSKeyValueChangeKindKey", "NSKeyValueChangeIndexesKey", "NSKeyValueChangeNotificationIsPriorKey", "NSHelpAnchorErrorKey",
    "NSUndoManagerCheckpointNotification", "NSUndoManagerDidOpenUndoGroupNotification", "NSUndoManagerWillCloseUndoGroupNotification", "NSUndoManagerDidCloseUndoGroupNotification",
    "NSUndoManagerWillUndoChangeNotification", "NSUndoManagerDidUndoChangeNotification", "NSUndoManagerWillRedoChangeNotification", "NSUndoManagerDidRedoChangeNotification",
];

pub fn find_name(name: &str) -> Option<*const ()> {
    Some(match name {
        "_NSLog" => log as *const (),
        "_NSLogv" => log_words as *const (),
        "_NSPageSize" => page_size as *const (),
        "_NSRoundUpToMultipleOfPageSize" => page_up as *const (),
        "_NSRoundDownToMultipleOfPageSize" => page_down as *const (),
        "_NSCopyMemoryPages" => page_copy as *const (),
        "_NSClassFromString" => class_from_text as *const (),
        "_NSStringFromClass" => text_from_class as *const (),
        "_NSSelectorFromString" => name_from_text as *const (),
        "_NSStringFromSelector" => text_from_name as *const (),
        "_CFRetain" => cf_retain as *const (),
        "_CFRelease" => cf_release as *const (),
        "_CFAutorelease" => cf_autorelease as *const (),
        // Nothing collects.
        "_CFMakeCollectable" => crate::block::same as *const (),
        "_CFEqual" => cf_equal as *const (),
        "_CFHash" => cf_hash as *const (),
        "_CFGetRetainCount" => cf_count as *const (),
        "_CFCopyDescription" => cf_description as *const (),
        "_CFShow" => cf_show as *const (),
        "_CFGetTypeID" => cf_type as *const (),
        "_CFStringGetTypeID" => cf_type_id::<0> as *const (),
        "_CFNumberGetTypeID" => cf_type_id::<1> as *const (),
        "_CFArrayGetTypeID" => cf_type_id::<2> as *const (),
        "_CFDictionaryGetTypeID" => cf_type_id::<3> as *const (),
        "_CFSetGetTypeID" => cf_type_id::<4> as *const (),
        "_CFDataGetTypeID" => cf_type_id::<5> as *const (),
        "_CFDateGetTypeID" => cf_type_id::<6> as *const (),
        "_CFAttributedStringGetTypeID" => cf_type_id::<7> as *const (),
        "_CFErrorGetTypeID" => cf_type_id::<8> as *const (),
        "_CFCharacterSetGetTypeID" => cf_type_id::<9> as *const (),
        "_NSFoundationVersionNumber" => value(1677.104f64),
        "_kCFAllocatorDefault" | "_kCFAllocatorSystemDefault" | "_kCFAllocatorMalloc" => value(null_mut::<u8>()),
        // Whoever gives this wants the bytes left alone.
        "_kCFAllocatorNull" => value(&raw const NULL_ALLOCATOR),
        "_NSLocalizedFailureReasonErrorKey" => constant(WRONG_PARTS[0]),
        "_NSLocalizedRecoverySuggestionErrorKey" => constant(WRONG_PARTS[1]),
        "_NSLocalizedRecoveryOptionsErrorKey" => constant(WRONG_PARTS[2]),
        "_NSRecoveryAttempterErrorKey" => constant(WRONG_PARTS[3]),
        "_NSFilePathErrorKey" => constant("NSFilePath"),
        "_NSURLErrorKey" => constant("NSURL"),
        "_NSStringEncodingErrorKey" => constant("NSStringEncoding"),
        _ => {
            let own = name.strip_prefix('_')?;
            // What can be asked of a file or a language has a name that says it.
            let is_question = own.starts_with("NSURL") && own.ends_with("Key") || own.starts_with("NSLocale");
            if is_question || NAMED.contains(&own) {
                return Some(constant(own));
            }
            return text::find_name(name)
                .or_else(|| bundle::find_name(name))
                .or_else(|| list::find_name(name))
                .or_else(|| invoke::find_name(name))
                .or_else(|| more::find_name(name))
                .or_else(|| task::find_name(name))
                .or_else(|| files::find_name(name))
                .or_else(|| address::find_name(name))
                .or_else(|| decimal::find_name(name))
                .or_else(|| table::find_name(name))
                .or_else(|| number::find_name(name))
                .or_else(|| dates::find_name(name))
                .or_else(|| calendar::find_name(name))
                .or_else(|| run::find_name(name))
                .or_else(|| styled::find_name(name))
                .or_else(|| crate::draw::find_name(name))
                .or_else(|| crate::draw::letters::find_name(name))
                .or_else(|| crate::kit::find_name(name));
        }
    })
}
pub static NULL_ALLOCATOR: [usize; 2] = [0; 2];
/// Used where nothing is thrown but a name is needed.
pub fn put_error(to: *mut Id, domain: &str, code: i64) {
    if !to.is_null() {
        put(to, wrong_new(objc::class("NSError").cast(), sel!("errorWithDomain:code:userInfo:"), text_id(domain), code, null_mut()));
    }
}
pub fn on_main() -> bool {
    thread::pthread_main_np() == 1
}
