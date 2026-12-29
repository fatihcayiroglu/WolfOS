//! The desktop's launcher (ADR-0334): a small menu above the taskbar's
//! Wolf button that starts an application or powers the machine off or
//! restarts it. It opens from the Wolf button or a tap of Left GUI. Pure:
//! no devices, no allocation; the desk draws `text` into a terminal window.

use wolfos_model::icons::Icon;
use wolfos_model::paint::Painter;

/// What an entry does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    /// The application at this place in the desk's application list.
    App(usize),
    Restart,
    PowerOff,
}

/// The menu's entries, top to bottom, with their labels.
pub const ENTRIES: [(&[u8], Entry); 7] = [
    (b"WolfTerminal", Entry::App(0)),
    (b"WolfMonitor", Entry::App(1)),
    (b"WolfSettings", Entry::App(2)),
    (b"WolfFiles", Entry::App(3)),
    (b"WolfEditor", Entry::App(4)),
    (b"Restart", Entry::Restart),
    (b"Power off", Entry::PowerOff),
];

/// Rows the menu takes: a heading, then one per entry.
pub const ROWS: usize = 1 + ENTRIES.len();
/// Columns the menu takes.
pub const COLS: usize = 22;

/// Columns before a label: the mark of the chosen one, and its sign.
const INDENT: usize = 5;

/// Draw the entries' signs over the menu's text, in the window and at the
/// zoom that was painted with; `chosen` is the entry in inverse video, whose
/// colour comes second.
pub fn paint_icons(painter: &mut Painter<'_, '_>, chosen: usize, (colour, inverse): (u32, u32)) {
    for (index, (_, entry)) in ENTRIES.iter().enumerate() {
        let icon = match entry {
            Entry::App(0) => Icon::Terminal,
            Entry::App(1) => Icon::Monitor,
            Entry::App(2) => Icon::Settings,
            Entry::App(3) => Icon::Files,
            Entry::App(4) => Icon::Editor,
            Entry::App(_) => Icon::Program,
            Entry::Restart => Icon::Restart,
            Entry::PowerOff => Icon::Power,
        };
        icon.paint(painter, 3 * 6, (1 + index as i32) * 10 + 1, if index == chosen { inverse } else { colour });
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
const KEYPAD_ENTER: u16 = 0x58;
const ESCAPE: u16 = 0x29;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Menu {
    selected: usize,
}

impl Menu {
    pub const fn new() -> Self {
        Self { selected: 0 }
    }

    /// The chosen entry's place.
    pub const fn chosen(&self) -> usize {
        self.selected
    }

    /// The pointer is on row `row`: the entry there is the chosen one.
    /// Whether it was not before.
    pub fn point(&mut self, row: usize) -> bool {
        match row.checked_sub(1).filter(|&entry| entry < ENTRIES.len()) {
            Some(entry) => core::mem::replace(&mut self.selected, entry) != entry,
            None => false,
        }
    }

    /// One press or release of a HID usage. Up and Down move the selection
    /// and wrap; Enter chooses; Escape dismisses. Releases do nothing.
    pub fn key(&mut self, usage: u16, down: bool) -> Choice {
        if !down {
            return Choice::None;
        }
        match usage {
            UP => {
                self.selected = (self.selected + ENTRIES.len() - 1) % ENTRIES.len();
                Choice::Moved
            }
            DOWN => {
                self.selected = (self.selected + 1) % ENTRIES.len();
                Choice::Moved
            }
            ENTER | KEYPAD_ENTER => Choice::Chosen(ENTRIES[self.selected].1),
            ESCAPE => Choice::Dismissed,
            _ => Choice::None,
        }
    }

    /// A click at row `row` of the menu (0 is the heading): the entry
    /// there is selected and chosen.
    pub fn click(&mut self, row: usize) -> Choice {
        match row.checked_sub(1).filter(|&entry| entry < ENTRIES.len()) {
            Some(entry) => {
                self.selected = entry;
                Choice::Chosen(ENTRIES[entry].1)
            }
            None => Choice::None,
        }
    }

    /// The whole menu as terminal output: clear, a heading, then each
    /// entry on its own row, the selected one in inverse video. Returns
    /// the bytes written, or `None` if `out` is too small.
    pub fn text(&self, out: &mut [u8]) -> Option<usize> {
        let mut n = 0;
        let mut put = |bytes: &[u8]| -> Option<()> {
            out.get_mut(n..n + bytes.len())?.copy_from_slice(bytes);
            n += bytes.len();
            Some(())
        };
        put(b"\x1b[?25l\x1b[H\x1b[2J\x1b[1m Wolf\x1b[m")?;
        for (index, (label, _)) in ENTRIES.iter().enumerate() {
            put(b"\r\n")?;
            if index == self.selected {
                put(b"\x1b[7m >   ")?;
            } else {
                put(b"     ")?;
            }
            put(label)?;
            for _ in label.len() + INDENT..COLS {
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
        assert_eq!(menu.chosen(), ENTRIES.len() - 1);
        assert_eq!(menu.key(ENTER, true), Choice::Chosen(Entry::PowerOff));
        assert_eq!(menu.key(DOWN, true), Choice::Moved);
        assert_eq!(menu.chosen(), 0);
        menu.key(DOWN, true);
        menu.key(DOWN, true);
        assert_eq!(menu.key(KEYPAD_ENTER, true), Choice::Chosen(Entry::App(2)));
        assert_eq!(menu.key(ESCAPE, true), Choice::Dismissed);
        assert_eq!(menu.key(0x04, true), Choice::None);
        assert_eq!(menu.chosen(), 2);
    }

    #[test]
    fn clicks_choose_the_entry_on_their_row() {
        let mut menu = Menu::new();
        assert_eq!(menu.click(0), Choice::None, "the heading");
        assert_eq!(menu.click(4), Choice::Chosen(Entry::App(3)));
        assert_eq!(menu.click(5), Choice::Chosen(Entry::App(4)));
        assert_eq!(menu.click(6), Choice::Chosen(Entry::Restart));
        assert_eq!(menu.chosen(), 5);
        assert_eq!(menu.click(ROWS), Choice::None);
        assert_eq!(menu.chosen(), 5);
        assert_eq!(menu.click(1), Choice::Chosen(Entry::App(0)));
        // The pointer alone only marks an entry.
        assert!(menu.point(3) && !menu.point(3) && !menu.point(0) && !menu.point(ROWS));
        assert_eq!(menu.chosen(), 2);
    }

    #[test]
    fn the_text_marks_the_selection_and_fits() {
        let mut menu = Menu::new();
        menu.key(DOWN, true);
        let mut out = [0u8; 256];
        let n = menu.text(&mut out).unwrap();
        let text = core::str::from_utf8(&out[..n]).unwrap();
        assert!(text.starts_with("\x1b[?25l\x1b[H\x1b[2J"));
        assert!(text.contains("\x1b[7m >   WolfMonitor"));
        assert!(text.contains("     WolfTerminal"));
        assert_eq!(text.matches("\r\n").count(), ENTRIES.len());
        assert!(ENTRIES.iter().all(|(label, _)| label.len() + INDENT <= COLS));
        // Too small a buffer is refused, not cut.
        assert_eq!(menu.text(&mut out[..n - 1]), None);
        // Every entry is reachable and distinct.
        let entries: Vec<Entry> = ENTRIES.iter().map(|e| e.1).collect();
        for (i, a) in entries.iter().enumerate() {
            assert!(!entries[i + 1..].contains(a));
        }
    }
}
