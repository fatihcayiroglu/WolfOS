//! XML read from its start to its end, one thing after the other (ADR-0584).
//!
//! What a document names outside of itself is never fetched, and what it
//! declares itself is used only where it is plain text, so that no short
//! document can become a long one.

use alloc::{
    collections::BTreeMap,
    string::{String, ToString},
    vec::Vec,
};

/// How deep elements may lie in each other.
const DEEP: usize = 4096;

#[derive(Debug, PartialEq)]
pub enum Event<'a> {
    Start { name: &'a str, attributes: &'a [(String, String)] },
    End { name: &'a str },
    Text(&'a str),
    Kept(&'a str),
    Comment(&'a str),
    Instruction { name: &'a str, text: &'a str },
    Entity { name: &'a str, value: &'a str },
}
/// What is wrong, by the numbers `NSXMLParser` has for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Empty = 4,
    Early = 5,
    BadReference = 8,
    BadCharacter = 9,
    NoSemicolon = 23,
    Unknown = 26,
    UnknownEncoding = 32,
    LessInAttribute = 38,
    NoQuote = 39,
    Twice = 42,
    Comment = 45,
    Instruction = 47,
    Declaration = 61,
    Kept = 63,
    NoName = 68,
    NoEnd = 73,
    NoEquals = 75,
    Mismatch = 76,
    Deep = 1,
    Stopped = 512,
}

/// The text of a document, by what its first bytes or its first line say.
pub fn text_of(bytes: &[u8]) -> Result<String, Why> {
    let wide = |bytes: &[u8], one: fn([u8; 2]) -> u16| String::from_utf16(&bytes.chunks_exact(2).map(|two| one([two[0], two[1]])).collect::<Vec<_>>()).map_err(|_| Why::BadCharacter);
    let bytes = match bytes {
        [0xef, 0xbb, 0xbf, rest @ ..] => rest,
        [0xff, 0xfe, rest @ ..] => return wide(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => return wide(rest, u16::from_be_bytes),
        [b'<', 0, ..] => return wide(bytes, u16::from_le_bytes),
        [0, b'<', ..] => return wide(bytes, u16::from_be_bytes),
        _ => bytes,
    };
    let first: String = bytes.iter().take(200).take_while(|&&b| b != b'>').map(|&b| char::from(b.to_ascii_lowercase())).collect();
    let named = first.strip_prefix("<?xml").and_then(|rest| rest.split_once("encoding")).and_then(|(_, rest)| rest.split(['"', '\'']).nth(1));
    match named.unwrap_or("utf-8") {
        "utf-8" | "utf8" | "us-ascii" | "ascii" => core::str::from_utf8(bytes).map(Into::into).map_err(|_| Why::BadCharacter),
        "iso-8859-1" | "latin1" => Ok(bytes.iter().map(|&b| char::from(b)).collect()),
        _ => Err(Why::UnknownEncoding),
    }
}

/// Where reading is, and what there is around it.
pub struct Reader<'a> {
    all: &'a str,
    at: usize,
    open: Vec<&'a str>,
    entities: BTreeMap<&'a str, String>,
}
fn is_first(c: char) -> bool {
    c.is_alphabetic() || matches!(c, '_' | ':') || c >= '\u{c0}'
}
fn is_in_name(c: char) -> bool {
    is_first(c) || c.is_numeric() || matches!(c, '-' | '.' | '\u{b7}')
}
fn is_allowed(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..)
}
/// Ends of lines are one character, however they are written.
fn lines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

impl<'a> Reader<'a> {
    pub fn new(all: &'a str) -> Self {
        Self { all, at: 0, open: Vec::new(), entities: BTreeMap::new() }
    }
    /// The line and the column reading is at, from 1 on.
    pub fn place(&self) -> (usize, usize) {
        let before = &self.all[..self.at];
        let line = before.rfind('\n').map_or(0, |n| n + 1);
        (before.matches('\n').count() + 1, before[line..].chars().count() + 1)
    }
    pub fn at(&self) -> usize {
        self.at
    }
    fn rest(&self) -> &'a str {
        &self.all[self.at..]
    }
    fn eat(&mut self, what: &str) -> bool {
        let is = self.rest().starts_with(what);
        self.at += if is { what.len() } else { 0 };
        is
    }
    fn space(&mut self) -> bool {
        let rest = self.rest();
        let count = rest.len() - rest.trim_start_matches([' ', '\t', '\n', '\r']).len();
        self.at += count;
        count > 0
    }
    /// All up to something, which is passed too.
    fn until(&mut self, end: &str, why: Why) -> Result<&'a str, Why> {
        let text = self.rest().split_once(end).ok_or(why)?.0;
        self.at += text.len() + end.len();
        if text.chars().all(is_allowed) { Ok(text) } else { Err(Why::BadCharacter) }
    }
    fn name(&mut self) -> Result<&'a str, Why> {
        let rest = self.rest();
        if rest.is_empty() {
            return Err(Why::Early);
        }
        if !rest.starts_with(is_first) {
            return Err(Why::NoName);
        }
        let name = &rest[..rest.find(|c| !is_in_name(c)).unwrap_or(rest.len())];
        self.at += name.len();
        Ok(name)
    }
    /// Behind `&`: what it stands for.
    fn reference(&mut self, to: &mut String) -> Result<(), Why> {
        if self.eat("#") {
            let digits = self.until(";", Why::NoSemicolon)?;
            let number = digits.strip_prefix('x').map_or_else(|| digits.parse().ok(), |hex| u32::from_str_radix(hex, 16).ok());
            to.push(number.and_then(char::from_u32).filter(|&c| is_allowed(c)).ok_or(Why::BadReference)?);
            return Ok(());
        }
        let name = self.name()?;
        if !self.eat(";") {
            return Err(Why::NoSemicolon);
        }
        match name {
            "lt" => to.push('<'),
            "gt" => to.push('>'),
            "amp" => to.push('&'),
            "quot" => to.push('"'),
            "apos" => to.push('\''),
            _ => to.push_str(self.entities.get(name).ok_or(Why::Unknown)?),
        }
        Ok(())
    }
    fn quoted(&mut self) -> Result<&'a str, Why> {
        let quote = if self.eat("\"") {
            "\""
        } else if self.eat("'") {
            "'"
        } else {
            return Err(if self.rest().is_empty() { Why::Early } else { Why::NoQuote });
        };
        self.until(quote, Why::Early)
    }
    fn attributes(&mut self) -> Result<Vec<(String, String)>, Why> {
        let mut all = Vec::<(String, String)>::new();
        loop {
            let apart = self.space();
            if self.rest().is_empty() {
                return Err(Why::Early);
            }
            if self.rest().starts_with(['>', '/']) {
                return Ok(all);
            }
            if !apart {
                return Err(Why::NoEnd);
            }
            let name = self.name()?;
            self.space();
            if !self.eat("=") {
                return Err(Why::NoEquals);
            }
            self.space();
            let start = self.at + 1;
            let text = self.quoted()?;
            let end = self.at;
            let mut value = String::new();
            // What it refers to is read where it stands, so that a fault has its place.
            self.at = start;
            while self.at < start + text.len() {
                let c = self.rest().chars().next().ok_or(Why::Early)?;
                self.at += c.len_utf8();
                match c {
                    '<' => return Err(Why::LessInAttribute),
                    '&' => self.reference(&mut value)?,
                    '\r' if self.rest().starts_with('\n') => {}
                    '\t' | '\n' | '\r' => value.push(' '),
                    _ => value.push(c),
                }
                // A reference does not go on behind the quotes.
                if self.at > start + text.len() {
                    return Err(Why::NoSemicolon);
                }
            }
            self.at = end;
            if all.iter().any(|one| one.0 == name) {
                return Err(Why::Twice);
            }
            all.push((name.to_string(), value));
        }
    }
    /// `<!DOCTYPE …>`: only entities that are plain text are of use.
    fn kind(&mut self, tell: &mut impl FnMut(&Self, Event) -> bool) -> Result<(), Why> {
        let mut inside = false;
        loop {
            self.space();
            if self.eat("<!ENTITY") {
                self.space();
                let by_part = self.eat("%");
                self.space();
                let name = self.name()?;
                self.space();
                if self.rest().starts_with(['"', '\'']) {
                    let value = lines(self.quoted()?);
                    if !by_part {
                        self.tell(tell, Event::Entity { name, value: &value })?;
                        // The first is the one that holds.
                        if !value.contains(['&', '<', '%']) {
                            self.entities.entry(name).or_insert(value);
                        }
                    }
                }
                self.until(">", Why::Declaration)?;
            } else if self.eat("<!--") {
                self.until("-->", Why::Comment)?;
            } else if self.eat("<?") {
                self.until("?>", Why::Instruction)?;
            } else if self.eat("]") {
                inside = false;
            } else if self.eat("[") {
                inside = true;
            } else if self.eat(">") {
                if !inside {
                    return Ok(());
                }
            } else if self.rest().starts_with(['"', '\'']) {
                self.quoted()?;
            } else {
                let c = self.rest().chars().next().ok_or(Why::Declaration)?;
                self.at += c.len_utf8();
            }
        }
    }
    fn tell(&self, tell: &mut impl FnMut(&Self, Event) -> bool, event: Event) -> Result<(), Why> {
        if tell(self, event) { Ok(()) } else { Err(Why::Stopped) }
    }
    /// All of it: `tell` is asked after each whether to go on.
    pub fn read(&mut self, mut tell: impl FnMut(&Self, Event) -> bool) -> Result<(), Why> {
        if self.all.trim().is_empty() {
            return Err(Why::Empty);
        }
        if self.rest().starts_with("<?xml") && self.rest()[5..].starts_with([' ', '\t', '\n', '\r']) {
            self.until("?>", Why::Instruction)?;
        }
        let mut begun = false;
        loop {
            if self.open.is_empty() {
                self.space();
            }
            let rest = self.rest();
            if rest.is_empty() {
                return if begun && self.open.is_empty() { Ok(()) } else { Err(Why::Early) };
            }
            if self.eat("<!--") {
                let text = lines(self.until("-->", Why::Comment)?);
                self.tell(&mut tell, Event::Comment(&text))?;
            } else if self.eat("<?") {
                let name = self.name()?;
                self.space();
                let text = lines(self.until("?>", Why::Instruction)?);
                self.tell(&mut tell, Event::Instruction { name, text: &text })?;
            } else if !self.open.is_empty() && self.eat("<![CDATA[") {
                let text = lines(self.until("]]>", Why::Kept)?);
                self.tell(&mut tell, Event::Kept(&text))?;
            } else if !begun && self.eat("<!DOCTYPE") {
                self.kind(&mut tell)?;
            } else if self.eat("</") {
                let name = self.name()?;
                self.space();
                if self.open.last() != Some(&name) {
                    return Err(Why::Mismatch);
                }
                if !self.eat(">") {
                    return Err(Why::NoEnd);
                }
                self.open.pop();
                self.tell(&mut tell, Event::End { name })?;
            } else if rest.starts_with('<') && !(begun && self.open.is_empty()) {
                self.at += 1;
                begun = true;
                let name = self.name()?;
                let attributes = self.attributes()?;
                let ends = self.eat("/");
                if !self.eat(">") {
                    return Err(Why::NoEnd);
                }
                self.tell(&mut tell, Event::Start { name, attributes: &attributes })?;
                if ends {
                    self.tell(&mut tell, Event::End { name })?;
                } else if self.open.len() == DEEP {
                    return Err(Why::Deep);
                } else {
                    self.open.push(name);
                }
            } else if self.open.is_empty() {
                // Only one element is outside of all.
                return Err(if begun { Why::Early } else { Why::Empty });
            } else {
                self.text(&mut tell)?;
            }
        }
    }
    fn text(&mut self, tell: &mut impl FnMut(&Self, Event) -> bool) -> Result<(), Why> {
        let mut text = String::new();
        loop {
            let rest = self.rest();
            let plain = &rest[..rest.find(['<', '&']).unwrap_or(rest.len())];
            if !plain.chars().all(is_allowed) || plain.contains("]]>") {
                return Err(Why::BadCharacter);
            }
            text.push_str(&lines(plain));
            self.at += plain.len();
            if !self.eat("&") {
                break;
            }
            self.reference(&mut text)?;
        }
        self.tell(tell, Event::Text(&text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    fn read(text: &str) -> (String, Result<(), (Why, (usize, usize))>) {
        let mut said = String::new();
        let mut reader = Reader::new(text);
        let end = reader.read(|_, event| {
            said += &match event {
                Event::Start { name, attributes } => format!("<{name}{}>", attributes.iter().map(|(n, v)| format!(" {n}={v:?}")).collect::<String>()),
                Event::End { name } => format!("</{name}>"),
                Event::Text(text) => format!("{text:?}"),
                Event::Kept(text) => format!("[{text}]"),
                Event::Comment(text) => format!("({text})"),
                Event::Instruction { name, text } => format!("?{name}:{text}?"),
                Event::Entity { name, value } => format!("&{name}={value};"),
            };
            true
        });
        (said, end.map_err(|why| (why, reader.place())))
    }

    #[test]
    fn a_document() {
        let (said, end) = read(
            "<?xml version=\"1.0\"?>\n<!DOCTYPE den SYSTEM \"den.dtd\" [<!ELEMENT den ANY> <!ENTITY wolf 'Canis &#38;'> <!ENTITY home \"den\">]>\r\n<!-- a - b --><den  a='1' b = \"x&lt;&#65;\ny\">\
             a&amp;b&home;&#x1F43A;<![CDATA[<&>]]><in/>\r\n<?do it now?></den>\n",
        );
        assert_eq!(end, Ok(()));
        assert_eq!(said, "&wolf=Canis &#38;;&home=den;( a - b )<den a=\"1\" b=\"x<A y\">\"a&bden🐺\"[<&>]<in></in>\"\\n\"?do:it now?</den>");
    }
    #[test]
    fn what_is_wrong() {
        for (text, why, place) in [
            ("", Why::Empty, (1, 1)),
            ("wolf", Why::Empty, (1, 1)),
            ("<a>\n<b></a>", Why::Mismatch, (2, 7)),
            ("<a>", Why::Early, (1, 4)),
            ("<a></a><b/>", Why::Early, (1, 8)),
            ("<a b='1' b='2'/>", Why::Twice, (1, 15)),
            ("<a b=1/>", Why::NoQuote, (1, 6)),
            ("<a b/>", Why::NoEquals, (1, 5)),
            ("<a b='<'/>", Why::LessInAttribute, (1, 8)),
            ("<a>&wolf;</a>", Why::Unknown, (1, 10)),
            ("<a>&#0;</a>", Why::BadReference, (1, 8)),
            ("<a b='&lt'>;'/>", Why::NoSemicolon, (1, 10)),
            ("<a>\u{1}</a>", Why::BadCharacter, (1, 4)),
            ("<a><!-- </a>", Why::Comment, (1, 8)),
            ("<a 1='2'/>", Why::NoName, (1, 4)),
        ] {
            assert_eq!(read(text).1, Err((why, place)), "{text:?}");
        }
    }
    #[test]
    fn short_ones_stay_short() {
        let (said, end) = read("<!DOCTYPE a [<!ENTITY a 'aaaa'><!ENTITY b '&a;&a;&a;'>]><a>&b;</a>");
        assert_eq!((said.as_str(), end.map_err(|e| e.0)), ("&a=aaaa;&b=&a;&a;&a;;<a>", Err(Why::Unknown)));
        assert_eq!(read(&"<a>".repeat(DEEP + 1)).1.map_err(|e| e.0), Err(Why::Deep));
        // Nothing it may be cut to brings it down.
        let all = "<?xml version='1.0'?><!DOCTYPE a [<!ENTITY b \"ü\">]><a é='ß&b;'><![CDATA[x]]>ö<!--c--><?p q?></a>";
        (0..all.len()).filter_map(|n| all.get(..n)).for_each(|part| assert!(read(part).1.is_err(), "{part:?}"));
        assert!(read(all).1.is_ok());
    }
    #[test]
    fn how_it_is_written() {
        assert_eq!(text_of(b"<?xml version='1.0' encoding='ISO-8859-1'?><a>\xfc</a>").unwrap().chars().nth(46), Some('ü'));
        assert_eq!(text_of(b"\xff\xfe<\0a\0/\0>\0").unwrap(), "<a/>");
        assert_eq!(text_of(b"\0<\0a\0/\0>").unwrap(), "<a/>");
        assert_eq!(text_of(b"\xef\xbb\xbf<a/>").unwrap(), "<a/>");
        assert_eq!(text_of(b"<a>\xfc</a>"), Err(Why::BadCharacter));
        assert_eq!(text_of(b"<?xml encoding='koi8-r'?>"), Err(Why::UnknownEncoding));
    }
}
