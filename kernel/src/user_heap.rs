//! Memory a desktop program asks for at run time (ADR-0350): map, unmap
//! and protect pages in a heap window of its own address space.
//!
//! - The window is one page table (2 MiB) at `WINDOW_OFFSET` inside the
//!   1 GiB its image lives in, hung from the image's own page directory
//!   only if that entry is free. The image, its stack and the kernel half
//!   are never touched.
//! - Every heap page is fresh, zeroed, user, never executable (NX), and
//!   writable only while the program asks for it: W^X always holds.
//! - A region always has an unmapped guard page on each side, so running
//!   off its end faults instead of reaching the next region.
//! - A process has at most `QUOTA` pages; the frames are recorded here,
//!   not read back from the tables, and all go back when it ends.
//!
//! - Pages of a shared region (ADR-0357) may be attached into the window:
//!   they count against the quota and are guarded like any region, but
//!   they are borrowed. Only a detach takes them out, MEM_UNMAP and
//!   MEM_PROTECT refuse them, and the heap never frees their frames.
//!
//! Pure: the page tables and frames are reached through [`Frames`]. The
//! caller changes tables only while the process is not running; its next
//! CR3 load flushes every translation (PCID off, user leaves not global).

/// Pages one window holds: one page table.
pub const WINDOW_PAGES: usize = 512;
/// Where the window starts in the image's 1 GiB: page directory entry 8.
pub const WINDOW_INDEX: usize = 8;
pub const WINDOW_OFFSET: u64 = (WINDOW_INDEX as u64) << 21;
/// Pages a process may have mapped at once (256 KiB).
pub const QUOTA: usize = 64;
/// The most one call maps.
pub const MAX_MAP: usize = 32;

const PAGE: u64 = 4096;
const PRESENT: u64 = 1;
const WRITE: u64 = 2;
const USER: u64 = 4;
const NX: u64 = 1 << 63;

/// `MEM_MAP(count, prot)`: the first address of `count` fresh pages.
pub const SYS_MEM_MAP: u64 = 40;
/// `MEM_UNMAP(addr, count)`: 0.
pub const SYS_MEM_UNMAP: u64 = 41;
/// `MEM_PROTECT(addr, count, prot)`: 0.
pub const SYS_MEM_PROTECT: u64 = 42;

/// Whether `number` is one of these calls.
pub const fn is_memory_call(number: u64) -> bool {
    matches!(number, SYS_MEM_MAP..=SYS_MEM_PROTECT)
}

/// `prot` bits a program passes.
pub const PROT_READ: u64 = 1;
pub const PROT_WRITE: u64 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    /// A count, address or protection the call can't take.
    Invalid,
    /// Over the quota, no room in the window, or no free frame.
    NoMemory,
    /// The image already uses the window's page directory entry.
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

/// One process's heap.
#[derive(Clone, Copy, Debug)]
pub struct Heap {
    /// The page directory the window hangs from, and the image's 1 GiB.
    directory: u64,
    base: u64,
    /// The window's page table, once a page was mapped.
    table: u64,
    /// The frame behind each window page, 0 if none.
    pages: [u64; WINDOW_PAGES],
    /// Which window pages are borrowed from a shared region, a bit each.
    borrowed: [u64; WINDOW_PAGES / 64],
    mapped: usize,
}

impl Heap {
    /// A heap for a process whose image's page directory is `directory`
    /// and whose image starts at `image` (any address in its 1 GiB).
    pub const fn new(directory: u64, image: u64) -> Self {
        Self { directory, base: (image & !((1 << 30) - 1)) + WINDOW_OFFSET, table: 0, pages: [0; WINDOW_PAGES], borrowed: [0; WINDOW_PAGES / 64], mapped: 0 }
    }

    pub const fn mapped(&self) -> usize {
        self.mapped
    }

    /// The window's table, if there is one: the kernel's copies may walk it.
    pub const fn table(&self) -> Option<u64> {
        if self.table == 0 { None } else { Some(self.table) }
    }

    /// Whether `frame` is one of this heap's pages.
    pub fn owns(&self, frame: u64) -> bool {
        frame != 0 && self.pages.contains(&frame)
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
            self.pages[at] = frame;
            self.mapped += 1;
            frames.write(self.table, at, frame | leaf);
        }
        Ok(self.base + first as u64 * PAGE)
    }

    /// Where `count` pages fit: a free run with a free page on each side
    /// (or the window's edge), within the quota, with the window's table
    /// in place.
    fn room(&mut self, frames: &mut dyn Frames, count: usize) -> Result<usize, Fail> {
        if self.mapped + count > QUOTA {
            return Err(Fail::NoMemory);
        }
        let free = |i: usize| self.pages[i] == 0;
        let first = (0..=WINDOW_PAGES - count)
            .find(|&at| {
                (at..at + count).all(free) && (at == 0 || free(at - 1)) && (at + count == WINDOW_PAGES || free(at + count))
            })
            .ok_or(Fail::NoMemory)?;
        if self.table == 0 {
            if frames.read(self.directory, WINDOW_INDEX) != 0 {
                return Err(Fail::Busy);
            }
            let table = frames.allocate().ok_or(Fail::NoMemory)?;
            frames.write(self.directory, WINDOW_INDEX, table | PRESENT | WRITE | USER);
            self.table = table;
        }
        Ok(first)
    }

    fn is_borrowed(&self, at: usize) -> bool {
        self.borrowed[at / 64] & (1 << (at % 64)) != 0
    }

    fn set_borrowed(&mut self, at: usize, on: bool) {
        if on {
            self.borrowed[at / 64] |= 1 << (at % 64);
        } else {
            self.borrowed[at / 64] &= !(1 << (at % 64));
        }
    }

    /// Attach a shared region's `shared` frames with `prot`: their first
    /// address. The frames stay the region's; nothing here frees them.
    pub fn attach(&mut self, frames: &mut dyn Frames, shared: &[u64], prot: u64) -> Result<u64, Fail> {
        let leaf = leaf_flags(prot)?;
        let count = shared.len();
        if count == 0 || count > MAX_MAP || shared.iter().any(|&f| f == 0 || f % PAGE != 0) {
            return Err(Fail::Invalid);
        }
        let first = self.room(frames, count)?;
        for (at, &frame) in (first..first + count).zip(shared) {
            self.pages[at] = frame;
            self.set_borrowed(at, true);
            self.mapped += 1;
            frames.write(self.table, at, frame | leaf);
        }
        Ok(self.base + first as u64 * PAGE)
    }

    /// Take out `count` borrowed pages from `addr`, freeing none of them.
    pub fn detach(&mut self, frames: &mut dyn Frames, addr: u64, count: u64) -> Result<(), Fail> {
        let (first, count) = self.range(addr, count, true)?;
        self.unmap_pages(frames, first, count);
        Ok(())
    }

    /// Unmap `count` pages from `addr`; every one must be mapped.
    pub fn unmap(&mut self, frames: &mut dyn Frames, addr: u64, count: u64) -> Result<(), Fail> {
        let (first, count) = self.mapped_range(addr, count)?;
        self.unmap_pages(frames, first, count);
        Ok(())
    }

    /// Give `count` mapped pages from `addr` the protection `prot`.
    pub fn protect(&mut self, frames: &mut dyn Frames, addr: u64, count: u64, prot: u64) -> Result<(), Fail> {
        let leaf = leaf_flags(prot)?;
        let (first, count) = self.mapped_range(addr, count)?;
        for at in first..first + count {
            frames.write(self.table, at, self.pages[at] | leaf);
        }
        Ok(())
    }

    /// The process ended: every page and the table go back, and the
    /// directory entry is cleared. How many frames were freed.
    pub fn release(&mut self, frames: &mut dyn Frames) -> usize {
        let pages = self.mapped - (0..WINDOW_PAGES).filter(|&at| self.is_borrowed(at)).count();
        self.unmap_pages(frames, 0, WINDOW_PAGES);
        if self.table == 0 {
            return pages;
        }
        frames.write(self.directory, WINDOW_INDEX, 0);
        frames.free(self.table);
        self.table = 0;
        pages + 1
    }

    /// The program's own mapped pages from `addr`: never borrowed ones.
    fn mapped_range(&self, addr: u64, count: u64) -> Result<(usize, usize), Fail> {
        self.range(addr, count, false)
    }

    fn range(&self, addr: u64, count: u64, borrowed: bool) -> Result<(usize, usize), Fail> {
        let offset = addr.checked_sub(self.base).ok_or(Fail::Invalid)?;
        if offset % PAGE != 0 || count == 0 || count > WINDOW_PAGES as u64 {
            return Err(Fail::Invalid);
        }
        let first = (offset / PAGE) as usize;
        let count = count as usize;
        if first + count > WINDOW_PAGES
            || !(first..first + count).all(|at| self.pages[at] != 0 && self.is_borrowed(at) == borrowed)
        {
            return Err(Fail::Invalid);
        }
        Ok((first, count))
    }

    fn unmap_pages(&mut self, frames: &mut dyn Frames, first: usize, count: usize) {
        for at in first..first + count {
            let frame = core::mem::take(&mut self.pages[at]);
            if frame != 0 {
                frames.write(self.table, at, 0);
                if self.is_borrowed(at) {
                    self.set_borrowed(at, false);
                } else {
                    frames.free(frame);
                }
                self.mapped -= 1;
            }
        }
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
        for (name, number) in [("SYS_MEM_MAP", SYS_MEM_MAP), ("SYS_MEM_UNMAP", SYS_MEM_UNMAP), ("SYS_MEM_PROTECT", SYS_MEM_PROTECT)] {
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
        let mut heap = Heap::new(DIRECTORY, IMAGE);
        let a = heap.map(&mut m, 2, PROT_READ | PROT_WRITE).unwrap();
        assert_eq!(a, BASE);
        let table = heap.table().unwrap();
        assert_eq!(m.read(DIRECTORY, WINDOW_INDEX), table | PRESENT | WRITE | USER);
        for at in 0..2 {
            let entry = m.read(table, at);
            assert_eq!(entry & !ADDRESS, PRESENT | USER | WRITE | NX);
            assert!(heap.owns(frame_of(entry)));
        }
        // Read-only, then back.
        heap.protect(&mut m, a + PAGE, 1, PROT_READ).unwrap();
        assert_eq!(m.read(table, 1) & !ADDRESS, PRESENT | USER | NX);
        heap.protect(&mut m, a + PAGE, 1, PROT_READ | PROT_WRITE).unwrap();
        assert_eq!(m.read(table, 1) & !ADDRESS, PRESENT | USER | WRITE | NX);
        // No executable or write-only page, ever.
        for prot in [0, PROT_WRITE, 4, PROT_READ | 4, 7] {
            assert_eq!(heap.map(&mut m, 1, prot), Err(Fail::Invalid));
            assert_eq!(heap.protect(&mut m, a, 1, prot), Err(Fail::Invalid));
        }
        assert_eq!(heap.mapped(), 2);
    }

    #[test]
    fn regions_keep_a_guard_page_between_them() {
        let mut m = memory(100);
        let mut heap = Heap::new(DIRECTORY, IMAGE);
        let a = heap.map(&mut m, 3, PROT_READ | PROT_WRITE).unwrap();
        let b = heap.map(&mut m, 1, PROT_READ).unwrap();
        assert_eq!(b, a + 4 * PAGE);
        let table = heap.table().unwrap();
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
        let mut heap = Heap::new(DIRECTORY, IMAGE);
        let a = heap.map(&mut m, 2, PROT_READ | PROT_WRITE).unwrap();
        for (addr, count) in [(a + 1, 1), (a, 3), (a + 2 * PAGE, 1), (IMAGE, 1), (a, 0), (0, 1), (u64::MAX, 1)] {
            assert_eq!(heap.unmap(&mut m, addr, count), Err(Fail::Invalid), "{addr:#x} {count}");
            assert_eq!(heap.protect(&mut m, addr, count, PROT_READ), Err(Fail::Invalid));
        }
        assert_eq!(heap.map(&mut m, 0, PROT_READ), Err(Fail::Invalid));
        assert_eq!(heap.map(&mut m, MAX_MAP as u64 + 1, PROT_READ), Err(Fail::Invalid));
        heap.unmap(&mut m, a, 2).unwrap();
        assert_eq!(heap.unmap(&mut m, a, 2), Err(Fail::Invalid));
    }

    #[test]
    fn the_quota_and_running_out_of_frames_leave_nothing_behind() {
        let mut m = memory(1000);
        let mut heap = Heap::new(DIRECTORY, IMAGE);
        heap.map(&mut m, 32, PROT_READ).unwrap();
        heap.map(&mut m, 31, PROT_READ).unwrap();
        assert_eq!(heap.map(&mut m, 2, PROT_READ), Err(Fail::NoMemory));
        assert_eq!(heap.mapped(), 63);
        // The table and four pages only: the fifth page fails and the
        // call's four go back.
        let mut m = memory(5);
        let mut heap = Heap::new(DIRECTORY, IMAGE);
        assert_eq!(heap.map(&mut m, 5, PROT_READ), Err(Fail::NoMemory));
        assert_eq!(heap.mapped(), 0);
        assert_eq!(m.live.len(), 1, "only the table stays");
        assert_eq!(heap.release(&mut m), 1);
        assert!(m.live.is_empty());
    }

    #[test]
    fn borrowed_pages_are_guarded_never_freed_and_only_detached() {
        let mut m = memory(100);
        let shared = [m.allocate().unwrap(), m.allocate().unwrap()];
        let mut heap = Heap::new(DIRECTORY, IMAGE);
        let own = heap.map(&mut m, 1, PROT_READ | PROT_WRITE).unwrap();
        let at = heap.attach(&mut m, &shared, PROT_READ).unwrap();
        assert_eq!(at, own + 2 * PAGE, "a guard page between them");
        let table = heap.table().unwrap();
        assert_eq!(m.read(table, 2), shared[0] | PRESENT | USER | NX);
        assert_eq!(heap.mapped(), 3);
        // A read-only attachment can't be made writable, unmapped (which
        // would free the region's frames) or mixed with the heap's own.
        assert_eq!(heap.protect(&mut m, at, 2, PROT_READ | PROT_WRITE), Err(Fail::Invalid));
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
        assert_eq!(heap.release(&mut m), 2);
        assert_eq!(m.live, shared.to_vec());
    }

    #[test]
    fn a_used_directory_entry_is_refused_and_an_end_frees_everything() {
        let mut m = memory(100);
        m.write(DIRECTORY, WINDOW_INDEX, 0x9000 | 7);
        let mut heap = Heap::new(DIRECTORY, IMAGE);
        assert_eq!(heap.map(&mut m, 1, PROT_READ), Err(Fail::Busy));
        assert!(m.live.is_empty());
        let mut m = memory(100);
        let mut heap = Heap::new(DIRECTORY, IMAGE);
        heap.map(&mut m, 4, PROT_READ | PROT_WRITE).unwrap();
        heap.map(&mut m, 2, PROT_READ).unwrap();
        assert_eq!(heap.release(&mut m), 7);
        assert!(m.live.is_empty());
        assert_eq!(m.read(DIRECTORY, WINDOW_INDEX), 0);
        assert_eq!(heap.table(), None);
        assert_eq!(heap.release(&mut m), 0);
    }
}
