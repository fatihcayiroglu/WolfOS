//! `real.exe`: what the first real programs for Windows needed besides what the
//! other tests ask for (ADR-0573, ADR-0574): pages that are kept free, fibers,
//! locks, calls into threads, large blocks and files, digests, a pool of threads
//! and sums of colours. It ends with 0, or with 1 if a check failed, which it names.
#![no_std]
#![no_main]

use core::ffi::c_void;
use core::fmt::Write;
use core::mem::{size_of, transmute, zeroed};
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering::SeqCst};

type Handle = *mut c_void;
type Thread = extern "system" fn(usize) -> u32;

#[repr(C)]
struct About {
    base: usize,
    whole: usize,
    first: u32,
    #[cfg(target_pointer_width = "64")]
    part: u32,
    size: usize,
    state: u32,
    protect: u32,
    kind: u32,
    #[cfg(target_pointer_width = "64")]
    end: u32,
}
#[repr(C)]
struct Fault {
    code: u32,
    flags: u32,
    next: usize,
    at: usize,
    count: u32,
    words: [usize; 15],
}
#[repr(C)]
struct Raised {
    record: *const Fault,
    context: *mut c_void,
}
#[repr(C)]
struct Entry {
    size: u32,
    uses: u32,
    process: u32,
    heap: usize,
    module: u32,
    threads: u32,
    parent: u32,
    class: i32,
    flags: u32,
    name: [u16; 260],
}
#[repr(C)]
struct Parts {
    size: u32,
    scheme: *mut u16,
    scheme_room: u32,
    kind: i32,
    host: *mut u16,
    host_room: u32,
    port: u16,
    user: *mut u16,
    user_room: u32,
    password: *mut u16,
    password_room: u32,
    path: *mut u16,
    path_room: u32,
    more: *mut u16,
    more_room: u32,
}
#[repr(C)]
struct Message {
    window: Handle,
    what: u32,
    w: usize,
    l: isize,
    time: u32,
    at: [i32; 2],
}

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn AcquireSRWLockExclusive(lock: *mut usize);
    fn AddVectoredExceptionHandler(first: u32, call: extern "system" fn(*const Raised) -> i32) -> Handle;
    fn CloseHandle(handle: Handle) -> i32;
    fn CloseThreadpoolWork(work: Handle);
    fn ConvertThreadToFiber(with: usize) -> Handle;
    fn CreateFiber(stack: usize, call: extern "system" fn(usize), with: usize) -> Handle;
    fn CreateFileW(name: *const u16, access: u32, share: u32, security: usize, how: u32, flags: u32, like: Handle) -> Handle;
    fn CreateThread(security: usize, stack: usize, call: Thread, with: usize, flags: u32, id: *mut u32) -> Handle;
    fn CreateThreadpoolWork(call: extern "system" fn(Handle, usize, Handle), with: usize, about: usize) -> Handle;
    fn CreateToolhelp32Snapshot(what: u32, process: u32) -> Handle;
    fn DeleteFiber(fiber: Handle);
    fn DeleteFileW(name: *const u16) -> i32;
    fn ExitProcess(status: u32) -> !;
    fn ExitThread(status: u32) -> !;
    fn GetCurrentProcessId() -> u32;
    fn GetCurrentThreadId() -> u32;
    fn GetExitCodeThread(thread: Handle, to: *mut u32) -> i32;
    fn GetFileSizeEx(file: Handle, to: *mut i64) -> i32;
    fn GetLastError() -> u32;
    fn GetProcessHeap() -> Handle;
    fn GetStdHandle(which: u32) -> Handle;
    fn GetSystemTimeAsFileTime(to: *mut u64);
    #[cfg(target_arch = "x86_64")]
    fn GetThreadContext(thread: Handle, to: *mut c_void) -> i32;
    fn HeapAlloc(heap: Handle, flags: u32, size: usize) -> *mut u8;
    fn HeapFree(heap: Handle, flags: u32, at: *mut u8) -> i32;
    fn Process32FirstW(snapshot: Handle, to: *mut Entry) -> i32;
    fn Process32NextW(snapshot: Handle, to: *mut Entry) -> i32;
    fn QueueUserAPC(call: extern "system" fn(usize), thread: Handle, with: usize) -> u32;
    fn ReadFile(file: Handle, to: *mut u8, most: u32, count: *mut u32, overlapped: usize) -> i32;
    fn ReleaseSRWLockExclusive(lock: *mut usize);
    fn ResumeThread(thread: Handle) -> u32;
    fn SetFilePointerEx(file: Handle, to: i64, is: *mut i64, from: u32) -> i32;
    fn SleepConditionVariableSRW(condition: *mut usize, lock: *mut usize, milliseconds: u32, flags: u32) -> i32;
    fn SleepEx(milliseconds: u32, alertable: i32) -> u32;
    fn SubmitThreadpoolWork(work: Handle);
    #[cfg(target_arch = "x86_64")]
    fn SuspendThread(thread: Handle) -> u32;
    fn SwitchToFiber(fiber: Handle);
    fn VirtualAlloc(at: usize, size: usize, how: u32, protect: u32) -> *mut u8;
    fn VirtualFree(at: *mut u8, size: usize, how: u32) -> i32;
    fn VirtualProtect(at: *mut u8, size: usize, to: u32, were: *mut u32) -> i32;
    fn VirtualQuery(at: *const u8, to: *mut About, size: usize) -> usize;
    fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
    fn WaitForThreadpoolWorkCallbacks(work: Handle, cancel: i32);
    fn WakeAllConditionVariable(condition: *mut usize);
    fn WriteFile(file: Handle, from: *const u8, count: u32, written: *mut u32, overlapped: usize) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "ntdll", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "ntdll", kind = "raw-dylib"))]
unsafe extern "system" {
    fn NtAllocateVirtualMemory(process: isize, at: *mut usize, zeros: usize, size: *mut usize, how: u32, protect: u32) -> i32;
    fn NtFreeVirtualMemory(process: isize, at: *mut usize, size: *mut usize, how: u32) -> i32;
    fn NtQuerySystemTime(to: *mut u64) -> i32;
    fn RtlGetNtVersionNumbers(major: *mut u32, minor: *mut u32, build: *mut u32);
    fn RtlNtStatusToDosError(status: i32) -> u32;
}
#[cfg_attr(target_arch = "x86", link(name = "advapi32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "advapi32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn CryptAcquireContextW(to: *mut usize, container: usize, provider: usize, kind: u32, flags: u32) -> i32;
    fn CryptCreateHash(provider: usize, kind: u32, key: usize, flags: u32, to: *mut usize) -> i32;
    fn CryptDestroyHash(hash: usize) -> i32;
    fn CryptGenRandom(provider: usize, count: u32, to: *mut u8) -> i32;
    fn CryptGetHashParam(hash: usize, what: u32, to: *mut u8, room: *mut u32, flags: u32) -> i32;
    fn CryptHashData(hash: usize, from: *const u8, count: u32, flags: u32) -> i32;
    fn CryptReleaseContext(provider: usize, flags: u32) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "user32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn CallNextHookEx(hook: Handle, code: i32, w: usize, l: isize) -> isize;
    fn CreateWindowExW(
        ex: u32, class: *const u16, name: *const u16, style: u32, x: i32, y: i32, wide: i32, high: i32, parent: isize, menu: usize, module: usize, with: usize,
    ) -> Handle;
    fn DestroyWindow(window: Handle) -> i32;
    fn PeekMessageW(to: *mut Message, window: Handle, first: u32, last: u32, flags: u32) -> i32;
    fn SendMessageW(window: Handle, what: u32, w: usize, l: isize) -> isize;
    fn SetWindowsHookExW(kind: i32, call: extern "system" fn(i32, usize, isize) -> isize, module: usize, thread: u32) -> Handle;
    fn UnhookWindowsHookEx(hook: Handle) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "shlwapi", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "shlwapi", kind = "raw-dylib"))]
unsafe extern "system" {
    fn ColorHLSToRGB(hue: u16, light: u16, full: u16) -> u32;
    fn ColorRGBToHLS(colour: u32, hue: *mut u16, light: *mut u16, full: *mut u16);
}
#[cfg_attr(target_arch = "x86", link(name = "wininet", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "wininet", kind = "raw-dylib"))]
unsafe extern "system" {
    fn InternetCrackUrlW(url: *const u16, length: u32, flags: u32, to: *mut Parts) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "oleaut32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "oleaut32", kind = "raw-dylib"))]
unsafe extern "system" {
    #[link_ordinal(411)]
    fn SafeArrayCreateVector(kind: u16, low: i32, count: u32) -> Handle;
    #[link_ordinal(16)]
    fn SafeArrayDestroy(array: Handle) -> i32;
    #[link_ordinal(25)]
    fn SafeArrayGetElement(array: Handle, numbers: *const i32, to: *mut c_void) -> i32;
    #[link_ordinal(26)]
    fn SafeArrayPutElement(array: Handle, numbers: *const i32, from: *const c_void) -> i32;
    #[link_ordinal(19)]
    fn SafeArrayGetUBound(array: Handle, dimension: u32, to: *mut i32) -> i32;
}
#[link(name = "msvcrt", kind = "raw-dylib")]
unsafe extern "C" {
    // Rust has the first underscore of a name for x86 taken off.
    #[cfg_attr(target_arch = "x86", link_name = "__resetstkoflw")]
    fn _resetstkoflw() -> i32;
    fn wcsftime(to: *mut u16, room: usize, format: *const u16, tm: *const [i32; 9]) -> usize;
}
#[link(name = "vcruntime140", kind = "raw-dylib")]
unsafe extern "C" {
    fn memcmp(one: *const c_void, other: *const c_void, count: usize) -> i32;
    #[allow(dead_code, reason = "the core library calls it")]
    fn memcpy(to: *mut c_void, from: *const c_void, count: usize) -> *mut c_void;
    #[allow(dead_code, reason = "the core library calls it")]
    fn memset(to: *mut c_void, value: i32, count: usize) -> *mut c_void;
}
/// `core` names it in functions a panic would unwind; here a panic ends all.
#[unsafe(no_mangle)]
extern "system" fn __CxxFrameHandler3() -> ! {
    // SAFETY: ends the process.
    unsafe { ExitProcess(102) }
}
#[unsafe(no_mangle)]
static _fltused: i32 = 0;

struct Out;
impl Write for Out {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        let mut written = 0;
        // SAFETY: the text is there while it is written.
        unsafe { WriteFile(GetStdHandle(-11i32 as u32), text.as_ptr(), text.len() as u32, &mut written, 0) };
        Ok(())
    }
}
#[panic_handler]
fn panicked(info: &core::panic::PanicInfo<'_>) -> ! {
    let _ = writeln!(Out, "real: {info}");
    // SAFETY: always there.
    unsafe { ExitProcess(101) }
}
static FAILED: AtomicU32 = AtomicU32::new(0);
#[track_caller]
fn check(what: &str, is: bool) {
    if !is {
        FAILED.fetch_add(1, SeqCst);
        // SAFETY: always there.
        let _ = writeln!(Out, "real: line {}: {what} (error {})", core::panic::Location::caller().line(), unsafe { GetLastError() });
    }
}
/// UTF-16 with a zero after it.
fn wide<const N: usize>(text: &str) -> [u16; N] {
    let mut to = [0; N];
    text.encode_utf16().zip(&mut to[..N - 1]).for_each(|(unit, to)| *to = unit);
    to
}
fn units(text: &[u16], is: &str) -> bool {
    text.iter().copied().take_while(|&unit| unit != 0).eq(is.encode_utf16())
}

const RESERVE: u32 = 0x2000;
const COMMIT: u32 = 0x1000;
const RELEASE: u32 = 0x8000;
const NO_ACCESS: u32 = 1;
const READ_WRITE: u32 = 4;
const ALL: u32 = 0x40;
const GUARD: u32 = 0x100;
const PAGE: usize = 0x1000;

/// Where a fault is expected, and which one came: what is there gets readable.
static EXPECTED: AtomicUsize = AtomicUsize::new(0);
static CAME: AtomicU32 = AtomicU32::new(0);
extern "system" fn faulted(raised: *const Raised) -> i32 {
    // SAFETY: Windows says what was raised.
    let fault = unsafe { &*(*raised).record };
    if fault.code == 0xc000_00fd {
        // No stack is left to go on with: the thread ends here.
        CAME.store(fault.code, SeqCst);
        // SAFETY: ends this thread.
        unsafe { ExitThread(7) }
    }
    let expected = EXPECTED.load(SeqCst);
    if expected == 0 || fault.count < 2 || fault.words[1] / PAGE != expected / PAGE {
        return 0;
    }
    CAME.store(fault.code, SeqCst);
    let mut were = 0;
    // SAFETY: a page of this program's.
    unsafe { VirtualProtect(expected as *mut u8, PAGE, READ_WRITE, &mut were) };
    -1
}
/// The fault that comes of reading there.
fn read(at: *const u8) -> u32 {
    CAME.store(0, SeqCst);
    EXPECTED.store(at as usize, SeqCst);
    // SAFETY: `faulted` makes it readable.
    unsafe { at.read_volatile() };
    EXPECTED.store(0, SeqCst);
    CAME.load(SeqCst)
}

fn pages() {
    // SAFETY: only what was asked for is touched.
    unsafe {
        let size = if cfg!(target_pointer_width = "64") { 4 << 30 } else { 64 << 20 };
        let all = VirtualAlloc(0, size, RESERVE, NO_ACCESS);
        check("much is kept free", !all.is_null());
        let middle = all.add(size / 2);
        check("some of it is taken", VirtualAlloc(middle as usize, 3 * PAGE, COMMIT, READ_WRITE) == middle);
        middle.write_volatile(7);
        let mut about: About = zeroed();
        check("asking", VirtualQuery(middle, &mut about, size_of::<About>()) == size_of::<About>());
        check("what is taken", about.state == COMMIT && about.size == 3 * PAGE && about.whole == all as usize && about.protect == READ_WRITE);
        VirtualQuery(all, &mut about, size_of::<About>());
        check("what is not", about.state == RESERVE && about.size == size / 2 && about.first == NO_ACCESS && about.base == all as usize && about.kind == 0x2_0000);
        let mut were = 0;
        check("closing a page", VirtualProtect(middle, PAGE, NO_ACCESS, &mut were) == 1 && were == READ_WRITE);
        check("a closed page", read(middle) == 0xc000_0005 && middle.read_volatile() == 7);
        check("guarding a page", VirtualProtect(middle.add(PAGE), PAGE, READ_WRITE | GUARD, &mut were) == 1);
        check("a guarded page", read(middle.add(PAGE)) == 0x8000_0001 && read(middle.add(PAGE)) == 0);
        check("giving it back", VirtualFree(all, 0, RELEASE) == 1);
        // Written and run by turns, as programs that make code do.
        let code = VirtualAlloc(0, PAGE, RESERVE | COMMIT, ALL);
        for value in [42u32, 43] {
            // mov eax, value; ret
            code.write_volatile(0xb8);
            code.add(1).cast::<u32>().write_unaligned(value);
            code.add(5).write_volatile(0xc3);
            let call: extern "system" fn() -> u32 = transmute(code);
            check("made code", call() == value);
        }
        VirtualFree(code, 0, RELEASE);
        let (mut at, mut count) = (0, 0x1_0000);
        check("Nt takes", NtAllocateVirtualMemory(-1, &mut at, 0, &mut count, RESERVE | COMMIT, READ_WRITE) == 0 && at != 0);
        (at as *mut u8).write_volatile(1);
        count = 0;
        check("Nt gives", NtFreeVirtualMemory(-1, &mut at, &mut count, RELEASE) == 0);
        check("no access", RtlNtStatusToDosError(0xc000_0022u32 as i32) == 5);
    }
}
/// More than the 16 MiB one request to WolfOS once had.
fn large() {
    const SIZE: usize = 48 << 20;
    // SAFETY: only what was asked for is touched.
    unsafe {
        for _ in 0..3 {
            let block = VirtualAlloc(0, SIZE, RESERVE | COMMIT, READ_WRITE);
            check("a large block", !block.is_null());
            for n in 0..48 {
                block.add(n << 20).cast::<usize>().write_volatile(n);
            }
            check("holds what is written", (0..48).all(|n| block.add(n << 20).cast::<usize>().read_volatile() == n) && block.add(SIZE - 1).read_volatile() == 0);
            check("and goes", VirtualFree(block, 0, RELEASE) == 1);
        }
        let heap = GetProcessHeap();
        let block = HeapAlloc(heap, 8, SIZE);
        check("a heap's large block", !block.is_null() && block.add(SIZE - 1).read_volatile() == 0);
        check("goes too", HeapFree(heap, 0, block) == 1);
    }
}

extern "system" fn deep(with: usize) -> u32 {
    #[inline(never)]
    fn down(n: usize) -> usize {
        if n == usize::MAX {
            return 0;
        }
        let room = core::hint::black_box([n; 256]);
        down(n + 1) + room[n % 256]
    }
    down(with) as u32
}
fn overflow() {
    // SAFETY: the thread ends by itself.
    unsafe {
        CAME.store(0, SeqCst);
        let mut code = 0;
        let thread = CreateThread(0, 0, deep, 1, 0, null_mut());
        check("a thread without end", WaitForSingleObject(thread, 20_000) == 0 && GetExitCodeThread(thread, &mut code) == 1);
        check("uses up its stack", CAME.load(SeqCst) == 0xc000_00fd && code == 7);
        CloseHandle(thread);
        check("this one is whole", _resetstkoflw() == 0);
    }
}

static FIRST: AtomicUsize = AtomicUsize::new(0);
static STEPS: AtomicU32 = AtomicU32::new(0);
extern "system" fn fiber(with: usize) {
    loop {
        STEPS.fetch_add(with as u32, SeqCst);
        // SAFETY: the one that made this.
        unsafe { SwitchToFiber(FIRST.load(SeqCst) as Handle) };
    }
}
fn fibers() {
    // SAFETY: fibers made here.
    unsafe {
        FIRST.store(ConvertThreadToFiber(0) as usize, SeqCst);
        let two = [CreateFiber(0x8000, fiber, 1), CreateFiber(0, fiber, 100)];
        check("two fibers", two.iter().all(|fiber| !fiber.is_null()));
        (0..6).for_each(|n| SwitchToFiber(two[n % 2]));
        check("take turns", STEPS.load(SeqCst) == 303);
        two.into_iter().for_each(|fiber| DeleteFiber(fiber));
    }
}

static mut LOCK: usize = 0;
static mut CONDITION: usize = 0;
static STAGE: AtomicU32 = AtomicU32::new(0);
extern "system" fn partner(_with: usize) -> u32 {
    // SAFETY: the lock and its condition.
    unsafe {
        for stage in 1..=50 {
            AcquireSRWLockExclusive(&raw mut LOCK);
            while STAGE.load(SeqCst) != stage * 2 - 1 {
                SleepConditionVariableSRW(&raw mut CONDITION, &raw mut LOCK, u32::MAX, 0);
            }
            STAGE.store(stage * 2, SeqCst);
            ReleaseSRWLockExclusive(&raw mut LOCK);
            WakeAllConditionVariable(&raw mut CONDITION);
        }
    }
    9
}
static CALLED: AtomicUsize = AtomicUsize::new(0);
extern "system" fn call_in(with: usize) {
    CALLED.fetch_add(with, SeqCst);
}
extern "system" fn alert(_with: usize) -> u32 {
    while CALLED.load(SeqCst) != 11 {
        // SAFETY: sleeps until it is called.
        unsafe { SleepEx(20_000, 1) };
    }
    5
}
#[cfg(target_arch = "x86_64")]
extern "system" fn spin(_with: usize) -> u32 {
    while STAGE.load(SeqCst) != 1000 {
        core::hint::spin_loop();
    }
    0
}
fn threads() {
    // SAFETY: the lock and its condition; threads that end.
    unsafe {
        let thread = CreateThread(0, 0, partner, 0, 0, null_mut());
        for stage in 1..=50 {
            AcquireSRWLockExclusive(&raw mut LOCK);
            STAGE.store(stage * 2 - 1, SeqCst);
            ReleaseSRWLockExclusive(&raw mut LOCK);
            WakeAllConditionVariable(&raw mut CONDITION);
            AcquireSRWLockExclusive(&raw mut LOCK);
            while STAGE.load(SeqCst) != stage * 2 {
                SleepConditionVariableSRW(&raw mut CONDITION, &raw mut LOCK, u32::MAX, 0);
            }
            ReleaseSRWLockExclusive(&raw mut LOCK);
        }
        check("two that wait for each other", WaitForSingleObject(thread, 20_000) == 0);
        CloseHandle(thread);
        let mut lock = 0;
        AcquireSRWLockExclusive(&mut lock);
        check("nobody wakes it", SleepConditionVariableSRW(&raw mut CONDITION, &mut lock, 30, 0) == 0 && GetLastError() == 1460);
        ReleaseSRWLockExclusive(&mut lock);
        // CREATE_SUSPENDED
        let thread = CreateThread(0, 0, alert, 0, 4, null_mut());
        check("calls wait", QueueUserAPC(call_in, thread, 5) != 0);
        ResumeThread(thread);
        SleepEx(50, 0);
        check("and wake", QueueUserAPC(call_in, thread, 6) != 0);
        let mut code = 0;
        check("and are made", WaitForSingleObject(thread, 20_000) == 0 && GetExitCodeThread(thread, &mut code) == 1 && code == 5);
        CloseHandle(thread);
        #[cfg(target_arch = "x86_64")]
        {
            #[repr(C, align(16))]
            struct Context([u64; 154]);
            let thread = CreateThread(0, 0, spin, 0, 0, null_mut());
            SleepEx(30, 0);
            check("stopping a thread", SuspendThread(thread) == 0);
            let mut context = Context([0; 154]);
            // CONTEXT_FULL at 0x30; the stack's end at 0x98, where it runs at 0xf8.
            context.0[6] = 0x10_000b;
            check("what it does", GetThreadContext(thread, (&raw mut context).cast()) == 1);
            let mut about: About = zeroed();
            VirtualQuery(context.0[0xf8 / 8] as *const u8, &mut about, size_of::<About>());
            check("runs code", about.state == COMMIT && about.protect & 0xf0 != 0);
            VirtualQuery(context.0[0x98 / 8] as *const u8, &mut about, size_of::<About>());
            check("has a stack", about.state == COMMIT && about.protect == READ_WRITE);
            STAGE.store(1000, SeqCst);
            check("goes on", ResumeThread(thread) == 1 && WaitForSingleObject(thread, 20_000) == 0);
            CloseHandle(thread);
        }
    }
}
static WORKED: AtomicUsize = AtomicUsize::new(0);
extern "system" fn work(_instance: Handle, with: usize, _work: Handle) {
    WORKED.fetch_add(with, SeqCst);
}
fn pool() {
    // SAFETY: work that is waited for.
    unsafe {
        let item = CreateThreadpoolWork(work, 3, 0);
        check("work", !item.is_null());
        (0..20).for_each(|_| SubmitThreadpoolWork(item));
        WaitForThreadpoolWorkCallbacks(item, 0);
        check("is done as often as asked", WORKED.load(SeqCst) == 60);
        CloseThreadpoolWork(item);
    }
}

fn system() {
    // SAFETY: records of this program's, and the page every program can read.
    unsafe {
        let mut entry: Entry = zeroed();
        entry.size = size_of::<Entry>() as u32;
        let all = CreateToolhelp32Snapshot(2, 0);
        let mut found = Process32FirstW(all, &mut entry) == 1;
        while found && entry.process != GetCurrentProcessId() {
            found = Process32NextW(all, &mut entry) == 1;
        }
        check("this program among all", found && units(&entry.name, "real.exe"));
        CloseHandle(all);
        let clock = 0x7ffe_0000 as *const u32;
        let word = |at: usize| clock.byte_add(at).read_volatile();
        let (mut before, mut after) = (0, 0);
        GetSystemTimeAsFileTime(&mut before);
        // Not older than what this thread was last told.
        let page = loop {
            let high = word(0x18);
            let low = word(0x14);
            if high == word(0x1c) {
                break u64::from(high) << 32 | u64::from(low);
            }
        };
        NtQuerySystemTime(&mut after);
        check("the time page", page + 20_000_000 > before && page <= after + 20_000_000 && before <= after);
        let (mut major, mut minor, mut build) = (0, 0, 0);
        RtlGetNtVersionNumbers(&mut major, &mut minor, &mut build);
        check("one version", (word(0x26c), word(0x270)) == (major, minor) && word(0x260) == build & 0xffff);
    }
}

fn files() {
    const SIZE: usize = 5 << 20;
    const STEP: usize = 1 << 16;
    let name: [u16; 16] = wide("large.bin");
    let byte = |at: usize| (at >> 8 ^ at >> 16 ^ at) as u8;
    // SAFETY: buffers as long as is said.
    unsafe {
        let file = CreateFileW(name.as_ptr(), 0x4000_0000, 0, 0, 2, 0x80, null_mut());
        let buffer = VirtualAlloc(0, STEP, RESERVE | COMMIT, READ_WRITE);
        let mut count = 0;
        let mut whole = 0;
        for start in (0..SIZE).step_by(STEP) {
            (0..STEP).for_each(|n| buffer.add(n).write(byte(start + n)));
            WriteFile(file, buffer, STEP as u32, &mut count, 0);
            whole += count as usize;
        }
        check("a large file", whole == SIZE && CloseHandle(file) == 1);
        let file = CreateFileW(name.as_ptr(), 0x8000_0000, 1, 0, 3, 0, null_mut());
        let mut size = 0;
        check("is as large", GetFileSizeEx(file, &mut size) == 1 && size == SIZE as i64);
        // There and back, and over where one part ends and the next begins.
        for at in [SIZE - 100, 0, (1 << 18) - 50, SIZE / 2 - 1, 3 * (1 << 20) - STEP / 2] {
            let most = STEP.min(SIZE - at);
            check("reading there", SetFilePointerEx(file, at as i64, null_mut(), 0) == 1 && ReadFile(file, buffer, STEP as u32, &mut count, 0) == 1);
            check("what was written", count as usize == most && (0..most).all(|n| buffer.add(n).read() == byte(at + n)));
        }
        check("its end", SetFilePointerEx(file, 0, null_mut(), 2) == 1 && ReadFile(file, buffer, 1, &mut count, 0) == 1 && count == 0);
        CloseHandle(file);
        check("goes", DeleteFileW(name.as_ptr()) == 1);
        VirtualFree(buffer, 0, RELEASE);
    }
}

fn digests() {
    const SHA: &[u8] = &[
        0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4,
        0x10, 0xff, 0x61, 0xf2, 0x00, 0x15, 0xad,
    ];
    const MD5: &[u8] = &[0x90, 0x01, 0x50, 0x98, 0x3c, 0xd2, 0x4f, 0xb0, 0xd6, 0x96, 0x3f, 0x7d, 0x28, 0xe1, 0x7f, 0x72];
    // SAFETY: buffers as long as is said.
    unsafe {
        let mut provider = 0;
        // PROV_RSA_AES, CRYPT_VERIFYCONTEXT
        check("a provider", CryptAcquireContextW(&mut provider, 0, 0, 24, 0xf000_0000) == 1);
        for (kind, sum) in [(0x800c, SHA), (0x8003, MD5)] {
            let mut hash = 0;
            check("a digest", CryptCreateHash(provider, kind, 0, 0, &mut hash) == 1);
            check("of parts", CryptHashData(hash, b"a".as_ptr(), 1, 0) == 1 && CryptHashData(hash, b"bc".as_ptr(), 2, 0) == 1);
            let (mut is, mut room) = ([0u8; 32], 32);
            check("is right", CryptGetHashParam(hash, 2, is.as_mut_ptr(), &mut room, 0) == 1 && &is[..room as usize] == sum);
            check("and is over", CryptHashData(hash, b"d".as_ptr(), 1, 0) == 0 && CryptDestroyHash(hash) == 1);
        }
        let mut numbers = [[0u8; 16]; 2];
        numbers.iter_mut().for_each(|to| check("chance", CryptGenRandom(provider, 16, to.as_mut_ptr()) == 1));
        check("differs", memcmp(numbers[0].as_ptr().cast(), numbers[1].as_ptr().cast(), 16) != 0);
        CryptReleaseContext(provider, 0);
    }
}

static TOLD: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
/// CWPSTRUCT and CWPRETSTRUCT, whose answer is before it.
extern "system" fn before(code: i32, w: usize, l: isize) -> isize {
    // SAFETY: Windows says what is sent; the third word is the message.
    let what = unsafe { ((l as *const usize).add(2) as *const u32).read() };
    if what == 0x400 {
        TOLD[0].store(TOLD[1].load(SeqCst) + 1, SeqCst);
    }
    // SAFETY: the next one, if there is one.
    unsafe { CallNextHookEx(null_mut(), code, w, l) }
}
extern "system" fn after(code: i32, w: usize, l: isize) -> isize {
    // SAFETY: as above.
    let what = unsafe { ((l as *const usize).add(3) as *const u32).read() };
    if what == 0x400 {
        TOLD[1].store(TOLD[0].load(SeqCst) + 1, SeqCst);
    }
    // SAFETY: the next one, if there is one.
    unsafe { CallNextHookEx(null_mut(), code, w, l) }
}
fn hooks() {
    let class: [u16; 8] = wide("Static");
    // SAFETY: a window of this thread's that nobody sees (HWND_MESSAGE).
    unsafe {
        let window = CreateWindowExW(0, class.as_ptr(), null(), 0, 0, 0, 0, 0, -3, 0, 0, 0);
        check("a window for messages", !window.is_null());
        let two = [SetWindowsHookExW(4, before, 0, GetCurrentThreadId()), SetWindowsHookExW(12, after, 0, GetCurrentThreadId())];
        check("hooks", two.iter().all(|hook| !hook.is_null()));
        SendMessageW(window, 0x400, 1, 2);
        check("before it, and after it", TOLD[0].load(SeqCst) == 1 && TOLD[1].load(SeqCst) == 2);
        two.into_iter().for_each(|hook| check("a hook goes", UnhookWindowsHookEx(hook) == 1));
        SendMessageW(window, 0x400, 1, 2);
        check("no more", TOLD[0].load(SeqCst) == 1);
        let mut message: Message = zeroed();
        while PeekMessageW(&mut message, null_mut(), 0, 0, 1) != 0 {}
        DestroyWindow(window);
    }
}

fn helpers() {
    // SAFETY: records and buffers as long as is said.
    unsafe {
        let (mut hue, mut light, mut full) = (0, 0, 0);
        ColorRGBToHLS(0x0000ff, &mut hue, &mut light, &mut full);
        check("red", (hue, light, full) == (0, 120, 240) && ColorHLSToRGB(hue, light, full) == 0x0000ff);
        ColorRGBToHLS(0x80_8080, &mut hue, &mut light, &mut full);
        check("gray", (light, full) == (120, 0) || (light, full) == (121, 0));
        let url: [u16; 64] = wide("https://wolf.example:8443/a/b?c=d#e");
        let mut texts = [[0u16; 32]; 3];
        let [scheme, host, path] = &mut texts;
        let mut parts: Parts = zeroed();
        parts.size = size_of::<Parts>() as u32;
        (parts.scheme, parts.scheme_room) = (scheme.as_mut_ptr(), 32);
        (parts.host, parts.host_room) = (host.as_mut_ptr(), 32);
        (parts.path, parts.path_room) = (path.as_mut_ptr(), 32);
        check("an address", InternetCrackUrlW(url.as_ptr(), 0, 0, &mut parts) == 1);
        check("its parts", parts.port == 8443 && units(scheme, "https") && units(host, "wolf.example") && units(&path[..4], "/a/b"));
        let array = SafeArrayCreateVector(3, 10, 4);
        check("an array", !array.is_null());
        let (mut high, value, mut back) = (0, 77i32, 0i32);
        check("its end", SafeArrayGetUBound(array, 1, &mut high) == 0 && high == 13);
        check("an element", SafeArrayPutElement(array, &12, (&raw const value).cast()) == 0 && SafeArrayGetElement(array, &12, (&raw mut back).cast()) == 0 && back == 77);
        check("not beyond", SafeArrayPutElement(array, &14, (&raw const value).cast()) as u32 == 0x8002_000b);
        check("goes", SafeArrayDestroy(array) == 0);
        // The third of February 2024, a Saturday.
        let mut text = [0u16; 32];
        let count = wcsftime(text.as_mut_ptr(), 32, wide::<16>("%Y-%m-%d %A").as_ptr(), &[0, 0, 0, 3, 1, 124, 6, 33, 0]);
        check("a date", count == 19 && units(&text, "2024-02-03 Saturday"));
    }
}

#[unsafe(no_mangle)]
extern "C" fn mainCRTStartup() -> ! {
    // SAFETY: a function that stays.
    unsafe { AddVectoredExceptionHandler(1, faulted) };
    pages();
    large();
    overflow();
    fibers();
    threads();
    pool();
    system();
    files();
    digests();
    hooks();
    helpers();
    let failed = FAILED.load(SeqCst);
    let _ = writeln!(Out, "real: failed={failed}");
    // SAFETY: ends the process.
    unsafe { ExitProcess((failed != 0).into()) }
}
