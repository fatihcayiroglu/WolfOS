//! What goes over the socket: messages of 32-bit words.

use alloc::{collections::VecDeque, string::String, vec::Vec};

/// A message is at most so long: its length has 16 bits, and nobody needs more.
const LONGEST: usize = 32 * 1024;

/// Bytes that came, until they are whole messages.
#[derive(Default)]
pub struct Input(Vec<u8>);

impl Input {
    pub fn put(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }
    /// The next message: for which object, which one of its requests, and its
    /// words; Err if there can be none like it.
    pub fn next(&mut self) -> Result<Option<(u32, u16, Vec<u8>)>, ()> {
        let Some(head) = self.0.first_chunk::<8>() else { return Ok(None) };
        let object = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
        let (code, length) = (u16::from_le_bytes([head[4], head[5]]), usize::from(u16::from_le_bytes([head[6], head[7]])));
        if length < 8 || length % 4 != 0 || length > LONGEST {
            return Err(());
        }
        if self.0.len() < length {
            return Ok(None);
        }
        let words = self.0[8..length].to_vec();
        self.0.drain(..length);
        Ok(Some((object, code, words)))
    }
}

/// The words of a message, one after another. Err: it is not what it should be.
pub struct Words<'a> {
    left: &'a [u8],
}

impl<'a> Words<'a> {
    pub fn new(left: &'a [u8]) -> Self {
        Self { left }
    }
    pub fn number(&mut self) -> Result<u32, ()> {
        let (word, left) = self.left.split_first_chunk::<4>().ok_or(())?;
        self.left = left;
        Ok(u32::from_le_bytes(*word))
    }
    pub fn signed(&mut self) -> Result<i32, ()> {
        self.number().map(|n| n as i32)
    }
    /// None for one that is not given.
    pub fn text(&mut self) -> Result<Option<String>, ()> {
        let length = self.number()? as usize;
        if length == 0 {
            return Ok(None);
        }
        let whole = length.checked_next_multiple_of(4).filter(|&n| n <= self.left.len()).ok_or(())?;
        let (text, left) = self.left.split_at(whole);
        self.left = left;
        let text = text[..length].strip_suffix(&[0]).ok_or(())?;
        Ok(Some(String::from_utf8_lossy(text).into_owned()))
    }
}

/// A message on its way out.
pub struct Message(Vec<u8>);

impl Message {
    pub fn new(object: u32, code: u16) -> Self {
        let mut bytes = Vec::with_capacity(32);
        bytes.extend_from_slice(&object.to_le_bytes());
        bytes.extend_from_slice(&u32::from(code).to_le_bytes());
        Self(bytes)
    }
    pub fn number(mut self, n: u32) -> Self {
        self.0.extend_from_slice(&n.to_le_bytes());
        self
    }
    pub fn signed(self, n: i32) -> Self {
        self.number(n as u32)
    }
    /// A number of pixels, with eight bits behind the point.
    pub fn place(self, n: i32) -> Self {
        self.signed(n.saturating_mul(256))
    }
    pub fn text(self, text: &str) -> Self {
        // It ends with a zero, which none may have within.
        let text = text.split('\0').next().unwrap_or("");
        let mut this = self.number(text.len() as u32 + 1);
        this.0.extend_from_slice(text.as_bytes());
        this.0.push(0);
        this.0.resize(this.0.len().next_multiple_of(4), 0);
        this
    }
    pub fn numbers(self, all: &[u32]) -> Self {
        all.iter().fold(self.number(all.len() as u32 * 4), |message, &n| message.number(n))
    }
    fn whole(mut self) -> Vec<u8> {
        let length = self.0.len() as u16;
        self.0[6..8].copy_from_slice(&length.to_le_bytes());
        self.0
    }
}

/// What goes out: bytes, and files that go with the first of them.
pub type Part<F> = (Vec<u8>, Vec<F>);

pub struct Output<F>(VecDeque<Part<F>>);

impl<F> Default for Output<F> {
    fn default() -> Self {
        Self(VecDeque::new())
    }
}

impl<F> Output<F> {
    /// Parts are at most so long, if no message is longer.
    const PART: usize = 2048;

    pub fn put(&mut self, message: Message) {
        let bytes = message.whole();
        match self.0.back_mut() {
            Some((part, _)) if part.len() + bytes.len() <= Self::PART => part.extend_from_slice(&bytes),
            _ => self.0.push_back((bytes, Vec::new())),
        }
    }
    pub fn put_with(&mut self, message: Message, file: F) {
        self.0.push_back((message.whole(), Vec::from([file])));
    }
    pub fn first(&self) -> Option<&Part<F>> {
        self.0.front()
    }
    /// So many bytes of the first part are gone, and its files.
    pub fn sent(&mut self, count: usize) {
        if let Some((part, files)) = self.0.front_mut() {
            part.drain(..count.min(part.len()));
            files.clear();
            if part.is_empty() {
                self.0.pop_front();
            }
        }
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_go_in_pieces_and_come_out_whole() {
        let sent = Message::new(7, 3).number(9).text("Wolf").signed(-2).numbers(&[1, 2]).whole();
        assert_eq!(sent.len() % 4, 0);
        let mut input = Input::default();
        for byte in &sent[..sent.len() - 1] {
            input.put(&[*byte]);
            assert_eq!(input.next(), Ok(None));
        }
        input.put(&sent[sent.len() - 1..]);
        let (object, code, words) = input.next().unwrap().unwrap();
        assert_eq!((object, code), (7, 3));
        let mut words = Words::new(&words);
        assert_eq!(words.number(), Ok(9));
        assert_eq!(words.text(), Ok(Some("Wolf".into())));
        assert_eq!(words.signed(), Ok(-2));
        assert_eq!([words.number(), words.number(), words.number(), words.number()], [Ok(8), Ok(1), Ok(2), Err(())]);
    }

    #[test]
    fn what_is_no_message_is_refused() {
        for length in [0u8, 4, 7, 10] {
            let mut input = Input::default();
            input.put(&[1, 0, 0, 0, 0, 0, length, 0]);
            assert_eq!(input.next(), Err(()), "{length}");
        }
        // Longer than there is, and without its zero.
        assert_eq!(Words::new(&[9, 0, 0, 0, b'a', b'b', b'c', b'd']).text(), Err(()));
        assert_eq!(Words::new(&[4, 0, 0, 0, b'a', b'b', b'c', b'd']).text(), Err(()));
        assert_eq!(Words::new(&[0xff, 0xff, 0xff, 0xff]).text(), Err(()));
        assert_eq!(Words::new(&[0, 0, 0, 0]).text(), Ok(None));
    }

    #[test]
    fn files_go_with_the_first_byte_of_their_message() {
        let mut out = Output::default();
        out.put(Message::new(1, 0));
        out.put(Message::new(2, 0));
        out.put_with(Message::new(3, 0), 'f');
        out.put(Message::new(4, 0));
        assert_eq!(out.first().map(|(b, f)| (b.len(), f.len())), Some((16, 0)));
        out.sent(16);
        assert_eq!(out.first().map(|(b, f)| (b.len(), f.clone())), Some((16, vec!['f'])));
        out.sent(4);
        assert_eq!(out.first().map(|(b, f)| (b.len(), f.len())), Some((12, 0)));
        out.sent(12);
        assert!(out.is_empty());
    }
}
