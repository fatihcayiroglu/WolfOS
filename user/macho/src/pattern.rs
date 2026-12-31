//! Regular expressions as `NSRegularExpression` has them, which are ICU's (ADR-0584).
//!
//! A pattern becomes a list of steps. Whoever goes through them keeps the places to go back
//! to in a list of its own, so that no text and no pattern takes the program's stack; and
//! after `MOST` steps it gives up instead of going on for years.

use alloc::{boxed::Box, string::String, vec, vec::Vec};
use core::ops::Range;

/// How many steps one search may take.
const MOST: usize = 50_000_000;
/// How long a pattern may become.
const LONGEST: usize = 100_000;
const DEEPEST: usize = 200;

/// Set by `(?ismx)` too.
#[derive(Clone, Copy, Default)]
pub struct How {
    /// Small and big letters are the same.
    pub loosely: bool,
    /// White space and what is after `#` say nothing.
    pub spaced: bool,
    /// Nothing means anything but itself.
    pub plain: bool,
    /// `.` is the end of a line too.
    pub dot_all: bool,
    /// `^` and `$` are at each line's begin and end.
    pub lines: bool,
}
#[derive(Clone, Debug, PartialEq)]
enum Set {
    Range(char, char),
    Digit,
    Word,
    Space,
    /// Of a line, but not its end.
    Flat,
    Kind(Kind),
    Any(Vec<Set>),
    Both(Box<Set>, Box<Set>),
    Not(Box<Set>),
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Letter,
    Upper,
    Lower,
    Mark,
    Number,
    Sign,
    Other,
    Space,
}
#[derive(Clone, Debug, PartialEq)]
enum At {
    Begin,
    End,
    LastEnd,
    LineBegin,
    LineEnd,
    Edge,
    NoEdge,
    Start,
}
#[derive(Clone, Debug)]
enum Node {
    Nothing,
    Letter(char, bool),
    One(Set, bool),
    Dot(bool),
    /// `\R`: any end of a line, and `\X`: what people see as one letter.
    NewLine,
    At(At),
    All(Vec<Node>),
    Either(Vec<Node>),
    Group(Box<Node>, usize),
    Back(usize, bool),
    Many { what: Box<Node>, least: usize, most: Option<usize>, lazy: bool, keeps: bool },
    Look { what: Box<Node>, behind: bool, not: bool },
    Atom(Box<Node>),
}
enum Step {
    Letter(char, bool),
    One(Set, bool),
    Dot(bool),
    NewLine,
    At(At),
    Back(usize, bool),
    Save(usize),
    /// First this one, then the other.
    Fork(usize, usize),
    Go(usize),
    /// A round that took nothing is the last one.
    Went(usize),
    /// What is within goes from the next step to its `Done`; then on from `then`.
    Look { behind: bool, not: bool, then: usize },
    Atom { then: usize },
    Done,
}
pub struct Pattern {
    steps: Vec<Step>,
    groups: usize,
    slots: usize,
    pub names: Vec<(String, usize)>,
}

struct Reader {
    text: Vec<char>,
    at: usize,
    how: How,
    groups: usize,
    names: Vec<(String, usize)>,
    depth: usize,
}
type Read<T> = Option<T>;

impl Reader {
    fn next(&self) -> Option<char> {
        self.text.get(self.at).copied()
    }
    fn take(&mut self, text: &str) -> bool {
        let is = text.chars().enumerate().all(|(n, ch)| self.text.get(self.at + n) == Some(&ch));
        self.at += if is { text.chars().count() } else { 0 };
        is
    }
    fn skip(&mut self) {
        while self.how.spaced {
            match self.next() {
                Some(ch) if ch.is_whitespace() => self.at += 1,
                Some('#') => while self.next().is_some_and(|ch| ch != '\n') {
                    self.at += 1;
                },
                _ => break,
            }
        }
    }
    fn either(&mut self) -> Read<Node> {
        self.depth += 1;
        if self.depth > DEEPEST {
            return None;
        }
        // What is set in a group ends with it.
        let how = self.how;
        let mut ways = vec![self.all()?];
        while self.take("|") {
            ways.push(self.all()?);
        }
        self.how = how;
        self.depth -= 1;
        Some(if ways.len() == 1 { ways.pop()? } else { Node::Either(ways) })
    }
    fn all(&mut self) -> Read<Node> {
        let mut out = Vec::new();
        loop {
            self.skip();
            match self.next() {
                None | Some('|' | ')') => return Some(Node::All(out)),
                Some(_) => {}
            }
            let mut one = self.one()?;
            // Of several letters that stand for themselves, `*` is of the last.
            if let Node::All(letters) = &mut one {
                let last = letters.pop();
                out.append(letters);
                one = last.unwrap_or(Node::Nothing);
            }
            out.push(self.many(one)?);
        }
    }
    fn many(&mut self, mut one: Node) -> Read<Node> {
        loop {
            self.skip();
            let (least, most) = match self.next() {
                Some('*') => (0, None),
                Some('+') => (1, None),
                Some('?') => (0, Some(1)),
                Some('{') => {
                    self.at += 1;
                    let least = self.number()?;
                    let most = if self.take(",") { if self.next() == Some('}') { None } else { Some(self.number()?) } } else { Some(least) };
                    if self.next() != Some('}') || most.is_some_and(|most| most < least) {
                        return None;
                    }
                    (least, most)
                }
                _ => return Some(one),
            };
            self.at += 1;
            let (lazy, keeps) = (self.take("?"), self.next() == Some('+'));
            self.at += usize::from(keeps && !lazy);
            one = Node::Many { what: Box::new(one), least, most, lazy, keeps: keeps && !lazy };
        }
    }
    fn number(&mut self) -> Read<usize> {
        let from = self.at;
        while self.next().is_some_and(|ch| ch.is_ascii_digit()) {
            self.at += 1;
        }
        self.text[from..self.at].iter().collect::<String>().parse().ok()
    }
    fn name(&mut self) -> Read<String> {
        let from = self.at;
        while self.next().is_some_and(|ch| ch.is_ascii_alphanumeric()) {
            self.at += 1;
        }
        let name: String = self.text[from..self.at].iter().collect();
        (!name.is_empty() && self.take(">")).then_some(name)
    }
    fn group(&mut self) -> Read<Node> {
        let end = |from: &mut Self, what: fn(Box<Node>) -> Node| {
            let inside = from.either()?;
            from.take(")").then(|| what(Box::new(inside)))
        };
        if !self.take("?") {
            return self.keeping();
        }
        for (sign, what) in [
            (":", (|one| Node::Either(vec![*one])) as fn(Box<Node>) -> Node),
            (">", Node::Atom),
            ("=", |what| Node::Look { what, behind: false, not: false }),
            ("!", |what| Node::Look { what, behind: false, not: true }),
            ("<=", |what| Node::Look { what, behind: true, not: false }),
            ("<!", |what| Node::Look { what, behind: true, not: true }),
        ] {
            if self.take(sign) {
                return end(self, what);
            }
        }
        if self.take("#") {
            while !self.take(")") {
                self.next()?;
                self.at += 1;
            }
            return Some(Node::Nothing);
        }
        if self.take("<") {
            let name = self.name()?;
            if self.names.iter().any(|one| one.0 == name) {
                return None;
            }
            self.names.push((name, self.groups + 1));
            return self.keeping();
        }
        let (mut on, before) = (true, self.how);
        loop {
            let ch = self.next()?;
            self.at += 1;
            match ch {
                '-' => on = false,
                'i' => self.how.loosely = on,
                's' => self.how.dot_all = on,
                'm' => self.how.lines = on,
                'x' => self.how.spaced = on,
                // From here to the end of the group it is in.
                ')' => return Some(Node::Nothing),
                ':' => {
                    let inside = self.either()?;
                    self.how = before;
                    return self.take(")").then(|| Node::Either(vec![inside]));
                }
                _ => return None,
            }
        }
    }
    fn keeping(&mut self) -> Read<Node> {
        self.groups += 1;
        let number = self.groups;
        let inside = self.either()?;
        self.take(")").then(|| Node::Group(Box::new(inside), number))
    }
    fn one(&mut self) -> Read<Node> {
        let ch = self.next()?;
        self.at += 1;
        Some(match ch {
            '(' => return self.group(),
            '[' => Node::One(self.set()?, self.how.loosely),
            '.' => Node::Dot(self.how.dot_all),
            '^' => Node::At(if self.how.lines { At::LineBegin } else { At::Begin }),
            '$' => Node::At(if self.how.lines { At::LineEnd } else { At::LastEnd }),
            '*' | '+' | '?' | '{' => return None,
            '\\' => return self.sign(),
            _ => Node::Letter(ch, self.how.loosely),
        })
    }
    fn sign(&mut self) -> Read<Node> {
        let ch = self.next()?;
        self.at += 1;
        Some(match ch {
            'A' => Node::At(At::Begin),
            'z' => Node::At(At::End),
            'Z' => Node::At(At::LastEnd),
            'b' => Node::At(At::Edge),
            'B' => Node::At(At::NoEdge),
            'G' => Node::At(At::Start),
            'R' => Node::NewLine,
            'Q' => {
                let mut all = Vec::new();
                while !self.take("\\E") && self.next().is_some() {
                    all.push(Node::Letter(self.next()?, self.how.loosely));
                    self.at += 1;
                }
                Node::All(all)
            }
            'k' => {
                self.take("<").then_some(())?;
                let name = self.name()?;
                Node::Back(self.names.iter().find(|one| one.0 == name)?.1, self.how.loosely)
            }
            '1'..='9' => {
                self.at -= 1;
                Node::Back(self.number()?, self.how.loosely)
            }
            _ => match self.kind(ch) {
                Some(set) => Node::One(set?, false),
                None => Node::Letter(self.letter(ch)?, self.how.loosely),
            },
        })
    }
    /// What a sign with a letter means as a set; None if it means none.
    fn kind(&mut self, ch: char) -> Option<Read<Set>> {
        let set = match ch.to_ascii_lowercase() {
            'd' => Set::Digit,
            'w' => Set::Word,
            's' => Set::Space,
            'h' => Set::Flat,
            'p' => match self.property() {
                Some(set) => set,
                None => return Some(None),
            },
            _ => return None,
        };
        Some(Some(if ch.is_ascii_uppercase() { Set::Not(Box::new(set)) } else { set }))
    }
    fn property(&mut self) -> Read<Set> {
        self.take("{").then_some(())?;
        let is_not = self.take("^");
        let from = self.at;
        while self.next()? != '}' {
            self.at += 1;
        }
        let name: String = self.text[from..self.at].iter().filter(|ch| !matches!(ch, ' ' | '_' | '-')).collect::<String>().to_lowercase();
        self.at += 1;
        let set = Set::Kind(match name.strip_prefix("is").unwrap_or(&name) {
            "l" | "letter" | "alphabetic" | "alpha" => Kind::Letter,
            "lu" | "uppercaseletter" | "uppercase" | "upper" => Kind::Upper,
            "ll" | "lowercaseletter" | "lowercase" | "lower" => Kind::Lower,
            "m" | "mark" | "mn" => Kind::Mark,
            "n" | "number" | "nd" => Kind::Number,
            "p" | "punctuation" | "punct" => Kind::Sign,
            "c" | "other" | "cc" => Kind::Other,
            "z" | "separator" | "zs" | "whitespace" | "space" => Kind::Space,
            "alnum" => return Some(Set::Any(vec![Set::Kind(Kind::Letter), Set::Kind(Kind::Number)])),
            // Others are not known here, which is better said than guessed.
            _ => return None,
        });
        Some(if is_not { Set::Not(Box::new(set)) } else { set })
    }
    fn code(&mut self, count: usize) -> Read<char> {
        let digits: String = self.text.get(self.at..self.at + count)?.iter().collect();
        self.at += count;
        char::from_u32(u32::from_str_radix(&digits, 16).ok()?)
    }
    fn letter(&mut self, ch: char) -> Read<char> {
        Some(match ch {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'f' => '\u{c}',
            'a' => '\u{7}',
            'e' => '\u{1b}',
            'u' => {
                let high = u32::from_str_radix(&self.text.get(self.at..self.at + 4)?.iter().collect::<String>(), 16).ok()?;
                self.at += 4;
                if !(0xd800..0xdc00).contains(&high) {
                    return char::from_u32(high);
                }
                self.take("\\u").then_some(())?;
                let low = u32::from_str_radix(&self.text.get(self.at..self.at + 4)?.iter().collect::<String>(), 16).ok()?;
                self.at += 4;
                return char::from_u32(0x1_0000 + ((high - 0xd800) << 10) + low.checked_sub(0xdc00)?);
            }
            'U' => return self.code(8),
            'x' if self.take("{") => {
                let from = self.at;
                while self.next()? != '}' {
                    self.at += 1;
                }
                let count = self.at - from;
                self.at = from;
                let ch = self.code(count)?;
                self.at += 1;
                ch
            }
            'x' => return self.code(2),
            '0' => {
                let mut value = 0;
                for _ in 0..3 {
                    let Some(digit) = self.next().and_then(|ch| ch.to_digit(8)) else { break };
                    value = value * 8 + digit;
                    self.at += 1;
                }
                return char::from_u32(value);
            }
            'c' => {
                let ch = self.next()?;
                self.at += 1;
                char::from_u32(ch as u32 & 0x1f)?
            }
            _ if ch.is_ascii_alphanumeric() => return None,
            _ => ch,
        })
    }
    /// From after `[` to after `]`.
    fn set(&mut self) -> Read<Set> {
        self.depth += 1;
        if self.depth > DEEPEST {
            return None;
        }
        let is_not = self.take("^");
        let mut all: Vec<Set> = Vec::new();
        let mut before: Option<Set> = None;
        let mut is_first = true;
        loop {
            let ch = self.next()?;
            self.at += 1;
            match ch {
                ']' if !is_first => break,
                '[' if self.take(":") => {
                    let is_not = self.take("^");
                    self.text.insert(self.at, '{');
                    let end = (self.at..self.text.len()).find(|&n| self.text[n..].starts_with(&[':', ']']))?;
                    self.text.splice(end..end + 2, ['}']);
                    let set = self.property()?;
                    all.push(if is_not { Set::Not(Box::new(set)) } else { set });
                }
                '[' => all.push(self.set()?),
                '&' if self.take("&") => {
                    let left = Set::Any(core::mem::take(&mut all));
                    before = Some(match before {
                        Some(set) => Set::Both(Box::new(set), Box::new(left)),
                        None => left,
                    });
                }
                _ => {
                    let low = if ch == '\\' {
                        let sign = self.next()?;
                        self.at += 1;
                        if let Some(set) = self.kind(sign) {
                            all.push(set?);
                            is_first = false;
                            continue;
                        }
                        if sign == 'b' { '\u{8}' } else { self.letter(sign)? }
                    } else {
                        ch
                    };
                    let is_range = self.next() == Some('-') && self.text.get(self.at + 1).is_some_and(|&ch| ch != ']' && ch != '[');
                    let high = if is_range {
                        self.at += 1;
                        let ch = self.next()?;
                        self.at += 1;
                        if ch == '\\' {
                            let sign = self.next()?;
                            self.at += 1;
                            self.letter(sign)?
                        } else {
                            ch
                        }
                    } else {
                        low
                    };
                    if high < low {
                        return None;
                    }
                    all.push(Set::Range(low, high));
                }
            }
            is_first = false;
        }
        self.depth -= 1;
        let set = match before {
            Some(set) => Set::Both(Box::new(set), Box::new(Set::Any(all))),
            None => Set::Any(all),
        };
        Some(if is_not { Set::Not(Box::new(set)) } else { set })
    }
}

fn is_end(ch: char) -> bool {
    matches!(ch, '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}')
}
impl Set {
    fn has(&self, ch: char) -> bool {
        match self {
            Self::Range(low, high) => (*low..=*high).contains(&ch),
            Self::Digit => ch.is_ascii_digit() || !ch.is_ascii() && Kind::Number.has(ch) && ch.is_numeric(),
            Self::Word => ch == '_' || ch.is_alphanumeric() || Kind::Mark.has(ch),
            Self::Space => ch.is_whitespace(),
            Self::Flat => ch == '\t' || ch.is_whitespace() && !is_end(ch),
            Self::Kind(kind) => kind.has(ch),
            Self::Any(all) => all.iter().any(|set| set.has(ch)),
            Self::Both(a, b) => a.has(ch) && b.has(ch),
            Self::Not(set) => !set.has(ch),
        }
    }
}
impl Kind {
    fn has(self, ch: char) -> bool {
        match self {
            Self::Letter => ch.is_alphabetic(),
            Self::Upper => ch.is_uppercase(),
            Self::Lower => ch.is_lowercase(),
            Self::Mark => matches!(ch, '\u{300}'..='\u{36f}' | '\u{483}'..='\u{489}' | '\u{591}'..='\u{5bd}' | '\u{610}'..='\u{61a}' | '\u{64b}'..='\u{65f}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}' | '\u{20d0}'..='\u{20ff}' | '\u{3099}' | '\u{309a}' | '\u{fe00}'..='\u{fe0f}' | '\u{fe20}'..='\u{fe2f}'),
            Self::Number => ch.is_numeric(),
            Self::Sign => ch.is_ascii_punctuation() && !"$+<=>^`|~".contains(ch) || matches!(ch, '¡' | '§' | '«' | '¶' | '·' | '»' | '¿' | '\u{2010}'..='\u{2027}' | '\u{2030}'..='\u{205e}' | '\u{3001}'..='\u{3003}' | '\u{3008}'..='\u{3011}'),
            Self::Other => ch.is_control(),
            Self::Space => ch.is_whitespace() && !ch.is_control(),
        }
    }
}

impl Pattern {
    /// None if `text` is no pattern.
    pub fn new(text: &str, how: How) -> Option<Self> {
        let mut from = Reader { text: text.chars().collect(), at: 0, how, groups: 0, names: Vec::new(), depth: 0 };
        let tree = if how.plain {
            Node::All(from.text.iter().map(|&ch| Node::Letter(ch, how.loosely)).collect())
        } else {
            let tree = from.either()?;
            if from.at != from.text.len() {
                return None;
            }
            tree
        };
        let mut new = Self { steps: Vec::new(), groups: from.groups, slots: (from.groups + 1) * 2, names: from.names };
        new.add(&tree)?;
        new.steps.push(Step::Done);
        Some(new)
    }
    pub fn groups(&self) -> usize {
        self.groups
    }
    fn push(&mut self, step: Step) -> usize {
        self.steps.push(step);
        self.steps.len() - 1
    }
    fn add(&mut self, node: &Node) -> Option<()> {
        if self.steps.len() > LONGEST {
            return None;
        }
        match node {
            Node::Nothing => {}
            Node::Letter(ch, loosely) => drop(self.push(Step::Letter(if *loosely { low(*ch) } else { *ch }, *loosely))),
            Node::One(set, loosely) => drop(self.push(Step::One(set.clone(), *loosely))),
            Node::Dot(all) => drop(self.push(Step::Dot(*all))),
            Node::NewLine => drop(self.push(Step::NewLine)),
            Node::At(at) => drop(self.push(Step::At(at.clone()))),
            Node::Back(group, loosely) => {
                if *group > self.groups {
                    return None;
                }
                self.push(Step::Back(*group, *loosely));
            }
            Node::All(all) => all.iter().try_for_each(|one| self.add(one))?,
            Node::Either(ways) => {
                let mut ends = Vec::new();
                for (n, way) in ways.iter().enumerate() {
                    if n + 1 == ways.len() {
                        self.add(way)?;
                    } else {
                        let fork = self.push(Step::Done);
                        self.add(way)?;
                        ends.push(self.push(Step::Done));
                        self.steps[fork] = Step::Fork(fork + 1, self.steps.len());
                    }
                }
                let after = self.steps.len();
                ends.into_iter().for_each(|end| self.steps[end] = Step::Go(after));
            }
            Node::Group(what, number) => {
                self.push(Step::Save(number * 2));
                self.add(what)?;
                self.push(Step::Save(number * 2 + 1));
            }
            Node::Many { what, least, most, lazy, keeps } => {
                if *keeps {
                    let greedy = Node::Many { what: what.clone(), least: *least, most: *most, lazy: false, keeps: false };
                    return self.add(&Node::Atom(Box::new(greedy)));
                }
                let fork = |a, b| if *lazy { Step::Fork(b, a) } else { Step::Fork(a, b) };
                for _ in 0..*least {
                    self.add(what)?;
                }
                match most {
                    None => {
                        let slot = self.slots;
                        self.slots += 1;
                        let top = self.push(Step::Done);
                        self.push(Step::Save(slot));
                        self.add(what)?;
                        self.push(Step::Went(slot));
                        self.push(Step::Go(top));
                        self.steps[top] = fork(top + 1, self.steps.len());
                    }
                    Some(most) => {
                        let mut forks = Vec::new();
                        for _ in *least..*most {
                            forks.push(self.push(Step::Done));
                            self.add(what)?;
                        }
                        let after = self.steps.len();
                        forks.into_iter().for_each(|at| self.steps[at] = fork(at + 1, after));
                    }
                }
            }
            Node::Look { what, behind, not } => {
                let at = self.push(Step::Done);
                self.add(what)?;
                self.push(Step::Done);
                self.steps[at] = Step::Look { behind: *behind, not: *not, then: self.steps.len() };
            }
            Node::Atom(what) => {
                let at = self.push(Step::Done);
                self.add(what)?;
                self.push(Step::Done);
                self.steps[at] = Step::Atom { then: self.steps.len() };
            }
        }
        Some(())
    }
    /// The first place at or after `from` where it is, with where each of its groups is; not
    /// after `range`. `edges` tells whether the ends of `range` are as those of the text.
    pub fn find(&self, text: &[u16], range: Range<usize>, from: usize, edges: bool) -> Option<Vec<Option<Range<usize>>>> {
        let mut run = Run { pattern: self, text, range: if edges { range.clone() } else { 0..text.len() }, end: range.end, start: from, slots: Vec::new(), back: Vec::new(), left: MOST };
        let mut at = from;
        while at <= range.end && run.left > 0 {
            run.slots = vec![usize::MAX; self.slots];
            run.back.clear();
            if let Some(end) = run.go(0, at, None) {
                (run.slots[0], run.slots[1]) = (at, end);
                return Some(run.slots[..(self.groups + 1) * 2].chunks(2).map(|two| (two[0] != usize::MAX && two[1] != usize::MAX).then(|| two[0]..two[1])).collect());
            }
            at += run.next(at).map_or(1, |next| next.1);
        }
        None
    }
}

fn low(ch: char) -> char {
    let mut all = ch.to_lowercase();
    match (all.next(), all.next()) {
        (Some(one), None) => one,
        _ => ch,
    }
}
fn high(ch: char) -> char {
    let mut all = ch.to_uppercase();
    match (all.next(), all.next()) {
        (Some(one), None) => one,
        _ => ch,
    }
}
enum Back {
    /// Another way from here.
    To(usize, usize),
    /// What a slot was before.
    Was(usize, usize),
}
struct Run<'a> {
    pattern: &'a Pattern,
    text: &'a [u16],
    /// Where the text begins and ends, as `^` and `$` see it.
    range: Range<usize>,
    end: usize,
    start: usize,
    slots: Vec<usize>,
    back: Vec<Back>,
    left: usize,
}
impl Run<'_> {
    fn next(&self, at: usize) -> Option<(char, usize)> {
        if at >= self.end { None } else { self.look(at) }
    }
    fn look(&self, at: usize) -> Option<(char, usize)> {
        let ch = char::decode_utf16(self.text.get(at..self.text.len().min(at + 2))?.iter().copied()).next()?.unwrap_or(char::REPLACEMENT_CHARACTER);
        Some((ch, ch.len_utf16()))
    }
    fn before(&self, at: usize) -> Option<char> {
        let one = *self.text.get(at.checked_sub(1)?)?;
        if (0xdc00..0xe000).contains(&one) && at > 1 { self.look(at - 2).map(|two| two.0) } else { self.look(at - 1).map(|two| two.0) }
    }
    fn is_at(&self, what: &At, at: usize) -> bool {
        let (from, end) = (self.range.start, self.range.end);
        let after = if at < end { self.look(at).map(|two| two.0) } else { None };
        let before = if at > from { self.before(at) } else { None };
        let is_split = before == Some('\r') && after == Some('\n');
        match what {
            At::Begin => at == from,
            At::End => at == end,
            At::LastEnd => at == end || after.is_some_and(is_end) && !is_split && at + if after == Some('\r') && self.look(at + 1).is_some_and(|two| two.0 == '\n') { 2 } else { 1 } == end,
            At::LineBegin => at == from || at != end && before.is_some_and(is_end) && !is_split,
            At::LineEnd => at == end || after.is_some_and(is_end) && !is_split,
            At::Edge | At::NoEdge => {
                let is = |ch: Option<char>| ch.is_some_and(|ch| Set::Word.has(ch));
                (is(before) != is(after)) == (*what == At::Edge)
            }
            At::Start => at == self.start,
        }
    }
    fn set(&mut self, slot: usize, to: usize) {
        self.back.push(Back::Was(slot, self.slots[slot]));
        self.slots[slot] = to;
    }
    /// Back to what was, up to a place in the list.
    fn undo(&mut self, to: usize) {
        while self.back.len() > to {
            if let Some(Back::Was(slot, was)) = self.back.pop() {
                self.slots[slot] = was;
            }
        }
    }
    /// The other ways are given up, but what the slots were stays known.
    fn settle(&mut self, from: usize) {
        let rest = self.back.split_off(from);
        self.back.extend(rest.into_iter().filter(|one| matches!(one, Back::Was(..))));
    }
    /// From a step to its `Done`, which has to be at `must` if that is told.
    fn go(&mut self, mut step: usize, mut at: usize, must: Option<usize>) -> Option<usize> {
        let floor = self.back.len();
        let pattern = self.pattern;
        loop {
            self.left = self.left.checked_sub(1)?;
            let on = match &pattern.steps[step] {
                Step::Letter(wanted, loosely) => self.next(at).filter(|two| two.0 == *wanted || *loosely && low(two.0) == *wanted).map(|two| at + two.1),
                Step::One(set, loosely) => self.next(at).filter(|two| set.has(two.0) || *loosely && (set.has(low(two.0)) || set.has(high(two.0)))).map(|two| at + two.1),
                Step::Dot(all) => self.next(at).filter(|two| *all || !is_end(two.0)).map(|two| at + two.1),
                Step::NewLine => self.next(at).filter(|two| is_end(two.0)).map(|two| at + if two.0 == '\r' && self.next(at + 1).is_some_and(|two| two.0 == '\n') { 2 } else { 1 }),
                Step::At(what) => self.is_at(what, at).then_some(at),
                Step::Back(group, loosely) => {
                    let (from, end) = (self.slots[group * 2], self.slots[group * 2 + 1]);
                    let alike = |a: u16, b: u16| a == b || *loosely && [a, b].map(|unit| char::from_u32(unit.into()).map(low)).windows(2).all(|two| two[0].is_some() && two[0] == two[1]);
                    (from != usize::MAX && end != usize::MAX && at + (end - from) <= self.end && (from..end).zip(at..).all(|(a, b)| alike(self.text[a], self.text[b]))).then(|| at + (end - from))
                }
                Step::Save(slot) => {
                    self.set(*slot, at);
                    Some(at)
                }
                Step::Went(slot) => (self.slots[*slot] != at).then_some(at),
                Step::Fork(first, other) => {
                    self.back.push(Back::To(*other, at));
                    step = *first;
                    continue;
                }
                Step::Go(to) => {
                    step = *to;
                    continue;
                }
                Step::Atom { then } => {
                    let mark = self.back.len();
                    if let Some(end) = self.go(step + 1, at, None) {
                        self.settle(mark);
                        (step, at) = (*then, end);
                        continue;
                    }
                    None
                }
                Step::Look { behind, not, then } => {
                    let mark = self.back.len();
                    let found = if *behind {
                        (self.range.start..=at).rev().any(|from| self.go(step + 1, from, Some(at)).is_some())
                    } else {
                        self.go(step + 1, at, None).is_some()
                    };
                    if found && !*not { self.settle(mark) } else { self.undo(mark) }
                    if found != *not {
                        step = *then;
                        continue;
                    }
                    None
                }
                Step::Done => {
                    if must.is_none_or(|must| must == at) {
                        return Some(at);
                    }
                    None
                }
            };
            if let Some(next) = on {
                at = next;
                step += 1;
                continue;
            }
            // The last other way there was.
            loop {
                if self.back.len() == floor {
                    return None;
                }
                match self.back.pop()? {
                    Back::Was(slot, was) => self.slots[slot] = was,
                    Back::To(other, place) => {
                        (step, at) = (other, place);
                        break;
                    }
                }
            }
        }
    }
}

/// What `$1`, `${name}` and `\$` in a template stand for.
pub fn fill(template: &str, pattern: &Pattern, text: &[u16], found: &[Option<Range<usize>>]) -> Vec<u16> {
    let mut out = Vec::new();
    let mut rest = template.chars().peekable();
    let group = |number: usize, out: &mut Vec<u16>| if let Some(Some(range)) = found.get(number) {
        out.extend(&text[range.clone()]);
    };
    while let Some(ch) = rest.next() {
        match (ch, rest.peek().copied()) {
            ('\\', Some(next)) => {
                out.extend(next.encode_utf16(&mut [0; 2]).iter());
                rest.next();
            }
            ('$', Some('{')) => {
                rest.next();
                let name: String = rest.by_ref().take_while(|&ch| ch != '}').collect();
                if let Some(one) = pattern.names.iter().find(|one| one.0 == name) {
                    group(one.1, &mut out);
                }
            }
            ('$', Some('0'..='9')) => {
                // As many digits as there are groups for.
                let mut number = 0;
                while let Some(digit) = rest.peek().and_then(|ch| ch.to_digit(10)) {
                    let next = number * 10 + digit as usize;
                    if next > pattern.groups() && number != 0 {
                        break;
                    }
                    number = next;
                    rest.next();
                }
                group(number, &mut out);
            }
            _ => out.extend(ch.encode_utf16(&mut [0; 2]).iter()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find_as(pattern: &str, how: How, text: &str) -> Vec<String> {
        let pattern = Pattern::new(pattern, how).unwrap_or_else(|| panic!("{pattern}"));
        let units: Vec<u16> = text.encode_utf16().collect();
        let (mut from, mut out) = (0, Vec::new());
        while let Some(found) = pattern.find(&units, 0..units.len(), from, true) {
            out.push(found.iter().map(|one| one.clone().map_or("-".into(), |range| String::from_utf16_lossy(&units[range]))).collect::<Vec<_>>().join("|"));
            let range = found[0].clone().unwrap();
            from = if range.is_empty() { range.end + 1 } else { range.end };
        }
        out
    }
    fn find(pattern: &str, text: &str) -> Vec<String> {
        find_as(pattern, How::default(), text)
    }

    #[test]
    fn letters_sets_and_groups_are_found() {
        assert_eq!(find("w.lf", "wolf welf w\nlf"), ["wolf", "welf"]);
        assert_eq!(find(r"(\w+)@(\w+)\.(com|org)", "a@b.com, grey@den.org"), ["a@b.com|a|b|com", "grey@den.org|grey|den|org"]);
        assert_eq!(find("[a-c&&[^b]]+|[[:digit:]x]".replace("digit", "number").as_str(), "abcac7x"), ["a", "cac", "7", "x"]);
        assert_eq!(find(r"[]a\]-]+", "]a-]b"), ["]a-]"]);
        assert_eq!(find(r"\p{Lu}\p{Ll}*", "Akela and Çiğ"), ["Akela", "Çiğ"]);
        assert_eq!(find("🐺+|\\x{1F43A}|\\u00e9", "é🐺🐺"), ["é", "🐺🐺"]);
        assert_eq!(find("(a)|(b)", "ab"), ["a|a|-", "b|-|b"]);
        assert_eq!(find(r"\Qa.b\E+", "a.bb axb"), ["a.bb"]);
    }
    #[test]
    fn as_many_as_there_are_or_as_few() {
        assert_eq!(find("a{2,3}", "aaaaaaa"), ["aaa", "aaa"]);
        assert_eq!(find("<.+?>|<.+>", "<a><b>"), ["<a>", "<b>"]);
        assert_eq!(find("<.*>", "<a><b>"), ["<a><b>"]);
        assert_eq!((find("a++a", "aaa"), find("(?>a+)b", "aab")), (vec![], vec![String::from("aab")]));
        assert_eq!(find("(a*)*b", "aab"), ["aab|aa"]);
        assert_eq!(find("x*", "axb"), ["", "x", "", ""]);
        assert_eq!(find("(?:ab)*?c", "ababc"), ["ababc"]);
    }
    #[test]
    fn places_are_looked_at() {
        assert_eq!(find(r"\bwolf\b", "wolf wolfs"), ["wolf"]);
        assert_eq!(find(r"\w+(?=!)", "a b! c"), ["b"]);
        assert_eq!(find(r"(?<=\$)\d+|(?<!\$)\b\d+", "$12 34"), ["12", "34"]);
        assert_eq!(find(r"foo(?!bar)", "foobar foobaz"), ["foo"]);
        assert_eq!((find("^a$", "a\na"), find("(?m)^a$", "a\na"), find("a$", "a\n")), (vec![], vec!["a".into(), "a".into()], vec!["a".into()]));
        assert_eq!((find("(?m)^", "a\r\nb").len(), find(r"\R", "a\r\nb\n").len()), (2, 2));
        assert_eq!(find(r"(\w)\1", "aabbc"), ["aa|a", "bb|b"]);
        assert_eq!(find(r"(?<q>['x]).*?\k<q>", "'a' xbx"), ["'a'|'", "xbx|x"]);
    }
    #[test]
    fn how_it_is_looked_for() {
        assert_eq!(find("(?i)wOLF|É", "Wolf é"), ["Wolf", "é"]);
        assert_eq!(find("a(?i)b|c", "aB C c"), ["aB", "C", "c"]);
        assert_eq!(find("(?i:a)b", "Ab AB"), ["Ab"]);
        assert_eq!(find("(?x) a b # that\n c", "abc"), ["abc"]);
        assert_eq!(find("(?s)a.b", "a\nb"), ["a\nb"]);
        assert_eq!(find_as("a.(", How { plain: true, loosely: true, ..How::default() }, "A.( ab("), ["A.("]);
    }
    #[test]
    fn what_is_no_pattern_is_told() {
        for wrong in ["(", ")", "[a", "a**b(", "*a", "a{3,2}", "\\", "(?<n>a)(?<n>b)", "\\2(a)", "[b-a]", "(?z)", "\\p{None}", "\\y", "(?<1", "a{100000}{100000}"] {
            assert!(Pattern::new(wrong, How::default()).is_none(), "{wrong}");
        }
        assert!(Pattern::new(&"(".repeat(100_000), How::default()).is_none());
        // It gives up and says so by finding nothing.
        assert!(find("(a|aa)+$", &["a".repeat(60).as_str(), "b"].concat()).is_empty());
    }
    #[test]
    fn templates_have_groups_in_them() {
        let pattern = Pattern::new(r"(?<who>\w+) (\w+)", How::default()).unwrap();
        let units: Vec<u16> = "grey wolf".encode_utf16().collect();
        let found = pattern.find(&units, 0..9, 0, true).unwrap();
        assert_eq!(String::from_utf16(&fill(r"$2, ${who} \$1 $0 $20", &pattern, &units, &found)).unwrap(), "wolf, grey $1 grey wolf wolf0");
    }
}
