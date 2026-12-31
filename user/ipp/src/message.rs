//! One question or answer of the protocol, without the document that may follow it.

use alloc::{borrow::ToOwned, string::String, vec::Vec};

/// The groups there are.
pub const OPERATION: u8 = 1;
pub const JOB: u8 = 2;
const END: u8 = 3;
pub const PRINTER: u8 = 4;

/// What a value is.
pub const INTEGER: u8 = 0x21;
pub const BOOLEAN: u8 = 0x22;
pub const ENUM: u8 = 0x23;
const RANGE: u8 = 0x33;
const COLLECTION: u8 = 0x34;
const COLLECTION_ENDS: u8 = 0x37;
pub const TEXT: u8 = 0x41;
pub const NAME: u8 = 0x42;
pub const KEYWORD: u8 = 0x44;
pub const URI: u8 = 0x45;
pub const CHARSET: u8 = 0x47;
pub const LANGUAGE: u8 = 0x48;
pub const FORMAT: u8 = 0x49;
const MEMBER: u8 = 0x4a;

/// The most of one that is looked at.
pub const MOST: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Value {
    pub tag: u8,
    pub bytes: Vec<u8>,
}

/// What it says about one thing. What is in a collection follows its beginning, with the tags
/// it has, up to its end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attribute {
    pub name: String,
    pub values: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub tag: u8,
    pub all: Vec<Attribute>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub version: (u8, u8),
    /// What is asked, or how it went.
    pub code: u16,
    pub id: u32,
    pub groups: Vec<Group>,
}

/// These bytes are none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Broken;

impl Value {
    pub fn text(tag: u8, text: &str) -> Self {
        Self { tag, bytes: text.as_bytes().to_owned() }
    }
    pub fn number(tag: u8, number: i32) -> Self {
        Self { tag, bytes: number.to_be_bytes().to_vec() }
    }
    pub fn yes(yes: bool) -> Self {
        Self { tag: BOOLEAN, bytes: alloc::vec![yes.into()] }
    }
    pub fn as_text(&self) -> Option<&str> {
        // Texts with a language have that first, each after its length.
        let bytes = match self.tag {
            0x35 | 0x36 => {
                let language = usize::from(u16::from_be_bytes([*self.bytes.first()?, *self.bytes.get(1)?]));
                self.bytes.get(4 + language..)?
            }
            0x40..=0x4f => &self.bytes[..],
            _ => return None,
        };
        core::str::from_utf8(bytes).ok()
    }
    pub fn as_number(&self) -> Option<i32> {
        matches!(self.tag, INTEGER | ENUM).then(|| self.bytes[..].try_into().ok().map(i32::from_be_bytes))?
    }
    pub fn as_yes(&self) -> Option<bool> {
        (self.tag == BOOLEAN).then(|| self.bytes.first().map(|&byte| byte != 0))?
    }
    /// From where to where.
    pub fn as_range(&self) -> Option<(i32, i32)> {
        let bytes: [u8; 8] = (self.tag == RANGE).then(|| self.bytes[..].try_into().ok())??;
        let [a, b, c, d, e, f, g, h] = bytes;
        Some((i32::from_be_bytes([a, b, c, d]), i32::from_be_bytes([e, f, g, h])))
    }
}

impl Attribute {
    pub fn new(name: &str, values: Vec<Value>) -> Self {
        Self { name: name.into(), values }
    }
    pub fn text(name: &str, tag: u8, text: &str) -> Self {
        Self::new(name, alloc::vec![Value::text(tag, text)])
    }
    pub fn number(name: &str, tag: u8, number: i32) -> Self {
        Self::new(name, alloc::vec![Value::number(tag, number)])
    }
    pub fn yes(name: &str, yes: bool) -> Self {
        Self::new(name, alloc::vec![Value::yes(yes)])
    }
    pub fn words(&self) -> impl Iterator<Item = &str> {
        self.values.iter().filter_map(Value::as_text)
    }
}

impl Group {
    pub fn new(tag: u8, all: Vec<Attribute>) -> Self {
        Self { tag, all }
    }
    pub fn get(&self, name: &str) -> Option<&Attribute> {
        self.all.iter().find(|one| one.name == name)
    }
    pub fn word(&self, name: &str) -> Option<&str> {
        self.get(name)?.words().next()
    }
    pub fn number(&self, name: &str) -> Option<i32> {
        self.get(name)?.values.first()?.as_number()
    }
    pub fn yes(&self, name: &str) -> Option<bool> {
        self.get(name)?.values.first()?.as_yes()
    }
    /// Say this, instead of what it said before.
    pub fn set(&mut self, one: Attribute) {
        match self.all.iter_mut().find(|old| old.name == one.name) {
            Some(old) => *old = one,
            None => self.all.push(one),
        }
    }
    pub fn forget(&mut self, name: &str) -> Option<Attribute> {
        let at = self.all.iter().position(|one| one.name == name)?;
        Some(self.all.remove(at))
    }
}

/// What is read of the bytes, one after the other. None: more has to come.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (part, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(part)
    }
    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|part| part[0])
    }
    fn short(&mut self) -> Option<u16> {
        self.take(2).map(|part| u16::from_be_bytes([part[0], part[1]]))
    }
    fn part(&mut self) -> Option<&'a [u8]> {
        let count = self.short()?;
        self.take(count.into())
    }
}

impl Message {
    /// A question, with what each has to begin with.
    pub fn ask(what: u16, id: u32) -> Self {
        Self::with_code(what, id)
    }
    pub fn answer(status: u16, id: u32) -> Self {
        Self::with_code(status, id)
    }
    fn with_code(code: u16, id: u32) -> Self {
        let first = [Attribute::text("attributes-charset", CHARSET, "utf-8"), Attribute::text("attributes-natural-language", LANGUAGE, "en")];
        Self { version: (2, 0), code, id, groups: alloc::vec![Group::new(OPERATION, first.to_vec())] }
    }
    pub fn group(&self, tag: u8) -> Option<&Group> {
        self.groups.iter().find(|group| group.tag == tag)
    }
    /// The first of this kind, made if there is none.
    pub fn group_mut(&mut self, tag: u8) -> &mut Group {
        let at = self.groups.iter().position(|group| group.tag == tag).unwrap_or_else(|| {
            self.groups.push(Group::new(tag, Vec::new()));
            self.groups.len() - 1
        });
        &mut self.groups[at]
    }

    /// One at the beginning of these bytes, and how many it is; None if it goes on after them.
    pub fn read(bytes: &[u8]) -> Result<Option<(Self, usize)>, Broken> {
        let mut rest = Bytes(bytes);
        match Self::parts(&mut rest)? {
            Some(message) => Ok(Some((message, bytes.len() - rest.0.len()))),
            None if bytes.len() > MOST => Err(Broken),
            None => Ok(None),
        }
    }
    fn parts(rest: &mut Bytes<'_>) -> Result<Option<Self>, Broken> {
        let Some(head) = rest.take(8) else { return Ok(None) };
        if !matches!(head[0], 1 | 2) {
            return Err(Broken);
        }
        let mut message = Self { version: (head[0], head[1]), code: u16::from_be_bytes([head[2], head[3]]), id: u32::from_be_bytes([head[4], head[5], head[6], head[7]]), groups: Vec::new() };
        loop {
            let Some(tag) = rest.byte() else { return Ok(None) };
            match tag {
                END => return Ok(Some(message)),
                0..0x10 => message.groups.push(Group::new(tag, Vec::new())),
                _ => {
                    let (Some(name), Some(bytes)) = (rest.part(), rest.part()) else { return Ok(None) };
                    let all = &mut message.groups.last_mut().ok_or(Broken)?.all;
                    let value = Value { tag, bytes: bytes.to_vec() };
                    if name.is_empty() {
                        all.last_mut().ok_or(Broken)?.values.push(value);
                    } else {
                        let name = core::str::from_utf8(name).map_err(|_| Broken)?;
                        all.push(Attribute::new(name, alloc::vec![value]));
                    }
                }
            }
        }
    }

    pub fn write(&self) -> Vec<u8> {
        let mut out = alloc::vec![self.version.0, self.version.1];
        out.extend_from_slice(&self.code.to_be_bytes());
        out.extend_from_slice(&self.id.to_be_bytes());
        let part = |out: &mut Vec<u8>, bytes: &[u8]| {
            // Nothing longer can be said.
            let bytes = &bytes[..bytes.len().min(0x7fff)];
            out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
            out.extend_from_slice(bytes);
        };
        for group in &self.groups {
            out.push(group.tag);
            for one in &group.all {
                for (n, value) in one.values.iter().enumerate() {
                    out.push(value.tag);
                    part(&mut out, if n == 0 { one.name.as_bytes() } else { b"" });
                    part(&mut out, &value.bytes);
                }
            }
        }
        out.push(END);
        out
    }
}

/// The members of the collections an attribute has, each with the first value: a collection
/// within one is left out.
pub fn collections(one: &Attribute) -> Vec<Vec<(&str, &Value)>> {
    let (mut all, mut deep, mut name) = (Vec::new(), 0usize, None);
    for value in &one.values {
        match value.tag {
            COLLECTION => {
                deep += 1;
                if deep == 1 {
                    all.push(Vec::new());
                }
                name = None;
            }
            COLLECTION_ENDS => deep = deep.saturating_sub(1),
            MEMBER if deep == 1 => name = core::str::from_utf8(&value.bytes).ok(),
            _ if deep == 1 => {
                if let (Some(name), Some(last)) = (name.take(), all.last_mut()) {
                    last.push((name, value));
                }
            }
            _ => {}
        }
    }
    all
}
