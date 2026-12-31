//! `check.exe`: what Windows programs rely on, each asked of the system it runs
//! on. It says every check on its output and ends with how many failed. Built
//! for Windows (`make windows-programs`), it says 0 there, and must in WolfOS.
#![no_std]
#![no_main]

use core::ffi::c_void;
use core::fmt::Write;
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering::SeqCst};

type Handle = *mut c_void;
const INVALID: Handle = usize::MAX as Handle;
/// Enough for a CRITICAL_SECTION: six words, of which two are always 32 bits.
type Section = [u64; 5];

#[repr(C)]
#[derive(Default)]
struct Overlapped {
    status: usize,
    bytes: usize,
    offset: u64,
    event: usize,
}
#[repr(C)]
struct Security {
    size: u32,
    descriptor: usize,
    inherit: i32,
}
#[repr(C)]
struct Startup {
    size: u32,
    names: [usize; 3],
    place: [u32; 7],
    flags: u32,
    show: u32,
    more: usize,
    standard: [Handle; 3],
}
#[repr(C)]
struct Process {
    process: Handle,
    thread: Handle,
    id: u32,
    thread_id: u32,
}
#[repr(C)]
struct Region {
    base: usize,
    all: usize,
    all_protect: u32,
    #[cfg(target_pointer_width = "64")]
    part: u32,
    size: usize,
    state: u32,
    protect: u32,
    kind: u32,
    #[cfg(target_pointer_width = "64")]
    gap: u32,
}
#[repr(C)]
struct Record {
    code: u32,
    flags: u32,
    next: usize,
    address: usize,
    count: u32,
    information: [usize; 15],
}
#[repr(C)]
struct Pointers {
    record: *mut Record,
    context: *mut u8,
}

type Start = extern "system" fn(usize) -> u32;

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn AddVectoredExceptionHandler(first: u32, handler: extern "system" fn(*mut Pointers) -> i32) -> usize;
    fn RemoveVectoredExceptionHandler(handler: usize) -> u32;
    fn RaiseException(code: u32, flags: u32, count: u32, information: *const usize);
    fn CloseHandle(handle: Handle) -> i32;
    fn DosDateTimeToFileTime(date: u16, time: u16, to: *mut u64) -> i32;
    fn FileTimeToDosDateTime(from: *const u64, date: *mut u16, time: *mut u16) -> i32;
    fn ConnectNamedPipe(pipe: Handle, overlapped: *mut Overlapped) -> i32;
    fn CreateDirectoryW(path: *const u16, security: usize) -> i32;
    fn CreateEventW(security: usize, manual: i32, set: i32, name: *const u16) -> Handle;
    fn CreateFileMappingW(file: Handle, security: usize, protect: u32, high: u32, low: u32, name: *const u16) -> Handle;
    fn CreateFileW(path: *const u16, access: u32, share: u32, security: usize, how: u32, flags: u32, like: usize) -> Handle;
    fn CreateIoCompletionPort(file: Handle, port: Handle, key: usize, threads: u32) -> Handle;
    fn CreateMutexW(security: usize, mine: i32, name: *const u16) -> Handle;
    fn CreateNamedPipeW(name: *const u16, open: u32, mode: u32, most: u32, out: u32, into: u32, time: u32, security: usize) -> Handle;
    fn CreatePipe(reads: *mut Handle, writes: *mut Handle, security: *const Security, bytes: u32) -> i32;
    fn CreateProcessW(
        program: *const u16, command: *mut u16, process: usize, thread: usize, inherit: i32, flags: u32, environment: usize,
        folder: *const u16, startup: *const Startup, made: *mut Process,
    ) -> i32;
    fn CreateSemaphoreW(security: usize, count: i32, most: i32, name: *const u16) -> Handle;
    fn CreateThread(security: usize, stack: usize, start: Start, with: usize, flags: u32, id: *mut u32) -> Handle;
    fn DeleteFileW(path: *const u16) -> i32;
    fn EnterCriticalSection(section: *mut Section);
    fn ExitProcess(code: u32) -> !;
    fn FindClose(handle: Handle) -> i32;
    fn FindFirstFileW(path: *const u16, found: *mut [u32; 148]) -> Handle;
    fn FindNextFileW(handle: Handle, found: *mut [u32; 148]) -> i32;
    fn FlsAlloc(over: extern "system" fn(usize)) -> u32;
    fn FlsFree(slot: u32) -> i32;
    fn FlsSetValue(slot: u32, value: usize) -> i32;
    fn FreeLibrary(library: Handle) -> i32;
    fn GetCommandLineW() -> *const u16;
    fn GetEnvironmentVariableW(name: *const u16, to: *mut u16, room: u32) -> u32;
    fn GetExitCodeProcess(process: Handle, code: *mut u32) -> i32;
    fn GetExitCodeThread(thread: Handle, code: *mut u32) -> i32;
    fn GetDiskFreeSpaceExW(path: *const u16, mine: *mut u64, all: *mut u64, free: *mut u64) -> i32;
    fn GetDiskFreeSpaceW(path: *const u16, sectors: *mut u32, bytes: *mut u32, free: *mut u32, all: *mut u32) -> i32;
    fn GetFileAttributesW(path: *const u16) -> u32;
    fn GetFileSizeEx(file: Handle, size: *mut u64) -> i32;
    fn GetLastError() -> u32;
    fn GetModuleHandleW(name: *const u16) -> Handle;
    fn GetOverlappedResult(file: Handle, overlapped: *mut Overlapped, bytes: *mut u32, wait: i32) -> i32;
    fn GetProcAddress(library: Handle, name: *const u8) -> usize;
    fn GetProcessHeap() -> Handle;
    fn GetQueuedCompletionStatus(port: Handle, bytes: *mut u32, key: *mut usize, done: *mut *mut Overlapped, time: u32) -> i32;
    fn GetStdHandle(which: u32) -> Handle;
    fn GetTickCount64() -> u64;
    fn HeapAlloc(heap: Handle, flags: u32, bytes: usize) -> *mut u8;
    fn HeapFree(heap: Handle, flags: u32, at: *mut u8) -> i32;
    fn HeapReAlloc(heap: Handle, flags: u32, at: *mut u8, bytes: usize) -> *mut u8;
    fn HeapSize(heap: Handle, flags: u32, at: *mut u8) -> usize;
    fn InitializeCriticalSection(section: *mut Section);
    fn InitOnceExecuteOnce(once: *mut usize, does: extern "system" fn(*mut usize, usize, *mut usize) -> i32, with: usize, to: *mut usize) -> i32;
    fn LeaveCriticalSection(section: *mut Section);
    fn LoadLibraryW(name: *const u16) -> Handle;
    fn MapViewOfFile(mapping: Handle, access: u32, high: u32, low: u32, bytes: usize) -> *mut u8;
    fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    fn MultiByteToWideChar(page: u32, flags: u32, from: *const u8, count: i32, to: *mut u16, room: i32) -> i32;
    fn PostQueuedCompletionStatus(port: Handle, bytes: u32, key: usize, overlapped: *mut Overlapped) -> i32;
    fn ReadFile(file: Handle, to: *mut u8, most: u32, count: *mut u32, overlapped: *mut Overlapped) -> i32;
    fn ReleaseMutex(mutex: Handle) -> i32;
    fn ReleaseSemaphore(semaphore: Handle, by: i32, before: *mut i32) -> i32;
    fn ResetEvent(event: Handle) -> i32;
    fn ResumeThread(thread: Handle) -> u32;
    fn SetEndOfFile(file: Handle) -> i32;
    fn SetEnvironmentVariableW(name: *const u16, value: *const u16) -> i32;
    fn SetEvent(event: Handle) -> i32;
    fn SetFilePointerEx(file: Handle, by: i64, to: *mut i64, from: u32) -> i32;
    fn SetLastError(code: u32);
    fn Sleep(milliseconds: u32);
    fn SleepConditionVariableSRW(variable: *mut usize, lock: *mut usize, time: u32, flags: u32) -> i32;
    fn AcquireSRWLockExclusive(lock: *mut usize);
    fn ReleaseSRWLockExclusive(lock: *mut usize);
    fn TlsAlloc() -> u32;
    fn TlsFree(slot: u32) -> i32;
    fn TlsGetValue(slot: u32) -> usize;
    fn TlsSetValue(slot: u32, value: usize) -> i32;
    fn UnmapViewOfFile(at: *const u8) -> i32;
    fn VirtualAlloc(at: usize, bytes: usize, how: u32, protect: u32) -> *mut u8;
    fn VirtualFree(at: *mut u8, bytes: usize, how: u32) -> i32;
    fn VirtualProtect(at: *mut u8, bytes: usize, protect: u32, before: *mut u32) -> i32;
    fn VirtualQuery(at: *const u8, to: *mut Region, bytes: usize) -> usize;
    fn WaitForMultipleObjects(count: u32, handles: *const Handle, all: i32, time: u32) -> u32;
    fn WaitForSingleObject(handle: Handle, time: u32) -> u32;
    fn WakeAllConditionVariable(variable: *mut usize);
    fn WideCharToMultiByte(page: u32, flags: u32, from: *const u16, count: i32, to: *mut u8, room: i32, other: usize, used: usize) -> i32;
    fn WriteFile(file: Handle, from: *const u8, bytes: u32, count: *mut u32, overlapped: *mut Overlapped) -> i32;
}

// The C library, also for what the compiler itself calls.
#[link(name = "msvcrt", kind = "raw-dylib")]
unsafe extern "C" {
    fn memcpy(to: *mut c_void, from: *const c_void, count: usize) -> *mut c_void;
    fn memmove(to: *mut c_void, from: *const c_void, count: usize) -> *mut c_void;
    fn memset(to: *mut c_void, byte: i32, count: usize) -> *mut c_void;
    fn memcmp(a: *const c_void, b: *const c_void, count: usize) -> i32;
    #[cfg_attr(target_arch = "x86", link_name = "__snprintf")]
    fn _snprintf(to: *mut u8, room: usize, format: *const u8, ...) -> i32;
    fn sscanf(from: *const u8, format: *const u8, ...) -> i32;
    fn strtol(from: *const u8, end: *mut *const u8, base: i32) -> i32;
    fn strtod(from: *const u8, end: *mut *const u8) -> f64;
    fn strcmp(a: *const u8, b: *const u8) -> i32;
    fn strstr(a: *const u8, b: *const u8) -> *const u8;
    fn qsort(base: *mut i32, count: usize, bytes: usize, compare: extern "C" fn(*const i32, *const i32) -> i32);
    fn pow(x: f64, y: f64) -> f64;
    fn fopen(path: *const u8, mode: *const u8) -> *mut u8;
    fn fclose(file: *mut u8) -> i32;
    fn fprintf(file: *mut u8, format: *const u8, ...) -> i32;
    fn fgets(to: *mut u8, room: i32, file: *mut u8) -> *mut u8;
    fn fread(to: *mut u8, bytes: usize, count: usize, file: *mut u8) -> usize;
    fn fseek(file: *mut u8, by: i32, from: i32) -> i32;
    fn ftell(file: *mut u8) -> i32;
    fn feof(file: *mut u8) -> i32;
    fn remove(path: *const u8) -> i32;
    #[cfg_attr(target_arch = "x86", link_name = "__errno")]
    fn _errno() -> *mut i32;
    fn wcslen(at: *const u16) -> usize;
    #[cfg_attr(target_arch = "x86", link_name = "__beginthreadex")]
    fn _beginthreadex(security: usize, stack: u32, start: Start, with: usize, flags: u32, id: *mut u32) -> Handle;
}

#[cfg_attr(target_arch = "x86", link(name = "part", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "part", kind = "raw-dylib"))]
unsafe extern "system" {
    fn part_told(why: u32) -> u32;
    fn part_module() -> usize;
    fn part_double(n: i32) -> i32;
    fn part_calls(back: extern "system" fn(usize) -> i32, with: usize) -> i32;
    fn part_sleep(milliseconds: u32);
}

/// What the linker looks for in a program with numbers with a point.
#[unsafe(no_mangle)]
static _fltused: i32 = 0;
/// `core` names it in functions a panic would unwind; here a panic ends all.
#[unsafe(no_mangle)]
extern "C" fn __CxxFrameHandler3() -> ! {
    // SAFETY: ends the process.
    unsafe { ExitProcess(102) }
}

#[panic_handler]
fn panicked(info: &core::panic::PanicInfo) -> ! {
    let _ = writeln!(Out, "check: {info}");
    // SAFETY: ends the process.
    unsafe { ExitProcess(101) }
}

struct Out;
impl Write for Out {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        let mut count = 0;
        // SAFETY: the text is there.
        unsafe { WriteFile(GetStdHandle(-11i32 as u32), text.as_ptr(), text.len() as u32, &mut count, null_mut()) };
        Ok(())
    }
}

static FAILED: AtomicU32 = AtomicU32::new(0);
fn check(what: &str, fine: bool) {
    if !fine {
        FAILED.fetch_add(1, SeqCst);
        // SAFETY: a number.
        let _ = writeln!(Out, "  WRONG {what} (last error {})", unsafe { GetLastError() });
    }
}

/// A text as Windows wants it, with a zero.
struct Wide([u16; 128]);
fn wide(text: &str) -> Wide {
    let mut all = [0; 128];
    text.encode_utf16().zip(&mut all).for_each(|(unit, place)| *place = unit);
    Wide(all)
}
impl Wide {
    fn at(&self) -> *const u16 {
        self.0.as_ptr()
    }
}

const FOREVER: u32 = u32::MAX;
const READ: u32 = 0x8000_0000;
const WRITE: u32 = 0x4000_0000;

unsafe fn write(file: Handle, text: &[u8]) -> bool {
    let mut count = 0;
    (unsafe { WriteFile(file, text.as_ptr(), text.len() as u32, &mut count, null_mut()) }) != 0 && count as usize == text.len()
}
unsafe fn read(file: Handle, to: &mut [u8]) -> usize {
    let mut count = 0;
    if (unsafe { ReadFile(file, to.as_mut_ptr(), to.len() as u32, &mut count, null_mut()) }) == 0 { usize::MAX } else { count as usize }
}
unsafe fn thread(start: Start, with: usize) -> Handle {
    unsafe { CreateThread(0, 0, start, with, 0, null_mut()) }
}
unsafe fn join(thread: Handle) -> u32 {
    let mut code = 0;
    unsafe {
        check("a thread ends", WaitForSingleObject(thread, 10_000) == 0);
        GetExitCodeThread(thread, &mut code);
        CloseHandle(thread);
    }
    code
}

// Memory.

unsafe fn memory() {
    unsafe {
        let heap = GetProcessHeap();
        let mut at = HeapAlloc(heap, 8, 100);
        check("a zeroed block", (0..100).all(|n| *at.add(n) == 0) && HeapSize(heap, 0, at) == 100);
        at.write_bytes(7, 100);
        at = HeapReAlloc(heap, 8, at, 5000);
        check("a larger block keeps what it had", (0..5000).all(|n| *at.add(n) == if n < 100 { 7 } else { 0 }));
        check("a block goes back", HeapFree(heap, 0, at) != 0);

        let at = VirtualAlloc(0, 3 * 4096, 0x3000, 4);
        check("pages", !at.is_null() && *at.add(8191) == 0);
        *at.add(4096) = 0xc3;
        let mut before = 0;
        check("a page becomes readable only", VirtualProtect(at.add(4096), 4096, 2, &mut before) != 0 && before == 4);
        let mut region: Region = core::mem::zeroed();
        VirtualQuery(at.add(4096), &mut region, size_of::<Region>());
        check("and says so", region.state == 0x1000 && region.protect == 2 && region.size == 4096 && region.all == at as usize);
        check("then runs", VirtualProtect(at.add(4096), 4096, 0x20, &mut before) != 0);
        core::mem::transmute::<*mut u8, extern "system" fn()>(at.add(4096))();
        check("pages go back", VirtualFree(at, 0, 0x8000) != 0);
        VirtualQuery(at, &mut region, size_of::<Region>());
        check("and are free", region.state == 0x10000);
    }
}

// Threads and what they wait for.

static COUNT: AtomicU32 = AtomicU32::new(0);
static mut SECTION: Section = [0; 5];
static mut PLAIN: u32 = 0;
extern "system" fn counts(with: usize) -> u32 {
    for _ in 0..200 {
        // SAFETY: the section is ready, and guards the number.
        unsafe {
            EnterCriticalSection(&raw mut SECTION);
            let now = (&raw const PLAIN).read_volatile();
            if now.is_multiple_of(50) {
                Sleep(1);
            }
            (&raw mut PLAIN).write_volatile(now + 1);
            LeaveCriticalSection(&raw mut SECTION);
        }
    }
    with as u32 + 1
}
static mut LOCK: usize = 0;
static mut READY: usize = 0;
extern "system" fn waits_for_ready(_: usize) -> u32 {
    // SAFETY: as Windows wants them.
    unsafe {
        AcquireSRWLockExclusive(&raw mut LOCK);
        while COUNT.load(SeqCst) == 0 {
            SleepConditionVariableSRW(&raw mut READY, &raw mut LOCK, FOREVER, 0);
        }
        ReleaseSRWLockExclusive(&raw mut LOCK);
    }
    5
}
extern "system" fn takes_and_leaves(mutex: usize) -> u32 {
    // SAFETY: a mutex; it is left held.
    unsafe { WaitForSingleObject(mutex as Handle, FOREVER) }
}
extern "system" fn spins(_: usize) -> u32 {
    // Never gives way by itself: others must run anyway.
    while COUNT.load(SeqCst) < 2 {
        core::hint::spin_loop();
    }
    9
}
extern "system" fn once(_: *mut usize, with: usize, to: *mut usize) -> i32 {
    COUNT.fetch_add(100, SeqCst);
    // SAFETY: the caller's.
    unsafe { *to = with * 8 };
    1
}
unsafe fn threads() {
    unsafe {
        InitializeCriticalSection(&raw mut SECTION);
        let all: [Handle; 3] = core::array::from_fn(|n| thread(counts, n));
        check("three threads end", WaitForMultipleObjects(3, all.as_ptr(), 1, 10_000) == 0);
        check("one at a time in the section", (&raw const PLAIN).read_volatile() == 600);
        let codes = all.map(|t| join(t));
        check("what threads end with", codes == [1, 2, 3]);

        let waiting = thread(waits_for_ready, 0);
        Sleep(20);
        AcquireSRWLockExclusive(&raw mut LOCK);
        COUNT.store(1, SeqCst);
        ReleaseSRWLockExclusive(&raw mut LOCK);
        WakeAllConditionVariable(&raw mut READY);
        check("a condition variable", join(waiting) == 5);
        let spinning = thread(spins, 0);
        Sleep(30);
        COUNT.store(2, SeqCst);
        check("a thread that never waits lets others run", join(spinning) == 9);

        let manual = CreateEventW(0, 1, 0, null());
        let auto = CreateEventW(0, 0, 1, null());
        check("an event that is not set", WaitForSingleObject(manual, 10) == 258);
        check("one that is, once", WaitForSingleObject(auto, 0) == 0 && WaitForSingleObject(auto, 0) == 258);
        SetEvent(manual);
        check("one that stays", WaitForSingleObject(manual, 0) == 0 && WaitForSingleObject(manual, 0) == 0);
        let both = [auto, manual];
        check("any of two", WaitForMultipleObjects(2, both.as_ptr(), 0, 10) == 1);
        check("both of two", WaitForMultipleObjects(2, both.as_ptr(), 1, 10) == 258);
        ResetEvent(manual);
        check("reset", WaitForSingleObject(manual, 0) == 258);

        let semaphore = CreateSemaphoreW(0, 1, 3, null());
        let mut before = 0;
        check("a semaphore gives more", ReleaseSemaphore(semaphore, 2, &mut before) != 0 && before == 1);
        check("but not too many", ReleaseSemaphore(semaphore, 1, null_mut()) == 0);
        check("three times", (0..4).filter(|_| WaitForSingleObject(semaphore, 0) == 0).count() == 3);

        let name = wide("Local\\check-mutex");
        let mutex = CreateMutexW(0, 0, name.at());
        SetLastError(0);
        let same = CreateMutexW(0, 0, name.at());
        check("a mutex by its name", !same.is_null() && GetLastError() == 183);
        join(thread(takes_and_leaves, same as usize));
        check("a mutex its owner left", WaitForSingleObject(mutex, 0) == 0x80);
        check("is given back once", ReleaseMutex(mutex) != 0 && ReleaseMutex(mutex) == 0);

        let (mut state, mut value) = (0, 0);
        COUNT.store(0, SeqCst);
        InitOnceExecuteOnce(&mut state, once, 3, &mut value);
        value = 0;
        InitOnceExecuteOnce(&mut state, once, 4, &mut value);
        check("done once", COUNT.load(SeqCst) == 100 && value == 24);

        let sleeping = CreateThread(0, 0, counts, 40, 4, null_mut());
        check("a thread that waits to begin", WaitForSingleObject(sleeping, 20) == 258);
        check("begins", ResumeThread(sleeping) == 1);
        check("and ends", join(sleeping) == 41);
        check("the C library's thread", join(_beginthreadex(0, 0, counts, 50, 0, null_mut())) == 51);
        let from = GetTickCount64();
        Sleep(50);
        check("time goes on", (50..2000).contains(&(GetTickCount64() - from)));
        check("handles are closed", [manual, auto, semaphore, mutex, same].iter().all(|&h| CloseHandle(h) != 0));
        check("a closed handle is none", WaitForSingleObject(manual, 0) == FOREVER && GetLastError() == 6);
    }
}

// Storage of each thread.

/// The image's own storage, as compilers make it: a part to begin with, a
/// number the system gives, and functions that are told of threads.
#[unsafe(link_section = ".tls$AAA")]
static TLS_FROM: u64 = 0x1122_3344;
#[unsafe(link_section = ".tls$ZZZ")]
static TLS_TO: u64 = 0;
static mut TLS_INDEX: u32 = u32::MAX;
type Told = extern "system" fn(usize, u32, usize);
#[unsafe(link_section = ".CRT$XLB")]
#[used]
static TLS_CALLS: [Option<Told>; 2] = [Some(tls_told), None];
#[repr(C)]
struct TlsDirectory(*const u64, *const u64, *mut u32, *const Option<Told>, u32, u32);
// SAFETY: never changes.
unsafe impl Sync for TlsDirectory {}
#[unsafe(no_mangle)]
#[used]
static _tls_used: TlsDirectory = TlsDirectory(&raw const TLS_FROM, &raw const TLS_TO, &raw mut TLS_INDEX, (&raw const TLS_CALLS).cast(), 0, 0);
static TLS_TOLD: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
extern "system" fn tls_told(_: usize, why: u32, _: usize) {
    TLS_TOLD[why as usize & 3].fetch_add(1, SeqCst);
}
fn own() -> *mut u64 {
    // SAFETY: how every program reaches its storage.
    unsafe {
        let all: *const *mut u64;
        #[cfg(target_arch = "x86_64")]
        core::arch::asm!("mov {}, gs:[0x58]", out(reg) all);
        #[cfg(target_arch = "x86")]
        core::arch::asm!("mov {}, fs:[0x2c]", out(reg) all);
        all.add((&raw const TLS_INDEX).read_volatile() as usize).read()
    }
}
static SLOT: AtomicU32 = AtomicU32::new(0);
static OVER: AtomicUsize = AtomicUsize::new(0);
extern "system" fn fls_over(value: usize) {
    OVER.fetch_add(value, SeqCst);
}
extern "system" fn stores(with: usize) -> u32 {
    // SAFETY: this thread's own.
    unsafe {
        let (slot, own) = (SLOT.load(SeqCst), own());
        let fresh = own.read_volatile() == 0x1122_3344 && TlsGetValue(slot) == 0;
        own.write_volatile(with as u64);
        TlsSetValue(slot, with);
        FlsSetValue(slot + 1000, with);
        Sleep(10);
        u32::from(fresh && own.read_volatile() == with as u64 && TlsGetValue(slot) == with)
    }
}
unsafe fn storage() {
    unsafe {
        check("the image's storage begins as it says", own().read_volatile() == 0x1122_3344);
        own().write_volatile(1);
        let slot = TlsAlloc();
        SLOT.store(slot, SeqCst);
        TlsSetValue(slot, 77);
        let before = [TLS_TOLD[2].load(SeqCst), part_told(2)];
        let threads = [thread(stores, 500), thread(stores, 600)];
        check("each thread has its own", threads.map(|t| join(t)) == [1, 1]);
        check("and the first keeps its", own().read_volatile() == 1 && TlsGetValue(slot) == 77);
        check("the image is told of threads", TLS_TOLD[1].load(SeqCst) == 1 && TLS_TOLD[2].load(SeqCst) == before[0] + 2);
        check("so is the library", part_told(1) == 1 && part_told(2) == before[1] + 2 && part_told(3) >= 2);
        TlsFree(slot);
        let slot = FlsAlloc(fls_over);
        extern "system" fn puts(slot: usize) -> u32 {
            // SAFETY: a slot of the caller.
            unsafe { FlsSetValue(slot as u32, 30) as u32 }
        }
        join(thread(puts, slot as usize));
        check("what a thread stored is given back at its end", OVER.load(SeqCst) == 30);
        FlsSetValue(slot, 4);
        FlsFree(slot);
        check("and all at the end of the slot", OVER.load(SeqCst) == 34);
    }
}

// Exceptions. `guarded(does, with, filter)` is `__try { does(with) }
// __except (filter(...)) { return code }`, and `finally` is `__finally`.

// Programs for x86 have a chain of who is to be asked, on the stack, from FS:0
// on: here the frame that Microsoft's compiler makes, with its table of a level
// around, a filter and what follows.
#[cfg(target_arch = "x86")]
core::arch::global_asm!(
    ".macro guard name, table",
    ".globl _\\name\\()@8",
    "_\\name\\()@8:",
    "    push ebp",
    "    mov ebp, esp",
    "    push -1",
    "    mov eax, offset \\table",
    "    push eax",
    "    mov eax, offset __except_handler3",
    "    push eax",
    "    push dword ptr fs:[0]",
    "    mov dword ptr fs:[0], esp",
    "    sub esp, 12",
    "    push ebx",
    "    push esi",
    "    push edi",
    "    mov [ebp - 0x18], esp",
    "    mov dword ptr [ebp - 4], 0",
    "    push dword ptr [ebp + 12]",
    "    call dword ptr [ebp + 8]",
    "    jmp guard_out",
    ".endm",
    "guard guarded, guard_table",
    "guard finally, last_table",
    "guard_out:",
    "    mov ecx, [ebp - 0x10]",
    "    mov dword ptr fs:[0], ecx",
    "    pop edi",
    "    pop esi",
    "    pop ebx",
    "    mov esp, ebp",
    "    pop ebp",
    "    ret 8",
    "guard_asks:",
    "    mov eax, [ebp - 0x14]",
    "    mov ecx, [eax]",
    "    mov ecx, [ecx]",
    "    mov [ebp - 0x1c], ecx",
    "    push ebp",
    "    push eax",
    "    call _guard_filter@8",
    "    ret",
    "guard_caught:",
    "    mov esp, [ebp - 0x18]",
    "    mov eax, [ebp - 0x1c]",
    "    jmp guard_out",
    "last_does:",
    "    push ebp",
    "    push 1",
    "    call _at_last@8",
    "    ret",
    ".section .rdata, \"dr\"",
    ".balign 4",
    "guard_table: .long -1, guard_asks, guard_caught",
    "last_table: .long -1, 0, last_does",
    ".text",
);
#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".globl guarded",
    ".def guarded; .scl 2; .type 32; .endef",
    ".seh_proc guarded",
    "guarded:",
    "    push rbx",
    "    .seh_pushreg rbx",
    "    sub rsp, 32",
    "    .seh_stackalloc 32",
    "    .seh_endprologue",
    "    mov rbx, r8",
    "    mov rax, rcx",
    "    mov rcx, rdx",
    "guarded_from:",
    "    call rax",
    "    nop",
    "guarded_to:",
    "    jmp guarded_out",
    // EAX is the exception's code here, and so the answer.
    "guarded_caught:",
    "guarded_out:",
    "    add rsp, 32",
    "    pop rbx",
    "    ret",
    ".seh_handler __C_specific_handler, @unwind, @except",
    ".seh_handlerdata",
    "    .long 1",
    "    .long guarded_from@IMGREL, guarded_to@IMGREL, guard_filter@IMGREL, guarded_caught@IMGREL",
    ".text",
    ".seh_endproc",
    ".globl finally",
    ".def finally; .scl 2; .type 32; .endef",
    ".seh_proc finally",
    "finally:",
    "    sub rsp, 40",
    "    .seh_stackalloc 40",
    "    .seh_endprologue",
    "    mov rax, rcx",
    "    mov rcx, rdx",
    "finally_from:",
    "    call rax",
    "    nop",
    "finally_to:",
    "    add rsp, 40",
    "    ret",
    ".seh_handler __C_specific_handler, @unwind, @except",
    ".seh_handlerdata",
    "    .long 1",
    "    .long finally_from@IMGREL, finally_to@IMGREL, at_last@IMGREL, 0",
    ".text",
    ".seh_endproc",
);
#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "C" {
    #[cfg(target_arch = "x86_64")]
    fn __C_specific_handler();
    #[cfg(target_arch = "x86")]
    fn _except_handler3();
}
#[cfg(target_arch = "x86_64")]
#[used]
static HANDLER: unsafe extern "C" fn() = __C_specific_handler;
#[cfg(target_arch = "x86")]
#[used]
static HANDLER: unsafe extern "C" fn() = _except_handler3;
unsafe extern "system" {
    fn guarded(does: extern "system" fn(usize) -> i32, with: usize) -> i32;
    fn finally(does: extern "system" fn(usize) -> i32, with: usize) -> i32;
}
static SEEN: AtomicU32 = AtomicU32::new(0);
static LAST: AtomicU32 = AtomicU32::new(0);
/// Handles everything but 0xe0000099.
#[unsafe(no_mangle)]
extern "system" fn guard_filter(pointers: *const Pointers, _frame: usize) -> i32 {
    // SAFETY: the system's.
    let code = unsafe { (*(*pointers).record).code };
    SEEN.store(code, SeqCst);
    i32::from(code != 0xe000_0099)
}
#[unsafe(no_mangle)]
extern "system" fn at_last(_abnormal: usize, _frame: usize) {
    LAST.fetch_add(1, SeqCst);
}
extern "system" fn quiet(with: usize) -> i32 {
    with as i32
}
extern "system" fn reads(at: usize) -> i32 {
    // SAFETY: it is not; that is the point.
    unsafe { (at as *const i32).read_volatile() }
}
extern "system" fn divides(by: usize) -> i32 {
    let mut answer = 100u32;
    // SAFETY: a fault if `by` is 0.
    unsafe { core::arch::asm!("div {:e}", in(reg) by as u32, inout("eax") answer, inout("edx") 0 => _) };
    answer as i32
}
extern "system" fn raises(code: usize) -> i32 {
    // SAFETY: an exception of our own.
    unsafe { RaiseException(code as u32, 0, 2, [11, 22].as_ptr()) };
    3
}
extern "system" fn deep(code: usize) -> i32 {
    // SAFETY: through the library and a function with an end to do.
    unsafe { part_calls(deeper, code) }
}
extern "system" fn deeper(code: usize) -> i32 {
    // SAFETY: as above.
    unsafe { finally(raises, code) }
}
extern "system" fn in_other(code: usize) -> i32 {
    // The inner one does not want it.
    // SAFETY: as above.
    unsafe { guarded(raises, code) }
}
/// Mend it and go on: 0xe0000099 comes back to where it was raised, and a read
/// of address 8 gets something to read.
extern "system" fn mends(pointers: *mut Pointers) -> i32 {
    static THERE: i32 = 4711;
    // SAFETY: the system's.
    unsafe {
        let (record, context) = (&*(*pointers).record, (*pointers).context);
        match record.code {
            0xe000_0099 if record.count == 2 && record.information[1] == 22 => -1,
            0xc000_0005 if record.information[1] == 8 => {
                // Whichever register held it.
                let (first, count) = if cfg!(target_arch = "x86") { (0x9c, 6) } else { (0x78, 16) };
                for register in 0..count {
                    let register = context.add(first + register * size_of::<usize>()).cast::<usize>();
                    if register.read() == 8 {
                        register.write(&raw const THERE as usize);
                    }
                }
                -1
            }
            _ => 0,
        }
    }
}
unsafe fn exceptions() {
    unsafe {
        check("nothing happened", guarded(quiet, 12) == 12 && SEEN.load(SeqCst) == 0);
        check("a read of nothing", guarded(reads, 0) as u32 == 0xc000_0005 && SEEN.load(SeqCst) == 0xc000_0005);
        check("a division by zero", guarded(divides, 0) as u32 == 0xc000_0094 && SEEN.load(SeqCst) == 0xc000_0094);
        check("and by five", guarded(divides, 5) == 20);
        check("one of its own", guarded(raises, 0xe000_0001) as u32 == 0xe000_0001 && SEEN.load(SeqCst) == 0xe000_0001);
        check("through other functions, whose ends are done", guarded(deep, 0xe000_0002) as u32 == 0xe000_0002 && LAST.load(SeqCst) == 1);
        let handler = AddVectoredExceptionHandler(1, mends);
        check("one that nobody wants goes to who was first", guarded(in_other, 0xe000_0099) == 3);
        check("a fault that is mended", guarded(reads, 8) == 4711);
        check("the handler goes", RemoveVectoredExceptionHandler(handler) != 0);
        extern "system" fn faults(_: usize) -> u32 {
            // SAFETY: caught.
            unsafe { guarded(reads, 16) as u32 }
        }
        check("in another thread", join(thread(faults, 0)) == 0xc000_0005);
    }
}

// Files.

unsafe fn files() {
    unsafe {
        // 29 February 2024, 12:34:56, and a moment later.
        let (mut time, mut date, mut clock) = (0, 0, 0);
        DosDateTimeToFileTime(44 << 9 | 2 << 5 | 29, 12 << 11 | 34 << 5 | 28, &mut time);
        check("a file's time of DOS", time == 133_536_836_960_000_000);
        time += 1;
        check("and back", FileTimeToDosDateTime(&time, &mut date, &mut clock) != 0 && (date, clock) == (44 << 9 | 2 << 5 | 29, 12 << 11 | 34 << 5 | 29));
        let folder = wide("made");
        check("a folder", CreateDirectoryW(folder.at(), 0) != 0 && CreateDirectoryW(folder.at(), 0) == 0 && GetLastError() == 183);
        let (mut mine, mut all, mut free) = (0, 0, 0);
        check("room on the disk", GetDiskFreeSpaceExW(folder.at(), &mut mine, &mut all, &mut free) != 0 && 0 < mine && mine <= free && free < all);
        check("only what is asked for", GetDiskFreeSpaceExW(null(), null_mut(), &mut free, null_mut()) != 0 && free == all);
        check("of what is there", GetDiskFreeSpaceExW(wide("none").at(), &mut mine, null_mut(), null_mut()) == 0 && GetLastError() != 0);
        let mut parts = [0u32; 4];
        let [sectors, sector, left, most] = &mut parts;
        check("in clusters", GetDiskFreeSpaceW(null(), sectors, sector, left, most) != 0);
        check("as large as the bytes", u64::from(parts[0]) * u64::from(parts[1]) * u64::from(parts[3]) == all && 0 < parts[2] && parts[2] < parts[3]);
        let name = wide("made\\one.txt");
        let file = CreateFileW(name.at(), READ | WRITE, 0, 0, 1, 0x80, 0);
        check("a new file", file != INVALID && write(file, b"first line\r\nsecond"));
        let again = CreateFileW(name.at(), READ | WRITE, 0, 0, 1, 0x80, 0);
        check("is not new twice", again == INVALID && GetLastError() == 80);
        let (mut at, mut size, mut bytes) = (0, 0, [0; 32]);
        check("a place in it", SetFilePointerEx(file, 6, &mut at, 0) != 0 && at == 6);
        check("read from there", read(file, &mut bytes) == 12 && &bytes[..4] == b"line");
        check("and no more", read(file, &mut bytes) == 0);
        SetFilePointerEx(file, 5, null_mut(), 0);
        check("cut", SetEndOfFile(file) != 0 && GetFileSizeEx(file, &mut size) != 0 && size == 5);
        let mapping = CreateFileMappingW(file, 0, 4, 0, 4096, null());
        let view = MapViewOfFile(mapping, 2, 0, 0, 0);
        check("in memory", !view.is_null() && *view == b'f' && *view.add(4095) == 0);
        *view = b'F';
        check("and out again", UnmapViewOfFile(view) != 0 && CloseHandle(mapping) != 0);
        SetFilePointerEx(file, 0, null_mut(), 0);
        check("with what was written there", read(file, &mut bytes) == 32 && &bytes[..6] == b"First\0");
        CloseHandle(file);
        let other = wide("made\\\u{fc}\u{e7}.txt");
        check("a new name", MoveFileExW(name.at(), other.at(), 0) != 0);
        check("and not the old", GetFileAttributesW(name.at()) == u32::MAX && GetLastError() == 2);
        check("a file and a folder", GetFileAttributesW(other.at()) & 0x10 == 0 && GetFileAttributesW(folder.at()) & 0x10 != 0);
        let mut found = [0; 148];
        let find = FindFirstFileW(wide("made\\*.TXT").at(), &mut found);
        let name = found.as_ptr().cast::<u16>().add(22);
        check("found", find != INVALID && *name == 0xfc && *name.add(1) == 0xe7 && found[8] == 4096);
        check("alone", FindNextFileW(find, &mut found) == 0 && GetLastError() == 18 && FindClose(find) != 0);
        check("deleted", DeleteFileW(other.at()) != 0 && DeleteFileW(other.at()) == 0);
        let file = CreateFileW(wide("made\\gone").at(), WRITE, 0, 0, 2, 0x0400_0000, 0);
        write(file, b"x");
        CloseHandle(file);
        check("deleted when closed", GetFileAttributesW(wide("made\\gone").at()) == u32::MAX);
        // "made\" and 200 letters.
        let mut long = [b'n' as u16; 210];
        for (to, letter) in long.iter_mut().zip("made\\".encode_utf16()) {
            *to = letter;
        }
        for (to, letter) in long[205..].iter_mut().zip(".log\0".encode_utf16()) {
            *to = letter;
        }
        let file = CreateFileW(long.as_ptr(), WRITE, 0, 0, 1, 0x80, 0);
        check("a name of 204 letters", file != INVALID && CloseHandle(file) != 0);
        let find = FindFirstFileW(wide("made\\*.log").at(), &mut found);
        let name = core::slice::from_raw_parts(found.as_ptr().cast::<u16>().add(22), 205);
        check("found whole", find != INVALID && FindClose(find) != 0 && name == &long[5..]);
        check("and deleted", DeleteFileW(long.as_ptr()) != 0 && GetFileAttributesW(long.as_ptr()) == u32::MAX);
        check("nothing outside its folder", CreateFileW(wide("Z:\\etc\\x").at(), WRITE, 0, 0, 2, 0, 0) == INVALID);
    }
}

// Pipes, other programs, and what is done later.

unsafe fn text_is(file: Handle, wanted: &[u8]) -> bool {
    let (mut all, mut len) = ([0u8; 256], 0);
    loop {
        match unsafe { read(file, &mut all[len..]) } {
            0 | usize::MAX => break,
            count => len += count,
        }
    }
    if &all[..len] != wanted {
        let _ = writeln!(Out, "  got {:?}", core::str::from_utf8(&all[..len]));
    }
    &all[..len] == wanted
}
unsafe fn processes() {
    unsafe {
        let security = Security { size: size_of::<Security>() as u32, descriptor: 0, inherit: 1 };
        let (mut from, mut into, mut there, mut to) = (null_mut(), null_mut(), null_mut(), null_mut());
        CreatePipe(&mut from, &mut into, &security, 0);
        CreatePipe(&mut there, &mut to, &security, 0);
        SetEnvironmentVariableW(wide("CHECK").at(), wide("h\u{e9}").at());
        let mut command = wide("check.exe child \"two words\" \\\"q");
        let mut startup: Startup = core::mem::zeroed();
        startup.size = size_of::<Startup>() as u32;
        startup.flags = 0x100;
        startup.standard = [there, into, into];
        let mut made: Process = core::mem::zeroed();
        let done = CreateProcessW(null(), command.0.as_mut_ptr(), 0, 0, 1, 0, 0, null(), &startup, &mut made);
        check("a program starts", done != 0);
        if done == 0 {
            return;
        }
        CloseHandle(into);
        CloseHandle(there);
        check("told something", write(to, b"abc"));
        CloseHandle(to);
        check("it answers", text_is(from, "[child \"two words\" \\\"q] h\u{e9} ABC".as_bytes()));
        check("and ends", WaitForSingleObject(made.process, 10_000) == 0);
        let mut code = 0;
        check("with its number", GetExitCodeProcess(made.process, &mut code) != 0 && code == 42);
        check("its handles are closed", [made.process, made.thread, from].iter().all(|&h| CloseHandle(h) != 0));
        let mut none = wide("nobody.exe");
        let done = CreateProcessW(null(), none.0.as_mut_ptr(), 0, 0, 0, 0, 0, null(), &startup, &mut made);
        check("one that is not there", done == 0 && GetLastError() == 2);

        let name = wide("\\\\.\\pipe\\check");
        let port = CreateIoCompletionPort(INVALID, null_mut(), 0, 1);
        let server = CreateNamedPipeW(name.at(), 0x4000_0003, 0, 1, 512, 512, 0, 0);
        check("a pipe with a name", server != INVALID && !port.is_null());
        CreateIoCompletionPort(server, port, 5, 0);
        let mut connect = Overlapped::default();
        check("waits for someone", ConnectNamedPipe(server, &mut connect) == 0 && GetLastError() == 997);
        let client = CreateFileW(name.at(), READ | WRITE, 0, 0, 3, 0, 0);
        let (mut bytes, mut key, mut done) = (0, 0, null_mut());
        let told = GetQueuedCompletionStatus(port, &mut bytes, &mut key, &mut done, 1000);
        check("who came", client != INVALID && told != 0 && key == 5 && done == &raw mut connect);
        let (mut place, mut later) = ([0; 16], Overlapped::default());
        check("read later", ReadFile(server, place.as_mut_ptr(), 16, null_mut(), &mut later) == 0 && GetLastError() == 997);
        check("nothing yet", GetQueuedCompletionStatus(port, &mut bytes, &mut key, &mut done, 10) == 0 && done.is_null() && GetLastError() == 258);
        write(client, b"hello");
        let told = GetQueuedCompletionStatus(port, &mut bytes, &mut key, &mut done, 1000);
        check("what came", told != 0 && bytes == 5 && done == &raw mut later && &place[..5] == b"hello");
        check("its result", GetOverlappedResult(server, &mut later, &mut bytes, 0) != 0 && bytes == 5);
        PostQueuedCompletionStatus(port, 1, 2, null_mut());
        check("one of our own", GetQueuedCompletionStatus(port, &mut bytes, &mut key, &mut done, 0) != 0 && (bytes, key) == (1, 2));
        check("closed", [client, server, port].iter().all(|&h| CloseHandle(h) != 0));
    }
}
/// What the program started above does.
unsafe fn child() -> ! {
    unsafe {
        let line = GetCommandLineW();
        let count = wcslen(line);
        let words = core::slice::from_raw_parts(line, count);
        let from = words.iter().position(|&u| u == u16::from(b'c')).unwrap_or(0);
        // After the program's own name.
        let from = from + words[from..].iter().position(|&u| u == 32).map_or(0, |n| n + 1);
        let (mut text, mut value, mut value_text) = ([0; 200], [0; 16], [0; 16]);
        let len = WideCharToMultiByte(65001, 0, line.add(from), (count - from) as i32, text.as_mut_ptr(), 200, 0, 0);
        let units = GetEnvironmentVariableW(wide("CHECK").at(), value.as_mut_ptr(), 16);
        let value_len = WideCharToMultiByte(65001, 0, value.as_ptr(), units as i32, value_text.as_mut_ptr(), 16, 0, 0);
        let mut said = [0; 16];
        let mut count = read(GetStdHandle(-10i32 as u32), &mut said);
        count = if count == usize::MAX { 0 } else { count };
        said.make_ascii_uppercase();
        let out = GetStdHandle(-11i32 as u32);
        for part in [b"[", &text[..len as usize], b"] ", &value_text[..value_len as usize], b" ", &said[..count]] {
            write(out, part);
        }
        ExitProcess(42)
    }
}

// The library beside the program, and the C library.

unsafe fn libraries() {
    unsafe {
        let name = wide("part.dll");
        let part = GetModuleHandleW(name.at());
        check("a library that came with the program", !part.is_null() && part_module() == part as usize);
        check("by its number", GetProcAddress(part, 7 as *const u8) == GetProcAddress(part, c"part_double".as_ptr().cast()));
        check("a function of it", part_double(21) == 42);
        let sleep = GetProcAddress(GetModuleHandleW(wide("KERNEL32").at()), c"Sleep".as_ptr().cast());
        check("one that is another's", GetProcAddress(part, c"part_sleep".as_ptr().cast()) == sleep);
        part_sleep(0);
        check("one that is not there", GetProcAddress(part, c"part_none".as_ptr().cast()) == 0 && GetLastError() == 127);
        check("a library again", LoadLibraryW(name.at()) == part && FreeLibrary(part) != 0 && GetModuleHandleW(name.at()) == part);
        check("a library that is not there", LoadLibraryW(wide("none.dll").at()).is_null() && GetLastError() == 126);
        let more = LoadLibraryW(wide("more.dll").at());
        let told: extern "system" fn(u32) -> u32 = core::mem::transmute(GetProcAddress(more, c"part_told".as_ptr().cast()));
        check("a library later", !more.is_null() && more != part && told(1) == 1 && told(0) == 0);
        check("goes", FreeLibrary(more) != 0 && GetModuleHandleW(wide("more.dll").at()).is_null());
    }
}
extern "C" fn by_size(a: *const i32, b: *const i32) -> i32 {
    // SAFETY: in the array.
    unsafe { *a - *b }
}
unsafe fn c_library() {
    unsafe {
        let mut text = [0u8; 128];
        let at = text.as_mut_ptr();
        memset(at.cast(), 9, 4);
        memcpy(at.add(4).cast(), c"wolf".as_ptr().cast(), 4);
        memmove(at.add(5).cast(), at.add(4).cast(), 4);
        check("memory in C", memcmp(at.cast(), c"\t\t\t\twwolf".as_ptr().cast(), 9) == 0);
        let count = _snprintf(text.as_mut_ptr(), 128, c"%5d|%-6s|%08.3f|%x|%c|%I64d|%e".as_ptr().cast(),
            -42i32, c"ab".as_ptr(), 3.14159f64, 0xbeefu32, i32::from(b'z'), i64::MIN, 12345.678f64);
        let wanted = c"  -42|ab    |0003.142|beef|z|-9223372036854775808|1.234568e+004";
        check("printf", strcmp(text.as_ptr(), wanted.as_ptr().cast()) == 0 && count == wanted.count_bytes() as i32);
        let (mut n, mut x, mut word) = (0i32, 0f32, [0u8; 8]);
        let got = sscanf(c" 17 2.5 rest".as_ptr().cast(), c"%d %f %7s".as_ptr().cast(), &raw mut n, &raw mut x, word.as_mut_ptr());
        check("scanf", got == 3 && n == 17 && x == 2.5 && &word[..5] == b"rest\0");
        let mut end = null();
        let text = c"0x7fz".as_ptr().cast::<u8>();
        check("a number", strtol(text, &mut end, 0) == 127 && *end == b'z');
        check("a number with a point", strtod(c"-1.5e3".as_ptr().cast(), null_mut()) == -1500.0 && pow(2.0, 0.5) == core::f64::consts::SQRT_2);
        let hay = c"needle in hay".as_ptr().cast::<u8>();
        check("text in text", strstr(hay, c"in".as_ptr().cast()) == hay.add(7));
        let mut numbers: [i32; 50] = core::array::from_fn(|n| (n as i32 * 37) % 50);
        qsort(numbers.as_mut_ptr(), 50, 4, by_size);
        check("sorted", numbers.is_sorted() && numbers[49] == 49);
        let (name, mut line) = (c"c.txt".as_ptr().cast::<u8>(), [0u8; 32]);
        check("no such file", fopen(name, c"r".as_ptr().cast()).is_null() && *_errno() == 2);
        let file = fopen(name, c"w".as_ptr().cast());
        fprintf(file, c"%s\n%d\n".as_ptr().cast(), c"one".as_ptr(), 2i32);
        check("a file of C", fclose(file) == 0);
        let file = fopen(name, c"rb".as_ptr().cast());
        check("with Windows' lines", fread(line.as_mut_ptr(), 1, 32, file) == 8 && &line[..8] == b"one\r\n2\r\n" && feof(file) != 0);
        fclose(file);
        let file = fopen(name, c"r".as_ptr().cast());
        check("which C does not see", !fgets(line.as_mut_ptr(), 32, file).is_null() && &line[..5] == b"one\n\0" && ftell(file) == 5);
        check("and goes back", fseek(file, 0, 0) == 0 && fread(line.as_mut_ptr(), 1, 32, file) == 6);
        fclose(file);
        check("deleted by C", remove(name) == 0 && remove(name) == -1);
        let mut units = [0u16; 8];
        let count = MultiByteToWideChar(65001, 0, "a\u{11f}\u{1f43a}".as_ptr(), 7, units.as_mut_ptr(), 8);
        check("Unicode", count == 4 && units[..4] == [97, 0x11f, 0xd83d, 0xdc3a]);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn mainCRTStartup() -> u32 {
    // SAFETY: as Windows' documentation has every one of these.
    unsafe {
        let line = GetCommandLineW();
        if (0..64).take_while(|&n| *line.add(n) != 0).any(|n| *line.add(n) == 32 && *line.add(n + 1) == u16::from(b'c') && *line.add(n + 2) == u16::from(b'h')) {
            child();
        }
        let all: [(&str, unsafe fn()); 8] = [
            ("memory", memory),
            ("threads", threads),
            ("storage", storage),
            ("exceptions", exceptions),
            ("files", files),
            ("processes", processes),
            ("libraries", libraries),
            ("c library", c_library),
        ];
        for (name, does) in all {
            let before = FAILED.load(SeqCst);
            does();
            let wrong = FAILED.load(SeqCst) - before;
            let _ = writeln!(Out, "{name}: {}", if wrong == 0 { "fine" } else { "WRONG" });
        }
        ExitProcess(FAILED.load(SeqCst))
    }
}
