//! From characters to glyphs and their places (ADR-0448), for a run of one
//! script and direction in one font: composition, joined Arabic letters,
//! Indic, Khmer, Myanmar and Tibetan syllables put in order, Thai and Lao vowels, and the font's own
//! substitutions and positions.
//!
//! What it gives is what HarfBuzz gives, which made the vectors the tests
//! compare it with.

use crate::font::Font;
use crate::ot_layout::{BASE, Features, Glyph, Layout, MARK, Rules, Run, ignorable, settle};
use crate::syllables::{self, BROKEN, Matcher, OTHER, WHOLE, Way, longest};
use crate::unicode_text::{Joining, Script, combining_class, compose, decompose, indic, is_mark, joining, mirrored};

/// Bits of glyph masks.
const GLOBAL: u32 = 1;
const RPHF: u32 = 1 << 1;
const PREF: u32 = 1 << 2;
const BLWF: u32 = 1 << 3;
const ABVF: u32 = 1 << 4;
const HALF: u32 = 1 << 5;
const PSTF: u32 = 1 << 6;
const INIT: u32 = 1 << 7;
const ISOL: u32 = 1 << 8;
const FINA: u32 = 1 << 9;
const MEDI: u32 = 1 << 10;
// Forms of the Syriac alaph.
const FIN2: u32 = 1 << 11;
const FIN3: u32 = 1 << 12;
const MED2: u32 = 1 << 13;
const FORMS: u32 = ISOL | FINA | MEDI | INIT | FIN2 | FIN3 | MED2;
/// What follows a Khmer subscript ro.
const CFAR: u32 = 1 << 14;

const PLAIN: Rules = Rules { manual_zwnj: false, manual_zwj: false, syllables: false };
const MANUAL_ZWJ: Rules = Rules { manual_zwnj: false, manual_zwj: true, syllables: false };
const SYLLABLE: Rules = Rules { manual_zwnj: false, manual_zwj: false, syllables: true };
const JOINERS: Rules = Rules { manual_zwnj: true, manual_zwj: true, syllables: false };
const MANUAL: Rules = Rules { manual_zwnj: true, manual_zwj: true, syllables: true };

/// Whether a script's letters need more than their own glyphs side by side.
pub fn complex(script: Script) -> bool {
    use Script::*;
    matches!(script, Hebrew | Arabic | Devanagari | Bengali | Gurmukhi | Gujarati | Oriya | Tamil | Telugu | Kannada | Malayalam | Thai | Lao
        | Sinhala | Khmer | Myanmar | Tibetan | Syriac | Mongolian)
}

/// Shape `text`, in the order it is read, into `run`: its glyphs from left to
/// right. False if it does not fit, with nothing in `run`.
pub fn shape(font: &Font<'_>, text: &[char], script: Script, right: bool, run: &mut Run) -> bool {
    run.clear();
    let indic = Config::of(script);
    let way = Way::of(script);
    if !characters(font, text, script, indic.is_some() || way.is_some(), right, run) {
        run.clear();
        return false;
    }
    let gsub = Layout::substitutions(font);
    for glyph in run.iter_mut() {
        glyph.mask = GLOBAL;
        // Where the font does not say what a glyph is.
        let ch = char::from_u32(glyph.ch).unwrap_or(' ');
        glyph.class = if is_mark(ch) && !ignorable(glyph.ch) { MARK } else { BASE };
        gsub.classify(glyph);
    }
    if matches!(script, Script::Arabic | Script::Syriac | Script::Mongolian) {
        join(run);
    }
    if let Some(way) = way {
        syllables::divide(way, run);
    }
    if let Some(config) = &indic {
        categories(config, script, run);
        syllables(run);
    }
    if let Some((features, tag)) = gsub.features(tags(script)) {
        match way {
            Some(way) => by_syllables(font, &gsub, features, way, script, run),
            None => substitute(font, &gsub, features, tag, script, indic.as_ref(), right, run),
        }
    }
    for glyph in run.iter_mut() {
        let stands = glyph.class != MARK || matches!(way, None | Some(Way::Khmer));
        glyph.advance = if stands { font.advance(glyph.glyph) as i16 } else { 0 };
    }
    let gpos = Layout::positions(font);
    if let Some((features, _)) = gpos.features(tags(script)) {
        const ALL: &[(&[u8; 4], u32, Rules)] = &[
            (b"abvm", GLOBAL, PLAIN), (b"blwm", GLOBAL, PLAIN), (b"mark", GLOBAL, JOINERS), (b"mkmk", GLOBAL, JOINERS),
            (b"curs", GLOBAL, PLAIN), (b"dist", GLOBAL, PLAIN), (b"kern", GLOBAL, PLAIN),
        ];
        gpos.apply(features, ALL, right, run);
    }
    for glyph in run.iter_mut() {
        if glyph.class == MARK && indic.is_none() && way.is_none() || ignorable(glyph.ch) && !glyph.substituted {
            glyph.advance = 0;
        }
    }
    settle(run, right);
    let mut at = 0;
    while at < run.len() {
        if ignorable(run[at].ch) && !run[at].substituted { run.remove(at) } else { at += 1 }
    }
    if right {
        run.reverse();
    }
    true
}

/// A script's names in a font, the newest first.
fn tags(script: Script) -> &'static [&'static [u8; 4]] {
    use Script::*;
    match script {
        Latin => &[b"latn"],
        Greek => &[b"grek"],
        Cyrillic => &[b"cyrl"],
        Hebrew => &[b"hebr"],
        Arabic => &[b"arab"],
        Devanagari => &[b"dev3", b"dev2", b"deva"],
        Bengali => &[b"bng3", b"bng2", b"beng"],
        Gurmukhi => &[b"gur3", b"gur2", b"guru"],
        Gujarati => &[b"gjr3", b"gjr2", b"gujr"],
        Oriya => &[b"ory3", b"ory2", b"orya"],
        Tamil => &[b"tml3", b"tml2", b"taml"],
        Telugu => &[b"tel3", b"tel2", b"telu"],
        Kannada => &[b"knd3", b"knd2", b"knda"],
        Malayalam => &[b"mlm3", b"mlm2", b"mlym"],
        Thai => &[b"thai"],
        Lao => &[b"lao "],
        Armenian => &[b"armn"],
        Georgian => &[b"geor"],
        Han => &[b"hani"],
        Hiragana | Katakana => &[b"kana"],
        Hangul => &[b"hang"],
        Bopomofo => &[b"bopo"],
        Sinhala => &[b"sinh"],
        Khmer => &[b"khmr"],
        Myanmar => &[b"mym2"],
        Tibetan => &[b"tibt"],
        Syriac => &[b"syrc"],
        Mongolian => &[b"mong"],
        Common | Inherited | Unknown => &[],
    }
}

/// The combining class marks are ordered by: Hebrew and Arabic ones as their
/// fonts expect them, not as the canonical order has them.
fn order(ch: u32) -> u8 {
    // The Tibetan tsa-phru comes before what is below, the padma gdan last.
    match ch {
        0xf39 => return 127,
        0xfc6 => return 254,
        _ => {}
    }
    const HEBREW: [u8; 17] = [22, 15, 16, 17, 23, 18, 19, 20, 21, 14, 24, 12, 25, 13, 10, 11, 26];
    match char::from_u32(ch).map_or(0, combining_class) {
        class @ 10..=26 => HEBREW[usize::from(class) - 10],
        class @ 27..=32 => class + 1,
        33 => 27,
        84 => 4,
        91 => 5,
        103 => 3,
        130 => 132,
        132 => 131,
        class => class,
    }
}

/// The variation selectors, which ask for another look of the one before.
fn selector(ch: char) -> bool {
    matches!(ch, '\u{180b}'..='\u{180d}' | '\u{180f}' | '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}')
}

/// Whether text ends in a letter that `next` makes look like another one,
/// which has a character of its own: a dotted circle comes between, so that
/// two texts that differ don't look alike.
fn alike(before: &[char], next: char) -> bool {
    let Some((&last, before)) = before.split_last() else { return false };
    match last {
        '\u{905}' => matches!(next, '\u{93a}' | '\u{93b}' | '\u{93e}' | '\u{945}' | '\u{946}' | '\u{949}'..='\u{94c}' | '\u{94f}' | '\u{956}' | '\u{957}'),
        '\u{906}' => matches!(next, '\u{93a}' | '\u{945}'..='\u{948}'),
        '\u{909}' => next == '\u{941}',
        '\u{90f}' => matches!(next, '\u{945}'..='\u{947}'),
        '\u{94d}' => next == '\u{907}' && before.last() == Some(&'\u{930}'),
        '\u{985}' => next == '\u{9be}',
        '\u{98b}' => next == '\u{9c3}',
        '\u{98c}' => next == '\u{9e2}',
        '\u{a05}' => matches!(next, '\u{a3e}' | '\u{a48}' | '\u{a4c}'),
        '\u{a72}' => matches!(next, '\u{a3f}' | '\u{a40}' | '\u{a47}'),
        '\u{a73}' => matches!(next, '\u{a41}' | '\u{a42}' | '\u{a4b}'),
        '\u{a85}' => matches!(next, '\u{abe}' | '\u{ac5}' | '\u{ac7}'..='\u{ac9}' | '\u{acb}' | '\u{acc}'),
        '\u{ac5}' => next == '\u{abe}',
        '\u{b05}' => next == '\u{b3e}',
        '\u{b0f}' | '\u{b13}' => next == '\u{b57}',
        '\u{b85}' => next == '\u{bc2}',
        '\u{c12}' => matches!(next, '\u{c4c}' | '\u{c55}'),
        '\u{c3f}' | '\u{c46}' | '\u{c4a}' => next == '\u{c55}',
        '\u{c89}' | '\u{c8b}' => next == '\u{cbe}',
        '\u{c92}' => next == '\u{ccc}',
        '\u{d85}' => matches!(next, '\u{dcf}'..='\u{dd1}'),
        '\u{d8b}' | '\u{d8f}' | '\u{d94}' => next == '\u{ddf}',
        '\u{d8d}' => next == '\u{dd8}',
        '\u{d91}' => matches!(next, '\u{dca}' | '\u{dd9}' | '\u{dda}' | '\u{ddc}'..='\u{dde}'),
        '\u{d07}' | '\u{d09}' => next == '\u{d57}',
        '\u{d0e}' => next == '\u{d46}',
        '\u{d12}' => matches!(next, '\u{d3e}' | '\u{d57}'),
        _ => false,
    }
}

/// Put the characters into the run, composed and in order, as glyphs.
fn characters(font: &Font<'_>, text: &[char], script: Script, indic: bool, right: bool, run: &mut Run) -> bool {
    let has = |ch: char| font.glyph(ch).is_some();
    let mut whole = false;
    for (at, &ch) in text.iter().enumerate() {
        if at == 0 || !is_mark(ch) {
            // A character with a selector after it, and its marks, are what
            // the font has for them, or nothing: they aren't taken apart.
            whole = text[at + 1..].iter().take_while(|&&next| is_mark(next)).any(|&next| selector(next));
        }
        let ch = if right { mirrored(ch).filter(|&other| has(other)).unwrap_or(ch) } else { ch };
        let glyph = |ch: char| Glyph { cluster: at as u16, ch: ch as u32, ..Glyph::default() };
        // Sara am is a ring, before any tone mark, and an aa.
        if matches!(ch, '\u{e33}' | '\u{eb3}') {
            let ring = ch as u32 + 0x1a;
            let mut to = run.len();
            while to > 0 && matches!(run[to - 1].ch & !0x80, 0xe31 | 0xe34..=0xe37 | 0xe3b | 0xe47..=0xe4e) {
                to -= 1;
            }
            let ring = Glyph { cluster: at as u16, ch: ring, ..Glyph::default() };
            if !run.insert(to, ring) || !run.push(Glyph { cluster: at as u16, ch: ch as u32 - 1, ..Glyph::default() }) {
                return false;
            }
            continue;
        }
        if indic && alike(&text[..at], ch) && !run.push(glyph('\u{25cc}')) {
            return false;
        }
        // As its parts, the first of which may have parts itself. Indic
        // vowels in two parts always are; others where the font lacks them, or
        // other marks may come between.
        let mut parts = [ch; 4];
        let mut count = 1;
        let marked = text.get(at + 1).is_some_and(|&next| is_mark(next));
        while count < parts.len() && !whole && (indic || marked || !has(parts[0])) {
            if indic && matches!(parts[0], '\u{931}' | '\u{9dc}' | '\u{9dd}' | '\u{b94}') {
                break;
            }
            let split = match parts[0] {
                // Khmer vowels around their consonant, which only its font
                // takes apart.
                '\u{17be}' | '\u{17bf}' | '\u{17c0}' | '\u{17c4}' | '\u{17c5}' if script == Script::Khmer => Some(('\u{17c1}', Some(parts[0]))),
                ch => decompose(ch),
            };
            let Some((first, second)) = split else { break };
            if !has(first) && decompose(first).is_none() || second.is_some_and(|second| !has(second)) {
                break;
            }
            if let Some(second) = second {
                parts.copy_within(0..count, 1);
                parts[1] = second;
                count += 1;
            }
            parts[0] = first;
        }
        for &part in &parts[..count] {
            if !run.push(glyph(part)) {
                return false;
            }
        }
    }
    // Marks after one another go by class.
    let mut from = 0;
    while from < run.len() {
        let count = run[from..].iter().take_while(|glyph| order(glyph.ch) != 0).count();
        if count > 1 && count <= 32 {
            let marks = &mut run[from..from + count];
            for n in 1..count {
                let mut at = n;
                while at > 0 && order(marks[at - 1].ch) > order(marks[at].ch) {
                    marks.swap(at - 1, at);
                    at -= 1;
                }
            }
            if script == Script::Arabic {
                arabic_marks(marks);
            }
        }
        from += count.max(1);
    }
    // What the font has composed goes back together.
    let (mut starter, mut at) = (0, 1);
    while at < run.len() {
        let (class, before) = (order(run[at].ch), order(run[at - 1].ch));
        let pair = (char::from_u32(run[starter].ch), char::from_u32(run[at].ch));
        let free = starter == at - 1 || before < class;
        if let (true, (Some(a), Some(b))) = (free, pair)
            && (is_mark(b) || script == Script::Hangul) && !(indic && is_mark(a))
            && let Some(whole) = compose(a, b).or((a == '\u{9af}' && b == '\u{9bc}').then_some('\u{9df}')).filter(|&whole| has(whole))
        {
            run[starter].ch = whole as u32;
            run.remove(at);
            continue;
        }
        if class == 0 {
            starter = at;
        }
        at += 1;
    }
    for glyph in run.iter_mut() {
        let ch = char::from_u32(glyph.ch).unwrap_or('\0');
        // A hyphen that does not break is one; blanks are blank.
        let other = match ch {
            '\u{2011}' => '\u{2010}',
            '\u{a0}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' => ' ',
            _ => ch,
        };
        glyph.glyph = font.glyph(ch).or_else(|| font.glyph(other)).unwrap_or(0);
    }
    true
}

/// Arabic hamzas and small letters above and below come before the other
/// marks (UTR #53).
fn arabic_marks(marks: &mut [Glyph]) {
    let first = |ch: u32| matches!(ch, 0x654 | 0x655 | 0x658 | 0x6dc | 0x6e3 | 0x6e7 | 0x6e8 | 0x8ca | 0x8cb | 0x8cd..=0x8cf | 0x8d3 | 0x8f3);
    let mut done = 0;
    for class in [220, 230] {
        let Some(from) = marks.iter().position(|glyph| order(glyph.ch) >= class).filter(|&n| order(marks[n].ch) == class) else { continue };
        let count = marks[from..].iter().take_while(|glyph| order(glyph.ch) == class && first(glyph.ch)).count();
        if from >= done {
            marks[done..from + count].rotate_right(count);
        }
        done += count;
    }
}

/// Which form each letter of a joined script has, by what is beside it: the
/// Syriac alaph has some of its own after letters that don't join, and after
/// a dalath or rish.
fn join(run: &mut Run) {
    // The form the letter before gets, this one's, and the state after it;
    // by the state before it and by what this one is.
    const STATES: [[(u32, u32, usize); 6]; 7] = [
        [(0, 0, 0), (0, ISOL, 2), (0, ISOL, 1), (0, ISOL, 2), (0, ISOL, 1), (0, ISOL, 6)],
        [(0, 0, 0), (0, ISOL, 2), (0, ISOL, 1), (0, ISOL, 2), (0, FIN2, 5), (0, ISOL, 6)],
        [(0, 0, 0), (0, ISOL, 2), (INIT, FINA, 1), (INIT, FINA, 3), (INIT, FINA, 4), (INIT, FINA, 6)],
        [(0, 0, 0), (0, ISOL, 2), (MEDI, FINA, 1), (MEDI, FINA, 3), (MEDI, FINA, 4), (MEDI, FINA, 6)],
        [(0, 0, 0), (0, ISOL, 2), (MED2, ISOL, 1), (MED2, ISOL, 2), (MED2, FIN2, 5), (MED2, ISOL, 6)],
        [(0, 0, 0), (0, ISOL, 2), (ISOL, ISOL, 1), (ISOL, ISOL, 2), (ISOL, FIN2, 5), (ISOL, ISOL, 6)],
        [(0, 0, 0), (0, ISOL, 2), (0, ISOL, 1), (0, ISOL, 2), (0, FIN3, 5), (0, ISOL, 6)],
    ];
    let (mut before, mut state) = (0, 0);
    for at in 0..run.len() {
        let what = match (run[at].ch, joining(char::from_u32(run[at].ch).unwrap_or(' '))) {
            (_, Joining::Transparent) => continue,
            (0x710, _) => 4,
            (0x715 | 0x716 | 0x72a | 0x72f, _) => 5,
            (_, Joining::None) => 0,
            (_, Joining::Left) => 1,
            (_, Joining::Right) => 2,
            (_, Joining::Dual | Joining::Causing) => 3,
        };
        let (earlier, this, next) = STATES[state][what];
        if earlier != 0 {
            run[before].mask = run[before].mask & !FORMS | earlier;
        }
        run[at].mask |= this;
        (before, state) = (at, next);
    }
    // What chooses another look of a Mongolian letter has the letter's form.
    for at in 1..run.len() {
        if matches!(run[at].ch, 0x180b..=0x180d | 0x180f) {
            run[at].mask |= run[at - 1].mask & FORMS;
        }
    }
}

/// The substitutions of the scripts of `crate::syllables`.
fn by_syllables(font: &Font<'_>, gsub: &Layout<'_>, features: Features<'_>, way: Way, script: Script, run: &mut Run) {
    const ORDERED: Rules = Rules { manual_zwnj: false, manual_zwj: true, syllables: true };
    const BEFORE: [(&[u8; 4], u32, Rules); 2] = [(b"locl", GLOBAL, SYLLABLE), (b"ccmp", GLOBAL, SYLLABLE)];
    const LAST: [(&[u8; 4], u32, Rules); 5] =
        [(b"rlig", GLOBAL, PLAIN), (b"calt", GLOBAL, PLAIN), (b"clig", GLOBAL, PLAIN), (b"liga", GLOBAL, PLAIN), (b"rclt", GLOBAL, PLAIN)];
    let stage = |run: &mut Run, asked: &[(&[u8; 4], u32, Rules)]| gsub.apply(features, asked, false, run);
    let whole = |kind| matches!(kind, WHOLE | BROKEN);
    match way {
        Way::Khmer => {
            circles(font, gsub, way.circle(), None, run);
            each_syllable(run, |run, start, end, kind| {
                if whole(kind) {
                    run[start + 1..end].iter_mut().for_each(|glyph| glyph.mask |= BLWF);
                    syllables::khmer_order(&mut run[start..end], PREF, CFAR);
                }
            });
            stage(run, &[
                BEFORE[0], BEFORE[1], (b"pref", PREF, MANUAL), (b"blwf", BLWF, MANUAL), (b"abvf", BLWF, MANUAL),
                (b"pstf", BLWF, MANUAL), (b"cfar", CFAR, MANUAL),
            ]);
            stage(run, &[
                (b"pres", GLOBAL, JOINERS), (b"abvs", GLOBAL, JOINERS), (b"blws", GLOBAL, JOINERS), (b"psts", GLOBAL, JOINERS),
                LAST[0], LAST[1], LAST[2], LAST[4],
            ]);
        }
        Way::Myanmar => {
            stage(run, &BEFORE);
            circles(font, gsub, way.circle(), None, run);
            each_syllable(run, |run, start, end, kind| if whole(kind) { syllables::myanmar_order(&mut run[start..end]) });
            for tag in [b"rphf", b"pref", b"blwf", b"pstf"] {
                stage(run, &[(tag, GLOBAL, ORDERED)]);
            }
            stage(run, &[
                (b"pres", GLOBAL, MANUAL_ZWJ), (b"abvs", GLOBAL, MANUAL_ZWJ), (b"blws", GLOBAL, MANUAL_ZWJ), (b"psts", GLOBAL, MANUAL_ZWJ),
                LAST[0], LAST[1], LAST[2], LAST[3], LAST[4],
            ]);
        }
        Way::Universal => {
            use syllables::class::{R, V_PRE};
            let forget = |run: &mut Run| run.iter_mut().for_each(|glyph| glyph.substituted = false);
            each_syllable(run, |run, start, end, _| {
                let most = if run[start].kind == R { 1 } else { 3 };
                run[start..end].iter_mut().take(most).for_each(|glyph| glyph.mask |= RPHF);
            });
            if script != Script::Mongolian {
                syllable_forms(run);
            }
            stage(run, &[BEFORE[0], BEFORE[1], (b"nukt", GLOBAL, SYLLABLE), (b"akhn", GLOBAL, ORDERED)]);
            forget(run);
            stage(run, &[(b"rphf", RPHF, ORDERED)]);
            each_syllable(run, |run, start, end, _| {
                let first = run[start..end].iter_mut().take_while(|glyph| glyph.mask & RPHF != 0).find(|glyph| glyph.substituted);
                first.into_iter().for_each(|glyph| glyph.kind = R);
            });
            forget(run);
            stage(run, &[(b"pref", GLOBAL, ORDERED)]);
            each_syllable(run, |run, start, end, _| {
                run[start..end].iter_mut().find(|glyph| glyph.substituted).into_iter().for_each(|glyph| glyph.kind = V_PRE);
            });
            stage(run, &[
                (b"rkrf", GLOBAL, ORDERED), (b"abvf", GLOBAL, ORDERED), (b"blwf", GLOBAL, ORDERED), (b"half", GLOBAL, ORDERED),
                (b"pstf", GLOBAL, ORDERED), (b"vatu", GLOBAL, ORDERED), (b"cjct", GLOBAL, ORDERED),
            ]);
            circles(font, gsub, way.circle(), Some(R), run);
            each_syllable(run, |run, start, end, kind| if whole(kind) { syllables::universal_order(&mut run[start..end]) });
            stage(run, &[(b"isol", ISOL, PLAIN), (b"init", INIT, PLAIN), (b"medi", MEDI, PLAIN), (b"fina", FINA, PLAIN)]);
            stage(run, &[
                (b"abvs", GLOBAL, MANUAL_ZWJ), (b"blws", GLOBAL, MANUAL_ZWJ), (b"haln", GLOBAL, MANUAL_ZWJ),
                (b"pres", GLOBAL, MANUAL_ZWJ), (b"psts", GLOBAL, MANUAL_ZWJ), LAST[0], LAST[1], LAST[2], LAST[3], LAST[4],
            ]);
        }
    }
}

/// Which form each syllable has by its place in the word.
fn syllable_forms(run: &mut Run) {
    let (mut before, mut last) = (0..0, 0);
    each_syllable(run, |run, start, end, kind| {
        let joins = last != 0 && kind != OTHER;
        if joins {
            let form = if last == FINA { MEDI } else { INIT };
            run[before.clone()].iter_mut().for_each(|glyph| glyph.mask = glyph.mask & !FORMS | form);
        }
        last = if kind == OTHER { 0 } else if joins { FINA } else { ISOL };
        run[start..end].iter_mut().for_each(|glyph| glyph.mask |= last);
        before = start..end;
    });
}

#[allow(clippy::too_many_arguments)]
fn substitute(
    font: &Font<'_>, gsub: &Layout<'_>, features: Features<'_>, tag: [u8; 4], script: Script,
    indic: Option<&Config>, right: bool, run: &mut Run,
) {
    let mut stage = |asked: &[(&[u8; 4], u32, Rules)]| gsub.apply(features, asked, right, run);
    if matches!(script, Script::Arabic | Script::Syriac) {
        stage(&[(b"rtla", GLOBAL, PLAIN)]);
        stage(&[(b"ccmp", GLOBAL, MANUAL_ZWJ), (b"locl", GLOBAL, MANUAL_ZWJ)]);
        for (tag, mask) in [(b"isol", ISOL), (b"fina", FINA), (b"fin2", FIN2), (b"fin3", FIN3), (b"medi", MEDI), (b"med2", MED2), (b"init", INIT)] {
            stage(&[(tag, mask, MANUAL_ZWJ)]);
        }
        stage(&[(b"rlig", GLOBAL, MANUAL_ZWJ)]);
        let late: &[(&[u8; 4], u32, Rules)] = &[
            (b"calt", GLOBAL, MANUAL_ZWJ), (b"liga", GLOBAL, MANUAL_ZWJ), (b"clig", GLOBAL, MANUAL_ZWJ),
            (b"rclt", GLOBAL, MANUAL_ZWJ), (b"mset", GLOBAL, PLAIN),
        ];
        if gsub.has(features, b"rclt") {
            stage(late);
        } else {
            stage(&late[..1]);
            stage(&late[1..]);
        }
        return;
    }
    let Some(config) = indic else {
        let ways: [(&[u8; 4], u32, Rules); 2] = if right { [(b"rtla", GLOBAL, PLAIN); 2] } else { [(b"ltra", GLOBAL, PLAIN), (b"ltrm", GLOBAL, PLAIN)] };
        stage(&[
            ways[0], ways[1], (b"ccmp", GLOBAL, PLAIN), (b"locl", GLOBAL, PLAIN), (b"rlig", GLOBAL, PLAIN),
            (b"calt", GLOBAL, PLAIN), (b"clig", GLOBAL, PLAIN), (b"liga", GLOBAL, PLAIN), (b"rclt", GLOBAL, PLAIN),
        ]);
        return;
    };
    stage(&[(b"locl", GLOBAL, SYLLABLE), (b"ccmp", GLOBAL, SYLLABLE)]);
    let plan = Plan { gsub, features, config, script, old: tag[3] != b'2' && tag[3] != b'3', virama: font.glyph(config.virama) };
    circles(font, gsub, kind::CIRCLE, Some(kind::REPHA), run);
    plan.positions(run);
    each_syllable(run, |run, start, end, kind| plan.initial(run, start, end, kind));
    let mut stage = |asked: &[(&[u8; 4], u32, Rules)]| gsub.apply(features, asked, right, run);
    for (tag, mask) in [
        (b"nukt", GLOBAL), (b"akhn", GLOBAL), (b"rphf", RPHF), (b"rkrf", GLOBAL), (b"pref", PREF), (b"blwf", BLWF),
        (b"abvf", ABVF), (b"half", HALF), (b"pstf", PSTF), (b"vatu", GLOBAL), (b"cjct", GLOBAL),
    ] {
        stage(&[(tag, mask, MANUAL)]);
    }
    each_syllable(run, |run, start, end, _| plan.last(run, start, end));
    gsub.apply(features, &[
        (b"init", INIT, MANUAL), (b"pres", GLOBAL, MANUAL), (b"abvs", GLOBAL, MANUAL), (b"blws", GLOBAL, MANUAL),
        (b"psts", GLOBAL, MANUAL), (b"haln", GLOBAL, MANUAL), (b"rlig", GLOBAL, PLAIN), (b"calt", GLOBAL, PLAIN),
        (b"clig", GLOBAL, PLAIN), (b"rclt", GLOBAL, PLAIN),
    ], right, run);
}

/// What characters are in an Indic syllable, in `Glyph::kind`.
mod kind {
    pub const X: u8 = 0;
    pub const C: u8 = 1;
    pub const V: u8 = 2;
    pub const N: u8 = 3;
    pub const H: u8 = 4;
    pub const ZWNJ: u8 = 5;
    pub const ZWJ: u8 = 6;
    pub const M: u8 = 7;
    pub const SM: u8 = 8;
    pub const A: u8 = 9;
    pub const PLACEHOLDER: u8 = 10;
    pub const CIRCLE: u8 = 11;
    pub const RS: u8 = 12;
    pub const REPHA: u8 = 13;
    pub const RA: u8 = 14;
    pub const CM: u8 = 15;
    pub const SYMBOL: u8 = 16;
    pub const CS: u8 = 17;
    /// Gurmukhi ii, which may also follow a sign.
    pub const POST_M: u8 = 18;
    pub const ALL: usize = 19;
}

/// Where they go in it, in `Glyph::place`, in order.
mod place {
    pub const START: u8 = 0;
    pub const REPH: u8 = 1;
    pub const PRE_M: u8 = 2;
    pub const PRE_C: u8 = 3;
    pub const BASE_C: u8 = 4;
    pub const AFTER_MAIN: u8 = 5;
    pub const BEFORE_SUB: u8 = 7;
    pub const BELOW_C: u8 = 8;
    pub const AFTER_SUB: u8 = 9;
    pub const BEFORE_POST: u8 = 10;
    pub const POST_C: u8 = 11;
    pub const AFTER_POST: u8 = 12;
    pub const SMVD: u8 = 13;
    pub const END: u8 = 14;
}

/// What an Indic script does its own way.
struct Config {
    virama: char,
    reph: u8,
    /// How a reph is asked for.
    mode: Reph,
    /// Below-base forms also before the base.
    below_before: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reph {
    /// Ra and a virama.
    Implicit,
    /// Those and a joiner.
    Explicit,
    /// A character of its own.
    Own,
}

impl Config {
    fn of(script: Script) -> Option<Self> {
        let of = |virama, reph, mode, below_before| Some(Self { virama, reph, mode, below_before });
        match script {
            Script::Devanagari => of('\u{94d}', place::BEFORE_POST, Reph::Implicit, true),
            Script::Bengali => of('\u{9cd}', place::AFTER_SUB, Reph::Implicit, true),
            Script::Gurmukhi => of('\u{a4d}', place::BEFORE_SUB, Reph::Implicit, true),
            Script::Gujarati => of('\u{acd}', place::BEFORE_POST, Reph::Implicit, true),
            Script::Oriya => of('\u{b4d}', place::AFTER_MAIN, Reph::Implicit, true),
            Script::Tamil => of('\u{bcd}', place::AFTER_POST, Reph::Implicit, true),
            Script::Telugu => of('\u{c4d}', place::AFTER_POST, Reph::Explicit, false),
            Script::Kannada => of('\u{ccd}', place::AFTER_POST, Reph::Implicit, false),
            Script::Malayalam => of('\u{d4d}', place::AFTER_MAIN, Reph::Own, true),
            _ => None,
        }
    }
}

/// Say what each character is in its syllable, and where it goes.
fn categories(_: &Config, script: Script, run: &mut Run) {
    use Script::*;
    use kind::*;
    for glyph in run.iter_mut() {
        let ch = glyph.ch;
        let (syllabic, position) = indic(char::from_u32(ch).unwrap_or(' '));
        glyph.kind = match ch {
            0x930 | 0x9b0 | 0x9f0 | 0xa30 | 0xab0 | 0xb30 | 0xbb0 | 0xc30 | 0xcb0 | 0xd30 => RA,
            0x953 | 0x954 => SM,
            0xa72 | 0xa73 => C,
            0xa51 => M,
            0xa40 => POST_M,
            0xafb | 0xb55 => N,
            0x9fc | 0xc80 | 0xd04 | 0xa0 | 0xd7 | 0x2010..=0x2015 | 0x2022 | 0x25fb..=0x25fe => PLACEHOLDER,
            0x25cc => CIRCLE,
            0x200c => ZWNJ,
            0x200d => ZWJ,
            0xb2 | 0xb3 | 0x2074 | 0x2082..=0x2084 => SM,
            _ => match syllabic {
                1 | 2 | 14 | 15 => SM,
                3 => SYMBOL,
                4 | 24 => N,
                5 | 25 => H,
                6 | 17 => V,
                7 | 18 | 29 => M,
                8 | 9 | 32 | 35 => C,
                10 => CS,
                12 | 16 | 26 | 27 => PLACEHOLDER,
                13 => A,
                21 | 22 | 23 | 31 => CM,
                28 => RS,
                30 => REPHA,
                _ => X,
            },
        };
        glyph.place = match glyph.kind {
            C | CS | RA | CM | V | PLACEHOLDER | CIRCLE => place::BASE_C,
            M if ch == 0xa51 => place::BELOW_C,
            // Left; above; below, with or without above; right and the rest.
            M | POST_M => match position {
                2 | 3 => place::PRE_M,
                5 | 9 => match script {
                    Gurmukhi => place::AFTER_POST,
                    Oriya => place::AFTER_MAIN,
                    Telugu | Kannada => place::BEFORE_SUB,
                    Devanagari | Gujarati | Tamil => place::AFTER_SUB,
                    _ => 6,
                },
                6 | 7 | 12 | 14 => match script {
                    Devanagari | Bengali | Oriya => place::AFTER_SUB,
                    Telugu | Kannada => place::BEFORE_SUB,
                    _ => place::AFTER_POST,
                },
                1 | 4 | 8 | 10 | 11 | 13 => match script {
                    Devanagari => place::AFTER_SUB,
                    Telugu if ch <= 0xc42 => place::BEFORE_SUB,
                    Kannada if !(0xcc3..=0xcd6).contains(&ch) => place::BEFORE_SUB,
                    Telugu | Kannada => place::AFTER_SUB,
                    _ => place::AFTER_POST,
                },
                15 => place::AFTER_MAIN,
                _ => place::END,
            },
            SM if ch == 0xb01 => place::BEFORE_SUB,
            SM | A | SYMBOL => place::SMVD,
            _ => place::END,
        };
    }
}

/// Another kind of syllable, beside those of `crate::syllables`.
const SYMBOL_ONLY: u8 = 1;
const CONSONANT: u8 = WHOLE;

type Kinds = Matcher<{ kind::ALL }>;

/// The parts of the patterns.
impl Kinds {
    /// `n`: a register shifter, and up to two nuktas.
    fn nukta(&self, from: u128) -> u128 {
        use kind::*;
        let from = from | self.one(self.maybe(from, &[ZWNJ]), &[RS]);
        self.maybe(self.maybe(from, &[N]), &[N])
    }

    fn halant(&self, from: u128) -> u128 {
        use kind::*;
        let to = self.one(self.maybe(from, &[ZWJ, ZWNJ]), &[H]);
        to | self.maybe(self.one(to, &[ZWJ]), &[N])
    }

    fn syllable_tail(&self, from: u128) -> u128 {
        use kind::*;
        let signs = self.one(self.maybe(from, &[ZWJ, ZWNJ]), &[SM]);
        let from = from | self.maybe(self.maybe(signs, &[SM]), &[ZWNJ]);
        Self::many(from, |from| self.one(from, &[A]))
    }

    fn tail(&self, from: u128) -> u128 {
        use kind::*;
        let from = Self::many(from, |from| self.nukta(self.maybe(self.one(self.halant(from), &[C, RA]), &[ZWJ])));
        let from = self.maybe(from, &[CM]);
        let ended = self.halant(from) | self.one(self.one(from, &[H]), &[ZWNJ]);
        let matras = Self::many(from, |from| {
            let from = Self::many(from, |from| self.one(from, &[ZWJ, ZWNJ]));
            let matra = self.one(from, &[M]) | self.one(self.maybe(from, &[SM]), &[POST_M]);
            self.maybe(self.maybe(matra, &[N]), &[H])
        });
        self.syllable_tail(ended | matras)
    }
}

/// Divide the run into syllables.
fn syllables(run: &mut Run) {
    use kind::*;
    let (mut start, mut serial) = (0, 0u8);
    while start < run.len() {
        let all = Kinds::new(run[start..].iter().map(|glyph| glyph.kind));
        let reph = 1 | all.one(all.one(1, &[RA]), &[H]) | all.one(1, &[REPHA]);
        let repha = all.maybe(1, &[REPHA, CS]);
        let consonant = all.tail(all.nukta(all.maybe(all.one(repha, &[C, RA]), &[ZWJ])));
        let vowel = all.nukta(all.one(reph, &[V]));
        let vowel = all.one(vowel, &[ZWJ]) | all.tail(vowel);
        let alone = all.tail(all.nukta(all.one(repha, &[PLACEHOLDER]) | all.one(reph, &[CIRCLE])));
        let symbol = all.syllable_tail(all.maybe(all.one(1, &[SYMBOL]), &[N]));
        let broken = all.tail(all.nukta(reph));
        let found = longest(&[(consonant | vowel | alone, CONSONANT), (symbol, SYMBOL_ONLY), (broken, BROKEN)]);
        let (count, kind) = found.unwrap_or((1, OTHER));
        let end = start + count;
        serial = serial % 63 + 1;
        for glyph in &mut run[start..end] {
            glyph.syllable = serial << 2 | kind;
        }
        start = end;
    }
}

fn each_syllable(run: &mut Run, mut with: impl FnMut(&mut Run, usize, usize, u8)) {
    let mut start = 0;
    while start < run.len() {
        let syllable = run[start].syllable;
        let end = start + run[start..].iter().take_while(|glyph| glyph.syllable == syllable).count();
        with(run, start, end, syllable & 3);
        start = end;
    }
}

/// Give syllables without a base a dotted circle to stand on.
fn circles(font: &Font<'_>, gsub: &Layout<'_>, kind: u8, repha: Option<u8>, run: &mut Run) {
    let Some(circle) = font.glyph('\u{25cc}') else { return };
    let (mut at, mut last) = (0, 0);
    while at < run.len() {
        let here = run[at];
        if here.syllable != last && here.syllable & 3 == BROKEN {
            let mut to = at;
            while to < run.len() && run[to].syllable == here.syllable && Some(run[to].kind) == repha {
                to += 1;
            }
            let mut glyph = Glyph {
                glyph: circle, ch: 0x25cc, kind, place: place::BASE_C, class: BASE, cluster: here.cluster, mask: here.mask,
                syllable: here.syllable, ..Glyph::default()
            };
            gsub.classify(&mut glyph);
            run.insert(to, glyph);
        }
        last = here.syllable;
        at += 1;
    }
}

struct Plan<'a, 'f> {
    gsub: &'a Layout<'f>,
    features: Features<'f>,
    config: &'a Config,
    script: Script,
    /// The font has the script the way it was before 2005.
    old: bool,
    virama: Option<u16>,
}

fn consonant(glyph: &Glyph) -> bool {
    use kind::*;
    !glyph.ligated && matches!(glyph.kind, C | CS | RA | CM | V | PLACEHOLDER | CIRCLE)
}

fn joiner(glyph: &Glyph) -> bool {
    !glyph.ligated && matches!(glyph.kind, kind::ZWJ | kind::ZWNJ)
}

fn halant(glyph: &Glyph) -> bool {
    !glyph.ligated && glyph.kind == kind::H
}

impl Plan<'_, '_> {
    fn would(&self, tag: &[u8; 4], glyphs: &[u16]) -> bool {
        self.gsub.would_change(self.features, tag, glyphs)
    }

    /// Which consonants the font puts below or after the base.
    fn positions(&self, run: &mut Run) {
        let Some(virama) = self.virama else { return };
        for at in 0..run.len() {
            if run[at].place != place::BASE_C {
                continue;
            }
            let all = [virama, run[at].glyph, virama];
            let either = |tag| self.would(tag, &all[..2]) || self.would(tag, &all[1..]);
            run[at].place = if either(b"blwf") || either(b"vatu") {
                place::BELOW_C
            } else if either(b"pstf") || either(b"pref") {
                place::POST_C
            } else {
                place::BASE_C
            };
        }
    }

    /// Find a syllable's base and put its parts in order around it.
    fn initial(&self, run: &mut Run, start: usize, end: usize, syllable: u8) {
        use kind::*;
        use place::*;
        if !matches!(syllable, CONSONANT | BROKEN) {
            return;
        }
        let all = &mut run[start..end];
        let end = all.len();
        if self.script == Script::Kannada && end >= 3 && (all[0].kind, all[1].kind, all[2].kind) == (RA, H, ZWJ) {
            all.swap(1, 2);
        }
        let (mut base, mut limit, mut reph) = (end, 0, false);
        let mode = self.config.mode;
        if mode != Reph::Own && end >= 3 && (mode == Reph::Implicit && !joiner(&all[2]) || mode == Reph::Explicit && all[2].kind == ZWJ) {
            let glyphs = [all[0].glyph, all[1].glyph, all[2].glyph];
            if self.would(b"rphf", &glyphs[..2]) || mode == Reph::Explicit && self.would(b"rphf", &glyphs) {
                (limit, base, reph) = (2, 0, true);
            }
        } else if mode == Reph::Own && all[0].kind == REPHA {
            (limit, base, reph) = (1, 0, true);
        }
        if reph {
            while limit < end && joiner(&all[limit]) {
                limit += 1;
            }
        }
        let (mut at, mut below) = (end, false);
        while at > limit {
            at -= 1;
            if consonant(&all[at]) {
                base = at;
                if all[at].place != BELOW_C && (all[at].place != POST_C || below) {
                    break;
                }
                below |= all[at].place == BELOW_C;
            } else if at > 0 && all[at].kind == ZWJ && all[at - 1].kind == H {
                break;
            }
        }
        if reph && base == 0 && limit <= 2 {
            reph = false;
        }
        for glyph in &mut all[..base] {
            glyph.place = glyph.place.min(PRE_C);
        }
        if base < end {
            all[base].place = BASE_C;
        }
        if reph {
            all[0].place = REPH;
        }
        if self.old && let Some(at) = (base + 1..end).find(|&n| all[n].kind == H) {
            // The first virama after the base goes after the last consonant.
            let double = self.script == Script::Kannada;
            let to = (at + 1..end).rev().find(|&n| consonant(&all[n]) || double && all[n].kind == H).unwrap_or(at);
            if to > at && all[to].kind != H {
                all[at..=to].rotate_left(1);
            }
        }
        // Marks go with what they are on.
        let mut last = START;
        for at in 0..end {
            match all[at].kind {
                ZWJ | ZWNJ | N | RS | CM | H => {
                    all[at].place = last;
                    if all[at].kind == H && last == PRE_M && let Some(before) = all[..at].iter().rfind(|glyph| glyph.place != PRE_M) {
                        all[at].place = before.place;
                    }
                }
                _ if all[at].place != SMVD => {
                    last = all[at].place;
                    if all[at].kind == POST_M && at > 0 && all[at - 1].kind == SM {
                        all[at - 1].place = last;
                    }
                }
                _ => {}
            }
        }
        // Consonants after the base own what is before them.
        let mut last = base;
        for at in base + 1..end {
            if consonant(&all[at]) {
                let place = all[at].place;
                for glyph in all[last + 1..at].iter_mut().filter(|glyph| glyph.place < SMVD) {
                    glyph.place = place;
                }
                last = at;
            } else if matches!(all[at].kind, M | POST_M) {
                last = at;
            }
        }
        for n in 1..end {
            let mut at = n;
            while at > 0 && all[at - 1].place > all[at].place {
                all.swap(at - 1, at);
                at -= 1;
            }
        }
        let base = all.iter().position(|glyph| glyph.place == BASE_C).unwrap_or(end);
        // Several vowels on the left stand the other way around, each with
        // its own marks.
        if let Some(first) = all[..base].iter().position(|glyph| glyph.place == PRE_M) {
            let count = all[first..base].iter().take_while(|glyph| glyph.place == PRE_M).count();
            let matras = &mut all[first..first + count];
            if count > 1 {
                matras.reverse();
                let mut from = 0;
                for at in 0..count {
                    if matches!(matras[at].kind, M | POST_M) {
                        matras[from..=at].reverse();
                        from = at + 1;
                    }
                }
            }
        }
        for glyph in all.iter_mut().take_while(|glyph| glyph.place == REPH) {
            glyph.mask |= RPHF;
        }
        let before = if !self.old && self.config.below_before { HALF | BLWF } else { HALF };
        for (at, glyph) in all.iter_mut().enumerate() {
            glyph.mask |= if at < base { before } else if at > base { BLWF | ABVF | PSTF } else { 0 };
        }
        if self.old && self.script == Script::Devanagari {
            for at in 0..base.saturating_sub(1) {
                if all[at].kind == RA && all[at + 1].kind == H && (at + 2 == base || all[at + 2].kind != ZWJ) {
                    all[at].mask |= BLWF;
                    all[at + 1].mask |= BLWF;
                }
            }
        }
        if base + 2 < end && let Some(at) = (base + 1..end - 1).find(|&n| self.would(b"pref", &[all[n].glyph, all[n + 1].glyph])) {
            all[at].mask |= PREF;
            all[at + 1].mask |= PREF;
        }
        for at in 1..end {
            if all[at].kind == ZWNJ && joiner(&all[at]) {
                let mut n = at;
                loop {
                    n -= 1;
                    all[n].mask &= !HALF;
                    if n == 0 || consonant(&all[n]) {
                        break;
                    }
                }
            }
        }
    }

    /// Put what the font made of a syllable where it goes.
    fn last(&self, run: &mut Run, start: usize, end: usize) {
        use kind::*;
        use place::*;
        let word_start = start == 0 || {
            let before = char::from_u32(run[start - 1].ch).unwrap_or(' ');
            !before.is_alphabetic() && !is_mark(before) && !ignorable(before as u32)
        };
        let all = &mut run[start..end];
        let end = all.len();
        for glyph in all.iter_mut() {
            if Some(glyph.glyph) == self.virama && glyph.ligated && glyph.multiplied {
                glyph.kind = H;
                (glyph.ligated, glyph.multiplied) = (false, false);
            }
        }
        let formed = |glyph: &Glyph| glyph.ligated && !glyph.multiplied;
        let mut pref = self.gsub.has(self.features, b"pref");
        let mut base = all.iter().position(|glyph| glyph.place >= BASE_C).unwrap_or(end);
        if base < end {
            if pref && base + 1 < end && let Some(at) = (base + 1..end).find(|&n| all[n].mask & PREF != 0)
                && !(all[at].substituted && formed(&all[at]))
            {
                base = at;
                while base < end && halant(&all[base]) {
                    base += 1;
                }
                if base < end {
                    all[base].place = BASE_C;
                }
                pref = false;
            }
            if base < end {
                if self.script == Script::Malayalam {
                    let mut at = base + 1;
                    while at < end {
                        while at < end && joiner(&all[at]) {
                            at += 1;
                        }
                        if at == end || !halant(&all[at]) {
                            break;
                        }
                        at += 1;
                        while at < end && joiner(&all[at]) {
                            at += 1;
                        }
                        if at < end && consonant(&all[at]) && all[at].place == BELOW_C {
                            base = at;
                            all[base].place = BASE_C;
                        }
                        at += 1;
                    }
                }
                if base > 0 && all[base].place > BASE_C {
                    base -= 1;
                }
            }
        }
        if base == end && base > 0 && all[base - 1].kind == ZWJ && !all[base - 1].ligated {
            base -= 1;
        }
        if base < end {
            while base > 0 && !all[base].ligated && matches!(all[base].kind, N | H) {
                base -= 1;
            }
        }
        let matra_or_halant = |glyph: &Glyph| !glyph.ligated && matches!(glyph.kind, M | POST_M | H);
        let halves = !matches!(self.script, Script::Malayalam | Script::Tamil);
        // Vowels on the left go to just before the base's own forms.
        if end > 1 && base > 0 {
            let mut to = if base == end { base.saturating_sub(2) } else { base - 1 };
            if halves {
                loop {
                    while to > 0 && !matra_or_halant(&all[to]) {
                        to -= 1;
                    }
                    if !halant(&all[to]) || all[to].place == PRE_M {
                        to = 0;
                    } else if to + 1 < end && all[to + 1].kind == ZWJ && to > 0 {
                        to -= 1;
                        continue;
                    }
                    break;
                }
            }
            if to > 0 && all[to].place != PRE_M {
                for at in (0..to).rev() {
                    if all[at].place == PRE_M {
                        if at < base && base <= to {
                            base -= 1;
                        }
                        all[at..=to].rotate_left(1);
                        to -= 1;
                    }
                }
            }
        }
        if end > 1 && all[0].place == REPH && (all[0].kind == REPHA) != formed(&all[0]) {
            let to = self.reph(all, base);
            all[..=to].rotate_left(1);
            if base > 0 && base <= to {
                base -= 1;
            }
        }
        if pref && base + 1 < end && let Some(at) = (base + 1..end).find(|&n| all[n].mask & PREF != 0) && formed(&all[at]) {
            let mut to = base;
            if halves {
                while to > 0 && !matra_or_halant(&all[to - 1]) {
                    to -= 1;
                }
            }
            if to > 0 && halant(&all[to - 1]) && to < end && joiner(&all[to]) {
                to += 1;
            }
            all[to..=at].rotate_right(1);
        }
        if all[0].place == PRE_M && word_start {
            all[0].mask |= INIT;
        }
    }

    /// Where the reph at a syllable's start goes.
    fn reph(&self, all: &[Glyph], base: usize) -> usize {
        use place::*;
        let end = all.len();
        // After an explicit halant, if there is one before the base.
        if let Some(at) = (1..base).find(|&n| halant(&all[n])) {
            return if at + 1 < base && joiner(&all[at + 1]) { at + 1 } else { at };
        }
        let stop: Option<fn(u8) -> bool> = match self.config.reph {
            AFTER_MAIN => Some(|place| place > AFTER_MAIN),
            AFTER_SUB => Some(|place| matches!(place, POST_C | AFTER_POST | SMVD)),
            _ => None,
        };
        if let Some(stop) = stop && base < end {
            let mut to = base;
            while to + 1 < end && !stop(all[to + 1].place) {
                to += 1;
            }
            return to;
        }
        let mut to = end - 1;
        while to > 0 && all[to].place == SMVD {
            to -= 1;
        }
        // Before a halant after a vowel, so the two can come together.
        if halant(&all[to]) {
            let vowels = all[(base + 1).min(to)..to].iter().filter(|glyph| !glyph.ligated && matches!(glyph.kind, kind::M | kind::POST_M)).count();
            to -= vowels.min(to);
        }
        to
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::tests::FONTS;

    const SCRIPTS: [(&str, Script); 21] = [
        ("Latin", Script::Latin), ("Hebrew", Script::Hebrew), ("Arabic", Script::Arabic), ("Devanagari", Script::Devanagari),
        ("Bengali", Script::Bengali), ("Gurmukhi", Script::Gurmukhi), ("Gujarati", Script::Gujarati), ("Tamil", Script::Tamil),
        ("Telugu", Script::Telugu), ("Kannada", Script::Kannada), ("Malayalam", Script::Malayalam), ("Thai", Script::Thai),
        ("Lao", Script::Lao), ("Hangul", Script::Hangul), ("Oriya", Script::Oriya),
        ("Sinhala", Script::Sinhala), ("Khmer", Script::Khmer), ("Myanmar", Script::Myanmar), ("Tibetan", Script::Tibetan),
        ("Syriac", Script::Syriac), ("Mongolian", Script::Mongolian),
    ];

    /// What HarfBuzz makes of the same text with the same fonts.
    #[test]
    fn text_is_shaped_as_harfbuzz_shapes_it() {
        let path = std::env::var("SHAPING").ok();
        let vectors = path.map_or(include_str!("../tests/shaping.txt").to_string(), |path| std::fs::read_to_string(path).unwrap());
        let mut run = Run::new();
        let mut wrong: std::collections::BTreeMap<&str, (usize, usize, String)> = Default::default();
        for line in vectors.lines().filter(|line| !line.starts_with('#')) {
            let fields: Vec<&str> = line.split(';').collect();
            let script = SCRIPTS.iter().find(|(name, _)| *name == fields[0]).unwrap().1;
            let font = Font::new(FONTS, fields[1].parse().unwrap()).unwrap();
            let text: Vec<char> = fields[2].split(' ').map(|c| char::from_u32(u32::from_str_radix(c, 16).unwrap()).unwrap()).collect();
            let right = matches!(script, Script::Arabic | Script::Hebrew | Script::Syriac);
            assert!(shape(&font, &text, script, right, &mut run));
            let got: Vec<String> = run.iter().map(|g| format!("{},{},{},{}", g.glyph, g.advance, g.dx, g.dy)).collect();
            let entry = wrong.entry(fields[0]).or_default();
            entry.0 += 1;
            if got.join(" ") != fields[3] {
                entry.1 += 1;
                if entry.1 <= 3 {
                    entry.2 += &format!("\n  {:?} {}\n    got  {}\n    want {}", text.iter().collect::<String>(), fields[2], got.join(" "), fields[3]);
                }
            }
        }
        let bad: Vec<_> = wrong.iter().filter(|(_, (_, bad, _))| *bad != 0).collect();
        for (script, (all, bad, which)) in &bad {
            println!("{script}: {bad} of {all}{which}");
        }
        assert!(bad.is_empty());
        assert_eq!(wrong.len(), SCRIPTS.len());
    }

    #[test]
    fn any_text_can_be_shaped_or_is_refused_whole() {
        let mut run = Run::new();
        let mut seed = 0x1234_5678_9abc_def1u64;
        let mut random = |n: u32| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed % u64::from(n)) as u32 };
        for round in 0..20_000 {
            let (_, script) = SCRIPTS[random(SCRIPTS.len() as u32) as usize];
            let font = Font::new(FONTS, round % 30).unwrap();
            let text: Vec<char> = (0..random(30)).filter_map(|_| match random(8) {
                0 => char::from_u32(0x200b + random(5)),
                1 => char::from_u32(random(0x3000)),
                7 => char::from_u32(0x1780 + random(0x130)),
                _ => char::from_u32(0x580 + random(0xb20)),
            }).collect();
            assert!(shape(&font, &text, script, round % 2 == 0, &mut run));
        }
        let long = ['க'; crate::ot_layout::MOST + 1];
        assert!(!shape(&Font::new(FONTS, 0).unwrap(), &long, Script::Tamil, false, &mut run) && run.is_empty());
        assert!(shape(&Font::new(FONTS, 0).unwrap(), &[], Script::Tamil, false, &mut run) && run.is_empty());
    }
}
