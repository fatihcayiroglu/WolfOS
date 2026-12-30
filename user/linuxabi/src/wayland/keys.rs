//! Keys: their numbers on Linux, and the map that says what they write.
//!
//! WolfOS tells which key was pressed and what was written with it, whatever
//! keyboard the person has. Programs on Wayland want a map of all keys instead.
//! So they get one that is right for what was written so far, beginning with the
//! usual one, and a new one before a key that writes something else.

use alloc::{format, string::String};
use core::fmt::Write;

/// Linux's number for each of USB's.
const LINUX: [u8; 0x66] = [
    0, 0, 0, 0, 30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17, 45, 21, 44, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 28, 1, 14, 15,
    57, 12, 13, 26, 27, 43, 43, 39, 40, 41, 51, 52, 53, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 87, 88, 99, 70, 119, 110, 102, 104, 111, 107, 109, 106, 105, 108,
    103, 69, 98, 55, 74, 78, 96, 79, 80, 81, 75, 76, 77, 71, 72, 73, 82, 83, 86, 127,
];
const HELD: [u8; 8] = [29, 42, 56, 125, 97, 54, 100, 126];

/// 0 for one that has none.
pub fn linux(key: u16) -> u32 {
    match key {
        0xe0..=0xe7 => HELD[usize::from(key) - 0xe0].into(),
        _ => LINUX.get(usize::from(key)).copied().unwrap_or(0).into(),
    }
}

/// Bits of `modifiers`, as the map has them.
pub mod held {
    pub const SHIFT: u32 = 1;
    pub const CAPS: u32 = 2;
    pub const CONTROL: u32 = 4;
    pub const ALT: u32 = 8;
    pub const NUM: u32 = 0x10;
    pub const LOGO: u32 = 0x40;
    /// The one that gives letters their third meaning.
    pub const THIRD: u32 = 0x80;
}

/// Keys that write: from A to 0, then those from the space to `/`, and the one
/// beside the left Shift.
const WRITING: usize = 0x39;
const BESIDE: u16 = 0x64;
const FIRST: &[u8; 36] = b"abcdefghijklmnopqrstuvwxyz1234567890";
const SECOND: &[u8; 36] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ!@#$%^&*()";
const OTHERS: [(u16, char, char); 12] =
    [(0x2c, ' ', ' '), (0x2d, '-', '_'), (0x2e, '=', '+'), (0x2f, '[', '{'), (0x30, ']', '}'), (0x31, '\\', '|'), (0x33, ';', ':'), (0x34, '\'', '"'), (0x35, '`', '~'), (0x36, ',', '<'), (0x37, '.', '>'), (0x38, '/', '?')];

/// Keys that write nothing, and those of the block of numbers.
const NAMED: [(u16, &str); 45] = [
    (0x28, "Return"), (0x29, "Escape"), (0x2a, "BackSpace"), (0x2b, "Tab, ISO_Left_Tab"), (0x39, "Caps_Lock"), (0x3a, "F1"), (0x3b, "F2"), (0x3c, "F3"), (0x3d, "F4"),
    (0x3e, "F5"), (0x3f, "F6"), (0x40, "F7"), (0x41, "F8"), (0x42, "F9"), (0x43, "F10"), (0x44, "F11"), (0x45, "F12"), (0x46, "Print"), (0x47, "Scroll_Lock"),
    (0x48, "Pause"), (0x49, "Insert"), (0x4a, "Home"), (0x4b, "Prior"), (0x4c, "Delete"), (0x4d, "End"), (0x4e, "Next"), (0x4f, "Right"), (0x50, "Left"), (0x51, "Down"),
    (0x52, "Up"), (0x53, "Num_Lock"), (0x54, "KP_Divide"), (0x55, "KP_Multiply"), (0x56, "KP_Subtract"), (0x57, "KP_Add"), (0x58, "KP_Enter"), (0x65, "Menu"),
    (0xe0, "Control_L"), (0xe1, "Shift_L"), (0xe2, "Alt_L"), (0xe3, "Super_L"), (0xe4, "Control_R"), (0xe5, "Shift_R"), (0xe6, "ISO_Level3_Shift"), (0xe7, "Super_R"),
];
const BLOCK: [(&str, &str); 11] = [
    ("KP_End", "KP_1"), ("KP_Down", "KP_2"), ("KP_Next", "KP_3"), ("KP_Left", "KP_4"), ("KP_Begin", "KP_5"), ("KP_Right", "KP_6"), ("KP_Home", "KP_7"), ("KP_Up", "KP_8"),
    ("KP_Prior", "KP_9"), ("KP_Insert", "KP_0"), ("KP_Delete", "KP_Decimal"),
];

pub struct Keys {
    /// What each key writes alone, with Shift, with the third one, with both.
    writes: [[Option<char>; 4]; WRITING],
    /// `held`: those that are down, and the two that stay on.
    pub down: u32,
    pub on: u32,
}

impl Default for Keys {
    fn default() -> Self {
        let mut writes = [[None; 4]; WRITING];
        for (n, (&one, &two)) in FIRST.iter().zip(SECOND).enumerate() {
            writes[n + 4] = [Some(one.into()), Some(two.into()), None, None];
        }
        for (key, one, two) in OTHERS {
            writes[usize::from(key)] = [Some(one), Some(two), None, None];
        }
        writes[0] = [Some('<'), Some('>'), Some('|'), None];
        Self { writes, down: 0, on: held::NUM }
    }
}

/// Where a key is in `writes`.
fn slot(key: u16) -> Option<usize> {
    match key {
        BESIDE => Some(0),
        // It has the number of the one before it.
        0x32 => Some(0x31),
        4..=0x27 | 0x2c..=0x38 => Some(key.into()),
        _ => None,
    }
}

impl Keys {
    /// These are held, USB's bit for each.
    pub fn hold(&mut self, bits: u8) {
        const BITS: [u32; 8] = [held::CONTROL, held::SHIFT, held::ALT, held::LOGO, held::CONTROL, held::SHIFT, held::THIRD, held::LOGO];
        self.down = BITS.iter().enumerate().filter(|(n, _)| bits & 1 << n != 0).fold(0, |all, (_, bit)| all | bit);
    }

    /// A key goes down or up, those of `bits` are held now, and `text` was written
    /// with it: whether the map is another now, and whether what is held is.
    pub fn press(&mut self, key: u16, down: bool, bits: u8, text: &str) -> (bool, bool) {
        let before = (self.down, self.on);
        self.hold(bits);
        let mut new = false;
        if down {
            match key {
                0x39 => self.on ^= held::CAPS,
                0x53 => self.on ^= held::NUM,
                0x59..=0x63 => self.on = if text.is_empty() { self.on & !held::NUM } else { self.on | held::NUM },
                _ => {}
            }
            if let Some(slot) = slot(key)
                && self.down & (held::CONTROL | held::ALT | held::LOGO) == 0
            {
                new = self.wrote(slot, text.chars().next_back().filter(|c| !c.is_control()));
            }
        }
        (new, before != (self.down, self.on))
    }

    fn wrote(&mut self, slot: usize, letter: Option<char>) -> bool {
        let shift = self.down & held::SHIFT != 0;
        let third = self.down & held::THIRD != 0;
        if let Some(letter) = letter.filter(|c| c.is_lowercase() != c.is_uppercase()) {
            // The case tells whether Caps Lock is on, which nobody else does.
            let caps = letter.is_uppercase() != shift;
            self.on = if caps { self.on | held::CAPS } else { self.on & !held::CAPS };
        }
        // As the map's kind of key for letters has it.
        let is_letter = letter.or(self.writes[slot][0]).is_some_and(char::is_alphabetic);
        let second = shift != (is_letter && self.on & held::CAPS != 0);
        let was = &mut self.writes[slot][usize::from(second) + 2 * usize::from(third)];
        core::mem::replace(was, letter) != letter
    }

    /// The map, as XKB reads it, with the zero behind it.
    pub fn map(&self) -> String {
        let mut names = String::new();
        let mut symbols = String::new();
        let mut key = |number: u16, kind: &str, writes: &str| {
            let number = linux(number) + 8;
            // Writing to a `String` does not fail.
            let _ = writeln!(names, "<K{number}> = {number};");
            // What is held is not written over and over.
            let once = if ["_Lock", "Shift_", "Control_", "Alt_", "Super_", "_Shift"].iter().any(|name| writes.contains(name)) { "repeat = False, " } else { "" };
            let _ = writeln!(symbols, "key <K{number}> {{ type = \"{kind}\", {once}[ {writes} ] }};");
        };
        for number in (4..=0x27).chain(0x2c..=0x31).chain(0x33..=0x38).chain([BESIDE]) {
            let Some(writes) = slot(number).map(|slot| &self.writes[slot]) else { continue };
            let names = writes.map(|letter| letter.map_or(String::from("NoSymbol"), |c| format!("U{:04X}", u32::from(c))));
            let kind = if writes[0].is_some_and(char::is_alphabetic) { "WOLF_LETTER" } else { "WOLF_KEY" };
            key(number, kind, &names.join(", "));
        }
        for (number, name) in NAMED {
            key(number, if name.contains(',') { "TWO_LEVEL" } else { "ONE_LEVEL" }, name);
        }
        for (number, (off, on)) in (0x59..).zip(BLOCK) {
            key(number, "WOLF_BLOCK", &format!("{off}, {on}"));
        }
        let level = |mods: &str, level: u8| format!("map[{mods}] = {level};\n");
        let kind = |name: &str, mods: &str, levels: &[String], count: usize| {
            let names: String = (1..=count).map(|n| format!("level_name[{n}] = \"{n}\";\n")).collect();
            format!("type \"{name}\" {{ modifiers = {mods};\n{}{names}}};\n", levels.concat())
        };
        let third = [level("Shift", 2), level("Mod5", 3), level("Shift+Mod5", 4)];
        let letters = [level("Lock", 2), level("Lock+Mod5", 4), level("Shift+Lock", 1), level("Shift+Lock+Mod5", 3)];
        let types = [
            kind("ONE_LEVEL", "none", &[], 1),
            kind("TWO_LEVEL", "Shift", &third[..1], 2),
            kind("WOLF_KEY", "Shift+Mod5", &third, 4),
            kind("WOLF_LETTER", "Shift+Lock+Mod5", &[&third[..], &letters].concat(), 4),
            kind("WOLF_BLOCK", "Mod2", &[level("Mod2", 2)], 2),
        ]
        .concat();
        let mut held = String::new();
        for (name, keys) in [("Shift", &[0xe1, 0xe5][..]), ("Lock", &[0x39]), ("Control", &[0xe0, 0xe4]), ("Mod1", &[0xe2]), ("Mod2", &[0x53]), ("Mod4", &[0xe3, 0xe7]), ("Mod5", &[0xe6])] {
            for &number in keys {
                let _ = writeln!(held, "modifier_map {name} {{ <K{}> }};", linux(number) + 8);
            }
        }
        format!(
            "xkb_keymap {{\nxkb_keycodes \"wolfos\" {{\nminimum = 8;\nmaximum = 255;\n{names}}};\nxkb_types \"wolfos\" {{\n{types}}};\nxkb_compatibility \"wolfos\" {{\ninterpret.repeat = False;\n}};\nxkb_symbols \"wolfos\" {{\nname[group1] = \"WolfOS\";\n{symbols}{held}}};\n}};\n\0"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the desktop tells it, with the keys that are held.
    fn press(keys: &mut Keys, key: u16, down: bool, text: &str) -> (bool, bool) {
        let held: u8 = [held::CONTROL, held::SHIFT, held::ALT, held::LOGO, 0, 0, held::THIRD, 0].iter().enumerate().filter(|(_, bit)| keys.down & **bit != 0).map(|(n, _)| 1 << n).sum();
        let bit = if key >= 0xe0 { 1 << (key - 0xe0) } else { 0 };
        keys.press(key, down, if down { held | bit } else { held & !bit }, text)
    }

    #[test]
    fn keys_have_linuxs_numbers() {
        // A, 1, Enter, Space, F12, Left, Keypad 0, the one beside Shift, Menu.
        let known = [(4, 30), (0x1e, 2), (0x28, 28), (0x2c, 57), (0x45, 88), (0x50, 105), (0x62, 82), (0x64, 86), (0x65, 127), (0xe0, 29), (0xe6, 100), (0xe7, 126)];
        for (usb, number) in known {
            assert_eq!(linux(usb), number, "{usb:#x}");
        }
        assert_eq!([linux(0), linux(0x66), linux(0xe8), linux(0xffff)], [0; 4]);
    }

    #[test]
    fn the_map_learns_what_is_written() {
        let mut keys = Keys::default();
        assert_eq!(press(&mut keys, 4, true, "a"), (false, false));
        assert_eq!(press(&mut keys, 4, false, ""), (false, false));
        // A Turkish keyboard's key for the dotless letter, and its capital.
        assert_eq!(press(&mut keys, 0x0c, true, "ı"), (true, false));
        assert_eq!(press(&mut keys, 0xe1, true, ""), (false, true));
        assert_eq!(press(&mut keys, 0x0c, true, "I"), (false, false));
        assert_eq!(press(&mut keys, 0xe1, false, ""), (false, true));
        assert_eq!(press(&mut keys, 0x34, true, "i"), (true, false));
        // With the third one.
        press(&mut keys, 0xe6, true, "");
        assert_eq!(press(&mut keys, 0x14, true, "@"), (true, false));
        assert_eq!(press(&mut keys, 0x14, true, "@"), (false, false));
        press(&mut keys, 0xe6, false, "");
        let map = keys.map();
        assert!(map.contains("key <K31> { type = \"WOLF_LETTER\", [ U0131, U0049, NoSymbol, NoSymbol ] };"), "{map}");
        assert!(map.contains("key <K24> { type = \"WOLF_LETTER\", [ U0071, U0051, U0040, NoSymbol ] };"), "{map}");
        assert!(map.ends_with("\n\0"));
    }

    #[test]
    fn caps_lock_shows_in_what_is_written() {
        let mut keys = Keys::default();
        // It was on before the window had the keyboard.
        assert_eq!(press(&mut keys, 4, true, "A"), (false, true));
        assert_eq!(keys.on & held::CAPS, held::CAPS);
        press(&mut keys, 0xe1, true, "");
        assert_eq!(press(&mut keys, 4, true, "a"), (false, false));
        press(&mut keys, 0xe1, false, "");
        assert_eq!(press(&mut keys, 0x1e, true, "1"), (false, false));
        assert_eq!(press(&mut keys, 0x39, true, ""), (false, true));
        assert_eq!(press(&mut keys, 5, true, "b"), (false, false));
        // Ctrl writes nothing, which says nothing about the key.
        press(&mut keys, 0xe0, true, "");
        assert_eq!(press(&mut keys, 5, true, ""), (false, false));
        assert_eq!(press(&mut keys, 5, true, "\u{2}"), (false, false));
    }

    #[test]
    fn a_key_that_waits_for_the_next_writes_nothing() {
        let mut keys = Keys::default();
        assert_eq!(press(&mut keys, 0x2f, true, ""), (true, false));
        assert_eq!(press(&mut keys, 8, true, "ê"), (true, false));
        assert_eq!(press(&mut keys, 8, true, "e"), (true, false));
        // The block of numbers says whether Num Lock is on.
        assert_eq!(press(&mut keys, 0x59, true, ""), (false, true));
        assert_eq!(press(&mut keys, 0x59, true, "1"), (false, true));
    }
}
