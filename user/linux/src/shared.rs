//! Memory with a number (`memfd_create`, ADR-0558). A program maps it, writes
//! there, and gives the number to who shall see that: here the windows' server,
//! which is in this same process.
//!
//! Each page is at one place at a time: where the program has it mapped shared,
//! or else in here. So whoever reads by the number sees what was written. The
//! same part mapped twice is mapped once, and both are told the one address.

use alloc::{boxed::Box, collections::BTreeMap, rc::Rc, vec::Vec};
use core::cell::{Cell, RefCell};

use crate::{
    files::Body,
    linux::{Answer, Linux},
    open::{Kind, Open, flag},
    process::{Out, Way},
    time,
};
use wolfos_linuxabi::{PAGE, errno::*, space::WRITE};

/// What of a file is somewhere in memory, and whether what is written there is
/// the file's.
#[derive(Clone)]
pub struct Source {
    pub body: Rc<Body>,
    pub shared: bool,
}

enum Place {
    Here(Box<[u8]>),
    /// The address of a page that is there and mapped shared.
    Mapped(u64),
}

pub struct Memory {
    size: Cell<u64>,
    pub date: Cell<u64>,
    /// `F_SEAL_*`
    seals: Cell<u32>,
    pages: RefCell<BTreeMap<u64, Place>>,
}

mod seal {
    pub const SEAL: u32 = 1;
    pub const SHRINK: u32 = 2;
    pub const GROW: u32 = 4;
    pub const WRITE: u32 = 8;
    pub const ALL: u32 = 15;
}

fn fresh() -> Result<Box<[u8]>, u64> {
    let mut page = Vec::new();
    page.try_reserve_exact(PAGE as usize).map_err(|_| ENOSPC)?;
    page.resize(PAGE as usize, 0);
    Ok(page.into())
}

impl Place {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Here(bytes) => bytes,
            // SAFETY: a page of the program's that is there: `let_go` is asked
            // before any such page goes. The program stands still.
            Self::Mapped(at) => unsafe { core::slice::from_raw_parts(*at as *const u8, PAGE as usize) },
        }
    }
}

impl Memory {
    fn new(seals: u32) -> Self {
        Self { size: Cell::new(0), date: Cell::new(time::day() / time::SECOND), seals: Cell::new(seals), pages: RefCell::default() }
    }
    pub fn size(&self) -> u64 {
        self.size.get()
    }
    /// The parts of pages between two places: which page, from where in it, and
    /// how much.
    fn parts(at: u64, length: usize) -> impl Iterator<Item = (u64, usize, usize)> {
        let end = at.saturating_add(length as u64);
        (at / PAGE..end.div_ceil(PAGE)).map(move |page| {
            let from = at.max(page * PAGE);
            (page, (from % PAGE) as usize, (end.min(page * PAGE + PAGE) - from) as usize)
        })
    }
    pub fn read(&self, at: u64, to: &mut [u8]) -> usize {
        let count = self.size().saturating_sub(at).min(to.len() as u64) as usize;
        let pages = self.pages.borrow();
        let mut to = &mut to[..count];
        for (page, from, length) in Self::parts(at, count) {
            let (now, rest) = to.split_at_mut(length);
            match pages.get(&page) {
                Some(place) => now.copy_from_slice(&place.bytes()[from..from + length]),
                None => now.fill(0),
            }
            to = rest;
        }
        count
    }
    pub fn write(&self, at: u64, from: &[u8]) -> Result<(), u64> {
        if self.seals.get() & seal::WRITE != 0 {
            return Err(EPERM);
        }
        let end = at.checked_add(from.len() as u64).ok_or(EFBIG)?;
        if end > self.size() {
            self.cut(end)?;
        }
        let mut pages = self.pages.borrow_mut();
        let mut from = from;
        for (page, begin, length) in Self::parts(at, from.len()) {
            let (now, rest) = from.split_at(length);
            let place = match pages.entry(page) {
                alloc::collections::btree_map::Entry::Occupied(there) => there.into_mut(),
                alloc::collections::btree_map::Entry::Vacant(free) => free.insert(Place::Here(fresh()?)),
            };
            match place {
                Place::Here(bytes) => bytes[begin..begin + length].copy_from_slice(now),
                // SAFETY: as in `bytes`; it is mapped to be written, or WolfOS
                // stops this program, which nothing else depends on.
                Place::Mapped(at) => unsafe { core::ptr::copy_nonoverlapping(now.as_ptr(), (*at as *mut u8).add(begin), length) },
            }
            from = rest;
        }
        self.date.set(time::day() / time::SECOND);
        Ok(())
    }
    pub fn cut(&self, size: u64) -> Result<(), u64> {
        let before = self.size();
        if size > i64::MAX as u64 {
            return Err(EFBIG);
        }
        if size > before && self.seals.get() & seal::GROW != 0 || size < before && self.seals.get() & seal::SHRINK != 0 {
            return Err(EPERM);
        }
        let mut pages = self.pages.borrow_mut();
        if size < before {
            // A page that is mapped can't be taken from the program.
            if pages.range(size / PAGE..).any(|(_, place)| matches!(place, Place::Mapped(_))) {
                return Err(EBUSY);
            }
            pages.split_off(&size.div_ceil(PAGE));
            if let Some(Place::Here(bytes)) = pages.get_mut(&(size / PAGE)) {
                bytes[(size % PAGE) as usize..].fill(0);
            }
        }
        self.size.set(size);
        Ok(())
    }

    /// Pages from `offset` on are at `at` from now on, which are there, zeroed
    /// and to be written. False: they are behind its end.
    pub fn map(&self, offset: u64, at: u64, room: &mut [u8]) -> bool {
        if offset >= self.size() {
            return false;
        }
        let mut pages = self.pages.borrow_mut();
        for (n, room) in (0..).zip(room.chunks_mut(PAGE as usize)) {
            if let Some(place) = pages.get(&(offset / PAGE + n)) {
                room.copy_from_slice(place.bytes());
            }
            pages.insert(offset / PAGE + n, Place::Mapped(at + n * PAGE));
        }
        true
    }
    /// The page at `at`, which was mapped there already.
    pub fn is_mapped(&self, offset: u64, at: u64) {
        self.pages.borrow_mut().insert(offset / PAGE, Place::Mapped(at));
    }
    /// What is at `at` is needed for something else.
    fn let_go(&self, offset: u64, at: u64) -> Result<(), u64> {
        if let Some(place) = self.pages.borrow_mut().get_mut(&(offset / PAGE))
            && matches!(place, Place::Mapped(mapped) if *mapped == at)
        {
            let mut page = fresh()?;
            page.copy_from_slice(place.bytes());
            *place = Place::Here(page);
        }
        Ok(())
    }

    /// For a process that is a copy: from then on each has its own.
    pub fn show(&self, out: &mut Out<'_>) -> Result<(), u64> {
        let pages = self.pages.borrow();
        for number in [self.size(), self.date.get(), self.seals.get().into(), pages.len() as u64] {
            out.number(number)?;
        }
        for (&page, place) in pages.iter() {
            out.number(page)?;
            out.give(place.bytes())?;
        }
        Ok(())
    }
    pub fn shown(way: &mut impl Way) -> Result<Self, u64> {
        let (size, date, seals) = (way.number(0)?, way.number(0)?, way.number(0)?);
        let this = Self::new(seals as u32);
        (this.size.set(size), this.date.set(date));
        for _ in 0..way.number(0)? {
            let (page, mut bytes) = (way.number(0)?, fresh()?);
            way.bytes(&mut bytes)?;
            this.pages.borrow_mut().insert(page, Place::Here(bytes));
        }
        Ok(this)
    }
}

impl Linux {
    /// `memfd_create`
    pub fn memory_file(&mut self, name: u64, flags: u64) -> Answer {
        let name = self.string(name, 250)?;
        // CLOEXEC, ALLOW_SEALING; and one that only says that nobody starts it.
        if flags & !(1 | 2 | 8) != 0 {
            return Err(EINVAL.into());
        }
        let memory = Memory::new(if flags & 2 == 0 { seal::SEAL } else { 0 });
        let full = alloc::format!("/memfd:{} (deleted)", alloc::string::String::from_utf8_lossy(&name));
        Ok(self.table.add(Open::new(Kind::File(Rc::new(Body::Memory(memory))), &full, flag::RDWR), flags & 1 != 0, 0)?)
    }
    /// `fcntl(F_ADD_SEALS)`, or `F_GET_SEALS`
    pub fn seals(&mut self, open: &Open, new: Option<u64>) -> Answer {
        let Kind::File(body) = &open.kind else { return Err(EINVAL.into()) };
        let Body::Memory(memory) = &**body else { return Err(EINVAL.into()) };
        let Some(new) = new else { return Ok(memory.seals.get().into()) };
        if new & !u64::from(seal::ALL) != 0 {
            return Err(EINVAL.into());
        }
        if memory.seals.get() & seal::SEAL != 0 {
            return Err(EPERM.into());
        }
        if new as u32 & seal::WRITE != 0 && self.space.regions().any(|(_, _, prot, source)| prot & WRITE != 0 && source.is_some_and(|(s, _)| s.shared && Rc::ptr_eq(&s.body, body))) {
            return Err(EBUSY.into());
        }
        memory.seals.set(memory.seals.get() | new as u32);
        Ok(0)
    }

    /// The parts of shared memory between two addresses: from, to, what, and
    /// where in it.
    fn shared(&self, at: u64, end: u64) -> Vec<(u64, u64, Rc<Body>, u64)> {
        let regions = self.space.regions().filter_map(|(from, to, _, source)| source.map(|(source, offset)| (from, to, source, offset)));
        regions
            .filter(|(from, to, source, _)| source.shared && *from < end && *to > at)
            .map(|(from, to, source, offset)| {
                let first = from.max(at);
                (first, to.min(end), source.body.clone(), offset + (first - from))
            })
            .collect()
    }
    /// Whether some of it is: what is there is not forgotten then.
    pub fn has_shared(&self, at: u64, length: u64) -> bool {
        !self.shared(at, at.saturating_add(length)).is_empty()
    }
    /// Before pages between two addresses go: what others see of them stays.
    pub fn let_go(&mut self, at: u64, length: u64) -> Result<(), u64> {
        let Some(end) = at.checked_add(length).and_then(|end| end.checked_next_multiple_of(PAGE)) else { return Ok(()) };
        for (from, to, body, offset) in self.shared(at & !(PAGE - 1), end) {
            if let Body::Memory(memory) = &*body {
                for page in (0..to - from).step_by(PAGE as usize) {
                    memory.let_go(offset + page, from + page)?;
                }
            }
        }
        Ok(())
    }
    /// Pages this process has as a copy are where its shared memory is.
    pub fn have_shared(&mut self) {
        let there = self.space.present();
        for (from, to, body, offset) in self.shared(0, u64::MAX) {
            let Body::Memory(memory) = &*body else { continue };
            for page in there.iter().flat_map(|&(at, count)| (0..count).map(move |n| at + n * PAGE)).filter(|page| (from..to).contains(page)) {
                memory.is_mapped(offset + (page - from), page);
            }
        }
    }

    /// `mmap` of such memory, for all who have it.
    pub fn map_shared(&mut self, at: Option<u64>, length: u64, prot: u8, body: &Rc<Body>, offset: u64) -> Answer {
        let Body::Memory(memory) = &**body else { return Err(ENODEV.into()) };
        if prot & WRITE != 0 && memory.seals.get() & seal::WRITE != 0 {
            return Err(EPERM.into());
        }
        let length = length.checked_next_multiple_of(PAGE).filter(|&n| n != 0).ok_or(EINVAL)?;
        let end = offset.checked_add(length).ok_or(EINVAL)?;
        let known = self.shared(0, u64::MAX).into_iter().filter(|(.., other, _)| Rc::ptr_eq(other, body)).find(|(from, to, _, o)| *o < end && o + (to - from) > offset);
        if let Some((from, to, _, begin)) = known {
            // It is somewhere: that is the address, if all of it is.
            if at.is_some() || begin > offset || begin + (to - from) < end {
                return Err(ENODEV.into());
            }
            let there = from + (offset - begin);
            if prot & WRITE != 0 {
                self.space.protect(there, length, prot)?;
            }
            self.twice.push((there, length));
            return Ok(there);
        }
        if let Some(at) = at {
            self.let_go(at, length)?;
        }
        Ok(self.space.map(at, length, prot, Some((Source { body: body.clone(), shared: true }, offset)))?)
    }
    /// `munmap`
    pub fn unmap(&mut self, at: u64, length: u64) -> Answer {
        let whole = length.checked_next_multiple_of(PAGE).unwrap_or(0);
        if let Some(n) = self.twice.iter().position(|&twice| twice == (at, whole)) {
            self.twice.swap_remove(n);
            return Ok(0);
        }
        self.let_go(at, length)?;
        Ok(self.space.unmap(at, length).map(|()| 0)?)
    }
    /// `mremap` of it; None if it is none.
    pub fn move_shared(&mut self, at: u64, old: u64, new: u64, may_move: bool) -> Option<Answer> {
        let old = old.checked_next_multiple_of(PAGE)?;
        let [(from, to, body, offset)] = &self.shared(at, at.checked_add(old)?)[..] else { return None };
        if (*from, *to) != (at, at + old) || new == 0 {
            return Some(Err(EINVAL.into()));
        }
        let prot = self.space.regions().find(|(from, to, ..)| (from..to).contains(&&at)).map_or(0, |(_, _, prot, _)| prot);
        let mut again = || {
            self.unmap(at, old)?;
            let place = Some(at).filter(|&at| self.space.is_free(at, new));
            if place.is_none() && !may_move {
                self.map_shared(Some(at), old, prot, body, *offset)?;
                return Err(ENOMEM.into());
            }
            self.map_shared(place, new, prot, body, *offset)
        };
        Some(again())
    }
}
