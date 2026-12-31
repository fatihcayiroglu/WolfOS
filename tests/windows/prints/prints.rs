//! `prints.exe`: finds the printers there are, says how its pages are to be, and prints
//! (ADR-0587): two pages across into a file it names, and one on the usual printer. It ends
//! with 0, or with the number of the first check that failed.
#![no_std]
#![no_main]

use core::ffi::c_void;
use core::ptr::null_mut;

type Handle = *mut c_void;

/// DOCINFO
#[repr(C)]
struct About<T> {
    size: i32,
    name: *const T,
    output: *const T,
    kind: *const T,
    how: u32,
}
/// PRINTDLG, which has no gaps in 32 bits.
#[cfg_attr(target_pointer_width = "64", repr(C))]
#[cfg_attr(target_pointer_width = "32", repr(C, packed))]
struct Question {
    size: u32,
    owner: Handle,
    mode: Handle,
    names: Handle,
    dc: Handle,
    flags: u32,
    pages: [u16; 5],
    instance: Handle,
    more: [usize; 7],
}

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn ExitProcess(code: u32) -> !;
    fn GetLastError() -> u32;
    fn GlobalLock(at: Handle) -> *mut u8;
    fn GlobalSize(at: Handle) -> usize;
}
#[cfg_attr(target_arch = "x86", link(name = "gdi32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "gdi32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn AbortDoc(dc: Handle) -> i32;
    fn CreateDCA(driver: *const u8, device: *const u8, port: *const u8, mode: *const u8) -> Handle;
    fn CreateDCW(driver: *const u16, device: *const u16, port: *const u16, mode: *const u8) -> Handle;
    fn CreateFontW(high: i32, wide: i32, a: i32, b: i32, weight: i32, italic: u32, under: u32, strike: u32, set: u32, out: u32, clip: u32, fine: u32, pitch: u32, face: *const u16) -> Handle;
    fn CreateSolidBrush(colour: u32) -> Handle;
    fn DeleteDC(dc: Handle) -> i32;
    fn Ellipse(dc: Handle, left: i32, top: i32, right: i32, bottom: i32) -> i32;
    fn EndDoc(dc: Handle) -> i32;
    fn EndPage(dc: Handle) -> i32;
    fn GetDeviceCaps(dc: Handle, what: i32) -> i32;
    fn GetPixel(dc: Handle, x: i32, y: i32) -> u32;
    fn SelectObject(dc: Handle, object: Handle) -> Handle;
    fn SetAbortProc(dc: Handle, call: Option<extern "system" fn(Handle, i32) -> i32>) -> i32;
    fn SetMapMode(dc: Handle, mode: i32) -> i32;
    fn StartDocA(dc: Handle, about: *const About<u8>) -> i32;
    fn StartDocW(dc: Handle, about: *const About<u16>) -> i32;
    fn StartPage(dc: Handle) -> i32;
    fn TextOutW(dc: Handle, x: i32, y: i32, text: *const u16, count: i32) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "winspool.drv", kind = "raw-dylib", modifiers = "+verbatim", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "winspool.drv", kind = "raw-dylib", modifiers = "+verbatim"))]
unsafe extern "system" {
    fn ClosePrinter(printer: Handle) -> i32;
    fn DeviceCapabilitiesW(name: *const u16, port: *const u16, what: u16, to: *mut u8, mode: usize) -> i32;
    fn DocumentPropertiesA(owner: Handle, printer: Handle, name: *const u8, to: *mut u8, from: *const u8, how: u32) -> i32;
    fn DocumentPropertiesW(owner: Handle, printer: Handle, name: *const u16, to: *mut u8, from: *const u8, how: u32) -> i32;
    fn EnumPrintersA(flags: u32, name: usize, level: u32, to: *mut u8, most: u32, needed: *mut u32, count: *mut u32) -> i32;
    fn EnumPrintersW(flags: u32, name: usize, level: u32, to: *mut u8, most: u32, needed: *mut u32, count: *mut u32) -> i32;
    fn GetDefaultPrinterA(to: *mut u8, count: *mut u32) -> i32;
    fn GetPrinterW(printer: Handle, level: u32, to: *mut u8, most: u32, needed: *mut u32) -> i32;
    fn OpenPrinterW(name: *const u16, to: *mut Handle, defaults: usize) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "comdlg32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "comdlg32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn PrintDlgW(question: *mut Question) -> i32;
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

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { ExitProcess(255) }
}
/// End with this number if it is not so.
fn check(number: u32, is_so: bool) {
    if !is_so {
        unsafe { ExitProcess(number) }
    }
}
const fn w<const N: usize>(text: &[u8; N]) -> [u16; N] {
    let mut out = [0; N];
    let mut n = 0;
    while n < N {
        out[n] = text[n] as u16;
        n += 1;
    }
    out
}
static PDF: [u16; 9] = w(b"PDF file\0");
static OFFICE: [u16; 5] = w(b"ofis\0");
static SPOOL: [u16; 9] = w(b"WINSPOOL\0");
static mut ROOM: [u64; 1024] = [0; 1024];

unsafe fn same(at: *const u16, text: &[u16]) -> bool {
    unsafe { !at.is_null() && text.iter().enumerate().all(|(n, unit)| at.add(n).read_unaligned() == *unit) }
}
unsafe fn short(at: *const u8, place: usize) -> i16 {
    unsafe { at.add(place).cast::<i16>().read_unaligned() }
}
static mut ASKED: i32 = 0;
extern "system" fn goes_on(_dc: Handle, _why: i32) -> i32 {
    unsafe { ASKED += 1 };
    1
}

unsafe fn finds() {
    unsafe {
        let room = (&raw mut ROOM).cast::<u8>();
        let (mut needed, mut count) = (0, 9);
        check(1, EnumPrintersW(2, 0, 2, null_mut(), 0, &mut needed, &mut count) == 0 && GetLastError() == 122);
        check(2, needed > 0 && needed < 8192 && count == 0);
        check(3, EnumPrintersW(2, 0, 2, room, needed, &mut needed, &mut count) == 1 && count == 2);
        // Thirteen addresses and eight numbers each; the second is the name.
        let word = size_of::<usize>();
        let name = |n: usize| room.add(n * (13 * word + 32) + word).cast::<*const u16>().read_unaligned();
        check(4, same(name(0), &OFFICE) && same(name(1), &PDF));
        check(5, EnumPrintersA(4 | 2, 0, 4, room, 8192, &mut needed, &mut count) == 1 && count == 2);
        let first = room.cast::<*const u8>().read_unaligned();
        check(6, core::slice::from_raw_parts(first, 5) == b"ofis\0");
        let mut long = 3;
        check(7, GetDefaultPrinterA(room, &mut long) == 0 && long == 5);
        check(8, GetDefaultPrinterA(room, &mut long) == 1 && core::slice::from_raw_parts(room, 5) == b"ofis\0");
        check(9, OpenPrinterW(w(b"kim\0").as_ptr(), &mut null_mut(), 0) == 0 && GetLastError() == 1801);
        let mut printer = null_mut();
        check(10, OpenPrinterW(OFFICE.as_ptr(), &mut printer, 0) == 1);
        check(11, GetPrinterW(printer, 5, room, 8192, &mut needed) == 1 && same(room.cast::<*const u16>().read_unaligned(), &OFFICE));
        check(12, ClosePrinter(printer) == 1 && ClosePrinter(printer) == 0);
        let papers = DeviceCapabilitiesW(OFFICE.as_ptr(), null_mut(), 2, null_mut(), 0);
        check(13, papers > 3 && DeviceCapabilitiesW(OFFICE.as_ptr(), null_mut(), 2, room, 0) == papers);
        check(14, (0..papers as usize).any(|n| short(room, 2 * n) == 9));
        check(15, DeviceCapabilitiesW(w(b"kim\0").as_ptr(), null_mut(), 2, null_mut(), 0) == -1);
    }
}

/// Two pages across, in a file.
unsafe fn writes() {
    unsafe {
        let mut mode = [0u8; 512];
        let size = DocumentPropertiesW(null_mut(), null_mut(), PDF.as_ptr(), null_mut(), null_mut(), 0);
        check(20, size == 220 && DocumentPropertiesA(null_mut(), null_mut(), c"PDF file".as_ptr().cast(), null_mut(), null_mut(), 0) == 156);
        check(21, DocumentPropertiesW(null_mut(), null_mut(), PDF.as_ptr(), mode.as_mut_ptr(), null_mut(), 2) == 1);
        check(22, short(mode.as_ptr(), 68) == 220 && short(mode.as_ptr(), 76) == 1 && short(mode.as_ptr(), 78) == 9);
        mode[76] = 2;
        // Its own mode, gone over by the printer.
        let own = mode;
        check(23, DocumentPropertiesW(null_mut(), null_mut(), PDF.as_ptr(), mode.as_mut_ptr(), own.as_ptr(), 2 | 8) == 1 && mode[76] == 2);
        check(24, CreateDCW(SPOOL.as_ptr(), w(b"kim\0").as_ptr(), null_mut(), null_mut()).is_null());
        let dc = CreateDCW(SPOOL.as_ptr(), PDF.as_ptr(), null_mut(), mode.as_ptr());
        check(25, !dc.is_null());
        // The page's size in pixels and millimetres, dots an inch, a raster printer.
        check(26, [8, 10, 110, 111, 4, 6, 88, 90, 2].map(|what| GetDeviceCaps(dc, what)) == [3508, 2480, 3508, 2480, 297, 210, 300, 300, 2]);
        check(27, StartPage(dc) == -1 && EndDoc(dc) == -1);
        let (title, path) = (w(b"Kurt\0"), w(b"C:\\kurt.pdf\0"));
        let about = About { size: size_of::<About<u16>>() as i32, name: title.as_ptr(), output: path.as_ptr(), kind: null_mut(), how: 0 };
        check(28, SetAbortProc(dc, Some(goes_on)) > 0 && StartDocW(dc, &about) > 0);
        check(29, StartPage(dc) > 0 && GetPixel(dc, 10, 10) == 0xff_ffff);
        let font = CreateFontW(-300, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 0, 0, w(b"Arial\0").as_ptr());
        SelectObject(dc, font);
        check(30, TextOutW(dc, 300, 300, w(b"Kurt ulur").as_ptr(), 9) == 1 && EndPage(dc) > 0);
        // The next page is white again, and measured in tenths of a millimetre, upwards.
        check(31, StartPage(dc) > 0 && GetPixel(dc, 400, 400) == 0xff_ffff);
        SelectObject(dc, CreateSolidBrush(0x00_00ff));
        check(32, SetMapMode(dc, 2) == 1 && Ellipse(dc, 500, -500, 1500, -1500) == 1);
        check(33, GetPixel(dc, 1000, -1000) == 0x00_00ff && EndPage(dc) > 0);
        check(34, EndDoc(dc) > 0 && ASKED == 2 && DeleteDC(dc) == 1);
        // What is let go leaves no file.
        let dc = CreateDCW(null_mut(), PDF.as_ptr(), null_mut(), null_mut());
        let nothing = w(b"C:\\nothing.pdf\0");
        let about = About { output: nothing.as_ptr(), ..about };
        check(35, StartDocW(dc, &about) > 0 && StartPage(dc) > 0 && AbortDoc(dc) > 0 && EndDoc(dc) == -1 && DeleteDC(dc) == 1);
    }
}

/// One page on the usual printer, as PrintDlg gives it without a question.
unsafe fn prints() {
    unsafe {
        let mut question = Question { size: size_of::<Question>() as u32, owner: null_mut(), mode: null_mut(), names: null_mut(), dc: null_mut(), flags: 0x500, pages: [0; 5], instance: null_mut(), more: [0; 7] };
        check(40, question.size == if size_of::<usize>() == 8 { 120 } else { 66 });
        check(41, PrintDlgW(&mut question) == 1 && !{ question.dc }.is_null());
        let (mode, names) = (question.mode, question.names);
        check(42, GlobalSize(mode) == 220 && same(GlobalLock(mode).cast(), &OFFICE));
        let names = GlobalLock(names);
        check(43, same(names.add(2 * short(names, 2) as usize).cast(), &OFFICE));
        check(44, DeleteDC(question.dc) == 1);
        // By the older functions, on a small sheet, with copies, in gray.
        let mut mode = [0u8; 156];
        check(45, DocumentPropertiesA(null_mut(), null_mut(), c"ofis".as_ptr().cast(), mode.as_mut_ptr(), null_mut(), 2) == 1);
        for (at, value) in [(46, 11u8), (54, 3), (60, 1)] {
            mode[at] = value;
        }
        let dc = CreateDCA(null_mut(), c"ofis".as_ptr().cast(), null_mut(), mode.as_ptr());
        check(46, GetDeviceCaps(dc, 8) == 1748);
        let about = About { size: size_of::<About<u8>>() as i32, name: c"Mektup".as_ptr().cast(), output: null_mut(), kind: null_mut(), how: 0 };
        check(47, StartDocA(dc, &about) > 0);
        check(48, StartPage(dc) > 0 && Ellipse(dc, 100, 100, 900, 900) == 1 && EndPage(dc) > 0);
        check(49, EndDoc(dc) > 0 && DeleteDC(dc) == 1);
    }
}

#[unsafe(no_mangle)]
extern "system" fn mainCRTStartup() -> ! {
    unsafe {
        finds();
        writes();
        prints();
        ExitProcess(0)
    }
}
