//! The order text is shown in when it runs both ways: the Unicode
//! Bidirectional Algorithm (UAX #9, Unicode 15.1), for one line at a time
//! (ADR-0447). The caller gives the memory; nothing here allocates.

use crate::unicode_text::{bidi_class, bracket};

/// The classes, as [`bidi_class`] numbers them.
mod class {
    pub const L: u8 = 0;
    pub const R: u8 = 1;
    pub const AL: u8 = 2;
    pub const EN: u8 = 3;
    pub const ES: u8 = 4;
    pub const ET: u8 = 5;
    pub const AN: u8 = 6;
    pub const CS: u8 = 7;
    pub const NSM: u8 = 8;
    pub const BN: u8 = 9;
    pub const B: u8 = 10;
    pub const S: u8 = 11;
    pub const WS: u8 = 12;
    pub const ON: u8 = 13;
    pub const LRE: u8 = 14;
    pub const LRO: u8 = 15;
    pub const RLE: u8 = 16;
    pub const RLO: u8 = 17;
    pub const PDF: u8 = 18;
    pub const LRI: u8 = 19;
    pub const RLI: u8 = 20;
    pub const FSI: u8 = 21;
    pub const PDI: u8 = 22;
}
use class::*;

/// The deepest explicit level.
const DEPTH: u8 = 125;
/// Brackets kept open at once (BD16).
const OPEN: usize = 63;
/// Characters rule X9 leaves out of the text have this level.
pub const REMOVED: u8 = 0xff;

/// The way a line runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Base {
    Left,
    Right,
    /// As its first letter does.
    Auto,
}

/// Whether anything in `text` could run from right to left, or change how
/// the rest does. Without it, characters stand as they come.
pub fn needed(text: impl IntoIterator<Item = char>) -> bool {
    text.into_iter().any(|ch| ch >= '\u{590}' && matches!(bidi_class(ch), R | AL | AN | RLE | RLO | RLI))
}

/// One character of a line: its class, as the rules change it, and what it
/// was.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unit {
    class: u8,
    was: u8,
    /// What isolates and brackets need: the place of the other of a pair,
    /// one more than its index.
    pair: u16,
}

impl Unit {
    pub const NONE: Self = Self { class: 0, was: 0, pair: 0 };
}

const fn isolate(class: u8) -> bool {
    matches!(class, LRI | RLI | FSI)
}

const fn removed(class: u8) -> bool {
    matches!(class, LRE | LRO | RLE | RLO | PDF | BN)
}

/// Neutrals and isolate marks (NI).
const fn neutral(class: u8) -> bool {
    matches!(class, B | S | WS | ON | LRI | RLI | FSI | PDI)
}

/// The level of each character of `text` as a line, and the line's own
/// level. `levels` and `units` have room for them all, at most 65,535; None
/// otherwise. A line separator within the text ends nothing.
pub fn levels(text: &[char], base: Base, levels: &mut [u8], units: &mut [Unit]) -> Option<u8> {
    let count = text.len();
    if count > usize::from(u16::MAX) - 1 || levels.len() < count || units.len() < count {
        return None;
    }
    let (levels, units) = (&mut levels[..count], &mut units[..count]);
    for (unit, &ch) in units.iter_mut().zip(text) {
        let class = bidi_class(ch);
        *unit = Unit { class, was: class, pair: 0 };
    }
    Some(resolve(text, base, levels, units))
}

fn resolve(text: &[char], base: Base, levels: &mut [u8], units: &mut [Unit]) -> u8 {
    match_isolates(units);
    let line = match base {
        Base::Left => 0,
        Base::Right => 1,
        Base::Auto => first_strong(units, 0, units.len()).unwrap_or(0),
    };
    explicit(line, levels, units);
    sequences(text, line, levels, units);
    // L1: separators, and blanks before them and at the end, have the line's
    // level.
    let mut trailing = true;
    for (level, unit) in levels.iter_mut().zip(units.iter()).rev() {
        match unit.was {
            B | S => { *level = line; trailing = true }
            WS | LRI | RLI | FSI | PDI if trailing => *level = line,
            class if removed(class) => {}
            _ => trailing = false,
        }
    }
    line
}

/// BD9: which PDI ends which isolate.
fn match_isolates(units: &mut [Unit]) {
    // The open isolates are chained through `pair` until they are matched.
    let mut open = 0u16;
    for at in 0..units.len() {
        match units[at].class {
            class if isolate(class) => {
                units[at].pair = open;
                open = at as u16 + 1;
            }
            PDI if open != 0 => {
                let start = usize::from(open) - 1;
                open = units[start].pair;
                units[start].pair = at as u16 + 1;
                units[at].pair = start as u16 + 1;
            }
            _ => {}
        }
    }
    while open != 0 {
        let start = usize::from(open) - 1;
        open = core::mem::take(&mut units[start].pair);
    }
}

/// P2 and P3: the level the first strong character asks for.
fn first_strong(units: &[Unit], from: usize, to: usize) -> Option<u8> {
    let mut at = from;
    while at < to {
        match units[at].class {
            L => return Some(0),
            R | AL => return Some(1),
            class if isolate(class) => match units[at].pair {
                0 => return None,
                end => at = usize::from(end) - 1,
            },
            _ => {}
        }
        at += 1;
    }
    None
}

/// X1 to X8, and X9: removed characters have the level [`REMOVED`].
fn explicit(line: u8, levels: &mut [u8], units: &mut [Unit]) {
    #[derive(Clone, Copy)]
    struct Status {
        level: u8,
        forced: Option<u8>,
        isolate: bool,
    }
    let mut stack = [Status { level: line, forced: None, isolate: false }; DEPTH as usize + 2];
    let mut top = 0;
    let (mut lost_isolates, mut lost_embeddings, mut isolates) = (0u32, 0u32, 0u32);
    for at in 0..units.len() {
        let last = stack[top];
        let next = |right: bool| {
            let up = last.level + 1;
            if (up & 1 == 1) == right { up } else { up + 1 }
        };
        let class = units[at].class;
        match class {
            LRE | LRO | RLE | RLO => {
                levels[at] = REMOVED;
                let level = next(matches!(class, RLE | RLO));
                if level <= DEPTH && lost_isolates == 0 && lost_embeddings == 0 {
                    top += 1;
                    let forced = match class { LRO => Some(L), RLO => Some(R), _ => None };
                    stack[top] = Status { level, forced, isolate: false };
                } else if lost_isolates == 0 {
                    lost_embeddings += 1;
                }
            }
            LRI | RLI | FSI => {
                levels[at] = last.level;
                if let Some(forced) = last.forced {
                    units[at].class = forced;
                }
                let right = match class {
                    FSI => {
                        let end = match units[at].pair { 0 => units.len(), end => usize::from(end) - 1 };
                        first_strong(units, at + 1, end) == Some(1)
                    }
                    _ => class == RLI,
                };
                let level = next(right);
                if level <= DEPTH && lost_isolates == 0 && lost_embeddings == 0 {
                    isolates += 1;
                    top += 1;
                    stack[top] = Status { level, forced: None, isolate: true };
                } else {
                    lost_isolates += 1;
                }
            }
            PDI => {
                if lost_isolates > 0 {
                    lost_isolates -= 1;
                } else if isolates > 0 {
                    lost_embeddings = 0;
                    while !stack[top].isolate {
                        top -= 1;
                    }
                    top -= 1;
                    isolates -= 1;
                }
                levels[at] = stack[top].level;
                if let Some(forced) = stack[top].forced {
                    units[at].class = forced;
                }
            }
            PDF => {
                levels[at] = REMOVED;
                if lost_isolates > 0 {
                } else if lost_embeddings > 0 {
                    lost_embeddings -= 1;
                } else if !last.isolate && top > 0 {
                    top -= 1;
                }
            }
            BN => levels[at] = REMOVED,
            B => levels[at] = line,
            _ => {
                levels[at] = last.level;
                if let Some(forced) = last.forced {
                    units[at].class = forced;
                }
            }
        }
    }
}

/// An isolating run sequence (BD13): its characters one after another,
/// without those X9 removed.
#[derive(Clone, Copy)]
struct Sequence {
    first: usize,
}

impl Sequence {
    /// The character after `at`, in this level run or the one the isolate
    /// at its end goes on in.
    fn after(self, at: usize, levels: &[u8], units: &[Unit]) -> Option<usize> {
        let next = (at + 1..levels.len()).find(|&n| levels[n] != REMOVED);
        if let Some(next) = next.filter(|&next| levels[next] == levels[at]) {
            return Some(next);
        }
        // Past what an isolate holds, to what ends it on the same level.
        match units[at].pair {
            end if end != 0 && isolate(units[at].was) => Some(usize::from(end) - 1),
            _ => None,
        }
    }
}

/// X10: resolve each isolating run sequence, whose characters then have
/// their final levels.
fn sequences(text: &[char], line: u8, levels: &mut [u8], units: &mut [Unit]) {
    // The levels change only where a sequence is done; this is what the runs
    // are found by, so they are kept beside it until the end.
    let mut before: Option<usize> = None;
    for at in 0..text.len() {
        if levels[at] == REMOVED {
            continue;
        }
        let level = unmarked(levels[at]);
        let starts = before.is_none_or(|b| unmarked(levels[b]) != level);
        // A PDI that ends an isolate belongs to the sequence before it.
        let goes_on = units[at].was == PDI && units[at].pair != 0;
        if starts && !goes_on && levels[at] & DONE == 0 {
            let start_of = before.map_or(line, |b| unmarked(levels[b])).max(level) & 1;
            sequence(text, Sequence { first: at }, start_of, line, levels, units);
        }
        before = Some(at);
    }
    // I1 and I2, by the classes the sequences left.
    for at in 0..text.len() {
        if levels[at] == REMOVED {
            continue;
        }
        let level = unmarked(levels[at]);
        levels[at] = level + match (level & 1, units[at].class) {
            (0, R) => 1,
            (0, AN | EN) => 2,
            (1, L | AN | EN) => 1,
            _ => 0,
        };
    }
}

/// Marks the level of a character whose sequence was resolved: levels are at
/// most 126.
const DONE: u8 = 0x80;

fn unmarked(level: u8) -> u8 {
    level & !DONE
}

fn sequence(text: &[char], all: Sequence, start_of: u8, line: u8, levels: &mut [u8], units: &mut [Unit]) {
    let level = levels[all.first];
    let side = |odd: u8| if odd & 1 == 1 { R } else { L };
    let start = side(start_of);
    // What follows the sequence decides its end.
    let mut last = all.first;
    while let Some(next) = all.after(last, levels, units) {
        last = next;
    }
    let after = if isolate(units[last].was) && units[last].pair == 0 {
        line
    } else {
        (last + 1..levels.len()).find(|&n| levels[n] != REMOVED).map_or(line, |n| unmarked(levels[n]))
    };
    let end = side(level.max(after));

    // W1 to W3.
    let (mut before, mut strong) = (start, start);
    let mut at = Some(all.first);
    while let Some(n) = at {
        let mut class = units[n].class;
        if class == NSM {
            class = if isolate(before) || before == PDI { ON } else { before };
        }
        before = class;
        match class {
            EN if strong == AL => class = AN,
            L | R => strong = class,
            AL => { strong = AL; class = R }
            _ => {}
        }
        units[n].class = class;
        at = all.after(n, levels, units);
    }
    // W4 to W7.
    let mut strong = start;
    let mut at = Some(all.first);
    // `number`: what is before is a European number, or terminators that
    // became part of one; a separator goes by what was there (W4 before W5).
    let (mut before, mut number, mut terminators) = (start, false, None);
    while let Some(n) = at {
        let next = all.after(n, levels, units);
        let mut class = units[n].class;
        if (class == ES && before == EN || class == CS && matches!(before, EN | AN))
            && next.is_some_and(|next| units[next].class == before)
        {
            class = before;
        }
        // Terminators beside European numbers are part of them.
        match class {
            ET if number => {
                units[n].class = if strong == L { L } else { EN };
                (before, at) = (ET, next);
                continue;
            }
            ET => {
                terminators.get_or_insert(n);
                units[n].class = ON;
                (before, at) = (ET, next);
                continue;
            }
            _ => {}
        }
        if class == EN {
            let mut from = terminators;
            while let Some(m) = from.filter(|&m| m != n) {
                units[m].class = if strong == L { L } else { EN };
                from = all.after(m, levels, units);
            }
        }
        terminators = None;
        before = class;
        number = class == EN;
        units[n].class = match class {
            ES | CS => ON,
            EN if strong == L => L,
            L | R => { strong = class; class }
            _ => class,
        };
        at = next;
    }

    brackets(text, all, start, levels, units);

    // N1 and N2.
    let mut before = start;
    let mut at = Some(all.first);
    while let Some(n) = at {
        let class = units[n].class;
        if !neutral(class) {
            before = if matches!(class, EN | AN) { R } else { class };
            at = all.after(n, levels, units);
            continue;
        }
        let mut to = Some(n);
        while let Some(m) = to.filter(|&m| neutral(units[m].class)) {
            to = all.after(m, levels, units);
        }
        let follows = to.map_or(end, |m| if units[m].class == L { L } else { R });
        let class = if before == follows { before } else { side(level) };
        let mut from = Some(n);
        while from != to {
            let Some(m) = from else { break };
            from = all.after(m, levels, units);
            units[m].class = class;
        }
        at = to;
    }
    // Done, level unchanged until every sequence is.
    let mut at = Some(all.first);
    while let Some(n) = at {
        at = all.after(n, levels, units);
        levels[n] |= DONE;
    }
}

/// N0: brackets that enclose something strong run the way it does.
fn brackets(text: &[char], all: Sequence, start: u8, levels: &[u8], units: &mut [Unit]) {
    let along = if levels[all.first] & 1 == 1 { R } else { L };
    let same = |ch: char| match ch { '\u{2329}' => '\u{3008}', '\u{232a}' => '\u{3009}', ch => ch };
    // BD16.
    let mut open = [(0u16, '\0'); OPEN];
    let mut depth = 0;
    let mut any = false;
    let mut at = Some(all.first);
    while let Some(n) = at {
        at = all.after(n, levels, units);
        if units[n].class != ON || isolate(units[n].was) || units[n].was == PDI {
            continue;
        }
        units[n].pair = 0;
        let Some((other, opens)) = bracket(text[n]) else { continue };
        if opens {
            if depth == OPEN {
                break;
            }
            open[depth] = (n as u16, same(other));
            depth += 1;
        } else if let Some(m) = open[..depth].iter().rposition(|&(_, closes)| closes == same(text[n])) {
            units[usize::from(open[m].0)].pair = n as u16 + 1;
            depth = m;
            any = true;
        }
    }
    if !any {
        return;
    }
    let strong = |class: u8| match class { L => Some(L), R | EN | AN => Some(R), _ => None };
    let mut before = start;
    let mut at = Some(all.first);
    while let Some(n) = at {
        let next = all.after(n, levels, units);
        let bracketed = units[n].class == ON && !isolate(units[n].was) && units[n].was != PDI && units[n].pair != 0;
        if bracketed {
            let closes = usize::from(units[n].pair) - 1;
            let (mut same_way, mut other_way) = (false, false);
            let mut inside = next;
            while let Some(m) = inside.filter(|&m| m != closes) {
                match strong(units[m].class) {
                    Some(class) if class == along => same_way = true,
                    Some(_) => other_way = true,
                    None => {}
                }
                inside = all.after(m, levels, units);
            }
            let way = if same_way {
                Some(along)
            } else if other_way {
                Some(if before == along { along } else { before })
            } else {
                None
            };
            if let Some(way) = way {
                for one in [n, closes] {
                    units[one].class = way;
                    // Marks after a bracket go with it.
                    let mut mark = all.after(one, levels, units);
                    while let Some(m) = mark.filter(|&m| units[m].was == NSM) {
                        units[m].class = way;
                        mark = all.after(m, levels, units);
                    }
                }
            }
        }
        if let Some(class) = strong(units[n].class) {
            before = class;
        }
        at = next;
    }
}

/// L2: put the places `0..levels.len()` into `order` as they are shown, from
/// the left. Removed characters are left out; how many are in it.
pub fn reorder(levels: &[u8], order: &mut [u16]) -> usize {
    let mut count = 0;
    let (mut highest, mut lowest_odd) = (0, REMOVED);
    for (n, &level) in levels.iter().enumerate() {
        if level != REMOVED && count < order.len() {
            order[count] = n as u16;
            count += 1;
            highest = highest.max(level);
            if level & 1 == 1 {
                lowest_odd = lowest_odd.min(level);
            }
        }
    }
    let order = &mut order[..count];
    // From the highest level to the lowest odd one, turn each run around.
    let mut level = highest;
    while level >= lowest_odd && level > 0 {
        let mut at = 0;
        while at < count {
            let run = order[at..].iter().take_while(|&&n| levels[usize::from(n)] >= level).count();
            order[at..at + run].reverse();
            at += run.max(1);
        }
        level -= 1;
    }
    count
}

/// The order in which a row's clusters are seen, given the first character
/// of each: how many places of `order` it takes. A row that is all one piece
/// of text runs as its first letter does; one with columns, which two blanks
/// or a line drawn between them part, keeps those in place and runs from the
/// left. The characters that part them are replaced in `signs`. Every slice
/// is as long as `signs` at least.
pub fn arrange(signs: &mut [char], levels: &mut [u8], units: &mut [Unit], order: &mut [u16]) -> usize {
    let count = signs.len();
    let last = signs.iter().rposition(|&ch| ch != ' ').map_or(0, |n| n + 1);
    let from = signs.iter().position(|&ch| ch != ' ').unwrap_or(0);
    let mut parted = false;
    let mut blank = false;
    for n in from..last {
        let is = signs[n] == ' ';
        if is && blank || matches!(signs[n], '\u{2500}'..='\u{259f}') {
            parted = true;
            if is {
                signs[n - 1] = '\t';
            }
            signs[n] = '\t';
        }
        blank = is;
    }
    let base = if parted { Base::Left } else { Base::Auto };
    // Each column is a text of its own.
    let mut at = 0;
    while at < count {
        let end = (at..count).find(|&n| signs[n] == '\t').unwrap_or(count);
        if self::levels(&signs[at..end], base, &mut levels[at..end], &mut units[at..end]).is_none() {
            levels[at..end].fill(0);
        }
        if end < count {
            levels[end] = 0;
        }
        at = end + 1;
    }
    // Every cluster has its cells, also one that is all direction.
    let mut before = 0;
    for level in &mut levels[..count] {
        if *level == REMOVED { *level = before } else { before = *level }
    }
    reorder(&levels[..count], &mut order[..count])
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::unicode_text::mirrored;
    use std::io::{Read, Write};

    /// The text in a gzip file.
    pub fn unzipped(file: &'static [u8]) -> String {
        let mut gzip = std::process::Command::new("gzip").arg("-dc")
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
        let mut to = gzip.stdin.take().unwrap();
        let writer = std::thread::spawn(move || to.write_all(file).unwrap());
        let mut text = String::new();
        gzip.stdout.take().unwrap().read_to_string(&mut text).unwrap();
        writer.join().unwrap();
        assert!(gzip.wait().unwrap().success());
        text
    }

    fn run(text: &[char], base: Base) -> (u8, Vec<u8>, Vec<u16>) {
        let (mut out, mut units, mut order) = (vec![0; text.len()], vec![Unit::default(); text.len()], vec![0; text.len()]);
        let line = levels(text, base, &mut out, &mut units).unwrap();
        let count = reorder(&out, &mut order);
        order.truncate(count);
        (line, out, order)
    }

    fn shown(text: &str, base: Base) -> String {
        let chars: Vec<char> = text.chars().collect();
        let (_, levels, order) = run(&chars, base);
        order.iter().map(|&n| {
            let ch = chars[usize::from(n)];
            if levels[usize::from(n)] & 1 == 1 { mirrored(ch).unwrap_or(ch) } else { ch }
        }).collect()
    }

    #[test]
    fn mixed_lines_read_as_they_should() {
        assert_eq!(shown("abc אבג def", Base::Left), "abc גבא def");
        assert_eq!(shown("אבג 123 דהו", Base::Auto), "והד 123 גבא");
        assert_eq!(shown("سلام (abc) 12", Base::Auto), "12 (abc) مالس");
        assert_eq!(shown("plain text 12", Base::Auto), "plain text 12");
        assert_eq!(shown("", Base::Auto), "");
        assert!(needed("a א".chars()) && !needed("a é 漢 1".chars()));
        let (mut few, mut units) = ([0u8; 2], [Unit::default(); 2]);
        assert_eq!(levels(&['a'; 3], Base::Left, &mut few, &mut units), None);
    }

    /// The Unicode Consortium's cases for characters.
    #[test]
    fn every_case_of_the_bidi_character_test_passes() {
        let mut cases = 0;
        for line in unzipped(include_bytes!("../tests/BidiCharacterTest.txt.gz")).lines() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let fields: Vec<&str> = line.split(';').collect();
            let text: Vec<char> = fields[0].split(' ').map(|c| char::from_u32(u32::from_str_radix(c, 16).unwrap()).unwrap()).collect();
            let base = [Base::Left, Base::Right, Base::Auto][fields[1].parse::<usize>().unwrap()];
            let (line_level, levels, order) = run(&text, base);
            assert_eq!(line_level.to_string(), fields[2], "{line}");
            let levels: Vec<String> = levels.iter().map(|&l| if l == REMOVED { "x".into() } else { l.to_string() }).collect();
            assert_eq!(levels.join(" "), fields[3], "{line}");
            let order: Vec<String> = order.iter().map(u16::to_string).collect();
            assert_eq!(order.join(" "), fields[4], "{line}");
            cases += 1;
        }
        assert_eq!(cases, 91_707);
    }

    /// And those for every short sequence of classes.
    #[test]
    fn every_case_of_the_bidi_class_test_passes() {
        const ONE_OF: [(&str, char); 23] = [
            ("L", 'a'), ("R", 'א'), ("AL", 'ا'), ("EN", '1'), ("ES", '+'), ("ET", '#'), ("AN", '١'), ("CS", ','),
            ("NSM", '\u{300}'), ("BN", '\u{ad}'), ("B", '\u{2029}'), ("S", '\t'), ("WS", ' '), ("ON", '!'),
            ("LRE", '\u{202a}'), ("LRO", '\u{202d}'), ("RLE", '\u{202b}'), ("RLO", '\u{202e}'), ("PDF", '\u{202c}'),
            ("LRI", '\u{2066}'), ("RLI", '\u{2067}'), ("FSI", '\u{2068}'), ("PDI", '\u{2069}'),
        ];
        let (mut want_levels, mut want_order, mut cases) = (vec![], vec![], 0);
        for line in unzipped(include_bytes!("../tests/BidiTest.txt.gz")).lines() {
            let line = line.split('#').next().unwrap().trim();
            if let Some(rest) = line.strip_prefix("@Levels:") {
                want_levels = rest.split_whitespace().map(|l| l.parse().unwrap_or(REMOVED)).collect::<Vec<u8>>();
            } else if let Some(rest) = line.strip_prefix("@Reorder:") {
                want_order = rest.split_whitespace().map(|n| n.parse().unwrap()).collect::<Vec<u16>>();
            } else if let Some((classes, bits)) = line.split_once(';') {
                let text: Vec<char> = classes.split_whitespace()
                    .map(|name| ONE_OF.iter().find(|(n, _)| *n == name).unwrap().1).collect();
                let bits: u8 = bits.trim().parse().unwrap();
                for (bit, base) in [(1, Base::Auto), (2, Base::Left), (4, Base::Right)] {
                    if bits & bit != 0 {
                        let (_, levels, order) = run(&text, base);
                        assert_eq!((&levels, &order), (&want_levels, &want_order), "{line} {base:?}");
                        cases += 1;
                    }
                }
            }
        }
        assert_eq!(cases, 770_241);
    }
}
