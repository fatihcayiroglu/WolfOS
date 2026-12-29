//! Threads of a Windows program (ADR-0515). WolfOS gives a program one thread;
//! here it is shared out: a thread that waits gives way, and one that does not
//! is stopped by the clock (`TRAPS`, ADR-0514) while it runs its own code.
//!
//! A thread that waits for something asks again whenever something changed or a
//! tick passed (`wait`). That is simple, and nobody can miss being woken.

use alloc::{boxed::Box, vec, vec::Vec};
use core::arch::{global_asm, naked_asm};
use core::sync::atomic::{AtomicU64, Ordering};

use crate::global::Global;
use crate::{fault, load, message, window};
use wolfos::sys;

/// What `TRAP_RETURN` goes on with: R15 to R8, RBP, RDI, RSI, RDX, RCX, RBX,
/// RAX, RIP, RFLAGS, RSP.
#[repr(C, align(16))]
#[derive(Clone, Copy, Default)]
pub struct State {
    pub r: [u64; 15],
    pub rip: u64,
    pub flags: u64,
    pub rsp: u64,
}

/// What a trap leaves: the state, and why.
#[repr(C, align(16))]
#[derive(Clone, Copy, Default)]
pub struct Trap {
    pub state: State,
    pub vector: u64,
    pub error: u64,
    pub address: u64,
}

pub const CLOCK: u64 = 0x100;
const TRAP_STACK: usize = 32 * 1024;
/// The x87, SSE and AVX registers as XSAVE writes them.
const VECTORS: usize = 4096;

#[repr(C, align(4096))]
struct Traps {
    vectors: [u8; VECTORS],
    stack: [u8; TRAP_STACK],
    record: Trap,
}

static mut TRAPS: Traps = Traps { vectors: [0; VECTORS], stack: [0; TRAP_STACK], record: Trap { state: State { r: [0; 15], rip: 0, flags: 0, rsp: 0 }, vector: 0, error: 0, address: 0 } };

/// The registers XSAVE is asked for; 0 without it, when FXSAVE is used.
static SAVED: AtomicU64 = AtomicU64::new(0);

global_asm!(
    // The kernel comes here with RDI the record. Before anything else touches
    // them, the vector registers are kept.
    // The lowest bit of its address is a flag for the kernel.
    ".balign 16",
    ".global win_trap",
    "win_trap:",
    // The stack is as after a call.
    "    sub rsp, 8",
    "    mov rbx, rdi",
    "    lea rdi, [rip + {traps}]",
    "    call win_keep",
    "    mov rdi, rbx",
    "    call {trapped}",
    "    ud2",
    // RDI: where to; 64-byte aligned.
    ".global win_keep",
    "win_keep:",
    "    mov rax, [rip + {saved}]",
    "    test rax, rax",
    "    jz 2f",
    "    mov rdx, rax",
    "    shr rdx, 32",
    "    xsave64 [rdi]",
    "    ret",
    "2:  fxsave64 [rdi]",
    "    ret",
    // RDI: a state to go on with; RSI: its vector registers.
    ".global win_go",
    "win_go:",
    "    mov rax, [rip + {saved}]",
    "    test rax, rax",
    "    jz 2f",
    "    mov rdx, rax",
    "    shr rdx, 32",
    "    xrstor64 [rsi]",
    "    jmp 3f",
    "2:  fxrstor64 [rsi]",
    "3:  mov eax, 39",
    "    int 0x80",
    "    ud2",
    traps = sym TRAPS,
    trapped = sym trapped,
    saved = sym SAVED,
);

unsafe extern "C" {
    fn win_trap() -> !;
    pub fn win_keep(to: *mut u8);
    pub fn win_go(state: *const State, vectors: *const u8) -> !;
}

/// Stop here, keeping in `save` where to go on, which `on` does.
#[unsafe(naked)]
unsafe extern "C" fn stop(save: *mut u64, then: extern "C" fn(usize) -> !, next: usize) {
    naked_asm!(
        "push rbx", "push rbp", "push r12", "push r13", "push r14", "push r15",
        "sub rsp, 8", "stmxcsr [rsp]", "fnstcw [rsp + 4]",
        "mov [rdi], rsp",
        "mov rdi, rdx",
        "sub rsp, 8",
        "jmp rsi",
    )
}

/// Go on where `stop` left off, with RSP as it said.
#[unsafe(naked)]
unsafe extern "C" fn on() {
    naked_asm!(
        "ldmxcsr [rsp]", "fldcw [rsp + 4]", "add rsp, 8",
        "pop r15", "pop r14", "pop r13", "pop r12", "pop rbp", "pop rbx",
        "ret",
    )
}

/// Where a thread goes on.
enum Kept {
    /// In `stop`, at this stack.
    Stopped(u64),
    /// Anywhere, with these registers.
    Anywhere(Box<State>),
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Now {
    Ready,
    /// Asks again when something changed, or at this tick.
    Waits(u64),
    Ended,
}

pub struct Thread {
    pub id: u32,
    now: Now,
    kept: Kept,
    vectors: Vec<u8>,
    teb: *mut u8,
    stack: (*mut u8, u64),
    pub exit: u32,
    /// How often it was told to stop.
    pub suspended: u32,
    start: (u64, u64),
}

struct Threads {
    all: Vec<Box<Thread>>,
    /// One of our own: the program does not live on for it.
    serves: Option<u32>,
    current: usize,
    last: u32,
}

static THREADS: Global<Threads> = Global::new(Threads { all: Vec::new(), serves: None, current: 0, last: 0 });

pub const FOREVER: u64 = u64::MAX;
/// The TEB: two pages, with room for the 64 slots of `TlsAlloc`.
const TEB_PAGES: u64 = 2;
pub const TEB_ERROR: usize = 0x68;
pub const TEB_SLOTS: usize = 0x1480;
const TEB_TLS: usize = 0x58;
/// Images with thread-local storage of their own there can be.
pub const TLS_IMAGES: usize = 64;
const PAGE: u64 = 4096;

fn aligned(vectors: &mut Vec<u8>) -> *mut u8 {
    let at = vectors.as_mut_ptr();
    at.wrapping_add(at.align_offset(64))
}

fn vectors() -> Vec<u8> {
    let mut room = vec![0u8; VECTORS + 64];
    let at = aligned(&mut room);
    // SAFETY: in the room just made. The control words Windows starts a
    // thread with, and in XSAVE's header that both are there.
    unsafe {
        at.cast::<u16>().write(0x27f);
        at.add(24).cast::<u32>().write(0x1f80);
        at.add(512).cast::<u64>().write(3);
    }
    room
}

/// The TEB of the running thread.
pub fn teb() -> *mut u8 {
    let threads = THREADS.get();
    threads.all[threads.current].teb
}

pub fn id() -> u32 {
    let threads = THREADS.get();
    threads.all[threads.current].id
}

fn teb_word(at: usize) -> *mut u64 {
    teb().wrapping_add(at).cast()
}

pub fn set_error(code: u32) {
    // SAFETY: the running thread's TEB is mapped while it runs.
    unsafe { teb_word(TEB_ERROR).cast::<u32>().write(code) }
}

pub fn error() -> u32 {
    // SAFETY: as in `set_error`.
    unsafe { teb_word(TEB_ERROR).cast::<u32>().read() }
}

/// `TlsAlloc`'s slot `n` of the running thread.
pub fn slot(n: usize) -> *mut u64 {
    teb_word(TEB_SLOTS + n * 8)
}

/// Zero slot `n` of every thread.
pub fn clear_slot(n: usize) {
    for thread in THREADS.get().all.iter().filter(|t| t.now != Now::Ended) {
        // SAFETY: a thread's TEB is mapped until it has ended.
        unsafe { thread.teb.add(TEB_SLOTS + n * 8).cast::<u64>().write(0) }
    }
}

fn new_teb(id: u32, stack: (u64, u64)) -> Option<*mut u8> {
    let teb = wolfos::map(TEB_PAGES, true).ok()?;
    let tls = wolfos::map(1, true).ok()?;
    for (at, value) in [
        (0x08, stack.1),
        (0x10, stack.0),
        (0x30, teb as u64),
        (0x40, wolfos::pid()),
        (0x48, u64::from(id)),
        (TEB_TLS, tls as u64),
        (0x60, load::peb() as u64),
    ] {
        // SAFETY: inside the two pages just mapped.
        unsafe { teb.add(at).cast::<u64>().write(value) }
    }
    Some(teb)
}

/// Give thread-local storage number `index` to a thread, or to all.
pub fn give_storage(index: usize, tls: load::Storage, only: Option<u32>) -> bool {
    let teb: Vec<*mut u8> =
        THREADS.get().all.iter().filter(|t| t.now != Now::Ended && only.is_none_or(|id| t.id == id)).map(|t| t.teb).collect();
    teb.into_iter().all(|teb| {
        // SAFETY: the array is a page, which holds TLS_IMAGES and more.
        let place = unsafe { teb.add(TEB_TLS).cast::<*mut u64>().read().add(index) };
        let Some(block) = tls.block() else { return false };
        // SAFETY: as above.
        unsafe { place.write(block as u64) };
        true
    })
}

/// Make the running code the first thread, on a stack of `bytes`, which `main`
/// goes on on.
pub fn first(bytes: u64, main: extern "C" fn(usize) -> !) -> Option<core::convert::Infallible> {
    // SAFETY: CPUID; XGETBV only where the first says that it is there.
    let mask = unsafe {
        let leaf = core::arch::x86_64::__cpuid(1);
        if leaf.ecx & 1 << 27 != 0 && core::arch::x86_64::__cpuid_count(13, 0).ebx as usize <= VECTORS {
            let (low, high): (u32, u32);
            core::arch::asm!("xgetbv", in("ecx") 0, out("eax") low, out("edx") high, options(nomem, nostack));
            u64::from(low) | u64::from(high) << 32
        } else {
            0
        }
    };
    SAVED.store(mask, Ordering::Relaxed);
    create(bytes, 0, 0)?;
    let top = {
        let mut threads = THREADS.get();
        threads.all[0].now = Now::Ready;
        threads.all[0].suspended = 0;
        threads.all[0].stack.0 as u64 + threads.all[0].stack.1 * PAGE
    };
    use_teb(teb()).ok()?;
    // SAFETY: a fresh stack; `main` never returns to it.
    unsafe {
        core::arch::asm!("mov rsp, {top}", "sub rsp, 8", "xor ebp, ebp", "xor edi, edi", "jmp {main}",
            top = in(reg) top, main = in(reg) main, options(noreturn))
    }
}

/// The traps, with GS at a thread's TEB.
fn use_teb(teb: *mut u8) -> Result<u64, u64> {
    let record = (&raw const TRAPS).wrapping_byte_add(core::mem::offset_of!(Traps, record)) as u64;
    wolfos::check(wolfos::call(sys::TRAPS, win_trap as *const () as u64 | 1, record, teb as u64))
}

/// A new thread that calls `start` with `parameter`; it waits to be let go.
pub fn create(bytes: u64, start: u64, parameter: u64) -> Option<u32> {
    reap();
    let pages = bytes.clamp(16 * PAGE, 4 << 20).div_ceil(PAGE);
    let stack = wolfos::map(pages, true).ok()?;
    let mut threads = THREADS.get();
    // Windows' ids are multiples of 4, and never the process's.
    threads.last += 4;
    let id = wolfos::pid() as u32 * 0x1000 + threads.last;
    let teb = new_teb(id, (stack as u64, stack as u64 + pages * PAGE))?;
    let mut state = State { rip: begin as *const () as u64, flags: 0x202, rsp: stack as u64 + pages * PAGE - 8, ..State::default() };
    state.rsp &= !15;
    state.rsp -= 8;
    threads.all.push(Box::new(Thread {
        id,
        now: Now::Ready,
        kept: Kept::Anywhere(Box::new(state)),
        vectors: vectors(),
        teb,
        stack: (stack, pages),
        exit: 259,
        suspended: 1,
        start: (start, parameter),
    }));
    Some(id)
}

/// Where a new thread begins.
extern "C" fn begin() -> ! {
    let (start, parameter) = {
        let threads = THREADS.get();
        threads.all[threads.current].start
    };
    load::tell_thread(true);
    // SAFETY: the program said that this is a function of this kind.
    let run: extern "win64" fn(u64) -> u32 = unsafe { core::mem::transmute(start) };
    let code = run(parameter);
    crate::kernel::fls_over();
    end(code)
}

/// `f` of the thread with this id, if there is one: also one that has ended,
/// until its last handle is closed.
pub fn with<R>(id: u32, f: impl FnOnce(&mut Thread) -> R) -> Option<R> {
    THREADS.get().all.iter_mut().find(|t| t.id == id).map(|t| f(t))
}

pub fn ended(id: u32) -> bool {
    with(id, |t| t.now == Now::Ended).unwrap_or(true)
}

pub fn exit_code(id: u32) -> u32 {
    with(id, |t| t.exit).unwrap_or(0)
}

/// This one is ours: let it go, and end with the program's last one.
pub fn serves(id: u32) {
    THREADS.get().serves = Some(id);
    with(id, |t| t.suspended = 0);
}

/// Has the program such a thread?
pub fn exists(id: u32) -> bool {
    THREADS.get().all.iter().any(|t| t.id == id)
}

/// Is this the one that `serves`?
pub fn is_ours() -> bool {
    let id = id();
    THREADS.get().serves == Some(id)
}

/// End the running thread, and with the last one the program.
pub fn end(code: u32) -> ! {
    window::thread_ended(id());
    message::thread_ended(id());
    load::tell_thread(false);
    crate::sync::thread_ended(id());
    let left = {
        let mut threads = THREADS.get();
        let current = threads.current;
        threads.all[current].exit = code;
        threads.all[current].now = Now::Ended;
        threads.all.iter().any(|t| t.now != Now::Ended && Some(t.id) != threads.serves)
    };
    if !left {
        crate::process::exit(code);
    }
    changed();
    loop {
        give_way(Now::Ended);
    }
}

/// End another thread where it is.
pub fn terminate(id: u32, code: u32) -> bool {
    if id == self::id() {
        end(code);
    }
    let done = with(id, |t| {
        t.exit = code;
        t.now = Now::Ended;
    });
    window::thread_ended(id);
    message::thread_ended(id);
    crate::sync::thread_ended(id);
    changed();
    done.is_some()
}

/// Free the stacks of threads that have ended and that nobody asks about.
fn reap() {
    let mut threads = THREADS.get();
    let current = threads.all.get(threads.current).map(|t| t.id);
    let mut at = 0;
    while at < threads.all.len() {
        let t = &mut threads.all[at];
        if t.now == Now::Ended && Some(t.id) != current && t.stack.1 != 0 {
            let _ = wolfos::unmap(t.stack.0, t.stack.1);
            // SAFETY: the array of storage is a page of its own.
            let tls = unsafe { t.teb.add(TEB_TLS).cast::<*mut u8>().read() };
            let _ = (wolfos::unmap(tls, 1), wolfos::unmap(t.teb, TEB_PAGES));
            t.stack.1 = 0;
        }
        at += 1;
    }
    threads.current = threads.all.iter().position(|t| Some(t.id) == current).unwrap_or(0);
}

/// The last handle of a thread is closed: an ended one is forgotten.
pub fn forget(id: u32) {
    reap();
    let mut threads = THREADS.get();
    let current = threads.all[threads.current].id;
    threads.all.retain(|t| t.id != id || t.now != Now::Ended || t.id == current);
    threads.current = threads.all.iter().position(|t| t.id == current).unwrap_or(0);
}

/// Something changed that a thread may wait for: all that wait ask again.
pub fn changed() {
    for thread in THREADS.get().all.iter_mut() {
        if matches!(thread.now, Now::Waits(_)) {
            thread.now = Now::Ready;
        }
    }
}

/// The next thread that can run after the running one, which may be the same.
fn next(threads: &Threads) -> Option<usize> {
    let count = threads.all.len();
    (1..=count).map(|n| (threads.current + n) % count).find(|&n| threads.all[n].now == Now::Ready && threads.all[n].suspended == 0)
}

/// Go on with thread `n`. It is never the caller's stack that goes on here.
extern "C" fn resume(n: usize) -> ! {
    let (state, vectors, teb) = {
        let mut threads = THREADS.get();
        threads.current = n;
        let thread = &mut threads.all[n];
        let state = match &thread.kept {
            Kept::Stopped(rsp) => State { rip: on as *const () as u64, flags: 0x202, rsp: *rsp, ..State::default() },
            Kept::Anywhere(state) => **state,
        };
        (state, aligned(&mut thread.vectors), thread.teb)
    };
    let _ = use_teb(teb);
    // SAFETY: what the thread left when it stopped.
    unsafe { win_go(&state, vectors) }
}

/// Let others run; back when this thread can go on.
fn give_way(now: Now) {
    let next = {
        let mut threads = THREADS.get();
        let current = threads.current;
        threads.all[current].now = now;
        loop {
            if let Some(next) = next(&threads) {
                break next;
            }
            // Nobody can run: sleep until the first asks again, or something
            // outside may have happened.
            let ticks = wolfos::ticks();
            let first = threads.all.iter().filter_map(|t| match t.now {
                Now::Waits(at) => Some(at),
                _ => None,
            });
            let sleep = first.min().unwrap_or(FOREVER).saturating_sub(ticks);
            if sleep != 0 {
                let outside = crate::process::outside() || crate::socket::any();
                drop(threads);
                wolfos::sleep(if outside { 1 } else { sleep.min(100) });
                threads = THREADS.get();
            }
            for thread in threads.all.iter_mut() {
                if matches!(thread.now, Now::Waits(_)) {
                    thread.now = Now::Ready;
                }
            }
        }
    };
    let (save, same) = {
        let mut threads = THREADS.get();
        let current = threads.current;
        threads.all[current].kept = Kept::Stopped(0);
        let Kept::Stopped(rsp) = &mut threads.all[current].kept else { unreachable!() };
        (&raw mut *rsp, next == current)
    };
    if !same {
        // SAFETY: `save` is in the thread's box, which stays while it is there.
        unsafe { stop(save, resume, next) }
    }
}

/// Ask `test` until it has an answer, or until the tick `until`.
pub fn wait<R>(until: u64, mut test: impl FnMut() -> Option<R>) -> Option<R> {
    loop {
        crate::process::pump();
        if let Some(answer) = test() {
            return Some(answer);
        }
        if wolfos::ticks() >= until {
            return None;
        }
        give_way(Now::Waits(until));
    }
}

/// Ask the person for `kind` of `wolfos::ask` and give them so long, while the
/// other threads go on. Whether they allow it.
pub fn answer(kind: u64, milliseconds: u32) -> bool {
    const NONE_YET: u64 = 11;
    let answered = || match wolfos::ask::now(kind, "") {
        Err(NONE_YET) => None,
        answer => Some(answer.is_ok()),
    };
    wait(after(milliseconds), answered).unwrap_or(false)
}

/// The rest of this thread's turn goes to the others.
pub fn give_turn() {
    if THREADS.get().all.len() > 1 {
        give_way(Now::Ready);
    } else {
        wolfos::call(sys::YIELD, 0, 0, 0);
    }
}

/// `milliseconds` as Windows says them: the tick it is over.
pub fn after(milliseconds: u32) -> u64 {
    match milliseconds {
        u32::MAX => FOREVER,
        0 => 0,
        some => wolfos::ticks() + u64::from(some).div_ceil(10) + 1,
    }
}

/// A fault or the clock, with every register kept.
extern "C" fn trapped(record: *const Trap) -> ! {
    // SAFETY: the kernel wrote it, and writes no other until this one is done.
    let trap = unsafe { *record };
    let vectors = (&raw mut TRAPS).cast::<u8>();
    if trap.vector == CLOCK {
        clock(&trap.state, vectors);
    } else {
        let state = fault::raise(&trap, vectors);
        // SAFETY: the registers as they were, and where to handle the fault.
        unsafe { win_go(&state, vectors) }
    }
}

/// The turn is over. A thread in this program's own code goes on: it may hold
/// what others need, and gives way by itself soon.
fn clock(state: &State, vectors: *mut u8) -> ! {
    if !load::own_code(state.rip) {
        let next = {
            let mut threads = THREADS.get();
            for thread in threads.all.iter_mut() {
                if matches!(thread.now, Now::Waits(_)) {
                    thread.now = Now::Ready;
                }
            }
            let current = threads.current;
            next(&threads).filter(|&next| next != current).inspect(|_| {
                let thread = &mut threads.all[current];
                match &mut thread.kept {
                    Kept::Anywhere(kept) => **kept = *state,
                    kept => *kept = Kept::Anywhere(Box::new(*state)),
                }
                // SAFETY: both are VECTORS long and apart.
                unsafe { aligned(&mut thread.vectors).copy_from_nonoverlapping(vectors, VECTORS) }
            })
        };
        if let Some(next) = next {
            resume(next);
        }
    }
    // SAFETY: as it was.
    unsafe { win_go(state, vectors) }
}

/// Every other thread stops for good: the program ends.
pub fn alone() {
    let mut threads = THREADS.get();
    let current = threads.current;
    for (n, thread) in threads.all.iter_mut().enumerate() {
        if n != current {
            thread.now = Now::Ended;
        }
    }
}

/// The stack an address is in, and how many of its pages come from there.
pub fn stack_at(at: u64) -> Option<(u64, u64)> {
    let threads = THREADS.get();
    let stack = threads.all.iter().map(|t| (t.stack.0 as u64, t.stack.1));
    stack.filter(|(_, pages)| *pages != 0).find(|&(from, pages)| (from..from + pages * PAGE).contains(&at)).map(|(from, pages)| {
        (from, pages - (at - from) / PAGE)
    })
}
