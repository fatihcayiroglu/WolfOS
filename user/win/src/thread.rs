//! Threads of a Windows program (ADR-0515). WolfOS gives a program one thread;
//! here it is shared out: a thread that waits gives way, and one that does not
//! is stopped by the clock (`TRAPS`, ADR-0514) while it runs its own code.
//!
//! A thread that waits for something asks again whenever something changed or a
//! tick passed (`wait`). That is simple, and nobody can miss being woken.

use alloc::{boxed::Box, vec, vec::Vec};

use crate::Word;
use crate::global::Global;
use crate::machine::{self, CLOCK, State, Trap, VECTORS, teb as at};
use crate::{WORD, console, fault, load, message, window};
use wolfos::sys;

/// Where a thread goes on.
enum Kept {
    /// In `stop`, at this stack.
    Stopped(Word),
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
    stack: (*mut u8, Word),
    pub exit: u32,
    /// How often it was told to stop.
    pub suspended: u32,
    start: (Word, Word),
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
const TEB_PAGES: Word = 2;
/// Images with thread-local storage of their own there can be.
pub const TLS_IMAGES: usize = 64;
const PAGE: Word = 4096;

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

fn teb_word(at: usize) -> *mut Word {
    teb().wrapping_add(at).cast()
}

pub fn set_error(code: u32) {
    // SAFETY: the running thread's TEB is mapped while it runs.
    unsafe { teb_word(at::ERROR).cast::<u32>().write(code) }
}

pub fn error() -> u32 {
    // SAFETY: as in `set_error`.
    unsafe { teb_word(at::ERROR).cast::<u32>().read() }
}

/// `TlsAlloc`'s slot `n` of the running thread.
pub fn slot(n: usize) -> *mut Word {
    teb_word(at::SLOTS + n * WORD)
}

/// Zero slot `n` of every thread.
pub fn clear_slot(n: usize) {
    for thread in THREADS.get().all.iter().filter(|t| t.now != Now::Ended) {
        // SAFETY: a thread's TEB is mapped until it has ended.
        unsafe { thread.teb.add(at::SLOTS + n * WORD).cast::<Word>().write(0) }
    }
}

fn new_teb(id: u32, stack: (Word, Word)) -> Option<*mut u8> {
    let teb = wolfos::map(TEB_PAGES.into(), true).ok()?;
    let tls = wolfos::map(1, true).ok()?;
    for (at, value) in [
        (at::STACK_TOP, stack.1),
        (at::STACK_END, stack.0),
        (at::SELF, teb as Word),
        (at::PROCESS, wolfos::pid() as Word),
        (at::THREAD, Word::from(id)),
        (at::TLS, tls as Word),
        (at::PEB, load::peb() as Word),
    ] {
        // SAFETY: inside the two pages just mapped.
        unsafe { teb.add(at).cast::<Word>().write(value) }
    }
    Some(teb)
}

/// Give thread-local storage number `index` to a thread, or to all.
pub fn give_storage(index: usize, tls: load::Storage, only: Option<u32>) -> bool {
    let teb: Vec<*mut u8> =
        THREADS.get().all.iter().filter(|t| t.now != Now::Ended && only.is_none_or(|id| t.id == id)).map(|t| t.teb).collect();
    teb.into_iter().all(|teb| {
        // SAFETY: the array is a page, which holds TLS_IMAGES and more.
        let place = unsafe { teb.add(at::TLS).cast::<*mut Word>().read().add(index) };
        let Some(block) = tls.block() else { return false };
        // SAFETY: as above.
        unsafe { place.write(block as Word) };
        true
    })
}

/// Make the running code the first thread, on a stack of `bytes`, which `main`
/// goes on on.
pub fn first(bytes: Word, main: extern "C" fn(usize) -> !) -> Option<core::convert::Infallible> {
    machine::begin();
    create(bytes, 0, 0)?;
    let top = {
        let mut threads = THREADS.get();
        threads.all[0].now = Now::Ready;
        threads.all[0].suspended = 0;
        threads.all[0].stack.0 as Word + threads.all[0].stack.1 * PAGE
    };
    machine::use_teb(teb()).ok()?;
    // SAFETY: a fresh stack, only this thread's.
    unsafe { machine::on_stack(top, main) }
}

/// A new thread that calls `start` with `parameter`; it waits to be let go.
pub fn create(bytes: Word, start: Word, parameter: Word) -> Option<u32> {
    reap();
    let pages = bytes.clamp(16 * PAGE, 4 << 20).div_ceil(PAGE);
    let stack = wolfos::map(pages.into(), true).ok()?;
    let mut threads = THREADS.get();
    // Windows' ids are multiples of 4, and never the process's.
    threads.last += 4;
    let id = wolfos::pid() as u32 * 0x1000 + threads.last;
    let teb = new_teb(id, (stack as Word, stack as Word + pages * PAGE))?;
    let top = stack as Word + pages * PAGE;
    fault::first_frame(teb);
    let state = machine::fresh(begin as *const () as Word, (top - 8 & !15) - 8);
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
    let run: extern "win64" fn(Word) -> u32 = unsafe { core::mem::transmute(start) };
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
            let _ = wolfos::unmap(t.stack.0, t.stack.1.into());
            // SAFETY: the array of storage is a page of its own.
            let tls = unsafe { t.teb.add(at::TLS).cast::<*mut u8>().read() };
            let _ = (wolfos::unmap(tls, 1), wolfos::unmap(t.teb, TEB_PAGES.into()));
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
            Kept::Stopped(rsp) => machine::fresh(machine::on as *const () as Word, *rsp),
            Kept::Anywhere(state) => **state,
        };
        (state, aligned(&mut thread.vectors), thread.teb)
    };
    let _ = machine::use_teb(teb);
    // SAFETY: what the thread left when it stopped.
    unsafe { machine::go(&state, vectors) }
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
                let looks = crate::process::looks().unwrap_or(100);
                let most = if crate::socket::any() || console::is_asked() { crate::process::SOON } else { 100 };
                drop(threads);
                // What it gave last: everything was looked at since (ADR-0567).
                static KNOWN: Global<u64> = Global::new(0);
                let known = *KNOWN.get();
                let now = wolfos::rest(sleep.min(looks).min(most), known);
                *KNOWN.get() = now;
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
        unsafe { machine::stop(save, resume, next) }
    }
}

/// Ask `test` until it has an answer, or until the tick `until`.
pub fn wait<R>(until: u64, mut test: impl FnMut() -> Option<R>) -> Option<R> {
    loop {
        crate::process::pump();
        console::hear();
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
pub extern "C" fn trapped(record: *const Trap) -> ! {
    // SAFETY: the kernel wrote it, and writes no other until this one is done.
    let trap = unsafe { *record };
    let vectors = machine::trapped_vectors();
    if trap.vector == CLOCK {
        clock(&trap.state, vectors);
    } else {
        let state = fault::raise(&trap, vectors);
        // SAFETY: the registers as they were, and where to handle the fault.
        unsafe { machine::go(&state, vectors) }
    }
}

/// The turn is over. A thread in this program's own code goes on: it may hold
/// what others need, and gives way by itself soon.
fn clock(state: &State, vectors: *mut u8) -> ! {
    if !load::own_code(state.rip as Word) {
        console::hear();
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
    unsafe { machine::go(state, vectors) }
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
pub fn stack_at(at: Word) -> Option<(Word, Word)> {
    let threads = THREADS.get();
    let stack = threads.all.iter().map(|t| (t.stack.0 as Word, t.stack.1));
    stack.filter(|(_, pages)| *pages != 0).find(|&(from, pages)| (from..from + pages * PAGE).contains(&at)).map(|(from, pages)| {
        (from, pages - (at - from) / PAGE)
    })
}
