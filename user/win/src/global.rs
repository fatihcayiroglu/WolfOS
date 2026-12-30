//! What all threads of the program share.
//!
//! Only one thread runs at a time, and none is stopped while it runs code of
//! this program (`thread::clock`): it gives way only in `thread::pause`. So a
//! `RefCell` is enough, and one still borrowed over a pause is a mistake here
//! that ends the program with its place instead of damaging anything.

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

/// WolfOS's fonts, for `font`.
pub use wolfos::fonts;
