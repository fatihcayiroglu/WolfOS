//! The thread that waits for the times and the files that `dispatch` was asked to watch
//! (ADR-0584): one for all of them, asleep as long as none is due.

use alloc::{sync::{Arc, Weak}, vec::Vec};
use core::{ptr::{null, null_mut}, sync::atomic::{AtomicI32, AtomicU32, Ordering::*}};

use super::source::Source;
use crate::{lock::Shared, objc, sys::sys, thread, time};

/// What comes at a time of the clock that never goes back, or of the one on the wall.
pub enum Due {
    Once(alloc::boxed::Box<dyn FnOnce()>),
    Source(Weak<Source>),
}
struct Entry {
    /// As `dispatch_time` has it.
    at: u64,
    what: Due,
}
// SAFETY: what is within was given to be done by another thread.
unsafe impl Send for Entry {}
static TIMES: Shared<Vec<Entry>> = Shared::new(Vec::new());
static FILES: Shared<Vec<Weak<Source>>> = Shared::new(Vec::new());
static BELL: AtomicI32 = AtomicI32::new(-1);
static THERE: AtomicU32 = AtomicU32::new(0);

/// How many nanoseconds are left until then: None if it never comes, 0 if it is over.
pub fn left(until: u64) -> Option<u64> {
    match until as i64 {
        -1 => None,
        // Below 0 it is by the clock on the wall.
        wall if wall < 0 => Some(wall.unsigned_abs().saturating_sub(time::now(0))),
        _ => Some(until.saturating_sub(time::now(1))),
    }
}

pub fn ring() {
    let bell = BELL.load(Acquire);
    if bell >= 0 {
        let one = 1u64;
        let _ = sys!(1, bell, &raw const one, 8);
    }
}
/// The thread is there from the first thing on that it waits for.
fn begin() {
    if THERE.swap(1, AcqRel) == 0 {
        BELL.store(sys!(290, 0, 0x8_0800).map_or(-1, |file| file as i32), Release);
        let mut new = null();
        let attributes = [0u64, 256 * 1024, 2, 0, 0, 0, 0, 0];
        if thread::pthread_create(&mut new, attributes.as_ptr(), keeper, null_mut()) != 0 {
            THERE.store(0, Release);
        }
    }
    ring();
}
pub fn at(at: u64, what: Due) {
    if left(at).is_some() {
        TIMES.take().push(Entry { at, what });
        begin();
    }
}
/// A timer has another time now.
pub fn forget(source: &Arc<Source>) {
    TIMES.take().retain(|one| !matches!(&one.what, Due::Source(it) if core::ptr::eq(it.as_ptr(), Arc::as_ptr(source))));
}
pub fn watch(source: &Arc<Source>) {
    let mut files = FILES.take();
    if !files.iter().any(|one| core::ptr::eq(one.as_ptr(), Arc::as_ptr(source))) {
        files.push(Arc::downgrade(source));
    }
    drop(files);
    begin();
}
/// The signals need it only for its bell.
pub fn listen() {
    begin();
}

extern "C" fn keeper(_: *mut u8) -> *mut u8 {
    crate::signal::block_all();
    loop {
        let (mut due, mut next) = (Vec::new(), None::<u64>);
        {
            let mut times = TIMES.take();
            let mut n = 0;
            while n < times.len() {
                match left(times[n].at) {
                    Some(0) => due.push(times.remove(n)),
                    more => {
                        next = next.into_iter().chain(more).min();
                        n += 1;
                    }
                }
            }
        }
        let any = !due.is_empty();
        // In the order of their times.
        due.sort_by_key(|one| one.at);
        for one in due {
            objc::pooled(|| match one.what {
                Due::Once(what) => what(),
                Due::Source(source) => if let Some(source) = source.upgrade() {
                    source.time_is_up();
                },
            });
        }
        crate::signal::came(|number, count| super::source::signal_came(number, count));
        if any {
            continue;
        }
        let files: Vec<Arc<Source>> = {
            let mut files = FILES.take();
            files.retain(|one| one.strong_count() != 0);
            files.iter().filter_map(Weak::upgrade).collect()
        };
        let mut all = alloc::vec![[BELL.load(Relaxed), 1]];
        // Linux: 1 to read, 4 to write.
        all.extend(files.iter().map(|one| [one.handle as i32, if one.is_to_read() { 1 } else { 4 }]));
        let wait = next.map_or(-1, |left| left.div_ceil(1_000_000).min(1 << 30) as i64);
        if sys!(7, all.as_mut_ptr(), all.len(), wait).is_err() {
            continue;
        }
        if all[0][1] >> 16 != 0 {
            let mut count = 0u64;
            let _ = sys!(0, all[0][0], &raw mut count, 8);
        }
        for (source, _) in files.iter().zip(&all[1..]).filter(|two| two.1[1] >> 16 != 0) {
            // Not again before the program has seen to it.
            FILES.take().retain(|one| !core::ptr::eq(one.as_ptr(), Arc::as_ptr(source)));
            objc::pooled(|| source.file_is_ready());
        }
    }
}
