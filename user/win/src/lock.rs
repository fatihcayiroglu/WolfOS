//! Parts of files that are locked (ADR-0573). Only handles of one program can
//! have a file in common here, so that is whom a lock keeps out: another
//! program that opens the file is not stopped by it.

use alloc::{rc::{Rc, Weak}, vec::Vec};

use crate::Word;
use crate::files::{Data, error::*};
use crate::global::Global;
use crate::io::answer;
use crate::object::{self, Kind, Object, Overlapped};
use crate::raw::get;
use crate::{joined, thread};

const LOCK_VIOLATION: u32 = 33;
const NOT_LOCKED: u32 = 158;

struct Lock {
    /// Whose it is: it goes with its last handle.
    owner: Weak<Object>,
    from: u64,
    count: u64,
    alone: bool,
}
static LOCKS: Global<Vec<Lock>> = Global::new(Vec::new());

fn data(object: &Object) -> Result<&Rc<Data>, u32> {
    match &object.kind {
        Kind::File { data, .. } => Ok(data),
        _ => Err(INVALID_HANDLE),
    }
}

/// Lock `count` bytes from `from` on, now or once it can be.
pub fn take(handle: Word, from: u64, count: u64, alone: bool, waits: bool) -> Result<(), u32> {
    let object = object::get(handle).ok_or(INVALID_HANDLE)?;
    let file = data(&object)?;
    let now = || {
        let mut locks = LOCKS.get();
        locks.retain(|lock| lock.owner.strong_count() != 0);
        let in_the_way = locks.iter().any(|lock| {
            (alone || lock.alone)
                && u128::from(from) < u128::from(lock.from) + u128::from(lock.count)
                && u128::from(lock.from) < u128::from(from) + u128::from(count)
                && lock.owner.upgrade().is_some_and(|other| data(&other).is_ok_and(|other| Rc::ptr_eq(other, file)))
        });
        (!in_the_way).then(|| locks.push(Lock { owner: Rc::downgrade(&object), from, count, alone }))
    };
    match now() {
        Some(()) => Ok(()),
        None if waits => thread::wait(thread::FOREVER, now).ok_or(LOCK_VIOLATION),
        None => Err(LOCK_VIOLATION),
    }
}
/// Exactly what was locked before.
pub fn give(handle: Word, from: u64, count: u64) -> Result<(), u32> {
    let object = object::get(handle).ok_or(INVALID_HANDLE)?;
    data(&object)?;
    let mut locks = LOCKS.get();
    let own = |lock: &Lock| lock.from == from && lock.count == count && core::ptr::eq(lock.owner.as_ptr(), Rc::as_ptr(&object));
    let at = locks.iter().position(own).ok_or(NOT_LOCKED)?;
    locks.remove(at);
    drop(locks);
    thread::changed();
    Ok(())
}

pub extern "win64" fn lock(handle: Word, low: u32, high: u32, count: u32, count_high: u32) -> u32 {
    answer(take(handle, joined(low, high), joined(count, count_high), true, false))
}
pub extern "win64" fn unlock(handle: Word, low: u32, high: u32, count: u32, count_high: u32) -> u32 {
    answer(give(handle, joined(low, high), joined(count, count_high)))
}
/// Its flags: 1 not to wait, 2 for itself alone.
pub extern "win64" fn lock_ex(handle: Word, flags: u32, _zero: u32, count: u32, count_high: u32, overlapped: *mut Overlapped) -> u32 {
    let [low, high] = place(overlapped);
    let done = take(handle, joined(low, high), joined(count, count_high), flags & 2 != 0, flags & 1 == 0);
    if done.is_ok() {
        object::finish(overlapped, 0, 0, object::get(handle).and_then(|object| object.told_at()));
    }
    answer(done)
}
pub extern "win64" fn unlock_ex(handle: Word, _zero: u32, count: u32, count_high: u32, overlapped: *mut Overlapped) -> u32 {
    let [low, high] = place(overlapped);
    answer(give(handle, joined(low, high), joined(count, count_high)))
}
/// Where in the file an OVERLAPPED says.
fn place(overlapped: *mut Overlapped) -> [u32; 2] {
    get(overlapped.wrapping_byte_add(core::mem::offset_of!(Overlapped, offset)).cast())
}
