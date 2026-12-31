//! `dispatch_source`: what is done each time that something came (ADR-0584).
//!
//! There are times, files to read or write, signals, and what the program itself tells.
//! There are none for processes, for changes of files and for Mach's ports: `create` answers
//! with none, as it does for what a system does not know. That memory is short is never told.

use alloc::{sync::Arc, vec::Vec};
use core::{ptr::null_mut, sync::atomic::{AtomicU64, Ordering::*}};

use super::{Does, Job, keep::{self, Due}, push};
use crate::{
    block,
    lock::Shared,
    objc::{self, Id, keeps, kept},
    sys::sys,
};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Timer,
    Read,
    Write,
    Signal,
    Add,
    Or,
    Replace,
    Memory,
}
/// Something to do each time: a block, or a function that takes what the program has for the
/// source.
#[derive(Clone, Copy)]
enum What {
    Block(Id),
    Call(Does),
}
#[derive(Default)]
struct State {
    event: Option<What>,
    cancel: Option<What>,
    first: Option<What>,
    /// More than 0 while nothing is to be told.
    stopped: u32,
    began: bool,
    gone: bool,
    /// It is told already, but that was not yet seen to.
    told: bool,
    /// When the next time is, as `dispatch_time` has it, and how long after that comes another.
    next: u64,
    every: u64,
}
pub struct Source {
    pub kind: Kind,
    pub handle: usize,
    mask: usize,
    queue: Shared<Id>,
    state: Shared<State>,
    /// What came since it was last told, and what the program is told now.
    came: AtomicU64,
    now: AtomicU64,
    /// The object that a program has for it; it is not held.
    object: Id,
}
// SAFETY: whoever changes it has its locks; the objects were given for others to use.
unsafe impl Send for Source {}
// SAFETY: as above.
unsafe impl Sync for Source {}

#[derive(Default)]
pub struct Kept(core::cell::OnceCell<Arc<Source>>);
keeps!(Kept);

static SIGNALS: Shared<Vec<alloc::sync::Weak<Source>>> = Shared::new(Vec::new());

impl What {
    fn end(self) {
        if let Self::Block(what) = self {
            objc::release(what);
        }
    }
    fn go(self, context: *mut u8) {
        match self {
            Self::Block(what) => block::call(what),
            Self::Call(what) => what(context),
        }
    }
}
impl Drop for Source {
    fn drop(&mut self) {
        let state = self.state.take();
        [state.event, state.cancel, state.first].into_iter().flatten().for_each(What::end);
        drop(state);
        if self.kind == Kind::Signal {
            crate::signal::ignore(self.handle as i32);
        }
        objc::release(*self.queue.take());
    }
}

impl Source {
    pub fn is_to_read(&self) -> bool {
        self.kind == Kind::Read
    }
    fn begin(self: &Arc<Self>) {
        let (first, next) = {
            let mut state = self.state.take();
            if state.stopped != 0 || state.gone {
                return;
            }
            let first = if state.began { None } else { state.first.take() };
            state.began = true;
            (first, state.next)
        };
        if let Some(first) = first {
            let it = self.clone();
            self.give(Job::doing(move || {
                first.go(super::context(it.object));
                first.end();
            }));
        }
        match self.kind {
            Kind::Timer if next != 0 => {
                keep::forget(self);
                keep::at(next, Due::Source(Arc::downgrade(self)));
            }
            Kind::Read | Kind::Write => keep::watch(self),
            _ => self.tell(),
        }
    }
    fn give(&self, job: Job) {
        let queue = *self.queue.take();
        push(queue, job);
    }
    /// What came is to be told, if it is not on its way already.
    fn tell(self: &Arc<Self>) {
        {
            let mut state = self.state.take();
            if state.stopped != 0 || state.gone || state.told || state.event.is_none() || self.came.load(Acquire) == 0 {
                return;
            }
            state.told = true;
        }
        let it = self.clone();
        // The program may let go of its object while it is told.
        objc::retain(self.object);
        self.give(Job::doing(move || {
            it.see();
            objc::release(it.object);
        }));
    }
    fn see(self: &Arc<Self>) {
        let event = {
            let mut state = self.state.take();
            state.told = false;
            if state.gone || state.stopped != 0 {
                return;
            }
            // So that it stays while it is done, even if another is set meanwhile.
            state.event.inspect(|event| if let What::Block(what) = event {
                objc::retain(*what);
            })
        };
        let came = self.came.swap(0, AcqRel);
        if came != 0 {
            self.now.store(came, Release);
            if let Some(event) = event {
                event.go(super::context(self.object));
            }
        }
        if let Some(event) = event {
            event.end();
        }
        // What comes while a file is seen to is still there then.
        let goes_on = !self.state.take().gone;
        if goes_on && matches!(self.kind, Kind::Read | Kind::Write) {
            keep::watch(self);
        } else {
            self.tell();
        }
    }
    pub fn time_is_up(self: &Arc<Self>) {
        let next = {
            let mut state = self.state.take();
            if state.gone || state.stopped != 0 {
                return;
            }
            let over = if (state.next as i64) < 0 { crate::time::now(0).saturating_sub((state.next as i64).unsigned_abs()) } else { crate::time::now(1).saturating_sub(state.next) };
            // Those that were missed count too.
            let count = if state.every == 0 { 1 } else { over / state.every + 1 };
            self.came.fetch_add(count, AcqRel);
            let more = count.wrapping_mul(state.every);
            state.next = match state.every {
                0 => 0,
                _ if (state.next as i64) < 0 => state.next.wrapping_sub(more),
                _ => state.next + more,
            };
            state.next
        };
        if next != 0 {
            keep::at(next, Due::Source(Arc::downgrade(self)));
        }
        self.tell();
    }
    pub fn file_is_ready(self: &Arc<Self>) {
        let mut count = 0i32;
        // How much there is to read; one that cannot tell has something, and the end is 0,
        // which has to be told all the same.
        let known = self.kind == Kind::Read && sys!(16, self.handle, 0x541b, &raw mut count).is_ok();
        self.came.store(if known { (count.max(0) as u64) | END } else { 1 }, Release);
        let is_over = {
            let state = self.state.take();
            state.gone || state.stopped != 0
        };
        if !is_over {
            self.tell();
        }
    }
}
/// Set beside a count that may be 0.
const END: u64 = 1 << 63;

pub fn signal_came(number: i32, count: u32) {
    let all: Vec<Arc<Source>> = SIGNALS.take().iter().filter_map(alloc::sync::Weak::upgrade).filter(|one| one.handle == number as usize).collect();
    for one in all {
        one.came.fetch_add(count.into(), AcqRel);
        one.tell();
    }
}

fn source<'a>(object: Id) -> &'a Arc<Source> {
    match kept::<Kept>(object).0.get() {
        Some(source) => source,
        None => crate::process::abort(),
    }
}

/// What a kind is known by is where it is.
static KINDS: [u64; 14] = [0; 14];
const NAMES: [(&str, Option<Kind>); 14] = [
    ("timer", Some(Kind::Timer)), ("read", Some(Kind::Read)), ("write", Some(Kind::Write)), ("signal", Some(Kind::Signal)), ("data_add", Some(Kind::Add)), ("data_or", Some(Kind::Or)),
    ("data_replace", Some(Kind::Replace)), ("memorypressure", Some(Kind::Memory)), ("proc", None), ("vnode", None), ("mach_send", None), ("mach_recv", None), ("vm", None), ("interval", None),
];
extern "C" fn create(kind: *const u64, handle: usize, mask: usize, queue: Id) -> Id {
    let place = (kind as usize).wrapping_sub(KINDS.as_ptr() as usize) / 8;
    let Some((_, Some(kind))) = NAMES.get(place) else { return null_mut() };
    let kind = *kind;
    if matches!(kind, Kind::Read | Kind::Write) && sys!(72, handle, 1, 0).is_err() || kind == Kind::Signal && !crate::signal::listen_for(handle as i32) {
        return null_mut();
    }
    let object = objc::create(objc::class("OS_dispatch_source"), 0);
    let queue = if queue.is_null() { super::global_queue(0, 0) } else { queue };
    let state = State { stopped: 1, ..State::default() };
    let new = Arc::new(Source { kind, handle, mask, queue: Shared::new(objc::retain(queue)), state: Shared::new(state), came: AtomicU64::new(0), now: AtomicU64::new(0), object });
    if kind == Kind::Signal {
        let mut all = SIGNALS.take();
        all.retain(|one| one.strong_count() != 0);
        all.push(Arc::downgrade(&new));
        drop(all);
        keep::listen();
    }
    let _ = kept::<Kept>(object).0.set(new);
    object
}
fn set(object: Id, place: fn(&mut State) -> &mut Option<What>, what: Option<What>) {
    let it = source(object);
    let old = core::mem::replace(place(&mut it.state.take()), what);
    if let Some(old) = old {
        old.end();
    }
}
fn of_block(what: Id) -> Option<What> {
    (!what.is_null()).then(|| What::Block(block::copy(what)))
}
extern "C" fn set_event(object: Id, what: Id) {
    set(object, |state| &mut state.event, of_block(what));
    source(object).tell();
}
extern "C" fn set_event_f(object: Id, what: Option<Does>) {
    set(object, |state| &mut state.event, what.map(What::Call));
    source(object).tell();
}
extern "C" fn set_cancel(object: Id, what: Id) {
    set(object, |state| &mut state.cancel, of_block(what));
}
extern "C" fn set_cancel_f(object: Id, what: Option<Does>) {
    set(object, |state| &mut state.cancel, what.map(What::Call));
}
extern "C" fn set_first(object: Id, what: Id) {
    set(object, |state| &mut state.first, of_block(what));
}
extern "C" fn set_first_f(object: Id, what: Option<Does>) {
    set(object, |state| &mut state.first, what.map(What::Call));
}
extern "C" fn set_timer(object: Id, at: u64, every: u64, _: u64) {
    let it = source(object);
    let goes = {
        let mut state = it.state.take();
        // "Now" is a time too.
        state.next = if at == 0 { crate::time::now(1) } else { at };
        // What is never to come again is as long as there can be.
        state.every = if every >= i64::MAX as u64 { 0 } else { every };
        state.began && state.stopped == 0 && !state.gone
    };
    it.came.store(0, Release);
    keep::forget(it);
    if goes {
        it.begin();
    }
}
extern "C" fn cancel(object: Id) {
    let it = source(object);
    let then = {
        let mut state = it.state.take();
        if core::mem::replace(&mut state.gone, true) {
            return;
        }
        state.cancel.take()
    };
    keep::forget(it);
    if let Some(then) = then {
        let it = it.clone();
        objc::retain(object);
        it.clone().give(Job::doing(move || {
            then.go(super::context(it.object));
            then.end();
            objc::release(it.object);
        }));
    }
}
extern "C" fn is_gone(object: Id) -> isize {
    source(object).state.take().gone.into()
}
extern "C" fn handle(object: Id) -> usize {
    source(object).handle
}
extern "C" fn mask(object: Id) -> usize {
    source(object).mask
}
extern "C" fn data(object: Id) -> usize {
    let it = source(object);
    let now = it.now.load(Acquire);
    (if it.kind == Kind::Read { now & !END } else { now }) as usize
}
extern "C" fn merge(object: Id, value: usize) {
    let (it, value) = (source(object), value as u64);
    match it.kind {
        Kind::Add => drop(it.came.fetch_add(value, AcqRel)),
        Kind::Or => drop(it.came.fetch_or(value, AcqRel)),
        Kind::Replace => it.came.store(value, Release),
        _ => return,
    }
    it.tell();
}
pub fn set_queue(object: Id, queue: Id) {
    let old = core::mem::replace(&mut *source(object).queue.take(), objc::retain(queue));
    objc::release(old);
}
pub fn stop(object: Id) {
    source(object).state.take().stopped += 1;
}
pub fn go_on(object: Id) {
    let it = source(object);
    {
        let mut state = it.state.take();
        if state.stopped == 0 {
            return;
        }
        state.stopped -= 1;
    }
    it.begin();
}
/// Only the first time.
pub fn activate(object: Id) {
    let is_new = !source(object).state.take().began;
    if is_new {
        go_on(object);
    }
}

pub fn find_name(name: &str) -> Option<*const ()> {
    if let Some(kind) = name.strip_prefix("type_") {
        return NAMES.iter().position(|one| one.0 == kind).map(|n| (&raw const KINDS[n]).cast());
    }
    Some(match name {
        "create" => create as *const (),
        "set_event_handler" => set_event as *const (),
        "set_event_handler_f" => set_event_f as *const (),
        "set_cancel_handler" => set_cancel as *const (),
        "set_cancel_handler_f" => set_cancel_f as *const (),
        "set_registration_handler" => set_first as *const (),
        "set_registration_handler_f" => set_first_f as *const (),
        "set_timer" => set_timer as *const (),
        "cancel" => cancel as *const (),
        "testcancel" => is_gone as *const (),
        "get_handle" => handle as *const (),
        "get_mask" => mask as *const (),
        "get_data" => data as *const (),
        "merge_data" => merge as *const (),
        _ => return None,
    })
}
