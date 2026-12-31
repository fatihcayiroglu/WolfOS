//! Letters for Windows programs: the fonts WolfOS starts with (ADR-0517), read
//! and drawn as the desktop draws them (ADR-0447).
//!
//! WolfOS has one family. Whatever a program asks for it gets in that, upright
//! or slanted, thin or made bold, and in cells of one width if it asked for
//! those. A character comes from the first font that has it, one after the other:
//! scripts whose letters change with their neighbours are not joined.

use alloc::{collections::BTreeMap, rc::Rc, vec, vec::Vec};
use wolfos_model::fit::{self, Fit};
pub use wolfos_model::font::Pen;
use wolfos_model::font::{Data, Filler, Font, Scale, cells};

use crate::global::Global;

/// How letters look, whatever they say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Look {
    /// Pixels to an em.
    pub em: u16,
    pub bold: bool,
    pub slanted: bool,
    /// Every character in a cell of one width.
    pub fixed: bool,
}

/// How much of each pixel a letter covers, from the place it is written at.
#[derive(Debug, Default)]
pub struct Letter {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub mask: Vec<u8>,
}

struct Fonts {
    /// Where the fonts are in the collection; none until asked.
    places: Option<Vec<u32>>,
    /// What characters they have, and whole once drawn from.
    maps: BTreeMap<usize, Option<Font<'static>>>,
    whole: BTreeMap<usize, Option<Font<'static>>>,
    found: BTreeMap<char, (usize, u16)>,
    letters: BTreeMap<(Look, char), Rc<Letter>>,
    bytes: usize,
}
static FONTS: Global<Fonts> = Global::new(Fonts {
    places: None,
    maps: BTreeMap::new(),
    whole: BTreeMap::new(),
    found: BTreeMap::new(),
    letters: BTreeMap::new(),
    bytes: 0,
});
/// Letters are kept until they take this much.
const KEPT: usize = 2 << 20;
/// Units to an em of all of them.
const UNITS: i32 = 256;

fn read(offset: usize, bytes: usize) -> Option<Vec<u8>> {
    let mut all = Vec::new();
    all.try_reserve_exact(bytes).ok()?;
    all.resize(bytes, 0);
    let mut at = 0;
    while at < bytes {
        match wolfos::fonts((offset + at) as u64, &mut all[at..]) {
            Ok(0) | Err(_) => return None,
            Ok(n) => at += n,
        }
    }
    Some(all)
}

/// A font out of the collection as a file of its own, which stays: only which
/// characters it has, or all that drawing needs.
fn single(at: usize, whole: bool) -> Option<Font<'static>> {
    let head = read(at, 12)?;
    let count = usize::from(Data(&head).u16(4)?).min(32);
    let directory = read(at + 12, 16 * count)?;
    let mut file = head;
    file.extend(&directory);
    for n in 0..count {
        let record = Data(&directory).from(16 * n)?;
        let (from, bytes) = (record.u32(8)? as usize, record.u32(12)? as usize);
        let wanted = match &record.0[..4] {
            b"head" | b"hhea" | b"maxp" | b"cmap" => true,
            b"hmtx" | b"loca" | b"glyf" => whole,
            _ => false,
        };
        let to = file.len() as u32;
        let bytes = if wanted { bytes } else { 0 };
        file.extend(read(from, bytes)?);
        file[12 + 16 * n + 8..][..4].copy_from_slice(&to.to_be_bytes());
        file[12 + 16 * n + 12..][..4].copy_from_slice(&(bytes as u32).to_be_bytes());
    }
    Font::new(file.leak(), 0)
}

impl Fonts {
    fn place(&mut self, n: usize) -> Option<usize> {
        let places = self.places.get_or_insert_with(|| {
            let all = || {
                let head = read(0, 12)?;
                let count = Data(&head).u32(8).filter(|_| &head[..4] == b"ttcf")?.min(64) as usize;
                let list = read(12, 4 * count)?;
                Some((0..count).filter_map(|n| Data(&list).u32(4 * n)).collect())
            };
            all().unwrap_or_default()
        });
        places.get(n).map(|&at| at as usize)
    }
    /// The first font with a character, and its glyph; the box that stands for
    /// what is not known if there is none.
    fn find(&mut self, ch: char) -> (usize, u16) {
        if let Some(&found) = self.found.get(&ch) {
            return found;
        }
        let mut found = (0, 0);
        let mut n = 0;
        while let Some(at) = self.place(n) {
            let font = self.maps.entry(n).or_insert_with(|| single(at, false));
            if let Some(glyph) = font.as_ref().and_then(|font| font.glyph(ch)) {
                found = (n, glyph);
                break;
            }
            n += 1;
        }
        self.found.insert(ch, found);
        found
    }
    fn font(&mut self, n: usize) -> Option<Font<'static>> {
        let at = self.place(n)?;
        *self.whole.entry(n).or_insert_with(|| single(at, true))
    }
    fn advance(&mut self, look: Look, ch: char) -> i32 {
        if look.fixed {
            return cell(look);
        }
        let (n, glyph) = self.find(ch);
        // Without fonts everything is as wide as a figure.
        let units = self.font(n).map_or(UNITS * 57 / 100, |font| i32::from(font.advance(glyph)));
        match (units * i32::from(look.em) + UNITS / 2) / UNITS {
            0 if units == 0 => 0,
            wide => wide.max(1) + i32::from(look.bold && units != 0) * thick(look),
        }
    }
    fn letter(&mut self, look: Look, ch: char) -> Rc<Letter> {
        if let Some(letter) = self.letters.get(&(look, ch)) {
            return letter.clone();
        }
        let (n, glyph) = self.find(ch);
        let letter = Rc::new(self.font(n).and_then(|font| draw(&font, glyph, look)).unwrap_or_default());
        if self.bytes > KEPT {
            self.letters.clear();
            self.bytes = 0;
        }
        self.bytes += letter.mask.len() + 64;
        self.letters.insert((look, ch), letter.clone());
        letter
    }
}

/// How wide a cell of a font of one width is.
fn cell(look: Look) -> i32 {
    (i32::from(look.em) * 11 / 20).max(1)
}
/// How much wider bold strokes are.
fn thick(look: Look) -> i32 {
    (i32::from(look.em) / 18).max(1)
}

/// Every height moves a point to the right by a fifth.
struct Slanted<'a>(Filler<'a>);
const fn slant((x, y): (i32, i32)) -> (i32, i32) {
    (x + y.div_euclid(5), y)
}
impl Pen for Slanted<'_> {
    fn begin(&mut self, to: (i32, i32)) {
        self.0.begin(slant(to));
    }
    fn line(&mut self, to: (i32, i32)) {
        self.0.line(slant(to));
    }
    fn curve(&mut self, by: (i32, i32), to: (i32, i32)) {
        self.0.curve(slant(by), slant(to));
    }
}

fn draw(font: &Font<'_>, glyph: u16, look: Look) -> Option<Letter> {
    let em = u32::from(look.em);
    let per = u32::from(font.units);
    let natural = i32::from(font.advance(glyph)) * em as i32 / per as i32;
    // What is wider than its cell is made narrower.
    let across = if look.fixed && natural > cell(look) { em * cell(look) as u32 / natural as u32 } else { em };
    let fits = if look.slanted { fit::DOWN } else { fit::DOWN | fit::ACROSS };
    let scale = Scale { across: across.max(1), down: em, per, shift: 0, fit: fits };
    let mut bounds = font.bounds(glyph)?;
    if look.slanted {
        bounds[0] = slant((bounds[0].into(), bounds[1].into())).0 as i16;
        bounds[2] = slant((bounds[2].into(), bounds[3].into())).0 as i16;
    }
    let fit = Fit::new(font, glyph, scale);
    let area = fit.pixels(bounds);
    let (left, top, width, height) = area;
    if width > 4096 || height > 4096 {
        return None;
    }
    let mut room = vec![0; cells(width, height)];
    let mut filler = Filler::new(&mut room, area, fit)?;
    if look.slanted {
        let mut slanted = Slanted(filler);
        font.draw(glyph, &mut slanted)?;
        filler = slanted.0;
    } else {
        font.draw(glyph, &mut filler)?;
    }
    let mut mask = vec![0; width as usize * height as usize];
    filler.finish(&mut mask);
    let mut letter = Letter { left, top, width: width as i32, mask };
    if look.bold {
        let by = thick(look) as usize;
        let (was, now) = (width as usize, width as usize + by);
        let mut wide = vec![0; now * height as usize];
        for (from, to) in letter.mask.chunks_exact(was).zip(wide.chunks_exact_mut(now)) {
            for (n, out) in to.iter_mut().enumerate() {
                let covers = from[n.saturating_sub(by).min(was)..(n + 1).min(was)].iter().max();
                *out = covers.copied().unwrap_or(0);
            }
        }
        letter = Letter { width: now as i32, mask: wide, ..letter };
    }
    if look.fixed {
        letter.left += (cell(look) - natural.min(cell(look))) / 2;
    }
    Some(letter)
}

/// The way of a letter in 65536ths of a pixel.
struct Way<'a, P> {
    to: &'a mut P,
    look: Look,
    /// Pixels to an em along each way, units to one, and how far it is moved.
    across: i64,
    units: i64,
    by: i32,
}
impl<P> Way<'_, P> {
    fn point(&self, at: (i32, i32)) -> (i32, i32) {
        let (x, y) = if self.look.slanted { slant(at) } else { at };
        let one = |n: i32, em: i64| ((i64::from(n) * em * 65536 + self.units / 2).div_euclid(self.units)) as i32;
        (one(x, self.across) + self.by, one(y, self.look.em.into()))
    }
}
impl<P: Pen> Pen for Way<'_, P> {
    fn begin(&mut self, to: (i32, i32)) {
        self.to.begin(self.point(to));
    }
    fn line(&mut self, to: (i32, i32)) {
        self.to.line(self.point(to));
    }
    fn curve(&mut self, by: (i32, i32), to: (i32, i32)) {
        self.to.curve(self.point(by), self.point(to));
    }
}
/// A letter's outline in 65536ths of a pixel, as large as it looks, but not fitted to pixels. A bold one
/// is there three times, each a bit further.
pub fn outline(look: Look, ch: char, to: &mut impl Pen) {
    let (font, glyph) = {
        let mut fonts = FONTS.get();
        let (n, glyph) = fonts.find(ch);
        let Some(font) = fonts.font(n) else { return };
        (font, glyph)
    };
    let em = i32::from(look.em);
    let natural = i32::from(font.advance(glyph)) * em / i32::from(font.units);
    let across = if look.fixed && natural > cell(look) { em * cell(look) / natural } else { em };
    let room = if look.fixed { (cell(look) - natural.min(cell(look))) / 2 } else { 0 };
    let bold = i32::from(look.em) * 65536 / 18;
    for part in 0..if look.bold { 3 } else { 1 } {
        let mut way = Way { to, look, across: across.into(), units: i64::from(font.units), by: (room << 16) + bold * part / 2 };
        if font.draw(glyph, &mut way).is_none() {
            return;
        }
    }
}

pub fn advance(look: Look, ch: char) -> i32 {
    // Marks and what only steers the text take no room.
    if (ch < ' ') || matches!(ch, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}') {
        return 0;
    }
    FONTS.get().advance(look, ch)
}
pub fn letter(look: Look, ch: char) -> Rc<Letter> {
    FONTS.get().letter(look, ch)
}
/// How far a line reaches above and below where its letters stand.
pub fn height(look: Look) -> (i32, i32) {
    let em = i32::from(look.em);
    ((em * 93 + 50) / 100, (em * 24 + 50) / 100)
}
/// Pixels to an em for a line of `height`.
pub fn em_for_line(height: i32) -> i32 {
    (1..=height).rev().find(|&em| {
        let (up, down) = self::height(Look { em: em.min(i32::from(u16::MAX)) as u16, ..Look::default() });
        up + down <= height
    }).unwrap_or(1)
}
/// How wide small letters are on average, and the widest one is.
pub fn widths(look: Look) -> (i32, i32) {
    if look.fixed {
        return (cell(look), cell(look));
    }
    let letters = || ('A'..='Z').chain('a'..='z');
    ((letters().map(|ch| advance(look, ch)).sum::<i32>() / 26 + 1) / 2, advance(look, 'W').max(advance(look, '@')))
}
