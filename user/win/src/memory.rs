//! Memory for programs: heaps, and pages.

use core::alloc::Layout;

use alloc::vec::Vec;

use crate::files::error::*;
use crate::global::Global;
use crate::thread::set_error;
use wolfos::sys;

/// Before each block: how large it is.
const HEAD: usize = 16;

fn layout(bytes: usize) -> Option<Layout> {
    Layout::from_size_align(bytes.checked_add(HEAD)?, 16).ok()
}

const ZEROED: u32 = 8;
const IN_PLACE: u32 = 0x10;

pub fn take(bytes: usize, flags: u32) -> u64 {
    let Some(layout) = layout(bytes) else { return 0 };
    // SAFETY: the layout is not empty; the head is inside it.
    unsafe {
        let at = if flags & ZEROED != 0 { alloc::alloc::alloc_zeroed(layout) } else { alloc::alloc::alloc(layout) };
        if at.is_null() {
            return 0;
        }
        at.cast::<u64>().write(bytes as u64);
        at.add(HEAD) as u64
    }
}

fn size(at: u64) -> usize {
    // SAFETY: `at` is one of `take`'s, says the program.
    unsafe { ((at as usize - HEAD) as *const u64).read() as usize }
}

pub fn give(at: u64) {
    if at != 0
        && let Some(layout) = layout(size(at))
    {
        // SAFETY: as it was taken.
        unsafe { alloc::alloc::dealloc((at as usize - HEAD) as *mut u8, layout) }
    }
}

/// All heaps are one; each only has a number of its own.
pub const HEAP: u64 = 0x10_0000;

pub extern "win64" fn process_heap() -> u64 {
    HEAP
}
pub extern "win64" fn heap_create(_options: u32, _first: u64, _most: u64) -> u64 {
    // Blocks of a heap that is destroyed would have to go with it.
    let mut heaps = HEAPS.get();
    let number = HEAP + 16 * (heaps.len() as u64 + 1);
    heaps.push(Vec::new());
    number
}
/// The blocks of each heap but the first.
static HEAPS: Global<Vec<Vec<u64>>> = Global::new(Vec::new());

fn with_heap(heap: u64, f: impl FnOnce(&mut Vec<u64>)) {
    if let Some(n) = heap.checked_sub(HEAP + 16)
        && let Some(blocks) = HEAPS.get().get_mut(n as usize / 16)
    {
        f(blocks);
    }
}
pub extern "win64" fn heap_destroy(heap: u64) -> u32 {
    let mut blocks = Vec::new();
    with_heap(heap, |all| blocks = core::mem::take(all));
    blocks.into_iter().for_each(give);
    1
}
pub extern "win64" fn heap_alloc(heap: u64, flags: u32, bytes: u64) -> u64 {
    let at = take(bytes as usize, flags);
    if at != 0 {
        with_heap(heap, |blocks| blocks.push(at));
    }
    at
}
pub extern "win64" fn heap_free(heap: u64, _flags: u32, at: u64) -> u32 {
    with_heap(heap, |blocks| blocks.retain(|&b| b != at));
    give(at);
    1
}
pub extern "win64" fn heap_realloc(heap: u64, flags: u32, at: u64, bytes: u64) -> u64 {
    if at == 0 {
        return heap_alloc(heap, flags, bytes);
    }
    let before = size(at);
    let bytes = bytes as usize;
    if bytes == before {
        return at;
    }
    if flags & IN_PLACE != 0 {
        return 0;
    }
    let to = take(bytes, flags);
    if to != 0 {
        // SAFETY: both blocks have so many.
        unsafe { (to as *mut u8).copy_from_nonoverlapping(at as *const u8, before.min(bytes)) };
        with_heap(heap, |blocks| blocks.iter_mut().filter(|b| **b == at).for_each(|b| *b = to));
        give(at);
    }
    to
}
pub extern "win64" fn heap_size(_heap: u64, _flags: u32, at: u64) -> u64 {
    if at == 0 { u64::MAX } else { size(at) as u64 }
}
pub extern "win64" fn heap_validate(_heap: u64, _flags: u32, _at: u64) -> u32 {
    1
}
pub extern "win64" fn heap_set_information(_heap: u64, _class: u32, _from: u64, _bytes: u64) -> u32 {
    // The kinds of heap a program may ask for are only faster ones.
    1
}

/// `LocalAlloc` and `GlobalAlloc`: the handle is the address.
pub extern "win64" fn local_alloc(flags: u32, bytes: u64) -> u64 {
    let at = take(bytes as usize, if flags & 0x40 != 0 { ZEROED } else { 0 });
    if at == 0 {
        set_error(NOT_ENOUGH_MEMORY);
    }
    at
}
pub extern "win64" fn local_realloc(at: u64, bytes: u64, flags: u32) -> u64 {
    heap_realloc(HEAP, if flags & 0x40 != 0 { ZEROED } else { 0 }, at, bytes)
}
pub extern "win64" fn local_free(at: u64) -> u64 {
    give(at);
    0
}
pub extern "win64" fn local_lock(at: u64) -> u64 {
    at
}
pub extern "win64" fn local_unlock(_at: u64) -> u32 {
    set_error(0);
    0
}
pub extern "win64" fn local_size(at: u64) -> u64 {
    if at == 0 { 0 } else { size(at) as u64 }
}

/// Pages a program took: where, how many, and what each may be used for.
struct Region {
    at: u64,
    pages: Vec<u32>,
}
static REGIONS: Global<Vec<Region>> = Global::new(Vec::new());

const PAGE: u64 = 4096;
const COMMIT: u32 = 0x1000;
const RESERVE: u32 = 0x2000;

/// Windows' protection as WolfOS's. Never written and run at once.
fn right(protect: u32) -> Result<u64, u32> {
    match protect & 0xff {
        // None: WolfOS has no pages nobody may read, so it is said.
        1 => Err(NOT_SUPPORTED),
        2 => Ok(1),
        4 | 8 => Ok(3),
        0x10 | 0x20 => Ok(5),
        0x40 | 0x80 => Err(ACCESS_DENIED),
        _ => Err(INVALID_PARAMETER),
    }
}

fn set_right(at: u64, pages: u64, right: u64) -> Result<(), u32> {
    wolfos::check(wolfos::call(sys::MEM_PROTECT, at, pages, right)).map(drop).map_err(|_| INVALID_PARAMETER)
}

/// `VirtualAlloc`. WolfOS sets nothing aside without giving it: reserving gives
/// the pages at once, and counts against what a program may have.
pub extern "win64" fn virtual_alloc(at: u64, bytes: u64, kind: u32, protect: u32) -> u64 {
    let done = (|| {
        if bytes == 0 || kind & (COMMIT | RESERVE) == 0 {
            return Err(INVALID_PARAMETER);
        }
        // Pages that are only reserved can't be used, so how is not asked yet.
        let right = if kind & COMMIT != 0 || protect != 1 { right(protect)? } else { 3 };
        let mut regions = REGIONS.get();
        if at != 0 {
            let from = at & !(PAGE - 1);
            let end = at.checked_add(bytes).ok_or(INVALID_PARAMETER)?.next_multiple_of(PAGE);
            let region = regions.iter_mut().find(|r| from >= r.at && end <= r.at + r.pages.len() as u64 * PAGE).ok_or(487u32)?;
            if kind & COMMIT != 0 {
                set_right(from, (end - from) / PAGE, right)?;
                region.pages[((from - region.at) / PAGE) as usize..((end - region.at) / PAGE) as usize].fill(protect);
            }
            return Ok(from);
        }
        let pages = bytes.div_ceil(PAGE);
        let at = wolfos::map(pages, true).map_err(|_| NOT_ENOUGH_MEMORY)? as u64;
        if kind & COMMIT != 0 && right != 3 {
            set_right(at, pages, right)?;
        }
        regions.push(Region { at, pages: alloc::vec![if kind & COMMIT != 0 { protect } else { 0 }; pages as usize] });
        Ok(at)
    })();
    done.map_err(set_error).unwrap_or(0)
}

/// `VirtualFree`: all of a region (0x8000), or pages of it that are zero when
/// they are taken again (0x4000).
pub extern "win64" fn virtual_free(at: u64, bytes: u64, kind: u32) -> u32 {
    let mut regions = REGIONS.get();
    let found = regions.iter().position(|r| (r.at..r.at + r.pages.len() as u64 * PAGE).contains(&at));
    crate::io::answer((|| {
        let n = found.ok_or(487u32)?;
        if kind == 0x8000 {
            if regions[n].at != at || bytes != 0 {
                return Err(INVALID_PARAMETER);
            }
            let region = regions.remove(n);
            return wolfos::unmap(region.at as *mut u8, region.pages.len() as u64).map_err(|_| INVALID_PARAMETER);
        }
        let region = &mut regions[n];
        let whole = region.at + region.pages.len() as u64 * PAGE;
        let from = at & !(PAGE - 1);
        let end = if bytes == 0 { whole } else { (at + bytes).next_multiple_of(PAGE).min(whole) };
        if kind != 0x4000 {
            return Err(INVALID_PARAMETER);
        }
        set_right(from, (end - from) / PAGE, 3)?;
        // SAFETY: pages of the program's that it gives back.
        unsafe { (from as *mut u8).write_bytes(0, (end - from) as usize) };
        region.pages[((from - region.at) / PAGE) as usize..((end - region.at) / PAGE) as usize].fill(0);
        Ok(())
    })())
}

pub extern "win64" fn virtual_protect(at: u64, bytes: u64, protect: u32, before: *mut u32) -> u32 {
    crate::io::answer((|| {
        let right = right(protect)?;
        let from = at & !(PAGE - 1);
        let end = at.checked_add(bytes).ok_or(INVALID_PARAMETER)?.next_multiple_of(PAGE);
        let was = page(from).map_or(4, |(_, protect, _)| protect);
        set_right(from, (end - from) / PAGE, right)?;
        let mut regions = REGIONS.get();
        if let Some(r) = regions.iter_mut().find(|r| from >= r.at && end <= r.at + r.pages.len() as u64 * PAGE) {
            let (from, end) = ((from - r.at) / PAGE, (end - r.at) / PAGE);
            r.pages[from as usize..end as usize].fill(protect);
        }
        // SAFETY: the program's.
        unsafe { before.write(was) };
        Ok(())
    })())
}

/// The region a page is in, its protection and how many after it are alike.
fn page(at: u64) -> Option<(u64, u32, u64)> {
    if let Some(region) = REGIONS.get().iter().find(|r| (r.at..r.at + r.pages.len() as u64 * PAGE).contains(&at)) {
        let n = ((at - region.at) / PAGE) as usize;
        let alike = region.pages[n..].iter().take_while(|&&p| p == region.pages[n]).count();
        return Some((region.at, region.pages[n], alike as u64));
    }
    crate::load::page_at(at)
}

/// `VirtualQuery`: MEMORY_BASIC_INFORMATION.
pub extern "win64" fn virtual_query(at: u64, to: *mut [u64; 6], room: u64) -> u64 {
    let from = at & !(PAGE - 1);
    if room < 48 {
        set_error(24);
        return 0;
    }
    let (base, protect, pages, state, kind) = match page(from) {
        Some((base, 0, pages)) => (base, 0, pages, u64::from(RESERVE), 0x2_0000u64),
        Some((base, protect, pages)) => (base, protect, pages, u64::from(COMMIT), 0x2_0000),
        None => match crate::thread::stack_at(from) {
            Some((base, pages)) => (base, 4, pages, u64::from(COMMIT), 0x2_0000),
            None => (0, 1, 1, 0x1_0000, 0),
        },
    };
    // SAFETY: the program's.
    unsafe { to.write([from, base, protect.into(), pages * PAGE, state | u64::from(protect) << 32, kind]) };
    48
}

pub extern "win64" fn flush_code(_process: u64, _at: u64, _bytes: u64) -> u32 {
    // Pages are never written and run at once; going from one to the other
    // passes through the kernel, which is enough on this processor.
    1
}

/// `GlobalMemoryStatusEx`: what a program may have here.
pub extern "win64" fn status(to: *mut u64) -> u32 {
    const ALL: u64 = 32 << 20;
    let used: u64 = REGIONS.get().iter().map(|r| r.pages.len() as u64 * PAGE).sum();
    let free = ALL.saturating_sub(used);
    let load = (used * 100 / ALL).min(100);
    // SAFETY: the program's: 64 bytes, of which it filled in the first word.
    unsafe {
        to.write_unaligned(64 | load << 32);
        for (n, value) in [ALL, free, ALL, free, ALL, free, 0].into_iter().enumerate() {
            to.add(1 + n).write_unaligned(value);
        }
    }
    1
}

// Another process' memory is its own; a program may only ask for its own.

/// How many bytes from `at` are there, up to `count`.
fn there(at: u64, count: u64, to_write: bool) -> u64 {
    let mut done = 0;
    while done < count {
        let mut about = [0u64; 6];
        if virtual_query(at.wrapping_add(done), &raw mut about, 48) == 0 || about[4] as u32 != COMMIT {
            break;
        }
        // Not PAGE_NOACCESS and PAGE_GUARD; to write READWRITE and its like
        let protect = (about[4] >> 32) as u32;
        if protect & 0x101 != 0 || to_write && protect & 0xcc == 0 {
            break;
        }
        done = (about[0] + about[3]).saturating_sub(at);
    }
    done.min(count)
}
fn copied(process: u64, from: u64, to: u64, count: u64, asked: u64, to_write: bool, done: *mut u64) -> u32 {
    crate::raw::maybe(done, 0);
    if process != u64::MAX {
        set_error(crate::files::error::ACCESS_DENIED);
        return 0;
    }
    // ERROR_PARTIAL_COPY
    if there(asked, count, to_write) < count {
        set_error(299);
        return 0;
    }
    // SAFETY: the program's: one end is there, the other it gave as its own.
    unsafe { core::ptr::copy(from as *const u8, to as *mut u8, count as usize) };
    crate::raw::maybe(done, count);
    1
}
pub extern "win64" fn read_process(process: u64, from: u64, to: u64, count: u64, done: *mut u64) -> u32 {
    copied(process, from, to, count, from, false, done)
}
pub extern "win64" fn write_process(process: u64, to: u64, from: u64, count: u64, done: *mut u64) -> u32 {
    copied(process, from, to, count, to, true, done)
}
