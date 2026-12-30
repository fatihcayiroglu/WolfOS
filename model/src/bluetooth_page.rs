//! WolfMonitor's page of Bluetooth devices (ADR-0554): who is known and who
//! was found, which of them is chosen, and what a key asks for.
//!
//! Pure logic. The page remembers a device by its address and not by its row:
//! the list can change between what was seen and the key, and nobody shall pair
//! or forget another device than the one they saw.

use crate::bluetooth::{Address, FOUND_MAX, Name};
use crate::bluetooth_devices::{Devices, KNOWN};
use crate::desk_words;
use crate::speech::Language;
use crate::unicode_text;

/// The rows of the window: a head of three, the list, and three at its end.
pub const ROWS: usize = 17;
const HEAD: usize = 3;
const LIST: usize = ROWS - HEAD - 3;
/// The cells of a device's name.
const NAME: usize = 20;
const MOST: usize = KNOWN + FOUND_MAX;

const ENTER: u16 = 0x28;
const ESCAPE: u16 = 0x29;
const DELETE: u16 = 0x4c;
const DOWN: u16 = 0x51;
const UP: u16 = 0x52;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Use {
    #[default]
    Found,
    Away,
    InUse,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Row {
    /// As the adapter counts them, from 1: those known and those found apart.
    pub number: usize,
    pub address: Address,
    pub name: Name,
    pub now: Use,
}

/// How Bluetooth is, as the page shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Now {
    pub ready: bool,
    pub looking: bool,
    /// Those that are paired are kept over a restart.
    pub kept: bool,
    /// To be typed on a device that is being paired.
    pub passkey: Option<(u32, Name)>,
    rows: [Row; MOST],
    count: usize,
}

impl Now {
    /// `devices` as they are; the caller knows the rest.
    pub fn of(devices: &Devices) -> Self {
        let mut now = Self { ready: devices.is_ready(), looking: devices.is_looking(), ..Self::default() };
        for (at, known, used) in devices.known() {
            now.add(Row { number: at + 1, address: known.address, name: known.name, now: if used { Use::InUse } else { Use::Away } });
        }
        for (at, found) in devices.found().iter().enumerate().filter(|(_, found)| found.input && found.connectable) {
            // Who is paired since stays in the list of the look around.
            if !now.rows().iter().any(|row| row.address == found.address) {
                now.add(Row { number: at + 1, address: found.address, name: found.name, now: Use::Found });
            }
        }
        now
    }

    /// One more, unless there is no room.
    pub fn add(&mut self, row: Row) {
        if let Some(room) = self.rows.get_mut(self.count) {
            *room = row;
            self.count += 1;
        }
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows[..self.count]
    }

    /// How many are in use, and how many are known.
    pub fn counts(&self) -> (u8, u8) {
        let count = |is: fn(&Row) -> bool| self.rows().iter().filter(|row| is(row)).count() as u8;
        (count(|row| row.now == Use::InUse), count(|row| row.now != Use::Found))
    }
}

/// What a key asks the adapter for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Find,
    Pair(usize),
    Forget(usize),
}

#[derive(Clone, Copy, Debug)]
pub struct Page {
    /// None: the row that looks for devices.
    chosen: Option<Address>,
    /// Asked once already whether this one is to be forgotten.
    sure: bool,
    said: &'static str,
}

impl Page {
    pub const fn new() -> Self {
        Self { chosen: None, sure: false, said: "" }
    }

    /// The row that is chosen, from 1, or 0 for the one that looks.
    fn at(&self, now: &Now) -> usize {
        self.chosen.and_then(|chosen| now.rows().iter().position(|row| row.address == chosen)).map_or(0, |at| at + 1)
    }

    fn choose(&mut self, at: usize, now: &Now) {
        let chosen = at.min(now.count).checked_sub(1).map(|at| now.rows[at].address);
        if chosen != self.chosen {
            (self.chosen, self.sure, self.said) = (chosen, false, "");
        }
    }

    fn first(&self, now: &Now) -> usize {
        (self.at(now) + 1).saturating_sub(LIST)
    }

    /// A key; what it asks for. A device is forgotten at the second time.
    pub fn key(&mut self, usage: u16, now: &Now) -> Option<Ask> {
        let at = self.at(now);
        let row = at.checked_sub(1).map(|at| now.rows[at]);
        let known = row.filter(|row| row.now != Use::Found);
        match usage {
            UP => self.choose(at.saturating_sub(1), now),
            DOWN => self.choose(at + 1, now),
            ESCAPE => self.sure = false,
            // One that was chosen is gone: the next key is for what is seen.
            ENTER | DELETE if row.is_none() && self.chosen.is_some() => self.choose(0, now),
            ENTER | DELETE if let Some(row) = known => {
                self.said = "";
                self.sure = !self.sure;
                if !self.sure {
                    return Some(Ask::Forget(row.number));
                }
            }
            ENTER => {
                self.said = "";
                return Some(row.map_or(Ask::Find, |row| Ask::Pair(row.number)));
            }
            _ => {}
        }
        None
    }

    /// A press on the window's row `line`: chooses what is there, or is Enter on
    /// what is chosen.
    pub fn press(&mut self, line: usize, now: &Now) -> Option<Ask> {
        let at = self.first(now) + line.checked_sub(HEAD).filter(|&line| line < LIST)?;
        if at > now.count {
            return None;
        }
        if at == self.at(now) {
            return self.key(ENTER, now);
        }
        self.choose(at, now);
        None
    }

    /// Why what was asked for is not done.
    pub fn refused(&mut self, why: &'static str) {
        self.said = why;
    }

    /// The page, as terminal output of 34 columns.
    pub fn text(&self, now: Option<&Now>, language: Language, out: &mut dyn FnMut(&[u8])) {
        let mut say = |text: &str| desk_words::say(text.as_bytes(), language, out);
        say("\x1b[?25l\x1b[H\x1b[2J Bluetooth");
        let Some(now) = now else { return say("\r\n\r\n There is no Bluetooth adapter.") };
        say("\r\n ");
        match now.passkey {
            _ if !now.ready => say("The adapter is not ready."),
            Some((passkey, _)) => {
                say("Type ");
                let mut left = passkey % 1_000_000;
                let mut digits = [0; 6];
                for digit in digits.iter_mut().rev() {
                    *digit = b'0' + (left % 10) as u8;
                    left /= 10;
                }
                say(core::str::from_utf8(&digits).unwrap_or(""));
                say(" and Enter on");
            }
            None if now.looking => say("Have the device pair now."),
            None => {}
        }
        say("\r\n ");
        if let (true, Some((_, name))) = (now.ready, now.passkey) {
            say(name.shown());
        }
        let (at, first) = (self.at(now), self.first(now));
        for n in first..first + LIST {
            say("\r\n");
            if n > now.count {
                continue;
            }
            if n == at {
                say("\x1b[7m");
            }
            say(" ");
            match n.checked_sub(1).map(|n| &now.rows[n]) {
                None if now.looking => say("Looking for devices"),
                None => say("Look for keyboards and mice"),
                Some(row) => {
                    let (name, cells) = fit(row.name.shown());
                    say(name);
                    (cells..NAME + 1).for_each(|_| say(" "));
                    say(match row.now {
                        Use::InUse => "in use",
                        Use::Away => "not here",
                        Use::Found => "found",
                    });
                }
            }
            say("\x1b[m");
        }
        say("\r\n ");
        if !now.kept && now.counts().1 > 0 {
            say("Paired only until the restart");
        }
        say("\r\n ");
        say(self.said);
        say("\r\n ");
        say(match at.checked_sub(1).map(|at| now.rows[at].now) {
            None if now.looking => "",
            None => "Enter: look",
            Some(Use::Found) => "Enter: pair",
            Some(_) if self.sure => "Enter once more forgets it",
            Some(_) => "Enter: forget",
        });
    }
}

impl Default for Page {
    fn default() -> Self {
        Self::new()
    }
}

/// As much of a name as has room, and its cells.
fn fit(name: &str) -> (&str, usize) {
    let mut cells = 0;
    for (at, ch) in name.char_indices() {
        let wide = unicode_text::width(ch);
        if cells + wide > NAME {
            return (&name[..at], cells);
        }
        cells += wide;
    }
    (name, cells)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::{string::String, vec::Vec};

    fn row(number: usize, address: u8, name: &str, now: Use) -> Row {
        Row { number, address: Address { bytes: [address; 6], random: false }, name: Name::new(name.as_bytes()), now }
    }

    fn now(rows: &[Row]) -> Now {
        let mut now = Now { ready: true, ..Now::default() };
        rows.iter().for_each(|&row| now.add(row));
        now
    }

    fn lines(page: &Page, now: Option<&Now>, language: Language) -> Vec<String> {
        let mut text = Vec::new();
        page.text(now, language, &mut |part| text.extend_from_slice(part));
        let text = String::from_utf8(text).unwrap().replace("\x1b[?25l\x1b[H\x1b[2J", "").replace("\x1b[7m", ">").replace("\x1b[m", "");
        text.split("\r\n").map(|line| String::from(line.trim_end())).collect()
    }

    #[test]
    fn devices_are_looked_for_paired_and_forgotten_by_keys() {
        let mut page = Page::new();
        let list = now(&[row(1, 1, "Mouse", Use::InUse), row(3, 2, "Keys", Use::Away), row(2, 9, "New", Use::Found)]);
        assert_eq!(page.key(ENTER, &list), Some(Ask::Find));
        assert_eq!((page.key(DELETE, &list), page.key(UP, &list), page.key(DOWN, &list)), (None, None, None));
        assert_eq!((page.key(ENTER, &list), page.key(DOWN, &list), page.key(DELETE, &list)), (None, None, None), "asked, and gone on to the next");
        assert_eq!(lines(&page, Some(&list), Language::English)[ROWS - 1], " Enter once more forgets it");
        assert_eq!((page.key(ESCAPE, &list), page.key(DELETE, &list), page.key(ENTER, &list)), (None, None, Some(Ask::Forget(3))));
        assert_eq!((page.key(DOWN, &list), page.key(DOWN, &list), page.key(DELETE, &list)), (None, None, None), "Delete is for those that are known");
        assert_eq!(page.key(ENTER, &list), Some(Ask::Pair(2)));
    }

    #[test]
    fn a_key_is_for_the_device_that_was_seen() {
        let mut page = Page::new();
        let before = now(&[row(1, 7, "Mine", Use::Found), row(2, 8, "Other", Use::Found)]);
        page.key(DOWN, &before);
        // It has another place now.
        let after = now(&[row(1, 8, "Other", Use::Found), row(2, 7, "Mine", Use::Found)]);
        assert_eq!(page.key(ENTER, &after), Some(Ask::Pair(2)));
        // It is paired: Enter asks, and does not forget at once.
        let paired = now(&[row(1, 7, "Mine", Use::InUse), row(1, 8, "Other", Use::Found)]);
        assert_eq!(page.key(ENTER, &paired), None);
        // It is gone: nothing is done to another.
        let gone = now(&[row(1, 8, "Other", Use::Away)]);
        assert_eq!((page.key(ENTER, &gone), page.at(&gone), page.sure), (None, 0, false));
        assert_eq!(page.key(ENTER, &gone), Some(Ask::Find));
    }

    #[test]
    fn the_mouse_chooses_and_then_asks() {
        let mut page = Page::new();
        let all: Vec<Row> = (0..MOST as u8).map(|n| row(usize::from(n) + 1, n, "x", Use::Found)).collect();
        let mut list = now(&all);
        list.add(all[0]);
        assert_eq!(list.rows().len(), MOST, "one too many is left out");
        assert_eq!((page.press(HEAD + 2, &list), page.at(&list)), (None, 2));
        assert_eq!(page.press(HEAD + 2, &list), Some(Ask::Pair(2)));
        for line in [0, HEAD - 1, HEAD + LIST, usize::MAX] {
            assert_eq!((page.press(line, &list), page.at(&list)), (None, 2));
        }
        // The list goes along, and a press is where it is then.
        (0..99).for_each(|_| assert_eq!(page.key(DOWN, &list), None));
        assert_eq!((page.at(&list), page.first(&list)), (MOST, MOST + 1 - LIST));
        assert_eq!((page.press(HEAD, &list), page.at(&list)), (None, MOST + 1 - LIST));
        assert_eq!((page.press(HEAD + 5, &now(&all[..2])), page.at(&list)), (None, MOST + 1 - LIST), "nothing is there");
    }

    #[test]
    fn the_page_says_how_it_is() {
        let mut page = Page::new();
        assert_eq!(lines(&page, None, Language::English), [" Bluetooth", "", " There is no Bluetooth adapter."]);
        let mut list = now(&[row(1, 1, "キーボードとマウスの長い名前", Use::InUse), row(2, 2, "", Use::Found)]);
        page.key(DOWN, &list);
        page.refused("another device is being paired");
        let shown = lines(&page, Some(&list), Language::English);
        assert_eq!(shown.len(), ROWS);
        assert_eq!(shown[HEAD..HEAD + 4], [" Look for keyboards and mice", "> キーボードとマウスの in use", " a device without a n found", ""]);
        assert_eq!(shown[ROWS - 3..], [" Paired only until the restart", " another device is being paired", " Enter: forget"]);
        assert_eq!(list.counts(), (1, 1));
        (list.passkey, list.kept, list.looking) = (Some((1234, Name::new(b"Keys"))), true, true);
        let shown = lines(&page, Some(&list), Language::English);
        assert_eq!(shown[1..4], [" Type 001234 and Enter on", " Keys", " Looking for devices"]);
        assert_eq!(shown[ROWS - 3], "");
        // Nothing is wider than the window, in any language.
        for (looking, passkey) in [(true, None), (false, None), (false, list.passkey)] {
            (list.looking, list.passkey, list.kept) = (looking, passkey, false);
            for language in Language::ALL {
                for line in lines(&page, Some(&list), language) {
                    assert!(unicode_text::text_width(line.trim_start_matches('>')) <= 34, "{line}");
                }
            }
        }
        list.ready = false;
        assert_eq!(lines(&page, Some(&list), Language::English)[1..3], [" The adapter is not ready.", ""]);
    }
}
