//! Keys: which one of a Mac's it is, and what is written with it by the map a
//! Wayland server sends.

use alloc::{collections::BTreeMap, string::String, vec::Vec};

/// Linux's numbers and a Mac's for the same key.
const MAC: [(u16, u16); 101] = [
    (30, 0x00), (31, 0x01), (32, 0x02), (33, 0x03), (35, 0x04), (34, 0x05), (44, 0x06), (45, 0x07), (46, 0x08), (47, 0x09), (86, 0x0a), (48, 0x0b), (16, 0x0c), (17, 0x0d),
    (18, 0x0e), (19, 0x0f), (21, 0x10), (20, 0x11), (2, 0x12), (3, 0x13), (4, 0x14), (5, 0x15), (7, 0x16), (6, 0x17), (13, 0x18), (10, 0x19), (8, 0x1a), (12, 0x1b),
    (9, 0x1c), (11, 0x1d), (27, 0x1e), (24, 0x1f), (22, 0x20), (26, 0x21), (23, 0x22), (25, 0x23), (28, 0x24), (38, 0x25), (36, 0x26), (40, 0x27), (37, 0x28), (39, 0x29),
    (43, 0x2a), (51, 0x2b), (53, 0x2c), (49, 0x2d), (50, 0x2e), (52, 0x2f), (15, 0x30), (57, 0x31), (41, 0x32), (14, 0x33), (1, 0x35), (126, 0x36), (125, 0x37), (42, 0x38),
    (58, 0x39), (56, 0x3a), (29, 0x3b), (54, 0x3c), (100, 0x3d), (97, 0x3e), (83, 0x41), (55, 0x43), (78, 0x45), (69, 0x47), (98, 0x4b), (96, 0x4c), (74, 0x4e), (82, 0x52),
    (79, 0x53), (80, 0x54), (81, 0x55), (75, 0x56), (76, 0x57), (77, 0x58), (71, 0x59), (72, 0x5b), (73, 0x5c), (63, 0x60), (64, 0x61), (65, 0x62), (61, 0x63), (66, 0x64),
    (67, 0x65), (87, 0x67), (99, 0x69), (70, 0x6b), (68, 0x6d), (127, 0x6e), (88, 0x6f), (119, 0x71), (110, 0x72), (102, 0x73), (104, 0x74), (111, 0x75), (62, 0x76), (107, 0x77),
    (60, 0x78), (109, 0x79), (59, 0x7a),
];
const ARROWS: [(u16, u16); 4] = [(105, 0x7b), (106, 0x7c), (108, 0x7d), (103, 0x7e)];

/// A Mac's number for one of Linux's.
pub fn mac(linux: u16) -> u16 {
    MAC.iter().chain(&ARROWS).find(|one| one.0 == linux).map_or(0xffff, |one| one.1)
}
/// What a Mac writes for keys that write nothing, in a range of its own, and for
/// those that do whatever the map is.
pub fn fixed(linux: u16) -> Option<char> {
    Some(match linux {
        103 => '\u{f700}',
        108 => '\u{f701}',
        105 => '\u{f702}',
        106 => '\u{f703}',
        59..=68 => char::from_u32(0xf704 + u32::from(linux) - 59)?,
        87 => '\u{f70e}',
        88 => '\u{f70f}',
        111 => '\u{f728}',
        102 => '\u{f729}',
        107 => '\u{f72b}',
        104 => '\u{f72c}',
        109 => '\u{f72d}',
        28 => '\r',
        96 => '\u{3}',
        1 => '\u{1b}',
        15 => '\t',
        14 => '\u{7f}',
        57 => ' ',
        55 => '*',
        74 => '-',
        78 => '+',
        98 => '/',
        _ => return None,
    })
}

/// Bits of a server's `modifiers`.
pub mod held {
    pub const SHIFT: u32 = 1;
    pub const CAPS: u32 = 2;
    pub const CONTROL: u32 = 4;
    pub const ALT: u32 = 8;
    pub const NUM: u32 = 0x10;
    pub const LOGO: u32 = 0x40;
    pub const THIRD: u32 = 0x80;
}

/// What each key writes: alone, with Shift, with the third one, with both.
#[derive(Debug, Default)]
pub struct Map(BTreeMap<u16, [Option<char>; 4]>);

/// What XKB calls a letter.
fn letter(name: &str) -> Option<char> {
    let name = name.trim();
    if let Some(code) = name.strip_prefix('U').filter(|code| code.len() >= 4) {
        return char::from_u32(u32::from_str_radix(code, 16).ok()?);
    }
    if let Some(figure) = name.strip_prefix("KP_").filter(|rest| rest.len() == 1) {
        return figure.chars().next();
    }
    let mut one = name.chars();
    match (one.next(), one.next()) {
        (Some(only), None) => Some(only),
        _ if name == "KP_Decimal" => Some('.'),
        _ => None,
    }
}

impl Map {
    /// Out of a map as XKB writes it. What it says in ways a server of WolfOS
    /// does not use is left out.
    pub fn read(text: &str) -> Self {
        let mut numbers: BTreeMap<&str, u16> = BTreeMap::new();
        let mut writes = BTreeMap::new();
        for line in text.lines().map(str::trim) {
            if let Some((name, number)) = line.strip_prefix('<').and_then(|rest| rest.split_once("> = ")) {
                if let Ok(number) = number.trim_end_matches(';').parse() {
                    numbers.insert(name, number);
                }
            } else if let Some((name, rest)) = line.strip_prefix("key <").and_then(|rest| rest.split_once('>'))
                && let Some((_, list)) = rest.rsplit_once('[')
                && let Some((list, _)) = list.split_once(']')
                && let Some(number) = numbers.get(name).and_then(|number| number.checked_sub(8))
            {
                let mut all = [None; 4];
                all.iter_mut().zip(list.split(',')).for_each(|(to, name)| *to = letter(name));
                writes.insert(number, all);
            }
        }
        Self(writes)
    }
    /// What is written with a key of Linux's while these are held; without what
    /// Control and Alt make of it.
    pub fn writes(&self, linux: u16, held: u32) -> Option<char> {
        if let Some(always) = fixed(linux) {
            return Some(always);
        }
        let known = self.0.get(&linux)?;
        let is_block = matches!(linux, 71..=83);
        let shift = held & held::SHIFT != 0;
        let second = if is_block { held & held::NUM != 0 } else { shift != (held & held::CAPS != 0 && known[0].is_some_and(char::is_alphabetic)) };
        known[usize::from(second) + 2 * usize::from(held & held::THIRD != 0)].or(if held & held::THIRD != 0 { known[usize::from(second)] } else { None })
    }
}

/// Letters of a key, one after the other.
pub fn as_text(ch: Option<char>) -> String {
    ch.into_iter().collect()
}
/// What an event says its key wrote with Control held.
pub fn with_control(ch: char) -> char {
    match ch {
        'a'..='z' | 'A'..='Z' | '['..='_' => char::from(ch as u8 & 0x1f),
        _ => ch,
    }
}
/// All the keys a Mac has here, for whoever looks through them.
pub fn all() -> Vec<u16> {
    MAC.iter().chain(&ARROWS).map(|one| one.0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use wolfos_linuxabi::wayland::keys::{Keys, linux};

    #[test]
    fn a_servers_map_is_understood() {
        let mut keys = Keys::default();
        // A Turkish keyboard's key for the letter without its dot.
        keys.press(0x0c, true, 0, "ı");
        keys.press(0xe6, true, 0x40, "");
        keys.press(0x14, true, 0x40, "@");
        let map = Map::read(&keys.map());
        let key = |usb| linux(usb) as u16;
        assert_eq!(map.writes(key(4), 0), Some('a'));
        assert_eq!(map.writes(key(4), held::SHIFT), Some('A'));
        assert_eq!(map.writes(key(4), held::CAPS), Some('A'));
        assert_eq!(map.writes(key(4), held::CAPS | held::SHIFT), Some('a'));
        assert_eq!(map.writes(key(0x1e), held::CAPS), Some('1'));
        assert_eq!(map.writes(key(0x1e), held::SHIFT), Some('!'));
        assert_eq!(map.writes(key(0x0c), 0), Some('ı'));
        assert_eq!(map.writes(key(0x14), held::THIRD), Some('@'));
        assert_eq!(map.writes(key(0x59), held::NUM), Some('1'));
        assert_eq!(map.writes(key(0x59), 0), None);
        assert_eq!(map.writes(key(0x63), held::NUM), Some('.'));
        assert_eq!(map.writes(key(0x52), 0), Some('\u{f700}'));
        assert_eq!(map.writes(key(0x28), 0), Some('\r'));
    }

    #[test]
    fn every_key_a_server_has_is_one_of_a_macs() {
        // But for Print, Scroll Lock and Pause, which are F13 to F15 there.
        for usb in (4..=0x64).chain(0xe0..=0xe7) {
            assert_ne!(mac(linux(usb) as u16), 0xffff, "{usb:#x}");
        }
        let mut numbers: Vec<u16> = all().into_iter().map(mac).collect();
        numbers.sort_unstable();
        numbers.dedup();
        assert_eq!(numbers.len(), all().len());
    }

    #[test]
    fn a_map_that_is_none_writes_nothing() {
        for text in ["", "key <A> { [ a ] };", "<A> = 1;\nkey <A> { [ a ] };", "<A> = 40;\nkey <A> { [", "<A> = 99999999;"] {
            assert!(Map::read(text).0.is_empty(), "{text}");
        }
        assert_eq!(with_control('c'), '\u{3}');
        assert_eq!(as_text(None), "");
    }
}
