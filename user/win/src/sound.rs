//! `winmm.dll` (ADR-0521): sound out and in, sound files, and timers, on
//! WolfAudio. A thread of our own mixes what the program plays into one stream
//! and calls the program back; that stream waits at most 42 ms ahead. `wasapi`
//! and `dsound` play and record through the same (ADR-0555).

use alloc::{collections::VecDeque, string::String, vec, vec::Vec};

use crate::{Long, Unread, Word};
use crate::global::Global;
use crate::raw::{bytes, get, maybe, put, room};
use crate::thread::{self, FOREVER, set_error};
use crate::{files, message, sign, sync, text};
use wolfos::audio;
use wolfos_winpe::resource::Name;
use wolfos_winpe::sound::{self, Bend, Format, RATE};

// Answers of winmm.
const FINE: u32 = 0;
const BAD_DEVICE: u32 = 2;
const NOT_ENABLED: u32 = 3;
const TAKEN: u32 = 4;
const BAD_HANDLE: u32 = 5;
const NO_DRIVER: u32 = 6;
const NOT_SUPPORTED: u32 = 8;
const BAD_FLAG: u32 = 10;
const BAD_PARAMETER: u32 = 11;
const BAD_FORMAT: u32 = 32;
const STILL_PLAYING: u32 = 33;
const UNPREPARED: u32 = 34;

/// A program's WAVEHDR.
#[repr(C)]
#[derive(Clone, Copy)]
struct Header {
    data: Word,
    size: u32,
    recorded: u32,
    user: Word,
    flags: u32,
    loops: u32,
    next: Word,
    reserved: Word,
}
as_large!(Header: 32, 48);
const DONE: u32 = 1;
const PREPARED: u32 = 2;
const LOOP_BEGINS: u32 = 4;
const LOOP_ENDS: u32 = 8;
const QUEUED: u32 = 16;
/// Change a header's flags.
fn mark(header: Word, off: u32, on: u32) {
    let flags = (header as *mut u32).wrapping_byte_add(core::mem::offset_of!(Header, flags));
    put(flags, get(flags) & !off | on);
}

/// How a program wants to be told.
#[derive(Clone, Copy)]
struct Tell {
    how: u32,
    to: Word,
    with: Word,
}
/// What our thread has to tell.
#[derive(Clone, Copy)]
enum Call {
    Wave { tell: Tell, what: u32, handle: Word, header: Word },
    Timer { id: u32, flags: u32, to: Word, with: Word },
}
impl Call {
    /// Set this event of the program's, if there is one.
    fn set(event: Word) -> Self {
        Self::Wave { tell: Tell { how: if event == 0 { 0 } else { 5 }, to: event, with: 0 }, what: 0, handle: 0, header: 0 }
    }
    fn run(self) {
        match self {
            Self::Wave { tell, what, handle, header } => match tell.how {
                1 => {
                    message::post(tell.to, what, handle, header as Long);
                }
                2 => {
                    message::post_thread(tell.to as u32, what, handle, header as Long);
                }
                3 => {
                    // SAFETY: the program said that this is a function of this kind.
                    let call: extern "win64" fn(Word, u32, Word, Word, Word) = unsafe { core::mem::transmute(tell.to) };
                    call(handle, what, tell.with, header, 0);
                }
                5 => {
                    sync::set_event(tell.to);
                }
                _ => {}
            },
            Self::Timer { flags, to, .. } if flags & 0x10 != 0 => {
                sync::set_event(to);
            }
            Self::Timer { id, to, with, .. } => {
                // SAFETY: as above.
                let call: extern "win64" fn(u32, u32, Word, Word, Word) = unsafe { core::mem::transmute(to) };
                call(id, 0, with, 0, 0);
            }
        }
    }
}

/// One piece to play.
struct Piece {
    /// The program's header, or 0 for a sound of our own.
    header: Word,
    data: Word,
    size: usize,
    /// How often the pieces from here to the next that ends a loop are played.
    begins: Option<u32>,
    ends: bool,
    /// Which of the stream's frames is its last, once all is brought over.
    end: Option<u64>,
    /// Where that is in what the device gets.
    heard: Option<u64>,
}

/// Where the samples come from.
pub enum Source {
    /// The program's own buffers, one after the other.
    Pieces,
    /// What it handed over, by `Voice::hand`.
    Stream(VecDeque<u8>),
    /// A piece of memory it writes into while it is played.
    Ring(Ring),
}
pub struct Ring {
    pub at: Word,
    pub size: usize,
    /// The byte that comes next.
    pub next: usize,
    pub playing: bool,
    pub again: bool,
    /// All was taken, and the last of it is still to be heard.
    pub ending: bool,
    /// It has only begun.
    pub fresh: bool,
    /// Events that are set once the byte there was taken.
    pub marks: Vec<(usize, Word)>,
    /// Those that are set when it stops.
    pub at_end: Vec<Word>,
}

impl Ring {
    pub fn new(at: Word, size: usize) -> Self {
        Self { at, size, next: 0, playing: false, again: false, ending: false, fresh: false, marks: Vec::new(), at_end: Vec::new() }
    }
    pub fn is_heard(&self) -> bool {
        self.playing || self.ending
    }
}

/// One sound, or one program's stream of it.
pub struct Out {
    id: Word,
    pub format: Format,
    bend: Bend,
    tell: Tell,
    pieces: VecDeque<Piece>,
    /// The piece that is brought over, and how far.
    next: usize,
    at: usize,
    /// Where the loop began that it is in, and how often it is still played.
    turns: Option<(usize, u32)>,
    paused: bool,
    volume: u32,
    /// What is brought over and not mixed yet.
    ready: VecDeque<[i16; 2]>,
    /// Frames brought over, and mixed.
    made: u64,
    mixed: u64,
    /// The program's own frames taken.
    taken: u64,
    /// Where this one's last sample is in what the device gets.
    last: u64,
    /// The samples, if this is a sound of our own.
    own: Option<Vec<u8>>,
    pub source: Source,
    /// Set 100 times a second while it plays, and events that are due.
    pub beat: Word,
    /// How much was mixed when it was set last.
    beaten: u64,
    due: Vec<Word>,
    /// The device went away under it.
    pub gone: bool,
}
impl Out {
    fn new(id: Word, format: Format, tell: Tell) -> Self {
        Self {
            id,
            format,
            bend: Bend::new(format.rate, RATE),
            tell,
            pieces: VecDeque::new(),
            next: 0,
            at: 0,
            turns: None,
            paused: false,
            volume: 0xffff_ffff,
            ready: VecDeque::new(),
            made: 0,
            mixed: 0,
            taken: 0,
            last: 0,
            own: None,
            source: Source::Pieces,
            beat: 0,
            beaten: 0,
            due: Vec::new(),
            gone: false,
        }
    }
    /// Nothing comes of it now.
    fn is_quiet(&self) -> bool {
        match &self.source {
            Source::Pieces => self.pieces.is_empty(),
            Source::Stream(_) => self.paused,
            Source::Ring(ring) => self.paused || !ring.is_heard(),
        }
    }
    pub fn is_paused(&self) -> bool {
        self.paused
    }
    /// Go on at another rate.
    pub fn change_rate(&mut self, rate: u32) {
        self.format.rate = rate;
        self.bend = Bend::new(rate, RATE);
    }
    /// Frames of the program's that are brought over and not mixed yet.
    pub fn ahead(&self) -> u64 {
        (self.ready.len() as u64 * u64::from(self.format.rate)).div_ceil(RATE.into())
    }
    /// Frames that were handed over and not mixed yet.
    pub fn waiting(&self) -> u64 {
        let Source::Stream(waits) = &self.source else { return 0 };
        (waits.len() / self.format.frame()) as u64 + self.ahead()
    }
    pub fn hand(&mut self, samples: &[u8]) {
        if let Source::Stream(waits) = &mut self.source {
            waits.extend(samples);
        }
    }
    /// Forget what is ahead; from here on it is as new, or of another rate.
    pub fn begin_again(&mut self, rate: u32) {
        self.format.rate = rate;
        self.bend = Bend::new(rate, RATE);
        self.ready.clear();
        (self.made, self.mixed, self.taken, self.last) = (0, 0, 0, 0);
        if let Source::Stream(waits) = &mut self.source {
            waits.clear();
        }
    }
    pub fn set_volume(&mut self, left: u32, right: u32) {
        self.volume = left.min(0xffff) | right.min(0xffff) << 16;
    }
    /// The same as `prepare` for what is no row of pieces: no more is taken than
    /// is needed now, as the program may still change what comes after.
    fn fetch(&mut self, count: usize) {
        let frame = self.format.frame();
        let mut out = Vec::new();
        while self.ready.len() < count {
            let wanted = ((count - self.ready.len()) as u64 * u64::from(self.format.rate)).div_ceil(RATE.into()) as usize * frame;
            out.clear();
            let some = match &mut self.source {
                Source::Pieces => return,
                Source::Stream(waits) => {
                    let some = wanted.min(waits.len() - waits.len() % frame);
                    let part: Vec<u8> = waits.drain(..some).collect();
                    sound::play(&self.format, &mut self.bend, &part, &mut out);
                    some
                }
                Source::Ring(ring) if ring.playing => {
                    let some = wanted.min(ring.size - ring.next);
                    sound::play(&self.format, &mut self.bend, bytes((ring.at as *const u8).wrapping_add(ring.next), some), &mut out);
                    let taken = ring.next..ring.next + some;
                    self.due.extend(ring.marks.iter().filter(|(at, _)| taken.contains(at)).map(|(_, event)| *event));
                    ring.next += some;
                    if ring.next == ring.size {
                        ring.next = 0;
                        if !ring.again {
                            (ring.playing, ring.ending) = (false, true);
                        }
                    }
                    some
                }
                Source::Ring(_) => 0,
            };
            if some == 0 {
                return;
            }
            self.ready.extend(out.as_chunks::<4>().0.iter().map(|f| [i16::from_le_bytes([f[0], f[1]]), i16::from_le_bytes([f[2], f[3]])]));
            self.made += out.len() as u64 / 4;
            self.taken += (some / frame) as u64;
        }
    }
    /// Bring over more until `count` frames are ready, or there is no more.
    fn prepare(&mut self, count: usize) {
        let mut out = Vec::new();
        while self.ready.len() < count {
            let Some(piece) = self.pieces.get_mut(self.next) else { return };
            if self.at == 0 && let Some(times) = piece.begins && self.turns.is_none_or(|t| t.0 != self.next) {
                self.turns = Some((self.next, times));
            }
            let frame = self.format.frame();
            let whole = piece.size - piece.size % frame;
            let some = (whole - self.at).min(1024 * frame);
            out.clear();
            sound::play(&self.format, &mut self.bend, bytes((piece.data as *const u8).wrapping_add(self.at), some), &mut out);
            self.ready.extend(out.as_chunks::<4>().0.iter().map(|f| [i16::from_le_bytes([f[0], f[1]]), i16::from_le_bytes([f[2], f[3]])]));
            self.made += out.len() as u64 / 4;
            self.taken += (some / frame) as u64;
            self.at += some;
            if self.at < whole {
                continue;
            }
            self.at = 0;
            match self.turns {
                Some((begin, times)) if piece.ends && times > 1 => {
                    let forever = times == u32::MAX;
                    // Nothing but empty pieces would be played for ever.
                    if self.pieces.range(begin..=self.next).any(|p| p.size >= frame) {
                        self.turns = Some((begin, if forever { times } else { times - 1 }));
                        self.next = begin;
                        continue;
                    }
                }
                _ => {}
            }
            if self.pieces[self.next].ends {
                self.turns = None;
            }
            let first = self.turns.map_or(self.next, |t| t.0);
            // What a loop may still need is kept until it is over.
            if self.turns.is_none() {
                for piece in self.pieces.range_mut(..=first).filter(|p| p.end.is_none()) {
                    piece.end = Some(self.made);
                }
            }
            self.next += 1;
        }
    }
    /// Mix up to so many frames in; how many there were.
    fn mix(&mut self, into: &mut [[i32; 2]], written: u64) -> usize {
        if self.paused {
            return 0;
        }
        match self.source {
            Source::Pieces => self.prepare(into.len()),
            _ => self.fetch(into.len()),
        }
        let count = self.ready.len().min(into.len());
        let volume = [self.volume & 0xffff, self.volume >> 16].map(i64::from);
        for (to, from) in into.iter_mut().zip(self.ready.drain(..count)) {
            for side in 0..2 {
                to[side] += (i64::from(from[side]) * volume[side] / 0xffff) as i32;
            }
        }
        self.mixed += count as u64;
        if count != 0 {
            self.last = written + count as u64 * 4;
        }
        for piece in &mut self.pieces {
            if piece.heard.is_none() && piece.end.is_some_and(|end| end <= self.mixed) {
                piece.heard = Some(self.last);
            }
        }
        count
    }
    /// Pieces that are over once so much has been played.
    fn finished(&mut self, played: u64, calls: &mut VecDeque<Call>) {
        while self.pieces.front().is_some_and(|p| p.heard.is_some_and(|at| at <= played)) {
            self.pieces.pop_front().inspect(|p| self.over(p.header, calls));
            self.next -= 1;
        }
    }
    fn over(&self, header: Word, calls: &mut VecDeque<Call>) {
        if header != 0 {
            mark(header, QUEUED, DONE);
            // WOM_DONE
            calls.push_back(Call::Wave { tell: self.tell, what: 0x3bd, handle: self.id, header });
        }
    }
    /// Forget all that waits.
    fn reset(&mut self, calls: &mut VecDeque<Call>) {
        while let Some(piece) = self.pieces.pop_front() {
            self.over(piece.header, calls);
        }
        let old = core::mem::replace(self, Self::new(self.id, self.format, self.tell));
        (self.volume, self.last) = (old.volume, 0);
    }
    /// Frames of the program's that were heard.
    fn position(&self, played: u64) -> u64 {
        let ahead = self.last.saturating_sub(played) / 4 + self.ready.len() as u64;
        if ahead == 0 { self.taken } else { self.taken.saturating_sub((ahead * u64::from(self.format.rate)).div_ceil(RATE.into())) }
    }
}

/// What a program takes of the microphone when it likes to.
#[derive(Default)]
pub struct Kept {
    pub samples: VecDeque<u8>,
    /// Bytes there is room for.
    pub most: usize,
    /// Set when there is something new.
    pub event: Word,
    /// Something had no room.
    pub lost: bool,
    /// The microphone went away.
    pub gone: bool,
}
pub struct In {
    id: Word,
    format: Format,
    bend: Bend,
    tell: Tell,
    /// The program's headers, and how full the first one is.
    empty: VecDeque<Word>,
    filled: usize,
    running: bool,
    given: u64,
    pub kept: Option<Kept>,
}
impl In {
    fn new(id: Word, format: Format, tell: Tell) -> Self {
        let bend = Bend::new(RATE, format.rate);
        Self { id, format, bend, tell, empty: VecDeque::new(), filled: 0, running: false, given: 0, kept: None }
    }
    fn full(&mut self, calls: &mut VecDeque<Call>) {
        if let Some(header) = self.empty.pop_front() {
            put((header as *mut u32).wrapping_byte_add(core::mem::offset_of!(Header, recorded)), self.filled as u32);
            mark(header, QUEUED, DONE);
            self.filled = 0;
            // WIM_DATA
            calls.push_back(Call::Wave { tell: self.tell, what: 0x3c0, handle: self.id, header });
        }
    }
    /// What comes while no buffer is there is lost, as on Windows.
    fn take(&mut self, pcm: &[u8], calls: &mut VecDeque<Call>) {
        let mut out = Vec::new();
        sound::record(&self.format, &mut self.bend, pcm, &mut out);
        let frame = self.format.frame();
        if let Some(kept) = &mut self.kept {
            let some = out.len().min(kept.most.saturating_sub(kept.samples.len()));
            kept.samples.extend(&out[..some]);
            kept.lost |= some < out.len();
            self.given += (out.len() / frame) as u64;
            calls.push_back(Call::set(kept.event));
            return;
        }
        let mut left = &out[..];
        while !left.is_empty() && let Some(&header) = self.empty.front() {
            let to: Header = get(header as *const Header);
            let size = to.size as usize - to.size as usize % frame;
            let some = left.len().min(size - self.filled);
            room((to.data as *mut u8).wrapping_add(self.filled), some).copy_from_slice(&left[..some]);
            left = &left[some..];
            self.filled += some;
            self.given += (some / frame) as u64;
            if self.filled == size {
                self.full(calls);
            }
        }
    }
}

struct Timer {
    id: u32,
    at: u64,
    every: u64,
    flags: u32,
    to: Word,
    with: Word,
}

struct State {
    outs: Vec<Out>,
    ins: Vec<In>,
    timers: Vec<Timer>,
    calls: VecDeque<Call>,
    /// The timer that is called now.
    calling: Option<u32>,
    last: u32,
    /// WolfAudio's stream, and the bytes it was given.
    device: Option<u64>,
    written: u64,
    /// Bytes that were heard, at this tick.
    heard: (u64, u64),
    /// The tick at which programs were last told that time goes by.
    beaten: u64,
    /// Mixed, but WolfAudio had no room.
    rest: Vec<u8>,
    microphone: Option<u64>,
    /// What `PlaySound` plays.
    playing: Option<Word>,
    thread: bool,
    /// There is something new to do.
    new: bool,
}
static STATE: Global<State> = Global::new(State {
    outs: Vec::new(),
    ins: Vec::new(),
    timers: Vec::new(),
    calls: VecDeque::new(),
    calling: None,
    last: 0,
    device: None,
    written: 0,
    heard: (0, 0),
    beaten: 0,
    rest: Vec::new(),
    microphone: None,
    playing: None,
    thread: false,
    new: false,
});

/// Bytes that wait ahead: 42 ms, which is what WolfAudio takes.
const AHEAD: u64 = 8 * 1024;
const BLOCK: usize = 256;
/// Bytes that sound in 10 ms.
const A_TICK: u64 = 1920;

fn told(why: u64) -> u32 {
    match why {
        13 => NOT_ENABLED,
        16 => TAKEN,
        _ => NO_DRIVER,
    }
}

impl State {
    fn id(&mut self) -> u32 {
        self.last += 1;
        self.last
    }
    fn open(&mut self) -> Result<(), u32> {
        if self.device.is_none() {
            self.device = Some(audio::open(false).map_err(told)?);
            self.written = 0;
            self.heard = (0, wolfos::ticks());
            self.rest.clear();
        }
        Ok(())
    }
    /// How much of what was written the device has, and how much of it was
    /// heard: a device takes up to 200 ms ahead, and WolfOS does not know how
    /// much, so no more was heard than there was time for.
    fn played(&mut self) -> (u64, u64) {
        let waits = self.device.and_then(|d| audio::queued(d).ok()).unwrap_or(0);
        let given = self.written.saturating_sub(waits + self.rest.len() as u64);
        let now = wolfos::ticks();
        self.heard.0 = given.min(self.heard.0 + (now - self.heard.1) * A_TICK);
        self.heard.1 = now;
        (given, self.heard.0)
    }
    /// The device is gone: what waits for it is given back.
    fn lost(&mut self) {
        if let Some(device) = self.device.take() {
            let _ = audio::close(device);
        }
        self.outs.retain(|o| o.own.is_none());
        for out in &mut self.outs {
            if matches!(out.source, Source::Pieces) {
                out.reset(&mut self.calls);
            } else {
                (out.gone, out.paused) = (true, true);
                self.calls.push_back(Call::set(out.beat));
            }
        }
    }
    /// Give the device what is mixed; is there room for more?
    fn give(&mut self, device: u64) -> Result<bool, u64> {
        while !self.rest.is_empty() {
            match audio::write(device, &self.rest[..self.rest.len().min(1024)]) {
                Ok(count) => {
                    self.rest.drain(..count);
                }
                Err(11) => return Ok(false),
                Err(why) => return Err(why),
            }
        }
        Ok(true)
    }
    fn play(&mut self) {
        let Some(device) = self.device else { return };
        let Ok(mut waits) = audio::queued(device) else { return self.lost() };
        // Where a ring is played has to go on as time does, not leap by all that
        // is brought ahead: if nothing sounds yet, that much silence is before it.
        let mut begins = false;
        for out in self.outs.iter_mut().filter(|o| !o.paused) {
            if let Source::Ring(ring) = &mut out.source {
                begins |= core::mem::take(&mut ring.fresh);
            }
        }
        if begins && waits == 0 && self.rest.is_empty() {
            self.rest = vec![0; AHEAD as usize - 4 * BLOCK];
            self.written += self.rest.len() as u64;
            waits += self.rest.len() as u64;
        }
        loop {
            match self.give(device) {
                Err(_) => return self.lost(),
                Ok(true) if waits + 4 * BLOCK as u64 <= AHEAD => {}
                Ok(_) => break,
            }
            let mut mix = [[0i32; 2]; BLOCK];
            let written = self.written;
            let count = self.outs.iter_mut().map(|o| o.mix(&mut mix, written)).max().unwrap_or(0);
            if count == 0 {
                break;
            }
            let pcm: Vec<u8> = mix[..count].iter().flatten().flat_map(|v| (*v).clamp(-32768, 32767).to_le_bytes().into_iter().take(2)).collect();
            self.written += pcm.len() as u64;
            waits += pcm.len() as u64;
            self.rest = pcm;
        }
        let (given, heard) = self.played();
        let now = wolfos::ticks();
        let beats = core::mem::replace(&mut self.beaten, now) != now;
        for out in &mut self.outs {
            self.calls.extend(out.due.drain(..).map(Call::set));
            // Who hands over a little each time is asked again at once until as
            // much waits ahead as may.
            if !out.paused && (beats || out.beaten != out.mixed && out.waiting() == 0) {
                out.beaten = out.mixed;
                self.calls.push_back(Call::set(out.beat));
            }
            if let Source::Ring(ring) = &mut out.source && ring.ending && out.ready.is_empty() && heard >= out.last {
                ring.ending = false;
                self.calls.extend(ring.at_end.iter().map(|&event| Call::set(event)));
            }
            // A program gets its buffer back while there is still time to fill
            // it again.
            out.finished(if out.own.is_none() { given } else { heard }, &mut self.calls);
        }
        self.outs.retain(|o| o.own.is_none() || !o.pieces.is_empty());
        let idle = self.outs.iter().all(|o| !matches!(o.source, Source::Pieces) && o.is_quiet());
        if idle && self.rest.is_empty() && heard >= self.written && audio::queued(device).is_ok_and(|waits| waits == 0) {
            self.close(device);
        }
    }
    fn record(&mut self) {
        let Some(microphone) = self.microphone else { return };
        let mut pcm = [0; 1024];
        loop {
            match audio::read(microphone, &mut pcm) {
                Ok(0) | Err(11) => return,
                Ok(count) => {
                    for one in self.ins.iter_mut().filter(|i| i.running) {
                        one.take(&pcm[..count], &mut self.calls);
                    }
                }
                Err(_) => {
                    // The person took it away, or it is gone.
                    let _ = audio::close(microphone);
                    self.microphone = None;
                    for one in &mut self.ins {
                        one.running = false;
                        if let Some(kept) = &mut one.kept {
                            kept.gone = true;
                            self.calls.push_back(Call::set(kept.event));
                        }
                        while !one.empty.is_empty() {
                            one.full(&mut self.calls);
                        }
                    }
                    return;
                }
            }
        }
    }
    fn time(&mut self) {
        let now = wolfos::ticks();
        while let Some(timer) = self.timers.iter_mut().filter(|t| t.at <= now).min_by_key(|t| t.at) {
            self.calls.push_back(Call::Timer { id: timer.id, flags: timer.flags, to: timer.to, with: timer.with });
            if timer.every == 0 {
                timer.at = FOREVER;
                let id = timer.id;
                self.timers.retain(|t| t.id != id);
            } else {
                timer.at += timer.every;
            }
        }
    }
    /// The tick there is something to do again.
    fn next(&self) -> u64 {
        if self.device.is_some() || self.microphone.is_some() {
            return wolfos::ticks() + 1;
        }
        self.timers.iter().map(|t| t.at).min().unwrap_or(FOREVER)
    }
    fn out(&mut self, id: Word) -> Option<&mut Out> {
        self.outs.iter_mut().find(|o| o.id == id && o.own.is_none())
    }
    fn input(&mut self, id: Word) -> Option<&mut In> {
        self.ins.iter_mut().find(|i| i.id == id)
    }
    /// If nothing else sounds, what waits ahead is not heard any more.
    fn hush(&mut self) {
        if let Some(device) = self.device && self.outs.iter().all(Out::is_quiet) {
            self.close(device);
        }
    }
    fn close(&mut self, device: u64) {
        let _ = audio::close(device);
        self.device = None;
        for out in &mut self.outs {
            out.last = 0;
        }
    }
}

extern "win64" fn work(_nothing: Word) -> u32 {
    loop {
        {
            let mut state = STATE.get();
            state.new = false;
            state.play();
            state.record();
            state.time();
        }
        loop {
            let call = {
                let mut state = STATE.get();
                let call = state.calls.pop_front();
                state.calling = match call {
                    Some(Call::Timer { id, .. }) => Some(id),
                    _ => None,
                };
                call
            };
            // Whoever waits for a sound or for a timer to be over asks again.
            thread::changed();
            match call {
                Some(call) => call.run(),
                None => break,
            }
        }
        let until = STATE.get().next();
        thread::wait(until, || STATE.get().new.then_some(()));
    }
}
/// There is something to do for our thread.
fn wake() -> bool {
    if !core::mem::replace(&mut STATE.get().thread, true) {
        let Some(new) = thread::create(128 << 10, work as *const () as Word, 0) else {
            STATE.get().thread = false;
            return false;
        };
        thread::serves(new);
    }
    STATE.get().new = true;
    thread::changed();
    true
}

/// A WAVEFORMATEX, which plain samples may have without its last member.
pub fn format(at: *const u8) -> Option<Format> {
    if at.is_null() {
        return None;
    }
    let size = if get(at.cast::<u16>()) == 0xfffe { 40 } else { 16 };
    Format::read(bytes(at, size))
}

// For the other ways to play and record that Windows has: `wasapi`, `dsound`.

/// A new sound, which is quiet until `play`.
pub fn voice(format: Format, source: Source) -> Word {
    let mut state = STATE.get();
    let id = 0x5700_0000 | Word::from(state.id());
    let mut out = Out::new(id, format, Tell { how: 0, to: 0, with: 0 });
    (out.source, out.paused) = (source, true);
    state.outs.push(out);
    id
}
/// Do something with one of those, which is there until `silence`.
pub fn on<R>(voice: Word, f: impl FnOnce(&mut Out) -> R) -> R {
    let mut state = STATE.get();
    f(state.out(voice).expect("a voice of ours"))
}
/// Let it be heard, or say why it can not be (as winmm does).
pub fn play(voice: Word) -> Result<(), u32> {
    {
        let mut state = STATE.get();
        state.open()?;
        state.out(voice).expect("a voice of ours").paused = false;
    }
    wake().then_some(()).ok_or(7)
}
/// There is something new for it to play.
pub fn more() {
    wake();
}
/// Be quiet at once, as far as nothing else sounds.
pub fn pause(voice: Word) {
    let mut state = STATE.get();
    if let Some(out) = state.out(voice) {
        out.paused = true;
    }
    state.hush();
}
/// How many of its frames were heard.
pub fn heard(voice: Word) -> u64 {
    let mut state = STATE.get();
    let (_, heard) = state.played();
    state.out(voice).map_or(0, |out| out.position(heard))
}
pub fn silence(voice: Word) {
    let mut state = STATE.get();
    state.outs.retain(|o| o.id != voice);
    state.hush();
}

/// Ask the person for the microphone, unless they said yes before.
pub fn may_listen() -> bool {
    if admitted(audio::MIC_ALLOWED) {
        return true;
    }
    wolfos::println!("{} wants the microphone: answer the question, or type mic allow {}", crate::load::program_name(), wolfos::pid());
    thread::answer(wolfos::ask::MICROPHONE, 60_000)
}
pub fn ear(format: Format, most: usize) -> Word {
    let mut state = STATE.get();
    let id = 0x5700_0000 | Word::from(state.id());
    let mut one = In::new(id, format, Tell { how: 0, to: 0, with: 0 });
    one.kept = Some(Kept { most, ..Kept::default() });
    state.ins.push(one);
    id
}
/// Do something with what one of those kept, and how many frames came by.
pub fn on_ear<R>(ear: Word, f: impl FnOnce(&mut Kept, u64) -> R) -> R {
    let mut state = STATE.get();
    let one = state.input(ear).expect("an ear of ours");
    let given = one.given;
    f(one.kept.as_mut().expect("it keeps"), given)
}
pub fn listen(ear: Word) -> Result<(), u32> {
    match in_start(ear) {
        FINE => Ok(()),
        why => Err(why),
    }
}
pub fn listen_no_more(ear: Word, forget: bool) {
    in_end(ear, forget);
    if forget {
        on_ear(ear, |kept, _| (kept.samples.clear(), kept.lost = false));
    }
}
pub fn deafen(ear: Word) {
    let mut state = STATE.get();
    state.ins.retain(|i| i.id != ear);
    state.deaf();
}
pub fn can_play() -> bool {
    admitted(audio::OUTPUT)
}
pub fn can_listen() -> bool {
    admitted(audio::INPUT)
}

fn admitted(bit: u64) -> bool {
    audio::status().is_ok_and(|s| s & bit != 0)
}
/// The one device, by its number or as any (WAVE_MAPPER).
fn is_device(id: Word) -> bool {
    matches!(id as u32, 0 | u32::MAX)
}
fn tell_of(to: Word, with: Word, flags: u32) -> Option<Tell> {
    let how = flags >> 16 & 7;
    (flags & !0x7_000f == 0 && matches!(how, 0..=3 | 5)).then_some(Tell { how, to, with })
}

// Out.

pub extern "win64" fn out_count() -> u32 {
    admitted(audio::OUTPUT).into()
}
pub extern "win64" fn out_open(to: *mut Word, device: u32, how: *const u8, call: Word, with: Word, flags: u32) -> u32 {
    let Some(tell) = tell_of(call, with, flags) else { return BAD_FLAG };
    if !is_device(device.into()) || !admitted(audio::OUTPUT) {
        return BAD_DEVICE;
    }
    let Some(format) = format(how) else { return BAD_FORMAT };
    // WAVE_FORMAT_QUERY
    if flags & 1 != 0 {
        return FINE;
    }
    if to.is_null() {
        return BAD_PARAMETER;
    }
    let handle = {
        let mut state = STATE.get();
        if let Err(why) = state.open() {
            return why;
        }
        let handle = 0x5700_0000 | Word::from(state.id());
        state.outs.push(Out::new(handle, format, tell));
        handle
    };
    if !wake() {
        STATE.get().outs.retain(|o| o.id != handle);
        return 7;
    }
    put(to, handle);
    // WOM_OPEN
    Call::Wave { tell, what: 0x3bb, handle, header: 0 }.run();
    FINE
}
pub extern "win64" fn out_close(handle: Word) -> u32 {
    let tell = {
        let mut state = STATE.get();
        match state.out(handle) {
            None => return BAD_HANDLE,
            Some(out) if !out.pieces.is_empty() => return STILL_PLAYING,
            Some(out) => {
                let tell = out.tell;
                state.outs.retain(|o| o.id != handle);
                tell
            }
        }
    };
    wake();
    // WOM_CLOSE
    Call::Wave { tell, what: 0x3bc, handle, header: 0 }.run();
    FINE
}
/// What is said of a header whether it is for playing or recording.
fn header_of(header: Word, size: u32) -> Result<Header, u32> {
    if header == 0 || (size as usize) < size_of::<Header>() { Err(BAD_PARAMETER) } else { Ok(get(header as *const Header)) }
}
fn prepare(known: bool, header: Word, size: u32) -> u32 {
    if !known {
        return BAD_HANDLE;
    }
    match header_of(header, size) {
        Err(why) => why,
        Ok(_) => {
            mark(header, DONE | QUEUED, PREPARED);
            FINE
        }
    }
}
fn unprepare(known: bool, header: Word, size: u32) -> u32 {
    if !known {
        return BAD_HANDLE;
    }
    match header_of(header, size) {
        Err(why) => why,
        Ok(h) if h.flags & QUEUED != 0 => STILL_PLAYING,
        Ok(_) => {
            mark(header, PREPARED, 0);
            FINE
        }
    }
}
pub extern "win64" fn out_prepare(handle: Word, header: Word, size: u32) -> u32 {
    let known = STATE.get().out(handle).is_some();
    prepare(known, header, size)
}
pub extern "win64" fn out_unprepare(handle: Word, header: Word, size: u32) -> u32 {
    let known = STATE.get().out(handle).is_some();
    unprepare(known, header, size)
}
pub extern "win64" fn out_write(handle: Word, header: Word, size: u32) -> u32 {
    {
        let mut state = STATE.get();
        if state.out(handle).is_none() {
            return BAD_HANDLE;
        }
        let h = match header_of(header, size) {
            Err(why) => return why,
            Ok(h) if h.flags & PREPARED == 0 => return UNPREPARED,
            Ok(h) if h.flags & QUEUED != 0 => return STILL_PLAYING,
            Ok(h) => h,
        };
        if let Err(why) = state.open() {
            return why;
        }
        mark(header, DONE, QUEUED);
        let begins = (h.flags & LOOP_BEGINS != 0).then_some(h.loops.max(1));
        let piece = Piece { header, data: h.data, size: h.size as usize, begins, ends: h.flags & LOOP_ENDS != 0, end: None, heard: None };
        state.out(handle).unwrap().pieces.push_back(piece);
    }
    wake();
    FINE
}
/// Do something with one that is open.
fn on_out(handle: Word, f: impl FnOnce(&mut Out)) -> u32 {
    match STATE.get().out(handle) {
        Some(out) => f(out),
        None => return BAD_HANDLE,
    }
    wake();
    FINE
}
pub extern "win64" fn out_pause(handle: Word) -> u32 {
    on_out(handle, |o| o.paused = true)
}
pub extern "win64" fn out_restart(handle: Word) -> u32 {
    on_out(handle, |o| o.paused = false)
}
pub extern "win64" fn out_break_loop(handle: Word) -> u32 {
    on_out(handle, |o| {
        if let Some((_, times)) = &mut o.turns {
            *times = 1;
        }
    })
}
pub extern "win64" fn out_reset(handle: Word) -> u32 {
    {
        let mut guard = STATE.get();
        let state = &mut *guard;
        let Some(out) = state.outs.iter_mut().find(|o| o.id == handle) else { return BAD_HANDLE };
        out.reset(&mut state.calls);
        state.hush();
    }
    // The program may free its headers once this is over: they are told first.
    wake();
    thread::wait(thread::after(1000), || {
        let state = STATE.get();
        let left = state.calls.iter().any(|c| matches!(c, Call::Wave { handle: h, .. } if *h == handle));
        (!left).then_some(())
    });
    FINE
}
pub extern "win64" fn out_volume(handle: Word, to: *mut u32) -> u32 {
    if to.is_null() {
        return BAD_PARAMETER;
    }
    let volume = match STATE.get().out(handle) {
        Some(out) => out.volume,
        // The program's own, which the person sets.
        None if is_device(handle) => match audio::volume() {
            Ok(volume) if volume & audio::MUTED != 0 => 0,
            Ok(volume) => ((volume & audio::VOLUME_MASK) * 0xffff / 100) as u32 * 0x1_0001,
            Err(_) => return NO_DRIVER,
        },
        None => return BAD_HANDLE,
    };
    put(to, volume);
    FINE
}
pub extern "win64" fn out_set_volume(handle: Word, volume: u32) -> u32 {
    // That of the device is the person's.
    if is_device(handle) {
        return NOT_SUPPORTED;
    }
    on_out(handle, |o| o.volume = volume)
}
/// An MMTIME: in samples or bytes if the program wants that, else in
/// milliseconds.
fn give_time(to: *mut u32, size: u32, frames: u64, format: &Format) -> u32 {
    if to.is_null() || size < 12 {
        return BAD_PARAMETER;
    }
    let value = match get(to) {
        2 => frames,
        4 => frames * format.frame() as u64,
        _ => {
            put(to, 1);
            frames * 1000 / u64::from(format.rate)
        }
    };
    put(to.wrapping_add(1), value as u32);
    FINE
}
pub extern "win64" fn out_position(handle: Word, to: *mut u32, size: u32) -> u32 {
    let mut state = STATE.get();
    let (_, heard) = state.played();
    let Some(out) = state.out(handle) else { return BAD_HANDLE };
    give_time(to, size, out.position(heard), &out.format)
}
/// WAVEOUTCAPS or WAVEINCAPS.
fn give_caps<const WIDE: bool>(to: *mut u8, size: u32, out: bool) -> u32 {
    let name = "WolfAudio";
    let mut all = vec![0, 0, 0, 0, 0, 1, 0, 0];
    if WIDE {
        all.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
    } else {
        all.extend(name.bytes());
    }
    all.resize(if WIDE { 72 } else { 40 }, 0);
    // Every usual format, on two channels.
    all.extend(0xf_ffffu32.to_le_bytes());
    all.extend(2u32.to_le_bytes());
    if out {
        // WAVECAPS_VOLUME and LRVOLUME
        all.extend(0xcu32.to_le_bytes());
    }
    if to.is_null() {
        return BAD_PARAMETER;
    }
    let count = all.len().min(size as usize);
    room(to, count).copy_from_slice(&all[..count]);
    FINE
}
pub extern "win64" fn out_caps_w(device: Word, to: *mut u8, size: u32) -> u32 {
    if is_device(device) && admitted(audio::OUTPUT) { give_caps::<true>(to, size, true) } else { BAD_DEVICE }
}
pub extern "win64" fn out_caps_a(device: Word, to: *mut u8, size: u32) -> u32 {
    if is_device(device) && admitted(audio::OUTPUT) { give_caps::<false>(to, size, true) } else { BAD_DEVICE }
}
pub extern "win64" fn out_id(handle: Word, to: *mut u32) -> u32 {
    if STATE.get().out(handle).is_none() {
        return BAD_HANDLE;
    }
    maybe(to, 0);
    FINE
}
/// Messages to a driver, of which there is none.
pub extern "win64" fn wave_message(_handle: Word, _what: u32, _a: Word, _b: Word) -> u32 {
    NOT_SUPPORTED
}
fn error_text(code: u32) -> Option<&'static str> {
    Some(match code {
        FINE => "The specified command was carried out.",
        1 => "Undefined external error.",
        BAD_DEVICE => "A device ID has been used that is out of range for your system.",
        NOT_ENABLED => "The driver was not enabled.",
        TAKEN => "The specified device is already in use.",
        BAD_HANDLE => "The specified device handle is invalid.",
        NO_DRIVER => "There is no driver installed on your system.",
        7 => "Not enough memory is available for this task.",
        NOT_SUPPORTED => "This function is not supported.",
        BAD_FLAG => "An invalid flag was passed to a system function.",
        BAD_PARAMETER => "An invalid parameter was passed to a system function.",
        BAD_FORMAT => "The specified format is not supported or cannot be translated.",
        STILL_PLAYING => "Cannot perform this operation while media data is still playing.",
        UNPREPARED => "The wave header was not prepared.",
        _ => return None,
    })
}
pub extern "win64" fn error_text_w(code: u32, to: *mut u16, size: u32) -> u32 {
    let Some(text) = error_text(code) else { return 9 };
    text::give_wide(text, to, size as usize);
    FINE
}
pub extern "win64" fn error_text_a(code: u32, to: *mut u8, size: u32) -> u32 {
    let Some(text) = error_text(code) else { return 9 };
    text::give_narrow(text, to, size as usize);
    FINE
}

// In.

pub extern "win64" fn in_count() -> u32 {
    admitted(audio::INPUT).into()
}
pub extern "win64" fn in_open(to: *mut Word, device: u32, how: *const u8, call: Word, with: Word, flags: u32) -> u32 {
    let Some(tell) = tell_of(call, with, flags) else { return BAD_FLAG };
    if !is_device(device.into()) || !admitted(audio::INPUT) {
        return BAD_DEVICE;
    }
    let Some(format) = format(how) else { return BAD_FORMAT };
    if flags & 1 != 0 {
        return FINE;
    }
    if to.is_null() {
        return BAD_PARAMETER;
    }
    if !may_listen() {
        return NOT_ENABLED;
    }
    let handle = {
        let mut state = STATE.get();
        let handle = 0x5700_0000 | Word::from(state.id());
        state.ins.push(In::new(handle, format, tell));
        handle
    };
    put(to, handle);
    // WIM_OPEN
    Call::Wave { tell, what: 0x3be, handle, header: 0 }.run();
    FINE
}
pub extern "win64" fn in_close(handle: Word) -> u32 {
    let tell = {
        let mut state = STATE.get();
        match state.input(handle) {
            None => return BAD_HANDLE,
            Some(one) if !one.empty.is_empty() => return STILL_PLAYING,
            Some(one) => {
                let tell = one.tell;
                state.ins.retain(|i| i.id != handle);
                state.deaf();
                tell
            }
        }
    };
    // WIM_CLOSE
    Call::Wave { tell, what: 0x3bf, handle, header: 0 }.run();
    FINE
}
impl State {
    /// The microphone is open only while somebody listens.
    fn deaf(&mut self) {
        if !self.ins.iter().any(|i| i.running) && let Some(microphone) = self.microphone.take() {
            let _ = audio::close(microphone);
        }
    }
}
pub extern "win64" fn in_prepare(handle: Word, header: Word, size: u32) -> u32 {
    let known = STATE.get().input(handle).is_some();
    prepare(known, header, size)
}
pub extern "win64" fn in_unprepare(handle: Word, header: Word, size: u32) -> u32 {
    let known = STATE.get().input(handle).is_some();
    unprepare(known, header, size)
}
pub extern "win64" fn in_add(handle: Word, header: Word, size: u32) -> u32 {
    let mut state = STATE.get();
    let Some(one) = state.input(handle) else { return BAD_HANDLE };
    match header_of(header, size) {
        Err(why) => return why,
        Ok(h) if h.flags & PREPARED == 0 => return UNPREPARED,
        Ok(h) if h.flags & QUEUED != 0 => return STILL_PLAYING,
        // Never full.
        Ok(h) if (h.size as usize) < one.format.frame() => return BAD_PARAMETER,
        Ok(_) => mark(header, DONE, QUEUED),
    }
    put((header as *mut u32).wrapping_byte_add(core::mem::offset_of!(Header, recorded)), 0);
    one.empty.push_back(header);
    FINE
}
pub extern "win64" fn in_start(handle: Word) -> u32 {
    {
        let mut state = STATE.get();
        if state.input(handle).is_none() {
            return BAD_HANDLE;
        }
        if state.microphone.is_none() {
            match audio::open(true) {
                Ok(microphone) => state.microphone = Some(microphone),
                Err(why) => return told(why),
            }
        }
        state.input(handle).unwrap().running = true;
    }
    if wake() { FINE } else { 7 }
}
/// Stop: the buffer that is being filled is given back, or with `all` every one.
fn in_end(handle: Word, all: bool) -> u32 {
    {
        let mut guard = STATE.get();
        let state = &mut *guard;
        let Some(one) = state.ins.iter_mut().find(|i| i.id == handle) else { return BAD_HANDLE };
        one.running = false;
        if one.filled != 0 {
            one.full(&mut state.calls);
        }
        while all && !one.empty.is_empty() {
            one.full(&mut state.calls);
        }
        if all {
            (one.given, one.bend) = (0, Bend::new(RATE, one.format.rate));
        }
        state.deaf();
    }
    wake();
    FINE
}
pub extern "win64" fn in_stop(handle: Word) -> u32 {
    in_end(handle, false)
}
pub extern "win64" fn in_reset(handle: Word) -> u32 {
    in_end(handle, true)
}
pub extern "win64" fn in_position(handle: Word, to: *mut u32, size: u32) -> u32 {
    let mut state = STATE.get();
    let Some(one) = state.input(handle) else { return BAD_HANDLE };
    give_time(to, size, one.given, &one.format)
}
pub extern "win64" fn in_caps_w(device: Word, to: *mut u8, size: u32) -> u32 {
    if is_device(device) && admitted(audio::INPUT) { give_caps::<true>(to, size, false) } else { BAD_DEVICE }
}
pub extern "win64" fn in_caps_a(device: Word, to: *mut u8, size: u32) -> u32 {
    if is_device(device) && admitted(audio::INPUT) { give_caps::<false>(to, size, false) } else { BAD_DEVICE }
}
pub extern "win64" fn in_id(handle: Word, to: *mut u32) -> u32 {
    if STATE.get().input(handle).is_none() {
        return BAD_HANDLE;
    }
    maybe(to, 0);
    FINE
}

// Whole sounds.

/// Play these samples, once or until something else is wanted.
fn begin(format: Format, samples: Vec<u8>, forever: bool) -> Option<Word> {
    let id = {
        let mut state = STATE.get();
        state.open().ok()?;
        let id = 0x5700_0000 | Word::from(state.id());
        let mut out = Out::new(id, format, Tell { how: 0, to: 0, with: 0 });
        let (data, size) = (samples.as_ptr() as Word, samples.len());
        out.pieces.push_back(Piece { header: 0, data, size, begins: forever.then_some(u32::MAX), ends: true, end: None, heard: None });
        out.own = Some(samples);
        state.outs.push(out);
        id
    };
    wake().then_some(id)
}
fn stop(id: Word) {
    let mut state = STATE.get();
    state.outs.retain(|o| o.id != id);
    state.hush();
}
fn until_over(id: Word) {
    thread::wait(FOREVER, || (!STATE.get().outs.iter().any(|o| o.id == id)).then_some(()));
}
const MONO: Format = Format { float: false, channels: 1, rate: RATE, bytes: 2 };
/// WolfOS's own sound for programs that want the person to look.
fn chime() -> Vec<u8> {
    let mut samples = Vec::new();
    sound::tone(660, 90, 7000, false, &mut samples);
    sound::tone(880, 240, 7000, true, &mut samples);
    samples
}
/// `MessageBeep`.
pub fn call_attention() -> bool {
    begin(MONO, chime(), false).is_some()
}
/// `Beep`: it is back when the tone is over.
pub extern "win64" fn beep(hertz: u32, milliseconds: u32) -> u32 {
    if !(37..=32767).contains(&hertz) {
        set_error(files::error::INVALID_PARAMETER);
        return 0;
    }
    let mut samples = Vec::new();
    // Longer ones than ten seconds would need too much memory at once.
    sound::tone(hertz, milliseconds.min(10_000), 9000, false, &mut samples);
    match begin(MONO, samples, false) {
        Some(id) => {
            until_over(id);
            1
        }
        None => {
            // ERROR_NOT_READY
            set_error(21);
            0
        }
    }
}

const LATER: u32 = 1;
const NO_DEFAULT: u32 = 2;
const IN_MEMORY: u32 = 4;
const FOR_EVER: u32 = 8;
const DO_NOT_STOP: u32 = 0x10;
const NAMED: u32 = 0x1_0000;
const NUMBERED: u32 = 0x11_0000;
const FILE: u32 = 0x2_0000;
const RESOURCE: u32 = 0x4_0004;

fn play_sound(from: Word, module: Word, flags: u32, wide: bool) -> u32 {
    let playing = STATE.get().playing;
    if let Some(id) = playing && STATE.get().outs.iter().any(|o| o.id == id) {
        if flags & DO_NOT_STOP != 0 {
            return 0;
        }
        stop(id);
        // One that waits for it goes on.
        thread::changed();
    }
    if from == 0 {
        return 1;
    }
    let name = || if wide { text::wide(from as *const u16) } else { text::narrow(from as *const u8) };
    let file = |name: String| {
        let full = files::full(&name);
        files::whole(&full).or_else(|| files::whole(&alloc::format!("{full}.wav")))
    };
    let data = if flags & RESOURCE == RESOURCE {
        sign::resource(module, &Name::Text(String::from("WAVE")), &sign::name(from, wide)).map(Vec::from)
    } else if flags & IN_MEMORY != 0 {
        let size = get((from as *const u32).wrapping_add(1)) as usize;
        (bytes(from as *const u8, 4) == b"RIFF").then(|| bytes(from as *const u8, size.saturating_add(8)).into())
    } else if flags & NUMBERED == NUMBERED || flags & NAMED != 0 {
        None
    } else {
        file(name())
    };
    let found = data.as_deref().and_then(sound::file).map(|(format, samples)| (format, samples.to_vec()));
    // A name of the system's, and what is not there, has WolfOS's own sound.
    let (format, samples) = match found {
        Some(found) => found,
        None if flags & NO_DEFAULT != 0 || flags & (IN_MEMORY | FILE) == IN_MEMORY => return 0,
        None => (MONO, chime()),
    };
    let Some(id) = begin(format, samples, flags & (FOR_EVER | LATER) == FOR_EVER | LATER) else { return 0 };
    STATE.get().playing = Some(id);
    if flags & LATER == 0 {
        until_over(id);
    }
    1
}
pub extern "win64" fn play_sound_w(from: Word, module: Word, flags: u32) -> u32 {
    play_sound(from, module, flags, true)
}
pub extern "win64" fn play_sound_a(from: Word, module: Word, flags: u32) -> u32 {
    play_sound(from, module, flags, false)
}
pub extern "win64" fn play_sound_old_w(from: Word, flags: u32) -> u32 {
    play_sound(from, 0, flags & 0xffff, true)
}
pub extern "win64" fn play_sound_old_a(from: Word, flags: u32) -> u32 {
    play_sound(from, 0, flags & 0xffff, false)
}

// Time.

/// WolfOS's clock ticks every 10 ms.
const TICK: u32 = 10;
/// TIMERR_NOCANDO
const NOT_SO_FINE: u32 = 97;

pub extern "win64" fn time_caps(to: *mut [u32; 2], size: u32) -> u32 {
    if to.is_null() || size < 8 {
        return NOT_SO_FINE;
    }
    put(to, [TICK, 1_000_000]);
    FINE
}
pub extern "win64" fn time_period(milliseconds: u32) -> u32 {
    if milliseconds < TICK { NOT_SO_FINE } else { FINE }
}
pub extern "win64" fn system_time(to: *mut u32, size: u32) -> u32 {
    if to.is_null() || size < 12 {
        return BAD_PARAMETER;
    }
    put(to, 1);
    put(to.wrapping_add(1), crate::time::tick_count());
    FINE
}
pub extern "win64" fn set_event(milliseconds: u32, _fine: u32, to: Word, with: Word, flags: u32) -> u32 {
    // TIME_CALLBACK_EVENT_PULSE is not there.
    if !(TICK..=1_000_000).contains(&milliseconds) || to == 0 || flags & 0x20 != 0 {
        return 0;
    }
    let id = {
        let mut state = STATE.get();
        let id = state.id();
        let ticks = u64::from(milliseconds.div_ceil(TICK));
        let every = if flags & 1 != 0 { ticks } else { 0 };
        state.timers.push(Timer { id, at: wolfos::ticks() + ticks, every, flags, to, with });
        id
    };
    if wake() {
        return id;
    }
    kill_event(id);
    0
}
pub extern "win64" fn kill_event(id: u32) -> u32 {
    let waits;
    let known = {
        let mut state = STATE.get();
        let count = state.timers.len();
        // TIME_KILL_SYNCHRONOUS: it is not called any more when this is back.
        waits = state.calling == Some(id) && state.timers.iter().any(|t| t.id == id && t.flags & 0x100 != 0);
        state.timers.retain(|t| t.id != id);
        let calls = state.calls.len();
        state.calls.retain(|c| !matches!(c, Call::Timer { id: i, .. } if *i == id));
        (count, calls) != (state.timers.len(), state.calls.len())
    };
    if waits && !thread::is_ours() {
        thread::wait(FOREVER, || (STATE.get().calling != Some(id)).then_some(()));
    }
    if known { FINE } else { NOT_SO_FINE }
}

// What WolfOS has none of: MIDI, mixers, joysticks.

pub extern "win64" fn none() -> u32 {
    0
}
pub extern "win64" fn no_device<const N: usize>(_: Unread<N>) -> u32 {
    BAD_DEVICE
}
pub extern "win64" fn no_driver<const N: usize>(_: Unread<N>) -> u32 {
    NO_DRIVER
}
/// MMSYSERR_INVALHANDLE: nothing was opened that this could be.
pub extern "win64" fn bad_handle<const N: usize>(_: Unread<N>) -> u32 {
    BAD_HANDLE
}
/// MMSYSERR_BADERRNUM
pub extern "win64" fn no_words<const N: usize>(_: Unread<N>) -> u32 {
    9
}
