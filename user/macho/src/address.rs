//! Addresses as RFC 3986 has them, as `NSURL` and `NSURLComponents` ask for their parts
//! (ADR-0584). The parts are kept as they are written, with signs such as `%20` in them.

use alloc::{borrow::ToOwned, format, string::String, vec::Vec};
use core::ops::Range;

/// `scheme://user:password@host:port/path?query#fragment`: all but the path may be absent,
/// which is not the same as empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Address {
    pub scheme: Option<String>,
    pub user: Option<String>,
    pub password: Option<String>,
    pub host: Option<String>,
    pub port: Option<String>,
    pub path: String,
    pub query: Option<String>,
    pub fragment: Option<String>,
}
/// Which part a letter is in, in the order in which they are written.
#[derive(Clone, Copy, PartialEq)]
pub enum Part {
    Scheme,
    User,
    Password,
    Host,
    Port,
    Path,
    Query,
    Fragment,
}

fn may_be(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&byte)
}

impl Address {
    /// None if `text` is none, for a letter that has to be written with a sign or a scheme or
    /// a port that is none.
    pub fn read(text: &str) -> Option<Self> {
        let bytes = text.as_bytes();
        let signs = bytes.iter().enumerate().all(|(n, &b)| b != b'%' || bytes.get(n + 1..n + 3).is_some_and(|two| two.iter().all(u8::is_ascii_hexdigit)));
        if !signs || !bytes.iter().copied().all(may_be) {
            return None;
        }
        let (rest, fragment) = text.split_once('#').map_or((text, None), |two| (two.0, Some(two.1.to_owned())));
        let (rest, query) = rest.split_once('?').map_or((rest, None), |two| (two.0, Some(two.1.to_owned())));
        let mut all = Self { query, fragment, ..Self::default() };
        let mut rest = rest;
        if let Some((scheme, more)) = rest.split_once(':').filter(|two| !two.0.contains('/')) {
            let is_one = scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b));
            if !is_one {
                return None;
            }
            (all.scheme, rest) = (Some(scheme.to_owned()), more);
        }
        if let Some(more) = rest.strip_prefix("//") {
            let end = more.find('/').unwrap_or(more.len());
            let who = &more[..end];
            rest = &more[end..];
            let (person, place) = who.rsplit_once('@').map_or((None, who), |two| (Some(two.0), two.1));
            if let Some(person) = person {
                let (user, password) = person.split_once(':').map_or((person, None), |two| (two.0, Some(two.1.to_owned())));
                (all.user, all.password) = (Some(user.to_owned()), password);
            }
            // The host's own colons are within brackets.
            let after = place.rfind(']').map_or(0, |n| n + 1);
            let (host, port) = place[after..].find(':').map_or((place, None), |n| (&place[..after + n], Some(&place[after + n + 1..])));
            if port.is_some_and(|port| !port.bytes().all(|b| b.is_ascii_digit())) {
                return None;
            }
            (all.host, all.port) = (Some(host.to_owned()), port.filter(|port| !port.is_empty()).map(ToOwned::to_owned));
        }
        all.path = rest.to_owned();
        Some(all)
    }
    /// All of it, and where each of its parts is.
    fn put(&self, mut told: impl FnMut(Part, Range<usize>)) -> String {
        let mut out = String::new();
        let mut add = |out: &mut String, part, before: &str, text: &str, after: &str| {
            out.push_str(before);
            told(part, out.len()..out.len() + text.len());
            out.push_str(text);
            out.push_str(after);
        };
        if let Some(scheme) = &self.scheme {
            add(&mut out, Part::Scheme, "", scheme, ":");
        }
        if self.host.is_some() || self.user.is_some() || self.port.is_some() {
            out.push_str("//");
        }
        if let Some(user) = &self.user {
            add(&mut out, Part::User, "", user, if self.password.is_some() { ":" } else { "@" });
        }
        if let Some(password) = &self.password {
            add(&mut out, Part::Password, "", password, "@");
        }
        if let Some(host) = &self.host {
            add(&mut out, Part::Host, "", host, "");
        }
        if let Some(port) = &self.port {
            add(&mut out, Part::Port, ":", port, "");
        }
        add(&mut out, Part::Path, "", &self.path, "");
        if let Some(query) = &self.query {
            add(&mut out, Part::Query, "?", query, "");
        }
        if let Some(fragment) = &self.fragment {
            add(&mut out, Part::Fragment, "#", fragment, "");
        }
        out
    }
    pub fn written(&self) -> String {
        self.put(|_, _| {})
    }
    /// Where a part is in what `written` says.
    pub fn place(&self, wanted: Part) -> Option<Range<usize>> {
        let mut found = None;
        self.put(|part, range| if part == wanted { found = Some(range) });
        found
    }
    /// What it says from `base` on (RFC 3986, 5.2.2).
    pub fn from(&self, base: &Self) -> Self {
        let mut new = self.clone();
        if new.scheme.is_some() {
            new.path = plain(&new.path);
            return new;
        }
        new.scheme.clone_from(&base.scheme);
        if new.host.is_some() {
            new.path = plain(&new.path);
            return new;
        }
        (new.user, new.password, new.host, new.port) = (base.user.clone(), base.password.clone(), base.host.clone(), base.port.clone());
        if self.path.is_empty() {
            new.path.clone_from(&base.path);
            if new.query.is_none() {
                new.query.clone_from(&base.query);
            }
        } else if self.path.starts_with('/') {
            new.path = plain(&self.path);
        } else {
            let folder = base.path.rfind('/').map_or(if base.host.is_some() { "/" } else { "" }, |n| &base.path[..=n]);
            new.path = plain(&format!("{folder}{}", self.path));
        }
        new
    }
}

/// A path without `.` and `..` (RFC 3986, 5.2.4).
pub fn plain(path: &str) -> String {
    let is_whole = path.starts_with('/');
    let parts: Vec<&str> = path.split('/').skip(is_whole.into()).collect();
    let mut out: Vec<&str> = Vec::new();
    for (n, &part) in parts.iter().enumerate() {
        let is_last = n + 1 == parts.len();
        match part {
            "." | ".." => {
                if part == ".." {
                    out.pop();
                }
                if is_last {
                    out.push("");
                }
            }
            _ => out.push(part),
        }
    }
    let all = out.join("/");
    if is_whole { format!("/{all}") } else { all }
}
/// Signs instead of what `may` does not let through.
pub fn signed(text: &str, may: impl Fn(char) -> bool) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        // No other letters stand in an address as they are.
        if ch.is_ascii() && may(ch) {
            out.push(ch);
        } else {
            for byte in ch.encode_utf8(&mut [0; 4]).bytes() {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    out
}
/// The letters that the signs stand for; None if a sign is none or they are no letters.
pub fn unsigned(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut n = 0;
    while n < bytes.len() {
        if bytes[n] == b'%' {
            let digit = |n: usize| bytes.get(n).and_then(|&b| (b as char).to_digit(16));
            out.push((digit(n + 1)? << 4 | digit(n + 2)?) as u8);
            n += 3;
        } else {
            out.push(bytes[n]);
            n += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use alloc::string::ToString;

    use super::*;

    fn read(text: &str) -> Address {
        Address::read(text).unwrap()
    }

    #[test]
    fn an_address_has_its_parts_and_is_written_as_it_was() {
        let all = read("https://grey:how%20l@[::1]:8080/den/a%2Fb?x=1&y=?#top");
        let some = |text: &str| Some(text.to_string());
        assert_eq!((all.scheme.clone(), all.user.clone(), all.password.clone(), all.host.clone()), (some("https"), some("grey"), some("how%20l"), some("[::1]")));
        assert_eq!((all.port.clone(), all.path.as_str(), all.query.clone(), all.fragment.clone()), (some("8080"), "/den/a%2Fb", some("x=1&y=?"), some("top")));
        for text in ["https://grey:how%20l@[::1]:8080/den/a%2Fb?x=1&y=?#top", "file:///a", "mailto:grey@den", "a/b?", "//host", "?q", "#", "", "x://@h", "x://:@h"] {
            assert_eq!(read(text).written(), text);
        }
        assert_eq!((read("a/b:c").scheme, read("file:///a").host, read("x:/a").host), (None, some(""), None));
        assert_eq!((all.place(Part::Host), all.place(Part::Port), all.place(Part::Fragment), read("a").place(Part::Query)), (Some(21..26), Some(27..31), Some(50..53), None));
        for wrong in ["a b", "a%2", "a%zz", "1x:y", "x://h:p/", "é", "<a>"] {
            assert_eq!(Address::read(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn what_is_said_from_somewhere_else() {
        // The examples of RFC 3986, 5.4.
        let base = read("http://a/b/c/d;p?q");
        for (text, whole) in [
            ("g:h", "g:h"), ("g", "http://a/b/c/g"), ("./g", "http://a/b/c/g"), ("g/", "http://a/b/c/g/"), ("/g", "http://a/g"), ("//g", "http://g"), ("?y", "http://a/b/c/d;p?y"),
            ("g?y", "http://a/b/c/g?y"), ("#s", "http://a/b/c/d;p?q#s"), ("g;x?y#s", "http://a/b/c/g;x?y#s"), ("", "http://a/b/c/d;p?q"), (".", "http://a/b/c/"), ("..", "http://a/b/"),
            ("../g", "http://a/b/g"), ("../..", "http://a/"), ("../../../g", "http://a/g"), ("/./g", "http://a/g"), ("/../g", "http://a/g"), ("g.", "http://a/b/c/g."), ("..g", "http://a/b/c/..g"),
            ("./g/.", "http://a/b/c/g/"), ("g/../h", "http://a/b/c/h"), ("g?y/./x", "http://a/b/c/g?y/./x"),
        ] {
            assert_eq!(read(text).from(&base).written(), whole, "{text}");
        }
        assert_eq!(read("g").from(&read("http://a")).written(), "http://a/g");
    }

    #[test]
    fn signs_stand_for_letters() {
        assert_eq!(signed("a b/é", |c| c != ' '), "a%20b/%C3%A9");
        assert_eq!((unsigned("a%20b/%C3%A9").as_deref(), unsigned("%c3"), unsigned("%4")), (Some("a b/é"), None, None));
    }
}
