//! Keyboard layouts beyond the ones the keymap draws up itself (ADR-0451):
//! what each key of a [`Sheet`] types, its dead keys, and which input
//! method goes with it. The sheets themselves are data in `key_sheets`.

pub use crate::key_sheets::{KEYS, SHEETS};
use crate::unicode_text::compose;

/// How typed letters become the text of a language with more characters
/// than keys (ADR-0452).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Method {
    /// The two-set Korean layout: letters join into syllables.
    Hangul,
    /// Roman letters become kana, and kana words.
    Kana,
    /// Pinyin letters without tones become Chinese words.
    Pinyin,
}

/// A layout by name: the three the keymap has itself, and every sheet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyLayout {
    TurkishQ,
    Us,
    /// German QWERTZ.
    German,
    /// The sheet at this place in [`SHEETS`].
    Sheet(u8),
}

impl KeyLayout {
    /// How many there are.
    pub const COUNT: usize = 3 + SHEETS.len();

    /// The layout at a place in the order WolfSettings goes through them.
    pub const fn at(place: usize) -> Self {
        match place % Self::COUNT {
            0 => Self::TurkishQ,
            1 => Self::Us,
            2 => Self::German,
            sheet => Self::Sheet((sheet - 3) as u8),
        }
    }

    pub const fn place(self) -> usize {
        match self {
            Self::TurkishQ => 0,
            Self::Us => 1,
            Self::German => 2,
            Self::Sheet(sheet) => 3 + sheet as usize % SHEETS.len(),
        }
    }

    pub fn sheet(self) -> Option<&'static Sheet> {
        match self {
            Self::Sheet(sheet) => SHEETS.get(usize::from(sheet)),
            _ => None,
        }
    }

    /// What the `layout` command and the settings file call it.
    pub fn code(self) -> &'static str {
        match self {
            Self::TurkishQ => "tr-q",
            Self::Us => "us",
            Self::German => "de",
            Self::Sheet(_) => self.sheet().map_or("us", |sheet| sheet.code),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::TurkishQ => "Turkish Q",
            Self::Us => "US",
            Self::German => "German",
            Self::Sheet(_) => self.sheet().map_or("US", |sheet| sheet.name),
        }
    }

    pub fn method(self) -> Option<Method> {
        self.sheet().and_then(|sheet| sheet.method)
    }

    pub fn find(code: &[u8]) -> Option<Self> {
        (0..Self::COUNT).map(Self::at).find(|layout| layout.code().as_bytes() == code)
    }
}

pub struct Sheet {
    /// What the `layout` command and the settings file call it.
    pub code: &'static str,
    pub name: &'static str,
    pub method: Option<Method>,
    /// For each key, what it types alone, with Shift, with AltGr and with
    /// both. 0 is nothing; [`dead`] says which are dead keys.
    pub keys: [[u16; 4]; KEYS],
}

/// Dead keys stand as private characters, one for each combining mark.
const DEAD: u32 = 0xe000;

/// The place of a USB HID keyboard usage in a sheet.
fn place(usage: u16) -> Option<usize> {
    Some(match usage {
        0x04..=0x27 => usage as usize - 0x04,
        0x2d..=0x38 => usage as usize - 0x2d + 0x24,
        // A second name of the key beside Enter.
        0x64 => 0x30,
        0x87 => 0x31,
        0x89 => 0x32,
        _ => return None,
    })
}

impl Sheet {
    pub fn find(code: &str) -> Option<usize> {
        SHEETS.iter().position(|sheet| sheet.code == code)
    }

    /// What a key types: a character, or a dead key as [`dead`] reads it.
    /// Caps Lock turns Shift over for keys whose two characters are the
    /// small and capital form of one letter.
    pub fn types(&self, usage: u16, shift: bool, altgr: bool, caps: bool) -> Option<char> {
        // US keyboards have one key where others have two.
        let usage = if usage == 0x32 { 0x31 } else { usage };
        let levels = &self.keys[place(usage)?][if altgr { 2..4 } else { 0..2 }];
        let char_at = |i: usize| char::from_u32(levels[i].into()).filter(|&ch| ch != '\0');
        let letter = char_at(0).zip(char_at(1)).is_some_and(|(small, big)| small.is_lowercase() && big.is_uppercase());
        char_at(usize::from(shift != (letter && caps)))
    }
}

/// The two letters an Arabic layout has on one key, for the single
/// character that stands for them in a sheet: text has the letters, which
/// join by themselves.
pub fn pair(ch: char) -> Option<(char, char)> {
    Some(('ل', match ch {
        '\u{fefb}' => 'ا',
        '\u{fef5}' => 'آ',
        '\u{fef7}' => 'أ',
        '\u{fef9}' => 'إ',
        _ => return None,
    }))
}

/// The combining mark a dead key adds to the next letter.
pub fn dead(ch: char) -> Option<char> {
    (DEAD..DEAD + 0x70).contains(&u32::from(ch)).then(|| char::from_u32(u32::from(ch) - DEAD + 0x300)).flatten()
}

/// What a dead key types when its mark can't join: the sign by itself.
pub const fn sign(mark: char) -> char {
    match mark {
        '\u{300}' => '`',
        '\u{301}' => '´',
        '\u{302}' => '^',
        '\u{303}' => '~',
        '\u{304}' => '¯',
        '\u{306}' => '˘',
        '\u{307}' => '˙',
        '\u{308}' => '¨',
        '\u{30a}' => '°',
        '\u{30b}' => '˝',
        '\u{30c}' => 'ˇ',
        '\u{327}' => '¸',
        '\u{328}' => '˛',
        '\u{338}' => '/',
        _ => mark,
    }
}

/// The letter `ch` with a dead key's `mark`, as one character.
pub fn accented(ch: char, mark: char) -> Option<char> {
    // A stroke is part of its letters and never a decomposition.
    if mark == '\u{338}' {
        return Some(match ch {
            'o' => 'ø',
            'O' => 'Ø',
            'l' => 'ł',
            'L' => 'Ł',
            'd' => 'đ',
            'D' => 'Đ',
            'h' => 'ħ',
            'H' => 'Ħ',
            't' => 'ŧ',
            'T' => 'Ŧ',
            _ => return compose(ch, mark),
        });
    }
    compose(ch, mark)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(code: &str) -> &'static Sheet {
        &SHEETS[Sheet::find(code).unwrap()]
    }

    /// The letter keys of a US keyboard, by their letters.
    fn typed(code: &str, letters: &str) -> String {
        letters.chars().filter_map(|c| sheet(code).types(c.to_ascii_lowercase() as u16 - 'a' as u16 + 4, c.is_ascii_uppercase(), false, false)).collect()
    }

    #[test]
    fn known_words_come_from_the_keys_that_type_them() {
        assert_eq!(typed("ru", "ghbdtn"), "привет");
        assert_eq!(typed("ua", "ghbdsn"), "привіт");
        assert_eq!(typed("gr", "kalhmera"), "καλημερα");
        assert_eq!(typed("il", "akuo"), "שלום");
        assert_eq!(typed("ar", "sghl"), "سلام");
        assert_eq!(typed("in", "vcmdls"), "नमस्ते");
        assert_eq!(typed("ar", "b").chars().next().and_then(pair), Some(('ل', 'ا')));
        assert_eq!(typed("fr", "qwerty"), "azerty");
        assert_eq!(typed("tr-f", "qwerty"), "fgğıod");
    }

    #[test]
    fn dead_keys_become_accented_letters() {
        let dead_of = |code: &str, usage, shift| dead(sheet(code).types(usage, shift, false, false).unwrap());
        // French: the key right of P is the circumflex, shifted the diaeresis.
        assert_eq!((dead_of("fr", 0x2f, false), dead_of("fr", 0x2f, true)), (Some('\u{302}'), Some('\u{308}')));
        assert_eq!(accented('e', '\u{302}'), Some('ê'));
        assert_eq!(accented('ω', '\u{301}'), Some('ώ'));
        assert_eq!(accented('o', '\u{338}'), Some('ø'));
        assert_eq!(accented('q', '\u{301}'), None);
        assert_eq!(dead('a'), None);
        // Every dead key of every sheet works with some letter or has a sign.
        for sheet in &SHEETS {
            for ch in sheet.keys.iter().flatten().filter_map(|&code| char::from_u32(code.into())) {
                if let Some(mark) = dead(ch) {
                    let letters = ('a'..='z').chain('α'..='ω').any(|letter| accented(letter, mark).is_some());
                    assert!(letters || sign(mark) != mark, "{}: {mark:?}", sheet.code);
                }
            }
        }
    }

    #[test]
    fn caps_lock_is_for_letters() {
        let french = sheet("fr");
        // The digit row has é and 2 on one key: not one letter's two forms.
        assert_eq!(french.types(0x1f, false, false, true), Some('é'));
        assert_eq!(french.types(0x14, false, false, true), Some('A'));
        assert_eq!(french.types(0x14, true, false, true), Some('a'));
        assert_eq!(sheet("tr-f").types(0x16, false, false, true), sheet("tr-f").types(0x16, true, false, false));
    }

    #[test]
    fn layouts_are_found_by_code_and_place() {
        for place in 0..KeyLayout::COUNT {
            let layout = KeyLayout::at(place);
            assert_eq!((layout.place(), KeyLayout::find(layout.code().as_bytes())), (place, Some(layout)));
            assert!(!layout.name().is_empty());
        }
        assert_eq!(KeyLayout::find(b"ja").and_then(KeyLayout::method), Some(Method::Kana));
        assert_eq!(KeyLayout::find(b"xx"), None);
        assert_eq!(KeyLayout::at(KeyLayout::COUNT), KeyLayout::TurkishQ);
    }

    #[test]
    fn sheets_are_named_apart_and_type_whole_alphabets() {
        for (i, sheet) in SHEETS.iter().enumerate() {
            assert_eq!(Sheet::find(sheet.code), Some(i));
            assert!(sheet.code.len() <= 8 && sheet.name.len() <= 24);
            assert!(!["tr-q", "us", "de"].contains(&sheet.code));
        }
        let all = |code: &str, letters: &str| {
            let sheet = sheet(code);
            for letter in letters.chars() {
                assert!(sheet.keys.iter().flatten().any(|&c| c as u32 == letter as u32), "{code}: {letter}");
            }
        };
        all("tr-f", "abcçdefgğhıijklmnoöprsştuüvyzABCÇDEFGĞHIİJKLMNOÖPRSŞTUÜVYZ");
        all("ru", "абвгдеёжзийклмнопрстуфхцчшщъыьэюя");
        all("ua", "абвгґдеєжзиіїйклмнопрстуфхцчшщьюя");
        all("gr", "αβγδεζηθικλμνξοπρσςτυφχψω");
        all("il", "אבגדהוזחטיךכלםמןנסעףפץצקרשת");
        all("ar", "ءابتثجحخدذرزسشصضطظعغفقكلمنهوي");
        all("in", "अआइईउऊएऐओऔकखगघङचछजझञटठडढणतथदधनपफबभमयरलवशषसह्");
        all("th", "กขคฆงจฉชซฌญฎฏฐฑฒณดตถทธนบปผฝพฟภมยรลวศษสหฬอฮ");
    }

    /// Everything a layout can type has a picture: a WolfOS design or a
    /// glyph in the fonts that ship beside the kernel.
    #[test]
    fn everything_the_sheets_type_can_be_shown() {
        let mut setter = Box::new(crate::typeset::Typesetter::new());
        assert!(setter.load(crate::font::tests::FONTS) > 0);
        let mut missing = Vec::new();
        for sheet in &SHEETS {
            for &code in sheet.keys.iter().flatten() {
                let ch = char::from_u32(code.into()).unwrap();
                if ch != '\0' && dead(ch).is_none() && !crate::unicode_text::acts(ch) && !setter.has(ch) {
                    missing.push((sheet.code, ch, format!("{:04X}", ch as u32)));
                }
            }
        }
        assert!(missing.is_empty(), "{missing:?}");
    }
}
