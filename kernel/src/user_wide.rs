//! The wide windows of a program that loads others (ADR-0574): up to 512 GiB of
//! addresses each, of which any page may be mapped and all the others cost
//! nothing.
//!
//! Programs for other systems set addresses aside by the hundred megabytes and
//! use little of them: a garbage collector's heap, a compiler's code. The
//! windows of `user_heap` hold what a process has; here it says itself where.
//! Which addresses are taken is its own business.
//!
//! - A window is one entry of the root table. The tables under it are made
//!   with the first page that needs them, and a page table goes back with its
//!   last page.
//! - There is one for whatever a program wants ([`Wide::new`]), and one behind
//!   the low window ([`Wide::behind`]), in the root entry that is that one's:
//!   what programs expect at an address of their choice is mostly there.
//! - Pages are as in `user_heap`: fresh, zeroed, never written and run at once.
//!   One may also be kept with no access at all.
//! - Every table and page counts against the process's quota.
//! - Which frame is behind an entry is kept beside the tables, in frames no
//!   table names, and never read back from the tables.

#[cfg(test)]
#[path = "user_heap.rs"]
mod user_heap;

#[cfg(not(test))]
use crate::user_heap;
use user_heap::{Fail, Frames, MAX_MAP, PROT_EXEC, PROT_READ, PROT_WRITE};

const ENTRIES: usize = 512;
const PAGE: u64 = 4096;
const PRESENT: u64 = 1;
const WRITE: u64 = 2;
const USER: u64 = 4;
const NX: u64 = 1 << 63;

/// What a root entry spans. Images are in the one before `ROOT_INDEX`.
const SPAN: u64 = 1 << 39;
const ROOT_INDEX: usize = 2;
pub const FROM: u64 = ROOT_INDEX as u64 * SPAN;
/// The low window is in the first GiB of the first entry; this is behind it.
const BEHIND: u64 = 1 << 30;
const PAGES: u64 = SPAN / PAGE;

/// The table the root names, and three lists beside it, one entry for each GiB:
/// the directory's frame, its list of page tables, and its list of records.
#[derive(Clone, Copy, Default)]
struct Top {
    table: u64,
    directories: u64,
    tables: u64,
    records: u64,
}

pub struct Wide {
    root: u64,
    /// The first address of its root entry, and the first page that is its own.
    from: u64,
    first: u64,
    /// The table that entry names, if it is another's; 0: it is its own.
    lent: u64,
    top: Top,
    /// Frames it holds: its pages, tables and records.
    held: usize,
    beside: usize,
    quota: usize,
}

/// Where a page is: its GiB, its table there and its entry in that.
const fn place(page: u64) -> (usize, usize, usize) {
    ((page >> 18) as usize, (page >> 9) as usize % ENTRIES, page as usize % ENTRIES)
}

impl Wide {
    pub const fn new(root: u64, quota: usize) -> Self {
        let top = Top { table: 0, directories: 0, tables: 0, records: 0 };
        Self { root, from: FROM, first: 0, lent: 0, top, held: 0, beside: 0, quota }
    }
    /// The one behind the low window, of whose table it uses all entries but
    /// the first.
    pub const fn behind(quota: usize) -> Self {
        let mut wide = Self::new(0, quota);
        (wide.from, wide.first) = (0, BEHIND / PAGE);
        wide
    }
    pub const fn holds(addr: u64) -> bool {
        addr >= FROM && addr < FROM + SPAN
    }
    pub const fn is_behind(addr: u64) -> bool {
        addr >= BEHIND && addr < SPAN
    }
    /// The low window's table is there now, for as long as this has pages.
    pub fn lend(&mut self, table: u64) {
        self.lent = table;
    }
    /// Frames it holds: pages, tables and what is kept beside them.
    pub fn held(&self) -> usize {
        self.held
    }
    /// How many pages the process has elsewhere: they count too.
    pub fn count_beside(&mut self, beside: usize) {
        self.beside = beside;
    }

    /// `count` zeroed frames within the quota, or none of them.
    fn take<const N: usize>(&mut self, frames: &mut dyn Frames) -> Result<[u64; N], Fail> {
        if self.held + self.beside + N > self.quota {
            return Err(Fail::NoMemory);
        }
        let mut got = [0; N];
        for n in 0..N {
            let Some(frame) = frames.allocate() else {
                got[..n].iter().for_each(|&frame| frames.free(frame));
                return Err(Fail::NoMemory);
            };
            got[n] = frame;
        }
        self.held += N;
        Ok(got)
    }

    /// The page table of a page and its record, if there is one.
    fn table(&self, frames: &mut dyn Frames, page: u64) -> Option<(u64, u64)> {
        let (gib, table, _) = place(page);
        if self.top.table == 0 || frames.read(self.top.directories, gib) == 0 {
            return None;
        }
        let (tables, records) = (frames.read(self.top.tables, gib), frames.read(self.top.records, gib));
        Some((frames.read(tables, table), frames.read(records, table))).filter(|&(table, _)| table != 0)
    }
    /// The same, made if it is not there.
    fn make_table(&mut self, frames: &mut dyn Frames, page: u64) -> Result<(u64, u64), Fail> {
        if let Some(found) = self.table(frames, page) {
            return Ok(found);
        }
        if self.top.table == 0 && self.from == 0 {
            if self.lent == 0 {
                return Err(Fail::Busy);
            }
            let [directories, tables, records] = self.take(frames)?;
            self.top = Top { table: self.lent, directories, tables, records };
        }
        if self.top.table == 0 {
            if frames.read(self.root, ROOT_INDEX) != 0 {
                return Err(Fail::Busy);
            }
            let [table, directories, tables, records] = self.take(frames)?;
            self.top = Top { table, directories, tables, records };
            frames.write(self.root, ROOT_INDEX, table | PRESENT | WRITE | USER);
        }
        let (gib, table, _) = place(page);
        if frames.read(self.top.directories, gib) == 0 {
            let [directory, tables, records] = self.take(frames)?;
            frames.write(self.top.directories, gib, directory);
            frames.write(self.top.tables, gib, tables);
            frames.write(self.top.records, gib, records);
            frames.write(self.top.table, gib, directory | PRESENT | WRITE | USER);
        }
        let [frame, record] = self.take(frames)?;
        let lists = [self.top.directories, self.top.tables, self.top.records].map(|list| frames.read(list, gib));
        frames.write(lists[1], table, frame);
        frames.write(lists[2], table, record);
        frames.write(lists[0], table, frame | PRESENT | WRITE | USER);
        Ok((frame, record))
    }
    /// A page table without a page goes back.
    fn drop_empty(&mut self, frames: &mut dyn Frames, page: u64) {
        let Some((frame, record)) = self.table(frames, page) else { return };
        if (0..ENTRIES).any(|n| frames.read(record, n) != 0) {
            return;
        }
        let (gib, table, _) = place(page);
        for list in [self.top.directories, self.top.tables, self.top.records] {
            let list = frames.read(list, gib);
            frames.write(list, table, 0);
        }
        frames.free(frame);
        frames.free(record);
        self.held -= 2;
    }

    /// The first page and how many, if all are in the window.
    fn range(&self, addr: u64, count: u64) -> Result<u64, Fail> {
        let offset = addr.checked_sub(self.from).filter(|offset| offset % PAGE == 0).ok_or(Fail::Invalid)?;
        let first = offset / PAGE;
        if count == 0 || first < self.first || first >= PAGES || count > PAGES - first {
            return Err(Fail::Invalid);
        }
        Ok(first)
    }

    /// Map `count` fresh zeroed pages at `addr`, none of which may be there:
    /// `addr`.
    pub fn map_at(&mut self, frames: &mut dyn Frames, addr: u64, count: u64, prot: u64) -> Result<u64, Fail> {
        let leaf = leaf(prot).filter(|_| prot & PROT_EXEC == 0).ok_or(Fail::Invalid)?;
        let first = self.range(addr, count)?;
        if count > MAX_MAP as u64 {
            return Err(Fail::Invalid);
        }
        if self.held + self.beside + count as usize > self.quota {
            return Err(Fail::NoMemory);
        }
        if (first..first + count).any(|page| self.record(frames, page) != 0) {
            return Err(Fail::Invalid);
        }
        for page in first..first + count {
            let done = self.make_table(frames, page).and_then(|to| Ok((to, self.take::<1>(frames)?)));
            let ((table, record), [frame]) = match done {
                Ok(done) => done,
                Err(why) => {
                    // This call's pages go; what was there before stays.
                    self.unmap_pages(frames, first, page - first + 1);
                    return Err(why);
                }
            };
            frames.write(record, place(page).2, frame);
            frames.write(table, place(page).2, frame | leaf);
        }
        Ok(addr)
    }

    /// The frame recorded for a page, 0 for none.
    fn record(&self, frames: &mut dyn Frames, page: u64) -> u64 {
        self.table(frames, page).map_or(0, |(_, record)| frames.read(record, place(page).2))
    }

    /// Take out the pages among `count` from `addr` that are there.
    pub fn unmap(&mut self, frames: &mut dyn Frames, addr: u64, count: u64) -> Result<(), Fail> {
        let first = self.range(addr, count)?;
        self.unmap_pages(frames, first, count);
        Ok(())
    }
    fn unmap_pages(&mut self, frames: &mut dyn Frames, first: u64, count: u64) {
        let end = first + count;
        let mut at = first;
        while at < end && self.top.table != 0 {
            let gib = place(at).0;
            if frames.read(self.top.directories, gib) == 0 {
                at = (gib as u64 + 1) << 18;
                continue;
            }
            let next = (at / ENTRIES as u64 + 1) * ENTRIES as u64;
            if let Some((table, record)) = self.table(frames, at) {
                for entry in at..next.min(end) {
                    let entry = place(entry).2;
                    let frame = frames.read(record, entry);
                    if frame != 0 {
                        frames.write(table, entry, 0);
                        frames.write(record, entry, 0);
                        frames.free(frame);
                        self.held -= 1;
                    }
                }
                self.drop_empty(frames, at);
            }
            at = next;
        }
    }

    /// Give `count` pages from `addr`, all of which have to be there, the
    /// protection `prot`; 0 is none: they stay as they are, and nobody can.
    pub fn protect(&mut self, frames: &mut dyn Frames, addr: u64, count: u64, prot: u64) -> Result<(), Fail> {
        let leaf = if prot == 0 { None } else { Some(leaf(prot).ok_or(Fail::Invalid)?) };
        let first = self.range(addr, count)?;
        if !(first..first + count).all(|page| self.record(frames, page) != 0) {
            return Err(Fail::Invalid);
        }
        for page in first..first + count {
            let Some((table, record)) = self.table(frames, page) else { return Err(Fail::Invalid) };
            let entry = place(page).2;
            let frame = frames.read(record, entry);
            frames.write(table, entry, leaf.map_or(0, |leaf| frame | leaf));
        }
        Ok(())
    }

    /// The frame an address of the program's is in, which it may read, or write.
    pub fn frame(&self, frames: &mut dyn Frames, addr: u64, writes: bool) -> Option<u64> {
        let page = addr.checked_sub(self.from)? / PAGE;
        let (table, record) = self.table(frames, page).filter(|_| page >= self.first && page < PAGES)?;
        let entry = frames.read(table, place(page).2);
        let wanted = PRESENT | USER | if writes { WRITE } else { 0 };
        (entry & wanted == wanted).then(|| frames.read(record, place(page).2)).filter(|&frame| frame != 0)
    }

    /// The process ended: everything goes back. How many frames.
    pub fn release(&mut self, frames: &mut dyn Frames) -> usize {
        if self.top.table == 0 {
            return 0;
        }
        let held = self.held;
        self.unmap_pages(frames, 0, PAGES);
        for gib in 0..ENTRIES {
            if frames.read(self.top.directories, gib) != 0 {
                frames.write(self.top.table, gib, 0);
            }
            for list in [self.top.directories, self.top.tables, self.top.records] {
                let frame = frames.read(list, gib);
                if frame != 0 {
                    frames.free(frame);
                    self.held -= 1;
                }
            }
        }
        if self.from != 0 {
            frames.write(self.root, ROOT_INDEX, 0);
            frames.free(self.top.table);
            self.held -= 1;
        }
        for frame in [self.top.directories, self.top.tables, self.top.records] {
            frames.free(frame);
            self.held -= 1;
        }
        self.top = Top::default();
        held
    }
}

fn leaf(prot: u64) -> Option<u64> {
    const WRITTEN: u64 = PROT_READ | PROT_WRITE;
    const RUN: u64 = PROT_READ | PROT_EXEC;
    match prot {
        PROT_READ => Some(PRESENT | USER | NX),
        WRITTEN => Some(PRESENT | USER | WRITE | NX),
        RUN => Some(PRESENT | USER),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    /// Frames, and what is written in those that are taken.
    struct Memory {
        next: u64,
        free: Vec<u64>,
        live: BTreeSet<u64>,
        words: BTreeMap<(u64, usize), u64>,
        limit: usize,
    }
    impl Frames for Memory {
        fn allocate(&mut self) -> Option<u64> {
            if self.live.len() >= self.limit {
                return None;
            }
            let frame = self.free.pop().unwrap_or_else(|| {
                self.next += PAGE;
                self.next
            });
            assert!(self.live.insert(frame));
            Some(frame)
        }
        fn free(&mut self, frame: u64) {
            assert!(self.live.remove(&frame), "freed twice, or never taken");
            self.words.retain(|(table, _), _| *table != frame);
            self.free.push(frame);
        }
        fn read(&mut self, table: u64, index: usize) -> u64 {
            assert!(table == ROOT || self.live.contains(&table), "a table that is gone");
            self.words.get(&(table, index)).copied().unwrap_or(0)
        }
        fn write(&mut self, table: u64, index: usize, entry: u64) {
            assert!(table == ROOT || self.live.contains(&table));
            self.words.insert((table, index), entry);
        }
    }
    const ROOT: u64 = 0x1000;
    const BOTH: u64 = PROT_READ | PROT_WRITE;
    fn memory(limit: usize) -> Memory {
        Memory { next: 0x10_0000, free: Vec::new(), live: BTreeSet::new(), words: BTreeMap::new(), limit }
    }
    /// How many pages are recorded.
    fn mapped(wide: &Wide, m: &mut Memory) -> usize {
        let lists = |m: &mut Memory, list: u64| if list == 0 { Vec::new() } else { (0..ENTRIES).map(|n| m.read(list, n)).filter(|&f| f != 0).collect() };
        let records: Vec<u64> = lists(m, wide.top.records).into_iter().flat_map(|list| lists(m, list)).collect();
        records.into_iter().map(|record| lists(m, record).len()).sum()
    }
    /// As the processor walks: the leaf of an address, every table above it
    /// being there.
    fn walked(m: &mut Memory, addr: u64) -> u64 {
        let mut table = ROOT;
        for shift in [39, 30, 21] {
            let entry = m.read(table, (addr >> shift) as usize % ENTRIES);
            if entry == 0 {
                return 0;
            }
            assert_eq!(entry & 0xfff, PRESENT | WRITE | USER);
            table = entry & !0xfff;
        }
        m.read(table, (addr >> 12) as usize % ENTRIES)
    }

    #[test]
    fn pages_far_apart_cost_only_what_they_need() {
        let mut m = memory(1000);
        let mut wide = Wide::new(ROOT, 1000);
        assert_eq!((wide.held(), wide.release(&mut m)), (0, 0));
        assert_eq!(wide.frame(&mut m, FROM, false), None);
        let far = FROM + SPAN - PAGE;
        assert_eq!(wide.map_at(&mut m, FROM, 2, BOTH), Ok(FROM));
        assert_eq!(wide.held(), 4 + 3 + 2 + 2);
        assert_eq!(wide.map_at(&mut m, far, 1, PROT_READ), Ok(far));
        assert_eq!((wide.held(), mapped(&wide, &mut m)), (4 + 2 * (3 + 2) + 3, 3));
        assert_eq!(m.live.len(), wide.held());
        assert_eq!(walked(&mut m, FROM) & !0x000f_ffff_ffff_f000, PRESENT | USER | WRITE | NX);
        assert_eq!(walked(&mut m, far) & !0x000f_ffff_ffff_f000, PRESENT | USER | NX);
        assert_eq!(walked(&mut m, FROM + 2 * PAGE), 0);
        // What is recorded is what the processor finds.
        let frame = wide.frame(&mut m, FROM + PAGE + 7, true).unwrap();
        assert_eq!(walked(&mut m, FROM + PAGE) & 0x000f_ffff_ffff_f000, frame);
        assert!(wide.frame(&mut m, far, false).is_some() && wide.frame(&mut m, far, true).is_none());
        assert_eq!(wide.frame(&mut m, FROM + 2 * PAGE, false), None);
        // The table goes with its last page.
        wide.unmap(&mut m, far - 100 * PAGE, 101).unwrap();
        assert_eq!((wide.held(), walked(&mut m, far)), (4 + 2 * 3 + 2 + 2, 0));
        assert_eq!(wide.release(&mut m), 14);
        assert_eq!((m.live.len(), wide.held(), mapped(&wide, &mut m), m.read(ROOT, ROOT_INDEX)), (0, 0, 0, 0));
    }

    #[test]
    fn what_a_page_may_be_is_as_in_the_other_windows() {
        let mut m = memory(100);
        let mut wide = Wide::new(ROOT, 100);
        for prot in [0, PROT_WRITE, PROT_EXEC, PROT_READ | PROT_EXEC, 7, 8] {
            assert_eq!(wide.map_at(&mut m, FROM, 1, prot), Err(Fail::Invalid));
        }
        assert_eq!(m.live.len(), 0);
        wide.map_at(&mut m, FROM, 3, BOTH).unwrap();
        for prot in [PROT_WRITE, PROT_EXEC, PROT_WRITE | PROT_EXEC, 7, 8] {
            assert_eq!(wide.protect(&mut m, FROM, 1, prot), Err(Fail::Invalid));
        }
        let frame = wide.frame(&mut m, FROM, true).unwrap();
        wide.protect(&mut m, FROM, 1, PROT_READ | PROT_EXEC).unwrap();
        assert_eq!(walked(&mut m, FROM), frame | PRESENT | USER);
        assert_eq!(wide.frame(&mut m, FROM, true), None);
        // No access: nobody gets at it, and it is the same page after.
        wide.protect(&mut m, FROM, 1, 0).unwrap();
        assert_eq!((walked(&mut m, FROM), wide.frame(&mut m, FROM, false)), (0, None));
        assert_eq!(wide.map_at(&mut m, FROM, 1, BOTH), Err(Fail::Invalid), "it is taken");
        wide.protect(&mut m, FROM, 1, BOTH).unwrap();
        assert_eq!(wide.frame(&mut m, FROM, true), Some(frame));
        assert_eq!(wide.protect(&mut m, FROM, 4, PROT_READ), Err(Fail::Invalid), "one is not there");
        assert!(wide.frame(&mut m, FROM, true).is_some(), "and none was changed");
        assert_eq!(wide.release(&mut m), 4 + 3 + 2 + 3);
        assert_eq!(m.live.len(), 0);
    }

    #[test]
    fn only_addresses_of_the_window_and_no_more_than_the_quota() {
        let mut m = memory(1000);
        let mut wide = Wide::new(ROOT, 20);
        for (addr, count) in [(FROM - PAGE, 1), (FROM + 1, 1), (FROM, 0), (FROM, MAX_MAP as u64 + 1), (FROM + SPAN, 1), (FROM + SPAN - PAGE, 2), (u64::MAX - 4095, 1), (0, 1)] {
            assert_eq!(wide.map_at(&mut m, addr, count, BOTH), Err(Fail::Invalid), "{addr:#x} {count}");
        }
        for (addr, count) in [(FROM - PAGE, 1), (FROM, 0), (FROM, PAGES + 1), (FROM, u64::MAX), (FROM + SPAN, 1)] {
            assert_eq!(wide.unmap(&mut m, addr, count), Err(Fail::Invalid));
            assert_eq!(wide.protect(&mut m, addr, count, BOTH), Err(Fail::Invalid));
        }
        // 9 frames of tables leave room for 11 pages.
        assert_eq!(wide.map_at(&mut m, FROM, 12, BOTH), Err(Fail::NoMemory));
        assert_eq!(mapped(&wide, &mut m), 0);
        wide.map_at(&mut m, FROM, 11, BOTH).unwrap();
        assert_eq!(wide.map_at(&mut m, FROM + 11 * PAGE, 1, BOTH), Err(Fail::NoMemory));
        wide.unmap(&mut m, FROM, 11).unwrap();
        wide.count_beside(12);
        assert_eq!(wide.map_at(&mut m, FROM, 1, BOTH), Err(Fail::NoMemory), "the other windows count");
        wide.release(&mut m);
        assert_eq!(m.live.len(), 0);
    }

    #[test]
    fn behind_the_low_window_its_table_is_used_and_stays() {
        let mut m = memory(1000);
        let mut low = user_heap::Low::new(ROOT, 1000);
        let mut wide = Wide::behind(1000);
        let at = 0x7ffe_0000;
        assert!(Wide::is_behind(at) && !Wide::holds(at) && !Wide::is_behind(BEHIND - 1));
        assert_eq!(wide.map_at(&mut m, at, 1, BOTH), Err(Fail::Busy), "it has no table yet");
        low.map_at(&mut m, user_heap::LOW, 1, BOTH).unwrap();
        let before = m.live.len();
        wide.lend(low.table(&mut m).unwrap());
        for addr in [at, BEHIND, SPAN - PAGE] {
            assert_eq!(wide.map_at(&mut m, addr, 1, BOTH), Ok(addr));
            let frame = wide.frame(&mut m, addr, true).unwrap();
            assert_eq!(walked(&mut m, addr) & 0x000f_ffff_ffff_f000, frame);
        }
        // The first GiB is the low window's.
        for addr in [0, user_heap::LOW, BEHIND - PAGE] {
            assert_eq!(wide.map_at(&mut m, addr, 1, BOTH), Err(Fail::Invalid));
            assert_eq!(wide.unmap(&mut m, addr, 1), Err(Fail::Invalid));
            assert_eq!(wide.frame(&mut m, addr, false), None);
        }
        wide.release(&mut m);
        assert_eq!((m.live.len(), wide.held(), walked(&mut m, at)), (before, 0, 0));
        assert_ne!(walked(&mut m, user_heap::LOW), 0);
        low.release(&mut m);
        assert_eq!(m.live.len(), 0);
    }

    #[test]
    fn a_machine_without_frames_loses_none() {
        // Whatever the frame it ends at, what was there stays and nothing is lost.
        for limit in 0..24 {
            let mut m = memory(limit);
            let mut wide = Wide::new(ROOT, 1000);
            let first = wide.map_at(&mut m, FROM, 2, BOTH).is_ok();
            assert_eq!(first, limit >= 11);
            // Over the end of a table, of a directory.
            let edge = FROM + (1 << 30) - PAGE;
            let second = wide.map_at(&mut m, edge, 2, BOTH).is_ok();
            assert_eq!(second, limit >= 11 + 2 + 3 + 2 + 2);
            assert_eq!(mapped(&wide, &mut m), if first { 2 } else { 0 } + if second { 2 } else { 0 });
            assert_eq!(m.live.len(), wide.held());
            wide.release(&mut m);
            assert_eq!(m.live.len(), 0);
        }
        // An image that uses the entry keeps it.
        let mut m = memory(100);
        m.write(ROOT, ROOT_INDEX, 5);
        assert_eq!(Wide::new(ROOT, 100).map_at(&mut m, FROM, 1, BOTH), Err(Fail::Busy));
        assert_eq!((m.live.len(), m.read(ROOT, ROOT_INDEX)), (0, 5));
    }

    #[test]
    fn any_order_of_calls_keeps_the_tables_and_the_records_alike() {
        let mut m = memory(10_000);
        let mut wide = Wide::new(ROOT, 600);
        let mut is_there = BTreeMap::new();
        let mut seed = 7u64;
        let mut random = |most: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) % most
        };
        for _ in 0..4000 {
            // Pages around the edge of a table and of a GiB.
            let page = [0, 500, 262_140][random(3) as usize] + random(24);
            let count = random(12) + 1;
            let range = page..page + count;
            let addr = FROM + page * PAGE;
            match random(3) {
                0 => {
                    let prot = [PROT_READ, BOTH][random(2) as usize];
                    let free = range.clone().all(|p| !is_there.contains_key(&p));
                    assert_eq!(wide.map_at(&mut m, addr, count, prot).is_ok(), free);
                    if free {
                        is_there.extend(range.map(|p| (p, prot)));
                    }
                }
                1 => {
                    wide.unmap(&mut m, addr, count).unwrap();
                    is_there.retain(|p, _| !range.contains(p));
                }
                _ => {
                    let prot = [0, PROT_READ, BOTH, PROT_READ | PROT_EXEC][random(4) as usize];
                    let all = range.clone().all(|p| is_there.contains_key(&p));
                    assert_eq!(wide.protect(&mut m, addr, count, prot).is_ok(), all);
                    if all {
                        is_there.extend(range.map(|p| (p, prot)));
                    }
                }
            }
            assert_eq!((mapped(&wide, &mut m), wide.held()), (is_there.len(), m.live.len()));
        }
        for page in [0, 500, 262_140].iter().flat_map(|from| *from..from + 40) {
            let addr = FROM + page * PAGE;
            let prot = is_there.get(&page).copied().unwrap_or(0);
            assert_eq!(wide.frame(&mut m, addr, false).is_some(), prot & PROT_READ != 0);
            assert_eq!(wide.frame(&mut m, addr, true).is_some(), prot & PROT_WRITE != 0);
            assert_eq!(walked(&mut m, addr) != 0, prot != 0);
        }
        wide.release(&mut m);
        assert_eq!(m.live.len(), 0);
    }
}
