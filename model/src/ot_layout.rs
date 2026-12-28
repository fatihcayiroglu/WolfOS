//! OpenType layout (ADR-0448): the parts of `GSUB`, `GPOS` and `GDEF` that
//! turn a run of glyphs into the ones to draw and say where. Which features
//! apply to which glyphs is the shaper's business ([`crate::shape`]).
//!
//! Tables come from a font file, so every read may fail; then the lookup does
//! not apply. Nesting and work are bounded.

use core::cell::Cell;

use crate::font::{Data, Font};

/// Glyphs one run has at most.
pub const MOST: usize = 256;

/// Glyph classes, as `GDEF` numbers them.
pub const BASE: u8 = 1;
pub const LIGATURE: u8 = 2;
pub const MARK: u8 = 3;

/// One glyph of a run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Glyph {
    pub glyph: u16,
    /// The character it comes from: its place in the run.
    pub cluster: u16,
    pub ch: u32,
    /// The features asked for, a bit each.
    pub mask: u32,
    pub class: u8,
    /// Mark attachment class.
    pub attach: u8,
    pub substituted: bool,
    pub ligated: bool,
    pub multiplied: bool,
    /// The ligature it is part of or on, and which component; on a ligature
    /// itself, how many it has.
    pub(crate) lig: u8,
    pub(crate) part: u8,
    /// It is a ligature itself.
    pub(crate) whole: bool,
    /// What the shaper knows of it.
    pub kind: u8,
    pub place: u8,
    pub syllable: u8,
    /// What it stands on, that many glyphs before it (or after it, for
    /// cursive joins).
    pub(crate) on: i16,
    pub(crate) cursive: bool,
    pub advance: i16,
    pub dx: i16,
    pub dy: i16,
}

impl Glyph {
    /// Which part of a ligature it is or is on; 0 for none, and for one
    /// itself.
    pub fn component(&self) -> u8 {
        if self.whole { 0 } else { self.part }
    }
}

/// A run being shaped.
pub struct Run {
    glyphs: [Glyph; MOST],
    count: usize,
    next_lig: u8,
    /// Looks at glyphs and tables, against fonts made to take forever.
    work: u32,
}

/// Forty times what the longest word of the HarfBuzz comparison takes.
const WORK: u32 = 100_000;
/// The same for one question of what a feature would do.
const LOOKS: u32 = 2_000;

impl Run {
    pub const fn new() -> Self {
        const NONE: Glyph = Glyph {
            glyph: 0, cluster: 0, ch: 0, mask: 0, class: 0, attach: 0, substituted: false, ligated: false, multiplied: false,
            lig: 0, part: 0, whole: false, kind: 0, place: 0, syllable: 0, on: 0, cursive: false, advance: 0, dx: 0, dy: 0,
        };
        Self { glyphs: [NONE; MOST], count: 0, next_lig: 0, work: 0 }
    }

    pub fn clear(&mut self) {
        (self.count, self.next_lig, self.work) = (0, 0, 0);
    }

    /// False if there is no room.
    pub fn push(&mut self, glyph: Glyph) -> bool {
        self.insert(self.count, glyph)
    }

    pub fn insert(&mut self, at: usize, glyph: Glyph) -> bool {
        if self.count == MOST || at > self.count {
            return false;
        }
        self.glyphs.copy_within(at..self.count, at + 1);
        self.glyphs[at] = glyph;
        self.count += 1;
        true
    }

    pub fn remove(&mut self, at: usize) {
        if at < self.count {
            self.glyphs.copy_within(at + 1..self.count, at);
            self.count -= 1;
        }
    }

    fn new_lig(&mut self) -> u8 {
        self.next_lig = self.next_lig % 254 + 1;
        self.next_lig
    }
}

impl Default for Run {
    fn default() -> Self {
        Self::new()
    }
}

impl core::ops::Deref for Run {
    type Target = [Glyph];
    fn deref(&self) -> &[Glyph] {
        &self.glyphs[..self.count]
    }
}

impl core::ops::DerefMut for Run {
    fn deref_mut(&mut self) -> &mut [Glyph] {
        &mut self.glyphs[..self.count]
    }
}

/// Where a glyph is in a coverage table.
fn covered(table: Data<'_>, glyph: u16) -> Option<usize> {
    let count = usize::from(table.u16(2)?);
    let wide = match table.u16(0)? { 1 => 1, 2 => 3, _ => return None };
    let (mut low, mut high) = (0, count);
    while low < high {
        let middle = (low + high) / 2;
        // A glyph, or the last of a range.
        let last = table.u16(4 + 2 * wide * middle + if wide == 3 { 2 } else { 0 })?;
        if last < glyph { low = middle + 1 } else { high = middle }
    }
    if low == count {
        return None;
    }
    let at = 4 + 2 * wide * low;
    let first = table.u16(at)?;
    if wide == 1 {
        (first == glyph).then_some(low)
    } else {
        (first <= glyph).then(|| Some(usize::from(table.u16(at + 4)?) + usize::from(glyph - first)))?
    }
}

/// A glyph's class in a class table; 0 if it names none.
fn class_of(table: Data<'_>, glyph: u16) -> u16 {
    let find = || match table.u16(0)? {
        1 => {
            let n = usize::from(glyph.checked_sub(table.u16(2)?)?);
            (n < usize::from(table.u16(4)?)).then(|| table.u16(6 + 2 * n))?
        }
        2 => {
            let count = usize::from(table.u16(2)?);
            let (mut low, mut high) = (0, count);
            while low < high {
                let middle = (low + high) / 2;
                if table.u16(4 + 6 * middle + 2)? < glyph { low = middle + 1 } else { high = middle }
            }
            (low < count && table.u16(4 + 6 * low)? <= glyph).then(|| table.u16(4 + 6 * low + 4))?
        }
        _ => None,
    };
    find().unwrap_or(0)
}

/// Features asked for in one pass: their tags, and the bit a glyph's mask
/// must have for each, and how it matches. The highest three bits are taken.
pub type Asked<'a> = &'a [(&'a [u8; 4], u32, Rules)];

/// How a pass treats joiners, and whether matches stay in one syllable.
#[derive(Clone, Copy, Debug, Default)]
pub struct Rules {
    /// The font handles ZWNJ and ZWJ itself.
    pub manual_zwnj: bool,
    pub manual_zwj: bool,
    pub syllables: bool,
}

/// Lookups a table has at most here.
const LOOKUPS: usize = 1536;
/// The most subtables of a lookup, rules for one glyph and lookups of a
/// feature that are looked at. The fonts here have 736, 96 and 1143, the
/// Tibetan one: a table that claims more is damaged, or made to keep the machine busy.
const SUBTABLES: usize = 1024;
const RULES: usize = 1024;
const PER_FEATURE: usize = 1280;

/// How many of something there are to look at.
fn up_to(count: u16, most: usize) -> core::ops::Range<usize> {
    0..usize::from(count).min(most)
}

/// `GSUB` or `GPOS` of a font.
#[derive(Clone, Copy)]
pub struct Layout<'a> {
    table: Data<'a>,
    gdef: Data<'a>,
    positions: bool,
}

/// The features a script has.
#[derive(Clone, Copy)]
pub struct Features<'a>(Data<'a>);

/// Work on one run with one lookup.
struct Pass<'a, 'r> {
    layout: Layout<'a>,
    run: &'r mut Run,
    /// Of the lookup being applied.
    flags: u16,
    marks: u16,
    mask: u32,
    rules: Rules,
    right: bool,
    depth: u8,
}

impl<'a> Layout<'a> {
    pub fn substitutions(font: &Font<'a>) -> Self {
        Self { table: font.gsub, gdef: font.gdef, positions: false }
    }

    pub fn positions(font: &Font<'a>) -> Self {
        Self { table: font.gpos, gdef: font.gdef, positions: true }
    }

    /// The features of the first of `scripts` the table has, or its default.
    /// Which script it was is beside them.
    pub fn features(&self, scripts: &[&[u8; 4]]) -> Option<(Features<'a>, [u8; 4])> {
        let list = self.table.table(4)?;
        let count = usize::from(list.u16(0)?);
        let find = |tag: &[u8; 4]| {
            let at = (0..count).map(|n| 2 + 6 * n).find(|&at| list.0.get(at..at + 4) == Some(tag))?;
            let script = list.table(at + 4)?;
            // The default language's, or its first.
            Some((Features(script.table(0).or_else(|| script.table(8))?), *tag))
        };
        scripts.iter().chain(&[b"DFLT", b"dflt", b"latn"]).find_map(|tag| find(tag))
    }

    /// The lookups of a feature.
    fn lookups(&self, features: Features<'a>, tag: &[u8; 4]) -> impl Iterator<Item = u16> + use<'a> {
        let list = self.table.table(6).unwrap_or(Data::NONE);
        let count = features.0.u16(4).unwrap_or(0);
        let tag = *tag;
        up_to(count, PER_FEATURE).filter_map(move |n| {
            let record = 2 + 6 * usize::from(features.0.u16(6 + 2 * n)?);
            if list.0.get(record..record + 4)? != tag {
                return None;
            }
            let feature = list.table(record + 4)?;
            Some(up_to(feature.u16(2)?, PER_FEATURE).filter_map(move |n| feature.u16(4 + 2 * n)))
        }).flatten()
    }

    pub fn has(&self, features: Features<'a>, tag: &[u8; 4]) -> bool {
        self.lookups(features, tag).next().is_some()
    }

    /// Say what class a glyph is, unless there is no such table.
    pub fn classify(&self, glyph: &mut Glyph) {
        if let Some(classes) = self.gdef.table(4) {
            glyph.class = class_of(classes, glyph.glyph) as u8;
        }
        glyph.attach = self.gdef.table(10).map_or(0, |classes| class_of(classes, glyph.glyph) as u8);
    }

    fn lookup(&self, index: u16) -> Option<Data<'a>> {
        let list = self.table.table(8)?;
        (index < list.u16(0)?).then(|| list.table(2 + 2 * usize::from(index)))?
    }

    /// Apply every lookup of the features asked for, in the table's order,
    /// each over the whole run.
    pub fn apply(&self, features: Features<'a>, asked: Asked<'_>, right: bool, run: &mut Run) {
        let mut masks = [0u32; LOOKUPS];
        let mut last = None;
        for &(tag, mask, rules) in asked {
            let mask = mask | u32::from(rules.manual_zwnj) << 31 | u32::from(rules.manual_zwj) << 30 | u32::from(rules.syllables) << 29;
            for lookup in self.lookups(features, tag) {
                if let Some(place) = masks.get_mut(usize::from(lookup)) {
                    *place |= mask;
                    last = last.max(Some(usize::from(lookup)));
                }
            }
        }
        let Some(last) = last else { return };
        for (index, &mask) in masks[..=last].iter().enumerate() {
            if mask != 0 {
                let rules = Rules { manual_zwnj: mask >> 31 != 0, manual_zwj: mask >> 30 & 1 != 0, syllables: mask >> 29 & 1 != 0 };
                self.apply_lookup(index as u16, mask & (1 << 29) - 1, rules, right, run);
            }
        }
    }

    fn pass<'r>(&self, lookup: Data<'a>, mask: u32, rules: Rules, right: bool, run: &'r mut Run) -> Option<Pass<'a, 'r>> {
        let flags = lookup.u16(2)?;
        let marks = if flags & 0x10 != 0 { lookup.u16(6 + 2 * usize::from(lookup.u16(4)?))? } else { 0 };
        Some(Pass { layout: *self, run, flags, marks, mask, rules, right, depth: 0 })
    }

    fn apply_lookup(&self, index: u16, mask: u32, rules: Rules, right: bool, run: &mut Run) {
        let Some(lookup) = self.lookup(index) else { return };
        let Some(mut pass) = self.pass(lookup, mask, rules, right, run) else { return };
        let backwards = !self.positions && kind_of(lookup) == Some(8);
        let mut at = if backwards { pass.run.count } else { 0 };
        loop {
            if backwards {
                let Some(before) = at.checked_sub(1) else { return };
                at = before;
            } else if at >= pass.run.count {
                return;
            }
            pass.run.work += 1;
            if pass.run.work > WORK {
                return;
            }
            let glyph = pass.run[at];
            let next = if glyph.mask & mask != 0 && !pass.ignores(&glyph) { pass.at(lookup, at) } else { None };
            if !backwards {
                at = next.unwrap_or(at + 1).max(at + usize::from(next.is_none()));
            }
        }
    }

    /// Whether a feature would change these glyphs, all of them together.
    pub fn would_change(&self, features: Features<'a>, tag: &[u8; 4], glyphs: &[u16]) -> bool {
        let looks = &Cell::new(0);
        let one = |lookup: u16| {
            let lookup = self.lookup(lookup)?;
            for table in subtables(lookup).take_while(|_| spend(looks)) {
                let (kind, table) = table?;
                if self.would(kind, table, glyphs, looks) == Some(true) {
                    return Some(true);
                }
            }
            None
        };
        self.lookups(features, tag).any(|lookup| one(lookup).is_some())
    }

    fn would(&self, kind: u16, table: Data<'a>, glyphs: &[u16], looks: &Cell<u32>) -> Option<bool> {
        let first = *glyphs.first()?;
        let rest = &glyphs[1..];
        // Sequences beginning at the glyph: any whose rest is the same.
        let sets = |at: usize, backtrack: bool, value: &dyn Fn(u16, u16) -> bool| {
            let set = table.table(at)?;
            up_to(set.u16(0)?, RULES).take_while(|_| spend(looks)).find(|&n| {
                let same = || {
                    let rule = set.table(2 + 2 * n)?;
                    let mut at = 0;
                    if backtrack {
                        at = 2 + 2 * usize::from(rule.u16(0)?);
                    }
                    let count = usize::from(rule.u16(at)?);
                    let from = if backtrack { at + 2 } else { 4 };
                    Some(count == glyphs.len() && rest.iter().enumerate().all(|(n, &g)| rule.u16(from + 2 * n).is_some_and(|v| value(v, g))))
                };
                same() == Some(true)
            })
        };
        Some(match (kind, table.u16(0)?) {
            (1..=3, _) => glyphs.len() == 1 && covered(table.table(2)?, first).is_some(),
            (4, 1) => {
                let set = table.table(6 + 2 * covered(table.table(2)?, first)?)?;
                up_to(set.u16(0)?, RULES).take_while(|_| spend(looks)).any(|n| {
                    set.table(2 + 2 * n).is_some_and(|lig| {
                        lig.u16(2) == Some(glyphs.len() as u16) && rest.iter().enumerate().all(|(n, &g)| lig.u16(4 + 2 * n) == Some(g))
                    })
                })
            }
            (5 | 6, 1) => sets(6 + 2 * covered(table.table(2)?, first)?, kind == 6, &|v, g| v == g).is_some(),
            (5, 2) => {
                covered(table.table(2)?, first)?;
                let classes = table.table(4)?;
                sets(8 + 2 * usize::from(class_of(classes, first)), false, &|v, g| v == class_of(classes, g)).is_some()
            }
            (6, 2) => {
                covered(table.table(2)?, first)?;
                let classes = table.table(6)?;
                sets(12 + 2 * usize::from(class_of(classes, first)), true, &|v, g| v == class_of(classes, g)).is_some()
            }
            (5 | 6, 3) => {
                let at = if kind == 5 { 2 } else { 4 + 2 * usize::from(table.u16(2)?) };
                let from = if kind == 5 { 6 } else { at + 2 };
                usize::from(table.u16(at)?) == glyphs.len()
                    && glyphs.iter().enumerate().all(|(n, &g)| table.table(from + 2 * n).is_some_and(|t| covered(t, g).is_some()))
            }
            _ => false,
        })
    }
}

/// Count one more of the looks a question is worth.
fn spend(looks: &Cell<u32>) -> bool {
    looks.set(looks.get() + 1);
    looks.get() <= LOOKS
}

/// What a lookup does, through an extension if that is what it is.
fn kind_of(lookup: Data<'_>) -> Option<u16> {
    subtables(lookup).next()?.map(|(kind, _)| kind)
}

fn subtables<'a>(lookup: Data<'a>) -> impl Iterator<Item = Option<(u16, Data<'a>)>> {
    let kind = lookup.u16(0).unwrap_or(0);
    up_to(lookup.u16(4).unwrap_or(0), SUBTABLES).map(move |n| {
        let table = lookup.table(6 + 2 * n)?;
        // The two tables number extensions differently; format 1 with a type
        // below them is one.
        if kind == 7 && table.u16(2)? <= 8 && table.u16(0)? == 1 && table.0.len() >= 8 || kind == 9 {
            return Some((table.u16(2)?, table.from(table.u32(4)? as usize)?));
        }
        Some((kind, table))
    })
}

/// A list of things a glyph must be, one for each place of a sequence.
#[derive(Clone, Copy)]
enum Wanted<'a> {
    Glyphs(Data<'a>),
    Classes(Data<'a>, Data<'a>),
    Coverages(Data<'a>, Data<'a>),
}

impl Wanted<'_> {
    fn is(self, n: usize, glyph: u16) -> bool {
        match self {
            Self::Glyphs(list) => list.u16(2 * n) == Some(glyph),
            Self::Classes(list, classes) => list.u16(2 * n) == Some(class_of(classes, glyph)),
            Self::Coverages(list, table) => list.table_in(table, n).is_some_and(|t| covered(t, glyph).is_some()),
        }
    }
}

impl<'a> Data<'a> {
    /// The table the `n`th offset here names, from the start of `table`.
    fn table_in(self, table: Data<'a>, n: usize) -> Option<Data<'a>> {
        table.from(usize::from(self.u16(2 * n).filter(|&offset| offset != 0)?))
    }
}

/// Glyphs a sequence matches at most.
const SEQUENCE: usize = 32;

const ZWNJ: u32 = 0x200c;
const ZWJ: u32 = 0x200d;

/// Characters that show nothing by themselves.
pub fn ignorable(ch: u32) -> bool {
    matches!(ch, 0xad | 0x34f | 0x61c | 0x17b4 | 0x17b5 | 0x180b..=0x180f | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x206f | 0xfe00..=0xfe0f | 0xfeff | 0xe0000..=0xe0fff)
}

/// Those of them that fonts have glyphs for, which matching doesn't pass over:
/// the ones that choose a Mongolian letter's look, and the letters of flags.
fn chooses(ch: u32) -> bool {
    matches!(ch, 0x180b..=0x180d | 0x180f | 0xe0020..=0xe007f)
}

impl<'a> Pass<'a, '_> {
    /// Whether the lookup passes over a glyph.
    fn ignores(&self, glyph: &Glyph) -> bool {
        let bit = match glyph.class { BASE => 2, LIGATURE => 4, MARK => 8, _ => 0 };
        if self.flags & bit != 0 {
            return true;
        }
        if glyph.class != MARK {
            return false;
        }
        if self.flags & 0x10 != 0 {
            let set = || {
                let sets = self.layout.gdef.table(12)?;
                let offset = sets.u32(4 + 4 * usize::from(self.marks))? as usize;
                covered(sets.from(offset)?, glyph.glyph)
            };
            return set().is_none();
        }
        self.flags >> 8 != 0 && u16::from(glyph.attach) != self.flags >> 8
    }

    /// Whether matching passes over a glyph that isn't what is wanted.
    fn skips(&self, glyph: &Glyph, context: bool) -> bool {
        let position = self.layout.positions;
        ignorable(glyph.ch) && !glyph.ligated && !chooses(glyph.ch)
            && (position || context && !self.rules.manual_zwnj || glyph.ch != ZWNJ)
            && (context || !self.rules.manual_zwj || glyph.ch != ZWJ)
    }

    /// The next glyph from `at` on, going `forward` or back, that `wanted`
    /// accepts, before any that stops the match.
    /// Any that it doesn't pass over, without `wanted`.
    fn find(&mut self, mut at: usize, forward: bool, context: bool, syllable: Option<u8>, wanted: Option<&dyn Fn(&Glyph) -> bool>) -> Option<usize> {
        loop {
            at = if forward { at + 1 } else { at.checked_sub(1)? };
            let glyph = *self.run.get(at)?;
            self.spend()?;
            if self.ignores(&glyph) {
                continue;
            }
            let same = !self.rules.syllables || syllable.is_none_or(|s| s == glyph.syllable);
            if same && (context || glyph.mask & self.mask != 0) 
                && wanted.map_or_else(|| !self.skips(&glyph, context), |wanted| wanted(&glyph))
            {
                return Some(at);
            }
            if !self.skips(&glyph, context) {
                return None;
            }
        }
    }

    /// Apply a lookup at one glyph: where to go on, if it did something.
    fn at(&mut self, lookup: Data<'a>, at: usize) -> Option<usize> {
        for table in subtables(lookup) {
            self.spend()?;
            let Some((kind, table)) = table else { continue };
            let done = if self.layout.positions { self.position(kind, table, at) } else { self.substitute(kind, table, at) };
            if done.is_some() {
                return done;
            }
        }
        None
    }

    /// Count one more look at a table; None once a run has had its share.
    fn spend(&mut self) -> Option<()> {
        self.run.work += 1;
        (self.run.work <= WORK).then_some(())
    }

    fn replace(&mut self, at: usize, glyph: u16) {
        let one = &mut self.run[at];
        one.glyph = glyph;
        one.substituted = true;
        self.layout.classify(one);
    }

    fn substitute(&mut self, kind: u16, table: Data<'a>, at: usize) -> Option<usize> {
        let glyph = self.run[at].glyph;
        match kind {
            1 => {
                let n = covered(table.table(2)?, glyph)?;
                let to = match table.u16(0)? {
                    1 => glyph.wrapping_add(table.u16(4)?),
                    2 if n < usize::from(table.u16(4)?) => table.u16(6 + 2 * n)?,
                    _ => return None,
                };
                self.replace(at, to);
                Some(at + 1)
            }
            2 => self.multiply(table.table(6 + 2 * covered(table.table(2)?, glyph)?)?, at),
            3 => {
                let set = table.table(6 + 2 * covered(table.table(2)?, glyph)?)?;
                self.replace(at, set.u16(2)?);
                Some(at + 1)
            }
            4 => {
                let set = table.table(6 + 2 * covered(table.table(2)?, glyph)?)?;
                up_to(set.u16(0)?, RULES).find_map(|n| {
                    self.spend()?;
                    self.ligate(set.table(2 + 2 * n)?, at)
                })
            }
            5 | 6 => self.context(kind == 6, table, at),
            8 => {
                let n = covered(table.table(2)?, glyph)?;
                let back = usize::from(table.u16(4)?);
                let ahead = 6 + 2 * back;
                let count = usize::from(table.u16(ahead)?);
                self.around(at, false, back, Wanted::Coverages(table.from(6)?, table))?;
                self.around(at, true, count, Wanted::Coverages(table.from(ahead + 2)?, table))?;
                let to = ahead + 2 + 2 * count;
                (n < usize::from(table.u16(to)?)).then_some(())?;
                self.replace(at, table.u16(to + 2 + 2 * n)?);
                Some(at + 1)
            }
            _ => None,
        }
    }

    /// One glyph becomes several, or none.
    fn multiply(&mut self, sequence: Data<'a>, at: usize) -> Option<usize> {
        let count = usize::from(sequence.u16(0)?);
        if count == 0 {
            self.run.remove(at);
            return Some(at);
        }
        if self.run.count + count - 1 > MOST {
            return None;
        }
        let one = self.run[at];
        for n in 1..count {
            self.run.insert(at + n, one);
        }
        for n in 0..count {
            self.replace(at + n, sequence.u16(2 + 2 * n)?);
            if count > 1 {
                let glyph = &mut self.run[at + n];
                glyph.multiplied = true;
                // Marks join the last of them.
                if one.lig == 0 {
                    (glyph.part, glyph.whole) = (n as u8, false);
                }
            }
        }
        Some(at + count)
    }

    fn ligate(&mut self, ligature: Data<'a>, at: usize) -> Option<usize> {
        let to = ligature.u16(0)?;
        let count = usize::from(ligature.u16(2)?);
        if count == 0 || count > SEQUENCE {
            return None;
        }
        if count == 1 {
            self.replace(at, to);
            self.run[at].ligated = true;
            return Some(at + 1);
        }
        let mut places = [0; SEQUENCE];
        let first = self.run[at];
        self.input(at, count, Wanted::Glyphs(ligature.from(4)?), false, &mut places)?;
        let parts = |glyph: &Glyph| if glyph.whole && glyph.class == LIGATURE { glyph.part.max(1) } else { 1 };
        let marks = places[..count].iter().all(|&n| self.run[n].class == MARK);
        let based = !marks && first.class == BASE && places[1..count].iter().all(|&n| self.run[n].class == MARK);
        let total = places[..count].iter().map(|&n| parts(&self.run[n])).fold(0u8, u8::saturating_add);
        let own = if marks || based { None } else { Some(self.run.new_lig()) };
        // Marks between the parts go with the part before them.
        let (mut last_lig, mut last_parts, mut so_far) = (first.lig, parts(&first), parts(&first));
        let cluster = places[..count].iter().map(|&n| self.run[n].cluster).min()?;
        let mut from = at + 1;
        for &n in &places[1..count] {
            for between in from..n {
                let glyph = &mut self.run[between];
                if let Some(own) = own {
                    let part = match glyph.component() { 0 => last_parts, part => part };
                    (glyph.lig, glyph.part, glyph.whole) = (own, so_far - last_parts + part.min(last_parts), false);
                }
                glyph.cluster = glyph.cluster.min(cluster);
            }
            let glyph = self.run[n];
            (last_lig, last_parts) = (glyph.lig, parts(&glyph));
            so_far = so_far.saturating_add(last_parts);
            from = n + 1;
        }
        if let Some(own) = own && last_lig != 0 {
            for after in from..self.run.count {
                let glyph = &mut self.run[after];
                if glyph.lig != last_lig || glyph.component() == 0 {
                    break;
                }
                (glyph.lig, glyph.part) = (own, so_far - last_parts + glyph.part.min(last_parts));
            }
        }
        self.replace(at, to);
        let glyph = &mut self.run[at];
        (glyph.ligated, glyph.multiplied, glyph.cluster) = (true, false, cluster);
        if let Some(own) = own {
            (glyph.lig, glyph.part, glyph.whole) = (own, total, true);
            if glyph.class == 0 {
                glyph.class = LIGATURE;
            }
        }
        for &n in places[1..count].iter().rev() {
            self.run.remove(n);
        }
        Some(places[count - 1] + 1 - (count - 1))
    }

    /// Match the rest of a sequence that begins at `at`.
    fn input(&mut self, at: usize, count: usize, wanted: Wanted<'a>, from_first: bool, places: &mut [usize; SEQUENCE]) -> Option<()> {
        if count == 0 || count > SEQUENCE {
            return None;
        }
        places[0] = at;
        let syllable = Some(self.run[at].syllable);
        for n in 1..count {
            places[n] = self.find(places[n - 1], true, false, syllable, Some(&|glyph| wanted.is(n - usize::from(!from_first), glyph.glyph)))?;
        }
        // Glyphs on different ligatures, or parts of one, don't go together,
        // unless the ligature the first is on is passed over.
        let first = self.run[at];
        let on = |glyph: &Glyph| glyph.lig != 0 && glyph.component() != 0;
        let apart = places[1..count].iter().map(|&n| self.run[n]).any(|glyph| {
            if on(&first) { (glyph.lig, glyph.component()) != (first.lig, first.component()) } else { on(&glyph) && glyph.lig != first.lig }
        });
        if apart {
            let base = self.run[..at].iter().rev().take_while(|glyph| glyph.lig == first.lig).find(|glyph| glyph.component() == 0);
            (on(&first) && base.is_some_and(|base| self.ignores(base) || self.skips(base, false))).then_some(())?;
        }
        Some(())
    }

    /// Match what is before or after a sequence.
    fn around(&mut self, mut at: usize, forward: bool, count: usize, wanted: Wanted<'a>) -> Option<()> {
        let syllable = Some(self.run[at].syllable);
        for n in 0..count {
            at = self.find(at, forward, true, syllable, Some(&|glyph| wanted.is(n, glyph.glyph)))?;
        }
        Some(())
    }

    /// Contextual lookups: others, at places of a sequence, if it and what
    /// is around it match.
    fn context(&mut self, chained: bool, table: Data<'a>, at: usize) -> Option<usize> {
        let glyph = self.run[at].glyph;
        match table.u16(0)? {
            format @ (1 | 2) => {
                let n = covered(table.table(2)?, glyph)?;
                let none = Data::NONE;
                let (classes, sets) = match (format, chained) {
                    (1, _) => ([none; 3], 4),
                    (_, false) => ([none, table.table(4)?, none], 6),
                    _ => ([table.table(4).unwrap_or(none), table.table(6)?, table.table(8).unwrap_or(none)], 10),
                };
                let n = if format == 1 { n } else { class_of(classes[1], glyph).into() };
                if n >= usize::from(table.u16(sets)?) {
                    return None;
                }
                let set = table.table(sets + 2 + 2 * n)?;
                let wanted = |list, classes| if format == 1 { Wanted::Glyphs(list) } else { Wanted::Classes(list, classes) };
                up_to(set.u16(0)?, RULES).find_map(|n| {
                    self.spend()?;
                    let rule = set.table(2 + 2 * n)?;
                    if !chained {
                        let (count, lookups) = (usize::from(rule.u16(0)?), rule.u16(2)?);
                        let after = 4 + 2 * count.checked_sub(1)?;
                        return self.sequence(at, count, wanted(rule.from(4)?, classes[1]), false, None, (rule.from(after)?, lookups));
                    }
                    let back = usize::from(rule.u16(0)?);
                    let input = 2 + 2 * back;
                    let count = usize::from(rule.u16(input)?);
                    let ahead = input + 2 + 2 * count.checked_sub(1)?;
                    let after = usize::from(rule.u16(ahead)?);
                    let lookups = ahead + 2 + 2 * after;
                    self.sequence(
                        at, count, wanted(rule.from(input + 2)?, classes[1]), false,
                        Some(((back, wanted(rule.from(2)?, classes[0])), (after, wanted(rule.from(ahead + 2)?, classes[2])))),
                        (rule.from(lookups + 2)?, rule.u16(lookups)?),
                    )
                })
            }
            3 => {
                let list = |at| Some(Wanted::Coverages(table.from(at)?, table));
                let (input, around) = if chained {
                    let back = usize::from(table.u16(2)?);
                    let input = 4 + 2 * back;
                    let ahead = input + 2 + 2 * usize::from(table.u16(input)?);
                    (input, Some(((back, list(4)?), (usize::from(table.u16(ahead)?), list(ahead + 2)?))))
                } else {
                    (2, None)
                };
                let count = usize::from(table.u16(input)?);
                let (from, lookups, records) = if let Some((_, (after, _))) = around {
                    let lookups = input + 2 + 2 * count + 2 + 2 * after;
                    (input + 2, lookups, lookups + 2)
                } else {
                    (6, 4, 6 + 2 * count)
                };
                covered(table.table(from)?, glyph)?;
                self.sequence(at, count, list(from)?, true, around, (table.from(records)?, table.u16(lookups)?))
            }
            _ => None,
        }
    }

    #[allow(clippy::type_complexity)]
    fn sequence(
        &mut self, at: usize, count: usize, input: Wanted<'a>, from_first: bool,
        around: Option<((usize, Wanted<'a>), (usize, Wanted<'a>))>, (records, lookups): (Data<'a>, u16),
    ) -> Option<usize> {
        let mut places = [0; SEQUENCE];
        self.input(at, count, input, from_first, &mut places)?;
        let mut end = places[count - 1] + 1;
        if let Some(((back, before), (ahead, after))) = around {
            self.around(places[count - 1], true, ahead, after)?;
            self.around(at, false, back, before)?;
        }
        if self.depth >= 6 {
            return Some(end);
        }
        let mut count = count;
        for n in 0..usize::from(lookups) {
            let (Some(index), Some(lookup)) = (records.u16(4 * n), records.u16(4 * n + 2)) else { break };
            let index = usize::from(index);
            if index >= count || places[index] >= self.run.count {
                continue;
            }
            let Some(lookup) = self.layout.lookup(lookup) else { continue };
            let before = self.run.count;
            {
                let Some(mut pass) = self.layout.pass(lookup, self.mask, self.rules, self.right, self.run) else { continue };
                pass.depth = self.depth + 1;
                let glyph = pass.run[places[index]];
                if pass.ignores(&glyph) || pass.at(lookup, places[index]).is_none() {
                    continue;
                }
            }
            // Places after it move with what it added or took.
            let now = self.run.count;
            if now > before {
                let more = now - before;
                let more_places = more.min(SEQUENCE - count);
                places.copy_within(index + 1..count, index + 1 + more_places);
                for k in 1..=more_places {
                    places[index + k] = places[index] + k;
                }
                count += more_places;
                for place in &mut places[index + 1 + more_places..count] {
                    *place += more;
                }
                end += more;
            } else if now < before {
                let fewer = (before - now).min(count - index - 1);
                places.copy_within(index + 1 + fewer..count, index + 1);
                count -= fewer;
                for place in &mut places[index + 1..count] {
                    *place = place.saturating_sub(before - now);
                }
                end = end.saturating_sub(before - now).max(places[index]);
            }
        }
        Some(end.min(self.run.count).max(at))
    }

    fn position(&mut self, kind: u16, table: Data<'a>, at: usize) -> Option<usize> {
        let glyph = self.run[at].glyph;
        match kind {
            1 => {
                let n = covered(table.table(2)?, glyph)?;
                let format = table.u16(4)?;
                let size = 2 * format.count_ones() as usize;
                let from = match table.u16(0)? { 1 => 6, 2 if n < usize::from(table.u16(6)?) => 8 + size * n, _ => return None };
                self.adjust(at, format, table.from(from)?);
                Some(at + 1)
            }
            2 => self.pair(table, at),
            3 => self.cursive(table, at),
            4..=6 => self.mark(kind, table, at),
            7 | 8 => self.context(kind == 8, table, at),
            _ => None,
        }
    }

    fn adjust(&mut self, at: usize, format: u16, value: Data<'a>) {
        let mut n = 0;
        for bit in 0..4 {
            if format & 1 << bit == 0 {
                continue;
            }
            let by = value.i16(2 * n).unwrap_or(0);
            n += 1;
            let glyph = &mut self.run[at];
            match bit {
                0 => glyph.dx = glyph.dx.wrapping_add(by),
                1 => glyph.dy = glyph.dy.wrapping_add(by),
                2 => glyph.advance = glyph.advance.wrapping_add(by),
                _ => {}
            }
        }
    }

    fn pair(&mut self, table: Data<'a>, at: usize) -> Option<usize> {
        let glyph = self.run[at].glyph;
        let n = covered(table.table(2)?, glyph)?;
        let next = self.find(at, true, false, None, None)?;
        let second = self.run[next].glyph;
        let (one, two) = (table.u16(4)?, table.u16(6)?);
        let (len_one, len_two) = (2 * one.count_ones() as usize, 2 * two.count_ones() as usize);
        let values = match table.u16(0)? {
            1 => {
                let set = table.table(10 + 2 * n)?;
                let size = 2 + len_one + len_two;
                let count = usize::from(set.u16(0)?);
                let (mut low, mut high) = (0, count);
                while low < high {
                    let middle = (low + high) / 2;
                    if set.u16(2 + size * middle)? < second { low = middle + 1 } else { high = middle }
                }
                (low < count && set.u16(2 + size * low)? == second).then_some(())?;
                set.from(4 + size * low)?
            }
            2 => {
                let (a, b) = (class_of(table.table(8)?, glyph), class_of(table.table(10)?, second));
                let (rows, columns) = (table.u16(12)?, table.u16(14)?);
                (a < rows && b < columns).then_some(())?;
                table.from(16 + (len_one + len_two) * (usize::from(a) * usize::from(columns) + usize::from(b)))?
            }
            _ => return None,
        };
        self.adjust(at, one, values);
        self.adjust(next, two, values.from(len_one)?);
        Some(if two != 0 { next + 1 } else { next })
    }

    fn cursive(&mut self, table: Data<'a>, at: usize) -> Option<usize> {
        let coverage = table.table(2)?;
        let entry = table.table(6 + 4 * covered(coverage, self.run[at].glyph)?)?;
        let before = self.find(at, false, false, None, None)?;
        let exit = table.table(6 + 4 * covered(coverage, self.run[before].glyph)? + 2)?;
        let ((entry_x, entry_y), (exit_x, exit_y)) = (anchor(entry)?, anchor(exit)?);
        if self.right {
            let d = exit_x.wrapping_add(self.run[before].dx);
            self.run[before].advance = self.run[before].advance.wrapping_sub(d);
            self.run[before].dx = self.run[before].dx.wrapping_sub(d);
            self.run[at].advance = entry_x.wrapping_add(self.run[at].dx);
        } else {
            self.run[before].advance = exit_x.wrapping_add(self.run[before].dx);
            let d = entry_x.wrapping_add(self.run[at].dx);
            self.run[at].advance = self.run[at].advance.wrapping_sub(d);
            self.run[at].dx = self.run[at].dx.wrapping_sub(d);
        }
        // Which of the two moves up or down to meet the other.
        let (child, parent, mut dy) = (before, at, entry_y.wrapping_sub(exit_y));
        let (child, parent) = if self.flags & 1 != 0 { (child, parent) } else { dy = dy.wrapping_neg(); (parent, child) };
        // The other's own chain must not lead back.
        let mut up = parent;
        for _ in 0..MOST {
            let link = self.run[up].on;
            if link == 0 || !self.run[up].cursive { break }
            up = up.checked_add_signed(link.into()).filter(|&n| n < self.run.count)?;
            if up == child { self.run[parent].on = 0; break }
        }
        let glyph = &mut self.run[child];
        (glyph.on, glyph.cursive, glyph.dy) = ((parent as isize - child as isize) as i16, true, dy);
        Some(at + 1)
    }

    fn mark(&mut self, kind: u16, table: Data<'a>, at: usize) -> Option<usize> {
        let own = covered(table.table(2)?, self.run[at].glyph)?;
        let mut to = at;
        loop {
            to = to.checked_sub(1)?;
            let glyph = self.run[to];
            if kind == 6 {
                // The mark before it, by the lookup's own flags.
                if self.ignores(&glyph) || self.skips(&glyph, false) { continue }
                if glyph.class != MARK { return None }
                let mark = self.run[at];
                let (a, b) = ((mark.lig, mark.component()), (glyph.lig, glyph.component()));
                let together = if a.0 == b.0 { a.0 == 0 || a.1 == b.1 } else { a.0 > 0 && a.1 == 0 || b.0 > 0 && b.1 == 0 };
                together.then_some(())?;
                break;
            }
            if glyph.class == MARK || self.skips(&glyph, false) { continue }
            // Only the last of the glyphs one became, unless there are marks
            // between.
            if kind == 4 && glyph.multiplied && glyph.component() != 0 && to > 0 && self.run[to - 1].multiplied
                && self.run[to - 1].class != MARK && self.run[to - 1].component() + 1 == glyph.part && covered(table.table(4)?, glyph.glyph).is_none()
            {
                continue;
            }
            break;
        }
        let base = covered(table.table(4)?, self.run[to].glyph)?;
        let classes = usize::from(table.u16(6)?);
        let marks = table.table(8)?;
        let bases = table.table(10)?;
        (own < usize::from(marks.u16(0)?) && base < usize::from(bases.u16(0)?)).then_some(())?;
        let class = usize::from(marks.u16(2 + 4 * own)?);
        (class < classes).then_some(())?;
        let mark_anchor = anchor(marks.table(4 + 4 * own)?)?;
        let base_anchor = if kind == 5 {
            let ligature = bases.table(2 + 2 * base)?;
            let parts = usize::from(ligature.u16(0)?);
            let (mark, on) = (self.run[at], self.run[to]);
            let part = if on.lig != 0 && on.lig == mark.lig && mark.component() > 0 { usize::from(mark.part).min(parts) } else { parts };
            ligature.table(2 + 2 * (classes * part.checked_sub(1)? + class))?
        } else {
            bases.table(2 + 2 * (classes * base + class))?
        };
        let base_anchor = anchor(base_anchor)?;
        let height = self.run[to].dy;
        let glyph = &mut self.run[at];
        glyph.dx = base_anchor.0.wrapping_sub(mark_anchor.0);
        glyph.dy = base_anchor.1.wrapping_sub(mark_anchor.1).wrapping_add(height);
        (glyph.on, glyph.cursive) = ((to as isize - at as isize) as i16, false);
        Some(at + 1)
    }
}

fn anchor(table: Data<'_>) -> Option<(i16, i16)> {
    Some((table.i16(2)?, table.i16(4)?))
}

/// Turn what glyphs stand on into where they are. A mark is at the height
/// what it stands on had when the font put it there; only a cursive join
/// moves both.
pub fn settle(run: &mut Run, right: bool) {
    for at in (0..run.count).rev() {
        let base = at.checked_add_signed(run[at].on.into()).filter(|&to| to < at && !run[at].cursive);
        if let Some(base) = base {
            run[at].dy = run[at].dy.wrapping_sub(run[base].dy);
        }
    }
    for at in 0..run.count {
        settle_one(run, at, right, 0);
    }
}

fn settle_one(run: &mut Run, at: usize, right: bool, depth: usize) {
    let on = core::mem::take(&mut run[at].on);
    if on == 0 || depth > 32 {
        return;
    }
    let Some(to) = at.checked_add_signed(on.into()).filter(|&to| to < run.count) else { return };
    settle_one(run, to, right, depth + 1);
    let base = run[to];
    if run[at].cursive {
        run[at].dy = run[at].dy.wrapping_add(base.dy);
        return;
    }
    let between: i16 = if right {
        run[to + 1..=at].iter().fold(0, |sum, glyph| sum.wrapping_add(glyph.advance))
    } else {
        run[to..at].iter().fold(0, |sum, glyph| sum.wrapping_sub(glyph.advance))
    };
    let glyph = &mut run[at];
    glyph.dx = glyph.dx.wrapping_add(base.dx).wrapping_add(between);
    glyph.dy = glyph.dy.wrapping_add(base.dy);
}
