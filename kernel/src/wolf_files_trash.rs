//! WolfFiles' trash, and what it does a step at a time: emptying it, and
//! copying a folder (ADR-0489).
//!
//! The trash is the folder `.trash` of the volume. Deleting moves an entry
//! there in one WolfFS transaction, whatever is in it, so after a power cut it
//! is in one place or the other. `.trash/.where` tells where each came from
//! (`wolfos_model::trash`); it is written before the entry moves.

use super::*;
use wolfos_model::trash;

/// The trash.
pub const TRASH: &str = ".trash";
/// Where the things in it came from.
pub(super) const ORIGINS: &str = ".trash/.where";
/// The most bytes that takes, some 200 things from a few folders down. Of
/// more the oldest are forgotten: those are put back into the root.
pub(super) const ORIGINS_BYTES: usize = 8192;
/// How often what goes on by steps shows how far it is.
pub(super) const SHOWN: u32 = 16;

#[derive(Clone, Copy)]
enum Task {
    /// Remove this and everything in it.
    Erase(Held),
    /// Copy the folder `from` to `to`: `at` is the next slot of the volume to
    /// look at, and `more` whether this pass over them made anything.
    Copy { from: Held, to: Held, at: usize, more: bool },
}

/// Something of many transactions, one for each call of `go_on`. A power cut
/// leaves it half done and the volume whole.
#[derive(Clone, Copy)]
pub(super) struct Work {
    task: Task,
    done: u32,
    /// What to say once it is done.
    then: Note,
    /// The disk is behind: it says when there is more to do.
    waits: bool,
}

/// The folders at and below one, by their ids: WolfFS gives the lowest free.
pub(super) struct Below([u64; MAX_ENTRIES / 64 + 1]);

impl Below {
    pub(super) fn of(volume: &Volume, folder: u16, but: Option<u16>) -> Self {
        let mut below = Self([0; MAX_ENTRIES / 64 + 1]);
        below.add(folder);
        // A pass finds the next level at least.
        loop {
            let mut found = false;
            for entry in volume.entries() {
                let Some(id) = entry.id() else { continue };
                if Some(id) != but && !below.holds(id) && below.holds(entry.parent()) {
                    found |= below.add(id);
                }
            }
            if !found {
                return below;
            }
        }
    }

    fn add(&mut self, id: u16) -> bool {
        self.0.get_mut(usize::from(id / 64)).map(|word| *word |= 1 << (id % 64)).is_some()
    }

    pub(super) fn holds(&self, id: u16) -> bool {
        self.0.get(usize::from(id / 64)).is_some_and(|word| word & 1 << (id % 64) != 0)
    }
}

/// Whether `path` is `folder` or in it.
pub(super) fn within(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

impl Files<'_> {
    /// The trash's id, if there is one.
    pub(super) fn trash_id(&self) -> Option<u16> {
        self.entry(TRASH)?.id()
    }

    /// Whether the trash itself is shown.
    pub(super) fn at_trash(&self) -> bool {
        self.archive_dir == ArchiveDir::Primary && self.dir != 0 && self.trash_id() == Some(self.dir)
    }

    /// Whether the trash or a folder in it is shown.
    pub(super) fn in_trash(&self) -> bool {
        if self.dir == 0 || self.archive_dir != ArchiveDir::Primary {
            return false;
        }
        let mut path = [0; PATH_BYTES];
        let here = self.volume.as_ref().and_then(|volume| {
            let folder = volume.entries().find(|entry| entry.id() == Some(self.dir))?;
            volume.path(&folder, &mut path)
        });
        here.is_some_and(|here| within(here, TRASH))
    }

    /// Read where things came from. If that can't be read nothing is known.
    fn load_origins(&mut self) -> usize {
        let Some(volume) = &self.volume else { return 0 };
        if volume.find(ORIGINS).is_none() {
            return 0;
        }
        volume.read(&mut self.disk, &mut self.scratch, ORIGINS, &mut self.origins).unwrap_or(0)
    }

    fn store_origins(&mut self, len: usize) -> Result<(), Error> {
        let volume = self.volume.as_mut().ok_or(Error::NotFormatted)?;
        volume.write(&mut self.disk, &mut self.scratch, ORIGINS, &self.origins[..len])
    }

    /// Move `path` to the trash, a folder with all that is in it.
    pub fn trash(&mut self, path: &str) -> Result<(), Error> {
        if self.archive_path(path) || is_key(path) {
            return Err(Error::ReadOnly);
        }
        if within(path, TRASH) {
            return Err(Error::IntoItself);
        }
        self.entry(path).ok_or(Error::NotFound)?;
        if !self.exists(TRASH) {
            self.make_folder(TRASH)?;
        }
        let last = path.rsplit('/').next().unwrap_or(path);
        let mut name = [0; NAME_BYTES];
        let to = |name: &str| join(TRASH, name).ok_or(Error::TooDeep);
        let name = trash::free_name(last, |name| to(name).is_ok_and(|to| to.as_str() == ORIGINS || self.exists(to.as_str())), &mut name);
        let name = name.ok_or(Error::AlreadyExists)?;
        let to = to(name)?;
        let len = self.load_origins();
        let volume = self.volume.as_ref().ok_or(Error::NotFormatted)?;
        // What went another way is forgotten.
        let len = trash::keep(&mut self.origins, len, |name| join(TRASH, name).is_some_and(|path| volume.find(path.as_str()).is_some()));
        let len = trash::add(&mut self.origins, len, name, path);
        self.store_origins(len)?;
        self.rename(path, to.as_str())?;
        (self.undo, self.marks.undone) = (Some(to), Slots::NONE);
        if self.cut.is_some_and(|cut| within(cut.as_str(), path)) {
            self.cut = None;
        }
        Ok(())
    }

    /// Put `name` from the trash back where it was, in folders made again if
    /// they are gone. What is there by now is not replaced.
    pub fn put_back(&mut self, name: &str) -> Result<(), Error> {
        let from = join(TRASH, name).ok_or(Error::TooDeep)?;
        if name.contains('/') || from.as_str() == ORIGINS || !self.exists(from.as_str()) {
            return Err(Error::NotFound);
        }
        let len = self.load_origins();
        let origin = trash::origin(&self.origins[..len], name).filter(|origin| !within(origin, TRASH));
        let to = Held::of(origin.unwrap_or(name));
        if self.exists(to.as_str()) {
            return Err(Error::AlreadyExists);
        }
        for (at, _) in to.as_str().match_indices('/') {
            let folder = &to.as_str()[..at];
            if !self.exists(folder) {
                self.make_folder(folder)?;
            }
        }
        self.rename(from.as_str(), to.as_str())?;
        if self.undo.is_some_and(|undo| undo.as_str() == from.as_str()) {
            self.undo = None;
        }
        self.last = Some(to);
        Ok(())
    }

    /// Give `each` the name of everything in the trash, and where it was.
    pub fn trashed(&mut self, each: &mut dyn FnMut(&str, Option<&str>)) {
        let len = self.load_origins();
        let Some((volume, id)) = self.volume.as_ref().zip(self.trash_id()) else { return };
        for entry in volume.children(id).filter(|entry| join(TRASH, entry.name()).is_some_and(|path| path.as_str() != ORIGINS)) {
            each(entry.name(), trash::origin(&self.origins[..len], entry.name()));
        }
    }

    /// Whether `trash`, `put_back` and `trashed` need not wait for the disk.
    pub fn trash_ready(&mut self, who: u64) -> bool {
        !self.exists(ORIGINS) || self.ready(who, ORIGINS, false)
    }

    /// Remove for good what is in the trash, from now on by `go_on`.
    pub fn empty_trash(&mut self) -> Result<(), Error> {
        if self.in_batch() {
            return Err(Error::Busy);
        }
        match self.exists(TRASH) {
            true => self.begin(Task::Erase(Held::of(TRASH)), Note::Emptied),
            false => Ok(()),
        }
    }

    /// Remove `path` for good, in one transaction if nothing is in it.
    pub(super) fn erase(&mut self, path: Held) -> Result<bool, Error> {
        match self.remove(path.as_str()) {
            Err(Error::NotEmpty) if within(path.as_str(), TRASH) => self.begin(Task::Erase(path), Note::Deleted).map(|()| false),
            done => done.map(|()| true),
        }
    }

    /// Copy the folder `from` to `to`, which there is not, by `go_on`.
    pub(super) fn copy_folder(&mut self, from: &str, to: &str) -> Result<(), Error> {
        if self.archive_path(from) || self.archive_path(to) {
            return Err(Error::ReadOnly);
        }
        if within(to, from) {
            return Err(Error::IntoItself);
        }
        if self.work.is_some() {
            return Err(Error::Busy);
        }
        self.make_folder(to)?;
        self.begin(Task::Copy { from: Held::of(from), to: Held::of(to), at: 0, more: false }, Note::Pasted)
    }

    fn begin(&mut self, task: Task, then: Note) -> Result<(), Error> {
        if self.work.is_some() {
            return Err(Error::Busy);
        }
        self.work = Some(Work { task, done: 0, then, waits: false });
        self.note = Note::Working;
        Ok(())
    }

    /// Whether something of many transactions is under way.
    pub fn working(&self) -> bool {
        self.work.is_some() || self.in_batch()
    }

    /// Whether `go_on` has more to do at once, without waiting for the disk.
    pub fn goes_on(&self) -> bool {
        self.work.map_or(self.batch_goes_on(), |work| !work.waits)
    }

    /// Escape: what was copied so far goes again, what was removed is gone.
    pub(super) fn stop_work(&mut self) {
        self.stop_batch();
        match self.work.take() {
            Some(Work { task: Task::Copy { to, .. }, .. }) => {
                self.work = Some(Work { task: Task::Erase(to), done: 0, then: Note::Stopped, waits: false });
            }
            Some(_) => self.note = Note::Stopped,
            None => {}
        }
    }

    /// One step of the work under way: what to show, if anything.
    pub(super) fn step_work(&mut self) -> Option<Event> {
        let mut work = self.work?;
        let went = match &mut work.task {
            Task::Erase(path) => self.step_erase(path),
            Task::Copy { from, to, at, more } => self.step_copy(from, to, at, more),
        };
        match went {
            Ok(Step::Waits) => {
                work.waits = true;
                self.work = Some(work);
                return None;
            }
            Ok(Step::Went) => {
                work.done += 1;
                work.waits = false;
                self.work = Some(work);
                self.look();
                return work.done.is_multiple_of(SHOWN).then_some(Event::Changed);
            }
            Ok(Step::Done) => {
                self.work = None;
                self.note = work.then;
            }
            Err(why) => {
                self.work = match work.task {
                    // Half a folder is no copy.
                    Task::Copy { to, .. } => Some(Work { task: Task::Erase(to), done: 0, then: Note::Refused(why), waits: false }),
                    Task::Erase(_) => None,
                };
                if self.work.is_some() {
                    return None;
                }
                self.note = Note::Refused(why);
            }
        }
        self.look();
        // One of several.
        if self.in_batch() {
            self.count_one(if let Note::Refused(why) = self.note { Err(why) } else { Ok(()) });
            self.note = Note::Working;
            return Some(Event::Changed);
        }
        Some(match self.note {
            Note::Refused(why) => Event::Failed(why),
            _ => Event::Committed,
        })
    }

    /// Show a folder that is there still, and an entry of it selected.
    pub(super) fn look(&mut self) {
        if self.dir != 0 && !self.volume.as_ref().is_some_and(|volume| volume.entries().any(|entry| entry.id() == Some(self.dir))) {
            (self.dir, self.selected, self.viewing) = (0, 0, None);
        }
        self.selected = self.selected.min(self.listing().len.saturating_sub(1));
    }

    fn step_erase(&mut self, path: &Held) -> Result<Step, Error> {
        if !self.room(BY_FILES, 0) {
            return Ok(Step::Waits);
        }
        let volume = self.volume.as_ref().ok_or(Error::NotFormatted)?;
        let Some(mut entry) = volume.find(path.as_str()) else { return Ok(Step::Done) };
        // Down to what holds nothing, where things came from the last of all.
        while let Some(child) = entry.id().and_then(|id| volume.children(id).min_by_key(|child| child.name() == ".where")) {
            entry = child;
        }
        let mut leaf = [0; PATH_BYTES];
        let leaf = Held::of(volume.path(&entry, &mut leaf).ok_or(Error::Corrupt)?);
        self.remove(leaf.as_str())?;
        Ok(Step::Went)
    }

    fn step_copy(&mut self, from: &Held, to: &Held, at: &mut usize, more: &mut bool) -> Result<Step, Error> {
        let volume = self.volume.as_ref().ok_or(Error::NotFormatted)?;
        let folder = volume.find(from.as_str()).and_then(|entry| entry.id()).ok_or(Error::NotFound)?;
        let below = Below::of(volume, folder, None);
        loop {
            if *at == MAX_ENTRIES {
                if !*more {
                    return Ok(Step::Done);
                }
                // What stood before its folder comes in the next pass.
                (*at, *more) = (0, false);
            }
            let volume = self.volume.as_ref().ok_or(Error::NotFormatted)?;
            let Some(entry) = volume.at(*at).filter(|entry| below.holds(entry.parent())) else {
                *at += 1;
                continue;
            };
            let mut path = [0; PATH_BYTES];
            let source = Held::of(volume.path(&entry, &mut path).ok_or(Error::Corrupt)?);
            let rest = source.as_str().get(from.len + 1..).ok_or(Error::Corrupt)?;
            let target = join(to.as_str(), rest).ok_or(Error::TooDeep)?;
            let parent = target.as_str().rsplit_once('/').map_or("", |split| split.0);
            if volume.find(target.as_str()).is_some() || volume.find(parent).is_none() {
                *at += 1;
                continue;
            }
            if entry.is_dir() {
                self.make_folder(target.as_str())?;
            } else if self.ready(BY_FILES, source.as_str(), true) {
                self.copy_file(source.as_str(), target.as_str())?;
            } else {
                return Ok(Step::Waits);
            }
            (*at, *more) = (*at + 1, true);
            return Ok(Step::Went);
        }
    }

    /// What is under way, for the last row: what to do with what, and how
    /// many are done.
    pub(super) fn work_text(&self) -> Option<(&'static [u8], Held, u32)> {
        let work = self.work.as_ref()?;
        Some(match work.task {
            Task::Erase(path) if path.as_str() == TRASH => (b" Emptying ", Held::of(words::own("the trash", self.words)), work.done),
            Task::Erase(path) => (b" Deleting ", path, work.done),
            Task::Copy { from, .. } => (b" Copying ", from, work.done),
        })
    }
}
