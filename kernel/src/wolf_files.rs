//! WolfFiles: the desktop file browser over WolfFS and a read-only boot mount.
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
#[path = "wolf_files_trash.rs"]
mod trash_folder;
#[path = "wolf_files_marks.rs"]
mod marks;
#[path = "wolf_files_tabs.rs"]
mod tabs;
#[path = "wolf_files_look.rs"]
mod look;
#[cfg(any(test, wolfos_desktop))]
#[path = "wolf_files_people.rs"]
mod whose;
#[cfg(any(test, wolfos_desktop))]
#[path = "wolf_files_seal.rs"]
mod sealing;
#[cfg(any(test, wolfos_desktop))]
use wolffs::{Seal, seal::Turning};
pub use trash_folder::TRASH;
use marks::{Marks, Slots};
pub use marks::Pick;
use tabs::Tabs;
pub use look::{Act, LOOKS, Order, PATH_FROM, TILE};
use look::{Peek, Trail};
use trash_folder::{Below, ORIGINS, ORIGINS_BYTES, SHOWN, Work, within};
pub use wolffs::PATH_BYTES;
pub use wolffs::Disk;
pub use wolffs::Error;
use wolffs::{Entry, IoError, NAME_BYTES, Progress};
pub use wolffs::{Step, Verified};
#[cfg(any(test, wolfos_desktop))]
use sealing::is_key;
#[cfg(not(any(test, wolfos_desktop)))]
const fn is_key(_path: &str) -> bool {
    false
}
use core::cell::{Ref, RefCell};
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicU64, Ordering};
use wolfos_model::icons::Icon;
use wolfos_model::marks::{Row, sign_of};
use wolfos_model::line_edit::{Did, Line};
use wolfos_model::unicode_text;
use wolfos_model::speech::Language;
use wolfos_model::desk_words as words;
use wolfos_model::habits::{self, Habits, OPENS, Opener};
use wolfos_model::file_kinds::{BEGIN, KIND, application, kind, run_by, shown_by};
use wolfos_model::gpt::{self, Extent};
use wolfos_model::boot_slots::Manifest;
#[cfg(any(test, wolfos_desktop))]
use wolfos_model::people::People;
use wolfos_model::system_disk::{self, Slot};

/// Bytes per RAM disk block.
pub const BLOCK: usize = 512;
/// The RAM disk: 8192 blocks, 4 MiB.
pub const RAM_BLOCKS: usize = 8192;
pub const RAM_BYTES: usize = BLOCK * RAM_BLOCKS;
/// The most files, folders and extent records the volume holds (ADR-0440).
pub const MAX_ENTRIES: usize = wolffs::MOST_FILES;
type Volume = wolffs::VolumeOf<MAX_ENTRIES>;
/// The most rows of the boot archive one listing shows.
const ARCHIVE_ROWS: usize = 128;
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
        Some(b"Alt-Tab      switch windows, with Shift the other way\nLeft GUI     open the launcher\nTab, Up/Down move in a list; Home, End and Page too\nEnter        open a folder or file\nBackspace    up one folder, or close a file\nAlt-F4       close a window\nLeft GUI-Tab all windows side by side: arrows and Enter,\n             Delete closes one, 1-4 another desktop\n\nIn WolfFiles Space marks, Ctrl-A all, Escape none.\nK shows one kind of files, I what one is like.\nCtrl-T opens a tab, Ctrl-W closes it, Ctrl-Tab goes on.\n\nWith Left GUI held:\n1-5          WolfTerminal, WolfMonitor, WolfSettings,\n             WolfFiles, WolfEditor\nT            the taskbar, by the arrows\nL            lock the desktop (\"vault set\" first)\nUp/Down      a window as large as the screen, and back\nLeft/Right   half of it, then Up/Down a quarter;\n             with Shift the other screen\nAlt-arrows   move a window; with Shift change its size\nCtrl-arrows  the desktop beside; Shift takes a window along\nCtrl-1 to 4  a desktop\n+ and -      the magnifier\nR, P         read all of a window; hold the voice\nPage         the reader's words before and after\nLeft Ctrl alone hushes the voice.\n\"access\" in WolfTerminal sets the rest.\n\nShift-Page, Shift-Home and the wheel show WolfTerminal's older lines.\nIn it Ctrl-Shift-F finds, C and V copy and paste, T opens a tab,\nW closes it, D puts two side by side;\nthere and in WolfEditor Ctrl with +, - and 0 sizes the text.\nIn WolfSettings type a part of a setting's name to find it.\n"),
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
    /// The data partition of a disk WolfOS is installed on (ADR-0437).
    System(&'a mut dyn Disk, Extent),
}

/// A block of `extent`, if there is one `lba` blocks into it.
fn inside(extent: &Extent, lba: u64) -> Result<u64, IoError> {
    if lba < extent.blocks() { Ok(extent.first + lba) } else { Err(IoError) }
}

/// A whole disk, for what looks past its volume.
struct Whole<'d, 'a>(&'d mut (dyn Disk + 'a));

impl gpt::BlockDevice for Whole<'_, '_> {
    fn block_size(&self) -> usize {
        self.0.block_size()
    }
    fn blocks(&self) -> u64 {
        self.0.blocks()
    }
    fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), gpt::IoError> {
        self.0.read(lba, block).map_err(|_| gpt::IoError)
    }
    fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), gpt::IoError> {
        self.0.write(lba, block).map_err(|_| gpt::IoError)
    }
    fn flush(&mut self) -> Result<(), gpt::IoError> {
        self.0.flush().map_err(|_| gpt::IoError)
    }
}

/// What `Files::spare` lends.
#[cfg(any(test, protected_desktop))]
pub struct Spare<'f, 'a> {
    pub disk: &'f mut (dyn Disk + 'a),
    pub free: Free<'f>,
}
#[cfg(any(test, protected_desktop))]
pub struct Free<'f> {
    volume: &'f Volume,
    before: Option<&'f Volume>,
}
#[cfg(any(test, protected_desktop))]
impl Free<'_> {
    /// The first run of free blocks at or after `from`.
    pub fn next(&self, from: u64) -> Option<(u64, u64)> {
        self.volume.next_free(self.before, from)
    }
}

/// Given the sector of a WolfStart that lists its keys, a kernel's version
/// and digest, its size, and the signature that came with it.
pub type Accepts = fn(&[u8], &Manifest, u64, &[u8; system_disk::SIGNATURE]) -> bool;

/// What this start of WolfOS brings for a disk of its own.
#[derive(Clone, Copy)]
pub struct Medium {
    /// None if it came from an installed disk, or an older medium.
    pub files: Option<system_disk::Files<'static>>,
    /// Whether a WolfStart with these keys would start a kernel.
    pub accepts: Accepts,
    /// The slot this kernel came from, if an installed disk started it.
    pub slot: Option<Slot>,
    /// Different at every start: an installed disk's identifiers.
    pub seed: [u8; 16],
}

/// Bytes WolfFS read from what it is on, and wrote there.
static MOVED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

fn count(moved: &AtomicU64, block: &[u8]) {
    moved.fetch_add(block.len() as u64, Ordering::Relaxed);
}

impl Disk for Store<'_> {
    fn block_size(&self) -> usize {
        match self {
            Store::Ram(ram) => ram.block_size(),
            Store::Disk(disk) | Store::System(disk, _) => disk.block_size(),
        }
    }
    fn blocks(&self) -> u64 {
        match self {
            Store::Ram(ram) => ram.blocks(),
            Store::Disk(disk) => disk.blocks(),
            Store::System(_, data) => data.blocks(),
        }
    }
    fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> {
        match self {
            Store::Ram(ram) => ram.read(lba, block),
            Store::Disk(disk) => disk.read(lba, block),
            Store::System(disk, data) => disk.read(inside(data, lba)?, block),
        }?;
        count(&MOVED[0], block);
        Ok(())
    }
    fn progress(&self) -> Progress {
        match self {
            Store::Ram(_) => Progress::default(),
            Store::Disk(disk) | Store::System(disk, _) => disk.progress(),
        }
    }
    fn ready(&mut self, who: u64, room: usize, spans: &wolffs::Spans<'_>) -> bool {
        match self {
            Store::Ram(_) => true,
            Store::Disk(disk) => disk.ready(who, room, spans),
            Store::System(disk, data) => {
                let first = data.first;
                disk.ready(who, room, &|each| spans(&mut |lba, count| each(first + lba, count)))
            }
        }
    }
    fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
        match self {
            Store::Ram(ram) => ram.write(lba, block),
            Store::Disk(disk) => disk.write(lba, block),
            Store::System(disk, data) => disk.write(inside(data, lba)?, block),
        }?;
        count(&MOVED[1], block);
        Ok(())
    }
    fn flush(&mut self) -> Result<(), IoError> {
        match self {
            Store::Ram(ram) => ram.flush(),
            Store::Disk(disk) | Store::System(disk, _) => disk.flush(),
        }
    }
    fn settle(&mut self) -> Result<(), IoError> {
        match self {
            Store::Ram(_) => Ok(()),
            Store::Disk(disk) | Store::System(disk, _) => disk.settle(),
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

/// Whether a WolfStart with `keys` would start the medium's kernel.
fn vouched(accepts: Accepts, keys: Option<&[u8]>, files: &system_disk::Files<'_>) -> bool {
    let mut signature = [0; system_disk::SIGNATURE];
    if files.signature.len() == signature.len() {
        signature.copy_from_slice(files.signature);
    }
    keys.is_some_and(|keys| accepts(keys, &system_disk::manifest(files), files.kernel.len() as u64, &signature))
}

/// Why a disk was not made to start WolfOS, or not changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemError {
    /// Limine did not hand over the files an installation needs.
    NoMedium,
    /// This kernel came from an installed disk itself.
    FromDisk,
    /// WolfStart on that disk would not start the kernel.
    NotSigned,
    Disk(system_disk::Error),
    Volume(Error),
}

pub fn system_error_name(error: SystemError) -> &'static [u8] {
    use system_disk::Error as Why;
    match error {
        SystemError::NoMedium => b"this start brought no files to install",
        SystemError::FromDisk => b"this WolfOS came from the installed disk; start the newer one from its own medium",
        SystemError::NotSigned => b"no key that disk trusts signed the kernel",
        SystemError::Volume(error) => error_name(error),
        SystemError::Disk(why) => match why {
            Why::Io => b"the disk reported an error",
            Why::BlockSize => b"its blocks are not 512 bytes",
            Why::TooSmall => b"it is smaller than 71 MiB",
            Why::NotBlank => b"it holds data and was left untouched",
            Why::Files => b"the files of this start are not usable",
            Why::Verify => b"what was written reads back differently",
            Why::NotInstalled => b"WolfOS is not installed on it",
            Why::Changed => b"its start-up files were changed by something else",
            Why::Same => b"it has this version already",
            Why::NoPrevious => b"there is no previous version",
            Why::Damaged => b"the previous version is damaged",
            Why::TooOld => b"the disk had a version with security fixes that this one lacks",
            Why::Unproven => b"the version in use is still on trial: start it first, or roll back",
        },
    }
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
    /// Show this file (`shown_path`) with this built-in program.
    Show(&'static str),
    /// Show it with a program in /apps.
    With(Opener),
}

const UP: u16 = 0x52;
const LEFT: u16 = 0x50;
const RIGHT: u16 = 0x4f;
const HOME: u16 = 0x4a;
const PAGE_UP: u16 = 0x4b;
const END: u16 = 0x4d;
const PAGE_DOWN: u16 = 0x4e;
const DOWN: u16 = 0x51;
const ENTER: u16 = 0x28;
const KEYPAD_ENTER: u16 = 0x58;
/// Shift and the like: keys that do nothing by themselves.
const FIRST_MODIFIER: u16 = 0xe0;
const BACKSPACE: u16 = 0x2a;
const ESCAPE: u16 = 0x29;
const DELETE: u16 = 0x4c;
const SPACE: u16 = 0x2c;
const TAB: u16 = 0x2b;
const KEY_W: u16 = 0x1a;
const KEY_A: u16 = 0x04;
const KEY_X: u16 = 0x1b;
const KEY_V: u16 = 0x19;
const KEY_C: u16 = 0x06;
const KEY_E: u16 = 0x08;
const KEY_F: u16 = 0x09;
const KEY_G: u16 = 0x0a;
const KEY_I: u16 = 0x0c;
const KEY_K: u16 = 0x0e;
const KEY_L: u16 = 0x0f;
const KEY_N: u16 = 0x11;
const KEY_R: u16 = 0x15;
const KEY_S: u16 = 0x16;
const KEY_T: u16 = 0x17;
const KEY_Z: u16 = 0x1d;
const F2: u16 = 0x3b;
const F3: u16 = 0x3c;

/// A line of text being typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    NewFolder,
    NewFile,
    Rename,
    Search,
    /// The path of a folder to show.
    Go,
}

#[derive(Clone, Copy)]
struct Prompt {
    ask: Ask,
    line: Line<PATH_BYTES>,
}

impl Prompt {
    fn as_str(&self) -> &str {
        self.line.as_str()
    }

    fn lead(&self) -> &'static str {
        match self.ask {
            Ask::NewFolder => " New folder: ",
            Ask::NewFile => " New file: ",
            Ask::Rename => " Rename to: ",
            Ask::Search => " Search: ",
            Ask::Go => " ",
        }
    }
}

/// Who asks for a file with `Files::ready`: a program by its pid, and these.
pub const BY_FILES: u64 = u64::MAX;
pub const BY_SHELL: u64 = u64::MAX - 1;
/// The work of sealing files, which nobody waits for (ADR-0534).
#[cfg(any(test, wolfos_desktop))]
const BY_SEALING: u64 = u64::MAX - 3;

/// A path held between WolfFS calls.
#[derive(Clone, Copy, PartialEq)]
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

/// The same immutable backend used by the shell and program file ABI.
#[derive(Clone, Copy)]
pub struct Archive {
    read: fn(&str) -> Result<&'static [u8], Error>,
    list: fn(&str, &mut dyn FnMut(&str, bool, u64)) -> Result<(), Error>,
}

impl Archive {
    pub const fn new(
        read: fn(&str) -> Result<&'static [u8], Error>,
        list: fn(&str, &mut dyn FnMut(&str, bool, u64)) -> Result<(), Error>,
    ) -> Self { Self { read, list } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArchiveDir { Primary, System, Apps }

impl ArchiveDir {
    fn path(self) -> &'static str {
        match self { Self::Primary => "", Self::System => "system", Self::Apps => "system/apps" }
    }
}

/// Virtual entries are not WolfFS directory records and cannot carry
/// on-disk IDs, extents, block counts or CRCs.
#[derive(Clone, Copy)]
enum BrowserEntry {
    Primary(Entry),
    Archive { name: [u8; NAME_BYTES], len: u8, folder: bool, size: u64 },
}

impl BrowserEntry {
    fn archive(name: &str, folder: bool, size: u64) -> Option<Self> {
        if !wolffs::valid_name(name) { return None; }
        let mut bytes = [0; NAME_BYTES];
        bytes[..name.len()].copy_from_slice(name.as_bytes());
        Some(Self::Archive { name: bytes, len: name.len() as u8, folder, size })
    }
    fn name(&self) -> &str {
        match self {
            Self::Primary(e) => e.name(),
            Self::Archive { name, len, .. } => core::str::from_utf8(&name[..usize::from(*len)]).unwrap_or(""),
        }
    }
    fn is_dir(&self) -> bool {
        match self { Self::Primary(e) => e.is_dir(), Self::Archive { folder, .. } => *folder }
    }
    fn size(&self) -> u64 {
        match self { Self::Primary(e) => e.size, Self::Archive { size, .. } => *size }
    }
    fn primary_id(&self) -> Option<u16> {
        match self { Self::Primary(e) => e.id(), Self::Archive { .. } => None }
    }
    fn read_only(&self) -> bool { matches!(self, Self::Archive { .. }) }
}

/// What the last line of the window says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    None,
    /// Delete was pressed once on this entry; again moves it to the trash.
    ConfirmTrash,
    Trashed,
    /// It was put back where it had been.
    PutBack,
    /// Delete was pressed once in the trash, or with Shift: again deletes the
    /// entry for good.
    ConfirmDelete,
    Deleted,
    /// E was pressed once in the trash: again empties it.
    ConfirmEmpty,
    Emptied,
    /// Something of many transactions goes on, or was stopped.
    Working,
    Stopped,
    /// What was asked for is not done in the trash.
    InTrash,
    /// The pointer carries an entry, and is on a folder it can go to, or not.
    Carrying,
    Above,
    /// Of what is marked (ADR-0492): asked before it is deleted, taken by X or
    /// C, and what came of what was done to it.
    ConfirmMarked,
    Taken,
    Told,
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
    /// The file a key is about is on its way from the disk.
    Reading,
}

/// The folders whose files get dates (ADR-0516): Windows' and Linux' programs need them,
/// and a volume with dates is refused by WolfOS from before it, to which a
/// person may want to go back.
const DATED: [&str; 3] = ["data/win/", "data/linux/", "data/mac/"];

fn dated(clock: fn() -> Option<u64>, path: &str) -> Option<u64> {
    DATED.iter().any(|folder| path.starts_with(folder)).then(clock).flatten()
}

/// Each field of `Files` with no disk yet, given to macro `$put`.
macro_rules! closed {
    ($put:ident) => {
        $put! {
            clock: || None,
            disk: Store::Ram(RamDisk { bytes: &mut [] }),
            scratch: [0; BLOCK],
            volume: None,
            next: None,
            error: Some(Error::NotFormatted),
            words: Language::English,
            habits: Habits::PLAIN,
            dir: 0,
            medium: None,
            archive: None,
            archive_dir: ArchiveDir::Primary,
            selected: 0,
            view: [0; VIEW_BYTES],
            viewing: None,
            top: 0,
            grid: (50, 16),
            confirm: None,
            first: 0,
            carried: None,
            marks: Marks::NEW,
            tabs: Tabs::NEW,
            col: 0,
            shift: false,
            ctrl: false,
            cut: None,
            copying: false,
            cut_archive: false,
            note: Note::None,
            prompt: None,
            copied: None,
            search: None,
            order: Order::Name,
            only: None,
            shown_copied: 0,
            tiles: false,
            trail: Trail::NEW,
            peek: None,
            alt: false,
            rows: RefCell::new((None, Rows::new())),
            other_rows: RefCell::new(Rows::new()),
            edit: None,
            waits: None,
            mark: None,
            check: None,
            undo: None,
            last: None,
            work: None,
            origins: [0; ORIGINS_BYTES],
            #[cfg(any(test, wolfos_desktop))]
            people: People::new(),
            #[cfg(any(test, wolfos_desktop))]
            sealed: None,
            #[cfg(any(test, wolfos_desktop))]
            sealing: None,
            #[cfg(any(test, wolfos_desktop))]
            let_in: false,
            #[cfg(any(test, wolfos_desktop))]
            holds: 0,
            #[cfg(any(test, wolfos_desktop))]
            copy: None,
            #[cfg(any(test, wolfos_desktop))]
            copy_went: false,
        }
    };
}

pub struct Files<'a> {
    /// The language it writes (ADR-0533).
    pub words: Language,
    /// What the person chose to open their files with (ADR-0627).
    pub habits: Habits,
    /// The time, in seconds since 1970.
    pub clock: fn() -> Option<u64>,
    disk: Store<'a>,
    scratch: [u8; BLOCK],
    volume: Option<Volume>,
    /// Where another disk's volume is mounted before it takes the place of
    /// `volume`: each is 64 KiB, too large to pass through the stack.
    next: Option<Volume>,
    /// Why the volume is missing, if it is.
    error: Option<Error>,
    medium: Option<Medium>,
    /// The directory shown; 0 is the root.
    dir: u16,
    archive: Option<Archive>,
    archive_dir: ArchiveDir,
    selected: usize,
    view: [u8; VIEW_BYTES],
    /// The length of the file shown, if one is.
    viewing: Option<usize>,
    /// The first row of it shown, and the window's grid.
    top: usize,
    pub grid: (usize, usize),
    /// The entry Delete was pressed on once, awaiting a second press, and
    /// whether that deletes it for good.
    confirm: Option<(Held, bool)>,
    /// The first row of the list shown.
    first: usize,
    /// What the pointer pressed and may carry to a folder, and whether it
    /// left the row it was on.
    carried: Option<(Held, bool)>,
    marks: Marks,
    tabs: Tabs,
    /// The column of the window the pointer is at, as the caller has it.
    pub col: i32,
    /// Whether Shift is held, as the caller has it.
    pub shift: bool,
    /// And whether Ctrl is.
    pub ctrl: bool,
    /// The entry X cut (or C copied, with `copying`), for V.
    cut: Option<Held>,
    copying: bool,
    cut_archive: bool,
    note: Note,
    /// A name or search being typed.
    prompt: Option<Prompt>,
    copied: Option<Line<PATH_BYTES>>,
    /// Only entries whose names contain this are listed.
    search: Option<Prompt>,
    /// How files are in order, and whether they show as large signs
    /// (ADR-0623).
    order: Order,
    /// The one kind of files that is shown beside the folders, and where: in
    /// another folder all are shown.
    only: Option<(&'static str, u16)>,
    /// The percent of a copy the window shows.
    shown_copied: u8,
    tiles: bool,
    /// The folders shown before, for the way back.
    trail: Trail,
    /// The beginning of the chosen text.
    peek: Option<Peek>,
    /// Whether Alt is held, as the caller has it.
    pub alt: bool,
    /// The rows that are shown, and what they are the rows of (ADR-0535).
    rows: RefCell<(Option<Shown>, Rows)>,
    /// Those of a folder somebody else asks for.
    other_rows: RefCell<Rows>,
    /// The file WolfEditor should open.
    edit: Option<Held>,
    /// The key that waits for the disk, and the file it is about.
    waits: Option<(u16, Held)>,
    /// The change `settled` waits for.
    mark: Option<u64>,
    /// The check under way, or done and not told yet.
    check: Option<Checking>,
    /// What went to the trash last, for Z.
    undo: Option<Held>,
    /// Where something was put back.
    last: Option<Held>,
    work: Option<Work>,
    /// `ORIGINS` as it was read last.
    origins: [u8; ORIGINS_BYTES],
    /// Who uses the machine, and whose files these are (ADR-0531).
    #[cfg(any(test, wolfos_desktop))]
    pub people: People,
    /// Whether whoever is here has sealed files, and the keys were given
    /// (ADR-0534).
    #[cfg(any(test, wolfos_desktop))]
    sealed: Option<bool>,
    #[cfg(any(test, wolfos_desktop))]
    sealing: Option<sealing::Sealing>,
    /// Whoever is here typed their passphrase, and the desktop begins again
    /// for them, with their files.
    #[cfg(any(test, wolfos_desktop))]
    pub let_in: bool,
    /// The number of the last file held (ADR-0532): none is used twice.
    #[cfg(any(test, wolfos_desktop))]
    holds: u64,
    #[cfg(any(test, wolfos_desktop))]
    copy: Option<Copying>,
    /// A copy went on, and can at once again.
    #[cfg(any(test, wolfos_desktop))]
    copy_went: bool,
}

/// A large file that is copied while the desktop goes on (ADR-0532). Where to
/// is only asked once all of it is there.
#[cfg(any(test, wolfos_desktop))]
struct Copying {
    who: u64,
    from: Held,
    source: u64,
    draft: u64,
    /// Whoever wants it asked again since `forget_copy`.
    asked: bool,
    done: Option<Result<(), Error>>,
}
/// Larger files are copied so.
#[cfg(any(test, wolfos_desktop))]
const COPY_AT_ONCE: u64 = 1 << 20;

/// A check of the volume, some blocks at a time (ADR-0483).
struct Checking {
    /// The person asked for it. Otherwise it began by itself.
    asked: bool,
    /// `check` said what the files are like: whoever asks again wants a new one.
    told: bool,
    /// The volume was not closed, and how it is has not been told.
    unclosed: bool,
    files: wolffs::Check,
    /// The files are done.
    read: bool,
    failed: Option<Error>,
    kernels: Kernels,
    done: bool,
}

impl Checking {
    fn new(unclosed: bool) -> Self {
        let kernels = Kernels { state: None, at: None, found: [None; 2], failed: None };
        Self { asked: false, told: false, unclosed, files: wolffs::Check::new(), read: false, failed: None, kernels, done: false }
    }
}

/// The kernels on an installed disk, against their digests.
struct Kernels {
    state: Option<system_disk::State>,
    at: Option<(Slot, system_disk::Intact)>,
    found: [Option<(Slot, bool)>; 2],
    failed: Option<system_disk::Error>,
}

impl Kernels {
    fn step(&mut self, disk: &mut Store<'_>) -> Step {
        let Store::System(disk, _) = disk else { return Step::Done };
        self.go_on(*disk).unwrap_or_else(|why| {
            self.failed = Some(why);
            Step::Done
        })
    }

    fn go_on(&mut self, disk: &mut dyn Disk) -> Result<Step, system_disk::Error> {
        let Some(state) = &self.state else {
            self.state = Some(system_disk::state(&mut Whole(disk))?);
            return Ok(Step::Went);
        };
        let Some((slot, check)) = &mut self.at else {
            let next = match self.found {
                [None, _] => state.active,
                [_, None] if state.previous => state.active.other(),
                _ => return Ok(Step::Done),
            };
            self.at = Some((next, system_disk::Intact::new(state, next)));
            return Ok(Step::Went);
        };
        const MOST: u32 = wolffs::CHECK_BLOCKS as u32;
        let (first, count) = check.next(state, MOST);
        if !disk.ready(wolffs::BY_CHECK, 0, &|each| each(first, count.into())) {
            return Ok(Step::Waits);
        }
        if let Some(whole) = check.step(&mut Whole(disk), state, MOST)? {
            self.found[usize::from(self.found[0].is_some())] = Some((*slot, whole));
            self.at = None;
        }
        Ok(Step::Went)
    }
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

    /// WolfFiles with no disk yet, built in place: its tables are MiB of
    /// zeros, which are neither for the stack nor for the kernel's file. Start
    /// it with [`start_in_place`](Self::start_in_place).
    #[cfg_attr(test, allow(dead_code, reason = "only the desktop session has a static of it"))]
    pub fn closed_at(place: &mut MaybeUninit<Self>) -> &mut Self {
        let at = place.as_mut_ptr();
        macro_rules! write {
            ($($(#[$when:meta])* $field:ident: $value:expr,)*) => {
                // SAFETY: `at` is room for all of it that only this refers
                // to, and no value is dropped by writing.
                $($(#[$when])* unsafe { (&raw mut (*at).$field).write($value) };)*
            };
        }
        closed!(write);
        // SAFETY: every field was just written: `closed` makes a whole one
        // of the same list.
        unsafe { &mut *at }
    }

    #[cfg(test)]
    pub fn closed() -> Self {
        macro_rules! whole {
            ($($(#[$when:meta])* $field:ident: $value:expr,)*) => { Self { $($(#[$when])* $field: $value,)* } };
        }
        closed!(whole)
    }

    /// [`start`](Self::start), in place: whatever was shown is dropped.
    pub fn start_in_place(&mut self, bytes: &'a mut [u8]) {
        self.disk = Store::Ram(RamDisk::new(bytes));
        self.volume = None;
        self.forget_rows();
        self.archive = None;
        self.error = None;
        self.home();
        self.cut = None;
        self.copying = false;
        (self.order, self.trail, self.peek) = (Order::Name, Trail::NEW, None);
        self.edit = None;
        (self.undo, self.work, self.marks, self.tabs) = (None, None, Marks::NEW, Tabs::NEW);
        if let Err(error) = self.seed() {
            self.volume = None;
            self.error = Some(error);
        }
    }

    fn seed(&mut self) -> Result<(), Error> {
        wolffs::format(&mut self.disk, &mut self.scratch)?;
        Volume::mount_into(&mut self.volume, &mut self.disk, &mut self.scratch)?;
        let volume = self.volume.as_mut().ok_or(Error::Corrupt)?;
        for (path, contents) in SEED {
            match contents {
                None => volume.mkdir(&mut self.disk, &mut self.scratch, path)?,
                Some(data) => volume.write(&mut self.disk, &mut self.scratch, path, data)?,
            }
        }
        // Mount again: what WolfFiles shows is what the disk holds.
        Volume::mount_into(&mut self.volume, &mut self.disk, &mut self.scratch)
    }

    /// The disk's bytes, to damage them in tests.
    #[cfg(test)]
    fn disk_bytes(&mut self) -> &mut [u8] {
        match &mut self.disk {
            Store::Ram(ram) => ram.bytes,
            Store::Disk(_) | Store::System(..) => &mut [],
        }
    }

    /// Bytes read from the disk and written to it since the start.
    pub fn moved(&self) -> (u64, u64) {
        (MOVED[0].load(Ordering::Relaxed), MOVED[1].load(Ordering::Relaxed))
    }

    /// Whether the volume is on a persistent disk.
    pub fn on_disk(&self) -> bool {
        matches!(self.disk, Store::Disk(_) | Store::System(..))
    }

    /// The volume's two superblocks as they are on the disk now, by which it
    /// can be told whether anyone else wrote to it. None in RAM, or if they
    /// can't be read.
    #[cfg(any(test, protected_desktop))]
    #[inline(never)]
    pub fn disk_mark(&mut self) -> Option<[u8; 2 * BLOCK]> {
        if !self.on_disk() {
            return None;
        }
        let mut mark = [0; 2 * BLOCK];
        // From the disk itself.
        self.disk.settle().ok()?;
        for (slot, block) in mark.chunks_exact_mut(BLOCK).enumerate() {
            self.disk.read(slot as u64, block).ok()?;
        }
        Some(mark)
    }

    /// Whether WolfOS was started from this disk, which has the identifier
    /// `started`, by a WolfStart that does not ask who signed a kernel.
    #[cfg(any(test, protected_desktop))]
    pub fn starts_unsigned_from(&mut self, started: Option<[u8; 16]>) -> Result<(), &'static str> {
        match self.started_from(started)? {
            (_, false) => Ok(()),
            (_, true) => Err("only_signed_kernels_start_here"),
        }
    }

    /// Whether what a TPM knows of this start stands for all that ran before
    /// this kernel (ADR-0539), or why not.
    #[cfg(any(test, target_os = "none"))]
    fn measured_from(&mut self, started: Option<[u8; 16]>, uefi: bool) -> Result<(), &'static str> {
        match self.started_from(started)? {
            _ if !uefi => Err("this machine started through a BIOS, which does not measure enough"),
            (state, _) if !state.sealed() => Err("the disk was installed before this was possible"),
            (_, false) => Err("this disk starts kernels that nobody signed"),
            _ => Ok(()),
        }
    }

    #[cfg(target_os = "none")]
    pub fn start_is_measured(&mut self) -> Result<(), &'static str> {
        self.measured_from(crate::start_medium::disk(), crate::start_medium::by_uefi())
    }

    /// A host has no firmware to ask.
    #[cfg(all(test, not(target_os = "none")))]
    pub fn start_is_measured(&mut self) -> Result<(), &'static str> {
        self.measured_from(None, false)
    }

    /// The disk this kernel was `started` from, if that is the one in use,
    /// and whether its WolfStart asks who signed a kernel.
    #[cfg(any(test, target_os = "none"))]
    #[inline(never)]
    fn started_from(&mut self, started: Option<[u8; 16]>) -> Result<(system_disk::State, bool), &'static str> {
        const NOT: &str = "wolfos_did_not_start_from_this_disk";
        let Store::System(disk, _) = &mut self.disk else { return Err(NOT) };
        let slot = self.medium.as_ref().and_then(|medium| medium.slot).ok_or(NOT)?;
        let mut block = [0; BLOCK];
        // Its table's header; the identifier stands at 56.
        disk.read(1, &mut block).map_err(|_| "disk_not_read")?;
        let state = system_disk::state(&mut Whole(*disk)).map_err(|_| "disk_not_read")?;
        if started.is_none_or(|id| block[56..72] != id) || state.active != slot {
            return Err(NOT);
        }
        system_disk::asks_who_signed(&mut Whole(*disk), &state).map(|asks| (state, asks)).map_err(|_| "disk_not_read")
    }

    /// The volume's disk and the blocks of it that neither its files nor the
    /// state before the last change use. None of the volume's functions may be
    /// used before what was written there is of no more use.
    #[cfg(any(test, protected_desktop))]
    #[inline(never)]
    pub fn spare(&mut self) -> Result<Spare<'_, 'a>, &'static str> {
        let volume = self.volume.as_ref().filter(|_| !matches!(self.disk, Store::Ram(_))).ok_or("no_volume_on_a_disk")?;
        let before = match Volume::mount_previous_into(&mut self.next, &mut self.disk, &mut self.scratch) {
            Ok(()) => self.next.as_ref(),
            // There is none, or nobody can use it.
            Err(Error::Io) => return Err("disk_not_read"),
            Err(_) => None,
        };
        Ok(Spare { disk: &mut self.disk, free: Free { volume, before } })
    }

    /// Use the WolfFS volume on `disk` from now on, in place of the RAM
    /// disk, if it mounts. Otherwise nothing changes and `disk` comes back.
    pub fn use_disk(&mut self, disk: &'a mut dyn Disk) -> Result<(), (&'a mut dyn Disk, DiskError)> {
        if disk.block_size() != BLOCK {
            return Err((disk, DiskError::BlockSize));
        }
        let mut store = match system_disk::open(&mut Whole(disk)) {
            Ok(system) => Store::System(disk, system.data),
            Err(_) => Store::Disk(disk),
        };
        match Volume::mount_into(&mut self.next, &mut store, &mut self.scratch) {
            Ok(()) => {
                self.switch(store);
                // A new one has nothing to read.
                if self.volume.as_ref().is_some_and(|volume| !volume.closed() && volume.generation() > 1) {
                    self.check = Some(Checking::new(true));
                }
                Ok(())
            }
            Err(error) => match store {
                Store::Disk(disk) | Store::System(disk, _) => Err((disk, DiskError::Fs(error))),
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
            .and_then(|()| Volume::mount_into(&mut self.next, &mut store, &mut self.scratch));
        match (made, store) {
            (Ok(()), store) => {
                self.switch(store);
                Ok(())
            }
            (Err(error), Store::Disk(disk)) => Err((disk, DiskError::Fs(error))),
            (Err(_), Store::Ram(_) | Store::System(..)) => unreachable!("built as a disk"),
        }
    }

    /// The files of this start, for `install` and `update_system`.
    pub fn set_medium(&mut self, medium: Medium) {
        self.medium = Some(medium);
    }

    /// Make `disk`, which must be blank, one that WolfOS starts from by
    /// itself, and use the new, empty volume on it. The RAM disk's files
    /// are not copied. Whatever fails, the disk starts nothing.
    pub fn install(&mut self, disk: &'a mut dyn Disk) -> Result<(), (&'a mut dyn Disk, SystemError)> {
        let Some(Medium { files: Some(files), seed, accepts, .. }) = self.medium else { return Err((disk, SystemError::NoMedium)) };
        if !vouched(accepts, system_disk::keys_in(files.start), &files) {
            return Err((disk, SystemError::NotSigned));
        }
        let data = match system_disk::prepare(&mut Whole(disk), &files) {
            Ok(system) => system.data,
            Err(why) => return Err((disk, SystemError::Disk(why))),
        };
        let mut store = Store::System(disk, data);
        let made = wolffs::format(&mut store, &mut self.scratch)
            .and_then(|()| Volume::mount_into(&mut self.next, &mut store, &mut self.scratch));
        let Store::System(disk, _) = store else { unreachable!("built as a system disk") };
        if let Err(why) = made {
            return Err((disk, SystemError::Volume(why)));
        }
        if let Err(why) = system_disk::publish(&mut Whole(disk), &files, seed) {
            self.next = None;
            return Err((disk, SystemError::Disk(why)));
        }
        self.switch(Store::System(disk, data));
        Ok(())
    }

    /// The kernels of the installed disk in use; `None` if the files are on
    /// no such disk.
    pub fn system(&mut self) -> Option<Result<system_disk::State, system_disk::Error>> {
        let Store::System(disk, _) = &mut self.disk else { return None };
        Some(system_disk::state(&mut Whole(*disk)))
    }

    /// Put the kernel that runs now on the installed disk, to start from
    /// there next time. It must have come from somewhere else.
    pub fn update_system(&mut self) -> Result<system_disk::State, SystemError> {
        let Store::System(disk, _) = &mut self.disk else { return Err(SystemError::Disk(system_disk::Error::NotInstalled)) };
        let medium = self.medium.as_ref().ok_or(SystemError::NoMedium)?;
        if medium.slot.is_some() {
            return Err(SystemError::FromDisk);
        }
        let files = medium.files.as_ref().ok_or(SystemError::NoMedium)?;
        let disk = &mut Whole(*disk);
        let state = system_disk::state(disk).map_err(SystemError::Disk)?;
        // A disk from before WolfStart gets this medium's.
        let accepted = match state.standing(state.active) {
            Some(_) => {
                let keys = system_disk::start_keys(disk, &state).map_err(SystemError::Disk)?;
                vouched(medium.accepts, keys.as_ref().map(|keys| &keys[..]), files)
            }
            None => vouched(medium.accepts, system_disk::keys_in(files.start), files),
        };
        if !accepted {
            return Err(SystemError::NotSigned);
        }
        system_disk::update(disk, files).map_err(SystemError::Disk)
    }

    /// Start the installed disk through this medium's WolfStart from now on,
    /// with the keys it trusts, if it would start the kernel in use there.
    pub fn trust_medium(&mut self) -> Result<system_disk::State, SystemError> {
        let Store::System(disk, _) = &mut self.disk else { return Err(SystemError::Disk(system_disk::Error::NotInstalled)) };
        let medium = self.medium.as_ref().ok_or(SystemError::NoMedium)?;
        if medium.slot.is_some() {
            return Err(SystemError::FromDisk);
        }
        let files = medium.files.as_ref().ok_or(SystemError::NoMedium)?;
        let disk = &mut Whole(*disk);
        let state = system_disk::state(disk).map_err(SystemError::Disk)?;
        let kept = system_disk::signature(disk, &state, state.active).map_err(SystemError::Disk)?;
        let (signature, bytes, kernel) = kept.ok_or(SystemError::Disk(system_disk::Error::NotInstalled))?;
        if !system_disk::keys_in(files.start).is_some_and(|keys| (medium.accepts)(keys, &kernel, bytes, &signature)) {
            return Err(SystemError::NotSigned);
        }
        system_disk::renew(disk, files.start).map_err(SystemError::Disk)
    }

    /// This kernel, started on trial from the installed disk, works.
    pub fn confirm_start(&mut self) -> Result<bool, SystemError> {
        let (Store::System(disk, _), Some(Medium { slot: Some(slot), .. })) = (&mut self.disk, &self.medium) else { return Ok(false) };
        system_disk::confirm(&mut Whole(*disk), *slot).map_err(SystemError::Disk)
    }

    /// Start the installed disk's previous kernel from now on.
    pub fn rollback_system(&mut self) -> Result<system_disk::State, SystemError> {
        let Store::System(disk, _) = &mut self.disk else { return Err(SystemError::Disk(system_disk::Error::NotInstalled)) };
        system_disk::rollback(&mut Whole(*disk)).map_err(SystemError::Disk)
    }

    /// Use `store`, whose volume is mounted as `next`.
    fn switch(&mut self, store: Store<'a>) {
        #[cfg(any(test, wolfos_desktop))]
        self.stop_sealing();
        self.disk = store;
        self.check = None;
        self.forget_rows();
        core::mem::swap(&mut self.volume, &mut self.next);
        self.next = None;
        #[cfg(any(test, wolfos_desktop))]
        self.lock_files();
        self.error = None;
        self.home();
        self.cut = None;
        self.copying = false;
        self.edit = None;
        (self.undo, self.work, self.marks, self.tabs) = (None, None, Marks::NEW, Tabs::NEW);
    }

    /// Attach the existing boot archive; legacy disks with a root
    /// "system" entry keep their data and never get shadowed.
    pub fn attach_archive(&mut self, archive: Archive) {
        self.archive = Some(archive);
        self.home();
    }

    fn archive_mounted(&self) -> bool {
        self.archive.is_some() && self.volume.as_ref().is_some_and(|v| v.find("system").is_none())
    }

    fn archive_path(&self, path: &str) -> bool {
        self.archive_mounted() && (path == "system" || path.starts_with("system/"))
    }

    /// The displayed bytes came from the immutable boot archive, not
    /// from a WolfFS CRC-verified read.
    pub fn viewing_archive(&self) -> bool {
        self.viewing.is_some() && self.archive_dir != ArchiveDir::Primary
    }

    /// Back to the root, first entry selected, no file shown: how
    /// WolfFiles opens after it was closed.
    pub fn home(&mut self) {
        self.dir = 0;
        self.archive_dir = ArchiveDir::Primary;
        self.selected = 0;
        (self.first, self.carried) = (0, None);
        self.viewing = None;
        self.confirm = None;
        self.cut = None;
        (self.marks.shown, self.marks.taken) = (Slots::NONE, Slots::NONE);
        self.copying = false;
        self.cut_archive = false;
        self.note = Note::None;
        self.prompt = None;
        self.search = None;
    }

    /// After the volume changed elsewhere (WolfShell): back to the root if
    /// the folder shown is gone, and nothing marked that no longer exists.
    pub fn refresh(&mut self) {
        let Some(volume) = &self.volume else { return };
        if self.archive_dir != ArchiveDir::Primary && !self.archive_mounted() {
            self.home();
            return;
        }
        if self.dir != 0 && !volume.entries().any(|e| e.id() == Some(self.dir)) {
            self.home();
            return;
        }
        if self.cut.is_some_and(|cut| if self.cut_archive { !self.archive_path(cut.as_str()) } else { volume.find(cut.as_str()).is_none() }) {
            self.cut = None;
            self.copying = false;
            self.cut_archive = false;
        }
        if self.undo.is_some_and(|undo| volume.find(undo.as_str()).is_none()) {
            self.undo = None;
        }
        self.confirm = None;
        self.viewing = None;
        self.selected = self.selected.min(self.rows_len().saturating_sub(1));
    }

    /// The file to show, after `Event::Show`.
    pub fn shown_path<'o>(&self, out: &'o mut [u8; PATH_BYTES]) -> Option<&'o str> {
        let path = self.selected_path()?;
        out[..path.len].copy_from_slice(&path.bytes[..path.len]);
        core::str::from_utf8(&out[..path.len]).ok()
    }

    /// The file WolfEditor should open, after `Event::Edit`.
    pub fn edit_path(&self) -> Option<&str> {
        self.edit.as_ref().map(Held::as_str)
    }

    /// Read a whole file for WolfEditor; its length.
    pub fn read_file(&mut self, path: &str, out: &mut [u8]) -> Result<usize, Error> {
        if self.archive_path(path) {
            let bytes = (self.archive.ok_or(Error::NotFound)?.read)(path)?;
            out.get_mut(..bytes.len()).ok_or(Error::BufferTooSmall)?.copy_from_slice(bytes);
            return Ok(bytes.len());
        }
        let volume = self.volume.as_ref().ok_or(Error::NotFormatted)?;
        volume.read(&mut self.disk, &mut self.scratch, path, out)
    }

    /// The program that shows or runs the user's file at `path`, if there is
    /// one for it.
    pub fn program_for(&mut self, path: &str) -> Option<&'static str> {
        let name = path.rsplit('/').next().unwrap_or(path);
        if self.archive_path(path) {
            return None;
        }
        if let Some((program, within)) = application(name) {
            let (mut inner, mut len) = ([0; PATH_BYTES], 0);
            for part in [path, "/", within] {
                inner.get_mut(len..len + part.len())?.copy_from_slice(part.as_bytes());
                len += part.len();
            }
            let inner = core::str::from_utf8(&inner[..len]).ok()?;
            return self.volume.as_ref()?.find(inner).filter(|entry| entry.is_dir()).map(|_| program);
        }
        shown_by(name).or_else(|| {
            let mut begin = [0; BEGIN];
            let len = self.volume.as_ref()?.begins(&mut self.disk, &mut self.scratch, path, &mut begin).ok()?;
            run_by(name, &begin[..len])
        })
    }

    /// Whether reading `path`, or with `copies` copying it, would not wait for
    /// the disk (ADR-0481). If not, it is on its way: ask again as `who`.
    pub fn ready(&mut self, who: u64, path: &str, copies: bool) -> bool {
        if self.archive_path(path) {
            return true;
        }
        #[cfg(any(test, wolfos_desktop))]
        if copies && self.on_disk() && self.volume.as_ref().and_then(|volume| volume.find(path)).is_some_and(|entry| entry.size > COPY_AT_ONCE) {
            return self.copy_large(who, path);
        }
        self.volume.as_ref().is_none_or(|volume| volume.ready(&mut self.disk, who, path, copies))
    }

    /// `ready`, for what starting the program at `path` reads beside it: the
    /// registry that says which package it is from.
    pub fn package_ready(&mut self, who: u64, path: &str) -> bool {
        #[cfg(wolfos_desktop)]
        if path.ends_with(".elf") || path.ends_with(".wpkg") {
            return self.ready(who, crate::wolfpkg::REGISTRY, false);
        }
        let _ = (who, path);
        true
    }

    /// Whether a file of `bytes` can be written without waiting for the disk.
    #[cfg(any(test, wolfos_desktop))]
    pub fn room(&mut self, who: u64, bytes: usize) -> bool {
        self.volume.as_ref().is_none_or(|volume| self.disk.ready(who, volume.room(bytes as u64), &|_| {}))
    }

    /// Go on with the copy of `path` for `who`, or begin it. Whether it is
    /// done, or can't be: `copy_file` then says how.
    #[cfg(any(test, wolfos_desktop))]
    #[inline(never)]
    fn copy_large(&mut self, who: u64, path: &str) -> bool {
        match &mut self.copy {
            Some(copy) if copy.who == who && copy.from.as_str() == path => copy.asked = true,
            // One after the other.
            Some(copy) if copy.who != who => return false,
            _ => {
                self.stop_copy();
                let begun = self.hold(path).and_then(|(source, _)| {
                    self.draft().map(|draft| (source, draft)).inspect_err(|_| self.drop_hold(source))
                });
                let (Ok((source, draft)), from) = (begun, Held::of(path)) else { return true };
                self.copy = Some(Copying { who, from, source, draft, asked: true, done: None });
            }
        }
        let (Some(copy), Some(volume)) = (&mut self.copy, &mut self.volume) else { return true };
        if copy.done.is_none() {
            match volume.copy_part(&mut self.disk, &mut self.scratch, who, copy.source, copy.draft) {
                Ok(Step::Waits) => {}
                Ok(Step::Went) => self.copy_went = true,
                Ok(Step::Done) => copy.done = Some(Ok(())),
                Err(why) => copy.done = Some(Err(why)),
            }
        }
        copy.done.is_some()
    }

    /// Whether a copy went on since this was last asked, and can again.
    #[cfg(any(test, wolfos_desktop))]
    pub fn copy_went(&mut self) -> bool {
        core::mem::take(&mut self.copy_went)
    }

    /// Give up a copy nobody has asked for since the last time.
    #[cfg(any(test, wolfos_desktop))]
    pub fn forget_copy(&mut self) {
        if self.copy.as_mut().is_some_and(|copy| !core::mem::take(&mut copy.asked)) {
            self.stop_copy();
        }
    }

    #[cfg(any(test, wolfos_desktop))]
    fn stop_copy(&mut self) {
        if let Some(copy) = self.copy.take() {
            self.drop_hold(copy.source);
            self.drop_hold(copy.draft);
        }
    }

    /// Files a part at a time (ADR-0532): what is held, by its number.
    #[cfg(any(test, wolfos_desktop))]
    pub fn hold(&mut self, path: &str) -> Result<(u64, u64), Error> {
        self.holds += 1;
        let size = self.volume.as_mut().ok_or(Error::NotFormatted)?.hold(self.holds, path)?;
        Ok((self.holds, size))
    }
    #[cfg(wolfos_desktop)]
    pub fn check_hold(&mut self, who: u64, id: u64) -> Result<Step, Error> {
        self.volume.as_mut().ok_or(Error::NotFormatted)?.check_hold(&mut self.disk, &mut self.scratch, who, id)
    }
    #[cfg(wolfos_desktop)]
    pub fn hold_ready(&mut self, who: u64, id: u64, offset: u64, len: usize) -> bool {
        self.volume.as_ref().is_none_or(|volume| volume.hold_ready(&mut self.disk, who, id, offset, len))
    }
    #[cfg(wolfos_desktop)]
    pub fn read_hold(&mut self, id: u64, offset: u64, out: &mut [u8]) -> Result<usize, Error> {
        self.volume.as_ref().ok_or(Error::NotFormatted)?.read_hold(&mut self.disk, &mut self.scratch, id, offset, out)
    }
    #[cfg(any(test, wolfos_desktop))]
    pub fn draft(&mut self) -> Result<u64, Error> {
        self.holds += 1;
        self.volume.as_mut().ok_or(Error::NotFormatted)?.draft(self.holds)?;
        Ok(self.holds)
    }
    #[cfg(wolfos_desktop)]
    pub fn append(&mut self, id: u64, data: &[u8]) -> Result<(), Error> {
        self.volume.as_mut().ok_or(Error::NotFormatted)?.append(&mut self.disk, &mut self.scratch, id, data)
    }
    #[cfg(any(test, wolfos_desktop))]
    pub fn finish(&mut self, id: u64, path: &str) -> Result<(), Error> {
        if self.archive_path(path) { return Err(Error::ReadOnly); }
        let volume = self.volume.as_mut().ok_or(Error::NotFormatted)?;
        volume.date_changes(dated(self.clock, path));
        volume.finish(&mut self.disk, &mut self.scratch, id, path)
    }
    #[cfg(any(test, wolfos_desktop))]
    pub fn drop_hold(&mut self, id: u64) {
        if let Some(volume) = &mut self.volume {
            volume.let_go(id);
        }
    }

    /// Write a whole file for WolfEditor, in one WolfFS transaction.
    pub fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), Error> {
        if self.archive_path(path) || is_key(path) { return Err(Error::ReadOnly); }
        self.write_whole(path, data)
    }

    fn write_whole(&mut self, path: &str, data: &[u8]) -> Result<(), Error> {
        let volume = self.volume.as_mut().ok_or(Error::NotFormatted)?;
        volume.date_changes(dated(self.clock, path));
        volume.write(&mut self.disk, &mut self.scratch, path, data)
    }

    /// Copy the file `from` to the new file `to`: read with its CRC
    /// checked, written in one transaction, whatever its size. Folders and
    /// names already taken are refused.
    pub fn copy_file(&mut self, from: &str, to: &str) -> Result<(), Error> {
        if self.archive_path(to) || is_key(to) { return Err(Error::ReadOnly); }
        if self.archive_path(from) {
            if self.exists(to) { return Err(Error::AlreadyExists); }
            let bytes = (self.archive.ok_or(Error::NotFound)?.read)(from)?;
            return self.write_file(to, bytes);
        }
        #[cfg(any(test, wolfos_desktop))]
        if let Some(Copying { draft, done: Some(done), .. }) = self.copy.as_ref().filter(|copy| copy.from.as_str() == from) {
            let (draft, done) = (*draft, *done);
            let done = done.and_then(|()| if self.exists(to) { Err(Error::AlreadyExists) } else { self.finish(draft, to) });
            self.stop_copy();
            return done;
        }
        let volume = self.volume.as_mut().ok_or(Error::NotFormatted)?;
        volume.date_changes(dated(self.clock, to));
        volume.copy(&mut self.disk, &mut self.scratch, from, to)
    }

    /// How far the changes made so far have come (ADR-0482). A RAM disk has
    /// nothing under way, and keeps nothing either: see `on_disk`.
    pub fn progress(&self) -> Progress {
        self.disk.progress()
    }

    /// Whether every change made before this was first asked is on the disk,
    /// or never will be. `settle` then tells which.
    pub fn settled(&mut self) -> bool {
        let progress = self.progress();
        let mark = *self.mark.get_or_insert(progress.given);
        let settled = progress.stays(mark).is_some();
        if settled {
            self.mark = None;
        }
        settled
    }

    /// Let go of the disk, once everything is on it. There are no files until
    /// the next start. Refused on the RAM disk, which can't be taken out.
    pub fn eject(&mut self) -> Result<(), Error> {
        if !self.on_disk() || self.volume.is_none() {
            return Err(Error::NotFormatted);
        }
        self.close();
        self.settle()?;
        #[cfg(any(test, wolfos_desktop))]
        {
            self.stop_sealing();
            self.sealed = None;
        }
        (self.check, self.volume, self.error) = (None, None, Some(Error::Ejected));
        self.home();
        Ok(())
    }

    /// Wait until every change is on the disk.
    pub fn settle(&mut self) -> Result<(), Error> {
        self.disk.settle().map_err(|_| Error::Io)
    }

    /// Whether a check of every file against its checksum (ADR-0207), and of
    /// the kernels beside them, is done. If not it is begun, once every change
    /// is on the disk, and `step_check` goes on with it (ADR-0483). `check`
    /// and `check_kernels` then tell.
    pub fn checked(&mut self) -> bool {
        if self.check.as_ref().is_some_and(|check| check.asked && !check.told) {
            return self.check.as_ref().is_some_and(|check| check.done);
        }
        if !self.settled() {
            return false;
        }
        // The disk's own copy is read. What it failed with is told by `settle`.
        let _ = self.settle();
        self.check = Some(Checking { asked: true, ..Checking::new(self.check_unclosed()) });
        // Memory has nothing to wait for.
        while !self.on_disk() && self.step_check() == Step::Went {}
        !self.on_disk()
    }

    /// Whether the volume was not closed, and the check that asks for is not
    /// done yet.
    fn check_unclosed(&self) -> bool {
        self.check.as_ref().is_some_and(|check| check.unclosed && !check.done)
    }

    /// Go on with the check under way, if any, without waiting for the disk.
    pub fn step_check(&mut self) -> Step {
        let Some(check) = self.check.as_mut().filter(|check| !check.done) else { return Step::Done };
        let step = match &self.volume {
            Some(volume) if !check.read => match volume.check(&mut self.disk, &mut self.scratch, &mut check.files) {
                Ok(Step::Done) => {
                    check.read = true;
                    Step::Went
                }
                Ok(step) => step,
                Err(why) => {
                    (check.failed, check.read) = (Some(why), true);
                    Step::Went
                }
            },
            _ if check.asked => check.kernels.step(&mut self.disk),
            _ => Step::Done,
        };
        check.done = step == Step::Done;
        step
    }

    /// How the check of the files went that began because the volume was not
    /// closed, once.
    pub fn take_report(&mut self) -> Option<Result<wolffs::Verified, Error>> {
        let check = self.check.as_mut().filter(|check| check.unclosed && (check.read || check.done))?;
        check.unclosed = false;
        let report = check.failed.map_or(Ok(check.files.verified), Err);
        if !check.asked {
            self.check = None;
        }
        Some(report)
    }

    /// What the check that `checked` waited for found: gives `bad` the path of
    /// the first damaged files, and why.
    pub fn check(&mut self, bad: &mut dyn FnMut(&str, Error)) -> Result<wolffs::Verified, Error> {
        while !self.checked() {
            self.step_check();
        }
        let volume = self.volume.as_ref().ok_or(Error::NotFormatted)?;
        let check = self.check.as_mut().ok_or(Error::NotFormatted)?;
        check.told = true;
        if let Some(why) = check.failed {
            return Err(why);
        }
        for (entry, why) in check.files.bad.iter().flatten() {
            let mut path = [0u8; PATH_BYTES];
            // Whoever is not the owner is not told what others call theirs.
            bad(volume.path(&volume.seen(*entry), &mut path).unwrap_or("another person's"), *why);
        }
        Ok(check.files.verified)
    }

    /// What it found of the kernels on an installed disk. Ends it.
    pub fn check_kernels(&mut self, each: &mut dyn FnMut(Slot, bool)) -> Result<(), SystemError> {
        let Some(check) = self.check.take() else { return Ok(()) };
        for (slot, whole) in check.kernels.found.into_iter().flatten() {
            each(slot, whole);
        }
        check.kernels.failed.map_or(Ok(()), |why| Err(SystemError::Disk(why)))
    }

    /// Say on the disk that nothing was cut short, as the session ends
    /// (ADR-0483): not before a volume that was not closed has been read.
    pub fn close(&mut self) {
        if !self.on_disk() || self.progress().failed || self.check_unclosed() {
            return;
        }
        if let Some(volume) = &mut self.volume {
            // Without the mark the next start reads the files, no more.
            let _ = volume.close(&mut self.disk, &mut self.scratch);
        }
    }

    /// The entry at `path`; the root has none.
    pub fn entry(&self, path: &str) -> Option<Entry> {
        self.volume.as_ref()?.find(path)
    }

    /// Show the folder at `path`, if there is one: from the root, `""` the
    /// root itself.
    pub fn go_to(&mut self, path: &str) {
        let archive = [ArchiveDir::System, ArchiveDir::Apps].into_iter().find(|dir| dir.path() == path && self.archive_mounted());
        let dir = if path.is_empty() || archive.is_some() { Some(0) } else { self.entry(path).and_then(|entry| entry.id()) };
        if let Some(dir) = dir {
            self.home();
            self.dir = dir;
            self.archive_dir = archive.unwrap_or(ArchiveDir::Primary);
            self.visit();
        }
    }

    /// Give `each` the slots and entries of the volume whose name has `sought`
    /// in it, but what is in the trash, until it wants no more.
    pub fn find_all(&self, sought: &str, each: &mut dyn FnMut(usize, &Entry) -> bool) {
        let Some(volume) = &self.volume else { return };
        let below = Below::of(volume, 0, self.trash_id());
        let _ = (0..MAX_ENTRIES).filter_map(|slot| Some((slot, volume.at(slot)?)))
            .filter(|(_, entry)| (entry.id().is_none() || entry.id() != self.trash_id()) && below.holds(entry.parent()) && unicode_text::contains(entry.name(), sought))
            .try_for_each(|(slot, entry)| each(slot, &entry).then_some(()));
    }

    /// Show what is in `slot` where it is, chosen; a folder from within.
    pub fn show_slot(&mut self, slot: usize) {
        let Some(entry) = self.volume.as_ref().and_then(|volume| volume.at(slot)) else { return };
        self.home();
        self.viewing = None;
        self.dir = if entry.is_dir() { entry.id().unwrap_or(0) } else { entry.parent() };
        self.archive_dir = ArchiveDir::Primary;
        self.visit();
        if !entry.is_dir() {
            self.select(|own| matches!(own, BrowserEntry::Primary(own) if own.name() == entry.name()));
        }
    }

    /// Give `each` what is in the folder at `path` (the root is `""`),
    /// folders first, then files by name, as WolfFiles lists them.
    pub fn folder(&self, path: &str, each: &mut dyn FnMut(&Entry)) -> Result<(), Error> {
        let volume = self.volume.as_ref().ok_or(Error::NotFormatted)?;
        let dir = if path.is_empty() {
            0
        } else {
            volume.find(path).ok_or(Error::NotFound)?.id().ok_or(Error::NotADirectory)?
        };
        let mut rows = self.other_rows.try_borrow_mut().map_err(|_| Error::Busy)?;
        rows.len = 0;
        for (slot, _) in volume.children_at(dir) {
            rows.push(slot);
        }
        rows.sort(|slot| volume.at(slot).map(BrowserEntry::Primary), Order::Name, dir);
        for entry in rows.as_slice().iter().filter_map(|&slot| volume.at(usize::from(slot))) {
            each(&entry);
        }
        Ok(())
    }

    /// Make the folder `path`, in one transaction.
    pub fn make_folder(&mut self, path: &str) -> Result<(), Error> {
        if self.archive_path(path) { return Err(Error::ReadOnly); }
        let volume = self.volume.as_mut().ok_or(Error::NotFormatted)?;
        volume.date_changes(dated(self.clock, path));
        volume.mkdir(&mut self.disk, &mut self.scratch, path)
    }

    /// Delete the file or empty folder `path`, in one transaction.
    pub fn remove(&mut self, path: &str) -> Result<(), Error> {
        if self.archive_path(path) || is_key(path) { return Err(Error::ReadOnly); }
        let (slot, id) = (self.slot_of(path), self.entry(path).and_then(|entry| entry.id()));
        let volume = self.volume.as_mut().ok_or(Error::NotFormatted)?;
        volume.remove(&mut self.disk, &mut self.scratch, path)?;
        self.unmark(slot);
        self.tabs.forget(id);
        self.trail.forget(id);
        Ok(())
    }

    /// Move or rename `from` to `to`, in one transaction.
    pub fn rename(&mut self, from: &str, to: &str) -> Result<(), Error> {
        if self.archive_path(from) || self.archive_path(to) || is_key(from) || is_key(to) { return Err(Error::ReadOnly); }
        let slots = [self.slot_of(from), self.slot_of(to)];
        // An empty folder there is replaced; to its own name nothing goes.
        let id = self.entry(to).and_then(|entry| entry.id()).filter(|_| slots[0] != slots[1]);
        let volume = self.volume.as_mut().ok_or(Error::NotFormatted)?;
        volume.rename(&mut self.disk, &mut self.scratch, from, to)?;
        slots.into_iter().for_each(|slot| self.unmark(slot));
        self.tabs.forget(id);
        self.trail.forget(id);
        Ok(())
    }

    /// Whether `path` names a file or folder on the volume.
    pub fn exists(&self, path: &str) -> bool {
        self.volume.as_ref().is_some_and(|volume| volume.find(path).is_some())
    }

    /// The volume's size in KiB.
    pub fn capacity_kib(&self) -> u64 {
        (self.disk.blocks() * BLOCK as u64) / 1024
    }

    /// KiB of the disk they are on, if they are.
    pub fn disk_kib(&self) -> Option<u64> {
        match &self.disk {
            Store::Ram(_) => None,
            Store::Disk(disk) | Store::System(disk, _) => Some(disk.blocks() * disk.block_size() as u64 / 1024),
        }
    }

    /// Its first partitions, as its table has them now.
    #[cfg(any(test, wolfos_desktop))]
    pub fn partitions(&mut self) -> [Option<(gpt::Part, u64)>; 2] {
        let mut parts = [None; 2];
        let Store::System(disk, _) = &mut self.disk else { return parts };
        let (disk, mut scratch) = (&mut Whole(*disk), [0; BLOCK]);
        let mut count = 0;
        if let Ok(header) = gpt::read_header(disk, &mut scratch, 1) {
            let read = gpt::each_entry(disk, &mut scratch, &header, |entry| {
                if let Some(part) = parts.get_mut(count).filter(|_| entry.usable) {
                    *part = Some((gpt::Part::of(&entry.kind), entry.extent.blocks() * BLOCK as u64 / 1024));
                    count += 1;
                }
                Ok::<_, ()>(())
            });
            // A table that does not match its checksum says nothing.
            if read.is_err() {
                return [None; 2];
            }
        }
        parts
    }

    /// KiB of the volume: all, and free.
    #[cfg(any(test, wolfos_desktop))]
    pub fn room_kib(&self) -> Option<(u64, u64)> {
        let (_, _, free) = self.summary()?;
        Some((self.capacity_kib(), free * BLOCK as u64 / 1024))
    }

    /// `name` joined to the folder shown.
    fn here(&self, name: &str) -> Option<Held> {
        let mut path = [0u8; PATH_BYTES];
        let folder = self.path(&mut path);
        join(folder, name)
    }

    /// Enter on a prompt: create, rename or search, in one transaction
    /// where WolfFS is changed.
    fn answer(&mut self, prompt: Prompt) -> Event {
        // A name has one spelling, however it was typed.
        if prompt.ask == Ask::Go {
            return self.go_there(prompt.as_str());
        }
        let mut spelled = [0; 3 * PATH_BYTES];
        let name = unicode_text::nfc(prompt.as_str(), &mut spelled).unwrap_or("");
        if prompt.ask == Ask::Search {
            self.search = (!name.is_empty()).then_some(prompt);
            self.selected = 0;
            self.note = Note::None;
            return Event::Changed;
        }
        if !wolffs::valid_name(name) {
            return self.refused(Error::BadName);
        }
        // What was found may be in a folder of its own.
        let path = match prompt.ask {
            Ask::Rename => self.selected_path().and_then(|from| join(from.as_str().rsplit_once('/').map_or("", |split| split.0), name)),
            _ => self.here(name),
        };
        let Some(path) = path else { return self.refused(Error::TooDeep) };
        if self.archive_path(path.as_str()) { return self.refused(Error::ReadOnly); }
        let done = match prompt.ask {
            Ask::NewFolder => self.make_folder(path.as_str()),
            Ask::NewFile => {
                if self.exists(path.as_str()) {
                    Err(Error::AlreadyExists)
                } else {
                    self.write_file(path.as_str(), b"")
                }
            }
            Ask::Rename => match self.selected_path() {
                Some(from) => self.rename(from.as_str(), path.as_str()),
                None => Err(Error::NotFound),
            },
            Ask::Search | Ask::Go => unreachable!(),
        };
        if let Err(error) = done {
            return self.refused(error);
        }
        // Select what was made or renamed.
        self.select(|e| e.name() == name);
        self.note = if prompt.ask == Ask::Rename { Note::Renamed } else { Note::Created };
        if prompt.ask == Ask::NewFile {
            self.edit = Some(path);
            return Event::Edit;
        }
        Event::Committed
    }

    /// Whether a prompt is open and takes text.
    pub fn asking(&self) -> bool {
        self.prompt.is_some()
    }

    /// Go `lines` on in the file shown or the list, back with less than none.
    /// Unlike the arrow keys it stops at a list's ends.
    pub fn scroll(&mut self, lines: i32) {
        if self.asking() {
            return;
        }
        if self.viewing.is_some() {
            for _ in 0..lines.unsigned_abs() {
                let _ = self.key(if lines < 0 { UP } else { DOWN }, true, b"");
            }
        } else if self.volume.is_some() {
            // A question to delete was about what was chosen until now.
            if self.confirm.take().is_some() {
                self.note = Note::None;
            }
            let last = self.rows_len().saturating_sub(1);
            self.selected = self.selected.saturating_add_signed(lines as isize).min(last);
            self.follow();
        }
    }

    /// Have the chosen entry in view, and the beginning of it where there is
    /// room for that.
    fn follow(&mut self) {
        self.first = self.first_row(self.grid.1, self.rows_len());
        self.peek_at();
    }

    /// The pointer pressed the window's row `row` (ADR-0491): chooses the
    /// entry there, and `twice` opens it, or on the path goes a folder up.
    pub fn press_row(&mut self, row: i32, twice: bool, pick: Pick) -> Event {
        let twice = twice && pick == Pick::One;
        self.carried = None;
        if self.asking() || self.working() || self.volume.is_none() {
            return Event::None;
        }
        let asks = match self.note {
            Note::ConfirmTrash | Note::ConfirmDelete | Note::ConfirmMarked => Some(DELETE),
            Note::ConfirmEmpty => Some(KEY_E),
            _ => None,
        };
        if let Some(usage) = asks.filter(|_| row + 1 == self.grid.1 as i32) {
            // The question itself answers it.
            let shift = core::mem::replace(&mut self.shift, self.confirm.is_some_and(|asked| asked.1));
            let event = self.key(usage, true, b"");
            self.shift = shift;
            return event;
        }
        if row == 0 && self.above() > 0 && self.col >= self.side() as i32 {
            return self.press_tab();
        }
        if let Some(event) = self.press_around(row) {
            return event;
        }
        if row == self.above() as i32 && twice {
            return self.key(BACKSPACE, true, b"");
        }
        if self.viewing.is_some() {
            return Event::None;
        }
        let Some(at) = self.at_row(row) else { return Event::None };
        if twice && at == self.selected {
            return self.key(ENTER, true, b"");
        }
        // A question was about what was chosen until now.
        (self.confirm, self.waits) = (None, None);
        self.first = self.first_row(self.grid.1, self.rows_len());
        let carries = self.pick(at, pick);
        self.selected = at;
        self.note = Note::None;
        self.carried = self.selected_path().filter(|_| carries).map(|path| (path, false));
        self.peek_at();
        Event::Changed
    }

    /// The folder in row `row` that what is carried can go to: of the path
    /// the one above this.
    fn target(&self, row: i32, carried: &Held) -> Option<Held> {
        if self.archive_dir != ArchiveDir::Primary {
            return None;
        }
        if self.col < self.side() as i32 {
            return self.place_target(row);
        }
        if row == 0 && self.above() > 0 {
            return self.tab_target();
        }
        if row == self.above() as i32 && self.dir != 0 {
            let mut path = [0; PATH_BYTES];
            return Some(Held::of(self.path(&mut path).rsplit_once('/').map_or("", |split| split.0)));
        }
        let entry = self.row(usize::from(self.row_at(self.at_row(row)?)?))?;
        let BrowserEntry::Primary(entry) = entry else { return None };
        let mut path = [0; PATH_BYTES];
        let path = self.volume.as_ref()?.path(&entry, &mut path)?;
        (entry.is_dir() && path != carried.as_str() && !self.is_marked(path)).then(|| Held::of(path))
    }

    /// The pointer moved to row `row` with what it pressed.
    pub fn drag_row(&mut self, row: i32) -> Event {
        let Some((path, left)) = self.carried else { return Event::None };
        if !left && self.at_row(row) == Some(self.selected) {
            return Event::None;
        }
        self.carried = Some((path, true));
        self.last = self.target(row, &path);
        self.note = if self.last.is_some() { Note::Above } else { Note::Carrying };
        Event::Changed
    }

    /// The button went up in row `row`: what was carried goes to the folder
    /// there, in one transaction.
    pub fn let_go(&mut self, row: i32) -> Event {
        let path = match self.carried.take() {
            Some((path, true)) => path,
            // Pressed and not moved: that one alone.
            Some(_) if self.marks.shown.any() => {
                self.marks.shown = Slots::NONE;
                return Event::Changed;
            }
            _ => return Event::None,
        };
        self.note = Note::None;
        let Some(folder) = self.target(row, &path) else { return Event::Changed };
        if self.in_trash() {
            return self.not_here();
        }
        if self.marks.shown.any() {
            return self.move_marked(folder);
        }
        let Some(to) = join(folder.as_str(), path.name()) else { return self.refused(Error::TooDeep) };
        // Dropped where it is.
        if to.as_str() == path.as_str() {
            return Event::Changed;
        }
        if self.exists(to.as_str()) {
            return self.refused(Error::AlreadyExists);
        }
        if let Err(error) = self.rename(path.as_str(), to.as_str()) {
            return self.refused(error);
        }
        if self.cut.is_some_and(|cut| cut.as_str() == path.as_str()) {
            self.cut = None;
        }
        self.selected = self.selected.min(self.rows_len().saturating_sub(1));
        self.follow();
        self.note = Note::Moved;
        Event::Committed
    }

    /// What was copied from the prompt since this was asked last, for the
    /// clipboard.
    pub fn take_copied(&mut self) -> Option<Line<PATH_BYTES>> {
        self.copied.take()
    }

    /// Keys while a prompt is open: text but '/' and the line editing every
    /// application has (ADR-0454); Enter answers, Escape cancels.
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
            (BACKSPACE, _) => {
                prompt.line.key(prompt.lead(), &[0x7f]);
            }
            (DELETE, _) => {
                prompt.line.key(prompt.lead(), b"\x1b[3~");
            }
            (_, [0x01]) => prompt.line.select_all(),
            (_, [0x03]) => self.copied = prompt.line.selected().map(Line::of).or(self.copied),
            (_, [0x18]) => {
                if let Some(selected) = prompt.line.selected() {
                    self.copied = Some(Line::of(selected));
                    prompt.line.remove();
                }
            }
            (_, [0x1b, ..]) => {
                prompt.line.key(prompt.lead(), typed);
            }
            _ => {
                // As much of it as a name has room for, in whole characters.
                let text = core::str::from_utf8(typed).unwrap_or("");
                let mut at = 0;
                while at < text.len() {
                    let end = unicode_text::next_cluster(text, at);
                    let path = prompt.ask == Ask::Go;
                    let chosen = prompt.line.selected().map_or(0, str::len);
                    if !path && prompt.as_str().len() - chosen + end - at > NAME_BYTES {
                        break;
                    }
                    if (path || &text[at..end] != "/") && prompt.line.key(prompt.lead(), &typed[at..end]) == Did::Full {
                        break;
                    }
                    at = end;
                }
            }
        }
        self.prompt = Some(prompt);
        Event::Changed
    }

    fn ask(&mut self, ask: Ask) -> Event {
        if ask != Ask::Search && self.archive_dir != ArchiveDir::Primary {
            return self.refused(Error::ReadOnly);
        }
        if ask != Ask::Search && self.in_trash() {
            return self.not_here();
        }
        let mut prompt = Prompt { ask, line: Line::EMPTY };
        if ask == Ask::Rename {
            let Some(entry) = self.selected_entry() else { return Event::None };
            if entry.read_only() { return self.refused(Error::ReadOnly); }
            prompt.line = Line::of(entry.name());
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
        let entry = self.selected_entry()?;
        match entry {
            BrowserEntry::Primary(entry) => {
                let volume = self.volume.as_ref()?;
                let mut path = [0u8; PATH_BYTES];
                Some(Held::of(volume.path(&entry, &mut path)?))
            }
            BrowserEntry::Archive { .. } => join(self.archive_dir.path(), entry.name()),
        }
    }

    /// Delete pressed: the first press on an entry asks, the second moves it
    /// to the trash. In the trash, or with Shift, that deletes it for good: a
    /// folder with something in it only in the trash (ADR-0489).
    fn delete(&mut self) -> Event {
        let Some(target) = self.selected_path() else { return Event::None };
        if self.archive_path(target.as_str()) { return self.refused(Error::ReadOnly); }
        let good = self.shift || self.in_trash();
        match self.confirm.take() {
            Some((asked, how)) if asked.as_str() == target.as_str() && how == good => {
                let (done, note) = match good {
                    true => (self.erase(target), Note::Deleted),
                    false => (self.trash(target.as_str()).map(|()| true), Note::Trashed),
                };
                match done {
                    Ok(true) => {
                        self.selected = self.selected.min(self.rows_len().saturating_sub(1));
                        if self.cut.is_some_and(|cut| cut.as_str() == target.as_str()) {
                            self.cut = None;
                        }
                        self.note = note;
                        Event::Committed
                    }
                    // It takes a while, and says when it is done.
                    Ok(false) => Event::Changed,
                    Err(error) => self.refused(error),
                }
            }
            _ => {
                self.confirm = Some((target, good));
                self.note = if good { Note::ConfirmDelete } else { Note::ConfirmTrash };
                Event::Changed
            }
        }
    }

    /// Put `name` of the trash back, and show where if this is the folder.
    fn restore(&mut self, name: &str) -> Event {
        if let Err(error) = self.put_back(name) {
            return self.refused(error);
        }
        self.selected = self.selected.min(self.rows_len().saturating_sub(1));
        if let Some(to) = self.last && self.here(to.name()).is_some_and(|here| here.as_str() == to.as_str()) {
            self.select(|entry| entry.name() == to.name());
        }
        self.note = Note::PutBack;
        Event::Committed
    }

    fn not_here(&mut self) -> Event {
        self.note = Note::InTrash;
        Event::Changed
    }

    /// V pressed: move the entry X cut into the folder shown, keeping its
    /// name, in one WolfFS transaction.
    fn paste(&mut self) -> Event {
        let Some(cut) = self.cut else { return Event::None };
        if self.in_trash() {
            return self.not_here();
        }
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
        if self.archive_path(to) { return self.refused(Error::ReadOnly); }
        if self.cut_archive != self.archive_path(cut.as_str()) {
            self.cut = None;
            self.cut_archive = false;
            self.copying = false;
            return self.refused(Error::NotFound);
        }
        if self.copying {
            // A copy is a read, CRC checked, and a write, a new transaction;
            // the source stays, and C can paste again elsewhere.
            if self.exists(to) {
                return self.refused(Error::AlreadyExists);
            }
            if self.entry(cut.as_str()).is_some_and(|e| e.is_dir()) {
                return match self.copy_folder(cut.as_str(), to) {
                    Ok(()) => Event::Changed,
                    Err(error) => self.refused(error),
                };
            }
            return match self.copy_file(cut.as_str(), to) {
                Ok(()) => {
                    self.note = Note::Pasted;
                    Event::Committed
                }
                Err(error) => self.refused(error),
            };
        }
        match self.rename(cut.as_str(), to) {
            Ok(()) => {
                self.cut = None;
                self.cut_archive = false;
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

    /// The rows of the shown directory, in order. Virtual mounts do not
    /// consume a primary directory slot or impersonate entries on disk. They
    /// are found anew only if they may be others.
    fn listing(&self) -> Ref<'_, Rows> {
        let now = Some(Shown {
            generation: self.volume.as_ref().map(|volume| volume.generation()),
            dir: self.dir,
            order: self.order,
            only: self.only(),
            archive: self.archive_mounted().then_some(self.archive_dir),
            search: self.search.as_ref().map(|search| Held::of(search.as_str())),
        });
        if self.rows.borrow().0 != now {
            let mut rows = self.rows.borrow_mut();
            rows.1.len = 0;
            self.find_rows(&mut rows.1);
            rows.0 = now;
        }
        Ref::map(self.rows.borrow(), |rows| &rows.1)
    }

    fn rows_len(&self) -> usize {
        self.listing().len
    }

    /// What the list has at `at`, as `row` takes it.
    fn row_at(&self, at: usize) -> Option<u16> {
        self.listing().as_slice().get(at).copied()
    }

    /// The rows may be others though the volume says it did not change.
    fn forget_rows(&mut self) {
        self.rows.get_mut().0 = None;
    }

    fn find_rows(&self, rows: &mut Rows) {
        let Some(volume) = &self.volume else { return };
        let wanted = self.search.as_ref().map(Prompt::as_str);
        let matches = |name: &str| wanted.is_none_or(|w| unicode_text::contains(name, w));
        let of_kind = |entry: &Entry| entry.is_dir() || self.only().is_none_or(|only| kind(entry.name()) == only);
        if self.archive_dir == ArchiveDir::Primary {
            // The trash is shown by T, and what it keeps for itself never.
            let trash = self.trash_id();
            let own = |entry: &Entry| match entry.parent() {
                0 => trash.is_some() && entry.id() == trash,
                parent => Some(parent) == trash && entry.name() == ".where",
            };
            // A search goes through the folders in this one too.
            let below = wanted.map(|_| Below::of(volume, self.dir, trash.filter(|_| self.dir == 0)));
            for slot in 0..MAX_ENTRIES {
                let Some(entry) = volume.at(slot) else { continue };
                let shown = below.as_ref().map_or(entry.parent() == self.dir, |below| below.holds(entry.parent()));
                if shown && !own(&entry) && of_kind(&entry) && matches(entry.name()) {
                    rows.push(slot);
                }
            }
            if self.dir == 0 && self.archive_mounted() && matches("system") {
                rows.push(MAX_ENTRIES);
            }
        } else if self.archive_mounted() {
            let Some(archive) = self.archive else { return };
            let (mut at, mut refused) = (0, false);
            let result = (archive.list)(self.archive_dir.path(), &mut |name, _, _| {
                if at >= ARCHIVE_ROWS || !wolffs::valid_name(name) {
                    refused = true;
                } else if matches(name) {
                    rows.push(MAX_ENTRIES + at);
                }
                at += 1;
            });
            if result.is_err() || refused {
                rows.len = 0;
                return;
            }
        }
        rows.sort(|row| self.row(row), self.order, self.dir);
    }

    /// What a row of `listing` stands for: a slot of the volume, or past
    /// those a place in the boot archive's folder.
    fn row(&self, row: usize) -> Option<BrowserEntry> {
        let Some(wanted) = row.checked_sub(MAX_ENTRIES) else {
            return self.volume.as_ref()?.at(row).map(BrowserEntry::Primary);
        };
        if self.archive_dir == ArchiveDir::Primary {
            return BrowserEntry::archive("system", true, 0);
        }
        let (mut at, mut found) = (0, None);
        (self.archive?.list)(self.archive_dir.path(), &mut |name, folder, size| {
            if at == wanted {
                found = BrowserEntry::archive(name, folder, size);
            }
            at += 1;
        }).ok()?;
        found
    }

    /// Select the first row `is` holds for, or the first of all.
    fn select(&mut self, is: impl Fn(&BrowserEntry) -> bool) {
        let at = self.listing().as_slice().iter()
            .position(|&row| self.row(usize::from(row)).is_some_and(|e| is(&e)));
        self.selected = at.unwrap_or(0);
    }

    fn selected_entry(&self) -> Option<BrowserEntry> {
        self.row(usize::from(self.row_at(self.selected)?))
    }

    /// The shown directory or file; a boot directory has no WolfFS ID.
    pub fn path<'o>(&self, out: &'o mut [u8; PATH_BYTES]) -> &'o str {
        if self.viewing.is_some() {
            if let Some(path) = self.selected_path() {
                out[..path.len].copy_from_slice(&path.bytes[..path.len]);
                return core::str::from_utf8(&out[..path.len]).unwrap_or("");
            }
        }
        if self.archive_dir != ArchiveDir::Primary { return self.archive_dir.path(); }
        let Some(volume) = &self.volume else { return "" };
        match volume.entries().find(|e| e.id() == Some(self.dir)) {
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
        let event = self.keyed(usage, down, typed);
        if event != Event::None {
            self.keep_shown();
            self.follow();
            self.visit();
        }
        event
    }

    fn keyed(&mut self, usage: u16, down: bool, typed: &[u8]) -> Event {
        if !down || self.volume.is_none() {
            return Event::None;
        }
        if let Some(prompt) = self.prompt {
            return self.prompt_input(prompt, usage, typed);
        }
        if self.working() {
            if usage != ESCAPE {
                return Event::None;
            }
            self.stop_work();
            return Event::Changed;
        }
        // Another key is instead of the one that waits.
        let gave_up = usage < FIRST_MODIFIER && self.waits.take().is_some();
        if gave_up {
            self.note = Note::None;
        }
        if let Some(about) = self.reads(usage) && !self.ready(BY_FILES, about.as_str(), usage == KEY_V) {
            self.waits = Some((usage, about));
            self.note = Note::Reading;
            return Event::Changed;
        }
        match self.press(usage) {
            Event::None if gave_up => Event::Changed,
            event => event,
        }
    }

    /// The file `usage` would read.
    fn reads(&self, usage: u16) -> Option<Held> {
        match usage {
            KEY_V if self.viewing.is_none() && self.copying => self.cut,
            ENTER | KEYPAD_ENTER if self.viewing.is_none() => {
                self.selected_entry().filter(|entry| !entry.is_dir() && shown_by(entry.name()).is_none())?;
                self.selected_path()
            }
            // Where things came from.
            DELETE if self.confirm.is_some_and(|asked| !asked.1) && !self.shift => Some(Held::of(ORIGINS)),
            KEY_R if self.at_trash() => Some(Held::of(ORIGINS)),
            KEY_Z if self.undo.is_some() => Some(Held::of(ORIGINS)),
            KEY_E if self.in_trash() => None,
            KEY_E => self.selected_entry().filter(|entry| !entry.is_dir()).and_then(|_| self.selected_path()),
            _ => None,
        }
    }

    /// What came of the key that waited for the disk, once it need not.
    pub fn go_on(&mut self) -> Option<Event> {
        if self.working() {
            return if self.work.is_some() { self.step_work() } else { self.step_batch() };
        }
        let (usage, about) = self.waits?;
        if !self.ready(BY_FILES, about.as_str(), usage == KEY_V) {
            // A copy goes on: how far, when that is another number.
            let done = self.copied()?;
            return (core::mem::replace(&mut self.shown_copied, done) != done).then_some(Event::Changed);
        }
        (self.waits, self.note) = (None, Note::None);
        // The folder may have changed under it.
        Some(if self.reads(usage).is_some_and(|now| now.as_str() == about.as_str()) { self.press(usage) } else { Event::Changed })
    }

    /// How much of the large file that V copies is done, in percent.
    fn copied(&self) -> Option<u8> {
        #[cfg(any(test, wolfos_desktop))]
        {
            let copy = self.copy.as_ref().filter(|copy| copy.who == BY_FILES && self.waits.is_some_and(|(_, about)| about.as_str() == copy.from.as_str()))?;
            self.volume.as_ref()?.copied(copy.source)
        }
        #[cfg(not(any(test, wolfos_desktop)))]
        None
    }

    /// Where Home, End and the Page keys go in a list of `count`.
    fn paged(&self, usage: u16, count: usize) -> usize {
        let (per, high) = self.per();
        let page = (self.grid.1.saturating_sub(4 + self.above()) / high).max(1) * per;
        match usage {
            HOME => 0,
            END => count - 1,
            PAGE_UP => self.selected.saturating_sub(page),
            _ => (self.selected + page).min(count - 1),
        }
    }

    fn press(&mut self, usage: u16) -> Event {
        let count = self.rows_len();
        // Any other key than a second Delete, or E, takes back the question.
        if usage != DELETE && usage != KEY_E && usage < FIRST_MODIFIER && self.confirm.take().is_some() {
            self.note = Note::None;
        }
        if let Some(event) = self.look_key(usage) {
            return event;
        }
        if self.ctrl && let Some(event) = self.tabs_key(usage) {
            return event;
        }
        if self.viewing.is_none() && let Some(event) = self.marks_key(usage, count) {
            return event;
        }
        match usage {
            DELETE if self.viewing.is_none() => self.delete(),
            KEY_X if self.viewing.is_none() => match self.selected_path() {
                Some(path) => {
                    if self.archive_path(path.as_str()) { return self.refused(Error::ReadOnly); }
                    self.cut = Some(path);
                    self.cut_archive = false;
                    self.copying = false;
                    self.note = Note::Cut;
                    Event::Changed
                }
                None => Event::None,
            },
            KEY_V if self.viewing.is_none() => self.paste(),
            KEY_C if self.viewing.is_none() => match self.selected_entry() {
                Some(entry) if !entry.is_dir() || !entry.read_only() => {
                    self.cut = self.selected_path();
                    self.cut_archive = entry.read_only();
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
            KEY_T if self.viewing.is_none() => match self.trash_id() {
                Some(id) => {
                    let back = self.in_trash();
                    let undo = self.undo;
                    self.home();
                    self.undo = undo;
                    self.dir = if back { 0 } else { id };
                    Event::Changed
                }
                None => {
                    self.note = Note::Emptied;
                    Event::Changed
                }
            },
            KEY_R if self.viewing.is_none() && self.at_trash() => match self.selected_path() {
                Some(path) => self.restore(path.name()),
                None => Event::None,
            },
            KEY_Z if self.viewing.is_none() => match self.undo {
                Some(path) => self.restore(path.name()),
                None => Event::None,
            },
            KEY_E if self.viewing.is_none() && self.at_trash() => match self.confirm.take() {
                Some((asked, _)) if asked.as_str() == TRASH => match self.empty_trash() {
                    Ok(()) => Event::Changed,
                    Err(error) => self.refused(error),
                },
                _ => {
                    self.confirm = Some((Held::of(TRASH), true));
                    self.note = Note::ConfirmEmpty;
                    Event::Changed
                }
            },
            KEY_E if self.in_trash() => {
                self.confirm = None;
                self.not_here()
            }
            KEY_S if self.viewing.is_none() => {
                self.order = if self.order == Order::Name { Order::Size } else { Order::Name };
                self.selected = 0;
                Event::Changed
            }
            KEY_I if self.viewing.is_none() && self.selected_entry().is_some() => {
                self.note = Note::Properties;
                Event::Changed
            }
            KEY_E => match self.selected_entry() {
                Some(entry) if !entry.is_dir() => {
                    if entry.read_only() { return self.refused(Error::ReadOnly); }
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
            HOME | END | PAGE_UP | PAGE_DOWN if self.viewing.is_none() && count > 0 => {
                self.selected = self.paged(usage, count);
                Event::Changed
            }
            UP | DOWN | HOME | END | PAGE_UP | PAGE_DOWN if self.viewing.is_some() => {
                let (cols, rows) = self.grid;
                let room = rows.saturating_sub(3 + self.above()).max(1);
                let last = self.viewed().map_or(0, |text| rows_of(text, cols.saturating_sub(1)).count()).saturating_sub(room);
                let top = match usage {
                    UP => self.top.saturating_sub(1),
                    DOWN => self.top + 1,
                    HOME => 0,
                    END => last,
                    PAGE_UP => self.top.saturating_sub(room - 1),
                    _ => self.top + room - 1,
                }.min(last);
                if core::mem::replace(&mut self.top, top) == top { Event::None } else { Event::Changed }
            }
            ENTER | KEYPAD_ENTER if self.viewing.is_none() => match self.selected_entry() {
                // An application for macOS is a folder: it is started. Shift opens it.
                Some(entry) if entry.is_dir() && !self.shift && self.selected_path().and_then(|path| self.program_for(path.as_str())).is_some() => self.open(entry),
                Some(entry) if entry.is_dir() => {
                    if entry.read_only() {
                        self.archive_dir = match (self.archive_dir, entry.name()) {
                            (ArchiveDir::Primary, "system") => ArchiveDir::System,
                            (ArchiveDir::System, "apps") => ArchiveDir::Apps,
                            _ => return self.refused(Error::NotFound),
                        };
                    } else {
                        self.dir = entry.primary_id().unwrap_or(0);
                    }
                    self.search = None;
                    self.selected = 0;
                    Event::Changed
                }
                Some(entry) => self.open(entry),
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
            BACKSPACE if self.archive_dir != ArchiveDir::Primary => {
                let (parent, from) = match self.archive_dir {
                    ArchiveDir::Apps => (ArchiveDir::System, "apps"),
                    ArchiveDir::System => (ArchiveDir::Primary, "system"),
                    ArchiveDir::Primary => unreachable!(),
                };
                self.archive_dir = parent;
                self.select(|e| e.name() == from);
                Event::Changed
            }
            BACKSPACE if self.dir != 0 => {
                let volume = self.volume.as_ref().unwrap();
                let here = volume.entries().find(|e| e.id() == Some(self.dir));
                let parent = here.map_or(0, |e| e.parent());
                // Select the folder we came out of.
                let from = self.dir;
                self.dir = parent;
                self.select(|e| e.primary_id() == Some(from));
                Event::Changed
            }
            _ => Event::None,
        }
    }

    /// Which of `habits::OPENS` the chosen entry is, if it is a file of one of
    /// those kinds; `name` is given its name.
    pub fn chosen_file(&self, name: &mut dyn FnMut(&str)) -> Option<usize> {
        let entry = self.selected_entry().filter(|entry| matches!(entry, BrowserEntry::Primary(_)) && !entry.is_dir())?;
        let kind = OPENS.iter().position(|(own, _)| *own == kind(entry.name()))?;
        name(entry.name());
        Some(kind)
    }

    /// Open the chosen file with `opener`.
    pub fn open_with(&mut self, opener: Opener) -> Event {
        let Some(entry) = self.selected_entry().filter(|entry| !entry.is_dir()) else { return Event::None };
        match opener.built_in() {
            Some(habits::EDITOR) => {
                self.edit = self.selected_path();
                self.viewing = None;
                Event::Edit
            }
            Some(habits::FILES) => self.read_entry(entry),
            Some(program) => Event::Show(program),
            None if opener.file => Event::With(opener),
            None => Event::None,
        }
    }

    /// Read a file through WolfFS, its CRC checked, into the viewer. A
    /// file larger than the viewer is refused (`BufferTooSmall`), never cut.
    fn open(&mut self, entry: BrowserEntry) -> Event {
        let Some(path) = self.selected_path() else { return self.refused(Error::NotFound); };
        if let (BrowserEntry::Primary(_), Some(opener)) = (&entry, self.habits.opener(entry.name()).filter(|_| !entry.is_dir())) {
            return self.open_with(opener);
        }
        if let (BrowserEntry::Primary(_), Some(program)) = (&entry, self.program_for(path.as_str())) {
            return Event::Show(program);
        }
        self.read_entry(entry)
    }

    fn read_entry(&mut self, entry: BrowserEntry) -> Event {
        let Some(path) = self.selected_path() else { return self.refused(Error::NotFound); };
        let result = match entry {
            BrowserEntry::Archive { .. } => {
                self.archive.filter(|_| self.archive_mounted()).ok_or(Error::NotFound)
                    .and_then(|archive| (archive.read)(path.as_str()))
                    .and_then(|bytes| {
                        self.view.get_mut(..bytes.len()).ok_or(Error::BufferTooSmall)?.copy_from_slice(bytes);
                        Ok(bytes.len())
                    })
            }
            BrowserEntry::Primary(_) => self.volume.as_ref().ok_or(Error::NotFormatted)
                .and_then(|volume| volume.read(&mut self.disk, &mut self.scratch, path.as_str(), &mut self.view)),
        };
        match result {
            Ok(len) => { self.viewing = Some(len); self.top = 0; self.note = Note::None; Event::Opened(len) }
            Err(error) => self.refused(error),
        }
    }

    /// The sign of the entry in row `n` of the text (ADR-0620).
    pub fn sign(&self, n: usize) -> Row {
        let above = self.above();
        if n == above && self.side() == 0 {
            return Row { sign: Some(if self.in_trash() { Icon::Archive } else { Icon::Files }), bright: true, ..Row::default() };
        }
        let Some(n) = n.checked_sub(2 + above).filter(|&n| n < self.grid.1.saturating_sub(3 + above)) else { return Row::default() };
        if self.viewing.is_some() || self.tiled() || self.summary().is_none() {
            return Row::default();
        }
        let rows = self.listing();
        let entry = rows.as_slice().get(self.first_row(self.grid.1, rows.len) + n).and_then(|&row| self.row(usize::from(row)));
        let Some(entry) = entry else { return Row::default() };
        let folder = entry.is_dir();
        Row { sign: Some(sign_of(if folder { "folder" } else { kind(entry.name()) })), bright: folder, ..Row::default() }
    }

    /// The window's text: a heading with the path and the volume's state,
    /// then the listing with the selection in inverse video, or the file
    /// shown. `cols` x `rows` is the window's grid. Returns the bytes
    /// written, or `None` if `out` is too small.
    pub fn text_to(&self, cols: usize, rows: usize, sink: &mut dyn FnMut(&[u8]) -> Option<()>) -> Option<()> {
        let mut w = Writer { sink, own: self.words, left: self.side() };
        w.put(b"\x1b[?25l\x1b[H\x1b[2J")?;
        let cols = cols - self.side() - self.split().min(1) * (self.grid.0 - self.split());
        if self.side() > 0 {
            self.around_text(&mut w)?;
            w.place(1, 1 + self.side())?;
        }
        if self.above() > 0 {
            self.tabs_text(&mut w, cols)?;
        }
        let (path_cols, path_at) = self.path_room();
        let path_cols = if path_at == 0 { cols } else { path_cols };
        if path_at > 0 {
            w.place(1 + self.above(), 1 + path_at)?;
        }
        w.put(b"\x1b[1m /")?;
        let mut path = [0u8; PATH_BYTES];
        let mut shown = self.path(&mut path);
        if self.in_trash() {
            w.say(b"Trash")?;
            shown = shown.strip_prefix(TRASH).unwrap_or(shown);
        }
        let cols_left = path_cols.saturating_sub(if self.in_trash() { words::width(b"Trash", self.words) } else { 0 });
        // Of a long one its end, which tells folders apart.
        let mut from = 0;
        while unicode_text::text_width(&shown[from..]) + 3 + usize::from(from > 0) > cols_left && from < shown.len() {
            from = unicode_text::next_cluster(shown, from);
        }
        if from > 0 {
            w.put("…".as_bytes())?;
        }
        w.fit(shown[from..].as_bytes(), cols_left.saturating_sub(3))?;
        w.put(b"\x1b[m")?;
        let Some((generation, files, free)) = self.summary() else {
            w.line()?;
            w.say(b" no volume: ")?;
            w.say(error_name(self.error.unwrap_or(Error::NotFormatted)))?;
            return Some(());
        };
        if self.archive_dir != ArchiveDir::Primary {
            w.line()?;
            w.say(b" Boot archive (read-only)")?;
        } else {
            if let Some(only) = self.only() {
                // Whoever misses a file sees why.
                w.line()?;
                w.say(b" Shown: folders and")?;
                w.put(b" ")?;
                w.say(only.as_bytes())?;
                return self.list_text(&mut w, cols, rows);
            }
            // In MiB where the numbers would be long, and without the count of
            // transactions where the row has no room for it.
            let (mut unit, mut name) = (1024, &b" KiB free, "[..]);
            if self.capacity_kib() >= 100_000 {
                (unit, name) = (1 << 20, b" MiB free, ");
            }
            let progress = self.progress();
            let place: &[u8] = match self.on_disk() {
                false => b"RAM",
                true if progress.failed => b"Disk FAILED",
                true if progress.waits() => b"Disk, saving",
                true => b"Disk",
            };
            let (free, all) = (free * BLOCK as u64 / unit, self.capacity_kib() * 1024 / unit);
            let digits = |n: u64| n.checked_ilog10().unwrap_or(0) as usize + 1;
            let wide = |text: &[u8]| words::width(text, self.words);
            let counted = wide(b" gen ") + digits(generation);
            let long = counted + digits(files as u64) + digits(free) + digits(all) + wide(place) + wide(name) + wide(b" files, ") + wide(b" of ") + b" WolfFS, ".len();
            w.line()?;
            w.put(b" ")?;
            if long - counted <= cols {
                w.say(b"WolfFS")?;
                if long <= cols {
                    w.say(b" gen ")?;
                    w.number(generation)?;
                }
                w.put(b", ")?;
                w.number(files as u64)?;
                w.say(b" files, ")?;
                w.number(free)?;
                w.say(b" of ")?;
                w.number(all)?;
                w.say(name)?;
                w.say(place)?;
            } else {
                // A narrow window: how many, and what is left, as it fits.
                let name = name.strip_suffix(b", ").unwrap_or(name);
                if (progress.failed || progress.waits()) && wide(place) + digits(free) + wide(name) + b"  ".len() <= cols {
                    // That matters more than how many.
                    w.say(place)?;
                    w.put(b", ")?;
                } else if digits(files as u64) + digits(free) + wide(name) + 1 + wide(b" files, ") <= cols {
                    w.number(files as u64)?;
                    w.say(b" files, ")?;
                }
                w.number(free)?;
                w.say(name)?;
            }
        }
        self.list_text(&mut w, cols, rows)
    }

    /// The file shown or the listing, with what is said below it.
    fn list_text(&self, w: &mut Writer<'_>, cols: usize, rows: usize) -> Option<()> {
        // The last row is kept for the note.
        let room = rows.saturating_sub(3 + self.above());
        if let Some(text) = self.viewed() {
            // The file's lines, a long one going on in the next row.
            let wide = cols.saturating_sub(1);
            for line in rows_of(text, wide).skip(self.top).take(room) {
                w.line()?;
                w.put(b" ")?;
                w.fit(line, wide)?;
            }
            let all = rows_of(text, wide).count();
            if all > room {
                w.at(rows)?;
                w.put(b"\x1b[7m ")?;
                w.number(self.top as u64 + 1)?;
                w.put(b"-")?;
                w.number((self.top + room).min(all) as u64)?;
                w.say(b" of ")?;
                w.number(all as u64)?;
                w.put(b" \x1b[m")?;
            }
            return Some(());
        }
        let rows_shown = self.listing();
        if rows_shown.len == 0 {
            w.line()?;
            w.say(b" (empty)")?;
        }
        if self.tiled() {
            self.tiles_text(w)?;
            self.like_text(w)?;
            return self.note_text(w, rows, cols);
        }
        // The selection stays in view.
        let first = self.first_row(rows, rows_shown.len);
        for (index, &row) in rows_shown.as_slice().iter().enumerate().skip(first).take(room) {
            let Some(entry) = self.row(usize::from(row)) else { continue };
            w.line()?;
            let selected = index == self.selected;
            w.put(match (selected, self.marks.shown.has(row.into())) {
                (true, false) => b"\x1b[7m > ",
                (true, true) => b"\x1b[7m >*",
                (false, true) => b"  *",
                (false, false) => b"   ",
            })?;
            // The name, what it is where there is room for that, its size.
            let (dir, kind) = (entry.is_dir(), if entry.is_dir() { "folder" } else { kind(entry.name()) });
            let kinds = if cols >= WITH_KINDS { KIND + 2 } else { 0 };
            let width = cols.saturating_sub(3 + SIZE + kinds + 1);
            // What a search found is told from the folder it began in.
            let mut path = [0u8; PATH_BYTES];
            let found = match (&self.search, &entry, &self.volume) {
                (Some(_), BrowserEntry::Primary(entry), Some(volume)) => volume.path(entry, &mut path),
                _ => None,
            };
            let mut start = [0u8; PATH_BYTES];
            let start = self.path(&mut start);
            let found = found.and_then(|path| if start.is_empty() { Some(path) } else { path.strip_prefix(start)?.strip_prefix('/') });
            let used = w.shorten(found.unwrap_or(entry.name()), width - usize::from(dir))?;
            w.put(if dir { b"/" } else { b"" })?;
            w.spaces(width + 1 - used - usize::from(dir))?;
            if kinds > 0 {
                let used = w.say_in(kind.as_bytes(), kinds - 1)?;
                w.spaces(kinds - used)?;
            }
            match entry.size() {
                _ if dir && kinds > 0 => w.spaces(SIZE)?,
                _ if dir => {
                    let used = words::width(b"folder", self.words).min(SIZE);
                    w.spaces(SIZE - used)?;
                    w.say_in(b"folder", SIZE)?;
                },
                size => {
                    let (size, unit) = if size < 10_000_000 { (size, &b" B"[..]) } else { (size.div_ceil(1 << 20), &b" MiB"[..]) };
                    w.number_right(size, SIZE - unit.len())?;
                    w.put(unit)?;
                }
            }
            if selected {
                w.put(b"\x1b[m")?;
            }
        }
        self.like_text(w)?;
        self.note_text(w, rows, cols)
    }

    /// The note, alone on the last row.
    fn note_text(&self, w: &mut Writer<'_>, rows: usize, cols: usize) -> Option<()> {
        if let Some(prompt) = &self.prompt {
            // A path is written where the path stands.
            let (row, room, at) = match (prompt.ask, self.path_room()) {
                (Ask::Go, (_, 0)) => (1 + self.above(), cols, 0),
                (Ask::Go, (room, at)) => (1 + self.above(), room, at),
                _ => (rows, cols, self.side()),
            };
            if at > self.side() {
                w.place(row, 1 + at)?;
                w.put(b"\x1b[7m")?;
            } else {
                w.clear(row)?;
            }
            let (rows, cols) = (row, room);
            let lead = prompt.lead();
            w.say(lead.as_bytes())?;
            let lead = words::width(lead.as_bytes(), self.words);
            let room = cols.saturating_sub(lead + 1);
            let (text, cursor) = (prompt.as_str(), prompt.line.cursor());
            // The part of a long one that ends with the cursor.
            let mut from = 0;
            while unicode_text::text_width(&text[from..cursor]) > room {
                from = unicode_text::next_cluster(text, from);
            }
            let to = from + unicode_text::fit(&text[from..], room).0;
            // What is selected shows as the window's text does.
            let (start, end) = prompt.line.selection().unwrap_or((to, to));
            let (start, end) = (start.clamp(from, to), end.clamp(from, to));
            w.put(text[from..start].as_bytes())?;
            if start < end {
                w.put(b"\x1b[m")?;
                w.put(text[start..end].as_bytes())?;
                w.put(b"\x1b[7m")?;
            }
            w.put(text[end..to].as_bytes())?;
            w.put(b"\x1b[m\x1b[")?;
            w.number(rows as u64)?;
            w.put(b";")?;
            w.number((at + lead + unicode_text::text_width(&text[from..cursor]) + 1) as u64)?;
            return w.put(b"H\x1b[?25h");
        }
        if self.note == Note::Properties {
            let entry = self.selected_entry()?;
            w.clear(rows)?;
            w.put(b" ")?;
            w.fit(entry.name().as_bytes(), cols / 3)?;
            if entry.read_only() {
                if entry.is_dir() { w.say(b": mount folder, read-only")?; }
                else { w.put(b": ")?; w.number(entry.size())?; w.say(b" B, read-only archive")?; }
            } else if let BrowserEntry::Primary(entry) = entry {
                if entry.is_dir() { w.say(b": folder")?; }
                else {
                    w.put(b": ")?;
                    w.number(entry.size)?;
                    w.put(b" B, ")?;
                    w.number(entry.count)?;
                    w.say(b" blocks, CRC 0x")?;
                    w.hex(entry.crc)?;
                }
            }
            return w.put(b"\x1b[m");
        }
        if self.in_batch() || self.marks.shown.any() || matches!(self.note, Note::Taken | Note::Told | Note::ConfirmMarked) {
            // Said only once it is known that there is something to say.
            let mut some = false;
            let went = self.marks_text(&mut Writer { own: self.words, left: self.side(), sink: &mut |bytes| {
                if !some {
                    some = true;
                    w.clear(rows)?;
                }
                w.put(bytes)
            } }, cols);
            if let Some(went) = went {
                went?;
                return w.put(b"\x1b[m");
            }
        }
        if let Some((does, what, done)) = self.work_text() {
            w.clear(rows)?;
            w.say(does)?;
            w.fit(what.name().as_bytes(), cols.saturating_sub(words::width(does, self.words) + words::width(b" done. Escape stops.", self.words) + 8))?;
            w.put(b": ")?;
            w.number(done.into())?;
            w.say(b" done. Escape stops.")?;
            return w.put(b"\x1b[m");
        }
        if self.note == Note::Reading && let (Some(done), Some((_, about))) = (self.copied(), self.waits) {
            let (before, after) = (&b" Copying "[..], &b"%. Escape stops."[..]);
            w.clear(rows)?;
            w.say(before)?;
            w.fit(about.name().as_bytes(), cols.saturating_sub(words::width(before, self.words) + words::width(after, self.words) + 6))?;
            w.put(b": ")?;
            w.number(done.into())?;
            w.say(after)?;
            return w.put(b"\x1b[m");
        }
        // Done as WolfFS sees it; the disk may be behind (ADR-0482).
        let progress = self.progress();
        let kept: &[u8] = match (progress.failed, progress.waits()) {
            (true, _) => b" But the disk failed: it may be lost.",
            (_, true) => b" The disk is still writing it.",
            _ => b"",
        };
        let (lead, held, tail): (&[u8], Option<Held>, &[u8]) = match self.note {
            Note::None => match &self.search {
                // The search stays on the last row while it filters.
                Some(search) => {
                    w.clear(rows)?;
                    w.say(b" Search: ")?;
                    w.fit(search.as_str().as_bytes(), cols.saturating_sub(30))?;
                    w.say(b" (Escape clears)")?;
                    return w.put(b"\x1b[m");
                }
                None if self.at_trash() => (b" R puts back, Delete deletes, E empties.", None, b""),
                None => return Some(()),
            },
            Note::Working | Note::ConfirmMarked | Note::Taken | Note::Told => return Some(()),
            Note::Carrying => (b" Moving ", self.carried.map(|carried| carried.0), b": drop it on a folder."),
            Note::Above => (b" Let go to move it into /", self.last, b"."),
            Note::Properties => return Some(()),
            Note::Copied => (b" Copied ", self.cut, b": open a folder, press V."),
            Note::Pasted => (b" Copied.", None, kept),
            Note::Reading => (b" Reading ", self.waits.map(|waits| waits.1), b" from the disk..."),
            Note::Created => (b" Created.", None, kept),
            Note::Renamed => (b" Renamed.", None, kept),
            Note::Refused(Error::BadName) => (b" Not done: the name is empty, too long or has '/' in it.", None, b""),
            Note::Refused(Error::IsADirectory) => (b" Not done: a folder of the archive can't be copied.", None, b""),
            Note::Refused(Error::BufferTooSmall) => (b" Not done: file exceeds the operation buffer.", None, b""),
            Note::Refused(Error::ReadOnly) => (b" Not done: the mount is read-only.", None, b""),
            Note::ConfirmTrash => (b" Delete ", self.confirm.map(|asked| asked.0), b"? Press Delete again."),
            Note::Trashed => (b" In the trash (T). Z puts it back.", None, kept),
            Note::PutBack => (b" Back in /", self.last, kept),
            Note::ConfirmDelete => (b" Delete for good: ", self.confirm.map(|asked| asked.0), b"? Press Delete again."),
            Note::ConfirmEmpty => (b" Delete all of it for good? Press E again.", None, b""),
            Note::Emptied => (b" The trash is empty.", None, kept),
            Note::Stopped => (b" Stopped.", None, kept),
            Note::InTrash => (b" Not in the trash: put it back first (R).", None, b""),
            Note::Refused(Error::Busy) => (b" Not done: something else is under way.", None, b""),
            Note::Deleted => (b" Deleted.", None, kept),
            Note::Cut => (b" Cut ", self.cut, b": open a folder, press V."),
            Note::Moved => (b" Moved.", None, kept),
            Note::Refused(Error::NotEmpty) => (b" Not done: the folder is not empty.", None, b""),
            Note::Refused(Error::IntoItself) => (b" Not done: a folder can't move into itself.", None, b""),
            Note::Refused(Error::AlreadyExists) => (b" Not done: that name is taken there.", None, b""),
            Note::Refused(error) => (b" Not done: ", None, error_name(error)),
        };
        w.clear(rows)?;
        let mut left = cols;
        // Where it is again, not only what.
        let whole = matches!(self.note, Note::PutBack | Note::Above);
        left -= w.say_in(lead, left)?;
        if let Some(held) = &held {
            left -= w.fit(if whole { held.as_str() } else { held.name() }.as_bytes(), left)?;
        }
        w.say_in(tail, left)?;
        w.put(b"\x1b[m")
    }
}

/// Cells of the size column, and from how many of the window on there is one
/// for the kind too.
pub const SIZE: usize = 9;
const WITH_KINDS: usize = 44;

/// The rows `text` takes in a window `cols` cells wide. What is no text goes
/// on in no next one.
fn rows_of(text: &[u8], cols: usize) -> impl Iterator<Item = &[u8]> {
    text.split(|&b| b == b'\n').flat_map(move |line| {
        let mut rest = Some(line);
        core::iter::from_fn(move || {
            let line = rest?;
            let to = core::str::from_utf8(line).map_or(line.len(), |line| unicode_text::fit(line, cols.max(2)).0.max(1));
            let (row, more) = line.split_at(to.min(line.len()));
            rest = (!more.is_empty()).then_some(more);
            Some(row)
        })
    })
}

fn join(folder: &str, name: &str) -> Option<Held> {
    let mut out = [0u8; PATH_BYTES];
    let mut n = 0;
    for part in [folder, if folder.is_empty() { "" } else { "/" }, name] {
        out.get_mut(n..n + part.len())?.copy_from_slice(part.as_bytes());
        n += part.len();
    }
    Some(Held::of(core::str::from_utf8(&out[..n]).ok()?))
}

/// What decides which rows a folder has.
#[derive(PartialEq)]
struct Shown {
    generation: Option<u64>,
    dir: u16,
    order: Order,
    only: Option<&'static str>,
    archive: Option<ArchiveDir>,
    search: Option<Held>,
}

/// The rows of a listing: numbers, not entries.
struct Rows {
    row: [u16; MAX_ENTRIES + ARCHIVE_ROWS],
    len: usize,
}

impl Rows {
    const fn new() -> Self {
        Self { row: [0; MAX_ENTRIES + ARCHIVE_ROWS], len: 0 }
    }

    fn push(&mut self, row: usize) {
        self.row[self.len] = row as u16;
        self.len += 1;
    }

    fn as_slice(&self) -> &[u16] {
        &self.row[..self.len]
    }

    /// Folders first, then files, by name where `order` leaves it open. What a
    /// search found below the folder `here` comes after what is in it.
    fn sort(&mut self, entry: impl Fn(usize) -> Option<BrowserEntry>, order: Order, here: u16) {
        let below = |entry: &BrowserEntry| matches!(entry, BrowserEntry::Primary(entry) if entry.parent() != here);
        self.row[..self.len].sort_unstable_by(|at, other| {
            let (Some(a), Some(b)) = (entry(usize::from(*at)), entry(usize::from(*other))) else { return at.cmp(other) };
            let date = |entry: &BrowserEntry| if let BrowserEntry::Primary(entry) = entry { entry.date() } else { None };
            let first = match order {
                Order::Name => core::cmp::Ordering::Equal,
                Order::Size => b.size().cmp(&a.size()),
                Order::Kind => kind(a.name()).cmp(kind(b.name())),
                Order::Date => date(&b).cmp(&date(&a)),
            };
            below(&a).cmp(&below(&b)).then(b.is_dir().cmp(&a.is_dir())).then(first).then_with(|| a.name().cmp(b.name())).then(at.cmp(other))
        });
    }
}

/// A short name for a WolfFS error, for the window and the serial log.
pub const fn error_name(error: Error) -> &'static [u8] {
    match error {
        Error::Io => b"io",
        Error::Geometry => b"geometry",
        Error::NotFormatted => b"not_formatted",
        Error::Ejected => b"ejected",
        #[cfg(any(test, wolfos_desktop))]
        Error::Locked => b"locked",
        Error::Busy => b"busy",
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
        Error::ReadOnly => b"read_only",
        Error::DirectoryFull => b"directory_full",
        _ => b"error",
    }
}

struct Writer<'o> {
    sink: &'o mut dyn FnMut(&[u8]) -> Option<()>,
    /// The language of what isn't a name.
    own: Language,
    /// Columns before the first it writes in.
    left: usize,
}

impl Writer<'_> {
    fn put(&mut self, bytes: &[u8]) -> Option<()> {
        (self.sink)(bytes)
    }

    /// Go to a place of the window, both counted from 1.
    fn place(&mut self, row: usize, col: usize) -> Option<()> {
        self.put(b"\x1b[")?;
        self.number(row as u64)?;
        self.put(b";")?;
        self.number(col as u64)?;
        self.put(b"H")
    }

    /// To where row `row` begins.
    fn at(&mut self, row: usize) -> Option<()> {
        self.place(row, 1 + self.left)
    }

    /// The same, with nothing in the row but what comes, which stands out.
    fn clear(&mut self, row: usize) -> Option<()> {
        self.at(row)?;
        self.put(if self.left == 0 { b"\x1b[2K" } else { b"\x1b[K" })?;
        self.put(b"\x1b[7m")
    }

    /// To where the next row begins.
    fn line(&mut self) -> Option<()> {
        self.put(b"\r\n")?;
        if self.left == 0 {
            return Some(());
        }
        self.put(b"\x1b[")?;
        self.number(self.left as u64)?;
        self.put(b"C")
    }

    /// One of its own words, in its language.
    fn say(&mut self, text: &[u8]) -> Option<()> {
        words::parts(text, self.own).into_iter().try_for_each(|part| self.put(part))
    }

    /// The same in `width` cells at the most; the cells it takes.
    fn say_in(&mut self, text: &[u8], width: usize) -> Option<usize> {
        let mut used = 0;
        for part in words::parts(text, self.own) {
            used += self.fit(part, width - used)?;
        }
        Some(used)
    }

    /// As much of `bytes`, as text, as `width` cells hold; the cells it takes.
    fn fit(&mut self, bytes: &[u8], width: usize) -> Option<usize> {
        let mut clusters = unicode_text::Clusters::new();
        let mut used = 0;
        // A cluster goes out once it is known to have room, and as much of
        // it as a cell keeps.
        let mut held = [0u8; 4 * unicode_text::CLUSTER];
        let (mut len, mut cells, mut first) = (0, 0, ' ');
        for ch in unicode_text::shown(bytes) {
            if clusters.begins(ch) {
                self.put(&held[..len])?;
                used += cells;
                (len, cells, first) = (0, 0, ch);
            }
            if let Some(room) = held.get_mut(len..len + ch.len_utf8()) {
                ch.encode_utf8(room);
                len += ch.len_utf8();
                cells = unicode_text::wider(cells, first, ch);
            }
            if used + cells > width {
                return Some(used);
            }
        }
        self.put(&held[..len])?;
        Some(used + cells)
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

    fn spaces(&mut self, count: usize) -> Option<()> {
        (0..count).try_for_each(|_| self.put(b" "))
    }

    /// `name` in `width` cells: of a longer one the beginning and the end,
    /// where its kind is, whole characters and a mark between. Its cells.
    fn shorten(&mut self, name: &str, width: usize) -> Option<usize> {
        let cells = |text: &str| unicode_text::text_width(text);
        if cells(name) <= width || width < 4 {
            return self.fit(name.as_bytes(), width);
        }
        let mut tail = name.len();
        let mut at = 0;
        while at < name.len() {
            if cells(&name[at..]) <= width / 3 {
                tail = at;
                break;
            }
            at = unicode_text::next_cluster(name, at);
        }
        let end = cells(&name[tail..]);
        let used = self.fit(name.as_bytes(), width - end - 1)?;
        self.put("…".as_bytes())?;
        Some(used + 1 + self.fit(name[tail..].as_bytes(), end)?)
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

    pub(super) fn started() -> Files<'static> {
        Files::start(Box::leak(vec![0u8; RAM_BYTES].into_boxed_slice()))
    }

    const BOOT_TEXT: &[u8] = b"boot archive read-only\n";
    const BOOT_ELF: &[u8] = &[0x7f, b'E', b'L', b'F', 0];
    fn boot_read(path: &str) -> Result<&'static [u8], Error> {
        match path {
            "system" | "system/apps" => Err(Error::IsADirectory),
            "system/readme.txt" => Ok(BOOT_TEXT),
            "system/apps/hello.elf" => Ok(BOOT_ELF),
            _ => Err(Error::NotFound),
        }
    }
    fn boot_list(path: &str, each: &mut dyn FnMut(&str, bool, u64)) -> Result<(), Error> {
        match path {
            "system" => { each("apps", true, 0); each("readme.txt", false, BOOT_TEXT.len() as u64); }
            "system/apps" => each("hello.elf", false, BOOT_ELF.len() as u64),
            _ => return Err(Error::NotFound),
        }
        Ok(())
    }
    fn mount(files: &mut Files<'_>) {
        files.attach_archive(Archive::new(boot_read, boot_list));
    }

    pub(super) fn names(files: &Files<'_>) -> Vec<String> {
        files.listing().as_slice().iter()
            .map(|&row| files.row(usize::from(row)).unwrap())
            .map(|e| format!("{}{}", e.name(), if e.is_dir() { "/" } else { "" })).collect()
    }

    /// What the window is sent, if `out` holds it.
    fn written(files: &Files<'_>, out: &mut [u8]) -> Option<usize> {
        let mut n = 0;
        files.text_to(50, 16, &mut |bytes| {
            out.get_mut(n..n + bytes.len())?.copy_from_slice(bytes);
            n += bytes.len();
            Some(())
        })?;
        Some(n)
    }

    fn text(files: &Files<'_>) -> String {
        let mut out = vec![0u8; 4096];
        let n = written(files, &mut out).unwrap();
        String::from_utf8(out[..n].to_vec()).unwrap()
    }

    /// The window's rows as they look, without what only acts.
    fn rows(files: &Files<'_>, cols: usize, rows: usize) -> Vec<String> {
        let mut out = Vec::new();
        files.text_to(cols, rows, &mut |bytes| { out.extend_from_slice(bytes); Some(()) }).unwrap();
        let mut text = String::from_utf8(out).unwrap().replace("\x1b[?25l\x1b[H\x1b[2J", "").replace(&format!("\x1b[{rows};1H"), "\r\n");
        for act in ["\x1b[1m", "\x1b[7m", "\x1b[m", "\x1b[2K"] {
            text = text.replace(act, "");
        }
        assert!(!text.contains('\x1b'), "{text:?}");
        text.split("\r\n").map(str::to_string).collect()
    }

    #[test]
    fn names_kinds_and_sizes_stand_in_columns_at_every_width() {
        let mut files = started();
        let names = ["kısa.txt", "a-name-as-long-as-they-can-b.png", "漢字の名前はここで.wav", "שלום-עולם.txt", "क्षत्रिय.elf", "no kind at all"];
        for (n, name) in names.iter().enumerate() {
            files.write_file(name, &vec![b'x'; 10usize.pow(n as u32 % 4)]).unwrap();
        }
        for cols in 20..=140 {
            let rows = rows(&files, cols, 16);
            assert!(rows.iter().all(|row| unicode_text::text_width(row) <= cols), "{cols}: {rows:?}");
            let list = &rows[2..2 + 9];
            assert!(list.iter().all(|row| unicode_text::text_width(row) == cols), "{cols}: {list:#?}");
            assert!(list.iter().filter(|row| row.contains(" B")).count() == 7, "{list:#?}");
            assert_eq!(list.iter().any(|row| row.contains(" picture ")), cols >= WITH_KINDS, "{list:#?}");
            assert_eq!(list.iter().filter(|row| row.contains("folder")).count(), 2);
            let long = list.iter().find(|row| row.contains("a-na")).unwrap();
            // Shortened, its end is still there.
            assert!(long.contains(names[1]) || long.contains('…') && long.contains("g "), "{long}");
            for (n, row) in list.iter().enumerate() {
                assert!(row.starts_with(if n == 0 { " > " } else { "   " }));
            }
        }
        assert!(rows(&files, 120, 16).iter().any(|row| row.contains(names[1])));
    }

    #[test]
    fn a_long_path_shows_its_end() {
        let mut files = started();
        let mut path = String::new();
        for part in ["first-folder-of-them", "second-folder", "third-ğüş"] {
            path = if path.is_empty() { part.into() } else { format!("{path}/{part}") };
            files.make_folder(&path).unwrap();
        }
        files.go_to(&path);
        assert_eq!(rows(&files, 60, 16)[0], format!(" /{path}"));
        let short = &rows(&files, 24, 16)[0];
        assert!(short.starts_with(" /…") && short.ends_with("/third-ğüş") && unicode_text::text_width(short) <= 24, "{short}");
    }

    #[test]
    fn a_long_file_is_gone_through_and_long_lines_go_on() {
        let mut files = started();
        let text: String = (0..40).map(|n| format!("line {n} {}\n", "ağaç ".repeat(if n % 10 == 3 { 9 } else { 0 }))).collect();
        files.write_file("a.txt", text.as_bytes()).unwrap();
        files.select(|entry| entry.name() == "a.txt");
        assert!(matches!(files.key(ENTER, true, b""), Event::Opened(_)));
        files.grid = (40, 12);
        let mut seen = String::new();
        let mut last = String::new();
        for _ in 0..200 {
            let rows = rows(&files, 40, 12);
            assert!(rows.iter().all(|row| unicode_text::text_width(row) <= 40), "{rows:#?}");
            assert!(rows.last().unwrap().contains(" of "), "{rows:?}");
            if rows[2] == last && files.top > 0 { break; }
            if files.top == 0 || rows[2] != last { seen.push_str(&rows[2][1..]); }
            last = rows[2].clone();
            files.key(DOWN, true, b"");
        }
        assert!(text.replace('\n', "").starts_with(&seen) && seen.len() > text.len() / 2);
        files.key(END, true, b"");
        assert!(rows(&files, 40, 12)[..11].iter().any(|row| row.contains("line 39")));
        files.key(PAGE_UP, true, b"");
        files.key(PAGE_DOWN, true, b"");
        assert!(rows(&files, 40, 12)[..11].iter().any(|row| row.contains("line 39")));
        files.key(HOME, true, b"");
        assert_eq!(files.top, 0);
        // The wheel goes by lines, and no further than an end.
        files.scroll(6);
        assert_eq!(files.top, 6);
        files.scroll(-3);
        assert_eq!(files.top, 3);
        files.scroll(1000);
        let end = files.top;
        files.key(END, true, b"");
        assert_eq!(files.top, end);
        files.scroll(-1000);
        assert_eq!(files.top, 0);
        // In the listing they go by pages too.
        files.key(ESCAPE, true, b"");
        files.key(HOME, true, b"");
        files.scroll(-1);
        assert_eq!(files.selected, 0);
        files.scroll(1);
        assert_eq!(files.selected, 1);
        // It takes back the question a first Delete asked, as a key does.
        files.key(DELETE, true, b"");
        assert!(files.confirm.is_some());
        files.scroll(1);
        assert!(files.confirm.is_none());
        files.scroll(100);
        assert_eq!(files.selected, files.listing().len - 1);
        files.key(END, true, b"");
        assert_eq!(files.selected, files.listing().len - 1);
        files.key(HOME, true, b"");
        assert_eq!(files.selected, 0);
    }

    #[test]
    fn graphical_mount_browses_reads_copies_without_fabricated_disk_entries() {
        let mut files = started();
        mount(&mut files);
        let generation = files.summary().unwrap().0;
        assert_eq!(names(&files), ["docs/", "notes/", "system/", "hello.txt"]);
        assert!(files.entry("system").is_none());
        files.key(DOWN, true, b"");
        files.key(DOWN, true, b"");
        assert_eq!(files.key(KEY_I, true, b""), Event::Changed);
        assert!(text(&files).contains("read-only"));
        assert_eq!(files.key(ENTER, true, b""), Event::Changed);
        assert_eq!(names(&files), ["apps/", "readme.txt"]);
        assert!(text(&files).contains("Boot archive (read-only)"));
        assert_eq!(files.key(ENTER, true, b""), Event::Changed);
        assert_eq!(names(&files), ["hello.elf"]);
        assert_eq!(files.key(ENTER, true, b""), Event::Opened(BOOT_ELF.len()));
        assert_eq!(files.viewed(), Some(BOOT_ELF));
        assert!(files.viewing_archive());
        let mut held = [0; PATH_BYTES];
        assert_eq!(files.path(&mut held), "system/apps/hello.elf");
        files.key(BACKSPACE, true, b"");
        files.key(BACKSPACE, true, b"");
        files.key(DOWN, true, b"");
        assert_eq!(files.key(ENTER, true, b""), Event::Opened(BOOT_TEXT.len()));
        assert_eq!(files.viewed(), Some(BOOT_TEXT));
        assert_eq!(files.path(&mut held), "system/readme.txt");
        assert_eq!(files.key(KEY_E, true, b""), Event::Failed(Error::ReadOnly));
        files.key(BACKSPACE, true, b"");
        for key in [DELETE, KEY_X, F2, KEY_N, KEY_F] {
            assert_eq!(files.key(key, true, b""), Event::Failed(Error::ReadOnly));
        }
        assert_eq!(files.summary().unwrap().0, generation);
        assert_eq!(files.key(KEY_C, true, b""), Event::Changed);
        assert_eq!(files.key(KEY_V, true, b""), Event::Failed(Error::ReadOnly));
        files.key(BACKSPACE, true, b"");
        assert_eq!(files.path(&mut held), "");
        assert_eq!(files.key(KEY_V, true, b""), Event::Committed);
        let mut out = [0; 64];
        assert_eq!(files.read_file("readme.txt", &mut out), Ok(BOOT_TEXT.len()));
        assert_eq!(&out[..BOOT_TEXT.len()], BOOT_TEXT);
        assert_eq!(files.summary().unwrap().0, generation + 1);
    }

    #[test]
    fn mount_preserves_existing_user_system_and_rejects_shadowing() {
        let mut files = started();
        files.make_folder("system").unwrap();
        files.write_file("system/readme.txt", b"legacy").unwrap();
        mount(&mut files);
        assert!(!files.archive_mounted());
        let mut out = [0; 64];
        assert_eq!(files.read_file("system/readme.txt", &mut out), Ok(6));
        assert_eq!(&out[..6], b"legacy");
        assert_eq!(names(&files).iter().filter(|n| n.as_str() == "system/").count(), 1);
        files.remove("system/readme.txt").unwrap();
        files.remove("system").unwrap();
        assert!(files.archive_mounted());
        let generation = files.summary().unwrap().0;
        assert_eq!(files.make_folder("system"), Err(Error::ReadOnly));
        assert_eq!(files.write_file("system/readme.txt", b"x"), Err(Error::ReadOnly));
        assert_eq!(files.remove("system"), Err(Error::ReadOnly));
        assert_eq!(files.rename("hello.txt", "system"), Err(Error::ReadOnly));
        assert_eq!(files.rename("system/readme.txt", "bad.txt"), Err(Error::ReadOnly));
        assert_eq!(files.copy_file("hello.txt", "system/x"), Err(Error::ReadOnly));
        assert_eq!(files.summary().unwrap().0, generation);
        assert_eq!(files.read_file("system/readme.txt", &mut out), Ok(BOOT_TEXT.len()));
        assert_eq!(&out[..BOOT_TEXT.len()], BOOT_TEXT);
        files.write_file("systemx", b"ordinary").unwrap();
        assert_eq!(files.read_file("systemx", &mut out), Ok(8));
    }

    #[test]
    fn a_full_volume_is_listed_whole_with_the_mount_row() {
        let mut files = started();
        let there = files.volume.as_ref().unwrap().entries().count();
        for n in 0..(MAX_ENTRIES - there) {
            files.write_file(&format!("file{n:04}"), b"").unwrap();
        }
        assert_eq!(files.write_file("one more", b""), Err(Error::DirectoryFull));
        // The root starts with docs, notes and hello.txt.
        let root = MAX_ENTRIES - there + 3;
        assert_eq!(names(&files).len(), root);
        mount(&mut files);
        let list = names(&files);
        assert_eq!(list.len(), root + 1);
        assert_eq!(list[..3], ["docs/", "notes/", "system/"]);
        assert!(list[3..].is_sorted());
        assert!(list.contains(&"hello.txt".to_string()));
        // The last row is reached, shown and opened.
        assert_eq!(files.key(UP, true, b""), Event::Changed);
        assert!(text(&files).contains("> hello.txt"), "{}", text(&files));
        // What the shell and programs see is the same, and it is still
        // there on the next mount.
        let mut count = 0;
        files.folder("", &mut |_| count += 1).unwrap();
        assert_eq!(count, root);
        let mut again = None;
        Volume::mount_into(&mut again, &mut files.disk, &mut files.scratch).unwrap();
        assert_eq!(again.unwrap().entries().count(), MAX_ENTRIES);
    }

    #[test]
    fn a_large_file_is_copied_and_a_damaged_one_is_not() {
        let mut files = started();
        let data: Vec<u8> = (0..600_000u32).map(|n| (n * 7 >> 3) as u8).collect();
        files.write_file("large", &data).unwrap();
        files.copy_file("large", "docs/copy").unwrap();
        let mut back = vec![0u8; data.len()];
        assert_eq!(files.read_file("docs/copy", &mut back), Ok(data.len()));
        assert!(back == data);
        let first = files.entry("large").unwrap().first as usize;
        files.disk_bytes()[first * BLOCK + 9] ^= 1;
        assert_eq!(files.copy_file("large", "bad"), Err(Error::Corrupt));
        assert!(!files.exists("bad"));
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
    fn files_with_a_program_of_their_own_are_shown_by_it() {
        assert_eq!([shown_by("a.bmp"), shown_by("A.BMP"), shown_by(".wav"), shown_by("bmp"), shown_by("a.bmp.txt"), shown_by("ağ.x"), shown_by("")],
            [Some("view"), Some("view"), Some("media"), None, None, None, None]);
        assert_eq!([shown_by("a.png"), shown_by("a.b.JPG"), shown_by("ğ.jpeg"), shown_by("a.jpgs")], [Some("view"), Some("view"), Some("view"), None]);
    }

    #[test]
    fn a_program_for_another_system_is_run_by_what_runs_those() {
        let mut files = started();
        let mut elf = vec![7u8; 300_000];
        elf[..20].copy_from_slice(b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0\x02\0\x3e\0");
        files.write_file("notes/rg", &elf).unwrap();
        files.write_file("notes/own.elf", &elf).unwrap();
        files.write_file("notes/empty", b"").unwrap();
        assert_eq!(["notes/rg", "notes/own.elf", "notes/empty", "notes", "notes/none", "hello.txt", "notes/a.png"].map(|path| files.program_for(path)),
            [Some("linux"), None, None, None, None, None, Some("view")]);
        // Larger than what the viewer holds.
        assert_eq!((files.key(DOWN, true, b""), files.key(ENTER, true, b"")), (Event::Changed, Event::Changed));
        while files.selected_path().unwrap().as_str() != "notes/rg" { files.key(DOWN, true, b""); }
        assert_eq!(files.key(ENTER, true, b""), Event::Show("linux"));
        let mut path = [0; PATH_BYTES];
        assert_eq!(files.shown_path(&mut path), Some("notes/rg"));
    }

    #[test]
    fn an_application_for_macos_is_started_and_shift_opens_its_folder() {
        let mut files = started();
        for folder in ["notes/Calc.app", "notes/Calc.app/Contents", "notes/Calc.app/Contents/MacOS", "notes/Empty.app"] {
            files.make_folder(folder).unwrap();
        }
        assert_eq!(["notes/Calc.app", "notes/Empty.app", "notes/Calc.app/Contents", "notes/none.app"].map(|path| files.program_for(path)), [Some("mac"), None, None, None]);
        assert_eq!((files.key(DOWN, true, b""), files.key(ENTER, true, b"")), (Event::Changed, Event::Changed));
        while files.selected_path().unwrap().as_str() != "notes/Calc.app" { files.key(DOWN, true, b""); }
        assert_eq!(files.key(ENTER, true, b""), Event::Show("mac"));
        let mut path = [0; PATH_BYTES];
        assert_eq!(files.shown_path(&mut path), Some("notes/Calc.app"));
        files.shift = true;
        assert_eq!(files.key(ENTER, true, b""), Event::Changed);
        assert_eq!(names(&files), ["Contents/"]);
        // One with nothing to start is a plain folder.
        files.shift = false;
        files.key(BACKSPACE, true, b"");
        while files.selected_path().unwrap().as_str() != "notes/Empty.app" { files.key(DOWN, true, b""); }
        assert_eq!(files.key(ENTER, true, b""), Event::Changed);
        assert_eq!(names(&files), [""; 0]);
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
        assert!(shown.starts_with("\x1b[?25l\x1b[H\x1b[2J\x1b[1m /\x1b[m"), "{shown}");
        let generation = files.summary().unwrap().0;
        assert!(shown.contains(&format!("WolfFS gen {generation}, 4 files, ")), "{shown}");
        assert!(shown.contains("\x1b[7m > docs/"), "{shown}");
        assert!(shown.contains("   hello.txt"), "{shown}");
        assert!(shown.contains("     19 B"), "{shown}");
        assert!(shown.contains("folder"));
        assert!(shown.find("notes/").unwrap() < shown.find("hello.txt").unwrap());
        // Too small a buffer is refused, not cut.
        let mut out = [0u8; 40];
        assert_eq!(written(&files, &mut out), None);
    }

    fn note_row(files: &Files<'_>) -> String {
        let shown = text(files);
        shown.rsplit("\x1b[16;1H\x1b[2K\x1b[7m").next().unwrap_or("").trim_end_matches("\x1b[m").to_string()
    }

    /// An arrow without the Shift held for Delete: with it, it marks.
    fn walk(files: &mut Files<'_>, usage: u16) -> Event {
        let shift = core::mem::replace(&mut files.shift, false);
        let event = files.key(usage, true, b"");
        files.shift = shift;
        event
    }

    #[test]
    fn delete_asks_once_then_commits_through_wolffs() {
        let mut files = started();
        // With Shift: for good, not into the trash.
        files.shift = true;
        let (generation, count, free) = files.summary().unwrap();
        walk(&mut files, UP);
        // First press asks; another key takes the question back.
        assert_eq!(files.key(DELETE, true, b""), Event::Changed);
        assert_eq!(files.note(), Note::ConfirmDelete);
        assert_eq!(note_row(&files), " Delete for good: hello.txt? Press Delete again.");
        assert_eq!(walk(&mut files, DOWN), Event::Changed);
        assert_eq!(files.note(), Note::None);
        walk(&mut files, UP);
        assert_eq!(files.key(DELETE, true, b""), Event::Changed);
        assert_eq!(files.key(DELETE, true, b""), Event::Committed);
        assert_eq!(names(&files), ["docs/", "notes/"]);
        let (after, left, more) = files.summary().unwrap();
        assert!(after > generation);
        assert_eq!(left, count - 1);
        assert!(more > free);
        assert_eq!(note_row(&files), " Deleted.");
        // A folder with files in it is refused and stays.
        walk(&mut files, UP);
        walk(&mut files, UP);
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
    fn only_what_windows_programs_write_gets_a_date() {
        let mut files = started();
        files.clock = || Some(1_800_000_000);
        for folder in ["data", "data/win", "data/win/src", "data/window"] {
            files.make_folder(folder).unwrap();
        }
        for file in ["data/win/a.c", "data/window/a.c", "a.c"] {
            files.write_file(file, b"int a;").unwrap();
        }
        files.copy_file("a.c", "data/win/src/b.c").unwrap();
        files.copy_file("data/win/a.c", "c.c").unwrap();
        files.rename("data/win/a.c", "data/win/src/a.c").unwrap();
        let date = |path: &str| files.entry(path).unwrap().date().is_some();
        for (path, dated) in [("data/win", false), ("data/win/src", true), ("data/win/src/a.c", true), ("data/win/src/b.c", true),
            ("data/window/a.c", false), ("a.c", false), ("c.c", false)] {
            assert_eq!(date(path), dated, "{path}");
        }
    }

    #[test]
    fn new_folders_and_files_rename_and_bad_names() {
        let mut files = started();
        let generation = files.summary().unwrap().0;
        assert_eq!(files.key(KEY_N, true, b"n"), Event::Changed);
        assert!(note_row(&files).starts_with(" New folder: "));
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
        assert!(note_row(&files).starts_with(" Rename to: todo.txt"), "{}", note_row(&files));
        for _ in 0..4 {
            files.key(BACKSPACE, true, &[0x7f]);
        }
        assert_eq!(answer(&mut files, ".md"), Event::Committed);
        assert_eq!(names(&files), ["docs/", "music/", "notes/", "hello.txt", "todo.md"]);
        // Slashes are not typed; an empty name is refused; Escape cancels.
        files.key(KEY_N, true, b"n");
        assert_eq!(answer(&mut files, "///"), Event::Failed(Error::BadName));
        assert!(note_row(&files).contains("the name is empty"));
        files.key(KEY_N, true, b"n");
        files.key(0x04, true, b"x");
        assert_eq!(files.key(ESCAPE, true, b"\x1b"), Event::Changed);
        assert_eq!(names(&files).len(), 5);
    }

    #[test]
    fn names_of_every_script_are_typed_found_and_renamed() {
        let mut files = started();
        let ask = |files: &mut Files<'_>, key: u16, text: &str| {
            files.key(key, true, b"");
            for c in text.chars() {
                files.key(0x04, true, c.encode_utf8(&mut [0; 4]).as_bytes());
            }
            files.key(ENTER, true, b"\r")
        };
        for name in ["Günlük", "日本語", "שלום", "سلام", "हिन्दी"] {
            assert_eq!(ask(&mut files, KEY_N, name), Event::Committed, "{name}");
            assert!(names(&files).contains(&format!("{name}/")), "{:?}", names(&files));
        }
        // Spelled with a mark of its own it is the same name.
        assert_eq!(ask(&mut files, KEY_N, "Gu\u{308}nlu\u{308}k"), Event::Failed(Error::AlreadyExists));
        // What hides or turns a name round is not taken.
        assert_eq!(ask(&mut files, KEY_N, "a\u{202e}txt"), Event::Committed);
        assert!(names(&files).contains(&"atxt/".to_string()));
        // More than a name holds is not taken, and never cut in a letter.
        files.key(KEY_N, true, b"");
        files.key(0x04, true, "日".repeat(100).as_bytes());
        assert_eq!(files.key(ENTER, true, b"\r"), Event::Committed);
        assert!(names(&files).contains(&format!("{}/", "日".repeat(85))));
    }

    #[test]
    fn a_file_of_marks_and_wide_letters_is_shown_whatever_it_takes() {
        let mut files = started();
        let line = format!("{}\n", "क्षि".repeat(40) + &"e\u{301}\u{302}\u{303}".repeat(50));
        for (path, text) in [("a.txt", line.clone()), ("b.txt", "\u{301}".repeat(500))] {
            files.write_file(path, text.as_bytes()).unwrap();
            let at = names(&files).iter().position(|n| n == path).unwrap();
            files.selected = at;
            assert!(matches!(files.key(ENTER, true, b"\r"), Event::Opened(_)));
            let mut most = 0;
            files.text_to(50, 16, &mut |bytes| {
                most += bytes.len();
                Some(())
            }).unwrap();
            // Every cell of the window with all a cell keeps.
            assert!(most <= 16 * 50 * 4 * unicode_text::CLUSTER, "{most}");
            files.key(ESCAPE, true, b"");
        }
    }

    #[test]
    fn a_prompt_has_a_cursor_a_selection_and_the_clipboard() {
        let mut files = started();
        files.key(KEY_N, true, b"n");
        for key in ["é", "日", "x", "\x1b[D", "\x1b[D"] {
            files.key(0x04, true, key.as_bytes());
        }
        assert!(text(&files).ends_with(&format!(" New folder: é日x\x1b[m\x1b[16;15H\x1b[?25h")), "{:?}", text(&files));
        files.key(0x04, true, b"\x1b[1;2C");
        assert!(text(&files).contains(" New folder: é\x1b[m日\x1b[7mx\x1b[m"));
        files.key(0x04, true, &[0x18]);
        assert_eq!(files.take_copied().unwrap().as_str(), "日");
        assert!(files.take_copied().is_none());
        files.key(DELETE, true, b"\x1b[3~");
        files.key(0x04, true, &[0x01]);
        files.key(0x04, true, &[0x03]);
        assert_eq!(files.take_copied().unwrap().as_str(), "é");
        files.key(0x04, true, "yeni".as_bytes());
        assert_eq!(files.key(ENTER, true, b"\r"), Event::Committed);
        assert!(names(&files).contains(&"yeni/".to_string()));
    }

    #[test]
    fn copy_keeps_the_source_and_refuses_clashes() {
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
    }

    /// Go on with what is under way until it is done.
    fn finish(files: &mut Files<'_>) -> Event {
        for _ in 0..10_000 {
            match files.go_on() {
                None | Some(Event::Changed) if files.working() => {}
                event => return event.expect("the end is told"),
            }
        }
        panic!("it never ends");
    }

    /// Every path of the volume, and what the files hold.
    fn tree(files: &mut Files<'_>) -> Vec<(String, Vec<u8>)> {
        let volume = files.volume.as_ref().unwrap();
        let mut all: Vec<_> = volume.entries().map(|entry| {
            let mut path = [0; PATH_BYTES];
            (volume.path(&entry, &mut path).unwrap().to_string(), entry.is_dir())
        }).collect();
        all.sort();
        all.into_iter().map(|(path, dir)| {
            let mut out = vec![0; 1 << 17];
            let len = if dir { 0 } else { files.read_file(&path, &mut out).unwrap() };
            out.truncate(len);
            (path, out)
        }).collect()
    }

    fn to_trash(files: &mut Files<'_>, name: &str) {
        files.select(|entry| entry.name() == name);
        assert_eq!(files.key(DELETE, true, b""), Event::Changed);
        assert_eq!(files.key(DELETE, true, b""), Event::Committed, "{name}");
    }

    #[test]
    fn what_is_deleted_goes_to_the_trash_and_comes_back() {
        let mut files = started();
        let before = tree(&mut files);
        // Nothing was deleted yet.
        files.key(KEY_T, true, b"t");
        assert_eq!((names(&files).len(), note_row(&files)), (3, " The trash is empty.".into()));
        files.select(|entry| entry.name() == "hello.txt");
        files.key(DELETE, true, b"");
        assert_eq!(note_row(&files), " Delete hello.txt? Press Delete again.");
        files.key(DELETE, true, b"");
        assert_eq!(note_row(&files), " In the trash (T). Z puts it back.");
        assert_eq!(names(&files), ["docs/", "notes/"]);
        assert!(files.exists(".trash/hello.txt") && !files.exists("hello.txt"));
        // At once, by Z, and only once.
        assert_eq!(files.key(KEY_Z, true, b"z"), Event::Committed);
        assert_eq!(note_row(&files), " Back in /hello.txt");
        assert_eq!(files.selected_entry().unwrap().name(), "hello.txt");
        assert_eq!(files.key(KEY_Z, true, b"z"), Event::None);
        // A folder goes with what is in it, and another of the name beside it.
        to_trash(&mut files, "docs");
        files.make_folder("docs").unwrap();
        files.write_file("docs/new.txt", b"new").unwrap();
        to_trash(&mut files, "docs");
        to_trash(&mut files, "notes");
        assert_eq!(files.key(KEY_T, true, b"t"), Event::Changed);
        assert_eq!(names(&files), ["docs/", "docs 2/", "notes/"]);
        assert!(text(&files).contains(" /Trash"), "{}", text(&files));
        assert_eq!(note_row(&files), " R puts back, Delete deletes, E empties.");
        // Nothing is made, named, edited or put in there.
        for key in [KEY_N, KEY_F, F2] {
            assert_eq!(files.key(key, true, b""), Event::Changed);
            assert_eq!((files.note(), files.asking()), (Note::InTrash, false));
        }
        files.select(|entry| entry.name() == "notes");
        files.key(ENTER, true, b"");
        files.key(KEY_E, true, b"e");
        assert_eq!((files.note(), names(&files)), (Note::InTrash, vec!["today.txt".into()]));
        files.key(KEY_X, true, b"x");
        files.key(KEY_V, true, b"v");
        assert_eq!(files.note(), Note::InTrash);
        // Back to where they were, whatever T showed since.
        files.key(BACKSPACE, true, b"");
        files.select(|entry| entry.name() == "docs");
        assert_eq!(files.key(KEY_R, true, b"r"), Event::Committed);
        files.select(|entry| entry.name() == "docs 2");
        assert_eq!(files.key(KEY_R, true, b"r"), Event::Failed(Error::AlreadyExists));
        files.select(|entry| entry.name() == "notes");
        files.key(KEY_R, true, b"r");
        assert_eq!(names(&files), ["docs 2/"]);
        // What is there goes for good, though something is in it.
        files.key(DELETE, true, b"");
        assert_eq!(note_row(&files), " Delete for good: docs 2? Press Delete again.");
        assert_eq!(files.key(DELETE, true, b""), Event::Changed);
        assert_eq!(files.key(DELETE, true, b""), Event::None);
        assert_eq!(finish(&mut files), Event::Committed);
        assert_eq!((names(&files).len(), files.note()), (0, Note::Deleted));
        assert_eq!(files.key(KEY_T, true, b"t"), Event::Changed);
        let mut after = tree(&mut files);
        after.retain(|(path, _)| !path.starts_with(".trash"));
        assert_eq!(after, before);
    }

    #[test]
    fn a_folder_that_is_gone_is_made_again_and_moved_things_are_known() {
        let mut files = started();
        files.make_folder("docs/a").unwrap();
        files.make_folder("docs/a/b").unwrap();
        files.write_file("docs/a/b/c.txt", b"c").unwrap();
        files.trash("docs/a/b/c.txt").unwrap();
        files.trash("docs").unwrap();
        files.put_back("c.txt").unwrap();
        assert!(files.exists("docs/a/b/c.txt"));
        // Its place is taken by now: it stays in the trash.
        assert_eq!(files.put_back("docs"), Err(Error::AlreadyExists));
        // Without the list, or one that says nonsense, back into the root.
        files.trash("notes/today.txt").unwrap();
        files.write_file(ORIGINS, b"today.txt/.trash/x\nhello").unwrap();
        files.put_back("today.txt").unwrap();
        assert!(files.exists("today.txt"));
        files.trash("hello.txt").unwrap();
        files.remove(ORIGINS).unwrap();
        files.put_back("hello.txt").unwrap();
        assert!(files.exists("hello.txt"));
        // What is no thing in the trash, and the trash itself.
        for name in ["", "none", ".where", "docs/a", ".."] {
            assert!(files.put_back(name).is_err(), "{name}");
        }
        for path in [TRASH, ".trash/docs", ORIGINS] {
            assert_eq!(files.trash(path), Err(Error::IntoItself));
        }
        assert_eq!(files.trash("none"), Err(Error::NotFound));
        let mut seen = Vec::new();
        files.trashed(&mut |name, origin| seen.push((name.to_string(), origin.map(str::to_string))));
        assert_eq!(seen, [("docs".to_string(), None)]);
    }

    #[test]
    fn it_writes_the_language_chosen_and_leaves_names_alone() {
        let mut files = started();
        // A name that is one of its own words too.
        files.make_folder("folder").unwrap();
        let text = |files: &Files, cols| {
            let mut out = Vec::new();
            files.text_to(cols, 16, &mut |b| { out.extend_from_slice(b); Some(()) }).unwrap();
            String::from_utf8(out).unwrap()
        };
        let errors = [Error::BadName, Error::IsADirectory, Error::BufferTooSmall, Error::ReadOnly, Error::Busy, Error::NotEmpty, Error::IntoItself, Error::AlreadyExists, Error::NoSpace, Error::NotFound, Error::TooDeep, Error::DirectoryFull, Error::Corrupt];
        let notes = [Note::None, Note::ConfirmTrash, Note::Trashed, Note::PutBack, Note::ConfirmDelete, Note::Deleted, Note::ConfirmEmpty, Note::Emptied, Note::Stopped, Note::InTrash,
            Note::Carrying, Note::Above, Note::Cut, Note::Moved, Note::Copied, Note::Pasted, Note::Created, Note::Renamed, Note::Properties, Note::Reading];
        for cols in [28, 50, 80] {
            for note in notes.into_iter().chain(errors.map(Note::Refused)) {
                files.note = note;
                files.words = Language::English;
                let english = text(&files, cols);
                files.words = Language::Turkish;
                let turkish = text(&files, cols);
                assert!(english.contains("folder/") && turkish.contains("folder/") && turkish.contains("klasör"), "{turkish}");
                assert!(note == Note::None || english.rsplit("H\x1b[2K").next() != turkish.rsplit("H\x1b[2K").next(), "{note:?}: {turkish}");
                for line in turkish.split("\r\n").flat_map(|line| line.split("\x1b[16;1H")) {
                    let mut plain = String::new();
                    let mut rest = line;
                    while let Some(at) = rest.find('\x1b') {
                        plain.push_str(&rest[..at]);
                        rest = &rest[at + 2..];
                        rest = &rest[rest.find(|ch: char| ch.is_ascii_alphabetic()).unwrap() + 1..];
                    }
                    plain.push_str(rest);
                    assert!(unicode_text::text_width(&plain) <= cols, "{note:?} {cols}: {plain}");
                }
            }
        }
    }

    #[test]
    fn the_trash_is_emptied_by_steps_and_can_be_stopped() {
        let mut files = started();
        for at in 0..40 {
            files.write_file(&format!("docs/{at}"), &[at; 700]).unwrap();
        }
        let (_, count, free) = files.summary().unwrap();
        to_trash(&mut files, "docs");
        to_trash(&mut files, "hello.txt");
        files.key(KEY_T, true, b"t");
        // Asked first, and another key takes it back.
        files.key(KEY_E, true, b"e");
        assert_eq!(files.note(), Note::ConfirmEmpty);
        files.key(DOWN, true, b"");
        files.key(KEY_E, true, b"e");
        files.key(DELETE, true, b"");
        assert_eq!(files.note(), Note::ConfirmDelete);
        files.key(KEY_E, true, b"e");
        assert_eq!(files.key(KEY_E, true, b"e"), Event::Changed);
        assert!(files.working());
        assert_eq!(files.go_on(), None);
        assert_eq!(note_row(&files), " Emptying the trash: 1 done. Escape stops.");
        // Nothing else begins meanwhile, by the shell neither.
        assert_eq!(files.empty_trash(), Err(Error::Busy));
        assert_eq!(files.key(DOWN, true, b""), Event::None);
        for _ in 0..10 {
            files.go_on();
        }
        assert_eq!(files.key(ESCAPE, true, b""), Event::Changed);
        assert_eq!(files.note(), Note::Stopped);
        // The rest is there still, and known.
        let left = files.summary().unwrap().1;
        assert!(left < count && left > 20, "{left}");
        let mut known = 0;
        files.trashed(&mut |_, origin| known += usize::from(origin.is_some()));
        assert_eq!(known, names(&files).len());
        files.key(KEY_E, true, b"e");
        files.key(KEY_E, true, b"e");
        assert_eq!(finish(&mut files), Event::Committed);
        // Its folder went too: the root is shown.
        assert_eq!((names(&files), files.note()), (vec!["notes/".to_string()], Note::Emptied));
        assert!(files.summary().unwrap().2 > free && !files.exists(TRASH));
    }

    #[test]
    fn two_of_a_name_are_told_apart() {
        let disk = platter(4096);
        let mut files = started();
        assert!(files.format_disk(disk).is_ok());
        files.write_file("a.txt", b"abc").unwrap();
        files.trash("a.txt").unwrap();
        files.write_file("a.txt", b"later").unwrap();
        files.trash("a.txt").unwrap();
        let mut out = [0; 8];
        assert_eq!(files.read_file(".trash/a.txt", &mut out), Ok(3));
        assert_eq!(files.read_file(".trash/a 2.txt", &mut out), Ok(5));
        files.put_back("a 2.txt").unwrap();
        assert_eq!(files.read_file("a.txt", &mut out), Ok(5));
    }

    #[test]
    fn a_folder_is_copied_whole_or_not_at_all() {
        let mut files = started();
        files.make_folder("docs/in").unwrap();
        files.make_folder("docs/in/deep").unwrap();
        for at in 0..20 {
            files.write_file(&format!("docs/in/deep/{at}"), &[at; 600]).unwrap();
        }
        files.select(|entry| entry.name() == "docs");
        assert_eq!(files.key(KEY_C, true, b"c"), Event::Changed);
        assert_eq!(files.key(KEY_V, true, b"v"), Event::Failed(Error::AlreadyExists));
        files.key(ENTER, true, b"");
        assert_eq!(files.key(KEY_V, true, b"v"), Event::Failed(Error::IntoItself));
        files.go_to("notes");
        files.cut = Some(Held::of("docs"));
        files.copying = true;
        let before = tree(&mut files);
        // Stopped half way, what was made goes again.
        assert_eq!(files.key(KEY_V, true, b"v"), Event::Changed);
        for _ in 0..9 {
            files.go_on();
        }
        assert!(note_row(&files).starts_with(" Copying docs: 9 done."), "{}", note_row(&files));
        files.key(ESCAPE, true, b"");
        assert_eq!(finish(&mut files), Event::Committed);
        assert_eq!((files.note(), tree(&mut files) == before), (Note::Stopped, true));
        // Whole, every file the same.
        files.key(KEY_V, true, b"v");
        assert_eq!(finish(&mut files), Event::Committed);
        assert_eq!(files.note(), Note::Pasted);
        let part = |all: &[(String, Vec<u8>)], start: &str| -> Vec<_> {
            all.iter().filter_map(|(path, bytes)| Some((path.strip_prefix(start)?.to_string(), bytes.clone()))).collect()
        };
        let after = tree(&mut files);
        assert_eq!(part(&after, "notes/docs"), part(&before, "docs"));
        assert_eq!(part(&after, "docs"), part(&before, "docs"));
        // Without room for all of it there is none of it.
        files.remove("hello.txt").unwrap();
        let mut at = 0;
        while files.write_file(&format!("big{at}"), &[7; 90_000]).is_ok() {
            at += 1;
        }
        files.make_folder("more").unwrap();
        files.go_to("more");
        files.cut = Some(Held::of("notes/docs"));
        files.copying = true;
        let before = tree(&mut files);
        let mut fills = 0;
        while files.write_file(&format!("fill{fills}"), &[7; 4000]).is_ok() {
            fills += 1;
        }
        for _ in 0..3 {
            fills -= 1;
            files.remove(&format!("fill{fills}")).unwrap();
        }
        files.key(KEY_V, true, b"v");
        assert!(matches!(finish(&mut files), Event::Failed(_)));
        for at in 0..fills {
            files.remove(&format!("fill{at}")).unwrap();
        }
        assert!(tree(&mut files) == before);
    }

    #[test]
    fn the_pointer_chooses_opens_and_carries() {
        let mut files = started();
        let mut path = [0; PATH_BYTES];
        // Rows: the path, the volume, then docs, notes and hello.txt.
        assert_eq!(files.press_row(4, false, Pick::One), Event::Changed);
        assert_eq!(files.selected_entry().unwrap().name(), "hello.txt");
        assert_eq!(files.let_go(4), Event::None);
        for row in [-1, 1, 5, 15, 99] {
            assert_eq!(files.press_row(row, true, Pick::One), Event::None, "{row}");
        }
        assert_eq!(files.press_row(4, true, Pick::One), Event::Opened(19));
        // A file that is shown is closed by the path's row.
        assert_eq!(files.press_row(3, false, Pick::One), Event::None);
        assert_eq!(files.press_row(0, true, Pick::One), Event::Changed);
        // Carried over a file nothing happens, over a folder it goes there.
        files.press_row(4, false, Pick::One);
        assert_eq!(files.drag_row(4), Event::None);
        assert_eq!(files.drag_row(1), Event::Changed);
        assert_eq!(note_row(&files), " Moving hello.txt: drop it on a folder.");
        assert_eq!((files.let_go(1), names(&files).len()), (Event::Changed, 3));
        files.press_row(4, false, Pick::One);
        files.drag_row(3);
        assert_eq!(note_row(&files), " Let go to move it into /notes.");
        assert_eq!(files.let_go(3), Event::Committed);
        assert!(files.exists("notes/hello.txt") && !files.exists("hello.txt"));
        // A folder not into itself, but into another; and up by the path.
        files.press_row(2, false, Pick::One);
        files.drag_row(3);
        assert_eq!(files.let_go(3), Event::Committed);
        assert_eq!(names(&files), ["notes/"]);
        files.press_row(2, false, Pick::One);
        assert_eq!(files.press_row(2, true, Pick::One), Event::Changed);
        assert_eq!((files.path(&mut path), names(&files)), ("notes", vec!["docs/".into(), "hello.txt".into(), "today.txt".into()]));
        files.press_row(2, false, Pick::One);
        files.drag_row(3);
        assert_eq!(note_row(&files), " Moving docs: drop it on a folder.");
        files.drag_row(2);
        assert_eq!((files.note(), files.let_go(2)), (Note::Carrying, Event::Changed));
        files.press_row(3, false, Pick::One);
        files.drag_row(0);
        assert_eq!(note_row(&files), " Let go to move it into /.");
        assert_eq!(files.let_go(0), Event::Committed);
        assert!(files.exists("hello.txt"));
        // Not over what is there, and nothing in the trash.
        files.write_file("docs", b"x").unwrap();
        files.press_row(2, false, Pick::One);
        files.drag_row(0);
        assert_eq!(files.let_go(0), Event::Failed(Error::AlreadyExists));
        files.make_folder("a").unwrap();
        files.trash("a").unwrap();
        files.trash("hello.txt").unwrap();
        files.key(KEY_T, true, b"t");
        files.press_row(3, false, Pick::One);
        files.drag_row(2);
        assert_eq!((files.let_go(2), files.note()), (Event::Changed, Note::InTrash));
        // While a name is typed the list is not touched.
        files.press_row(0, true, Pick::One);
        files.key(KEY_N, true, b"n");
        assert_eq!(files.press_row(2, false, Pick::One), Event::None);
    }

    /// The names that are marked in the list.
    fn marked(files: &Files<'_>) -> Vec<String> {
        files.listing().as_slice().iter().filter(|&&row| files.marks.shown.has(row.into()))
            .map(|&row| files.row(row.into()).unwrap().name().to_string()).collect()
    }

    fn with_many() -> Files<'static> {
        let mut files = started();
        files.make_folder("many").unwrap();
        files.make_folder("many/in").unwrap();
        files.write_file("many/in/deep", &[9; 700]).unwrap();
        for at in 0..5 {
            files.write_file(&format!("many/{at}"), &[at; 100]).unwrap();
        }
        files.go_to("many");
        files
    }

    #[test]
    fn entries_are_marked_by_keys_and_pointer() {
        let mut files = with_many();
        files.key(SPACE, true, b" ");
        assert_eq!((marked(&files), files.selected), (vec!["in".to_string()], 1));
        files.key(DOWN, true, b"");
        files.key(SPACE, true, b" ");
        assert_eq!(marked(&files), ["in", "1"]);
        assert_eq!(note_row(&files), " 2 marked, files of 100 B. Escape clears.");
        assert!(text(&files).contains("  *in/") && text(&files).contains("   0") && text(&files).contains("\x1b[7m > 2"));
        files.key(UP, true, b"");
        assert!(text(&files).contains("\x1b[7m >*1"));
        files.key(SPACE, true, b" ");
        assert_eq!(marked(&files), ["in"]);
        files.key(ESCAPE, true, b"");
        assert!(marked(&files).is_empty() && note_row(&files) != " 0 marked");
        // With Shift all on the way.
        files.shift = true;
        files.key(END, true, b"");
        assert_eq!(marked(&files), ["2", "3", "4"]);
        files.key(DOWN, true, b"");
        assert_eq!(files.selected, 5);
        files.key(HOME, true, b"");
        assert_eq!(marked(&files).len(), 6);
        (files.shift, files.ctrl) = (false, true);
        files.key(ESCAPE, true, b"");
        files.key(KEY_A, true, &[1]);
        assert_eq!(marked(&files).len(), 6);
        files.ctrl = false;
        // Another folder: nothing of it is marked.
        files.key(BACKSPACE, true, b"");
        files.go_to("many");
        assert!(marked(&files).is_empty());
        // The pointer: with Ctrl one by one, with Shift up to there.
        files.press_row(3, false, Pick::Also);
        files.press_row(5, true, Pick::Also);
        assert_eq!(marked(&files), ["0", "2"]);
        files.press_row(3, false, Pick::Also);
        files.press_row(5, false, Pick::To);
        assert_eq!(marked(&files), ["0", "1", "2"]);
        // One that is marked keeps them until it is let go; another does not.
        files.press_row(4, false, Pick::One);
        assert_eq!(marked(&files).len(), 3);
        assert_eq!((files.let_go(4), marked(&files).len()), (Event::Changed, 0));
        files.press_row(3, false, Pick::Also);
        files.press_row(6, false, Pick::One);
        assert!(marked(&files).is_empty());
        // What a search does not find is not marked any more.
        files.ctrl = true;
        files.key(KEY_A, true, &[1]);
        files.ctrl = false;
        files.key(F3, true, b"");
        files.key(0x1f, true, b"2");
        files.key(ENTER, true, b"\r");
        assert_eq!(marked(&files), ["2"]);
    }

    #[test]
    fn what_is_marked_goes_to_the_trash_and_back_together() {
        let mut files = with_many();
        let before = files.summary().unwrap().2;
        files.press_row(2, false, Pick::Also);
        files.press_row(3, false, Pick::Also);
        files.press_row(7, false, Pick::Also);
        files.key(DELETE, true, b"");
        assert_eq!(note_row(&files), " Delete 3 entries? Press Delete again.");
        // Another key takes that back, and the marks stay.
        files.key(UP, true, b"");
        assert_eq!((files.confirm.is_none(), marked(&files).len()), (true, 3));
        files.key(DELETE, true, b"");
        files.key(DELETE, true, b"");
        assert!(files.working() && note_row(&files).starts_with(" Deleting 1 of 3."), "{}", note_row(&files));
        assert_eq!(finish(&mut files), Event::Committed);
        assert_eq!(note_row(&files), " 3 in the trash (T). Z puts them back.");
        assert_eq!(names(&files), ["1", "2", "3"]);
        assert!(files.exists(".trash/in/deep"));
        files.key(KEY_Z, true, b"z");
        assert_eq!(finish(&mut files), Event::Committed);
        assert_eq!((note_row(&files).as_str(), names(&files).len()), (" 3 put back.", 6));
        // One deleted later is what Z is about then.
        files.press_row(3, false, Pick::Also);
        files.key(DELETE, true, b"");
        files.key(DELETE, true, b"");
        finish(&mut files);
        files.press_row(3, false, Pick::One);
        files.key(DELETE, true, b"");
        files.key(DELETE, true, b"");
        assert_eq!(files.note(), Note::Trashed);
        files.key(KEY_Z, true, b"z");
        assert!(files.exists("many/1") && !files.exists("many/0"));
        // For good: outside the trash no folder that holds something.
        files.key(SPACE, true, b" ");
        files.press_row(2, false, Pick::Also);
        let two = marked(&files);
        assert_eq!(two.len(), 2);
        files.shift = true;
        files.key(DELETE, true, b"");
        assert_eq!(note_row(&files), " Delete 2 for good? Press Delete again.");
        // With Shift let go it is another question.
        files.shift = false;
        files.key(DELETE, true, b"");
        assert!(!files.working());
        files.shift = true;
        files.key(DELETE, true, b"");
        files.key(DELETE, true, b"");
        finish(&mut files);
        files.shift = false;
        assert_eq!(note_row(&files), " 1 deleted, 1 not: not empty.");
        assert_eq!(marked(&files), ["in"], "what was not done stays marked");
        files.key(DELETE, true, b"");
        files.key(DELETE, true, b"");
        finish(&mut files);
        // In the trash whole folders too.
        files.key(KEY_T, true, b"t");
        assert_eq!(names(&files), ["in/", "0"]);
        files.ctrl = true;
        files.key(KEY_A, true, &[1]);
        files.ctrl = false;
        files.key(DELETE, true, b"");
        files.key(DELETE, true, b"");
        assert_eq!(finish(&mut files), Event::Committed);
        assert_eq!((note_row(&files).as_str(), names(&files).len()), (" 2 deleted.", 0));
        assert!(files.summary().unwrap().2 >= before);
    }

    #[test]
    fn what_is_marked_is_moved_copied_and_carried() {
        let mut files = with_many();
        files.write_file("notes/3", b"taken").unwrap();
        files.ctrl = true;
        files.key(KEY_A, true, &[1]);
        files.ctrl = false;
        files.key(KEY_C, true, b"c");
        assert_eq!(note_row(&files), " Copied 6: open a folder, press V.");
        files.key(BACKSPACE, true, b"");
        files.dir = files.entry("notes").unwrap().id().unwrap();
        files.key(KEY_V, true, b"v");
        assert_eq!(finish(&mut files), Event::Committed);
        assert_eq!(note_row(&files), " 5 copied, 1 not: name taken.");
        let mut out = [0; 1024];
        let read = |files: &mut Files<'_>, path: &str, out: &mut [u8]| files.read_file(path, out).unwrap();
        assert_eq!(read(&mut files, "notes/in/deep", &mut out), 700);
        assert_eq!((read(&mut files, "notes/3", &mut out), &out[..5]), (5, &b"taken"[..]));
        // Cut: what could not go is taken still, and goes elsewhere.
        files.go_to("many");
        for row in [2, 5, 6] {
            files.press_row(row, false, Pick::Also);
        }
        files.key(KEY_X, true, b"x");
        assert_eq!(note_row(&files), " Cut 3: open a folder, press V.");
        files.dir = files.entry("notes").unwrap().id().unwrap();
        files.remove("notes/2").unwrap();
        files.key(KEY_V, true, b"v");
        assert_eq!(finish(&mut files), Event::Committed);
        assert_eq!(note_row(&files), " 1 moved, 2 not: name taken.");
        files.dir = 0;
        files.key(KEY_V, true, b"v");
        assert_eq!(finish(&mut files), Event::Committed);
        assert!(files.exists("in/deep") && files.exists("3") && files.exists("notes/2") && !files.exists("many/2"));
        assert_eq!((files.key(KEY_V, true, b"v"), files.working()), (Event::None, false));
        // Carried by one of them, not onto one of them.
        files.go_to("many");
        assert_eq!(names(&files), ["0", "1", "4"]);
        files.make_folder("many/a").unwrap();
        files.make_folder("many/b").unwrap();
        for row in [2, 4, 5] {
            files.press_row(row, false, Pick::Also);
        }
        files.press_row(4, false, Pick::One);
        files.drag_row(2);
        assert_eq!(note_row(&files), " Moving 3: drop them on a folder.");
        files.drag_row(3);
        assert_eq!(note_row(&files), " Let go to move it into /many/b.");
        files.let_go(3);
        assert_eq!(finish(&mut files), Event::Committed);
        assert_eq!((note_row(&files).as_str(), names(&files)), (" 3 moved.", vec!["b/".to_string(), "4".into()]));
        assert!(files.exists("many/b/a") && files.exists("many/b/0") && files.exists("many/b/1"));
    }

    #[test]
    fn only_what_was_marked_is_ever_touched() {
        let mut files = with_many();
        files.ctrl = true;
        files.key(KEY_A, true, &[1]);
        files.ctrl = false;
        // Something else in the slots of marked entries, or in their place.
        files.remove("many/2").unwrap();
        files.write_file("many/new", b"mine").unwrap();
        files.rename("many/3", "many/kept").unwrap();
        files.write_file("over", b"over").unwrap();
        files.rename("over", "many/4").unwrap();
        assert_eq!(marked(&files), ["in", "0", "1"]);
        files.key(DELETE, true, b"");
        files.key(DELETE, true, b"");
        files.go_on();
        // While it goes on too.
        files.remove("many/1").unwrap();
        files.write_file("many/1", b"another").unwrap();
        assert_eq!(finish(&mut files), Event::Committed);
        assert_eq!(names(&files), ["1", "4", "kept", "new"]);
        // Found in several folders: a folder takes what is in it along.
        files.go_to("");
        files.make_folder("t").unwrap();
        files.make_folder("t/t2").unwrap();
        files.write_file("t/t2/t3", b"t").unwrap();
        files.key(F3, true, b"");
        files.key(0x17, true, b"t");
        files.key(ENTER, true, b"\r");
        files.ctrl = true;
        files.key(KEY_A, true, &[1]);
        files.ctrl = false;
        let count = marked(&files);
        assert!(count.iter().filter(|name| name.starts_with('t')).count() >= 3, "{count:?}");
        files.key(DELETE, true, b"");
        files.key(DELETE, true, b"");
        assert_eq!(finish(&mut files), Event::Committed);
        assert!(files.exists(".trash/t/t2/t3") && !note_row(&files).contains("not"), "{}", note_row(&files));
        // Escape stops it, and what is not done stays marked.
        let mut files = with_many();
        files.ctrl = true;
        files.key(KEY_A, true, &[1]);
        files.ctrl = false;
        files.key(DELETE, true, b"");
        files.key(DELETE, true, b"");
        files.go_on();
        files.go_on();
        files.key(ESCAPE, true, b"");
        assert_eq!((files.working(), marked(&files).len(), names(&files).len()), (false, 4, 4));
        // Nothing of the read-only archive can be marked.
        mount(&mut files);
        files.key(SPACE, true, b" ");
        files.ctrl = true;
        files.key(KEY_A, true, &[1]);
        files.ctrl = false;
        assert_eq!(marked(&files), ["docs", "many", "notes", "hello.txt"]);
    }

    fn ctrl(files: &mut Files<'_>, usage: u16) -> Event {
        files.ctrl = true;
        let event = files.key(usage, true, b"");
        files.ctrl = false;
        event
    }

    #[test]
    fn tabs_keep_what_each_shows() {
        let mut files = with_many();
        let mut path = [0; PATH_BYTES];
        // One alone takes no row, and is not closed.
        assert_eq!((ctrl(&mut files, KEY_W), ctrl(&mut files, TAB)), (Event::None, Event::None));
        assert_eq!(rows(&files, 50, 16)[0], " /many");
        files.key(END, true, b"");
        files.key(SPACE, true, b" ");
        assert_eq!(ctrl(&mut files, KEY_T), Event::Changed);
        assert_eq!((marked(&files).len(), files.selected), (0, 5));
        files.go_to("notes");
        files.key(KEY_S, true, b"s");
        let shown = rows(&files, 50, 16);
        assert!(shown[0].starts_with(" many") && shown[0].contains("[notes]") && shown[1] == " /notes", "{shown:?}");
        // Back and forth, each as it was left.
        assert_eq!(ctrl(&mut files, TAB), Event::Changed);
        assert_eq!((files.path(&mut path), files.selected, files.order), ("many", 5, Order::Name));
        files.shift = true;
        ctrl(&mut files, TAB);
        files.shift = false;
        assert_eq!((files.path(&mut path), files.order), ("notes", Order::Size));
        // What was cut in one goes to the other.
        ctrl(&mut files, TAB);
        files.key(KEY_X, true, b"x");
        ctrl(&mut files, TAB);
        files.key(KEY_V, true, b"v");
        assert!(files.exists("notes/4") && !files.exists("many/4"));
        // The pointer: rows are one further down, the tabs above them.
        files.col = 2;
        assert_eq!(files.press_row(0, false, Pick::One), Event::Changed);
        assert_eq!(files.path(&mut path), "many");
        files.press_row(4, false, Pick::One);
        assert_eq!(files.selected_entry().unwrap().name(), "0");
        files.col = 20;
        files.drag_row(0);
        assert_eq!(note_row(&files), " Let go to move it into /notes.");
        assert_eq!(files.let_go(0), Event::Committed);
        assert!(files.exists("notes/0"));
        files.press_row(4, false, Pick::One);
        files.col = 45;
        files.drag_row(0);
        assert_eq!((files.let_go(0), files.exists("many/1")), (Event::Changed, true), "no tab is there");
        // A folder that is gone, and another with its id: that is not shown.
        let id = files.entry("notes").unwrap().id();
        for path in ["notes/0", "notes/4", "notes/today.txt", "notes"] {
            files.remove(path).unwrap();
        }
        files.make_folder("other").unwrap();
        assert_eq!(files.entry("other").unwrap().id(), id);
        ctrl(&mut files, TAB);
        assert_eq!(files.path(&mut path), "");
        // Closed, the one beside is shown; not more than there is room for.
        ctrl(&mut files, KEY_W);
        assert_eq!((files.path(&mut path), files.above()), ("many", 0));
        let opened = (0..20).filter(|_| ctrl(&mut files, KEY_T) == Event::Changed).count();
        assert_eq!(opened, 7);
        for cols in [20, 40, 50, 120] {
            assert!(rows(&files, cols, 16).iter().all(|row| unicode_text::text_width(row) <= cols), "{cols}");
        }
        for _ in 0..7 {
            assert_eq!(ctrl(&mut files, KEY_W), Event::Changed);
        }
        assert_eq!(files.above(), 0);
        // Not while a name is typed.
        files.key(KEY_N, true, b"n");
        ctrl(&mut files, KEY_T);
        assert!(files.asking() && files.above() == 0);
    }

    #[test]
    fn a_long_list_stays_where_it_is_under_the_pointer() {
        let mut files = started();
        files.make_folder("many").unwrap();
        for at in 0..40 {
            files.write_file(&format!("many/{at:02}"), b"").unwrap();
        }
        files.go_to("many");
        let top = |files: &Files<'_>| text(files).split("\r\n").nth(2).unwrap().trim_start_matches("\x1b[7m").trim_start_matches([' ', '>']).chars().take(2).collect::<String>();
        files.scroll(20);
        // 13 rows are shown: 08 to 20.
        assert_eq!((files.selected, top(&files)), (20, "08".into()));
        files.press_row(4, false, Pick::One);
        assert_eq!((files.selected, top(&files)), (10, "08".into()));
        files.key(UP, true, b"");
        files.key(UP, true, b"");
        assert_eq!(top(&files), "08");
        files.key(UP, true, b"");
        assert_eq!((files.selected, top(&files)), (7, "07".into()));
        files.key(END, true, b"");
        assert_eq!(top(&files), "27");
        files.key(HOME, true, b"");
        assert_eq!(top(&files), "00");
        // A larger window shows more, not less than it could.
        files.key(END, true, b"");
        files.grid.1 = 60;
        assert_eq!(files.first_row(60, 40), 0);
    }

    #[test]
    fn a_search_goes_through_the_folders_below() {
        let mut files = started();
        files.make_folder("docs/old").unwrap();
        files.write_file("docs/old/today's.txt", b"x").unwrap();
        files.write_file("notes/gone today.txt", b"x").unwrap();
        files.trash("notes/gone today.txt").unwrap();
        files.key(F3, true, b"");
        answer(&mut files, "TODAY");
        // The trash is not looked through from outside it.
        assert_eq!(names(&files), ["today's.txt", "today.txt"]);
        assert!(text(&files).contains("docs/old/today's.txt") && text(&files).contains("notes/today.txt"));
        // What is in the folder shown comes first.
        files.write_file("yesterday and today", b"x").unwrap();
        assert_eq!(names(&files), ["yesterday and today", "today's.txt", "today.txt"]);
        files.remove("yesterday and today").unwrap();
        // Renamed where it is, not into the folder shown.
        files.key(F2, true, b"");
        files.key(0x04, true, b"2");
        assert_eq!(files.key(ENTER, true, b""), Event::Committed);
        assert!(files.exists("docs/old/today's.txt2"));
        // A folder that was found opens whole.
        files.key(ESCAPE, true, b"");
        files.key(F3, true, b"");
        answer(&mut files, "old");
        files.key(ENTER, true, b"");
        let mut path = [0; PATH_BYTES];
        assert_eq!((files.path(&mut path), names(&files)), ("docs/old", vec!["today's.txt2".to_string()]));
        files.key(KEY_T, true, b"");
        files.key(F3, true, b"");
        answer(&mut files, "today");
        assert_eq!(names(&files), ["gone today.txt"]);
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
        files.write_file("docs/zoo.txt", &[b'z'; 3000]).unwrap();
        files.key(ENTER, true, b"\r");
        assert_eq!(names(&files), ["keys.txt", "readme.txt", "zoo.txt"]);
        assert_eq!(files.key(KEY_S, true, b"s"), Event::Changed);
        assert_eq!(names(&files), ["zoo.txt", "keys.txt", "readme.txt"]);
        files.key(KEY_S, true, b"s");
        // Search filters the folder shown, in any case; Escape clears it.
        files.key(F3, true, b"");
        assert_eq!(answer(&mut files, "READ"), Event::Changed);
        assert_eq!(names(&files), ["readme.txt"]);
        assert!(note_row(&files).starts_with(" Search: READ"));
        assert_eq!(files.key(ESCAPE, true, b"\x1b"), Event::Changed);
        assert_eq!(names(&files), ["keys.txt", "readme.txt", "zoo.txt"]);
        assert!(text(&files).contains(&format!(" of {} KiB free, RAM", RAM_BYTES / 1024)), "{}", text(&files));
        // Its row never runs into the next, however long the disk's life.
        for cols in [47, 48, 50, 80] {
            let mut shown = Vec::new();
            files.text_to(cols, 12, &mut |bytes| { shown.extend_from_slice(bytes); Some(()) }).unwrap();
            let shown = String::from_utf8(shown).unwrap();
            let line = shown.lines().nth(1).unwrap();
            assert!(line.chars().count() <= cols && line.ends_with("KiB free, RAM"), "{cols}: {line}");
        }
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
    fn a_named_folder_is_shown_and_another_name_changes_nothing() {
        let mut files = started();
        let shown = |files: &Files<'_>| { let mut out = [0; PATH_BYTES]; files.path(&mut out).to_string() };
        files.go_to("docs");
        assert_eq!((shown(&files).trim_end_matches('/'), names(&files)), ("docs", vec!["keys.txt".to_string(), "readme.txt".to_string()]));
        for wrong in ["docs/readme.txt", "nowhere", "docs/nowhere"] {
            files.go_to(wrong);
            assert_eq!(shown(&files).trim_end_matches('/'), "docs");
        }
        files.go_to("");
        assert_eq!(shown(&files), "");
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
        let list = |files: &Files, path: &str| {
            let mut names = Vec::new();
            files.folder(path, &mut |e| names.push(e.name().to_string())).map(|()| names)
        };
        assert_eq!(list(&files, "").unwrap(), ["docs", "notes", "hello.txt"]);
        assert_eq!(list(&files, "docs").unwrap().len(), 2);
        assert_eq!(list(&files, "hello.txt"), Err(Error::NotADirectory));
        assert_eq!(list(&files, "nope"), Err(Error::NotFound));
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

    thread_local! {
        /// How often a `Platter` has to be asked for blocks before they are there.
        static LATE: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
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
        fn ready(&mut self, _: u64, _: usize, spans: &wolffs::Spans<'_>) -> bool {
            let mut asked = 0;
            spans(&mut |_, count| asked += count);
            let late = asked > 0 && LATE.get() > 0;
            LATE.set(LATE.get() - usize::from(late));
            !late
        }
    }

    #[test]
    fn a_volume_that_was_cut_off_is_read_and_one_that_was_closed_is_not() {
        let disk = platter(4096);
        let raw: *mut Platter = disk;
        // SAFETY: every `Files` is gone before the next uses the disk.
        let again = || unsafe { &mut *raw };
        let mut files = started();
        assert!(files.format_disk(disk).is_ok());
        files.write_file("a.txt", &[7; 100_000]).unwrap();
        files.write_file("b.txt", b"b").unwrap();
        let first = files.entry("a.txt").unwrap().first;
        drop(files);
        // Cut off: read by itself, in steps that do not wait for the disk.
        let mut files = started();
        assert!(files.use_disk(again()).is_ok());
        assert_eq!(files.take_report(), None);
        LATE.set(3);
        let (mut waits, mut steps) = (0, 0);
        while files.take_report().inspect(|report| {
            assert_eq!(*report, Ok(wolffs::Verified { files: 2, bytes: 100_001, bad: 0 }));
        }).is_none() {
            waits += usize::from(files.step_check() == Step::Waits);
            steps += 1;
            // Left before it is done, the next start reads it again.
            if steps == 1 {
                files.close();
                assert!(!files.volume.as_ref().unwrap().closed());
            }
        }
        assert_eq!(waits, 3);
        assert!(steps > 5 && files.take_report().is_none() && files.step_check() == Step::Done);
        // Closed: nothing to read. A change, and it is not closed any more.
        files.close();
        drop(files);
        let mut files = started();
        assert!(files.use_disk(again()).is_ok());
        assert_eq!((files.step_check(), files.take_report()), (Step::Done, None));
        files.write_file("c.txt", b"c").unwrap();
        drop(files);
        // Damaged meanwhile. The person asks while it is read: both are told.
        again().ram.bytes[(first as usize + 150) * BLOCK] ^= 1;
        let mut files = started();
        assert!(files.use_disk(again()).is_ok());
        files.step_check();
        assert!(!files.checked());
        while !files.checked() {
            files.step_check();
        }
        let found = wolffs::Verified { files: 3, bytes: 100_002, bad: 1 };
        assert_eq!(files.take_report(), Some(Ok(found)));
        let mut bad = Vec::new();
        assert_eq!(files.check(&mut |path, why| bad.push((path.to_owned(), why))), Ok(found));
        assert_eq!(bad, [("a.txt".to_owned(), Error::Corrupt)]);
        files.check_kernels(&mut |_, _| panic!("none is installed")).unwrap();
        assert_eq!(files.step_check(), Step::Done);
    }

    #[test]
    fn a_disk_let_go_of_is_not_used_until_the_next_start() {
        let mut files = started();
        assert_eq!(files.eject(), Err(Error::NotFormatted));
        assert!(files.format_disk(platter(4096)).is_ok());
        files.write_file("a.txt", b"abc").unwrap();
        assert!(files.settled());
        assert_eq!(files.eject(), Ok(()));
        assert!(files.write_file("a.txt", b"x").is_err() && !files.exists("a.txt"));
        assert_eq!(files.eject(), Err(Error::NotFormatted));
        let shown = text(&files);
        assert!(shown.contains("ejected"), "{shown}");
    }

    #[test]
    fn a_key_whose_file_is_still_on_the_disk_waits_and_others_go_on() {
        let disk = platter(4096);
        let late = |times| LATE.set(times);
        let mut files = started();
        assert!(files.format_disk(disk).is_ok());
        files.write_file("a.txt", b"abc").unwrap();
        files.write_file("b.txt", b"b").unwrap();
        let shown = |files: &Files| {
            let mut out = Vec::new();
            files.text_to(60, 16, &mut |bytes| {
                out.extend_from_slice(bytes);
                Some(())
            });
            String::from_utf8(out).unwrap()
        };
        assert!(files.go_on().is_none());
        // Enter: asked once by the key and once in vain after it.
        late(2);
        assert_eq!(files.key(ENTER, true, b""), Event::Changed);
        assert!(shown(&files).contains("Reading a.txt from the disk..."));
        assert_eq!(files.key(ENTER, false, b""), Event::None);
        assert_eq!(files.key(FIRST_MODIFIER, true, b""), Event::None);
        assert!(files.go_on().is_none());
        assert_eq!(files.go_on(), Some(Event::Opened(3)));
        assert!(files.go_on().is_none() && !shown(&files).contains("Reading"));
        files.key(ESCAPE, true, b"");
        // Another key takes its place, one that does nothing too.
        for (key, event) in [(DOWN, Event::Changed), (0x3a, Event::Changed), (UP, Event::Changed)] {
            late(9);
            assert_eq!(files.key(ENTER, true, b""), Event::Changed);
            assert_eq!(files.key(key, true, b""), event);
            late(0);
            assert!(files.go_on().is_none() && !shown(&files).contains("Reading"));
        }
        // A file gone meanwhile is not opened.
        late(1);
        assert_eq!(files.key(ENTER, true, b""), Event::Changed);
        files.remove("a.txt").unwrap();
        assert_eq!(files.go_on(), Some(Event::Changed));
        assert!(files.viewing.is_none());
        // A copy and the editor wait too.
        files.make_folder("c").unwrap();
        files.select(|e| e.name() == "b.txt");
        late(1);
        assert_eq!(files.key(KEY_E, true, b""), Event::Changed);
        assert_eq!(files.go_on(), Some(Event::Edit));
        files.key(KEY_C, true, b"");
        files.select(|e| e.name() == "c");
        files.key(ENTER, true, b"");
        late(1);
        assert_eq!(files.key(KEY_V, true, b""), Event::Changed);
        assert!(!files.exists("c/b.txt"));
        assert_eq!(files.go_on(), Some(Event::Committed));
        assert!(files.exists("c/b.txt"));
    }

    #[test]
    fn a_large_file_is_copied_while_others_go_on() {
        let mut files = started();
        assert!(files.format_disk(platter(19_000)).is_ok());
        let data: Vec<u8> = (0..2_500_000u32).map(|n| (n ^ n >> 9) as u8).collect();
        files.write_file("film", &data).unwrap();
        let copied = |files: &mut Files, who| (0..100).find(|_| files.ready(who, "film", true)).expect("it ends");
        assert_eq!(copied(&mut files, BY_SHELL), 2_500_000usize.div_ceil(wolffs::CHECK_BLOCKS * BLOCK));
        assert!(files.copy_went() && !files.copy_went());
        // Who copies it in the window sees how far it is, and can stop it.
        files.make_folder("to").unwrap();
        files.select(|entry| entry.name() == "film");
        files.key(KEY_C, true, b"");
        files.select(|entry| entry.name() == "to");
        files.key(ENTER, true, b"");
        files.stop_copy();
        assert_eq!(files.key(KEY_V, true, b""), Event::Changed);
        assert!(text(&files).contains("%. Escape stops."), "{}", text(&files));
        let mut last = 0;
        while files.copied().is_some_and(|done| done < 50) {
            if files.go_on() == Some(Event::Changed) {
                let done = files.copied().unwrap();
                assert!(done > last && text(&files).contains(&format!("Copying film: {done}%")));
                last = done;
            }
        }
        files.key(ESCAPE, true, b"");
        files.forget_copy();
        files.forget_copy();
        assert!(files.copy.is_none() && !files.exists("to/film") && files.go_on().is_none());
        files.key(KEY_V, true, b"");
        while files.go_on() != Some(Event::Committed) {}
        assert!(files.exists("to/film"));
        files.remove("to/film").unwrap();
        // Another waits its turn; a name that is taken is found at the end.
        assert!(!files.ready(BY_FILES, "film", true));
        assert_eq!(files.copy_file("film", "film"), Err(Error::AlreadyExists));
        copied(&mut files, BY_FILES);
        files.copy_file("film", "copy").unwrap();
        let mut back = vec![0; data.len()];
        assert_eq!(files.read_file("copy", &mut back), Ok(data.len()));
        assert!(back == data && files.copy.is_none());
        // One nobody asks for any more is given up, and takes no room.
        let free = files.volume.as_ref().unwrap().free_blocks();
        assert!(!files.ready(BY_SHELL, "film", true));
        files.forget_copy();
        assert!(!files.ready(BY_SHELL, "film", true));
        files.forget_copy();
        assert!(files.copy.is_some());
        files.forget_copy();
        assert!(files.copy.is_none() && files.volume.as_ref().unwrap().free_blocks() == free);
        // One that does not fit, or is damaged, says so.
        files.copy_file("film", "third").unwrap();
        copied(&mut files, BY_SHELL);
        assert_eq!(files.copy_file("film", "fourth"), Err(Error::NoSpace));
        assert!(!files.exists("fourth") && files.copy.is_none());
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

    fn started_with(medium: Medium) -> Files<'static> {
        let mut files = started();
        files.set_medium(medium);
        files
    }

    /// Installed, the disk holds the volume in its data partition; the
    /// kernels beside it change without touching the person's files.
    #[test]
    fn a_volume_s_mark_changes_with_every_save_and_with_nothing_else() {
        let mut files = started();
        assert_eq!(files.disk_mark(), None);
        assert!(files.format_disk(platter(4096)).is_ok());
        let mark = files.disk_mark();
        assert!(mark.is_some() && files.disk_mark() == mark);
        assert!(files.make_folder("a").is_ok());
        assert!(files.disk_mark().is_some() && files.disk_mark() != mark);
    }

    /// What hibernation writes into (ADR-0509) belongs to neither this state
    /// of the volume nor to the one before, and all else does.
    #[test]
    fn what_the_volume_can_spare_holds_nothing_of_it() {
        assert!(matches!(started().spare(), Err("no_volume_on_a_disk")));
        let disk = platter(4096);
        let raw: *mut Platter = disk;
        let mut files = started();
        assert!(files.format_disk(disk).is_ok());
        files.make_folder("a").unwrap();
        for n in 0..6u8 {
            files.write_file(["a/0", "a/1", "a/2", "a/3", "a/4", "a/5"][usize::from(n)], &[n; 3000]).unwrap();
        }
        files.remove("a/1").unwrap();
        files.write_file("a/3", b"short").unwrap();
        let Ok(Spare { disk, free }) = files.spare() else { panic!("the volume is on a disk") };
        let (mut from, mut spared, mut runs) = (0, 0, 0);
        while let Some((first, count)) = free.next(from) {
            assert!(count != 0 && first >= from && first + count <= 4096);
            for block in first..first + count {
                disk.write(block, &[0xa5; BLOCK]).unwrap();
            }
            (from, spared, runs) = (first + count, spared + count, runs + 1);
        }
        assert!(runs > 1 && spared > 3900 && spared < 4096);
        let mark = files.disk_mark();
        // SAFETY: the test owns the leaked platter; `files` is done with it.
        let mut again = started();
        again.use_disk(unsafe { &mut *raw }).ok().unwrap();
        assert!(mark.is_some() && again.disk_mark() == mark);
        assert!(again.check(&mut |_, _| ()).is_ok());
        let mut out = [0; 4096];
        assert_eq!(again.read_file("a/3", &mut out), Ok(5));
        assert_eq!((again.read_file("a/5", &mut out), out[2999]), (Ok(3000), 5));
        // The state before the last change can still be mounted: its first
        // directory block was not written over.
        let before = Volume::mount_previous_into(&mut again.next, &mut again.disk, &mut again.scratch);
        assert!(before.is_ok() && again.next.as_ref().is_some_and(|volume| volume.verify(&mut again.disk, &mut again.scratch, |_, _| panic!("a file was written over")).is_ok()));
    }

    #[test]
    fn an_installed_disk_keeps_files_across_an_update_and_a_rollback() {
        let mut stages = vec![0u8; 2000];
        stages[510..512].copy_from_slice(&[0x55, 0xaa]);
        let stages: &'static [u8] = stages.leak();
        let start = |keys: u8| -> &'static [u8] {
            let mut start = vec![0; 1024];
            start[..4].copy_from_slice(b"\x7fELF");
            start[512..528].copy_from_slice(system_disk::KEYS_MAGIC);
            start[528] = keys;
            start.leak()
        };
        // A bootloader that takes the digest of its configuration.
        let uefi: &'static [u8] = [&b"MZ++CONFIG_B2SUM_SIGNATURE++"[..], &[b'0'; 128]].concat().leak();
        // Keys of this test: 0 takes any kernel, others none but "signed" ones.
        let accepts: Accepts = |keys, _, _, signature| keys[16] == 0 || signature[20] == keys[16];
        let files_of = |kernel: &'static [u8]| system_disk::Files {
            kernel, bios_sys: b"sys", bios_stages: stages, uefi, fonts: b"fonts", start: start(0), signature: b"",
        };
        let medium = |kernel: &'static [u8], slot| Medium {
            files: Some(files_of(kernel)),
            accepts,
            slot,
            seed: [3; 16],
        };
        let blocks = system_disk::MIN_BLOCKS as usize + 4000;
        let disk = platter(blocks);
        let raw: *mut Platter = disk;
        // SAFETY: the test owns the leaked platter, and each WolfFiles below
        // is done with it before the next one starts.
        let again = || unsafe { &mut *raw };
        let mut files = started();
        let Err((disk, SystemError::NoMedium)) = files.install(disk) else { panic!("no files, no installation") };
        files.set_medium(medium(b"\x7fELF one", None));
        let small = platter(4096);
        assert!(matches!(files.install(small), Err((_, SystemError::Disk(system_disk::Error::TooSmall)))));
        assert!(files.system().is_none() && !files.on_disk());
        assert!(files.install(disk).is_ok());
        assert!(files.on_disk());
        assert!(files.capacity_kib() >= 4096 && files.capacity_kib() < 6144);
        files.write_file("keep.txt", b"kept").unwrap();
        assert_eq!(files.update_system(), Err(SystemError::Disk(system_disk::Error::Same)));
        assert_eq!(files.rollback_system(), Err(SystemError::Disk(system_disk::Error::NoPrevious)));

        let mut out = [0u8; 16];
        // Started from the disk itself it mounts, and offers no update.
        let mut files = started();
        files.set_medium(medium(b"\x7fELF one", Some(Slot::A)));
        files.use_disk(again()).ok().unwrap();
        assert_eq!(files.read_file("keep.txt", &mut out), Ok(4));
        assert_eq!(files.update_system(), Err(SystemError::FromDisk));
        // It may hold a hibernated machine: who says it was started from it is
        // believed only with its identifier.
        let mut table = [0; BLOCK];
        again().read(1, &mut table).unwrap();
        let id: [u8; 16] = table[56..72].try_into().unwrap();
        const NOT: Result<(), &str> = Err("wolfos_did_not_start_from_this_disk");
        assert_eq!(files.starts_unsigned_from(Some(id)), Ok(()));
        assert_eq!((files.starts_unsigned_from(None), files.starts_unsigned_from(Some([1; 16])), started().starts_unsigned_from(Some(id))), (NOT, NOT, NOT));
        // Nor does a measurement of this start mean much: any kernel starts.
        assert_eq!(files.measured_from(Some(id), true), Err("this disk starts kernels that nobody signed"));
        // From a newer medium.
        let mut files = started();
        files.set_medium(medium(b"\x7fELF two", None));
        files.use_disk(again()).ok().unwrap();
        let state = files.update_system().unwrap();
        assert_eq!((state.active, state.previous), (Slot::B, true));
        assert_eq!(files.system(), Some(Ok(state)));
        let mut kernels = Vec::new();
        assert!(files.check(&mut |_, _| ()).is_ok());
        files.check_kernels(&mut |slot, whole| kernels.push((slot, whole))).unwrap();
        assert_eq!(kernels, [(Slot::B, true), (Slot::A, true)]);
        assert_eq!(files.rollback_system().unwrap().active, Slot::A);
        assert_eq!(files.read_file("keep.txt", &mut out), Ok(4));
        files.write_file("keep.txt", b"kept on").unwrap();
        // Only the kernel that was started from there on trial is confirmed.
        assert_eq!(files.confirm_start(), Ok(false));
        assert_eq!(files.rollback_system().unwrap().active, Slot::B);
        let mut files = started();
        files.set_medium(Medium { files: None, ..medium(b"", Some(Slot::B)) });
        files.use_disk(again()).ok().unwrap();
        assert_eq!((files.confirm_start(), files.confirm_start()), (Ok(true), Ok(false)));
        assert_eq!(files.trust_medium(), Err(SystemError::FromDisk));
        // A medium whose WolfStart has a key: what is there must be signed.
        let keyed = |kernel, signer: u8, version: u8| {
            let mut signature = vec![0; system_disk::SIGNATURE];
            signature[..5].copy_from_slice(b"WSIM\x01");
            signature[5] = version;
            signature[20] = signer;
            Medium { files: Some(system_disk::Files { start: start(7), signature: signature.leak(), ..files_of(kernel) }), ..medium(b"", None) }
        };
        let with = |medium: Medium| {
            let mut files = started();
            files.set_medium(medium);
            files.use_disk(again()).ok().unwrap();
            files
        };
        assert_eq!(with(keyed(b"\x7fELF three", 7, 1)).trust_medium(), Err(SystemError::NotSigned));
        assert_eq!(with(keyed(b"\x7fELF three", 7, 1)).update_system().unwrap().active, Slot::A);
        assert_eq!(with(medium(b"", Some(Slot::A))).confirm_start(), Ok(true));
        assert!(with(keyed(b"\x7fELF three", 7, 1)).trust_medium().is_ok());
        // From now on the disk refuses what that key did not sign, and so a
        // hibernated machine, which nobody signs.
        assert_eq!(with(medium(b"", Some(Slot::A))).starts_unsigned_from(Some(id)), Err("only_signed_kernels_start_here"));
        assert_eq!(with(medium(b"", Some(Slot::B))).starts_unsigned_from(Some(id)), NOT);
        // And what was measured on the way here tells who started it.
        let measured = |slot, started, uefi| with(medium(b"", Some(slot))).measured_from(started, uefi);
        assert_eq!((measured(Slot::A, Some(id), true), measured(Slot::A, None, true), measured(Slot::B, Some(id), true)), (Ok(()), NOT, NOT));
        assert!(measured(Slot::A, Some(id), false).unwrap_err().contains("BIOS"));
        assert_eq!(with(medium(b"\x7fELF four", None)).update_system(), Err(SystemError::NotSigned));
        assert_eq!(with(keyed(b"\x7fELF four", 8, 1)).update_system(), Err(SystemError::NotSigned));
        assert_eq!(with(keyed(b"\x7fELF four", 7, 1)).update_system().unwrap().active, Slot::B);
        assert!(matches!(started_with(keyed(b"\x7fELF four", 6, 1)).install(platter(blocks)), Err((_, SystemError::NotSigned))));
        // It is no blank disk any more, for either command.
        let mut files = started();
        files.set_medium(medium(b"\x7fELF two", None));
        assert!(matches!(files.format_disk(again()), Err((_, DiskError::NotBlank))));
        assert!(matches!(files.install(again()), Err((_, SystemError::Disk(system_disk::Error::NotBlank)))));
        files.use_disk(again()).ok().unwrap();
        assert_eq!(files.read_file("keep.txt", &mut out), Ok(7));
        assert!(system_error_name(SystemError::Disk(system_disk::Error::TooSmall)).ends_with(b"71 MiB"));
        assert_eq!((system_disk::MIN_BLOCKS * 512).div_ceil(1 << 20), 71);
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

    #[test]
    fn check_names_the_damaged_file_and_reads_the_others() {
        let bytes = Box::leak(vec![0u8; RAM_BYTES].into_boxed_slice());
        let base = bytes.as_mut_ptr();
        let mut files = Files::start(bytes);
        files.make_folder("mine").unwrap();
        files.write_file("mine/kept.txt", b"kept as written").unwrap();
        files.write_file("mine/lost.txt", b"a bit will flip here").unwrap();
        let generation = files.summary();
        let check = |files: &mut Files<'_>| {
            let mut bad = Vec::new();
            let read = files.check(&mut |path, why| bad.push((path.to_owned(), why))).unwrap();
            (read, bad)
        };
        let (whole, bad) = check(&mut files);
        assert!(whole.files > 2 && whole.bad == 0 && bad.is_empty());
        let block = files.entry("mine/lost.txt").unwrap().first as usize;
        // SAFETY: inside the leaked volume, with no reference to it in use.
        unsafe { *base.add(block * BLOCK + 3) ^= 1 };
        let (read, bad) = check(&mut files);
        assert_eq!((read.files, read.bytes, read.bad), (whole.files, whole.bytes, 1));
        assert_eq!(bad, [("mine/lost.txt".to_owned(), Error::Corrupt)]);
        assert_eq!(files.summary(), generation, "nothing is written");
    }
}
