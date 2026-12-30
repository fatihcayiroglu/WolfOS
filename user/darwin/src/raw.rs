//! The program's memory, by the addresses it gives.
//!
//! C has no way to say how much is at an address, so nothing here can be
//! checked. What a program gets wrong it does to itself: this code runs in its
//! process, with no more rights than it has.

pub fn get<T: Copy>(at: *const T) -> T {
    // SAFETY: the program says that there is one; see above.
    unsafe { at.read_unaligned() }
}
pub fn put<T>(at: *mut T, value: T) {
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
    // SAFETY: as in `get`.
    unsafe { core::slice::from_raw_parts(at, count) }
}
pub fn room<'a>(at: *mut u8, count: usize) -> &'a mut [u8] {
    if count == 0 {
        return &mut [];
    }
    // SAFETY: as in `get`; it is used before anything else of the program runs.
    unsafe { core::slice::from_raw_parts_mut(at, count) }
}
/// How many bytes there are before the zero, and no more than `most`.
pub fn length(at: *const u8, most: usize) -> usize {
    (0..most).find(|&n| get(at.wrapping_add(n)) == 0).unwrap_or(most)
}
/// A text without its zero.
pub fn text<'a>(at: *const u8) -> &'a [u8] {
    bytes(at, length(at, usize::MAX))
}
/// As much of `from` as there is room for, and always a zero: whether all was.
pub fn give(to: *mut u8, size: usize, from: &[u8]) -> bool {
    let Some(most) = size.checked_sub(1) else { return false };
    let count = from.len().min(most);
    room(to, count).copy_from_slice(&from[..count]);
    put(to.wrapping_add(count), 0);
    count == from.len()
}
