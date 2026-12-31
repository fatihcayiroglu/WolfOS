//! The desktop's launcher (ADR-0334): a small menu above the taskbar's
//! Wolf button that starts an application or powers the machine off or
//! restarts it. What is typed looks for a program by its name, among those
//! that came with WolfOS and those in /apps too (ADR-0502). It opens from the Wolf button or a tap of Left GUI. Pure:
//! no devices, no allocation; the desk draws `text` into a terminal window.

pub use wolfos_model::file_kinds::From;
use wolfos_model::icons::Icon;
use wolfos_model::paint::Painter;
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
    SignOut,
    Restart,
    PowerOff,
}

/// The menu's entries, top to bottom, with their labels.
pub const ENTRIES: [(&[u8], Entry); 8] = [
    (b"WolfTerminal", Entry::App(0)),
    (b"WolfMonitor", Entry::App(1)),
    (b"WolfSettings", Entry::App(2)),
    (b"WolfFiles", Entry::App(3)),
    (b"WolfEditor", Entry::App(4)),
    (b"Sign out", Entry::SignOut),
    (b"Restart", Entry::Restart),
    (b"Power off", Entry::PowerOff),
];

/// Rows the menu takes: a heading, then one per entry.
pub const ROWS: usize = 1 + ENTRIES.len();
/// Columns the menu takes.
pub const COLS: usize = 22;

/// Columns before a label: the mark of the chosen one, and its sign.
const INDENT: usize = 5;
/// The first of the entries that act on the machine, apart from the rest.
const MACHINE: usize = 5;

/// Draw the entries' signs over the menu's text, in the window and at the
/// zoom that was painted with; the chosen one is in inverse video, whose
/// colour comes second. Under the heading is a line in the accent's colour, and
/// another where the entries of the machine itself begin (ADR-0504).
pub fn paint_icons(painter: &mut Painter<'_, '_>, menu: &Menu, (colour, inverse): (u32, u32), (accent, line): (u32, u32)) {
    let wide = (COLS * 6) as u32;
    painter.fill(0, 9, wide, 1, accent);
    if menu.typed == 0 {
        Icon::Wolf.paint(painter, 6, 0, accent);
        // Below the letters of the row above, unless that one is lit.
        if menu.selected + 1 != MACHINE {
            painter.fill(0, (1 + MACHINE as i32) * 10 - 1, wide, 1, line);
        }
    }
    let (entries, count) = menu.shown();
    for (index, entry) in entries[..count].iter().enumerate() {
        let icon = match entry {
            Entry::App(0) => Icon::Terminal,
            Entry::App(1) => Icon::Monitor,
            Entry::App(2) => Icon::Settings,
            Entry::App(3) => Icon::Files,
            Entry::App(4) => Icon::Editor,
            Entry::App(_) | Entry::Program(_) => Icon::Program,
            Entry::SignOut => Icon::Leave,
            Entry::Restart => Icon::Restart,
            Entry::PowerOff => Icon::Power,
        };
        icon.paint(painter, 3 * 6, (1 + index as i32) * 10 + 1, if index == menu.selected { inverse } else { colour });
    }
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
const ENTER: u16 = 0x28;
pub const KEYPAD_ENTER: u16 = 0x58;
const ESCAPE: u16 = 0x29;

/// The most programs the menu knows, and the most bytes of a name.
pub const PROGRAMS: usize = 64;
const NAME: usize = 32;
/// The most bytes looked for.
const QUERY: usize = 32;
/// Room for `text`.
pub const TEXT: usize = 1024;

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
}

impl Menu {
    pub const fn new() -> Self {
        Self { words: Language::English, selected: 0, query: [0; QUERY], typed: 0, programs: [Name { text: [0; NAME], len: 0, from: From::Own }; PROGRAMS], count: 0 }
    }

    /// As it is when it opens: nothing typed, and no programs yet.
    pub fn open(&mut self) {
        (self.selected, self.typed, self.count) = (0, 0, 0);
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
            _ => ENTRIES.iter().find(|(_, own)| *own == entry).and_then(|(label, _)| core::str::from_utf8(label).ok()).unwrap_or(""),
        }
    }

    /// The label as it is written.
    fn written(&self, entry: Entry) -> &str {
        match entry {
            Entry::Program(_) => self.label(entry),
            _ => words::own(self.label(entry), self.words),
        }
    }

    /// The entries on its rows, and how many: those it opens with, or as
    /// many as fit of what has the words typed in its name.
    pub fn shown(&self) -> ([Entry; ENTRIES.len()], usize) {
        let mut rows = ENTRIES.map(|(_, entry)| entry);
        let query = self.query().trim();
        if query.is_empty() {
            return (rows, rows.len());
        }
        let mut count = 0;
        let all = ENTRIES.iter().map(|&(_, entry)| entry).chain((0..self.count).map(Entry::Program));
        for entry in all.filter(|&entry| unicode_text::contains(self.label(entry), query) || unicode_text::contains(self.written(entry), query)).take(rows.len()) {
            rows[count] = entry;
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
            Some(entry) => core::mem::replace(&mut self.selected, entry) != entry,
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
        let count = self.shown().1.max(1);
        match usage {
            UP => {
                self.selected = (self.selected + count - 1) % count;
                Choice::Moved
            }
            DOWN => {
                self.selected = (self.selected + 1) % count;
                Choice::Moved
            }
            ENTER | KEYPAD_ENTER => self.at(self.selected).map_or(Choice::None, Choice::Chosen),
            ESCAPE if self.typed > 0 => {
                (self.typed, self.selected) = (0, 0);
                Choice::Moved
            }
            ESCAPE => Choice::Dismissed,
            _ => Choice::None,
        }
    }

    /// What a key wrote, as a terminal is told it. Whether it changed what
    /// is looked for.
    pub fn write(&mut self, bytes: &[u8]) -> bool {
        let Ok(text) = core::str::from_utf8(bytes) else { return false };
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

    /// A click at row `row` of the menu (0 is the heading): the entry
    /// there is selected and chosen.
    pub fn click(&mut self, row: usize) -> Choice {
        match row.checked_sub(1).and_then(|row| Some((row, self.at(row)?))) {
            Some((row, entry)) => {
                self.selected = row;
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
        if self.typed == 0 {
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
        for (index, &entry) in rows[..count].iter().enumerate() {
            put(if index == self.selected { b"\r\n\x1b[7m >   " } else { b"\r\n     " })?;
            let label = self.written(entry);
            let (end, cells) = unicode_text::fit(label, COLS - INDENT);
            put(&label.as_bytes()[..end])?;
            for _ in cells + INDENT..COLS {
                put(b" ")?;
            }
            put(b"\x1b[m")?;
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
    fn clicks_choose_the_entry_on_their_row() {
        let mut menu = Menu::new();
        assert_eq!(menu.click(0), Choice::None, "the heading");
        assert_eq!(menu.click(4), Choice::Chosen(Entry::App(3)));
        assert_eq!(menu.click(5), Choice::Chosen(Entry::App(4)));
        assert_eq!(menu.click(6), Choice::Chosen(Entry::SignOut));
        assert_eq!(menu.click(7), Choice::Chosen(Entry::Restart));
        assert_eq!(menu.selected, 6);
        assert_eq!(menu.click(ROWS), Choice::None);
        assert_eq!(menu.selected, 6);
        assert_eq!(menu.click(1), Choice::Chosen(Entry::App(0)));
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
        assert_eq!(text.matches("\r\n").count(), ENTRIES.len());
        assert!(ENTRIES.iter().all(|(label, _)| label.len() + INDENT <= COLS));
        // Too small a buffer is refused, not cut.
        assert_eq!(menu.text(&mut out[..n - 1]), None);
        assert!(matches!(ENTRIES[MACHINE].1, Entry::SignOut) && matches!(ENTRIES[MACHINE - 1].1, Entry::App(_)));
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
        assert_eq!((menu.click(1), menu.click(3)), (Choice::Chosen(Entry::Program(0)), Choice::None));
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
        for n in 0..2 * PROGRAMS { menu.add(&format!("漢字の名前{n}"), From::File); }
        menu.key(ESCAPE, true);
        while menu.write("漢".as_bytes()) {}
        assert!(menu.query().len() <= QUERY && menu.text(&mut out).is_some());
        while menu.query().chars().count() > 1 { menu.write(b"\x7f"); }
        assert!(menu.shown().1 == ENTRIES.len() && menu.text(&mut out).is_some());
    }
}
