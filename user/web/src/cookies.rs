//! Cookies (ADR-0552), as RFC 6265 has them, and stricter where that keeps
//! people from being followed: a cookie is only taken from and given to the site
//! the person looks at, one that came over TLS never goes in the open or the
//! other way, and all are gone when the jar is.
//!
//! Servers are not trusted: what is too long, or for others, is left out.
use alloc::{string::String, vec::Vec};

use crate::http::Address;

/// Of one cookie, name and value; of a site; and of all.
const MOST_BYTES: usize = 4096;
const MOST_OF_SITE: usize = 50;
const MOST: usize = 400;
/// No cookie lives longer, however long it asks to.
const LONGEST: u64 = 400 * 86_400;
/// `scripts/build_public_suffixes.py`: hashes of the rules, sorted.
static SUFFIXES: &[u8] = include_bytes!("suffixes.bin");

fn is_rule(mark: &str, name: &str) -> bool {
    let hash = mark.bytes().chain(name.bytes()).fold(0x811c_9dc5u32, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193));
    let (mut low, mut high) = (0, SUFFIXES.len() / 4);
    while low < high {
        let middle = (low + high) / 2;
        let at = u32::from_le_bytes([0, 1, 2, 3].map(|n| SUFFIXES[middle * 4 + n]));
        match at.cmp(&hash) {
            core::cmp::Ordering::Equal => return true,
            core::cmp::Ordering::Less => low = middle + 1,
            core::cmp::Ordering::Greater => high = middle,
        }
    }
    false
}

/// Whether `host` is a number and not a name.
fn is_number(host: &str) -> bool {
    host.rsplit('.').next().is_some_and(|last| !last.is_empty() && last.bytes().all(|b| b.is_ascii_digit()))
}

/// The part of `host` that somebody has: `example.co.uk` of `a.example.co.uk`.
/// Where anybody can have names, and of a number, it is all of it.
pub fn site(host: &str) -> &str {
    if is_number(host) {
        return host;
    }
    // From the longest name to the shortest: the first rule that fits is the
    // longest. A name no rule knows ends with its last part.
    let mut before = host;
    let mut name = host;
    loop {
        if is_rule("!", name) {
            return name;
        }
        let rest = name.split_once('.').map(|(_, rest)| rest);
        if is_rule("", name) || rest.is_none_or(|rest| is_rule("*.", rest)) {
            return before;
        }
        (before, name) = (name, rest.unwrap_or(""));
    }
}

/// Whether both are the same site, reached the same way.
pub fn same_site(one: &Address, other: &Address) -> bool {
    one.secure == other.secure && site(&one.host) == site(&other.host)
}

/// What another site's page may have a cookie sent with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum With {
    /// Nothing: a link from elsewhere comes without it.
    Strict,
    /// A link, but no form that changes something.
    Lax,
    All,
}

/// How a page is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    /// By the person, or by a page of the same site.
    Own,
    /// A link on another site's page.
    Link,
    /// A form on another site's page that is sent as a body.
    Form,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Cookie {
    name: String,
    value: String,
    /// Whose it is, and whether hosts below that have it too.
    host: String,
    below: bool,
    path: String,
    /// It came over TLS.
    secure: bool,
    /// No script may see it.
    hidden: bool,
    with: With,
    /// In seconds; without, it stays as long as the jar.
    until: Option<u64>,
}

impl Cookie {
    fn is_same(&self, other: &Self) -> bool {
        (&self.name, &self.host, self.below, &self.path, self.secure) == (&other.name, &other.host, other.below, &other.path, other.secure)
    }
    fn is_for(&self, address: &Address) -> bool {
        self.secure == address.secure && (self.host == address.host || self.below && is_below(&address.host, &self.host)) && is_under(&address.path, &self.path)
    }
}

fn is_below(host: &str, domain: &str) -> bool {
    !is_number(host) && host.strip_suffix(domain).is_some_and(|rest| rest.ends_with('.'))
}
fn is_under(path: &str, of: &str) -> bool {
    let path = path.split('?').next().unwrap_or("");
    path.strip_prefix(of).is_some_and(|rest| rest.is_empty() || of.ends_with('/') || rest.starts_with('/'))
}

/// All cookies, the oldest first.
#[derive(Default)]
pub struct Jar(Vec<Cookie>);

impl Jar {
    /// What `address` answered in one `Set-Cookie`, at `now` in seconds. The
    /// caller has seen that it is the site that is looked at.
    pub fn take(&mut self, told: &str, address: &Address, now: u64) {
        if let Some(cookie) = read(told, address, now) {
            self.keep(cookie, now);
        }
    }

    /// The same from a script of the page at `address`, which can neither make
    /// nor change one that is hidden from scripts.
    pub fn take_from_script(&mut self, told: &str, address: &Address, now: u64) {
        let Some(cookie) = read(told, address, now).filter(|cookie| !cookie.hidden) else { return };
        if !self.0.iter().any(|old| old.hidden && old.is_same(&cookie)) {
            self.keep(cookie, now);
        }
    }

    fn keep(&mut self, cookie: Cookie, now: u64) {
        // One that changes keeps its place.
        let at = self.0.iter().position(|old| old.is_same(&cookie));
        match at {
            _ if cookie.until.is_some_and(|until| until <= now) => {
                if let Some(at) = at {
                    self.0.remove(at);
                }
            }
            Some(at) => self.0[at] = cookie,
            None => {
                self.0.retain(|old| old.until.is_none_or(|until| until > now));
                let own = String::from(site(&cookie.host));
                self.0.push(cookie);
                if self.0.iter().filter(|old| site(&old.host) == own).count() > MOST_OF_SITE {
                    self.drop_first(|old| site(&old.host) == own);
                }
                if self.0.len() > MOST {
                    self.drop_first(|_| true);
                }
            }
        }
    }

    fn drop_first(&mut self, which: impl Fn(&Cookie) -> bool) {
        if let Some(at) = self.0.iter().position(which) {
            self.0.remove(at);
        }
    }

    /// What goes with a request for `address`, for its `Cookie`.
    pub fn give(&self, address: &Address, asked: Asked, now: u64) -> Option<String> {
        let may = |with: With| match asked {
            Asked::Own => true,
            Asked::Link => with != With::Strict,
            Asked::Form => with == With::All,
        };
        self.told(address, now, |cookie| may(cookie.with))
    }

    /// What a script of the page at `address` sees.
    pub fn show(&self, address: &Address, now: u64) -> String {
        self.told(address, now, |cookie| !cookie.hidden).unwrap_or_default()
    }

    fn told(&self, address: &Address, now: u64, may: impl Fn(&Cookie) -> bool) -> Option<String> {
        let mut all: Vec<&Cookie> = self.0.iter().filter(|cookie| cookie.is_for(address) && may(cookie) && cookie.until.is_none_or(|until| until > now)).collect();
        // The nearer path first, else the older.
        all.sort_by_key(|cookie| core::cmp::Reverse(cookie.path.len()));
        let mut text = String::new();
        for cookie in all {
            if !text.is_empty() {
                text.push_str("; ");
            }
            if !cookie.name.is_empty() {
                text.push_str(&cookie.name);
                text.push('=');
            }
            text.push_str(&cookie.value);
        }
        (!text.is_empty()).then_some(text)
    }

    /// The sites that keep something here, by their names.
    pub fn sites(&self) -> Vec<&str> {
        let mut all: Vec<&str> = self.0.iter().map(|cookie| site(&cookie.host)).collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    pub fn forget(&mut self) {
        self.0.clear();
    }
}

fn read(told: &str, address: &Address, now: u64) -> Option<Cookie> {
    let mut parts = told.split(';');
    let pair = parts.next()?;
    let (name, value) = pair.split_once('=').unwrap_or(("", pair));
    let (name, value) = (name.trim_matches([' ', '\t']), value.trim_matches([' ', '\t']));
    // A nameless one must not look like another's name.
    if name.is_empty() && (value.is_empty() || value.contains('=')) || name.len() + value.len() > MOST_BYTES || told.bytes().any(|b| b < b' ' && b != b'\t' || b == 0x7f) {
        return None;
    }
    let base = address.path.split('?').next().unwrap_or("/");
    let folder = &base[..base.rfind('/').unwrap_or(0)];
    let mut cookie = Cookie {
        name: name.into(),
        value: value.into(),
        host: address.host.clone(),
        below: false,
        path: if folder.is_empty() { "/" } else { folder }.into(),
        secure: address.secure,
        hidden: false,
        with: With::Lax,
        until: None,
    };
    let (mut lives, mut until, mut secure, mut path) = (None, None, false, false);
    for part in parts {
        let (name, value) = part.split_once('=').unwrap_or((part, ""));
        let (name, value) = (name.trim_matches([' ', '\t']), value.trim_matches([' ', '\t']));
        if name.eq_ignore_ascii_case("domain") {
            let domain = value.strip_prefix('.').unwrap_or(value).to_ascii_lowercase();
            if domain == address.host {
                // Where anybody can have a name it is this host's alone.
                cookie.below = !is_number(&domain) && (domain != site(&domain) || !is_public(&domain));
            } else if domain.is_empty() {
            } else if is_below(&address.host, &domain) && !is_public(&domain) {
                (cookie.host, cookie.below) = (domain, true);
            } else {
                return None;
            }
        } else if name.eq_ignore_ascii_case("path") {
            if value.starts_with('/') {
                (cookie.path, path) = (value.into(), value == "/");
            }
        } else if name.eq_ignore_ascii_case("max-age") {
            let digits = value.strip_prefix('-').unwrap_or(value);
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                lives = Some(if digits.len() < value.len() { 0 } else { digits.parse().unwrap_or(LONGEST) });
            }
        } else if name.eq_ignore_ascii_case("expires") {
            until = date(value).or(until);
        } else if name.eq_ignore_ascii_case("httponly") {
            cookie.hidden = true;
        } else if name.eq_ignore_ascii_case("secure") {
            secure = true;
        } else if name.eq_ignore_ascii_case("samesite") {
            cookie.with = if value.eq_ignore_ascii_case("none") { With::All } else if value.eq_ignore_ascii_case("strict") { With::Strict } else { With::Lax };
        }
    }
    cookie.until = lives.map(|lives| now.saturating_add(lives)).or(until).map(|until| until.min(now.saturating_add(LONGEST)));
    let begins = |start: &str| name.get(..start.len()).is_some_and(|own| own.eq_ignore_ascii_case(start));
    if secure && !address.secure
        || cookie.with == With::All && !secure
        || begins("__Secure-") && !secure
        || begins("__Host-") && (!secure || cookie.below || cookie.host != address.host || !path)
        || name.is_empty() && ["__secure-", "__host-"].iter().any(|start| value.to_ascii_lowercase().starts_with(start))
    {
        return None;
    }
    Some(cookie)
}

/// Whether anybody can have names under this one.
fn is_public(domain: &str) -> bool {
    !is_rule("!", domain) && (is_rule("", domain) || domain.split_once('.').is_none_or(|(_, rest)| is_rule("*.", rest)))
}

/// A date as servers write them, in seconds since 1970, as RFC 6265 5.1.1
/// reads them.
fn date(text: &str) -> Option<u64> {
    let (mut time, mut day, mut month, mut year) = (None, None, None, None);
    for word in text.split(|c: char| c.is_ascii() && !c.is_ascii_alphanumeric() && c != ':').filter(|word| !word.is_empty()) {
        let number = |most: usize| {
            let digits = word.bytes().take_while(u8::is_ascii_digit).count();
            (1..=most).contains(&digits).then(|| word[..digits].parse::<u64>().ok()).flatten().map(|number| (number, digits))
        };
        if time.is_none() && word.contains(':') {
            let mut parts = word.split(':').map(|part| part.parse::<u64>().ok().filter(|_| part.len() <= 2));
            let all = [parts.next()??, parts.next()??, parts.next()??];
            time = (parts.next().is_none() && all[0] < 24 && all[1] < 60 && all[2] < 60).then_some(all);
            time?;
        } else if day.is_none() && let Some((number, 1..=2)) = number(4) {
            day = Some(number);
        } else if month.is_none()
            && let Some(n) = word.get(..3).and_then(|word| ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"].iter().position(|name| word.eq_ignore_ascii_case(name)))
        {
            month = Some(n as u64 + 1);
        } else if year.is_none() && let Some((number, digits @ (2 | 4))) = number(4) {
            year = Some(match (digits, number) {
                (2, 70..) => number + 1900,
                (2, _) => number + 2000,
                _ => number,
            });
        }
    }
    let ([hours, minutes, seconds], day, month, year) = (time?, day?, month?, year?);
    if !(1..=31).contains(&day) || year < 1601 {
        return None;
    }
    // Days since 1 March of the year 0, as if years began there.
    let (shifted, months) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = shifted * 365 + shifted / 4 - shifted / 100 + shifted / 400 + (months * 153 + 2) / 5 + day - 1;
    // Before 1970 is over, whenever it was.
    Some((days.saturating_sub(719_468)) * 86_400 + hours * 3600 + minutes * 60 + seconds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{format, vec};

    fn at(text: &str) -> Address {
        Address::parse(text).unwrap()
    }
    const NOW: u64 = 1_800_000_000;

    #[test]
    fn a_site_is_what_somebody_has() {
        for (host, own) in [
            ("example.com", "example.com"), ("www.a.example.com", "example.com"), ("b.example.co.uk", "example.co.uk"), ("me.github.io", "me.github.io"),
            ("x.me.github.io", "me.github.io"), ("com", "com"), ("co.uk", "co.uk"), ("a.b.nowhere", "b.nowhere"), ("localhost", "localhost"),
            ("10.0.2.2", "10.0.2.2"), ("a.b.c.ck", "b.c.ck"), ("x.www.ck", "www.ck"), ("a.xn--55qx5d.cn", "a.xn--55qx5d.cn"), ("x.bandirma.edu.tr", "bandirma.edu.tr"),
        ] {
            assert_eq!(site(host), own, "{host}");
        }
        assert!(same_site(&at("https://a.example.com/"), &at("https://example.com:8443/x")));
        assert!(!same_site(&at("https://example.com/"), &at("http://example.com/")));
        assert!(!same_site(&at("https://one.github.io/"), &at("https://two.github.io/")));
    }

    #[test]
    fn a_cookie_goes_back_where_it_came_from() {
        let mut jar = Jar::default();
        let from = at("https://www.example.com/shop/list?x=/a/b");
        for told in ["id=1", "all=2; Domain=example.com; Path=/", "deep=3; path=/shop/list", "quoted=\"a b\"; HttpOnly; Secure", " spaced = x "] {
            jar.take(told, &from, NOW);
        }
        let give = |jar: &Jar, to: &str| jar.give(&at(to), Asked::Own, NOW);
        assert_eq!(give(&jar, "https://www.example.com/shop/list").unwrap(), "deep=3; id=1; quoted=\"a b\"; spaced=x; all=2");
        assert_eq!(give(&jar, "https://www.example.com/shop").unwrap(), "id=1; quoted=\"a b\"; spaced=x; all=2");
        for to in ["https://www.example.com/shopping", "https://example.com/", "https://other.example.com/shop/list"] {
            assert_eq!(give(&jar, to).unwrap(), "all=2", "{to}");
        }
        for to in ["http://www.example.com/shop/list", "https://badexample.com/", "https://example.com.evil.net/", "https://example.org/"] {
            assert_eq!(give(&jar, to), None, "{to}");
        }
        assert_eq!(jar.sites(), ["example.com"]);
        // Changed in its place, and taken back.
        jar.take("id=9", &from, NOW);
        jar.take("deep=; path=/shop/list; expires=Thu, 01 Jan 1970 00:00:00 GMT", &from, NOW);
        jar.take("quoted=; Max-Age=0", &from, NOW);
        assert_eq!(give(&jar, "https://www.example.com/shop/list").unwrap(), "id=9; spaced=x; all=2");
        jar.forget();
        assert_eq!((give(&jar, "https://www.example.com/shop/list"), jar.sites()), (None, vec![]));
    }

    #[test]
    fn nobody_sets_a_cookie_for_others() {
        let mut jar = Jar::default();
        for (from, told) in [
            ("https://a.example.com/", "x=1; Domain=other.com"), ("https://a.example.com/", "x=1; Domain=b.a.example.com"), ("https://a.co.uk/", "x=1; Domain=co.uk"),
            ("https://me.github.io/", "x=1; Domain=github.io"), ("https://a.com/", "x=1; Domain=com"), ("https://10.0.2.2/", "x=1; Domain=0.2.2"), ("https://a.b.ck/", "x=1; domain=b.ck"),
            ("http://a.com/", "x=1; Secure"), ("https://a.com/", "x=1; SameSite=None"), ("https://a.com/", "__Secure-x=1"), ("https://a.com/", "__Host-x=1; Secure"),
            ("https://w.a.com/", "__host-x=1; Secure; Path=/; Domain=a.com"), ("https://a.com/", "=__Host-x; Secure; Path=/"), ("https://a.com/", "=a=b"), ("https://a.com/", ""),
            ("https://a.com/", "x=1\x01"), ("https://a.com/", "x=1; Max-Age=-1"),
        ] {
            jar.take(told, &at(from), NOW);
            assert!(jar.0.is_empty(), "{from} {told}: {:?}", jar.0);
        }
        jar.take(&format!("x={}", "a".repeat(MOST_BYTES)), &at("https://a.com/"), NOW);
        assert!(jar.0.is_empty());
        // The host's own name where anybody has names: for itself alone.
        jar.take("x=1; Domain=github.io", &at("https://github.io/"), NOW);
        assert_eq!((jar.give(&at("https://github.io/"), Asked::Own, NOW).unwrap(), jar.give(&at("https://me.github.io/"), Asked::Own, NOW)), ("x=1".into(), None));
        jar.take("__Host-y=2; Secure; Path=/", &at("https://a.com/"), NOW);
        jar.take("=nameless", &at("https://a.com/"), NOW);
        assert_eq!(jar.give(&at("https://a.com/"), Asked::Own, NOW).unwrap(), "__Host-y=2; nameless");
    }

    #[test]
    fn in_the_open_and_over_tls_are_apart() {
        let mut jar = Jar::default();
        jar.take("x=open; Domain=a.com", &at("http://w.a.com/"), NOW);
        jar.take("x=secret; Domain=a.com", &at("https://w.a.com/"), NOW);
        assert_eq!(jar.give(&at("http://a.com/"), Asked::Own, NOW).unwrap(), "x=open");
        assert_eq!(jar.give(&at("https://a.com/"), Asked::Own, NOW).unwrap(), "x=secret");
    }

    #[test]
    fn other_sites_pages_send_little() {
        let mut jar = Jar::default();
        for told in ["plain=1", "strict=2; SameSite=Strict", "all=3; SameSite=None; Secure", "odd=4; SameSite=whatever"] {
            jar.take(told, &at("https://a.com/"), NOW);
        }
        let give = |asked| jar.give(&at("https://a.com/"), asked, NOW).unwrap();
        assert_eq!((give(Asked::Own), give(Asked::Link), give(Asked::Form)), ("plain=1; strict=2; all=3; odd=4".into(), "plain=1; all=3; odd=4".into(), "all=3".into()));
    }

    #[test]
    fn a_cookie_has_its_time() {
        let mut jar = Jar::default();
        jar.take("a=1; Max-Age=10; Expires=Thu, 01 Jan 1970 00:00:00 GMT", &at("https://a.com/"), NOW);
        jar.take("b=1; Max-Age=99999999999999999999999", &at("https://a.com/"), NOW);
        assert_eq!(jar.give(&at("https://a.com/"), Asked::Own, NOW + 9).unwrap(), "a=1; b=1");
        assert_eq!(jar.give(&at("https://a.com/"), Asked::Own, NOW + 10).unwrap(), "b=1");
        assert_eq!(jar.give(&at("https://a.com/"), Asked::Own, NOW + LONGEST), None);
        for (text, seconds) in [
            ("Sun, 06 Nov 1994 08:49:37 GMT", Some(784_111_777)), ("Sunday, 06-Nov-94 08:49:37 GMT", Some(784_111_777)), ("Sun Nov  6 08:49:37 1994", Some(784_111_777)),
            ("Thu, 29 Feb 2024 23:59:59 GMT", Some(1_709_251_199)), ("Fri, 31 Dec 9999 23:59:59 GMT", Some(253_402_300_799)), ("1 Jan 1970 00:00:00", Some(0)),
            ("1 Jan 1960 00:00:00", Some(0)), ("", None), ("6 Nov 1994", None), ("6 Nov 1994 24:00:00", None), ("32 Nov 1994 08:49:37", None), ("ş ı ğ", None),
        ] {
            assert_eq!(date(text), seconds, "{text}");
        }
    }

    #[test]
    fn a_server_cannot_fill_the_jar() {
        let mut jar = Jar::default();
        jar.take("mine=1", &at("https://mine.com/"), NOW);
        for n in 0..200 {
            jar.take(&format!("n{n}=1"), &at(&format!("https://h{n}.greedy.com/")), NOW);
        }
        assert_eq!((jar.0.len(), jar.sites()), (1 + MOST_OF_SITE, vec!["greedy.com", "mine.com"]));
        for n in 0..1000 {
            jar.take("a=1", &at(&format!("https://site{n}.com/")), NOW);
        }
        assert_eq!(jar.0.len(), MOST);
    }

    #[test]
    fn scripts_neither_see_nor_change_what_is_hidden_from_them() {
        let (page, mut jar) = (Address::parse("https://shop.example/a").unwrap(), Jar::default());
        jar.take("id=secret; HttpOnly; Path=/", &page, 5);
        jar.take("theme=dark; Path=/", &page, 5);
        assert_eq!(jar.show(&page, 6), "theme=dark");
        for told in ["id=other; Path=/", "id=; Max-Age=0; Path=/", "new=1; HttpOnly"] {
            jar.take_from_script(told, &page, 6);
        }
        assert_eq!(jar.give(&page, Asked::Own, 6).unwrap(), "id=secret; theme=dark");
        jar.take_from_script("theme=light; Path=/", &page, 6);
        assert_eq!(jar.show(&page, 6), "theme=light");
    }
}
