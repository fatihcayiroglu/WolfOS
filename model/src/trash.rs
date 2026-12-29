//! Where the things in WolfFiles' trash came from (ADR-0489).
//!
//! The trash is a folder, and beside what was deleted a file says where each
//! came from: a line `NAME/ORIGIN` for each, its name in the trash, which has
//! no `/`, and the path it had. The file is only a hint. What it doesn't tell
//! goes back to the root, and a line about nothing means nothing, so it need
//! not change in the same transaction as the folder.

use crate::unicode_text;

fn lines(text: &[u8]) -> impl Iterator<Item = (&str, &str)> {
    text.split(|&byte| byte == b'\n').filter_map(|line| core::str::from_utf8(line).ok()?.split_once('/'))
}

/// Where `name` came from, if the text says so.
pub fn origin<'a>(text: &'a [u8], name: &str) -> Option<&'a str> {
    lines(text).filter(|line| line.0 == name && !line.1.is_empty()).last().map(|line| line.1)
}

/// Keep only the lines about what `stays`; the text's new length.
pub fn keep(text: &mut [u8], len: usize, mut stays: impl FnMut(&str) -> bool) -> usize {
    let (mut from, mut to) = (0, 0);
    while from < len {
        let end = text[from..len].iter().position(|&byte| byte == b'\n').map_or(len, |at| from + at + 1);
        let line = text[from..end].strip_suffix(b"\n").unwrap_or(&text[from..end]);
        let known = lines(line).next().is_some_and(|line| stays(line.0));
        // The last line may lack its end; one that is added needs it.
        if known && line.len() < end - from {
            text.copy_within(from..end, to);
            to += end - from;
        }
        from = end;
    }
    to
}

/// Add that `name` came from `origin`, in place of what was said of it. The
/// oldest lines go if there is no room: the text's new length.
pub fn add(text: &mut [u8], len: usize, name: &str, origin: &str) -> usize {
    let mut len = keep(text, len, |other| other != name);
    let wanted = name.len() + origin.len() + 2;
    if wanted > text.len() {
        return len;
    }
    while len + wanted > text.len() {
        let first = text[..len].iter().position(|&byte| byte == b'\n').map_or(len, |at| at + 1);
        text.copy_within(first..len, 0);
        len -= first;
    }
    for part in [name, "/", origin, "\n"] {
        text[len..len + part.len()].copy_from_slice(part.as_bytes());
        len += part.len();
    }
    len
}

/// `name`, or if that is taken `name` with a number before its ending, as
/// much of it as `out` has room for.
pub fn free_name<'o>(name: &str, taken: impl Fn(&str) -> bool, out: &'o mut [u8]) -> Option<&'o str> {
    let mut len = put(out, 0, name)?;
    // A dot in front is no ending: `.profile`.
    let (stem, ending) = match name.rfind('.') {
        Some(at) if at > 0 && name.len() - at <= 8 => name.split_at(at),
        _ => (name, ""),
    };
    let mut number = 2;
    while taken(core::str::from_utf8(&out[..len]).ok()?) {
        if number == 10_000 {
            return None;
        }
        let mut digits = [0; 5];
        let (mut left, mut at) = (number, digits.len());
        while left > 0 {
            at -= 1;
            digits[at] = b'0' + (left % 10) as u8;
            left /= 10;
        }
        at -= 1;
        digits[at] = b' ';
        let digits = core::str::from_utf8(&digits[at..]).ok()?;
        let room = out.len().checked_sub(digits.len() + ending.len())?;
        let mut end = 0;
        while end < stem.len() {
            let next = unicode_text::next_cluster(stem, end);
            if next > room {
                break;
            }
            end = next;
        }
        len = put(out, 0, &stem[..end])?;
        len = put(out, len, digits)?;
        len = put(out, len, ending)?;
        number += 1;
    }
    core::str::from_utf8(&out[..len]).ok()
}

fn put(out: &mut [u8], at: usize, text: &str) -> Option<usize> {
    out.get_mut(at..at + text.len())?.copy_from_slice(text.as_bytes());
    Some(at + text.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_tells_where_things_came_from() {
        let mut text = [0; 64];
        let len = add(&mut text, 0, "a.txt", "docs/old/a.txt");
        let len = add(&mut text, len, "b", "b");
        assert_eq!(&text[..len], b"a.txt/docs/old/a.txt\nb/b\n");
        assert_eq!(origin(&text[..len], "a.txt"), Some("docs/old/a.txt"));
        assert_eq!((origin(&text[..len], "b"), origin(&text[..len], "docs")), (Some("b"), None));
        // A name is said once, and what is gone not at all.
        let len = add(&mut text, len, "a.txt", "notes/a.txt");
        assert_eq!(&text[..len], b"b/b\na.txt/notes/a.txt\n");
        let len = keep(&mut text, len, |name| name == "b");
        assert_eq!(&text[..len], b"b/b\n");
    }

    #[test]
    fn the_oldest_go_when_there_is_no_room() {
        let mut text = [0; 24];
        let mut len = 0;
        for name in ["one", "two", "three"] {
            len = add(&mut text, len, name, "x/yyyyy");
        }
        assert_eq!(&text[..len], b"three/x/yyyyy\n");
        // One too long for all of it changes nothing.
        assert_eq!(add(&mut text, len, "four", "a/path/of/very/many/names"), len);
    }

    #[test]
    fn any_bytes_are_read_and_say_nothing() {
        for text in [&b""[..], b"\n\n", b"/", b"a", b"a/", b"\xff/\xfe\n", b"a/b/c", b"\n/x\n"] {
            let mut copy = [0; 16];
            copy[..text.len()].copy_from_slice(text);
            let len = keep(&mut copy, text.len(), |_| true);
            assert!(len <= text.len());
            let _ = origin(text, "a");
            let len = add(&mut copy, len, "n", "o");
            assert_eq!(origin(&copy[..len], "n"), Some("o"));
        }
        // A line that was cut short is not run into by the next.
        assert_eq!(origin(b"a/b/c", "a"), Some("b/c"));
        assert_eq!(origin(b"a/", "a"), None);
    }

    #[test]
    fn a_name_that_is_taken_gets_a_number() {
        let named = |name: &str, taken: &[&str]| {
            let mut out = [0; 32];
            free_name(name, |name| taken.contains(&name), &mut out).map(str::to_owned)
        };
        assert_eq!(named("a.txt", &[]).as_deref(), Some("a.txt"));
        assert_eq!(named("a.txt", &["a.txt", "a 2.txt"]).as_deref(), Some("a 3.txt"));
        assert_eq!(named(".profile", &[".profile"]).as_deref(), Some(".profile 2"));
        assert_eq!(named("notes", &["notes"]).as_deref(), Some("notes 2"));
        // 32 bytes are all there is, and no character is cut.
        let long = "abcdefghijklmnopqrstuvwxyzab.txt";
        assert_eq!(named(long, &[long]).as_deref(), Some("abcdefghijklmnopqrstuvwxyz 2.txt"));
        let turkish = "ğğğğğğğğğğğğğğ.txt";
        assert_eq!(named(turkish, &[turkish]).as_deref(), Some("ğğğğğğğğğğğğğ 2.txt"));
        let mut out = [0; 8];
        assert_eq!(free_name("a.txt", |_| true, &mut out), None);
        assert_eq!(free_name("too long for it", |_| false, &mut out), None);
    }
}
