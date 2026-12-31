//! The files of Linux programs. `/` is the folder `data/linux/`, where they may
//! write; `/wolfos` is the whole volume, to read.
//!
//! WolfOS replaces a file as a whole when it is saved, so a file that is written
//! is kept in memory, shared by all who have it open, and saved when the last of
//! them closes it, when the program asks for it (`fsync`) and when it ends. A
//! large one that is only read is read from the volume.

use alloc::{
    format,
    rc::{Rc, Weak},
    string::String,
    vec::Vec,
};
use core::cell::{Cell, RefCell};

use crate::{
    family,
    global::Global,
    kind,
    process::{Out, Way},
    shared::Memory,
    time,
};
use wolfos::{File, NewFile};
use wolfos_linuxabi::{
    errno::*,
    family::{Board, file as hash},
    notes::{self, There},
    path::{self, Device, Place},
    proc::Told,
    record::{self, About, Volume},
};

/// A file up to this size is read whole when it is opened: WolfOS has few open
/// files for all programs.
const SMALL: u64 = 256 * 1024;
/// The largest that is written: all of it is in memory.
const MOST: u64 = 16 * 1024 * 1024;

pub enum Body {
    Kept(Kept),
    Held(Held),
    /// In this program itself.
    Within(&'static [u8]),
    /// It is nowhere but in memory, where others may see it change.
    Memory(Memory),
}

/// Contents in memory, the same for all who have the file open.
pub struct Kept {
    /// Where it is on the volume; None once it was removed there.
    native: RefCell<Option<String>>,
    bytes: RefCell<Vec<u8>>,
    /// Not saved yet.
    changed: Cell<bool>,
    /// And never was: it is new.
    fresh: Cell<bool>,
    date: Cell<u64>,
    /// How many files the family had saved when this was read.
    seen: Cell<u32>,
}

/// A file on the volume, as it was when it was opened.
pub struct Held {
    native: String,
    /// Only the last few that were read are open, as WolfOS has few open files
    /// for all programs.
    file: RefCell<Option<File>>,
    /// The reading it was last used for.
    used: Cell<u64>,
    size: u64,
    date: u64,
}

static OPEN: Global<Vec<Weak<Body>>> = Global::new(Vec::new());

/// Files on the volume that this process has, and how often one was read.
static HELD: Global<(Vec<Weak<Body>>, u64)> = Global::new((Vec::new(), 0));
/// How many of them are open at a time.
const READING: usize = 2;

fn held(held: Held) -> Rc<Body> {
    let body = Rc::new(Body::Held(held));
    let mut all = HELD.get();
    all.0.retain(|body| body.strong_count() != 0);
    all.0.push(Rc::downgrade(&body));
    drop(all);
    close_but(READING);
    body
}

/// Close all but the `most` that were read last.
pub fn close_but(most: usize) {
    let mut open: Vec<Rc<Body>> = HELD.get().0.iter().filter_map(Weak::upgrade).filter(|body| matches!(&**body, Body::Held(held) if held.file.borrow().is_some())).collect();
    open.sort_by_key(|body| core::cmp::Reverse(if let Body::Held(held) = &**body { held.used.get() } else { 0 }));
    for body in open.iter().skip(most) {
        if let Body::Held(held) = &**body {
            *held.file.borrow_mut() = None;
        }
    }
}

/// The kept file at a place on the volume.
fn opened(native: &str) -> Option<Rc<Body>> {
    OPEN.get().iter().filter_map(Weak::upgrade).find(|body| matches!(&**body, Body::Kept(kept) if kept.native.borrow().as_deref() == Some(native)))
}

impl Body {
    pub fn size(&self) -> u64 {
        match self {
            Self::Kept(kept) => {
                kept.look_again();
                kept.bytes.borrow().len() as u64
            }
            Self::Held(held) => held.size,
            Self::Within(bytes) => bytes.len() as u64,
            Self::Memory(memory) => memory.size(),
        }
    }
    pub fn date(&self) -> u64 {
        match self {
            Self::Kept(kept) => kept.date.get(),
            Self::Held(held) => held.date,
            Self::Within(_) => 0,
            Self::Memory(memory) => memory.date.get(),
        }
    }

    /// Bytes from `at` on: how many there were.
    pub fn read(&self, at: u64, to: &mut [u8]) -> Result<usize, u64> {
        match self {
            Self::Kept(kept) => {
                kept.look_again();
                let bytes = kept.bytes.borrow();
                let from = bytes.get(usize::try_from(at).unwrap_or(usize::MAX)..).unwrap_or(&[]);
                let count = from.len().min(to.len());
                to[..count].copy_from_slice(&from[..count]);
                Ok(count)
            }
            Self::Memory(memory) => Ok(memory.read(at, to)),
            Self::Within(bytes) => {
                let from = bytes.get(usize::try_from(at).unwrap_or(usize::MAX)..).unwrap_or(&[]);
                let count = from.len().min(to.len());
                to[..count].copy_from_slice(&from[..count]);
                Ok(count)
            }
            Self::Held(held) => {
                if at >= held.size || to.is_empty() {
                    return Ok(0);
                }
                if held.file.borrow().is_none() {
                    close_but(READING - 1);
                    // It has to be what it was.
                    let info = wolfos::file_info(&held.native).map_err(|_| EIO)?;
                    if (info.size, info.date) != (held.size, held.date) {
                        return Err(EIO);
                    }
                    *held.file.borrow_mut() = Some(have(&held.native)?);
                }
                held.used.set({
                    let count = &mut HELD.get().1;
                    *count += 1;
                    *count
                });
                let mut file = held.file.borrow_mut();
                let file = file.as_mut().ok_or(EIO)?;
                file.seek(at as i64, 0)?;
                let mut done = 0;
                while done < to.len() {
                    let most = (to.len() - done).min(4096);
                    match file.read(&mut to[done..done + most])? {
                        0 => break,
                        n => done += n,
                    }
                }
                Ok(done)
            }
        }
    }
    pub fn read_all(&self, at: u64, to: &mut [u8]) -> Result<(), u64> {
        self.read(at, to).map(|_| ())
    }

    fn kept(&self) -> Result<&Kept, u64> {
        match self {
            Self::Kept(kept) => Ok(kept),
            Self::Held(_) | Self::Within(_) | Self::Memory(_) => Err(EBADF),
        }
    }

    pub fn write(&self, at: u64, from: &[u8]) -> Result<(), u64> {
        if let Self::Memory(memory) = self {
            return memory.write(at, from);
        }
        let kept = self.kept()?;
        kept.own_turn()?;
        let end = at.checked_add(from.len() as u64).filter(|&end| end <= MOST).ok_or(EFBIG)? as usize;
        let mut bytes = kept.bytes.borrow_mut();
        if bytes.len() < end {
            let more = end - bytes.len();
            bytes.try_reserve(more).map_err(|_| ENOSPC)?;
            bytes.resize(end, 0);
        }
        bytes[at as usize..end].copy_from_slice(from);
        kept.touched();
        Ok(())
    }

    pub fn cut(&self, size: u64) -> Result<(), u64> {
        if let Self::Memory(memory) = self {
            return memory.cut(size);
        }
        let kept = self.kept()?;
        if size > MOST {
            return Err(EFBIG);
        }
        kept.own_turn()?;
        let mut bytes = kept.bytes.borrow_mut();
        let more = (size as usize).saturating_sub(bytes.len());
        bytes.try_reserve(more).map_err(|_| ENOSPC)?;
        bytes.resize(size as usize, 0);
        kept.touched();
        Ok(())
    }

    /// Have WolfOS keep it.
    pub fn save(&self) -> Result<(), u64> {
        match self {
            Self::Kept(kept) => kept.save(),
            Self::Held(_) | Self::Within(_) | Self::Memory(_) => Ok(()),
        }
    }

    /// Before a place in it is read that another process may have moved: its
    /// turn is this one's, if it `writes`.
    pub fn settle(&self, writes: bool) -> Result<(), u64> {
        match self {
            Self::Kept(kept) if writes => kept.own_turn(),
            Self::Kept(kept) => {
                kept.look_again();
                Ok(())
            }
            Self::Held(_) | Self::Within(_) | Self::Memory(_) => Ok(()),
        }
    }

    /// The same file in a process that is a copy of this one. One without a
    /// name goes over as it is: from then on each has its own.
    pub fn show(&self, out: &mut Out<'_>) -> Result<(), u64> {
        match self {
            Self::Kept(kept) => {
                // It may be removed since.
                kept.look_again();
                let native = kept.native.borrow();
                let bytes = kept.bytes.borrow();
                out.number(if native.is_some() { 1 } else { 0 })?;
                out.text(native.as_deref().unwrap_or(""))?;
                out.number(bytes.len() as u64)?;
                out.number(kept.date.get())?;
                if native.is_none() {
                    out.give(&bytes)?;
                }
            }
            Self::Held(held) => {
                out.number(2)?;
                out.text(&held.native)?;
                out.number(held.size)?;
                out.number(held.date)?;
            }
            Self::Memory(memory) => {
                out.number(4)?;
                memory.show(out)?;
            }
            Self::Within(_) => {
                out.number(3)?;
                out.text("")?;
                out.number(0)?;
                out.number(0)?;
            }
        }
        Ok(())
    }
    pub fn shown(way: &mut impl Way) -> Result<Rc<Self>, u64> {
        let which = way.number(0)?;
        if which == 4 {
            return Memory::shown(way).map(|memory| Rc::new(Self::Memory(memory)));
        }
        let native = way.text("")?;
        let (size, date) = (way.number(0)?, way.number(0)?);
        let on_volume = |native| Held { native, file: RefCell::new(None), used: Cell::new(0), size, date };
        match which {
            0 => {
                if size > MOST {
                    return Err(EINVAL);
                }
                let mut bytes = alloc::vec![0; size as usize];
                way.bytes(&mut bytes)?;
                Ok(keep(None, bytes, date, 0))
            }
            // The other one may not know yet what a third one did to it.
            1 => whole(native),
            // It is the same program.
            3 => Ok(Rc::new(Body::Within(kind::starter()))),
            _ => Ok(held(on_volume(native))),
        }
    }
}

/// How long to wait for another process that changes the same file.
const PATIENCE: u32 = 1000;

/// Wait until this process may read a file of the volume, or change it if it
/// `writes`.
fn wait_for(native: &str, writes: bool) -> Result<(), u64> {
    let Some(board) = family::others() else { return Ok(()) };
    let file = hash(native);
    for _ in 0..PATIENCE {
        if board.claim(file, writes) {
            return Ok(());
        }
        // The other one may wait for one that this one has.
        make_way(&board);
        family::tell();
        wolfos::sleep(1);
    }
    Err(EBUSY)
}

/// The volume has what this process did to a file.
fn done_with(native: &str) {
    if let Some(board) = family::board() {
        board.saved(hash(native));
        family::tell();
    }
}

/// All that this process changed is on the volume, for the others to see.
pub fn settle_all(board: &Board<'_>) {
    // Whoever closes the file learns if that fails.
    if save_all().is_ok() {
        board.release();
    }
}

/// Save what another process waits for.
pub fn make_way(board: &Board<'_>) {
    if board.is_wanted() {
        settle_all(board);
    }
}

impl Kept {
    fn touched(&self) {
        self.changed.set(true);
        self.date.set(time::day() / time::SECOND);
    }
    fn save(&self) -> Result<(), u64> {
        let native = self.native.borrow();
        let Some(native) = native.as_ref().filter(|_| self.changed.get()) else { return Ok(()) };
        write(native, &self.bytes.borrow())?;
        self.changed.set(false);
        self.fresh.set(false);
        done_with(native);
        Ok(())
    }

    /// This process is the one that changes it, and has it as it is.
    fn own_turn(&self) -> Result<(), u64> {
        let native = self.native.borrow().clone();
        if let Some(native) = native.filter(|_| !self.changed.get() && family::board().is_some()) {
            wait_for(&native, true)?;
            self.read_again(&native)?;
        }
        Ok(())
    }
    /// The same to read it.
    fn look_again(&self) {
        let native = self.native.borrow().clone();
        if let Some(native) = native.filter(|_| !self.changed.get() && family::board().is_some()) {
            // One that never comes to an end leaves it as it was.
            let _ = wait_for(&native, false).and_then(|()| self.read_again(&native));
        }
    }
    /// Another process may have saved it since.
    fn read_again(&self, native: &str) -> Result<(), u64> {
        let Some(board) = family::board() else { return Ok(()) };
        let now = board.sequence();
        if !board.changed(hash(native), self.seen.get()) {
            self.seen.set(now);
            return Ok(());
        }
        match look(native).and_then(|info| have(native).map(|file| (info, file))) {
            Ok((info, file)) => {
                let held = Held { native: native.into(), file: RefCell::new(Some(file)), used: Cell::new(0), size: info.size, date: info.date };
                *self.bytes.borrow_mut() = held.all()?;
                self.date.set(info.date);
            }
            // Removed: who has it open goes on with it.
            Err(ENOENT) => *self.native.borrow_mut() = None,
            Err(errno) => return Err(errno),
        }
        self.seen.set(now);
        Ok(())
    }
    pub fn is_changed(&self) -> bool {
        self.changed.get()
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        if let Err(errno) = self.save() {
            println!("{}: {} was not saved (error {})", crate::kind::name(), self.native.borrow().as_deref().unwrap_or(""), errno);
        }
    }
}

/// The name of a file of ours as the calls that change one take it.
fn own(native: &str) -> &str {
    native.strip_prefix(kind::own()).unwrap_or(native)
}

fn write(native: &str, bytes: &[u8]) -> Result<(), u64> {
    // WolfOS has room for two files being saved at a time, for all programs.
    for _ in 0..300 {
        let done = NewFile::create(own(native)).and_then(|mut file| {
            file.write(bytes)?;
            file.save()
        });
        match done {
            Err(EAGAIN | ENOMEM | EBUSY | EMFILE) => wolfos::sleep(1),
            done => return done,
        }
    }
    Err(EBUSY)
}

fn hold(native: &str, info: &wolfos::Info) -> Result<Held, u64> {
    Ok(Held { native: native.into(), file: RefCell::new(Some(have(native)?)), used: Cell::new(0), size: info.size, date: info.date })
}

fn have(native: &str) -> Result<File, u64> {
    for _ in 0..300 {
        match File::open(native) {
            Ok(file) => return Ok(file),
            Err(EAGAIN | ENOMEM | EMFILE) => wolfos::sleep(1),
            Err(errno) => return Err(errno),
        }
    }
    Err(EMFILE)
}

/// How many files the family has saved: asked before one is read, so that what
/// is saved meanwhile is not missed.
fn sequence() -> u32 {
    family::board().map_or(0, |board| board.sequence())
}

/// A file without a name that has these bytes.
pub fn nameless(bytes: Vec<u8>) -> Rc<Body> {
    keep(None, bytes, 0, 0)
}

fn keep(native: Option<String>, bytes: Vec<u8>, date: u64, seen: u32) -> Rc<Body> {
    let body = Rc::new(Body::Kept(Kept { seen: Cell::new(seen), native: RefCell::new(native), bytes: RefCell::new(bytes), changed: Cell::new(false), fresh: Cell::new(false), date: Cell::new(date) }));
    let mut open = OPEN.get();
    open.retain(|body| body.strong_count() != 0);
    open.push(Rc::downgrade(&body));
    body
}

/// What a path is.
pub enum What {
    File(Rc<Body>),
    Folder,
    Device(Device),
    Told(Told),
}

/// Where a path is on the volume, without a `/` at its end.
fn native(full: &str) -> Result<String, u64> {
    let found = match path::place(full).ok_or(ENOENT)? {
        Place::Own(rest) => format!("{}{rest}", kind::own()),
        Place::Whole(rest) => rest,
        Place::Program => native(&program())?,
        Place::Device(_) | Place::Devices | Place::Told(_) | Place::Proc(_) => return Err(EACCES),
    };
    let found = found.trim_end_matches('/');
    if path::fits(found) { Ok(found.into()) } else { Err(ENAMETOOLONG) }
}

/// The same for what is to be changed.
fn mine(full: &str) -> Result<String, u64> {
    match path::place(full) {
        // What is a link is only made by `link_to`.
        Some(Place::Own(rest)) if rest.split('/').any(|name| name.ends_with(path::LINK)) => Err(EINVAL),
        Some(Place::Own(rest)) if !rest.is_empty() => native(full),
        Some(Place::Own(_)) => Err(EBUSY),
        Some(Place::Whole(_)) => Err(EROFS),
        _ => Err(EACCES),
    }
}

/// The file a link at this path is in.
fn link_file(full: &str) -> Result<String, u64> {
    let native = mine(full)? + path::LINK;
    if path::fits(&native) { Ok(native) } else { Err(ENAMETOOLONG) }
}
/// Where the link at this path goes, if one is there.
pub fn link(full: &str) -> Option<String> {
    let native = link_file(full).ok()?;
    let info = wolfos::file_info(&native).ok().filter(|info| !info.folder && (1..path::MOST as u64).contains(&info.size))?;
    if look(&mine(full).ok()?).is_ok() {
        return None;
    }
    String::from_utf8(hold(&native, &info).ok()?.all().ok()?).ok()
}
pub fn link_to(to: &str, full: &str) -> Result<(), u64> {
    let native = link_file(full)?;
    if about(full).is_ok() || link(full).is_some() {
        return Err(EEXIST);
    }
    write(&native, to.as_bytes())
}
/// Take the link away that a file of the same name goes before.
pub fn drop_link(full: &str) -> Result<(), u64> {
    wolfos::remove(own(&link_file(full)?))
}
/// A new version of a file, however large, written from the front.
pub fn begin(full: &str) -> Result<NewFile, u64> {
    let native = mine(full)?;
    for _ in 0..300 {
        match NewFile::create(own(&native)) {
            Err(EAGAIN | ENOMEM | EBUSY | EMFILE) => wolfos::sleep(1),
            done => return done,
        }
    }
    Err(EBUSY)
}
/// The path without links in it.
pub fn follow(here: &str, text: &str, last: bool) -> Result<String, u64> {
    path::follow(here, text, last, &mut |full| {
        let native = match path::place(full) {
            Some(Place::Own(rest)) if !rest.is_empty() => native(full)?,
            _ => return Ok(path::Seen::There),
        };
        Ok(if opened(&native).is_some() || look(&native).is_ok() { path::Seen::There } else { link(full).map_or(path::Seen::Nothing, path::Seen::Link) })
    })
}

static PROGRAM: Global<String> = Global::new(String::new());
/// The path of the running program.
pub fn program() -> String {
    PROGRAM.get().clone()
}
pub fn set_program(full: &str) {
    *PROGRAM.get() = full.into();
}

/// A new file at this place that only this process has yet.
fn fresh(native: &str) -> Option<Rc<Body>> {
    opened(native).filter(|body| matches!(&**body, Body::Kept(kept) if kept.fresh.get()))
}

fn look(native: &str) -> Result<wolfos::Info, u64> {
    if native.is_empty() || native == kind::own().trim_end_matches('/') {
        // Nothing may ever have been written there; it is there all the same.
        return Ok(wolfos::Info { size: 0, folder: true, own: true, date: 0 });
    }
    // Another process may have more of it than the volume.
    let _ = wait_for(native, false);
    match wolfos::file_info(native) {
        Err(ENOENT) if let Some(body) = fresh(native) => Ok(wolfos::Info { size: body.size(), folder: false, own: true, date: body.date() }),
        info => info,
    }
}

/// Where a path is; who the person is said is told if the volume doesn't have it.
fn place(full: &str) -> Option<Place> {
    match full {
        "/etc/passwd" | "/etc/group" if native(full).is_ok_and(|native| look(&native).is_err()) => {
            Some(Place::Told(if full == "/etc/group" { Told::Groups } else { Told::People }))
        }
        _ => match wolfos_linuxabi::theme::file(full) {
            // A person's own goes before it, and they may want none of it.
            Some(file) if native(full).is_ok_and(|native| look(&native).is_err()) && !wolfos::Window::look().apart => Some(Place::Told(Told::Theme(file))),
            _ => path::place(full),
        },
    }
}

/// What volume a path is on.
pub fn volume(full: &str) -> Result<Volume, u64> {
    about(full)?;
    let memory = |kind| Volume { kind, ..Volume::default() };
    Ok(match path::place(full) {
        Some(Place::Told(_) | Place::Proc(_) | Place::Program) => memory(Volume::PROC),
        Some(Place::Device(_) | Place::Devices) => Volume { writes: true, ..memory(Volume::MEMORY) },
        place => {
            let (all, free) = wolfos::volume_room()?;
            Volume { kind: Volume::WOLFFS, all, free, writes: matches!(place, Some(Place::Own(_))) }
        }
    })
}

pub fn about(full: &str) -> Result<About, u64> {
    let number = path::number(full);
    let info = match place(full).ok_or(ENOENT)? {
        Place::Device(_) => return Ok(About { number, mode: record::DEVICE | 0o666, ..About::default() }),
        Place::Told(_) => wolfos::Info { size: 0, folder: false, own: false, date: 0 },
        Place::Devices | Place::Proc(_) => wolfos::Info { size: 0, folder: true, own: false, date: 0 },
        _ => {
            let native = native(full).map_err(|errno| if errno == EACCES { ENOENT } else { errno })?;
            match opened(&native) {
                Some(body) => wolfos::Info { size: body.size(), folder: false, own: native.starts_with(kind::own()), date: body.date() },
                None => look(&native)?,
            }
        }
    };
    let writes = if info.own { 0o200 } else { 0 };
    // WolfOS doesn't mark programs: every file may be tried.
    let mode = if info.folder { record::FOLDER | 0o555 | writes } else { record::FILE | 0o555 | writes };
    Ok(About { number, mode, size: if info.folder { 4096 } else { info.size }, date: info.date })
}

/// The same through links, and where it is; of a link itself if it is the last and that
/// is not to be followed.
pub fn found(full: &str, last: bool) -> Result<About, u64> {
    match about(full) {
        Err(ENOENT) => {}
        known => return known,
    }
    let real = follow("/", full, last)?;
    if !last && let Some(to) = link(&real) {
        return Ok(About { number: path::number(&real), mode: record::LINK | 0o777, size: to.len() as u64, ..About::default() });
    }
    if real == full { Err(ENOENT) } else { about(&real) }
}

pub fn is_file(full: &str) -> bool {
    about(full).is_ok_and(|about| about.mode & 0o170_000 == record::FILE)
}
pub fn is_folder(full: &str) -> bool {
    about(full).is_ok_and(|about| about.mode & 0o170_000 == record::FOLDER)
}

/// How a file is to be opened.
#[derive(Clone, Copy, Default)]
pub struct How {
    pub writes: bool,
    pub makes: bool,
    /// It must not be there yet.
    pub new: bool,
    pub empties: bool,
}

/// The same through links, and its real path. With `stays` the last may be none.
pub fn open_found(full: &str, how: How, stays: bool) -> Result<(What, String), u64> {
    let new = how.new && how.makes;
    if !new {
        match open(full, How { makes: false, ..how }) {
            Err(ENOENT) => {}
            done => return done.map(|what| (what, full.into())),
        }
    }
    let real = follow("/", full, !new && !stays)?;
    if (new || stays) && link(&real).is_some() {
        return Err(if new { EEXIST } else { ELOOP });
    }
    if real == full && !how.makes { Err(ENOENT) } else { open(&real, how).map(|what| (what, real)) }
}

pub fn open(full: &str, how: How) -> Result<What, u64> {
    match if how.writes || how.makes { path::place(full) } else { place(full) } {
        Some(Place::Device(device)) => return Ok(What::Device(device)),
        Some(Place::Told(told)) => return if how.writes || how.empties { Err(EACCES) } else { Ok(What::Told(told)) },
        Some(Place::Devices | Place::Proc(_)) => return if how.writes { Err(EISDIR) } else { Ok(What::Folder) },
        // Nothing can be made there.
        None => return Err(if how.makes { EACCES } else { ENOENT }),
        _ => {}
    }
    let native = native(full)?;
    let (seen, there) = (sequence(), opened(&native));
    if let Some(body) = there {
        if how.new && how.makes {
            return Err(EEXIST);
        }
        if how.writes || how.empties {
            mine(full)?;
        }
        if how.empties {
            body.cut(0)?;
        }
        return Ok(What::File(body));
    }
    let info = match look(&native) {
        Ok(info) => info,
        Err(ENOENT) if how.makes => {
            mine(full)?;
            let is_shared = family::others().is_some();
            if is_shared {
                // Saved at once: others may look whether it is there.
                write(&native, &[])?;
            } else if !look(path::split(&native).0)?.folder {
                return Err(ENOTDIR);
            }
            let body = keep(Some(native), Vec::new(), time::day() / time::SECOND, seen);
            if let Body::Kept(kept) = &*body {
                // Alone, it is saved once, with what is written to it.
                kept.changed.set(!is_shared);
                kept.fresh.set(!is_shared);
            }
            return Ok(What::File(body));
        }
        Err(errno) => return Err(errno),
    };
    if how.new && how.makes {
        return Err(EEXIST);
    }
    if info.folder {
        return if how.writes || how.makes { Err(EISDIR) } else { Ok(What::Folder) };
    }
    if !how.writes && !how.empties {
        if info.size > SMALL {
            return Ok(What::File(held(hold(&native, &info)?)));
        }
        return whole(native).map(What::File);
    }
    mine(full)?;
    if how.empties {
        let body = keep(Some(native), Vec::new(), info.date, seen);
        body.cut(0)?;
        return Ok(What::File(body));
    }
    if info.size > MOST {
        return Err(EFBIG);
    }
    whole(native).map(What::File)
}

/// A file of ours, as it is now: its size is asked for after `sequence`, so that
/// one who saves it in between is seen later.
fn whole(native: String) -> Result<Rc<Body>, u64> {
    let seen = sequence();
    let held = hold(&native, &look(&native)?)?;
    let date = held.date;
    Ok(keep(Some(native), held.all()?, date, seen))
}

impl Held {
    fn all(self) -> Result<Vec<u8>, u64> {
        let size = self.size as usize;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(size).map_err(|_| ENOMEM)?;
        bytes.resize(size, 0);
        let count = Body::Held(self).read(0, &mut bytes)?;
        bytes.truncate(count);
        Ok(bytes)
    }
}

/// Save every open file that was written.
pub fn save_all() -> Result<(), u64> {
    let open: Vec<Rc<Body>> = OPEN.get().iter().filter_map(Weak::upgrade).collect();
    open.iter().map(|body| body.save()).fold(Ok(()), |all, one| all.and(one))
}

/// Whether any was written since.
pub fn are_changed() -> bool {
    OPEN.get().iter().filter_map(Weak::upgrade).any(|body| matches!(&*body, Body::Kept(kept) if kept.is_changed()))
}

/// Everything saved stays if the power goes.
pub fn sync() -> Result<(), u64> {
    loop {
        match wolfos::sync(1000) {
            Err(EAGAIN) => {}
            // Files that are only in memory: there is nothing more to do.
            Err(ENODEV) => return Ok(()),
            done => return done,
        }
    }
}

pub fn remove(full: &str, folder: bool) -> Result<(), u64> {
    let native = mine(full)?;
    if link(full).is_some() {
        return if folder { Err(ENOTDIR) } else { wolfos::remove(own(&link_file(full)?)) };
    }
    let info = look(&native)?;
    match (folder, info.folder) {
        (true, false) => return Err(ENOTDIR),
        (false, true) => return Err(EISDIR),
        _ => {}
    }
    wait_for(&native, true)?;
    let is_fresh = fresh(&native).is_some();
    let gone = wolfos::remove(own(&native));
    done_with(&native);
    if !is_fresh || gone != Err(ENOENT) {
        gone?;
    }
    // Who has it open goes on with it; nobody else finds it.
    if let Some(Body::Kept(kept)) = opened(&native).as_deref() {
        *kept.native.borrow_mut() = None;
    }
    Ok(())
}

pub fn make_folder(full: &str) -> Result<(), u64> {
    if about(full).is_ok() || link(full).is_some() {
        return Err(EEXIST);
    }
    wolfos::make_folder(own(&mine(full)?))
}

pub fn rename(from: &str, to: &str, over: bool) -> Result<(), u64> {
    let (source, place) = (mine(from)?, mine(to)?);
    if link(from).is_some() {
        let there = look(&place).ok();
        match there {
            _ if source == place => return Ok(()),
            Some(there) if over && there.folder => return Err(EISDIR),
            _ if !over && (there.is_some() || link(to).is_some()) => return Err(EEXIST),
            _ => {}
        }
        // The file that is there goes before the link until it is gone.
        wolfos::rename(own(&link_file(from)?), own(&link_file(to)?))?;
        return if there.is_some() { remove(to, false) } else { Ok(()) };
    }
    let what = look(&source)?;
    let over_link = link(to).is_some();
    if over_link && (!over || what.folder) {
        return Err(if over { ENOTDIR } else { EEXIST });
    }
    match look(&place) {
        _ if source == place => return Ok(()),
        Ok(_) if !over => return Err(EEXIST),
        Ok(there) if there.folder && !what.folder => return Err(EISDIR),
        Ok(there) if !there.folder && what.folder => return Err(ENOTDIR),
        // An empty folder makes way for another.
        Ok(there) if there.folder => wolfos::remove(own(&place))?,
        _ => {}
    }
    // One that is open is saved under its old name first, and goes on under the
    // new one; what was open there is not that file any more.
    let open = opened(&source);
    if let Some(body) = &open {
        body.save()?;
    }
    if what.folder {
        save_all()?;
    }
    let gone = opened(&place);
    wait_for(&place, true)?;
    let done = wolfos::rename(own(&source), own(&place));
    done_with(&source);
    done_with(&place);
    done?;
    // What came goes before the link that was there.
    if over_link {
        wolfos::remove(own(&link_file(to)?))?;
    }
    if let Some(Body::Kept(kept)) = gone.as_deref() {
        *kept.native.borrow_mut() = None;
    }
    if let Some(Body::Kept(kept)) = open.as_deref() {
        *kept.native.borrow_mut() = Some(place.clone());
    }
    if what.folder {
        // And all that are open in a folder.
        let under = source + "/";
        for body in OPEN.get().iter().filter_map(Weak::upgrade) {
            if let Body::Kept(kept) = &*body {
                let mut native = kept.native.borrow_mut();
                if let Some(rest) = native.as_ref().and_then(|n| n.strip_prefix(&under)) {
                    *native = Some(format!("{place}/{rest}"));
                }
            }
        }
    }
    Ok(())
}

/// A path of WolfOS's own for the program.
pub fn from_native(path: &str) -> String {
    path::from_native(path, kind::own())
}

/// What is in a folder: name, and whether it is a folder.
pub fn entries(full: &str) -> Result<Vec<(String, bool)>, u64> {
    let mut all = Vec::new();
    match path::place(full) {
        Some(Place::Devices) => {
            all.extend(path::DEVICES.iter().map(|(name, _)| (String::from(*name), false)));
            return Ok(all);
        }
        Some(Place::Proc(there)) => return Ok(there),
        _ => {}
    }
    let native = native(full)?;
    let folder = if native.is_empty() { "/" } else { &native };
    // What is new and only in memory is there too.
    let open: Vec<Rc<Body>> = OPEN.get().iter().filter_map(Weak::upgrade).collect();
    for body in open {
        if matches!(&*body, Body::Kept(kept) if kept.fresh.get()) {
            // Who closes it learns if that fails.
            let _ = body.save();
        }
    }
    match wolfos::each_entry(folder, |name, folder| all.push((String::from(name), folder))) {
        Ok(_) => {}
        Err(ENOENT) if full == "/" => {}
        Err(errno) => return Err(errno),
    }
    Ok(all)
}

/// How many files of a folder are looked at closely at a time.
const CLOSELY: usize = 64;

/// What is at a path now, for who watches it, and what was there `before`. In a large
/// folder some files are looked at closely each time, in `turn`, and all by and by.
pub fn there(full: &str, before: &There, turn: usize) -> There {
    // What it is on the volume: what this process has not saved others don't see either.
    let mark = |full: &str| {
        let native = native(full).ok()?;
        wolfos::file_info(&native).ok().map(|info| (info.size, info.date))
    };
    if !is_folder(full) {
        return mark(full).map_or(There::Nothing, There::File);
    }
    let Ok(all) = entries(full) else { return There::Nothing };
    let old = |name: &str| if let There::Folder(old) = before { old.get(name).and_then(|entry| entry.mark) } else { None };
    let groups = all.len().div_ceil(CLOSELY).max(1);
    let entries = all.into_iter().enumerate().map(|(n, (name, folder))| {
        let mark = if !folder && n % groups == turn % groups { mark(&path::full(full, &name)) } else { old(&name) };
        let name = name.strip_suffix(path::LINK).map(String::from).unwrap_or(name);
        (name, notes::Entry { folder, mark })
    });
    There::Folder(entries.collect())
}
