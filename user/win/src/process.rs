//! Starting other Windows programs, and what one is given: each runs in a `win`
//! of its own.
//!
//! WolfOS has no handles to pass on. The one that starts others shares memory
//! with them (ADR-0357), a part for each: what to run and with what, and a ring
//! of bytes for each of its standard handles that is neither the terminal nor
//! nothing. The starter carries what is in the rings to and from the objects it
//! gave (`pump`), so those work as if the other had them itself.

use alloc::{rc::Rc, string::String, vec::Vec};
use core::cell::{Cell, RefCell};
use core::sync::atomic::{AtomicU32, Ordering};

use crate::Word;
use crate::files::{self, error::*};
use crate::global::Global;
use crate::object::{self, Kind, Object};
use crate::{console, either, io, load, message, thread, window};
use wolfos::sys;

/// Bytes on their way from one program to another, in memory both have.
#[derive(Clone, Copy)]
pub struct Ring {
    /// How many bytes were ever put in and taken out, and whether no more come;
    /// then the bytes.
    at: *mut AtomicU32,
    size: u32,
}

const RING_HEAD: usize = 16;

impl Ring {
    fn word(&self, n: usize) -> &AtomicU32 {
        // SAFETY: shared memory that stays mapped while the program runs; both
        // sides only use these words atomically.
        unsafe { &*self.at.add(n) }
    }
    fn byte(&self, at: u32) -> *mut u8 {
        self.at.cast::<u8>().wrapping_add(RING_HEAD + (at % self.size) as usize)
    }
    /// How many bytes there are to take. The other side may write nonsense
    /// there; it is never more than there is room.
    fn held(&self) -> u32 {
        self.word(0).load(Ordering::Acquire).wrapping_sub(self.word(1).load(Ordering::Acquire)).min(self.size)
    }
    pub fn put(&self, from: &[u8]) -> usize {
        let room = self.size - self.held();
        let count = from.len().min(room as usize);
        let end = self.word(0).load(Ordering::Relaxed);
        for (n, byte) in from[..count].iter().enumerate() {
            // SAFETY: inside the ring, in the part the other does not read yet.
            unsafe { self.byte(end.wrapping_add(n as u32)).write_volatile(*byte) };
        }
        self.word(0).store(end.wrapping_add(count as u32), Ordering::Release);
        count
    }
    /// Copy what there is, without taking it.
    fn look(&self, to: &mut [u8]) -> usize {
        let count = to.len().min(self.held() as usize);
        let start = self.word(1).load(Ordering::Relaxed);
        for (n, byte) in to[..count].iter_mut().enumerate() {
            // SAFETY: inside the ring, in the part the other has written.
            *byte = unsafe { self.byte(start.wrapping_add(n as u32)).read_volatile() };
        }
        count
    }
    fn taken(&self, count: usize) {
        let start = self.word(1).load(Ordering::Relaxed);
        self.word(1).store(start.wrapping_add(count as u32), Ordering::Release);
    }
    pub fn take(&self, to: &mut [u8]) -> usize {
        let count = self.look(to);
        self.taken(count);
        count
    }
    pub fn close(&self) {
        self.word(2).store(1, Ordering::Release);
    }
    /// Nobody takes anything out any more.
    fn leave(&self) {
        self.word(3).store(1, Ordering::Release);
    }
    pub fn left(&self) -> bool {
        self.word(3).load(Ordering::Acquire) != 0
    }
    pub fn over(&self) -> bool {
        self.word(2).load(Ordering::Acquire) != 0 && self.held() == 0
    }
}

/// Programs one may have running that it started: what WolfOS allows.
const MOST: usize = 4;
/// Each one's part of the shared memory.
const PART: usize = 16 * 1024;
const REGION_PAGES: u64 = (MOST * PART / 4096) as u64;
/// What it is told, then the rings for its output, its errors and its input.
const RINGS: [(usize, u32); 3] = [(14 * 1024, 2 * 1024), (8 * 1024, 4 * 1024), (12 * 1024, 2 * 1024)];
const TOLD: usize = 8 * 1024;
const MAGIC: u32 = 0x4e49_5731;
const WORDS: usize = 9;

/// A standard handle of a program that is started.
const NOTHING: u32 = 0;
const TERMINAL: u32 = 1;
const RING: u32 = 2;
/// Its errors go where its output goes.
const SAME: u32 = 3;

pub struct Child {
    pub pid: u64,
    pub exit: Cell<Option<u32>>,
    /// What it is to have ended with, if it was ended by a program.
    told: Cell<Option<u32>>,
    /// It has ended with this; its last bytes may still be on their way.
    ended: Cell<Option<u32>>,
    part: usize,
    streams: RefCell<Vec<Stream>>,
}

/// A ring and what is at our end of it.
struct Stream {
    ring: Ring,
    object: Rc<Object>,
    /// From the object to the program.
    into: bool,
}

struct Family {
    region: Option<(u64, *mut u8)>,
    children: Vec<Rc<Child>>,
    looked: u64,
    this: Option<Rc<Child>>,
    /// Our own standard handles: input, output, errors.
    pub standard: [Word; 3],
    /// Rings to the program that started this one.
    rings: Vec<Ring>,
    environment: Vec<(String, String)>,
    pub command: String,
}

static FAMILY: Global<Family> = Global::new(Family {
    region: None,
    children: Vec::new(),
    looked: 0,
    this: None,
    standard: [0; 3],
    rings: Vec::new(),
    environment: Vec::new(),
    command: String::new(),
});

pub fn this() -> Rc<Child> {
    FAMILY
        .get()
        .this
        .get_or_insert_with(|| {
            Rc::new(Child {
                pid: wolfos::pid(),
                exit: Cell::new(None),
                told: Cell::new(None),
                ended: Cell::new(None),
                part: 0,
                streams: RefCell::new(Vec::new()),
            })
        })
        .clone()
}

pub fn standard(n: usize) -> Word {
    FAMILY.get().standard[n]
}

pub fn set_standard(n: usize, handle: Word) {
    FAMILY.get().standard[n] = handle;
}

pub fn command() -> String {
    FAMILY.get().command.clone()
}

/// The program's environment, in the order Windows keeps it.
pub fn environment() -> Vec<(String, String)> {
    FAMILY.get().environment.clone()
}

pub fn variable(name: &str) -> Option<String> {
    FAMILY.get().environment.iter().find(|(n, _)| files::same_name(n, name)).map(|(_, value)| value.clone())
}

pub fn set_variable(name: &str, value: Option<&str>) {
    let mut family = FAMILY.get();
    let environment = &mut family.environment;
    let at = environment.iter().position(|(n, _)| files::same_name(n, name));
    match (at, value) {
        (Some(at), Some(value)) => environment[at].1 = String::from(value),
        (Some(at), None) => {
            environment.remove(at);
        }
        (None, Some(value)) => {
            environment.push((String::from(name), String::from(value)));
            environment.sort_by_key(|(name, _)| name.to_uppercase());
        }
        (None, None) => {}
    }
}

/// After how many ticks what no thread of ours does is looked at, though nothing was told.
pub fn looks() -> Option<u64> {
    let family = FAMILY.get();
    if !family.rings.is_empty() || family.children.iter().any(|c| !c.streams.borrow().is_empty()) {
        // Nobody tells what goes through memory.
        Some(1)
    } else if window::any_shown() {
        Some(window::shows().min(SOON))
    } else {
        (!family.children.is_empty()).then_some(SOON)
    }
}
/// The rest mostly tells.
pub const SOON: u64 = 10;

fn rings(part: *mut u8) -> [Ring; 3] {
    RINGS.map(|(at, bytes)| Ring { at: part.wrapping_add(at).cast(), size: bytes - RING_HEAD as u32 })
}

/// The program that is started by the shell, with its words.
pub fn begin(command: String) {
    for (name, value) in [
        ("COMPUTERNAME", "WOLFOS"),
        ("NUMBER_OF_PROCESSORS", if wolfos::affinity().count_ones() > 1 { "2" } else { "1" }),
        ("OS", "Windows_NT"),
        ("PATH", "C:\\bin;C:\\"),
        ("PATHEXT", ".COM;.EXE"),
        ("PROCESSOR_ARCHITECTURE", either("AMD64", "x86")),
        ("SystemDrive", "C:"),
        ("SystemRoot", "C:\\Windows"),
        ("TEMP", "C:\\tmp"),
        ("TMP", "C:\\tmp"),
        ("USERNAME", "wolf"),
        ("USERPROFILE", "C:\\"),
    ] {
        set_variable(name, Some(value));
    }
    console::begin();
    let input = object::add(Object::new(console::keys()), true);
    let output = object::add(Object::new(Kind::Console), true);
    let errors = object::add(Object::new(Kind::Console), true);
    let mut family = FAMILY.get();
    (family.standard, family.command) = ([input, output, errors], command);
}

pub fn has_children() -> bool {
    !FAMILY.get().children.is_empty()
}

/// The program another one starts, from its part of `region`: what to run.
pub fn begin_child(region: u64, part: usize) -> Option<String> {
    // The starter lets us in as soon as it knows our number.
    let at = (0..500).find_map(|_| {
        wolfos::attach(region, REGION_PAGES, true).ok().or_else(|| {
            wolfos::sleep(1);
            None
        })
    })?;
    if part >= MOST {
        return None;
    }
    let part = at.wrapping_add(part * PART);
    // SAFETY: our part of the memory just attached.
    let words = unsafe { part.cast::<[u32; WORDS]>().read_volatile() };
    let lengths = [words[4], words[5], words[6], words[7]].map(|n| n as usize);
    if words[0] != MAGIC || lengths.iter().any(|&n| n > TOLD) || lengths.iter().sum::<usize>() > TOLD - WORDS * 4 {
        return None;
    }
    let mut from = WORDS * 4;
    let [program, folder, command, environment] = lengths.map(|length| {
        // SAFETY: in our part, as checked; the starter wrote it before.
        let bytes = unsafe { core::slice::from_raw_parts(part.add(from), length) };
        from += length;
        String::from_utf8_lossy(bytes).into_owned()
    });
    for line in environment.split('\0') {
        if let Some((name, value)) = line.split_once('=') {
            set_variable(name, Some(value));
        }
    }
    let _ = files::set_current(&folder);
    console::begin();
    if words[8] != 0 {
        console::set_handler(0, 1);
    }
    let rings = rings(part);
    let mut standard = [0; 3];
    for n in 0..3 {
        let kind = match words[1 + n] {
            TERMINAL if n == 0 => console::keys(),
            TERMINAL => Kind::Console,
            RING => {
                FAMILY.get().rings.push(rings[n]);
                Kind::Outside(rings[n])
            }
            SAME => {
                standard[n] = object::add(object::get(standard[1])?, true);
                continue;
            }
            _ => Kind::Null,
        };
        standard[n] = object::add(Object::new(kind), true);
    }
    let mut family = FAMILY.get();
    (family.standard, family.command) = (standard, command);
    Some(program)
}

/// What a program is started with.
pub struct Start<'a> {
    /// Ctrl-C is nothing to it.
    pub deaf: bool,
    pub program: Option<&'a str>,
    pub command: &'a str,
    pub folder: Option<&'a str>,
    pub environment: Option<Vec<(String, String)>>,
    /// Its standard handles: ours, or none.
    pub standard: [Option<Rc<Object>>; 3],
}

/// The file a command line means by its first word.
pub fn find(command: &str) -> Option<String> {
    let command = command.trim_start();
    let ending = |path: &str| {
        let last = path.rsplit(['\\', '/']).next().unwrap_or(path);
        if last.contains('.') { String::from(path) } else { alloc::format!("{path}.exe") }
    };
    let look = |word: &str| {
        let word = ending(word);
        if word.contains(['\\', '/', ':']) {
            let path = files::full(&word);
            return files::exists(&path).then_some(path);
        }
        let program = load::path(0).unwrap_or_default();
        let beside = program.rsplit_once('\\').map(|(folder, _)| String::from(folder));
        let path = variable("PATH").unwrap_or_default();
        let folders = beside.into_iter().chain([files::current()]).chain(path.split(';').map(String::from));
        folders
            .filter(|folder| !folder.is_empty())
            .map(|folder| files::full(&alloc::format!("{folder}\\{word}")))
            .find(|path| files::exists(path))
    };
    if let Some(rest) = command.strip_prefix('"') {
        return look(rest.split('"').next().unwrap_or(rest));
    }
    // Without quotes a name with spaces is tried word by word, as Windows does.
    let ends = command.match_indices(' ').map(|(at, _)| at).chain([command.len()]);
    ends.filter(|&end| end != 0).find_map(|end| look(&command[..end]))
}

/// Start a program: what became of it is in the child.
pub fn start(start: Start<'_>) -> Result<Rc<Child>, u32> {
    let program = match start.program {
        Some(program) => Some(files::full(program)).filter(|path| files::exists(path)),
        None => find(start.command),
    }
    .ok_or(FILE_NOT_FOUND)?;
    let folder = files::full(start.folder.unwrap_or(&files::current()));
    if !files::info(&folder)?.folder {
        return Err(267);
    }
    let runner = runner(&program).ok_or(BAD_EXE)?;
    let mut environment = String::new();
    for (name, value) in start.environment.unwrap_or_else(self::environment) {
        environment += &alloc::format!("{name}={value}\0");
    }
    let texts = [&program, &folder, start.command, &environment];
    if texts.iter().map(|text| text.len()).sum::<usize>() > TOLD - WORDS * 4 {
        return Err(NAME_TOO_LONG);
    }
    // What it is to find on the disk has to be there.
    crate::registry::save();
    files::save_all();
    let (region, memory) = region()?;
    // One that ended leaves room for the next.
    let part = thread::wait(thread::FOREVER, || {
        let family = FAMILY.get();
        (0..MOST).find(|part| family.children.iter().all(|child| child.part != *part))
    })
    .ok_or(NOT_ENOUGH_MEMORY)?;
    let at = memory.wrapping_add(part * PART);
    let rings = rings(at);
    let mut kinds = [NOTHING; 3];
    let mut streams = Vec::new();
    for n in 0..3 {
        let Some(object) = &start.standard[n] else { continue };
        kinds[n] = match &object.kind {
            Kind::Null => NOTHING,
            Kind::Console | Kind::Keys => TERMINAL,
            _ if n == 2 && start.standard[1].as_ref().is_some_and(|output| Rc::ptr_eq(output, object)) => SAME,
            _ => {
                streams.push(Stream { ring: rings[n], object: object.clone(), into: n == 0 });
                RING
            }
        };
    }
    // SAFETY: a part of our own region that no running program uses.
    unsafe {
        at.write_bytes(0, PART);
        let mut to = at.add(WORDS * 4);
        for text in texts {
            to.copy_from_nonoverlapping(text.as_ptr(), text.len());
            to = to.add(text.len());
        }
        let lengths = texts.map(|text| text.len() as u32);
        at.cast::<[u32; WORDS]>().write_volatile([MAGIC, kinds[0], kinds[1], kinds[2], lengths[0], lengths[1], lengths[2], lengths[3], start.deaf.into()]);
    }
    let words = [alloc::format!("{region}"), alloc::format!("{part}")];
    console::lend();
    let until = wolfos::ticks() + 3000;
    let started = thread::wait(until, || match wolfos::Child::start(runner, &["--child", &words[0], &words[1]]) {
        // No room for a process now: another program may end.
        Err(11 | 12) => None,
        done => Some(done),
    });
    let pid = match started {
        Some(Ok(child)) => child.pid(),
        _ => return Err(NOT_ENOUGH_MEMORY),
    };
    let child = Rc::new(Child {
        pid,
        exit: Cell::new(None),
        told: Cell::new(None),
        ended: Cell::new(None),
        part,
        streams: RefCell::new(streams),
    });
    FAMILY.get().children.push(child.clone());
    if wolfos::shm_grant(region, pid, Some(true)).is_err() {
        let _ = wolfos::call(sys::KILL, pid, 0, 0);
        return Err(NOT_ENOUGH_MEMORY);
    }
    Ok(child)
}

/// Which of WolfOS's programs runs a program: there is one for each width.
/// What is wrong with a file that is neither, that one says.
pub fn runner(path: &str) -> Option<&'static str> {
    let (data, _) = files::open(path, files::How::There, false).ok()?;
    let mut start = [0; 0x40];
    if data.read(0, &mut start).ok()? < start.len() || !start.starts_with(b"MZ") {
        return None;
    }
    let header = u32::from_le_bytes([start[0x3c], start[0x3d], start[0x3e], start[0x3f]]);
    let mut machine = [0; 2];
    let there = data.read(u64::from(header) + 4, &mut machine).ok()?;
    Some(if there == 2 && machine == wolfos_winpe::pe::X86.to_le_bytes() { "win32" } else { "win" })
}

fn region() -> Result<(u64, *mut u8), u32> {
    if let Some(region) = FAMILY.get().region {
        return Ok(region);
    }
    let id = wolfos::shm_create(REGION_PAGES).map_err(|_| NOT_ENOUGH_MEMORY)?;
    let at = wolfos::attach(id, REGION_PAGES, true).map_err(|_| NOT_ENOUGH_MEMORY)?;
    FAMILY.get().region = Some((id, at));
    Ok((id, at))
}

/// Carry what is on its way between programs, and see who has ended.
pub fn pump() {
    crate::socket::look();
    if window::any_shown() {
        // What the person does, and what is to be seen of the windows.
        message::pull();
        window::show_soon();
        window::describe();
    }
    let children = {
        let family = FAMILY.get();
        if family.children.is_empty() {
            return;
        }
        family.children.clone()
    };
    let now = wolfos::ticks();
    let look = core::mem::replace(&mut FAMILY.get().looked, now) != now;
    for child in children {
        if look && child.ended.get().is_none()
            && let Ok(Some(status)) = wait_for(child.pid)
        {
            child.ended.set(Some(child.told.get().unwrap_or(status)));
        }
        let ended = child.ended.get();
        // After it has ended nothing new comes, so what is empty now is over.
        child.streams.borrow_mut().retain(|stream| {
            carry(stream);
            ended.is_none() || !stream.into && stream.ring.held() != 0
        });
        if let Some(status) = ended.filter(|_| child.streams.borrow().is_empty()) {
            let mut family = FAMILY.get();
            family.children.retain(|c| !Rc::ptr_eq(c, &child));
            if let Some((region, _)) = family.region {
                let _ = wolfos::shm_grant(region, child.pid, None);
            }
            drop(family);
            child.exit.set(Some(status));
            thread::changed();
        }
    }
}

fn wait_for(pid: u64) -> Result<Option<u32>, u64> {
    let ended = wolfos::check(wolfos::call(sys::WAIT, pid, 0, 0))?;
    Ok((ended != 0).then_some(ended as u32))
}

fn carry(stream: &Stream) {
    let mut part = [0; 1024];
    if stream.into {
        let room = part.len().min((stream.ring.size - stream.ring.held()) as usize);
        match io::read_now(&stream.object, &mut part[..room]) {
            Some(Ok(0)) | Some(Err(_)) if room != 0 => stream.ring.close(),
            Some(Ok(count)) => {
                stream.ring.put(&part[..count]);
            }
            _ => {}
        }
        return;
    }
    loop {
        let count = stream.ring.look(&mut part);
        if count == 0 {
            break;
        }
        match io::write_now(&stream.object, &part[..count]) {
            // Nobody reads it any more: it is gone, as in a broken pipe.
            Err(_) => stream.ring.taken(count),
            Ok(0) => break,
            Ok(written) => stream.ring.taken(written),
        }
    }
}

/// `TerminateProcess` of another.
pub fn terminate(child: &Child, code: u32) -> bool {
    if child.exit.get().is_some() || child.ended.get().is_some() {
        return false;
    }
    child.told.set(Some(code));
    wolfos::check(wolfos::call(sys::KILL, child.pid, 0, 0)).is_ok()
}

/// The program ends and its libraries are told.
pub fn exit(code: u32) -> ! {
    load::tell_all(0);
    end(code)
}

/// The program ends at once; what it wrote is kept.
pub fn end(code: u32) -> ! {
    thread::alone();
    io::views_back();
    // What it wrote into pipes of programs it started goes there first.
    object::close_all();
    crate::registry::save();
    files::save_all();
    pump();
    let family = FAMILY.get();
    family.rings.iter().for_each(Ring::close);
    // Those it started go on without it: what they write now is gone.
    for child in &family.children {
        child.streams.borrow().iter().filter(|stream| !stream.into).for_each(|stream| stream.ring.leave());
    }
    drop(family);
    wolfos::exit(code as i32)
}

/// Processors the program may use.
pub fn processors() -> u32 {
    wolfos::affinity().count_ones().max(1)
}
