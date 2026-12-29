//! Argon2id with one lane (RFC 9106, version 1.3): a key from what a person
//! typed, made so that trying many costs memory as well as time.
//!
//! The memory is the caller's, block by block, and so is the time: `step`
//! fills a few blocks and comes back, so that a desktop goes on meanwhile.
//!
//! No allocation.

use crate::blake2b::{Blake2b, DIGEST};

/// Words of a block of 1 KiB.
pub const WORDS: usize = 128;
pub type Block = [u64; WORDS];
const SLICES: u32 = 4;
const VERSION: u32 = 0x13;
/// Argon2id's number among its kin.
const KIND: u32 = 2;

/// What it costs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cost {
    /// KiB of memory: a block each.
    pub blocks: u32,
    pub passes: u32,
}

/// The memory it works in.
pub trait Memory {
    fn read(&self, at: u32, out: &mut Block);
    fn write(&mut self, at: u32, block: &Block);
}

/// A key on its way.
pub struct Argon2id {
    cost: Cost,
    segment: u32,
    /// The next block to fill.
    pass: u32,
    at: u32,
    /// The block before it, and the addresses of the segment's first half.
    before: Block,
    input: Block,
    addresses: Block,
    /// Two blocks at work, here for the caller's stack's sake.
    other: Block,
    mixed: Block,
}

impl Argon2id {
    /// Whether these costs are ones this takes: from 8 KiB, whole quarters.
    pub const fn takes(cost: Cost) -> bool {
        cost.blocks >= 8 && cost.blocks.is_multiple_of(SLICES) && cost.passes != 0
    }

    /// One that has nothing to do yet.
    pub const fn idle() -> Self {
        const NONE: Block = [0; WORDS];
        Self {
            cost: Cost { blocks: 0, passes: 0 }, segment: 0, pass: 0, at: 0,
            before: NONE, input: NONE, addresses: NONE, other: NONE, mixed: NONE,
        }
    }

    /// Begin with `password` and `salt`. False if it does not take the cost.
    pub fn begin(&mut self, password: &[u8], salt: &[u8], length: u32, cost: Cost, memory: &mut dyn Memory) -> bool {
        self.forget();
        if !Self::takes(cost) {
            return false;
        }
        (self.cost, self.segment) = (cost, cost.blocks / SLICES);
        let mut hash = Blake2b::new();
        for word in [1, length, cost.blocks, cost.passes, VERSION, KIND] {
            hash.update(&word.to_le_bytes());
        }
        for part in [password, salt, &[], &[]] {
            hash.update(&(part.len() as u32).to_le_bytes());
            hash.update(part);
        }
        let first = hash.finish();
        for n in 0..2u32 {
            let words = &mut self.before;
            stretch(&[&first, &n.to_le_bytes(), &0u32.to_le_bytes()], 8 * WORDS, &mut |at, bytes| {
                for (n, bytes) in bytes.as_chunks::<8>().0.iter().enumerate() {
                    words[at / 8 + n] = u64::from_le_bytes(*bytes);
                }
            });
            memory.write(n, &self.before);
        }
        self.at = 2;
        true
    }

    /// Fill up to `count` more blocks. True once all is done.
    pub fn step(&mut self, count: u32, memory: &mut dyn Memory) -> bool {
        for _ in 0..count {
            if self.pass == self.cost.passes {
                break;
            }
            self.fill(memory);
            self.at += 1;
            if self.at == self.cost.blocks {
                (self.at, self.pass) = (0, self.pass + 1);
            }
        }
        self.pass == self.cost.passes
    }

    /// The key, once `step` says so. Nothing of it is left here then; the
    /// memory is the caller's to wipe.
    pub fn finish(&mut self, out: &mut [u8]) {
        let mut last = [0; 8 * WORDS];
        for (bytes, word) in last.as_chunks_mut::<8>().0.iter_mut().zip(self.before) {
            *bytes = word.to_le_bytes();
        }
        let length = out.len();
        stretch(&[&last], length, &mut |at, bytes| out[at..at + bytes.len()].copy_from_slice(bytes));
        crate::vault::wipe(&mut last);
        self.forget();
    }

    pub fn forget(&mut self) {
        for block in [&mut self.before, &mut self.input, &mut self.addresses, &mut self.other, &mut self.mixed] {
            crate::vault::wipe_words(block);
        }
        (self.pass, self.at, self.cost) = (0, 0, Cost { blocks: 0, passes: 0 });
    }

    fn fill(&mut self, memory: &mut dyn Memory) {
        let (slice, index) = (self.at / self.segment, self.at % self.segment);
        // The first half of the first pass looks at places that do not
        // depend on the password.
        let word = if self.pass == 0 && slice < SLICES / 2 {
            if index as usize % WORDS == 0 || self.at == 2 {
                self.next_addresses(slice, index);
            }
            self.addresses[index as usize % WORDS]
        } else {
            self.before[0]
        };
        // How many blocks there are to choose from, and from which on.
        let (area, start) = if self.pass == 0 {
            (self.at - 1, 0)
        } else {
            (self.cost.blocks - self.segment + index - 1, (slice + 1) % SLICES * self.segment)
        };
        let x = word & 0xffff_ffff;
        let y = u64::from(area) * (x * x >> 32) >> 32;
        let from = (u64::from(start) + u64::from(area) - 1 - y) % u64::from(self.cost.blocks);
        memory.read(from as u32, &mut self.other);
        for (word, before) in self.other.iter_mut().zip(&self.before) {
            *word ^= before;
        }
        self.mixed = self.other;
        permute(&mut self.mixed);
        for (word, other) in self.mixed.iter_mut().zip(&self.other) {
            *word ^= other;
        }
        if self.pass != 0 {
            // A later pass keeps what the place held.
            memory.read(self.at, &mut self.other);
            for (word, held) in self.mixed.iter_mut().zip(&self.other) {
                *word ^= held;
            }
        }
        memory.write(self.at, &self.mixed);
        self.before = self.mixed;
    }

    fn next_addresses(&mut self, slice: u32, index: u32) {
        self.input = [0; WORDS];
        let head = [0, 0, slice, self.cost.blocks, self.cost.passes, KIND, index / WORDS as u32 + 1];
        for (word, value) in self.input.iter_mut().zip(head) {
            *word = value.into();
        }
        for from_input in [true, false] {
            let from = if from_input { self.input } else { self.addresses };
            self.addresses = from;
            permute(&mut self.addresses);
            for (word, from) in self.addresses.iter_mut().zip(&from) {
                *word ^= from;
            }
        }
    }
}

/// BLAKE2b's round with multiplications, over the rows and then the columns.
fn permute(block: &mut Block) {
    let mut round = |at: &dyn Fn(usize) -> usize| {
        let mut mix = |a: usize, b: usize, c: usize, d: usize| {
            let [a, b, c, d] = [a, b, c, d].map(at);
            let step = |x: u64, y: u64| x.wrapping_add(y).wrapping_add(2u64.wrapping_mul((x & 0xffff_ffff).wrapping_mul(y & 0xffff_ffff)));
            for (first, second) in [(32, 24), (16, 63)] {
                block[a] = step(block[a], block[b]);
                block[d] = (block[d] ^ block[a]).rotate_right(first);
                block[c] = step(block[c], block[d]);
                block[b] = (block[b] ^ block[c]).rotate_right(second);
            }
        };
        for (a, b, c, d) in [(0, 4, 8, 12), (1, 5, 9, 13), (2, 6, 10, 14), (3, 7, 11, 15), (0, 5, 10, 15), (1, 6, 11, 12), (2, 7, 8, 13), (3, 4, 9, 14)] {
            mix(a, b, c, d);
        }
    };
    for row in 0..8 {
        round(&|n| 16 * row + n);
    }
    for column in 0..8 {
        round(&|n| n / 2 * 16 + 2 * column + n % 2);
    }
}

/// The RFC's hash of any length: `put` is given each piece and its place.
fn stretch(parts: &[&[u8]], length: usize, put: &mut dyn FnMut(usize, &[u8])) {
    let mut hash = Blake2b::sized(length.clamp(1, DIGEST));
    hash.update(&(length as u32).to_le_bytes());
    parts.iter().for_each(|part| hash.update(part));
    let mut digest = hash.finish();
    let mut at = 0;
    while length - at > DIGEST {
        put(at, &digest[..DIGEST / 2]);
        at += DIGEST / 2;
        let mut next = Blake2b::sized((length - at).min(DIGEST));
        next.update(&digest);
        digest = next.finish();
    }
    put(at, &digest[..length - at]);
    crate::vault::wipe(&mut digest);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Blocks(Vec<Block>);
    impl Memory for Blocks {
        fn read(&self, at: u32, out: &mut Block) {
            *out = self.0[at as usize];
        }
        fn write(&mut self, at: u32, block: &Block) {
            self.0[at as usize] = *block;
        }
    }

    fn key(password: &[u8], salt: &[u8], (blocks, passes): (u32, u32), length: usize, stride: u32) -> String {
        let mut memory = Blocks(vec![[!0; WORDS]; blocks as usize]);
        let mut work = Argon2id::idle();
        assert!(work.begin(password, salt, length as u32, Cost { blocks, passes }, &mut memory));
        while !work.step(stride, &mut memory) {}
        let mut out = vec![0; length];
        work.finish(&mut out);
        assert!(work.before == [0; WORDS] && work.mixed == [0; WORDS] && work.other == [0; WORDS]);
        out.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// What the reference implementation (argon2-cffi 25) gives.
    #[test]
    fn keys_are_those_of_the_reference_implementation() {
        for (password, salt, cost, want) in [
            (&b"password"[..], &b"somesalt"[..], (64, 2), "16a1a498734609dd01456da406de9f3d9da93e6c86c300a12fc1465214ce4922"),
            (b"", b"0123456789abcdef", (8, 1), "d440eba67886df93d643dcb8a69b02af68c16d284cd6f68659553e245bf9efc0"),
            (&[b'x'; 200], b"saltsaltsalt", (2048, 1), "68733c8eb169d8be7b6bf96391f77aab724bc41882f4c3c632b3b305b8969a5b8382f416c9e00202a21878e078ae67112505c8518ccf50fffb1d0416ae9cb294"),
        ] {
            for stride in [1, 7, 100_000] {
                assert_eq!(key(password, salt, cost, want.len() / 2, stride), want);
            }
        }
    }

    #[test]
    fn a_cost_that_is_none_is_refused() {
        let mut memory = Blocks(vec![[0; WORDS]; 16]);
        for (blocks, passes) in [(0, 1), (4, 1), (9, 1), (8, 0)] {
            assert!(!Argon2id::idle().begin(b"a", b"b", 32, Cost { blocks, passes }, &mut memory));
        }
    }
}
