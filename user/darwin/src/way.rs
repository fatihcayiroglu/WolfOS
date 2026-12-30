//! The windows: a client of the Wayland server WolfLinux has (ADR-0558). What
//! it is told goes to `kit`, in the order it came.
//!
//! Only the program's first thread is in here.

use alloc::{
    collections::{BTreeMap, VecDeque},
    string::String,
    vec::Vec,
};

use crate::sys::{PAGE, sys};
use wolfos_cocoa::{
    keys::Map,
    paint::{Area, Canvas},
};
use wolfos_linuxabi::wayland::wire::{Input, Message, Output, Words};
use wolfos_macho::abi::errno::{EAGAIN, EINTR};

/// What the person did. Windows are the numbers `open` gave.
#[derive(Clone, Debug, PartialEq)]
pub enum Happens {
    /// Linux' number, and what is held.
    Key { window: u32, key: u32, down: bool, held: u32 },
    /// Only what is held changed.
    Held(u32),
    Pointer { window: u32, x: f64, y: f64 },
    Leave(u32),
    /// 0 left, 1 right, 2 middle.
    Button { window: u32, button: u32, down: bool },
    /// So far, down or to the right.
    Scroll { window: u32, down: f64, right: f64 },
    Focus { window: u32, on: bool },
    Size { window: u32, width: i32, height: i32 },
    Close(u32),
    /// Its last picture was taken: another may follow.
    Free(u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum What {
    Display,
    Registry,
    Sync,
    Base,
    Seat,
    Pointer,
    Keyboard,
    Device,
    Offer,
    Source,
    Manager,
    Other,
    /// These with their window.
    XdgSurface(u32),
    Toplevel(u32),
    Buffer(u32),
}

/// The memory a window's picture is handed over in.
struct Room {
    id: u32,
    file: i32,
    at: *mut u8,
    size: usize,
    width: usize,
    height: usize,
    busy: bool,
}
struct Window {
    xdg: u32,
    top: u32,
    decoration: u32,
    room: Option<Room>,
    /// What it was told before `configure` says that this is all.
    told: (i32, i32),
    configured: bool,
}

pub struct Desk {
    pub socket: i32,
    input: Input,
    output: Output<i32>,
    files: VecDeque<i32>,
    objects: BTreeMap<u32, What>,
    free: Vec<u32>,
    next: u32,
    synced: bool,
    broken: bool,
    /// By name: number and version of what the server has.
    globals: BTreeMap<String, (u32, u32)>,
    compositor: u32,
    shm: u32,
    base: u32,
    decorations: u32,
    manager: u32,
    device: u32,
    offer: u32,
    /// What is copied, for whoever asks.
    copied: String,
    source: u32,
    serial: u32,
    pub map: Map,
    held: u32,
    under: u32,
    focus: u32,
    windows: BTreeMap<u32, Window>,
    pub happened: VecDeque<Happens>,
}

const TEXT: &str = "text/plain;charset=utf-8";

fn close(file: i32) {
    let _ = sys!(3, file);
}

impl Desk {
    /// None if there is no server.
    pub fn connect() -> Option<Self> {
        let socket = sys!(41, 1, 1 | 0x8_0000, 0).ok()? as i32;
        let mut address = [0u8; 110];
        address[0] = 1;
        address[2..16].copy_from_slice(b"/tmp/wayland-0");
        if sys!(42, socket, address.as_ptr(), 17).is_err() {
            close(socket);
            return None;
        }
        let mut desk = Self {
            socket,
            input: Input::default(),
            output: Output::default(),
            files: VecDeque::new(),
            objects: [(1, What::Display), (2, What::Registry)].into(),
            free: Vec::new(),
            next: 3,
            synced: false,
            broken: false,
            globals: BTreeMap::new(),
            compositor: 0,
            shm: 0,
            base: 0,
            decorations: 0,
            manager: 0,
            device: 0,
            offer: 0,
            copied: String::new(),
            source: 0,
            serial: 0,
            map: Map::default(),
            held: 0,
            under: 0,
            focus: 0,
            windows: BTreeMap::new(),
            happened: VecDeque::new(),
        };
        desk.say(Message::new(1, 1).number(2));
        desk.wait_for_all();
        desk.compositor = desk.bind("wl_compositor", 4, What::Other)?;
        desk.shm = desk.bind("wl_shm", 1, What::Other)?;
        desk.base = desk.bind("xdg_wm_base", 4, What::Base)?;
        let seat = desk.bind("wl_seat", 7, What::Seat)?;
        desk.decorations = desk.bind("zxdg_decoration_manager_v1", 1, What::Other).unwrap_or(0);
        desk.manager = desk.bind("wl_data_device_manager", 3, What::Manager).unwrap_or(0);
        for (code, what) in [(0, What::Pointer), (1, What::Keyboard)] {
            let id = desk.id(what);
            desk.say(Message::new(seat, code).number(id));
        }
        if desk.manager != 0 {
            desk.device = desk.id(What::Device);
            desk.say(Message::new(desk.manager, 1).number(desk.device).number(seat));
        }
        desk.wait_for_all();
        (!desk.broken).then_some(desk)
    }
    fn id(&mut self, what: What) -> u32 {
        let id = self.free.pop().unwrap_or_else(|| {
            self.next += 1;
            self.next - 1
        });
        self.objects.insert(id, what);
        id
    }
    fn bind(&mut self, name: &str, most: u32, what: What) -> Option<u32> {
        let (number, version) = *self.globals.get(name)?;
        let id = self.id(what);
        self.say(Message::new(2, 0).number(number).text(name).number(version.min(most)).number(id));
        Some(id)
    }
    fn say(&mut self, message: Message) {
        self.output.put(message);
    }

    /// Send all that waits.
    pub fn send(&mut self) {
        while let Some((bytes, files)) = self.output.first() {
            let mut control = [0u64; 3];
            let with = !files.is_empty();
            if with {
                control = [20, 1 | 1 << 32, u64::from(files[0] as u32)];
            }
            let part = [bytes.as_ptr() as u64, bytes.len() as u64];
            let message = [0u64, 0, part.as_ptr() as u64, 1, if with { control.as_ptr() as u64 } else { 0 }, if with { 24 } else { 0 }, 0];
            match sys!(46, self.socket, message.as_ptr(), 0x4000) {
                Ok(count) => self.output.sent(count as usize),
                Err(EINTR) => {}
                Err(EAGAIN) => self.pause(4),
                Err(_) => {
                    self.broken = true;
                    return;
                }
            }
        }
    }
    fn pause(&self, what: u64) {
        let mut one = u64::from(self.socket as u32) | what << 32;
        let _ = sys!(7, &raw mut one, 1, -1i64);
    }
    /// Take what came; false if there was nothing.
    fn receive(&mut self) -> bool {
        let mut bytes = [0u8; 4096];
        let mut control = [0u64; 16];
        let part = [bytes.as_mut_ptr() as u64, bytes.len() as u64];
        let message = [0u64, 0, part.as_ptr() as u64, 1, control.as_mut_ptr() as u64, size_of_val(&control) as u64, 0];
        // Not waiting, and closed when another program is started.
        match sys!(47, self.socket, message.as_ptr(), 0x40 | 0x4000_0000) {
            Ok(0) => self.broken = true,
            Ok(count) => {
                self.input.put(&bytes[..count as usize]);
                if message[5] >= 16 && control[1] == 1 | 1 << 32 {
                    let count = (control[0] as usize - 16) / 4;
                    for n in 0..count.min(28) {
                        self.files.push_back((control[2 + n / 2] >> (n % 2 * 32)) as i32);
                    }
                }
                return true;
            }
            Err(EINTR | EAGAIN) => {}
            Err(_) => self.broken = true,
        }
        false
    }
    /// Take all that came and understand it: whether anything did.
    pub fn listen(&mut self) -> bool {
        self.send();
        let mut any = false;
        while !self.broken && self.receive() {
            loop {
                match self.input.next() {
                    Ok(Some((object, code, words))) => {
                        any = true;
                        if self.told(object, code, &mut Words::new(&words)).is_err() {
                            self.broken = true;
                        }
                    }
                    Ok(None) => break,
                    Err(()) => {
                        self.broken = true;
                        break;
                    }
                }
            }
        }
        self.send();
        if self.broken {
            // As if the person closed all.
            let all: Vec<u32> = self.windows.keys().copied().collect();
            self.happened.extend(all.into_iter().map(Happens::Close));
        }
        any
    }
    /// Until the server has done all that was said.
    fn wait_for_all(&mut self) {
        let id = self.id(What::Sync);
        self.say(Message::new(1, 0).number(id));
        self.synced = false;
        while !self.synced && !self.broken {
            if !self.listen() && !self.broken {
                self.pause(1);
            }
        }
    }

    fn told(&mut self, object: u32, code: u16, words: &mut Words<'_>) -> Result<(), ()> {
        let Some(&what) = self.objects.get(&object) else { return Ok(()) };
        match (what, code) {
            (What::Display, 0) => {
                let (_, _, why) = (words.number()?, words.number()?, words.text()?);
                crate::say(&alloc::format!("the window server says: {}", why.unwrap_or_default()));
                self.broken = true;
            }
            (What::Display, 1) => {
                let id = words.number()?;
                self.objects.remove(&id);
                self.free.push(id);
            }
            (What::Registry, 0) => {
                let (number, name, version) = (words.number()?, words.text()?, words.number()?);
                self.globals.insert(name.unwrap_or_default(), (number, version));
            }
            (What::Sync, 0) => self.synced = true,
            (What::Base, 0) => {
                let serial = words.number()?;
                self.say(Message::new(object, 3).number(serial));
            }
            (What::Pointer, 0) => {
                (self.serial, self.under) = (words.number()?, words.number()?);
                self.pointer(words)?;
            }
            (What::Pointer, 1) => {
                self.happened.push_back(Happens::Leave(self.under));
                self.under = 0;
            }
            (What::Pointer, 2) => {
                words.number()?;
                self.pointer(words)?;
            }
            (What::Pointer, 3) => {
                self.serial = words.number()?;
                words.number()?;
                let (button, down) = (words.number()?.wrapping_sub(0x110), words.number()? != 0);
                self.happened.push_back(Happens::Button { window: self.under, button, down });
            }
            (What::Pointer, 4) => {
                words.number()?;
                let (axis, by) = (words.number()?, f64::from(words.signed()?) / 256.);
                self.happened.push_back(Happens::Scroll { window: self.under, down: if axis == 0 { by } else { 0. }, right: if axis == 1 { by } else { 0. } });
            }
            (What::Keyboard, 0) => {
                let (_, size) = (words.number()?, words.number()? as usize);
                let file = self.files.pop_front().ok_or(())?;
                let mut text = alloc::vec![0u8; size.min(1 << 20)];
                let got = sys!(17, file, text.as_mut_ptr(), text.len(), 0).unwrap_or(0) as usize;
                self.map = Map::parse(&String::from_utf8_lossy(&text[..got]));
                close(file);
            }
            (What::Keyboard, 1) => {
                (self.serial, self.focus) = (words.number()?, words.number()?);
                self.happened.push_back(Happens::Focus { window: self.focus, on: true });
            }
            (What::Keyboard, 2) => {
                self.happened.push_back(Happens::Focus { window: self.focus, on: false });
                self.focus = 0;
            }
            (What::Keyboard, 3) => {
                self.serial = words.number()?;
                words.number()?;
                let (key, down) = (words.number()?, words.number()? != 0);
                self.happened.push_back(Happens::Key { window: self.focus, key, down, held: self.held });
            }
            (What::Keyboard, 4) => {
                words.number()?;
                self.held = words.number()? | words.number()? | words.number()?;
                self.happened.push_back(Happens::Held(self.held));
            }
            (What::Device, 0) => {
                let id = words.number()?;
                self.objects.insert(id, What::Offer);
            }
            (What::Device, 5) => {
                let new = words.number()?;
                let old = core::mem::replace(&mut self.offer, new);
                if old != 0 {
                    self.say(Message::new(old, 2));
                }
            }
            (What::Source, 1) => {
                words.text()?;
                let file = self.files.pop_front().ok_or(())?;
                let _ = crate::sys::write_all(file, self.copied.as_bytes());
                close(file);
            }
            (What::Source, 2) => {
                self.say(Message::new(object, 1));
                if self.source == object {
                    self.source = 0;
                }
            }
            (What::Toplevel(window), 0) => {
                let told = (words.signed()?, words.signed()?);
                if let Some(window) = self.windows.get_mut(&window) {
                    window.told = told;
                }
            }
            (What::Toplevel(window), 1) => self.happened.push_back(Happens::Close(window)),
            (What::XdgSurface(id), 0) => {
                let serial = words.number()?;
                self.say(Message::new(object, 4).number(serial));
                if let Some(window) = self.windows.get_mut(&id) {
                    window.configured = true;
                    let (width, height) = window.told;
                    if width > 0 && height > 0 {
                        self.happened.push_back(Happens::Size { window: id, width, height });
                    }
                }
            }
            (What::Buffer(id), 0) => {
                if let Some(room) = self.windows.get_mut(&id).and_then(|window| window.room.as_mut()).filter(|room| room.id == object) {
                    room.busy = false;
                    self.happened.push_back(Happens::Free(id));
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn pointer(&mut self, words: &mut Words<'_>) -> Result<(), ()> {
        let (x, y) = (f64::from(words.signed()?) / 256., f64::from(words.signed()?) / 256.);
        self.happened.push_back(Happens::Pointer { window: self.under, x, y });
        Ok(())
    }

    // Windows.

    pub fn open(&mut self, title: &str) -> u32 {
        let id = self.id(What::Other);
        self.say(Message::new(self.compositor, 0).number(id));
        let xdg = self.id(What::XdgSurface(id));
        self.say(Message::new(self.base, 2).number(xdg).number(id));
        let top = self.id(What::Toplevel(id));
        self.say(Message::new(xdg, 1).number(top));
        self.say(Message::new(top, 2).text(title));
        let mut decoration = 0;
        if self.decorations != 0 {
            decoration = self.id(What::Other);
            self.say(Message::new(self.decorations, 1).number(decoration).number(top));
        }
        self.say(Message::new(id, 6));
        self.windows.insert(id, Window { xdg, top, decoration, room: None, told: (0, 0), configured: false });
        while !self.broken && self.windows.get(&id).is_some_and(|window| !window.configured) {
            if !self.listen() && !self.broken {
                self.pause(1);
            }
        }
        id
    }
    pub fn title(&mut self, id: u32, title: &str) {
        if let Some(top) = self.windows.get(&id).map(|window| window.top) {
            self.say(Message::new(top, 2).text(title));
        }
    }
    pub fn close(&mut self, id: u32) {
        let Some(mut window) = self.windows.remove(&id) else { return };
        self.leave_room(&mut window);
        if window.decoration != 0 {
            self.say(Message::new(window.decoration, 0));
        }
        for object in [window.top, window.xdg, id] {
            self.say(Message::new(object, 0));
        }
        self.send();
    }
    fn leave_room(&mut self, window: &mut Window) {
        if let Some(room) = window.room.take() {
            self.say(Message::new(room.id, 0));
            crate::sys::unmap(room.at, room.size);
            close(room.file);
        }
    }
    fn make_room(&mut self, id: u32, width: usize, height: usize) -> Option<Room> {
        let size = (width * height * 4).next_multiple_of(PAGE);
        let file = sys!(319, c"window".as_ptr(), 1).ok()? as i32;
        let at = sys!(77, file, size).and_then(|_| sys!(9, 0, size, 3, 1, file, 0)).ok();
        let Some(at) = at else {
            close(file);
            return None;
        };
        let pool = self.id(What::Other);
        self.output.put_with(Message::new(self.shm, 0).number(pool).number(size as u32), file);
        let buffer = self.id(What::Buffer(id));
        self.say(Message::new(pool, 0).number(buffer).signed(0).signed(width as i32).signed(height as i32).signed(width as i32 * 4).number(1));
        self.say(Message::new(pool, 1));
        Some(Room { id: buffer, file, at: at as *mut u8, size, width, height, busy: false })
    }
    /// Show a part of a picture. False if the last one was not taken yet: then
    /// `Free` says when.
    pub fn show(&mut self, id: u32, canvas: &Canvas, part: Area) -> bool {
        let Some(mut window) = self.windows.remove(&id) else { return true };
        if window.room.as_ref().is_some_and(|room| room.busy) {
            self.windows.insert(id, window);
            return false;
        }
        let mut part = part.common(&canvas.area());
        if window.room.as_ref().is_none_or(|room| (room.width, room.height) != (canvas.width, canvas.height)) {
            self.leave_room(&mut window);
            window.room = self.make_room(id, canvas.width, canvas.height);
            part = canvas.area();
        }
        if let Some(room) = window.room.as_mut().filter(|_| !part.is_empty()) {
            // SAFETY: `make_room` has mapped so much, and the server only reads it
            // when it is told to.
            let pixels = unsafe { core::slice::from_raw_parts_mut(room.at.cast::<u32>(), room.width * room.height) };
            for y in part.top as usize..part.bottom as usize {
                let row = y * room.width + part.left as usize..y * room.width + part.right as usize;
                pixels[row.clone()].copy_from_slice(&canvas.pixels[row]);
            }
            room.busy = true;
            let buffer = room.id;
            self.say(Message::new(id, 1).number(buffer).signed(0).signed(0));
            self.say(Message::new(id, 9).signed(part.left).signed(part.top).signed(part.width() as i32).signed(part.height() as i32));
            self.say(Message::new(id, 6));
        }
        self.windows.insert(id, window);
        self.send();
        true
    }

    // The clipboard.

    pub fn copy(&mut self, text: &str) {
        if self.device == 0 {
            return;
        }
        self.copied = text.into();
        self.source = self.id(What::Source);
        self.say(Message::new(self.manager, 0).number(self.source));
        self.say(Message::new(self.source, 0).text(TEXT));
        self.say(Message::new(self.device, 1).number(self.source).number(self.serial));
        self.send();
    }
    pub fn paste(&mut self) -> String {
        if self.source != 0 {
            return self.copied.clone();
        }
        let mut ends = [0i32; 2];
        if self.offer == 0 || sys!(293, ends.as_mut_ptr(), 0x8_0000).is_err() {
            return String::new();
        }
        self.output.put_with(Message::new(self.offer, 1).text(TEXT), ends[1]);
        self.send();
        close(ends[1]);
        let (mut all, mut part) = (Vec::new(), [0u8; 1024]);
        while let Ok(count @ 1..) = sys!(0, ends[0], part.as_mut_ptr(), part.len()) {
            all.extend_from_slice(&part[..count as usize]);
        }
        close(ends[0]);
        String::from_utf8_lossy(&all).into_owned()
    }
}
