//! Pipes: between threads here, and between processes on the family's board.

use alloc::{collections::VecDeque, rc::Rc, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ops::Deref,
};

use crate::{family, open::Open};
use wolfos_linuxabi::{
    errno::*,
    family::{Board, Moved},
};

/// Bytes on their way from one end to the other.
#[derive(Default)]
pub struct Pipe {
    bytes: RefCell<VecDeque<u8>>,
    /// How many have each end open.
    readers: Cell<usize>,
    writers: Cell<usize>,
    /// Which one of the family's it is, once other processes have it too: then
    /// the bytes are there.
    shared: Cell<Option<usize>>,
    /// Grows with whatever comes, for `epoll`'s edges.
    came: Cell<u64>,
    /// Open files that were sent with a byte (`SCM_RIGHTS`), by how many were
    /// written before it; and how many were written and read here.
    rights: RefCell<VecDeque<(u64, Vec<Rc<Open>>)>>,
    written: Cell<u64>,
    taken: Cell<u64>,
}

impl Pipe {
    fn board(&self) -> Option<(Board<'static>, usize)> {
        self.shared.get().and_then(|n| Some((family::board()?, n)))
    }
    /// How many bytes are in it, and whether somebody reads and writes.
    pub fn state(&self) -> (usize, bool, bool) {
        match self.board() {
            Some((board, n)) => board.pipe_state(n),
            None => (self.bytes.borrow().len(), self.readers.get() != 0, self.writers.get() != 0),
        }
    }
    /// Have others have it too.
    pub fn share(&self, board: &Board<'_>) -> Result<(), u64> {
        if self.shared.get().is_none() {
            let mut bytes = self.bytes.borrow_mut();
            let n = board.pipe(bytes.make_contiguous(), self.readers.get() != 0, self.writers.get() != 0).ok_or(EAGAIN)?;
            bytes.clear();
            self.shared.set(Some(n));
        }
        Ok(())
    }
    /// How much it holds at most.
    pub fn room(&self) -> usize {
        if self.shared.get().is_some() { wolfos_linuxabi::family::PIPE } else { PIPE }
    }
    pub fn read(&self, to: &mut [u8]) -> Moved {
        // The files of two messages are never told as one's.
        let most = self.rights.borrow().get(1).map_or(usize::MAX, |(at, _)| at.saturating_sub(self.taken.get()).max(1) as usize);
        let most = most.min(to.len());
        let moved = self.read_any(&mut to[..most]);
        if let Moved::Bytes(count) = moved {
            self.taken.set(self.taken.get() + count as u64);
        }
        moved
    }
    /// The files that came with what was read.
    pub fn rights(&self) -> Vec<Rc<Open>> {
        let mut rights = self.rights.borrow_mut();
        let mut all = Vec::new();
        while rights.front().is_some_and(|(at, _)| *at < self.taken.get()) {
            all.extend(rights.pop_front().map(|(_, files)| files).unwrap_or_default());
        }
        all
    }
    /// Whether somebody in this process reads it: nobody else can be given
    /// files.
    pub fn is_read_here(&self) -> bool {
        self.readers.get() != 0
    }
    /// Write, and have `files` go with the first of it.
    pub fn write_with(&self, from: &[u8], files: Vec<Rc<Open>>) -> Moved {
        let at = self.written.get();
        let moved = self.write(from);
        if !files.is_empty() && matches!(moved, Moved::Bytes(1..)) {
            self.rights.borrow_mut().push_back((at, files));
        }
        moved
    }
    fn read_any(&self, to: &mut [u8]) -> Moved {
        if let Some((board, n)) = self.board() {
            return board.read_pipe(n, to);
        }
        let mut bytes = self.bytes.borrow_mut();
        if bytes.is_empty() {
            return if self.writers.get() == 0 { Moved::Alone } else { Moved::Later };
        }
        let count = bytes.len().min(to.len());
        to.iter_mut().zip(bytes.drain(..count)).for_each(|(to, b)| *to = b);
        Moved::Bytes(count)
    }
    /// The same bytes will be there again.
    pub fn peek(&self, to: &mut [u8]) -> Moved {
        if let Some((board, n)) = self.board() {
            return board.peek_pipe(n, to);
        }
        let bytes = self.bytes.borrow();
        if bytes.is_empty() {
            return if self.writers.get() == 0 { Moved::Alone } else { Moved::Later };
        }
        to.iter_mut().zip(bytes.iter()).for_each(|(to, b)| *to = *b);
        Moved::Bytes(bytes.len().min(to.len()))
    }
    pub fn write(&self, from: &[u8]) -> Moved {
        let moved = self.write_any(from);
        if let Moved::Bytes(count) = moved {
            self.written.set(self.written.get() + count as u64);
        }
        moved
    }
    fn write_any(&self, from: &[u8]) -> Moved {
        self.came.set(self.came.get() + 1);
        if let Some((board, n)) = self.board() {
            return board.write_pipe(n, from);
        }
        if self.readers.get() == 0 {
            return Moved::Alone;
        }
        let mut bytes = self.bytes.borrow_mut();
        let room = PIPE - bytes.len();
        if room < from.len().min(WHOLE) {
            return Moved::Later;
        }
        let count = room.min(from.len());
        bytes.extend(&from[..count]);
        Moved::Bytes(count)
    }
    /// It changes when something came.
    pub fn came(&self) -> u64 {
        self.came.get() + if self.shared.get().is_some() { self.state().0 as u64 } else { 0 }
    }
    /// The family's one with this number, as a process that is a copy has it.
    pub fn of_family(n: usize) -> Rc<Self> {
        Rc::new(Self { shared: Cell::new(Some(n)), ..Self::default() })
    }
    pub fn shared(&self) -> Option<usize> {
        self.shared.get()
    }
    /// One end of it is closed; the last one here is told to the others.
    fn less(&self, reads: bool) {
        let count = if reads { &self.readers } else { &self.writers };
        count.set(count.get() - 1);
        if count.get() == 0
            && let Some((board, n)) = self.board()
        {
            board.leave_pipe(n, reads, !reads);
            family::tell();
        }
    }
}
const PIPE: usize = 64 * 1024;
/// Writes up to this size are never mixed with others.
pub const WHOLE: usize = 4096;

/// One end, open as long as it is there.
pub struct End<const READS: bool>(Rc<Pipe>);
pub type Reader = End<true>;
pub type Writer = End<false>;
impl<const READS: bool> End<READS> {
    pub fn new(pipe: Rc<Pipe>) -> Self {
        let count = if READS { &pipe.readers } else { &pipe.writers };
        count.set(count.get() + 1);
        Self(pipe)
    }
}
impl<const READS: bool> Drop for End<READS> {
    fn drop(&mut self) {
        self.0.less(READS);
    }
}
impl<const READS: bool> Deref for End<READS> {
    type Target = Pipe;
    fn deref(&self) -> &Pipe {
        &self.0
    }
}
