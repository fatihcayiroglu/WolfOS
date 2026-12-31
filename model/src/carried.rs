//! What a person drags from one window to another (ADR-0585).
//!
//! It is a text, or the names of files. A program can only begin with what the person
//! holds a button for in its window. The window under the pointer is told that something
//! is there and of which kind, and can read it only once it was let go over that window.
//! What is dragged is always given and never taken away from where it was. The names of
//! files are names alone: they open nothing that the program could not open before.

/// The most bytes it holds.
pub const MOST: usize = 4096;
/// `DRAG(window, bytes, kind << 32 | length)`: the person drags this out of the window;
/// with a length of 0, nothing any more. Files: their paths, one a line.
pub const SYS_DRAG: u64 = 108;
/// `DROPPED(window, to, at << 32 | room)`: what was let go over the window, from `at` on:
/// how many bytes, and 0 at its end.
pub const SYS_DROPPED: u64 = 109;

pub use crate::clipboard::No;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Text = 0,
    /// Paths from the volume's root, one a line.
    Files = 1,
}

impl Kind {
    pub fn of(number: u64) -> Option<Self> {
        [Self::Text, Self::Files].into_iter().find(|&kind| kind as u64 == number)
    }
}

/// Whose window: a program's, or one of the desktop's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Whose {
    Program(u32),
    Own(u32),
}

/// What windows are to be told.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Moved {
    /// It is not over this one any more.
    pub left: Option<Whose>,
    pub over: Option<Whose>,
}

pub struct Carried {
    bytes: [u8; MOST],
    len: usize,
    kind: Kind,
    /// The window it is held in; none once it was let go.
    from: Option<Whose>,
    over: Option<Whose>,
    /// The window it was let go over.
    given: Option<Whose>,
}

impl Carried {
    pub const fn new() -> Self {
        Self { bytes: [0; MOST], len: 0, kind: Kind::Text, from: None, over: None, given: None }
    }

    /// The person drags `bytes` out of a window. What acts instead of being read is left
    /// out, as from the clipboard. What was dragged before is gone.
    pub fn begin(&mut self, from: Whose, kind: Kind, bytes: &[u8]) -> Result<(), No> {
        let text = core::str::from_utf8(bytes).map_err(|_| No::Invalid)?;
        if text.len() > MOST {
            return Err(No::Invalid);
        }
        self.empty();
        let mut letters = text.chars().peekable();
        while let Some(letter) = letters.next() {
            let letter = match letter {
                '\r' => {
                    letters.next_if_eq(&'\n');
                    '\n'
                }
                '\n' => letter,
                '\t' if kind == Kind::Text => letter,
                _ if letter.is_control() => continue,
                _ => letter,
            };
            let end = self.len + letter.len_utf8();
            letter.encode_utf8(&mut self.bytes[self.len..end]);
            self.len = end;
        }
        if self.len == 0 {
            return Err(No::Invalid);
        }
        (self.kind, self.from) = (kind, Some(from));
        Ok(())
    }

    /// Nothing of it stays in memory.
    fn empty(&mut self) {
        self.bytes[..self.len].fill(0);
        (self.len, self.from, self.over, self.given) = (0, None, None, None);
    }

    /// Whose window it is held in.
    pub fn from(&self) -> Option<Whose> {
        self.from
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// The pointer is over this window. The one it is dragged out of sees to itself.
    pub fn moves(&mut self, over: Option<Whose>) -> Moved {
        if self.from.is_none() {
            return Moved::default();
        }
        let over = over.filter(|_| over != self.from);
        let before = core::mem::replace(&mut self.over, over);
        Moved { left: before.filter(|_| before != over), over }
    }

    /// The button is up: whose it is now, if it is over a window.
    pub fn let_go(&mut self) -> Option<Whose> {
        self.from.take()?;
        self.given = self.over.take();
        if self.given.is_none() {
            self.empty();
        }
        self.given
    }

    /// It is not dragged any more: the window that is to be told so.
    pub fn stop(&mut self) -> Option<Whose> {
        self.from?;
        let over = self.over;
        self.empty();
        over
    }

    /// The window is no more: the next in its place is another's. One that is to be told.
    pub fn closed(&mut self, window: Whose) -> Option<Whose> {
        if self.given == Some(window) {
            self.empty();
        }
        if self.from == Some(window) {
            return self.stop();
        }
        self.over = self.over.filter(|&over| over != window);
        None
    }

    /// For the window it was let go over: what it is, from `at` on.
    pub fn take(&self, window: Whose, at: usize) -> Result<&str, No> {
        if self.given != Some(window) {
            return Err(No::Denied);
        }
        core::str::from_utf8(&self.bytes[..self.len]).ok().and_then(|text| text.get(at..)).ok_or(No::Invalid)
    }
    /// The same for a program, which may ask for a part of a letter.
    pub fn take_bytes(&self, window: Whose, at: usize) -> Result<&[u8], No> {
        self.take(window, 0)?.as_bytes().get(at..).ok_or(No::Invalid)
    }
}

impl Default for Carried {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{boxed::Box, vec, vec::Vec};
    const A: Whose = Whose::Program(1);
    const B: Whose = Whose::Program(2);
    const FILES: Whose = Whose::Own(3);

    #[test]
    fn only_the_window_it_was_let_go_over_reads_it() {
        let mut it = Box::new(Carried::new());
        assert_eq!((it.from(), it.let_go(), it.moves(Some(A))), (None, None, Moved::default()));
        it.begin(A, Kind::Text, "söz".as_bytes()).unwrap();
        assert_eq!(it.moves(Some(A)), Moved::default());
        assert_eq!(it.moves(Some(B)), Moved { left: None, over: Some(B) });
        assert_eq!((it.take(B, 0), it.take(A, 0)), (Err(No::Denied), Err(No::Denied)));
        assert_eq!(it.moves(Some(FILES)), Moved { left: Some(B), over: Some(FILES) });
        assert_eq!(it.moves(Some(B)), Moved { left: Some(FILES), over: Some(B) });
        assert_eq!((it.let_go(), it.from(), it.let_go()), (Some(B), None, None));
        assert_eq!((it.take(B, 0), it.take(B, 2), it.take_bytes(B, 2), it.take(B, 4), it.take(B, 5)), (Ok("söz"), Err(No::Invalid), Ok(&"söz".as_bytes()[2..]), Ok(""), Err(No::Invalid)));
        assert_eq!((it.take(A, 0), it.take(FILES, 0)), (Err(No::Denied), Err(No::Denied)));
        // Nor what comes next, nor another in its place.
        it.begin(FILES, Kind::Files, b"docs/a.txt\nb").unwrap();
        assert_eq!((it.take(B, 0), it.kind()), (Err(No::Denied), Kind::Files));
        it.moves(Some(B));
        it.let_go();
        assert_eq!(it.take(B, 0), Ok("docs/a.txt\nb"));
        assert_eq!((it.closed(B), it.take(B, 0)), (None, Err(No::Denied)));
        assert!(it.bytes.iter().all(|&b| b == 0));
    }

    #[test]
    fn it_ends_without_being_given() {
        let mut it = Box::new(Carried::new());
        for end in 0..4 {
            it.begin(A, Kind::Text, b"secret").unwrap();
            it.moves(Some(B));
            match end {
                0 => assert_eq!(it.stop(), Some(B)),
                1 => assert_eq!(it.closed(A), Some(B)),
                2 => {
                    assert_eq!(it.closed(B), None);
                    assert_eq!(it.let_go(), None);
                }
                _ => {
                    assert_eq!(it.moves(None), Moved { left: Some(B), over: None });
                    assert_eq!(it.let_go(), None);
                }
            }
            assert_eq!((it.from(), it.take(B, 0), it.take(A, 0)), (None, Err(No::Denied), Err(No::Denied)), "{end}");
            assert!(it.bytes.iter().all(|&b| b == 0), "{end}");
        }
    }

    #[test]
    fn it_can_only_be_read_and_has_an_end() {
        let mut it = Box::new(Carried::new());
        let mut kept = |kind, bytes: &[u8]| -> Result<Vec<u8>, No> {
            it.begin(A, kind, bytes)?;
            it.moves(Some(B));
            it.let_go();
            it.take_bytes(B, 0).map(<[u8]>::to_vec)
        };
        assert_eq!(kept(Kind::Text, "a\r\nb\rc\x1b[31m\0\u{9b}\td".as_bytes()), Ok(b"a\nb\nc[31m\td".to_vec()));
        assert_eq!(kept(Kind::Files, b"a\tb\nc"), Ok(b"ab\nc".to_vec()));
        for bad in [&b""[..], b"\x1b", b"\xff", b"g\xc3", &[b'a'; MOST + 1]] {
            assert_eq!(kept(Kind::Text, bad), Err(No::Invalid));
        }
        assert_eq!(kept(Kind::Text, &[b'a'; MOST]), Ok(vec![b'a'; MOST]));
        assert_eq!((Kind::of(0), Kind::of(1), Kind::of(2)), (Some(Kind::Text), Some(Kind::Files), None));
    }
}
