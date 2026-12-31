//! The desktop's launcher (ADR-0334): a small menu above the taskbar's
//! Wolf button that starts an application or powers the machine off or
//! restarts it. What is typed looks for a program by its name, among those
//! that came with WolfOS and those in /apps too (ADR-0502); Left and Right
//! go through them by where they are from. The same menu shows what can be
//! done with what the other button of the pointer is pressed on (ADR-0623).
//! It opens from the Wolf button or a tap of Left GUI. Pure:
//! no devices, no allocation; the desk draws `text` into a terminal window.

pub use wolfos_model::file_kinds::From;
use wolfos_model::icons::Icon;
use wolfos_model::marks::Row;
use wolfos_model::speech::Language;
use wolfos_model::unicode_text;
use wolfos_model::desk_words as words;

/// What an entry does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    /// The application at this place in the desk's application list.
    App(usize),
    /// The program at this place in the menu's own list.
    Program(usize),
    /// Have somebody else at the machine (ADR-0531).
    /// Show the keys.
    Keys,
    SignOut,
    Restart,
    PowerOff,
    /// What the caller has at this place of what it gave `Menu::about`.
    Act(usize),
    /// A setting, or a file, whose name has what is looked for, at this place
    /// of those the caller found (ADR-0628).
    Found(usize),
}

/// What somebody else found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// WolfSettings' row of this number, by its English name.
    Setting(u8),
    /// The volume's entry in this slot.
    File(u16),
    Folder(u16),
}

/// How many of them there can be.
pub const FOUND: usize = 16;

/// The menu's entries, top to bottom, with their labels.
pub const ENTRIES: [(&[u8], Entry); 9] = [
    (b"WolfTerminal", Entry::App(0)),
    (b"WolfMonitor", Entry::App(1)),
    (b"WolfSettings", Entry::App(2)),
    (b"WolfFiles", Entry::App(3)),
    (b"WolfEditor", Entry::App(4)),
    (b"Keys", Entry::Keys),
    (b"Sign out", Entry::SignOut),
    (b"Restart", Entry::Restart),
    (b"Power off", Entry::PowerOff),
];

/// The kinds the programs are shown by, at the menu's end.
const TABS: [&str; 3] = ["Start", "Programs", "Installed"];
/// Entries that show at once, and the most of a menu about something.
pub const SHOWN: usize = ENTRIES.len();
pub const ACTS: usize = 13;
/// Rows the menu takes at most: a heading, then one per entry.
pub const ROWS: usize = 1 + ACTS;
/// Columns the menu takes.
pub const COLS: usize = 30;

/// Columns before a label: the mark of the chosen one, and its sign.
const INDENT: usize = 5;
/// The first of the entries that act on the machine, apart from the rest.
const MACHINE: usize = 6;

/// The row of the text above which they begin, 0 where they are not apart.
pub fn rule(menu: &Menu) -> usize {
    if menu.typed == 0 && menu.tab == 0 && menu.about == 0 { 1 + MACHINE } else { 0 }
}

/// The sign of the entry in row `n` of the text (ADR-0620).
pub fn sign(menu: &Menu, n: usize) -> Row {
    if menu.about != 0 {
        return Row::default();
    }
    if n == 0 {
        return Row { sign: Some(if menu.typed == 0 { Icon::Wolf } else { Icon::Search }), bright: true, ..Row::default() };
    }
    let (entries, count) = menu.shown();
    let sign = entries[..count].get(n - 1).map(|entry| match entry {
        Entry::App(0) => Icon::Terminal,
        Entry::App(1) => Icon::Monitor,
        Entry::App(2) => Icon::Settings,
        Entry::App(3) => Icon::Files,
        Entry::App(4) => Icon::Editor,
        Entry::App(_) | Entry::Program(_) => Icon::Program,
        Entry::Keys => Icon::Keyboard,
        Entry::SignOut => Icon::Leave,
        Entry::Restart => Icon::Restart,
        Entry::PowerOff => Icon::Power,
        Entry::Act(_) => Icon::Wolf,
        Entry::Found(n) => match menu.what(*n) {
            Some(What::File(_)) => Icon::Text,
            Some(What::Folder(_)) => Icon::Folder,
            _ => Icon::Settings,
        },
    });
    Row { sign, ..Row::default() }
}

/// What a key did to the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// Nothing that shows.
    None,
    /// Another entry is selected.
    Moved,
    /// Enter (or a click) on this entry.
    Chosen(Entry),
    /// Escape: close without choosing.
    Dismissed,
}

const UP: u16 = 0x52;
const DOWN: u16 = 0x51;
const LEFT: u16 = 0x50;
const RIGHT: u16 = 0x4f;
const ENTER: u16 = 0x28;
pub const KEYPAD_ENTER: u16 = 0x58;
const ESCAPE: u16 = 0x29;

/// The most programs the menu knows, and the most bytes of a name.
pub const PROGRAMS: usize = 64;
pub const NAME: usize = 32;
/// The most bytes looked for.
const QUERY: usize = 32;
/// Room for `text`.
pub const TEXT: usize = 2048;

/// Where WolfLinux has a file for each of its programs, called as the menu shows them.
pub const LINUX: &str = "data/linux/var/lib/wolfos/menu";

#[derive(Clone, Copy)]
struct Name {
    text: [u8; NAME],
    len: u8,
    from: From,
}

/// Large: keep it static.
pub struct Menu {
    /// The language it writes; what is typed finds the English names too.
    pub words: Language,
    selected: usize,
    query: [u8; QUERY],
    typed: usize,
    programs: [Name; PROGRAMS],
    count: usize,
    /// Which of `TABS` shows.
    tab: usize,
    /// How many of these there are, if it is about something, whose name
    /// then stands in its heading.
    about: usize,
    acts: [&'static str; ACTS],
    found: [(What, Name); FOUND],
    finds: usize,
}

impl Menu {
    pub const fn new() -> Self {
        Self { words: Language::English, selected: 0, query: [0; QUERY], typed: 0, programs: [Name { text: [0; NAME], len: 0, from: From::Own }; PROGRAMS], count: 0, tab: 0, about: 0, acts: [""; ACTS], found: [(What::Setting(0), Name { text: [0; NAME], len: 0, from: From::Own }); FOUND], finds: 0 }
    }

    /// As it is when it opens: nothing typed, and no programs yet.
    pub fn open(&mut self) {
        (self.selected, self.typed, self.count, self.tab, self.about, self.finds) = (0, 0, 0, 0, 0, 0);
    }

    /// What can be done with `name`, instead of what can be started.
    pub fn about(&mut self, name: &str, acts: &[&'static str]) {
        self.open();
        let end = unicode_text::fit(name, QUERY.min(COLS - 2)).0.min(name.len());
        let end = (0..=end.min(QUERY)).rev().find(|&end| name.is_char_boundary(end)).unwrap_or(0);
        self.query[..end].copy_from_slice(&name.as_bytes()[..end]);
        self.about = acts.len().min(ACTS);
        self.typed = end;
        self.acts[..self.about].copy_from_slice(&acts[..self.about]);
    }

    /// What it says can be done.
    #[cfg(test)]
    pub fn labels(&self) -> Vec<&'static str> {
        self.acts[..self.about].to_vec()
    }

    /// Whether it is about something.
    pub const fn is_about(&self) -> bool {
        self.about != 0
    }

    /// The rows it takes now.
    pub const fn rows(&self) -> usize {
        if self.about == 0 { 2 + SHOWN } else { 1 + self.about }
    }

    /// There is a program `name`; a file in /apps is without its ending.
    pub fn add(&mut self, name: &str, from: From) {
        if let Some(place) = self.programs.get_mut(self.count)
            && name.len() <= NAME
        {
            place.text[..name.len()].copy_from_slice(name.as_bytes());
            (place.len, place.from) = (name.len() as u8, from);
            self.count += 1;
        }
    }

    /// What was found for what was typed before is no longer it.
    pub fn forget(&mut self) {
        self.finds = 0;
    }

    /// A setting or a file that is found too. Of a long name its beginning is
    /// shown. Whether there is room for more.
    pub fn find(&mut self, name: &str, what: What) -> bool {
        if let Some((own, text)) = self.found.get_mut(self.finds) {
            let end = (0..=name.len().min(NAME)).rev().find(|&end| name.is_char_boundary(end)).unwrap_or(0);
            text.text[..end].copy_from_slice(&name.as_bytes()[..end]);
            (text.len, *own) = (end as u8, what);
            self.finds += 1;
        }
        self.finds < FOUND
    }

    pub fn what(&self, n: usize) -> Option<What> {
        self.found[..self.finds].get(n).map(|found| found.0)
    }

    pub const fn count(&self) -> usize {
        self.count
    }

    /// The name of program `n`, and where it is from.
    pub fn program(&self, n: usize) -> Option<(&str, From)> {
        let name = self.programs[..self.count].get(n)?;
        Some((core::str::from_utf8(&name.text[..usize::from(name.len)]).ok()?, name.from))
    }

    pub fn query(&self) -> &str {
        core::str::from_utf8(&self.query[..self.typed]).unwrap_or("")
    }

    fn label(&self, entry: Entry) -> &str {
        match entry {
            Entry::Program(n) => self.program(n).map_or("", |(name, _)| name),
            Entry::Found(n) => self.found[..self.finds].get(n).and_then(|(_, name)| core::str::from_utf8(&name.text[..usize::from(name.len)]).ok()).unwrap_or(""),
            // What has no words of ours is called by a name that was added.
            Entry::Act(n) => match self.acts.get(n).copied() {
                Some("") => self.program(n).map_or("", |(name, _)| name),
                words => words.unwrap_or(""),
            },
            _ => ENTRIES.iter().find(|(_, own)| *own == entry).and_then(|(label, _)| core::str::from_utf8(label).ok()).unwrap_or(""),
        }
    }

    /// The label as it is written.
    fn written(&self, entry: Entry) -> &str {
        match entry {
            Entry::Program(_) => self.label(entry),
            Entry::Found(n) if !matches!(self.what(n), Some(What::Setting(_))) => self.label(entry),
            Entry::Act(n) if self.acts.get(n) == Some(&"") => self.label(entry),
            _ => words::own(self.label(entry), self.words),
        }
    }

    /// Everything there is to choose from now, in order.
    fn all(&self) -> impl Iterator<Item = Entry> + '_ {
        let query = if self.about == 0 { self.query().trim() } else { "" };
        let (own, tab) = (self.about == 0 && (self.tab == 0 || !query.is_empty()), self.tab);
        let acts = (0..self.about).map(Entry::Act);
        let programs = (0..if self.about == 0 { self.count } else { 0 }).filter(move |&n| match tab {
            _ if !query.is_empty() => true,
            0 => false,
            tab => (self.programs[n].from != From::Own) == (tab == 2),
        });
        let entries = ENTRIES.iter().filter(move |_| own).map(|&(_, entry)| entry).chain(programs.map(Entry::Program));
        // Those were looked for already.
        let found = (0..if self.about == 0 && !query.is_empty() { self.finds } else { 0 }).map(Entry::Found);
        acts.chain(entries.filter(move |&entry| query.is_empty() || unicode_text::contains(self.label(entry), query) || unicode_text::contains(self.written(entry), query))).chain(found)
    }

    /// The first of those that shows, so that the chosen one does.
    fn first(&self) -> usize {
        if self.about == 0 { (self.selected + 1).saturating_sub(SHOWN) } else { 0 }
    }

    /// The entries on its rows, and how many.
    pub fn shown(&self) -> ([Entry; ACTS], usize) {
        let (mut rows, mut count) = ([Entry::Act(0); ACTS], 0);
        let most = if self.about == 0 { SHOWN } else { ACTS };
        for (row, entry) in rows.iter_mut().zip(self.all().skip(self.first()).take(most)) {
            *row = entry;
            count += 1;
        }
        (rows, count)
    }

    fn at(&self, row: usize) -> Option<Entry> {
        let (rows, count) = self.shown();
        rows[..count].get(row).copied()
    }

    /// The pointer is on row `row`: the entry there is the chosen one.
    /// Whether it was not before.
    pub fn point(&mut self, row: usize) -> bool {
        match row.checked_sub(1).filter(|&entry| self.at(entry).is_some()) {
            Some(entry) => {
                let entry = entry + self.first();
                core::mem::replace(&mut self.selected, entry) != entry
            }
            None => false,
        }
    }

    /// One press or release of a HID usage. Up and Down move the selection
    /// and wrap; Enter chooses; Escape takes back what was typed, or
    /// dismisses. Releases do nothing.
    pub fn key(&mut self, usage: u16, down: bool) -> Choice {
        if !down {
            return Choice::None;
        }
        let count = self.all().count().max(1);
        match usage {
            UP => {
                self.selected = (self.selected + count - 1) % count;
                Choice::Moved
            }
            DOWN => {
                self.selected = (self.selected + 1) % count;
                Choice::Moved
            }
            LEFT | RIGHT if self.about == 0 && self.typed == 0 => {
                let on = if usage == RIGHT { 1 } else { TABS.len() - 1 };
                self.show_tab((self.tab + on) % TABS.len());
                Choice::Moved
            }
            ENTER | KEYPAD_ENTER => self.all().nth(self.selected).map_or(Choice::None, Choice::Chosen),
            ESCAPE if self.typed > 0 && self.about == 0 => {
                (self.typed, self.selected) = (0, 0);
                Choice::Moved
            }
            ESCAPE => Choice::Dismissed,
            _ => Choice::None,
        }
    }

    fn show_tab(&mut self, tab: usize) {
        (self.tab, self.selected) = (tab, 0);
    }

    /// The columns tab `n` stands in.
    fn tab_at(&self, n: usize) -> (usize, usize) {
        let wide = |tab: &str| 2 + unicode_text::text_width(words::own(tab, self.words));
        let from = 1 + TABS[..n].iter().map(|tab| wide(tab)).sum::<usize>();
        (from, from + wide(TABS[n]))
    }

    /// What a key wrote, as a terminal is told it. Whether it changed what
    /// is looked for.
    pub fn write(&mut self, bytes: &[u8]) -> bool {
        let Some(text) = core::str::from_utf8(bytes).ok().filter(|_| self.about == 0) else { return false };
        if matches!(bytes, [8 | 0x7f]) {
            let last = self.query().char_indices().last().map(|(at, _)| at);
            self.selected = 0;
            return last.map(|at| self.typed = at).is_some();
        }
        // A blank before anything looks for nothing.
        let blank = self.typed == 0 && text.trim().is_empty();
        if blank || text.chars().any(char::is_control) || self.typed + text.len() > QUERY {
            return false;
        }
        self.query[self.typed..self.typed + text.len()].copy_from_slice(bytes);
        self.typed += text.len();
        self.selected = 0;
        true
    }

    /// A click at row `row` of the menu (0 is the heading) and column `col`:
    /// the entry there is selected and chosen, or its tab shown.
    pub fn click(&mut self, row: usize, col: usize) -> Choice {
        if self.about == 0 && self.typed == 0 && row == 1 + SHOWN {
            let tab = (0..TABS.len()).find(|&n| (self.tab_at(n).0..self.tab_at(n).1).contains(&col));
            return tab.map_or(Choice::None, |tab| {
                self.show_tab(tab);
                Choice::Moved
            });
        }
        match row.checked_sub(1).and_then(|row| Some((row, self.at(row)?))) {
            Some((row, entry)) => {
                self.selected = row + self.first();
                Choice::Chosen(entry)
            }
            None => Choice::None,
        }
    }

    /// The whole menu as terminal output: clear, a heading or what is looked
    /// for, then each entry on its own row, the selected one in inverse
    /// video. Returns the bytes written, or `None` if `out` is too small.
    pub fn text(&self, out: &mut [u8]) -> Option<usize> {
        let mut n = 0;
        let mut put = |bytes: &[u8]| -> Option<()> {
            out.get_mut(n..n + bytes.len())?.copy_from_slice(bytes);
            n += bytes.len();
            Some(())
        };
        put(b"\x1b[?25l\x1b[H\x1b[2J\x1b[1m")?;
        if self.about != 0 {
            put(b" ")?;
            put(self.query().as_bytes())?;
            put(b"\x1b[m")?;
        } else if self.typed == 0 {
            put(b"   Wolf\x1b[m ")?;
            put(words::own("type to find", self.words).as_bytes())?;
        } else {
            // Its end, where it is longer than there is room for.
            let mut from = 0;
            while unicode_text::text_width(&self.query()[from..]) > COLS - 4 {
                from = unicode_text::next_cluster(self.query(), from);
            }
            put(b" > ")?;
            put(&self.query().as_bytes()[from..])?;
            put(b"\x1b[7m \x1b[m")?;
        }
        let (rows, count) = self.shown();
        if count == 0 {
            put(b"\r\n     ")?;
            put(words::own("nothing found", self.words).as_bytes())?;
        }
        let indent = if self.about == 0 { INDENT } else { 3 };
        for (index, &entry) in rows[..count].iter().enumerate() {
            let chosen = index + self.first() == self.selected;
            put(if chosen { b"\r\n\x1b[7m >" } else { b"\r\n  " })?;
            put(&b"   "[..indent - 2])?;
            let label = self.written(entry);
            let (end, cells) = unicode_text::fit(label, COLS - indent);
            put(&label.as_bytes()[..end])?;
            for _ in cells + indent..COLS {
                put(b" ")?;
            }
            put(b"\x1b[m")?;
        }
        if self.about == 0 && self.typed == 0 {
            for _ in count.max(1)..SHOWN + 1 {
                put(b"\r\n")?;
            }
            for (at, tab) in TABS.iter().enumerate() {
                put(if at == 0 { b" " } else { b"" })?;
                put(if at == self.tab { b"\x1b[7m " } else { b"\x1b[90m " })?;
                put(words::own(tab, self.words).as_bytes())?;
                put(b" \x1b[m")?;
            }
        }
        Some(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_move_wrap_choose_and_dismiss() {
        let mut menu = Menu::new();
        assert_eq!(menu.key(DOWN, false), Choice::None);
        assert_eq!(menu.key(UP, true), Choice::Moved);
        assert_eq!(menu.selected, ENTRIES.len() - 1);
        assert_eq!(menu.key(ENTER, true), Choice::Chosen(Entry::PowerOff));
        assert_eq!(menu.key(DOWN, true), Choice::Moved);
        assert_eq!(menu.selected, 0);
        menu.key(DOWN, true);
        menu.key(DOWN, true);
        assert_eq!(menu.key(KEYPAD_ENTER, true), Choice::Chosen(Entry::App(2)));
        assert_eq!(menu.key(ESCAPE, true), Choice::Dismissed);
        assert_eq!(menu.key(0x04, true), Choice::None);
        assert_eq!(menu.selected, 2);
    }

    #[test]
    fn what_is_looked_for_is_found_among_settings_and_files_too() {
        let mut menu = Menu::new();
        menu.words = Language::Turkish;
        menu.find("Volume", What::Setting(3));
        assert!(menu.all().all(|entry| !matches!(entry, Entry::Found(_))), "nothing is looked for");
        menu.write(b"o");
        menu.find("notlar.txt", What::File(9));
        assert!(menu.find(&"\u{e7}".repeat(NAME), What::Folder(2)));
        let last: Vec<_> = menu.all().collect();
        assert_eq!(last[last.len() - 3..], [Entry::Found(0), Entry::Found(1), Entry::Found(2)]);
        assert_eq!([0, 1].map(|n| menu.written(Entry::Found(n)).to_string()), [words::own("Volume", Language::Turkish), "notlar.txt"]);
        assert_eq!(menu.label(Entry::Found(2)).chars().count(), NAME / 2);
        menu.key(UP, true);
        assert_eq!((menu.key(ENTER, true), menu.what(2)), (Choice::Chosen(Entry::Found(2)), Some(What::Folder(2))));
        for _ in 0..FOUND {
            menu.find("x", What::File(1));
        }
        assert!(!menu.find("x", What::File(1)) && menu.what(FOUND).is_none());
        menu.forget();
        assert_eq!(menu.what(0), None);
    }

    #[test]
    fn clicks_choose_the_entry_on_their_row() {
        let mut menu = Menu::new();
        assert_eq!(menu.click(0, 5), Choice::None, "the heading");
        assert_eq!(menu.click(4, 5), Choice::Chosen(Entry::App(3)));
        assert_eq!(menu.click(5, 5), Choice::Chosen(Entry::App(4)));
        assert_eq!(menu.click(6, 5), Choice::Chosen(Entry::Keys));
        assert_eq!(menu.click(7, 5), Choice::Chosen(Entry::SignOut));
        assert_eq!(menu.click(8, 5), Choice::Chosen(Entry::Restart));
        assert_eq!(menu.selected, 7);
        assert_eq!(menu.click(ROWS, 5), Choice::None);
        assert_eq!(menu.selected, 7);
        assert_eq!(menu.click(1, 5), Choice::Chosen(Entry::App(0)));
        // The pointer alone only marks an entry.
        assert!(menu.point(3) && !menu.point(3) && !menu.point(0) && !menu.point(ROWS));
        assert_eq!(menu.selected, 2);
    }

    #[test]
    fn the_text_marks_the_selection_and_fits() {
        let mut menu = Menu::new();
        menu.key(DOWN, true);
        let mut out = [0u8; TEXT];
        let n = menu.text(&mut out).unwrap();
        let text = core::str::from_utf8(&out[..n]).unwrap();
        assert!(text.starts_with("\x1b[?25l\x1b[H\x1b[2J"));
        assert!(text.contains("\x1b[7m >   WolfMonitor"));
        assert!(text.contains("     WolfTerminal"));
        assert_eq!(text.matches("\r\n").count(), ENTRIES.len() + 1);
        assert!(ENTRIES.iter().all(|(label, _)| label.len() + INDENT <= COLS));
        // Too small a buffer is refused, not cut.
        assert_eq!(menu.text(&mut out[..n - 1]), None);
        assert!(matches!(ENTRIES[MACHINE].1, Entry::SignOut) && matches!(ENTRIES[MACHINE - 1].1, Entry::Keys));
        // Every entry is reachable and distinct.
        let entries: Vec<Entry> = ENTRIES.iter().map(|e| e.1).collect();
        for (i, a) in entries.iter().enumerate() {
            assert!(!entries[i + 1..].contains(a));
        }
    }

    #[test]
    fn what_is_typed_finds_programs() {
        let mut menu = Menu::new();
        menu.open();
        for name in ["calc", "ls", "Şablon", "calendar"] {
            menu.add(name, if name == "calendar" { From::File } else { From::Own });
        }
        let labels = |menu: &Menu| {
            let (rows, count) = menu.shown();
            rows[..count].iter().map(|&entry| menu.label(entry).to_string()).collect::<Vec<_>>()
        };
        assert_eq!(labels(&menu).len(), ENTRIES.len());
        assert!(!menu.write(b" ") && !menu.write(b"\x03") && !menu.write(b"\x1b[A") && !menu.write(b"\x7f"));
        menu.key(DOWN, true);
        assert!(menu.write(b"C") && menu.write(b"a"));
        // The capital does not matter, and the first found is chosen.
        assert_eq!((labels(&menu), menu.selected), (vec!["calc".into(), "calendar".into()], 0));
        assert_eq!(menu.key(UP, true), Choice::Moved);
        assert_eq!((menu.key(ENTER, true), menu.program(3)), (Choice::Chosen(Entry::Program(3)), Some(("calendar", From::File))));
        let mut out = [0u8; TEXT];
        let n = menu.text(&mut out).unwrap();
        let text = core::str::from_utf8(&out[..n]).unwrap();
        assert!(text.contains(" > Ca\x1b[7m ") && text.contains("\x1b[7m >   calendar"), "{text:?}");
        assert_eq!((menu.click(1, 5), menu.click(3, 5)), (Choice::Chosen(Entry::Program(0)), Choice::None));
        // Its own entries are found as well, and nothing may be.
        assert!(menu.write(b"\x7f") && menu.write(b"\x08") && menu.write(b"wolfe"));
        assert_eq!(labels(&menu), ["WolfEditor"]);
        assert!(menu.write(b"zz") && menu.shown().1 == 0);
        assert_eq!((menu.key(ENTER, true), menu.key(DOWN, true), menu.point(1)), (Choice::None, Choice::Moved, false));
        let n = menu.text(&mut out).unwrap();
        assert!(core::str::from_utf8(&out[..n]).unwrap().contains("nothing found"));
        assert_eq!((menu.key(ESCAPE, true), menu.query().len(), menu.key(ESCAPE, true)), (Choice::Moved, 0, Choice::Dismissed));
        assert!(menu.write("ş".as_bytes()));
        assert_eq!(labels(&menu), ["Şablon"]);
        // No more than it holds, and the text fits whatever it finds.
        // The kinds, by key and pointer, and more of them than show at once.
        let mut menu = menu;
        (menu.typed, menu.selected) = (0, 0);
        assert_eq!((menu.key(RIGHT, true), labels(&menu)), (Choice::Moved, vec!["calc".into(), "ls".into(), "Şablon".into()]));
        assert_eq!((menu.click(1 + SHOWN, menu.tab_at(2).0), labels(&menu)), (Choice::Moved, vec!["calendar".into()]));
        assert_eq!((menu.key(RIGHT, true), menu.tab, menu.key(LEFT, true), menu.tab), (Choice::Moved, 0, Choice::Moved, 2));
        for n in 0..20 { menu.add(&format!("own{n:02}"), From::Own); }
        menu.key(LEFT, true);
        for _ in 0..12 { menu.key(DOWN, true); }
        assert_eq!((labels(&menu).len(), labels(&menu).last().unwrap().as_str()), (SHOWN, "own09"));
        assert_eq!(menu.click(1, 5), Choice::Chosen(Entry::Program(5)));
        for words in Language::ALL {
            menu.words = words;
            assert!(menu.tab_at(2).1 <= COLS);
        }
        menu.words = Language::English;
        for n in 0..2 * PROGRAMS { menu.add(&format!("漢字の名前{n}"), From::File); }
        menu.key(ESCAPE, true);
        while menu.write("漢".as_bytes()) {}
        assert!(menu.query().len() <= QUERY && menu.text(&mut out).is_some());
        while menu.query().chars().count() > 1 { menu.write(b"\x7f"); }
        assert!(menu.shown().1 == ENTRIES.len() && menu.text(&mut out).is_some());
    }

    #[test]
    fn a_menu_about_something_has_its_own_entries() {
        let mut menu = Menu::new();
        menu.about("a very long name of a file, longer than a row.txt", &["Open", "Copy", "Rename"]);
        assert!(menu.is_about() && menu.rows() == 4 && rule(&menu) == 0);
        assert!(!menu.write(b"x"), "nothing is looked for");
        let mut out = [0u8; TEXT];
        let n = menu.text(&mut out).unwrap();
        let text = core::str::from_utf8(&out[..n]).unwrap();
        assert!(text.contains(" a very long") && text.contains("\x1b[7m > Open") && !text.contains("Start"), "{text:?}");
        assert_eq!((menu.key(LEFT, true), menu.key(DOWN, true), menu.key(ENTER, true)), (Choice::None, Choice::Moved, Choice::Chosen(Entry::Act(1))));
        assert_eq!((menu.click(3, 0), menu.click(4, 0), menu.key(ESCAPE, true)), (Choice::Chosen(Entry::Act(2)), Choice::None, Choice::Dismissed));
        menu.open();
        assert!(!menu.is_about() && menu.query().is_empty() && menu.shown().1 == SHOWN);
    }
}
