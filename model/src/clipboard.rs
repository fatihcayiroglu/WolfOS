//! The desktop's one clipboard, and what programs may do with it (ADR-0553).
//!
//! What a person copied can be a passphrase. So a program is given the text only
//! once the person pressed Ctrl+V or Shift+Insert in its window, and that text
//! alone: once another is there, they must do so again. And it may put a text
//! there only once the person did something in it. A window is its place among
//! the programs' windows, below 32.

/// The most bytes it holds.
pub const MOST: usize = 32 * 1024;
/// The most that one call moves.
pub const PART: usize = 4096;
/// `CLIP_SET(window, text, at << 32 | length)`: put a part of a text there; the
/// first, at 0, takes the place of what was there. How much is there by now.
pub const SYS_CLIP_SET: u64 = 101;
/// `CLIP_GET(window, to, at << 32 | room)`: the text from `at` on; how many bytes,
/// and 0 at its end. With no `to` and no room only whether there is any, 1 or 0,
/// which needs no key.
pub const SYS_CLIP_GET: u64 = 102;

/// Why a program may not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum No {
    /// The person did not ask for it here.
    Denied,
    /// Not the next part, or more than there is room for.
    Invalid,
}

pub struct Clipboard {
    text: [u8; MOST],
    len: usize,
    /// The window that puts a text there, and how much it has given.
    writing: Option<(u32, usize)>,
    /// Its last byte was a carriage return.
    returned: bool,
    /// Windows, a bit each, the person did something in since the text came.
    did: u32,
    /// Those they asked for the text in.
    asked: u32,
}

const fn bit(window: u32) -> u32 {
    if window < 32 { 1 << window } else { 0 }
}

impl Clipboard {
    pub const fn new() -> Self {
        Self { text: [0; MOST], len: 0, writing: None, returned: false, did: 0, asked: 0 }
    }

    /// The text; a letter that is not whole ends it.
    pub fn text(&self) -> &str {
        let bytes = &self.text[..self.len];
        match core::str::from_utf8(bytes) {
            Ok(text) => text,
            Err(error) => core::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap_or(""),
        }
    }

    /// The desktop's own windows put `text` there. False, and nothing changes, if
    /// it is too long.
    pub fn set(&mut self, text: &[u8]) -> bool {
        if text.len() > MOST {
            return false;
        }
        self.empty();
        self.text[..text.len()].copy_from_slice(text);
        self.len = text.len();
        true
    }

    /// The same for a text that comes in letters: `all` gives them again each time.
    pub fn set_from(&mut self, all: &dyn Fn(&mut dyn FnMut(char))) -> bool {
        let mut len = 0;
        all(&mut |ch| len += ch.len_utf8());
        if len > MOST {
            return false;
        }
        self.empty();
        all(&mut |ch| {
            if let Some(room) = self.text.get_mut(self.len..self.len + ch.len_utf8()) {
                self.len += ch.encode_utf8(room).len();
            }
        });
        true
    }

    /// Nothing of it stays in memory.
    fn empty(&mut self) {
        self.text[..self.len].fill(0);
        (self.len, self.writing, self.did, self.asked) = (0, None, 0, 0);
    }

    /// The person pressed a key or a button in a program's window; `paste` if it
    /// was one that asks for the text.
    pub fn pressed(&mut self, window: u32, paste: bool) {
        self.did |= bit(window);
        if paste {
            self.asked |= bit(window);
        }
    }
    /// The window is no more: the next in its place is another's.
    pub fn closed(&mut self, window: u32) {
        self.did &= !bit(window);
        self.asked &= !bit(window);
        self.writing = self.writing.filter(|&(own, _)| own != window);
    }

    /// A program's part of a text, from `at` on: how much it has given by now.
    pub fn give(&mut self, window: u32, at: usize, part: &[u8]) -> Result<usize, No> {
        if at == 0 {
            if self.did & bit(window) == 0 {
                return Err(No::Denied);
            }
            self.empty();
            (self.writing, self.returned) = (Some((window, 0)), false);
        }
        match self.writing {
            Some((own, given)) if own == window && given == at => {}
            Some((own, _)) if own == window => return Err(No::Invalid),
            _ => return Err(No::Denied),
        }
        if at + part.len() > MOST {
            return Err(No::Invalid);
        }
        for &byte in part {
            let last = self.len.checked_sub(1).map(|n| self.text[n]);
            match byte {
                // Lines end in one way.
                b'\n' if self.returned => {}
                b'\r' => self.put(b'\n'),
                b'\n' | b'\t' => self.put(byte),
                // Nothing that acts instead of being read, also of two bytes.
                0..0x20 | 0x7f => {}
                0x80..0xa0 if last == Some(0xc2) => {
                    self.len -= 1;
                    self.text[self.len] = 0;
                }
                _ => self.put(byte),
            }
            self.returned = byte == b'\r';
        }
        self.writing = Some((window, at + part.len()));
        Ok(at + part.len())
    }

    fn put(&mut self, byte: u8) {
        self.text[self.len] = byte;
        self.len += 1;
    }

    /// For the window the person asked for it in: the text from `at` on.
    pub fn take(&self, window: u32, at: usize) -> Result<&[u8], No> {
        if self.asked & bit(window) == 0 {
            return Err(No::Denied);
        }
        self.text().as_bytes().get(at..).ok_or(No::Invalid)
    }

    pub fn is_empty(&self) -> bool {
        self.text().is_empty()
    }
}

impl Default for Clipboard {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::boxed::Box;

    #[test]
    fn a_program_reads_only_the_text_the_person_pasted_in_it() {
        let mut clip = Box::new(Clipboard::new());
        assert!(clip.is_empty() && clip.set("gizli söz".as_bytes()) && !clip.is_empty());
        clip.pressed(3, false);
        assert_eq!(clip.take(3, 0), Err(No::Denied));
        clip.pressed(3, true);
        assert_eq!((clip.take(3, 0), clip.take(3, 6), clip.take(3, 10), clip.take(3, 99)), (Ok("gizli söz".as_bytes()), Ok("söz".as_bytes()), Ok(&b""[..]), Err(No::Invalid)));
        assert_eq!(clip.take(4, 0), Err(No::Denied));
        // One that is slow still gets it after the next key; not another text.
        clip.pressed(3, false);
        clip.pressed(4, true);
        assert!(clip.take(3, 0).is_ok() && clip.take(4, 0).is_ok());
        clip.closed(3);
        assert_eq!(clip.take(3, 0), Err(No::Denied));
        clip.set(b"next");
        assert_eq!(clip.take(4, 0), Err(No::Denied));
        clip.pressed(4, true);
        clip.give(4, 0, b"own").unwrap();
        assert_eq!(clip.take(4, 0), Err(No::Denied));
        // No window has such a place.
        clip.pressed(32, true);
        assert_eq!(clip.take(32, 0), Err(No::Denied));
        assert_eq!(clip.give(32, 0, b"x"), Err(No::Denied));
    }

    #[test]
    fn a_program_puts_one_text_there_after_what_the_person_did() {
        let mut clip = Box::new(Clipboard::new());
        clip.set(b"old");
        assert_eq!((clip.give(3, 0, b"new"), clip.give(3, 3, b"new"), clip.text()), (Err(No::Denied), Err(No::Denied), "old"));
        clip.pressed(3, false);
        assert_eq!(clip.give(4, 0, b"other"), Err(No::Denied));
        assert_eq!((clip.give(3, 0, b"one "), clip.give(3, 4, "iki ş".as_bytes()), clip.text()), (Ok(4), Ok(10), "one iki ş"));
        assert_eq!((clip.give(3, 4, b"x"), clip.give(4, 10, b"x"), clip.give(3, 0, b"x")), (Err(No::Invalid), Err(No::Denied), Err(No::Denied)));
        assert_eq!(clip.text(), "one iki ş");
        // Nothing of a longer one is left behind it.
        clip.pressed(3, false);
        assert_eq!((clip.give(3, 0, b""), clip.text(), clip.text.iter().all(|&b| b == 0)), (Ok(0), "", true));
        // Not once another text came, nor for another window in its place.
        clip.pressed(3, false);
        clip.set(b"copied since");
        assert_eq!(clip.give(3, 0, b"x"), Err(No::Denied));
        clip.pressed(3, false);
        clip.closed(3);
        assert_eq!((clip.give(3, 0, b"x"), clip.give(3, 1, b"x")), (Err(No::Denied), Err(No::Denied)));
    }

    #[test]
    fn what_programs_give_can_only_be_read() {
        let mut clip = Box::new(Clipboard::new());
        clip.pressed(1, false);
        clip.give(1, 0, b"a\r\nb\rc\x1b[31m\x07\0\x7f\td\xc2").unwrap();
        clip.give(1, 17, b"\x9b1m\xc2\xa9\n").unwrap();
        assert_eq!(clip.text(), "a\nb\nc[31m\td1m©\n");
        // A letter in two parts, one that never ends, and none at all.
        clip.pressed(1, false);
        clip.give(1, 0, b"g\xc3").unwrap();
        assert_eq!(clip.text(), "g");
        clip.give(1, 2, b"\xbc\xffh").unwrap();
        assert_eq!(clip.text(), "gü");
        clip.pressed(1, false);
        assert_eq!((clip.give(1, 0, b"a\r"), clip.give(1, 2, b"\n\nb"), clip.text()), (Ok(2), Ok(5), "a\n\nb"));
    }

    #[test]
    fn it_holds_so_much_and_no_more() {
        let mut clip = Box::new(Clipboard::new());
        assert!(clip.set(&[b'a'; MOST]) && !clip.set(&[b'b'; MOST + 1]));
        assert_eq!(clip.text().len(), MOST);
        let long = |put: &mut dyn FnMut(char)| (0..MOST).for_each(|_| put('ş'));
        assert!(!clip.set_from(&long) && clip.text().starts_with('a'));
        assert!(clip.set_from(&|put| "iki ş".chars().for_each(put)) && clip.text() == "iki ş");
        clip.pressed(1, false);
        for at in (0..MOST).step_by(PART) {
            assert_eq!(clip.give(1, at, &[b'c'; PART]), Ok(at + PART));
        }
        assert_eq!((clip.give(1, MOST, b"d"), clip.text().len()), (Err(No::Invalid), MOST));
    }
}
