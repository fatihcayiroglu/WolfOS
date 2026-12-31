//! A letter's outline as `GetGlyphOutline` gives it.

use alloc::vec::Vec;

/// Points in 65536ths of a pixel, up along y.
pub type Point = (i32, i32);

/// TTPOLYGONHEADERs with the curves behind each.
#[derive(Debug, Default)]
pub struct Outline {
    pub words: Vec<u32>,
    /// Curves with two points beside the way instead of one.
    cubic: bool,
    /// Where the polygon that is being written begins, and its last curve.
    polygon: Option<usize>,
    curve: Option<usize>,
    last: Point,
    /// Left, bottom, right and top.
    pub bounds: Option<[i32; 4]>,
}
const POLYGON: u32 = 24;
const LINES: u32 = 1;
const SQUARE: u32 = 2;
const CUBIC: u32 = 3;

impl Outline {
    pub fn new(cubic: bool) -> Self {
        Self { cubic, ..Self::default() }
    }
    pub fn begin(&mut self, to: Point) {
        self.end();
        self.polygon = Some(self.words.len());
        self.words.extend([0, POLYGON]);
        self.point(to);
    }
    pub fn line(&mut self, to: Point) {
        self.add(LINES, &[to]);
    }
    pub fn curve(&mut self, by: Point, to: Point) {
        if self.cubic {
            let part = |a: i32, b: i32| (i64::from(a) + (i64::from(b) - i64::from(a)) * 2 / 3) as i32;
            let two = |a: Point| (part(a.0, by.0), part(a.1, by.1));
            self.add(CUBIC, &[two(self.last), two(to), to]);
        } else {
            self.add(SQUARE, &[by, to]);
        }
    }
    /// The last polygon is whole: say how long it is. A line back to where it began
    /// is there without being said.
    pub fn end(&mut self) {
        let last = self.curve.take();
        if let Some(at) = self.polygon.take() {
            if let Some(curve) = last.filter(|&curve| self.words[curve] & 0xffff == LINES && self.words[at + 2..at + 4] == [self.last.0 as u32, self.last.1 as u32]) {
                self.words[curve] -= 1 << 16;
                let only = self.words[curve] >> 16 == 0;
                self.words.truncate(self.words.len() - if only { 3 } else { 2 });
            }
            self.words[at] = ((self.words.len() - at) * 4) as u32;
        }
    }
    /// Its words, with every point turned by a MAT2.
    pub fn turned(mut self, by: [i32; 4]) -> Vec<u32> {
        self.end();
        let mut at = 0;
        while at < self.words.len() {
            let stop = at + self.words[at] as usize / 4;
            self.turn(at + 2, by);
            at += 4;
            while at < stop {
                let count = (self.words[at] >> 16) as usize;
                (0..count).for_each(|n| self.turn(at + 1 + 2 * n, by));
                at += 1 + 2 * count;
            }
        }
        self.words
    }
    fn turn(&mut self, at: usize, by: [i32; 4]) {
        let [x, y] = [self.words[at], self.words[at + 1]].map(|n| i64::from(n as i32));
        let [a, b, c, d] = by.map(i64::from);
        self.words[at] = ((x * a + y * c) >> 16) as u32;
        self.words[at + 1] = ((x * b + y * d) >> 16) as u32;
    }
    fn add(&mut self, kind: u32, points: &[Point]) {
        // Only lines go on in one curve; one of others has its own points.
        let at = self.curve.filter(|&at| kind != SQUARE && self.words[at] & 0xffff == kind && self.words[at] >> 16 < 0xfff0).unwrap_or_else(|| {
            self.words.push(kind);
            self.words.len() - 1
        });
        self.curve = Some(at);
        self.words[at] += (points.len() as u32) << 16;
        points.iter().for_each(|p| self.point(*p));
    }
    fn point(&mut self, (x, y): Point) {
        self.words.extend([x as u32, y as u32]);
        self.last = (x, y);
        let [l, b, r, t] = self.bounds.unwrap_or([x, y, x, y]);
        self.bounds = Some([l.min(x), b.min(y), r.max(x), t.max(y)]);
    }
}

/// Covers of 0 to 255 as `levels` + 1 steps, rows at whole words.
pub fn greys(covers: &[u8], width: usize, levels: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for row in covers.chunks(width.max(1)) {
        out.extend(row.iter().map(|&n| ((u32::from(n) * levels + 127) / 255) as u8));
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}
/// The same with one bit a pixel, the first one the highest.
pub fn bits(covers: &[u8], width: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for row in covers.chunks(width.max(1)) {
        out.extend(row.chunks(8).map(|eight| eight.iter().enumerate().fold(0, |byte, (n, &c)| byte | u8::from(c >= 128) << (7 - n))));
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outlines_say_how_long_they_are() {
        let mut one = Outline::default();
        one.begin((0, 0));
        one.line((10, 0));
        one.line((10, 5));
        one.curve((6, 9), (0, 5));
        one.begin((-1, 2));
        one.line((3, 4));
        one.end();
        // A header of 16 bytes, two lines of 4 + 16, a curve of 4 + 16.
        assert_eq!(one.words[..4], [56, 24, 0, 0]);
        assert_eq!(one.words[4..9], [2 << 16 | 1, 10, 0, 10, 5]);
        assert_eq!(one.words[9..14], [2 << 16 | 2, 6, 9, 0, 5]);
        assert_eq!(one.words[14..], [28, 24, -1i32 as u32, 2, 1 << 16 | 1, 3, 4]);
        assert_eq!(one.bounds, Some([-1, 0, 10, 9]));
        // A quarter to the left: right is up, up is left.
        let turned = one.turned([0, 0x1_0000, -0x1_0000, 0]);
        assert_eq!((&turned[..2], &turned[5..9]), (&[56, 24][..], &[0, 10, -5i32 as u32, 10][..]));
        assert_eq!(turned[16..18], [-2i32 as u32, -1i32 as u32]);
        let mut one = Outline::new(true);
        one.begin((0, 0));
        one.curve((3, 3), (6, 0));
        one.end();
        assert_eq!(one.words[4..], [3 << 16 | 3, 2, 2, 4, 2, 6, 0]);
    }

    #[test]
    fn the_line_back_is_not_said() {
        let mut one = Outline::default();
        one.begin((1, 1));
        [(5, 1), (5, 5), (1, 1)].iter().for_each(|to| one.line(*to));
        one.begin((1, 1));
        one.curve((4, 4), (5, 1));
        one.line((1, 1));
        one.end();
        assert_eq!(one.words, [36, 24, 1, 1, 2 << 16 | 1, 5, 1, 5, 5, 36, 24, 1, 1, 2 << 16 | 2, 4, 4, 5, 1]);
    }

    #[test]
    fn pixels_become_steps() {
        assert_eq!(greys(&[0, 128, 255, 1, 2, 254], 3, 64), [0, 32, 64, 0, 0, 1, 64, 0]);
        assert_eq!(bits(&[255, 0, 127, 128, 0, 0, 0, 0, 200, 255], 9), [0b1001_0000, 0b1000_0000, 0, 0, 0b1000_0000, 0, 0, 0]);
    }
}
