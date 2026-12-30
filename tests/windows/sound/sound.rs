//! `sound.exe`: what Windows programs that play and record rely on (ADR-0521).
//! It says every check and ends with how many failed; the smoke hears what it
//! plays and reads what it recorded.
#![no_std]
#![no_main]

use core::ffi::c_void;
use core::fmt::Write;
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicU32, Ordering::SeqCst};

type Handle = usize;

#[repr(C)]
#[derive(Clone, Copy)]
struct Format {
    kind: u16,
    channels: u16,
    rate: u32,
    a_second: u32,
    frame: u16,
    bits: u16,
    more: u16,
}
const fn format(channels: u16, rate: u32, bits: u16) -> Format {
    let frame = channels * bits / 8;
    Format { kind: 1, channels, rate, a_second: rate * frame as u32, frame, bits, more: 0 }
}
#[repr(C)]
struct Header {
    data: *mut u8,
    size: u32,
    recorded: u32,
    user: usize,
    flags: u32,
    loops: u32,
    next: usize,
    reserved: usize,
}
impl Header {
    fn of(data: &mut [i16]) -> Self {
        Self { data: data.as_mut_ptr().cast(), size: data.len() as u32 * 2, recorded: 0, user: 0, flags: 0, loops: 0, next: 0, reserved: 0 }
    }
}
const SIZE: u32 = size_of::<Header>() as u32;
const DONE: u32 = 1;

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn Beep(hertz: u32, milliseconds: u32) -> i32;
    fn CloseHandle(handle: Handle) -> i32;
    fn CreateEventW(safety: usize, manual: i32, set: i32, name: *const u16) -> Handle;
    fn CreateFileA(name: *const u8, access: u32, share: u32, safety: usize, how: u32, flags: u32, like: usize) -> Handle;
    fn ExitProcess(status: u32) -> !;
    fn GetStdHandle(which: u32) -> Handle;
    fn Sleep(milliseconds: u32);
    fn WaitForSingleObject(handle: Handle, patience: u32) -> u32;
    fn WriteFile(file: Handle, from: *const u8, count: u32, written: *mut u32, overlapped: usize) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "winmm", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "winmm", kind = "raw-dylib"))]
unsafe extern "system" {
    fn PlaySoundW(name: *const u16, module: Handle, flags: u32) -> i32;
    fn timeBeginPeriod(milliseconds: u32) -> u32;
    fn timeGetDevCaps(to: *mut [u32; 2], size: u32) -> u32;
    fn timeGetTime() -> u32;
    fn timeKillEvent(id: u32) -> u32;
    fn timeSetEvent(milliseconds: u32, fine: u32, to: usize, with: usize, flags: u32) -> u32;
    fn waveInAddBuffer(handle: Handle, header: *mut Header, size: u32) -> u32;
    fn waveInClose(handle: Handle) -> u32;
    fn waveInOpen(to: *mut Handle, device: u32, format: *const Format, call: usize, with: usize, flags: u32) -> u32;
    fn waveInPrepareHeader(handle: Handle, header: *mut Header, size: u32) -> u32;
    fn waveInReset(handle: Handle) -> u32;
    fn waveInStart(handle: Handle) -> u32;
    fn waveOutClose(handle: Handle) -> u32;
    fn waveOutGetDevCapsW(device: usize, to: *mut [u16; 42], size: u32) -> u32;
    fn waveOutGetNumDevs() -> u32;
    fn waveOutGetPosition(handle: Handle, to: *mut [u32; 3], size: u32) -> u32;
    fn waveOutOpen(to: *mut Handle, device: u32, format: *const Format, call: usize, with: usize, flags: u32) -> u32;
    fn waveOutPause(handle: Handle) -> u32;
    fn waveOutPrepareHeader(handle: Handle, header: *mut Header, size: u32) -> u32;
    fn waveOutReset(handle: Handle) -> u32;
    fn waveOutRestart(handle: Handle) -> u32;
    fn waveOutSetVolume(handle: Handle, volume: u32) -> u32;
    fn waveOutUnprepareHeader(handle: Handle, header: *mut Header, size: u32) -> u32;
    fn waveOutWrite(handle: Handle, header: *mut Header, size: u32) -> u32;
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
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    let _ = writeln!(Out, "{info}");
    // SAFETY: ends the process.
    unsafe { ExitProcess(101) }
}

/// The wave of WolfOS's own `play`, which the smoke knows too.
fn wave(at: u32) -> i16 {
    let x = i64::from(at % 24000);
    let y = 16000 * x * (24000 - x) / (12000 * 12000);
    (if at < 24000 { y } else { -y }) as i16
}
/// Every `step`th of `to` from `first` on is a tone.
fn tone(to: &mut [i16], first: usize, step: usize, hertz: u32, rate: u32) {
    for (n, one) in to[first..].iter_mut().step_by(step).enumerate() {
        *one = wave((n as u64 * u64::from(hertz) * u64::from(48000 / rate) % 48000) as u32);
    }
}

static mut ROOM: [i16; 200_000] = [0; 200_000];
static OPENED: AtomicU32 = AtomicU32::new(0);
static OVER: AtomicU32 = AtomicU32::new(0);
static CLOSED: AtomicU32 = AtomicU32::new(0);
extern "system" fn told(_handle: Handle, what: u32, with: usize, header: usize, _more: usize) {
    if with != 77 {
        return;
    }
    match what {
        0x3bb => &OPENED,
        // SAFETY: the header is the one that is over.
        0x3bd if unsafe { (*(header as *const Header)).flags } & DONE != 0 => &OVER,
        0x3bc => &CLOSED,
        _ => return,
    }
    .fetch_add(1, SeqCst);
}
static RANG: AtomicU32 = AtomicU32::new(0);
extern "system" fn ring(_id: u32, _what: u32, with: usize, _a: usize, _b: usize) {
    RANG.fetch_add(with as u32, SeqCst);
}
fn until(milliseconds: u32, test: impl Fn() -> bool) -> bool {
    // SAFETY: no arguments that could be wrong.
    unsafe {
        let begun = timeGetTime();
        while !test() {
            if timeGetTime().wrapping_sub(begun) > milliseconds {
                return false;
            }
            Sleep(10);
        }
    }
    true
}

unsafe fn devices() {
    unsafe {
        let mut caps = [0u16; 42];
        check("one device", waveOutGetNumDevs() == 1 && waveOutGetDevCapsW(0, &mut caps, 84) == 0 && caps[4..13].iter().copied().eq("WolfAudio".encode_utf16()));
        check("and no other", waveOutGetDevCapsW(1, &mut caps, 84) == 2);
        let mut handle = 0;
        let packed = Format { kind: 2, bits: 4, ..format(1, 8000, 16) };
        check("a format it does not know", waveOutOpen(&mut handle, 0, &packed, 0, 0, 0) == 32 && handle == 0);
        check("a format it would play", waveOutOpen(null_mut(), 0, &format(2, 44100, 16), 0, 0, 1) == 0);
        let mut fine = [0; 2];
        check("the clock is what it says", timeGetDevCaps(&mut fine, 8) == 0 && timeBeginPeriod(fine[0]) == 0 && timeBeginPeriod(fine[0] - 1) == 97);
    }
}

/// A part three times and another once, at half the rate.
unsafe fn loops(room: &mut [i16]) {
    unsafe {
        let mut handle = 0;
        check("a device opens", waveOutOpen(&mut handle, u32::MAX, &format(1, 24000, 16), told as *const () as usize, 77, 0x30000) == 0 && OPENED.load(SeqCst) == 1);
        let (one, two) = room[..7200].split_at_mut(4800);
        tone(one, 0, 1, 440, 24000);
        tone(two, 0, 1, 550, 24000);
        let mut headers = [Header::of(one), Header::of(two)];
        check("only prepared", waveOutWrite(handle, &mut headers[0], SIZE) == 34);
        for header in &mut headers {
            waveOutPrepareHeader(handle, header, SIZE);
        }
        (headers[0].flags, headers[0].loops) = (headers[0].flags | 4 | 8, 3);
        let all = headers.as_mut_ptr();
        check("two parts are taken", waveOutWrite(handle, all, SIZE) == 0 && waveOutWrite(handle, all.add(1), SIZE) == 0);
        check("and are not over", waveOutUnprepareHeader(handle, all, SIZE) == 33 && waveOutClose(handle) == 33);
        check("each is over once", until(5000, || OVER.load(SeqCst) == 2) && (*all).flags & DONE != 0);
        let heard = || {
            let mut time = [2, 0, 0];
            waveOutGetPosition(handle, &mut time, 12);
            time
        };
        check("all was heard", until(1000, || heard() == [2, 3 * 4800 + 2400, 0]));
        check("it closes", waveOutUnprepareHeader(handle, all, SIZE) == 0 && waveOutClose(handle) == 0 && CLOSED.load(SeqCst) == 1);
        check("and is gone", waveOutPause(handle) == 5);
        Sleep(300);
    }
}

/// Two at once, one on each side, the second at half its volume.
unsafe fn together(room: &mut [i16]) {
    unsafe {
        let how = format(2, 48000, 16);
        let event = CreateEventW(0, 0, 0, null());
        let mut handles = [0; 2];
        let (left, right) = room[..96_000].split_at_mut(48_000);
        left.fill(0);
        right.fill(0);
        tone(left, 0, 2, 300, 48000);
        tone(right, 1, 2, 700, 48000);
        let mut headers = [Header::of(left), Header::of(right)];
        for (handle, header) in handles.iter_mut().zip(&mut headers) {
            check("another opens", waveOutOpen(handle, 0, &how, event, 0, 0x50000) == 0);
            waveOutPause(*handle);
            waveOutPrepareHeader(*handle, header, SIZE);
            waveOutWrite(*handle, header, SIZE);
        }
        check("its volume", waveOutSetVolume(handles[1], 0x8000_8000) == 0);
        Sleep(50);
        check("nothing sounds yet", headers.iter().all(|h| h.flags & DONE == 0));
        check("both go on", handles.map(|h| waveOutRestart(h)) == [0, 0]);
        let all = &raw const headers;
        check("both are over", until(5000, || (0..2).all(|n| (*all)[n].flags & DONE != 0)) && WaitForSingleObject(event, 0) == 0);
        check("both close", handles.map(|h| waveOutClose(h)) == [0, 0]);
        CloseHandle(event);
        Sleep(300);
    }
}

/// A file, a tone, and one that is cut off.
unsafe fn whole(room: &mut [i16]) {
    unsafe {
        let how = format(1, 48000, 16);
        let samples = &mut room[..9600];
        tone(samples, 0, 1, 500, 48000);
        let size = samples.len() as u32 * 2;
        let file = CreateFileA(c"tone.wav".as_ptr().cast(), 0x4000_0000, 0, 0, 2, 0, 0);
        let mut written = 0;
        let mut all = true;
        for part in [&b"RIFF"[..], &(36 + size).to_le_bytes(), b"WAVEfmt \x10\0\0\0", core::slice::from_raw_parts((&raw const how).cast(), 16), b"data", &size.to_le_bytes()] {
            all &= WriteFile(file, part.as_ptr(), part.len() as u32, &mut written, 0) != 0;
        }
        all &= WriteFile(file, samples.as_ptr().cast(), size, &mut written, 0) != 0;
        CloseHandle(file);
        let name = [b't', b'o', b'n', b'e', 0].map(u16::from);
        let begun = timeGetTime();
        check("a file sounds", all && PlaySoundW(name.as_ptr(), 0, 0x2_0002) != 0 && timeGetTime() - begun >= 190);
        check("one that is not there does not", PlaySoundW([b'x', 0].map(u16::from).as_ptr(), 0, 0x2_0002) == 0);
        Sleep(300);
        check("a beep", Beep(1000, 100) != 0 && Beep(1, 100) == 0);
        Sleep(300);
        let long = &mut room[..96_000];
        tone(long, 0, 1, 400, 48000);
        let mut handle = 0;
        waveOutOpen(&mut handle, 0, &how, 0, 0, 0);
        let mut header = Header::of(long);
        waveOutPrepareHeader(handle, &mut header, SIZE);
        waveOutWrite(handle, &mut header, SIZE);
        let begun = timeGetTime();
        Sleep(400);
        let mut time = [1, 0, 0];
        waveOutGetPosition(handle, &mut time, 12);
        let passed = timeGetTime() - begun;
        let _ = writeln!(Out, "at {} ms after {passed}", time[1]);
        check("it is where it should be", (100..=passed + 10).contains(&time[1]));
        check("it stops at once", waveOutReset(handle) == 0 && header.flags & DONE != 0);
        time[0] = 4;
        check("and is at its beginning", waveOutGetPosition(handle, &mut time, 12) == 0 && time[1] == 0 && waveOutClose(handle) == 0);
        Sleep(300);
    }
}

unsafe fn record(room: &mut [i16]) {
    unsafe {
        let event = CreateEventW(0, 0, 0, null());
        let mut handle = 0;
        check("the microphone opens", waveInOpen(&mut handle, u32::MAX, &format(2, 48000, 16), event, 0, 0x50000) == 0);
        let (one, two) = room[..8000].split_at_mut(4000);
        let mut headers = [Header::of(one), Header::of(two)];
        let all = headers.as_mut_ptr();
        for n in 0..2 {
            check("it takes a part", waveInPrepareHeader(handle, all.add(n), SIZE) == 0 && waveInAddBuffer(handle, all.add(n), SIZE) == 0);
        }
        check("it listens", waveInStart(handle) == 0);
        check("both are full", until(5000, || (*all.add(1)).flags & DONE != 0) && (*all).recorded == 8000 && (*all.add(1)).recorded == 8000);
        check("it ends", waveInReset(handle) == 0 && waveInClose(handle) == 0);
        let file = CreateFileA(c"heard.raw".as_ptr().cast(), 0x4000_0000, 0, 0, 2, 0, 0);
        let mut written = 0;
        check("it is kept", WriteFile(file, room.as_ptr().cast(), 16_000, &mut written, 0) != 0 && CloseHandle(file) != 0);
    }
}

unsafe fn timers() {
    unsafe {
        let id = timeSetEvent(50, 10, ring as *const () as usize, 1, 1);
        Sleep(430);
        check("a timer rings again and again", id != 0 && (6..=9).contains(&RANG.load(SeqCst)));
        check("until it is stopped", timeKillEvent(id) == 0 && timeKillEvent(id) == 97);
        let rang = RANG.load(SeqCst);
        Sleep(150);
        check("and then no more", RANG.load(SeqCst) == rang);
        let event = CreateEventW(0, 0, 0, null());
        timeSetEvent(60, 10, event, 0, 0x10);
        check("one sets an event", WaitForSingleObject(event, 20) != 0 && WaitForSingleObject(event, 1000) == 0 && WaitForSingleObject(event, 200) != 0);
    }
}

#[unsafe(no_mangle)]
extern "system" fn mainCRTStartup() -> ! {
    // SAFETY: only this thread uses the room, and Windows' own rules are kept.
    unsafe {
        let room = &mut *(&raw mut ROOM);
        devices();
        loops(room);
        together(room);
        whole(room);
        timers();
        record(room);
        let failed = FAILED.load(SeqCst);
        let _ = writeln!(Out, "failed={failed}");
        ExitProcess(failed)
    }
}
