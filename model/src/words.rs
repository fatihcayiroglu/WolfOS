//! The word lists the Chinese and Japanese input methods choose from
//! (ADR-0452), read from the file `scripts/build_word_resource.py` writes.
//!
//! The file comes from the start medium and may be damaged: every offset
//! and length is checked where it is used, a wrong one ends the search, and
//! no search looks at more than a fixed number of words.

/// Words in a block; the index has the offset of each block's first.
const BLOCK: usize = 32;
/// The longest reading looked up whole, in keys: letters or kana.
pub const LONGEST: usize = 48;
/// The words in the likeliest reading of a whole text.
pub const WORDS: usize = LONGEST;
const MAGIC: &[u8; 8] = b"WOLFWRD1";
const TAIL: &[u8; 8] = b"WOLFWRDS";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum List {
    Chinese = 0,
    Japanese = 1,
}

/// The kinds of words a list has at most.
const KINDS: usize = 256;
/// How many words with one reading a sentence is made from.
const ALIKE: usize = 40;
/// How many chosen words are remembered, and what they cost less.
const CHOSEN: usize = 256;
const LIKED: i32 = 3000;
const FAR: i32 = i32::MAX;

#[derive(Clone, Copy)]
struct End {
    cost: i32,
    place: u32,
    before: u8,
}

impl End {
    const NONE: Self = Self { cost: FAR, place: 0, before: 0 };
    const ZERO: Self = Self { cost: 0, ..Self::NONE };
}

/// What reading a sentence is worked out in: too large for a stack, and all
/// zero at first, so that a static one takes no room in the kernel's file.
///
/// It also keeps which words were chosen last, which come before others with
/// their reading from then on, until WolfOS is switched off.
pub struct Reader {
    ends: [[End; KINDS]; LONGEST + 1],
    chosen: [u32; CHOSEN],
    next: usize,
}

impl Reader {
    pub const fn new() -> Self {
        Self { ends: [[End::ZERO; KINDS]; LONGEST + 1], chosen: [0; CHOSEN], next: 0 }
    }

    /// Remember that a word was chosen.
    pub fn choose(&mut self, place: u32) {
        if !self.chosen(place) {
            self.chosen[self.next] = place;
            self.next = (self.next + 1) % CHOSEN;
        }
    }

    pub fn chosen(&self, place: u32) -> bool {
        self.chosen.contains(&place)
    }
}

impl Default for Reader {
    fn default() -> Self {
        Self::new()
    }
}

/// One word of a list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Word<'a> {
    pub key: &'a [u8],
    pub text: &'a str,
    /// Lower for a likelier word.
    pub cost: i16,
    /// Which words it goes well with.
    kind: u8,
    /// Where it stands, for [`Words::at`].
    pub place: u32,
    next: u32,
}

/// The lists: nothing until a file is [`found`](Self::find).
#[derive(Clone, Copy, Default)]
pub struct Words<'a> {
    file: &'a [u8],
}

fn number(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

impl<'a> Words<'a> {
    pub const NONE: Self = Self { file: &[] };

    /// The lists at the end of `file`, which may be the lists alone or have
    /// the fonts before them.
    pub fn find(file: &'a [u8]) -> Option<Self> {
        let (_, tail) = file.split_at_checked(file.len().checked_sub(16)?)?;
        let length = u64::from_le_bytes(tail.get(8..)?.try_into().ok()?);
        let from = file.len().checked_sub(usize::try_from(length).ok()?)?;
        let file = file.get(from..)?;
        (tail.get(..8)? == TAIL && file.get(..8)? == MAGIC).then_some(Self { file })
    }

    pub fn is_empty(&self) -> bool {
        self.file.is_empty()
    }

    /// The word at a place some search gave.
    pub fn at(&self, place: u32) -> Option<Word<'a>> {
        let from = place as usize;
        let key_len = usize::from(*self.file.get(from)?);
        let key = self.file.get(from + 1..from + 1 + key_len)?;
        let text_at = from + 2 + key_len;
        let text_len = usize::from(*self.file.get(text_at - 1)?);
        let text = core::str::from_utf8(self.file.get(text_at..text_at + text_len)?).ok()?;
        let cost = self.file.get(text_at + text_len..text_at + text_len + 3)?;
        let next = u32::try_from(text_at + text_len + 3).ok()?;
        // A word is some text on one line, whatever the file says.
        if key.is_empty() || text.is_empty() || text.chars().any(|c| c.is_control()) {
            return None;
        }
        Some(Word { key, text, kind: cost[0], cost: i16::from_le_bytes([cost[1], cost[2]]), place, next })
    }

    /// The first word of `list` whose key is `key` or comes after it.
    fn seek(&self, list: List, key: &[u8]) -> Option<(Word<'a>, u32)> {
        let head = 8 + 16 * list as usize;
        let (index, blocks, end) = (number(self.file, head)? as usize, number(self.file, head + 4)? as usize, number(self.file, head + 8)?);
        let first = |block: usize| self.at(number(self.file, index.checked_add(block.checked_mul(4)?)?)?);
        // The last block that begins before the key: the key's first word
        // is in it or is the one right after it.
        let (mut low, mut high) = (0, blocks);
        while low < high {
            let middle = low + (high - low) / 2;
            if first(middle)?.key < key { low = middle + 1 } else { high = middle }
        }
        let mut word = first(low.saturating_sub(1))?;
        for _ in 0..=BLOCK {
            if word.key >= key {
                return Some((word, end));
            }
            word = self.after(word, end)?;
        }
        None
    }

    fn after(&self, word: Word<'a>, end: u32) -> Option<Word<'a>> {
        if word.next >= end { None } else { self.at(word.next) }
    }

    /// The words with exactly this key, the likeliest first.
    pub fn with(&self, list: List, key: &[u8]) -> impl Iterator<Item = Word<'a>> + use<'a> {
        let words = *self;
        let mut now = words.seek(list, key).filter(|(word, _)| word.key == key);
        core::iter::from_fn(move || {
            let (word, end) = now?;
            now = words.after(word, end).filter(|next| next.key == word.key).map(|next| (next, end));
            Some(word)
        })
    }

    /// The words whose key begins with this one and goes on, among the
    /// `most` first in the order of their keys.
    pub fn beginning<'k>(&self, list: List, key: &'k [u8], most: usize) -> impl Iterator<Item = Word<'a>> + use<'a, 'k> {
        let words = *self;
        let mut now = words.seek(list, key);
        core::iter::from_fn(move || {
            let (word, end) = now?;
            now = words.after(word, end).map(|next| (next, end));
            Some(word)
        })
        .take(most)
        .take_while(move |word| word.key.starts_with(key))
        .filter(move |word| word.key.len() > key.len())
    }

    /// Whether some word's key begins with this one.
    pub fn begins(&self, list: List, key: &[u8]) -> bool {
        self.seek(list, key).is_some_and(|(word, _)| word.key.starts_with(key))
    }

    /// What a word of kind `next` costs after one of kind `before`.
    fn after_kind(&self, table: usize, kinds: usize, before: usize, next: usize) -> i32 {
        let at = table + 4 + 2 * (before * kinds + next);
        self.file.get(at..at + 2).map_or(0, |cost| i16::from_le_bytes([cost[0], cost[1]]).into())
    }

    /// Read `keys` as the likeliest row of words, into `row` as their
    /// places. How many, and how many keys they cover: fewer than all if
    /// the rest is no word yet.
    pub fn read(&self, list: List, keys: &[u8], reader: &mut Reader, row: &mut [u32; WORDS]) -> (usize, usize) {
        self.row(list, keys, reader, row).unwrap_or((0, 0))
    }

    fn row(&self, list: List, keys: &[u8], reader: &mut Reader, row: &mut [u32; WORDS]) -> Option<(usize, usize)> {
        let keys = &keys[..keys.len().min(LONGEST)];
        let table = number(self.file, 8 + 16 * list as usize + 12)? as usize;
        let kinds = (number(self.file, table)? as usize).min(KINDS);
        // For each position and kind: the least cost of a row of words that
        // ends there with a word of that kind, that word, and the kind of
        // the word before it.
        let Reader { ends, chosen, .. } = reader;
        ends.iter_mut().for_each(|end| *end = [End::NONE; KINDS]);
        ends[0][0] = End::ZERO;
        for from in 0..keys.len() {
            if ends[from].iter().all(|end| end.cost == FAR) {
                continue;
            }
            for to in from + 1..=keys.len() {
                let key = &keys[from..to];
                let Some((first, _)) = self.seek(list, key) else { break };
                if !first.key.starts_with(key) {
                    break;
                }
                for word in self.with(list, key).take(ALIKE) {
                    let kind = usize::from(word.kind);
                    if kind >= kinds {
                        continue;
                    }
                    let own = i32::from(word.cost) - if chosen.contains(&word.place) { LIKED } else { 0 };
                    for before in 0..kinds {
                        let end = ends[from][before];
                        if end.cost == FAR {
                            continue;
                        }
                        let cost = end.cost + own + self.after_kind(table, kinds, before, kind);
                        if cost < ends[to][kind].cost {
                            ends[to][kind] = End { cost, place: word.place, before: before as u8 };
                        }
                    }
                }
            }
        }
        let best = |at: usize| {
            (0..kinds).filter(|&kind| ends[at][kind].cost != FAR).min_by_key(|&kind| ends[at][kind].cost + self.after_kind(table, kinds, kind, 0))
        };
        let (covered, mut kind) = (1..=keys.len()).rev().find_map(|at| Some((at, best(at)?)))?;
        let (mut at, mut count) = (covered, 0);
        while at > 0 {
            let end = ends[at][kind];
            row[count] = end.place;
            count += 1;
            at = at.checked_sub(self.at(end.place)?.key.len())?;
            kind = end.before.into();
        }
        row[..count].reverse();
        Some((count, covered))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub static WORDS_FILE: &[u8] = include_bytes!("../../boot/wolf-words.bin");

    fn texts(list: List, key: &[u8]) -> Vec<&'static str> {
        Words::find(WORDS_FILE).unwrap().with(list, key).map(|word| word.text).collect()
    }

    pub fn kana(text: &str) -> Vec<u8> {
        text.chars().map(|c| if c == 'ー' { 0x57 } else { (c as u32 - 0x3040) as u8 }).collect()
    }

    fn sentence(list: List, keys: &[u8]) -> String {
        let words = Words::find(WORDS_FILE).unwrap();
        let mut row = [0; WORDS];
        let (count, covered) = words.read(list, keys, &mut Reader::new(), &mut row);
        assert_eq!(covered, keys.len());
        row[..count].iter().map(|&place| words.at(place).unwrap().text).collect::<Vec<_>>().join(if std::env::var("PARTS").is_ok() { "|" } else { "" })
    }

    #[test]
    fn words_are_found_by_their_readings() {
        assert_eq!(texts(List::Chinese, b"zhongguo")[0], "中国");
        assert_eq!(texts(List::Chinese, b"nihao")[0], "你好");
        assert!(texts(List::Chinese, b"xing").contains(&"行") && texts(List::Chinese, b"hang").contains(&"行"));
        assert!(texts(List::Chinese, b"nv").contains(&"女"));
        assert_eq!(texts(List::Japanese, &kana("とうきょう"))[0], "東京");
        assert!(texts(List::Japanese, &kana("かんじ")).contains(&"漢字"));
        assert_eq!(texts(List::Chinese, b"zzz"), [""; 0]);
        assert_eq!(texts(List::Chinese, b""), [""; 0]);
        let words = Words::find(WORDS_FILE).unwrap();
        assert!(words.beginning(List::Chinese, b"zhonggu", 400).any(|word| word.text == "中国"));
        assert!(words.begins(List::Chinese, b"zhongg") && !words.begins(List::Chinese, b"vx"));
    }

    #[test]
    fn whole_sentences_are_read() {
        let mut wrong = 0;
        assert_eq!(sentence(List::Chinese, b"womenshizhongguoren"), "我们是中国人");
        assert_eq!(sentence(List::Chinese, b"jintiantianqihenhao"), "今天天气很好");
        for (read, want) in [
            ("にほんごをべんきょうします", "日本語を勉強します"),
            ("とうきょうにいきます", "東京に行きます"),
            ("わたしはがくせいです", "私は学生です"),
            ("ほんをよんでいます", "本を読んでいます"),
            ("あしたともだちとえいがをみる", "明日友達と映画を見る"),
            ("あたらしいくるまをかいました", "新しい車を買いました"),
            ("えきのまえでまっています", "駅の前で待っています"),
        ] {
            let got = sentence(List::Japanese, &kana(read));
            if got != want { println!("{got} instead of {want}"); wrong += 1; }
        }
        for (read, want) in [
            ("wozaibeijingdaxuexuexi", "我在北京大学学习"),
            ("tamingtianqushanghai", "他明天去上海"),
            ("zhongwenshurufa", "中文输入法"),
        ] {
            let got = sentence(List::Chinese, read.as_bytes());
            if got != want { println!("{got} instead of {want}"); wrong += 1; }
        }
        assert_eq!(wrong, 0);
    }

    /// Words that sound alike can only be told apart by who writes: a word
    /// chosen once comes first from then on.
    #[test]
    fn chosen_words_come_first_afterwards() {
        let words = Words::find(WORDS_FILE).unwrap();
        let mut reader = Reader::new();
        let mut row = [0; WORDS];
        let mut read = |reader: &mut Reader, list, keys: &[u8]| -> String {
            let (count, _) = words.read(list, keys, reader, &mut row);
            row[..count].iter().map(|&place| words.at(place).unwrap().text).collect()
        };
        for (list, key, text, sentence, before, after) in [
            (List::Japanese, kana("てんき"), "天気", kana("きょうはてんきがいい"), "今日は転記が良い", "今日は天気が良い"),
            (List::Chinese, b"yibei".to_vec(), "一杯", b"qinggeiwoyibeikafei".to_vec(), "请给我以北咖啡", "请给我一杯咖啡"),
        ] {
            assert_eq!(read(&mut reader, list, &sentence), before);
            reader.choose(words.with(list, &key).find(|word| word.text == text).unwrap().place);
            assert_eq!(read(&mut reader, list, &sentence), after);
        }
        (0..CHOSEN as u32).for_each(|place| reader.choose(1_000_000 + place));
        assert!(!reader.chosen(words.with(List::Japanese, &kana("てんき")).nth(1).unwrap().place));
    }

    /// Every word of both lists is found again by its own key.
    #[test]
    fn the_lists_are_whole_and_in_order() {
        let words = Words::find(WORDS_FILE).unwrap();
        for list in [List::Chinese, List::Japanese] {
            let (mut now, end) = words.seek(list, &[0]).unwrap();
            let mut count = 1;
            while let Some(next) = words.after(now, end) {
                assert!(now.key <= next.key && (list == List::Japanese || now.key < next.key || now.cost <= next.cost));
                if count % 7 == 0 {
                    assert!(words.with(list, next.key).any(|word| word.place == next.place));
                }
                (now, count) = (next, count + 1);
            }
            assert!(count >= 90_000, "{count}");
        }
        let behind: Vec<u8> = [b"fonts before it", WORDS_FILE].concat();
        assert_eq!(Words::find(&behind).unwrap().with(List::Chinese, b"nihao").next().unwrap().text, "你好");
        for bad in [&b""[..], b"WOLFWRDS", &WORDS_FILE[..1000], &WORDS_FILE[4..]] {
            assert!(Words::find(bad).is_none());
        }
        assert_eq!(Words::NONE.with(List::Chinese, b"nihao").count(), 0);
    }

    #[test]
    fn damaged_lists_give_wrong_words_at_worst() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut random = |n: usize| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed % n as u64) as usize };
        let mut file = WORDS_FILE.to_vec();
        let mut reader = Reader::new();
        for round in 0..400 {
            let at = if round % 2 == 0 { 8 + random(24) } else { 32 + random(file.len() - 48) };
            let old = file[at];
            file[at] = random(256) as u8;
            let words = Words::find(&file).unwrap();
            let mut row = [0; WORDS];
            for list in [List::Chinese, List::Japanese] {
                words.read(list, b"zhongguoren", &mut reader, &mut row);
                assert!(words.beginning(list, b"zh", 300).count() <= 300);
                assert!(words.with(list, &[1, 2]).take(100_000).count() < 100_000);
            }
            if round % 5 != 0 {
                file[at] = old;
            }
        }
    }
}
