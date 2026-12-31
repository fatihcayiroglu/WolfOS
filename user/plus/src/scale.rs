//! Pictures drawn larger, smaller and at an angle. Pixels here are as strong
//! as they are opaque.

use alloc::{vec, vec::Vec};

use wolfos_cocoa::shape::{Matrix, Point};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum How {
    Nearest,
    Linear,
    Cubic,
}
impl How {
    /// An `InterpolationMode`.
    pub fn of(mode: u32) -> Self {
        match mode {
            5 => Self::Nearest,
            2 | 4 | 7 => Self::Cubic,
            _ => Self::Linear,
        }
    }
    fn reach(self) -> f64 {
        if self == Self::Cubic { 2. } else { 1. }
    }
    /// How much a pixel counts at a distance, in pixels.
    fn weight(self, x: f64) -> f64 {
        let x = x.abs();
        match self {
            Self::Cubic if x < 1. => (1.5 * x - 2.5) * x * x + 1.,
            Self::Cubic if x < 2. => ((-0.5 * x + 2.5) * x - 4.) * x + 2.,
            Self::Linear | Self::Nearest if x < 1. => 1. - x,
            _ => 0.,
        }
    }
}
/// The part of a picture that is drawn; what lies beside it is not looked at.
#[derive(Clone, Copy)]
pub struct Picture<'a> {
    pub pixels: &'a [u32],
    pub width: usize,
    /// Left, top, right and bottom.
    pub part: [usize; 4],
}

/// Which pixels make one along an axis, from the first on, and how much each.
struct Mixed {
    from: usize,
    parts: Vec<f32>,
}
/// For `count` pixels, whose middles are `by` apart from `first` on.
fn axis(count: usize, first: f64, by: f64, (low, high): (usize, usize), how: How) -> Vec<Mixed> {
    let last = high as i64 - 1;
    (0..count).map(|n| {
        let at = first + n as f64 * by;
        if how == How::Nearest {
            return Mixed { from: (libm::floor(at) as i64).clamp(low as i64, last) as usize, parts: vec![1.] };
        }
        // Made smaller, every pixel still counts.
        let wide = by.abs().max(1.);
        let reach = how.reach() * wide;
        let (a, b) = (libm::ceil(at - reach - 0.5) as i64, libm::floor(at + reach - 0.5) as i64);
        let from = a.clamp(low as i64, last);
        let mut parts = vec![0f32; (b.clamp(low as i64, last) - from + 1) as usize];
        let mut sum = 0.;
        for pixel in a..=b {
            let weight = how.weight((pixel as f64 + 0.5 - at) / wide);
            parts[(pixel.clamp(low as i64, last) - from) as usize] += weight as f32;
            sum += weight;
        }
        parts.iter_mut().for_each(|n| *n /= sum as f32);
        Mixed { from: from as usize, parts }
    }).collect()
}
fn split(c: u32) -> [f32; 4] {
    [24, 16, 8, 0].map(|shift| (c >> shift & 255) as f32)
}
fn joined(c: [f32; 4]) -> u32 {
    let alpha = (c[0] + 0.5).clamp(0., 255.);
    // No colour is stronger than it is opaque.
    let one = |n: f32| (n + 0.5).clamp(0., alpha) as u32;
    (alpha as u32) << 24 | one(c[1]) << 16 | one(c[2]) << 8 | one(c[3])
}

/// Upright: `width` by `height` pixels; `at` is where the middle of the first
/// one lies in the picture, `by` how far it is to the next ones.
pub fn upright(from: Picture<'_>, (width, height): (usize, usize), at: Point, by: Point, how: How) -> Vec<u32> {
    let [left, top, right, bottom] = from.part;
    if left >= right || top >= bottom {
        return vec![0; width * height];
    }
    let columns = axis(width, at.x, by.x, (left, right), how);
    let rows = axis(height, at.y, by.y, (top, bottom), how);
    let mut out = Vec::with_capacity(width * height);
    let whole = |all: &[Mixed]| all.iter().all(|one| one.parts.iter().filter(|n| **n != 0.).count() == 1);
    if whole(&columns) && whole(&rows) {
        let place = |one: &Mixed| one.from + one.parts.iter().position(|n| *n != 0.).unwrap_or(0);
        for row in &rows {
            let line = &from.pixels[place(row) * from.width..][..from.width];
            out.extend(columns.iter().map(|column| line[place(column)]));
        }
        return out;
    }
    // Lines that are already as wide as they will be, by number.
    let deep = rows.iter().map(|row| row.parts.len()).max().unwrap_or(1);
    let mut lines: Vec<(usize, Vec<[f32; 4]>)> = vec![(usize::MAX, vec![[0.; 4]; width]); deep];
    for row in &rows {
        let mut sum = vec![[0f32; 4]; width];
        for (n, part) in row.parts.iter().enumerate() {
            let y = row.from + n;
            let line = &mut lines[y % deep];
            if line.0 != y {
                let pixels = &from.pixels[y * from.width..][..from.width];
                for (to, column) in line.1.iter_mut().zip(&columns) {
                    *to = [0.; 4];
                    for (c, part) in pixels[column.from..].iter().zip(&column.parts) {
                        to.iter_mut().zip(split(*c)).for_each(|(to, n)| *to += n * part);
                    }
                }
                line.0 = y;
            }
            for (to, from) in sum.iter_mut().zip(&line.1) {
                to.iter_mut().zip(from).for_each(|(to, n)| *to += n * part);
            }
        }
        out.extend(sum.into_iter().map(joined));
    }
    out
}

/// At any angle: one pixel, whose middle lies at `p`; `back` is what brought
/// it there.
pub fn turned(from: Picture<'_>, p: Point, back: &Matrix, how: How) -> u32 {
    let [left, top, right, bottom] = from.part;
    let pixel = |x: f64, y: f64| {
        let x = (libm::floor(x) as i64).clamp(left as i64, right as i64 - 1) as usize;
        let y = (libm::floor(y) as i64).clamp(top as i64, bottom as i64 - 1) as usize;
        from.pixels[y * from.width + x]
    };
    if how == How::Nearest {
        return pixel(p.x, p.y);
    }
    // Made smaller, several places of the pixel are looked at.
    let count = libm::ceil(back.by()).clamp(1., 8.) as i32;
    let mut sum = [0f32; 4];
    for n in 0..count * count {
        let [u, v] = [n % count, n / count].map(|n| (f64::from(n) + 0.5) / f64::from(count) - 0.5);
        let (x, y) = (p.x + back.a * u + back.c * v - 0.5, p.y + back.b * u + back.d * v - 0.5);
        let (x0, y0) = (libm::floor(x), libm::floor(y));
        let reach = how.reach() as i32;
        for row in 1 - reach..=reach {
            for column in 1 - reach..=reach {
                let part = how.weight(x - x0 - f64::from(column)) * how.weight(y - y0 - f64::from(row));
                if part != 0. {
                    let c = split(pixel(x0 + f64::from(column) + 0.5, y0 + f64::from(row) + 0.5));
                    sum.iter_mut().zip(c).for_each(|(to, n)| *to += n * part as f32);
                }
            }
        }
    }
    joined(sum.map(|n| n / (count * count) as f32))
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: u32 = 0xff00_0000;
    const B: u32 = 0xffff_ffff;
    fn whole(pixels: &[u32], width: usize) -> Picture<'_> {
        Picture { pixels, width, part: [0, 0, width, pixels.len() / width] }
    }
    const fn at(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    #[test]
    fn the_same_size_is_the_same_picture() {
        let all: Vec<u32> = (0..12).map(|n| 0xff00_0000 | n * 0x10_0f01).collect();
        for how in [How::Nearest, How::Linear, How::Cubic] {
            assert_eq!(upright(whole(&all, 4), (4, 3), at(0.5, 0.5), at(1., 1.), how), all);
            assert_eq!((0..12).map(|n| turned(whole(&all, 4), at(f64::from(n % 4) + 0.5, f64::from(n / 4) + 0.5), &Matrix::SAME, how)).collect::<Vec<_>>(), all);
        }
        // From right to left, and only a part.
        assert_eq!(upright(Picture { part: [1, 1, 3, 2], ..whole(&all, 4) }, (3, 1), at(3.5, 1.5), at(-1., 1.), How::Linear), [all[6], all[6], all[5]]);
    }

    #[test]
    fn sizes_change() {
        let two = [A, B];
        assert_eq!(upright(whole(&two, 2), (4, 1), at(0.25, 0.5), at(0.5, 1.), How::Nearest), [A, A, B, B]);
        assert_eq!(upright(whole(&two, 2), (4, 1), at(0.25, 0.5), at(0.5, 1.), How::Linear), [A, 0xff40_4040, 0xffbf_bfbf, B]);
        // A checkerboard becomes grey when it is small.
        let board: Vec<u32> = (0..64).map(|n| if (n ^ n >> 3) & 1 == 0 { A } else { B }).collect();
        for how in [How::Linear, How::Cubic] {
            for c in upright(whole(&board, 8), (2, 2), at(2., 2.), at(4., 4.), how) {
                assert!((c & 255).abs_diff(128) < 8, "{how:?} {c:x}");
            }
        }
        assert!((turned(whole(&board, 8), at(4., 4.), &Matrix::scale(4., 4.), How::Linear) & 255).abs_diff(128) < 8);
        // What is not there does not darken what is beside it.
        assert_eq!(upright(whole(&[0, B], 2), (1, 1), at(1., 0.5), at(2., 1.), How::Linear), [0x8080_8080]);
        assert_eq!(upright(Picture { part: [0; 4], ..whole(&two, 2) }, (1, 1), at(0., 0.), at(1., 1.), How::Linear), [0]);
    }
}
