//! Fibers (ADR-0573): stacks a thread goes from one to another of by itself.
//! What `FlsAlloc` keeps stays the thread's: no program of ours asked for more.

use alloc::{boxed::Box, vec::Vec};

use crate::Word;
use crate::files::error::{INVALID_PARAMETER, NOT_ENOUGH_MEMORY};
use crate::global::Global;
use crate::io::answer;
use crate::machine::{self, VECTORS, teb as at};
use crate::raw::{get, put};
use crate::thread::{self, set_error};
use crate::{either, fault, load};

/// Where a program itself reads which fiber runs (`GetCurrentFiber`).
const RUNS: usize = either(0x20, 0x10);
const PAGE: Word = 4096;

#[repr(C)]
#[derive(Clone, Copy)]
struct Fiber {
    /// What `GetFiberData` reads: the first word.
    parameter: Word,
    /// 0 once it has begun.
    start: Word,
    stack: (Word, Word),
    /// Where it goes on, and the TEB's first words then: handlers and stack.
    rsp: Word,
    teb: [Word; 3],
}

/// The fiber a thread goes to, for the moment there is no stack.
static NEXT: Global<Word> = Global::new(0);

static STACKS: Global<Vec<(Word, Word)>> = Global::new(Vec::new());
/// Where they are, and how many pages.
pub fn stacks() -> Vec<(Word, Word)> {
    STACKS.get().clone()
}

fn place(at: usize) -> *mut Word {
    thread::teb().wrapping_add(at).cast()
}
fn running() -> *mut Fiber {
    get(place(RUNS)) as *mut Fiber
}

/// `ConvertThreadToFiberEx`: the thread's own stack is a fiber from now on.
pub extern "win64" fn begin_ex(parameter: Word, _flags: u32) -> Word {
    if !running().is_null() {
        // ERROR_ALREADY_FIBER
        set_error(1280);
        return 0;
    }
    let fiber = Box::into_raw(Box::new(Fiber { parameter, start: 0, stack: (0, 0), rsp: 0, teb: [0; 3] }));
    put(place(RUNS), fiber as Word);
    fiber as Word
}
pub extern "win64" fn begin(parameter: Word) -> Word {
    begin_ex(parameter, 0)
}
pub extern "win64" fn is_one() -> u32 {
    (!running().is_null()).into()
}
/// `ConvertFiberToThread`
pub extern "win64" fn end() -> u32 {
    let fiber = running();
    if fiber.is_null() {
        // ERROR_ALREADY_THREAD
        return answer(Err(1281));
    }
    put(place(RUNS), 0);
    // SAFETY: made by `begin_ex` or `new_ex`; a stack it may have is the
    // thread's now.
    drop(unsafe { Box::from_raw(fiber) });
    1
}
pub extern "win64" fn new_ex(_first: Word, bytes: Word, _flags: u32, start: Word, parameter: Word) -> Word {
    let bytes = if bytes == 0 { load::stack(load::program()) } else { bytes };
    let pages = bytes.clamp(16 * PAGE, 4 << 20).div_ceil(PAGE);
    let Some((stack, pages)) = crate::thread::new_stack(pages) else {
        set_error(NOT_ENOUGH_MEMORY);
        return 0;
    };
    STACKS.get().push((stack, pages));
    Box::into_raw(Box::new(Fiber { parameter, start, stack: (stack, pages), rsp: 0, teb: [0; 3] })) as Word
}
pub extern "win64" fn new(bytes: Word, start: Word, parameter: Word) -> Word {
    new_ex(0, bytes, 0, start, parameter)
}
/// `DeleteFiber`: of the one that runs it is the end of its thread.
pub extern "win64" fn delete(fiber: Word) {
    let fiber = fiber as *mut Fiber;
    if fiber.is_null() {
        return;
    }
    if fiber == running() {
        crate::kernel::exit_thread(1);
    }
    // SAFETY: the program says that it is one.
    let gone = unsafe { Box::from_raw(fiber) };
    if gone.stack.1 != 0 {
        STACKS.get().retain(|stack| *stack != gone.stack);
        let _ = wolfos::unmap(gone.stack.0 as *mut u8, gone.stack.1.into());
    }
}
pub extern "win64" fn switch(to: Word) {
    let from = running();
    if from.is_null() || to == 0 || to == from as Word {
        return answer_nothing();
    }
    // SAFETY: the running fiber, which nobody else changes now.
    unsafe { (*from).teb = [0, at::STACK_TOP, at::STACK_END].map(|at| get(place(at))) };
    *NEXT.get() = to;
    // SAFETY: `rsp` stays where it is until the fiber is deleted.
    unsafe { machine::stop(&raw mut (*from).rsp, resume, 0) }
}
fn answer_nothing() {
    set_error(INVALID_PARAMETER);
}
extern "C" fn resume(_: usize) -> ! {
    #[repr(C, align(64))]
    struct Vectors([u8; VECTORS]);
    let to = *NEXT.get();
    let mut fiber = get(to as *const Fiber);
    put(place(RUNS), to);
    let state = if fiber.start != 0 {
        let top = fiber.stack.0 + fiber.stack.1 * PAGE;
        fault::first_frame(thread::teb());
        put(place(at::STACK_TOP), top);
        put(place(at::STACK_END), thread::stack_end(fiber.stack.0));
        machine::fresh(first as *const () as Word, (top - 8 & !15) - 8)
    } else {
        for (at, value) in [0, at::STACK_TOP, at::STACK_END].into_iter().zip(core::mem::take(&mut fiber.teb)) {
            put(place(at), value);
        }
        machine::fresh(machine::on as *const () as Word, fiber.rsp)
    };
    let mut vectors = Vectors([0; VECTORS]);
    // SAFETY: the state the fiber stopped in, or a fresh stack; vector
    // registers are nobody's across a call.
    unsafe {
        machine::keep(vectors.0.as_mut_ptr());
        machine::go(&state, vectors.0.as_ptr())
    }
}
extern "C" fn first() -> ! {
    let fiber = running();
    // SAFETY: the running fiber, just made.
    let (start, parameter) = unsafe { (core::mem::take(&mut (*fiber).start), (*fiber).parameter) };
    // SAFETY: the program said that this is a function of this kind.
    let start: extern "win64" fn(Word) = unsafe { core::mem::transmute(start) };
    start(parameter);
    crate::kernel::exit_thread(0);
    unreachable!()
}
