//! `office.exe`: several documents in one window, lines collected in a path, and
//! values of automation, as programs made with MFC use them (ADR-0576). It ends
//! with 0, or with 1 if a check failed, which it names.
#![no_std]
#![no_main]

use core::ffi::c_void;
use core::fmt::Write;
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering::SeqCst};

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
/// CLIENTCREATESTRUCT
#[repr(C)]
struct Client {
    menu: Handle,
    first: u32,
}
/// MDICREATESTRUCT
#[repr(C)]
struct Document {
    class: *const u16,
    title: *const u16,
    owner: Handle,
    place: [i32; 4],
    style: u32,
    with: isize,
}
/// The first of a CREATESTRUCT is what the window was made with.
#[repr(C)]
struct Create {
    with: *const Document,
}
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Place {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq)]
struct Point {
    x: i32,
    y: i32,
}
/// VARIANT
#[repr(C, align(8))]
#[derive(Clone, Copy, Default)]
struct Variant {
    kind: u16,
    zero: [u16; 3],
    value: [u64; if cfg!(target_pointer_width = "64") { 2 } else { 1 }],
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
    fn ExitProcess(code: u32) -> !;
    fn GetNumberFormatW(language: u32, flags: u32, value: *const u16, how: usize, to: *mut u16, most: i32) -> i32;
    fn GetStdHandle(which: u32) -> Handle;
    fn GlobalAlloc(flags: u32, size: usize) -> Handle;
    fn GlobalFindAtomW(name: *const u16) -> u16;
    fn GlobalAddAtomW(name: *const u16) -> u16;
    fn GlobalLock(at: Handle) -> *mut u16;
    fn QueryActCtxW(flags: u32, context: Handle, inside: usize, class: u32, to: *mut usize, size: usize, wrote: *mut usize) -> i32;
    fn WriteFile(file: Handle, from: *const u8, count: u32, written: *mut u32, at: usize) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "user32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn AppendMenuW(menu: Handle, flags: u32, id: usize, text: *const u16) -> i32;
    fn CloseClipboard() -> i32;
    fn CreateMenu() -> Handle;
    fn CreatePopupMenu() -> Handle;
    fn CreateWindowExW(ex: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32, wide: i32, high: i32, parent: Handle, menu: usize, instance: Handle, with: *const c_void) -> Handle;
    fn DefFrameProcW(frame: Handle, client: Handle, what: u32, w: usize, l: isize) -> isize;
    fn DefMDIChildProcW(child: Handle, what: u32, w: usize, l: isize) -> isize;
    fn DefWindowProcW(window: Handle, what: u32, w: usize, l: isize) -> isize;
    fn DestroyWindow(window: Handle) -> i32;
    fn EmptyClipboard() -> i32;
    fn GetClientRect(window: Handle, to: *mut Place) -> i32;
    fn GetFocus() -> Handle;
    fn GetMenuItemCount(menu: Handle) -> i32;
    fn GetMenuState(menu: Handle, which: u32, flags: u32) -> u32;
    fn GetMenuStringW(menu: Handle, which: u32, to: *mut u16, most: i32, flags: u32) -> i32;
    fn GetWindow(window: Handle, which: u32) -> Handle;
    fn GetWindowRect(window: Handle, to: *mut Place) -> i32;
    fn GetWindowTextW(window: Handle, to: *mut u16, most: i32) -> i32;
    fn IsWindow(window: Handle) -> i32;
    fn IsZoomed(window: Handle) -> i32;
    fn MapWindowPoints(from: Handle, to: Handle, points: *mut Place, count: u32) -> i32;
    fn OpenClipboard(window: Handle) -> i32;
    fn RegisterClassW(class: *const Class) -> u16;
    fn SendMessageW(window: Handle, what: u32, w: usize, l: isize) -> isize;
    fn SetClipboardData(kind: u32, data: Handle) -> Handle;
    fn SetWindowTextW(window: Handle, text: *const u16) -> i32;
    fn ShowWindow(window: Handle, how: i32) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "gdi32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "gdi32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn BeginPath(dc: Handle) -> i32;
    fn CloseFigure(dc: Handle) -> i32;
    fn CreateBitmap(wide: i32, high: i32, planes: u32, bits: u32, from: *const c_void) -> Handle;
    fn CreateCompatibleDC(dc: Handle) -> Handle;
    fn CreateFontW(high: i32, wide: i32, turn: i32, slope: i32, weight: i32, italic: u32, under: u32, through: u32, set: u32, out: u32, clip: u32, quality: u32, pitch: u32, face: *const u16) -> Handle;
    fn CreateSolidBrush(colour: u32) -> Handle;
    fn DeleteDC(dc: Handle) -> i32;
    fn DeleteObject(object: Handle) -> i32;
    fn EndPath(dc: Handle) -> i32;
    fn FillPath(dc: Handle) -> i32;
    fn GetPath(dc: Handle, points: *mut Point, kinds: *mut u8, most: i32) -> i32;
    fn GetPixel(dc: Handle, x: i32, y: i32) -> u32;
    fn GetRgnBox(region: Handle, to: *mut Place) -> i32;
    fn LineTo(dc: Handle, x: i32, y: i32) -> i32;
    fn MoveToEx(dc: Handle, x: i32, y: i32, old: usize) -> i32;
    fn PathToRegion(dc: Handle) -> Handle;
    fn PatBlt(dc: Handle, x: i32, y: i32, wide: i32, high: i32, how: u32) -> i32;
    fn PolyDraw(dc: Handle, points: *const Point, kinds: *const u8, count: i32) -> i32;
    fn PtInRegion(region: Handle, x: i32, y: i32) -> i32;
    fn Rectangle(dc: Handle, left: i32, top: i32, right: i32, bottom: i32) -> i32;
    fn RoundRect(dc: Handle, left: i32, top: i32, right: i32, bottom: i32, wide: i32, high: i32) -> i32;
    fn SelectObject(dc: Handle, object: Handle) -> Handle;
    fn StrokePath(dc: Handle) -> i32;
    fn TextOutW(dc: Handle, x: i32, y: i32, text: *const u16, count: i32) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "comctl32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "comctl32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn InitCommonControls();
}

#[cfg_attr(target_arch = "x86", link(name = "shlwapi", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "shlwapi", kind = "raw-dylib"))]
unsafe extern "system" {
    fn PathCreateFromUrlW(url: *const u16, to: *mut u16, most: *mut u32, zero: u32) -> i32;
    fn StrCmpLogicalW(a: *const u16, b: *const u16) -> i32;
    fn UrlIsW(url: *const u16, what: u32) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "ole32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "ole32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn OleFlushClipboard() -> i32;
    fn OleGetClipboard(to: *mut Handle) -> i32;
    fn OleInitialize(zero: usize) -> i32;
    fn OleIsCurrentClipboard(object: Handle) -> i32;
    fn OleSetClipboard(object: Handle) -> i32;
    fn OleUninitialize();
    fn ReleaseStgMedium(at: *mut Medium);
}
#[cfg_attr(target_arch = "x86", link(name = "oleaut32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "oleaut32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn SysAllocString(from: *const u16) -> usize;
    fn VariantChangeType(to: *mut Variant, from: *const Variant, flags: u16, kind: u16) -> i32;
    fn VariantClear(at: *mut Variant) -> i32;
    fn VariantCopyInd(to: *mut Variant, from: *const Variant) -> i32;
    fn SystemTimeToVariantTime(from: *const [u16; 8], to: *mut f64) -> i32;
    fn VariantTimeToSystemTime(date: f64, to: *mut [u16; 8]) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "bcrypt", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "bcrypt", kind = "raw-dylib"))]
unsafe extern "system" {
    fn BCryptCloseAlgorithmProvider(provider: Handle, flags: u32) -> i32;
    fn BCryptCreateHash(provider: Handle, to: *mut Handle, room: usize, size: u32, secret: usize, length: u32, flags: u32) -> i32;
    fn BCryptDestroyHash(hash: Handle) -> i32;
    fn BCryptFinishHash(hash: Handle, to: *mut u8, size: u32, flags: u32) -> i32;
    fn BCryptHashData(hash: Handle, from: *const u8, size: u32, flags: u32) -> i32;
    fn BCryptOpenAlgorithmProvider(to: *mut Handle, name: *const u16, from: usize, flags: u32) -> i32;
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
    let _ = writeln!(Out, "office: {info}");
    // SAFETY: always there.
    unsafe { ExitProcess(101) }
}
static FAILED: AtomicU32 = AtomicU32::new(0);
#[track_caller]
fn check(what: &str, is: bool) {
    if !is {
        FAILED.fetch_add(1, SeqCst);
        let _ = writeln!(Out, "office: line {}: {what}", core::panic::Location::caller().line());
    }
}
/// UTF-16 with a zero after it.
fn wide<const N: usize>(text: &str) -> [u16; N] {
    let mut to = [0; N];
    text.encode_utf16().zip(&mut to[..N - 1]).for_each(|(unit, to)| *to = unit);
    to
}

/// Whether units say this, up to their zero.
fn says(units: &[u16], text: &str) -> bool {
    let end = units.iter().position(|unit| *unit == 0).unwrap_or(units.len());
    units[..end].iter().copied().eq(text.encode_utf16())
}

const SIZE: u32 = 5;
const SETTEXT: u32 = 12;
const CLOSE: u32 = 0x10;
const NCCREATE: u32 = 0x81;
const COMMAND: u32 = 0x111;
const CREATE: u32 = 0x220;
const DESTROY: u32 = 0x221;
const ACTIVATE: u32 = 0x222;
const RESTORE: u32 = 0x223;
const NEXT: u32 = 0x224;
const MAXIMIZE: u32 = 0x225;
const TILE: u32 = 0x226;
const CASCADE: u32 = 0x227;
const ACTIVE: u32 = 0x229;
/// The numbers of the documents begin with this.
const FIRST: u32 = 0x5000;

static CLIENT: AtomicUsize = AtomicUsize::new(0);
static WITH: AtomicUsize = AtomicUsize::new(0);
static TURNS: AtomicU32 = AtomicU32::new(0);
static CLOSED: AtomicU32 = AtomicU32::new(0);

extern "system" fn frame_proc(window: Handle, what: u32, w: usize, l: isize) -> isize {
    // SAFETY: what is left of the messages goes on.
    unsafe { DefFrameProcW(window, CLIENT.load(SeqCst) as Handle, what, w, l) }
}
/// Whether a document is among those in the client window.
fn is_inside(window: Handle) -> bool {
    // GW_CHILD, and from there GW_HWNDNEXT
    // SAFETY: only asks.
    let next = |of, which| Some(unsafe { GetWindow(of, which) }).filter(|next| !next.is_null());
    core::iter::successors(next(CLIENT.load(SeqCst) as Handle, 5), |one| next(*one, 2)).any(|one| one == window)
}
extern "system" fn paper_proc(window: Handle, what: u32, w: usize, l: isize) -> isize {
    match what {
        NCCREATE => {
            // SAFETY: a CREATESTRUCT, whose first word is the MDICREATESTRUCT.
            WITH.store(unsafe { (*(*(l as *const Create)).with).with } as usize, SeqCst);
            check("nobody finds one that only begins", !is_inside(window));
        }
        1 => check("from here on they do", is_inside(window)),
        ACTIVATE => {
            TURNS.fetch_add(1, SeqCst);
        }
        CLOSE => {
            CLOSED.fetch_add(1, SeqCst);
        }
        _ => {}
    }
    // SAFETY: as above.
    unsafe { DefMDIChildProcW(window, what, w, l) }
}

/// Several documents in one window.
fn documents() {
    let (frame_name, paper_name) = (wide::<16>("OfficeFrame"), wide::<16>("OfficePaper"));
    // SAFETY: windows, menus and texts of this program, there as long as they are used.
    unsafe {
        for (proc, name) in [(frame_proc as Proc, &frame_name), (paper_proc as Proc, &paper_name)] {
            let class = Class {
                style: 3, proc: Some(proc), extra: [0; 2], instance: null_mut(), icon: null_mut(), cursor: null_mut(), background: 6 as Handle,
                menu: null(), name: name.as_ptr(),
            };
            check("a class", RegisterClassW(&class) != 0);
        }
        let (bar, list) = (CreateMenu(), CreatePopupMenu());
        AppendMenuW(list, 0, 77, wide::<16>("Tile").as_ptr());
        AppendMenuW(bar, 0x10, list as usize, wide::<16>("Window").as_ptr());
        // WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN
        let frame = CreateWindowExW(0, frame_name.as_ptr(), wide::<16>("Office").as_ptr(), 0x2cf_0000, 40, 40, 640, 480, null_mut(), bar as usize, null_mut(), null());
        let with = Client { menu: list, first: FIRST };
        // WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN
        let client = CreateWindowExW(0x200, wide::<16>("MDIClient").as_ptr(), null(), 0x5200_0000, 0, 0, 0, 0, frame, 1, null_mut(), (&raw const with).cast());
        CLIENT.store(client as usize, SeqCst);
        check("windows", !frame.is_null() && !client.is_null());
        ShowWindow(frame, 5);
        let (mut inner, mut place) = (Place::default(), Place::default());
        GetClientRect(frame, &mut inner);
        SendMessageW(frame, SIZE, 0, (inner.right | inner.bottom << 16) as isize);
        GetWindowRect(client, &mut place);
        check("the client area is theirs", (place.right - place.left, place.bottom - place.top) == (inner.right, inner.bottom));

        let new = |title: &str, with: isize| {
            let title = wide::<32>(title);
            let new = Document { class: paper_name.as_ptr(), title: title.as_ptr(), owner: null_mut(), place: [i32::MIN; 4], style: 0, with };
            SendMessageW(client, CREATE, 0, &raw const new as isize) as Handle
        };
        let first = new("One", 11);
        check("what it was made with", !first.is_null() && WITH.load(SeqCst) == 11);
        let second = new("R&D", 12);
        let title = wide::<16>("Three");
        // WS_EX_MDICHILD, made as any window is
        let third = CreateWindowExW(0x40, paper_name.as_ptr(), title.as_ptr(), 0, i32::MIN, 0, i32::MIN, 0, client, 0, null_mut(), 13 as *const c_void);
        check("made as a window", !third.is_null() && WITH.load(SeqCst) == 13);
        let front = || SendMessageW(client, ACTIVE, 0, 0) as Handle;
        check("the last is in front and has the keys", front() == third && GetFocus() == third);
        check("each was told", TURNS.load(SeqCst) == 5);

        // Their menu: "Tile", a line, and three names.
        let mut text = [0; 32];
        check("the list", GetMenuItemCount(list) == 5);
        GetMenuStringW(list, FIRST + 1, text.as_mut_ptr(), 32, 0);
        check("a name in it", says(&text, "&2 R&&D"));
        check("the mark", GetMenuState(list, FIRST + 2, 0) & 8 != 0 && GetMenuState(list, FIRST, 0) & 8 == 0);
        SendMessageW(frame, COMMAND, FIRST as usize, 0);
        check("chosen from the list", front() == first && GetMenuState(list, FIRST, 0) & 8 != 0);
        SendMessageW(client, NEXT, 0, 0);
        check("the next", front() == second);
        SendMessageW(client, NEXT, 0, 1);
        check("and back", front() == first);

        // One fills the window, and so do those that come after it.
        let named = |text: &str| {
            let mut to = [0; 64];
            GetWindowTextW(frame, to.as_mut_ptr(), 64);
            says(&to, text)
        };
        check("the title", named("Office"));
        SendMessageW(client, MAXIMIZE, first as usize, 0);
        check("it is as large", IsZoomed(first) != 0 && named("Office - [One]"));
        let mut room = Place::default();
        GetClientRect(client, &mut room);
        let inside = |window: Handle| {
            let mut place = Place::default();
            GetClientRect(window, &mut place);
            MapWindowPoints(window, client, &mut place, 2);
            place
        };
        check("nothing around it", inside(first) == room);
        check("two buttons in the menu", GetMenuItemCount(bar) == 3);
        SetWindowTextW(first, wide::<16>("Uno").as_ptr());
        check("its new name", named("Office - [Uno]"));
        SendMessageW(client, NEXT, 0, 0);
        check("the next is as large", front() == second && IsZoomed(second) != 0 && IsZoomed(first) == 0 && named("Office - [R&D]"));
        SetWindowTextW(frame, wide::<16>("Desk").as_ptr());
        check("the frame's new name", named("Desk - [R&D]"));
        SendMessageW(client, RESTORE, second as usize, 0);
        check("small again", IsZoomed(second) == 0 && named("Desk") && GetMenuItemCount(bar) == 1);

        // Beside each other: two columns, the last one of two.
        SendMessageW(client, TILE, 0, 0);
        let places = [first, second, third].map(|window| {
            let mut place = Place::default();
            GetWindowRect(window, &mut place);
            MapWindowPoints(null_mut(), client, &mut place, 2);
            place
        });
        let area = |p: &Place| (p.right - p.left) * (p.bottom - p.top);
        check("side by side", places.iter().map(area).sum::<i32>() == room.right * room.bottom && places.iter().all(|p| p.left == 0 || p.right == room.right));
        SendMessageW(client, CASCADE, 0, 0);
        GetWindowRect(second, &mut place);
        MapWindowPoints(null_mut(), client, &mut place, 2);
        check("in steps", place.left == place.top && place.left > 0);

        SendMessageW(second, CLOSE, 0, 0);
        check("closed", IsWindow(second) == 0 && CLOSED.load(SeqCst) == 1 && !front().is_null() && GetMenuItemCount(list) == 4);
        SendMessageW(client, DESTROY, third as usize, 0);
        check("the last one left", front() == first && IsWindow(third) == 0);
        SendMessageW(client, DESTROY, first as usize, 0);
        check("none", front().is_null() && GetMenuItemCount(list) == 1);
        SendMessageW(frame, SETTEXT, 0, wide::<16>("Empty").as_ptr() as isize);
        check("only the frame", named("Empty"));
        DestroyWindow(frame);
        check("all is gone", IsWindow(client) == 0);
    }
}

/// Lines collected in a path.
fn paths() {
    const WHITE: u32 = 0xff_ffff;
    const RED: u32 = 0xff;
    // SAFETY: a picture of this program and what is drawn into it.
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        let bitmap = CreateBitmap(100, 100, 1, 32, null());
        let before = SelectObject(dc, bitmap);
        // WHITENESS
        PatBlt(dc, 0, 0, 100, 100, 0xff_0062);
        let red = CreateSolidBrush(RED);
        SelectObject(dc, red);
        check("nothing collected", FillPath(dc) == 0 && EndPath(dc) == 0);
        BeginPath(dc);
        MoveToEx(dc, 10, 10, 0);
        LineTo(dc, 50, 10);
        LineTo(dc, 10, 50);
        CloseFigure(dc);
        check("nothing is drawn yet", GetPixel(dc, 20, 10) == WHITE);
        check("it ends", EndPath(dc) == 1);
        let (mut points, mut kinds) = ([Point::default(); 8], [0; 8]);
        check("its points", GetPath(dc, null_mut(), null_mut(), 0) == 3 && GetPath(dc, points.as_mut_ptr(), kinds.as_mut_ptr(), 8) == 3);
        check("and what they are", points[1] == Point { x: 50, y: 10 } && kinds[..3] == [6, 2, 3]);
        check("filled", FillPath(dc) == 1 && GetPixel(dc, 15, 15) == RED && GetPixel(dc, 45, 45) == WHITE);
        check("only once", FillPath(dc) == 0);

        // A hole: two rectangles in one path.
        BeginPath(dc);
        Rectangle(dc, 60, 60, 91, 91);
        Rectangle(dc, 70, 70, 81, 81);
        EndPath(dc);
        let region = PathToRegion(dc);
        let mut around = Place::default();
        GetRgnBox(region, &mut around);
        check("an area with a hole", PtInRegion(region, 65, 65) == 1 && PtInRegion(region, 75, 75) == 0 && around.left == 60 && around.top == 60);
        DeleteObject(region);

        BeginPath(dc);
        RoundRect(dc, 0, 60, 41, 101, 20, 20);
        EndPath(dc);
        let region = PathToRegion(dc);
        check("round corners", PtInRegion(region, 1, 61) == 0 && PtInRegion(region, 20, 61) == 1 && PtInRegion(region, 1, 80) == 1);
        DeleteObject(region);

        BeginPath(dc);
        let line = [Point { x: 5, y: 95 }, Point { x: 95, y: 95 }];
        PolyDraw(dc, line.as_ptr(), [6, 2].as_ptr(), 2);
        EndPath(dc);
        check("a line", StrokePath(dc) == 1 && GetPixel(dc, 50, 95) == 0 && GetPixel(dc, 50, 93) == WHITE);
        SelectObject(dc, before);
        DeleteDC(dc);
        DeleteObject(bitmap);
        DeleteObject(red);
    }
}

/// A window that says it painted its field, and did not.
extern "system" fn bare_proc(window: Handle, what: u32, w: usize, l: isize) -> isize {
    // SAFETY: as it was called. WM_ERASEBKGND
    if what == 0x14 { 1 } else { unsafe { DefWindowProcW(window, what, w, l) } }
}
/// What a program draws itself between controls: signs of a font that has only those, and
/// a bar that lets its parent's field through.
fn signs() {
    // SAFETY: pictures and windows of this program.
    unsafe {
        let drawn = |face: &str, letter: &str| {
            let (dc, font) = (CreateCompatibleDC(null_mut()), CreateFontW(-24, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 0, 0, wide::<16>(face).as_ptr()));
            let bitmap = CreateBitmap(32, 32, 1, 32, null());
            let before = (SelectObject(dc, bitmap), SelectObject(dc, font));
            PatBlt(dc, 0, 0, 32, 32, 0xff_0062);
            TextOutW(dc, 0, 0, wide::<2>(letter).as_ptr(), 1);
            let dark: [u32; 32] = core::array::from_fn(|y| (0..32).fold(0, |row, x| row << 1 | u32::from(GetPixel(dc, x, y as i32) & 0xff < 0x80)));
            SelectObject(dc, before.0);
            SelectObject(dc, before.1);
            for object in [bitmap, font] {
                DeleteObject(object);
            }
            DeleteDC(dc);
            dark
        };
        let close = drawn("Marlett", "r");
        check("the sign that closes", close != [0; 32] && close == drawn("Tahoma", "\u{d7}") && close != drawn("Tahoma", "r"));

        InitCommonControls();
        let name = wide::<16>("wolf bare");
        RegisterClassW(&Class { style: 0, proc: Some(bare_proc), extra: [0; 2], instance: null_mut(), icon: null_mut(), cursor: null_mut(), background: null_mut(), menu: null(), name: name.as_ptr() });
        let parent = CreateWindowExW(0, name.as_ptr(), null(), 0x80_0000, 0, 0, 200, 100, null_mut(), 0, null_mut(), null());
        // TBSTYLE_FLAT and TBSTYLE_TRANSPARENT
        let bar = CreateWindowExW(0, wide::<16>("ToolbarWindow32").as_ptr(), null(), 0x5000_8800, 0, 0, 200, 30, parent, 0, null_mut(), null());
        let (dc, bitmap) = (CreateCompatibleDC(null_mut()), CreateBitmap(200, 100, 1, 32, null()));
        let before = SelectObject(dc, bitmap);
        // WM_PRINTCLIENT
        SendMessageW(bar, 0x318, dc as usize, 4);
        check("a bar's own field", !bar.is_null() && GetPixel(dc, 100, 12) == 0xf0_f0f0);
        SelectObject(dc, before);
        DeleteObject(bitmap);
        DeleteDC(dc);
        DestroyWindow(parent);
    }
}

/// Values of automation as each other, dates, and texts.
fn values() {
    // SAFETY: values and texts of this program.
    unsafe {
        let number = Variant { kind: 3, value: [1234; _], ..Variant::default() };
        let mut to = Variant::default();
        check("a number as text", VariantChangeType(&mut to, &number, 0, 8) == 0 && to.kind == 8);
        check("which it is", says(core::slice::from_raw_parts(to.value[0] as usize as *const u16, 5), "1234"));
        check("and back", VariantChangeType(&mut to, &raw const to, 0, 2) == 0 && to.kind == 2 && to.value[0] as i16 == 1234);
        let large = Variant { kind: 3, value: [70_000; _], ..Variant::default() };
        check("too large", VariantChangeType(&mut to, &large, 0, 2) == 0x8002_000a_u32 as i32);
        let mut word = Variant { kind: 8, ..Variant::default() };
        word.value[0] = SysAllocString(wide::<8>("wolf").as_ptr()) as u64;
        check("no number", VariantChangeType(&mut to, &word, 0, 3) == 0x8002_0005_u32 as i32);
        VariantClear(&mut word);
        let there = -5i32;
        let mut by = Variant { kind: 0x4003, ..Variant::default() };
        by.value[0] = &raw const there as usize as u64;
        check("one that is elsewhere", VariantCopyInd(&mut to, &by) == 0 && to.kind == 3 && to.value[0] as i32 == -5);

        let noon = [2026u16, 12, 4, 31, 18, 0, 0, 0];
        let (mut date, mut back) = (0., [0; 8]);
        check("a date", SystemTimeToVariantTime(&noon, &mut date) == 1 && date == 46387.75);
        check("as it was", VariantTimeToSystemTime(date, &mut back) == 1 && back == noon);

        let mut text = [0; 32];
        check("a number for people", GetNumberFormatW(0x409, 0, wide::<16>("-1234567.891").as_ptr(), 0, text.as_mut_ptr(), 32) == 14 && says(&text, "-1,234,567.89"));
        check("names with numbers", StrCmpLogicalW(wide::<8>("page 9").as_ptr(), wide::<8>("Page 10").as_ptr()) < 0);
        let (mut context, mut wrote) = ([usize::MAX; 2], 0);
        check("no room for the context", QueryActCtxW(0x8000_0010, null_mut(), 0, 1, context.as_mut_ptr(), size_of::<usize>(), &mut wrote) == 0 && wrote == size_of_val(&context));
        check("the context", QueryActCtxW(0x8000_0010, null_mut(), 0, 1, context.as_mut_ptr(), wrote, &mut wrote) == 1 && context[0] != usize::MAX && context[1] == 0);
        let mut most = 32;
        let url = wide::<32>("file:///C:/a%20b.txt");
        check("a file's address", UrlIsW(url.as_ptr(), 3) == 1 && PathCreateFromUrlW(url.as_ptr(), text.as_mut_ptr(), &mut most, 0) == 0 && says(&text, "C:\\a b.txt"));
        let name = wide::<16>("OfficeAtom");
        check("a name nobody gave", GlobalFindAtomW(name.as_ptr()) == 0);
        let atom = GlobalAddAtomW(name.as_ptr());
        check("and one there is", atom != 0 && GlobalFindAtomW(name.as_ptr()) == atom);

        let (mut provider, mut hash, mut sum) = (null_mut(), null_mut(), [0; 32]);
        check("a digest", BCryptOpenAlgorithmProvider(&mut provider, wide::<8>("SHA256").as_ptr(), 0, 0) == 0 && BCryptCreateHash(provider, &mut hash, 0, 0, 0, 0, 0) == 0);
        BCryptHashData(hash, b"abc".as_ptr(), 3, 0);
        check("which is the published one", BCryptFinishHash(hash, sum.as_mut_ptr(), 32, 0) == 0 && sum[..4] == [0xba, 0x78, 0x16, 0xbf]);
        BCryptDestroyHash(hash);
        BCryptCloseAlgorithmProvider(provider, 0);
    }
}

/// A function of an object, by its number.
macro_rules! call {
    ($object:expr, $n:literal, $kind:ty $(, $value:expr)*) => {{
        let object: Handle = $object;
        let table = *object.cast::<*const Handle>();
        let function: $kind = core::mem::transmute(*table.add($n));
        function(object $(, $value)*)
    }};
}
/// The clipboard as an object that has data.
fn clipboard() {
    const TEXT: u32 = 13;
    // SAFETY: objects of WolfBridge, held while they are used.
    unsafe {
        OleInitialize(0);
        let memory = GlobalAlloc(2, 10);
        wide::<5>("wolf").iter().enumerate().for_each(|(n, unit)| GlobalLock(memory).add(n).write(*unit));
        OpenClipboard(null_mut());
        EmptyClipboard();
        SetClipboardData(TEXT, memory);
        CloseClipboard();
        let mut object = null_mut();
        check("an object", OleGetClipboard(&mut object) == 0 && !object.is_null());
        let format = Format { kind: TEXT as u16, device: 0, look: 1, part: -1, how: 1 };
        check("it has text", call!(object, 5, extern "system" fn(Handle, *const Format) -> i32, &format) == 0);
        check("but no pictures", call!(object, 5, extern "system" fn(Handle, *const Format) -> i32, &Format { kind: 2, how: 16, ..format }) != 0);
        let mut medium = Medium { how: 0, at: null_mut(), holder: 0 };
        let answer = call!(object, 3, extern "system" fn(Handle, *const Format, *mut Medium) -> i32, &format, &mut medium);
        check("a copy of it", answer == 0 && medium.how == 1 && medium.at != memory && says(core::slice::from_raw_parts(GlobalLock(medium.at), 5), "wolf"));
        ReleaseStgMedium(&mut medium);
        // The same object back: all it has is there anew.
        check("given back", OleSetClipboard(object) == 0 && OleIsCurrentClipboard(object) == 0);
        check("still text", call!(object, 5, extern "system" fn(Handle, *const Format) -> i32, &format) == 0);
        check("left there", OleFlushClipboard() == 0 && OleIsCurrentClipboard(object) == 1);
        check("nobody holds it", call!(object, 2, extern "system" fn(Handle) -> u32) == 0);
        OleUninitialize();
    }
}

#[unsafe(no_mangle)]
extern "C" fn mainCRTStartup() -> ! {
    documents();
    paths();
    signs();
    values();
    clipboard();
    let failed = FAILED.load(SeqCst);
    let _ = writeln!(Out, "office: failed={failed}");
    // SAFETY: ends the process.
    unsafe { ExitProcess(u32::from(failed != 0)) }
}
