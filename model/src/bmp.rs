//! Reading BMP pictures (ADR-0444): uncompressed, with 8 (palette), 16, 24
//! or 32 bits to a pixel. A file that is cut short or whose header makes
//! no sense is refused before a pixel is read, so [`Picture::pixel`] needs
//! no more checks. `user/apps/view.rs` includes this file.

/// The widest and tallest picture read.
pub const MAX_SIDE: u32 = 16_384;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// It doesn't start like a BMP file.
    NotBmp,
    /// Its header or its pixels are cut short, or don't agree.
    Damaged,
    /// Compressed, or a kind of pixel not read here.
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pixels {
    /// An index into a palette at this offset, of this many colours.
    Palette { at: usize, colours: usize },
    Rgb555,
    Rgb565,
    Bgr24,
    Bgr32,
}

/// A checked picture in `bytes`.
#[derive(Clone, Copy, Debug)]
pub struct Picture<'a> {
    bytes: &'a [u8],
    pub width: u32,
    pub height: u32,
    start: usize,
    pitch: usize,
    /// The first row in the file is the top one.
    down: bool,
    pixels: Pixels,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?)))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

impl<'a> Picture<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.get(..2) != Some(b"BM") {
            return Err(Error::NotBmp);
        }
        let word = |at| u32_at(bytes, at).ok_or(Error::Damaged);
        let half = |at| u16_at(bytes, at).ok_or(Error::Damaged);
        let (start, header) = (word(10)? as usize, word(14)? as usize);
        if header < 40 {
            return Err(Error::Unsupported);
        }
        let (width, height) = (word(18)?, word(22)? as i32);
        let (down, height) = (height < 0, height.unsigned_abs());
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE || half(26)? != 1 {
            return Err(Error::Damaged);
        }
        let (bits, compression) = (half(28)?, word(30)?);
        // Colour masks follow the first 40 bytes, in longer headers too.
        let masks = || Ok::<_, Error>([word(54)?, word(58)?, word(62)?]);
        let pixels = match (bits, compression) {
            (8, 0) => {
                let used = match word(46)? as usize {
                    0 => 256,
                    n => n,
                };
                let at = 14 + header;
                if used > 256 || at + 4 * used > start {
                    return Err(Error::Damaged);
                }
                Pixels::Palette { at, colours: used }
            }
            (16, 0) => Pixels::Rgb555,
            (16, 3) => match masks()? {
                [0xf800, 0x07e0, 0x001f] => Pixels::Rgb565,
                [0x7c00, 0x03e0, 0x001f] => Pixels::Rgb555,
                _ => return Err(Error::Unsupported),
            },
            (24, 0) => Pixels::Bgr24,
            (32, 0) => Pixels::Bgr32,
            (32, 3) if masks()? == [0x00ff_0000, 0x0000_ff00, 0x0000_00ff] => Pixels::Bgr32,
            _ => return Err(Error::Unsupported),
        };
        // Rows are padded to four bytes.
        let pitch = (width as usize * bits as usize).div_ceil(32) * 4;
        let end = pitch.checked_mul(height as usize).and_then(|n| n.checked_add(start));
        if start < 14 + header || end.is_none_or(|end| end > bytes.len()) {
            return Err(Error::Damaged);
        }
        Ok(Self { bytes, width, height, start, pitch, down, pixels })
    }

    /// The pixel at (`x`, `y`) from the top left, opaque 0xAARRGGBB; black
    /// outside the picture.
    pub fn pixel(&self, x: u32, y: u32) -> u32 {
        if x >= self.width || y >= self.height {
            return 0xff00_0000;
        }
        let row = if self.down { y } else { self.height - 1 - y } as usize;
        let (line, x) = (self.start + row * self.pitch, x as usize);
        let byte = |at: usize| u32::from(self.bytes[at]);
        let colour = |at: usize| byte(at) | byte(at + 1) << 8 | byte(at + 2) << 16;
        // Five and six bits spread over eight, so white stays white.
        let wide = |v: u32, bits: u32| v << (8 - bits) | v >> (2 * bits - 8);
        let rgb = match self.pixels {
            Pixels::Palette { at, colours } => match self.bytes[line + x] as usize {
                index if index < colours => colour(at + 4 * index),
                _ => 0,
            },
            Pixels::Rgb555 => {
                let v = byte(line + 2 * x) | byte(line + 2 * x + 1) << 8;
                wide(v >> 10 & 31, 5) << 16 | wide(v >> 5 & 31, 5) << 8 | wide(v & 31, 5)
            }
            Pixels::Rgb565 => {
                let v = byte(line + 2 * x) | byte(line + 2 * x + 1) << 8;
                wide(v >> 11, 5) << 16 | wide(v >> 5 & 63, 6) << 8 | wide(v & 31, 5)
            }
            Pixels::Bgr24 => colour(line + 3 * x),
            Pixels::Bgr32 => colour(line + 4 * x),
        };
        0xff00_0000 | rgb
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file with these header fields and `body` after a gap of `extra`
    /// bytes (masks or a palette).
    fn file(width: i32, height: i32, bits: u16, compression: u32, extra: &[u8], body: &[u8]) -> Vec<u8> {
        let mut out = b"BM".to_vec();
        out.extend([0; 8]);
        out.extend((54 + extra.len() as u32).to_le_bytes());
        out.extend(40u32.to_le_bytes());
        out.extend(width.to_le_bytes());
        out.extend(height.to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend(bits.to_le_bytes());
        out.extend(compression.to_le_bytes());
        out.extend([0; 12]);
        out.extend((if bits == 8 { extra.len() as u32 / 4 } else { 0 }).to_le_bytes());
        out.extend([0; 4]);
        out.extend(extra);
        out.extend(body);
        out
    }

    #[test]
    fn rows_run_up_or_down_and_are_padded() {
        // 1 x 2, 24 bits: one byte of padding to a row.
        let body = [1, 2, 3, 0, 4, 5, 6, 0];
        let up = file(1, 2, 24, 0, &[], &body);
        let picture = Picture::parse(&up).unwrap();
        assert_eq!((picture.width, picture.height), (1, 2));
        assert_eq!([picture.pixel(0, 0), picture.pixel(0, 1)], [0xff06_0504, 0xff03_0201]);
        let down = file(1, -2, 24, 0, &[], &body);
        let picture = Picture::parse(&down).unwrap();
        assert_eq!([picture.pixel(0, 0), picture.pixel(0, 1)], [0xff03_0201, 0xff06_0504]);
        assert_eq!(picture.pixel(1, 0), 0xff00_0000);
        assert_eq!(picture.pixel(0, 2), 0xff00_0000);
    }

    #[test]
    fn every_kind_of_pixel_is_read() {
        let mask = |m: [u32; 3]| m.iter().flat_map(|m| m.to_le_bytes()).collect::<Vec<_>>();
        let white = [0xff, 0xff, 0, 0];
        let first = |bytes: &[u8]| Picture::parse(bytes).unwrap().pixel(0, 0);
        assert_eq!(first(&file(1, 1, 16, 3, &mask([0xf800, 0x07e0, 0x001f]), &white)), 0xffff_ffff);
        assert_eq!(first(&file(1, 1, 16, 3, &mask([0xf800, 0x07e0, 0x001f]), &[0, 0xf8, 0, 0])), 0xffff_0000);
        assert_eq!(first(&file(1, 1, 16, 0, &[], &[0xe0, 0x03, 0, 0])), 0xff00_ff00);
        assert_eq!(first(&file(1, 1, 16, 3, &mask([0x7c00, 0x03e0, 0x001f]), &[0x1f, 0, 0, 0])), 0xff00_00ff);
        // The fourth byte isn't opacity.
        assert_eq!(first(&file(1, 1, 32, 0, &[], &[3, 2, 1, 0])), 0xff01_0203);
        assert_eq!(first(&file(1, 1, 32, 3, &mask([0xff_0000, 0xff00, 0xff]), &[3, 2, 1, 0])), 0xff01_0203);
        let palette = [9, 8, 7, 0, 6, 5, 4, 0];
        let indexed = file(3, 1, 8, 0, &palette, &[1, 0, 2, 0]);
        let picture = Picture::parse(&indexed).unwrap();
        // An index past the palette is black.
        assert_eq!([0, 1, 2].map(|x| picture.pixel(x, 0)), [0xff04_0506, 0xff07_0809, 0xff00_0000]);
    }

    #[test]
    fn damaged_and_unknown_files_are_refused() {
        let good = file(2, 2, 24, 0, &[], &[0; 16]);
        assert!(Picture::parse(&good).is_ok());
        for cut in 0..good.len() {
            assert!(Picture::parse(&good[..cut]).is_err(), "{cut}");
        }
        assert_eq!(Picture::parse(b"PNG and more").unwrap_err(), Error::NotBmp);
        let refused = |bytes: &[u8]| Picture::parse(bytes).unwrap_err();
        assert_eq!(refused(&file(0, 2, 24, 0, &[], &[0; 16])), Error::Damaged);
        assert_eq!(refused(&file(-2, 2, 24, 0, &[], &[0; 16])), Error::Damaged);
        assert_eq!(refused(&file(2, i32::MIN, 24, 0, &[], &[0; 16])), Error::Damaged);
        assert_eq!(refused(&file(2, 2, 24, 1, &[], &[0; 16])), Error::Unsupported);
        assert_eq!(refused(&file(2, 2, 4, 0, &[], &[0; 16])), Error::Unsupported);
        assert_eq!(refused(&file(2, 2, 16, 3, &[0; 12], &[0; 16])), Error::Unsupported);
        // The pixels can't start inside the header, nor a palette end past them.
        let mut early = good.clone();
        early[10] = 20;
        assert_eq!(refused(&early), Error::Damaged);
        let mut palette = file(2, 2, 8, 0, &[0; 8], &[0; 16]);
        palette[46] = 0;
        assert_eq!(refused(&palette), Error::Damaged);
    }
}
