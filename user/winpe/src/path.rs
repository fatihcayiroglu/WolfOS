//! Paths of Windows as text: nothing here looks at a disk.

use alloc::{string::String, vec::Vec};

fn is_drive(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}
/// How long the root is: `C:\`, `C:`, `\\server\share`, `\`, or nothing.
pub fn root(path: &str) -> usize {
    if let Some(rest) = path.strip_prefix("\\\\") {
        let mut ends = rest.match_indices('\\').map(|(n, _)| n + 2);
        let _ = ends.next();
        return ends.next().unwrap_or(path.len());
    }
    if is_drive(path) {
        return if path[2..].starts_with('\\') { 3 } else { 2 };
    }
    usize::from(path.starts_with('\\'))
}
pub fn is_root(path: &str) -> bool {
    path == "\\" || is_drive(path) && path.len() == 3 && path.ends_with('\\') || path.starts_with("\\\\") && path.len() > 2 && !path.ends_with('\\') && root(path) == path.len()
}
pub fn is_relative(path: &str) -> bool {
    !path.starts_with('\\') && !is_drive(path)
}
/// Where the last name begins.
pub fn file_name(path: &str) -> usize {
    path.char_indices().rfind(|&(n, c)| matches!(c, '\\' | '/' | ':') && n + 1 < path.len()).map_or(0, |(n, _)| n + 1)
}
/// Where `.txt` begins, or the end.
pub fn extension(path: &str) -> usize {
    let name = file_name(path);
    path[name..].rfind('.').filter(|&n| !path[name + n..].contains(' ')).map_or(path.len(), |n| name + n)
}
/// The folder a path is in: as long as this much of it.
pub fn folder(path: &str) -> usize {
    let root = root(path);
    match path[root..].rfind('\\') {
        Some(n) => root + n,
        None => root.min(path.len()),
    }
}
/// `.` and `..` followed out.
pub fn canonical(path: &str) -> String {
    let root = root(path);
    let mut parts: Vec<&str> = Vec::new();
    for part in path[root..].split('\\') {
        match part {
            "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let mut out = String::from(&path[..root]);
    out += &parts.join("\\");
    if out.is_empty() { "\\".into() } else if is_drive(&out) && out.len() == 2 { out + "\\" } else { out }
}
pub fn joined(folder: &str, more: &str) -> String {
    if !is_relative(more) && !more.starts_with('\\') || more.starts_with("\\\\") {
        return canonical(more);
    }
    // From the root of the same drive.
    let folder = if more.starts_with('\\') { &folder[..root(folder)] } else { folder };
    let more = more.trim_start_matches('\\');
    if folder.is_empty() || more.is_empty() {
        return canonical(if folder.is_empty() { more } else { folder });
    }
    let mut out = String::from(folder);
    if !out.ends_with('\\') {
        out.push('\\');
    }
    canonical(&(out + more))
}
fn same(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}
/// `*` and `?`; several patterns with `;` between them.
pub fn matches(name: &str, patterns: &str) -> bool {
    fn one(name: &[char], pattern: &[char]) -> bool {
        let (mut n, mut p) = (0, 0);
        // The last `*`, and what it has taken until now.
        let mut star: Option<(usize, usize)> = None;
        while n < name.len() {
            match pattern.get(p) {
                Some('*') => {
                    star = Some((p, n));
                    p += 1;
                }
                Some(&c) if c == '?' || same(c, name[n]) => {
                    n += 1;
                    p += 1;
                }
                _ => match &mut star {
                    Some((at, taken)) => {
                        *taken += 1;
                        (p, n) = (*at + 1, *taken);
                    }
                    None => return false,
                },
            }
        }
        pattern[p..].iter().all(|&c| c == '*')
    }
    let name: Vec<char> = name.chars().collect();
    patterns.split(';').any(|pattern| {
        let pattern: Vec<char> = pattern.trim_start().chars().collect();
        // `*.*` is everything, with a dot or not.
        pattern == ['*', '.', '*'] || one(&name, &pattern)
    })
}
/// The folders two paths have in common, as a length of the first.
pub fn common(a: &str, b: &str) -> usize {
    let mut end = 0;
    let (mut left, mut right) = (a.char_indices(), b.char_indices());
    loop {
        match (left.next(), right.next()) {
            (Some((n, x)), Some((_, y))) if same(x, y) => {
                if x == '\\' {
                    end = n;
                }
            }
            (None, None) => return whole(a, a.len()),
            (None, Some((_, '\\'))) => return whole(a, a.len()),
            (Some((n, '\\')), None) => return whole(a, n),
            _ => return whole(a, end),
        }
    }
}
/// `C:` alone is no folder: `C:\` is.
fn whole(path: &str, end: usize) -> usize {
    if end == 2 && is_drive(path) && path.len() > 2 { 3 } else { end }
}
/// How to come from a folder to a path: `..\..\other`. None between drives.
pub fn relative(from: &str, to: &str) -> Option<String> {
    let shared = common(from, to);
    if shared == 0 {
        return None;
    }
    let up = from[shared..].split('\\').filter(|p| !p.is_empty()).count();
    let mut out: Vec<&str> = Vec::from_iter((0..up).map(|_| ".."));
    if up == 0 {
        out.push(".");
    }
    // Letters may be longer in the other spelling, so by its own parts.
    let skip = from[..shared].split('\\').filter(|p| !p.is_empty()).count();
    out.extend(to.split('\\').filter(|p| !p.is_empty()).skip(skip));
    Some(out.join("\\"))
}
/// No longer than `most` characters: `C:\one\...\file.txt`.
pub fn compact(path: &str, most: usize) -> String {
    let count = |s: &str| s.chars().count();
    if count(path) <= most {
        return path.into();
    }
    let name = &path[file_name(path)..];
    let short = |text: &str, most: usize| -> String {
        if count(text) <= most { text.into() } else { text.chars().take(most.saturating_sub(3)).chain("...".chars().take(most)).collect() }
    };
    if name.len() == path.len() || most < 8 {
        return short(name, most);
    }
    let tail = count(name) + 1;
    if tail + 3 > most {
        return String::from("...\\") + &short(name, most - 4);
    }
    path.chars().take(most - tail - 3).chain("...\\".chars()).chain(name.chars()).collect()
}
pub fn unquoted(path: &str) -> &str {
    path.strip_prefix('"').and_then(|p| p.strip_suffix('"')).unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_of_a_path() {
        for (path, roots, folders, names, ends) in [
            ("C:\\a\\b.txt", 3, 4, 5, 6),
            ("C:\\b", 3, 3, 3, 4),
            ("C:b", 2, 2, 2, 3),
            ("a\\b.c d", 0, 1, 2, 7),
            ("\\\\s\\share\\x\\y", 9, 11, 12, 13),
            ("b.tar.gz", 0, 0, 0, 5),
            ("", 0, 0, 0, 0),
        ] {
            assert_eq!((root(path), folder(path), file_name(path), extension(path)), (roots, folders, names, ends), "{path}");
        }
        assert!(is_root("C:\\") && is_root("\\") && is_root("\\\\s\\share") && !is_root("C:") && !is_root("C:\\a"));
        assert!(is_relative("a") && !is_relative("C:a") && !is_relative("\\a"));
    }

    #[test]
    fn paths_are_put_together() {
        for (folder, more, out) in [
            ("C:\\a", "b", "C:\\a\\b"),
            ("C:\\a\\", "..\\b", "C:\\b"),
            ("C:\\a", "\\b", "C:\\b"),
            ("C:\\a", "Z:\\b", "Z:\\b"),
            ("C:\\", "..\\..", "C:\\"),
            ("", "b", "b"),
            ("a", "", "a"),
        ] {
            assert_eq!(joined(folder, more), out, "{folder} {more}");
        }
        assert_eq!(canonical("C:\\a\\.\\b\\..\\c"), "C:\\a\\c");
        assert_eq!(canonical(""), "\\");
    }

    #[test]
    fn names_match_patterns() {
        for (name, pattern, fine) in [
            ("a.txt", "*.txt", true),
            ("A.TXT", "*.txt", true),
            ("a.txt.bak", "*.txt", false),
            ("notes", "*.*", true),
            ("ab", "?b", true),
            ("b", "?b", false),
            ("x.c", "*.h; *.c", true),
            ("abcabd", "*abd", true),
            ("", "*", true),
            ("a", "", false),
        ] {
            assert_eq!(matches(name, pattern), fine, "{name} {pattern}");
        }
    }

    #[test]
    fn between_two_paths() {
        assert_eq!(common("C:\\a\\b", "c:\\A\\c"), 4);
        assert_eq!(common("C:\\a", "C:\\b"), 3);
        assert_eq!(common("C:\\a", "D:\\a"), 0);
        assert_eq!(common("C:\\ab", "C:\\a"), 3);
        assert_eq!(relative("C:\\a\\b", "C:\\a\\c\\d.txt").as_deref(), Some("..\\c\\d.txt"));
        assert_eq!(relative("C:\\a", "C:\\a\\d.txt").as_deref(), Some(".\\d.txt"));
        assert_eq!(relative("C:\\a", "Z:\\d.txt"), None);
    }

    #[test]
    fn long_paths_get_dots() {
        let path = "C:\\one\\two\\three\\file.txt";
        assert_eq!(compact(path, 40), path);
        assert_eq!(compact(path, 20), "C:\\one\\t...\\file.txt");
        for most in 0..30 {
            assert!(compact(path, most).chars().count() <= most, "{most}: {}", compact(path, most));
        }
        assert_eq!(unquoted("\"a b\""), "a b");
    }
}
