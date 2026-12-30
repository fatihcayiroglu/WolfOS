//! The names of properties, each once.
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::vec::Vec;

use crate::heap::Key;
use crate::text::Text;

macro_rules! words {
    ($($number:literal $name:ident $text:literal,)*) => {
        /// Those the engine itself uses, by their numbers.
        const KNOWN: &[(Key, &str)] = &[$((Key::word($number), $text)),*];
        $(pub const $name: Key = Key::word($number);)*
    };
}

words! {
    0 LENGTH "length",
    1 PROTOTYPE "prototype",
    2 CONSTRUCTOR "constructor",
    3 NAME "name",
    4 MESSAGE "message",
    5 STACK "stack",
    6 CAUSE "cause",
    7 PROTO "__proto__",
    8 VALUE "value",
    9 DONE "done",
    10 NEXT "next",
    11 RETURN "return",
    12 TO_STRING "toString",
    13 VALUE_OF "valueOf",
    14 TO_JSON "toJSON",
    15 INDEX "index",
    16 INPUT "input",
    17 GROUPS "groups",
    18 LAST_INDEX "lastIndex",
    19 GET "get",
    20 SET "set",
    21 WRITABLE "writable",
    22 ENUMERABLE "enumerable",
    23 CONFIGURABLE "configurable",
    24 RAW "raw",
    25 EMPTY "",
    26 FLAGS "flags",
    27 SOURCE "source",
    28 HAS "has",
    29 DELETE "deleteProperty",
    30 OWN_KEYS "ownKeys",
    31 APPLY "apply",
    32 CONSTRUCT "construct",
}

/// Symbols by their place, the first four being the language's.
pub const ITERATOR: Key = Key::symbol(0);
pub const ASYNC_ITERATOR: Key = Key::symbol(1);
pub const HAS_INSTANCE: Key = Key::symbol(2);
pub const TO_PRIMITIVE: Key = Key::symbol(3);
pub const TO_STRING_TAG: Key = Key::symbol(4);

pub struct Names {
    words: Vec<Text>,
    places: BTreeMap<Text, u32>,
    symbols: Vec<Text>,
    private: u32,
    /// About how many bytes they take; they are never given back.
    pub size: usize,
}

impl Names {
    pub fn new() -> Self {
        let mut names = Self { words: Vec::new(), places: BTreeMap::new(), symbols: Vec::new(), private: 0, size: 0 };
        for (_, word) in KNOWN {
            names.word(&(*word).into());
        }
        for symbol in ["Symbol.iterator", "Symbol.asyncIterator", "Symbol.hasInstance", "Symbol.toPrimitive", "Symbol.toStringTag"] {
            names.symbol(symbol.into());
        }
        names
    }

    fn word(&mut self, text: &Text) -> Key {
        if let Some(at) = self.places.get(text) {
            return Key::word(*at);
        }
        let at = self.words.len() as u32;
        self.size += 80 + text.len() * 2;
        self.words.push(text.clone());
        self.places.insert(text.clone(), at);
        Key::word(at)
    }

    pub fn key(&mut self, text: &Text) -> Key {
        index(text.units()).map_or_else(|| self.word(text), Key::index)
    }

    /// The key of `text` if any object ever had such.
    pub fn known(&self, text: &Text) -> Option<Key> {
        index(text.units()).map(Key::index).or_else(|| self.places.get(text).map(|at| Key::word(*at)))
    }

    pub fn of(&mut self, text: &str) -> Key {
        self.key(&text.into())
    }

    pub fn symbol(&mut self, text: Text) -> Key {
        self.size += 40 + text.len() * 2;
        self.symbols.push(text);
        Key::symbol(self.symbols.len() as u32 - 1)
    }

    pub fn text(&self, key: Key) -> Text {
        match key.as_index() {
            Some(index) => format!("{index}").into(),
            None if key.is_symbol() => self.symbols[key.number()].clone(),
            None => self.words[key.number()].clone(),
        }
    }

    /// Another class.
    pub fn class(&mut self) -> u32 {
        self.private += 1;
        self.private
    }

    /// A private name of a class: no text a script can make is it.
    pub fn private(&mut self, class: u32, name: &str) -> Key {
        self.of(&format!("\0{class}#{name}"))
    }

    pub fn is_private(&self, key: Key) -> bool {
        key.as_index().is_none() && !key.is_symbol() && self.words[key.number()].units().first() == Some(&0)
    }
}

/// The whole number it is written as, if it can be a place in a list.
fn index(units: &[u16]) -> Option<u32> {
    if units.is_empty() || units.len() > 10 || (units[0] == u16::from(b'0') && units.len() > 1) {
        return None;
    }
    let value = units.iter().try_fold(0u64, |value, unit| Some(value * 10 + u64::from(char::from_u32((*unit).into())?.to_digit(10)?)))?;
    (value <= u64::from(Key::MOST)).then_some(value as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_names_have_their_numbers() {
        let mut names = Names::new();
        for (key, word) in KNOWN {
            assert!(names.of(word) == *key && names.text(*key).is(word), "{word}");
        }
        assert_eq!(names.of("12").as_index(), Some(12));
        for word in ["012", "-1", "1.5", "4294967296", "2147483648", "1a"] {
            assert!(names.of(word).as_index().is_none(), "{word}");
        }
    }
}
