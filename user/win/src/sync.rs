//! Waiting: for handles, and for the locks and conditions that are only words in
//! the program's memory.

use alloc::{rc::Rc, vec::Vec};
use core::cell::Cell;

use crate::{Word, calls};
use crate::files::error::*;
use crate::global::Global;
use crate::object::{self, Kind, Object};
use crate::thread::{self, set_error};

const ABANDONED: u32 = 0x80;
const TIMEOUT: u32 = 258;
const FAILED: u32 = u32::MAX;

/// Whether a mutex that was just taken had been left by a thread that ended.
fn was_abandoned(object: &Object) -> bool {
    matches!(&object.kind, Kind::Mutex { abandoned, .. } if abandoned.replace(false))
}

pub extern "win64" fn wait_many(count: u32, handles: *const Word, all: u32, milliseconds: u32) -> u32 {
    wait_many_ex(count, handles, all, milliseconds, 0)
}
/// Alertable: until there is a call for the thread too.
pub extern "win64" fn wait_many_ex(count: u32, handles: *const Word, all: u32, milliseconds: u32, alertable: u32) -> u32 {
    let mut objects = Vec::new();
    for n in 0..count.min(64) as usize {
        // SAFETY: the program says that there are so many.
        let object = object::get(unsafe { handles.add(n).read_unaligned() });
        let Some(object) = object.filter(|o| o.ready(false).is_some()) else {
            set_error(INVALID_HANDLE);
            return FAILED;
        };
        objects.push(object);
    }
    if objects.is_empty() || count > 64 {
        set_error(INVALID_PARAMETER);
        return FAILED;
    }
    let called = || (alertable != 0 && calls::any()).then_some(calls::CALLED);
    let answer = thread::wait(thread::after(milliseconds), || {
        if all != 0 {
            if !objects.iter().all(|o| o.ready(false) == Some(true)) {
                return called();
            }
            objects.iter().for_each(|o| {
                o.ready(true);
            });
            let left = objects.iter().filter(|o| was_abandoned(o)).count();
            return Some(if left != 0 { ABANDONED } else { 0 });
        }
        let Some(n) = objects.iter().position(|o| o.ready(true) == Some(true)) else { return called() };
        Some(n as u32 + if was_abandoned(&objects[n]) { ABANDONED } else { 0 })
    });
    if answer == Some(calls::CALLED) {
        calls::make();
    }
    answer.unwrap_or(TIMEOUT)
}

pub extern "win64" fn wait_one(handle: Word, milliseconds: u32) -> u32 {
    wait_many(1, &handle, 0, milliseconds)
}
pub extern "win64" fn wait_one_ex(handle: Word, milliseconds: u32, alertable: u32) -> u32 {
    wait_many_ex(1, &handle, 0, milliseconds, alertable)
}
pub extern "win64" fn signal_and_wait(signal: Word, wait: Word, milliseconds: u32, alertable: u32) -> u32 {
    let done = match object::get(signal).as_deref().map(|o| &o.kind) {
        Some(Kind::Event { .. }) => set_event(signal),
        Some(Kind::Mutex { .. }) => release_mutex(signal),
        Some(Kind::Semaphore { .. }) => release_semaphore(signal, 1, core::ptr::null_mut()),
        _ => 0,
    };
    if done == 0 {
        set_error(INVALID_HANDLE);
        return FAILED;
    }
    wait_one_ex(wait, milliseconds, alertable)
}

pub extern "win64" fn sleep(milliseconds: u32) {
    if milliseconds == 0 {
        thread::give_turn();
    } else {
        let _ = thread::wait(thread::after(milliseconds), || None::<()>);
    }
}
pub extern "win64" fn sleep_ex(milliseconds: u32, alertable: u32) -> u32 {
    if alertable == 0 {
        sleep(milliseconds);
        return 0;
    }
    let called = thread::wait(thread::after(milliseconds), || calls::any().then_some(()));
    if called.is_none() {
        return 0;
    }
    calls::make();
    calls::CALLED
}

/// Make an object with a name, or find the one that has it.
pub fn make(kind: Kind, name: Option<alloc::string::String>, inherit: bool) -> Word {
    set_error(0);
    let name = name.filter(|name| !name.is_empty()).map(|name| name.to_lowercase());
    if let Some(there) = name.as_deref().and_then(object::by_name) {
        if core::mem::discriminant(&there.kind) != core::mem::discriminant(&kind) {
            set_error(INVALID_HANDLE);
            return 0;
        }
        set_error(ALREADY_EXISTS);
        return object::add(there, inherit);
    }
    object::add(Object::named(kind, name), inherit)
}

/// The object with a name, of the kind `is` says.
pub fn open(name: Option<alloc::string::String>, is: fn(&Kind) -> bool, inherit: bool) -> Word {
    match name.and_then(|name| object::by_name(&name)) {
        Some(there) if is(&there.kind) => object::add(there, inherit),
        Some(_) => {
            set_error(INVALID_HANDLE);
            0
        }
        None => {
            set_error(FILE_NOT_FOUND);
            0
        }
    }
}

pub fn event(manual: bool, set: bool) -> Kind {
    Kind::Event { manual, set: Cell::new(set) }
}
pub fn mutex(mine: bool) -> Kind {
    let (owner, count) = if mine { (thread::id(), 1) } else { (0, 0) };
    Kind::Mutex { owner: Cell::new(owner), count: Cell::new(count), abandoned: Cell::new(false) }
}

fn with(handle: Word, f: impl FnOnce(&Rc<Object>) -> Option<u32>) -> u32 {
    let object = object::get(handle);
    let Some(answer) = object.as_ref().and_then(f) else {
        set_error(INVALID_HANDLE);
        return 0;
    };
    thread::changed();
    answer
}

fn event_to(handle: Word, to: bool) -> u32 {
    with(handle, |o| match &o.kind {
        Kind::Event { set, .. } => {
            set.set(to);
            Some(1)
        }
        _ => None,
    })
}
pub extern "win64" fn set_event(handle: Word) -> u32 {
    event_to(handle, true)
}
pub extern "win64" fn reset_event(handle: Word) -> u32 {
    event_to(handle, false)
}
pub extern "win64" fn release_mutex(handle: Word) -> u32 {
    let done = with(handle, |o| match &o.kind {
        Kind::Mutex { owner, count, .. } if owner.get() == thread::id() => {
            count.set(count.get() - 1);
            if count.get() == 0 {
                owner.set(0);
            }
            Some(1)
        }
        Kind::Mutex { .. } => Some(2),
        _ => None,
    });
    if done == 2 {
        set_error(288);
        return 0;
    }
    done
}
pub extern "win64" fn release_semaphore(handle: Word, by: i32, before: *mut i32) -> u32 {
    let done = with(handle, |o| match &o.kind {
        Kind::Semaphore { count, most } => Some(match count.get().checked_add(by).filter(|sum| by > 0 && sum <= most) {
            Some(sum) => {
                if !before.is_null() {
                    // SAFETY: the program's.
                    unsafe { before.write(count.get()) };
                }
                count.set(sum);
                1
            }
            None => 2,
        }),
        _ => None,
    });
    if done == 2 {
        set_error(298);
        return 0;
    }
    done
}

pub extern "win64" fn set_timer(handle: Word, due: *const i64, every: i32, _call: Word, _with: Word, _resume: u32) -> u32 {
    with(handle, |o| match &o.kind {
        Kind::Timer { at, every: often, set, .. } => {
            // SAFETY: the program's: less than 0 is from now on, in 100 ns.
            let due = unsafe { due.read_unaligned() };
            let ticks = if due <= 0 { due.unsigned_abs() } else { (due as u64).saturating_sub(crate::time::file_time()) }.div_ceil(100_000);
            set.set(false);
            at.set(wolfos::ticks() + ticks);
            often.set(u64::from(every.max(0) as u32).div_ceil(10));
            Some(1)
        }
        _ => None,
    })
}
pub extern "win64" fn cancel_timer(handle: Word) -> u32 {
    with(handle, |o| match &o.kind {
        Kind::Timer { at, .. } => {
            at.set(thread::FOREVER);
            Some(1)
        }
        _ => None,
    })
}

/// A thread is gone, and with it what only it could give back.
pub fn thread_ended(id: u32) {
    object::abandon(id);
}

/// Windows' CRITICAL_SECTION.
#[repr(C)]
pub struct Section {
    debug: Word,
    /// -1 when it is free.
    locks: i32,
    times: u32,
    owner: Word,
    waits: Word,
    spin: Word,
}
as_large!(Section: 24, 40);

pub extern "win64" fn section_new(section: *mut Section) {
    // SAFETY: the program's memory for it.
    unsafe { section.write(Section { debug: Word::MAX, locks: -1, times: 0, owner: 0, waits: 0, spin: 0 }) }
}
pub extern "win64" fn section_new_spin(section: *mut Section, _spin: u32) -> u32 {
    section_new(section);
    1
}
pub extern "win64" fn section_new_ex(section: *mut Section, _spin: u32, _flags: u32) -> u32 {
    section_new(section);
    1
}
pub extern "win64" fn section_drop(section: *mut Section) {
    section_new(section);
}
pub extern "win64" fn section_try(section: *mut Section) -> u32 {
    let me = Word::from(thread::id());
    // SAFETY: the program's, set up before.
    let s = unsafe { &mut *section };
    if s.owner != 0 && s.owner != me {
        return 0;
    }
    (s.owner, s.times) = (me, s.times + 1);
    s.locks += 1;
    1
}
pub extern "win64" fn section_enter(section: *mut Section) {
    if section_try(section) == 0 {
        let _ = thread::wait(thread::FOREVER, || (section_try(section) != 0).then_some(()));
    }
}
pub extern "win64" fn section_leave(section: *mut Section) {
    // SAFETY: as above.
    let s = unsafe { &mut *section };
    if s.times == 0 {
        return;
    }
    s.times -= 1;
    s.locks -= 1;
    if s.times == 0 {
        s.owner = 0;
        thread::changed();
    }
}

/// A slim lock is one word: 0 free, 1 taken by one, otherwise 16 for each who
/// shares it.
const ONE: Word = 1;
const SHARED: Word = 16;

pub extern "win64" fn slim_new(lock: *mut Word) {
    // SAFETY: the program's word.
    unsafe { lock.write(0) }
}
pub extern "win64" fn slim_try(lock: *mut Word) -> u8 {
    // SAFETY: as above.
    unsafe {
        let free = lock.read() == 0;
        if free {
            lock.write(ONE);
        }
        free.into()
    }
}
pub extern "win64" fn slim_take(lock: *mut Word) {
    if slim_try(lock) == 0 {
        let _ = thread::wait(thread::FOREVER, || (slim_try(lock) != 0).then_some(()));
    }
}
pub extern "win64" fn slim_try_shared(lock: *mut Word) -> u8 {
    // SAFETY: as above.
    unsafe {
        let may = lock.read() != ONE;
        if may {
            lock.write(lock.read() + SHARED);
        }
        may.into()
    }
}
pub extern "win64" fn slim_take_shared(lock: *mut Word) {
    if slim_try_shared(lock) == 0 {
        let _ = thread::wait(thread::FOREVER, || (slim_try_shared(lock) != 0).then_some(()));
    }
}
pub extern "win64" fn slim_give(lock: *mut Word) {
    // SAFETY: as above.
    unsafe { lock.write(0) };
    thread::changed();
}
pub extern "win64" fn slim_give_shared(lock: *mut Word) {
    // SAFETY: as above.
    unsafe { lock.write(lock.read().saturating_sub(SHARED)) };
    thread::changed();
}

/// Who sleeps on an address, in the order they came: a condition variable, or a
/// word somebody waits to change.
static SLEEPERS: Global<Vec<(Word, u32)>> = Global::new(Vec::new());

/// Sleep on `at` until woken: whether that was so.
fn sleep_on(at: Word, milliseconds: u32) -> bool {
    let me = thread::id();
    // One left over from a thread that was ended counts for nothing.
    SLEEPERS.get().retain(|&(_, id)| id != me);
    SLEEPERS.get().push((at, me));
    let woken = thread::wait(thread::after(milliseconds), || (!SLEEPERS.get().contains(&(at, me))).then_some(())).is_some();
    if !woken {
        SLEEPERS.get().retain(|&sleeper| sleeper != (at, me));
        set_error(1460);
    }
    woken
}
pub extern "win64" fn wake_all(at: Word) {
    SLEEPERS.get().retain(|&(on, _)| on != at);
    thread::changed();
}
pub extern "win64" fn wake_one(at: Word) {
    let mut sleepers = SLEEPERS.get();
    if let Some(first) = sleepers.iter().position(|&(on, id)| on == at && !thread::ended(id)) {
        sleepers.remove(first);
    }
    drop(sleepers);
    thread::changed();
}
pub extern "win64" fn condition_section(condition: Word, section: *mut Section, milliseconds: u32) -> u32 {
    section_leave(section);
    let woken = sleep_on(condition, milliseconds);
    section_enter(section);
    woken.into()
}
pub extern "win64" fn condition_slim(condition: Word, lock: *mut Word, milliseconds: u32, flags: u32) -> u32 {
    let shared = flags & 1 != 0;
    if shared { slim_give_shared(lock) } else { slim_give(lock) }
    let woken = sleep_on(condition, milliseconds);
    if shared { slim_take_shared(lock) } else { slim_take(lock) }
    woken.into()
}

pub extern "win64" fn wait_on_address(at: *const u8, unlike: *const u8, bytes: Word, milliseconds: u32) -> u32 {
    // SAFETY: as many bytes at both as the program says.
    let same = (0..bytes as usize).all(|n| unsafe { at.add(n).read_volatile() == unlike.add(n).read() });
    if same { sleep_on(at as Word, milliseconds).into() } else { 1 }
}

/// `InitOnceExecuteOnce`: a word, 0 not yet, 1 someone is at it, otherwise what
/// it made, with bit 1 set.
type Once = extern "win64" fn(*mut Word, Word, *mut Word) -> u32;

pub extern "win64" fn once(word: *mut Word, make: Once, parameter: Word, context: *mut Word) -> u32 {
    let mine = thread::wait(thread::FOREVER, || {
        // SAFETY: the program's word.
        match unsafe { word.read() } {
            0 => Some(true),
            1 => None,
            _ => Some(false),
        }
    });
    if mine == Some(true) {
        // SAFETY: as above.
        unsafe { word.write(1) };
        let mut made = 0;
        let done = make(word, parameter, &mut made);
        // SAFETY: as above.
        unsafe { word.write(if done != 0 { made | 2 } else { 0 }) };
        thread::changed();
        if done == 0 {
            return 0;
        }
    }
    if !context.is_null() {
        // SAFETY: the program's.
        unsafe { context.write(word.read() & !3) };
    }
    1
}

pub extern "win64" fn once_begin(word: *mut Word, flags: u32, pending: *mut u32, context: *mut Word) -> u32 {
    // INIT_ONCE_CHECK_ONLY; several at it at once is not offered.
    if flags & !1 != 0 {
        set_error(INVALID_PARAMETER);
        return 0;
    }
    let state = thread::wait(if flags & 1 != 0 { 0 } else { thread::FOREVER }, || {
        // SAFETY: the program's words.
        Some(unsafe { word.read() }).filter(|&w| w != 1)
    });
    // SAFETY: as above.
    unsafe {
        pending.write((state.unwrap_or(0) == 0).into());
        match state {
            Some(0) if flags & 1 == 0 => word.write(1),
            Some(done) if done != 0 => {
                if !context.is_null() {
                    context.write(done & !3);
                }
            }
            _ => {
                set_error(31);
                return 0;
            }
        }
    }
    1
}

pub extern "win64" fn once_done(word: *mut Word, flags: u32, context: Word) -> u32 {
    // SAFETY: the program's word. INIT_ONCE_INIT_FAILED: another may try.
    unsafe { word.write(if flags & 4 != 0 { 0 } else { context & !3 | 2 }) };
    thread::changed();
    1
}
