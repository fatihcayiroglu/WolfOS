//! `play.exe`: a small program on the published SDL2.dll, as games are
//! (ADR-0523): its window, its pictures by Direct3D 11, its sound and its events.
//! It says every check and ends with how many failed; the smoke looks and types.
#![no_std]
#![no_main]

use core::ffi::{CStr, c_char, c_void};
use core::fmt::Write;
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicU32, Ordering::SeqCst};

type Handle = usize;
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}
/// SDL_RendererInfo
#[repr(C)]
struct Info {
    name: *const c_char,
    flags: u32,
    formats: u32,
    texture_formats: [u32; 16],
    most: [i32; 2],
}
/// SDL_AudioSpec
#[repr(C)]
struct Sound {
    rate: i32,
    format: u16,
    channels: u8,
    silence: u8,
    samples: u16,
    padding: u16,
    size: u32,
    call: Option<extern "C" fn(*mut c_void, *mut u8, i32)>,
    with: *mut c_void,
}
#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn CloseHandle(handle: Handle) -> i32;
    fn CreateFileA(name: *const c_char, access: u32, share: u32, safety: usize, how: u32, flags: u32, like: usize) -> Handle;
    fn ExitProcess(status: u32) -> !;
    fn GetStdHandle(which: u32) -> Handle;
    fn WriteFile(file: Handle, from: *const u8, count: u32, written: *mut u32, overlapped: usize) -> i32;
}
#[link(name = "SDL2", kind = "raw-dylib")]
unsafe extern "C" {
    fn SDL_AudioInit(name: *const c_char) -> i32;
    fn SDL_AudioQuit();
    fn SDL_CloseAudioDevice(device: u32);
    fn SDL_CreateRenderer(window: Handle, which: i32, flags: u32) -> Handle;
    fn SDL_CreateTexture(renderer: Handle, format: u32, access: i32, w: i32, h: i32) -> Handle;
    fn SDL_CreateWindow(title: *const c_char, x: i32, y: i32, w: i32, h: i32, flags: u32) -> Handle;
    fn SDL_Delay(milliseconds: u32);
    fn SDL_DestroyRenderer(renderer: Handle);
    fn SDL_DestroyTexture(texture: Handle);
    fn SDL_DestroyWindow(window: Handle);
    fn SDL_GetCurrentAudioDriver() -> *const c_char;
    fn SDL_GetError() -> *const c_char;
    fn SDL_GetNumAudioDevices(records: i32) -> i32;
    fn SDL_GetQueuedAudioSize(device: u32) -> u32;
    fn SDL_GetRendererInfo(renderer: Handle, to: *mut Info) -> i32;
    fn SDL_GetVersion(to: *mut [u8; 3]);
    fn SDL_Init(what: u32) -> i32;
    fn SDL_OpenAudioDevice(name: *const c_char, records: i32, wanted: *const Sound, got: *mut Sound, may_change: i32) -> u32;
    fn SDL_PauseAudioDevice(device: u32, pause: i32);
    fn SDL_QueueAudio(device: u32, from: *const i16, size: u32) -> i32;
    fn SDL_Quit();
    fn SDL_RenderClear(renderer: Handle) -> i32;
    fn SDL_RenderCopy(renderer: Handle, texture: Handle, from: *const Rect, to: *const Rect) -> i32;
    fn SDL_RenderCopyEx(renderer: Handle, texture: Handle, from: *const Rect, to: *const Rect, angle: f64, round: *const [i32; 2], flip: u32) -> i32;
    fn SDL_RenderDrawLine(renderer: Handle, x1: i32, y1: i32, x2: i32, y2: i32) -> i32;
    fn SDL_RenderFillRect(renderer: Handle, place: *const Rect) -> i32;
    fn SDL_RenderPresent(renderer: Handle);
    fn SDL_RenderReadPixels(renderer: Handle, place: *const Rect, format: u32, to: *mut u32, row: i32) -> i32;
    fn SDL_SetHint(name: *const c_char, value: *const c_char) -> i32;
    fn SDL_SetRenderDrawBlendMode(renderer: Handle, mode: u32) -> i32;
    fn SDL_SetRenderDrawColor(renderer: Handle, r: u8, g: u8, b: u8, a: u8) -> i32;
    fn SDL_SetRenderTarget(renderer: Handle, texture: Handle) -> i32;
    fn SDL_SetWindowTitle(window: Handle, title: *const c_char);
    fn SDL_UpdateTexture(texture: Handle, place: *const Rect, from: *const u32, row: i32) -> i32;
    fn SDL_WaitEventTimeout(to: *mut [u32; 14], milliseconds: i32) -> i32;
}
#[link(name = "vcruntime140", kind = "raw-dylib")]
unsafe extern "C" {
    #[allow(dead_code, reason = "the core library calls it")]
    fn memcmp(one: *const c_void, other: *const c_void, count: usize) -> i32;
    #[allow(dead_code, reason = "the core library calls it")]
    fn memcpy(to: *mut c_void, from: *const c_void, count: usize) -> *mut c_void;
    #[allow(dead_code, reason = "the core library calls it")]
    fn strlen(text: *const c_char) -> usize;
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
        // SAFETY: the text is there.
        unsafe { WriteFile(GetStdHandle(-11i32 as u32), text.as_ptr(), text.len() as u32, &mut written, 0) };
        Ok(())
    }
}
static FAILED: AtomicU32 = AtomicU32::new(0);
fn check(what: &str, fine: bool) {
    if !fine {
        FAILED.fetch_add(1, SeqCst);
    }
    let _ = writeln!(Out, "{} {what}", if fine { "ok" } else { "FAILED" });
}
fn same<T: PartialEq + core::fmt::Debug>(what: &str, got: T, wanted: T) {
    if got != wanted {
        let _ = writeln!(Out, "{what}: {got:x?}, not {wanted:x?}");
    }
    check(what, got == wanted);
}
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    let _ = writeln!(Out, "{info}");
    // SAFETY: ends the process.
    unsafe { ExitProcess(101) }
}

/// Whether SDL did it, and else why not.
fn done(what: &str, fine: bool) {
    if !fine {
        // SAFETY: SDL always has a text.
        let why = unsafe { CStr::from_ptr(SDL_GetError()) }.to_str().unwrap_or("?");
        let _ = writeln!(Out, "{what}: {why}");
    }
    check(what, fine);
}

/// The wave of WolfOS's own `play`, which the smoke knows too.
fn wave(at: u32) -> i16 {
    let x = i64::from(at % 24000);
    let y = 16000 * x * (24000 - x) / (12000 * 12000);
    (if at < 24000 { y } else { -y }) as i16
}

/// SDL_PIXELFORMAT_ARGB8888
const ARGB: u32 = 0x1636_2004;

/// One picture: what is drawn on what, and in which order, is all in it.
unsafe fn draw(renderer: Handle, picture: Handle, own: Handle, at: i32) {
    unsafe {
        SDL_SetRenderDrawColor(renderer, 0x20, 0x40, 0x60, 255);
        SDL_RenderClear(renderer);
        SDL_SetRenderDrawColor(renderer, 0xff, 0x80, 0, 255);
        SDL_RenderFillRect(renderer, &Rect { x: 20, y: 20, w: 60, h: 40 });
        SDL_RenderCopy(renderer, picture, null(), &Rect { x: 100, y: 20, w: 64, h: 64 });
        // Half of itself, by its own alpha, over the orange one.
        SDL_SetRenderDrawBlendMode(renderer, 1);
        SDL_SetRenderDrawColor(renderer, 0, 0, 0xff, 128);
        SDL_RenderFillRect(renderer, &Rect { x: 40, y: 40, w: 80, h: 80 });
        SDL_SetRenderDrawBlendMode(renderer, 0);
        SDL_SetRenderDrawColor(renderer, 255, 255, 255, 255);
        SDL_RenderDrawLine(renderer, 10, 150, 290, 150);
        // The one that was drawn before, a quarter turned.
        SDL_RenderCopyEx(renderer, own, null(), &Rect { x: 200, y: 100, w: 32, h: 32 }, 90.0, null(), 0);
        SDL_RenderFillRect(renderer, &Rect { x: at, y: 170, w: 20, h: 20 });
    }
}
/// Where, and what has to be there, of which the smoke looks at some.
const SEEN: [((i32, i32), u32); 12] = [
    ((5, 5), 0x204060),
    ((20, 20), 0xff8000),
    ((79, 39), 0xff8000),
    ((80, 30), 0x204060),
    ((100, 20), 0xff0000),
    ((163, 20), 0x00ff00),
    ((131, 83), 0x0000ff),
    ((41, 41), 0x7f4080),
    ((60, 110), 0x1020b0),
    ((150, 150), 0xffffff),
    // Its upper half was red and the lower green: turned, the right one is red.
    ((230, 116), 0xff0000),
    ((202, 116), 0x008000),
];

#[unsafe(no_mangle)]
extern "system" fn mainCRTStartup() -> ! {
    // SAFETY: SDL's own rules are kept.
    unsafe {
        let mut version = [0; 3];
        SDL_GetVersion(&mut version);
        same("the published SDL", version, [2, 30, 11]);
        SDL_SetHint(c"SDL_RENDER_DRIVER".as_ptr(), c"direct3d11".as_ptr());
        // SDL_INIT_TIMER, AUDIO, VIDEO, EVENTS
        done("begins", SDL_Init(0x4031) == 0);
        let window = SDL_CreateWindow(c"Play".as_ptr(), 60, 60, 300, 200, 4);
        done("a window", window != 0);
        // SDL_RENDERER_ACCELERATED, TARGETTEXTURE
        let renderer = SDL_CreateRenderer(window, -1, 2 | 8);
        done("a renderer", renderer != 0);
        let mut info = core::mem::zeroed::<Info>();
        SDL_GetRendererInfo(renderer, &mut info);
        same("by Direct3D 11", CStr::from_ptr(info.name).to_bytes(), b"direct3d11");

        let picture = SDL_CreateTexture(renderer, ARGB, 0, 2, 2);
        done("a picture", picture != 0 && SDL_UpdateTexture(picture, null(), [0xffff_0000, 0xff00_ff00, 0xff00_00ff, 0xffff_ffff].as_ptr(), 8) == 0);
        let own = SDL_CreateTexture(renderer, ARGB, 2, 32, 32);
        done("one to draw on", own != 0 && SDL_SetRenderTarget(renderer, own) == 0);
        SDL_SetRenderDrawColor(renderer, 255, 0, 0, 255);
        SDL_RenderClear(renderer);
        SDL_SetRenderDrawColor(renderer, 0, 128, 0, 255);
        SDL_RenderFillRect(renderer, &Rect { x: 0, y: 16, w: 32, h: 16 });
        done("back to the window", SDL_SetRenderTarget(renderer, 0) == 0);

        draw(renderer, picture, own, 10);
        let mut got = [0; SEEN.len()];
        for (to, ((x, y), _)) in got.iter_mut().zip(SEEN) {
            done("reading", SDL_RenderReadPixels(renderer, &Rect { x, y, w: 1, h: 1 }, ARGB, to, 4) == 0);
        }
        same("what was drawn", got.map(|c| c & 0xff_ffff), SEEN.map(|s| s.1));
        SDL_RenderPresent(renderer);

        // A tone of a quarter of a second by each way to play, if there is
        // anything that sounds. It begins with the first.
        let wanted = Sound { rate: 48000, format: 0x8010, channels: 2, silence: 0, samples: 4096, padding: 0, size: 0, call: None, with: null_mut() };
        same("by WASAPI", CStr::from_ptr(SDL_GetCurrentAudioDriver()).to_bytes(), b"wasapi");
        for (way, hertz) in [(c"wasapi", 660), (c"directsound", 770), (c"winmm", 880)] {
            SDL_AudioQuit();
            done("another way to play", SDL_AudioInit(way.as_ptr()) == 0);
            same("that is it", CStr::from_ptr(SDL_GetCurrentAudioDriver()), way);
            let sounds = SDL_GetNumAudioDevices(0) > 0;
            let device = SDL_OpenAudioDevice(null(), 0, &wanted, null_mut(), 0);
            let _ = writeln!(Out, "sound: {sounds}");
            check("as many as it says", (device != 0) == sounds);
            if sounds {
                let mut part = [0i16; 1200];
                for n in 0..20 {
                    part.iter_mut().enumerate().for_each(|(at, sample)| *sample = wave((n * 600 + at as u32 / 2) * hertz % 48000));
                    SDL_QueueAudio(device, part.as_ptr(), 2400);
                }
                SDL_PauseAudioDevice(device, 0);
                let mut left = 100;
                while left > 0 && SDL_GetQueuedAudioSize(device) != 0 {
                    SDL_Delay(20);
                    left -= 1;
                }
                check("was played", left > 0);
                // SDL's ring for DirectSound has eight parts of 85 ms, which are
                // played on while it closes: until none has the tone any more.
                SDL_Delay(1000);
                SDL_CloseAudioDevice(device);
            }
        }
        SDL_SetWindowTitle(window, c"Playing".as_ptr());
        let _ = writeln!(Out, "ready failed={}", FAILED.load(SeqCst));
        // The smoke waits for this.
        let file = CreateFileA(c"play.txt".as_ptr(), 0x4000_0000, 0, 0, 2, 0, 0);
        WriteFile(file, b"ready".as_ptr(), 5, &mut 0, 0);
        CloseHandle(file);

        // The arrows move the square, a click brings it there, and closing ends.
        let mut at = 10;
        let mut event = [0u32; 14];
        loop {
            if SDL_WaitEventTimeout(&mut event, 1000) == 0 {
                continue;
            }
            match event[0] {
                // SDL_QUIT
                0x100 => break,
                // SDL_KEYDOWN and its SDL_Keycode, then SDL_MOUSEBUTTONDOWN and x
                0x300 if event[5] == 0x4000_004f => at += 50,
                0x300 if event[5] == 0x4000_0050 => at -= 50,
                0x401 => at = event[5] as i32,
                _ => {}
            }
            draw(renderer, picture, own, at);
            SDL_RenderPresent(renderer);
        }
        SDL_DestroyTexture(picture);
        SDL_DestroyTexture(own);
        SDL_DestroyRenderer(renderer);
        SDL_DestroyWindow(window);
        SDL_Quit();
        let _ = writeln!(Out, "failed={}", FAILED.load(SeqCst));
        ExitProcess(FAILED.load(SeqCst))
    }
}
