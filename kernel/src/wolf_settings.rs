//! WolfSettings (ADR-0332): the desktop's settings application. A short
//! list of settings, chosen with Up and Down and changed with Left, Right,
//! Enter or Space; the desktop applies each change at once and keeps the
//! values in a file, `FILE`, on its WolfFS volume. Pure: it keeps the
//! selection and turns keys into changes, the screen into text, and the
//! values into the file's text and back.

/// HID usages the settings read.
const RIGHT: u16 = 0x4f;
const LEFT: u16 = 0x50;
const DOWN: u16 = 0x51;
const UP: u16 = 0x52;
const ENTER: u16 = 0x28;
const SPACE: u16 = 0x2c;

/// Pointer speeds the desktop offers: motion is multiplied by this.
pub const SPEEDS: [u8; 3] = [1, 2, 3];

/// The settings, top to bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Layout,
    Speed,
}

const ROWS: [Row; 2] = [Row::Layout, Row::Speed];

/// What a key asks the desktop to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Nothing: an unknown key or a release.
    None,
    /// The selection moved; only the screen changes.
    Selection,
    /// Switch to the other keyboard layout.
    Layout,
    /// Use this pointer speed.
    Speed(u8),
}

/// The file the desktop keeps its settings in, at the volume's root.
pub const FILE: &str = "settings.conf";
/// The most bytes that file holds when written here.
pub const FILE_BYTES: usize = 64;

/// Settings read back from `FILE`: each one only if its line was there
/// and its value one the desktop offers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stored {
    /// The US layout (`layout=us`) or Turkish Q (`layout=tr-q`).
    pub us: Option<bool>,
    pub speed: Option<u8>,
}

/// The file's text for these values: `layout=` and `speed=` lines.
pub fn store(us: bool, speed: u8, out: &mut [u8; FILE_BYTES]) -> usize {
    let mut n = 0;
    for part in [
        &b"layout="[..],
        if us { b"us" } else { b"tr-q" },
        b"\nspeed=",
        &[b'0' + speed % 10],
        b"\n",
    ] {
        out[n..n + part.len()].copy_from_slice(part);
        n += part.len();
    }
    n
}

/// Read the file's text: unknown lines, unknown values and anything that
/// is not `name=value` are skipped, so a damaged file changes nothing.
pub fn load(text: &[u8]) -> Stored {
    let mut stored = Stored::default();
    for line in text.split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let Some(at) = line.iter().position(|&b| b == b'=') else { continue };
        let (name, value) = (line[..at].trim_ascii(), line[at + 1..].trim_ascii());
        match (name, value) {
            (b"layout", b"us") => stored.us = Some(true),
            (b"layout", b"tr-q") => stored.us = Some(false),
            (b"speed", [digit]) if SPEEDS.contains(&digit.wrapping_sub(b'0')) => {
                stored.speed = Some(digit - b'0');
            }
            _ => {}
        }
    }
    stored
}

/// The window's last row: where the values are kept, or that they could
/// not be written.
pub const fn stored_note(written: Option<bool>) -> &'static [u8] {
    match written {
        None => b" Kept in WolfFS: settings.conf",
        Some(true) => b" Saved to WolfFS: settings.conf",
        Some(false) => b" Not saved: WolfFS refused it",
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Settings {
    row: usize,
}

impl Settings {
    pub const fn new() -> Self {
        Self { row: 0 }
    }

    pub const fn selected(&self) -> Row {
        ROWS[self.row]
    }

    /// A key press, given the speed in use. Releases change nothing.
    pub fn key(&mut self, usage: u16, down: bool, speed: u8) -> Change {
        if !down {
            return Change::None;
        }
        let step: isize = match usage {
            UP => {
                self.row = self.row.saturating_sub(1);
                return Change::Selection;
            }
            DOWN => {
                self.row = (self.row + 1).min(ROWS.len() - 1);
                return Change::Selection;
            }
            LEFT => -1,
            RIGHT | ENTER | SPACE => 1,
            _ => return Change::None,
        };
        match self.selected() {
            Row::Layout => Change::Layout,
            Row::Speed => {
                let at = SPEEDS.iter().position(|&s| s == speed).unwrap_or(0) as isize;
                let next = (at + step).rem_euclid(SPEEDS.len() as isize) as usize;
                Change::Speed(SPEEDS[next])
            }
        }
    }

    /// The window's text for the current values, as terminal output.
    pub fn text(&self, layout: &[u8], speed: u8, out: &mut impl FnMut(&[u8])) {
        out(b"\x1b[H\x1b[2J \x1b[1mWolfSettings\x1b[m\r\n\r\n");
        for (index, row) in ROWS.iter().enumerate() {
            out(if index == self.row { b" \x1b[7m> " } else { b"   " });
            match row {
                Row::Layout => {
                    out(b"Keyboard layout  ");
                    out(layout);
                }
                Row::Speed => {
                    out(b"Pointer speed    ");
                    out(&[b'0' + speed, b'x']);
                }
            }
            out(if index == self.row { b" \x1b[m\r\n" } else { b"\r\n" });
        }
        out(b"\r\n Up/Down choose, Left/Right change");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &Settings, layout: &[u8], speed: u8) -> String {
        let mut bytes = Vec::new();
        s.text(layout, speed, &mut |b: &[u8]| bytes.extend_from_slice(b));
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn up_and_down_choose_a_row_and_stop_at_the_ends() {
        let mut s = Settings::new();
        assert_eq!(s.selected(), Row::Layout);
        assert_eq!(s.key(UP, true, 1), Change::Selection);
        assert_eq!(s.selected(), Row::Layout);
        assert_eq!(s.key(DOWN, true, 1), Change::Selection);
        assert_eq!(s.selected(), Row::Speed);
        assert_eq!(s.key(DOWN, true, 1), Change::Selection);
        assert_eq!(s.selected(), Row::Speed);
        // Releases and other keys do nothing.
        assert_eq!(s.key(UP, false, 1), Change::None);
        assert_eq!(s.key(0x04, true, 1), Change::None);
        assert_eq!(s.selected(), Row::Speed);
    }

    #[test]
    fn changes_follow_the_selected_row() {
        let mut s = Settings::new();
        for key in [LEFT, RIGHT, ENTER, SPACE] {
            assert_eq!(s.key(key, true, 1), Change::Layout);
        }
        s.key(DOWN, true, 1);
        assert_eq!(s.key(RIGHT, true, 1), Change::Speed(2));
        assert_eq!(s.key(RIGHT, true, 2), Change::Speed(3));
        assert_eq!(s.key(RIGHT, true, 3), Change::Speed(1));
        assert_eq!(s.key(LEFT, true, 1), Change::Speed(3));
        assert_eq!(s.key(ENTER, true, 3), Change::Speed(1));
        // An unknown speed starts from the first.
        assert_eq!(s.key(RIGHT, true, 9), Change::Speed(2));
    }

    #[test]
    fn the_text_marks_the_selection_and_shows_the_values() {
        let mut s = Settings::new();
        let t = text(&s, b"Turkish Q", 2);
        assert!(t.contains("WolfSettings"));
        assert!(t.contains("\x1b[7m> Keyboard layout  Turkish Q \x1b[m"), "{t:?}");
        assert!(t.contains("   Pointer speed    2x\r\n"), "{t:?}");
        s.key(DOWN, true, 2);
        let t = text(&s, b"US", 2);
        assert!(t.contains("   Keyboard layout  US\r\n"));
        assert!(t.contains("\x1b[7m> Pointer speed    2x \x1b[m"));
        // It starts by clearing the window, so a redraw replaces it.
        assert!(t.starts_with("\x1b[H\x1b[2J"));
    }

    #[test]
    fn values_go_to_the_file_and_come_back() {
        let mut out = [0u8; FILE_BYTES];
        for us in [false, true] {
            for speed in SPEEDS {
                let n = store(us, speed, &mut out);
                assert_eq!(load(&out[..n]), Stored { us: Some(us), speed: Some(speed) });
            }
        }
        let n = store(true, 2, &mut out);
        assert_eq!(&out[..n], b"layout=us\nspeed=2\n");
        // Written by hand: spaces, CRLF and other lines are fine.
        assert_eq!(load(b"# mine\r\n layout = tr-q \r\nspeed=3\r\n"), Stored { us: Some(false), speed: Some(3) });
    }

    #[test]
    fn a_damaged_file_changes_nothing_it_cannot_read() {
        assert_eq!(load(b""), Stored::default());
        assert_eq!(load(b"layout=dvorak\nspeed=9\nspeed=22\nspeed\n=us\n\xff\xfe"), Stored::default());
        assert_eq!(load(b"speed=2"), Stored { us: None, speed: Some(2) });
        assert_ne!(stored_note(Some(true)), stored_note(Some(false)));
        assert!(stored_note(None).ends_with(FILE.as_bytes()));
    }
}
