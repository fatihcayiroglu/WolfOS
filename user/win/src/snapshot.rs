//! What there is at one moment (ADR-0573): `CreateToolhelp32Snapshot` and the
//! three lists it is asked for. A program is told of itself: the others that run
//! are none of its business here.

use alloc::{string::String, vec::Vec};
use core::cell::Cell;

use crate::Word;
use crate::files::error::{INVALID_HANDLE, INVALID_PARAMETER, NO_MORE_FILES};
use crate::io::answer;
use crate::object::{self, Kind, Object};
use crate::raw::{get, put};
use crate::text::{give_narrow, give_wide};
use crate::thread::set_error;
use crate::{WORD, either, load, thread};

pub struct Snapshot {
    processes: Cell<usize>,
    threads: (Vec<u32>, Cell<usize>),
    modules: (Vec<load::Known>, Cell<usize>),
}

pub extern "win64" fn new(flags: u32, id: u32) -> Word {
    let own = wolfos::pid() as u32;
    if id != 0 && id != own {
        // TH32CS_SNAPMODULE is of one program.
        if flags & 0x18 != 0 {
            set_error(INVALID_PARAMETER);
            return object::INVALID;
        }
    }
    let kind = Kind::Snapshot(Snapshot { processes: Cell::new(0), threads: (thread::ids(), Cell::new(0)), modules: (load::known(), Cell::new(0)) });
    object::add(Object::new(kind), flags >> 31 != 0)
}

/// Go to entry `n`, or the next: what is there.
fn at<R>(handle: Word, first: bool, look: impl FnOnce(&Snapshot, bool) -> Option<R>) -> Result<R, u32> {
    match object::get(handle).as_deref().map(|o| &o.kind) {
        Some(Kind::Snapshot(snapshot)) => look(snapshot, first).ok_or(NO_MORE_FILES),
        _ => Err(INVALID_HANDLE),
    }
}
fn step(at: &Cell<usize>, first: bool) -> usize {
    at.set(if first { 0 } else { at.get() + 1 });
    at.get()
}
fn is_large_enough(to: *const u8, bytes: usize) -> Result<(), u32> {
    // Its first word says how large it is.
    if get(to.cast::<u32>()) as usize >= bytes { Ok(()) } else { Err(24) }
}
fn text(to: *mut u8, wide: bool, room: usize, text: &str) {
    if wide {
        let short: String = text.chars().take(room / 2).collect();
        give_wide(&short, to.cast(), room);
    } else {
        give_narrow(if text.len() < room { text } else { "" }, to, room);
    }
}

/// PROCESSENTRY32: size, users, id, heap, module, threads, parent, priority,
/// flags, name.
fn process(handle: Word, to: *mut u8, first: bool, wide: bool) -> u32 {
    let name = either(44, 36);
    answer(is_large_enough(to, name + 260 * if wide { 2 } else { 1 }).and_then(|()| {
        let threads = at(handle, first, |s, first| (step(&s.processes, first) == 0).then_some(s.threads.0.len()))?;
        put(to.wrapping_add(4).cast::<u32>(), 0);
        put(to.wrapping_add(8).cast::<u32>(), wolfos::pid() as u32);
        put(to.wrapping_add(either(16, 12)).cast::<Word>(), 0);
        for (n, value) in [0, threads as u32, 0, 8, 0].into_iter().enumerate() {
            put(to.wrapping_add(either(24, 16) + n * 4).cast::<u32>(), value);
        }
        text(to.wrapping_add(name), wide, 260, &load::program_name());
        Ok(())
    }))
}
/// THREADENTRY32: size, users, id, program, priority, change, flags.
pub extern "win64" fn thread_first(handle: Word, to: *mut [u32; 7]) -> u32 {
    a_thread(handle, to, true)
}
pub extern "win64" fn thread_next(handle: Word, to: *mut [u32; 7]) -> u32 {
    a_thread(handle, to, false)
}
fn a_thread(handle: Word, to: *mut [u32; 7], first: bool) -> u32 {
    answer(is_large_enough(to.cast(), 28).and_then(|()| {
        let id = at(handle, first, |s, first| s.threads.0.get(step(&s.threads.1, first)).copied())?;
        put(to, [get(to)[0], 0, id, wolfos::pid() as u32, 8, 0, 0]);
        Ok(())
    }))
}
/// MODULEENTRY32: size, id, program, users twice, base, bytes, handle, name,
/// path.
fn module(handle: Word, to: *mut u8, first: bool, wide: bool) -> u32 {
    let unit = if wide { 2 } else { 1 };
    let name = either(48, 32);
    answer(is_large_enough(to, name + (256 + 260) * unit).and_then(|()| {
        let (base, bytes, short, path) = at(handle, first, |s, first| s.modules.0.get(step(&s.modules.1, first)).map(|m| (m.base, m.bytes, m.name.clone(), m.path.clone())))?;
        for (n, value) in [1, wolfos::pid() as u32, 1, 1].into_iter().enumerate() {
            put(to.wrapping_add(4 + n * 4).cast::<u32>(), value);
        }
        let from = either(24, 20);
        put(to.wrapping_add(from).cast::<Word>(), base);
        put(to.wrapping_add(from + WORD).cast::<u32>(), bytes);
        put(to.wrapping_add(from + 2 * WORD).cast::<Word>(), base);
        text(to.wrapping_add(name), wide, 256, &short);
        text(to.wrapping_add(name + 256 * unit), wide, 260, &path);
        Ok(())
    }))
}
macro_rules! lists {
    ($($name:ident $what:ident $first:literal $wide:literal;)*) => {$(
        pub extern "win64" fn $name(handle: Word, to: *mut u8) -> u32 {
            $what(handle, to, $first, $wide)
        }
    )*};
}
lists! {
    process_first_w process true true;
    process_next_w process false true;
    process_first_a process true false;
    process_next_a process false false;
    module_first_w module true true;
    module_next_w module false true;
    module_first_a module true false;
    module_next_a module false false;
}
