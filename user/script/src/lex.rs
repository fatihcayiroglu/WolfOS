//! A script to words. Whether a `/` begins a regular expression only the
//! parser knows, which asks for it; so it is for the rest of a template.
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use crate::text::{Text, digits, is_blank};

pub type Name = Rc<str>;

#[derive(Clone, Debug, PartialEq)]
pub enum Word {
    /// Also those with a meaning; whether it was written with escapes.
    Name(Name, bool),
    Private(Name),
    Number(f64),
    Text(Text),
    /// A part of a template: what it means, unless an escape in it is wrong, and
    /// what is written; and whether it is the last.
    Template(Option<Text>, Text, bool),
    Sign(&'static str),
    End,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub word: Word,
    pub from: usize,
    pub to: usize,
    /// Whether a line ended before it.
    pub broken: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wrong {
    pub at: usize,
    pub why: String,
}

/// The longest first.
const SIGNS: [&str; 57] = [
    ">>>=", "...", "===", "!==", "**=", "<<=", ">>=", ">>>", "&&=", "||=", "??=", "=>", "==", "!=", "<=", ">=", "&&", "||", "??", "?.", "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=",
    "^=", "<<", ">>", "**", "{", "}", "(", ")", "[", "]", ";", ",", "<", ">", "+", "-", "*", "/", "%", "&", "|", "^", "!", "~", "?", ":", "=", ".",
];

pub struct Lexer<'t> {
    pub text: &'t str,
}

fn ends_line(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

pub fn begins_name(c: char) -> bool {
    c.is_ascii_alphabetic() || matches!(c, '$' | '_') || (!c.is_ascii() && c.is_alphabetic())
}

pub fn in_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '$' | '_' | '\u{200c}' | '\u{200d}') || (!c.is_ascii() && c.is_alphanumeric())
}

fn wrong<T>(at: usize, why: impl Into<String>) -> Result<T, Wrong> {
    Err(Wrong { at, why: why.into() })
}

impl<'t> Lexer<'t> {
    fn char(&self, at: usize) -> Option<char> {
        self.text.get(at..)?.chars().next()
    }

    /// Beyond blanks and comments, and whether a line ended there.
    fn skip(&self, mut at: usize) -> Result<(usize, bool), Wrong> {
        let mut broken = at == 0;
        if at == 0 && self.text.starts_with("#!") {
            at = self.text.find('\n').unwrap_or(self.text.len());
        }
        loop {
            let rest = &self.text[at..];
            let Some(c) = rest.chars().next() else { return Ok((at, broken)) };
            if ends_line(c) {
                broken = true;
                at += c.len_utf8();
            } else if is_blank(c) {
                at += c.len_utf8();
            } else if rest.starts_with("//") || rest.starts_with("<!--") || (broken && rest.starts_with("-->")) {
                at += rest.find(ends_line).unwrap_or(rest.len());
            } else if rest.starts_with("/*") {
                let Some(end) = rest[2..].find("*/") else { return wrong(at, "a comment does not end") };
                broken |= rest[..end + 2].contains(ends_line);
                at += end + 4;
            } else {
                return Ok((at, broken));
            }
        }
    }

    pub fn next(&self, at: usize) -> Result<Token, Wrong> {
        let (from, broken) = self.skip(at)?;
        let token = |word, to| Ok(Token { word, from, to, broken });
        let rest = &self.text[from..];
        let Some(c) = rest.chars().next() else { return token(Word::End, from) };
        if begins_name(c) || c == '\\' {
            let (name, to, escaped) = self.name(from)?;
            return token(Word::Name(name, escaped), to);
        }
        if c.is_ascii_digit() || (c == '.' && rest.as_bytes().get(1).is_some_and(u8::is_ascii_digit)) {
            let (value, to) = self.number(from)?;
            return token(Word::Number(value), to);
        }
        match c {
            '"' | '\'' => {
                let (text, to) = self.quoted(from, c)?;
                token(Word::Text(text), to)
            }
            '`' => self.template(from, broken),
            '#' => {
                let (name, to, _) = self.name(from + 1)?;
                token(Word::Private(name), to)
            }
            _ => match SIGNS.iter().find(|sign| rest.starts_with(**sign)) {
                // `a?.5:b`
                Some(&"?.") if rest.as_bytes().get(2).is_some_and(u8::is_ascii_digit) => token(Word::Sign("?"), from + 1),
                Some(sign) => token(Word::Sign(sign), from + sign.len()),
                None => wrong(from, format!("{c:?} means nothing here")),
            },
        }
    }

    fn name(&self, from: usize) -> Result<(Name, usize, bool), Wrong> {
        let mut at = from;
        let mut name = String::new();
        let mut escaped = false;
        while let Some(c) = self.char(at) {
            let (c, len) = if c == '\\' {
                escaped = true;
                let Some((unit, len)) = self.text[at + 1..].strip_prefix('u').and_then(unicode) else { return wrong(at, "a wrong escape in a name") };
                (char::from_u32(unit).unwrap_or('\0'), len + 2)
            } else {
                (c, c.len_utf8())
            };
            if !(if name.is_empty() { begins_name(c) } else { in_name(c) }) {
                break;
            }
            name.push(c);
            at += len;
        }
        if name.is_empty() { wrong(from, "a name is missing") } else { Ok((name.into(), at, escaped)) }
    }

    fn number(&self, from: usize) -> Result<(f64, usize), Wrong> {
        let rest = &self.text[from..];
        let bytes = rest.as_bytes();
        // With `_` between digits, which do not count.
        let len = |allowed: &dyn Fn(usize, u8) -> bool, start: usize| start + bytes[start..].iter().enumerate().take_while(|(at, b)| **b == b'_' || allowed(start + at, **b)).count();
        let (value, len) = match (bytes[0], bytes.get(1).map(|b| b | 0x20)) {
            (b'0', Some(kind @ (b'x' | b'o' | b'b'))) => {
                let len = len(&|_, b| b.is_ascii_alphanumeric(), 2);
                let base = match kind {
                    b'x' => 16,
                    b'o' => 8,
                    _ => 2,
                };
                (digits(&rest[2..len].replace('_', ""), base).filter(|(_, read)| *read == rest[2..len].replace('_', "").len()).map(|(value, _)| value), len)
            }
            (b'0', Some(b'0'..=b'7')) if bytes[1..].iter().take_while(|b| b.is_ascii_digit()).all(|b| *b < b'8') => {
                let len = len(&|_, b| b.is_ascii_digit(), 1);
                (digits(&rest[1..len], 8).map(|(value, _)| value), len)
            }
            _ => {
                let len = len(&|at, b| b.is_ascii_digit() || b == b'.' && !bytes[..at].contains(&b'.') && !bytes[..at].iter().any(|b| b | 0x20 == b'e') || b | 0x20 == b'e' && !bytes[..at].iter().any(|b| b | 0x20 == b'e')
                    || matches!(b, b'+' | b'-') && at > 0 && bytes[at - 1] | 0x20 == b'e', 0);
                (rest[..len].replace('_', "").parse().ok(), len)
            }
        };
        let to = from + len;
        match value {
            Some(_) if rest[len..].starts_with('n') => wrong(from, "BigInt is not there"),
            Some(value) if !self.char(to).is_some_and(in_name) => Ok((value, to)),
            _ => wrong(from, "a wrong number"),
        }
    }

    /// What comes after a `\` at `at`: added to `out`, and where it ends.
    fn escape(&self, at: usize, out: &mut Vec<u16>, template: bool) -> Result<usize, Wrong> {
        let Some(c) = self.char(at) else { return wrong(at, "a text does not end") };
        let rest = &self.text[at + c.len_utf8()..];
        let next = at + c.len_utf8();
        let mut push = |c: u32| {
            if c >= 0x1_0000 {
                out.extend(char::from_u32(c).unwrap_or('\u{fffd}').encode_utf16(&mut [0; 2]).iter());
            } else {
                out.push(c as u16);
            }
        };
        match c {
            'n' => push(10),
            't' => push(9),
            'r' => push(13),
            'b' => push(8),
            'f' => push(12),
            'v' => push(11),
            '\r' if rest.starts_with('\n') => return Ok(next + 1),
            c if ends_line(c) => {}
            'x' => {
                let Some(value) = rest.get(..2).filter(|two| two.bytes().all(|b| b.is_ascii_hexdigit())).and_then(|two| u32::from_str_radix(two, 16).ok()) else { return wrong(at, "a wrong escape") };
                push(value);
                return Ok(next + 2);
            }
            'u' => {
                let Some((value, len)) = unicode(rest) else { return wrong(at, "a wrong escape") };
                push(value);
                return Ok(next + len);
            }
            '0'..='7' => {
                let most = if c <= '3' { 2 } else { 1 };
                let more = rest.bytes().take(most).take_while(|b| (b'0'..b'8').contains(b)).count();
                if template && (c != '0' || rest.starts_with(|c: char| c.is_ascii_digit())) {
                    return wrong(at, "a wrong escape");
                }
                push(u32::from_str_radix(&self.text[at..next + more], 8).unwrap_or(0));
                return Ok(next + more);
            }
            c => push(c.into()),
        }
        Ok(next)
    }

    fn quoted(&self, from: usize, quote: char) -> Result<(Text, usize), Wrong> {
        let mut out: Vec<u16> = Vec::new();
        let mut at = from + 1;
        loop {
            match self.char(at) {
                Some(c) if c == quote => return Ok((out.into(), at + 1)),
                Some('\\') => at = self.escape(at + 1, &mut out, false)?,
                Some(c) if c != '\n' && c != '\r' => {
                    out.extend(c.encode_utf16(&mut [0; 2]).iter());
                    at += c.len_utf8();
                }
                _ => return wrong(from, "a text does not end"),
            }
        }
    }

    /// A template's part that begins with the sign at `from`, a `` ` `` or a `}`.
    pub fn template(&self, from: usize, broken: bool) -> Result<Token, Wrong> {
        let mut out: Vec<u16> = Vec::new();
        let mut is_right = true;
        let mut at = from + 1;
        loop {
            let rest = &self.text[at..];
            let last = rest.starts_with('`');
            if last || rest.starts_with("${") {
                let raw = self.text[from + 1..at].replace("\r\n", "\n").replace('\r', "\n");
                let word = Word::Template(is_right.then(|| out.into()), raw.into(), last);
                return Ok(Token { word, from, to: at + if last { 1 } else { 2 }, broken });
            }
            match rest.chars().next() {
                None => return wrong(from, "a template does not end"),
                Some('\\') => match self.escape(at + 1, &mut out, true) {
                    Ok(next) => at = next,
                    Err(_) => {
                        is_right = false;
                        at += 1 + self.char(at + 1).map_or(0, char::len_utf8);
                    }
                },
                Some('\r') => {
                    out.push(10);
                    at += if rest.starts_with("\r\n") { 2 } else { 1 };
                }
                Some(c) => {
                    out.extend(c.encode_utf16(&mut [0; 2]).iter());
                    at += c.len_utf8();
                }
            }
        }
    }

    /// The regular expression whose first `/` is at `from`: its pattern, its flags
    /// and where it ends.
    pub fn regular(&self, from: usize) -> Result<(Text, Text, usize), Wrong> {
        let mut class = false;
        let mut at = from + 1;
        loop {
            match self.char(at) {
                Some('/') if !class => break,
                Some('[') => class = true,
                Some(']') => class = false,
                Some('\\') => at += 1,
                Some(c) if !ends_line(c) => {}
                _ => return wrong(from, "a regular expression does not end"),
            }
            at += self.char(at).map_or(1, char::len_utf8);
        }
        let flags = at + 1;
        let to = flags + self.text[flags..].find(|c| !in_name(c)).unwrap_or(self.text.len() - flags);
        Ok((self.text[from + 1..at].into(), self.text[flags..to].into(), to))
    }

    pub fn line(&self, at: usize) -> u32 {
        1 + self.text.as_bytes()[..at.min(self.text.len())].iter().filter(|b| **b == b'\n').count() as u32
    }
}

/// What is behind `\u`: four digits, or some in braces; and how long that is.
pub fn unicode(text: &str) -> Option<(u32, usize)> {
    let hex = |digits: &str| (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_hexdigit())).then(|| u32::from_str_radix(digits, 16).ok()).flatten();
    if let Some(rest) = text.strip_prefix('{') {
        let end = rest.find('}')?;
        return Some((hex(&rest[..end]).filter(|value| *value <= 0x10_ffff)?, end + 2));
    }
    Some((hex(text.get(..4)?)?, 4))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<Word> {
        let lexer = Lexer { text };
        let (mut at, mut out) = (0, Vec::new());
        loop {
            let token = lexer.next(at).unwrap();
            if token.word == Word::End {
                return out;
            }
            at = token.to;
            out.push(token.word);
        }
    }

    #[test]
    fn words_of_all_kinds() {
        let name = |name: &str| Word::Name(name.into(), false);
        assert_eq!(words("a>>>=b // x\n/* y */ş?.c?.5"), [name("a"), Word::Sign(">>>="), name("b"), name("ş"), Word::Sign("?."), name("c"), Word::Sign("?"), Word::Number(0.5)]);
        assert_eq!(words("1 0x1f 0b11 0o17 017 1_000 .5e-1 1.e3 089"), [1.0, 31.0, 3.0, 15.0, 15.0, 1000.0, 0.05, 1000.0, 89.0].map(Word::Number));
        assert_eq!(words(r"'a\n\x41\u0042\u{1F600}\'\0\q' "), [Word::Text("a\nAB\u{1f600}'\0q".into())]);
        assert_eq!(words("1..x"), [Word::Number(1.0), Word::Sign("."), name("x")]);
        assert_eq!(words("\\u0061b"), [Word::Name("ab".into(), true)]);
        assert_eq!(words("`a\\n${"), [Word::Template(Some("a\n".into()), "a\\n".into(), false)]);
    }

    #[test]
    fn what_is_no_word() {
        for text in ["'a", "'a\n'", "/* x", "1x", "0x", "@", "\\u00", "`x", "'\\x1'", "10n", "#"] {
            assert!(Lexer { text }.next(0).is_err(), "{text}");
        }
        assert!(Lexer { text: "/a\n/" }.regular(0).is_err());
        assert_eq!(Lexer { text: "/[/\\]]\\//gi.x" }.regular(0).unwrap(), ("[/\\]]\\/".into(), "gi".into(), 11));
    }
}
