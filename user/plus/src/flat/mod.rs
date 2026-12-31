//! The functions of gdiplus.dll, as `gdiplusflat.h` has them. Everything that
//! can be known without Windows is in the modules beside this one; what is
//! here takes a program's pointers and asks GDI, USER and COM.

use alloc::boxed::Box;
use core::alloc::{GlobalAlloc, Layout};
use core::ffi::c_void;
use core::ptr;
use core::sync::atomic::{AtomicU32, Ordering};

mod brushes;
mod drawing;
mod pictures;
mod shapes;
mod words;

pub type Word = usize;
/// What each function answers: a `Status`.
pub type Done = Result<(), u32>;
pub const FAILED: u32 = 1;
pub const INVALID: u32 = 2;
pub const NO_MEMORY: u32 = 3;
pub const BUSY: u32 = 4;
pub const TOO_SMALL: u32 = 5;
pub const NOT_MADE: u32 = 6;
pub const WIN32: u32 = 7;
pub const WRONG_STATE: u32 = 8;
pub const NO_FILE: u32 = 10;
pub const UNKNOWN_IMAGE: u32 = 13;
pub const NO_FAMILY: u32 = 14;
pub const NO_PROPERTY: u32 = 19;
pub const NOT_SUPPORTED: u32 = 20;

/// Functions that answer how it went. One at a time runs, whatever thread it
/// is on: they share objects.
macro_rules! flat {
    ($($(#[$with:meta])* fn $name:ident($($arg:ident: $kind:ty),* $(,)?) $body:block)*) => {
        $($(#[$with])* #[unsafe(no_mangle)] pub extern "system" fn $name($($arg: $kind),*) -> u32 {
            $crate::flat::alone(|| { $crate::flat::started()?; $body; #[allow(unreachable_code)] Ok(()) })
        })*
    };
}
pub(crate) use flat;

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn GetProcessHeap() -> Word;
    fn HeapAlloc(heap: Word, flags: u32, bytes: Word) -> *mut u8;
    fn HeapReAlloc(heap: Word, flags: u32, at: *mut u8, bytes: Word) -> *mut u8;
    fn HeapFree(heap: Word, flags: u32, at: *mut u8) -> i32;
    fn TerminateProcess(process: Word, code: u32) -> i32;
    fn OutputDebugStringA(text: *const u8);
    fn AcquireSRWLockExclusive(lock: *mut Word);
    fn ReleaseSRWLockExclusive(lock: *mut Word);
    fn GetCurrentThreadId() -> u32;
    pub fn CreateFileW(name: *const u16, rights: u32, share: u32, security: Word, how: u32, flags: u32, like: Word) -> Word;
    pub fn ReadFile(file: Word, to: *mut u8, bytes: u32, done: *mut u32, later: Word) -> i32;
    pub fn WriteFile(file: Word, from: *const u8, bytes: u32, done: *mut u32, later: Word) -> i32;
    pub fn GetFileSize(file: Word, high: *mut u32) -> u32;
    pub fn CloseHandle(handle: Word) -> i32;
}

struct Heap;
// SAFETY: the process's heap, whose blocks lie at whole 8 or 16 bytes.
unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() > 8 { ptr::null_mut() } else { unsafe { HeapAlloc(GetProcessHeap(), 0, layout.size()) } }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if layout.align() > 8 { ptr::null_mut() } else { unsafe { HeapAlloc(GetProcessHeap(), 8, layout.size()) } }
    }
    unsafe fn dealloc(&self, at: *mut u8, _: Layout) {
        unsafe { HeapFree(GetProcessHeap(), 0, at) };
    }
    unsafe fn realloc(&self, at: *mut u8, _: Layout, size: usize) -> *mut u8 {
        unsafe { HeapReAlloc(GetProcessHeap(), 0, at, size) }
    }
}
#[global_allocator]
static HEAP: Heap = Heap;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    // SAFETY: a text with its end; this process. FAST_FAIL's code.
    unsafe {
        OutputDebugStringA(c"gdiplus: a check inside failed".as_ptr().cast());
        TerminateProcess(usize::MAX, 0xc000_0409);
    }
    loop {
        core::hint::spin_loop();
    }
}
/// The compiler asks for it where numbers with fractions are used.
#[unsafe(no_mangle)]
pub static _fltused: i32 = 0;
/// What the compiler calls on x86 to divide numbers of 64 bits: they come on
/// the stack and are taken from there.
#[cfg(target_arch = "x86")]
mod long {
    unsafe extern "C" {
        fn __udivdi3(a: u64, b: u64) -> u64;
        fn __umoddi3(a: u64, b: u64) -> u64;
    }
    extern "stdcall" fn divided(a: u64, b: u64) -> u64 {
        // SAFETY: only numbers.
        unsafe { __udivdi3(a, b) }
    }
    extern "stdcall" fn rest(a: u64, b: u64) -> u64 {
        // SAFETY: only numbers.
        unsafe { __umoddi3(a, b) }
    }
    core::arch::global_asm!(".globl __aulldiv", "__aulldiv: jmp {0}", ".globl __aullrem", "__aullrem: jmp {1}", sym divided, sym rest);
}
// Each page of a large frame is touched, so that the stack grows.
#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".globl __chkstk",
    "__chkstk:",
    "    push rcx",
    "    push rax",
    "    lea rcx, [rsp + 24]",
    "    cmp rax, 4096",
    "    jb 3f",
    "2:  sub rcx, 4096",
    "    test [rcx], rcx",
    "    sub rax, 4096",
    "    cmp rax, 4096",
    "    ja 2b",
    "3:  sub rcx, rax",
    "    test [rcx], rcx",
    "    pop rax",
    "    pop rcx",
    "    ret",
);
// The same for x86, where it also takes the frame.
#[cfg(target_arch = "x86")]
core::arch::global_asm!(
    ".globl __chkstk",
    "__chkstk:",
    "    push ecx",
    "    lea ecx, [esp + 8]",
    "    cmp eax, 4096",
    "    jb 3f",
    "2:  sub ecx, 4096",
    "    test [ecx], ecx",
    "    sub eax, 4096",
    "    cmp eax, 4096",
    "    ja 2b",
    "3:  sub ecx, eax",
    "    test [ecx], ecx",
    "    mov eax, esp",
    "    mov esp, ecx",
    "    mov ecx, [eax]",
    "    mov eax, [eax + 4]",
    "    push eax",
    "    ret",
);

#[unsafe(no_mangle)]
pub extern "system" fn DllMain(_: Word, _: u32, _: Word) -> i32 {
    1
}

/// Who draws now, and how often it came in: a stream of the program's may ask
/// for something itself.
static mut LOCK: Word = 0;
static mut OWNER: (u32, u32) = (0, 0);
pub fn alone(f: impl FnOnce() -> Done) -> u32 {
    // SAFETY: OWNER is only this thread's if it wrote it itself, and else only
    // read or written with the lock.
    unsafe {
        let me = GetCurrentThreadId();
        if ptr::read_volatile(&raw const OWNER.0) != me {
            AcquireSRWLockExclusive(&raw mut LOCK);
            ptr::write_volatile(&raw mut OWNER, (me, 0));
        }
        OWNER.1 += 1;
        let answer = f();
        OWNER.1 -= 1;
        if OWNER.1 == 0 {
            ptr::write_volatile(&raw mut OWNER.0, 0);
            ReleaseSRWLockExclusive(&raw mut LOCK);
        }
        answer.err().unwrap_or(0)
    }
}

/// What a program has a pointer to, and which kind of thing it is.
#[repr(C)]
pub struct Made<T> {
    kind: u32,
    pub it: T,
}
pub trait Known {
    const KIND: u32;
}
pub type Its<T> = *mut Made<T>;

pub fn on<'a, T: Known>(at: Its<T>) -> Result<&'a mut T, u32> {
    if at.is_null() || !at.is_aligned() {
        return Err(INVALID);
    }
    // SAFETY: the program got it from `make`; what it is stands at its start.
    let one = unsafe { &mut *at };
    if one.kind == T::KIND { Ok(&mut one.it) } else { Err(INVALID) }
}
pub fn make<T: Known>(to: *mut Its<T>, it: T) -> Done {
    if to.is_null() {
        return Err(INVALID);
    }
    put(to, Box::into_raw(Box::new(Made { kind: T::KIND, it })))
}
pub fn end<T: Known>(at: Its<T>) -> Done {
    on(at)?.end_mark(at)
}
trait End: Known + Sized {
    fn end_mark(&mut self, at: Its<Self>) -> Done {
        // SAFETY: as in `on`; nobody has it any more.
        unsafe {
            (*at).kind = 0;
            drop(Box::from_raw(at));
        }
        Ok(())
    }
}
impl<T: Known> End for T {}

pub fn get<T: Copy>(from: *const T) -> Result<T, u32> {
    // SAFETY: the program's, as the function's description says.
    if from.is_null() { Err(INVALID) } else { Ok(unsafe { from.read_unaligned() }) }
}
pub fn put<T>(to: *mut T, value: T) -> Done {
    if to.is_null() {
        return Err(INVALID);
    }
    // SAFETY: as above.
    unsafe { to.write_unaligned(value) };
    Ok(())
}
pub fn list<'a, T>(from: *const T, count: i32) -> Result<&'a [T], u32> {
    let count = usize::try_from(count).map_err(|_| INVALID)?;
    match count {
        0 => Ok(&[]),
        _ if from.is_null() || !from.is_aligned() => Err(INVALID),
        // SAFETY: as above.
        _ => Ok(unsafe { core::slice::from_raw_parts(from, count) }),
    }
}
pub fn give<T: Copy>(from: &[T], to: *mut T) -> Done {
    if from.is_empty() {
        return Ok(());
    }
    if to.is_null() {
        return Err(INVALID);
    }
    // SAFETY: as above.
    unsafe { ptr::copy_nonoverlapping(from.as_ptr(), to, from.len()) };
    Ok(())
}
/// A text: so many units, or up to its end.
pub fn units<'a>(from: *const u16, count: i32) -> Result<&'a [u16], u32> {
    if from.is_null() {
        return if count <= 0 { Ok(&[]) } else { Err(INVALID) };
    }
    let count = if count < 0 { (0..).take_while(|&n| get(from.wrapping_add(n)).is_ok_and(|c| c != 0)).count() } else { count as usize };
    // SAFETY: as above.
    Ok(unsafe { core::slice::from_raw_parts(from, count) })
}

/// GdiplusStartupInput and GdiplusStartupOutput
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Startup {
    version: u32,
    debug: Word,
    no_thread: i32,
    no_codecs: i32,
}
extern "system" fn hook(token: *mut Word) -> u32 {
    alone(|| put(token, 1))
}
extern "system" fn unhook(_: Word) {}
/// How often it was started and not ended.
static STARTS: AtomicU32 = AtomicU32::new(0);
/// Nothing works before the start: GdiplusNotInitialized.
pub fn started() -> Done {
    if STARTS.load(Ordering::Relaxed) == 0 { Err(18) } else { Ok(()) }
}
#[unsafe(no_mangle)]
pub extern "system" fn GdiplusStartup(token: *mut Word, input: *const Startup, output: *mut [Word; 2]) -> u32 {
    alone(|| {
        let input = get(input)?;
        if !(1..=2).contains(&input.version) {
            // UnsupportedGdiplusVersion
            return Err(17);
        }
        put(token, 1)?;
        if input.no_thread != 0 {
            put(output, [hook as *const () as Word, unhook as *const () as Word])?;
        }
        STARTS.fetch_add(1, Ordering::Relaxed);
        Ok(())
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn GdiplusShutdown(_: Word) {
    alone(|| {
        let _ = STARTS.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1));
        Ok(())
    });
}
#[unsafe(no_mangle)]
pub extern "system" fn GdiplusNotificationHook(token: *mut Word) -> u32 {
    hook(token)
}
#[unsafe(no_mangle)]
pub extern "system" fn GdiplusNotificationUnhook(_: Word) {}
#[unsafe(no_mangle)]
pub extern "system" fn GdipAlloc(bytes: Word) -> *mut c_void {
    // SAFETY: the process's heap.
    unsafe { HeapAlloc(GetProcessHeap(), 0, bytes) }.cast()
}
#[unsafe(no_mangle)]
pub extern "system" fn GdipFree(at: *mut c_void) {
    if !at.is_null() {
        // SAFETY: from `GdipAlloc`.
        unsafe { HeapFree(GetProcessHeap(), 0, at.cast()) };
    }
}
