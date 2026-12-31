//! WolfFiles' tabs: several folders in one window (ADR-0494).
//!
//! The tab shown is `Files`' own fields, as if there were no others; what the
//! others show is kept here until one of them is chosen.

use super::*;

/// The most tabs.
pub(super) const TABS: usize = 8;
/// Cells a tab takes at most, its brackets included.
const WIDTH: usize = 18;

/// What a tab shows.
#[derive(Clone, Copy)]
struct Place {
    dir: u16,
    archive_dir: ArchiveDir,
    selected: usize,
    first: usize,
    search: Option<Prompt>,
    order: Order,
    trail: Trail,
}

pub(super) struct Tabs {
    /// The one at `now` is out of date.
    places: [Place; TABS],
    now: usize,
    count: usize,
}

impl Tabs {
    pub(super) const NEW: Self = Self {
        places: [Place { dir: 0, archive_dir: ArchiveDir::Primary, selected: 0, first: 0, search: None, order: Order::Name, trail: Trail::NEW }; TABS],
        now: 0,
        count: 1,
    };

    /// The folder with this id is gone, and another can get the id.
    pub(super) fn forget(&mut self, id: Option<u16>) {
        for place in self.places.iter_mut().filter(|place| id == Some(place.dir)) {
            *place = Self::NEW.places[0];
        }
        self.places.iter_mut().for_each(|place| place.trail.forget(id));
    }
}

impl Files<'_> {
    /// Rows above the path: one with the tabs if there are several.
    pub(super) fn above(&self) -> usize {
        usize::from(self.tabs.count > 1)
    }

    fn keep_tab(&mut self) {
        self.tabs.places[self.tabs.now] = Place {
            dir: self.dir, archive_dir: self.archive_dir, selected: self.selected, first: self.first, search: self.search, order: self.order, trail: self.trail,
        };
    }

    /// Show tab `now` as it was left. Nothing in it is marked or asked.
    fn show_tab(&mut self, now: usize) -> Event {
        self.tabs.now = now;
        let place = self.tabs.places[now];
        (self.dir, self.archive_dir, self.selected, self.first) = (place.dir, place.archive_dir, place.selected, place.first);
        (self.search, self.order, self.trail) = (place.search, place.order, place.trail);
        if !self.archive_mounted() {
            self.archive_dir = ArchiveDir::Primary;
        }
        (self.viewing, self.confirm, self.waits, self.carried) = (None, None, None, None);
        self.marks.shown = Slots::NONE;
        self.note = Note::None;
        self.look();
        Event::Changed
    }

    fn go_to_tab(&mut self, to: usize) -> Event {
        if to == self.tabs.now {
            return Event::None;
        }
        self.keep_tab();
        self.show_tab(to)
    }

    /// Ctrl+T, Ctrl+W and Ctrl+Tab. `None` leaves the key to others.
    pub(super) fn tabs_key(&mut self, usage: u16) -> Option<Event> {
        let (now, count) = (self.tabs.now, self.tabs.count);
        Some(match usage {
            KEY_T if count == TABS => Event::None,
            KEY_T => {
                self.keep_tab();
                self.tabs.places.copy_within(now..count, now + 1);
                self.tabs.count += 1;
                self.show_tab(now + 1)
            }
            KEY_W if count == 1 => Event::None,
            KEY_W => {
                self.tabs.places.copy_within(now + 1..count, now);
                self.tabs.count -= 1;
                self.show_tab(now.min(count - 2))
            }
            TAB => self.go_to_tab((now + if self.shift { count - 1 } else { 1 }) % count),
            _ => return None,
        })
    }

    /// Cells each tab takes in a window `cols` wide.
    fn tab_cells(&self, cols: usize) -> usize {
        (cols / self.tabs.count).min(WIDTH)
    }

    /// The tab in cell `col` of their row.
    fn tab_at(&self) -> Option<usize> {
        let at = usize::try_from(self.col).ok()?.checked_sub(self.side())?.checked_div(self.tab_cells(self.wide()))?;
        (at < self.tabs.count).then_some(at)
    }

    pub(super) fn press_tab(&mut self) -> Event {
        self.tab_at().map_or(Event::None, |to| self.go_to_tab(to))
    }

    /// The folder of the tab the pointer is on, for what is let go there.
    pub(super) fn tab_target(&self) -> Option<Held> {
        let place = self.tabs.places[self.tab_at().filter(|&at| at != self.tabs.now)?];
        if place.archive_dir != ArchiveDir::Primary || place.dir == 0 {
            return (place.archive_dir == ArchiveDir::Primary).then(|| Held::of(""));
        }
        let volume = self.volume.as_ref()?;
        let mut path = [0; PATH_BYTES];
        let path = volume.path(&volume.entries().find(|entry| entry.id() == Some(place.dir))?, &mut path)?;
        (!within(path, TRASH)).then(|| Held::of(path))
    }

    /// The row with the tabs, the one shown in brackets.
    pub(super) fn tabs_text(&self, w: &mut Writer<'_>, cols: usize) -> Option<()> {
        let cells = self.tab_cells(cols);
        for at in 0..self.tabs.count {
            let now = at == self.tabs.now;
            let (dir, archive_dir) = if now { (self.dir, self.archive_dir) } else { (self.tabs.places[at].dir, self.tabs.places[at].archive_dir) };
            let entry = self.volume.as_ref().and_then(|volume| volume.entries().find(|entry| entry.id().is_some() && entry.id() == Some(dir)));
            let name = match (archive_dir, &entry) {
                (ArchiveDir::System, _) => "system",
                (ArchiveDir::Apps, _) => "apps",
                (_, Some(entry)) if entry.id() == self.trash_id() => "Trash",
                (_, Some(entry)) => entry.name(),
                (_, None) => "/",
            };
            w.put(if now { b"[" } else { b" " })?;
            let used = w.fit(name.as_bytes(), cells.saturating_sub(2))?;
            w.put(if now { b"]" } else { b" " })?;
            w.spaces(cells.saturating_sub(used + 2))?;
        }
        w.line()
    }
}
