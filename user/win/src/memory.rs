//! Memory for programs: heaps, and pages.

use core::alloc::Layout;

use alloc::{collections::{BTreeMap, BTreeSet}, vec::Vec};

use crate::raw::put;
use crate::{Word, either};
use crate::files::error::*;
use crate::global::Global;
use crate::thread::set_error;
use wolfos::sys;
use wolfos_winpe::pages::{self, Regions};

/// Before each block: how large it is.
const HEAD: usize = 16;

fn layout(bytes: usize) -> Option<Layout> {
    Layout::from_size_align(bytes.checked_add(HEAD)?, 16).ok()
}

const ZEROED: u32 = 8;
const IN_PLACE: u32 = 0x10;

pub fn take(bytes: usize, flags: u32) -> Word {
    let Some(layout) = layout(bytes) else { return 0 };
    // SAFETY: the layout is not empty; the head is inside it.
    unsafe {
        let at = if flags & ZEROED != 0 { alloc::alloc::alloc_zeroed(layout) } else { alloc::alloc::alloc(layout) };
        if at.is_null() {
            return 0;
        }
        at.cast::<Word>().write(bytes as Word);
        at.add(HEAD) as Word
    }
}

fn size(at: Word) -> usize {
    // SAFETY: `at` is one of `take`'s, says the program.
    unsafe { ((at as usize - HEAD) as *const Word).read() as usize }
}

pub fn give(at: Word) {
    if at != 0
        && let Some(layout) = layout(size(at))
    {
        // SAFETY: as it was taken.
        unsafe { alloc::alloc::dealloc((at as usize - HEAD) as *mut u8, layout) }
    }
}

/// All heaps are one; each only has a number of its own.
pub const HEAP: Word = 0x10_0000;

pub extern "win64" fn process_heap() -> Word {
    HEAP
}
pub extern "win64" fn heap_create(_options: u32, _first: Word, _most: Word) -> Word {
    // Blocks of a heap that is destroyed would have to go with it.
    let mut heaps = HEAPS.get();
    let number = HEAP + 16 * (heaps.len() as Word + 1);
    heaps.push(BTreeSet::new());
    number
}
/// The blocks of each heap but the first.
static HEAPS: Global<Vec<BTreeSet<Word>>> = Global::new(Vec::new());

fn with_heap(heap: Word, f: impl FnOnce(&mut BTreeSet<Word>)) {
    if let Some(n) = heap.checked_sub(HEAP + 16)
        && let Some(blocks) = HEAPS.get().get_mut(n as usize / 16)
    {
        f(blocks);
    }
}
pub extern "win64" fn heap_destroy(heap: Word) -> u32 {
    let mut blocks = BTreeSet::new();
    with_heap(heap, |all| blocks = core::mem::take(all));
    blocks.into_iter().for_each(give);
    1
}
pub extern "win64" fn heap_alloc(heap: Word, flags: u32, bytes: Word) -> Word {
    let at = take(bytes as usize, flags);
    if at != 0 {
        with_heap(heap, |blocks| { blocks.insert(at); });
    }
    at
}
pub extern "win64" fn heap_free(heap: Word, _flags: u32, at: Word) -> u32 {
    with_heap(heap, |blocks| { blocks.remove(&at); });
    give(at);
    1
}
pub extern "win64" fn heap_realloc(heap: Word, flags: u32, at: Word, bytes: Word) -> Word {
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
        with_heap(heap, |blocks| {
            if blocks.remove(&at) {
                blocks.insert(to);
            }
        });
        give(at);
    }
    to
}
pub extern "win64" fn heap_size(_heap: Word, _flags: u32, at: Word) -> Word {
    if at == 0 { Word::MAX } else { size(at) as Word }
}
pub extern "win64" fn heap_validate(_heap: Word, _flags: u32, _at: Word) -> u32 {
    1
}
pub extern "win64" fn heap_set_information(_heap: Word, _class: u32, _from: Word, _bytes: Word) -> u32 {
    // The kinds of heap a program may ask for are only faster ones.
    1
}

/// `LocalAlloc` and `GlobalAlloc`: the handle is the address.
pub extern "win64" fn local_alloc(flags: u32, bytes: Word) -> Word {
    let at = take(bytes as usize, if flags & 0x40 != 0 { ZEROED } else { 0 });
    if at == 0 {
        set_error(NOT_ENOUGH_MEMORY);
    }
    at
}
pub extern "win64" fn local_realloc(at: Word, bytes: Word, flags: u32) -> Word {
    heap_realloc(HEAP, if flags & 0x40 != 0 { ZEROED } else { 0 }, at, bytes)
}
pub extern "win64" fn local_free(at: Word) -> Word {
    give(at);
    0
}
pub extern "win64" fn local_lock(at: Word) -> Word {
    at
}
pub extern "win64" fn local_unlock(_at: Word) -> u32 {
    set_error(0);
    0
}
pub extern "win64" fn local_size(at: Word) -> Word {
    if at == 0 { 0 } else { size(at) as Word }
}

/// What programs set aside, and which pages of it are there (ADR-0574).
static REGIONS: Global<Regions> = Global::new(Regions::new());
/// Pages elsewhere, of images mostly, that a program gave another protection.
static CHANGED: Global<BTreeMap<Word, u32>> = Global::new(BTreeMap::new());

const PAGE: Word = 4096;
const COMMIT: u32 = 0x1000;
const RESERVE: u32 = 0x2000;
const DECOMMIT: u32 = 0x4000;
const RELEASE: u32 = 0x8000;
const RESET: u32 = 0x8_0000;
const UNDO_RESET: u32 = 0x100_0000;
const LARGE_PAGES: u32 = 0x2000_0000;

const NO_ACCESS: u32 = 1;
const GUARD: u32 = 0x100;
/// ERROR_INVALID_ADDRESS, ERROR_PRIVILEGE_NOT_HELD
const INVALID_ADDRESS: u32 = 487;
const NOT_HELD: u32 = 1314;

/// Where regions are put: the wide window. 32-bit programs reach only the low
/// one, whose addresses the SDK keeps.
#[cfg(target_pointer_width = "64")]
const WINDOW: [u64; 2] = [0x100_0000_0000, 0x180_0000_0000];
/// In the first half of it, at a place nobody can know before, the first is put.
#[cfg(target_pointer_width = "64")]
fn first_place() -> Result<u64, u32> {
    static FIRST: Global<u64> = Global::new(0);
    let mut first = FIRST.get();
    if *first == 0 {
        let mut chance = [0u8; 8];
        wolfos::random(&mut chance).map_err(|_| NOT_ENOUGH_MEMORY)?;
        *first = WINDOW[0] + u64::from_le_bytes(chance) % ((WINDOW[1] - WINDOW[0]) / 2 / pages::STEP) * pages::STEP;
    }
    Ok(*first)
}
/// `asked` of a region that is not the program's own: a large block, or an
/// image, whose pages `load` knows.
const OURS: u32 = u32::MAX;
fn is_ours(about: &pages::About) -> bool {
    about.asked == OURS
}
/// More pages than the kernel maps at once.
#[cfg(target_pointer_width = "64")]
fn large(count: u64) -> Option<*mut u8> {
    let bytes = count.checked_mul(pages::PAGE)?;
    let mut regions = REGIONS.get();
    let from = regions.room(first_place().ok()?, WINDOW[1], bytes).ok()?;
    give_pages(from, from + bytes, READ_WRITE).ok()?;
    regions.add(from, from + bytes, OURS);
    Some(from as *mut u8)
}
#[cfg(target_pointer_width = "64")]
fn no_large(at: *mut u8, count: u64) {
    let from = at as u64;
    if REGIONS.get().remove(from).is_ok() {
        take_pages(from, from + count * pages::PAGE);
    }
}
#[cfg(target_pointer_width = "64")]
pub fn begin() {
    wolfos::set_large(wolfos::Large { map: large, unmap: no_large });
}
/// The SDK keeps the one window there is.
#[cfg(target_pointer_width = "32")]
pub fn begin() {}
/// Pages where an image says that it has to be.
#[cfg(target_pointer_width = "64")]
pub fn at_place(at: u64, count: u64) -> Result<*mut u8, u64> {
    give_pages(at, at + count * pages::PAGE, READ_WRITE).map(|()| at as *mut u8).map_err(|_| 12)
}

const NONE: u64 = 0;
const READ_WRITE: u64 = 3;
const READ_RUN: u64 = 5;

/// Windows' protection as WolfOS's. No page is written and run at once: one
/// that is asked for both can be written until it is run (`turn`).
fn right(protect: u32) -> Result<u64, u32> {
    if protect & GUARD != 0 && protect & 0xff > NO_ACCESS {
        return right(protect & !GUARD).map(|_| NONE);
    }
    match protect & 0xff {
        NO_ACCESS => Ok(NONE),
        2 => Ok(1),
        4 | 8 | 0x40 | 0x80 => Ok(READ_WRITE),
        0x10 | 0x20 => Ok(READ_RUN),
        _ => Err(INVALID_PARAMETER),
    }
}

fn set_right(at: u64, end: u64, right: u64) -> Result<(), u32> {
    wolfos::check(wolfos::call(sys::MEM_PROTECT, at, (end - at) / pages::PAGE, right)).map(drop).map_err(|_| INVALID_ADDRESS)
}

/// Pages for addresses that are set aside: all of them or none.
fn give_pages(from: u64, end: u64, right: u64) -> Result<(), u32> {
    let mut at = from;
    while at < end {
        let count = ((end - at) / pages::PAGE).min(wolfos::AT_ONCE);
        if wolfos::call(sys::MEM_MAP, count, READ_WRITE, at) < 0 {
            take_pages(from, at);
            return Err(NOT_ENOUGH_MEMORY);
        }
        at += count * pages::PAGE;
    }
    if right == READ_WRITE { Ok(()) } else { set_right(from, end, right) }
}
fn take_pages(from: u64, end: u64) {
    if from < end {
        let _ = wolfos::call(sys::MEM_UNMAP, from, (end - from) / pages::PAGE, 0);
    }
}

/// Addresses for a new region.
#[cfg(target_pointer_width = "64")]
fn set_aside(regions: &Regions, at: u64, bytes: u64) -> Result<(u64, u64), u32> {
    if at == 0 {
        let at = regions.room(first_place()?, WINDOW[1], bytes)?;
        return pages::whole(at, bytes);
    }
    let (_, end) = pages::whole(at, bytes)?;
    let from = at & !(pages::STEP - 1);
    if from < WINDOW[0] || end > WINDOW[1] || !regions.is_free(from, end) {
        return Err(INVALID_ADDRESS);
    }
    Ok((from, end))
}
#[cfg(target_pointer_width = "32")]
fn set_aside(_regions: &Regions, at: u64, bytes: u64) -> Result<(u64, u64), u32> {
    let (_, end) = pages::whole(at, bytes)?;
    let from = at & !(pages::STEP - 1);
    let count = ((end - from) / pages::PAGE) as usize;
    let at = wolfos::reserve((at != 0).then_some(from as usize), count, (pages::STEP / pages::PAGE) as usize);
    let from = at.map_err(|_| if at_is_said(from) { INVALID_ADDRESS } else { NOT_ENOUGH_MEMORY })? as u64;
    Ok((from, from + count as u64 * pages::PAGE))
}
#[cfg(target_pointer_width = "32")]
fn at_is_said(at: u64) -> bool {
    at != 0
}
#[cfg(target_pointer_width = "64")]
fn let_go(_from: u64, _end: u64) {}
#[cfg(target_pointer_width = "32")]
fn let_go(from: u64, end: u64) {
    wolfos::release(from as *mut u8, ((end - from) / pages::PAGE) as usize);
}

/// `VirtualAlloc`: addresses set aside cost nothing until pages are asked for.
pub extern "win64" fn virtual_alloc(at: Word, bytes: Word, kind: u32, protect: u32) -> Word {
    let done = (|| {
        let (at, bytes) = (u64::from(at), u64::from(bytes));
        // MEM_WRITE_WATCH: nobody watches; programs do without.
        if bytes == 0 || kind & 0x20_0000 != 0 {
            return Err(INVALID_PARAMETER);
        }
        if kind & LARGE_PAGES != 0 {
            return Err(NOT_HELD);
        }
        let mut regions = REGIONS.get();
        if kind & (RESET | UNDO_RESET) != 0 {
            // What is in them may go, and need not.
            let (from, end) = pages::whole(at, bytes)?;
            return regions.parts(from, end).map(|_| at);
        }
        if kind & (COMMIT | RESERVE) == 0 {
            return Err(INVALID_PARAMETER);
        }
        let right = right(protect)?;
        if at != 0 && kind & RESERVE == 0 {
            let (from, end) = pages::whole(at, bytes)?;
            commit(&mut regions, from, end, protect, right)?;
            return Ok(from);
        }
        let (from, end) = set_aside(&regions, at, bytes)?;
        regions.add(from, end, protect);
        if kind & COMMIT != 0
            && let Err(why) = commit(&mut regions, from, end, protect, right)
        {
            let _ = regions.remove(from);
            let_go(from, end);
            return Err(why);
        }
        Ok(from)
    })();
    done.map_err(set_error).unwrap_or(0) as Word
}
/// Pages of a region are there from now on, zeroed those that were not.
fn commit(regions: &mut Regions, from: u64, end: u64, protect: u32, right: u64) -> Result<(), u32> {
    let parts = regions.parts(from, end)?;
    for (n, &(a, b, how)) in parts.iter().enumerate() {
        let done = if how == pages::RESERVED { give_pages(a, b, right) } else { set_right(a, b, right) };
        if let Err(why) = done {
            // Those that this call made go again.
            parts[..n].iter().filter(|p| p.2 == pages::RESERVED).for_each(|&(a, b, _)| take_pages(a, b));
            return Err(why);
        }
    }
    regions.set(from, end, protect)
}
pub extern "win64" fn virtual_alloc_ex(process: Word, at: Word, bytes: Word, kind: u32, protect: u32) -> Word {
    if process != Word::MAX {
        set_error(ACCESS_DENIED);
        return 0;
    }
    virtual_alloc(at, bytes, kind, protect)
}

/// `VirtualFree`: all of a region, or the pages of a part of it.
pub extern "win64" fn virtual_free(at: Word, bytes: Word, kind: u32) -> u32 {
    let mut regions = REGIONS.get();
    crate::io::answer((|| {
        let (at, bytes) = (u64::from(at), u64::from(bytes));
        match kind {
            RELEASE if bytes == 0 => {
                let (end, there) = regions.remove(at)?;
                there.into_iter().for_each(|(a, b)| take_pages(a, b));
                let_go(at, end);
                Ok(())
            }
            DECOMMIT => {
                let (from, mut end) = pages::whole(at, bytes)?;
                if bytes == 0 {
                    // The whole region, said by its first address.
                    let about = regions.about(at).filter(|about| about.base == at).ok_or(INVALID_ADDRESS)?;
                    end = about.end;
                    while let Some(next) = regions.about(end).filter(|next| next.base == at) {
                        end = next.end;
                    }
                }
                for (a, b, how) in regions.parts(from, end)? {
                    if how != pages::RESERVED {
                        take_pages(a, b);
                    }
                }
                regions.set(from, end, pages::RESERVED)
            }
            _ => Err(INVALID_PARAMETER),
        }
    })())
}
pub extern "win64" fn virtual_free_ex(process: Word, at: Word, bytes: Word, kind: u32) -> u32 {
    if process != Word::MAX {
        set_error(ACCESS_DENIED);
        return 0;
    }
    virtual_free(at, bytes, kind)
}

pub extern "win64" fn virtual_protect(at: Word, bytes: Word, protect: u32, before: *mut u32) -> u32 {
    crate::io::answer((|| {
        let right = right(protect)?;
        let (from, end) = pages::whole(at.into(), Word::max(bytes, 1).into())?;
        let was = page(from as Word).map_or(4, |(_, protect, _)| protect);
        let mut regions = REGIONS.get();
        if let Some(parts) = regions.parts(from, end).ok().filter(|_| regions.about(from).is_some_and(|about| !is_ours(&about))) {
            if parts.iter().any(|p| p.2 == pages::RESERVED) {
                return Err(INVALID_ADDRESS);
            }
            set_right(from, end, right)?;
            regions.set(from, end, protect)?;
        } else {
            set_right(from, end, right)?;
            let mut changed = CHANGED.get();
            changed.extend((from..end).step_by(PAGE as usize).map(|at| (at as Word, protect)));
        }
        crate::raw::maybe(before, was);
        Ok(())
    })())
}
/// Pages that are no more a program's: what it did with them is forgotten.
pub fn forget(at: Word, bytes: Word) {
    CHANGED.get().retain(|page, _| !(at..at + bytes).contains(page));
}

/// How a page is protected, if a program said so.
fn protection(at: Word) -> Option<u32> {
    let about = REGIONS.get().about(at.into()).filter(|about| !is_ours(about));
    about.map(|about| about.how).or_else(|| CHANGED.get().get(&(at & !(PAGE - 1))).copied())
}
/// A page that may be written and run, which no page is at once, is needed for
/// the other of the two: whether it was one, and is so now.
pub fn turn(at: Word, to_run: bool) -> bool {
    let page = u64::from(at & !(PAGE - 1));
    let is_both = protection(at).is_some_and(|p| matches!(p, 0x40 | 0x80));
    is_both && set_right(page, page + pages::PAGE, if to_run { READ_RUN } else { READ_WRITE }).is_ok()
}
/// A program came to a page it guards, which says so once: whether it was one.
pub fn is_guard(at: Word) -> bool {
    let Some(protect) = protection(at).filter(|p| p & GUARD != 0) else { return false };
    let mut before = 0;
    virtual_protect(at & !(PAGE - 1), PAGE, protect & !GUARD, &raw mut before) != 0
}

/// The region a page is in, its protection and how many after it are alike.
fn page(at: Word) -> Option<(Word, u32, Word)> {
    if let Some(about) = REGIONS.get().about(at.into()).filter(|about| !is_ours(about)) {
        return Some((about.base as Word, about.how, ((about.end - u64::from(at)) / pages::PAGE) as Word));
    }
    let (base, protect, count) = crate::load::page_at(at)?;
    let changed = CHANGED.get();
    // Only up to where the program changed something.
    match changed.range(at..).next() {
        Some((&first, &now)) if first == at => Some((base, now, 1)),
        Some((&first, _)) => Some((base, protect, count.min((first - at) / PAGE))),
        None => Some((base, protect, count)),
    }
}

/// MEMORY_BASIC_INFORMATION
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct About {
    from: Word,
    base: Word,
    was: Word,
    bytes: Word,
    state: u32,
    protect: u32,
    kind: Word,
}
as_large!(About: 28, 48);
/// `VirtualQuery`
pub extern "win64" fn virtual_query(at: Word, to: *mut About, room: Word) -> Word {
    const SIZE: Word = size_of::<About>() as Word;
    let from = at & !(PAGE - 1);
    if room < SIZE {
        set_error(24);
        return 0;
    }
    let (base, protect, pages, state, kind) = match page(from) {
        Some((base, 0, pages)) => (base, 0, pages, RESERVE, 0x2_0000),
        Some((base, protect, pages)) => (base, protect, pages, COMMIT, 0x2_0000),
        None => match crate::thread::stack_at(from) {
            Some((base, pages)) => (base, 4, pages, COMMIT, 0x2_0000),
            None => (0, NO_ACCESS, free_pages(from), 0x1_0000, 0),
        },
    };
    let was = REGIONS.get().about(from.into()).filter(|about| !is_ours(about)).map_or(protect, |about| about.asked).into();
    // SAFETY: the program's.
    unsafe { to.write(About { from, base, was, bytes: pages * PAGE, state, protect, kind }) };
    SIZE
}

/// How many pages from a free one on are free, as far as that is known.
#[cfg(target_pointer_width = "64")]
fn free_pages(at: Word) -> Word {
    if !(WINDOW[0]..WINDOW[1]).contains(&at) {
        return 1;
    }
    (REGIONS.get().free_until(at, WINDOW[1]) - at) / PAGE
}
#[cfg(target_pointer_width = "32")]
fn free_pages(_at: Word) -> Word {
    1
}
/// Where every program for Windows finds the time without asking for it:
/// KUSER_SHARED_DATA (ADR-0574). Here its page is the program's own, and is
/// brought up to date as often as its threads take turns.
const CLOCK: u64 = 0x7ffe_0000;
static HAS_CLOCK: Global<bool> = Global::new(false);

/// Make that page, with what it says of the machine.
pub fn new_clock() {
    if wolfos::call(sys::MEM_MAP, 1, READ_WRITE, CLOCK) < 0 {
        return;
    }
    let half = |at: u64, value: u32| put((CLOCK + at) as *mut u32, value);
    let [major, minor, build] = crate::kernel::VERSION;
    let machine = either(0x8664u32, 0x14c);
    // The multiplier of the oldest tick count: a tick is 1/64 of a second.
    half(4, 0x0fa0_0000);
    half(0x2c, machine | machine << 16);
    for (n, unit) in "C:\\Windows".encode_utf16().enumerate() {
        put((CLOCK + 0x30 + n as u64 * 2) as *mut u16, unit);
    }
    for (at, value) in [(0x260, build), (0x264, 1), (0x268, 1), (0x26c, major), (0x270, minor), (0x3c0, crate::process::processors())] {
        half(at, value);
    }
    // PF_COMPARE_EXCHANGE_DOUBLE, MMX, SSE, RDTSC, SSE2, NX, SSE3, CMPXCHG16B
    for feature in [2, 3, 6, 8, 10, 12, 13, 14] {
        put((CLOCK + 0x274 + feature) as *mut u8, 1);
    }
    *HAS_CLOCK.get() = true;
    set_clock();
}
/// The time now. Who reads it looks whether both upper halves are alike.
pub fn set_clock() {
    if !*HAS_CLOCK.get() {
        return;
    }
    let ticks = wolfos::ticks();
    for (at, time) in [(8, ticks * 100_000), (0x14, crate::time::file_time()), (0x320, ticks * 10 * 64 / 1000)] {
        let high = (time >> 32) as u32;
        for (part, value) in [(8, high), (0, time as u32), (4, high)] {
            put((CLOCK + at + part) as *mut u32, value);
        }
    }
}

/// `VirtualLock`: no page is ever put on the disk.
pub extern "win64" fn hold(_at: Word, _bytes: Word) -> u32 {
    1
}
pub extern "win64" fn flush_code(_process: Word, _at: Word, _bytes: Word) -> u32 {
    // Pages are never written and run at once; going from one to the other
    // passes through the kernel, which is enough on this processor.
    1
}

/// `GlobalMemoryStatusEx`: what a program may have here.
pub extern "win64" fn status(to: *mut u64) -> u32 {
    let (load, [all, free]) = shares();
    // SAFETY: the program's: 64 bytes, of which it filled in the first word.
    unsafe {
        to.write_unaligned(64 | load << 32);
        for (n, value) in [all, free, all, free, all, free, 0].into_iter().enumerate() {
            to.add(1 + n).write_unaligned(value);
        }
    }
    1
}
/// `GlobalMemoryStatus`: the same in words of the program's width.
pub extern "win64" fn old_status(to: *mut Word) {
    let (load, [all, free]) = shares();
    // SAFETY: the program's: how large it is and the share, 32 bits each, and
    // six words.
    unsafe {
        to.cast::<[u32; 2]>().write_unaligned([(8 + 6 * size_of::<Word>()) as u32, load as u32]);
        let to = to.cast::<u8>().add(8).cast::<Word>();
        for (n, value) in [all, free, all, free, all, free].into_iter().enumerate() {
            to.add(n).write_unaligned(value as Word);
        }
    }
}
/// How much of a program's memory is used, in hundredths, and how much there is
/// and is free.
fn shares() -> (u64, [u64; 2]) {
    let all = wolfos::most_memory();
    let used = REGIONS.get().used() * pages::PAGE;
    let free = all.saturating_sub(used);
    ((used * 100 / all.max(1)).min(100), [all, free])
}

// Another process' memory is its own; a program may only ask for its own.

/// How many bytes from `at` are there, up to `count`.
fn there(at: Word, count: Word, to_write: bool) -> Word {
    let mut done = 0;
    while done < count {
        let mut about = About::default();
        if virtual_query(at.wrapping_add(done), &raw mut about, size_of::<About>() as Word) == 0 || about.state != COMMIT {
            break;
        }
        // Not PAGE_NOACCESS and PAGE_GUARD; to write READWRITE and its like
        if about.protect & 0x101 != 0 || to_write && about.protect & 0xcc == 0 {
            break;
        }
        done = (about.from + about.bytes).saturating_sub(at);
    }
    done.min(count)
}
fn copied(process: Word, from: Word, to: Word, count: Word, asked: Word, to_write: bool, done: *mut Word) -> u32 {
    crate::raw::maybe(done, 0);
    if process != Word::MAX {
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
pub extern "win64" fn read_process(process: Word, from: Word, to: Word, count: Word, done: *mut Word) -> u32 {
    copied(process, from, to, count, from, false, done)
}
pub extern "win64" fn write_process(process: Word, to: Word, from: Word, count: Word, done: *mut Word) -> u32 {
    copied(process, from, to, count, to, true, done)
}
