//! Windows at a Wayland server, which for programs here is WolfLinux's own
//! (ADR-0558): what is asked of it, and what it tells.

use alloc::{string::String, vec, vec::Vec};
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use wolfos_cocoa::{
    keys::{self, Map, held},
    paint::{Area, Canvas},
    wire::{In, Out, Told},
};

use super::app;
use crate::{
    found::run,
    lock::Shared,
    objc::Id,
    raw::room,
    say,
    sys::sys,
};

const DISPLAY: u32 = 1;
const REGISTRY: u32 = 2;
/// Whose names the numbers from 3 on are, in the order of `GLOBALS`.
const COMPOSITOR: u32 = 3;
const SHM: u32 = 4;
const SEAT: u32 = 5;
const BASE: u32 = 6;
const CLIPS: u32 = 7;
const GLOBALS: [(&str, u32); 6] = [("wl_compositor", 4), ("wl_shm", 1), ("wl_seat", 5), ("xdg_wm_base", 1), ("wl_data_device_manager", 3), ("wl_output", 1)];
const OUTPUT: u32 = 8;
const POINTER: u32 = 9;
const BOARD: u32 = 10;
const DEVICE: u32 = 11;
const FIRST_FREE: u32 = 12;

/// How large the screen is, once the server said so: the width is the upper half.
static SCREEN: AtomicU32 = AtomicU32::new(0);

/// The largest a window can be here: the whole screen, as the server tells it.
pub fn most() -> (i32, i32) {
    if SCREEN.load(Relaxed) == 0 {
        // It is told when the program calls it.
        with(|_| ());
    }
    match SCREEN.load(Relaxed) {
        0 => (1024, 768),
        size => ((size >> 16) as i32, (size & 0xffff) as i32),
    }
}
/// The smallest.
pub const LEAST: (i32, i32) = (64, 48);

struct Buffer {
    id: u32,
    at: usize,
    bytes: usize,
    size: (i32, i32),
    /// The server looks at it.
    busy: bool,
    /// What of it is older than the window's picture.
    old: Area,
}
struct Window {
    of: Id,
    surface: u32,
    xdg: u32,
    top: u32,
    size: (i32, i32),
    /// It may be drawn in: it was told so, and the last picture was shown.
    is_open: bool,
    frame: u32,
    buffers: Vec<Buffer>,
    asked: Option<(i32, i32)>,
}
#[derive(Default)]
struct Desk {
    file: i32,
    hears: In,
    /// Files that came, whose messages may not be here whole yet.
    files: Vec<i32>,
    out: Out,
    next: u32,
    free: Vec<u32>,
    map: Map,
    held: u32,
    windows: Vec<Window>,
    /// Which window the pointer is over and where, and which has the keyboard.
    pointer: Option<Id>,
    at: (f64, f64),
    board: Option<Id>,
    serial: u32,
    /// What the clipboard has: an offer, and what we gave ourselves.
    offer: Option<u32>,
    source: Option<(u32, String)>,
    /// How often it got something else.
    changes: isize,
    /// A key that is held, when it is written again, and what it is.
    again: Option<(f64, u16)>,
    /// The server's answer to this comes after all that a person did before: a
    /// key may be up by now. 0 if nothing is asked.
    asks: u32,
    /// What others offer, and in which kinds.
    offers: Vec<(u32, Vec<String>)>,
    /// What is dragged over a window: its offer, the number it came with, and where.
    guest: Option<(u32, u32, Id)>,
    guest_at: (f64, f64),
    /// What this program gives, and what others get of it.
    drag: Option<Gift>,
}
struct Gift {
    source: u32,
    text: Option<String>,
}
impl Desk {
    /// Whether what is over a window is files; nothing if it is neither they nor a text.
    fn guest_files(&self) -> Option<bool> {
        let kinds = &self.offers.iter().find(|one| Some(one.0) == self.guest.map(|guest| guest.0))?.1;
        let has = |kind: &str| kinds.iter().any(|one| one == kind);
        if has(ADDRESSES) { Some(true) } else { (has(PLAIN) || has(OWN)).then_some(false) }
    }
    fn drop_offer(&mut self, offer: u32) {
        self.offers.retain(|one| one.0 != offer);
        self.out.ask(offer, 2);
    }
    /// What is dragged, for the program's windows.
    fn dragged(&mut self, code: u16, told: &Told) {
        let tell = |news| NEWS.take().push(news);
        match code {
            1 => {
                let (serial, surface, offer) = (told.number(0), told.number(1), told.number(4));
                self.guest_at = (told.fixed(2), told.fixed(3));
                self.guest = self.of_surface(surface).filter(|_| offer != 0).map(|window| (offer, serial, window));
            }
            3 => self.guest_at = (told.fixed(1), told.fixed(2)),
            _ => {}
        }
        let Some((offer, _, window)) = self.guest else { return };
        let (at, files) = (self.guest_at, self.guest_files());
        match (code, files) {
            (1 | 3, Some(files)) => tell(News::Over { window, at, files }),
            (4, Some(files)) => tell(News::Given { window, at, files }),
            (2, _) => {
                self.guest = None;
                self.drop_offer(offer);
                tell(News::Away { window });
            }
            (4, None) => {
                self.guest = None;
                self.drop_offer(offer);
            }
            _ => {}
        }
    }
}
// SAFETY: only the first thread draws windows; the lock keeps others out.
unsafe impl Send for Desk {}

static DESK: Shared<Option<Desk>> = Shared::new(None);

/// What happened, for the program.
pub enum News {
    Moved { window: Id, at: (f64, f64), held: u32 },
    Left { window: Id },
    Button { window: Id, at: (f64, f64), button: u32, down: bool, held: u32 },
    Wheel { window: Id, at: (f64, f64), by: (f64, f64), held: u32 },
    Key { window: Id, key: u16, down: bool, again: bool, writes: Option<char>, plain: Option<char>, held: u32 },
    Held { window: Id, key: u16, held: u32 },
    Focus { window: Id, on: bool },
    Size { window: Id, size: (i32, i32) },
    Close { window: Id },
    /// Something is dragged over a window, away from it, or was let go there: files or text.
    Over { window: Id, at: (f64, f64), files: bool },
    Away { window: Id },
    Given { window: Id, at: (f64, f64), files: bool },
    /// What this program gave was let go, and taken or not.
    Ended { given: bool },
}
static NEWS: Shared<Vec<News>> = Shared::new(Vec::new());
// SAFETY: the windows in it are only looked at in the first thread.
unsafe impl Send for News {}

pub fn news() -> Vec<News> {
    core::mem::take(&mut *NEWS.take())
}

impl Desk {
    fn new_id(&mut self) -> u32 {
        self.free.pop().unwrap_or_else(|| {
            self.next += 1;
            self.next - 1
        })
    }
    /// Send all that is to be sent; false if nobody hears it.
    fn flush(&mut self) -> bool {
        let out = core::mem::take(&mut self.out);
        let bytes = out.bytes();
        let mut done = 0;
        while done < bytes.len() {
            // A file's number goes in a message of its own kind (SCM_RIGHTS).
            let mut control = [0u64; 2 + 8];
            let files = if done == 0 { out.files.len().min(16) } else { 0 };
            control[0] = 16 + 4 * files as u64;
            control[1] = 1 | 1 << 32;
            for (n, &file) in out.files.iter().take(files).enumerate() {
                control[2 + n / 2] |= u64::from(file as u32) << (32 * (n % 2));
            }
            let part = [bytes[done..].as_ptr() as u64, (bytes.len() - done) as u64];
            let size = if files == 0 { 0 } else { (16 + 4 * files as u64).next_multiple_of(8) };
            let message = [0, 0, part.as_ptr() as u64, 1, if files == 0 { 0 } else { control.as_ptr() as u64 }, size, 0];
            match sys!(46, self.file, message.as_ptr(), 0x4000) {
                Ok(count) => done += count as usize,
                Err(wolfos_macho::abi::errno::EINTR) => {}
                Err(_) => return false,
            }
        }
        for file in out.files {
            let _ = sys!(3, file);
        }
        true
    }
    fn window(&mut self, of: Id) -> Option<&mut Window> {
        self.windows.iter_mut().find(|window| window.of == of)
    }
    fn of_surface(&self, surface: u32) -> Option<Id> {
        self.windows.iter().find(|window| window.surface == surface).map(|window| window.of)
    }
    /// Take all that came, and wait for it if `waits`; false if the server is gone.
    fn hear(&mut self, waits: bool) -> bool {
        let mut waits = waits;
        loop {
            let mut part = [0u8; 4096];
            let mut control = [0u64; 32];
            let piece = [part.as_mut_ptr() as u64, part.len() as u64];
            let mut message = [0, 0, piece.as_ptr() as u64, 1, control.as_mut_ptr() as u64, size_of_val(&control) as u64, 0];
            // Files close when another program takes this one's place.
            let count = match sys!(47, self.file, message.as_mut_ptr(), 0x4000_0000 | if waits { 0 } else { 0x40 }) {
                Ok(0) => return false,
                Ok(count) => count as usize,
                Err(wolfos_macho::abi::errno::EINTR) => continue,
                Err(wolfos_macho::abi::errno::EAGAIN) => return true,
                Err(_) => return false,
            };
            let mut files = core::mem::take(&mut self.files);
            if message[5] >= 16 && control[1] == 1 | 1 << 32 {
                let many = (control[0] as usize).saturating_sub(16) / 4;
                files.extend((0..many.min(60)).map(|n| (control[2 + n / 2] >> (32 * (n % 2))) as i32));
            }
            self.hears.push(&part[..count]);
            loop {
                match self.hears.next() {
                    Ok(Some(told)) => {
                        if !self.told(&told, &mut files) {
                            return false;
                        }
                    }
                    Ok(None) => break,
                    Err(()) => return false,
                }
            }
            // No message has so many: these are left over.
            let over = files.len().saturating_sub(16);
            for file in files.drain(..over) {
                let _ = sys!(3, file);
            }
            self.files = files;
            waits = false;
        }
    }
    fn told(&mut self, told: &Told, files: &mut Vec<i32>) -> bool {
        let tell = |news| NEWS.take().push(news);
        match (told.object, told.code) {
            (DISPLAY, 0) => {
                say(&alloc::format!("the desktop says: {}", told.text(2).0));
                return false;
            }
            // A number may be used again.
            (DISPLAY, 1) => {
                let id = told.number(0);
                if id >= FIRST_FREE && !self.free.contains(&id) {
                    self.free.push(id);
                }
            }
            (id, 0) if id == self.asks => {
                self.asks = 0;
                if let Some((at, key)) = self.again
                    && let Some(window) = self.board
                    && crate::found::dates::right_now() >= at
                {
                    self.again = Some((crate::found::dates::right_now() + 0.04, key));
                    tell(self.key(window, key, true, true));
                }
            }
            (REGISTRY, 0) => {
                let (name, next) = told.text(1);
                if let Some(at) = GLOBALS.iter().position(|one| one.0 == name) {
                    let version = told.number(next).min(GLOBALS[at].1);
                    self.out.ask(REGISTRY, 0).number(told.number(0)).text(&name).number(version).number(COMPOSITOR + at as u32);
                }
            }
            (BASE, 0) => drop(self.out.ask(BASE, 3).number(told.number(0))),
            // The mode it has now.
            (OUTPUT, 1) if told.number(0) & 1 != 0 => {
                let [width, height] = [told.signed(1), told.signed(2)].map(|size| size.clamp(64, 0xffff) as u32);
                SCREEN.store(width << 16 | height, Relaxed);
            }
            (POINTER, code) => self.pointer_told(code, told),
            (BOARD, code) => self.board_told(code, told, files),
            (DEVICE, 0) => self.offers.push((told.number(0), Vec::new())),
            (DEVICE, 1..=4) => self.dragged(told.code, told),
            (DEVICE, 5) => {
                if let Some(old) = self.offer.take() {
                    self.drop_offer(old);
                }
                self.offer = Some(told.number(0)).filter(|&id| id != 0);
                self.changes += 1;
            }
            (id, code) if self.offers.iter().any(|one| one.0 == id) => {
                if code == 0
                    && let Some(one) = self.offers.iter_mut().find(|one| one.0 == id)
                {
                    one.1.push(told.text(0).0);
                }
            }
            // What this program gives is asked for, or was let go: taken or not.
            (id, code) if self.drag.as_ref().is_some_and(|drag| drag.source == id) => match code {
                1 if !files.is_empty() => {
                    let file = files.remove(0);
                    let text = self.drag.as_ref().and_then(|drag| drag.text.clone()).unwrap_or_default();
                    let _ = crate::sys::write_all(file, text.as_bytes());
                    let _ = sys!(3, file);
                }
                2 | 4 => {
                    self.out.ask(id, 1);
                    self.drag = None;
                    tell(News::Ended { given: code == 4 });
                }
                _ => {}
            },
            // Somebody wants what was copied; or it is no longer what is there.
            (id, code) if self.source.as_ref().is_some_and(|source| source.0 == id) => {
                if code == 1 && !files.is_empty() {
                    let file = files.remove(0);
                    let text = self.source.as_ref().map(|source| source.1.clone()).unwrap_or_default();
                    let _ = crate::sys::write_all(file, text.as_bytes());
                    let _ = sys!(3, file);
                } else if code == 2 {
                    self.out.ask(id, 1);
                    self.source = None;
                }
            }
            (id, code) => {
                for window in &mut self.windows {
                    if id == window.xdg && code == 0 {
                        self.out.ask(id, 4).number(told.number(0));
                        window.is_open = true;
                        if let Some(size) = window.asked.take().filter(|&size| size != window.size) {
                            tell(News::Size { window: window.of, size });
                        }
                    } else if id == window.top && code == 0 {
                        window.asked = Some((told.signed(0), told.signed(1))).filter(|size| size.0 > 0 && size.1 > 0);
                    } else if id == window.top && code == 1 {
                        tell(News::Close { window: window.of });
                    } else if id == window.frame && window.frame != 0 {
                        window.frame = 0;
                        window.is_open = true;
                    } else if let Some(buffer) = window.buffers.iter_mut().find(|buffer| buffer.id == id) {
                        buffer.busy = false;
                    }
                }
            }
        }
        true
    }
    fn pointer_told(&mut self, code: u16, told: &Told) {
        let tell = |news| NEWS.take().push(news);
        match code {
            0 => {
                self.pointer = self.of_surface(told.number(1));
                self.at = (told.fixed(2), told.fixed(3));
                // Nothing is drawn for the pointer: WolfOS has its own.
                if let Some(window) = self.pointer {
                    tell(News::Moved { window, at: self.at, held: self.held });
                }
            }
            1 => {
                if let Some(window) = self.pointer.take() {
                    tell(News::Left { window });
                }
            }
            2 => {
                self.at = (told.fixed(1), told.fixed(2));
                if let Some(window) = self.pointer {
                    tell(News::Moved { window, at: self.at, held: self.held });
                }
            }
            3 => {
                self.serial = told.number(0);
                if let Some(window) = self.pointer {
                    tell(News::Button { window, at: self.at, button: told.number(2), down: told.number(3) != 0, held: self.held });
                }
            }
            4 => {
                if let Some(window) = self.pointer {
                    let by = told.fixed(2);
                    let by = if told.number(1) == 0 { (0., -by) } else { (-by, 0.) };
                    tell(News::Wheel { window, at: self.at, by, held: self.held });
                }
            }
            _ => {}
        }
    }
    fn board_told(&mut self, code: u16, told: &Told, files: &mut Vec<i32>) {
        let tell = |news| NEWS.take().push(news);
        match code {
            0 if !files.is_empty() => {
                let (file, size) = (files.remove(0), told.number(1) as usize);
                let mut bytes = vec![0; size.min(1 << 20)];
                let mut done = 0;
                while done < bytes.len() {
                    match sys!(17, file, bytes[done..].as_mut_ptr(), bytes.len() - done, done) {
                        Ok(0) | Err(_) => break,
                        Ok(count) => done += count as usize,
                    }
                }
                let _ = sys!(3, file);
                self.map = Map::read(&String::from_utf8_lossy(&bytes));
            }
            1 => {
                self.serial = told.number(0);
                self.board = self.of_surface(told.number(1));
                // A key pressed in the window before is not held in this one.
                self.again = None;
                if let Some(window) = self.board {
                    tell(News::Focus { window, on: true });
                }
            }
            2 => {
                self.again = None;
                if let Some(window) = self.board.take() {
                    tell(News::Focus { window, on: false });
                }
            }
            3 => {
                self.serial = told.number(0);
                let (key, down) = (told.number(2) as u16, told.number(3) != 0);
                let Some(window) = self.board else { return };
                if matches!(key, 29 | 42 | 54 | 56 | 58 | 97 | 100 | 125 | 126) {
                    // What it holds is told after this.
                    self.again = None;
                    let bit = match key {
                        29 | 97 => held::CONTROL,
                        42 | 54 => held::SHIFT,
                        56 => held::ALT,
                        100 => held::THIRD,
                        125 | 126 => held::LOGO,
                        _ => 0,
                    };
                    self.held = if down { self.held | bit } else { self.held & !bit };
                    tell(News::Held { window, key, held: self.held });
                    return;
                }
                if down {
                    self.again = Some((crate::found::dates::right_now() + 0.5, key));
                } else if self.again.is_some_and(|again| again.1 == key) {
                    self.again = None;
                }
                tell(self.key(window, key, down, false));
            }
            4 => self.held = told.number(1) | told.number(2) | told.number(3),
            _ => {}
        }
    }
    fn key(&self, window: Id, key: u16, down: bool, again: bool) -> News {
        News::Key { window, key, down, again, writes: self.map.writes(key, self.held), plain: self.map.writes(key, self.held & held::SHIFT), held: self.held }
    }
}

fn around(name: &[u8]) -> Option<String> {
    crate::process::variable(name).map(|value| String::from_utf8_lossy(value).into_owned())
}
/// Reach the server, once.
fn connect() -> Option<Desk> {
    let file = sys!(41, 1, 0x8_0001, 0).ok()? as i32;
    let display = around(b"WAYLAND_DISPLAY").unwrap_or_else(|| "wayland-0".into());
    let folder = around(b"XDG_RUNTIME_DIR").unwrap_or_else(|| "/tmp".into());
    let path = if display.starts_with('/') { display } else { alloc::format!("{folder}/{display}") };
    let mut name = vec![1u8, 0];
    name.extend(path.bytes());
    name.push(0);
    if name.len() > 110 || sys!(42, file, name.as_ptr(), name.len()).is_err() {
        let _ = sys!(3, file);
        return None;
    }
    let mut desk = Desk { file, next: FIRST_FREE, ..Desk::default() };
    desk.out.ask(DISPLAY, 1).number(REGISTRY);
    // When this is answered all there is was told.
    for _ in 0..2 {
        let done = desk.new_id();
        desk.out.ask(DISPLAY, 0).number(done);
        while !desk.free.contains(&done) {
            if !desk.flush() || !desk.hear(true) {
                return None;
            }
        }
    }
    desk.out.ask(SEAT, 0).number(POINTER);
    desk.out.ask(SEAT, 1).number(BOARD);
    desk.out.ask(CLIPS, 1).number(DEVICE).number(SEAT);
    run::listen(run::Source { file, take, next: next_time });
    Some(desk)
}
/// With the server, if there is one.
fn with<T>(what: impl FnOnce(&mut Desk) -> T) -> Option<T> {
    let mut desk = DESK.take();
    if desk.is_none() {
        *desk = connect();
    }
    let desk = desk.as_mut()?;
    let done = what(desk);
    if !desk.flush() {
        gone();
    }
    Some(done)
}
fn gone() -> ! {
    say("the desktop is gone");
    crate::sys::leave(1)
}
pub fn is_there() -> bool {
    with(|_| ()).is_some()
}
/// Look what came, for the loop that waits. True if there was something.
fn take() -> bool {
    let mut desk = DESK.take();
    if let Some(desk) = desk.as_mut() {
        let hears = desk.hear(false);
        if desk.asks == 0 && desk.again.is_some_and(|again| crate::found::dates::right_now() >= again.0) {
            desk.asks = desk.new_id();
            desk.out.ask(DISPLAY, 0).number(desk.asks);
        }
        if !hears || !desk.flush() {
            gone();
        }
    }
    drop(desk);
    app::take_news()
}
/// When a held key is written the next time.
pub fn next_time() -> f64 {
    DESK.take().as_ref().filter(|desk| desk.asks == 0).and_then(|desk| desk.again).map_or(f64::INFINITY, |again| again.0)
}
pub fn holds() -> u32 {
    DESK.take().as_ref().map_or(0, |desk| desk.held)
}

pub fn fits((width, height): (i32, i32)) -> (i32, i32) {
    (width.clamp(LEAST.0, most().0), height.clamp(LEAST.1, most().1))
}
/// A window; false if there can be none.
pub fn open(of: Id, title: &str, size: (i32, i32)) -> bool {
    with(|desk| {
        let (surface, xdg, top) = (desk.new_id(), desk.new_id(), desk.new_id());
        desk.out.ask(COMPOSITOR, 0).number(surface);
        desk.out.ask(BASE, 2).number(xdg).number(surface);
        desk.out.ask(xdg, 1).number(top);
        desk.out.ask(top, 2).text(title);
        desk.out.ask(top, 3).text("wolfdarwin");
        desk.out.ask(surface, 6);
        desk.windows.push(Window { of, surface, xdg, top, size: fits(size), is_open: false, frame: 0, buffers: Vec::new(), asked: None });
    })
    .is_some()
}
pub fn close(of: Id) {
    with(|desk| {
        let Some(at) = desk.windows.iter().position(|window| window.of == of) else { return };
        let window = desk.windows.remove(at);
        for buffer in window.buffers {
            desk.out.ask(buffer.id, 0);
            let _ = sys!(11, buffer.at, buffer.bytes);
        }
        for id in [window.top, window.xdg, window.surface] {
            desk.out.ask(id, 0);
        }
        // The key that closed it goes up in no window: it would be held for good.
        if desk.board == Some(of) {
            desk.again = None;
        }
        if let Some((offer, ..)) = desk.guest.take_if(|guest| guest.2 == of) {
            desk.drop_offer(offer);
        }
        for held in [&mut desk.pointer, &mut desk.board] {
            if *held == Some(of) {
                *held = None;
            }
        }
        NEWS.take().retain(|news| news.window() != Some(of));
    });
}
impl News {
    /// Which window it is about.
    pub fn window(&self) -> Option<Id> {
        Some(match self {
            Self::Moved { window, .. } | Self::Left { window } | Self::Button { window, .. } | Self::Wheel { window, .. } | Self::Key { window, .. } | Self::Held { window, .. }
            | Self::Focus { window, .. } | Self::Size { window, .. } | Self::Close { window }
            | Self::Over { window, .. } | Self::Away { window } | Self::Given { window, .. } => *window,
            Self::Ended { .. } => return None,
        })
    }
}
pub fn title(of: Id, title: &str) {
    with(|desk| {
        if let Some(top) = desk.window(of).map(|window| window.top) {
            desk.out.ask(top, 2).text(title);
        }
    });
}
/// Whether a new picture can be shown now.
pub fn is_ready(of: Id) -> bool {
    DESK.take().as_mut().and_then(|desk| desk.window(of).map(|window| window.is_open && window.frame == 0)).unwrap_or(false)
}
/// Show a window's picture, of which this changed.
pub fn show(of: Id, canvas: &Canvas, changed: Area) {
    let size = (canvas.width as i32, canvas.height as i32);
    with(|desk| {
        let Some(at) = desk.windows.iter().position(|window| window.of == of) else { return };
        let whole = canvas.area();
        let changed = if desk.windows[at].size == size { changed.common(&whole) } else { whole };
        for buffer in &mut desk.windows[at].buffers {
            buffer.old = both(buffer.old, changed);
        }
        // Those of another size are of no use any more.
        let (own, others): (Vec<_>, Vec<_>) = core::mem::take(&mut desk.windows[at].buffers).into_iter().partition(|buffer| buffer.size == size);
        desk.windows[at].buffers = own;
        for buffer in others {
            desk.out.ask(buffer.id, 0);
            let _ = sys!(11, buffer.at, buffer.bytes);
        }
        let n = match desk.windows[at].buffers.iter().position(|buffer| !buffer.busy) {
            Some(n) => n,
            None => {
                let Some(new) = desk.buffer(size) else { return say("there is no room for a window's picture") };
                desk.windows[at].buffers.push(new);
                desk.windows[at].buffers.len() - 1
            }
        };
        let frame = desk.new_id();
        let window = &mut desk.windows[at];
        window.size = size;
        window.frame = frame;
        let buffer = &mut window.buffers[n];
        let old = buffer.old.common(&whole);
        for y in old.top..old.bottom {
            let from = y as usize * canvas.width + old.left as usize;
            let to = room((buffer.at + 4 * from) as *mut u8, 4 * old.width());
            for (to, pixel) in to.chunks_exact_mut(4).zip(&canvas.pixels[from..]) {
                to.copy_from_slice(&pixel.to_ne_bytes());
            }
        }
        buffer.old = Area::default();
        buffer.busy = true;
        let (surface, id) = (window.surface, buffer.id);
        desk.out.ask(surface, 3).number(frame);
        desk.out.ask(surface, 1).number(id).numbers(&[0, 0]);
        desk.out.ask(surface, 2).numbers(&[changed.left, changed.top, changed.width() as i32, changed.height() as i32]);
        desk.out.ask(surface, 6);
    });
}
pub fn both(a: Area, b: Area) -> Area {
    if a.is_empty() {
        return b;
    }
    if b.is_empty() {
        return a;
    }
    Area::new(a.left.min(b.left), a.top.min(b.top), a.right.max(b.right), a.bottom.max(b.bottom))
}
impl Desk {
    fn buffer(&mut self, size: (i32, i32)) -> Option<Buffer> {
        let bytes = size.0 as usize * size.1 as usize * 4;
        let file = sys!(319, c"window".as_ptr(), 1).ok()?;
        let at = sys!(77, file, bytes).and_then(|_| sys!(9, 0, bytes, 3, 1, file, 0));
        let Ok(at) = at else {
            let _ = sys!(3, file);
            return None;
        };
        let (pool, id) = (self.new_id(), self.new_id());
        self.out.ask(SHM, 0).number(pool).file(file as i32).number(bytes as u32);
        self.out.ask(pool, 0).number(id).numbers(&[0, size.0, size.1, size.0 * 4, 0]);
        self.out.ask(pool, 1);
        Some(Buffer { id, at: at as usize, bytes, size, busy: false, old: Area::new(0, 0, size.0, size.1) })
    }
}

// The clipboard.

const PLAIN: &str = "text/plain;charset=utf-8";
const ADDRESSES: &str = "text/uri-list";
/// What only this program's own windows know what to do with.
const OWN: &str = "application/x-wolfdarwin-drag";
pub fn copy(text: &str) {
    with(|desk| {
        if let Some((old, _)) = desk.source.take() {
            desk.out.ask(old, 1);
        }
        let id = desk.new_id();
        desk.out.ask(CLIPS, 0).number(id);
        for kind in [PLAIN, "text/plain", "UTF8_STRING"] {
            desk.out.ask(id, 0).text(kind);
        }
        desk.out.ask(DEVICE, 1).number(id).number(desk.serial);
        desk.source = Some((id, text.into()));
    });
}
pub fn has_text() -> bool {
    with(|desk| desk.source.is_some() || desk.offer.is_some()).unwrap_or(false)
}
/// How often the clipboard got something else.
pub fn copied() -> isize {
    with(|desk| desk.changes).unwrap_or(0)
}
/// Whose the clipboard is: another number for each that got it.
pub fn whose() -> (u32, isize) {
    with(|desk| desk.source.as_ref().map_or((0, desk.changes), |source| (source.0, 0))).unwrap_or_default()
}
/// What this program had put there is there no more.
pub fn take_back() {
    with(|desk| {
        if let Some((old, _)) = desk.source.take() {
            desk.out.ask(old, 1);
        }
    });
}
pub fn paste() -> Option<String> {
    let file = with(|desk| {
        if let Some((_, text)) = &desk.source {
            return Err(text.clone());
        }
        let Some(offer) = desk.offer else { return Ok(-1) };
        let mut ends = [0i32; 2];
        if sys!(293, ends.as_mut_ptr(), 0x8_0000).is_err() {
            return Ok(-1);
        }
        desk.out.ask(offer, 1).text(PLAIN).file(ends[1]);
        Ok(ends[0])
    })?;
    match file {
        Err(own) => Some(own),
        Ok(file) => read_all(file),
    }
}
/// What somebody writes in a pipe.
fn read_all(file: i32) -> Option<String> {
    if file < 0 {
        return None;
    }
    let mut all = Vec::new();
    let mut part = [0u8; 4096];
    loop {
        match sys!(0, file, part.as_mut_ptr(), part.len()) {
            Ok(0) => break,
            Ok(count) => all.extend_from_slice(&part[..count as usize]),
            Err(wolfos_macho::abi::errno::EINTR) => {}
            Err(_) => break,
        }
    }
    let _ = sys!(3, file);
    String::from_utf8(all).ok()
}

// What is dragged (ADR-0585).

/// Give what the person holds in a window: `text` to whoever takes it, addresses of files or
/// a text, or to this program's own windows alone. False if they hold nothing there.
pub fn drag(from: Id, files: bool, text: Option<String>) -> bool {
    with(|desk| {
        let Some(surface) = desk.window(from).map(|window| window.surface) else { return false };
        if desk.pointer != Some(from) || desk.drag.is_some() {
            return false;
        }
        let source = desk.new_id();
        desk.out.ask(CLIPS, 0).number(source);
        desk.out.ask(source, 0).text(OWN);
        if text.is_some() {
            for kind in if files { &[ADDRESSES][..] } else { &[PLAIN, "text/plain", "UTF8_STRING"] } {
                desk.out.ask(source, 0).text(kind);
            }
        }
        desk.out.ask(source, 2).number(1);
        desk.out.ask(DEVICE, 0).number(source).number(surface).number(0).number(desk.serial);
        desk.drag = Some(Gift { source, text });
        true
    })
    .unwrap_or(false)
}
/// Whether what is dragged is this program's.
pub fn is_dragging() -> bool {
    DESK.take().as_ref().is_some_and(|desk| desk.drag.is_some())
}
/// Say whether what is over a window would be taken there.
pub fn accept(would: bool) {
    with(|desk| {
        let Some((offer, serial, _)) = desk.guest else { return };
        let kind = if desk.guest_files() == Some(true) { ADDRESSES } else if desk.drag.is_some() { OWN } else { PLAIN };
        let ask = desk.out.ask(offer, 0).number(serial);
        if would { ask.text(kind) } else { ask.number(0) };
        desk.out.ask(offer, 4).number(u32::from(would)).number(u32::from(would));
    });
}
/// What was let go: another program's text, or its files as addresses.
pub fn dropped() -> Option<String> {
    let file = with(|desk| {
        let kind = if desk.guest_files()? { ADDRESSES } else { PLAIN };
        let mut ends = [0i32; 2];
        sys!(293, ends.as_mut_ptr(), 0x8_0000).ok()?;
        desk.out.ask(desk.guest?.0, 1).text(kind).file(ends[1]);
        Some(ends[0])
    })??;
    read_all(file)
}
/// It is over.
pub fn finish(taken: bool) {
    with(|desk| {
        let Some((offer, ..)) = desk.guest.take() else { return };
        if taken {
            desk.out.ask(offer, 3);
        }
        desk.drop_offer(offer);
    });
}
/// A key's number as a Mac has it.
pub fn number_of(key: u16) -> u16 {
    keys::mac(key)
}
