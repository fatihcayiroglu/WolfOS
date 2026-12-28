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

/// Characters as wide as an ideograph: wide and fullwidth ones of UAX #11.
pub fn is_wide(ch: char) -> bool {
    ch >= '\u{1100}' && run(&tables::WIDE, ch) != 0
}

/// Characters without a place of their own: marks above, below and around
/// the character before them, joiners, the later parts of a Hangul syllable,
/// and the marks that say which way text runs, which are not followed.
fn zero(ch: char) -> bool {
    if ch < '\u{300}' {
        return ch == '\u{ad}';
    }
    let stands = match indic(ch) {
        // Vowels that stand beside their consonant take room.
        (_, 1 | 2 | 3 | 4 | 8..=14) => true,
        _ => {
            use crate::syllables::class;
            matches!(script(ch), Script::Sinhala | Script::Khmer | Script::Myanmar | Script::Tibetan)
                && (matches!(in_syllable(ch), class::V_PRE | class::SM) || in_syllable(ch) == class::V[3])
        }
    };
    crate::ot_layout::ignorable(ch as u32)
        || matches!(ch as u32, 0x1160..=0x11ff | 0xd7b0..=0xd7fb)
        || is_mark(ch) && !stands
}

/// Cells one character takes: 0, 1 or 2 (ADR-0338).
pub fn width(ch: char) -> usize {
    if ch < '\u{300}' && ch != '\u{ad}' { 1 } else if zero(ch) { 0 } else if is_wide(ch) { 2 } else { 1 }
}

/// Characters of a cluster that are kept; more change nothing.
pub const CLUSTER: usize = 12;

/// Cells a grapheme cluster takes (ADR-0449): two for an East Asian one or
/// one with more than one letter in it, one for the rest, and none for what
/// shows nothing.
pub fn cluster_width(cluster: impl IntoIterator<Item = char>) -> usize {
    let mut cluster = cluster.into_iter().take(CLUSTER);
    let Some(first) = cluster.next() else { return 0 };
    cluster.fold(width(first), |cells, ch| wider(cells, first, ch))
}

/// The cells of a cluster that begins with `first` and took `cells`, with `ch`
/// after it: a symbol asked for as an emoji (U+FE0F) is as wide as one.
pub fn wider(cells: usize, first: char, ch: char) -> usize {
    if ch == '\u{fe0f}' && first >= '\u{2000}' && run(&tables::GRAPHEME, first) & 0x1f == class::PICTOGRAPH { 2 } else { (cells + width(ch)).min(2) }
}

/// Cells `text` takes, cluster by cluster.
pub fn text_width(text: &str) -> usize {
    let (mut clusters, mut sum, mut cluster, mut count, mut first) = (Clusters::new(), 0, 0, 0, ' ');
    for ch in text.chars() {
        if clusters.begins(ch) {
            sum += cluster;
            (cluster, count, first) = (width(ch), 1, ch);
        } else if count < CLUSTER {
            cluster = wider(cluster, first, ch);
            count += 1;
        }
    }
    sum + cluster
}

/// The one character a cluster is equivalent to, if there is one.
pub fn composed(cluster: &[char]) -> Option<char> {
    let (&first, marks) = cluster.split_first()?;
    marks.iter().try_fold(first, |ch, &mark| compose(ch, mark))
}

/// How much of `text`, in whole clusters, `room` cells hold: bytes, and
/// the cells those take.
pub fn fit(text: &str, room: usize) -> (usize, usize) {
    let (mut at, mut used) = (0, 0);
    while at < text.len() {
        let end = next_cluster(text, at);
        let cells = cluster_width(text[at..end].chars());
        if used + cells > room {
            break;
        }
        (at, used) = (end, used + cells);
    }
    (at, used)
}

/// `bytes` as text to show on one line: what is no text, and characters
/// that would act on the terminal or on the order of what is around them,
/// become U+FFFD; a tab becomes a blank.
pub fn shown(bytes: &[u8]) -> impl Iterator<Item = char> {
    bytes.utf8_chunks().flat_map(|chunk| {
        let bad = (!chunk.invalid().is_empty()).then_some('\u{fffd}');
        chunk.valid().chars().map(|ch| match ch {
            '\t' => ' ',
            _ if acts(ch) => '\u{fffd}',
            _ => ch,
        }).chain(bad)
    })
}

/// Whether a character shows nothing but changes what is around it:
/// controls, line and paragraph ends, and the marks that turn text's
/// direction around, with which a name can look like another.
pub const fn acts(ch: char) -> bool {
    matches!(ch, '\0'..='\x1f' | '\x7f'..='\u{9f}' | '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}')
}

/// Whether a character may belong to the one before it, whatever that is.
pub fn may_join(ch: char) -> bool {
    ch >= '\u{300}' && run(&tables::GRAPHEME, ch) != 0
}

/// Whether Unicode has a character there, and not for private use.
pub fn assigned(ch: char) -> bool {
    run(&tables::ASSIGNED, ch) != 0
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
    let low = u16::try_from(c).ok().and_then(|c| {
        let at = tables::DECOMPOSE.binary_search_by_key(&c, |&(c, _, _)| c).ok()?;
        let (_, a, b) = tables::DECOMPOSE[at];
        Some((u32::from(a), u32::from(b)))
    });
    let (a, b) = low.or_else(|| {
        let at = tables::DECOMPOSE_HIGH.binary_search_by_key(&c, |&(c, _, _)| c).ok()?;
        let (_, a, b) = tables::DECOMPOSE_HIGH[at];
        Some((a, b))
    })?;
    Some((char::from_u32(a)?, char::from_u32(b).filter(|&b| b != '\0')))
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
    let (Ok(a), Ok(b)) = (u16::try_from(a), u16::try_from(b)) else {
        let at = tables::COMPOSE_HIGH.binary_search_by_key(&(a, b), |&(a, b, _)| (a, b)).ok()?;
        return char::from_u32(tables::COMPOSE_HIGH[at].2);
    };
    let at = tables::COMPOSE.binary_search_by_key(&(a, b), |&(a, b, _)| (a, b)).ok()?;
    char::from_u32(tables::COMPOSE[at].2.into())
}

/// The most characters between two that nothing before can join, taken
/// apart, in text [`nfc`] takes: Unicode's stream-safe text has 30 marks.
const SEGMENT: usize = 64;

/// `text` in Normalization Form C (UAX 15), in which text that means the
/// same is the same bytes. None if `out` has no room for it, or if more
/// marks are on one character than any writing has.
pub fn nfc<'o>(text: &str, out: &'o mut [u8]) -> Option<&'o str> {
    let mut len = 0;
    let mut put = |chars: &[char]| {
        for &ch in chars {
            len += ch.encode_utf8(out.get_mut(len..len + ch.len_utf8())?).len();
        }
        Some(())
    };
    // One starter, which may still join the next, and the marks after it.
    let mut segment = ['\0'; SEGMENT];
    let mut held = 0;
    for ch in text.chars() {
        // Taken apart from the end: at most four steps.
        let mut parts = ['\0'; 8];
        let mut from = parts.len() - 1;
        parts[from] = ch;
        while let Some((first, second)) = decompose(parts[from]) {
            match second {
                Some(second) => {
                    parts[from] = second;
                    from = from.checked_sub(1)?;
                    parts[from] = first;
                }
                None => parts[from] = first,
            }
        }
        for &part in &parts[from..] {
            if combining_class(part) == 0 && held > 0 {
                let whole = join(&mut segment[..held]);
                held = whole;
                // A starter can join the one before with nothing between.
                if whole == 1 && let Some(both) = compose(segment[0], part) {
                    segment[0] = both;
                    continue;
                }
                put(&segment[..whole])?;
                held = 0;
            }
            *segment.get_mut(held)? = part;
            held += 1;
        }
    }
    let whole = join(&mut segment[..held]);
    put(&segment[..whole])?;
    core::str::from_utf8(&out[..len]).ok()
}

/// Put the marks after a starter in order and join those it can take: how
/// many characters are left.
fn join(segment: &mut [char]) -> usize {
    let starts = segment.first().is_some_and(|&ch| combining_class(ch) == 0);
    // Marks of one class stay in their order.
    let marks = usize::from(starts);
    for end in marks + 1..segment.len() {
        for at in (marks + 1..=end).rev() {
            if combining_class(segment[at - 1]) <= combining_class(segment[at]) {
                break;
            }
            segment.swap(at - 1, at);
        }
    }
    if !starts {
        return segment.len();
    }
    let (mut kept, mut last) = (1, 0);
    for at in 1..segment.len() {
        let class = combining_class(segment[at]);
        if class > last && let Some(both) = compose(segment[0], segment[at]) {
            segment[0] = both;
            continue;
        }
        last = class;
        segment[kept] = segment[at];
        kept += 1;
    }
    kept
}

/// Whether a file's or folder's name can be this text, whatever its length:
/// it is in Normalization Form C, all of it is assigned, nothing in it
/// [acts](acts), and it begins with a character of its own.
pub fn may_name(name: &str) -> bool {
    if name.bytes().all(|b| (b' '..=b'~').contains(&b)) {
        return !name.is_empty() && !name.contains('/');
    }
    let mut room = [0; 4 * SEGMENT];
    !name.contains('/')
        && !name.chars().next().is_none_or(|ch| is_mark(ch) || matches!(ch, '\u{200c}' | '\u{200d}'))
        && name.chars().all(|ch| ch != '\u{fffd}' && !acts(ch) && assigned(ch))
        && nfc(name, &mut room) == Some(name)
}

/// Whether `text` contains `wanted`, whatever the case of their letters:
/// the way people look for names, so Turkish ı and İ are found as i.
pub fn contains(text: &str, wanted: &str) -> bool {
    fn folded(text: &str) -> impl Iterator<Item = char> + Clone {
        text.chars().flat_map(char::to_lowercase).filter(|&ch| ch != '\u{307}').map(|ch| match ch {
            'ı' => 'i',
            'ς' => 'σ',
            ch => ch,
        })
    }
    let mut rest = folded(text);
    loop {
        let (mut here, mut all) = (rest.clone(), true);
        for ch in folded(wanted) {
            if here.next() != Some(ch) {
                all = false;
                break;
            }
        }
        if all || rest.next().is_none() {
            return all;
        }
    }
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

/// What a character is in a syllable of the scripts of [`crate::syllables`].
pub fn in_syllable(ch: char) -> u8 {
    run(&tables::SYLLABLE, ch)
}

/// Scripts there are.
pub const SCRIPTS: usize = 32;

/// Scripts with a font here; the rest are `Unknown`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Script {
    Common, Inherited, Unknown, Latin, Greek, Cyrillic, Hebrew, Arabic, Devanagari, Bengali, Gurmukhi, Gujarati,
    Oriya, Tamil, Telugu, Kannada, Malayalam, Thai, Lao, Armenian, Georgian, Han, Hiragana, Katakana, Hangul,
    Bopomofo, Sinhala, Khmer, Myanmar, Tibetan, Syriac, Mongolian,
}

pub fn script(ch: char) -> Script {
    use Script::*;
    const ALL: [Script; SCRIPTS] = [
        Common, Inherited, Unknown, Latin, Greek, Cyrillic, Hebrew, Arabic, Devanagari, Bengali, Gurmukhi, Gujarati,
        Oriya, Tamil, Telugu, Kannada, Malayalam, Thai, Lao, Armenian, Georgian, Han, Hiragana, Katakana, Hangul,
        Bopomofo, Sinhala, Khmer, Myanmar, Tibetan, Syriac, Mongolian,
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

    #[test]
    fn letters_marks_and_wide_characters_take_their_cells() {
        for ch in ['a', 'ş', 'İ', 'Ж', 'Ω', '€', '½', ' ', '~', 'ש', 'ب', 'क', '\u{ff61}', '\u{303f}', '\u{1f650}', '\u{2e7f}'] {
            assert_eq!(width(ch), 1, "{ch}");
        }
        for ch in ['\u{301}', '\u{327}', '\u{20d7}', '\u{fe20}', '\u{3099}', '\u{5b8}', '\u{64b}', '\u{94d}', '\u{e49}', '\u{200d}', '\u{202e}', '\u{fe0f}', '\u{1161}'] {
            assert_eq!(width(ch), 0, "{ch:?}");
        }
        for ch in ['漢', 'あ', '한', '。', 'Ａ', '😀', '\u{3000}', '\u{20000}', '\u{1112}'] {
            assert_eq!(width(ch), 2, "{ch}");
        }
        // Every one EastAsianWidth.txt has, some of them easily missed, and
        // pictographs among them that are narrow until asked for.
        assert_eq!((0..0x11_0000).filter_map(char::from_u32).filter(|&ch| is_wide(ch)).count(), 182_521);
        for (ch, cells) in [('⌚', 2), ('⭐', 2), ('\u{1f680}', 2), ('\u{17000}', 2), ('︵', 2), ('\u{a960}', 2), ('\u{1f321}', 1), ('㉈', 1), ('⚠', 1), ('䷀', 1)] {
            assert_eq!(width(ch), cells, "{ch}");
        }
        for (text, cells) in [("⚠\u{fe0f}", 2), ("⚠\u{fe0e}", 1), ("⌚\u{fe0e}", 2), ("a\u{fe0f}", 1), ("漢\u{fe00}", 2), ("a⚠\u{fe0f}b", 4)] {
            assert_eq!(text_width(text), cells, "{text}");
        }
        for (text, cells) in [("क", 1), ("कि", 2), ("क्षि", 2), ("कु", 1), ("👩\u{200d}👩\u{200d}👧", 2), ("🇹🇷", 2), ("ᄒ\u{1161}\u{11ab}", 2),
            ("نّ", 1), ("e\u{301}\u{323}", 1), ("\u{200f}", 0)]
        {
            assert_eq!((cluster_width(text.chars()), text_width(text)), (cells, cells), "{text}");
        }
        assert_eq!(text_width("a漢b नमस्ते שָׁלוֹם"), 4 + 1 + 4 + 1 + 4);
        assert_eq!(text_width(""), 0);
        assert_eq!((fit("a漢b", 2), fit("a漢b", 3), fit("ab", 9), fit("कि", 1)), ((1, 1), (4, 3), (2, 2), (0, 0)));
        let line: String = shown("a\tb\u{202e}c\x1b\u{85}é漢\u{200d}".as_bytes()).collect();
        assert_eq!(line, "a b\u{fffd}c\u{fffd}\u{fffd}é漢\u{200d}");
        assert_eq!(shown(b"\xffx\xe6\xbc").collect::<String>(), "\u{fffd}x\u{fffd}");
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
    fn every_case_of_the_normalization_test_passes() {
        let (mut cases, mut alone) = (0, vec![]);
        let mut out = [0; 256];
        let mut same = |text: &str, want: &str| {
            let got = nfc(text, &mut out);
            assert_eq!(got, Some(want), "{text:?} {got:x?}");
        };
        for line in crate::bidi::tests::unzipped(include_bytes!("../tests/NormalizationTest.txt.gz")).lines() {
            let line = line.split('#').next().unwrap();
            let columns: Vec<String> = line.split(';').map(|column| {
                column.split_whitespace().filter_map(|c| char::from_u32(u32::from_str_radix(c, 16).ok()?)).collect()
            }).collect();
            let [source, c, d, kc, kd, ..] = &columns[..] else { continue };
            for text in [source, c, d] { same(text, c); }
            for text in [kc, kd] { same(text, kc); }
            alone.extend(source.chars().next().filter(|_| source.chars().count() == 1));
            cases += 1;
        }
        assert_eq!(cases, 19_074);
        // Any other character is what it was.
        alone.sort();
        for ch in ('\0'..=char::MAX).filter(|ch| alone.binary_search(ch).is_err()) {
            same(ch.encode_utf8(&mut [0; 4]), ch.encode_utf8(&mut [0; 4]));
        }
    }

    #[test]
    fn names_are_one_spelling_and_hide_nothing() {
        for name in ["notes.txt", "ölçüm raporu", "日本語", "Ελληνικά", "مرحبا.txt", "हिन्दी", "한글", "می\u{200c}خواهم", "a b", "naïve"] {
            assert!(may_name(name), "{name}");
        }
        for name in ["", "a/b", "a\0", "a\n", "e\u{301}", "\u{301}a", "a\u{202e}txt", "\u{200b}\u{feff}", "\u{378}", "\u{e000}", "\u{fffd}", "\u{212b}", "a\u{85}", "x/é"] {
            assert!(!may_name(name), "{name:?}");
        }
        // More marks than a character can carry are refused, not cut.
        let tall = format!("a{}", "\u{316}".repeat(80));
        assert!(!may_name(&tall) && nfc(&tall, &mut [0; 512]).is_none() && nfc("abc", &mut [0; 2]).is_none());
    }

    #[test]
    fn names_are_found_in_any_case() {
        for (name, wanted) in [("Notes.TXT", "notes.txt"), ("İstanbul", "istanbul"), ("ISPARTA", "ısparta"), ("Σίσυφος", "ΣΊΣΥΦΟΣ"), ("Привет", "ПРИ"), ("日本語", "本"), ("x", ""), ("", "")] {
            assert!(contains(name, wanted), "{name} {wanted}");
        }
        assert!(!contains("notes", "notez") && !contains("", "a") && !contains("ab", "abc"));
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
