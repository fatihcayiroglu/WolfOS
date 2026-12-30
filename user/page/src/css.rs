//! Style sheets: which rules there are and which are for an element.
//!
//! Selectors know names, ids, classes, attributes, the common tests of place
//! and all four combinators. A rule with something else in its selector is
//! left out, as the standard wants, and so is what `@supports` asks about.
use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use crate::html::{Document, Id};

/// The most of all sheets of a page together.
pub const MOST_RULES: usize = 20_000;
pub const MOST_BYTES: usize = 2 << 20;
/// The most parts of a selector, and tries to fit one to an element.
const MOST_PARTS: usize = 12;
const MOST_TRIES: u32 = 2000;
const DEEPEST: u32 = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Declaration {
    /// In small letters, but for `--names`.
    pub name: String,
    pub value: String,
    pub important: bool,
}

/// What the window is, for `@media`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Media {
    pub width: i32,
    pub height: i32,
    pub dark: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fits {
    There,
    Is,
    Begins,
    Ends,
    Holds,
    /// One of its words.
    Word,
    /// It, or it and a `-`.
    Part,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Test {
    Name(String),
    Id(String),
    Class(String),
    Attribute(String, Fits, String),
    Root,
    Link,
    Empty,
    /// The `a`n+`b`th of its parent's, from the front or the back, of all or
    /// of the same name.
    Place { a: i32, b: i32, back: bool, same: bool },
    Not(Vec<Vec<Test>>),
    Any(Vec<Vec<Test>>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Beside {
    In,
    Child,
    Next,
    After,
}

/// From the last part, which is about the element itself, to the first.
#[derive(Debug)]
struct Selector {
    last: Vec<Test>,
    rest: Vec<(Beside, Vec<Test>)>,
}

#[derive(Debug)]
struct Rule {
    selector: Selector,
    weight: u32,
    block: Rc<Vec<Declaration>>,
}

#[derive(Debug)]
pub struct Css {
    media: Media,
    rules: Vec<Rule>,
    /// Rules by what their last part surely wants.
    by_id: BTreeMap<String, Vec<u32>>,
    by_class: BTreeMap<String, Vec<u32>>,
    by_name: BTreeMap<String, Vec<u32>>,
    others: Vec<u32>,
    bytes: usize,
}

/// Where the text up to one of `ends` is over, outside of quotes and brackets.
fn until(text: &str, ends: &[u8]) -> usize {
    let bytes = text.as_bytes();
    let (mut at, mut deep) = (0, 0u32);
    while at < bytes.len() {
        let b = bytes[at];
        if deep == 0 && ends.contains(&b) {
            return at;
        }
        match b {
            b'\\' => at += 1,
            b'"' | b'\'' => {
                at += 1;
                while at < bytes.len() && bytes[at] != b && bytes[at] != b'\n' {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
            }
            b'(' | b'[' | b'{' => deep += 1,
            b')' | b']' | b'}' => deep = deep.saturating_sub(1),
            _ => {}
        }
        at += 1;
    }
    bytes.len()
}

fn split(text: &str, by: u8) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut rest = text;
    loop {
        let end = until(rest, &[by]);
        parts.push(rest[..end].trim());
        match rest.get(end + 1..) {
            Some(more) => rest = more,
            None => return parts,
        }
    }
}

fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("/*") {
        out.push_str(&rest[..at]);
        out.push(' ');
        rest = rest[at + 2..].find("*/").map_or("", |end| &rest[at + end + 4..]);
    }
    out.push_str(rest);
    out
}

/// The declarations of a block, or of a `style` attribute.
pub fn declarations(text: &str) -> Vec<Declaration> {
    split(text, b';').into_iter().filter_map(|part| {
        let (name, value) = part.split_once(':')?;
        let (name, value) = (name.trim(), value.trim());
        let (value, important) = match value.rsplit_once('!') {
            Some((value, word)) if word.trim().eq_ignore_ascii_case("important") => (value.trim_end(), true),
            _ => (value, false),
        };
        let name = if name.starts_with("--") { String::from(name) } else { name.to_ascii_lowercase() };
        let plain = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_') || b >= 0x80);
        plain.then(|| Declaration { name, value: value.into(), important })
    }).collect()
}

/// A name at the start of `text`, and the rest.
fn word(text: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut letters = text.char_indices();
    let end = loop {
        match letters.next() {
            Some((_, c)) if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') || !c.is_ascii() => out.push(c),
            Some((_, '\\')) => {
                let rest = letters.as_str();
                let digits = rest.bytes().take(6).take_while(u8::is_ascii_hexdigit).count();
                if digits == 0 {
                    out.push(letters.next()?.1);
                } else {
                    out.push(u32::from_str_radix(&rest[..digits], 16).ok().and_then(char::from_u32).unwrap_or('\u{fffd}'));
                    for _ in 0..digits {
                        letters.next();
                    }
                    if letters.as_str().starts_with(' ') {
                        letters.next();
                    }
                }
            }
            Some((at, _)) => break at,
            None => break text.len(),
        }
    };
    (!out.is_empty()).then(|| (out, &text[end..]))
}

/// What is in the brackets `text` starts with, and the rest.
fn inside(text: &str, close: u8) -> Option<(&str, &str)> {
    let inner = &text[1..];
    let end = until(inner, &[close]);
    Some((inner[..end].trim(), inner.get(end + 1..)?))
}

/// `2n+1`, `odd`, `3`.
fn nth(text: &str) -> Option<(i32, i32)> {
    let text: String = text.chars().filter(|c| !c.is_ascii_whitespace()).map(|c| c.to_ascii_lowercase()).collect();
    match &*text {
        "odd" => return Some((2, 1)),
        "even" => return Some((2, 0)),
        _ => {}
    }
    let number = |text: &str| text.strip_prefix('+').unwrap_or(text).parse::<i32>().ok().filter(|n| n.abs() < 1 << 20);
    match text.split_once('n') {
        None => Some((0, number(&text)?)),
        Some((a, b)) => {
            let a = match a { "" | "+" => 1, "-" => -1, a => number(a)? };
            Some((a, if b.is_empty() { 0 } else { number(b)? }))
        }
    }
}

fn attribute(text: &str) -> Option<Test> {
    let (name, rest) = word(text)?;
    let name = name.to_ascii_lowercase();
    let rest = rest.trim();
    if rest.is_empty() {
        return Some(Test::Attribute(name, Fits::There, String::new()));
    }
    let (fits, rest) = match rest.as_bytes()[0] {
        b'=' => (Fits::Is, &rest[1..]),
        b if rest.as_bytes().get(1) == Some(&b'=') => (match b {
            b'^' => Fits::Begins,
            b'$' => Fits::Ends,
            b'*' => Fits::Holds,
            b'~' => Fits::Word,
            b'|' => Fits::Part,
            _ => return None,
        }, &rest[2..]),
        _ => return None,
    };
    let rest = rest.trim();
    let value = match rest.as_bytes().first()? {
        quote @ (b'"' | b'\'') => &rest[1..1 + rest[1..].find(*quote as char)?],
        _ => rest.split_ascii_whitespace().next()?,
    };
    Some(Test::Attribute(name, fits, value.into()))
}

/// The tests of one element at the start of `text`, and the rest.
fn tests(text: &str, deep: u32) -> Option<(Vec<Test>, &str)> {
    let (mut tests, mut rest) = (Vec::new(), text);
    let place = |a, b, back, same| Test::Place { a, b, back, same };
    let mut any = false;
    loop {
        match rest.as_bytes().first() {
            Some(b'*') if !any => rest = &rest[1..],
            Some(b'#') => {
                let (name, more) = word(&rest[1..])?;
                tests.push(Test::Id(name));
                rest = more;
            }
            Some(b'.') => {
                let (name, more) = word(&rest[1..])?;
                tests.push(Test::Class(name));
                rest = more;
            }
            Some(b'[') => {
                let (inner, more) = inside(rest, b']')?;
                tests.push(attribute(inner)?);
                rest = more;
            }
            Some(b':') => {
                // `::before` and the like are no elements here.
                let (name, more) = word(&rest[1..])?;
                rest = more;
                let mut words = None;
                if rest.starts_with('(') {
                    let (inner, more) = inside(rest, b')')?;
                    (words, rest) = (Some(inner), more);
                }
                let test = match (&*name.to_ascii_lowercase(), words) {
                    ("root", None) => Test::Root,
                    ("link" | "any-link", None) => Test::Link,
                    ("empty", None) => Test::Empty,
                    ("first-child", None) => place(0, 1, false, false),
                    ("last-child", None) => place(0, 1, true, false),
                    ("first-of-type", None) => place(0, 1, false, true),
                    ("last-of-type", None) => place(0, 1, true, true),
                    ("only-child", None) => {
                        tests.push(place(0, 1, false, false));
                        place(0, 1, true, false)
                    }
                    (name @ ("nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type"), Some(words)) => {
                        let (a, b) = nth(words)?;
                        place(a, b, name.contains("last"), name.ends_with("type"))
                    }
                    ("not", Some(words)) => Test::Not(choices(words, deep)?),
                    ("is" | "where" | "matches", Some(words)) => Test::Any(choices(words, deep)?),
                    _ => return None,
                };
                tests.push(test);
            }
            Some(b) if !any && (b.is_ascii_alphabetic() || *b == b'\\' || *b >= 0x80) => {
                let (name, more) = word(rest)?;
                tests.push(Test::Name(name.to_ascii_lowercase()));
                rest = more;
            }
            _ if any => return Some((tests, rest)),
            _ => return None,
        }
        any = true;
    }
}

/// Elements given by one part each, with commas between.
fn choices(text: &str, deep: u32) -> Option<Vec<Vec<Test>>> {
    if deep == 0 {
        return None;
    }
    split(text, b',').into_iter().map(|one| tests(one, deep - 1).filter(|(_, rest)| rest.is_empty()).map(|(tests, _)| tests)).collect()
}

fn selector(text: &str) -> Option<Selector> {
    let (mut last, mut rest) = tests(text.trim(), DEEPEST)?;
    let mut before = Vec::new();
    while !rest.is_empty() {
        let next = rest.trim_start();
        let (beside, next) = match next.as_bytes().first()? {
            b'>' => (Beside::Child, &next[1..]),
            b'+' => (Beside::Next, &next[1..]),
            b'~' => (Beside::After, &next[1..]),
            _ if next.len() < rest.len() => (Beside::In, next),
            _ => return None,
        };
        if before.len() >= MOST_PARTS {
            return None;
        }
        let (tests, more) = tests(next.trim_start(), DEEPEST)?;
        before.push((beside, core::mem::replace(&mut last, tests)));
        rest = more;
    }
    before.reverse();
    Some(Selector { last, rest: before })
}

/// Selectors a script asks with.
#[derive(Debug)]
pub struct Wanted(Vec<Selector>);

impl Wanted {
    /// None if it is not understood.
    pub fn new(text: &str) -> Option<Self> {
        let all: Option<Vec<Selector>> = split(text, b',').into_iter().map(selector).collect();
        all.filter(|all| !all.is_empty()).map(Self)
    }

    pub fn fits(&self, document: &Document, id: Id) -> bool {
        self.0.iter().any(|one| fits(document, id, &one.last) && fits_rest(document, id, &one.rest, &mut { MOST_TRIES }))
    }
}

fn weight(tests: &[Test]) -> u32 {
    tests.iter().map(|test| match test {
        Test::Id(_) => 1 << 16,
        Test::Name(_) => 1,
        Test::Not(list) | Test::Any(list) => list.iter().map(|tests| weight(tests)).max().unwrap_or(0),
        _ => 1 << 8,
    }).sum()
}

/// Whether one test of a `@media` is so.
fn feature(text: &str, media: Media) -> bool {
    let (name, value) = match text.split_once(':') {
        Some((name, value)) => (name.trim(), value.trim()),
        None => return matches!(text, "width" | "height" | "color") || range(text, media),
    };
    let size = || crate::style::length(value, 16 * 64, 16 * 64, media).map(|size| size.of(0));
    match name {
        "min-width" | "min-device-width" => size().is_some_and(|size| media.width >= size),
        "max-width" | "max-device-width" => size().is_some_and(|size| media.width <= size),
        "min-height" => size().is_some_and(|size| media.height >= size),
        "max-height" => size().is_some_and(|size| media.height <= size),
        "prefers-color-scheme" => value == if media.dark { "dark" } else { "light" },
        "prefers-reduced-motion" => value == "reduce",
        "orientation" => value == if media.width >= media.height { "landscape" } else { "portrait" },
        "hover" | "any-hover" => value == "hover",
        "pointer" | "any-pointer" => value == "fine",
        "scripting" => value == "none",
        _ => false,
    }
}

/// `width >= 600px` and `400px <= width`, or both in one.
fn range(text: &str, media: Media) -> bool {
    let side = |text: &str| match text {
        "width" => Some(media.width),
        "height" => Some(media.height),
        size => crate::style::length(size, 16 * 64, 16 * 64, media).map(|size| size.of(0)),
    };
    let mut rest = text;
    let mut so = false;
    while let Some(at) = rest.find(['<', '>', '=']) {
        let len = 1 + usize::from(rest.as_bytes().get(at + 1) == Some(&b'='));
        let right = &rest[at + len..];
        let next = &right[..right.find(['<', '>', '=']).unwrap_or(right.len())];
        let (Some(a), Some(b)) = (side(rest[..at].trim()), side(next.trim())) else { return false };
        let fits = match &rest[at..at + len] {
            "<" => a < b,
            "<=" => a <= b,
            ">" => a > b,
            ">=" => a >= b,
            _ => a == b,
        };
        if !fits {
            return false;
        }
        (rest, so) = (right, true);
    }
    so
}

/// Whether `@media TEXT` is about this window.
fn media_fits(text: &str, media: Media) -> bool {
    let text = text.to_ascii_lowercase();
    split(&text, b',').into_iter().any(|one| {
        let (one, no) = match one.strip_prefix("not ") {
            Some(rest) => (rest.trim(), true),
            None => (one.strip_prefix("only ").unwrap_or(one).trim(), false),
        };
        let so = one.is_empty() || one.split(" and ").all(|part| {
            let part = part.trim();
            match part.strip_prefix('(').and_then(|part| part.strip_suffix(')')) {
                Some(inner) => feature(inner.trim(), media),
                None => matches!(part, "all" | "screen"),
            }
        });
        so != no
    })
}

impl Css {
    pub fn new(media: Media) -> Self {
        Self { media, rules: Vec::new(), by_id: BTreeMap::new(), by_class: BTreeMap::new(), by_name: BTreeMap::new(), others: Vec::new(), bytes: 0 }
    }

    pub fn media(&self) -> Media {
        self.media
    }

    /// Whether a sheet of `link media=TEXT` is wanted.
    pub fn wants(&self, media: &str) -> bool {
        media_fits(media, self.media)
    }

    /// The rules of another sheet, after those that are there.
    pub fn add(&mut self, text: &str) {
        self.bytes = self.bytes.saturating_add(text.len());
        if self.bytes <= MOST_BYTES {
            self.read(&without_comments(text), DEEPEST);
        }
    }

    fn read(&mut self, text: &str, deep: u32) {
        let mut rest = text.trim_start();
        while !rest.is_empty() && self.rules.len() < MOST_RULES {
            let end = until(rest, b"{;");
            let head = rest[..end].trim();
            if rest.as_bytes().get(end) != Some(&b'{') {
                // `@import x;` or nonsense.
                rest = rest.get(end + 1..).unwrap_or("").trim_start();
                continue;
            }
            let inner = &rest[end + 1..];
            let close = until(inner, b"}");
            let block = &inner[..close];
            rest = inner.get(close + 1..).unwrap_or("").trim_start();
            let head = head.trim_start_matches("<!--").trim_start_matches("-->").trim();
            if let Some(at) = head.strip_prefix('@') {
                let (name, words) = at.split_at(at.find([' ', '(', '\n', '\t']).unwrap_or(at.len()));
                let wanted = match &*name.to_ascii_lowercase() {
                    "media" => media_fits(words.trim(), self.media),
                    "layer" | "scope" => true,
                    _ => false,
                };
                if wanted && deep > 0 {
                    self.read(block, deep - 1);
                }
                continue;
            }
            let block = Rc::new(declarations(block));
            if !block.is_empty() {
                for one in split(head, b',') {
                    if let Some(selector) = selector(one) {
                        self.rule(selector, block.clone());
                    }
                }
            }
        }
    }

    fn rule(&mut self, selector: Selector, block: Rc<Vec<Declaration>>) {
        if self.rules.len() >= MOST_RULES {
            return;
        }
        let n = self.rules.len() as u32;
        let last = &selector.last;
        let find = |of: fn(&Test) -> Option<&String>| last.iter().find_map(of).cloned();
        if let Some(id) = find(|test| if let Test::Id(id) = test { Some(id) } else { None }) {
            self.by_id.entry(id).or_default().push(n);
        } else if let Some(class) = find(|test| if let Test::Class(class) = test { Some(class) } else { None }) {
            self.by_class.entry(class).or_default().push(n);
        } else if let Some(name) = find(|test| if let Test::Name(name) = test { Some(name) } else { None }) {
            self.by_name.entry(name).or_default().push(n);
        } else {
            self.others.push(n);
        }
        let weight = weight(last) + selector.rest.iter().map(|(_, tests)| weight(tests)).sum::<u32>();
        self.rules.push(Rule { selector, weight, block });
    }

    /// The blocks for an element, from the weakest to the strongest.
    pub fn blocks(&self, document: &Document, id: Id) -> Vec<Rc<Vec<Declaration>>> {
        let Some(element) = document.element(id) else { return Vec::new() };
        let mut found: Vec<(u32, u32)> = Vec::new();
        let mut look = |rules: &[u32]| {
            for &n in rules {
                let rule = &self.rules[n as usize];
                let mut tries = MOST_TRIES;
                if fits(document, id, &rule.selector.last) && fits_rest(document, id, &rule.selector.rest, &mut tries) {
                    found.push((rule.weight, n));
                }
            }
        };
        look(&self.others);
        if let Some(rules) = self.by_name.get(&*element.name) {
            look(rules);
        }
        for class in element.attribute("class").unwrap_or("").split_ascii_whitespace() {
            if let Some(rules) = self.by_class.get(class) {
                look(rules);
            }
        }
        if let Some(rules) = element.attribute("id").and_then(|id| self.by_id.get(id)) {
            look(rules);
        }
        found.sort_unstable();
        found.dedup();
        found.into_iter().map(|(_, n)| self.rules[n as usize].block.clone()).collect()
    }
}

fn beside(document: &Document, id: Id) -> Option<Id> {
    core::iter::successors(document.before(id), |id| document.before(*id)).find(|id| document.element(*id).is_some())
}

/// Which one of its parent's elements it is, from 1; far ones are all the same.
fn place(document: &Document, id: Id, back: bool, same: bool) -> i32 {
    let step = |id: Id| if back { document.next(id) } else { document.before(id) };
    let name = document.name(id);
    let others = core::iter::successors(step(id), |id| step(*id)).take(2000)
        .filter(|id| document.element(*id).is_some_and(|element| !same || element.name == name));
    1 + others.count() as i32
}

fn fits(document: &Document, id: Id, tests: &[Test]) -> bool {
    let Some(element) = document.element(id) else { return false };
    tests.iter().all(|test| match test {
        Test::Name(name) => element.name == *name,
        Test::Id(id) => element.attribute("id") == Some(id),
        Test::Class(class) => element.attribute("class").is_some_and(|all| all.split_ascii_whitespace().any(|one| one == class)),
        Test::Attribute(name, how, value) => element.attribute(name).is_some_and(|has| match how {
            Fits::There => true,
            Fits::Is => has == value,
            Fits::Begins => !value.is_empty() && has.starts_with(&**value),
            Fits::Ends => !value.is_empty() && has.ends_with(&**value),
            Fits::Holds => !value.is_empty() && has.contains(&**value),
            Fits::Word => has.split_ascii_whitespace().any(|one| one == value),
            Fits::Part => has.strip_prefix(&**value).is_some_and(|rest| rest.is_empty() || rest.starts_with('-')),
        }),
        Test::Root => id == Document::ROOT,
        Test::Link => element.name == "a" && element.attribute("href").is_some(),
        Test::Empty => document.children(id).next().is_none(),
        Test::Place { a, b, back, same } => {
            let n = place(document, id, *back, *same) - b;
            if *a == 0 { n == 0 } else { n % a == 0 && n / a >= 0 }
        }
        Test::Not(list) => !list.iter().any(|tests| fits(document, id, tests)),
        Test::Any(list) => list.iter().any(|tests| fits(document, id, tests)),
    })
}

fn fits_rest(document: &Document, id: Id, rest: &[(Beside, Vec<Test>)], tries: &mut u32) -> bool {
    let Some(((how, tests), rest)) = rest.split_first() else { return true };
    let step = |id: Id| if matches!(how, Beside::In | Beside::Child) { document.parent(id) } else { beside(document, id) };
    let mut at = step(id);
    while let Some(other) = at {
        if *tries == 0 {
            return false;
        }
        *tries -= 1;
        if fits(document, other, tests) && fits_rest(document, other, rest, tries) {
            return true;
        }
        if matches!(how, Beside::Child | Beside::Next) {
            return false;
        }
        at = step(other);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Media = Media { width: 800, height: 600, dark: false };

    /// The colours that the rules give each element with an id, in order.
    fn colours(css: &str, html: &str) -> String {
        let document = Document::parse(html);
        let mut sheet = Css::new(WINDOW);
        sheet.add(css);
        document.elements().filter_map(|(id, element)| {
            let name = element.attribute("id")?;
            let all: Vec<String> = sheet.blocks(&document, id).iter().flat_map(|block| block.iter().map(|d| d.value.clone())).collect();
            Some(std::format!("{name}:{}", all.join(",")))
        }).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn each_selector_finds_its_own() {
        let html = "<div id=a class='x y'><p id=b>1</p><p id=c lang=en-GB title='one two'>2</p><span id=d><a id=e href=/f.pdf>l</a></span></div><p id=f></p>";
        for (css, found) in [
            ("p", "a: b:1 c:1 d: e: f:1"), ("*", "a:1 b:1 c:1 d:1 e:1 f:1"), (".x", "a:1 b: c: d: e: f:"), (".x.y, #f", "a:1 b: c: d: e: f:1"),
            ("div p", "a: b:1 c:1 d: e: f:"), ("div > a", "a: b: c: d: e: f:"), ("div a", "a: b: c: d: e:1 f:"), ("p + p", "a: b: c:1 d: e: f:"),
            ("p ~ span a", "a: b: c: d: e:1 f:"), ("div>p:first-child", "a: b:1 c: d: e: f:"), ("p:last-of-type", "a: b: c:1 d: e: f:1"),
            ("[lang|=en]", "a: b: c:1 d: e: f:"), ("[title~=\"two\"]", "a: b: c:1 d: e: f:"), ("a[href$='.pdf']", "a: b: c: d: e:1 f:"),
            ("a[href^=http]", "a: b: c: d: e: f:"), (":not(p, div, html, body)", "a: b: c: d:1 e:1 f:"), ("body :is(a, .x)", "a:1 b: c: d: e:1 f:"),
            ("div :nth-child(2n)", "a: b: c:1 d: e: f:"), ("p:empty", "a: b: c: d: e: f:1"), ("a:link", "a: b: c: d: e:1 f:"), ("a:hover, p::before, p:bad(", "a: b: c: d: e: f:"),
            ("P", "a: b:1 c:1 d: e: f:1"), ("p,,", "a: b:1 c:1 d: e: f:1"), ("> p", "a: b: c: d: e: f:"),
        ] {
            assert_eq!(colours(&std::format!("{css} {{ color: 1 }}"), html), found, "{css}");
        }
    }

    #[test]
    fn the_stronger_rule_is_later() {
        let html = "<p id=a class=c>";
        assert_eq!(colours("#a{color:3} .c{color:2} p{color:1}", html), "a:1,2,3");
        assert_eq!(colours("p.c{color:1} body p{color:0} .c{color:x} p.c{color:2}", html), "a:0,x,1,2");
    }

    #[test]
    fn sheets_with_mistakes_and_what_is_for_others() {
        let html = "<p id=a>";
        assert_eq!(colours("@import 'x'; @charset \"u\"; /* p{color:0} */ p{color:1;;b}} p{color:2} p{color:3", html), "a:1,3");
        assert_eq!(colours("@font-face{src:x} @media print{p{color:1}} @media screen and (min-width:600px){p{color:2}}", html), "a:2");
        assert_eq!(colours("@media (max-width: 30em), print{p{color:1}} @media not print{p{color:2}} @media (width >= 800px){p{color:3}}", html), "a:2,3");
        assert_eq!(colours("@media (400px <= width < 800px){p{color:1}} @supports (display:grid){p{color:2}} @layer a{p{color:3}}", html), "a:3");
        assert_eq!(colours("p{background:url(data:a;b}c);color:1} p{content:'}';color:2}", html), "a:url(data:a;b}c),1,'}',2");
        for end in 0..60 {
            let css = "@media (min-width:1px){p:not(.a)>b[c='d']{e:f!important}} /*x*/";
            colours(&css[..end.min(css.len())], html);
        }
        colours(&"@media all{".repeat(100), html);
        colours(&std::format!("p{}{{a:b}}", ":not(p".repeat(100)), html);
    }

    #[test]
    fn declarations_are_read_one_by_one() {
        let all = declarations("Color : RED ! important; --My-Var: a b; margin:0 auto;; x; :y; a b:c");
        let all: Vec<_> = all.iter().map(|d| (&*d.name, &*d.value, d.important)).collect();
        assert_eq!(all, [("color", "RED", true), ("--My-Var", "a b", false), ("margin", "0 auto", false)]);
    }

    #[test]
    fn a_long_selector_does_not_take_forever() {
        let html = std::format!("{}<b id=a>", "<div>".repeat(100));
        let css = std::format!("i {}b{{color:1}}", "div ".repeat(MOST_PARTS - 1));
        assert_eq!(colours(&css, &html), "a:");
    }
}
