//! Threads: `pthread_*`, their variables, and what Apple's `dispatch` has to
//! wait with.

use alloc::vec::Vec;
use core::{
    arch::{asm, naked_asm},
    cell::{Cell, RefCell},
    mem::offset_of,
    ptr::{null, null_mut},
    sync::atomic::{AtomicU32, AtomicU64, Ordering::*},
};

use crate::{
    lock::{Lock, Shared, wait, wake},
    memory,
    raw::{get, maybe, put, room},
    signal,
    string::text_to,
    sys::{self, PAGE, plain, sys},
    time,
};
use wolfos_macho::abi::errno::{self, *};

type Start = extern "C" fn(*mut u8) -> *mut u8;
type End = extern "C" fn(*mut u8);

const KEYS: usize = 512;
const STACK: usize = 512 * 1024;
const LEAST: usize = 16 * 1024;

/// What this library keeps for a thread; `fs` has its address.
#[repr(C)]
pub struct Thread {
    me: *const Thread,
    /// Its copy of the program's variables for threads, once it used one.
    values: Cell<*mut u8>,
    pub errno: Cell<i32>,
    /// Linux sets it to 0 when the thread has ended.
    number: AtomicU32,
    start: Option<Start>,
    with: *mut u8,
    result: Cell<*mut u8>,
    /// 0 joinable, 1 ended, 2 nobody waits for it.
    state: AtomicU32,
    /// The mapping it lives in; none for the first.
    room: (*mut u8, usize),
    /// The highest address of its stack, and how much it has.
    stack: (usize, usize),
    keys: RefCell<[*mut u8; KEYS]>,
    ends: RefCell<Vec<(End, *mut u8)>>,
    name: RefCell<[u8; 64]>,
    /// What it holds that was thrown, the last first, and how many are on their way.
    pub caught: Cell<*mut u8>,
    pub thrown: Cell<u32>,
}

impl Thread {
    pub fn number(&self) -> u32 {
        self.number.load(Relaxed)
    }
    const fn new(me: *const Self, room: (*mut u8, usize), stack: (usize, usize)) -> Self {
        Self {
            me,
            values: Cell::new(null_mut()),
            errno: Cell::new(0),
            number: AtomicU32::new(0),
            start: None,
            with: null_mut(),
            result: Cell::new(null_mut()),
            state: AtomicU32::new(0),
            room,
            stack,
            keys: RefCell::new([null_mut(); KEYS]),
            ends: RefCell::new(Vec::new()),
            name: RefCell::new([0; 64]),
            caught: Cell::new(null_mut()),
            thrown: Cell::new(0),
        }
    }
}

pub fn me() -> &'static Thread {
    let at: *const Thread;
    // SAFETY: `first` and `run` see to it that `fs` has it, and it stays as
    // long as the thread runs.
    unsafe {
        asm!("mov {}, fs:[0]", out(reg) at, options(nostack, readonly, preserves_flags));
        &*at
    }
}

/// The first thread, before anything else runs. `top` is where its stack is.
pub fn first(top: usize) {
    let Some(at) = sys::map(size_of::<Thread>().next_multiple_of(PAGE)) else { sys::leave(126) };
    let at: *mut Thread = at.cast();
    put(at, Thread::new(at, (null_mut(), 0), (top, 4 << 20)));
    // Where `fs` points; Linux knows it as 0x1002.
    if sys!(158, 0x1002, at).is_err() {
        sys::leave(126);
    }
    renumber();
}
/// Its number, at the begin and in the copy of a process.
pub fn renumber() {
    me().number.store(sys!(186).unwrap_or(1) as u32, Relaxed);
}

#[unsafe(naked)]
extern "C" fn clone(flags: u64, stack: usize, number: *const AtomicU32, ends: *const AtomicU32, own: *const Thread) -> i64 {
    naked_asm!(
        "mov r10, rcx", "mov eax, 56", "syscall", "test rax, rax", "jnz 2f",
        "xor ebp, ebp", "call {run}", "ud2",
        "2: ret", run = sym run
    )
}
extern "C" fn run() -> ! {
    let me = me();
    let result = match me.start {
        Some(start) => start(me.with),
        None => null_mut(),
    };
    pthread_exit(result)
}

pub extern "C" fn pthread_create(to: *mut *const Thread, attributes: *const u64, start: Start, with: *mut u8) -> i32 {
    let (size, detached) = if attributes.is_null() { (STACK, false) } else { (get(attributes.wrapping_add(1)) as usize, get(attributes.wrapping_add(2)) == 2) };
    let own = size_of::<Thread>().next_multiple_of(PAGE);
    let stack = size.max(LEAST).next_multiple_of(PAGE);
    // A page that nothing may touch, the stack, and what is kept of it.
    let all = PAGE + stack + own;
    let Some(room) = sys::map(all) else { return EAGAIN };
    let _ = sys!(10, room, PAGE, 0);
    let top = room as usize + PAGE + stack;
    let at = top as *mut Thread;
    put(at, Thread { start: Some(start), with, state: AtomicU32::new(if detached { 2 } else { 0 }), ..Thread::new(at, (room, all), (top, stack)) });
    // SAFETY: it was made just now, and stays until it is joined.
    let thread = unsafe { &*at };
    // It may have ended, and be gone, before `clone` is back.
    put(to, at);
    // Memory, files and signals together, a thread; `fs`, its number at both
    // ends.
    let answer = clone(0x3d_0f00, top, &thread.number, &thread.number, at);
    if answer < 0 {
        sys::unmap(room, all);
        return EAGAIN;
    }
    0
}

pub extern "C" fn pthread_exit(result: *mut u8) -> ! {
    let me = me();
    me.result.set(result);
    run_ends();
    for _ in 0..4 {
        let mut again = false;
        for key in 0..KEYS {
            let value = me.keys.borrow()[key];
            if value.is_null() {
                continue;
            }
            me.keys.borrow_mut()[key] = null_mut();
            let end = KEY_ENDS.take().get(key).copied().flatten().flatten();
            if let Some(end) = end {
                end(value);
                again = true;
            }
        }
        if !again {
            break;
        }
    }
    memory::free(me.values.replace(null_mut()));
    drop(me.ends.take());
    if me.state.swap(1, AcqRel) == 2 && !me.room.0.is_null() {
        // Nobody waits: it takes its own stack away, and says nothing after.
        let _ = sys!(218, 0);
        signal::block_all();
        // SAFETY: nothing is on the stack after this that is still needed.
        unsafe {
            asm!("syscall", "xor edi, edi", "mov eax, 60", "syscall", "ud2", in("rax") 11u64, in("rdi") me.room.0, in("rsi") me.room.1, options(noreturn, nostack))
        }
    }
    loop {
        let _ = sys!(60, 0);
    }
}

fn thread<'a>(at: *const Thread) -> &'a Thread {
    // SAFETY: the program has it from `pthread_create` or `pthread_self`, and
    // has not joined it yet.
    unsafe { &*at }
}

pub extern "C" fn pthread_join(at: *const Thread, to: *mut *mut u8) -> i32 {
    let other = thread(at);
    if core::ptr::eq(at, me()) {
        return EDEADLK;
    }
    if other.state.load(Acquire) == 2 {
        return EINVAL;
    }
    // Linux wakes who waits for this word as for any, not only this process.
    loop {
        let number = other.number.load(Acquire);
        if number == 0 {
            break;
        }
        let _ = sys!(202, other.number.as_ptr(), 0, number, 0);
    }
    maybe(to, other.result.get());
    sys::unmap(other.room.0, other.room.1);
    0
}
pub extern "C" fn pthread_detach(at: *const Thread) -> i32 {
    let other = thread(at);
    match other.state.compare_exchange(0, 2, AcqRel, Acquire) {
        Ok(_) => 0,
        Err(1) => pthread_join(at, null_mut()),
        Err(_) => EINVAL,
    }
}
pub extern "C" fn pthread_self() -> *const Thread {
    me()
}
pub extern "C" fn pthread_equal(a: *const Thread, b: *const Thread) -> i32 {
    i32::from(core::ptr::eq(a, b))
}
pub extern "C" fn pthread_main_np() -> i32 {
    i32::from(me().room.0.is_null())
}
pub extern "C" fn pthread_threadid_np(at: *const Thread, to: *mut u64) -> i32 {
    put(to, if at.is_null() { me() } else { thread(at) }.number().into());
    0
}
pub extern "C" fn pthread_mach_thread_np(at: *const Thread) -> u32 {
    thread(at).number()
}
pub extern "C" fn pthread_get_stackaddr_np(at: *const Thread) -> usize {
    thread(at).stack.0
}
pub extern "C" fn pthread_get_stacksize_np(at: *const Thread) -> usize {
    thread(at).stack.1
}
pub extern "C" fn pthread_setname_np(name: *const u8) -> i32 {
    let text = crate::raw::text(name);
    if text.len() > 63 {
        return ENAMETOOLONG;
    }
    let mut own = me().name.borrow_mut();
    own.fill(0);
    own[..text.len()].copy_from_slice(text);
    0
}
pub extern "C" fn pthread_getname_np(at: *const Thread, to: *mut u8, size: usize) -> i32 {
    let name = *thread(at).name.borrow();
    text_to(to, size, name.split(|&b| b == 0).next().unwrap_or(&[]))
}
pub extern "C" fn sched_yield() -> i32 {
    sys::told(sys!(24)) as i32
}
/// The process is over when its first thread is, which `exit` sees to.
pub extern "C" fn pthread_kill(at: *const Thread, number: i32) -> i32 {
    let Some(linux) = signal::to_linux(number) else { return EINVAL };
    plain(sys!(234, sys!(39).unwrap_or(0), thread(at).number(), linux))
}

/// What a thread is made with: a mark, the size of its stack, and whether
/// somebody waits for it.
pub extern "C" fn pthread_attr_init(at: *mut u64) -> i32 {
    put(at, 0x5448_5241);
    put(at.wrapping_add(1), STACK as u64);
    put(at.wrapping_add(2), 1);
    0
}
pub extern "C" fn pthread_attr_destroy(at: *mut u64) -> i32 {
    put(at, 0);
    0
}
pub extern "C" fn pthread_attr_setstacksize(at: *mut u64, size: usize) -> i32 {
    if size < LEAST || !size.is_multiple_of(PAGE) {
        return EINVAL;
    }
    put(at.wrapping_add(1), size as u64);
    0
}
pub extern "C" fn pthread_attr_getstacksize(at: *const u64, to: *mut u64) -> i32 {
    put(to, get(at.wrapping_add(1)));
    0
}
pub extern "C" fn pthread_attr_setdetachstate(at: *mut u64, state: i32) -> i32 {
    if !matches!(state, 1 | 2) {
        return EINVAL;
    }
    put(at.wrapping_add(2), state as u64);
    0
}
pub extern "C" fn pthread_attr_getdetachstate(at: *const u64, to: *mut i32) -> i32 {
    put(to, get(at.wrapping_add(2)) as i32);
    0
}

/// `pthread_mutex_t`; one of zeros but for its mark is as good as a made one.
#[repr(C)]
pub struct Mutex {
    mark: AtomicU64,
    lock: Lock,
    owner: AtomicU32,
    count: AtomicU32,
    /// 0 plain, 1 checks for mistakes, 2 its owner may shut it again.
    kind: AtomicU32,
}
const MUTEX: u64 = 0x4d55_5458;
fn mutex<'a>(at: *const Mutex) -> &'a Mutex {
    // SAFETY: the program has one there.
    unsafe { &*at }
}
impl Mutex {
    fn kind(&self) -> u32 {
        match self.mark.load(Relaxed) {
            0x32aa_aba1 => 1,
            0x32aa_aba2 => 2,
            _ => self.kind.load(Relaxed),
        }
    }
    /// Whether it is this thread's already, and what to say then.
    fn mine(&self) -> Option<i32> {
        if self.owner.load(Relaxed) != me().number() {
            return None;
        }
        match self.kind() {
            1 => Some(EDEADLK),
            2 => {
                self.count.fetch_add(1, Relaxed);
                Some(0)
            }
            _ => None,
        }
    }
    fn shut(&self) -> i32 {
        if let Some(answer) = self.mine() {
            return answer;
        }
        self.lock.shut();
        self.owner.store(me().number(), Relaxed);
        0
    }
    fn open(&self) -> i32 {
        if self.kind() != 0 && self.owner.load(Relaxed) != me().number() {
            return EPERM;
        }
        if self.count.load(Relaxed) != 0 {
            self.count.fetch_sub(1, Relaxed);
            return 0;
        }
        self.owner.store(0, Relaxed);
        self.lock.open();
        0
    }
}
pub extern "C" fn pthread_mutex_init(at: *mut Mutex, attributes: *const u64) -> i32 {
    let kind = if attributes.is_null() { 0 } else { get(attributes.wrapping_add(1)) as u32 };
    put(at, Mutex { mark: AtomicU64::new(MUTEX), lock: Lock::new(), owner: AtomicU32::new(0), count: AtomicU32::new(0), kind: AtomicU32::new(kind) });
    0
}
pub extern "C" fn pthread_mutex_destroy(at: *const Mutex) -> i32 {
    if mutex(at).owner.load(Relaxed) != 0 {
        return EBUSY;
    }
    mutex(at).mark.store(0, Relaxed);
    0
}
pub extern "C" fn pthread_mutex_lock(at: *const Mutex) -> i32 {
    mutex(at).shut()
}
pub extern "C" fn pthread_mutex_trylock(at: *const Mutex) -> i32 {
    let mutex = mutex(at);
    if mutex.kind() == 2
        && let Some(answer) = mutex.mine()
    {
        return answer;
    }
    if !mutex.lock.attempt() {
        return EBUSY;
    }
    mutex.owner.store(me().number(), Relaxed);
    0
}
pub extern "C" fn pthread_mutex_unlock(at: *const Mutex) -> i32 {
    mutex(at).open()
}
pub extern "C" fn pthread_mutexattr_init(at: *mut u64) -> i32 {
    put(at, 0x4d54_5841);
    put(at.wrapping_add(1), 0);
    0
}
pub extern "C" fn pthread_mutexattr_destroy(at: *mut u64) -> i32 {
    put(at, 0);
    0
}
pub extern "C" fn pthread_mutexattr_settype(at: *mut u64, kind: i32) -> i32 {
    if !(0..=2).contains(&kind) {
        return EINVAL;
    }
    put(at.wrapping_add(1), kind as u64);
    0
}
pub extern "C" fn pthread_mutexattr_gettype(at: *const u64, to: *mut i32) -> i32 {
    put(to, get(at.wrapping_add(1)) as i32);
    0
}

/// `os_unfair_lock` is no more than a word.
pub extern "C" fn os_unfair_lock_lock(at: *mut u32) {
    Lock::at(at).shut();
}
pub extern "C" fn os_unfair_lock_unlock(at: *mut u32) {
    Lock::at(at).open();
}
pub extern "C" fn os_unfair_lock_trylock(at: *mut u32) -> bool {
    Lock::at(at).attempt()
}

/// `pthread_cond_t`: its mark, and how often it was told.
#[repr(C)]
pub struct Condition(u64, AtomicU32);
fn condition<'a>(at: *const Condition) -> &'a Condition {
    // SAFETY: the program has one there.
    unsafe { &*at }
}
pub extern "C" fn pthread_cond_init(at: *mut Condition, _: *const u8) -> i32 {
    put(at, Condition(0x434f_4e44, AtomicU32::new(0)));
    0
}
pub extern "C" fn pthread_cond_destroy(_: *mut Condition) -> i32 {
    0
}
pub extern "C" fn pthread_condattr_init(at: *mut u64) -> i32 {
    put(at, 0x434e_4441);
    0
}
pub extern "C" fn pthread_condattr_destroy(at: *mut u64) -> i32 {
    put(at, 0);
    0
}
pub extern "C" fn pthread_cond_signal(at: *const Condition) -> i32 {
    condition(at).1.fetch_add(1, Release);
    wake(&condition(at).1, 1);
    0
}
pub extern "C" fn pthread_cond_broadcast(at: *const Condition) -> i32 {
    condition(at).1.fetch_add(1, Release);
    wake(&condition(at).1, i32::MAX as u32);
    0
}
fn condition_wait(at: *const Condition, with: *const Mutex, most: Option<u64>) -> i32 {
    let (word, mutex) = (&condition(at).1, mutex(with));
    let told = word.load(Acquire);
    // However often it is shut, it is open while this waits.
    let count = mutex.count.swap(0, Relaxed);
    let answer = mutex.open();
    if answer != 0 {
        return answer;
    }
    let in_time = wait(word, told, most);
    mutex.lock.shut();
    mutex.owner.store(me().number(), Relaxed);
    mutex.count.store(count, Relaxed);
    if in_time { 0 } else { ETIMEDOUT }
}
pub extern "C" fn pthread_cond_wait(at: *const Condition, with: *const Mutex) -> i32 {
    condition_wait(at, with, None)
}
pub extern "C" fn pthread_cond_timedwait(at: *const Condition, with: *const Mutex, until: *const [i64; 2]) -> i32 {
    let until = get(until);
    condition_wait(at, with, Some(time::nanoseconds(until).saturating_sub(time::now(0))))
}
pub extern "C" fn pthread_cond_timedwait_relative_np(at: *const Condition, with: *const Mutex, most: *const [i64; 2]) -> i32 {
    condition_wait(at, with, Some(time::nanoseconds(get(most))))
}

/// `pthread_rwlock_t`: its mark, and how many read; the highest bit when one
/// writes.
#[repr(C)]
pub struct ReadWrite(u64, AtomicU32);
const WRITES: u32 = 1 << 31;
fn read_write<'a>(at: *const ReadWrite) -> &'a AtomicU32 {
    // SAFETY: the program has one there.
    unsafe { &(*at).1 }
}
pub extern "C" fn pthread_rwlock_init(at: *mut ReadWrite, _: *const u8) -> i32 {
    put(at, ReadWrite(0x5257_4c4b, AtomicU32::new(0)));
    0
}
pub extern "C" fn pthread_rwlock_destroy(at: *mut ReadWrite) -> i32 {
    if read_write(at).load(Relaxed) == 0 { 0 } else { EBUSY }
}
pub extern "C" fn pthread_rwlock_tryrdlock(at: *const ReadWrite) -> i32 {
    match read_write(at).try_update(Acquire, Relaxed, |n| (n & WRITES == 0).then_some(n + 1)) {
        Ok(_) => 0,
        Err(_) => EBUSY,
    }
}
pub extern "C" fn pthread_rwlock_trywrlock(at: *const ReadWrite) -> i32 {
    if read_write(at).compare_exchange(0, WRITES, Acquire, Relaxed).is_ok() { 0 } else { EBUSY }
}
pub extern "C" fn pthread_rwlock_rdlock(at: *const ReadWrite) -> i32 {
    while pthread_rwlock_tryrdlock(at) != 0 {
        wait(read_write(at), WRITES, None);
    }
    0
}
pub extern "C" fn pthread_rwlock_wrlock(at: *const ReadWrite) -> i32 {
    while pthread_rwlock_trywrlock(at) != 0 {
        let now = read_write(at).load(Relaxed);
        if now != 0 {
            wait(read_write(at), now, None);
        }
    }
    0
}
pub extern "C" fn pthread_rwlock_unlock(at: *const ReadWrite) -> i32 {
    let word = read_write(at);
    let was = word.try_update(Release, Relaxed, |n| if n == WRITES { Some(0) } else { n.checked_sub(1) });
    match was {
        Ok(_) => {
            // Some wait for any change, so all are to look again.
            wake(word, i32::MAX as u32);
            0
        }
        Err(_) => EPERM,
    }
}

/// `pthread_once_t`: its mark, and 1 while it is done, 2 when it is.
#[repr(C)]
pub struct OnceFlag(u64, AtomicU32);
pub extern "C" fn pthread_once(at: *const OnceFlag, what: extern "C" fn()) -> i32 {
    // SAFETY: the program has one there.
    let state = unsafe { &(*at).1 };
    loop {
        match state.compare_exchange(0, 1, Acquire, Acquire) {
            Ok(_) => {
                what();
                state.store(2, Release);
                wake(state, i32::MAX as u32);
                return 0;
            }
            Err(2) => return 0,
            Err(now) => {
                wait(state, now, None);
            }
        }
    }
}
pub extern "C" fn dispatch_once_f(at: *mut u64, with: *mut u8, what: End) {
    // SAFETY: the program has a word there; one who finds all its bits set
    // knows without asking that it is done.
    let state = unsafe { &*at.cast::<AtomicU32>() };
    loop {
        match state.compare_exchange(0, 1, Acquire, Acquire) {
            Ok(_) => {
                what(with);
                // SAFETY: as above, all of the word.
                unsafe { &*at.cast::<AtomicU64>() }.store(u64::MAX, Release);
                wake(state, i32::MAX as u32);
                return;
            }
            Err(u32::MAX) => return,
            Err(now) => {
                wait(state, now, None);
            }
        }
    }
}

/// For each key in use, what to do with a value when its thread ends.
static KEY_ENDS: Shared<Vec<Option<Option<End>>>> = Shared::new(Vec::new());

pub extern "C" fn pthread_key_create(to: *mut u64, end: Option<End>) -> i32 {
    let mut keys = KEY_ENDS.take();
    let at = keys.iter().position(Option::is_none).unwrap_or(keys.len());
    if at == KEYS {
        return EAGAIN;
    }
    if at == keys.len() {
        keys.push(None);
    }
    keys[at] = Some(end);
    put(to, at as u64);
    0
}
pub extern "C" fn pthread_key_delete(key: u64) -> i32 {
    match KEY_ENDS.take().get_mut(key as usize).filter(|k| k.is_some()) {
        Some(known) => {
            *known = None;
            0
        }
        None => EINVAL,
    }
}
pub extern "C" fn pthread_getspecific(key: u64) -> *mut u8 {
    me().keys.borrow().get(key as usize).copied().unwrap_or(null_mut())
}
pub extern "C" fn pthread_setspecific(key: u64, value: *mut u8) -> i32 {
    match me().keys.borrow_mut().get_mut(key as usize) {
        Some(place) => {
            *place = value;
            0
        }
        None => EINVAL,
    }
}

/// What to do before a thread's variables go.
pub extern "C" fn _tlv_atexit(end: End, with: *mut u8) {
    me().ends.borrow_mut().push((end, with));
}
/// The last said is the first done.
pub fn run_ends() {
    loop {
        let next = me().ends.borrow_mut().pop();
        let Some((end, with)) = next else { return };
        end(with);
    }
}

/// Where a thread's variable is. The compiler calls it with the variable's
/// description in `rdi`, and has other things in all registers but `rax`.
#[unsafe(naked)]
pub extern "C" fn _tlv_bootstrap() {
    naked_asm!(
        "mov rax, fs:[{values}]", "test rax, rax", "jz 2f", "add rax, [rdi + 16]", "ret",
        "2:", "push rbp", "mov rbp, rsp", "push rdi", "push rsi", "push rdx", "push rcx", "push r8", "push r9", "push r10", "push r11",
        "sub rsp, 512", "fxsave64 [rsp]", "call {make}", "fxrstor64 [rsp]", "add rsp, 512",
        "pop r11", "pop r10", "pop r9", "pop r8", "pop rcx", "pop rdx", "pop rsi", "pop rdi", "pop rbp", "add rax, [rdi + 16]", "ret",
        values = const offset_of!(Thread, values), make = sym make_values
    )
}
extern "C" fn make_values() -> *mut u8 {
    let program = crate::load::PROGRAM.get();
    let (first, zeros) = program.values;
    let Some(block) = memory::aligned(64, first.len() + zeros) else { crate::stop("there is not enough memory") };
    let all = room(block, first.len() + zeros);
    all[..first.len()].copy_from_slice(first);
    all[first.len()..].fill(0);
    me().values.set(block);
    block
}

/// `dispatch_semaphore_t`: how often one may go on, and who else knows it.
pub struct Semaphore {
    value: AtomicU32,
    waits: AtomicU32,
    known: AtomicU32,
}
fn semaphore<'a>(at: *const Semaphore) -> &'a Semaphore {
    // SAFETY: the program has it from `dispatch_semaphore_create`.
    unsafe { &*at }
}
pub extern "C" fn dispatch_semaphore_create(value: i64) -> *const Semaphore {
    let Ok(value) = u32::try_from(value) else { return null() };
    let at: *mut Semaphore = memory::malloc(size_of::<Semaphore>()).cast();
    if !at.is_null() {
        put(at, Semaphore { value: AtomicU32::new(value), waits: AtomicU32::new(0), known: AtomicU32::new(1) });
    }
    at
}
/// Whether it woke one.
pub extern "C" fn dispatch_semaphore_signal(at: *const Semaphore) -> i64 {
    let semaphore = semaphore(at);
    semaphore.value.fetch_add(1, Release);
    if semaphore.waits.load(SeqCst) == 0 { 0 } else { wake(&semaphore.value, 1) as i64 }
}
/// `until` is a time of `dispatch_time`; not 0 if it is over.
pub extern "C" fn dispatch_semaphore_wait(at: *const Semaphore, until: u64) -> i64 {
    let semaphore = semaphore(at);
    loop {
        if semaphore.value.try_update(Acquire, Relaxed, |n| n.checked_sub(1)).is_ok() {
            return 0;
        }
        let most = match until {
            u64::MAX => None,
            0 => return i64::from(errno::EAGAIN),
            until => match until.checked_sub(time::now(1)).filter(|&left| left != 0) {
                Some(left) => Some(left),
                None => return i64::from(errno::EAGAIN),
            },
        };
        semaphore.waits.fetch_add(1, SeqCst);
        wait(&semaphore.value, 0, most);
        semaphore.waits.fetch_sub(1, SeqCst);
    }
}
pub extern "C" fn dispatch_retain(at: *const Semaphore) {
    semaphore(at).known.fetch_add(1, Relaxed);
}
pub extern "C" fn dispatch_release(at: *mut Semaphore) {
    if semaphore(at).known.fetch_sub(1, AcqRel) == 1 {
        memory::free(at.cast());
    }
}
/// A time so far from another, or from now if that is 0.
pub extern "C" fn dispatch_time(from: u64, by: i64) -> u64 {
    match from {
        u64::MAX => u64::MAX,
        0 => time::now(1).saturating_add_signed(by).max(1),
        from => from.saturating_add_signed(by).max(1),
    }
}
