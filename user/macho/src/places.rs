//! Where the libraries are that a program brings along (ADR-0580).

use alloc::{format, string::String, vec, vec::Vec};

/// Those every Mac has. Here they are one, WolfDarwin's own.
pub fn is_system(name: &str) -> bool {
    ["/usr/lib/", "/System/Library/"].iter().any(|own| name.starts_with(own))
}

pub fn folder(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some(("", _)) => "/",
        Some((folder, _)) => folder,
        None => ".",
    }
}

/// A path without what leads nowhere: `.`, steps back, doubled strokes and one at the end.
pub fn plain(path: &str) -> String {
    let mut all: Vec<&str> = Vec::new();
    for one in path.split('/').filter(|one| !matches!(*one, "" | ".")) {
        match all.last() {
            _ if one != ".." => all.push(one),
            Some(&last) if last != ".." => {
                all.pop();
            }
            // Above the first folder is that again; of others nothing is known.
            None if path.starts_with('/') => {}
            _ => all.push(one),
        }
    }
    format!("{}{}", if path.starts_with('/') { "/" } else { "" }, all.join("/"))
}

/// The folder of the application, framework or bundle that has the code at `path`; None if
/// it is a file for itself.
pub fn whole(path: &str) -> Option<&str> {
    let within = folder(path);
    if let Some(whole) = within.strip_suffix("/Contents/MacOS") {
        return Some(whole);
    }
    let framework = |folder: &str| folder.ends_with(".framework");
    match within.rsplit_once("/Versions/") {
        Some((whole, version)) if framework(whole) && !version.contains('/') => Some(whole),
        _ => framework(within).then_some(within),
    }
}

/// `path` with its first word said as a folder: the program's, or that of who asks.
fn said(path: &str, program: &str, asks: &str) -> String {
    let with = |folder: &str, rest: &str| format!("{}/{}", folder.trim_end_matches('/'), rest.trim_start_matches('/'));
    for (word, folder) in [("@executable_path", program), ("@loader_path", asks)] {
        if let Some(rest) = path.strip_prefix(word).filter(|rest| rest.is_empty() || rest.starts_with('/')) {
            return with(folder, rest);
        }
    }
    path.into()
}

/// Where a library called `name` may be, the likeliest first. `program` is the program's
/// folder and `asks` that of who asks. `places` are where to look, each with the folder of
/// who says so: who asks, who loaded that one, and so on to the program.
pub fn all(name: &str, program: &str, asks: &str, places: &[(String, String)]) -> Vec<String> {
    if let Some(rest) = name.strip_prefix("@rpath/") {
        return places.iter().map(|(from, place)| format!("{}/{rest}", said(place, program, from).trim_end_matches('/'))).collect();
    }
    let path = said(name, program, asks);
    let last = path.rsplit('/').next().unwrap_or("");
    let common = format!("/usr/local/lib/{last}");
    // One said by a word is there or nowhere.
    if name.starts_with('@') || path == common || last.is_empty() { vec![path] } else { vec![path, common] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libraries_are_looked_for_where_a_mac_would() {
        let places: Vec<(String, String)> =
            [("/A.app/Contents/Frameworks/B.framework", "@loader_path/../"), ("/A.app/Contents/MacOS", "@executable_path/../Frameworks"), ("/x", "/opt/lib/")].map(|(a, b)| (a.into(), b.into())).into();
        let all = |name| all(name, "/A.app/Contents/MacOS", "/A.app/Contents/Frameworks/B.framework", &places);
        assert_eq!(all("@rpath/C.dylib"), ["/A.app/Contents/Frameworks/B.framework/../C.dylib", "/A.app/Contents/MacOS/../Frameworks/C.dylib", "/opt/lib/C.dylib"]);
        assert_eq!(all("@executable_path/c/d.dylib"), ["/A.app/Contents/MacOS/c/d.dylib"]);
        assert_eq!(all("@loader_path/d.dylib"), ["/A.app/Contents/Frameworks/B.framework/d.dylib"]);
        assert_eq!(all("@loader_pathological"), ["@loader_pathological"]);
        assert_eq!(all("/opt/x/libz.dylib"), ["/opt/x/libz.dylib", "/usr/local/lib/libz.dylib"]);
        assert_eq!(all("libz.dylib"), ["libz.dylib", "/usr/local/lib/libz.dylib"]);
        assert_eq!([folder("/a/b"), folder("/a"), folder("a")], ["/a", "/", "."]);
        let of = [
            ("/A.app/Contents/MacOS/a", Some("/A.app")), ("/F/B.framework/Versions/A/B", Some("/F/B.framework")), ("/F/B.framework/B", Some("/F/B.framework")),
            ("/F/B.framework/Versions/A/Libraries/c", None), ("/F/libb.dylib", None), ("b", None),
        ];
        of.iter().for_each(|(path, whose)| assert_eq!(whole(path), *whose, "{path}"));
        for (path, is) in [("/a//b/./c/", "/a/b/c"), ("/a/../../b", "/b"), ("a/../../b/..", ".."), ("/", "/"), ("a", "a"), ("", "")] {
            assert_eq!(plain(path), is, "{path}");
        }
        assert!(is_system("/usr/lib/libz.1.dylib") && is_system("/System/Library/Frameworks/AppKit.framework/AppKit") && !is_system("/usr/local/lib/a") && !is_system("@rpath/usr/lib/a"));
    }
}
