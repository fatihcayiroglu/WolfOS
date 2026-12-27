//! Writing 24-bit PNG pictures without memory of its own (ADR-0456).
//!
//! [`Packer`] looks for repeats in the last 32 KiB and writes them with
//! DEFLATE's fixed codes: a desktop is mostly repeats, in a row and, as each
//! row is written as its difference from the one above, downwards.

use super::deflate::{DISTANCES, LENGTHS, WINDOW};
use super::png::{Adler, SIGNATURE, crc};

/// The shortest and longest repeat written.
const LEAST: usize = 4;
const MOST: usize = 258;
const HISTORY: usize = 3 * WINDOW;
const HASHES: usize = 1 << 14;

/// What [`Packer`] works in: all zero to begin with.
pub struct Work {
    history: [u8; HISTORY],
    /// Where four bytes with this hash were last, plus one.
    seen: [u32; HASHES],
}

impl Work {
    pub const EMPTY: Self = Self { history: [0; HISTORY], seen: [0; HASHES] };
}

/// Packs bytes into one block of `out`.
pub struct Packer<'a> {
    work: &'a mut Work,
    out: &'a mut [u8],
    len: usize,
    /// Bits not yet a byte.
    held: u64,
    count: u32,
    /// The history's bytes and how many of them are written.
    end: usize,
    at: usize,
    full: bool,
}

impl<'a> Packer<'a> {
    /// Into `out` from `len` on.
    pub fn new(work: &'a mut Work, out: &'a mut [u8], len: usize) -> Self {
        work.seen.fill(0);
        let mut packer = Self { work, out, len, held: 0, count: 0, end: 0, at: 0, full: false };
        // The last block, with the fixed codes.
        packer.bits(0b011, 3);
        packer
    }

    fn bits(&mut self, value: u32, count: u32) {
        self.held |= u64::from(value) << self.count;
        self.count += count;
        while self.count >= 8 {
            match self.out.get_mut(self.len) {
                Some(byte) => *byte = self.held as u8,
                None => self.full = true,
            }
            self.len += usize::from(!self.full);
            self.held >>= 8;
            self.count -= 8;
        }
    }

    /// A Huffman code goes out from its highest bit.
    fn code(&mut self, code: u32, count: u32) {
        self.bits(code.reverse_bits() >> (32 - count), count);
    }

    fn literal(&mut self, symbol: u32) {
        match symbol {
            0..144 => self.code(0x30 + symbol, 8),
            144..256 => self.code(0x190 + symbol - 144, 9),
            256..280 => self.code(symbol - 256, 7),
            _ => self.code(0xc0 + symbol - 280, 8),
        }
    }

    fn repeat(&mut self, length: usize, distance: usize) {
        let find = |table: &[(u8, u16)], value: usize| table.partition_point(|&(_, base)| usize::from(base) <= value) - 1;
        let at = find(&LENGTHS, length);
        self.literal(257 + at as u32);
        self.bits((length - usize::from(LENGTHS[at].1)) as u32, LENGTHS[at].0.into());
        let at = find(&DISTANCES, distance);
        self.code(at as u32, 5);
        self.bits((distance - usize::from(DISTANCES[at].1)) as u32, DISTANCES[at].0.into());
    }

    /// Pack `bytes`. False once `out` is full; the rest is then lost.
    pub fn feed(&mut self, mut bytes: &[u8]) -> bool {
        while !bytes.is_empty() && !self.full {
            let take = bytes.len().min(HISTORY - self.end);
            self.work.history[self.end..self.end + take].copy_from_slice(&bytes[..take]);
            self.end += take;
            bytes = &bytes[take..];
            self.pack(MOST);
            if self.end == HISTORY && !self.full {
                // Keep a window before what is still to be written.
                let from = self.at - WINDOW;
                self.work.history.copy_within(from.., 0);
                (self.at, self.end) = (WINDOW, self.end - from);
                for seen in &mut self.work.seen {
                    *seen = seen.saturating_sub(from as u32);
                }
            }
        }
        !self.full
    }

    /// Note the four bytes at `at`, and where they were before, plus one: 0
    /// for never. None at the end.
    fn note(&mut self, at: usize) -> Option<usize> {
        let four = self.work.history[at..self.end].first_chunk::<LEAST>()?;
        let hash = (u32::from_le_bytes(*four).wrapping_mul(0x9e37_79b1) >> 18) as usize;
        Some(core::mem::replace(&mut self.work.seen[hash], at as u32 + 1) as usize)
    }

    /// Write what has at least `ahead` bytes after it.
    fn pack(&mut self, ahead: usize) {
        while self.at + ahead < self.end && !self.full {
            let (at, end) = (self.at, self.end);
            let mut length = 0;
            let mut distance = 0;
            if let Some(seen) = self.note(at) {
                if seen > 0 && at + 1 - seen <= WINDOW {
                    distance = at + 1 - seen;
                    length = same(&self.work.history[..end], at - distance, at);
                }
            }
            if length >= LEAST {
                self.repeat(length, distance);
                self.at += length;
                // What goes on repeating is then found right behind.
                self.note(self.at - 1);
            } else {
                self.literal(self.work.history[at].into());
                self.at += 1;
            }
        }
    }

    /// Write the rest: `out` and where the stream ends in it, or none if it
    /// is full.
    pub fn finish(mut self) -> Option<(&'a mut [u8], usize)> {
        while self.at < self.end && !self.full {
            self.pack(0);
        }
        self.literal(256);
        self.bits(0, 7);
        (!self.full).then_some((self.out, self.len))
    }
}

/// How many bytes from `at` are the same as from `before`, up to `MOST`.
fn same(bytes: &[u8], before: usize, at: usize) -> usize {
    let most = MOST.min(bytes.len() - at);
    let mut length = 0;
    while length + 8 <= most && bytes[before + length..][..8] == bytes[at + length..][..8] {
        length += 8;
    }
    while length < most && bytes[before + length] == bytes[at + length] {
        length += 1;
    }
    length
}

/// Writes a picture of opaque pixels into one file.
pub struct Writer<'a> {
    packer: Packer<'a>,
    /// The row before, for what stays the same downwards.
    above: &'a mut [u8],
    width: usize,
    /// Rows still to come.
    left: u32,
    adler: Adler,
}

/// Where the one IDAT chunk's data starts.
const DATA: usize = 8 + 25 + 8;

impl<'a> Writer<'a> {
    /// `above` is room for three bytes a pixel of one row. None if the
    /// picture or the room is too small.
    pub fn new(width: u32, height: u32, work: &'a mut Work, above: &'a mut [u8], out: &'a mut [u8]) -> Option<Self> {
        let above = above.get_mut(..3 * width as usize)?;
        if width == 0 || height == 0 || out.len() < DATA + 2 {
            return None;
        }
        above.fill(0);
        out[..8].copy_from_slice(&SIGNATURE);
        out[8..12].copy_from_slice(&13u32.to_be_bytes());
        out[12..16].copy_from_slice(b"IHDR");
        out[16..20].copy_from_slice(&width.to_be_bytes());
        out[20..24].copy_from_slice(&height.to_be_bytes());
        out[24..29].copy_from_slice(&[8, 2, 0, 0, 0]);
        let check = crc(&out[12..29]);
        out[29..33].copy_from_slice(&check.to_be_bytes());
        out[37..41].copy_from_slice(b"IDAT");
        out[41..43].copy_from_slice(&[0x78, 0x01]);
        Some(Self { packer: Packer::new(work, out, DATA + 2), above, width: width as usize, left: height, adler: Adler::NEW })
    }

    /// Add the next row. False if it is too short or one too many, or the
    /// file is full.
    pub fn row(&mut self, pixels: &[u32]) -> bool {
        let Some(pixels) = pixels.get(..self.width) else { return false };
        let Some(left) = self.left.checked_sub(1) else { return false };
        self.left = left;
        // Each byte as its difference from the one above.
        self.put(&[2]);
        for (pixels, above) in pixels.chunks(256).zip(self.above.chunks_mut(3 * 256)) {
            let mut line = [0; 3 * 256];
            for ((pixel, above), out) in pixels.iter().zip(above.chunks_exact_mut(3)).zip(line.chunks_exact_mut(3)) {
                let [b, g, r, _] = pixel.to_le_bytes();
                for ((above, now), out) in above.iter_mut().zip([r, g, b]).zip(out) {
                    *out = now.wrapping_sub(core::mem::replace(above, now));
                }
            }
            self.adler.feed(&line[..3 * pixels.len()]);
            if !self.packer.feed(&line[..3 * pixels.len()]) {
                return false;
            }
        }
        true
    }

    fn put(&mut self, bytes: &[u8]) {
        self.adler.feed(bytes);
        self.packer.feed(bytes);
    }

    /// End the file after its last row: its length, or none if it is full
    /// or rows are missing.
    pub fn finish(self) -> Option<usize> {
        if self.left != 0 {
            return None;
        }
        let sum = self.adler.sum();
        let (out, end) = self.packer.finish()?;
        let mut at = end;
        let mut put = |bytes: &[u8]| {
            out.get_mut(at..at + bytes.len())?.copy_from_slice(bytes);
            at += bytes.len();
            Some(())
        };
        put(&sum.to_be_bytes())?;
        put(&[0; 4])?;
        put(&[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82])?;
        out[33..37].copy_from_slice(&((end + 4 - DATA) as u32).to_be_bytes());
        let check = crc(&out[37..end + 4]);
        out[end + 4..end + 8].copy_from_slice(&check.to_be_bytes());
        Some(at)
    }
}

#[cfg(test)]
mod tests {
    use super::super::png::tests::{noise, read};
    use super::*;

    #[test]
    fn a_written_picture_reads_back() {
        let mut seed = 99;
        for (width, height) in [(1u32, 1u32), (300, 7), (1000, 90)] {
            let pixels: Vec<u32> = (0..width * height)
                .map(|n| 0xff00_0000 | if n / width % 9 < 6 { (n % width) / 40 * 0x0a_1b2c } else { noise(&mut seed) & 0xff_ffff }).collect();
            let mut out = vec![0; 400_000];
            let (mut work, mut above) = (Box::new(Work::EMPTY), vec![0; 3 * width as usize]);
            let mut write = |out: &mut [u8], pixels: &[u32]| {
                let mut writer = Writer::new(width, height, &mut work, &mut above, out)?;
                pixels.chunks(width as usize).all(|row| writer.row(row)).then(|| writer.finish())?
            };
            let len = write(&mut out, &pixels).unwrap();
            assert_eq!(read(&out[..len]).unwrap(), pixels);
            // A file without room for its last byte is not one.
            for short in [len - 1, len / 2, 50, 20] {
                assert_eq!(write(&mut out[..short], &pixels), None, "{short}");
            }
            assert_eq!(write(&mut out, &pixels[1..]), None);
        }
    }
}
