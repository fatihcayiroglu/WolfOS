//! A Linux program's memory: which addresses it has, what for, and which of
//! their pages there are yet.
//!
//! WolfOS gives a process few pages, and wide windows of addresses for them
//! (ADR-0574). Linux' programs ask for much more than they use, so a page is
//! made when it is first used: by the program, which faults, or by a call that
//! is to read or write there. No page is ever written and executed at once.

use alloc::{boxed::Box, collections::BTreeMap, vec::Vec};

use crate::{PAGE, errno::*, up};

pub const READ: u8 = 1;
pub const WRITE: u8 = 2;
pub const EXEC: u8 = 4;

/// Pages made at once around the one that was needed.
const TOGETHER: u64 = 16;

/// The process's pages, as its system calls reach them.
pub trait Pages {
    /// What a file's part in memory is read from.
    type Source: Clone;
    /// Fresh zeroed pages to read and write. Whether there was memory.
    fn map(&mut self, at: u64, count: u64) -> bool;
    fn unmap(&mut self, at: u64, count: u64);
    /// Pages that are there: `READ`, with `WRITE` or `EXEC`.
    fn protect(&mut self, at: u64, count: u64, prot: u8);
    /// Read a file into pages that can be written; what is behind its end
    /// stays zero. Whether it could be read.
    fn fill(&mut self, source: &Self::Source, offset: u64, at: u64, length: u64) -> bool;
    /// A page's bytes, and back into one that can be written.
    fn take(&mut self, at: u64) -> Box<[u8]>;
    fn give(&mut self, at: u64, bytes: &[u8]);
}

struct Region<S> {
    end: u64,
    prot: u8,
    /// The file it is from, and where in it the region begins.
    source: Option<(S, u64)>,
}

/// Why memory can't be used as wanted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    /// Nothing is there.
    Nothing,
    /// Something is, but not for that.
    Forbidden,
    /// There is no memory left for it.
    Full,
    /// Its file could not be read.
    File,
}

pub struct Space<P: Pages> {
    pub pages: P,
    /// The addresses that are the program's: from, to. What it gives no place is put
    /// in the first that has room.
    windows: Vec<(u64, u64)>,
    /// Nothing without a place is put above this, while there is room below.
    high: u64,
    regions: BTreeMap<u64, Region<P::Source>>,
    there: There,
    /// What was in pages that nobody may use for now.
    kept: BTreeMap<u64, Box<[u8]>>,
}

/// Which pages there are, by their numbers: a bit for each, for every 512 that have any.
#[derive(Default)]
struct There(BTreeMap<u64, [u64; 8]>);

impl There {
    fn holds(&self, page: u64) -> bool {
        self.next(page, page + 1, true) == page
    }
    /// The first page from `page` on that is there, or that is not; `end` if none is before it.
    fn next(&self, mut page: u64, end: u64, is: bool) -> u64 {
        while page < end {
            let Some(bits) = self.0.get(&(page / 512)) else {
                if !is {
                    return page;
                }
                page = self.0.range(page / 512..).next().map_or(end, |(&part, _)| part * 512);
                continue;
            };
            let word = bits[(page % 512 / 64) as usize];
            let left = if is { word } else { !word } >> (page % 64);
            if left != 0 {
                return end.min(page + u64::from(left.trailing_zeros()));
            }
            page = (page / 64 + 1) * 64;
        }
        end
    }
    fn set(&mut self, first: u64, count: u64, is: bool) {
        let (mut page, end) = (first, first + count);
        while page < end {
            let stop = end.min((page / 64 + 1) * 64);
            let mask = (u64::MAX >> (64 - (stop - page))) << (page % 64);
            let bits = self.0.entry(page / 512).or_default();
            let word = &mut bits[(page % 512 / 64) as usize];
            *word = if is { *word | mask } else { *word & !mask };
            if *bits == [0; 8] {
                self.0.remove(&(page / 512));
            }
            page = stop;
        }
    }
}

/// What the processor can do of what is asked; EACCES for memory that is
/// written and executed.
fn allowed(prot: u8) -> Result<u8, u64> {
    if prot & (WRITE | EXEC) == WRITE | EXEC {
        return Err(EACCES);
    }
    Ok(if prot == 0 { 0 } else { prot & 7 | READ })
}

impl<P: Pages> Space<P> {
    /// These addresses are the program's, from and to; and see `high`.
    pub fn new(pages: P, windows: Vec<(u64, u64)>, high: u64) -> Self {
        Self { pages, windows, high, regions: BTreeMap::new(), there: There::default(), kept: BTreeMap::new() }
    }
    /// Nothing is there any more.
    pub fn clear(&mut self, high: u64) {
        let all: Vec<(u64, u64)> = self.regions.iter().map(|(&at, region)| (at, region.end)).collect();
        for (at, end) in all {
            self.drop_pages(at, end);
        }
        self.regions.clear();
        self.high = high;
    }

    /// A whole number of pages at a page, inside; EINVAL.
    fn range(&self, at: u64, length: u64) -> Result<(u64, u64), u64> {
        let end = up(length).and_then(|length| at.checked_add(length)).ok_or(EINVAL)?;
        if at % PAGE != 0 || length == 0 {
            return Err(EINVAL);
        }
        if self.windows.iter().any(|&(from, to)| from <= at && end <= to) { Ok((at, end)) } else { Err(ENOMEM) }
    }

    /// Room for `length` bytes below `limit` with a page free on each side, as high as there
    /// is.
    pub fn room(&self, length: u64, limit: u64) -> Option<u64> {
        let length = up(length)?.checked_add(PAGE)?;
        let within = |limit: u64| self.windows.iter().find_map(|&(from, to)| self.room_in(from, to.min(limit), length));
        within(limit.min(self.high)).or_else(|| within(limit))
    }
    fn room_in(&self, from: u64, to: u64, length: u64) -> Option<u64> {
        if to <= from {
            return None;
        }
        let mut top = to;
        for (&at, region) in self.regions.range(from..to).rev() {
            if top.checked_sub(region.end).is_some_and(|free| free >= length + PAGE) {
                break;
            }
            top = at;
        }
        let low = self.regions.range(from..top).next_back().map_or(from, |(_, r)| r.end);
        (top - low >= length + if low == from { 0 } else { PAGE }).then(|| top - length)
    }

    /// Give the program `length` bytes, at `at` if it says so, where nothing of
    /// what was there is left. Where it is.
    pub fn map(&mut self, at: Option<u64>, length: u64, prot: u8, source: Option<(P::Source, u64)>) -> Result<u64, u64> {
        let prot = allowed(prot)?;
        if length == 0 || source.as_ref().is_some_and(|(_, offset)| offset % PAGE != 0) {
            return Err(EINVAL);
        }
        let at = match at {
            Some(at) => {
                self.unmap(at, length)?;
                at
            }
            None => self.room(length, u64::MAX).ok_or(ENOMEM)?,
        };
        let (at, end) = self.range(at, length)?;
        self.regions.insert(at, Region { end, prot, source });
        Ok(at)
    }

    /// Is all of it free?
    pub fn is_free(&self, at: u64, length: u64) -> bool {
        self.range(at, length).is_ok_and(|(at, end)| self.regions.range(..end).next_back().is_none_or(|(_, r)| r.end <= at))
    }

    /// Have a region begin at `at`, if one goes over it.
    fn cut(&mut self, at: u64) {
        let Some((&start, region)) = self.regions.range_mut(..at).next_back() else { return };
        if region.end <= at {
            return;
        }
        let behind = Region { end: region.end, prot: region.prot, source: region.source.as_ref().map(|(s, offset)| (s.clone(), offset + (at - start))) };
        region.end = at;
        self.regions.insert(at, behind);
    }

    /// Do `f` for each run of pages between `at` and `end` that are there.
    fn runs(&mut self, at: u64, end: u64, mut f: impl FnMut(&mut Self, u64, u64)) {
        let (mut page, end) = (at / PAGE, end / PAGE);
        loop {
            page = self.there.next(page, end, true);
            if page == end {
                return;
            }
            let next = self.there.next(page, end, false);
            f(self, page * PAGE, next - page);
            page = next;
        }
    }

    /// The pages go; the region stays.
    fn drop_pages(&mut self, at: u64, end: u64) {
        self.runs(at, end, |space, at, count| {
            space.pages.unmap(at, count);
            space.there.set(at / PAGE, count, false);
        });
        let gone: Vec<u64> = self.kept.range(at..end).map(|(&at, _)| at).collect();
        for at in gone {
            self.kept.remove(&at);
        }
    }

    pub fn unmap(&mut self, at: u64, length: u64) -> Result<(), u64> {
        let (at, end) = self.range(at, length)?;
        self.cut(at);
        self.cut(end);
        self.drop_pages(at, end);
        let gone: Vec<u64> = self.regions.range(at..end).map(|(&at, _)| at).collect();
        for at in gone {
            self.regions.remove(&at);
        }
        Ok(())
    }

    /// Whether there is a region for every byte.
    fn whole(&self, at: u64, end: u64) -> bool {
        let mut reached = at;
        if let Some((_, before)) = self.regions.range(..=at).next_back() {
            reached = reached.max(before.end);
        }
        for (&start, region) in self.regions.range(at..end) {
            if start > reached {
                return false;
            }
            reached = reached.max(region.end);
        }
        reached >= end && self.regions.range(..=at).next_back().is_some_and(|(_, r)| r.end > at)
    }

    pub fn protect(&mut self, at: u64, length: u64, prot: u8) -> Result<(), u64> {
        let prot = allowed(prot)?;
        if length == 0 {
            return Ok(());
        }
        let (at, end) = self.range(at, length)?;
        if !self.whole(at, end) {
            return Err(ENOMEM);
        }
        self.cut(at);
        self.cut(end);
        for (_, region) in self.regions.range_mut(at..end) {
            region.prot = prot;
        }
        if prot != 0 {
            self.runs(at, end, |space, at, count| space.pages.protect(at, count, prot));
            return Ok(());
        }
        // WolfOS has no pages that nobody may use: they go, and what was in
        // them is kept.
        self.runs(at, end, |space, at, count| {
            for page in (0..count).map(|n| at + n * PAGE) {
                let bytes = space.pages.take(page);
                space.kept.insert(page, bytes);
            }
            space.pages.unmap(at, count);
            space.there.set(at / PAGE, count, false);
        });
        Ok(())
    }

    /// The program doesn't need what is there any more: it reads as when it was
    /// new.
    pub fn forget(&mut self, at: u64, length: u64) -> Result<(), u64> {
        let (at, end) = self.range(at, length)?;
        if !self.whole(at, end) {
            return Err(ENOMEM);
        }
        self.drop_pages(at, end);
        Ok(())
    }

    /// What there is, for a copy of it: where each part begins and ends, for
    /// what it is, and what it is from.
    pub fn regions(&self) -> impl Iterator<Item = (u64, u64, u8, Option<(&P::Source, u64)>)> {
        self.regions.iter().map(|(&at, r)| (at, r.end, r.prot, r.source.as_ref().map(|(s, offset)| (s, *offset))))
    }
    /// The pages there are: where, and how many, all of one region.
    pub fn present(&self) -> Vec<(u64, u64)> {
        let mut all = Vec::new();
        for (&start, region) in &self.regions {
            let (mut page, end) = (start / PAGE, region.end / PAGE);
            loop {
                page = self.there.next(page, end, true);
                if page == end {
                    break;
                }
                let next = self.there.next(page, end, false);
                all.push((page * PAGE, next - page));
                page = next;
            }
        }
        all
    }
    /// What is in pages that nobody may use for now.
    pub fn kept(&self) -> impl Iterator<Item = (u64, &[u8])> {
        self.kept.iter().map(|(&at, bytes)| (at, &bytes[..]))
    }
    /// Whether the program may write there.
    pub fn is_written(&self, at: u64) -> bool {
        self.regions.range(..=at).next_back().is_some_and(|(_, r)| r.end > at && r.prot & WRITE != 0)
    }
    /// Pages of a region that `fill` puts something in, which this is a copy of.
    pub fn adopt(&mut self, at: u64, count: u64, fill: impl FnOnce(&mut P) -> bool) -> Result<(), u64> {
        let (at, end) = self.range(at, count.checked_mul(PAGE).ok_or(EINVAL)?)?;
        let prot = self.regions.range(..=at).next_back().filter(|(_, r)| r.end >= end).map(|(_, r)| r.prot).ok_or(EINVAL)?;
        if self.there.next(at / PAGE, end / PAGE, true) != end / PAGE {
            return Err(EINVAL);
        }
        if !self.pages.map(at, count) {
            return Err(ENOMEM);
        }
        self.there.set(at / PAGE, count, true);
        if !fill(&mut self.pages) {
            return Err(EIO);
        }
        if prot & WRITE == 0 {
            self.pages.protect(at, count, prot);
        }
        Ok(())
    }
    /// The same for one that nobody may use for now.
    pub fn keep(&mut self, at: u64, bytes: Box<[u8]>) {
        self.kept.insert(at, bytes);
    }

    /// Have all pages from `at` on there to be used so. It says where it is
    /// not so.
    pub fn touch(&mut self, at: u64, length: u64, want: u8) -> Result<(), (u64, Fault)> {
        if length == 0 {
            return Ok(());
        }
        let end = at.checked_add(length).ok_or((at, Fault::Nothing))?;
        let mut page = at & !(PAGE - 1);
        while page < end {
            let Some((&start, region)) = self.regions.range(..=page).next_back().filter(|(_, r)| r.end > page) else {
                return Err((page.max(at), Fault::Nothing));
            };
            if region.prot & want != want || region.prot == 0 {
                return Err((page.max(at), Fault::Forbidden));
            }
            let until = region.end.min(up(end).unwrap_or(u64::MAX));
            if self.there.holds(page / PAGE) {
                page = self.there.next(page / PAGE, until / PAGE, false) * PAGE;
                continue;
            }
            // Not only what is needed now: the next is mostly needed too.
            let stop = (page + TOGETHER * PAGE).min(region.end).max(until);
            let stop = self.there.next(page / PAGE, stop / PAGE, true) * PAGE;
            let (prot, source) = (region.prot, region.source.as_ref().map(|(s, offset)| (s.clone(), offset + (page - start))));
            let mut count = (stop - page) / PAGE;
            if !self.pages.map(page, count) {
                count = 1;
                if !self.pages.map(page, 1) {
                    return Err((page.max(at), Fault::Full));
                }
            }
            self.there.set(page / PAGE, count, true);
            if let Some((source, offset)) = source
                && !self.pages.fill(&source, offset, page, count * PAGE)
            {
                self.pages.unmap(page, count);
                self.there.set(page / PAGE, count, false);
                return Err((page.max(at), Fault::File));
            }
            for at in (0..count).map(|n| page + n * PAGE) {
                if let Some(bytes) = self.kept.remove(&at) {
                    self.pages.give(at, &bytes);
                }
            }
            if prot & WRITE == 0 {
                self.pages.protect(page, count, prot);
            }
            page += count * PAGE;
        }
        Ok(())
    }

    /// `mremap`: another length, and another place if it `may_move`.
    pub fn resize(&mut self, at: u64, old: u64, new: u64, may_move: bool) -> Result<u64, u64> {
        let (at, end) = self.range(at, old).map_err(|_| EINVAL)?;
        let new = up(new).filter(|&n| n != 0).ok_or(EINVAL)?;
        if !self.whole(at, end) {
            return Err(EFAULT);
        }
        let wanted = at.checked_add(new).ok_or(ENOMEM)?;
        if wanted <= end {
            if wanted < end {
                self.unmap(wanted, end - wanted)?;
            }
            return Ok(at);
        }
        let (&start, region) = self.regions.range(..=at).next_back().ok_or(EFAULT)?;
        let (prot, source, one) = (region.prot, region.source.as_ref().map(|(s, offset)| (s.clone(), offset + (at - start))), region.end >= end);
        if !one || source.is_some() && new > end - at {
            // Not of one kind all through, or longer than its file was mapped:
            // C libraries ask for neither.
            return Err(EINVAL);
        }
        // One page behind it stays free, as with everything.
        if self.is_free(end, wanted - end + PAGE) || self.windows.iter().any(|&(_, to)| to == wanted) && self.is_free(end, wanted - end) {
            self.cut(at);
            if let Some(region) = self.regions.get_mut(&at) {
                region.end = wanted;
            }
            return Ok(at);
        }
        if !may_move {
            return Err(ENOMEM);
        }
        let to = self.map(None, new, READ | WRITE, None)?;
        let mut done = Ok(());
        let mut pages = Vec::new();
        self.runs(at, end, |_, at, count| pages.extend((0..count).map(|n| at + n * PAGE)));
        // One by one, so that both are there only for as long.
        for page in pages {
            let bytes = self.pages.take(page);
            let place = to + (page - at);
            if self.touch(place, PAGE, WRITE).is_err() {
                done = Err(ENOMEM);
                break;
            }
            self.pages.give(place, &bytes);
        }
        if done.is_err() {
            self.unmap(to, new)?;
            return Err(ENOMEM);
        }
        self.unmap(at, end - at)?;
        self.protect(to, new, prot)?;
        Ok(to)
    }

    /// Every region: where it is and what for.
    pub fn each(&self) -> impl Iterator<Item = (u64, u64, u8)> + '_ {
        self.regions.iter().map(|(&at, r)| (at, r.end, r.prot))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use std::collections::HashMap;

    /// Pages as WolfOS has them: nothing twice, nothing that is not there.
    #[derive(Default)]
    struct Machine {
        pages: HashMap<u64, (u8, Vec<u8>)>,
        most: usize,
    }
    impl Pages for Machine {
        type Source = Vec<u8>;
        fn map(&mut self, at: u64, count: u64) -> bool {
            if self.pages.len() + count as usize > self.most {
                return false;
            }
            for n in 0..count {
                assert!(self.pages.insert(at + n * PAGE, (READ | WRITE, vec![0; 4096])).is_none());
            }
            true
        }
        fn unmap(&mut self, at: u64, count: u64) {
            (0..count).for_each(|n| assert!(self.pages.remove(&(at + n * PAGE)).is_some()));
        }
        fn protect(&mut self, at: u64, count: u64, prot: u8) {
            assert!([1, 3, 5].contains(&prot));
            (0..count).for_each(|n| self.pages.get_mut(&(at + n * PAGE)).unwrap().0 = prot);
        }
        fn fill(&mut self, source: &Vec<u8>, offset: u64, at: u64, length: u64) -> bool {
            for n in 0..length {
                if let Some(&b) = source.get((offset + n) as usize) {
                    self.put(at + n, b);
                }
            }
            true
        }
        fn take(&mut self, at: u64) -> Box<[u8]> {
            self.pages[&at].1.clone().into()
        }
        fn give(&mut self, at: u64, bytes: &[u8]) {
            let page = self.pages.get_mut(&at).unwrap();
            assert_eq!(page.0, 3);
            page.1.copy_from_slice(bytes);
        }
    }
    impl Machine {
        fn put(&mut self, at: u64, b: u8) {
            let page = self.pages.get_mut(&(at & !4095)).unwrap();
            assert_eq!(page.0, 3);
            page.1[(at % 4096) as usize] = b;
        }
        fn get(&self, at: u64) -> u8 {
            self.pages[&(at & !4095)].1[(at % 4096) as usize]
        }
    }

    const FROM: u64 = 0x10_0000;
    const TO: u64 = FROM + 256 * PAGE;
    fn space(most: usize) -> Space<Machine> {
        Space::new(Machine { most, ..Machine::default() }, vec![(FROM, TO)], u64::MAX)
    }

    #[test]
    fn pages_come_when_they_are_used_and_go() {
        let mut s = space(40);
        let a = s.map(None, 100 * PAGE, READ | WRITE, None).unwrap();
        let b = s.map(None, 5000, READ | WRITE, None).unwrap();
        // The highest place, and a page between two.
        assert_eq!((a, b), (TO - 101 * PAGE, a - 3 * PAGE));
        assert!(s.pages.pages.is_empty());
        s.touch(a + 5, 1, WRITE).unwrap();
        assert_eq!(s.pages.pages.len(), 16);
        s.pages.put(a + 5, 7);
        s.touch(a, 20 * PAGE, READ).unwrap();
        assert_eq!((s.pages.get(a + 5), s.pages.pages.len()), (7, 32));
        // Behind its end is nothing, and nothing may be executed.
        assert_eq!(s.touch(a + 99 * PAGE + 4000, 200, READ), Err((a + 100 * PAGE, Fault::Nothing)));
        assert_eq!(s.touch(a, 1, EXEC), Err((a, Fault::Forbidden)));
        assert_eq!(s.touch(0, 1, READ), Err((0, Fault::Nothing)));
        assert_eq!(s.touch(u64::MAX, 2, READ), Err((u64::MAX, Fault::Nothing)));
        // As much as there is, one by one at last.
        assert_eq!(s.touch(a + 60 * PAGE, 40 * PAGE, READ).unwrap_err().1, Fault::Full);
        assert!(s.pages.pages.len() <= 40);
        s.unmap(a, 100 * PAGE).unwrap();
        assert!(s.pages.pages.is_empty());
        assert_eq!(s.touch(a, 1, READ), Err((a, Fault::Nothing)));
    }

    #[test]
    fn a_library_is_laid_over_the_room_kept_for_it() {
        let mut s = space(100);
        let file: Vec<u8> = (0..20_000u32).map(|n| (n / 7) as u8).collect();
        let at = s.map(None, 10 * PAGE, READ, Some((file.clone(), 0))).unwrap();
        s.map(Some(at + PAGE), 2 * PAGE, READ | EXEC, Some((file.clone(), 4096))).unwrap();
        s.map(Some(at + 4 * PAGE), PAGE, READ | WRITE, Some((file.clone(), 4 * 4096))).unwrap();
        s.map(Some(at + 5 * PAGE), 5 * PAGE, READ | WRITE, None).unwrap();
        s.touch(at, 10 * PAGE, READ).unwrap();
        for n in [0, 4095, 4096, 12287, 12288, 16384, 19999, 20000, 20479, 30000] {
            assert_eq!(s.pages.get(at + n), file.get(n as usize).copied().unwrap_or(0), "{n}");
        }
        let prots: Vec<u8> = (0..10).map(|n| s.pages.pages[&(at + n * PAGE)].0).collect();
        assert_eq!(prots, [1, 5, 5, 1, 3, 3, 3, 3, 3, 3]);
        assert_eq!(s.map(None, 4096, WRITE | EXEC, None), Err(EACCES));
        assert_eq!(s.protect(at, PAGE, 7), Err(EACCES));
    }

    #[test]
    fn protection_changes_and_keeps_what_is_there() {
        let mut s = space(100);
        let at = s.map(None, 10 * PAGE, READ | WRITE, None).unwrap();
        s.touch(at, 10 * PAGE, WRITE).unwrap();
        for n in 0..10 {
            s.pages.put(at + n * PAGE, n as u8 + 1);
        }
        // A guard page, as C libraries put one below a stack.
        s.protect(at + 2 * PAGE, PAGE, 0).unwrap();
        assert!(!s.pages.pages.contains_key(&(at + 2 * PAGE)));
        assert_eq!(s.touch(at, 10 * PAGE, READ), Err((at + 2 * PAGE, Fault::Forbidden)));
        s.protect(at, 4 * PAGE, READ).unwrap();
        s.touch(at, 10 * PAGE, READ).unwrap();
        assert_eq!((0..10).map(|n| s.pages.get(at + n * PAGE)).collect::<Vec<_>>(), (1..=10).collect::<Vec<_>>());
        assert_eq!(s.touch(at + 3 * PAGE, 2 * PAGE, WRITE), Err((at + 3 * PAGE, Fault::Forbidden)));
        assert_eq!(s.protect(at, 11 * PAGE, READ), Err(ENOMEM));
        assert_eq!(s.protect(at + 1, PAGE, READ), Err(EINVAL));
        // Forgotten, it is new again.
        s.forget(at + 5 * PAGE, PAGE).unwrap();
        s.touch(at + 5 * PAGE, 1, READ).unwrap();
        assert_eq!((s.pages.get(at + 5 * PAGE), s.pages.get(at + 6 * PAGE)), (0, 7));
    }

    #[test]
    fn a_copy_has_the_same_and_is_its_own() {
        let mut s = space(100);
        let file = vec![6u8; 9000];
        let code = s.map(None, 3 * PAGE, READ | EXEC, Some((file, 0))).unwrap();
        let data = s.map(None, 40 * PAGE, READ | WRITE, None).unwrap();
        s.touch(code, 1, EXEC).unwrap();
        s.touch(data + 20 * PAGE, 2 * PAGE, WRITE).unwrap();
        s.pages.put(data + 21 * PAGE, 8);
        s.protect(data + 21 * PAGE, PAGE, 0).unwrap();
        assert!(s.is_written(data) && !s.is_written(code) && !s.is_written(data + 21 * PAGE) && !s.is_written(TO));

        let mut copy = space(100);
        for (at, end, prot, source) in s.regions() {
            copy.map(Some(at), end - at, prot, source.map(|(file, offset)| (file.clone(), offset))).unwrap();
        }
        let present = s.present();
        assert_eq!(present.iter().map(|(_, count)| *count as usize).sum::<usize>(), s.pages.pages.len());
        for &(at, count) in &present {
            let from = &s.pages;
            copy.adopt(at, count, |to| {
                for n in 0..count {
                    to.give(at + n * PAGE, &from.pages[&(at + n * PAGE)].1);
                }
                true
            })
            .unwrap();
        }
        for (at, bytes) in s.kept() {
            copy.keep(at, bytes.into());
        }
        assert!(copy.pages.pages == s.pages.pages);
        assert!(copy.regions().eq(s.regions()));
        // What nobody could use is there when it may be used again.
        assert_eq!(copy.touch(data + 21 * PAGE, 1, READ), Err((data + 21 * PAGE, Fault::Forbidden)));
        copy.protect(data + 21 * PAGE, PAGE, READ | WRITE).unwrap();
        copy.touch(data + 21 * PAGE, 1, WRITE).unwrap();
        assert_eq!(copy.pages.get(data + 21 * PAGE), 8);
        // Changed in one, it is not in the other.
        copy.pages.put(data + 20 * PAGE, 5);
        assert_eq!(s.pages.get(data + 20 * PAGE), 0);
        // Not twice, not beside a region, not across two, and not more than fits.
        let (at, count) = present[0];
        assert_eq!(copy.adopt(at, count, |_| true), Err(EINVAL));
        assert_eq!(copy.adopt(FROM, 1, |_| true), Err(EINVAL));
        assert_eq!(copy.adopt(code, u64::MAX / 2, |_| true), Err(EINVAL));
        copy.pages.most = copy.pages.pages.len();
        assert_eq!(copy.adopt(data, 1, |_| true), Err(ENOMEM));
        copy.pages.most += 1;
        assert_eq!(copy.adopt(data, 1, |_| false), Err(EIO));
    }

    #[test]
    fn it_grows_in_place_or_moves() {
        let mut s = space(100);
        let high = s.map(None, 4 * PAGE, READ | WRITE, None).unwrap();
        let low = s.map(None, 4 * PAGE, READ | WRITE, None).unwrap();
        s.touch(low, 4 * PAGE, WRITE).unwrap();
        s.pages.put(low + PAGE, 9);
        assert_eq!(s.resize(low, 4 * PAGE, 6 * PAGE, false), Err(ENOMEM));
        let moved = s.resize(low, 4 * PAGE, 6 * PAGE, true).unwrap();
        assert!(moved < low);
        assert_eq!(s.pages.get(moved + PAGE), 9);
        assert!(s.is_free(low, 4 * PAGE));
        s.unmap(high, 4 * PAGE).unwrap();
        // Now there is room behind it.
        assert_eq!(s.resize(moved, 6 * PAGE, 9 * PAGE, false), Ok(moved));
        s.touch(moved + 8 * PAGE, 1, WRITE).unwrap();
        assert_eq!(s.resize(moved, 9 * PAGE, PAGE, false), Ok(moved));
        assert_eq!(s.touch(moved + PAGE, 1, READ), Err((moved + PAGE, Fault::Nothing)));
    }

    /// Addresses by the hundred gigabytes cost nothing until they are used.
    #[test]
    fn wide_windows_are_used_first_and_below_the_place_chance_gave() {
        const WIDE: (u64, u64) = (1 << 40, 3 << 39);
        const HIGH: u64 = WIDE.1 - (5 << 30);
        let mut s = Space::new(Machine { most: 100, ..Machine::default() }, vec![WIDE, (FROM, TO)], HIGH);
        let arena = s.map(None, 128 << 20, 0, None).unwrap();
        assert_eq!(arena, HIGH - (128 << 20) - PAGE);
        s.protect(arena + (64 << 20), 40 * PAGE, READ | WRITE).unwrap();
        s.touch(arena + (64 << 20) + 39 * PAGE, 1, WRITE).unwrap();
        s.pages.put(arena + (64 << 20) + 39 * PAGE, 3);
        // More than is below that place goes above it too, but not more than there is.
        let most = s.map(None, 508 << 30, READ, None);
        assert_eq!(most, Err(ENOMEM));
        s.unmap(arena, 128 << 20).unwrap();
        assert!(s.pages.pages.is_empty() && s.there.0.is_empty());
        let all = s.map(None, 508 << 30, READ | WRITE, None).unwrap();
        assert_eq!(all, WIDE.1 - (508 << 30) - PAGE);
        for at in [0, 200 << 30, (508 << 30) - PAGE] {
            s.touch(all + at, 1, WRITE).unwrap();
        }
        assert_eq!(s.present().len(), 3);
        // Then the other window, which one may also ask for.
        assert_eq!(s.map(None, 8 << 30, READ, None), Err(ENOMEM));
        assert_eq!(s.room(5 * PAGE, 1 << 31), Some(TO - 6 * PAGE));
        assert_eq!(s.room(5 * PAGE, FROM + 40 * PAGE), Some(FROM + 34 * PAGE));
        assert_eq!(s.room(5 * PAGE, FROM), None);
        // Nothing is across two windows, or outside of them.
        assert_eq!(s.map(Some(TO - PAGE), 2 * PAGE, READ, None), Err(ENOMEM));
        assert!(!s.is_free(TO + PAGE, PAGE) && s.is_free(FROM, 256 * PAGE));
        s.clear(u64::MAX);
        assert!(s.pages.pages.is_empty() && s.there.0.is_empty() && s.regions().next().is_none());
    }

    /// Against a plain list of what each page should be.
    #[test]
    fn it_agrees_with_a_plain_list() {
        let mut s = space(4000);
        let mut plain = vec![None::<(u8, u8)>; 256];
        let mut seed = 1u32;
        let mut next = |most: u64| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            u64::from(seed >> 16) % most
        };
        for _ in 0..4000 {
            let (at, count) = (next(240), 1 + next(16));
            let count = count.min(256 - at);
            let (from, prot) = (FROM + at * PAGE, [0, 1, 3, 5][next(4) as usize]);
            let range = at as usize..(at + count) as usize;
            match next(5) {
                0 | 1 => {
                    s.map(Some(from), count * PAGE, prot, None).unwrap();
                    plain[range].fill(Some((prot, 0)));
                }
                2 => {
                    s.unmap(from, count * PAGE).unwrap();
                    plain[range].fill(None);
                }
                3 => {
                    let whole = plain[range.clone()].iter().all(Option::is_some);
                    assert_eq!(s.protect(from, count * PAGE, prot).is_ok(), whole);
                    if whole {
                        plain[range].iter_mut().flatten().for_each(|p| p.0 = prot);
                    }
                }
                _ => {
                    for n in range {
                        let place = FROM + n as u64 * PAGE;
                        let want = match plain[n] {
                            None => Err((place, Fault::Nothing)),
                            Some((3, _)) => Ok(()),
                            Some(_) => Err((place, Fault::Forbidden)),
                        };
                        assert_eq!(s.touch(place, 1, WRITE), want);
                        if want.is_ok() {
                            let b = next(256) as u8;
                            s.pages.put(place, b);
                            plain[n] = Some((3, b));
                        }
                    }
                }
            }
            for (n, page) in plain.iter().enumerate() {
                let place = FROM + n as u64 * PAGE;
                match page {
                    Some((prot, b)) if *prot != 0 => {
                        s.touch(place, 1, READ).unwrap();
                        assert_eq!((s.pages.pages[&place].0, s.pages.get(place)), (*prot, *b));
                    }
                    _ => assert!(!s.pages.pages.contains_key(&place) && s.touch(place, 1, READ).is_err()),
                }
            }
        }
    }
}
