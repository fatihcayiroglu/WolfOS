//! What the kernel said last, kept where a restart does not reach it
//! (ADR-0526): a header and a ring of text in a piece of memory that lies at
//! the same place at every start.
//!
//! Memory that was without power holds anything at all. So a header counts
//! only with its digest, and the text is taken for letters and nothing else.
//! No allocation.

use crate::blake2b::Blake2b;

pub const HEADER: usize = 64;
const MAGIC: [u8; 8] = *b"WolfLog1";
/// The header's bytes the digest is of, and the digest's.
const TOLD: usize = 40;

/// How a start ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// It did not: the machine was reset while it ran, or it hung.
    Cut,
    /// The kernel stopped itself: a panic or a fault.
    Stopped,
    /// As the person wanted.
    Ordered,
}

/// What a start left behind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Last {
    pub end: End,
    /// Starts one after the other that the kernel stopped itself, this one
    /// too.
    pub stops: u32,
    /// When it began, in seconds since 1970, or 0.
    pub began: u64,
    /// All it said, in bytes; the memory holds the last of them.
    said: u64,
}

impl Last {
    /// Read what is in `memory`, if a start left it there.
    pub fn read(memory: &[u8]) -> Option<Self> {
        let head: &[u8; HEADER] = memory.first_chunk()?;
        let four = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
        let eight = |at: usize| u64::from(four(at)) | u64::from(four(at + 4)) << 32;
        if head[..8] != MAGIC || head[TOLD..] != digest(&head[..TOLD]) || four(8) as usize != memory.len() {
            return None;
        }
        let end = match four(12) {
            1 => End::Cut,
            2 => End::Stopped,
            3 => End::Ordered,
            _ => return None,
        };
        // Its text goes on after the header was last written.
        Some(Self { end, stops: four(16), began: eight(24), said: eight(32) })
    }

    /// Copy the text to `out`, oldest first, as letters and new lines only,
    /// and say how long it is. What does not fit is left out at its beginning.
    pub fn text(&self, memory: &[u8], out: &mut [u8]) -> usize {
        let ring = &memory[HEADER..];
        let there = self.said.min(ring.len() as u64).min(out.len() as u64);
        let mut len = 0;
        for at in self.said - there..self.said {
            let byte = ring[(at % ring.len() as u64) as usize];
            if matches!(byte, b'\n' | b' '..=b'~') {
                out[len] = byte;
                len += 1;
            }
        }
        len
    }
}

fn digest(head: &[u8]) -> [u8; HEADER - TOLD] {
    let mut hash = Blake2b::sized(HEADER - TOLD);
    hash.update(head);
    let whole = hash.finish();
    core::array::from_fn(|n| whole[n])
}

/// This start's log.
pub struct Log<'a> {
    memory: &'a mut [u8],
    now: Last,
}

impl<'a> Log<'a> {
    /// Begin anew in `memory`, after `before`. None if it is too small.
    pub fn begin(memory: &'a mut [u8], before: Option<Last>, began: u64) -> Option<Self> {
        if memory.len() < 2 * HEADER || u32::try_from(memory.len()).is_err() {
            return None;
        }
        let stops = before.filter(|last| last.end == End::Stopped).map_or(0, |last| last.stops);
        let mut log = Self { memory, now: Last { end: End::Cut, stops, began, said: 0 } };
        log.tell();
        Some(log)
    }

    pub fn write(&mut self, bytes: &[u8]) {
        let room = self.memory.len() - HEADER;
        for &byte in bytes {
            self.memory[HEADER + (self.now.said % room as u64) as usize] = byte;
            self.now.said += 1;
        }
        self.tell_end(bytes);
    }

    /// The header follows with each line: a digest for each byte is too much.
    fn tell_end(&mut self, bytes: &[u8]) {
        if bytes.contains(&b'\n') {
            self.tell();
        }
    }

    /// It has gone on for so long that what stopped it has nothing to do with
    /// how it starts.
    pub fn settled(&mut self) {
        self.now.stops = 0;
        self.tell();
    }

    /// It ends. How often one after the other the kernel stopped itself.
    pub fn end(&mut self, end: End) -> u32 {
        match end {
            End::Stopped if self.now.end != End::Stopped => self.now.stops += 1,
            End::Ordered => self.now.stops = 0,
            _ => {}
        }
        self.now.end = end;
        self.tell();
        self.now.stops
    }

    pub fn is_ordered(&self) -> bool {
        self.now.end == End::Ordered
    }

    /// The memory it is in, for [`Last::read`].
    pub fn memory(&self) -> &[u8] {
        self.memory
    }

    fn tell(&mut self) {
        let mut head = [0; HEADER];
        head[..8].copy_from_slice(&MAGIC);
        head[8..12].copy_from_slice(&(self.memory.len() as u32).to_le_bytes());
        let end = match self.now.end {
            End::Cut => 1u32,
            End::Stopped => 2,
            End::Ordered => 3,
        };
        head[12..16].copy_from_slice(&end.to_le_bytes());
        head[16..20].copy_from_slice(&self.now.stops.to_le_bytes());
        head[24..32].copy_from_slice(&self.now.began.to_le_bytes());
        head[32..40].copy_from_slice(&self.now.said.to_le_bytes());
        let digest = digest(&head[..TOLD]);
        head[TOLD..].copy_from_slice(&digest);
        self.memory[..HEADER].copy_from_slice(&head);
        core::hint::black_box(&mut *self.memory);
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::{format, string::String, vec, vec::Vec};

    fn text(last: Last, memory: &[u8], room: usize) -> String {
        let mut out = vec![0; room];
        let len = last.text(memory, &mut out);
        String::from_utf8(out[..len].to_vec()).unwrap()
    }

    #[test]
    fn the_next_start_reads_how_the_last_one_ended_and_what_it_said() {
        let mut memory = vec![0xa5; 1024];
        assert_eq!(Last::read(&memory), None);
        let mut log = Log::begin(&mut memory, None, 77).unwrap();
        log.write(b"first\n");
        let last = Last::read(&memory).unwrap();
        assert_eq!((last.end, last.stops, last.began), (End::Cut, 0, 77));
        assert_eq!(text(last, &memory, 2000), "first\n");
        // More than there is room for: the end of it stays.
        let mut log = Log::begin(&mut memory, Some(last), 78).unwrap();
        let all: Vec<String> = (0..300).map(|n| format!("line {n}\n")).collect();
        all.iter().for_each(|line| log.write(line.as_bytes()));
        assert_eq!(log.end(End::Stopped), 1);
        let last = Last::read(&memory).unwrap();
        assert_eq!((last.end, last.stops), (End::Stopped, 1));
        let (whole, tail) = (text(last, &memory, 5000), text(last, &memory, 100));
        assert!(whole.len() == 1024 - HEADER && all.concat().ends_with(&whole) && tail.len() == 100 && whole.ends_with(&tail));
    }

    #[test]
    fn stops_in_a_row_are_counted_until_a_start_goes_well() {
        let mut memory = vec![0; 256];
        let mut start = |settles: bool, end: End| {
            let before = Last::read(&memory);
            let mut log = Log::begin(&mut memory, before, 0).unwrap();
            if settles {
                log.settled();
            }
            log.end(end)
        };
        assert_eq!([start(false, End::Stopped), start(false, End::Stopped), start(false, End::Stopped)], [1, 2, 3]);
        assert_eq!([start(true, End::Stopped), start(false, End::Stopped)], [1, 2]);
        assert_eq!([start(false, End::Ordered), start(false, End::Stopped)], [0, 1]);
        // Stopping while it stops is one stop.
        let mut log = Log::begin(&mut memory, None, 0).unwrap();
        assert_eq!([log.end(End::Stopped), log.end(End::Stopped)], [1, 1]);
        assert!(!log.is_ordered() && Last::read(log.memory()).is_some_and(|last| last.end == End::Stopped));
        log.end(End::Ordered);
        assert!(log.is_ordered());
    }

    #[test]
    fn memory_that_lost_its_contents_says_nothing() {
        let mut memory = vec![0; 256];
        let mut log = Log::begin(&mut memory, None, 5).unwrap();
        log.write(b"\x1b[31mred\x00\xff\n");
        let last = Last::read(&memory).unwrap();
        assert_eq!(text(last, &memory, 100), "[31mred\n");
        for at in 0..HEADER {
            for bit in 0..8 {
                memory[at] ^= 1 << bit;
                assert_eq!(Last::read(&memory), None, "{at}");
                memory[at] ^= 1 << bit;
            }
        }
        assert_eq!(Last::read(&memory[..255]), None);
        assert_eq!(Last::read(&[]), None);
        assert!(Log::begin(&mut [0; 100], None, 0).is_none());
    }
}
