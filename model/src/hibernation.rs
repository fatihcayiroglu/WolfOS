//! What hibernation keeps on the disk (ADR-0509): the memory of a stopped
//! machine in the blocks of its WolfFS volume that no file uses.
//!
//! The volume does not know of it and is not changed. Its last free block is
//! the header; the pages follow each other in the free blocks from the first
//! on. Whoever reads the same volume finds the same blocks, and a header names
//! the volume's state it belongs to: after any change to the volume it is void,
//! before anything could read what is no longer there.
//!
//! The pages are the index, then what it says is stored. They are encrypted,
//! and once the header is erased nobody can read what the memory held. Where
//! there is a passphrase (ADR-0524) only who knows it can before that either:
//! the header holds what is needed besides it, and the pages' digest hidden by
//! the same secret. Without one their digest is the key, which stands there.
//!
//! No allocation.

use crate::blake2b::{Blake2b, DIGEST};
use crate::vault::{self, KEY, Record};

pub const PAGE: usize = 4096;
pub const BLOCK: usize = 512;
const BLOCKS: usize = PAGE / BLOCK;
pub const ID: usize = 32;
const MAGIC: [u8; 16] = *b"WolfOS sleeps 1\0";
const SUM: usize = BLOCK - DIGEST;

/// Words of an index page: a frame each.
pub const PER_PAGE: usize = PAGE / 8;
/// In an index word: the frame holds zeros and is not stored.
pub const ZERO: u64 = 1;
/// The frame an index word names.
pub const fn frame(word: u64) -> u64 {
    word & !(PAGE as u64 - 1)
}
/// Index pages for `frames` frames.
pub const fn index_pages(frames: u32) -> u32 {
    frames.div_ceil(PER_PAGE as u32)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// The volume's state, and the machine and kernel this belongs to.
    pub volume: [u8; ID],
    pub machine: [u8; ID],
    /// Frames in the index, and how many of them are stored.
    pub frames: u32,
    pub stored: u32,
    /// The frame a processor is brought back from.
    pub stage: u64,
    /// Of every page as it was in memory. In a locked header it is hidden.
    pub digest: [u8; DIGEST],
    pub lock: Option<Lock>,
}

/// Whose passphrase opens it, and the public half of a key made for this one
/// time, whose other half nobody has any more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lock {
    pub record: Record,
    pub once: [u8; KEY],
}
/// Where the lock is, if the byte says so.
const LOCK: usize = 96 + DIGEST;
const ONCE: usize = LOCK + 1 + Record::BYTES;
const END: usize = ONCE + KEY;

impl Header {
    pub fn encode(&self) -> [u8; BLOCK] {
        let mut out = [0; BLOCK];
        out[..16].copy_from_slice(&MAGIC);
        out[16..48].copy_from_slice(&self.volume);
        out[48..80].copy_from_slice(&self.machine);
        out[80..84].copy_from_slice(&self.frames.to_le_bytes());
        out[84..88].copy_from_slice(&self.stored.to_le_bytes());
        out[88..96].copy_from_slice(&self.stage.to_le_bytes());
        out[96..LOCK].copy_from_slice(&self.digest);
        if let Some(lock) = &self.lock {
            out[LOCK] = 1;
            out[LOCK + 1..ONCE].copy_from_slice(&lock.record.encode());
            out[ONCE..END].copy_from_slice(&lock.once);
        }
        let sum = digest(&[&out[..SUM]]);
        out[SUM..].copy_from_slice(&sum);
        out
    }

    pub fn decode(block: &[u8; BLOCK]) -> Option<Self> {
        if block[..16] != MAGIC || block[SUM..] != digest(&[&block[..SUM]]) || block[END..SUM].iter().any(|&byte| byte != 0) {
            return None;
        }
        let four = |at: usize| u32::from_le_bytes([block[at], block[at + 1], block[at + 2], block[at + 3]]);
        let lock = match block[LOCK] {
            0 if block[LOCK..END].iter().all(|&byte| byte == 0) => None,
            1 => Some(Lock { record: Record::decode(&block[LOCK + 1..ONCE])?, once: block[ONCE..END].try_into().ok()? }),
            _ => return None,
        };
        let header = Self {
            volume: block[16..48].try_into().ok()?,
            machine: block[48..80].try_into().ok()?,
            frames: four(80),
            stored: four(84),
            stage: u64::from(four(92)) << 32 | u64::from(four(88)),
            digest: block[96..LOCK].try_into().ok()?,
            lock,
        };
        (header.stored <= header.frames && header.frames != 0 && header.stage.is_multiple_of(PAGE as u64)).then_some(header)
    }

    /// The key for the pages, given the secret `lock` is about. A digest that
    /// is hidden is shown by this, and one that is not is hidden: what comes
    /// of it depends on all the header says. None if there has to be a secret
    /// and is none, or the other way round.
    pub fn turn(&mut self, shared: Option<&[u8; KEY]>) -> Option<[u8; 32]> {
        match (self.lock, shared) {
            (None, None) => Some(name(self.digest)),
            (Some(_), Some(shared)) => {
                let open = Self { digest: [0; DIGEST], ..*self }.encode();
                let mut hide = vault::keys(b"hibernation digest", shared, &[&open])?;
                self.digest.iter_mut().zip(hide).for_each(|(byte, hide)| *byte ^= hide);
                vault::wipe(&mut hide);
                vault::keys(b"hibernation pages", shared, &[&open]).map(name)
            }
            _ => None,
        }
    }

    /// The pages behind it.
    pub const fn pages(&self) -> u32 {
        index_pages(self.frames) + self.stored
    }
}

/// One digest over `parts`, one after the other.
pub fn digest(parts: &[&[u8]]) -> [u8; DIGEST] {
    let mut sum = Blake2b::new();
    parts.iter().for_each(|part| sum.update(part));
    sum.finish()
}

/// The first half of a digest: a name for what it is of.
pub fn name(digest: [u8; DIGEST]) -> [u8; ID] {
    let mut id = [0; ID];
    id.copy_from_slice(&digest[..ID]);
    id
}

/// A piece of the machine's memory: where, how long, and what for if it is no
/// memory a kernel may use.
pub type Piece = (u64, u64, Option<u64>);

/// `pieces`, in order, with those a kernel may use put together where they
/// touch: what the machine has, however its bootloader has divided its part
/// this time.
pub fn layout(pieces: impl Iterator<Item = Piece>, mut each: impl FnMut(Piece)) {
    let mut open: Option<Piece> = None;
    for piece in pieces.filter(|piece| piece.1 != 0) {
        match &mut open {
            Some((base, length, None)) if piece.2.is_none() && *base + *length == piece.0 => *length += piece.1,
            _ => if let Some(done) = open.replace(piece) { each(done) },
        }
    }
    if let Some(done) = open { each(done) }
}

/// The volume's free blocks: the first run of them at or after a block.
pub trait Free {
    fn next(&mut self, from: u64) -> Option<(u64, u64)>;
}
impl<F: FnMut(u64) -> Option<(u64, u64)>> Free for F {
    fn next(&mut self, from: u64) -> Option<(u64, u64)> {
        self(from)
    }
}

/// Where everything goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Room {
    /// The header's block.
    pub header: u64,
    /// Whole pages that fit before it.
    pub pages: u64,
}

impl Room {
    /// None if no block is free.
    pub fn of(free: &mut impl Free) -> Option<Self> {
        let (mut from, mut blocks, mut header) = (0, 0u64, None);
        while let Some((first, count)) = free.next(from).filter(|run| run.1 != 0) {
            (from, blocks, header) = (first.checked_add(count)?, blocks + count, Some(first + count - 1));
        }
        Some(Self { header: header?, pages: (blocks - 1) / BLOCKS as u64 })
    }
}

/// A block cipher in counter mode: 64 bytes for a key, a counter and a nonce.
pub type KeyStream = fn(&[u8; 32], u32, &[u8; 12]) -> [u8; 64];
const NONCE: [u8; 12] = *b"WolfOS-sleep";
const _: () = assert!(NONCE.len() == 12);

/// The pages in turn, each with the blocks it goes to.
pub struct Pages<F> {
    free: F,
    room: Room,
    run: (u64, u64),
    key: [u8; 32],
    stream: KeyStream,
    at: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// More pages than blocks for them, or than one key is good for.
    Full,
    Medium,
}

impl<F> Drop for Pages<F> {
    fn drop(&mut self) {
        vault::wipe(&mut self.key);
    }
}

impl<F: Free> Pages<F> {
    pub fn new(free: F, room: Room, key: [u8; 32], stream: KeyStream) -> Self {
        Self { free, room, run: (0, 0), key, stream, at: 0 }
    }

    fn block(&mut self) -> Option<u64> {
        if self.run.1 == 0 {
            self.run = self.free.next(self.run.0).filter(|run| run.1 != 0)?;
        }
        let block = self.run.0;
        self.run = (block + 1, self.run.1 - 1);
        (block < self.room.header).then_some(block)
    }

    fn turn(&mut self, page: &mut [u8; PAGE]) -> Result<(), Failure> {
        const EACH: u32 = PAGE as u32 / 64;
        let first = self.at.checked_mul(EACH).filter(|first| first.checked_add(EACH).is_some()).ok_or(Failure::Full)?;
        for (counter, bytes) in (first..).zip(page.chunks_exact_mut(64)) {
            bytes.iter_mut().zip((self.stream)(&self.key, counter, &NONCE)).for_each(|(byte, key)| *byte ^= key);
        }
        self.at += 1;
        Ok(())
    }

    /// Store the next page. `page` holds what was written afterwards.
    pub fn write(&mut self, page: &mut [u8; PAGE], mut write: impl FnMut(u64, &[u8]) -> bool) -> Result<(), Failure> {
        self.turn(page)?;
        for bytes in page.chunks_exact(BLOCK) {
            let block = self.block().ok_or(Failure::Full)?;
            if !write(block, bytes) {
                return Err(Failure::Medium);
            }
        }
        Ok(())
    }

    /// Read the next page back.
    pub fn read(&mut self, page: &mut [u8; PAGE], mut read: impl FnMut(u64, &mut [u8]) -> bool) -> Result<(), Failure> {
        for bytes in page.chunks_exact_mut(BLOCK) {
            let block = self.block().ok_or(Failure::Full)?;
            if !read(block, bytes) {
                return Err(Failure::Medium);
            }
        }
        self.turn(page)
    }
}

/// The place of `frame` among `count` index words in ascending order, which
/// `word` reads.
pub fn find(count: u32, frame: u64, word: impl Fn(u32) -> u64) -> Option<u32> {
    let (mut low, mut high) = (0, count);
    while low < high {
        let middle = low + (high - low) / 2;
        match self::frame(word(middle)).cmp(&frame) {
            core::cmp::Ordering::Equal => return Some(middle),
            core::cmp::Ordering::Less => low = middle + 1,
            core::cmp::Ordering::Greater => high = middle,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not a cipher: tells every key, counter and nonce apart.
    fn stream(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
        digest(&[key, &counter.to_le_bytes(), nonce])
    }

    /// Free: 10..13, 20..21 and 30..60.
    const RUNS: [(u64, u64); 3] = [(10, 3), (20, 1), (30, 30)];
    fn free(from: u64) -> Option<(u64, u64)> {
        RUNS.into_iter().find(|&(first, count)| first + count > from).map(|(first, count)| {
            let at = first.max(from);
            (at, first + count - at)
        })
    }

    fn header() -> Header {
        Header { volume: [1; ID], machine: [2; ID], frames: 513, stored: 3, stage: 0x9_f000, digest: [7; DIGEST], lock: None }
    }

    fn locked() -> Header {
        let record = Record { cost: crate::argon2id::Cost { blocks: 64, passes: 3 }, salt: [3; vault::SALT], public: [4; KEY], chip: true, spare: false };
        Header { lock: Some(Lock { record, once: [5; KEY] }), ..header() }
    }

    #[test]
    fn a_locked_one_needs_its_secret_and_all_it_says() {
        assert_eq!(header().turn(None), Some([7; 32]));
        assert!(header().turn(Some(&[11; KEY])).is_none() && locked().turn(None).is_none() && locked().turn(Some(&[0; KEY])).is_none());
        let mut there = locked();
        let key = there.turn(Some(&[11; KEY])).unwrap();
        assert!(there.digest != locked().digest && key != [7; 32]);
        let block = there.encode();
        assert!(!block.windows(32).any(|part| part == key || part == [7; 32] || part == [11; 32]));
        let found = Header::decode(&block).unwrap();
        assert_eq!(found, there);
        let mut back = found;
        assert_eq!(back.turn(Some(&[11; KEY])), Some(key));
        assert_eq!(back, locked());
        let lock = found.lock.unwrap();
        for (other, secret) in [
            (found, 2), (Header { stage: 0x8_f000, ..found }, 11), (Header { stored: 4, ..found }, 11),
            (Header { lock: Some(Lock { once: [6; KEY], ..lock }), ..found }, 11),
            (Header { lock: Some(Lock { record: Record { public: [6; KEY], ..lock.record }, ..lock }), ..found }, 11),
        ] {
            let mut other = other;
            assert_ne!(other.turn(Some(&[secret; KEY])), Some(key));
            assert_ne!(other.digest, locked().digest);
        }
    }

    #[test]
    fn how_the_bootloader_divides_its_memory_is_no_other_machine() {
        let of = |pieces: &[Piece]| {
            let mut out = Vec::new();
            layout(pieces.iter().copied(), |piece| out.push(piece));
            out
        };
        let one = [(0x1000, 0x5000, None), (0x6000, 0x1000, None), (0x9000, 0x1000, Some(1)), (0xa000, 0x1000, Some(1)), (0xb000, 0x2000, None)];
        let other = [(0x1000, 0x2000, None), (0x3000, 0, Some(1)), (0x3000, 0x4000, None), (0x9000, 0x1000, Some(1)), (0xa000, 0x1000, Some(1)), (0xb000, 0x1000, None), (0xc000, 0x1000, None)];
        assert_eq!(of(&one), [(0x1000, 0x6000, None), (0x9000, 0x1000, Some(1)), (0xa000, 0x1000, Some(1)), (0xb000, 0x2000, None)]);
        assert_eq!(of(&one), of(&other));
        // A hole, or something else's memory, is another machine.
        assert_ne!(of(&one), of(&[(0x1000, 0x6000, None), (0x9000, 0x1000, Some(2)), (0xa000, 0x1000, Some(1)), (0xb000, 0x2000, None)]));
        assert_ne!(of(&one), of(&[(0x1000, 0x5000, None), (0x9000, 0x1000, Some(1)), (0xa000, 0x1000, Some(1)), (0xb000, 0x2000, None)]));
        assert_eq!(of(&[]), []);
    }

    #[test]
    fn a_header_is_whole_or_none() {
        for header in [header(), locked()] {
            let block = header.encode();
            assert_eq!(Header::decode(&block), Some(header));
            assert_eq!(header.pages(), 2 + 3);
            for at in 0..BLOCK {
                let mut other = block;
                other[at] ^= 4;
                assert_eq!(Header::decode(&other), None, "{at}");
            }
        }
        assert_eq!(Header::decode(&[0; BLOCK]), None);
        for wrong in [Header { stored: 514, ..header() }, Header { frames: 0, stored: 0, ..header() }, Header { stage: 0x9_f008, ..header() }] {
            assert_eq!(Header::decode(&wrong.encode()), None);
        }
    }

    #[test]
    fn the_last_free_block_is_the_headers() {
        assert_eq!(Room::of(&mut free), Some(Room { header: 59, pages: 33 / 8 }));
        assert_eq!(Room::of(&mut |_| None), None);
        let one = |from: u64| (from <= 5).then_some((5, 1));
        assert_eq!(Room::of(&mut { one }), Some(Room { header: 5, pages: 0 }));
    }

    #[test]
    fn pages_come_back_and_touch_only_free_blocks() {
        let mut disk = [[0xee_u8; BLOCK]; 64];
        let room = Room::of(&mut free).unwrap();
        let page = |n: u8| core::array::from_fn::<u8, PAGE, _>(|i| n ^ i as u8);
        let mut out = Pages::new(free, room, [7; 32], stream);
        for n in 0..4 {
            assert_eq!(out.write(&mut page(n), |block, bytes| { disk[block as usize].copy_from_slice(bytes); true }), Ok(()));
        }
        // The fifth would need the header's block.
        assert_eq!(out.write(&mut page(4), |_, _| true), Err(Failure::Full));
        for (block, bytes) in disk.iter().enumerate() {
            let used = (10..13).contains(&block) || block == 20 || (30..58).contains(&block);
            assert_eq!(bytes != &[0xee; BLOCK], used, "{block}");
            assert!(!(0..4).any(|n| page(n).chunks_exact(BLOCK).any(|plain| plain == bytes)));
        }
        let mut back = Pages::new(free, room, [7; 32], stream);
        let mut other = Pages::new(free, room, [8; 32], stream);
        for n in 0..4 {
            let mut got = [0; PAGE];
            assert_eq!(back.read(&mut got, |block, bytes| { bytes.copy_from_slice(&disk[block as usize]); true }), Ok(()));
            assert_eq!(got, page(n));
            assert_eq!(other.read(&mut got, |block, bytes| { bytes.copy_from_slice(&disk[block as usize]); true }), Ok(()));
            assert_ne!(got, page(n));
        }
        assert_eq!(Pages::new(free, room, [7; 32], stream).read(&mut [0; PAGE], |block, _| block != 20), Err(Failure::Medium));
        assert_eq!(Pages::new(free, room, [7; 32], stream).write(&mut [0; PAGE], |block, _| block != 20), Err(Failure::Medium));
    }

    #[test]
    fn a_frame_is_found_in_the_index() {
        let words = [0x1000 | ZERO, 0x3000, 0x4000 | ZERO, 0x9000];
        for (at, word) in words.into_iter().enumerate() {
            assert_eq!(find(4, frame(word), |n| words[n as usize]), Some(at as u32));
        }
        for missing in [0, 0x2000, 0x5000, 0xa000] {
            assert_eq!(find(4, missing, |n| words[n as usize]), None);
        }
        assert_eq!(find(0, 0x1000, |_| panic!()), None);
        assert_eq!((index_pages(1), index_pages(512), index_pages(513)), (1, 1, 2));
    }
}
