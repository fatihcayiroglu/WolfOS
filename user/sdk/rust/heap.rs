//! The allocator behind `alloc` for desktop programs (ADR-0438), over
//! MEM_MAP.
//!
//! A block is a power of two, 16 bytes to 16 KiB. A freed block is kept on
//! its size's list for the next one; blocks come from runs of `RUN` pages.
//! Anything larger is a mapping of its own, given back when it is freed.
//! A program has one thread, so nothing here is shared. The pages are
//! reached through [`Pages`], so this file is tested on the host.

use core::alloc::Layout;
use core::cell::UnsafeCell;
use core::ptr::null_mut;

pub const PAGE: usize = 4096;
/// Pages of one run of blocks.
const RUN: usize = 8;
/// The largest block, and how many sizes there are.
const LARGEST: usize = 16 * 1024;
const SMALLEST: usize = 16;
const SIZES: usize = (LARGEST / SMALLEST).trailing_zeros() as usize + 1;

/// Where memory comes from.
///
/// # Safety
/// `map` returns fresh, zeroed, writable, page-aligned memory that is
/// nobody else's until `unmap`, or null.
pub unsafe trait Pages {
    fn map(&self, pages: usize) -> *mut u8;
    /// # Safety
    /// `at` came from `map(pages)`, and nothing uses it any more.
    unsafe fn unmap(&self, at: *mut u8, pages: usize);
}

pub struct Heap<P> {
    pages: P,
    /// The first free block of each size; each holds the next one's address.
    free: UnsafeCell<[*mut u8; SIZES]>,
}

// SAFETY: a program has one thread, and no signal or interrupt handler of
// its own, so no two calls are ever inside this at once.
unsafe impl<P> Sync for Heap<P> {}

/// Which list serves `layout`, or None for a mapping of its own.
fn size_of_block(layout: Layout) -> Option<usize> {
    let bytes = layout.size().max(layout.align()).max(SMALLEST);
    (bytes <= LARGEST).then(|| (bytes.next_power_of_two() / SMALLEST).trailing_zeros() as usize)
}

impl<P: Pages> Heap<P> {
    pub const fn new(pages: P) -> Self {
        Self { pages, free: UnsafeCell::new([null_mut(); SIZES]) }
    }

    /// Memory for `layout`, or null.
    pub fn allocate(&self, layout: Layout) -> *mut u8 {
        // Runs are page-aligned and nothing more.
        if layout.align() > PAGE {
            return null_mut();
        }
        let Some(size) = size_of_block(layout) else {
            return self.pages.map(layout.size().div_ceil(PAGE));
        };
        // SAFETY: one thread, and no other borrow of the lists is alive.
        let free = unsafe { &mut *self.free.get() };
        if free[size].is_null() {
            let run = self.pages.map(RUN);
            if run.is_null() {
                return null_mut();
            }
            let bytes = SMALLEST << size;
            for at in (0..RUN * PAGE / bytes).rev() {
                // SAFETY: whole blocks inside the fresh run, each at least
                // 16 bytes and aligned to 16.
                unsafe {
                    let block = run.add(at * bytes);
                    block.cast::<*mut u8>().write(free[size]);
                    free[size] = block;
                }
            }
        }
        let block = free[size];
        // SAFETY: a free block on this list holds the next one's address.
        free[size] = unsafe { block.cast::<*mut u8>().read() };
        block
    }

    /// Take back what `allocate(layout)` gave.
    ///
    /// # Safety
    /// `at` came from `allocate` with this `layout`, and nothing uses it.
    pub unsafe fn release(&self, at: *mut u8, layout: Layout) {
        // SAFETY: as the caller promises; one thread, no other borrow.
        unsafe {
            match size_of_block(layout) {
                None => self.pages.unmap(at, layout.size().div_ceil(PAGE)),
                Some(size) => {
                    let free = &mut *self.free.get();
                    at.cast::<*mut u8>().write(free[size]);
                    free[size] = at;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::alloc::{alloc_zeroed, dealloc};
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    struct Host {
        left: Cell<usize>,
        live: RefCell<Vec<(usize, usize)>>,
    }

    // SAFETY: page-aligned zeroed memory from the host's allocator.
    unsafe impl Pages for Host {
        fn map(&self, pages: usize) -> *mut u8 {
            if pages == 0 || pages > self.left.get() {
                return null_mut();
            }
            self.left.set(self.left.get() - pages);
            // SAFETY: a layout of at least one page.
            let at = unsafe { alloc_zeroed(Layout::from_size_align(pages * PAGE, PAGE).unwrap()) };
            self.live.borrow_mut().push((at as usize, pages));
            at
        }
        unsafe fn unmap(&self, at: *mut u8, pages: usize) {
            let mut live = self.live.borrow_mut();
            let i = live.iter().position(|&r| r == (at as usize, pages)).expect("a live mapping, whole");
            live.remove(i);
            self.left.set(self.left.get() + pages);
            // SAFETY: allocated above with this layout.
            unsafe { dealloc(at, Layout::from_size_align(pages * PAGE, PAGE).unwrap()) }
        }
    }

    fn heap(pages: usize) -> Heap<Host> {
        Heap::new(Host { left: Cell::new(pages), ..Host::default() })
    }

    fn layout(size: usize, align: usize) -> Layout {
        Layout::from_size_align(size, align).unwrap()
    }

    #[test]
    fn blocks_are_aligned_apart_and_used_again() {
        let h = heap(4000);
        let mut live: Vec<(usize, Layout)> = Vec::new();
        for i in 0..3000usize {
            let l = layout(1 + i * 37 % 20_000, 1 << (i % 13));
            let at = h.allocate(l);
            assert!(!at.is_null() && at as usize % l.align() == 0);
            // SAFETY: just allocated, `l.size()` bytes.
            unsafe { at.write_bytes(i as u8, l.size()) };
            assert!(live.iter().all(|&(b, m)| at as usize + l.size() <= b || b + m.size() <= at as usize));
            live.push((at as usize, l));
            if i % 3 != 0 {
                let (at, l) = live.swap_remove(i * 7 % live.len());
                // SAFETY: allocated above with this layout, used no more.
                unsafe { h.release(at as *mut u8, l) };
            }
        }
        // Freed and asked again: the same block, and no new pages.
        let left = h.pages.left.get();
        let a = h.allocate(layout(100, 8));
        // SAFETY: as above.
        unsafe { h.release(a, layout(100, 8)) };
        assert_eq!(h.allocate(layout(128, 1)), a);
        assert!(left - h.pages.left.get() <= RUN);
    }

    #[test]
    fn large_blocks_go_back_and_running_out_is_null() {
        let h = heap(RUN + 5);
        let l = layout(LARGEST + 1, 16);
        let big = h.allocate(l);
        assert!(!big.is_null() && h.pages.left.get() == RUN);
        assert!(h.allocate(layout(PAGE * (RUN + 1), 8)).is_null());
        // SAFETY: allocated above, used no more.
        unsafe { h.release(big, l) };
        assert_eq!(h.pages.left.get(), RUN + 5);
        assert!(!h.allocate(layout(LARGEST, 4096)).is_null());
        assert!(!h.allocate(layout(LARGEST, 4096)).is_null());
        assert!(h.allocate(layout(LARGEST, 4096)).is_null(), "no third in the run, no pages for another");
        assert!(h.allocate(layout(64, 8192)).is_null(), "past a page's alignment");
    }
}
