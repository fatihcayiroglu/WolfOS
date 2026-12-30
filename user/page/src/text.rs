//! The characters of a page, from its bytes.
use alloc::string::String;

/// How the bytes stand for characters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Charset {
    Utf8,
    /// The first bytes of Unicode as Windows has them, for Western Europe.
    Windows1252,
    /// The same with the letters of Turkish.
    Windows1254,
    Utf16 { big: bool },
}

/// What 0x80 to 0x9f are in both.
const HIGH: [u16; 32] = [
    0x20ac, 0x81, 0x201a, 0x0192, 0x201e, 0x2026, 0x2020, 0x2021, 0x02c6, 0x2030, 0x0160, 0x2039, 0x0152, 0x8d, 0x017d, 0x8f,
    0x90, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014, 0x02dc, 0x2122, 0x0161, 0x203a, 0x0153, 0x9d, 0x017e, 0x0178,
];

/// The character of a byte, as Windows-1252 has it.
pub fn western(byte: u8) -> char {
    let code = if (0x80..0xa0).contains(&byte) { HIGH[usize::from(byte - 0x80)] } else { u16::from(byte) };
    char::from_u32(code.into()).unwrap_or('\u{fffd}')
}

fn turkish(byte: u8) -> char {
    match byte {
        0xd0 => 'Ğ', 0xdd => 'İ', 0xde => 'Ş', 0xf0 => 'ğ', 0xfd => 'ı', 0xfe => 'ş',
        _ => western(byte),
    }
}

impl Charset {
    /// By one of its names; those that are not known here have none.
    pub fn named(name: &str) -> Option<Self> {
        let name = name.trim_matches(|c: char| c.is_ascii_whitespace() || c == '"' || c == '\'');
        let is = |names: &[&str]| names.iter().any(|known| known.eq_ignore_ascii_case(name));
        if is(&["utf-8", "utf8", "unicode-1-1-utf-8"]) {
            Some(Charset::Utf8)
        } else if is(&["windows-1252", "iso-8859-1", "latin1", "l1", "us-ascii", "ascii", "cp1252", "iso_8859-1", "iso8859-1"]) {
            Some(Charset::Windows1252)
        } else if is(&["windows-1254", "iso-8859-9", "latin5", "l5", "cp1254", "iso_8859-9", "iso8859-9"]) {
            Some(Charset::Windows1254)
        } else if is(&["utf-16", "utf-16le"]) {
            Some(Charset::Utf16 { big: false })
        } else if is(&["utf-16be"]) {
            Some(Charset::Utf16 { big: true })
        } else {
            None
        }
    }

    /// The `charset=` of a `Content-Type`, or of a `meta` that repeats one.
    pub fn told(content_type: &str) -> Option<Self> {
        let at = find(content_type.as_bytes(), b"charset")?;
        let rest = content_type[at + 7..].trim_start().strip_prefix('=')?.trim_start();
        let end = |rest: &str, c: char| rest[1..].find(c).map(|end| Self::named(&rest[1..end + 1]));
        match rest.as_bytes().first()? {
            b'"' => end(rest, '"')?,
            b'\'' => end(rest, '\'')?,
            _ => Self::named(rest.split([';', ' ', ',']).next()?),
        }
    }
}

/// Where `wanted`, in small letters, is, however it is written.
pub(crate) fn find(text: &[u8], wanted: &[u8]) -> Option<usize> {
    text.windows(wanted.len()).position(|part| part.eq_ignore_ascii_case(wanted))
}

/// What a page says of itself in its first bytes.
fn meta(bytes: &[u8]) -> Option<Charset> {
    let head = &bytes[..bytes.len().min(1024)];
    let mut at = 0;
    while let Some(found) = find(&head[at..], b"<meta") {
        let from = at + found;
        let end = head[from..].iter().position(|b| *b == b'>').map_or(head.len(), |end| from + end);
        if let Some(charset) = core::str::from_utf8(&head[from..end]).ok().and_then(Charset::told) {
            // It could not have been read here if it were this.
            return Some(if matches!(charset, Charset::Utf16 { .. }) { Charset::Utf8 } else { charset });
        }
        at = end;
    }
    None
}

/// The text of a page. Its first bytes say how it is written, or `told` (the
/// server's `Content-Type`), or the page itself; else it is UTF-8 if it can be.
pub fn decode(bytes: &[u8], told: Option<&str>) -> String {
    let (charset, bytes) = match bytes {
        [0xef, 0xbb, 0xbf, rest @ ..] => (Some(Charset::Utf8), rest),
        [0xff, 0xfe, rest @ ..] => (Some(Charset::Utf16 { big: false }), rest),
        [0xfe, 0xff, rest @ ..] => (Some(Charset::Utf16 { big: true }), rest),
        _ => (told.and_then(Charset::told).or_else(|| meta(bytes)), bytes),
    };
    let charset = charset.unwrap_or_else(|| if core::str::from_utf8(bytes).is_ok() { Charset::Utf8 } else { Charset::Windows1252 });
    match charset {
        Charset::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
        Charset::Windows1252 => bytes.iter().map(|b| western(*b)).collect(),
        Charset::Windows1254 => bytes.iter().map(|b| turkish(*b)).collect(),
        Charset::Utf16 { big } => {
            let units = bytes.chunks_exact(2).map(|pair| if big { u16::from_be_bytes([pair[0], pair[1]]) } else { u16::from_le_bytes([pair[0], pair[1]]) });
            char::decode_utf16(units).map(|c| c.unwrap_or('\u{fffd}')).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_says_how_it_is_written() {
        assert_eq!(decode("şğı".as_bytes(), None), "şğı");
        assert_eq!(decode(&[0xef, 0xbb, 0xbf, b'a'], Some("text/html; charset=iso-8859-9")), "a");
        assert_eq!(decode(&[0xfe, 0xf0, 0xfd, 0x80], Some("text/html; Charset = \"ISO-8859-9\"")), "şğı€");
        assert_eq!(decode(b"<meta charset='windows-1254'>\xdd", None), "<meta charset='windows-1254'>İ");
        assert_eq!(decode(b"<meta http-equiv=Content-Type content='text/html; charset=windows-1254'>\xdd", None).chars().last(), Some('İ'));
        // The server decides over the page.
        assert_eq!(decode(b"<meta charset=windows-1254>\xdd", Some("text/html; charset=latin1")).chars().last(), Some('Ý'));
        assert_eq!(decode(b"caf\xe9 \x93x\x94", None), "café “x”");
        assert_eq!(decode(b"a\xffb", Some("text/html;charset=utf-8")), "a\u{fffd}b");
        assert_eq!(decode(&[0xff, 0xfe, 0x5f, 0x01, 0x00, 0xd8], None), "ş\u{fffd}");
        assert_eq!(decode(&[0xfe, 0xff, 0x01, 0x5f, 0x01], None), "ş");
        assert_eq!(decode(b"x", Some("text/html; charset=")), "x");
        assert_eq!(decode(b"x", Some("charset=\"")), "x");
    }
}
