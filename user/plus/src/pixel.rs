//! How GDI+ keeps pixels: the formats a program may ask for, each pixel read
//! and written as 0xAARRGGBB.

use alloc::{vec, vec::Vec};

use crate::brush::{plain, strong};

pub const ONE: u32 = 0x3_0101;
pub const FOUR: u32 = 0x3_0402;
pub const EIGHT: u32 = 0x3_0803;
pub const GREY: u32 = 0x10_1004;
pub const RGB555: u32 = 0x2_1005;
pub const RGB565: u32 = 0x2_1006;
pub const ARGB1555: u32 = 0x6_1007;
pub const RGB24: u32 = 0x2_1808;
pub const RGB32: u32 = 0x2_2009;
pub const ARGB: u32 = 0x26_200a;
pub const PARGB: u32 = 0xe_200b;
pub const RGB48: u32 = 0x10_300c;
pub const ARGB64: u32 = 0x34_400d;
pub const PARGB64: u32 = 0x1c_400e;
const ALL: [u32; 14] = [ONE, FOUR, EIGHT, GREY, RGB555, RGB565, ARGB1555, RGB24, RGB32, ARGB, PARGB, RGB48, ARGB64, PARGB64];

pub fn known(format: u32) -> bool {
    ALL.contains(&format)
}
pub const fn bits(format: u32) -> usize {
    (format >> 8 & 0xff) as usize
}
/// Its pixels are numbers of colours.
pub const fn indexed(format: u32) -> bool {
    format & 0x1_0000 != 0
}
pub const fn has_alpha(format: u32) -> bool {
    format & 0x4_0000 != 0
}
/// Bytes of a row, which ends at a whole word.
pub const fn stride(width: usize, format: u32) -> usize {
    (width * bits(format)).div_ceil(32) * 4
}

/// The formats of 16 bits a colour count light: 8192 is all of it.
fn from_light(n: u16) -> u32 {
    let n = (f32::from(n) / 8192.).clamp(0., 1.);
    let n = if n <= 0.003_130_8 { n * 12.92 } else { 1.055 * libm::powf(n, 1. / 2.4) - 0.055 };
    (n * 255. + 0.5) as u32
}
fn to_light(n: u32) -> u16 {
    let n = n as f32 / 255.;
    let n = if n <= 0.040_45 { n / 12.92 } else { libm::powf((n + 0.055) / 1.055, 2.4) };
    (n * 8192. + 0.5) as u16
}

pub fn read(row: &[u8], x: usize, format: u32, palette: &[u32]) -> u32 {
    let byte = |n: usize| u32::from(row.get(n).copied().unwrap_or(0));
    let two = |n: usize| byte(n) | byte(n + 1) << 8;
    let four = |n: usize| two(n) | two(n + 2) << 16;
    let one = |n: u32| palette.get(n as usize).copied().unwrap_or(0xff00_0000);
    let up = |n: u32, bits: u32| { let n = n & ((1 << bits) - 1); (n * 255 + ((1 << bits) - 1) / 2) / ((1 << bits) - 1) };
    let light = |n: usize| from_light(two(n) as u16);
    let whole = |n: usize| (two(n).min(8192) * 255 + 4096) / 8192;
    match format {
        ONE => one(byte(x / 8) >> (7 - x % 8) & 1),
        FOUR => one(byte(x / 2) >> if x % 2 == 0 { 4 } else { 0 } & 15),
        EIGHT => one(byte(x)),
        GREY => 0xff00_0000 | byte(2 * x + 1) * 0x1_0101,
        RGB555 | ARGB1555 => {
            let n = two(2 * x);
            let alpha = if format == RGB555 || n & 0x8000 != 0 { 0xff00_0000 } else { 0 };
            alpha | up(n >> 10, 5) << 16 | up(n >> 5, 5) << 8 | up(n, 5)
        }
        RGB565 => {
            let n = two(2 * x);
            0xff00_0000 | up(n >> 11, 5) << 16 | up(n >> 5, 6) << 8 | up(n, 5)
        }
        RGB24 => 0xff00_0000 | two(3 * x) | byte(3 * x + 2) << 16,
        RGB32 => 0xff00_0000 | four(4 * x),
        ARGB => four(4 * x),
        PARGB => plain(four(4 * x)),
        RGB48 => 0xff00_0000 | light(6 * x + 4) << 16 | light(6 * x + 2) << 8 | light(6 * x),
        ARGB64 => whole(8 * x + 6) << 24 | light(8 * x + 4) << 16 | light(8 * x + 2) << 8 | light(8 * x),
        PARGB64 => {
            let alpha = two(8 * x + 6).clamp(1, 8192);
            let one = |n: usize| from_light((two(8 * x + n) * 8192 / alpha).min(8192) as u16);
            whole(8 * x + 6) << 24 | one(4) << 16 | one(2) << 8 | one(0)
        }
        _ => 0,
    }
}
/// The colour of a palette that is least far from another.
pub fn nearest(palette: &[u32], colour: u32) -> usize {
    let far = |c: u32| {
        [16, 8, 0].iter().map(|shift| (c >> shift & 255) as i32 - (colour >> shift & 255) as i32).map(|n| n * n).sum::<i32>() + ((c >> 24) as i32 - (colour >> 24) as i32).pow(2)
    };
    (0..palette.len()).min_by_key(|&n| far(palette[n])).unwrap_or(0)
}
pub fn write(row: &mut [u8], x: usize, format: u32, palette: &[u32], colour: u32) {
    let part = |shift: u32| colour >> shift & 255;
    let mut put = |at: usize, bytes: &[u8]| {
        if let Some(to) = row.get_mut(at..at + bytes.len()) {
            to.copy_from_slice(bytes);
        }
    };
    let five = |shift: u32| (part(shift) * 31 + 127) / 255;
    match format {
        ONE | FOUR | EIGHT => {
            let bits = bits(format);
            let n = nearest(palette, colour) as u8;
            let shift = 8 - bits - x * bits % 8;
            if let Some(to) = row.get_mut(x * bits / 8) {
                let mask = (0xffu16 >> (8 - bits)) as u8;
                *to = *to & !(mask << shift) | (n & mask) << shift;
            }
        }
        GREY => {
            let n = (part(16) * 77 + part(8) * 150 + part(0) * 29) >> 8;
            put(2 * x, &[n as u8; 2]);
        }
        RGB555 | ARGB1555 => {
            let alpha = if format == ARGB1555 && part(24) >= 128 { 0x8000 } else { 0 };
            put(2 * x, &((alpha | five(16) << 10 | five(8) << 5 | five(0)) as u16).to_le_bytes());
        }
        RGB565 => put(2 * x, &((five(16) << 11 | (part(8) * 63 + 127) / 255 << 5 | five(0)) as u16).to_le_bytes()),
        RGB24 => put(3 * x, &colour.to_le_bytes()[..3]),
        RGB32 => put(4 * x, &(colour | 0xff00_0000).to_le_bytes()),
        ARGB => put(4 * x, &colour.to_le_bytes()),
        PARGB => put(4 * x, &strong(colour).to_le_bytes()),
        RGB48 | ARGB64 | PARGB64 => {
            let size = bits(format) / 8;
            let alpha = (part(24) * 8192 + 127) / 255;
            for (n, shift) in [0, 8, 16].into_iter().enumerate() {
                let light = u32::from(to_light(part(shift)));
                let light = if format == PARGB64 { light * alpha / 8192 } else { light };
                put(size * x + 2 * n, &(light as u16).to_le_bytes());
            }
            if size == 8 {
                put(size * x + 6, &(alpha as u16).to_le_bytes());
            }
        }
        _ => {}
    }
}
/// The colours a new picture with a palette has.
pub fn palette(format: u32) -> Vec<u32> {
    let system = [0u32, 0x80_0000, 0x8000, 0x80_8000, 0x80, 0x80_0080, 0x8080, 0x80_8080, 0xc0_c0c0, 0xff_0000, 0xff00, 0xff_ff00, 0xff, 0xff_00ff, 0xffff, 0xff_ffff];
    match format {
        ONE => vec![0xff00_0000, 0xffff_ffff],
        FOUR => system.iter().map(|c| c | 0xff00_0000).collect(),
        EIGHT => {
            // The sixteen, room for more, and six steps of each colour.
            let mut all: Vec<u32> = system.iter().map(|c| c | 0xff00_0000).collect();
            all.resize(40, 0);
            all.extend((0..216u32).map(|n| 0xff00_0000 | n / 36 * 0x33 << 16 | n / 6 % 6 * 0x33 << 8 | n % 6 * 0x33));
            all
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_is_read() {
        for format in ALL {
            let colours = palette(format);
            let mut row = vec![0; stride(9, format)];
            let all = [0xffff_0000u32, 0xff00_ff00, 0xffff_ffff, 0xff00_0000, 0xff00_00ff, 0, 0x8033_66cc, 0xff80_8080, 0xff12_3456];
            for (x, &c) in all.iter().enumerate() {
                write(&mut row, x, format, &colours, c);
            }
            for (x, &c) in all.iter().enumerate() {
                let found = read(&row, x, format, &colours);
                match format {
                    ONE => assert!(found == 0xff00_0000 || found == 0xffff_ffff),
                    GREY => assert!(found >> 24 == 255 && found & 255 == found >> 8 & 255),
                    ARGB => assert_eq!(found, c),
                    _ if c == 0 || format == FOUR && x > 5 => {}
                    _ => {
                        // As near as so few bits, or steps of a palette, let it.
                        let far = match format { EIGHT | FOUR => 60, RGB555 | RGB565 | ARGB1555 => 5, _ => 1 };
                        for shift in [0, 8, 16] {
                            assert!(((found >> shift & 255) as i32 - (c >> shift & 255) as i32).abs() <= far, "{format:x} {x} {found:x} {c:x}");
                        }
                        if has_alpha(format) && bits(format) > 16 {
                            assert_eq!(found >> 24, c >> 24);
                        }
                    }
                }
            }
        }
        assert_eq!((stride(1, ONE), stride(33, ONE), stride(3, RGB24)), (4, 8, 12));
        assert_eq!((palette(EIGHT).len(), palette(EIGHT)[255]), (256, 0xffff_ffff));
    }
}
