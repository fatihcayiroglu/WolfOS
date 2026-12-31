//! Work for a pool of threads, as `CreateThreadpoolWork` has it: each time it is
//! handed in gets a thread of its own here (ADR-0573).

use alloc::{collections::BTreeMap, vec::Vec};

use crate::Word;
use crate::global::Global;
use crate::thread;

struct Work {
    function: Word,
    with: Word,
    /// Handed in and not done yet.
    left: u32,
    closed: bool,
}
struct State {
    last: Word,
    all: BTreeMap<Word, Work>,
    /// Libraries to let go when a call is over, by its thread.
    after: Vec<(u32, Word)>,
}
static STATE: Global<State> = Global::new(State { last: 0x5800_0000, all: BTreeMap::new(), after: Vec::new() });

pub extern "win64" fn new_work(function: Word, with: Word, _environment: Word) -> Word {
    let mut state = STATE.get();
    state.last += 8;
    let handle = state.last;
    state.all.insert(handle, Work { function, with, left: 0, closed: false });
    handle
}
pub extern "win64" fn submit(work: Word) {
    match STATE.get().all.get_mut(&work) {
        Some(work) => work.left += 1,
        None => return,
    }
    if crate::calls::work(run as *const () as Word, work, 0) == 0 {
        // There is no memory for one more thread: here, then, before going on.
        run(work);
    }
}
extern "win64" fn run(handle: Word) -> u32 {
    let Some((function, with)) = STATE.get().all.get(&handle).map(|work| (work.function, work.with)) else { return 0 };
    let me = thread::id();
    // SAFETY: the program said that this is a function of this kind.
    let function: extern "win64" fn(Word, Word, Word) = unsafe { core::mem::transmute(function) };
    function(me.into(), with, handle);
    let libraries: Vec<Word> = {
        let mut state = STATE.get();
        let gone = state.all.get_mut(&handle).is_some_and(|work| {
            work.left -= 1;
            work.closed && work.left == 0
        });
        if gone {
            state.all.remove(&handle);
        }
        state.after.extract_if(.., |(id, _)| *id == me).map(|(_, library)| library).collect()
    };
    thread::changed();
    libraries.into_iter().for_each(|library| {
        crate::load::free(library);
    });
    0
}
/// `CloseThreadpoolWork`: what is handed in is still done.
pub extern "win64" fn close(handle: Word) {
    let mut state = STATE.get();
    if let Some(work) = state.all.get_mut(&handle) {
        work.closed = true;
        if work.left == 0 {
            state.all.remove(&handle);
        }
    }
}
pub extern "win64" fn wait(handle: Word, _cancel: u32) {
    let _ = thread::wait(thread::FOREVER, || STATE.get().all.get(&handle).is_none_or(|work| work.left == 0).then_some(()));
}
/// The instance a call gets is its thread's number.
pub extern "win64" fn free_after(instance: Word, library: Word) {
    STATE.get().after.push((instance as u32, library));
}
