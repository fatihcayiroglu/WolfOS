//! What GDI+ fills with: one colour, patterns, pictures, and colours that go
//! over into each other. Colours are 0xAARRGGBB; what a brush gives already
//! has the other three as strong as it is opaque.

use alloc::{rc::Rc, vec, vec::Vec};

use wolfos_cocoa::paint::Canvas;
use wolfos_cocoa::shape::{Matrix, Point, Rect};

/// Colours made as strong as they are opaque, and back.
pub const fn strong(c: u32) -> u32 {
    let a = c >> 24;
    match a {
        255 => c,
        0 => 0,
        _ => a << 24 | ((c >> 16 & 255) * a + 127) / 255 << 16 | ((c >> 8 & 255) * a + 127) / 255 << 8 | ((c & 255) * a + 127) / 255,
    }
}
pub fn plain(c: u32) -> u32 {
    let a = c >> 24;
    if a == 255 || a == 0 {
        return if a == 0 { 0 } else { c };
    }
    let one = |shift: u32| (((c >> shift & 255) * 255 + a / 2) / a).min(255) << shift;
    a << 24 | one(16) | one(8) | one(0)
}
pub fn mixed(a: u32, b: u32, by: f64, gamma: bool) -> u32 {
    let one = |shift: u32| {
        let (a, b) = (f64::from(a >> shift & 255), f64::from(b >> shift & 255));
        let n = if gamma && shift != 24 {
            let light = |n: f64| libm::pow(n / 255., 2.2);
            libm::pow(light(a) + (light(b) - light(a)) * by, 1. / 2.2) * 255.
        } else {
            a + (b - a) * by
        };
        ((n + 0.500_001) as u32).min(255) << shift
    };
    one(24) | one(16) | one(8) | one(0)
}

/// How what a brush has goes on beyond its end.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Wrap {
    #[default]
    Tile,
    TurnX,
    TurnY,
    Turn,
    Clamp,
}
impl Wrap {
    pub fn of(number: u32) -> Option<Self> {
        [Self::Tile, Self::TurnX, Self::TurnY, Self::Turn, Self::Clamp].get(number as usize).copied()
    }
    /// A place from 0 to `size` for any place; none where there is nothing.
    pub fn place(self, x: f64, size: f64, across: bool) -> Option<f64> {
        let turns = matches!((self, across), (Self::Turn, _) | (Self::TurnX, false) | (Self::TurnY, true));
        if self == Self::Clamp {
            return (0. ..size).contains(&x).then_some(x);
        }
        let n = libm::floor(x / size);
        let rest = (x - n * size).clamp(0., size);
        Some(if turns && n as i64 % 2 != 0 { size - rest } else { rest })
    }
}

/// How far along colours are: how strong each place is, or colours of their own.
#[derive(Clone, Debug, PartialEq)]
pub enum Blend {
    Factors(Vec<(f32, f32)>),
    Colours(Vec<(f32, u32)>),
}
impl Default for Blend {
    fn default() -> Self {
        Self::Factors(vec![(0., 1.)])
    }
}
/// Between which two a place lies, and how far.
fn between<T: Copy>(all: &[(f32, T)], t: f64) -> Option<(T, T, f64)> {
    let next = all.partition_point(|one| f64::from(one.0) <= t);
    let (a, b) = match (next.checked_sub(1).and_then(|n| all.get(n)), all.get(next)) {
        (Some(a), Some(b)) => (a, b),
        (Some(a), None) | (None, Some(a)) => (a, a),
        (None, None) => return None,
    };
    let long = f64::from(b.0 - a.0);
    Some((a.1, b.1, if long > 0. { (t - f64::from(a.0)) / long } else { 0. }))
}
impl Blend {
    fn at(&self, t: f64, from: u32, to: u32, gamma: bool) -> u32 {
        match self {
            Self::Factors(all) if all.len() < 2 => mixed(from, to, t, gamma),
            Self::Factors(all) => between(all, t).map_or(from, |(a, b, by)| mixed(from, to, f64::from(a) + f64::from(b - a) * by, gamma)),
            Self::Colours(all) => between(all, t).map_or(from, |(a, b, by)| mixed(a, b, by, gamma)),
        }
    }
    /// Up to a place, and down again.
    pub fn tent(focus: f32, scale: f32) -> Self {
        let mut all = vec![];
        if focus > 0. {
            all.push((0., 0.));
        }
        all.push((focus, scale));
        if focus < 1. {
            all.push((1., 0.));
        }
        Self::Factors(all)
    }
    /// The same, like a bell.
    pub fn bell(focus: f32, scale: f32) -> Self {
        // How much of all lies before a place, from -2 to 2 widths.
        let sum = |x: f32| 0.5 * (1. + libm::erff(x));
        let (low, high) = (sum(-2.), sum(2.));
        let part = |t: f32| (sum(t * 4. - 2.) - low) / (high - low) * scale;
        let mut all: Vec<(f32, f32)> = vec![];
        for n in 0..=128 {
            let t = n as f32 / 128.;
            if focus > 0. {
                all.push((t * focus, part(t)));
            }
        }
        for n in 0..=128 {
            let t = n as f32 / 128.;
            if focus < 1. && (n > 0 || focus <= 0.) {
                all.push((focus + t * (1. - focus), part(1. - t)));
            }
        }
        Self::Factors(all)
    }
}

/// Colours along a line, which starts at 0 and ends at 1 of `along`.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub rect: Rect,
    pub from: Point,
    pub to: Point,
    pub colours: (u32, u32),
    pub wrap: Wrap,
    pub blend: Blend,
    pub gamma: bool,
}
impl Line {
    /// In a rectangle, at an angle; that may be the one of a square made as
    /// wide and high as this one.
    pub fn turned(rect: Rect, degrees: f64, scales: bool, colours: (u32, u32), wrap: Wrap) -> Self {
        let (sin, cos) = libm::sincos(degrees * core::f64::consts::PI / 180.);
        let (x, y) = if scales { (cos * rect.size.height, sin * rect.size.width) } else { (cos, sin) };
        let long = libm::hypot(x, y).max(1e-12);
        let (x, y) = (x / long, y / long);
        let middle = Point { x: rect.at.x + rect.size.width / 2., y: rect.at.y + rect.size.height / 2. };
        let half = (x.abs() * rect.size.width + y.abs() * rect.size.height) / 2.;
        let at = |by: f64| Point { x: middle.x + x * by, y: middle.y + y * by };
        Self { rect, from: at(-half), to: at(half), colours, wrap, blend: Blend::default(), gamma: false }
    }
    fn at(&self, p: Point) -> u32 {
        let (x, y) = (self.to.x - self.from.x, self.to.y - self.from.y);
        let t = ((p.x - self.from.x) * x + (p.y - self.from.y) * y) / (x * x + y * y);
        // Only which way it goes on matters here.
        let wrap = if matches!(self.wrap, Wrap::TurnX | Wrap::Turn) { Wrap::Turn } else { Wrap::Tile };
        let t = wrap.place(t, 1., false).unwrap_or(0.);
        strong(self.blend.at(t, self.colours.0, self.colours.1, self.gamma))
    }
}

/// Colours from the edge of a figure to a place in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Star {
    /// Corners, with a colour each.
    pub edge: Vec<(Point, u32)>,
    pub rect: Rect,
    pub middle: Point,
    pub inner: u32,
    pub wrap: Wrap,
    pub blend: Blend,
    pub gamma: bool,
    /// How much of it in the middle has only the inner colour.
    pub focus: (f32, f32),
}
impl Star {
    fn at(&self, p: Point) -> u32 {
        let Some((x, y)) = self.wrap.place(p.x - self.rect.at.x, self.rect.size.width, false).zip(self.wrap.place(p.y - self.rect.at.y, self.rect.size.height, true)) else { return 0 };
        let (dx, dy) = (x + self.rect.at.x - self.middle.x, y + self.rect.at.y - self.middle.y);
        // How far out it is on its way from the middle through here to the edge.
        let mut found: Option<(f64, u32)> = None;
        for n in 0..self.edge.len() {
            let ((a, one), (b, two)) = (self.edge[n], self.edge[(n + 1) % self.edge.len()]);
            let (ax, ay, ex, ey) = (a.x - self.middle.x, a.y - self.middle.y, b.x - a.x, b.y - a.y);
            let whole = ax * ey - ay * ex;
            if whole == 0. {
                continue;
            }
            let (part, along) = ((dx * ey - dy * ex) / whole, (ax * dy - ay * dx) / whole);
            // `along` counts in how far out it is.
            if part > 0. && (-1e-9..=part + 1e-9).contains(&along) && found.is_none_or(|f| part < f.0) {
                found = Some((part, mixed(one, two, (along / part).clamp(0., 1.), false)));
            }
        }
        let Some((out, edge)) = found else {
            return if dx == 0. && dy == 0. { strong(self.inner) } else { 0 };
        };
        if out > 1. + 1e-9 {
            return 0;
        }
        let flat = f64::from((self.focus.0 + self.focus.1) / 2.).clamp(0., 0.999_999);
        let t = ((1. - out) / (1. - flat)).clamp(0., 1.);
        strong(self.blend.at(t, edge, self.inner, self.gamma))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tiles {
    pub picture: Rc<Canvas>,
    pub wrap: Wrap,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Brush {
    Plain(u32),
    /// Its pattern, and the colours of what is set and what is not.
    Hatch(u32, u32, u32),
    Tiles(Tiles),
    Line(Line),
    Star(Star),
}
impl Brush {
    /// The colour of a pixel; `back` says where its middle is for the brush.
    pub fn at(&self, x: i32, y: i32, back: &Matrix) -> u32 {
        let p = || back.of(Point { x: f64::from(x) + 0.5, y: f64::from(y) + 0.5 });
        match self {
            Self::Plain(colour) => strong(*colour),
            Self::Hatch(style, on, off) => strong(if hatch(*style, x & 7, y & 7) { *on } else { *off }),
            Self::Tiles(tiles) => {
                let (p, picture) = (p(), &tiles.picture);
                let place = |n: f64, size: usize, across| tiles.wrap.place(n, size as f64, across).map(|n| (n as usize).min(size - 1));
                match place(p.x, picture.width, false).zip(place(p.y, picture.height, true)) {
                    Some((x, y)) => picture.pixels[y * picture.width + x],
                    None => 0,
                }
            }
            Self::Line(line) => line.at(p()),
            Self::Star(star) => star.at(p()),
        }
    }
}

/// How many patterns there are.
pub const HATCHES: u32 = 53;
/// Whether a pixel of a pattern, 8 by 8, is set. The patterns are made from what
/// their names say.
pub fn hatch(style: u32, x: i32, y: i32) -> bool {
    /// In which order the pixels of a half tone are set.
    const ORDER: [[u8; 8]; 8] = {
        let mut all = [[0; 8]; 8];
        let mut y = 0;
        while y < 8 {
            let mut x = 0;
            while x < 8 {
                let (mut n, mut bit) = (0, 0);
                while bit < 3 {
                    let (a, b) = (x >> bit & 1, y >> bit & 1);
                    n = n << 2 | (a ^ b) << 1 | b;
                    bit += 1;
                }
                all[y][x] = n as u8;
                x += 1;
            }
            y += 1;
        }
        all
    };
    let part = |percent: i32| i32::from(ORDER[y as usize][x as usize]) * 100 < percent * 64;
    let (down, up) = ((x - y) & 7, (x + y) & 7);
    match style {
        0 => y == 0,
        1 => x == 0,
        2 => down == 0,
        3 => up == 7,
        4 => x == 0 || y == 0,
        5 => down == 0 || up == 7,
        // 5, 10, 20, 25, 30, 40, 50, 60, 70, 75, 80, 90 percent
        6..=17 => part([5, 10, 20, 25, 30, 40, 50, 60, 70, 75, 80, 90][style as usize - 6]),
        // Diagonals: light, dark, wide.
        18 => down & 3 == 0,
        19 => up & 3 == 3,
        20 => down & 3 < 2,
        21 => up & 3 >= 2,
        22 => down < 3,
        23 => up >= 5,
        // Lines: light, narrow, dark.
        24 => x & 3 == 0,
        25 => y & 3 == 0,
        26 => x & 1 == 1,
        27 => y & 1 == 1,
        28 => x & 3 < 2,
        29 => y & 3 < 2,
        // Dashes: down, up, across, upright.
        30 => (2..6).contains(&y) && down & 3 == 0,
        31 => (2..6).contains(&y) && up & 3 == 3,
        32 => y == 0 && x < 4 || y == 4 && x >= 4,
        33 => x == 0 && y < 4 || x == 4 && y >= 4,
        // Confetti, small and large.
        34 => [0, 4, 1, 6, 3, 7, 2, 5][y as usize] == x,
        35 => [[0, 3], [2, 6], [5, 0], [7, 4]].iter().any(|&[a, b]| (x - a) & 7 < 2 && (y - b) & 7 < 2),
        // Zigzag and wave.
        36 => y & 3 == if x < 4 { x } else { 7 - x } & 3,
        37 => (y & 3) == [1, 2, 2, 1, 1, 0, 0, 1][x as usize],
        // Bricks: at an angle and straight.
        38 => down == 0 || up == 7 && x >= 4,
        39 => y == 0 || y == 4 || x == if y < 4 { 0 } else { 4 },
        // Weave and plaid.
        40 => down & 3 == 0 && (x ^ y) & 4 == 0 || up & 3 == 3 && (x ^ y) & 4 != 0,
        41 => if y < 4 { (x + y) & 1 == 0 } else { x < 4 },
        // Divot, dotted grid, dotted diamond.
        42 => y == 1 && x == 0 || y == 2 && x == 1 || y == 3 && x == 0 || y == 5 && x == 5 || y == 6 && x == 4 || y == 7 && x == 5,
        43 => y == 0 && x & 1 == 0 || x == 0 && y & 1 == 0,
        44 => (down == 0 || up == 0) && x & 1 == 0,
        // Shingle, trellis, spheres.
        45 => up == 7 && x >= 3 || down == 0 && x < 4 || y == 7 && x < 2,
        46 => y & 1 == 0 || (x + if y & 2 == 0 { 0 } else { 2 }) & 3 < 2,
        47 => {
            let (x, y) = (2 * ((x + if y < 4 { 0 } else { 4 }) & 7) - 7, 2 * (y & 3) - 3);
            x * x + y * y <= 18
        }
        // Grids: small and large ones, checkers.
        48 => x & 3 == 0 || y & 3 == 0,
        49 => (x >> 1 ^ y >> 1) & 1 == 0,
        50 => (x >> 2 ^ y >> 2) & 1 == 0,
        // Diamonds: outlined and filled.
        51 => down == 0 || up == 0,
        _ => (2 * x - 7).abs() + (2 * y - 7).abs() <= 7,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: u32 = 0xffff_0000;
    const BLUE: u32 = 0xff00_00ff;

    #[test]
    fn colours_go_over() {
        let rect = Rect::new(0., 0., 10., 20.);
        let mut line = Line::turned(rect, 0., false, (RED, BLUE), Wrap::Tile);
        assert_eq!((line.from, line.to), (Point { x: 0., y: 10. }, Point { x: 10., y: 10. }));
        let at = |line: &Line, x: f64| line.at(Point { x, y: 3. });
        assert_eq!((at(&line, 0.), at(&line, 5.), at(&line, 9.9999)), (RED, 0xff80_0080, BLUE));
        assert_eq!((at(&line, 10.), at(&line, -5.)), (RED, 0xff80_0080));
        line.wrap = Wrap::Turn;
        assert_eq!((at(&line, 10.), at(&line, 20.)), (BLUE, RED));
        line.blend = Blend::tent(0.5, 1.);
        assert_eq!((at(&line, 0.), at(&line, 5.), at(&line, 10.)), (RED, BLUE, RED));
        line.blend = Blend::Colours(vec![(0., RED), (0.5, 0xff00_ff00), (1., BLUE)]);
        assert_eq!((at(&line, 5.), at(&line, 2.5)), (0xff00_ff00, 0xff80_8000));
        let Blend::Factors(bell) = Blend::bell(0.5, 1.) else { panic!() };
        assert!(bell.windows(2).all(|w| w[0].0 < w[1].0) && bell[0].1 == 0. && (bell[128].1 - 1.).abs() < 1e-6 && bell[64].1 > 0.49 && bell[64].1 < 0.51);
        // From corner to corner, and along the other two corners the same.
        let line = Line::turned(rect, 45., true, (RED, BLUE), Wrap::Tile);
        assert_eq!(line.at(Point { x: 10., y: 0. }), line.at(Point { x: 0., y: 20. }));
        assert_eq!(line.at(Point { x: 0., y: 0. }), RED);
        let half = strong(0x80ff_0040);
        assert_eq!((half, plain(half)), (0x8080_0020, 0x80ff_0040));
    }

    #[test]
    fn a_star_shines_from_its_middle() {
        let corner = |x, y| (Point { x, y }, BLUE);
        let mut star = Star { edge: vec![corner(0., 0.), corner(8., 0.), corner(8., 8.), corner(0., 8.)], rect: Rect::new(0., 0., 8., 8.), middle: Point { x: 4., y: 4. }, inner: RED, wrap: Wrap::Clamp, blend: Blend::default(), gamma: false, focus: (0., 0.) };
        let at = |star: &Star, x, y| star.at(Point { x, y });
        assert_eq!((at(&star, 4., 4.), at(&star, 0., 4.), at(&star, 6., 4.), at(&star, 6., 6.)), (RED, BLUE, 0xff80_0080, 0xff80_0080));
        assert_eq!(at(&star, 9., 4.), 0);
        star.edge[1].1 = RED;
        assert_eq!(at(&star, 7.9999, 0.0001), RED);
        star.focus = (0.5, 0.5);
        assert_eq!(at(&star, 5., 4.), RED);
    }

    #[test]
    fn patterns_are_what_their_names_say() {
        let count = |style| (0..64).filter(|n| hatch(style, n & 7, n >> 3)).count();
        assert_eq!([6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17].map(count), [4, 7, 13, 16, 20, 26, 32, 39, 45, 48, 52, 58]);
        // A half is a checkerboard.
        assert!((0..64).all(|n| hatch(12, n & 7, n >> 3) == ((n ^ n >> 3) & 1 == 0)));
        assert_eq!([0, 1, 2, 3, 4].map(count), [8, 8, 8, 8, 15]);
        for style in 0..HATCHES {
            assert!((1..64).contains(&count(style)), "{style}");
        }
        assert_eq!(hatch(4, 0, 5), hatch(4, 5, 0));
    }

    #[test]
    fn pictures_go_on() {
        let picture = Rc::new(Canvas { width: 2, height: 1, pixels: vec![RED, BLUE] });
        let row = |wrap| { let b = Brush::Tiles(Tiles { picture: picture.clone(), wrap }); [-1, 0, 1, 2, 3].map(|x| b.at(x, 0, &Matrix::SAME)) };
        assert_eq!(row(Wrap::Tile), [BLUE, RED, BLUE, RED, BLUE]);
        assert_eq!(row(Wrap::Turn), [RED, RED, BLUE, BLUE, RED]);
        assert_eq!(row(Wrap::Clamp), [0, RED, BLUE, 0, 0]);
    }
}
