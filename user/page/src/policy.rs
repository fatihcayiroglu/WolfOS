//! What a site says its own pages may run and ask for
//! (`Content-Security-Policy`), whether what came is what was meant
//! (`integrity`), and what pages may learn from other sites.
use alloc::string::String;
use alloc::vec::Vec;

use sha2::{Digest, Sha256, Sha384, Sha512};

use crate::data;

/// The scheme, host and port of an address; empty for one that is not of the web.
pub fn origin(address: &str) -> &str {
    let Some(rest) = address.strip_prefix("https://").or_else(|| address.strip_prefix("http://")) else { return "" };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    &address[..address.len() - rest.len() + end]
}

fn hash(kind: &str, bytes: &[u8]) -> Option<Vec<u8>> {
    Some(match kind {
        "sha256" => Sha256::digest(bytes).to_vec(),
        "sha384" => Sha384::digest(bytes).to_vec(),
        "sha512" => Sha512::digest(bytes).to_vec(),
        _ => return None,
    })
}

/// Whether `bytes` are what `integrity` says; so if it says nothing known.
pub fn is_whole(integrity: &str, bytes: &[u8]) -> bool {
    let known = |word: &str| {
        let (kind, sum) = word.split('?').next()?.split_once('-')?;
        Some((kind.to_ascii_lowercase(), data::sixty_four(sum.as_bytes())?)).filter(|(kind, _)| matches!(&**kind, "sha256" | "sha384" | "sha512"))
    };
    let all: Vec<(String, Vec<u8>)> = integrity.split_ascii_whitespace().filter_map(known).collect();
    // Only the strongest counts.
    let Some(best) = all.iter().map(|(kind, _)| kind.clone()).max() else { return true };
    all.iter().any(|(kind, sum)| *kind == best && hash(kind, bytes).as_ref() == Some(sum))
}

/// Whether a page of `own` may read what another site answered with this
/// `Access-Control-Allow-Origin`. No request there carries cookies.
pub fn may_read(own: &str, told: Option<&str>) -> bool {
    told.map(str::trim).is_some_and(|told| told == "*" || !own.is_empty() && told == own)
}

/// Whether any page could always send this to another site, with a form or
/// picture. Everything else has to be allowed by the site first.
pub fn is_simple(method: &str, headers: &[(String, String)]) -> bool {
    matches!(method, "GET" | "HEAD" | "POST") && headers.iter().all(|(name, value)| match &*name.to_ascii_lowercase() {
        "accept" | "accept-language" | "content-language" => value.len() <= 128,
        "content-type" => matches!(&*value.split(';').next().unwrap_or("").trim().to_ascii_lowercase(), "application/x-www-form-urlencoded" | "multipart/form-data" | "text/plain"),
        _ => false,
    })
}

/// Whether what a site allows, in `Access-Control-Allow-Methods` and
/// `-Headers`, is enough for a request that is not simple.
pub fn is_allowed(method: &str, headers: &[(String, String)], methods: &str, names: &str) -> bool {
    let has = |list: &str, wanted: &str| list.split(',').map(str::trim).any(|one| one == "*" || one.eq_ignore_ascii_case(wanted));
    (matches!(method, "GET" | "HEAD" | "POST") || has(methods, method))
        && headers.iter().all(|(name, value)| is_simple("GET", &[(name.clone(), value.clone())]) || (has(names, name) && (!name.eq_ignore_ascii_case("authorization") || names.split(',').any(|one| one.trim().eq_ignore_ascii_case(name)))))
}

/// Headers a script may set: none that says who asks, or how the connection
/// is used.
pub fn may_set(name: &str, value: &str) -> bool {
    let small = name.to_ascii_lowercase();
    !small.is_empty() && small.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        && value.bytes().all(|b| b >= b' ' && b != 0x7f || b == b'\t')
        && !small.starts_with("proxy-") && !small.starts_with("sec-") && !small.starts_with("access-control-")
        && !matches!(&*small, "accept-charset" | "accept-encoding" | "connection" | "content-length" | "cookie" | "cookie2" | "date" | "dnt" | "expect" | "host" | "keep-alive" | "origin" | "referer"
            | "set-cookie" | "te" | "trailer" | "transfer-encoding" | "upgrade" | "user-agent" | "via")
}

/// All policies a page came with; each has to allow a thing.
#[derive(Clone, Debug, Default)]
pub struct Policy(Vec<Vec<(String, Vec<String>)>>);

type Sources<'a> = Option<&'a [String]>;

impl Policy {
    /// One `Content-Security-Policy`, which may be several.
    pub fn add(&mut self, told: &str) {
        for one in told.split(',') {
            let mut rules: Vec<(String, Vec<String>)> = Vec::new();
            for rule in one.split(';') {
                let mut words = rule.split_ascii_whitespace();
                let Some(name) = words.next().map(str::to_ascii_lowercase) else { continue };
                // The first of a name counts.
                if !rules.iter().any(|(known, _)| *known == name) {
                    rules.push((name, words.map(String::from).collect()));
                }
            }
            if !rules.is_empty() {
                self.0.push(rules);
            }
        }
    }

    /// What each says of the first of these names that it knows.
    fn each<'a>(&'a self, names: &'a [&str]) -> impl Iterator<Item = Sources<'a>> {
        self.0.iter().map(move |rules| names.iter().find_map(|name| rules.iter().find(|(known, _)| known == name)).map(|(_, sources)| &**sources))
    }

    /// Whether scripts are run at all.
    pub fn runs(&self) -> bool {
        self.0.iter().flatten().all(|(name, words)| name != "sandbox" || words.iter().any(|word| word.eq_ignore_ascii_case("allow-scripts")))
    }

    /// A script that is in the page.
    pub fn runs_inline(&self, nonce: &str, text: &str) -> bool {
        self.each(&["script-src-elem", "script-src", "default-src"]).all(|sources| sources.is_none_or(|sources| plain(sources) || has_nonce(sources, nonce) || sources.iter().any(|source| {
            let source = source.trim_matches('\'');
            source.split_once('-').is_some_and(|(kind, sum)| hash(&kind.to_ascii_lowercase(), text.as_bytes()).is_some_and(|is| data::sixty_four(sum.as_bytes()) == Some(is)))
        })))
    }

    /// What an attribute like `onclick` says.
    pub fn runs_attributes(&self) -> bool {
        self.each(&["script-src-attr", "script-src", "default-src"]).all(|sources| sources.is_none_or(plain))
    }

    /// A script from elsewhere, that a script put into the page or the page has.
    pub fn runs_from(&self, page: &str, to: &str, nonce: &str, by_script: bool) -> bool {
        self.each(&["script-src-elem", "script-src", "default-src"]).all(|sources| sources.is_none_or(|sources| {
            if sources.iter().any(|source| source.eq_ignore_ascii_case("'strict-dynamic'")) {
                return by_script || has_nonce(sources, nonce);
            }
            has_nonce(sources, nonce) || fits(sources, page, to)
        }))
    }

    /// What scripts ask for.
    pub fn connects(&self, page: &str, to: &str) -> bool {
        self.each(&["connect-src", "default-src"]).all(|sources| sources.is_none_or(|sources| fits(sources, page, to)))
    }
}

fn has_nonce(sources: &[String], nonce: &str) -> bool {
    !nonce.is_empty() && sources.iter().any(|source| source.strip_prefix("'nonce-").and_then(|source| source.strip_suffix('\'')) == Some(nonce))
}

/// `'unsafe-inline'`, which counts only where nothing better is said.
fn plain(sources: &[String]) -> bool {
    let has = |start: &str| sources.iter().any(|source| source.get(..start.len()).is_some_and(|own| own.eq_ignore_ascii_case(start)));
    has("'unsafe-inline'") && !["'nonce-", "'sha256-", "'sha384-", "'sha512-", "'strict-dynamic'"].into_iter().any(has)
}

/// Scheme, host and port; the port as it is if none is told.
fn split(origin: &str) -> Option<(&str, &str, &str)> {
    let (scheme, rest) = origin.split_once("://")?;
    let (host, port) = rest.split_once(':').unwrap_or((rest, if scheme == "https" { "443" } else { "80" }));
    Some((scheme, host, port))
}

fn fits(sources: &[String], page: &str, to: &str) -> bool {
    let Some((scheme, host, port)) = split(origin(to)) else { return false };
    sources.iter().any(|source| {
        let source = source.to_ascii_lowercase();
        if source == "*" {
            return true;
        }
        if source == "'self'" {
            // The same over TLS too.
            return split(origin(page)).is_some_and(|(own, own_host, own_port)| own_host == host && (own == scheme && own_port == port || own == "http" && scheme == "https" && own_port == "80" && port == "443"));
        }
        if let Some(only) = source.strip_suffix(':') {
            return only == scheme || only == "http" && scheme == "https";
        }
        if source.starts_with('\'') {
            return false;
        }
        let (wanted, rest) = source.split_once("://").map_or((split(origin(page)).map_or("https", |(own, ..)| own), &*source), |(scheme, rest)| (scheme, rest));
        let (place, path) = rest.find('/').map_or((rest, ""), |at| rest.split_at(at));
        let (named, wanted_port) = place.split_once(':').unwrap_or((place, ""));
        let host_fits = named.strip_prefix("*.").map_or(named == host, |below| host.strip_suffix(below).is_some_and(|rest| rest.ends_with('.')));
        let port_fits = wanted_port == "*" || wanted_port == port || wanted_port.is_empty() && port == if scheme == "https" { "443" } else { "80" };
        let own_path = to[origin(to).len()..].split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
        let path_fits = path.is_empty() || if path.ends_with('/') { own_path.starts_with(path) } else { own_path == path };
        (wanted == scheme || wanted == "http" && scheme == "https") && host_fits && port_fits && path_fits
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "https://a.example/x/y";

    fn policy(text: &str) -> Policy {
        let mut policy = Policy::default();
        policy.add(text);
        policy
    }

    #[test]
    fn what_a_site_says_may_run() {
        let none = Policy::default();
        assert!(none.runs() && none.runs_inline("", "x") && none.runs_attributes() && none.runs_from(PAGE, "https://b.example/", "", false) && none.connects(PAGE, "http://b.example/"));
        let from = |rule: &str, to: &str| policy(rule).runs_from(PAGE, to, "", false);
        for (rule, to, wanted) in [
            ("script-src 'self'", "https://a.example/s.js", true), ("script-src 'self'", "https://b.example/s.js", false), ("script-src 'self'", "https://a.example:8443/s.js", false), ("default-src 'none'", "https://a.example/s.js", false),
            ("default-src 'none'; script-src *.cdn.example", "https://x.cdn.example/s", true), ("script-src *.cdn.example", "https://cdn.example/s", false), ("script-src cdn.example/lib/", "https://cdn.example/lib/a.js?1", true),
            ("script-src cdn.example/lib/", "https://cdn.example/other", false), ("script-src https:", "https://q.example/", true), ("script-src https:", "http://q.example/", false), ("script-src *, script-src 'self'", "https://q.example/", false),
            ("img-src 'none'", "https://q.example/", true), ("script-src http://q.example", "https://q.example/a", true), ("script-src q.example:*", "https://q.example:99/a", true), ("script-src evil.example", "https://notevil.example/", false),
        ] {
            assert_eq!(from(rule, to), wanted, "{rule} {to}");
        }
        assert!(!policy("script-src 'self'").runs_inline("", "x") && policy("script-src 'unsafe-inline'").runs_inline("", "x") && policy("script-src 'unsafe-inline'").runs_attributes());
        let strict = policy("script-src 'nonce-abc' 'strict-dynamic' 'unsafe-inline' https:");
        assert!(strict.runs_inline("abc", "x") && !strict.runs_inline("", "x") && !strict.runs_attributes() && strict.runs_from(PAGE, "https://b.example/", "", true) && !strict.runs_from(PAGE, "https://b.example/", "", false));
        // Of "alert('Hello, world.');", as the standard has it.
        assert!(policy("script-src 'sha256-qznLcsROx4GACP2dm0UCKCzCG+HiZ1guq6ZZDob/Tng='").runs_inline("", "alert('Hello, world.');"));
        assert!(!policy("sandbox allow-forms").runs() && policy("sandbox allow-scripts").runs() && !policy("connect-src 'self'").connects(PAGE, "https://b.example/"));
    }

    #[test]
    fn what_is_asked_of_other_sites() {
        let headers = |all: &[(&str, &str)]| -> Vec<(String, String)> { all.iter().map(|(name, value)| ((*name).into(), (*value).into())).collect() };
        assert!(is_simple("POST", &headers(&[("Content-Type", "text/plain;charset=UTF-8")])) && !is_simple("PUT", &[]) && !is_simple("POST", &headers(&[("content-type", "application/json")])) && !is_simple("GET", &headers(&[("x-a", "1")])));
        assert!(is_allowed("PUT", &headers(&[("x-a", "1")]), "GET, PUT", "X-A, X-B") && !is_allowed("PUT", &[], "GET", "") && !is_allowed("GET", &headers(&[("authorization", "x")]), "", "*"));
        assert!(may_read("https://a.example", Some("https://a.example")) && may_read("", Some("*")) && !may_read("", Some("")) && !may_read("https://a.example", None) && !may_read("https://a.example", Some("https://a.example.evil")));
        assert!(may_set("X-Own", "a b") && !may_set("Cookie", "a") && !may_set("x-a", "1\r\nHost: b") && !may_set("Sec-Fetch-Site", "none") && !may_set("a b", ""));
        assert_eq!([origin("https://a.example:8/x?y"), origin("http://b"), origin("file:x"), origin("https://c#d")], ["https://a.example:8", "http://b", "", "https://c"]);
        assert!(is_whole("sha256-ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=", b"abc") && !is_whole("sha256-ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=", b"abd") && is_whole("md5-x", b""));
        assert!(!is_whole("sha256-ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0= sha512-AAAA", b"abc"));
    }
}
