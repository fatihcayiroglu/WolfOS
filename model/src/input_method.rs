//! Writing Korean, Japanese and Chinese on a keyboard (ADR-0452).
//!
//! An [`InputMethod`] stands between the keymap and the window with the
//! focus. It takes the keys that make up a word, shows the word as it
//! grows ([`InputMethod::shown`]) with others it could be
//! ([`InputMethod::choice`]), and gives finished text for the window. Keys it
//! has no use for go on to the window as ever.
//!
//! - Hangul joins the letters of the two-set layout into syllables.
//! - Kana turns Roman letters into kana; Space turns the kana into words.
//! - Pinyin offers the Chinese words and sentences of the letters typed.

use crate::key_layouts::Method;
use crate::words::{LONGEST, List, Reader, WORDS, Words};

/// Choices shown at once, picked by the digits 1 to 9.
pub const PAGE: usize = 9;
/// The most choices found for one reading.
const CHOICES: usize = 270;
/// How many words that go on from the letters typed are looked through.
const AHEAD: usize = 256;
/// Characters of finished text one key gives at most.
pub const TEXT: usize = 128;
/// Letters typed and not finished yet.
const LETTERS: usize = LONGEST;
/// The long mark's key in a Japanese reading, after the kana from U+3041.
const LONG: u8 = 0x57;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stroke {
    /// A character, typed without Ctrl or Alt.
    Char(char),
    Space,
    Enter,
    Escape,
    Backspace,
    Up,
    Down,
    PageUp,
    PageDown,
    /// Any other key.
    Other,
}

/// What became of a key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Taken {
    /// Not a key for the input method: the window gets it, after any
    /// finished text.
    No,
    /// The input method used it.
    Yes,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Choice {
    /// The likeliest row of words for the whole text.
    Sentence,
    /// A word, for the first so many keys.
    Word(u32),
    /// The kana as typed, or as katakana.
    Hiragana,
    Katakana,
}

/// The words to choose from, and what reading them is worked out in. Without
/// word lists, letters and kana can still be written.
pub struct Lists<'a> {
    pub words: Words<'a>,
    pub reader: &'a mut Reader,
}

pub struct InputMethod {
    method: Option<Method>,
    /// Pinyin letters, or the kana so far as their keys.
    keys: [u8; LETTERS],
    len: usize,
    /// Roman letters that are no kana yet.
    roman: [u8; 4],
    waiting: usize,
    /// The syllable being written: its first, middle and last letters, as
    /// numbers from 1; 0 for none.
    hangul: [u8; 3],
    /// Text chosen for the keys before, still to be finished.
    done: Text,
    choices: [Choice; CHOICES],
    count: usize,
    selected: usize,
    row: [u32; WORDS],
    words_in_row: usize,
    row_keys: usize,
}

/// Finished text, for the window.
#[derive(Clone, Copy)]
pub struct Text {
    chars: [char; TEXT],
    len: usize,
}

impl Text {
    pub const EMPTY: Self = Self { chars: ['\0'; TEXT], len: 0 };

    pub fn chars(&self) -> &[char] {
        &self.chars[..self.len]
    }

    fn push(&mut self, ch: char) {
        if let Some(place) = self.chars.get_mut(self.len) {
            *place = ch;
            self.len += 1;
        }
    }

    fn put(&mut self, chars: impl IntoIterator<Item = char>) {
        chars.into_iter().for_each(|ch| self.push(ch));
    }
}

/// The letters of the two-set layout, by their Latin keys: consonants as
/// their number among the 19 first ones, vowels as theirs among the 21.
fn jamo(key: char) -> Option<(bool, u8)> {
    const FIRST: &[u8; 19] = b"rRseEfaqQtTdwWczxvg";
    const MIDDLE: [&[u8]; 21] = [
        b"k", b"o", b"i", b"O", b"j", b"p", b"u", b"P", b"h", b"hk", b"ho", b"hl", b"y", b"n", b"nj", b"np", b"nl", b"b", b"m", b"ml", b"l",
    ];
    let byte = u8::try_from(key).ok()?;
    let first = |byte: u8| FIRST.iter().position(|&key| key == byte);
    let middle = |byte: u8| MIDDLE.iter().position(|keys| *keys == [byte]);
    // Shift does nothing for a letter with one form.
    for byte in [byte, byte.to_ascii_lowercase()] {
        if let Some(at) = first(byte) {
            return Some((false, at as u8 + 1));
        }
        if let Some(at) = middle(byte) {
            return Some((true, at as u8 + 1));
        }
    }
    None
}

/// The vowel two vowels make, all as numbers from 1.
fn joined_vowel(a: u8, b: u8) -> Option<u8> {
    Some(match (a, b) {
        (9, 1) => 10,   // ㅗㅏ ㅘ
        (9, 2) => 11,   // ㅗㅐ ㅙ
        (9, 21) => 12,  // ㅗㅣ ㅚ
        (14, 5) => 15,  // ㅜㅓ ㅝ
        (14, 6) => 16,  // ㅜㅔ ㅞ
        (14, 21) => 17, // ㅜㅣ ㅟ
        (19, 21) => 20, // ㅡㅣ ㅢ
        _ => return None,
    })
}

/// The number of a first consonant as a last one, if it can be one.
fn as_last(first: u8) -> Option<u8> {
    const LAST: [u8; 19] = [1, 2, 4, 7, 0, 8, 16, 17, 0, 19, 20, 21, 22, 0, 23, 24, 25, 26, 27];
    LAST.get(usize::from(first).checked_sub(1)?).copied().filter(|&last| last != 0)
}

/// Last consonants of two letters: the two as last ones, and both as one.
const DOUBLE: [(u8, u8, u8); 11] = [
    (1, 19, 3), (4, 22, 5), (4, 27, 6), (8, 1, 9), (8, 16, 10), (8, 17, 11), (8, 19, 12), (8, 25, 13), (8, 26, 14), (8, 27, 15), (17, 19, 18),
];

fn last_as_first(last: u8) -> u8 {
    (1..=19).find(|&first| as_last(first) == Some(last)).unwrap_or(0)
}

/// A syllable, or one of its letters alone.
fn syllable([first, middle, last]: [u8; 3]) -> Option<char> {
    // The letters as they are written alone, in the order of their numbers.
    const FIRST: [char; 19] = ['ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ'];
    match (first, middle) {
        (0, 0) => None,
        (first, 0) => FIRST.get(usize::from(first) - 1).copied(),
        (0, middle) => char::from_u32('ㅏ' as u32 + u32::from(middle) - 1),
        _ => char::from_u32(0xac00 + ((u32::from(first) - 1) * 21 + u32::from(middle) - 1) * 28 + u32::from(last)),
    }
}

/// The kana of a Roman syllable, as keys.
fn kana(roman: &[u8]) -> Option<&'static str> {
    const SYLLABLES: &[(&[u8], &str)] = &[
        (b"a", "あ"), (b"i", "い"), (b"u", "う"), (b"e", "え"), (b"o", "お"),
        (b"ka", "か"), (b"ki", "き"), (b"ku", "く"), (b"ke", "け"), (b"ko", "こ"),
        (b"ga", "が"), (b"gi", "ぎ"), (b"gu", "ぐ"), (b"ge", "げ"), (b"go", "ご"),
        (b"sa", "さ"), (b"si", "し"), (b"shi", "し"), (b"su", "す"), (b"se", "せ"), (b"so", "そ"),
        (b"za", "ざ"), (b"zi", "じ"), (b"ji", "じ"), (b"zu", "ず"), (b"ze", "ぜ"), (b"zo", "ぞ"),
        (b"ta", "た"), (b"ti", "ち"), (b"chi", "ち"), (b"tu", "つ"), (b"tsu", "つ"), (b"te", "て"), (b"to", "と"),
        (b"da", "だ"), (b"di", "ぢ"), (b"du", "づ"), (b"de", "で"), (b"do", "ど"),
        (b"na", "な"), (b"ni", "に"), (b"nu", "ぬ"), (b"ne", "ね"), (b"no", "の"),
        (b"ha", "は"), (b"hi", "ひ"), (b"hu", "ふ"), (b"fu", "ふ"), (b"he", "へ"), (b"ho", "ほ"),
        (b"ba", "ば"), (b"bi", "び"), (b"bu", "ぶ"), (b"be", "べ"), (b"bo", "ぼ"),
        (b"pa", "ぱ"), (b"pi", "ぴ"), (b"pu", "ぷ"), (b"pe", "ぺ"), (b"po", "ぽ"),
        (b"ma", "ま"), (b"mi", "み"), (b"mu", "む"), (b"me", "め"), (b"mo", "も"),
        (b"ya", "や"), (b"yu", "ゆ"), (b"yo", "よ"),
        (b"ra", "ら"), (b"ri", "り"), (b"ru", "る"), (b"re", "れ"), (b"ro", "ろ"),
        (b"wa", "わ"), (b"wi", "うぃ"), (b"we", "うぇ"), (b"wo", "を"), (b"n'", "ん"), (b"xn", "ん"),
        (b"kya", "きゃ"), (b"kyu", "きゅ"), (b"kyo", "きょ"), (b"gya", "ぎゃ"), (b"gyu", "ぎゅ"), (b"gyo", "ぎょ"),
        (b"sya", "しゃ"), (b"syu", "しゅ"), (b"syo", "しょ"), (b"sha", "しゃ"), (b"shu", "しゅ"), (b"sho", "しょ"), (b"she", "しぇ"),
        (b"zya", "じゃ"), (b"zyu", "じゅ"), (b"zyo", "じょ"), (b"ja", "じゃ"), (b"ju", "じゅ"), (b"jo", "じょ"), (b"je", "じぇ"),
        (b"jya", "じゃ"), (b"jyu", "じゅ"), (b"jyo", "じょ"),
        (b"tya", "ちゃ"), (b"tyu", "ちゅ"), (b"tyo", "ちょ"), (b"cha", "ちゃ"), (b"chu", "ちゅ"), (b"cho", "ちょ"), (b"che", "ちぇ"),
        (b"nya", "にゃ"), (b"nyu", "にゅ"), (b"nyo", "にょ"), (b"hya", "ひゃ"), (b"hyu", "ひゅ"), (b"hyo", "ひょ"),
        (b"bya", "びゃ"), (b"byu", "びゅ"), (b"byo", "びょ"), (b"pya", "ぴゃ"), (b"pyu", "ぴゅ"), (b"pyo", "ぴょ"),
        (b"mya", "みゃ"), (b"myu", "みゅ"), (b"myo", "みょ"), (b"rya", "りゃ"), (b"ryu", "りゅ"), (b"ryo", "りょ"),
        (b"fa", "ふぁ"), (b"fi", "ふぃ"), (b"fe", "ふぇ"), (b"fo", "ふぉ"), (b"va", "ゔぁ"), (b"vi", "ゔぃ"), (b"vu", "ゔ"), (b"ve", "ゔぇ"), (b"vo", "ゔぉ"),
        (b"thi", "てぃ"), (b"dhi", "でぃ"), (b"twu", "とぅ"), (b"dwu", "どぅ"), (b"tsa", "つぁ"), (b"tse", "つぇ"), (b"tso", "つぉ"),
        (b"xa", "ぁ"), (b"xi", "ぃ"), (b"xu", "ぅ"), (b"xe", "ぇ"), (b"xo", "ぉ"), (b"xya", "ゃ"), (b"xyu", "ゅ"), (b"xyo", "ょ"), (b"xtu", "っ"), (b"xwa", "ゎ"),
    ];
    SYLLABLES.iter().find(|(name, _)| *name == roman).map(|&(_, kana)| kana)
}

fn key_of(kana: char) -> u8 {
    if kana == 'ー' { LONG } else { (kana as u32).wrapping_sub(0x3040) as u8 }
}

fn hiragana(key: u8) -> char {
    if key == LONG { 'ー' } else { char::from_u32(0x3040 + u32::from(key)).unwrap_or(' ') }
}

fn katakana(key: u8) -> char {
    if key == LONG { 'ー' } else { char::from_u32(0x30a0 + u32::from(key)).unwrap_or(' ') }
}

/// The punctuation of Chinese and Japanese texts, on the keys that have it
/// in Latin ones.
fn punctuation(method: Method, ch: char) -> Option<char> {
    Some(match (method, ch) {
        (Method::Kana, ',') => '、',
        (Method::Kana, '-') => 'ー',
        (Method::Kana, '[') => '「',
        (Method::Kana, ']') => '」',
        (Method::Kana, '/') => '・',
        (Method::Pinyin, ',') => '，',
        (Method::Pinyin, '\\') => '、',
        (Method::Pinyin, ';') => '；',
        (Method::Pinyin, '<') => '《',
        (Method::Pinyin, '>') => '》',
        (Method::Pinyin | Method::Kana, '.') => '。',
        (Method::Pinyin | Method::Kana, '?') => '？',
        (Method::Pinyin | Method::Kana, '!') => '！',
        (Method::Pinyin | Method::Kana, ':') => '：',
        (Method::Pinyin | Method::Kana, '(') => '（',
        (Method::Pinyin | Method::Kana, ')') => '）',
        _ => return None,
    })
}

impl InputMethod {
    pub const fn new() -> Self {
        Self {
            method: None,
            keys: [0; LETTERS],
            len: 0,
            roman: [0; 4],
            waiting: 0,
            hangul: [0; 3],
            done: Text::EMPTY,
            choices: [Choice::Sentence; CHOICES],
            count: 0,
            selected: 0,
            row: [0; WORDS],
            words_in_row: 0,
            row_keys: 0,
        }
    }

    pub fn method(&self) -> Option<Method> {
        self.method
    }

    /// Use another method, or none. What was being written is dropped:
    /// [`finish`](Self::finish) it first to keep it.
    pub fn set_method(&mut self, method: Option<Method>) {
        self.method = method;
        self.clear();
    }

    pub fn clear(&mut self) {
        (self.len, self.waiting, self.hangul, self.done) = (0, 0, [0; 3], Text::EMPTY);
        (self.count, self.selected, self.words_in_row, self.row_keys) = (0, 0, 0, 0);
    }

    /// Whether there is text that is not finished.
    pub fn writing(&self) -> bool {
        self.len + self.waiting + self.done.len > 0 || self.hangul != [0; 3]
    }

    fn list(&self) -> List {
        if self.method == Some(Method::Pinyin) { List::Chinese } else { List::Japanese }
    }

    /// The text being written, as it is shown.
    pub fn shown(&self) -> Text {
        let mut text = self.done;
        match self.method {
            Some(Method::Hangul) => text.put(syllable(self.hangul)),
            Some(Method::Pinyin) => text.put(self.keys[..self.len].iter().map(|&key| char::from(key))),
            Some(Method::Kana) => {
                text.put(self.keys[..self.len].iter().map(|&key| hiragana(key)));
                text.put(self.roman[..self.waiting].iter().map(|&key| char::from(key)));
            }
            None => {}
        }
        text
    }

    /// How many choices there are, and which is selected.
    pub fn choices(&self) -> (usize, usize) {
        (self.count, self.selected)
    }

    /// The text of a choice.
    pub fn choice(&self, words: &Words, at: usize) -> Text {
        let mut text = Text::EMPTY;
        if let Some(&choice) = self.choices[..self.count].get(at) {
            self.write(words, choice, &mut text);
        }
        text
    }

    /// Put a choice's text at the end of `text`: how many keys it is for.
    fn write(&self, words: &Words, choice: Choice, text: &mut Text) -> usize {
        match choice {
            Choice::Sentence => {
                for &place in &self.row[..self.words_in_row] {
                    text.put(words.at(place).into_iter().flat_map(|word| word.text.chars()));
                }
                self.row_keys
            }
            Choice::Word(place) => {
                let Some(word) = words.at(place) else { return self.len };
                text.put(word.text.chars());
                // A word longer than what was typed is for all of it.
                word.key.len().min(self.len)
            }
            Choice::Hiragana => {
                text.put(self.keys[..self.len].iter().map(|&key| hiragana(key)));
                self.len
            }
            Choice::Katakana => {
                text.put(self.keys[..self.len].iter().map(|&key| katakana(key)));
                self.len
            }
        }
    }

    fn offer(&mut self, choice: Choice) {
        if self.count < CHOICES && !self.choices[..self.count].contains(&choice) {
            self.choices[self.count] = choice;
            self.count += 1;
        }
    }

    /// Offer the words with these keys, those chosen before first. A word
    /// that is there as several kinds is offered as the first of them;
    /// those with other keys come before the choice `first`.
    fn offer_words(&mut self, lists: &Lists<'_>, list: List, keys: &[u8], first: usize) {
        for chosen in [true, false] {
            for word in lists.words.with(list, keys).take(CHOICES) {
                let held = |choice: &Choice| matches!(choice, Choice::Word(place) if lists.words.at(*place).is_some_and(|other| other.text == word.text));
                if lists.reader.chosen(word.place) == chosen && !self.choices[first..self.count].iter().any(held) {
                    self.offer(Choice::Word(word.place));
                }
            }
        }
    }

    /// Find what the keys can be, the likeliest first.
    fn search(&mut self, lists: &mut Lists<'_>) {
        (self.count, self.selected, self.words_in_row, self.row_keys) = (0, 0, 0, 0);
        if self.len == 0 {
            return;
        }
        let (list, keys, len) = (self.list(), self.keys, self.len);
        let keys = &keys[..len];
        (self.words_in_row, self.row_keys) = lists.words.read(list, keys, lists.reader, &mut self.row);
        if self.words_in_row == 1 && self.row_keys == len {
            self.offer(Choice::Word(self.row[0]));
        } else if self.words_in_row > 1 {
            self.offer(Choice::Sentence);
        }
        self.offer_words(lists, list, keys, 0);
        if list == List::Japanese {
            // The kana themselves, where no word is just them.
            for kana in [Choice::Hiragana, Choice::Katakana] {
                let mut text = Text::EMPTY;
                self.write(&lists.words, kana, &mut text);
                if !(0..self.count).any(|at| self.choice(&lists.words, at).chars() == text.chars()) {
                    self.offer(kana);
                }
            }
        } else {
            // Words the letters may be the beginning of, the likeliest five.
            let mut ahead = [None; 5];
            for word in lists.words.beginning(list, keys, AHEAD) {
                let mut word = Some((word.cost, word.place));
                for place in &mut ahead {
                    if place.is_none_or(|held: (i16, u32)| word.is_some_and(|word| word < held)) {
                        core::mem::swap(place, &mut word);
                    }
                }
            }
            ahead.into_iter().flatten().for_each(|(_, place)| self.offer(Choice::Word(place)));
        }
        for part in (1..len).rev() {
            self.offer_words(lists, list, &keys[..part], self.count);
        }
    }

    /// Take a choice: its text is finished if it is for all the keys, and
    /// otherwise waits while the rest is chosen.
    fn take(&mut self, lists: &mut Lists<'_>, at: usize, out: &mut Text) {
        let Some(&choice) = self.choices[..self.count].get(at) else { return };
        let mut done = self.done;
        let used = self.write(&lists.words, choice, &mut done).clamp(1, self.len.max(1));
        if let Choice::Word(place) = choice {
            lists.reader.choose(place);
        }
        self.keys.copy_within(used..self.len, 0);
        self.len -= used.min(self.len);
        self.done = done;
        if self.len == 0 {
            out.put(done.chars().iter().copied());
            self.clear();
        } else {
            self.search(lists);
        }
    }

    /// Finish what is being written as it stands: the window it is for is
    /// losing the focus, or another key follows.
    pub fn finish(&mut self, lists: &mut Lists<'_>, out: &mut Text) {
        match self.method {
            Some(Method::Kana) => {
                self.end_roman();
                if self.count > 0 {
                    while self.count > 0 {
                        self.take(lists, self.selected, out);
                    }
                    return;
                }
                out.put(self.shown().chars().iter().copied());
            }
            _ => out.put(self.shown().chars().iter().copied()),
        }
        self.clear();
    }

    /// One key press. Finished text is added to `out`.
    pub fn key(&mut self, lists: &mut Lists<'_>, stroke: Stroke, out: &mut Text) -> Taken {
        let Some(method) = self.method else { return Taken::No };
        // Text goes to the window before it could be too long to hold.
        if self.done.len + self.len + 8 > TEXT {
            self.finish(lists, out);
        }
        match method {
            Method::Hangul => self.hangul_key(stroke, out),
            Method::Kana => self.kana_key(lists, stroke, out),
            Method::Pinyin => self.pinyin_key(lists, stroke, out),
        }
    }

    fn hangul_key(&mut self, stroke: Stroke, out: &mut Text) -> Taken {
        if stroke == Stroke::Backspace && self.hangul != [0; 3] {
            let [first, middle, last] = &mut self.hangul;
            // One letter at a time: a double one loses its second half.
            if *last != 0 {
                *last = DOUBLE.iter().find(|double| double.2 == *last).map_or(0, |double| double.0);
            } else if *middle != 0 {
                *middle = (1..=21).find(|&a| (1..=21).any(|b| joined_vowel(a, b) == Some(*middle))).unwrap_or(0);
            } else {
                *first = 0;
            }
            return Taken::Yes;
        }
        let letter = match stroke {
            Stroke::Char(ch) => jamo(ch),
            _ => None,
        };
        let Some((vowel, letter)) = letter else {
            out.put(syllable(self.hangul));
            self.hangul = [0; 3];
            return Taken::No;
        };
        let [first, middle, last] = self.hangul;
        if vowel {
            if last != 0 {
                // The last consonant begins the next syllable instead.
                let (stays, goes) = DOUBLE.iter().find(|double| double.2 == last).map_or((0, last), |double| (double.0, double.1));
                out.put(syllable([first, middle, stays]));
                self.hangul = [last_as_first(goes), letter, 0];
            } else if middle == 0 {
                self.hangul[1] = letter;
            } else if let Some(both) = joined_vowel(middle, letter) {
                self.hangul[1] = both;
            } else {
                out.put(syllable(self.hangul));
                self.hangul = [0, letter, 0];
            }
            return Taken::Yes;
        }
        let as_last = as_last(letter);
        if first != 0 && middle != 0 && last == 0 && as_last.is_some() {
            self.hangul[2] = as_last.unwrap_or(0);
        } else if let Some(both) = DOUBLE.iter().find(|double| last != 0 && double.0 == last && Some(double.1) == as_last) {
            self.hangul[2] = both.2;
        } else {
            out.put(syllable(self.hangul));
            self.hangul = [letter, 0, 0];
        }
        Taken::Yes
    }

    /// Selecting among the choices; None for keys that don't.
    fn choosing(&mut self, lists: &mut Lists<'_>, stroke: Stroke, out: &mut Text) -> Option<Taken> {
        if self.count == 0 {
            return None;
        }
        let page = self.selected - self.selected % PAGE;
        match stroke {
            Stroke::Char(ch @ '1'..='9') => {
                let at = page + (ch as usize - '1' as usize);
                if at < self.count {
                    self.take(lists, at, out);
                }
            }
            Stroke::Down => self.selected = (self.selected + 1) % self.count,
            Stroke::Up => self.selected = (self.selected + self.count - 1) % self.count,
            Stroke::PageDown if page + PAGE < self.count => self.selected = page + PAGE,
            Stroke::PageUp => self.selected = page.saturating_sub(PAGE),
            Stroke::PageDown => {}
            _ => return None,
        }
        Some(Taken::Yes)
    }

    fn pinyin_key(&mut self, lists: &mut Lists<'_>, stroke: Stroke, out: &mut Text) -> Taken {
        if let Some(taken) = self.choosing(lists, stroke, out) {
            return taken;
        }
        match stroke {
            Stroke::Char(ch @ 'a'..='z') => {
                if self.len == LETTERS {
                    return Taken::Yes;
                }
                self.keys[self.len] = ch as u8;
                self.len += 1;
                self.search(lists);
                Taken::Yes
            }
            Stroke::Char(ch) => {
                self.first(lists, out);
                match punctuation(Method::Pinyin, ch) {
                    Some(mark) => {
                        out.push(mark);
                        Taken::Yes
                    }
                    None => Taken::No,
                }
            }
            _ if !self.writing() => Taken::No,
            Stroke::Space => {
                self.take(lists, self.selected, out);
                // Letters that are no reading at all go as they are.
                if self.count == 0 {
                    self.finish(lists, out);
                }
                Taken::Yes
            }
            Stroke::Enter => {
                self.finish(lists, out);
                Taken::Yes
            }
            Stroke::Escape => {
                self.clear();
                Taken::Yes
            }
            Stroke::Backspace => {
                if self.len > 0 {
                    self.len -= 1;
                }
                if self.len == 0 {
                    let done = self.done;
                    self.clear();
                    out.put(done.chars().iter().copied());
                } else {
                    self.search(lists);
                }
                Taken::Yes
            }
            _ => {
                self.finish(lists, out);
                Taken::No
            }
        }
    }

    /// Finish with the selected choices, all the way to the end.
    fn first(&mut self, lists: &mut Lists<'_>, out: &mut Text) {
        while self.count > 0 {
            self.take(lists, self.selected, out);
        }
        self.finish(lists, out);
    }

    /// Make what is left of the Roman letters kana: only an n can be.
    fn end_roman(&mut self) {
        if matches!(self.roman[..self.waiting], [b'n'] | [b'n', b'n']) {
            self.waiting = 0;
            self.add_kana("ん");
        }
    }

    fn add_kana(&mut self, kana: &str) {
        for ch in kana.chars() {
            if self.len < LETTERS {
                self.keys[self.len] = key_of(ch);
                self.len += 1;
            }
        }
    }

    fn kana_key(&mut self, lists: &mut Lists<'_>, stroke: Stroke, out: &mut Text) -> Taken {
        // With choices shown, letters begin the next word.
        if self.count > 0 {
            if let Some(taken) = self.choosing(lists, stroke, out) {
                return taken;
            }
            match stroke {
                Stroke::Space => {
                    self.selected = (self.selected + 1) % self.count;
                    return Taken::Yes;
                }
                Stroke::Enter => {
                    self.take(lists, self.selected, out);
                    return Taken::Yes;
                }
                Stroke::Escape | Stroke::Backspace => {
                    self.count = 0;
                    return Taken::Yes;
                }
                _ => self.first(lists, out),
            }
        }
        match stroke {
            Stroke::Char(ch) if ch.is_ascii_alphabetic() || (ch == '\'' && self.waiting > 0) => {
                self.roman_letter(ch.to_ascii_lowercase() as u8);
                Taken::Yes
            }
            Stroke::Char('-') if self.writing() => {
                self.end_roman();
                self.add_kana("ー");
                Taken::Yes
            }
            Stroke::Char(ch) => {
                self.finish(lists, out);
                match punctuation(Method::Kana, ch) {
                    Some(mark) => {
                        out.push(mark);
                        Taken::Yes
                    }
                    None => Taken::No,
                }
            }
            Stroke::Space if !self.writing() => {
                out.push('\u{3000}');
                Taken::Yes
            }
            _ if !self.writing() => Taken::No,
            Stroke::Space => {
                self.end_roman();
                self.waiting = 0;
                if lists.words.is_empty() || self.len == 0 {
                    self.finish(lists, out);
                } else {
                    self.search(lists);
                }
                Taken::Yes
            }
            Stroke::Enter => {
                self.finish(lists, out);
                Taken::Yes
            }
            Stroke::Escape => {
                self.clear();
                Taken::Yes
            }
            Stroke::Backspace => {
                if self.waiting > 0 {
                    self.waiting -= 1;
                } else {
                    self.len = self.len.saturating_sub(1);
                }
                Taken::Yes
            }
            _ => {
                self.finish(lists, out);
                Taken::No
            }
        }
    }

    fn roman_letter(&mut self, letter: u8) {
        // Two n are an n alone, whose second one may begin a syllable.
        if self.roman[..self.waiting] == *b"nn" {
            self.add_kana("ん");
            self.waiting = usize::from(matches!(letter, b'a' | b'i' | b'u' | b'e' | b'o' | b'y'));
        }
        // A doubled consonant is a small tsu, an n before one is an n.
        if let [.., last] = self.roman[..self.waiting] {
            let consonant = !matches!(letter, b'a' | b'i' | b'u' | b'e' | b'o' | b'\'');
            if last == b'n' && self.waiting == 1 && consonant && letter != b'n' && letter != b'y' {
                self.waiting = 0;
                self.add_kana("ん");
            } else if self.waiting == 1 && consonant && (last == letter && letter != b'n' || last == b't' && letter == b'c') {
                self.waiting = 0;
                self.add_kana("っ");
            }
        }
        if self.waiting == self.roman.len() {
            // No syllable is so long: begin again with this letter.
            self.waiting = 0;
        }
        self.roman[self.waiting] = letter;
        self.waiting += 1;
        if let Some(kana) = kana(&self.roman[..self.waiting]) {
            self.waiting = 0;
            self.add_kana(kana);
        }
    }
}

impl Default for InputMethod {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::words::tests::WORDS_FILE;

    struct Typist {
        input: Box<InputMethod>,
        words: Words<'static>,
        reader: Box<Reader>,
        text: String,
        passed: Vec<Stroke>,
    }

    impl Typist {
        fn new(method: Method) -> Self {
            let mut input = Box::new(InputMethod::new());
            input.set_method(Some(method));
            Self { input, words: Words::find(WORDS_FILE).unwrap(), reader: Box::new(Reader::new()), text: String::new(), passed: Vec::new() }
        }

        fn press(&mut self, stroke: Stroke) -> &mut Self {
            let mut out = Text::EMPTY;
            let taken = self.input.key(&mut Lists { words: self.words, reader: &mut self.reader }, stroke, &mut out);
            self.text.extend(out.chars());
            if taken == Taken::No {
                self.passed.push(stroke);
            }
            self
        }

        fn letters(&mut self, text: &str) -> &mut Self {
            for ch in text.chars() {
                self.press(if ch == ' ' { Stroke::Space } else { Stroke::Char(ch) });
            }
            self
        }

        fn shown(&self) -> String {
            self.input.shown().chars().iter().collect()
        }

        fn choices(&self) -> Vec<String> {
            (0..self.input.choices().0).map(|at| self.input.choice(&self.words, at).chars().iter().collect()).collect()
        }
    }

    #[test]
    fn korean_letters_join_into_syllables() {
        for (keys, want) in [
            ("dkssudgktpdy", "안녕하세요"),
            ("gksrnr", "한국"),
            ("gksrmf", "한글"),
            // A last consonant goes to the vowel after it, half of a double one too.
            ("rkqtdl", "값이"),
            ("rkqtl", "갑시"),
            ("ekfr", "닭"),
            ("ekfrl", "달기"),
            ("dhkdnj", "와워"),
            ("dmltk", "의사"),
            ("Rkcl", "까치"),
            ("Wkwmd", "짜증"),
            ("QKr", "빡"),
            // Letters that make no syllable stay as they are.
            ("rrk", "ㄱ가"),
            ("kk", "ㅏㅏ"),
            ("rkEk", "가따"),
        ] {
            let mut typist = Typist::new(Method::Hangul);
            typist.letters(keys).press(Stroke::Enter);
            assert_eq!(typist.text, want, "{keys}");
            assert_eq!(typist.passed, [Stroke::Enter]);
        }
        // Every last consonant can be typed, and Backspace takes it apart.
        for syllable in ['각', '갃', '갅', '갆', '갉', '갊', '갋', '갌', '갍', '갎', '갏', '값', '갛'] {
            assert!((0..28).any(|last| super::syllable([1, 1, last]) == Some(syllable)));
        }
        let mut typist = Typist::new(Method::Hangul);
        typist.letters("rhkfr");
        let mut seen = vec![typist.shown()];
        for _ in 0..5 {
            seen.push(typist.press(Stroke::Backspace).shown());
        }
        assert_eq!(seen, ["괅", "괄", "과", "고", "ㄱ", ""]);
        typist.press(Stroke::Backspace);
        assert_eq!((typist.text.as_str(), typist.passed.as_slice()), ("", &[Stroke::Backspace][..]));
    }

    #[test]
    fn roman_letters_become_kana_and_kana_words() {
        for (keys, want) in [
            ("nihongo", "にほんご"), ("konnichiha", "こんにちは"), ("gakkou", "がっこう"), ("shinnyuu", "しんにゅう"), ("shin'yuu", "しんゆう"), ("honnnin", "ほんにん"), ("sann", "さん"), ("kyouto", "きょうと"),
            ("ko-hi-", "こーひー"), ("matchi", "まっち"), ("hon'ya", "ほんや"), ("jixyunn", "じゅん"), ("tyotto", "ちょっと"), ("hon", "ほん"),
        ] {
            let mut typist = Typist::new(Method::Kana);
            typist.letters(keys).press(Stroke::Enter);
            assert_eq!(typist.text, want, "{keys}");
            assert!(typist.passed.is_empty());
        }
        let mut typist = Typist::new(Method::Kana);
        typist.letters("nihongowobennkyoushimasu ");
        assert_eq!(typist.choices()[0], "日本語を勉強します");
        typist.press(Stroke::Enter).letters(".");
        assert_eq!(typist.text, "日本語を勉強します。");
        // One key's choices are all different, whatever kinds of word they are.
        for keys in ["ni ", "ha ", "ki ", "ko "] {
            let mut choices = Typist::new(Method::Kana).letters(keys).choices();
            let all = choices.len();
            choices.sort();
            choices.dedup();
            assert!(choices.len() == all && all > 2, "{keys} {all}");
        }
        // Space goes on to the next choice, a letter takes the one selected.
        let mut typist = Typist::new(Method::Kana);
        typist.letters("kanji ");
        let choices = typist.choices();
        assert!(["漢字", "感じ", "かんじ", "カンジ"].iter().all(|word| choices.iter().any(|choice| choice == word)), "{choices:?}");
        typist.letters(" ").letters("ka");
        assert_eq!((typist.text.as_str(), typist.shown().as_str()), (choices[1].as_str(), "か"));
        // Escape goes back to the kana, and then drops them.
        typist.letters(" ").press(Stroke::Escape);
        assert_eq!((typist.input.choices().0, typist.shown().as_str()), (0, "か"));
        typist.press(Stroke::Escape);
        assert!(!typist.input.writing());
        // A part can be chosen, then the rest.
        let mut typist = Typist::new(Method::Kana);
        typist.letters("toukyoueki ");
        let at = typist.choices().iter().position(|choice| choice == "東京").unwrap();
        for _ in 0..at {
            typist.press(Stroke::Down);
        }
        typist.press(Stroke::Enter);
        assert_eq!((typist.text.as_str(), typist.shown().as_str()), ("", "東京えき"));
        typist.press(Stroke::Enter);
        assert!(typist.text.starts_with("東京") && typist.text.chars().count() == 3, "{}", typist.text);
    }

    #[test]
    fn pinyin_letters_become_chinese_words() {
        let mut typist = Typist::new(Method::Pinyin);
        typist.letters("nihao");
        assert_eq!((typist.shown().as_str(), typist.choices()[0].as_str()), ("nihao", "你好"));
        typist.letters(" ").letters(",");
        assert_eq!(typist.text, "你好，");
        // A digit picks from the page shown.
        let mut typist = Typist::new(Method::Pinyin);
        typist.letters("shi");
        let choices = typist.choices();
        assert!(choices.len() > 60, "{}", choices.len());
        typist.letters("3");
        assert_eq!(typist.text, choices[2]);
        // The word chosen last comes first the next time.
        typist.letters("shi");
        typist.press(Stroke::PageDown).letters("1");
        assert_eq!(typist.text, format!("{}{}", choices[2], choices[9]));
        typist.letters("shi");
        assert!(typist.choices()[..2].contains(&choices[9]), "{:?}", &typist.choices()[..4]);
        // Unfinished words are offered whole.
        let mut typist = Typist::new(Method::Pinyin);
        typist.letters("zhonggu");
        assert!(typist.choices().iter().take(8).any(|choice| choice == "中国"), "{:?}", typist.choices());
        // Enter leaves the letters, and Escape drops them.
        typist.press(Stroke::Enter);
        assert_eq!(typist.text, "zhonggu");
        typist.letters("xx").press(Stroke::Escape);
        assert!(!typist.input.writing());
        typist.press(Stroke::Enter);
        assert_eq!((typist.text.as_str(), typist.passed.as_slice()), ("zhonggu", &[Stroke::Enter][..]));
        // Parts, one after another.
        typist.letters("beijingdaxue");
        let at = typist.choices().iter().position(|choice| choice == "北京").unwrap();
        for _ in 0..at {
            typist.press(Stroke::Down);
        }
        typist.letters(" ");
        assert_eq!(typist.shown(), "北京daxue");
        typist.letters(" ");
        assert_eq!(typist.text, "zhonggu北京大学");
    }

    #[test]
    fn without_word_lists_letters_and_kana_can_still_be_written() {
        for (method, keys, want) in [(Method::Kana, "nihon ", "にほん"), (Method::Pinyin, "nihao ", "nihao"), (Method::Hangul, "rk", "가")] {
            let mut typist = Typist::new(method);
            typist.words = Words::NONE;
            typist.letters(keys);
            let mut out = Text::EMPTY;
            typist.input.finish(&mut Lists { words: Words::NONE, reader: &mut Reader::new() }, &mut out);
            typist.text.extend(out.chars());
            assert_eq!(typist.text, want);
        }
    }

    #[test]
    fn any_keys_in_any_order_keep_it_whole() {
        let mut seed = 0x51ed_270b_1f3a_95c7u64;
        let mut random = |n: u64| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; seed % n };
        for method in [Method::Hangul, Method::Kana, Method::Pinyin] {
            let mut typist = Typist::new(method);
            for _ in 0..6_000 {
                let stroke = match random(24) {
                    0 => Stroke::Space,
                    1 => Stroke::Enter,
                    2 => Stroke::Backspace,
                    3 => Stroke::Down,
                    4 => Stroke::Up,
                    5 => Stroke::PageDown,
                    6 => Stroke::PageUp,
                    7 if random(4) == 0 => Stroke::Escape,
                    8 if random(4) == 0 => Stroke::Other,
                    9 => Stroke::Char(char::from(b' ' + random(95) as u8)),
                    _ => Stroke::Char(char::from(b"aeiouangnhkstzy"[random(15) as usize])),
                };
                typist.press(stroke);
                let (count, selected) = typist.input.choices();
                assert!(count == 0 || selected < count);
                assert!(typist.shown().chars().count() < TEXT);
                if count > 0 {
                    assert!(!typist.input.choice(&typist.words, selected).chars().is_empty());
                }
            }
            assert!(typist.text.chars().count() > 500);
        }
    }
}
