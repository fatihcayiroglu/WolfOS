//! Memory a desktop program asks for at run time (ADR-0350): map, unmap
//! and protect pages in a heap window of its own address space.
//!
//! - The window is `TABLES` page tables (2 MiB each, ADR-0456 and ADR-0561) at
//!   `WINDOW_OFFSET` inside the 1 GiB its image lives in. A table is hung
//!   from the image's own page directory when its first page is mapped,
//!   and only if that entry is free. The image, its stack and the kernel
//!   half are never touched.
//! - Every heap page is fresh, zeroed, user and writable only while the program
//!   asks for it. None is executable, but for the one program that loads others
//!   (ADR-0515), and then not writable: W^X always holds.
//! - A region always has an unmapped guard page on each side, so running
//!   off its end faults instead of reaching the next region.
//! - A process has at most a [`quota`] of pages, which grows with the machine's
//!   memory (ADR-0561). The frames are recorded beside each table, in a frame no
//!   page table names, and never read back from the tables; all go back when it
//!   ends.
//!
//! - Pages of a shared region (ADR-0357) may be attached into the window:
//!   they count against the quota and are guarded like any region, but
//!   they are borrowed. Only a detach takes them out, MEM_UNMAP and
//!   MEM_PROTECT refuse them, and the heap never frees their frames.
//!
//! Pure: the page tables and frames are reached through [`Frames`]. The
//! caller changes tables only while the process is not running; its next
//! CR3 load flushes every translation (PCID off, user leaves not global).

const ENTRIES: usize = 512;
/// Page tables of one window, and the pages they hold (512 MiB).
pub const TABLES: usize = 256;
pub const WINDOW_PAGES: usize = TABLES * ENTRIES;
/// Where the window starts in the image's 1 GiB: page directory entry 8.
pub const WINDOW_INDEX: usize = 8;
pub const WINDOW_OFFSET: u64 = (WINDOW_INDEX as u64) << 21;
/// Where the low window starts (ADR-0541): 4 MiB, where programs for Linux are
/// linked that can run nowhere else. Nothing is ever below it.
pub const LOW_INDEX: usize = 2;
pub const LOW: u64 = (LOW_INDEX as u64) << 21;
/// What one entry of a root table spans: the low window is in the first, and
/// no program's image ever is.
const SPAN: u64 = 1 << 39;
/// Pages a process may have mapped at once on the smallest machine (32 MiB).
pub const QUOTA: usize = 8192;
/// The same on a machine with so many frames: a quarter of them, and no more
/// than one window holds.
pub const fn quota(frames: usize) -> usize {
    let part = frames / 4;
    if part < QUOTA {
        QUOTA
    } else if part > WINDOW_PAGES {
        WINDOW_PAGES
    } else {
        part
    }
}
/// The most one call maps (16 MiB).
pub const MAX_MAP: usize = 4096;

const PAGE: u64 = 4096;
const PRESENT: u64 = 1;
const WRITE: u64 = 2;
const USER: u64 = 4;
const NX: u64 = 1 << 63;

/// `MEM_MAP(count, prot, at)`: the first address of `count` fresh pages; `at`
/// is 0, or where in its low window a program that loads others wants them.
pub const SYS_MEM_MAP: u64 = 40;
/// `MEM_UNMAP(addr, count)`: 0.
pub const SYS_MEM_UNMAP: u64 = 41;
/// `MEM_PROTECT(addr, count, prot)`: 0.
pub const SYS_MEM_PROTECT: u64 = 42;

/// `MEM_LIMIT(0, 0, 0)`: how many pages this process may have mapped at once.
pub const SYS_MEM_LIMIT: u64 = 103;

/// Whether `number` is one of these calls.
pub const fn is_memory_call(number: u64) -> bool {
    matches!(number, SYS_MEM_MAP..=SYS_MEM_PROTECT | SYS_MEM_LIMIT)
}

/// `prot` bits a program passes.
pub const PROT_READ: u64 = 1;
pub const PROT_WRITE: u64 = 2;
/// With PROT_READ alone, for the one program that loads others (ADR-0515).
pub const PROT_EXEC: u64 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    /// A count, address or protection the call can't take.
    Invalid,
    /// Over the quota, no room in the window, or no free frame.
    NoMemory,
    /// The image already uses one of the window's page directory entries.
    Busy,
}

/// Page-table memory and frames, as the kernel reaches them.
pub trait Frames {
    /// A zeroed frame, or none.
    fn allocate(&mut self) -> Option<u64>;
    fn free(&mut self, frame: u64);
    fn read(&mut self, table: u64, index: usize) -> u64;
    fn write(&mut self, table: u64, index: usize, entry: u64);
}

/// In a record, beside the frame: it is a shared region's.
const BORROWED: u64 = 1;
/// The frame a record names, 0 for none.
pub const fn recorded(entry: u64) -> u64 {
    entry & !(PAGE - 1)
}

/// One of the window's page tables, 0 until a page in it is mapped, and
/// the frame that records which frame is behind each of its entries.
#[derive(Clone, Copy, Debug)]
struct Table {
    frame: u64,
    record: u64,
}
impl Table {
    const NONE: Self = Self { frame: 0, record: 0 };
}

/// One process's heap.
#[derive(Clone, Copy, Debug)]
pub struct Heap {
    /// The page directory the window hangs from, and the image's 1 GiB.
    directory: u64,
    base: u64,
    tables: [Table; TABLES],
    /// How many pages of each are mapped.
    filled: [u16; TABLES],
    /// How many pages are mapped, and how many of those are borrowed from a
    /// shared region.
    mapped: usize,
    borrowed: usize,
    /// How many pages the process has in its other window: they count too.
    beside: usize,
    /// How many it may have in both.
    quota: usize,
    /// The window's first entry in the directory.
    index: usize,
}

impl Heap {
    /// A heap for a process whose image's page directory is `directory`
    /// and whose image starts at `image` (any address in its 1 GiB), which may
    /// have `quota` pages.
    pub const fn new(directory: u64, image: u64, quota: usize) -> Self {
        Self {
            directory,
            base: (image & !((1 << 30) - 1)) + WINDOW_OFFSET,
            tables: [Table::NONE; TABLES],
            filled: [0; TABLES],
            mapped: 0,
            borrowed: 0,
            beside: 0,
            quota,
            index: WINDOW_INDEX,
        }
    }

    /// How many pages are mapped, and how many the other window has.
    pub fn mapped(&self) -> usize {
        self.mapped
    }
    pub fn quota(&self) -> usize {
        self.quota
    }
    pub fn count_beside(&mut self, beside: usize) {
        self.beside = beside;
    }

    /// Frames this heap holds: its pages, its tables and their records.
    pub fn held(&self) -> usize {
        self.mapped + 2 * self.tables.iter().filter(|t| t.frame != 0).count()
    }

    /// Where the frame behind the entry at physical address `entry` is
    /// recorded, if that entry is in one of the window's tables.
    pub fn record_of(&self, entry: u64) -> Option<(u64, usize)> {
        let table = self.tables.iter().find(|t| t.frame != 0 && t.frame == entry & !(PAGE - 1))?;
        Some((table.record, (entry % PAGE / 8) as usize))
    }

    /// What is recorded for the window's page `at`: 0 if it is not mapped.
    fn record(&self, frames: &mut dyn Frames, at: usize) -> u64 {
        match self.tables[at / ENTRIES].record {
            0 => 0,
            record => frames.read(record, at % ENTRIES),
        }
    }

    /// Map `count` fresh zeroed pages with `prot`: their first address.
    pub fn map(&mut self, frames: &mut dyn Frames, count: u64, prot: u64) -> Result<u64, Fail> {
        let leaf = leaf_flags(prot)?;
        let count = usize::try_from(count).map_err(|_| Fail::Invalid)?;
        if count == 0 || count > MAX_MAP {
            return Err(Fail::Invalid);
        }
        let first = self.room(frames, count)?;
        for at in first..first + count {
            let Some(frame) = frames.allocate() else {
                // Undo this call's pages; earlier regions stay.
                self.unmap_pages(frames, first, at - first);
                return Err(Fail::NoMemory);
            };
            self.put(frames, at, frame, leaf);
        }
        Ok(self.base + first as u64 * PAGE)
    }

    /// Map `count` fresh zeroed pages at `addr` in the window, none of which
    /// may be mapped: `addr`. For the programs that load others and keep apart
    /// themselves what should be (ADR-0541): no page is left free around them.
    fn map_at(&mut self, frames: &mut dyn Frames, addr: u64, count: u64, prot: u64) -> Result<u64, Fail> {
        let leaf = leaf_flags(prot)?;
        let count = usize::try_from(count).map_err(|_| Fail::Invalid)?;
        let first = self.room_at(frames, addr, count)?;
        for at in first..first + count {
            let Some(frame) = frames.allocate() else {
                self.unmap_pages(frames, first, at - first);
                return Err(Fail::NoMemory);
            };
            self.put(frames, at, frame, leaf);
        }
        Ok(addr)
    }

    /// The first of `count` pages at `addr`, none of which is mapped, within the
    /// quota and with the tables they need in place.
    fn room_at(&mut self, frames: &mut dyn Frames, addr: u64, count: usize) -> Result<usize, Fail> {
        let offset = addr.checked_sub(self.base).filter(|offset| offset % PAGE == 0).ok_or(Fail::Invalid)?;
        let first = (offset / PAGE) as usize;
        if count == 0 || count > MAX_MAP || first >= WINDOW_PAGES || count > WINDOW_PAGES - first {
            return Err(Fail::Invalid);
        }
        if (first..first + count).any(|at| self.record(frames, at) != 0) {
            return Err(Fail::Invalid);
        }
        if self.mapped + self.beside + count > self.quota {
            return Err(Fail::NoMemory);
        }
        for i in first / ENTRIES..=(first + count - 1) / ENTRIES {
            self.add_table(frames, i)?;
        }
        Ok(first)
    }

    /// Window page `at` is what `record` says from now on.
    fn put(&mut self, frames: &mut dyn Frames, at: usize, record: u64, leaf: u64) {
        let table = self.tables[at / ENTRIES];
        frames.write(table.record, at % ENTRIES, record);
        frames.write(table.frame, at % ENTRIES, recorded(record) | leaf);
        self.filled[at / ENTRIES] += 1;
        self.mapped += 1;
    }

    /// Where `count` pages fit: a free run with a free page on each side
    /// (or the window's edge), within the quota, with the tables it needs
    /// in place.
    fn room(&mut self, frames: &mut dyn Frames, count: usize) -> Result<usize, Fail> {
        if self.mapped + self.beside + count > self.quota {
            return Err(Fail::NoMemory);
        }
        let mut first = 0;
        let mut at = 0;
        // `first..at` is free; it starts at the window or after a guard.
        while at < (first + count + 1).min(WINDOW_PAGES) {
            // A table without a page, or without a free one, at a glance.
            match self.filled[at / ENTRIES] as usize {
                0 => {
                    at = (at / ENTRIES + 1) * ENTRIES;
                    continue;
                }
                ENTRIES => {
                    at = (at / ENTRIES + 1) * ENTRIES;
                    first = at + 1;
                    continue;
                }
                _ => {}
            }
            if self.record(frames, at) != 0 {
                first = at + 2;
            }
            at += 1;
        }
        if first + count > WINDOW_PAGES {
            return Err(Fail::NoMemory);
        }
        for i in first / ENTRIES..=(first + count - 1) / ENTRIES {
            self.add_table(frames, i)?;
        }
        Ok(first)
    }

    /// Hang the window's table `i` from the directory, if it isn't yet.
    fn add_table(&mut self, frames: &mut dyn Frames, i: usize) -> Result<(), Fail> {
        if self.tables[i].frame != 0 {
            return Ok(());
        }
        if frames.read(self.directory, self.index + i) != 0 {
            return Err(Fail::Busy);
        }
        let record = frames.allocate().ok_or(Fail::NoMemory)?;
        let Some(frame) = frames.allocate() else {
            frames.free(record);
            return Err(Fail::NoMemory);
        };
        frames.write(self.directory, self.index + i, frame | PRESENT | WRITE | USER);
        self.tables[i] = Table { frame, record };
        Ok(())
    }

    /// Attach a shared region's `shared` frames with `prot`: their first
    /// address. The frames stay the region's; nothing here frees them.
    pub fn attach(&mut self, frames: &mut dyn Frames, shared: &[u64], prot: u64) -> Result<u64, Fail> {
        self.borrow(frames, shared, prot, None)
    }

    /// The same at `addr`, where the program said, or where there is room.
    fn borrow(&mut self, frames: &mut dyn Frames, shared: &[u64], prot: u64, addr: Option<u64>) -> Result<u64, Fail> {
        let leaf = leaf_flags(prot)?;
        let count = shared.len();
        if count == 0 || count > MAX_MAP || shared.iter().any(|&f| f == 0 || f % PAGE != 0) {
            return Err(Fail::Invalid);
        }
        let first = match addr {
            Some(addr) => self.room_at(frames, addr, count)?,
            None => self.room(frames, count)?,
        };
        for (at, &frame) in (first..first + count).zip(shared) {
            self.put(frames, at, frame | BORROWED, leaf);
            self.borrowed += 1;
        }
        Ok(self.base + first as u64 * PAGE)
    }

    /// Take out `count` borrowed pages from `addr`, freeing none of them.
    pub fn detach(&mut self, frames: &mut dyn Frames, addr: u64, count: u64) -> Result<(), Fail> {
        let (first, count) = self.range(frames, addr, count, true)?;
        self.unmap_pages(frames, first, count);
        Ok(())
    }

    /// Unmap `count` pages from `addr`; every one must be mapped.
    pub fn unmap(&mut self, frames: &mut dyn Frames, addr: u64, count: u64) -> Result<(), Fail> {
        let (first, count) = self.mapped_range(frames, addr, count)?;
        self.unmap_pages(frames, first, count);
        Ok(())
    }

    /// Give `count` mapped pages from `addr` the protection `prot`. A program
    /// that loads others (`run`) may have them run, and may say 0: they stay,
    /// and nobody can use them (ADR-0574).
    pub fn protect(&mut self, frames: &mut dyn Frames, addr: u64, count: u64, prot: u64, run: bool) -> Result<(), Fail> {
        let leaf = match prot {
            0 if run => None,
            p if run && p == PROT_READ | PROT_EXEC => Some(PRESENT | USER),
            _ => Some(leaf_flags(prot)?),
        };
        let (first, count) = self.mapped_range(frames, addr, count)?;
        for at in first..first + count {
            let table = self.tables[at / ENTRIES];
            let frame = recorded(frames.read(table.record, at % ENTRIES));
            frames.write(table.frame, at % ENTRIES, leaf.map_or(0, |leaf| frame | leaf));
        }
        Ok(())
    }

    /// The process ended: every page, table and record goes back, and the
    /// directory entries are cleared. How many frames were freed.
    pub fn release(&mut self, frames: &mut dyn Frames) -> usize {
        let freed = self.held() - self.borrowed;
        self.unmap_pages(frames, 0, WINDOW_PAGES);
        for (i, table) in self.tables.iter_mut().enumerate().filter(|(_, t)| t.frame != 0) {
            frames.write(self.directory, self.index + i, 0);
            frames.free(table.frame);
            frames.free(table.record);
            *table = Table::NONE;
        }
        freed
    }

    /// The program's own mapped pages from `addr`: never borrowed ones.
    fn mapped_range(&self, frames: &mut dyn Frames, addr: u64, count: u64) -> Result<(usize, usize), Fail> {
        self.range(frames, addr, count, false)
    }

    fn range(&self, frames: &mut dyn Frames, addr: u64, count: u64, borrowed: bool) -> Result<(usize, usize), Fail> {
        let offset = addr.checked_sub(self.base).ok_or(Fail::Invalid)?;
        if offset % PAGE != 0 || count == 0 || count > WINDOW_PAGES as u64 {
            return Err(Fail::Invalid);
        }
        let first = (offset / PAGE) as usize;
        let count = count as usize;
        let is_so = |record: u64| record != 0 && (record & BORROWED != 0) == borrowed;
        if first + count > WINDOW_PAGES || !(first..first + count).all(|at| is_so(self.record(frames, at))) {
            return Err(Fail::Invalid);
        }
        Ok((first, count))
    }

    fn unmap_pages(&mut self, frames: &mut dyn Frames, first: usize, count: usize) {
        for at in first..first + count {
            if self.filled[at / ENTRIES] == 0 {
                continue;
            }
            let table = self.tables[at / ENTRIES];
            let record = frames.read(table.record, at % ENTRIES);
            if record == 0 {
                continue;
            }
            frames.write(table.frame, at % ENTRIES, 0);
            frames.write(table.record, at % ENTRIES, 0);
            if record & BORROWED == 0 {
                frames.free(record);
            } else {
                self.borrowed -= 1;
            }
            self.filled[at / ENTRIES] -= 1;
            self.mapped -= 1;
        }
    }
}

/// The low window of a program that loads others (ADR-0541), with the two
/// tables between it and the process's root, which are made with its first
/// page. All its pages are where the program said.
pub struct Low {
    root: u64,
    /// The frame of the table the first root entry names; 0 until there is one.
    upper: u64,
    heap: Heap,
}

impl Low {
    pub const fn new(root: u64, quota: usize) -> Self {
        let mut heap = Heap::new(0, 0, quota);
        heap.base = LOW;
        heap.index = LOW_INDEX;
        Self { root, upper: 0, heap }
    }

    /// Whether an address is this window's to answer for.
    pub const fn holds(addr: u64) -> bool {
        addr < SPAN
    }

    pub fn heap(&mut self) -> &mut Heap {
        &mut self.heap
    }

    pub fn map_at(&mut self, frames: &mut dyn Frames, addr: u64, count: u64, prot: u64) -> Result<u64, Fail> {
        self.open(frames)?.map_at(frames, addr, count, prot)
    }

    /// The table the first root entry names, made if it is not there: what is
    /// behind this window hangs from it too (ADR-0574).
    pub fn table(&mut self, frames: &mut dyn Frames) -> Result<u64, Fail> {
        self.open(frames)?;
        Ok(self.upper)
    }

    /// As [`Heap::attach`], where the program says (ADR-0545).
    pub fn attach_at(&mut self, frames: &mut dyn Frames, addr: u64, shared: &[u64], prot: u64) -> Result<u64, Fail> {
        self.open(frames)?.borrow(frames, shared, prot, Some(addr))
    }

    /// The window, with its two tables in place.
    fn open(&mut self, frames: &mut dyn Frames) -> Result<&mut Heap, Fail> {
        if self.upper == 0 {
            if frames.read(self.root, 0) != 0 {
                return Err(Fail::Busy);
            }
            let upper = frames.allocate().ok_or(Fail::NoMemory)?;
            let Some(directory) = frames.allocate() else {
                frames.free(upper);
                return Err(Fail::NoMemory);
            };
            frames.write(upper, 0, directory | PRESENT | WRITE | USER);
            frames.write(self.root, 0, upper | PRESENT | WRITE | USER);
            self.upper = upper;
            self.heap.directory = directory;
        }
        Ok(&mut self.heap)
    }

    /// Frames this window holds, its tables too.
    pub fn held(&self) -> usize {
        self.heap.held() + if self.upper == 0 { 0 } else { 2 }
    }

    /// Whether `frame` is one of the two tables above the window's own.
    pub fn is_table(&self, frame: u64) -> bool {
        self.upper != 0 && (frame == self.upper || frame == self.heap.directory)
    }

    pub fn record_of(&self, entry: u64) -> Option<(u64, usize)> {
        self.heap.record_of(entry)
    }

    /// As [`Heap::release`], with the two tables.
    pub fn release(&mut self, frames: &mut dyn Frames) -> usize {
        let mut freed = self.heap.release(frames);
        if self.upper != 0 {
            frames.write(self.root, 0, 0);
            frames.free(self.heap.directory);
            frames.free(self.upper);
            (self.upper, self.heap.directory) = (0, 0);
            freed += 2;
        }
        freed
    }
}

/// A leaf for `prot`: readable always, writable on request, never
/// executable.
fn leaf_flags(prot: u64) -> Result<u64, Fail> {
    match prot {
        PROT_READ => Ok(PRESENT | USER | NX),
        p if p == PROT_READ | PROT_WRITE => Ok(PRESENT | USER | WRITE | NX),
        _ => Err(Fail::Invalid),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADDRESS: u64 = 0x000f_ffff_ffff_f000;

    #[test]
    fn the_memory_calls_are_the_c_sdks_numbers_and_nothing_beside_them() {
        let header = std::fs::read_to_string("user/sdk/c/wolfos.h").unwrap();
        for (name, number) in [("SYS_MEM_MAP", SYS_MEM_MAP), ("SYS_MEM_UNMAP", SYS_MEM_UNMAP), ("SYS_MEM_PROTECT", SYS_MEM_PROTECT), ("SYS_MEM_LIMIT", SYS_MEM_LIMIT)] {
            assert!(header.contains(&format!(" {name} = {number},")), "{name}");
            assert!(is_memory_call(number), "{name}");
        }
        assert!(!is_memory_call(SYS_MEM_MAP - 1) && !is_memory_call(SYS_MEM_PROTECT + 1));
    }

    /// The frame a leaf entry names.
    const fn frame_of(entry: u64) -> u64 {
        entry & ADDRESS
    }
    use std::collections::BTreeMap;

    /// Frames from 0x10_0000 up; a table is a map of written entries.
    #[derive(Default)]
    struct Memory {
        next: u64,
        free: Vec<u64>,
        live: Vec<u64>,
        tables: BTreeMap<(u64, usize), u64>,
        limit: usize,
    }

    impl Frames for Memory {
        fn allocate(&mut self) -> Option<u64> {
            if self.live.len() >= self.limit {
                return None;
            }
            let frame = self.free.pop().unwrap_or_else(|| {
                self.next += 1;
                0x10_0000 + self.next * PAGE
            });
            self.live.push(frame);
            Some(frame)
        }
        fn free(&mut self, frame: u64) {
            let at = self.live.iter().position(|&f| f == frame).expect("a live frame");
            self.live.remove(at);
            self.free.push(frame);
        }
        fn read(&mut self, table: u64, index: usize) -> u64 {
            self.tables.get(&(table, index)).copied().unwrap_or(0)
        }
        fn write(&mut self, table: u64, index: usize, entry: u64) {
            self.tables.insert((table, index), entry);
        }
    }

    const DIRECTORY: u64 = 0x3000;
    const IMAGE: u64 = 0x80_0040_1000;
    const BASE: u64 = 0x80_0000_0000 + WINDOW_OFFSET;

    fn memory(limit: usize) -> Memory {
        Memory { limit, ..Memory::default() }
    }

    #[test]
    fn pages_are_mapped_user_nx_and_writable_only_on_request() {
        let mut m = memory(100);
        let mut heap = Heap::new(DIRECTORY, IMAGE, QUOTA);
        let a = heap.map(&mut m, 2, PROT_READ | PROT_WRITE).unwrap();
        assert_eq!(a, BASE);
        let table = heap.tables[0].frame;
        assert_eq!(m.read(DIRECTORY, WINDOW_INDEX), table | PRESENT | WRITE | USER);
        for at in 0..2 {
            let entry = m.read(table, at);
            assert_eq!(entry & !ADDRESS, PRESENT | USER | WRITE | NX);
            let (record, index) = heap.record_of(table + at as u64 * 8).unwrap();
            assert_eq!(m.read(record, index), frame_of(entry));
        }
        // Read-only, then back.
        heap.protect(&mut m, a + PAGE, 1, PROT_READ, false).unwrap();
        assert_eq!(m.read(table, 1) & !ADDRESS, PRESENT | USER | NX);
        heap.protect(&mut m, a + PAGE, 1, PROT_READ | PROT_WRITE, false).unwrap();
        assert_eq!(m.read(table, 1) & !ADDRESS, PRESENT | USER | WRITE | NX);
        // Executable only for the loader, and then not writable.
        heap.protect(&mut m, a, 1, PROT_READ | PROT_EXEC, true).unwrap();
        assert_eq!(m.read(table, 0) & !ADDRESS, PRESENT | USER);
        for prot in [PROT_WRITE, PROT_EXEC, PROT_WRITE | PROT_EXEC, 7, 8 | PROT_READ | PROT_EXEC] {
            assert_eq!(heap.protect(&mut m, a, 1, prot, true), Err(Fail::Invalid));
        }
        // Nobody may use it, only for the loader too: its frame is still its own.
        let (record, index) = heap.record_of(table).unwrap();
        let frame = m.read(record, index);
        heap.protect(&mut m, a, 1, 0, true).unwrap();
        assert_eq!((m.read(table, 0), m.read(record, index), heap.mapped), (0, frame, 2));
        heap.protect(&mut m, a, 1, PROT_READ | PROT_WRITE, true).unwrap();
        assert_eq!(m.read(table, 0) & !ADDRESS, PRESENT | USER | WRITE | NX);
        // No executable or write-only page for any other, ever.
        for prot in [0, PROT_WRITE, 4, PROT_READ | 4, 7] {
            assert_eq!(heap.map(&mut m, 1, prot), Err(Fail::Invalid));
            assert_eq!(heap.protect(&mut m, a, 1, prot, false), Err(Fail::Invalid));
        }
        assert_eq!(heap.mapped, 2);
    }

    #[test]
    fn a_loader_says_where_its_low_pages_are() {
        const ROOT: u64 = 0x7000;
        let mut m = memory(100);
        let mut low = Low::new(ROOT, QUOTA);
        assert_eq!((low.held(), low.is_table(0)), (0, false));
        assert!(Low::holds(LOW) && !Low::holds(BASE));
        // Over the end of a page table, and right behind other pages.
        let at = LOW + 510 * PAGE;
        assert_eq!(low.map_at(&mut m, at, 4, PROT_READ | PROT_WRITE), Ok(at));
        assert_eq!(low.map_at(&mut m, at + 4 * PAGE, 1, PROT_READ), Ok(at + 4 * PAGE));
        // Two tables above two, two records and five pages.
        assert_eq!((low.held(), m.live.len()), (11, 11));
        // The processor's way there, from the root on.
        let upper = m.read(ROOT, 0);
        let directory = m.read(frame_of(upper), 0);
        assert_eq!([upper & !ADDRESS, directory & !ADDRESS], [PRESENT | WRITE | USER; 2]);
        assert!(low.is_table(frame_of(upper)) && low.is_table(frame_of(directory)));
        let table = frame_of(m.read(frame_of(directory), 3));
        assert_eq!(m.read(table, 1) & !ADDRESS, PRESENT | USER | WRITE | NX);
        assert_eq!(m.read(table, 2) & !ADDRESS, PRESENT | USER | NX);
        assert_eq!(low.record_of(table + 8).map(|(record, n)| m.read(record, n)), Some(frame_of(m.read(table, 1))));
        // Not where a page is, not outside, not between pages, never executable.
        let end = LOW + WINDOW_PAGES as u64 * PAGE;
        for (at, count, prot) in [(at + 3 * PAGE, 1, 1), (at - PAGE, 2, 1), (LOW + 8, 1, 1), (LOW - PAGE, 1, 1), (PAGE, 1, 1), (end, 1, 1), (end - PAGE, 2, 1),
            (LOW, 0, 1), (SPAN - PAGE, 1, 1), (LOW, u64::MAX, 1), (LOW, 1, 5), (LOW, 1, 7)] {
            assert_eq!(low.map_at(&mut m, at, count, prot), Err(Fail::Invalid), "{at:x} {count} {prot}");
        }
        assert_eq!(low.map_at(&mut m, LOW, 95, 1), Err(Fail::NoMemory), "no frames left");
        // What the other window has counts.
        low.heap().count_beside(QUOTA - 5);
        assert_eq!(low.map_at(&mut m, LOW, 1, 1), Err(Fail::NoMemory));
        assert_eq!(low.heap().mapped(), 5);
        let held = low.held();
        assert_eq!(low.release(&mut m), held);
        assert!(m.live.is_empty() && m.read(ROOT, 0) == 0 && low.held() == 0);
        // Without the frames for its tables nothing is left behind.
        let mut m = memory(1);
        assert_eq!(low.map_at(&mut m, LOW, 1, 1), Err(Fail::NoMemory));
        assert!(m.live.is_empty() && m.read(ROOT, 0) == 0);
    }

    #[test]
    fn a_loader_says_where_a_shared_region_goes() {
        let mut m = memory(100);
        let shared = [m.allocate().unwrap(), m.allocate().unwrap()];
        let mut low = Low::new(0x7000, QUOTA);
        let at = LOW + 16 * PAGE;
        assert_eq!(low.map_at(&mut m, at + 2 * PAGE, 1, PROT_READ), Ok(at + 2 * PAGE));
        assert_eq!(low.attach_at(&mut m, at, &shared, PROT_READ | PROT_WRITE), Ok(at));
        assert_eq!(low.record_of(0), None);
        // Not over anything, not outside the window, and never executable.
        for (at, prot) in [(at, 1), (at + PAGE, 1), (at - PAGE, 1), (LOW - PAGE, 1), (0, 1), (at + 1, 1), (LOW, 5)] {
            assert_eq!(low.attach_at(&mut m, at, &shared, prot), Err(Fail::Invalid), "{at:x} {prot}");
        }
        // As borrowed as anywhere else.
        assert_eq!(low.heap().unmap(&mut m, at, 2), Err(Fail::Invalid));
        assert_eq!(low.heap().mapped(), 3);
        low.heap().detach(&mut m, at, 2).unwrap();
        low.heap().count_beside(QUOTA - 2);
        assert_eq!(low.attach_at(&mut m, at, &shared, PROT_READ), Err(Fail::NoMemory));
        low.release(&mut m);
        assert_eq!(m.live.len(), 2, "the region's own frames");
    }

    #[test]
    fn regions_keep_a_guard_page_between_them() {
        let mut m = memory(100);
        let mut heap = Heap::new(DIRECTORY, IMAGE, QUOTA);
        let a = heap.map(&mut m, 3, PROT_READ | PROT_WRITE).unwrap();
        let b = heap.map(&mut m, 1, PROT_READ).unwrap();
        assert_eq!(b, a + 4 * PAGE);
        let table = heap.tables[0].frame;
        assert_eq!(m.read(table, 3), 0, "the guard page stays unmapped");
        // Freeing the first region lets a smaller one in, still guarded.
        heap.unmap(&mut m, a, 3).unwrap();
        let c = heap.map(&mut m, 2, PROT_READ).unwrap();
        assert_eq!(c, a);
        assert_eq!(m.read(table, 2), 0);
        assert_eq!(m.read(table, 3), 0);
    }

    #[test]
    fn calls_only_reach_pages_this_heap_mapped() {
        let mut m = memory(100);
        let mut heap = Heap::new(DIRECTORY, IMAGE, QUOTA);
        let a = heap.map(&mut m, 2, PROT_READ | PROT_WRITE).unwrap();
        for (addr, count) in [(a + 1, 1), (a, 3), (a + 2 * PAGE, 1), (IMAGE, 1), (a, 0), (0, 1), (u64::MAX, 1)] {
            assert_eq!(heap.unmap(&mut m, addr, count), Err(Fail::Invalid), "{addr:#x} {count}");
            assert_eq!(heap.protect(&mut m, addr, count, PROT_READ, false), Err(Fail::Invalid));
        }
        assert_eq!(heap.map(&mut m, 0, PROT_READ), Err(Fail::Invalid));
        assert_eq!(heap.map(&mut m, MAX_MAP as u64 + 1, PROT_READ), Err(Fail::Invalid));
        heap.unmap(&mut m, a, 2).unwrap();
        assert_eq!(heap.unmap(&mut m, a, 2), Err(Fail::Invalid));
    }

    #[test]
    fn the_quota_and_running_out_of_frames_leave_nothing_behind() {
        let mut m = memory(QUOTA + 100);
        let mut heap = Heap::new(DIRECTORY, IMAGE, QUOTA);
        heap.map(&mut m, MAX_MAP as u64, PROT_READ).unwrap();
        heap.map(&mut m, MAX_MAP as u64 - 1, PROT_READ).unwrap();
        assert_eq!(heap.map(&mut m, 2, PROT_READ), Err(Fail::NoMemory));
        assert_eq!(heap.mapped, QUOTA - 1);
        assert_eq!(heap.held(), m.live.len());
        // The table, its record and four pages only: the fifth page fails
        // and the call's four go back.
        let mut m = memory(6);
        let mut heap = Heap::new(DIRECTORY, IMAGE, QUOTA);
        assert_eq!(heap.map(&mut m, 5, PROT_READ), Err(Fail::NoMemory));
        assert_eq!(heap.mapped, 0);
        assert_eq!(m.live.len(), 2, "only the table and its record stay");
        assert_eq!(heap.release(&mut m), 2);
        assert!(m.live.is_empty());
        // No frame for the table itself: its record goes back at once.
        let mut m = memory(1);
        assert_eq!(heap.map(&mut m, 1, PROT_READ), Err(Fail::NoMemory));
        assert!(m.live.is_empty());
    }

    #[test]
    fn borrowed_pages_are_guarded_never_freed_and_only_detached() {
        let mut m = memory(100);
        let shared = [m.allocate().unwrap(), m.allocate().unwrap()];
        let mut heap = Heap::new(DIRECTORY, IMAGE, QUOTA);
        let own = heap.map(&mut m, 1, PROT_READ | PROT_WRITE).unwrap();
        let at = heap.attach(&mut m, &shared, PROT_READ).unwrap();
        assert_eq!(at, own + 2 * PAGE, "a guard page between them");
        let table = heap.tables[0].frame;
        assert_eq!(m.read(table, 2), shared[0] | PRESENT | USER | NX);
        assert_eq!(heap.mapped, 3);
        // A read-only attachment can't be made writable, unmapped (which
        // would free the region's frames) or mixed with the heap's own.
        assert_eq!(heap.protect(&mut m, at, 2, PROT_READ | PROT_WRITE, false), Err(Fail::Invalid));
        assert_eq!(heap.unmap(&mut m, at, 1), Err(Fail::Invalid));
        assert_eq!(heap.detach(&mut m, own, 1), Err(Fail::Invalid));
        for bad in [&[][..], &[0][..], &[shared[0] + 1][..]] {
            assert_eq!(heap.attach(&mut m, bad, PROT_READ), Err(Fail::Invalid));
        }
        heap.detach(&mut m, at, 2).unwrap();
        assert_eq!(m.read(table, 2), 0);
        assert!(m.live.contains(&shared[0]) && m.live.contains(&shared[1]), "the region keeps its frames");
        // Attached again, an end frees the heap's own page and table only.
        heap.attach(&mut m, &shared, PROT_READ | PROT_WRITE).unwrap();
        assert_eq!(heap.release(&mut m), 3);
        assert_eq!(m.live, shared.to_vec());
    }

    #[test]
    fn a_region_spans_tables_and_each_entry_answers_for_its_own_frame() {
        let mut m = memory(3000);
        let mut heap = Heap::new(DIRECTORY, IMAGE, QUOTA);
        let low = heap.map(&mut m, 500, PROT_READ).unwrap();
        let a = heap.map(&mut m, 600, PROT_READ | PROT_WRITE).unwrap();
        assert_eq!(a, low + 501 * PAGE);
        assert_eq!(heap.held(), 1100 + 2 * 3);
        assert_eq!(m.live.len(), heap.held());
        // Page 512 of the window is entry 0 of the second table.
        let second = m.read(DIRECTORY, WINDOW_INDEX + 1) & ADDRESS;
        let entry = m.read(second, 0);
        assert_eq!(entry & !ADDRESS, PRESENT | USER | WRITE | NX);
        let (record, index) = heap.record_of(second).unwrap();
        assert_eq!((m.read(record, index), index), (frame_of(entry), 0));
        assert_ne!(m.read(record, 1), frame_of(entry), "another entry's frame");
        assert_eq!(heap.record_of(record), None, "a record is no table");
        assert_eq!(heap.record_of(DIRECTORY), None);
        assert_eq!(heap.record_of(5), None, "a table never made is not at 0");
        // Part of it, across the boundary.
        heap.protect(&mut m, a + 10 * PAGE, 2, PROT_READ, false).unwrap();
        assert_eq!(m.read(second, 0) & !ADDRESS, PRESENT | USER | NX);
        heap.unmap(&mut m, a + 10 * PAGE, 2).unwrap();
        assert_eq!((m.read(second, 0), m.read(record, 0)), (0, 0));
        assert_eq!(heap.protect(&mut m, a, 600, PROT_READ, false), Err(Fail::Invalid), "a hole in it");
        assert_eq!(heap.release(&mut m), 1098 + 2 * 3);
        assert!(m.live.is_empty());
        assert!((0..TABLES).all(|i| m.read(DIRECTORY, WINDOW_INDEX + i) == 0));
    }

    #[test]
    fn the_window_is_used_to_its_last_page_and_no_further() {
        let mut m = memory(WINDOW_PAGES + 1000);
        let mut heap = Heap::new(DIRECTORY, IMAGE, WINDOW_PAGES);
        // Whole regions with a guard page after each, but for the last two places.
        let mut at = 0;
        while at < WINDOW_PAGES - 2 {
            let count = (WINDOW_PAGES - 3 - at).min(MAX_MAP);
            assert_eq!(heap.map(&mut m, count as u64, PROT_READ).unwrap(), BASE + at as u64 * PAGE);
            at += count + 1;
        }
        assert_eq!(heap.map(&mut m, 3, PROT_READ), Err(Fail::NoMemory));
        let last = BASE + (WINDOW_PAGES as u64 - 2) * PAGE;
        assert_eq!(heap.map(&mut m, 1, PROT_READ), Ok(last));
        heap.unmap(&mut m, last, 1).unwrap();
        assert_eq!(heap.map(&mut m, 2, PROT_READ), Ok(last), "to the window's edge");
        heap.release(&mut m);
        assert!(m.live.is_empty());
        // A directory entry the image uses further up stops only what
        // would need it.
        m.write(DIRECTORY, WINDOW_INDEX + 1, 0x9000 | 7);
        let a = heap.map(&mut m, 511, PROT_READ).unwrap();
        assert_eq!(heap.map(&mut m, 1, PROT_READ), Err(Fail::Busy));
        heap.unmap(&mut m, a, 511).unwrap();
        assert_eq!(heap.release(&mut m), 2);
        assert_eq!(m.read(DIRECTORY, WINDOW_INDEX + 1), 0x9000 | 7);
    }

    #[test]
    fn single_pages_are_guarded_across_tables() {
        let mut m = memory(3000);
        let mut heap = Heap::new(DIRECTORY, IMAGE, QUOTA);
        for at in 0..600 {
            assert_eq!(heap.map(&mut m, 1, PROT_READ).unwrap(), BASE + at * 2 * PAGE);
        }
        // Next to a full table no page is taken: it would touch the last one.
        let mut heap = Heap::new(DIRECTORY + PAGE, IMAGE, QUOTA);
        assert_eq!(heap.map(&mut m, 512, PROT_READ), Ok(BASE));
        assert_eq!(heap.map(&mut m, 1, PROT_READ), Ok(BASE + 513 * PAGE));
        assert_eq!(heap.map(&mut m, 512, PROT_READ), Ok(BASE + 515 * PAGE));
    }

    #[test]
    fn a_bigger_machine_gives_a_program_more() {
        assert_eq!([quota(0), quota(4 * QUOTA), quota(131_072), quota(usize::MAX)], [QUOTA, QUOTA, 32_768, WINDOW_PAGES]);
        let mut m = memory(QUOTA * 3);
        let mut heap = Heap::new(DIRECTORY, IMAGE, 2 * QUOTA);
        for _ in 0..4 {
            heap.map(&mut m, MAX_MAP as u64, PROT_READ).unwrap();
        }
        assert_eq!((heap.map(&mut m, 1, PROT_READ), heap.mapped(), heap.quota()), (Err(Fail::NoMemory), 2 * QUOTA, 2 * QUOTA));
        heap.release(&mut m);
        assert!(m.live.is_empty());
    }

    #[test]
    fn a_used_directory_entry_is_refused_and_an_end_frees_everything() {
        let mut m = memory(100);
        m.write(DIRECTORY, WINDOW_INDEX, 0x9000 | 7);
        let mut heap = Heap::new(DIRECTORY, IMAGE, QUOTA);
        assert_eq!(heap.map(&mut m, 1, PROT_READ), Err(Fail::Busy));
        assert!(m.live.is_empty());
        let mut m = memory(100);
        let mut heap = Heap::new(DIRECTORY, IMAGE, QUOTA);
        heap.map(&mut m, 4, PROT_READ | PROT_WRITE).unwrap();
        heap.map(&mut m, 2, PROT_READ).unwrap();
        assert_eq!(heap.release(&mut m), 8);
        assert!(m.live.is_empty());
        assert_eq!(m.read(DIRECTORY, WINDOW_INDEX), 0);
        assert_eq!(heap.held(), 0);
        assert_eq!(heap.release(&mut m), 0);
    }
}
