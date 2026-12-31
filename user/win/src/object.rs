//! What a handle can be of, and the program's table of handles.

use alloc::{
    boxed::Box,
    collections::VecDeque,
    rc::Rc,
    string::String,
    vec::Vec,
};
use core::cell::{Cell, RefCell};

use crate::Word;
use crate::files::{self, Data, Info, error::*};
use crate::global::Global;
use crate::process::{Child, Ring};
use crate::thread;

pub struct Object {
    pub kind: Kind,
    /// Its name, small letters: another thread may open it by it.
    pub name: Option<String>,
    /// Where finished operations on it are told: a port, and what it is told
    /// this object is.
    pub port: RefCell<Option<(Rc<Object>, Word)>>,
}

pub enum Kind {
    File { data: Rc<Data>, at: Cell<u64>, reads: bool, writes: bool, append: bool, path: String },
    /// A folder, and what is left of it to be listed, once that has begun.
    Folder(String, RefCell<Option<VecDeque<(String, Info)>>>),
    /// The terminal the program was started in, to write to.
    Console,
    /// The same, to read what is typed there.
    Keys,
    /// Nothing to read, and what is written is gone.
    Null,
    /// The end of a pipe to the program that started this one.
    Outside(Ring),
    Pipe(End),
    Event { manual: bool, set: Cell<bool> },
    Mutex { owner: Cell<u32>, count: Cell<u32>, abandoned: Cell<bool> },
    Semaphore { count: Cell<i32>, most: i32 },
    /// Set at this tick, then every so many (0: once).
    Timer { manual: bool, at: Cell<u64>, every: Cell<u64>, set: Cell<bool> },
    Thread(u32),
    Process(Rc<Child>),
    Port(RefCell<VecDeque<Packet>>),
    Find { left: RefCell<VecDeque<(String, Info)>> },
    /// Memory that is a file's, or nobody's.
    Mapping { data: Option<Rc<Data>>, size: u64, writes: bool },
    Job,
    Socket(Box<crate::socket::Socket>),
    Watch(Watch),
    Snapshot(crate::snapshot::Snapshot),
}

/// A folder that is looked at once a second, to say when it is another.
pub struct Watch {
    folder: String,
    deep: bool,
    seen: Cell<u64>,
    next: Cell<u64>,
    set: Cell<bool>,
}
impl Watch {
    pub fn new(folder: String, deep: bool) -> Self {
        let seen = Self::print(&folder, if deep { 8 } else { 0 });
        Self { folder, deep, seen: seen.into(), next: (wolfos::ticks() + 100).into(), set: false.into() }
    }
    /// One number for all that is there (FNV).
    fn print(folder: &str, deep: u32) -> u64 {
        let mut sum = 0xcbf2_9ce4_8422_2325u64;
        for (name, info) in crate::files::entries(folder).unwrap_or_default() {
            let numbers = [info.size, info.date, info.folder.into()];
            for byte in name.bytes().chain(numbers.iter().flat_map(|n| n.to_le_bytes())) {
                sum = (sum ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
            }
            if info.folder && deep > 0 {
                sum = sum.rotate_left(1) ^ Self::print(&alloc::format!("{}\\{name}", folder.trim_end_matches('\\')), deep - 1);
            }
        }
        sum
    }
    fn look(&self) -> bool {
        let now = wolfos::ticks();
        if !self.set.get() && now >= self.next.get() {
            self.next.set(now + 100);
            let print = Self::print(&self.folder, if self.deep { 8 } else { 0 });
            self.set.set(self.seen.replace(print) != print);
        }
        self.set.get()
    }
    pub fn on(&self) {
        self.set.set(false);
    }
}

/// What a port is told.
#[derive(Clone, Copy)]
pub struct Packet {
    pub bytes: u32,
    pub key: Word,
    pub overlapped: *mut Overlapped,
    pub status: u32,
}

/// Windows' OVERLAPPED.
#[repr(C)]
pub struct Overlapped {
    pub status: Word,
    pub bytes: Word,
    pub offset: [u32; 2],
    pub event: Word,
}
as_large!(Overlapped: 20, 32);
/// `Overlapped::status` while it is under way.
pub const PENDING: Word = 0x103;

/// One way through a pipe.
pub struct Way {
    pub held: RefCell<VecDeque<u8>>,
    pub readers: Cell<u32>,
    pub writers: Cell<u32>,
    /// Someone could write at some time: only then can it be over.
    pub begun: Cell<bool>,
    reads: RefCell<VecDeque<Reading>>,
}

/// A read that is under way.
struct Reading {
    to: *mut u8,
    most: usize,
    overlapped: *mut Overlapped,
    /// Whom to tell.
    port: Option<(Rc<Object>, Word)>,
}

/// Bytes a pipe holds before whoever writes has to wait.
pub const HOLDS: usize = 64 * 1024;

impl Way {
    pub fn new() -> Rc<Self> {
        Rc::new(Self {
            held: RefCell::new(VecDeque::new()),
            readers: Cell::new(0),
            writers: Cell::new(0),
            begun: Cell::new(false),
            reads: RefCell::new(VecDeque::new()),
        })
    }

    pub fn over(&self) -> bool {
        self.begun.get() && self.writers.get() == 0 && self.held.borrow().is_empty()
    }

    /// Take up to `to.len()` bytes out.
    pub fn take(&self, to: &mut [u8]) -> usize {
        let mut held = self.held.borrow_mut();
        let count = to.len().min(held.len());
        for (to, byte) in to.iter_mut().zip(held.drain(..count)) {
            *to = byte;
        }
        count
    }

    /// Put as much in as fits.
    pub fn put(&self, from: &[u8]) -> usize {
        let mut held = self.held.borrow_mut();
        let count = from.len().min(HOLDS.saturating_sub(held.len()));
        held.extend(&from[..count]);
        drop(held);
        self.serve();
        count
    }

    /// Read when there is something to.
    pub fn read_later(&self, to: *mut u8, most: usize, overlapped: *mut Overlapped, port: Option<(Rc<Object>, Word)>) {
        self.reads.borrow_mut().push_back(Reading { to, most, overlapped, port });
    }

    /// Finish the reads under way that can be.
    pub fn serve(&self) {
        while !self.held.borrow().is_empty() || self.over() {
            let Some(reading) = self.reads.borrow_mut().pop_front() else { break };
            // SAFETY: a buffer the program said stays its until this is over.
            let to = unsafe { core::slice::from_raw_parts_mut(reading.to, reading.most) };
            let count = self.take(to);
            let status = if count == 0 && reading.most != 0 { BROKEN_PIPE } else { 0 };
            finish(reading.overlapped, count as u32, status, reading.port);
        }
        thread::changed();
    }

    /// Give up the reads under way with this OVERLAPPED, or all: how many.
    pub fn cancel(&self, only: *mut Overlapped) -> usize {
        let mut gone = Vec::new();
        self.reads.borrow_mut().retain_mut(|reading| {
            let goes = only.is_null() || reading.overlapped == only;
            if goes {
                gone.push((reading.overlapped, reading.port.take()));
            }
            !goes
        });
        let count = gone.len();
        gone.into_iter().for_each(|(overlapped, port)| finish(overlapped, 0, 995, port));
        count
    }
}

/// An operation is over: its OVERLAPPED says so, and whoever is to be told is.
pub fn finish(overlapped: *mut Overlapped, bytes: u32, status: u32, port: Option<(Rc<Object>, Word)>) {
    // SAFETY: the program said that it stays its until this is over.
    let event = unsafe {
        (*overlapped).status = Word::from(status);
        (*overlapped).bytes = Word::from(bytes);
        (*overlapped).event
    };
    // The lowest bit set: the port is not to be told.
    if let Some(Kind::Event { set, .. }) = get(event & !1).as_deref().map(|o| &o.kind) {
        set.set(true);
    }
    if event & 1 == 0
        && let Some((port, key)) = port
        && let Kind::Port(packets) = &port.kind
    {
        packets.borrow_mut().push_back(Packet { bytes, key, overlapped, status });
    }
    thread::changed();
}

/// One end of a pipe: what comes in, and what goes out.
pub struct End {
    pub comes: Option<Rc<Way>>,
    pub goes: Option<Rc<Way>>,
    /// The end the program made by name, until someone opens the other.
    pub waits: RefCell<Option<Waiting>>,
    /// The name it was made with.
    pub name: RefCell<Option<String>>,
}

/// A named pipe nobody has opened yet.
#[derive(Default)]
pub struct Waiting {
    pub name: String,
    /// `ConnectNamedPipe` under way.
    pub overlapped: Option<(*mut Overlapped, Option<(Rc<Object>, Word)>)>,
}

impl End {
    pub fn new(comes: Option<Rc<Way>>, goes: Option<Rc<Way>>) -> Self {
        if let Some(way) = &comes {
            way.readers.set(way.readers.get() + 1);
        }
        if let Some(way) = &goes {
            way.writers.set(way.writers.get() + 1);
            way.begun.set(true);
        }
        Self { comes, goes, waits: RefCell::new(None), name: RefCell::new(None) }
    }
}

impl Drop for End {
    fn drop(&mut self) {
        if let Some(way) = &self.comes {
            way.readers.set(way.readers.get() - 1);
            way.cancel(core::ptr::null_mut());
        }
        if let Some(way) = &self.goes {
            way.writers.set(way.writers.get() - 1);
            way.serve();
        }
    }
}

impl Object {
    pub fn new(kind: Kind) -> Rc<Self> {
        Rc::new(Self { kind, name: None, port: RefCell::new(None) })
    }

    pub fn named(kind: Kind, name: Option<String>) -> Rc<Self> {
        Rc::new(Self { kind, name, port: RefCell::new(None) })
    }

    /// Whether a thread that waits for it may go on; with `take`, it does.
    pub fn ready(&self, take: bool) -> Option<bool> {
        Some(match &self.kind {
            Kind::Event { manual, set } => {
                let ready = set.get();
                if ready && take && !manual {
                    set.set(false);
                }
                ready
            }
            Kind::Mutex { owner, count, .. } => {
                let me = thread::id();
                let ready = owner.get() == 0 || owner.get() == me;
                if ready && take {
                    owner.set(me);
                    count.set(count.get() + 1);
                }
                ready
            }
            Kind::Semaphore { count, .. } => {
                let ready = count.get() > 0;
                if ready && take {
                    count.set(count.get() - 1);
                }
                ready
            }
            Kind::Timer { manual, at, every, set } => {
                let now = wolfos::ticks();
                if now >= at.get() {
                    set.set(true);
                    at.set(if every.get() == 0 { thread::FOREVER } else { now + every.get() });
                }
                let ready = set.get();
                if ready && take && !manual {
                    set.set(false);
                }
                ready
            }
            Kind::Keys => crate::console::is_ready(),
            Kind::Watch(watch) => watch.look(),
            Kind::Thread(id) => thread::ended(*id),
            Kind::Process(child) => child.exit.get().is_some(),
            _ => return None,
        })
    }

    pub fn told_at(&self) -> Option<(Rc<Object>, Word)> {
        self.port.borrow().clone()
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        if let Kind::Thread(id) = self.kind {
            thread::forget(id);
        }
    }
}

struct Handle {
    object: Rc<Object>,
    inherit: bool,
}

struct Table(Vec<Option<Handle>>);
static HANDLES: Global<Table> = Global::new(Table(Vec::new()));

/// The running process and thread, as handles that are always there.
pub const THIS_PROCESS: Word = Word::MAX;
pub const THIS_THREAD: Word = Word::MAX - 1;
pub const INVALID: Word = Word::MAX;

pub fn add(object: Rc<Object>, inherit: bool) -> Word {
    let mut table = HANDLES.get();
    let at = match table.0.iter().position(Option::is_none) {
        Some(at) => at,
        None => {
            table.0.push(None);
            table.0.len() - 1
        }
    };
    table.0[at] = Some(Handle { object, inherit });
    // Small multiples of 4, as programs may count on.
    (at as Word + 1) * 4
}

fn place(handle: Word) -> Option<usize> {
    // The upper half is the sign's, or nothing.
    (handle as u32 % 4 == 0).then(|| (handle as u32 as usize / 4).checked_sub(1))?
}

pub fn get(handle: Word) -> Option<Rc<Object>> {
    match handle as u32 {
        u32::MAX => return Some(Object::new(Kind::Process(crate::process::this()))),
        0xffff_fffe => return Some(Object::new(Kind::Thread(thread::id()))),
        _ => {}
    }
    HANDLES.get().0.get(place(handle)?)?.as_ref().map(|h| h.object.clone())
}

pub fn close(handle: Word) -> bool {
    // Dropped after the table is let go: it may use it.
    let gone = place(handle).and_then(|at| HANDLES.get().0.get_mut(at).and_then(Option::take));
    gone.is_some()
}

pub fn inherits(handle: Word) -> Option<bool> {
    HANDLES.get().0.get(place(handle)?)?.as_ref().map(|h| h.inherit)
}

pub fn set_inherits(handle: Word, inherit: bool) -> bool {
    let mut table = HANDLES.get();
    let found = place(handle).and_then(|at| table.0.get_mut(at)?.as_mut());
    found.map(|h| h.inherit = inherit).is_some()
}

/// An object of the program by its name.
pub fn by_name(name: &str) -> Option<Rc<Object>> {
    let name = name.to_lowercase();
    HANDLES.get().0.iter().flatten().map(|h| &h.object).find(|o| o.name.as_deref() == Some(&name)).cloned()
}

/// The end made by a name that nobody has opened the other of yet.
pub fn waiting_pipe(name: &str) -> Option<Rc<Object>> {
    HANDLES.get().0.iter().flatten().map(|h| &h.object).find(|o| match &o.kind {
        Kind::Pipe(end) => end.waits.borrow().as_ref().is_some_and(|w| files::same_name(&w.name, name)),
        _ => false,
    }).cloned()
}

/// Is there a pipe of this name, though nobody waits at it now?
pub fn has_pipe(name: &str) -> bool {
    HANDLES.get().0.iter().flatten().any(|h| matches!(&h.object.kind, Kind::Pipe(end) if end.name.borrow().as_deref().is_some_and(|n| files::same_name(n, name))))
}

/// Close every handle: the program ends.
pub fn close_all() {
    let gone = core::mem::take(&mut HANDLES.get().0);
    drop(gone);
}

/// Mutexes a thread that ended still had are free, and say so.
pub fn abandon(thread: u32) {
    for handle in HANDLES.get().0.iter().flatten() {
        if let Kind::Mutex { owner, count, abandoned } = &handle.object.kind
            && owner.get() == thread
        {
            owner.set(0);
            count.set(0);
            abandoned.set(true);
        }
    }
}
