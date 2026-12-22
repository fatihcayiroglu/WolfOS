//! WolfOS SDK for desktop programs in Rust (ADR-0356): a `no_std`
//! runtime over the system call ABI (ADR-0347).
//!
//! A program includes this module as `mod wolfos` at its root (with
//! `#[macro_use]`), defines `fn main(args: Args) -> i32` and calls
//! `entry!(main)`. Build for `x86_64-unknown-none` with
//! `-C code-model=small -C relocation-model=static -C panic=abort` and
//! link with `user/sdk/c/wolfos.ld` (build.rs does). That target uses no
//! floating point or vector registers, which the kernel does not keep for
//! a program.

#![allow(dead_code)]

use core::arch::asm;

pub mod sys {
    pub const PUTC: u64 = 4;
    pub const OPEN: u64 = 6;
    pub const READ: u64 = 7;
    pub const CLOSE: u64 = 8;
    pub const EXIT_STATUS: u64 = 9;
    pub const YIELD: u64 = 20;
    pub const GETPID: u64 = 21;
    pub const TICKS: u64 = 22;
    pub const SLEEP: u64 = 23;
    pub const CREATE: u64 = 24;
    pub const WRITE: u64 = 25;
    pub const SEEK: u64 = 26;
    pub const LIST: u64 = 27;
    pub const WIN_CREATE: u64 = 30;
    pub const WIN_DRAW: u64 = 31;
    pub const WIN_EVENT: u64 = 32;
    pub const WIN_DESTROY: u64 = 33;
    pub const MEM_MAP: u64 = 40;
    pub const MEM_UNMAP: u64 = 41;
    pub const MEM_PROTECT: u64 = 42;
    pub const PORT_CREATE: u64 = 50;
    pub const PORT_LOOKUP: u64 = 51;
    pub const PORT_SEND: u64 = 52;
    pub const PORT_RECEIVE: u64 = 53;
    pub const PORT_CLOSE: u64 = 54;
}

/// A system call: the result, or a negative errno.
#[inline(always)]
pub fn call(number: u64, a: u64, b: u64, c: u64) -> i64 {
    let result: i64;
    // SAFETY: INT 0x80 is WolfOS's system call gate; it keeps every
    // register but RAX and touches only memory the arguments name.
    unsafe {
        asm!("int 0x80", inlateout("rax") number as i64 => result,
             in("rdi") a, in("rsi") b, in("rdx") c, options(nostack));
    }
    result
}

/// A call's result as a `Result`: errno as a positive number.
pub fn check(value: i64) -> Result<u64, u64> {
    if value < 0 { Err(value.unsigned_abs()) } else { Ok(value as u64) }
}

pub fn exit(status: i32) -> ! {
    call(sys::EXIT_STATUS, status as u32 as u64, 0, 0);
    loop {}
}
pub fn pid() -> u64 { call(sys::GETPID, 0, 0, 0) as u64 }
pub fn ticks() -> u64 { call(sys::TICKS, 0, 0, 0) as u64 }
pub fn sleep(ticks: u64) { call(sys::SLEEP, ticks.clamp(1, 1000), 0, 0); }

/// WolfTerminal output, through `core::fmt`.
pub struct Terminal;
impl core::fmt::Write for Terminal {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for b in s.bytes() {
            call(sys::PUTC, if b == b'\n' || (0x20..0x7f).contains(&b) { b } else { b'?' } as u64, 0, 0);
        }
        Ok(())
    }
}

#[macro_export]
macro_rules! print {
    ($($t:tt)*) => {{ let _ = core::fmt::Write::write_fmt(&mut $crate::wolfos::Terminal, format_args!($($t)*)); }};
}
#[macro_export]
macro_rules! println {
    () => {{ $crate::print!("\n"); }};
    ($($t:tt)*) => {{ $crate::print!($($t)*); $crate::print!("\n"); }};
}

/// A file opened for reading anywhere on the volume.
pub struct File(u64);
impl File {
    pub fn open(path: &str) -> Result<Self, u64> {
        check(call(sys::OPEN, path.as_ptr() as u64, path.len() as u64, 0)).map(File)
    }
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, u64> {
        check(call(sys::READ, self.0, buf.as_mut_ptr() as u64, buf.len() as u64)).map(|n| n as usize)
    }
    pub fn seek(&mut self, offset: i64, whence: u64) -> Result<u64, u64> {
        check(call(sys::SEEK, self.0, offset as u64, whence))
    }
}
impl Drop for File {
    fn drop(&mut self) { call(sys::CLOSE, self.0, 0, 0); }
}

/// Each entry of a folder: its name and whether it is a folder.
pub fn each_entry(path: &str, mut each: impl FnMut(&str, bool)) -> Result<usize, u64> {
    let mut buf = [0u8; 256];
    let mut count = 0usize;
    loop {
        let n = check(call(sys::LIST, path.as_ptr() as u64, path.len() as u64 | ((count as u64) << 16), buf.as_mut_ptr() as u64))? as usize;
        if n == 0 {
            return Ok(count);
        }
        for line in buf[..n].split(|&b| b == b'\n').filter(|l| !l.is_empty()) {
            let folder = line.ends_with(b"/");
            let name = &line[..line.len() - usize::from(folder)];
            each(core::str::from_utf8(name).unwrap_or("?"), folder);
            count += 1;
        }
    }
}

/// Pages from MEM_MAP: never executable, freed when the program ends.
pub fn map(pages: u64, writable: bool) -> Result<*mut u8, u64> {
    check(call(sys::MEM_MAP, pages, if writable { 3 } else { 1 }, 0)).map(|a| a as *mut u8)
}
pub fn unmap(at: *mut u8, pages: u64) -> Result<(), u64> {
    check(call(sys::MEM_UNMAP, at as u64, pages, 0)).map(|_| ())
}

/// A window of the program's own (ADR-0349).
pub struct Window(u64);

/// An input event (ADR-0349).
#[derive(Clone, Copy, Debug, Default)]
pub struct Event {
    pub kind: u8,
    pub down: bool,
    pub code: u16,
    pub x: i16,
    pub y: i16,
    pub buttons: u8,
    pub text: [u8; 4],
    pub text_len: u8,
}
pub const EV_KEY: u8 = 1;
pub const EV_POINTER: u8 = 2;
pub const EV_BUTTON: u8 = 3;
pub const EV_CLOSE: u8 = 4;
pub const EV_RESIZE: u8 = 5;
pub const EV_FOCUS: u8 = 6;

impl Window {
    pub fn new(width: u32, height: u32, title: &str) -> Result<Self, u64> {
        check(call(sys::WIN_CREATE, ((width as u64) << 16) | height as u64, title.as_ptr() as u64, title.len() as u64))
            .map(Window)
    }
    pub fn draw(&self, list: &Gfx) -> Result<u64, u64> {
        check(call(sys::WIN_DRAW, self.0, list.bytes.as_ptr() as u64, list.len as u64))
    }
    /// The next event, waiting up to `timeout` ticks; None if none came.
    pub fn event(&self, timeout: u64) -> Result<Option<Event>, u64> {
        let mut r = [0u8; 16];
        if check(call(sys::WIN_EVENT, self.0, r.as_mut_ptr() as u64, timeout))? == 0 {
            return Ok(None);
        }
        Ok(Some(Event {
            kind: r[0],
            down: r[1] != 0,
            code: u16::from_le_bytes([r[2], r[3]]),
            x: i16::from_le_bytes([r[4], r[5]]),
            y: i16::from_le_bytes([r[6], r[7]]),
            buttons: r[8],
            text_len: r[9],
            text: [r[10], r[11], r[12], r[13]],
        }))
    }
}
impl Drop for Window {
    fn drop(&mut self) { call(sys::WIN_DESTROY, self.0, 0, 0); }
}

/// A WolfGFX command list (ADR-0348).
pub struct Gfx {
    bytes: [u8; 4096],
    len: usize,
}
impl Gfx {
    pub const fn new() -> Self { Self { bytes: [0; 4096], len: 0 } }
    pub fn reset(&mut self) -> &mut Self { self.len = 0; self }
    fn put(&mut self, part: &[u8]) -> &mut Self {
        if self.len + part.len() <= self.bytes.len() {
            self.bytes[self.len..self.len + part.len()].copy_from_slice(part);
            self.len += part.len();
        }
        self
    }
    pub fn clear(&mut self, colour: u32) -> &mut Self { self.put(&[1]).put(&colour.to_le_bytes()) }
    pub fn rect(&mut self, x: i16, y: i16, w: u16, h: u16, colour: u32) -> &mut Self {
        self.put(&[2]).put(&x.to_le_bytes()).put(&y.to_le_bytes()).put(&w.to_le_bytes()).put(&h.to_le_bytes()).put(&colour.to_le_bytes())
    }
    pub fn line(&mut self, x0: i16, y0: i16, x1: i16, y1: i16, colour: u32) -> &mut Self {
        self.put(&[3]).put(&x0.to_le_bytes()).put(&y0.to_le_bytes()).put(&x1.to_le_bytes()).put(&y1.to_le_bytes()).put(&colour.to_le_bytes())
    }
    pub fn text(&mut self, x: i16, y: i16, colour: u32, scale: u8, text: &str) -> &mut Self {
        let n = text.len().min(255);
        if self.len + 11 + n > self.bytes.len() {
            return self;
        }
        self.put(&[4]).put(&x.to_le_bytes()).put(&y.to_le_bytes()).put(&colour.to_le_bytes()).put(&[scale, n as u8]).put(&text.as_bytes()[..n])
    }
}

/// The program's arguments: `argc` NUL-terminated strings (ADR-0344).
pub struct Args {
    argc: usize,
    argv: *const *const u8,
}
impl Args {
    pub fn len(&self) -> usize { self.argc }
    pub fn get(&self, i: usize) -> Option<&'static str> {
        if i >= self.argc {
            return None;
        }
        // SAFETY: the kernel placed argc pointers to NUL-terminated strings
        // on the stack page, which stays mapped while the program runs.
        unsafe {
            let p = *self.argv.add(i);
            let mut n = 0;
            while *p.add(n) != 0 {
                n += 1;
            }
            core::str::from_utf8(core::slice::from_raw_parts(p, n)).ok()
        }
    }
}

#[doc(hidden)]
pub fn start(argc: usize, argv: *const *const u8, main: fn(Args) -> i32) -> ! {
    exit(main(Args { argc, argv }))
}

/// `_start` for a program whose main is `fn(Args) -> i32`.
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        core::arch::global_asm!(
            ".section .text.start, \"ax\"",
            ".global _start",
            "_start:",
            "    xor ebp, ebp",
            "    and rsp, -16",
            "    call {start}",
            "    ud2",
            start = sym __wolfos_start,
        );
        extern "C" fn __wolfos_start(argc: usize, argv: *const *const u8) -> ! {
            $crate::wolfos::start(argc, argv, $main)
        }
        #[panic_handler]
        fn panic(info: &core::panic::PanicInfo) -> ! {
            $crate::println!("panic: {}", info.message());
            $crate::wolfos::exit(101)
        }
    };
}
