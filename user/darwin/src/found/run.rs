//! Run loops: timers, what is to be done later, and waiting for what comes from
//! outside; `NSThread` and locks.

use alloc::vec::Vec;
use core::{
    cell::Cell,
    ptr::null_mut,
    sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, AtomicU32, Ordering::*},
};

use super::{Held, dates, on_main, one_for_all};
use crate::{
    block, dispatch,
    lock::{Again, Shared, wait as wait_for, wake},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
    sys::sys,
    thread, time,
};
use wolfos_macho::abi::errno;

#[derive(Default)]
struct Timer {
    /// When next, by the date.
    at: Cell<f64>,
    every: Cell<f64>,
    target: Held,
    what: Cell<usize>,
    block: Held,
    info: Held,
    over: Cell<bool>,
    /// For one message of `performSelector:afterDelay:`, which has a word.
    message: Cell<bool>,
}
keeps!(Timer);
#[derive(Default)]
struct Thread {
    target: Held,
    what: Cell<usize>,
    with: Held,
    done: AtomicBool,
    cancelled: AtomicBool,
    main: Cell<bool>,
    table: Held,
}
keeps!(Thread);
struct Lock {
    lock: Again,
    /// `NSCondition`: how often it was told.
    told: AtomicU32,
}
impl Default for Lock {
    fn default() -> Self {
        Self { lock: Again::new(), told: AtomicU32::new(0) }
    }
}
keeps!(Lock);

pub const CLASSES: &[Own] = &[
    Own { name: "NSTimer", parent: "NSObject", keeps: keeping::<Timer>(), does: does! {
        "invalidate" timer_end; "isValid" timer_is_valid; "fire" timer_fire; "userInfo" timer_info; "timeInterval" timer_every; "fireDate" timer_at; "setFireDate:" timer_set_at; "setTolerance:" ignored;
        "initWithFireDate:interval:target:selector:userInfo:repeats:" timer_init;
    }, class_does: does! {
        "scheduledTimerWithTimeInterval:target:selector:userInfo:repeats:" timer_start; "timerWithTimeInterval:target:selector:userInfo:repeats:" timer_new;
        "scheduledTimerWithTimeInterval:repeats:block:" timer_start_block; "timerWithTimeInterval:repeats:block:" timer_new_block;
    } },
    Own { name: "NSRunLoop", parent: "NSObject", keeps: None, does: does! {
        "run" run; "runUntilDate:" run_until; "runMode:beforeDate:" run_mode; "addTimer:forMode:" add_timer; "currentMode" super::none; "limitDateForMode:" limit;
        "performBlock:" perform_block;
    }, class_does: does! { "currentRunLoop" this_loop; "mainRunLoop" this_loop; } },
    Own { name: "NSThread", parent: "NSObject", keeps: keeping::<Thread>(), does: does! {
        "initWithTarget:selector:object:" thread_init; "start" thread_start; "isMainThread" thread_is_main; "isFinished" thread_is_done; "main" thread_run; "setName:" ignored; "threadDictionary" thread_table;
        "isExecuting" thread_is_running; "cancel" thread_cancel; "isCancelled" thread_is_cancelled; "setStackSize:" ignored;
    }, class_does: does! {
        "currentThread" thread_this; "mainThread" thread_main; "isMainThread" is_main; "sleepForTimeInterval:" sleep; "sleepUntilDate:" sleep_until;
        "detachNewThreadSelector:toTarget:withObject:" thread_detach; "isMultiThreaded" is_many;
    } },
    Own { name: "NSLock", parent: "NSObject", keeps: keeping::<Lock>(), does: does! { "lock" lock; "unlock" unlock; "tryLock" try_lock; "setName:" ignored; }, class_does: &[] },
    Own { name: "NSRecursiveLock", parent: "NSLock", keeps: None, does: &[], class_does: &[] },
    Own { name: "NSCondition", parent: "NSLock", keeps: None, does: does! { "wait" wait_told; "waitUntilDate:" wait_told_until; "signal" tell_one; "broadcast" tell_all; }, class_does: &[] },
];

extern "C" fn ignored(_: Id, _: Sel, _: usize) {}

// Timers.

/// Those that run, each with its thread's number.
static TIMERS: Shared<Vec<(usize, u32)>> = Shared::new(Vec::new());

fn timer(every: f64, repeats: bool) -> Id {
    let new = objc::create(objc::class("NSTimer"), 0);
    let kept = kept::<Timer>(new);
    let every = every.max(0.0001);
    kept.at.set(dates::right_now() + every);
    kept.every.set(if repeats { every } else { 0. });
    objc::autorelease(new)
}
extern "C" fn timer_new(_: Id, _: Sel, every: f64, target: Id, what: Sel, info: Id, repeats: bool) -> Id {
    let new = timer(every, repeats);
    let kept = kept::<Timer>(new);
    kept.target.set(target);
    kept.what.set(what as usize);
    kept.info.set(info);
    new
}
#[allow(clippy::too_many_arguments)] // Apple's method has as many.
extern "C" fn timer_init(object: Id, _: Sel, at: Id, every: f64, target: Id, what: Sel, info: Id, repeats: bool) -> Id {
    let kept = kept::<Timer>(object);
    kept.at.set(dates::seconds(at));
    kept.every.set(if repeats { every.max(0.0001) } else { 0. });
    kept.target.set(target);
    kept.what.set(what as usize);
    kept.info.set(info);
    object
}
extern "C" fn timer_new_block(_: Id, _: Sel, every: f64, repeats: bool, what: Id) -> Id {
    let new = timer(every, repeats);
    kept::<Timer>(new).block.set_copy(what);
    new
}
fn start(timer: Id) {
    let mut all = TIMERS.take();
    if !all.iter().any(|one| one.0 == timer as usize) {
        all.push((objc::retain(timer) as usize, thread::me().number()));
    }
}
extern "C" fn timer_start(class: Id, name: Sel, every: f64, target: Id, what: Sel, info: Id, repeats: bool) -> Id {
    let new = timer_new(class, name, every, target, what, info, repeats);
    start(new);
    new
}
extern "C" fn timer_start_block(class: Id, name: Sel, every: f64, repeats: bool, what: Id) -> Id {
    let new = timer_new_block(class, name, every, repeats, what);
    start(new);
    new
}
extern "C" fn timer_end(object: Id, _: Sel) {
    let kept = kept::<Timer>(object);
    kept.over.set(true);
    let mut all = TIMERS.take();
    let at = all.iter().position(|one| one.0 == object as usize);
    if let Some(at) = at {
        all.swap_remove(at);
    }
    drop(all);
    if at.is_some() {
        // Whoever ends it may be what it holds, so these go with the pool.
        for held in [&kept.target, &kept.block, &kept.info] {
            objc::autorelease(objc::retain(held.get()));
            held.set(null_mut());
        }
        objc::autorelease(object);
    }
}
extern "C" fn timer_is_valid(object: Id, _: Sel) -> bool {
    !kept::<Timer>(object).over.get()
}
extern "C" fn timer_info(object: Id, _: Sel) -> Id {
    kept::<Timer>(object).info.get()
}
extern "C" fn timer_every(object: Id, _: Sel) -> f64 {
    kept::<Timer>(object).every.get()
}
extern "C" fn timer_at(object: Id, _: Sel) -> Id {
    dates::make(kept::<Timer>(object).at.get())
}
extern "C" fn timer_set_at(object: Id, _: Sel, at: Id) {
    kept::<Timer>(object).at.set(dates::seconds(at));
}
extern "C" fn timer_fire(object: Id, name: Sel) {
    let kept = kept::<Timer>(object);
    if kept.over.get() {
        return;
    }
    objc::retain(object);
    let (target, block, what, info) = (objc::retain(kept.target.get()), objc::retain(kept.block.get()), kept.what.get() as Sel, objc::retain(kept.info.get()));
    if kept.every.get() == 0. {
        timer_end(object, name);
    } else {
        // Times that were missed are left out.
        let now = dates::right_now();
        let missed = libm::floor((now - kept.at.get()) / kept.every.get()).max(0.);
        kept.at.set(kept.at.get() + kept.every.get() * (missed + 1.));
    }
    if block.is_null() {
        super::perform(target, what, what, if kept.message.get() { info } else { object }, null_mut());
    } else {
        block::call_with(block, object as usize);
    }
    for one in [target, block, info, object] {
        objc::release(one);
    }
}
fn own_timers() -> Vec<Id> {
    let me = thread::me().number();
    TIMERS.take().iter().filter(|one| one.1 == me).map(|one| one.0 as Id).collect()
}
fn at(timer: Id) -> f64 {
    kept::<Timer>(timer).at.get()
}

pub extern "C" fn perform_later(object: Id, _: Sel, what: Sel, with: Id, after: f64) {
    let new = timer(after, false);
    let kept = kept::<Timer>(new);
    kept.target.set(object);
    kept.what.set(what as usize);
    kept.info.set(with);
    kept.message.set(true);
    start(new);
}
fn cancel_some(object: Id, is: impl Fn(&Timer) -> bool) {
    for one in own_timers() {
        let kept = kept::<Timer>(one);
        if kept.message.get() && kept.target.get() == object && is(kept) {
            timer_end(one, sel!("invalidate"));
        }
    }
}
pub extern "C" fn cancel_all(_: Id, _: Sel, object: Id) {
    cancel_some(object, |_| true);
}
pub extern "C" fn cancel(_: Id, _: Sel, object: Id, what: Sel, with: Id) {
    cancel_some(object, |one| one.what.get() == what as usize && super::alike(one.info.get(), with));
}
pub extern "C" fn perform_behind(object: Id, name: Sel, what: Sel, with: Id) {
    thread_detach(objc::class("NSThread").cast(), name, what, object, with);
}
/// A message for the first thread, and whether this one waits for it.
struct Message {
    object: Id,
    what: Sel,
    with: Id,
    done: AtomicU32,
    waits: bool,
}
pub extern "C" fn perform_on_main(object: Id, name: Sel, what: Sel, with: Id, waits: bool) {
    extern "C" fn deliver(message: *mut u8) {
        // SAFETY: it is there until it is done.
        let it = unsafe { &*message.cast::<Message>() };
        super::perform(it.object, it.what, it.what, it.with, null_mut());
        objc::release(it.object);
        objc::release(it.with);
        if it.waits {
            it.done.store(1, Release);
            wake(&it.done, 1);
        } else {
            // SAFETY: nobody else has it.
            drop(unsafe { alloc::boxed::Box::from_raw(message.cast::<Message>()) });
        }
    }
    if on_main() && waits {
        super::perform(object, name, what, with, null_mut());
        return;
    }
    let message = alloc::boxed::Box::into_raw(alloc::boxed::Box::new(Message { object: objc::retain(object), what, with: objc::retain(with), done: AtomicU32::new(0), waits }));
    dispatch::later_f(dispatch::main_queue(), message.cast(), deliver);
    if waits {
        // SAFETY: this thread takes it away below.
        let it = unsafe { &*message };
        while it.done.load(Acquire) == 0 {
            wait_for(&it.done, 0, None);
        }
        // SAFETY: it is done, and nobody else has it.
        drop(unsafe { alloc::boxed::Box::from_raw(message) });
    }
}

// The loop.

/// Wakes the first thread while it waits.
static BELL: AtomicI32 = AtomicI32::new(-1);
fn bell() -> i32 {
    let known = BELL.load(Acquire);
    if known >= 0 {
        return known;
    }
    // Closed when another program is started, and never waited for.
    let new = sys!(290, 0, 0x8_0800).unwrap_or(0) as i32;
    match BELL.compare_exchange(-1, new, AcqRel, Acquire) {
        Ok(_) => new,
        Err(other) => {
            let _ = sys!(3, new);
            other
        }
    }
}
pub fn wake_main() {
    let one = 1u64;
    let _ = sys!(1, bell(), &raw const one, 8);
}
/// What else the first thread waits for: a file, and what then takes what came.
/// It says whether there is something of it already.
pub struct Source {
    pub file: i32,
    pub take: fn() -> bool,
    /// When it has something even if nothing comes.
    pub next: fn() -> f64,
}
static SOURCE: AtomicPtr<Source> = AtomicPtr::new(null_mut());
pub fn listen(source: Source) {
    SOURCE.store(alloc::boxed::Box::into_raw(alloc::boxed::Box::new(source)), Release);
}
fn source() -> Option<&'static Source> {
    // SAFETY: once there it stays.
    unsafe { SOURCE.load(Acquire).as_ref() }.filter(|_| on_main())
}

/// Do what is due, waiting for it until `until` at the most: whether anything was.
pub fn turn(until: f64) -> bool {
    loop {
        let mut any = false;
        if on_main() {
            for job in dispatch::take_main() {
                job.run();
                any = true;
            }
            any |= source().is_some_and(|source| (source.take)());
        }
        let now = dates::right_now();
        for timer in own_timers() {
            if at(timer) <= now && own_timers().contains(&timer) {
                objc::pooled(|| timer_fire(timer, sel!("fire")));
                any = true;
            }
        }
        if any {
            return true;
        }
        let known = source().map_or(f64::INFINITY, |source| (source.next)());
        let next = own_timers().into_iter().map(at).fold(until.min(known), f64::min);
        let left = next - dates::right_now();
        if left <= 0. {
            if next < until {
                continue;
            }
            return false;
        }
        rest(left);
    }
}
/// Wait until something comes, `left` seconds at the most.
fn rest(left: f64) {
    let mut files = [[-1i32, 1], [-1, 1]];
    if on_main() {
        files[0][0] = bell();
        if let Some(source) = source() {
            files[1][0] = source.file;
        }
    }
    let milliseconds = libm::ceil((left * 1000.).min(1e6)) as i32;
    if sys!(7, files.as_mut_ptr(), 2, milliseconds) == Err(errno::EINTR) {
        return;
    }
    if files[0][1] >> 16 != 0 {
        let mut count = 0u64;
        let _ = sys!(0, files[0][0], &raw mut count, 8);
    }
}
static STOPPED: AtomicU32 = AtomicU32::new(0);
extern "C" fn run(_: Id, _: Sel) {
    while !own_timers().is_empty() || on_main() {
        turn(f64::INFINITY);
    }
}
extern "C" fn run_until(_: Id, _: Sel, date: Id) {
    let until = dates::seconds(date);
    while dates::right_now() < until {
        turn(until);
    }
}
extern "C" fn run_mode(_: Id, _: Sel, _: Id, date: Id) -> bool {
    turn(dates::seconds(date));
    true
}
extern "C" fn add_timer(_: Id, _: Sel, timer: Id, _: Id) {
    start(timer);
}
extern "C" fn limit(_: Id, _: Sel, _: Id) -> Id {
    own_timers().into_iter().map(at).reduce(f64::min).map_or(null_mut(), dates::make)
}
extern "C" fn perform_block(_: Id, _: Sel, what: Id) {
    let new = timer(0., false);
    kept::<Timer>(new).block.set_copy(what);
    start(new);
}
extern "C" fn this_loop(_: Id, _: Sel) -> Id {
    one_for_all!("NSRunLoop")
}
extern "C" fn cf_run() {
    STOPPED.store(0, Release);
    while STOPPED.load(Acquire) == 0 {
        turn(f64::INFINITY);
    }
}
extern "C" fn cf_stop(_: Id) {
    STOPPED.store(1, Release);
    wake_main();
}
/// 3 for the time was over, 4 for something was done.
extern "C" fn cf_run_in(_: Id, seconds: f64, once: bool) -> i32 {
    let until = dates::right_now() + seconds;
    loop {
        let any = turn(until);
        if any && once {
            return 4;
        }
        if dates::right_now() >= until {
            return 3;
        }
    }
}
extern "C" fn cf_loop() -> Id {
    one_for_all!("NSRunLoop")
}

// Threads.

extern "C" fn thread_init(object: Id, _: Sel, target: Id, what: Sel, with: Id) -> Id {
    let kept = kept::<Thread>(object);
    kept.target.set(target);
    kept.what.set(what as usize);
    kept.with.set(with);
    object
}
extern "C" fn thread_body(object: *mut u8) -> *mut u8 {
    THREADS.take().push((thread::me().number(), object as usize));
    send!(object, "main"; ());
    kept::<Thread>(object).done.store(true, Release);
    let me = thread::me().number();
    THREADS.take().retain(|one| one.0 != me);
    objc::release(object);
    null_mut()
}
static THREADS: Shared<Vec<(u32, usize)>> = Shared::new(Vec::new());
extern "C" fn thread_start(object: Id, _: Sel) {
    objc::retain(object);
    let mut new = core::ptr::null();
    // Nobody waits for it.
    let attributes = [0u64, 512 * 1024, 2, 0, 0, 0, 0, 0];
    if thread::pthread_create(&mut new, attributes.as_ptr(), thread_body, object) != 0 {
        super::raise("NSInternalInconsistencyException", "there can not be another thread");
    }
}
extern "C" fn thread_run(object: Id, _: Sel) {
    let kept = kept::<Thread>(object);
    let what = kept.what.get() as Sel;
    if !kept.target.get().is_null() {
        super::perform(kept.target.get(), what, what, kept.with.get(), null_mut());
    }
}
extern "C" fn thread_detach(class: Id, _: Sel, what: Sel, target: Id, with: Id) {
    let new = objc::autorelease(send!(send!(class, "alloc"), "initWithTarget:selector:object:", target, what, with));
    send!(new, "start"; ());
}
extern "C" fn thread_main(_: Id, _: Sel) -> Id {
    let main = one_for_all!("NSThread");
    kept::<Thread>(main).main.set(true);
    main
}
extern "C" fn thread_this(class: Id, name: Sel) -> Id {
    if on_main() {
        return thread_main(class, name);
    }
    let me = thread::me().number();
    let known = THREADS.take().iter().find(|one| one.0 == me).map(|one| one.1 as Id);
    known.unwrap_or_else(|| {
        // One that was started another way.
        let new = objc::new("NSThread");
        THREADS.take().push((me, new as usize));
        new
    })
}
extern "C" fn thread_is_main(object: Id, _: Sel) -> bool {
    kept::<Thread>(object).main.get()
}
extern "C" fn thread_is_done(object: Id, _: Sel) -> bool {
    kept::<Thread>(object).done.load(Acquire)
}
/// It is only told: it looks itself.
extern "C" fn thread_cancel(object: Id, _: Sel) {
    kept::<Thread>(object).cancelled.store(true, Release);
}
extern "C" fn thread_is_cancelled(object: Id, _: Sel) -> bool {
    kept::<Thread>(object).cancelled.load(Acquire)
}
extern "C" fn thread_is_running(object: Id, _: Sel) -> bool {
    let object = object as usize;
    kept::<Thread>(object as Id).main.get() || THREADS.take().iter().any(|one| one.1 == object)
}
extern "C" fn thread_table(object: Id, _: Sel) -> Id {
    let held = &kept::<Thread>(object).table;
    if held.get().is_null() {
        held.set(objc::autorelease(objc::new("NSMutableDictionary")));
    }
    held.get()
}
extern "C" fn is_main(_: Id, _: Sel) -> bool {
    on_main()
}
extern "C" fn is_many(_: Id, _: Sel) -> bool {
    true
}
extern "C" fn sleep(_: Id, _: Sel, seconds: f64) {
    let until = time::now(1) + (seconds.max(0.) * 1e9) as u64;
    while let Some(left) = until.checked_sub(time::now(1)).filter(|&left| left != 0) {
        let time = [left / 1_000_000_000, left % 1_000_000_000];
        let _ = sys!(35, time.as_ptr(), 0);
    }
}
extern "C" fn sleep_until(class: Id, name: Sel, date: Id) {
    sleep(class, name, dates::seconds(date) - dates::right_now());
}

// Locks.

extern "C" fn lock(object: Id, _: Sel) {
    kept::<Lock>(object).lock.shut();
}
extern "C" fn unlock(object: Id, _: Sel) {
    kept::<Lock>(object).lock.open();
}
extern "C" fn try_lock(object: Id, _: Sel) -> bool {
    kept::<Lock>(object).lock.attempt()
}
fn wait_most(object: Id, most: Option<u64>) -> bool {
    let it = kept::<Lock>(object);
    let now = it.told.load(Acquire);
    it.lock.open();
    let told = wait_for(&it.told, now, most);
    it.lock.shut();
    told
}
extern "C" fn wait_told(object: Id, _: Sel) {
    wait_most(object, None);
}
extern "C" fn wait_told_until(object: Id, _: Sel, date: Id) -> bool {
    let left = dates::seconds(date) - dates::right_now();
    left > 0. && wait_most(object, Some((left.min(1e9) * 1e9) as u64))
}
extern "C" fn tell_one(object: Id, _: Sel) {
    let it = kept::<Lock>(object);
    it.told.fetch_add(1, AcqRel);
    wake(&it.told, 1);
}
extern "C" fn tell_all(object: Id, _: Sel) {
    let it = kept::<Lock>(object);
    it.told.fetch_add(1, AcqRel);
    wake(&it.told, u32::MAX >> 1);
}

extern "C" fn cf_wake(_: Id) {
    wake_main();
}

pub fn find_name(name: &str) -> Option<*const ()> {
    Some(match name {
        "_NSDefaultRunLoopMode" | "_kCFRunLoopDefaultMode" => super::constant("kCFRunLoopDefaultMode"),
        "_NSRunLoopCommonModes" | "_kCFRunLoopCommonModes" => super::constant("kCFRunLoopCommonModes"),
        "_CFRunLoopRun" => cf_run as *const (),
        "_CFRunLoopWakeUp" => cf_wake as *const (),
        "_CFRunLoopStop" => cf_stop as *const (),
        "_CFRunLoopRunInMode" => cf_run_in as *const (),
        "_CFRunLoopGetCurrent" | "_CFRunLoopGetMain" => cf_loop as *const (),
        _ => return None,
    })
}
