//! The map of keys that a Wayland server sends, as far as it says what a key
//! writes, and the numbers and letters macOS has for keys.

use alloc::{
    collections::BTreeMap,
    string::{String, ToString},
    vec::Vec,
};

/// Bits of what is held, as XKB has them.
pub mod held {
    pub const SHIFT: u32 = 1;
    pub const LOCK: u32 = 2;
    pub const CONTROL: u32 = 4;
    pub const ALT: u32 = 8;
    pub const LOGO: u32 = 0x40;
}
const MODIFIERS: [&str; 8] = ["Shift", "Lock", "Control", "Mod1", "Mod2", "Mod3", "Mod4", "Mod5"];

#[derive(Debug, Default)]
struct Kind {
    looks_at: u32,
    /// What is held, and the level of the key then; else it is the first.
    levels: Vec<(u32, usize)>,
}
#[derive(Debug, Default)]
pub struct Map {
    kinds: BTreeMap<String, Kind>,
    /// By XKB's number: its kind, and the name of what each level writes.
    keys: BTreeMap<u32, (String, Vec<String>)>,
}

fn held_by(names: &str) -> u32 {
    names.split('+').filter_map(|name| MODIFIERS.iter().position(|known| *known == name.trim())).fold(0, |all, n| all | 1 << n)
}
/// What is between two marks, and what is behind them.
fn inside<'a>(text: &'a str, open: &str, close: &str) -> Option<(&'a str, &'a str)> {
    text.split_once(open)?.1.split_once(close)
}

impl Map {
    pub fn parse(text: &str) -> Self {
        let mut map = Self::default();
        let mut names: BTreeMap<&str, u32> = BTreeMap::new();
        for line in text.lines().map(str::trim).filter(|line| line.starts_with('<')) {
            if let Some((name, number)) = line.trim_end_matches(';').split_once('=')
                && let Ok(number) = number.trim().parse()
            {
                names.insert(name.trim(), number);
            }
        }
        let mut rest = text;
        while let Some((_, after)) = rest.split_once("type \"") {
            rest = after;
            // Also a key says its type, but nothing opens behind that.
            let Some((name, after)) = after.split_once('"') else { break };
            let Some((body, _)) = after.trim_start().strip_prefix('{').and_then(|body| body.split_once('}')) else { continue };
            let mut kind = Kind::default();
            for part in body.split(';') {
                let Some((left, right)) = part.split_once('=') else { continue };
                if left.trim() == "modifiers" {
                    kind.looks_at = held_by(right);
                } else if let Some((held, _)) = inside(left, "map[", "]")
                    && let Ok(level) = right.trim().trim_start_matches("Level").parse()
                {
                    kind.levels.push((held_by(held), level));
                }
            }
            map.kinds.insert(name.into(), kind);
        }
        for line in text.lines().filter_map(|line| line.trim().strip_prefix("key ")) {
            let Some((name, body)) = line.split_once('{') else { continue };
            let Some(&number) = names.get(name.trim()) else { continue };
            // A list may be in brackets of its own, behind the name of a group.
            let kind = inside(body, "type", ",").map(|(kind, _)| kind.trim_matches(|c: char| c == '=' || c == '"' || c == ' '));
            let list = body.rsplit_once('[').and_then(|(_, list)| list.split_once(']')).map_or("", |list| list.0);
            let writes = list.split(',').map(|one| one.trim().to_string()).collect();
            map.keys.insert(number, (kind.unwrap_or("ONE_LEVEL").into(), writes));
        }
        map
    }
    /// What a key with Linux' number writes while this is held: nothing if it
    /// is one that writes nothing.
    pub fn writes(&self, key: u32, held: u32) -> Option<char> {
        let (kind, writes) = self.keys.get(&(key + 8))?;
        let level = self.kinds.get(kind).map_or(1, |kind| {
            let held = held & kind.looks_at;
            kind.levels.iter().find(|one| one.0 == held).map_or(1, |one| one.1)
        });
        letter(writes.get(level.checked_sub(1)?)?)
    }
}
/// The letter XKB has a name for.
fn letter(name: &str) -> Option<char> {
    if let Some(code) = name.strip_prefix('U').filter(|code| code.len() >= 4)
        && let Ok(code) = u32::from_str_radix(code, 16)
    {
        return char::from_u32(code);
    }
    if let Some(block) = name.strip_prefix("KP_") {
        return Some(match block {
            "Divide" => '/',
            "Multiply" => '*',
            "Subtract" => '-',
            "Add" => '+',
            "Decimal" => '.',
            _ => block.chars().next().filter(|c| c.is_ascii_digit() && block.len() == 1)?,
        });
    }
    match name {
        "space" => Some(' '),
        _ => name.chars().next().filter(|c| c.is_ascii_alphanumeric() && name.len() == 1),
    }
}

/// For Linux' numbers from 1 on: macOS' number of the same key, 0xff for none.
const MAC: [u8; 128] = {
    const NO: u8 = 0xff;
    [
        NO, 53, 18, 19, 20, 21, 23, 22, 26, 28, 25, 29, 27, 24, 51, 48, 12, 13, 14, 15, 17, 16, 32, 34, 31, 35, 33, 30, 36, 59, 0, 1, 2, 3, 5, 4, 38, 40, 37, 41, 39, 50, 56,
        42, 6, 7, 8, 9, 11, 45, 46, 43, 47, 44, 60, 67, 58, 49, 57, 122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 71, NO, 89, 91, 92, 78, 86, 87, 88, 69, 83, 84, 85, 82, 65,
        NO, NO, 10, 103, 111, NO, NO, NO, NO, NO, NO, NO, 76, 62, 75, NO, 61, NO, 115, 126, 116, 123, 124, 119, 125, 121, 114, 117, NO, 74, 73, 72, NO, 81, NO, NO, NO, NO,
        NO, NO, NO, 55, 54, 110,
    ]
};
pub fn mac(key: u32) -> Option<u16> {
    MAC.get(key as usize).copied().filter(|&n| n != 0xff).map(u16::from)
}
/// What macOS says a key writes that writes nothing: letters of its own.
pub fn named(key: u32) -> Option<char> {
    let code = match key {
        1 => 0x1b,
        14 => 0x7f,
        15 => 0x09,
        28 => 0x0d,
        96 => 0x03,
        103 => 0xf700,
        108 => 0xf701,
        105 => 0xf702,
        106 => 0xf703,
        59..=68 => 0xf704 + key - 59,
        87 | 88 => 0xf70e + key - 87,
        110 => 0xf727,
        111 => 0xf728,
        102 => 0xf729,
        107 => 0xf72b,
        104 => 0xf72c,
        109 => 0xf72d,
        _ => return None,
    };
    char::from_u32(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wolfos_linuxabi::wayland::keys::{Keys, linux};

    #[test]
    fn the_servers_map_is_read() {
        let mut keys = Keys::default();
        // A Turkish keyboard, as far as the server knows it yet.
        keys.press(0x0c, true, "ı");
        keys.press(0x34, true, "i");
        keys.press(0xe6, true, "");
        keys.press(0x14, true, "@");
        let map = Map::parse(&keys.map());
        let third = 0x80;
        for (key, held, want) in [
            (4, 0, 'a'), (4, held::SHIFT, 'A'), (4, held::LOCK, 'A'), (4, held::SHIFT | held::LOCK, 'a'), (0x1e, held::SHIFT, '!'), (0x1e, held::LOCK, '1'), (0x0c, 0, 'ı'),
            (0x34, 0, 'i'), (0x14, third, '@'), (0x2c, 0, ' '), (0x59, 0x10, '1'), (0x54, 0, '/'), (0x64, 0, '<'), (4, held::CONTROL, 'a'),
        ] {
            assert_eq!(map.writes(linux(key), held), Some(want), "{key:#x} {held}");
        }
        for (key, held) in [(0x59, 0), (0x28, 0), (0x29, 0), (0xe1, 0), (0x2b, held::SHIFT), (4, third)] {
            assert_eq!(map.writes(linux(key), held), None, "{key:#x}");
        }
    }

    #[test]
    fn anything_can_be_sent() {
        let whole = Keys::default().map();
        for at in (0..whole.len()).step_by(7) {
            let _ = Map::parse(&whole[..at]).writes(30, 0);
            let _ = Map::parse(&whole[at..]).writes(30, 1);
        }
        let _ = Map::parse("type \"a\" { map[] = 0; }; <A> = 9;\nkey <A> { type = \"a\", [ a ] };").writes(1, 0);
        assert_eq!(Map::parse("<A> = 9;\nkey <A> { [ a, A ] };").writes(1, 0), Some('a'));
    }

    #[test]
    fn keys_have_macs_numbers() {
        // A, Return, the space, F1, up, left Shift, the keypad's 0.
        assert_eq!([30, 28, 57, 59, 103, 42, 82].map(mac), [0, 36, 49, 122, 126, 56, 82].map(Some));
        assert_eq!([0, 84, 127, 128, 500].map(mac), [None, None, Some(110), None, None]);
        assert_eq!((named(105), named(68), named(30)), (Some('\u{f702}'), Some('\u{f70d}'), None));
        let mut all: Vec<u16> = (0..128).filter_map(mac).collect();
        let count = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), count, "each once");
    }
}
