//! Words of a page that a person chooses, and their text (ADR-0553).
use alloc::string::String;
use core::ops::Range;

use crate::html::{Document, Id};
use crate::layout::{Layout, Letters, Piece, Show};
use crate::style::{Blanks, Display, Style};

/// A place between two letters: the piece, and how far into its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Spot {
    pub piece: usize,
    pub at: usize,
}

/// What is chosen: from the first place to the second, which may be before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chosen {
    pub from: Spot,
    pub to: Spot,
}

impl Chosen {
    pub fn is_empty(&self) -> bool {
        self.from == self.to
    }

    /// The chosen part of a piece.
    pub fn part(&self, layout: &Layout, n: usize) -> Range<usize> {
        let (first, last) = (self.from.min(self.to), self.from.max(self.to));
        if !(first.piece..=last.piece).contains(&n) {
            return 0..0;
        }
        let len = layout.pieces.get(n).map_or(0, |piece| layout.text(piece).len());
        (if n == first.piece { first.at.min(len) } else { 0 })..(if n == last.piece { last.at.min(len) } else { len })
    }
}

fn is_text(piece: &Piece) -> bool {
    matches!(piece.show, Show::Text { .. })
}

impl Layout {
    fn texts(&self) -> impl DoubleEndedIterator<Item = (usize, &Piece)> {
        self.pieces.iter().enumerate().filter(|(_, piece)| is_text(piece))
    }

    /// The place between two letters that is nearest to a point: in the line it
    /// is on, else in the one nearest above or below.
    pub fn spot(&self, letters: &mut dyn Letters, x: i32, y: i32) -> Option<Spot> {
        let off = |from: i32, size: i32, at: i32| (i64::from(from) - i64::from(at)).max(i64::from(at) - i64::from(from) - i64::from(size)).max(0);
        let (n, piece) = self.texts().min_by_key(|(_, piece)| (off(piece.y, piece.h - 1, y), off(piece.x, piece.w - 1, x)))?;
        Some(Spot { piece: n, at: self.letter(letters, piece, x) })
    }

    /// How far into a piece's text the place nearest to `x` is.
    fn letter(&self, letters: &mut dyn Letters, piece: &Piece, x: i32) -> usize {
        let (text, Show::Text { font, .. }) = (self.text(piece), piece.show) else { return 0 };
        let mut before = 0;
        for (at, c) in text.char_indices() {
            let after = letters.width(font, &text[..at + c.len_utf8()]);
            if x < piece.x + (before + after) / 2 {
                return at;
            }
            before = after;
        }
        text.len()
    }

    /// Where a place is seen: x, y and the height.
    pub fn seen(&self, letters: &mut dyn Letters, spot: Spot) -> Option<(i32, i32, i32)> {
        let piece = self.pieces.get(spot.piece)?;
        let Show::Text { font, .. } = piece.show else { return None };
        Some((piece.x + letters.width(font, self.text(piece).get(..spot.at)?), piece.y, piece.h))
    }

    /// The next place in the text, or the one before.
    pub fn beside(&self, spot: Spot, on: bool) -> Option<Spot> {
        let text = self.text(self.pieces.get(spot.piece)?);
        let (before, after) = (text.get(..spot.at)?, text.get(spot.at..)?);
        if on {
            if let Some(c) = after.chars().next() {
                return Some(Spot { at: spot.at + c.len_utf8(), ..spot });
            }
            self.texts().find(|(n, _)| *n > spot.piece).map(|(n, piece)| Spot { piece: n, at: self.text(piece).chars().next().map_or(0, char::len_utf8) })
        } else {
            if let Some(c) = before.chars().next_back() {
                return Some(Spot { at: spot.at - c.len_utf8(), ..spot });
            }
            let (n, piece) = self.texts().rev().find(|(n, _)| *n < spot.piece)?;
            let text = self.text(piece);
            Some(Spot { piece: n, at: text.char_indices().next_back().map_or(0, |(at, _)| at) })
        }
    }

    /// The word at a place, or what is between two words.
    pub fn word(&self, spot: Spot) -> Option<Chosen> {
        let text = self.text(self.pieces.get(spot.piece)?);
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let after = text.get(spot.at..)?;
        let kind = after.chars().next().or_else(|| text[..spot.at].chars().next_back()).map(is_word)?;
        let from = text[..spot.at].char_indices().rev().take_while(|(_, c)| is_word(*c) == kind).last().map_or(spot.at, |(at, _)| at);
        let to = after.find(|c| is_word(c) != kind).map_or(text.len(), |end| spot.at + end);
        Some(Chosen { from: Spot { at: from, ..spot }, to: Spot { at: to, ..spot } })
    }

    pub fn everything(&self) -> Option<Chosen> {
        let (first, _) = self.texts().next()?;
        let (last, piece) = self.texts().next_back()?;
        Some(Chosen { from: Spot { piece: first, at: 0 }, to: Spot { piece: last, at: self.text(piece).len() } })
    }

    /// The chosen words as plain text of at most `most` bytes: lines as the page's
    /// parts begin them and not where the window broke them, a tab between the
    /// cells of a table. None if there are more.
    pub fn words(&self, document: &Document, styles: &[Style], chosen: &Chosen, most: usize) -> Option<String> {
        let mut out = String::new();
        let mut last: Option<&Piece> = None;
        let (first, end) = (chosen.from.min(chosen.to).piece, chosen.from.max(chosen.to).piece);
        for (n, piece) in self.texts().skip_while(|(n, _)| *n < first).take_while(|(n, _)| *n <= end) {
            let part = &self.text(piece)[chosen.part(self, n)];
            if part.is_empty() {
                continue;
            }
            if let Some(last) = last {
                out.push_str(self.between(document, styles, last, piece));
            }
            out.push_str(part);
            if out.len() > most {
                return None;
            }
            last = Some(piece);
        }
        Some(out)
    }

    fn between(&self, document: &Document, styles: &[Style], a: &Piece, b: &Piece) -> &'static str {
        let around = |id: Id| core::iter::once(id).chain(document.around(id));
        let shown = |id: Id| styles.get(id as usize).map_or(Display::Inline, |style| style.display);
        let block = |id: Id| around(id).find(|id| !matches!(shown(*id), Display::Inline | Display::InlineBlock | Display::Contents));
        let one_line = a.y.max(b.y) < (a.y + a.h).min(b.y + b.h) - a.h.min(b.h) / 2;
        let (own, other) = (block(a.node), block(b.node));
        if own != other {
            let cell = |id: Option<Id>| id.is_some_and(|id| around(id).any(|id| shown(id) == Display::Cell));
            return if !one_line { "\n" } else if cell(own) && cell(other) { "\t" } else { " " };
        }
        let kept = styles.get(b.node as usize).is_some_and(|style| !matches!(style.blanks, Blanks::Normal | Blanks::NoWrap));
        let broken = || a.node <= b.node && (a.node..=b.node).any(|id| document.name(id) == "br");
        let blank = || match (a.show, b.show) {
            (Show::Text { to, .. }, Show::Text { from, .. }) => self.text.get(to as usize..from as usize) == Some(" "),
            _ => false,
        };
        match () {
            () if !one_line && (kept || broken()) => "\n",
            // A list's mark has room behind it, too.
            () if blank() || one_line && b.x - a.x - a.w >= a.h / 4 => " ",
            () => "",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::css::{Css, Media};
    use crate::layout::{Around, layout};
    use crate::style::{Base, Font, styles};
    use std::vec::Vec;

    struct Plain;
    impl Letters for Plain {
        fn width(&mut self, _: Font, text: &str) -> i32 {
            text.chars().count() as i32 * 8
        }
        fn height(&mut self, _: Font) -> (i32, i32) {
            (12, 4)
        }
    }
    impl Around for Plain {
        fn picture(&self, _: Id) -> Option<(i32, i32)> {
            None
        }
        fn turned(&self, _: Id) -> bool {
            false
        }
    }

    struct Shown(Document, Vec<Style>, Layout);
    fn page(html: &str, width: i32) -> Shown {
        let document = Document::parse(html);
        let mut sheet = Css::new(Media { width, height: 600, dark: false });
        sheet.add("body{margin:0}");
        let styles = styles(&document, &sheet, &Base::LIGHT);
        let layout = layout(&document, &styles, &mut Plain, &Plain, width);
        Shown(document, styles, layout)
    }
    fn all(html: &str, width: i32) -> String {
        let Shown(document, styles, layout) = page(html, width);
        layout.words(&document, &styles, &layout.everything().unwrap(), 1000).unwrap()
    }

    #[test]
    fn a_text_has_the_pages_lines_and_not_the_windows() {
        assert_eq!(all("<p>one two three four<p>five", 80), "one two three four\nfive");
        assert_eq!(all("a<b>b</b> <i>c</i><br>d<br><br>e", 800), "ab c\nd\ne");
        assert_eq!(all("abcdefghijklmnopq rs", 80), "abcdefghijklmnopq rs");
        assert_eq!(all("<pre>if x:\n    y\n</pre>z", 800), "if x:\n    y\nz");
        assert_eq!(all("<table><tr><td>a b<td>c<tr><td>d<td><b>e</b> f</table>", 800), "a b\tc\nd\te f");
        assert_eq!(all("<ul><li>ş<li>ğ</ul>", 800), "• ş\n• ğ");
        assert_eq!(all("漢字漢字漢字", 32), "漢字漢字漢字");
    }

    #[test]
    fn places_are_between_the_nearest_letters() {
        let Shown(document, styles, layout) = page("aşb cd<p>efg", 800);
        let spot = |x, y| layout.spot(&mut Plain, x, y).map(|spot| (spot.piece, spot.at));
        assert_eq!([spot(-9, -9), spot(3, 5), spot(5, 5), spot(15, 5), spot(999, 5)], [Some((0, 0)), Some((0, 0)), Some((0, 1)), Some((0, 3)), Some((0, 7))]);
        assert_eq!((spot(15, 34), spot(0, i32::MAX), spot(i32::MAX, i32::MIN)), (Some((1, 2)), Some((1, 0)), Some((0, 7))));
        let chosen = Chosen { from: layout.spot(&mut Plain, 15, 34).unwrap(), to: layout.spot(&mut Plain, 9, 5).unwrap() };
        assert_eq!((chosen.part(&layout, 0), chosen.part(&layout, 1), chosen.part(&layout, 2)), (1..7, 0..2, 0..0));
        assert_eq!(layout.words(&document, &styles, &chosen, 99).as_deref(), Some("şb cd\nef"));
        assert_eq!(layout.words(&document, &styles, &chosen, 8), None);
        assert_eq!(layout.seen(&mut Plain, chosen.from), Some((16, 32, 16)));
        assert!(page("<img>", 9).2.spot(&mut Plain, 0, 0).is_none());
    }

    #[test]
    fn it_grows_by_letters_and_a_word_is_chosen_whole() {
        let Shown(.., layout) = page("aş, b_2<p>c", 800);
        let mut spot = Spot { piece: 0, at: 0 };
        let mut seen = 0;
        while let Some(next) = layout.beside(spot, true) {
            assert!(next > spot);
            let back = layout.beside(next, false).unwrap();
            assert!(back <= next && back >= spot || back.piece < next.piece);
            (spot, seen) = (next, seen + 1);
        }
        assert_eq!((seen, spot), (8, Spot { piece: 1, at: 1 }));
        assert_eq!(layout.beside(Spot { piece: 0, at: 0 }, false), None);
        let word = |at| layout.word(Spot { piece: 0, at }).map(|word| (word.from.at, word.to.at)).unwrap();
        assert_eq!([word(0), word(1), word(3), word(5), word(8)], [(0, 3), (0, 3), (3, 5), (5, 8), (5, 8)]);
        assert!(layout.word(Spot { piece: 7, at: 0 }).is_none() && Chosen { from: spot, to: spot }.is_empty());
    }
}
