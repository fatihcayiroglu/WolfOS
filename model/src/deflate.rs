//! Unpacking DEFLATE (RFC 1951) without memory of its own (ADR-0456).
//!
//! [`inflate`] gives its output in pieces and stops as soon as nobody wants
//! more, so a small file that unpacks to gigabytes costs no more than the
//! picture it claims to be. `png_writer` packs.

/// How far back a repeat may lie.
pub const WINDOW: usize = 32 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The data ends too early or breaks a rule.
    Damaged,
    /// `out` wanted no more, with some left.
    Stopped,
}

/// Extra bits and first value of each length and distance code.
pub const LENGTHS: [(u8, u16); 29] = [
    (0, 3), (0, 4), (0, 5), (0, 6), (0, 7), (0, 8), (0, 9), (0, 10), (1, 11), (1, 13), (1, 15), (1, 17), (2, 19), (2, 23), (2, 27),
    (2, 31), (3, 35), (3, 43), (3, 51), (3, 59), (4, 67), (4, 83), (4, 99), (4, 115), (5, 131), (5, 163), (5, 195), (5, 227), (0, 258),
];
pub const DISTANCES: [(u8, u16); 30] = [
    (0, 1), (0, 2), (0, 3), (0, 4), (1, 5), (1, 7), (2, 9), (2, 13), (3, 17), (3, 25), (4, 33), (4, 49), (5, 65), (5, 97), (6, 129),
    (6, 193), (7, 257), (7, 385), (8, 513), (8, 769), (9, 1025), (9, 1537), (10, 2049), (10, 3073), (11, 4097), (11, 6145),
    (12, 8193), (12, 12289), (13, 16385), (13, 24577),
];

/// Bits from the lowest of each byte up.
struct Bits<'n, N> {
    next: &'n mut N,
    held: u32,
    count: u32,
}

impl<N: FnMut() -> Option<u8>> Bits<'_, N> {
    fn take(&mut self, count: u32) -> Result<u32, Error> {
        while self.count < count {
            self.held |= u32::from((self.next)().ok_or(Error::Damaged)?) << self.count;
            self.count += 8;
        }
        let bits = self.held & ((1 << count) - 1);
        self.held >>= count;
        self.count -= count;
        Ok(bits)
    }
}

/// A canonical Huffman code: how many codes each length has, and the symbols
/// in order.
struct Codes<const N: usize> {
    counts: [u16; 16],
    symbols: [u16; N],
}

impl<const N: usize> Codes<N> {
    /// From each symbol's code length. Refused with more codes than fit, or
    /// fewer unless there is only one or none.
    fn new(lengths: &[u8]) -> Result<Self, Error> {
        let mut codes = Self { counts: [0; 16], symbols: [0; N] };
        for &length in lengths {
            codes.counts[usize::from(length)] += 1;
        }
        codes.counts[0] = 0;
        let mut left = 1i32;
        let mut first = [0u16; 16];
        for length in 1..16 {
            left = left * 2 - i32::from(codes.counts[length]);
            if left < 0 {
                return Err(Error::Damaged);
            }
            first[length] = first[length - 1] + codes.counts[length - 1];
        }
        let used = usize::from(first[15] + codes.counts[15]);
        if left > 0 && (used > 1 || used == 1 && codes.counts[1] != 1) {
            return Err(Error::Damaged);
        }
        for (symbol, &length) in lengths.iter().enumerate().filter(|(_, length)| **length != 0) {
            let at = &mut first[usize::from(length)];
            codes.symbols[usize::from(*at)] = symbol as u16;
            *at += 1;
        }
        Ok(codes)
    }

    fn read<M: FnMut() -> Option<u8>>(&self, bits: &mut Bits<'_, M>) -> Result<usize, Error> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for &count in &self.counts[1..] {
            code |= bits.take(1)? as i32;
            let count = i32::from(count);
            if code - count < first {
                return Ok(usize::from(self.symbols[(index + code - first) as usize]));
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(Error::Damaged)
    }
}

/// Unpack a stream, byte by byte from `next`, into `out` in pieces. `out`
/// says whether it wants more. `window` is only room to work in.
pub fn inflate(
    next: &mut impl FnMut() -> Option<u8>, window: &mut [u8; WINDOW], out: &mut impl FnMut(&[u8]) -> bool,
) -> Result<(), Error> {
    let mut bits = Bits { next, held: 0, count: 0 };
    // Where the next byte goes, and whether the window was full once.
    let (mut at, mut full) = (0, false);
    let mut put = |window: &mut [u8; WINDOW], byte: u8| {
        window[at] = byte;
        at += 1;
        if at == WINDOW {
            (at, full) = (0, true);
            if !out(window) {
                return Err(Error::Stopped);
            }
        }
        Ok((at, full))
    };
    let mut now = (0, false);
    loop {
        let last = bits.take(1)? == 1;
        match bits.take(2)? {
            0 => {
                // What is left of the byte is skipped.
                let rest = bits.count % 8;
                bits.take(rest)?;
                let (length, check) = (bits.take(16)?, bits.take(16)?);
                if length != !check & 0xffff {
                    return Err(Error::Damaged);
                }
                for _ in 0..length {
                    let byte = bits.take(8)? as u8;
                    now = put(window, byte)?;
                }
            }
            kind @ (1 | 2) => {
                let (literals, distances) = if kind == 1 { fixed()? } else { dynamic(&mut bits)? };
                loop {
                    let symbol = literals.read(&mut bits)?;
                    if symbol < 256 {
                        now = put(window, symbol as u8)?;
                        continue;
                    }
                    if symbol == 256 {
                        break;
                    }
                    let &(extra, base) = LENGTHS.get(symbol - 257).ok_or(Error::Damaged)?;
                    let length = usize::from(base) + bits.take(extra.into())? as usize;
                    let &(extra, base) = DISTANCES.get(distances.read(&mut bits)?).ok_or(Error::Damaged)?;
                    let distance = usize::from(base) + bits.take(extra.into())? as usize;
                    if distance > if now.1 { WINDOW } else { now.0 } {
                        return Err(Error::Damaged);
                    }
                    let mut from = (now.0 + WINDOW - distance) % WINDOW;
                    for _ in 0..length {
                        let byte = window[from];
                        now = put(window, byte)?;
                        from = (from + 1) % WINDOW;
                    }
                }
            }
            _ => return Err(Error::Damaged),
        }
        if last {
            return if now.0 == 0 || out(&window[..now.0]) { Ok(()) } else { Err(Error::Stopped) };
        }
    }
}

type Pair = (Codes<288>, Codes<30>);

fn fixed() -> Result<Pair, Error> {
    let mut lengths = [8u8; 288];
    lengths[144..256].fill(9);
    lengths[256..280].fill(7);
    // Two of its 32 distance codes are never used.
    let mut distances = Codes { counts: [0; 16], symbols: [0; 30] };
    distances.counts[5] = 30;
    for (n, symbol) in distances.symbols.iter_mut().enumerate() {
        *symbol = n as u16;
    }
    Ok((Codes::new(&lengths)?, distances))
}

fn dynamic<N: FnMut() -> Option<u8>>(bits: &mut Bits<'_, N>) -> Result<Pair, Error> {
    const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
    let (literals, distances) = (bits.take(5)? as usize + 257, bits.take(5)? as usize + 1);
    let count = bits.take(4)? as usize + 4;
    if literals > 286 || distances > 30 {
        return Err(Error::Damaged);
    }
    let mut lengths = [0u8; 316];
    for &at in &ORDER[..count] {
        lengths[at] = bits.take(3)? as u8;
    }
    let codes = Codes::<19>::new(&lengths[..19])?;
    lengths.fill(0);
    let all = literals + distances;
    let mut at = 0;
    while at < all {
        let (value, repeat) = match codes.read(bits)? {
            16 => (lengths[at.checked_sub(1).ok_or(Error::Damaged)?], 3 + bits.take(2)?),
            17 => (0, 3 + bits.take(3)?),
            18 => (0, 11 + bits.take(7)?),
            length => (length as u8, 1),
        };
        lengths[..all].get_mut(at..at + repeat as usize).ok_or(Error::Damaged)?.fill(value);
        at += repeat as usize;
    }
    // A block without an end can't be.
    if lengths[256] == 0 {
        return Err(Error::Damaged);
    }
    Ok((Codes::new(&lengths[..literals])?, Codes::new(&lengths[literals..all])?))
}

#[cfg(test)]
mod tests {
    use super::super::png_writer::{Packer, Work};
    use super::*;

    fn unpack(packed: &[u8], most: usize) -> Result<Vec<u8>, Error> {
        let mut bytes = packed.iter().copied();
        let mut out = Vec::new();
        inflate(&mut || bytes.next(), &mut [0; WINDOW], &mut |part| {
            out.extend_from_slice(part);
            out.len() < most
        })?;
        Ok(out)
    }

    fn pack(bytes: &[u8], piece: usize) -> Vec<u8> {
        let mut out = vec![0; bytes.len() * 2 + 100];
        let mut work = Box::new(Work::EMPTY);
        let mut packer = Packer::new(&mut work, &mut out, 0);
        for part in bytes.chunks(piece) {
            assert!(packer.feed(part));
        }
        let (_, len) = packer.finish().unwrap();
        out.truncate(len);
        out
    }

    fn noise(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    #[test]
    fn what_is_packed_unpacks() {
        let mut seed = 0x5eed_1234_9876;
        let random: Vec<u8> = (0..200_000).map(|_| noise(&mut seed) as u8).collect();
        let zeros = vec![0u8; 1_000_000];
        let words: Vec<u8> = (0..300_000u32).map(|n| (n.wrapping_mul(n) >> 7) as u8 & 0x1f).collect();
        let mut far = random[..WINDOW].to_vec();
        far.extend_from_slice(&random[..WINDOW]);
        far.push(9);
        far.extend_from_slice(&random[..WINDOW]);
        for (bytes, most) in [(&random[..], 230_000), (&zeros, 8_000), (&words, 300_000), (&far, 80_000), (b"a", 8), (b"", 8), (b"abcabcabcabcabc", 14)] {
            for piece in [1usize.max(bytes.len() / 7), 4096, 1_000_001] {
                let packed = pack(bytes, piece);
                assert!(packed.len() <= most, "{} of {}", packed.len(), bytes.len());
                assert!(unpack(&packed, usize::MAX).unwrap() == bytes);
            }
        }
        // Too little room is noticed.
        let mut out = [0; 1000];
        let mut work = Box::new(Work::EMPTY);
        let mut packer = Packer::new(&mut work, &mut out, 0);
        assert!(!packer.feed(&random));
        assert!(packer.finish().is_none());
    }

    #[test]
    fn streams_of_other_writers_unpack() {
        // zlib's own: dynamic codes, stored, and fixed.
        let text: Vec<u8> = (0..40u32).flat_map(|n| format!("line {n} of WolfOS, {}\n", n * n).into_bytes()).collect();
        assert_eq!(unpack(include_bytes!("testdata/lines.deflate"), usize::MAX).unwrap(), text);
        assert_eq!(unpack(&[1, 3, 0, 0xfc, 0xff, b'a', b'b', b'c'], usize::MAX).unwrap(), b"abc");
        assert_eq!(unpack(&[0x4b, 0x4c, 0x4a, 0x06, 0], usize::MAX).unwrap(), b"abc");
    }

    #[test]
    fn damage_is_refused_and_growth_is_stopped() {
        let good = include_bytes!("testdata/lines.deflate");
        for cut in 0..good.len() {
            assert_eq!(unpack(&good[..cut], usize::MAX), Err(Error::Damaged), "{cut}");
        }
        let mut seed = 77;
        for _ in 0..20_000 {
            let mut bad = good.to_vec();
            let at = noise(&mut seed) as usize % bad.len();
            bad[at] ^= 1 << (noise(&mut seed) % 8);
            let _ = unpack(&bad, 1 << 20);
            let random: Vec<u8> = (0..60).map(|_| noise(&mut seed) as u8).collect();
            let _ = unpack(&random, 1 << 20);
        }
        // Too far back, a wrong length check, and a kind that isn't one.
        assert_eq!(unpack(&[0x03, 0x02, 0], usize::MAX), Err(Error::Damaged));
        assert_eq!(unpack(&[1, 3, 0, 0, 0, 1, 2, 3], usize::MAX), Err(Error::Damaged));
        assert_eq!(unpack(&[7], usize::MAX), Err(Error::Damaged));
        // 100 MB of nothing, of which one window is made.
        let bomb = pack(&vec![0; 100 << 20], 1 << 20);
        assert_eq!(unpack(&bomb, 1), Err(Error::Stopped));
    }
}
