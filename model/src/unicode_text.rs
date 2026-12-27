//! What text is made of (ADR-0447): the properties of its characters, where
//! a person sees one character end and the next begin (UAX #29), and the
//! classes shaping and ordering work with.

use crate::unicode_tables as tables;

/// The value of the run `ch` is in.
fn run(table: &[u32], ch: char) -> u8 {
    let at = table.partition_point(|&entry| entry >> 8 <= ch as u32);
    // Every table has a run from U+0000.
    table[at.saturating_sub(1)] as u8
}

/// Grapheme cluster break classes, as the tables number them.
mod class {
    pub const CR: u8 = 1;
    pub const LF: u8 = 2;
    pub const CONTROL: u8 = 3;
    pub const EXTEND: u8 = 4;
    pub const ZWJ: u8 = 5;
    pub const REGIONAL: u8 = 6;
    pub const PREPEND: u8 = 7;
    pub const SPACING: u8 = 8;
    pub const L: u8 = 9;
    pub const V: u8 = 10;
    pub const T: u8 = 11;
    pub const LV: u8 = 12;
    pub const LVT: u8 = 13;
    pub const PICTOGRAPH: u8 = 14;
    /// Parts of a conjunct, above the class.
    pub const PART: u8 = 0x60;
    pub const LINKER: u8 = 0x20;
    pub const CONSONANT: u8 = 0x40;
}

/// Finds the ends of grapheme clusters, a character at a time.
#[derive(Clone, Copy, Debug, Default)]
pub struct Clusters {
    before: Option<u8>,
    /// Regional indicators in a row before the next character.
    flags: bool,
    /// A pictograph and its extensions; then a joiner after them.
    pictograph: (bool, bool),
    /// A conjunct's consonant; then a linker after it.
    conjunct: (bool, bool),
}

impl Clusters {
    pub fn new() -> Self {
        Self::default()
    }

    /// Take the next character: whether a cluster begins with it.
    pub fn begins(&mut self, ch: char) -> bool {
        use class::*;
        // Printable ASCII and what follows it is most of all text.
        if (' '..='~').contains(&ch) && self.before.is_none_or(|b| b & !PART == 0) {
            *self = Self { before: Some(0), ..Self::default() };
            return true;
        }
        let entry = run(&tables::GRAPHEME, ch);
        let (now, part) = (entry & !PART, entry & PART);
        let joined = match (self.before, now) {
            (None, _) => false,
            (Some(CR), LF) => true,
            (Some(CR | LF | CONTROL), _) | (_, CR | LF | CONTROL) => false,
            (Some(L), L | V | LV | LVT) | (Some(LV | V), V | T) | (Some(LVT | T), T) => true,
            (_, EXTEND | ZWJ | SPACING) | (Some(PREPEND), _) => true,
            (Some(ZWJ), PICTOGRAPH) if self.pictograph.1 => true,
            (Some(REGIONAL), REGIONAL) => self.flags,
            _ => part == CONSONANT && self.conjunct.1,
        };
        self.flags = now == REGIONAL && !(joined && self.flags);
        self.pictograph = match now {
            PICTOGRAPH => (true, false),
            EXTEND => (self.pictograph.0, false),
            ZWJ => (self.pictograph.0, self.pictograph.0),
            _ => (false, false),
        };
        self.conjunct = match part {
            CONSONANT => (true, false),
            LINKER => (self.conjunct.0, self.conjunct.0),
            0 => (false, false),
            _ => self.conjunct,
        };
        self.before = Some(now);
        !joined
    }
}

/// The byte after the cluster that begins at `at`.
pub fn next_cluster(text: &str, at: usize) -> usize {
    let mut clusters = Clusters::new();
    let Some(rest) = text.get(at..) else { return text.len() };
    rest.char_indices().find(|&(n, ch)| clusters.begins(ch) && n != 0).map_or(text.len(), |(n, _)| at + n)
}

/// The byte the cluster before `at` begins at.
pub fn previous_cluster(text: &str, at: usize) -> usize {
    let Some(before) = text.get(..at) else { return 0 };
    // From a place where one begins whatever came before: after a line, or
    // the text's start.
    let from = before.trim_end_matches(['\r', '\n']).rfind('\n').map_or(0, |n| n + 1);
    let mut clusters = Clusters::new();
    before[from..].char_indices().filter(|&(_, ch)| clusters.begins(ch)).last().map_or(0, |(n, _)| from + n)
}

/// Whether a character is a mark, which belongs to the one before it.
pub fn is_mark(ch: char) -> bool {
    ch >= '\u{300}' && run(&tables::MARK, ch) != 0
}

/// Its canonical combining class.
pub fn combining_class(ch: char) -> u8 {
    if ch < '\u{300}' { 0 } else { run(&tables::COMBINING, ch) }
}

const SYLLABLES: u32 = 0xac00;

/// What a character canonically is, one step apart: two characters, or
/// another and nothing.
pub fn decompose(ch: char) -> Option<(char, Option<char>)> {
    if ch < '\u{c0}' {
        return None;
    }
    let c = ch as u32;
    if let n @ 0..11172 = c.wrapping_sub(SYLLABLES) {
        // Hangul syllables are counted, not listed.
        return Some(match n % 28 {
            0 => (char::from_u32(0x1100 + n / 588)?, char::from_u32(0x1161 + n % 588 / 28)),
            t => (char::from_u32(c - t)?, char::from_u32(0x11a7 + t)),
        });
    }
    let c = u16::try_from(c).ok()?;
    let at = tables::DECOMPOSE.binary_search_by_key(&c, |&(c, _, _)| c).ok()?;
    let (_, a, b) = tables::DECOMPOSE[at];
    Some((char::from_u32(a.into())?, char::from_u32(b.into()).filter(|&b| b != '\0')))
}

/// The one character `first` and `second` are canonically the same as.
pub fn compose(first: char, second: char) -> Option<char> {
    let (a, b) = (first as u32, second as u32);
    if let (l @ 0..19, v @ 0..21) = (a.wrapping_sub(0x1100), b.wrapping_sub(0x1161)) {
        return char::from_u32(SYLLABLES + (l * 21 + v) * 28);
    }
    if let (lv @ 0..11172, t @ 1..28) = (a.wrapping_sub(SYLLABLES), b.wrapping_sub(0x11a7)) && lv % 28 == 0 {
        return char::from_u32(a + t);
    }
    let (a, b) = (u16::try_from(a).ok()?, u16::try_from(b).ok()?);
    let at = tables::COMPOSE.binary_search_by_key(&(a, b), |&(a, b, _)| (a, b)).ok()?;
    char::from_u32(tables::COMPOSE[at].2.into())
}

/// The character that looks like `ch` from the other side.
pub fn mirrored(ch: char) -> Option<char> {
    let c = u16::try_from(ch as u32).ok()?;
    let at = tables::MIRROR.binary_search_by_key(&c, |&(c, _)| c).ok()?;
    char::from_u32(tables::MIRROR[at].1.into())
}

/// How an Arabic, Syriac or similar letter joins its neighbours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Joining {
    None,
    /// To the letter before it only.
    Right,
    Dual,
    /// Joins, without a shape of its own that changes.
    Causing,
    Left,
    /// Not there, as far as joining goes.
    Transparent,
}

pub fn joining(ch: char) -> Joining {
    match run(&tables::JOINING, ch) {
        1 => Joining::Right,
        2 => Joining::Dual,
        3 => Joining::Causing,
        4 => Joining::Left,
        5 => Joining::Transparent,
        _ => Joining::None,
    }
}

/// Scripts with a font here; the rest are `Unknown`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Script {
    Common, Inherited, Unknown, Latin, Greek, Cyrillic, Hebrew, Arabic, Devanagari, Bengali, Gurmukhi, Gujarati,
    Oriya, Tamil, Telugu, Kannada, Malayalam, Thai, Lao, Armenian, Georgian, Han, Hiragana, Katakana, Hangul,
    Bopomofo,
}

pub fn script(ch: char) -> Script {
    use Script::*;
    const ALL: [Script; 26] = [
        Common, Inherited, Unknown, Latin, Greek, Cyrillic, Hebrew, Arabic, Devanagari, Bengali, Gurmukhi, Gujarati,
        Oriya, Tamil, Telugu, Kannada, Malayalam, Thai, Lao, Armenian, Georgian, Han, Hiragana, Katakana, Hangul,
        Bopomofo,
    ];
    ALL.get(usize::from(run(&tables::SCRIPT, ch))).copied().unwrap_or(Unknown)
}

/// The class of a character in the bidirectional algorithm, as
/// [`crate::bidi`] numbers them.
pub fn bidi_class(ch: char) -> u8 {
    run(&tables::BIDI, ch)
}

/// The bracket a character is: the other of its pair, and whether it opens.
/// The two angle brackets that are canonically the same count as one.
pub fn bracket(ch: char) -> Option<(char, bool)> {
    let c = u16::try_from(ch as u32).ok()?;
    let at = tables::BRACKETS.binary_search_by_key(&c, |&(c, _, _)| c).ok()?;
    let (_, other, opens) = tables::BRACKETS[at];
    Some((char::from_u32(other.into())?, opens))
}

/// Indic syllabic and positional category, as the tables number them.
pub fn indic(ch: char) -> (u8, u8) {
    let entry = (ch as usize).checked_sub(0x900).and_then(|n| tables::INDIC.get(n)).copied().unwrap_or(0);
    ((entry >> 8) as u8, entry as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clusters(text: &str) -> Vec<&str> {
        let (mut at, mut out) = (0, vec![]);
        while at < text.len() {
            let next = next_cluster(text, at);
            assert_eq!(previous_cluster(text, next), at, "{text:?}");
            out.push(&text[at..next]);
            at = next;
        }
        out
    }

    #[test]
    fn what_a_person_sees_as_one_character_stays_whole() {
        for all in [
            &["a", "b", " ", "é", "e\u{301}\u{323}", "x"][..],
            &["한", "ᄒ\u{1161}\u{11ab}", "국"],
            &["🇹🇷", "🇩🇪", "🇫"],
            &["👩\u{200d}👩\u{200d}👧", "👍🏽", "❤\u{fe0f}"],
            &["क्षि", "त्र", "न", "ाि"][..3],
            &["ש\u{5c1}\u{5b8}", "ל", "ו\u{5b9}", "ם"],
            &["\r\n", "\n", "\t", "a"],
            &["ก\u{e33}", "น\u{e49}"],
        ] {
            assert_eq!(clusters(&all.concat()), all);
        }
        assert_eq!(next_cluster("a", 5), 1);
        assert_eq!(previous_cluster("a", 5), 0);
        assert_eq!(previous_cluster("", 0), 0);
    }

    /// The Unicode Consortium's own cases, where the build gives them.
    #[test]
    fn every_case_of_the_grapheme_break_test_passes() {
        let mut cases = 0;
        for line in include_str!("../tests/GraphemeBreakTest.txt").lines() {
            let line = line.split('#').next().unwrap().trim();
            if line.is_empty() {
                continue;
            }
            let want: Vec<String> = line.trim_matches(['÷', ' ']).split('÷')
                .map(|part| part.split('×').map(|c| char::from_u32(u32::from_str_radix(c.trim(), 16).unwrap()).unwrap()).collect())
                .collect();
            assert_eq!(clusters(&want.concat()), want, "{line}");
            cases += 1;
        }
        assert_eq!(cases, 1187);
    }

    #[test]
    fn properties_are_the_databases() {
        assert_eq!((combining_class('\u{301}'), combining_class('a'), combining_class('\u{94d}')), (230, 0, 9));
        assert_eq!((compose('e', '\u{301}'), compose('ا', '\u{653}'), compose('a', 'b')), (Some('é'), Some('آ'), None));
        assert_eq!((decompose('é'), decompose('\u{212b}'), decompose('\u{958}'), decompose('a')),
            (Some(('e', Some('\u{301}'))), Some(('\u{c5}', None)), Some(('क', Some('\u{93c}'))), None));
        for ch in ['가', '각', '한', '힣'] {
            let (a, b) = decompose(ch).unwrap();
            assert_eq!(compose(a, b.unwrap()), Some(ch));
        }
        assert_eq!(compose('क', '\u{93c}'), None, "never made again");
        assert_eq!((mirrored('('), mirrored('»'), mirrored('a')), (Some(')'), Some('«'), None));
        assert_eq!((joining('ب'), joining('ا'), joining('\u{64b}'), joining('a')), (Joining::Dual, Joining::Right, Joining::Transparent, Joining::None));
        assert_eq!((script('ب'), script('漢'), script('क'), script(' '), script('\u{301}')),
            (Script::Arabic, Script::Han, Script::Devanagari, Script::Common, Script::Inherited));
        assert_eq!((bracket('['), bracket(']'), bracket('<')), (Some((']', true)), Some(('[', false)), None));
        assert_eq!((indic('\u{94d}'), indic('\u{93f}'), indic('a')), ((5, 0x6), (7, 2), (0, 0)));
        assert!(is_mark('\u{301}') && is_mark('\u{93f}') && !is_mark('a') && !is_mark('क'));
        assert_eq!(run(&tables::GRAPHEME, char::MAX), 0);
    }
}
