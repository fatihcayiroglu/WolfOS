//! `dispatch_block`: a block that can be given up, and that others can wait for (ADR-0584).

use alloc::{sync::{Arc, Weak}, vec::Vec};
use core::sync::atomic::{AtomicU32, Ordering::*};

use super::{group_enter, group_leave, group_new, group_notify, group_wait};
use crate::{
    block,
    lock::Shared,
    objc::{self, Id},
};

struct Waited {
    /// What it does itself.
    what: Id,
    /// Left when it was done for the first time.
    done: Id,
    times: AtomicU32,
    gone: AtomicU32,
}
// SAFETY: blocks and groups are made for other threads.
unsafe impl Send for Waited {}
// SAFETY: as above.
unsafe impl Sync for Waited {}
impl Drop for Waited {
    fn drop(&mut self) {
        // Nobody can wait for it any more, but a group has to be left by all.
        if self.times.load(Acquire) == 0 {
            group_leave(self.done);
        }
        objc::release(self.done);
        objc::release(self.what);
    }
}
/// Which block of the program's is which.
static ALL: Shared<Vec<(usize, Weak<Waited>)>> = Shared::new(Vec::new());

extern "C" fn create(_: usize, what: Id) -> Id {
    let done = group_new();
    group_enter(done);
    let it = Arc::new(Waited { what: block::copy(what), done, times: AtomicU32::new(0), gone: AtomicU32::new(0) });
    let weak = Arc::downgrade(&it);
    let new = objc::retain(block::new_three(move |_, _, _| if it.gone.load(Acquire) == 0 {
        block::call(it.what);
        if it.times.fetch_add(1, AcqRel) == 0 {
            group_leave(it.done);
        }
    } else if it.times.fetch_add(1, AcqRel) == 0 {
        // Those who wait go on when its turn was, as if it had been done.
        group_leave(it.done);
    }));
    let mut all = ALL.take();
    all.retain(|one| one.0 != new as usize && one.1.strong_count() != 0);
    all.push((new as usize, weak));
    new
}
extern "C" fn create_as(how: usize, _: u32, _: i32, what: Id) -> Id {
    create(how, what)
}
extern "C" fn perform(_: usize, what: Id) {
    block::call(what);
}
fn find(block: Id) -> Arc<Waited> {
    let known = ALL.take().iter().find(|one| one.0 == block as usize).and_then(|one| one.1.upgrade());
    known.unwrap_or_else(|| crate::stop("a block is waited for that dispatch_block_create did not make"))
}
extern "C" fn cancel(block: Id) {
    find(block).gone.store(1, Release);
}
extern "C" fn is_gone(block: Id) -> isize {
    find(block).gone.load(Acquire) as isize
}
extern "C" fn wait(block: Id, until: u64) -> isize {
    group_wait(find(block).done, until) as isize
}
extern "C" fn notify(block: Id, queue: Id, then: Id) {
    group_notify(find(block).done, queue, then);
}

pub fn find_name(name: &str) -> Option<*const ()> {
    Some(match name {
        "create" => create as *const (),
        "create_with_qos_class" => create_as as *const (),
        "perform" => perform as *const (),
        "cancel" => cancel as *const (),
        "testcancel" => is_gone as *const (),
        "wait" => wait as *const (),
        "notify" => notify as *const (),
        _ => return None,
    })
}
