//! The program's memory, by the addresses it gives to C's functions.
//!
//! C has no way to say how much is at an address, so nothing here can be
//! checked. What a program gets wrong it does to itself: this code runs in its
//! process, with no more rights than it has, and a page that is not there ends
//! the program with its place (`fault::raise`).

use alloc::vec::Vec;

pub fn get<T: Copy>(at: *const T) -> T {
    // SAFETY: the program says that there is one; see above.
    unsafe { at.read_unaligned() }
}
pub fn put<T: Copy>(at: *mut T, value: T) {
    // SAFETY: as in `get`.
    unsafe { at.write_unaligned(value) }
}
/// Put it where the program wants it, if it does.
pub fn maybe<T: Copy>(at: *mut T, value: T) {
    if !at.is_null() {
        put(at, value);
    }
}
pub fn bytes<'a>(at: *const u8, count: usize) -> &'a [u8] {
    if count == 0 {
        return &[];
    }
    // SAFETY: as in `get`; no other thread runs while it is used.
    unsafe { core::slice::from_raw_parts(at, count) }
}
pub fn room<'a>(at: *mut u8, count: usize) -> &'a mut [u8] {
    if count == 0 {
        return &mut [];
    }
    // SAFETY: as in `bytes`.
    unsafe { core::slice::from_raw_parts_mut(at, count) }
}
/// How many there are before the zero, and no more than `most`.
pub fn length<T: Copy + Default + PartialEq>(at: *const T, most: usize) -> usize {
    (0..most).find(|&n| get(at.wrapping_add(n)) == T::default()).unwrap_or(most)
}
pub fn list<T: Copy + Default + PartialEq>(at: *const T, most: usize) -> Vec<T> {
    (0..length(at, most)).map(|n| get(at.wrapping_add(n))).collect()
}
/// All of `from` and a zero.
pub fn give<T: Copy + Default>(to: *mut T, from: &[T]) {
    for (n, one) in from.iter().chain([&T::default()]).enumerate() {
        put(to.wrapping_add(n), *one);
    }
}
