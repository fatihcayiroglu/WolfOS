//! Letters: the fonts WolfOS starts with (ADR-0517), as paths and as how much of
//! each pixel they cover.
//!
//! There is one family. Bold is made by a line around the letters, slanted by
//! leaning them, and one width for all by putting each in a cell. A character
//! comes from the first font that has it; scripts whose letters change with
//! their neighbours are not joined.

use alloc::{collections::BTreeMap, rc::Rc, string::String, vec, vec::Vec};

use wolfos_model::{font::{Data, Font, Pen}, unicode_text::{Clusters, decompose, is_mark, nfc}};

use crate::{
    paint::{Area, Mask, cover},
    path::{Join, Path, Stroke},
    shape::{Matrix, Point},
};

/// How letters look, whatever they say.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look {
    pub em: f64,
    pub bold: bool,
    pub slanted: bool,
    /// Every character in a cell of one width.
    pub fixed: bool,
}
/// How far letters reach up and down from the line they stand on, in ems.
pub const ASCENT: f64 = 0.96;
pub const DESCENT: f64 = 0.26;
/// How high capitals and small letters are.
pub const CAPITAL: f64 = 0.714;
pub const SMALL: f64 = 0.536;
const CELL: f64 = 0.6;
const LEAN: f64 = 0.21;
/// How much wider bold is, in ems, and how thick the line that makes it.
const WIDER: f64 = 0.03;
const THICKER: f64 = 0.045;

/// Which font of the collection, and which of its glyphs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Glyph {
    pub font: u16,
    pub glyph: u16,
}
impl Glyph {
    /// As Core Text has room for it: 16 bits. Those of the first font are
    /// themselves; others are numbered as they are first met.
    pub const FIRST_FONT: u16 = 0;
}

/// Reads a part of the collection; false if it is not there.
pub type Read = fn(u64, &mut [u8]) -> bool;

type Mark = (Glyph, u64, u8, u8);

pub struct Fonts {
    read: Read,
    /// Where the fonts are in the collection; none until asked.
    places: Option<Vec<u32>>,
    /// Which characters they have, and whole once drawn from.
    maps: BTreeMap<u16, Option<Font<'static>>>,
    whole: BTreeMap<u16, Option<Font<'static>>>,
    found: BTreeMap<char, Glyph>,
    outlines: BTreeMap<Glyph, Rc<Path>>,
    masks: BTreeMap<Mark, Rc<Mask>>,
    held: usize,
    /// Glyphs of other fonts than the first, in the order they were met.
    others: Vec<Glyph>,
    numbers: BTreeMap<Glyph, usize>,
}
/// Masks are kept until they take this much.
const KEPT: usize = 2 << 20;

impl Fonts {
    pub const fn new(read: Read) -> Self {
        Self {
            read,
            places: None,
            maps: BTreeMap::new(),
            whole: BTreeMap::new(),
            found: BTreeMap::new(),
            outlines: BTreeMap::new(),
            masks: BTreeMap::new(),
            held: 0,
            others: Vec::new(),
            numbers: BTreeMap::new(),
        }
    }
    fn bytes(&self, at: usize, count: usize) -> Option<Vec<u8>> {
        let mut all = Vec::new();
        all.try_reserve_exact(count).ok()?;
        all.resize(count, 0);
        (self.read)(at as u64, &mut all).then_some(all)
    }
    /// A font out of the collection as a file of its own, which stays: only
    /// which characters it has, or all that drawing needs.
    fn single(&self, at: usize, whole: bool) -> Option<Font<'static>> {
        let mut file = self.bytes(at, 12)?;
        let count = usize::from(Data(&file).u16(4)?).min(32);
        let list = self.bytes(at + 12, 16 * count)?;
        file.extend(&list);
        for n in 0..count {
            let record = Data(&list).from(16 * n)?;
            let wanted = match &record.0[..4] {
                b"head" | b"hhea" | b"maxp" | b"cmap" => true,
                b"hmtx" | b"loca" | b"glyf" => whole,
                _ => false,
            };
            let to = file.len() as u32;
            let size = if wanted { record.u32(12)? } else { 0 };
            if size != 0 {
                file.extend(self.bytes(record.u32(8)? as usize, size as usize)?);
            }
            file[12 + 16 * n + 8..][..4].copy_from_slice(&to.to_be_bytes());
            file[12 + 16 * n + 12..][..4].copy_from_slice(&size.to_be_bytes());
        }
        Font::new(file.leak(), 0)
    }
    fn place(&mut self, n: u16) -> Option<usize> {
        if self.places.is_none() {
            let all = || {
                let head = self.bytes(0, 12)?;
                let count = Data(&head).u32(8).filter(|_| &head[..4] == b"ttcf")?.min(64) as usize;
                let list = self.bytes(12, 4 * count)?;
                Some((0..count).filter_map(|n| Data(&list).u32(4 * n)).collect())
            };
            self.places = Some(all().unwrap_or_default());
        }
        self.places.as_ref()?.get(usize::from(n)).map(|&at| at as usize)
    }
    fn font(&mut self, n: u16) -> Option<Font<'static>> {
        if let Some(known) = self.whole.get(&n) {
            return *known;
        }
        let font = self.place(n).and_then(|at| self.single(at, true));
        self.whole.insert(n, font);
        font
    }
    /// The first font with a character, and its glyph; the box that stands for
    /// what is not known if there is none.
    pub fn find(&mut self, ch: char) -> Glyph {
        if let Some(&found) = self.found.get(&ch) {
            return found;
        }
        let found = self.seek(ch).unwrap_or_default();
        self.found.insert(ch, found);
        found
    }
    /// Whether any font has it. That is not kept, so all there are may be asked for.
    pub fn has(&mut self, ch: char) -> bool {
        self.seek(ch).is_some_and(|glyph| glyph != Glyph::default())
    }
    fn seek(&mut self, ch: char) -> Option<Glyph> {
        let mut n = 0;
        while let Some(at) = self.place(n) {
            if !self.maps.contains_key(&n) {
                let map = self.single(at, false);
                self.maps.insert(n, map);
            }
            if let Some(glyph) = self.maps[&n].and_then(|font| font.glyph(ch)) {
                return Some(Glyph { font: n, glyph });
            }
            n += 1;
        }
        None
    }
    /// One number for a glyph, whichever font it is of.
    pub fn number(&mut self, glyph: Glyph) -> u16 {
        const OTHERS: usize = 0x8000;
        if glyph.font == Glyph::FIRST_FONT {
            return glyph.glyph;
        }
        let others = &mut self.others;
        let at = *self.numbers.entry(glyph).or_insert_with(|| {
            others.push(glyph);
            others.len() - 1
        });
        if at < OTHERS { (OTHERS + at) as u16 } else { 0 }
    }
    pub fn numbered(&self, number: u16) -> Glyph {
        match number.checked_sub(0x8000) {
            None => Glyph { font: Glyph::FIRST_FONT, glyph: number },
            Some(at) => self.others.get(usize::from(at)).copied().unwrap_or_default(),
        }
    }
    /// How far the next letter is from this one.
    pub fn advance(&mut self, glyph: Glyph, look: Look) -> f64 {
        if look.fixed {
            return CELL * look.em;
        }
        self.wide(glyph, look.bold) * look.em
    }
    fn wide(&mut self, glyph: Glyph, bold: bool) -> f64 {
        // Without fonts everything is as wide as a figure.
        let own = self.font(glyph.font).map_or(0.57, |font| f64::from(font.advance(glyph.glyph)) / f64::from(font.units));
        if bold && own > 0. { own + WIDER } else { own }
    }
    /// Its outline, an em being 1, from the lower left on.
    fn outline(&mut self, glyph: Glyph) -> Rc<Path> {
        if let Some(known) = self.outlines.get(&glyph) {
            return known.clone();
        }
        let mut pen = Drawn { path: Path::default(), by: 1. };
        if let Some(font) = self.font(glyph.font) {
            pen.by = 1. / f64::from(font.units);
            if font.draw(glyph.glyph, &mut pen).is_none() {
                pen.path = Path::default();
            }
            pen.path.close();
        }
        let path = Rc::new(pen.path);
        self.outlines.insert(glyph, path.clone());
        path
    }
    /// Its outline as it looks, from the place it stands at.
    pub fn shape(&mut self, glyph: Glyph, look: Look) -> Path {
        let outline = self.outline(glyph);
        let mut path = (*outline).clone();
        if look.bold && !path.is_empty() {
            // A font's outlines go around the other way than a line's: both
            // together would be nothing where they meet.
            let mut both = Path::default();
            for run in path.runs(0.002) {
                for (n, p) in run.points.iter().rev().enumerate() {
                    if n == 0 { both.go(p.x, p.y) } else { both.line(p.x, p.y) }
                }
                both.close();
            }
            both.add(&path.stroked(&Stroke { width: THICKER, join: Join::Round, ..Stroke::default() }, 0.002), &Matrix::SAME);
            path = both.moved(&Matrix::move_by(WIDER / 2., 0.));
        }
        let mut by = Matrix::SAME;
        if look.fixed {
            let wide = self.wide(glyph, look.bold);
            // What does not fit becomes narrower, the rest is put in the middle.
            let shrink = if wide > CELL { CELL / wide } else { 1. };
            by = Matrix { a: shrink, tx: (CELL - wide * shrink) / 2., ..by };
        }
        if look.slanted {
            by = by.then(&Matrix { c: LEAN, ..Matrix::SAME });
        }
        path.moved(&by.then(&Matrix::scale(look.em, look.em)))
    }
    /// How much of each pixel it covers where rows go down, from the place it
    /// stands at, which is `quarter` quarters of a pixel right of a whole one.
    pub fn mask(&mut self, glyph: Glyph, look: Look, quarter: u8) -> Rc<Mask> {
        let mark = (glyph, look.em.to_bits(), u8::from(look.bold) | u8::from(look.slanted) << 1 | u8::from(look.fixed) << 2, quarter);
        if let Some(known) = self.masks.get(&mark) {
            return known.clone();
        }
        let path = self.shape(glyph, look).moved(&Matrix { d: -1., tx: f64::from(quarter) / 4., ..Matrix::SAME });
        let mask = Rc::new(cover(&path, false, Area::new(-4096, -4096, 4096, 4096)));
        self.held += mask.covers.len() + 64;
        if self.held > KEPT {
            self.masks.clear();
            self.held = mask.covers.len() + 64;
        }
        self.masks.insert(mark, mask.clone());
        mask
    }
    /// The table of the first font by its name, as a file of its own would have it
    /// for letters that look so.
    pub fn table_as(&mut self, look: Look, name: [u8; 4]) -> Option<Vec<u8>> {
        let mut table = self.table(Glyph::FIRST_FONT, name)?;
        dress(&mut table, name, look);
        Some(table)
    }
    /// The table of a font by its name, as the file has it.
    fn table(&mut self, font: u16, name: [u8; 4]) -> Option<Vec<u8>> {
        let at = self.place(font)?;
        let count = usize::from(Data(&self.bytes(at, 12)?).u16(4)?).min(32);
        let list = self.bytes(at + 12, 16 * count)?;
        let record = list.chunks_exact(16).find(|record| record[..4] == name)?;
        self.bytes(Data(record).u32(8)? as usize, Data(record).u32(12)? as usize)
    }
}

/// Say in a font's table that it is bold, slanted or of one width, or none of it.
fn dress(table: &mut [u8], name: [u8; 4], look: Look) {
    let mut put = |at: usize, bytes: &[u8]| {
        if let Some(to) = table.get_mut(at..at + bytes.len()) {
            to.copy_from_slice(bytes);
        }
    };
    let (bold, slanted) = (u16::from(look.bold), u16::from(look.slanted));
    match &name {
        b"OS/2" => {
            put(4, &(400 + 300 * bold).to_be_bytes());
            put(62, &(slanted | bold << 5 | u16::from(bold | slanted == 0) << 6).to_be_bytes());
        }
        b"head" => put(44, &(bold | slanted << 1).to_be_bytes()),
        b"post" => {
            // In 65536th parts of a degree.
            put(4, &(-12i32 * 65536 * i32::from(slanted)).to_be_bytes());
            put(12, &u32::from(look.fixed).to_be_bytes());
        }
        _ => {}
    }
}

struct Drawn {
    path: Path,
    by: f64,
}
impl Drawn {
    fn at(&self, (x, y): (i32, i32)) -> Point {
        Point { x: f64::from(x) * self.by, y: f64::from(y) * self.by }
    }
}
impl Pen for Drawn {
    fn begin(&mut self, to: (i32, i32)) {
        self.path.close();
        let to = self.at(to);
        self.path.go(to.x, to.y);
    }
    fn line(&mut self, to: (i32, i32)) {
        let to = self.at(to);
        self.path.line(to.x, to.y);
    }
    fn curve(&mut self, by: (i32, i32), to: (i32, i32)) {
        self.path.bow(self.at(by), self.at(to));
    }
}

/// Letters of a text, with where each begins and how many of its units it is.
pub fn characters(units: &[u16]) -> Vec<(usize, usize, char)> {
    let mut at = 0;
    let mut all = vec![];
    for one in char::decode_utf16(units.iter().copied()) {
        let ch = one.unwrap_or(char::REPLACEMENT_CHARACTER);
        all.push((at, ch.len_utf16(), ch));
        at += ch.len_utf16();
    }
    all
}

/// Where the letters begin, as people see letters (UAX #29), from a place before `at`
/// where one begins whatever came before: between two characters of plain English.
fn begins(units: &[u16], at: usize) -> impl Iterator<Item = usize> {
    let plain = |n: usize| (0x20..0x7f).contains(&units[n]);
    let from = (1..at.min(units.len())).rev().find(|&n| plain(n) && plain(n - 1)).unwrap_or(0);
    let mut clusters = Clusters::new();
    let mut place = from;
    char::decode_utf16(units[from..].iter().copied()).filter_map(move |one| {
        let ch = one.unwrap_or(char::REPLACEMENT_CHARACTER);
        let here = place;
        place += ch.len_utf16();
        clusters.begins(ch).then_some(here)
    }).chain([units.len()])
}
/// Where the letter ends that `at` is in; None at the end.
pub fn letter_after(units: &[u16], at: usize) -> Option<usize> {
    if at >= units.len() { None } else { begins(units, at).find(|&n| n > at) }
}
/// Where the last letter before `at` begins; None at the begin.
pub fn letter_before(units: &[u16], at: usize) -> Option<usize> {
    begins(units, at).take_while(|&n| n < at).last()
}

/// Whether it only comes with the letter before it.
pub fn joins(ch: char) -> bool {
    is_mark(ch)
}
/// Whether several stand for the same.
pub fn has_parts(ch: char) -> bool {
    normal(ch.encode_utf8(&mut [0; 4]), false).chars().ne([ch])
}

/// Characters that are only there for what older sets of letters had, and what stands for
/// the same: one in each line, first the character (made by `build_unicode_tables.py` from
/// Unicode 15.1.0, under the Unicode License).
static ALIKE: &str = include_str!("alike.txt");
/// A text without those: a wide `Ａ` is an `A`, and `ﬁ` two letters.
pub fn plain(text: &str) -> String {
    if text.is_ascii() {
        return text.into();
    }
    let all: BTreeMap<char, &str> = ALIKE.lines().filter_map(|line| Some((line.chars().next()?, line))).collect();
    let mut text: String = text.into();
    // What stands for one may have others in it, at most a few times.
    for _ in 0..4 {
        let mut new = String::new();
        let mut changed = false;
        for letter in normal(&text, false).chars() {
            match all.get(&letter) {
                Some(line) => {
                    new.push_str(&line[letter.len_utf8()..]);
                    changed = true;
                }
                None => new.push(letter),
            }
        }
        text = new;
        if !changed {
            break;
        }
    }
    text
}
/// A text with each letter and its marks as few characters (`whole`) or as many as they
/// can canonically be: Unicode's forms C and D.
pub fn normal(text: &str, whole: bool) -> String {
    // Taken apart and joined again none is longer than three times what it was.
    let mut room = vec![0; text.len() * 3];
    let Some(joined) = nfc(text, &mut room) else { return text.into() };
    if whole {
        return joined.into();
    }
    let mut all = String::new();
    for letter in joined.chars() {
        let (mut first, mut marks) = (letter, Vec::new());
        while let Some((before, mark)) = decompose(first) {
            first = before;
            marks.extend(mark);
        }
        all.push(first);
        all.extend(marks.into_iter().rev());
    }
    all
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    static FILE: &[u8] = include_bytes!("../../../boot/wolf-fonts.ttc");
    fn read(at: u64, to: &mut [u8]) -> bool {
        let Some(from) = FILE.get(at as usize..).and_then(|rest| rest.get(..to.len())) else { return false };
        to.copy_from_slice(from);
        true
    }
    pub fn fonts() -> Fonts {
        Fonts::new(read)
    }

    #[test]
    fn texts_that_mean_the_same_become_the_same() {
        assert_eq!(normal("e\u{301}g\u{306}", true), "éğ");
        assert_eq!(normal("éğ", false), "e\u{301}g\u{306}");
        // Two marks, whose order is not that of the text.
        assert_eq!(normal("ệ", false), "e\u{323}\u{302}");
        assert_eq!(normal("각", false), "\u{1100}\u{1161}\u{11a8}");
        assert_eq!(normal(&plain("Ｗｏｌｆ ﬁle ²"), true), "Wolf file 2");
        assert_eq!(normal(&plain("ﾊﾟ"), true), "パ");
        assert_eq!(ALIKE.lines().count(), 3796);
        assert!(ALIKE.lines().all(|line| line.chars().count() > 1));
    }

    #[test]
    fn letters_have_a_width_and_a_form() {
        let mut fonts = fonts();
        let plain = Look { em: 20., ..Look::default() };
        let (i, w) = (fonts.find('i'), fonts.find('W'));
        assert!(fonts.advance(i, plain) < fonts.advance(w, plain));
        let bounds = fonts.shape(w, plain).bounds().unwrap();
        assert!(bounds.at.y.abs() < 0.5 && (bounds.top() - CAPITAL * 20.).abs() < 1., "{bounds:?}");
        let bold = Look { bold: true, ..plain };
        let covered = |fonts: &mut Fonts, look| fonts.mask(w, look, 0).covers.iter().map(|&n| u32::from(n)).sum::<u32>();
        assert!(covered(&mut fonts, bold) > covered(&mut fonts, plain) * 5 / 4);
        let fixed = Look { fixed: true, ..plain };
        assert_eq!(fonts.advance(i, fixed), fonts.advance(w, fixed));
        let bounds = fonts.shape(w, fixed).bounds().unwrap();
        assert!(bounds.at.x > -1. && bounds.right() < 13., "{bounds:?}");
        assert!(fonts.shape(i, Look { slanted: true, ..plain }).bounds().unwrap().right() > fonts.shape(i, plain).bounds().unwrap().right());
    }

    #[test]
    fn what_the_first_font_lacks_comes_from_another() {
        let mut fonts = fonts();
        let (a, wolf) = (fonts.find('a'), fonts.find('狼'));
        assert_eq!(a.font, 0);
        assert_ne!(wolf.font, 0);
        assert!(!fonts.shape(wolf, Look { em: 16., ..Look::default() }).is_empty());
        let (one, two) = (fonts.number(a), fonts.number(wolf));
        assert_eq!((fonts.numbered(one), fonts.numbered(two)), (a, wolf));
        assert_eq!(fonts.numbered(0xffff), Glyph::default());
        assert_eq!((fonts.number(wolf), fonts.others.len()), (two, 1));
        // To ask for all of them leaves nothing behind.
        let known = fonts.found.len();
        assert!((0..0x10000).filter_map(char::from_u32).filter(|&ch| fonts.has(ch)).count() > 20_000);
        assert!(fonts.has('狼') && !fonts.has('\u{e123}'));
        assert_eq!((fonts.found.len(), fonts.others.len()), (known, 1));
    }

    #[test]
    fn without_fonts_nothing_is_drawn_and_nothing_ends() {
        let mut fonts = Fonts::new(|_, _| false);
        let a = fonts.find('a');
        let look = Look { em: 10., bold: true, slanted: true, fixed: false };
        assert!(fonts.shape(a, look).is_empty());
        assert!(fonts.mask(a, look, 1).area.is_empty());
        assert!(fonts.advance(a, look) > 0.);
        assert!(fonts.table_as(look, *b"head").is_none());
    }

    #[test]
    fn tables_say_how_letters_look() {
        let (mut os2, mut head, mut post) = ([9u8; 96], [9u8; 54], [9u8; 32]);
        let look = Look { em: 1., bold: true, slanted: true, fixed: true };
        for (table, name) in [(&mut os2[..], *b"OS/2"), (&mut head, *b"head"), (&mut post, *b"post")] {
            dress(table, name, look);
        }
        assert_eq!((&os2[3..7], &os2[61..65], &head[43..47]), (&[9, 2, 188, 9][..], &[9, 0, 33, 9][..], &[9, 0, 3, 9][..]));
        assert_eq!((&post[4..8], &post[12..16]), (&[0xff, 0xf4, 0, 0][..], &[0, 0, 0, 1][..]));
        dress(&mut os2, *b"OS/2", Look::default());
        assert_eq!((&os2[4..6], &os2[62..64]), (&[1, 144][..], &[0, 64][..]));
        // One that is too short stays.
        dress(&mut os2[..5], *b"OS/2", look);
        assert_eq!(os2[4], 1);
    }

    #[test]
    fn letters_end_where_people_see_them_end() {
        let ends = |text: &str| {
            let units: Vec<u16> = text.encode_utf16().collect();
            let after: Vec<usize> = core::iter::successors(letter_after(&units, 0), |&at| letter_after(&units, at)).collect();
            let mut before: Vec<usize> = core::iter::successors(letter_before(&units, units.len()), |&at| letter_before(&units, at)).collect();
            // The same places are found from the end.
            before.reverse();
            assert_eq!(before[1..], after[..after.len() - 1], "{text:?}");
            after
        };
        assert_eq!(ends("wolf"), [1, 2, 3, 4]);
        assert_eq!(ends("a\r\nb"), [1, 3, 4]);
        // An accent of its own, a family joined to one, two flags, and a syllable in parts.
        assert_eq!(ends("we\u{301}n"), [1, 3, 4]);
        assert_eq!(ends("ab👩\u{200d}👧🏽c"), [1, 2, 9, 10]);
        assert_eq!(ends("🇹🇷🇩🇪"), [4, 8]);
        assert_eq!(ends("\u{1112}\u{1161}\u{11ab}x"), [3, 4]);
        let units: Vec<u16> = "we\u{301}n".encode_utf16().collect();
        // From within one, and where there is none.
        assert_eq!((letter_after(&units, 2), letter_before(&units, 2), letter_after(&units, 4), letter_before(&units, 0)), (Some(3), Some(1), None, None));
        assert_eq!((letter_after(&[], 0), letter_before(&[], 0)), (None, None));
    }

    #[test]
    fn half_of_a_letter_is_one_that_is_not_known() {
        assert_eq!(characters(&[0x41, 0xd800, 0xd83d, 0xdc3a]), [(0, 1, 'A'), (1, 1, '\u{fffd}'), (2, 2, '🐺')]);
    }
}
