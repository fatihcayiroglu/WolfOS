//! `voice.exe`: DirectSound and WASAPI as programs use them without SDL
//! (ADR-0555). It says every check and ends with how many failed; the smoke
//! hears what it plays and reads what it recorded.
#![no_std]
#![no_main]

use core::ffi::c_void;
use core::fmt::Write;
use core::mem::transmute;
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicU32, Ordering::SeqCst};

type Handle = usize;

#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
struct Format {
    kind: u16,
    channels: u16,
    rate: u32,
    a_second: u32,
    frame: u16,
    bits: u16,
    more: u16,
}
const fn format(kind: u16, channels: u16, rate: u32, bits: u16) -> Format {
    let frame = channels * bits / 8;
    Format { kind, channels, rate, a_second: rate * frame as u32, frame, bits, more: 0 }
}
/// DSBUFFERDESC
#[repr(C)]
struct About {
    size: u32,
    flags: u32,
    bytes: u32,
    reserved: u32,
    format: *const Format,
    space: [u32; 4],
}

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn CloseHandle(handle: Handle) -> i32;
    fn CreateEventW(safety: usize, manual: i32, set: i32, name: *const u16) -> Handle;
    fn CreateFileA(name: *const u8, access: u32, share: u32, safety: usize, how: u32, flags: u32, like: usize) -> Handle;
    fn ExitProcess(status: u32) -> !;
    fn GetStdHandle(which: u32) -> Handle;
    fn GetTickCount() -> u32;
    fn Sleep(milliseconds: u32);
    fn WaitForSingleObject(handle: Handle, patience: u32) -> u32;
    fn WriteFile(file: Handle, from: *const u8, count: u32, written: *mut u32, overlapped: usize) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "ole32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "ole32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn CoCreateInstance(class: *const u128, outer: usize, context: u32, name: *const u128, to: *mut Handle) -> u32;
    fn CoInitializeEx(zero: usize, how: u32) -> u32;
    fn CoTaskMemFree(at: *mut c_void);
}
#[cfg_attr(target_arch = "x86", link(name = "dsound", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "dsound", kind = "raw-dylib"))]
unsafe extern "system" {
    fn DirectSoundCreate8(device: *const u128, to: *mut Handle, outer: usize) -> u32;
    fn DirectSoundEnumerateW(call: extern "system" fn(*const u128, *const u16, *const u16, usize) -> i32, with: usize) -> u32;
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
/// A tone's sample `n` at 48,000 of them a second.
fn tone(n: usize, hertz: usize) -> i16 {
    wave((n * hertz % 48000) as u32)
}


/// Call a function of an object by its number.
macro_rules! call {
    ($object:expr, $n:literal $(, $value:expr => $kind:ty)*) => {{
        let object: Handle = $object;
        let at = *(*(object as *const *const usize)).add($n);
        let call: unsafe extern "system" fn(Handle $(, $kind)*) -> u32 = transmute(at);
        call(object $(, $value)*)
    }};
}
const fn guid(a: u32, b: u16, c: u16, d: u64) -> u128 {
    a as u128 | (b as u128) << 32 | (c as u128) << 48 | (d.swap_bytes() as u128) << 64
}
const NOTIFY: u128 = guid(0xb0210783, 0x89cd, 0x11d0, 0xaf0800a0c925cd16);
const ENUMERATOR_CLASS: u128 = guid(0xbcde0395, 0xe52f, 0x467c, 0x8e3dc4579291692e);
const ENUMERATOR: u128 = guid(0xa95664d2, 0x9614, 0x4f35, 0xa746de8db63617e6);
const CLIENT: u128 = guid(0x1cb9ad4c, 0xdbfa, 0x4c32, 0xb178c2f568a703b2);
const CLIENT_3: u128 = guid(0x7ed4ee07, 0x8e67, 0x4cd4, 0x8c1a2b7a5987ad42);
const RENDER: u128 = guid(0xf294acfc, 0x3146, 0x4483, 0xa7bfaddca7c260e2);
const CAPTURE: u128 = guid(0xc8adbd64, 0xe71e, 0x48a0, 0xa4de185c395cd317);
const CLOCK: u128 = guid(0xcd63314f, 0x3fba, 0x4a1b, 0x812cef96358728e7);
const VOLUME: u128 = guid(0x87ce5498, 0x68d6, 0x44e5, 0x92156da47ef883d8);

fn until(milliseconds: u32, test: impl Fn() -> bool) -> bool {
    // SAFETY: no arguments that could be wrong.
    unsafe {
        let begun = GetTickCount();
        while !test() {
            if GetTickCount().wrapping_sub(begun) > milliseconds {
                return false;
            }
            Sleep(10);
        }
    }
    true
}

static DEVICES: AtomicU32 = AtomicU32::new(0);
extern "system" fn device(id: *const u128, _name: *const u16, _module: *const u16, with: usize) -> i32 {
    // The first is the usual one, which has no name of its own.
    if with == 5 && id.is_null() == (DEVICES.load(SeqCst) == 0) {
        DEVICES.fetch_add(1, SeqCst);
    }
    1
}
/// CTRLFREQUENCY, PAN, VOLUME, POSITIONNOTIFY, GLOBALFOCUS, GETCURRENTPOSITION2
const ALL: u32 = 0x181e0;
unsafe fn buffer(player: Handle, format: &Format, bytes: u32) -> Handle {
    let about = About { size: size_of::<About>() as u32, flags: ALL, bytes, reserved: 0, format, space: [0; 4] };
    let mut made = 0;
    check("a buffer", unsafe { call!(player, 3, &about => *const About, &mut made => *mut Handle, 0 => usize) } == 0 && made != 0);
    made
}
/// Write samples from a place on, which may go on at the beginning.
unsafe fn write(buffer: Handle, from: u32, count: u32, sample: impl Fn(usize) -> i16) -> bool {
    unsafe {
        let (mut one, mut some, mut two, mut rest) = (null_mut::<i16>(), 0u32, null_mut::<i16>(), 0u32);
        let locked = call!(buffer, 11, from => u32, count => u32, &mut one => *mut *mut i16, &mut some => *mut u32, &mut two => *mut *mut i16, &mut rest => *mut u32, 0 => u32);
        let first = some as usize / 2;
        for n in 0..first {
            *one.add(n) = sample(n);
        }
        for n in 0..rest as usize / 2 {
            *two.add(n) = sample(first + n);
        }
        let unlocked = call!(buffer, 19, one => *mut i16, some => u32, two => *mut i16, rest => u32);
        locked == 0 && unlocked == 0 && some + rest == count
    }
}
unsafe fn status(buffer: Handle) -> u32 {
    let mut status = 99;
    unsafe { call!(buffer, 9, &mut status => *mut u32) };
    status
}

unsafe fn direct_sound() {
    unsafe {
        check("two devices are named", DirectSoundEnumerateW(device, 5) == 0 && DEVICES.load(SeqCst) == 2);
        let mut player = 0;
        check("DirectSound begins", DirectSoundCreate8(null(), &mut player, 0) == 0 && player != 0);
        check("its level", call!(player, 6, 1 => usize, 2 => u32) == 0);
        // One that all are mixed into: what it is told is what it says.
        let about = About { size: size_of::<About>() as u32, flags: 1, bytes: 0, reserved: 0, format: null(), space: [0; 4] };
        let (mut first, form, mut got) = (0, format(1, 2, 44100, 16), format(0, 1, 0, 8));
        check("the first buffer", call!(player, 3, &about => *const About, &mut first => *mut Handle, 0 => usize) == 0 && call!(first, 14, &form => *const Format) == 0);
        check("its format", call!(first, 5, &mut got => *mut Format, 18 => u32, null_mut() => *mut u32) == 0 && got == form);
        let mut volume = 0;
        check("its volume is the person's", call!(first, 15, -100 => i32) == 0x8878001e && call!(first, 6, &mut volume => *mut i32) == 0x8878001e);
        call!(first, 2);
        let space = About { flags: 0x10, bytes: 1000, format: &form, ..about };
        check("no sounds in a space", call!(player, 3, &space => *const About, &mut first => *mut Handle, 0 => usize) == 0x8878001e && first == 0);

        // 200 ms at 6 dB less, and 20 dB less than that on the right.
        let one = buffer(player, &format(1, 1, 48000, 16), 19200);
        check("is written", write(one, 0, 19200, |n| tone(n, 500)));
        check("is quieter", call!(one, 15, -600 => i32) == 0 && call!(one, 16, -2000 => i32) == 0 && call!(one, 15, 1 => i32) == 0x80070057);
        check("does not play yet", status(one) == 0);
        check("plays", call!(one, 12, 0 => u32, 0 => u32, 0 => u32) == 0 && status(one) == 1);
        check("to its end", until(3000, || status(one) == 0));
        Sleep(400);

        // The same samples at half the rate, by a second one that shares them.
        let mut two = 0;
        check("another of the same", call!(player, 5, one => Handle, &mut two => *mut Handle) == 0);
        check("the first may go", call!(one, 2) == 0);
        check("slower", call!(two, 15, 0 => i32) == 0 && call!(two, 16, 0 => i32) == 0 && call!(two, 17, 24000 => u32) == 0);
        check("plays too", call!(two, 12, 0 => u32, 0 => u32, 0 => u32) == 0 && until(3000, || status(two) == 0));
        check("goes", call!(two, 2) == 0);
        Sleep(400);

        // Four tenths of a second round and round, half of it written anew whenever
        // the other half begins.
        const HALF: u32 = 19200;
        let ring = buffer(player, &format(1, 1, 48000, 16), 2 * HALF);
        write(ring, 0, 2 * HALF, |n| tone(n, 440));
        let events = [0; 3].map(|_| CreateEventW(0, 0, 0, null()));
        let mut notify = 0;
        check("it tells where it is", call!(ring, 0, &NOTIFY => *const u128, &mut notify => *mut Handle) == 0);
        let marks = [[0, events[0]], [HALF as usize, events[1]], [0xffff_ffff, events[2]]];
        check("at three places", call!(notify, 3, 3 => u32, marks.as_ptr() => *const [usize; 2]) == 0);
        call!(notify, 2);
        check("goes round", call!(ring, 12, 0 => u32, 0 => u32, 1 => u32) == 0 && status(ring) == 5);
        // The very first event is for the beginning itself.
        let mut fine = WaitForSingleObject(events[0], 1000) == 0;
        for part in 2..14 {
            let half = part % 2;
            // It is in the half that is not written now.
            fine &= WaitForSingleObject(events[1 - half as usize], 1000) == 0;
            fine &= write(ring, half * HALF, HALF, |n| if part < 12 { tone(part as usize * 9600 + n, 440) } else { 0 });
        }
        check("each half was asked for", fine);
        let (mut at, mut ahead) = (0, 0);
        check("where it is", call!(ring, 4, &mut at => *mut u32, &mut ahead => *mut u32) == 0 && at < 2 * HALF && ahead == (at + 1920) % (2 * HALF));
        Sleep(100);
        check("nothing stopped yet", WaitForSingleObject(events[2], 0) != 0);
        check("it stops", call!(ring, 18) == 0 && status(ring) == 0 && WaitForSingleObject(events[2], 0) == 0);
        call!(ring, 2);
        check("all is over", call!(player, 2) == 0);
        check("and its events", events.map(|event| CloseHandle(event)) == [1; 3]);
        Sleep(400);
    }
}

unsafe fn client(devices: Handle, records: u32) -> Handle {
    unsafe {
        let (mut device, mut client) = (0, 0);
        check("a device", call!(devices, 4, records => u32, 0 => u32, &mut device => *mut Handle) == 0);
        check("no newer interface", call!(device, 3, &CLIENT_3 => *const u128, 23 => u32, 0 => usize, &mut client => *mut Handle) == 0x80004002);
        check("its client", call!(device, 3, &CLIENT => *const u128, 23 => u32, 0 => usize, &mut client => *mut Handle) == 0 && client != 0);
        call!(device, 2);
        client
    }
}
const EVENTS: u32 = 0x4_0000;

unsafe fn wasapi(devices: Handle) {
    unsafe {
        let client = client(devices, 0);
        let mut service = 0;
        check("nothing before it begins", call!(client, 14, &RENDER => *const u128, &mut service => *mut Handle) == 0x88890001);
        let mut mix: *mut Format = null_mut();
        check("what all is mixed to", call!(client, 8, &mut mix => *mut *mut Format) == 0 && (*mix).rate == 48000 && (*mix).channels == 2 && (*mix).bits == 32);
        let mut closest: *mut Format = null_mut();
        check("that it takes", call!(client, 7, 0 => u32, mix => *const Format, &mut closest => *mut *mut Format) == 0 && closest.is_null());
        let other = format(1, 2, 44100, 16);
        check("another it does not", call!(client, 7, 0 => u32, &other => *const Format, &mut closest => *mut *mut Format) == 1 && *closest == *mix);
        check("not alone", call!(client, 3, 1 => u32, 0 => u32, 200_000 => i64, 200_000 => i64, mix => *const Format, null() => *const u128) == 0x8889000e);
        check("not at that rate", call!(client, 3, 0 => u32, 0 => u32, 200_000 => i64, 0 => i64, &other => *const Format, null() => *const u128) == 0x88890008);
        check("it begins", call!(client, 3, 0 => u32, EVENTS => u32, 2_000_000 => i64, 0 => i64, mix => *const Format, null() => *const u128) == 0);
        CoTaskMemFree(closest.cast());
        CoTaskMemFree(mix.cast());
        let mut frames = 0;
        check("its room", call!(client, 4, &mut frames => *mut u32) == 0 && frames == 9600);
        check("it wants an event", call!(client, 10) == 0x88890014);
        let event = CreateEventW(0, 0, 0, null());
        check("has one", call!(client, 13, event => Handle) == 0);
        let (mut volume, mut clock) = (0, 0);
        check("three services", call!(client, 14, &RENDER => *const u128, &mut service => *mut Handle) == 0
            && call!(client, 14, &VOLUME => *const u128, &mut volume => *mut Handle) == 0
            && call!(client, 14, &CLOCK => *const u128, &mut clock => *mut Handle) == 0);
        check("none that records", call!(client, 14, &CAPTURE => *const u128, &mut 0 => *mut Handle) == 0x88890003);
        check("half as loud", call!(volume, 3, 0.5 => f32, null() => *const u128) == 0 && call!(volume, 3, 1.5 => f32, null() => *const u128) == 0x80070057);
        let mut loud = 0.0;
        check("and says so", call!(volume, 4, &mut loud => *mut f32) == 0 && loud == 0.5);

        // 600 ms, each time as much as there is room for.
        const COUNT: usize = 28800;
        let mut at = 0;
        let (mut fine, mut waits) = (true, 0);
        let mut to: *mut [f32; 2] = null_mut();
        check("no more than there is room for", call!(service, 3, frames + 1 => u32, &mut to => *mut *mut [f32; 2]) == 0x88890006);
        while at < COUNT && fine {
            if at != 0 {
                fine &= WaitForSingleObject(event, 1000) == 0;
            }
            fine &= call!(client, 6, &mut waits => *mut u32) == 0 && waits <= frames;
            let some = (frames - waits).min((COUNT - at) as u32);
            if some == 0 {
                continue;
            }
            fine &= call!(service, 3, some => u32, &mut to => *mut *mut [f32; 2]) == 0;
            for n in 0..some as usize {
                *to.add(n) = [f32::from(tone(at + n, 600)) / 32768.0; 2];
            }
            fine &= call!(service, 4, some => u32, 0 => u32) == 0;
            if at == 0 {
                fine &= call!(client, 10) == 0;
            }
            at += some as usize;
        }
        check("all is handed over", fine && at == COUNT);
        let (mut by, mut heard, mut time) = (0u64, 0u64, 0u64);
        check("its clock", call!(clock, 3, &mut by => *mut u64) == 0 && by != 0);
        let begun = GetTickCount();
        while heard * 48000 / by < COUNT as u64 && GetTickCount() - begun < 3000 {
            fine &= call!(clock, 4, &mut heard => *mut u64, &mut time => *mut u64) == 0;
            Sleep(10);
        }
        check("all was heard", fine && heard * 48000 / by == COUNT as u64 && time != 0);
        check("it stops once", call!(client, 11) == 0 && call!(client, 11) == 1);
        check("and begins again", call!(client, 12) == 0 && call!(clock, 4, &mut heard => *mut u64, null_mut() => *mut u64) == 0 && heard == 0);
        for one in [service, volume, clock] {
            fine &= call!(one, 2) == 0;
        }
        check("all goes", fine && call!(client, 2) == 0 && CloseHandle(event) != 0);
        Sleep(400);
    }
}

static mut KEPT: [[i16; 2]; 4000] = [[0; 2]; 4000];
unsafe fn records(devices: Handle) {
    unsafe {
        let client = client(devices, 1);
        let form = format(1, 2, 48000, 16);
        check("it may listen", call!(client, 3, 0 => u32, 0 => u32, 5_000_000 => i64, 0 => i64, &form => *const Format, null() => *const u128) == 0);
        let mut service = 0;
        check("what it records", call!(client, 14, &CAPTURE => *const u128, &mut service => *mut Handle) == 0);
        let mut next = 9;
        check("nothing yet", call!(service, 5, &mut next => *mut u32) == 0 && next == 0 && call!(client, 10) == 0);
        let kept = &mut *(&raw mut KEPT);
        let (mut at, mut fine) = (0, true);
        let begun = GetTickCount();
        while at < kept.len() && GetTickCount() - begun < 5000 {
            let (mut from, mut count, mut flags, mut first) = (null::<[i16; 2]>(), 0u32, 0u32, 0u64);
            let answer = call!(service, 3, &mut from => *mut *const [i16; 2], &mut count => *mut u32, &mut flags => *mut u32, &mut first => *mut u64, null_mut() => *mut u64);
            // AUDCLNT_S_BUFFER_EMPTY
            if answer == 0x08890001 {
                Sleep(10);
                continue;
            }
            fine &= answer == 0 && flags == 0 && count <= 480 && first == at as u64;
            for n in 0..(count as usize).min(kept.len() - at) {
                kept[at + n] = *from.add(n);
            }
            fine &= call!(service, 4, count => u32) == 0;
            at += count as usize;
        }
        check("every part comes after the one before", fine && at >= kept.len());
        check("it ends", call!(client, 11) == 0 && call!(service, 2) == 0 && call!(client, 2) == 0);
        let file = CreateFileA(c"voice.raw".as_ptr().cast(), 0x4000_0000, 0, 0, 2, 0, 0);
        let mut written = 0;
        check("it is kept", WriteFile(file, kept.as_ptr().cast(), 16_000, &mut written, 0) != 0 && CloseHandle(file) != 0);
    }
}

#[unsafe(no_mangle)]
extern "system" fn mainCRTStartup() -> ! {
    // SAFETY: the rules of the interfaces are kept.
    unsafe {
        direct_sound();
        CoInitializeEx(0, 0);
        let mut devices = 0;
        check("a class that is not there", CoCreateInstance(&NOTIFY, 0, 23, &ENUMERATOR, &mut devices) == 0x80040154);
        check("the devices", CoCreateInstance(&ENUMERATOR_CLASS, 0, 23, &ENUMERATOR, &mut devices) == 0 && devices != 0);
        wasapi(devices);
        records(devices);
        call!(devices, 2);
        let failed = FAILED.load(SeqCst);
        let _ = writeln!(Out, "failed={failed}");
        ExitProcess(failed)
    }
}
