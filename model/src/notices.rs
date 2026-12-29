//! What the desktop told the person, kept to be read again (ADR-0499), and
//! which row of the panel that shows it is chosen: first the quick settings,
//! then the row that clears the list, then the notices from the newest on.

/// The most notices kept, and the most bytes of one.
pub const MOST: usize = 24;
pub const BYTES: usize = 160;

#[derive(Clone, Copy, Debug)]
pub struct Notice {
    text: [u8; BYTES],
    len: usize,
    /// Minutes since 1970 where the person is, if the machine knew.
    pub minute: Option<u64>,
    /// How often it was told one after the other.
    pub times: u16,
}

impl Notice {
    const EMPTY: Self = Self { text: [0; BYTES], len: 0, minute: None, times: 0 };

    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.text[..self.len]).unwrap_or("")
    }
}

/// What a key does to the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Did {
    Nothing,
    Moved,
    /// The list is another.
    Changed,
    /// The key is for the quick setting chosen.
    Setting(usize),
    Close,
}

const UP: u16 = 0x52;
const DOWN: u16 = 0x51;
const LEFT: u16 = 0x50;
const RIGHT: u16 = 0x4f;
const HOME: u16 = 0x4a;
const END: u16 = 0x4d;
const DELETE: u16 = 0x4c;
const ENTER: u16 = 0x28;
const SPACE: u16 = 0x2c;
const ESCAPE: u16 = 0x29;

#[derive(Clone, Copy, Debug)]
pub struct Notices {
    /// From the newest on.
    list: [Notice; MOST],
    count: usize,
    /// How many of them were not seen in the panel yet.
    unseen: usize,
    /// How many quick settings stand above.
    settings: usize,
    row: usize,
}

impl Notices {
    pub const fn new(settings: usize) -> Self {
        Self { list: [Notice::EMPTY; MOST], count: 0, unseen: 0, settings, row: 0 }
    }

    pub fn list(&self) -> &[Notice] {
        &self.list[..self.count]
    }

    pub const fn unseen(&self) -> usize {
        self.unseen
    }

    /// The panel was looked at.
    pub fn seen(&mut self) {
        self.unseen = 0;
    }

    /// The first line of `text` was told. The oldest goes when there are too
    /// many; one told again at once is counted, not listed twice.
    pub fn add(&mut self, text: &[u8], minute: Option<u64>) {
        let line = text.split(|&b| b == b'\r' || b == b'\n').next().unwrap_or(b"");
        let mut len = line.len().min(BYTES);
        // No character is cut in two, and none that acts is kept.
        while core::str::from_utf8(&line[..len]).is_err() && len > 0 {
            len -= 1;
        }
        let kept = core::str::from_utf8(&line[..len]).unwrap_or("").trim();
        if kept.is_empty() || kept.chars().any(crate::unicode_text::acts) {
            return;
        }
        if self.count > 0 && self.list[0].text() == kept {
            (self.list[0].minute, self.list[0].times) = (minute, self.list[0].times.saturating_add(1));
            self.unseen = self.unseen.max(1);
            return;
        }
        self.list.rotate_right(1);
        let mut notice = Notice { minute, times: 1, len: kept.len(), ..Notice::EMPTY };
        notice.text[..kept.len()].copy_from_slice(kept.as_bytes());
        self.list[0] = notice;
        // The one chosen stays chosen.
        if self.row > self.settings {
            self.row += 1;
        }
        self.count = (self.count + 1).min(MOST);
        self.unseen = (self.unseen + 1).min(MOST);
        self.row = self.row.min(self.last());
    }

    /// The last row: without a notice there is none to clear.
    fn last(&self) -> usize {
        if self.count == 0 { self.settings - 1 } else { self.settings + self.count }
    }

    /// Whether the quick setting `n` is chosen, or the clearing row, or a
    /// notice.
    pub fn setting(&self) -> Option<usize> {
        (self.row < self.settings).then_some(self.row)
    }

    pub fn clearing(&self) -> bool {
        self.count > 0 && self.row == self.settings
    }

    pub fn notice(&self) -> Option<usize> {
        self.row.checked_sub(self.settings + 1).filter(|&n| n < self.count)
    }

    /// The first notice shown where `room` fit, so that the chosen one does.
    pub fn first(&self, room: usize) -> usize {
        (self.notice().unwrap_or(0) + 1).saturating_sub(room)
    }

    /// The panel opens: at its first row.
    pub fn open(&mut self) {
        self.row = 0;
    }

    /// Choose row `row`. Whether there is one.
    pub fn choose(&mut self, row: usize) -> bool {
        let there = row <= self.last();
        if there {
            self.row = row;
        }
        there
    }

    pub fn key(&mut self, usage: u16) -> Did {
        let row = match usage {
            UP => self.row.saturating_sub(1),
            DOWN => (self.row + 1).min(self.last()),
            HOME => 0,
            END => self.last(),
            ESCAPE => return Did::Close,
            LEFT | RIGHT | ENTER | SPACE if self.row < self.settings => return Did::Setting(self.row),
            ENTER | SPACE | DELETE if self.clearing() => {
                (self.count, self.unseen) = (0, 0);
                self.row = self.last();
                return Did::Changed;
            }
            DELETE if let Some(n) = self.notice() => {
                self.list[n..self.count].rotate_left(1);
                self.count -= 1;
                self.unseen = self.unseen.min(self.count);
                self.row = self.row.min(self.last());
                return Did::Changed;
            }
            _ => return Did::Nothing,
        };
        self.row = row;
        Did::Moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(notices: &Notices) -> Vec<&str> {
        notices.list().iter().map(Notice::text).collect()
    }

    #[test]
    fn the_newest_comes_first_and_the_oldest_goes() {
        let mut notices = Notices::new(3);
        for n in 0..30 {
            notices.add(format!("notice {n}\r\nmore").as_bytes(), Some(n));
        }
        assert_eq!((notices.list().len(), notices.unseen()), (MOST, MOST));
        assert_eq!((texts(&notices)[0], texts(&notices)[MOST - 1]), ("notice 29", "notice 6"));
        notices.seen();
        notices.add(b"notice 29", Some(99));
        assert_eq!((notices.list()[0].times, notices.list()[0].minute, notices.unseen(), notices.list().len()), (2, Some(99), 1, MOST));
        // What says nothing or would act is not kept.
        for bad in [&b""[..], b"  ", b"\r\nx", b"a\x1b[2J", b"\xff"] {
            notices.add(bad, None);
        }
        assert_eq!(texts(&notices)[0], "notice 29");
        let long = "ü".repeat(BYTES);
        notices.add(long.as_bytes(), None);
        assert_eq!(notices.list()[0].text().len(), BYTES);
        notices.add(&long.as_bytes()[..5], None);
        assert_eq!(notices.list()[0].text(), "üü");
    }

    #[test]
    fn keys_reach_every_row_and_clear() {
        let mut notices = Notices::new(3);
        // Without a notice there are the settings only.
        assert_eq!((notices.key(END), notices.setting()), (Did::Moved, Some(2)));
        assert_eq!((notices.key(DOWN), notices.setting(), notices.key(DELETE)), (Did::Moved, Some(2), Did::Nothing));
        for text in ["a", "b", "c"] {
            notices.add(text.as_bytes(), None);
        }
        assert_eq!((notices.key(RIGHT), notices.key(DOWN), notices.clearing()), (Did::Setting(2), Did::Moved, true));
        notices.key(DOWN);
        notices.key(DOWN);
        assert_eq!((notices.notice(), notices.first(1), notices.first(5)), (Some(1), 1, 0));
        // Another that comes does not take the place of the chosen one.
        notices.add(b"d", None);
        assert_eq!((notices.notice(), texts(&notices)[2]), (Some(2), "b"));
        assert_eq!((notices.key(DELETE), texts(&notices), notices.notice()), (Did::Changed, vec!["d", "c", "a"], Some(2)));
        assert_eq!((notices.key(DELETE), notices.notice()), (Did::Changed, Some(1)));
        assert!(notices.choose(3) && notices.clearing() && !notices.choose(6));
        assert_eq!((notices.key(ENTER), notices.list().len(), notices.unseen(), notices.setting()), (Did::Changed, 0, 0, Some(2)));
        assert_eq!(notices.key(ESCAPE), Did::Close);
        notices.open();
        assert_eq!(notices.setting(), Some(0));
    }
}
