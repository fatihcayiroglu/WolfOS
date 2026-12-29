//! Editing a line of text of any script (ADR-0454): moving by what is seen,
//! selecting, copying, cutting and pasting by whole grapheme clusters. The
//! keys come as a terminal's bytes, as they do to WolfOS's own programs.

use crate::bidi::{self, Unit};
use crate::unicode_text::{next_cluster, nfc, previous_cluster};

/// Clusters a line with text from the right is ordered by; in a longer one
/// the arrows go by the text's own order.
const MOST: usize = 256;

/// Where an arrow key goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    To(usize),
    /// Past the line's end, or before its beginning.
    Next,
    Previous,
}

/// One cluster to the right or the left as the line is seen, from byte
/// `at` of `line`. `lead` is what stands before the line in its row.
pub fn step(lead: &str, line: &str, at: usize, right: bool) -> Step {
    if bidi::needed(line.chars())
        && let Some(step) = seen_step(lead, line, at, right)
    {
        return step;
    }
    if right && at < line.len() {
        Step::To(next_cluster(line, at))
    } else if !right && at > 0 {
        Step::To(previous_cluster(line, at))
    } else if right {
        Step::Next
    } else {
        Step::Previous
    }
}

#[inline(never)]
fn seen_step(lead: &str, line: &str, at: usize, right: bool) -> Option<Step> {
    let mut signs = ['\0'; MOST];
    let mut starts = [0u16; MOST];
    let mut count = 0;
    let mut before = 0;
    for (n, text) in [lead, line].into_iter().enumerate() {
        let mut from = 0;
        while from < text.len() {
            *signs.get_mut(count)? = text[from..].chars().next()?;
            starts[count] = from as u16;
            count += 1;
            from = next_cluster(text, from);
        }
        if n == 0 {
            before = count;
        }
    }
    // The cursor can stand on the blank after the line, too.
    *signs.get_mut(count)? = ' ';
    starts[count] = u16::try_from(line.len()).ok()?;
    count += 1;
    let here = (before..count).find(|&n| usize::from(starts[n]) == at)?;
    let (mut levels, mut units, mut order) = ([0; MOST], [Unit::NONE; MOST], [0u16; MOST]);
    let seen = bidi::arrange(&mut signs[..count], &mut levels, &mut units, &mut order);
    let place = order[..seen].iter().position(|&n| usize::from(n) == here)?;
    let next = if right { Some(place + 1) } else { place.checked_sub(1) };
    let next = next.and_then(|n| order[..seen].get(n)).map(|&n| usize::from(n)).filter(|&n| n >= before);
    // The blank after the line is on the side the line runs to.
    let from_right = levels[count - 1] & 1 == 1;
    Some(match next {
        Some(n) => Step::To(starts[n].into()),
        None if right != from_right => Step::Next,
        None => Step::Previous,
    })
}

/// From where to where the word at `at` goes, or what stands there if it is
/// none.
pub fn word_at(text: &str, at: usize) -> (usize, usize) {
    let is = |ch: char| ch.is_alphanumeric() || crate::unicode_text::is_mark(ch) || ch == '_';
    if !text[at..].starts_with(is) {
        return (at, if at < text.len() { crate::unicode_text::next_cluster(text, at) } else { at });
    }
    let start = text[..at].char_indices().rev().take_while(|&(_, ch)| is(ch)).last().map_or(at, |(n, _)| n);
    (start, word(text, at, true))
}

/// The start of the word before `at`, or the end of the one after it.
pub fn word(text: &str, at: usize, forward: bool) -> usize {
    let is = |ch: char| ch.is_alphanumeric() || crate::unicode_text::is_mark(ch) || ch == '_';
    if forward {
        let mut inside = false;
        let rest = &text[at..];
        let end = rest.char_indices().find(|&(_, ch)| {
            let ends = inside && !is(ch);
            inside |= is(ch);
            ends
        });
        end.map_or(text.len(), |(n, _)| at + n)
    } else {
        let mut start = at;
        let mut inside = false;
        for (n, ch) in text[..at].char_indices().rev() {
            if inside && !is(ch) {
                break;
            }
            inside |= is(ch);
            start = n;
        }
        start
    }
}

/// What a key did to a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Did {
    /// It is not a key for a line.
    Nothing,
    /// The cursor or the selection.
    Moved,
    Changed,
    /// The text has no room; the line is as it was.
    Full,
}

/// A line being edited, of `N` bytes at most.
#[derive(Clone, Copy, Debug)]
pub struct Line<const N: usize> {
    bytes: [u8; N],
    len: usize,
    cursor: usize,
    /// Where the selection began; it reaches to the cursor.
    anchor: Option<usize>,
}

impl<const N: usize> Line<N> {
    pub const EMPTY: Self = Self { bytes: [0; N], len: 0, cursor: 0, anchor: None };

    /// `text`, with the cursor behind it; empty if it has no room.
    pub fn of(text: &str) -> Self {
        let mut line = Self::EMPTY;
        line.insert(text);
        line
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// The selected part, from its beginning.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let anchor = self.anchor.filter(|&anchor| anchor != self.cursor)?;
        Some((anchor.min(self.cursor), anchor.max(self.cursor)))
    }

    pub fn selected(&self) -> Option<&str> {
        self.selection().map(|(from, to)| &self.as_str()[from..to])
    }

    pub fn select_all(&mut self) {
        (self.anchor, self.cursor) = (Some(0), self.len);
    }

    /// Put the cursor at `to`, a boundary between clusters, and select from
    /// where it was if `select`.
    pub fn move_to(&mut self, to: usize, select: bool) {
        self.anchor = select.then_some(self.anchor.unwrap_or(self.cursor));
        self.cursor = to;
    }

    /// Put `text` in the place of the selection. False without room for it.
    pub fn insert(&mut self, text: &str) -> bool {
        let (from, to) = self.selection().unwrap_or((self.cursor, self.cursor));
        let end = from + text.len();
        if self.len - (to - from) + text.len() > N {
            return false;
        }
        self.bytes.copy_within(to..self.len, end);
        self.bytes[from..end].copy_from_slice(text.as_bytes());
        self.len = self.len - (to - from) + text.len();
        self.anchor = None;
        // What came may join what is there: the cursor stays between
        // clusters.
        let line = self.as_str();
        self.cursor = if end < self.len && previous_cluster(line, next_cluster(line, end)) != end {
            next_cluster(line, previous_cluster(line, next_cluster(line, end)))
        } else {
            end
        };
        true
    }

    /// Take a key's bytes, as terminals send them. `lead` is what stands
    /// before the line in its row.
    pub fn key(&mut self, lead: &str, bytes: &[u8]) -> Did {
        let had = self.selection().is_some();
        let to = match bytes {
            [0x7f] | [0x08] => {
                if !had {
                    self.anchor = Some(previous_cluster(self.as_str(), self.cursor));
                }
                return self.remove();
            }
            b"\x1b[3~" => {
                if !had {
                    self.anchor = Some(next_cluster(self.as_str(), self.cursor).min(self.len));
                }
                return self.remove();
            }
            [0x1b, b'[' | b'O', rest @ ..] => {
                let (select, word, key) = match rest {
                    [b'1', b';', b'2', key] => (true, false, *key),
                    [b'1', b';', b'5', key] => (false, true, *key),
                    [b'1', b';', b'6', key] => (true, true, *key),
                    b"1~" | b"7~" => (false, false, b'H'),
                    b"4~" | b"8~" => (false, false, b'F'),
                    [key] => (false, false, *key),
                    _ => return Did::Nothing,
                };
                let line = self.as_str();
                let right = key == b'C';
                let to = match key {
                    b'H' => 0,
                    b'F' => self.len,
                    b'C' | b'D' => match step(lead, line, self.cursor, right) {
                        // An arrow alone ends a selection at its side.
                        _ if had && !select && !word => {
                            let (from, to) = self.selection().unwrap_or_default();
                            let ahead = match step(lead, line, from, true) {
                                Step::To(n) => n > from,
                                _ => true,
                            };
                            if right == ahead { to } else { from }
                        }
                        Step::To(to) if word => crate::line_edit::word(line, self.cursor, to > self.cursor),
                        Step::To(to) => to,
                        Step::Next | Step::Previous => self.cursor,
                    },
                    _ => return Did::Nothing,
                };
                (to, select)
            }
            _ => {
                let Ok(text) = core::str::from_utf8(bytes) else { return Did::Nothing };
                if text.is_empty() || text.chars().any(crate::unicode_text::acts) {
                    return Did::Nothing;
                }
                return if self.insert(text) { Did::Changed } else { Did::Full };
            }
        };
        self.move_to(to.0, to.1);
        Did::Moved
    }

    /// Remove the selection.
    pub fn remove(&mut self) -> Did {
        if self.selection().is_none() {
            self.anchor = None;
            return Did::Moved;
        }
        self.insert("");
        Did::Changed
    }

    /// The text in Normalization Form C, in `out`.
    pub fn spelled<'o>(&self, out: &'o mut [u8]) -> Option<&'o str> {
        nfc(self.as_str(), out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RIGHT: &[u8] = b"\x1b[C";
    const LEFT: &[u8] = b"\x1b[D";

    /// The clusters the cursor stands on, from one side to the other.
    fn walk(lead: &str, text: &str, from: usize, right: bool) -> (Vec<String>, Step) {
        let (mut at, mut seen) = (from, vec![]);
        loop {
            seen.push(text[at..next_cluster(text, at).max(at).min(text.len())].to_string());
            match step(lead, text, at, right) {
                Step::To(next) => at = next,
                end => return (seen, end),
            }
            assert!(seen.len() <= text.len() + 1, "{text}: {seen:?}");
        }
    }

    #[test]
    fn arrows_go_where_they_point_in_every_script() {
        // From the left end of what is seen to the right one, and back.
        assert_eq!(walk("", "aé日", 0, true), (vec!["a".into(), "é".into(), "日".into(), "".into()], Step::Next));
        // A Hebrew line runs to the left: its end is there.
        let hebrew = "שלום";
        assert_eq!(walk("", hebrew, 0, false).0.concat(), hebrew);
        assert_eq!((walk("", hebrew, 0, false).1, step("", hebrew, 0, true)), (Step::Next, Step::Previous));
        // Between Latin words it is read from the right, within a prompt too.
        for lead in ["", "wolf:~$ "] {
            let (seen, end) = walk(lead, "ab אבג cd", 0, true);
            assert_eq!((seen.concat().as_str(), end), ("ab גבא cd", Step::Next), "{lead}");
            let (back, end) = walk(lead, "ab אבג cd", "ab אבג cd".len(), false);
            assert_eq!((back.concat().as_str(), end), ("dc אבג ba", Step::Previous));
        }
        // Marks stay with their letter.
        assert_eq!(walk("$ ", "سَلام", 0, false).0, ["سَ", "ل", "ا", "م", ""]);
        assert_eq!(step("", "नमस्ते", "नम".len(), true), Step::To("नमस्ते".len()));
    }

    #[test]
    fn every_place_of_a_mixed_line_is_reached_once() {
        let words = ["abc", "אבג", "123", "سلام", " ", "(", ")", "日本", "नमस्ते", "é"];
        let mut seed = 7u32;
        for _ in 0..3000 {
            let mut text = String::new();
            for _ in 0..seed % 7 + 1 {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345) >> 1;
                text += words[seed as usize % words.len()];
            }
            let mut places = vec![text.len()];
            let mut at = 0;
            while at < text.len() {
                places.push(at);
                at = next_cluster(&text, at);
            }
            // The leftmost place, then all of them to the right.
            let (mut left, mut turns) = (0, 0);
            while let Step::To(next) = step("", &text, left, false) {
                left = next;
                turns += 1;
                assert!(turns <= places.len(), "{text}");
            }
            assert_eq!(walk("", &text, left, true).0.len(), places.len(), "{text}");
        }
    }

    #[test]
    fn a_word_is_found_from_any_letter_of_it() {
        let text = "ab  naïve_1, नमस्ते日";
        for (at, word) in [(0, "ab"), (1, "ab"), (2, " "), (3, " "), (4, "naïve_1"), (10, "naïve_1"), (12, ",")] {
            let (from, to) = word_at(text, at);
            assert_eq!(&text[from..to], word, "{at}");
        }
        let (from, to) = word_at(text, 17);
        assert_eq!(&text[from..to], "नमस्ते日");
        assert_eq!((word_at(text, text.len()), word_at("", 0)), ((text.len(), text.len()), (0, 0)));
    }

    #[test]
    fn selections_are_copied_cut_and_replaced_whole() {
        let mut line = Line::<32>::of("naïve 日本");
        for _ in 0..2 {
            assert_eq!(line.key("", b"\x1b[1;2D"), Did::Moved);
        }
        assert_eq!(line.selected(), Some("日本"));
        assert_eq!((line.key("", "語".as_bytes()), line.as_str(), line.cursor()), (Did::Changed, "naïve 語", "naïve 語".len()));
        line.select_all();
        assert_eq!(line.selected(), Some("naïve 語"));
        // An arrow alone ends the selection at its side.
        line.key("", LEFT);
        assert_eq!((line.selection(), line.cursor()), (None, 0));
        line.select_all();
        line.key("", RIGHT);
        assert_eq!((line.selection(), line.cursor()), (None, line.as_str().len()));
        assert_eq!((line.key("", &[0x7f]), line.as_str()), (Did::Changed, "naïve "));
        line.key("", b"\x1b[H");
        assert_eq!((line.key("", &[0x7f]), line.key("", b"\x1b[3~"), line.as_str()), (Did::Moved, Did::Changed, "aïve "));
        // No room: nothing changes. Controls are no text.
        assert_eq!((line.key("", &[b'x'; 30]), line.key("", b"\x07"), line.key("", b"a\nb"), line.as_str()), (Did::Full, Did::Nothing, Did::Nothing, "aïve "));
        // A mark typed behind a letter joins it, and goes with it.
        let mut line = Line::<32>::of("ex");
        line.key("", LEFT);
        line.key("", "\u{301}".as_bytes());
        assert_eq!((line.spelled(&mut [0; 32]), line.cursor()), (Some("éx"), 3));
        line.key("", &[0x7f]);
        assert_eq!(line.as_str(), "x");
    }

    #[test]
    fn words_are_jumped_and_selected() {
        let mut line = Line::<64>::of("bir iki, üç");
        line.key("", b"\x1b[1;5D");
        assert_eq!(&line.as_str()[line.cursor()..], "üç");
        line.key("", b"\x1b[1;6D");
        assert_eq!(line.selected(), Some("iki, "));
        line.key("", b"\x1b[H");
        line.key("", b"\x1b[1;5C");
        assert_eq!(&line.as_str()[..line.cursor()], "bir");
        // To the left goes on in a line from the right.
        let mut line = Line::<64>::of("שלום עולם");
        line.key("", b"\x1b[H");
        line.key("", b"\x1b[1;5D");
        assert_eq!(&line.as_str()[..line.cursor()], "שלום");
    }
}
