//! Text in lines: where each letter goes, where lines end, and which letter is
//! at a place. Text goes from left to right.

use alloc::vec::Vec;

use crate::letters::{ASCENT, DESCENT, Fonts, Glyph, Look, characters};

/// What becomes of a line that is too long.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wrap {
    /// It goes on in the next one after a space, or where it has to.
    #[default]
    Words,
    Letters,
    /// It stays one line.
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    /// Which of the text's units it is, and how many.
    pub at: usize,
    pub count: usize,
    pub glyph: Glyph,
    /// Which of the looks it has.
    pub look: usize,
    pub x: f64,
    pub wide: f64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// Its units, with what ends it.
    pub at: usize,
    pub count: usize,
    /// How many of those are only its end.
    pub end: usize,
    /// Which of the letters are in it.
    pub first: usize,
    pub last: usize,
    /// Without the spaces at its end.
    pub width: f64,
    pub ascent: f64,
    pub descent: f64,
    /// How far down its upper edge is.
    pub top: f64,
}
impl Line {
    pub fn height(&self) -> f64 {
        self.ascent + self.descent
    }
    /// Where its letters stand, from the upper edge of all.
    pub fn base(&self) -> f64 {
        self.top + self.ascent
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    pub letters: Vec<Placed>,
    pub lines: Vec<Line>,
}

const TAB: f64 = 28.;
fn ends_line(ch: char) -> bool {
    matches!(ch, '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}')
}
/// Scripts that are written without spaces may go on anywhere.
fn is_wide(ch: char) -> bool {
    matches!(ch as u32, 0x2e80..=0x9fff | 0xac00..=0xd7af | 0xf900..=0xfaff | 0xff00..=0xff60 | 0x20000..=0x3ffff)
}

/// Put a text into lines of at most `width`. Its looks are given with how many
/// units each has; the last goes on to the end.
pub fn set(fonts: &mut Fonts, units: &[u16], looks: &[(usize, Look)], width: f64, wrap: Wrap) -> Block {
    let mut block = Block::default();
    let last_look = looks.len().saturating_sub(1);
    let look_of = |n: usize| looks.get(n).map_or(Look { em: 12., ..Look::default() }, |look| look.1);
    let (mut look, mut look_ends) = (0, looks.first().map_or(0, |look| look.0));
    let text = characters(units);
    let mut line = Open { at: 0, first: 0, x: 0., may: None, top: 0. };
    let mut n = 0;
    while n < text.len() {
        let (at, count, ch) = text[n];
        while at >= look_ends && look < last_look {
            look += 1;
            look_ends += looks[look].0;
        }
        if ends_line(ch) {
            // These two are one end.
            let both = ch == '\r' && text.get(n + 1).is_some_and(|next| next.2 == '\n');
            let end = if both { 2 } else { count };
            line.close(&mut block, at + end, end, look_of(look), looks);
            n += if both { 2 } else { 1 };
            continue;
        }
        let glyph = fonts.find(ch);
        let wide = match ch {
            '\t' => (libm::floor(line.x / TAB) + 1.) * TAB - line.x,
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{feff}' | '\0'..'\t' => 0.,
            _ => fonts.advance(glyph, look_of(look)),
        };
        let is_space = matches!(ch, ' ' | '\t' | '\u{200b}' | '\u{3000}');
        let has_some = block.letters.len() > line.first;
        if wrap != Wrap::Never && !is_space && has_some && line.x + wide > width + 0.01 {
            let back = if wrap == Wrap::Words { line.may.filter(|&from| from > line.first) } else { None };
            // Letters after the last space go with it into the next line.
            let from = back.unwrap_or(block.letters.len());
            let moved = block.letters.split_off(from);
            let begin = moved.first().map_or(at, |one| one.at);
            line.close(&mut block, begin, 0, look_of(look), looks);
            for one in moved {
                block.letters.push(Placed { x: line.x, ..one });
                line.x += one.wide;
            }
        }
        if is_wide(ch) {
            line.may = Some(block.letters.len());
        }
        block.letters.push(Placed { at, count, glyph, look, x: line.x, wide });
        line.x += wide;
        if is_space || is_wide(ch) || ch == '-' || ch == '\u{ad}' {
            line.may = Some(block.letters.len());
        }
        n += 1;
    }
    line.close(&mut block, units.len(), 0, look_of(look), looks);
    // What stands at the end and is not seen does not make a line wider.
    for line in &mut block.lines {
        let seen = block.letters[line.first..line.last].iter().rev().find(|one| !matches!(units[one.at], 0x20 | 9));
        line.width = seen.map_or(0., |one| one.x + one.wide);
    }
    block
}

/// The line that is being written.
struct Open {
    at: usize,
    first: usize,
    x: f64,
    /// From which letter on it may go on in the next.
    may: Option<usize>,
    top: f64,
}
impl Open {
    fn close(&mut self, block: &mut Block, to: usize, end: usize, look: Look, looks: &[(usize, Look)]) {
        let letters = &block.letters[self.first..];
        let em = letters.iter().map(|one| looks.get(one.look).map_or(12., |look| look.1.em)).fold(0., f64::max);
        let em = if letters.is_empty() { look.em } else { em };
        let (ascent, descent) = (libm::ceil(em * ASCENT), libm::ceil(em * DESCENT));
        block.lines.push(Line { at: self.at, count: to - self.at, end, first: self.first, last: block.letters.len(), width: 0., ascent, descent, top: self.top });
        *self = Self { at: to, first: block.letters.len(), x: 0., may: None, top: self.top + ascent + descent };
    }
}

impl Block {
    pub fn width(&self) -> f64 {
        self.lines.iter().map(|line| line.width).fold(0., f64::max)
    }
    pub fn height(&self) -> f64 {
        self.lines.last().map_or(0., |line| line.top + line.height())
    }
    /// The line a place between two units is in: the later one, if a line ends there.
    pub fn line_of(&self, at: usize) -> usize {
        self.lines.partition_point(|line| line.at <= at).saturating_sub(1)
    }
    /// How far right that place is in its line.
    pub fn x_of(&self, at: usize) -> f64 {
        let Some(line) = self.lines.get(self.line_of(at)) else { return 0. };
        let letters = &self.letters[line.first..line.last];
        letters.iter().find(|one| one.at >= at).map_or_else(|| letters.last().map_or(0., |one| one.x + one.wide), |one| one.x)
    }
    /// The place between two units that is next to one in the text's own area,
    /// from its upper left corner.
    pub fn near(&self, x: f64, y: f64) -> usize {
        let n = self.lines.partition_point(|line| line.top + line.height() <= y).min(self.lines.len().saturating_sub(1));
        self.near_in(n, x)
    }
    pub fn near_in(&self, line: usize, x: f64) -> usize {
        let Some(line) = self.lines.get(line) else { return 0 };
        let letters = &self.letters[line.first..line.last];
        let found = letters.iter().find(|one| one.wide > 0. && x < one.x + one.wide / 2.);
        found.map_or(line.at + line.count - line.end - self.goes_on(line), |one| one.at)
    }
    /// A place at the very end of a line that goes on would be in the next.
    fn goes_on(&self, line: &Line) -> usize {
        let is_last = self.lines.last().is_some_and(|last| last.at == line.at);
        if line.end == 0 && !is_last { self.letters[line.first..line.last].last().map_or(0, |one| one.count) } else { 0 }
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::String;

    use super::*;
    use crate::letters::tests::fonts;

    const LOOK: Look = Look { em: 10., bold: false, slanted: false, fixed: true };
    fn lines(text: &str, width: f64, wrap: Wrap) -> (Block, Vec<String>) {
        let units: Vec<u16> = text.encode_utf16().collect();
        let block = set(&mut fonts(), &units, &[(units.len(), LOOK)], width, wrap);
        let shown = block.lines.iter().map(|line| String::from_utf16(&units[line.at..line.at + line.count]).unwrap()).collect();
        (block, shown)
    }

    #[test]
    fn lines_end_after_words() {
        // Letters are 6 wide each.
        let (block, shown) = lines("three wolves  ran away", 70., Wrap::Words);
        assert_eq!(shown, ["three ", "wolves  ran ", "away"]);
        assert_eq!(block.lines[0].width, 30.);
        assert_eq!(block.lines[1].top, block.lines[0].height());
        assert_eq!(lines("three wolves", 1e9, Wrap::Words).1, ["three wolves"]);
        assert_eq!(lines("abcdefgh", 18., Wrap::Words).1, ["abc", "def", "gh"]);
        assert_eq!(lines("ab cdefgh", 24., Wrap::Letters).1, ["ab c", "defg", "h"]);
        assert_eq!(lines("ab cd", 6., Wrap::Never).1, ["ab cd"]);
        // However narrow, each line has a letter.
        assert_eq!(lines("abc", 0., Wrap::Words).1, ["a", "b", "c"]);
        assert_eq!(lines("狼が来", 13., Wrap::Words).1.len(), 2);
    }

    #[test]
    fn lines_end_where_the_text_says() {
        assert_eq!(lines("a\nb\r\n\nc\n", 100., Wrap::Words).1, ["a\n", "b\r\n", "\n", "c\n", ""]);
        assert_eq!(lines("", 100., Wrap::Words).1, [""]);
        let (block, _) = lines("", 100., Wrap::Words);
        assert_eq!((block.width(), block.height()), (0., 13.));
    }

    #[test]
    fn places_are_found_both_ways() {
        let (block, _) = lines("one two\nthree", 24., Wrap::Words);
        assert_eq!(block.lines.len(), 4);
        for at in [0, 1, 3, 4, 6, 8, 9, 11, 12, 13] {
            let line = &block.lines[block.line_of(at)];
            assert_eq!(block.near(block.x_of(at) + 0.1, line.top + 1.), at, "{at}");
        }
        assert_eq!(block.near(-5., -5.), 0);
        assert_eq!(block.near(500., 500.), 13);
        // At the end of a line that goes on, before its last letter.
        assert_eq!(block.near(500., 1.), 3);
        assert_eq!(block.near(500., block.lines[1].top + 1.), 7);
    }

    #[test]
    fn looks_make_lines_higher() {
        let units: Vec<u16> = "small LARGE".encode_utf16().collect();
        let big = Look { em: 30., ..LOOK };
        let block = set(&mut fonts(), &units, &[(6, LOOK), (5, big)], 1e9, Wrap::Words);
        assert_eq!(block.lines[0].ascent, libm::ceil(30. * ASCENT));
        assert_eq!(block.letters[5].look, 0);
        assert_eq!(block.letters[6].look, 1);
        assert_eq!(block.lines[0].width, 6. * 6. + 5. * 18.);
    }
}
