//! The digests old programs ask CryptoAPI for: MD5, SHA-1 and SHA-256. None of
//! them keeps anything safe here; programs use them to tell files apart.

use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Md5,
    Sha1,
    Sha256,
}
impl Kind {
    pub const fn bytes(self) -> usize {
        match self {
            Self::Md5 => 16,
            Self::Sha1 => 20,
            Self::Sha256 => 32,
        }
    }
}

const BLOCK: usize = 64;

#[derive(Clone)]
pub struct Digest {
    kind: Kind,
    state: [u32; 8],
    rest: Vec<u8>,
    count: u64,
}

/// Part of the root of the primes from 2 on: `power` 2 of the square roots, 3
/// of the cube roots, as SHA-256 has them.
fn root(prime: u32, power: u32) -> u32 {
    // The largest x with x^power <= prime * 2^(32 * power), in whole numbers.
    let (mut low, mut high) = (0u64, 1u64 << 38);
    while high - low > 1 {
        let middle = (low + high) / 2;
        if power_within(middle, prime, power) { low = middle } else { high = middle }
    }
    low as u32
}
/// Whether `x`^`power` is at most `prime` * 2^(32 * `power`).
fn power_within(x: u64, prime: u32, power: u32) -> bool {
    let square = u128::from(x) * u128::from(x);
    if power == 2 {
        return square <= u128::from(prime) << 64;
    }
    // `square` has up to 76 bits and `x` 38: 114 bits.
    square * u128::from(x) <= u128::from(prime) << 96
}
fn primes() -> impl Iterator<Item = u32> {
    (2..).filter(|n| (2..*n).take_while(|d| d * d <= *n).all(|d| n % d != 0))
}

impl Digest {
    pub fn new(kind: Kind) -> Self {
        let mut state = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476, 0xc3d2_e1f0, 0, 0, 0];
        if kind == Kind::Sha256 {
            state.iter_mut().zip(primes()).for_each(|(to, prime)| *to = root(prime, 2));
        }
        Self { kind, state, rest: Vec::new(), count: 0 }
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn add(&mut self, mut bytes: &[u8]) {
        self.count += bytes.len() as u64;
        let rounds = self.rounds();
        if !self.rest.is_empty() {
            let more = (BLOCK - self.rest.len()).min(bytes.len());
            self.rest.extend_from_slice(&bytes[..more]);
            bytes = &bytes[more..];
            if self.rest.len() < BLOCK {
                return;
            }
            let rest = core::mem::take(&mut self.rest);
            self.block(&rest, &rounds);
        }
        let blocks = bytes.chunks_exact(BLOCK);
        self.rest.extend_from_slice(blocks.remainder());
        blocks.for_each(|block| self.block(block, &rounds));
    }

    /// The digest of what was added.
    pub fn end(mut self) -> Vec<u8> {
        let bits = self.count * 8;
        let is_md5 = self.kind == Kind::Md5;
        let mut tail = Vec::from([0x80u8]);
        tail.resize(1 + (2 * BLOCK - 9 - self.rest.len()) % BLOCK, 0);
        tail.extend(if is_md5 { bits.to_le_bytes() } else { bits.to_be_bytes() });
        self.add(&tail);
        let words = &self.state[..self.kind.bytes() / 4];
        words.iter().flat_map(|w| if is_md5 { w.to_le_bytes() } else { w.to_be_bytes() }).collect()
    }

    /// The numbers of the 64 rounds, where they differ.
    fn rounds(&self) -> [u32; 64] {
        let mut rounds = [0; 64];
        match self.kind {
            Kind::Md5 => rounds = MD5,
            Kind::Sha1 => {}
            Kind::Sha256 => rounds.iter_mut().zip(primes()).for_each(|(to, prime)| *to = root(prime, 3)),
        }
        rounds
    }

    fn block(&mut self, block: &[u8], rounds: &[u32; 64]) {
        let mut words = [0u32; 80];
        for (to, four) in words.iter_mut().zip(block.as_chunks::<4>().0) {
            *to = if self.kind == Kind::Md5 { u32::from_le_bytes(*four) } else { u32::from_be_bytes(*four) };
        }
        match self.kind {
            Kind::Md5 => self.md5(&words, rounds),
            Kind::Sha1 => self.sha1(&mut words),
            Kind::Sha256 => self.sha256(&mut words, rounds),
        }
    }

    fn md5(&mut self, words: &[u32; 80], rounds: &[u32; 64]) {
        const TURNS: [[u32; 4]; 4] = [[7, 12, 17, 22], [5, 9, 14, 20], [4, 11, 16, 23], [6, 10, 15, 21]];
        let [mut a, mut b, mut c, mut d, ..] = self.state;
        for n in 0..64 {
            let (mix, word) = match n / 16 {
                0 => (b & c | !b & d, n),
                1 => (d & b | !d & c, (5 * n + 1) % 16),
                2 => (b ^ c ^ d, (3 * n + 5) % 16),
                _ => (c ^ (b | !d), 7 * n % 16),
            };
            let sum = a.wrapping_add(mix).wrapping_add(rounds[n]).wrapping_add(words[word]);
            (a, d, c, b) = (d, c, b, b.wrapping_add(sum.rotate_left(TURNS[n / 16][n % 4])));
        }
        self.sum(&[a, b, c, d]);
    }

    fn sha1(&mut self, words: &mut [u32; 80]) {
        for n in 16..80 {
            words[n] = (words[n - 3] ^ words[n - 8] ^ words[n - 14] ^ words[n - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e, ..] = self.state;
        for (n, word) in words.iter().enumerate() {
            let (mix, round) = match n / 20 {
                0 => (b & c | !b & d, 0x5a82_7999),
                1 => (b ^ c ^ d, 0x6ed9_eba1),
                2 => (b & c | b & d | c & d, 0x8f1b_bcdc),
                _ => (b ^ c ^ d, 0xca62_c1d6u32),
            };
            let sum = a.rotate_left(5).wrapping_add(mix).wrapping_add(e).wrapping_add(round).wrapping_add(*word);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, sum);
        }
        self.sum(&[a, b, c, d, e]);
    }

    fn sha256(&mut self, words: &mut [u32; 80], rounds: &[u32; 64]) {
        for n in 16..64 {
            let (x, y) = (words[n - 15], words[n - 2]);
            let x = x.rotate_right(7) ^ x.rotate_right(18) ^ x >> 3;
            let y = y.rotate_right(17) ^ y.rotate_right(19) ^ y >> 10;
            words[n] = words[n - 16].wrapping_add(x).wrapping_add(words[n - 7]).wrapping_add(y);
        }
        let mut s = self.state;
        for (word, round) in words.iter().zip(rounds) {
            let [a, b, c, _, e, f, g, h] = s;
            let one = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let one = h.wrapping_add(one).wrapping_add(e & f ^ !e & g).wrapping_add(*round).wrapping_add(*word);
            let two = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let two = two.wrapping_add(a & b ^ a & c ^ b & c);
            s.rotate_right(1);
            (s[0], s[4]) = (one.wrapping_add(two), s[4].wrapping_add(one));
        }
        self.sum(&s);
    }

    fn sum(&mut self, more: &[u32]) {
        self.state.iter_mut().zip(more).for_each(|(to, more)| *to = to.wrapping_add(*more));
    }
}

/// 2^32 times the sine of 1 to 64, without its sign.
static MD5: [u32; 64] = [
    0xd76a_a478, 0xe8c7_b756, 0x2420_70db, 0xc1bd_ceee, 0xf57c_0faf, 0x4787_c62a, 0xa830_4613, 0xfd46_9501,
    0x6980_98d8, 0x8b44_f7af, 0xffff_5bb1, 0x895c_d7be, 0x6b90_1122, 0xfd98_7193, 0xa679_438e, 0x49b4_0821,
    0xf61e_2562, 0xc040_b340, 0x265e_5a51, 0xe9b6_c7aa, 0xd62f_105d, 0x0244_1453, 0xd8a1_e681, 0xe7d3_fbc8,
    0x21e1_cde6, 0xc337_07d6, 0xf4d5_0d87, 0x455a_14ed, 0xa9e3_e905, 0xfcef_a3f8, 0x676f_02d9, 0x8d2a_4c8a,
    0xfffa_3942, 0x8771_f681, 0x6d9d_6122, 0xfde5_380c, 0xa4be_ea44, 0x4bde_cfa9, 0xf6bb_4b60, 0xbebf_bc70,
    0x289b_7ec6, 0xeaa1_27fa, 0xd4ef_3085, 0x0488_1d05, 0xd9d4_d039, 0xe6db_99e5, 0x1fa2_7cf8, 0xc4ac_5665,
    0xf429_2244, 0x432a_ff97, 0xab94_23a7, 0xfc93_a039, 0x655b_59c3, 0x8f0c_cc92, 0xffef_f47d, 0x8584_5dd1,
    0x6fa8_7e4f, 0xfe2c_e6e0, 0xa301_4314, 0x4e08_11a1, 0xf753_7e82, 0xbd3a_f235, 0x2ad7_d2bb, 0xeb86_d391,
];

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;

    fn of(kind: Kind, parts: &[&[u8]]) -> String {
        let mut digest = Digest::new(kind);
        parts.iter().for_each(|part| digest.add(part));
        digest.end().iter().map(|b| alloc::format!("{b:02x}")).collect()
    }

    #[test]
    fn digests_are_the_published_ones() {
        assert_eq!(of(Kind::Md5, &[]), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(of(Kind::Md5, &[b"abc"]), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(of(Kind::Sha1, &[]), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(of(Kind::Sha1, &[b"abc"]), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(of(Kind::Sha256, &[]), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(of(Kind::Sha256, &[b"abc"]), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    /// One block and a little more, and what ends just where the length has no
    /// room any more.
    #[test]
    fn parts_make_no_difference() {
        let text = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        assert_eq!(of(Kind::Sha1, &[text]), "84983e441c3bd26ebaae4aa1f95129e5e54670f1");
        assert_eq!(of(Kind::Sha256, &[text]), "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");
        let long: Vec<u8> = (0..1000u32).map(|n| n as u8).collect();
        for kind in [Kind::Md5, Kind::Sha1, Kind::Sha256] {
            for count in [55, 56, 63, 64, 65, 128, 1000] {
                let whole = of(kind, &[&long[..count]]);
                assert_eq!(of(kind, &[&long[..1], &long[1..count / 2], &long[count / 2..count]]), whole);
            }
        }
    }
}
