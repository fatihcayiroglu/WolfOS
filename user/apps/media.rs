//! WolfOS desktop application "media" (ADR-0530), in Rust: plays the WAV,
//! FLAC and MP3 files of a folder.
//!
//!     media FILE | FOLDER
//!
//! A file begins at once and the others of its folder follow. Tab and the
//! arrows go through the buttons and the list, Enter or Space presses what
//! they are on. P stops and goes on, N and B are the next and the one before,
//! comma and full stop go five seconds back and on (so do Left and Right on
//! the line that shows the place, and a click there), + and - are the
//! loudness, R begins the folder again after its end, Q or Escape leaves.
//!
//! A sound is decoded a little ahead while nothing else is to do; how loud it
//! is, is decided when it is given to WolfAudio.
#![no_std]
#![no_main]

extern crate alloc;
#[macro_use]
extern crate wolfos;

#[path = "../../model/src/flac.rs"]
mod flac;
#[path = "../../model/src/mp3.rs"]
mod mp3;
#[path = "../../model/src/real.rs"]
#[allow(dead_code, reason = "shared with the calculator, which uses the rest")]
mod real;
#[path = "../../model/src/sound_file.rs"]
mod sound_file;

use alloc::{format, string::String, vec::Vec};
use sound_file::{Resampler, Sound, Work, RATE};
use wolfos::access::{Access, Did, Focus, Role, DISABLED, LIVE, SELECTED};
use wolfos::look::{Look, Theme};
use wolfos::{audio, Event, File, Gfx, Window, EV_BUTTON, EV_CLOSE, EV_KEY, EV_LOOK, EV_RESIZE, EV_WHEEL};

const SIZE: (u32, u32) = (380, 300);
/// A letter's width.
const LETTER: i32 = 6;
/// Where things are from the top: the line of the place, the buttons, the list.
const LINE: i32 = 54;
const BUTTONS: i32 = 80;
const LIST: i32 = 108;
const ROW: i32 = 16;
/// Decoded at once, kept ahead, and kept in all, at 48 kHz.
const PIECE: usize = 1152;
const AHEAD: u64 = 36_000;
const ROOM: usize = 48_000;
/// There before anything is heard.
const FIRST: u64 = 12_000;
/// Five seconds, in milliseconds.
const STEP: i64 = 5000;
const FULL: u32 = 10;

static mut LIST_OF: Gfx = Gfx::new();
static mut ACCESS: Access = Access::new();
static mut WORK: Work = Work::EMPTY;
static mut CHANGE: Resampler = Resampler::EMPTY;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Do {
    Before,
    Play,
    Next,
    Softer,
    Louder,
    Again,
    Choose(usize),
    /// So many milliseconds on, and to so many thousandths of the whole.
    Move(i64),
    To(u32),
    Leave,
}

const KEYS: [(&str, &str, Do); 6] = [
    ("|<", "previous", Do::Before), ("Play", "play", Do::Play), (">|", "next", Do::Next), ("-", "softer", Do::Softer), ("+", "louder", Do::Louder), ("Repeat", "repeat the folder", Do::Again),
];

/// What comes after a turn.
enum Then {
    Stay,
    Open(usize),
    Leave,
}

/// A file that is open.
struct Playing<'a> {
    sound: Sound<'a, 'static>,
    change: &'static mut Resampler,
    ring: Vec<[i16; 2]>,
    /// Decoded and given to WolfAudio since `base`, in samples of 48 kHz.
    made: u64,
    given: u64,
    /// Where it went on, in milliseconds.
    base: u64,
    whole: u64,
    ended: bool,
}

impl<'a> Playing<'a> {
    fn open(bytes: &'a [u8]) -> Result<Self, &'static str> {
        // SAFETY: the program has one thread and one `Playing` at a time.
        let (work, change) = unsafe { (&mut *(&raw mut WORK), &mut *(&raw mut CHANGE)) };
        let sound = Sound::open(bytes, work)?;
        change.restart(0);
        let whole = sound.total * 1000 / u64::from(sound.rate);
        Ok(Self { sound, change, ring: room(ROOM)?, made: 0, given: 0, base: 0, whole, ended: false })
    }

    /// Decode a little more. False if enough is there.
    fn decode(&mut self) -> bool {
        if self.ended || self.made - self.given >= AHEAD {
            return false;
        }
        let from = (self.made % ROOM as u64) as usize;
        let end = (from + PIECE).min(ROOM);
        let count = self.change.fill(&mut self.sound, 1.0, &mut self.ring[from..end]);
        self.made += count as u64;
        self.ended = count == 0;
        true
    }

    /// Give WolfAudio as much as it takes.
    fn give(&mut self, output: u64, loud: u32) -> Result<(), u64> {
        while self.given < self.made {
            let from = (self.given % ROOM as u64) as usize;
            let count = 256.min(ROOM - from).min((self.made - self.given) as usize);
            let mut bytes = [0; 1024];
            for (out, frame) in bytes.chunks_exact_mut(4).zip(&self.ring[from..from + count]) {
                for (out, value) in out.chunks_exact_mut(2).zip(frame) {
                    let value = if loud == FULL { *value } else { (i32::from(*value) * (loud * loud) as i32 / (FULL * FULL) as i32) as i16 };
                    out.copy_from_slice(&value.to_le_bytes());
                }
            }
            match audio::write(output, &bytes[..count * 4]) {
                Ok(taken) => self.given += taken as u64 / 4,
                Err(EAGAIN) => return Ok(()),
                Err(why) => return Err(why),
            }
        }
        Ok(())
    }

    /// Where it is, in milliseconds.
    fn at(&self, queued: u64) -> u64 {
        let at = self.base + self.given.saturating_sub(queued) * 1000 / u64::from(RATE);
        if self.whole == 0 { at } else { at.min(self.whole) }
    }

    /// Go on from there.
    fn seek(&mut self, to: u64) {
        self.base = if self.whole == 0 { to } else { to.min(self.whole) };
        self.sound.seek(self.base * u64::from(self.sound.rate) / 1000);
        self.change.restart(self.sound.at);
        (self.made, self.given, self.ended) = (0, 0, false);
    }
}

const EAGAIN: u64 = 11;
const ENODEV: u64 = 19;

struct Player {
    window: Window,
    size: (u32, u32),
    look: Look,
    focus: Focus,
    names: Vec<String>,
    /// The open one, and the first in the list that is seen.
    at: usize,
    top: usize,
    /// WolfAudio's stream while it plays.
    output: Option<u64>,
    /// Whether the open one plays, or should as soon as it is open.
    on: bool,
    loud: u32,
    again: bool,
    /// What is told of the open one.
    title: String,
    about: String,
    said: String,
    /// What was drawn last: the second and the point on the line.
    seen: (u64, i32),
    stale: bool,
}

/// `count` zeroes, or why not.
fn room<T: Clone + Default>(count: usize) -> Result<Vec<T>, &'static str> {
    let mut room = Vec::new();
    room.try_reserve_exact(count).map_err(|_| "too large for a program's memory")?;
    room.resize(count, T::default());
    Ok(room)
}

fn load(path: &str) -> Result<Vec<u8>, &'static str> {
    let info = wolfos::file_info(path).map_err(|_| "no such file")?;
    let mut file = File::open(path).map_err(|_| "cannot be read")?;
    let mut bytes = room(info.size as usize)?;
    let mut at = 0;
    while at < bytes.len() {
        let end = bytes.len().min(at + 4096);
        match file.read(&mut bytes[at..end]) {
            Ok(n) if n > 0 => at += n,
            _ => return Err("cannot be read"),
        }
    }
    Ok(bytes)
}

fn is_sound(name: &str) -> bool {
    let ending = name.rsplit_once('.').map_or("", |(_, ending)| ending);
    ["wav", "flac", "mp3"].iter().any(|known| ending.eq_ignore_ascii_case(known))
}

/// The sounds in `folder`, sorted by name.
fn within(folder: &str) -> Vec<String> {
    let mut names = Vec::new();
    let _ = wolfos::each_entry(if folder.is_empty() { "/" } else { folder }, |entry, is_folder| {
        if !is_folder && is_sound(entry) {
            names.push(String::from(entry));
        }
    });
    names.sort_unstable();
    names.into_iter().map(|entry| if folder.is_empty() { entry } else { format!("{folder}/{entry}") }).collect()
}

fn short(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// As many letters as fit in `wide`.
fn cut(text: &str, wide: i32) -> &str {
    let end = text.char_indices().nth((wide / LETTER).max(0) as usize).map_or(text.len(), |(at, _)| at);
    &text[..end]
}

fn clock(ms: u64) -> String {
    format!("{}:{:02}", ms / 60_000, ms / 1000 % 60)
}

/// The window's own words, for a desktop in Turkish (ADR-0533).
const TURKISH: &[(&str, &str)] = &[
    ("Sounds", "Sesler"), ("Play", "Çal"), ("Pause", "Dur"), ("Repeat", "Yinele"), ("play", "çal"), ("pause", "duraklat"), ("previous", "önceki"),
    ("next", "sonraki"), ("softer", "daha kısık"), ("louder", "daha yüksek"), ("repeat the folder", "klasörü yinele"), ("plays", "çalıyor"),
    ("stopped", "durdu"), ("place", "yer"), ("There is no sound device", "Ses aygıtı yok"),
    ("Too many programs play now", "Şu an çok fazla program ses çalıyor"), ("The sound device stopped", "Ses aygıtı durdu"),
    ("no such file", "böyle bir dosya yok"), ("cannot be read", "okunamıyor"),
    ("too large for a program's memory", "bir programın belleği için çok büyük"),
];

/// The left end and width of button `n`.
fn button(n: usize, look: Look) -> (i32, i32) {
    let wide = |label: &str| if label == "Play" { 48 } else { look.own(label, TURKISH).chars().count() as i32 * LETTER + 18 };
    (8 + KEYS[..n].iter().map(|key| wide(key.0) + 6).sum::<i32>(), wide(KEYS[n].0))
}

impl Player {
    fn rows(&self) -> usize {
        ((self.size.1 as i32 - LIST) / ROW).max(1) as usize
    }

    /// The parts of the window that can be used, in the order they are told.
    fn part(&self, n: usize) -> Option<Do> {
        match n {
            0 | 1 => None,
            2..8 => Some(KEYS[n - 2].2),
            _ => Some(Do::Choose(self.top + n - 8)).filter(|_| self.top + n - 8 < self.names.len()),
        }
    }

    fn queued(&self) -> u64 {
        self.output.and_then(|output| audio::queued(output).ok()).unwrap_or(0) / 4
    }

    /// Stop giving sound. What was not heard yet is given again later.
    fn hush(&mut self, now: Option<&mut Playing<'_>>) {
        let queued = self.queued();
        if let Some(output) = self.output.take() {
            let _ = audio::close(output);
        }
        if let Some(now) = now {
            now.given = now.given.saturating_sub(queued);
        }
    }

    fn draw(&mut self, now: Option<&Playing<'_>>) -> Result<(), u64> {
        // SAFETY: the program has one thread; only this refers to them.
        let (list, access) = unsafe { (&mut *(&raw mut LIST_OF), &mut *(&raw mut ACCESS)) };
        let colours = self.look.colours();
        let (w, h) = (self.size.0 as i32, self.size.1 as i32);
        let (at, whole) = now.map_or((0, 0), |now| (now.at(self.queued()), now.whole));
        let wide = (w - 16).max(16);
        let point = if whole == 0 { 0 } else { (at * wide as u64 / whole) as i32 };
        self.seen = (at / 1000, point);
        list.reset().clear(colours.ground);
        access.reset();
        // What plays.
        let about = if self.said.is_empty() { &self.about } else { self.look.own(&self.said, TURKISH) };
        list.text(8, 8, colours.text, 2, cut(&self.title, wide / 2));
        list.text(8, 30, colours.dim, 1, cut(about, wide));
        let state = self.look.own(if self.on { "plays" } else { "stopped" }, TURKISH);
        if let Some(part) = access.add(Role::Label, &self.title, if self.said.is_empty() { state } else { about }, (8, 8, wide, 32)) {
            access.state(part, LIVE);
        }
        // Where it is.
        let time = if whole == 0 { clock(at) } else { format!("{} / {}", clock(at), clock(whole)) };
        list.text(8, LINE as i16 - 10, colours.text, 1, &time);
        list.rect(8, LINE as i16 + 4, wide as u16, 6, colours.other).rect(8, LINE as i16 + 4, point as u16, 6, colours.accent);
        list.rect(8 + point.min(wide - 4) as i16, LINE as i16 + 1, 4, 12, colours.text);
        access.add(Role::Slider, self.look.own("place", TURKISH), &time, (8, LINE, wide, 14));
        if self.focus.on == 1 {
            frame(list, (6, LINE - 1, wide + 4, 16), colours.text);
        }
        // Black buttons on black would not be seen.
        let (ground, ink) = if self.look.theme == Theme::Strong { (colours.text, colours.ground) } else { (colours.button, colours.text) };
        for (n, (label, told, does)) in KEYS.iter().enumerate() {
            let (x, width) = button(n, self.look);
            let pressed = *does == Do::Again && self.again;
            let (ground, ink) = if pressed || *does == Do::Play { (colours.accent, colours.on_accent) } else { (ground, ink) };
            let (label, told) = if *does == Do::Play && self.on { ("Pause", "pause") } else { (*label, *told) };
            let (label, told) = (self.look.own(label, TURKISH), self.look.own(told, TURKISH));
            list.rect(x as i16, BUTTONS as i16, width as u16, 20, ground);
            list.text((x + (width - label.chars().count() as i32 * LETTER) / 2) as i16, BUTTONS as i16 + 6, ink, 1, label);
            if self.focus.on == n + 2 {
                frame(list, (x - 2, BUTTONS - 2, width + 4, 24), colours.text);
            }
            if let Some(part) = access.add(Role::Button, told, "", (x, BUTTONS, width, 20)) {
                access.state(part, if pressed { SELECTED } else if self.names.is_empty() { DISABLED } else { 0 });
            }
        }
        let (x, width) = button(KEYS.len() - 1, self.look);
        list.text((x + width + 10) as i16, BUTTONS as i16 + 6, colours.dim, 1, &format!("{} %", self.loud * 100 / FULL));
        // The others.
        list.rect(0, LIST as i16 - 4, w as u16, (h - LIST + 4).max(0) as u16, colours.field);
        for (row, (n, path)) in self.names.iter().enumerate().skip(self.top).take(self.rows()).enumerate() {
            if list.left() < 512 {
                self.window.draw(list)?;
                list.reset();
            }
            let y = LIST + row as i32 * ROW;
            let ink = if n == self.at {
                list.rect(4, y as i16, (w - 8) as u16, ROW as u16, colours.accent);
                colours.on_accent
            } else {
                colours.text
            };
            list.text(8, y as i16 + 4, ink, 1, cut(short(path), wide));
            let part = access.add(Role::Item, short(path), "", (4, y, w - 8, ROW));
            if let Some(part) = part {
                access.state(part, if n == self.at { SELECTED } else { 0 });
                if self.focus.on == part {
                    frame(list, (4, y, w - 8, ROW), ink);
                }
            }
        }
        self.stale = false;
        let _ = self.window.describe(access, Some(self.focus.on));
        self.window.draw(list).map(|_| ())
    }

    fn asked(&mut self, event: &Event) -> Option<Do> {
        // SAFETY: the program has one thread; only this refers to it.
        let access = unsafe { &*(&raw const ACCESS) };
        match event.kind {
            EV_CLOSE => return Some(Do::Leave),
            EV_LOOK => {
                self.look = event.look().unwrap_or(self.look);
                let _ = self.window.title(self.look.own("Sounds", TURKISH));
                self.stale = true;
            }
            EV_RESIZE => {
                self.size = (event.x as u32, event.y as u32);
                self.show(self.at);
                self.stale = true;
            }
            EV_WHEEL => {
                let most = self.names.len().saturating_sub(self.rows());
                self.top = self.top.saturating_add_signed(event.wheel().into()).min(most);
                self.stale = true;
            }
            EV_BUTTON if event.down && event.code == 0 => {
                let (x, y) = (i32::from(event.x), i32::from(event.y));
                let part = access.at(x, y)?;
                self.focus.on = part.max(1);
                self.stale = true;
                if part == 1 {
                    let wide = (self.size.0 as i32 - 16).max(16);
                    return Some(Do::To(((x - 8).clamp(0, wide) * 1000 / wide) as u32));
                }
                return self.part(part);
            }
            EV_KEY => {
                let sideways = event.down && self.focus.on == 1 && matches!(event.code, 0x4f | 0x50);
                if !sideways {
                    // Below the last one seen, and above the first, are more.
                    let last = 7 + self.rows().min(self.names.len());
                    if event.down && event.code == 0x51 && self.focus.on == last && self.top + self.rows() < self.names.len() {
                        (self.top, self.stale) = (self.top + 1, true);
                        return None;
                    }
                    if event.down && event.code == 0x52 && self.focus.on == 8 && self.top > 0 {
                        (self.top, self.stale) = (self.top - 1, true);
                        return None;
                    }
                    match self.focus.key(event.code, event.down, access) {
                        Did::Pressed(part) => return self.part(part),
                        Did::Moved => self.stale = true,
                        Did::Nothing => {}
                    }
                }
                if !event.down {
                    return None;
                }
                return match event.code {
                    0x29 => Some(Do::Leave),
                    0x4f if sideways => Some(Do::Move(STEP)),
                    0x50 if sideways => Some(Do::Move(-STEP)),
                    _ if event.text_len == 1 => match event.text[0].to_ascii_lowercase() {
                        b'p' => Some(Do::Play),
                        b'n' => Some(Do::Next),
                        b'b' => Some(Do::Before),
                        b'+' | b'=' => Some(Do::Louder),
                        b'-' => Some(Do::Softer),
                        b',' => Some(Do::Move(-STEP)),
                        b'.' => Some(Do::Move(STEP)),
                        b'r' => Some(Do::Again),
                        b'q' => Some(Do::Leave),
                        _ => None,
                    },
                    _ => None,
                };
            }
            _ => {}
        }
        None
    }

    /// Have `n` among those seen.
    fn show(&mut self, n: usize) {
        let rows = self.rows();
        self.top = self.top.clamp((n + 1).saturating_sub(rows), n).min(self.names.len().saturating_sub(rows));
    }

    /// The one after this one, if there is one to go to.
    fn next(&self) -> Option<usize> {
        if self.at + 1 < self.names.len() { Some(self.at + 1) } else { Some(0).filter(|_| self.again) }
    }

    /// One step: sound first, then what the person did, then the window.
    fn turn(&mut self, mut now: Option<&mut Playing<'_>>) -> Result<Then, u64> {
        let mut busy = false;
        if self.on && let Some(now) = now.as_deref_mut() {
            busy = now.decode();
            if self.output.is_none() && (now.ended || now.made - now.given >= FIRST) {
                match audio::open(false) {
                    Ok(output) => self.output = Some(output),
                    Err(why) => {
                        self.said = String::from(if why == ENODEV { "There is no sound device" } else { "Too many programs play now" });
                        println!("media: {}", self.said);
                        (self.on, self.stale) = (false, true);
                    }
                }
            }
            if let Some(output) = self.output {
                if now.give(output, self.loud).is_err() {
                    self.said = String::from("The sound device stopped");
                    println!("media: {}", self.said);
                    self.hush(Some(now));
                    (self.on, self.stale) = (false, true);
                } else if now.ended && now.given == now.made && self.queued() == 0 {
                    println!("media: {} ended", self.names[self.at]);
                    self.hush(None);
                    if let Some(next) = self.next() {
                        return Ok(Then::Open(next));
                    }
                    (self.on, self.stale) = (false, true);
                    now.seek(0);
                }
            }
        }
        if !self.stale && let Some(now) = now.as_deref() {
            let at = now.at(self.queued());
            let point = if now.whole == 0 { 0 } else { (at * (self.size.0 as u64 - 16) / now.whole) as i32 };
            self.stale = self.seen.0 != at / 1000 || self.seen.1.abs_diff(point) > 2;
        }
        let wait = if busy || self.stale { 0 } else if self.on { 1 } else { 1000 };
        let Some(event) = self.window.event(wait)? else {
            if self.stale {
                self.draw(now.as_deref())?;
            }
            return Ok(Then::Stay);
        };
        let Some(does) = self.asked(&event) else { return Ok(Then::Stay) };
        self.stale = true;
        self.said.clear();
        match does {
            Do::Leave => {
                self.hush(None);
                return Ok(Then::Leave);
            }
            Do::Softer => self.loud = self.loud.saturating_sub(1),
            Do::Louder => self.loud = (self.loud + 1).min(FULL),
            Do::Again => self.again = !self.again,
            Do::Play => {
                self.on = !self.on && now.is_some();
                if !self.on {
                    self.hush(now);
                }
            }
            Do::Choose(n) => {
                self.hush(None);
                self.on = true;
                return Ok(Then::Open(n));
            }
            Do::Next => {
                if let Some(next) = self.next() {
                    self.hush(None);
                    return Ok(Then::Open(next));
                }
            }
            Do::Before | Do::Move(_) | Do::To(_) => {
                self.hush(now.as_deref_mut());
                let at = now.as_deref().map_or(0, |now| now.at(0));
                // The one before, unless this one is well under way.
                if does == Do::Before && at < 3000 && self.at > 0 {
                    return Ok(Then::Open(self.at - 1));
                }
                if let Some(now) = now {
                    now.seek(match does {
                        Do::Move(by) => at.saturating_add_signed(by),
                        Do::To(part) => now.whole * u64::from(part) / 1000,
                        _ => 0,
                    });
                }
            }
        }
        Ok(Then::Stay)
    }

    /// Say what is open, or why it is not.
    fn tell(&mut self, bytes: &[u8], now: &Result<Playing<'_>, &'static str>) {
        let path = self.names.get(self.at).map_or("", String::as_str);
        let (title, artist) = sound_file::names(bytes);
        self.title = String::from(if title.text().is_empty() { short(path) } else { title.text() });
        self.about.clear();
        match now {
            Ok(now) => {
                let sound = &now.sound;
                println!("media: {path}: {} {} Hz, {}, {}", sound.name(), sound.rate, if sound.channels == 1 { "mono" } else { "stereo" }, clock(now.whole));
                if !artist.text().is_empty() {
                    self.about = format!("{}  -  ", artist.text());
                }
                self.about += &format!("{}, {} Hz", sound.name(), sound.rate);
            }
            Err(why) => {
                println!("media: {path}: {why}");
                self.about = String::from(*why);
            }
        }
        self.stale = true;
    }
}

/// A line around a place.
fn frame(list: &mut Gfx, (x, y, w, h): (i32, i32, i32, i32), colour: u32) {
    let (x0, y0, x1, y1) = (x as i16, y as i16, (x + w - 1) as i16, (y + h - 1) as i16);
    list.line(x0, y0, x1, y0, colour).line(x1, y0, x1, y1, colour).line(x1, y1, x0, y1, colour).line(x0, y1, x0, y0, colour);
}

fn main(args: wolfos::Args) -> i32 {
    let Some(path) = args.get(1) else {
        println!("media: media FILE or FOLDER, with WAV, FLAC or MP3 sounds");
        return 2;
    };
    let Ok(info) = wolfos::file_info(path) else {
        println!("media: {path}: no such file");
        return 2;
    };
    let mut names = within(if info.folder { path.trim_end_matches('/') } else { path.rsplit_once('/').map_or("", |(folder, _)| folder) });
    if !info.folder && !names.iter().any(|name| name == path) {
        // Of another name; what is in it decides.
        names.insert(0, String::from(path));
    }
    if names.is_empty() {
        println!("media: {path} has no WAV, FLAC or MP3 files");
        return 2;
    }
    let at = names.iter().position(|name| name == path).unwrap_or(0);
    let Ok(window) = Window::new(SIZE.0, SIZE.1, "Sounds") else {
        println!("media: no window is free");
        return 3;
    };
    let mut player = Player {
        window, size: SIZE, look: Look::default(), focus: Focus::new(), names, at, top: 0, output: None, on: !info.folder, loud: FULL, again: false,
        title: String::new(), about: String::new(), said: String::new(), seen: (0, 0), stale: true,
    };
    // On the button that plays.
    player.focus.on = 3;
    // How many could not be played, one after the other.
    let mut bad = 0;
    loop {
        player.show(player.at);
        let bytes = load(&player.names[player.at]);
        let mut now = bytes.as_deref().map_err(|why| *why).and_then(Playing::open);
        player.tell(bytes.as_deref().unwrap_or(&[]), &now);
        bad = if now.is_ok() { 0 } else { bad + 1 };
        if player.on && bad != 0 {
            // Over what is damaged, unless nothing else is there.
            match player.next().filter(|_| bad < player.names.len()) {
                Some(next) => {
                    player.at = next;
                    continue;
                }
                None => player.on = false,
            }
        }
        loop {
            match player.turn(now.as_mut().ok()) {
                Ok(Then::Stay) => {}
                Ok(Then::Open(next)) => {
                    player.at = next;
                    break;
                }
                Ok(Then::Leave) => return 0,
                Err(_) => return 4,
            }
        }
    }
}

entry!(main);
