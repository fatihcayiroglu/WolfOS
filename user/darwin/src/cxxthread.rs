//! C++'s threads and locks: what libc++ has of them outside its headers. Each is
//! one of `pthread`'s, as it is published.

use core::{ptr::null_mut, sync::atomic::{AtomicU64, Ordering::Release}};

use crate::{
    cxx,
    cxxlib::{self, Text},
    lock::Shared,
    memory,
    raw::{get, put, text},
    string,
    thread::{self, Condition, Mutex, Thread},
    unwind::{Caller, from_caller},
};

/// `std::error_code`: a number, and whose.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Code {
    value: i32,
    of: *const Category,
}
/// `std::error_category`: only its functions.
#[repr(C)]
pub struct Category(&'static Asks);
#[repr(C)]
struct Asks {
    end: extern "C" fn(*const Category),
    delete: extern "C" fn(*const Category),
    name: extern "C" fn(*const Category) -> *const u8,
    usual: extern "C" fn(*const Category, i32) -> Code,
    means: extern "C" fn(*const Category, i32, *const Code) -> bool,
    is: extern "C" fn(*const Category, *const Code, i32) -> bool,
    /// `std::string message(int)`
    says: extern "C" fn(),
}
static GENERIC: Category = Category(&Asks { end, delete: end, name: name::<0>, usual, means, is, says: t_says });
static SYSTEM: Category = Category(&Asks { end, delete: end, name: name::<1>, usual, means, is, says: t_says });
extern "C" fn end(_: *const Category) {}
extern "C" fn name<const N: usize>(_: *const Category) -> *const u8 {
    [c"generic", c"system"][N].as_ptr().cast()
}
extern "C" fn usual(_: *const Category, value: i32) -> Code {
    Code { value, of: &GENERIC }
}
extern "C" fn means(_: *const Category, value: i32, other: *const Code) -> bool {
    get(other).value == value && core::ptr::eq(get(other).of, &GENERIC)
}
extern "C" fn is(own: *const Category, code: *const Code, value: i32) -> bool {
    get(code).value == value && core::ptr::eq(get(code).of, own)
}
extern "C" fn says(to: *mut Text, _: *const Category, value: i32, caller: *const Caller) {
    cxxlib::make(to, text(string::strerror(value)), caller);
}
extern "C" fn generic() -> *const Category {
    &GENERIC
}
extern "C" fn system() -> *const Category {
    &SYSTEM
}

fn failed(value: i32, what: &str, caller: *const Caller) -> ! {
    let why = alloc::string::String::from_utf8_lossy(text(string::strerror(value))).into_owned();
    cxx::throw_code(Code { value, of: &SYSTEM }, &alloc::format!("{what}: {why}"), caller)
}
fn checked(value: i32, what: &str, caller: *const Caller) {
    if value != 0 {
        failed(value, what, caller);
    }
}
extern "C" fn system_error(value: i32, what: *const u8, caller: *const Caller) -> ! {
    failed(value, &alloc::string::String::from_utf8_lossy(text(what)), caller)
}

extern "C" fn mutex_lock(at: *const Mutex, caller: *const Caller) {
    checked(thread::pthread_mutex_lock(at), "mutex lock failed", caller);
}
extern "C" fn mutex_try(at: *const Mutex) -> bool {
    thread::pthread_mutex_trylock(at) == 0
}
extern "C" fn mutex_again(at: *mut Mutex, caller: *const Caller) {
    let mut kind = [0u64; 2];
    thread::pthread_mutexattr_init(kind.as_mut_ptr());
    thread::pthread_mutexattr_settype(kind.as_mut_ptr(), 2);
    checked(thread::pthread_mutex_init(at, kind.as_ptr()), "recursive_mutex constructor failed", caller);
}
/// `unique_lock`: whose lock, and whether it is shut.
#[repr(C)]
#[derive(Clone, Copy)]
struct Held(*const Mutex, bool);
extern "C" fn wait(at: *const Condition, with: *const Held, caller: *const Caller) {
    let with = get(with);
    if !with.1 {
        failed(1, "condition_variable::wait: mutex not locked", caller);
    }
    checked(thread::pthread_cond_wait(at, with.0), "condition_variable wait failed", caller);
}
/// Until a time of the usual clock, in nanoseconds.
extern "C" fn wait_until(at: *const Condition, with: *const Held, until: i64, caller: *const Caller) {
    let with = get(with);
    if !with.1 {
        failed(1, "condition_variable::timed wait: mutex not locked", caller);
    }
    let until = until.max(0);
    let answer = thread::pthread_cond_timedwait(at, with.0, &[until / 1_000_000_000, until % 1_000_000_000]);
    checked(if answer == 60 { 0 } else { answer }, "condition_variable timed_wait failed", caller);
}

extern "C" fn join(at: *mut *const Thread, caller: *const Caller) {
    let answer = if get(at).is_null() { 22 } else { thread::pthread_join(get(at), null_mut()) };
    put(at, core::ptr::null());
    checked(answer, "thread::join failed", caller);
}
extern "C" fn detach(at: *mut *const Thread, caller: *const Caller) {
    let answer = if get(at).is_null() { 22 } else { thread::pthread_detach(get(at)) };
    put(at, core::ptr::null());
    checked(answer, "thread::detach failed", caller);
}
/// A thread nobody waits for ends the program.
extern "C" fn thread_end(at: *const *const Thread) {
    if !get(at).is_null() {
        cxx::terminate();
    }
}
extern "C" fn processors() -> u32 {
    crate::system::processors() as u32
}
extern "C" fn sleep(how_long: *const i64) {
    let long = get(how_long);
    if long > 0 {
        crate::time::nanosleep([long / 1_000_000_000, long % 1_000_000_000].as_ptr().cast(), null_mut());
    }
}

/// `__thread_specific_ptr<__thread_struct>`: the key by which each thread has
/// its own, and that is given back when the thread ends.
extern "C" fn own_data() -> *const AtomicU64 {
    static KEY: AtomicU64 = AtomicU64::new(0);
    static MADE: Shared<bool> = Shared::new(false);
    extern "C" fn give_back(at: *mut u8) {
        own_end(at.cast());
        memory::free(at);
    }
    let mut made = MADE.take();
    if !*made {
        let mut key = 0;
        thread::pthread_key_create(&mut key, Some(give_back));
        KEY.store(key, Release);
        *made = true;
    }
    &KEY
}
/// What a thread still has to do when it ends: `notify_all_at_thread_exit`'s,
/// of which there are none here, so that it is a word that is empty.
extern "C" fn own_begin(at: *mut usize) {
    put(at, 0);
}
extern "C" fn own_end(at: *mut usize) {
    put(at, 0);
}

from_caller! {
    t_says rcx says;
    t_system_error rdx system_error;
    t_lock rsi mutex_lock;
    t_again rsi mutex_again;
    t_wait rdx wait;
    t_wait_until rcx wait_until;
    t_join rsi join;
    t_detach rsi detach;
}

struct Name(&'static str, *const ());
// SAFETY: it is only an address.
unsafe impl Sync for Name {}
macro_rules! table {
    ($($name:literal $what:path;)*) => { &[$(Name($name, $what as *const ()),)*] };
}
/// All begin with `__ZNSt3__1`.
static NAMES: &[Name] = table! {
    "20__throw_system_errorEiPKc" t_system_error;
    "16generic_categoryEv" generic;
    "15system_categoryEv" system;
    "5mutex4lockEv" t_lock;
    "5mutex8try_lockEv" mutex_try;
    "5mutex6unlockEv" thread::pthread_mutex_unlock;
    "5mutexD1Ev" thread::pthread_mutex_destroy;
    "15recursive_mutexC1Ev" t_again;
    "15recursive_mutexD1Ev" thread::pthread_mutex_destroy;
    "15recursive_mutex4lockEv" t_lock;
    "15recursive_mutex8try_lockEv" mutex_try;
    "15recursive_mutex6unlockEv" thread::pthread_mutex_unlock;
    "18condition_variable10notify_oneEv" thread::pthread_cond_signal;
    "18condition_variable10notify_allEv" thread::pthread_cond_broadcast;
    "18condition_variable4waitERNS_11unique_lockINS_5mutexEEE" t_wait;
    "18condition_variable15__do_timed_waitERNS_11unique_lockINS_5mutexEEENS_6chrono10time_pointINS5_12system_clockENS5_8durationIxNS_5ratioILl1ELl1000000000EEEEEEE" t_wait_until;
    "18condition_variableD1Ev" thread::pthread_cond_destroy;
    "6thread4joinEv" t_join;
    "6thread6detachEv" t_detach;
    "6threadD1Ev" thread_end;
    "6thread20hardware_concurrencyEv" processors;
    "11this_thread9sleep_forERKNS_6chrono8durationIxNS_5ratioILl1ELl1000000000EEEEE" sleep;
    "19__thread_local_dataEv" own_data;
    "15__thread_structC1Ev" own_begin;
    "15__thread_structD1Ev" own_end;
};
pub fn find(name: &str) -> Option<*const ()> {
    let own = name.strip_prefix("__ZNSt3__1")?;
    NAMES.iter().find(|n| n.0 == own).map(|n| n.1)
}
