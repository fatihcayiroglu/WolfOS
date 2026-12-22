//! WolfFiles (ADR-0335): the desktop's file browser over a WolfFS volume.
//!
//! The volume lives on a RAM disk the caller owns: it is formatted, mounted
//! and given a few starting files at boot through WolfFS's own
//! transactions, so everything WolfFiles shows was written and is read
//! back through WolfFS, CRCs checked. Nothing is kept across a reboot.
//! Pure: no devices, no allocation; the desk draws `text` into a terminal
//! window.

#[cfg(test)]
#[path = "wolffs.rs"]
pub mod wolffs;

#[cfg(not(test))]
use crate::wolffs;
pub use wolffs::PATH_BYTES;
pub use wolffs::Disk;
pub use wolffs::Error;
use wolffs::{Entry, IoError, NAME_BYTES, Volume};

/// Bytes per RAM disk block.
pub const BLOCK: usize = 512;
/// The RAM disk: 512 blocks, 256 KiB.
pub const RAM_BLOCKS: usize = 512;
pub const RAM_BYTES: usize = BLOCK * RAM_BLOCKS;
/// The most entries one directory listing shows.
pub const MAX_LIST: usize = 32;
/// The most bytes of a file the viewer holds.
pub const VIEW_BYTES: usize = 1024;

/// What the volume starts with: directories (no contents) and files.
pub const SEED: [(&str, Option<&[u8]>); 6] = [
    ("docs", None),
    ("notes", None),
    (
        "docs/readme.txt",
        Some(b"WolfOS: an independent operating system with its own Rust kernel.\nThese files live in WolfFS on a RAM disk: written through\nWolfFS transactions at boot and read back with their CRCs checked.\nNothing here survives a reboot.\n"),
    ),
    (
        "docs/keys.txt",
        Some(b"Alt-Tab      switch windows\nLeft GUI     open the launcher\nUp/Down      move in a list\nEnter        open a folder or file\nBackspace    up one folder, or close a file\n"),
    ),
    ("notes/today.txt", Some(b"Try WolfFiles from the taskbar or the launcher.\n")),
    ("hello.txt", Some(b"Hello from WolfFS.\n")),
];

/// A disk in memory, `BLOCK`-byte blocks. Writes land at once; `flush`
/// has nothing to wait for.
pub struct RamDisk<'a> {
    bytes: &'a mut [u8],
}

impl<'a> RamDisk<'a> {
    /// Whole blocks of `bytes`; the rest is unused.
    pub fn new(bytes: &'a mut [u8]) -> Self {
        Self { bytes }
    }
}

impl Disk for RamDisk<'_> {
    fn block_size(&self) -> usize {
        BLOCK
    }

    fn blocks(&self) -> u64 {
        (self.bytes.len() / BLOCK) as u64
    }

    fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> {
        let at = usize::try_from(lba).map_err(|_| IoError)?.checked_mul(BLOCK).ok_or(IoError)?;
        let src = self.bytes.get(at..at + BLOCK).ok_or(IoError)?;
        block.get_mut(..BLOCK).ok_or(IoError)?.copy_from_slice(src);
        Ok(())
    }

    fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
        let at = usize::try_from(lba).map_err(|_| IoError)?.checked_mul(BLOCK).ok_or(IoError)?;
        let dst = self.bytes.get_mut(at..at + BLOCK).ok_or(IoError)?;
        dst.copy_from_slice(block.get(..BLOCK).ok_or(IoError)?);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), IoError> {
        Ok(())
    }
}

/// Where the volume lives: the RAM disk, or a persistent disk (ADR-0342).
enum Store<'a> {
    Ram(RamDisk<'a>),
    Disk(&'a mut dyn Disk),
}

impl Disk for Store<'_> {
    fn block_size(&self) -> usize {
        match self {
            Store::Ram(ram) => ram.block_size(),
            Store::Disk(disk) => disk.block_size(),
        }
    }
    fn blocks(&self) -> u64 {
        match self {
            Store::Ram(ram) => ram.blocks(),
            Store::Disk(disk) => disk.blocks(),
        }
    }
    fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> {
        match self {
            Store::Ram(ram) => ram.read(lba, block),
            Store::Disk(disk) => disk.read(lba, block),
        }
    }
    fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
        match self {
            Store::Ram(ram) => ram.write(lba, block),
            Store::Disk(disk) => disk.write(lba, block),
        }
    }
    fn flush(&mut self) -> Result<(), IoError> {
        match self {
            Store::Ram(ram) => ram.flush(),
            Store::Disk(disk) => disk.flush(),
        }
    }
}

/// Blocks at the start of a disk that must all read as zero before
/// `format_disk` writes a volume there: it never formats a disk in use.
pub const BLANK_BLOCKS: u64 = 64;

/// Why a persistent disk was not used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskError {
    /// Its blocks are not WolfFS's size.
    BlockSize,
    /// It holds data and is not a WolfFS volume: left as it is.
    NotBlank,
    Fs(Error),
}

/// What a key did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    None,
    /// The selection moved, a folder opened or closed, or a file closed.
    Changed,
    /// A file was read and checked: its size.
    Opened(usize),
    /// A file could not be read, or a change was refused.
    Failed(Error),
    /// A WolfFS transaction created, renamed, copied, deleted or moved an
    /// entry.
    Committed,
    /// Open this file in WolfEditor (`edit_path` holds its path).
    Edit,
}

const UP: u16 = 0x52;
const DOWN: u16 = 0x51;
const ENTER: u16 = 0x28;
const KEYPAD_ENTER: u16 = 0x58;
const BACKSPACE: u16 = 0x2a;
const ESCAPE: u16 = 0x29;
const DELETE: u16 = 0x4c;
const KEY_X: u16 = 0x1b;
const KEY_V: u16 = 0x19;
const KEY_C: u16 = 0x06;
const KEY_E: u16 = 0x08;
const KEY_F: u16 = 0x09;
const KEY_I: u16 = 0x0c;
const KEY_N: u16 = 0x11;
const KEY_S: u16 = 0x16;
const F2: u16 = 0x3b;
const F3: u16 = 0x3c;

/// The most bytes a copied file may hold.
pub const COPY_BYTES: usize = 8192;

/// A line of text being typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    NewFolder,
    NewFile,
    Rename,
    Search,
}

#[derive(Clone, Copy)]
struct Prompt {
    ask: Ask,
    text: [u8; NAME_BYTES],
    len: usize,
}

impl Prompt {
    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.text[..self.len]).unwrap_or("")
    }
}

/// A path held between WolfFS calls.
#[derive(Clone, Copy)]
struct Held {
    bytes: [u8; PATH_BYTES],
    len: usize,
}

impl Held {
    fn of(path: &str) -> Self {
        let mut bytes = [0u8; PATH_BYTES];
        let len = path.len().min(PATH_BYTES);
        bytes[..len].copy_from_slice(&path.as_bytes()[..len]);
        Self { bytes, len }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }

    /// The last name on the path.
    fn name(&self) -> &str {
        self.as_str().rsplit('/').next().unwrap_or("")
    }
}

/// What the last line of the window says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    None,
    /// Delete was pressed once on this entry; again deletes it.
    ConfirmDelete,
    Deleted,
    /// X was pressed: V in another folder moves the entry there.
    Cut,
    Moved,
    /// C was pressed: V copies the file into the folder shown.
    Copied,
    Pasted,
    Created,
    Renamed,
    /// I was pressed on the selected entry.
    Properties,
    Refused(Error),
}

pub struct Files<'a> {
    disk: Store<'a>,
    scratch: [u8; BLOCK],
    volume: Option<Volume>,
    /// Why the volume is missing, if it is.
    error: Option<Error>,
    /// The directory shown; 0 is the root.
    dir: u16,
    selected: usize,
    view: [u8; VIEW_BYTES],
    /// The length of the file shown, if one is.
    viewing: Option<usize>,
    /// The entry Delete was pressed on once, awaiting a second press.
    confirm: Option<Held>,
    /// The entry X cut (or C copied, with `copying`), for V.
    cut: Option<Held>,
    copying: bool,
    note: Note,
    /// A name or search being typed.
    prompt: Option<Prompt>,
    /// Only entries whose names contain this are listed.
    search: Option<Prompt>,
    /// Files by size, largest first, instead of by name.
    by_size: bool,
    /// The file WolfEditor should open.
    edit: Option<Held>,
    copy: [u8; COPY_BYTES],
}

impl<'a> Files<'a> {
    /// Format the RAM disk with WolfFS, mount it and write `SEED`, each
    /// step a WolfFS transaction. A failure leaves WolfFiles showing why.
    /// The kernel starts its static in place instead.
    #[cfg(test)]
    pub fn start(bytes: &'a mut [u8]) -> Self {
        let mut files = Self::closed();
        files.start_in_place(bytes);
        files
    }

    /// WolfFiles with no disk yet, built at compile time: it is tens of
    /// KiB, so the kernel keeps it in a static and starts it there with
    /// [`start_in_place`](Self::start_in_place), never passing it through
    /// the stack.
    pub const fn closed() -> Self {
        Self {
            disk: Store::Ram(RamDisk { bytes: &mut [] }),
            scratch: [0; BLOCK],
            volume: None,
            error: Some(Error::NotFormatted),
            dir: 0,
            selected: 0,
            view: [0; VIEW_BYTES],
            viewing: None,
            confirm: None,
            cut: None,
            copying: false,
            note: Note::None,
            prompt: None,
            search: None,
            by_size: false,
            edit: None,
            copy: [0; COPY_BYTES],
        }
    }

    /// [`start`](Self::start), in place: whatever was shown is dropped.
    pub fn start_in_place(&mut self, bytes: &'a mut [u8]) {
        self.disk = Store::Ram(RamDisk::new(bytes));
        self.volume = None;
        self.error = None;
        self.home();
        self.cut = None;
        self.copying = false;
        self.by_size = false;
        self.edit = None;
        if let Err(error) = self.seed() {
            self.volume = None;
            self.error = Some(error);
        }
    }

    fn seed(&mut self) -> Result<(), Error> {
        wolffs::format(&mut self.disk, &mut self.scratch)?;
        let mut volume = Volume::mount(&mut self.disk, &mut self.scratch)?;
        for (path, contents) in SEED {
            match contents {
                None => volume.mkdir(&mut self.disk, &mut self.scratch, path)?,
                Some(data) => volume.write(&mut self.disk, &mut self.scratch, path, data)?,
            }
        }
        // Mount again: what WolfFiles shows is what the disk holds.
        self.volume = Some(Volume::mount(&mut self.disk, &mut self.scratch)?);
        Ok(())
    }

    /// The disk's bytes, to damage them in tests.
    #[cfg(test)]
    fn disk_bytes(&mut self) -> &mut [u8] {
        match &mut self.disk {
            Store::Ram(ram) => ram.bytes,
            Store::Disk(_) => &mut [],
        }
    }

    /// Whether the volume is on a persistent disk.
    pub fn on_disk(&self) -> bool {
        matches!(self.disk, Store::Disk(_))
    }

    /// Use the WolfFS volume on `disk` from now on, in place of the RAM
    /// disk, if it mounts. Otherwise nothing changes and `disk` comes back.
    pub fn use_disk(&mut self, disk: &'a mut dyn Disk) -> Result<(), (&'a mut dyn Disk, DiskError)> {
        if disk.block_size() != BLOCK {
            return Err((disk, DiskError::BlockSize));
        }
        let mut store = Store::Disk(disk);
        match Volume::mount(&mut store, &mut self.scratch) {
            Ok(volume) => {
                self.switch(store, volume);
                Ok(())
            }
            Err(error) => match store {
                Store::Disk(disk) => Err((disk, DiskError::Fs(error))),
                Store::Ram(_) => unreachable!("built as a disk"),
            },
        }
    }

    /// Make a new, empty WolfFS volume on `disk` and use it, but only if
    /// its first `BLANK_BLOCKS` blocks are all zero: a disk with data on
    /// it is never formatted. The RAM disk's files are not copied.
    pub fn format_disk(&mut self, disk: &'a mut dyn Disk) -> Result<(), (&'a mut dyn Disk, DiskError)> {
        if disk.block_size() != BLOCK {
            return Err((disk, DiskError::BlockSize));
        }
        for lba in 0..BLANK_BLOCKS.min(disk.blocks()) {
            if disk.read(lba, &mut self.scratch).is_err() {
                return Err((disk, DiskError::Fs(Error::Io)));
            }
            if self.scratch.iter().any(|byte| *byte != 0) {
                return Err((disk, DiskError::NotBlank));
            }
        }
        let mut store = Store::Disk(disk);
        let made = wolffs::format(&mut store, &mut self.scratch)
            .and_then(|()| Volume::mount(&mut store, &mut self.scratch));
        match (made, store) {
            (Ok(volume), store) => {
                self.switch(store, volume);
                Ok(())
            }
            (Err(error), Store::Disk(disk)) => Err((disk, DiskError::Fs(error))),
            (Err(_), Store::Ram(_)) => unreachable!("built as a disk"),
        }
    }

    fn switch(&mut self, store: Store<'a>, volume: Volume) {
        self.disk = store;
        self.volume = Some(volume);
        self.error = None;
        self.home();
        self.cut = None;
        self.copying = false;
        self.edit = None;
    }

    /// Back to the root, first entry selected, no file shown: how
    /// WolfFiles opens after it was closed.
    pub fn home(&mut self) {
        self.dir = 0;
        self.selected = 0;
        self.viewing = None;
        self.confirm = None;
        self.cut = None;
        self.copying = false;
        self.note = Note::None;
        self.prompt = None;
        self.search = None;
    }

    /// After the volume changed elsewhere (WolfShell): back to the root if
    /// the folder shown is gone, and nothing marked that no longer exists.
    pub fn refresh(&mut self) {
        let Some(volume) = &self.volume else { return };
        if self.dir != 0 && !volume.entries().any(|e| e.id() == Some(self.dir)) {
            self.home();
            return;
        }
        if self.cut.is_some_and(|cut| volume.find(cut.as_str()).is_none()) {
            self.cut = None;
            self.copying = false;
        }
        self.confirm = None;
        self.viewing = None;
        let mut list = [None; MAX_LIST];
        let n = self.listing(&mut list);
        self.selected = self.selected.min(n.saturating_sub(1));
    }

    /// The file WolfEditor should open, after `Event::Edit`.
    pub fn edit_path(&self) -> Option<&str> {
        self.edit.as_ref().map(Held::as_str)
    }

    /// Read a whole file for WolfEditor; its length.
    pub fn read_file(&mut self, path: &str, out: &mut [u8]) -> Result<usize, Error> {
        let volume = self.volume.as_ref().ok_or(Error::NotFormatted)?;
        volume.read(&mut self.disk, &mut self.scratch, path, out)
    }

    /// Write a whole file for WolfEditor, in one WolfFS transaction.
    pub fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), Error> {
        let volume = self.volume.as_mut().ok_or(Error::NotFormatted)?;
        volume.write(&mut self.disk, &mut self.scratch, path, data)
    }

    /// Copy the file `from` to the new file `to`: read with its CRC
    /// checked, written in one transaction. Folders and names already
    /// taken are refused; a file over `COPY_BYTES` is too.
    pub fn copy_file(&mut self, from: &str, to: &str) -> Result<(), Error> {
        let volume = self.volume.as_mut().ok_or(Error::NotFormatted)?;
        if volume.find(to).is_some() {
            return Err(Error::AlreadyExists);
        }
        if volume.find(from).ok_or(Error::NotFound)?.is_dir() {
            return Err(Error::IsADirectory);
        }
        let len = volume.read(&mut self.disk, &mut self.scratch, from, &mut self.copy)?;
        volume.write(&mut self.disk, &mut self.scratch, to, &self.copy[..len])
    }

    /// The entry at `path`; the root has none.
    pub fn entry(&self, path: &str) -> Option<Entry> {
        self.volume.as_ref()?.find(path)
    }

    /// The folder at `path` (the root is `""`), folders first, then files
    /// by name, as WolfFiles lists them; how many, at most `MAX_LIST`.
    pub fn folder(&self, path: &str, out: &mut [Option<Entry>; MAX_LIST]) -> Result<usize, Error> {
        let volume = self.volume.as_ref().ok_or(Error::NotFormatted)?;
        let dir = if path.is_empty() {
            0
        } else {
            volume.find(path).ok_or(Error::NotFound)?.id().ok_or(Error::NotADirectory)?
        };
        *out = [None; MAX_LIST];
        let mut n = 0;
        for entry in volume.children(dir).take(MAX_LIST) {
            out[n] = Some(entry);
            n += 1;
        }
        sort(&mut out[..n], false);
        Ok(n)
    }

    /// Make the folder `path`, in one transaction.
    pub fn make_folder(&mut self, path: &str) -> Result<(), Error> {
        let volume = self.volume.as_mut().ok_or(Error::NotFormatted)?;
        volume.mkdir(&mut self.disk, &mut self.scratch, path)
    }

    /// Delete the file or empty folder `path`, in one transaction.
    pub fn remove(&mut self, path: &str) -> Result<(), Error> {
        let volume = self.volume.as_mut().ok_or(Error::NotFormatted)?;
        volume.remove(&mut self.disk, &mut self.scratch, path)
    }

    /// Move or rename `from` to `to`, in one transaction.
    pub fn rename(&mut self, from: &str, to: &str) -> Result<(), Error> {
        let volume = self.volume.as_mut().ok_or(Error::NotFormatted)?;
        volume.rename(&mut self.disk, &mut self.scratch, from, to)
    }

    /// Whether `path` names a file or folder on the volume.
    pub fn exists(&self, path: &str) -> bool {
        self.volume.as_ref().is_some_and(|volume| volume.find(path).is_some())
    }

    /// The volume's size in KiB.
    pub fn capacity_kib(&self) -> u64 {
        (self.disk.blocks() * BLOCK as u64) / 1024
    }

    /// `name` joined to the folder shown.
    fn here(&self, name: &str) -> Option<Held> {
        let mut path = [0u8; PATH_BYTES];
        let folder = self.path(&mut path);
        let mut out = [0u8; PATH_BYTES];
        let mut n = 0;
        for part in [folder, if folder.is_empty() { "" } else { "/" }, name] {
            out.get_mut(n..n + part.len())?.copy_from_slice(part.as_bytes());
            n += part.len();
        }
        Some(Held::of(core::str::from_utf8(&out[..n]).ok()?))
    }

    /// Enter on a prompt: create, rename or search, in one transaction
    /// where WolfFS is changed.
    fn answer(&mut self, prompt: Prompt) -> Event {
        let name = prompt.as_str();
        if prompt.ask == Ask::Search {
            self.search = (!name.is_empty()).then_some(prompt);
            self.selected = 0;
            self.note = Note::None;
            return Event::Changed;
        }
        if !wolffs::valid_name(name) {
            return self.refused(Error::BadName);
        }
        let Some(path) = self.here(name) else { return self.refused(Error::TooDeep) };
        let volume = self.volume.as_mut().unwrap();
        let done = match prompt.ask {
            Ask::NewFolder => volume.mkdir(&mut self.disk, &mut self.scratch, path.as_str()),
            Ask::NewFile => {
                if volume.find(path.as_str()).is_some() {
                    Err(Error::AlreadyExists)
                } else {
                    volume.write(&mut self.disk, &mut self.scratch, path.as_str(), b"")
                }
            }
            Ask::Rename => match self.selected_path() {
                Some(from) => self.volume.as_mut().unwrap().rename(&mut self.disk, &mut self.scratch, from.as_str(), path.as_str()),
                None => Err(Error::NotFound),
            },
            Ask::Search => unreachable!(),
        };
        if let Err(error) = done {
            return self.refused(error);
        }
        // Select what was made or renamed.
        let mut list = [None; MAX_LIST];
        let n = self.listing(&mut list);
        self.selected = list[..n].iter().position(|e| e.is_some_and(|e| e.name() == name)).unwrap_or(0);
        self.note = if prompt.ask == Ask::Rename { Note::Renamed } else { Note::Created };
        if prompt.ask == Ask::NewFile {
            self.edit = Some(path);
            return Event::Edit;
        }
        Event::Committed
    }

    /// Typed bytes while a prompt is open: printable ASCII but '/' adds,
    /// Backspace takes back, Enter answers, Escape cancels.
    fn prompt_input(&mut self, mut prompt: Prompt, usage: u16, typed: &[u8]) -> Event {
        match (usage, typed) {
            (ENTER | KEYPAD_ENTER, _) => {
                self.prompt = None;
                return self.answer(prompt);
            }
            (ESCAPE, _) => {
                self.prompt = None;
                return Event::Changed;
            }
            (BACKSPACE, _) => prompt.len = prompt.len.saturating_sub(1),
            _ => {
                for &b in typed {
                    if (b' '..=b'~').contains(&b) && b != b'/' && prompt.len < NAME_BYTES {
                        prompt.text[prompt.len] = b;
                        prompt.len += 1;
                    }
                }
            }
        }
        self.prompt = Some(prompt);
        Event::Changed
    }

    fn ask(&mut self, ask: Ask) -> Event {
        let mut prompt = Prompt { ask, text: [0; NAME_BYTES], len: 0 };
        if ask == Ask::Rename {
            let Some(entry) = self.selected_entry() else { return Event::None };
            let name = entry.name().as_bytes();
            prompt.text[..name.len()].copy_from_slice(name);
            prompt.len = name.len();
        }
        self.prompt = Some(prompt);
        Event::Changed
    }

    /// What the window's last line says.
    #[cfg(test)]
    pub const fn note(&self) -> Note {
        self.note
    }

    /// The path of the selected entry, if there is one.
    fn selected_path(&self) -> Option<Held> {
        let volume = self.volume.as_ref()?;
        let entry = self.selected_entry()?;
        let mut path = [0u8; PATH_BYTES];
        Some(Held::of(volume.path(&entry, &mut path)?))
    }

    /// Delete pressed: the first press on an entry asks, the second
    /// deletes it in one WolfFS transaction (a folder only when empty).
    fn delete(&mut self) -> Event {
        let Some(target) = self.selected_path() else { return Event::None };
        match self.confirm.take() {
            Some(asked) if asked.as_str() == target.as_str() => {
                let volume = self.volume.as_mut().unwrap();
                match volume.remove(&mut self.disk, &mut self.scratch, target.as_str()) {
                    Ok(()) => {
                        let mut list = [None; MAX_LIST];
                        let n = self.listing(&mut list);
                        self.selected = self.selected.min(n.saturating_sub(1));
                        if self.cut.is_some_and(|cut| cut.as_str() == target.as_str()) {
                            self.cut = None;
                        }
                        self.note = Note::Deleted;
                        Event::Committed
                    }
                    Err(error) => self.refused(error),
                }
            }
            _ => {
                self.confirm = Some(target);
                self.note = Note::ConfirmDelete;
                Event::Changed
            }
        }
    }

    /// V pressed: move the entry X cut into the folder shown, keeping its
    /// name, in one WolfFS transaction.
    fn paste(&mut self) -> Event {
        let Some(cut) = self.cut else { return Event::None };
        let mut here = [0u8; PATH_BYTES];
        let folder = Held::of(self.path(&mut here));
        let mut to = [0u8; PATH_BYTES];
        let mut n = 0;
        for part in [folder.as_str(), if folder.len == 0 { "" } else { "/" }, cut.name()] {
            let Some(room) = to.get_mut(n..n + part.len()) else {
                return self.refused(Error::TooDeep);
            };
            room.copy_from_slice(part.as_bytes());
            n += part.len();
        }
        let to = core::str::from_utf8(&to[..n]).unwrap_or("");
        let volume = self.volume.as_mut().unwrap();
        if self.copying {
            // A copy is a read, CRC checked, and a write, a new transaction;
            // the source stays, and C can paste again elsewhere.
            if volume.find(to).is_some() {
                return self.refused(Error::AlreadyExists);
            }
            if volume.find(cut.as_str()).is_some_and(|e| e.is_dir()) {
                return self.refused(Error::IsADirectory);
            }
            return match self.copy_file(cut.as_str(), to) {
                Ok(()) => {
                    self.note = Note::Pasted;
                    Event::Committed
                }
                Err(error) => self.refused(error),
            };
        }
        match volume.rename(&mut self.disk, &mut self.scratch, cut.as_str(), to) {
            Ok(()) => {
                self.cut = None;
                self.note = Note::Moved;
                Event::Committed
            }
            Err(error) => self.refused(error),
        }
    }

    fn refused(&mut self, error: Error) -> Event {
        self.note = Note::Refused(error);
        Event::Failed(error)
    }

    /// Why there is no volume, if there is none.
    pub fn error(&self) -> Option<Error> {
        self.error
    }

    /// The volume's generation, file count and free blocks.
    pub fn summary(&self) -> Option<(u64, usize, u64)> {
        let volume = self.volume.as_ref()?;
        Some((volume.generation(), volume.files().count(), volume.free_blocks()))
    }

    /// The shown directory's entries: folders first, then files, each by
    /// name. Returns how many of `out` were filled.
    pub fn listing(&self, out: &mut [Option<Entry>; MAX_LIST]) -> usize {
        *out = [None; MAX_LIST];
        let Some(volume) = &self.volume else { return 0 };
        let mut n = 0;
        let wanted = self.search.as_ref().map(Prompt::as_str);
        for entry in volume.children(self.dir) {
            if n == MAX_LIST {
                break;
            }
            if wanted.is_some_and(|w| !contains_ignoring_case(entry.name(), w)) {
                continue;
            }
            out[n] = Some(entry);
            n += 1;
        }
        sort(&mut out[..n], self.by_size);
        n
    }

    fn selected_entry(&self) -> Option<Entry> {
        let mut list = [None; MAX_LIST];
        let n = self.listing(&mut list);
        list[..n].get(self.selected).copied().flatten()
    }

    /// The path of the shown directory, or of the shown file, from the
    /// root; "" is the root.
    pub fn path<'o>(&self, out: &'o mut [u8; PATH_BYTES]) -> &'o str {
        let Some(volume) = &self.volume else { return "" };
        let entry = if self.viewing.is_some() {
            self.selected_entry()
        } else {
            volume.entries().find(|e| e.id() == Some(self.dir))
        };
        match entry {
            Some(entry) => volume.path(&entry, out).unwrap_or(""),
            None => "",
        }
    }

    /// The file shown, if one is.
    pub fn viewed(&self) -> Option<&[u8]> {
        self.viewing.map(|len| &self.view[..len])
    }

    /// One press or release of a HID usage: Up and Down move in the list;
    /// Enter opens a folder or reads a file; Backspace closes the file
    /// shown or goes up one folder; Escape closes the file.
    pub fn key(&mut self, usage: u16, down: bool, typed: &[u8]) -> Event {
        if !down || self.volume.is_none() {
            return Event::None;
        }
        if let Some(prompt) = self.prompt {
            return self.prompt_input(prompt, usage, typed);
        }
        let mut list = [None; MAX_LIST];
        let count = self.listing(&mut list);
        // Any other key than a second Delete takes back the question.
        if usage != DELETE && self.confirm.take().is_some() {
            self.note = Note::None;
        }
        match usage {
            DELETE if self.viewing.is_none() => self.delete(),
            KEY_X if self.viewing.is_none() => match self.selected_path() {
                Some(path) => {
                    self.cut = Some(path);
                    self.copying = false;
                    self.note = Note::Cut;
                    Event::Changed
                }
                None => Event::None,
            },
            KEY_V if self.viewing.is_none() => self.paste(),
            KEY_C if self.viewing.is_none() => match self.selected_entry() {
                Some(entry) if !entry.is_dir() => {
                    self.cut = self.selected_path();
                    self.copying = true;
                    self.note = Note::Copied;
                    Event::Changed
                }
                Some(_) => self.refused(Error::IsADirectory),
                None => Event::None,
            },
            KEY_N if self.viewing.is_none() => self.ask(Ask::NewFolder),
            KEY_F if self.viewing.is_none() => self.ask(Ask::NewFile),
            F2 if self.viewing.is_none() => self.ask(Ask::Rename),
            F3 if self.viewing.is_none() => self.ask(Ask::Search),
            KEY_S if self.viewing.is_none() => {
                self.by_size = !self.by_size;
                self.selected = 0;
                Event::Changed
            }
            KEY_I if self.viewing.is_none() && self.selected_entry().is_some() => {
                self.note = Note::Properties;
                Event::Changed
            }
            KEY_E => match self.selected_entry() {
                Some(entry) if !entry.is_dir() => {
                    self.edit = self.selected_path();
                    self.viewing = None;
                    Event::Edit
                }
                _ => Event::None,
            },
            UP | DOWN if self.viewing.is_none() && count > 0 => {
                self.selected = if usage == UP {
                    (self.selected + count - 1) % count
                } else {
                    (self.selected + 1) % count
                };
                Event::Changed
            }
            ENTER | KEYPAD_ENTER if self.viewing.is_none() => match list[..count].get(self.selected).copied().flatten() {
                Some(entry) if entry.is_dir() => {
                    self.dir = entry.id().unwrap_or(0);
                    self.selected = 0;
                    Event::Changed
                }
                Some(entry) => self.open(&entry),
                None => Event::None,
            },
            ESCAPE if self.viewing.is_none() && self.search.is_some() => {
                self.search = None;
                self.selected = 0;
                Event::Changed
            }
            BACKSPACE | ESCAPE if self.viewing.is_some() => {
                self.viewing = None;
                Event::Changed
            }
            BACKSPACE if self.dir != 0 => {
                let volume = self.volume.as_ref().unwrap();
                let here = volume.entries().find(|e| e.id() == Some(self.dir));
                let parent = here.map_or(0, |e| e.parent());
                // Select the folder we came out of.
                let from = self.dir;
                self.dir = parent;
                let mut list = [None; MAX_LIST];
                let n = self.listing(&mut list);
                self.selected = list[..n].iter().position(|e| e.and_then(|e| e.id()) == Some(from)).unwrap_or(0);
                Event::Changed
            }
            _ => Event::None,
        }
    }

    /// Read a file through WolfFS, its CRC checked, into the viewer. A
    /// file larger than the viewer is refused (`BufferTooSmall`), never cut.
    fn open(&mut self, entry: &Entry) -> Event {
        let volume = self.volume.as_ref().unwrap();
        let mut path = [0u8; PATH_BYTES];
        let Some(path) = volume.path(entry, &mut path) else {
            return Event::Failed(Error::NotFound);
        };
        match volume.read(&mut self.disk, &mut self.scratch, path, &mut self.view) {
            Ok(len) => {
                self.viewing = Some(len);
                Event::Opened(len)
            }
            Err(error) => Event::Failed(error),
        }
    }

    /// The window's text: a heading with the path and the volume's state,
    /// then the listing with the selection in inverse video, or the file
    /// shown. `cols` x `rows` is the window's grid. Returns the bytes
    /// written, or `None` if `out` is too small.
    pub fn text(&self, cols: usize, rows: usize, out: &mut [u8]) -> Option<usize> {
        let mut w = Writer { out, n: 0 };
        w.put(b"\x1b[H\x1b[2J\x1b[1m /")?;
        let mut path = [0u8; PATH_BYTES];
        let shown = self.path(&mut path);
        w.fit(shown.as_bytes(), cols.saturating_sub(24))?;
        w.put(b"\x1b[m")?;
        let Some((generation, files, free)) = self.summary() else {
            w.put(b"\r\n no volume: ")?;
            w.put(error_name(self.error.unwrap_or(Error::NotFormatted)))?;
            return Some(w.n);
        };
        w.put(b"\r\n WolfFS gen ")?;
        w.number(generation)?;
        w.put(b", ")?;
        w.number(files as u64)?;
        w.put(b" files, ")?;
        w.number(free * BLOCK as u64 / 1024)?;
        w.put(b" of ")?;
        w.number(self.capacity_kib())?;
        w.put(b" KiB free, RAM")?;
        // The last row is kept for the note.
        let room = rows.saturating_sub(3);
        if let Some(text) = self.viewed() {
            // The file's lines, each cut to the window, as many as fit.
            for line in text.split(|&b| b == b'\n').take(room) {
                w.put(b"\r\n ")?;
                w.fit(line, cols.saturating_sub(1))?;
            }
            return Some(w.n);
        }
        let mut list = [None; MAX_LIST];
        let n = self.listing(&mut list);
        if n == 0 {
            w.put(b"\r\n (empty)")?;
        }
        // Keep the selection in view.
        let first = self.selected.saturating_sub(room.saturating_sub(1));
        for (index, entry) in list[..n].iter().flatten().enumerate().skip(first).take(room) {
            w.put(b"\r\n")?;
            let selected = index == self.selected;
            w.put(if selected { b"\x1b[7m > " } else { b"   " })?;
            let name = entry.name().as_bytes();
            let width = cols.saturating_sub(14).min(NAME_BYTES + 1);
            w.fit(name, width)?;
            if entry.is_dir() {
                w.put(b"/")?;
            }
            let used = 3 + name.len().min(width) + usize::from(entry.is_dir());
            for _ in used..cols.saturating_sub(10) {
                w.put(b" ")?;
            }
            if entry.is_dir() {
                w.put(b"   folder")?;
            } else {
                w.number_right(entry.size, 7)?;
                w.put(b" B")?;
            }
            if selected {
                w.put(b"\x1b[m")?;
            }
        }
        self.note_text(&mut w, rows, cols)?;
        Some(w.n)
    }

    /// The note, alone on the last row.
    fn note_text(&self, w: &mut Writer<'_>, rows: usize, cols: usize) -> Option<()> {
        if let Some(prompt) = &self.prompt {
            w.put(b"\x1b[")?;
            w.number(rows as u64)?;
            w.put(b";1H\x1b[2K\x1b[7m")?;
            let lead: &[u8] = match prompt.ask {
                Ask::NewFolder => b" New folder: ",
                Ask::NewFile => b" New file: ",
                Ask::Rename => b" Rename to: ",
                Ask::Search => b" Search: ",
            };
            w.put(lead)?;
            let room = cols.saturating_sub(lead.len() + 1);
            let text = &prompt.text[prompt.len.saturating_sub(room)..prompt.len];
            w.fit(text, room)?;
            return w.put(b"_\x1b[m");
        }
        if self.note == Note::Properties {
            let entry = self.selected_entry()?;
            w.put(b"\x1b[")?;
            w.number(rows as u64)?;
            w.put(b";1H\x1b[2K\x1b[7m ")?;
            w.fit(entry.name().as_bytes(), cols / 3)?;
            if entry.is_dir() {
                w.put(b": folder")?;
            } else {
                w.put(b": ")?;
                w.number(entry.size)?;
                w.put(b" B, ")?;
                w.number(entry.count)?;
                w.put(b" blocks, CRC 0x")?;
                w.hex(entry.crc)?;
            }
            return w.put(b"\x1b[m");
        }
        let (lead, held, tail): (&[u8], Option<Held>, &[u8]) = match self.note {
            Note::None => match &self.search {
                // The search stays on the last row while it filters.
                Some(search) => {
                    w.put(b"\x1b[")?;
                    w.number(rows as u64)?;
                    w.put(b";1H\x1b[2K\x1b[7m Search: ")?;
                    w.fit(search.as_str().as_bytes(), cols.saturating_sub(30))?;
                    return w.put(b" (Escape clears)\x1b[m");
                }
                None => return Some(()),
            },
            Note::Properties => return Some(()),
            Note::Copied => (b" Copied ", self.cut, b": open a folder, press V."),
            Note::Pasted => (b" Copied.", None, b""),
            Note::Created => (b" Created.", None, b""),
            Note::Renamed => (b" Renamed.", None, b""),
            Note::Refused(Error::BadName) => (b" Not done: names are 1 to 32 characters, no '/'.", None, b""),
            Note::Refused(Error::IsADirectory) => (b" Not done: folders can't be copied yet.", None, b""),
            Note::Refused(Error::BufferTooSmall) => (b" Not done: the file is larger than 8 KiB.", None, b""),
            Note::ConfirmDelete => (b" Delete ", self.confirm, b"? Press Delete again."),
            Note::Deleted => (b" Deleted.", None, b""),
            Note::Cut => (b" Cut ", self.cut, b": open a folder, press V."),
            Note::Moved => (b" Moved.", None, b""),
            Note::Refused(Error::NotEmpty) => (b" Not done: the folder is not empty.", None, b""),
            Note::Refused(Error::IntoItself) => (b" Not done: a folder can't move into itself.", None, b""),
            Note::Refused(Error::AlreadyExists) => (b" Not done: that name is taken there.", None, b""),
            Note::Refused(error) => (b" Not done: ", None, error_name(error)),
        };
        w.put(b"\x1b[")?;
        w.number(rows as u64)?;
        w.put(b";1H\x1b[2K\x1b[7m")?;
        let mut left = cols;
        for part in [lead, held.as_ref().map_or(&b""[..], |h| h.name().as_bytes()), tail] {
            let take = part.len().min(left);
            w.fit(&part[..take], take)?;
            left -= take;
        }
        w.put(b"\x1b[m")
    }
}

/// Whether `name` contains `wanted`, ASCII letters matched in any case.
fn contains_ignoring_case(name: &str, wanted: &str) -> bool {
    let (name, wanted) = (name.as_bytes(), wanted.as_bytes());
    wanted.is_empty() || name.windows(wanted.len()).any(|w| w.eq_ignore_ascii_case(wanted))
}

/// A short name for a WolfFS error, for the window and the serial log.
/// Folders first, then files by name, or by size, largest first.
fn sort(entries: &mut [Option<Entry>], by_size: bool) {
    entries.sort_unstable_by(|a, b| {
        let (a, b) = (a.as_ref().unwrap(), b.as_ref().unwrap());
        let size = if by_size { b.size.cmp(&a.size) } else { core::cmp::Ordering::Equal };
        b.is_dir().cmp(&a.is_dir()).then(size).then_with(|| a.name().cmp(b.name()))
    });
}

pub const fn error_name(error: Error) -> &'static [u8] {
    match error {
        Error::Io => b"io",
        Error::Geometry => b"geometry",
        Error::NotFormatted => b"not_formatted",
        Error::Corrupt => b"corrupt",
        Error::NotFound => b"not_found",
        Error::BufferTooSmall => b"too_large",
        Error::NotEmpty => b"not_empty",
        Error::IntoItself => b"into_itself",
        Error::AlreadyExists => b"exists",
        Error::TooDeep => b"too_deep",
        Error::BadName => b"bad_name",
        Error::IsADirectory => b"is_a_folder",
        Error::NoSpace => b"no_space",
        Error::DirectoryFull => b"directory_full",
        _ => b"error",
    }
}

struct Writer<'o> {
    out: &'o mut [u8],
    n: usize,
}

impl Writer<'_> {
    fn put(&mut self, bytes: &[u8]) -> Option<()> {
        self.out.get_mut(self.n..self.n + bytes.len())?.copy_from_slice(bytes);
        self.n += bytes.len();
        Some(())
    }

    /// Up to `width` bytes, printable ASCII only.
    fn fit(&mut self, bytes: &[u8], width: usize) -> Option<()> {
        for &b in bytes.iter().take(width) {
            self.put(&[if (0x20..0x7f).contains(&b) { b } else { b'?' }])?;
        }
        Some(())
    }

    fn number(&mut self, mut value: u64) -> Option<()> {
        let mut digits = [0u8; 20];
        let mut at = digits.len();
        loop {
            at -= 1;
            digits[at] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        self.put(&digits[at..])
    }

    fn hex(&mut self, value: u32) -> Option<()> {
        for shift in (0..8).rev() {
            let digit = ((value >> (shift * 4)) & 0xf) as u8;
            self.put(&[if digit < 10 { b'0' + digit } else { b'a' + digit - 10 }])?;
        }
        Some(())
    }

    fn number_right(&mut self, value: u64, width: usize) -> Option<()> {
        let digits = if value == 0 { 1 } else { value.ilog10() as usize + 1 };
        for _ in digits..width {
            self.put(b" ")?;
        }
        self.number(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn started() -> Files<'static> {
        Files::start(Box::leak(vec![0u8; RAM_BYTES].into_boxed_slice()))
    }

    fn names(files: &Files<'_>) -> Vec<String> {
        let mut list = [None; MAX_LIST];
        let n = files.listing(&mut list);
        list[..n].iter().flatten().map(|e| format!("{}{}", e.name(), if e.is_dir() { "/" } else { "" })).collect()
    }

    fn text(files: &Files<'_>) -> String {
        let mut out = vec![0u8; 4096];
        let n = files.text(50, 16, &mut out).unwrap();
        String::from_utf8(out[..n].to_vec()).unwrap()
    }

    #[test]
    fn a_12_kib_program_installs_after_a_session_of_edits_and_folders_are_not_counted() {
        // What the desktop QEMU smoke does before `install hello`.
        let mut files = started();
        files.write_file("settings.conf", b"layout=us\nspeed=2\n").unwrap();
        files.write_file("notes/today.txt", b"Try WolfFiles from the taskbar or the launcher.\nwolf ").unwrap();
        files.remove("hello.txt").unwrap();
        files.make_folder("box").unwrap();
        files.copy_file("notes/today.txt", "box/today.txt").unwrap();
        assert_eq!(files.summary().unwrap().1, 5);
        files.make_folder("apps").unwrap();
        assert_eq!(files.summary().unwrap().1, 5);
        let program: Vec<u8> = (0..12560u32).map(|i| i as u8).collect();
        files.write_file("apps/hello.elf", &program).unwrap();
        assert_eq!(files.summary().unwrap().1, 6);
        let mut back = vec![0u8; 16384];
        assert_eq!(files.read_file("apps/hello.elf", &mut back).unwrap(), program.len());
        assert_eq!(&back[..program.len()], &program[..]);
    }

    #[test]
    fn the_volume_is_formatted_seeded_and_mounted_through_wolffs() {
        let files = started();
        assert_eq!(files.error(), None);
        let (generation, count, free) = files.summary().unwrap();
        // Format writes generation 1; every seed change commits at least
        // one more (WolfFS decides how many slots a commit writes).
        assert!(generation > SEED.len() as u64, "{generation}");
        assert_eq!(count, 4);
        assert!(free > 400 && free < RAM_BLOCKS as u64, "{free}");
        assert_eq!(names(&files), ["docs/", "notes/", "hello.txt"]);
    }

    #[test]
    fn keys_browse_folders_and_open_files_with_checked_contents() {
        let mut files = started();
        assert_eq!(files.key(DOWN, false, b""), Event::None);
        assert_eq!(files.key(ENTER, true, b""), Event::Changed);
        assert_eq!(names(&files), ["keys.txt", "readme.txt"]);
        let mut path = [0u8; PATH_BYTES];
        assert_eq!(files.path(&mut path), "docs");
        assert_eq!(files.key(DOWN, true, b""), Event::Changed);
        let readme = SEED[2].1.unwrap();
        assert_eq!(files.key(ENTER, true, b""), Event::Opened(readme.len()));
        assert_eq!(files.viewed(), Some(readme));
        assert_eq!(files.path(&mut path), "docs/readme.txt");
        let shown = text(&files);
        assert!(shown.contains(" /docs/readme.txt"), "{shown}");
        assert!(shown.contains("\r\n WolfOS: an independent operating system"), "{shown}");
        // Up and Down don't move while a file is shown; Backspace closes it.
        assert_eq!(files.key(UP, true, b""), Event::None);
        assert_eq!(files.key(BACKSPACE, true, b""), Event::Changed);
        assert_eq!(files.viewed(), None);
        // Backspace again goes up, selecting the folder we left.
        assert_eq!(files.key(BACKSPACE, true, b""), Event::Changed);
        assert_eq!(files.path(&mut path), "");
        assert!(text(&files).contains("\x1b[7m > docs/"));
        // At the root, Backspace does nothing; Up wraps to the last entry.
        assert_eq!(files.key(BACKSPACE, true, b""), Event::None);
        assert_eq!(files.key(UP, true, b""), Event::Changed);
        assert_eq!(files.key(ENTER, true, b""), Event::Opened(19));
        assert_eq!(files.key(ESCAPE, true, b""), Event::Changed);
    }

    #[test]
    fn the_text_lists_folders_first_with_sizes_and_the_selection() {
        let files = started();
        let shown = text(&files);
        assert!(shown.starts_with("\x1b[H\x1b[2J\x1b[1m /\x1b[m"), "{shown}");
        let generation = files.summary().unwrap().0;
        assert!(shown.contains(&format!("WolfFS gen {generation}, 4 files, ")), "{shown}");
        assert!(shown.contains("\x1b[7m > docs/"), "{shown}");
        assert!(shown.contains("   hello.txt"), "{shown}");
        assert!(shown.contains("     19 B"), "{shown}");
        assert!(shown.contains("folder"));
        assert!(shown.find("notes/").unwrap() < shown.find("hello.txt").unwrap());
        // Too small a buffer is refused, not cut.
        let mut out = [0u8; 40];
        assert_eq!(files.text(50, 16, &mut out), None);
    }

    fn note_row(files: &Files<'_>) -> String {
        let shown = text(files);
        shown.rsplit("\x1b[16;1H\x1b[2K\x1b[7m").next().unwrap_or("").trim_end_matches("\x1b[m").to_string()
    }

    #[test]
    fn delete_asks_once_then_commits_through_wolffs() {
        let mut files = started();
        let (generation, count, free) = files.summary().unwrap();
        files.key(UP, true, b"");
        // First press asks; another key takes the question back.
        assert_eq!(files.key(DELETE, true, b""), Event::Changed);
        assert_eq!(files.note(), Note::ConfirmDelete);
        assert_eq!(note_row(&files), " Delete hello.txt? Press Delete again.");
        assert_eq!(files.key(DOWN, true, b""), Event::Changed);
        assert_eq!(files.note(), Note::None);
        files.key(UP, true, b"");
        assert_eq!(files.key(DELETE, true, b""), Event::Changed);
        assert_eq!(files.key(DELETE, true, b""), Event::Committed);
        assert_eq!(names(&files), ["docs/", "notes/"]);
        let (after, left, more) = files.summary().unwrap();
        assert!(after > generation);
        assert_eq!(left, count - 1);
        assert!(more > free);
        assert_eq!(note_row(&files), " Deleted.");
        // A folder with files in it is refused and stays.
        files.key(UP, true, b"");
        files.key(UP, true, b"");
        files.key(DELETE, true, b"");
        assert_eq!(files.key(DELETE, true, b""), Event::Failed(Error::NotEmpty));
        assert_eq!(note_row(&files), " Not done: the folder is not empty.");
        assert_eq!(names(&files), ["docs/", "notes/"]);
        assert_eq!(files.summary().unwrap().0, after);
    }

    #[test]
    fn cut_and_paste_move_entries_between_folders() {
        let mut files = started();
        // hello.txt into notes.
        files.key(UP, true, b"");
        assert_eq!(files.key(KEY_X, true, b""), Event::Changed);
        assert_eq!(note_row(&files), " Cut hello.txt: open a folder, press V.");
        files.key(UP, true, b"");
        files.key(ENTER, true, b"");
        let mut path = [0u8; PATH_BYTES];
        assert_eq!(files.path(&mut path), "notes");
        assert_eq!(files.key(KEY_V, true, b""), Event::Committed);
        assert_eq!(names(&files), ["hello.txt", "today.txt"]);
        assert_eq!(note_row(&files), " Moved.");
        // V with nothing cut does nothing.
        assert_eq!(files.key(KEY_V, true, b""), Event::None);
        // A folder can't move into itself; the refusal says so.
        files.key(BACKSPACE, true, b"");
        files.key(UP, true, b"");
        assert_eq!(files.key(KEY_X, true, b""), Event::Changed);
        assert_eq!(files.key(ENTER, true, b""), Event::Changed);
        assert_eq!(files.path(&mut path), "docs");
        assert_eq!(files.key(KEY_V, true, b""), Event::Failed(Error::IntoItself));
        assert_eq!(note_row(&files), " Not done: a folder can't move into itself.");
        // Moved back to the root, the file reads as before.
        files.key(BACKSPACE, true, b"");
        files.key(DOWN, true, b"");
        files.key(ENTER, true, b"");
        files.key(KEY_X, true, b"");
        files.key(BACKSPACE, true, b"");
        assert_eq!(files.key(KEY_V, true, b""), Event::Committed);
        assert_eq!(names(&files), ["docs/", "notes/", "hello.txt"]);
        // The selection stayed on notes/, where Backspace left it.
        files.key(DOWN, true, b"");
        assert_eq!(files.key(ENTER, true, b""), Event::Opened(19));
        // Nothing changes while a file is shown.
        assert_eq!(files.key(DELETE, true, b""), Event::None);
        assert_eq!(files.key(KEY_X, true, b""), Event::None);
    }

    /// Type `text` into an open prompt, then Enter.
    fn answer(files: &mut Files<'_>, text: &str) -> Event {
        for b in text.bytes() {
            files.key(0x04, true, &[b]);
        }
        files.key(ENTER, true, b"\r")
    }

    #[test]
    fn new_folders_and_files_rename_and_bad_names() {
        let mut files = started();
        let generation = files.summary().unwrap().0;
        assert_eq!(files.key(KEY_N, true, b"n"), Event::Changed);
        assert!(note_row(&files).starts_with(" New folder: _"));
        assert_eq!(answer(&mut files, "music"), Event::Committed);
        assert_eq!(names(&files), ["docs/", "music/", "notes/", "hello.txt"]);
        assert!(text(&files).contains("\x1b[7m > music/"));
        assert!(files.summary().unwrap().0 > generation);
        // A new file opens in WolfEditor.
        files.key(KEY_F, true, b"f");
        assert_eq!(answer(&mut files, "todo.txt"), Event::Edit);
        assert_eq!(files.edit_path(), Some("todo.txt"));
        assert_eq!(names(&files), ["docs/", "music/", "notes/", "hello.txt", "todo.txt"]);
        assert_eq!(files.key(KEY_F, true, b"f"), Event::Changed);
        assert_eq!(answer(&mut files, "todo.txt"), Event::Failed(Error::AlreadyExists));
        // Rename starts from the current name; Backspace edits it.
        assert_eq!(files.key(F2, true, b""), Event::Changed);
        assert!(note_row(&files).starts_with(" Rename to: todo.txt_"), "{}", note_row(&files));
        for _ in 0..4 {
            files.key(BACKSPACE, true, &[0x7f]);
        }
        assert_eq!(answer(&mut files, ".md"), Event::Committed);
        assert_eq!(names(&files), ["docs/", "music/", "notes/", "hello.txt", "todo.md"]);
        // Slashes are not typed; an empty name is refused; Escape cancels.
        files.key(KEY_N, true, b"n");
        assert_eq!(answer(&mut files, "///"), Event::Failed(Error::BadName));
        assert!(note_row(&files).contains("no '/'"));
        files.key(KEY_N, true, b"n");
        files.key(0x04, true, b"x");
        assert_eq!(files.key(ESCAPE, true, b"\x1b"), Event::Changed);
        assert_eq!(names(&files).len(), 5);
    }

    #[test]
    fn copy_keeps_the_source_and_refuses_clashes_and_folders() {
        let mut files = started();
        files.key(UP, true, b"");
        assert_eq!(files.key(KEY_C, true, b"c"), Event::Changed);
        assert!(note_row(&files).starts_with(" Copied hello.txt"));
        files.key(UP, true, b"");
        files.key(ENTER, true, b"\r");
        assert_eq!(files.key(KEY_V, true, b"v"), Event::Committed);
        assert_eq!(names(&files), ["hello.txt", "today.txt"]);
        // Pasting again where it already is: refused.
        assert_eq!(files.key(KEY_V, true, b"v"), Event::Failed(Error::AlreadyExists));
        files.key(BACKSPACE, true, &[0x7f]);
        assert_eq!(names(&files), ["docs/", "notes/", "hello.txt"]);
        let mut out = [0u8; 64];
        let n = files.read_file("notes/hello.txt", &mut out).unwrap();
        assert_eq!(&out[..n], b"Hello from WolfFS.\n");
        // Folders can't be copied.
        files.key(UP, true, b"");
        files.key(UP, true, b"");
        files.key(UP, true, b"");
        assert_eq!(files.key(KEY_C, true, b"c"), Event::Failed(Error::IsADirectory));
    }

    #[test]
    fn properties_sorting_and_search() {
        let mut files = started();
        files.key(UP, true, b"");
        assert_eq!(files.key(KEY_I, true, b"i"), Event::Changed);
        let crc = files.volume.as_ref().unwrap().find("hello.txt").unwrap().crc;
        assert_eq!(note_row(&files), format!(" hello.txt: 19 B, 1 blocks, CRC 0x{crc:08x}"));
        files.key(DOWN, true, b"");
        files.key(KEY_I, true, b"i");
        assert_eq!(note_row(&files), " docs: folder");
        // By size: folders still first, then the largest file.
        files.key(ENTER, true, b"\r");
        assert_eq!(names(&files), ["keys.txt", "readme.txt"]);
        assert_eq!(files.key(KEY_S, true, b"s"), Event::Changed);
        assert_eq!(names(&files), ["readme.txt", "keys.txt"]);
        files.key(KEY_S, true, b"s");
        // Search filters the folder shown, in any case; Escape clears it.
        files.key(F3, true, b"");
        assert_eq!(answer(&mut files, "READ"), Event::Changed);
        assert_eq!(names(&files), ["readme.txt"]);
        assert!(note_row(&files).starts_with(" Search: READ"));
        assert_eq!(files.key(ESCAPE, true, b"\x1b"), Event::Changed);
        assert_eq!(names(&files), ["keys.txt", "readme.txt"]);
        assert!(text(&files).contains(&format!(" of {} KiB free, RAM", RAM_BYTES / 1024)), "{}", text(&files));
    }

    #[test]
    fn e_opens_a_file_for_wolfeditor_which_saves_through_wolffs() {
        let mut files = started();
        files.key(UP, true, b"");
        assert_eq!(files.key(KEY_E, true, b"e"), Event::Edit);
        assert_eq!(files.edit_path(), Some("hello.txt"));
        let generation = files.summary().unwrap().0;
        files.write_file("hello.txt", "Merhaba, WolfFS: ğüşiöç\n".as_bytes()).unwrap();
        assert!(files.summary().unwrap().0 > generation);
        let mut out = [0u8; 64];
        let n = files.read_file("hello.txt", &mut out).unwrap();
        assert_eq!(core::str::from_utf8(&out[..n]).unwrap(), "Merhaba, WolfFS: ğüşiöç\n");
        // Folders don't open in the editor.
        files.key(DOWN, true, b"");
        assert_eq!(files.key(KEY_E, true, b"e"), Event::None);
    }

    #[test]
    fn a_corrupted_file_is_refused_not_shown() {
        let mut files = started();
        // Flip one byte of hello.txt's contents on the disk itself.
        let entry = files.volume.as_ref().unwrap().find("hello.txt").unwrap();
        files.disk_bytes()[entry.first as usize * BLOCK] ^= 0x20;
        files.key(UP, true, b"");
        assert_eq!(files.key(ENTER, true, b""), Event::Failed(Error::Corrupt));
        assert_eq!(files.viewed(), None);
    }

    #[test]
    fn a_disk_too_small_shows_why() {
        let disk: &'static mut [u8] = Box::leak(vec![0u8; BLOCK * 2].into_boxed_slice());
        let mut files = Files::start(disk);
        assert!(files.error().is_some());
        assert_eq!(files.summary(), None);
        assert_eq!(files.key(ENTER, true, b""), Event::None);
        let shown = text(&files);
        assert!(shown.contains("no volume: "), "{shown}");
    }

    #[test]
    fn the_ram_disk_checks_its_bounds() {
        let mut bytes = vec![0u8; BLOCK * 4 + 100];
        let mut disk = RamDisk::new(&mut bytes);
        assert_eq!(disk.blocks(), 4);
        let mut block = [7u8; BLOCK];
        disk.write(3, &block).unwrap();
        assert_eq!(disk.write(4, &block), Err(IoError));
        assert_eq!(disk.read(4, &mut block), Err(IoError));
        assert_eq!(disk.read(u64::MAX, &mut block), Err(IoError));
        let mut short = [0u8; 10];
        assert_eq!(disk.read(0, &mut short), Err(IoError));
        block.fill(0);
        disk.read(3, &mut block).unwrap();
        assert!(block.iter().all(|&b| b == 7));
        assert_eq!(disk.flush(), Ok(()));
    }

    #[test]
    fn a_closed_browser_starts_in_place_and_again_afresh() {
        let mut files = Box::new(Files::closed());
        assert_eq!(files.summary(), None);
        assert_eq!(files.error(), Some(Error::NotFormatted));
        assert!(!files.exists("docs"));
        files.start_in_place(Box::leak(vec![0u8; RAM_BYTES].into_boxed_slice()));
        assert_eq!(files.error(), None);
        assert_eq!(files.summary().map(|(_, n, _)| n), Some(4));
        assert!(files.exists("docs") && files.exists("docs/readme.txt"));
        assert!(!files.exists("docs/missing.txt"));
        // Into docs; started again on a new disk, it is back at the root
        // of a fresh volume.
        assert_eq!(files.key(ENTER, true, b"\r"), Event::Changed);
        files.start_in_place(Box::leak(vec![0u8; RAM_BYTES].into_boxed_slice()));
        let mut path = [0u8; PATH_BYTES];
        assert_eq!(files.path(&mut path), "");
        assert_eq!(files.summary().map(|(_, n, _)| n), Some(4));
    }

    #[test]
    fn path_calls_for_the_shell_list_make_move_copy_and_remove() {
        let mut files = started();
        let mut out = [None; MAX_LIST];
        let n = files.folder("", &mut out).unwrap();
        let names: Vec<_> = out[..n].iter().map(|e| e.unwrap().name().to_string()).collect();
        assert_eq!(names, ["docs", "notes", "hello.txt"]);
        assert_eq!(files.folder("docs", &mut out).unwrap(), 2);
        assert_eq!(files.folder("hello.txt", &mut out), Err(Error::NotADirectory));
        assert_eq!(files.folder("nope", &mut out), Err(Error::NotFound));
        files.make_folder("docs/old").unwrap();
        assert!(files.entry("docs/old").unwrap().is_dir());
        files.copy_file("hello.txt", "docs/old/hello.txt").unwrap();
        assert_eq!(files.copy_file("hello.txt", "docs/old/hello.txt"), Err(Error::AlreadyExists));
        assert_eq!(files.copy_file("docs", "d2"), Err(Error::IsADirectory));
        files.rename("docs/old/hello.txt", "notes/hi.txt").unwrap();
        let mut buf = [0u8; 64];
        let len = files.read_file("notes/hi.txt", &mut buf).unwrap();
        assert_eq!(&buf[..len], SEED[5].1.unwrap());
        files.remove("docs/old").unwrap();
        assert!(files.entry("docs/old").is_none());
        assert_eq!(files.remove("notes"), Err(Error::NotEmpty));
    }

    /// A persistent disk in memory that counts flushes.
    struct Platter {
        ram: RamDisk<'static>,
        flushes: usize,
    }

    impl Disk for Platter {
        fn block_size(&self) -> usize {
            self.ram.block_size()
        }
        fn blocks(&self) -> u64 {
            self.ram.blocks()
        }
        fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> {
            self.ram.read(lba, block)
        }
        fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
            self.ram.write(lba, block)
        }
        fn flush(&mut self) -> Result<(), IoError> {
            self.flushes += 1;
            Ok(())
        }
    }

    fn platter(blocks: usize) -> &'static mut Platter {
        let bytes: &'static mut [u8] = Box::leak(vec![0u8; blocks * BLOCK].into_boxed_slice());
        Box::leak(Box::new(Platter { ram: RamDisk::new(bytes), flushes: 0 }))
    }

    #[test]
    fn a_blank_disk_is_formatted_used_and_mounted_again_after_a_reboot() {
        let disk = platter(4096);
        let raw: *mut Platter = disk;
        let mut files = started();
        assert!(!files.on_disk());
        // Not a volume yet: it comes back, nothing written.
        let disk = match files.use_disk(disk) {
            Err((disk, DiskError::Fs(_))) => disk,
            _ => panic!("a blank disk must not mount"),
        };
        assert!(files.format_disk(disk).is_ok());
        assert!(files.on_disk());
        assert_eq!(files.capacity_kib(), 2048);
        assert_eq!(files.summary().unwrap().1, 0);
        files.make_folder("apps").unwrap();
        files.write_file("apps/keep.txt", b"kept across a reboot").unwrap();
        // SAFETY: the test owns the leaked platter; `files` is done with it.
        let flushes = unsafe { (*raw).flushes };
        assert!(flushes > 0, "transactions must flush the disk");
        // A "reboot": a new WolfFiles finds the volume and the file.
        let mut again = started();
        // SAFETY: as above; the first WolfFiles no longer uses the disk.
        again.use_disk(unsafe { &mut *raw }).ok().unwrap();
        let mut out = [0u8; 64];
        let n = again.read_file("apps/keep.txt", &mut out).unwrap();
        assert_eq!(&out[..n], b"kept across a reboot");
    }

    #[test]
    fn a_disk_with_data_is_never_formatted() {
        let disk = platter(256);
        let mut block = [0u8; BLOCK];
        block[100] = 0x55;
        disk.write(BLANK_BLOCKS - 1, &block).unwrap();
        let mut files = started();
        let before = files.summary();
        let disk = match files.format_disk(disk) {
            Err((disk, DiskError::NotBlank)) => disk,
            _ => panic!("data must not be formatted over"),
        };
        // Untouched, and WolfFiles still on its RAM disk.
        disk.read(BLANK_BLOCKS - 1, &mut block).unwrap();
        assert_eq!(block[100], 0x55);
        assert!(!files.on_disk());
        assert_eq!(files.summary(), before);
        // Past the blank region, data does not count.
        let other = platter(256);
        other.write(BLANK_BLOCKS, &block).unwrap();
        assert!(started().format_disk(other).is_ok());
    }
}
