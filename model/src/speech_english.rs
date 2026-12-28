//! How English words are said (ADR-0460): the common ones that follow no rule
//! from a list, all others letter by letter as the trees of
//! `english_speech.bin` tell. `scripts/build_english_speech.py` has its layout.

use crate::speech_sounds::{Said, Sound};

static DATA: &[u8] = include_bytes!("english_speech.bin");

/// Letters of the longest word, and the most sounds of one.
pub const LETTERS: usize = 31;

const PLACES: [isize; 8] = [-4, -3, -2, -1, 1, 2, 3, 4];

fn half(at: usize) -> usize {
    DATA.get(at..at + 2).map_or(0, |b| usize::from(u16::from_le_bytes([b[0], b[1]])))
}

fn whole(at: usize) -> usize {
    half(at) | half(at + 2) << 16
}

/// Where the parts of the data begin: pieces, trees, words and the end.
fn parts() -> (usize, usize, usize, usize) {
    let pieces = 16 + 26 * 4;
    let trees = pieces + 2 * half(4);
    let words = trees + 2 * whole(6);
    (pieces, trees, words, words + whole(12))
}

fn said(code: u8) -> Said {
    let sound = Sound::from_code(code & 0x3f);
    let stress = match code >> 6 {
        1 => 2,
        2 => 1,
        _ => 0,
    };
    let sound = if sound == Sound::AH && stress == 0 { Sound::AX } else { sound };
    Said { stress, ..Said::new(sound) }
}

/// The sounds a listed word has.
fn listed(word: &[u8]) -> Option<&'static [u8]> {
    let (_, _, mut at, end) = parts();
    while at < end {
        let letters = usize::from(*DATA.get(at)?);
        let name = DATA.get(at + 1..at + 1 + letters)?;
        let sounds = at + 2 + letters;
        let count = usize::from(*DATA.get(sounds - 1)?);
        if name == word {
            return DATA.get(sounds..sounds + count);
        }
        if name > word {
            return None;
        }
        at = sounds + count;
    }
    None
}

/// Say `word`, small letters a to z.
pub fn word(word: &[u8], each: &mut dyn FnMut(Said)) {
    if let Some(sounds) = listed(word) {
        sounds.iter().for_each(|&code| each(said(code)));
        return;
    }
    let (pieces, trees, _, _) = parts();
    let mut last = Sound::Pause;
    for (n, &letter) in word.iter().enumerate() {
        let Some(tree) = letter.checked_sub(b'a').filter(|&n| n < 26) else { continue };
        let mut at = whole(16 + 4 * usize::from(tree));
        // No tree is nearly as deep.
        for _ in 0..4096 {
            let node = half(trees + 2 * at);
            if node & 0x8000 != 0 {
                for code in 0..2 {
                    let code = DATA.get(pieces + 2 * (node & 0x7fff) + code).copied().unwrap_or(0);
                    let sound = said(code);
                    // Two letters may each have been given what both stand for.
                    if code != 0 && (sound.sound != last || sound.sound.vowel()) {
                        each(sound);
                        last = sound.sound;
                    }
                }
                break;
            }
            let near = n.checked_add_signed(PLACES[(node / 27).min(7)]).and_then(|n| word.get(n));
            let near = near.map_or(0, |b| usize::from(b.wrapping_sub(b'a')) + 1);
            at += if near == node % 27 { 2 } else { 2 + half(trees + 2 * at + 2) };
        }
    }
}

/// The names of the letters.
pub fn letter(letter: u8, each: &mut dyn FnMut(Said)) {
    use Sound::*;
    let name: &[Sound] = match letter {
        b'a' => &[EY],
        b'b' => &[B, IY],
        b'c' => &[S, IY],
        b'd' => &[D, IY],
        b'e' => &[IY],
        b'f' => &[EH, F],
        b'g' => &[JH, IY],
        b'h' => &[EY, CH],
        b'i' => &[AY],
        b'j' => &[JH, EY],
        b'k' => &[K, EY],
        b'l' => &[EH, L],
        b'm' => &[EH, M],
        b'n' => &[EH, N],
        b'o' => &[OW],
        b'p' => &[P, IY],
        b'q' => &[K, Y, UW],
        b'r' => &[AA, R],
        b's' => &[EH, S],
        b't' => &[T, IY],
        b'u' => &[Y, UW],
        b'v' => &[V, IY],
        b'w' => &[D, AH, B, AX, L, Y, UW],
        b'x' => &[EH, K, S],
        b'y' => &[W, AY],
        _ => &[Z, IY],
    };
    for &sound in name {
        each(Said { stress: if sound.vowel() && sound != AX { 2 } else { 0 }, ..Said::new(sound) });
    }
}

const SMALL: [&str; 20] = [
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve", "thirteen",
    "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen",
];
const TENS: [&str; 8] = ["twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];
const LARGE: [&str; 6] = ["", "thousand", "million", "billion", "trillion", "quadrillion"];

/// The words of a number below a quintillion.
pub fn number(n: u64, each: &mut dyn FnMut(&str)) {
    if n == 0 {
        return each(SMALL[0]);
    }
    for (power, large) in LARGE.iter().enumerate().rev() {
        let group = (n / 1000u64.pow(power as u32) % 1000) as usize;
        if group == 0 {
            continue;
        }
        if group >= 100 {
            each(SMALL[group / 100]);
            each("hundred");
        }
        let rest = group % 100;
        if rest >= 20 {
            each(TENS[rest / 10 - 2]);
        }
        if rest > 0 && rest < 20 || rest >= 20 && rest % 10 > 0 {
            each(SMALL[if rest < 20 { rest } else { rest % 10 }]);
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
        word(text.as_bytes(), &mut |s| out.push(format!("{:?}{}", s.sound, ["", "2", "1"][usize::from(s.stress)])));
        out.join(" ")
    }

    #[test]
    fn listed_words_and_others_are_said_as_the_dictionary_has_them() {
        for (text, want) in [
            ("the", "DH AX"), ("one", "W AH1 N"), ("wolf", "W UH1 L F"), ("settings", "S EH1 T IH NG Z"),
            ("keyboard", "K IY1 B AO2 R D"), ("window", "W IH1 N D OW"), ("folder", "F OW1 L D ER"),
            ("closed", "K L OW1 Z D"), ("magnifier", "M AE1 G N AX F AY2 ER"), ("strengthen", "S T R EH1 NG TH AX N"),
        ] {
            assert_eq!(sounds(text), want, "{text}");
        }
    }

    #[test]
    fn the_data_is_whole_and_any_letters_end() {
        let (_, trees, mut at, end) = parts();
        assert_eq!((&DATA[..4], end), (&b"WSE1"[..], DATA.len()));
        assert!(trees < at);
        // The words are in order, or some would never be found.
        let (mut count, mut last): (usize, &[u8]) = (0, b"");
        while at < end {
            let letters = usize::from(DATA[at]);
            let name = &DATA[at + 1..at + 1 + letters];
            assert!(name > last && letters <= LETTERS);
            (last, count) = (name, count + 1);
            at += 2 + letters + usize::from(DATA[at + 1 + letters]);
        }
        assert_eq!(count, half(10));
        for n in 0..20_000u32 {
            let text: Vec<u8> = (0..n % 13).map(|k| b'a' + (n.wrapping_mul(2_654_435_761).rotate_left(5 * k) % 26) as u8).collect();
            let mut count = 0;
            word(&text, &mut |s| { assert_ne!(s.sound, Sound::Pause); count += 1 });
            assert!(count <= 2 * text.len() || listed(&text).is_some());
        }
    }

    #[test]
    fn numbers_are_words() {
        let words = |n| { let mut all = Vec::new(); number(n, &mut |w| all.push(w.to_owned())); all.join(" ") };
        assert_eq!(words(0), "zero");
        assert_eq!(words(115), "one hundred fifteen");
        assert_eq!(words(90_000), "ninety thousand");
        assert_eq!(words(4_000_021), "four million twenty one");
        assert_eq!(words(1_280_342), "one million two hundred eighty thousand three hundred forty two");
    }
}
