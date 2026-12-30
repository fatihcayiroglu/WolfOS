//! Programs packed inside the kernel (ADR-0562), unpacked at one go before one
//! is first used. `build/pack.rs` packs them.
//!
//! First how many bytes there will be, in four bytes. Then bits as LZMA has them,
//! which its author gave to the public: each bit takes the less room the likelier it
//! was, by what came before it in the same place. They say pieces: a letter, or how
//! many bytes to take from how far back, or from one of the four places used last.
//! Bytes are not told apart by where they are in a word (`pb` = `lp` = 0, `lc` = 3).
//! Then the targets of near calls and jumps, which were made places in the program so
//! that the same target is the same bytes, are made distances again.

/// How many bytes `packed` will be.
pub const fn length(packed: &[u8]) -> usize {
    if packed.len() < 4 {
        return 0;
    }
    u32::from_le_bytes([packed[0], packed[1], packed[2], packed[3]]) as usize
}

/// How likely a bit is to be 0, of 2048.
const EVEN: u16 = 1024;
/// How many distances have models of their own for all bits.
pub const NEAR: usize = 128;
/// How many ends of larger ones have.
pub const ALIGNED: usize = 16;

/// What the last pieces were, as a number from 0 to 11.
pub mod begins {
    /// From here on the last one was a repeat.
    pub const REPEATED: usize = 7;
}
pub mod after {
    pub const LETTER: usize = 0;
    pub const NEW: usize = 1;
    pub const OLD: usize = 2;
    pub const ONE: usize = 3;
    pub const fn next(state: usize, piece: usize) -> usize {
        match (piece, state) {
            (LETTER, 0..4) => 0,
            (LETTER, 4..10) => state - 3,
            (LETTER, _) => state - 6,
            (NEW, _) => 7 + if state < 7 { 0 } else { 3 },
            (OLD, _) => 8 + if state < 7 { 0 } else { 3 },
            (_, _) => 9 + if state < 7 { 0 } else { 2 },
        }
    }
}
/// Which models a letter has, by the one before it.
pub const fn letters_of(before: u8) -> usize {
    before as usize >> 5
}
/// The smallest distance of a slot.
pub const fn slot_begin(slot: usize) -> usize {
    if slot < 4 { slot } else { (2 | slot & 1) << (slot / 2 - 1) }
}

/// Models for how long a repeat is.
pub struct Lengths {
    pub is_long: u16,
    pub is_longer: u16,
    pub short: [u16; 8],
    pub long: [u16; 8],
    pub longer: [u16; 256],
}
impl Lengths {
    const fn all(value: u16) -> Self {
        Self { is_long: value, is_longer: value, short: [value; 8], long: [value; 8], longer: [value; 256] }
    }
}
/// How likely each bit is, by its place. 15 KiB: not for a stack.
pub struct Models {
    pub is_repeat: [u16; 12],
    pub is_old: [u16; 12],
    pub is_older: [[u16; 12]; 3],
    pub is_more: [u16; 12],
    pub new_lengths: Lengths,
    pub old_lengths: Lengths,
    pub slots: [[u16; 64]; 4],
    pub near: [[u16; 32]; 14],
    pub aligned: [u16; ALIGNED],
    pub letters: [[u16; 768]; 8],
}
impl Models {
    /// Zeros, which take no room in a file. `unpack` makes them new.
    pub const NONE: Self = Self::all(0);

    pub const fn new() -> Self {
        Self::all(EVEN)
    }
    const fn all(value: u16) -> Self {
        Self {
            is_repeat: [value; 12],
            is_old: [value; 12],
            is_older: [[value; 12]; 3],
            is_more: [value; 12],
            new_lengths: Lengths::all(value),
            old_lengths: Lengths::all(value),
            slots: [[value; 64]; 4],
            near: [[value; 32]; 14],
            aligned: [value; ALIGNED],
            letters: [[value; 768]; 8],
        }
    }
    /// As new ones, in place.
    fn clear(&mut self) {
        for all in [&mut self.is_repeat, &mut self.is_old, &mut self.is_more].into_iter().chain(&mut self.is_older) {
            all.fill(EVEN);
        }
        for lengths in [&mut self.new_lengths, &mut self.old_lengths] {
            (lengths.is_long, lengths.is_longer) = (EVEN, EVEN);
            lengths.short.fill(EVEN);
            lengths.long.fill(EVEN);
            lengths.longer.fill(EVEN);
        }
        self.slots.as_flattened_mut().fill(EVEN);
        self.near.as_flattened_mut().fill(EVEN);
        self.aligned.fill(EVEN);
        self.letters.as_flattened_mut().fill(EVEN);
    }
}
impl Default for Models {
    fn default() -> Self {
        Self::new()
    }
}

/// Reads bits. Behind the end there are zeros, and `over` counts them.
struct Bits<'a> {
    from: &'a [u8],
    range: u32,
    code: u32,
    over: usize,
}
impl<'a> Bits<'a> {
    fn new(from: &'a [u8]) -> Self {
        let mut new = Self { from, range: u32::MAX, code: 0, over: 0 };
        for _ in 0..4 {
            new.more();
        }
        new
    }
    fn more(&mut self) {
        let next = match self.from.split_first() {
            Some((&next, rest)) => {
                self.from = rest;
                next
            }
            None => {
                self.over += 1;
                0
            }
        };
        self.code = self.code << 8 | u32::from(next);
    }
    #[inline]
    fn even(&mut self) {
        if self.range < 1 << 24 {
            self.range <<= 8;
            self.more();
        }
    }
    #[inline]
    fn bit(&mut self, model: &mut u16) -> usize {
        let part = (self.range >> 11) * u32::from(*model);
        let bit = if self.code < part {
            self.range = part;
            *model += (2048 - *model) >> 5;
            0
        } else {
            self.range -= part;
            self.code -= part;
            *model -= *model >> 5;
            1
        };
        self.even();
        bit
    }
    fn plain(&mut self, count: u32) -> usize {
        let mut all = 0;
        for _ in 0..count {
            self.range >>= 1;
            let bit = self.code >= self.range;
            if bit {
                self.code -= self.range;
            }
            self.even();
            all = all << 1 | usize::from(bit);
        }
        all
    }
    fn tree(&mut self, models: &mut [u16], count: u32) -> usize {
        let mut at = 1;
        for _ in 0..count {
            at = at << 1 | self.bit(&mut models[at]);
        }
        at - (1 << count)
    }
    /// The lowest bit first.
    fn back(&mut self, models: &mut [u16], count: u32) -> usize {
        let (mut at, mut all) = (1, 0);
        for n in 0..count {
            let bit = self.bit(&mut models[at]);
            at = at << 1 | bit;
            all |= bit << n;
        }
        all
    }
    fn length(&mut self, models: &mut Lengths) -> usize {
        2 + if self.bit(&mut models.is_long) == 0 {
            self.tree(&mut models.short, 3)
        } else if self.bit(&mut models.is_longer) == 0 {
            8 + self.tree(&mut models.long, 3)
        } else {
            16 + self.tree(&mut models.longer, 8)
        }
    }
    /// A letter; `instead` is what a repeat would have had in its place.
    fn letter(&mut self, models: &mut [u16; 768], instead: Option<u8>) -> u8 {
        let mut at = 1;
        if let Some(instead) = instead {
            for n in (0..8).rev() {
                let expected = usize::from(instead >> n & 1);
                let bit = self.bit(&mut models[at + (1 + expected) * 256]);
                at = at << 1 | bit;
                if bit != expected {
                    break;
                }
            }
        }
        while at < 256 {
            at = at << 1 | self.bit(&mut models[at]);
        }
        at as u8
    }
}

/// Unpack `packed` into `to`, which has to be exactly as long as `length` says.
/// `None` if it is damaged; then `to` holds anything.
pub fn unpack(packed: &[u8], to: &mut [u8], models: &mut Models) -> Option<()> {
    if packed.len() < 4 || length(packed) != to.len() {
        return None;
    }
    models.clear();
    let mut bits = Bits::new(&packed[4..]);
    let (mut at, mut state, mut last) = (0, 0, [0usize; 4]);
    while at < to.len() {
        if bits.over > 0 {
            return None;
        }
        if bits.bit(&mut models.is_repeat[state]) == 0 {
            let before = if at == 0 { 0 } else { to[at - 1] };
            let instead = if state < begins::REPEATED { None } else { Some(to[at - 1 - last[0]]) };
            to[at] = bits.letter(&mut models.letters[letters_of(before)], instead);
            (at, state) = (at + 1, after::next(state, after::LETTER));
            continue;
        }
        let long;
        if bits.bit(&mut models.is_old[state]) == 0 {
            last.rotate_right(1);
            long = bits.length(&mut models.new_lengths);
            let slot = bits.tree(&mut models.slots[(long - 2).min(3)], 6);
            let count = slot as u32 / 2;
            last[0] = slot_begin(slot)
                + match slot {
                    0..4 => 0,
                    4..14 => bits.back(&mut models.near[slot], count - 1),
                    _ => (bits.plain(count - 5) << 4) + bits.back(&mut models.aligned, 4),
                };
            state = after::next(state, after::NEW);
        } else {
            let old = if bits.bit(&mut models.is_older[0][state]) == 0 {
                0
            } else if bits.bit(&mut models.is_older[1][state]) == 0 {
                1
            } else {
                2 + bits.bit(&mut models.is_older[2][state])
            };
            if old == 0 && bits.bit(&mut models.is_more[state]) == 0 {
                long = 1;
                state = after::next(state, after::ONE);
            } else {
                long = bits.length(&mut models.old_lengths);
                state = after::next(state, after::OLD);
            }
            last[..=old].rotate_right(1);
        }
        let back = last[0] + 1;
        if back > at || long > to.len() - at {
            return None;
        }
        // What is taken may reach into what it makes: then it repeats.
        let (start, mut left) = (at - back, long);
        while left > 0 {
            let some = left.min(at - start);
            to.copy_within(start..start + some, at);
            (at, left) = (at + some, left - some);
        }
    }
    if bits.over > 0 || !bits.from.is_empty() || bits.code != 0 {
        return None;
    }
    calls(to, false);
    Some(())
}

/// Where a near call or jump goes, as a place in `bytes` (`to_places`) or as how far
/// it is. Only the lower three bytes change, and only if the highest says that it is
/// near. Going back is the other way round, so that each finds what the other left.
pub fn calls(bytes: &mut [u8], to_places: bool) {
    let all = 0..bytes.len().saturating_sub(4);
    let one = |at: usize| {
        let Some([kind, a, b, c, high]) = bytes[at..].first_chunk_mut() else { return };
        if *kind & 0xfe == 0xe8 && matches!(*high, 0 | 0xff) {
            let far = u32::from_le_bytes([*a, *b, *c, 0]);
            let new = if to_places { far.wrapping_add(at as u32) } else { far.wrapping_sub(at as u32) };
            [*a, *b, *c, _] = new.to_le_bytes();
        }
    };
    if to_places { all.rev().for_each(one) } else { all.for_each(one) }
}

#[cfg(test)]
use super::packed;
#[cfg(test)]
#[path = "../../build/pack.rs"]
mod packer;

#[cfg(test)]
mod tests {
    use super::packer::pack;
    use super::{Models, length};

    fn unpack(packed: &[u8], to: &mut [u8]) -> Option<()> {
        super::unpack(packed, to, &mut Models::new())
    }

    fn whole(bytes: &[u8]) -> usize {
        let packed = pack(bytes);
        assert_eq!(length(&packed), bytes.len());
        let mut to = vec![0xaa; bytes.len()];
        assert_eq!(unpack(&packed, &mut to), Some(()));
        assert!(to == bytes);
        packed.len()
    }

    /// Bytes that repeat now and then.
    fn mixed(count: usize) -> Vec<u8> {
        let mut state = 1u32;
        let mut all: Vec<u8> = Vec::new();
        while all.len() < count {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let (kind, n) = (state >> 28, (state >> 16) as usize % 300);
            if kind < 8 && all.len() > n {
                let from = all.len() - n - 1;
                (0..n).for_each(|i| all.push(all[from + i]));
            } else {
                all.extend((0..n as u32 / 8).map(|i| (state.rotate_left(i) ^ i) as u8));
            }
        }
        all.truncate(count);
        all
    }

    #[test]
    fn what_was_packed_comes_back() {
        for count in (0..300).chain([4096, 65_535, 65_536, 65_540, 300_000]) {
            whole(&mixed(count));
            assert!(whole(&vec![7; count]) < 24 + count / 200);
        }
        let all = mixed(200_000);
        assert!(whole(&all) < all.len() / 2);
        // The same again, but farther back than can be said.
        whole(&[&all[..], &all[..]].concat());
    }

    #[test]
    fn what_is_damaged_is_refused_or_ends() {
        let bytes = mixed(3000);
        let packed = pack(&bytes);
        let mut to = vec![0; bytes.len()];
        for at in 0..packed.len() {
            assert_eq!(unpack(&packed[..at], &mut to), None, "{at}");
            for flip in [1, 0x10, 0x80, 0xff] {
                let mut other = packed.clone();
                other[at] ^= flip;
                unpack(&other, &mut to);
            }
        }
        assert_eq!(unpack(&packed, &mut to[1..]), None);
        assert_eq!(unpack(&[1, 0, 0, 0, 0x00, 0, 0], &mut [0; 1]), None, "from before the first");
        assert_eq!(unpack(&[], &mut []), None);
    }
}
