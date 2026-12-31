//! Printers: where they are, and one question to one of them.

use alloc::{borrow::ToOwned, format, string::String, vec::Vec};

use crate::{
    http::{self, Body, Head},
    message::{self, Attribute, Group, Message},
};

/// The port of the protocol.
const PORT: u16 = 631;
/// How long a printer may be silent, in milliseconds.
const PATIENCE: u64 = 30_000;
/// The most of a document that waits for a printer.
const WAITS: usize = 64 * 1024;

pub const PRINT_JOB: u16 = 2;
pub const PRINTER_ATTRIBUTES: u16 = 0xb;

/// Where a printer is: `ipp://host:port/path`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub host: String,
    pub port: u16,
    pub path: String,
}

impl Place {
    pub fn read(address: &str) -> Option<Self> {
        let rest = address.strip_prefix("ipp://")?;
        let (host, path) = rest.find('/').map_or((rest, "/"), |at| rest.split_at(at));
        // An address of the newer kind stands in brackets.
        let (host, port) = match host.strip_prefix('[') {
            Some(rest) => {
                let (host, port) = rest.split_once(']')?;
                (host, port.strip_prefix(':').or(port.is_empty().then_some("631"))?)
            }
            None => host.split_once(':').unwrap_or((host, "631")),
        };
        let fits = |text: &str| text.bytes().all(|byte| byte.is_ascii_graphic());
        if host.is_empty() || host.contains('@') || !fits(host) || !fits(path) || path.len() > 255 {
            return None;
        }
        Some(Self { host: host.into(), port: port.parse().ok().filter(|&port| port != 0)?, path: path.into() })
    }
    fn at(&self) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        if self.port == PORT { host } else { format!("{host}:{}", self.port) }
    }
    pub fn address(&self) -> String {
        format!("ipp://{}{}", self.at(), self.path)
    }
}

/// A printer the person has chosen, by the name they gave it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Known {
    pub name: String,
    pub place: Place,
}

/// Whether it can be a printer's name: that is part of an address.
pub fn is_name(name: &str) -> bool {
    (1..=63).contains(&name.len()) && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}
/// Those of a list, one a line, `NAME ADDRESS`; the first is the one that is meant if none
/// is named. Lines that say something else are passed over.
pub fn known(list: &str) -> Vec<Known> {
    let mut all: Vec<Known> = Vec::new();
    for line in list.lines() {
        if let Some((name, address)) = line.trim().split_once(' ')
            && is_name(name)
            && let Some(place) = Place::read(address.trim())
            && all.len() < 32
            && all.iter().all(|one| one.name != name)
        {
            all.push(Known { name: name.to_owned(), place });
        }
    }
    all
}
pub fn list(all: &[Known]) -> String {
    all.iter().map(|one| format!("{} {}\n", one.name, one.place.address())).collect()
}

/// How far something came.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Bytes(usize),
    /// Not now.
    Later,
    /// There is no more; for what is sent: nobody hears it.
    Over,
}

/// The connections to printers.
pub trait World {
    type Link;
    /// Begin one. It may be open only later.
    fn call(&mut self, host: &str, port: u16) -> Option<Self::Link>;
    fn read(&mut self, link: &mut Self::Link, to: &mut [u8]) -> Step;
    fn write(&mut self, link: &mut Self::Link, from: &[u8]) -> Step;
    /// Milliseconds that pass.
    fn now(&mut self) -> u64;
}

/// One question to a printer, with a document or without, and what it answers.
pub struct Errand<L> {
    link: Option<L>,
    out: Vec<u8>,
    sent: usize,
    heard: Vec<u8>,
    head: Option<(Head, Body)>,
    said: Vec<u8>,
    /// It was last heard of.
    since: u64,
    /// The document was told to its end.
    is_told: bool,
    answer: Option<Option<Message>>,
}

impl<L> Errand<L> {
    /// Ask this; if a document follows, `tell` tells it, and `told` that it is over.
    pub fn new<W: World<Link = L>>(world: &mut W, place: &Place, ask: &Message, document: bool) -> Self {
        let bytes = ask.write();
        let how = if document { "Transfer-Encoding: chunked".to_owned() } else { format!("Content-Length: {}", bytes.len()) };
        let mut out = format!("POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/ipp\r\nUser-Agent: WolfOS\r\nConnection: close\r\n{how}\r\n\r\n", place.path, place.at()).into_bytes();
        if document {
            http::chunk(&mut out, &bytes);
        } else {
            out.extend_from_slice(&bytes);
        }
        let link = world.call(&place.host, place.port);
        let answer = if link.is_none() { Some(None) } else { None };
        Self { link, out, sent: 0, heard: Vec::new(), head: None, said: Vec::new(), since: world.now(), is_told: !document, answer }
    }
    /// Whether more of the document can be told now.
    pub fn has_room(&self) -> bool {
        !self.is_told && self.answer.is_none() && self.out.len() - self.sent < WAITS
    }
    pub fn tell(&mut self, bytes: &[u8]) {
        if !self.is_told {
            http::chunk(&mut self.out, bytes);
        }
    }
    pub fn told(&mut self) {
        if !core::mem::replace(&mut self.is_told, true) {
            self.out.extend_from_slice(http::LAST);
        }
    }
    /// What it said, once it did; None in it if it said nothing that can be understood, or
    /// was not reached.
    pub fn answer(&self) -> Option<Option<&Message>> {
        self.answer.as_ref().map(Option::as_ref)
    }
    /// Send and hear what can be. True if there was something.
    pub fn go<W: World<Link = L>>(&mut self, world: &mut W) -> bool {
        let Some(link) = self.link.as_mut().filter(|_| self.answer.is_none()) else { return false };
        let (mut any, now) = (false, world.now());
        let mut deaf = false;
        while self.sent < self.out.len() {
            match world.write(link, &self.out[self.sent..]) {
                Step::Bytes(count) if count != 0 => {
                    self.sent += count;
                    any = true;
                }
                Step::Over => {
                    // It may have said why.
                    deaf = true;
                    break;
                }
                _ => break,
            }
        }
        if self.sent == self.out.len() {
            self.out.clear();
            self.sent = 0;
        }
        let mut part = [0; 2048];
        let ended = loop {
            match world.read(link, &mut part) {
                Step::Bytes(count) if count != 0 => {
                    self.heard.extend_from_slice(&part[..count]);
                    any = true;
                    if self.heard.len() > message::MOST {
                        break true;
                    }
                }
                Step::Over => break true,
                _ => break deaf,
            }
        };
        if any {
            self.since = now;
        }
        match self.hear() {
            Ok(true) => self.end(Message::read(&self.said).ok().flatten().map(|one| one.0)),
            Ok(false) if ended && matches!(self.head, Some((_, Body::Whole))) => self.end(Message::read(&self.said).ok().flatten().map(|one| one.0)),
            Ok(false) if !ended && (now.saturating_sub(self.since) < PATIENCE || !self.is_told && self.out.is_empty()) => {}
            _ => self.end(None),
        }
        any || self.answer.is_some()
    }
    fn end(&mut self, answer: Option<Message>) {
        self.answer = Some(answer);
        self.link = None;
        (self.out, self.sent, self.is_told) = (Vec::new(), 0, true);
    }
    fn hear(&mut self) -> Result<bool, message::Broken> {
        while self.head.is_none() {
            let Some(head) = Head::take(&mut self.heard)? else { return Ok(false) };
            match head.status() {
                // It wants to hear the rest, which it does.
                Some(100..=199) => {}
                Some(200) => {
                    let body = head.body(true)?;
                    self.head = Some((head, body));
                }
                _ => return Err(message::Broken),
            }
        }
        let Some((_, body)) = &mut self.head else { return Ok(false) };
        let whole = body.take(&mut self.heard, &mut self.said)?;
        if self.said.len() > message::MOST { Err(message::Broken) } else { Ok(whole) }
    }
}

/// Ask what a printer is and can.
pub fn what_it_is(place: &Place, id: u32) -> Message {
    let mut ask = Message::ask(PRINTER_ATTRIBUTES, id);
    let first = ask.group_mut(message::OPERATION);
    first.set(Attribute::text("printer-uri", message::URI, &place.address()));
    // The sheets it knows are only told by some when they are asked for them.
    first.set(Attribute::new("requested-attributes", ["all", "media-col-database"].map(|one| message::Value::text(message::KEYWORD, one)).to_vec()));
    ask
}
/// What it is, of what it said.
pub fn about(answer: &Message) -> Option<&Group> {
    (answer.code < 0x100).then(|| answer.group(message::PRINTER))?
}
/// Whether it can print such documents.
pub fn takes(printer: &Group, format: &str) -> bool {
    printer.get("document-format-supported").is_some_and(|all| all.words().any(|one| one.eq_ignore_ascii_case(format)))
}
/// What a document is, by how it begins.
pub fn format_of(begins: &[u8]) -> Option<&'static str> {
    let all: [(&[u8], &str); 7] = [
        (b"%PDF-", "application/pdf"),
        (b"%!", "application/postscript"),
        (b"\xff\xd8\xff", "image/jpeg"),
        (b"\x89PNG\r\n\x1a\n", "image/png"),
        (b"RaS2", "image/pwg-raster"),
        (b"UNIRAST\0", "image/urf"),
        (b"\x1b%-12345X", "application/vnd.hp-pcl"),
    ];
    all.iter().find(|one| begins.starts_with(one.0)).map(|one| one.1)
}
