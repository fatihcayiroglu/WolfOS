//! `epoll` and `timerfd` (ADR-0543), and `inotify` (ADR-0563).

use alloc::{
    rc::{Rc, Weak},
    vec::Vec,
};
use core::cell::{Cell, RefCell};

use crate::{
    files,
    linux::{Answer, Linux},
    open::{ERR, HUP, Kind, OUT, Open, flag},
    process::{Out, Way},
    thread::FOREVER,
    time::{self, SECOND, TICK},
};
use wolfos_linuxabi::{
    errno::*,
    notes::Notes,
    path::{self, Place},
    proc::Told,
};

/// Once only; and only when there is news.
const ONCE: u32 = 1 << 30;
const EDGE: u32 = 1 << 31;

struct Watched {
    number: u32,
    open: Weak<Open>,
    wants: u32,
    data: u64,
    /// What it was last told of, and what was new then: to read, to write.
    told: Option<(u16, [u64; 2])>,
}

impl Watched {
    /// What it is to be told of now, and what is new.
    fn news(&self) -> Option<(u16, [u64; 2])> {
        let open = self.open.upgrade()?;
        let is = u32::from(open.ready()) & (self.wants | u32::from(ERR | HUP)) & 0xffff;
        if self.wants & 0xffff == 0 || is == 0 {
            return None;
        }
        // Linux tells an edge when something came, or went and made room. So it
        // is one if something came or the program tried since.
        let news = [open.came() + open.used[0].get(), open.used[1].get()];
        let is = is as u16;
        if self.wants & EDGE != 0
            && let Some((before, old)) = self.told
        {
            let changed = |bits: u16| {
                let (writes, reads) = (bits & OUT, bits & !OUT);
                writes != 0 && news[1] != old[1] || reads != 0 && news[0] != old[0]
            };
            if is & !before == 0 && !changed(is) {
                return None;
            }
        }
        Some((is, news))
    }
}

#[derive(Default)]
pub struct Watch(RefCell<Vec<Watched>>);

impl Watch {
    /// When it is looked at again (`Wait`).
    pub fn looks(&self) -> u64 {
        self.0.borrow().iter().filter_map(|w| w.open.upgrade()).map(|open| open.looks()).min().unwrap_or(FOREVER)
    }
    pub fn is_ready(&self) -> bool {
        self.0.borrow().iter().any(|w| w.news().is_some())
    }
    /// How deep others are within this one.
    fn depth(&self) -> usize {
        let deepest = self.0.borrow().iter().filter_map(|w| w.open.upgrade()).map(|open| if let Kind::Watch(watch) = &open.kind { watch.depth() } else { 0 }).max();
        1 + deepest.unwrap_or(0)
    }
    /// Whether `other` is this one or within it.
    fn has(&self, other: &Watch) -> bool {
        core::ptr::eq(self, other) || self.0.borrow().iter().filter_map(|w| w.open.upgrade()).any(|open| matches!(&open.kind, Kind::Watch(watch) if watch.has(other)))
    }

    /// The list for a process that is a copy: `which` is a file's place there.
    pub fn show(&self, out: &mut Out<'_>, which: impl Fn(&Rc<Open>) -> Option<usize>) -> Result<(), u64> {
        let list = self.0.borrow();
        let there: Vec<_> = list.iter().filter_map(|w| Some((w, which(&w.open.upgrade()?)?))).collect();
        out.number(there.len() as u64)?;
        for (w, at) in there {
            for number in [w.number.into(), at as u64, w.wants.into(), w.data] {
                out.number(number)?;
            }
        }
        Ok(())
    }
    pub fn shown(&self, way: &mut impl Way, opens: &[Rc<Open>]) -> Result<(), u64> {
        for _ in 0..way.number(0)? {
            let [number, at, wants, data] = [way.number(0)?, way.number(0)?, way.number(0)?, way.number(0)?];
            let open = opens.get(at as usize).ok_or(EINVAL)?;
            self.0.borrow_mut().push(Watched { number: number as u32, open: Rc::downgrade(open), wants: wants as u32, data, told: None });
        }
        Ok(())
    }
}

/// `timerfd`: when it rings next, 0 for never, and how often after that.
pub struct Timer {
    next: Cell<u64>,
    every: Cell<u64>,
    /// By the clock of the day rather than the one that never jumps.
    day: Cell<bool>,
}

impl Timer {
    pub fn of(next: u64, every: u64) -> Self {
        Self { next: Cell::new(next), every: Cell::new(every), day: Cell::new(false) }
    }
    pub fn numbers(&self) -> (u64, u64) {
        (self.next.get(), self.every.get())
    }
    /// How often it rang since it was asked.
    pub fn rung(&self) -> u64 {
        let (now, next, every) = (time::running(), self.next.get(), self.every.get());
        if next == 0 || now < next { 0 } else { 1 + (now - next).checked_div(every).unwrap_or(0) }
    }
    /// The tick it rings next.
    pub fn rings(&self) -> u64 {
        let (now, next, every) = (time::running(), self.next.get(), self.every.get());
        match self.rung() {
            _ if next == 0 => FOREVER,
            0 => time::after(next - now),
            _ if every == 0 => FOREVER,
            count => time::after((next + count * every).saturating_sub(now)),
        }
    }
    pub fn take(&self) -> u64 {
        let count = self.rung();
        if count != 0 {
            self.next.set(if self.every.get() == 0 { 0 } else { self.next.get() + count * self.every.get() });
        }
        count
    }
}

/// `inotify`: what is there is looked at so often, in ticks.
const LOOKS: u64 = 50;

#[derive(Default)]
pub struct Noted {
    notes: RefCell<Notes>,
    /// When it is looked at next, and how often it was.
    next: Cell<u64>,
    turn: Cell<usize>,
}

impl Noted {
    fn is_watching(&self) -> bool {
        self.notes.borrow().is_watching()
    }
    /// When it is looked at again (`Wait`).
    pub fn looks(&self) -> u64 {
        if self.is_watching() { self.next.get() } else { FOREVER }
    }
    fn look(&self) {
        let now = wolfos::ticks();
        if self.is_watching() && now >= self.next.get() {
            self.turn.set(self.turn.get().wrapping_add(1));
            self.notes.borrow_mut().look(|full, before| files::there(full, before, self.turn.get()));
            // From when it was done: it may take a while.
            self.next.set(wolfos::ticks() + LOOKS);
        }
    }
    pub fn came(&self) -> u64 {
        self.look();
        self.notes.borrow().count
    }
    /// How many bytes there are to read.
    pub fn held(&self) -> usize {
        self.look();
        self.notes.borrow().held()
    }
    pub fn read(&self, to: &mut [u8]) -> Result<usize, u64> {
        self.look();
        self.notes.borrow_mut().read(to)
    }
    pub fn show(&self, out: &mut Out<'_>) -> Result<(), u64> {
        let notes = self.notes.borrow();
        out.number(notes.list().count() as u64)?;
        for (number, path, wants) in notes.list() {
            out.number(number as u64)?;
            out.text(path)?;
            out.number(wants.into())?;
        }
        Ok(())
    }
    pub fn shown(&self, way: &mut impl Way) -> Result<(), u64> {
        for _ in 0..way.number(0)? {
            let (number, path, wants) = (way.number(0)?, way.text("")?, way.number(0)?);
            let there = files::there(&path, &Default::default(), 0);
            self.notes.borrow_mut().copied(number as i32, &path, wants as u32, there);
        }
        Ok(())
    }
}

impl Linux {
    /// `inotify_init1`
    pub fn notes(&mut self, flags: u64) -> Answer {
        if flags & !(flag::CLOEXEC | flag::NONBLOCK) != 0 {
            return Err(EINVAL.into());
        }
        Ok(self.table.add(Open::new(Kind::Notes(Noted::default()), "", flags & flag::NONBLOCK), flags & flag::CLOEXEC != 0, 0)?)
    }
    /// `inotify_add_watch`; with no `path` it is `inotify_rm_watch` for that number
    pub fn note(&mut self, number: u64, path: Option<&str>, value: u64) -> Answer {
        let open = self.table.get(number)?;
        let Kind::Notes(noted) = &open.kind else { return Err(EINVAL.into()) };
        match path {
            Some(full) => Ok(noted.notes.borrow_mut().add(full, value as u32, |before| files::there(full, before, 0))? as u64),
            None => {
                noted.notes.borrow_mut().remove(value as i32)?;
                self.news();
                Ok(0)
            }
        }
    }

    pub fn watch(&mut self, flags: u64) -> Answer {
        if flags & !flag::CLOEXEC != 0 {
            return Err(EINVAL.into());
        }
        Ok(self.table.add(Open::new(Kind::Watch(Watch::default()), "", flag::RDWR), flags != 0, 0)?)
    }

    /// `epoll_ctl`
    pub fn watch_change(&mut self, watch: u64, what: u64, number: u64, at: u64) -> Answer {
        let (own, open) = (self.table.get(watch)?, self.table.get(number)?);
        let (wants, data) = if what == 2 { (0, 0) } else { (self.get::<u32>(at)?, self.get::<u64>(at + 4)?) };
        let Kind::Watch(watch) = &own.kind else { return Err(EINVAL.into()) };
        match &open.kind {
            // Linux tells there of new mounts. There are none.
            Kind::File(_) if matches!(path::place(&open.full), Some(Place::Told(Told::Mounts | Told::MountInfo))) => {}
            // They are always ready: nobody has to wait for them.
            Kind::File(_) | Kind::Folder(_) => return Err(EPERM.into()),
            Kind::Watch(other) if core::ptr::eq(watch, other) => return Err(EINVAL.into()),
            Kind::Watch(other) if what == 1 && (other.has(watch) || other.depth() > 4) => return Err(ELOOP.into()),
            _ => {}
        }
        let mut list = watch.0.borrow_mut();
        // Who was closed is no longer watched.
        list.retain(|w| w.open.strong_count() != 0);
        let number = number as u32;
        let known = list.iter().position(|w| w.number == number && w.open.as_ptr() == Rc::as_ptr(&open));
        let new = Watched { number, open: Rc::downgrade(&open), wants, data, told: None };
        match (what, known) {
            (1, Some(_)) => return Err(EEXIST.into()),
            (1, None) => list.push(new),
            (2 | 3, None) => return Err(ENOENT.into()),
            (2, Some(at)) => {
                list.remove(at);
            }
            (3, Some(at)) => list[at] = new,
            _ => return Err(EINVAL.into()),
        }
        drop(list);
        // One that waits there may have something to see now.
        self.news();
        Ok(0)
    }

    /// `epoll_wait` for so long
    pub fn watch_wait(&mut self, number: u64, at: u64, most: u64, span: Option<u64>) -> Answer {
        let own = self.table.get(number)?;
        let Kind::Watch(watch) = &own.kind else { return Err(EINVAL.into()) };
        let most = most as i32;
        if most <= 0 {
            return Err(EINVAL.into());
        }
        let mut found = Vec::new();
        let mut list = watch.0.borrow_mut();
        list.retain(|w| w.open.strong_count() != 0);
        for n in 0..list.len() {
            if found.len() == most as usize {
                // Those behind have their turn first the next time.
                list.rotate_left(n);
                break;
            }
            let watched = &mut list[n];
            if let Some((is, news)) = watched.news() {
                found.push((u32::from(is), watched.data));
                watched.told = Some((is, news));
                if watched.wants & ONCE != 0 {
                    watched.wants &= ONCE | EDGE;
                }
            } else if watched.wants & EDGE != 0
                && let Some(open) = watched.open.upgrade()
                && let Some((before, _)) = &mut watched.told
            {
                // What it is no more is new when it is again.
                *before &= open.ready();
            }
        }
        drop(list);
        if found.is_empty() {
            let looks = watch.looks();
            return self.waits_for_files(span, looks);
        }
        for (n, (is, data)) in (0u64..).zip(&found) {
            self.put(at + n * 12, *is)?;
            self.put(at + n * 12 + 4, *data)?;
        }
        Ok(found.len() as u64)
    }

    pub fn timer_file(&mut self, clock: u64, flags: u64) -> Answer {
        if !matches!(clock, 0 | 1 | 7) || flags & !(flag::CLOEXEC | flag::NONBLOCK) != 0 {
            return Err(EINVAL.into());
        }
        let timer = Timer::of(0, 0);
        timer.day.set(clock == 0);
        Ok(self.table.add(Open::new(Kind::Timer(timer), "", flags & flag::NONBLOCK), flags & flag::CLOEXEC != 0, 0)?)
    }
    /// `timerfd_gettime`, and before that with `new` `timerfd_settime`
    pub fn timer_set(&mut self, number: u64, flags: u64, new: Option<u64>, old: u64) -> Answer {
        let open = self.table.get(number)?;
        let Kind::Timer(timer) = &open.kind else { return Err(EINVAL.into()) };
        let set = match new {
            Some(at) => Some((self.span(at)?, self.span(at + 16)?)),
            None => None,
        };
        if old != 0 {
            let every = timer.every.get();
            let left = match timer.next.get() {
                0 => 0,
                next if timer.rung() != 0 => (next + timer.rung() * every).saturating_sub(time::running()),
                next => (next - time::running()).max(1),
            };
            self.put(old, [every / SECOND, every % SECOND, left / SECOND, left % SECOND])?;
        }
        if let Some((every, first)) = set {
            let now = time::running();
            let span = if flags & 1 == 0 { first } else { first.saturating_sub(if timer.day.get() { time::day() } else { now }) };
            timer.next.set(if first == 0 { 0 } else { now.saturating_add(span).min(FOREVER - 1).max(1) });
            // It can't ring more often than WolfOS counts.
            timer.every.set(if every == 0 { 0 } else { every.max(TICK) });
            self.news();
        }
        Ok(0)
    }
}
