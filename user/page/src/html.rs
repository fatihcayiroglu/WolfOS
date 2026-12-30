//! HTML to a tree.
//!
//! Pages are full of mistakes and have to be read all the same, but not in
//! every corner as the standard's 80 steps would: this knows which elements
//! end others, which are empty and which hold plain text. An end that fits
//! nothing open is passed over.
use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use crate::entities;

/// The most parts of a page, and how deep they may lie in each other: deeper
/// ones are put beside each other.
pub const MOST_NODES: usize = 40_000;
pub const DEEPEST: usize = 120;
/// The most attributes of an element that are kept.
const MOST_ATTRIBUTES: usize = 40;

/// A part of a page: its place in the tree's list.
pub type Id = u32;
const NONE: Id = Id::MAX;

#[derive(Debug)]
pub struct Element {
    /// In small letters.
    pub name: Cow<'static, str>,
    attributes: Vec<(String, String)>,
}

impl Element {
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|(known, _)| known == name).map(|(_, value)| value.as_str())
    }
}

#[derive(Debug)]
pub enum What {
    Element(Element),
    Text(String),
}

#[derive(Debug)]
struct Node {
    parent: Id,
    first: Id,
    last: Id,
    before: Id,
    next: Id,
    what: What,
}

#[derive(Debug, Default)]
pub struct Document {
    nodes: Vec<Node>,
    /// Whether some of the page was left out.
    pub cut: bool,
    /// Whether scripts run: their text is kept, and `noscript` is not shown.
    pub live: bool,
    /// Places of parts that scripts made and nothing leads to any more.
    free: Vec<Id>,
}

/// What a comment is called, and what holds parts that are to go somewhere
/// together. No element of a page has such a name.
pub const COMMENT: &str = "#comment";
pub const FRAGMENT: &str = "#fragment";

/// Elements with nothing in them.
const EMPTY: [&str; 16] = ["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr", "basefont", "frame"];
/// Those whose text has no elements, and whether it has characters by name.
const PLAIN: [(&str, bool); 8] = [("script", false), ("style", false), ("textarea", true), ("title", true), ("xmp", false), ("iframe", false),
    ("noembed", false), ("noframes", false)];
/// Those that end an open paragraph.
const BLOCKS: [&str; 41] = [
    "address", "article", "aside", "blockquote", "center", "details", "dialog", "dir", "div", "dl", "dt", "dd", "fieldset", "figcaption", "figure", "footer",
    "form", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hgroup", "hr", "li", "listing", "main", "menu", "nav", "ol", "p", "plaintext", "pre", "search",
    "section", "summary", "ul", "table", "xmp",
];
/// What is not looked beyond for something to end.
const WALLS: [&str; 9] = ["table", "td", "th", "caption", "button", "html", "object", "marquee", "template"];
/// Those that belong into the head, as long as nothing else came.
const HEAD: [&str; 8] = ["base", "link", "meta", "title", "style", "script", "noscript", "template"];
const OTHERS: [&str; 56] = [
    "a", "abbr", "acronym", "audio", "b", "bdi", "bdo", "big", "body", "button", "canvas", "caption", "cite", "code", "colgroup", "data", "datalist", "del",
    "dfn", "em", "font", "head", "html", "i", "ins", "kbd", "label", "legend", "map", "mark", "noscript", "object", "optgroup", "option", "output", "picture",
    "progress", "q", "s", "samp", "select", "small", "span", "strike", "strong", "sub", "sup", "svg", "tbody", "td", "tfoot", "th", "thead", "time", "tr", "u",
];

pub(crate) fn known(name: &str) -> Option<&'static str> {
    BLOCKS.iter().chain(&EMPTY).chain(&OTHERS).chain(PLAIN.iter().map(|(name, _)| name)).chain(&WALLS).find(|known| **known == name).copied()
}

fn is(name: &str, names: &[&str]) -> bool {
    names.contains(&name)
}

impl Document {
    pub const ROOT: Id = 0;

    pub fn parse(text: &str) -> Self {
        let mut reader = Reader::new(false);
        reader.read(text);
        reader.document
    }

    /// The same for a page whose scripts will run.
    pub fn parse_live(text: &str) -> Self {
        let mut reader = Reader::new(true);
        reader.read(text);
        // Scripts count on a head and a body.
        if reader.head.is_none() && reader.document.first("head").is_none() && let Some(head) = reader.document.new_element("head") {
            let first = reader.document.children(Self::ROOT).next();
            reader.document.put(head, Self::ROOT, first);
        }
        if reader.body.is_none() {
            reader.begin_body();
        }
        reader.document
    }

    fn node(&self, id: Id) -> &Node {
        &self.nodes[id as usize]
    }

    /// How many parts there are; each `Id` is below it.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn what(&self, id: Id) -> &What {
        &self.node(id).what
    }

    pub fn element(&self, id: Id) -> Option<&Element> {
        match &self.node(id).what {
            What::Element(element) => Some(element),
            What::Text(_) => None,
        }
    }

    /// An element's name; nothing for text.
    pub fn name(&self, id: Id) -> &str {
        self.element(id).map_or("", |element| &element.name)
    }

    pub fn attribute(&self, id: Id, name: &str) -> Option<&str> {
        self.element(id)?.attribute(name)
    }

    pub fn parent(&self, id: Id) -> Option<Id> {
        Some(self.node(id).parent).filter(|id| *id != NONE)
    }

    pub fn before(&self, id: Id) -> Option<Id> {
        Some(self.node(id).before).filter(|id| *id != NONE)
    }

    pub fn next(&self, id: Id) -> Option<Id> {
        Some(self.node(id).next).filter(|id| *id != NONE)
    }

    pub fn children(&self, id: Id) -> impl Iterator<Item = Id> {
        core::iter::successors(Some(self.node(id).first).filter(|id| *id != NONE), |id| self.next(*id))
    }

    pub fn last(&self, id: Id) -> Option<Id> {
        Some(self.node(id).last).filter(|id| *id != NONE)
    }

    /// What it is in, from the nearest on.
    pub fn around(&self, id: Id) -> impl Iterator<Item = Id> {
        core::iter::successors(self.parent(id), |id| self.parent(*id))
    }

    /// All elements in the order of the page.
    pub fn elements(&self) -> impl Iterator<Item = (Id, &Element)> {
        self.below(Self::ROOT).filter_map(|id| self.element(id).filter(|element| !element.name.starts_with('#')).map(|element| (id, element)))
    }

    /// `id` and all in it, in the order of the page.
    pub fn below(&self, id: Id) -> impl Iterator<Item = Id> {
        core::iter::successors(Some(id), move |at| self.after(*at, id, true))
    }

    /// What comes after a part within `top`, in it first if it is to go in.
    fn after(&self, mut at: Id, top: Id, goes_in: bool) -> Option<Id> {
        let first = self.node(at).first;
        if goes_in && first != NONE {
            return Some(first);
        }
        // Beside, or up until there is something beside.
        while at != top {
            match self.node(at) {
                Node { next: NONE, parent, .. } => at = *parent,
                Node { next, .. } => return Some(*next),
            }
        }
        None
    }

    pub fn first(&self, name: &str) -> Option<Id> {
        self.elements().find(|(_, element)| element.name == name).map(|(id, _)| id)
    }

    /// Whether `id` is `other` or in it.
    pub fn within(&self, id: Id, other: Id) -> bool {
        id == other || self.around(id).any(|id| id == other)
    }

    /// All the text in it, blanks as they are.
    pub fn text(&self, id: Id) -> String {
        let mut text = String::new();
        let mut at = Some(id);
        while let Some(part) = at {
            let mut goes_in = true;
            match &self.node(part).what {
                What::Text(own) => text.push_str(own),
                // What a comment says is none of its parts'.
                What::Element(element) => goes_in = part == id || element.name != COMMENT,
            }
            at = self.after(part, id, goes_in);
        }
        text
    }

    /// The same with one blank for many and none around.
    pub fn words(&self, id: Id) -> String {
        words(&self.text(id))
    }

    pub fn title(&self) -> String {
        self.first("title").map(|id| self.words(id)).unwrap_or_default()
    }

    fn add(&mut self, parent: Id, what: What) -> Option<Id> {
        if self.nodes.len() >= MOST_NODES && self.free.is_empty() {
            self.cut = true;
            return None;
        }
        let before = self.nodes.get(parent as usize).map_or(NONE, |node| node.last);
        let node = Node { parent, first: NONE, last: NONE, before, next: NONE, what };
        let id = if let Some(id) = self.free.pop() {
            self.nodes[id as usize] = node;
            id
        } else {
            self.nodes.push(node);
            self.nodes.len() as Id - 1
        };
        if before != NONE {
            self.nodes[before as usize].next = id;
        }
        if let Some(parent) = self.nodes.get_mut(parent as usize) {
            parent.last = id;
            if parent.first == NONE {
                parent.first = id;
            }
        }
        Some(id)
    }
}

/// One blank for many and none around.
pub fn words(text: &str) -> String {
    let mut out = String::new();
    for word in text.split([' ', '\t', '\n', '\r', '\x0c']).filter(|word| !word.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

struct Reader {
    document: Document,
    /// What is open, from the outermost in; never empty.
    open: Vec<Id>,
    head: Option<Id>,
    body: Option<Id>,
}

/// What scripts do to a page.
impl Document {
    pub fn new_element(&mut self, name: &str) -> Option<Id> {
        let name = known(name).map_or_else(|| Cow::Owned(name.into()), Cow::Borrowed);
        self.add(NONE, What::Element(Element { name, attributes: Vec::new() }))
    }

    pub fn new_text(&mut self, text: &str) -> Option<Id> {
        self.add(NONE, What::Text(text.into()))
    }

    /// What a text or comment says is changed.
    pub fn write(&mut self, id: Id, text: &str) {
        if let What::Text(had) = &mut self.nodes[id as usize].what {
            *had = text.into();
            return;
        }
        while self.node(id).first != NONE {
            self.take(self.node(id).first);
        }
        if !text.is_empty() {
            self.add(id, What::Text(text.into()));
        }
    }

    pub fn attributes(&self, id: Id) -> impl Iterator<Item = (&str, &str)> {
        self.element(id).into_iter().flat_map(|element| element.attributes.iter().map(|(name, value)| (&**name, &**value)))
    }

    /// Whether there was room for it.
    pub fn set_attribute(&mut self, id: Id, name: &str, value: &str) -> bool {
        let What::Element(element) = &mut self.nodes[id as usize].what else { return false };
        if let Some((_, had)) = element.attributes.iter_mut().find(|(known, _)| known == name) {
            *had = value.into();
            return true;
        }
        let fits = element.attributes.len() < MOST_ATTRIBUTES;
        if fits {
            element.attributes.push((name.into(), value.into()));
        }
        fits
    }

    pub fn remove_attribute(&mut self, id: Id, name: &str) {
        if let What::Element(element) = &mut self.nodes[id as usize].what {
            element.attributes.retain(|(known, _)| known != name);
        }
    }

    /// The outermost it is in, or itself.
    pub fn top(&self, id: Id) -> Id {
        self.around(id).last().unwrap_or(id)
    }

    /// Take a part out of where it is; it stays there for whoever knows it.
    pub fn take(&mut self, id: Id) {
        let Node { parent, before, next, .. } = *self.node(id);
        if parent == NONE || id == Self::ROOT {
            return;
        }
        match before {
            NONE => self.nodes[parent as usize].first = next,
            before => self.nodes[before as usize].next = next,
        }
        match next {
            NONE => self.nodes[parent as usize].last = before,
            next => self.nodes[next as usize].before = before,
        }
        let node = &mut self.nodes[id as usize];
        (node.parent, node.before, node.next) = (NONE, NONE, NONE);
    }

    /// How many are in each other from `id` on.
    fn height(&self, id: Id) -> usize {
        let own = self.around(id).count();
        self.below(id).filter(|part| self.node(*part).first == NONE).map(|part| self.around(part).count() + 1 - own).max().unwrap_or(1)
    }

    /// Put a part into `parent`, at the end or before one of its own. `false` if
    /// it cannot be there, or they would be too deep in each other.
    pub fn put(&mut self, id: Id, parent: Id, before: Option<Id>) -> bool {
        let holds = self.element(parent).is_some_and(|element| element.name != COMMENT);
        if !holds || id == Self::ROOT || before == Some(id) || self.within(parent, id) || before.is_some_and(|before| self.parent(before) != Some(parent)) {
            return false;
        }
        if self.around(parent).count() + 1 + self.height(id) > DEEPEST + 1 {
            return false;
        }
        self.take(id);
        let (last, next) = match before {
            Some(before) => (self.node(before).before, before),
            None => (self.node(parent).last, NONE),
        };
        let node = &mut self.nodes[id as usize];
        (node.parent, node.before, node.next) = (parent, last, next);
        match last {
            NONE => self.nodes[parent as usize].first = id,
            last => self.nodes[last as usize].next = id,
        }
        match next {
            NONE => self.nodes[parent as usize].last = id,
            next => self.nodes[next as usize].before = id,
        }
        true
    }

    /// Another one like it, in nothing; with all in it if that is wanted.
    pub fn copy(&mut self, id: Id, deep: bool) -> Option<Id> {
        let what = |document: &Self, id: Id| match &document.node(id).what {
            What::Text(text) => What::Text(text.clone()),
            What::Element(element) => What::Element(Element { name: element.name.clone(), attributes: element.attributes.clone() }),
        };
        let copy = self.add(NONE, what(self, id))?;
        // Down and up both at once.
        let (mut from, mut to) = (id, copy);
        while deep {
            let first = self.node(from).first;
            let next = if first != NONE {
                first
            } else {
                while from != id && self.node(from).next == NONE {
                    (from, to) = (self.node(from).parent, self.node(to).parent);
                }
                if from == id {
                    break;
                }
                to = self.node(to).parent;
                self.node(from).next
            };
            from = next;
            to = self.add(to, what(self, next))?;
        }
        Some(copy)
    }

    /// Read `text` and have its parts in a new fragment.
    pub fn read(&mut self, text: &str) -> Option<Id> {
        let mut reader = Reader::new(self.live);
        reader.begin_body();
        let body = reader.now();
        reader.read(text);
        let mut read = reader.document;
        let fragment = self.new_element(FRAGMENT)?;
        // Where each of them came to be.
        let mut places = alloc::vec![NONE; read.len()];
        places[body as usize] = fragment;
        let all: Vec<Id> = read.below(body).skip(1).collect();
        for id in all {
            let parent = places[read.node(id).parent as usize];
            let what = core::mem::replace(&mut read.nodes[id as usize].what, What::Text(String::new()));
            places[id as usize] = self.add(parent, what)?;
        }
        Some(fragment)
    }

    /// As it would be written, itself too or only what is in it.
    pub fn written(&self, id: Id, itself: bool, out: &mut String) {
        let element = match &self.node(id).what {
            What::Text(text) => {
                let plain = self.parent(id).is_some_and(|parent| is(self.name(parent), &["script", "style", "xmp", "iframe", "noembed", "noframes"]) || (self.live && self.name(parent) == "noscript"));
                return if plain { out.push_str(text) } else { escape(text, false, out) };
            }
            What::Element(element) => element,
        };
        if element.name == COMMENT {
            out.push_str("<!--");
            out.push_str(&self.text(id));
            return out.push_str("-->");
        }
        let itself = itself && element.name != FRAGMENT;
        if itself {
            out.push('<');
            out.push_str(&element.name);
            for (name, value) in &element.attributes {
                out.push(' ');
                out.push_str(name);
                out.push_str("=\"");
                escape(value, true, out);
                out.push('"');
            }
            out.push('>');
            if is(&element.name, &EMPTY) {
                return;
            }
        }
        // No deeper than parts may be.
        self.children(id).for_each(|child| self.written(child, true, out));
        if itself {
            out.push_str("</");
            out.push_str(&element.name);
            out.push('>');
        }
    }

    /// Give back the places of what is in no page and `keeps` nothing of; which
    /// they were.
    pub fn sweep(&mut self, keeps: impl Fn(Id) -> bool) -> Vec<Id> {
        let free: alloc::collections::BTreeSet<Id> = self.free.iter().copied().collect();
        let tops: Vec<Id> = (1..self.nodes.len() as Id).filter(|id| self.node(*id).parent == NONE && !free.contains(id) && !keeps(*id)).collect();
        let gone: Vec<Id> = tops.into_iter().flat_map(|top| self.below(top)).collect();
        for id in &gone {
            self.nodes[*id as usize] = Node { parent: NONE, first: NONE, last: NONE, before: NONE, next: NONE, what: What::Text(String::new()) };
        }
        self.free.extend(&gone);
        gone
    }
}

fn escape(text: &str, quotes: bool, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            '<' if !quotes => out.push_str("&lt;"),
            '>' if !quotes => out.push_str("&gt;"),
            '"' if quotes => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

fn blank(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c')
}

/// The name at the start of a tag, in small letters, and its length.
fn name(text: &str) -> (Cow<'static, str>, usize) {
    let len = text.bytes().position(|b| blank(b) || b == b'/' || b == b'>').unwrap_or(text.len());
    let name = text[..len].to_ascii_lowercase();
    (known(&name).map_or(Cow::Owned(name), Cow::Borrowed), len)
}

/// The attributes from `text`, which begins behind the name; and its length up
/// to and with the `>`, or `None` if there is none.
fn attributes(text: &str) -> Option<(Vec<(String, String)>, usize)> {
    let bytes = text.as_bytes();
    let mut list: Vec<(String, String)> = Vec::new();
    let mut at = 0;
    loop {
        while blank(*bytes.get(at)?) || bytes[at] == b'/' {
            at += 1;
        }
        if bytes[at] == b'>' {
            return Some((list, at + 1));
        }
        // A `=` first belongs to the name.
        let from = at;
        at += 1;
        while !(blank(*bytes.get(at)?) || matches!(bytes[at], b'=' | b'>' | b'/')) {
            at += 1;
        }
        let name = text.get(from..at).unwrap_or("").to_ascii_lowercase();
        while blank(*bytes.get(at)?) {
            at += 1;
        }
        let mut value = String::new();
        if bytes[at] == b'=' {
            at += 1;
            while blank(*bytes.get(at)?) {
                at += 1;
            }
            let quote = bytes[at];
            let (from, to) = if matches!(quote, b'"' | b'\'') {
                let from = at + 1;
                let to = from + bytes[from..].iter().position(|b| *b == quote)?;
                at = to + 1;
                (from, to)
            } else {
                let from = at;
                while !(blank(*bytes.get(at)?) || bytes[at] == b'>') {
                    at += 1;
                }
                (from, at)
            };
            entities::decode(text.get(from..to).unwrap_or(""), true, &mut value);
        }
        if list.len() < MOST_ATTRIBUTES && !list.iter().any(|(known, _)| *known == name) {
            list.push((name, value));
        }
    }
}

impl Reader {
    fn new(live: bool) -> Self {
        let mut document = Document { nodes: Vec::new(), cut: false, live, free: Vec::new() };
        document.add(NONE, What::Element(Element { name: Cow::Borrowed("html"), attributes: Vec::new() }));
        Self { document, open: alloc::vec![Document::ROOT], head: None, body: None }
    }

    fn now(&self) -> Id {
        self.open.last().copied().unwrap_or(Document::ROOT)
    }

    fn read(&mut self, text: &str) {
        let mut rest = text;
        while !rest.is_empty() && !self.document.cut {
            let bytes = rest.as_bytes();
            if bytes[0] != b'<' {
                let end = rest.find('<').unwrap_or(rest.len());
                self.text(&rest[..end]);
                rest = &rest[end..];
                continue;
            }
            rest = match bytes.get(1) {
                Some(b'!') if rest.starts_with("<!--") => {
                    // `<!-->` is a whole one.
                    let end = if rest[4..].starts_with('>') { Some(5) } else { rest[4..].find("-->").map(|end| end + 7) };
                    if self.document.live && self.body.is_some() {
                        // Scripts find their places by them.
                        let inner = rest.get(4..end.unwrap_or(rest.len()).saturating_sub(3)).unwrap_or("");
                        if let Some(id) = self.document.add(self.now(), What::Element(Element { name: Cow::Borrowed(COMMENT), attributes: Vec::new() })) {
                            self.document.write(id, inner);
                        }
                    }
                    end.map_or("", |end| &rest[end..])
                }
                Some(b'!' | b'?') => rest.find('>').map_or("", |end| &rest[end + 1..]),
                Some(b'/') if bytes.get(2).is_some_and(u8::is_ascii_alphabetic) => {
                    let (name, _) = name(&rest[2..]);
                    let end = rest.find('>');
                    self.end(&name);
                    end.map_or("", |end| &rest[end + 1..])
                }
                Some(b'/') => rest.find('>').map_or("", |end| &rest[end + 1..]),
                Some(b) if b.is_ascii_alphabetic() => {
                    let (name, len) = name(&rest[1..]);
                    let Some((attributes, end)) = attributes(&rest[1 + len..]) else { return };
                    let rest = &rest[1 + len + end..];
                    let plain = PLAIN.iter().find(|(plain, _)| *plain == name).copied()
                        .or((name == "noscript" && self.document.live).then_some(("noscript", false)));
                    self.start(Element { name, attributes });
                    match plain {
                        Some((name, characters)) => self.plain(name, characters, rest),
                        None => rest,
                    }
                }
                _ => {
                    self.text("<");
                    &rest[1..]
                }
            };
        }
    }

    /// The text of an element that has no others; what comes after its end.
    fn plain<'t>(&mut self, name: &str, characters: bool, text: &'t str) -> &'t str {
        let ends = |at: usize| {
            let rest = &text.as_bytes()[at + 2..];
            rest.len() > name.len() && rest[..name.len()].eq_ignore_ascii_case(name.as_bytes()) && matches!(rest[name.len()], b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r' | b'\x0c')
        };
        let end = text.match_indices("</").map(|(at, _)| at).find(|at| ends(*at)).unwrap_or(text.len());
        let inner = &text[..end];
        let inner = if name == "textarea" { inner.strip_prefix("\r\n").or(inner.strip_prefix('\n')).unwrap_or(inner) } else { inner };
        let mut whole = String::new();
        if characters {
            entities::decode(inner, false, &mut whole);
        } else if name == "style" || (matches!(name, "script" | "noscript") && self.document.live) {
            whole.push_str(inner);
        }
        // Scripts are not kept where nothing runs them.
        if !whole.is_empty() {
            self.document.add(self.now(), What::Text(whole));
        }
        self.end(name);
        text[end..].find('>').map_or("", |at| &text[end + at + 1..])
    }

    fn text(&mut self, text: &str) {
        if self.body.is_none() && text.bytes().all(blank) {
            return;
        }
        if self.is_outside() {
            self.begin_body();
        }
        let now = self.now();
        let last = self.document.node(now).last;
        if last != NONE && let What::Text(before) = &mut self.document.nodes[last as usize].what {
            entities::decode(text, false, before);
            return;
        }
        let mut whole = String::new();
        entities::decode(text, false, &mut whole);
        self.document.add(now, What::Text(whole));
    }

    /// Whether what is seen is yet to begin, also in a `noscript` before it.
    fn is_outside(&self) -> bool {
        let now = self.now();
        now == Document::ROOT || Some(now) == self.head || (self.body.is_none() && self.document.name(now) == "noscript")
    }

    fn begin_body(&mut self) {
        if self.body.is_none() {
            self.open.truncate(1);
            self.push(Element { name: Cow::Borrowed("body"), attributes: Vec::new() });
            self.body = Some(self.now());
        } else {
            self.open.truncate(1);
            self.open.extend(self.body);
        }
    }

    fn push(&mut self, element: Element) {
        let empty = is(&element.name, &EMPTY);
        if self.open.len() >= DEEPEST {
            self.open.pop();
        }
        if let Some(id) = self.document.add(self.now(), What::Element(element))
            && !empty
        {
            self.open.push(id);
        }
    }

    /// End the innermost open one of `names`, and all in it, unless one of
    /// `walls` is before it.
    fn close(&mut self, names: &[&str], walls: &[&str]) -> bool {
        for place in (1..self.open.len()).rev() {
            let name = self.document.name(self.open[place]);
            if is(name, names) {
                self.open.truncate(place);
                return true;
            }
            if is(name, walls) {
                return false;
            }
        }
        false
    }

    /// Take on what a second `html` or `body` says.
    fn merge(&mut self, id: Id, element: Element) {
        if let What::Element(had) = &mut self.document.nodes[id as usize].what {
            for (name, value) in element.attributes {
                if had.attribute(&name).is_none() && had.attributes.len() < MOST_ATTRIBUTES {
                    had.attributes.push((name, value));
                }
            }
        }
    }

    fn start(&mut self, element: Element) {
        let name = &*element.name;
        match name {
            "html" => return self.merge(Document::ROOT, element),
            "head" => {
                if self.head.is_none() && self.body.is_none() {
                    self.push(element);
                    self.head = Some(self.now());
                }
                return;
            }
            "body" | "frameset" => {
                match self.body {
                    Some(body) => self.merge(body, element),
                    None => {
                        self.open.truncate(1);
                        self.push(Element { name: Cow::Borrowed("body"), ..element });
                        self.body = Some(self.now());
                    }
                }
                return;
            }
            _ => {}
        }
        if self.is_outside() && !is(name, &HEAD) {
            self.begin_body();
        } else if self.document.live && self.body.is_none() && self.now() == Document::ROOT {
            // Scripts look for it in the head, wherever it was written.
            match self.head {
                Some(head) => self.open.push(head),
                None => {
                    self.push(Element { name: Cow::Borrowed("head"), attributes: Vec::new() });
                    self.head = Some(self.now());
                }
            }
        }
        if is(name, &BLOCKS) {
            self.close(&["p"], &WALLS);
        }
        match name {
            "li" => _ = self.close(&["li"], &["ul", "ol", "menu", "dir", "table", "td", "th", "template"]),
            "dt" | "dd" => _ = self.close(&["dt", "dd"], &["dl", "table", "td", "th", "template"]),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" if is(self.document.name(self.now()), &["h1", "h2", "h3", "h4", "h5", "h6"]) => _ = self.open.pop(),
            "td" | "th" => _ = self.close(&["td", "th", "caption", "colgroup"], &["tr", "table"]),
            "tr" => _ = self.close(&["tr", "caption", "colgroup"], &["tbody", "thead", "tfoot", "table"]),
            "tbody" | "thead" | "tfoot" => _ = self.close(&["tbody", "thead", "tfoot", "caption", "colgroup"], &["table"]),
            "option" => _ = self.close(&["option"], &["select", "datalist", "optgroup"]),
            "optgroup" => _ = self.close(&["optgroup", "option"], &["select"]),
            "a" => _ = self.close(&["a"], &WALLS),
            "button" => _ = self.close(&["button"], &["table", "td", "th"]),
            "select" | "input" => _ = self.close(&["select"], &WALLS),
            _ => {}
        }
        self.push(element);
    }

    fn end(&mut self, name: &str) {
        match name {
            // What still comes belongs to the page.
            "html" | "body" => {}
            "head" => {
                if Some(self.now()) == self.head {
                    self.open.pop();
                }
            }
            "br" => self.start(Element { name: Cow::Borrowed("br"), attributes: Vec::new() }),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => _ = self.close(&["h1", "h2", "h3", "h4", "h5", "h6"], &WALLS),
            "table" => _ = self.close(&["table"], &["html", "template"]),
            "tr" | "tbody" | "thead" | "tfoot" | "caption" | "colgroup" => _ = self.close(&[name], &["table"]),
            "td" | "th" => _ = self.close(&[name], &["tr", "table"]),
            _ => _ = self.close(&[name], &["table", "td", "th", "caption", "html"]),
        }
        // The head stays open for what belongs there only.
        if self.open.is_empty() {
            self.open.push(Document::ROOT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write;

    /// The tree as text: `p(a "b")`.
    fn tree(document: &Document, id: Id) -> String {
        match document.what(id) {
            What::Text(text) => format!("{text:?}"),
            What::Element(element) => {
                let inner: Vec<String> = document.children(id).map(|id| tree(document, id)).collect();
                let mut out = String::from(&*element.name);
                for (name, value) in &element.attributes {
                    write!(out, "[{name}={value}]").unwrap();
                }
                if inner.is_empty() { out } else { format!("{out}({})", inner.join(" ")) }
            }
        }
    }
    fn read(text: &str) -> String {
        tree(&Document::parse(text), 0)
    }

    #[test]
    fn a_page_as_it_should_be() {
        let text = "<!DOCTYPE html>\n<html lang=tr>\n<head><title>A &amp; B</title><meta charset=utf-8></head>\n<body class='x y'>\n<h1>Hi</h1><!-- no --><p>a<br/>b</body></html>\n";
        assert_eq!(read(text), "html[lang=tr](head(title(\"A & B\") meta[charset=utf-8]) body[class=x y](\"\\n\" h1(\"Hi\") p(\"a\" br \"b\\n\")))");
        assert_eq!(Document::parse(text).title(), "A & B");
    }

    #[test]
    fn what_is_left_out_is_put_in() {
        assert_eq!(read("a<p>b<p>c<div>d"), "html(body(\"a\" p(\"b\") p(\"c\") div(\"d\")))");
        assert_eq!(read("<title>t</title>x"), "html(title(\"t\") body(\"x\"))");
        assert_eq!(read("<head><noscript><link><p>x</noscript>y"), "html(head(noscript(link)) body(p(\"xy\")))");
        assert_eq!(read("<ul><li>a<li>b<ul><li>c</ul><li>d</ul>"), "html(body(ul(li(\"a\") li(\"b\" ul(li(\"c\"))) li(\"d\"))))");
        assert_eq!(read("<dl><dt>a<dd>b<dt>c</dl>"), "html(body(dl(dt(\"a\") dd(\"b\") dt(\"c\"))))");
        assert_eq!(read("<table><tr><td>a<td>b<tr><th>c<p>d</table>e"), "html(body(table(tr(td(\"a\") td(\"b\")) tr(th(\"c\" p(\"d\")))) \"e\"))");
        assert_eq!(read("<select><option>a<option selected>b</select>"), "html(body(select(option(\"a\") option[selected=](\"b\"))))");
        assert_eq!(read("<a href=1>a<a href=2>b"), "html(body(a[href=1](\"a\") a[href=2](\"b\")))");
        assert_eq!(read("<table><tr><td><table><tr><td>x</table>y</table>"), "html(body(table(tr(td(table(tr(td(\"x\"))) \"y\")))))");
    }

    #[test]
    fn ends_that_fit_nothing_and_letters_that_are_no_tags() {
        assert_eq!(read("a</b></td>c</i> 1 < 2 <3 </ x>"), "html(body(\"ac 1 < 2 <3 \"))");
        assert_eq!(read("<table><tr><td><b>x</table></b>y"), "html(body(table(tr(td(b(\"x\")))) \"y\"))");
        assert_eq!(read("<p><b>x</p>y</b>"), "html(body(p(b(\"x\")) \"y\"))");
        assert_eq!(read("x<div"), "html(body(\"x\"))");
        assert_eq!(read("x<!-- open"), "html(body(\"x\"))");
        assert_eq!(read(""), "html");
    }

    #[test]
    fn plain_text_has_no_elements_in_it() {
        assert_eq!(read("<body><script>if (a<b) '</p>'</script>x<style>p{}</STYLE ><textarea>\n<b>&lt;</textarea>"),
            "html(body(script \"x\" style(\"p{}\") textarea(\"<b><\")))");
        assert_eq!(read("<title>a<b></title>"), "html(title(\"a<b>\"))");
        assert_eq!(read("<style>p"), "html(style(\"p\"))");
    }

    #[test]
    fn attributes_however_they_are_written() {
        assert_eq!(read("<br A=1 b='x \"y' c=\"a>b\" d e = f a=2 g=/x/ h=&amp;>"), "html(body(br[a=1][b=x \"y][c=a>b][d=][e=f][g=/x/][h=&]))");
        assert_eq!(read("<br/><br a=''/>"), "html(body(br br[a=]))");
        assert_eq!(read("<br =a şu=\"ğ\">"), "html(body(br[=a=][şu=ğ]))");
    }

    #[test]
    fn no_page_is_too_much() {
        let deep = Document::parse(&"<div>".repeat(5000));
        assert!(deep.len() == 5002 && !deep.cut);
        assert!((0..deep.len() as Id).all(|id| deep.around(id).count() <= DEEPEST));
        let many = Document::parse(&"<br>".repeat(MOST_NODES + 10));
        assert!(many.cut && many.len() == MOST_NODES);
        // Every beginning of a page is one.
        let text = "<!DOCTYPE html><html><head><title>ş&amp;</title><!--x--></head><body a='1' b=2><table><tr><td>é<p>ü</table><script>a</script></body>";
        for end in (0..text.len()).filter(|at| text.is_char_boundary(*at)) {
            let _ = Document::parse(&text[..end]);
        }
    }

    #[test]
    fn what_scripts_do() {
        let mut page = Document::parse_live("<div id=a>x<p>y<b>z</b></p>w</div><script>a<b</script><!--c-->");
        assert_eq!(tree(&page, 0), "html(head body(div[id=a](\"x\" p(\"y\" b(\"z\")) \"w\") script(\"a<b\") #comment(\"c\")))");
        let (body, div, p, bold) = (page.first("body").unwrap(), page.first("div").unwrap(), page.first("p").unwrap(), page.first("b").unwrap());
        // Moved before, to the end, and never into itself.
        assert!(page.put(bold, body, Some(div)) && page.put(p, body, None));
        assert!(!page.put(div, div, None) && !page.put(body, div, None) && !page.put(p, div, Some(bold)));
        assert_eq!(page.elements().map(|(_, element)| &*element.name).collect::<Vec<_>>(), ["html", "head", "body", "b", "div", "script", "p"]);
        assert_eq!(page.text(body), "zxwa<by");
        let mut out = String::new();
        page.set_attribute(div, "title", "\"<&");
        page.written(body, false, &mut out);
        assert_eq!(out, "<b>z</b><div id=\"a\" title=\"&quot;<&amp;\">xw</div><script>a<b</script><!--c--><p>y</p>");
        // Read again it is the same.
        let read = page.read(&out).unwrap();
        let mut again = String::new();
        page.written(read, true, &mut again);
        assert_eq!(out, again);
        let copy = page.copy(body, true).unwrap();
        assert_eq!(tree(&page, copy), tree(&page, body));
        assert_eq!(tree(&page, read).replace(FRAGMENT, "body").replace("\"xw\"", "\"x\" \"w\""), tree(&page, body));
        // What nobody knows gives its place back.
        let (had, reads) = (page.len(), page.below(read).count());
        page.take(p);
        let gone = page.sweep(|id| id == copy);
        assert_eq!(gone.len(), reads + 2);
        for _ in 0..gone.len() {
            page.new_text("t").unwrap();
        }
        assert_eq!(page.len(), had);
    }

    #[test]
    fn rows_and_options_are_read_by_themselves() {
        let mut page = Document::parse_live("");
        for (text, wanted) in [("<tr><td>a<td>b", "#fragment(tr(td(\"a\") td(\"b\")))"), ("<option>a<option>b", "#fragment(option(\"a\") option(\"b\"))"), ("<title>t</title> <style>p</style>", "#fragment(title(\"t\") \" \" style(\"p\"))"), ("", "#fragment")] {
            let read = page.read(text).unwrap();
            assert_eq!(tree(&page, read), wanted);
        }
    }

    #[test]
    fn what_is_for_no_scripts_is_only_words() {
        let page = Document::parse_live("<title>t</title><noscript>no <img src=a></noscript><p>x");
        assert_eq!(tree(&page, 0), "html(head(title(\"t\") noscript(\"no <img src=a>\")) body(p(\"x\")))");
        let mut out = String::new();
        page.written(page.first("noscript").unwrap(), true, &mut out);
        assert_eq!(out, "<noscript>no <img src=a></noscript>");
    }

    #[test]
    fn scripts_put_nothing_too_deep() {
        let mut page = Document::parse_live("<body>");
        let mut at = page.first("body").unwrap();
        let mut deep = 0;
        loop {
            let next = page.new_element("div").unwrap();
            if !page.put(next, at, None) {
                break;
            }
            (at, deep) = (next, deep + 1);
        }
        assert!(deep < DEEPEST && deep > 100, "{deep}");
        assert!(page.elements().all(|(id, _)| page.around(id).count() <= DEEPEST));
        // Not as something that is deep already.
        let outer = page.new_element("div").unwrap();
        let inner = page.new_element("div").unwrap();
        assert!(page.put(inner, outer, None));
        let body = page.first("body").unwrap();
        let low = page.around(at).nth(1).unwrap();
        assert!(!page.put(outer, low, None) || page.elements().all(|(id, _)| page.around(id).count() <= DEEPEST));
        assert!(page.put(outer, body, None));
    }

    #[test]
    fn the_way_around_the_tree() {
        let document = Document::parse("<div id=a>x<p>y<b>z</b></p>w</div>v");
        let div = document.first("div").unwrap();
        let bold = document.first("b").unwrap();
        assert_eq!((document.text(div), document.text(bold)), ("xyzw".into(), "z".into()));
        assert!(document.within(bold, div) && !document.within(div, bold));
        assert_eq!(document.before(document.first("p").unwrap()), document.children(div).next());
        assert_eq!(words(" a \n\t b  c "), "a b c");
    }
}
