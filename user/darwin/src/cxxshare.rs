//! More of the C++ library that is not in a program itself (see `cxxlib`): threads,
//! locks and conditions, the errors of the system, and what `std::shared_ptr` counts
//! with. The first three are the threads of C, one to one.

use core::{
    ptr::null_mut,
    sync::atomic::{
        AtomicI64, AtomicU64,
        Ordering::{AcqRel, Acquire, Relaxed, Release},
    },
};

use crate::{
    cxx::{self, Type},
    cxxlib::{self, Name, Text, table},
    memory,
    raw::{self, get, put},
    string,
    thread::{self, Condition, Mutex, Thread},
    unwind::{Caller, from_caller},
};

/// What `std::error_code` is: a number, and what kinds of numbers it is one of.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Code {
    number: i32,
    category: *const Category,
}
type Message = extern "C" fn(*mut Text, *const Category, i32) -> *mut Text;
/// `std::error_category`'s functions, as the compiler looks for them.
#[repr(C)]
struct Functions {
    top: isize,
    kind: *const Type,
    end: extern "C" fn(*mut u8),
    delete: extern "C" fn(*mut u8),
    name: extern "C" fn(*const Category) -> *const u8,
    condition: extern "C" fn(*const Category, i32) -> Code,
    is: extern "C" fn(*const Category, i32, *const Code) -> bool,
    has: extern "C" fn(*const Category, *const Code, i32) -> bool,
    message: *const (),
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Category {
    functions: *const *const (),
}
// SAFETY: nothing changes one.
unsafe impl Sync for Functions {}
// SAFETY: as above.
unsafe impl Sync for Category {}

static CATEGORY: Type = Type::class(c"NSt3__114error_categoryE");
static COUNT: Type = Type::class(c"NSt3__114__shared_countE");
static WEAK_COUNT: Type = Type::class(c"NSt3__119__shared_weak_countE");

static FUNCTIONS: [Functions; 2] = [functions(name_system), functions(name_generic)];
const fn functions(name: extern "C" fn(*const Category) -> *const u8) -> Functions {
    Functions { top: 0, kind: &raw const CATEGORY, end: nothing, delete: nothing, name, condition, is, has, message: t_message as *const () }
}
static CATEGORIES: [Category; 2] = [category(0), category(1)];
const fn category(n: usize) -> Category {
    Category { functions: (&raw const FUNCTIONS[n]).cast::<*const ()>().wrapping_add(2) }
}
extern "C" fn system_category() -> *const Category {
    &raw const CATEGORIES[0]
}
extern "C" fn generic_category() -> *const Category {
    &raw const CATEGORIES[1]
}
extern "C" fn nothing(_: *mut u8) {}
extern "C" fn name_system(_: *const Category) -> *const u8 {
    c"system".as_ptr().cast()
}
extern "C" fn name_generic(_: *const Category) -> *const u8 {
    c"generic".as_ptr().cast()
}
/// The system's numbers are those of C.
extern "C" fn condition(_: *const Category, number: i32) -> Code {
    Code { number, category: generic_category() }
}
extern "C" fn is(_: *const Category, number: i32, other: *const Code) -> bool {
    get(other).number == number && core::ptr::eq(get(other).category, generic_category())
}
extern "C" fn has(category: *const Category, code: *const Code, number: i32) -> bool {
    get(code).number == number && core::ptr::eq(get(code).category, category)
}
extern "C" fn message(to: *mut Text, _: *const Category, number: i32, caller: *const Caller) -> *mut Text {
    cxxlib::begin(to, raw::text(string::strerror(number)), caller);
    to
}
/// What an error says: what was given, and what its category has to say.
fn says(code: Code, given: &[u8]) -> alloc::vec::Vec<u8> {
    let mut text = Text::NONE;
    let functions = get(code.category).functions.cast::<Message>();
    // Behind the ends, the name, and what makes and compares conditions.
    get(functions.wrapping_add(6))(&raw mut text, code.category, code.number);
    let all = if given.is_empty() { cxxlib::bytes(&raw const text).into() } else { [given, b": ", cxxlib::bytes(&raw const text)].concat() };
    cxxlib::end(&raw mut text);
    all
}
/// `std::system_error`: a `std::runtime_error` with its code.
#[repr(C)]
struct Error {
    said: cxx::Said,
    code: Code,
}
fn new_error(at: *mut Error, code: Code, given: &[u8]) {
    put(at, Error { said: cxx::new_said(cxx::SYSTEM, &says(code, given)), code });
}
extern "C" fn error_code_text(at: *mut Error, code: Code, given: *const u8) {
    new_error(at, code, raw::text(given));
}
extern "C" fn error_code_string(at: *mut Error, code: Code, given: *const Text) {
    new_error(at, code, cxxlib::bytes(given));
}
extern "C" fn error_code(at: *mut Error, code: Code) {
    new_error(at, code, b"");
}
extern "C" fn error_number_text(at: *mut Error, number: i32, category: *const Category, given: *const u8) {
    new_error(at, Code { number, category }, raw::text(given));
}
extern "C" fn error_number_string(at: *mut Error, number: i32, category: *const Category, given: *const Text) {
    new_error(at, Code { number, category }, cxxlib::bytes(given));
}
extern "C" fn error_number(at: *mut Error, number: i32, category: *const Category) {
    new_error(at, Code { number, category }, b"");
}
extern "C" fn throw_number(number: i32, given: *const u8, caller: *const Caller) -> ! {
    fail(number, raw::text(given), caller)
}
fn fail(number: i32, what: &[u8], caller: *const Caller) -> ! {
    cxx::throw_new(cxx::SYSTEM, size_of::<Error>(), |at| new_error(at.cast(), Code { number, category: system_category() }, what), caller)
}
fn check(answer: i32, what: &[u8], caller: *const Caller) {
    if answer != 0 {
        fail(answer, what, caller);
    }
}

// Locks, `std::mutex` and `std::recursive_mutex`, and conditions.

extern "C" fn lock(at: *const Mutex, caller: *const Caller) {
    check(thread::pthread_mutex_lock(at), b"mutex lock failed", caller);
}
extern "C" fn try_lock(at: *const Mutex) -> bool {
    thread::pthread_mutex_trylock(at) == 0
}
extern "C" fn unlock(at: *const Mutex) {
    thread::pthread_mutex_unlock(at);
}
extern "C" fn end_lock(at: *const Mutex) {
    thread::pthread_mutex_destroy(at);
}
extern "C" fn new_recursive(at: *mut Mutex) {
    // The kind is in the second word of what says how one is to be.
    const RECURSIVE: [u64; 2] = [0, 2];
    thread::pthread_mutex_init(at, RECURSIVE.as_ptr());
}
extern "C" fn tell_one(at: *const Condition) {
    thread::pthread_cond_signal(at);
}
extern "C" fn tell_all(at: *const Condition) {
    thread::pthread_cond_broadcast(at);
}
/// `std::unique_lock`: a lock, and whether it is shut.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Held {
    lock: *const Mutex,
    held: bool,
}
extern "C" fn wait(at: *const Condition, with: *const Held, caller: *const Caller) {
    const NOT_PERMITTED: i32 = 1;
    if !get(with).held {
        fail(NOT_PERMITTED, b"condition_variable::wait: mutex not locked", caller);
    }
    check(thread::pthread_cond_wait(at, get(with).lock), b"condition_variable wait failed", caller);
}
/// Until a time, in nanoseconds since 1970: whoever waits looks at the clock then.
extern "C" fn wait_until(at: *const Condition, with: *const Held, until: i64, caller: *const Caller) {
    const NOT_PERMITTED: i32 = 1;
    const TIMED_OUT: i32 = 60;
    if !get(with).held {
        fail(NOT_PERMITTED, b"condition_variable::timed wait: mutex not locked", caller);
    }
    let until = until.max(0);
    let answer = thread::pthread_cond_timedwait(at, get(with).lock, &[until / 1_000_000_000, until % 1_000_000_000]);
    if answer != TIMED_OUT {
        check(answer, b"condition_variable timed_wait failed", caller);
    }
}
extern "C" fn end_condition(at: *mut Condition) {
    thread::pthread_cond_destroy(at);
}

// Threads: `std::thread` is a word, 0 if there is none.

extern "C" fn join(at: *mut *const Thread, caller: *const Caller) {
    leave(at, |thread| thread::pthread_join(thread, null_mut()), b"thread::join failed", caller);
}
extern "C" fn detach(at: *mut *const Thread, caller: *const Caller) {
    leave(at, |thread| thread::pthread_detach(thread), b"thread::detach failed", caller);
}
fn leave(at: *mut *const Thread, how: impl FnOnce(*const Thread) -> i32, what: &[u8], caller: *const Caller) {
    const INVALID: i32 = 22;
    let thread = get(at);
    let answer = if thread.is_null() { INVALID } else { how(thread) };
    check(answer, what, caller);
    put(at, core::ptr::null());
}
extern "C" fn end_thread(at: *const *const Thread) {
    if !get(at).is_null() {
        cxx::terminate();
    }
}
extern "C" fn processors() -> u32 {
    crate::system::processors() as u32
}
extern "C" fn sleep(time: *const i64) {
    let time = get(time);
    if time > 0 {
        crate::time::nanosleep([time / 1_000_000_000, time % 1_000_000_000].as_ptr().cast(), null_mut());
    }
}
/// What a thread leaves to be done at its end, which nothing here asks for: a
/// word that belongs to it. The program puts it behind the key.
extern "C" fn new_left(at: *mut usize) {
    put(at, 0);
}
extern "C" fn end_left(at: *mut u8) {
    memory::free(at);
}
extern "C" fn left_key() -> *const AtomicU64 {
    static KEY: AtomicU64 = AtomicU64::new(u64::MAX);
    if KEY.load(Acquire) == u64::MAX {
        let mut key = 0;
        thread::pthread_key_create(&raw mut key, Some(end_left));
        if KEY.compare_exchange(u64::MAX, key, Release, Relaxed).is_err() {
            // Another thread was first.
            thread::pthread_key_delete(key);
        }
    }
    &KEY
}

// What `std::shared_ptr` counts with: a class's table, how many more than one
// share the thing, and how many more than one know of the count.

#[repr(C)]
pub struct Shared {
    functions: *const extern "C" fn(*const Shared),
    shared: AtomicI64,
    weak: AtomicI64,
}
fn shared<'a>(at: *const Shared) -> &'a Shared {
    // SAFETY: the program has one there, as long as somebody knows of it.
    unsafe { &*at }
}
/// Behind the two ends: what to do once nobody shares it, who ends it, and what
/// to do once nobody knows of it.
const NOBODY_SHARES: usize = 2;
const NOBODY_KNOWS: usize = 4;
fn told(at: *const Shared, what: usize) {
    get(shared(at).functions.wrapping_add(what))(at);
}
extern "C" fn share(at: *const Shared) {
    shared(at).shared.fetch_add(1, Relaxed);
}
extern "C" fn know(at: *const Shared) {
    shared(at).weak.fetch_add(1, Relaxed);
}
extern "C" fn unshare(at: *const Shared) {
    if shared(at).shared.fetch_sub(1, AcqRel) == 0 {
        told(at, NOBODY_SHARES);
        forget(at);
    }
}
extern "C" fn forget(at: *const Shared) {
    if shared(at).weak.fetch_sub(1, AcqRel) == 0 {
        told(at, NOBODY_KNOWS);
    }
}
/// It is shared by one more, if anybody shares it yet.
extern "C" fn take(at: *const Shared) -> *const Shared {
    match shared(at).shared.try_update(AcqRel, Relaxed, |count| (count != -1).then_some(count + 1)) {
        Ok(_) => at,
        Err(_) => core::ptr::null(),
    }
}
extern "C" fn no_ender(_: *const Shared, _: *const Type) -> *const u8 {
    core::ptr::null()
}

from_caller! {
    t_lock rsi lock;
    t_wait rdx wait;
    t_wait_until rcx wait_until;
    t_join rsi join;
    t_detach rsi detach;
    t_throw_number rdx throw_number;
    t_message rcx message;
}

/// Each without `__ZNSt3__1`, which all have before it.
static NAMES: &[Name] = table! {
    "5mutex4lockEv" t_lock;
    "5mutex8try_lockEv" try_lock;
    "5mutex6unlockEv" unlock;
    "5mutexD1Ev" end_lock;
    "5mutexD2Ev" end_lock;
    "15recursive_mutexC1Ev" new_recursive;
    "15recursive_mutexC2Ev" new_recursive;
    "15recursive_mutex4lockEv" t_lock;
    "15recursive_mutex8try_lockEv" try_lock;
    "15recursive_mutex6unlockEv" unlock;
    "15recursive_mutexD1Ev" end_lock;
    "15recursive_mutexD2Ev" end_lock;
    "18condition_variable10notify_oneEv" tell_one;
    "18condition_variable10notify_allEv" tell_all;
    "18condition_variable4waitERNS_11unique_lockINS_5mutexEEE" t_wait;
    "18condition_variable15__do_timed_waitERNS_11unique_lockINS_5mutexEEENS_6chrono10time_pointINS5_12system_clockENS5_8durationIxNS_5ratioILl1ELl1000000000EEEEEEE" t_wait_until;
    "18condition_variableD1Ev" end_condition;
    "18condition_variableD2Ev" end_condition;
    "6thread4joinEv" t_join;
    "6thread6detachEv" t_detach;
    "6threadD1Ev" end_thread;
    "6threadD2Ev" end_thread;
    "6thread20hardware_concurrencyEv" processors;
    "11this_thread9sleep_forERKNS_6chrono8durationIxNS_5ratioILl1ELl1000000000EEEEE" sleep;
    "15__thread_structC1Ev" new_left;
    "15__thread_structC2Ev" new_left;
    "15__thread_structD1Ev" nothing;
    "15__thread_structD2Ev" nothing;
    "19__thread_local_dataEv" left_key;
    "20__throw_system_errorEiPKc" t_throw_number;
    "15system_categoryEv" system_category;
    "16generic_categoryEv" generic_category;
    "12system_errorC1ENS_10error_codeEPKc" error_code_text;
    "12system_errorC2ENS_10error_codeEPKc" error_code_text;
    "12system_errorC1ENS_10error_codeERKNS_12basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEEE" error_code_string;
    "12system_errorC2ENS_10error_codeERKNS_12basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEEE" error_code_string;
    "12system_errorC1ENS_10error_codeE" error_code;
    "12system_errorC2ENS_10error_codeE" error_code;
    "12system_errorC1EiRKNS_14error_categoryEPKc" error_number_text;
    "12system_errorC1EiRKNS_14error_categoryERKNS_12basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEEE" error_number_string;
    "12system_errorC1EiRKNS_14error_categoryE" error_number;
    "14__shared_countD1Ev" nothing;
    "14__shared_countD2Ev" nothing;
    "14__shared_count12__add_sharedEv" share;
    "19__shared_weak_countD1Ev" nothing;
    "19__shared_weak_countD2Ev" nothing;
    "19__shared_weak_count12__add_sharedEv" share;
    "19__shared_weak_count10__add_weakEv" know;
    "19__shared_weak_count16__release_sharedEv" unshare;
    "19__shared_weak_count14__release_weakEv" forget;
    "19__shared_weak_count4lockEv" take;
};

pub fn find(name: &str) -> Option<*const ()> {
    match name {
        "__ZNKSt3__119__shared_weak_count13__get_deleterERKSt9type_info" => return Some(no_ender as *const ()),
        "__ZTINSt3__114error_categoryE" => return Some((&raw const CATEGORY).cast()),
        "__ZTINSt3__114__shared_countE" => return Some((&raw const COUNT).cast()),
        "__ZTINSt3__119__shared_weak_countE" => return Some((&raw const WEAK_COUNT).cast()),
        _ => {}
    }
    let own = name.strip_prefix("__ZNSt3__1")?;
    NAMES.iter().find(|n| n.0 == own).map(|n| n.1)
}
