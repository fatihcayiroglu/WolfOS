//! Installed programs in the desktop's menu (ADR-0572). What packages say of theirs in
//! `/usr/share/applications` becomes one small file for each, called as the menu shows it:
//! the kernel only reads the names of those, and WolfLinux the words in them.

use alloc::{
    collections::BTreeMap,
    format,
    string::{String, ToString},
    vec::Vec,
};

use crate::install::{Kind, Root};

const TOLD: &str = "/usr/share/applications";
/// Where the kernel looks, in `data/linux`.
pub const FOLDER: &str = "/var/lib/wolfos/menu";
/// The most bytes of a name the menu has room for, and the most programs.
const NAME: usize = 32;
const MOST: usize = 40;

#[derive(Debug, PartialEq, Eq)]
pub struct Program {
    pub name: String,
    /// What it is started with.
    pub words: Vec<String>,
}

/// What a `.desktop` file says, if it is of a program for the menu.
pub fn read(text: &str) -> Option<Program> {
    let mut all = BTreeMap::new();
    let mut is_own = false;
    for line in text.lines().map(str::trim) {
        if let Some(group) = line.strip_prefix('[') {
            is_own = group.strip_suffix(']') == Some("Desktop Entry");
        } else if is_own && let Some((key, value)) = line.split_once('=').filter(|_| !line.starts_with('#')) {
            all.entry(key.trim_end()).or_insert(value.trim_start());
        }
    }
    let is_set = |key: &str| all.get(key).is_some_and(|value| *value == "true");
    if all.get("Type") != Some(&"Application") || is_set("NoDisplay") || is_set("Hidden") {
        return None;
    }
    let mut name = String::new();
    for letter in unescaped(all.get("Name")?).chars().filter(|&letter| letter != '/' && !letter.is_control()) {
        if name.len() + letter.len_utf8() > NAME {
            break;
        }
        name.push(letter);
    }
    let name = String::from(name.trim().trim_matches('.'));
    let words = words(&unescaped(all.get("Exec")?), &name)?;
    (!name.is_empty() && !words.is_empty()).then_some(Program { name, words })
}
/// What is written with a backslash in any value.
fn unescaped(value: &str) -> String {
    let (mut out, mut letters) = (String::new(), value.chars());
    while let Some(letter) = letters.next() {
        match (letter, letter == '\\') {
            (_, true) => match letters.next() {
                Some('s') => out.push(' '),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('\\') | None => out.push('\\'),
                Some(other) => out.extend(['\\', other]),
            },
            (letter, _) => out.push(letter),
        }
    }
    out
}
/// The words of `Exec`: some are in quotes, and `%` stands for files, which there are none
/// of, and a few other things. None if it is not written as it should be.
fn words(line: &str, name: &str) -> Option<Vec<String>> {
    let (mut all, mut word, mut is_word, mut is_quoted) = (Vec::new(), String::new(), false, false);
    let mut letters = line.chars();
    while let Some(letter) = letters.next() {
        match letter {
            '"' => (is_quoted, is_word) = (!is_quoted, true),
            '\\' if is_quoted => word.push(letters.next()?),
            ' ' if !is_quoted => {
                if is_word {
                    all.push(core::mem::take(&mut word));
                }
                is_word = false;
            }
            '%' => match letters.next()? {
                '%' => (_, is_word) = (word.push('%'), true),
                'c' => (_, is_word) = (word.push_str(name), true),
                _ => {}
            },
            // Lines are what the words are kept in.
            '\n' | '\r' | '\0' => return None,
            letter => (_, is_word) = (word.push(letter), true),
        }
    }
    if is_word {
        all.push(word);
    }
    (!is_quoted).then_some(all)
}

/// Have the menu show what is installed now. What cannot be written is only not in it.
pub fn renew(root: &mut dyn Root) {
    let mut now: BTreeMap<String, String> = BTreeMap::new();
    let mut told = root.names(TOLD);
    told.sort();
    for file in told.iter().filter(|name| name.ends_with(".desktop")) {
        let place = format!("{TOLD}/{file}");
        let Ok(place) = root.real(&place, true) else { continue };
        let Some(program) = root.read(&place).and_then(|bytes| read(core::str::from_utf8(&bytes).ok()?)) else { continue };
        // Two of the same name: the first has it.
        if now.len() < MOST {
            now.entry(program.name).or_insert_with(|| program.words.join("\n"));
        }
    }
    for old in root.names(FOLDER) {
        if !now.contains_key(&old) {
            let _ = root.remove(&format!("{FOLDER}/{old}"));
        }
    }
    let mut above = String::new();
    for part in if now.is_empty() { "" } else { FOLDER }.split('/').filter(|part| !part.is_empty()) {
        above += &format!("/{part}");
        if root.kind(&above).is_none() && root.folder(&above).is_err() {
            return;
        }
    }
    for (name, words) in now {
        let place = format!("{FOLDER}/{name}");
        if root.read(&place).is_none_or(|there| there != words.as_bytes()) && root.kind(&place) != Some(Kind::Folder) {
            let _ = root.begin(&place).and_then(|()| root.more(words.as_bytes())).and_then(|()| root.end());
        }
    }
}
/// The words that start what the menu shows by this name.
pub fn started_by(root: &mut dyn Root, name: &str) -> Option<Vec<String>> {
    if name.is_empty() || name.contains('/') {
        return None;
    }
    let words = root.read(&format!("{FOLDER}/{name}")).and_then(|bytes| String::from_utf8(bytes).ok())?;
    Some(words.split('\n').map(|word| word.to_string()).collect::<Vec<_>>()).filter(|words| !words[0].is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_a_name_and_words() {
        let entry = |more: &str| read(&format!("# made by hand\n[Desktop Entry]\nType=Application\nName[tr]=Hesap\nName=Calculator\n{more}\n[Desktop Action new]\nName=Other\nExec=other\n"));
        let words = |exec: &str| entry(&format!("Exec={exec}")).map(|program| program.words.join("|"));
        assert_eq!(entry("Exec=calc %U"), Some(Program { name: "Calculator".into(), words: vec!["calc".into()] }));
        assert_eq!(words("env A=1 calc --file=%f  -x"), Some("env|A=1|calc|--file=|-x".into()));
        assert_eq!(words(r#"sh -c "echo \\"a b\\" 100%% \\$HOME" "" %c"#), Some("sh|-c|echo \"a b\" 100% $HOME||Calculator".into()));
        assert_eq!(words(r"a\sb"), Some("a|b".into()));
        for wrong in ["", "\"a", "a\\nb", "a %", "%U"] {
            assert_eq!(words(wrong), None, "{wrong}");
        }
        for more in ["NoDisplay=true\nExec=a", "Hidden=true\nExec=a", ""] {
            assert_eq!(entry(more), None, "{more}");
        }
        assert_eq!(read("[Desktop Entry]\nType=Link\nName=a\nExec=a"), None);
        let name = |name: &str| read(&format!("[Desktop Entry]\nType=Application\nName={name}\nExec=a")).map(|program| program.name);
        assert_eq!([name("../a/b"), name("a\\tb"), name(&"\u{11f}".repeat(20)), name("..")], [Some("ab".into()), Some("ab".into()), Some("\u{11f}".repeat(16)), None]);
    }
}
