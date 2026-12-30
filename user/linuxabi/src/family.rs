//! What the processes of a Linux program have in common (ADR-0542): who they
//! are, their pipes, where they are in the files they share, and whose turn it
//! is to change a file. It is all in memory that each of them has, and each may
//! end at any moment, so what a process holds is a bit of its own that others
//! can take away for it.
//!
//! Numbers read from there are only ever used as far as there is room for: a
//! program that writes nonsense over it can only confuse its own family.

use core::sync::atomic::{
    AtomicU8, AtomicU32,
    Ordering::{Acquire, Relaxed, Release, SeqCst},
};

use crate::tty;

/// Processes a family has room for: as many as WolfOS.
pub const MEMBERS: usize = 8;
pub const PIPES: usize = 14;
/// Files that are open in more than one process.
const PLACES: usize = 64;
const CHANGES: usize = 32;
/// Saved files that are remembered for those who have them open too.
const LOG: usize = 64;

/// Words, then bytes, a family's memory begins with.
pub const WORDS: usize = 1024;
const RING: usize = 28 * 1024;
/// What a pipe holds.
pub const PIPE: usize = 16 * 1024;
pub const BYTES: usize = RING + PIPES * PIPE;
/// All of it, in pages.
pub const PAGES: usize = (WORDS * 4 + BYTES) / 4096;
/// Writes up to this size are never mixed with others.
pub const WHOLE: usize = 4096;

const LOCK: usize = 0;
const SEQUENCE: usize = 1;
const SENDER: usize = 2;
const SENT: usize = 3;
const TAKEN: usize = 4;
/// How often somebody was told of a change.
const NEWS: usize = 5;
const MEMBER: usize = 16;
const PIPE_AT: usize = MEMBER + MEMBERS * 16;
const PLACE: usize = PIPE_AT + PIPES * 8;
const CHANGE: usize = PLACE + PLACES * 4;
const LOG_AT: usize = CHANGE + CHANGES * 4;
const TERMINAL: usize = LOG_AT + LOG * 4;
const _: () = assert!(TERMINAL + tty::SHARED <= WORDS && PAGES == 64);

// A member's words.
const STATE: usize = 0;
const PID: usize = 1;
const PARENT: usize = 2;
const GROUP: usize = 3;
const SESSION: usize = 4;
const STATUS: usize = 5;
const SIGNALS: usize = 6;
const FROM: usize = 8;
const PORT: usize = 9;
const SLEEPS: usize = 11;

// A pipe's.
const READERS: usize = 0;
const WRITERS: usize = 1;
const START: usize = 2;
const HELD: usize = 3;

/// How far a member is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    /// Nobody.
    Free,
    /// A copy of the one that made it.
    Copy,
    /// It gives back the memory it was lent, as it ends (`vfork`).
    Returning,
    /// It has a program of its own.
    Own,
    /// It ended, and its parent has not asked how.
    Ended,
}

impl Stage {
    fn of(word: u32) -> Self {
        match word {
            1 => Self::Copy,
            2 => Self::Returning,
            3 => Self::Own,
            4 => Self::Ended,
            _ => Self::Free,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Member {
    pub at: usize,
    pub stage: Stage,
    pub pid: u32,
    pub parent: u32,
    pub group: u32,
    pub session: u32,
    /// How it ended, as `wait` tells it.
    pub status: u32,
}

/// The parent of one whose own has ended: WolfOS has a process 1.
pub const NOBODY: u32 = 0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Moved {
    Bytes(usize),
    /// Not now.
    Later,
    /// Nobody is at the other end.
    Alone,
}

#[derive(Clone, Copy)]
pub struct Board<'a> {
    words: &'a [AtomicU32],
    bytes: &'a [AtomicU8],
    me: usize,
    /// What to do while another one is at it.
    pause: fn(),
}

impl<'a> Board<'a> {
    /// `words` and `bytes` are the family's memory, zero at first, and `me` which
    /// member this is.
    pub fn new(words: &'a [AtomicU32], bytes: &'a [AtomicU8], me: usize, pause: fn()) -> Option<Self> {
        (words.len() >= WORDS && bytes.len() >= BYTES && me < MEMBERS).then_some(Self { words, bytes, me, pause })
    }
    pub fn me(&self) -> usize {
        self.me
    }

    fn get(&self, at: usize) -> u32 {
        self.words[at].load(Acquire)
    }
    fn set(&self, at: usize, value: u32) {
        self.words[at].store(value, Release);
    }
    fn wide(&self, at: usize) -> u64 {
        u64::from(self.get(at)) | u64::from(self.get(at + 1)) << 32
    }
    fn set_wide(&self, at: usize, value: u64) {
        self.set(at, value as u32);
        self.set(at + 1, (value >> 32) as u32);
    }

    /// Do `f` while no other member does anything here. `f` doesn't ask for
    /// this again.
    fn alone<T>(&self, f: impl FnOnce() -> T) -> T {
        let own = self.me as u32 + 1;
        while self.words[LOCK].compare_exchange_weak(0, own, Acquire, Relaxed).is_err() {
            (self.pause)();
        }
        let done = f();
        self.words[LOCK].store(0, Release);
        done
    }

    // Members.

    fn member_at(&self, at: usize) -> usize {
        MEMBER + at % MEMBERS * 16
    }
    pub fn member(&self, at: usize) -> Member {
        let w = self.member_at(at);
        Member {
            at: at % MEMBERS,
            stage: Stage::of(self.get(w + STATE)),
            pid: self.get(w + PID),
            parent: self.get(w + PARENT),
            group: self.get(w + GROUP),
            session: self.get(w + SESSION),
            status: self.get(w + STATUS),
        }
    }
    /// All there are, ended ones too.
    pub fn members(&self) -> impl Iterator<Item = Member> + '_ {
        (0..MEMBERS).map(|at| self.member(at)).filter(|m| m.stage != Stage::Free)
    }
    pub fn is_alone(&self) -> bool {
        self.members().count() < 2
    }

    /// Room for one more, that `parent` makes: it is there from now on.
    pub fn enter(&self, parent: u32, group: u32, session: u32) -> Option<usize> {
        self.alone(|| {
            let at = (0..MEMBERS).find(|&at| self.member(at).stage == Stage::Free)?;
            let w = self.member_at(at);
            (0..16).for_each(|n| self.set(w + n, 0));
            for (word, value) in [(PARENT, parent), (GROUP, group), (SESSION, session), (STATE, Stage::Copy as u32)] {
                self.set(w + word, value);
            }
            Some(at)
        })
    }
    /// Its number, when it is known. A group of its own has the same.
    pub fn is(&self, at: usize, pid: u32) {
        let w = self.member_at(at);
        self.set(w + PID, pid);
        for word in [GROUP, SESSION] {
            if self.get(w + word) == 0 {
                self.set(w + word, pid);
            }
        }
    }
    pub fn set_stage(&self, stage: Stage) {
        self.set(self.member_at(self.me) + STATE, stage as u32);
    }
    pub fn set_group(&self, at: usize, group: u32) {
        self.set(self.member_at(at) + GROUP, group);
    }
    pub fn set_session(&self) {
        let w = self.member_at(self.me);
        self.set(w + GROUP, self.get(w + PID));
        self.set(w + SESSION, self.get(w + PID));
    }

    /// `at` has ended so: all it held is let go. Whoever sees it may say so, the
    /// first one counts. Its parent is to ask; without one it is gone.
    pub fn ended(&self, at: usize, status: u32) {
        let at = at % MEMBERS;
        // It may have ended in the middle of something.
        let _ = self.words[LOCK].compare_exchange(if at == self.me { u32::MAX } else { at as u32 + 1 }, 0, Release, Relaxed);
        self.alone(|| {
            let (w, own) = (self.member_at(at), self.member(at));
            if matches!(own.stage, Stage::Free | Stage::Ended) {
                return;
            }
            let others = !(1 << at);
            for pipe in (0..PIPES).map(pipe_at) {
                for side in [READERS, WRITERS] {
                    self.set(pipe + side, self.get(pipe + side) & others);
                }
            }
            for place in (0..PLACES).map(place_at) {
                self.set(place, self.get(place) & others);
            }
            for change in (0..CHANGES).map(change_at) {
                self.set(change + 3, self.get(change + 3) & others);
                if self.get(change + 2) == at as u32 + 1 {
                    self.set(change + 2, 0);
                }
            }
            if self.get(SENDER) == at as u32 + 1 {
                self.set(SENDER, 0);
            }
            // Its children are nobody's now; the ended ones nobody asks for.
            for child in self.members().filter(|m| m.parent == own.pid && m.at != at) {
                self.set(self.member_at(child.at) + PARENT, NOBODY);
                if child.stage == Stage::Ended {
                    self.set(self.member_at(child.at) + STATE, 0);
                }
            }
            self.set(w + STATUS, status);
            let heard = own.parent != NOBODY && self.members().any(|m| m.pid == own.parent && m.stage != Stage::Ended && m.at != at);
            self.set(w + STATE, if heard { Stage::Ended as u32 } else { 0 });
        });
    }
    /// Its parent knows how it ended, or it never began.
    pub fn forget(&self, at: usize) {
        self.set(self.member_at(at) + STATE, 0);
    }

    /// Send signals: bit `s - 1` is signal `s`.
    pub fn signal(&self, to: usize, set: u64, from: u32) {
        let w = self.member_at(to);
        self.set(w + FROM, from);
        self.words[w + SIGNALS].fetch_or(set as u32, Release);
        self.words[w + SIGNALS + 1].fetch_or((set >> 32) as u32, Release);
    }
    /// Those sent to this one, and who sent the last.
    pub fn signals(&self) -> (u64, u32) {
        let w = self.member_at(self.me);
        let set = [0, 1].map(|n| if self.get(w + SIGNALS + n) == 0 { 0 } else { self.words[w + SIGNALS + n].swap(0, Acquire) });
        (u64::from(set[0]) | u64::from(set[1]) << 32, self.get(w + FROM))
    }

    /// Where this one is woken.
    pub fn set_port(&self, port: u64) {
        self.set_wide(self.member_at(self.me) + PORT, port);
    }
    /// From then on it is told of changes; it looks at `news` once more before it
    /// sleeps, and one of the two has what comes in between. Whether it was told.
    pub fn sleeps(&self, now: bool) -> bool {
        self.words[self.member_at(self.me) + SLEEPS].swap(now.into(), SeqCst) == 0 && !now
    }
    /// It is another number after each change.
    pub fn news(&self) -> u32 {
        self.words[NEWS].load(SeqCst)
    }
    /// Something changed that others may wait for: to be said before they are told.
    pub fn tells(&self) {
        self.words[NEWS].fetch_add(1, SeqCst);
    }
    /// Where those are woken that sleep: each is told once.
    pub fn sleepers(&self) -> impl Iterator<Item = u64> + '_ {
        (0..MEMBERS).filter(|&at| at != self.me).map(|at| self.member_at(at)).filter_map(|w| {
            (self.words[w + SLEEPS].load(SeqCst) != 0 && self.words[w + SLEEPS].swap(0, SeqCst) != 0).then(|| self.wide(w + PORT)).filter(|&port| port != 0)
        })
    }

    /// What it knows of its terminal.
    pub fn terminal(&self) -> tty::Shared<'a> {
        // `new` has seen that there are so many.
        let words: &'a [AtomicU32] = self.words;
        tty::Shared::new(words[TERMINAL..].first_chunk().expect("WORDS has room for it"))
    }

    // Pipes.

    /// A pipe with `held` in it that this process has the given ends of.
    pub fn pipe(&self, held: &[u8], reads: bool, writes: bool) -> Option<usize> {
        if held.len() > PIPE || !(reads || writes) {
            return None;
        }
        self.alone(|| {
            let at = (0..PIPES).find(|&n| self.get(pipe_at(n) + READERS) | self.get(pipe_at(n) + WRITERS) == 0)?;
            let w = pipe_at(at);
            for (n, &byte) in held.iter().enumerate() {
                self.pipe_byte(at, n).store(byte, Relaxed);
            }
            let bit = 1 << self.me;
            for (word, value) in [(START, 0), (HELD, held.len() as u32), (READERS, if reads { bit } else { 0 }), (WRITERS, if writes { bit } else { 0 })] {
                self.set(w + word, value);
            }
            Some(at)
        })
    }
    fn pipe_byte(&self, pipe: usize, at: usize) -> &AtomicU8 {
        &self.bytes[RING + pipe % PIPES * PIPE + at % PIPE]
    }
    fn change_ends(&self, pipe: usize, reads: bool, writes: bool, change: impl Fn(u32) -> u32) {
        self.alone(|| {
            for (side, is) in [(READERS, reads), (WRITERS, writes)] {
                if is {
                    self.set(pipe_at(pipe) + side, change(self.get(pipe_at(pipe) + side)));
                }
            }
        });
    }
    /// Another member has these ends too.
    pub fn lend_pipe(&self, pipe: usize, to: usize, reads: bool, writes: bool) {
        self.change_ends(pipe, reads, writes, |mask| mask | 1 << (to % MEMBERS));
    }
    /// This process has them no more.
    pub fn leave_pipe(&self, pipe: usize, reads: bool, writes: bool) {
        self.change_ends(pipe, reads, writes, |mask| mask & !(1 << self.me));
    }
    /// How many bytes are in it, and whether somebody reads and writes.
    pub fn pipe_state(&self, pipe: usize) -> (usize, bool, bool) {
        let w = pipe_at(pipe);
        let (reads, writes) = (self.get(w + READERS) != 0, self.get(w + WRITERS) != 0);
        // Asked after: what the last one wrote before it went is seen.
        ((self.get(w + HELD) as usize).min(PIPE), reads, writes)
    }
    pub fn read_pipe(&self, pipe: usize, to: &mut [u8]) -> Moved {
        self.take_pipe(pipe, to, true)
    }
    /// The same bytes will be there again.
    pub fn peek_pipe(&self, pipe: usize, to: &mut [u8]) -> Moved {
        self.take_pipe(pipe, to, false)
    }
    fn take_pipe(&self, pipe: usize, to: &mut [u8], takes: bool) -> Moved {
        self.alone(|| {
            let (held, _, writes) = self.pipe_state(pipe);
            if held == 0 {
                return if writes { Moved::Later } else { Moved::Alone };
            }
            let w = pipe_at(pipe);
            let (start, count) = (self.get(w + START) as usize % PIPE, held.min(to.len()));
            for (n, byte) in to[..count].iter_mut().enumerate() {
                *byte = self.pipe_byte(pipe, start + n).load(Relaxed);
            }
            if takes {
                self.set(w + START, ((start + count) % PIPE) as u32);
                self.set(w + HELD, (held - count) as u32);
            }
            Moved::Bytes(count)
        })
    }
    pub fn write_pipe(&self, pipe: usize, from: &[u8]) -> Moved {
        self.alone(|| {
            let (held, reads, _) = self.pipe_state(pipe);
            if !reads {
                return Moved::Alone;
            }
            let room = PIPE - held;
            if room < from.len().min(WHOLE) {
                return Moved::Later;
            }
            let w = pipe_at(pipe);
            let (start, count) = (self.get(w + START) as usize % PIPE, room.min(from.len()));
            for (n, &byte) in from[..count].iter().enumerate() {
                self.pipe_byte(pipe, start + held + n).store(byte, Relaxed);
            }
            self.set(w + HELD, (held + count) as u32);
            Moved::Bytes(count)
        })
    }

    // Where several processes are in one open file.

    /// A place that this process has.
    pub fn place(&self, at: u64) -> Option<usize> {
        self.alone(|| {
            let n = (0..PLACES).find(|&n| self.get(place_at(n)) == 0)?;
            self.set_wide(place_at(n) + 1, at);
            self.set(place_at(n), 1 << self.me);
            Some(n)
        })
    }
    pub fn lend_place(&self, place: usize, to: usize) {
        self.words[place_at(place)].fetch_or(1 << (to % MEMBERS), Release);
    }
    pub fn leave_place(&self, place: usize) {
        self.words[place_at(place)].fetch_and(!(1 << self.me), Release);
    }
    pub fn at(&self, place: usize) -> u64 {
        self.alone(|| self.wide(place_at(place) + 1))
    }
    pub fn set_at(&self, place: usize, at: u64) {
        self.alone(|| self.set_wide(place_at(place) + 1, at));
    }

    // Whose turn it is to change a file, by a number for its name. What one
    // changed is on the volume before it is another's turn.

    /// Whether this process may read the file now, or change it if it `writes`.
    /// If not, the one that does is told to come to an end.
    pub fn claim(&self, file: u64, writes: bool) -> bool {
        self.alone(|| {
            let own = self.me as u32 + 1;
            for change in (0..CHANGES).map(change_at) {
                let owner = self.get(change + 2);
                if owner != 0 && self.wide(change) == file {
                    if owner != own {
                        self.set(change + 3, self.get(change + 3) | 1 << self.me);
                    }
                    return owner == own;
                }
            }
            if !writes {
                return true;
            }
            let Some(change) = (0..CHANGES).map(change_at).find(|&c| self.get(c + 2) == 0) else { return false };
            self.set_wide(change, file);
            self.set(change + 3, 0);
            self.set(change + 2, own);
            true
        })
    }
    /// This process changes nothing now.
    pub fn release(&self) {
        self.alone(|| {
            for change in (0..CHANGES).map(change_at).filter(|&c| self.get(c + 2) == self.me as u32 + 1) {
                self.set(change + 2, 0);
            }
        });
    }
    /// Whether another one waits for a file this one changes.
    pub fn is_wanted(&self) -> bool {
        (0..CHANGES).map(change_at).any(|c| self.get(c + 2) == self.me as u32 + 1 && self.get(c + 3) != 0)
    }
    /// What this process did to the file is on the volume.
    pub fn saved(&self, file: u64) {
        self.alone(|| {
            let next = self.get(SEQUENCE).wrapping_add(1);
            let log = LOG_AT + next as usize % LOG * 4;
            self.set_wide(log, file);
            self.set(log + 2, self.me as u32 + 1);
            self.set(log + 3, next);
            self.set(SEQUENCE, next);
            let own = |&c: &usize| self.get(c + 2) == self.me as u32 + 1 && self.wide(c) == file;
            if let Some(change) = (0..CHANGES).map(change_at).find(own) {
                self.set(change + 2, 0);
            }
        });
    }
    /// How many files were ever saved.
    pub fn sequence(&self) -> u32 {
        self.get(SEQUENCE)
    }
    /// Whether another one may have saved the file after there were `since`.
    pub fn changed(&self, file: u64, since: u32) -> bool {
        let now = self.sequence();
        if now == since {
            return false;
        }
        self.alone(|| {
            let count = self.get(SEQUENCE).wrapping_sub(since);
            count as usize >= LOG
                || (1..=count).map(|n| LOG_AT + since.wrapping_add(n) as usize % LOG * 4).any(|log| self.wide(log) == file && self.get(log + 2) != self.me as u32 + 1)
        })
    }

    // One way to send much from one to another: a process' memory.

    /// Have the way for this process alone. Whether it is its now.
    pub fn begin(&self) -> bool {
        self.alone(|| {
            if self.get(SENDER) != 0 {
                return false;
            }
            self.set(SENDER, self.me as u32 + 1);
            self.set(SENT, 0);
            self.set(TAKEN, 0);
            true
        })
    }
    pub fn done(&self) {
        let _ = self.words[SENDER].compare_exchange(self.me as u32 + 1, 0, Release, Relaxed);
    }
    fn under_way(&self) -> usize {
        (self.get(SENT).wrapping_sub(self.get(TAKEN)) as usize).min(RING)
    }
    /// Whether all was taken.
    pub fn is_taken(&self) -> bool {
        self.under_way() == 0
    }
    /// All of `from`, while the other one is there.
    pub fn send(&self, mut from: &[u8], mut there: impl FnMut() -> bool) -> bool {
        while !from.is_empty() {
            let count = (RING - self.under_way()).min(from.len());
            if count == 0 {
                if !there() {
                    return false;
                }
                (self.pause)();
                continue;
            }
            let end = self.get(SENT);
            for (n, &byte) in from[..count].iter().enumerate() {
                self.bytes[end.wrapping_add(n as u32) as usize % RING].store(byte, Relaxed);
            }
            self.set(SENT, end.wrapping_add(count as u32));
            from = &from[count..];
        }
        true
    }
    pub fn receive(&self, mut to: &mut [u8], mut there: impl FnMut() -> bool) -> bool {
        while !to.is_empty() {
            let count = self.under_way().min(to.len());
            if count == 0 {
                if !there() {
                    return false;
                }
                (self.pause)();
                continue;
            }
            let start = self.get(TAKEN);
            for (n, byte) in to[..count].iter_mut().enumerate() {
                *byte = self.bytes[start.wrapping_add(n as u32) as usize % RING].load(Relaxed);
            }
            self.set(TAKEN, start.wrapping_add(count as u32));
            to = &mut to[count..];
        }
        true
    }
}

fn pipe_at(n: usize) -> usize {
    PIPE_AT + n % PIPES * 8
}
fn place_at(n: usize) -> usize {
    PLACE + n % PLACES * 4
}
fn change_at(n: usize) -> usize {
    CHANGE + n % CHANGES * 4
}

/// A number for a file's name.
pub fn file(name: &str) -> u64 {
    crate::path::number(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Memory(Vec<AtomicU32>, Vec<AtomicU8>);
    impl Memory {
        fn new() -> Self {
            Self((0..WORDS).map(|_| AtomicU32::new(0)).collect(), (0..BYTES).map(|_| AtomicU8::new(0)).collect())
        }
        fn board(&self, me: usize) -> Board<'_> {
            Board::new(&self.0, &self.1, me, std::thread::yield_now).unwrap()
        }
        /// Processes 100 and up, each the child of the first.
        fn family(&self, count: usize) -> Vec<Board<'_>> {
            (0..count)
                .map(|n| {
                    let board = self.board(n);
                    assert_eq!(board.enter(if n == 0 { NOBODY } else { 100 }, 100, 100), Some(n));
                    board.is(n, 100 + n as u32);
                    board
                })
                .collect()
        }
    }

    #[test]
    fn a_pipe_carries_all_in_order_and_whole_writes_unmixed() {
        let memory = Memory::new();
        let all = memory.family(4);
        let pipe = all[0].pipe(b"", true, true).unwrap();
        (1..4).for_each(|to| all[0].lend_pipe(pipe, to, false, true));
        all[0].leave_pipe(pipe, false, true);
        const ROUNDS: usize = 300;
        std::thread::scope(|scope| {
            for (n, board) in all[1..].iter().enumerate() {
                scope.spawn(move || {
                    for round in 0..ROUNDS {
                        // Its number, then how long, then which round, all in one.
                        let length = 8 + (round * 37 + n) % 4000;
                        let mut part = vec![n as u8; length];
                        part[1..3].copy_from_slice(&(length as u16).to_le_bytes());
                        part[3..5].copy_from_slice(&(round as u16).to_le_bytes());
                        while board.write_pipe(pipe, &part) == Moved::Later {
                            std::thread::yield_now();
                        }
                    }
                    board.ended(board.me(), 0);
                });
            }
            let mut got = Vec::new();
            let mut part = [0; 5000];
            loop {
                match all[0].read_pipe(pipe, &mut part) {
                    Moved::Bytes(count) => got.extend_from_slice(&part[..count]),
                    Moved::Later => std::thread::yield_now(),
                    Moved::Alone => break,
                }
            }
            let (mut rest, mut rounds) = (&got[..], [0; 3]);
            while !rest.is_empty() {
                let (n, length) = (rest[0] as usize, u16::from_le_bytes([rest[1], rest[2]]) as usize);
                assert_eq!(u16::from_le_bytes([rest[3], rest[4]]), rounds[n]);
                assert!(rest[5..length].iter().all(|&b| b == n as u8));
                rounds[n] += 1;
                rest = &rest[length..];
            }
            assert_eq!(rounds, [ROUNDS as u16; 3]);
        });
    }

    #[test]
    fn a_pipe_is_full_and_over_and_free_again() {
        let memory = Memory::new();
        let all = memory.family(2);
        assert_eq!(all[0].pipe(&[0; PIPE + 1], true, true), None);
        let pipe = all[0].pipe(b"before", true, true).unwrap();
        assert_eq!(all[0].write_pipe(pipe, &[7; PIPE]), Moved::Bytes(PIPE - 6));
        assert_eq!(all[0].write_pipe(pipe, &[7]), Moved::Later);
        let mut part = [0; 6];
        assert_eq!(all[0].peek_pipe(pipe, &mut part), Moved::Bytes(6));
        assert_eq!(all[0].read_pipe(pipe, &mut part), Moved::Bytes(6));
        assert_eq!(&part, b"before");
        // A small write waits for room for all of it.
        assert_eq!(all[0].write_pipe(pipe, &[7; 7]), Moved::Later);
        assert_eq!(all[0].write_pipe(pipe, &[7; 6]), Moved::Bytes(6));
        // The other process is the only one to read; without it nobody does.
        all[0].lend_pipe(pipe, 1, true, false);
        all[0].leave_pipe(pipe, true, false);
        assert_eq!(all[0].pipe_state(pipe), (PIPE, true, true));
        all[0].ended(1, 9);
        assert_eq!(all[0].write_pipe(pipe, &[7]), Moved::Alone);
        all[0].leave_pipe(pipe, false, true);
        // All of them can be had, each once.
        let mut had: Vec<usize> = std::iter::from_fn(|| all[0].pipe(b"", true, true)).collect();
        had.sort();
        assert_eq!(had, (0..PIPES).collect::<Vec<_>>());
    }

    #[test]
    fn members_come_and_end() {
        let memory = Memory::new();
        let first = memory.board(0);
        assert_eq!(first.enter(NOBODY, 0, 0), Some(0));
        first.is(0, 100);
        assert_eq!((first.member(0).group, first.member(0).session), (100, 100));
        assert!(first.is_alone());
        let at = first.enter(100, 100, 100).unwrap();
        first.is(at, 101);
        let second = memory.board(at);
        let under = second.enter(101, 100, 100).unwrap();
        second.is(under, 102);
        second.set_stage(Stage::Own);
        assert_eq!(first.members().map(|m| (m.pid, m.parent, m.stage)).collect::<Vec<_>>(), [(100, NOBODY, Stage::Copy), (101, 100, Stage::Own), (102, 101, Stage::Copy)]);
        first.signal(at, 1 << 14 | 1 << 40, 100);
        first.signal(at, 1 << 1, 100);
        assert_eq!(second.signals(), (1 << 14 | 1 << 40 | 1 << 1, 100));
        assert_eq!(second.signals().0, 0);
        // The first to say how it ended is right, and its child is nobody's.
        second.ended(at, 0x300);
        first.ended(at, 9);
        assert_eq!((first.member(at).stage, first.member(at).status), (Stage::Ended, 0x300));
        assert_eq!(first.member(under).parent, NOBODY);
        // Nobody asks for that one, so its place is free at once.
        first.ended(under, 0);
        assert_eq!(first.member(under).stage, Stage::Free);
        first.forget(at);
        assert!(first.is_alone());
        // The first process there is is no child of its own.
        let memory = Memory::new();
        let one = memory.board(0);
        one.enter(NOBODY, 0, 0);
        one.is(0, 1);
        assert!(one.members().all(|m| m.parent != m.pid));
        let first = memory.board(0);
        let full: Vec<usize> = std::iter::from_fn(|| first.enter(100, 100, 100)).collect();
        assert_eq!(full, (1..MEMBERS).collect::<Vec<_>>());
    }

    #[test]
    fn one_that_ends_in_the_middle_lets_go() {
        let memory = Memory::new();
        let all = memory.family(2);
        // It had the lock, a place, a file and the way.
        assert!(all[1].begin() && !all[0].begin());
        let place = all[0].place(5).unwrap();
        all[0].lend_place(place, 1);
        all[0].leave_place(place);
        assert!(all[1].claim(77, true));
        memory.0[LOCK].store(2, Relaxed);
        all[0].ended(1, 9);
        assert!(all[0].begin() && all[0].claim(77, true));
        assert_eq!(all[0].place(6), Some(place));
        assert_eq!(all[0].at(place), 6);
    }

    #[test]
    fn a_file_is_changed_by_one_at_a_time() {
        let memory = Memory::new();
        let all = memory.family(2);
        let seen = all[1].sequence();
        assert!(all[0].claim(5, true) && all[0].claim(5, false) && !all[0].is_wanted());
        assert!(all[1].claim(6, false) && !all[1].claim(5, false));
        assert!(all[0].is_wanted());
        assert!(!all[1].changed(5, seen));
        all[0].saved(5);
        assert!(!all[0].is_wanted() && all[1].claim(5, true));
        assert!(all[1].changed(5, seen) && !all[1].changed(6, seen) && !all[0].changed(5, seen));
        all[1].release();
        assert!(all[0].claim(5, true));
        all[0].release();
        // Too long ago to be sure.
        (0..LOG).for_each(|_| all[0].saved(9));
        assert!(all[1].changed(6, seen));
        assert!(!all[1].changed(6, all[1].sequence()));
        // Everybody counts up safely, whatever order they come in.
        std::thread::scope(|scope| {
            for board in &all {
                scope.spawn(move || {
                    for _ in 0..500 {
                        while !board.claim(1000, true) {
                            std::thread::yield_now();
                        }
                        let at = PLACES - 1;
                        board.set_at(at, board.at(at) + 1);
                        board.saved(1000);
                    }
                });
            }
        });
        assert_eq!(all[0].at(PLACES - 1), 1000);
    }

    #[test]
    fn much_goes_from_one_to_another() {
        let memory = Memory::new();
        let all = memory.family(2);
        let much: Vec<u8> = (0..RING * 3 + 5).map(|n| (n * 7 / 3) as u8).collect();
        assert!(all[0].begin());
        std::thread::scope(|scope| {
            scope.spawn(|| much.chunks(5000).for_each(|part| assert!(all[0].send(part, || true))));
            let mut got = vec![0; much.len()];
            got.chunks_mut(777).for_each(|part| assert!(all[1].receive(part, || true)));
            assert!(got == much);
        });
        assert!(all[0].is_taken());
        // The other one is gone.
        assert!(!all[0].send(&vec![0; RING + 1], || false));
        all[0].done();
        assert!(all[1].begin());
        assert!(!all[1].receive(&mut [0], || false));
    }

    #[test]
    fn who_sleeps_is_woken_once() {
        let memory = Memory::new();
        let all = memory.family(3);
        all[1].set_port(0x1234_5678_9abc);
        all[1].sleeps(true);
        // This one has no port.
        all[2].sleeps(true);
        assert_eq!(all[0].sleepers().collect::<Vec<_>>(), [0x1234_5678_9abc]);
        assert_eq!(all[0].sleepers().count(), 0);
        all[1].sleeps(true);
        assert_eq!(all[1].sleepers().count(), 0, "not itself");
    }

    #[test]
    fn no_change_is_lost_between_the_look_and_the_sleep() {
        let memory = Memory::new();
        let all = memory.family(2);
        all[1].set_port(9);
        let known = all[1].news();
        // Before it says that it sleeps: nobody wakes it, but it sees the number.
        all[0].tells();
        assert_eq!(all[0].sleepers().count(), 0);
        all[1].sleeps(true);
        assert_ne!(all[1].news(), known);
        assert!(!all[1].sleeps(false), "nobody sent it a word");
        // After: the word comes, once.
        all[1].sleeps(true);
        all[0].tells();
        assert_eq!((all[0].sleepers().count(), all[0].sleepers().count()), (1, 0));
        assert!(all[1].sleeps(false));
    }

    #[test]
    fn nonsense_in_the_memory_stays_inside_it() {
        let memory = Memory::new();
        memory.0.iter().skip(1).for_each(|w| w.store(0xffff_fff1, Relaxed));
        let board = memory.board(3);
        let mut part = [0; 100];
        for n in [0, PIPES - 1, 1 << 40] {
            let _ = (board.read_pipe(n, &mut part), board.write_pipe(n, &part), board.pipe_state(n), board.at(n), board.member(n));
            board.lend_pipe(n, n, true, true);
            board.lend_place(n, n);
        }
        assert!(board.claim(3, false) && !board.claim(3, true));
        let _ = (board.changed(3, 7), board.signals(), board.members().count(), board.sleepers().count());
        board.saved(3);
        board.ended(5, 0);
        board.send(&part, || false);
        board.receive(&mut part, || false);
    }
}
