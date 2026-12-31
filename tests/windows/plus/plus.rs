//! `plus.exe`: GDI+ (ADR-0575) as programs call it, into pictures, a device
//! context and files. It ends with 0, or with 1 if a check failed, which it names.
#![no_std]
#![no_main]

use core::ffi::c_void;
use core::fmt::Write;
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicU32, Ordering::SeqCst};

type Handle = *mut c_void;
/// A GUID.
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq)]
struct Id(u32, u16, u16, [u8; 8]);

#[repr(C)]
struct Start {
    version: u32,
    #[cfg(target_pointer_width = "64")]
    room: u32,
    call: usize,
    alone: i32,
    own: i32,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Held {
    width: u32,
    height: u32,
    stride: i32,
    format: u32,
    at: *mut u32,
    more: usize,
}
#[repr(C)]
struct Codec {
    id: Id,
    format: Id,
    words: [*const u16; 5],
    flags: u32,
    version: u32,
    signs: [u32; 2],
    sign: [usize; 2],
}
#[repr(C)]
struct Outline {
    width: u32,
    height: u32,
    at: [i32; 2],
    next: [i16; 2],
}

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn DeleteFileW(name: *const u16) -> i32;
    fn ExitProcess(code: u32) -> !;
    fn FreeLibrary(library: Handle) -> i32;
    fn GetModuleHandleW(name: *const u16) -> Handle;
    fn GetProcAddress(library: Handle, name: *const u8) -> Handle;
    fn GetStdHandle(which: u32) -> Handle;
    fn LoadLibraryW(name: *const u16) -> Handle;
    fn WriteFile(file: Handle, from: *const u8, count: u32, written: *mut u32, at: usize) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "gdi32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "gdi32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn CreateCompatibleBitmap(dc: Handle, wide: i32, high: i32) -> Handle;
    fn CreateCompatibleDC(dc: Handle) -> Handle;
    fn DeleteDC(dc: Handle) -> i32;
    fn DeleteObject(object: Handle) -> i32;
    fn GetGlyphOutlineW(dc: Handle, letter: u32, format: u32, to: *mut Outline, bytes: u32, at: *mut u8, by: *const [i32; 4]) -> u32;
    fn GetPixel(dc: Handle, x: i32, y: i32) -> u32;
    fn SelectObject(dc: Handle, object: Handle) -> Handle;
}
#[cfg_attr(target_arch = "x86", link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "user32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn GetDC(window: Handle) -> Handle;
    fn ReleaseDC(window: Handle, dc: Handle) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "gdiplus", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "gdiplus", kind = "raw-dylib"))]
unsafe extern "system" {
    fn GdipAddPathEllipseI(path: Handle, x: i32, y: i32, wide: i32, high: i32) -> i32;
    fn GdipBitmapGetPixel(image: Handle, x: i32, y: i32, to: *mut u32) -> i32;
    fn GdipBitmapLockBits(image: Handle, part: *const [i32; 4], flags: u32, format: u32, to: *mut Held) -> i32;
    fn GdipBitmapSetPixel(image: Handle, x: i32, y: i32, colour: u32) -> i32;
    fn GdipBitmapUnlockBits(image: Handle, held: *mut Held) -> i32;
    fn GdipCreateBitmapFromFile(name: *const u16, to: *mut Handle) -> i32;
    fn GdipCreateBitmapFromScan0(wide: i32, high: i32, stride: i32, format: u32, from: *mut u8, to: *mut Handle) -> i32;
    fn GdipCreateFont(family: Handle, em: f32, style: i32, unit: u32, to: *mut Handle) -> i32;
    fn GdipCreateFontFamilyFromName(name: *const u16, from: Handle, to: *mut Handle) -> i32;
    fn GdipCreateFromHDC(dc: Handle, to: *mut Handle) -> i32;
    fn GdipCreateImageAttributes(to: *mut Handle) -> i32;
    fn GdipCreateLineBrushI(one: *const [i32; 2], two: *const [i32; 2], a: u32, b: u32, how: u32, to: *mut Handle) -> i32;
    fn GdipCreatePath(how: u32, to: *mut Handle) -> i32;
    fn GdipCreatePen1(colour: u32, wide: f32, unit: u32, to: *mut Handle) -> i32;
    fn GdipCreateSolidFill(colour: u32, to: *mut Handle) -> i32;
    fn GdipCreateStringFormat(flags: i32, language: u16, to: *mut Handle) -> i32;
    fn GdipDeleteBrush(brush: Handle) -> i32;
    fn GdipDeleteFont(font: Handle) -> i32;
    fn GdipDeleteFontFamily(family: Handle) -> i32;
    fn GdipDeleteGraphics(at: Handle) -> i32;
    fn GdipDeletePath(path: Handle) -> i32;
    fn GdipDeletePen(pen: Handle) -> i32;
    fn GdipDeleteStringFormat(format: Handle) -> i32;
    fn GdipDisposeImage(image: Handle) -> i32;
    fn GdipDisposeImageAttributes(how: Handle) -> i32;
    fn GdipDrawImageRectRectI(
        at: Handle, image: Handle, x: i32, y: i32, w: i32, h: i32, sx: i32, sy: i32, sw: i32, sh: i32, unit: u32, how: Handle, ask: usize, with: usize,
    ) -> i32;
    fn GdipDrawLineI(at: Handle, pen: Handle, x: i32, y: i32, x2: i32, y2: i32) -> i32;
    fn GdipDrawString(at: Handle, text: *const u16, count: i32, font: Handle, room: *const [f32; 4], format: Handle, brush: Handle) -> i32;
    fn GdipFillPath(at: Handle, brush: Handle, path: Handle) -> i32;
    fn GdipFillRectangleI(at: Handle, brush: Handle, x: i32, y: i32, w: i32, h: i32) -> i32;
    fn GdipGetImageEncoders(count: u32, size: u32, to: *mut Codec) -> i32;
    fn GdipGetImageEncodersSize(count: *mut u32, size: *mut u32) -> i32;
    fn GdipGetImageGraphicsContext(image: Handle, to: *mut Handle) -> i32;
    fn GdipGetImageHeight(image: Handle, to: *mut u32) -> i32;
    fn GdipGetImageRawFormat(image: Handle, to: *mut Id) -> i32;
    fn GdipGetImageWidth(image: Handle, to: *mut u32) -> i32;
    fn GdipGraphicsClear(at: Handle, colour: u32) -> i32;
    fn GdipMeasureString(
        at: Handle, text: *const u16, count: i32, font: Handle, room: *const [f32; 4], format: Handle, to: *mut [f32; 4], fitted: *mut i32, lines: *mut i32,
    ) -> i32;
    fn GdipResetClip(at: Handle) -> i32;
    fn GdipRotateWorldTransform(at: Handle, angle: f32, order: u32) -> i32;
    fn GdipSaveImageToFile(image: Handle, name: *const u16, codec: *const Id, how: *const u32) -> i32;
    fn GdipSetClipRectI(at: Handle, x: i32, y: i32, w: i32, h: i32, how: u32) -> i32;
    fn GdipSetImageAttributesColorMatrix(how: Handle, kind: u32, on: i32, matrix: *const [[f32; 5]; 5], greys: *const [[f32; 5]; 5], flags: u32) -> i32;
    fn GdipSetSmoothingMode(at: Handle, how: i32) -> i32;
    fn GdipTranslateWorldTransform(at: Handle, x: f32, y: f32, order: u32) -> i32;
    fn GdiplusShutdown(token: usize);
    fn GdiplusStartup(token: *mut usize, how: *const Start, to: Handle) -> i32;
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
    let _ = writeln!(Out, "plus: {info}");
    // SAFETY: always there.
    unsafe { ExitProcess(101) }
}
static FAILED: AtomicU32 = AtomicU32::new(0);
#[track_caller]
fn check(what: &str, is: bool) {
    if !is {
        FAILED.fetch_add(1, SeqCst);
        let _ = writeln!(Out, "plus: line {}: {what}", core::panic::Location::caller().line());
    }
}
/// What a call says, which is to be 0.
#[track_caller]
fn good(answer: i32) {
    if answer != 0 {
        FAILED.fetch_add(1, SeqCst);
        let _ = writeln!(Out, "plus: line {}: the answer is {answer}", core::panic::Location::caller().line());
    }
}
/// UTF-16 with a zero after it.
fn wide<const N: usize>(text: &str) -> [u16; N] {
    let mut to = [0; N];
    text.encode_utf16().zip(&mut to[..N - 1]).for_each(|(unit, to)| *to = unit);
    to
}
/// What a call makes.
#[track_caller]
fn made(call: impl FnOnce(*mut Handle) -> i32) -> Handle {
    let mut to = null_mut();
    let answer = call(&mut to);
    if answer != 0 || to.is_null() {
        let _ = writeln!(Out, "plus: line {}: not made, the answer is {answer}", core::panic::Location::caller().line());
        // SAFETY: nothing goes on without it.
        unsafe { ExitProcess(2) }
    }
    to
}

const ARGB: u32 = 0x26_200a;
const RGB: u32 = 0x2_1808;
const BLACK: u32 = 0xff00_0000;
const WHITE: u32 = 0xffff_ffff;
const RED: u32 = 0xffff_0000;
const GREEN: u32 = 0xff00_ff00;
const BLUE: u32 = 0xff00_00ff;
/// Units: pixels.
const PIXELS: u32 = 2;

fn picture(wide: i32, high: i32, format: u32) -> Handle {
    // SAFETY: it has its own pixels.
    made(|to| unsafe { GdipCreateBitmapFromScan0(wide, high, 0, format, null_mut(), to) })
}
fn on(image: Handle) -> Handle {
    // SAFETY: a picture of this program.
    made(|to| unsafe { GdipGetImageGraphicsContext(image, to) })
}
fn solid(colour: u32) -> Handle {
    // SAFETY: a word.
    made(|to| unsafe { GdipCreateSolidFill(colour, to) })
}
#[track_caller]
fn pixel(image: Handle, x: i32, y: i32) -> u32 {
    let mut colour = 0;
    // SAFETY: a picture of this program.
    good(unsafe { GdipBitmapGetPixel(image, x, y, &mut colour) });
    colour
}
/// Whether two colours are as good as one.
fn like(one: u32, other: u32, by: u8) -> bool {
    one.to_le_bytes().iter().zip(other.to_le_bytes()).all(|(a, b)| a.abs_diff(b) <= by)
}

/// Shapes, colours, a clip and turning.
fn shapes() {
    let image = picture(100, 80, ARGB);
    let at = on(image);
    // SAFETY: everything is made here and ended once.
    unsafe {
        check("a new picture has no colour", pixel(image, 3, 3) == 0);
        good(GdipGraphicsClear(at, WHITE));
        let (red, half) = (solid(RED), solid(0x8000_00ff));
        good(GdipFillRectangleI(at, red, 10, 10, 20, 20));
        check("a rectangle", [(9, 10), (10, 10), (29, 29), (30, 29)].map(|(x, y)| pixel(image, x, y)) == [WHITE, RED, RED, WHITE]);
        good(GdipFillRectangleI(at, half, 20, 10, 20, 20));
        check("half a colour", like(pixel(image, 25, 15), 0xff7f_0080, 1) && like(pixel(image, 35, 15), 0xff7f_7fff, 1));
        good(GdipSetSmoothingMode(at, 4));
        let circle = made(|to| GdipCreatePath(0, to));
        good(GdipAddPathEllipseI(circle, 50, 10, 40, 40));
        good(GdipFillPath(at, red, circle));
        let sum: u32 = (50..90).map(|x| 255 - (pixel(image, x, 11) >> 8 & 255)).sum();
        // A pixel's middle is at a whole number: this row is half to one and a half
        // below the top of a circle of 20, chords of 8.9 and 15.2.
        check("a circle", pixel(image, 70, 30) == RED && pixel(image, 51, 11) == WHITE && sum / 255 >= 11 && sum / 255 <= 13);
        good(GdipDeletePath(circle));
        good(GdipSetSmoothingMode(at, 3));
        let green = made(|to| GdipCreatePen1(GREEN, 3., PIXELS, to));
        good(GdipSetClipRectI(at, 0, 60, 50, 20, 0));
        good(GdipDrawLineI(at, green, 5, 65, 95, 65));
        check("a line in a clip", (64..67).all(|y| pixel(image, 20, y) == GREEN) && pixel(image, 20, 62) == WHITE && pixel(image, 60, 65) == WHITE);
        good(GdipResetClip(at));
        good(GdipTranslateWorldTransform(at, 80., 60., 0));
        good(GdipRotateWorldTransform(at, 90., 0));
        // To the right is down now, and down is to the left.
        good(GdipFillRectangleI(at, red, 0, 0, 10, 4));
        check("turned", pixel(image, 78, 68) == RED && pixel(image, 82, 62) == WHITE && pixel(image, 70, 62) == WHITE);
        good(GdipDeletePen(green));
        good(GdipDeleteBrush(red));
        good(GdipDeleteBrush(half));
        good(GdipDeleteGraphics(at));
        let at = on(image);
        let run = made(|to| GdipCreateLineBrushI(&[0, 0], &[100, 0], BLACK, WHITE, 0, to));
        good(GdipFillRectangleI(at, run, 0, 0, 100, 80));
        let greys = [10, 50, 90].map(|x| pixel(image, x, 40) & 255);
        check("from one colour to another", greys.iter().zip([25u32, 128, 230]).all(|(a, b)| a.abs_diff(b) < 6));
        good(GdipDeleteBrush(run));
        good(GdipDeleteGraphics(at));
        good(GdipDisposeImage(image));
    }
}

/// Pixels held, files written and read, and a picture on another.
fn pictures() {
    // SAFETY: as above; `held` is what GDI+ says it is.
    unsafe {
        let image = picture(16, 8, ARGB);
        let mut held = Held { width: 0, height: 0, stride: 0, format: 0, at: null_mut(), more: 0 };
        good(GdipBitmapLockBits(image, null(), 3, ARGB, &mut held));
        check("held", (held.width, held.height, held.stride, held.format) == (16, 8, 64, ARGB));
        for n in 0..128 {
            held.at.add(n).write(BLACK | (n as u32 % 16) << 20 | (n as u32 / 16) << 13);
        }
        good(GdipBitmapUnlockBits(image, &mut held));
        good(GdipBitmapSetPixel(image, 15, 7, 0x4012_3456));
        let (mut count, mut size) = (0, 0);
        good(GdipGetImageEncodersSize(&mut count, &mut size));
        let mut room = [0u64; 256];
        check("the encoders", count >= 3 && size as usize <= room.len() * 8 && size as usize >= count as usize * size_of::<Codec>());
        good(GdipGetImageEncoders(count, size, room.as_mut_ptr().cast()));
        let codecs = core::slice::from_raw_parts(room.as_ptr().cast::<Codec>(), count as usize);
        for (kind, name, exact) in [("image/png", "plus.png", true), ("image/bmp", "plus.bmp", false), ("image/jpeg", "plus.jpg", false)] {
            let said = |codec: &&Codec| kind.encode_utf16().enumerate().all(|(n, unit)| *codec.words[4].add(n) == unit);
            let Some(codec) = codecs.iter().find(said) else {
                check(kind, false);
                continue;
            };
            let name = wide::<16>(name);
            good(GdipSaveImageToFile(image, name.as_ptr(), &codec.id, null()));
            let back = made(|to| GdipCreateBitmapFromFile(name.as_ptr(), to));
            let (mut size, mut format) = ([0; 2], Id::default());
            good(GdipGetImageWidth(back, &mut size[0]));
            good(GdipGetImageHeight(back, &mut size[1]));
            good(GdipGetImageRawFormat(back, &mut format));
            check("what it says of itself", size == [16, 8] && format == codec.format);
            // JPEG keeps one colour for four pixels, and half a step is 8 of red and 16 of green.
            check(kind, pixel(back, 4, 5) == pixel(image, 4, 5) || !exact && like(pixel(back, 4, 5), pixel(image, 4, 5), 16));
            check("what is seen through", !exact || pixel(back, 15, 7) == 0x4012_3456);
            good(GdipDisposeImage(back));
            check("the file is free again", DeleteFileW(name.as_ptr()) == 1);
        }
        let mut none = null_mut();
        check("no such file", GdipCreateBitmapFromFile(wide::<16>("nobody.png").as_ptr(), &mut none) != 0 && none.is_null());
        // Twice as large, and red and blue the other way round.
        let large = picture(32, 16, RGB);
        let at = on(large);
        let how = made(|to| GdipCreateImageAttributes(to));
        let mut matrix = [[0.; 5]; 5];
        [(0, 2), (1, 1), (2, 0), (3, 3), (4, 4)].iter().for_each(|&(a, b)| matrix[a][b] = 1.);
        good(GdipSetImageAttributesColorMatrix(how, 0, 1, &matrix, null(), 0));
        good(GdipGraphicsClear(at, WHITE));
        good(GdipDrawImageRectRectI(at, image, 0, 0, 32, 16, 4, 4, 1, 1, PIXELS, how, 0, 0));
        let want = pixel(image, 4, 4);
        check("another picture's colours", like(pixel(large, 15, 8), BLACK | (want & 255) << 16 | want & 0xff00 | want >> 16 & 255, 2));
        good(GdipDisposeImageAttributes(how));
        good(GdipDeleteGraphics(at));
        good(GdipDisposeImage(large));
        good(GdipDisposeImage(image));
    }
}

/// Text on a device context of GDI's, and what it is measured to take.
fn words() {
    // SAFETY: as above.
    unsafe {
        let screen = GetDC(null_mut());
        let dc = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, 200, 60);
        ReleaseDC(null_mut(), screen);
        let before = SelectObject(dc, bitmap);
        let at = made(|to| GdipCreateFromHDC(dc, to));
        good(GdipGraphicsClear(at, WHITE));
        let family = made(|to| GdipCreateFontFamilyFromName(wide::<8>("Arial").as_ptr(), null_mut(), to));
        let font = made(|to| GdipCreateFont(family, 24., 0, PIXELS, to));
        let format = made(|to| GdipCreateStringFormat(0, 0, to));
        let text = wide::<16>("Wolf und Lamm");
        let mut taken = [[0f32; 4]; 2];
        let (mut fitted, mut lines) = ([0; 2], [0; 2]);
        for (n, count) in [4, 13].into_iter().enumerate() {
            good(GdipMeasureString(at, text.as_ptr(), count, font, &[0., 0., 400., 100.], format, &mut taken[n], &mut fitted[n], &mut lines[n]));
        }
        check("how wide text is", fitted == [4, 13] && lines == [1, 1] && taken[0][2] > 40. && taken[0][2] < 90. && taken[1][2] > 2. * taken[0][2]);
        good(GdipMeasureString(at, text.as_ptr(), 13, font, &[0., 0., 130., 100.], format, &mut taken[1], &mut fitted[1], &mut lines[1]));
        check("text in two lines", lines[1] == 2 && taken[1][3] > 1.7 * taken[0][3] && taken[1][2] <= 130.);
        let blue = solid(BLUE);
        good(GdipDrawString(at, text.as_ptr(), 4, font, &[10., 5., 180., 50.], format, blue));
        good(GdipDeleteGraphics(at));
        // GDI has it at once: COLORREF, so blue is the highest.
        let mut ink = [0; 2];
        for (x, y) in (0..200).flat_map(|x| (0..60).map(move |y| (x, y))) {
            let inside = x >= 10 && (x as f32) < 10. + taken[0][2] && y >= 5 && (y as f32) < 5. + taken[0][3];
            ink[usize::from(inside)] += u32::from(GetPixel(dc, x, y) & 0xffff != 0xffff);
        }
        check("text", ink[0] == 0 && ink[1] > 150 && ink[1] < 1200);
        for (end, what) in [(GdipDeleteBrush as unsafe extern "system" fn(Handle) -> i32, blue), (GdipDeleteStringFormat, format), (GdipDeleteFont, font), (GdipDeleteFontFamily, family)] {
            good(end(what));
        }
        // GDI's own letters: how large, their pixels, and their outlines.
        let same = [0x1_0000, 0, 0, 0x1_0000];
        let mut about = Outline { width: 0, height: 0, at: [0; 2], next: [0; 2] };
        let mut room = [0u32; 512];
        let grey = GetGlyphOutlineW(dc, 'H'.into(), 6, &mut about, 0, null_mut(), &same);
        check("a letter's pixels", grey == about.width.next_multiple_of(4) * about.height && grey > 0 && about.next[0] > 0 && about.next[1] == 0);
        check("65 greys", GetGlyphOutlineW(dc, 'H'.into(), 6, &mut about, 2048, room.as_mut_ptr().cast(), &same) == grey);
        check("no more than 64", room.iter().flat_map(|w| w.to_le_bytes()).max().is_some_and(|most| most > 32 && most <= 64));
        let bytes = GetGlyphOutlineW(dc, 'H'.into(), 2, &mut about, 2048, room.as_mut_ptr().cast(), &same);
        // Twelve corners, and nothing curved; the letters it begins with are bold.
        check("its outline", bytes.is_multiple_of(108) && bytes > 0 && room[0] == 108 && room[1] == 24 && room[4] & 0xffff == 1);
        check("nothing to see", GetGlyphOutlineW(dc, ' '.into(), 6, &mut about, 0, null_mut(), &same) == 0 && about.next[0] > 0);
        SelectObject(dc, before);
        DeleteObject(bitmap);
        DeleteDC(dc);
    }
}

/// The library as programs find it by its name.
fn library() {
    // SAFETY: the name is there, and what is loaded is given back.
    unsafe {
        let there = GetModuleHandleW(wide::<16>("GdiPlus").as_ptr());
        let again = LoadLibraryW(wide::<16>("gdiplus.dll").as_ptr());
        check("one library", !there.is_null() && there == again);
        check("its functions", !GetProcAddress(again, c"GdipCreatePen2".as_ptr().cast()).is_null() && GetProcAddress(again, c"GdipNobody".as_ptr().cast()).is_null());
        check("giving it back", FreeLibrary(again) == 1 && GetModuleHandleW(wide::<16>("gdiplus").as_ptr()) == there);
    }
}

#[unsafe(no_mangle)]
extern "C" fn mainCRTStartup() -> ! {
    let mut token = 0;
    let mut pen = null_mut();
    // SAFETY: a start of version 1, whose token ends it.
    unsafe {
        check("nothing before the start", GdipCreatePen1(RED, 1., PIXELS, &mut pen) == 18 && pen.is_null());
        let start = Start { version: 1, #[cfg(target_pointer_width = "64")] room: 0, call: 0, alone: 0, own: 0 };
        good(GdiplusStartup(&mut token, &start, null_mut()));
    }
    library();
    shapes();
    pictures();
    words();
    // SAFETY: the token of the start.
    unsafe { GdiplusShutdown(token) };
    let failed = FAILED.load(SeqCst);
    let _ = writeln!(Out, "plus: failed={failed}");
    // SAFETY: ends the process.
    unsafe { ExitProcess(u32::from(failed != 0)) }
}
