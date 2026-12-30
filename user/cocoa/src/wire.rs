//! What a Wayland client says and hears: words of 32 bits, each message with
//! the object, its length and its number in front.

use alloc::{string::String, vec::Vec};

/// Requests that are to be sent.
#[derive(Debug, Default)]
pub struct Out {
    pub words: Vec<u32>,
    /// Files that go with them, in their order.
    pub files: Vec<i32>,
}
/// One request, written word by word.
pub struct Request<'a> {
    out: &'a mut Out,
    from: usize,
}
impl Out {
    pub fn ask(&mut self, object: u32, code: u16) -> Request<'_> {
        let from = self.words.len();
        self.words.extend([object, code.into()]);
        Request { out: self, from }
    }
    pub fn bytes(&self) -> Vec<u8> {
        self.words.iter().flat_map(|word| word.to_ne_bytes()).collect()
    }
}
impl Request<'_> {
    pub fn number(self, word: u32) -> Self {
        self.out.words.push(word);
        self
    }
    pub fn numbers(self, words: &[i32]) -> Self {
        self.out.words.extend(words.iter().map(|&word| word as u32));
        self
    }
    pub fn text(self, text: &str) -> Self {
        // A zero ends it for whoever reads it.
        let text = text.split('\0').next().unwrap_or_default();
        self.out.words.push(text.len() as u32 + 1);
        let from = self.out.words.len();
        self.out.words.resize(from + text.len() / 4 + 1, 0);
        for (n, byte) in text.bytes().enumerate() {
            self.out.words[from + n / 4] |= u32::from(byte) << (8 * (n % 4));
        }
        self
    }
    pub fn file(self, file: i32) -> Self {
        self.out.files.push(file);
        self
    }
}
impl Drop for Request<'_> {
    fn drop(&mut self) {
        let bytes = 4 * (self.out.words.len() - self.from) as u32;
        self.out.words[self.from + 1] |= bytes << 16;
    }
}

/// What was heard.
#[derive(Debug, Default)]
pub struct In(Vec<u8>);
#[derive(Debug, PartialEq, Eq)]
pub struct Told {
    pub object: u32,
    pub code: u16,
    pub words: Vec<u32>,
}
impl In {
    pub fn push(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }
    /// The next message that is whole; `Err` for what can not be one.
    pub fn next(&mut self) -> Result<Option<Told>, ()> {
        let word = |at: usize| self.0.get(at..at + 4).map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]));
        let Some((object, second)) = word(0).zip(word(4)) else { return Ok(None) };
        let size = (second >> 16) as usize;
        if size < 8 || size % 4 != 0 {
            return Err(());
        }
        if self.0.len() < size {
            return Ok(None);
        }
        let words = (2..size / 4).filter_map(|n| word(4 * n)).collect();
        self.0.drain(..size);
        Ok(Some(Told { object, code: second as u16, words }))
    }
}
impl Told {
    pub fn number(&self, at: usize) -> u32 {
        self.words.get(at).copied().unwrap_or(0)
    }
    pub fn signed(&self, at: usize) -> i32 {
        self.number(at) as i32
    }
    /// A number with 8 bits behind its point.
    pub fn fixed(&self, at: usize) -> f64 {
        f64::from(self.signed(at)) / 256.
    }
    /// The text whose length is at `at`, and what follows it.
    pub fn text(&self, at: usize) -> (String, usize) {
        let size = self.number(at) as usize;
        let words = self.words.get(at + 1..).unwrap_or_default();
        let bytes: Vec<u8> = words.iter().take(size.div_ceil(4)).flat_map(|word| word.to_ne_bytes()).take(size.saturating_sub(1)).collect();
        (String::from_utf8_lossy(&bytes).into_owned(), (at + 1).saturating_add(size.div_ceil(4)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_said_can_be_heard() {
        let mut out = Out::default();
        out.ask(3, 0).number(7).text("wl_shm").number(1).number(9).file(5);
        out.ask(4, 2);
        out.ask(5, 1).text("wolf").numbers(&[-1, 256]);
        assert_eq!(out.files, [5]);
        let mut all = In::default();
        let bytes = out.bytes();
        // In pieces, as it may come.
        let mut heard = Vec::new();
        for part in bytes.chunks(5) {
            all.push(part);
            while let Some(one) = all.next().unwrap() {
                heard.push(one);
            }
        }
        assert_eq!(heard.len(), 3);
        assert_eq!((heard[0].object, heard[0].code, heard[0].number(0)), (3, 0, 7));
        let (text, next) = heard[0].text(1);
        assert_eq!((text.as_str(), heard[0].number(next), heard[0].number(next + 1)), ("wl_shm", 1, 9));
        assert_eq!(heard[1], Told { object: 4, code: 2, words: Vec::new() });
        let (text, next) = heard[2].text(0);
        assert_eq!((text.as_str(), heard[2].signed(next), heard[2].fixed(next + 1)), ("wolf", -1, 1.));
    }

    #[test]
    fn what_is_wrong_is_not_believed() {
        for wrong in [0u32, 4 << 16, 9 << 16, 0xffff_0000 | 3] {
            let mut all = In::default();
            all.push(&[1u32, wrong].map(u32::to_ne_bytes).concat());
            assert_eq!(all.next(), Err(()), "{wrong:#x}");
        }
        let short = Told { object: 1, code: 0, words: [u32::MAX, 0x41].to_vec() };
        assert_eq!(short.text(0).0.len(), 4);
        assert_eq!(short.text(9), (String::new(), 10));
    }
}
