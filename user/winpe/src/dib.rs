//! Pictures as Windows' files and programs have them: device-independent
//! bitmaps of 1 to 32 bits to a pixel, from the bottom or the top, with colours
//! in a table or in the pixels.

use alloc::vec::Vec;

use crate::draw::{Picture, Pixels};

/// How a bitmap lies in memory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    pub width: i32,
    pub height: i32,
    pub bits: u32,
    pub bottom_up: bool,
    /// Bytes from one row to the next.
    pub stride: usize,
    /// Where red, green and blue are in a pixel of 16 or 32 bits.
    pub masks: [u32; 3],
    /// Colours, 0x00RRGGBB, for up to 8 bits.
    pub colours: Vec<u32>,
    /// BI_RLE8 or BI_RLE4.
    pub packed: bool,
    /// Where the pixels are after the header of a packed bitmap.
    pub pixels: usize,
}

fn word(from: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(from.get(at..at + 4)?.try_into().ok()?))
}
fn half(from: &[u8], at: usize) -> Option<u32> {
    Some(u16::from_le_bytes(from.get(at..at + 2)?.try_into().ok()?).into())
}

/// Bytes a row of so many pixels takes, up to a whole number of words.
pub fn stride(width: i32, bits: u32) -> usize {
    (width.unsigned_abs() as usize * bits as usize).div_ceil(32) * 4
}

/// How many bytes a BITMAPINFO has before its pixels, from its first 40.
pub fn header_bytes(from: &[u8]) -> Option<usize> {
    let size = word(from, 0)? as usize;
    if size == 12 {
        let bits = half(from, 10)?;
        return Some(12 + if bits <= 8 { 3 << bits } else { 0 });
    }
    let (bits, compression, used) = (half(from, 14)?, word(from, 16)?, word(from, 32)?);
    let masks = if compression == 3 && size == 40 { 12 } else { 0 };
    let most = if bits <= 8 { 1 << bits } else { 0 };
    let colours = if used == 0 || used > 256 { most } else { used };
    (size >= 40 && size <= 1024).then_some(size + masks + 4 * colours as usize)
}

impl Layout {
    /// From a BITMAPINFO or BITMAPCOREINFO and what follows it. `numbers`: the
    /// table has numbers of `palette`, not colours.
    pub fn read(from: &[u8], numbers: Option<&[u32]>) -> Option<Self> {
        let size = word(from, 0)? as usize;
        let core = size == 12;
        let (width, height, bits, compression) = if core {
            (half(from, 4)? as i32, half(from, 6)? as i32, half(from, 10)?, 0)
        } else {
            (word(from, 4)? as i32, word(from, 8)? as i32, half(from, 14)?, word(from, 16)?)
        };
        if width <= 0 || width > 0x8000 || height == 0 || height.unsigned_abs() > 0x8000 || !matches!(bits, 1 | 4 | 8 | 16 | 24 | 32) {
            return None;
        }
        let packed = matches!((compression, bits), (1, 8) | (2, 4));
        if !packed && compression != 0 && !(compression == 3 && matches!(bits, 16 | 32)) {
            return None;
        }
        let masks = match (compression, bits) {
            (3, _) => [word(from, 40)?, word(from, 44)?, word(from, 48)?],
            (_, 16) => [0x7c00, 0x3e0, 0x1f],
            _ => [0xff_0000, 0xff00, 0xff],
        };
        let pixels = header_bytes(from)?;
        let table = if core { size } else { size + if compression == 3 && size == 40 { 12 } else { 0 } };
        let mut colours = Vec::new();
        if bits <= 8 {
            colours = match numbers {
                Some(palette) => (0..1usize << bits).map_while(|n| Some(palette.get(half(from, table + 2 * n)? as usize).copied().unwrap_or(0))).collect(),
                None if core => from.get(table..pixels)?.chunks_exact(3).map(|c| u32::from_le_bytes([c[0], c[1], c[2], 0])).collect(),
                None => from.get(table..pixels)?.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], 0])).collect(),
            };
            colours.resize(1 << bits, 0);
        }
        let pixels = if numbers.is_some() && bits <= 8 { table + 2 * ((pixels - table) / 4) } else { pixels };
        Some(Self {
            width,
            height: height.abs(),
            bits,
            bottom_up: height > 0,
            stride: stride(width, bits),
            masks,
            colours,
            packed,
            pixels,
        })
    }

    /// Bytes of all rows.
    pub fn bytes(&self) -> usize {
        self.stride * self.height as usize
    }

    /// The offset of a row, counted from the top.
    pub fn row(&self, y: i32) -> usize {
        (if self.bottom_up { self.height - 1 - y } else { y }) as usize * self.stride
    }

    /// The colour of pixel `x` of a row.
    pub fn get(&self, row: &[u8], x: i32) -> u32 {
        let x = x as usize;
        match self.bits {
            1 => self.colour(row[x / 8] >> (7 - x % 8) & 1),
            4 => self.colour(row[x / 2] >> (if x.is_multiple_of(2) { 4 } else { 0 }) & 15),
            8 => self.colour(row[x]),
            16 => self.parts(u16::from_le_bytes([row[2 * x], row[2 * x + 1]]).into()),
            24 => u32::from_le_bytes([row[3 * x], row[3 * x + 1], row[3 * x + 2], 0]),
            _ => {
                let pixel = u32::from_le_bytes([row[4 * x], row[4 * x + 1], row[4 * x + 2], row[4 * x + 3]]);
                if self.masks == [0xff_0000, 0xff00, 0xff] { pixel } else { self.parts(pixel) }
            }
        }
    }
    fn colour(&self, number: u8) -> u32 {
        self.colours.get(usize::from(number)).copied().unwrap_or(0)
    }
    /// A pixel's colour by its masks.
    fn parts(&self, pixel: u32) -> u32 {
        self.masks.iter().fold(0, |colour, &mask| {
            let most = (mask >> mask.trailing_zeros().min(31)).max(1);
            let part = (pixel & mask) >> mask.trailing_zeros().min(31);
            colour << 8 | (u64::from(part) * 255 / u64::from(most)) as u32
        })
    }

    pub fn set(&self, row: &mut [u8], x: i32, colour: u32) {
        let at = x as usize;
        match self.bits {
            1 => {
                let bit = 0x80 >> (at % 8);
                row[at / 8] = if self.nearest(colour) != 0 { row[at / 8] | bit } else { row[at / 8] & !bit };
            }
            4 => {
                let (keep, shift) = if at.is_multiple_of(2) { (0x0f, 4) } else { (0xf0, 0) };
                row[at / 2] = row[at / 2] & keep | self.nearest(colour) << shift;
            }
            8 => row[at] = self.nearest(colour),
            16 => row[2 * at..2 * at + 2].copy_from_slice(&(self.packed_pixel(colour) as u16).to_le_bytes()),
            24 => row[3 * at..3 * at + 3].copy_from_slice(&colour.to_le_bytes()[..3]),
            _ => {
                let pixel = if self.masks == [0xff_0000, 0xff00, 0xff] { colour } else { self.packed_pixel(colour) };
                row[4 * at..4 * at + 4].copy_from_slice(&pixel.to_le_bytes());
            }
        }
    }
    fn packed_pixel(&self, colour: u32) -> u32 {
        self.masks.iter().zip([16, 8, 0]).fold(0, |pixel, (&mask, shift)| {
            let most = u64::from(mask >> mask.trailing_zeros().min(31));
            let part = u64::from(colour >> shift & 0xff) * most / 255;
            pixel | (part as u32) << mask.trailing_zeros().min(31)
        })
    }
    /// The number of the colour most like this one.
    pub fn nearest(&self, colour: u32) -> u8 {
        let far = |c: u32| -> u32 {
            [0, 8, 16].iter().map(|&s| (c >> s & 0xff).abs_diff(colour >> s & 0xff).pow(2)).sum()
        };
        let colour = colour & 0xff_ffff;
        if let Some(n) = self.colours.iter().position(|&c| c == colour) {
            return n as u8;
        }
        (0..self.colours.len()).min_by_key(|&n| far(self.colours[n])).unwrap_or(0) as u8
    }

    /// The whole picture; what is missing of it stays black.
    pub fn picture(&self, from: &[u8]) -> Option<Picture> {
        let mut picture = Picture::new(self.width, self.height)?;
        if self.packed {
            self.unpack(from, &mut picture);
            return Some(picture);
        }
        for y in 0..self.height {
            if let Some(row) = from.get(self.row(y)..).and_then(|rest| rest.get(..self.stride)) {
                (0..self.width).for_each(|x| picture.set(x, y, self.get(row, x)));
            }
        }
        Some(picture)
    }

    /// Runs of pixels, one after the other from the bottom.
    fn unpack(&self, from: &[u8], picture: &mut Picture) {
        let (mut x, mut y) = (0, 0);
        let mut put = |x: i32, y: i32, number: u8| {
            if x < self.width && y < self.height {
                picture.set(x, self.height - 1 - y, self.colour(number));
            }
        };
        let both = |byte: u8, n: usize| if self.bits == 8 { byte } else if n.is_multiple_of(2) { byte >> 4 } else { byte & 15 };
        let mut at = 0;
        while let Some(&[count, what]) = from.get(at..at + 2) {
            at += 2;
            match (count, what) {
                (0, 0) => (x, y) = (0, y + 1),
                (0, 1) => return,
                (0, 2) => {
                    let Some(&[right, up]) = from.get(at..at + 2) else { return };
                    (x, y) = (x + i32::from(right), y + i32::from(up));
                    at += 2;
                }
                (0, count) => {
                    let bytes = if self.bits == 8 { usize::from(count) } else { usize::from(count).div_ceil(2) };
                    let Some(all) = from.get(at..at + bytes) else { return };
                    for n in 0..usize::from(count) {
                        put(x, y, both(all[if self.bits == 8 { n } else { n / 2 }], n));
                        x += 1;
                    }
                    at += bytes.next_multiple_of(2);
                }
                (count, what) => {
                    for n in 0..usize::from(count) {
                        put(x, y, both(what, n));
                        x += 1;
                    }
                }
            }
        }
    }
}

/// An icon or cursor of a resource: its picture, with what is seen of each
/// pixel in the highest byte, and the pixels it inverts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sign {
    pub picture: Picture,
    /// Seen through, where the mask says so.
    pub inverts: Vec<bool>,
}

/// From an RT_ICON's bytes, or an RT_CURSOR's after its two numbers. A PNG is
/// the caller's to read.
pub fn sign(from: &[u8]) -> Option<Sign> {
    let mut layout = Layout::read(from, None)?;
    // The mask is counted as the picture's lower half.
    layout.height /= 2;
    let body = from.get(layout.pixels..)?;
    let mut picture = layout.picture(body)?;
    let mask = Layout { bits: 1, stride: stride(layout.width, 1), colours: alloc::vec![0, 1], ..layout.clone() };
    let mask = mask.picture(body.get(layout.bytes()..).unwrap_or(&[]))?;
    let alpha = layout.bits == 32 && picture.pixels.iter().any(|p| p >> 24 != 0);
    let mut inverts = Vec::with_capacity(picture.pixels.len());
    for (pixel, &hidden) in picture.pixels.iter_mut().zip(&mask.pixels) {
        inverts.push(!alpha && hidden != 0 && *pixel & 0xff_ffff != 0);
        if !alpha {
            *pixel = *pixel & 0xff_ffff | if hidden != 0 { 0 } else { 0xff00_0000 };
        }
    }
    Some(Sign { picture, inverts })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;

    fn header(width: i32, height: i32, bits: u16, compression: u32, rest: &[u32]) -> Vec<u8> {
        let mut all = vec![40u8, 0, 0, 0];
        all.extend(width.to_le_bytes());
        all.extend(height.to_le_bytes());
        all.extend([1, 0]);
        all.extend(bits.to_le_bytes());
        all.extend(compression.to_le_bytes());
        all.extend([0; 12]);
        all.extend((if bits <= 8 { rest.len() as u32 } else { 0 }).to_le_bytes());
        all.extend([0; 4]);
        rest.iter().for_each(|w| all.extend(w.to_le_bytes()));
        all
    }

    #[test]
    fn every_depth_goes_in_and_out() {
        for (bits, compression, rest) in [
            (1, 0, vec![0, 0xff_ffff]), (4, 0, vec![0, 0xff_0000, 0xff00, 0xff]), (8, 0, vec![0, 0xff_0000, 0xff00, 0xff, 0xff_ffff]),
            (16, 0, vec![]), (16, 3, vec![0xf800, 0x7e0, 0x1f]), (24, 0, vec![]), (32, 0, vec![]), (32, 3, vec![0xff, 0xff00, 0xff_0000]),
        ] {
            for height in [3, -3] {
                let from = header(5, height, bits, compression, &rest);
                let layout = Layout::read(&from, None).unwrap();
                assert_eq!((layout.pixels, layout.height, layout.bottom_up), (from.len(), 3, height > 0));
                let mut bytes = vec![0; layout.bytes()];
                let colours: &[u32] = if bits == 1 { &[0xff_ffff, 0] } else { &[0xff_0000, 0xff00, 0xff] };
                for y in 0..3 {
                    let row = layout.row(y);
                    for x in 0..5 {
                        layout.set(&mut bytes[row..][..layout.stride], x, colours[(x + y) as usize % colours.len()]);
                    }
                }
                let picture = layout.picture(&bytes).unwrap();
                for y in 0..3 {
                    for x in 0..5 {
                        assert_eq!(picture.get(x, y), colours[(x + y) as usize % colours.len()], "{bits} bits, {x} {y}");
                    }
                }
                let first = &bytes[if height > 0 { layout.stride * 2 } else { 0 }..];
                assert!(first[..4].iter().any(|&b| b != 0), "the top row is where the height says");
            }
        }
    }

    #[test]
    fn runs_are_unpacked() {
        let from = header(6, 2, 8, 1, &[0, 1, 2, 3]);
        let layout = Layout::read(&from, None).unwrap();
        // Three of 1, three as they are; next row; one right; two of 3; end.
        let picture = layout.picture(&[3, 1, 0, 3, 2, 3, 1, 0, 0, 0, 0, 2, 1, 0, 2, 3, 0, 1, 9, 9]).unwrap();
        assert_eq!(picture.pixels, [0, 3, 3, 0, 0, 0, 1, 1, 1, 2, 3, 1]);
        let from = header(4, 1, 4, 2, &[0, 1, 2, 3]);
        assert_eq!(Layout::read(&from, None).unwrap().picture(&[4, 0x12, 0, 1]).unwrap().pixels, [1, 2, 1, 2]);
        // Cut off anywhere, it is only shorter.
        assert!(layout.picture(&[3, 1, 0, 9, 2]).is_some());
    }

    #[test]
    fn a_sign_has_a_mask() {
        let mut from = header(2, 4, 8, 0, &[0, 0xff]);
        // Two rows of colours from the bottom, then two of the mask.
        from.extend([1, 1, 0, 0, 1, 0, 0, 0]);
        from.extend([0b0100_0000, 0, 0, 0, 0b1100_0000, 0, 0, 0]);
        let sign = sign(&from).unwrap();
        assert_eq!(sign.picture.pixels, [0xff, 0, 0xff00_00ff, 0xff]);
        assert_eq!(sign.inverts, [true, false, false, true]);
    }

    #[test]
    fn what_is_no_bitmap_is_none() {
        assert!(Layout::read(&header(0, 1, 8, 0, &[]), None).is_none());
        assert!(Layout::read(&header(4, 1, 7, 0, &[]), None).is_none());
        assert!(Layout::read(&header(4, 1, 24, 4, &[]), None).is_none(), "a JPEG");
        assert!(Layout::read(&header(4, 1, 8, 0, &[1, 2])[..42], None).is_none());
        assert!(Layout::read(b"BM", None).is_none());
    }
}
