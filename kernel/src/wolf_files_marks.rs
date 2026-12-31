//! Several entries of WolfFiles at once: marking them, and what is then done
//! to them one after another (ADR-0492).
//!
//! An entry is kept by its slot of the volume, which stays its own when it is
//! moved or renamed. `Files::unmark` forgets it before something else can get
//! that slot, so nothing is done to an entry nobody chose.

use super::*;

/// Slots of the volume.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Slots([u64; MAX_ENTRIES.div_ceil(64)]);

impl Slots {
    pub(super) const NONE: Self = Self([0; MAX_ENTRIES.div_ceil(64)]);

    /// `slot` in it or not. What is no slot of the volume never is.
    fn set(&mut self, slot: usize, on: bool) {
        if let Some(word) = self.0.get_mut(slot / 64).filter(|_| slot < MAX_ENTRIES) {
            *word = *word & !(1 << (slot % 64)) | u64::from(on) << (slot % 64);
        }
    }

    pub(super) fn has(&self, slot: usize) -> bool {
        self.0.get(slot / 64).is_some_and(|word| word & 1 << (slot % 64) != 0)
    }

    pub(super) fn count(&self) -> u32 {
        self.0.iter().map(|word| word.count_ones()).sum()
    }

    pub(super) fn any(&self) -> bool {
        self.first().is_some()
    }

    fn first(&self) -> Option<usize> {
        let at = self.0.iter().position(|&word| word != 0)?;
        Some(at * 64 + self.0[at].trailing_zeros() as usize)
    }

    pub(super) fn all(self) -> impl Iterator<Item = usize> {
        (0..MAX_ENTRIES).filter(move |&slot| self.has(slot))
    }
}

/// How a press of the pointer chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// This entry alone, or all that are marked if it is one of them.
    One,
    /// With Ctrl: mark it, or no longer.
    Also,
    /// With Shift: mark all from the one chosen to this.
    To,
}

/// What is done to each.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Do {
    Trash,
    Erase,
    Move,
    Copy,
    PutBack,
}

/// What is done to several, each in a transaction of its own or more. A power
/// cut leaves some of them done.
#[derive(Clone, Copy)]
struct Batch {
    does: Do,
    left: Slots,
    /// The folder they go to.
    to: Held,
    of: u32,
    told: Told,
    /// The disk is behind: it says when there is more to do.
    waits: bool,
}

/// What came of it.
#[derive(Clone, Copy)]
struct Told {
    does: Do,
    done: u32,
    not: u32,
    /// Why the first of those was not.
    why: Option<Error>,
}

/// What of the volume is marked, and what is done with it.
pub(super) struct Marks {
    /// In the list shown.
    pub(super) shown: Slots,
    /// What X or C took, for V.
    pub(super) taken: Slots,
    /// What went to the trash together, for Z.
    pub(super) undone: Slots,
    batch: Option<Batch>,
    told: Option<Told>,
}

impl Marks {
    pub(super) const NEW: Self = Self { shown: Slots::NONE, taken: Slots::NONE, undone: Slots::NONE, batch: None, told: None };
}

impl Files<'_> {
    pub(super) fn slot_of(&self, path: &str) -> Option<usize> {
        let volume = self.volume.as_ref()?;
        let entry = volume.find(path)?;
        volume.children_at(entry.parent()).find(|(_, other)| other.name() == entry.name()).map(|(slot, _)| slot)
    }

    /// What was in `slot` went, or somewhere else: it is marked nowhere.
    pub(super) fn unmark(&mut self, slot: Option<usize>) {
        if let Some(slot) = slot {
            let marks = &mut self.marks;
            for slots in [&mut marks.shown, &mut marks.taken, &mut marks.undone].into_iter().chain(marks.batch.as_mut().map(|batch| &mut batch.left)) {
                slots.set(slot, false);
            }
        }
    }

    /// Whether something is done to several entries.
    pub(super) fn in_batch(&self) -> bool {
        self.marks.batch.is_some()
    }

    pub(super) fn batch_goes_on(&self) -> bool {
        self.marks.batch.is_some_and(|batch| !batch.waits)
    }

    /// Only what the list shows is marked.
    pub(super) fn keep_shown(&mut self) {
        if !self.marks.shown.any() {
            return;
        }
        let mut kept = Slots::NONE;
        for &row in self.listing().as_slice() {
            kept.set(row.into(), self.marks.shown.has(row.into()));
        }
        self.marks.shown = kept;
    }

    /// Mark the rows from `a` to `b` of the list. Those of the read-only
    /// archive are not.
    fn mark_rows(&mut self, a: usize, b: usize) {
        let mut shown = self.marks.shown;
        for &row in self.listing().as_slice().iter().take(a.max(b) + 1).skip(a.min(b)) {
            shown.set(row.into(), true);
        }
        self.marks.shown = shown;
    }

    fn flip(&mut self, at: usize) {
        if let Some(row) = self.row_at(at) {
            let on = !self.marks.shown.has(row.into());
            self.marks.shown.set(row.into(), on);
        }
    }

    /// The pointer pressed entry `at`: whether it may carry it.
    pub(super) fn pick(&mut self, at: usize, pick: Pick) -> bool {
        match pick {
            Pick::Also => self.flip(at),
            Pick::To => self.mark_rows(self.selected, at),
            Pick::One => {
                if !self.row_at(at).is_some_and(|row| self.marks.shown.has(row.into())) {
                    self.marks.shown = Slots::NONE;
                }
            }
        }
        pick == Pick::One
    }

    /// Whether the entry at `path` is marked.
    pub(super) fn is_marked(&self, path: &str) -> bool {
        self.slot_of(path).is_some_and(|slot| self.marks.shown.has(slot))
    }

    /// The keys that mark, and those that are about all that is marked. `None`
    /// leaves the key to be about the one entry chosen.
    pub(super) fn marks_key(&mut self, usage: u16, count: usize) -> Option<Event> {
        let marked = self.marks.shown;
        match usage {
            SPACE if count > 0 => {
                self.flip(self.selected);
                self.selected = (self.selected + 1).min(count - 1);
            }
            KEY_A if self.ctrl && count > 0 => self.mark_rows(0, count - 1),
            UP | DOWN | HOME | END | PAGE_UP | PAGE_DOWN if self.shift && count > 0 => {
                let from = self.selected;
                self.selected = match usage {
                    UP => from.saturating_sub(1),
                    DOWN => (from + 1).min(count - 1),
                    _ => self.paged(usage, count),
                };
                self.mark_rows(from, self.selected);
            }
            ESCAPE if marked.any() => self.marks.shown = Slots::NONE,
            DELETE if marked.any() => return Some(self.delete_marked(marked)),
            KEY_X | KEY_C if marked.any() => {
                self.marks.taken = marked;
                self.marks.shown = Slots::NONE;
                (self.cut, self.cut_archive, self.copying) = (None, false, usage == KEY_C);
                self.note = Note::Taken;
                return Some(Event::Changed);
            }
            KEY_X | KEY_C => {
                self.marks.taken = Slots::NONE;
                return None;
            }
            KEY_V if self.marks.taken.any() => {
                if self.archive_dir != ArchiveDir::Primary {
                    return Some(self.refused(Error::ReadOnly));
                }
                if self.in_trash() {
                    return Some(self.not_here());
                }
                let mut here = [0; PATH_BYTES];
                let here = Held::of(self.path(&mut here));
                return Some(self.begin_batch(if self.copying { Do::Copy } else { Do::Move }, self.marks.taken, here));
            }
            KEY_R if marked.any() && self.at_trash() => return Some(self.begin_batch(Do::PutBack, marked, Held::of(""))),
            KEY_Z if self.marks.undone.any() => return Some(self.begin_batch(Do::PutBack, self.marks.undone, Held::of(""))),
            _ => return None,
        }
        self.note = Note::None;
        Some(Event::Changed)
    }

    /// Delete pressed with some marked: asks first, as for one.
    fn delete_marked(&mut self, marked: Slots) -> Event {
        let good = self.shift || self.in_trash();
        // No path is empty: it stands for them all.
        if self.confirm.take().is_some_and(|(asked, how)| asked.as_str().is_empty() && how == good) {
            return self.begin_batch(if good { Do::Erase } else { Do::Trash }, marked, Held::of(""));
        }
        self.confirm = Some((Held::of(""), good));
        self.note = Note::ConfirmMarked;
        Event::Changed
    }

    pub(super) fn move_marked(&mut self, to: Held) -> Event {
        self.begin_batch(Do::Move, self.marks.shown, to)
    }

    fn begin_batch(&mut self, does: Do, mut left: Slots, to: Held) -> Event {
        // What is in a folder that is one of them goes along with it.
        if let Some(volume) = &self.volume {
            let slot_of = |id: u16| (0..MAX_ENTRIES).find(|&slot| volume.at(slot).is_some_and(|entry| entry.id() == Some(id)));
            for slot in left.all() {
                let mut above = volume.at(slot).map_or(0, |entry| entry.parent());
                while let Some(folder) = Some(above).filter(|&id| id != 0).and_then(slot_of) {
                    if left.has(folder) {
                        left.set(slot, false);
                        break;
                    }
                    above = volume.at(folder).map_or(0, |entry| entry.parent());
                }
            }
        }
        if does == Do::Trash {
            (self.undo, self.marks.undone) = (None, Slots::NONE);
        }
        let told = Told { does, done: 0, not: 0, why: None };
        self.marks.batch = Some(Batch { does, left, to, of: left.count(), told, waits: false });
        self.note = Note::Working;
        Event::Changed
    }

    /// Escape: what is done stays so.
    pub(super) fn stop_batch(&mut self) {
        if self.marks.batch.take().is_some() {
            self.note = Note::Stopped;
        }
    }

    /// What came of the entry under way.
    pub(super) fn count_one(&mut self, went: Result<(), Error>) {
        let Some(batch) = &mut self.marks.batch else { return };
        match went {
            Ok(()) => batch.told.done += 1,
            Err(why) => {
                batch.told.not += 1;
                batch.told.why.get_or_insert(why);
                // About that entry alone; anything else stops the rest too.
                let its = matches!(why, Error::AlreadyExists | Error::NotFound | Error::NotEmpty | Error::IntoItself | Error::TooDeep);
                if !its {
                    batch.told.not += batch.left.count();
                    batch.left = Slots::NONE;
                }
            }
        }
    }

    /// The next entry: what to show, if anything.
    pub(super) fn step_batch(&mut self) -> Option<Event> {
        let mut batch = self.marks.batch?;
        let Some(slot) = batch.left.first() else {
            (self.marks.batch, self.marks.told, self.note) = (None, Some(batch.told), Note::Told);
            self.look();
            self.keep_shown();
            return Some(match batch.told {
                Told { done: 0, why: Some(why), .. } => Event::Failed(why),
                _ => Event::Committed,
            });
        };
        let mut path = [0; PATH_BYTES];
        let path = self.volume.as_ref().and_then(|volume| volume.path(&volume.at(slot)?, &mut path)).map(Held::of);
        let ready = self.room(BY_FILES, 0) && match (batch.does, &path) {
            (Do::Trash | Do::PutBack, _) => self.trash_ready(BY_FILES),
            (Do::Copy, Some(path)) if !self.entry(path.as_str()).is_some_and(|entry| entry.is_dir()) => self.ready(BY_FILES, path.as_str(), true),
            _ => true,
        };
        batch.waits = !ready;
        if ready {
            batch.left.set(slot, false);
        }
        self.marks.batch = Some(batch);
        if !ready {
            return None;
        }
        let went = match path {
            Some(path) => self.do_one(batch, slot, path),
            None => Err(Error::NotFound),
        };
        match went {
            // A folder: by `go_on` too, and counted at its end.
            Ok(false) => return Some(Event::Changed),
            Ok(true) => self.count_one(Ok(())),
            Err(why) => self.count_one(Err(why)),
        }
        self.look();
        (batch.of - batch.left.count()).is_multiple_of(SHOWN).then_some(Event::Changed)
    }

    /// Whether the entry in `slot`, at `path`, is done with at once.
    #[inline(never)]
    fn do_one(&mut self, batch: Batch, slot: usize, path: Held) -> Result<bool, Error> {
        match batch.does {
            Do::Trash => {
                let mut undone = self.marks.undone;
                self.trash(path.as_str())?;
                undone.set(slot, true);
                (self.undo, self.marks.undone) = (None, undone);
            }
            Do::Erase => return self.erase(path),
            Do::PutBack => self.put_back(path.name())?,
            Do::Move | Do::Copy => {
                let to = join(batch.to.as_str(), path.name()).ok_or(Error::TooDeep)?;
                if batch.does == Do::Move && to.as_str() == path.as_str() {
                    return Ok(true);
                }
                if self.exists(to.as_str()) {
                    return Err(Error::AlreadyExists);
                }
                if batch.does == Do::Move {
                    self.rename(path.as_str(), to.as_str())?;
                } else if self.entry(path.as_str()).is_some_and(|entry| entry.is_dir()) {
                    self.copy_folder(path.as_str(), to.as_str())?;
                    return Ok(false);
                } else {
                    self.copy_file(path.as_str(), to.as_str())?;
                }
            }
        }
        Ok(true)
    }

    /// The last row while several are done, or as long as some are marked.
    /// `None` if it says something else.
    pub(super) fn marks_text(&self, w: &mut Writer<'_>, cols: usize) -> Option<Option<()>> {
        let marks = &self.marks;
        if let Some(batch) = &marks.batch {
            let does: &[u8] = match batch.does {
                Do::Trash | Do::Erase => b" Deleting ",
                Do::Move => b" Moving ",
                Do::Copy => b" Copying ",
                Do::PutBack => b" Putting back ",
            };
            // The one under way, not how many are done.
            let at = (batch.of - batch.left.count()).max(1);
            return Some(said(w, cols, &[Say::Text(does), Say::Number(at.into()), Say::Text(b" of "), Say::Number(batch.of.into()), Say::Text(b". Escape stops.")]));
        }
        let marked = Say::Number(marks.shown.count().into());
        let good = self.confirm.is_some_and(|asked| asked.1);
        Some(match self.note {
            Note::ConfirmMarked => said(w, cols, &[
                Say::Text(b" Delete "), marked, Say::Text(if good { b" for good? Press Delete again." } else { b" entries? Press Delete again." }),
            ]),
            Note::Taken => said(w, cols, &[
                Say::Text(if self.copying { b" Copied " } else { b" Cut " }), Say::Number(marks.taken.count().into()), Say::Text(b": open a folder, press V."),
            ]),
            Note::Carrying if marks.shown.any() => said(w, cols, &[Say::Text(b" Moving "), marked, Say::Text(b": drop them on a folder.")]),
            Note::Told => {
                let told = marks.told?;
                let (did, more): (&[u8], &[u8]) = match told.does {
                    Do::Trash => (b" in the trash", b" (T). Z puts them back."),
                    Do::Erase => (b" deleted", b"."),
                    Do::Move => (b" moved", b"."),
                    Do::Copy => (b" copied", b"."),
                    Do::PutBack => (b" put back", b"."),
                };
                let Some(why) = told.why else {
                    let kept: &[u8] = if self.progress().failed { b" But the disk failed." } else { b"" };
                    return Some(said(w, cols, &[Say::Text(b" "), Say::Number(told.done.into()), Say::Text(did), Say::Text(more), Say::Text(kept)]));
                };
                let why: &[u8] = match why {
                    Error::AlreadyExists => b"name taken",
                    Error::NotEmpty => b"not empty",
                    Error::IntoItself => b"into itself",
                    Error::NoSpace => b"no space",
                    why => error_name(why),
                };
                said(w, cols, &[
                    Say::Text(b" "), Say::Number(told.done.into()), Say::Text(did), Say::Text(b", "), Say::Number(told.not.into()), Say::Text(b" not: "), Say::Text(why), Say::Text(b"."),
                ])
            }
            Note::None if marks.shown.any() => {
                let volume = self.volume.as_ref()?;
                let bytes = marks.shown.all().filter_map(|slot| volume.at(slot)).filter(|entry| !entry.is_dir()).map(|entry| entry.size).sum();
                said(w, cols, &[Say::Text(b" "), marked, Say::Text(b" marked, files of "), Say::Number(bytes), Say::Text(b" B. Escape clears.")])
            }
            _ => return None,
        })
    }
}

enum Say<'t> {
    Text(&'t [u8]),
    Number(u64),
}

/// `parts` one after another, as many cells as there are.
fn said(w: &mut Writer<'_>, cols: usize, parts: &[Say<'_>]) -> Option<()> {
    let mut left = cols;
    for part in parts {
        match *part {
            Say::Text(text) => left -= w.say_in(text, left)?,
            Say::Number(number) => {
                let cells = number.checked_ilog10().unwrap_or(0) as usize + 1;
                // Part of a number would be another one.
                if cells > left {
                    return Some(());
                }
                w.number(number)?;
                left -= cells;
            }
        }
    }
    Some(())
}
