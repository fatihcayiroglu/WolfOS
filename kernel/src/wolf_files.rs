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
use wolffs::{Disk, Entry, Error, IoError, NAME_BYTES, Volume};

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

/// What a key did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    None,
    /// The selection moved, a folder opened or closed, or a file closed.
    Changed,
    /// A file was read and checked: its size.
    Opened(usize),
    /// A file could not be read.
    Failed(Error),
}

const UP: u16 = 0x52;
const DOWN: u16 = 0x51;
const ENTER: u16 = 0x28;
const KEYPAD_ENTER: u16 = 0x58;
const BACKSPACE: u16 = 0x2a;
const ESCAPE: u16 = 0x29;

pub struct Files<'a> {
    disk: RamDisk<'a>,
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
}

impl<'a> Files<'a> {
    /// Format the RAM disk with WolfFS, mount it and write `SEED`, each
    /// step a WolfFS transaction. A failure leaves WolfFiles showing why.
    pub fn start(bytes: &'a mut [u8]) -> Self {
        let mut files = Self {
            disk: RamDisk::new(bytes),
            scratch: [0; BLOCK],
            volume: None,
            error: None,
            dir: 0,
            selected: 0,
            view: [0; VIEW_BYTES],
            viewing: None,
        };
        if let Err(error) = files.seed() {
            files.volume = None;
            files.error = Some(error);
        }
        files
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
        self.disk.bytes
    }

    /// Back to the root, first entry selected, no file shown: how
    /// WolfFiles opens after it was closed.
    pub fn home(&mut self) {
        self.dir = 0;
        self.selected = 0;
        self.viewing = None;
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
        for entry in volume.children(self.dir) {
            if n == MAX_LIST {
                break;
            }
            out[n] = Some(entry);
            n += 1;
        }
        out[..n].sort_unstable_by(|a, b| {
            let (a, b) = (a.as_ref().unwrap(), b.as_ref().unwrap());
            b.is_dir().cmp(&a.is_dir()).then_with(|| a.name().cmp(b.name()))
        });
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
    pub fn key(&mut self, usage: u16, down: bool) -> Event {
        if !down || self.volume.is_none() {
            return Event::None;
        }
        let mut list = [None; MAX_LIST];
        let count = self.listing(&mut list);
        match usage {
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
        w.put(b" KiB free")?;
        let room = rows.saturating_sub(2);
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
        Some(w.n)
    }
}

/// A short name for a WolfFS error, for the window and the serial log.
pub const fn error_name(error: Error) -> &'static [u8] {
    match error {
        Error::Io => b"io",
        Error::Geometry => b"geometry",
        Error::NotFormatted => b"not_formatted",
        Error::Corrupt => b"corrupt",
        Error::NotFound => b"not_found",
        Error::BufferTooSmall => b"too_large",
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
        assert_eq!(files.key(DOWN, false), Event::None);
        assert_eq!(files.key(ENTER, true), Event::Changed);
        assert_eq!(names(&files), ["keys.txt", "readme.txt"]);
        let mut path = [0u8; PATH_BYTES];
        assert_eq!(files.path(&mut path), "docs");
        assert_eq!(files.key(DOWN, true), Event::Changed);
        let readme = SEED[2].1.unwrap();
        assert_eq!(files.key(ENTER, true), Event::Opened(readme.len()));
        assert_eq!(files.viewed(), Some(readme));
        assert_eq!(files.path(&mut path), "docs/readme.txt");
        let shown = text(&files);
        assert!(shown.contains(" /docs/readme.txt"), "{shown}");
        assert!(shown.contains("\r\n WolfOS: an independent operating system"), "{shown}");
        // Up and Down don't move while a file is shown; Backspace closes it.
        assert_eq!(files.key(UP, true), Event::None);
        assert_eq!(files.key(BACKSPACE, true), Event::Changed);
        assert_eq!(files.viewed(), None);
        // Backspace again goes up, selecting the folder we left.
        assert_eq!(files.key(BACKSPACE, true), Event::Changed);
        assert_eq!(files.path(&mut path), "");
        assert!(text(&files).contains("\x1b[7m > docs/"));
        // At the root, Backspace does nothing; Up wraps to the last entry.
        assert_eq!(files.key(BACKSPACE, true), Event::None);
        assert_eq!(files.key(UP, true), Event::Changed);
        assert_eq!(files.key(ENTER, true), Event::Opened(19));
        assert_eq!(files.key(ESCAPE, true), Event::Changed);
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

    #[test]
    fn a_corrupted_file_is_refused_not_shown() {
        let mut files = started();
        // Flip one byte of hello.txt's contents on the disk itself.
        let entry = files.volume.as_ref().unwrap().find("hello.txt").unwrap();
        files.disk_bytes()[entry.first as usize * BLOCK] ^= 0x20;
        files.key(UP, true);
        assert_eq!(files.key(ENTER, true), Event::Failed(Error::Corrupt));
        assert_eq!(files.viewed(), None);
    }

    #[test]
    fn a_disk_too_small_shows_why() {
        let disk: &'static mut [u8] = Box::leak(vec![0u8; BLOCK * 2].into_boxed_slice());
        let mut files = Files::start(disk);
        assert!(files.error().is_some());
        assert_eq!(files.summary(), None);
        assert_eq!(files.key(ENTER, true), Event::None);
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
}
