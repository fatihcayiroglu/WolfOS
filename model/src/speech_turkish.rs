//! How Turkish words are said (ADR-0460). The spelling says it nearly all:
//! a letter is a sound, and a word is stressed at its end but for a few.

use crate::speech_sounds::{Said, Sound};

/// Letters of the longest word said at once.
pub const LETTERS: usize = 48;

pub fn vowel(letter: char) -> bool {
    matches!(letter, 'a' | 'e' | 'ı' | 'i' | 'o' | 'ö' | 'u' | 'ü' | 'â' | 'î' | 'û')
}

fn front(letter: char) -> bool {
    matches!(letter, 'e' | 'i' | 'ö' | 'ü' | 'î')
}

/// Words not stressed at their end, up to the vowel that is, counted from the
/// first.
const EARLY: [(&str, usize); 34] = [
    ("ankara", 0), ("istanbul", 1), ("izmir", 0), ("türkiye", 0), ("avrupa", 1), ("almanya", 1), ("şimdi", 0), ("belki", 0),
    ("nasıl", 0), ("hangi", 0), ("sonra", 0), ("yarın", 0), ("ancak", 0), ("yalnız", 0), ("yalnızca", 1), ("henüz", 0),
    ("evet", 0), ("hayır", 0), ("lütfen", 0), ("ayrıca", 0), ("örneğin", 1), ("banka", 0), ("masa", 1), ("radyo", 0),
    ("posta", 0), ("lira", 0), ("sadece", 0), ("bazı", 0), ("anne", 0), ("ekran", 1), ("önce", 0), ("böyle", 0), ("şöyle", 0),
    ("öyle", 0),
];
/// Endings the stress stays before.
const AFTER: [&str; 24] = [
    "yorum", "yorsun", "yoruz", "yorsunuz", "yorlar", "yor", "dır", "dir", "dur", "dür", "tır", "tir", "tur", "tür", "yken", "ken",
    "yla", "yle", "ınca", "ince", "ca", "ce", "madan", "meden",
];
/// Words nobody stresses.
const LIGHT: [&str; 16] = ["ve", "ile", "de", "da", "ki", "mi", "mı", "mu", "mü", "bir", "bu", "şu", "o", "için", "gibi", "ya"];

/// The vowel that stands out, counted from the first, if one does.
fn stressed(word: &str, vowels: usize) -> Option<usize> {
    if LIGHT.contains(&word) || vowels == 0 {
        return None;
    }
    if let Some((_, at)) = EARLY.iter().find(|(name, _)| *name == word) {
        return Some(*at);
    }
    let kept = AFTER.iter().find_map(|end| word.strip_suffix(end)).map_or(vowels, |rest| rest.chars().filter(|&ch| vowel(ch)).count());
    Some(if kept == 0 { vowels } else { kept } - 1)
}

/// Say `word`, in small letters.
pub fn word(word: &str, each: &mut dyn FnMut(Said)) {
    let mut letters = ['\0'; LETTERS];
    let mut count = 0;
    for (slot, letter) in letters.iter_mut().zip(word.chars()) {
        *slot = letter;
        count += 1;
    }
    let letters = &letters[..count];
    let accent = stressed(word, letters.iter().filter(|&&ch| vowel(ch)).count());
    let mut syllable = 0;
    let mut n = 0;
    while let Some(&letter) = letters.get(n) {
        let before = n.checked_sub(1).map_or('\0', |n| letters[n]);
        let after = letters.get(n + 1).copied().unwrap_or('\0');
        n += 1;
        let one = |sound| Said::new(sound);
        if vowel(letter) {
            let sound = match letter {
                'a' | 'â' => Sound::A,
                'e' => Sound::E,
                'ı' => Sound::I,
                'i' | 'î' => Sound::Ii,
                'o' => Sound::O,
                'ö' => Sound::Oe,
                'u' | 'û' => Sound::U,
                _ => Sound::Ue,
            };
            // A ğ that ends the syllable makes its vowel longer.
            let drawn = after == 'ğ' && !matches!(letter, 'e' | 'i') && !letters.get(n + 1).is_some_and(|&ch| vowel(ch));
            let long = if drawn { 170 } else if matches!(letter, 'â' | 'î' | 'û') { 140 } else { 100 };
            each(Said { sound, stress: 2 * u8::from(Some(syllable) == accent), long });
            syllable += 1;
            continue;
        }
        // A letter written twice is held.
        let long = if after == letter { n += 1; 170 } else { 100 };
        let sound = match letter {
            'b' => Sound::B,
            'c' => Sound::JH,
            'ç' => Sound::CH,
            'd' => Sound::D,
            'f' => Sound::F,
            'g' => Sound::G,
            'ğ' if matches!(before, 'e' | 'i') || front(before) && front(after) => {
                each(Said { long: 60, ..one(Sound::Y) });
                continue;
            }
            'ğ' => continue,
            'h' => Sound::HH,
            'j' => Sound::ZH,
            'k' | 'q' => Sound::K,
            'l' => Sound::L,
            'm' => Sound::M,
            'n' if matches!(after, 'k' | 'g') => Sound::NG,
            'n' => Sound::N,
            'p' => Sound::P,
            'r' => Sound::Tap,
            's' => Sound::S,
            'ş' => Sound::SH,
            't' => Sound::T,
            'v' | 'w' => Sound::V,
            'x' => {
                each(one(Sound::K));
                Sound::S
            }
            'y' => Sound::Y,
            'z' => Sound::Z,
            _ => continue,
        };
        each(Said { long, ..one(sound) });
    }
}

/// A letter's name, as a word.
pub fn letter(letter: char) -> &'static str {
    match letter {
        'a' | 'â' => "a",
        'b' => "be",
        'c' => "ce",
        'ç' => "çe",
        'd' => "de",
        'e' => "e",
        'f' => "fe",
        'g' => "ge",
        'ğ' => "yumuşakge",
        'h' => "he",
        'ı' => "ı",
        'i' | 'î' => "i",
        'j' => "je",
        'k' => "ke",
        'l' => "le",
        'm' => "me",
        'n' => "ne",
        'o' => "o",
        'ö' => "ö",
        'p' => "pe",
        'q' => "kü",
        'r' => "re",
        's' => "se",
        'ş' => "şe",
        't' => "te",
        'u' | 'û' => "u",
        'ü' => "ü",
        'v' => "ve",
        'w' => "dabılyu",
        'x' => "iks",
        'y' => "ye",
        _ => "ze",
    }
}

const ONES: [&str; 10] = ["sıfır", "bir", "iki", "üç", "dört", "beş", "altı", "yedi", "sekiz", "dokuz"];
const TENS: [&str; 9] = ["on", "yirmi", "otuz", "kırk", "elli", "altmış", "yetmiş", "seksen", "doksan"];
const LARGE: [&str; 6] = ["", "bin", "milyon", "milyar", "trilyon", "katrilyon"];

/// The words of a number below a quintillion.
pub fn number(n: u64, each: &mut dyn FnMut(&str)) {
    if n == 0 {
        return each(ONES[0]);
    }
    for (power, large) in LARGE.iter().enumerate().rev() {
        let group = (n / 1000u64.pow(power as u32) % 1000) as usize;
        if group == 0 {
            continue;
        }
        // A hundred and a thousand have no "one" before them.
        if group >= 200 {
            each(ONES[group / 100]);
        }
        if group >= 100 {
            each("yüz");
        }
        if group % 100 >= 10 {
            each(TENS[group % 100 / 10 - 1]);
        }
        if group % 10 > 0 && (power, group) != (1, 1) {
            each(ONES[group % 10]);
        }
        if power > 0 {
            each(large);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sounds(text: &str) -> String {
        let mut out = Vec::new();
        word(text, &mut |s| out.push(format!("{:?}{}{}", s.sound, if s.stress > 0 { "'" } else { "" }, if s.long > 130 { ":" } else { "" })));
        out.join(" ")
    }

    #[test]
    fn letters_are_sounds() {
        for (text, want) in [
            ("dosya", "D O S Y A'"), ("çalışıyor", "CH A L I SH I' Y O Tap"), ("dağ", "D A':"), ("değil", "D E Y Ii' L"),
            ("öğretmen", "Oe: Tap E T M E' N"), ("soğuk", "S O U' K"), ("renk", "Tap E' NG K"), ("elli", "E L: Ii'"),
            ("ve", "V E"), ("ankara", "A' NG K A Tap A"), ("cüzdan", "JH Ue Z D A' N"), ("gelir", "G E L Ii' Tap"),
            ("açıktır", "A CH I' K T I Tap"), ("taksi", "T A K S Ii'"), ("jale", "ZH A L E'"), ("", ""),
        ] {
            assert_eq!(sounds(text), want, "{text}");
        }
    }

    #[test]
    fn every_letter_and_number_has_its_words() {
        for ch in "abcçdefgğhıijklmnoöpqrsştuüvwxyz".chars() {
            assert!(!sounds(letter(ch)).is_empty(), "{ch}");
        }
        let words = |n| { let mut all = Vec::new(); number(n, &mut |w| all.push(w.to_owned())); all.join(" ") };
        assert_eq!(words(0), "sıfır");
        assert_eq!(words(1000), "bin");
        assert_eq!(words(1_001_100), "bir milyon bin yüz");
        assert_eq!(words(21_342), "yirmi bir bin üç yüz kırk iki");
        assert_eq!(words(101_000), "yüz bir bin");
    }
}
