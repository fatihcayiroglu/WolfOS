//! Changing a text: where the person is in it, what is chosen, and the way back.

use alloc::vec::Vec;
use core::ops::Range;

/// Which way, and how far.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Go {
    Back,
    On,
    WordBack,
    WordOn,
    /// The ends of the paragraph; those of a line only who has the lines knows.
    Begin,
    End,
    First,
    Last,
}

#[derive(Clone, Debug, PartialEq)]
struct Change {
    at: usize,
    old: Vec<u16>,
    new: usize,
    chosen: (usize, usize),
    /// It goes on with what was typed before.
    typed: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edit {
    text: Vec<u16>,
    /// Where choosing began, and where it is now.
    from: usize,
    to: usize,
    back: Vec<Change>,
    forth: Vec<Change>,
    /// How many changes there were that go back by themselves.
    made: usize,
}
/// How many changes can be taken back.
const MOST: usize = 500;

fn is_mark(unit: u16) -> bool {
    matches!(unit, 0xdc00..=0xdfff | 0x300..=0x36f | 0x200d | 0xfe00..=0xfe0f | 0x1ab0..=0x1aff | 0x1dc0..=0x1dff | 0x20d0..=0x20ff)
}
fn is_word(unit: u16) -> bool {
    char::from_u32(unit.into()).is_none_or(|ch| ch.is_alphanumeric() || ch == '_' || ch == '\'')
}
const LINE: u16 = 10;

impl Edit {
    pub fn text(&self) -> &[u16] {
        &self.text
    }
    /// Another text, with nothing to take back.
    pub fn set(&mut self, text: Vec<u16>) {
        let end = text.len();
        *self = Self { text, from: end, to: end, made: self.made, ..Self::default() };
    }
    pub fn chosen(&self) -> Range<usize> {
        self.from.min(self.to)..self.from.max(self.to)
    }
    pub fn place(&self) -> usize {
        self.to
    }
    pub fn choose(&mut self, from: usize, to: usize) {
        self.from = self.edge(from);
        self.to = self.edge(to);
    }
    /// Never in the middle of a character.
    fn edge(&self, at: usize) -> usize {
        let mut at = at.min(self.text.len());
        while at > 0 && at < self.text.len() && (0xdc00..=0xdfff).contains(&self.text[at]) {
            at -= 1;
        }
        at
    }
    /// The word or the space around a place.
    pub fn word(&self, at: usize) -> Range<usize> {
        let at = at.min(self.text.len());
        let near = if at == self.text.len() { at.saturating_sub(1) } else { at };
        let Some(&unit) = self.text.get(near) else { return at..at };
        let same = |other: &u16| is_word(*other) == is_word(unit) && *other != LINE;
        let from = near - self.text[..near].iter().rev().take_while(|u| same(u)).count();
        let to = near + self.text[near..].iter().take_while(|u| same(u)).count();
        from..to.max(near)
    }
    pub fn paragraph(&self, at: usize) -> Range<usize> {
        let at = at.min(self.text.len());
        let from = self.text[..at].iter().rposition(|&u| u == LINE).map_or(0, |n| n + 1);
        let to = self.text[at..].iter().position(|&u| u == LINE).map_or(self.text.len(), |n| at + n + 1);
        from..to
    }
    pub fn way(&self, from: usize, go: Go) -> usize {
        let text = &self.text;
        match go {
            Go::Back => {
                let mut at = from.saturating_sub(1);
                while at > 0 && is_mark(text[at]) {
                    at -= 1;
                }
                at
            }
            Go::On => {
                let mut at = (from + 1).min(text.len());
                while at < text.len() && is_mark(text[at]) {
                    at += 1;
                }
                at
            }
            Go::WordBack => {
                let mut at = from;
                while at > 0 && !is_word(text[at - 1]) {
                    at -= 1;
                }
                while at > 0 && is_word(text[at - 1]) {
                    at -= 1;
                }
                at
            }
            Go::WordOn => {
                let mut at = from;
                while at < text.len() && !is_word(text[at]) {
                    at += 1;
                }
                while at < text.len() && is_word(text[at]) {
                    at += 1;
                }
                at
            }
            Go::Begin => self.paragraph(from).start,
            Go::End => {
                let all = self.paragraph(from);
                if all.end > all.start && text[all.end - 1] == LINE { all.end - 1 } else { all.end }
            }
            Go::First => 0,
            Go::Last => text.len(),
        }
    }
    /// Go there; `chooses` leaves the other end of what is chosen where it is.
    pub fn go(&mut self, go: Go, chooses: bool) {
        let chosen = self.chosen();
        // What is chosen has two ends, and one step leads to one of them.
        let to = match go {
            Go::Back if !chooses && !chosen.is_empty() => chosen.start,
            Go::On if !chooses && !chosen.is_empty() => chosen.end,
            _ => self.way(self.to, go),
        };
        self.go_to(to, chooses);
    }
    pub fn go_to(&mut self, to: usize, chooses: bool) {
        self.to = self.edge(to);
        if !chooses {
            self.from = self.to;
        }
    }
    /// Put this in the place of what is chosen: what changed.
    pub fn put(&mut self, new: &[u16], typed: bool) -> (Range<usize>, usize) {
        let chosen = self.chosen();
        self.change(chosen, new, typed)
    }
    pub fn change(&mut self, range: Range<usize>, new: &[u16], typed: bool) -> (Range<usize>, usize) {
        let range = range.start.min(self.text.len())..range.end.min(self.text.len());
        let old: Vec<u16> = self.text.splice(range.clone(), new.iter().copied()).collect();
        self.forth.clear();
        // What is typed letter by letter is taken back at once.
        let goes_on = typed && old.is_empty() && !new.contains(&LINE) && self.back.last().is_some_and(|last| last.typed && last.at + last.new == range.start);
        if goes_on {
            if let Some(last) = self.back.last_mut() {
                last.new += new.len();
            }
        } else {
            if self.back.len() == MOST {
                self.back.remove(0);
            }
            self.made += 1;
            self.back.push(Change { at: range.start, old, new: new.len(), chosen: (self.from, self.to), typed });
        }
        self.from = range.start + new.len();
        self.to = self.from;
        (range, new.len())
    }
    /// Take away what is chosen, or what lies on the way.
    pub fn remove(&mut self, go: Go) -> Option<(Range<usize>, usize)> {
        let mut range = self.chosen();
        if range.is_empty() {
            let to = self.way(self.to, go);
            range = self.to.min(to)..self.to.max(to);
        }
        (!range.is_empty()).then(|| self.change(range, &[], false))
    }
    /// Grows with each change that is not only more of the last one.
    pub fn made(&self) -> usize {
        self.made
    }
    /// What is typed from now on goes back by itself.
    pub fn part(&mut self) {
        if let Some(last) = self.back.last_mut() {
            last.typed = false;
        }
    }
    pub fn may_undo(&self) -> bool {
        !self.back.is_empty()
    }
    pub fn may_redo(&self) -> bool {
        !self.forth.is_empty()
    }
    pub fn undo(&mut self) -> bool {
        self.swap(true)
    }
    pub fn redo(&mut self) -> bool {
        self.swap(false)
    }
    fn swap(&mut self, back: bool) -> bool {
        let Some(last) = (if back { self.back.pop() } else { self.forth.pop() }) else { return false };
        let now: Vec<u16> = self.text.splice(last.at..last.at + last.new, last.old.iter().copied()).collect();
        let other = Change { at: last.at, new: last.old.len(), old: now, chosen: (self.from, self.to), typed: false };
        (self.from, self.to) = if back { last.chosen } else { (last.at + last.old.len(), last.at + last.old.len()) };
        if back { self.forth.push(other) } else { self.back.push(other) }
        true
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::String;

    use super::*;

    fn of(text: &str) -> Edit {
        let mut edit = Edit::default();
        edit.set(text.encode_utf16().collect());
        edit
    }
    fn shown(edit: &Edit) -> String {
        String::from_utf16(edit.text()).unwrap()
    }
    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn typing_is_taken_back_at_once() {
        let mut edit = of("one ");
        for letter in ["t", "w", "o"] {
            edit.put(&units(letter), true);
        }
        assert_eq!((shown(&edit).as_str(), edit.place()), ("one two", 7));
        assert!(edit.undo());
        assert_eq!((shown(&edit).as_str(), edit.place()), ("one ", 4));
        assert!(!edit.undo() && edit.may_redo());
        assert!(edit.redo());
        assert_eq!((shown(&edit).as_str(), edit.place()), ("one two", 7));
        edit.undo();
        edit.put(&units("x"), true);
        assert!(!edit.redo());
    }

    #[test]
    fn the_way_goes_by_characters_words_and_lines() {
        let mut edit = of("wolf e\u{301} 🐺\nran away");
        assert_eq!(edit.way(14, Go::WordBack), 11);
        assert_eq!(edit.way(9, Go::On), 10);
        assert_eq!(edit.way(10, Go::Back), 8);
        assert_eq!(edit.way(7, Go::Back), 5);
        assert_eq!((edit.way(13, Go::Begin), edit.way(2, Go::End), edit.way(13, Go::End)), (11, 10, 19));
        assert_eq!(edit.way(0, Go::WordOn), 4);
        assert_eq!(edit.word(1), 0..4);
        assert_eq!(edit.word(19), 15..19);
        edit.choose(9, 0);
        assert_eq!(edit.chosen(), 0..8, "never within a character");
        edit.go(Go::On, false);
        assert_eq!(edit.chosen(), 8..8);
        edit.go(Go::First, true);
        assert_eq!((edit.chosen(), edit.place()), (0..8, 0));
    }

    #[test]
    fn what_is_chosen_is_replaced_and_comes_back() {
        let mut edit = of("three wolves");
        edit.choose(0, 5);
        assert_eq!(edit.put(&units("two"), false), (0..5, 3));
        assert_eq!(shown(&edit), "two wolves");
        edit.undo();
        assert_eq!((shown(&edit).as_str(), edit.chosen()), ("three wolves", 0..5));
        assert!(edit.remove(Go::On).is_some());
        assert_eq!(shown(&edit), " wolves");
        assert!(edit.remove(Go::Back).is_none());
        edit.go(Go::Last, false);
        edit.remove(Go::WordBack);
        assert_eq!(shown(&edit), " ");
        assert_eq!(of("").word(3), 0..0);
        assert_eq!(edit.change(5..9, &units("a"), false), (1..1, 1));
    }
}
