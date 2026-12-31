//! Property lists, in which macOS keeps what an application is called and what of it
//! starts it (`Info.plist`): as XML, and in Apple's binary form (ADR-0569).

use alloc::{collections::BTreeMap, format, string::String, vec::Vec};

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Text(String),
    Whole(i64),
    Real(f64),
    Is(bool),
    /// Seconds since the first of 2001.
    Date(f64),
    Data(Vec<u8>),
    List(Vec<Value>),
    Table(Vec<(String, Value)>),
    /// The number of an object in an archive (ADR-0581).
    Nth(u64),
}

/// How deep one may be in another, and how many there may be: a list is somebody
/// else's file, and one of a few bytes can say that it is endless.
const DEEPEST: usize = 64;
const MOST: usize = 1 << 16;

impl Value {
    /// The value for a name in a table.
    pub fn get(&self, name: &str) -> Option<&Value> {
        let Self::Table(all) = self else { return None };
        all.iter().find(|(key, _)| key == name).map(|(_, value)| value)
    }
    pub fn text(&self) -> Option<&str> {
        if let Self::Text(text) = self { Some(text) } else { None }
    }
    /// The number of an object, as either form of a list has it.
    pub fn nth(&self) -> Option<u64> {
        match self {
            Self::Nth(n) => Some(*n),
            Self::Table(all) if all.len() == 1 => match self.get("CF$UID")? {
                Self::Whole(n) => u64::try_from(*n).ok(),
                _ => None,
            },
            _ => None,
        }
    }
}

pub fn read(bytes: &[u8]) -> Option<Value> {
    if bytes.starts_with(b"bplist0") {
        return Binary::new(bytes)?.top();
    }
    let text = core::str::from_utf8(bytes).ok()?;
    let mut xml = Xml { rest: text.trim_start_matches('\u{feff}'), left: MOST };
    let (name, empty) = xml.begins()?;
    if name != "plist" || empty {
        return None;
    }
    let (name, empty) = xml.begins()?;
    let value = xml.value(name, empty, 0)?;
    (xml.next()? == Mark::End("plist")).then_some(value)
}

/// The program in `Contents/MacOS` that starts the application, by its `Info.plist`.
pub fn starts(info: &[u8]) -> Option<String> {
    let info = read(info)?;
    let name = info.get("CFBundleExecutable")?.text()?;
    // A name, not a way out of the folder.
    (!name.is_empty() && !name.contains('/') && name != "." && name != "..").then(|| name.into())
}

/// The list as XML, as Apple's own programs write it.
pub fn write(value: &Value) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n");
    put(value, 0, &mut out);
    out + "</plist>\n"
}
fn put(value: &Value, depth: usize, out: &mut String) {
    let line = |out: &mut String, depth: usize, text: &str| {
        out.extend(core::iter::repeat_n('\t', depth));
        *out += text;
        out.push('\n');
    };
    let safe = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    match value {
        Value::Text(text) => line(out, depth, &format!("<string>{}</string>", safe(text))),
        Value::Whole(number) => line(out, depth, &format!("<integer>{number}</integer>")),
        Value::Real(number) => line(out, depth, &format!("<real>{number}</real>")),
        Value::Is(is) => line(out, depth, if *is { "<true/>" } else { "<false/>" }),
        Value::Date(seconds) => line(out, depth, &format!("<date>{}</date>", shown(*seconds))),
        Value::Data(bytes) => {
            const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            line(out, depth, "<data>");
            for part in bytes.chunks(45) {
                let mut text = String::new();
                for three in part.chunks(3) {
                    let bits = (0..3).fold(0u32, |all, n| all << 8 | u32::from(three.get(n).copied().unwrap_or(0)));
                    text.extend((0..4).map(|n| if n > three.len() { '=' } else { LETTERS[(bits >> (18 - 6 * n) & 63) as usize].into() }));
                }
                line(out, depth, &text);
            }
            line(out, depth, "</data>");
        }
        Value::Nth(n) => put(&Value::Table([("CF$UID".into(), Value::Whole(*n as i64))].into()), depth, out),
        Value::List(all) if all.is_empty() => line(out, depth, "<array/>"),
        Value::List(all) => {
            line(out, depth, "<array>");
            all.iter().for_each(|value| put(value, depth + 1, out));
            line(out, depth, "</array>");
        }
        Value::Table(all) if all.is_empty() => line(out, depth, "<dict/>"),
        Value::Table(all) => {
            line(out, depth, "<dict>");
            for (key, value) in all {
                line(out, depth + 1, &format!("<key>{}</key>", safe(key)));
                put(value, depth + 1, out);
            }
            line(out, depth, "</dict>");
        }
    }
}

/// The list in Apple's binary form. Texts that are the same are there once.
pub fn write_binary(value: &Value) -> Vec<u8> {
    let mut whole = Pieces::default();
    whole.count(value);
    let size = bytes_for(whole.left);
    let top = whole.put(value, size);
    let mut out = Vec::from(b"bplist00");
    let begins: Vec<usize> = whole.pieces.iter().scan(8, |at, piece| Some(core::mem::replace(at, *at + piece.len()))).collect();
    out.extend(whole.pieces.concat());
    let (table, wide) = (out.len(), bytes_for(out.len()));
    begins.iter().for_each(|&at| out.extend(&(at as u64).to_be_bytes()[8 - wide..]));
    out.extend([0, 0, 0, 0, 0, 0, wide as u8, size as u8]);
    [begins.len(), top, table].iter().for_each(|&n| out.extend((n as u64).to_be_bytes()));
    out
}
fn bytes_for(most: usize) -> usize {
    match most {
        0..=0xff => 1,
        0x100..=0xffff => 2,
        0x1_0000..=0xffff_ffff => 4,
        _ => 8,
    }
}
#[derive(Default)]
struct Pieces {
    pieces: Vec<Vec<u8>>,
    texts: BTreeMap<String, usize>,
    /// Not more than so many there will be.
    left: usize,
}
impl Pieces {
    fn count(&mut self, value: &Value) {
        self.left += 1;
        match value {
            Value::List(all) => all.iter().for_each(|one| self.count(one)),
            Value::Table(all) => all.iter().for_each(|(_, one)| {
                self.left += 1;
                self.count(one);
            }),
            _ => {}
        }
    }
    fn add(&mut self, piece: Vec<u8>) -> usize {
        self.pieces.push(piece);
        self.pieces.len() - 1
    }
    fn text(&mut self, text: &str) -> usize {
        if let Some(&n) = self.texts.get(text) {
            return n;
        }
        let mut piece;
        if text.is_ascii() {
            piece = begin(5, text.len());
            piece.extend(text.bytes());
        } else {
            piece = begin(6, text.encode_utf16().count());
            piece.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
        }
        let n = self.add(piece);
        self.texts.insert(text.into(), n);
        n
    }
    fn put(&mut self, value: &Value, size: usize) -> usize {
        let number = |kind: u8, n: u64| {
            let wide = bytes_for(n as usize);
            [&[kind | wide.ilog2() as u8][..], &n.to_be_bytes()[8 - wide..]].concat()
        };
        let real = |kind: u8, n: f64| [&[kind][..], &n.to_be_bytes()].concat();
        let piece = match value {
            Value::Text(text) => return self.text(text),
            Value::Whole(n) => number(0x10, *n as u64),
            Value::Nth(n) => {
                let wide = bytes_for(*n as usize);
                [&[0x80 | (wide - 1) as u8][..], &n.to_be_bytes()[8 - wide..]].concat()
            }
            Value::Real(n) => real(0x23, *n),
            Value::Date(n) => real(0x33, *n),
            Value::Is(is) => [if *is { 9 } else { 8 }].into(),
            Value::Data(bytes) => [begin(4, bytes.len()), bytes.clone()].concat(),
            Value::List(_) | Value::Table(_) => {
                let (mut piece, all) = match value {
                    Value::List(all) => (begin(10, all.len()), all.iter().map(|one| self.put(one, size)).collect()),
                    Value::Table(all) => {
                        let mut parts: Vec<usize> = all.iter().map(|(key, _)| self.text(key)).collect();
                        parts.extend(all.iter().map(|(_, one)| self.put(one, size)));
                        (begin(13, all.len()), parts)
                    }
                    _ => Default::default(),
                };
                all.iter().for_each(|&n: &usize| piece.extend(&(n as u64).to_be_bytes()[8 - size..]));
                piece
            }
        };
        self.add(piece)
    }
}
/// What stands before `count` bytes, letters or objects.
fn begin(kind: u8, count: usize) -> Vec<u8> {
    if count < 15 {
        return [kind << 4 | count as u8].into();
    }
    let wide = bytes_for(count);
    [&[kind << 4 | 15, 0x10 | wide.ilog2() as u8][..], &(count as u64).to_be_bytes()[8 - wide..]].concat()
}

/// The words of a program in some language (`.strings`): `"key" = "value";`, in UTF-8
/// or UTF-16, or a property list.
pub fn strings(bytes: &[u8]) -> Option<Vec<(String, String)>> {
    let wide = |bytes: &[u8], read: fn([u8; 2]) -> u16| char::decode_utf16(bytes.as_chunks().0.iter().map(|&two| read(two))).collect::<Result<String, _>>().ok();
    let text = match bytes {
        [0xff, 0xfe, rest @ ..] => wide(rest, u16::from_le_bytes)?,
        [0xfe, 0xff, rest @ ..] => wide(rest, u16::from_be_bytes)?,
        _ if bytes.starts_with(b"bplist0") || bytes.trim_ascii_start().starts_with(b"<") => {
            let Value::Table(all) = read(bytes)? else { return None };
            return Some(all.into_iter().filter_map(|(key, value)| Some((key, value.text()?.into()))).collect());
        }
        _ => core::str::from_utf8(bytes).ok()?.trim_start_matches('\u{feff}').into(),
    };
    let mut rest = text.as_str();
    let mut all = Vec::new();
    loop {
        rest = without_remarks(rest)?;
        if rest.is_empty() {
            return Some(all);
        }
        let key = word(&mut rest)?;
        rest = without_remarks(rest)?.strip_prefix('=')?;
        rest = without_remarks(rest)?;
        let value = word(&mut rest)?;
        rest = without_remarks(rest)?.strip_prefix(';')?;
        all.push((key, value));
    }
}
fn without_remarks(mut text: &str) -> Option<&str> {
    loop {
        text = text.trim_start();
        text = if let Some(rest) = text.strip_prefix("/*") {
            rest.split_once("*/")?.1
        } else if let Some(rest) = text.strip_prefix("//") {
            rest.split_once('\n').map_or("", |two| two.1)
        } else {
            return Some(text);
        }
    }
}
/// One in quotes, or a plain one without.
fn word(rest: &mut &str) -> Option<String> {
    let Some(inside) = rest.strip_prefix('"') else {
        let end = rest.find(|c: char| !(c.is_alphanumeric() || "_$/:.-".contains(c))).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        *rest = after;
        return (end != 0).then(|| word.into());
    };
    let mut out = String::new();
    let mut letters = inside.char_indices();
    while let Some((at, letter)) = letters.next() {
        match letter {
            '"' => {
                *rest = &inside[at + 1..];
                return Some(out);
            }
            '\\' => out.push(match letters.next()?.1 {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                'U' | 'u' => {
                    let code = (0..4).try_fold(0, |all, _| Some(all << 4 | letters.next()?.1.to_digit(16)?))?;
                    char::from_u32(code).unwrap_or('\u{fffd}')
                }
                other => other,
            }),
            _ => out.push(letter),
        }
    }
    None
}

struct Xml<'a> {
    rest: &'a str,
    left: usize,
}

#[derive(PartialEq)]
enum Mark<'a> {
    Begin(&'a str, bool),
    End(&'a str),
}

impl<'a> Xml<'a> {
    fn after(&mut self, end: &str) -> Option<&'a str> {
        let (before, rest) = self.rest.split_once(end)?;
        self.rest = rest;
        Some(before)
    }
    /// The next mark; nothing but white space and remarks may be before it.
    fn next(&mut self) -> Option<Mark<'a>> {
        loop {
            self.rest = self.rest.trim_start();
            if let Some(rest) = self.rest.strip_prefix("<!--") {
                self.rest = rest;
                self.after("-->")?;
            } else if self.rest.starts_with("<?") {
                self.after("?>")?;
            } else if self.rest.starts_with("<!") {
                self.after(">")?;
            } else {
                break;
            }
        }
        self.rest = self.rest.strip_prefix('<')?;
        let mark = self.after(">")?;
        if let Some(name) = mark.strip_prefix('/') {
            return Some(Mark::End(name.trim_end()));
        }
        let (mark, empty) = mark.strip_suffix('/').map_or((mark, false), |mark| (mark, true));
        Some(Mark::Begin(mark.split_whitespace().next()?, empty))
    }
    fn begins(&mut self) -> Option<(&'a str, bool)> {
        if let Mark::Begin(name, empty) = self.next()? { Some((name, empty)) } else { None }
    }
    /// The letters up to the end of `name`.
    fn letters(&mut self, name: &str, empty: bool) -> Option<String> {
        let mut out = String::new();
        if empty {
            return Some(out);
        }
        loop {
            out += &plain(self.after("<")?)?;
            if let Some(rest) = self.rest.strip_prefix("![CDATA[") {
                self.rest = rest;
                out += self.after("]]>")?;
            } else if let Some(rest) = self.rest.strip_prefix("!--") {
                self.rest = rest;
                self.after("-->")?;
            } else {
                return (self.after(">")?.strip_prefix('/')?.trim_end() == name).then_some(out);
            }
        }
    }
    fn value(&mut self, name: &str, empty: bool, depth: usize) -> Option<Value> {
        self.left = self.left.checked_sub(1)?;
        if depth == DEEPEST {
            return None;
        }
        Some(match name {
            "string" => Value::Text(self.letters(name, empty)?),
            "integer" => Value::Whole(whole(self.letters(name, empty)?.trim())?),
            "real" => Value::Real(self.letters(name, empty)?.trim().parse().ok()?),
            "true" | "false" => {
                if !empty && !self.letters(name, false)?.is_empty() {
                    return None;
                }
                Value::Is(name == "true")
            }
            "date" => Value::Date(date(self.letters(name, empty)?.trim())?),
            "data" => Value::Data(data(&self.letters(name, empty)?)?),
            "array" => {
                let mut all = Vec::new();
                while !empty {
                    match self.next()? {
                        Mark::End("array") => break,
                        Mark::Begin(name, empty) => all.push(self.value(name, empty, depth + 1)?),
                        Mark::End(_) => return None,
                    }
                }
                Value::List(all)
            }
            "dict" => {
                let mut all = Vec::new();
                while !empty {
                    match self.next()? {
                        Mark::End("dict") => break,
                        Mark::Begin("key", empty) => {
                            let key = self.letters("key", empty)?;
                            let (name, empty) = self.begins()?;
                            all.push((key, self.value(name, empty, depth + 1)?));
                        }
                        _ => return None,
                    }
                }
                Value::Table(all)
            }
            _ => return None,
        })
    }
}

/// Letters with what stands for others put in its place.
fn plain(text: &str) -> Option<String> {
    let mut parts = text.split('&');
    let mut out = String::from(parts.next()?);
    for part in parts {
        let (name, rest) = part.split_once(';')?;
        out.push(match name {
            "lt" => '<',
            "gt" => '>',
            "amp" => '&',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let number = name.strip_prefix('#')?;
                char::from_u32(match number.strip_prefix('x') {
                    Some(number) => u32::from_str_radix(number, 16),
                    None => number.parse(),
                }.ok()?)?
            }
        });
        out += rest;
    }
    Some(out)
}

fn whole(text: &str) -> Option<i64> {
    let (minus, digits) = text.strip_prefix('-').map_or((false, text), |digits| (true, digits));
    let number = match digits.strip_prefix("0x").or(digits.strip_prefix("0X")) {
        Some(digits) => u64::from_str_radix(digits, 16),
        None => digits.parse::<u64>(),
    }.ok()? as i64;
    Some(if minus { number.wrapping_neg() } else { number })
}

/// `2024-02-29T12:30:00Z`
fn date(text: &str) -> Option<f64> {
    let (day, time) = text.strip_suffix('Z')?.split_once('T')?;
    let three = |text: &str, by: char| -> Option<[i64; 3]> {
        let mut parts = text.split(by).map(|part| part.parse().ok().filter(|n| (0..10_000).contains(n)));
        let all = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then_some(all)
    };
    let ([year, month, day], [hour, minute, second]) = (three(day, '-')?, three(time, ':')?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let tm = crate::date::Tm { sec: second as i32, min: minute as i32, hour: hour as i32, mday: day as i32, mon: month as i32 - 1, year: year as i32 - 1900, ..Default::default() };
    Some((crate::date::join(&tm) - 978_307_200) as f64)
}

/// Seconds since the first of 2001 as `date` reads them.
fn shown(seconds: f64) -> String {
    let tm = crate::date::split(seconds as i64 + 978_307_200).unwrap_or_default();
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", tm.year + 1900, tm.mon + 1, tm.mday, tm.hour, tm.min, tm.sec)
}

/// Base64, however it is broken into lines.
fn data(text: &str) -> Option<Vec<u8>> {
    let (mut out, mut bits, mut count) = (Vec::new(), 0u32, 0);
    let mut letters = text.bytes().filter(|b| !b.is_ascii_whitespace());
    for letter in letters.by_ref().take_while(|&b| b != b'=') {
        let six = match letter {
            b'A'..=b'Z' => letter - b'A',
            b'a'..=b'z' => letter - b'a' + 26,
            b'0'..=b'9' => letter - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        (bits, count) = (bits << 6 | u32::from(six), count + 6);
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    letters.all(|b| b == b'=').then_some(out)
}

/// `bplist00`: objects one after another, a table of where each begins, and at the end
/// how to read that table.
struct Binary<'a> {
    bytes: &'a [u8],
    /// Of a place in the table, and of an object's number.
    sizes: [usize; 2],
    count: usize,
    top: usize,
    table: usize,
    left: usize,
}

impl<'a> Binary<'a> {
    fn new(bytes: &'a [u8]) -> Option<Self> {
        let end = bytes.get(bytes.len().checked_sub(32).filter(|&at| at >= 8)?..)?;
        let number = |at: usize| end[at..at + 8].iter().try_fold(0usize, |all, &b| all.checked_mul(256)?.checked_add(b.into()));
        let new = Self { bytes, sizes: [end[6].into(), end[7].into()], count: number(8)?, top: number(16)?, table: number(24)?, left: MOST };
        new.sizes.iter().all(|size| (1..=8).contains(size)).then_some(new)
    }
    fn number(&self, at: usize, size: usize) -> Option<usize> {
        self.bytes.get(at..at.checked_add(size)?)?.iter().try_fold(0usize, |all, &b| all.checked_mul(256)?.checked_add(b.into()))
    }
    fn top(mut self) -> Option<Value> {
        self.object(self.top, 0)
    }
    /// How much there is of an object at `at`, and where it begins.
    fn length(&self, at: usize) -> Option<(usize, usize)> {
        let low = usize::from(self.bytes.get(at)? & 15);
        if low != 15 {
            return Some((low, at + 1));
        }
        let kind = *self.bytes.get(at + 1)?;
        let size = 1usize << (kind & 15).min(3);
        (kind >> 4 == 1).then_some((self.number(at + 2, size)?, at + 2 + size))
    }
    fn object(&mut self, n: usize, depth: usize) -> Option<Value> {
        self.left = self.left.checked_sub(1)?;
        if n >= self.count || depth == DEEPEST {
            return None;
        }
        let at = self.number(self.table.checked_add(n.checked_mul(self.sizes[0])?)?, self.sizes[0])?;
        let mark = *self.bytes.get(at)?;
        let bytes = |size: usize| self.bytes.get(at + 1..(at + 1).checked_add(size)?);
        Some(match mark >> 4 {
            0 if mark == 8 || mark == 9 => Value::Is(mark == 9),
            1 if mark & 15 <= 4 => {
                // Of sixteen bytes the last eight: the first say its sign once more.
                let all = bytes(1 << (mark & 15))?;
                let number = all[all.len().saturating_sub(8)..].iter().fold(0u64, |all, &b| all << 8 | u64::from(b));
                Value::Whole(number as i64)
            }
            2 | 3 => {
                let real = match mark & 15 {
                    2 => f32::from_be_bytes(bytes(4)?.try_into().ok()?).into(),
                    3 => f64::from_be_bytes(bytes(8)?.try_into().ok()?),
                    _ => return None,
                };
                if mark >> 4 == 2 { Value::Real(real) } else { Value::Date(real) }
            }
            8 => Value::Nth(bytes(usize::from(mark & 15) + 1).filter(|all| all.len() <= 8)?.iter().fold(0, |all, &b| all << 8 | u64::from(b))),
            4..=6 => {
                let (count, from) = self.length(at)?;
                let size = if mark >> 4 == 6 { count.checked_mul(2)? } else { count };
                let all = self.bytes.get(from..from.checked_add(size)?)?;
                match mark >> 4 {
                    4 => Value::Data(all.into()),
                    5 => Value::Text(all.iter().map(|&b| if b < 128 { b.into() } else { '\u{fffd}' }).collect()),
                    _ => Value::Text(char::decode_utf16(all.as_chunks().0.iter().map(|&two| u16::from_be_bytes(two))).map(|c| c.unwrap_or('\u{fffd}')).collect()),
                }
            }
            10 | 13 => {
                let (count, from) = self.length(at)?;
                let size = self.sizes[1];
                let object = |all: &mut Self, n: usize| {
                    let n = all.number(from.checked_add(n.checked_mul(size)?)?, size)?;
                    all.object(n, depth + 1)
                };
                if mark >> 4 == 10 {
                    return (0..count).map(|n| object(self, n)).collect::<Option<_>>().map(Value::List);
                }
                let mut all = Vec::new();
                for n in 0..count {
                    let Value::Text(key) = object(self, n)? else { return None };
                    all.push((key, object(self, count.checked_add(n)?)?));
                }
                Value::Table(all)
            }
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{format, vec};

    #[test]
    fn a_binary_list_is_read_as_it_was_written() {
        let long: String = "wolf ".repeat(60);
        let many = (0..400).map(|n| Value::Whole(n * 1000)).collect();
        let all = Value::Table(vec![
            ("objects".into(), Value::List(vec![Value::Text("$null".into()), Value::Nth(1), Value::Nth(70_000), Value::Real(1.5), Value::Whole(-3), Value::Date(86401.), Value::Is(true)])),
            ("gr\u{fc}n".into(), Value::Text("gr\u{fc}n \u{1f43a}".into())),
            (long.clone(), Value::Data(long.bytes().collect())),
            ("many".into(), Value::List(many)),
        ]);
        let bytes = write_binary(&all);
        assert_eq!(read(&bytes), Some(all.clone()));
        // Said once more as XML, a number of an object is a table.
        assert_eq!(read(write(&Value::Nth(7)).as_bytes()).unwrap().nth(), Some(7));
        assert_eq!((Value::Nth(7).nth(), Value::Whole(7).nth()), (Some(7), None));
        for at in 0..bytes.len() {
            let mut bad = bytes.clone();
            bad[at] ^= 0x55;
            let _ = read(&bad);
        }
    }

    const INFO: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<!-- what starts it -->
	<key>CFBundleExecutable</key> <string>Wolf &amp; Co &#x15f;</string>
	<key>n</key><integer>-42</integer><key>r</key><real>1.5</real>
	<key>yes</key><true/><key>no</key><false/>
	<key>d</key><date>2001-01-02T00:00:01Z</date>
	<key>b</key><data>
	V29s Zg==
	</data>
	<key>l</key><array><string/><array/><dict/></array>
</dict>
</plist>
"#;

    fn same() -> Value {
        let text = |text: &str| Value::Text(text.into());
        Value::Table(vec![
            ("CFBundleExecutable".into(), text("Wolf & Co ş")), ("n".into(), Value::Whole(-42)), ("r".into(), Value::Real(1.5)),
            ("yes".into(), Value::Is(true)), ("no".into(), Value::Is(false)), ("d".into(), Value::Date(86401.0)), ("b".into(), Value::Data(b"Wolf".into())),
            ("l".into(), Value::List(vec![text(""), Value::List(vec![]), Value::Table(vec![])])),
        ])
    }

    #[test]
    fn a_list_as_xml() {
        assert_eq!(read(INFO.as_bytes()), Some(same()));
        assert_eq!(starts(INFO.as_bytes()).as_deref(), Some("Wolf & Co ş"));
        for wrong in ["", "<plist>", "<plist><dict></plist>", "<plist><string>a</plist>", "<plist><dict><string>a</string></dict></plist>", "<html><string>a</string></html>", "<plist><string>&no;</string></plist>"] {
            assert_eq!(read(wrong.as_bytes()), None, "{wrong}");
        }
        let deep = format!("<plist>{}{}</plist>", "<array>".repeat(99), "</array>".repeat(99));
        assert_eq!(read(deep.as_bytes()), None);
    }

    #[test]
    fn what_is_written_is_read_again() {
        assert_eq!(read(write(&same()).as_bytes()), Some(same()));
        let long = Value::Data((0..200).collect());
        assert_eq!(read(write(&long).as_bytes()), Some(long));
        assert!(write(&same()).contains("<date>2001-01-02T00:00:01Z</date>"));
    }

    #[test]
    fn words_in_a_language() {
        let text = "/* A menu. */\n\"Quit\" = \"\u{c7}\u{131}k\";\n// more\nOPEN_KEY = \"A\\\"\\n\\U015f\";";
        let all = vec![("Quit".into(), "\u{c7}\u{131}k".into()), ("OPEN_KEY".into(), "A\"\n\u{15f}".into())];
        assert_eq!(strings(text.as_bytes()), Some(all.clone()));
        let wide: Vec<u8> = [0xfeff].into_iter().chain(text.encode_utf16()).flat_map(u16::to_le_bytes).collect();
        assert_eq!(strings(&wide), Some(all));
        assert_eq!(strings(b"<plist><dict><key>a</key><string>b</string></dict></plist>"), Some(vec![("a".into(), "b".into())]));
        for wrong in ["\"a\" \"b\";", "\"a\" = \"b\"", "\"a", "= \"b\";", "/* a"] {
            assert_eq!(strings(wrong.as_bytes()), None, "{wrong}");
        }
    }

    /// The same as plutil's `binary1` writes it: made by Python's `plistlib`.
    const BINARY: &[u8] = include_bytes!("info.bplist");

    #[test]
    fn the_same_in_binary() {
        let Some(Value::Table(mut found)) = read(BINARY) else { panic!() };
        let Value::Table(mut same) = same() else { panic!() };
        found.sort_by(|a, b| a.0.cmp(&b.0));
        same.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(found, same);
        // Cut or changed anywhere it is refused or something else, and always ends.
        for at in 0..BINARY.len() {
            read(&BINARY[..at]);
            for to in [0, 0x5f, 0xa1, 0xdf, 0xff] {
                let mut other = BINARY.to_vec();
                other[at] = to;
                read(&other);
            }
        }
    }

    #[test]
    fn what_starts_an_application_is_in_its_folder() {
        for (name, starts_it) in [("a/b", false), ("..", false), ("", false), ("Calc", true)] {
            let info = format!("<plist><dict><key>CFBundleExecutable</key><string>{name}</string></dict></plist>");
            assert_eq!(starts(info.as_bytes()).is_some(), starts_it, "{name}");
        }
    }
}
