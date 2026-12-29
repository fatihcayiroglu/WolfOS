//! `part.dll`: a library with an entry, functions by name and by number, one
//! that is another library's, an address that has to be moved, and storage for
//! every thread. `check.rs` uses it.
#![no_std]

use core::ffi::c_void;
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering::SeqCst};

#[panic_handler]
fn panicked(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

/// How often the entry heard of each: detached, attached, thread, thread over.
static TOLD: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
/// An address in the file, right only if the library was relocated.
static MOVED: AtomicUsize = AtomicUsize::new(0);
#[used]
static ADDRESS: &AtomicUsize = &MOVED;

#[unsafe(no_mangle)]
pub extern "system" fn DllMain(module: *mut c_void, why: u32, _: *mut c_void) -> i32 {
    TOLD[why as usize & 3].fetch_add(1, SeqCst);
    if why == 1 {
        ADDRESS.store(module as usize, SeqCst);
    }
    1
}

#[unsafe(no_mangle)]
pub extern "system" fn part_told(why: u32) -> u32 {
    TOLD[why as usize & 3].load(SeqCst)
}

/// The library's handle, by way of the relocated address.
#[unsafe(no_mangle)]
pub extern "system" fn part_module() -> usize {
    // SAFETY: a static of this library, read as what it is.
    unsafe { (&raw const ADDRESS).read_volatile() }.load(SeqCst)
}

#[unsafe(no_mangle)]
pub extern "system" fn part_double(n: i32) -> i32 {
    n * 2
}

/// Calls back, so that frames of the program are below and above this one.
#[unsafe(no_mangle)]
pub extern "system" fn part_calls(back: extern "system" fn(usize) -> i32, with: usize) -> i32 {
    let guard = TOLD[0].load(SeqCst);
    let answer = back(with);
    answer + (TOLD[0].load(SeqCst) - guard) as i32
}
