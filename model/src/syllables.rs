//! Syllables of Khmer, of Myanmar, and of Sinhala, Tibetan and Mongolian,
//! which the Universal Shaping Engine describes in one way (ADR-0460): where
//! one ends, and the order its parts are drawn in.
//!
//! The rules are Microsoft's descriptions of its shaping engines as HarfBuzz
//! has them; the tests of `crate::shape` compare the two.

use crate::ot_layout::{Glyph, Run};
use crate::unicode_text::{Script, in_syllable};

/// What characters are, as `scripts/build_unicode_tables.py` numbers it.
pub mod class {
    pub const O: u8 = 0;
    /// A base; a number that joins; another sign that may be one.
    pub const B: u8 = 1;
    pub const N: u8 = 2;
    pub const GB: u8 = 3;
    /// Not there, as far as syllables go.
    pub const CGJ: u8 = 4;
    pub const ZWNJ: u8 = 5;
    /// A repha, and a consonant that is drawn on the next.
    pub const R: u8 = 7;
    pub const CS: u8 = 8;
    pub const SUB: u8 = 9;
    /// Viramas: one, that of numbers, one never seen, and one that may be a
    /// vowel's sign.
    pub const H: u8 = 10;
    pub const HN: u8 = 11;
    pub const IS: u8 = 12;
    pub const HVM: u8 = 13;
    /// Final consonants, medial ones, their modifiers, vowels, those'
    /// modifiers and the syllable's: above, below, after, before.
    pub const F: [u8; 3] = [14, 15, 16];
    pub const M: [u8; 4] = [20, 17, 18, 19];
    pub const CM: [u8; 2] = [21, 22];
    pub const V_PRE: u8 = 26;
    pub const V: [u8; 4] = [V_PRE, 23, 24, 25];
    pub const VM_PRE: u8 = 30;
    pub const VM: [u8; 4] = [VM_PRE, 27, 28, 29];
    pub const FM: [u8; 2] = [31, 32];
    pub const FM_POST: u8 = 33;

    // Khmer and Myanmar ones.
    pub const X: u8 = 34;
    pub const CONSONANT: u8 = 35;
    pub const VOWEL: u8 = 36;
    pub const PLACEHOLDER: u8 = 37;
    pub const RA: u8 = 38;
    pub const ROBATIC: u8 = 39;
    pub const X_GROUP: u8 = 40;
    pub const Y_GROUP: u8 = 41;
    pub const A: u8 = 42;
    pub const ASAT: u8 = 43;
    pub const DOT_BELOW: u8 = 44;
    pub const HA: u8 = 45;
    pub const LA: u8 = 46;
    pub const MEDIAL_RA: u8 = 47;
    pub const WA: u8 = 48;
    pub const YA: u8 = 49;
    pub const PT: u8 = 50;
    pub const SM: u8 = 51;
    pub const SM_POST: u8 = 52;
    /// Not in the tables: a joiner and a variation selector.
    pub const ZWJ: u8 = 53;
    pub const VS: u8 = 54;
    pub const ALL: usize = 55;
}

/// The scripts by how their syllables are made up.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Khmer,
    Myanmar,
    Universal,
}

impl Way {
    pub fn of(script: Script) -> Option<Self> {
        match script {
            Script::Khmer => Some(Self::Khmer),
            Script::Myanmar => Some(Self::Myanmar),
            Script::Sinhala | Script::Tibetan | Script::Mongolian => Some(Self::Universal),
            _ => None,
        }
    }

    /// What a dotted circle is in a syllable that lacks a base.
    pub fn circle(self) -> u8 {
        if self == Self::Universal { class::B } else { class::PLACEHOLDER }
    }
}

/// Kinds of syllable, in the low bits of `Glyph::syllable`: one in order, one
/// without a base, and what isn't one.
pub const WHOLE: u8 = 0;
pub const BROKEN: u8 = 2;
pub const OTHER: u8 = 3;

/// Sets of places in a text a pattern may have come to, a bit each.
pub struct Matcher<const CLASSES: usize> {
    pub at: [u128; CLASSES],
}

/// Characters a matcher looks at.
pub const LONGEST: usize = 126;

impl<const CLASSES: usize> Matcher<CLASSES> {
    /// Of glyphs' kinds.
    pub fn new(kinds: impl Iterator<Item = u8>) -> Self {
        let mut at = [0; CLASSES];
        for (n, kind) in kinds.take(LONGEST).enumerate() {
            at[usize::from(kind)] |= 1 << n;
        }
        Self { at }
    }

    pub fn one(&self, from: u128, kinds: &[u8]) -> u128 {
        kinds.iter().fold(0, |to, &kind| to | (from & self.at[usize::from(kind)]) << 1)
    }

    pub fn maybe(&self, from: u128, kinds: &[u8]) -> u128 {
        from | self.one(from, kinds)
    }

    pub fn many(from: u128, step: impl Fn(u128) -> u128) -> u128 {
        let mut all = from;
        loop {
            let next = all | step(all);
            if next == all {
                return all;
            }
            all = next;
        }
    }

    /// Any number of each kind, one kind after another.
    fn any(&self, from: u128, kinds: &[u8]) -> u128 {
        kinds.iter().fold(from, |from, &kind| Self::many(from, |from| self.one(from, &[kind])))
    }
}

/// The longest of some patterns, the first of those as long: how many
/// characters, and which it is.
pub fn longest(patterns: &[(u128, u8)]) -> Option<(usize, u8)> {
    let length = |set: u128| 127 - (set | 1).leading_zeros() as usize;
    let most = patterns.iter().map(|&(set, _)| length(set)).max().filter(|&most| most != 0)?;
    patterns.iter().find(|&&(set, _)| length(set) == most).map(|&(_, kind)| (most, kind))
}

type Classes = Matcher<{ class::ALL }>;

fn khmer(all: &Classes) -> Option<(usize, u8)> {
    use class::*;
    const C: &[u8] = &[CONSONANT, RA, VOWEL];
    const JOINER: &[u8] = &[ZWJ, ZWNJ];
    let letter = |from| {
        let to = all.one(from, C);
        to | all.one(all.maybe(to, JOINER), &[ROBATIC])
    };
    let signs = |from| Classes::many(from, |from| all.one(Classes::many(from, |from| all.one(from, JOINER)), &[X_GROUP]));
    let rest = |from| {
        let from = Classes::many(all.maybe(from, &[ROBATIC]), |from| letter(all.one(from, &[H])));
        let to = signs(all.maybe(signs(from), &[V_PRE]));
        let to = signs(all.maybe(to, &[V[2]]));
        let to = signs(to | all.one(all.maybe(to, JOINER), &[V[1]]));
        let to = signs(all.maybe(to, &[V[3]]));
        all.one(from, &[H]) | all.any(to | all.one(all.one(to, &[H]), C), &[Y_GROUP])
    };
    longest(&[(rest(letter(1) | all.one(1, &[PLACEHOLDER])), WHOLE), (rest(1), BROKEN)])
}

fn myanmar(all: &Classes) -> Option<(usize, u8)> {
    use class::*;
    const C: &[u8] = &[CONSONANT, RA, VOWEL];
    let dot = |from| from | all.maybe(all.one(from, &[DOT_BELOW]), &[ASAT]);
    let rest = |from| {
        let from = Classes::many(from, |from| all.maybe(all.one(all.one(from, &[H]), C), &[VS]));
        let to = all.maybe(all.maybe(all.maybe(all.any(from, &[ASAT]), &[YA]), &[ASAT]), &[MEDIAL_RA]);
        let wa = all.maybe(all.maybe(all.one(to, &[WA]), &[HA]), &[LA]);
        let medial = wa | all.maybe(all.one(to, &[HA]), &[LA]) | all.one(to, &[LA]);
        let to = to | all.maybe(medial, &[ASAT]);
        let to = Classes::many(to, |from| all.maybe(all.one(from, &[V_PRE]), &[VS]));
        let to = dot(all.any(to, &[V[1], V[2], A]));
        let to = Classes::many(to, |from| {
            let to = all.maybe(all.maybe(all.one(from, &[V[3]]), &[HA]), &[LA]);
            dot(all.any(to, &[ASAT, V[1], A]))
        });
        let to = Classes::many(to, |from| {
            let tone = all.any(all.one(from, &[PT]), &[A]);
            all.one(from, &[SM, SM_POST]) | all.maybe(all.maybe(tone, &[DOT_BELOW]), &[ASAT])
        });
        all.one(from, &[H]) | all.maybe(to, &[ZWJ, ZWNJ])
    };
    let kinzi = 1 | all.one(all.one(all.one(1, &[RA]), &[ASAT]), &[H]);
    let base = all.one(kinzi | all.one(1, &[CS]), &[CONSONANT, RA, VOWEL, PLACEHOLDER]);
    longest(&[
        (rest(all.maybe(base, &[VS])), WHOLE), (all.one(1, &[ZWJ, ZWNJ, SM_POST]), OTHER), (rest(all.maybe(kinzi, &[VS])), BROKEN),
    ])
}

fn universal(all: &Classes) -> Option<(usize, u8)> {
    use class::*;
    let consonants = |from| {
        Classes::many(all.any(from, &CM), |from| all.any(all.one(all.one(from, &[H, HVM, IS]), &[B]) | all.one(from, &[SUB]), &CM))
    };
    let rest = |from| {
        let from = consonants(from);
        let ended = all.one(from, &[IS]);
        let from = M.iter().fold(from, |from, &kind| all.maybe(from, &[kind]));
        let to = all.any(from, &V) | all.one(from, &[H]);
        let to = all.any(all.any(all.maybe(to, &[HVM]), &VM), &F);
        ended | all.any(to, &FM) | all.maybe(to, &[FM_POST])
    };
    let numbers = |from| {
        let to = Classes::many(from, |from| all.one(all.one(from, &[HN]), &[N]));
        to | all.one(to, &[HN])
    };
    let ended = |set| all.maybe(set, &[ZWNJ]);
    let sign = all.one(1, &[O, GB]);
    let repha = all.maybe(1, &[R]);
    longest(&[
        (ended(rest(all.one(all.maybe(1, &[R, CS]), &[B, GB]))), WHOLE),
        (ended(numbers(all.one(1, &[N]))), OTHER),
        (ended(sign | rest(sign)), WHOLE),
        (all.one(1, &[FM_POST]), OTHER),
        (ended(rest(repha) | numbers(repha)), BROKEN),
    ])
}

/// Say what each character is in its syllable, and which syllable that is.
pub fn divide(way: Way, run: &mut Run) {
    use class::*;
    for glyph in run.iter_mut() {
        let ch = char::from_u32(glyph.ch).unwrap_or(' ');
        let own = in_syllable(ch);
        glyph.kind = match (way, own) {
            (Way::Universal, _) => own,
            (_, X..) => own,
            (_, B | GB) => PLACEHOLDER,
            (_, FM_POST) => SM_POST,
            (_, ZWNJ) => own,
            _ if ch == '\u{200d}' => ZWJ,
            (Way::Myanmar, _) if matches!(ch, '\u{fe00}'..='\u{fe0f}') => VS,
            // The kinds both have.
            (_, H | 23..=V_PRE) => own,
            _ => X,
        };
    }
    let (mut start, mut serial) = (0, 0u8);
    while start < run.len() {
        // Characters that are not there belong to what is before them.
        let there = |n: usize| {
            way != Way::Universal || run[n].kind != CGJ && (run[n].kind != ZWNJ || {
                let next = run[n + 1..].iter().find(|glyph| glyph.kind != CGJ);
                next.is_none_or(|next| char::from_u32(next.ch).is_none_or(|ch| !crate::unicode_text::is_mark(ch)))
            })
        };
        let seen = || (start..run.len()).filter(|&n| there(n));
        let all = Classes::new(seen().map(|n| run[n].kind));
        let found = match way {
            Way::Khmer => khmer(&all),
            Way::Myanmar => myanmar(&all),
            Way::Universal => universal(&all),
        };
        let (count, kind) = found.unwrap_or((1, OTHER));
        let end = seen().nth(count).unwrap_or(run.len());
        serial = serial % 63 + 1;
        for glyph in &mut run[start..end] {
            glyph.syllable = serial << 2 | kind;
        }
        start = end;
    }
}

/// Put a Khmer syllable in the order it is drawn in. `subscript_ro` is asked
/// for the parts of a ro below, and `after` for what follows one.
pub fn khmer_order(all: &mut [Glyph], subscript_ro: u32, after: u32) {
    use class::*;
    let mut subscripts = 0;
    for n in 1..all.len() {
        if all[n].kind == H && subscripts <= 2 && n + 1 < all.len() {
            subscripts += 1;
            if all[n + 1].kind == RA {
                all[n].mask |= subscript_ro;
                all[n + 1].mask |= subscript_ro;
                all[..n + 2].rotate_right(2);
                for glyph in &mut all[n + 2..] {
                    glyph.mask |= after;
                }
                subscripts = 2;
            }
        } else if all[n].kind == V_PRE {
            all[..=n].rotate_right(1);
        }
    }
}

/// Put a Myanmar syllable in the order it is drawn in.
pub fn myanmar_order(all: &mut [Glyph]) {
    use class::*;
    const PRE_VOWEL: u8 = 0;
    const PRE: u8 = 1;
    const BASE: u8 = 2;
    const AFTER_MAIN: u8 = 3;
    const BEFORE_SUB: u8 = 4;
    const BELOW: u8 = 5;
    const AFTER_SUB: u8 = 6;
    let kinzi = all.len() >= 3 && (all[0].kind, all[1].kind, all[2].kind) == (RA, ASAT, H);
    let limit = if kinzi { 3 } else { 0 };
    let letter = |glyph: &Glyph| !glyph.ligated && matches!(glyph.kind, CONSONANT | RA | VOWEL | PLACEHOLDER);
    let base = all.iter().skip(limit).position(letter).map_or(0, |n| n + limit);
    let mut place = AFTER_MAIN;
    for n in 0..all.len() {
        all[n].place = if n < limit {
            AFTER_MAIN
        } else if n < base {
            PRE
        } else if n == base.max(limit) {
            BASE
        } else {
            match all[n].kind {
                MEDIAL_RA => PRE,
                V_PRE => PRE_VOWEL,
                VS => all[n - 1].place,
                A if place == BELOW => BEFORE_SUB,
                kind => {
                    place = match place {
                        AFTER_MAIN if kind == V[2] => BELOW,
                        BELOW if kind != V[2] => AFTER_SUB,
                        _ => place,
                    };
                    place
                }
            }
        };
    }
    for n in 1..all.len() {
        let to = all[..n].partition_point(|glyph| glyph.place <= all[n].place);
        all[to..=n].rotate_right(1);
    }
    // Vowels before the base are drawn from the last to the first, each with
    // its selector.
    let vowels = all.iter().take_while(|glyph| glyph.place == PRE_VOWEL).count();
    if vowels > 1 {
        all[..vowels].reverse();
        let mut from = 0;
        for n in 0..vowels {
            if all[n].kind == V_PRE {
                all[from..=n].reverse();
                from = n + 1;
            }
        }
    }
}

/// Put a syllable of the Universal Shaping Engine in the order it is drawn in.
pub fn universal_order(all: &mut [Glyph]) {
    use class::*;
    let halant = |glyph: &Glyph| matches!(glyph.kind, H | HVM | IS) && !glyph.ligated;
    let after_base = |glyph: &Glyph| matches!(glyph.kind, 14..=20 | 23..=FM_POST) || halant(glyph);
    if all.len() > 1 && all[0].kind == R {
        let to = all[1..].iter().position(after_base).unwrap_or(all.len() - 1);
        all[..=to].rotate_left(1);
    }
    let mut to = 0;
    for n in 0..all.len() {
        if halant(&all[n]) {
            to = n + 1;
        } else if matches!(all[n].kind, V_PRE | VM_PRE) && all[n].component() == 0 && to < n {
            all[to..=n].rotate_right(1);
        }
    }
}
