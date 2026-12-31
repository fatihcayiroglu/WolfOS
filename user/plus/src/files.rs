//! Pictures in files: PNG, JPEG and BMP as all of WolfOS reads them, GIF, and
//! what programs save.

use alloc::{boxed::Box, vec, vec::Vec};

use wolfos_model::{jpeg_writer, png, png_writer};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Memory,
    Bmp,
    Jpeg,
    Gif,
    Png,
}
/// One picture of a file that may have several, how long it is shown in
/// hundredths of a second.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub pixels: Vec<u32>,
    pub time: u32,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Read {
    pub kind: Kind,
    pub width: usize,
    pub height: usize,
    /// Pixels as 0xAARRGGBB, colours not made less.
    pub frames: Vec<Frame>,
    pub alpha: bool,
    /// How many dots an inch has, if the file says so.
    pub dots: Option<(f32, f32)>,
    /// How a camera was held: EXIF's number, 1 is upright.
    pub turned: u16,
    /// How often it is shown again; 0 is without an end.
    pub again: u16,
}

pub fn read(bytes: &[u8]) -> Option<Read> {
    if bytes.starts_with(b"GIF8") {
        return gif(bytes);
    }
    let kind = match bytes {
        [0x89, b'P', b'N', b'G', ..] => Kind::Png,
        [0xff, 0xd8, ..] => Kind::Jpeg,
        [b'B', b'M', ..] => Kind::Bmp,
        _ => return None,
    };
    let (width, height, pixels) = wolfos_cocoa::picture::plain(bytes)?;
    let (mut dots, mut turned) = (None, 1);
    let word = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    match kind {
        Kind::Bmp => {
            let little = |at: usize| Some(i32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?)).filter(|&n| n > 0);
            dots = little(38).zip(little(42)).map(|(x, y)| (x as f32 * 0.0254, y as f32 * 0.0254));
        }
        Kind::Png => {
            let mut at = 8;
            while let Some(length) = word(at) {
                match bytes.get(at + 4..at + 8) {
                    Some(b"pHYs") if bytes.get(at + 16) == Some(&1) => dots = word(at + 8).zip(word(at + 12)).map(|(x, y)| (x as f32 * 0.0254, y as f32 * 0.0254)),
                    Some(b"IDAT") | None => break,
                    _ => {}
                }
                let Some(next) = at.checked_add(length as usize + 12) else { break };
                at = next;
            }
        }
        _ => (dots, turned) = jpeg_says(bytes),
    }
    let alpha = kind == Kind::Png && pixels.iter().any(|p| p >> 24 != 255);
    Some(Read { kind, width, height, frames: vec![Frame { pixels, time: 0 }], alpha, dots: dots.filter(|d| d.0 >= 1. && d.1 >= 1.), turned, again: 1 })
}
/// Dots an inch, and how the camera was held.
fn jpeg_says(bytes: &[u8]) -> (Option<(f32, f32)>, u16) {
    let (mut dots, mut turned, mut at) = (None, 1, 2);
    while let Some(&[0xff, mark, high, low]) = bytes.get(at..at + 4) {
        let length = usize::from(high) << 8 | usize::from(low);
        let Some(part) = bytes.get(at + 4..(at + 2 + length).max(at + 4)) else { break };
        match mark {
            0xe0 if part.starts_with(b"JFIF\0") && part.len() >= 12 => {
                let two = |n: usize| f32::from(u16::from_be_bytes([part[n], part[n + 1]]));
                let by = match part[7] { 1 => 1., 2 => 2.54, _ => 0. };
                dots = (by > 0.).then(|| (two(8) * by, two(10) * by));
            }
            0xe1 if part.starts_with(b"Exif\0\0") => turned = held(&part[6..]).unwrap_or(1),
            0xda => break,
            _ => {}
        }
        at += 2 + length;
    }
    (dots, turned)
}
fn held(tiff: &[u8]) -> Option<u16> {
    let big = tiff.starts_with(b"MM");
    let two = |n: usize| Some(tiff.get(n..n + 2)?).map(|b| if big { u16::from_be_bytes([b[0], b[1]]) } else { u16::from_le_bytes([b[0], b[1]]) });
    let four = |n: usize| two(n).zip(two(n + 2)).map(|(a, b)| if big { u32::from(a) << 16 | u32::from(b) } else { u32::from(b) << 16 | u32::from(a) });
    let list = four(4)? as usize;
    let count = usize::from(two(list)?);
    (0..count).map(|n| list + 2 + 12 * n).find(|&at| two(at) == Some(0x112)).and_then(|at| two(at + 8)).filter(|n| (1..=8).contains(n))
}

/// The bytes of a GIF from a place on.
struct Bytes<'a>(&'a [u8]);
impl<'a> Bytes<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (part, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(part)
    }
    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn two(&mut self) -> Option<usize> {
        self.take(2).map(|b| usize::from(b[0]) | usize::from(b[1]) << 8)
    }
    fn colours(&mut self, packed: u8) -> Option<Vec<u32>> {
        let bytes = self.take(3 << (packed & 7) + 1)?;
        Some(bytes.chunks(3).map(|c| 0xff00_0000 | u32::from(c[0]) << 16 | u32::from(c[1]) << 8 | u32::from(c[2])).collect())
    }
    /// Pieces of up to 255 bytes, until an empty one.
    fn pieces(&mut self) -> Vec<u8> {
        let mut all = Vec::new();
        while let Some(count) = self.byte().filter(|&n| n != 0) {
            let Some(part) = self.take(count.into()) else { break };
            all.extend(part);
        }
        all
    }
}
fn gif(bytes: &[u8]) -> Option<Read> {
    let mut from = Bytes(bytes.get(6..)?);
    let (width, height) = (from.two()?, from.two()?);
    if width * height == 0 || width * height > 1 << 24 {
        return None;
    }
    let [packed, _, _] = *from.take(3)? else { return None };
    let common = if packed & 0x80 != 0 { from.colours(packed)? } else { Vec::new() };
    let mut canvas = vec![0u32; width * height];
    let mut frames: Vec<Frame> = Vec::new();
    // How the next one is shown: what it leaves behind, how long, what is not there.
    let (mut leaves, mut time, mut clear, mut again) = (0, 0, None, 1);
    while let Some(kind) = from.byte() {
        match kind {
            0x21 => {
                let label = from.byte()?;
                let part = from.pieces();
                match (label, part.as_slice()) {
                    (0xf9, &[packed, low, high, index]) => {
                        leaves = packed >> 2 & 7;
                        time = u32::from(low) | u32::from(high) << 8;
                        clear = (packed & 1 != 0).then_some(index);
                    }
                    (0xff, part) if part.starts_with(b"NETSCAPE2.0\x01") && part.len() >= 14 => again = u16::from_le_bytes([part[12], part[13]]),
                    _ => {}
                }
            }
            0x2c => {
                let (left, top, w, h) = (from.two()?, from.two()?, from.two()?, from.two()?);
                let packed = from.byte()?;
                let own = if packed & 0x80 != 0 { Some(from.colours(packed)?) } else { None };
                let colours = own.as_ref().unwrap_or(&common);
                let bits = from.byte()?;
                let numbers = unpack(&from.pieces(), bits, (w * h).min(1 << 24))?;
                let old = (leaves == 3).then(|| canvas.clone());
                let mut lines: Vec<usize> = (0..h).collect();
                if packed & 0x40 != 0 {
                    lines.sort_by_key(|y| (match y % 8 { 0 => 0, 4 => 1, 2 | 6 => 2, _ => 3 }, *y));
                }
                for (&y, row) in lines.iter().zip(numbers.chunks(w.max(1))) {
                    for (x, &n) in row.iter().enumerate() {
                        if Some(n) != clear && left + x < width && top + y < height && let Some(&c) = colours.get(usize::from(n)) {
                            canvas[(top + y) * width + left + x] = c;
                        }
                    }
                }
                // All of them together are not larger than the largest one may be.
                if frames.len() * width * height > 1 << 26 {
                    break;
                }
                frames.push(Frame { pixels: canvas.clone(), time });
                match leaves {
                    2 => (top..(top + h).min(height)).for_each(|y| canvas[y * width + left.min(width)..y * width + (left + w).min(width)].fill(0)),
                    3 => canvas = old?,
                    _ => {}
                }
                (leaves, time, clear) = (0, 0, None);
            }
            _ => break,
        }
    }
    if frames.is_empty() {
        return None;
    }
    let alpha = frames.iter().any(|f| f.pixels.iter().any(|p| p >> 24 == 0));
    Some(Read { kind: Kind::Gif, width, height, frames, alpha, dots: None, turned: 1, again })
}
/// LZW with codes that grow from `bits` and one more to twelve.
fn unpack(bytes: &[u8], bits: u8, most: usize) -> Option<Vec<u8>> {
    if !(1..=8).contains(&bits) {
        return None;
    }
    let (clear, end) = (1usize << bits, (1usize << bits) + 1);
    let mut out = Vec::with_capacity(most);
    // Each code is another one and a byte after it: where it was written, how long.
    let mut table: Vec<(usize, usize)> = Vec::new();
    let mut last: Option<(usize, usize)> = None;
    let (mut held, mut count, mut size) = (0u32, 0, u32::from(bits) + 1);
    let mut from = bytes.iter();
    while out.len() < most {
        while count < size {
            let Some(&byte) = from.next() else { out.resize(most, 0); return Some(out) };
            held |= u32::from(byte) << count;
            count += 8;
        }
        let code = (held & ((1 << size) - 1)) as usize;
        held >>= size;
        count -= size;
        if code == clear {
            table.clear();
            last = None;
            size = u32::from(bits) + 1;
            continue;
        }
        if code == end {
            break;
        }
        let at = out.len();
        let long = if code < clear {
            out.push(code as u8);
            1
        } else if let Some(&(from, long)) = table.get(code - end - 1) {
            (from..from + long).for_each(|n| { let byte = out[n]; out.push(byte); });
            long
        } else {
            // The one that is just being made.
            let (from, long) = last.filter(|_| code - end - 1 == table.len())?;
            (from..from + long).chain([from]).for_each(|n| { let byte = out[n]; out.push(byte); });
            long + 1
        };
        if let Some((from, long)) = last && table.len() + end + 1 < 4096 {
            table.push((from, long + 1));
            if table.len() + end + 1 == 1 << size && size < 12 {
                size += 1;
            }
        }
        last = Some((at, long));
    }
    out.resize(most, 0);
    Some(out)
}

pub fn write_bmp(width: usize, height: usize, pixels: &[u32], alpha: bool, dots: (f32, f32)) -> Vec<u8> {
    let row = if alpha { width * 4 } else { (width * 3).next_multiple_of(4) };
    let all = 54 + row * height;
    let mut out = Vec::with_capacity(all);
    out.extend(b"BM");
    let meters = |dots: f32| (dots / 0.0254 + 0.5) as u32;
    for n in [all as u32, 0, 54, 40, width as u32, height as u32, 1 | if alpha { 32 } else { 24 } << 16, 0, (row * height) as u32, meters(dots.0), meters(dots.1), 0, 0] {
        out.extend(n.to_le_bytes());
    }
    for line in pixels.chunks(width).rev() {
        let start = out.len();
        line.iter().for_each(|p| out.extend(&p.to_le_bytes()[..if alpha { 4 } else { 3 }]));
        out.resize(start + row, 0);
    }
    out
}
pub fn write_png(width: usize, height: usize, pixels: &[u32], alpha: bool, dots: (f32, f32)) -> Option<Vec<u8>> {
    let size = if alpha { 4 } else { 3 };
    let raw = (width * size + 1) * height;
    // Fixed codes take at most nine bits for eight.
    let mut packed = vec![0; raw + raw / 8 + 64];
    let mut work = work();
    let mut packer = png_writer::Packer::new(&mut work, &mut packed, 0);
    let mut sum = png::Adler::NEW;
    let mut above = vec![0u8; width * size];
    let mut line = vec![0u8; width * size + 1];
    for row in pixels.chunks(width) {
        // Each byte as its difference from the one above.
        line[0] = 2;
        for ((p, above), out) in row.iter().zip(above.chunks_mut(size)).zip(line[1..].chunks_mut(size)) {
            let [b, g, r, a] = p.to_le_bytes();
            for ((above, now), out) in above.iter_mut().zip([r, g, b, a]).zip(out) {
                *out = now.wrapping_sub(core::mem::replace(above, now));
            }
        }
        sum.feed(&line);
        if !packer.feed(&line) {
            return None;
        }
    }
    let length = packer.finish()?.1;
    let mut out = png::SIGNATURE.to_vec();
    let mut chunk = |name: &[u8; 4], parts: &[&[u8]]| {
        out.extend((parts.iter().map(|p| p.len()).sum::<usize>() as u32).to_be_bytes());
        let from = out.len();
        out.extend(name);
        parts.iter().for_each(|p| out.extend(*p));
        let check = png::crc(&out[from..]);
        out.extend(check.to_be_bytes());
    };
    let head = [(width as u32).to_be_bytes(), (height as u32).to_be_bytes()].concat();
    chunk(b"IHDR", &[&head, &[8, if alpha { 6 } else { 2 }, 0, 0, 0]]);
    let meters = [dots.0, dots.1].map(|dots| ((dots / 0.0254 + 0.5) as u32).to_be_bytes()).concat();
    chunk(b"pHYs", &[&meters, &[1]]);
    chunk(b"IDAT", &[&[0x78, 1], &packed[..length], &sum.sum().to_be_bytes()]);
    chunk(b"IEND", &[]);
    Some(out)
}
/// Too large for a stack.
fn work() -> Box<png_writer::Work> {
    // Zeroed memory is what an empty one is; made where it stays.
    let mut all = Vec::<png_writer::Work>::with_capacity(1);
    all.push(png_writer::Work::EMPTY);
    let Ok(all) = <Box<[png_writer::Work; 1]>>::try_from(all.into_boxed_slice()) else { unreachable!() };
    let [one] = *all;
    Box::new(one)
}
pub fn write_jpeg(width: usize, height: usize, pixels: &[u32], quality: u8) -> Option<Vec<u8>> {
    let mut band = vec![0; (width + 32) * 16];
    let mut out = vec![0; width * height * 3 + 4096];
    let mut writer = jpeg_writer::Writer::new((width as u32, height as u32), quality.clamp(1, 100), quality < 90, &mut band, &mut out)?;
    pixels.chunks(width).all(|row| writer.row(row)).then_some(())?;
    let length = writer.finish()?;
    out.truncate(length);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_saved_is_read() {
        let pixels: Vec<u32> = (0..35u32).map(|n| 0xff00_0000 | n * 0x07_0503).collect();
        let png = write_png(7, 5, &pixels, false, (96., 96.)).unwrap();
        let back = read(&png).unwrap();
        assert_eq!((back.kind, back.width, back.height, back.alpha), (Kind::Png, 7, 5, false));
        assert_eq!(back.frames[0].pixels, pixels);
        assert!((back.dots.unwrap().0 - 96.).abs() < 0.1);
        let mut holes = pixels.clone();
        holes[3] = 0;
        holes[4] = 0x80ff_0000;
        let back = read(&write_png(7, 5, &holes, true, (72., 72.)).unwrap()).unwrap();
        assert!(back.alpha && back.frames[0].pixels == holes);
        let back = read(&write_bmp(7, 5, &pixels, false, (96., 96.))).unwrap();
        assert_eq!((back.kind, &back.frames[0].pixels), (Kind::Bmp, &pixels));
        let grey = vec![0xff80_8080; 64];
        let back = read(&write_jpeg(8, 8, &grey, 90).unwrap()).unwrap();
        assert!(back.kind == Kind::Jpeg && back.frames[0].pixels.iter().all(|p| (p & 255).abs_diff(128) < 3));
        assert_eq!(read(b"no picture"), None);
    }

    #[test]
    fn a_gif_moves() {
        // Two by two: red, blue, blue, red; then one pixel of nothing but its corner.
        let mut gif = b"GIF89a\x02\0\x02\0\x81\0\0".to_vec();
        gif.extend([255, 0, 0, 0, 0, 255, 0, 255, 0, 0, 0, 0]);
        gif.extend(b"\x21\xff\x0bNETSCAPE2.0\x03\x01\x05\0\0");
        gif.extend([0x21, 0xf9, 4, 0, 7, 0, 0, 0]);
        // Codes of three bits: clear 4, 0, 1, 1, 0, end 5.
        let mut bits = 0u32;
        [4, 0, 1].iter().rev().for_each(|c| bits = bits << 3 | c);
        bits |= 1 << 9 | 0 << 12 | 5 << 16;
        gif.extend([0x2c, 0, 0, 0, 0, 2, 0, 2, 0, 0, 2, 3]);
        // After three entries codes have four bits: 0, 1, 1 make two, 0 the third.
        gif.extend(&bits.to_le_bytes()[..3]);
        gif.push(0);
        gif.extend([0x21, 0xf9, 4, 1, 9, 0, 2, 0]);
        gif.extend([0x2c, 1, 0, 1, 0, 1, 0, 1, 0, 0, 2, 2, 0b0101_0100, 1, 0, 0x3b]);
        let all = read(&gif).unwrap();
        assert_eq!((all.frames.len(), all.frames[0].time, all.frames[1].time, all.again), (2, 7, 9, 5));
        assert_eq!(all.frames[0].pixels, [0xffff_0000, 0xff00_00ff, 0xff00_00ff, 0xffff_0000]);
        assert_eq!(all.frames[1].pixels[..3], all.frames[0].pixels[..3]);
        // Damaged anywhere it is another picture or none, never more.
        for n in 0..gif.len() {
            read(&gif[..n]);
            let mut bad = gif.clone();
            bad[n] ^= 0x55;
            if let Some(r) = read(&bad) { assert!(r.frames.iter().all(|f| f.pixels.len() == r.width * r.height)) }
        }
    }

    #[test]
    fn long_runs_are_unpacked() {
        // Written with codes that are only known once they are used.
        let mut out = Vec::new();
        let (mut held, mut count) = (0u32, 0);
        let mut put = |code: u32, size: u32, out: &mut Vec<u8>| {
            held |= code << count;
            count += size;
            while count >= 8 { out.push(held as u8); held >>= 8; count -= 8; }
        };
        put(4, 3, &mut out);
        put(1, 3, &mut out);
        // Six is 1 1, seven is 1 1 1, eight is 1 1 1 1.
        for (code, size) in [(6, 3), (7, 3), (8, 4), (5, 4), (0, 8)] { put(code, size, &mut out); }
        assert_eq!(unpack(&out, 2, 10).unwrap(), [1; 10]);
    }

    #[test]
    fn a_camera_says_how_it_was_held() {
        let mut exif = b"MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0".to_vec();
        assert_eq!(held(&exif), Some(6));
        exif[19] = 9;
        assert_eq!(held(&exif), None);
        assert_eq!(held(&exif[..12]), None);
    }
}
