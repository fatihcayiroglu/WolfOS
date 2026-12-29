//! Files of settings as Windows programs keep them: `[section]`, `key=value`.
//! What is not understood stays as it is.

use alloc::{string::String, vec::Vec};

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || (!a.is_ascii() || !b.is_ascii()) && a.to_lowercase() == b.to_lowercase()
}
fn section(line: &str) -> Option<&str> {
    let line = line.trim_start().strip_prefix('[')?;
    Some(line.split(']').next().unwrap_or(line).trim())
}
fn pair(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    if line.starts_with([';', '[']) {
        return None;
    }
    line.split_once('=').map(|(key, value)| (key.trim_end(), value.trim_start()))
}
/// The lines of a section, as far as they are any.
fn lines<'a>(text: &'a str, name: &'a str) -> impl Iterator<Item = &'a str> {
    let name = name.trim();
    let mut all = text.lines();
    let found = all.any(|line| section(line).is_some_and(|s| same(s, name)));
    all.take_while(move |line| found && section(line).is_none()).filter(|line| !line.trim().is_empty())
}
pub fn sections(text: &str) -> Vec<&str> {
    text.lines().filter_map(section).collect()
}
pub fn keys<'a>(text: &'a str, name: &'a str) -> Vec<&'a str> {
    lines(text, name).filter_map(pair).map(|(key, _)| key).collect()
}
/// Its lines, without remarks.
pub fn all<'a>(text: &'a str, name: &'a str) -> Vec<&'a str> {
    lines(text, name).map(str::trim).filter(|line| !line.starts_with(';')).collect()
}
/// Without the quotes that may be around it.
pub fn value<'a>(text: &'a str, name: &'a str, key: &str) -> Option<&'a str> {
    let key = key.trim();
    let value = lines(text, name).filter_map(pair).find(|(k, _)| same(k, key))?.1;
    let bytes = value.as_bytes();
    let quoted = bytes.len() >= 2 && bytes[0] == bytes[bytes.len() - 1] && matches!(bytes[0], b'"' | b'\'');
    Some(if quoted { &value[1..value.len() - 1] } else { value })
}
/// What `GetPrivateProfileInt` makes of a value: its first digits, or as hex.
pub fn number(value: &str) -> i64 {
    let value = value.trim_start();
    if let Some(hex) = value.strip_prefix("0x").or_else(|| value.strip_prefix("0X")) {
        return hex.chars().map_while(|c| c.to_digit(16)).fold(0i64, |n, d| n.wrapping_mul(16).wrapping_add(d.into()));
    }
    let (minus, digits) = value.strip_prefix('-').map_or((false, value), |rest| (true, rest));
    let n = digits.chars().map_while(|c| c.to_digit(10)).fold(0i64, |n, d| n.wrapping_mul(10).wrapping_add(d.into()));
    if minus { -n } else { n }
}

/// The text with a key changed; without a value it is taken out, and without a
/// key the whole section.
pub fn changed(text: &str, name: &str, key: Option<&str>, value: Option<&str>) -> String {
    let name = name.trim();
    let mut out: Vec<String> = Vec::new();
    // Inside the section; and after its last line that is not empty.
    let (mut inside, mut end, mut done) = (false, None, false);
    for line in text.lines() {
        if let Some(other) = section(line) {
            inside = end.is_none() && same(other, name);
            if inside && key.is_none() {
                end = Some(out.len());
                continue;
            }
        }
        if inside {
            let Some(key) = key else { continue };
            if !done && pair(line).is_some_and(|(k, _)| same(k, key.trim())) {
                done = true;
                let Some(value) = value else { continue };
                out.push(alloc::format!("{}={value}", key.trim()));
                end = Some(out.len());
                continue;
            }
        }
        out.push(line.into());
        if inside && !line.trim().is_empty() {
            end = Some(out.len());
        }
    }
    if let (Some(key), Some(value), false) = (key, value, done) {
        let line = alloc::format!("{}={value}", key.trim());
        match end {
            Some(end) => out.insert(end, line),
            None => {
                out.push(alloc::format!("[{name}]"));
                out.push(line);
            }
        }
    }
    let mut whole = out.join("\r\n");
    if !whole.is_empty() {
        whole += "\r\n";
    }
    whole
}
/// With a section's lines put in place of those it had.
pub fn with_section(text: &str, name: &str, new: &[&str]) -> String {
    let mut out = changed(text, name, None, None);
    out += &alloc::format!("[{}]\r\n", name.trim());
    new.iter().for_each(|line| {
        out += line;
        out += "\r\n";
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "; first\r\n[One]\r\na=1\r\nB = \"two words\" \r\n\r\n[Two]\r\n;x=1\r\nx=0x1F\r\nplain\r\n";

    #[test]
    fn values_are_found() {
        assert_eq!(value(TEXT, "one", "A"), Some("1"));
        assert_eq!(value(TEXT, "One", "b"), Some("two words"));
        assert_eq!((value(TEXT, "One", "x"), value(TEXT, "Three", "a")), (None, None));
        assert_eq!(value(TEXT, "Two", "x").map(number), Some(31));
        assert_eq!((number("-12 apples"), number("none")), (-12, 0));
        assert_eq!((sections(TEXT), keys(TEXT, "One"), all(TEXT, "Two")), (vec!["One", "Two"], vec!["a", "B"], vec!["x=0x1F", "plain"]));
    }

    #[test]
    fn values_are_changed() {
        let new = changed(TEXT, "one", Some("b"), Some("3"));
        assert_eq!(new, TEXT.replace("B = \"two words\" ", "b=3"));
        let new = changed(&new, "One", Some("c"), Some("4"));
        assert!(new.contains("b=3\r\nc=4\r\n\r\n[Two]"), "{new}");
        let new = changed(&new, "One", Some("a"), None);
        assert!(!new.contains("a=1") && new.contains("; first"));
        let new = changed(&new, "New", Some("k"), Some("v"));
        assert!(new.ends_with("plain\r\n[New]\r\nk=v\r\n"));
        let new = changed(&new, "Two", None, None);
        assert_eq!(sections(&new), ["One", "New"]);
        assert_eq!(changed("", "S", Some("k"), Some("v")), "[S]\r\nk=v\r\n");
        assert_eq!(all(&with_section(&new, "One", &["q=1", "r"]), "one"), ["q=1", "r"]);
    }
}
