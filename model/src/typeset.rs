//! Lines of text in cells (ADR-0449): which font a character comes from, the
//! order a line is seen in, and words shaped and fitted to their cells.
//!
//! Text keeps the grid of WolfTerminal: a grapheme cluster takes one cell or
//! two. Letters that join or stand on one line, as Arabic and Devanagari
//! ones do, are shaped a word at a time and the word is fitted to its cells;
//! others are centred in theirs. Characters with a WolfOS design of their
//! own keep it; the caller draws those.

use crate::bidi::{self, Unit};
use crate::fit::{self, Fit};
use crate::font::{Font, Scale, cells};
use crate::ot_layout::{MOST, Run};
use crate::paint::{Painter, SAMPLES, glyph_key};
use crate::shape::shape;
use crate::unicode_text::{SCRIPTS, Script, mirrored, script};

/// Fonts used at most.
const FONTS: usize = 32;
/// Clusters and characters a line has at most: more than the widest
/// terminal has cells.
pub const PIECES: usize = 1792;
const CHARS: usize = 4096;
/// Characters of a word shaped at once.
const WORD: usize = 96;

/// A cell of text, in units.
pub const CELL: (i32, i32) = (6, 10);

/// One grapheme cluster of a line.
#[derive(Clone, Copy)]
struct Piece {
    first: u16,
    count: u8,
    cells: u8,
    /// The caller has a design for it.
    plain: bool,
    font: u8,
    script: Script,
    fg: u32,
    bg: u32,
    underlined: bool,
    /// Where it is seen, in units from the line's start.
    x: i16,
    width: i16,
}

/// Fonts count from one, so that a typesetter without any is all zeros and
/// takes no room in the kernel's file.
const NO_FONT: u8 = 0;
const NOTHING: Piece = Piece {
    first: 0, count: 0, cells: 0, plain: false, font: NO_FONT, script: Script::Common, fg: 0, bg: 0, underlined: false, x: 0, width: 0,
};

/// Glyphs whose size in pixels is remembered.
const KNOWN: usize = 1024;

/// How the letters of a label are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Letters {
    /// How large, in tenths of a unit.
    pub em: u32,
    pub colour: u32,
    pub bold: bool,
}

/// The pixels a glyph touches: left, top, width and height.
type Touched = (i32, i32, u32, u32);

/// The fonts and the room to set a line with them.
pub struct Typesetter {
    fonts: [Option<Font<'static>>; FONTS],
    by_script: [u8; SCRIPTS],
    /// The font of emoji, and the one whose letters are all as wide.
    pictures: u8,
    even: u8,
    /// The cell of the line that is set.
    cell: (i32, i32),
    run: Run,
    word: [char; WORD],
    /// The word's glyphs' clusters: the piece each character is of.
    of: [u16; WORD],
    cells: [i32; SAMPLES + 1024],
    /// Sizes of glyphs, by a font and [`glyph_key`].
    known: [(u8, u128, Touched); KNOWN],
    text: [char; CHARS],
    chars: usize,
    pieces: [Piece; PIECES],
    count: usize,
    signs: [char; PIECES],
    levels: [u8; PIECES],
    units: [Unit; PIECES],
    order: [u16; PIECES],
    seen: usize,
}

/// How large a script's letters are drawn, and where their baseline is, in
/// tenths of a unit.
fn size(script: Script) -> (u32, i32) {
    match script {
        // They fill their square.
        Script::Han | Script::Hiragana | Script::Katakana | Script::Hangul | Script::Bopomofo => (100, 88),
        Script::Arabic => (90, 70),
        _ => (80, 70),
    }
}

/// Whether a character asks for the one before as an emoji, or makes one of
/// several with it.
fn pictured(ch: char) -> bool {
    matches!(ch, '\u{fe0f}' | '\u{200d}' | '\u{20e3}' | '\u{1f3fb}'..='\u{1f3ff}' | '\u{e0020}'..='\u{e007f}')
}

/// Whether a script's letters make up words that must not come apart.
fn joined(script: Script) -> bool {
    use Script::*;
    matches!(script, Arabic | Devanagari | Bengali | Gurmukhi | Gujarati | Oriya | Tamil | Telugu | Kannada | Malayalam
        | Sinhala | Khmer | Myanmar | Tibetan | Syriac | Mongolian)
}

/// The line of a bolder letter is wider by this part of its size.
const BOLDER: i32 = 20;

impl Typesetter {
    /// Without a font.
    pub const fn new() -> Self {
        Self {
            fonts: [None; FONTS],
            by_script: [NO_FONT; SCRIPTS],
            pictures: NO_FONT,
            even: NO_FONT,
            cell: (0, 0),
            run: Run::new(),
            word: ['\0'; WORD],
            of: [0; WORD],
            cells: [0; SAMPLES + 1024],
            known: [(NO_FONT, 0, (0, 0, 0, 0)); KNOWN],
            text: ['\0'; CHARS],
            chars: 0,
            pieces: [NOTHING; PIECES],
            count: 0,
            signs: ['\0'; PIECES],
            levels: [0; PIECES],
            units: [Unit::NONE; PIECES],
            order: [0; PIECES],
            seen: 0,
        }
    }

    /// Use the fonts of a TrueType file or collection, those before others
    /// first; how many there are. Characters keep showing as missing without.
    pub fn load(&mut self, file: &'static [u8]) -> usize {
        self.fonts = [None; FONTS];
        self.by_script = [NO_FONT; SCRIPTS];
        self.known.fill((NO_FONT, 0, (0, 0, 0, 0)));
        let mut count = 0;
        for font in (0..crate::font::count(file)).filter_map(|n| Font::new(file, n)).take(FONTS) {
            self.fonts[count] = Some(font);
            count += 1;
        }
        for (n, sign) in [
            (Script::Latin, 'a'), (Script::Greek, 'α'), (Script::Cyrillic, 'ж'), (Script::Hebrew, 'א'), (Script::Arabic, 'ب'),
            (Script::Devanagari, 'क'), (Script::Bengali, 'ক'), (Script::Gurmukhi, 'ਕ'), (Script::Gujarati, 'ક'), (Script::Tamil, 'க'),
            (Script::Telugu, 'క'), (Script::Kannada, 'ಕ'), (Script::Malayalam, 'ക'), (Script::Thai, 'ก'), (Script::Lao, 'ກ'),
            (Script::Armenian, 'ա'), (Script::Georgian, 'ა'), (Script::Han, '一'), (Script::Hiragana, 'あ'), (Script::Katakana, 'ア'),
            (Script::Hangul, '가'), (Script::Bopomofo, 'ㄅ'), (Script::Sinhala, 'ක'), (Script::Khmer, 'ក'), (Script::Myanmar, 'က'),
            (Script::Tibetan, 'ཀ'), (Script::Syriac, 'ܐ'), (Script::Mongolian, 'ᠠ'),
        ] {
            self.by_script[n as usize] = self.first_with(sign);
        }
        self.pictures = self.first_with('😀');
        self.even = (0..count).rev().find(|&n| {
            let wide = |ch| self.fonts[n].and_then(|font| Some(font.advance(font.glyph(ch)?)));
            wide('i').is_some_and(|i| i != 0 && Some(i) == wide('W'))
        }).map_or(NO_FONT, |n| n as u8 + 1);
        count
    }

    fn font(&self, n: u8) -> Option<Font<'static>> {
        self.fonts.get(usize::from(n).wrapping_sub(1)).copied().flatten()
    }

    fn first_with(&self, ch: char) -> u8 {
        self.fonts.iter().position(|font| font.is_some_and(|font| font.glyph(ch).is_some())).map_or(NO_FONT, |n| n as u8 + 1)
    }

    /// The font a cluster comes from: its script's, or the first that has
    /// its first character.
    fn font_for(&self, script: Script, first: char) -> u8 {
        let own = self.by_script[script as usize];
        let has = self.font(own).is_some_and(|font| font.glyph(first).is_some());
        if has { own } else { self.first_with(first) }
    }

    /// Whether some font has a character.
    pub fn has(&self, ch: char) -> bool {
        self.font_for(script(ch), ch) != NO_FONT
    }

    /// How large a letter of the even font is drawn in a cell, across and
    /// down in tenths of a unit, and where the line it stands on is.
    fn evenly(&self, (width, height): (u32, u32)) -> Option<(Font<'static>, u32, u32, i32)> {
        let font = self.font(self.even)?;
        let units = u32::from(font.units);
        let across = width * 10 * units / u32::from(font.advance(font.glyph('W')?)).max(1);
        // From the ring of an Å to the foot of a g.
        let down = across.min(height * 1000 / 117);
        Some((font, across, down, ((height * 10 + down * 69 / 100) / 2) as i32))
    }

    /// Whether the even font has a letter. Lines and blocks are left to who
    /// asks: they fill their cell, whatever its shape.
    pub fn has_even(&self, ch: char) -> bool {
        !matches!(ch, '\u{2500}'..='\u{259f}') && self.font(self.even).is_some_and(|font| font.glyph(ch).is_some())
    }

    /// Draw a letter of the even font in the cell at (`x`, `y`) (ADR-0621).
    /// False, and nothing drawn, if it has none.
    pub fn even(&mut self, painter: &mut Painter<'_, '_>, (x, y): (i32, i32), cell: (u32, u32), ch: char, (colour, bold): (u32, bool)) -> bool {
        if !self.has_even(ch) {
            return false;
        }
        let Some((font, across, down, line)) = self.evenly(cell) else { return false };
        let Some(glyph) = font.glyph(ch) else { return false };
        let (unit, (origin, row)) = painter.fine(x, y);
        let rows = (row, painter.fine(x, y + cell.1 as i32).1.1);
        if font.bounds(glyph).is_none() || !painter.shows(rows.0, rows.1) {
            return true;
        }
        let scale = Scale { across: across * unit as u32, down: down * unit as u32, per: u32::from(font.units) * 2560, shift: 0, fit: fit::DOWN | fit::ACROSS };
        let line = row + (line * unit + 1280) / 2560;
        // A bolder letter is drawn again a whole pixel on, as strongly as its
        // lines are to be wider: so each of them stays as sharp and as wide
        // as the others.
        let wider = if bold { down as i32 * unit / 10 / BOLDER } else { 0 };
        let (whole, rest) = (wider >> 8, wider & 0xff);
        let first = (origin + 32).div_euclid(64) * 64 - whole / 2 * 256;
        let scale = Scale { shift: first.rem_euclid(256) as u8, ..scale };
        let area = self.touched(self.even, &font, glyph, scale);
        for by in 0..=whole + i32::from(rest != 0) {
            let part = if by > whole { rest as u8 } else { 255 };
            painter.outline_glyph((self.even, &font), glyph, scale, area, (first + by * 256, line), rows, &mut self.cells, (colour, part));
        }
        true
    }

    /// Begin a line.
    pub fn begin(&mut self) {
        self.begin_in(CELL);
    }

    /// The same in cells of another size.
    pub fn begin_in(&mut self, cell: (i32, i32)) {
        self.cell = cell;
        (self.chars, self.count, self.seen) = (0, 0, 0);
    }

    /// Put a cluster at the line's end, `cells` wide, on the colour `bg` or,
    /// if that is clear, on what is there. False if the line is
    /// full, which leaves it as it was.
    pub fn push(&mut self, cluster: &[char], cells: u8, plain: bool, (fg, bg, underlined): (u32, u32, bool)) -> bool {
        let Some(&first) = cluster.first() else { return true };
        let count = cluster.len().min(crate::unicode_text::CLUSTER);
        if self.count == PIECES || self.chars + count > CHARS {
            return false;
        }
        self.text[self.chars..self.chars + count].copy_from_slice(&cluster[..count]);
        let script = script(first);
        let font = if plain {
            NO_FONT
        } else if count > 1 && self.font(self.pictures).is_some_and(|font| font.glyph(first).is_some()) && cluster.iter().any(|&ch| pictured(ch)) {
            self.pictures
        } else {
            self.font_for(script, first)
        };
        self.pieces[self.count] = Piece {
            first: self.chars as u16, count: count as u8, cells, plain, font, script, fg, bg, underlined, x: 0, width: 0,
        };
        self.chars += count;
        self.count += 1;
        true
    }

    /// Put the line's clusters where they are seen ([`bidi::arrange`]).
    pub fn arrange(&mut self) {
        let count = self.count;
        let sign = |n: usize| self.text[usize::from(self.pieces[n].first)];
        let mut any = false;
        for n in 0..count {
            self.signs[n] = sign(n);
            any |= bidi::needed([self.signs[n]]);
        }
        if any {
            self.seen = bidi::arrange(&mut self.signs[..count], &mut self.levels, &mut self.units, &mut self.order);
        } else {
            self.levels[..count].fill(0);
            for (n, order) in self.order[..count].iter_mut().enumerate() {
                *order = n as u16;
            }
            self.seen = count;
        }
        let mut x = 0;
        for &n in &self.order[..self.seen] {
            let piece = &mut self.pieces[usize::from(n)];
            piece.x = x;
            piece.width = i16::from(piece.cells) * self.cell.0 as i16;
            x += piece.width;
        }
    }

    /// Where a cluster is seen: from the line's start, and how wide.
    pub fn place(&self, piece: usize) -> Option<(i32, i32)> {
        (piece < self.count).then(|| (self.pieces[piece].x.into(), self.pieces[piece].width.into()))
    }

    /// The cluster seen at `x` units, and whether it is read from the right.
    pub fn at(&self, x: i32) -> Option<(usize, bool)> {
        let n = self.pieces[..self.count].iter().position(|p| (i32::from(p.x)..i32::from(p.x) + i32::from(p.width)).contains(&x))?;
        Some((n, self.levels[n] & 1 == 1))
    }

    /// The end, as seen, of the pieces from place `from` of the order that
    /// are drawn as one word.
    fn word_end(&self, from: usize) -> usize {
        let first = usize::from(self.order[from]);
        let piece = self.pieces[first];
        if piece.plain || piece.font == NO_FONT || !joined(piece.script) {
            return from + 1;
        }
        let right = self.levels[first] & 1 == 1;
        let mut chars = usize::from(piece.count);
        let mut end = from + 1;
        while end < self.seen {
            let (before, n) = (usize::from(self.order[end - 1]), usize::from(self.order[end]));
            let next = self.pieces[n];
            chars += usize::from(next.count);
            if next.plain || next.font != piece.font || next.script != piece.script || self.levels[n] != self.levels[first]
                || chars > WORD || n != if right { before.wrapping_sub(1) } else { before + 1 }
            {
                break;
            }
            end += 1;
        }
        end
    }

    /// Draw the line with its top left corner at (`x`, `y`) of the window.
    /// `design` draws a character the caller has a design for, or says that
    /// it is missing, in the cells from the place it gets.
    pub fn draw(&mut self, painter: &mut Painter<'_, '_>, x: i32, y: i32, mut design: impl FnMut(&mut Painter<'_, '_>, &mut Self, i32, char, u32)) {
        let mut from = 0;
        while from < self.seen {
            let to = self.word_end(from);
            let n = usize::from(self.order[from]);
            let piece = self.pieces[n];
            if piece.plain || piece.font == NO_FONT {
                if piece.bg >> 24 != 0 {
                    painter.fill(x + i32::from(piece.x), y, piece.width as u32, self.cell.1 as u32, piece.bg);
                }
                let ch = self.text[usize::from(piece.first)];
                let ch = if self.levels[n] & 1 == 1 { mirrored(ch).unwrap_or(ch) } else { ch };
                if ch != ' ' {
                    design(painter, self, x + i32::from(piece.x), ch, piece.fg);
                }
            } else {
                self.word(painter, x, y, from, to);
            }
            for &n in &self.order[from..to] {
                let piece = self.pieces[usize::from(n)];
                if piece.underlined {
                    painter.fill(x + i32::from(piece.x), y + self.cell.1 - 1, piece.width as u32, 1, piece.fg);
                }
            }
            from = to;
        }
    }

    /// Draw the pieces from `from` to `to`, as seen, as one word.
    fn word(&mut self, painter: &mut Painter<'_, '_>, x: i32, y: i32, from: usize, to: usize) {
        let ends = (usize::from(self.order[from]), usize::from(self.order[to - 1]));
        let (first, last) = (ends.0.min(ends.1), ends.0.max(ends.1));
        let piece = self.pieces[first];
        let left = i32::from(self.pieces[ends.0].x);
        let room: i32 = self.pieces[first..=last].iter().map(|piece| i32::from(piece.cells) * self.cell.0).sum();
        let right = self.levels[first] & 1 == 1;
        let Some(font) = self.font(piece.font) else { return };
        let mut chars = 0;
        for n in first..=last {
            let piece = self.pieces[n];
            let text = usize::from(piece.first)..usize::from(piece.first) + usize::from(piece.count);
            for &ch in self.text[text].iter().take(WORD - chars) {
                self.word[chars] = ch;
                self.of[chars] = n as u16;
                chars += 1;
            }
        }
        shape(&font, &self.word[..chars], piece.script, right, &mut self.run);
        let (mut em, mut baseline) = size(piece.script);
        if self.cell != CELL {
            let (w, h) = self.cell;
            em = em * (w * 100 / CELL.0).min(h * 100 / CELL.1) as u32 / 100;
            baseline = match self.evenly((w as u32, h as u32)) {
                Some((.., line)) if baseline == 70 => line,
                _ => baseline * h / CELL.1,
            };
        }
        let natural: i32 = self.run.iter().map(|glyph| i32::from(glyph.advance)).sum::<i32>().max(1);
        let units = i32::from(font.units);
        // Both in the font's units: what the cells hold, and the word drawn
        // as large as fits, or joined letters stretched to meet the ends.
        let fits = room * units * 10 / em as i32;
        let across = if natural > fits { fits } else if joined(piece.script) { fits.min(natural * 3 / 2) } else { natural };
        // Ink above or below the cell brings the word down, up or together.
        let (mut top, mut bottom) = (0, 0);
        for glyph in self.run.iter() {
            if let Some([_, low, _, high]) = font.bounds(glyph.glyph) {
                top = top.max(i32::from(high) + i32::from(glyph.dy));
                bottom = bottom.min(i32::from(low) + i32::from(glyph.dy));
            }
        }
        let tenths = |v: i32, em: u32| (v * em as i32 + units - 1).div_euclid(units);
        let tall = tenths(top - bottom, em);
        let down = if tall > self.cell.1 * 10 { em * self.cell.1 as u32 * 10 / tall as u32 } else { em };
        baseline = baseline.max(tenths(top, down)).min(self.cell.1 * 10 + tenths(bottom, down));

        // Which part of the word each cluster is, for its background.
        let width = |v: i32| v * across / natural * em as i32 / 10 / units;
        let start = left + (room - width(natural)) / 2;
        if first != last {
            for n in first..=last {
                self.pieces[n].width = 0;
            }
            let mut pen = 0;
            for glyph in self.run.iter() {
                let n = usize::from(self.of[usize::from(glyph.cluster).min(chars - 1)]);
                let (from, to) = (start + width(pen), start + width(pen + i32::from(glyph.advance)));
                pen += i32::from(glyph.advance);
                if to > from {
                    let piece = &mut self.pieces[n];
                    let (had, end) = if piece.width == 0 { (from, to) } else { (from.min(piece.x.into()), to.max(i32::from(piece.x + piece.width))) };
                    (piece.x, piece.width) = (had as i16, (end - had) as i16);
                }
            }
            self.spread(first, last, right, left, room);
        }
        for n in first..=last {
            let piece = self.pieces[n];
            if piece.bg >> 24 != 0 {
                painter.fill(x + i32::from(piece.x), y, piece.width as u32, self.cell.1 as u32, piece.bg);
            }
        }

        let (unit, (origin, row)) = painter.fine(x + left, y);
        let rows = (row, painter.fine(x, y + self.cell.1).1.1);
        if !painter.shows(rows.0, rows.1) {
            return;
        }
        let joins = joined(piece.script);
        let mut scale = Scale {
            across: (i64::from(em) * i64::from(unit) * i64::from(across) / i64::from(natural)) as u32,
            down: down * unit as u32,
            per: u32::from(font.units) * 2560,
            shift: 0,
            fit: if joins { fit::DOWN | fit::ACROSS | fit::JOINS } else { fit::DOWN | fit::ACROSS },
        };
        let up = |dy: i16, scale: Scale| (i64::from(dy) * i64::from(scale.down) + i64::from(scale.per) / 2).div_euclid(i64::from(scale.per)) as i32;
        let mut line = row + (baseline * unit + 1280) / 2560;
        // Whole pixels may take a little more room than there is: the word
        // moves by some, or gets a little lower.
        for _ in 0..4 {
            let (mut top, mut bottom) = (i32::MAX, i32::MIN);
            for n in 0..self.run.len() {
                let glyph = self.run[n];
                if font.bounds(glyph.glyph).is_some() {
                    let area = self.touched(piece.font, &font, glyph.glyph, scale);
                    (top, bottom) = (top.min(area.1 - up(glyph.dy, scale)), bottom.max(area.1 + area.3 as i32 - up(glyph.dy, scale)));
                }
            }
            if top > bottom {
                return;
            }
            line = line.min(rows.1 - bottom).max(rows.0 - top);
            if bottom - top <= rows.1 - rows.0 {
                break;
            }
            scale.down = (u64::from(scale.down) * (rows.1 - rows.0).max(1) as u64 / (bottom - top) as u64) as u32;
        }
        let fine = |v: i32| (i64::from(v) * i64::from(scale.across) * 256 / i64::from(scale.per)) as i32;
        let origin = origin + (room * unit - fine(natural)) / 2;
        let mut pen = 0;
        for n in 0..self.run.len() {
            let glyph = self.run[n];
            let at = origin + fine(pen + i32::from(glyph.dx));
            pen += i32::from(glyph.advance);
            if font.bounds(glyph.glyph).is_none() {
                continue;
            }
            // On a quarter of a pixel, so that joined letters meet, or on
            // a whole one, as their strokes are.
            let step = if joins { 64 } else { 256 };
            let at = (at + step / 2).div_euclid(step) * step;
            let scale = Scale { shift: at.rem_euclid(256) as u8, ..scale };
            let area = self.touched(piece.font, &font, glyph.glyph, scale);
            let colour = self.pieces[usize::from(self.of[usize::from(glyph.cluster).min(chars - 1)])].fg;
            painter.outline_glyph(
                (piece.font, &font), glyph.glyph, scale, area, (at, line - up(glyph.dy, scale)), rows, &mut self.cells, (colour, 255),
            );
        }
    }

    /// How wide a text is with letters as wide as they are drawn, `em` tenths
    /// of a unit large, in tenths of a unit. None if some of it needs a line
    /// to be set: joined letters, or ones read from the right (ADR-0620).
    pub fn width(&self, text: &str, em: u32) -> Option<u32> {
        let mut wide = 0;
        for ch in text.chars() {
            let (_, font, glyph) = self.letter(ch)?;
            wide += u32::from(font.advance(glyph)) * em / u32::from(font.units);
        }
        Some(wide)
    }

    fn letter(&self, ch: char) -> Option<(u8, Font<'static>, u16)> {
        let script = script(ch);
        if joined(script) || bidi::needed([ch]) || pictured(ch) || crate::unicode_text::width(ch) == 0 {
            return None;
        }
        let n = self.font_for(script, ch);
        let font = self.font(n)?;
        Some((n, font, font.glyph(ch)?))
    }

    /// Draw a text of letters as wide as they are with its left end at `x`,
    /// in the middle of a line `high` units high at `y`. One that is longer
    /// than `room` units is drawn a little narrower, and then ends in dots.
    /// How wide it got, in units; None, and nothing drawn, for a text
    /// [`Self::width`] cannot tell.
    pub fn label(&mut self, painter: &mut Painter<'_, '_>, (x, y): (i32, i32), high: u32, room: u32, text: &str, letters: Letters) -> Option<u32> {
        let Letters { em, colour, bold } = letters;
        let natural = self.width(text, em)?;
        let room = 10 * room;
        let across = if natural > room { (em * room / natural.max(1)).max(em * 9 / 10) } else { em };
        let dots = self.width("…", across)?;
        let cut = natural * across / em > room;
        let (unit, (origin, row)) = painter.fine(x, y);
        // Capital letters are in the middle of the line.
        let capital = em as i32 * 714 / 1000;
        let line = row + ((high as i32 * 10 + capital) / 2 * unit + 1280) / 2560;
        let rows = (row, painter.fine(x, y + high as i32).1.1);
        if !painter.shows(rows.0, rows.1) {
            return Some((natural * across / em).min(room).div_ceil(10));
        }
        let mut pen = 0;
        for ch in text.chars() {
            let (n, font, glyph) = self.letter(ch)?;
            let wide = u32::from(font.advance(glyph)) * across / u32::from(font.units);
            let last = cut && pen + wide + dots > room;
            let (n, font, glyph) = if last { self.letter('…')? } else { (n, font, glyph) };
            if font.bounds(glyph).is_some() {
                let scale = Scale { across: across * unit as u32, down: em * unit as u32, per: u32::from(font.units) * 2560, shift: 0, fit: fit::DOWN };
                // A bolder letter is drawn twice, a little apart.
                let apart = (em as i32 * unit / 10 / 26).max(40);
                for by in 0..=i32::from(bold) {
                    let at = origin + (i64::from(pen) * i64::from(unit) / 10) as i32 + by * apart;
                    let at = (at + 32).div_euclid(64) * 64;
                    let scale = Scale { shift: at.rem_euclid(256) as u8, ..scale };
                    let area = self.touched(n, &font, glyph, scale);
                    painter.outline_glyph((n, &font), glyph, scale, area, (at, line), rows, &mut self.cells, (colour, 255));
                }
            }
            if last {
                return Some((pen + dots).div_ceil(10));
            }
            pen += wide;
        }
        Some(pen.div_ceil(10))
    }

    /// The pixels a glyph that has an outline touches.
    fn touched(&mut self, n: u8, font: &Font<'_>, glyph: u16, scale: Scale) -> Touched {
        let key = glyph_key(glyph, scale);
        let mixed = (key ^ key >> 64) as u64 ^ u64::from(n) << 56;
        let slot = &mut self.known[(mixed.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 54) as usize % KNOWN];
        if (slot.0, slot.1) != (n, key) {
            let area = font.bounds(glyph).map_or((0, 0, 1, 1), |bounds| Fit::new(font, glyph, scale).pixels(bounds));
            *slot = (n, key, area);
        }
        slot.2
    }

    /// Make a word's clusters share its cells without gaps: those that came
    /// into one glyph share it.
    fn spread(&mut self, first: usize, last: usize, right: bool, left: i32, room: i32) {
        let seen = |n: usize| if right { last - n } else { first + n };
        let count = last - first + 1;
        let mut at = left;
        let mut n = 0;
        while n < count {
            // With what follows it that has no glyph of its own. Read from
            // the right, those come before it.
            let mut end = n + 1;
            while end < count && (self.pieces[seen(end)].width == 0 || (n..end).all(|k| self.pieces[seen(k)].width == 0)) {
                if right && self.pieces[seen(end)].width != 0 {
                    end += 1;
                    break;
                }
                if right && (n..end).any(|k| self.pieces[seen(k)].width != 0) {
                    break;
                }
                end += 1;
            }
            let to = if end == count {
                left + room
            } else {
                let next = (end..count).map(|k| self.pieces[seen(k)]).find(|piece| piece.width != 0);
                next.map_or(left + room, |piece| i32::from(piece.x)).max(at)
            };
            let share = (end - n) as i32;
            for k in n..end {
                let (a, b) = (at + (to - at) * (k - n) as i32 / share, at + (to - at) * (k - n + 1) as i32 / share);
                let piece = &mut self.pieces[seen(k)];
                (piece.x, piece.width) = (a as i16, (b - a) as i16);
            }
            at = to;
            n = end;
        }
    }
}

impl Default for Typesetter {
    fn default() -> Self {
        Self::new()
    }
}

/// `cells` the largest mask needs is what there is.
const _: () = assert!(cells(192, 160) <= SAMPLES + 1024);
const _: () = assert!(WORD * 2 <= MOST);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display_viewport::{Area, Viewport};
    use crate::font::tests::FONTS as FILE;
    use crate::paint::{Glyphs, Map, POOL, SLOTS};
    use crate::unicode_text::{cluster_width, next_cluster};

    const INK: u32 = 0xffff_ffff;
    const GROUND: u32 = 0xff00_0000;

    fn setter() -> Box<Typesetter> {
        let mut setter = Box::new(Typesetter::new());
        assert_eq!(setter.load(FILE), 31);
        setter
    }

    #[test]
    fn letters_all_as_wide_fill_their_cells_at_every_size() {
        let mut setter = setter();
        let mut glyphs = Glyphs::new(vec![None; SLOTS].leak(), vec![0; SAMPLES].leak(), vec![0; POOL].leak());
        for ch in " aIiışŞğĞçÇöÖüÜéßøżőΩжЯ€→".chars() {
            assert!(setter.has_even(ch), "{ch}");
        }
        assert!(!['漢', 'ش', '─', '█', '😀'].iter().any(|&ch| setter.has_even(ch)));
        for percent in [75, 100, 125, 150, 175, 200, 250, 400] {
            let map = Map::new(Viewport::scaled(7680, 4320, percent).unwrap(), 0, 0);
            let (w, h) = (map.x(24) as u32, map.y(16) as u32);
            let mut ink = |setter: &mut Typesetter, ch, bold| {
                let mut pixels = vec![0; (w * h) as usize];
                let mut painter = Painter::new(&mut pixels, map, Area { x: 0, y: 0, width: w, height: h }, &mut glyphs).unwrap();
                painter.enter(0, 0, 24, 16);
                painter.clear(GROUND);
                let done = setter.even(&mut painter, (8, 0), (8, 16), ch, (INK, bold));
                drop(painter);
                assert_eq!(done, setter.has_even(ch));
                pixels.iter().enumerate().filter(|(_, px)| **px & 0xff != 0).map(|(at, px)| (at as u32 % w, at as u32 / w, px & 0xff)).collect::<Vec<_>>()
            };
            // The highest and the lowest letters stay in their row.
            for ch in "ÅŞğçgjy_|W@".chars() {
                let all = ink(&mut setter, ch, false);
                let sides = (all.iter().map(|px| px.0).min().unwrap(), all.iter().map(|px| px.0).max().unwrap());
                assert!(sides.0 + 1 >= w / 3 && sides.1 <= w * 2 / 3 + 1, "{ch} {percent}: {sides:?} of {w}");
                assert!(all.iter().all(|px| px.1 < h), "{ch} {percent}");
                let sum = |all: &[(u32, u32, u32)]| all.iter().map(|px| px.2).sum::<u32>();
                let bold = sum(&ink(&mut setter, ch, true));
                // A line across the whole cell has no room to be bolder.
                assert!(bold > sum(&all) || (ch == '_' && bold == sum(&all)), "{ch} {percent}");
            }
            assert!(ink(&mut setter, ' ', false).is_empty() && ink(&mut setter, '漢', false).is_empty());
        }
        // Without fonts nothing is drawn and who asks draws it.
        assert!(!Typesetter::new().has_even('a'));
    }

    /// Lines set in the desktop's way, plain characters as full blocks.
    fn lines(setter: &mut Typesetter, texts: &[&str], percent: u16, cols: i32, tile: (u32, u32)) -> (u32, Vec<u32>) {
        let view = Viewport::scaled(7680, 4320, percent).unwrap();
        let map = Map::new(view, 0, 0);
        let (width, height) = (map.x(cols * CELL.0) as u32, map.y(texts.len() as i32 * CELL.1) as u32);
        let mut out = vec![0; (width * height) as usize];
        let mut glyphs = Glyphs::new(vec![None; SLOTS].leak(), vec![0; SAMPLES].leak(), vec![0; POOL].leak());
        for y in (0..height).step_by(tile.1 as usize) {
            for x in (0..width).step_by(tile.0 as usize) {
                let area = Area { x, y, width: tile.0.min(width - x), height: tile.1.min(height - y) };
                let mut pixels = vec![0; (area.width * area.height) as usize];
                let mut painter = Painter::new(&mut pixels, map, area, &mut glyphs).unwrap();
                painter.enter(0, 0, (cols * CELL.0) as u32, texts.len() as u32 * CELL.1 as u32);
                painter.clear(GROUND);
                for (row, text) in texts.iter().enumerate() {
                    set(setter, text, |_| (INK, GROUND, false));
                    setter.draw(&mut painter, 0, row as i32 * CELL.1, |painter, _, x, _, colour| {
                        painter.fill(x + 1, row as i32 * CELL.1 + 1, 3, 6, colour);
                    });
                }
                for (row, line) in pixels.chunks(area.width as usize).enumerate() {
                    let at = (y as usize + row) * width as usize + x as usize;
                    out[at..at + line.len()].copy_from_slice(line);
                }
            }
        }
        (width, out)
    }

    fn set(setter: &mut Typesetter, text: &str, look: impl Fn(usize) -> (u32, u32, bool)) -> usize {
        setter.begin();
        let (mut at, mut n) = (0, 0);
        while at < text.len() {
            let to = next_cluster(text, at);
            let cluster: Vec<char> = text[at..to].chars().collect();
            let plain = cluster.len() == 1 && cluster[0] < '\u{530}';
            assert!(setter.push(&cluster, cluster_width(cluster.iter().copied()) as u8, plain, look(n)));
            (at, n) = (to, n + 1);
        }
        setter.arrange();
        n
    }

    const SAMPLE: [&str; 20] = [
        "WolfOS: 你好，世界 漢字 日本語 カタカナ ひらがな", "한국어 안녕하세요 세계", "السلام عليكم ورحمة الله", "wolf> مرحبا بالعالم 123 ok",
        "שלום עולם (טוב) 42", "בְּרֵאשִׁית בָּרָא", "नमस्ते दुनिया हिन्दी क्षत्रिय", "বাংলা কৃষ্ণ", "ਪੰਜਾਬੀ ਸ੍ਰੀ ગુજરાતી", "தமிழ் வணக்கம்",
        "తెలుగు ಕನ್ನಡ", "മലയാളം കൃഷ്ണ", "สวัสดี น้ำ ที่นี่ ສະບາຍດີ", "Հայերեն ქართული", "→ ☺ ♥ ∑ √ ∞ ⠿", "ab  שלום  12 KB  end",
        "සිංහල ශ්‍රී ලංකා ខ្មែរ ព្រះ ស្ត្រី កៅអី", "မြန်မာ မင်္ဂလာပါ ကျေးဇူး ᠮᠣᠩᠭᠣᠯ ᠪᠢᠴᠢᠭ", "བོད་སྐད་ བསྒྲུབས་ རྫོང་ཁ་ ܣܘܪܝܝܐ ܫܠܳܡܳܐ",
        "😀 👍🏽 👨‍👩‍👧‍👦 🇹🇷 ❤️‍🔥 1️⃣ 🏴󠁧󠁢󠁳󠁣󠁴󠁿 𝄞 ♟ ⚙",
    ];

    fn picture(name: &str, (width, pixels): &(u32, Vec<u32>)) {
        if let Ok(to) = std::env::var("PICTURES") {
            let height = pixels.len() / *width as usize;
            let mut out = format!("P6 {width} {height} 255\n").into_bytes();
            out.extend(pixels.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
            std::fs::write(format!("{to}/{name}.ppm"), out).unwrap();
        }
    }

    #[test]
    fn lines_look_the_same_in_tiles_of_any_size() {
        let mut setter = setter();
        for percent in [75, 100, 125, 150, 175, 200, 250, 300, 400] {
            let whole = lines(&mut setter, &SAMPLE, percent, 60, (4096, 4096));
            picture(&format!("type{percent}"), &whole);
            let lit = whole.1.iter().filter(|&&p| p != GROUND).count();
            assert!(lit > whole.1.len() / 40, "{percent}");
            if percent != 400 {
                assert_eq!(whole, lines(&mut setter, &SAMPLE, percent, 60, (97, 31)), "{percent}");
            }
        }
    }

    #[test]
    fn a_line_is_seen_in_its_own_order() {
        let mut setter = setter();
        let mut seen = |text: &str| -> String {
            let count = set(&mut setter, text, |_| (INK, GROUND, false));
            assert_eq!(setter.seen, count);
            // Every cell is one cluster's.
            let mut x = 0;
            setter.order[..count].iter().map(|&n| {
                let piece = setter.pieces[usize::from(n)];
                assert_eq!((i32::from(piece.x), setter.place(n.into())), (x, Some((x, piece.width.into()))));
                assert!(piece.width == 0 || setter.at(x).unwrap().0 == usize::from(n));
                x += i32::from(piece.width);
                setter.text[usize::from(piece.first)]
            }).collect()
        };
        assert_eq!(seen("abc 漢 def"), "abc 漢 def");
        assert_eq!(seen("wolf> שלום x"), "wolf> םולש x");
        assert_eq!(seen("שלום 12 ok"), "ok 12 םולש");
        // Columns stay where they are.
        assert_eq!(seen("שלום  12 KB"), "םולש  12 KB");
        assert_eq!(seen("│ שלום │ 12 │"), "│ םולש │ 12 │");
        assert_eq!(seen("  שלום"), "םולש  ");
        // Files as WolfTerminal and WolfFiles list them.
        assert_eq!(seen("  שלום/  folder"), "  םולש/  folder");
        assert_eq!(seen("  דוח-2024.txt  19 B"), "  2024-חוד.txt  19 B");
        assert_eq!(seen("  \"שלום עולם\"  19 B"), "  \"םלוע םולש\"  19 B");
        assert_eq!(seen("wolf:~$ cat שלום.txt"), "wolf:~$ cat םולש.txt");
        assert_eq!(seen(""), "");
    }

    #[test]
    fn letters_stay_in_their_rows_and_words_in_their_cells() {
        let mut setter = setter();
        // Between words that fill it, an empty row stays empty, and so does
        // what is after a word.
        for percent in [100, 150, 300] {
            for word in SAMPLE.iter().flat_map(|line| line.split(' ')).chain(["ஸ்ரீ", "ٱللَّهِ", "ཧཱུྃ", "ង្គ្រ", "ကြွှေ", "ක්‍ෂ්‍ර", "ष्ट्र्य", "ผู้ใหญ่", "ക്ക്ല"]) {
                let cells: usize = {
                    let mut at = 0;
                    let mut sum = 0;
                    while at < word.len() { let to = next_cluster(word, at); sum += cluster_width(word[at..to].chars()); at = to; }
                    sum
                };
                let text = format!("  {word}  ");
                let (width, pixels) = lines(&mut setter, &["", &text, ""], percent, cells as i32 + 4, (4096, 4096));
                let unit = |v: i32| (v * i32::from(percent) as i32 / 100) as usize;
                for (n, &pixel) in pixels.iter().enumerate() {
                    let (x, y) = (n % width as usize, n / width as usize);
                    let inside = (unit(10)..unit(20)).contains(&y) && (unit(6)..=unit((cells as i32 + 3) * 6)).contains(&x);
                    assert!(pixel == GROUND || inside, "{word} at {x},{y} {percent}%");
                }
            }
        }
    }

    #[test]
    fn joined_letters_meet_at_every_scale() {
        let mut setter = setter();
        for percent in [100, 125, 150, 175, 200, 300, 400] {
            // No column of pixels between the first and the last is empty.
            for word in ["سسسسس", "بتثنب", "नमन", "সমস", "ܒܒܒܒ", "ᠨᠠᠮᠠ"] {
                let (width, pixels) = lines(&mut setter, &[word], percent, 5, (4096, 4096));
                let lit: Vec<bool> = (0..width as usize)
                    .map(|x| pixels.iter().skip(x).step_by(width as usize).any(|p| p & 0xff > 0x48)).collect();
                let (first, last) = (lit.iter().position(|&l| l).unwrap(), lit.iter().rposition(|&l| l).unwrap());
                assert!(last - first > width as usize / 2 && lit[first..=last].iter().all(|&l| l), "{word} {percent}% {lit:?}");
            }
        }
    }

    #[test]
    fn colours_and_the_cursor_follow_the_letters() {
        let mut setter = setter();
        // One letter of a word in other colours: only it, and all of it.
        for (text, n) in [("نمنم", 1), ("नमन", 2), ("漢字", 1), ("لا نم", 1)] {
            let count = set(&mut setter, text, |k| if k == n { (0xffff_0000, 0xff00_ff00, true) } else { (INK, GROUND, false) });
            let map = Map::new(Viewport::scaled(1920, 1080, 200).unwrap(), 0, 0);
            let mut pixels = vec![0; 200 * 20];
            let mut glyphs = Glyphs::new(vec![None; SLOTS].leak(), vec![0; SAMPLES].leak(), vec![0; POOL].leak());
            let mut painter = Painter::new(&mut pixels, map, Area { x: 0, y: 0, width: 200, height: 20 }, &mut glyphs).unwrap();
            painter.enter(0, 0, 100, 10);
            painter.clear(GROUND);
            setter.draw(&mut painter, 0, 0, |_, _, _, _, _| {});
            let (x, width) = setter.place(n).unwrap();
            assert!(width >= 2 && x >= 0, "{text} {x} {width}");
            for at in 0..200 {
                let inside = (2 * x..2 * (x + width)).contains(&(at as i32));
                let has = |ground: u32| pixels.iter().skip(at).step_by(200).any(|&pixel| pixel == ground);
                assert_eq!((has(0xff00_ff00), has(GROUND)), (inside, !inside), "{text} {at}");
            }
            assert!((0..count).map(|k| setter.place(k).unwrap().1).sum::<i32>() <= 5 * 12);
        }
    }

    #[test]
    fn whole_blocks_of_letters_have_a_glyph() {
        use crate::unicode_text::{acts, assigned};
        let setter = setter();
        // As the fonts have them, whatever else they lack.
        for (first, last) in [
            (0x21, 0x36f), (0x391, 0x3e1), (0x400, 0x52f), (0x530, 0x58f), (0x900, 0xaff), (0xb80, 0xbff), (0xd00, 0xd7f), (0xd80, 0xdff), (0xe00, 0xe7f), (0xf00, 0xfda), (0x700, 0x74f), (0x1000, 0x109f), (0x1780, 0x17f9), (0x1800, 0x180e), (0x1810, 0x18aa), (0x19e0, 0x19ff), (0x10a0, 0x139f),
            (0x1c80, 0x1cbf), (0x1d00, 0x1dbf), (0x1e00, 0x1fff), (0x2100, 0x22ff), (0x2460, 0x24ff), (0x25a0, 0x26ff), (0x27c0, 0x2bff),
            (0x2e80, 0x2fdf), (0x3041, 0x312f), (0x3131, 0x31bb), (0x31f0, 0x32ff), (0xab30, 0xab6f), (0xac00, 0xd7a3), (0xfe10, 0xfe19),
            (0xfe20, 0xfe6f), (0xff01, 0xffee), (0x1d100, 0x1d1e8), (0x1d400, 0x1d7ff), (0x1f300, 0x1f6fc), (0x1f90c, 0x1faf8), (0x1fb00, 0x1fbf9),
        ] {
            for ch in (first..=last).filter_map(char::from_u32).filter(|&ch| assigned(ch) && !acts(ch) && ch != '\u{a0}' && ch != '\u{ad}') {
                assert!(setter.has(ch), "U+{:04X}", ch as u32);
            }
        }
    }

    #[test]
    fn text_in_damaged_fonts_is_drawn_somehow_in_little_time() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut random = |n: usize| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; seed as usize % n };
        let mut setter = Box::new(Typesetter::new());
        // The fonts before the large ones, with their layout tables.
        let end = 700_000;
        // How long the whole fonts take at the largest size, on this machine
        // and in this build.
        assert!(setter.load(FILE) > 0);
        let began = std::time::Instant::now();
        lines(&mut setter, &SAMPLE, 400, 80, (1024, 64));
        let whole = began.elapsed();
        let (mut loaded, mut slowest) = (0, std::time::Duration::ZERO);
        for round in 0..60 {
            let mut file = FILE[..end].to_vec();
            for _ in 0..[20, 400, 4000][round % 3] {
                let at = random(end);
                file[at] = random(256) as u8;
            }
            loaded += setter.load(file.leak());
            let texts: Vec<String> = SAMPLE.iter().map(|text| {
                let mut chars: Vec<char> = text.chars().collect();
                for _ in 0..6 {
                    let (at, block) = (random(chars.len()), [0x300, 0x5d0, 0x620, 0x900, 0xb80, 0xe00][random(6)]);
                    chars.insert(at, char::from_u32((block + random(0x80)) as u32).unwrap());
                }
                chars.into_iter().collect()
            }).collect();
            let began = std::time::Instant::now();
            lines(&mut setter, &texts.iter().map(String::as_str).collect::<Vec<_>>(), [75, 100, 200, 400][round % 4], 80, (1024, 64));
            slowest = slowest.max(began.elapsed());
        }
        assert!(loaded > 200, "{loaded}");
        println!("slowest: {slowest:?}, whole: {whole:?}");
        assert!(slowest < whole * 20, "{slowest:?} of {whole:?}");
    }

    #[test]
    fn without_fonts_and_past_the_end_nothing_breaks() {
        let mut bare = Box::new(Typesetter::new());
        assert!(!bare.has('漢') && !bare.has('a'));
        assert_eq!(bare.load(b"not a font"), 0);
        let (_, pixels) = lines(&mut bare, &["漢字 שלום नम"], 100, 20, (64, 64));
        assert!(pixels.contains(&INK), "the caller's sign for what is missing");
        assert_eq!((bare.place(9999), bare.at(-1), bare.at(99999)), (None, None, None));
        let mut setter = setter();
        assert!(setter.has('漢') && setter.has('ش') && !setter.has('\u{13000}'));
        setter.begin();
        let mut count = 0;
        while setter.push(&['ש', '\u{5b8}', '\u{5c1}'], 1, false, (INK, GROUND, false)) { count += 1 }
        assert_eq!(count, CHARS / 3);
        setter.arrange();
        assert_eq!(setter.at(3).unwrap(), (count - 1, true));
    }

    /// A label's own columns with ink, and what it says of its width.
    fn label(text: &str, room: u32, bold: bool, percent: u16) -> (Option<u32>, Vec<usize>) {
        use crate::display_viewport::{Area, Viewport};
        use crate::paint::{Glyphs, Map, POOL, SLOTS};
        let map = Map::new(Viewport::scaled((640 * u32::from(percent) / 100).into(), (480 * u32::from(percent) / 100).into(), percent).unwrap(), 0, 0);
        let mut setter = setter();
        let (mut slots, mut samples, mut pool) = (vec![None; SLOTS], vec![0; SAMPLES], vec![0; POOL]);
        let mut glyphs = Glyphs::new(&mut slots, &mut samples, &mut pool);
        glyphs.type_setter = Some(&mut setter);
        let (w, h) = (640 * usize::from(percent) / 100, 40 * usize::from(percent) / 100);
        let mut pixels = vec![0; w * h];
        let mut painter = Painter::new(&mut pixels, map, Area { x: 0, y: 0, width: w as u32, height: h as u32 }, &mut glyphs).unwrap();
        painter.clear(0xff00_0000);
        painter.enter(0, 0, 640, 480);
        let wide = painter.label((10, 10), 20, room, text, Letters { em: 130, colour: 0xffff_ffff, bold });
        (wide, (0..w).filter(|x| (0..h).any(|y| pixels[y * w + x] & 0xff > 60)).collect())
    }

    #[test]
    fn a_label_is_as_wide_as_it_says_and_stays_in_its_room() {
        for percent in [100, 150, 200] {
            let scaled = |v: u32| (v * u32::from(percent) / 100) as usize;
            for text in ["Ayarlar ve görünüm", "Настройки", "WolfOS 12:45", "Ağaç"] {
                let (wide, ink) = label(text, 400, false, percent);
                let wide = wide.unwrap();
                assert!(!ink.is_empty() && ink[0] >= scaled(9) && ink[ink.len() - 1] <= scaled(11 + wide), "{text} {percent}");
                assert!(ink[ink.len() - 1] + 4 * usize::from(percent) / 100 >= scaled(10 + wide), "{text} {percent}");
                assert!(label(text, 400, true, percent).1.len() >= ink.len());
                // Less room than it takes: it ends in dots, inside of it.
                let (cut, ink) = label(text, 30, false, percent);
                assert!(cut.unwrap() <= 30, "{text}: {cut:?}");
                assert!(ink[ink.len() - 1] <= scaled(41), "{text} {percent}");
            }
        }
        assert_eq!(label("", 100, false, 100), (Some(0), vec![]));
    }

    #[test]
    fn a_label_leaves_what_needs_a_line_to_the_line() {
        for text in ["שלום", "क्षत्रिय", "a\u{301}", "ok 👩‍🚀"] {
            assert_eq!(label(text, 100, false, 100), (None, vec![]), "{text}");
        }
    }
}
