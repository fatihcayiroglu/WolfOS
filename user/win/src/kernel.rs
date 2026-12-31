//! The rest of kernel32: the program and its threads, libraries, the
//! environment, the terminal, and what kind of machine this says it is.

use alloc::{rc::Rc, string::String, vec::Vec};

use crate::{WORD, Unread, Word, either, joined};
use crate::files::{self, error::*};
use crate::global::Global;
use crate::io::{answer, passed_on};
use crate::memory;
use crate::object::{self, Kind, Object};
use crate::process::{self, Start};
use crate::text::{self, give_narrow, give_wide, maybe_narrow, maybe_wide, narrow, wide};
use crate::thread::{self, set_error};
use crate::machine::cpuid;
use crate::{console, load, sync};
use wolfos_winpe::pe::Wanted;

// The last error, and pointers that are only passed through.

pub extern "win64" fn last_error() -> u32 {
    thread::error()
}
pub extern "win64" fn set_last_error(code: u32) {
    set_error(code)
}
pub extern "win64" fn same(value: Word) -> Word {
    value
}

// Threads.

#[allow(clippy::too_many_arguments)]
pub extern "win64" fn create_thread(attributes: *const u32, stack: Word, start: Word, parameter: Word, flags: u32, id: *mut u32) -> Word {
    let bytes = if stack == 0 { load::stack(load::program()).min(256 << 10) } else { stack };
    let Some(new) = thread::create(bytes, start, parameter) else {
        set_error(NOT_ENOUGH_MEMORY);
        return 0;
    };
    let handle = object::add(Object::new(Kind::Thread(new)), passed_on(attributes));
    if !id.is_null() {
        // SAFETY: the program's.
        unsafe { id.write(new) };
    }
    // CREATE_SUSPENDED
    if flags & 4 == 0 {
        thread::with(new, |t| t.suspended = 0);
    }
    handle
}
/// In itself; no program may begin a thread in another.
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn remote_thread(process: Word, attributes: *const u32, stack: Word, start: Word, parameter: Word, flags: u32, id: *mut u32) -> Word {
    if process != Word::MAX {
        set_error(files::error::ACCESS_DENIED);
        return 0;
    }
    create_thread(attributes, stack, start, parameter, flags, id)
}
pub extern "win64" fn exit_thread(code: u32) {
    fls_over();
    thread::end(code)
}
pub fn thread_of(handle: Word) -> Option<u32> {
    match object::get(handle).as_deref().map(|o| &o.kind) {
        Some(Kind::Thread(id)) => Some(*id),
        _ => {
            set_error(INVALID_HANDLE);
            None
        }
    }
}
pub extern "win64" fn thread_exit_code(handle: Word, to: *mut u32) -> u32 {
    let Some(id) = thread_of(handle) else { return 0 };
    // SAFETY: the program's.
    unsafe { to.write(thread::exit_code(id)) };
    1
}
pub extern "win64" fn resume_thread(handle: Word) -> u32 {
    let before = thread_of(handle).and_then(|id| {
        thread::with(id, |t| {
            let before = t.suspended;
            t.suspended = before.saturating_sub(1);
            before
        })
    });
    before.unwrap_or(u32::MAX)
}
pub extern "win64" fn suspend_thread(handle: Word) -> u32 {
    let Some(id) = thread_of(handle) else { return u32::MAX };
    let before = thread::with(id, |t| {
        t.suspended += 1;
        t.suspended - 1
    });
    if id == thread::id() {
        thread::give_turn();
    }
    before.unwrap_or(u32::MAX)
}
pub extern "win64" fn terminate_thread(handle: Word, code: u32) -> u32 {
    thread_of(handle).is_some_and(|id| thread::terminate(id, code)).into()
}
pub extern "win64" fn thread_id() -> u32 {
    thread::id()
}
pub extern "win64" fn thread_id_of(handle: Word) -> u32 {
    thread_of(handle).unwrap_or(0)
}
pub extern "win64" fn this_thread() -> Word {
    object::THIS_THREAD
}
pub extern "win64" fn give_turn() -> u32 {
    thread::give_turn();
    1
}
/// All threads have the same turns here, which a priority only asks to change.
pub extern "win64" fn thread_priority(handle: Word) -> u32 {
    if thread_of(handle).is_some() { 0 } else { 0x7fff_ffff }
}
pub extern "win64" fn set_thread_priority(handle: Word, _to: i32) -> u32 {
    thread_of(handle).is_some().into()
}
pub extern "win64" fn describe_thread(handle: Word, _text: *const u16) -> u32 {
    if thread_of(handle).is_some() { 0 } else { 0x8007_0006 }
}

// Storage of each thread's own.

static SLOTS: Global<Word> = Global::new(0);
const NO_SLOT: u32 = u32::MAX;

pub extern "win64" fn tls_alloc() -> u32 {
    let mut slots = SLOTS.get();
    let n = slots.trailing_ones();
    if n == 64 {
        set_error(NOT_ENOUGH_MEMORY);
        return NO_SLOT;
    }
    *slots |= 1 << n;
    thread::clear_slot(n as usize);
    n
}
pub extern "win64" fn tls_free(n: u32) -> u32 {
    let mut slots = SLOTS.get();
    let there = n < 64 && *slots >> n & 1 != 0;
    if there {
        *slots &= !(1 << n);
    }
    answer(there.then_some(()).ok_or(INVALID_PARAMETER))
}
pub extern "win64" fn tls_get(n: u32) -> Word {
    if n >= 64 {
        set_error(INVALID_PARAMETER);
        return 0;
    }
    set_error(0);
    // SAFETY: one of the 64 slots of this thread.
    unsafe { thread::slot(n as usize).read() }
}
pub extern "win64" fn tls_set(n: u32, value: Word) -> u32 {
    if n >= 64 {
        return answer(Err(INVALID_PARAMETER));
    }
    // SAFETY: as above.
    unsafe { thread::slot(n as usize).write(value) };
    1
}

/// `FlsAlloc`'s slots: a function to call when a thread ends, and what each
/// thread has in it.
struct Fiber {
    used: bool,
    over: Word,
    values: Vec<(u32, Word)>,
}
static FIBERS: Global<Vec<Fiber>> = Global::new(Vec::new());

pub extern "win64" fn fls_alloc(over: Word) -> u32 {
    let mut fibers = FIBERS.get();
    let fresh = Fiber { used: true, over, values: Vec::new() };
    match fibers.iter().position(|f| !f.used) {
        Some(n) => {
            fibers[n] = fresh;
            n as u32
        }
        None if fibers.len() < 128 => {
            fibers.push(fresh);
            fibers.len() as u32 - 1
        }
        None => {
            set_error(NOT_ENOUGH_MEMORY);
            NO_SLOT
        }
    }
}
/// Tell the function of a slot about each value that goes.
fn tell_over(over: Word, values: Vec<(u32, Word)>) {
    if over != 0 {
        // SAFETY: the program said that this is a function of this kind.
        let over: extern "win64" fn(Word) = unsafe { core::mem::transmute(over) };
        values.into_iter().filter(|&(_, value)| value != 0).for_each(|(_, value)| over(value));
    }
}
pub extern "win64" fn fls_free(n: u32) -> u32 {
    let gone = {
        let mut fibers = FIBERS.get();
        fibers.get_mut(n as usize).filter(|f| f.used).map(|f| {
            f.used = false;
            (f.over, core::mem::take(&mut f.values))
        })
    };
    let there = gone.is_some();
    if let Some((over, values)) = gone {
        tell_over(over, values);
    }
    answer(there.then_some(()).ok_or(INVALID_PARAMETER))
}
pub extern "win64" fn fls_get(n: u32) -> Word {
    let fibers = FIBERS.get();
    let Some(fiber) = fibers.get(n as usize).filter(|f| f.used) else {
        set_error(INVALID_PARAMETER);
        return 0;
    };
    set_error(0);
    let me = thread::id();
    fiber.values.iter().find(|(id, _)| *id == me).map_or(0, |&(_, value)| value)
}
pub extern "win64" fn fls_set(n: u32, value: Word) -> u32 {
    let mut fibers = FIBERS.get();
    let Some(fiber) = fibers.get_mut(n as usize).filter(|f| f.used) else {
        return answer(Err(INVALID_PARAMETER));
    };
    let me = thread::id();
    match fiber.values.iter_mut().find(|(id, _)| *id == me) {
        Some(there) => there.1 = value,
        None => fiber.values.push((me, value)),
    }
    1
}
/// The running thread ends: its values go.
pub fn fls_over() {
    let me = thread::id();
    let count = FIBERS.get().len();
    for n in 0..count {
        let (over, value) = {
            let mut fibers = FIBERS.get();
            let fiber = &mut fibers[n];
            let at = fiber.values.iter().position(|(id, _)| *id == me);
            (fiber.over, at.map(|at| fiber.values.swap_remove(at)))
        };
        tell_over(over, value.into_iter().collect());
    }
}

// Lists that several threads change: only one runs at a time here.

pub extern "win64" fn list_new(head: *mut [Word; 2]) {
    // SAFETY: the program's.
    unsafe { head.write([0, 0]) }
}
pub extern "win64" fn list_push(head: *mut [Word; 2], entry: *mut Word) -> Word {
    // SAFETY: the program's: the head is a count and the first entry.
    unsafe {
        let [count, first] = head.read();
        entry.write(first);
        head.write([count + 1, entry as Word]);
        first
    }
}
pub extern "win64" fn list_pop(head: *mut [Word; 2]) -> Word {
    // SAFETY: as above.
    unsafe {
        let [count, first] = head.read();
        if first != 0 {
            head.write([count - 1, (first as *const Word).read()]);
        }
        first
    }
}
pub extern "win64" fn list_take(head: *mut [Word; 2]) -> Word {
    // SAFETY: as above.
    unsafe {
        let [_, first] = head.read();
        head.write([0, 0]);
        first
    }
}
pub extern "win64" fn list_count(head: *const [Word; 2]) -> u16 {
    // SAFETY: as above.
    unsafe { head.read()[0] as u16 }
}

// The program, and others.

pub extern "win64" fn exit(code: u32) {
    process::exit(code)
}
pub extern "win64" fn terminate_process(handle: Word, code: u32) -> u32 {
    let object = object::get(handle);
    let Some(Kind::Process(child)) = object.as_deref().map(|o| &o.kind) else { return answer(Err(INVALID_HANDLE)) };
    if child.pid == wolfos::pid() {
        process::end(code);
    }
    answer(process::terminate(child, code).then_some(()).ok_or(ACCESS_DENIED))
}
pub extern "win64" fn process_id() -> u32 {
    wolfos::pid() as u32
}
pub extern "win64" fn process_id_of(handle: Word) -> u32 {
    match object::get(handle).as_deref().map(|o| &o.kind) {
        Some(Kind::Process(child)) => child.pid as u32,
        _ => {
            set_error(INVALID_HANDLE);
            0
        }
    }
}
pub extern "win64" fn this_process() -> Word {
    object::THIS_PROCESS
}
pub extern "win64" fn exit_code(handle: Word, to: *mut u32) -> u32 {
    process::pump();
    let object = object::get(handle);
    let Some(Kind::Process(child)) = object.as_deref().map(|o| &o.kind) else { return answer(Err(INVALID_HANDLE)) };
    // SAFETY: the program's.
    unsafe { to.write(child.exit.get().unwrap_or(259)) };
    1
}

/// Where STARTUPINFO has them.
const FLAGS_AT: usize = either(0x3c, 0x2c);
const HANDLES_AT: usize = either(0x50, 0x38);
/// STARTUPINFO: its flags and the three handles.
fn startup(info: *const u8) -> (u32, [Word; 3]) {
    // SAFETY: the program's: 104 bytes, or 68.
    unsafe {
        let handle = |at: usize| info.add(at).cast::<Word>().read_unaligned();
        (info.add(FLAGS_AT).cast::<u32>().read_unaligned(), [0, 1, 2].map(|n| handle(HANDLES_AT + n * WORD)))
    }
}

struct Asked {
    program: Option<String>,
    command: Option<String>,
    environment: Option<Vec<(String, String)>>,
    folder: Option<String>,
}

/// PROCESS_INFORMATION
#[repr(C)]
pub struct Started {
    process: Word,
    thread: Word,
    pid: u32,
    thread_id: u32,
}
as_large!(Started: 16, 24);
fn create_process(asked: Asked, attributes: [*const u32; 2], inherit: u32, flags: u32, info: *const u8, to: *mut Started) -> u32 {
    // CREATE_SUSPENDED: nobody could let its thread go, or change it before.
    if flags & 4 != 0 {
        return answer(Err(NOT_SUPPORTED));
    }
    let Some(command) = asked.command.or_else(|| asked.program.as_ref().map(|p| alloc::format!("\"{p}\""))) else {
        return answer(Err(INVALID_PARAMETER));
    };
    let (told, handles) = startup(info);
    // STARTF_USESTDHANDLES: only those that are passed on; otherwise it writes
    // where this program does.
    let standard = if told & 0x100 != 0 {
        handles.map(|h| object::get(h).filter(|_| inherit != 0 && object::inherits(h) == Some(true)))
    } else {
        core::array::from_fn(|n| object::get(process::standard(n)))
    };
    let start = Start {
        // CREATE_NEW_PROCESS_GROUP; else as this one.
        deaf: flags & 0x200 != 0 || console::is_deaf(),
        program: asked.program.as_deref(),
        command: &command,
        folder: asked.folder.as_deref(),
        environment: asked.environment,
        standard,
    };
    let child = match process::start(start) {
        Ok(child) => child,
        Err(code) => return answer(Err(code)),
    };
    let pid = child.pid as u32;
    let object = Object::new(Kind::Process(child));
    let process = object::add(object.clone(), passed_on(attributes[0]));
    // Its thread is another program's; it ends when the program does.
    let thread = object::add(object, passed_on(attributes[1]));
    // SAFETY: the program's.
    unsafe { to.write(Started { process, thread, pid, thread_id: pid * 0x1000 + 4 }) };
    1
}

fn lines(all: impl Iterator<Item = String>) -> Vec<(String, String)> {
    all.filter_map(|line| {
        // `=C:=...` are names too.
        let at = line.char_indices().skip(1).find(|(_, c)| *c == '=')?.0;
        Some((String::from(&line[..at]), String::from(&line[at + 1..])))
    })
    .collect()
}
fn environment_block(at: *const u8, wide: bool) -> Option<Vec<(String, String)>> {
    if at.is_null() {
        return None;
    }
    let mut from = at;
    Some(lines(core::iter::from_fn(|| {
        let text = if wide {
            let units = text::units(from.cast());
            from = from.wrapping_add((units.len() + 1) * 2);
            String::from_utf16_lossy(&units)
        } else {
            let bytes = text::bytes(from);
            from = from.wrapping_add(bytes.len() + 1);
            String::from_utf8_lossy(&bytes).into_owned()
        };
        (!text.is_empty()).then_some(text)
    })))
}

#[allow(clippy::too_many_arguments)]
pub extern "win64" fn create_process_w(
    program: *const u16, command: *const u16, process: *const u32, thread: *const u32, inherit: u32, flags: u32,
    environment: *const u8, folder: *const u16, info: *const u8, to: *mut Started,
) -> u32 {
    let environment = environment_block(environment, flags & 0x400 != 0);
    let asked = Asked { program: maybe_wide(program), command: maybe_wide(command), environment, folder: maybe_wide(folder) };
    create_process(asked, [process, thread], inherit, flags, info, to)
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn create_process_a(
    program: *const u8, command: *const u8, process: *const u32, thread: *const u32, inherit: u32, flags: u32,
    environment: *const u8, folder: *const u8, info: *const u8, to: *mut Started,
) -> u32 {
    let environment = environment_block(environment, flags & 0x400 != 0);
    let asked = Asked { program: maybe_narrow(program), command: maybe_narrow(command), environment, folder: maybe_narrow(folder) };
    create_process(asked, [process, thread], inherit, flags, info, to)
}

/// STARTUPINFO of this program: no title, no window, its three handles.
pub extern "win64" fn startup_info(to: *mut u8) {
    // SAFETY: the program's: 104 bytes, or 68.
    unsafe {
        to.write_bytes(0, either(104, 68));
        to.cast::<u32>().write_unaligned(either(104, 68));
        to.add(FLAGS_AT).cast::<u32>().write_unaligned(0x100);
        for n in 0..3 {
            to.add(HANDLES_AT + n * WORD).cast::<Word>().write_unaligned(process::standard(n));
        }
    }
}

/// The command line: made once, as a program may keep the address.
fn command_line(wide: bool) -> Word {
    static MADE: Global<[Word; 2]> = Global::new([0; 2]);
    let mut made = MADE.get();
    let at = &mut made[usize::from(wide)];
    if *at == 0 {
        let command = process::command();
        *at = if wide { block(&command.encode_utf16().chain([0]).collect::<Vec<u16>>()) } else { block(&[command.as_bytes(), &[0]].concat()) };
    }
    *at
}
/// A copy the program may give back with `LocalFree`.
fn block<T: Copy>(from: &[T]) -> Word {
    let at = memory::take(core::mem::size_of_val(from), 0);
    if at != 0 {
        // SAFETY: just taken, for so many.
        unsafe { (at as *mut T).copy_from_nonoverlapping(from.as_ptr(), from.len()) };
    }
    at
}
pub extern "win64" fn command_line_a() -> Word {
    command_line(false)
}
pub extern "win64" fn command_line_w() -> Word {
    command_line(true)
}

pub extern "win64" fn standard(which: i32) -> Word {
    match which {
        -12..=-10 => process::standard((-10 - which) as usize),
        _ => {
            set_error(INVALID_HANDLE);
            object::INVALID
        }
    }
}
pub extern "win64" fn set_standard(which: i32, handle: Word) -> u32 {
    if !(-12..=-10).contains(&which) {
        return answer(Err(INVALID_HANDLE));
    }
    process::set_standard((-10 - which) as usize, handle);
    1
}

/// `GetSystemTimes`: WolfOS tells programs nothing of others' time.
pub extern "win64" fn system_times(_idle: Word, _kernel: Word, _user: Word) -> u32 {
    answer(Err(NOT_SUPPORTED))
}
pub extern "win64" fn processors(_group: u16) -> u32 {
    process::processors()
}
/// There are no jobs around a program here.
pub extern "win64" fn job_information(_job: Word, _class: u32, _to: Word, _room: u32, _count: Word) -> u32 {
    answer(Err(ACCESS_DENIED))
}
pub extern "win64" fn create_job(_attributes: Word, name: *const u16) -> Word {
    sync::make(Kind::Job, maybe_wide(name), false)
}
pub extern "win64" fn not_supported<const N: usize>(_: Unread<N>) -> u32 {
    answer(Err(NOT_SUPPORTED))
}

// Objects threads wait for.

macro_rules! named {
    ($($wide:ident $narrow:ident ($($arg:ident: $kind:ty),*) $make:expr;)*) => {$(
        pub extern "win64" fn $wide(attributes: *const u32, $($arg: $kind,)* name: *const u16) -> Word {
            sync::make($make, maybe_wide(name), passed_on(attributes))
        }
        pub extern "win64" fn $narrow(attributes: *const u32, $($arg: $kind,)* name: *const u8) -> Word {
            sync::make($make, maybe_narrow(name), passed_on(attributes))
        }
    )*};
}
named! {
    event_w event_a (manual: u32, set: u32) sync::event(manual != 0, set != 0);
    mutex_w mutex_a (mine: u32) sync::mutex(mine != 0);
    semaphore_w semaphore_a (count: i32, most: i32) Kind::Semaphore { count: count.into(), most };
    timer_w timer_a (manual: u32) Kind::Timer { manual: manual != 0, at: thread::FOREVER.into(), every: 0.into(), set: false.into() };
}
/// `Create...Ex`: the flags after the name; bit 0 manual (or mine), 1 set.
pub extern "win64" fn event_ex_w(attributes: *const u32, name: *const u16, flags: u32, _access: u32) -> Word {
    event_w(attributes, flags & 1, flags >> 1 & 1, name)
}
pub extern "win64" fn mutex_ex_w(attributes: *const u32, name: *const u16, flags: u32, _access: u32) -> Word {
    mutex_w(attributes, flags & 1, name)
}
pub extern "win64" fn semaphore_ex_w(attributes: *const u32, count: i32, most: i32, name: *const u16, _flags: u32, _access: u32) -> Word {
    semaphore_w(attributes, count, most, name)
}
pub extern "win64" fn timer_ex_w(attributes: *const u32, name: *const u16, flags: u32, _access: u32) -> Word {
    timer_w(attributes, flags & 1, name)
}
pub extern "win64" fn open_event_w(_access: u32, inherit: u32, name: *const u16) -> Word {
    sync::open(maybe_wide(name), |kind| matches!(kind, Kind::Event { .. }), inherit != 0)
}
pub extern "win64" fn open_mutex_w(_access: u32, inherit: u32, name: *const u16) -> Word {
    sync::open(maybe_wide(name), |kind| matches!(kind, Kind::Mutex { .. }), inherit != 0)
}
pub extern "win64" fn open_semaphore_w(_access: u32, inherit: u32, name: *const u16) -> Word {
    sync::open(maybe_wide(name), |kind| matches!(kind, Kind::Semaphore { .. }), inherit != 0)
}
pub extern "win64" fn mapping_w(file: Word, attributes: *const u32, protect: u32, high: u32, low: u32, name: *const u16) -> Word {
    crate::io::mapping(file, protect, joined(low, high), maybe_wide(name), passed_on(attributes))
}
pub extern "win64" fn mapping_a(file: Word, attributes: *const u32, protect: u32, high: u32, low: u32, name: *const u8) -> Word {
    crate::io::mapping(file, protect, joined(low, high), maybe_narrow(name), passed_on(attributes))
}

// Libraries.

fn library(name: Option<String>, flags: u32) -> Word {
    let Some(name) = name.filter(|name| !name.is_empty()) else {
        set_error(INVALID_PARAMETER);
        return 0;
    };
    // LOAD_LIBRARY_AS_DATAFILE and its like: the file, not to be run.
    if flags & 0x62 != 0 {
        set_error(NOT_SUPPORTED);
        return 0;
    }
    match load::load(&name, None) {
        Ok(handle) => handle,
        Err(why) => {
            set_error(match why {
                load::Problem::NotFound(_) => MOD_NOT_FOUND,
                load::Problem::Memory => NOT_ENOUGH_MEMORY,
                load::Problem::File(..) => BAD_EXE,
            });
            0
        }
    }
}
pub extern "win64" fn library_w(name: *const u16) -> Word {
    library(maybe_wide(name), 0)
}
pub extern "win64" fn library_a(name: *const u8) -> Word {
    library(maybe_narrow(name), 0)
}
pub extern "win64" fn library_ex_w(name: *const u16, _file: Word, flags: u32) -> Word {
    library(maybe_wide(name), flags)
}
pub extern "win64" fn library_ex_a(name: *const u8, _file: Word, flags: u32) -> Word {
    library(maybe_narrow(name), flags)
}
pub extern "win64" fn free_library(handle: Word) -> u32 {
    answer(load::free(handle).then_some(()).ok_or(INVALID_HANDLE))
}
fn module(name: Option<String>) -> Word {
    let found = match name {
        None => Some(load::program()),
        Some(name) => load::handle(&name),
    };
    found.unwrap_or_else(|| {
        set_error(MOD_NOT_FOUND);
        0
    })
}
pub extern "win64" fn module_w(name: *const u16) -> Word {
    module(maybe_wide(name))
}
pub extern "win64" fn module_a(name: *const u8) -> Word {
    module(maybe_narrow(name))
}
/// Flags: 4 the name is an address in it, 2 it is not used more by this, 1 it
/// stays for good.
pub extern "win64" fn module_ex_w(flags: u32, name: *const u16, to: *mut Word) -> u32 {
    let handle = if flags & 4 != 0 { load::module_at(name as Word) } else { Some(module(maybe_wide(name))).filter(|&h| h != 0) };
    // SAFETY: the program's.
    unsafe { to.write(handle.unwrap_or(0)) };
    if let Some(handle) = handle.filter(|_| flags & 2 == 0) {
        load::used(handle);
    }
    answer(handle.map(drop).ok_or(MOD_NOT_FOUND))
}
pub extern "win64" fn function(library: Word, name: *const u8) -> Word {
    let library = if library == 0 { load::program() } else { library };
    let found = if (name as Word) < 0x1_0000 {
        load::find(library, Wanted::Number(name as u16))
    } else {
        load::find(library, Wanted::Name(&narrow(name)))
    };
    found.unwrap_or_else(|| {
        set_error(PROC_NOT_FOUND);
        0
    })
}
/// `GetModuleFileName`: cut off where there is no room.
/// `GetModuleFileNameEx`: only this program's own modules can be seen.
pub extern "win64" fn module_path_of_w(process: Word, handle: Word, to: *mut u16, room: u32) -> u32 {
    if process != Word::MAX {
        crate::thread::set_error(6);
        return 0;
    }
    module_path_w(handle, to, room)
}
pub extern "win64" fn module_path_w(handle: Word, to: *mut u16, room: u32) -> u32 {
    let units: Vec<u16> = load::path(handle).unwrap_or_default().encode_utf16().collect();
    cut(&units, 0, to, room)
}
pub extern "win64" fn module_path_a(handle: Word, to: *mut u8, room: u32) -> u32 {
    cut(load::path(handle).unwrap_or_default().as_bytes(), 0, to, room)
}
fn cut<T: Copy>(from: &[T], zero: T, to: *mut T, room: u32) -> u32 {
    if from.is_empty() || room == 0 {
        set_error(if from.is_empty() { INVALID_HANDLE } else { INSUFFICIENT_BUFFER });
        return 0;
    }
    let count = from.len().min(room as usize - 1);
    // SAFETY: the program says that there is so much room.
    unsafe {
        to.copy_from_nonoverlapping(from.as_ptr(), count);
        to.add(count).write(zero);
    }
    set_error(if count < from.len() { INSUFFICIENT_BUFFER } else { 0 });
    if count < from.len() { room } else { count as u32 }
}
pub extern "win64" fn image_base(at: Word, to: *mut Word) -> Word {
    let base = load::module_at(at).unwrap_or(0);
    // SAFETY: the program's.
    unsafe { to.write(base) };
    base
}

// The environment and folders.

pub extern "win64" fn variable_w(name: *const u16, to: *mut u16, room: u32) -> u32 {
    set_error(0);
    match process::variable(&wide(name)) {
        Some(value) => give_wide(&value, to, room as usize),
        None => {
            set_error(ENVVAR_NOT_FOUND);
            0
        }
    }
}
pub extern "win64" fn variable_a(name: *const u8, to: *mut u8, room: u32) -> u32 {
    set_error(0);
    match process::variable(&narrow(name)) {
        Some(value) => give_narrow(&value, to, room as usize),
        None => {
            set_error(ENVVAR_NOT_FOUND);
            0
        }
    }
}
pub extern "win64" fn set_variable_w(name: *const u16, value: *const u16) -> u32 {
    process::set_variable(&wide(name), maybe_wide(value).as_deref());
    1
}
pub extern "win64" fn set_variable_a(name: *const u8, value: *const u8) -> u32 {
    process::set_variable(&narrow(name), maybe_narrow(value).as_deref());
    1
}
fn all_variables() -> String {
    process::environment().iter().map(|(name, value)| alloc::format!("{name}={value}\0")).chain([String::from("\0")]).collect()
}
pub extern "win64" fn environment_w() -> Word {
    block(&all_variables().encode_utf16().collect::<Vec<u16>>())
}
pub extern "win64" fn environment_a() -> Word {
    block(all_variables().as_bytes())
}
pub extern "win64" fn free_environment(at: Word) -> u32 {
    memory::give(at);
    1
}
/// `%NAME%` for what is there; what is not stays as it is.
pub fn expand(from: &str) -> String {
    let mut whole = String::new();
    let mut rest = from;
    while let Some((before, after)) = rest.split_once('%') {
        whole += before;
        match after.split_once('%').and_then(|(name, after)| Some((process::variable(name)?, after))) {
            Some((value, after)) => {
                whole += &value;
                rest = after;
            }
            None => {
                whole.push('%');
                rest = after;
            }
        }
    }
    whole + rest
}
pub extern "win64" fn expand_w(from: *const u16, to: *mut u16, room: u32) -> u32 {
    let text = expand(&wide(from));
    let count = text.encode_utf16().count() as u32 + 1;
    give_wide(&text, to, room as usize);
    count
}

macro_rules! paths {
    ($($wide:ident $narrow:ident $text:expr;)*) => {$(
        pub extern "win64" fn $wide(room: u32, to: *mut u16) -> u32 {
            give_wide(&$text, to, room as usize)
        }
        pub extern "win64" fn $narrow(room: u32, to: *mut u8) -> u32 {
            give_narrow(&$text, to, room as usize)
        }
    )*};
}
paths! {
    current_w current_a files::current();
    temp_w temp_a temporary_folder();
}
fn temporary_folder() -> String {
    let folder = files::full(&process::variable("TMP").unwrap_or_else(|| String::from("C:\\tmp")));
    if files::info(&folder).is_err() {
        // Every Windows has one.
        let _ = files::make_folder(&folder);
    }
    alloc::format!("{}\\", folder.trim_end_matches('\\'))
}
macro_rules! fixed_paths {
    ($($wide:ident $narrow:ident $text:expr;)*) => {$(
        pub extern "win64" fn $wide(to: *mut u16, room: u32) -> u32 {
            give_wide($text, to, room as usize)
        }
        pub extern "win64" fn $narrow(to: *mut u8, room: u32) -> u32 {
            give_narrow($text, to, room as usize)
        }
    )*};
}
fixed_paths! {
    system_folder_w system_folder_a "C:\\Windows\\System32";
    windows_folder_w windows_folder_a "C:\\Windows";
}
pub extern "win64" fn temporary_name_w(folder: *const u16, prefix: *const u16, unique: u32, to: *mut u16) -> u32 {
    match crate::io::temporary(&wide(folder), &wide(prefix), unique) {
        Ok((n, path)) => {
            give_wide(&path, to, 260);
            n
        }
        Err(code) => answer(Err(code)),
    }
}
pub extern "win64" fn temporary_name_a(folder: *const u8, prefix: *const u8, unique: u32, to: *mut u8) -> u32 {
    match crate::io::temporary(&narrow(folder), &narrow(prefix), unique) {
        Ok((n, path)) => {
            give_narrow(&path, to, 260);
            n
        }
        Err(code) => answer(Err(code)),
    }
}

pub extern "win64" fn full_path_w(path: *const u16, room: u32, to: *mut u16, name: *mut Word) -> u32 {
    let full = files::full(&wide(path));
    let count = give_wide(&full, to, room as usize);
    if !name.is_null() && count < room {
        let at = full.rfind('\\').map_or(0, |at| at + 1);
        // SAFETY: the program's; inside what was just written.
        unsafe { name.write(if at == full.len() { 0 } else { to.add(full[..at].encode_utf16().count()) as Word }) };
    }
    count
}
pub extern "win64" fn full_path_a(path: *const u8, room: u32, to: *mut u8, name: *mut Word) -> u32 {
    let full = files::full(&narrow(path));
    let count = give_narrow(&full, to, room as usize);
    if !name.is_null() && count < room {
        let at = full.rfind('\\').map_or(0, |at| at + 1);
        // SAFETY: as above.
        unsafe { name.write(if at == full.len() { 0 } else { to.add(at) as Word }) };
    }
    count
}
/// `GetLongPathName` and `GetShortPathName`: there is one name for each file.
pub extern "win64" fn long_path_w(path: *const u16, to: *mut u16, room: u32) -> u32 {
    let full = files::full(&wide(path));
    if let Err(code) = files::info(&full) {
        return answer(Err(code));
    }
    give_wide(&files::spelled(&full), to, room as usize)
}
/// Bytes of the disk a path is on: all, and free.
pub fn room(path: Option<String>) -> Result<(u64, u64), u32> {
    files::info(&path.map_or_else(files::current, |path| files::full(&path)))?;
    wolfos::volume_room().map(|(all, free)| (all * 1024, free * 1024)).map_err(files::told)
}
/// Where the program wants to know.
fn tell<T>(to: *mut T, value: T) {
    if !to.is_null() {
        // SAFETY: the program's.
        unsafe { to.write_unaligned(value) }
    }
}
/// `GetDiskFreeSpaceExW`
pub extern "win64" fn room_ex_w(path: *const u16, mine: *mut u64, all: *mut u64, free: *mut u64) -> u32 {
    answer(room(maybe_wide(path)).map(|(most, left)| {
        tell(mine, left);
        tell(all, most);
        tell(free, left);
    }))
}
/// `GetDiskFreeSpaceW`: in clusters of eight sectors of 512 bytes.
fn clusters(path: Option<String>, to: [*mut u32; 4]) -> u32 {
    let clusters = |bytes: u64| u32::try_from(bytes / 4096).unwrap_or(u32::MAX);
    answer(room(path).map(|(most, left)| {
        for (to, value) in to.into_iter().zip([8, 512, clusters(left), clusters(most)]) {
            tell(to, value);
        }
    }))
}
pub extern "win64" fn room_w(path: *const u16, sectors: *mut u32, bytes: *mut u32, free: *mut u32, all: *mut u32) -> u32 {
    clusters(maybe_wide(path), [sectors, bytes, free, all])
}
pub extern "win64" fn room_a(path: *const u8, sectors: *mut u32, bytes: *mut u32, free: *mut u32, all: *mut u32) -> u32 {
    clusters(maybe_narrow(path), [sectors, bytes, free, all])
}
/// 3 a disk; 1 there is none.
fn drive(path: Option<String>) -> u32 {
    let full = path.map_or_else(files::current, |path| files::full(&path));
    if full.starts_with(['C', 'Z']) { 3 } else { 1 }
}
pub extern "win64" fn drive_w(path: *const u16) -> u32 {
    drive(maybe_wide(path))
}
pub extern "win64" fn drive_a(path: *const u8) -> u32 {
    drive(maybe_narrow(path))
}
pub extern "win64" fn drives() -> u32 {
    1 << 2 | 1 << 25
}

// The terminal.

pub extern "win64" fn set_terminal_page(page: u32) -> u32 {
    answer(if page == text::UTF8 { Ok(()) } else { Err(INVALID_PARAMETER) })
}
pub extern "win64" fn set_title(_title: Word) -> u32 {
    1
}
pub extern "win64" fn debug_a(text: *const u8) {
    println!("win: {}", narrow(text).trim_end());
}
pub extern "win64" fn debug_w(text: *const u16) {
    println!("win: {}", wide(text).trim_end());
}

// What this says it is: Windows 10, version 22H2.

pub const VERSION: [u32; 3] = [10, 0, 19045];
pub extern "win64" fn version() -> u32 {
    VERSION[0] | VERSION[1] << 8 | VERSION[2] << 16
}
/// OSVERSIONINFO, long or short; its first word says which.
pub extern "win64" fn version_ex(to: *mut u32) -> u32 {
    // SAFETY: the program's.
    unsafe {
        let bytes = to.read_unaligned() as usize;
        to.add(1).cast::<u8>().write_bytes(0, bytes.saturating_sub(4).min(280));
        for (n, value) in VERSION.into_iter().chain([2]).enumerate() {
            to.add(1 + n).write_unaligned(value);
        }
    }
    1
}
pub extern "win64" fn version_nt(to: *mut u32) -> u32 {
    version_ex(to);
    0
}
/// `VerSetConditionMask`: three bits for each kind of number.
pub extern "win64" fn version_mask(mask: u64, kind: u32, how: u8) -> u64 {
    (0..8).filter(|n| kind >> n & 1 != 0).fold(mask, |mask, n| mask | u64::from(how & 7) << (n * 3))
}
/// `VerifyVersionInfo`: major, minor and build one after the other.
pub extern "win64" fn verify_version(info: *const u32, kind: u32, mask: u64) -> u32 {
    let mut order = core::cmp::Ordering::Equal;
    let mut how = 0;
    for (bit, n) in [(1, 0usize), (0, 1), (2, 2)] {
        if kind >> bit & 1 == 0 || order.is_ne() {
            continue;
        }
        // SAFETY: the program's.
        order = VERSION[n].cmp(&unsafe { info.add(1 + n).read_unaligned() });
        how = how.max(mask >> (bit * 3) & 7);
    }
    let holds = match how {
        2 => order.is_gt(),
        3 => order.is_ge(),
        4 => order.is_lt(),
        5 => order.is_le(),
        _ => order.is_eq(),
    };
    answer(holds.then_some(()).ok_or(1150))
}
pub extern "win64" fn feature(which: u32) -> u32 {
    let (one, seven) = (cpuid(1, 0), cpuid(7, 0));
    match which {
        // MMX, SSE, time stamps, SSE2, no-execute, CMPXCHG16B...: all x86-64.
        2 | 3 | 6 | 8 | 9 | 10 | 12 | 14 => 1,
        13 => one.ecx & 1,
        17 => one.ecx >> 26 & 1,
        // Fast fail.
        23 => 1,
        36 => one.ecx >> 9 & 1,
        37 => one.ecx >> 19 & 1,
        38 => one.ecx >> 20 & 1,
        39 => one.ecx >> 28 & 1,
        40 => seven.ebx >> 5 & 1,
        _ => 0,
    }
}
pub extern "win64" fn no<const N: usize>(_: Unread<N>) -> u32 {
    0
}
pub extern "win64" fn yes() -> u32 {
    1
}
/// `IsWow64Process`: whether it is a 32-bit program, where 64-bit ones run too.
pub extern "win64" fn is_wow(_process: Word, to: *mut u32) -> u32 {
    // SAFETY: the program's.
    unsafe { to.write(either(0, 1)) };
    1
}
/// `GetNativeSystemInfo`: the machine as programs of 64 bits see it.
pub extern "win64" fn whole_system_info(to: *mut u8) {
    system_info(to);
    // SAFETY: as there.
    unsafe {
        to.cast::<u16>().write_unaligned(9);
        to.add(either(36, 24)).cast::<u32>().write_unaligned(8664);
    }
}
pub extern "win64" fn system_info(to: *mut u8) {
    let count = process::processors();
    // SAFETY: the program's SYSTEM_INFO: 48 bytes, or 36.
    unsafe {
        to.write_bytes(0, either(48, 36));
        to.cast::<u16>().write_unaligned(either(9, 0));
        for (at, value) in either([(4, 4096), (32, count), (36, 8664), (40, 0x1_0000)], [(4, 4096), (20, count), (24, 586), (28, 0x1_0000)]) {
            to.add(at).cast::<u32>().write_unaligned(value);
        }
        to.add(8).cast::<Word>().write_unaligned(0x1_0000);
        to.add(either(16, 12)).cast::<Word>().write_unaligned(crate::machine::HIGHEST);
        to.add(either(24, 16)).cast::<Word>().write_unaligned((1 << count) - 1);
    }
}
fn say_name(text: &str, to: *mut u16, room: *mut u32) -> u32 {
    // SAFETY: the program's: how much room there is, then how long it was.
    unsafe {
        let count = give_wide(text, to, room.read() as usize);
        let fits = count < room.read() || count == 0;
        room.write(count);
        fits.into()
    }
}
pub extern "win64" fn computer_name_w(to: *mut u16, room: *mut u32) -> u32 {
    say_name("WOLFOS", to, room)
}
pub extern "win64" fn user_name_a(to: *mut u8, room: *mut u32) -> u32 {
    let done = crate::text::give_narrow("wolf", to, crate::raw::get(room) as usize) < crate::raw::get(room);
    crate::raw::put(room, 5);
    done.into()
}
pub extern "win64" fn user_name_w(to: *mut u16, room: *mut u32) -> u32 {
    let done = say_name("wolf", to, room);
    // SAFETY: as above; this one counts the zero.
    unsafe { room.write(5) };
    done
}

// Language: English of the United States, whose rules programs expect least of.

const ENGLISH: u32 = 0x409;
pub extern "win64" fn language() -> u32 {
    ENGLISH
}
pub extern "win64" fn valid_language(which: u32, _flags: u32) -> u32 {
    matches!(which, ENGLISH | 0x400 | 0x800 | 0x7f).into()
}
pub extern "win64" fn valid_language_name(name: *const u16) -> u32 {
    let name = wide(name);
    (name.is_empty() || files::same_name(&name, "en-US")).into()
}
fn language_information(what: u32, to: *mut u16, room: i32) -> i32 {
    // LOCALE_RETURN_NUMBER
    let number = what & 0x2000_0000 != 0;
    let text = match what & 0xffff {
        0x01 => "0409",
        0x02 | 0x72 => "English (United States)",
        0x04 => "English",
        0x1001 => "English",
        0x06 => "United States",
        0x1002 => "United States",
        0x03 => "ENU",
        0x07 => "USA",
        0x05 | 0x5b => "1",
        0x0b | 0x1004 => "65001",
        0x0c => ",",
        0x0e => ".",
        0x0f => ",",
        0x10 => "3;0",
        0x11 => "2",
        0x14 => "$",
        0x15 => "USD",
        0x1d => "/",
        0x1e => ":",
        0x1f => "M/d/yyyy",
        0x20 => "dddd, MMMM d, yyyy",
        0x1003 => "h:mm:ss tt",
        0x28 => "AM",
        0x29 => "PM",
        0x59 => "en",
        0x5a => "US",
        0x5c => "en-US",
        _ => {
            set_error(INVALID_PARAMETER);
            return 0;
        }
    };
    let units: Vec<u16> = if number {
        let value: u32 = text.parse().unwrap_or(ENGLISH);
        alloc::vec![value as u16, (value >> 16) as u16]
    } else {
        text.encode_utf16().chain([0]).collect()
    };
    if room != 0 {
        if (room as usize) < units.len() {
            set_error(INSUFFICIENT_BUFFER);
            return 0;
        }
        // SAFETY: the program says that there is so much room.
        unsafe { to.copy_from_nonoverlapping(units.as_ptr(), units.len()) };
    }
    units.len() as i32
}
pub extern "win64" fn language_info_w(_language: u32, what: u32, to: *mut u16, room: i32) -> i32 {
    language_information(what, to, room)
}
pub extern "win64" fn language_info_ex(_language: Word, what: u32, to: *mut u16, room: i32) -> i32 {
    language_information(what, to, room)
}
pub extern "win64" fn language_name(to: *mut u16, room: i32) -> i32 {
    give_wide("en-US", to, room as usize) as i32 + 1
}
pub extern "win64" fn all_languages(each: extern "win64" fn(*const u16) -> u32, _flags: u32) -> u32 {
    let name: Vec<u16> = "00000409\0".encode_utf16().collect();
    each(name.as_ptr());
    1
}
pub extern "win64" fn map_w(_language: u32, flags: u32, from: *const u16, count: i32, to: *mut u16, room: i32) -> i32 {
    text::map(flags, from, count, to, room)
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn map_ex(_language: Word, flags: u32, from: *const u16, count: i32, to: *mut u16, room: i32, _version: Word, _zero: Word, _sort: Word) -> i32 {
    text::map(flags, from, count, to, room)
}
pub extern "win64" fn compare_w(_language: u32, flags: u32, a: *const u16, a_count: i32, b: *const u16, b_count: i32) -> i32 {
    text::compare(flags, a, a_count, b, b_count)
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn compare_ex(_language: Word, flags: u32, a: *const u16, a_count: i32, b: *const u16, b_count: i32, _version: Word, _zero: Word, _sort: Word) -> i32 {
    text::compare(flags, a, a_count, b, b_count)
}
pub extern "win64" fn compare_a(_language: u32, flags: u32, a: *const u8, a_count: i32, b: *const u8, b_count: i32) -> i32 {
    text::compare_narrow(flags, a, a_count, b, b_count)
}
/// `CompareStringOrdinal`: by the characters' numbers.
pub extern "win64" fn compare_ordinal(a: *const u16, a_count: i32, b: *const u16, b_count: i32, small: u32) -> i32 {
    let units = |at: *const u16, count: i32| match count {
        ..0 => text::units(at),
        // SAFETY: the program says that there are so many.
        count => (0..count as usize).map(|n| unsafe { at.add(n).read_unaligned() }).collect(),
    };
    let (a, b) = (units(a, a_count), units(b, b_count));
    let upper = |units: Vec<u16>| String::from_utf16_lossy(&units).to_uppercase();
    let order = if small != 0 { upper(a).cmp(&upper(b)) } else { a.cmp(&b) };
    order as i32 + 2
}

// Errors in words.

fn words(code: u32) -> Option<&'static str> {
    Some(match code {
        0 => "The operation completed successfully.",
        1 => "Incorrect function.",
        FILE_NOT_FOUND => "The system cannot find the file specified.",
        PATH_NOT_FOUND => "The system cannot find the path specified.",
        TOO_MANY_OPEN => "The system cannot open the file.",
        ACCESS_DENIED => "Access is denied.",
        INVALID_HANDLE => "The handle is invalid.",
        NOT_ENOUGH_MEMORY => "Not enough memory resources are available to process this command.",
        NO_MORE_FILES => "There are no more files.",
        SHARING_VIOLATION => "The process cannot access the file because it is being used by another process.",
        HANDLE_EOF => "Reached the end of the file.",
        NOT_SUPPORTED => "The request is not supported.",
        FILE_EXISTS => "The file exists.",
        INVALID_PARAMETER => "The parameter is incorrect.",
        BROKEN_PIPE => "The pipe has been ended.",
        DISK_FULL => "There is not enough space on the disk.",
        INSUFFICIENT_BUFFER => "The data area passed to a system call is too small.",
        INVALID_NAME => "The filename, directory name, or volume label syntax is incorrect.",
        MOD_NOT_FOUND => "The specified module could not be found.",
        PROC_NOT_FOUND => "The specified procedure could not be found.",
        DIR_NOT_EMPTY => "The directory is not empty.",
        ALREADY_EXISTS => "Cannot create a file when that file already exists.",
        BAD_EXE => "%1 is not a valid Win32 application.",
        ENVVAR_NOT_FOUND => "The system could not find the environment option that was entered.",
        NAME_TOO_LONG => "The filename or extension is too long.",
        FILE_TOO_LARGE => "The file size exceeds the limit allowed and cannot be saved.",
        NO_DATA => "The pipe is being closed.",
        WAIT_TIMEOUT => "The wait operation timed out.",
        267 => "The directory name is invalid.",
        995 => "The I/O operation has been aborted because of either a thread exit or an application request.",
        IO_INCOMPLETE => "Overlapped I/O event is not in a signaled state.",
        IO_PENDING => "Overlapped I/O operation is in progress.",
        IO_DEVICE => "The request could not be performed because of an I/O device error.",
        1150 => "The specified program requires a newer version of Windows.",
        _ => return None,
    })
}

/// `FormatMessage`: an error in words, or the program's own text. What is to be
/// put in (`%1`) is only offered for strings.
fn message(flags: u32, source: Option<String>, code: u32, arguments: Word, wide_text: bool) -> Result<String, u32> {
    let text = if flags & 0x400 != 0 {
        source.ok_or(INVALID_PARAMETER)?
    } else if flags & 0x1000 != 0 {
        String::from(words(code).ok_or(317u32)?) + "\r\n"
    } else {
        return Err(NOT_SUPPORTED);
    };
    if flags & 0x200 != 0 || !text.contains('%') {
        return Ok(text);
    }
    // FORMAT_MESSAGE_ARGUMENT_ARRAY, or a va_list: both are words in a row.
    let argument = |n: Word| {
        // SAFETY: the program says that there are as many as its text asks for.
        let at = unsafe { (arguments as *const Word).add(n as usize - 1).read_unaligned() };
        if wide_text { wide(at as *const u16) } else { narrow(at as *const u8) }
    };
    let mut whole = String::new();
    let mut rest = text.chars();
    while let Some(c) = rest.next() {
        if c != '%' {
            whole.push(c);
            continue;
        }
        match rest.next() {
            Some(n @ '1'..='9') if arguments != 0 => {
                if rest.as_str().starts_with('!') {
                    return Err(NOT_SUPPORTED);
                }
                whole += &argument(n.to_digit(10).unwrap_or(1).into());
            }
            Some('n') => whole += "\r\n",
            Some('0') => break,
            Some(other) => whole.push(other),
            None => {}
        }
    }
    Ok(whole)
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn message_w(flags: u32, source: *const u16, code: u32, _language: u32, to: *mut u16, room: u32, arguments: Word) -> u32 {
    let source = if flags & 0x400 != 0 { maybe_wide(source) } else { None };
    match message(flags, source, code, arguments, true) {
        Ok(text) => said(flags, &text.encode_utf16().collect::<Vec<u16>>(), 0, to, room),
        Err(code) => answer(Err(code)),
    }
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn message_a(flags: u32, source: *const u8, code: u32, _language: u32, to: *mut u8, room: u32, arguments: Word) -> u32 {
    let source = if flags & 0x400 != 0 { maybe_narrow(source) } else { None };
    match message(flags, source, code, arguments, false) {
        Ok(text) => said(flags, text.as_bytes(), 0, to, room),
        Err(code) => answer(Err(code)),
    }
}
fn said<T: Copy>(flags: u32, text: &[T], zero: T, to: *mut T, room: u32) -> u32 {
    // FORMAT_MESSAGE_ALLOCATE_BUFFER: `to` is where the address goes.
    if flags & 0x100 != 0 {
        let whole: Vec<T> = text.iter().copied().chain([zero]).collect();
        // SAFETY: the program's.
        unsafe { to.cast::<Word>().write_unaligned(block(&whole)) };
        return text.len() as u32;
    }
    if room as usize <= text.len() {
        set_error(INSUFFICIENT_BUFFER);
        return 0;
    }
    text::give(text, zero, to, room as usize)
}

// Strings, the old way.

pub extern "win64" fn length_a(at: *const u8) -> u32 {
    text::bytes(at).len() as u32
}
pub extern "win64" fn length_w(at: *const u16) -> u32 {
    text::units(at).len() as u32
}
pub extern "win64" fn compare_small_a(a: *const u8, b: *const u8) -> i32 {
    narrow(a).to_lowercase().cmp(&narrow(b).to_lowercase()) as i32
}
pub extern "win64" fn compare_small_w(a: *const u16, b: *const u16) -> i32 {
    wide(a).to_lowercase().cmp(&wide(b).to_lowercase()) as i32
}

macro_rules! older_texts {
    ($($type:ty, $read:path, $copy:ident $some:ident $append:ident $compare:ident;)*) => {$(
        pub extern "win64" fn $copy(to: *mut $type, from: *const $type) -> *mut $type {
            crate::raw::give(to, &$read(from));
            to
        }
        pub extern "win64" fn $some(to: *mut $type, from: *const $type, room: i32) -> *mut $type {
            crate::message::give_text(&$read(from), to, room.max(0) as usize);
            to
        }
        pub extern "win64" fn $append(to: *mut $type, from: *const $type) -> *mut $type {
            $copy(to.wrapping_add($read(to).len()), from);
            to
        }
        pub extern "win64" fn $compare(a: *const $type, b: *const $type) -> i32 {
            // As words are looked up: large letters only decide between same ones.
            let (a, b) = ($read(a), $read(b));
            let small = |t: &[$type]| t.iter().map(|&u| if (0x41..=0x5a).contains(&u) { u + 32 } else { u }).collect::<Vec<_>>();
            small(&a).cmp(&small(&b)).then_with(|| b.cmp(&a)) as i32
        }
    )*};
}
older_texts! {
    u16, text::units, copy_w copy_some_w append_w compare_text_w;
    u8, text::bytes, copy_a copy_some_a append_a compare_text_a;
}
/// `GetLocaleInfoA`
pub extern "win64" fn language_info_a(_language: u32, what: u32, to: *mut u8, room: i32) -> i32 {
    let mut wide_text = [0u16; 128];
    let count = language_information(what, wide_text.as_mut_ptr(), 128);
    if count == 0 {
        return 0;
    }
    // LOCALE_RETURN_NUMBER: four bytes and no text.
    let bytes: Vec<u8> = if what & 0x2000_0000 != 0 {
        wide_text[..2].iter().flat_map(|u| u.to_le_bytes()).collect()
    } else {
        text::wide(wide_text.as_ptr()).into_bytes().into_iter().chain([0]).collect()
    };
    if room == 0 {
        return bytes.len() as i32;
    }
    if (room as usize) < bytes.len() {
        set_error(INSUFFICIENT_BUFFER);
        return 0;
    }
    crate::raw::room(to, bytes.len()).copy_from_slice(&bytes);
    bytes.len() as i32
}
/// What is looked at in a folder is what it lists: names, sizes and dates.
fn watch(path: &str, deep: u32) -> Word {
    match files::info(&files::full(path)) {
        Ok(info) if info.folder => object::add(Object::new(Kind::Watch(object::Watch::new(files::full(path), deep != 0))), false),
        Ok(_) => {
            set_error(INVALID_PARAMETER);
            object::INVALID
        }
        Err(why) => {
            set_error(why);
            object::INVALID
        }
    }
}
pub extern "win64" fn watch_w(path: *const u16, deep: u32, _what: u32) -> Word {
    watch(&wide(path), deep)
}
pub extern "win64" fn watch_a(path: *const u8, deep: u32, _what: u32) -> Word {
    watch(&narrow(path), deep)
}
pub extern "win64" fn watch_on(handle: Word) -> u32 {
    match object::get(handle).as_deref().map(|o| &o.kind) {
        Some(Kind::Watch(watch)) => {
            watch.on();
            1
        }
        _ => answer(Err(INVALID_HANDLE)),
    }
}
pub extern "win64" fn watch_end(handle: Word) -> u32 {
    match object::get(handle).as_deref().map(|o| &o.kind) {
        Some(Kind::Watch(_)) => object::close(handle).into(),
        _ => answer(Err(INVALID_HANDLE)),
    }
}

pub extern "win64" fn scale(number: i32, by: i32, over: i32) -> i32 {
    if over == 0 {
        return -1;
    }
    let (product, over) = (i64::from(number) * i64::from(by), i64::from(over));
    let half = over.abs() / 2;
    let rounded = if (product < 0) == (over < 0) { product.abs() + half } else { -(product.abs() + half) };
    let whole = if rounded < 0 { -(-rounded / over.abs()) } else { rounded / over.abs() };
    i32::try_from(whole).unwrap_or(-1)
}

/// The object a thread may have that is only its number.
pub extern "win64" fn open_thread(_access: u32, inherit: u32, id: u32) -> Word {
    if thread::with(id, |_| ()).is_none() {
        set_error(INVALID_PARAMETER);
        return 0;
    }
    object::add(Object::new(Kind::Thread(id)), inherit != 0)
}
pub extern "win64" fn open_process(_access: u32, inherit: u32, id: u32) -> Word {
    if u64::from(id) != wolfos::pid() {
        set_error(ACCESS_DENIED);
        return 0;
    }
    object::add(Object::new(Kind::Process(process::this())), inherit != 0)
}

/// Whether two handles are of one object.
pub extern "win64" fn same_object(a: Word, b: Word) -> u32 {
    matches!((object::get(a), object::get(b)), (Some(a), Some(b)) if Rc::ptr_eq(&a, &b)).into()
}

/// Random bytes: `SystemFunction036`, `BCryptGenRandom` and `ProcessPrng`.
fn random(to: *mut u8, bytes: usize) -> bool {
    // SAFETY: the program says that there is so much room.
    let to = unsafe { core::slice::from_raw_parts_mut(to, bytes) };
    to.chunks_mut(256).all(|part| wolfos::random(part).is_ok())
}
pub extern "win64" fn random_bytes(to: *mut u8, bytes: u32) -> u8 {
    random(to, bytes as usize).into()
}
pub extern "win64" fn random_prng(to: *mut u8, bytes: Word) -> u32 {
    random(to, bytes as usize).into()
}
pub extern "win64" fn random_bcrypt(_with: Word, to: *mut u8, bytes: u32, _flags: u32) -> u32 {
    if random(to, bytes as usize) { 0 } else { 0xc000_0001 }
}

// Processors, and what WolfOS's volumes do not have.

pub extern "win64" fn affinity(_process: Word, ours: *mut Word, all: *mut Word) -> u32 {
    crate::raw::put(ours, wolfos::affinity() as Word);
    crate::raw::put(all, wolfos::affinity() as Word);
    1
}
/// `SetProcessAffinityMask`, for the program itself.
pub extern "win64" fn set_affinity(process: Word, mask: Word) -> u32 {
    if process != Word::MAX {
        set_error(NOT_SUPPORTED);
        return 0;
    }
    match wolfos::set_affinity(mask.into()) {
        Ok(_) => 1,
        Err(_) => {
            set_error(INVALID_PARAMETER);
            0
        }
    }
}
/// `SetThreadAffinityMask`: a program's threads share its processor, so none
/// can have one for itself. All of them is what it has already.
pub extern "win64" fn set_thread_affinity(_thread: Word, mask: Word) -> Word {
    let all = wolfos::affinity() as Word;
    if mask & all == all {
        return all;
    }
    set_error(NOT_SUPPORTED);
    0
}
/// `GetLargePageMinimum`: there are none.
pub extern "win64" fn no_large_pages() -> Word {
    0
}
/// `DeviceIoControl` and `CreateHardLink`, as a volume says that knows no such
/// thing: ERROR_INVALID_FUNCTION.
pub extern "win64" fn no_such_function<const N: usize>(_: Unread<N>) -> u32 {
    set_error(1);
    0
}
/// `FindFirstStreamW`: files have one stream, without a name.
pub extern "win64" fn no_streams<const N: usize>(_: Unread<N>) -> Word {
    set_error(INVALID_PARAMETER);
    Word::MAX
}
/// `SetFileApisToOEM`: both narrow alphabets are UTF-8.
pub extern "win64" fn same_alphabet() {}
pub extern "win64" fn drive_names(room: u32, to: *mut u16) -> u32 {
    let names: Vec<u16> = (0..26u8).filter(|n| drives() >> n & 1 != 0).flat_map(|n| [u16::from(b'A' + n), 58, 92, 0]).collect();
    let count = names.len() as u32;
    if room <= count {
        return count + 1;
    }
    crate::raw::give(to, &names);
    count
}
pub extern "win64" fn open_mapping_w(_access: u32, inherit: u32, name: *const u16) -> Word {
    sync::open(maybe_wide(name), |kind| matches!(kind, Kind::Mapping { .. }), inherit != 0)
}
