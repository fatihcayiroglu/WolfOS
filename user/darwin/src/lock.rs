//! Waiting for each other: a word in memory, and Linux' `futex` for it.

use core::{
    cell::UnsafeCell,
    ops::{Deref, DerefMut},
    sync::atomic::{AtomicU32, Ordering::*},
};

use crate::{
    sys::{self, sys},
    thread,
};
use wolfos_macho::abi::errno;

/// Wait while the word is `is`, for so many nanoseconds; false if they are over.
pub fn wait(word: &AtomicU32, is: u32, most: Option<u64>) -> bool {
    let time = most.map(|n| [n / 1_000_000_000, n % 1_000_000_000]);
    let at = time.as_ref().map_or(core::ptr::null(), |t| t.as_ptr());
    sys!(202, word.as_ptr(), 128, is, at) != Err(errno::ETIMEDOUT)
}
/// Wake as many that wait: how many there were.
pub fn wake(word: &AtomicU32, count: u32) -> u64 {
    sys!(202, word.as_ptr(), 129, count).unwrap_or(0)
}

/// 0 open, 1 shut, 2 shut and waited for.
#[repr(transparent)]
pub struct Lock(AtomicU32);
impl Lock {
    pub const fn new() -> Self {
        Self(AtomicU32::new(0))
    }
    pub fn at<'a>(at: *mut u32) -> &'a Self {
        // SAFETY: the program has one there, as with all it gives (`raw`).
        unsafe { &*at.cast() }
    }
    pub fn attempt(&self) -> bool {
        self.0.compare_exchange(0, 1, Acquire, Relaxed).is_ok()
    }
    /// False if the time is over.
    pub fn shut(&self) {
        if !self.attempt() {
            while self.0.swap(2, Acquire) != 0 {
                wait(&self.0, 2, None);
            }
        }
    }
    pub fn open(&self) {
        if self.0.swap(0, Release) == 2 {
            wake(&self.0, 1);
        }
    }
}

/// Something of all threads', for one at a time.
pub struct Shared<T> {
    lock: Lock,
    value: UnsafeCell<T>,
}
// SAFETY: only who has shut the lock comes to the value.
unsafe impl<T> Sync for Shared<T> {}
impl<T> Shared<T> {
    pub const fn new(value: T) -> Self {
        Self { lock: Lock::new(), value: UnsafeCell::new(value) }
    }
    pub fn take(&self) -> Taken<'_, T> {
        self.lock.shut();
        Taken(self)
    }
}
pub struct Taken<'a, T>(&'a Shared<T>);
impl<T> Drop for Taken<'_, T> {
    fn drop(&mut self) {
        self.0.lock.open();
    }
}
impl<T> Deref for Taken<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: the lock is shut as long as this is there.
        unsafe { &*self.0.value.get() }
    }
}
impl<T> DerefMut for Taken<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: as above.
        unsafe { &mut *self.0.value.get() }
    }
}

/// A lock that who has it may shut again.
pub struct Again {
    lock: Lock,
    owner: AtomicU32,
    count: AtomicU32,
}
impl Again {
    pub const fn new() -> Self {
        Self { lock: Lock::new(), owner: AtomicU32::new(0), count: AtomicU32::new(0) }
    }
    pub fn shut(&self) {
        let me = thread::me().number();
        if self.owner.load(Relaxed) != me {
            self.lock.shut();
            self.owner.store(me, Relaxed);
        }
        self.count.fetch_add(1, Relaxed);
    }
    pub fn attempt(&self) -> bool {
        let me = thread::me().number();
        if self.owner.load(Relaxed) != me {
            if !self.lock.attempt() {
                return false;
            }
            self.owner.store(me, Relaxed);
        }
        self.count.fetch_add(1, Relaxed);
        true
    }
    pub fn open(&self) {
        if self.count.fetch_sub(1, Relaxed) == 1 {
            self.owner.store(0, Relaxed);
            self.lock.open();
        }
    }
}

/// Something that is set once, before there are threads.
pub struct Once<T>(UnsafeCell<Option<T>>);
// SAFETY: it is written before there is a second thread, and only read then.
unsafe impl<T> Sync for Once<T> {}
impl<T> Once<T> {
    pub const fn new() -> Self {
        Self(UnsafeCell::new(None))
    }
    pub fn set(&self, value: T) {
        // SAFETY: only `load` does it, once, with nothing running yet.
        unsafe { *self.0.get() = Some(value) }
    }
    pub fn get(&self) -> &T {
        // SAFETY: as above.
        match unsafe { &*self.0.get() } {
            Some(value) => value,
            None => sys::leave(126),
        }
    }
}
