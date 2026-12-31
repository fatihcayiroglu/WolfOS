//! Debian packages (ADR-0571): what is in one, and what it needs. The formats are as
//! deb(5), deb-control(5), deb-version(7) and tar(5) have them.
//!
//! A package is from anybody. Nothing here trusts a length, a name or an order in it, and
//! no path leaves the folder that is `/` for Linux programs.

use alloc::{collections::BTreeMap, format, string::String, vec::Vec};
use core::cmp::Ordering;

use crate::path;

/// The most a package may tell of itself.
pub const MOST_WORDS: usize = 1 << 20;

/// Its parts, as `ar` keeps them: name, where, and how long.
pub fn parts(read: &mut dyn FnMut(u64, &mut [u8]) -> bool, size: u64) -> Option<Vec<(String, u64, u64)>> {
    let mut head = [0; 8];
    if !read(0, &mut head) || &head != b"!<arch>\n" {
        return None;
    }
    let (mut all, mut at) = (Vec::new(), 8);
    while at < size && all.len() < 16 {
        let mut head = [0; 60];
        if !read(at, &mut head) || &head[58..] != b"`\n" {
            return None;
        }
        let word = |range: core::ops::Range<usize>| core::str::from_utf8(&head[range]).map(str::trim_end).ok();
        let long: u64 = word(48..58)?.parse().ok()?;
        let from = at + 60;
        let end = from.checked_add(long).filter(|&end| end <= size)?;
        all.push((word(0..16)?.trim_end_matches('/').into(), from, long));
        at = end + long % 2;
    }
    Some(all)
}

/// What is in a `tar`, as it comes.
#[derive(Debug, PartialEq, Eq)]
pub enum Piece<'a> {
    Folder(&'a str),
    /// A file, and how long it is; its bytes come after it.
    File(&'a str, u64),
    Bytes(&'a [u8]),
    /// A name, and where it goes as it is written.
    Link(&'a str, &'a str),
    /// A second name for a file that came before.
    Same(&'a str, &'a str),
}

const BLOCK: usize = 512;
/// A `tar` that is given in parts of any length.
#[derive(Default)]
pub struct Tar {
    block: Vec<u8>,
    /// What is left of what the last head was of, with what fills its last block.
    left: u64,
    fills: u64,
    of: Of,
    /// A longer name, and where a link goes, for the next head.
    name: Option<String>,
    to: Option<String>,
    ended: bool,
}
#[derive(Clone, Copy, Default, PartialEq)]
enum Of {
    #[default]
    Nothing,
    File,
    /// Of GNU's: the next one's name, or where it goes.
    Name,
    To,
    /// Of POSIX's: both and more.
    Facts,
}

fn number(field: &[u8]) -> Option<u64> {
    // A number too large for its field is written in binary.
    if field.first()? & 0x80 != 0 {
        return field[1..].iter().try_fold(u64::from(field[0] & 0x7f), |all, &b| all.checked_mul(256)?.checked_add(b.into()));
    }
    let text = core::str::from_utf8(field).ok()?.trim_matches(|c| c == ' ' || c == '\0');
    if text.is_empty() { Some(0) } else { u64::from_str_radix(text, 8).ok() }
}
fn word(field: &[u8]) -> Option<&str> {
    core::str::from_utf8(field.split(|&b| b == 0).next()?).ok()
}
/// The path from the root on; None if it would leave it.
pub(crate) fn inside(name: &str) -> Option<String> {
    if name.split('/').any(|part| part == "..") || name.contains('\0') {
        return None;
    }
    let full = path::full("/", name);
    path::fits(&full).then_some(full)
}

impl Tar {
    /// Whether all is well so far.
    pub fn give(&mut self, mut bytes: &[u8], each: &mut dyn FnMut(Piece<'_>) -> bool) -> bool {
        while !bytes.is_empty() && !self.ended {
            if self.left > 0 {
                let (now, rest) = bytes.split_at(bytes.len().min(usize::try_from(self.left).unwrap_or(usize::MAX)));
                (bytes, self.left) = (rest, self.left - now.len() as u64);
                if self.of == Of::File {
                    if !each(Piece::Bytes(now)) {
                        return false;
                    }
                } else if self.of != Of::Nothing {
                    self.block.extend(now);
                    if self.left == 0 && !self.told() {
                        return false;
                    }
                }
                continue;
            }
            if self.fills > 0 {
                let skip = bytes.len().min(self.fills as usize);
                (bytes, self.fills) = (&bytes[skip..], self.fills - skip as u64);
                continue;
            }
            let want = BLOCK - self.block.len();
            let (now, rest) = bytes.split_at(bytes.len().min(want));
            self.block.extend(now);
            bytes = rest;
            if self.block.len() == BLOCK {
                let head = core::mem::take(&mut self.block);
                if !self.head(&head, each) {
                    return false;
                }
            }
        }
        true
    }
    /// Whether it came to its end.
    pub fn is_whole(&self) -> bool {
        self.ended || self.left == 0 && self.fills == 0 && self.block.is_empty() && self.name.is_none()
    }

    fn told(&mut self) -> bool {
        let bytes = core::mem::take(&mut self.block);
        match self.of {
            Of::Name | Of::To => {
                let Some(text) = word(&bytes) else { return false };
                *(if self.of == Of::Name { &mut self.name } else { &mut self.to }) = Some(text.into());
            }
            _ => {
                // "LENGTH KEY=VALUE\n", again and again.
                let mut rest = &bytes[..];
                while !rest.is_empty() {
                    let Some(line) = rest.iter().position(|&b| b == b' ').and_then(|at| Some((at, core::str::from_utf8(&rest[..at]).ok()?.parse::<usize>().ok()?)))
                        .and_then(|(at, long)| (at + 1 < long).then(|| rest.split_at_checked(long)).flatten().map(|(line, after)| (&line[at + 1..], after)))
                    else {
                        return false;
                    };
                    rest = line.1;
                    let Some((key, value)) = core::str::from_utf8(line.0).ok().and_then(|line| line.strip_suffix('\n')?.split_once('=')) else { return false };
                    match key {
                        "path" => self.name = Some(value.into()),
                        "linkpath" => self.to = Some(value.into()),
                        // A length told here only is of a file no package has.
                        "size" => return false,
                        _ => {}
                    }
                }
            }
        }
        true
    }

    fn head(&mut self, head: &[u8], each: &mut dyn FnMut(Piece<'_>) -> bool) -> bool {
        if head.iter().all(|&b| b == 0) {
            self.ended = true;
            return true;
        }
        let sum: u64 = head.iter().enumerate().map(|(n, &b)| if (148..156).contains(&n) { 32 } else { u64::from(b) }).sum();
        let (Some(size), Some(true)) = (number(&head[124..136]), number(&head[148..156]).map(|told| told == sum)) else { return false };
        (self.left, self.fills) = (size, size.wrapping_neg() % BLOCK as u64);
        self.of = match head[156] {
            b'L' => Of::Name,
            b'K' => Of::To,
            b'x' => Of::Facts,
            b'g' => Of::Nothing,
            _ => {
                let (name, to) = (self.name.take(), self.to.take());
                let Some(name) = name.or_else(|| {
                    let (name, before) = (word(&head[..100])?, if &head[257..262] == b"ustar" && head[263] == b'0' { word(&head[345..500])? } else { "" });
                    Some(if before.is_empty() { name.into() } else { format!("{before}/{name}") })
                }) else {
                    return false;
                };
                let (Some(full), Some(to)) = (inside(&name), to.or_else(|| word(&head[157..257]).map(String::from))) else { return false };
                let is_file = matches!(head[156], b'0' | 0 | b'7');
                self.of = if is_file { Of::File } else { Of::Nothing };
                return match head[156] {
                    _ if is_file && !name.ends_with('/') => each(Piece::File(&full, size)),
                    b'5' | b'0' | 0 => each(Piece::Folder(&full)),
                    b'2' => !to.is_empty() && each(Piece::Link(&full, &to)),
                    b'1' => inside(&to).is_some_and(|to| each(Piece::Same(&full, &to))),
                    // Devices and pipes: WolfOS has no such files, and nobody gives them out.
                    _ => false,
                };
            }
        };
        // Names are short; whatever says more is not one.
        self.of == Of::Nothing || size > 0 && size <= 64 * 1024
    }
}

/// Paragraphs of `Key: value`, as in `control` and in dpkg's `status`.
pub type Words = BTreeMap<String, String>;
pub fn paragraphs(text: &str) -> Vec<Words> {
    let mut all: Vec<Words> = Vec::new();
    let mut now = Words::new();
    let mut last = String::new();
    for line in text.lines().chain([""]) {
        if line.trim().is_empty() {
            if !now.is_empty() {
                all.push(core::mem::take(&mut now));
            }
            last.clear();
        } else if line.starts_with([' ', '\t']) {
            if let Some(value) = now.get_mut(&last) {
                *value += "\n";
                *value += line;
            }
        } else if let Some((key, value)) = line.split_once(':') {
            last = key.trim().into();
            now.insert(last.clone(), value.trim().into());
        }
    }
    all
}
/// One of them as it is written, `Package` first.
pub fn written(words: &Words) -> String {
    let mut out = String::new();
    for (key, value) in words.get_key_value("Package").into_iter().chain(words.iter().filter(|word| word.0 != "Package")) {
        out += &format!("{key}: {value}\n");
    }
    out + "\n"
}

/// Whether this can be a package's name: it is one of a file too.
pub fn is_name(name: &str) -> bool {
    name.len() > 1 && name.len() <= 128 && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "+-.".contains(c))
}

/// Which of two versions is the later one.
pub fn compare(a: &str, b: &str) -> Ordering {
    fn split(version: &str) -> (u64, &str, &str) {
        let (epoch, rest) = version.split_once(':').map_or((0, version), |(epoch, rest)| (epoch.parse().unwrap_or(0), rest));
        let (own, revision) = rest.rsplit_once('-').unwrap_or((rest, ""));
        (epoch, own, revision)
    }
    /// `~` is before the end, that before letters, and those before all others.
    fn place(letter: Option<u8>) -> i32 {
        match letter {
            Some(b'~') => -1,
            None => 0,
            Some(b) if b.is_ascii_digit() => 0,
            Some(b) if b.is_ascii_alphabetic() => b.into(),
            Some(b) => i32::from(b) + 256,
        }
    }
    fn part(a: &str, b: &str) -> Ordering {
        let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
        while !a.is_empty() || !b.is_empty() {
            // What is no number, letter by letter; then a number by its worth.
            let is_text = |text: &[u8]| text.first().is_some_and(|b| !b.is_ascii_digit());
            while is_text(a) || is_text(b) {
                match place(a.first().copied()).cmp(&place(b.first().copied())) {
                    Ordering::Equal => (a, b) = (a.get(1..).unwrap_or(&[]), b.get(1..).unwrap_or(&[])),
                    other => return other,
                }
            }
            let digits = |text: &[u8]| text.iter().take_while(|b| b.is_ascii_digit()).count();
            let ((x, after_x), (y, after_y)) = (a.split_at(digits(a)), b.split_at(digits(b)));
            let plain = |digits: &'_ [u8]| digits.iter().position(|&d| d != b'0').unwrap_or(digits.len());
            let (x, y) = (&x[plain(x)..], &y[plain(y)..]);
            match x.len().cmp(&y.len()).then(x.cmp(y)) {
                Ordering::Equal => (a, b) = (after_x, after_y),
                other => return other,
            }
        }
        Ordering::Equal
    }
    let (a, b) = (split(a), split(b));
    a.0.cmp(&b.0).then_with(|| part(a.1, b.1)).then_with(|| part(a.2, b.2))
}

/// What a list like `a (>= 1), b | c:any` wants that is not there. `has` is asked for the
/// versions there are of a name: its own, and those by which others provide it, which may
/// be of no version.
pub fn missing(wants: &str, has: &dyn Fn(&str) -> Vec<Option<String>>) -> Vec<String> {
    let one = |want: &str| {
        let (name, version) = want.split_once('(').map_or((want, None), |(name, version)| (name, Some(version.trim_end().trim_end_matches(')'))));
        let name = name.split([':', '[', '<']).next().unwrap_or_default().trim();
        let Some(version) = version.map(str::trim) else { return !has(name).is_empty() };
        let end = version.find(|c: char| !"<>=".contains(c)).unwrap_or(version.len());
        let (how, version) = (&version[..end], version[end..].trim());
        has(name).into_iter().flatten().any(|there| {
            let order = compare(&there, version);
            match how {
                "<<" => order.is_lt(),
                "<=" | "<" => order.is_le(),
                "=" => order.is_eq(),
                ">=" | ">" => order.is_ge(),
                ">>" => order.is_gt(),
                _ => false,
            }
        })
    };
    wants.split(',').map(str::trim).filter(|want| !want.is_empty() && !want.split('|').any(one)).map(String::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(name: &str, kind: u8, size: usize, to: &str) -> Vec<u8> {
        let mut head = [0u8; 512];
        head[..name.len()].copy_from_slice(name.as_bytes());
        head[124..135].copy_from_slice(format!("{size:011o}").as_bytes());
        head[156] = kind;
        head[157..157 + to.len()].copy_from_slice(to.as_bytes());
        head[257..265].copy_from_slice(b"ustar  \0");
        head[148..156].fill(b' ');
        let sum: u32 = head.iter().map(|&b| u32::from(b)).sum();
        head[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        head.into()
    }
    fn block(bytes: &[u8]) -> Vec<u8> {
        let mut all = bytes.to_vec();
        all.resize(bytes.len().next_multiple_of(512), 0);
        all
    }
    fn read(tar: &[u8], part: usize) -> Option<Vec<String>> {
        let (mut all, mut it) = (Vec::<String>::new(), Tar::default());
        let fine = tar.chunks(part).all(|part| {
            it.give(part, &mut |piece| {
                match piece {
                    Piece::Bytes(bytes) => *all.last_mut().unwrap() += core::str::from_utf8(bytes).unwrap(),
                    Piece::File(name, size) => all.push(format!("{name} {size} ")),
                    Piece::Folder(name) => all.push(format!("{name}/")),
                    Piece::Link(name, to) => all.push(format!("{name} -> {to}")),
                    Piece::Same(name, to) => all.push(format!("{name} = {to}")),
                }
                true
            })
        });
        (fine && it.is_whole()).then_some(all)
    }

    #[test]
    fn a_tar_is_read_in_parts_of_any_length() {
        let long = format!("./usr/share/{}", "n".repeat(150));
        let facts = "26 path=./usr/\u{11f}\u{131}/plain\n";
        let facts = facts.replacen("26", &format!("{}", facts.len()), 1);
        let tar = [
            head("./", b'5', 0, ""), head("./usr/", b'5', 0, ""), head("./usr/a", b'0', 5, ""), block(b"wolf\n"), head("./usr/empty", b'0', 0, ""),
            head("././@LongLink", b'L', long.len() + 1, ""), block(&[long.as_bytes(), b"\0"].concat()), head("cut", b'0', 3, ""), block(b"abc"),
            head("x", b'x', facts.len(), ""), block(facts.as_bytes()), head("plain", b'2', 0, "../a"), head("./usr/b", b'1', 0, "./usr/a"), vec![0; 1024],
        ].concat();
        let want = vec![
            "//".into(), "/usr/".into(), "/usr/a 5 wolf\n".into(), "/usr/empty 0 ".into(), format!("/usr/share/{} 3 abc", "n".repeat(150)),
            "/usr/\u{11f}\u{131}/plain -> ../a".into(), "/usr/b = /usr/a".into(),
        ];
        for part in [1, 7, 511, 512, 513, 1 << 20] {
            assert_eq!(read(&tar, part), Some(want.clone()), "{part}");
        }
        // Cut anywhere but between two, changed, or out of its place.
        for end in [100, 512 * 2 + 100, 512 * 3 + 3, 512 * 6 + 20] {
            assert_eq!(read(&tar[..end], 512), None, "{end}");
        }
        let mut wrong = tar.clone();
        wrong[512 + 3] ^= 1;
        assert_eq!(read(&wrong, 512), None);
        for (name, kind, to) in [("./../a", b'0', ""), ("a/../../b", b'5', ""), ("a", b'1', "../b"), ("a", b'3', ""), ("a", b'6', ""), ("a", b'2', "")] {
            assert_eq!(read(&head(name, kind, 0, to), 512), None, "{name}");
        }
        // Out of the root by a link is for who follows it, and that ends at the root.
        assert_eq!(read(&head("a", b'2', 0, "../../b"), 512), Some(vec!["/a -> ../../b".into()]));
        assert_eq!(read(&head("a", b'L', 1 << 30, ""), 512), None);
    }

    #[test]
    fn parts_of_a_package() {
        let part = |name: &str, bytes: &[u8]| [format!("{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n", 0, 0, 0, 100644, bytes.len()).as_bytes(), bytes, if bytes.len() % 2 == 1 { b"\n" } else { b"" }].concat();
        let all = [b"!<arch>\n".to_vec(), part("debian-binary", b"2.0\n"), part("control.tar.zst/", b"abc"), part("data.tar.xz", b"hello")].concat();
        let read = |all: &[u8]| {
            parts(&mut |at, to| all.get(at as usize..at as usize + to.len()).map(|from| to.copy_from_slice(from)).is_some(), all.len() as u64)
        };
        assert_eq!(read(&all), Some(vec![("debian-binary".into(), 68, 4), ("control.tar.zst".into(), 132, 3), ("data.tar.xz".into(), 196, 5)]));
        assert_eq!((read(&all[..all.len() - 3]), read(&all[..100]), read(b"!<arch>\nx"), read(b"")), (None, None, None, None));
    }

    #[test]
    fn versions_are_in_order() {
        // From the lowest up; each is before all that follow.
        let order = ["1.0~rc1-1", "1.0~rc1-1ubuntu1", "1.0", "1.0-1", "1.0-1build1", "1.0-2", "1.0a", "1.0+dfsg", "1.0.1", "1.2", "1.10", "2.38", "2.39-0ubuntu8", "10", "1:0.5", "2:0"];
        for (n, a) in order.iter().enumerate() {
            for (m, b) in order.iter().enumerate() {
                assert_eq!(compare(a, b), n.cmp(&m), "{a} {b}");
            }
        }
        assert_eq!((compare("1.0", "1.00"), compare("0:1", "1"), compare("1-0", "1")), (Ordering::Equal, Ordering::Equal, Ordering::Equal));
    }

    #[test]
    fn what_is_missing_is_said() {
        let has = |name: &str| match name {
            "libc6" => vec![Some("2.39-0ubuntu8".into())],
            "awk" => vec![None],
            "mail" => vec![Some("3".into()), None],
            _ => Vec::new(),
        };
        let missing = |wants| super::missing(wants, &has);
        assert_eq!(missing("libc6 (>= 2.38), awk, libc6:any, mail (= 3), libz1 | libc6 (<< 3)"), Vec::<String>::new());
        assert_eq!(missing("libc6 (>= 2.40), awk (>= 1), libz1 | libz2 (= 1),"), ["libc6 (>= 2.40)", "awk (>= 1)", "libz1 | libz2 (= 1)"]);
        assert_eq!(missing(""), Vec::<String>::new());
    }

    #[test]
    fn paragraphs_are_read_and_written() {
        let text = "Package: hello\nVersion: 1:2-3\nDescription: says\n more of it\n .\n\n\nPackage: b\nDepends: hello\n";
        let all = paragraphs(text);
        assert_eq!((all.len(), all[0]["Description"].as_str(), all[1]["Depends"].as_str()), (2, "says\n more of it\n .", "hello"));
        let again: String = all.iter().map(written).collect();
        assert!(again.starts_with("Package: hello\nDescription: says\n more of it\n .\nVersion"));
        assert_eq!(paragraphs(&again), all);
        assert!(["libstdc++6", "0ad", "ab"].iter().all(|name| is_name(name)) && !["", "a", "../x", "A1", "a/b", "-x"].iter().any(|name| is_name(name)));
    }
}
