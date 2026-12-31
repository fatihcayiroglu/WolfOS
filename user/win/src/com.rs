//! Objects as the Component Object Model has them: their functions in a table,
//! counted by who holds them. Direct3D's have more in common and are in `dx`.

use alloc::boxed::Box;
use core::cell::Cell;

use crate::Word;
use crate::raw::{get, put};

pub const OK: u32 = 0;
pub const NO_INTERFACE: u32 = 0x8000_4002;
pub const POINTER: u32 = 0x8000_4003;
pub const NO_CLASS: u32 = 0x8004_0154;
pub const DENIED: u32 = 0x8007_0005;
pub const INVALID: u32 = 0x8007_0057;
pub const NOT_FOUND: u32 = 0x8007_0490;

/// The name of an interface or a class, as its 16 bytes are read as one number.
pub const fn guid(a: u32, b: u16, c: u16, d: u64) -> u128 {
    a as u128 | (b as u128) << 32 | (c as u128) << 48 | (d.swap_bytes() as u128) << 64
}
pub const UNKNOWN: u128 = guid(0, 0, 0, 0xc000_0000_0000_0046);

/// The functions of an interface.
#[repr(transparent)]
pub struct Table<const N: usize>(pub [*const (); N]);
// SAFETY: addresses of functions, which never change.
unsafe impl<const N: usize> Sync for Table<N> {}

/// What an object is of.
pub trait Class: 'static {
    /// The interfaces it has beside IUnknown.
    const NAMES: &'static [u128];
}

#[repr(C)]
pub struct Object<T> {
    table: *const (),
    holds: Cell<u32>,
    it: T,
}

/// A new one, held once, and its address for the program.
pub fn new<T: Class, const N: usize>(table: &'static Table<N>, it: T) -> Word {
    Box::into_raw(Box::new(Object { table: table.0.as_ptr().cast(), holds: Cell::new(1), it })) as Word
}
fn object<T: Class>(this: Word) -> &'static Object<T> {
    // SAFETY: the program calls one of this class' functions with an object that
    // it holds.
    unsafe { &*(this as *const Object<T>) }
}
pub fn of<T: Class>(this: Word) -> &'static T {
    &object::<T>(this).it
}

// The three functions that every table begins with.

pub extern "win64" fn query<T: Class>(this: Word, name: *const u128, to: *mut Word) -> u32 {
    if to.is_null() || name.is_null() {
        return POINTER;
    }
    let name = get(name);
    let has = name == UNKNOWN || T::NAMES.contains(&name);
    put(to, if has { this } else { 0 });
    if has {
        hold::<T>(this);
        OK
    } else {
        NO_INTERFACE
    }
}
pub extern "win64" fn hold<T: Class>(this: Word) -> u32 {
    let holds = &object::<T>(this).holds;
    holds.set(holds.get() + 1);
    holds.get()
}
pub extern "win64" fn release<T: Class>(this: Word) -> u32 {
    let holds = &object::<T>(this).holds;
    holds.set(holds.get() - 1);
    let left = holds.get();
    if left == 0 {
        // SAFETY: made in `new`, and nobody holds it any more.
        drop(unsafe { Box::from_raw(this as *mut Object<T>) });
    }
    left
}

/// Give the program the interface it names of a new object, or none.
pub fn give<T: Class>(object: Word, name: *const u128, to: *mut Word) -> u32 {
    let answer = query::<T>(object, name, to);
    release::<T>(object);
    answer
}

/// An object that another one holds.
pub struct Held<T: Class>(Word, core::marker::PhantomData<T>);
impl<T: Class> Held<T> {
    pub fn new(object: Word) -> Self {
        hold::<T>(object);
        Self(object, core::marker::PhantomData)
    }
}
impl<T: Class> core::ops::Deref for Held<T> {
    type Target = T;
    fn deref(&self) -> &T {
        of(self.0)
    }
}
impl<T: Class> Drop for Held<T> {
    fn drop(&mut self) {
        release::<T>(self.0);
    }
}
