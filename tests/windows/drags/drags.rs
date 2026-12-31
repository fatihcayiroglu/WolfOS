//! `drags.exe`: a window that things are dragged out of and into, by OLE's objects
//! (ADR-0585). Its upper left part gives a text, its lower left part a file, and its right
//! half takes both; the lower part of that as programs do that only know WM_DROPFILES. What
//! it got, and what became of what it gave, is written to a file; it ends with 46 when it is
//! closed.
#![no_std]
#![no_main]

use core::ffi::c_void;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicPtr, AtomicU32, AtomicUsize, Ordering::SeqCst};

type Handle = *mut c_void;
type Proc = extern "system" fn(Handle, u32, usize, isize) -> isize;

#[repr(C)]
struct Class {
    style: u32,
    proc: Option<Proc>,
    extra: [i32; 2],
    instance: Handle,
    icon: Handle,
    cursor: Handle,
    background: Handle,
    menu: *const u16,
    name: *const u16,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point {
    x: i32,
    y: i32,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Place {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}
#[repr(C)]
struct Message {
    window: Handle,
    what: u32,
    w: usize,
    l: isize,
    time: u32,
    at: Point,
}
#[repr(C)]
struct Paint {
    dc: Handle,
    erase: i32,
    place: Place,
    more: [u32; 10],
}
/// FORMATETC
#[repr(C)]
#[derive(Clone, Copy)]
struct Format {
    kind: u16,
    device: usize,
    look: u32,
    part: i32,
    how: u32,
}
/// STGMEDIUM
#[repr(C)]
struct Medium {
    how: u32,
    at: Handle,
    holder: usize,
}

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn CloseHandle(file: Handle) -> i32;
    fn CreateFileW(path: *const u16, access: u32, share: u32, security: usize, how: u32, flags: u32, like: usize) -> Handle;
    fn ExitProcess(code: u32) -> !;
    fn GlobalAlloc(flags: u32, size: usize) -> Handle;
    fn GlobalLock(at: Handle) -> *mut u8;
    fn GlobalUnlock(at: Handle) -> i32;
    fn ReadFile(file: Handle, to: *mut u8, count: u32, read: *mut u32, at: usize) -> i32;
    fn WideCharToMultiByte(page: u32, flags: u32, from: *const u16, count: i32, to: *mut u8, most: i32, other: usize, used: usize) -> i32;
    fn WriteFile(file: Handle, from: *const u8, count: u32, written: *mut u32, at: usize) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "user32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn AdjustWindowRect(place: *mut Place, style: u32, menu: i32) -> i32;
    fn BeginPaint(window: Handle, to: *mut Paint) -> Handle;
    fn CreateWindowExW(ex: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32, wide: i32, high: i32, parent: Handle, menu: usize, instance: Handle, with: usize) -> Handle;
    fn DefWindowProcW(window: Handle, what: u32, w: usize, l: isize) -> isize;
    fn DispatchMessageW(message: *const Message) -> isize;
    fn EndPaint(window: Handle, from: *const Paint) -> i32;
    fn FillRect(dc: Handle, place: *const Place, brush: Handle) -> i32;
    fn GetMessageW(to: *mut Message, window: Handle, least: u32, most: u32) -> i32;
    fn InvalidateRect(window: Handle, place: usize, erase: i32) -> i32;
    fn PostQuitMessage(code: i32);
    fn RegisterClassW(class: *const Class) -> u16;
    fn ScreenToClient(window: Handle, at: *mut Point) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "gdi32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "gdi32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn CreateSolidBrush(colour: u32) -> Handle;
    fn DeleteObject(object: Handle) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "shell32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "shell32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn DragAcceptFiles(window: Handle, on: i32);
    fn DragFinish(drop: Handle);
    fn DragQueryFileW(drop: Handle, which: u32, to: *mut u16, most: u32) -> u32;
    fn DragQueryPoint(drop: Handle, to: *mut Point) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "ole32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "ole32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn DoDragDrop(data: *const Object, source: *const Object, allowed: u32, done: *mut u32) -> u32;
    fn OleInitialize(zero: usize) -> i32;
    fn RegisterDragDrop(window: Handle, target: *const Object) -> u32;
    fn ReleaseStgMedium(at: *mut Medium);
    fn RevokeDragDrop(window: Handle) -> u32;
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

/// Text with a zero at its end, as Windows has it.
macro_rules! w {
    ($text:literal) => {{
        const TEXT: [u16; $text.len() + 1] = wide($text);
        &TEXT
    }};
}
/// The rest of what there is room for is zeros.
const fn wide<const N: usize>(text: &str) -> [u16; N] {
    let (from, mut to, mut at, mut n) = (text.as_bytes(), [0; N], 0, 0);
    while at < from.len() {
        // No letter here is longer than two bytes.
        if from[at] < 0x80 {
            to[n] = from[at] as u16;
            at += 1;
        } else {
            to[n] = (from[at] as u16 & 0x1f) << 6 | from[at + 1] as u16 & 0x3f;
            at += 2;
        }
        n += 1;
    }
    to
}

const RED: u32 = 0x2020cc;
const YELLOW: u32 = 0x20c0e0;
const BLUE: u32 = 0xcc4020;
const GREEN: u32 = 0x40a020;
const WIDTH: i32 = 240;
const HEIGHT: i32 = 100;
const TEXT: u16 = 13;
const FILES: u16 = 15;
const COPY: u32 = 1;
const NO_FORMAT: u32 = 0x8004_0064;
const NOT_MADE: u32 = 0x8000_4001;

static SAID: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static WINDOW: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static TAKEN: AtomicUsize = AtomicUsize::new(0);
static WRONG: AtomicU32 = AtomicU32::new(0);
/// The kind that is given now, and that is over the window.
static GIVES: AtomicU32 = AtomicU32::new(0);
static OVER: AtomicU32 = AtomicU32::new(0);

fn must(is: bool) {
    if !is {
        WRONG.fetch_add(1, SeqCst);
        say(b"wrong\n");
    }
}
fn say(words: &[u8]) {
    let mut done = 0;
    unsafe { WriteFile(SAID.load(SeqCst), words.as_ptr(), words.len() as u32, &mut done, 0) };
}
fn say_wide(at: *const u16) {
    let mut words = [0; 1024];
    let count = unsafe { WideCharToMultiByte(65001, 0, at, -1, words.as_mut_ptr(), 1024, 0, 0) };
    must(count > 0);
    say(&words[..count.max(1) as usize - 1]);
}
fn took() {
    say(b"\n");
    TAKEN.fetch_add(1, SeqCst);
    unsafe { InvalidateRect(WINDOW.load(SeqCst), 0, 0) };
}
/// Say what is in the first file of a list, and end the list.
fn take_files(drop: Handle) {
    let mut path = [0; 512];
    unsafe {
        must(DragQueryFileW(drop, u32::MAX, null_mut(), 0) == 1 && DragQueryFileW(drop, 0, path.as_mut_ptr(), 512) > 3);
        let file = CreateFileW(path.as_ptr(), 0x8000_0000, 1, 0, 3, 0, 0);
        let (mut words, mut count) = ([0; 512], 0);
        must(file as isize != -1 && ReadFile(file, words.as_mut_ptr(), 512, &mut count, 0) != 0);
        CloseHandle(file);
        say(b"file ");
        say(&words[..count as usize]);
    }
    took();
}

// Objects that are always there: only their first word, a table, is needed.

#[repr(C)]
struct Object(*const usize);
unsafe impl Sync for Object {}
#[repr(C)]
struct Table<const N: usize>([*const (); N]);
unsafe impl<const N: usize> Sync for Table<N> {}

extern "system" fn query(this: usize, _: usize, to: *mut usize) -> u32 {
    unsafe { *to = this };
    0
}
extern "system" fn one(_: usize) -> u32 {
    1
}

static DATA: Object = Object((&raw const DATA_DOES).cast());
static DATA_DOES: Table<12> = Table([
    query as *const (), one as *const (), one as *const (), data_get as *const (), no_2 as *const (), data_has as *const (), no_2 as *const (),
    no_3 as *const (), no_2 as *const (), no_4 as *const (), no_1 as *const (), no_1 as *const (),
]);
extern "system" fn no_1(_: usize, _: usize) -> u32 {
    NOT_MADE
}
extern "system" fn no_2(_: usize, _: usize, _: usize) -> u32 {
    NOT_MADE
}
extern "system" fn no_3(_: usize, _: usize, _: usize, _: usize) -> u32 {
    NOT_MADE
}
extern "system" fn no_4(_: usize, _: usize, _: usize, _: usize, _: usize) -> u32 {
    NOT_MADE
}
extern "system" fn data_has(_: usize, format: *const Format) -> u32 {
    let format = unsafe { *format };
    if u32::from(format.kind) == GIVES.load(SeqCst) && format.how & 1 != 0 { 0 } else { NO_FORMAT }
}
extern "system" fn data_get(this: usize, format: *const Format, to: *mut Medium) -> u32 {
    if data_has(this, format) != 0 {
        return NO_FORMAT;
    }
    // A list of files begins with DROPFILES and ends with one more zero.
    let mut list = [0u16; 64];
    let (words, begins): (&[u16], usize) =
        if GIVES.load(SeqCst) == FILES.into() { (w!("C:\\home\\kurt şarkı.txt"), 10) } else { (w!("windows kurdu ığ"), 0) };
    list[begins..begins + words.len()].copy_from_slice(words);
    if begins != 0 {
        (list[0], list[8]) = (20, 1);
    }
    let size = 2 * (begins + words.len() + 1);
    unsafe {
        let at = GlobalAlloc(2, size);
        GlobalLock(at).copy_from_nonoverlapping(list.as_ptr().cast(), size);
        GlobalUnlock(at);
        *to = Medium { how: 1, at, holder: 0 };
    }
    0
}

static SOURCE: Object = Object((&raw const SOURCE_DOES).cast());
static SOURCE_DOES: Table<5> = Table([query as *const (), one as *const (), one as *const (), source_goes as *const (), source_shows as *const ()]);
extern "system" fn source_goes(_: usize, escape: i32, keys: u32) -> u32 {
    if escape != 0 {
        0x0004_0101
    } else if keys & 1 == 0 {
        0x0004_0100
    } else {
        0
    }
}
extern "system" fn source_shows(_: usize, _: u32) -> u32 {
    // The arrows that OLE has.
    0x0004_0102
}

static TARGET: Object = Object((&raw const TARGET_DOES).cast());
static TARGET_DOES: Table<7> = Table([
    query as *const (), one as *const (), one as *const (), target_enter as *const (), target_over as *const (), target_leave as *const (), target_drop as *const (),
]);
fn method(object: usize, n: usize) -> usize {
    unsafe { *(*(object as *const *const usize)).add(n) }
}
fn format(kind: u16) -> Format {
    Format { kind, device: 0, look: 1, part: -1, how: 1 }
}
fn takes(x: i32, y: i32) -> u32 {
    let mut at = Point { x, y };
    unsafe { ScreenToClient(WINDOW.load(SeqCst), &mut at) };
    if at.x >= WIDTH / 2 && OVER.load(SeqCst) != 0 { COPY } else { 0 }
}
#[cfg(target_arch = "x86")]
macro_rules! place {
    ($fn:ident($this:ident $(, $before:ident: $type:ty)*; $x:ident, $y:ident; $done:ident) $body:block) => {
        extern "system" fn $fn($this: usize $(, $before: $type)*, $x: i32, $y: i32, $done: *mut u32) -> u32 $body
    };
}
#[cfg(not(target_arch = "x86"))]
macro_rules! place {
    ($fn:ident($this:ident $(, $before:ident: $type:ty)*; $x:ident, $y:ident; $done:ident) $body:block) => {
        extern "system" fn $fn($this: usize $(, $before: $type)*, at: u64, $done: *mut u32) -> u32 {
            let ($x, $y) = (at as i32, (at >> 32) as i32);
            $body
        }
    };
}
place!(target_enter(_this, data: usize, _keys: u32; x, y; done) {
    // SAFETY: that is IDataObject::QueryGetData.
    let has: extern "system" fn(usize, *const Format) -> u32 = unsafe { core::mem::transmute(method(data, 5)) };
    let kind = [FILES, TEXT].into_iter().find(|&kind| has(data, &format(kind)) == 0).unwrap_or(0);
    OVER.store(kind.into(), SeqCst);
    unsafe { *done &= takes(x, y) };
    0
});
place!(target_over(_this, _keys: u32; x, y; done) {
    unsafe { *done &= takes(x, y) };
    0
});
extern "system" fn target_leave(_: usize) -> u32 {
    OVER.store(0, SeqCst);
    0
}
place!(target_drop(_this, data: usize, _keys: u32; x, y; done) {
    let kind = OVER.load(SeqCst) as u16;
    let would = takes(x, y);
    // SAFETY: that is IDataObject::GetData.
    let get: extern "system" fn(usize, *const Format, *mut Medium) -> u32 = unsafe { core::mem::transmute(method(data, 3)) };
    let mut medium = Medium { how: 0, at: null_mut(), holder: 0 };
    let has = would != 0 && get(data, &format(kind), &mut medium) == 0;
    must(has && medium.how == 1);
    if has {
        if kind == FILES {
            take_files(medium.at);
        } else {
            say(b"text ");
            unsafe {
                say_wide(GlobalLock(medium.at).cast());
                GlobalUnlock(medium.at);
            }
            took();
        }
        unsafe { ReleaseStgMedium(&mut medium) };
    }
    unsafe { *done &= if has { would } else { 0 } };
    0
});

extern "system" fn proc(window: Handle, what: u32, w: usize, l: isize) -> isize {
    unsafe {
        match what {
            // WM_PAINT
            0xf => {
                let mut paint = Paint { dc: null_mut(), erase: 0, place: Place::default(), more: [0; 10] };
                let dc = BeginPaint(window, &mut paint);
                let right = if TAKEN.load(SeqCst) % 2 == 1 { GREEN } else { BLUE };
                for (left, top, colour) in [(0, 0, RED), (0, HEIGHT / 2, YELLOW), (WIDTH / 2, 0, right)] {
                    let brush = CreateSolidBrush(colour);
                    FillRect(dc, &Place { left, top, right: if left == 0 { WIDTH / 2 } else { WIDTH }, bottom: if colour == RED { HEIGHT / 2 } else { HEIGHT } }, brush);
                    DeleteObject(brush);
                }
                EndPaint(window, &paint);
                0
            }
            // WM_LBUTTONDOWN
            0x201 if ((l & 0xffff) as i32) < WIDTH / 2 => {
                GIVES.store(if (l >> 16) as i32 >= HEIGHT / 2 { FILES.into() } else { TEXT.into() }, SeqCst);
                let mut done = 0;
                let how = DoDragDrop(&DATA, &SOURCE, COPY, &mut done);
                say(if how == 0x0004_0100 && done == COPY { b"gave\n" } else { b"kept\n" });
                0
            }
            // WM_RBUTTONDOWN: from now on it only knows the old way.
            0x204 => {
                must(RevokeDragDrop(window) == 0);
                DragAcceptFiles(window, 1);
                say(b"old\n");
                0
            }
            // WM_DROPFILES
            0x233 => {
                let mut at = Point::default();
                must(DragQueryPoint(w as Handle, &mut at) == 1 && at.x >= WIDTH / 2 && at.x < WIDTH && at.y >= 0 && at.y < HEIGHT);
                take_files(w as Handle);
                DragFinish(w as Handle);
                0
            }
            // WM_DESTROY
            2 => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(window, what, w, l),
        }
    }
}

#[unsafe(no_mangle)]
extern "system" fn mainCRTStartup() -> ! {
    unsafe {
        SAID.store(CreateFileW(w!("C:\\home\\got").as_ptr(), 0x4000_0000, 0, 0, 2, 0, 0), SeqCst);
        must(OleInitialize(0) == 0);
        let name = w!("drags");
        let class = Class {
            style: 0, proc: Some(proc), extra: [0; 2], instance: null_mut(), icon: null_mut(), cursor: null_mut(), background: null_mut(), menu: core::ptr::null(), name: name.as_ptr(),
        };
        RegisterClassW(&class);
        let mut place = Place { left: 0, top: 0, right: WIDTH, bottom: HEIGHT };
        const STYLE: u32 = 0x10ca_0000;
        AdjustWindowRect(&mut place, STYLE, 0);
        let window = CreateWindowExW(0, name.as_ptr(), w!("Windows drags").as_ptr(), STYLE, 0, 0, place.right - place.left, place.bottom - place.top, null_mut(), 0, null_mut(), 0);
        WINDOW.store(window, SeqCst);
        must(!window.is_null() && RegisterDragDrop(window, &TARGET) == 0);
        let mut message = Message { window, what: 0, w: 0, l: 0, time: 0, at: Point::default() };
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&message);
        }
        CloseHandle(SAID.load(SeqCst));
        ExitProcess(if WRONG.load(SeqCst) == 0 { 46 } else { 1 })
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { ExitProcess(101) }
}
