//! Writes JPEG files (ADR-0529): baseline, eight bits, colour in Y'CbCr with
//! the colours at full or at half size, and the tables of ITU-T T.81's annex
//! K. Rows come from the top, and only a band of them is kept. No allocation.

const ZIGZAG: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29,
    22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// K.1 and K.2: how coarse brightness and colour may be, at quality 50.
const COARSE: [[u8; 64]; 2] = [
    [
        16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56, 14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109,
        103, 77, 24, 35, 55, 64, 81, 104, 113, 92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
    ],
    [
        17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99, 47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
        99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    ],
];

/// K.3 to K.6: how many codes there are of each length, and what they say.
const FIRST_COUNTS: [[u8; 16]; 2] = [[0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0], [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0]];
const FIRST: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const REST_COUNTS: [[u8; 16]; 2] = [[0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7d], [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77]];
const REST: [[u8; 162]; 2] = [
    [
        0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23,
        0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2a,
        0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64,
        0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94,
        0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2,
        0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8,
        0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa,
    ],
    [
        0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71, 0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xa1,
        0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0, 0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17, 0x18, 0x19, 0x1a, 0x26, 0x27, 0x28,
        0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63,
        0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x92,
        0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9,
        0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7,
        0xe8, 0xe9, 0xea, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa,
    ],
];

/// Each value's code and its length.
type Codes = [(u16, u8); 256];

const fn codes(counts: &[u8; 16], values: &[u8]) -> Codes {
    let mut out = [(0, 0); 256];
    let (mut code, mut at, mut len) = (0u32, 0, 0);
    while len < 16 {
        let mut n = 0;
        while n < counts[len] {
            out[values[at] as usize] = (code as u16, len as u8 + 1);
            (code, at, n) = (code + 1, at + 1, n + 1);
        }
        code <<= 1;
        len += 1;
    }
    out
}

static FIRST_CODES: [Codes; 2] = [codes(&FIRST_COUNTS[0], &FIRST), codes(&FIRST_COUNTS[1], &FIRST)];
static REST_CODES: [Codes; 2] = [codes(&REST_COUNTS[0], &REST[0]), codes(&REST_COUNTS[1], &REST[1])];

/// The bytes made so far; nothing more is written once they don't fit.
struct Out<'a> {
    bytes: &'a mut [u8],
    len: usize,
    full: bool,
    held: u32,
    count: u8,
}

impl Out<'_> {
    fn put(&mut self, bytes: &[u8]) {
        match self.bytes.get_mut(self.len..self.len + bytes.len()) {
            Some(room) if !self.full => {
                room.copy_from_slice(bytes);
                self.len += bytes.len();
            }
            _ => self.full = true,
        }
    }

    /// The low `count` bits of `value`, at most 16.
    fn bits(&mut self, value: u16, count: u8) {
        self.held = self.held << count | u32::from(value) & ((1 << count) - 1);
        self.count += count;
        while self.count >= 8 {
            self.count -= 8;
            let byte = (self.held >> self.count) as u8;
            // 0xff alone would be a marker.
            self.put(if byte == 0xff { &[0xff, 0] } else { core::slice::from_ref(&byte) });
        }
    }

    /// `value` in as many bits as it needs, behind a code that says how many,
    /// and `zeroes` before it.
    fn number(&mut self, codes: &Codes, zeroes: u8, value: i32) {
        let size = (32 - value.unsigned_abs().leading_zeros()) as u8;
        let (code, len) = codes[usize::from(zeroes << 4 | size)];
        self.bits(code, len);
        if size != 0 {
            self.bits(if value < 0 { value - 1 } else { value } as u16, size);
        }
    }
}

/// How a block's frequencies are divided, in the order of the block.
type Divide = [f32; 64];

/// Writes a picture into one file.
pub struct Writer<'a> {
    out: Out<'a>,
    band: &'a mut [u32],
    width: usize,
    /// Rows in the band, and still to come.
    held: usize,
    left: u32,
    half: bool,
    divide: [Divide; 2],
    before: [i32; 3],
}

impl<'a> Writer<'a> {
    /// Words of room there must be for a band.
    pub const fn band(width: u32, half: bool) -> usize {
        width as usize * Self::rows(half)
    }

    const fn rows(half: bool) -> usize {
        if half { 16 } else { 8 }
    }

    /// `quality` from 1 to 100; `half` keeps a quarter of the colours. None
    /// if a side is 0 or too long, or `band` too small.
    pub fn new((width, height): (u32, u32), quality: u8, half: bool, band: &'a mut [u32], out: &'a mut [u8]) -> Option<Self> {
        let band = band.get_mut(..Self::band(width, half))?;
        if width == 0 || height == 0 || width > 0xffff || height > 0xffff {
            return None;
        }
        let quality = u32::from(quality.clamp(1, 100));
        let scale = if quality < 50 { 5000 / quality } else { 200 - 2 * quality };
        let tables = COARSE.map(|table| table.map(|value| ((u32::from(value) * scale + 50) / 100).clamp(1, 255) as u8));
        let mut out = Out { bytes: out, len: 0, full: false, held: 0, count: 0 };
        out.put(&[0xff, 0xd8, 0xff, 0xe0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0]);
        for (n, table) in (0..).zip(&tables) {
            out.put(&[0xff, 0xdb, 0, 67, n]);
            out.put(&ZIGZAG.map(|at| table[usize::from(at)]));
        }
        let ([high, low], [wide, narrow]) = ((height as u16).to_be_bytes(), (width as u16).to_be_bytes());
        out.put(&[0xff, 0xc0, 0, 17, 8, high, low, wide, narrow, 3, 1, if half { 0x22 } else { 0x11 }, 0, 2, 0x11, 1, 3, 0x11, 1]);
        for n in 0..2 {
            out.put(&[0xff, 0xc4, 0, 31, n as u8]);
            out.put(&FIRST_COUNTS[n]);
            out.put(&FIRST);
            out.put(&[0xff, 0xc4, 0, 181, 0x10 | n as u8]);
            out.put(&REST_COUNTS[n]);
            out.put(&REST[n]);
        }
        out.put(&[0xff, 0xda, 0, 12, 3, 1, 0, 2, 0x11, 3, 0x11, 0, 63, 0]);
        Some(Self { out, band, width: width as usize, held: 0, left: height, half, divide: tables.map(|table| divide(&table)), before: [0; 3] })
    }

    /// Add the next row of 0xXXRRGGBB. False if it is too short or one too
    /// many, or the file is full.
    pub fn row(&mut self, pixels: &[u32]) -> bool {
        let (Some(pixels), Some(left)) = (pixels.get(..self.width), self.left.checked_sub(1)) else { return false };
        self.band[self.held * self.width..][..self.width].copy_from_slice(pixels);
        (self.left, self.held) = (left, self.held + 1);
        if left == 0 || self.held == Self::rows(self.half) {
            self.pack();
            self.held = 0;
        }
        !self.out.full
    }

    /// End the file: its length, or none if it is full or rows are missing.
    pub fn finish(mut self) -> Option<usize> {
        // The last byte is filled up with ones.
        self.out.bits(0x7f, 7);
        self.out.put(&[0xff, 0xd9]);
        (self.left == 0 && !self.out.full).then_some(self.out.len)
    }

    /// The pixel there, or the nearest one inside.
    fn pixel(&self, x: usize, y: usize) -> u32 {
        self.band[y.min(self.held - 1) * self.width + x.min(self.width - 1)]
    }

    fn pack(&mut self) {
        let side = Self::rows(self.half);
        for left in (0..self.width).step_by(side) {
            if self.half {
                for (x, y) in [(0, 0), (8, 0), (0, 8), (8, 8)] {
                    self.block(0, |own, dx, dy| colour(own.pixel(left + x + dx, y + dy), 0));
                }
                for part in 1..3 {
                    self.block(part, |own, dx, dy| {
                        let at = |x: usize, y: usize| colour(own.pixel(left + 2 * dx + x, 2 * dy + y), part);
                        (at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1)) / 4.0
                    });
                }
            } else {
                for part in 0..3 {
                    self.block(part, |own, dx, dy| colour(own.pixel(left + dx, dy), part));
                }
            }
        }
    }

    fn block(&mut self, part: usize, sample: impl Fn(&Self, usize, usize) -> f32) {
        let mut block = [0.0; 64];
        for (n, value) in block.iter_mut().enumerate() {
            *value = sample(self, n % 8, n / 8);
        }
        waves(&mut block);
        let kind = part.min(1);
        let divide = &self.divide[kind];
        let number = |at: u8| nearest(block[usize::from(at)] * divide[usize::from(at)]);
        let first = number(0);
        self.out.number(&FIRST_CODES[kind], 0, first - self.before[part]);
        self.before[part] = first;
        let (rest, mut zeroes) = (&REST_CODES[kind], 0);
        for at in &ZIGZAG[1..] {
            let value = number(*at).clamp(-1023, 1023);
            if value == 0 {
                zeroes += 1;
                continue;
            }
            while zeroes >= 16 {
                self.out.number(rest, 15, 0);
                zeroes -= 16;
            }
            self.out.number(rest, zeroes, value);
            zeroes = 0;
        }
        if zeroes != 0 {
            self.out.number(rest, 0, 0);
        }
    }
}

fn nearest(value: f32) -> i32 {
    (value + if value < 0.0 { -0.5 } else { 0.5 }) as i32
}

/// Brightness, or how blue or red a pixel is, around zero.
fn colour(pixel: u32, part: usize) -> f32 {
    let [b, g, r, _] = pixel.to_le_bytes().map(f32::from);
    match part {
        0 => 0.299 * r + 0.587 * g + 0.114 * b - 128.0,
        1 => -0.168_736 * r - 0.331_264 * g + 0.5 * b,
        _ => 0.5 * r - 0.418_688 * g - 0.081_312 * b,
    }
}

/// What `waves` leaves out of its scale is put into the division.
fn divide(table: &[u8; 64]) -> Divide {
    const SCALE: [f32; 8] = [1.0, 1.387_039_8, 1.306_563, 1.175_875_6, 1.0, 0.785_694_96, 0.541_196_1, 0.275_899_38];
    core::array::from_fn(|n| 1.0 / (f32::from(table[n]) * SCALE[n / 8] * SCALE[n % 8] * 8.0))
}

/// The block as frequencies: the scaled transform of Arai, Agui and Nakajima,
/// over the rows and then the columns.
fn waves(block: &mut [f32; 64]) {
    for (step, next) in [(1, 8), (8, 1)] {
        for start in 0..8 {
            let at = |n: usize| start * next + n * step;
            let pair = |n: usize| (block[at(n)] + block[at(7 - n)], block[at(n)] - block[at(7 - n)]);
            let ((a0, a7), (a1, a6), (a2, a5), (a3, a4)) = (pair(0), pair(1), pair(2), pair(3));
            let (b0, b3, b1, b2) = (a0 + a3, a0 - a3, a1 + a2, a1 - a2);
            let turn = (b2 + b3) * 0.707_106_77;
            let (c0, c1, c2) = (a4 + a5, a5 + a6, a6 + a7);
            let shared = (c0 - c2) * 0.382_683_43;
            let (low, high, middle) = (0.541_196_1 * c0 + shared, 1.306_563 * c2 + shared, c1 * 0.707_106_77);
            let (d0, d1) = (a7 + middle, a7 - middle);
            for (n, value) in [b0 + b1, d0 + high, b3 + turn, d1 - low, b0 - b1, d1 + low, b3 - turn, d0 - high].into_iter().enumerate() {
                block[at(n)] = value;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jpeg::{Picture, Work};

    fn write(size: (u32, u32), quality: u8, half: bool, room: usize, pixel: impl Fn(u32, u32) -> u32) -> Option<Vec<u8>> {
        let (mut band, mut out) = (vec![0; Writer::band(size.0, half)], vec![0; room]);
        let mut writer = Writer::new(size, quality, half, &mut band, &mut out)?;
        for y in 0..size.1 {
            let row: Vec<u32> = (0..size.0).map(|x| pixel(x, y)).collect();
            if !writer.row(&row) {
                return None;
            }
        }
        assert!(!writer.row(&vec![0; size.0 as usize]));
        let len = writer.finish()?;
        out.truncate(len);
        Some(out)
    }

    fn read(bytes: &[u8]) -> ((u32, u32), Vec<u32>) {
        let picture = Picture::parse(bytes).unwrap();
        let (mut work, mut all) = (Box::new(Work::EMPTY), Vec::new());
        let (mut coefficients, mut samples, mut line) = (vec![0; picture.coefficients()], vec![0; picture.samples()], vec![0; picture.width as usize]);
        picture
            .rows(&mut work, &mut coefficients, &mut samples, &mut line, |_, row| {
                all.extend_from_slice(row);
                true
            })
            .unwrap();
        ((picture.width, picture.height), all)
    }

    /// Soft waves of colour, as a photograph has.
    fn soft(x: u32, y: u32) -> u32 {
        let wave = |at: u32| (128.0 + 100.0 * (f64::from(at) / 17.0).sin()) as u32;
        0xff00_0000 | wave(x) << 16 | wave(y + 20) << 8 | wave(x + y)
    }

    #[test]
    fn what_is_written_is_read_back_nearly_as_it_was() {
        for (size, quality, half, most) in [((64, 48), 95, false, 6), ((37, 29), 90, false, 8), ((1, 1), 90, true, 8), ((50, 33), 90, true, 24), ((16, 17), 50, false, 24)] {
            let file = write(size, quality, half, 1 << 16, soft).unwrap();
            let (got, pixels) = read(&file);
            assert_eq!(got, size);
            for (n, pixel) in (0..).zip(pixels) {
                let want = soft(n % size.0, n / size.0);
                for shift in [0, 8, 16] {
                    assert!((want >> shift & 255).abs_diff(pixel >> shift & 255) <= most, "{size:?} {quality} {n} {want:x} {pixel:x}");
                }
            }
        }
    }

    #[test]
    fn better_quality_is_larger_and_hard_edges_do_not_break_it() {
        let noise = |x: u32, y: u32| (x * 7919 ^ y.wrapping_mul(104_729)).wrapping_mul(2_654_435_761);
        let sizes = [10, 50, 75, 90, 100].map(|quality| {
            let file = write((80, 80), quality, false, 1 << 17, noise).unwrap();
            read(&file);
            file.len()
        });
        assert!(sizes.is_sorted() && sizes[0] < sizes[4] / 4);
        let edges = write((80, 80), 100, false, 1 << 17, |x, y| if (x / 3 + y / 5) % 2 == 0 { 0xffff_ffff } else { 0xff00_0000 }).unwrap();
        for (n, pixel) in (0..).zip(read(&edges).1) {
            let want = if (n % 80 / 3 + n / 80 / 5) % 2 == 0 { 255u32 } else { 0 };
            assert!(want.abs_diff(pixel & 255) <= 4);
        }
        // Markers would be found in the data if 0xff stood there alone.
        assert!(edges[623..edges.len() - 2].windows(2).all(|two| two[0] != 0xff || two[1] == 0));
    }

    #[test]
    fn a_file_that_does_not_fit_is_none() {
        let whole = write((40, 40), 80, false, 1 << 16, soft).unwrap().len();
        assert!(write((40, 40), 80, false, whole, soft).is_some());
        for room in [0, 1, 19, 400, 622, whole - 2, whole - 1] {
            assert!(write((40, 40), 80, false, room, soft).is_none());
        }
        assert!(Writer::new((0, 4), 80, false, &mut [], &mut []).is_none());
        assert!(Writer::new((4, 4), 80, true, &mut [0; 63], &mut [0; 999]).is_none());
        let (mut band, mut out) = ([0; 32], [0; 2000]);
        let mut writer = Writer::new((4, 4), 80, false, &mut band, &mut out).unwrap();
        assert!(writer.row(&[0; 4]) && !writer.row(&[0; 3]));
        assert_eq!(writer.finish(), None);
    }
}
