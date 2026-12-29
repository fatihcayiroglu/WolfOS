//! What kind of file one is, by its name, and which of WolfOS's own programs
//! shows it (ADR-0444).

/// The built-in program that shows files with this name.
pub fn shown_by(name: &str) -> Option<&'static str> {
    match kind(name) {
        "picture" if !ends(name, "gif") => Some("view"),
        "sound" => Some("media"),
        _ => None,
    }
}

fn ends(name: &str, with: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ending)| ending.eq_ignore_ascii_case(with))
}

/// What a listing calls a file with this name: a short word of at most
/// `KIND` letters.
pub fn kind(name: &str) -> &'static str {
    const KINDS: [(&str, &[&str]); 5] = [
        ("picture", &["bmp", "png", "jpg", "jpeg", "gif"]),
        ("sound", &["wav", "flac", "mp3"]),
        ("program", &["elf"]),
        ("package", &["wpkg"]),
        ("text", &["txt", "md", "conf", "log", "c", "h", "rs", "py", "toml", "json", "csv"]),
    ];
    KINDS.iter().find(|(_, endings)| endings.iter().any(|ending| ends(name, ending))).map_or("file", |&(kind, _)| kind)
}

pub const KIND: usize = 7;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_tells_the_kind() {
        for (name, is, by) in [
            ("a.png", "picture", Some("view")), ("A.JPEG", "picture", Some("view")), ("x.gif", "picture", None), ("t.wav", "sound", Some("media")), ("t.FLAC", "sound", Some("media")), ("a.b.mp3", "sound", Some("media")),
            ("hello.elf", "program", None), ("notes.txt", "text", None), ("png", "file", None), ("a.png.bak", "file", None), ("", "file", None),
        ] {
            assert_eq!((kind(name), shown_by(name)), (is, by), "{name}");
            assert!(kind(name).len() <= KIND);
        }
    }
}
