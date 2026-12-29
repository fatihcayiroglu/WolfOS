//! What a screen reader says of the desktop (ADR-0460): the window in use,
//! the entry chosen in it, what was typed or erased and what came of it, as
//! plain text. Whoever shows, speaks or feels it out reads [`Narrator::text`].
//! No allocation, no devices.

use crate::speech::Language;
use crate::unicode_text::{cluster_width, next_cluster};

/// The most it says at once, in bytes, and the longest line it compares.
pub const TEXT: usize = crate::speech::TEXT;
const LINE: usize = 512;

/// How what has the keyboard is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Entries, one of them chosen.
    List,
    /// Text with a cursor.
    Text,
    /// A picture a program draws: only what changes in its words.
    Picture,
}

/// Where the keyboard is.
#[derive(Clone, Copy, Debug)]
pub struct Place<'a> {
    pub window: u32,
    pub title: &'a str,
    /// What sort of thing it is, as it is said.
    pub role: &'a str,
    pub kind: Kind,
    pub row: usize,
    /// The cursor's column.
    pub col: usize,
    /// The chosen entry, the line of the cursor up to it at least, or a
    /// picture's words.
    pub line: &'a str,
    /// The character at the cursor.
    pub under: &'a str,
}

/// Text cut to its room, between characters.
#[derive(Clone, Copy)]
struct Kept<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> Kept<N> {
    const EMPTY: Self = Self { bytes: [0; N], len: 0 };

    fn put(&mut self, text: &str) {
        let mut n = text.len().min(N - self.len);
        while !text.is_char_boundary(n) {
            n -= 1;
        }
        self.bytes[self.len..self.len + n].copy_from_slice(&text.as_bytes()[..n]);
        self.len += n;
    }

    fn as_str(&self) -> &str {
        // Only whole characters are put.
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

pub struct Narrator {
    said: Kept<TEXT>,
    /// Times it said something, to tell when it did again.
    count: u64,
    window: Option<u32>,
    row: usize,
    col: usize,
    line: Kept<LINE>,
    /// The language of its own words.
    pub language: Language,
    /// Something was heard since: it is not talked over by where the cursor
    /// went with it.
    heard: bool,
}

impl Default for Narrator {
    fn default() -> Self {
        Self::new()
    }
}

impl Narrator {
    pub const fn new() -> Self {
        Self { said: Kept::EMPTY, count: 0, window: None, row: 0, col: 0, line: Kept::EMPTY, language: Language::English, heard: false }
    }

    /// What it said last.
    pub fn text(&self) -> &str {
        self.said.as_str()
    }

    pub fn count(&self) -> u64 {
        self.count
    }

    /// Forget where the keyboard was: the next look says all of it.
    pub fn restart(&mut self) {
        *self = Self { count: self.count, language: self.language, ..Self::new() };
    }

    fn begin(&mut self) {
        self.said.len = 0;
        self.count += 1;
    }

    /// One of its own words, in its language.
    fn own(&mut self, word: &'static str) {
        self.put(own(word, self.language));
    }

    /// A piece of text with single spaces and without lines and boxes drawn
    /// around it, and without what is a secret by the word before it.
    fn put(&mut self, text: &str) {
        let (mut secret, mut before) = (false, "");
        for word in text.split(|ch: char| ch.is_whitespace() || ch.is_control() || ('\u{2500}'..='\u{259f}').contains(&ch)) {
            if word.is_empty() {
                continue;
            }
            if self.said.len > 0 {
                self.said.put(" ");
            }
            if core::mem::take(&mut secret) {
                self.said.put(own("hidden", self.language));
                continue;
            }
            // The sign may stand alone between the two.
            secret = matches!(word, "=" | ":") && secret_name(before);
            before = word;
            match secret_from(word) {
                Some(at) if at < word.len() => {
                    self.said.put(&word[..at]);
                    self.said.put(" ");
                    self.said.put(own("hidden", self.language));
                }
                Some(at) => {
                    self.said.put(&word[..at]);
                    secret = true;
                }
                None => self.said.put(word),
            }
        }
    }

    /// Say this.
    pub fn say(&mut self, text: &str) {
        self.begin();
        self.put(text);
    }

    /// What a command or a program answered, escape sequences and all. What
    /// comes before the next look goes with it.
    pub fn hear(&mut self, output: &[u8]) {
        if !core::mem::replace(&mut self.heard, true) {
            self.begin();
        }
        let mut rest = output;
        while !rest.is_empty() {
            let end = rest.iter().position(|&b| b == 0x1b).unwrap_or(rest.len());
            for part in rest[..end].utf8_chunks() {
                self.put(part.valid());
            }
            rest = after_escape(&rest[end..]);
        }
    }

    /// The window it looked at last.
    pub fn window(&self) -> Option<u32> {
        self.window
    }

    /// Whether something was heard that the next look goes with.
    pub fn waiting(&self) -> bool {
        self.heard
    }

    /// Look where the keyboard is now and say what is new. Whether anything
    /// was.
    pub fn look(&mut self, place: Place<'_>) -> bool {
        let before = self.line;
        let moved = (self.row, self.col) != (place.row, place.col);
        let (same_row, same_line) = (self.row == place.row, before.as_str() == place.line);
        let new = self.window != Some(place.window);
        let heard = core::mem::take(&mut self.heard);
        (self.window, self.row, self.col) = (Some(place.window), place.row, place.col);
        self.line = Kept::EMPTY;
        self.line.put(place.line);
        if new {
            if !heard {
                self.begin();
            }
            self.put(place.title);
            self.said.put(", ");
            self.said.put(own(place.role, self.language));
            self.said.put(".");
            self.put(place.line);
            return true;
        }
        if heard {
            return true;
        }
        match place.kind {
            _ if !moved && same_line => return false,
            Kind::List => self.say(place.line),
            Kind::Picture => {
                let (added, _) = difference(before.as_str(), place.line);
                if added.trim().is_empty() {
                    return false;
                }
                self.say(added);
            }
            Kind::Text if !same_row => {
                self.begin();
                if place.line.trim().is_empty() { self.own("blank") } else { self.put(place.line) }
            }
            Kind::Text if same_line => {
                self.begin();
                self.name(place.under);
            }
            Kind::Text => {
                let (added, gone) = difference(before.as_str(), place.line);
                self.begin();
                if !added.is_empty() && !gone.is_empty() {
                    // Another line in its place, as one called back.
                    self.put(place.line);
                } else if added.is_empty() {
                    self.name(gone);
                    self.own("deleted");
                } else if secret_at(place.line, added) {
                    self.own("hidden");
                } else {
                    self.name(added);
                }
            }
        }
        true
    }

    /// One character by its name, more as they are.
    fn name(&mut self, text: &str) {
        let mut chars = text.chars();
        let (Some(first), None) = (chars.next(), chars.next()) else {
            return if text.is_empty() { self.own("end of line") } else { self.put(text) };
        };
        match named(first) {
            Some(name) => self.own(name),
            None => {
                if first.is_uppercase() {
                    self.own("capital");
                }
                self.put(text);
            }
        }
    }
}

/// What follows an escape sequence at the start of `bytes`, if there is one.
fn after_escape(bytes: &[u8]) -> &[u8] {
    match bytes {
        [0x1b, b'[', rest @ ..] => match rest.iter().position(|b| (0x40..0x7f).contains(b)) {
            Some(end) => &rest[end + 1..],
            None => &[],
        },
        [0x1b, _, rest @ ..] => rest,
        [0x1b] => &[],
        all => all,
    }
}

/// What `after` has between the beginning and the end both share, and what
/// `before` had there.
fn difference<'t>(before: &'t str, after: &'t str) -> (&'t str, &'t str) {
    let same: usize = before.chars().zip(after.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
    let (before, after) = (&before[same..], &after[same..]);
    let end: usize = before.chars().rev().zip(after.chars().rev()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
    (&after[..after.len() - end], &before[..before.len() - end])
}

/// Words what follows is nobody else's business.
const SECRETS: [&str; 14] = [
    "password", "passwd", "passphrase", "secret", "token", "pin", "parola", "şifre", "parolası", "şifresi", "cvv", "apikey", "api_key", "psk",
];

/// Where in `word` a secret begins that it names itself, as in "pin=1234";
/// its end if the next word is it.
fn secret_from(word: &str) -> Option<usize> {
    let at = word.find(['=', ':'])? + 1;
    secret_name(&word[..at - 1]).then_some(at)
}

fn secret_name(word: &str) -> bool {
    let name = word.trim_start_matches(|ch: char| !ch.is_alphanumeric());
    SECRETS.iter().any(|one| one.chars().eq(name.chars().flat_map(char::to_lowercase)))
}

/// Whether `added`, a part of `line`, belongs to a secret.
fn secret_at(line: &str, added: &str) -> bool {
    if added.trim().is_empty() {
        return false;
    }
    let before = &line[..(added.as_ptr() as usize).saturating_sub(line.as_ptr() as usize).min(line.len())];
    let mut words = before.split_whitespace().rev();
    let last = words.next().unwrap_or("");
    if secret_from(last).is_some() && !before.ends_with(char::is_whitespace) {
        return true;
    }
    // The word after it, begun or not.
    let last = if before.ends_with(char::is_whitespace) { last } else { words.next().unwrap_or("") };
    secret_from(last).is_some_and(|at| at == last.len()) || matches!(last, "=" | ":") && secret_name(words.next().unwrap_or(""))
}

/// One of the narrator's words in `language`: itself where there is no other.
pub fn own(word: &str, language: Language) -> &str {
    const TURKISH: [(&str, &str); 86] = [
        ("list", "liste"), ("label", "etiket"), ("group", "grup"), ("menu", "menü"), ("text", "metin"), ("buttons", "düğmeler"), ("button", "düğme"), ("program", "program"),
        ("nothing chosen", "seçili öğe yok"), ("edit", "düzenleme"), ("item", "öğe"), ("heading", "başlık"), ("check box", "onay kutusu"),
        ("slider", "kaydırıcı"), ("password", "parola"), ("picture", "resim"), ("on", "açık"), ("off", "kapalı"), ("not available", "kullanılamaz"),
        ("Taskbar", "Görev çubuğu"), ("Wolf menu", "Wolf menüsü"), ("Task view", "Görev görünümü"), ("Notices", "Bildirimler"), ("windows", "pencereler"), ("no windows", "pencere yok"), ("Desktop", "Masaüstü"), ("closed", "kapalı"), ("minimised", "küçültülmüş"), ("on another desktop", "başka masaüstünde"),
        // The locked screen.
        ("Seconds until the next try", "Yeni denemeye kalan saniye"), ("Caps Lock is on", "Caps Lock açık"),
        ("Up and Down choose who you are", "Yukarı ve Aşağı oklarıyla kim olduğunuzu seçin"),
        ("Choose a passphrase", "Bir parola seçin"),
        ("Your recovery key", "Kurtarma anahtarınız"),
        ("The same once more", "Aynısını bir daha yazın"),
        ("Locked", "Kilitli"),
        ("This machine hibernated", "Bu makine oturumu diske kaydetti"),
        ("The passphrase there is now", "Şimdiki parola"),
        ("One moment", "Bir saniye"),
        ("That is not the passphrase", "Parola bu değil"),
        ("It takes 8 characters or more", "En az 8 karakter gerekli"),
        ("They were not the same. Once more from the beginning", "İkisi aynı değildi. Baştan bir daha"),
        ("Esc again starts without it: what was open is lost", "Bir daha Esc onsuz başlatır: açık olanlar kaybolur"),
        ("8 characters or more. If it is forgotten nobody can open what it locks", "En az 8 karakter. Unutulursa kilitlediğini kimse açamaz"),
        ("Enter keeps it, Esc leaves everything as it was", "Enter kaydeder, Esc her şeyi olduğu gibi bırakır"),
        ("Type the passphrase, then Enter", "Parolayı yazıp Enter'a basın"),
        ("Type the passphrase or the recovery key, then Enter", "Parolayı ya da kurtarma anahtarını yazıp Enter'a basın"),
        ("Write it down and keep it away from this machine: it opens what the passphrase opens, and is not shown again. Enter ends", "Yazıp bu makineden uzakta saklayın: parolanın açtığını açar ve bir daha gösterilmez. Enter bitirir"),
        ("Its passphrase, then Enter, goes on with it. Esc starts without it", "Parolası ve Enter oturumu sürdürür. Esc onsuz başlatır"),
        ("Enter goes on, Esc leaves everything as it was", "Enter sürdürür, Esc her şeyi olduğu gibi bırakır"),
        ("open", "açık"), ("blank", "boş"), ("deleted", "silindi"), ("hidden", "gizli"), ("capital", "büyük"), ("end of line", "satır sonu"),
        ("space", "boşluk"), ("full stop", "nokta"), ("comma", "virgül"), ("colon", "iki nokta"), ("semicolon", "noktalı virgül"),
        ("exclamation mark", "ünlem"), ("question mark", "soru işareti"), ("apostrophe", "kesme"), ("quotation mark", "tırnak"),
        ("hyphen", "tire"), ("underscore", "alt çizgi"), ("slash", "bölü"), ("backslash", "ters bölü"), ("bar", "dik çizgi"),
        ("opening bracket", "parantez aç"), ("closing bracket", "parantez kapat"), ("opening square bracket", "köşeli parantez aç"),
        ("closing square bracket", "köşeli parantez kapat"), ("opening brace", "süslü parantez aç"), ("closing brace", "süslü parantez kapat"),
        ("less than", "küçüktür"), ("greater than", "büyüktür"), ("equals", "eşittir"), ("plus", "artı"), ("asterisk", "yıldız"),
        ("ampersand", "ve işareti"), ("percent", "yüzde"), ("number sign", "kare"), ("at sign", "et işareti"), ("tilde", "tilde"),
    ];
    match language {
        Language::English => word,
        Language::Turkish => TURKISH.iter().find(|(english, _)| *english == word).map_or(word, |(_, turkish)| turkish),
    }
}

/// The lines `text` takes in rows of `cols` cells, broken between words where
/// there is a space: each its beginning and end. The last of every `rows` rows
/// leaves two cells for a mark that more follows.
pub fn lines(text: &str, cols: usize, rows: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut at = 0;
    let mut row = 0;
    core::iter::from_fn(move || {
        at += text[at..].len() - text[at..].trim_start_matches(' ').len();
        if at >= text.len() {
            return None;
        }
        let last = row % rows.max(1) == rows.max(1) - 1;
        let room = cols.max(4) - if last { 2 } else { 0 };
        row += 1;
        let (from, mut to, mut cells) = (at, at, 0);
        let mut space = None;
        while to < text.len() {
            if text[to..].starts_with(' ') {
                space = Some(to);
            }
            let next = next_cluster(text, to);
            cells += cluster_width(text[to..next].chars());
            if cells > room {
                // Not even one: there is always room for the widest.
                let end = space.unwrap_or(to).max(from);
                at = if end == from { next } else { end };
                return Some((from, at));
            }
            to = next;
        }
        at = to;
        Some((from, to))
    })
}

/// Signs that are not heard, or not told apart, by themselves.
fn named(ch: char) -> Option<&'static str> {
    Some(match ch {
        ' ' => "space",
        '.' => "full stop",
        ',' => "comma",
        ':' => "colon",
        ';' => "semicolon",
        '!' => "exclamation mark",
        '?' => "question mark",
        '\'' => "apostrophe",
        '"' => "quotation mark",
        '-' => "hyphen",
        '_' => "underscore",
        '/' => "slash",
        '\\' => "backslash",
        '|' => "bar",
        '(' => "opening bracket",
        ')' => "closing bracket",
        '[' => "opening square bracket",
        ']' => "closing square bracket",
        '{' => "opening brace",
        '}' => "closing brace",
        '<' => "less than",
        '>' => "greater than",
        '=' => "equals",
        '+' => "plus",
        '*' => "asterisk",
        '&' => "ampersand",
        '%' => "percent",
        '#' => "number sign",
        '@' => "at sign",
        '$' => "dollar",
        '~' => "tilde",
        '^' => "circumflex",
        '`' => "grave accent",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: Place<'_> = Place { window: 4, title: "WolfSettings", role: "list", kind: Kind::List, row: 2, col: 0, line: "Keyboard layout  Turkish Q", under: "" };
    const SHELL: Place<'_> = Place { window: 2, title: "WolfTerminal", role: "text", kind: Kind::Text, row: 1, col: 8, line: "wolf:~$ ", under: "" };

    #[test]
    fn a_window_is_named_and_then_only_what_changes_in_it() {
        let mut n = Narrator::new();
        assert!(n.look(LIST));
        assert_eq!((n.text(), n.count()), ("WolfSettings, list. Keyboard layout Turkish Q", 1));
        assert!(!n.look(LIST), "nothing new");
        assert!(n.look(Place { row: 3, line: "Pointer speed    1x", ..LIST }));
        assert_eq!(n.text(), "Pointer speed 1x");
        assert!(n.look(Place { row: 3, line: "Pointer speed    2x", ..LIST }));
        assert_eq!((n.text(), n.count()), ("Pointer speed 2x", 3));
        assert!(n.look(SHELL));
        assert_eq!(n.text(), "WolfTerminal, text. wolf:~$");
        n.restart();
        assert!(n.look(SHELL));
        assert_eq!((n.text(), n.count()), ("WolfTerminal, text. wolf:~$", 5));
    }

    #[test]
    fn typing_erasing_and_moving_say_the_characters() {
        let mut n = Narrator::new();
        n.look(SHELL);
        let mut at = |line, col, under| {
            n.look(Place { line, col, under, ..SHELL });
            n.text().to_owned()
        };
        assert_eq!(at("wolf:~$  ", 9, ""), "space");
        assert_eq!(at("wolf:~$ ", 8, ""), "space deleted");
        assert_eq!(at("wolf:~$ L", 9, ""), "capital L");
        assert_eq!(at("wolf:~$ Ls", 10, ""), "s");
        assert_eq!(at("wolf:~$ Ls.", 11, ""), "full stop");
        assert_eq!(at("wolf:~$ Ls", 10, ""), "full stop deleted");
        assert_eq!(at("wolf:~$ Ls", 9, "s"), "s");
        assert_eq!(at("wolf:~$ Lşs", 10, "s"), "ş");
        assert_eq!(at("wolf:~$ Lşs", 11, ""), "end of line");
        assert_eq!(at("wolf:~$ status", 14, ""), "wolf:~$ status", "a line called back");
        // Another line of a text.
        n.look(Place { row: 2, line: "", ..SHELL });
        assert_eq!(n.text(), "blank");
        n.look(Place { row: 3, line: "  second │ line", ..SHELL });
        assert_eq!(n.text(), "second line");
    }

    #[test]
    fn an_answer_is_heard_without_its_colours_and_not_talked_over() {
        let mut n = Narrator::new();
        n.look(SHELL);
        n.hear(b"\r\n  docs/  folder\r\n  \x1b[1mhello.txt\x1b[m  19 B\r\n");
        n.hear("şu\x1b[31".as_bytes());
        assert!(n.look(Place { row: 4, ..SHELL }));
        assert_eq!((n.text(), n.count()), ("docs/ folder hello.txt 19 B şu", 2));
        assert!(!n.look(Place { row: 4, ..SHELL }));
        // With a window opened by it, both.
        n.hear(b"opening\r\n");
        assert!(n.look(LIST));
        assert_eq!(n.text(), "opening WolfSettings, list. Keyboard layout Turkish Q");
        // Bytes that are no text are left out.
        n.hear(b"a\xffb\x1b");
        assert_eq!(n.text(), "a b");
    }

    #[test]
    fn a_picture_says_only_the_words_that_change() {
        let mut n = Narrator::new();
        let calculator = |line| Place { window: 9, title: "Calculator", role: "program", kind: Kind::Picture, row: 0, col: 0, line, under: "" };
        n.look(calculator("0 | 7 8 9"));
        assert_eq!(n.text(), "Calculator, program. 0 | 7 8 9");
        assert!(n.look(calculator("56 | 7 8 9")));
        assert_eq!(n.text(), "56");
        assert!(!n.look(calculator("5 | 7 8 9")), "nothing new to say");
    }

    #[test]
    fn a_secret_is_not_said() {
        let mut n = Narrator::new();
        n.look(SHELL);
        n.hear(b"user: wolf password: hunter2 done\r\nPIN=1234 token = abc end\r\n");
        assert_eq!(n.text(), "user: wolf password: hidden done PIN= hidden token = hidden end");
        n.look(SHELL);
        let mut typed = |line| { n.look(Place { line, col: line.len(), ..SHELL }); n.text().to_owned() };
        typed("export password=");
        assert_eq!(typed("export password=h"), "hidden");
        assert_eq!(typed("export password=hu"), "hidden");
        assert_eq!(typed("export password=hu "), "space");
        assert_eq!(typed("export password=hu x"), "x");
        typed("parola: ");
        assert_eq!(typed("parola: 7"), "hidden");
        assert_eq!(typed("parola: 78"), "hidden");
        assert_eq!(typed("parola: 78 "), "space");
        assert_eq!(typed("parola: 78 a"), "a");
    }

    #[test]
    fn its_own_words_are_in_its_language() {
        let mut n = Narrator::new();
        n.language = Language::Turkish;
        n.look(LIST);
        assert_eq!(n.text(), "WolfSettings, liste. Keyboard layout Turkish Q");
        n.look(SHELL);
        n.look(Place { line: "wolf:~$ .", col: 9, ..SHELL });
        assert_eq!(n.text(), "nokta");
        n.look(Place { line: "wolf:~$ ", col: 8, ..SHELL });
        assert_eq!(n.text(), "nokta silindi");
        n.restart();
        assert_eq!(n.language, Language::Turkish);
        // All that is said of a character has a word.
        for ch in (' '..='~').filter_map(named) {
            assert!(own(ch, Language::Turkish) != ch || matches!(ch, "tilde" | "dollar" | "circumflex" | "grave accent"), "{ch}");
        }
    }

    #[test]
    fn lines_break_between_words_and_lose_nothing() {
        let all = |text: &str, cols, rows| lines(text, cols, rows).map(|(from, to)| text[from..to].to_owned()).collect::<Vec<_>>();
        assert_eq!(all("the screen reader says this", 12, 2), ["the screen", "reader", "says this"]);
        assert_eq!(all("abcdefghijklmnop", 6, 2), ["abcdef", "ghij", "klmnop"]);
        assert_eq!(all("", 6, 2), [""; 0]);
        for text in ["ağ漢😀 uzun-bir-kelime ve sonrası ".repeat(9), "漢".repeat(40), " ".repeat(30), "a  b".into()] {
            for cols in 4..30 {
                for rows in 1..4 {
                    let got = all(&text, cols, rows);
                    assert_eq!(got.concat().replace(' ', ""), text.replace(' ', ""), "{cols}x{rows}");
                    for (n, line) in got.iter().enumerate() {
                        let mut cells = 0;
                        let mut at = 0;
                        while at < line.len() {
                            let to = next_cluster(line, at);
                            cells += cluster_width(line[at..to].chars());
                            at = to;
                        }
                        assert!(cells <= cols - 2 * usize::from(n % rows == rows - 1), "{line:?} in {cols}");
                    }
                }
            }
        }
    }

    #[test]
    fn long_and_wild_text_is_cut_between_characters() {
        let mut n = Narrator::new();
        let long = "ağ漢😀 ".repeat(400);
        n.say(&long);
        assert!(n.text().len() <= TEXT && n.text().len() > TEXT - 8);
        for size in 0..LINE + 9 {
            let line: String = long.chars().scan(0, |n, ch| { *n += ch.len_utf8(); (*n <= size).then_some(ch) }).collect();
            n.look(Place { line: &line, ..SHELL });
        }
        // A line longer than it compares does not repeat itself for ever.
        n.look(Place { line: &long, ..SHELL });
        n.hear(long.as_bytes());
        assert!(core::str::from_utf8(n.text().as_bytes()).is_ok());
    }

    #[test]
    fn differences_are_found_wherever_they_are() {
        assert_eq!(difference("abc", "abxc"), ("x", ""));
        assert_eq!(difference("aaa", "aa"), ("", "a"));
        assert_eq!(difference("ağa", "aşa"), ("ş", "ğ"));
        assert_eq!(difference("", "ab"), ("ab", ""));
        assert_eq!(difference("ab", "ab"), ("", ""));
    }
}
