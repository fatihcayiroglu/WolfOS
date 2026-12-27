//! Reading PNG pictures of every kind (ADR-0456). `png_writer` writes them.
//!
//! A file is checked whole, every chunk's length and CRC, before a pixel is
//! read. The pixels then come row after row in memory the caller gives, so
//! a picture may be far larger than what is kept of it.

use super::deflate::{self, WINDOW};

/// The widest and tallest picture read.
pub const MAX_SIDE: u32 = 16_384;
pub const SIGNATURE: [u8; 8] = *b"\x89PNG\r\n\x1a\n";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// It doesn't start like a PNG file.
    NotPng,
    /// It is cut short, a check is wrong, or it doesn't agree with itself.
    Damaged,
    /// Too large, or with a part not known here that can't be left out.
    Unsupported,
    /// The caller's memory is too small.
    NoRoom,
    /// The caller wanted no more rows.
    Stopped,
}

/// One pixel: 0xAARRGGBB, not yet mixed with what is behind it.
fn pixel(alpha: u32, red: u32, green: u32, blue: u32) -> u32 {
    alpha << 24 | red << 16 | green << 8 | blue
}

/// A checked file.
#[derive(Clone, Copy, Debug)]
pub struct Picture<'a> {
    bytes: &'a [u8],
    pub width: u32,
    pub height: u32,
    depth: u8,
    colour: u8,
    interlaced: bool,
    palette: &'a [u8],
    /// tRNS: an opacity for each palette entry, or the one clear colour.
    clear: &'a [u8],
    /// Where the first IDAT chunk is.
    data: usize,
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*bytes.get(at..)?.first_chunk()?))
}

const fn crc_table() -> [u32; 256] {
    let mut table = [0; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ c >> 1 } else { c >> 1 };
            k += 1;
        }
        table[n] = c;
        n += 1;
    }
    table
}

static CRC: [u32; 256] = crc_table();

pub fn crc(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |c, &byte| CRC[((c ^ u32::from(byte)) & 0xff) as usize] ^ c >> 8)
}

/// Adler-32 over what comes in pieces.
pub struct Adler(u32, u32);

impl Adler {
    pub const NEW: Self = Self(1, 0);

    pub fn feed(&mut self, bytes: &[u8]) {
        // So many bytes can't overflow the sums.
        for part in bytes.chunks(5552) {
            for &byte in part {
                self.0 += u32::from(byte);
                self.1 += self.0;
            }
            (self.0, self.1) = (self.0 % 65521, self.1 % 65521);
        }
    }

    pub fn sum(&self) -> u32 {
        self.1 << 16 | self.0
    }
}

/// One chunk at `at`: its name, its bytes and where the next one is.
fn chunk(bytes: &[u8], at: usize) -> Option<(&[u8; 4], &[u8], usize)> {
    let length = word(bytes, at)? as usize;
    let name = bytes.get(at + 4..)?.first_chunk()?;
    let end = (at + 8).checked_add(length)?;
    let data = bytes.get(at + 8..end)?;
    (crc(&bytes[at + 4..end]) == word(bytes, end)?).then_some((name, data, end + 4))
}

/// The seven passes of an interlaced picture: first column and row, and
/// steps.
const PASSES: [(u32, u32, u32, u32); 7] =
    [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)];

impl<'a> Picture<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.first_chunk() != Some(&SIGNATURE) {
            return Err(Error::NotPng);
        }
        let mut next = 8;
        let mut read = || {
            let (name, data, end) = chunk(bytes, next).ok_or(Error::Damaged)?;
            let at = core::mem::replace(&mut next, end);
            Ok::<_, Error>((*name, data, at))
        };
        let (name, header, _) = read()?;
        let (Some(width), Some(height)) = (word(header, 0), word(header, 4)) else { return Err(Error::Damaged) };
        let &[depth, colour, 0, 0, interlace @ (0 | 1)] = header.get(8..).ok_or(Error::Damaged)? else {
            return Err(Error::Damaged);
        };
        let depths: &[u8] = match colour {
            0 => &[1, 2, 4, 8, 16],
            3 => &[1, 2, 4, 8],
            2 | 4 | 6 => &[8, 16],
            _ => &[],
        };
        if &name != b"IHDR" || !depths.contains(&depth) || width == 0 || height == 0 || width | height > i32::MAX as u32 {
            return Err(Error::Damaged);
        }
        if width > MAX_SIDE || height > MAX_SIDE {
            return Err(Error::Unsupported);
        }
        let mut picture = Self {
            bytes, width, height, depth, colour, interlaced: interlace == 1, palette: &[], clear: &[], data: 0,
        };
        // Whether the picture's data went on in the chunk before.
        let mut running = false;
        loop {
            let (name, data, at) = read()?;
            match &name {
                b"IEND" => break,
                b"IDAT" if picture.data == 0 => (picture.data, running) = (at, true),
                b"IDAT" if running => {}
                b"PLTE" if picture.data == 0 && picture.palette.is_empty() => {
                    if data.is_empty() || data.len() % 3 != 0 || data.len() > 768 || matches!(colour, 0 | 4) {
                        return Err(Error::Damaged);
                    }
                    picture.palette = data;
                }
                b"tRNS" if picture.data == 0 => {
                    let whole = match colour {
                        0 => data.len() == 2,
                        2 => data.len() == 6,
                        3 => data.len() <= picture.palette.len() / 3,
                        _ => false,
                    };
                    if !whole {
                        return Err(Error::Damaged);
                    }
                    picture.clear = data;
                }
                b"IHDR" | b"IDAT" | b"PLTE" | b"tRNS" => return Err(Error::Damaged),
                // A capital first letter: it can't be left out.
                [b'A'..=b'Z', ..] => return Err(Error::Unsupported),
                _ => {}
            }
            running &= &name == b"IDAT";
        }
        if picture.data == 0 || colour == 3 && picture.palette.is_empty() {
            return Err(Error::Damaged);
        }
        Ok(picture)
    }

    /// Bits of one pixel in the file.
    fn bits(&self) -> usize {
        let samples = [1, 0, 3, 1, 2, 0, 4][usize::from(self.colour)];
        samples * usize::from(self.depth)
    }

    fn row_bytes(&self, width: u32) -> usize {
        (width as usize * self.bits()).div_ceil(8)
    }

    /// The bytes [`Self::rows`] works in.
    pub fn work(&self) -> usize {
        2 * (1 + self.row_bytes(self.width))
    }

    /// The pixels [`Self::rows`] keeps: one row, or an interlaced picture
    /// whole.
    pub fn kept(&self) -> usize {
        self.width as usize * if self.interlaced { self.height as usize } else { 1 }
    }

    /// Give each row's pixels, from the top, to `each`, which says whether
    /// it wants more. A picture whose data is damaged gives its first rows.
    pub fn rows(
        &self, window: &mut [u8; WINDOW], work: &mut [u8], kept: &mut [u32], mut each: impl FnMut(u32, &[u32]) -> bool,
    ) -> Result<(), Error> {
        if work.len() < self.work() || kept.len() < self.kept() {
            return Err(Error::NoRoom);
        }
        let (mut above, mut line) = work.split_at_mut(self.work() / 2);
        above.fill(0);
        let mut adler = Adler::NEW;
        let whole = [(0, 0, 1, 1)];
        let mut passes = if self.interlaced { &PASSES[..] } else { &whole[..] }.iter();
        // The pass, its row, and the bytes of the row that are there.
        let mut pass = *self.pass(&mut passes).ok_or(Error::Damaged)?;
        let (mut row, mut have, mut done) = (0, 0, false);
        let mut fault = Error::Damaged;
        let mut source = Source { bytes: self.bytes, next: self.data, part: &[] };
        // zlib's header: deflate, no dictionary.
        let head = [source.next(), source.next()].map(|byte| u32::from(byte.unwrap_or(0)));
        if head[0] & 15 != 8 || head[0] >> 4 > 7 || (head[0] << 8 | head[1]) % 31 != 0 || head[1] & 32 != 0 {
            return Err(Error::Damaged);
        }
        let stream = deflate::inflate(&mut || source.next(), window, &mut |mut bytes| {
            adler.feed(bytes);
            while !bytes.is_empty() {
                if done {
                    // More than the picture has.
                    return false;
                }
                let length = 1 + self.row_bytes((self.width - pass.0).div_ceil(pass.2));
                let take = bytes.len().min(length - have);
                line[have..have + take].copy_from_slice(&bytes[..take]);
                (bytes, have) = (&bytes[take..], have + take);
                if have < length {
                    continue;
                }
                have = 0;
                if !unfilter(&above[1..length], &mut line[..length], self.bits().div_ceil(8)) {
                    return false;
                }
                let y = pass.1 + row * pass.3;
                let to = if self.interlaced { y as usize * self.width as usize } else { 0 };
                let places = kept[to..to + self.width as usize].iter_mut().skip(pass.0 as usize).step_by(pass.2 as usize);
                self.unpack(&line[1..length], places);
                if !self.interlaced && !each(y, &kept[..self.width as usize]) {
                    fault = Error::Stopped;
                    return false;
                }
                core::mem::swap(&mut above, &mut line);
                row += 1;
                if pass.1 + row * pass.3 >= self.height {
                    row = 0;
                    above.fill(0);
                    match self.pass(&mut passes) {
                        Some(&next) => pass = next,
                        None => done = true,
                    }
                }
            }
            true
        });
        if stream.is_err() || !done {
            return Err(fault);
        }
        let check = [(); 4].map(|()| source.next());
        if check != adler.sum().to_be_bytes().map(Some) {
            return Err(Error::Damaged);
        }
        if self.interlaced {
            for (y, pixels) in kept.chunks_exact(self.width as usize).take(self.height as usize).enumerate() {
                if !each(y as u32, pixels) {
                    return Err(Error::Stopped);
                }
            }
        }
        Ok(())
    }

    /// The next pass with any pixels.
    fn pass<'p>(&self, passes: &mut impl Iterator<Item = &'p (u32, u32, u32, u32)>) -> Option<&'p (u32, u32, u32, u32)> {
        passes.find(|pass| pass.0 < self.width && pass.1 < self.height)
    }

    /// A row's bytes as pixels, one for each of `places`.
    fn unpack<'p>(&self, line: &[u8], places: impl Iterator<Item = &'p mut u32>) {
        let deep = self.depth == 16;
        // The clear colour, as it stands in the file.
        let clear = |at: usize| self.clear.get(at..at + 2).map(|two| u16::from_be_bytes([two[0], two[1]]));
        let sample = |at: usize| match deep {
            true => u16::from_be_bytes([line[2 * at], line[2 * at + 1]]),
            false => line[at].into(),
        };
        let eight = |value: u16| u32::from(if deep { value >> 8 } else { value });
        for (n, place) in places.enumerate() {
            *place = match self.colour {
                0 | 3 => {
                    let depth = usize::from(self.depth);
                    let value = match depth {
                        16 | 8 => sample(n),
                        _ => u16::from(line[n * depth / 8]) >> (8 - depth - n * depth % 8) & ((1 << depth) - 1),
                    };
                    if self.colour == 3 {
                        // An entry past the palette is black.
                        let entry = self.palette.get(3 * usize::from(value)..).and_then(|rest| rest.first_chunk()).unwrap_or(&[0; 3]);
                        let alpha = self.clear.get(usize::from(value)).copied().unwrap_or(255);
                        pixel(alpha.into(), entry[0].into(), entry[1].into(), entry[2].into())
                    } else {
                        let grey = if depth >= 8 { eight(value) } else { u32::from(value) * 255 / ((1 << depth) - 1) };
                        pixel(if clear(0) == Some(value) { 0 } else { 255 }, grey, grey, grey)
                    }
                }
                4 => {
                    let grey = eight(sample(2 * n));
                    pixel(eight(sample(2 * n + 1)), grey, grey, grey)
                }
                2 => {
                    let rgb = [0, 1, 2].map(|k| sample(3 * n + k));
                    let hidden = !self.clear.is_empty() && [0, 1, 2].map(|k| clear(2 * k)) == rgb.map(Some);
                    pixel(if hidden { 0 } else { 255 }, eight(rgb[0]), eight(rgb[1]), eight(rgb[2]))
                }
                _ => {
                    let [r, g, b, a] = [0, 1, 2, 3].map(|k| eight(sample(4 * n + k)));
                    pixel(a, r, g, b)
                }
            };
        }
    }
}

/// The bytes of the IDAT chunks, one after the other.
struct Source<'a> {
    bytes: &'a [u8],
    next: usize,
    part: &'a [u8],
}

impl Source<'_> {
    fn next(&mut self) -> Option<u8> {
        while self.part.is_empty() {
            // Checked by `parse`; only their order matters here.
            let length = word(self.bytes, self.next)? as usize;
            if self.bytes.get(self.next + 4..self.next + 8)? != b"IDAT" {
                return None;
            }
            self.part = self.bytes.get(self.next + 8..self.next + 8 + length)?;
            self.next += length + 12;
        }
        let (&first, rest) = self.part.split_first()?;
        self.part = rest;
        Some(first)
    }
}

/// Undo a row's filter, which `line` begins with, from the row `above`.
/// `apart`: bytes from one pixel to the next.
fn unfilter(above: &[u8], line: &mut [u8], apart: usize) -> bool {
    let (kind, line) = (line[0], &mut line[1..]);
    for at in 0..line.len() {
        let left = if at >= apart { line[at - apart] } else { 0 };
        let up = above[at];
        let add = match kind {
            0 => return true,
            1 => left,
            2 => up,
            3 => (u16::midpoint(left.into(), up.into())) as u8,
            4 => {
                let corner = if at >= apart { above[at - apart] } else { 0 };
                let (a, b, c) = (i32::from(left), i32::from(up), i32::from(corner));
                let (pa, pb, pc) = ((b - c).abs(), (a - c).abs(), (a + b - 2 * c).abs());
                if pa <= pb && pa <= pc { left } else if pb <= pc { up } else { corner }
            }
            _ => return false,
        };
        line[at] = line[at].wrapping_add(add);
    }
    true
}

#[cfg(test)]
pub mod tests {
    use super::super::png_writer::{Packer, Work};
    use super::*;

    pub fn noise(seed: &mut u64) -> u32 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed >> 20) as u32
    }

    fn put(out: &mut Vec<u8>, name: &[u8; 4], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let from = out.len();
        out.extend(name);
        out.extend(data);
        out.extend(crc(&out[from..]).to_be_bytes());
    }

    fn header(width: u32, height: u32, depth: u8, colour: u8, interlaced: bool) -> Vec<u8> {
        let mut data = [width.to_be_bytes(), height.to_be_bytes()].concat();
        data.extend([depth, colour, 0, 0, interlaced.into()]);
        data
    }

    fn zlib(raw: &[u8]) -> Vec<u8> {
        let mut out = vec![0; 2 * raw.len() + 64];
        out[..2].copy_from_slice(&[0x78, 1]);
        let mut work = Box::new(Work::EMPTY);
        let mut packer = Packer::new(&mut work, &mut out, 2);
        assert!(packer.feed(raw));
        let (_, end) = packer.finish().unwrap();
        let mut adler = Adler::NEW;
        adler.feed(raw);
        out[end..end + 4].copy_from_slice(&adler.sum().to_be_bytes());
        out.truncate(end + 4);
        out
    }

    /// A file of these chunks between a header and the end, its data cut in
    /// pieces of `piece`.
    fn file(header: &[u8], before: &[(&[u8; 4], &[u8])], raw: &[u8], piece: usize) -> Vec<u8> {
        let mut out = SIGNATURE.to_vec();
        put(&mut out, b"IHDR", header);
        for (name, data) in before {
            put(&mut out, name, data);
        }
        for part in zlib(raw).chunks(piece) {
            put(&mut out, b"IDAT", part);
        }
        put(&mut out, b"IEND", b"");
        out
    }

    pub fn read(bytes: &[u8]) -> Result<Vec<u32>, Error> {
        let picture = Picture::parse(bytes)?;
        let mut out = Vec::new();
        let (mut work, mut kept) = (vec![1; picture.work()], vec![7; picture.kept()]);
        picture.rows(&mut [0; WINDOW], &mut work, &mut kept, |y, row| {
            assert_eq!((y as usize * row.len(), row.len()), (out.len(), picture.width as usize));
            out.extend_from_slice(row);
            true
        })?;
        Ok(out)
    }

    /// Rows of samples as a file has them: packed, filtered in turn by every
    /// filter there is, and pass by pass if interlaced.
    fn raw(samples: &[u16], width: u32, height: u32, per: usize, depth: usize, interlaced: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let apart = (per * depth).div_ceil(8);
        let mut kind = 0;
        for &(x0, y0, dx, dy) in if interlaced { &PASSES[..] } else { &[(0, 0, 1, 1)] } {
            if x0 >= width {
                continue;
            }
            let mut above = Vec::new();
            for y in (y0..height).step_by(dy as usize) {
                let mut bits = Vec::new();
                for x in (x0..width).step_by(dx as usize) {
                    for k in 0..per {
                        let sample = samples[(y * width + x) as usize * per + k];
                        bits.extend((0..depth).rev().map(|b| sample >> b & 1 != 0));
                    }
                }
                let line: Vec<u8> = bits.chunks(8).map(|bits| bits.iter().enumerate().fold(0, |v, (n, &b)| v | u8::from(b) << (7 - n))).collect();
                above.resize(line.len(), 0);
                kind = (kind + 1) % 5;
                out.push(kind);
                for at in 0..line.len() {
                    let (a, b, c) = if at < apart { (0, above[at], 0) } else { (line[at - apart], above[at], above[at - apart]) };
                    let p = i32::from(a) + i32::from(b) - i32::from(c);
                    let nearest = [a, b, c].into_iter().min_by_key(|&v| (p - i32::from(v)).abs()).unwrap();
                    let guess = [0, a, b, ((u16::from(a) + u16::from(b)) / 2) as u8, nearest][usize::from(kind)];
                    out.push(line[at].wrapping_sub(guess));
                }
                above = line;
            }
        }
        out
    }

    #[test]
    fn every_kind_of_pixel_is_read_plain_and_interlaced() {
        let mut seed = 0x1234_5678_9abc;
        for (colour, per, depths) in [(0u8, 1, &[1, 2, 4, 8, 16][..]), (2, 3, &[8, 16]), (3, 1, &[1, 2, 4, 8]), (4, 2, &[8, 16]), (6, 4, &[8, 16])] {
            for &depth in depths {
                for (width, height) in [(1, 1), (3, 2), (5, 9), (17, 13), (64, 11)] {
                    let most = ((1u32 << depth) - 1) as u16;
                    let samples: Vec<u16> = (0..width * height * per).map(|_| noise(&mut seed) as u16 & most).collect();
                    let palette: Vec<u8> = (0..3 * (1 << depth.min(8))).map(|n| (n * 37 + 11) as u8).collect();
                    let clear: Vec<u8> = match colour {
                        0 => samples[0].to_be_bytes().to_vec(),
                        2 => samples[..3].iter().flat_map(|s| s.to_be_bytes()).collect(),
                        3 => vec![0, 99],
                        _ => Vec::new(),
                    };
                    let mut extra: Vec<(&[u8; 4], &[u8])> = vec![(b"tEXt", b"left out")];
                    if colour == 3 { extra.push((b"PLTE", &palette)); }
                    if !clear.is_empty() { extra.push((b"tRNS", &clear)); }
                    let eight = |s: u16| u32::from(s) * 255 / u32::from(most);
                    let high = |s: u16| if depth == 16 { u32::from(s >> 8) } else { eight(s) };
                    let want: Vec<u32> = samples.chunks(per as usize).map(|s| match colour {
                        0 => pixel(if s[0] == samples[0] { 0 } else { 255 }, high(s[0]), high(s[0]), high(s[0])),
                        2 => pixel(if s == &samples[..3] { 0 } else { 255 }, high(s[0]), high(s[1]), high(s[2])),
                        3 => {
                            let at = usize::from(s[0]);
                            pixel([0, 99].get(at).copied().unwrap_or(255), palette[3 * at].into(), palette[3 * at + 1].into(), palette[3 * at + 2].into())
                        }
                        4 => pixel(high(s[1]), high(s[0]), high(s[0]), high(s[0])),
                        _ => pixel(high(s[3]), high(s[0]), high(s[1]), high(s[2])),
                    }).collect();
                    for interlaced in [false, true] {
                        let raw = raw(&samples, width, height, per as usize, depth, interlaced);
                        let bytes = file(&header(width, height, depth as u8, colour, interlaced), &extra, &raw, 50);
                        assert_eq!(read(&bytes).as_ref(), Ok(&want), "{colour} {depth} {width}x{height} {interlaced}");
                    }
                }
            }
        }
    }

    #[test]
    fn damaged_files_are_refused() {
        let raw = raw(&(0..75).map(|n| n * 3).collect::<Vec<_>>(), 5, 5, 3, 8, false);
        let good = file(&header(5, 5, 8, 2, false), &[], &raw, 20);
        assert!(read(&good).is_ok());
        for cut in 0..good.len() {
            assert!(Picture::parse(&good[..cut]).is_err(), "{cut}");
        }
        // Any changed byte is seen by a check.
        for at in 0..good.len() {
            let mut bad = good.clone();
            bad[at] ^= 0x10;
            assert!(read(&bad).is_err(), "{at}");
        }
        let refused = |header: &[u8], extra: &[(&[u8; 4], &[u8])], raw: &[u8]| read(&file(header, extra, raw, 999)).unwrap_err();
        for wrong in [header(0, 5, 8, 2, false), header(5, 0, 8, 2, false), header(5, 5, 4, 2, false), header(5, 5, 8, 5, false),
            header(u32::MAX, 5, 8, 2, false), header(5, 5, 8, 3, false)] {
            assert_eq!(refused(&wrong, &[], &raw), Error::Damaged);
        }
        assert_eq!(refused(&header(20_000, 5, 8, 2, false), &[], &raw), Error::Unsupported);
        assert_eq!(refused(&header(5, 5, 8, 2, false), &[(b"NEWd", b"")], &raw), Error::Unsupported);
        assert_eq!(refused(&header(5, 5, 8, 2, false), &[(b"PLTE", &[0; 4])], &raw), Error::Damaged);
        assert_eq!(refused(&header(5, 5, 8, 6, false), &[(b"tRNS", &[0; 2])], &raw), Error::Damaged);
        // A row too few, one too many, and no such filter.
        assert_eq!(refused(&header(5, 6, 8, 2, false), &[], &raw), Error::Damaged);
        assert_eq!(refused(&header(5, 4, 8, 2, false), &[], &raw), Error::Damaged);
        let mut odd = raw.clone();
        odd[0] = 5;
        assert_eq!(refused(&header(5, 5, 8, 2, false), &[], &odd), Error::Damaged);
        assert_eq!(read(b"BM and more").unwrap_err(), Error::NotPng);
        // Memory too small, and enough of it.
        let picture = Picture::parse(&good).unwrap();
        let (mut work, mut kept) = (vec![0; picture.work()], vec![0; picture.kept()]);
        assert_eq!(picture.rows(&mut [0; WINDOW], &mut work[1..], &mut kept, |_, _| true), Err(Error::NoRoom));
        assert_eq!(picture.rows(&mut [0; WINDOW], &mut work, &mut kept[1..], |_, _| true), Err(Error::NoRoom));
        assert_eq!(picture.rows(&mut [0; WINDOW], &mut work, &mut kept, |y, _| y < 2), Err(Error::Stopped));
    }

    #[test]
    fn random_changes_with_right_checks_never_panic() {
        let samples: Vec<u16> = (0..17 * 13).map(|n| n % 16).collect();
        let mut seed = 5;
        for n in 0..4000 {
            let interlaced = n % 2 == 0;
            let mut raw = raw(&samples, 17, 13, 1, 4, interlaced);
            let mut head = header(17, 13, 4, 3, interlaced);
            for _ in 0..3 {
                let at = noise(&mut seed) as usize % raw.len();
                raw[at] = noise(&mut seed) as u8;
            }
            if n % 5 == 0 {
                let at = noise(&mut seed) as usize % head.len();
                head[at] ^= 1 << (noise(&mut seed) % 5);
            }
            let bytes = file(&head, &[(b"PLTE", &[9; 30])], &raw, 1 + noise(&mut seed) as usize % 60);
            if let Ok(picture) = Picture::parse(&bytes) && picture.kept() < 1 << 20 {
                let _ = read(&bytes);
            }
        }
    }
}
