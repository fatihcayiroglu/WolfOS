//! Apple's `dispatch`: work that others do, one after the other or at once.
//!
//! What waits for the main queue is done by the run loop of the first thread
//! (`found::run`). Everything else is done by a few threads that end when there
//! was nothing to do for a while.

use alloc::{collections::VecDeque, vec::Vec};
use core::{
    ptr::{null, null_mut},
    sync::atomic::{AtomicU32, Ordering::*},
};

use crate::{
    block,
    found::run,
    lock::{Shared, wait, wake},
    objc::{self, Id, Own, does, keeping, keeps, kept},
    sys::sys,
    thread, time,
};
use wolfos_macho::abi::errno;

type Does = extern "C" fn(*mut u8);

/// One thing to do: a function and its word, and what is told that it is done.
pub struct Job {
    does: Does,
    with: *mut u8,
    group: Id,
}
// SAFETY: whoever gave it gave it to be done by another.
unsafe impl Send for Job {}
extern "C" fn do_block(what: *mut u8) {
    block::call(what);
    objc::release(what);
}
impl Job {
    fn of_block(what: Id) -> Self {
        Self { does: do_block, with: block::copy(what), group: null_mut() }
    }
    fn of(does: Does, with: *mut u8) -> Self {
        Self { does, with, group: null_mut() }
    }
    pub fn run(self) {
        objc::pooled(|| (self.does)(self.with));
        if !self.group.is_null() {
            group_leave(self.group);
            objc::release(self.group);
        }
    }
}

/// How often one may go on.
#[derive(Default)]
struct Semaphore {
    value: AtomicU32,
    waits: AtomicU32,
}
keeps!(Semaphore);
#[derive(Default)]
struct Queue {
    jobs: Many,
    /// 1 while something of it is done.
    busy: AtomicU32,
    /// 0 one after the other, 1 all at once, 2 the first thread's.
    kind: AtomicU32,
}
keeps!(Queue);
struct Many(Shared<VecDeque<Job>>);
impl Default for Many {
    fn default() -> Self {
        Self(Shared::new(VecDeque::new()))
    }
}
#[derive(Default)]
struct Group {
    left: AtomicU32,
    then: Later,
}
keeps!(Group);
/// What is done when all of a group is, and where.
struct Later(Shared<Vec<(Id, Job)>>);
impl Default for Later {
    fn default() -> Self {
        Self(Shared::new(Vec::new()))
    }
}

pub const CLASSES: &[Own] = &[
    Own { name: "OS_dispatch_semaphore", parent: "NSObject", keeps: keeping::<Semaphore>(), does: &[], class_does: &[] },
    Own { name: "OS_dispatch_queue", parent: "NSObject", keeps: keeping::<Queue>(), does: &[], class_does: &[] },
    Own { name: "OS_dispatch_group", parent: "NSObject", keeps: keeping::<Group>(), does: &[], class_does: &[] },
    Own { name: "OS_dispatch_queue_global", parent: "OS_dispatch_queue", keeps: None, does: does! {
        "retain" block::same; "release" block::nothing; "retainCount" block::many;
    }, class_does: &[] },
];

// Waiting.

extern "C" fn semaphore_new(value: i64) -> Id {
    let Ok(value) = u32::try_from(value) else { return null_mut() };
    let new = objc::create(objc::class("OS_dispatch_semaphore"), 0);
    kept::<Semaphore>(new).value.store(value, Relaxed);
    new
}
/// Whether it woke one.
extern "C" fn semaphore_signal(at: Id) -> i64 {
    let semaphore = kept::<Semaphore>(at);
    semaphore.value.fetch_add(1, Release);
    if semaphore.waits.load(SeqCst) == 0 { 0 } else { wake(&semaphore.value, 1) as i64 }
}
/// How much of the time until `until`, one of `dispatch_time`, is left.
fn left(until: u64) -> Result<Option<u64>, ()> {
    match until {
        u64::MAX => Ok(None),
        0 => Err(()),
        until => until.checked_sub(time::now(1)).filter(|&left| left != 0).map(Some).ok_or(()),
    }
}
/// Not 0 if the time is over.
extern "C" fn semaphore_wait(at: Id, until: u64) -> i64 {
    let semaphore = kept::<Semaphore>(at);
    loop {
        if semaphore.value.try_update(Acquire, Relaxed, |n| n.checked_sub(1)).is_ok() {
            return 0;
        }
        let Ok(most) = left(until) else { return errno::EAGAIN.into() };
        semaphore.waits.fetch_add(1, SeqCst);
        wait(&semaphore.value, 0, most);
        semaphore.waits.fetch_sub(1, SeqCst);
    }
}

// Those who do it.

static JOBS: Shared<VecDeque<Job>> = Shared::new(VecDeque::new());
/// How many jobs were ever given: what the others wait for.
static GIVEN: AtomicU32 = AtomicU32::new(0);
static IDLE: AtomicU32 = AtomicU32::new(0);
static WORKERS: AtomicU32 = AtomicU32::new(0);
const MOST: u32 = 16;

extern "C" fn worker(_: *mut u8) -> *mut u8 {
    loop {
        let seen = GIVEN.load(Acquire);
        let job = JOBS.take().pop_front();
        if let Some(job) = job {
            job.run();
            continue;
        }
        IDLE.fetch_add(1, AcqRel);
        let more = wait(&GIVEN, seen, Some(5_000_000_000));
        IDLE.fetch_sub(1, AcqRel);
        if !more && JOBS.take().is_empty() {
            WORKERS.fetch_sub(1, AcqRel);
            // One that was given in between is for who starts next.
            if JOBS.take().is_empty() {
                return null_mut();
            }
            WORKERS.fetch_add(1, AcqRel);
        }
    }
}
fn give(job: Job) {
    JOBS.take().push_back(job);
    GIVEN.fetch_add(1, AcqRel);
    if IDLE.load(Acquire) == 0 && WORKERS.load(Acquire) < MOST {
        let mut new = null();
        let attributes = [0u64, 512 * 1024, 2, 0, 0, 0, 0, 0];
        if thread::pthread_create(&mut new, attributes.as_ptr(), worker, null_mut()) == 0 {
            WORKERS.fetch_add(1, AcqRel);
            return;
        }
        if WORKERS.load(Acquire) == 0 {
            // Nobody else can: it is done here.
            let job = JOBS.take().pop_back();
            if let Some(job) = job {
                job.run();
            }
        }
    }
    wake(&GIVEN, 1);
}

/// Do what a queue has, one after the other.
extern "C" fn drain(queue: *mut u8) {
    let it = kept::<Queue>(queue);
    loop {
        let job = it.jobs.0.take().pop_front();
        match job {
            Some(job) => job.run(),
            None => {
                it.busy.store(0, SeqCst);
                wake(&it.busy, u32::MAX >> 1);
                if it.jobs.0.take().is_empty() || it.busy.swap(1, SeqCst) != 0 {
                    break;
                }
            }
        }
    }
    objc::release(queue);
}
fn push(queue: Id, job: Job) {
    let it = kept::<Queue>(queue);
    match it.kind.load(Relaxed) {
        1 => give(job),
        2 => {
            it.jobs.0.take().push_back(job);
            run::wake_main();
        }
        _ => {
            it.jobs.0.take().push_back(job);
            if it.busy.swap(1, SeqCst) == 0 {
                objc::retain(queue);
                give(Job::of(drain, queue));
            }
        }
    }
}
/// What the first thread has to do now, taken: more may come while it is done.
pub fn take_main() -> Vec<Job> {
    kept::<Queue>(main_queue()).jobs.0.take().drain(..).collect()
}

pub fn main_queue() -> Id {
    static MAIN: core::sync::atomic::AtomicPtr<u8> = core::sync::atomic::AtomicPtr::new(null_mut());
    global_of(&MAIN, 2)
}
fn global_of(place: &core::sync::atomic::AtomicPtr<u8>, kind: u32) -> Id {
    let queue = crate::found::only("OS_dispatch_queue_global", place);
    kept::<Queue>(queue).kind.store(kind, Relaxed);
    queue
}
pub extern "C" fn global_queue(_: isize, _: usize) -> Id {
    static ALL: core::sync::atomic::AtomicPtr<u8> = core::sync::atomic::AtomicPtr::new(null_mut());
    global_of(&ALL, 1)
}
static CONCURRENT: [usize; 2] = [0; 2];
extern "C" fn queue_new(_: *const u8, attributes: *const usize) -> Id {
    let new = objc::create(objc::class("OS_dispatch_queue"), 0);
    kept::<Queue>(new).kind.store((attributes == CONCURRENT.as_ptr()).into(), Relaxed);
    new
}

extern "C" fn later(queue: Id, what: Id) {
    push(queue, Job::of_block(what));
}
pub extern "C" fn later_f(queue: Id, with: *mut u8, does: Does) {
    push(queue, Job::of(does, with));
}
fn now(queue: Id, work: impl FnOnce(), job: impl FnOnce() -> Job) {
    let it = kept::<Queue>(queue);
    match it.kind.load(Relaxed) {
        1 => work(),
        2 => {
            // The first thread does it, and this one waits.
            let group = group_new();
            group_push(group, queue, job());
            group_wait(group, u64::MAX);
            objc::release(group);
        }
        _ => {
            while it.busy.swap(1, SeqCst) != 0 {
                wait(&it.busy, 1, None);
            }
            work();
            objc::retain(queue);
            drain(queue);
        }
    }
}
extern "C" fn sync(queue: Id, what: Id) {
    now(queue, || block::call(what), || Job::of_block(what));
}
extern "C" fn sync_f(queue: Id, with: *mut u8, does: Does) {
    now(queue, || does(with), || Job::of(does, with));
}
struct Delayed {
    at: u64,
    queue: Id,
    job: Job,
}
extern "C" fn after_it(with: *mut u8) {
    // SAFETY: `push_after` made it, for this one call.
    let Delayed { at, queue, job } = *unsafe { alloc::boxed::Box::from_raw(with.cast::<Delayed>()) };
    while let Ok(Some(left)) = left(at) {
        let time = [left / 1_000_000_000, left % 1_000_000_000];
        let _ = sys!(35, time.as_ptr(), 0);
    }
    push(queue, job);
    objc::release(queue);
}
fn push_after(at: u64, queue: Id, job: Job) {
    if at == u64::MAX {
        return;
    }
    let delayed = alloc::boxed::Box::new(Delayed { at, queue: objc::retain(queue), job });
    give(Job::of(after_it, alloc::boxed::Box::into_raw(delayed).cast()));
}
extern "C" fn after(at: u64, queue: Id, what: Id) {
    push_after(at, queue, Job::of_block(what));
}
extern "C" fn after_f(at: u64, queue: Id, with: *mut u8, does: Does) {
    push_after(at, queue, Job::of(does, with));
}
extern "C" fn apply(count: usize, _: Id, what: Id) {
    for n in 0..count {
        block::call_with(what, n);
    }
}

// Several things that are waited for together.

extern "C" fn group_new() -> Id {
    objc::create(objc::class("OS_dispatch_group"), 0)
}
extern "C" fn group_enter(group: Id) {
    kept::<Group>(group).left.fetch_add(1, AcqRel);
}
extern "C" fn group_leave(group: Id) {
    let it = kept::<Group>(group);
    if it.left.fetch_sub(1, AcqRel) == 1 {
        wake(&it.left, u32::MAX >> 1);
        let all: Vec<(Id, Job)> = it.then.0.take().drain(..).collect();
        for (queue, job) in all {
            push(queue, job);
        }
    }
}
fn group_push(group: Id, queue: Id, job: Job) {
    group_enter(group);
    push(queue, Job { group: objc::retain(group), ..job });
}
extern "C" fn group_later(group: Id, queue: Id, what: Id) {
    group_push(group, queue, Job::of_block(what));
}
extern "C" fn group_later_f(group: Id, queue: Id, with: *mut u8, does: Does) {
    group_push(group, queue, Job::of(does, with));
}
fn group_then(group: Id, queue: Id, job: Job) {
    let it = kept::<Group>(group);
    let mut then = it.then.0.take();
    if it.left.load(Acquire) == 0 {
        drop(then);
        push(queue, job);
    } else {
        then.push((queue, job));
    }
}
extern "C" fn group_notify(group: Id, queue: Id, what: Id) {
    group_then(group, queue, Job::of_block(what));
}
extern "C" fn group_notify_f(group: Id, queue: Id, with: *mut u8, does: Does) {
    group_then(group, queue, Job::of(does, with));
}
extern "C" fn group_wait(group: Id, until: u64) -> i64 {
    let it = kept::<Group>(group);
    loop {
        let now = it.left.load(Acquire);
        if now == 0 {
            return 0;
        }
        let Ok(most) = left(until) else { return errno::EAGAIN.into() };
        wait(&it.left, now, most);
    }
}
extern "C" fn retain(object: Id) {
    objc::retain(object);
}
extern "C" fn release(object: Id) {
    objc::release(object);
}
extern "C" fn main_forever() -> ! {
    loop {
        run::turn(f64::INFINITY);
    }
}
extern "C" fn label(_: Id) -> *const u8 {
    c"".as_ptr().cast()
}

pub fn find_name(name: &str) -> Option<*const ()> {
    Some(match name.strip_prefix("_dispatch_").or_else(|| name.strip_prefix("__dispatch_").filter(|rest| matches!(*rest, "main_q" | "queue_attr_concurrent")))? {
        "main_q" => main_queue().cast_const().cast(),
        "queue_attr_concurrent" => CONCURRENT.as_ptr().cast(),
        "semaphore_create" => semaphore_new as *const (),
        "semaphore_signal" => semaphore_signal as *const (),
        "semaphore_wait" => semaphore_wait as *const (),
        "retain" => retain as *const (),
        "release" => release as *const (),
        "get_global_queue" => global_queue as *const (),
        "queue_create" => queue_new as *const (),
        "queue_get_label" => label as *const (),
        "async" | "barrier_async" => later as *const (),
        "async_f" => later_f as *const (),
        "sync" | "barrier_sync" => sync as *const (),
        "sync_f" => sync_f as *const (),
        "after" => after as *const (),
        "after_f" => after_f as *const (),
        "apply" => apply as *const (),
        "main" => main_forever as *const (),
        "group_create" => group_new as *const (),
        "group_enter" => group_enter as *const (),
        "group_leave" => group_leave as *const (),
        "group_async" => group_later as *const (),
        "group_async_f" => group_later_f as *const (),
        "group_notify" => group_notify as *const (),
        "group_notify_f" => group_notify_f as *const (),
        "group_wait" => group_wait as *const (),
        _ => return None,
    })
}
