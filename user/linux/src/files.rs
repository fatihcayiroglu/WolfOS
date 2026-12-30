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

use crate::{global::Global, time};
use wolfos::{File, NewFile};
use wolfos_linuxabi::{
    errno::*,
    path::{self, Device, Place},
    record::{self, About},
};

/// The folder this program may write in.
const OWN: &str = "data/linux/";
/// A file up to this size is read whole when it is opened: WolfOS has few open
/// files for all programs.
const SMALL: u64 = 256 * 1024;
/// The largest that is written: all of it is in memory.
const MOST: u64 = 16 * 1024 * 1024;

pub enum Body {
    Kept(Kept),
    Held(Held),
}

/// Contents in memory, the same for all who have the file open.
pub struct Kept {
    /// Where it is on the volume; None once it was removed there.
    native: RefCell<Option<String>>,
    bytes: RefCell<Vec<u8>>,
    /// Not saved yet.
    changed: Cell<bool>,
    date: Cell<u64>,
}

/// A file on the volume, as it was when it was opened.
pub struct Held {
    file: RefCell<File>,
    size: u64,
    date: u64,
}

static OPEN: Global<Vec<Weak<Body>>> = Global::new(Vec::new());

/// The kept file at a place on the volume.
fn opened(native: &str) -> Option<Rc<Body>> {
    OPEN.get().iter().filter_map(Weak::upgrade).find(|body| matches!(&**body, Body::Kept(kept) if kept.native.borrow().as_deref() == Some(native)))
}

impl Body {
    pub fn size(&self) -> u64 {
        match self {
            Self::Kept(kept) => kept.bytes.borrow().len() as u64,
            Self::Held(held) => held.size,
        }
    }
    pub fn date(&self) -> u64 {
        match self {
            Self::Kept(kept) => kept.date.get(),
            Self::Held(held) => held.date,
        }
    }

    /// Bytes from `at` on: how many there were.
    pub fn read(&self, at: u64, to: &mut [u8]) -> Result<usize, u64> {
        match self {
            Self::Kept(kept) => {
                let bytes = kept.bytes.borrow();
                let from = bytes.get(usize::try_from(at).unwrap_or(usize::MAX)..).unwrap_or(&[]);
                let count = from.len().min(to.len());
                to[..count].copy_from_slice(&from[..count]);
                Ok(count)
            }
            Self::Held(held) => {
                if at >= held.size || to.is_empty() {
                    return Ok(0);
                }
                let mut file = held.file.borrow_mut();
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
            Self::Held(_) => Err(EBADF),
        }
    }

    pub fn write(&self, at: u64, from: &[u8]) -> Result<(), u64> {
        let kept = self.kept()?;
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
        let kept = self.kept()?;
        if size > MOST {
            return Err(EFBIG);
        }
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
            Self::Held(_) => Ok(()),
        }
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
        Ok(())
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        if let Err(errno) = self.save() {
            println!("linux: {} was not saved (error {})", self.native.borrow().as_deref().unwrap_or(""), errno);
        }
    }
}

/// The name of a file of ours as the calls that change one take it.
fn own(native: &str) -> &str {
    native.strip_prefix(OWN).unwrap_or(native)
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
    for _ in 0..300 {
        match File::open(native) {
            Ok(file) => return Ok(Held { file: RefCell::new(file), size: info.size, date: info.date }),
            Err(EAGAIN | ENOMEM | EMFILE) => wolfos::sleep(1),
            Err(errno) => return Err(errno),
        }
    }
    Err(EMFILE)
}

fn keep(native: String, bytes: Vec<u8>, date: u64) -> Rc<Body> {
    let body = Rc::new(Body::Kept(Kept { native: RefCell::new(Some(native)), bytes: RefCell::new(bytes), changed: Cell::new(false), date: Cell::new(date) }));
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
}

/// Where a path is on the volume, without a `/` at its end.
fn native(full: &str) -> Result<String, u64> {
    let found = match path::place(full).ok_or(ENOENT)? {
        Place::Own(rest) => format!("{OWN}{rest}"),
        Place::Whole(rest) => rest,
        Place::Program => native(&program())?,
        Place::Device(_) | Place::Devices => return Err(EACCES),
    };
    if path::split(full).1.len() > path::NAME { Err(ENAMETOOLONG) } else { Ok(found.trim_end_matches('/').into()) }
}

/// The same for what is to be changed.
fn mine(full: &str) -> Result<String, u64> {
    match path::place(full) {
        Some(Place::Own(rest)) if !rest.is_empty() => native(full),
        Some(Place::Own(_)) => Err(EBUSY),
        Some(Place::Whole(_)) => Err(EROFS),
        _ => Err(EACCES),
    }
}

static PROGRAM: Global<String> = Global::new(String::new());
/// The path of the running program.
pub fn program() -> String {
    PROGRAM.get().clone()
}
pub fn set_program(full: &str) {
    *PROGRAM.get() = full.into();
}

fn look(native: &str) -> Result<wolfos::Info, u64> {
    if native.is_empty() || native == OWN.trim_end_matches('/') {
        // Nothing may ever have been written there; it is there all the same.
        return Ok(wolfos::Info { size: 0, folder: true, own: true, date: 0 });
    }
    wolfos::file_info(native)
}

pub fn about(full: &str) -> Result<About, u64> {
    let number = path::number(full);
    let info = match path::place(full).ok_or(ENOENT)? {
        Place::Device(_) => return Ok(About { number, mode: record::DEVICE | 0o666, ..About::default() }),
        Place::Devices => wolfos::Info { size: 0, folder: true, own: false, date: 0 },
        _ => {
            let native = native(full).map_err(|errno| if errno == EACCES { ENOENT } else { errno })?;
            match opened(&native) {
                Some(body) => wolfos::Info { size: body.size(), folder: false, own: native.starts_with(OWN), date: body.date() },
                None => look(&native)?,
            }
        }
    };
    let writes = if info.own { 0o200 } else { 0 };
    // WolfOS doesn't mark programs: every file may be tried.
    let mode = if info.folder { record::FOLDER | 0o555 | writes } else { record::FILE | 0o555 | writes };
    Ok(About { number, mode, size: if info.folder { 4096 } else { info.size }, date: info.date })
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

pub fn open(full: &str, how: How) -> Result<What, u64> {
    match path::place(full) {
        Some(Place::Device(device)) => return Ok(What::Device(device)),
        Some(Place::Devices) => return if how.writes { Err(EISDIR) } else { Ok(What::Folder) },
        // Nothing can be made there.
        None => return Err(if how.makes { EACCES } else { ENOENT }),
        _ => {}
    }
    let native = native(full)?;
    let there = opened(&native);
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
            // Saved at once: others may look whether it is there.
            write(&native, &[])?;
            return Ok(What::File(keep(native, Vec::new(), time::day() / time::SECOND)));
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
        let held = hold(&native, &info)?;
        if info.size > SMALL {
            return Ok(What::File(Rc::new(Body::Held(held))));
        }
        return whole(native, held).map(What::File);
    }
    mine(full)?;
    if how.empties {
        let body = keep(native, Vec::new(), info.date);
        body.cut(0)?;
        return Ok(What::File(body));
    }
    if info.size > MOST {
        return Err(EFBIG);
    }
    let held = hold(&native, &info)?;
    whole(native, held).map(What::File)
}

fn whole(native: String, held: Held) -> Result<Rc<Body>, u64> {
    let (size, date) = (held.size as usize, held.date);
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size).map_err(|_| ENOMEM)?;
    bytes.resize(size, 0);
    let count = Body::Held(held).read(0, &mut bytes)?;
    bytes.truncate(count);
    Ok(keep(native, bytes, date))
}

/// Save every open file that was written.
pub fn save_all() -> Result<(), u64> {
    let open: Vec<Rc<Body>> = OPEN.get().iter().filter_map(Weak::upgrade).collect();
    open.iter().map(|body| body.save()).fold(Ok(()), |all, one| all.and(one))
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
    let info = look(&native)?;
    match (folder, info.folder) {
        (true, false) => return Err(ENOTDIR),
        (false, true) => return Err(EISDIR),
        _ => {}
    }
    wolfos::remove(own(&native))?;
    // Who has it open goes on with it; nobody else finds it.
    if let Some(Body::Kept(kept)) = opened(&native).as_deref() {
        *kept.native.borrow_mut() = None;
    }
    Ok(())
}

pub fn make_folder(full: &str) -> Result<(), u64> {
    if about(full).is_ok() {
        return Err(EEXIST);
    }
    wolfos::make_folder(own(&mine(full)?))
}

pub fn rename(from: &str, to: &str, over: bool) -> Result<(), u64> {
    let (source, place) = (mine(from)?, mine(to)?);
    let what = look(&source)?;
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
    wolfos::rename(own(&source), own(&place))?;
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
    path::from_native(path, OWN)
}

/// What is in a folder: name, and whether it is a folder.
pub fn entries(full: &str) -> Result<Vec<(String, bool)>, u64> {
    let mut all = Vec::new();
    if full == "/dev" {
        all.extend(path::DEVICES.iter().map(|(name, _)| (String::from(*name), false)));
        return Ok(all);
    }
    let native = native(full)?;
    let folder = if native.is_empty() { "/" } else { &native };
    match wolfos::each_entry(folder, |name, folder| all.push((String::from(name), folder))) {
        Ok(_) => {}
        Err(ENOENT) if full == "/" => {}
        Err(errno) => return Err(errno),
    }
    Ok(all)
}
