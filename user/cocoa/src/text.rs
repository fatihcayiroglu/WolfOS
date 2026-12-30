//! Texts: where their lines end, moving through them, and taking changes back.
//! They are in UTF-16, as macOS counts them.

use alloc::vec::Vec;
use core::ops::Range;

/// The letter that begins at a place, and how many units it has.
pub fn letter(text: &[u16], at: usize) -> (char, usize) {
    let two = &text[at..text.len().min(at + 2)];
    match char::decode_utf16(two.iter().copied()).next() {
        Some(Ok(ch)) => (ch, ch.len_utf16()),
        _ => (char::REPLACEMENT_CHARACTER, 1),
    }
}
/// Whether this belongs to the letter before it.
fn goes_with(ch: char) -> bool {
    matches!(ch, '\u{300}'..='\u{36f}' | '\u{200d}' | '\u{20d0}'..='\u{20ff}' | '\u{fe00}'..='\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}')
}
/// Where the next letter begins, with all that belongs to this one.
pub fn after(text: &[u16], at: usize) -> usize {
    if at >= text.len() {
        return text.len();
    }
    let mut now = at + letter(text, at).1;
    while now < text.len() {
        let (ch, count) = letter(text, now);
        let joined = now > 0 && text[now - 1] == 0x200d;
        if !goes_with(ch) && !joined {
            break;
        }
        now += count;
    }
    now
}
pub fn before(text: &[u16], at: usize) -> usize {
    let mut from = at.min(text.len());
    while from > 0 {
        from -= 1;
        if from > 0 && (0xdc00..0xe000).contains(&text[from]) && (0xd800..0xdc00).contains(&text[from - 1]) {
            from -= 1;
        }
        if !goes_with(letter(text, from).0) && (from == 0 || text[from - 1] != 0x200d) {
            break;
        }
    }
    from
}

const fn ends(unit: u16) -> bool {
    matches!(unit, 10 | 13 | 0x85 | 0x2028 | 0x2029)
}
/// From where a line ends to where the next one begins.
fn end_of(text: &[u16], at: usize) -> usize {
    if text[at] == 13 && text.get(at + 1) == Some(&10) { at + 2 } else { at + 1 }
}

/// A line: what is in it, without what ends it, and how wide that is. Spaces
/// behind its last word do not count.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub at: Range<usize>,
    /// Where the next one begins.
    pub next: usize,
    pub width: f64,
}

/// The lines of a text, none wider than `most`: they end between words, or
/// within one that is too wide alone. `advance` says how wide the letter that
/// begins at a place is. There is always one more line behind an end of one.
pub fn lines(text: &[u16], most: f64, mut advance: impl FnMut(usize) -> f64) -> Vec<Line> {
    let mut out = Vec::new();
    let (mut from, mut at) = (0, 0);
    // With and without the spaces at its end; and where it last could end.
    let (mut wide, mut width) = (0., 0.);
    let mut can: Option<(usize, usize, f64)> = None;
    let mut word_end = 0;
    loop {
        if at >= text.len() || ends(text[at]) {
            let next = if at < text.len() { end_of(text, at) } else { at };
            out.push(Line { at: from..at, next, width });
            if at >= text.len() {
                return out;
            }
            (from, at, word_end, wide, width, can) = (next, next, next, 0., 0., None);
            continue;
        }
        let next = after(text, at);
        let own = advance(at);
        if text[at] == 32 || text[at] == 9 {
            wide += own;
            at = next;
            can = Some((word_end.max(from), at, width));
            continue;
        }
        if wide + own > most && at > from {
            let (end, next, width_then) = can.take().unwrap_or((at, at, width));
            out.push(Line { at: from..end.max(from), next, width: width_then });
            (from, at, word_end, wide, width) = (next, next, next, 0., 0.);
            continue;
        }
        wide += own;
        width = wide;
        at = next;
        word_end = at;
        if text[at - 1] == u16::from(b'-') {
            can = Some((at, at, width));
        }
    }
}
/// Which line a place is in: at the end of one that goes on, the next.
pub fn line_of(lines: &[Line], at: usize) -> usize {
    lines.partition_point(|line| line.next <= at).min(lines.len().saturating_sub(1))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Go {
    Left,
    Right,
    WordLeft,
    WordRight,
    /// Of what is between two ends of lines.
    Begin,
    End,
    Top,
    Bottom,
}
/// Where one comes from a place.
pub fn go(text: &[u16], at: usize, way: Go) -> usize {
    let at = at.min(text.len());
    let word = |at: usize| letter(text, at).0.is_alphanumeric();
    match way {
        Go::Left => before(text, at),
        Go::Right => after(text, at),
        Go::Top => 0,
        Go::Bottom => text.len(),
        Go::Begin => text[..at].iter().rposition(|&unit| ends(unit)).map_or(0, |n| n + 1),
        Go::End => text[at..].iter().position(|&unit| ends(unit)).map_or(text.len(), |n| at + n),
        Go::WordLeft => {
            let mut at = at;
            while at > 0 && !word(before(text, at)) {
                at = before(text, at);
            }
            while at > 0 && word(before(text, at)) {
                at = before(text, at);
            }
            at
        }
        Go::WordRight => {
            let mut at = at;
            while at < text.len() && !word(at) {
                at = after(text, at);
            }
            while at < text.len() && word(at) {
                at = after(text, at);
            }
            at
        }
    }
}
/// The word at a place, or what is between two.
pub fn word_at(text: &[u16], at: usize) -> Range<usize> {
    if text.is_empty() {
        return 0..0;
    }
    let at = if at >= text.len() { before(text, at) } else { at };
    let is = letter(text, at).0.is_alphanumeric();
    if !is {
        return at..after(text, at);
    }
    let (mut from, mut to) = (at, after(text, at));
    while from > 0 && letter(text, before(text, from)).0.is_alphanumeric() {
        from = before(text, from);
    }
    while to < text.len() && letter(text, to).0.is_alphanumeric() {
        to = after(text, to);
    }
    from..to
}

/// From one end to the one that moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}
impl Selection {
    pub fn at(place: usize) -> Self {
        Self { anchor: place, head: place }
    }
    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
    /// Its moving end goes to a place, and takes the other with it or not.
    pub fn moved(&self, head: usize, stays: bool) -> Self {
        Self { anchor: if stays { self.anchor } else { head }, head }
    }
}

/// `old` at a place became `new`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub at: usize,
    pub old: Vec<u16>,
    pub new: Vec<u16>,
}
impl Change {
    fn back(self) -> Self {
        Self { at: self.at, old: self.new, new: self.old }
    }
}
/// What was changed, and what of it was taken back.
#[derive(Debug, Default)]
pub struct History {
    done: Vec<Change>,
    undone: Vec<Change>,
    /// Whether what is typed next goes with the last.
    typing: bool,
}
const MOST: usize = 200;
impl History {
    pub fn did(&mut self, change: Change) {
        self.undone.clear();
        let one = change.old.is_empty() && change.new.len() == 1 && !ends(change.new[0]);
        if one
            && self.typing
            && let Some(last) = self.done.last_mut()
            && last.at + last.new.len() == change.at
        {
            last.new.extend(change.new);
            return;
        }
        self.typing = one;
        if self.done.len() == MOST {
            self.done.remove(0);
        }
        self.done.push(change);
    }
    /// The next letter begins another.
    pub fn stop(&mut self) {
        self.typing = false;
    }
    /// What is to be done to the text to take the last one back.
    pub fn undo(&mut self) -> Option<Change> {
        let last = self.done.pop()?;
        self.typing = false;
        self.undone.push(last.clone());
        Some(last.back())
    }
    pub fn redo(&mut self) -> Option<Change> {
        let last = self.undone.pop()?;
        self.done.push(last.clone());
        Some(last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }
    fn split(text: &str, most: f64) -> Vec<(String, f64)> {
        let all = units(text);
        let lines = lines(&all, most, |_| 1.);
        assert_eq!(lines.last().unwrap().next, all.len());
        assert!(lines.windows(2).all(|two| two[0].next == two[1].at.start));
        lines.iter().map(|line| (String::from_utf16_lossy(&all[line.at.clone()]), line.width)).collect()
    }

    #[test]
    fn lines_end_between_words() {
        let want = |all: &[&str]| all.iter().map(|one| (String::from(*one), one.chars().count() as f64)).collect::<Vec<_>>();
        assert_eq!(split("the wolf runs far", 8.), want(&["the wolf", "runs far"]));
        assert_eq!(split("the wolf runs", 5.), want(&["the", "wolf", "runs"]));
        assert_eq!(split("abcdefgh ij", 3.), want(&["abc", "def", "gh", "ij"]));
        assert_eq!(split("a\nb\r\n\nc\n", 9.), want(&["a", "b", "", "c", ""]));
        assert_eq!(split("", 9.), want(&[""]));
        assert_eq!(split("well-known", 6.), want(&["well-", "known"]));
        assert_eq!(split("ab", 0.), want(&["a", "b"]));
        // Spaces hang behind the end.
        assert_eq!(split("ab      cd", 4.), want(&["ab", "cd"]));
        assert_eq!(split("  ab", 3.), [("".into(), 0.), ("ab".into(), 2.)]);
        let all = lines(&units("ab cd\nef"), 2., |_| 1.);
        assert_eq!([0, 2, 3, 5, 6, 8].map(|at| line_of(&all, at)), [0, 0, 1, 1, 2, 2]);
    }

    #[test]
    fn letters_and_words() {
        // A wolf, a man with a colour, an e with its accent, a family.
        let text = units("🐺👨🏽e\u{301}👨\u{200d}👩x");
        let mut stops = Vec::new();
        let mut at = 0;
        while at < text.len() {
            at = after(&text, at);
            stops.push(at);
        }
        assert_eq!(stops, [2, 6, 8, 13, 14]);
        let mut back = Vec::new();
        while at > 0 {
            back.push(at);
            at = before(&text, at);
        }
        back.reverse();
        assert_eq!(back, stops);
        let text = units("one, two\nthree");
        assert_eq!([Go::WordLeft, Go::WordRight, Go::Begin, Go::End, Go::Top, Go::Bottom].map(|way| go(&text, 6, way)), [5, 8, 0, 8, 0, 14]);
        assert_eq!([go(&text, 0, Go::WordLeft), go(&text, 0, Go::WordRight), go(&text, 9, Go::Begin), go(&text, 99, Go::Left)], [0, 3, 9, 13]);
        assert_eq!([word_at(&text, 6), word_at(&text, 3), word_at(&text, 14), word_at(&[], 0)], [5..8, 3..4, 9..14, 0..0]);
        // A half of a pair stands alone.
        assert_eq!((after(&[0xd83d], 0), before(&[0xdc3a], 1)), (1, 0));
    }

    #[test]
    fn changes_are_taken_back() {
        let mut text = Vec::new();
        let mut history = History::default();
        let put = |text: &mut Vec<u16>, change: &Change| {
            assert_eq!(text[change.at..][..change.old.len()], change.old);
            text.splice(change.at..change.at + change.old.len(), change.new.iter().copied());
        };
        for (n, ch) in units("wolf").into_iter().enumerate() {
            let change = Change { at: n, old: Vec::new(), new: [ch].to_vec() };
            put(&mut text, &change);
            history.did(change);
        }
        let change = Change { at: 0, old: units("wo"), new: units("go") };
        put(&mut text, &change);
        history.did(change);
        assert_eq!(text, units("golf"));
        put(&mut text, &history.undo().unwrap());
        assert_eq!(text, units("wolf"));
        // All that was typed goes at once.
        put(&mut text, &history.undo().unwrap());
        assert!(text.is_empty() && history.undo().is_none());
        put(&mut text, &history.redo().unwrap());
        put(&mut text, &history.redo().unwrap());
        assert!(text == units("golf") && history.redo().is_none());
        assert_eq!(Selection { anchor: 5, head: 2 }.range(), 2..5);
        assert_eq!(Selection::at(3).moved(5, true).range(), 3..5);
        assert!(Selection::at(3).moved(5, false).is_empty());
    }
}
