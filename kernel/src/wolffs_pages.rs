//! Long directories (ADR-0535): what is free is found from a sorted list of
//! the runs in use, a volume is checked by sorting instead of comparing each
//! entry with every other, and a directory past `LONG_FILES` entries is
//! written a page at a time.
//!
//! A paged directory is one more level: the superblock names a list with the
//! place, the checksum and the used entries of each 4 KiB page. A commit
//! writes the pages it changed and the list to free blocks, then the
//! superblock, so what was committed before stays whole as ever. A page
//! without an entry has no place.

use super::*;

/// Entries of a page, at every block size.
pub(super) const PAGE_FILES: usize = 4096 / ENTRY_BYTES;
/// The most entries a directory in one piece holds: as many as kernels from
/// ADR-0440 to ADR-0534 read.
pub(super) const LONG_FILES: usize = 1024;
/// The most a directory may have: the list of its pages is 4 KiB then, and a
/// run is told by a number of 16 bits.
pub const MOST_FILES: usize = 16384;
pub(super) const MAX_PAGES: usize = MOST_FILES / PAGE_FILES;
const LISTED: usize = 16;

/// A page as the list has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Page {
    first: u64,
    crc: u32,
    files: u32,
}

impl Page {
    pub(super) const NONE: Self = Self { first: 0, crc: 0, files: 0 };
}

/// Every run of blocks a file holds, by where it begins. A run is told by its
/// slot times four and its place there.
pub(super) struct Index<const FILES: usize> {
    runs: [[u16; RUNS_PER_RECORD]; FILES],
    len: usize,
}

impl<const FILES: usize> Index<FILES> {
    pub(super) const EMPTY: Self = Self { runs: [[0; RUNS_PER_RECORD]; FILES], len: 0 };

    fn list(&self) -> &[u16] {
        &self.runs.as_flattened()[..self.len]
    }
}

/// The runs in a slot: a file's one, or a record's three.
fn runs_in(raw: &[u8; ENTRY_BYTES]) -> [(u64, u64); RUNS_PER_RECORD] {
    match Entry::kind_of(raw) {
        2 => Entry::parse(raw).runs,
        0 if occupied(raw) => [(u64_at(raw, 40), Entry::parse(raw).count), (0, 0), (0, 0)],
        _ => [(0, 0); RUNS_PER_RECORD],
    }
}

fn run_of<const FILES: usize>(entries: &Table<FILES>, told: u16) -> (u64, u64) {
    runs_in(&entries.0[usize::from(told >> 2)])[usize::from(told & 3)]
}

/// Blocks a page takes, and the list of so many.
pub(super) const fn page_blocks(block_size: usize) -> u64 {
    (PAGE_FILES * ENTRY_BYTES / block_size) as u64
}
pub(super) const fn list_blocks(pages: usize, block_size: usize) -> u64 {
    (pages * LISTED).div_ceil(block_size) as u64
}

#[cfg(any(test, wolffs_writer))]
fn has_entries<const FILES: usize>(entries: &Table<FILES>, page: usize) -> bool {
    entries.0[page * PAGE_FILES..(page + 1) * PAGE_FILES].iter().any(occupied)
}

/// The used slots that are `wanted`, into `room`; how many.
fn gather<const FILES: usize>(entries: &Table<FILES>, room: &mut [u16], wanted: impl Fn(&[u8; ENTRY_BYTES]) -> bool) -> usize {
    let mut len = 0;
    for (slot, _) in entries.raw().iter().enumerate().filter(|(_, raw)| occupied(raw) && wanted(raw)) {
        room[len] = slot as u16;
        len += 1;
    }
    len
}

fn overlap_sorted(all: &[u16], run: impl Fn(u16) -> (u64, u64), other: (u64, u64)) -> bool {
    let at = all.partition_point(|&told| run(told).0 < other.0 + other.1);
    at != 0 && overlaps(run(all[at - 1]), other)
}

impl<const FILES: usize> VolumeOf<FILES> {
    /// Find all runs anew: the table was replaced.
    pub(super) fn index_runs(&mut self) {
        const { assert!(FILES <= MOST_FILES && RUNS_PER_RECORD == 3) };
        let (entries, index) = (&self.entries, &mut self.index);
        let all = index.runs.as_flattened_mut();
        index.len = 0;
        for (slot, raw) in entries.raw().iter().enumerate() {
            for (at, _) in runs_in(raw).iter().enumerate().filter(|(_, run)| run.1 != 0) {
                all[index.len] = (slot * 4 + at) as u16;
                index.len += 1;
            }
        }
        all[..index.len].sort_unstable_by_key(|&told| run_of(entries, told).0);
    }

    /// Set the bytes of a slot, and keep the list of runs with it.
    #[cfg(any(test, wolffs_writer))]
    pub(super) fn put_raw(&mut self, slot: usize, raw: &[u8; ENTRY_BYTES]) {
        let before = runs_in(&self.entries.0[slot]);
        let after = runs_in(raw);
        if before == after {
            self.entries.put(slot, raw);
        } else {
            for (at, run) in before.iter().enumerate().filter(|(_, run)| run.1 != 0) {
                self.drop_run((slot * 4 + at) as u16, run.0);
            }
            self.entries.put(slot, raw);
            for (at, run) in after.iter().enumerate().filter(|(_, run)| run.1 != 0) {
                self.add_run((slot * 4 + at) as u16, run.0);
            }
        }
        self.changed[slot / PAGE_FILES / 64] |= 1 << (slot / PAGE_FILES % 64);
    }

    #[cfg(any(test, wolffs_writer))]
    fn drop_run(&mut self, told: u16, first: u64) {
        let list = self.index.list();
        let from = list.partition_point(|&other| run_of(&self.entries, other).0 < first);
        // Two may begin together while a change is under way.
        if let Some(at) = list[from..].iter().position(|&other| other == told) {
            let len = self.index.len;
            self.index.runs.as_flattened_mut().copy_within(from + at + 1..len, from + at);
            self.index.len -= 1;
        }
    }

    #[cfg(any(test, wolffs_writer))]
    fn add_run(&mut self, told: u16, first: u64) {
        let at = self.index.list().partition_point(|&other| run_of(&self.entries, other).0 < first);
        let len = self.index.len;
        let all = self.index.runs.as_flattened_mut();
        all.copy_within(at..len, at + 1);
        all[at] = told;
        self.index.len += 1;
    }

    /// Whether no block is in two files.
    #[cfg(any(test, wolffs_writer))]
    pub(super) fn files_apart(&self) -> bool {
        let mut end = 0;
        self.index.list().iter().all(|&told| {
            let (first, count) = run_of(&self.entries, told);
            let apart = first >= end;
            end = first + count;
            apart
        })
    }

    /// Blocks files hold.
    #[cfg(any(test, wolffs_writer))]
    pub(super) fn held_by_files(&self) -> u64 {
        self.index.list().iter().map(|&told| run_of(&self.entries, told).1).sum()
    }

    /// The runs of the directory itself: its one piece, or the list and the
    /// pages.
    pub(super) fn own_runs(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        let pages = if self.paged { &self.pages[..] } else { &[] };
        core::iter::once((self.directory, self.directory_blocks))
            .chain(pages.iter().filter(|page| page.first != 0).map(|page| (page.first, page_blocks(self.block_size))))
    }

    /// The first run of free blocks at or after `from`, as long as it is, clear
    /// of what `more` gives, too: runs in no order.
    #[cfg(any(test, wolffs_writer))]
    pub(super) fn gap<'t, I: Iterator<Item = (u64, u64)> + 't>(&'t self, from: u64, more: impl Fn() -> I) -> Option<(u64, u64)> {
        let list = self.index.list();
        let run = |at: usize| list.get(at).map(|&told| run_of(&self.entries, told));
        let mut first = from.max(SLOTS);
        // The last that begins no later may reach over it.
        let mut at = list.partition_point(|&told| run_of(&self.entries, told).0 <= first).saturating_sub(1);
        while first < self.blocks {
            while let Some((start, length)) = run(at).filter(|run| run.0 <= first) {
                first = first.max(start + length);
                at += 1;
            }
            let mut end = run(at).map_or(self.blocks, |run| run.0).min(self.blocks);
            let mut over = None;
            for (start, length) in more() {
                if overlaps((start, length), (first, 1)) {
                    over = Some(start + length);
                    break;
                }
                if start > first {
                    end = end.min(start);
                }
            }
            match over {
                Some(after) => first = after,
                None => return (first < end).then(|| (first, end - first)),
            }
        }
        None
    }

    /// Whether every entry and every block is as a commit leaves them. The list
    /// of runs is made on the way.
    pub(super) fn consistent(&mut self) -> bool {
        if !self.entries_consistent() {
            return false;
        }
        self.index_runs();
        let run = |told: u16| run_of(&self.entries, told);
        let inside = |run: (u64, u64)| run.0 >= SLOTS && run.0.checked_add(run.1).is_some_and(|end| end <= self.blocks);
        let list = self.index.list();
        if !list.iter().all(|&told| inside(run(told))) || list.windows(2).any(|two| overlaps(run(two[0]), run(two[1]))) {
            return false;
        }
        self.own_runs().enumerate().all(|(at, own)| {
            inside(own) && !overlap_sorted(list, run, own) && self.own_runs().skip(at + 1).all(|other| !overlaps(own, other))
        })
    }

    /// The same of entries alone: a file's runs adding up to its size and its
    /// extent records full but for the last; every directory empty of contents
    /// with an id of its own; every parent an existing directory, no deeper than
    /// `MAX_DEPTH`; names unique within each directory.
    fn entries_consistent(&mut self) -> bool {
        let entries = &self.entries;
        let size = self.block_size;
        // The memory of the list of runs, which is made anew afterwards.
        let room = self.index.runs.as_flattened_mut();
        self.index.len = 0;
        let raw = |slot: u16| &entries.0[usize::from(slot)];

        let dirs = gather(entries, room, |raw| Entry::kind_of(raw) == 1);
        let ids = &mut room[..dirs];
        let id = |slot: &u16| u64_at(raw(*slot), 40);
        ids.sort_unstable_by_key(id);
        if ids.iter().any(|slot| !(1..=u64::from(u16::MAX)).contains(&id(slot))) || ids.windows(2).any(|two| id(&two[0]) == id(&two[1])) {
            return false;
        }
        let mut deep = false;
        for entry in entries.iter().filter(|entry| entry.used()) {
            let (mut parent, mut names) = (entry.parent, 1);
            while parent != 0 {
                let Ok(at) = ids.binary_search_by_key(&u64::from(parent), id) else { return false };
                parent = Entry::parse(raw(ids[at])).parent;
                names += 1;
                if names > MAX_DEPTH {
                    return false;
                }
            }
            deep |= names > FEW_NAMES;
        }
        let Some(spelled) = names::sound(entries) else { return false };

        let records = gather(entries, room, |raw| Entry::kind_of(raw) == 2);
        let records = &mut room[..records];
        let owner = |slot: &u16| Entry::parse(raw(*slot)).parent;
        records.sort_unstable_by_key(|slot| (owner(slot), *slot));
        // A record continues a file with contents: not a directory, an empty
        // file, a free slot or another record.
        if records.iter().any(|slot| entries.0.get(usize::from(owner(slot))).map(|raw| Entry::parse(raw)).is_none_or(|file| !file.file() || file.count == 0)) {
            return false;
        }
        for (slot, entry) in entries.iter().enumerate().filter(|(_, entry)| entry.used()) {
            let fits = if entry.dir {
                entry.size == 0 && entry.count == 0 && entry.crc == 0
            } else if entry.count == 0 {
                entry.size == 0 && entry.first == 0
            } else {
                let from = records.partition_point(|record| usize::from(owner(record)) < slot);
                let own = &records[from..];
                let own = &own[..own.partition_point(|record| usize::from(owner(record)) == slot)];
                let runs = |record: &u16| Entry::parse(raw(*record)).runs;
                // Every record but the file's last is full (ADR-0210).
                own.len() <= MAX_RECORDS
                    && own.iter().rev().skip(1).all(|record| runs(record)[RUNS_PER_RECORD - 1].1 != 0)
                    && own.iter().flat_map(runs).try_fold(entry.count, |total, run| total.checked_add(run.1)) == Some(blocks_for(entry.size, size))
            };
            if !fits {
                return false;
            }
        }

        // `records` is in order of whose they are.
        let split = (0..records.len().saturating_sub(FEW_RECORDS)).any(|at| owner(&records[at]) == owner(&records[at + FEW_RECORDS]));

        let named = gather(entries, room, |raw| Entry::kind_of(raw) < 2);
        let named = &mut room[..named];
        let key = |slot: u16| (&raw(slot)[60..62], Entry::tag_of(raw(slot)));
        let order = |a: u16, b: u16| key(a).cmp(&key(b)).then_with(|| names::order(entries, raw(a), raw(b)));
        named.sort_unstable_by(|&a, &b| order(a, b));
        let unique = named.windows(2).all(|two| order(two[0], two[1]).is_ne());
        self.split = split;
        self.spelled = deep || spelled != 0;
        unique
    }

    /// Whether the directory, as it is in memory, is to be written in pages.
    #[cfg(any(test, wolffs_writer))]
    pub(super) fn wants_pages(&self) -> bool {
        FILES > LONG_FILES && reach(&self.entries) > LONG_FILES
    }

    #[cfg(any(test, wolffs_writer))]
    fn writes_page(&self, page: usize) -> bool {
        (!self.paged || self.changed[page / 64] & 1 << (page % 64) != 0) && has_entries(&self.entries, page)
    }

    /// Blocks the next commit needs in one piece for the directory.
    #[cfg(any(test, wolffs_writer))]
    pub(super) fn directory_needs(&self) -> u64 {
        if !self.wants_pages() {
            return directory_blocks(&self.entries, self.block_size);
        }
        let pages = reach(&self.entries).div_ceil(PAGE_FILES);
        let written = (0..pages).filter(|&page| self.writes_page(page)).count();
        written as u64 * page_blocks(self.block_size) + list_blocks(pages, self.block_size)
    }

    /// The most the commit of one more file may need.
    #[cfg(any(test, wolfos_desktop))]
    pub(super) fn directory_margin(&self) -> u64 {
        let reach = reach(&self.entries) + 1 + MAX_RECORDS + MORE_RECORDS;
        if FILES <= LONG_FILES || reach <= LONG_FILES {
            return directory_blocks(&self.entries, self.block_size) + 1;
        }
        let pages = reach.div_ceil(PAGE_FILES);
        let written = if self.paged { pages.min(2 + 2 * (MAX_RECORDS + MORE_RECORDS)) } else { pages };
        written as u64 * page_blocks(self.block_size) + list_blocks(pages, self.block_size)
    }

    /// Write the pages that changed to the blocks from `block` on, and the list
    /// behind them: where that is, its blocks and checksum, and the used
    /// entries. `pages` becomes what the list says.
    #[cfg(any(test, wolffs_writer))]
    #[inline(never)]
    pub(super) fn write_pages(
        &self,
        dev: &mut impl Disk,
        scratch: &mut [u8],
        block: u64,
        pages: &mut [Page; MAX_PAGES],
    ) -> Result<(u64, u64, u32, u32), Error> {
        let count = reach(&self.entries).div_ceil(PAGE_FILES);
        let mut next = block;
        pages[count..].fill(Page::NONE);
        for (at, page) in pages[..count].iter_mut().enumerate() {
            if !has_entries(&self.entries, at) {
                *page = Page::NONE;
            } else if self.writes_page(at) {
                *page = Page { first: next, crc: !0, files: 0 };
                for entries in self.entries.0[at * PAGE_FILES..(at + 1) * PAGE_FILES].chunks(per_block(self.block_size)) {
                    scratch.copy_from_slice(entries.as_flattened());
                    page.files += entries.iter().filter(|raw| occupied(raw)).count() as u32;
                    page.crc = crc32_update(page.crc, scratch);
                    dev.write(next, scratch)?;
                    next += 1;
                }
                page.crc = !page.crc;
            }
        }
        let list = next;
        let mut crc = !0;
        for part in pages[..count].chunks(self.block_size / LISTED) {
            scratch.fill(0);
            for (out, page) in scratch.as_chunks_mut::<LISTED>().0.iter_mut().zip(part) {
                out[..8].copy_from_slice(&page.first.to_le_bytes());
                out[8..12].copy_from_slice(&page.crc.to_le_bytes());
                out[12..].copy_from_slice(&page.files.to_le_bytes());
            }
            crc = crc32_update(crc, scratch);
            dev.write(next, scratch)?;
            next += 1;
        }
        Ok((list, next - list, !crc, pages.iter().map(|page| page.files).sum()))
    }

    /// Read what `write_pages` wrote; the used entries are returned.
    #[inline(never)]
    pub(super) fn read_pages(&mut self, dev: &mut impl Disk, scratch: &mut [u8], crc: u32) -> Result<u32, Error> {
        let mut sum = !0;
        for (at, part) in self.pages.chunks_mut(self.block_size / LISTED).take(self.directory_blocks as usize).enumerate() {
            dev.read(self.directory + at as u64, scratch)?;
            sum = crc32_update(sum, scratch);
            for (page, raw) in part.iter_mut().zip(scratch.as_chunks::<LISTED>().0) {
                *page = Page { first: u64_at(raw, 0), crc: u32_at(raw, 8), files: u32_at(raw, 12) };
            }
        }
        if !sum != crc {
            return Err(Error::Corrupt);
        }
        let mut files = 0;
        self.entries.1 = FILES;
        for (at, page) in self.pages.iter().enumerate() {
            if *page == Page::NONE {
                continue;
            }
            let end = page.first.checked_add(page_blocks(self.block_size));
            let slots = self.entries.0.get_mut(at * PAGE_FILES..(at + 1) * PAGE_FILES);
            let (Some(slots), true) = (slots, page.first >= SLOTS && end.is_some_and(|end| end <= self.blocks)) else {
                return Err(Error::Corrupt);
            };
            let (mut crc, mut used) = (!0, 0);
            for (block, entries) in slots.chunks_mut(per_block(self.block_size)).enumerate() {
                dev.read(page.first + block as u64, scratch)?;
                crc = crc32_update(crc, scratch);
                entries.as_flattened_mut().copy_from_slice(scratch);
                for raw in entries {
                    used += u32::from(Entry::decode(raw)?.occupied());
                }
            }
            if !crc != page.crc || used != page.files || used == 0 {
                return Err(Error::Corrupt);
            }
            files += used;
        }
        self.entries.measure();
        let pages = reach(&self.entries).div_ceil(PAGE_FILES);
        let whole = reach(&self.entries) > LONG_FILES && list_blocks(pages, self.block_size) == self.directory_blocks;
        if whole { Ok(files) } else { Err(Error::Corrupt) }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Mem, pattern};
    use super::*;
    use std::boxed::Box;
    use std::format;
    use std::string::{String, ToString};
    use std::vec::Vec;

    const BS: usize = 512;
    type Large = VolumeOf<MOST_FILES>;

    /// Such a volume does not fit a test's stack.
    fn roomy(test: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new().stack_size(64 << 20).spawn(test).unwrap().join().unwrap();
    }

    fn mounted(dev: &mut Mem, bs: usize) -> Result<Box<Large>, Error> {
        let mut volume = Box::new(None);
        Large::mount_into(&mut volume, dev, &mut std::vec![0; bs])?;
        Ok(Box::new(volume.unwrap()))
    }

    /// A volume with this many entries, a folder for each hundred, each file
    /// with a few bytes; written in one commit.
    fn filled(bs: usize, count: usize) -> (Mem, Box<Large>) {
        let mut dev = Mem::new(120_000 * 512 / bs as u64, bs);
        let mut scratch = std::vec![0; bs];
        format(&mut dev, &mut scratch).unwrap();
        let mut held = mounted(&mut dev, bs).unwrap();
        let volume = &mut *held;
        for slot in 0..count {
            let folder = slot % 100 == 0;
            let mut entry = named(&name(slot), if folder { 0 } else { (slot / 100 + 1) as u16 });
            entry.dir = folder;
            entry.first = if folder { (slot / 100 + 1) as u64 } else { 60_000 * 512 / bs as u64 + slot as u64 };
            if !folder {
                let mut block = std::vec![0; bs];
                block[..5].copy_from_slice(&pattern(5, slot as u8));
                dev.write(entry.first, &block).unwrap();
                (entry.size, entry.count, entry.crc) = (5, 1, crc32(&pattern(5, slot as u8)));
            }
            volume.entries.set(slot, &entry);
        }
        volume.index_runs();
        volume.change(&mut dev, &mut scratch, |_, _, _, _| Ok(None)).unwrap();
        dev.writes.clear();
        (dev, held)
    }

    fn name(slot: usize) -> String {
        format!("n{slot}")
    }
    fn path(slot: usize) -> String {
        if slot % 100 == 0 { name(slot) } else { format!("{}/{}", name(slot / 100 * 100), name(slot)) }
    }

    fn contents(volume: &Large, dev: &mut Mem) -> Vec<(String, u64, u32)> {
        let mut out = [0; PATH_BYTES];
        let mut all: Vec<_> = volume.entries().map(|entry| (volume.path(&entry, &mut out).unwrap().to_string(), entry.size, entry.crc)).collect();
        assert_eq!(volume.verify(dev, &mut std::vec![0; volume.block_size], |_, _| {}).unwrap().bad, 0);
        all.sort();
        all
    }

    /// The list of runs holds what the table does, in order.
    fn sound(volume: &Large) {
        let run = |told: &u16| run_of(&volume.entries, *told);
        let mut all: Vec<_> = volume.entries.0.iter().flat_map(runs_in).filter(|run| run.1 != 0).collect();
        all.sort();
        assert!(volume.index.list().iter().map(run).collect::<Vec<_>>() == all);
        let taken: u64 = all.iter().chain(&volume.own_runs().collect::<Vec<_>>()).map(|run| run.1).sum();
        assert_eq!(volume.free_blocks(), volume.blocks - SLOTS - taken);
    }

    #[test]
    fn the_directory_grows_into_pages_and_back() {
        roomy(|| {
            for bs in [512, 4096] {
                let (mut dev, mut held) = filled(bs, LONG_FILES - 1);
                let mut scratch = std::vec![0; bs];
                let volume = &mut *held;
                assert!(!volume.paged);
                volume.write(&mut dev, &mut scratch, "last", b"1").unwrap();
                assert!(!volume.paged && volume.directory_blocks == blocks_of_entries(LONG_FILES, bs));
                volume.write(&mut dev, &mut scratch, "first", b"22").unwrap();
                assert!(volume.paged && volume.pages.iter().filter(|page| page.first != 0).count() == 17);
                sound(volume);
                // From then on a change writes what it changed.
                dev.writes.clear();
                volume.write(&mut dev, &mut scratch, "n0/another", b"333").unwrap();
                assert_eq!(dev.writes.len() as u64, 1 + page_blocks(bs) + 1 + 1);
                let mut again = mounted(&mut dev, bs).unwrap();
                let again = &mut *again;
                assert!(again.entries == volume.entries && again.pages == volume.pages && again.index.list() == volume.index.list());
                // Kernels that know no pages find nothing they could mount.
                for slot in 0..2 {
                    let word = u32_at(&dev.bytes[slot * bs..], 20);
                    assert!(word & (MANY | PAGED) != 0);
                }
                for path in ["n0/another", "first"] {
                    again.remove(&mut dev, &mut scratch, path).unwrap();
                }
                assert!(!again.paged && !mounted(&mut dev, bs).unwrap().paged);
                sound(again);
            }
        });
    }

    #[test]
    fn a_full_volume_takes_every_change_and_no_more_entries() {
        roomy(|| {
            let (mut dev, mut held) = filled(BS, MOST_FILES - 2);
            let mut scratch = std::vec![0; BS];
            let volume = &mut *held;
            let began = std::time::Instant::now();
            volume.mkdir(&mut dev, &mut scratch, "box").unwrap();
            assert_eq!(volume.find("box").unwrap().id(), Some(MOST_FILES.div_ceil(100) as u16 + 1));
            volume.write(&mut dev, &mut scratch, "box/file", &pattern(3000, 1)).unwrap();
            assert_eq!(volume.write(&mut dev, &mut scratch, "box/more", b"1"), Err(Error::DirectoryFull));
            volume.rename(&mut dev, &mut scratch, "box/file", &path(150)).unwrap();
            volume.remove(&mut dev, &mut scratch, &path(9_999)).unwrap();
            volume.write(&mut dev, &mut scratch, "box/more", b"1").unwrap();
            assert!(began.elapsed().as_secs() < 20);
            sound(volume);
            let began = std::time::Instant::now();
            let again = mounted(&mut dev, BS).unwrap();
            assert!(began.elapsed().as_secs() < 20, "it is not looked at entry by entry for each");
            assert!(contents(&again, &mut dev) == contents(volume, &mut dev));
        });
    }

    #[test]
    fn random_changes_leave_what_a_plain_list_says() {
        roomy(|| {
            let (mut dev, mut held) = filled(BS, 1500);
            let mut scratch = std::vec![0; BS];
            let mut want: std::collections::BTreeMap<String, Option<Vec<u8>>> =
                (0..1500).map(|slot| (path(slot), (slot % 100 != 0).then(|| pattern(5, slot as u8)))).collect();
            let mut seed = 0x9e37_79b9_7f4a_7c15u64;
            let mut roll = |most: usize| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed % most as u64) as usize
            };
            for step in 0..600 {
                let volume = &mut *held;
                let (from, to) = (path(roll(1700)), path(roll(1700)));
                let is_file = |want: &std::collections::BTreeMap<String, Option<Vec<u8>>>, path: &String| want.get(path).is_some_and(|file| file.is_some());
                match roll(4) {
                    0 | 1 => {
                        let data = pattern(roll(9000), step as u8);
                        if volume.write(&mut dev, &mut scratch, &from, &data).is_ok() {
                            want.insert(from, Some(data));
                        } else {
                            assert!(!is_file(&want, &from));
                        }
                    }
                    2 => {
                        if volume.remove(&mut dev, &mut scratch, &from).is_ok() {
                            assert!(want.remove(&from).is_some());
                        }
                    }
                    _ => {
                        let moves = is_file(&want, &from);
                        let done = volume.rename(&mut dev, &mut scratch, &from, &to);
                        if moves && done.is_ok() {
                            let file = want.remove(&from).unwrap();
                            want.insert(to, file);
                        } else if done.is_ok() {
                            // An empty folder, or nothing at all.
                            assert!(want.get(&from) == Some(&None));
                            want.remove(&from);
                            want.insert(to, None);
                        }
                    }
                }
                sound(volume);
                dev.writes.clear();
                if step % 50 == 49 {
                    held = mounted(&mut dev, BS).unwrap();
                    let volume = &*held;
                    let mut out = std::vec![0; 9000];
                    assert_eq!(volume.entries().count(), want.len());
                    for (path, data) in want.iter().filter_map(|(path, data)| Some((path, data.as_ref()?))) {
                        assert_eq!(volume.read(&mut dev, &mut scratch, path, &mut out), Ok(data.len()), "{path}");
                        assert!(out[..data.len()] == data[..]);
                    }
                }
            }
        });
    }

    #[test]
    fn a_power_cut_at_any_write_of_pages_leaves_the_old_or_the_new_state() {
        roomy(|| {
            // Into pages, within them, and out of them.
            let changes: [(usize, fn(&mut Large, &mut Mem, &mut [u8]) -> Result<(), Error>); 4] = [
                (LONG_FILES, |v, d, s| v.write(d, s, "one more", b"1")),
                (1200, |v, d, s| v.write(d, s, "n0/n7", &pattern(900, 2))),
                (1200, |v, d, s| v.rename(d, s, "n1100", "n0/moved")),
                (LONG_FILES + 1, |v, d, s| v.remove(d, s, "n1000/n1024")),
            ];
            for (count, change) in changes {
                let (dev, mut held) = filled(BS, count);
                let mut dev = dev;
                let before = contents(&*held, &mut dev);
                let mut done = dev.clone();
                let mut scratch = std::vec![0; BS];
                change(&mut *held, &mut done, &mut scratch).unwrap();
                let after = contents(&mounted(&mut done, BS).unwrap(), &mut done);
                assert!(before != after);
                for cut in 0..=done.writes.len() {
                    let mut dev = dev.clone();
                    let mut held = mounted(&mut dev, BS).unwrap();
                    dev.writes_left = Some(cut);
                    let result = change(&mut *held, &mut dev, &mut scratch);
                    (dev.writes_left, dev.fail_read) = (None, None);
                    let back = mounted(&mut dev, BS).unwrap();
                    let state = contents(&back, &mut dev);
                    match result {
                        Ok(()) => assert!(state == after),
                        // At the superblock: one or the other.
                        Err(Error::Remount) => assert!(state == before || state == after),
                        _ => assert!(state == before, "cut at {cut}"),
                    }
                    if result == Err(Error::Io) {
                        // It goes on as if nothing had been tried.
                        let volume = &mut *held;
                        sound(volume);
                        change(volume, &mut dev, &mut scratch).unwrap();
                        assert!(contents(volume, &mut dev) == after);
                    }
                }
            }
        });
    }

    #[test]
    fn a_damaged_page_or_list_is_not_mounted() {
        roomy(|| {
            let (mut dev, held) = filled(BS, 1300);
            let volume = &*held;
            let page = volume.pages[3].first as usize;
            for at in [volume.directory as usize * BS + 5, page * BS + 9, (page + 7) * BS + 511] {
                dev.bytes[at] ^= 1;
                assert_eq!(mounted(&mut dev, BS).err(), Some(Error::Corrupt));
                dev.bytes[at] ^= 1;
            }
            // A sum that is right does not make a wrong list right.
            for page in [Page { first: volume.pages[4].first, ..volume.pages[3] }, Page { first: 1, ..volume.pages[3] }, Page { first: u64::MAX, ..volume.pages[3] }, Page::NONE, Page { files: 63, ..volume.pages[3] }] {
                let mut bad = dev.clone();
                let list = volume.directory as usize * BS;
                let at = list + 3 * LISTED;
                bad.bytes[at..at + 8].copy_from_slice(&page.first.to_le_bytes());
                bad.bytes[at + 8..at + 12].copy_from_slice(&page.crc.to_le_bytes());
                bad.bytes[at + 12..at + 16].copy_from_slice(&page.files.to_le_bytes());
                let crc = crc32(&bad.bytes[list..list + volume.directory_blocks as usize * BS]);
                let slot = volume.slot as usize * BS;
                bad.bytes[slot + 40..slot + 44].copy_from_slice(&crc.to_le_bytes());
                let own = crc32(&bad.bytes[slot..slot + SUPER_BYTES]);
                bad.bytes[slot + SUPER_BYTES..slot + SUPER_BYTES + 4].copy_from_slice(&own.to_le_bytes());
                assert_eq!(mounted(&mut bad, BS).err(), Some(Error::Corrupt), "{page:?}");
            }
            assert!(mounted(&mut dev, BS).is_ok());
            // One with room for fewer entries does not take it either.
            assert_eq!(VolumeOf::<LONG_FILES>::mount(&mut dev, &mut [0; BS]).err(), Some(Error::NotFormatted));
        });
    }
}
