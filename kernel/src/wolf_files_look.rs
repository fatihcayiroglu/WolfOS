//! How WolfFiles lays a folder out, and the ways through it (ADR-0623): the
//! places at the left, the way back and on, large signs instead of a list,
//! what an entry is like, and the menu of what can be done with it.
//!
//! A narrow window has only the list, as WolfFiles had from the start.

use super::*;
use wolfos_model::civil_time::Civil;
use wolfos_model::file_kinds::kind;
use wolfos_model::marks::sign_of;

/// Columns the places take, and from how many of the window on there are any.
pub const SIDE: usize = 17;
const WIDE: usize = 70;
/// The same for what the chosen entry is like.
const LIKE: usize = 31;
const WIDEST: usize = 104;
/// Cells of one large sign with its name.
pub const TILE: (usize, usize) = (14, 4);
/// The most places.
pub const PLACES: usize = 20;
/// The columns of the ways back, on and up, after the places, and of the
/// button for large signs, before the end.
const WAYS: [usize; 3] = [1, 7, 13];
const BUTTON: usize = 5;
pub const PATH_FROM: usize = 20;
pub const LOOKS: usize = 7;
/// Bytes of a text that are shown beside it.
pub(super) const PEEK: usize = 384;

/// The kinds of files that can be shown alone, one after the other.
const ONLY: [&str; 5] = ["picture", "sound", "text", "page", "program"];

/// In what order files are, after the folders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Name,
    /// The largest first.
    Size,
    Kind,
    /// The last written first. Of most files WolfFS keeps no date (ADR-0516).
    Date,
}

/// A folder that was shown.
#[derive(Clone, Copy, PartialEq)]
struct Spot {
    dir: u16,
    archive_dir: ArchiveDir,
}

/// The folders shown one after the other.
#[derive(Clone, Copy)]
pub(super) struct Trail {
    spots: [Spot; Self::MOST],
    now: usize,
    count: usize,
}

impl Trail {
    const MOST: usize = 16;
    const ROOT: Spot = Spot { dir: 0, archive_dir: ArchiveDir::Primary };
    pub(super) const NEW: Self = Self { spots: [Self::ROOT; Self::MOST], now: 0, count: 1 };

    fn go(&mut self, spot: Spot) {
        if self.spots[self.now] == spot {
            return;
        }
        if self.now + 1 == Self::MOST {
            self.spots.copy_within(1.., 0);
            self.now -= 1;
        }
        self.now += 1;
        self.count = self.now + 1;
        self.spots[self.now] = spot;
    }

    /// The folder with this id is gone, and another can get the id.
    pub(super) fn forget(&mut self, id: Option<u16>) {
        for spot in self.spots.iter_mut().filter(|spot| spot.dir != 0 && id == Some(spot.dir)) {
            *spot = Self::ROOT;
        }
    }
}

/// Where a place leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Goal {
    Root,
    Folder(u16),
    System,
    Trash,
}

/// What the menu of an entry, or of the folder, offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// What a key does, with Ctrl or without.
    Key(u16, bool),
    Order(Order),
}

/// The most entries of the menu.
pub const ACTS: usize = 13;

/// An entry shown as a large sign.
pub struct Tile {
    /// Its row and column in the window.
    pub at: (usize, usize),
    pub sign: Icon,
    pub folder: bool,
    pub chosen: bool,
    pub marked: bool,
    name: [u8; NAME_BYTES],
    len: usize,
}

impl Tile {
    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.len]).unwrap_or("")
    }
}

/// The beginning of a text, and which file's it is.
#[derive(Clone, Copy)]
pub(super) struct Peek {
    of: (Option<u64>, u16),
    bytes: [u8; PEEK],
    len: usize,
}

impl Files<'_> {
    /// Columns of the places, 0 in a narrow window and beside a file that is
    /// shown, which has all of it.
    pub fn side(&self) -> usize {
        if self.grid.0 >= WIDE && self.viewing.is_none() { SIDE } else { 0 }
    }

    /// Columns of what the chosen entry is like, 0 where there is no room.
    fn like(&self) -> usize {
        // A smaller one shows it while it is asked for.
        let least = if self.note == Note::Properties { WIDE + 10 } else { WIDEST };
        if self.grid.0 >= least && self.viewing.is_none() { LIKE } else { 0 }
    }

    /// Where those begin, 0 if there are none.
    pub fn split(&self) -> usize {
        if self.like() == 0 { 0 } else { self.grid.0 - LIKE }
    }

    /// Columns of the list itself.
    pub(super) fn wide(&self) -> usize {
        self.grid.0 - self.side() - self.like()
    }

    /// The one kind of files that is shown in this folder.
    pub(super) fn only(&self) -> Option<&'static str> {
        self.only.filter(|only| only.1 == self.dir && self.archive_dir == ArchiveDir::Primary).map(|only| only.0)
    }

    /// Whether entries are shown as large signs.
    pub fn tiled(&self) -> bool {
        self.tiles && self.viewing.is_none() && self.volume.is_some()
    }

    /// Entries beside each other, and the rows each takes.
    pub(super) fn per(&self) -> (usize, usize) {
        if self.tiled() { ((self.wide() / TILE.0).max(1), TILE.1) } else { (1, 1) }
    }

    /// The rows of the window with entries in them.
    pub fn listed(&self) -> (usize, usize) {
        (2 + self.above(), self.grid.1.saturating_sub(1))
    }

    /// The first entry shown of `len` in a window with `rows`, so that the
    /// chosen one is among them.
    pub(super) fn first_row(&self, rows: usize, len: usize) -> usize {
        let (per, high) = self.per();
        let room = (rows.saturating_sub(3 + self.above()) / high).max(1);
        let line = self.selected / per;
        (self.first / per).clamp((line + 1).saturating_sub(room), line).min(len.div_ceil(per).saturating_sub(room)) * per
    }

    /// The entry in the window's row `row`, at the pointer's column.
    pub(super) fn at_row(&self, row: i32) -> Option<usize> {
        let (from, to) = self.listed();
        let row = usize::try_from(row).ok()?.checked_sub(from).filter(|row| row + from < to)?;
        let ((per, high), len) = (self.per(), self.rows_len());
        let col = usize::try_from(self.col).unwrap_or(0).checked_sub(self.side()).filter(|&col| col < self.wide())?;
        let beside = if self.tiled() { Some(col / TILE.0).filter(|&n| n < per)? } else { 0 };
        Some(self.first_row(self.grid.1, len) + row / high * per + beside).filter(|&at| at < len)
    }

    /// Entry `n` of those shown as large signs.
    pub fn tile(&self, n: usize) -> Option<Tile> {
        let (per, high) = self.per();
        let ((from, to), rows) = (self.listed(), self.listing());
        let at = self.first_row(self.grid.1, rows.len) + n;
        let row = from + n / per * high;
        if !self.tiled() || row + high > to {
            return None;
        }
        let slot = *rows.as_slice().get(at)?;
        let entry = self.row(slot.into())?;
        let folder = entry.is_dir();
        let mut name = [0; NAME_BYTES];
        name[..entry.name().len()].copy_from_slice(entry.name().as_bytes());
        Some(Tile {
            at: (row, self.side() + n % per * TILE.0),
            sign: sign_of(if folder { "folder" } else { kind(entry.name()) }),
            folder,
            chosen: at == self.selected,
            marked: self.marks.shown.has(slot.into()),
            name,
            len: entry.name().len(),
        })
    }

    /// The chosen entry's name, for whoever cannot see which one it is.
    pub fn chosen_name(&self, out: &mut dyn FnMut(&[u8])) {
        if let Some(entry) = self.selected_entry() {
            if self.row_at(self.selected).is_some_and(|slot| self.marks.shown.has(slot.into())) {
                out(b"marked ");
            }
            out(entry.name().as_bytes());
            out(b" ");
            out(words::own(if entry.is_dir() { "folder" } else { kind(entry.name()) }, self.words).as_bytes());
        }
    }

    /// The row and column of the window the chosen entry stands at, and the
    /// rows and columns it takes.
    pub fn chosen_at(&self) -> Option<(usize, usize, usize, usize)> {
        let ((per, high), len) = (self.per(), self.rows_len());
        let n = self.selected.checked_sub(self.first_row(self.grid.1, len)).filter(|_| len > 0 && self.viewing.is_none())?;
        let wide = if self.tiled() { TILE.0 } else { self.wide() };
        Some((self.listed().0 + n / per * high, self.side() + n % per * wide, high, wide))
    }

    /// The places, top to bottom: the root, its folders by name, what came
    /// with WolfOS and the trash.
    fn places(&self) -> ([Goal; PLACES], usize) {
        let (mut goals, mut count) = ([Goal::Root; PLACES], 1);
        let Some(volume) = &self.volume else { return (goals, 0) };
        let most = PLACES.min(self.grid.1.saturating_sub(2));
        let trash = self.trash_id();
        let last = usize::from(trash.is_some()) + usize::from(self.archive_mounted());
        let mut slots = [0; PLACES];
        for (slot, entry) in volume.children_at(0).filter(|(_, entry)| entry.is_dir() && entry.id() != trash) {
            // By name, and only as many as there is room for.
            let at = (1..count).find(|&n| volume.at(slots[n]).is_some_and(|other| entry.name() < other.name())).unwrap_or(count);
            let end = (count + 1).min(most.saturating_sub(last));
            if at < end {
                slots.copy_within(at..end - 1, at + 1);
                slots[at] = slot;
                count = end;
            }
        }
        for n in 1..count {
            goals[n] = volume.at(slots[n]).and_then(|entry| entry.id()).map_or(Goal::Root, Goal::Folder);
        }
        for goal in [self.archive_mounted().then_some(Goal::System), trash.map(|_| Goal::Trash)].into_iter().flatten() {
            goals[count.min(PLACES - 1)] = goal;
            count = (count + 1).min(PLACES);
        }
        (goals, count)
    }

    /// The signs of the places, how many there are, and which one this is.
    pub fn place_signs(&self) -> ([Icon; PLACES], usize, Option<usize>) {
        let (goals, count) = self.places();
        let signs = goals.map(|goal| match goal {
            Goal::Root => Icon::Wolf,
            Goal::Folder(_) => Icon::Folder,
            Goal::System => Icon::Shield,
            Goal::Trash => Icon::Archive,
        });
        // The one shown, or the one it is in.
        let mut path = [0; PATH_BYTES];
        let top = self.path(&mut path).split('/').next().filter(|_| self.archive_dir == ArchiveDir::Primary).and_then(|top| self.entry(top)).and_then(|entry| entry.id());
        let on = goals[..count].iter().position(|&goal| match goal {
            Goal::Root => self.archive_dir == ArchiveDir::Primary && self.dir == 0,
            Goal::Folder(id) => top == Some(id),
            Goal::System => self.archive_dir != ArchiveDir::Primary,
            Goal::Trash => self.in_trash(),
        });
        (signs, count, on)
    }

    fn go_place(&mut self, goal: Goal) -> Event {
        let (dir, archive_dir) = match goal {
            Goal::Root => (0, ArchiveDir::Primary),
            Goal::Folder(id) => (id, ArchiveDir::Primary),
            Goal::System => (0, ArchiveDir::System),
            Goal::Trash => (self.trash_id().unwrap_or(0), ArchiveDir::Primary),
        };
        self.show_spot(Spot { dir, archive_dir });
        self.visit();
        self.follow();
        Event::Changed
    }

    /// Show a folder; what was cut or copied stays so.
    fn show_spot(&mut self, spot: Spot) {
        (self.dir, self.archive_dir) = (spot.dir, spot.archive_dir);
        (self.selected, self.first, self.viewing, self.search) = (0, 0, None, None);
        (self.confirm, self.waits, self.carried, self.prompt) = (None, None, None, None);
        self.marks.shown = Slots::NONE;
        self.note = Note::None;
        self.look();
    }

    /// The folder shown now is where the way has led.
    pub(super) fn visit(&mut self) {
        self.trail.go(Spot { dir: self.dir, archive_dir: self.archive_dir });
    }

    /// Whether there is a way back, or on.
    fn ways(&self) -> [bool; 3] {
        [self.trail.now > 0, self.trail.now + 1 < self.trail.count, self.dir != 0 || self.archive_dir != ArchiveDir::Primary]
    }

    /// Go back, or on, to the folder that was shown.
    fn retrace(&mut self, back: bool) -> Event {
        if !self.ways()[usize::from(!back)] {
            return Event::None;
        }
        self.trail.now = if back { self.trail.now - 1 } else { self.trail.now + 1 };
        let from = self.dir;
        self.show_spot(self.trail.spots[self.trail.now]);
        self.select(|entry| from != 0 && entry.primary_id() == Some(from));
        Event::Changed
    }

    /// The keys of all this. `None` leaves the key to others.
    pub(super) fn look_key(&mut self, usage: u16) -> Option<Event> {
        let (per, count) = (self.per().0, self.rows_len());
        Some(match usage {
            LEFT | RIGHT if self.alt => self.retrace(usage == LEFT),
            KEY_L if self.ctrl => {
                let mut path = [0; PATH_BYTES];
                let mut line = Line::of(self.path(&mut path));
                line.select_all();
                self.prompt = Some(Prompt { ask: Ask::Go, line });
                Event::Changed
            }
            KEY_G if !self.ctrl && self.viewing.is_none() => {
                (self.tiles, self.first) = (!self.tiles, 0);
                Event::Changed
            }
            KEY_K if !self.ctrl && self.viewing.is_none() => {
                // One kind after the other, and then all again.
                let at = self.only().map_or(0, |only| ONLY.iter().position(|&own| own == only).map_or(0, |at| at + 1));
                self.only = ONLY.get(at).map(|&kind| (kind, self.dir));
                (self.selected, self.first) = (0, 0);
                Event::Changed
            }
            LEFT | RIGHT | UP | DOWN if self.tiled() && count > 0 => {
                let step = if matches!(usage, UP | DOWN) { per } else { 1 };
                let to = if matches!(usage, UP | LEFT) { self.selected.checked_sub(step) } else { Some(self.selected + step).filter(|&to| to < count) };
                match to {
                    Some(to) => {
                        self.selected = to;
                        Event::Changed
                    }
                    None => Event::None,
                }
            }
            _ => return None,
        })
    }

    /// A folder, or a file's, was asked for by its path.
    pub(super) fn go_there(&mut self, path: &str) -> Event {
        let path = path.trim().trim_matches('/');
        let mut spelled = [0; 3 * PATH_BYTES];
        let path = unicode_text::nfc(path, &mut spelled).unwrap_or("");
        let archive = [ArchiveDir::System, ArchiveDir::Apps].into_iter().find(|dir| dir.path() == path && self.archive_mounted());
        let dir = match (archive, self.entry(path)) {
            (Some(_), _) => Some(0),
            _ if path.is_empty() => Some(0),
            // What the trash keeps for itself is not shown by its path either.
            (_, Some(entry)) if entry.is_dir() => entry.id(),
            _ => None,
        };
        let Some(dir) = dir else { return self.refused(Error::NotFound) };
        self.show_spot(Spot { dir, archive_dir: archive.unwrap_or(ArchiveDir::Primary) });
        Event::Changed
    }

    /// The pointer pressed what is around the list, if that is where it is.
    pub(super) fn press_around(&mut self, row: i32) -> Option<Event> {
        let (side, col) = (self.side(), usize::try_from(self.col).ok()?);
        if side == 0 {
            return None;
        }
        if let Some(col) = col.checked_sub(side) {
            if row != self.above() as i32 {
                return (self.like() > 0 && self.at_row(row).is_none()).then_some(Event::None);
            }
            let way = WAYS.iter().position(|&from| (from..from + BUTTON).contains(&col));
            let before = (self.ctrl, self.alt);
            let end = self.grid.0 - side;
            let event = match way {
                Some(2) => self.key(BACKSPACE, true, b""),
                Some(way) => {
                    let event = self.retrace(way == 0);
                    self.follow();
                    event
                }
                None if (end - LOOKS..end - LOOKS + BUTTON).contains(&col) => {
                    (self.ctrl, self.alt) = (false, false);
                    self.key(KEY_G, true, b"")
                }
                None => {
                    (self.ctrl, self.alt) = (true, false);
                    self.key(KEY_L, true, b"")
                }
            };
            (self.ctrl, self.alt) = before;
            return Some(event);
        }
        let (goals, count) = self.places();
        let goal = usize::try_from(row).ok()?.checked_sub(1).filter(|&n| n < count).map(|n| goals[n]);
        Some(goal.map_or(Event::None, |goal| self.go_place(goal)))
    }

    /// The folder of the place in this row, for what is let go there.
    pub(super) fn place_target(&self, row: i32) -> Option<Held> {
        let (goals, count) = self.places();
        match goals[usize::try_from(row).ok()?.checked_sub(1).filter(|&n| n < count)?] {
            Goal::Root => Some(Held::of("")),
            Goal::Folder(id) => {
                let volume = self.volume.as_ref()?;
                let entry = volume.entries().find(|entry| entry.id() == Some(id))?;
                Some(Held::of(entry.name()))
            }
            Goal::System | Goal::Trash => None,
        }
    }

    /// The places, and the ways and the path in the row with those.
    pub(super) fn around_text(&self, w: &mut Writer<'_>) -> Option<()> {
        let (goals, count) = self.places();
        w.put(b"\x1b[H \x1b[1m")?;
        w.say(b"Places")?;
        w.put(b"\x1b[m")?;
        for (n, goal) in goals[..count].iter().enumerate() {
            w.place(n + 2, 4)?;
            let room = SIDE - 4;
            match goal {
                Goal::Root => w.say_in(b"My files", room)?,
                Goal::System => w.say_in(b"System files", room)?,
                Goal::Trash => w.say_in(b"Trash", room)?,
                Goal::Folder(id) => {
                    let entry = self.volume.as_ref()?.entries().find(|entry| entry.id() == Some(*id));
                    w.shorten(entry.as_ref().map_or("", |entry| entry.name()), room)?
                }
            };
        }
        w.place(1 + self.above(), 1 + self.side())?;
        for ((from, way), sign) in WAYS.into_iter().zip(self.ways()).zip(["\u{2190}", "\u{2192}", "\u{2191}"]) {
            w.place(1 + self.above(), 1 + self.side() + from)?;
            w.put(if way { b"[ " } else { b"\x1b[90m  " })?;
            w.put(sign.as_bytes())?;
            w.put(if way { b" ]" } else { b"\x1b[m" })?;
        }
        w.place(1 + self.above(), 1 + self.grid.0 - LOOKS)?;
        w.put(if self.tiles { "[ \u{2261} ]" } else { "[ \u{25a6} ]" }.as_bytes())?;
        w.place(1 + self.above(), 1 + self.side() + PATH_FROM)
    }

    /// The columns there are for the path, and those before it.
    pub(super) fn path_room(&self) -> (usize, usize) {
        match self.side() {
            0 => (self.grid.0, 0),
            side => (self.grid.0 - side - PATH_FROM - LOOKS - 2, side + PATH_FROM),
        }
    }

    /// The names under the large signs.
    pub(super) fn tiles_text(&self, w: &mut Writer<'_>) -> Option<()> {
        for tile in (0..).map_while(|n| self.tile(n)) {
            w.place(tile.at.0 + TILE.1, tile.at.1 + 1)?;
            w.put(match (tile.chosen, tile.marked) {
                (true, false) => b"\x1b[7m> ",
                (true, true) => b"\x1b[7m>*",
                (false, true) => b" *",
                (false, false) => b"  ",
            })?;
            w.shorten(tile.name(), TILE.0 - 3)?;
            if tile.chosen {
                w.put(b"\x1b[m")?;
            }
        }
        Some(())
    }

    /// Read the beginning of the chosen file, if it is a text and there is
    /// room to show it.
    pub fn peek_at(&mut self) {
        if self.like() == 0 {
            return;
        }
        let entry = self.selected_entry().filter(|entry| !entry.is_dir() && kind(entry.name()) == "text");
        let (Some(BrowserEntry::Primary(_)), Some(slot)) = (entry, self.row_at(self.selected)) else {
            self.peek = None;
            return;
        };
        let of = (self.volume.as_ref().map(|volume| volume.generation()), slot);
        if self.peek.is_some_and(|peek| peek.of == of) {
            return;
        }
        self.peek = None;
        let Some(path) = self.selected_path().filter(|path| self.ready(BY_FILES, path.as_str(), false)) else { return };
        let mut bytes = [0; PEEK];
        if let Some(Ok(len)) = self.volume.as_ref().map(|volume| volume.begins(&mut self.disk, &mut self.scratch, path.as_str(), &mut bytes)) {
            self.peek = Some(Peek { of, bytes, len });
        }
    }

    /// What the chosen entry is like, at the right.
    pub(super) fn like_text(&self, w: &mut Writer<'_>) -> Option<()> {
        let split = self.split();
        let Some(entry) = self.selected_entry().filter(|_| split != 0) else { return Some(()) };
        let (from, to) = self.listed();
        let room = LIKE - 3;
        let mut row = from + 1;
        let mut next = |w: &mut Writer<'_>| {
            row += 1;
            w.place(row - 1, split + 3)
        };
        next(w)?;
        w.put(b"\x1b[1m")?;
        w.shorten(entry.name(), room)?;
        w.put(b"\x1b[m")?;
        next(w)?;
        w.say_in(if entry.is_dir() { b"folder" } else { kind(entry.name()).as_bytes() }, room)?;
        if entry.read_only() {
            next(w)?;
            w.say_in(b"Boot archive (read-only)", room)?;
        }
        if !entry.is_dir() {
            next(w)?;
            w.number(entry.size())?;
            w.put(b" B")?;
        }
        if let BrowserEntry::Primary(entry) = &entry {
            if entry.is_dir() {
                next(w)?;
                let count = entry.id().and_then(|id| Some(self.volume.as_ref()?.children_at(id).count()));
                w.number(count.unwrap_or(0) as u64)?;
                w.say(b" entries")?;
            }
            if let Some(date) = entry.date().and_then(Civil::at) {
                let mut text = [0; 19];
                date.text(&mut text);
                next(w)?;
                w.put(&text[..16])?;
            }
        }
        if self.note == Note::Properties {
            // Where it is, how it is kept, and who may read it.
            let mut path = [0; PATH_BYTES];
            next(w)?;
            w.put(b"/")?;
            w.shorten(self.path(&mut path), room - 1)?;
            if let BrowserEntry::Primary(entry) = &entry && !entry.is_dir() {
                next(w)?;
                w.number(entry.count)?;
                w.say(b" blocks, CRC 0x")?;
                w.hex(entry.crc)?;
                if let Some(by) = shown_by(entry.name()) {
                    next(w)?;
                    w.say(b"Opens with")?;
                    w.put(b" ")?;
                    w.put(by.as_bytes())?;
                }
            }
            for line in [&b"Programs read it only"[..], b"when you let them."] {
                next(w)?;
                w.put(b"\x1b[90m")?;
                w.say_in(line, room)?;
                w.put(b"\x1b[m")?;
            }
            return Some(());
        }
        let slot = self.row_at(self.selected);
        if let Some(peek) = self.peek.as_ref().filter(|peek| Some(peek.of.1) == slot) {
            next(w)?;
            // Not the last line, which may be cut.
            let text = &peek.bytes[..peek.len];
            let text = if peek.len < PEEK { text } else { &text[..text.iter().rposition(|&b| b == b'\n').unwrap_or(0)] };
            for line in rows_of(text, room).take(to.saturating_sub(from + 7)) {
                next(w)?;
                w.put(b"\x1b[90m")?;
                w.fit(line, room)?;
                w.put(b"\x1b[m")?;
            }
        }
        Some(())
    }

    /// What can be done with the entry in row `row`, which is chosen then, or
    /// where there is none with the folder.
    pub fn acts(&mut self, row: i32) -> ([(&'static str, Act); ACTS], usize) {
        let none = ("", Act::Key(0, false));
        let (mut acts, mut count) = ([none; ACTS], 0);
        if self.asking() || self.working() || self.volume.is_none() || self.viewing.is_some() {
            return (acts, 0);
        }
        let mut add = |does: bool, label: &'static str, act: Act| {
            if does && let Some(place) = acts.get_mut(count) {
                *place = (label, act);
                count += 1;
            }
        };
        let key = |usage| Act::Key(usage, false);
        if let Some(at) = self.at_row(row) {
            // Of several that are marked it is about all of them.
            if !self.row_at(at).is_some_and(|slot| self.marks.shown.has(slot.into())) {
                self.marks.shown = Slots::NONE;
            }
            (self.confirm, self.waits, self.note) = (None, None, Note::None);
            self.first = self.first_row(self.grid.1, self.rows_len());
            self.selected = at;
        }
        let entry = self.selected_entry().filter(|_| self.at_row(row).is_some());
        let (trash, own) = (self.in_trash(), self.archive_dir == ArchiveDir::Primary);
        if let Some(entry) = entry {
            let writes = own && !entry.read_only();
            add(!trash || entry.is_dir(), "Open", key(ENTER));
            add(!trash && writes && !entry.is_dir(), "Edit as text", key(KEY_E));
            add(self.at_trash(), "Put back", key(KEY_R));
            add(!trash && writes, "Cut to move", key(KEY_X));
            add(!trash && (writes || !entry.is_dir()), "Copy", key(KEY_C));
            add(!trash && own && self.cut.is_some(), "Paste here", key(KEY_V));
            add(!trash && writes, "Rename", key(F2));
            add(writes, if trash { "Delete for good" } else { "Move to the trash" }, key(DELETE));
            add(true, "Properties", key(KEY_I));
        } else {
            add(!trash && own, "New folder", key(KEY_N));
            add(!trash && own, "New file", key(KEY_F));
            add(!trash && own && self.cut.is_some(), "Paste here", key(KEY_V));
            add(self.at_trash(), "Empty the trash", key(KEY_E));
            add(true, "Search below here", key(F3));
            add(true, "Mark all", Act::Key(KEY_A, true));
            for (order, label) in [(Order::Name, "Sort by name"), (Order::Size, "Sort by size"), (Order::Kind, "Sort by kind"), (Order::Date, "Sort by date")] {
                add(self.order != order, label, Act::Order(order));
            }
            add(own, if self.only().is_none() { "Show one kind only" } else { "Show the next kind" }, key(KEY_K));
            add(true, if self.tiles { "Show as a list" } else { "Show large signs" }, key(KEY_G));
        }
        (acts, count)
    }

    /// The name of the entry in row `row`, if there is one.
    pub fn name_at(&self, row: i32, put: &mut dyn FnMut(&[u8])) -> bool {
        self.at_row(row).and_then(|at| self.row(self.row_at(at)?.into())).map(|entry| put(entry.name().as_bytes())).is_some()
    }

    /// Do what was chosen of `acts`.
    pub fn act(&mut self, act: Act) -> Event {
        match act {
            Act::Order(order) => {
                (self.order, self.selected, self.first) = (order, 0, 0);
                self.follow();
                Event::Changed
            }
            Act::Key(usage, ctrl) => {
                let before = (self.ctrl, self.shift, self.alt);
                (self.ctrl, self.shift, self.alt) = (ctrl, false, false);
                let event = self.key(usage, true, b"");
                (self.ctrl, self.shift, self.alt) = before;
                event
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::tests::started;

    /// What a window of the grid `files` has shows, a string a row.
    fn screen(files: &Files<'_>) -> Vec<String> {
        let (cols, rows) = files.grid;
        let mut bytes = Vec::new();
        files.text_to(cols, rows, &mut |part| { bytes.extend_from_slice(part); Some(()) }).unwrap();
        let mut cells = vec![vec![' '; cols]; rows];
        let (mut row, mut col) = (0, 0);
        for (n, part) in std::str::from_utf8(&bytes).unwrap().split("\x1b[").enumerate() {
            let skip = if n == 0 { 0 } else { part.find(|ch: char| ch.is_ascii_alphabetic()).unwrap() + 1 };
            let (code, count) = (part[..skip].chars().last(), part.get(..skip.saturating_sub(1)).unwrap_or(""));
            match code {
                Some('H') => (row, col) = count.split_once(';').map_or((0, 0), |(row, col)| (row.parse::<usize>().unwrap() - 1, col.parse::<usize>().unwrap() - 1)),
                Some('C') => col += count.parse::<usize>().unwrap(),
                Some('K') => cells[row][if count == "2" { 0 } else { col }..].fill(' '),
                _ => {}
            }
            for ch in part[skip..].chars() {
                match ch {
                    '\r' => col = 0,
                    '\n' => row += 1,
                    ch => {
                        assert!(row < rows && col < cols, "{ch} at {row},{col} of {rows}x{cols}");
                        cells[row][col] = ch;
                        col += 1;
                    }
                }
            }
        }
        cells.into_iter().map(|row| row.into_iter().collect()).collect()
    }

    fn at(files: &Files<'_>) -> String {
        files.path(&mut [0; PATH_BYTES]).to_string()
    }

    fn press(files: &mut Files<'_>, row: usize, col: usize) -> Event {
        files.col = col as i32;
        files.press_row(row as i32, false, Pick::One)
    }

    #[test]
    fn a_wide_window_has_places_and_a_narrow_one_only_the_list() {
        let mut files = started();
        for words in Language::ALL {
            files.words = words;
            for cols in 50..=130 {
                for (viewed, tiles) in [(false, false), (false, true), (true, false)] {
                    (files.grid, files.tiles) = ((cols, 16), tiles);
                    files.select(|entry| entry.name() == "hello.txt");
                    files.follow();
                    files.viewing = None;
                    if viewed { files.press(ENTER); }
                    let shown = screen(&files);
                    assert_eq!(shown[0].contains(words::own("Places", words)), cols >= WIDE && !viewed, "{shown:?}");
                    assert_eq!(files.split() != 0, cols >= WIDEST && !viewed);
                }
            }
        }
        files.words = Language::English;
        (files.grid, files.viewing) = ((90, 16), None);
        let shown = screen(&files);
        for (row, place) in ["Places", "My files", "docs", "notes"].into_iter().enumerate() {
            assert!(shown[row][..SIDE].contains(place), "{shown:?}");
        }
        assert!(shown[0].contains("\u{2190}") && !shown[0].contains("[ \u{2190} ]") && shown[0].contains("  /"), "{}", shown[0]);
        assert!(shown[2][SIDE..].starts_with("   docs/"), "{shown:?}");
    }

    #[test]
    fn one_kind_of_files_is_shown_beside_the_folders() {
        let mut files = started();
        files.grid = (90, 16);
        for name in ["a.png", "b.wav", "c.bin"] {
            files.write_file(name, b"x").unwrap();
        }
        let names = |files: &Files<'_>| screen(files)[2..].iter().filter_map(|row| row[SIDE..].split_whitespace().find(|word| word.contains('.')).map(str::to_string)).collect::<Vec<_>>();
        assert_eq!(names(&files), ["a.png", "b.wav", "c.bin", "hello.txt"]);
        for (kind, want) in [("picture", "a.png"), ("sound", "b.wav"), ("text", "hello.txt")] {
            files.press(KEY_K);
            let shown = screen(&files);
            assert!(shown[1].contains(&format!("Shown: folders and {kind}")) && shown.iter().any(|row| row.contains("docs/")), "{shown:?}");
            assert_eq!(names(&files), [want]);
        }
        // Another folder shows all, and so does the press after the last kind.
        files.go_to("docs");
        assert_eq!((files.only(), names(&files).len()), (None, 2));
        files.go_to("");
        assert_eq!(files.only(), Some("text"));
        for _ in 3..=ONLY.len() { files.press(KEY_K); }
        assert_eq!((files.only(), names(&files).len()), (None, 4));
    }

    #[test]
    fn properties_say_where_a_file_is_and_how_it_is_kept() {
        let mut files = started();
        files.write_file("docs/a.png", b"picture").unwrap();
        files.go_to("docs");
        for (cols, words) in [(90, Language::English), (90, Language::Turkish), (130, Language::English)] {
            (files.grid, files.words) = ((cols, 20), words);
            files.select(|entry| entry.name() == "a.png");
            files.press(KEY_I);
            assert!(files.split() != 0);
            let shown = screen(&files).iter().map(|row| row.chars().skip(files.split()).collect::<String>()).collect::<Vec<_>>().join("\n");
            for part in ["a.png", "/docs", "7 B", "view", words::own("picture", words), words::own("Programs read it only", words)] {
                assert!(shown.contains(part), "{part}: {shown}");
            }
        }
    }

    #[test]
    fn places_and_the_way_back_and_on() {
        let mut files = started();
        files.grid = (90, 16);
        assert_eq!(files.place_signs().2, Some(0));
        // A place, by the pointer; and back by the button, on by a key.
        assert_eq!((press(&mut files, 3, 5), at(&files).as_str()), (Event::Changed, "notes"));
        assert_eq!(files.place_signs().2, Some(2));
        press(&mut files, 2, 5);
        assert_eq!(at(&files), "docs");
        assert_eq!((press(&mut files, 0, SIDE + 2), at(&files).as_str()), (Event::Changed, "notes"));
        press(&mut files, 0, SIDE + 2);
        assert_eq!((at(&files).as_str(), files.selected), ("", 1), "where it came from is chosen");
        assert_eq!(press(&mut files, 0, SIDE + 2), Event::None, "there is no way further back");
        files.alt = true;
        assert_eq!((files.key(RIGHT, true, b""), at(&files).as_str()), (Event::Changed, "notes"));
        assert_eq!((files.key(RIGHT, true, b""), files.key(RIGHT, true, b""), at(&files).as_str()), (Event::Changed, Event::None, "docs"));
        assert_eq!((files.key(LEFT, true, b""), at(&files).as_str()), (Event::Changed, "notes"));
        files.alt = false;
        // Another way from here on: the old one is gone.
        assert_eq!((press(&mut files, 0, SIDE + 14), at(&files).as_str()), (Event::Changed, ""), "up");
        assert_eq!(files.ways(), [true, false, false]);
        // A folder that is gone is not gone back to.
        press(&mut files, 2, 5);
        press(&mut files, 1, 5);
        files.make_folder("gone").unwrap();
        files.go_to("gone");
        files.go_to("");
        files.remove("gone").unwrap();
        press(&mut files, 0, SIDE + 2);
        assert_eq!(at(&files), "");
        // More steps than are kept.
        for n in 0..50 { press(&mut files, 2 + n % 2, 5); }
        for _ in 0..50 { press(&mut files, 0, SIDE + 2); }
        assert!(files.trail.now == 0 && ["docs", "notes"].contains(&at(&files).as_str()));
    }

    #[test]
    fn a_path_is_typed_where_the_path_stands() {
        let mut files = started();
        files.make_folder("docs/deep").unwrap();
        for cols in [50, 90] {
            files.grid = (cols, 16);
            files.go_to("");
            files.ctrl = true;
            assert_eq!(files.key(KEY_L, true, b""), Event::Changed);
            files.ctrl = false;
            for b in b"/docs/deep/" { files.key(0x04, true, &[*b]); }
            assert!(screen(&files)[0].contains(" /docs/deep/"), "{:?}", screen(&files)[0]);
            assert_eq!((files.key(ENTER, true, b""), at(&files).as_str()), (Event::Changed, "docs/deep"));
            assert!(files.ways()[0]);
        }
        // Pressing the path is the same, and what is not there is said.
        press(&mut files, 0, SIDE + PATH_FROM + 3);
        for b in b"nowhere" { files.key(0x04, true, &[*b]); }
        assert_eq!((files.key(ENTER, true, b""), at(&files).as_str()), (Event::Failed(Error::NotFound), "docs/deep"));
        // A name has no slash still, and as much room as a name has.
        files.key(KEY_N, true, b"n");
        for _ in 0..NAME_BYTES + 8 { files.key(0x04, true, b"/"); files.key(0x04, true, b"a"); }
        assert_eq!(files.key(ENTER, true, b""), Event::Committed);
        assert!(files.exists(&format!("docs/deep/{}", "a".repeat(NAME_BYTES))));
    }

    #[test]
    fn large_signs_are_chosen_beside_and_below_each_other() {
        let mut files = started();
        for n in 0..30 { files.write_file(&format!("notes/{n:02}.txt"), b"x").unwrap(); }
        files.grid = (90, 20);
        files.go_to("notes");
        press(&mut files, 0, 90 - LOOKS + 1);
        assert!(files.tiled());
        let per = files.per().0;
        assert_eq!(per, (90 - SIDE) / TILE.0);
        for (key, want) in [(RIGHT, 1), (DOWN, 1 + per), (LEFT, per), (UP, 0), (UP, 0), (LEFT, 0), (END, 30), (DOWN, 30), (RIGHT, 30), (HOME, 0), (PAGE_DOWN, 4 * per)] {
            files.key(key, true, b"");
            assert_eq!(files.selected, want, "{key:#x}");
            let shown: Vec<_> = (0..).map_while(|n| files.tile(n)).collect();
            assert_eq!(shown.iter().filter(|tile| tile.chosen).count(), 1);
            assert!(shown.iter().all(|tile| tile.at.0 >= 2 && tile.at.0 + TILE.1 < 20 && tile.at.1 + TILE.0 <= 90));
            assert!(screen(&files).iter().any(|row| row.contains(&format!("> {}", files.selected_entry().unwrap().name()))));
        }
        // The pointer finds each where it is shown.
        files.key(HOME, true, b"");
        for tile in (0..).map_while(|n| files.tile(n)).collect::<Vec<_>>() {
            press(&mut files, tile.at.0 + 1, tile.at.1 + 5);
            assert_eq!(files.selected_entry().unwrap().name(), tile.name());
        }
        let mut said = Vec::new();
        files.chosen_name(&mut |bytes| said.extend_from_slice(bytes));
        assert!(String::from_utf8(said).unwrap().ends_with(".txt text"));
        assert!((0..).map_while(|n| files.tile(n)).all(|tile| tile.sign == Icon::Text));
        files.key(KEY_G, true, b"g");
        assert!(!files.tiled() && files.tile(0).is_none());
    }

    #[test]
    fn what_an_entry_is_like_stands_beside_it() {
        let mut files = started();
        files.grid = (120, 20);
        files.go_to("");
        files.key(END, true, b"");
        let beside = |files: &Files<'_>| screen(files).iter().map(|row| row.chars().skip(files.split()).collect::<String>().trim().to_string()).collect::<Vec<_>>();
        let shown = beside(&files);
        for line in ["hello.txt", "text", "19 B", "Hello from WolfFS."] {
            assert!(shown.contains(&line.to_string()), "{line}: {shown:?}");
        }
        // Another text in its place is another text beside it.
        files.write_file("hello.txt", b"new\nlines\n").unwrap();
        files.follow();
        assert!(beside(&files).contains(&"lines".to_string()));
        files.key(HOME, true, b"");
        assert!(files.peek.is_none() && beside(&files).contains(&"2 entries".to_string()), "{:?}", beside(&files));
        files.write_file("a.bin", &[0xff; 900]).unwrap();
        files.select(|entry| entry.name() == "a.bin");
        files.follow();
        assert!(files.peek.is_none(), "only texts are shown");
    }

    #[test]
    fn files_are_in_the_order_asked_for() {
        let mut files = started();
        files.make_folder("m").unwrap();
        for (name, bytes) in [("b.txt", 5), ("a.wav", 9), ("c.png", 7), ("d.txt", 1)] {
            files.write_file(&format!("m/{name}"), &vec![0; bytes]).unwrap();
        }
        files.go_to("m");
        for (order, want) in [(Order::Name, ["a.wav", "b.txt", "c.png", "d.txt"]), (Order::Size, ["a.wav", "c.png", "b.txt", "d.txt"]), (Order::Kind, ["c.png", "a.wav", "b.txt", "d.txt"])] {
            assert_eq!(files.act(Act::Order(order)), Event::Changed);
            let names: Vec<_> = files.listing().as_slice().iter().map(|&row| files.row(row.into()).unwrap().name().to_string()).collect();
            assert_eq!(names, want, "{order:?}");
        }
    }

    #[test]
    fn the_menu_has_what_can_be_done_and_does_it() {
        let mut files = started();
        files.grid = (90, 16);
        files.go_to("");
        files.col = SIDE as i32 + 4;
        let labels = |files: &mut Files<'_>, row| {
            let (acts, count) = files.acts(row);
            acts[..count].to_vec()
        };
        // On a file, which is chosen by it.
        let acts = labels(&mut files, 4);
        assert_eq!(files.selected_entry().unwrap().name(), "hello.txt");
        assert_eq!(acts.iter().map(|act| act.0).collect::<Vec<_>>(), ["Open", "Edit as text", "Cut to move", "Copy", "Rename", "Move to the trash", "Properties"]);
        files.act(acts[3].1);
        let folder = labels(&mut files, 9);
        assert!(folder.iter().any(|act| act.0 == "Paste here") && folder.iter().any(|act| act.0 == "New folder"));
        assert!(folder.len() <= ACTS && folder.last().unwrap().0 == "Show large signs");
        files.act(folder.last().unwrap().1);
        assert!(files.tiled());
        files.act(folder.last().unwrap().1);
        // To the trash: the question is answered by the pointer too.
        files.act(acts[5].1);
        assert_eq!(files.note(), Note::ConfirmTrash);
        assert_eq!((press(&mut files, 15, SIDE + 3), files.exists("hello.txt")), (Event::Committed, false));
        // The archive's are only read, and a question stands in the way.
        files.key(KEY_N, true, b"n");
        assert!(labels(&mut files, 3).is_empty());
        files.key(ESCAPE, true, b"");
        // What is said has words of every language.
        for words in Language::ALL.into_iter().filter(|&words| words != Language::English) {
            for (label, _) in acts.iter().chain(&folder) {
                assert_ne!(words::own(label, words), *label, "{words:?}");
            }
        }
    }
}
