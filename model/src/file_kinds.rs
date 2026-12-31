//! What kind of file one is, by its name, and which of WolfOS's own programs
//! shows it, or runs it (ADR-0444).

/// The built-in program that shows files with this name, or runs them.
pub fn shown_by(name: &str) -> Option<&'static str> {
    match kind(name) {
        "picture" if !ends(name, "gif") => Some("view"),
        "sound" => Some("media"),
        "page" => Some("browse"),
        // One for 32-bit Windows it gives to `win32` (ADR-0545).
        _ if ends(name, "exe") => Some("win"),
        // It asks whether to install it (ADR-0569).
        "package" if ends(name, "wpkg") => Some("store"),
        // And so does this one, of Debian's (ADR-0571).
        "package" => Some("linux"),
        _ => None,
    }
}

/// Where the program of an application for macOS is in the folder that is the
/// application (ADR-0569): with this in it, a folder of that name is opened as one.
pub fn application(folder: &str) -> Option<(&'static str, &'static str)> {
    ends(folder, "app").then_some(("mac", "Contents/MacOS"))
}

/// Where a program that the menu starts is from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum From {
    /// It came with WolfOS.
    Own,
    /// In /apps.
    File,
    /// WolfLinux has it, and says itself what it is (ADR-0572).
    Linux,
}

/// How many of a file's first bytes `run_by` wants.
pub const BEGIN: usize = 20;

/// The program that runs a program for another system (ADR-0541, ADR-0544).
/// Those have no ending: a name with one that `kind` knows is not asked about,
/// and a WolfOS program is an ELF file too, but ends in `.elf`.
pub fn run_by(name: &str, begin: &[u8]) -> Option<&'static str> {
    if kind(name) != "file" {
        return None;
    }
    match begin.get(..BEGIN)? {
        // 64 bits, little endian, version 1; a program, placed anywhere or not; x86-64.
        [0x7f, b'E', b'L', b'F', 2, 1, 1, _, _, _, _, _, _, _, _, _, 2 | 3, 0, 62, 0] => Some("linux"),
        // 64 bits, x86-64, any processor of that kind; a program.
        [0xcf, 0xfa, 0xed, 0xfe, 7, 0, 0, 1, _, _, _, _, 2, 0, 0, 0, ..] => Some("mac"),
        // One for several processors, most significant byte first; Java's files begin
        // the same, and then with their version, which is 45 or more.
        [0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 1..=30, ..] => Some("mac"),
        _ => None,
    }
}

fn ends(name: &str, with: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ending)| ending.eq_ignore_ascii_case(with))
}

/// What a listing calls a file with this name: a short word of at most
/// `KIND` letters.
pub fn kind(name: &str) -> &'static str {
    const KINDS: [(&str, &[&str]); 6] = [
        ("picture", &["bmp", "png", "jpg", "jpeg", "gif"]),
        ("sound", &["wav", "flac", "mp3"]),
        ("program", &["elf", "exe"]),
        ("package", &["wpkg", "deb", "rpm"]),
        ("page", &["html", "htm", "xhtml"]),
        ("text", &["txt", "md", "conf", "log", "c", "h", "rs", "py", "toml", "json", "csv"]),
    ];
    KINDS.iter().find(|(_, endings)| endings.iter().any(|ending| ends(name, ending))).map_or("file", |&(kind, _)| kind)
}

pub const KIND: usize = 7;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_bytes_tell_what_runs_a_program_without_an_ending() {
        let mut elf = [0; BEGIN];
        elf[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        elf[16..].copy_from_slice(&[3, 0, 62, 0]);
        let mut mac = [0; 64];
        mac[..8].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe, 7, 0, 0, 1]);
        mac[12] = 2;
        assert_eq!([run_by("rg", &elf), run_by("jq-1.7", &elf), run_by("rg", &mac)], [Some("linux"), Some("linux"), Some("mac")]);
        let both = |count| [&[0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, count][..], &[1, 0, 0, 7, 0, 0, 0, 3, 0, 0, 64, 0]].concat();
        assert_eq!([2, 30, 0, 52].map(|count| run_by("rg", &both(count))), [Some("mac"), Some("mac"), None, None]);
        // WolfOS's own, a text that looks like one, and a file that is too short.
        assert_eq!([run_by("a.elf", &elf), run_by("a.txt", &mac), run_by("rg", &elf[..19]), run_by("rg", b""), run_by("rg", &[b'#'; 64])], [None; 5]);
        // A library's object, another processor, 32 bits.
        for (at, to) in [(16, 1), (18, 183), (4, 1)] {
            let mut other = elf;
            other[at] = to;
            assert_eq!(run_by("rg", &other), None, "{at}");
        }
        for (at, to) in [(12, 6), (4, 12)] {
            let mut other = mac;
            other[at] = to;
            assert_eq!(run_by("rg", &other), None, "{at}");
        }
    }

    #[test]
    fn an_application_is_a_folder() {
        assert_eq!([application("Calc.app"), application("a b.APP")], [Some(("mac", "Contents/MacOS")); 2]);
        assert_eq!([application("app"), application("Calc.app.old"), application("")], [None; 3]);
    }

    #[test]
    fn a_name_tells_the_kind() {
        for (name, is, by) in [
            ("a.png", "picture", Some("view")), ("A.JPEG", "picture", Some("view")), ("x.gif", "picture", None), ("t.wav", "sound", Some("media")), ("t.FLAC", "sound", Some("media")), ("a.b.mp3", "sound", Some("media")),
            ("hello.elf", "program", None), ("plot.wpkg", "package", Some("store")), ("jq_1.7_amd64.deb", "package", Some("linux")), ("jq-1.7.1-4.fc40.x86_64.rpm", "package", Some("linux")), ("Setup.EXE", "program", Some("win")), ("notes.txt", "text", None), ("Start.HTML", "page", Some("browse")), ("png", "file", None), ("a.png.bak", "file", None), ("", "file", None),
        ] {
            assert_eq!((kind(name), shown_by(name)), (is, by), "{name}");
            assert!(kind(name).len() <= KIND);
        }
    }
}
