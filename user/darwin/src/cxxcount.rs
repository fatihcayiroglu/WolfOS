//! What `std::shared_ptr` counts with: what libc++ has of it outside its headers.

use core::{
    ptr::null,
    sync::atomic::{
        AtomicI64,
        Ordering::{AcqRel, Acquire, Relaxed},
    },
};

use crate::{
    cxx::Type,
    cxxlib::{Name, table},
    raw::get,
};

static COUNT: Type = Type::class(c"NSt3__114__shared_countE");
static WEAK_COUNT: Type = Type::class(c"NSt3__119__shared_weak_countE");

/// `std::__shared_weak_count`: a class's functions, how many more than one share
/// the thing, and how many more than one know of the count.
#[repr(C)]
struct Count {
    functions: *const extern "C" fn(*const Count),
    shared: AtomicI64,
    known: AtomicI64,
}
fn count<'a>(at: *const Count) -> &'a Count {
    // SAFETY: the program has one there, as long as somebody knows of it.
    unsafe { &*at }
}
/// Behind the two ends: what to do once nobody shares it, who ends it, and what to
/// do once nobody knows of it.
const NOBODY_SHARES: usize = 2;
const NOBODY_KNOWS: usize = 4;
fn tell(at: *const Count, what: usize) {
    get(count(at).functions.wrapping_add(what))(at);
}
extern "C" fn nothing(_: *const Count) {}
extern "C" fn share(at: *const Count) {
    count(at).shared.fetch_add(1, Relaxed);
}
extern "C" fn know(at: *const Count) {
    count(at).known.fetch_add(1, Relaxed);
}
extern "C" fn unshare(at: *const Count) {
    if count(at).shared.fetch_sub(1, AcqRel) == 0 {
        tell(at, NOBODY_SHARES);
        forget(at);
    }
}
extern "C" fn forget(at: *const Count) {
    if count(at).known.fetch_sub(1, AcqRel) == 0 {
        tell(at, NOBODY_KNOWS);
    }
}
/// `std::weak_ptr::lock`: one more shares it, if anybody does yet.
extern "C" fn lock(at: *const Count) -> *const Count {
    match count(at).shared.try_update(AcqRel, Acquire, |many| (many != -1).then_some(many + 1)) {
        Ok(_) => at,
        Err(_) => null(),
    }
}
extern "C" fn no_ender(_: *const Count, _: *const Type) -> *const u8 {
    null()
}

/// Each without `__ZNSt3__1`, which all have before it.
static NAMES: &[Name] = table! {
    "14__shared_countD1Ev" nothing;
    "14__shared_countD2Ev" nothing;
    "14__shared_count12__add_sharedEv" share;
    "19__shared_weak_countD1Ev" nothing;
    "19__shared_weak_countD2Ev" nothing;
    "19__shared_weak_count12__add_sharedEv" share;
    "19__shared_weak_count10__add_weakEv" know;
    "19__shared_weak_count16__release_sharedEv" unshare;
    "19__shared_weak_count14__release_weakEv" forget;
    "19__shared_weak_count4lockEv" lock;
};

pub fn find(name: &str) -> Option<*const ()> {
    match name {
        "__ZNKSt3__119__shared_weak_count13__get_deleterERKSt9type_info" => Some(no_ender as *const ()),
        "__ZTINSt3__114__shared_countE" => Some((&raw const COUNT).cast()),
        "__ZTINSt3__119__shared_weak_countE" => Some((&raw const WEAK_COUNT).cast()),
        _ => NAMES.iter().find(|n| Some(n.0) == name.strip_prefix("__ZNSt3__1")).map(|n| n.1),
    }
}
