//! Calls that a thread gets while it waits and lets them in (ADR-0573):
//! `QueueUserAPC`, and what `ReadFileEx` and `WriteFileEx` have done.

use alloc::{collections::VecDeque, vec::Vec};

use crate::Word;
use crate::files::error::{INVALID_HANDLE, IO_PENDING};
use crate::global::Global;
use crate::io;
use crate::object::{self, Kind, Overlapped, PENDING};
use crate::raw::get;
use crate::thread;

/// What a wait says that was cut short by a call.
pub const CALLED: u32 = 0xc0;

enum Call {
    Plain { function: Word, with: Word },
    /// Once the OVERLAPPED says that it is over.
    Done { function: Word, overlapped: *mut Overlapped },
}
impl Call {
    fn is_ready(&self) -> bool {
        match self {
            Self::Plain { .. } => true,
            Self::Done { overlapped, .. } => status(*overlapped) != PENDING,
        }
    }
}
fn status(overlapped: *mut Overlapped) -> Word {
    get(overlapped.cast::<Word>())
}

static CALLS: Global<VecDeque<(u32, Call)>> = Global::new(VecDeque::new());

/// Is there a call for the running thread now?
pub fn any() -> bool {
    let me = thread::id();
    CALLS.get().iter().any(|(id, call)| *id == me && call.is_ready())
}
/// Make all of them.
pub fn make() {
    let me = thread::id();
    loop {
        let next = {
            let mut calls = CALLS.get();
            let at = calls.iter().position(|(id, call)| *id == me && call.is_ready());
            at.and_then(|at| calls.remove(at))
        };
        match next {
            None => return,
            Some((_, Call::Plain { function, with })) => {
                // SAFETY: the program said that this is a function of this kind.
                let function: extern "win64" fn(Word) = unsafe { core::mem::transmute(function) };
                function(with);
            }
            Some((_, Call::Done { function, overlapped })) => {
                let [status, bytes] = get(overlapped.cast::<[Word; 2]>());
                // SAFETY: as above.
                let function: extern "win64" fn(u32, u32, *mut Overlapped) = unsafe { core::mem::transmute(function) };
                function(status as u32, bytes as u32, overlapped);
            }
        }
    }
}
/// A thread has ended: nobody makes its calls.
pub fn thread_ended(id: u32) {
    CALLS.get().retain(|(other, _)| *other != id);
}

pub extern "win64" fn queue(function: Word, handle: Word, with: Word) -> u32 {
    let object = object::get(handle);
    let Some(Kind::Thread(id)) = object.as_deref().map(|o| &o.kind) else { return io::answer(Err(INVALID_HANDLE)) };
    if thread::ended(*id) {
        // ERROR_GEN_FAILURE
        return io::answer(Err(31));
    }
    CALLS.get().push_back((*id, Call::Plain { function, with }));
    thread::changed();
    1
}

/// Whether it was begun; then its end is told.
fn begun(done: u32, function: Word, overlapped: *mut Overlapped) -> u32 {
    if done == 0 && thread::error() != IO_PENDING {
        return 0;
    }
    thread::set_error(0);
    CALLS.get().push_back((thread::id(), Call::Done { function, overlapped }));
    1
}
pub extern "win64" fn read(handle: Word, to: *mut u8, most: u32, overlapped: *mut Overlapped, function: Word) -> u32 {
    begun(io::read(handle, to, most, core::ptr::null_mut(), overlapped), function, overlapped)
}
pub extern "win64" fn write(handle: Word, from: *const u8, bytes: u32, overlapped: *mut Overlapped, function: Word) -> u32 {
    begun(io::write(handle, from, bytes, core::ptr::null_mut(), overlapped), function, overlapped)
}

/// `QueueUserWorkItem`: each has a thread of its own here.
pub extern "win64" fn work(function: Word, with: Word, _flags: u32) -> u32 {
    let handle = crate::kernel::create_thread(core::ptr::null(), 0, function, with, 0, core::ptr::null_mut());
    if handle == 0 {
        return 0;
    }
    io::close(handle)
}

/// `RegisterWaitForSingleObject`: a thread of ours waits and calls.
#[derive(Clone, Copy)]
struct Waiter {
    object: Word,
    function: Word,
    with: Word,
    milliseconds: u32,
    once: bool,
    /// Set when nobody wants it any more.
    over: Word,
    thread: u32,
}
static WAITERS: Global<Vec<*mut Waiter>> = Global::new(Vec::new());

pub extern "win64" fn register_wait(to: *mut Word, object: Word, function: Word, with: Word, milliseconds: u32, flags: u32) -> u32 {
    let over = crate::sync::make(crate::sync::event(true, false), None, false);
    let waiter = alloc::boxed::Box::into_raw(alloc::boxed::Box::new(Waiter { object, function, with, milliseconds, once: flags & 8 != 0, over, thread: 0 }));
    let mut id = 0;
    let handle = crate::kernel::create_thread(core::ptr::null(), 0, waits as *const () as Word, waiter as Word, 4, &mut id);
    if handle == 0 {
        // SAFETY: made above, and nobody has it.
        drop(unsafe { alloc::boxed::Box::from_raw(waiter) });
        return 0;
    }
    // SAFETY: its thread has not begun.
    unsafe { (*waiter).thread = id };
    WAITERS.get().push(waiter);
    crate::raw::put(to, waiter as Word);
    crate::kernel::resume_thread(handle);
    io::close(handle)
}
extern "win64" fn waits(waiter: *const Waiter) -> u32 {
    let handles = [get(waiter).over, get(waiter).object];
    loop {
        let which = crate::sync::wait_many(2, handles.as_ptr(), 0, get(waiter).milliseconds);
        if which != 1 && which != 258 {
            return 0;
        }
        // SAFETY: the program said that this is a function of this kind.
        let function: extern "win64" fn(Word, u8) = unsafe { core::mem::transmute(get(waiter).function) };
        function(get(waiter).with, (which == 258).into());
        if get(waiter).once {
            return 0;
        }
    }
}
/// `UnregisterWaitEx`: -1 is to wait until its function is over, an event is
/// told that it is.
pub extern "win64" fn unregister_wait_ex(waiter: Word, told: Word) -> u32 {
    let at = WAITERS.get().iter().position(|&w| w as Word == waiter);
    let Some(waiter) = at.map(|at| WAITERS.get().swap_remove(at)) else { return io::answer(Err(INVALID_HANDLE)) };
    let Waiter { over, thread: id, .. } = get(waiter);
    crate::sync::set_event(over);
    if id != thread::id() {
        let _ = thread::wait(thread::FOREVER, || thread::ended(id).then_some(()));
        io::close(over);
        // SAFETY: made by `register_wait`; its thread has ended.
        drop(unsafe { alloc::boxed::Box::from_raw(waiter) });
    }
    if told != 0 && told != Word::MAX {
        crate::sync::set_event(told);
    }
    1
}
pub extern "win64" fn unregister_wait(waiter: Word) -> u32 {
    unregister_wait_ex(waiter, 0)
}
