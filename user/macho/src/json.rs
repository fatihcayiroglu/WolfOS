//! JSON (RFC 8259), for `NSJSONSerialization` (ADR-0584).

use alloc::{format, string::String, vec::Vec};

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Truth(bool),
    /// As it is written, for whoever reads it to choose the kind of number.
    Number(String),
    Text(String),
    List(Vec<Value>),
    Table(Vec<(String, Value)>),
}
/// How deep one may be within another, so that none takes the whole stack.
const DEEPEST: usize = 512;

struct Reader<'a> {
    text: &'a str,
    at: usize,
}
/// Where it is wrong.
type Done<T> = Result<T, usize>;

/// `alone` lets one through that is neither a list nor a table.
pub fn read(text: &str, alone: bool) -> Done<Value> {
    let mut from = Reader { text, at: 0 };
    let value = from.value(0)?;
    from.skip();
    let is_right = from.at == text.len() && (alone || matches!(value, Value::List(_) | Value::Table(_)));
    if is_right { Ok(value) } else { Err(from.at) }
}
impl Reader<'_> {
    fn next(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }
    fn skip(&mut self) {
        while matches!(self.next(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }
    fn take(&mut self, byte: u8) -> Done<()> {
        self.skip();
        if self.next() != Some(byte) {
            return Err(self.at);
        }
        self.at += 1;
        Ok(())
    }
    /// Whether it goes on after a part of a list or a table; `end` is taken.
    fn goes_on(&mut self, end: u8) -> Done<bool> {
        self.skip();
        let next = self.next();
        if next != Some(b',') && next != Some(end) {
            return Err(self.at);
        }
        self.at += 1;
        Ok(next == Some(b','))
    }
    fn is_empty(&mut self, end: u8) -> bool {
        self.skip();
        let is = self.next() == Some(end);
        self.at += usize::from(is);
        is
    }
    fn value(&mut self, depth: usize) -> Done<Value> {
        self.skip();
        if depth > DEEPEST {
            return Err(self.at);
        }
        match self.next().ok_or(self.at)? {
            b'[' => {
                self.at += 1;
                let mut all = Vec::new();
                if !self.is_empty(b']') {
                    loop {
                        all.push(self.value(depth + 1)?);
                        if !self.goes_on(b']')? {
                            break;
                        }
                    }
                }
                Ok(Value::List(all))
            }
            b'{' => {
                self.at += 1;
                let mut all = Vec::new();
                if !self.is_empty(b'}') {
                    loop {
                        let name = self.words()?;
                        self.take(b':')?;
                        all.push((name, self.value(depth + 1)?));
                        if !self.goes_on(b'}')? {
                            break;
                        }
                    }
                }
                Ok(Value::Table(all))
            }
            b'"' => self.words().map(Value::Text),
            b'-' | b'0'..=b'9' => self.number(),
            _ => {
                for (word, value) in [("null", Value::Null), ("true", Value::Truth(true)), ("false", Value::Truth(false))] {
                    if self.text.as_bytes()[self.at..].starts_with(word.as_bytes()) {
                        self.at += word.len();
                        return Ok(value);
                    }
                }
                Err(self.at)
            }
        }
    }
    fn digits(&mut self) -> Done<()> {
        let from = self.at;
        while self.next().is_some_and(|byte| byte.is_ascii_digit()) {
            self.at += 1;
        }
        if self.at == from { Err(from) } else { Ok(()) }
    }
    fn number(&mut self) -> Done<Value> {
        let from = self.at;
        self.at += usize::from(self.next() == Some(b'-'));
        if self.next() == Some(b'0') {
            self.at += 1;
        } else {
            self.digits()?;
        }
        if self.next() == Some(b'.') {
            self.at += 1;
            self.digits()?;
        }
        if matches!(self.next(), Some(b'e' | b'E')) {
            self.at += 1;
            self.at += usize::from(matches!(self.next(), Some(b'+' | b'-')));
            self.digits()?;
        }
        Ok(Value::Number(self.text[from..self.at].into()))
    }
    fn unit(&mut self) -> Done<u32> {
        let four = self.text.as_bytes().get(self.at..self.at + 4).filter(|four| four.iter().all(u8::is_ascii_hexdigit)).ok_or(self.at)?;
        self.at += 4;
        Ok(four.iter().fold(0, |sum, &byte| sum << 4 | (byte as char).to_digit(16).unwrap_or(0)))
    }
    fn words(&mut self) -> Done<String> {
        self.take(b'"')?;
        let mut out = String::new();
        loop {
            let ch = self.text.get(self.at..).and_then(|rest| rest.chars().next()).ok_or(self.at)?;
            self.at += ch.len_utf8();
            match ch {
                '"' => return Ok(out),
                '\\' => {
                    let sign = self.next().ok_or(self.at)?;
                    self.at += 1;
                    out.push(match sign {
                        b'"' | b'\\' | b'/' => sign.into(),
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let from = self.at;
                            let mut code = self.unit()?;
                            if (0xd800..0xdc00).contains(&code) {
                                self.at = if self.text.as_bytes()[self.at..].starts_with(b"\\u") { self.at + 2 } else { return Err(from) };
                                let low = self.unit()?;
                                code = low.checked_sub(0xdc00).filter(|&low| low < 0x400).map(|low| 0x1_0000 + ((code - 0xd800) << 10) + low).ok_or(from)?;
                            }
                            char::from_u32(code).ok_or(from)?
                        }
                        _ => return Err(self.at - 1),
                    });
                }
                '\0'..='\x1f' => return Err(self.at - 1),
                _ => out.push(ch),
            }
        }
    }
}

/// With two spaces for each step inside, or all in one line.
pub fn write(value: &Value, pretty: bool, slashes: bool) -> String {
    let mut out = String::new();
    put(value, pretty.then_some(0), slashes, &mut out);
    out
}
fn put(value: &Value, depth: Option<usize>, slashes: bool, out: &mut String) {
    let inner = depth.map(|depth| depth + 1);
    let line = |depth: Option<usize>, out: &mut String| {
        if let Some(depth) = depth {
            out.push('\n');
            out.extend(core::iter::repeat_n("  ", depth));
        }
    };
    match value {
        Value::Null => out.push_str("null"),
        Value::Truth(is) => out.push_str(if *is { "true" } else { "false" }),
        Value::Number(number) => out.push_str(number),
        Value::Text(text) => put_text(text, slashes, out),
        Value::List(all) => {
            out.push('[');
            for (n, one) in all.iter().enumerate() {
                out.push_str(if n == 0 { "" } else { "," });
                line(inner, out);
                put(one, inner, slashes, out);
            }
            if all.is_empty() && depth.is_some() {
                out.push('\n');
            }
            line(depth, out);
            out.push(']');
        }
        Value::Table(all) => {
            out.push('{');
            for (n, (name, one)) in all.iter().enumerate() {
                out.push_str(if n == 0 { "" } else { "," });
                line(inner, out);
                put_text(name, slashes, out);
                out.push_str(if depth.is_some() { " : " } else { ":" });
                put(one, inner, slashes, out);
            }
            if all.is_empty() && depth.is_some() {
                out.push('\n');
            }
            line(depth, out);
            out.push('}');
        }
    }
}
fn put_text(text: &str, slashes: bool, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '/' if slashes => out.push_str("\\/"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\0'..='\x1f' => out.push_str(&format!("\\u{:04x}", ch as u32)),
            _ => out.push(ch),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_read_is_written_again() {
        let text = r#"{"a":[1,-2.5e+3,0,true,false,null],"é\n\"\/":{"":"\u00e9\ud83d\ude00"},"z":[]}"#;
        let value = read(text, false).unwrap();
        assert_eq!(write(&value, false, true), "{\"a\":[1,-2.5e+3,0,true,false,null],\"é\\n\\\"\\/\":{\"\":\"é😀\"},\"z\":[]}");
        assert_eq!(read(&write(&value, true, false), false), Ok(value));
        assert_eq!(write(&read("[1,{\"a\":2}]", false).unwrap(), true, true), "[\n  1,\n  {\n    \"a\" : 2\n  }\n]");
        assert_eq!(read(" 7 ", true), Ok(Value::Number("7".into())));
    }

    #[test]
    fn what_is_wrong_is_told_where() {
        for (text, at) in [("", 0), ("7", 1), ("[1,]", 3), ("[01]", 2), ("[1 2]", 3), ("{\"a\" 1}", 5), ("{a:1}", 1), ("[\"a", 3), ("[\"\\x\"]", 3), ("[\"\\ud800\"]", 4), ("[\"\n\"]", 2), ("[1]x", 3), ("[.5]", 1), ("[1.]", 3), ("[nul]", 1)] {
            assert_eq!(read(text, false), Err(at), "{text}");
        }
        assert!(read(&"[".repeat(100_000), false).is_err());
    }
}
