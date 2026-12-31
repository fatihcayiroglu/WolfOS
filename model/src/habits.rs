//! What a person is used to (ADR-0627): which hand and way their mouse goes,
//! how their clock counts, what opens their files, and which keys do what
//! with Left GUI. Lines of `settings.conf`, each only where it differs.

use crate::file_kinds::kind;

/// The longest pauses between the two presses that are one, in ms.
pub const PAIRS: [u16; 4] = [500, 300, 700, 900];

/// The kinds of files something can be chosen for, as `file_kinds::kind` calls
/// them, with what is chosen among: WolfOS's own programs and applications. The
/// first is what opens them by itself.
pub const OPENS: [(&str, &[&str]); 4] = [
    ("picture", &["view"]),
    ("sound", &["media"]),
    ("text", &[FILES, EDITOR]),
    ("page", &["browse", FILES, EDITOR]),
];
/// The desktop's own that show a file.
pub const FILES: &str = "WolfFiles";
pub const EDITOR: &str = "WolfEditor";

/// What opens a kind of file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Opener {
    name: [u8; Self::MOST],
    len: u8,
    /// A program in /apps, not one of WolfOS's own.
    pub file: bool,
}

impl Opener {
    pub const MOST: usize = 24;
    /// Whatever opens it by itself.
    pub const OWN: Self = Self { name: [0; Self::MOST], len: 0, file: false };

    pub fn new(name: &str, file: bool) -> Option<Self> {
        let ends = |b: u8| b < b' ' || matches!(b, b'/' | b'=' | 0x7f);
        if name.is_empty() || name.len() > Self::MOST || name.starts_with('.') || name.bytes().any(ends) || name.trim() != name {
            return None;
        }
        let mut own = Self { len: name.len() as u8, file, ..Self::OWN };
        own.name[..name.len()].copy_from_slice(name.as_bytes());
        Some(own)
    }

    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..usize::from(self.len)]).unwrap_or("")
    }

    /// The program that came with WolfOS and has this name.
    pub fn built_in(&self) -> Option<&'static str> {
        let own = || OPENS.iter().flat_map(|(_, own)| own.iter().copied());
        if self.file { None } else { own().find(|&own| own == self.name()) }
    }
}

/// The colours of WolfTerminal (ADR-0627).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shade {
    /// Those of the windows around it.
    Own,
    Black,
    Paper,
    Amber,
    Green,
}

impl Shade {
    pub const ALL: [Self; 5] = [Self::Own, Self::Black, Self::Paper, Self::Amber, Self::Green];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Own => "Like the windows",
            Self::Black => "Black",
            Self::Paper => "Paper",
            Self::Amber => "Amber",
            Self::Green => "Green",
        }
    }

    /// In `settings.conf`.
    const fn word(self) -> &'static str {
        ["own", "black", "paper", "amber", "green"][self as usize]
    }

    pub fn step(self, step: i8) -> Self {
        Self::ALL[(self as isize + isize::from(step)).rem_euclid(Self::ALL.len() as isize) as usize]
    }
}

/// What Left GUI does with a letter, in the order of `Habits::keys`, and the
/// letter it is by itself.
pub const KEYS: [u8; 7] = *b"nvtlryp";
/// The HID usage of `a`.
const A: u16 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Habits {
    /// The right button chooses, and the left one shows menus.
    pub left: bool,
    /// What is read goes with the fingers, not with the bar beside it.
    pub paper: bool,
    /// One of `PAIRS`.
    pub pair: u16,
    /// The clock counts to twelve twice.
    pub half: bool,
    pub opens: [Opener; OPENS.len()],
    /// A small letter each, or 0 for none.
    pub keys: [u8; KEYS.len()],
    pub shade: Shade,
    /// Programs of other systems keep the colours of those.
    pub apart: bool,
}

impl Default for Habits {
    fn default() -> Self {
        Self::PLAIN
    }
}

impl Habits {
    pub const PLAIN: Self = Self { left: false, paper: false, pair: PAIRS[0], half: false, opens: [Opener::OWN; OPENS.len()], keys: KEYS, shade: Shade::Own, apart: false };

    /// What opens the file `name`, if that was chosen.
    pub fn opener(&self, name: &str) -> Option<Opener> {
        let at = OPENS.iter().position(|(own, _)| *own == kind(name))?;
        Some(self.opens[at]).filter(|&chosen| chosen != Opener::OWN)
    }

    /// The buttons as they are meant.
    pub const fn buttons(&self, held: u8) -> u8 {
        if self.left { held & !3 | (held & 1) << 1 | held >> 1 & 1 } else { held }
    }

    pub fn pair(&self, step: i8) -> u16 {
        // In the order of their length.
        let mut all = PAIRS;
        all.sort_unstable();
        let at = all.iter().position(|&own| own == self.pair).unwrap_or(0) as isize;
        all[(at + isize::from(step)).rem_euclid(all.len() as isize) as usize]
    }

    /// The key that does by itself what `usage` was chosen for; `None` if it
    /// is a letter that does nothing now.
    pub fn meant(&self, usage: u16) -> Option<u16> {
        let Some(letter) = usage.checked_sub(A).filter(|&n| n < 26).map(|n| b'a' + n as u8) else { return Some(usage) };
        match self.keys.iter().position(|&own| own == letter) {
            Some(n) => Some(u16::from(KEYS[n] - b'a') + A),
            None if KEYS.contains(&letter) => None,
            None => Some(usage),
        }
    }

    /// Have `usage` do what `n` stands for; what it did gets the key that `n`
    /// had. False if it is no letter.
    pub fn assign(&mut self, n: usize, usage: u16) -> bool {
        let Some(letter) = usage.checked_sub(A).filter(|&n| n < 26).map(|n| b'a' + n as u8) else { return false };
        let had = self.keys[n];
        if let Some(other) = self.keys.iter().position(|&own| own == letter) {
            self.keys[other] = had;
        }
        self.keys[n] = letter;
        true
    }

    pub fn store(&self, out: &mut impl FnMut(&[u8])) {
        for (on, line) in [(self.left, &b"buttons=left\n"[..]), (self.paper, b"wheel=paper\n"), (self.half, b"clock=12\n"), (self.apart, b"programs=own\n")] {
            if on {
                out(line);
            }
        }
        if self.pair != Self::PLAIN.pair {
            out(b"doubleclick=");
            out(&[b'0' + (self.pair / 100) as u8]);
            out(b"00\n");
        }
        for ((kind, _), opener) in OPENS.iter().zip(&self.opens).filter(|(_, opener)| **opener != Opener::OWN) {
            for part in ["open-", kind, if opener.file { "=apps/" } else { "=" }, opener.name(), "\n"] {
                out(part.as_bytes());
            }
        }
        if self.shade != Shade::Own {
            for part in ["terminal=", self.shade.word(), "\n"] {
                out(part.as_bytes());
            }
        }
        if self.keys != KEYS {
            out(b"guikeys=");
            out(&self.keys.map(|key| if key == 0 { b'-' } else { key }));
            out(b"\n");
        }
    }

    /// Take a line of the file: None if it is none of these.
    pub fn load(&mut self, name: &[u8], value: &[u8]) -> Option<()> {
        match (name, value) {
            (b"buttons", b"left") => self.left = true,
            (b"wheel", b"paper") => self.paper = true,
            (b"clock", b"12") => self.half = true,
            (b"programs", b"own") => self.apart = true,
            (b"doubleclick", _) => self.pair = PAIRS.into_iter().find(|&own| value == [b'0' + (own / 100) as u8, b'0', b'0'])?,
            (b"terminal", _) => self.shade = Shade::ALL.into_iter().find(|own| own.word().as_bytes() == value)?,
            (b"guikeys", _) => {
                let keys: [u8; KEYS.len()] = value.try_into().ok()?;
                let keys = keys.map(|key| if key == b'-' { 0 } else { key });
                let twice = |n: usize| keys[n] != 0 && keys[..n].contains(&keys[n]);
                if keys.iter().any(|&key| key != 0 && !key.is_ascii_lowercase()) || (0..keys.len()).any(twice) {
                    return None;
                }
                self.keys = keys;
            }
            _ => {
                let kind = name.strip_prefix(b"open-")?;
                let at = OPENS.iter().position(|(own, _)| own.as_bytes() == kind)?;
                let value = core::str::from_utf8(value).ok()?;
                self.opens[at] = match value.strip_prefix("apps/") {
                    Some(app) => Opener::new(app, true)?,
                    None => Opener::new(value, false).filter(|own| OPENS[at].1.contains(&own.name()))?,
                };
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_go_to_the_file_and_come_back() {
        let text = |habits: &Habits| {
            let mut out = Vec::new();
            habits.store(&mut |part| out.extend_from_slice(part));
            String::from_utf8(out).unwrap()
        };
        assert_eq!(text(&Habits::PLAIN), "");
        let mut all = Habits { left: true, paper: true, pair: 900, half: true, ..Habits::PLAIN };
        all.opens = [Opener::new("draw", true), Opener::new("media", false), Opener::new(EDITOR, false), Opener::new(FILES, false)].map(Option::unwrap);
        all.keys = *b"\0abcdef";
        (all.shade, all.apart) = (Shade::Amber, true);
        let kept = text(&all);
        assert_eq!(kept, "buttons=left\nwheel=paper\nclock=12\nprograms=own\ndoubleclick=900\nopen-picture=apps/draw\nopen-sound=media\nopen-text=WolfEditor\nopen-page=WolfFiles\nterminal=amber\nguikeys=-abcdef\n");
        let mut read = Habits::PLAIN;
        for line in kept.lines() {
            let (name, value) = line.split_once('=').unwrap();
            assert_eq!(read.load(name.as_bytes(), value.as_bytes()), Some(()), "{line}");
        }
        assert_eq!(read, all);
        for bad in ["buttons=right", "wheel=1", "clock=24", "doubleclick=100", "doubleclick=5000", "open-picture=media", "open-picture=apps/../x", "open-picture=apps/", "open-film=view", "open-text=", "guikeys=nvtlry", "guikeys=nntlryp", "guikeys=NVTLRYP", "guikeys=nvtlry1"] {
            let (name, value) = bad.split_once('=').unwrap();
            assert_eq!((read.load(name.as_bytes(), value.as_bytes()), read), (None, all), "{bad}");
        }
    }

    #[test]
    fn a_key_does_what_it_was_chosen_for_and_one_thing_only() {
        let usage = |letter: u8| u16::from(letter - b'a') + A;
        let mut habits = Habits::PLAIN;
        for letter in b'a'..=b'z' {
            assert_eq!(habits.meant(usage(letter)), Some(usage(letter)));
        }
        assert_eq!(habits.meant(0x2b), Some(0x2b));
        assert!(!habits.assign(0, 0x2b) && habits.assign(0, usage(b'm')));
        assert_eq!([b'm', b'n', b'v'].map(|own| habits.meant(usage(own))), [Some(usage(b'n')), None, Some(usage(b'v'))]);
        // Another's key: they change places.
        assert!(habits.assign(1, usage(b'm')));
        assert_eq!((habits.keys, habits.meant(usage(b'v'))), (*b"vmtlryp", Some(usage(b'n'))));
    }

    #[test]
    fn hands_pauses_and_files() {
        let left = Habits { left: true, ..Habits::PLAIN };
        assert_eq!([0, 1, 2, 3, 4, 5].map(|held| left.buttons(held)), [0, 2, 1, 3, 4, 6]);
        assert_eq!([0, 1, 2, 3, 4, 5].map(|held| Habits::PLAIN.buttons(held)), [0, 1, 2, 3, 4, 5]);
        assert_eq!([1, -1].map(|step| left.pair(step)), [700, 300]);
        assert_eq!(Habits { pair: 900, ..left }.pair(1), 300);
        let mut chosen = Habits::PLAIN;
        assert_eq!(chosen.opener("a.png"), None);
        chosen.opens[0] = Opener::new("draw", true).unwrap();
        assert_eq!((chosen.opener("a.PNG").unwrap().name(), chosen.opener("a.txt"), chosen.opener("a.exe")), ("draw", None, None));
        assert_eq!((chosen.opens[0].built_in(), Opener::new("view", false).unwrap().built_in()), (None, Some("view")));
        for bad in ["", ".hidden", "a/b", "a=b", "a\nb", " a", "a name that is longer than there is room"] {
            assert_eq!(Opener::new(bad, true), None, "{bad}");
        }
    }
}
