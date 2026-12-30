//! DirectSound (ADR-0555): buffers that the program writes into, also while
//! they are played, on one device that is WolfAudio's. `sound` plays them.
//!
//! There is no microphone here: newer programs have `wasapi`, older ones winmm.

use alloc::{rc::Rc, vec::Vec};
use core::cell::Cell;

use crate::com::{self, Class, Held, INVALID, NO_INTERFACE, OK, Table, guid, hold, query, release};
use crate::raw::{get, maybe, put, room};
use crate::sound::{self, Ring, Source};
use crate::{Unread, WORD, Word, memory};
use wolfos_winpe::sound::{Format, quieter};

const TWICE: u32 = 0x8878_000a;
const NO_CONTROL: u32 = 0x8878_001e;
const NOT_NOW: u32 = 0x8878_0032;
const NOT_YOURS: u32 = 0x8878_0046;
const BAD_FORMAT: u32 = 0x8878_0064;
const NO_DEVICE: u32 = 0x8878_0078;
const BEGUN: u32 = 0x8878_0082;
const NOT_BEGUN: u32 = 0x8878_00aa;
const NO_MEMORY: u32 = 0x8007_000e;

pub const CLASS: u128 = guid(0x47d4_d946, 0x62e8, 0x11cf, 0x93bc_4445_5354_0000);
pub const CLASS_8: u128 = guid(0x3901_cc3f, 0x84b5, 0x4fa4, 0xba35_aa81_72b8_a09b);
/// The device, and what programs call the one that is played on if nobody chose.
const DEVICE: u128 = guid(0x57a1_f0a5, 0x0d10, 0x4b0e, 0x9c00_5761_6c66_4f53);
const USUAL: [u128; 2] = [guid(0xdef0_0000, 0x9c6d, 0x47ed, 0xaaf1_4dda_8f2b_5c03), guid(0xdef0_0002, 0x9c6d, 0x47ed, 0xaaf1_4dda_8f2b_5c03)];

struct Player {
    begun: Cell<bool>,
    /// DSSCL_*: what it may do beside the others, once it said.
    level: Cell<u32>,
    /// What the program wants everything mixed to, which it is told again.
    form: Rc<Cell<Format>>,
}
impl Class for Player {
    const NAMES: &'static [u128] = &[guid(0x279a_fa83, 0x4981, 0x11ce, 0xa521_0020_af0b_e560), guid(0xc50a_7e93, 0xf395, 0x4834, 0x9ef6_7fa9_9de5_0966)];
}

/// A buffer's samples, which several can play.
struct Samples {
    at: Word,
    size: usize,
}
impl Drop for Samples {
    fn drop(&mut self) {
        memory::give(self.at);
    }
}
struct Buffer {
    flags: u32,
    /// As it was made; it may be played at another rate.
    form: Rc<Cell<Format>>,
    rate: Cell<u32>,
    volume: Cell<i32>,
    pan: Cell<i32>,
    /// None for the one that all are mixed into.
    own: Option<(Word, Rc<Samples>)>,
}
impl Class for Buffer {
    const NAMES: &'static [u128] = &[guid(0x279a_fa85, 0x4981, 0x11ce, 0xa521_0020_af0b_e560), guid(0x6825_a449, 0x7524, 0x4d82, 0x920f_50e3_6ab3_ab1e)];
}
const NOTIFY: u128 = guid(0xb021_0783, 0x89cd, 0x11d0, 0xaf08_00a0_c925_cd16);
struct Notify(Held<Buffer>);
impl Class for Notify {
    const NAMES: &'static [u128] = &[NOTIFY];
}
impl Drop for Buffer {
    fn drop(&mut self) {
        if let Some((voice, _)) = &self.own {
            sound::silence(*voice);
        }
    }
}

static PLAYER: Table<12> = Table([
    query::<Player> as *const (),
    hold::<Player> as *const (),
    release::<Player> as *const (),
    create_buffer as *const (),
    device_caps as *const (),
    duplicate as *const (),
    set_level as *const (),
    compact as *const (),
    speakers as *const (),
    set_speakers as *const (),
    begin as *const (),
    certified as *const (),
]);
static BUFFER: Table<24> = Table([
    query_buffer as *const (),
    hold::<Buffer> as *const (),
    release::<Buffer> as *const (),
    caps as *const (),
    position as *const (),
    format as *const (),
    volume as *const (),
    pan as *const (),
    rate as *const (),
    status as *const (),
    begin_buffer as *const (),
    lock as *const (),
    play as *const (),
    set_position as *const (),
    set_format as *const (),
    set_volume as *const (),
    set_pan as *const (),
    set_rate as *const (),
    stop as *const (),
    unlock as *const (),
    restore as *const (),
    effects as *const (),
    resources as *const (),
    in_path as *const (),
]);
static NOTIFIER: Table<4> = Table([query::<Notify> as *const (), hold::<Notify> as *const (), release::<Notify> as *const (), set_marks as *const ()]);

// What the library itself has.

pub extern "win64" fn create(device: *const u128, to: *mut Word, outer: Word) -> u32 {
    if to.is_null() || outer != 0 {
        return INVALID;
    }
    let player = made();
    let answer = begin(player, device);
    if answer == OK {
        put(to, player);
    } else {
        put(to, 0);
        release::<Player>(player);
    }
    answer
}
fn made() -> Word {
    let form = Format { float: false, channels: 2, rate: 22050, bytes: 1 };
    com::new(&PLAYER, Player { begun: Cell::new(false), level: Cell::new(0), form: Rc::new(Cell::new(form)) })
}
/// The same as an object of a class, which the program begins itself.
pub fn of_class(name: *const u128, to: *mut Word) -> u32 {
    com::give::<Player>(made(), name, to)
}
pub extern "win64" fn no_recorder(_device: Word, to: *mut Word, _outer: Word) -> u32 {
    maybe(to, 0);
    NO_DEVICE
}
pub extern "win64" fn no_both<const N: usize>(_: Unread<N>) -> u32 {
    NO_DEVICE
}
pub extern "win64" fn no_recorders(_call: Word, _with: Word) -> u32 {
    OK
}
fn devices(call: Word, with: Word, texts: [Word; 3]) -> u32 {
    if call == 0 {
        return INVALID;
    }
    // SAFETY: the program said that this is a function of this kind.
    let call: extern "win64" fn(*const u128, Word, Word, Word) -> u32 = unsafe { core::mem::transmute(call) };
    if sound::can_play() && call(core::ptr::null(), texts[0], texts[2], with) != 0 {
        call(&DEVICE, texts[1], texts[2], with);
    }
    OK
}
const NAMES: [&str; 3] = ["Primary Sound Driver\0", "Speakers (WolfAudio)\0", "\0"];
pub extern "win64" fn enumerate_a(call: Word, with: Word) -> u32 {
    devices(call, with, NAMES.map(|name| name.as_ptr() as Word))
}
pub extern "win64" fn enumerate_w(call: Word, with: Word) -> u32 {
    let names = NAMES.map(|name| name.encode_utf16().collect::<Vec<u16>>());
    devices(call, with, [names[0].as_ptr() as Word, names[1].as_ptr() as Word, names[2].as_ptr() as Word])
}
pub extern "win64" fn device_id(of: *const u128, to: *mut u128) -> u32 {
    if of.is_null() || to.is_null() {
        return INVALID;
    }
    let of = get(of);
    if of != DEVICE && !USUAL.contains(&of) {
        return NO_DEVICE;
    }
    put(to, DEVICE);
    OK
}

// The device.

extern "win64" fn begin(this: Word, device: *const u128) -> u32 {
    let player = com::of::<Player>(this);
    if player.begun.get() {
        return BEGUN;
    }
    let known = device.is_null() || matches!(get(device), 0 | DEVICE) || USUAL.contains(&get(device));
    if !known || !sound::can_play() {
        return NO_DEVICE;
    }
    player.begun.set(true);
    OK
}
extern "win64" fn create_buffer(this: Word, about: *const u32, to: *mut Word, outer: Word) -> u32 {
    let player = com::of::<Player>(this);
    maybe(to, 0);
    if !player.begun.get() {
        return NOT_BEGUN;
    }
    // DSBUFFERDESC, which once ended before the last member.
    let size = 16 + WORD as u32;
    if about.is_null() || to.is_null() || outer != 0 || !(get(about) == size || get(about) == size + 16) {
        return INVALID;
    }
    let [flags, bytes] = [1, 2].map(|n| get(about.wrapping_add(n)));
    let form = get(about.wrapping_add(4).cast::<*const u8>());
    // DSBCAPS_PRIMARYBUFFER
    if flags & 1 != 0 {
        if bytes != 0 || !form.is_null() {
            return INVALID;
        }
        put(to, com::new(&BUFFER, Buffer { flags, form: player.form.clone(), rate: Cell::new(0), volume: Cell::new(0), pan: Cell::new(0), own: None }));
        return OK;
    }
    // Sounds in a space and what changes them are not made here.
    if flags & (0x10 | 0x200) != 0 {
        return NO_CONTROL;
    }
    let Some(form) = sound::format(form) else { return if form.is_null() { INVALID } else { BAD_FORMAT } };
    if !(4..=0x0fff_ffff).contains(&bytes) || (bytes as usize) < form.frame() {
        return INVALID;
    }
    let size = bytes as usize - bytes as usize % form.frame();
    let at = memory::take(size, 0);
    if at == 0 {
        return NO_MEMORY;
    }
    room(at as *mut u8, size).fill(if form.bytes == 1 { 0x80 } else { 0 });
    put(to, new_buffer(flags, form, Rc::new(Samples { at, size })));
    OK
}
fn new_buffer(flags: u32, form: Format, samples: Rc<Samples>) -> Word {
    let voice = sound::voice(form, Source::Ring(Ring::new(samples.at, samples.size)));
    com::new(&BUFFER, Buffer { flags, form: Rc::new(Cell::new(form)), rate: Cell::new(form.rate), volume: Cell::new(0), pan: Cell::new(0), own: Some((voice, samples)) })
}
extern "win64" fn duplicate(_this: Word, of: Word, to: *mut Word) -> u32 {
    if of == 0 || to.is_null() {
        return INVALID;
    }
    let old = com::of::<Buffer>(of);
    let Some((_, samples)) = &old.own else { return NOT_NOW };
    let new = new_buffer(old.flags, old.form.get(), samples.clone());
    let buffer = com::of::<Buffer>(new);
    (buffer.volume.set(old.volume.get()), buffer.pan.set(old.pan.get()), buffer.rate.set(old.rate.get()));
    buffer.sounds();
    put(to, new);
    OK
}
extern "win64" fn device_caps(_this: Word, to: *mut u32) -> u32 {
    if to.is_null() || get(to) < 96 {
        return INVALID;
    }
    room(to.wrapping_add(1).cast(), 92).fill(0);
    // One or two channels of 8 or 16 bits, at every rate; one device.
    for (at, value) in [(1, 0xf1f), (2, 100), (3, 200_000), (4, 1)] {
        put(to.wrapping_add(at), value);
    }
    OK
}
extern "win64" fn set_level(this: Word, _window: Word, level: u32) -> u32 {
    if !(1..=4).contains(&level) {
        return INVALID;
    }
    com::of::<Player>(this).level.set(level);
    OK
}
extern "win64" fn compact(this: Word) -> u32 {
    if com::of::<Player>(this).level.get() < 2 { NOT_YOURS } else { OK }
}
extern "win64" fn speakers(_this: Word, to: *mut u32) -> u32 {
    if to.is_null() {
        return INVALID;
    }
    // DSSPEAKER_STEREO
    put(to, 4);
    OK
}
extern "win64" fn set_speakers(_this: Word, _how: u32) -> u32 {
    NO_CONTROL
}
extern "win64" fn certified(_this: Word, to: *mut u32) -> u32 {
    if to.is_null() {
        return INVALID;
    }
    // DS_UNCERTIFIED
    put(to, 1);
    OK
}

// Buffers.

impl Buffer {
    /// Do something with what it plays.
    fn on(&self, f: impl FnOnce(&mut sound::Out, &mut Vec<Word>) -> u32) -> u32 {
        let Some((voice, _)) = &self.own else { return NOT_NOW };
        let mut events = Vec::new();
        let answer = sound::on(*voice, |out| f(out, &mut events));
        for event in events {
            crate::sync::set_event(event);
        }
        answer
    }
    /// Volume and side as they are heard.
    fn sounds(&self) {
        let (down, pan) = (-self.volume.get(), self.pan.get());
        let rate = self.rate.get();
        self.on(|out, _| {
            out.set_volume(quieter((down + pan.max(0)) as u32), quieter((down + (-pan).max(0)) as u32));
            if out.format.rate != rate {
                out.change_rate(rate);
            }
            OK
        });
    }
    /// One number of its, if the program said that it wants to change it.
    fn control<T: Copy>(&self, flag: u32, value: &Cell<T>, to: *mut T) -> u32 {
        if to.is_null() {
            return INVALID;
        }
        if self.flags & flag == 0 {
            return NO_CONTROL;
        }
        put(to, value.get());
        OK
    }
    fn set_control<T>(&self, flag: u32, fine: bool, cell: &Cell<T>, value: T) -> u32 {
        // All of it is as loud as the person wants.
        if self.flags & flag == 0 || self.own.is_none() {
            return NO_CONTROL;
        }
        if !fine {
            return INVALID;
        }
        cell.set(value);
        self.sounds();
        OK
    }
}
const BY_RATE: u32 = 0x20;
const BY_PAN: u32 = 0x40;
const BY_VOLUME: u32 = 0x80;
const BY_PLACE: u32 = 0x100;

extern "win64" fn query_buffer(this: Word, wanted: *const u128, to: *mut Word) -> u32 {
    if !wanted.is_null() && !to.is_null() && get(wanted) == NOTIFY {
        let buffer = com::of::<Buffer>(this);
        let has = buffer.flags & BY_PLACE != 0 && buffer.own.is_some();
        put(to, if has { com::new(&NOTIFIER, Notify(Held::new(this))) } else { 0 });
        return if has { OK } else { NO_INTERFACE };
    }
    query::<Buffer>(this, wanted, to)
}
extern "win64" fn caps(this: Word, to: *mut u32) -> u32 {
    if to.is_null() || get(to) < 20 {
        return INVALID;
    }
    let buffer = com::of::<Buffer>(this);
    let size = buffer.own.as_ref().map_or(32 << 10, |(_, samples)| samples.size as u32);
    // DSBCAPS_LOCSOFTWARE
    for (at, value) in [(1, buffer.flags & !0x4_0004 | 8), (2, size), (3, 0), (4, 0)] {
        put(to.wrapping_add(at), value);
    }
    OK
}
/// Where it is played, which is what was mixed last, and up to where the program
/// should not write any more: 20 ms from there.
extern "win64" fn position(this: Word, plays: *mut u32, write: *mut u32) -> u32 {
    com::of::<Buffer>(this).on(|out, _| {
        let (ahead, frame, soon) = (out.ahead() as usize, out.format.frame(), out.format.rate as usize / 50);
        let Source::Ring(ring) = &out.source else { return INVALID };
        let at = (ring.next + ring.size - ahead * frame % ring.size) % ring.size;
        maybe(plays, at as u32);
        maybe(write, ((at + if ring.is_heard() { soon * frame } else { 0 }) % ring.size) as u32);
        OK
    })
}
/// A WAVEFORMATEX.
extern "win64" fn format(this: Word, to: *mut u8, size: u32, written: *mut u32) -> u32 {
    if to.is_null() && written.is_null() {
        return INVALID;
    }
    let form = com::of::<Buffer>(this).form.get();
    let mut all = Vec::new();
    for short in [if form.float { 3 } else { 1 }, form.channels as u16] {
        all.extend(u16::to_le_bytes(short));
    }
    for long in [form.rate, form.rate * form.frame() as u32] {
        all.extend(long.to_le_bytes());
    }
    for short in [form.frame() as u16, form.bytes as u16 * 8, 0] {
        all.extend(short.to_le_bytes());
    }
    let count = if to.is_null() { all.len() } else { all.len().min(size as usize) };
    if !to.is_null() {
        room(to, count).copy_from_slice(&all[..count]);
    }
    maybe(written, count as u32);
    OK
}
extern "win64" fn volume(this: Word, to: *mut i32) -> u32 {
    let buffer = com::of::<Buffer>(this);
    buffer.control(BY_VOLUME, &buffer.volume, to)
}
extern "win64" fn pan(this: Word, to: *mut i32) -> u32 {
    let buffer = com::of::<Buffer>(this);
    buffer.control(BY_PAN, &buffer.pan, to)
}
extern "win64" fn rate(this: Word, to: *mut u32) -> u32 {
    let buffer = com::of::<Buffer>(this);
    buffer.control(BY_RATE, &buffer.rate, to)
}
extern "win64" fn set_volume(this: Word, volume: i32) -> u32 {
    let buffer = com::of::<Buffer>(this);
    buffer.set_control(BY_VOLUME, (-10_000..=0).contains(&volume), &buffer.volume, volume)
}
extern "win64" fn set_pan(this: Word, pan: i32) -> u32 {
    let buffer = com::of::<Buffer>(this);
    buffer.set_control(BY_PAN, (-10_000..=10_000).contains(&pan), &buffer.pan, pan)
}
extern "win64" fn set_rate(this: Word, rate: u32) -> u32 {
    let buffer = com::of::<Buffer>(this);
    // 0 is the rate it was made with.
    let rate = if rate == 0 { buffer.form.get().rate } else { rate };
    buffer.set_control(BY_RATE, (100..=200_000).contains(&rate), &buffer.rate, rate)
}
extern "win64" fn status(this: Word, to: *mut u32) -> u32 {
    if to.is_null() {
        return INVALID;
    }
    let buffer = com::of::<Buffer>(this);
    put(to, 0);
    if buffer.own.is_none() {
        // The mixer goes on all the time, as far as a program can tell.
        put(to, 5);
        return OK;
    }
    buffer.on(|out, _| {
        if let Source::Ring(ring) = &out.source {
            let playing = !out.gone && !out.is_paused() && ring.is_heard();
            // DSBSTATUS_PLAYING, LOOPING
            put(to, u32::from(playing) | u32::from(playing && ring.again) << 2);
        }
        OK
    })
}
extern "win64" fn begin_buffer(_this: Word, _player: Word, _about: Word) -> u32 {
    BEGUN
}
extern "win64" fn lock(this: Word, from: u32, count: u32, first: *mut Word, first_count: *mut u32, second: *mut Word, second_count: *mut u32, flags: u32) -> u32 {
    let buffer = com::of::<Buffer>(this);
    let Some((_, samples)) = &buffer.own else { return NOT_YOURS };
    if first.is_null() || first_count.is_null() || flags & !3 != 0 {
        return INVALID;
    }
    let mut from = from as usize;
    // DSBLOCK_FROMWRITECURSOR, DSBLOCK_ENTIREBUFFER
    if flags & 1 != 0 {
        let mut at = 0;
        position(this, core::ptr::null_mut(), &mut at);
        from = at as usize;
    }
    let count = if flags & 2 != 0 { samples.size } else { count as usize };
    if from >= samples.size || count == 0 || count > samples.size {
        return INVALID;
    }
    let some = count.min(samples.size - from);
    put(first, samples.at + from as Word);
    // The rest is at the beginning again.
    let rest = if second.is_null() { 0 } else { count - some };
    put(first_count, some as u32);
    maybe(second, if rest == 0 { 0 } else { samples.at });
    maybe(second_count, rest as u32);
    OK
}
/// What was written is there already: it is the buffer itself.
extern "win64" fn unlock(this: Word, first: Word, _count: u32, _second: Word, _second_count: u32) -> u32 {
    match &com::of::<Buffer>(this).own {
        Some((_, samples)) if (samples.at..samples.at + samples.size as Word).contains(&first) => OK,
        _ => INVALID,
    }
}
extern "win64" fn play(this: Word, _reserved: u32, _priority: u32, flags: u32) -> u32 {
    let buffer = com::of::<Buffer>(this);
    let again = flags & 1 != 0;
    let Some((voice, _)) = &buffer.own else {
        // The mixer can only go on.
        return if again { OK } else { INVALID };
    };
    buffer.on(|out, _| {
        if let Source::Ring(ring) = &mut out.source {
            ring.fresh = !ring.playing;
            (ring.playing, ring.again, ring.ending) = (true, again, false);
        }
        out.gone = false;
        OK
    });
    match sound::play(*voice) {
        Ok(()) => OK,
        Err(4) => TWICE,
        Err(_) => NO_DEVICE,
    }
}
extern "win64" fn stop(this: Word) -> u32 {
    let buffer = com::of::<Buffer>(this);
    let Some((voice, _)) = &buffer.own else { return OK };
    let answer = buffer.on(|out, events| {
        // What was not heard of it yet is played when it goes on.
        let back = out.ahead() as usize * out.format.frame();
        let rate = out.format.rate;
        if let Source::Ring(ring) = &mut out.source {
            if ring.is_heard() {
                events.extend(&ring.at_end);
                ring.next = (ring.next + ring.size - back % ring.size) % ring.size;
            }
            (ring.playing, ring.ending) = (false, false);
        }
        out.begin_again(rate);
        OK
    });
    sound::pause(*voice);
    answer
}
extern "win64" fn set_position(this: Word, at: u32) -> u32 {
    com::of::<Buffer>(this).on(|out, _| {
        let (frame, rate) = (out.format.frame(), out.format.rate);
        let Source::Ring(ring) = &mut out.source else { return INVALID };
        if at as usize >= ring.size {
            return INVALID;
        }
        ring.next = at as usize - at as usize % frame;
        out.begin_again(rate);
        OK
    })
}
extern "win64" fn set_format(this: Word, form: *const u8) -> u32 {
    let buffer = com::of::<Buffer>(this);
    if buffer.own.is_some() {
        return NOT_NOW;
    }
    match sound::format(form) {
        Some(form) => {
            buffer.form.set(form);
            OK
        }
        None if form.is_null() => INVALID,
        None => BAD_FORMAT,
    }
}
extern "win64" fn restore(_this: Word) -> u32 {
    // None is ever lost.
    OK
}
extern "win64" fn effects(_this: Word, count: u32, _which: Word, _codes: Word) -> u32 {
    if count == 0 { OK } else { NO_CONTROL }
}
extern "win64" fn resources(_this: Word, _flags: u32, _count: u32, _codes: Word) -> u32 {
    NO_CONTROL
}
extern "win64" fn in_path(_this: Word, _class: Word, _number: u32, _name: Word, to: *mut Word) -> u32 {
    maybe(to, 0);
    // DSERR_OBJECTNOTFOUND
    0x8878_1161
}

/// Events for places in the buffer, and for its end.
extern "win64" fn set_marks(this: Word, count: u32, from: *const [Word; 2]) -> u32 {
    if count > 100_000 || count != 0 && from.is_null() {
        return INVALID;
    }
    com::of::<Notify>(this).0.on(|out, _| {
        // While it is played its places stay.
        let Source::Ring(ring) = &mut out.source else { return INVALID };
        if ring.is_heard() {
            return NOT_NOW;
        }
        let all: Vec<(u32, Word)> = (0..count as usize).map(|n| get(from.wrapping_add(n))).map(|[at, event]| (at as u32, event)).collect();
        // DSBPN_OFFSETSTOP
        if all.iter().any(|(at, event)| *event == 0 || *at != u32::MAX && *at as usize >= ring.size) {
            return INVALID;
        }
        ring.marks = all.iter().filter(|(at, _)| *at != u32::MAX).map(|&(at, event)| (at as usize, event)).collect();
        ring.at_end = all.iter().filter(|(at, _)| *at == u32::MAX).map(|&(_, event)| event).collect();
        OK
    })
}
