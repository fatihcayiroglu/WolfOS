//! Apple's `dispatch`: work that others do, one after the other or at once.
//!
//! What waits for the main queue is done by the run loop of the first thread
//! (`found::run`). Everything else is done by a few threads that end when there
//! was nothing to do for a while.

mod blocks;
mod files;
mod keep;
mod source;

use alloc::{boxed::Box, collections::VecDeque, vec, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::{null, null_mut},
    sync::atomic::{AtomicPtr, AtomicU32, AtomicUsize, Ordering::*},
};

use keep::Due;
pub use keep::ring;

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
    /// The queue that it is of, which is told when it is done.
    queue: Id,
}
// SAFETY: whoever gave it gave it to be done by another.
unsafe impl Send for Job {}
extern "C" fn do_block(what: *mut u8) {
    block::call(what);
    objc::release(what);
}
extern "C" fn do_own(what: *mut u8) {
    // SAFETY: `doing` made it, for this one call.
    let what = unsafe { Box::from_raw(what.cast::<Box<dyn FnOnce()>>()) };
    what();
}
impl Job {
    fn of_block(what: Id) -> Self {
        Self { does: do_block, with: block::copy(what), group: null_mut(), queue: null_mut() }
    }
    fn of(does: Does, with: *mut u8) -> Self {
        Self { does, with, group: null_mut(), queue: null_mut() }
    }
    fn doing(what: impl FnOnce() + 'static) -> Self {
        let what: Box<Box<dyn FnOnce()>> = Box::new(Box::new(what));
        Self::of(do_own, Box::into_raw(what).cast())
    }
    pub fn run(self) {
        let mut next = Some(self);
        while let Some(job) = next {
            let queue = job.queue;
            job.once();
            next = if queue.is_null() { None } else { done(queue) };
            objc::release(queue);
        }
    }
    fn once(self) {
        let before = thread::me().queue.replace(self.queue);
        objc::pooled(|| (self.does)(self.with));
        thread::me().queue.set(before);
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
/// Work, in the order in which it came. What is alone, as all is where one is done after the
/// other, begins when all before it is done, and what comes after waits for it.
#[derive(Default)]
struct State {
    waiting: VecDeque<Waiting>,
    /// How many are being done, and whether that is one alone.
    going: u32,
    alone: bool,
    /// More than 0 while none is to begin.
    stopped: u32,
}
struct Waiting {
    alone: bool,
    what: Turn,
}
enum Turn {
    Job(Job),
    /// Somebody waits for it, and does it himself: the word is 1 then.
    Of(*const AtomicU32),
}
#[derive(Default)]
struct Queue {
    state: Ready,
    kind: AtomicU32,
    /// How important it is, by Apple's numbers.
    quality: AtomicU32,
    name: RefCell<Vec<u8>>,
    /// What does its work; nothing is whoever has time.
    target: AtomicPtr<u8>,
    own: RefCell<Vec<Specific>>,
    is_new: AtomicU32,
}
struct Ready(Shared<State>);
impl Default for Ready {
    fn default() -> Self {
        Self(Shared::new(State::default()))
    }
}
/// What a program keeps for a queue: its name, the value, and what is called with the value
/// when it is no longer needed.
struct Specific {
    key: usize,
    value: *mut u8,
    end: Option<Does>,
}
impl Specific {
    fn end(self) {
        if let Some(end) = self.end.filter(|_| !self.value.is_null()) {
            later_f(global_queue(0, 0), self.value, end);
        }
    }
}
impl Drop for Queue {
    fn drop(&mut self) {
        self.own.get_mut().drain(..).for_each(Specific::end);
        objc::release(self.target.load(Acquire));
    }
}
keeps!(Queue);
/// One after the other, all at once, the first thread's, and whoever has time.
const SERIAL: u32 = 0;
const TOGETHER: u32 = 1;
const FIRST: u32 = 2;
const ALL: u32 = 3;

/// What a program keeps with any of these.
#[derive(Default)]
struct Common {
    context: Cell<*mut u8>,
    end: Cell<Option<Does>>,
}
impl Drop for Common {
    fn drop(&mut self) {
        if let Some(end) = self.end.get() {
            later_f(global_queue(0, 0), self.context.get(), end);
        }
    }
}
keeps!(Common);
/// How a queue is to be made.
#[derive(Default)]
struct Form {
    together: Cell<bool>,
    stopped: Cell<bool>,
    quality: Cell<u32>,
}
keeps!(Form);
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
    Own { name: "OS_dispatch_object", parent: "NSObject", keeps: keeping::<Common>(), does: &[], class_does: &[] },
    Own { name: "OS_dispatch_semaphore", parent: "OS_dispatch_object", keeps: keeping::<Semaphore>(), does: &[], class_does: &[] },
    Own { name: "OS_dispatch_queue", parent: "OS_dispatch_object", keeps: keeping::<Queue>(), does: &[], class_does: &[] },
    Own { name: "OS_dispatch_group", parent: "OS_dispatch_object", keeps: keeping::<Group>(), does: &[], class_does: &[] },
    Own { name: "OS_dispatch_queue_global", parent: "OS_dispatch_queue", keeps: None, does: does! {
        "retain" block::same; "release" block::nothing; "retainCount" block::many;
    }, class_does: &[] },
    Own { name: "OS_dispatch_queue_attr", parent: "OS_dispatch_object", keeps: keeping::<Form>(), does: does! {
        "retain" block::same; "release" block::nothing; "retainCount" block::many;
    }, class_does: &[] },
    Own { name: "OS_dispatch_source", parent: "OS_dispatch_object", keeps: keeping::<source::Kept>(), does: &[], class_does: &[] },
    Own { name: "OS_dispatch_io", parent: "OS_dispatch_object", keeps: keeping::<files::Channel>(), does: &[], class_does: &[] },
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
    match keep::left(until) {
        None => Ok(None),
        Some(0) => Err(()),
        more => Ok(more),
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
/// So many at once, and more only if all of them have waited for a while: for each other,
/// perhaps.
const MANY: u32 = 16;
const MOST: u32 = 128;
static LOOKING: AtomicU32 = AtomicU32::new(0);

extern "C" fn worker(_: *mut u8) -> *mut u8 {
    loop {
        let seen = GIVEN.load(Acquire);
        let job = JOBS.take().pop_front();
        if let Some(job) = job {
            BEGUN.fetch_add(1, AcqRel);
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
/// If nothing was begun since, and there is something to do, it takes one more.
fn look_after() {
    if LOOKING.swap(1, AcqRel) == 0 {
        let seen = BEGUN.load(Acquire);
        keep::at(time::now(1) + 100_000_000, Due::Once(Box::new(move || {
            LOOKING.store(0, Release);
            if !JOBS.take().is_empty() {
                if BEGUN.load(Acquire) == seen && WORKERS.load(Acquire) < MOST {
                    more_workers();
                }
                look_after();
            }
        })));
    }
}
static BEGUN: AtomicU32 = AtomicU32::new(0);
fn more_workers() -> bool {
    let mut new = null();
    let attributes = [0u64, 512 * 1024, 2, 0, 0, 0, 0, 0];
    WORKERS.fetch_add(1, AcqRel);
    let is = thread::pthread_create(&mut new, attributes.as_ptr(), worker, null_mut()) == 0;
    if !is {
        WORKERS.fetch_sub(1, AcqRel);
    }
    is
}
fn give(job: Job) {
    let waiting = {
        let mut jobs = JOBS.take();
        jobs.push_back(job);
        jobs.len()
    };
    GIVEN.fetch_add(1, AcqRel);
    // One that was woken for a job before this has not taken it yet, perhaps.
    let is_enough = waiting <= IDLE.load(Acquire) as usize;
    if !is_enough && WORKERS.load(Acquire) >= MANY {
        look_after();
    } else if !is_enough {
        if more_workers() {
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

/// Give what is ready to who does it.
fn hand(queue: Id, mut job: Job) {
    job.queue = objc::retain(queue);
    let it = kept::<Queue>(queue);
    let target = it.target.load(Acquire);
    if target.is_null() || kept::<Queue>(target).kind.load(Relaxed) == ALL {
        give(job);
    } else {
        push(target, Job::doing(move || job.run()));
    }
}
/// What may begin now is taken out; who waits for his turn is told.
fn begin(state: &mut State) -> Vec<Job> {
    let mut out = Vec::new();
    while state.stopped == 0 && !state.alone {
        let Some(next) = state.waiting.front() else { break };
        if next.alone && state.going != 0 {
            break;
        }
        state.alone = next.alone;
        state.going += 1;
        match state.waiting.pop_front().map(|next| next.what) {
            Some(Turn::Job(job)) => out.push(job),
            Some(Turn::Of(word)) => {
                // SAFETY: who waits for it is there until it is 1. It may be gone right after
                // that, and to wake an address where nobody waits does nothing.
                unsafe { (*word).store(1, Release) };
                let _ = sys!(202, word, 129, 1);
            }
            None => {}
        }
    }
    out
}
/// One of its jobs is done: what comes next, for the same thread.
fn done(queue: Id) -> Option<Job> {
    let it = kept::<Queue>(queue);
    if it.kind.load(Relaxed) == FIRST {
        return None;
    }
    let mut ready = {
        let mut state = it.state.0.take();
        state.going -= 1;
        state.alone = false;
        begin(&mut state)
    };
    // Another queue does it in its own order.
    if ready.is_empty() || !it.target.load(Acquire).is_null() {
        ready.into_iter().for_each(|job| hand(queue, job));
        return None;
    }
    let mut first = ready.remove(0);
    first.queue = objc::retain(queue);
    ready.into_iter().for_each(|job| hand(queue, job));
    Some(first)
}
fn push(queue: Id, job: Job) {
    push_as(queue, job, false);
}
fn push_as(queue: Id, mut job: Job, alone: bool) {
    let it = kept::<Queue>(queue);
    match it.kind.load(Relaxed) {
        ALL => give(job),
        FIRST => {
            job.queue = queue;
            it.state.0.take().waiting.push_back(Waiting { alone: true, what: Turn::Job(job) });
            run::wake_main();
        }
        kind => {
            let ready = {
                let mut state = it.state.0.take();
                state.waiting.push_back(Waiting { alone: alone || kind == SERIAL, what: Turn::Job(job) });
                begin(&mut state)
            };
            ready.into_iter().for_each(|job| hand(queue, job));
        }
    }
}
/// What the first thread has to do now, taken: more may come while it is done.
pub fn take_main() -> Vec<Job> {
    kept::<Queue>(main_queue()).state.0.take().waiting.drain(..).filter_map(|one| if let Turn::Job(job) = one.what { Some(job) } else { None }).collect()
}

pub fn main_queue() -> Id {
    static MAIN: AtomicPtr<u8> = AtomicPtr::new(null_mut());
    global_of(&MAIN, FIRST, 0x21, b"com.apple.main-thread")
}
fn global_of(place: &AtomicPtr<u8>, kind: u32, quality: u32, name: &[u8]) -> Id {
    let known = place.load(Acquire);
    if !known.is_null() {
        return known;
    }
    let new = objc::new("OS_dispatch_queue_global");
    let it = kept::<Queue>(new);
    it.kind.store(kind, Relaxed);
    it.quality.store(quality, Relaxed);
    *it.name.borrow_mut() = [name, b"\0"].concat();
    match place.compare_exchange(null_mut(), new, AcqRel, Acquire) {
        Ok(_) => new,
        Err(other) => other,
    }
}
/// How important its work is, by the numbers of before or by those of now.
pub extern "C" fn global_queue(quality: isize, _: usize) -> Id {
    static ALL_OF: [AtomicPtr<u8>; 5] = [const { AtomicPtr::new(null_mut()) }; 5];
    let (n, quality, name) = match quality {
        0x21 => (0, 0x21, "user-interactive"),
        2 | 0x19 => (1, 0x19, "user-initiated"),
        -2 | 0x11 => (2, 0x11, "utility"),
        -32768 | 0x09 => (3, 0x09, "background"),
        _ => (4, 0x15, "default"),
    };
    global_of(&ALL_OF[n], ALL, quality, &["com.apple.root.", name, "-qos"].concat().into_bytes())
}

extern "C" fn queue_new(name: *const u8, form: Id) -> Id {
    queue_new_for(name, form, null_mut())
}
extern "C" fn queue_new_for(name: *const u8, form: Id, target: Id) -> Id {
    let new = objc::create(objc::class("OS_dispatch_queue"), 0);
    let it = kept::<Queue>(new);
    it.quality.store(0x15, Relaxed);
    *it.name.borrow_mut() = if name.is_null() { vec![0] } else { [crate::raw::text(name), b"\0"].concat() };
    if !form.is_null() {
        let form = kept::<Form>(form);
        it.kind.store(if form.together.get() { TOGETHER } else { SERIAL }, Relaxed);
        if form.quality.get() != 0 {
            it.quality.store(form.quality.get(), Relaxed);
        }
        if form.stopped.get() {
            it.state.0.take().stopped = 1;
            it.is_new.store(1, Relaxed);
        }
    }
    it.target.store(objc::retain(target), Release);
    new
}
fn form(from: Id, change: impl FnOnce(&Form)) -> Id {
    let new = objc::create(objc::class("OS_dispatch_queue_attr"), 0);
    let to = kept::<Form>(new);
    if !from.is_null() {
        let from = kept::<Form>(from);
        to.together.set(from.together.get());
        to.stopped.set(from.stopped.get());
        to.quality.set(from.quality.get());
    }
    change(to);
    // There are only so many different ones, and they stay.
    static KNOWN: Shared<Vec<usize>> = Shared::new(Vec::new());
    let mut known = KNOWN.take();
    let same = known.iter().map(|&one| one as Id).find(|&one| {
        let one = kept::<Form>(one);
        (one.together.get(), one.stopped.get(), one.quality.get()) == (to.together.get(), to.stopped.get(), to.quality.get())
    });
    same.unwrap_or_else(|| {
        known.push(new as usize);
        new
    })
}
fn together() -> Id {
    static ONE: AtomicPtr<u8> = AtomicPtr::new(null_mut());
    if ONE.load(Acquire).is_null() {
        ONE.store(form(null_mut(), |form| form.together.set(true)), Release);
    }
    ONE.load(Acquire)
}
extern "C" fn form_stopped(from: Id) -> Id {
    form(from, |form| form.stopped.set(true))
}
/// There is a pool around each thing that is done, whatever is asked for.
extern "C" fn form_pools(from: Id, _: usize) -> Id {
    form(from, |_| {})
}
extern "C" fn form_quality(from: Id, quality: u32, _: i32) -> Id {
    form(from, |form| form.quality.set(quality))
}

// Which one a thread works for.

fn current() -> Id {
    let queue = thread::me().queue.get();
    if queue.is_null() && thread::pthread_main_np() == 1 { main_queue() } else { queue }
}
/// It, and those that do its work.
fn chain(queue: Id) -> impl Iterator<Item = Id> {
    core::iter::successors(Some(queue).filter(|queue| !queue.is_null()), |&queue| Some(kept::<Queue>(queue).target.load(Acquire)).filter(|next| !next.is_null()))
}
fn own_of(queue: Id, key: usize) -> *mut u8 {
    kept::<Queue>(queue).own.borrow().iter().find(|one| one.key == key).map_or(null_mut(), |one| one.value)
}
extern "C" fn queue_get_own(queue: Id, key: usize) -> *mut u8 {
    own_of(queue, key)
}
extern "C" fn get_own(key: usize) -> *mut u8 {
    chain(current()).map(|queue| own_of(queue, key)).find(|value| !value.is_null()).unwrap_or(null_mut())
}
extern "C" fn queue_set_own(queue: Id, key: usize, value: *mut u8, end: Option<Does>) {
    let mut all = kept::<Queue>(queue).own.borrow_mut();
    let old = all.iter().position(|one| one.key == key).map(|n| all.swap_remove(n));
    if !value.is_null() {
        all.push(Specific { key, value, end });
    }
    drop(all);
    if let Some(old) = old {
        old.end();
    }
}
extern "C" fn must_be(queue: Id) {
    if !chain(current()).any(|one| one == queue) {
        crate::found::raise("NSInternalInconsistencyException", "BUG IN CLIENT OF LIBDISPATCH: Assertion failed: Block was expected to execute on queue");
    }
}
extern "C" fn must_not_be(queue: Id) {
    if chain(current()).any(|one| one == queue) {
        crate::found::raise("NSInternalInconsistencyException", "BUG IN CLIENT OF LIBDISPATCH: Assertion failed: Block was not expected to execute on queue");
    }
}
extern "C" fn label(queue: Id) -> *const u8 {
    let queue = if queue.is_null() { current() } else { queue };
    if queue.is_null() { c"".as_ptr().cast() } else { kept::<Queue>(queue).name.borrow().as_ptr() }
}
extern "C" fn quality(queue: Id, near: *mut i32) -> u32 {
    crate::raw::maybe(near, 0);
    kept::<Queue>(queue).quality.load(Relaxed)
}

fn is_source(object: Id) -> bool {
    objc::is_kind(object, objc::class("OS_dispatch_source"))
}
fn is_queue(object: Id) -> bool {
    objc::is_kind(object, objc::class("OS_dispatch_queue"))
}
extern "C" fn stop(object: Id) {
    if is_source(object) {
        source::stop(object);
    } else if is_queue(object) {
        kept::<Queue>(object).state.0.take().stopped += 1;
    }
}
extern "C" fn go_on(object: Id) {
    if is_source(object) {
        return source::go_on(object);
    }
    if is_queue(object) {
        let ready = {
            let mut state = kept::<Queue>(object).state.0.take();
            state.stopped = state.stopped.saturating_sub(1);
            begin(&mut state)
        };
        ready.into_iter().for_each(|job| hand(object, job));
    }
}
extern "C" fn activate(object: Id) {
    if is_source(object) {
        source::activate(object);
    } else if is_queue(object) && kept::<Queue>(object).is_new.swap(0, AcqRel) == 1 {
        go_on(object);
    }
}
extern "C" fn set_target(object: Id, target: Id) {
    let target = if target.is_null() { global_queue(0, 0) } else { target };
    if is_source(object) {
        source::set_queue(object, target);
    } else if is_queue(object) && !matches!(kept::<Queue>(object).kind.load(Relaxed), FIRST | ALL) {
        objc::release(kept::<Queue>(object).target.swap(objc::retain(target), AcqRel));
    }
}
/// What the program keeps with it.
fn context(object: Id) -> *mut u8 {
    kept::<Common>(object).context.get()
}
extern "C" fn get_context(object: Id) -> *mut u8 {
    context(object)
}
extern "C" fn set_context(object: Id, context: *mut u8) {
    kept::<Common>(object).context.set(context);
}
extern "C" fn set_end(object: Id, end: Option<Does>) {
    kept::<Common>(object).end.set(end);
}

extern "C" fn later(queue: Id, what: Id) {
    push(queue, Job::of_block(what));
}
pub extern "C" fn later_f(queue: Id, with: *mut u8, does: Does) {
    push(queue, Job::of(does, with));
}
extern "C" fn later_alone(queue: Id, what: Id) {
    push_as(queue, Job::of_block(what), true);
}
extern "C" fn later_alone_f(queue: Id, with: *mut u8, does: Does) {
    push_as(queue, Job::of(does, with), true);
}
/// Done by this thread when its turn comes, in each of the queues that it goes through.
fn in_turn(queue: Id, alone: bool, work: &mut dyn FnMut()) {
    let it = kept::<Queue>(queue);
    let kind = it.kind.load(Relaxed);
    if kind == ALL {
        return work();
    }
    let alone = alone || kind == SERIAL;
    let word = AtomicU32::new(0);
    let ready = {
        let mut state = it.state.0.take();
        state.waiting.push_back(Waiting { alone, what: Turn::Of(&raw const word) });
        begin(&mut state)
    };
    ready.into_iter().for_each(|job| hand(queue, job));
    while word.load(Acquire) == 0 {
        wait(&word, 0, None);
    }
    objc::retain(queue);
    let target = it.target.load(Acquire);
    if target.is_null() { work() } else { in_turn(target, false, work) }
    if let Some(next) = done(queue) {
        // Others go on with it, as this one has its own to do.
        give(next);
    }
    objc::release(queue);
}
/// `job` is for the first thread, which does it in the place of who asks.
fn now(queue: Id, alone: bool, work: impl FnOnce(), job: impl FnOnce() -> Job) {
    if chain(queue).any(|one| kept::<Queue>(one).kind.load(Relaxed) == FIRST) {
        // The first thread does it, and this one waits.
        let group = group_new();
        group_push(group, queue, job());
        group_wait(group, u64::MAX);
        objc::release(group);
        return;
    }
    if chain(current()).any(|one| one == queue) && (alone || kept::<Queue>(queue).kind.load(Relaxed) == SERIAL) {
        crate::stop("BUG IN CLIENT OF LIBDISPATCH: dispatch_sync called on queue already owned by current thread");
    }
    let mut work = Some(work);
    in_turn(queue, alone, &mut || if let Some(work) = work.take() {
        let before = thread::me().queue.replace(queue);
        work();
        thread::me().queue.set(before);
    });
}
extern "C" fn sync(queue: Id, what: Id) {
    now(queue, false, || block::call(what), || Job::of_block(what));
}
extern "C" fn sync_f(queue: Id, with: *mut u8, does: Does) {
    now(queue, false, || does(with), || Job::of(does, with));
}
extern "C" fn sync_alone(queue: Id, what: Id) {
    now(queue, true, || block::call(what), || Job::of_block(what));
}
extern "C" fn sync_alone_f(queue: Id, with: *mut u8, does: Does) {
    now(queue, true, || does(with), || Job::of(does, with));
}
fn push_after(at: u64, queue: Id, job: Job) {
    objc::retain(queue);
    keep::at(at, Due::Once(Box::new(move || {
        push(queue, job);
        objc::release(queue);
    })));
}
extern "C" fn after(at: u64, queue: Id, what: Id) {
    push_after(at, queue, Job::of_block(what));
}
extern "C" fn after_f(at: u64, queue: Id, with: *mut u8, does: Does) {
    push_after(at, queue, Job::of(does, with));
}
/// All of them at once as far as there are processors, this thread's among them.
fn each(count: usize, queue: Id, what: impl Fn(usize) + Send + Sync) {
    let kind = if queue.is_null() { ALL } else { kept::<Queue>(queue).kind.load(Relaxed) };
    if count < 2 || matches!(kind, SERIAL | FIRST) {
        let all = || (0..count).for_each(&what);
        if queue.is_null() || kind == FIRST { all() } else { now(queue, false, all, || Job::doing(|| {})) }
        return;
    }
    let next = AtomicUsize::new(0);
    let work = || loop {
        let n = next.fetch_add(1, AcqRel);
        if n >= count {
            break;
        }
        what(n);
    };
    let group = group_new();
    let helpers = count.min(crate::system::processors() as usize) - 1;
    // SAFETY: none of them is still there when this ends, as the group is waited for.
    let shared: &'static (dyn Fn() + Sync) = unsafe { core::mem::transmute::<&(dyn Fn() + Sync), _>(&work) };
    for _ in 0..helpers {
        group_push(group, if queue.is_null() { global_queue(0, 0) } else { queue }, Job::doing(shared));
    }
    work();
    group_wait(group, u64::MAX);
    objc::release(group);
}
/// A word of the program's that others may have too.
#[derive(Clone, Copy)]
struct Word(*mut u8);
// SAFETY: the program gave it for that.
unsafe impl Send for Word {}
// SAFETY: as above.
unsafe impl Sync for Word {}
impl Word {
    fn get(self) -> *mut u8 {
        self.0
    }
}
extern "C" fn apply(count: usize, queue: Id, what: Id) {
    let what = Word(what);
    each(count, queue, move |n| block::call_with(what.get(), n));
}
extern "C" fn apply_f(count: usize, queue: Id, with: *mut u8, does: extern "C" fn(*mut u8, usize)) {
    let with = Word(with);
    each(count, queue, move |n| does(with.get(), n));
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

extern "C" fn current_c() -> Id {
    let queue = current();
    if queue.is_null() { global_queue(0, 0) } else { queue }
}

pub fn find_name(name: &str) -> Option<*const ()> {
    if let Some(name) = name.strip_prefix("__dispatch_") {
        return Some(match name {
            "main_q" => main_queue().cast_const().cast(),
            "queue_attr_concurrent" => together().cast_const().cast(),
            _ => return name.strip_prefix("source_").and_then(source::find_name).or_else(|| files::find_own(name)),
        });
    }
    // Some have a second form, which is the one that there is here.
    let name = name.strip_prefix("_dispatch_")?;
    let name = name.strip_suffix("$V2").unwrap_or(name);
    if let Some(name) = name.strip_prefix("source_") {
        return source::find_name(name);
    }
    if let Some(name) = name.strip_prefix("block_") {
        return blocks::find_name(name);
    }
    Some(match name {
        "semaphore_create" => semaphore_new as *const (),
        "semaphore_signal" => semaphore_signal as *const (),
        "semaphore_wait" => semaphore_wait as *const (),
        "retain" => retain as *const (),
        "release" => release as *const (),
        "get_global_queue" => global_queue as *const (),
        "queue_create" => queue_new as *const (),
        "queue_create_with_target" => queue_new_for as *const (),
        "queue_attr_make_initially_inactive" => form_stopped as *const (),
        "queue_attr_make_with_autorelease_frequency" => form_pools as *const (),
        "queue_attr_make_with_qos_class" => form_quality as *const (),
        "queue_get_label" => label as *const (),
        "queue_get_qos_class" => quality as *const (),
        "queue_set_specific" => queue_set_own as *const (),
        "queue_get_specific" => queue_get_own as *const (),
        "get_specific" => get_own as *const (),
        "get_current_queue" => current_c as *const (),
        "assert_queue" | "assert_queue_barrier" => must_be as *const (),
        "assert_queue_not" => must_not_be as *const (),
        "suspend" => stop as *const (),
        "resume" => go_on as *const (),
        "activate" => activate as *const (),
        "set_target_queue" => set_target as *const (),
        "get_context" => get_context as *const (),
        "set_context" => set_context as *const (),
        "set_finalizer_f" => set_end as *const (),
        "async" => later as *const (),
        "async_f" => later_f as *const (),
        "barrier_async" => later_alone as *const (),
        "barrier_async_f" => later_alone_f as *const (),
        "sync" | "async_and_wait" => sync as *const (),
        "sync_f" | "async_and_wait_f" => sync_f as *const (),
        "barrier_sync" | "barrier_async_and_wait" => sync_alone as *const (),
        "barrier_sync_f" | "barrier_async_and_wait_f" => sync_alone_f as *const (),
        "apply_f" => apply_f as *const (),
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
        _ => return files::find_name(name),
    })
}
