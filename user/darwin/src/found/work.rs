//! `NSOperation` and `NSOperationQueue`: work with an order of its own, done by
//! the threads of `dispatch` (ADR-0582).

use alloc::vec::Vec;
use core::{
    cell::Cell,
    ptr::null_mut,
    sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicPtr, AtomicU32, Ordering::*},
};

use super::{Held, list, note, on_main, one_for_all, raise, run, text};
use crate::{
    block, dispatch,
    lock::{Shared, wait, wake},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
    thread,
};

/// Objects that several threads look at, each held.
struct Many(Shared<Vec<usize>>);
impl Default for Many {
    fn default() -> Self {
        Self(Shared::new(Vec::new()))
    }
}
impl Many {
    fn all(&self) -> Vec<Id> {
        self.0.take().iter().map(|&one| objc::autorelease(objc::retain(one as Id))).collect()
    }
    fn add(&self, one: Id) {
        self.0.take().push(objc::retain(one) as usize);
    }
    fn remove(&self, one: Id) -> bool {
        let at = {
            let mut all = self.0.take();
            let at = all.iter().position(|&there| there == one as usize);
            at.map(|at| all.remove(at))
        };
        objc::autorelease(at.unwrap_or(0) as Id);
        at.is_some()
    }
}
impl Drop for Many {
    fn drop(&mut self) {
        for one in self.0.take().drain(..) {
            objc::release(one as Id);
        }
    }
}

#[derive(Default)]
struct Work {
    /// 0 not yet, 1 being done, 2 done: what others wait for.
    state: AtomicU32,
    cancelled: AtomicBool,
    /// Those who had to know that it is done were told.
    told: AtomicBool,
    /// Its queue gave it to somebody.
    given: AtomicBool,
    queue: AtomicPtr<u8>,
    first: Many,
    then: Held,
    priority: AtomicIsize,
    quality: AtomicIsize,
    name: Held,
}
keeps!(Work);
/// Blocks, or an invocation and what it gave.
#[derive(Default)]
struct What {
    blocks: Many,
    call: Held,
    back: Held,
}
keeps!(What);
#[derive(Default)]
struct Queue {
    all: Many,
    left: AtomicU32,
    running: AtomicI32,
    most: Most,
    still: AtomicBool,
    main: Cell<bool>,
    name: Held,
}
keeps!(Queue);
struct Most(AtomicIsize);
impl Default for Most {
    fn default() -> Self {
        Self(AtomicIsize::new(-1))
    }
}

pub const CLASSES: &[Own] = &[
    Own { name: "NSOperation", parent: "NSObject", keeps: keeping::<Work>(), does: does! {
        "start" start; "main" block::nothing; "cancel" cancel; "isCancelled" is_cancelled; "isExecuting" is_running; "isFinished" is_done; "isReady" is_ready; "isConcurrent" no; "isAsynchronous" no;
        "addDependency:" add_first; "removeDependency:" remove_first; "dependencies" firsts; "completionBlock" then; "setCompletionBlock:" set_then; "waitUntilFinished" wait_done;
        "queuePriority" priority; "setQueuePriority:" set_priority; "qualityOfService" quality; "setQualityOfService:" set_quality; "name" name; "setName:" set_name; "setThreadPriority:" ignored;
        "didChangeValueForKey:" changed;
    }, class_does: &[] },
    Own { name: "NSBlockOperation", parent: "NSOperation", keeps: keeping::<What>(), does: does! { "main" do_blocks; "addExecutionBlock:" add_block; "executionBlocks" blocks; }, class_does: does! {
        "blockOperationWithBlock:" of_block;
    } },
    Own { name: "NSInvocationOperation", parent: "NSOperation", keeps: keeping::<What>(), does: does! {
        "initWithTarget:selector:object:" call_init; "initWithInvocation:" call_init_with; "invocation" call; "main" do_call; "result" call_back;
    }, class_does: &[] },
    Own { name: "NSOperationQueue", parent: "NSObject", keeps: keeping::<Queue>(), does: does! {
        "addOperation:" add; "addOperations:waitUntilFinished:" add_all; "addOperationWithBlock:" add_block_work; "operations" all; "operationCount" count; "cancelAllOperations" cancel_all;
        "waitUntilAllOperationsAreFinished" wait_all; "maxConcurrentOperationCount" most; "setMaxConcurrentOperationCount:" set_most; "isSuspended" is_still; "setSuspended:" set_still;
        "name" queue_name; "setName:" set_queue_name; "qualityOfService" no_quality; "setQualityOfService:" ignored; "setUnderlyingQueue:" ignored;
    }, class_does: does! { "mainQueue" main_queue; "currentQueue" this_queue; } },
];

extern "C" fn ignored(_: Id, _: Sel, _: usize) {}
extern "C" fn no(_: Id, _: Sel) -> bool {
    false
}
extern "C" fn no_quality(_: Id, _: Sel) -> isize {
    -1
}
fn it(object: Id) -> &'static Work {
    kept::<Work>(object)
}
/// Said to who watches the value.
fn change(object: Id, key: &str, set: impl FnOnce()) {
    let key = text::make(key);
    send!(object, "willChangeValueForKey:", key; ());
    set();
    send!(object, "didChangeValueForKey:", key; ());
}

// One piece of work.

extern "C" fn start(object: Id, _: Sel) {
    let it = it(object);
    if send!(object, "isCancelled"; bool) {
        change(object, "isFinished", || it.state.store(2, Release));
        return;
    }
    if it.state.compare_exchange(0, 1, AcqRel, Acquire).is_err() {
        raise("NSInvalidArgumentException", "-[NSOperation start]: receiver is already executing or finished");
    }
    // It was set above; who watches is told now.
    change(object, "isExecuting", || {});
    send!(object, "main"; ());
    change(object, "isExecuting", || change(object, "isFinished", || it.state.store(2, Release)));
}
/// What an operation of the program's own says about itself comes here too.
extern "C" fn changed(object: Id, name: Sel, key: Id) {
    note::did_change(object, name, key);
    let key = text::shown(key);
    if key == "isFinished" || key == "finished" {
        if send!(object, "isFinished"; bool) {
            finished(object);
        }
    } else if key == "isReady" || key == "ready" {
        let queue = it(object).queue.load(Acquire);
        if !queue.is_null() {
            pump(queue);
        }
    }
}
fn finished(object: Id) {
    let it = it(object);
    if it.told.swap(true, AcqRel) {
        return;
    }
    objc::autorelease(objc::retain(object));
    it.state.store(2, Release);
    wake(&it.state, u32::MAX >> 1);
    let then = objc::retain(it.then.get());
    if !then.is_null() {
        it.then.set(null_mut());
        extern "C" fn call_it(what: *mut u8) {
            block::call(what);
            objc::release(what);
        }
        dispatch::later_f(dispatch::global_queue(0, 0), then, call_it);
    }
    let queue = it.queue.load(Acquire);
    if !queue.is_null() {
        let kept = kept::<Queue>(queue);
        if kept.all.remove(object) {
            if it.given.load(Acquire) {
                kept.running.fetch_sub(1, AcqRel);
            }
            if kept.left.fetch_sub(1, AcqRel) == 1 {
                wake(&kept.left, u32::MAX >> 1);
                run::wake_main();
            }
        }
        pump(queue);
    }
    // Somebody may have waited for this one in another queue.
    let waiting: Vec<usize> = BLOCKED.take().drain(..).collect();
    for queue in waiting {
        pump(queue as Id);
        objc::release(queue as Id);
    }
}
extern "C" fn cancel(object: Id, _: Sel) {
    let it = it(object);
    if it.state.load(Acquire) == 2 || it.cancelled.load(Acquire) {
        return;
    }
    change(object, "isCancelled", || it.cancelled.store(true, Release));
    // It does not wait for others any more, and is over at once.
    change(object, "isReady", || {});
}
extern "C" fn is_cancelled(object: Id, _: Sel) -> bool {
    it(object).cancelled.load(Acquire)
}
extern "C" fn is_running(object: Id, _: Sel) -> bool {
    it(object).state.load(Acquire) == 1
}
extern "C" fn is_done(object: Id, _: Sel) -> bool {
    it(object).state.load(Acquire) == 2
}
extern "C" fn is_ready(object: Id, _: Sel) -> bool {
    it(object).cancelled.load(Acquire) || it(object).first.all().into_iter().all(|one| send!(one, "isFinished"; bool))
}
extern "C" fn add_first(object: Id, _: Sel, other: Id) {
    if !other.is_null() && !it(object).first.0.take().contains(&(other as usize)) {
        it(object).first.add(other);
    }
}
extern "C" fn remove_first(object: Id, _: Sel, other: Id) {
    it(object).first.remove(other);
    change(object, "isReady", || {});
}
extern "C" fn firsts(object: Id, _: Sel) -> Id {
    list::make(&it(object).first.all())
}
extern "C" fn then(object: Id, _: Sel) -> Id {
    it(object).then.get()
}
extern "C" fn set_then(object: Id, _: Sel, what: Id) {
    it(object).then.set_copy(what);
}
extern "C" fn wait_done(object: Id, _: Sel) {
    let it = it(object);
    while !it.told.load(Acquire) {
        let state = it.state.load(Acquire);
        if on_main() {
            // It may need the first thread itself.
            run::turn(super::dates::right_now() + 0.01);
        } else if state != 2 {
            wait(&it.state, state, None);
        } else {
            thread::sched_yield();
        }
    }
}
extern "C" fn priority(object: Id, _: Sel) -> isize {
    it(object).priority.load(Relaxed)
}
extern "C" fn set_priority(object: Id, _: Sel, to: isize) {
    it(object).priority.store(to, Relaxed);
}
extern "C" fn quality(object: Id, _: Sel) -> isize {
    it(object).quality.load(Relaxed)
}
extern "C" fn set_quality(object: Id, _: Sel, to: isize) {
    it(object).quality.store(to, Relaxed);
}
extern "C" fn name(object: Id, _: Sel) -> Id {
    it(object).name.get()
}
extern "C" fn set_name(object: Id, _: Sel, name: Id) {
    it(object).name.set_copy(name);
}

extern "C" fn of_block(class: Id, _: Sel, what: Id) -> Id {
    let new = objc::autorelease(send!(send!(class, "alloc"), "init"));
    send!(new, "addExecutionBlock:", what; ());
    new
}
extern "C" fn add_block(object: Id, _: Sel, what: Id) {
    let copy = block::copy(what);
    kept::<What>(object).blocks.add(copy);
    objc::release(copy);
}
extern "C" fn blocks(object: Id, _: Sel) -> Id {
    list::make(&kept::<What>(object).blocks.all())
}
extern "C" fn do_blocks(object: Id, _: Sel) {
    for one in kept::<What>(object).blocks.all() {
        block::call(one);
    }
}
extern "C" fn call_init(object: Id, name: Sel, target: Id, what: Sel, with: Id) -> Id {
    let signature = send!(target, "methodSignatureForSelector:", what);
    if signature.is_null() {
        objc::release(object);
        return null_mut();
    }
    let call = send!(objc::class("NSInvocation").cast(), "invocationWithMethodSignature:", signature);
    send!(call, "setTarget:", target; ());
    send!(call, "setSelector:", what; ());
    if send!(signature, "numberOfArguments"; usize) > 2 {
        send!(call, "setArgument:atIndex:", &raw const with, 2isize; ());
    }
    call_init_with(object, name, call)
}
extern "C" fn call_init_with(object: Id, _: Sel, call: Id) -> Id {
    let object = send!(object, "init");
    send!(call, "retainArguments"; ());
    kept::<What>(object).call.set(call);
    object
}
extern "C" fn call(object: Id, _: Sel) -> Id {
    kept::<What>(object).call.get()
}
extern "C" fn do_call(object: Id, name: Sel) {
    let it = kept::<What>(object);
    let call = it.call.get();
    send!(call, "invoke"; ());
    let signature = send!(call, "methodSignature");
    let said = crate::raw::text(send!(signature, "methodReturnType"; *const u8));
    let count = send!(signature, "methodReturnLength"; usize);
    let mut back = alloc::vec![0u8; count];
    if count != 0 {
        send!(call, "getReturnValue:", back.as_mut_ptr(); ());
        if said.first() == Some(&b'@') {
            it.back.set(crate::raw::get(back.as_ptr().cast::<Id>()));
        } else {
            it.back.set(send!(objc::class("NSValue").cast(), "valueWithBytes:objCType:", back.as_ptr(), said.as_ptr()));
        }
    }
    let _ = name;
}
extern "C" fn call_back(object: Id, _: Sel) -> Id {
    kept::<What>(object).back.get()
}

// Queues.

/// Those with something that waits for others.
static BLOCKED: Shared<Vec<usize>> = Shared::new(Vec::new());
/// Which queue each thread works for now.
static WORKING: Shared<Vec<(u32, usize)>> = Shared::new(Vec::new());

/// Give away what can be begun.
fn pump(queue: Id) {
    let kept = kept::<Queue>(queue);
    loop {
        if kept.still.load(Acquire) {
            return;
        }
        let most = match kept.most.0.load(Relaxed) {
            _ if kept.main.get() => 1,
            most if most < 0 => 16,
            most => most.min(16) as i32,
        };
        let mut waiting: Vec<Id> = kept.all.all().into_iter().filter(|&one| !it(one).given.load(Acquire)).collect();
        // The first of the highest.
        waiting.sort_by_key(|&one| core::cmp::Reverse(send!(one, "queuePriority"; isize)));
        let Some(next) = waiting.iter().copied().find(|&one| send!(one, "isReady"; bool)) else {
            if !waiting.is_empty() {
                let mut blocked = BLOCKED.take();
                if !blocked.contains(&(queue as usize)) {
                    blocked.push(objc::retain(queue) as usize);
                    drop(blocked);
                    // The one it waits for may have been done just before.
                    if waiting.iter().any(|&one| send!(one, "isReady"; bool)) {
                        continue;
                    }
                }
            }
            return;
        };
        if kept.running.fetch_add(1, AcqRel) >= most {
            kept.running.fetch_sub(1, AcqRel);
            // One may have ended in between, and seen this one's place taken.
            if kept.running.load(Acquire) < most {
                continue;
            }
            return;
        }
        if it(next).given.swap(true, AcqRel) {
            // Another thread was faster.
            kept.running.fetch_sub(1, AcqRel);
            continue;
        }
        let to = if kept.main.get() { dispatch::main_queue() } else { dispatch::global_queue(0, 0) };
        dispatch::later_f(to, objc::retain(next), work_on);
    }
}
extern "C" fn work_on(object: *mut u8) {
    let queue = it(object).queue.load(Acquire) as usize;
    let me = thread::me().number();
    WORKING.take().push((me, queue));
    send!(object, "start"; ());
    let mut working = WORKING.take();
    if let Some(at) = working.iter().rposition(|one| *one == (me, queue)) {
        working.remove(at);
    }
    drop(working);
    // One of the program's own may go on elsewhere, and says when it is done.
    if send!(object, "isFinished"; bool) {
        finished(object);
    }
    objc::release(object);
}
fn take_in(queue: Id, one: Id) {
    let kept = kept::<Queue>(queue);
    if it(one).queue.compare_exchange(null_mut(), queue, AcqRel, Acquire).is_err() {
        raise("NSInvalidArgumentException", "-[NSOperationQueue addOperation:]: operation is already enqueued on a queue");
    }
    if send!(one, "isFinished"; bool) || send!(one, "isExecuting"; bool) {
        raise("NSInvalidArgumentException", "-[NSOperationQueue addOperation:]: operation is finished or executing and cannot be enqueued");
    }
    // Who works for it needs it as long.
    objc::set_bound(one, take_in as *const () as usize, queue, 0x301);
    kept.left.fetch_add(1, AcqRel);
    kept.all.add(one);
}
extern "C" fn add(queue: Id, _: Sel, one: Id) {
    take_in(queue, one);
    pump(queue);
}
extern "C" fn add_all(queue: Id, _: Sel, all: Id, waits: bool) {
    let all = list::items(all);
    for &one in &all {
        take_in(queue, one);
    }
    pump(queue);
    if waits {
        for one in all {
            wait_done(one, core::ptr::null());
        }
    }
}
extern "C" fn add_block_work(queue: Id, name: Sel, what: Id) {
    add(queue, name, send!(objc::class("NSBlockOperation").cast(), "blockOperationWithBlock:", what));
}
extern "C" fn all(queue: Id, _: Sel) -> Id {
    list::make(&kept::<Queue>(queue).all.all())
}
extern "C" fn count(queue: Id, _: Sel) -> usize {
    kept::<Queue>(queue).left.load(Acquire) as usize
}
extern "C" fn cancel_all(queue: Id, _: Sel) {
    for one in kept::<Queue>(queue).all.all() {
        send!(one, "cancel"; ());
    }
}
extern "C" fn wait_all(queue: Id, _: Sel) {
    let kept = kept::<Queue>(queue);
    loop {
        let left = kept.left.load(Acquire);
        if left == 0 {
            return;
        }
        if on_main() && kept.main.get() {
            run::turn(super::dates::right_now() + 0.01);
        } else {
            wait(&kept.left, left, None);
        }
    }
}
extern "C" fn most(queue: Id, _: Sel) -> isize {
    kept::<Queue>(queue).most.0.load(Relaxed)
}
extern "C" fn set_most(queue: Id, _: Sel, most: isize) {
    kept::<Queue>(queue).most.0.store(most, Relaxed);
    pump(queue);
}
extern "C" fn is_still(queue: Id, _: Sel) -> bool {
    kept::<Queue>(queue).still.load(Acquire)
}
extern "C" fn set_still(queue: Id, _: Sel, is: bool) {
    kept::<Queue>(queue).still.store(is, Release);
    pump(queue);
}
extern "C" fn queue_name(queue: Id, _: Sel) -> Id {
    kept::<Queue>(queue).name.get()
}
extern "C" fn set_queue_name(queue: Id, _: Sel, name: Id) {
    kept::<Queue>(queue).name.set_copy(name);
}
extern "C" fn main_queue(_: Id, _: Sel) -> Id {
    let main = one_for_all!("NSOperationQueue");
    kept::<Queue>(main).main.set(true);
    main
}
extern "C" fn this_queue(class: Id, _: Sel) -> Id {
    let me = thread::me().number();
    let known = WORKING.take().iter().rfind(|one| one.0 == me).map(|one| one.1 as Id);
    known.unwrap_or_else(|| if on_main() { main_queue(class, sel!("mainQueue")) } else { null_mut() })
}
