//! What a program needs that runs in the processor's 32-bit mode (ADR-0545):
//! its start, system calls, and memory from the low window, which is all it can
//! reach. The 64-bit program that loaded it (user/apps/win32.rs) has given its
//! code and its first stack a place there.

use core::arch::global_asm;
use core::cell::UnsafeCell;

use crate::sys;

/// The window (ADR-0541), in pages.
const LOW: usize = 0x40_0000 / PAGE;
const PAGES: usize = 0x2000_0000 / PAGE;
const PAGE: usize = 4096;

/// Ring 3's two kinds of code, as the kernel has them.
pub const LONG_CODE: u16 = 0x33;
pub const SHORT_CODE: u16 = 0x3b;

global_asm!(
    // The kernel takes calls in 64-bit registers: over to such code, and back.
    // wolfos_call(number, words) -> EDX:EAX
    ".text",
    ".global wolfos_call",
    "wolfos_call:",
    "    push edi",
    "    push esi",
    "    mov eax, [esp + 12]",
    "    mov ecx, [esp + 16]",
    "    push {long}",
    // Where it would return to is what follows, and there it goes.
    "    call 2f",
    ".code64",
    // What was above 32 bits is not said to be anything.
    "    mov esp, esp",
    "    mov ecx, ecx",
    "    mov eax, eax",
    "    mov rdi, [rcx]",
    "    mov rsi, [rcx + 8]",
    "    mov rdx, [rcx + 16]",
    "    int 0x80",
    "    mov rdx, rax",
    "    shr rdx, 32",
    "    mov eax, eax",
    "    push {short}",
    "    lea rcx, [rip + 4f]",
    "    push rcx",
    "    retfq",
    ".code32",
    "4:  pop esi",
    "    pop edi",
    "    ret",
    "2:  retf",
    long = const LONG_CODE,
    short = const SHORT_CODE,
);

unsafe extern "C" {
    fn wolfos_call(number: u32, words: *const [u64; 3]) -> i64;
}

/// A system call: the result, or a negative errno.
pub fn call(number: u64, a: u64, b: u64, c: u64) -> i64 {
    // SAFETY: as in 64-bit code: the gate keeps every register but the ones a
    // C function may change, and the kernel touches only what the words name.
    unsafe { wolfos_call(number as u32, &[a, b, c]) }
}

/// Which pages of the window are taken.
struct Window(UnsafeCell<[u32; PAGES / 32]>);
// SAFETY: only one thread of a program runs, and it is not stopped in here
// (`user/win/src/thread.rs` lets only the program's own code be stopped).
unsafe impl Sync for Window {}
static WINDOW: Window = Window(UnsafeCell::new([0; PAGES / 32]));

impl Window {
    fn has(&self, page: usize) -> bool {
        // SAFETY: see above; the words are whole values.
        unsafe { (*self.0.get())[page / 32] & 1 << (page % 32) != 0 }
    }
    fn set(&self, pages: core::ops::Range<usize>, taken: bool) {
        for page in pages {
            // SAFETY: as in `has`.
            let word = unsafe { &mut (&mut *self.0.get())[page / 32] };
            *word = *word & !(1 << (page % 32)) | u32::from(taken) << (page % 32);
        }
    }
    /// The highest free pages, with a free one on each side, so that who runs
    /// over an end is stopped. Programs that must be low have room there.
    fn room(&self, count: usize) -> Option<usize> {
        let mut free = 0;
        for page in (0..PAGES).rev() {
            free = if self.has(page) { 0 } else { free + 1 };
            if free == count + 2 {
                return Some(page + 1);
            }
        }
        None
    }
    /// The same at a multiple of `step`, for what has to begin there.
    fn room_at_step(&self, count: usize, step: usize) -> Option<usize> {
        let mut first = (LOW + PAGES).checked_sub(count + 1)? / step * step;
        while first > LOW {
            let from = first - LOW;
            // The highest that is in the way says where to look next.
            match (from - 1..from + count + 1).find(|&page| self.has(page)) {
                None => return Some(from),
                Some(taken) => first = (LOW + taken).checked_sub(count + 1)? / step * step,
            }
        }
        None
    }
}

fn place(at: *const u8) -> Option<usize> {
    (at as usize / PAGE).checked_sub(LOW).filter(|page| *page < PAGES)
}

/// Tell of what is in the window already.
pub fn taken(from: usize, to: usize) {
    WINDOW.set(from / PAGE - LOW..to.div_ceil(PAGE) - LOW, true);
}

const NO_MEMORY: u64 = 12;
const INVALID: u64 = 22;

pub fn map(pages: u64, writable: bool) -> Result<*mut u8, u64> {
    let at = WINDOW.room(usize::try_from(pages).map_err(|_| INVALID)?).ok_or(NO_MEMORY)?;
    map_at(((LOW + at) * PAGE) as *mut u8, pages, writable)
}
/// Pages at a place of the program's choice, which has to be free.
pub fn map_at(at: *mut u8, pages: u64, writable: bool) -> Result<*mut u8, u64> {
    let first = place(at).ok_or(INVALID)?;
    let end = usize::try_from(pages).ok().and_then(|pages| first.checked_add(pages)).filter(|end| *end <= PAGES).ok_or(INVALID)?;
    // In parts: all of them or none.
    for done in (0..pages).step_by(crate::AT_ONCE as usize) {
        let (from, count) = (at as u64 + done * PAGE as u64, (pages - done).min(crate::AT_ONCE));
        if let Err(errno) = crate::check(call(sys::MEM_MAP, count, if writable { 3 } else { 1 }, from)) {
            if done != 0 {
                let _ = call(sys::MEM_UNMAP, at as u64, done, 0);
            }
            return Err(errno);
        }
    }
    WINDOW.set(first..end, true);
    Ok(at)
}
/// Set addresses aside, with no pages yet: at `at`, or at a multiple of `step`
/// pages. `map_at` is for some of them, then; `release` for all.
pub fn reserve(at: Option<usize>, pages: usize, step: usize) -> Result<*mut u8, u64> {
    let first = match at {
        Some(at) => {
            let first = place(at as *const u8).ok_or(INVALID)?;
            let end = first.checked_add(pages).filter(|end| *end <= PAGES).ok_or(NO_MEMORY)?;
            Some(first).filter(|_| !(first..end).any(|page| WINDOW.has(page)))
        }
        None => WINDOW.room_at_step(pages, step),
    };
    let first = first.ok_or(NO_MEMORY)?;
    WINDOW.set(first..first + pages, true);
    Ok(((LOW + first) * PAGE) as *mut u8)
}
/// Addresses that have no pages any more are free again.
pub fn release(at: *mut u8, pages: usize) {
    if let Some(first) = place(at) {
        WINDOW.set(first..first + pages, false);
    }
}
pub fn unmap(at: *mut u8, pages: u64) -> Result<(), u64> {
    crate::check(call(sys::MEM_UNMAP, at as u64, pages, 0))?;
    if let Some(first) = place(at) {
        WINDOW.set(first..first + pages as usize, false);
    }
    Ok(())
}
/// The pages of a region others share, whose count the program knows.
pub fn attach(region: u64, pages: u64, writable: bool) -> Result<*mut u8, u64> {
    let first = WINDOW.room(usize::try_from(pages).map_err(|_| INVALID)?).ok_or(NO_MEMORY)?;
    let at = ((LOW + first) * PAGE) as *mut u8;
    crate::check(call(sys::SHM_ATTACH, region, if writable { 3 } else { 1 }, at as u64))?;
    WINDOW.set(first..first + pages as usize, true);
    Ok(at)
}
pub fn detach(at: *mut u8, pages: u64) -> Result<(), u64> {
    crate::check(call(sys::SHM_DETACH, at as u64, 0, 0))?;
    if let Some(first) = place(at) {
        WINDOW.set(first..first + pages as usize, false);
    }
    Ok(())
}

/// `_start` for a program whose main is `fn(Args) -> i32`: build.rs puts it,
/// where its tables are and how large it is first in the file.
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        /// The loader calls this on the first stack with the count of words,
        /// where they are, and what of the window is taken.
        #[unsafe(no_mangle)]
        extern "C" fn wolfos_short_start(count: usize, words: *const *const u8, taken: *const [usize; 2], ranges: usize) -> ! {
            for n in 0..ranges {
                // SAFETY: the loader's list has so many.
                let [from, to] = unsafe { taken.add(n).read() };
                $crate::taken(from, to);
            }
            $crate::start(count, words, $main)
        }
        #[panic_handler]
        fn panic(info: &core::panic::PanicInfo) -> ! {
            $crate::println!("panic: {}", info.message());
            $crate::exit(101)
        }
    };
}
