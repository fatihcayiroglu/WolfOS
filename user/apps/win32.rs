//! WolfOS desktop application "win32" (ADR-0545), in Rust: runs a program of
//! 32-bit Windows, as `win` does one of 64-bit Windows.
//!
//! Windows' library for such a program is `win`'s, built for the processor's
//! 32-bit mode. That is no program WolfOS can start, so it is in this one,
//! which puts it at a chance place high in the low window, puts its addresses
//! right, gives it a stack and jumps to it. Nothing goes back from there.
#![no_std]
#![no_main]

#[macro_use]
extern crate wolfos;

use core::arch::asm;
use wolfos::sys;

/// What build.rs made of the library: see `short_image` there.
static IMAGE: &[u8] = include_bytes!(env!("WOLFOS_WIN32"));

const PAGE: usize = 4096;
/// The low window (ADR-0541) and how far from its end the library may begin.
const WINDOW: [usize; 2] = [0x40_0000, 0x2040_0000];
const CHANCE: usize = 256;
const STACK: usize = 16;
/// The words' longest text: they come on one page.
const WORDS: usize = 64;

/// The numbers MEM_PROTECT takes.
const READ: u64 = 1;
const READ_WRITE: u64 = 3;
const READ_RUN: u64 = 5;

/// The kernel's segments for Ring 3's data and 32-bit code.
const DATA: u64 = 0x2b;
const SHORT_CODE: u64 = 0x3b;

fn word(at: usize) -> usize {
    u32::from_le_bytes(IMAGE[at * 4..at * 4 + 4].try_into().unwrap_or_default()) as usize
}

fn kernel(number: u64, a: usize, b: u64, c: u64) -> bool {
    wolfos::call(number, a as u64, b, c) >= 0
}

fn main(args: wolfos::Args) -> i32 {
    let [entry, run, read, long, end, count] = core::array::from_fn(word);
    let bytes = &IMAGE[(6 + count) * 4..];
    let pages = end.div_ceil(PAGE);
    let mut chance = [0];
    if wolfos::random(&mut chance).is_err() {
        println!("win32: no random numbers");
        return 1;
    }
    // From the window's end down: free pages, the library, a free page, its stack,
    // another free page.
    let top = WINDOW[1] - PAGE * (1 + chance[0] as usize % CHANCE);
    let base = top - pages * PAGE;
    let stack = base - (1 + STACK) * PAGE;
    if long > end || bytes.len() != long || !kernel(sys::MEM_MAP, pages, READ_WRITE, base as u64) || !kernel(sys::MEM_MAP, STACK, READ_WRITE, stack as u64) {
        println!("win32: no room for Windows' library");
        return 1;
    }
    // SAFETY: the pages were just mapped, for this alone, and hold as many.
    unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), base as *mut u8, long) };
    for n in 0..count {
        let at = base + word(6 + n);
        // SAFETY: build.rs lists words within the library, not aligned ones.
        unsafe { (at as *mut u32).write_unaligned((at as *const u32).read_unaligned() + base as u32) };
    }
    if !kernel(sys::MEM_PROTECT, base, (run / PAGE) as u64, READ_RUN) || !kernel(sys::MEM_PROTECT, base + run, ((read - run) / PAGE) as u64, READ) {
        println!("win32: the library may not run");
        return 1;
    }

    // At the stack's upper end the words, then where they are, then what is
    // taken of the window, then what the library is called with.
    let mut at = stack + STACK * PAGE;
    let mut put = |bytes: &[u8]| {
        at = (at - bytes.len()) & !3;
        // SAFETY: the stack is this program's own; the words, from one page, and
        // the few numbers are far shorter than it.
        unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), at as *mut u8, bytes.len()) };
        at as u32
    };
    let mut places = [[0; 4]; WORDS];
    let given = args.len().min(WORDS);
    for (n, place) in places.iter_mut().enumerate().take(given) {
        put(&[0; 4]);
        *place = put(args.get(n).unwrap_or("").as_bytes()).to_le_bytes();
    }
    let places = put(places[..given].as_flattened());
    let taken = [stack, stack + STACK * PAGE, base, top].map(|at| (at as u32).to_le_bytes());
    let taken = put(taken.as_flattened());
    // The address a call would leave comes first, 4 below a multiple of 16.
    let call = [0, given as u32, places, taken, 2].map(u32::to_le_bytes);
    let low = put(&[]) as usize;
    put(&[0; 16][..low % 16]);
    let sp = put(call.as_flattened());
    // SAFETY: the 32-bit code, its stack and the segments are there; nothing of
    // this program is used after it, and nothing returns.
    unsafe {
        asm!(
            "mov ds, {data:x}",
            "mov es, {data:x}",
            "mov fs, {data:x}",
            "mov rsp, {sp}",
            "xor ebp, ebp",
            "push {code}",
            "push {entry}",
            "retfq",
            data = in(reg) DATA,
            sp = in(reg) sp as u64,
            code = in(reg) SHORT_CODE,
            entry = in(reg) (base + entry) as u64,
            options(noreturn),
        )
    }
}

entry!(main);
