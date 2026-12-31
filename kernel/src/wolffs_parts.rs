//! Files of any size, a part at a time (ADR-0532).
//!
//! A *hold* keeps blocks from being given to anything else while a program
//! has a file open. One on a committed file reads that file as it was, even
//! if it is replaced or removed meanwhile. A *draft* is a file nobody can see
//! yet: its contents go to free blocks as they come, and `finish` gives them a
//! name in one transaction. Holds are only in memory: whenever the power goes,
//! the blocks of a draft are simply free.

use super::{
    BY_CHECK, Before, CHECK_BLOCKS, Disk, Error, MAX_RUNS, Step, VolumeOf, blocks_for, clear_records, crc32_update,
    put_file, resolve, runs_of, seal,
};
use super::Entry;
use super::Slots as _;

/// Files held at once: every one a program may have open, and one more each
/// for the programs that are opening one.
pub const HOLDS: usize = 16;
/// Blocks a draft takes at once beyond what it needs, at least and at most:
/// it doubles between, so that a large file lies in few pieces.
const AHEAD: (u64, u64) = (256, 1 << 17);

/// After so many blocks of a copy the disk is told to keep them, so that they
/// leave its queue.
const FLUSHED: u64 = 2048;

#[derive(Clone, Copy)]
pub(super) struct Hold {
    /// Whoever holds it knows it by this; 0 is a free place.
    id: u64,
    runs: [(u64, u64); MAX_RUNS],
    /// A draft's bytes so far, or the file's size.
    size: u64,
    /// The checksum of those bytes. `EMPTY` is all zeros, so that a volume's
    /// holds are made where they stay and not on the stack first.
    crc: u32,
    /// `None` for a draft. For a file, the checksum it has to have and how many
    /// blocks were checked.
    file: Option<(u32, u64)>,
    /// Whose it is, if its contents are sealed (ADR-0534). The checksum is of
    /// what lies on the disk then.
    tag: u16,
}

impl Hold {
    pub(super) const EMPTY: Self = Self { id: 0, runs: [(0, 0); MAX_RUNS], size: 0, crc: 0, file: None, tag: 0 };

    pub(super) fn runs(&self) -> impl Iterator<Item = (u64, u64)> + Clone + '_ {
        self.runs.iter().copied().filter(|run| run.1 != 0)
    }

    /// How much of a block the checksum covers, where `left` bytes begin.
    fn checked(&self, left: u64, block_size: usize) -> usize {
        Entry { tag: self.tag, ..Entry::EMPTY }.checked(left, block_size)
    }

    fn blocks(&self) -> u64 {
        self.runs().map(|run| run.1).sum()
    }

    /// The runs of `count` blocks from the `from`th on.
    fn part(&self, from: u64, count: u64) -> impl Iterator<Item = (u64, u64)> + '_ {
        let mut before = 0;
        self.runs().filter_map(move |(first, length)| {
            let (start, end) = (from.max(before), (from + count).min(before + length));
            let run = (start < end).then(|| (first + (start - before), end - start));
            before += length;
            run
        })
    }

    fn lbas(&self, from: u64, count: u64) -> impl Iterator<Item = u64> + '_ {
        self.part(from, count).flat_map(|(first, count)| first..first + count)
    }
}

/// The runs of a file, in order.
pub(super) struct Runs([(u64, u64); MAX_RUNS], usize);
impl Runs {
    pub(super) fn as_slice(&self) -> &[(u64, u64)] {
        &self.0[..self.1]
    }
}

impl<const FILES: usize> VolumeOf<FILES> {
    fn held(&self, id: u64) -> Result<usize, Error> {
        // A volume mounted again knows none of the old ones.
        self.holds.iter().position(|hold| hold.id == id && id != 0).ok_or(Error::Remount)
    }

    fn hold_new(&mut self, hold: Hold) -> Result<(), Error> {
        let place = self.holds.iter_mut().find(|place| place.id == 0).ok_or(Error::DirectoryFull)?;
        *place = hold;
        Ok(())
    }

    /// Hold the file at `path` as `id`, which is no other's; its size. Its
    /// contents are not known to be whole before `check_hold` says so.
    pub fn hold(&mut self, id: u64, path: &str) -> Result<u64, Error> {
        if self.stale {
            return Err(Error::Remount);
        }
        let (parent, name) = resolve(&self.entries, self.root, path)?;
        let index = self.slot_of(parent, name).ok_or(Error::NotFound)?;
        let entry = self.entries.get(index);
        if entry.dir {
            return Err(Error::IsADirectory);
        }
        self.root.opens(entry.tag)?;
        self.hold_at(id, index)
    }

    /// Hold the file in `slot`.
    pub(super) fn hold_at(&mut self, id: u64, index: usize) -> Result<u64, Error> {
        let entry = self.entries.get(index);
        let mut hold = Hold { id, size: entry.size, file: Some((entry.crc, 0)), tag: entry.tag, ..Hold::EMPTY };
        for (place, run) in hold.runs.iter_mut().zip(runs_of(&self.entries, index, self.block_size)) {
            *place = run;
        }
        if hold.blocks() != blocks_for(entry.size, self.block_size) {
            return Err(Error::Corrupt);
        }
        self.hold_new(hold)?;
        Ok(entry.size)
    }

    /// Read some more of a held file against its checksum, without waiting for
    /// the disk. `Done` once all of it is right.
    pub fn check_hold(&mut self, dev: &mut impl Disk, scratch: &mut [u8], who: u64, id: u64) -> Result<Step, Error> {
        debug_assert!(who != BY_CHECK);
        let at = self.held(id)?;
        let hold = self.holds[at];
        let Some((expected, read)) = hold.file else { return Ok(Step::Done) };
        if read == blocks_for(hold.size, self.block_size) {
            return if hold.crc == expected { Ok(Step::Done) } else { Err(Error::Corrupt) };
        }
        let count = CHECK_BLOCKS as u64;
        if !dev.ready(who, 0, &|each| hold.part(read, count).for_each(|(first, count)| each(first, count))) {
            return Ok(Step::Waits);
        }
        let (mut crc, mut done) = (!hold.crc, read);
        for lba in hold.lbas(read, count) {
            dev.read(lba, scratch)?;
            let left = hold.size - done * self.block_size as u64;
            crc = crc32_update(crc, &scratch[..hold.checked(left, self.block_size)]);
            done += 1;
        }
        (self.holds[at].crc, self.holds[at].file) = (!crc, Some((expected, done)));
        Ok(Step::Went)
    }

    /// Whether `len` bytes at `offset` of a held file can be read without
    /// waiting for the disk; if not, they are on their way.
    #[cfg(wolfos_desktop)]
    pub fn hold_ready(&self, dev: &mut impl Disk, who: u64, id: u64, offset: u64, len: usize) -> bool {
        let Ok(at) = self.held(id) else { return true };
        let size = self.block_size as u64;
        let (first, end) = (offset / size, blocks_for(offset.saturating_add(len as u64), self.block_size));
        dev.ready(who, 0, &|each| self.holds[at].part(first, end - first).for_each(|(first, count)| each(first, count)))
    }

    /// The bytes at `offset` of a held file, as many as there are and `out`
    /// takes.
    pub fn read_hold(&self, dev: &mut impl Disk, scratch: &mut [u8], id: u64, offset: u64, out: &mut [u8]) -> Result<usize, Error> {
        let hold = &self.holds[self.held(id)?];
        let take = hold.size.saturating_sub(offset).min(out.len() as u64) as usize;
        let mut skip = (offset % self.block_size as u64) as usize;
        let cipher = self.root.opens(hold.tag)?;
        let mut done = 0;
        for lba in hold.lbas(offset / self.block_size as u64, blocks_for((skip + take) as u64, self.block_size)) {
            dev.read(lba, scratch)?;
            if let Some(cipher) = cipher {
                cipher.block(lba, scratch, false);
            }
            let part = (self.block_size - skip).min(take - done);
            out[done..done + part].copy_from_slice(&scratch[skip..skip + part]);
            (done, skip) = (done + part, 0);
        }
        if done == take { Ok(take) } else { Err(Error::Corrupt) }
    }

    /// Begin a new file as `id`.
    pub fn draft(&mut self, id: u64) -> Result<(), Error> {
        self.draft_as(id, self.root.new_tag())
    }

    /// Begin one whose contents get this tag.
    pub(super) fn draft_as(&mut self, id: u64, tag: u16) -> Result<(), Error> {
        if self.stale {
            return Err(Error::Remount);
        }
        if self.previous {
            return Err(Error::ReadOnly);
        }
        self.hold_new(Hold { id, tag, ..Hold::EMPTY })
    }

    /// The checksum of the draft `id` and where it lies.
    pub(super) fn drafted(&mut self, id: u64) -> Result<(u32, Runs), Error> {
        let at = self.held(id)?;
        self.trim(at, blocks_for(self.holds[at].size, self.block_size));
        let hold = self.holds[at];
        Ok((hold.crc, Runs(hold.runs, hold.runs().count())))
    }

    /// Add `data` to a draft. All but the last are whole blocks. If it fails
    /// the draft is as it was.
    pub fn append(&mut self, dev: &mut impl Disk, scratch: &mut [u8], id: u64, data: &[u8]) -> Result<(), Error> {
        self.usable(scratch)?;
        let at = self.held(id)?;
        let size = self.holds[at].size;
        if self.holds[at].file.is_some() || size % self.block_size as u64 != 0 {
            return Err(Error::Geometry);
        }
        let grown = size + data.len() as u64;
        let cipher = self.root.opens(self.holds[at].tag)?;
        self.grow(at, blocks_for(grown, self.block_size))?;
        let hold = &mut self.holds[at];
        let mut crc = !hold.crc;
        let first = size / self.block_size as u64;
        for (chunk, lba) in data.chunks(self.block_size).zip(hold.lbas(first, data.len().div_ceil(self.block_size) as u64)) {
            scratch.fill(0);
            scratch[..chunk.len()].copy_from_slice(chunk);
            if let Some(cipher) = cipher {
                cipher.block(lba, scratch, true);
                crc = crc32_update(crc, scratch);
            }
            dev.write(lba, scratch)?;
        }
        // So that they leave the queue: nothing names them yet.
        dev.flush()?;
        (hold.size, hold.crc) = (grown, !if cipher.is_some() { crc } else { crc32_update(crc, data) });
        Ok(())
    }

    /// Have `need` blocks for the draft at `at`, and some more for what comes.
    /// Room for the directory that is to name it always stays.
    fn grow(&mut self, at: usize, need: u64) -> Result<(), Error> {
        let old = self.holds[at];
        let mut done = self.grow_beside(at, need, (0, 0));
        // One entry more, and records for the pieces.
        let directory = self.directory_margin();
        if done.is_ok() && self.allocate(directory, &[]).is_none() {
            self.trim(at, need);
            if self.allocate(directory, &[]).is_none() {
                // That took the directory's room: once more, around it.
                self.holds[at] = old;
                done = match self.allocate(directory, &[]) {
                    Some(keep) => self.grow_beside(at, need, (keep, directory)),
                    None => Err(Error::NoSpace),
                };
            }
        }
        if done.is_err() {
            self.holds[at] = old;
        }
        done
    }

    /// The same without a look at the directory, and clear of `keep`.
    fn grow_beside(&mut self, at: usize, need: u64, keep: (u64, u64)) -> Result<(), Error> {
        let mut have = self.holds[at].blocks();
        while have < need {
            let ahead = have.clamp(AHEAD.0, AHEAD.1).min(self.free_blocks() / 8);
            let more = (need - have).max(ahead);
            let taken = self.holds[at].runs().count();
            // On from where it ends, if that is free.
            let next = taken.checked_sub(1).and_then(|last| {
                let (first, count) = self.holds[at].runs[last];
                let room = self.free_from(first + count, keep);
                (room != 0).then_some((last, room))
            });
            let run = match next {
                Some((last, room)) => {
                    self.holds[at].runs[last].1 += room.min(more);
                    room.min(more)
                }
                None if taken == MAX_RUNS => return Err(Error::TooFragmented),
                None => {
                    let (first, length) = self.longest_free(keep).ok_or(Error::NoSpace)?;
                    self.holds[at].runs[taken] = (first, length.min(more));
                    length.min(more)
                }
            };
            have += run;
        }
        Ok(())
    }

    /// How many blocks from `block` on are free and not in `keep`.
    fn free_from(&self, block: u64, keep: (u64, u64)) -> u64 {
        let (nothing, keep) = (Before::new(), [keep]);
        // The next free run, of files' too, if that is where it begins.
        self.gap(block, || self.taken(&keep, &nothing)).map_or(0, |(first, count)| if first == block { count } else { 0 })
    }

    /// Leave the draft at `at` its first `count` blocks.
    fn trim(&mut self, at: usize, count: u64) {
        let mut left = count;
        for run in &mut self.holds[at].runs {
            run.1 = run.1.min(left);
            left -= run.1;
        }
    }

    /// Make the draft the file at `path`, or put it in place of the one there,
    /// in one transaction. If that fails it is still a draft.
    pub fn finish(&mut self, dev: &mut impl Disk, scratch: &mut [u8], id: u64, path: &str) -> Result<(), Error> {
        self.usable(scratch)?;
        let at = self.held(id)?;
        if self.holds[at].file.is_some() {
            return Err(Error::Geometry);
        }
        let (tag, size) = (self.holds[at].tag, self.holds[at].size);
        self.change(dev, scratch, |volume, before, _, _| {
            let (crc, runs) = volume.drafted(id)?;
            let (parent, name) = resolve(&volume.entries, volume.root, path)?;
            let index = match volume.slot_of(parent, name) {
                Some(index) if volume.entries.get(index).dir => return Err(Error::IsADirectory),
                Some(index) => index,
                None => volume.entries.free_slot()?,
            };
            let entry = seal::entry_for(&volume.entries, volume.root, tag, name, parent)?;
            let file = Entry { size, crc, date: volume.date_now(), ..entry };
            clear_records(&mut volume.edit(before), index);
            put_file(&mut volume.edit(before), index, file, runs.as_slice())?;
            Ok(None)
        })?;
        self.let_go(id);
        Ok(())
    }

    /// Go on with making the draft `to` a copy of the held file `from`, without
    /// waiting for the disk. `Done` once it is whole and the checksum right.
    pub fn copy_part(&mut self, dev: &mut impl Disk, scratch: &mut [u8], who: u64, from: u64, to: u64) -> Result<Step, Error> {
        self.usable(scratch)?;
        let (from, to) = (self.held(from)?, self.held(to)?);
        let size = self.holds[from].size;
        let (Some((expected, at)), None) = (self.holds[from].file, self.holds[to].file) else { return Err(Error::Geometry) };
        let blocks = blocks_for(size, self.block_size);
        if at == blocks {
            return if self.holds[from].crc == expected { Ok(Step::Done) } else { Err(Error::Corrupt) };
        }
        let count = (blocks - at).min(CHECK_BLOCKS as u64);
        let source = self.holds[from];
        let (opens, seals) = (self.root.opens(source.tag)?, self.root.opens(self.holds[to].tag)?);
        // One more for the flush.
        if !dev.ready(who, count as usize + 1, &|each| source.part(at, count).for_each(|(first, count)| each(first, count))) {
            return Ok(Step::Waits);
        }
        self.grow(to, at + count)?;
        let (mut crc, mut made, mut done) = (!source.crc, !self.holds[to].crc, at * self.block_size as u64);
        for (old, new) in source.lbas(at, count).zip(self.holds[to].lbas(at, count)) {
            dev.read(old, scratch)?;
            crc = crc32_update(crc, &scratch[..source.checked(size - done, self.block_size)]);
            if let Some(cipher) = opens {
                cipher.block(old, scratch, false);
            }
            let take = (size - done).min(self.block_size as u64) as usize;
            scratch[take..].fill(0);
            if let Some(cipher) = seals {
                cipher.block(new, scratch, true);
            }
            made = crc32_update(made, &scratch[..self.holds[to].checked(size - done, self.block_size)]);
            dev.write(new, scratch)?;
            done += take as u64;
        }
        if at + count == blocks || (at + count) % FLUSHED == 0 {
            dev.flush()?;
        }
        (self.holds[from].crc, self.holds[from].file) = (!crc, Some((expected, at + count)));
        (self.holds[to].crc, self.holds[to].size) = (!made, done);
        Ok(Step::Went)
    }

    /// How much of a file that is copied a part at a time is done, in percent.
    pub fn copied(&self, from: u64) -> Option<u8> {
        let hold = &self.holds[self.held(from).ok()?];
        let blocks = blocks_for(hold.size, self.block_size).max(1);
        Some((hold.file?.1.min(blocks) * 100 / blocks) as u8)
    }

    /// Hold it no longer. A draft is gone with that.
    pub fn let_go(&mut self, id: u64) {
        if let Ok(at) = self.held(id) {
            self.holds[at] = Hold::EMPTY;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Mem, fresh, pattern, power_cut_everywhere};
    use super::super::{MAX_FILES, Volume, crc32};
    use super::*;
    use std::vec::Vec;

    const BS: usize = 512;

    fn whole(volume: &Volume, dev: &mut Mem, scratch: &mut [u8], path: &str) -> Result<Vec<u8>, Error> {
        let mut out = vec![0; 1 << 20];
        let len = volume.read(dev, scratch, path, &mut out)?;
        out.truncate(len);
        Ok(out)
    }

    fn checked(volume: &mut Volume, dev: &mut Mem, scratch: &mut [u8], id: u64) -> Result<usize, Error> {
        let mut steps = 0;
        loop {
            match volume.check_hold(dev, scratch, 9, id)? {
                Step::Done => return Ok(steps),
                _ => steps += 1,
            }
        }
    }

    #[test]
    fn a_draft_is_a_file_once_it_is_finished_and_not_before() {
        let (mut dev, mut volume, mut scratch) = fresh(4000);
        volume.write(&mut dev, &mut scratch, "old", b"old").unwrap();
        let data = pattern(700_001, 3);
        volume.draft(1).unwrap();
        for part in data.chunks(64 * BS) {
            volume.append(&mut dev, &mut scratch, 1, part).unwrap();
            assert!(volume.find("old").unwrap().size == 3 && volume.files().count() == 1);
        }
        // Behind a part that was no whole block nothing goes.
        assert_eq!(volume.append(&mut dev, &mut scratch, 1, b"more"), Err(Error::Geometry));
        assert_eq!(volume.finish(&mut dev, &mut scratch, 1, "none/old"), Err(Error::NotFound));
        volume.finish(&mut dev, &mut scratch, 1, "old").unwrap();
        assert_eq!(volume.finish(&mut dev, &mut scratch, 1, "old"), Err(Error::Remount));
        for volume in [&volume, &Volume::mount(&mut dev, &mut vec![0; BS]).unwrap()] {
            assert!(whole(volume, &mut dev, &mut scratch, "old").unwrap() == data);
            assert_eq!(volume.find("old").unwrap().crc, crc32(&data));
        }
        // It took no more than it needs.
        assert_eq!(volume.free_blocks(), 4000 - 2 - 1 - 1368);
        // An empty one is a file too.
        volume.draft(2).unwrap();
        volume.finish(&mut dev, &mut scratch, 2, "empty").unwrap();
        assert_eq!(whole(&volume, &mut dev, &mut scratch, "empty"), Ok(Vec::new()));
    }

    #[test]
    fn a_draft_beside_files_leaves_them_alone() {
        // A hole between two files, longer than what is free behind them.
        let (mut dev, mut volume, mut scratch) = fresh(1000);
        for (name, blocks) in [("low", 10), ("hole", 400), ("high", 500)] {
            volume.write(&mut dev, &mut scratch, name, &pattern(blocks * BS, blocks as u8)).unwrap();
        }
        volume.remove(&mut dev, &mut scratch, "hole").unwrap();
        // More than fits there.
        let data = pattern(420 * BS, 3);
        volume.draft(1).unwrap();
        for part in data.chunks(64 * BS) {
            volume.append(&mut dev, &mut scratch, 1, part).unwrap();
        }
        volume.finish(&mut dev, &mut scratch, 1, "draft").unwrap();
        let volume = Volume::mount(&mut dev, &mut scratch).unwrap();
        assert!(whole(&volume, &mut dev, &mut scratch, "high").unwrap() == pattern(500 * BS, 500usize as u8));
        assert!(whole(&volume, &mut dev, &mut scratch, "draft").unwrap() == data);
    }

    #[test]
    fn drafts_and_small_files_in_any_order_keep_their_contents() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut rnd = |m: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % m as u64) as usize
        };
        let (mut dev, mut volume, mut scratch) = fresh(1300);
        let mut files = std::collections::BTreeMap::<String, Vec<u8>>::new();
        let mut drafts: [Option<Vec<u8>>; 3] = [const { None }; 3];
        let (mut finished, mut full) = (0, 0);
        for step in 0..3000 {
            let name = format!("f{}", rnd(24));
            let at = rnd(3);
            let id = at as u64 + 1;
            match rnd(8) {
                0 if volume.remove(&mut dev, &mut scratch, &name).is_ok() => assert!(files.remove(&name).is_some()),
                1 | 2 => {
                    let data = pattern(rnd(60 * BS), step as u8);
                    match volume.write(&mut dev, &mut scratch, &name, &data) {
                        Ok(()) => { files.insert(name, data); }
                        Err(_) => full += 1,
                    }
                }
                3 if drafts[at].as_ref().is_some_and(|data| data.len() > 100 * BS) => {
                    if volume.finish(&mut dev, &mut scratch, id, &name).is_ok() {
                        files.insert(name, drafts[at].take().unwrap());
                        finished += 1;
                    } else {
                        volume.let_go(id);
                        drafts[at] = None;
                    }
                }
                _ => {
                    let data = drafts[at].get_or_insert_with(|| {
                        volume.draft(id).unwrap();
                        Vec::new()
                    });
                    let more = pattern((1 + rnd(40)) * BS, step as u8);
                    if volume.append(&mut dev, &mut scratch, id, &more).is_ok() {
                        data.extend(more);
                    } else {
                        volume.let_go(id);
                        drafts[at] = None;
                        full += 1;
                    }
                }
            }
            if step % 20 == 0 {
                let volume = Volume::mount(&mut dev, &mut scratch).unwrap();
                assert_eq!(volume.files().count(), files.len());
                for (name, data) in &files {
                    assert!(whole(&volume, &mut dev, &mut scratch, name).as_ref() == Ok(data), "{step} {name}");
                }
            }
        }
        assert!(finished > 50 && full > 50, "{finished} {full}");
    }

    #[test]
    fn what_is_held_is_read_as_it_was_whatever_happens_to_the_file() {
        let (mut dev, mut volume, mut scratch) = fresh(3000);
        let data = pattern(200_000, 5);
        volume.write(&mut dev, &mut scratch, "film", &data).unwrap();
        let first = volume.find("film").unwrap().first;
        assert_eq!(volume.hold(7, "film"), Ok(200_000));
        assert!(checked(&mut volume, &mut dev, &mut scratch, 7).unwrap() >= 3);
        volume.remove(&mut dev, &mut scratch, "film").unwrap();
        // The room of the file is not given to others, over many changes.
        for n in 0..20 {
            volume.write(&mut dev, &mut scratch, "other", &pattern(300_000, n)).unwrap();
        }
        let mut out = [0; 4096];
        for offset in [0, 1, 511, 4095, 100_000, 199_000, 199_999, 200_000, 1 << 40] {
            let end = (offset + 4096).min(200_000).max(offset);
            let got = volume.read_hold(&mut dev, &mut scratch, 7, offset as u64, &mut out).unwrap();
            assert_eq!(got, end - offset);
            assert!(out[..got] == data[offset.min(200_000)..end.min(200_000)], "{offset}");
        }
        // And then it is.
        assert!(!volume.run_free(first, 1));
        volume.let_go(7);
        assert!(volume.run_free(first, 391));
        assert_eq!(volume.read_hold(&mut dev, &mut scratch, 7, 0, &mut out), Err(Error::Remount));
    }

    #[test]
    fn a_damaged_file_is_found_before_anything_of_it_is_believed() {
        let (mut dev, mut volume, mut scratch) = fresh(1000);
        volume.write(&mut dev, &mut scratch, "film", &pattern(100_000, 5)).unwrap();
        let last = volume.find("film").unwrap().first as usize + 195;
        dev.bytes[last * BS] ^= 1;
        volume.hold(7, "film").unwrap();
        assert_eq!(checked(&mut volume, &mut dev, &mut scratch, 7), Err(Error::Corrupt));
        // Once more is no way round it.
        assert_eq!(checked(&mut volume, &mut dev, &mut scratch, 7), Err(Error::Corrupt));
        assert_eq!(volume.hold(8, "none"), Err(Error::NotFound));
        volume.mkdir(&mut dev, &mut scratch, "folder").unwrap();
        assert_eq!(volume.hold(8, "folder"), Err(Error::IsADirectory));
    }

    #[test]
    fn a_power_cut_at_any_write_leaves_the_old_file_or_the_new_one() {
        let writes = power_cut_everywhere(
            |dev, v, s| {
                v.write(dev, s, "keep", &pattern(600, 9)).unwrap();
                v.write(dev, s, "doc", &pattern(900, 4)).unwrap();
            },
            |dev, v, s| {
                v.draft(1)?;
                for part in pattern(4000, 7).chunks(4 * BS) {
                    v.append(dev, s, 1, part)?;
                }
                v.finish(dev, s, 1, "doc")
            },
        );
        // The contents, the directory and the superblock.
        assert_eq!(writes, 8 + 2);
    }

    #[test]
    fn a_copy_in_parts_is_whole_or_not_there() {
        let (mut dev, mut volume, mut scratch) = fresh(6000);
        let data = pattern(800_123, 6);
        volume.write(&mut dev, &mut scratch, "film", &data).unwrap();
        let copy = |volume: &mut Volume, dev: &mut Mem, scratch: &mut [u8]| {
            volume.hold(1, "film").unwrap();
            volume.draft(2).unwrap();
            let mut steps = 0;
            let done = loop {
                match volume.copy_part(dev, scratch, 9, 1, 2) {
                    Ok(Step::Done) => break Ok(steps),
                    Ok(_) => steps += 1,
                    Err(why) => break Err(why),
                }
            };
            volume.let_go(1);
            done
        };
        // Both ways round, or with what is no draft, it is refused.
        assert_eq!(copy(&mut volume, &mut dev, &mut scratch), Ok(800_123usize.div_ceil(BS * CHECK_BLOCKS)));
        volume.hold(1, "film").unwrap();
        assert_eq!(volume.copy_part(&mut dev, &mut scratch, 9, 2, 1), Err(Error::Geometry));
        volume.let_go(1);
        volume.finish(&mut dev, &mut scratch, 2, "copy").unwrap();
        assert!(whole(&volume, &mut dev, &mut scratch, "copy").unwrap() == data);
        let first = volume.find("film").unwrap().first as usize;
        dev.bytes[(first + 900) * BS] ^= 4;
        assert_eq!(copy(&mut volume, &mut dev, &mut scratch), Err(Error::Corrupt));
        volume.let_go(2);
        assert_eq!(volume.files().count(), 2);
    }

    #[test]
    fn a_full_volume_refuses_a_part_and_the_draft_can_still_be_finished() {
        let (mut dev, mut volume, mut scratch) = fresh(500);
        volume.draft(1).unwrap();
        volume.draft(2).unwrap();
        let part = pattern(16 * BS, 4);
        let mut parts = 0;
        let why = loop {
            match volume.append(&mut dev, &mut scratch, 1, &part) {
                Ok(()) => parts += 1,
                Err(why) => break why,
            }
        };
        assert_eq!(why, Error::NoSpace);
        assert!(parts >= 28, "{parts}");
        assert_eq!(volume.append(&mut dev, &mut scratch, 2, &part), Err(Error::NoSpace));
        volume.finish(&mut dev, &mut scratch, 1, "f").unwrap();
        assert!(whole(&volume, &mut dev, &mut scratch, "f").unwrap() == part.repeat(parts));
        // Nothing of it is left behind when it goes.
        volume.let_go(2);
        volume.remove(&mut dev, &mut scratch, "f").unwrap();
        assert_eq!(volume.free_blocks(), 500 - 3);
        assert!(volume.longest_free((0, 0)).unwrap().1 >= 490);
    }

    #[test]
    fn two_drafts_and_small_files_between_share_a_volume_in_pieces() {
        let (mut dev, mut volume, mut scratch) = fresh(6000);
        let data = [pattern(900_000, 1), pattern(900_000, 2)];
        volume.draft(1).unwrap();
        volume.draft(2).unwrap();
        for (n, (a, b)) in data[0].chunks(32 * BS).zip(data[1].chunks(32 * BS)).enumerate() {
            volume.append(&mut dev, &mut scratch, 1, a).unwrap();
            volume.append(&mut dev, &mut scratch, 2, b).unwrap();
            volume.write(&mut dev, &mut scratch, "small", &pattern(1000 + n * 100, n as u8)).unwrap();
        }
        volume.finish(&mut dev, &mut scratch, 2, "b").unwrap();
        volume.finish(&mut dev, &mut scratch, 1, "a").unwrap();
        let volume = Volume::mount(&mut dev, &mut scratch).unwrap();
        assert!(whole(&volume, &mut dev, &mut scratch, "a").unwrap() == data[0]);
        assert!(whole(&volume, &mut dev, &mut scratch, "b").unwrap() == data[1]);
        assert!(volume.find("small").is_some());
    }

    #[test]
    fn there_are_places_for_so_many_and_a_volume_mounted_again_knows_none() {
        let (mut dev, volume, mut scratch) = fresh(300);
        let mut slot = Some(volume);
        let volume = slot.as_mut().unwrap();
        volume.write(&mut dev, &mut scratch, "f", b"f").unwrap();
        for id in 1..=HOLDS as u64 {
            volume.hold(id, "f").unwrap();
        }
        assert_eq!(volume.hold(99, "f"), Err(Error::DirectoryFull));
        assert_eq!(volume.hold(0, "g"), Err(Error::NotFound));
        // Many holds of one file cost no room.
        assert_eq!(volume.free_blocks(), 300 - 4);
        Volume::mount_into(&mut slot, &mut dev, &mut scratch).unwrap();
        let volume = slot.as_mut().unwrap();
        assert_eq!(volume.check_hold(&mut dev, &mut scratch, 9, 1), Err(Error::Remount));
        volume.let_go(1);
        const { assert!(MAX_FILES >= HOLDS) };
    }
}
