//! `gui.exe`: what Windows programs with windows rely on (ADR-0518). First it
//! asks the system it runs on, and says every check; then its window stays,
//! says what the person does with it, and ends with how many checks failed.
#![no_std]
#![no_main]

mod more;

use core::ffi::c_void;
use core::fmt::Write;
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicI64, AtomicU32, AtomicUsize, Ordering::SeqCst};

type Window = usize;
/// Where a dialog has a word for the program: behind two of the system's.
const OWN: i32 = 2 * size_of::<usize>() as i32;
type Dc = usize;
type Proc = extern "system" fn(Window, u32, usize, isize) -> isize;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Point {
    x: i32,
    y: i32,
}
#[repr(C)]
#[derive(Default)]
struct Message {
    window: Window,
    what: u32,
    w: usize,
    l: isize,
    time: u32,
    at: Point,
}
#[repr(C)]
struct Class {
    size: u32,
    style: u32,
    proc: Proc,
    class_extra: i32,
    window_extra: i32,
    instance: usize,
    icon: usize,
    cursor: usize,
    background: usize,
    menu: usize,
    name: *const u16,
    small: usize,
}
#[repr(C)]
struct Paint {
    dc: Dc,
    erase: i32,
    place: Rect,
    more: [u32; 10],
}
#[repr(C)]
struct Dib {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bits: u16,
    compression: u32,
    bytes: u32,
    more: [i32; 4],
}
#[repr(C)]
#[derive(Default)]
struct Bars {
    size: u32,
    mask: u32,
    min: i32,
    max: i32,
    page: u32,
    at: i32,
    track: i32,
}

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn GetStdHandle(which: u32) -> usize;
    fn WriteFile(file: usize, from: *const u8, bytes: u32, done: *mut u32, overlapped: usize) -> i32;
    /// FILE_APPEND_DATA, OPEN_ALWAYS
    fn CreateFileW(name: *const u16, rights: u32, share: u32, security: usize, how: u32, flags: u32, like: usize) -> usize;
    fn CloseHandle(handle: usize) -> i32;
    fn ExitProcess(code: u32) -> !;
    fn GetModuleHandleW(name: *const u16) -> usize;
    fn GlobalAlloc(flags: u32, bytes: usize) -> usize;
    fn GlobalLock(at: usize) -> *mut u8;
    fn GlobalUnlock(at: usize) -> i32;
    fn CreateThread(security: usize, stack: usize, start: extern "system" fn(usize) -> u32, with: usize, flags: u32, id: *mut u32) -> usize;
    fn WaitForSingleObject(handle: usize, milliseconds: u32) -> u32;
    fn FindResourceW(module: usize, name: usize, kind: usize) -> usize;
    fn LoadResource(module: usize, found: usize) -> usize;
    fn LockResource(at: usize) -> *const u8;
    fn SizeofResource(module: usize, found: usize) -> u32;
}
#[cfg_attr(target_arch = "x86", link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "user32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn RegisterClassExW(class: *const Class) -> u16;
    fn CreateWindowExW(ex: u32, class: *const u16, name: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: Window, menu: usize, instance: usize, with: usize) -> Window;
    fn CreateWindowExA(ex: u32, class: *const u8, name: *const u8, style: u32, x: i32, y: i32, w: i32, h: i32, parent: Window, menu: usize, instance: usize, with: usize) -> Window;
    fn PrintWindow(window: Window, dc: Dc, flags: u32) -> i32;
    fn DefWindowProcW(window: Window, what: u32, w: usize, l: isize) -> isize;
    fn CallWindowProcW(proc: isize, window: Window, what: u32, w: usize, l: isize) -> isize;
    fn DestroyWindow(window: Window) -> i32;
    fn IsWindow(window: Window) -> i32;
    fn ShowWindow(window: Window, how: i32) -> i32;
    fn UpdateWindow(window: Window) -> i32;
    fn SetWindowPos(window: Window, after: Window, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32;
    fn GetClientRect(window: Window, to: *mut Rect) -> i32;
    fn GetWindowRect(window: Window, to: *mut Rect) -> i32;
    fn AdjustWindowRectEx(place: *mut Rect, style: u32, menu: i32, ex: u32) -> i32;
    fn MapWindowPoints(from: Window, to: Window, points: *mut Point, count: u32) -> i32;
    fn InvalidateRect(window: Window, place: *const Rect, erase: i32) -> i32;
    fn BeginPaint(window: Window, to: *mut Paint) -> Dc;
    fn EndPaint(window: Window, from: *const Paint) -> i32;
    fn GetDC(window: Window) -> Dc;
    fn ReleaseDC(window: Window, dc: Dc) -> i32;
    #[cfg_attr(target_arch = "x86", link_name = "SetWindowLongW")]
    fn SetWindowLongPtrW(window: Window, at: i32, to: isize) -> isize;
    #[cfg_attr(target_arch = "x86", link_name = "GetWindowLongW")]
    fn GetWindowLongPtrW(window: Window, at: i32) -> isize;
    fn SetWindowTextW(window: Window, text: *const u16) -> i32;
    fn GetWindowTextW(window: Window, to: *mut u16, room: i32) -> i32;
    fn GetWindowTextA(window: Window, to: *mut u8, room: i32) -> i32;
    fn GetClassNameW(window: Window, to: *mut u16, room: i32) -> i32;
    fn GetParent(window: Window) -> Window;
    fn EnumChildWindows(window: Window, call: extern "system" fn(Window, isize) -> i32, with: isize) -> i32;
    fn SendMessageW(window: Window, what: u32, w: usize, l: isize) -> isize;
    fn SendMessageA(window: Window, what: u32, w: usize, l: isize) -> isize;
    fn PostMessageW(window: Window, what: u32, w: usize, l: isize) -> i32;
    fn PostQuitMessage(code: i32);
    fn GetMessageW(to: *mut Message, window: Window, first: u32, last: u32) -> i32;
    fn PeekMessageW(to: *mut Message, window: Window, first: u32, last: u32, flags: u32) -> i32;
    fn TranslateMessage(m: *const Message) -> i32;
    fn DispatchMessageW(m: *const Message) -> isize;
    fn TranslateAcceleratorW(window: Window, keys: usize, m: *const Message) -> i32;
    fn LoadAcceleratorsW(module: usize, name: usize) -> usize;
    fn SetTimer(window: Window, id: usize, milliseconds: u32, call: usize) -> usize;
    fn KillTimer(window: Window, id: usize) -> i32;
    fn SetFocus(window: Window) -> Window;
    fn GetFocus() -> Window;
    fn EnableWindow(window: Window, on: i32) -> i32;
    fn LoadMenuW(module: usize, name: usize) -> usize;
    fn SetMenu(window: Window, menu: usize) -> i32;
    fn GetSubMenu(menu: usize, n: i32) -> usize;
    fn GetMenuState(menu: usize, id: u32, flags: u32) -> u32;
    fn CheckMenuItem(menu: usize, id: u32, how: u32) -> u32;
    fn GetMenuStringW(menu: usize, id: u32, to: *mut u16, room: i32, flags: u32) -> i32;
    fn GetMenuItemCount(menu: usize) -> i32;
    fn CreatePopupMenu() -> usize;
    fn AppendMenuW(menu: usize, flags: u32, id: usize, text: *const u16) -> i32;
    fn TrackPopupMenu(menu: usize, flags: u32, x: i32, y: i32, zero: i32, window: Window, place: *const Rect) -> i32;
    fn DestroyMenu(menu: usize) -> i32;
    fn DialogBoxParamW(module: usize, name: usize, owner: Window, proc: Proc, with: isize) -> isize;
    fn EndDialog(window: Window, answer: isize) -> i32;
    fn GetDlgItem(window: Window, id: i32) -> Window;
    fn GetNextDlgTabItem(window: Window, from: Window, back: i32) -> Window;
    fn SetDlgItemTextW(window: Window, id: i32, text: *const u16) -> i32;
    fn GetDlgItemTextW(window: Window, id: i32, to: *mut u16, room: i32) -> u32;
    fn SetDlgItemInt(window: Window, id: i32, value: u32, signed: i32) -> i32;
    fn GetDlgItemInt(window: Window, id: i32, fine: *mut i32, signed: i32) -> u32;
    fn CheckRadioButton(window: Window, first: i32, last: i32, which: i32) -> i32;
    fn IsDlgButtonChecked(window: Window, id: i32) -> u32;
    fn IsDialogMessageW(window: Window, m: *const Message) -> i32;
    fn MessageBoxW(window: Window, text: *const u16, title: *const u16, kind: u32) -> i32;
    fn LoadStringW(module: usize, number: u32, to: *mut u16, room: i32) -> i32;
    fn LoadIconW(module: usize, name: usize) -> usize;
    fn LoadCursorW(module: usize, name: usize) -> usize;
    fn LoadBitmapW(module: usize, name: usize) -> usize;
    fn DrawIconEx(dc: Dc, x: i32, y: i32, icon: usize, w: i32, h: i32, step: u32, brush: usize, flags: u32) -> i32;
    fn DrawTextW(dc: Dc, text: *const u16, count: i32, place: *mut Rect, format: u32) -> i32;
    fn FillRect(dc: Dc, place: *const Rect, brush: usize) -> i32;
    fn SetScrollInfo(window: Window, which: i32, info: *const Bars, draw: i32) -> i32;
    fn GetScrollInfo(window: Window, which: i32, info: *mut Bars) -> i32;
    fn OpenClipboard(window: Window) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn SetClipboardData(kind: u32, data: usize) -> usize;
    fn GetClipboardData(kind: u32) -> usize;
    fn CharUpperW(at: usize) -> usize;
    fn GetSysColor(which: i32) -> u32;
    fn GetSystemMetrics(which: i32) -> i32;
}
#[link(name = "user32", kind = "raw-dylib")]
unsafe extern "C" {
    fn wsprintfW(to: *mut u16, format: *const u16, ...) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "gdi32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "gdi32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn CreateCompatibleDC(dc: Dc) -> Dc;
    fn DeleteDC(dc: Dc) -> i32;
    fn CreateDIBSection(dc: Dc, info: *const Dib, usage: u32, to: *mut *mut u32, mapping: usize, offset: u32) -> usize;
    fn CreateCompatibleBitmap(dc: Dc, w: i32, h: i32) -> usize;
    fn SelectObject(dc: Dc, object: usize) -> usize;
    fn DeleteObject(object: usize) -> i32;
    fn CreateSolidBrush(colour: u32) -> usize;
    fn CreatePen(style: i32, width: i32, colour: u32) -> usize;
    fn GetStockObject(n: i32) -> usize;
    fn Rectangle(dc: Dc, l: i32, t: i32, r: i32, b: i32) -> i32;
    fn Ellipse(dc: Dc, l: i32, t: i32, r: i32, b: i32) -> i32;
    fn MoveToEx(dc: Dc, x: i32, y: i32, old: *mut Point) -> i32;
    fn LineTo(dc: Dc, x: i32, y: i32) -> i32;
    fn Polygon(dc: Dc, points: *const Point, count: i32) -> i32;
    fn BitBlt(dc: Dc, x: i32, y: i32, w: i32, h: i32, from: Dc, sx: i32, sy: i32, rop: u32) -> i32;
    fn StretchBlt(dc: Dc, x: i32, y: i32, w: i32, h: i32, from: Dc, sx: i32, sy: i32, sw: i32, sh: i32, rop: u32) -> i32;
    fn GetPixel(dc: Dc, x: i32, y: i32) -> u32;
    fn SetPixel(dc: Dc, x: i32, y: i32, colour: u32) -> u32;
    fn SetTextColor(dc: Dc, colour: u32) -> u32;
    fn SetBkColor(dc: Dc, colour: u32) -> u32;
    fn SetBkMode(dc: Dc, mode: i32) -> i32;
    fn TextOutW(dc: Dc, x: i32, y: i32, text: *const u16, count: i32) -> i32;
    fn GetTextExtentPoint32W(dc: Dc, text: *const u16, count: i32, to: *mut Point) -> i32;
    fn CreateFontW(h: i32, w: i32, e: i32, o: i32, weight: i32, i: u32, u: u32, s: u32, set: u32, out: u32, clip: u32, quality: u32, pitch: u32, face: *const u16) -> usize;
    fn CreateRectRgn(l: i32, t: i32, r: i32, b: i32) -> usize;
    fn CombineRgn(to: usize, a: usize, b: usize, how: i32) -> i32;
    fn PtInRegion(region: usize, x: i32, y: i32) -> i32;
    fn SelectClipRgn(dc: Dc, region: usize) -> i32;
    fn SaveDC(dc: Dc) -> i32;
    fn RestoreDC(dc: Dc, to: i32) -> i32;
    fn SetViewportOrgEx(dc: Dc, x: i32, y: i32, old: *mut Point) -> i32;
}

#[link(name = "msvcrt", kind = "raw-dylib")]
#[allow(dead_code, reason = "only the compiler calls them")]
unsafe extern "C" {
    fn memcpy(to: *mut c_void, from: *const c_void, count: usize) -> *mut c_void;
    fn memmove(to: *mut c_void, from: *const c_void, count: usize) -> *mut c_void;
    fn memset(to: *mut c_void, byte: i32, count: usize) -> *mut c_void;
    fn memcmp(a: *const c_void, b: *const c_void, count: usize) -> i32;
}

/// What a program that knows of numbers with points has.
#[unsafe(no_mangle)]
static _fltused: i32 = 0;
#[unsafe(no_mangle)]
extern "system" fn __CxxFrameHandler3() -> ! {
    unsafe { ExitProcess(98) }
}
#[panic_handler]
fn panicked(info: &core::panic::PanicInfo) -> ! {
    let _ = writeln!(Out, "GUI panicked: {info}");
    unsafe { ExitProcess(99) }
}
struct Out;
impl Write for Out {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        let mut done = 0;
        unsafe { WriteFile(GetStdHandle(-11i32 as u32), text.as_ptr(), text.len() as u32, &mut done, 0) };
        Ok(())
    }
}
/// A line at once.
struct Line([u8; 160], usize);
impl Write for Line {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        let count = text.len().min(self.0.len() - self.1);
        self.0[self.1..][..count].copy_from_slice(&text.as_bytes()[..count]);
        self.1 += count;
        Ok(())
    }
}
fn say(words: core::fmt::Arguments<'_>) {
    let mut line = Line([0; 160], 0);
    let _ = writeln!(line, "{words}");
    let _ = Out.write_str(core::str::from_utf8(&line.0[..line.1]).unwrap_or("?\n"));
    // And at the end of a file, where who runs the check can read it.
    unsafe {
        let file = CreateFileW(wide("C:\\gui.txt").at(), 4, 3, 0, 4, 0, 0);
        WriteFile(file, line.0.as_ptr(), line.1 as u32, &mut 0, 0);
        CloseHandle(file);
    }
}
static FAILED: AtomicU32 = AtomicU32::new(0);
fn check(what: &str, fine: bool) {
    if !fine {
        FAILED.fetch_add(1, SeqCst);
        say(format_args!("GUI {what}: WRONG"));
    }
}
fn same<T: PartialEq + core::fmt::Debug>(what: &str, got: T, wanted: T) {
    if got != wanted {
        FAILED.fetch_add(1, SeqCst);
        say(format_args!("GUI {what}: WRONG: {got:?}, not {wanted:?}"));
    }
}

struct Wide([u16; 64], usize);
fn wide(text: &str) -> Wide {
    let mut out = Wide([0; 64], 0);
    for unit in text.encode_utf16().take(63) {
        out.0[out.1] = unit;
        out.1 += 1;
    }
    out
}
impl Wide {
    fn at(&self) -> *const u16 {
        self.0.as_ptr()
    }
    fn is(&self, text: &str) -> bool {
        let end = self.0.iter().position(|&u| u == 0).unwrap_or(64);
        text.encode_utf16().eq(self.0[..end].iter().copied())
    }
}
fn text_of(window: Window) -> Wide {
    let mut out = wide("");
    unsafe { GetWindowTextW(window, out.0.as_mut_ptr(), 64) };
    out
}
fn module() -> usize {
    unsafe { GetModuleHandleW(null()) }
}

const CREATE: u32 = 1;
const DESTROY: u32 = 2;
const SIZE: u32 = 5;
const SETTEXT: u32 = 0xc;
const PAINT: u32 = 0xf;
const CLOSE: u32 = 0x10;
const KEYDOWN: u32 = 0x100;
const CHAR: u32 = 0x102;
const INITDIALOG: u32 = 0x110;
const COMMAND: u32 = 0x111;
const TIMER: u32 = 0x113;
const LBUTTONDOWN: u32 = 0x201;
const RBUTTONUP: u32 = 0x205;
const USER: u32 = 0x400;
const CHILD: u32 = 0x5000_0000;
const OVERLAPPED: u32 = 0xcf_0000;

/// A picture to draw on, 32 bits a pixel, from the top.
struct Canvas {
    dc: Dc,
    bitmap: usize,
    old: usize,
    pixels: *mut u32,
}
const SIDE: i32 = 64;
impl Canvas {
    fn new() -> Self {
        unsafe {
            let dc = CreateCompatibleDC(0);
            let info = Dib { size: 40, width: SIDE, height: -SIDE, planes: 1, bits: 32, compression: 0, bytes: 0, more: [0; 4] };
            let mut pixels = null_mut();
            let bitmap = CreateDIBSection(dc, &info, 0, &mut pixels, 0, 0);
            let old = SelectObject(dc, bitmap);
            check("a DIB section", dc != 0 && bitmap != 0 && !pixels.is_null() && old != 0);
            Self { dc, bitmap, old, pixels }
        }
    }
    /// As 0xRRGGBB, straight from its memory.
    fn at(&self, x: i32, y: i32) -> u32 {
        unsafe { self.pixels.add((y * SIDE + x) as usize).read_volatile() & 0xff_ffff }
    }
    fn clear(&self) {
        unsafe { (0..(SIDE * SIDE) as usize).for_each(|n| self.pixels.add(n).write_volatile(0)) };
    }
    fn count(&self, colour: u32) -> usize {
        (0..SIDE * SIDE).filter(|n| self.at(n % SIDE, n / SIDE) == colour).count()
    }
}
impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            check("a picture is given back", DeleteObject(self.bitmap) != 0 && DeleteDC(self.dc) != 0);
        }
    }
}

fn drawing() {
    let c = Canvas::new();
    unsafe {
        // COLORREFs have red lowest.
        let (red, blue) = (CreateSolidBrush(0x0000ff), CreatePen(0, 1, 0xff0000));
        let (old_brush, old_pen) = (SelectObject(c.dc, red), SelectObject(c.dc, blue));
        Rectangle(c.dc, 2, 3, 12, 9);
        same("Rectangle's edge", (c.at(2, 3), c.at(11, 8), c.at(12, 9), c.at(1, 3)), (0xff, 0xff, 0, 0));
        same("Rectangle's inside", (c.at(3, 4), c.count(0xff0000)), (0xff0000, 8 * 4));
        same("GetPixel", (GetPixel(c.dc, 3, 4), GetPixel(c.dc, 2, 3), GetPixel(c.dc, -1, 3)), (0x0000ff, 0xff0000, 0xffff_ffff));
        c.clear();
        MoveToEx(c.dc, 0, 0, null_mut());
        LineTo(c.dc, 10, 5);
        same("LineTo leaves the last point", (c.count(0xff), c.at(0, 0), c.at(10, 5)), (10, 0xff, 0));
        c.clear();
        SelectObject(c.dc, GetStockObject(8));
        Ellipse(c.dc, 0, 0, 41, 41);
        let area = c.count(0xff0000);
        check("Ellipse", (1150..1330).contains(&area) && c.at(20, 20) == 0xff0000 && c.at(1, 1) == 0);
        c.clear();
        Polygon(c.dc, [Point { x: 0, y: 0 }, Point { x: 40, y: 0 }, Point { x: 0, y: 40 }].as_ptr(), 3);
        check("Polygon", (740..860).contains(&c.count(0xff0000)) && c.at(35, 35) == 0);
        // Regions.
        c.clear();
        let (a, b) = (CreateRectRgn(0, 0, 20, 20), CreateRectRgn(10, 10, 30, 30));
        same("CombineRgn", (CombineRgn(a, a, b, 4), PtInRegion(a, 5, 5), PtInRegion(a, 15, 15)), (3, 1, 0));
        SaveDC(c.dc);
        SelectClipRgn(c.dc, a);
        SetViewportOrgEx(c.dc, 5, 5, null_mut());
        FillRect(c.dc, &Rect { left: -5, top: -5, right: 50, bottom: 50 }, red);
        RestoreDC(c.dc, -1);
        same("what is clipped", (c.count(0xff0000), c.at(15, 15), c.at(0, 0)), (300, 0, 0xff0000));
        DeleteObject(a);
        DeleteObject(b);
        // Blits.
        let d = Canvas::new();
        BitBlt(d.dc, 3, 3, 10, 10, c.dc, 5, 5, 0xcc_0020);
        same("BitBlt", (d.at(3, 3), d.at(7, 7), d.at(12, 12), d.count(0xff0000)), (0xff0000, 0xff0000, 0, 75));
        d.clear();
        StretchBlt(d.dc, 0, 0, 40, 40, c.dc, 0, 0, 20, 20, 0xcc_0020);
        same("StretchBlt", (d.count(0xff0000), d.at(19, 19), d.at(20, 20)), (1200, 0xff0000, 0));
        SetPixel(d.dc, 1, 1, 0x030201);
        same("SetPixel", (d.at(1, 1), GetPixel(d.dc, 1, 1)), (0x010203, 0x030201));
        // Resources.
        let bitmap = LoadBitmapW(module(), 10);
        let m = CreateCompatibleDC(0);
        let old = SelectObject(m, bitmap);
        same("a bitmap of its own", [0, 1, 2, 3].map(|x| GetPixel(m, x, 0)), [0x0000ff, 0x00ff00, 0xff0000, 0xffffff]);
        SelectObject(m, old);
        DeleteDC(m);
        DeleteObject(bitmap);
        d.clear();
        check("an icon of its own", DrawIconEx(d.dc, 0, 0, LoadIconW(module(), 11), 16, 16, 0, 0, 3) != 0);
        same("the icon", (d.count(0x2040c0), d.at(4, 4), d.at(3, 4)), (64, 0x2040c0, 0));
        // Text.
        d.clear();
        let (hello, mut size, mut small) = (wide("Hello"), Point::default(), Point::default());
        let font = CreateFontW(-24, 0, 0, 0, 700, 0, 0, 0, 1, 0, 0, 0, 0, wide("Arial").at());
        GetTextExtentPoint32W(d.dc, hello.at(), 5, &mut small);
        let old = SelectObject(d.dc, font);
        GetTextExtentPoint32W(d.dc, hello.at(), 5, &mut size);
        check("a larger font is larger", size.x > small.x && size.y > small.y && size.y >= 24);
        SetTextColor(d.dc, 0x00ff00);
        SetBkMode(d.dc, 1);
        TextOutW(d.dc, 0, 0, hello.at(), 5);
        check("TextOut", d.count(0x00ff00) > 40 && d.count(0) > 1000);
        SetBkMode(d.dc, 2);
        SetBkColor(d.dc, 0xffffff);
        d.clear();
        TextOutW(d.dc, 0, 0, hello.at(), 1);
        check("the back of a text", d.count(0xffffff) > 100);
        SelectObject(d.dc, old);
        DeleteObject(font);
        let many = wide("one two three four");
        let mut place = Rect { left: 0, top: 0, right: 60, bottom: 0 };
        let high = DrawTextW(d.dc, many.at(), -1, &mut place, 0x410);
        check("DrawText breaks lines", high == place.bottom && high >= 2 * small.y && place.right <= 60);
        SelectObject(c.dc, old_brush);
        SelectObject(c.dc, old_pen);
        check("they are given back", DeleteObject(red) != 0 && DeleteObject(blue) != 0);
    }
    say(format_args!("GUI drawing"));
}

/// What the test window was told: how often it was made, painted, destroyed,
/// and the last size and command.
static TOLD: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];
static TICKS: AtomicU32 = AtomicU32::new(0);
extern "system" fn tested(window: Window, what: u32, w: usize, l: isize) -> isize {
    match what {
        CREATE => TOLD[0].fetch_add(1, SeqCst),
        DESTROY => TOLD[2].fetch_add(1, SeqCst),
        SIZE => TOLD[3].swap(l as usize, SeqCst),
        COMMAND => TOLD[4].swap(w, SeqCst),
        TIMER => TICKS.fetch_add(1, SeqCst) as usize,
        PAINT => {
            TOLD[1].fetch_add(1, SeqCst);
            let mut paint = Paint { dc: 0, erase: 0, place: Rect::default(), more: [0; 10] };
            unsafe {
                let dc = BeginPaint(window, &mut paint);
                let brush = CreateSolidBrush(0x204060);
                FillRect(dc, &Rect { left: 10, top: 10, right: 20, bottom: 20 }, brush);
                DeleteObject(brush);
                EndPaint(window, &paint);
            }
            return 0;
        }
        0x401 => return w as isize * 2,
        _ => return unsafe { DefWindowProcW(window, what, w, l) },
    };
    0
}
extern "system" fn counts(_: Window, with: isize) -> i32 {
    unsafe { *(with as *mut i32) += 1 };
    1
}
static OLD: AtomicI64 = AtomicI64::new(0);
extern "system" fn over(window: Window, what: u32, w: usize, l: isize) -> isize {
    if what == USER + 7 {
        return 77;
    }
    unsafe { CallWindowProcW(OLD.load(SeqCst) as isize, window, what, w, l) }
}
extern "system" fn sends(window: usize) -> u32 {
    unsafe { SendMessageW(window, 0x401, 21, 0) as u32 }
}
fn register(name: &str, proc: Proc) {
    let name = wide(name);
    unsafe {
        let class = Class { size: size_of::<Class>() as u32, style: 3, proc, class_extra: 0, window_extra: 8, instance: module(), icon: LoadIconW(module(), 11), cursor: LoadCursorW(0, 32512), background: 6, menu: 0, name: name.at(), small: 0 };
        check("a class", RegisterClassExW(&class) != 0);
        check("not twice", RegisterClassExW(&class) == 0);
    }
}
/// Everything that is waiting.
fn pump() {
    let mut m = Message::default();
    unsafe {
        while PeekMessageW(&mut m, 0, 0, 0, 1) != 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}
fn told(n: usize) -> usize {
    TOLD[n].load(SeqCst)
}

fn windows() {
    register("Tested", tested);
    unsafe {
        let mut place = Rect { left: 0, top: 0, right: 200, bottom: 120 };
        AdjustWindowRectEx(&mut place, OVERLAPPED, 0, 0);
        let window = CreateWindowExW(0, wide("tested").at(), wide("Grüße").at(), OVERLAPPED, 50, 60, place.right - place.left, place.bottom - place.top, 0, 0, module(), 0);
        check("a window", window != 0 && told(0) == 1 && IsWindow(window) != 0);
        let mut inside = Rect::default();
        GetClientRect(window, &mut inside);
        same("AdjustWindowRect", inside, Rect { left: 0, top: 0, right: 200, bottom: 120 });
        check("its title", text_of(window).is("Grüße"));
        let mut bytes = [0u8; 16];
        same("in UTF-8", (GetWindowTextA(window, bytes.as_mut_ptr(), 16), &bytes[..7]), (7, "Grüße".as_bytes()));
        ShowWindow(window, 5);
        UpdateWindow(window);
        check("painted", told(1) >= 1);
        let dc = GetDC(window);
        same("what is on it", (GetPixel(dc, 10, 10), GetPixel(dc, 19, 19), GetPixel(dc, 20, 20)), (0x204060, 0x204060, GetSysColor(5)));
        ReleaseDC(window, dc);
        InvalidateRect(window, null(), 1);
        let before = told(1);
        pump();
        same("painted again, once", told(1), before + 1);
        SetWindowPos(window, 0, 70, 80, 300, 200, 0x14);
        let mut at = Rect::default();
        GetWindowRect(window, &mut at);
        same("SetWindowPos", (at.left, at.top, at.right - at.left, at.bottom - at.top), (70, 80, 300, 200));
        GetClientRect(window, &mut inside);
        same("WM_SIZE", told(3), (inside.right | inside.bottom << 16) as usize);
        let mut point = Point { x: 0, y: 0 };
        MapWindowPoints(window, 0, &mut point, 1);
        check("MapWindowPoints", point.x >= at.left && point.y > at.top + 10);
        // Another thread's words wait for this one.
        let thread = CreateThread(0, 0, sends, window, 0, null_mut());
        for _ in 0..200 {
            pump();
            if WaitForSingleObject(thread, 5) == 0 {
                break;
            }
        }
        check("SendMessage from a thread", WaitForSingleObject(thread, 0) == 0);
        SetWindowLongPtrW(window, 0, 0x1234_5678_9abc_u64 as isize);
        same("a window's own words", GetWindowLongPtrW(window, 0), 0x1234_5678_9abc_u64 as isize);
        // Subclassing, and children.
        let child = CreateWindowExA(0, c"BUTTON".as_ptr().cast(), c"&Press".as_ptr().cast(), CHILD, 5, 5, 60, 22, window, 7, module(), 0);
        OLD.store(SetWindowLongPtrW(child, -4, over as *const () as isize) as i64, SeqCst);
        same("a procedure before another", (SendMessageW(child, USER + 7, 0, 0), text_of(child).is("&Press")), (77, true));
        SendMessageW(child, 0xf5, 0, 0);
        same("BM_CLICK", told(4), 7);
        let mut count = 0;
        EnumChildWindows(window, counts, &raw mut count as isize);
        same("children", (count, GetParent(child)), (1, window));
        // Timers.
        same("SetTimer", SetTimer(window, 3, 20, 0), 3);
        let mut m = Message::default();
        while TICKS.load(SeqCst) < 2 && GetMessageW(&mut m, 0, 0, 0) > 0 {
            DispatchMessageW(&m);
        }
        check("KillTimer", KillTimer(window, 3) != 0 && KillTimer(window, 3) == 0);
        // Keys that stand for commands.
        let keys = LoadAcceleratorsW(module(), 14);
        let press = Message { window, what: KEYDOWN, w: 0x74, ..Message::default() };
        same("an accelerator", (TranslateAcceleratorW(window, keys, &press), told(4)), (1, 105 | 1 << 16));
        let press = Message { w: 0x75, ..press };
        same("another key", TranslateAcceleratorW(window, keys, &press), 0);
        check("DestroyWindow", DestroyWindow(window) != 0);
        same("all are gone", (IsWindow(window), IsWindow(child), told(2)), (0, 0, 1));
    }
    say(format_args!("GUI windows"));
}

fn menus() {
    unsafe {
        let menu = LoadMenuW(module(), 12);
        let file = GetSubMenu(menu, 0);
        same("a menu's lines", (GetMenuItemCount(menu), GetMenuItemCount(file)), (2, 6));
        same("their states", [100, 101, 102].map(|id| GetMenuState(menu, id, 0) & 0xf), [0, 8, 1]);
        same("CheckMenuItem", (CheckMenuItem(menu, 101, 0), GetMenuState(menu, 101, 0) & 8), (8, 0));
        let mut text = wide("");
        GetMenuStringW(menu, 103, text.0.as_mut_ptr(), 64, 0);
        check("GetMenuString", text.is("&Deeper"));
        let own = CreatePopupMenu();
        same("AppendMenu", (AppendMenuW(own, 0, 9, wide("Nine").at()), GetMenuItemCount(own)), (1, 1));
        check("DestroyMenu", DestroyMenu(own) != 0 && DestroyMenu(menu) != 0 && GetMenuItemCount(menu) == -1);
    }
    say(format_args!("GUI menus"));
}

fn send_text(window: Window, what: u32, w: usize, text: &str) -> isize {
    unsafe { SendMessageW(window, what, w, wide(text).at() as isize) }
}
fn controls() {
    unsafe {
        let parent = CreateWindowExW(0, wide("Tested").at(), null(), 0x8000_0000, 0, 0, 300, 300, 0, 0, module(), 0);
        let make = |class: &str, style: u32, id: usize| {
            let window = CreateWindowExW(0, wide(class).at(), null(), CHILD | style, 0, 0, 100, 80, parent, id, module(), 0);
            check(class, window != 0);
            window
        };
        // A field of several lines.
        let edit = make("EDIT", 0x4 | 0x40 | 0x20_0000, 1);
        send_text(edit, SETTEXT, 0, "one\r\ntwo\r\nthree");
        same("lines", (SendMessageW(edit, 0xba, 0, 0), SendMessageW(edit, 0xbb, 2, 0), SendMessageW(edit, 0xc9, 6, 0)), (3, 10, 1));
        SendMessageW(edit, 0xb1, 5, 8);
        send_text(edit, 0xc2, 1, "2");
        check("a part replaced", text_of(edit).is("one\r\n2\r\nthree"));
        check("undone", SendMessageW(edit, 0xc7, 0, 0) != 0 && text_of(edit).is("one\r\ntwo\r\nthree"));
        SendMessageW(edit, 0xb1, 0, 0);
        "aé".encode_utf16().for_each(|u| {
            SendMessageW(edit, CHAR, u.into(), 1);
        });
        SendMessageW(edit, CHAR, 8, 1);
        check("written into", text_of(edit).is("aone\r\ntwo\r\nthree"));
        // The clipboard, by the field and by hand.
        SendMessageW(edit, 0xb1, 0, 4);
        SendMessageW(edit, 0x301, 0, 0);
        OpenClipboard(parent);
        let data = GetClipboardData(1);
        check("copied", data != 0 && core::slice::from_raw_parts(GlobalLock(data), 5) == b"aone\0");
        GlobalUnlock(data);
        EmptyClipboard();
        let text = wide("ğü");
        let memory = GlobalAlloc(2, 6);
        core::ptr::copy_nonoverlapping(text.at().cast(), GlobalLock(memory), 6);
        GlobalUnlock(memory);
        SetClipboardData(13, memory);
        CloseClipboard();
        SendMessageW(edit, 0x302, 0, 0);
        check("pasted", text_of(edit).is("ğü\r\ntwo\r\nthree"));
        // A sorted list, and one with several chosen.
        let list = make("LISTBOX", 0x3, 2);
        ["pear", "Apple", "fig"].iter().for_each(|t| {
            send_text(list, 0x180, 0, t);
        });
        let mut text = wide("");
        SendMessageW(list, 0x189, 0, text.0.as_mut_ptr() as isize);
        same("sorted", (text.is("Apple"), SendMessageW(list, 0x18b, 0, 0), send_text(list, 0x18f, usize::MAX, "PE")), (true, 3, 2));
        SendMessageW(list, 0x19a, 1, 0x1_2345_6789_u64 as isize);
        SendMessageW(list, 0x186, 1, 0);
        same("chosen", (SendMessageW(list, 0x188, 0, 0), SendMessageW(list, 0x199, 1, 0), SendMessageW(list, 0x182, 0, 0)), (1, 0x1_2345_6789_u64 as isize, 2));
        same("one is gone", (SendMessageW(list, 0x188, 0, 0), SendMessageW(list, 0x186, 9, 0)), (0, -1));
        let several = make("LISTBOX", 0x8, 3);
        ["a", "b", "c"].iter().for_each(|t| {
            SendMessageA(several, 0x180, 0, alloc_c(t).as_ptr() as isize);
        });
        SendMessageW(several, 0x185, 1, 0);
        SendMessageW(several, 0x185, 1, 2);
        let mut which = [9i32; 3];
        same("several chosen", (SendMessageW(several, 0x190, 0, 0), SendMessageW(several, 0x191, 3, which.as_mut_ptr() as isize), which), (2, 2, [0, 2, 9]));
        // A box with a list.
        let combo = make("COMBOBOX", 0x3 | 0x20_0000, 4);
        ["x", "yy", "zzz"].iter().for_each(|t| {
            send_text(combo, 0x143, 0, t);
        });
        same("a combo box", (SendMessageW(combo, 0x146, 0, 0), SendMessageW(combo, 0x147, 0, 0), SendMessageW(combo, 0x14e, 1, 0)), (3, -1, 1));
        check("its text", text_of(combo).is("yy"));
        SetFocus(combo);
        TOLD[4].store(0, SeqCst);
        SendMessageW(combo, KEYDOWN, 0x28, 0);
        same("an arrow in it", (SendMessageW(combo, 0x147, 0, 0), told(4)), (2, 4 | 1 << 16));
        // Check boxes, bars.
        let mark = make("BUTTON", 3, 5);
        SendMessageW(mark, 0xf5, 0, 0);
        same("a check box", SendMessageW(mark, 0xf0, 0, 0), 1);
        let bar = make("SCROLLBAR", 1, 6);
        let info = Bars { size: 28, mask: 7, min: 0, max: 99, page: 10, at: 95, track: 0 };
        same("a bar ends where its page does", SetScrollInfo(bar, 2, &info, 1), 90);
        let mut info = Bars { size: 28, mask: 0x17, ..Bars::default() };
        same("GetScrollInfo", (GetScrollInfo(bar, 2, &mut info), info.max, info.page, info.at), (1, 99, 10, 90));
        same("the keys' window", GetFocus(), combo);
        EnableWindow(combo, 0);
        check("not one that is off", GetFocus() != combo);
        let mut name = wide("");
        GetClassNameW(combo, name.0.as_mut_ptr(), 64);
        check("GetClassName", name.is("ComboBox"));
        DestroyWindow(parent);
        // Little things.
        let mut text = wide("");
        same("a text of its own", (LoadStringW(module(), 18, text.0.as_mut_ptr(), 64), text.is("Grüße, İstanbul")), (15, true));
        let count = wsprintfW(text.0.as_mut_ptr(), wide("%d-%s-%04X").at(), -5i32, wide("ok").at(), 0xabu32);
        same("wsprintf", (count, text.is("-5-ok-00AB")), (10, true));
        same("CharUpper", CharUpperW(0xe9), 0xc9);
        check("GetSystemMetrics", GetSystemMetrics(0) >= 640 && GetSystemMetrics(1) >= 480);
        let found = FindResourceW(module(), 14, 9);
        let keys = LockResource(LoadResource(module(), found));
        same("FindResource", (SizeofResource(module(), found), keys.add(2).read()), (24, b'S'));
    }
    say(format_args!("GUI controls"));
}
/// With a zero after it.
fn alloc_c(text: &str) -> [u8; 16] {
    let mut out = [0; 16];
    out[..text.len()].copy_from_slice(text.as_bytes());
    out
}

/// The dialog of its resources; by itself in the checks, or by the person.
extern "system" fn asking(window: Window, what: u32, w: usize, l: isize) -> isize {
    unsafe {
        match what {
            INITDIALOG => {
                SetWindowLongPtrW(window, OWN, l);
                ["Ankara", "Berlin", "Cairo"].iter().for_each(|t| {
                    send_text(GetDlgItem(window, 205), 0x180, 0, t);
                    send_text(GetDlgItem(window, 206), 0x143, 0, t);
                });
                CheckRadioButton(window, 203, 204, 203);
                if l == 1 {
                    // What a person would do, as messages.
                    PostMessageW(window, USER + 1, 0, 0);
                }
                return 1;
            }
            0x401 => {
                same("the first with the keys", GetFocus(), GetDlgItem(window, 201));
                same("the next", GetNextDlgTabItem(window, GetDlgItem(window, 201), 0), GetDlgItem(window, 202));
                same("over the radio buttons", GetNextDlgTabItem(window, GetDlgItem(window, 203), 0), GetDlgItem(window, 205));
                let key = |to: Window, what: u32, key: usize| {
                    let m = Message { window: to, what, w: key, ..Message::default() };
                    check("the dialog takes it", IsDialogMessageW(window, &m) != 0);
                };
                key(GetFocus(), KEYDOWN, 9);
                same("Tab", GetFocus(), GetDlgItem(window, 202));
                key(GetFocus(), CHAR, b'n'.into());
                same("a label's letter", GetFocus(), GetDlgItem(window, 201));
                SetFocus(GetDlgItem(window, 203));
                key(GetFocus(), KEYDOWN, 0x27);
                same("an arrow chooses", (IsDlgButtonChecked(window, 203), IsDlgButtonChecked(window, 204)), (0, 1));
                let mut fine = 0;
                SetDlgItemInt(window, 201, -12i32 as u32, 1);
                same("a number", (GetDlgItemInt(window, 201, &mut fine, 1) as i32, fine), (-12, 1));
                SetDlgItemTextW(window, 201, wide("Wolf").at());
                SetFocus(GetDlgItem(window, 201));
                key(GetFocus(), KEYDOWN, 13);
                return 1;
            }
            COMMAND if w == 1 => {
                let mut name = wide("");
                GetDlgItemTextW(window, 201, name.0.as_mut_ptr(), 64);
                if GetWindowLongPtrW(window, OWN) == 1 {
                    check("what was written", name.is("Wolf"));
                } else {
                    let mut line = [0u8; 64];
                    GetWindowTextA(GetDlgItem(window, 201), line.as_mut_ptr(), 64);
                    let end = line.iter().position(|&b| b == 0).unwrap_or(0);
                    let list = SendMessageW(GetDlgItem(window, 205), 0x188, 0, 0);
                    say(format_args!(
                        "GUI asked: name={} loud={} green={} list={list}",
                        core::str::from_utf8(&line[..end]).unwrap_or("?"),
                        IsDlgButtonChecked(window, 202),
                        IsDlgButtonChecked(window, 204),
                    ));
                }
                EndDialog(window, 41);
                return 1;
            }
            COMMAND if w == 2 => {
                EndDialog(window, 2);
                return 1;
            }
            _ => {}
        }
    }
    0
}
fn dialogs() {
    unsafe {
        same("a dialog", DialogBoxParamW(module(), 13, 0, asking, 1), 41);
        same("one that is not there", DialogBoxParamW(module(), 99, 0, asking, 1), -1);
    }
    say(format_args!("GUI dialogs"));
}

/// The window that stays: a field, a button, its menu, a picture.
static FIELD: AtomicUsize = AtomicUsize::new(0);
static PICTURE: AtomicUsize = AtomicUsize::new(0);
extern "system" fn main_window(window: Window, what: u32, w: usize, l: isize) -> isize {
    unsafe {
        match what {
            CREATE => {
                FIELD.store(CreateWindowExW(0x200, wide("EDIT").at(), null(), CHILD | 0x80, 10, 10, 200, 24, window, 50, module(), 0), SeqCst);
                CreateWindowExW(0, wide("BUTTON").at(), wide("&Ask").at(), CHILD, 220, 10, 70, 24, window, 51, module(), 0);
                let dc = GetDC(window);
                let picture = CreateCompatibleBitmap(dc, 100, 100);
                ReleaseDC(window, dc);
                PICTURE.store(picture, SeqCst);
                let memory = CreateCompatibleDC(0);
                let old = SelectObject(memory, picture);
                FillRect(memory, &Rect { left: 0, top: 0, right: 100, bottom: 100 }, GetStockObject(0));
                let brush = CreateSolidBrush(0x30a0f0);
                SelectObject(memory, brush);
                Ellipse(memory, 5, 5, 95, 95);
                SelectObject(memory, GetStockObject(4));
                DeleteObject(brush);
                SelectObject(memory, old);
                DeleteDC(memory);
            }
            PAINT => {
                let mut paint = Paint { dc: 0, erase: 0, place: Rect::default(), more: [0; 10] };
                let dc = BeginPaint(window, &mut paint);
                let memory = CreateCompatibleDC(dc);
                let old = SelectObject(memory, PICTURE.load(SeqCst));
                BitBlt(dc, 10, 50, 100, 100, memory, 0, 0, 0xcc_0020);
                SelectObject(memory, old);
                DeleteDC(memory);
                let mut place = Rect { left: 130, top: 50, right: 290, bottom: 150 };
                DrawTextW(dc, wide("Windows programs draw in WolfOS: ğüşıöç").at(), -1, &mut place, 0x10);
                DrawIconEx(dc, 130, 120, LoadIconW(0, 32516), 32, 32, 0, 0, 3);
                EndPaint(window, &paint);
            }
            LBUTTONDOWN => say(format_args!("GUI clicked")),
            RBUTTONUP => {
                let menu = LoadMenuW(module(), 12);
                let mut at = Point { x: (l & 0xffff) as i32, y: (l >> 16) as i32 };
                MapWindowPoints(window, 0, &mut at, 1);
                let id = TrackPopupMenu(GetSubMenu(menu, 0), 0x100, at.x, at.y, 0, window, null());
                say(format_args!("GUI menu={id}"));
                DestroyMenu(menu);
            }
            COMMAND => match w & 0xffff {
                50 => {}
                51 => {
                    let answer = DialogBoxParamW(module(), 13, window, asking, 0);
                    say(format_args!("GUI dialog={answer}"));
                    SetFocus(FIELD.load(SeqCst));
                }
                104 => {
                    PostMessageW(window, CLOSE, 0, 0);
                }
                105 => {
                    let answer = MessageBoxW(window, wide("Shall this window stay?").at(), wide("About").at(), 0x24);
                    say(format_args!("GUI box={answer}"));
                }
                106 => more::choose(window),
                id => {
                    let mut line = [0u8; 64];
                    GetWindowTextA(FIELD.load(SeqCst), line.as_mut_ptr(), 64);
                    let end = line.iter().position(|&b| b == 0).unwrap_or(0);
                    say(format_args!("GUI command={id} by={} text={}", w >> 16, core::str::from_utf8(&line[..end]).unwrap_or("?")));
                }
            },
            DESTROY => {
                DeleteObject(PICTURE.load(SeqCst));
                PostQuitMessage(FAILED.load(SeqCst) as i32);
            }
            _ => return DefWindowProcW(window, what, w, l),
        }
    }
    0
}

#[unsafe(no_mangle)]
extern "system" fn WinMainCRTStartup() -> ! {
    drawing();
    windows();
    menus();
    controls();
    dialogs();
    more::system();
    more::common();
    more::sheets();
    say(format_args!("GUI failed={}", FAILED.load(SeqCst)));
    register("Main", main_window);
    unsafe {
        let window = CreateWindowExW(0, wide("Main").at(), wide("WolfBridge").at(), OVERLAPPED | 0x200_0000, 60, 60, 320, 230, 0, 0, module(), 0);
        SetMenu(window, LoadMenuW(module(), 12));
        ShowWindow(window, 10);
        SetWindowTextW(window, wide("WolfBridge test").at());
        SetFocus(FIELD.load(SeqCst));
        say(format_args!("GUI ready"));
        let keys = LoadAcceleratorsW(module(), 14);
        let mut m = Message::default();
        while GetMessageW(&mut m, 0, 0, 0) > 0 {
            if TranslateAcceleratorW(window, keys, &m) == 0 && IsDialogMessageW(window, &m) == 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
        ExitProcess(m.w as u32)
    }
}
