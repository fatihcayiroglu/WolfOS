//! Reads FLAC files (RFC 9639, ADR-0530): one or two channels of up to 24
//! bits, any block size. The file is in memory and a block is decoded at a
//! time into the caller's room. No allocation.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    NotFlac,
    Unsupported,
    Damaged,
}

/// A file's sound, and where it is read.
#[derive(Clone, Copy)]
pub struct Flac<'a> {
    bytes: &'a [u8],
    pub rate: u32,
    pub channels: u32,
    pub bits: u32,
    /// Samples a channel; 0 if the file does not say.
    pub total: u64,
    /// The most samples a channel in a block: the room `block` needs.
    pub longest: usize,
    first: usize,
    at: usize,
}

/// What a block says of itself.
struct Head {
    /// Its first sample.
    from: u64,
    len: usize,
    channels: u32,
    /// How the two channels are kept: 0 as they are, 1 left and side, 2 side
    /// and right, 3 middle and side.
    joined: u32,
    bits: u32,
    /// Where its data starts.
    data: usize,
}

impl<'a> Flac<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        let bytes = skip_tag(bytes);
        let mut at = 4;
        let mut own = None;
        if bytes.get(..4) != Some(b"fLaC") {
            return Err(Error::NotFlac);
        }
        loop {
            let head = bytes.get(at..at + 4).ok_or(Error::Damaged)?;
            let len = usize::from(head[1]) << 16 | usize::from(head[2]) << 8 | usize::from(head[3]);
            let body = bytes.get(at + 4..at + 4 + len).ok_or(Error::Damaged)?;
            if own.is_none() {
                if head[0] & 0x7f != 0 || len < 34 {
                    return Err(Error::Damaged);
                }
                own = Some(body);
            }
            at += 4 + len;
            if head[0] & 0x80 != 0 {
                break;
            }
        }
        let info = own.ok_or(Error::Damaged)?;
        let word = info[10..18].iter().fold(0u64, |word, &byte| word << 8 | u64::from(byte));
        let (rate, channels, bits) = ((word >> 44) as u32, (word >> 41 & 7) as u32 + 1, (word >> 36 & 31) as u32 + 1);
        let longest = usize::from(info[2]) << 8 | usize::from(info[3]);
        if rate == 0 || longest < 16 {
            return Err(Error::Damaged);
        }
        if channels > 2 || !(4..=24).contains(&bits) {
            return Err(Error::Unsupported);
        }
        Ok(Self { bytes, rate, channels, bits, total: word & ((1 << 36) - 1), longest, first: at, at })
    }

    /// Decode the next block into the start of the two rooms, `right` like
    /// `left` if there is one channel: how many samples, 0 at the end. What
    /// is damaged is left out.
    pub fn block(&mut self, left: &mut [i32], right: &mut [i32]) -> usize {
        while let Some((at, head)) = self.find(self.at) {
            if let Some((len, end)) = self.decode(at, &head, left, right) {
                self.at = end;
                return len;
            }
            self.at = at + 1;
        }
        self.at = self.bytes.len();
        0
    }

    /// Go to the block with sample `to`: the first sample that comes next.
    pub fn seek(&mut self, to: u64) -> u64 {
        // The blocks are found from the front, or from near the place: a file
        // is a few megabytes.
        let (mut at, mut best) = (self.first, None);
        while let Some((start, head)) = self.find(at) {
            if head.from > to {
                break;
            }
            best = Some((start, head.from));
            // At least a byte for each channel follows its head.
            at = head.data + 1;
        }
        let (start, from) = best.unwrap_or((self.first, 0));
        self.at = start;
        from
    }

    /// The next block's head from `at` on: one whose check is right and that
    /// has the file's form.
    fn find(&self, mut at: usize) -> Option<(usize, Head)> {
        loop {
            at += self.bytes.get(at..)?.windows(2).position(|two| two[0] == 0xff && two[1] & 0xfe == 0xf8)?;
            if let Some(head) = self.head(at) {
                return Some((at, head));
            }
            at += 1;
        }
    }

    fn head(&self, at: usize) -> Option<Head> {
        let bytes = self.bytes.get(at..)?;
        let &[_, kind, sizes, form, ..] = bytes else { return None };
        // The number, written like a letter of UTF-8.
        let first = *bytes.get(4)?;
        let more = match first.leading_ones() {
            0 => 0,
            ones @ 2..=7 => ones as usize - 1,
            _ => return None,
        };
        let mut number = u64::from(if more == 0 { first } else { first & (0x3f >> more) });
        for &byte in bytes.get(5..5 + more)? {
            if byte >> 6 != 2 {
                return None;
            }
            number = number << 6 | u64::from(byte & 0x3f);
        }
        let mut data = 5 + more;
        let mut take = |count: usize| {
            let value = bytes.get(data..data + count)?.iter().fold(0usize, |value, &byte| value << 8 | usize::from(byte));
            data += count;
            Some(value)
        };
        let len = match sizes >> 4 {
            1 => 192,
            n @ 2..=5 => 144 << n,
            6 => take(1)? + 1,
            7 => take(2)? + 1,
            n @ 8..=15 => 1 << n,
            _ => return None,
        };
        // The rate is the file's.
        match sizes & 15 {
            12 => drop(take(1)?),
            13 | 14 => drop(take(2)?),
            15 => return None,
            _ => {}
        }
        if form & 1 != 0 || crc8(&bytes[..data]) != *bytes.get(data)? || len > self.longest {
            return None;
        }
        let (channels, joined) = match form >> 4 {
            n @ 0..=1 => (u32::from(n) + 1, 0),
            n @ 8..=10 => (2, u32::from(n) - 7),
            _ => return None,
        };
        let bits = match form >> 1 & 7 {
            0 => self.bits,
            1 => 8,
            2 => 12,
            4 => 16,
            5 => 20,
            6 => 24,
            _ => return None,
        };
        let from = if kind & 1 != 0 { number } else { number * self.longest as u64 };
        (channels == self.channels && bits == self.bits).then_some(Head { from, len, channels, joined, bits, data: at + data + 1 })
    }

    fn decode(&self, at: usize, head: &Head, left: &mut [i32], right: &mut [i32]) -> Option<(usize, usize)> {
        let (left, right) = (left.get_mut(..head.len)?, right.get_mut(..head.len)?);
        let mut bits = Bits { bytes: self.bytes.get(head.data..)?, at: 0 };
        // A side is a bit longer.
        bits.channel(left, head.bits + u32::from(head.joined == 2))?;
        if head.channels == 2 {
            bits.channel(right, head.bits + u32::from(matches!(head.joined, 1 | 3)))?;
        } else {
            right.copy_from_slice(left);
        }
        let end = head.data + bits.at.div_ceil(8);
        let sum = self.bytes.get(end..end + 2)?;
        if crc16(&self.bytes[at..end]) != u16::from_be_bytes([sum[0], sum[1]]) {
            return None;
        }
        for (one, other) in left.iter_mut().zip(right) {
            match head.joined {
                1 => *other = *one - *other,
                2 => *one += *other,
                3 => {
                    let middle = *one << 1 | *other & 1;
                    (*one, *other) = ((middle + *other) >> 1, (middle - *other) >> 1);
                }
                _ => {}
            }
        }
        Some((head.len, end + 2))
    }
}

/// The file behind an ID3 tag, which some programs put before anything.
pub fn skip_tag(bytes: &[u8]) -> &[u8] {
    let Some(&[b'I', b'D', b'3', _, _, _, a, b, c, d]) = bytes.first_chunk::<10>() else { return bytes };
    let len = [a, b, c, d].iter().fold(0, |len, &byte| len << 7 | usize::from(byte & 0x7f));
    bytes.get(10 + len..).unwrap_or(&[])
}

struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    /// The next 32 bits, zeroes behind the end.
    fn look(&self) -> u32 {
        let from = self.at / 8;
        let word = match self.bytes.get(from..from + 8) {
            Some(bytes) => u64::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7]]),
            None => (0..8).fold(0, |word, n| word << 8 | u64::from(self.bytes.get(from + n).copied().unwrap_or(0))),
        };
        (word << (self.at % 8) >> 32) as u32
    }

    /// `count` bits, at most 32.
    fn take(&mut self, count: u32) -> Option<u32> {
        if self.at + count as usize > self.bytes.len() * 8 {
            return None;
        }
        let value = if count == 0 { 0 } else { self.look() >> (32 - count) };
        self.at += count as usize;
        Some(value)
    }

    fn signed(&mut self, count: u32) -> Option<i32> {
        let value = self.take(count)?;
        Some(if count == 0 { 0 } else { (value << (32 - count)) as i32 >> (32 - count) })
    }

    /// Zeroes up to the next one.
    fn zeroes(&mut self) -> Option<u32> {
        let mut count = 0;
        loop {
            let zeroes = self.look().leading_zeros();
            count += zeroes;
            self.at += zeroes as usize;
            if self.at >= self.bytes.len() * 8 {
                return None;
            }
            if zeroes < 32 {
                self.at += 1;
                return Some(count);
            }
        }
    }

    fn channel(&mut self, out: &mut [i32], bits: u32) -> Option<()> {
        let head = self.take(8)?;
        let wasted = if head & 1 != 0 { self.zeroes()? + 1 } else { 0 };
        let bits = bits.checked_sub(wasted).filter(|&bits| bits != 0)?;
        match head >> 1 {
            0 => out.fill(self.signed(bits)?),
            1 => {
                for value in out.iter_mut() {
                    *value = self.signed(bits)?;
                }
            }
            kind @ 8..=12 => {
                let order = kind as usize - 8;
                self.start(out, order, bits)?;
                self.rest(out, order)?;
                const FIXED: [&[i32]; 5] = [&[], &[1], &[2, -1], &[3, -3, 1], &[4, -6, 4, -1]];
                follow(out, FIXED[order], 0);
            }
            kind @ 32..=63 => {
                let order = kind as usize - 31;
                self.start(out, order, bits)?;
                let precision = self.take(4)? + 1;
                let shift = self.signed(5)?;
                if precision == 16 || shift < 0 {
                    return None;
                }
                let mut by = [0; 32];
                for value in &mut by[..order] {
                    *value = self.signed(precision)?;
                }
                self.rest(out, order)?;
                follow(out, &by[..order], shift as u32);
            }
            _ => return None,
        }
        if wasted != 0 {
            out.iter_mut().for_each(|value| *value <<= wasted);
        }
        Some(())
    }

    fn start(&mut self, out: &mut [i32], order: usize, bits: u32) -> Option<()> {
        for value in out.get_mut(..order)? {
            *value = self.signed(bits)?;
        }
        Some(())
    }

    /// What the samples from `order` on are away from what was expected.
    fn rest(&mut self, out: &mut [i32], order: usize) -> Option<()> {
        let width = match self.take(2)? {
            0 => 4,
            1 => 5,
            _ => return None,
        };
        let parts = 1usize << self.take(4)?;
        if !out.len().is_multiple_of(parts) || out.len() / parts < order {
            return None;
        }
        let long = out.len() / parts;
        for (n, part) in out.chunks_exact_mut(long).enumerate() {
            let part = if n == 0 { &mut part[order..] } else { part };
            let split = self.take(width)?;
            if split == (1 << width) - 1 {
                let bits = self.take(5)?;
                for value in part {
                    *value = self.signed(bits)?;
                }
                continue;
            }
            for value in part {
                let high = self.zeroes()?;
                let folded = high.checked_shl(split).filter(|&folded| folded >> split == high)? | self.take(split)?;
                *value = (folded >> 1) as i32 ^ -((folded & 1) as i32);
            }
        }
        Some(())
    }
}

/// Each sample is what is expected of those before it, and what is there now.
fn follow(out: &mut [i32], by: &[i32], shift: u32) {
    for at in by.len()..out.len() {
        let expected: i64 = by.iter().zip(out[..at].iter().rev()).map(|(&by, &value)| i64::from(by) * i64::from(value)).sum();
        out[at] = out[at].wrapping_add((expected >> shift) as i32);
    }
}

fn crc8(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |sum, &byte| (0..8).fold(sum ^ byte, |sum, _| sum << 1 ^ if sum & 0x80 != 0 { 7 } else { 0 }))
}

static CRC16: [u16; 256] = {
    let mut table = [0; 256];
    let mut n = 0;
    while n < 256 {
        let (mut sum, mut bit) = ((n as u16) << 8, 0);
        while bit < 8 {
            sum = sum << 1 ^ if sum & 0x8000 != 0 { 0x8005 } else { 0 };
            bit += 1;
        }
        table[n] = sum;
        n += 1;
    }
    table
};

fn crc16(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0, |sum, &byte| sum << 8 ^ CRC16[usize::from((sum >> 8) as u8 ^ byte)])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made by libFLAC (libsndfile 1.2.2) of `tune`: stereo, 16 bits, 44.1 kHz.
    const STEREO: &[u8] = include_bytes!("testdata/tune-16.flac");
    /// One channel of 24 bits at 96 kHz.
    const FINE: &[u8] = include_bytes!("testdata/tune-24.flac");

    /// Two voices in whole numbers, `scripts/build_sound_vectors.py`'s.
    pub fn tune(n: i64, right: bool) -> i32 {
        let saw = |period: i64| (n % period) * 16000 / period - 8000;
        (if right { saw(147) - saw(331) } else { saw(147) + saw(220) }) as i32
    }

    fn all(flac: &mut Flac<'_>) -> (Vec<i32>, Vec<i32>) {
        let (mut left, mut right) = (vec![0; flac.longest], vec![0; flac.longest]);
        let mut out = (Vec::new(), Vec::new());
        loop {
            match flac.block(&mut left, &mut right) {
                0 => return out,
                n => {
                    out.0.extend_from_slice(&left[..n]);
                    out.1.extend_from_slice(&right[..n]);
                }
            }
        }
    }

    #[test]
    fn every_sample_is_the_encoder_s() {
        let mut flac = Flac::parse(STEREO).unwrap();
        assert_eq!((flac.rate, flac.channels, flac.bits, flac.total), (44_100, 2, 16, 9000));
        let (left, right) = all(&mut flac);
        assert_eq!(left.len(), 9000);
        assert!((0..9000).all(|n| left[n] == tune(n as i64, false) && right[n] == tune(n as i64, true)));
        let mut flac = Flac::parse(FINE).unwrap();
        assert_eq!((flac.rate, flac.channels, flac.bits, flac.total), (96_000, 1, 24, 5000));
        let (left, right) = all(&mut flac);
        assert!(left == right && left.len() == 5000 && (0..5000).all(|n| left[n] == tune(n as i64, false) * 256 + n as i32 % 251));
    }

    #[test]
    fn a_place_is_found_again() {
        let mut flac = Flac::parse(STEREO).unwrap();
        for to in [8999, 0, 4096, 4095, 5000] {
            let from = flac.seek(to);
            let (left, _) = all(&mut flac);
            assert!(from <= to && from + left.len() as u64 == 9000 && left[0] == tune(from as i64, false));
            assert!(to - from < flac.longest as u64);
        }
    }

    #[test]
    fn what_is_damaged_is_left_out_and_nothing_breaks() {
        assert!(matches!(Flac::parse(b"RIFF"), Err(Error::NotFlac)));
        for end in 0..200 {
            let _ = Flac::parse(&STEREO[..end]).map(|mut flac| all(&mut flac));
        }
        let first = Flac::parse(STEREO).unwrap().first;
        let mut bytes = STEREO.to_vec();
        bytes[first + 300] ^= 4;
        let (left, _) = all(&mut Flac::parse(&bytes).unwrap());
        assert!(left.len() < 9000 && left.len() % 4096 == 9000 % 4096 && left[left.len() - 1] == tune(8999, false));
        let mut seed = 1u32;
        for _ in 0..600 {
            let mut bytes = STEREO.to_vec();
            for _ in 0..8 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = seed as usize >> 8;
                let len = bytes.len();
                bytes[4 + at % (len - 4)] = seed as u8;
            }
            if let Ok(mut flac) = Flac::parse(&bytes) {
                flac.longest = flac.longest.min(8192);
                assert!(all(&mut flac).0.len() < 1 << 20);
                flac.seek(5000);
            }
        }
        // A tag before it is passed over.
        let tagged = [&b"ID3\x04\0\0\0\0\x01\x02"[..], &[7; 130], STEREO].concat();
        assert_eq!(all(&mut Flac::parse(&tagged).unwrap()).0.len(), 9000);
    }
}
