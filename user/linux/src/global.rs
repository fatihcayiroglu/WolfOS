//! What the calls share. One of the program's threads runs at a time, and none
//! while this program's own code does, so a `RefCell` is enough; one that is
//! borrowed twice is a mistake here that ends the program with its place.

use core::cell::{RefCell, RefMut};

pub struct Global<T>(RefCell<T>);

// SAFETY: see above: one thread at a time, and the others are not in here.
unsafe impl<T> Sync for Global<T> {}

impl<T> Global<T> {
    pub const fn new(value: T) -> Self {
        Self(RefCell::new(value))
    }
    #[track_caller]
    pub fn get(&self) -> RefMut<'_, T> {
        let place = core::panic::Location::caller();
        self.0.try_borrow_mut().unwrap_or_else(|_| panic!("in use at {}:{}", place.file(), place.line()))
    }
}
