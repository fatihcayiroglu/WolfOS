//! Open files by their numbers, and the calls about them.

use alloc::{rc::Rc, string::String, vec, vec::Vec};
use core::cell::{Cell, RefCell};

use crate::{
    shared::Source,
    event::{Noted, Timer, Watch},
    family,
    files::{self, Body, How, What},
    folder::Folder,
    linux::{Answer, Linux, Stop},
    pipe::{Pipe, Reader, WHOLE, Writer},
    process::{Out, Way},
    socket::Socket,
    terminal,
    thread::{FOREVER, Wait, soon},
};
use wolfos_linuxabi::{
    PAGE,
    errno::*,
    family::{Board, Moved},
    path::{self, Device, Place},
    record::{self, About},
    signal::{self, Why},
};

pub mod flag {
    pub const WRONLY: u64 = 1;
    pub const RDWR: u64 = 2;
    pub const CREAT: u64 = 0o100;
    pub const EXCL: u64 = 0o200;
    pub const TRUNC: u64 = 0o1000;
    pub const APPEND: u64 = 0o2000;
    pub const NONBLOCK: u64 = 0o4000;
    pub const DIRECTORY: u64 = 0o200_000;
    pub const NOFOLLOW: u64 = 0o400_000;
    pub const CLOEXEC: u64 = 0o2_000_000;
    pub const PATH: u64 = 0o10_000_000;
    // Of `fstatat` and those like it.
    pub const SYMLINK_NOFOLLOW: u64 = 0x100;
    pub const EMPTY_PATH: u64 = 0x1000;
}

pub enum Kind {
    Device(Device),
    File(Rc<Body>),
    Folder(RefCell<Folder>),
    Reads(Reader),
    Writes(Writer),
    /// `eventfd`: a number, and whether it is taken by ones.
    Count(Cell<u64>, bool),
    Socket(Rc<Socket>),
    Timer(Timer),
    /// `epoll`
    Watch(Watch),
    /// `inotify`
    Notes(Noted),
}

/// What `open` gave: shared by all numbers that were made from it.
pub struct Open {
    pub kind: Kind,
    pub full: String,
    pub flags: Cell<u64>,
    at: Cell<u64>,
    /// Which of the family's places it is at, once other processes have it too.
    place: Cell<Option<usize>>,
    /// How often it was read and written, or that was tried.
    pub used: [Cell<u64>; 2],
}

impl Drop for Open {
    fn drop(&mut self) {
        if let (Some(place), Some(board)) = (self.place.get(), family::board()) {
            board.leave_place(place);
        }
    }
}

impl Open {
    pub fn new(kind: Kind, full: &str, flags: u64) -> Rc<Self> {
        Rc::new(Self { kind, full: full.into(), flags: Cell::new(flags), at: Cell::new(0), place: Cell::new(None), used: [const { Cell::new(0) }; 2] })
    }
    fn at(&self) -> u64 {
        match (self.place.get(), family::board()) {
            (Some(place), Some(board)) => board.at(place),
            _ => self.at.get(),
        }
    }
    fn set_at(&self, at: u64) {
        match (self.place.get(), family::board()) {
            (Some(place), Some(board)) => board.set_at(place, at),
            _ => self.at.set(at),
        }
    }
    fn reads(&self) -> bool {
        self.flags.get() & (3 | flag::PATH) != flag::WRONLY && self.flags.get() & flag::PATH == 0
    }
    fn writes(&self) -> bool {
        self.flags.get() & 3 != 0 && self.flags.get() & flag::PATH == 0
    }
    /// One more try to read, or to write.
    fn use_(&self, writes: bool) {
        let used = &self.used[usize::from(writes)];
        used.set(used.get() + 1);
    }
    /// When it is looked at again (`Wait`).
    pub fn looks(&self) -> u64 {
        let outside = match &self.kind {
            Kind::Reads(pipe) => pipe.shared().is_some(),
            Kind::Writes(pipe) => pipe.shared().is_some(),
            Kind::Socket(socket) => return socket.looks(),
            Kind::Timer(timer) => return timer.rings(),
            Kind::Device(Device::Terminal) => terminal::is_there(),
            Kind::Watch(watch) => return watch.looks(),
            Kind::Notes(noted) => return noted.looks(),
            _ => false,
        };
        if outside { soon() } else { FOREVER }
    }
    /// It changes when something new came.
    pub fn came(&self) -> u64 {
        match &self.kind {
            Kind::Reads(pipe) => pipe.came(),
            Kind::Count(..) => self.used[1].get(),
            Kind::Socket(socket) => socket.came(),
            Kind::Timer(timer) => timer.rung(),
            Kind::Device(Device::Terminal) => terminal::came(self),
            Kind::Notes(noted) => noted.came(),
            _ => 0,
        }
    }
    /// What `poll` says of it.
    pub fn ready(&self) -> u16 {
        match &self.kind {
            Kind::Reads(pipe) => match pipe.state() {
                (held, _, writes) => (if held == 0 { 0 } else { IN }) | if writes { 0 } else { HUP },
            },
            Kind::Writes(pipe) => match pipe.state() {
                (_, false, _) => OUT | ERR,
                (held, ..) => if held + WHOLE <= pipe.room() { OUT } else { 0 },
            },
            Kind::Count(count, _) => if count.get() != 0 { IN | OUT } else { OUT },
            Kind::Socket(socket) => socket.ready(),
            Kind::Timer(timer) => if timer.rung() != 0 { IN } else { 0 },
            Kind::Watch(watch) => if watch.is_ready() { IN } else { 0 },
            Kind::Notes(noted) => if noted.held() != 0 { IN } else { 0 },
            Kind::Device(Device::Terminal) => if terminal::is_ready() { IN | OUT } else { OUT },
            _ => IN | OUT,
        }
    }
}

#[derive(Clone)]
struct Entry {
    open: Rc<Open>,
    /// It is closed when another program takes this one's place.
    closes: bool,
}

/// What `poll` and `epoll` tell; both have the same bits.
pub const IN: u16 = 1;
pub const OUT: u16 = 4;
pub const ERR: u16 = 8;
pub const HUP: u16 = 16;
pub const RDHUP: u16 = 0x2000;

/// How large the collection of fonts is; 0 if WolfOS started without.
fn fonts_size() -> u64 {
    wolfos::fonts_size().unwrap_or(0)
}

pub struct Table(Vec<Option<Entry>>);
pub const MOST: usize = 1024;

/// What a kind is called for a process that is a copy.
const TIMER: u64 = 6;
const WATCH: u64 = 7;
const NOTES: u64 = 8;
const SOCKET: u64 = 9;

impl Table {
    pub fn new() -> Self {
        let one = |flags| Some(Entry { open: Open::new(Kind::Device(Device::Terminal), "/dev/tty", flags), closes: false });
        if terminal::is_there() {
            // As in Linux: one, that can be read and written by any of the three.
            let one = one(flag::RDWR);
            return Self(vec![one.clone(), one.clone(), one]);
        }
        Self(vec![one(0), one(flag::WRONLY), one(flag::WRONLY)])
    }
    pub fn get(&self, number: u64) -> Result<Rc<Open>, u64> {
        // Only the lower half counts: C has them as `int`.
        Ok(self.entry(number)?.open.clone())
    }
    fn entry(&self, number: u64) -> Result<&Entry, u64> {
        self.0.get(number as u32 as usize).and_then(Option::as_ref).ok_or(EBADF)
    }
    /// The lowest free number from `from` on.
    pub fn add(&mut self, open: Rc<Open>, closes: bool, from: usize) -> Result<u64, u64> {
        let at = (from..MOST).find(|&n| self.0.get(n).is_none_or(Option::is_none)).ok_or(EMFILE)?;
        self.set(at, Some(Entry { open, closes }));
        Ok(at as u64)
    }
    fn set(&mut self, at: usize, entry: Option<Entry>) {
        if at >= self.0.len() {
            self.0.resize(at + 1, None);
        }
        self.0[at] = entry;
    }
    /// Everything is closed.
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// What is open, each once.
    fn opens(&self) -> Vec<Rc<Open>> {
        let mut all: Vec<Rc<Open>> = Vec::new();
        for entry in self.0.iter().flatten() {
            if !all.iter().any(|open| Rc::ptr_eq(open, &entry.open)) {
                all.push(entry.open.clone());
            }
        }
        all
    }
    pub fn bodies(&self) -> impl Iterator<Item = Rc<Body>> {
        self.opens().into_iter().filter_map(|open| if let Kind::File(body) = &open.kind { Some(body.clone()) } else { None })
    }
    /// Have all of it so that another process can have it too.
    pub fn share(&self, board: &Board<'_>) -> Result<(), u64> {
        for open in self.opens() {
            match &open.kind {
                Kind::Reads(pipe) => pipe.share(board)?,
                Kind::Writes(pipe) => pipe.share(board)?,
                Kind::Socket(socket) => socket.share(board)?,
                Kind::File(_) if open.place.get().is_none() => open.place.set(Some(board.place(open.at.get()).ok_or(EAGAIN)?)),
                _ => {}
            }
        }
        Ok(())
    }
    /// Member `to` has it too from now on.
    pub fn lend(&self, board: &Board<'_>, to: usize) {
        for open in self.opens() {
            let (reads, writes) = match &open.kind {
                Kind::Reads(pipe) => (pipe.shared(), None),
                Kind::Writes(pipe) => (None, pipe.shared()),
                Kind::Socket(socket) => socket.pipes(),
                _ => (None, None),
            };
            if let Some(n) = reads {
                board.lend_pipe(n, to, true, false);
            }
            if let Some(n) = writes {
                board.lend_pipe(n, to, false, true);
            }
            if let Some(place) = open.place.get() {
                board.lend_place(place, to);
            }
        }
    }
    /// The same table for a process that is a copy; `which` tells the files.
    pub fn show(&self, out: &mut Out<'_>, which: impl Fn(&Rc<Body>) -> u64) -> Result<(), u64> {
        let opens = self.opens();
        out.number(opens.len() as u64)?;
        for open in &opens {
            let (kind, a, b) = match &open.kind {
                Kind::Device(_) => (0, 0, 0),
                Kind::File(body) => (1, which(body), open.place.get().unwrap_or(0) as u64),
                Kind::Folder(_) => (2, 0, 0),
                Kind::Reads(pipe) => (3, pipe.shared().unwrap_or(0) as u64, 0),
                Kind::Writes(pipe) => (4, pipe.shared().unwrap_or(0) as u64, 0),
                Kind::Count(count, ones) => (5, count.get(), u64::from(*ones)),
                Kind::Socket(socket) => match socket.pipes() {
                    (reads, writes) => (SOCKET + socket.what(), reads.map_or(0, |n| n as u64 + 1), writes.map_or(0, |n| n as u64 + 1)),
                },
                Kind::Timer(timer) => match timer.numbers() {
                    (next, every) => (TIMER, next, every),
                },
                Kind::Watch(_) => (WATCH, 0, 0),
                Kind::Notes(_) => (NOTES, 0, 0),
            };
            out.text(&open.full)?;
            for number in [kind, a, b, open.flags.get(), open.at.get()] {
                out.number(number)?;
            }
        }
        out.number(self.0.len() as u64)?;
        for entry in &self.0 {
            let at = entry.as_ref().and_then(|e| Some((opens.iter().position(|open| Rc::ptr_eq(open, &e.open))?, e.closes)));
            out.number(at.map_or(0, |(at, closes)| (at as u64 + 1) << 1 | u64::from(closes)))?;
        }
        for open in &opens {
            match &open.kind {
                Kind::Watch(watch) => watch.show(out, |other| opens.iter().position(|open| Rc::ptr_eq(open, other)))?,
                Kind::Notes(noted) => noted.show(out)?,
                _ => {}
            }
        }
        Ok(())
    }
    pub fn shown(way: &mut impl Way, body: impl Fn(u64) -> Option<Rc<Body>>) -> Result<Self, u64> {
        let (mut opens, mut pipes) = (Vec::new(), Vec::<Rc<Pipe>>::new());
        let mut pipe = |n: u64| {
            let n = n as usize;
            if let Some(pipe) = pipes.iter().find(|pipe| pipe.shared() == Some(n)) {
                return pipe.clone();
            }
            let pipe = Pipe::of_family(n);
            pipes.push(pipe.clone());
            pipe
        };
        for _ in 0..way.number(0)? {
            let full = way.text("")?;
            let [kind, a, b, flags, at] = [way.number(0)?, way.number(0)?, way.number(0)?, way.number(0)?, way.number(0)?];
            let kind = match (kind, path::place(&full)) {
                (0, Some(Place::Device(device))) => Kind::Device(device),
                (1, _) => Kind::File(body(a).ok_or(EINVAL)?),
                (2, _) => Kind::Folder(RefCell::default()),
                (3, _) => Kind::Reads(Reader::new(pipe(a))),
                (4, _) => Kind::Writes(Writer::new(pipe(a))),
                (5, _) => Kind::Count(Cell::new(a), b != 0),
                (TIMER, _) => Kind::Timer(Timer::of(a, b)),
                (WATCH, _) => Kind::Watch(Watch::default()),
                (NOTES, _) => Kind::Notes(Noted::default()),
                (SOCKET.., _) => {
                    let (reads, writes) = (a.checked_sub(1).map(|n| Reader::new(pipe(n))), b.checked_sub(1).map(|n| Writer::new(pipe(n))));
                    Kind::Socket(Rc::new(Socket::copied(kind - SOCKET, reads, writes)))
                }
                _ => return Err(EINVAL),
            };
            let open = Open::new(kind, &full, flags);
            open.at.set(at);
            if matches!(open.kind, Kind::File(_)) {
                open.place.set(Some(b as usize));
            }
            opens.push(open);
        }
        let count = way.number(0)?;
        if count > MOST as u64 {
            return Err(EINVAL);
        }
        let mut entries = Vec::new();
        for _ in 0..count {
            let at = way.number(0)?;
            entries.push(((at >> 1) as usize).checked_sub(1).and_then(|n| opens.get(n)).map(|open| Entry { open: open.clone(), closes: at & 1 != 0 }));
        }
        for open in &opens {
            match &open.kind {
                Kind::Watch(watch) => watch.shown(way, &opens)?,
                Kind::Notes(noted) => noted.shown(way)?,
                _ => {}
            }
        }
        Ok(Self(entries))
    }

    pub fn close_for_program(&mut self) {
        self.0.iter_mut().filter(|e| e.as_ref().is_some_and(|e| e.closes)).for_each(|e| *e = None);
    }
}

/// How much is typed and read at once at the most.
pub const MOST_AT_ONCE: usize = 1024;
const HERE: i32 = -100;
/// How much one call reads or writes.
pub const PART: u64 = 1 << 20;

/// Out of a folder that a link goes to is not out of where the link is.
fn joined(here: &str, text: &str) -> Result<String, u64> {
    if text.split('/').any(|part| part == "..") { files::follow(here, text, false) } else { Ok(path::full(here, text)) }
}

impl Linux {
    /// A path the program gave with the folder it is in, without links in it; the `last`
    /// one stays if it is meant itself.
    pub fn real_path(&mut self, folder: u64, at: u64, last: bool) -> Result<String, u64> {
        let text = self.text(at)?;
        let full = if text.is_empty() { Err(ENOENT) } else { self.within(folder, &text) }?;
        files::follow("/", &full, last || text.ends_with('/'))
    }
    fn within(&mut self, folder: u64, text: &str) -> Result<String, u64> {
        if text.starts_with('/') || folder as i32 == HERE {
            return joined(&self.here, text);
        }
        let open = self.table.get(folder)?;
        if !matches!(open.kind, Kind::Folder(_)) {
            return Err(ENOTDIR);
        }
        joined(&open.full, text)
    }

    pub fn open(&mut self, folder: u64, at: u64, flags: u64) -> Answer {
        let text = self.text(at)?;
        if text.is_empty() {
            return Err(ENOENT.into());
        }
        let mut full = self.within(folder, &text)?;
        if text.ends_with('/') {
            full = files::follow("/", &full, true)?;
        }
        let how = How { writes: flags & 3 != 0, makes: flags & flag::CREAT != 0, new: flags & flag::EXCL != 0, empties: flags & flag::TRUNC != 0 };
        if text.ends_with('/') && !files::is_folder(&full) {
            return Err(if files::is_file(&full) { ENOTDIR } else if how.makes { EISDIR } else { ENOENT }.into());
        }
        let (what, full) = files::open_found(&full, how, flags & flag::NOFOLLOW != 0)?;
        let kind = match what {
            What::File(_) | What::Device(_) | What::Told(_) if flags & flag::DIRECTORY != 0 => return Err(ENOTDIR.into()),
            What::File(body) => Kind::File(body),
            What::Told(told) => Kind::File(files::nameless(self.told(told))),
            What::Device(device) => Kind::Device(device),
            What::Folder => Kind::Folder(RefCell::default()),
        };
        let keeps = flags & (3 | flag::APPEND | flag::NONBLOCK | flag::PATH | flag::DIRECTORY);
        Ok(self.table.add(Open::new(kind, &full, keeps), flags & flag::CLOEXEC != 0, 0)?)
    }

    pub fn close(&mut self, number: u64) -> Answer {
        self.table.entry(number)?;
        let at = number as u32 as usize;
        let Some(entry) = self.table.0[at].take() else { return Err(EBADF.into()) };
        // The last one saves it, and whoever closes learns if that failed.
        let saved = if let Kind::File(body) = &entry.open.kind
            && Rc::strong_count(&entry.open) == 1
            && entry.open.writes()
        {
            body.save()
        } else {
            Ok(())
        };
        drop(entry);
        // The other end of a pipe may see that this one is gone.
        self.news();
        saved?;
        Ok(0)
    }

    /// Read from an open file into `to`; the position moves unless `place`
    /// says where.
    fn read_open(&mut self, open: &Open, to: &mut [u8], place: Option<u64>) -> Answer {
        if !open.reads() {
            return Err(EBADF.into());
        }
        open.use_(false);
        match &open.kind {
            Kind::Device(Device::Terminal) => self.read_terminal(open, to),
            Kind::Device(Device::Null) => Ok(0),
            Kind::Device(Device::Zero | Device::Full) => {
                to.fill(0);
                Ok(to.len() as u64)
            }
            Kind::Device(Device::Random) => {
                wolfos::random(to).map_err(|_| EIO)?;
                Ok(to.len() as u64)
            }
            Kind::Device(Device::Fonts) => {
                let at = place.unwrap_or_else(|| open.at());
                let left = fonts_size().saturating_sub(at);
                let most = to.len().min(left as usize);
                let mut count = 0;
                while count < most {
                    match wolfos::fonts(at + count as u64, &mut to[count..most]) {
                        Ok(0) | Err(_) => return Err(EIO.into()),
                        Ok(now) => count += now,
                    }
                }
                if place.is_none() {
                    open.set_at(at + count as u64);
                }
                Ok(count as u64)
            }
            Kind::File(body) => {
                body.settle(false)?;
                let at = place.unwrap_or_else(|| open.at());
                let count = body.read(at, to)? as u64;
                if place.is_none() {
                    open.set_at(at + count);
                }
                Ok(count)
            }
            Kind::Folder(_) => Err(EISDIR.into()),
            _ if place.is_some() => Err(ESPIPE.into()),
            Kind::Reads(pipe) => {
                if to.is_empty() {
                    return Ok(0);
                }
                match pipe.read(to) {
                    Moved::Bytes(count) => {
                        self.pipe_news(pipe);
                        Ok(count as u64)
                    }
                    Moved::Alone => Ok(0),
                    Moved::Later => self.not_yet(open),
                }
            }
            Kind::Count(count, ones) => {
                let to = to.first_chunk_mut::<8>().ok_or(EINVAL)?;
                if count.get() == 0 {
                    return self.not_yet(open);
                }
                let taken = if *ones { 1 } else { count.get() };
                count.set(count.get() - taken);
                *to = taken.to_le_bytes();
                self.news();
                Ok(8)
            }
            Kind::Socket(socket) => self.receive(open, socket, to, 0).map(|(count, _)| count),
            Kind::Timer(timer) => {
                let to = to.first_chunk_mut::<8>().ok_or(EINVAL)?;
                match timer.take() {
                    0 => self.not_yet(open),
                    count => {
                        *to = count.to_le_bytes();
                        Ok(8)
                    }
                }
            }
            Kind::Notes(noted) => match noted.read(to)? {
                0 => self.not_yet(open),
                count => Ok(count as u64),
            },
            Kind::Watch(_) => Err(EINVAL.into()),
            Kind::Writes(_) => Err(EBADF.into()),
        }
    }

    fn write_open(&mut self, open: &Open, from: &[u8], place: Option<u64>) -> Answer {
        if !open.writes() {
            return Err(EBADF.into());
        }
        open.use_(true);
        match &open.kind {
            Kind::Device(Device::Terminal) => {
                terminal::say(from);
                Ok(from.len() as u64)
            }
            Kind::Device(Device::Full) => Err(ENOSPC.into()),
            // Nobody can add a font for others.
            Kind::Device(Device::Fonts) => Err(EACCES.into()),
            Kind::Device(_) => Ok(from.len() as u64),
            Kind::File(body) => {
                // Where others left it is known when it is this one's turn.
                body.settle(true)?;
                let at = if open.flags.get() & flag::APPEND != 0 { body.size() } else { place.unwrap_or_else(|| open.at()) };
                body.write(at, from)?;
                if place.is_none() {
                    open.set_at(at + from.len() as u64);
                }
                Ok(from.len() as u64)
            }
            _ if place.is_some() => Err(ESPIPE.into()),
            Kind::Writes(pipe) => {
                match pipe.write(from) {
                    Moved::Bytes(count) => {
                        self.pipe_news(pipe);
                        Ok(count as u64)
                    }
                    Moved::Later => self.not_yet(open),
                    Moved::Alone => {
                        let id = self.running;
                        self.send(Some(id), Why { signal: signal::PIPE, ..Why::default() })?;
                        Err(EPIPE.into())
                    }
                }
            }
            Kind::Count(count, _) => {
                let more = u64::from_le_bytes(*from.first_chunk::<8>().ok_or(EINVAL)?);
                match count.get().checked_add(more) {
                    _ if more == u64::MAX => Err(EINVAL.into()),
                    Some(sum) if sum < u64::MAX => {
                        count.set(sum);
                        self.news();
                        Ok(8)
                    }
                    _ => self.not_yet(open),
                }
            }
            Kind::Socket(socket) => self.transmit(open, socket, from, 0),
            Kind::Timer(_) | Kind::Watch(_) => Err(EINVAL.into()),
            Kind::Folder(_) | Kind::Reads(_) | Kind::Notes(_) => Err(EBADF.into()),
        }
    }

    /// Nothing can be done with it now: wait for another thread, if the
    /// program does.
    pub fn not_yet(&mut self, open: &Open) -> Answer {
        if open.flags.get() & flag::NONBLOCK != 0 {
            return Err(EAGAIN.into());
        }
        self.me().woken = false;
        Err(Stop::Wait(Wait { until: self.until(None), looks: open.looks() }))
    }
    pub fn pipe_news(&mut self, pipe: &Pipe) {
        self.news();
        if pipe.shared().is_some() {
            family::tell();
        }
    }
    /// Something changed that a thread may wait for.
    pub fn news(&mut self) {
        let id = self.running;
        // Who waits for a futex is only woken by name.
        self.threads.iter_mut().filter(|t| t.id != id && t.call.is_some_and(|c| c.number != 202)).for_each(|t| t.woken = true);
    }
    /// The same when it was no thread that changed it.
    pub fn wake_all(&mut self) {
        self.threads.iter_mut().filter(|t| t.wait.is_some() && t.call.is_some_and(|c| c.number != 202)).for_each(|t| t.woken = true);
    }

    pub fn read(&mut self, number: u64, at: u64, length: u64, place: Option<u64>) -> Answer {
        let open = self.table.get(number)?;
        if place.is_some_and(|p| p > i64::MAX as u64) {
            return Err(EINVAL.into());
        }
        let to = self.room(at, length.min(PART))?;
        self.read_open(&open, to, place)
    }
    pub fn write(&mut self, number: u64, at: u64, length: u64, place: Option<u64>) -> Answer {
        let open = self.table.get(number)?;
        if place.is_some_and(|p| p > i64::MAX as u64) {
            return Err(EINVAL.into());
        }
        let from = self.bytes(at, length.min(PART))?;
        self.write_open(&open, from, place)
    }

    /// `readv`, `writev` and with a place `preadv` and `pwritev`.
    pub fn vector(&mut self, number: u64, list: u64, count: u64, place: Option<u64>, writes: bool) -> Answer {
        if count > 1024 {
            return Err(EINVAL.into());
        }
        let (mut done, mut place) = (0, place);
        for n in 0..count {
            let [at, length] = self.get::<[u64; 2]>(list + n * 16)?;
            if length == 0 {
                continue;
            }
            let answer = if writes { self.write(number, at, length, place) } else { self.read(number, at, length, place) };
            let part = match answer {
                Ok(part) => part,
                // What was done before counts.
                Err(_) if done != 0 => break,
                stop => return stop,
            };
            done += part;
            place = place.map(|p| p + part);
            if part < length {
                break;
            }
        }
        if count == 0 {
            self.table.get(number)?;
        }
        Ok(done)
    }

    pub fn seek(&mut self, number: u64, offset: i64, whence: u64) -> Answer {
        let open = self.table.get(number)?;
        let size = match &open.kind {
            Kind::File(body) => body.size(),
            Kind::Folder(_) => 0,
            Kind::Device(Device::Fonts) => fonts_size(),
            Kind::Device(device) if *device != Device::Terminal => return Ok(0),
            _ => return Err(ESPIPE.into()),
        };
        let from = match whence {
            0 => 0,
            1 => open.at(),
            2 => size,
            // DATA, HOLE: files here have no holes but for the one at the end.
            3 | 4 if (0..size as i64).contains(&offset) => {
                let at = if whence == 3 { offset as u64 } else { size };
                open.set_at(at);
                return Ok(at);
            }
            3 | 4 => return Err(Stop::Errno(6)),
            _ => return Err(EINVAL.into()),
        };
        let at = (from as i64).checked_add(offset).filter(|&at| at >= 0).ok_or(EINVAL)? as u64;
        open.set_at(at);
        Ok(at)
    }

    pub fn about(&mut self, number: u64) -> Result<About, u64> {
        let open = self.table.get(number)?;
        Ok(match &open.kind {
            Kind::File(body) => About { size: body.size(), date: body.date(), ..files::about(&open.full).unwrap_or(About { number: path::number(&open.full), mode: record::FILE | 0o600, ..About::default() }) },
            Kind::Reads(_) | Kind::Writes(_) => About { number: 1, mode: record::PIPE | 0o600, ..About::default() },
            Kind::Count(..) | Kind::Timer(_) | Kind::Watch(_) | Kind::Notes(_) => About { number: 2, mode: 0o600, ..About::default() },
            Kind::Socket(_) => About { number: 3, mode: record::SOCKET | 0o777, ..About::default() },
            _ => files::about(&open.full)?,
        })
    }
    /// What is at a path, or with an empty one, if `may_be_empty`, the file.
    pub fn about_at(&mut self, folder: u64, at: u64, flags: u64) -> Result<About, u64> {
        let may_be_empty = flags & flag::EMPTY_PATH != 0;
        let text = if at == 0 { String::new() } else { self.text(at)? };
        if text.is_empty() {
            return if !may_be_empty {
                Err(ENOENT)
            } else if folder as i32 == HERE {
                files::about(&self.here)
            } else {
                self.about(folder)
            };
        }
        let full = self.within(folder, &text)?;
        let about = files::found(&full, flags & flag::SYMLINK_NOFOLLOW == 0 || text.ends_with('/'))?;
        if text.ends_with('/') && about.mode & 0o170_000 != record::FOLDER {
            return Err(ENOTDIR);
        }
        Ok(about)
    }

    pub fn list(&mut self, number: u64, at: u64, room: u64) -> Answer {
        let open = self.table.get(number)?;
        let Kind::Folder(folder) = &open.kind else { return Err(ENOTDIR.into()) };
        let (bytes, next) = folder.borrow_mut().read(&open.full, open.at.get(), room.min(PART) as usize)?;
        self.give(at, &bytes)?;
        open.at.set(next);
        Ok(bytes.len() as u64)
    }

    pub fn pipe(&mut self, at: u64, flags: u64) -> Answer {
        if flags & !(flag::CLOEXEC | flag::NONBLOCK) != 0 {
            return Err(EINVAL.into());
        }
        let pipe = Rc::new(Pipe::default());
        let (closes, keeps) = (flags & flag::CLOEXEC != 0, flags & flag::NONBLOCK);
        let first = self.table.add(Open::new(Kind::Reads(Reader::new(pipe.clone())), "", keeps), closes, 0)?;
        let done = self.table.add(Open::new(Kind::Writes(Writer::new(pipe)), "", keeps | flag::WRONLY), closes, 0).and_then(|second| self.put(at, [first as u32, second as u32]));
        if let Err(errno) = done {
            self.table.set(first as usize, None);
            return Err(errno.into());
        }
        Ok(0)
    }

    pub fn counter(&mut self, first: u64, flags: u64) -> Answer {
        if flags & !(flag::CLOEXEC | flag::NONBLOCK | 1) != 0 {
            return Err(EINVAL.into());
        }
        let kind = Kind::Count(Cell::new(first as u32 as u64), flags & 1 != 0);
        Ok(self.table.add(Open::new(kind, "", flags & flag::NONBLOCK | flag::RDWR), flags & flag::CLOEXEC != 0, 0)?)
    }

    /// `dup2` and `dup3`
    pub fn copy_to(&mut self, number: u64, to: u64, closes: bool) -> Answer {
        let open = self.table.get(number)?;
        let to = to as u32 as usize;
        if to >= MOST {
            return Err(EBADF.into());
        }
        if self.table.entry(to as u64).is_ok() {
            // What saving it says nobody asks here.
            let _ = self.close(to as u64);
        }
        self.table.set(to, Some(Entry { open, closes }));
        Ok(to as u64)
    }

    pub fn control(&mut self, number: u64, what: u64, value: u64) -> Answer {
        let entry = self.table.entry(number)?;
        let open = entry.open.clone();
        let at = number as u32 as usize;
        match what {
            // DUPFD, DUPFD_CLOEXEC
            0 | 1030 => {
                if value >= MOST as u64 {
                    return Err(EINVAL.into());
                }
                Ok(self.table.add(open, what == 1030, value as usize)?)
            }
            // GETFD, SETFD
            1 => Ok(entry.closes.into()),
            2 => {
                self.table.set(at, Some(Entry { open, closes: value & 1 != 0 }));
                Ok(0)
            }
            // GETFL, SETFL
            3 => Ok(open.flags.get() | 0o100_000),
            4 => {
                let may = flag::APPEND | flag::NONBLOCK;
                open.flags.set(open.flags.get() & !may | value & may);
                Ok(0)
            }
            // GETLK, SETLK, SETLKW and the same for open files: nobody else
            // has it, as every program has its own.
            5 | 36 => {
                self.put(value, 2u16)?;
                Ok(0)
            }
            6 | 7 | 37 | 38 => Ok(0),
            // ADD_SEALS, GET_SEALS
            1033 => self.seals(&open, Some(value)),
            1034 => self.seals(&open, None),
            // GETPIPE_SZ
            1032 => match &open.kind {
                Kind::Reads(pipe) => Ok(pipe.room() as u64),
                Kind::Writes(pipe) => Ok(pipe.room() as u64),
                _ => Err(EBADF.into()),
            },
            _ => Err(EINVAL.into()),
        }
    }

    /// `ioctl`
    pub fn device_call(&mut self, number: u64, what: u64, value: u64) -> Answer {
        let entry = self.table.entry(number)?;
        let open = entry.open.clone();
        match what as u32 {
            what if !matches!(what, 0x5421 | 0x5450 | 0x5451) && matches!(open.kind, Kind::Device(Device::Terminal)) => self.terminal_call(what, value),
            // FIONBIO
            0x5421 => {
                let on = self.get::<u32>(value)? != 0;
                let flags = open.flags.get() & !flag::NONBLOCK;
                open.flags.set(if on { flags | flag::NONBLOCK } else { flags });
                Ok(0)
            }
            // FIOCLEX, FIONCLEX
            0x5451 | 0x5450 => {
                self.table.set(number as u32 as usize, Some(Entry { open, closes: what == 0x5451 }));
                Ok(0)
            }
            // FIONREAD
            0x541b => {
                let count = match &open.kind {
                    Kind::Reads(pipe) => pipe.state().0 as u64,
                    Kind::File(body) => body.size().saturating_sub(open.at()),
                    Kind::Socket(socket) => socket.held() as u64,
                    Kind::Notes(noted) => noted.held() as u64,
                    _ => return Err(ENOTTY.into()),
                };
                self.put(value, count as u32)?;
                Ok(0)
            }
            _ => Err(ENOTTY.into()),
        }
    }

    /// `poll` and `ppoll`: `span` is how long it waits.
    pub fn poll(&mut self, list: u64, count: u64, span: Option<u64>) -> Answer {
        if count > MOST as u64 {
            return Err(EINVAL.into());
        }
        let (mut ready, mut looks) = (0, FOREVER);
        for n in 0..count {
            let at = list + n * 8;
            let number = self.get::<i32>(at)?;
            let want = self.get::<u16>(at + 4)?;
            // Asked for or not, it is told of errors and ends.
            let is = match self.table.get(number as u64) {
                _ if number < 0 => 0,
                Ok(open) => {
                    looks = looks.min(open.looks());
                    open.ready() & (want | ERR | HUP)
                }
                Err(_) => 0x20,
            };
            self.put(at + 6, is)?;
            ready += u64::from(is != 0);
        }
        if ready != 0 {
            return Ok(ready);
        }
        self.waits_for_files(span, looks)
    }

    pub fn waits_for_files(&mut self, span: Option<u64>, looks: u64) -> Answer {
        let until = self.until(span);
        if wolfos::ticks() >= until {
            return Ok(0);
        }
        self.me().woken = false;
        Err(Stop::Wait(Wait { until, looks }))
    }

    /// `select` and `pselect6`: sets of 1024 bits to read, to write, and of
    /// what is out of the ordinary, which there never is.
    pub fn select(&mut self, count: u64, sets: [u64; 3], span: Option<u64>) -> Answer {
        if count > MOST as u64 {
            return Err(EINVAL.into());
        }
        let words = count.div_ceil(64) as usize;
        let (mut wanted, mut found) = ([[0u64; MOST / 64]; 3], [[0u64; MOST / 64]; 3]);
        for (set, &at) in wanted.iter_mut().zip(&sets).filter(|(_, at)| **at != 0) {
            for (n, word) in set[..words].iter_mut().enumerate() {
                *word = self.get(at + n as u64 * 8)?;
            }
        }
        let (mut ready, mut looks) = (0, FOREVER);
        for n in 0..count as usize {
            let bit = 1u64 << (n % 64);
            if wanted.iter().all(|set| set[n / 64] & bit == 0) {
                continue;
            }
            let open = self.table.get(n as u64)?;
            looks = looks.min(open.looks());
            let is = open.ready();
            // An end can be read, and an error written, without waiting.
            for (which, mask) in [(0, 0x11), (1, 0x0c)] {
                if wanted[which][n / 64] & bit != 0 && is & mask != 0 {
                    found[which][n / 64] |= bit;
                    ready += 1;
                }
            }
        }
        if ready == 0 && !matches!(self.me().wait, Some(wait) if wolfos::ticks() >= wait.until) && span != Some(0) {
            return self.waits_for_files(span, looks);
        }
        for (set, &at) in found.iter().zip(&sets).filter(|(_, at)| **at != 0) {
            for (n, word) in set[..words].iter().enumerate() {
                self.put(at + n as u64 * 8, *word)?;
            }
        }
        Ok(ready)
    }

    /// `mmap`
    pub fn map(&mut self, [at, length, prot, flags, number, offset]: [u64; 6]) -> Answer {
        const PRIVATE: u64 = 2;
        const FIXED: u64 = 0x10;
        const ANONYMOUS: u64 = 0x20;
        const LOW: u64 = 0x40;
        const NORESERVE: u64 = 0x4000;
        const NOREPLACE: u64 = 0x10_0000;
        if !matches!(flags & 15, 1..=3) || prot > 7 && prot & 0xff > 7 {
            return Err(EINVAL.into());
        }
        let source = if flags & ANONYMOUS != 0 {
            None
        } else {
            let open = self.table.get(number)?;
            let Kind::File(body) = &open.kind else { return Err(ENODEV.into()) };
            if !open.reads() {
                return Err(EACCES.into());
            }
            if flags & 15 != PRIVATE && matches!(**body, Body::Memory(_)) {
                if offset % PAGE != 0 || prot & 2 != 0 && !open.writes() {
                    return Err(if offset % PAGE != 0 { EINVAL } else { EACCES }.into());
                }
                if flags & NOREPLACE != 0 && !self.space.is_free(at, length) {
                    return Err(EEXIST.into());
                }
                return self.map_shared((flags & (FIXED | NOREPLACE) != 0).then_some(at), length, prot as u8, body, offset);
            }
            if flags & 15 != PRIVATE && prot & 2 != 0 {
                // What is written there would have to reach the file.
                return Err(ENODEV.into());
            }
            Some((Source { body: body.clone(), shared: false }, offset))
        };
        let fixed = flags & (FIXED | NOREPLACE) != 0;
        if flags & NOREPLACE != 0 && !self.space.is_free(at, length) {
            return Err(EEXIST.into());
        }
        if fixed {
            self.let_go(at, length)?;
        } else if flags & NORESERVE == 0 && prot & 2 != 0 && length > wolfos::most_memory() {
            // More than it can ever have, to be written: Linux says so at once, too.
            return Err(ENOMEM.into());
        }
        let place = if fixed {
            Some(at)
        } else if flags & LOW != 0 {
            Some(self.space.room(length, 1 << 31).ok_or(ENOMEM)?)
        } else {
            // Where it would like it, if nothing is there.
            Some(at & !(PAGE - 1)).filter(|&at| at != 0 && self.space.is_free(at, length))
        };
        Ok(self.space.map(place, length, prot as u8, source)?)
    }

    /// `brk`: the end of the first part of memory, which grows.
    pub fn grow(&mut self, wanted: u64) -> Answer {
        let (begin, end) = self.brk;
        let (reaches, want) = (end.next_multiple_of(PAGE), wanted.checked_next_multiple_of(PAGE).unwrap_or(0));
        if wanted < begin || want == 0 {
            return Ok(end);
        }
        let done = if want > reaches {
            // A page stays free between it and what is above.
            if self.space.is_free(reaches, want - reaches + PAGE) { self.space.map(Some(reaches), want - reaches, 3, None).map(|_| ()) } else { Err(ENOMEM) }
        } else if want < reaches {
            self.space.unmap(want, reaches - want)
        } else {
            Ok(())
        };
        if done.is_ok() {
            // What is behind the end is zero when it is given again.
            if wanted < end && wanted % PAGE != 0 {
                self.room(wanted, end.min(want) - wanted)?.fill(0);
            }
            self.brk.1 = wanted;
        }
        Ok(self.brk.1)
    }
}
