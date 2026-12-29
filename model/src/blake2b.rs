//! BLAKE2b-512 without a key (RFC 7693): the digest Limine checks a file
//! against before it starts it.

const IV: [u64; 8] = [
    0x6a09_e667_f3bc_c908, 0xbb67_ae85_84ca_a73b, 0x3c6e_f372_fe94_f82b, 0xa54f_f53a_5f1d_36f1,
    0x510e_527f_ade6_82d1, 0x9b05_688c_2b3e_6c1f, 0x1f83_d9ab_fb41_bd6b, 0x5be0_cd19_137e_2179,
];
const SIGMA: [[u8; 16]; 10] = [
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
    [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
    [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
    [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
    [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
    [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
    [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
    [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
    [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
];
const BLOCK: usize = 128;
pub const DIGEST: usize = 64;

pub struct Blake2b {
    state: [u64; 8],
    block: [u8; BLOCK],
    held: usize,
    length: u128,
}

impl Default for Blake2b {
    fn default() -> Self {
        Self::new()
    }
}

impl Blake2b {
    pub const fn new() -> Self {
        Self::sized(DIGEST)
    }

    /// One whose digest is the first `length` bytes of what `finish` gives:
    /// 1 to `DIGEST`. Each length is a function of its own.
    pub const fn sized(length: usize) -> Self {
        assert!(length != 0 && length <= DIGEST);
        let mut state = IV;
        // No key, one leaf.
        state[0] ^= 0x0101_0000 | length as u64;
        Self { state, block: [0; BLOCK], held: 0, length: 0 }
    }

    pub fn update(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            // The last block waits for `finish`, even when it is full.
            if self.held == BLOCK {
                self.compress(false);
                self.held = 0;
            }
            let take = bytes.len().min(BLOCK - self.held);
            self.block[self.held..self.held + take].copy_from_slice(&bytes[..take]);
            self.held += take;
            self.length += take as u128;
            bytes = &bytes[take..];
        }
    }

    pub fn finish(mut self) -> [u8; DIGEST] {
        self.block[self.held..].fill(0);
        self.compress(true);
        let mut out = [0; DIGEST];
        for (bytes, word) in out.chunks_exact_mut(8).zip(self.state) {
            bytes.copy_from_slice(&word.to_le_bytes());
        }
        out
    }

    fn compress(&mut self, last: bool) {
        let mut m = [0u64; 16];
        for (word, bytes) in m.iter_mut().zip(self.block.chunks_exact(8)) {
            let mut raw = [0; 8];
            raw.copy_from_slice(bytes);
            *word = u64::from_le_bytes(raw);
        }
        let mut v = [0u64; 16];
        v[..8].copy_from_slice(&self.state);
        v[8..].copy_from_slice(&IV);
        v[12] ^= self.length as u64;
        v[13] ^= (self.length >> 64) as u64;
        if last {
            v[14] = !v[14];
        }
        for round in 0..12 {
            let s = &SIGMA[round % 10];
            let mut mix = |a: usize, b: usize, c: usize, d: usize, i: usize| {
                let (x, y) = (m[usize::from(s[i])], m[usize::from(s[i + 1])]);
                v[a] = v[a].wrapping_add(v[b]).wrapping_add(x);
                v[d] = (v[d] ^ v[a]).rotate_right(32);
                v[c] = v[c].wrapping_add(v[d]);
                v[b] = (v[b] ^ v[c]).rotate_right(24);
                v[a] = v[a].wrapping_add(v[b]).wrapping_add(y);
                v[d] = (v[d] ^ v[a]).rotate_right(16);
                v[c] = v[c].wrapping_add(v[d]);
                v[b] = (v[b] ^ v[c]).rotate_right(63);
            };
            mix(0, 4, 8, 12, 0);
            mix(1, 5, 9, 13, 2);
            mix(2, 6, 10, 14, 4);
            mix(3, 7, 11, 15, 6);
            mix(0, 5, 10, 15, 8);
            mix(1, 6, 11, 12, 10);
            mix(2, 7, 8, 13, 12);
            mix(3, 4, 9, 14, 14);
        }
        for (i, word) in self.state.iter_mut().enumerate() {
            *word ^= v[i] ^ v[i + 8];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(pieces: &[&[u8]]) -> String {
        let mut hash = Blake2b::new();
        pieces.iter().for_each(|piece| hash.update(piece));
        hash.finish().iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn shorter_digests_are_functions_of_their_own() {
        let mut hash = Blake2b::sized(32);
        hash.update(b"abc");
        assert_eq!(hash.finish()[..32], [
            0xbd, 0xdd, 0x81, 0x3c, 0x63, 0x42, 0x39, 0x72, 0x31, 0x71, 0xef, 0x3f, 0xee, 0x98, 0x57, 0x9b,
            0x94, 0x96, 0x4e, 0x3b, 0xb1, 0xcb, 0x3e, 0x42, 0x72, 0x62, 0xc8, 0xc0, 0x68, 0xd5, 0x23, 0x19,
        ]);
    }

    /// The RFC's "abc", and values from Python's hashlib.
    #[test]
    fn digests_match_the_rfc_and_hashlib() {
        assert_eq!(hex(&[b"abc"]), "ba80a53f981c4d0d6a2797b69f12f6e94c212f14685ac4b74b12bb6fdbffa2d17d87c5392aab792dc252d5de4533cc9518d38aa8dbf1925ab92386edd4009923");
        assert_eq!(hex(&[]), "786a02f742015903c6c6fd852552d272912f4740e15847618a86e217f71f5419d25e1031afee585313896444934eb04b903a685b1448b755d56f701afe9be2ce");
        let bytes: Vec<u8> = (0..1000u32).map(|i| (i * 7) as u8).collect();
        for (n, want) in [(127, "08b38d2c2a521e8a"), (128, "0be555525cf1e0b9"), (129, "31f95aa8eb1487ce"), (1000, "b49dc7bf928d7dee")] {
            assert_eq!(&hex(&[&bytes[..n]])[..16], want, "{n} bytes");
            assert_eq!(&hex(&bytes[..n].chunks(37).collect::<Vec<_>>())[..16], want, "{n} bytes in pieces");
        }
    }
}
