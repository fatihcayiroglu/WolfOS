//! Regular expressions: patterns to parts, and those along a text, going back
//! where they do not fit. How many steps that may take is bounded.
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use crate::text::Text;

#[derive(Debug)]
enum Part {
    One(u32),
    /// Any but the end of a line, or any with the flag `s`.
    Any,
    Class(Vec<Range>, bool),
    Begin,
    End,
    /// At the border of a word, or not.
    Border(bool),
    /// A group that is remembered, or not.
    Group(Vec<Vec<Part>>, Option<usize>),
    /// Look on, or back, for something that is there or not.
    Look { all: Vec<Vec<Part>>, back: bool, not: bool },
    Repeat { part: Box<Part>, least: u32, most: u32, lazy: bool, groups: (usize, usize) },
    Again(usize),
    AgainNamed(String),
}

#[derive(Clone, Copy, Debug)]
enum Range {
    From(u32, u32),
    Digit(bool),
    Word(bool),
    Blank(bool),
    /// `\p{L}` and the like.
    Kind(Kind, bool),
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Letter,
    Upper,
    Lower,
    Number,
    Blank,
    Sign,
}

#[derive(Debug)]
pub struct Regular {
    pub source: Text,
    pub flags: Text,
    all: Vec<Vec<Part>>,
    pub groups: usize,
    pub names: Vec<(String, usize)>,
    pub global: bool,
    pub sticky: bool,
    small: bool,
    lines: bool,
    dot: bool,
    whole: bool,
}

struct Reader<'t> {
    text: &'t [u32],
    at: usize,
    groups: usize,
    names: Vec<(String, usize)>,
    whole: bool,
    deep: u32,
    named: bool,
}

type Read<T> = Result<T, &'static str>;
const DEEPEST: u32 = 60;
/// What a try may take, for each letter of the text and besides.
const MOST_STEPS: u64 = 5_000_000;
/// How deep one may go on from another: this is matched by recursion.
const MOST_DEEP: u32 = 900;

fn c(c: char) -> u32 {
    c as u32
}

impl Regular {
    pub fn new(source: &Text, flags: &Text) -> Read<Self> {
        let flag = |wanted: char| flags.units().contains(&(wanted as u16));
        if flags.units().iter().enumerate().any(|(at, unit)| !"dgimsuvy".encode_utf16().any(|known| known == *unit) || flags.units()[..at].contains(unit)) {
            return Err("a flag it does not know");
        }
        let whole = flag('u') || flag('v');
        let text = letters(source.units(), whole);
        let named = find(&text, "(?<").is_some();
        let mut reader = Reader { text: &text, at: 0, groups: 1, names: Vec::new(), whole, deep: 0, named };
        let all = reader.all()?;
        if reader.at < text.len() {
            return Err("a ) without its (");
        }
        Ok(Self {
            source: source.clone(), flags: flags.clone(), all, groups: reader.groups, names: reader.names, global: flag('g'), sticky: flag('y'), small: flag('i'), lines: flag('m'), dot: flag('s'), whole,
        })
    }

    /// Where it fits first from `from` on: the whole and each group. `None` in place
    /// of all if that took too long.
    pub fn find(&self, text: &[u16], from: usize) -> Option<Option<Vec<Option<(usize, usize)>>>> {
        let mut matcher = Matcher { of: self, text, groups: Vec::new(), steps: MOST_STEPS, deep: 0, over: false };
        for start in from..=text.len() {
            if self.whole && start > from && start < text.len() && (0xdc00..0xe000).contains(&text[start]) && (0xd800..0xdc00).contains(&text[start - 1]) {
                continue;
            }
            matcher.groups.clear();
            matcher.groups.resize(self.groups, None);
            let mut end = None;
            if matcher.any(&self.all, start, false, &mut |_, at| {
                end = Some(at);
                true
            }) {
                let mut groups = core::mem::take(&mut matcher.groups);
                groups[0] = end.map(|end| (start, end));
                return Some(Some(groups));
            }
            if matcher.over {
                return None;
            }
            if self.sticky {
                break;
            }
        }
        Some(None)
    }
}

/// Units as they are, or two as the letter they are.
fn letters(units: &[u16], whole: bool) -> Vec<u32> {
    if whole {
        return char::decode_utf16(units.iter().copied()).map(|c| c.map_or_else(|unit| unit.unpaired_surrogate().into(), |c| c as u32)).collect();
    }
    units.iter().map(|unit| u32::from(*unit)).collect()
}

fn find(text: &[u32], wanted: &str) -> Option<usize> {
    let wanted: Vec<u32> = wanted.chars().map(c).collect();
    text.windows(wanted.len()).enumerate().find(|(at, window)| *window == wanted && !matches!(text.get(at + 3), Some(61 | 33))).map(|(at, _)| at)
}

impl Reader<'_> {
    fn peek(&self) -> Option<char> {
        self.text.get(self.at).map(|unit| char::from_u32(*unit).unwrap_or('\u{fffd}'))
    }

    fn eat(&mut self, wanted: &str) -> bool {
        let is = wanted.chars().enumerate().all(|(at, wanted)| self.text.get(self.at + at) == Some(&c(wanted)));
        if is {
            self.at += wanted.len();
        }
        is
    }

    fn all(&mut self) -> Read<Vec<Vec<Part>>> {
        self.deep += 1;
        if self.deep > DEEPEST {
            return Err("it is too deep");
        }
        let mut all = alloc::vec![Vec::new()];
        while let Some(next) = self.peek() {
            match next {
                ')' => break,
                '|' => {
                    self.at += 1;
                    all.push(Vec::new());
                }
                _ => {
                    let from = self.groups;
                    let part = self.part()?;
                    let part = self.repeated(part, from)?;
                    if let Some(last) = all.last_mut() {
                        last.push(part);
                    }
                }
            }
        }
        self.deep -= 1;
        Ok(all)
    }

    fn number(&mut self) -> Option<u32> {
        let from = self.at;
        let mut value = 0u32;
        while let Some(digit) = self.peek().and_then(|c| c.to_digit(10)) {
            value = value.saturating_mul(10).saturating_add(digit);
            self.at += 1;
        }
        (self.at > from).then_some(value)
    }

    /// `{2,5}`
    fn counts(&mut self) -> Option<(u32, u32)> {
        let before = self.at;
        let mut read = || {
            if !self.eat("{") {
                return None;
            }
            let least = self.number()?;
            let most = if self.eat(",") { self.number().unwrap_or(u32::MAX) } else { least };
            self.eat("}").then_some((least, most))
        };
        let counts = read();
        if counts.is_none() {
            self.at = before;
        }
        counts
    }

    fn repeated(&mut self, part: Part, from: usize) -> Read<Part> {
        let (least, most) = match self.peek() {
            Some('*') => (0, u32::MAX),
            Some('+') => (1, u32::MAX),
            Some('?') => (0, 1),
            Some('{') => match self.counts() {
                Some(counts) => {
                    self.at -= 1;
                    counts
                }
                None if self.whole => return Err("a { without its }"),
                None => return Ok(part),
            },
            _ => return Ok(part),
        };
        self.at += 1;
        if least > most {
            return Err("numbers out of order");
        }
        if matches!(part, Part::Begin | Part::End | Part::Border(_) | Part::Look { back: true, .. }) {
            return Err("nothing to repeat");
        }
        let lazy = self.eat("?");
        if matches!(self.peek(), Some('*' | '+' | '?')) {
            return Err("nothing to repeat");
        }
        Ok(Part::Repeat { part: Box::new(part), least, most, lazy, groups: (from, self.groups) })
    }

    fn part(&mut self) -> Read<Part> {
        let unit = self.text[self.at];
        let next = self.peek();
        self.at += 1;
        Ok(match next {
            Some('^') => Part::Begin,
            Some('$') => Part::End,
            Some('.') => Part::Any,
            Some('*' | '+' | '?') => return Err("nothing to repeat"),
            Some('(') => self.group()?,
            Some('[') => self.class()?,
            Some('\\') => self.escape()?,
            Some('{' | '}' | ']') if self.whole => return Err("a bracket without the other"),
            _ => Part::One(unit),
        })
    }

    fn group(&mut self) -> Read<Part> {
        let look = |back, not| Some((back, not));
        let kind = if self.eat("?:") {
            None
        } else if self.eat("?=") {
            look(false, false)
        } else if self.eat("?!") {
            look(false, true)
        } else if self.eat("?<=") {
            look(true, false)
        } else if self.eat("?<!") {
            look(true, true)
        } else {
            let number = self.groups;
            self.groups += 1;
            if self.eat("?<") {
                let name = self.name()?;
                if self.names.iter().any(|(known, _)| *known == name) {
                    return Err("two groups of one name");
                }
                self.names.push((name, number));
            } else if self.peek() == Some('?') {
                return Err("a group it does not know");
            }
            let all = self.all()?;
            return if self.eat(")") { Ok(Part::Group(all, Some(number))) } else { Err("a ( without its )") };
        };
        let all = self.all()?;
        if !self.eat(")") {
            return Err("a ( without its )");
        }
        Ok(match kind {
            None => Part::Group(all, None),
            Some((back, not)) => Part::Look { all, back, not },
        })
    }

    fn name(&mut self) -> Read<String> {
        let mut name = String::new();
        loop {
            match self.peek() {
                Some('>') if !name.is_empty() => {
                    self.at += 1;
                    return Ok(name);
                }
                Some(c) if crate::lex::in_name(c) => name.push(c),
                _ => return Err("a wrong name"),
            }
            self.at += 1;
        }
    }

    fn hex(&mut self, count: usize) -> Option<u32> {
        let mut value = 0;
        for at in 0..count {
            value = value * 16 + char::from_u32(*self.text.get(self.at + at)?)?.to_digit(16)?;
        }
        self.at += count;
        Some(value)
    }

    /// Behind `\`, a class of letters.
    fn kind(&mut self) -> Read<Option<Range>> {
        let Some(next) = self.peek() else { return Err("a \\ at the end") };
        let range = match next {
            'd' | 'D' => Range::Digit(next == 'd'),
            'w' | 'W' => Range::Word(next == 'w'),
            's' | 'S' => Range::Blank(next == 's'),
            'p' | 'P' if self.whole => {
                self.at += 1;
                if !self.eat("{") {
                    return Err("a wrong \\p");
                }
                let mut name = String::new();
                while let Some(c) = self.peek().filter(|c| *c != '}') {
                    name.push(c);
                    self.at += 1;
                }
                let kind = match name.rsplit('=').next().unwrap_or("") {
                    "L" | "Letter" | "Alphabetic" | "Alpha" | "ID_Start" => Kind::Letter,
                    "Lu" | "Uppercase_Letter" | "Uppercase" => Kind::Upper,
                    "Ll" | "Lowercase_Letter" | "Lowercase" => Kind::Lower,
                    "N" | "Nd" | "Number" | "Decimal_Number" => Kind::Number,
                    "White_Space" | "Z" | "Zs" | "Space_Separator" => Kind::Blank,
                    "P" | "Punctuation" | "S" | "Symbol" => Kind::Sign,
                    _ => return Err("a \\p it does not know"),
                };
                Range::Kind(kind, next == 'p')
            }
            _ => return Ok(None),
        };
        self.at += 1;
        Ok(Some(range))
    }

    /// Behind `\`, one letter.
    fn one(&mut self) -> Read<u32> {
        let Some(unit) = self.text.get(self.at).copied() else { return Err("a \\ at the end") };
        self.at += 1;
        let before = self.at;
        Ok(match char::from_u32(unit).unwrap_or('\u{fffd}') {
            'n' => 10,
            'r' => 13,
            't' => 9,
            'v' => 11,
            'f' => 12,
            '0' if !self.peek().is_some_and(|c| c.is_ascii_digit()) => 0,
            'c' if self.peek().is_some_and(|c| c.is_ascii_alphabetic()) => {
                self.at += 1;
                self.text[self.at - 1] % 32
            }
            'x' => match self.hex(2) {
                Some(value) => value,
                None => c('x'),
            },
            'u' if self.whole && self.eat("{") => {
                let mut value = 0u32;
                while let Some(digit) = self.peek().and_then(|c| c.to_digit(16)) {
                    value = value.saturating_mul(16).saturating_add(digit);
                    self.at += 1;
                }
                if !self.eat("}") || value > 0x10_ffff {
                    return Err("a wrong \\u");
                }
                value
            }
            'u' => match self.hex(4) {
                Some(high) if self.whole && (0xd800..0xdc00).contains(&high) && self.eat("\\u") => match self.hex(4) {
                    Some(low) if (0xdc00..0xe000).contains(&low) => 0x1_0000 + ((high - 0xd800) << 10) + (low - 0xdc00),
                    _ => {
                        self.at = before + 4;
                        high
                    }
                },
                Some(value) => value,
                None if self.whole => return Err("a wrong \\u"),
                None => c('u'),
            },
            _ => unit,
        })
    }

    fn escape(&mut self) -> Read<Part> {
        if self.eat("b") {
            return Ok(Part::Border(true));
        }
        if self.eat("B") {
            return Ok(Part::Border(false));
        }
        if self.named && self.eat("k<") {
            return Ok(Part::AgainNamed(self.name()?));
        }
        if matches!(self.peek(), Some('1'..='9')) {
            let before = self.at;
            if let Some(number) = self.number().filter(|number| *number < 100) {
                return Ok(Part::Again(number as usize));
            }
            self.at = before;
        }
        if let Some(range) = self.kind()? {
            return Ok(Part::Class(alloc::vec![range], false));
        }
        self.one().map(Part::One)
    }

    fn class(&mut self) -> Read<Part> {
        let not = self.eat("^");
        let mut ranges = Vec::new();
        loop {
            let Some(unit) = self.text.get(self.at).copied() else { return Err("a [ without its ]") };
            if self.eat("]") {
                return Ok(Part::Class(ranges, not));
            }
            let from = self.class_one(unit)?;
            let has_end = self.text.get(self.at) == Some(&c('-')) && self.text.get(self.at + 1).is_some_and(|next| *next != c(']'));
            let Ok(from) = from else {
                ranges.extend(from.err());
                continue;
            };
            if !has_end {
                ranges.push(Range::From(from, from));
                continue;
            }
            self.at += 1;
            let unit = self.text[self.at];
            match self.class_one(unit)? {
                Ok(to) if from <= to => ranges.push(Range::From(from, to)),
                Ok(_) => return Err("letters out of order"),
                Err(range) => ranges.extend([Range::From(from, from), Range::From(c('-'), c('-')), range]),
            }
        }
    }

    /// One letter of a class, or many.
    fn class_one(&mut self, unit: u32) -> Read<Result<u32, Range>> {
        self.at += 1;
        if unit != c('\\') {
            return Ok(Ok(unit));
        }
        if self.eat("b") {
            return Ok(Ok(8));
        }
        if let Some(range) = self.kind()? {
            return Ok(Err(range));
        }
        self.one().map(Ok)
    }
}

/// A letter in one of its two sizes.
fn folded(unit: u32) -> u32 {
    if unit < 128 {
        return if (65..91).contains(&unit) { unit + 32 } else { unit };
    }
    let Some(c) = char::from_u32(unit) else { return unit };
    // Only those that have one letter in both.
    let mut upper = c.to_uppercase();
    let one = upper.next().filter(|_| upper.next().is_none()).unwrap_or(c);
    let mut lower = one.to_lowercase();
    lower.next().filter(|_| lower.next().is_none()).filter(|lower| !lower.is_ascii()).unwrap_or(c) as u32
}

fn is_word(unit: u32) -> bool {
    char::from_u32(unit).is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn ends_line(unit: u32) -> bool {
    matches!(unit, 10 | 13 | 0x2028 | 0x2029)
}

impl Range {
    fn has(&self, unit: u32) -> bool {
        let letter = char::from_u32(unit);
        match *self {
            Self::From(from, to) => (from..=to).contains(&unit),
            Self::Digit(is) => (48..58).contains(&unit) == is,
            Self::Word(is) => is_word(unit) == is,
            Self::Blank(is) => letter.is_some_and(crate::text::is_blank) == is,
            Self::Kind(kind, is) => {
                letter.is_some_and(|c| match kind {
                    Kind::Letter => c.is_alphabetic(),
                    Kind::Upper => c.is_uppercase(),
                    Kind::Lower => c.is_lowercase(),
                    Kind::Number => c.is_numeric(),
                    Kind::Blank => c.is_whitespace(),
                    Kind::Sign => c.is_ascii_punctuation() || (!c.is_ascii() && !c.is_alphanumeric() && !c.is_whitespace() && !c.is_control()),
                }) == is
            }
        }
    }
}

struct Matcher<'r> {
    of: &'r Regular,
    text: &'r [u16],
    groups: Vec<Option<(usize, usize)>>,
    steps: u64,
    deep: u32,
    over: bool,
}

/// What is left of a part that fits more than once.
#[derive(Clone, Copy)]
struct Turns<'r> {
    part: &'r Part,
    least: u32,
    most: u32,
    lazy: bool,
    groups: (usize, usize),
    back: bool,
    rest: &'r [Part],
}

/// What is to fit behind a part.
type Then<'t, 'r> = &'t mut dyn FnMut(&mut Matcher<'r>, usize) -> bool;

impl<'r> Matcher<'r> {
    /// The letter at `at`, or before it, and where that ends.
    fn letter(&self, at: usize, back: bool) -> Option<(u32, usize)> {
        let first = u32::from(*self.text.get(if back { at.checked_sub(1)? } else { at })?);
        let next = if back { at - 1 } else { at + 1 };
        if self.of.whole {
            let (high, low) = if back { (next.checked_sub(1).and_then(|at| self.text.get(at)).map(|unit| u32::from(*unit)), Some(first)) } else { (Some(first), self.text.get(next).map(|unit| u32::from(*unit))) };
            if let (Some(high @ 0xd800..0xdc00), Some(low @ 0xdc00..0xe000)) = (high, low) {
                return Some((0x1_0000 + ((high - 0xd800) << 10) + (low - 0xdc00), if back { next - 1 } else { next + 1 }));
            }
        }
        Some((first, next))
    }

    fn step(&mut self) -> bool {
        self.steps = self.steps.saturating_sub(1);
        self.over |= self.steps == 0;
        !self.over
    }

    fn any(&mut self, all: &'r [Vec<Part>], at: usize, back: bool, then: Then<'_, 'r>) -> bool {
        all.iter().any(|parts| self.parts(parts, at, back, then))
    }

    fn parts(&mut self, parts: &'r [Part], mut at: usize, back: bool, then: Then<'_, 'r>) -> bool {
        // Those that fit in one way only need nobody to come back to.
        let mut left = parts;
        loop {
            let split = if back { left.split_last() } else { left.split_first() };
            let Some((part, rest)) = split else { return then(self, at) };
            if !self.step() {
                return false;
            }
            match part {
                Part::One(_) | Part::Any | Part::Class(..) => match self.fits(part, at, back) {
                    Some(next) => at = next,
                    None => return false,
                },
                Part::Begin => {
                    if at != 0 && !(self.of.lines && ends_line(self.text[at - 1].into())) {
                        return false;
                    }
                }
                Part::End => {
                    if at != self.text.len() && !(self.of.lines && ends_line(self.text[at].into())) {
                        return false;
                    }
                }
                Part::Border(is) => {
                    let word = |at: Option<usize>| at.and_then(|at| self.text.get(at)).is_some_and(|unit| is_word((*unit).into()));
                    if (word(at.checked_sub(1)) != word(Some(at))) != *is {
                        return false;
                    }
                }
                Part::Again(_) | Part::AgainNamed(_) => {
                    let number = match part {
                        Part::Again(number) => *number,
                        Part::AgainNamed(name) => self.of.names.iter().find(|(known, _)| known == name).map_or(usize::MAX, |(_, number)| *number),
                        _ => usize::MAX,
                    };
                    if let Some((from, to)) = self.groups.get(number).copied().flatten() {
                        let length = to - from;
                        let start = if back { at.checked_sub(length) } else { Some(at) };
                        let Some(start) = start.filter(|start| start + length <= self.text.len()) else { return false };
                        let is = (0..length).all(|by| {
                            let (one, other) = (u32::from(self.text[from + by]), u32::from(self.text[start + by]));
                            one == other || (self.of.small && folded(one) == folded(other))
                        });
                        if !is {
                            return false;
                        }
                        at = if back { start } else { at + length };
                    }
                }
                Part::Look { all, back: looks_back, not } => {
                    let before = self.groups.clone();
                    let is = self.deeper(|m| m.any(all, at, *looks_back, &mut |_, _| true));
                    if is == *not {
                        self.groups = before;
                        return false;
                    }
                    if *not {
                        self.groups = before;
                    }
                }
                Part::Group(all, number) => {
                    return self.deeper(|m| {
                        m.any(all, at, back, &mut |m, end| {
                            let Some(number) = *number else { return m.parts(rest, end, back, then) };
                            let had = m.groups[number].replace(if back { (end, at) } else { (at, end) });
                            m.parts(rest, end, back, then) || {
                                m.groups[number] = had;
                                false
                            }
                        })
                    });
                }
                Part::Repeat { part, least, most, lazy, groups } => {
                    if matches!(**part, Part::One(_) | Part::Any | Part::Class(..)) {
                        return self.repeat_one(part, (*least, *most, *lazy), at, back, rest, then);
                    }
                    return self.repeat(Turns { part, least: *least, most: *most, lazy: *lazy, groups: *groups, back, rest }, at, then);
                }
            }
            left = rest;
        }
    }

    fn deeper(&mut self, run: impl FnOnce(&mut Self) -> bool) -> bool {
        if self.deep >= MOST_DEEP {
            self.over = true;
            return false;
        }
        self.deep += 1;
        let is = run(self);
        self.deep -= 1;
        is
    }

    /// Whether a part that is one letter fits, and where that ends.
    fn fits(&self, part: &Part, at: usize, back: bool) -> Option<usize> {
        let (unit, next) = self.letter(at, back)?;
        let small = self.of.small;
        let is = match part {
            Part::One(wanted) => unit == *wanted || (small && folded(unit) == folded(*wanted)),
            Part::Any => self.of.dot || !ends_line(unit),
            Part::Class(ranges, not) => {
                let has = |unit| ranges.iter().any(|range| range.has(unit));
                let mut is = has(unit);
                if small && !is {
                    let c = char::from_u32(unit);
                    is = has(folded(unit)) || c.is_some_and(|c| c.to_uppercase().chain(c.to_lowercase()).any(|c| has(c as u32)));
                }
                is != *not
            }
            _ => false,
        };
        is.then_some(next)
    }

    /// One letter again and again, without going deeper for each.
    fn repeat_one(&mut self, part: &'r Part, (least, most, lazy): (u32, u32, bool), from: usize, back: bool, rest: &'r [Part], then: Then<'_, 'r>) -> bool {
        let (mut at, mut count) = (from, 0);
        while count < least {
            let Some(next) = self.fits(part, at, back) else { return false };
            (at, count) = (next, count + 1);
        }
        if lazy {
            loop {
                if !self.step() {
                    return false;
                }
                if self.deeper(|m| m.parts(rest, at, back, then)) {
                    return true;
                }
                if count == most || self.over {
                    return false;
                }
                let Some(next) = self.fits(part, at, back) else { return false };
                (at, count) = (next, count + 1);
            }
        }
        let first = at;
        while count < most {
            let Some(next) = self.fits(part, at, back) else { break };
            if !self.step() {
                return false;
            }
            (at, count) = (next, count + 1);
        }
        loop {
            if self.deeper(|m| m.parts(rest, at, back, then)) {
                return true;
            }
            if at == first || self.over {
                return false;
            }
            // One letter less.
            at = self.letter(at, !back).map_or(first, |(_, next)| next);
        }
    }

    fn repeat(&mut self, turns: Turns<'r>, at: usize, then: Then<'_, 'r>) -> bool {
        let Turns { part, least, most, lazy, groups, back, rest } = turns;
        if !self.step() {
            return false;
        }
        if most == 0 {
            return self.deeper(|m| m.parts(rest, at, back, then));
        }
        if least == 0 && lazy && self.deeper(|m| m.parts(rest, at, back, then)) {
            return true;
        }
        // What the groups in it had in the turn before does not count.
        let had = self.groups[groups.0..groups.1].to_vec();
        self.groups[groups.0..groups.1].fill(None);
        let again = Turns { least: least.saturating_sub(1), most: if most == u32::MAX { most } else { most - 1 }, ..turns };
        let is = self.deeper(|m| {
            m.parts(core::slice::from_ref(part), at, back, &mut |m, end| {
                // A turn that took nothing would go on for ever.
                if end == at && least == 0 {
                    return false;
                }
                m.repeat(again, end, then)
            })
        });
        if is {
            return true;
        }
        self.groups[groups.0..groups.1].clone_from_slice(&had);
        least == 0 && !lazy && !self.over && self.deeper(|m| m.parts(rest, at, back, then))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(pattern: &str, flags: &str, text: &str) -> Option<Vec<Option<String>>> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let groups = Regular::new(&pattern.into(), &flags.into()).unwrap().find(&units, 0).unwrap()?;
        Some(groups.into_iter().map(|group| group.map(|(from, to)| String::from_utf16_lossy(&units[from..to]))).collect())
    }

    fn whole(pattern: &str, flags: &str, text: &str) -> Option<String> {
        found(pattern, flags, text)?[0].clone()
    }

    #[test]
    fn patterns() {
        for (pattern, flags, text, is) in [
            ("a+b", "", "xaaab", Some("aaab")), ("a+?", "", "aaa", Some("a")), ("[a-c]{2,3}", "", "abcabc", Some("abc")), ("^b", "", "a\nb", None), ("^b", "m", "a\nb", Some("b")),
            ("a.c", "", "a\nc", None), ("a.c", "s", "a\nc", Some("a\nc")), ("ABC", "i", "xabc", Some("abc")), ("\\bfoo\\b", "", "a foo b", Some("foo")), ("\\Bo", "", "o fo", Some("o")),
            ("(?=ab)a", "", "acab", Some("a")), ("a(?!c)", "", "acab", Some("a")), ("(?<=\\$)\\d+", "", "7 $42", Some("42")), ("(?<!\\$)\\b\\d+", "", "$42 7", Some("7")), ("a{,2}", "", "a{,2}", Some("a{,2}")),
            ("[^\\s]+", "", "  xy z", Some("xy")), ("[\\]\\-a]+", "", "x-]a", Some("-]a")), ("x*", "", "aaa", Some("")), ("(?:ab)+", "", "ababa", Some("abab")), ("\\u{1F600}", "u", "a\u{1f600}", Some("\u{1f600}")),
            ("^.$", "u", "\u{1f600}", Some("\u{1f600}")), ("^.$", "", "\u{1f600}", None), ("\\p{L}+", "u", "12 şığ", Some("şığ")), ("[A-Z]", "i", "ş q", Some("q")), ("\\/\\*", "", "/*", Some("/*")), ("a|ab", "", "ab", Some("a")),
            ("[\\w-]+", "", "a-b c", Some("a-b")), ("\\cJ", "", "\n", Some("\n")), ("ş", "i", "Ş", Some("Ş")), ("[]", "", "a", None), ("[^]", "", "\n", Some("\n")), ("(a*)*", "", "b", Some("")), ("(?:a?)*?b", "", "aab", Some("aab")),
        ] {
            assert_eq!(whole(pattern, flags, text).as_deref(), is, "/{pattern}/{flags} in {text:?}");
        }
    }

    #[test]
    fn groups() {
        let group = |text: &str| Some(String::from(text));
        assert_eq!(found("(a)(b)?(c)", "", "ac").unwrap(), [group("ac"), group("a"), None, group("c")]);
        assert_eq!(found("(\\w)\\1", "", "abccd").unwrap(), [group("cc"), group("c")]);
        assert_eq!(found("(?<y>\\d{4})-(?<m>\\d\\d)", "", "on 2026-12").unwrap(), [group("2026-12"), group("2026"), group("12")]);
        assert_eq!(found("(?:(a)|b)*", "", "ab").unwrap(), [group("ab"), None]);
        assert_eq!(found("(z)((a+)?(b+)?(c))*", "", "zaacbbbcac").unwrap(), [group("zaacbbbcac"), group("z"), group("ac"), group("a"), None, group("c")]);
        assert_eq!(found("(?<=(\\d+)(\\d+))$", "", "1053").unwrap(), [group(""), group("1"), group("053")]);
        assert_eq!(found("(?=(a+))a*b\\1", "", "baaabac").unwrap(), [group("aba"), group("a")]);
    }

    #[test]
    fn what_is_wrong_or_takes_for_ever() {
        for (pattern, flags) in [("(", ""), (")", ""), ("[", ""), ("*", ""), ("a**", ""), ("[b-a]", ""), ("a", "gg"), ("a", "z"), ("\\", ""), ("a{2,1}", ""), ("(?<a>x)(?<a>y)", ""), ("{", "u"), ("^*", "")] {
            assert!(Regular::new(&pattern.into(), &flags.into()).is_err(), "/{pattern}/{flags}");
        }
        let units: Vec<u16> = "a".repeat(60).encode_utf16().collect();
        assert!(Regular::new(&"(a+)+$b".into(), &"".into()).unwrap().find(&units, 0).is_none());
        let long: Vec<u16> = "x".repeat(100_000).encode_utf16().collect();
        assert!(Regular::new(&"x*y".into(), &"y".into()).unwrap().find(&long, 0).unwrap().is_none());
        assert!(Regular::new(&"(".repeat(100).into(), &"".into()).is_err());
    }
}
