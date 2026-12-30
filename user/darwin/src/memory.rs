//! `malloc` and its relatives; what is in Rust here lives in the same memory.
//!
//! In front of each block are two words: its size, and whose it is. Small ones
//! are of a few sizes and kept on a list of their size when they are free;
//! large ones are mappings of their own.

use core::{
    alloc::{GlobalAlloc, Layout},
    ptr::null_mut,
};

use crate::{
    lock::Shared,
    raw::{get, put, room},
    sys::{self, PAGE, sys},
};
use wolfos_macho::abi::errno;

const HEAD: usize = 16;
/// Four sizes for each doubling, from 16 to 32768.
const SIZES: usize = 40;
const LARGEST: usize = 32768;
/// What a large one has as its second word; one moved to fit has the address of
/// the block it is in.
const LARGE: usize = 0x100;
const RUN: usize = 128 * 1024;

struct Heap {
    free: [*mut u8; SIZES],
    /// What is left of the last run.
    next: *mut u8,
    left: usize,
}
static HEAP: Shared<Heap> = Shared::new(Heap { free: [null_mut(); SIZES], next: null_mut(), left: 0 });

/// Which size serves so many bytes, and how large it is.
fn size_for(bytes: usize) -> (usize, usize) {
    if bytes <= 64 {
        let at = bytes.max(1).div_ceil(16);
        return (at - 1, at * 16);
    }
    let double = (bytes - 1).ilog2() as usize;
    let step = 1 << (double - 2);
    let part = (bytes - 1 - (1 << double)) / step;
    ((double - 6) * 4 + part + 4, (1 << double) + (part + 1) * step)
}

fn words(block: *mut u8) -> (usize, usize) {
    let head = block.wrapping_sub(HEAD).cast::<usize>();
    (get(head), get(head.wrapping_add(1)))
}
fn mark(block: *mut u8, size: usize, kind: usize) -> *mut u8 {
    let head = block.wrapping_sub(HEAD).cast::<usize>();
    put(head, size);
    put(head.wrapping_add(1), kind);
    block
}

/// The block and whether it is all zeros.
fn make(bytes: usize) -> Option<(*mut u8, bool)> {
    if bytes > LARGEST {
        let size = bytes.checked_add(HEAD)?.checked_next_multiple_of(PAGE)?;
        return Some((mark(sys::map(size)?.wrapping_add(HEAD), size - HEAD, LARGE), true));
    }
    let (kind, size) = size_for(bytes);
    let mut heap = HEAP.take();
    let block = heap.free[kind];
    if !block.is_null() {
        heap.free[kind] = get(block.cast());
        return Some((block, false));
    }
    if heap.left < size + HEAD {
        // What is left is less than one block, and stays unused.
        heap.next = sys::map(RUN)?;
        heap.left = RUN;
    }
    let block = heap.next.wrapping_add(HEAD);
    heap.next = block.wrapping_add(size);
    heap.left -= size + HEAD;
    Some((mark(block, size, kind), true))
}

fn or_errno(block: Option<*mut u8>) -> *mut u8 {
    block.unwrap_or_else(|| {
        sys::fail(errno::ENOMEM);
        null_mut()
    })
}

pub extern "C" fn malloc(bytes: usize) -> *mut u8 {
    or_errno(make(bytes).map(|b| b.0))
}
pub extern "C" fn calloc(count: usize, size: usize) -> *mut u8 {
    or_errno(count.checked_mul(size).and_then(|bytes| {
        let (block, zeros) = make(bytes)?;
        if !zeros {
            room(block, bytes).fill(0);
        }
        Some(block)
    }))
}
pub extern "C" fn free(block: *mut u8) {
    if block.is_null() {
        return;
    }
    let (size, kind) = words(block);
    match kind {
        ..SIZES => {
            let mut heap = HEAP.take();
            put(block.cast(), heap.free[kind]);
            heap.free[kind] = block;
        }
        LARGE => sys::unmap(block.wrapping_sub(HEAD), size + HEAD),
        PAGE.. => free(kind as *mut u8),
        // As Apple's does, not to go on with memory that is not right.
        _ => crate::stop("a block of memory was given back that never was one"),
    }
}
pub extern "C" fn malloc_size(block: *mut u8) -> usize {
    if block.is_null() { 0 } else { words(block).0 }
}
pub extern "C" fn realloc(block: *mut u8, bytes: usize) -> *mut u8 {
    if block.is_null() {
        return malloc(bytes);
    }
    let (size, kind) = words(block);
    // It stays if it is not much too large.
    if bytes <= size && (bytes >= size / 2 || size <= 64) {
        return block;
    }
    if kind == LARGE && bytes > LARGEST {
        let old = block.wrapping_sub(HEAD);
        let new = bytes.checked_add(HEAD).and_then(|b| b.checked_next_multiple_of(PAGE));
        return or_errno(new.and_then(|new| sys!(25, old, size + HEAD, new, 1).ok().map(|at| mark((at as *mut u8).wrapping_add(HEAD), new - HEAD, LARGE))));
    }
    let new = malloc(bytes);
    if !new.is_null() {
        let count = size.min(bytes);
        room(new, count).copy_from_slice(room(block, count));
        free(block);
    }
    new
}
pub extern "C" fn reallocf(block: *mut u8, bytes: usize) -> *mut u8 {
    let new = realloc(block, bytes);
    if new.is_null() {
        free(block);
    }
    new
}
pub fn aligned(align: usize, bytes: usize) -> Option<*mut u8> {
    if align <= HEAD {
        return make(bytes).map(|b| b.0);
    }
    let (block, _) = make(bytes.checked_add(align)?)?;
    let size = words(block).0;
    let at = (block as usize).next_multiple_of(align);
    if at == block as usize {
        return Some(block);
    }
    // At least 16 bytes further on, as all blocks are at a multiple of that.
    Some(mark(at as *mut u8, size - (at - block as usize), block as usize))
}
pub extern "C" fn posix_memalign(to: *mut *mut u8, align: usize, bytes: usize) -> i32 {
    if !align.is_power_of_two() || align < 8 {
        return errno::EINVAL;
    }
    match aligned(align, bytes) {
        Some(block) => {
            put(to, block);
            0
        }
        None => errno::ENOMEM,
    }
}
pub extern "C" fn aligned_alloc(align: usize, bytes: usize) -> *mut u8 {
    if !align.is_power_of_two() || !bytes.is_multiple_of(align) {
        sys::fail(errno::EINVAL);
        return null_mut();
    }
    or_errno(aligned(align, bytes))
}
pub extern "C" fn valloc(bytes: usize) -> *mut u8 {
    or_errno(aligned(PAGE, bytes))
}

/// With no other thread in the middle of it, as a copy of the process has only
/// the one that made it.
pub fn alone<T>(what: impl FnOnce() -> T) -> T {
    let _heap = HEAP.take();
    what()
}

struct Mine;
#[global_allocator]
static MINE: Mine = Mine;
// SAFETY: blocks are as large and as aligned as asked for, and nobody else's
// until they are given back.
unsafe impl GlobalAlloc for Mine {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        aligned(layout.align(), layout.size()).unwrap_or(null_mut())
    }
    unsafe fn dealloc(&self, at: *mut u8, _: Layout) {
        free(at);
    }
    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if layout.align() <= HEAD {
            return realloc(at, size);
        }
        let Some(new) = aligned(layout.align(), size) else { return null_mut() };
        let count = layout.size().min(size);
        room(new, count).copy_from_slice(room(at, count));
        free(at);
        new
    }
}
