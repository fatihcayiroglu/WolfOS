//! The registry of Windows programs: keys in keys, each with named values. It
//! is kept as text, one line for each thing, so that a person can read it.

use alloc::{collections::BTreeMap, string::String, vec::Vec};
use core::fmt::Write;

pub const TEXT: u32 = 1;
pub const EXPAND: u32 = 2;
pub const BINARY: u32 = 3;
pub const DWORD: u32 = 4;
/// So much altogether; a program that writes on does not fill the disk.
const MOST: usize = 1 << 20;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Key {
    /// As it was spelled first; it is found in small letters.
    pub name: String,
    pub values: BTreeMap<String, Value>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Value {
    pub name: String,
    pub kind: u32,
    pub data: Vec<u8>,
}
/// Keys by their whole path in small letters, `\` as the lowest character in
/// it, so that what is in a key comes right after it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Registry {
    keys: BTreeMap<String, Key>,
    bytes: usize,
}

fn path_of(path: &str) -> String {
    path.split('\\').filter(|p| !p.is_empty()).map(str::to_lowercase).collect::<Vec<_>>().join("\0")
}

impl Registry {
    pub fn has(&self, path: &str) -> bool {
        self.keys.contains_key(&path_of(path))
    }
    pub fn key(&self, path: &str) -> Option<&Key> {
        self.keys.get(&path_of(path))
    }
    /// With all it is in. False if it was there.
    pub fn create(&mut self, path: &str) -> bool {
        let (mut at, mut new) = (String::new(), false);
        for part in path.split('\\').filter(|p| !p.is_empty()) {
            if !at.is_empty() {
                at.push('\0');
            }
            at += &part.to_lowercase();
            if !self.keys.contains_key(&at) {
                self.keys.insert(at.clone(), Key { name: part.into(), values: BTreeMap::new() });
                self.bytes += 64 + at.len();
                new = true;
            }
        }
        new
    }
    /// The names of the keys in one.
    pub fn inside(&self, path: &str) -> Vec<&str> {
        let begin = path_of(path) + "\0";
        self.keys.range(begin.clone()..).take_while(|(p, _)| p.starts_with(&begin)).filter(|(p, _)| !p[begin.len()..].contains('\0')).map(|(_, k)| k.name.as_str()).collect()
    }
    /// Only one without others in it, unless all may go.
    pub fn remove(&mut self, path: &str, all: bool) -> bool {
        let at = path_of(path);
        if !self.keys.contains_key(&at) || !all && !self.inside(path).is_empty() {
            return false;
        }
        let begin = at.clone() + "\0";
        self.keys.retain(|p, _| *p != at && !p.starts_with(&begin));
        self.count();
        true
    }
    fn count(&mut self) {
        self.bytes = self.keys.iter().map(|(p, k)| 64 + p.len() + k.values.values().map(|v| 32 + v.name.len() + v.data.len()).sum::<usize>()).sum();
    }
    /// False if the key is not there, or there is no room for more.
    pub fn set(&mut self, path: &str, name: &str, kind: u32, data: &[u8]) -> bool {
        if self.bytes + data.len() + name.len() + 32 > MOST {
            return false;
        }
        let Some(key) = self.keys.get_mut(&path_of(path)) else { return false };
        key.values.insert(name.to_lowercase(), Value { name: name.into(), kind, data: data.into() });
        self.count();
        true
    }
    pub fn get(&self, path: &str, name: &str) -> Option<&Value> {
        self.key(path)?.values.get(&name.to_lowercase())
    }
    pub fn unset(&mut self, path: &str, name: &str) -> bool {
        let gone = self.keys.get_mut(&path_of(path)).and_then(|k| k.values.remove(&name.to_lowercase())).is_some();
        self.count();
        gone
    }

    /// `[HKEY_CURRENT_USER\Software]`, then `"name"=1:...` with the kind; texts
    /// as they are, other bytes as hexadecimal numbers.
    pub fn text(&self) -> String {
        self.text_of("")
    }
    /// The same of one key only and what is in it.
    pub fn text_of(&self, only: &str) -> String {
        let mut out = String::from("WolfBridge registry 1\n");
        let only = path_of(only);
        for path in self.keys.keys().filter(|p| p.strip_prefix(&only).is_some_and(|rest| only.is_empty() || rest.is_empty() || rest.starts_with('\0'))) {
            // Spelled as its parts were.
            let mut whole = String::new();
            let ends = path.match_indices('\0').map(|(n, _)| n).chain([path.len()]);
            for name in ends.filter_map(|n| self.keys.get(&path[..n])).map(|k| &k.name) {
                if !whole.is_empty() {
                    whole.push('\\');
                }
                whole += name;
            }
            let _ = writeln!(out, "[{}]", quoted(&whole));
            for value in self.keys[path].values.values() {
                let _ = write!(out, "\"{}\"={}:", quoted(&value.name), value.kind);
                match utf16(&value.data).filter(|_| matches!(value.kind, TEXT | EXPAND)) {
                    Some(text) => {
                        let _ = write!(out, "\"{}\"", quoted(&text));
                    }
                    None => value.data.iter().for_each(|b| {
                        let _ = write!(out, "{b:02x}");
                    }),
                }
                out.push('\n');
            }
        }
        out
    }
    /// None if it is not such a text.
    pub fn read(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next() != Some("WolfBridge registry 1") || text.len() > 4 * MOST {
            return None;
        }
        let (mut all, mut at) = (Self::default(), String::new());
        for line in lines.filter(|l| !l.is_empty()) {
            if let Some(path) = line.strip_prefix('[') {
                at = plain(path.strip_suffix(']')?)?;
                all.create(&at);
                continue;
            }
            let rest = line.strip_prefix('"')?;
            // The first quote that is one.
            let (end, _) = rest.match_indices('"').find(|(n, _)| rest[..*n].bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 0)?;
            let name = plain(&rest[..end])?;
            let (kind, data) = rest[end..].strip_prefix("\"=")?.split_once(':')?;
            let data: Vec<u8> = match data.strip_prefix('"') {
                Some(text) => plain(text.strip_suffix('"')?)?.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect(),
                None if data.len() % 2 == 0 && data.is_ascii() => (0..data.len() / 2).map(|n| u8::from_str_radix(&data[2 * n..2 * n + 2], 16).ok()).collect::<Option<_>>()?,
                None => return None,
            };
            if !all.set(&at, &name, kind.parse().ok()?, &data) {
                return None;
            }
        }
        Some(all)
    }
}
/// Text that ends with its one zero.
fn utf16(data: &[u8]) -> Option<String> {
    let units: Vec<u16> = data.chunks(2).map(|c| c.try_into().ok().map(u16::from_le_bytes)).collect::<Option<_>>()?;
    let (last, text) = units.split_last()?;
    if *last != 0 || text.contains(&0) { None } else { String::from_utf16(text).ok() }
}
fn quoted(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "\\r")
}
fn plain(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut all = text.chars();
    while let Some(c) = all.next() {
        out.push(match c {
            '\\' => match all.next()? {
                'n' => '\n',
                'r' => '\r',
                c => c,
            },
            c => c,
        });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(text: &str) -> Vec<u8> {
        text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
    }
    fn filled() -> Registry {
        let mut r = Registry::default();
        assert!(r.create("HKCU\\Software\\Wolf\\One") && r.create("HKCU\\Software\\Wolf-x") && !r.create("hkcu\\software\\wolf"));
        assert!(r.set("hkcu\\Software\\WOLF", "Path", TEXT, &wide("C:\\a \"b\"\r\nğ")));
        assert!(r.set("HKCU\\Software\\Wolf", "", DWORD, &7u32.to_le_bytes()));
        assert!(r.set("HKCU\\Software\\Wolf", "q\"\\", TEXT, &[1, 2, 3]));
        assert!(!r.set("HKCU\\None", "x", TEXT, &[]));
        r
    }

    #[test]
    fn keys_and_values() {
        let mut r = filled();
        assert_eq!(r.inside("HKCU\\Software"), ["Wolf", "Wolf-x"]);
        assert_eq!(r.inside("HKCU\\Software\\Wolf"), ["One"]);
        assert_eq!(r.inside(""), Vec::<&str>::new());
        assert_eq!(r.get("HKCU\\Software\\Wolf", "PATH").map(|v| (v.kind, v.name.as_str())), Some((TEXT, "Path")));
        assert!(!r.remove("HKCU\\Software\\Wolf", false) && r.remove("HKCU\\Software\\Wolf", true));
        assert!(!r.has("HKCU\\Software\\Wolf\\One") && r.has("HKCU\\Software\\Wolf-x"));
        assert!(!r.unset("HKCU\\Software\\Wolf-x", "none"));
    }

    #[test]
    fn it_is_read_as_it_was_written() {
        let r = filled();
        let text = r.text();
        assert!(text.contains("[HKCU\\\\Software\\\\Wolf]"), "{text}");
        assert_eq!(Registry::read(&text).as_ref(), Some(&r));
        let part = Registry::read(&r.text_of("hkcu\\software\\Wolf")).unwrap();
        assert!(part.has("HKCU\\Software\\Wolf\\One") && !part.has("HKCU\\Software\\Wolf-x"));
        assert_eq!(Registry::read("something else"), None);
        // Cut anywhere, it is refused or shorter, and never a panic.
        for n in (0..text.len()).filter(|&n| text.is_char_boundary(n)) {
            let _ = Registry::read(&text[..n]);
        }
    }

    #[test]
    fn it_does_not_grow_without_end() {
        let mut r = Registry::default();
        r.create("a");
        let big = vec![0; 100_000];
        let fit = (0..20).filter(|n| r.set("a", &std::format!("{n}"), BINARY, &big)).count();
        assert_eq!(fit, 10);
    }
}
