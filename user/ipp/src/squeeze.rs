//! Make bytes smaller as zlib does (RFC 1950, RFC 1951), with its fixed codes. Meant for
//! pictures of pages: long runs, and lines like the one above.

use alloc::vec::Vec;

/// How far back something may lie, and how much of it is named at once.
const FAR: usize = 32768;
const LONG: usize = 258;
const NEW: u32 = u32::MAX;

struct Bits<'a> {
    out: &'a mut Vec<u8>,
    held: u64,
    count: u32,
}
impl Bits<'_> {
    /// The lowest bit goes first.
    fn put(&mut self, bits: u32, count: u32) {
        self.held |= u64::from(bits) << self.count;
        self.count += count;
        while self.count >= 8 {
            self.out.push(self.held as u8);
            self.held >>= 8;
            self.count -= 8;
        }
    }
    /// Codes go the other way round.
    fn code(&mut self, code: u32, count: u32) {
        self.put(code.reverse_bits() >> (32 - count), count);
    }
    fn symbol(&mut self, symbol: u32) {
        match symbol {
            0..=143 => self.code(0x30 + symbol, 8),
            144..=255 => self.code(0x190 + symbol - 144, 9),
            256..=279 => self.code(symbol - 256, 7),
            _ => self.code(0xc0 + symbol - 280, 8),
        }
    }
    /// So many bytes as so far back.
    fn copy(&mut self, count: usize, back: usize) {
        let (long, far) = (count as u32 - 3, back as u32 - 1);
        if count == LONG {
            self.symbol(285);
        } else {
            let more = if long < 8 { 0 } else { long.ilog2() - 2 };
            self.symbol(257 + if more == 0 { long } else { 4 * more + (long >> more) });
            self.put(long & ((1 << more) - 1), more);
        }
        let more = if far < 4 { 0 } else { far.ilog2() - 1 };
        self.code(if more == 0 { far } else { 2 * more + (far >> more) }, 5);
        self.put(far & ((1 << more) - 1), more);
    }
}

/// Bytes that belong together, in lines of `line` bytes.
pub fn squeezed(bytes: &[u8], line: usize) -> Vec<u8> {
    let mut out = alloc::vec![0x78, 0x01];
    let mut bits = Bits { out: &mut out, held: 0, count: 0 };
    bits.put(0b011, 3);
    let mut seen = alloc::vec![NEW; 1 << 13];
    let mut at = 0;
    while at < bytes.len() {
        let rest = &bytes[at..];
        let mut best = (0, 0);
        if let Some(first) = rest.first_chunk::<4>() {
            let place = (u32::from_le_bytes(*first).wrapping_mul(0x9e37_79b1) >> 19) as usize;
            let last = core::mem::replace(&mut seen[place], at as u32);
            let known = if last == NEW { 0 } else { at - last as usize };
            for back in [1, line, known] {
                if (1..=FAR.min(at)).contains(&back) && best.0 < LONG {
                    let same = rest.iter().take(LONG).zip(&bytes[at - back..]).take_while(|(a, b)| a == b).count();
                    if same > best.0 {
                        best = (same, back);
                    }
                }
            }
        }
        // Three from far away would need more than they save.
        if best.0 > 3 {
            bits.copy(best.0, best.1);
            at += best.0;
        } else {
            bits.symbol(rest[0].into());
            at += 1;
        }
    }
    bits.symbol(256);
    bits.put(0, 7);
    let (mut a, mut b) = (1u32, 0u32);
    for part in bytes.chunks(5552) {
        for &byte in part {
            a += u32::from(byte);
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    out.extend_from_slice(&(b << 16 | a).to_be_bytes());
    out
}
