//! What a Wayland program talks to (ADR-0558): a server for one connection,
//! without the machine. It reads requests, keeps what surfaces show, lays them
//! together as pictures of windows, and tells the program what the person does.
//! Where windows and files come from is `Desk`'s matter.

use alloc::{
    borrow::ToOwned,
    collections::{BTreeMap, VecDeque},
    rc::Rc,
    string::String,
    vec::Vec,
};
use core::cell::Cell;

mod drag;
pub mod keys;
pub mod picture;
mod shell;
mod surface;
pub mod wire;

use drag::Drag;
use keys::Keys;
use picture::Place;
use shell::Positioner;
use surface::{Buffer, Pool, Role, Surface};
use wire::{Input, Message, Output, Words};

/// The most objects a program has; and surfaces.
const OBJECTS: usize = 4096;
const SURFACES: usize = 128;
/// How deep surfaces lie within each other.
const DEEP: usize = 16;

/// What the person does in a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// USB's number, what was written with it, and USB's bits of what is held now.
    Key { key: u16, down: bool, text: [u8; 4], length: u8, held: u8 },
    Pointer(i32, i32),
    /// 0 left, 1 right, 2 middle.
    Button { button: u16, down: bool, at: (i32, i32) },
    /// So many steps towards the person.
    Wheel { steps: i32, at: (i32, i32) },
    Close,
    Size(i32, i32),
    /// With what is held already.
    Focus(bool, u8),
    /// Something of another window is dragged over this one: whether it is files.
    Over { files: bool, at: (i32, i32) },
    /// It was let go here.
    Given { files: bool, at: (i32, i32) },
    Left,
    /// What was dragged out of this window; whether another has it now.
    Ended { given: bool },
}

/// The windows and files a server needs.
pub trait Desk {
    /// An open file, as programs send them.
    type File: Clone;
    type Window;
    /// The end of a pipe that is read.
    type Reader;

    /// The largest window there can be, and so the whole screen for the program.
    fn screen(&self) -> (i32, i32);
    fn size_of(&self, file: &Self::File) -> u64;
    /// Bytes from `at` on; false if they are not all there.
    fn read(&self, file: &Self::File, at: u64, to: &mut [u8]) -> bool;
    /// A file with these bytes that is only read.
    fn file(&mut self, bytes: Vec<u8>) -> Self::File;
    fn pipe(&mut self) -> (Self::Reader, Self::File);
    /// Take what is there; true once nothing more comes.
    fn pull(&mut self, from: &mut Self::Reader, to: &mut Vec<u8>) -> bool;
    /// Write into an open file: how much went, or None if it never will.
    fn push(&mut self, to: &Self::File, bytes: &[u8]) -> Option<usize>;

    /// None: there are no more.
    fn open(&mut self, title: &str, size: (i32, i32)) -> Option<Self::Window>;
    fn title(&mut self, window: &Self::Window, title: &str);
    fn resize(&mut self, window: &Self::Window, size: (i32, i32));
    fn plain(&mut self, window: &Self::Window, place: &Place, colour: u32);
    fn pixels(&mut self, window: &Self::Window, place: &Place, pixels: &[u32]);
    /// What was drawn is to be seen.
    fn show(&mut self, window: &Self::Window);
    fn event(&mut self, window: &Self::Window) -> Option<Event>;
    /// The desktop's clipboard, as far as the person allows it by what they do.
    fn copy(&mut self, window: &Self::Window, text: &str);
    fn paste(&mut self, window: &Self::Window) -> Option<String>;
    /// The person drags this out of the window: a text, or files as a list of addresses.
    fn drag(&mut self, window: &Self::Window, files: bool, text: &str);
    /// What they let go over it, in the same form.
    fn dropped(&mut self, window: &Self::Window, files: bool) -> Option<String>;
}

/// What the program is told it did wrong: the object, a number, and words.
type Wrong = (u32, u32, &'static str);
type Done = Result<(), Wrong>;
/// `wl_display`'s numbers for what is wrong.
const NO_OBJECT: u32 = 0;
const NO_REQUEST: u32 = 1;
const NO_MEMORY: u32 = 2;

#[derive(Clone)]
enum Object<F> {
    Display,
    Registry,
    Compositor,
    Subcompositor,
    Shm,
    Pool(Rc<Pool<F>>),
    Buffer(Rc<Buffer<F>>),
    Callback,
    Region(Vec<(bool, Place)>),
    Surface,
    Subsurface(u32),
    Seat,
    Pointer,
    Keyboard,
    Touch,
    Output,
    WmBase,
    Positioner(Positioner),
    /// These three with their surface.
    XdgSurface(u32),
    Toplevel(u32),
    Popup(u32),
    Decorations,
    Decoration,
    /// The same, as KDE's programs and GTK 3's ask for it.
    Frames,
    Frame,
    DataManager,
    DataDevice,
    /// What kinds it has, and what may be done with it where it is dragged to.
    DataSource(Vec<String>, u32),
    DataOffer(Rc<str>),
    /// Of what is dragged.
    DragOffer,
}

/// The interfaces there are, in the versions this knows.
const GLOBALS: [(&str, u32); 9] = [
    ("wl_compositor", 4),
    ("wl_subcompositor", 1),
    ("wl_shm", 1),
    ("wl_seat", 7),
    ("wl_output", 4),
    ("xdg_wm_base", 4),
    ("zxdg_decoration_manager_v1", 1),
    ("wl_data_device_manager", 3),
    ("org_kde_kwin_server_decoration_manager", 1),
];

/// A text has these names; the first is the one that is asked for.
/// And files that are dragged this.
const FILES: &str = "text/uri-list";
const TEXTS: [&str; 5] = ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "TEXT", "STRING"];
/// As much as the desktop's clipboard holds.
const COPIED: usize = 32 * 1024;

/// The first number for objects the server makes.
const OWN: u32 = 0xff00_0000;

pub struct Server<D: Desk> {
    pub desk: D,
    /// As large as when the program called.
    screen: (i32, i32),
    input: Input,
    files: VecDeque<D::File>,
    pub output: Output<D::File>,
    objects: BTreeMap<u32, (Object<D::File>, u32)>,
    surfaces: BTreeMap<u32, Surface<D>>,
    /// Popups in the order they came.
    popups: Vec<u32>,
    serial: u32,
    own: u32,
    /// Something was wrong: nothing more is read.
    over: bool,
    /// Milliseconds, and when pictures were shown last.
    now: u32,
    shown: u32,
    /// Who waits for the next picture: callbacks.
    frames: Vec<u32>,

    keys: Keys,
    /// The surface with the keyboard, the keys it knows to be down.
    focus: Option<u32>,
    pressed: Vec<u32>,
    /// What the desktop says is held, as USB has it.
    held: u8,
    /// The surface the pointer is over, and how many buttons are down.
    over_surface: Option<u32>,
    pointer: (i32, i32),
    buttons: u32,
    /// Where it was last: the window, and where in it.
    pointer_at: Option<(u32, (i32, i32))>,

    drag: Option<Drag>,

    /// What the program copied; what it still has to tell of it, for the window.
    copied: Option<Rc<str>>,
    source: Option<u32>,
    pulls: Option<(D::Reader, Vec<u8>, u32)>,
    pushes: Vec<(D::File, Rc<str>, usize)>,
    /// What is dragged, for other windows; whether it is files, and the window.
    pulls_drag: Option<(D::Reader, Vec<u8>, bool, u32)>,
    /// Who asked for what is dragged from elsewhere before it was let go.
    waits: Vec<D::File>,
}

impl<D: Desk> Server<D> {
    pub fn new(desk: D) -> Self {
        Self {
            screen: desk.screen(),
            desk,
            input: Input::default(),
            files: VecDeque::new(),
            output: Output::default(),
            objects: BTreeMap::from([(1, (Object::Display, 1))]),
            surfaces: BTreeMap::new(),
            popups: Vec::new(),
            serial: 0,
            own: OWN,
            over: false,
            now: 0,
            shown: 0,
            frames: Vec::new(),
            keys: Keys::default(),
            focus: None,
            pressed: Vec::new(),
            held: 0,
            over_surface: None,
            pointer: (0, 0),
            buttons: 0,
            pointer_at: None,
            drag: None,
            copied: None,
            source: None,
            pulls: None,
            pushes: Vec::new(),
            pulls_drag: None,
            waits: Vec::new(),
        }
    }

    /// Whether the program did something wrong. It is told; then the connection
    /// is to be closed.
    pub fn is_over(&self) -> bool {
        self.over
    }

    /// What the program sent.
    pub fn receive(&mut self, bytes: &[u8], files: impl IntoIterator<Item = D::File>) {
        if self.over {
            return;
        }
        self.input.put(bytes);
        self.files.extend(files);
        loop {
            let done = match self.input.next() {
                Ok(Some((object, code, words))) => self.request(object, code, &mut Words::new(&words)),
                Ok(None) => return,
                Err(()) => Err((1, NO_REQUEST, "no message is so long")),
            };
            if let Err((object, number, words)) = done {
                self.send(Message::new(1, 0).number(object).number(number).text(words));
                self.over = true;
                return;
            }
        }
    }

    /// Something is to be shown, told or carried on with at a later `turn`.
    pub fn is_busy(&self) -> bool {
        !self.over && (!self.frames.is_empty() || self.pulls.is_some() || self.pulls_drag.is_some() || !self.pushes.is_empty() || self.is_changed())
    }

    /// Do what is due at `now`, in milliseconds.
    pub fn turn(&mut self, now: u32) {
        self.now = now;
        if self.over {
            return;
        }
        self.person();
        self.clipboard();
        // As often as anybody sees.
        if now.wrapping_sub(self.shown) >= 16 {
            self.shown = now;
            self.paint();
            for callback in core::mem::take(&mut self.frames) {
                self.answer(callback, now);
            }
        }
    }

    fn send(&mut self, message: Message) {
        self.output.put(message);
    }
    fn next_serial(&mut self) -> u32 {
        self.serial = self.serial.wrapping_add(1);
        self.serial
    }
    /// `wl_callback.done`, with which it is gone.
    fn answer(&mut self, callback: u32, with: u32) {
        if matches!(self.objects.get(&callback), Some((Object::Callback, _))) {
            self.send(Message::new(callback, 0).number(with));
            self.gone(callback);
        }
    }

    /// The program's new object.
    fn add(&mut self, id: u32, object: Object<D::File>, version: u32) -> Done {
        if id == 0 || id >= OWN || self.objects.contains_key(&id) {
            return Err((1, NO_OBJECT, "that is no new object"));
        }
        if self.objects.len() >= OBJECTS {
            return Err((1, NO_MEMORY, "too many objects"));
        }
        self.objects.insert(id, (object, version));
        Ok(())
    }
    /// An object is no more, and the program may use its number again.
    fn gone(&mut self, id: u32) {
        self.objects.remove(&id);
        if id < OWN {
            self.send(Message::new(1, 1).number(id));
        }
    }
    fn surface(&mut self, id: u32) -> Result<&mut Surface<D>, Wrong> {
        self.surfaces.get_mut(&id).ok_or((1, NO_OBJECT, "that is no surface"))
    }
    /// All objects of one kind.
    fn all(&self, is: impl Fn(&Object<D::File>) -> bool) -> Vec<(u32, u32)> {
        self.objects.iter().filter(|(_, (object, _))| is(object)).map(|(&id, &(_, version))| (id, version)).collect()
    }

    fn request(&mut self, id: u32, code: u16, words: &mut Words<'_>) -> Done {
        let Some((object, version)) = self.objects.get(&id).cloned() else { return Err((1, NO_OBJECT, "there is no such object")) };
        let short = |()| (id, NO_REQUEST, "the request is too short");
        let unknown = Err((id, NO_REQUEST, "there is no such request"));
        match (object, code) {
            (Object::Display, 0) => {
                let callback = words.number().map_err(short)?;
                self.add(callback, Object::Callback, 1)?;
                let serial = self.serial;
                self.answer(callback, serial);
            }
            (Object::Display, 1) => {
                let registry = words.number().map_err(short)?;
                self.add(registry, Object::Registry, 1)?;
                for (n, (name, version)) in (1..).zip(GLOBALS) {
                    self.send(Message::new(registry, 0).number(n).text(name).number(version));
                }
            }
            (Object::Registry, 0) => {
                let (n, name) = (words.number().map_err(short)?, words.text().map_err(short)?);
                let (version, new) = (words.number().map_err(short)?, words.number().map_err(short)?);
                let known = (n as usize).checked_sub(1).and_then(|n| GLOBALS.get(n)).filter(|known| Some(known.0) == name.as_deref() && (1..=known.1).contains(&version));
                let Some(&(name, _)) = known else { return Err((id, NO_OBJECT, "that is not there")) };
                self.bind(name, new, version)?;
            }
            (Object::Compositor, 0) => {
                let new = words.number().map_err(short)?;
                if self.surfaces.len() >= SURFACES {
                    return Err((1, NO_MEMORY, "too many surfaces"));
                }
                self.add(new, Object::Surface, version)?;
                self.surfaces.insert(new, Surface::default());
            }
            (Object::Compositor, 1) => self.add(words.number().map_err(short)?, Object::Region(Vec::new()), version)?,
            (Object::Region(_), 0) => self.gone(id),
            (Object::Region(mut all), 1 | 2) => {
                let place = place(words).map_err(short)?;
                if all.len() < OBJECTS {
                    all.push((code == 1, place));
                }
                self.objects.insert(id, (Object::Region(all), version));
            }
            (Object::Shm, 0) => {
                let (new, size) = (words.number().map_err(short)?, words.signed().map_err(short)?);
                let Some(file) = self.files.pop_front() else { return Err((id, 2, "there is no file with it")) };
                let Some(size) = u32::try_from(size).ok().filter(|&size| size != 0) else { return Err((id, 1, "a pool of no size")) };
                if self.desk.size_of(&file) < size.into() {
                    return Err((id, 2, "the file is smaller than the pool"));
                }
                self.add(new, Object::Pool(Rc::new(Pool { file, size: Cell::new(size) })), version)?;
            }
            (Object::Pool(pool), 0) => {
                let new = words.number().map_err(short)?;
                let mut number = || words.signed().map_err(short);
                let [at, width, height, row] = [number()?, number()?, number()?, number()?];
                let kind = words.number().map_err(short)?;
                if kind > 1 {
                    return Err((id, 0, "that kind of picture is not known"));
                }
                let buffer = Buffer::new(pool, [at, width, height, row], kind == 0).ok_or((id, 1, "the picture is not within its pool"))?;
                self.add(new, Object::Buffer(Rc::new(buffer)), version)?;
            }
            // Its buffers go on having it.
            (Object::Pool(_), 1) => self.gone(id),
            (Object::Pool(pool), 2) => {
                let size = words.signed().map_err(short)?;
                let size = u32::try_from(size).ok().filter(|&size| size >= pool.size.get()).ok_or((id, 1, "a pool only grows"))?;
                if self.desk.size_of(&pool.file) < size.into() {
                    return Err((id, 2, "the file is smaller than the pool"));
                }
                pool.size.set(size);
            }
            (Object::Buffer(_), 0) => self.gone(id),
            (Object::Surface, _) => return self.surface_request(id, code, words),
            (Object::Subcompositor, 0) => self.gone(id),
            (Object::Subcompositor, 1) => {
                let [new, surface, parent] = [words.number().map_err(short)?, words.number().map_err(short)?, words.number().map_err(short)?];
                self.lay_within(id, surface, parent)?;
                self.add(new, Object::Subsurface(surface), version)?;
            }
            (Object::Subsurface(surface), _) => return self.subsurface_request(id, surface, code, words),
            (Object::Seat, 0) => {
                let new = words.number().map_err(short)?;
                self.add(new, Object::Pointer, version)?;
                if let Some(surface) = self.over_surface {
                    self.pointer_enters(surface, &[(new, version)]);
                }
            }
            (Object::Seat, 1) => {
                let new = words.number().map_err(short)?;
                self.add(new, Object::Keyboard, version)?;
                self.tell_map(&[(new, version)]);
                if version >= 4 {
                    // Letters a second, and milliseconds before the first: as keyboards do.
                    self.send(Message::new(new, 5).signed(25).signed(500));
                }
                if let Some(surface) = self.focus {
                    self.keyboard_enters(surface, &[(new, version)]);
                }
            }
            (Object::Seat, 2) => self.add(words.number().map_err(short)?, Object::Touch, version)?,
            (Object::Seat, 3) => self.gone(id),
            // What the program wants the pointer to look like: WolfOS has its own.
            (Object::Pointer, 0) => {
                words.number().map_err(short)?;
                let surface = words.number().map_err(short)?;
                if surface != 0 {
                    let role = &mut self.surface(surface)?.role;
                    match role {
                        Role::None | Role::Cursor => *role = Role::Cursor,
                        _ => return Err((id, 0, "the surface is something else")),
                    }
                }
            }
            (Object::Pointer, 1) | (Object::Keyboard | Object::Touch | Object::Output, 0) => self.gone(id),
            (Object::WmBase | Object::Positioner(_) | Object::XdgSurface(_) | Object::Toplevel(_) | Object::Popup(_), _) => {
                return self.shell_request(id, code, words);
            }
            (Object::Decorations | Object::Decoration, 0) => self.gone(id),
            // Windows have WolfOS's frame, and nobody has to draw another.
            (Object::Decorations, 1) => {
                let new = words.number().map_err(short)?;
                self.add(new, Object::Decoration, version)?;
                self.send(Message::new(new, 0).number(2));
            }
            (Object::Decoration, 1 | 2) => self.send(Message::new(id, 0).number(2)),
            (Object::Frames, 0) => {
                let new = words.number().map_err(short)?;
                self.add(new, Object::Frame, version)?;
                self.send(Message::new(new, 0).number(2));
            }
            (Object::Frame, 0) => self.gone(id),
            // One that draws its own is let: told otherwise, GTK asks for ever. The
            // desktop's frame is there all the same.
            (Object::Frame, 1) => {
                let wanted = words.number().map_err(short)?;
                self.send(Message::new(id, 0).number(wanted.min(2)))
            }
            (Object::DataManager, 0) => self.add(words.number().map_err(short)?, Object::DataSource(Vec::new(), 1), version)?,
            (Object::DataManager, 1) => self.add(words.number().map_err(short)?, Object::DataDevice, version)?,
            (Object::DataSource(mut kinds, actions), 0) => {
                let kind = words.text().map_err(short)?.unwrap_or_default();
                if kinds.len() < 64 {
                    kinds.push(kind);
                }
                self.objects.insert(id, (Object::DataSource(kinds, actions), version));
            }
            (Object::DataSource(..), 1) => {
                if self.source == Some(id) {
                    self.source = None;
                }
                self.drag_from_nowhere(id);
                self.gone(id);
            }
            (Object::DataSource(kinds, _), 2) => {
                let actions = words.number().map_err(short)?;
                if actions > 7 {
                    return Err((id, 0, "that can't be done with it"));
                }
                self.objects.insert(id, (Object::DataSource(kinds, actions), version));
            }
            (Object::DataDevice, 0) => {
                let [source, origin, icon] = [words.number().map_err(short)?, words.number().map_err(short)?, words.number().map_err(short)?];
                self.start_drag(id, source, origin, icon)?;
            }
            (Object::DataDevice, 1) => {
                let source = words.number().map_err(short)?;
                self.select(source);
            }
            (Object::DataDevice, 2) => self.gone(id),
            (Object::DataOffer(_), 0 | 3 | 4) => {}
            (Object::DataOffer(text), 1) => {
                words.text().map_err(short)?;
                let file = self.files.pop_front().ok_or((id, NO_REQUEST, "there is no file with it"))?;
                self.pushes.push((file, text, 0));
            }
            (Object::DataOffer(_), 2) => self.gone(id),
            (Object::DragOffer, 0) => {
                words.number().map_err(short)?;
                let kind = words.text().map_err(short)?;
                self.accept(id, kind);
            }
            (Object::DragOffer, 1) => {
                let kind = words.text().map_err(short)?.unwrap_or_default();
                let file = self.files.pop_front().ok_or((id, NO_REQUEST, "there is no file with it"))?;
                self.pass(id, &kind, file);
            }
            (Object::DragOffer, 2) => {
                self.finish(id, false);
                self.gone(id);
            }
            (Object::DragOffer, 3) => self.finish(id, true),
            (Object::DragOffer, 4) => {
                let (actions, best) = (words.number().map_err(short)?, words.number().map_err(short)?);
                self.want(id, actions, best)?;
            }
            _ => return unknown,
        }
        Ok(())
    }

    /// Give the program one of `GLOBALS`.
    fn bind(&mut self, name: &str, new: u32, version: u32) -> Done {
        let object = match name {
            "wl_compositor" => Object::Compositor,
            "wl_subcompositor" => Object::Subcompositor,
            "wl_shm" => Object::Shm,
            "wl_seat" => Object::Seat,
            "wl_output" => Object::Output,
            "xdg_wm_base" => Object::WmBase,
            "zxdg_decoration_manager_v1" => Object::Decorations,
            "org_kde_kwin_server_decoration_manager" => Object::Frames,
            _ => Object::DataManager,
        };
        self.add(new, object, version)?;
        match name {
            "wl_shm" => {
                self.send(Message::new(new, 0).number(0));
                self.send(Message::new(new, 0).number(1));
            }
            "wl_seat" => {
                // A pointer and a keyboard.
                self.send(Message::new(new, 0).number(3));
                if version >= 2 {
                    self.send(Message::new(new, 1).text("seat0"));
                }
            }
            "wl_output" => {
                // As large as if it had 96 pixels to an inch.
                let millimetres = |pixels: i32| pixels * 254 / 960;
                self.send(Message::new(new, 0).signed(0).signed(0).signed(millimetres(self.screen.0)).signed(millimetres(self.screen.1)).signed(0).text("WolfOS").text("Desktop").signed(0));
                self.send(Message::new(new, 1).number(3).signed(self.screen.0).signed(self.screen.1).signed(60_000));
                if version >= 4 {
                    self.send(Message::new(new, 4).text("WOLF-1"));
                    self.send(Message::new(new, 5).text("WolfOS desktop"));
                }
                if version >= 2 {
                    self.send(Message::new(new, 3).signed(1));
                    self.send(Message::new(new, 2));
                }
            }
            // The desktop has the frames.
            "org_kde_kwin_server_decoration_manager" => self.send(Message::new(new, 0).number(2)),
            _ => {}
        }
        Ok(())
    }

    // The clipboard.

    /// `wl_data_device.set_selection`: the program copied something.
    fn select(&mut self, source: u32) {
        if let Some(old) = self.source.take().filter(|&old| old != source) {
            self.send(Message::new(old, 2));
        }
        let Some((Object::DataSource(kinds, _), _)) = self.objects.get(&source) else { return };
        let Some(kind) = TEXTS.into_iter().find(|text| kinds.iter().any(|kind| kind == text)) else { return };
        self.source = Some(source);
        let Some(window) = self.focus.and_then(|surface| self.root(surface)) else { return };
        let (reader, file) = self.desk.pipe();
        self.output.put_with(Message::new(source, 1).text(kind), file);
        self.pulls = Some((reader, Vec::new(), window));
    }

    fn clipboard(&mut self) {
        if let Some((mut reader, mut bytes, window)) = self.pulls.take() {
            let whole = self.desk.pull(&mut reader, &mut bytes);
            if whole || bytes.len() > COPIED {
                // Too much of it is none of it.
                if bytes.len() <= COPIED
                    && let Ok(text) = String::from_utf8(bytes)
                {
                    if let Some(window) = self.surfaces.get(&window).and_then(Surface::window) {
                        self.desk.copy(window, &text);
                    }
                    self.copied = Some(text.into());
                }
            } else {
                self.pulls = Some((reader, bytes, window));
            }
        }
        self.pull_drag();
        let desk = &mut self.desk;
        // Whoever closed theirs wants no more of it.
        self.pushes.retain_mut(|(file, text, done)| match desk.push(file, &text.as_bytes()[*done..]) {
            Some(count) => {
                *done += count;
                *done < text.len()
            }
            None => false,
        });
    }

    /// Tell the program that there is `text` to paste.
    fn offer(&mut self, text: &Rc<str>) {
        for (device, _) in self.all(|object| matches!(object, Object::DataDevice)) {
            let offer = self.own();
            self.objects.insert(offer, (Object::DataOffer(text.clone()), 3));
            self.send(Message::new(device, 0).number(offer));
            for kind in TEXTS {
                self.send(Message::new(offer, 0).text(kind));
            }
            self.send(Message::new(device, 5).number(offer));
        }
    }

    // What the person does.

    fn person(&mut self) {
        let windows: Vec<u32> = self.surfaces.iter().filter(|(_, s)| s.window().is_some()).map(|(&id, _)| id).collect();
        for id in windows {
            // One that is asked for events all the time still lets others be served.
            for _ in 0..64 {
                let Some(window) = self.surfaces.get(&id).and_then(Surface::window) else { break };
                let Some(event) = self.desk.event(window) else { break };
                self.event(id, event);
            }
        }
    }

    fn event(&mut self, window: u32, event: Event) {
        match event {
            Event::Key { key, down, text, length, held } => {
                let text = core::str::from_utf8(text.get(..length.into()).unwrap_or(&[])).unwrap_or("").to_owned();
                self.key(window, key, down, held, &text);
            }
            Event::Pointer(x, y) => self.moves(window, (x, y)),
            Event::Button { button, down, at } => {
                self.moves(window, at);
                self.buttons = if down { self.buttons + 1 } else { self.buttons.saturating_sub(1) };
                if self.is_dragging() {
                    if self.buttons == 0 {
                        self.drop_it();
                        self.moves(window, at);
                    }
                    return;
                }
                let (serial, now) = (self.next_serial(), self.now);
                // BTN_LEFT, BTN_RIGHT, BTN_MIDDLE
                self.tell_pointer(|message| message(3).number(serial).number(now).number(0x110 + u32::from(button.min(2))).number(down.into()), 1);
                if self.buttons == 0 {
                    // It may have been held outside of what it was pressed on.
                    self.moves(window, at);
                }
            }
            Event::Wheel { steps, at } => {
                self.moves(window, at);
                let now = self.now;
                self.tell_pointer_of(5, |message| message(6).number(0));
                self.tell_pointer_of(5, |message| message(8).number(0).signed(steps));
                self.tell_pointer(|message| message(4).number(now).number(0).place(steps.saturating_mul(10)), 1);
            }
            Event::Close => {
                if let Some(toplevel) = self.surfaces.get(&window).and_then(|s| s.toplevel()) {
                    self.send(Message::new(toplevel, 1));
                }
            }
            Event::Over { files, at } => self.drag_from_elsewhere(window, files, at),
            Event::Given { files, at } => {
                self.drag_from_elsewhere(window, files, at);
                self.drop_from_elsewhere(window, files);
            }
            Event::Left => self.drag_went(window),
            Event::Ended { given } => self.drag_ended(window, given),
            Event::Size(width, height) => self.resized(window, (width, height)),
            Event::Focus(on, held) => {
                self.held = held;
                self.focused(window, on);
            }
        }
    }

    fn focused(&mut self, window: u32, on: bool) {
        self.set_active(window, on);
        if on {
            self.focus_on(Some(window));
        } else {
            if self.focus.and_then(|surface| self.root(surface)) == Some(window) {
                self.focus_on(None);
            }
            self.dismiss(window);
            if self.drags_in(window) {
                self.buttons = 0;
                self.end_drag();
            }
            if self.over_surface.and_then(|surface| self.root(surface)) == Some(window) {
                self.buttons = 0;
                self.pointer_at = None;
                self.over(None);
            }
        }
    }
    /// The keyboard goes to another surface, or to none.
    fn focus_on(&mut self, surface: Option<u32>) {
        if self.focus == surface {
            return;
        }
        let boards = self.all(|object| matches!(object, Object::Keyboard));
        if let Some(old) = self.focus.take() {
            let serial = self.next_serial();
            for &(board, _) in &boards {
                self.send(Message::new(board, 2).number(serial).number(old));
            }
        }
        self.focus = surface;
        if let Some(surface) = surface {
            // Of what was pressed elsewhere only what is held counts here.
            self.pressed.clear();
            self.keys.hold(self.held);
            if let Some(text) = self.copied.clone() {
                self.offer(&text);
            }
            self.keyboard_enters(surface, &boards);
        }
    }
    fn keyboard_enters(&mut self, surface: u32, boards: &[(u32, u32)]) {
        let serial = self.next_serial();
        for &(board, _) in boards {
            let message = Message::new(board, 1).number(serial).number(surface).numbers(&self.pressed);
            self.send(message);
        }
        self.tell_held(boards);
    }
    fn tell_held(&mut self, boards: &[(u32, u32)]) {
        let serial = self.next_serial();
        for &(board, _) in boards {
            let message = Message::new(board, 4).number(serial).number(self.keys.down).number(0).number(self.keys.on).number(0);
            self.send(message);
        }
    }
    fn tell_map(&mut self, boards: &[(u32, u32)]) {
        let map = self.keys.map().into_bytes();
        let size = map.len() as u32;
        let file = self.desk.file(map);
        for &(board, _) in boards {
            self.output.put_with(Message::new(board, 0).number(1).number(size), file.clone());
        }
    }
    fn key(&mut self, window: u32, key: u16, down: bool, held: u8, text: &str) {
        self.held = held;
        let number = keys::linux(key);
        if number == 0 || down == self.pressed.contains(&number) {
            // Programs repeat what is held themselves. One that went down in another
            // window may still have been held until now.
            let before = self.keys.down;
            self.keys.hold(held);
            if self.focus.is_some() && self.keys.down != before {
                let boards = self.all(|object| matches!(object, Object::Keyboard));
                self.tell_held(&boards);
            }
            return;
        }
        if down && key == 0x29 && self.is_dragging() {
            // Esc: the person thought better of it.
            return self.end_drag();
        }
        // The news of its focus may still wait behind another window's.
        if self.focus.is_none() || down && self.focus.and_then(|surface| self.root(surface)) != Some(window) {
            self.focus_on(Some(window));
        }
        let boards = self.all(|object| matches!(object, Object::Keyboard));
        let (map, held) = self.keys.press(key, down, held, text);
        if map {
            self.tell_map(&boards);
        }
        if down {
            self.pressed.push(number);
            // V, or Insert with Shift: now it may be asked for.
            let pastes = key == 0x19 && self.keys.down & keys::held::CONTROL != 0 || key == 0x49 && self.keys.down & keys::held::SHIFT != 0;
            if pastes
                && let Some(window) = self.surfaces.get(&window).and_then(Surface::window)
                && let Some(text) = self.desk.paste(window)
            {
                let text = Rc::from(text);
                self.offer(&text);
                self.copied = Some(text);
            }
        } else {
            self.pressed.retain(|&n| n != number);
        }
        let (serial, now) = (self.next_serial(), self.now);
        for &(board, _) in &boards {
            self.send(Message::new(board, 3).number(serial).number(now).number(number).number(down.into()));
        }
        if map || held {
            self.tell_held(&boards);
        }
        self.choose();
    }

    /// Tell every pointer something about the surface it is over: `count`
    /// things, which belong together.
    fn tell_pointer(&mut self, what: impl Fn(&dyn Fn(u16) -> Message) -> Message, since: u32) {
        self.tell_pointer_of(since, what);
        self.tell_pointer_of(5, |message| message(5));
    }
    fn tell_pointer_of(&mut self, since: u32, what: impl Fn(&dyn Fn(u16) -> Message) -> Message) {
        if self.over_surface.is_some() {
            for (pointer, _) in self.all(|object| matches!(object, Object::Pointer)).into_iter().filter(|&(_, version)| version >= since) {
                self.send(what(&|code| Message::new(pointer, code)));
            }
        }
    }
    /// The pointer is over another surface, or none.
    fn over(&mut self, surface: Option<u32>) {
        if self.over_surface == surface {
            return;
        }
        if let Some(old) = self.over_surface {
            let serial = self.next_serial();
            self.tell_pointer(|message| message(1).number(serial).number(old), 1);
        }
        self.over_surface = surface;
        if let Some(surface) = surface {
            let pointers = self.all(|object| matches!(object, Object::Pointer));
            self.pointer_enters(surface, &pointers);
        }
    }
    fn pointer_enters(&mut self, surface: u32, pointers: &[(u32, u32)]) {
        let (x, y) = self.pointer;
        let serial = self.next_serial();
        for &(pointer, version) in pointers {
            self.send(Message::new(pointer, 0).number(serial).number(surface).place(x).place(y));
            if version >= 5 {
                self.send(Message::new(pointer, 5));
            }
        }
    }
    /// The pointer is at a place of a window.
    fn moves(&mut self, window: u32, at: (i32, i32)) {
        if self.is_dragging() {
            if self.drag.as_ref().is_some_and(|drag| drag.window == window) {
                self.drag_to(at);
            }
            return;
        }
        self.pointer_at = Some((window, at));
        // Whoever a button was pressed on has the pointer until none is.
        let found = match self.over_surface.filter(|_| self.buttons != 0) {
            Some(surface) => self.origin(surface).map(|(_, x, y)| (surface, (at.0 - x, at.1 - y))),
            None => self.surface_at(window, at),
        };
        let Some((surface, place)) = found else { return self.over(None) };
        let before = core::mem::replace(&mut self.pointer, place);
        if self.over_surface != Some(surface) {
            self.over(Some(surface));
        } else if before != place {
            let now = self.now;
            self.tell_pointer(|message| message(2).number(now).place(place.0).place(place.1), 1);
        }
    }
}

fn place(words: &mut Words<'_>) -> Result<Place, ()> {
    Ok(Place::new(words.signed()?, words.signed()?, words.signed()?, words.signed()?))
}

#[cfg(test)]
mod tests;
