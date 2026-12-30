//! `typed.exe`: what programs for Windows rely on of the console, from lines to
//! single keys and Ctrl-C (ADR-0551). `scripts/terminal_keys.py` types. Each part
//! begins with a child that ends, which whoever types waits for. It ends with 45,
//! or with 1 if a check failed, which it names.
#![no_std]
#![no_main]

use core::ffi::c_void;
use core::fmt::Write;
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicU32, Ordering::SeqCst};

type Handle = *mut c_void;

/// `INPUT_RECORD` of a key.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Record {
    kind: u16,
    _room: u16,
    down: i32,
    times: u16,
    key: u16,
    scan: u16,
    unit: u16,
    held: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Place {
    column: i16,
    row: i16,
}
#[repr(C)]
#[derive(Default)]
struct Screen {
    size: Place,
    cursor: Place,
    colours: u16,
    window: [i16; 4],
    most: Place,
}
#[repr(C)]
struct Started {
    process: Handle,
    thread: Handle,
    ids: [u32; 2],
}

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn CloseHandle(handle: Handle) -> i32;
    fn CreateProcessA(
        program: *const u8, command: *mut u8, process: usize, thread: usize, inherit: i32, flags: u32, environment: usize, folder: usize,
        about: *const usize, to: *mut Started,
    ) -> i32;
    fn ExitProcess(status: u32) -> !;
    fn FillConsoleOutputAttribute(handle: Handle, colours: u16, count: u32, at: Place, done: *mut u32) -> i32;
    fn FillConsoleOutputCharacterW(handle: Handle, unit: u16, count: u32, at: Place, done: *mut u32) -> i32;
    fn FlushConsoleInputBuffer(handle: Handle) -> i32;
    fn GetCommandLineA() -> *const u8;
    fn GetConsoleMode(handle: Handle, to: *mut u32) -> i32;
    fn GetConsoleScreenBufferInfo(handle: Handle, to: *mut Screen) -> i32;
    fn GetExitCodeProcess(process: Handle, to: *mut u32) -> i32;
    fn GetFileType(handle: Handle) -> u32;
    fn GetLastError() -> u32;
    fn GetNumberOfConsoleInputEvents(handle: Handle, to: *mut u32) -> i32;
    fn GetStdHandle(which: u32) -> Handle;
    fn PeekConsoleInputW(handle: Handle, to: *mut Record, most: u32, count: *mut u32) -> i32;
    fn ReadConsoleInputW(handle: Handle, to: *mut Record, most: u32, count: *mut u32) -> i32;
    fn ReadConsoleW(handle: Handle, to: *mut u16, most: u32, count: *mut u32, control: usize) -> i32;
    fn ReadFile(handle: Handle, to: *mut u8, most: u32, count: *mut u32, overlapped: usize) -> i32;
    fn SetConsoleCtrlHandler(handler: Option<extern "system" fn(u32) -> i32>, add: i32) -> i32;
    fn SetConsoleCursorPosition(handle: Handle, at: Place) -> i32;
    fn SetConsoleMode(handle: Handle, to: u32) -> i32;
    fn SetConsoleTextAttribute(handle: Handle, colours: u16) -> i32;
    fn Sleep(milliseconds: u32);
    fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
    fn WriteFile(file: Handle, from: *const u8, count: u32, written: *mut u32, overlapped: usize) -> i32;
}
#[link(name = "msvcrt", kind = "raw-dylib")]
unsafe extern "C" {
    // Rust has the first underscore of a name for x86 taken off.
    #[cfg_attr(target_arch = "x86", link_name = "__getch")]
    fn _getch() -> i32;
    #[cfg_attr(target_arch = "x86", link_name = "__kbhit")]
    fn _kbhit() -> i32;
    fn signal(which: i32, handler: Option<extern "C" fn(i32)>) -> usize;
}

#[link(name = "vcruntime140", kind = "raw-dylib")]
unsafe extern "C" {
    #[allow(dead_code, reason = "the core library calls it")]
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
    let _ = writeln!(Out, "typed: {info}");
    // SAFETY: always there.
    unsafe { ExitProcess(101) }
}

static FAILED: AtomicU32 = AtomicU32::new(0);
#[track_caller]
fn check(what: &str, is: bool) {
    if !is {
        FAILED.fetch_add(1, SeqCst);
        // SAFETY: always there.
        let _ = writeln!(Out, "typed: line {}: {what} (error {})", core::panic::Location::caller().line(), unsafe { GetLastError() });
    }
}

fn run(command: &str, flags: u32) -> Handle {
    let mut line = [0u8; 64];
    line[..command.len()].copy_from_slice(command.as_bytes());
    // STARTUPINFO is nine words longer than its pointers; all of it is zero but
    // its size.
    let mut about = [0usize; 17];
    about[0] = if size_of::<usize>() == 8 { 104 } else { 68 };
    let mut started = Started { process: null_mut(), thread: null_mut(), ids: [0; 2] };
    // SAFETY: all of it lives over the call.
    let done = unsafe { CreateProcessA(null(), line.as_mut_ptr(), 0, 0, 1, flags, 0, 0, about.as_ptr(), &mut started) };
    check(command, done != 0);
    // SAFETY: the handle just given.
    unsafe { CloseHandle(started.thread) };
    started.process
}
fn ended(process: Handle) -> u32 {
    let mut code = 0;
    // SAFETY: a process's handle, which is not used again.
    unsafe {
        check("a child ends", WaitForSingleObject(process, u32::MAX) == 0 && GetExitCodeProcess(process, &mut code) != 0);
        CloseHandle(process);
    }
    code
}
fn part(n: u32) {
    check("a child", ended(run("typed.exe mark", 0)) == 0);
    let _ = write!(Out, "part {n}\r\n");
}

static STOPS: AtomicU32 = AtomicU32::new(0);
extern "system" fn stop(event: u32) -> i32 {
    STOPS.fetch_add(if event == 0 { 1 } else { 100 }, SeqCst);
    1
}
extern "C" fn told(which: i32) {
    STOPS.fetch_add(if which == 2 { 10 } else { 1000 }, SeqCst);
}

/// One read of a line or less.
unsafe fn bytes(from: Handle, to: &mut [u8]) -> Option<&[u8]> {
    let mut count = 99;
    // SAFETY: as much room as is said.
    let done = unsafe { ReadFile(from, to.as_mut_ptr(), to.len() as u32, &mut count, 0) };
    (done != 0).then(|| &to[..count as usize])
}
unsafe fn units(from: Handle, to: &mut [u16]) -> Option<&[u16]> {
    let mut count = 99;
    // SAFETY: as in `bytes`.
    let done = unsafe { ReadConsoleW(from, to.as_mut_ptr(), to.len() as u32, &mut count, 0) };
    (done != 0).then(|| &to[..count as usize])
}
fn is(units: Option<&[u16]>, text: &str) -> bool {
    units.is_some_and(|units| units.iter().copied().eq(text.encode_utf16()))
}

#[unsafe(no_mangle)]
pub extern "system" fn mainCRTStartup() -> u32 {
    // SAFETY: as Windows' documentation has every one of these.
    unsafe {
        let line = GetCommandLineA();
        let count = (0..255).take_while(|&n| *line.add(n) != 0).count();
        let line = core::slice::from_raw_parts(line, count);
        if line.ends_with(b"mark") {
            return 0;
        }
        if line.ends_with(b"wait") {
            part(9);
            loop {
                Sleep(1000);
            }
        }
        let (from, to) = (GetStdHandle(-10i32 as u32), GetStdHandle(-11i32 as u32));
        lines(from, to);
        keys(from);
        stops(from);
        screen(to);
        let failed = FAILED.load(SeqCst);
        let _ = writeln!(Out, "typed: failed={failed}");
        if failed == 0 { 45 } else { 1 }
    }
}

unsafe fn lines(from: Handle, to: Handle) {
    let (mut mode, mut room, mut letters) = (0, [0; 64], [0; 64]);
    // SAFETY: as above.
    unsafe {
        check("a console's modes", GetConsoleMode(from, &mut mode) != 0 && mode & 7 == 7 && GetConsoleMode(to, &mut mode) != 0 && mode == 3);
        check("a console is a device", GetFileType(from) == 2 && GetFileType(to) == 2);
        part(1);
        check("a line that was changed", bytes(from, &mut room) == Some(b"help wolf\r\n"));
        part(2);
        check("half of a line", bytes(from, &mut room) == Some(b"ab"));
        part(3);
        check("the end", bytes(from, &mut room) == Some(b""));
        part(4);
        check("three letters", is(units(from, &mut letters[..3]), "one"));
        check("the rest", is(units(from, &mut letters), " two\r\n"));
    }
}

unsafe fn keys(from: Handle) {
    let (mut mode, mut count, mut records, mut letters) = (0, 0, [Record::default(); 8], [0; 4]);
    // SAFETY: as above.
    unsafe {
        check("no keys", PeekConsoleInputW(from, records.as_mut_ptr(), 8, &mut count) != 0 && count == 0);
        check("nothing comes", WaitForSingleObject(from, 50) == 258);
        part(5);
        for (key, scan, unit, held) in [(88, 0x2d, 120, 0), (38, 0x48, 0, 0x100), (13, 0x1c, 13, 0)] {
            for down in [1, 0] {
                check("a key comes", WaitForSingleObject(from, 20_000) == 0);
                check("it is seen", PeekConsoleInputW(from, records.as_mut_ptr(), 1, &mut count) != 0 && count == 1);
                let seen = records[0];
                check("it is read", ReadConsoleInputW(from, records.as_mut_ptr(), 1, &mut count) != 0 && count == 1 && records[0] == seen);
                let wanted = Record { kind: 1, _room: 0, down, times: 1, key, scan, unit, held };
                if records[0] != wanted {
                    let _ = writeln!(Out, "typed: {:?}, not {wanted:?}", records[0]);
                    check("the key", false);
                }
            }
        }
        part(6);
        while GetNumberOfConsoleInputEvents(from, &mut count) != 0 && count < 6 {
            Sleep(20);
        }
        check("three keys", count == 6);
        check("they are thrown away", FlushConsoleInputBuffer(from) != 0 && GetNumberOfConsoleInputEvents(from, &mut count) != 0 && count == 0);

        check("the mode", GetConsoleMode(from, &mut mode) != 0);
        check("no lines", SetConsoleMode(from, 0) != 0 && SetConsoleMode(from, 4) == 0);
        part(7);
        for want in ["\x03", "\r", "\x04"] {
            check("each letter", is(units(from, &mut letters[..1]), want));
        }
        check("lines again", SetConsoleMode(from, mode) != 0);
    }
}

unsafe fn stops(from: Handle) {
    let mut letters = [0; 8];
    // SAFETY: as above.
    unsafe {
        check("a handler", SetConsoleCtrlHandler(Some(stop), 1) != 0);
        part(8);
        let read = is(units(from, &mut letters), "") && GetLastError() == 995;
        check("a read that was stopped", read);
        // The handler runs beside it.
        while STOPS.load(SeqCst) == 0 {
            Sleep(10);
        }
        check("the handler was told once", STOPS.load(SeqCst) == 1);
        // Both hear the next one: the child ends of it.
        check("a child that waits", ended(run("typed.exe wait", 0)) == 0xc000_013a);
        while STOPS.load(SeqCst) == 1 {
            Sleep(10);
        }
        check("told twice", STOPS.load(SeqCst) == 2);
        check("no handler", SetConsoleCtrlHandler(Some(stop), 0) != 0 && SetConsoleCtrlHandler(Some(stop), 0) == 0);

        // C's signal, while the program never waits.
        signal(2, Some(told));
        part(10);
        while STOPS.load(SeqCst) == 2 {
            core::hint::spin_loop();
        }
        check("C was told", STOPS.load(SeqCst) == 12);

        part(11);
        while _kbhit() == 0 {
            Sleep(10);
        }
        let got = [_getch(), _getch(), _getch()];
        check("C's keys", got == [120, 0xe0, 0x48] && _kbhit() == 0);
    }
}

unsafe fn screen(to: Handle) {
    let (mut about, mut done) = (Screen::default(), 0);
    let corner = Place { column: 5, row: 3 };
    // SAFETY: as above.
    unsafe {
        check("the screen", GetConsoleScreenBufferInfo(to, &mut about) != 0 && about.size.column > 20 && about.size.row > 4 && about.colours == 7);
        check("all of it is seen", about.window == [0, 0, about.size.column - 1, about.size.row - 1]);
        let all = about.size.column as u32 * about.size.row as u32;
        check("a place", SetConsoleCursorPosition(to, corner) != 0 && SetConsoleCursorPosition(to, about.size) == 0);
        let _ = write!(Out, "wolf");
        check("where it is", GetConsoleScreenBufferInfo(to, &mut about) != 0 && about.cursor == Place { column: 9, row: 3 });
        let first = Place { column: 0, row: 0 };
        check("cleared", FillConsoleOutputCharacterW(to, 32, all, first, &mut done) != 0 && done == all);
        check("coloured", FillConsoleOutputAttribute(to, 7, all, first, &mut done) != 0 && done == all);
        check("the cursor stays", GetConsoleScreenBufferInfo(to, &mut about) != 0 && about.cursor == Place { column: 9, row: 3 });
        check("colours", SetConsoleTextAttribute(to, 0x1e) != 0 && GetConsoleScreenBufferInfo(to, &mut about) != 0 && about.colours == 0x1e);
        check("grey again", SetConsoleTextAttribute(to, 7) != 0);
        check("sequences", SetConsoleMode(to, 7) != 0);
        let _ = write!(Out, "\x1b[2;8H");
        check("they move it", GetConsoleScreenBufferInfo(to, &mut about) != 0 && about.cursor == Place { column: 7, row: 1 });
        check("no sequences", SetConsoleMode(to, 3) != 0 && SetConsoleCursorPosition(to, first) != 0);
    }
}
