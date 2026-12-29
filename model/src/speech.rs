//! Text said aloud, without a network, a service or a recording (ADR-0460).
//! A text is cut into phrases; each phrase's language is told by its words;
//! that language turns words, numbers and signs into sounds, and the voice
//! makes samples of them, a few milliseconds at a time, as they are needed.
//! Another language is one more module that turns words into sounds.

use crate::speech_english as english;
use crate::speech_sounds::{End, Phrase, SOUNDS, Said, Sound};
use crate::speech_turkish as turkish;
use crate::speech_voice::{OUT_FRAME, Voice};

/// The most text said at once, in bytes.
pub const TEXT: usize = 2048;

/// The speeds offered, in percent.
pub const RATES: [u16; 7] = [50, 75, 100, 150, 200, 300, 400];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    English,
    Turkish,
}

impl Language {
    pub const ALL: [Self; 2] = [Self::English, Self::Turkish];

    pub const fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Turkish => "tr",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::Turkish => "Türkçe",
        }
    }

    /// This language's of `all`, which has one for each in [`Self::ALL`]'s
    /// order: a language added is missed nowhere without the compiler saying so.
    pub const fn pick<T: Copy>(self, all: [T; Self::ALL.len()]) -> T {
        all[self as usize]
    }

    pub fn find(code: &[u8]) -> Option<Self> {
        Self::ALL.into_iter().find(|one| one.code().as_bytes() == code)
    }
}

/// Small words that tell a language.
const ENGLISH: [&str; 60] = [
    "the", "and", "of", "to", "in", "is", "for", "on", "off", "with", "no", "not", "file", "files", "folder", "window", "open", "close",
    "closed", "list", "text", "menu", "button", "buttons", "keyboard", "layout", "pointer", "speed", "volume", "screen", "scale",
    "output", "mute", "blank", "deleted", "space", "full", "stop", "capital", "end", "line", "program", "memory", "free", "started",
    "ended", "saved", "auto", "high", "contrast", "keys", "size", "reader", "help", "type", "commands", "command", "taskbar", "read", "from",
];
const TURKISH: [&str; 40] = [
    "ve", "bir", "bu", "ile", "da", "de", "ki", "mi", "ne", "var", "yok", "olarak", "daha", "gibi", "kadar", "sonra", "dosya", "dosyalar",
    "pencere", "liste", "metin", "evet", "ekran", "klavye", "ses", "silindi", "sonu", "program", "merhaba", "nokta", "virgül", "kapal",
    "yeni", "bilgisayar", "ben", "sen", "biz", "siz", "onlar", "belge",
];

/// Whether this is a letter of the Latin script, as these languages use it.
fn latin(ch: char) -> bool {
    ch.is_ascii_alphabetic() || matches!(ch, '\u{c0}'..='\u{17f}' | '\u{1e00}'..='\u{1eff}') && ch.is_alphabetic()
}

/// The letter without its marks; none for one that is two.
fn plain(ch: char) -> char {
    const FROM: &str = "àáâãäåāăąçćĉċčďđèéêëēĕėęěĝğġģĥħìíîïĩīĭįıĵķĺļľŀłñńņňòóôõöøōŏőŕŗřśŝşšţťŧùúûüũūŭůűųŵýÿŷźżž";
    const TO: &[u8] = b"aaaaaaaaacccccddeeeeeeeeegggghhiiiiiiiiijklllllnnnnooooooooorrrsssstttuuuuuuuuuuwyyyzzz";
    if ch.is_ascii() {
        return ch;
    }
    FROM.chars().position(|from| from == ch).map_or('\0', |at| TO[at].into())
}

/// `ch` in small letters: Turkish has two kinds of i.
fn small(ch: char, language: Language) -> char {
    match (ch, language) {
        ('I', Language::Turkish) => 'ı',
        ('İ', _) => 'i',
        _ => ch.to_lowercase().next().unwrap_or(ch),
    }
}

/// The language of a phrase, if its words tell.
fn language_of(text: &str) -> Option<Language> {
    let mut score = 0i32;
    for word in text.split(|ch: char| !latin(ch)).filter(|word| !word.is_empty()) {
        if word.chars().any(|ch| matches!(ch, 'ğ' | 'Ğ' | 'ş' | 'Ş' | 'ı' | 'İ')) {
            score += 4;
        } else if word.chars().any(|ch| matches!(ch, 'ç' | 'ö' | 'ü' | 'Ç' | 'Ö' | 'Ü')) {
            score += 2;
        }
        let listed = |all: &[&str]| all.iter().any(|one| one.len() == word.len() && one.eq_ignore_ascii_case(word));
        score += 2 * i32::from(listed(&TURKISH)) - 2 * i32::from(listed(&ENGLISH));
        // Endings only one of them has.
        let ends = |all: &[&str]| word.len() > 4 && word.is_ascii() && all.iter().any(|end| word[word.len() - end.len()..].eq_ignore_ascii_case(end));
        score += i32::from(ends(&["lar", "ler", "yor", "mak", "mek", "dir", "larda", "lerde", "dan", "den", "nin"]));
        score -= i32::from(ends(&["ing", "tion", "ed", "ght", "ty", "ly", "ness"]));
        score -= i32::from(word.bytes().any(|b| matches!(b | 32, b'w' | b'q' | b'x')) || word.as_bytes().windows(2).any(|two| matches!(&[two[0] | 32, two[1] | 32], b"th" | b"sh" | b"ck" | b"ee" | b"oo")));
    }
    match score {
        0 => None,
        1.. => Some(Language::Turkish),
        _ => Some(Language::English),
    }
}

/// Scripts not said but by name: from, to, in English and in Turkish.
const SCRIPTS: [(u32, u32, &str, &str); 22] = [
    (0x370, 0x3ff, "greek", "yunanca"), (0x400, 0x52f, "cyrillic", "kiril"), (0x530, 0x58f, "armenian", "ermenice"),
    (0x590, 0x5ff, "hebrew", "ibranice"), (0x600, 0x6ff, "arabic", "arapça"), (0x700, 0x74f, "syriac", "süryanice"),
    (0x750, 0x77f, "arabic", "arapça"), (0x900, 0x97f, "hindi", "hintçe"), (0x980, 0xdff, "indian", "hint"),
    (0xe00, 0xe7f, "thai", "tayca"), (0xe80, 0xeff, "lao", "laoca"), (0xf00, 0xfff, "tibetan", "tibetçe"),
    (0x1000, 0x109f, "burmese", "birmanca"), (0x10a0, 0x10ff, "georgian", "gürcüce"), (0x1100, 0x11ff, "korean", "korece"),
    (0x1200, 0x139f, "ethiopian", "etiyopça"), (0x1780, 0x17ff, "cambodian", "kmerce"), (0x1800, 0x18af, "mongolian", "moğolca"),
    (0x3040, 0x30ff, "japanese", "japonca"), (0x3400, 0x9fff, "chinese", "çince"), (0xac00, 0xd7af, "korean", "korece"),
    (0xfb1d, 0xfeff, "arabic", "arapça"),
];

/// A unit after a number, and its words.
const UNITS: [(&str, &str, &str); 14] = [
    ("B", "bytes", "bayt"), ("KB", "kilobytes", "kilobayt"), ("MB", "megabytes", "megabayt"), ("GB", "gigabytes", "gigabayt"),
    ("TB", "terabytes", "terabayt"), ("KiB", "kibibytes", "kibibayt"), ("MiB", "mebibytes", "mebibayt"), ("GiB", "gibibytes", "gibibayt"),
    ("TiB", "tebibytes", "tebibayt"), ("ms", "milliseconds", "milisaniye"), ("Hz", "hertz", "hertz"), ("kHz", "kilohertz", "kilohertz"),
    ("MHz", "megahertz", "megahertz"), ("GHz", "gigahertz", "gigahertz"),
];

/// Words of capitals that are said and not spelt.
const SAID: [&str; 12] = ["RAM", "ROM", "ON", "OFF", "OK", "NO", "YES", "THE", "AND", "VE", "BIOS", "WOLF"];

/// A sign's words where it is said.
fn sign(ch: char, language: Language) -> Option<&'static str> {
    let (english, turkish) = match ch {
        '.' => ("dot", "nokta"),
        '/' => ("slash", "bölü"),
        '\\' => ("backslash", "ters bölü"),
        '_' => ("underscore", "alt çizgi"),
        '%' => ("percent", "yüzde"),
        '@' => ("at", "et"),
        '#' => ("number", "kare"),
        '+' => ("plus", "artı"),
        '*' | '×' => ("times", "çarpı"),
        '÷' => ("divided by", "bölü"),
        '=' => ("equals", "eşittir"),
        '<' => ("less than", "küçüktür"),
        '>' => ("greater than", "büyüktür"),
        '&' => ("and", "ve"),
        '$' => ("dollar", "dolar"),
        '€' => ("euro", "avro"),
        '£' => ("pound", "sterlin"),
        '₺' => ("lira", "lira"),
        '°' => ("degrees", "derece"),
        '~' => ("tilde", "tilde"),
        '|' => ("bar", "dik çizgi"),
        '^' => ("caret", "şapka"),
        _ => return None,
    };
    Some(language.pick([english, turkish]))
}

/// The sounds of the phrase being put together.
struct Sounds {
    all: [Said; SOUNDS],
    count: usize,
    /// No room was left for one.
    full: bool,
}

impl Sounds {
    const EMPTY: Self = Self { all: [Said::pause(0); SOUNDS], count: 0, full: false };

    fn put(&mut self, said: Said) {
        match self.all.get_mut(self.count) {
            Some(slot) => {
                *slot = said;
                self.count += 1;
            }
            None => self.full = true,
        }
    }

    /// Words of `language`, already in small letters.
    fn words(&mut self, text: &str, language: Language) {
        for word in text.split(' ') {
            match language {
                Language::English => self.english(word.as_bytes()),
                Language::Turkish => turkish::word(word, &mut |said| self.put(said)),
            }
        }
    }

    fn english(&mut self, word: &[u8]) {
        let from = self.count;
        english::word(word, &mut |said| self.put(said));
        // A t between vowels, the second unstressed, is a touch.
        for n in from + 1..self.count.saturating_sub(1) {
            let [before, own, after] = [self.all[n - 1], self.all[n], self.all[n + 1]];
            if own.sound == Sound::T && before.sound.vowel() && after.sound.vowel() && after.stress == 0 {
                self.all[n].sound = Sound::Tap;
            }
        }
    }

    fn number(&mut self, n: u64, language: Language) {
        match language {
            Language::English => english::number(n, &mut |word| self.words(word, language)),
            Language::Turkish => turkish::number(n, &mut |word| self.words(word, language)),
        }
    }

    fn letter(&mut self, ch: char, language: Language) {
        let ch = small(ch, language);
        match language {
            Language::English => english::letter(plain(ch) as u8, &mut |said| self.put(said)),
            Language::Turkish => {
                let known = if turkish::vowel(ch) || matches!(ch, 'ç' | 'ğ' | 'ş') { ch } else { plain(ch) };
                turkish::word(turkish::letter(known), &mut |said| self.put(said));
            }
        }
    }

    /// One word of Latin letters as it was written.
    fn written(&mut self, word: &str, alone: bool, language: Language) {
        let count = word.chars().count();
        let capitals = word.chars().all(char::is_uppercase);
        let sounded = |ch: char| turkish::vowel(plain(small(ch, language))) || turkish::vowel(small(ch, language)) || matches!(ch, 'y' | 'Y');
        let spelt = if count == 1 {
            alone || capitals && !(word == "I" && language == Language::English)
        } else {
            capitals && count <= 3 && !SAID.contains(&word) || !word.chars().any(sounded)
        };
        if spelt {
            for ch in word.chars().take(12) {
                self.letter(ch, language);
                self.put(Said::pause(15));
            }
            return;
        }
        match language {
            Language::English => {
                let (mut small_letters, mut n) = ([0u8; english::LETTERS], 0);
                for ch in word.chars() {
                    let ch = plain(small(ch, language));
                    if let Some(slot) = small_letters.get_mut(n).filter(|_| ch != '\0') {
                        *slot = ch as u8;
                        n += 1;
                    }
                }
                let word = &small_letters[..n];
                let from = self.count;
                self.english(word);
                // Little words are said in passing.
                if matches!(word, b"the" | b"a" | b"an" | b"of" | b"to" | b"and" | b"in" | b"is" | b"for" | b"on" | b"at" | b"with" | b"or" | b"by" | b"are" | b"was") {
                    self.all[from..self.count].iter_mut().for_each(|said| said.stress = 0);
                }
            }
            Language::Turkish => {
                let (mut bytes, mut n) = ([0u8; 2 * turkish::LETTERS], 0);
                for ch in word.chars() {
                    let ch = small(ch, language);
                    let known = turkish::vowel(ch) || matches!(ch, 'ç' | 'ğ' | 'ş');
                    let ch = if known { ch } else { plain(ch) };
                    if ch != '\0' && n + 2 <= bytes.len() {
                        n += ch.encode_utf8(&mut bytes[n..]).len();
                    }
                }
                turkish::word(core::str::from_utf8(&bytes[..n]).unwrap_or(""), &mut |said| self.put(said));
            }
        }
    }
}

/// Where the digits at the start of `text` end, their number with groups of
/// three joined, and whether to say it digit by digit.
fn digits(text: &str, language: Language) -> (usize, u64, bool) {
    let bytes = text.as_bytes();
    let run = |from: usize| bytes[from..].iter().take_while(|b| b.is_ascii_digit()).count();
    let first = run(0);
    let mut end = first;
    let group = language.pick([b',', b'.']);
    if (1..=3).contains(&first) && bytes[0] != b'0' {
        let mut to = end;
        while bytes.get(to) == Some(&group) && run(to + 1) == 3 {
            to += 4;
        }
        // One of anything else after it, and it was no number of groups.
        if bytes.get(to) != Some(&group) || !bytes.get(to + 1).is_some_and(u8::is_ascii_digit) {
            end = to;
        }
    }
    let count = bytes[..end].iter().filter(|b| b.is_ascii_digit()).count();
    let one_by_one = count > 15 || count > 1 && bytes[0] == b'0' && count > 2;
    let value = if one_by_one { 0 } else { bytes[..end].iter().filter(|b| b.is_ascii_digit()).fold(0, |n, b| n * 10 + u64::from(b - b'0')) };
    (end, value, one_by_one)
}

/// Where in `text` its first phrase ends, and how.
fn phrase_end(text: &str) -> (usize, End) {
    let mut chars = text.char_indices().peekable();
    let mut before = ' ';
    while let Some((at, ch)) = chars.next() {
        let next = chars.peek().map_or(' ', |&(_, ch)| ch);
        let to = at + ch.len_utf8();
        match ch {
            // Between letters or digits a full stop or a colon is part of it.
            '.' | '!' | '?' | '…' | '。' | '！' | '？' if next.is_whitespace() && !before.is_whitespace() => {
                return (to, if matches!(ch, '?' | '？') { End::Question } else { End::Full });
            }
            ',' | ';' | ':' if next.is_whitespace() => return (to, End::More),
            '\n' => return (to, End::Full),
            _ => {}
        }
        before = ch;
    }
    (text.len(), End::Full)
}

/// Turn the beginning of `text` into sounds; how much of it they are.
fn sound_out(text: &str, language: Language, out: &mut Sounds) -> usize {
    let alone = text.chars().filter(|ch| ch.is_alphanumeric()).count() == 1;
    let mut at = 0;
    let mut script = "";
    while let Some(ch) = text[at..].chars().next() {
        let begin = out.count;
        let rest = &text[at..];
        let mut to = at + ch.len_utf8();
        if latin(ch) {
            // A word ends where a capital follows a small letter.
            let mut before = ch;
            for next in rest.chars().skip(1) {
                if !latin(next) || before.is_lowercase() && next.is_uppercase() {
                    break;
                }
                to += next.len_utf8();
                before = next;
            }
            out.written(&text[at..to], alone, language);
        } else if ch.is_ascii_digit() {
            let (long, value, one_by_one) = digits(rest, language);
            to = at + long;
            let after = &text[to..];
            if language == Language::Turkish && after.starts_with('%') {
                out.words("yüzde", language);
            }
            if one_by_one {
                rest.bytes().take(long.min(24)).for_each(|b| out.number(u64::from(b.wrapping_sub(b'0')), language));
            } else {
                out.number(value, language);
            }
            let spaced = after.strip_prefix(' ').unwrap_or(after);
            let unit = UNITS.iter().find(|(unit, _, _)| {
                spaced.strip_prefix(unit).is_some_and(|rest| !rest.starts_with(|ch: char| ch.is_alphanumeric()))
            });
            let mut follow = after.chars();
            if let Some((unit, english, turkish)) = unit {
                out.words(language.pick([*english, *turkish]), language);
                to += after.len() - spaced.len() + unit.len();
            } else if after.starts_with('%') {
                if language == Language::English {
                    out.words("percent", language);
                }
                to += 1;
            } else if let (Some(point @ ('.' | ',' | 'x' | ':')), Some('0'..='9')) = (follow.next(), follow.next()) {
                match (point, language) {
                    ('.', Language::English) => out.words("point", language),
                    ('x', Language::English) => out.words("by", language),
                    ('.', _) => out.words("nokta", language),
                    (',', Language::Turkish) => out.words("virgül", language),
                    ('x', _) => out.words("çarpı", language),
                    _ => out.put(Said::pause(10)),
                }
                to += 1;
            }
        } else if let Some((_, _, english, turkish)) = SCRIPTS.iter().find(|(from, last, _, _)| (*from..=*last).contains(&u32::from(ch))) {
            // Its name, once for all that is together.
            if script != *english {
                out.words(language.pick([*english, *turkish]), language);
                script = english;
            }
        } else if ch == '\'' || ch == '’' {
            // "it's", "don't": the letters after it go with the word.
            let tail = rest[ch.len_utf8()..].split(|ch: char| !latin(ch)).next().unwrap_or("");
            if language == Language::English && at > 0 && !tail.is_empty() {
                use Sound::*;
                let sounds: &[Sound] = match tail {
                    "s" => &[Z],
                    "t" => &[T],
                    "m" => &[M],
                    "re" => &[ER],
                    "ve" => &[V],
                    "ll" => &[AX, L],
                    "d" => &[D],
                    _ => &[],
                };
                if !sounds.is_empty() {
                    sounds.iter().for_each(|&sound| out.put(Said::new(sound)));
                    to += tail.len();
                }
            }
        } else if let Some(words) = sign(ch, language) {
            let (before, after) = (text[..at].chars().next_back(), text[to..].chars().next());
            // Not one that ends a sentence.
            if ch != '.' || after.is_some_and(|ch| !ch.is_whitespace() && ch != '.') && before != Some('.') {
                out.words(words, language);
            }
        } else if matches!(ch, '(' | ')' | '[' | ']' | '-' | '–' | '—' | ':' | ';' | ',') {
            out.put(Said::pause(25));
        }
        // What did not fit is said next, unless nothing else is there.
        if out.full && begin > 0 {
            out.count = begin;
            out.full = false;
            return at;
        }
        out.full = false;
        // A script's name is said again after other words.
        if latin(ch) || ch.is_ascii_digit() {
            script = "";
        }
        at = to;
        if out.count + 24 > SOUNDS && text[at..].starts_with(' ') {
            break;
        }
    }
    at
}

/// What is being said.
pub struct Speaker {
    text: [u8; TEXT],
    len: usize,
    at: usize,
    phrase: Phrase,
    sounds: Sounds,
    voice: Voice,
    /// The language where the words don't tell.
    pub language: Language,
    /// The speed, in percent.
    pub rate: u16,
    /// How loud, in percent.
    pub loud: u8,
    pub paused: bool,
    speaking: bool,
    /// Another text took the place of one: what waits to be heard is not to be.
    cut: bool,
    /// Where the phrase being said began.
    begun: usize,
    /// Whether there is a device it is heard on.
    pub heard: bool,
    /// Frames left of the sound that tells of a notice.
    chime: u16,
}

/// How long the sound that tells of a notice is, in frames of 5 ms.
const CHIME: u16 = 60;

/// Its frame `n`: two notes, a fourth apart, each dying away.
fn chime(n: u16, out: &mut [i16; OUT_FRAME]) {
    let half = u32::from(CHIME) / 2 * OUT_FRAME as u32;
    for (at, sample) in (u32::from(n) * OUT_FRAME as u32..).zip(out) {
        let (hertz, at) = if at < half { (880, at) } else { (1175, at - half) };
        // Where in a wave, -32768 to 32767, and a parabola for its shape.
        let phase = i32::from((u64::from(at * hertz) * 512 / 375) as u16 as i16);
        let wave = phase * (32_768 - phase.abs()) / 8192;
        // It begins within 2 ms, without a click.
        let loud = ((half - at) * 8000 / half).min(at * 80) as i32;
        *sample = (wave * loud / 32_768) as i16;
    }
}

impl Default for Speaker {
    fn default() -> Self {
        Self::new()
    }
}

impl Speaker {
    /// Too large for a kernel stack: keep it static.
    pub const fn new() -> Self {
        Self {
            text: [0; TEXT], len: 0, at: 0, phrase: Phrase::new(), sounds: Sounds::EMPTY, voice: Voice::new(),
            language: Language::English, rate: 100, loud: 100, paused: false, speaking: false,
            cut: false, begun: 0, heard: false, chime: 0,
        }
    }

    /// Make the sound that tells of a notice, before what is said.
    pub fn chime(&mut self) {
        self.chime = CHIME;
    }

    /// Say this now, in place of what is being said.
    pub fn say(&mut self, text: &str) {
        let chime = self.chime;
        self.stop();
        self.chime = chime;
        let mut len = text.len().min(TEXT);
        while !text.is_char_boundary(len) {
            len -= 1;
        }
        self.text[..len].copy_from_slice(&text.as_bytes()[..len]);
        (self.len, self.at) = (len, 0);
        (self.speaking, self.paused) = (len > 0, false);
    }

    /// Say this after what is being said.
    pub fn more(&mut self, text: &str) {
        if !self.speaking {
            return self.say(text);
        }
        let mut len = text.len().min(TEXT - self.len);
        while !text.is_char_boundary(len) {
            len -= 1;
        }
        self.text[self.len..self.len + len].copy_from_slice(&text.as_bytes()[..len]);
        self.len += len;
    }

    /// Whether what waits to be heard is to be dropped, asked once.
    pub fn take_cut(&mut self) -> bool {
        core::mem::take(&mut self.cut)
    }

    /// Where in the text the phrase being said begins.
    pub fn at(&self) -> usize {
        self.begun
    }

    /// About where in the text the voice is, inside a phrase too.
    pub fn around(&self) -> usize {
        self.begun + self.phrase.said_of(self.at - self.begun)
    }

    /// Say no more, and keep nothing of it.
    pub fn stop(&mut self) {
        self.finish();
        (self.cut, self.chime) = (true, 0);
    }

    fn finish(&mut self) {
        self.text.fill(0);
        (self.len, self.at, self.begun, self.speaking) = (0, 0, 0, false);
        self.phrase.clear();
        // The next sounds as it would have as the first.
        self.voice = Voice::new();
    }

    /// Whether anything is left to say, paused or not.
    pub fn speaking(&self) -> bool {
        self.speaking || self.chime > 0
    }

    /// Get the next phrase ready. Whether there is one.
    fn next_phrase(&mut self) -> bool {
        while self.at < self.len {
            // Only whole characters are kept, and phrases end between them.
            let text = core::str::from_utf8(&self.text[self.at..self.len]).unwrap_or("");
            let (long, end) = phrase_end(text);
            if long == 0 {
                break;
            }
            let part = &text[..long];
            let language = language_of(part).unwrap_or(self.language);
            self.sounds.count = 0;
            self.begun = self.at;
            let done = sound_out(part, language, &mut self.sounds).max(part.chars().next().map_or(1, char::len_utf8));
            self.at += done;
            let end = if done < long { End::More } else { end };
            if self.sounds.count > 0 {
                // A breath between phrases.
                self.sounds.put(Said::pause(if end == End::More { 60 } else { 130 }));
                self.phrase.set(&self.sounds.all[..self.sounds.count], end, self.rate);
                return true;
            }
        }
        false
    }

    /// The next 5 ms as WolfAudio takes them, the same on both sides.
    pub fn block(&mut self, pcm: &mut [u8; 4 * OUT_FRAME]) -> bool {
        let mut out = [0; OUT_FRAME];
        let more = self.frame(&mut out);
        for (both, sample) in pcm.chunks_exact_mut(4).zip(out) {
            let [low, high] = sample.to_le_bytes();
            both.copy_from_slice(&[low, high, low, high]);
        }
        more
    }

    /// The next 5 ms of sound, until everything is said. A pause gives none
    /// but keeps the place.
    pub fn frame(&mut self, out: &mut [i16; OUT_FRAME]) -> bool {
        if self.chime > 0 {
            chime(CHIME - self.chime, out);
            self.chime -= 1;
            return true;
        }
        if !self.speaking || self.paused {
            return false;
        }
        loop {
            if let Some(shape) = self.phrase.frame() {
                self.voice.frame(&shape, out);
                return true;
            }
            if !self.next_phrase() {
                self.finish();
                return false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_said_before_changes_nothing() {
        let mut speaker = Box::new(Speaker::new());
        let mut all = |text: &str, frames: usize| {
            let (mut out, mut pcm) = ([0; OUT_FRAME], Vec::new());
            speaker.say(text);
            while pcm.len() < frames * OUT_FRAME && speaker.frame(&mut out) {
                pcm.extend(out);
            }
            pcm
        };
        let first = all("WolfTerminal, open", usize::MAX / OUT_FRAME);
        all("something else", 31);
        assert!(all("WolfTerminal, open", usize::MAX / OUT_FRAME) == first && first.len() > 48000 / 2);
    }

    #[test]
    fn a_notice_has_a_sound_of_its_own() {
        let mut speaker = Box::new(Speaker::new());
        speaker.chime();
        assert!(speaker.speaking());
        // What is said comes after it.
        speaker.say("hi");
        let (mut out, mut pcm) = ([0; OUT_FRAME], Vec::new());
        for _ in 0..CHIME {
            assert!(speaker.frame(&mut out));
            pcm.extend(out);
        }
        assert!(speaker.speaking() && pcm[0] == 0 && pcm.iter().any(|&s| s > 5000) && pcm.iter().all(|&s| s.abs() <= 8000));
        // No jump that is heard as a click, and both notes at their height.
        assert!(pcm.windows(2).all(|two| (i32::from(two[0]) - i32::from(two[1])).abs() < 1700));
        let waves = |part: &[i16]| part.windows(2).filter(|two| two[0] < 0 && two[1] >= 0).count();
        let (first, second) = pcm.split_at(pcm.len() / 2);
        assert!((130..=132).contains(&waves(first)) && (174..=176).contains(&waves(second)), "{} {}", waves(first), waves(second));
        while speaker.frame(&mut out) {}
        assert!(!speaker.speaking());
        speaker.chime();
        speaker.stop();
        assert!(!speaker.speaking() && !speaker.frame(&mut out));
    }

    fn heard(text: &str, language: Language) -> String {
        let mut speaker = Box::new(Speaker::new());
        speaker.language = language;
        speaker.say(text);
        let mut all = Vec::new();
        while speaker.next_phrase() {
            let sounds = &speaker.sounds.all[..speaker.sounds.count];
            all.push(sounds.iter().filter(|s| s.sound != Sound::Pause).map(|s| format!("{:?}", s.sound)).collect::<Vec<_>>().join(" "));
        }
        all.join(" | ")
    }

    use Language::{English, Turkish};

    /// Said the same as other words.
    fn same(text: &str, as_words: &str, language: Language) {
        assert_eq!(heard(text, language), heard(as_words, language), "{text:?} as {as_words:?}");
        assert!(!heard(text, language).is_empty());
    }

    #[test]
    fn a_language_picks_its_own() {
        for (n, language) in Language::ALL.into_iter().enumerate() {
            assert_eq!(language as usize, n);
            assert_eq!(Language::ALL[language.pick([0, 1])], language);
        }
        assert_eq!((English.pick(["dot", "nokta"]), Turkish.pick(["dot", "nokta"])), ("dot", "nokta"));
    }

    #[test]
    fn a_phrase_tells_its_language() {
        for (text, want) in [
            ("Keyboard layout Turkish Q", Some(English)), ("WolfFiles, list.", Some(English)), ("dosyalar silindi", Some(Turkish)),
            ("Bu bir metin dosyasıdır.", Some(Turkish)), ("çalışıyor", Some(Turkish)), ("12:40", None), ("s", None),
            ("The quick brown fox", Some(English)), ("belgeler", Some(Turkish)), ("ŞİMDİ", Some(Turkish)),
        ] {
            assert_eq!(language_of(text), want, "{text}");
        }
        // Where nothing tells, the chosen one.
        assert_ne!(heard("e", English), heard("e", Turkish));
    }

    #[test]
    fn numbers_signs_units_and_names_are_words() {
        for (text, words) in [
            ("4096 KiB", "four thousand ninety six kibibytes"), ("1,024 files", "one thousand twenty four files"), ("3.5", "three point five"),
            ("50%", "fifty percent"), ("1920x1080", "one thousand nine hundred twenty by one thousand eighty"), ("a_b", "a underscore b"),
            ("WolfFiles", "wolf files"), ("RAM", "ram"), ("CPU", "C P U"), ("007", "zero zero seven"), ("readme.txt", "readme dot T X T"),
            ("café", "cafe"), ("docs/", "docs slash"),
        ] {
            same(text, words, English);
        }
        for (text, words) in [
            ("%50", "yüzde elli"), ("50% dolu", "yüzde elli dolu"), ("1.024 dosya", "bin yirmi dört dosya"), ("3,5 MB dosya", "üç virgül beş megabayt dosya"),
            ("IŞIK", "ışık"), ("İZİN", "izin"), ("12 KB ve", "on iki kilobayt ve"),
        ] {
            same(text, words, Turkish);
        }
        assert_eq!(heard("don't", English), heard("don", English) + " T");
        // Letters nobody here can say have their script's name, once.
        assert_eq!(heard("مرحبا بك", English), heard("arabic", English));
        assert_eq!(heard("漢字 with 漢字", English), heard("chinese with chinese", English));
        assert_eq!(heard("😀", English), "");
    }

    #[test]
    fn sentences_are_phrases_and_none_is_lost() {
        assert_eq!(heard("One. Two, three? Four", English), ["one", "two", "three", "four"].map(|w| heard(w, English)).join(" | "));
        let long = "window folder ".repeat(100);
        let all = heard(&long, English).replace(" |", "");
        assert_eq!(all, [heard("window", English), heard("folder", English)].join(" ").repeat(100).replace("ERW", "ER W"));
    }

    #[test]
    fn any_text_ends_at_any_speed() {
        let mut speaker = Box::new(Speaker::new());
        let mut out = [0; OUT_FRAME];
        let wild = "ağ漢😀 'x' 1.2.3.4 99999999999999999999 %%% ¿ﷺ\u{301}…\n\n.,;: Pneumonoultramicroscopicsilicovolcanoconiosis";
        for text in [wild, &wild.repeat(40), &"x".repeat(5000), &"9".repeat(5000), &"é".repeat(3000), "", " ", "."] {
            for language in Language::ALL {
                speaker.language = language;
                speaker.rate = 400;
                speaker.say(text);
                let mut frames = 0;
                while speaker.frame(&mut out) {
                    frames += 1;
                    assert!(frames < 200_000, "it goes on for ever");
                }
                assert!(!speaker.speaking() && speaker.text.iter().all(|&b| b == 0));
            }
        }
    }

    #[test]
    fn it_pauses_goes_on_and_stops() {
        let samples = |pause: bool| {
            let mut speaker = Box::new(Speaker::new());
            let mut out = [0; OUT_FRAME];
            let mut all = Vec::new();
            speaker.say("WolfOS is ready.");
            for n in 0.. {
                if pause && n == 40 {
                    speaker.paused = true;
                    assert!(!speaker.frame(&mut out) && speaker.speaking());
                    speaker.paused = false;
                }
                if !speaker.frame(&mut out) {
                    break;
                }
                all.extend(out);
            }
            all
        };
        let whole = samples(false);
        assert_eq!(samples(true), whole, "nothing is lost in a pause");
        assert!((24_000..120_000).contains(&whole.len()), "{}", whole.len());
        assert!(whole.iter().any(|v| v.abs() > 3000) && whole.iter().all(|v| v.abs() < 32_000));
        let mut speaker = Box::new(Speaker::new());
        speaker.say("a long text");
        assert!(speaker.take_cut() && !speaker.take_cut());
        speaker.more(", and more of it");
        let words = core::str::from_utf8(&speaker.text[..speaker.len]).unwrap();
        assert_eq!(words, "a long text, and more of it");
        while speaker.at() == 0 {
            assert!(speaker.frame(&mut [0; OUT_FRAME]));
        }
        assert_eq!((speaker.at(), speaker.around()), (12, 12), "the second phrase");
        let mut around = vec![12];
        while speaker.frame(&mut [0; OUT_FRAME]) {
            around.push(speaker.around());
        }
        assert!(around.is_sorted() && around.iter().any(|at| (18..24).contains(at)) && around.last() == Some(&27), "{around:?}");
        speaker.say("a long text");
        speaker.stop();
        assert!(speaker.take_cut());
        assert!(!speaker.speaking() && !speaker.frame(&mut [0; OUT_FRAME]));
    }
}
